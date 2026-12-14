//! Signal K WebSocket client — WASM-only.
//! Owns the connection lifecycle and vessel state accumulation.
//! Calls back into JS when state or connection status changes.

use crate::skdata::{
    AIS_SUBSCRIBE_MSG, SelfValue, Storage, VesselState, ais_snapshot_due, apply_message,
    extract_ais_binary, extract_vessel_state, prune_stale_vessels,
};
use js_sys::Function;
use serde::Serialize;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{CloseEvent, ErrorEvent, Event, MessageEvent, WebSocket, WorkerGlobalScope};

/// Connection status reported to JS via `on_status_change`.
///
/// The discriminants are the wire values the worker forwards and `App.svelte`
/// compares against; keep them pinned.
#[wasm_bindgen]
pub enum ConnectionStatus {
    Connected = 1,
    Disconnected = 2,
    Error = 3,
}

/// Signal K WebSocket client.
///
/// Opens a WebSocket, parses incoming messages in Rust via `skdata`,
/// and calls `on_state_change` whenever navigation state changes, and
/// `on_status_change` whenever the connection status changes.
#[wasm_bindgen]
pub struct SignalKClient {
    ws: WebSocket,
    // Closures must be kept alive for the lifetime of the client.
    on_open: Closure<dyn FnMut(Event)>,
    on_message: Closure<dyn FnMut(MessageEvent)>,
    on_error: Closure<dyn FnMut(ErrorEvent)>,
    on_close: Closure<dyn FnMut(CloseEvent)>,
    /// Last own-vessel state handed to `on_state_change`, used to skip repeats.
    last_vessel_state: Rc<RefCell<Option<VesselState>>>,
    /// Set by `reconnect()`: own-vessel state is held back until the new
    /// socket delivers an own-vessel delta (see `reconnect`).
    awaiting_own_delta: Rc<Cell<bool>>,
    /// Periodic stale sweep, so AIS targets expire without incoming messages;
    /// kept alive here, its interval cleared by `close()`.
    _ais_sweep: Closure<dyn FnMut()>,
    ais_sweep_handle: Option<i32>,
}

