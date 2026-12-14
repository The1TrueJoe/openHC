//! The command core: every IO operation, defined exactly once.
//!
//! There are three ways into this box — REST, the control WebSocket and MQTT —
//! and there must not be three implementations of "turn on relay 2". Each of
//! those is a thin adapter that parses its own wire format into a [`Cmd`],
//! calls [`dispatch`], and formats the result. Range checks, capability checks,
//! event publication and the MCU conversation all live here, so a fix applies
//! to every surface at once and no transport can quietly acquire its own rules.
use crate::{board::Backend, Config};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// A failure with enough structure that each transport can render it its own
/// way: HTTP wants a status, MQTT wants a short code, the control socket wants
/// both plus a human string.
#[derive(Debug)]
pub enum Fault {
    /// The board has no such thing at all.
    NoSuch(String),
    /// The board has one, but not that index / not those arguments.
    Bad(String),
    /// The kernel is not offering this board's IO lines. iod has no other way
    /// to reach them; the payload says what to go and look at.
    NoChip(String),
    /// A real path that is not built yet. Distinct from NoSuch so a UI can say
    /// "not yet" instead of "you do not have this".
    Todo(String),
    /// A local device would not open or would not talk.
    Io(String),
    /// The thing is in use another way (a combo jack in the other mode).
    Busy(String),
}

impl Fault {
    pub fn code(&self) -> &'static str {
        match self {
            Fault::NoSuch(_) => "no_such",
            Fault::Bad(_) => "bad_request",
            Fault::NoChip(_) => "no_chip",
            Fault::Todo(_) => "not_implemented",
            Fault::Io(_) => "io_error",
            Fault::Busy(_) => "busy",
        }
    }
    pub fn status(&self) -> u16 {
        match self {
            Fault::NoSuch(_) => 404,
            Fault::Bad(_) => 400,
            Fault::NoChip(_) => 503,
            Fault::Todo(_) => 501,
            Fault::Io(_) => 502,
            Fault::Busy(_) => 409,
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fault::NoSuch(s) | Fault::Bad(s) | Fault::Todo(s) | Fault::Io(s) | Fault::Busy(s) => {
                write!(f, "{s}")
            }
            Fault::NoChip(s) => write!(f, "no GPIO lines named relay1/contact1 — {s}"),
        }
    }
}

pub type Out = Result<Value, Fault>;

/// Which emitter to fire. The front blaster is NOT "jack 7" — it is an internal
/// emitter with no socket on the back, and numbering it after the jacks would
/// send somebody looking for a seventh connector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IrTarget {
    /// Rear jack, as labelled: 1..=ir_out.
    Jack(u8),
    Front,
}

impl<'de> serde::Deserialize<'de> for IrTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        if let Some(n) = v.as_u64() {
            return u8::try_from(n).map(IrTarget::Jack).map_err(|_| D::Error::custom("jack out of range"));
        }
        match v.as_str() {
            Some(s) if s.eq_ignore_ascii_case("front") => Ok(IrTarget::Front),
            Some(s) => s.parse::<u8>().map(IrTarget::Jack)
                .map_err(|_| D::Error::custom(format!("unknown IR target {s:?}; expected a jack number or \"front\""))),
            None => Err(D::Error::custom("IR target must be a jack number or \"front\"")),
        }
    }
}

impl IrTarget {
    /// How this target is written on the wire and in a topic.
    pub fn label(self) -> String {
        match self {
            IrTarget::Front => "front".into(),
            IrTarget::Jack(n) => n.to_string(),
        }
    }

    /// Validate against this board's geometry.
    fn index(self, io: &crate::board::Io) -> Result<u8, Fault> {
        match self {
            IrTarget::Front => {
                if io.ir_blaster == 0 {
                    return Err(Fault::NoSuch("this board has no front blaster".into()));
                }
                Ok(io.ir_out)
            }
            IrTarget::Jack(n) => {
                if n == 0 || n > io.ir_out {
                    return Err(Fault::Bad(format!("no IR jack {n} (1..{})", io.ir_out)));
                }
                Ok(n - 1)
            }
        }
    }
}

