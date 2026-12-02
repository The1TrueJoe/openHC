//! updated — openHC updates, run on the box.
//!
//! A channel — `stable` (the latest published GitHub release) or `dev` (the
//! rolling pre-release images.yml refreshes from main) — is checked against what
//! this box runs (/etc/openhc-release). Installing downloads the board's image
//! bundle, hands it to the board's own installer (install.rs) and reboots.
//!
//! A box running openhc-debian (`variant=debian-…`) follows openhc-debian's
//! releases instead, and its version is `image_version=`. Its update replaces
//! the Debian root, so an add-on the old root had (Home Assistant / Music
//! Assistant, from c4-ea-homeassistant) is re-added once the new one is up,
//! as the flasher does after an install.
//!
//! * **MQTT** (live state and control, on the box's broker):
//!   `<base>/state/system/update` — JSON: channel, board, current, latest,
//!   image (openhc|openhc-debian), available, installable, addon, state
//!   (idle|checking|downloading|installing|rebooting|finishing|error), progress (0-100 while downloading), error, checked_at.
//!   Commands: `<base>/cmd/system/update/check`, `…/install`,
//!   `…/channel` (stable|dev).
//! * **REST** (loopback :7074, webd `/update/`): `GET /api/update`, `PUT
//!   /api/update/channel`, `POST /api/update/check`, `POST /api/update/install`.
//!
//! The channel is kept in /data/ohc/update.json. A check runs a minute after
//! start and every 12 hours; installing is only ever on request.
mod install;
mod release;

use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use ohcmqtt::{Base, Retained};
use release::{Asset, Channel};
use rumqttc::{AsyncClient, Event, Incoming, QoS};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::future::IntoFuture;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use utoipa_axum::{router::OpenApiRouter, routes};

const AGENT: &str = concat!("openhc-updated/", env!("CARGO_PKG_VERSION"));

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Settings {
    channel: Channel,
}

fn data_dir() -> PathBuf {
    let d = PathBuf::from(std::env::var("OHC_DATA").unwrap_or_else(|_| "/data".into())).join("ohc");
    if d.is_dir() { d } else { PathBuf::from("/run/ohc") }
}
fn settings_path() -> PathBuf {
    data_dir().join("update.json")
}

/// The add-on's mode marker: what to re-add after an openhc-debian update.
fn addon_pending_path() -> PathBuf {
    data_dir().join("addon-pending")
}

struct Build {
    board: String,
    current: String,
    debian: bool,
}

/// What this box is running, from /etc/openhc-release (post-build.sh; on
/// openhc-debian also its build.sh's variant= and image_version=).
fn parse_release(t: &str) -> Build {
    let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(|v| v.trim().to_string());
    let debian = get("variant").is_some_and(|v| v.starts_with("debian"));
    let current = if debian { get("image_version") } else { get("version") };
    Build {
        board: get("board").unwrap_or_else(|| "unknown".into()),
        current: current.unwrap_or_else(|| "unknown".into()),
        debian,
    }
}

/// The add-on installed on this openhc-debian root, as its install.sh mode
/// (it writes /etc/ohc-apps.conf).
fn addon_installed() -> Option<&'static str> {
    let t = std::fs::read_to_string("/etc/ohc-apps.conf").ok()?;
    Some(if t.lines().any(|l| l.trim() == "HOMEASSISTANT=off") { "music-assistant" } else { "home-assistant" })
}

#[derive(Serialize, Clone, utoipa::ToSchema)]
struct Status {
    channel: Channel,
    board: String,
    /// What this box runs and updates from: `openhc`, or `openhc-debian`.
    image: String,
    /// This box's version.
    current: String,
    /// The channel's version for this board, once checked.
    latest: Option<String>,
    /// `latest` is set and differs from `current`.
    available: bool,
    /// This board has an on-box installer (others: use ohc-flash).
    installable: bool,
    /// Being re-added after an openhc-debian update (home-assistant |
    /// music-assistant), while `state` is `finishing`.
    addon: Option<String>,
    /// idle | checking | downloading | installing | rebooting | finishing | error
    state: String,
    /// 0-100 while downloading.
    progress: Option<u8>,
    error: Option<String>,
    /// Unix seconds of the last successful check.
    checked_at: Option<u64>,
    #[serde(skip)]
    asset: Option<Asset>,
}

