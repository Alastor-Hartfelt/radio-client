//! Test-only transport boundary for a synthetic loopback protocol-776 relay.
use std::{cell::RefCell, rc::Rc};

use js_sys::{ArrayBuffer, Function, Promise, Uint8Array};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use web_sys::{BinaryType, Event, MessageEvent, WebSocket, Window};

use crate::protocol::{
    decode_status_response, encode_status_handshake, encode_status_ping, encode_status_request,
    StatusError, StatusResponse, MAX_FRAME_BYTES,
};

const HOST: &str = "127.0.0.1";
const WS_PREFIX: &str = "ws://127.0.0.1:";
const TIMEOUT_MS: i32 = 3_000;
const MAX_STATUS_BUFFER: usize = MAX_FRAME_BYTES + 3;
const PONG_FRAME_BYTES: usize = 10;

fn fixture_port(url: &str) -> Result<u16, JsValue> {
    let rest = url
        .strip_prefix(WS_PREFIX)
        .ok_or_else(|| JsValue::from_str("status fixture requires ws://127.0.0.1:<port>"))?;
    let raw_port = rest.split('/').next().unwrap_or_default();
    if raw_port.is_empty()
        || raw_port.len() > 5
        || !raw_port.bytes().all(|b| b.is_ascii_digit())
        || url.chars().any(|ch| ch.is_control() || matches!(ch, '\\' | '#' | ' '))
    {
        return Err(JsValue::from_str("invalid loopback status fixture URL"));
    }
    raw_port
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| JsValue::from_str("invalid status fixture port"))
}

enum Phase {
    Connecting,
    Status,
    Pong(String),
    Done,
}

struct Query {
    socket: WebSocket,
    window: Window,
    timer: Option<i32>,
    phase: Phase,
    bytes: Vec<u8>,
    nonce: i64,
    resolve: Function,
    reject: Function,
}

impl Query {
    fn finish(&mut self, result: Result<String, JsValue>) {
        if matches!(self.phase, Phase::Done) {
            return;
        }
        self.phase = Phase::Done;
        self.bytes = Vec::new();
        if let Some(timer) = self.timer.take() {
            self.window.clear_timeout_with_handle(timer);
        }
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onerror(None);
        self.socket.set_onclose(None);
        let _ = self.socket.close();
        match result {
            Ok(json) => {
                let _ = self.resolve.call1(&JsValue::UNDEFINED, &JsValue::from_str(&json));
            }
            Err(error) => {
                let _ = self.reject.call1(&JsValue::UNDEFINED, &error);
            }
        }
    }

    fn read_message(&mut self, event: MessageEvent) -> Result<Option<String>, JsValue> {
        let limit = match self.phase {
            Phase::Status => MAX_STATUS_BUFFER,
            Phase::Pong(_) => PONG_FRAME_BYTES,
            _ => return Err(JsValue::from_str("unexpected fixture message")),
        };
        let data = event
            .data()
            .dyn_into::<ArrayBuffer>()
            .map_err(|_| JsValue::from_str("status fixture sent non-binary data"))?;
        let size = data.byte_length() as usize;
        if size == 0 {
            return Err(JsValue::from_str("status fixture sent empty data"));
        }
        if size > limit.saturating_sub(self.bytes.len()) {
            return Err(JsValue::from_str("status fixture exceeded its receive limit"));
        }
        let start = self.bytes.len();
        self.bytes.resize(start + size, 0);
        Uint8Array::new(&data).copy_to(&mut self.bytes[start..]);

        let (packet, consumed) = match decode_status_response(&self.bytes) {
            Ok(decoded) => decoded,
            Err(StatusError::Incomplete) if self.bytes.len() < limit => return Ok(None),
            Err(error) => {
                return Err(JsValue::from_str(&format!(
                    "invalid fixture status frame: {error:?}"
                )))
            }
        };
        // This protocol has exactly one inbound packet per phase; no bytes may
        // accompany status before we send ping, or follow the terminal pong.
        if consumed != self.bytes.len() {
            return Err(JsValue::from_str("unexpected trailing fixture bytes"));
        }
        match (&mut self.phase, packet) {
            (Phase::Status, StatusResponse::Json(json)) => {
                let json = json.to_owned();
                self.socket.send_with_u8_array(&encode_status_ping(self.nonce))?;
                self.phase = Phase::Pong(json);
                self.bytes = Vec::new();
                Ok(None)
            }
            (Phase::Pong(json), StatusResponse::Pong(nonce)) if nonce == self.nonce => {
                Ok(Some(std::mem::take(json)))
            }
            (Phase::Pong(_), StatusResponse::Pong(_)) => {
                Err(JsValue::from_str("status fixture pong nonce mismatch"))
            }
            _ => Err(JsValue::from_str("unexpected status fixture packet")),
        }
    }
}