#[wasm_bindgen]
impl SignalKClient {
    /// Create a new client and connect to the given Signal K WebSocket URL.
    ///
    /// - `on_state_change`: called with a serialised `VesselState` object when
    ///   navigation data updates.
    /// - `on_status_change`: called with a `ConnectionStatus` enum value when
    ///   the connection status changes.
    /// - `on_ais_update`: called with packed AIS vessel data.
    /// - `on_delta`: called once per own-vessel delta with an array of its
    ///   accepted `{path, value, timestamp}` entries (`timestamp` is `null`
    ///   when absent), so callers can fan them out without re-parsing the
    ///   delta or opening a second connection.
    #[wasm_bindgen(constructor)]
    pub fn new(
        url: &str,
        on_state_change: &Function,
        on_status_change: &Function,
        on_ais_update: &Function,
        on_delta: Function,
    ) -> Result<SignalKClient, JsValue> {
        // AIS debounce: during the initial SignalK burst (~1400 messages) we
        // accumulate all state in storage but only emit AIS at most once every
        // AIS_MAX_INTERVAL_MS. After the burst dies down the debounce timer fires
        // within AIS_DEBOUNCE_MS of the last message, producing one final
        // consistent snapshot. This reduces a potentially O(n²) serialisation
        // cascade to O(1) emits.
        const AIS_DEBOUNCE_MS: i32 = 50;
        const AIS_MAX_INTERVAL_MS: f64 = 500.0;
        const AIS_STALE_MS: f64 = 10.0 * 60.0 * 1000.0; // 10 minutes
        // Stale sweep period: emits are otherwise driven only by incoming
        // messages, so a silent stream (receiver unplugged, socket down) would
        // keep the last snapshot on the chart forever instead of letting its
        // targets go stale after AIS_STALE_MS.
        const AIS_SWEEP_MS: i32 = 10_000;

        let ws = WebSocket::new(url)?;

        let storage: Rc<RefCell<Storage>> = Rc::new(RefCell::new(Storage::default()));

        // onopen — subscribe to self navigation at 500ms and all vessels (AIS) at 1000ms.
        // The subscriptions go to the socket that fired the event, never a captured
        // handle: `reconnect()` re-attaches this closure to each replacement socket,
        // and a captured handle would still point at the first (closed) one.
        let status_cb = on_status_change.clone();
        let on_open = Closure::wrap(Box::new(move |e: Event| {
            let Some(ws) = e.target().and_then(|t| t.dyn_into::<WebSocket>().ok()) else {
                log_err("SignalKClient: onopen target is not a WebSocket", &e);
                report_status(&status_cb, ConnectionStatus::Error);
                return;
            };
            let subscribe_msg = r#"{
                "context": "vessels.self",
                "subscribe": [
                    {"path": "navigation.position",             "period": 500},
                    {"path": "navigation.courseOverGroundTrue", "period": 500},
                    {"path": "navigation.speedOverGround",      "period": 500},
                    {"path": "navigation.headingTrue",          "period": 500},
                    {"path": "navigation.course",               "period": 1000}
                ]
            }"#;
            // A failed subscribe leaves an open socket that will never deliver
            // self/AIS data — that is not a healthy connection.
            if let Err(err) = ws
                .send_with_str(subscribe_msg)
                .and_then(|()| ws.send_with_str(AIS_SUBSCRIBE_MSG))
            {
                log_err("SignalKClient: subscribe send failed", &err);
                report_status(&status_cb, ConnectionStatus::Error);
                return;
            }
            report_status(&status_cb, ConnectionStatus::Connected);
        }) as Box<dyn FnMut(Event)>);
        ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));

        // onmessage — parse incoming delta in Rust, then debounce AIS updates
        // (see AIS_DEBOUNCE_MS above).
        let last_ais_emit: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.0));
        let debounce_handle: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));

        let storage_clone = storage.clone();
        let state_cb = on_state_change.clone();
        let last_vessel_state: Rc<RefCell<Option<VesselState>>> = Rc::new(RefCell::new(None));
        let last_vessel_state_clone = last_vessel_state.clone();
        let awaiting_own_delta = Rc::new(Cell::new(false));
        let awaiting_own_delta_clone = awaiting_own_delta.clone();

        // Helper closure that does the actual AIS emit — shared between the immediate
        // path and the debounce timer. Wrapped in Rc so both paths can hold it.
        let emit_ais = {
            let storage = storage_clone.clone();
            let ais_cb = on_ais_update.clone();
            let last_emit = last_ais_emit.clone();
            // Whether the last posted snapshot was empty; `false` until the first
            // post, so a fresh client clears whatever the consumer still shows.
            let last_posted_empty = Cell::new(false);
            Rc::new(move || {
                let now_ms = js_sys::Date::now();
                prune_stale_vessels(&mut storage.borrow_mut(), now_ms, AIS_STALE_MS);
                let (hot_arr, ids, cold) =
                    extract_ais_binary(&storage.borrow(), now_ms, AIS_STALE_MS);
                if ais_snapshot_due(ids.len(), last_posted_empty.get()) {
                    last_posted_empty.set(ids.is_empty());
                    let js_ids = js_sys::Array::new_with_length(ids.len() as u32);
                    for (i, id) in ids.iter().enumerate() {
                        js_ids.set(i as u32, JsValue::from_str(id));
                    }
                    // `serialize_missing_as_null`: cold entries are full per-vessel
                    // snapshots, and a retracted `sk_cpa` must arrive as an explicit
                    // `null` (the default serializer would emit `undefined`, which the
                    // JS coldMap merge cannot tell apart from "field absent → retain").
                    let cold_js = match cold.serialize(
                        &serde_wasm_bindgen::Serializer::new().serialize_missing_as_null(true),
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            // Skip this emit rather than hand JS `cold: null`;
                            // the next emit retries from the same storage.
                            log_err("SignalKClient: AIS cold serialisation failed", &err.into());
                            return;
                        }
                    };
                    let payload = js_sys::Object::new();
                    for (key, value) in [
                        ("hot", hot_arr.buffer().into()),
                        ("ids", JsValue::from(js_ids)),
                        ("cold", cold_js),
                    ] {
                        if let Err(err) =
                            js_sys::Reflect::set(&payload, &JsValue::from_str(key), &value)
                        {
                            log_err("SignalKClient: building AIS payload failed", &err);
                            return;
                        }
                    }
                    if let Err(err) = ais_cb.call1(&JsValue::NULL, &payload) {
                        log_err("SignalKClient: on_ais_update callback threw", &err);
                    }
                }
                *last_emit.borrow_mut() = now_ms;
            })
        };

        // Stale sweep: re-emit (prune + stale filter) whenever no emit happened
        // for a full sweep period. While messages flow it never fires an emit.
        let ais_sweep = {
            let emit = emit_ais.clone();
            let last_emit = last_ais_emit.clone();
            Closure::wrap(Box::new(move || {
                if js_sys::Date::now() - *last_emit.borrow() >= f64::from(AIS_SWEEP_MS) {
                    emit();
                }
            }) as Box<dyn FnMut()>)
        };
        let ais_sweep_handle = worker_scope().and_then(|scope| {
            scope
                .set_interval_with_callback_and_timeout_and_arguments_0(
                    ais_sweep.as_ref().unchecked_ref(),
                    AIS_SWEEP_MS,
                )
                .inspect_err(|err| log_err("SignalKClient: AIS stale sweep not started", err))
                .ok()
        });

        let on_message = Closure::wrap(Box::new(move |e: MessageEvent| {
            let Some(text) = e.data().as_string() else {
                return;
            };
            let applied = match apply_message(&mut storage_clone.borrow_mut(), &text) {
                Ok(applied) => applied,
                Err(msg) => {
                    log_err("SignalKClient: dropping unparseable message", &msg.into());
                    return;
                }
            };
            // `self_values` holds own-vessel entries only: AIS deltas
            // (context = "vessels.urn:mrn:imo:mmsi:…") must not bleed into
            // widget subscriptions that expect self data.
            post_self_values(&on_delta, &applied.self_values);
            let own_delta = applied
                .context
                .as_deref()
                .is_some_and(|ctx| storage_clone.borrow().is_self_context(ctx));

            // A reconnect keeps the Storage, including own-vessel data from the
            // previous socket. A new server announcing the same self (e.g. both
            // derive it from the boat's MMSI) would otherwise have that data
            // re-emitted on its Hello, before it reported anything of its own.
            let own_state_due = !awaiting_own_delta_clone.get() || own_delta;
            if own_state_due {
                awaiting_own_delta_clone.set(false);
            }

            // Always forward own-vessel state immediately — it's a single cheap struct.
            let state = own_state_due.then(|| extract_vessel_state(&storage_clone.borrow()));
            // Emitted with or without a position: a Signal K `null` position clears
            // it, and the UI must see that (and keep receiving heading/course updates).
            if let Some(state) = state {
                // Only emit when something relevant actually changed — many incoming
                // WebSocket messages are AIS deltas that don't touch own-vessel state.
                let changed = last_vessel_state_clone.borrow().as_ref() != Some(&state);
                if changed {
                    *last_vessel_state_clone.borrow_mut() = Some(state.clone());
                    match serde_wasm_bindgen::to_value(&state) {
                        Ok(js_val) => {
                            if let Err(err) = state_cb.call1(&JsValue::NULL, &js_val) {
                                log_err("SignalKClient: on_state_change callback threw", &err);
                            }
                        }
                        Err(err) => {
                            log_err(
                                "SignalKClient: VesselState serialisation failed",
                                &err.into(),
                            );
                        }
                    }
                }
            }

            let now = js_sys::Date::now();
            if now - *last_ais_emit.borrow() >= AIS_MAX_INTERVAL_MS {
                // Max interval exceeded — emit now and cancel any pending debounce.
                if let Some(handle) = debounce_handle.borrow_mut().take()
                    && let Some(scope) = worker_scope()
                {
                    scope.clear_timeout_with_handle(handle);
                }
                emit_ais();
            } else {
                // Reset the debounce timer.
                if let Some(handle) = debounce_handle.borrow_mut().take()
                    && let Some(scope) = worker_scope()
                {
                    scope.clear_timeout_with_handle(handle);
                }
                let Some(scope) = worker_scope() else {
                    // No timer API outside a Worker — emit undebounced.
                    emit_ais();
                    return;
                };
                let emit = emit_ais.clone();
                let handle_cell = debounce_handle.clone();
                let cb = Closure::once(Box::new(move || {
                    emit();
                    *handle_cell.borrow_mut() = None;
                }) as Box<dyn FnOnce()>);
                let handle = scope
                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                        cb.as_ref().unchecked_ref(),
                        AIS_DEBOUNCE_MS,
                    )
                    .unwrap_or(0);
                cb.forget(); // browser owns the callback now
                *debounce_handle.borrow_mut() = Some(handle);
            }
        }) as Box<dyn FnMut(MessageEvent)>);
        ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));

        // onerror
        let status_cb = on_status_change.clone();
        let on_error = Closure::wrap(Box::new(move |_e: ErrorEvent| {
            report_status(&status_cb, ConnectionStatus::Error);
        }) as Box<dyn FnMut(ErrorEvent)>);
        ws.set_onerror(Some(on_error.as_ref().unchecked_ref()));

        // onclose
        let status_cb = on_status_change.clone();
        let on_close = Closure::wrap(Box::new(move |_e: CloseEvent| {
            report_status(&status_cb, ConnectionStatus::Disconnected);
        }) as Box<dyn FnMut(CloseEvent)>);
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));

        Ok(SignalKClient {
            ws,
            on_open,
            on_message,
            on_error,
            on_close,
            last_vessel_state,
            awaiting_own_delta,
            _ais_sweep: ais_sweep,
            ais_sweep_handle,
        })
    }

    /// Close the current WebSocket and open a new one to `url`, reusing all
    /// existing callbacks and the accumulated vessel Storage. If the new
    /// server's Hello names a different self, `Storage::set_self` discards the
    /// previous server's vessels.
    ///
    /// Calling `close()` on an already-closed socket is a no-op per the spec,
    /// so this is safe to call even when the previous connection has already dropped.
    ///
    /// The outgoing socket is muted *before* it is closed. Its `onclose` fires
    /// asynchronously, so a socket that was still open would otherwise report
    /// `Disconnected` after the replacement had already reported `Connected` —
    /// leaving the app convinced it is offline while data flows, and kicking
    /// off a reconnect loop that closes the healthy socket all over again.
    pub fn reconnect(&mut self, url: &str) -> Result<(), JsValue> {
        self.detach_handlers();
        // `close()` without code/reason cannot throw (it only rejects invalid
        // codes/reasons), so there is no error to surface here.
        let _ = self.ws.close();
        // The app drops its own-ship state on a server switch, so the first
        // state from the new socket must be emitted even if it equals the
        // last one (same server under another URL, vessel not moving) — but
        // only once the new socket has reported own data: until then Storage
        // holds nothing but the previous socket's.
        *self.last_vessel_state.borrow_mut() = None;
        self.awaiting_own_delta.set(true);
        self.ws = WebSocket::new(url)?;
        self.ws
            .set_onopen(Some(self.on_open.as_ref().unchecked_ref()));
        self.ws
            .set_onmessage(Some(self.on_message.as_ref().unchecked_ref()));
        self.ws
            .set_onerror(Some(self.on_error.as_ref().unchecked_ref()));
        self.ws
            .set_onclose(Some(self.on_close.as_ref().unchecked_ref()));
        Ok(())
    }

    /// Close the underlying WebSocket connection.
    ///
    /// Handlers are detached first: an explicit close is not a connection
    /// failure, and must not surface as one after the caller has moved on.
    pub fn close(&self) {
        self.detach_handlers();
        // See `reconnect`: argument-less `close()` cannot throw.
        let _ = self.ws.close();
        if let Some(handle) = self.ais_sweep_handle
            && let Some(scope) = worker_scope()
        {
            scope.clear_interval_with_handle(handle);
        }
    }

    /// Stop the current socket from reporting anything further.
    fn detach_handlers(&self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onerror(None);
        self.ws.set_onclose(None);
    }

    /// Send a raw text message over the WebSocket (e.g. SK subscribe/unsubscribe).
    pub fn send(&self, msg: &str) -> Result<(), JsValue> {
        self.ws.send_with_str(msg)
    }
}