struct App {
    status: Mutex<Status>,
    changed: Notify,
    source: release::Source,
    debian: bool,
}

impl App {
    fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
        self.changed.notify_one();
    }
    fn busy(&self) -> bool {
        matches!(self.status.lock().unwrap().state.as_str(), "checking" | "downloading" | "installing" | "rebooting" | "finishing")
    }

    fn set_channel(&self, c: Channel) {
        let s = Settings { channel: c };
        if let Ok(b) = serde_json::to_vec_pretty(&s) {
            let _ = std::fs::write(settings_path(), b);
        }
        self.update(|st| {
            st.channel = c;
            st.latest = None;
            st.available = false;
            st.asset = None;
        });
    }

    async fn check(self: &Arc<Self>) -> Result<(), String> {
        if self.busy() {
            return Err("busy".into());
        }
        let (channel, board) = {
            let s = self.status.lock().unwrap();
            (s.channel, s.board.clone())
        };
        self.update(|s| {
            s.state = "checking".into();
            s.error = None;
        });
        let src = self.source.clone();
        let r = tokio::task::spawn_blocking(move || -> Result<Option<(Asset, String)>, String> {
            Ok(gh_release(&channel.api_url(src.repo))?.and_then(|rel| release::pick(&rel, &src, &board)))
        })
        .await
        .map_err(|e| e.to_string())?;
        match r {
            Ok(found) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).ok();
                self.update(|s| {
                    s.available = found.as_ref().is_some_and(|(_, v)| *v != s.current);
                    s.latest = found.as_ref().map(|(_, v)| v.clone());
                    s.asset = found.map(|(a, _)| a);
                    s.state = "idle".into();
                    s.checked_at = now;
                });
                Ok(())
            }
            Err(e) => {
                self.update(|s| {
                    s.state = "error".into();
                    s.error = Some(e.clone());
                });
                Err(e)
            }
        }
    }

    /// Download the checked image, install it, reboot. Runs in the background;
    /// progress and the outcome are in the status.
    fn install(self: &Arc<Self>) -> Result<(), String> {
        if self.busy() {
            return Err("busy".into());
        }
        let (asset, board, available) = {
            let s = self.status.lock().unwrap();
            (s.asset.clone(), s.board.clone(), s.available)
        };
        let Some(asset) = asset else { return Err("check first: nothing to install".into()) };
        if !available {
            return Err("this box already runs that version".into());
        }
        if !install::supported(&board, self.debian) {
            return Err(format!("no on-box installer for {} on {board} yet — install with ohc-flash", self.source.prefix));
        }
        self.update(|s| {
            s.state = "downloading".into();
            s.progress = Some(0);
            s.error = None;
        });
        let app = self.clone();
        std::thread::spawn(move || {
            let r = if app.debian {
                // Streamed: written as it arrives (install::hc800_debian).
                fetch(&app, &asset.url, asset.size).and_then(|mut rd| install::hc800_debian(&mut rd)).map(|()| {
                    // Re-added by the new root's updated (addon_after_update).
                    if let Some(mode) = addon_installed() {
                        let _ = std::fs::write(addon_pending_path(), mode);
                    }
                })
            } else {
                download(&app, &asset).and_then(|path| {
                    app.update(|s| {
                        s.state = "installing".into();
                        s.progress = None;
                    });
                    let r = install::install(&board, &path);
                    let _ = std::fs::remove_file(&path);
                    r
                })
            };
            match r {
                Ok(()) => {
                    app.update(|s| s.state = "rebooting".into());
                    std::thread::sleep(Duration::from_secs(3));
                    let _ = std::process::Command::new("reboot").status();
                }
                Err(e) => app.update(|s| {
                    s.state = "error".into();
                    s.progress = None;
                    s.error = Some(e);
                }),
            }
        });
        Ok(())
    }
}

/// A release's JSON; None for a 404 (no release on that channel yet).
fn gh_release(url: &str) -> Result<Option<release::GhRelease>, String> {
    let resp = ureq::get(url)
        .set("User-Agent", AGENT)
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .call();
    match resp {
        Ok(r) => r.into_json().map(Some).map_err(|e| format!("GitHub: {e}")),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(format!("GitHub: {e}")),
    }
}

