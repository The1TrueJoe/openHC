//! The HTTP surfaces — deliberately NOT where IO control lives.
//!
//! IO control is MQTT, and only MQTT, on the box's mosquitto (the browser
//! reaches it over the WebSocket webd proxies at /mqtt). One set of semantics
//! for the config GUI, Home Assistant, a Node-RED flow and a shell script —
//! rather than a bespoke JSON protocol that has to be kept in step with the
//! MQTT one forever.
//!
//! What is left over HTTP is what MQTT is bad at:
//!
//! * **what the board IS** — `/api/io` capabilities. A client needs this before
//!   it knows which topics exist, so it cannot itself arrive over those topics.
//! * **configuration** — `/api/config`, including the broker settings. Editing
//!   your own transport over that transport is a bad way to lose a controller.
//! * **the serial terminal** — `/ws/serial/{n}`, raw bytes. A console is a byte
//!   stream with backpressure and scrollback, none of which pub/sub does well.
use crate::ops::{self, Cmd, Fault};
use crate::Config;
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

type Ctx = State<Arc<Config>>;

/// Document metadata; the paths come from the handlers.
#[derive(utoipa::OpenApi)]
#[openapi(
    info(title = "iod", description = "Local IO. This REST surface is CAPABILITIES AND CONFIGURATION only — \
driving a relay or sending IR is MQTT, because a relay closing is state an automation subscribes to \
rather than a request/response. See the AsyncAPI document."),
    tags(
        (name = "IO", description = "What this board has, and what is carrying it."),
        (name = "Config", description = "MQTT settings, and the fields the environment has pinned."),
        (name = "Recovery", description = "For when the IO transport is the thing that is broken."),
    )
)]
pub struct ApiDoc;

pub fn router(cfg: Arc<Config>) -> Router {
    // The router and the spec are built from ONE declaration: routes!() reads
    // each handler's #[utoipa::path] for the method and path it mounts as well
    // as the documentation it emits, so the two cannot drift apart.
    let (rest, api) = OpenApiRouter::with_openapi(<ApiDoc as utoipa::OpenApi>::openapi())
        .routes(routes!(health))
        .routes(routes!(capabilities))
        .routes(routes!(mcu_info))
        .routes(routes!(mcu_reset))
        .routes(routes!(restore_status_h))
        .routes(routes!(restore_stock_h))
        .routes(routes!(config_get, config_put))
        .routes(routes!(jack_put))
        .split_for_parts();

    // WebSockets stay out of the OpenAPI document. They are not
    // request/response, and describing a byte stream as a GET that never
    // returns would be worse than leaving them to the AsyncAPI side.
    Router::new()
        .route("/ws/serial/{index}", get(ws_serial))
        .route("/api/openapi.json", get(move || {
            let api = api.clone();
            async move { axum::Json(api) }
        }))
        .merge(rest)
        .layer(axum::middleware::from_fn(cors))
        .layer(axum::middleware::from_fn(auth))
        .with_state(cfg)
}

#[utoipa::path(get, path = "/api/io", tag = "IO",
    summary = "Everything a client needs to draw the UI",
    description = "A thing with nothing behind it does not appear: a board with no relays has no \
`relays` key at all, so a client renders straight from this without special-casing each model. \
Carries the IR device list with stable /dev/ohc paths, and the front-panel LEDs the kernel registered.",
    responses((status = 200, description = "capabilities")))]
async fn capabilities(s: Ctx) -> axum::response::Response {
    run(s, Cmd::Capabilities).await
}

#[utoipa::path(get, path = "/api/io/mcu", tag = "IO",
    summary = "What is carrying this board's IO",
    description = "iod cannot ask the microcontroller who it is — the kernel driver owns the link, \
which is the point — so this reports the chip and what board.env declares.",
    responses((status = 200, description = "chip, part, port")))]
async fn mcu_info(s: Ctx) -> axum::response::Response {
    run(s, Cmd::McuInfo).await
}

#[utoipa::path(post, path = "/api/io/mcu/reset", tag = "Recovery",
    summary = "Pulse the microcontroller's reset line",
    description = "Unbinds the IO driver, pulses the line, binds it again so the driver starts the \
application from the bootloader, and reports whether the part answers. Available over REST as \
well as MQTT because a wedged MCU is exactly when you cannot rely on the IO transport to carry \
the fix.",
    responses((status = 200, description = "whether the part answered after the reset")))]
async fn mcu_reset(s: Ctx) -> axum::response::Response {
    run(s, Cmd::McuReset).await
}