/// Everything iod can be asked to do.
///
/// `#[serde(tag = "op")]` makes the control socket's wire format simply this
/// enum: `{"op":"relay.set","index":1,"on":true}`.
#[derive(Deserialize, Debug)]
#[serde(tag = "op")]
pub enum Cmd {
    #[serde(rename = "capabilities")]
    Capabilities,
    #[serde(rename = "mcu.info")]
    McuInfo,
    /// Drive a front-panel LED. `level` omitted means full brightness, which
    /// is what an on/off caller wants without knowing max_brightness.
    #[serde(rename = "led.set")]
    LedSet {
        name: String,
        #[serde(default)]
        on: Option<bool>,
        #[serde(default)]
        level: Option<u32>,
    },
    #[serde(rename = "led.list")]
    LedList,
    /// Pulse the microcontroller's reset line.
    ///
    /// Needed because the MCU CAN be wedged by a malformed request — it was,
    /// by an IR payload — and when it is, every relay, contact and IR call
    /// fails until it is reset. Without this the only cure is a power cycle,
    /// which on a controller in a rack is a site visit.
    #[serde(rename = "mcu.reset")]
    McuReset,
    /// Report the stock-restore state: whether openHC's MFH item is present and
    /// the box can be returned to stock from software. Read-only — safe to poll.
    #[serde(rename = "restore.status")]
    RestoreStatus,
    /// Return the controller to stock: reverse openHC's one MFH item and hand p1
    /// to CEFDK's recovery kernel. ONE-WAY and the box reboots; the caller must
    /// pass `confirm: true` so a stray topic or click cannot wipe a controller.
    #[serde(rename = "restore.stock")]
    RestoreStock {
        #[serde(default)]
        confirm: bool,
    },
    #[serde(rename = "contact.get")]
    ContactGet,
    #[serde(rename = "relay.get")]
    RelayGet,
    #[serde(rename = "relay.set")]
    RelaySet { index: u8, on: bool },
    #[serde(rename = "relay.toggle")]
    RelayToggle { index: u8 },
    #[serde(rename = "ir.send")]
    IrSend {
        port: IrTarget,
        pronto: String,
        #[serde(default = "one")]
        repeat: u8,
    },
    #[serde(rename = "serial.list")]
    SerialList,
    /// The whole state mirror. Cheap — served from memory, never the MCU.
    #[serde(rename = "state.get")]
    StateGet,
    /// Change a port's line rate. Applies to the shared session, so every
    /// viewer moves together — a serial console at two different bauds is not
    /// a thing that can exist.
    #[serde(rename = "serial.baud")]
    SerialBaud { index: usize, baud: u32 },
    /// Drive DTR or RTS on a port whose connector carries them (`modem`).
    /// Dropping DTR is how a line-powered accessory is power-cycled.
    #[serde(rename = "serial.line")]
    SerialLine { index: usize, line: SerialLine, on: bool },
    /// Write to a port without holding a serial WebSocket open. Handy for
    /// automation: send one command string to a projector and walk away.
    #[serde(rename = "serial.write")]
    SerialWrite {
        index: usize,
        data: String,
        /// Interpret `data` as space-separated hex bytes instead of text.
        #[serde(default)]
        hex: bool,
        /// Interpret `data` as base64 — the same encoding `serial/N/rx` events
        /// use, so a consumer can echo back exactly what it received without
        /// having to know whether the bytes happened to be valid text.
        #[serde(default)]
        b64: bool,
    },
    /// Drive the on-panel web view, when one is running. openHC only delivers
    /// the keystroke/URL; a control system on top (Home Assistant, a handheld
    /// remote) decides what the buttons mean. Each echoes one line into the
    /// view's control FIFO (packages/webview); on a board with
    /// no view, or with the view switched off, the command reports that rather
    /// than doing anything — see [`display_write`].
    #[serde(rename = "display.key")]
    DisplayKey { key: String },
    #[serde(rename = "display.text")]
    DisplayText { text: String },
    #[serde(rename = "display.url")]
    DisplayUrl { url: String },
    #[serde(rename = "display.reload")]
    DisplayReload,
}
#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SerialLine {
    Dtr,
    Rts,
}

