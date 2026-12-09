//! Browser boundary for a synthetic, no-auth direct EaglerX v5 loopback test.
use std::{cell::RefCell, rc::Rc};

use js_sys::{ArrayBuffer, Function, Promise, Uint8Array};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use web_sys::{BinaryType, Event, MessageEvent, WebSocket, Window};

use crate::{
    browser, direct_play::DirectPlay, direct_transport, eagler_config_fixture::DirectEaglerFixture,
    loopback_fixture,
};

const DEADLINE_MS: i32 = 5_000;
// Largest version response: opcode, two u16 versions, two u8-length strings,
// and four no-auth fields. The supported configuration fixture packets fit.
const MAX_MESSAGE_BYTES: usize = 1 + 2 + 2 + 2 * (1 + 255) + 4;
const MAX_EXCHANGE_BYTES: usize = 4 * MAX_MESSAGE_BYTES;
const TERRAIN_READY: &str = "Synthetic direct EaglerX terrain loaded";
const FINISHED: &str = "Direct EaglerX v5 fixture configuration finished (not in play)";

enum Fixture {
    Configuration(DirectEaglerFixture),
    Terrain(DirectPlay),
}

impl Fixture {
    fn message_limit(&self) -> usize {
        match self {
            Self::Terrain(session) if session.handshake_complete() => {
                direct_transport::MAX_MESSAGE_BYTES
            }
            _ => MAX_MESSAGE_BYTES,
        }
    }

    fn exchange_limit(&self) -> usize {
        match self {
            Self::Configuration(_) => MAX_EXCHANGE_BYTES,
            Self::Terrain(_) => 8 * 1024 * 1024,
        }
    }

    fn result_label(&self) -> &'static str {
        match self {
            Self::Configuration(_) => FINISHED,
            Self::Terrain(_) => TERRAIN_READY,
        }
    }
}

struct Probe {
    fixture: Fixture,
    socket: WebSocket,
    window: Window,
    timer: Option<i32>,
    bytes_received: usize,
    opened: bool,
    done: bool,
    resolve: Function,
    reject: Function,
}

fn err(message: &str) -> JsValue {
    JsValue::from_str(message)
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
        self.socket.set_onclose(None);
        self.socket.set_onerror(None);
        // WebSocket queues the close after any finish acknowledgment already sent.
        let _ = self.socket.close();
        match result {
            Ok(()) => {
                let _ = self
                    .resolve
                    .call1(&JsValue::UNDEFINED, &err(self.fixture.result_label()));
            }
            Err(error) => {
                let _ = self.reject.call1(&JsValue::UNDEFINED, &error);
            }
        }
    }

    fn receive(&mut self, event: MessageEvent) -> Result<bool, JsValue> {
        if !self.opened {
            return Err(err("direct Eagler fixture sent data before opening"));
        }
        let source = event
            .data()
            .dyn_into::<ArrayBuffer>()
            .map_err(|_| err("direct Eagler fixture sent non-binary data"))?;
        let len = source.byte_length() as usize;
        if len == 0
            || len > self.fixture.message_limit()
            || len
                > self
                    .fixture
                    .exchange_limit()
                    .saturating_sub(self.bytes_received)
        {
            return Err(err(
                "direct Eagler fixture exceeded its receive limits or sent empty data",
            ));
        }
        self.bytes_received += len;
        let bytes = Uint8Array::new(&source).to_vec();
        match &mut self.fixture {
            Fixture::Configuration(fixture) => {
                if let Some(outgoing) = fixture.receive(&bytes).map_err(|error| {
                    err(&format!(
                        "invalid direct Eagler fixture exchange: {error:?}"
                    ))
                })? {
                    self.socket.send_with_u8_array(&outgoing)?;
                }
                Ok(fixture.finished())
            }
            Fixture::Terrain(fixture) => {
                for outgoing in fixture.receive(&bytes).map_err(|error| {
                    err(&format!(
                        "invalid direct Eagler terrain exchange: {error:?}"
                    ))
                })? {
                    self.socket.send_with_u8_array(&outgoing)?;
                }
                let Some(result) = fixture.take_terrain() else {
                    return Ok(false);
                };
                browser::start_network_fixture(
                    result.chunk.world,
                    result.chunk.column,
                    result.layout.min_y(),
                    result.layout.section_count(),
                    result.pose.position,
                    result.pose.rotation.yaw,
                    result.pose.rotation.pitch,
                )?;
                Ok(true)
            }
        }
    }
}

