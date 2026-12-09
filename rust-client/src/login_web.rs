//! Browser transport for offline login/configuration on a synthetic loopback peer.
use std::{cell::RefCell, rc::Rc};

use js_sys::{ArrayBuffer, Function, Promise, Uint8Array};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use web_sys::{BinaryType, Event, MessageEvent, WebSocket, Window};

use crate::{
    loopback_fixture::{port as fixture_port, HOST},
    offline_session::{OfflineSession, Phase},
    protocol::MAX_FRAME_BYTES,
    wisp_v1::{WispClientClose, WispError, WispEvent, WispState, WispTcpStream},
};

const WISP_FIXTURE_HOST: &str = "radio-fixture.invalid";
const WISP_FIXTURE_PORT: u16 = 25565;
const DEADLINE_MS: i32 = 5_000;
const MESSAGE_LIMIT: usize = MAX_FRAME_BYTES + 3;
const EXCHANGE_LIMIT: usize = 8 * 1024 * 1024;
const TERRAIN: &str = "Synthetic network terrain loaded";
const SPAWNED: &str = "Synthetic Play spawn acknowledged";
const FINISHED: &str = "Configuration finished (not in play)";
const FIXTURE_PROFILE: [u8; 16] = [
    0x52, 0x61, 0x64, 0x69, 0x6f, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1,
];

enum Transport {
    Raw,
    Wisp {
        stream: WispTcpStream,
        pending: Option<Vec<u8>>,
    },
}

fn wisp_error(error: WispError) -> JsValue {
    JsValue::from_str(&format!("invalid Wisp fixture exchange: {error:?}"))
}

struct Probe {
    transport: Transport,
    test_spawn: bool,
    test_terrain: bool,
    session: OfflineSession,
    socket: WebSocket,
    window: Window,
    timer: Option<i32>,
    received: usize,
    opened: bool,
    done: bool,
    resolve: Function,
    reject: Function,
}