fn one() -> u8 {
    1
}
pub async fn dispatch(c: &Arc<Config>, cmd: Cmd) -> Out {
    match cmd {
        Cmd::Capabilities => Ok(capabilities(c)),
        Cmd::McuInfo => mcu_info(c).await,
        Cmd::McuReset => mcu_reset(c).await,
        Cmd::RestoreStatus => restore_status().await,
        Cmd::RestoreStock { confirm } => restore_stock(confirm).await,
        Cmd::LedList => Ok(json!({ "leds": crate::led::list() })),
        Cmd::LedSet { name, on, level } => led_set(c, &name, on, level).await,
        Cmd::ContactGet => contacts(c).await,
        Cmd::RelayGet => relays(c).await,
        Cmd::RelaySet { index, on } => relay_write(c, index, Some(on)).await,
        Cmd::RelayToggle { index } => relay_write(c, index, None).await,
        Cmd::IrSend { port, pronto, repeat } => ir_send(c, port, &pronto, repeat).await,
        Cmd::SerialList => Ok(json!({ "serials": c.board.io.serials })),
        Cmd::StateGet => Ok(c.bus.state.doc()),
        Cmd::SerialBaud { index, baud } => serial_baud(c, index, baud),
        Cmd::SerialWrite { index, data, hex, b64 } => serial_write(c, index, &data, hex, b64),
        Cmd::SerialLine { index, line, on } => serial_line(c, index, line, on),
        Cmd::DisplayKey { key } => display_write(&format!("key {}", one_line(&key))).await,
        Cmd::DisplayText { text } => display_write(&format!("text {}", one_line(&text))).await,
        Cmd::DisplayUrl { url } => display_write(&format!("url {}", one_line(&url))).await,
        Cmd::DisplayReload => display_write("reload").await,
    }
}

/// Path to the return-to-stock helper. Present only on boards whose `ohc.features`
/// has `restore` (the EA family and the HC-800); absent elsewhere, which is how
/// the UI knows not to offer the control.
const RESTORE_BIN: &str = "/opt/ohc/bin/restore";

/// Read-only: is a software return-to-stock available here, and what does the boot
/// chain currently say (the EA's MFH, the HC-800's menu.lst)? Shells out to
/// `restore status` and passes its stdout through.
pub async fn restore_status() -> Out {
    if !std::path::Path::new(RESTORE_BIN).exists() {
        return Ok(json!({ "available": false, "reason": "no restore support on this board" }));
    }
    let out = tokio::process::Command::new(RESTORE_BIN)
        .arg("status")
        .output()
        .await
        .map_err(|e| Fault::Io(format!("restore: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let openhc = text.contains("state: openHC");
    Ok(json!({
        "available": true,
        "openhc": openhc,          // true = openHC's boot entry present (restorable)
        "detail": text.trim(),
    }))
}

/// Destructive, one-way: `restore stock` hands the box to Control4's own
/// factory recovery (EA: MFH revert + p1 reimage; HC-800: a one-shot GRUB entry
/// into the factory restore). Requires `confirm: true`. Spawned DETACHED so this call returns
/// before the box reboots itself out from under the connection.
async fn restore_stock(confirm: bool) -> Out {
    if !confirm {
        return Err(Fault::NoSuch(
            "restore.stock needs confirm:true — this wipes the controller back to stock".into(),
        ));
    }
    if !std::path::Path::new(RESTORE_BIN).exists() {
        return Err(Fault::NoSuch("no restore support on this board".into()));
    }
    // Detached: `stock` stages the one-shot restore and reboots the box, so we must
    // not wait on it.
    std::process::Command::new(RESTORE_BIN)
        .arg("stock")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Fault::Io(format!("restore stock: {e}")))?;
    Ok(json!({ "started": true, "note": "returning to stock; the controller will reboot" }))
}

/// The on-panel view's control FIFO. The default matches the webview's own
/// (packages/webview); `OHC_DISPLAY_CTL` overrides both, so set
/// it in one place and iod and the view stay in lockstep.
fn display_ctl_path() -> String {
    std::env::var("OHC_DISPLAY_CTL").unwrap_or_else(|_| "/run/ohc-display.ctl".into())
}

/// Collapse a payload to a single FIFO line. The control protocol is one command
/// per line, so a stray newline in an MQTT payload must not smuggle in a second.
fn one_line(s: &str) -> String {
    s.trim().replace(['\n', '\r'], " ")
}

/// Echo one line into the on-panel view's control FIFO.
///
/// Opened NON-BLOCKING on purpose: a FIFO open for write blocks until a reader
/// appears, so if no view is running that open would park iod forever. O_NONBLOCK
/// makes it fail immediately with ENXIO instead, which we turn into a plain "not
/// running" — the command simply did not land, and iod stays responsive. A
/// missing FIFO (ENOENT) means this board has no on-panel view at all.
async fn display_write(line: &str) -> Out {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = display_ctl_path();
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&path)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ENXIO) => {
                Fault::Todo("on-panel view is not running — enable it from the web UI".into())
            }
            Some(libc::ENOENT) => Fault::NoSuch("this board has no on-panel view".into()),
            _ => Fault::Io(format!("open {path}: {e}")),
        })?;
    f.write_all(line.as_bytes())
        .and_then(|_| f.write_all(b"\n"))
        .map_err(|e| Fault::Io(format!("write {path}: {e}")))?;
    Ok(json!({ "sent": line }))
}

