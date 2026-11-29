//! UDS client link: one supervisor thread owning (re)connections, a reader
//! thread per connection, a writer loop consuming UI commands. Pure std
//! threads — the GUI has no async runtime (decision #22: keep it light).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use netpulse_common::protocol::{Command, Event};

/// Everything the UI learns from the daemon, one enum to pump per frame.
#[derive(Clone, Debug)]
pub enum UiEvent {
    Connected(bool),
    Paused(bool),
    Snapshot(netpulse_common::protocol::Snapshot),
    Connections(Vec<netpulse_common::protocol::ConnectionInfo>),
    Settings(netpulse_common::protocol::AlertSettings),
    History(netpulse_common::protocol::HistoryData),
    Alert(netpulse_common::protocol::Alert),
    Reply(String),
    /// (ip, resolved name or None)
    Resolved(String, Option<String>),
}

pub struct ClientHandle {
    pub cmd_tx: mpsc::Sender<Command>,
}

/// Spawn the link supervisor; returns the command handle, the event stream
/// for the UI, and a sender clone for out-of-band UI events (DNS resolve).
pub fn spawn(
    socket_path: PathBuf,
) -> (ClientHandle, mpsc::Receiver<UiEvent>, mpsc::Sender<UiEvent>) {
    let (events_tx, events_rx) = mpsc::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let connected = Arc::new(AtomicBool::new(false));

    let events_tx_return = events_tx.clone();

    std::thread::Builder::new()
        .name("netpulse-link".into())
        .spawn({
            let socket_path = socket_path.clone();
            let connected = Arc::clone(&connected);
            move || supervisor(socket_path, connected, events_tx, cmd_rx)
        })
        .expect("spawn link thread");

    (ClientHandle { cmd_tx }, events_rx, events_tx_return)
}

fn supervisor(
    socket_path: PathBuf,
    connected: Arc<AtomicBool>,
    events_tx: mpsc::Sender<UiEvent>,
    cmd_rx: mpsc::Receiver<Command>,
) {
    loop {
        match UnixStream::connect(&socket_path) {
            Ok(stream) => {
                connected.store(true, Ordering::Relaxed);
                let _ = events_tx.send(UiEvent::Connected(true));
                let _ = run_connection(stream, &events_tx, &cmd_rx);
                connected.store(false, Ordering::Relaxed);
                let _ = events_tx.send(UiEvent::Connected(false));
            }
            Err(_) => {
                if connected.swap(false, Ordering::Relaxed) {
                    let _ = events_tx.send(UiEvent::Connected(false));
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Drive one connection until it dies: a reader thread blocks on the socket
/// while the writer loop polls the command channel with a timeout.
fn run_connection(
    stream: UnixStream,
    events_tx: &mpsc::Sender<UiEvent>,
    cmd_rx: &mpsc::Receiver<Command>,
) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    writer.write_all(
        &serde_json::to_string(&Command::Subscribe)
            .unwrap_or_default()
            .into_bytes(),
    )?;
    writer.write_all(b"\n")?;

    let reader_dead = Arc::new(AtomicBool::new(false));

    let reader = {
        let events_tx = events_tx.clone();
        let dead = Arc::clone(&reader_dead);
        std::thread::Builder::new()
            .name("netpulse-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break, // EOF or error
                        Ok(_) => {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                handle_line(trimmed, &events_tx);
                            }
                        }
                    }
                }
                dead.store(true, Ordering::Relaxed);
            })
            .expect("spawn reader thread")
    };

    // Writer loop: exit when the reader dies or a write fails.
    let result = loop {
        if reader_dead.load(Ordering::Relaxed) {
            break Ok(());
        }
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(cmd) => {
                let line = serde_json::to_string(&cmd).unwrap_or_default();
                if let Err(e) = writer.write_all(format!("{line}\n").as_bytes()) {
                    break Err(e);
                }
                let _ = writer.flush();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(()), // UI gone
        }
    };

    let _ = reader.join();
    result
}

fn handle_line(line: &str, events_tx: &mpsc::Sender<UiEvent>) {
    let Ok(ev) = serde_json::from_str::<Event>(line) else {
        return;
    };
    let ui = match ev {
        Event::Snapshot(s) => Some(UiEvent::Snapshot(s)),
        Event::Connections(c) => Some(UiEvent::Connections(c)),
        Event::Settings(s) => Some(UiEvent::Settings(s)),
        Event::HistoryData(h) => Some(UiEvent::History(h)),
        Event::Alert(a) => Some(UiEvent::Alert(a)),
        Event::Paused { paused } => Some(UiEvent::Paused(paused)),
        Event::Reply { message, .. } => Some(UiEvent::Reply(message)),
        Event::Hello { .. } => None,
    };
    if let Some(ui) = ui {
        let _ = events_tx.send(ui);
    }
}

/// Reverse lookup on a worker thread; result arrives as `UiEvent::Resolved`.
pub fn resolve_async(events_tx: &mpsc::Sender<UiEvent>, ip: String) {
    let tx = events_tx.clone();
    std::thread::Builder::new()
        .name("netpulse-dns".into())
        .spawn(move || {
            let name = reverse_lookup(&ip);
            let _ = tx.send(UiEvent::Resolved(ip, name));
        })
        .expect("spawn dns thread");
}

/// getnameinfo-based reverse lookup (same mechanism `getent hosts` uses).
pub fn reverse_lookup(ip: &str) -> Option<String> {
    use std::net::IpAddr;
    let addr: IpAddr = ip.parse().ok()?;
    let (sa, sa_len): (*const libc::sockaddr, libc::socklen_t) = match addr {
        IpAddr::V4(v4) => {
            let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            s.sin_family = libc::AF_INET as u16;
            s.sin_addr.s_addr = u32::from_ne_bytes(v4.octets());
            (
                (&s as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        }
        IpAddr::V6(v6) => {
            let mut s: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            s.sin6_family = libc::AF_INET6 as u16;
            s.sin6_addr.s6_addr = v6.octets();
            (
                (&s as *const libc::sockaddr_in6).cast(),
                std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
            )
        }
    };
    let mut host = [0u8; 256];
    let ret = unsafe {
        libc::getnameinfo(
            sa,
            sa_len,
            host.as_mut_ptr().cast(),
            host.len() as u32,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if ret != 0 {
        return None;
    }
    let end = host.iter().position(|&b| b == 0).unwrap_or(host.len());
    let name = String::from_utf8_lossy(&host[..end]).into_owned();
    if name.is_empty() { None } else { Some(name) }
}
