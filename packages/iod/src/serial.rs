//! Host UART bridge — ONE port, MANY viewers.
//!
//! The obvious design opens the tty per WebSocket. That breaks the moment two
//! people have the config GUI open: both get half the bytes, and which half is a
//! race. It is the same reason iod exists at all, reproduced inside iod.
//!
//! So a port has ONE session. The first client opens it, the last one to leave
//! closes it, and in between every client sees the same stream and any client
//! can type into it. Two installers on the same console see the same session —
//! including each other's keystrokes, which is what makes it usable as a shared
//! console rather than two people fighting over a cable.
//!
//! New arrivals get the recent scrollback replayed, so joining a session mid-way
//! does not mean staring at a blank screen until the far end says something.
use crate::events::Bus;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use serde_json::json;
use tokio::sync::{broadcast, mpsc};

/// How much history a joining client is given. 32 KB is a couple of screens of
/// a boot log — enough to see what just happened, small enough that a chatty
/// port cannot grow this without bound.
const SCROLLBACK: usize = 32 * 1024;

pub struct Session {
    pub index: usize,
    pub dev: String,
    baud: AtomicU32,
    /// Bytes from the port, fanned out to every client.
    rx: broadcast::Sender<Vec<u8>>,
    /// Bytes from any client, to the port.
    tx: mpsc::UnboundedSender<Vec<u8>>,
    /// Asks the reader task to reopen at a new baud.
    reopen: mpsc::UnboundedSender<u32>,
    scrollback: Mutex<VecDeque<u8>>,
    clients: AtomicUsize,
    /// Wanted DTR/RTS. Opening a tty raises both, so these start true and are
    /// re-applied after every reopen; otherwise a baud change would silently
    /// power a line-powered accessory back up.
    dtr: AtomicBool,
    rts: AtomicBool,
    /// Tells the pump to close the port (a combo jack going back to IR).
    stop: tokio::sync::Notify,
}