/// Everything a client needs to draw the UI, and nothing it does not.
///
/// A thing with nothing behind it does not appear: a board with no relays gets
/// no `relays` key at all, so a client renders straight from this document
/// without special-casing each model.
pub fn capabilities(c: &Arc<Config>) -> Value {
    let io = &c.board.io;
    let mut v = json!({
        "board":    c.board.model,
        "hostname": c.board.hostname,
        "backend":  io.backend,
        "io_via": "gpio",
        "gpio_chip": crate::gpio_io::CHIP_LABEL,
        // ANSWERING, not merely present: a wedged part leaves the chip
        // registered, and reporting that as linked sends people to the wrong
        // place. `mcu_present` is the other half of the distinction.
        "mcu_linked": c.bus.state.get("mcu/link")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        "mcu_present": c.gpio_io,
    });
    let m = v.as_object_mut().unwrap();
    if io.ir_total() > 0 {
        m.insert("ir".into(), json!({
            "out": io.ir_out,
            "blaster": io.ir_blaster,
            "total": io.ir_total(),
            // Combo jacks: one connector, IR or serial at a time.
            "combo": io.ir_combo,
            "jacks": io.serials.iter().enumerate()
                .filter_map(|(i, p)| Some(json!({
                    "jack": p.jack?,
                    "label": p.label,
                    "serial": crate::mqtt::topics::label(i),
                    "mode": p.uart.and_then(crate::jack::mode).map(|m| m.as_str()),
                })))
                .collect::<Vec<_>>(),
            "receiver": io.ir_in,
            // The front panel carries both, and they share a topic prefix.
            "front": {
                "send": io.ir_blaster > 0,
                "receive": io.ir_in > 0,
                "topics": { "send": "ir/front/send", "rx": "ir/front/rx" },
            },
            // Which node drives each port, so a client can say how to do the
            // same thing with ir-ctl.
            "via": if c.ir_lirc { "lirc" } else { "none" },
            "devices": crate::lirc::devices()
                .iter()
                .filter(|d| d.name.starts_with("openHC IR"))
                .map(|d| json!({
                    "name": d.name,
                    "device": d.stable().display().to_string(),
                    "node": d.path.display().to_string(),
                }))
                .collect::<Vec<_>>(),
        }));
    }
    // NO health/sensor data here: telemetry is sysmond's (its own MQTT topics
    // under <base>/state/health/*, and REST for history). iod's surface is IO.
    let leds = crate::led::list();
    if !leds.is_empty() {
        // Panel LEDs are not board.env geometry — they are whatever the kernel
        // registered, so this reports what is actually there.
        m.insert("leds".into(), json!(leds));
    }
    if io.relays > 0 {
        m.insert("relays".into(), json!({ "count": io.relays }));
    }
    if io.contacts > 0 {
        m.insert("contacts".into(), json!({ "count": io.contacts }));
    }
    if !io.serials.is_empty() {
        // Each port carries its own permitted rates; see SerialPort::bauds.
        m.insert("serials".into(), json!(io.serials));
    }
    // NO audio here either: that is audiod's, with its own REST (/audio/api
    // via webd) and MQTT (<base>/state/audio/*).
    v
}