impl Probe {
    fn settle(&mut self, result: Result<(), JsValue>) {
        if self.done {
            return;
        }
        self.done = true;
        if let Some(timer) = self.timer.take() {
            self.window.clear_timeout_with_handle(timer);
        }
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onerror(None);
        self.socket.set_onclose(None);
        if let Transport::Wisp { stream, .. } = &mut self.transport {
            if stream.state() == WispState::Open {
                let reason = if result.is_ok() {
                    WispClientClose::Voluntary
                } else {
                    WispClientClose::NetworkError
                };
                if let Ok(close) = stream.close(reason) {
                    let _ = self.socket.send_with_u8_array(&close);
                }
            }
        }
        // WebSocket close follows previously queued sends, including the Finish ACK.
        let _ = self.socket.close();
        match result {
            Ok(()) => {
                let _ = self.resolve.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str(if self.test_terrain {
                        TERRAIN
                    } else if self.test_spawn {
                        SPAWNED
                    } else {
                        FINISHED
                    }),
                );
            }
            Err(error) => {
                let _ = self.reject.call1(&JsValue::UNDEFINED, &error);
            }
        }
    }

    fn receive(&mut self, event: MessageEvent) -> Result<bool, JsValue> {
        if !self.opened {
            return Err(JsValue::from_str("login fixture sent data before opening"));
        }
        let source = event
            .data()
            .dyn_into::<ArrayBuffer>()
            .map_err(|_| JsValue::from_str("login fixture sent non-binary data"))?;
        let size = source.byte_length() as usize;
        if size == 0 || size > MESSAGE_LIMIT || size > EXCHANGE_LIMIT - self.received {
            return Err(JsValue::from_str(
                "login fixture exceeded its receive limits",
            ));
        }
        self.received += size;
        let bytes = Uint8Array::new(&source).to_vec();
        let tcp_data = match &mut self.transport {
            Transport::Raw => bytes.as_slice(),
            Transport::Wisp { stream, pending } => {
                match stream.receive(&bytes).map_err(wisp_error)? {
                    WispEvent::Greeting { .. } => {
                        let connect = stream
                            .connect(WISP_FIXTURE_HOST, WISP_FIXTURE_PORT)
                            .map_err(wisp_error)?;
                        self.socket.send_with_u8_array(&connect)?;
                        if stream.credits() > 0 {
                            if let Some(initial) = pending.take() {
                                let data = stream.send(&initial).map_err(wisp_error)?;
                                self.socket.send_with_u8_array(&data)?;
                            }
                        }
                        return Ok(false);
                    }
                    WispEvent::Credit { .. } => {
                        if stream.credits() > 0 {
                            if let Some(initial) = pending.take() {
                                let data = stream.send(&initial).map_err(wisp_error)?;
                                self.socket.send_with_u8_array(&data)?;
                            }
                        }
                        return Ok(false);
                    }
                    WispEvent::Closed(reason) => {
                        return Err(JsValue::from_str(&format!(
                            "Wisp fixture closed before completion: {reason:?}"
                        )));
                    }
                    WispEvent::Data(data) => {
                        if pending.is_some() {
                            return Err(JsValue::from_str("Wisp fixture sent data before login"));
                        }
                        data
                    }
                }
            }
        };
        let mut unread = tcp_data;
        while !unread.is_empty() {
            let step = self.session.step(unread).map_err(|e| {
                JsValue::from_str(&format!("invalid login fixture exchange: {e:?}"))
            })?;
            if step.consumed == 0 || step.consumed > unread.len() {
                return Err(JsValue::from_str(
                    "login fixture decoder did not make progress",
                ));
            }
            unread = &unread[step.consumed..];
            if !step.send.is_empty() {
                match &mut self.transport {
                    Transport::Raw => self.socket.send_with_u8_array(&step.send)?,
                    Transport::Wisp { stream, .. } => {
                        let data = stream.send(&step.send).map_err(wisp_error)?;
                        self.socket.send_with_u8_array(&data)?;
                    }
                }
            }
            if self.test_terrain {
                if let Some(chunk) = self.session.take_terrain() {
                    let entry = self
                        .session
                        .play_entry()
                        .ok_or_else(|| JsValue::from_str("fixture is missing a world entry"))?;
                    let spawn = entry
                        .position
                        .ok_or_else(|| JsValue::from_str("fixture is missing a spawn"))?;
                    crate::browser::start_network_fixture(
                        chunk.world,
                        chunk.column,
                        entry.layout.min_y(),
                        entry.layout.section_count(),
                        spawn.position,
                        spawn.rotation.yaw,
                        spawn.rotation.pitch,
                    )?;
                    return Ok(true);
                }
            }
            match self.session.phase {
                Phase::ConfigurationFinished if self.test_spawn => {
                    self.session.enter_play().map_err(|error| {
                        JsValue::from_str(&format!("fixture could not enter Play: {error:?}"))
                    })?;
                }
                Phase::ConfigurationFinished => return Ok(true),
                Phase::Play
                    if !self.test_terrain
                        && self
                            .session
                            .play_entry()
                            .and_then(|entry| entry.position)
                            .is_some() =>
                {
                    return Ok(true);
                }
                Phase::Stopped => {
                    return Err(JsValue::from_str("login fixture rejected the login"))
                }
                _ => {}
            }
        }
        Ok(false)
    }
}

/// Verify a loopback offline Login → Configuration exchange without authentication,
/// Eaglercraft transport, or entering Play. This is a fixture API, not a server list.
#[wasm_bindgen]
pub fn probe_local_login(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, false, false, false)
}

/// Test the Wisp v1 transport with a loopback relay and fixed synthetic target.
/// This does not resolve or connect to a public relay or Minecraft server.
#[wasm_bindgen]
pub fn probe_wisp_local_login(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, false, false)
}