/// A download as it arrives, counted into `progress`; reading past the
/// announced length, or ending short of it, is an error.
struct Fetch<'a> {
    app: &'a App,
    rd: Box<dyn Read + Send + Sync + 'static>,
    got: u64,
    total: u64,
    shown: u8,
}

impl Read for Fetch<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.rd.read(buf)?;
        self.got += n as u64;
        if n == 0 && self.total > 0 && self.got != self.total {
            return Err(std::io::Error::other(format!("download: got {} of {} bytes", self.got, self.total)));
        }
        if let Some(pct) = (self.got * 100).checked_div(self.total).map(|p| p.min(100) as u8) {
            if pct != self.shown {
                self.shown = pct;
                self.app.update(|s| s.progress = Some(pct));
            }
        }
        Ok(n)
    }
}

fn fetch<'a>(app: &'a App, url: &str, size: u64) -> Result<Fetch<'a>, String> {
    // A connect timeout but no overall one: the bundle can take minutes.
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).build();
    let resp = agent.get(url).set("User-Agent", AGENT).call().map_err(|e| format!("download: {e}"))?;
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(size);
    Ok(Fetch { app, rd: resp.into_reader(), got: 0, total, shown: 0 })
}

/// The bundle into the data directory (a few hundred MB at most), with progress.
fn download(app: &App, asset: &Asset) -> Result<PathBuf, String> {
    let dir = data_dir().join("update");
    let _ = std::fs::remove_dir_all(&dir); // a stale partial from an earlier attempt
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(&asset.name);
    let mut rd = fetch(app, &asset.url, asset.size)?;
    let mut f = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::io::copy(&mut rd, &mut f).map_err(|e| format!("{}: {e}", path.display()))?;
    f.sync_all().map_err(|e| e.to_string())?;
    Ok(path)
}

/// After an openhc-debian update: the old root's add-on (addon-pending, which
/// install() leaves) onto the new root, the way the flasher adds it — the
/// add-on's newest release (else its dev build), its install.sh. Its settings
/// and the apps' venvs are on /data and stay. Retries until it lands.
fn addon_after_update(app: Arc<App>) {
    let Ok(mode) = std::fs::read_to_string(addon_pending_path()) else { return };
    let mode = mode.trim().to_string();
    if !matches!(mode.as_str(), "home-assistant" | "music-assistant") || addon_installed().is_some() {
        return;
    }
    app.update(|s| {
        s.state = "finishing".into();
        s.addon = Some(mode.clone());
        s.error = None;
    });
    std::thread::spawn(move || loop {
        match add_addon(&app, &mode) {
            Ok(()) => {
                let _ = std::fs::remove_file(addon_pending_path());
                app.update(|s| {
                    s.state = "idle".into();
                    s.addon = None;
                    s.progress = None;
                    s.error = None;
                });
                return;
            }
            Err(e) => {
                eprintln!("updated: re-adding {mode}: {e}; again in 5 minutes");
                app.update(|s| {
                    s.progress = None;
                    s.error = Some(format!("re-adding {mode}: {e} (trying again every 5 minutes)"));
                });
                std::thread::sleep(Duration::from_secs(300));
            }
        }
    });
}