/// What is carrying this board's IO. iod cannot ask the part who it is — the
/// driver owns the link — so this reports the chip and what the driver declares.
async fn mcu_info(c: &Arc<Config>) -> Out {
    Ok(json!({
        "via": "gpio",
        "chip": crate::gpio_io::CHIP_LABEL,
        "present": c.gpio_io,
        "part": c.board.io.mcu_part,
        "tty": c.board.io.mcu_tty,
        "baud": c.board.io.mcu_baud,
        "online": c.board.io.mcu_online,
        "declared_by": c.board.io.declared_by,
        "note": "the kernel driver owns the link; identify is not reachable from here",
    }))
}

/// Can this board's relays and contacts actually be reached?
///
/// Where the lines COME from differs per board and nothing below this cares;
/// only the diagnosis does, because "the driver did not bind" and "the pins
/// are still muxed to the video port" send you to very different places.
fn io_ready(c: &Arc<Config>) -> Result<(), Fault> {
    match c.board.io.backend {
        _ if c.gpio_io => Ok(()),
        Backend::None => Err(Fault::NoSuch("no IO on this board".into())),
        Backend::Mcu => Err(Fault::NoChip(match c.board.io.mcu_online {
            Some(false) => format!(
                "{} is bound on {} but the microcontroller is not answering it",
                crate::gpio_io::CHIP_LABEL,
                c.board.io.mcu_tty.as_deref().unwrap_or("its port")
            ),
            Some(true) => format!(
                "{} is answering but registered no gpiochip for this board",
                crate::gpio_io::CHIP_LABEL
            ),
            None => format!(
                "{} has not bound the IO microcontroller: the board's firmware node (device tree / ACPI table) is missing or the probe failed — see dmesg",
                crate::gpio_io::CHIP_LABEL
            ),
        })),
        Backend::Gpio => Err(Fault::NoChip(
            "this board names them in its device tree — check gpio-line-names, and that the pin-mux ran".into(),
        )),
    }
}

/// Set an LED and mirror the result, the same way a relay does.
async fn led_set(c: &Arc<Config>, name: &str, on: Option<bool>, level: Option<u32>) -> Out {
    let want = match (on, level) {
        (_, Some(l)) => Some(l),
        (Some(true), None) => None,     // None = full, resolved against max
        (Some(false), None) => Some(0),
        (None, None) => return Err(Fault::Bad("led.set needs `on` or `level`".into())),
    };
    let slug = name.to_string();
    let now = tokio::task::spawn_blocking(move || crate::led::set(&slug, want))
        .await
        .map_err(|e| Fault::Io(e.to_string()))?
        .map_err(|e| Fault::Io(e.to_string()))?;
    c.bus.set(&format!("led/{name}"), json!(now));
    Ok(json!({ "name": name, "brightness": now }))
}

/// Does the part behind the chip answer? A read on this chip is a round trip to
/// the microcontroller, and a wedged part leaves the chip registered with every
/// read failing.
async fn alive(c: &Arc<Config>) -> bool {
    if !c.gpio_io {
        return false;
    }
    let has_contact = c.board.io.contacts > 0;
    let has_relay = c.board.io.relays > 0;
    // Copied out before the closure: the blocking task outlives this borrow of
    // `c`, so reaching through it inside would not compile.
    let low = c.board.io.contacts_active_low;
    // A relay first: the driver reads it live, where a contact comes from its
    // poller's cache and can still answer for a moment after the part stopped.
    tokio::task::spawn_blocking(move || {
        if has_relay {
            crate::gpio_io::relay_get(0).is_ok()
        } else if has_contact {
            crate::gpio_io::contact_get(0, low).is_ok()
        } else {
            false
        }
    })
    .await
    .unwrap_or(false)
}

/// The IO microcontroller's driver, and the serdev device it binds.
const MCU_DRIVER: &str = "/sys/bus/serial/drivers/ohc-iomcu";