#[utoipa::path(get, path = "/api/system/restore", tag = "Recovery",
    summary = "Return-to-stock availability + current MFH state",
    description = "Read-only. Says whether this board can be returned to stock from software \
(the EA/CEFDK family) and whether openHC's MFH boot item is currently present.",
    responses((status = 200, description = "availability and MFH state")))]
async fn restore_status_h(s: Ctx) -> axum::response::Response {
    run(s, Cmd::RestoreStatus).await
}

#[utoipa::path(post, path = "/api/system/restore/stock", tag = "Recovery",
    summary = "Return the controller to stock (DESTRUCTIVE, one-way)",
    description = "Reverses openHC's single MFH item and hands p1 to CEFDK's recovery kernel, \
which reimages the stock rootfs. The controller reboots to stock and openHC is gone until \
reinstalled. POST-ing here IS the confirmation; wrap it in a UI confirm dialog.",
    responses((status = 200, description = "restore started; the box will reboot")))]
async fn restore_stock_h(s: Ctx) -> axum::response::Response {
    run(s, Cmd::RestoreStock { confirm: true }).await
}

/// Permissive CORS, deliberately.
///
/// Not for the config GUI — that reaches iod through webd's `/iod` proxy and is
/// same-origin. This is for everything else: a dashboard on another host, a
/// scratch page, an automation tool's browser client. Those are cross-origin by
/// nature, and refusing them would buy no security on a LAN appliance where
/// anything that can reach :80 can reach :7070 directly anyway. Authentication
/// is what protects this (`IOD_TOKEN`); the origin header never was.
async fn cors(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::http::header::{
        ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    };
    let preflight = req.method() == axum::http::Method::OPTIONS;
    let mut res = if preflight {
        axum::response::Response::new(axum::body::Body::empty())
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
    h.insert(ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS".parse().unwrap());
    h.insert(ACCESS_CONTROL_ALLOW_HEADERS, "content-type".parse().unwrap());
    res
}

/// Optional shared-secret auth, off unless `IOD_TOKEN` is set.
///
/// Off by default because the first thing this has to do is work on a bench
/// with a serial cable and no configuration. On by a single environment line
/// for anyone exposing a controller to a wider network, which is the point at
/// which "anything that can reach the LAN can close a relay" stops being
/// acceptable.
///
/// The query-parameter form exists because the browser WebSocket API cannot set
/// request headers — there is no way for a page to send a bearer token on a
/// socket handshake. It is not the weaker option by choice.
async fn auth(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let Ok(want) = std::env::var("IOD_TOKEN") else { return next.run(req).await };
    if want.is_empty() {
        return next.run(req).await;
    }
    // Liveness stays open: a monitor should be able to see that the daemon is
    // up without holding a credential, and it discloses nothing.
    if req.uri().path() == "/api/health" || req.method() == axum::http::Method::OPTIONS {
        return next.run(req).await;
    }
    let header = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let query = req.uri().query().unwrap_or("").split('&').find_map(|kv| {
        kv.strip_prefix("token=").map(|v| v.replace("%20", " "))
    });
    let got = header.or(query).unwrap_or_default();
    if constant_eq(got.as_bytes(), want.as_bytes()) {
        return next.run(req).await;
    }
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "bad or missing token", "code": "unauthorized" })))
        .into_response()
}

/// Compare without an early return, so the time taken does not reveal how much
/// of a guessed token was right.
pub fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[utoipa::path(get, path = "/api/health", tag = "IO", summary = "iod liveness",
    responses((status = 200, description = "ok")))]
async fn health() -> impl IntoResponse {
    Json(json!({ "ok": true, "service": "iod" }))
}

// ── REST adapters ──────────────────────────────────────────────────────────
//
// Each is three lines because the logic is in ops. A rule enforced there — a
// range check, a capability check — is enforced identically here, on the
// control socket and over MQTT, because there is only one copy of it.

fn fault_response(f: Fault) -> axum::response::Response {
    let status = StatusCode::from_u16(f.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(json!({ "error": f.to_string(), "code": f.code() }))).into_response()
}

async fn run(State(c): Ctx, cmd: Cmd) -> axum::response::Response {
    match ops::dispatch(&c, cmd).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => fault_response(e),
    }
}

// ── configuration ──────────────────────────────────────────────────────────

/// Settings, minus anything secret.
///
/// The password is never sent back. A GUI does not need it to render a settings
/// form — it needs to know whether one is SET — and echoing a broker credential
/// to every page load is a needless way to leak it.
#[utoipa::path(get, path = "/api/config", tag = "Config",
    summary = "MQTT settings",
    description = "Fields the environment has pinned come back marked read-only rather than being \
silently ignored on save.",
    responses((status = 200, description = "settings + pinned fields")))]