fn add_addon(app: &App, mode: &str) -> Result<(), String> {
    let mut url = None;
    for c in [Channel::Stable, Channel::Dev] {
        if let Some(rel) = gh_release(&c.api_url(release::ADDON_REPO))? {
            url = rel.assets.into_iter().find(|a| a.name == release::ADDON_ASSET).map(|a| (a.url, a.size));
        }
        if url.is_some() {
            break;
        }
    }
    let (url, size) = url.ok_or(format!("{} has no {}", release::ADDON_REPO, release::ADDON_ASSET))?;
    let dir = PathBuf::from("/tmp/ohc-ha");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tgz = dir.with_extension("tar.gz");
    let mut rd = fetch(app, &url, size)?;
    let mut f = std::fs::File::create(&tgz).map_err(|e| format!("{}: {e}", tgz.display()))?;
    std::io::copy(&mut rd, &mut f).map_err(|e| format!("{}: {e}", tgz.display()))?;
    drop(f);
    app.update(|s| s.progress = None);
    let log = data_dir().join("addon-install.log");
    // install.sh needs a full PATH (apt, dpkg); updated's is the init script's.
    let st = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            // An earlier attempt cut short (a full disk, a power cut) leaves
            // dpkg half done, and apt then refuses everything: finish it first.
            "tar xzf {t} -C {d} && rm -f {t} && {{ dpkg --configure -a; apt-get -f install -y -qq; \
             sh {d}/install.sh {mode}; }} >{l} 2>&1",
            t = tgz.display(),
            d = dir.display(),
            l = log.display()
        ))
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/lib/openhc/busybox")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        let tail = std::fs::read_to_string(&log).unwrap_or_default();
        let tail: Vec<&str> = tail.lines().rev().take(3).collect();
        return Err(format!("install.sh failed ({}): {}", log.display(), tail.into_iter().rev().collect::<Vec<_>>().join(" / ")));
    }
    Ok(())
}

// ── REST ─────────────────────────────────────────────────────────────────────

#[derive(utoipa::OpenApi)]
#[openapi(info(title = "updated"), tags((name = "Updates", description = "Software updates from GitHub releases.")))]
struct ApiDoc;

fn err(code: StatusCode, e: &str) -> axum::response::Response {
    (code, Json(json!({ "error": e }))).into_response()
}

#[utoipa::path(get, path = "/api/update", tag = "Updates", summary = "Update status",
    responses((status = 200, body = Status)))]
async fn get_status(State(app): State<Arc<App>>) -> Json<Status> {
    Json(app.snapshot())
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ChannelBody {
    channel: Channel,
}
#[utoipa::path(put, path = "/api/update/channel", tag = "Updates", summary = "Choose the channel",
    description = "stable: published releases. dev: the rolling pre-release of main's latest build.",
    request_body = ChannelBody, responses((status = 200, body = Status)))]
async fn put_channel(State(app): State<Arc<App>>, Json(b): Json<ChannelBody>) -> axum::response::Response {
    if app.busy() {
        return err(StatusCode::CONFLICT, "busy");
    }
    app.set_channel(b.channel);
    let a = app.clone();
    tokio::spawn(async move { let _ = a.check().await; });
    Json(app.snapshot()).into_response()
}

#[utoipa::path(post, path = "/api/update/check", tag = "Updates", summary = "Check the channel now",
    responses((status = 200, body = Status), (status = 502, description = "GitHub unreachable")))]
async fn post_check(State(app): State<Arc<App>>) -> axum::response::Response {
    match app.check().await {
        Ok(()) => Json(app.snapshot()).into_response(),
        Err(e) if e == "busy" => err(StatusCode::CONFLICT, &e),
        Err(e) => err(StatusCode::BAD_GATEWAY, &e),
    }
}

#[utoipa::path(post, path = "/api/update/install", tag = "Updates", summary = "Install the checked version",
    description = "Downloads, installs and reboots, in the background — follow `state`. Refused when \
nothing newer was found, when busy, or on a board without an on-box installer.",
    responses((status = 202, body = Status), (status = 409, description = "refused")))]
async fn post_install(State(app): State<Arc<App>>) -> axum::response::Response {
    match app.install() {
        Ok(()) => (StatusCode::ACCEPTED, Json(app.snapshot())).into_response(),
        Err(e) => err(StatusCode::CONFLICT, &e),
    }
}

#[utoipa::path(get, path = "/api/health", tag = "Updates", summary = "updated liveness",
    responses((status = 200, description = "ok")))]
async fn health() -> &'static str {
    "ok"
}

// ── MQTT ─────────────────────────────────────────────────────────────────────