/// The port the driver is on: a serdev device (serial0-0, the HC-800) or, where
/// it is a line discipline, a tty (ttyS1, the EA family). The driver publishes
/// it while bound; once unbound, the firmware node's compatible still finds a
/// serdev device, and the board's udev rule (/dev/ohc/io-mcu) the tty.
fn mcu_device() -> Option<String> {
    if let Ok(port) = std::fs::read_to_string("/sys/class/ohc/iomcu/port") {
        return Some(port.trim().to_string());
    }
    if let Ok(tty) = std::fs::canonicalize("/dev/ohc/io-mcu") {
        return tty.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    std::fs::read_dir("/sys/bus/serial/devices").ok()?.flatten().find_map(|e| {
        let alias = std::fs::read_to_string(e.path().join("modalias")).unwrap_or_default();
        alias
            .contains("control4,io-mcu")
            .then(|| e.file_name().to_string_lossy().into_owned())
    })
}

/// gpio-ohc-iomcu's line discipline (N_DEVELOPMENT).
const N_OHC_IOMCU: i32 = 29;

/// Unbind or bind where the driver is a line discipline: TIOCSETD on its tty.
/// ldattach holds the port open, so the discipline outlives this fd.
#[cfg(target_os = "linux")]
fn set_ldisc(tty: &str, ldisc: i32) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(format!("/dev/{tty}"))?;
    let ldisc: libc::c_int = ldisc;
    // SAFETY: TIOCSETD reads one int from the pointer, which outlives the call.
    if unsafe { libc::ioctl(f.as_raw_fd(), libc::TIOCSETD, &ldisc as *const libc::c_int) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_ldisc(_tty: &str, _ldisc: i32) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Unbind (false) or bind (true) the driver from the part's port.
fn mcu_bind(device: &str, bind: bool) -> std::io::Result<()> {
    if device.starts_with("tty") {
        set_ldisc(device, if bind { N_OHC_IOMCU } else { 0 /* N_TTY */ })
    } else {
        std::fs::write(format!("{MCU_DRIVER}/{}", if bind { "bind" } else { "unbind" }), device)
    }
}

/// Wait for the driver to say the part answered (it identifies it at bind).
async fn mcu_online(within: Duration) -> bool {
    let until = std::time::Instant::now() + within;
    while std::time::Instant::now() < until {
        if std::fs::read_to_string("/sys/class/ohc/iomcu/online").is_ok_and(|v| v.trim() == "1") {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Hold the MCU in reset briefly, then let it run.
///
/// With the driver unbound. Out of reset the part sits in the TI bootloader,
/// which autobauds on the first bytes it hears: a bound driver's contact poll
/// gets there before any knock, and after that the part answers nothing. Bound
/// again, the driver knocks first and starts the application (ohc_bringup).
///
/// The line is the one the DT names `io_reset`. Where the io-mcu node takes it
/// as `reset-gpios` the driver pulses it on bind if the part is silent, so iod
/// only rebinds; the same where no line is named (the HC-800, whose ACPI _RST
/// the driver calls). Otherwise iod claims it once and keeps it: released, the
/// line could fall back to holding the part in reset.
async fn mcu_reset(c: &Arc<Config>) -> Out {
    let line = crate::gpio::find_line("io_reset").ok();
    let device = mcu_device()
        .ok_or_else(|| Fault::NoSuch("no IO microcontroller port: no serdev device, no /dev/ohc/io-mcu".into()))?;
    let by_driver = line.as_ref().is_none_or(|l| l.kernel_owned);

    if let (false, Some(line)) = (by_driver, &line) {
        let mut held = c.io_reset.lock().unwrap();
        if held.is_none() {
            *held = Some(
                crate::gpio::Line::request_output(&line.chip, line.offset, true)
                    .map_err(|e| Fault::Io(format!("cannot claim the reset line: {e}")))?,
            );
        }
    }

    // Not bound (a failed earlier attempt) is fine; the bind below is what counts.
    let _ = mcu_bind(&device, false);
    let pulsed = if by_driver {
        Ok(())
    } else {
        let held = c.io_reset.lock().unwrap();
        let l = held.as_ref().expect("claimed above");
        let low = l.set(false);
        std::thread::sleep(Duration::from_millis(200));
        // Released whatever happened above: never leave the part in reset.
        low.and(l.set(true))
    };
    let bound = mcu_bind(&device, true);
    pulsed.map_err(|e| Fault::Io(format!("cannot drive the reset line: {e}")))?;
    bound.map_err(|e| Fault::Io(format!("cannot bind {device} to the IO driver again: {e}")))?;

    // Bring-up and identify take a second or so; the gpiochip comes after.
    // Then through the gpiochip: the same path every relay and contact read
    // takes, so a pass means the thing callers use is working.
    let mut answering = mcu_online(Duration::from_secs(4)).await;
    if answering {
        answering = false;
        for _ in 0..6 {
            if alive(c).await {
                answering = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    c.bus.set("mcu/link", json!(answering));
    let mut out = json!({
        "reset": true,
        "chip": line.as_ref().map(|l| l.chip.clone()),
        "line": line.as_ref().map(|l| l.offset),
        "reset_by": if by_driver { "driver" } else { "iod" }, "device": device,
        "answering": answering,
    });
    if !answering {
        out["note"] = json!("the part did not answer after a reset; it may need a power cycle");
    }
    Ok(out)
}

async fn contacts(c: &Arc<Config>) -> Out {
    let n = c.board.io.contacts;
    if n == 0 {
        return Err(Fault::NoSuch("this board has no contacts".into()));
    }
    io_ready(c)?;
    let low = c.board.io.contacts_active_low;
    let mask = tokio::task::spawn_blocking(move || crate::gpio_io::contacts_mask(n, low))
        .await
        .map_err(|e| Fault::Io(e.to_string()))?
        .map_err(|e| Fault::Io(e.to_string()))?;
    // Bit N = contact N; 1 = CLOSED.
    let closed: Vec<bool> = (0..n).map(|i| mask >> i & 1 == 1).collect();
    Ok(json!({ "mask": mask, "closed": closed, "via": "gpio" }))
}

async fn relays(c: &Arc<Config>) -> Out {
    let n = c.board.io.relays;
    if n == 0 {
        return Err(Fault::NoSuch("this board has no relays".into()));
    }
    io_ready(c)?;
    // iod is a client of the chip, exactly as gpioget is.
    let on = tokio::task::spawn_blocking(move || {
        (0..n).map(crate::gpio_io::relay_get).collect::<Result<Vec<bool>, _>>()
    })
    .await
    .map_err(|e| Fault::Io(e.to_string()))?
    .map_err(|e| Fault::Io(e.to_string()))?;
    Ok(json!({ "count": n, "on": on, "via": "gpio" }))
}

/// Set (`Some`) or toggle (`None`). One function because the only difference is
/// which link call runs — the checks and the event that follows are identical.
async fn relay_write(c: &Arc<Config>, index: u8, on: Option<bool>) -> Out {
    let n = c.board.io.relays;
    if n == 0 {
        return Err(Fault::NoSuch("this board has no relays".into()));
    }
    if index >= n {
        return Err(Fault::Bad(format!("relay {index} does not exist (0..{})", n - 1)));
    }
    io_ready(c)?;
    // The kernel driver reads before it toggles, so a set is idempotent here
    // for the same reason it is for any other GPIO line.
    let now = tokio::task::spawn_blocking(move || match on {
        Some(want) => crate::gpio_io::relay_set(index, want),
        None => crate::gpio_io::relay_toggle(index),
    })
    .await
    .map_err(|e| Fault::Io(e.to_string()))?
    .map_err(|e| Fault::Io(e.to_string()))?;
    // Relay position is STATE, not an event: it has a value at every instant
    // and a client that missed the change is wrong until the next one. Record
    // it so a new client is told on connect, and so the one that did not press
    // the button learns it changed.
    c.bus.set(&format!("relay/{}", crate::mqtt::topics::label(index as usize)), json!(now));
    Ok(json!({ "index": index, "on": now }))
}

async fn ir_send(c: &Arc<Config>, target: IrTarget, pronto: &str, _repeat: u8) -> Out {
    if c.board.io.ir_total() == 0 {
        return Err(Fault::NoSuch("this board has no IR outputs".into()));
    }
    // Validate the target against the board before looking for a device, so a
    // bad jack number says "no IR jack 9" rather than "no lirc device named…".
    target.index(&c.board.io)?;
    let (carrier_hz, durations) = crate::ir::parse_pronto(pronto)?;
    let n = durations.len();
    let dev = crate::ir::emitter(target)?;
    let path = dev.path.clone();
    tokio::task::spawn_blocking(move || crate::lirc::send(&path, carrier_hz, &durations))
        .await
        .map_err(|e| Fault::Io(e.to_string()))?
        .map_err(|e| match e.raw_os_error() {
            Some(libc::EBUSY) => Fault::Busy(format!("IR {} is in serial mode", target.label())),
            _ => Fault::Io(e.to_string()),
        })?;
    Ok(json!({
        "target": target.label(),
        "device": dev.stable().display().to_string(),
        "name": dev.name,
        "carrier_hz": carrier_hz,
        "durations": n,
    }))
}

/// Resolve a serial index to a live shared session, or explain why not.
fn session(c: &Arc<Config>, index: usize) -> Result<std::sync::Arc<crate::serial::Session>, Fault> {
    let port = c
        .board
        .io
        .serials
        .get(index)
        .ok_or_else(|| Fault::NoSuch(format!("no serial port {index}")))?;
    // MCU-routed ports have no device node; their bytes travel over the IO
    // protocol's UART opcodes, which is a different path entirely.
    let dev = port.dev.clone().ok_or_else(|| {
        Fault::Todo(format!("port {index} is {}-routed; that bridge is not implemented yet", port.transport))
    })?;
    c.serial
        .session(index, &dev, port.baud, &c.bus)
        .map_err(|e| Fault::Io(format!("cannot open {dev}: {e}")))
}

fn serial_baud(c: &Arc<Config>, index: usize, baud: u32) -> Out {
    // Checked against THIS port's list. A rate a host UART reaches happily may
    // be one the IO microcontroller cannot be asked for at all.
    let port = c
        .board
        .io
        .serials
        .get(index)
        .ok_or_else(|| Fault::NoSuch(format!("no serial port {index}")))?;
    if !port.bauds.contains(&baud) {
        return Err(Fault::Bad(format!(
            "{baud} is not available on {} ({} transport); supported: {}",
            port.label,
            port.transport,
            port.bauds.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
        )));
    }
    let s = session(c, index)?;
    s.set_baud(baud);
    c.bus.set(&format!("serial/{}/baud", crate::mqtt::topics::label(index)), json!(baud));
    Ok(json!({ "index": index, "baud": baud }))
}

fn serial_line(c: &Arc<Config>, index: usize, line: SerialLine, on: bool) -> Out {
    let port = c
        .board
        .io
        .serials
        .get(index)
        .ok_or_else(|| Fault::NoSuch(format!("no serial port {index}")))?;
    if !port.modem {
        return Err(Fault::Bad(format!("{} has no DTR/RTS lines on its connector", port.label)));
    }
    let s = session(c, index)?;
    s.set_line(line == SerialLine::Dtr, on).map_err(|e| Fault::Io(e.to_string()))?;
    let name = if line == SerialLine::Dtr { "dtr" } else { "rts" };
    c.bus.set(&format!("serial/{}/{name}", crate::mqtt::topics::label(index)), json!(on));
    Ok(json!({ "index": index, name: on }))
}

fn serial_write(c: &Arc<Config>, index: usize, data: &str, hex: bool, b64: bool) -> Out {
    let bytes = if hex {
        data.split_whitespace()
            .map(|w| u8::from_str_radix(w, 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|_| Fault::Bad("hex must be space-separated byte values".into()))?
    } else if b64 {
        crate::b64::decode(data).ok_or_else(|| Fault::Bad("data is not valid base64".into()))?
    } else {
        data.as_bytes().to_vec()
    };
    let s = session(c, index)?;
    let n = bytes.len();
    s.write(bytes);
    Ok(json!({ "index": index, "wrote": n }))
}