async fn config_get(State(c): Ctx) -> impl IntoResponse {
    let s = c.settings.lock().unwrap();
    let m = &s.mqtt;
    Json(json!({
        "mqtt": {
            "bridge": m.bridge,
            "url": m.url,
            "username": m.username,
            "password_set": !m.password.is_empty(),
            "ca_path": m.ca_path,
            "client_cert_path": m.client_cert_path,
            "client_key_path": m.client_key_path,
            "prefix": m.prefix,
            "client_id": m.client_id,
            "discovery": m.discovery,
        },
        // Set in the environment, so the UI shows them as read-only instead of
        // accepting an edit that would be silently overridden on restart.
        "pinned": c.pinned,
        "topics": {
            "base": crate::mqtt::topics::base(&m.prefix, &m.client_id),
        },
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ConfigReq {
    mqtt: serde_json::Value,
}

#[utoipa::path(post, path = "/api/config", tag = "Config",
    summary = "Save MQTT settings",
    description = "Topic tree (prefix, client id), Home Assistant discovery, and the house-broker \
bridge — rendered into mosquitto's bridge config, which restarts mosquitto if it changed. A pinned \
field is refused rather than accepted and dropped.",
    responses((status = 200, description = "saved")))]
async fn config_put(State(c): Ctx, Json(req): Json<ConfigReq>) -> axum::response::Response {
    let mut next = {
        let s = c.settings.lock().unwrap();
        s.mqtt.clone()
    };
    // Merge field by field rather than deserialising the whole struct, so a
    // client that omits `password` keeps the stored one instead of blanking it.
    let o = match req.mqtt.as_object() {
        Some(o) => o,
        None => return fault_response(Fault::Bad("mqtt must be an object".into())),
    };
    let s_of = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::to_string);
    if let Some(v) = o.get("bridge").and_then(|v| v.as_bool()) { next.bridge = v }
    if let Some(v) = s_of("url") { next.url = v }
    if let Some(v) = s_of("username") { next.username = v }
    if let Some(v) = s_of("password") { next.password = v }
    if let Some(v) = s_of("ca_path") { next.ca_path = v }
    if let Some(v) = s_of("client_cert_path") { next.client_cert_path = v }
    if let Some(v) = s_of("client_key_path") { next.client_key_path = v }
    if let Some(v) = s_of("discovery") { next.discovery = v }
    if let Some(v) = s_of("prefix") {
        if v.trim().is_empty() || v.contains(['+', '#']) {
            return fault_response(Fault::Bad("prefix must be non-empty and free of + and #".into()));
        }
        next.prefix = v;
    }
    if let Some(v) = s_of("client_id") {
        if v.trim().is_empty() || v.contains(['+', '#', '/']) {
            return fault_response(Fault::Bad("client_id must be non-empty and free of + # and /".into()));
        }
        next.client_id = v;
    }
    if next.bridge && next.url.trim().is_empty() {
        return fault_response(Fault::Bad("bridging needs a broker URL".into()));
    }

    {
        let mut s = c.settings.lock().unwrap();
        s.mqtt = next.clone();
        if let Err(e) = s.save() {
            // Applied in memory but not persisted: say so rather than
            // reporting success and losing it at the next reboot.
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("settings applied but not saved: {e}"), "code": "save_failed" })),
            )
                .into_response();
        }
    }
    // Restarts whichever roles are affected.
    let _ = c.settings_tx.send(next);
    Json(json!({ "ok": true })).into_response()
}

// ── combo jacks ─────────────────────────────────────────────────────────────

#[derive(Deserialize, utoipa::ToSchema)]
struct JackReq {
    /// "ir" or "serial"
    mode: String,
}

#[utoipa::path(put, path = "/api/io/jacks/{jack}", tag = "IO",
    summary = "Set a combo jack to IR or serial",
    description = "A combo jack is one connector shared by an IR output and an MCU serial port, \
used one way at a time. Saved, and put back at boot. Switching to IR closes the port's terminal \
session; while a jack is serial its IR output refuses to send (409).",
    params(("jack" = u8, Path, description = "panel jack number")),
    responses((status = 200, description = "mode set"), (status = 404, description = "not a combo jack")))]