/// A loopback-only synthetic fixture. Does not support credentials, public
/// endpoints, the original client, or entering Play on an actual server.
#[wasm_bindgen]
pub fn probe_eagler_local_configuration(url: &str, username: &str) -> Result<Promise, JsValue> {
    open_fixture(url, username, false)
}

/// Loopback direct v5 Configuration, Play spawn and one terrain column only.
/// Controls after capture are local, and no public server or account is used.
#[wasm_bindgen]
pub fn probe_eagler_local_terrain(url: &str, username: &str) -> Result<Promise, JsValue> {
    open_fixture(url, username, true)
}

fn open_fixture(url: &str, username: &str, terrain: bool) -> Result<Promise, JsValue> {
    loopback_fixture::port(url)
        .ok_or_else(|| err("direct Eagler fixture requires ws://127.0.0.1:<port>"))?;
    let (fixture, first) = if terrain {
        let mut session = DirectPlay::new(username)
            .map_err(|e| err(&format!("invalid direct play request: {e:?}")))?;
        let first = session
            .begin()
            .map_err(|e| err(&format!("direct play could not begin: {e:?}")))?;
        (Fixture::Terrain(session), first)
    } else {
        let mut session = DirectEaglerFixture::new(username)
            .map_err(|e| err(&format!("invalid direct Eagler fixture request: {e:?}")))?;
        let first = session
            .first_message()
            .map_err(|e| err(&format!("could not begin direct Eagler fixture: {e:?}")))?;
        (Fixture::Configuration(session), first)
    };
    let window = web_sys::window().ok_or_else(|| err("browser window required"))?;
    let socket = WebSocket::new(url)?;
    socket.set_binary_type(BinaryType::Arraybuffer);
    let mut initial = Some((fixture, first));

    Ok(Promise::new(&mut move |resolve, reject| {
        let (fixture, first) = initial.take().expect("Promise initializer executes once");
        let probe = Rc::new(RefCell::new(Probe {
            fixture,
            socket: socket.clone(),
            window: window.clone(),
            timer: None,
            bytes_received: 0,
            opened: false,
            done: false,
            resolve,
            reject,
        }));

        let state = Rc::clone(&probe);
        let open = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut state = state.borrow_mut();
            if state.opened {
                state.settle(Err(err("direct Eagler fixture opened twice")));
            } else {
                state.opened = true;
                if let Err(error) = state.socket.send_with_u8_array(&first) {
                    state.settle(Err(error));
                }
            }
        })
        .into_js_value();
        socket.set_onopen(Some(open.unchecked_ref()));

        let state = Rc::clone(&probe);
        let message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let mut state = state.borrow_mut();
            match state.receive(event) {
                Ok(false) => {}
                Ok(true) => state.settle(Ok(())),
                Err(error) => state.settle(Err(error)),
            }
        })
        .into_js_value();
        socket.set_onmessage(Some(message.unchecked_ref()));

        let state = Rc::clone(&probe);
        let closed = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            state.borrow_mut().settle(Err(err(
                "direct Eagler fixture disconnected before configuration finished",
            )));
        })
        .into_js_value();
        socket.set_onclose(Some(closed.unchecked_ref()));
        socket.set_onerror(Some(closed.unchecked_ref()));

        let state = Rc::clone(&probe);
        let timeout = Closure::<dyn FnMut()>::new(move || {
            state
                .borrow_mut()
                .settle(Err(err("direct Eagler fixture timed out")));
        })
        .into_js_value();
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            DEADLINE_MS,
        ) {
            Ok(timer) => probe.borrow_mut().timer = Some(timer),
            Err(error) => probe.borrow_mut().settle(Err(error)),
        }
    }))
}