impl Session {
    pub fn baud(&self) -> u32 {
        self.baud.load(Ordering::Relaxed)
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Vec<u8>> {
        self.rx.subscribe()
    }
    pub fn write(&self, b: Vec<u8>) {
        let _ = self.tx.send(b);
    }
    pub fn set_baud(&self, baud: u32) {
        self.baud.store(baud, Ordering::Relaxed);
        let _ = self.reopen.send(baud);
    }
    pub fn history(&self) -> Vec<u8> {
        self.scrollback.lock().map(|s| s.iter().copied().collect()).unwrap_or_default()
    }
    /// Viewer count is STATE — it is how the UI tells one installer that
    /// somebody else is on the same console, which is the whole point of
    /// sharing the session rather than fighting over the cable.
    pub fn join(&self, bus: &Bus) -> usize {
        let n = self.clients.fetch_add(1, Ordering::Relaxed) + 1;
        bus.set(&format!("serial/{}/viewers", crate::mqtt::topics::label(self.index)), json!(n));
        n
    }
    pub fn leave(&self, bus: &Bus) -> usize {
        let n = self.clients.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        bus.set(&format!("serial/{}/viewers", crate::mqtt::topics::label(self.index)), json!(n));
        n
    }
    pub fn viewers(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }
    /// Drive DTR (`dtr == true`) or RTS. Applied on a second fd: the pump owns
    /// the first, and the port stays open through it, so closing this one is
    /// not a hangup.
    pub fn set_line(&self, dtr: bool, on: bool) -> io::Result<()> {
        (if dtr { &self.dtr } else { &self.rts }).store(on, Ordering::Relaxed);
        let path = std::ffi::CString::new(self.dev.as_str()).map_err(|_| io::Error::other("bad device path"))?;
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let r = self.apply_lines(fd);
        unsafe { libc::close(fd) };
        r
    }
    fn apply_lines(&self, fd: RawFd) -> io::Result<()> {
        for (want, bit) in [(&self.dtr, libc::TIOCM_DTR), (&self.rts, libc::TIOCM_RTS)] {
            let req = if want.load(Ordering::Relaxed) { libc::TIOCMBIS } else { libc::TIOCMBIC };
            if unsafe { libc::ioctl(fd, req as _, &bit) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

struct Entry {
    sess: Arc<Session>,
    task: tokio::task::JoinHandle<()>,
}

/// Blocks `Hub::session` from reopening a port while a caller is finishing a
/// mode switch (e.g. combo jack returning to IR) after `Hub::close`.
pub struct CloseGuard<'a> {
    hub: &'a Hub,
    index: usize,
}

impl Drop for CloseGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut c) = self.hub.closing.lock() {
            c.remove(&self.index);
        }
    }
}

#[derive(Default)]
pub struct Hub {
    ports: Mutex<HashMap<usize, Entry>>,
    closing: Mutex<HashSet<usize>>,
}

impl Hub {
    /// Get the session for a port, starting it if this is the first caller.
    pub fn session(&self, index: usize, dev: &str, baud: u32, bus: &Bus) -> io::Result<Arc<Session>> {
        if self.closing.lock().unwrap().contains(&index) {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        let mut ports = self.ports.lock().unwrap();
        if let Some(e) = ports.get(&index) {
            if !e.task.is_finished() {
                return Ok(e.sess.clone());
            }
            ports.remove(&index);
        }
        let (rx_tx, _) = broadcast::channel::<Vec<u8>>(256);
        let (tx_tx, tx_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (re_tx, re_rx) = mpsc::unbounded_channel::<u32>();
        let sess = Arc::new(Session {
            index,
            dev: dev.to_string(),
            baud: AtomicU32::new(baud),
            rx: rx_tx.clone(),
            tx: tx_tx,
            reopen: re_tx,
            scrollback: Mutex::new(VecDeque::with_capacity(SCROLLBACK)),
            clients: AtomicUsize::new(0),
            dtr: AtomicBool::new(true),
            rts: AtomicBool::new(true),
            stop: tokio::sync::Notify::new(),
        });
        // Prove the port is openable before handing back a session that looks
        // live but never produces a byte.
        let fd = open_serial(dev, baud)?;
        let n = crate::mqtt::topics::label(index);
        bus.set(&format!("serial/{n}/baud"), json!(baud));
        bus.set(&format!("serial/{n}/viewers"), json!(0));
        // `tokio::spawn`, NOT spawn_local: this is reached from a request
        // handler, and axum spawns each connection with `tokio::spawn`, so
        // there is no LocalSet in scope here to spawn onto. The runtime is
        // current-thread either way, so the pump still runs on this thread.
        let task = tokio::spawn(pump(sess.clone(), fd, tx_rx, re_rx, bus.clone()));
        ports.insert(index, Entry { sess: sess.clone(), task });
        Ok(sess)
    }

    /// Close a port's session, if it has one, and wait for its pump task to
    /// drop the fd. The returned guard keeps `session()` from reopening the
    /// port until the caller finishes switching the jack back to IR.
    pub async fn close(&self, index: usize) -> CloseGuard<'_> {
        self.closing.lock().unwrap().insert(index);
        let guard = CloseGuard { hub: self, index };
        let entry = self.ports.lock().unwrap().remove(&index);
        if let Some(mut e) = entry {
            e.sess.stop.notify_one();
            if tokio::time::timeout(Duration::from_millis(500), &mut e.task).await.is_err() {
                e.task.abort();
                let _ = e.task.await;
            }
        }
        guard
    }
}

/// The one task that owns the fd.
async fn pump(
    sess: Arc<Session>,
    first_fd: std::os::unix::io::RawFd,
    mut tx_rx: mpsc::UnboundedReceiver<Vec<u8>>,
    mut reopen: mpsc::UnboundedReceiver<u32>,
    bus: Bus,
) {
    let mut afd = match AsyncFd::new(unsafe { OwnedFd::from_raw_fd(first_fd) }) {
        Ok(a) => a,
        Err(_) => return,
    };
    let mut buf = [0u8; 2048];
    loop {
        tokio::select! {
            biased;
            _ = sess.stop.notified() => {
                let _ = sess.rx.send(format!("\r\n[iod] {} closed\r\n", sess.dev).into_bytes());
                return;
            }
            // Reopen at a new baud. Done by closing and reopening rather than
            // tcsetattr on the live fd so a half-applied termios cannot leave
            // the port in a state nobody asked for.
            Some(b) = reopen.recv() => {
                drop(afd);
                match open_serial(&sess.dev, b).and_then(|f| AsyncFd::new(unsafe { OwnedFd::from_raw_fd(f) })) {
                    Ok(a) => {
                        afd = a;
                        let _ = sess.apply_lines(afd.get_ref().as_raw_fd());
                        let note = format!("\r\n[iod] {} reopened at {} baud\r\n", sess.dev, b);
                        let _ = sess.rx.send(note.into_bytes());
                    }
                    // The port is gone. Say so on the stream the humans are
                    // watching, then stop — a silent dead session is worse.
                    Err(e) => {
                        let _ = sess.rx.send(format!("\r\n[iod] cannot reopen {}: {}\r\n", sess.dev, e).into_bytes());
                        return;
                    }
                }
            }
            Some(w) = tx_rx.recv() => {
                let mut b = &w[..];
                while !b.is_empty() {
                    let mut g = tokio::select! {
                        biased;
                        _ = sess.stop.notified() => {
                            let _ = sess.rx.send(format!("\r\n[iod] {} closed\r\n", sess.dev).into_bytes());
                            return;
                        }
                        r = afd.writable() => match r {
                            Ok(g) => g,
                            Err(_) => return,
                        },
                    };
                    let n = unsafe { libc::write(g.get_inner().as_raw_fd(), b.as_ptr() as *const _, b.len()) };
                    if n > 0 {
                        b = &b[n as usize..];
                    } else if n < 0 {
                        let err = io::Error::last_os_error();
                        if err.kind() == io::ErrorKind::WouldBlock {
                            g.clear_ready();
                        } else if err.kind() != io::ErrorKind::Interrupted {
                            return;
                        }
                    } else {
                        return;
                    }
                }
            }
            r = afd.readable() => {
                let Ok(mut g) = r else { return };
                let n = unsafe { libc::read(g.get_inner().as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) };
                if n > 0 {
                    let chunk = buf[..n as usize].to_vec();
                    if let Ok(mut sb) = sess.scrollback.lock() {
                        for &c in &chunk { sb.push_back(c); }
                        while sb.len() > SCROLLBACK { sb.pop_front(); }
                    }
                    // Err only means no terminal is attached right now; the
                    // port stays open and the scrollback keeps filling.
                    let _ = sess.rx.send(chunk.clone());
                    // Received serial is an EVENT, not state: it is a thing
                    // that happened, it has no value between occurrences, and
                    // an external system may want to trigger on it without
                    // holding a terminal open at all.
                    bus.event(&format!("serial/{}/rx", crate::mqtt::topics::label(sess.index)),
                              json!({ "b64": crate::b64::encode(&chunk) }));
                } else {
                    g.clear_ready();
                }
            }
        }
    }
}

/// Open a UART in raw 8N1 at `baud` and return the fd.
///
/// Written against libc termios rather than a serialport crate: the crate pulls
/// a dependency tree for what is one tcsetattr, and this has to cross-compile
/// to three targets.
pub fn open_serial(dev: &str, baud: u32) -> io::Result<RawFd> {
    use std::ffi::CString;
    let path = CString::new(dev).map_err(|_| io::Error::other("bad device path"))?;
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // The high rates are Linux-only constants. This daemon only ever runs on
    // Linux, but keeping the host build compiling is worth a cfg: without it
    // `cargo check` on a Mac fails on B460800 and there is no local way to
    // syntax-check the file at all (Homebrew's cargo has no cross std).
    //
    // The high rates are not academic: 460800 is the EA family's IO
    // microcontroller rate.
    #[cfg(target_os = "linux")]
    let speed = match baud {
        9600 => libc::B9600,
        19200 => libc::B19200,
        38400 => libc::B38400,
        57600 => libc::B57600,
        115200 => libc::B115200,
        230400 => libc::B230400,
        460800 => libc::B460800,
        921600 => libc::B921600,
        _ => libc::B115200,
    };
    #[cfg(not(target_os = "linux"))]
    let speed = match baud {
        9600 => libc::B9600,
        19200 => libc::B19200,
        38400 => libc::B38400,
        57600 => libc::B57600,
        _ => libc::B115200,
    };
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut t) != 0 {
            let e = io::Error::last_os_error();
            libc::close(fd);
            return Err(e);
        }
        libc::cfmakeraw(&mut t);
        libc::cfsetispeed(&mut t, speed);
        libc::cfsetospeed(&mut t, speed);
        t.c_cflag |= libc::CLOCAL | libc::CREAD;
        t.c_cflag &= !libc::CRTSCTS;
        t.c_cc[libc::VMIN] = 0;
        t.c_cc[libc::VTIME] = 0;
        if libc::tcsetattr(fd, libc::TCSANOW, &t) != 0 {
            let e = io::Error::last_os_error();
            libc::close(fd);
            return Err(e);
        }
        libc::tcflush(fd, libc::TCIOFLUSH);
    }
    Ok(fd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nb_pipe() -> (RawFd, RawFd) {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) }, 0);
        for fd in fds {
            unsafe {
                let fl = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
        }
        (fds[0], fds[1])
    }

    #[tokio::test(flavor = "current_thread")]
    async fn close_drops_fd_even_when_tx_is_blocked() {
        let (rd, wr) = nb_pipe();
        // Fill pipe so the pump's next write hits EAGAIN and waits on writable().
        let fill = [0x41u8; 4096];
        loop {
            let n = unsafe { libc::write(wr, fill.as_ptr() as *const _, fill.len()) };
            if n <= 0 { break; }
        }
        let (rx_tx, _) = broadcast::channel::<Vec<u8>>(16);
        let (tx_tx, tx_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (re_tx, re_rx) = mpsc::unbounded_channel::<u32>();
        let sess = Arc::new(Session {
            index: 0,
            dev: "test-pipe".into(),
            baud: AtomicU32::new(115200),
            rx: rx_tx,
            tx: tx_tx,
            reopen: re_tx,
            scrollback: Mutex::new(VecDeque::new()),
            clients: AtomicUsize::new(0),
            dtr: AtomicBool::new(true),
            rts: AtomicBool::new(true),
            stop: tokio::sync::Notify::new(),
        });
        let bus = Bus::new();
        let hub = Hub::default();
        let task = tokio::spawn(pump(sess.clone(), wr, tx_rx, re_rx, bus.clone()));
        hub.ports.lock().unwrap().insert(0, Entry { sess: sess.clone(), task });
        // Queue a write that cannot drain while rd stays unread.
        sess.write(vec![0x42; 64]);
        tokio::task::yield_now().await;

        let guard = hub.close(0).await;
        // Reopening while the CloseGuard is live is rejected with EBUSY.
        let err = hub.session(0, "/dev/null", 115200, &bus).err().unwrap();
        assert_eq!(err.raw_os_error(), Some(libc::EBUSY));
        // The write end must already be closed: draining rd yields EOF (0).
        let mut sink = [0u8; 4096];
        loop {
            let n = unsafe { libc::read(rd, sink.as_mut_ptr() as *mut _, sink.len()) };
            if n == 0 { break; }
            assert!(n > 0, "expected EOF (write fd closed), got {n}");
        }
        drop(guard);
        unsafe { libc::close(rd); }
    }
}