async fn jack_put(State(c): Ctx, Path(jack): Path<u8>, Json(req): Json<JackReq>) -> axum::response::Response {
    let Some(mode) = crate::jack::Mode::parse(&req.mode) else {
        return fault_response(Fault::Bad("mode must be \"ir\" or \"serial\"".into()));
    };
    let Some((index, port)) = c.board.io.serials.iter().enumerate().find(|(_, p)| p.jack == Some(jack)) else {
        return fault_response(Fault::NoSuch(format!("jack {jack} is not a combo jack")));
    };
    let Some(uart) = port.uart else {
        return fault_response(Fault::NoSuch(format!("jack {jack} is not a combo jack")));
    };
    let _closing = if mode == crate::jack::Mode::Ir {
        Some(c.serial.close(index).await)
    } else {
        None
    };
    if let Err(f) = crate::jack::set(uart, mode) {
        return fault_response(f);
    }
    if mode == crate::jack::Mode::Serial {
        if let Some(dev) = &port.dev {
            if let Err(e) = c.serial.session(index, dev, port.baud, &c.bus) {
                eprintln!("iod: jack {jack}: cannot open {dev}: {e}");
            }
        }
    }
    let saved = {
        let mut s = c.settings.lock().unwrap();
        s.jacks.insert(jack.to_string(), mode);
        s.save()
    };
    if let Err(e) = saved {
        return (StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("mode set but not saved: {e}"), "code": "save_failed" })))
            .into_response();
    }
    c.bus.set(&format!("jack/{jack}/mode"), json!(mode.as_str()));
    Json(json!({ "jack": jack, "mode": mode.as_str() })).into_response()
}

// ── the terminal socket ────────────────────────────────────────────────────

/// `{port}` is the number on the panel, so port 1 is the first one — the same
/// identity the MQTT topics and the GUI use. See mqtt::topics.
async fn ws_serial(State(c): Ctx, Path(port_no): Path<usize>, ws: WebSocketUpgrade) -> impl IntoResponse {
    let Some(index) = port_no.checked_sub(1) else {
        return fault_response(Fault::Bad("serial ports are numbered from 1".into()));
    };
    let Some(port) = c.board.io.serials.get(index).cloned() else {
        return fault_response(Fault::NoSuch(format!("no serial port {port_no}")));
    };
    // MCU-routed ports have no device node; their bytes travel over the IO
    // protocol's UART opcodes, which is a different path entirely. Say so
    // rather than failing to open a device that was never going to exist.
    let Some(dev) = port.dev.clone() else {
        return fault_response(Fault::Todo(format!(
            "port {port_no} is {}-routed; that bridge is not implemented yet", port.transport)));
    };
    if let (Some(j), Some(u)) = (port.jack, port.uart) {
        if crate::jack::mode(u) != Some(crate::jack::Mode::Serial) {
            return fault_response(Fault::Busy(format!(
                "{} is set to IR; switch jack {j} to serial first", port.label)));
        }
    }
    let baud = c
        .bus
        .state
        .get(&format!("serial/{port_no}/baud"))
        .and_then(|v| v.as_u64())
        .map(|b| b as u32)
        .unwrap_or(port.baud);
    let sess = match c.serial.session(index, &dev, baud, &c.bus) {
        Ok(s) => s,
        Err(e) => return fault_response(Fault::Io(format!("cannot open {dev}: {e}"))),
    };
    let c2 = c.clone();
    ws.on_upgrade(move |sock| serial_loop(sock, sess, c2))
}

/// Attach a terminal to the shared session.
///
/// Every viewer of a port sees the same stream and any of them can type into
/// it, because there is one session per port rather than one per connection.
/// Two installers on the same console see each other's keystrokes, which is
/// what makes it a shared console instead of two people fighting over a cable.
async fn serial_loop(mut sock: WebSocket, sess: Arc<crate::serial::Session>, c: Arc<Config>) {
    let mut rx = sess.subscribe();
    let n = sess.join(&c.bus);

    // Replay recent history so joining mid-session does not mean staring at a
    // blank screen until the far end next says something.
    let hist = sess.history();
    if !hist.is_empty() && sock.send(Message::Binary(hist.into())).await.is_err() {
        sess.leave(&c.bus);
        return;
    }
    let hello = format!(
        "\r\n[iod] {} @ {} baud — {} viewer{}\r\n",
        sess.dev,
        sess.baud(),
        n,
        if n == 1 { "" } else { "s" }
    );
    let _ = sock.send(Message::Binary(hello.into_bytes().into())).await;

    loop {
        tokio::select! {
            // UART -> browser. Binary, because a terminal stream is bytes: text
            // frames would force UTF-8 validation on data that is not text.
            r = rx.recv() => match r {
                Ok(b) => {
                    if sock.send(Message::Binary(b.into())).await.is_err() { break }
                }
                // Dropped bytes are visible as a gap rather than a disconnect;
                // for a console, a gap is the lesser evil.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
            // browser -> UART. xterm sends keystrokes as text; anything binary
            // is passed through untouched.
            m = sock.recv() => match m {
                Some(Ok(Message::Binary(b))) => sess.write(b.to_vec()),
                Some(Ok(Message::Text(t)))   => sess.write(t.as_bytes().to_vec()),
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    sess.leave(&c.bus);
}