/// The Worker global scope (owner of `setTimeout`/`clearTimeout`), or `None`
/// when not running in a Worker.
fn worker_scope() -> Option<WorkerGlobalScope> {
    js_sys::global().dyn_into::<WorkerGlobalScope>().ok()
}

/// Report a status change to JS, logging (not swallowing) a throwing callback.
fn report_status(status_cb: &Function, status: ConnectionStatus) {
    if let Err(err) = status_cb.call1(&JsValue::NULL, &JsValue::from(status)) {
        log_err("SignalKClient: on_status_change callback threw", &err);
    }
}

/// Hand one delta's own-vessel entries to `on_delta` as a single JS array —
/// one boundary crossing per delta. Integers outside
/// ±`Number.MAX_SAFE_INTEGER` arrive rounded, as with `JSON.parse` (see
/// [`SelfValue`]'s `Serialize`). An entry that still fails to serialize is
/// logged and skipped without costing its siblings; an empty batch is not
/// posted.
fn post_self_values(on_delta: &Function, values: &[SelfValue]) {
    if values.is_empty() {
        return;
    }
    let serializer = serde_wasm_bindgen::Serializer::json_compatible();
    let batch = js_sys::Array::new();
    for value in values {
        match value.serialize(&serializer) {
            Ok(js) => {
                batch.push(&js);
            }
            Err(err) => log_err(
                "SignalKClient: dropping unrepresentable self value",
                &err.into(),
            ),
        }
    }
    if batch.length() > 0
        && let Err(err) = on_delta.call1(&JsValue::NULL, &batch)
    {
        log_err("SignalKClient: on_delta callback threw", &err);
    }
}

/// Single sink for errors that must not abort the stream but must never be
/// silent: the WebSocket keeps running, the failure lands in the console.
fn log_err(ctx: &str, err: &JsValue) {
    web_sys::console::error_2(&JsValue::from_str(ctx), err);
}