async fn mqtt(app: Arc<App>) {
    let base = Base::resolve();
    let (client, mut events) = AsyncClient::new(ohcmqtt::options("updated", &base), 16);
    let reconnected = Arc::new(Notify::new());
    {
        let (app, client, base, reconnected) = (app.clone(), client.clone(), base.clone(), reconnected.clone());
        tokio::spawn(async move {
            let mut r = Retained::new();
            loop {
                r.set(&client, &base, "system/update", &json!(app.snapshot())).await;
                tokio::select! {
                    _ = app.changed.notified() => {}
                    _ = reconnected.notified() => { r.republish(&client, &base).await; }
                }
            }
        });
    }
    let prefix = base.cmd("system/update/");
    loop {
        match events.poll().await {
            Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                ohcmqtt::online(&client, "updated", &base).await;
                let _ = client.subscribe(base.cmd("system/update/#"), QoS::AtLeastOnce).await;
                reconnected.notify_one();
            }
            Ok(Event::Incoming(Incoming::Publish(p))) => {
                let body = String::from_utf8_lossy(&p.payload).to_string();
                match p.topic.strip_prefix(&prefix) {
                    Some("check") => {
                        let a = app.clone();
                        tokio::spawn(async move {
                            if let Err(e) = a.check().await {
                                eprintln!("updated: check: {e}");
                            }
                        });
                    }
                    Some("install") => {
                        if let Err(e) = app.install() {
                            eprintln!("updated: install: {e}");
                        }
                    }
                    Some("channel") => match Channel::parse(&body) {
                        Some(c) if !app.busy() => {
                            app.set_channel(c);
                            let a = app.clone();
                            tokio::spawn(async move { let _ = a.check().await; });
                        }
                        Some(_) => eprintln!("updated: channel: busy"),
                        None => eprintln!("updated: channel: expected stable or dev, got {body:?}"),
                    },
                    Some(other) => eprintln!("updated: unknown command system/update/{other}"),
                    None => {}
                }
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("updated: mqtt: {e}; retrying");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

fn main() {
    let settings: Settings = std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let Build { board, current, debian } = parse_release(&std::fs::read_to_string("/etc/openhc-release").unwrap_or_default());
    let source = if debian { release::DEBIAN } else { release::OPENHC };
    let app = Arc::new(App {
        status: Mutex::new(Status {
            channel: settings.channel,
            installable: install::supported(&board, debian),
            image: source.prefix.into(),
            board,
            current,
            latest: None,
            available: false,
            addon: None,
            state: "idle".into(),
            progress: None,
            error: None,
            checked_at: None,
            asset: None,
        }),
        changed: Notify::new(),
        source,
        debian,
    });
    if debian {
        addon_after_update(app.clone());
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio");
    rt.block_on(async move {
        let bind = std::env::var("UPDATED_BIND").unwrap_or_else(|_| "127.0.0.1:7074".into());
        let listener = tokio::net::TcpListener::bind(&bind).await.unwrap_or_else(|e| {
            eprintln!("updated: cannot bind {bind}: {e}");
            std::process::exit(1);
        });
        tokio::spawn(mqtt(app.clone()));
        {
            let app = app.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                loop {
                    if let Err(e) = app.check().await {
                        eprintln!("updated: check: {e}");
                    }
                    tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
                }
            });
        }
        let (router, api) = OpenApiRouter::with_openapi(<ApiDoc as utoipa::OpenApi>::openapi())
            .routes(routes!(get_status))
            .routes(routes!(put_channel))
            .routes(routes!(post_check))
            .routes(routes!(post_install))
            .routes(routes!(health))
            .split_for_parts();
        let router = router
            .route("/api/openapi.json", axum::routing::get(move || async move { Json(api) }))
            .with_state(app);
        eprintln!("updated: REST on {bind}");
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
        tokio::select! {
            r = axum::serve(listener, router).into_future() => { if let Err(e) = r { eprintln!("updated: {e}"); } }
            _ = term.recv() => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_the_release_file() {
        let b = parse_release("openHC\nboard=hc800\nversion=7e14489-dev\n");
        assert!(!b.debian);
        assert_eq!((b.board.as_str(), b.current.as_str()), ("hc800", "7e14489-dev"));
        let d = parse_release("board=hc800\nversion=7e14489-dev\nvariant=debian-trixie homeassistant\nimage_version=ed72662\n");
        assert!(d.debian);
        assert_eq!(d.current, "ed72662");
        // An openhc-debian build from before image_version: any build is newer.
        assert_eq!(parse_release("board=hc800\nversion=x\nvariant=debian-trixie\n").current, "unknown");
    }
}