/// Sends only vanilla Java status packets to a synthetic loopback relay. This
/// is not Eaglercraft transport, login, or proof of server interoperability.
#[wasm_bindgen]
pub fn query_local_status(url: &str, nonce: i64) -> Result<Promise, JsValue> {
    let port = fixture_port(url)?;
    let handshake = encode_status_handshake(HOST, port)
        .map_err(|_| JsValue::from_str("invalid status fixture handshake"))?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("browser window required"))?;
    let socket = WebSocket::new(url)?;
    socket.set_binary_type(BinaryType::Arraybuffer);

    Ok(Promise::new(&mut move |resolve, reject| {
        let query = Rc::new(RefCell::new(Query {
            socket: socket.clone(),
            window: window.clone(),
            timer: None,
            phase: Phase::Connecting,
            bytes: Vec::new(),
            nonce,
            resolve,
            reject,
        }));

        let state = Rc::clone(&query);
        let handshake = handshake.clone();
        let open = Closure::wrap(Box::new(move |_: Event| {
            let mut state = state.borrow_mut();
            if !matches!(state.phase, Phase::Connecting) {
                return;
            }
            let result = state
                .socket
                .send_with_u8_array(&handshake)
                .and_then(|_| state.socket.send_with_u8_array(&encode_status_request()));
            match result {
                Ok(()) => state.phase = Phase::Status,
                Err(error) => state.finish(Err(error)),
            }
        }) as Box<dyn FnMut(Event)>)
        .into_js_value();
        socket.set_onopen(Some(open.unchecked_ref()));

        let state = Rc::clone(&query);
        let message = Closure::wrap(Box::new(move |event: MessageEvent| {
            let mut state = state.borrow_mut();
            match state.read_message(event) {
                Ok(Some(json)) => state.finish(Ok(json)),
                Ok(None) => {}
                Err(error) => state.finish(Err(error)),
            }
        }) as Box<dyn FnMut(MessageEvent)>)
        .into_js_value();
        socket.set_onmessage(Some(message.unchecked_ref()));

        let state = Rc::clone(&query);
        let closed = Closure::wrap(Box::new(move |_: Event| {
            state.borrow_mut().finish(Err(JsValue::from_str(
                "status fixture disconnected before a valid pong",
            )));
        }) as Box<dyn FnMut(Event)>)
        .into_js_value();
        socket.set_onclose(Some(closed.unchecked_ref()));
        socket.set_onerror(Some(closed.unchecked_ref()));

        let state = Rc::clone(&query);
        let timeout = Closure::wrap(Box::new(move || {
            state
                .borrow_mut()
                .finish(Err(JsValue::from_str("status fixture timed out")));
        }) as Box<dyn FnMut()>)
        .into_js_value();
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            TIMEOUT_MS,
        ) {
            Ok(timer) => query.borrow_mut().timer = Some(timer),
            Err(error) => query.borrow_mut().finish(Err(error)),
        }
    }))
}