/// Smoke-test an absolute spawn in a local synthetic Play exchange. This
/// does not load world terrain or establish playable connectivity.
#[wasm_bindgen]
pub fn probe_wisp_local_spawn(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, true, false)
}

/// Render one server-provided local fixture column, then close the exchange.
/// Keyboard controls operate on the captured terrain, not a live session.
#[wasm_bindgen]
pub fn probe_wisp_local_terrain(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, true, true)
}

fn local_login(
    url: &str,
    username: &str,
    wisp: bool,
    test_spawn: bool,
    test_terrain: bool,
) -> Result<Promise, JsValue> {
    let port = fixture_port(url)
        .ok_or_else(|| JsValue::from_str("login fixture requires ws://127.0.0.1:<port>"))?;
    let mut session = OfflineSession::default();
    let (host, java_port) = if wisp {
        (WISP_FIXTURE_HOST, WISP_FIXTURE_PORT)
    } else {
        (HOST, port)
    };
    let initial = session
        .begin(host, java_port, username, FIXTURE_PROFILE)
        .map_err(|e| JsValue::from_str(&format!("invalid login fixture request: {e:?}")))?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("browser window required"))?;
    let socket = WebSocket::new(url)?;
    socket.set_binary_type(BinaryType::Arraybuffer);

    let (transport, raw_initial) = if wisp {
        (
            Transport::Wisp {
                stream: WispTcpStream::new(1).map_err(wisp_error)?,
                pending: Some(initial),
            },
            None,
        )
    } else {
        (Transport::Raw, Some(initial))
    };
    let mut initialized = Some((session, transport, raw_initial));
    Ok(Promise::new(&mut move |resolve, reject| {
        let (session, transport, initial) = initialized
            .take()
            .expect("Promise initializer executes once");
        let probe = Rc::new(RefCell::new(Probe {
            transport,
            test_spawn,
            test_terrain,
            session,
            socket: socket.clone(),
            window: window.clone(),
            timer: None,
            received: 0,
            opened: false,
            done: false,
            resolve,
            reject,
        }));

        let state = Rc::clone(&probe);
        let open = Closure::wrap(Box::new(move |_: Event| {
            let mut state = state.borrow_mut();
            state.opened = true;
            if let Some(bytes) = &initial {
                if let Err(error) = state.socket.send_with_u8_array(bytes) {
                    state.settle(Err(error));
                }
            }
        }) as Box<dyn FnMut(Event)>)
        .into_js_value();
        socket.set_onopen(Some(open.unchecked_ref()));

        let state = Rc::clone(&probe);
        let message = Closure::wrap(Box::new(move |event: MessageEvent| {
            let mut state = state.borrow_mut();
            match state.receive(event) {
                Ok(false) => {}
                Ok(true) => state.settle(Ok(())),
                Err(e) => state.settle(Err(e)),
            }
        }) as Box<dyn FnMut(MessageEvent)>)
        .into_js_value();
        socket.set_onmessage(Some(message.unchecked_ref()));

        let state = Rc::clone(&probe);
        let closed = Closure::wrap(Box::new(move |_: Event| {
            state.borrow_mut().settle(Err(JsValue::from_str(
                "login fixture disconnected before configuration finished",
            )));
        }) as Box<dyn FnMut(Event)>)
        .into_js_value();
        socket.set_onclose(Some(closed.unchecked_ref()));
        socket.set_onerror(Some(closed.unchecked_ref()));

        let state = Rc::clone(&probe);
        let timeout = Closure::wrap(Box::new(move || {
            state
                .borrow_mut()
                .settle(Err(JsValue::from_str("login fixture timed out")));
        }) as Box<dyn FnMut()>)
        .into_js_value();
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            DEADLINE_MS,
        ) {
            Ok(timer) => probe.borrow_mut().timer = Some(timer),
            Err(e) => probe.borrow_mut().settle(Err(e)),
        }
    }))
}
