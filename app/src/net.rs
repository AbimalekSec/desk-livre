//! Hosting, joining and local-network discovery.
//!
//! A session is one TCP connection: the host sends JPEG screen frames and the
//! viewer sends mouse, keyboard, clipboard, chat and file messages back.

use crate::capture;
use crate::input::Injector;
use crate::mechanics::{
    adaptive_quality_enabled, max_frame_width, ADAPTIVE_DOWNSHIFT_BYTES, ADAPTIVE_UPSHIFT_BYTES,
    DEFAULT_PORT, DISCOVERY_BUFFER_INTERVAL_MS, DISCOVERY_MULTICAST_IP, DISCOVERY_PORT,
    DISCOVERY_PORT_RANGE, DISCOVERY_REPEAT_INTERVAL_MS, FILE_CHUNK, FRAME_INTERVAL_MS,
    INCOMING_ACCEPT_TIMEOUT_SECS,
};
use crate::protocol::*;
use crate::secure;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Upper bound on connections being handshaken or served at once, so a peer
/// cannot exhaust the machine by opening threads without end.
const MAX_CONNECTIONS: usize = 32;

/// Pause before reporting a wrong password, to slow down guessing.
const AUTH_FAILURE_DELAY_MS: u64 = 400;

/// One step of the adaptive-quality loop. `effective` is what the encoder uses,
/// `chosen` is the person's preset, and `last_chosen` remembers it so a manual
/// change resets the adaptation instead of being undone on the next frame.
fn next_effective_quality(
    effective: &mut u8,
    chosen: u8,
    last_chosen: &mut u8,
    frame_bytes: usize,
    adaptive: bool,
) {
    if chosen != *last_chosen {
        *effective = chosen;
        *last_chosen = chosen;
    }
    if !adaptive {
        *effective = chosen;
        return;
    }
    if frame_bytes > ADAPTIVE_DOWNSHIFT_BYTES && *effective > 0 {
        *effective -= 1;
    } else if frame_bytes < ADAPTIVE_UPSHIFT_BYTES && *effective < chosen {
        *effective += 1;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Host,
    Client,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Host => "Este computador",
            Role::Client => "Conectado",
        }
    }
}

pub struct FrameData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub jpeg: Vec<u8>,
    pub seq: u64,
}

pub type FrameSlot = Arc<Mutex<Option<FrameData>>>;

pub struct IncomingRequest {
    pub peer: String,
    pub addr: String,
    pub decide: Sender<bool>,
}

pub enum UiEvent {
    IncomingRequest(IncomingRequest),
    HostSession(SessionHandle),
    Connected { peer: String, width: u32, height: u32 },
    /// The shared monitor changed size mid-session.
    Screen { width: u32, height: u32 },
    Clipboard { text: String },
    Chat { from: String, text: String },
    FileProgress { name: String, done: u64, total: u64 },
    FileReceived { name: String, path: String },
    Error { text: String },
    Disconnected { reason: String },
}

pub enum SessionCmd {
    Input(InputEvent),
    Clipboard(String),
    Chat(String),
    SendFile(PathBuf),
    Stop,
}

pub struct SessionHandle {
    pub cmd_tx: Sender<SessionCmd>,
    pub stop: Arc<AtomicBool>,
    /// Whether remote mouse and keyboard input is applied (host) or sent (viewer).
    pub input_allowed: Arc<AtomicBool>,

    pub peer: String,
    pub frames: FrameSlot,
    pub width: Arc<AtomicU32>,
    pub height: Arc<AtomicU32>,
    pub connected: Arc<AtomicBool>,
}

pub struct HostHandle {
    pub stop: Arc<AtomicBool>,
    pub port: u16,
}

#[derive(Clone)]
pub struct HostConfig {
    pub port: u16,
    pub password: Arc<Mutex<String>>,
    pub allow: Arc<Mutex<bool>>,
    pub download_dir: Arc<Mutex<String>>,
    pub quality: Arc<Mutex<u8>>,
    /// Whether the image quality may follow the link (`ad.image.quality_adaptive`).
    pub quality_adaptive: Arc<Mutex<bool>>,
    pub monitor: Arc<Mutex<usize>>,
    pub name: Arc<Mutex<String>>,
}

fn local_name_arc(name: &Arc<Mutex<String>>) -> String {
    name.lock().map(|n| n.clone()).unwrap_or_default()
}

fn normalise_address(address: &str) -> String {
    let a = address.trim();
    let a = a.strip_prefix("desklivre://").unwrap_or(a);
    if a.contains(':') {
        a.to_string()
    } else {
        format!("{a}:{DEFAULT_PORT}")
    }
}

fn resolve(address: &str) -> io::Result<SocketAddr> {
    address
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(ErrorKind::AddrNotAvailable, "endereço inválido"))
}

fn decode_jpeg(jpeg: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((w, h, rgba.into_raw()))
}

// ---------------------------------------------------------------- hosting ---

pub fn start_host(cfg: HostConfig, tx: Sender<UiEvent>) -> Option<HostHandle> {
    let port = cfg.port;
    let listener = TcpListener::bind(("0.0.0.0", port)).ok()?;
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    listener.set_nonblocking(true).ok()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let active = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        while !stop_thread.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, addr)) => {
                    if active.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
                        active.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    let cfg = cfg.clone();
                    let tx = tx.clone();
                    let active = active.clone();
                    thread::spawn(move || {
                        handle_host_connection(stream, addr, cfg, tx);
                        active.fetch_sub(1, Ordering::Relaxed);
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(120));
                }
                Err(_) => break,
            }
        }
    });
    Some(HostHandle { stop, port: bound_port })
}

fn handle_host_connection(
    stream: TcpStream,
    addr: SocketAddr,
    cfg: HostConfig,
    tx: Sender<UiEvent>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    // Everything below travels inside the Noise channel.
    let mut stream = match secure::handshake_responder(stream) {
        Ok(s) => s,
        Err(_) => return,
    };
    let hello_name = match read_item(&mut stream) {
        Ok(ReadItem::Msg(Msg::Hello { version, name, .. })) => {
            if version != PROTO_VERSION {
                let _ = write_json(
                    &mut stream,
                    &Msg::AuthFail { reason: "Versão do Desk Livre incompatível.".into() },
                );
                return;
            }
            name
        }
        _ => return,
    };
    let salt = random_salt();
    if write_json(&mut stream, &Msg::Challenge { salt: salt.clone() }).is_err() {
        return;
    }
    let (digest, auth_name) = match read_item(&mut stream) {
        Ok(ReadItem::Msg(Msg::Auth { digest, name })) => (digest, name),
        _ => return,
    };
    if !cfg.allow.lock().map(|a| *a).unwrap_or(true) {
        let _ = write_json(
            &mut stream,
            &Msg::AuthFail { reason: "Este computador não está aceitando conexões.".into() },
        );
        return;
    }

    let password = cfg.password.lock().map(|p| p.clone()).unwrap_or_default();
    let auto = !password.is_empty() && digest_eq(&digest, &digest_for(&salt, &password));
    if !password.is_empty() && !auto {
        thread::sleep(Duration::from_millis(AUTH_FAILURE_DELAY_MS));
        let _ = write_json(&mut stream, &Msg::AuthFail { reason: "Senha incorreta.".into() });
        return;
    }

    let peer = if auth_name.trim().is_empty() { hello_name } else { auth_name };

    if !auto {
        let (decide, answer) = channel::<bool>();
        if tx
            .send(UiEvent::IncomingRequest(IncomingRequest {
                peer: peer.clone(),
                addr: addr.ip().to_string(),
                decide,
            }))
            .is_err()
        {
            return;
        }
        match answer.recv_timeout(Duration::from_secs(INCOMING_ACCEPT_TIMEOUT_SECS)) {
            Ok(true) => {}
            Ok(false) => {
                let _ =
                    write_json(&mut stream, &Msg::AuthFail { reason: "Conexão recusada.".into() });
                return;
            }
            Err(_) => {
                let _ = write_json(
                    &mut stream,
                    &Msg::AuthFail { reason: "Ninguém respondeu ao pedido.".into() },
                );
                return;
            }
        }
    }
    let monitor = cfg.monitor.lock().map(|m| *m).unwrap_or(0);
    let (origin_x, origin_y, width, height) =
        capture::screen_bounds(monitor).unwrap_or((0, 0, 1920, 1080));
    let injector_offset = Arc::new(Mutex::new((origin_x, origin_y)));
    let my_name = local_name_arc(&cfg.name);
    if write_json(
        &mut stream,
        &Msg::AuthOk { name: my_name.clone(), width, height },
    )
    .is_err()
    {
        return;
    }
    let _ = stream.set_read_timeout(None);

    let stop = Arc::new(AtomicBool::new(false));
    let input_allowed = Arc::new(AtomicBool::new(true));
    let frames: FrameSlot = Arc::new(Mutex::new(None));
    let shared_width = Arc::new(AtomicU32::new(width));
    let shared_height = Arc::new(AtomicU32::new(height));
    let connected = Arc::new(AtomicBool::new(true));
    let (cmd_tx, cmd_rx) = channel::<SessionCmd>();
    let handle = SessionHandle {
        cmd_tx,
        stop: stop.clone(),
        input_allowed: input_allowed.clone(),

        peer: peer.clone(),
        frames,
        width: shared_width.clone(),
        height: shared_height.clone(),
        connected,
    };
    if tx.send(UiEvent::HostSession(handle)).is_err() {
        return;
    }

    let (reader, mut writer) = match stream.split() {
        Ok(pair) => pair,
        Err(_) => return,
    };
    let stop_reader = stop.clone();
    let input_reader = input_allowed;
    let tx_reader = tx.clone();
    let download_dir = cfg.download_dir.clone();
    let offset_reader = injector_offset.clone();
    thread::spawn(move || {
        let mut injector = Injector::new(offset_reader);
        let mut incoming: Option<FileReceiver> = None;
        let mut reader = reader;
        loop {
            if stop_reader.load(Ordering::Relaxed) {
                break;
            }
            match read_item(&mut reader) {
                Ok(ReadItem::Msg(msg)) => match msg {
                    Msg::Input(event) => {
                        if input_reader.load(Ordering::Relaxed) {
                            if let Some(inj) = injector.as_mut() {
                                inj.apply(&event);
                            }
                        }
                    }
                    Msg::Clipboard { text } => {
                        let _ = tx_reader.send(UiEvent::Clipboard { text });
                    }
                    Msg::Chat { from, text } => {
                        let _ = tx_reader.send(UiEvent::Chat { from, text });
                    }
                    Msg::FileOffer { name, size } => {
                        begin_incoming(&mut incoming, &download_dir, &name, size, &tx_reader);
                    }
                    Msg::FileDone { ok } => {
                        finish_incoming(&mut incoming, ok, &tx_reader);
                    }
                    Msg::Bye { reason } => {
                        if let Some(f) = incoming.take() {
                            f.abort();
                        }
                        let _ = tx_reader.send(UiEvent::Disconnected { reason });
                        stop_reader.store(true, Ordering::Relaxed);
                        break;
                    }
                    _ => {}
                },
                Ok(ReadItem::File(chunk)) => {
                    write_incoming(&mut incoming, &chunk, &tx_reader);
                }
                Ok(ReadItem::Frame { .. }) => {}
                Err(_) => {
                    if let Some(f) = incoming.take() {
                        f.abort();
                    }
                    let _ = tx_reader.send(UiEvent::Disconnected {
                        reason: "A conexão foi encerrada.".into(),
                    });
                    stop_reader.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
    });

    let mut last_jpeg: Vec<u8> = Vec::new();
    let mut effective_quality = cfg.quality.lock().map(|q| *q).unwrap_or(1);
    let mut chosen_quality = effective_quality;
    let mut last_chosen = chosen_quality;
    let mut last_monitor = monitor;
    let mut commands_open = true;
    while !stop.load(Ordering::Relaxed) {
        if commands_open {
            loop {
                match cmd_rx.try_recv() {
                    Ok(SessionCmd::Stop) => {
                        let _ = write_json(&mut writer, &Msg::Bye { reason: "Sessão encerrada".into() });
                        stop.store(true, Ordering::Relaxed);
                    }
                    Ok(SessionCmd::Clipboard(text)) => {
                        let _ = write_json(&mut writer, &Msg::Clipboard { text });
                    }
                    Ok(SessionCmd::Chat(text)) => {
                        let _ = write_json(&mut writer, &Msg::Chat { from: my_name.clone(), text });
                    }
                    Ok(SessionCmd::SendFile(path)) => {
                        send_file(&mut writer, &path, &tx);
                    }
                    Ok(SessionCmd::Input(_)) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // The UI dropped its handle; keep the session running
                        // until it is stopped from the other side.
                        commands_open = false;
                        break;
                    }
                }
            }
        }
        chosen_quality = cfg.quality.lock().map(|q| *q).unwrap_or(chosen_quality);
        let adaptive = cfg.quality_adaptive.lock().map(|a| *a).unwrap_or(true);
        let monitor = cfg.monitor.lock().map(|m| *m).unwrap_or(0);
        // A monitor change mid-session moves both the capture and the point
        // where remote input is injected, and tells the viewer the new size.
        if monitor != last_monitor {
            last_monitor = monitor;
            if let Some((ox, oy, w, h)) = capture::screen_bounds(monitor) {
                if let Ok(mut offset) = injector_offset.lock() {
                    *offset = (ox, oy);
                }
                shared_width.store(w, Ordering::Relaxed);
                shared_height.store(h, Ordering::Relaxed);
                let _ = write_json(&mut writer, &Msg::Screen { width: w, height: h });
            }
        }
        let max_width = max_frame_width(effective_quality);
        if let Some(cap) = capture::capture(monitor, max_width, effective_quality) {
            let bytes = cap.jpeg.len();
            if cap.jpeg != last_jpeg {
                if write_frame(&mut writer, cap.width, cap.height, &cap.jpeg).is_err() {
                    break;
                }
                last_jpeg = cap.jpeg;
            }
            // The original only adapts when both its image and session
            // switches are on (FUN_1096e440); a session here always allows it.
            next_effective_quality(
                &mut effective_quality,
                chosen_quality,
                &mut last_chosen,
                bytes,
                adaptive_quality_enabled(adaptive, true),
            );
        }
        thread::sleep(Duration::from_millis(FRAME_INTERVAL_MS));
    }
    stop.store(true, Ordering::Relaxed);
    let _ = tx.send(UiEvent::Disconnected { reason: "Sessão encerrada.".into() });
}

// ----------------------------------------------------------------- joining ---

pub fn connect(
    address: &str,
    password: &str,
    my_name: &str,
    download_dir: Arc<Mutex<String>>,
    tx: Sender<UiEvent>,
) -> SessionHandle {
    let (cmd_tx, cmd_rx) = channel::<SessionCmd>();
    let stop = Arc::new(AtomicBool::new(false));
    let frames: FrameSlot = Arc::new(Mutex::new(None));
    let width = Arc::new(AtomicU32::new(0));
    let height = Arc::new(AtomicU32::new(0));
    let connected = Arc::new(AtomicBool::new(false));
    let input_allowed = Arc::new(AtomicBool::new(true));
    let handle = SessionHandle {
        cmd_tx,
        stop: stop.clone(),
        input_allowed,

        peer: address.to_string(),
        frames: frames.clone(),
        width: width.clone(),
        height: height.clone(),
        connected: connected.clone(),
    };

    let address = normalise_address(address);
    let password = password.to_string();
    let my_name = my_name.to_string();
    thread::spawn(move || {
        let result = client_inner(
            &address,
            &password,
            &my_name,
            download_dir,
            frames,
            width,
            height,
            connected,
            cmd_rx,
            stop.clone(),
            tx.clone(),
        );
        match result {
            Ok(()) => {
                stop.store(true, Ordering::Relaxed);
                let _ = tx.send(UiEvent::Disconnected { reason: "Conexão encerrada.".into() });
            }
            Err(e) => {
                stop.store(true, Ordering::Relaxed);
                let _ = tx.send(UiEvent::Error { text: format!("Não foi possível conectar: {e}") });
            }
        }
    });

    handle
}

#[allow(clippy::too_many_arguments)]
fn client_inner(
    address: &str,
    password: &str,
    my_name: &str,
    download_dir: Arc<Mutex<String>>,
    frames: FrameSlot,
    width: Arc<AtomicU32>,
    height: Arc<AtomicU32>,
    connected: Arc<AtomicBool>,
    cmd_rx: Receiver<SessionCmd>,
    stop: Arc<AtomicBool>,
    tx: Sender<UiEvent>,
) -> io::Result<()> {
    let addr = resolve(address)?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(6))?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(Duration::from_secs(20)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(20)))?;
    // The viewer is the Noise initiator; everything after this is encrypted.
    let mut stream = secure::handshake_initiator(tcp)?;
    write_json(
        &mut stream,
        &Msg::Hello { version: PROTO_VERSION, name: my_name.to_string(), desk_id: String::new() },
    )?;
    let salt = match read_item(&mut stream)? {
        ReadItem::Msg(Msg::Challenge { salt }) => salt,
        _ => return Err(io::Error::new(ErrorKind::InvalidData, "resposta inesperada")),
    };
    write_json(
        &mut stream,
        &Msg::Auth { digest: digest_for(&salt, password), name: my_name.to_string() },
    )?;

    let peer = match read_item(&mut stream)? {
        ReadItem::Msg(Msg::AuthOk { name, width: w, height: h }) => {
            width.store(w, Ordering::Relaxed);
            height.store(h, Ordering::Relaxed);
            connected.store(true, Ordering::Relaxed);
            let _ = tx.send(UiEvent::Connected { peer: name.clone(), width: w, height: h });
            name
        }
        ReadItem::Msg(Msg::AuthFail { reason }) => {
            return Err(io::Error::new(ErrorKind::ConnectionRefused, reason));
        }
        _ => return Err(io::Error::new(ErrorKind::InvalidData, "resposta inesperada")),
    };
    let _ = peer;
    let _ = stream.set_read_timeout(None);

    let (reader, mut writer) = stream.split()?;
    let stop_reader = stop.clone();
    let tx_reader = tx.clone();
    thread::spawn(move || {
        read_client_stream(reader, frames, download_dir, stop_reader, tx_reader);
    });

    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = write_json(&mut writer, &Msg::Bye { reason: "Sessão encerrada".into() });
            break;
        }
        match cmd_rx.recv_timeout(Duration::from_millis(60)) {
            Ok(SessionCmd::Input(event)) => {
                if write_json(&mut writer, &Msg::Input(event)).is_err() {
                    break;
                }
            }
            Ok(SessionCmd::Clipboard(text)) => {
                if write_json(&mut writer, &Msg::Clipboard { text }).is_err() {
                    break;
                }
            }
            Ok(SessionCmd::Chat(text)) => {
                if write_json(&mut writer, &Msg::Chat { from: my_name.to_string(), text }).is_err() {
                    break;
                }
            }
            Ok(SessionCmd::SendFile(path)) => {
                send_file(&mut writer, &path, &tx);
            }
            Ok(SessionCmd::Stop) => {
                let _ = write_json(&mut writer, &Msg::Bye { reason: "Sessão encerrada".into() });
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn read_client_stream(
    mut stream: impl Read,
    frames: FrameSlot,
    download_dir: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    tx: Sender<UiEvent>,
) {
    let mut incoming: Option<FileReceiver> = None;
    // Decoding is much slower than reading. Hand frames to one decoder thread
    // through a one-slot channel and drop frames it cannot keep up with: the
    // socket is then always drained, so the host's sender never backs up and
    // the control channel (input, clipboard, files) keeps flowing.
    let (frame_tx, frame_rx) = std::sync::mpsc::sync_channel::<(u32, u32, Vec<u8>)>(1);
    let frames_decoder = frames.clone();
    let stop_decoder = stop.clone();
    thread::spawn(move || {
        let mut seq = 0u64;
        while let Ok((width, height, jpeg)) = frame_rx.recv() {
            if stop_decoder.load(Ordering::Relaxed) {
                break;
            }
            if let Some((w, h, rgba)) = decode_jpeg(&jpeg) {
                seq += 1;
                if let Ok(mut slot) = frames_decoder.lock() {
                    *slot = Some(FrameData {
                        width: if w > 0 { w } else { width },
                        height: if h > 0 { h } else { height },
                        rgba,
                        jpeg,
                        seq,
                    });
                }
            }
        }
    });
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match read_item(&mut stream) {
            Ok(ReadItem::Frame { width, height, jpeg }) => {
                let _ = frame_tx.try_send((width, height, jpeg));
            }
            Ok(ReadItem::Msg(msg)) => match msg {
                Msg::Clipboard { text } => {
                    let _ = tx.send(UiEvent::Clipboard { text });
                }
                Msg::Chat { from, text } => {
                    let _ = tx.send(UiEvent::Chat { from, text });
                }
                Msg::Screen { width, height } => {
                    let _ = tx.send(UiEvent::Screen { width, height });
                }
                Msg::FileOffer { name, size } => {
                    begin_incoming(&mut incoming, &download_dir, &name, size, &tx);
                }
                Msg::FileDone { ok } => {
                    finish_incoming(&mut incoming, ok, &tx);
                }
                Msg::Bye { reason } => {
                    if let Some(f) = incoming.take() {
                        f.abort();
                    }
                    let _ = tx.send(UiEvent::Disconnected { reason });
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
                _ => {}
            },
            Ok(ReadItem::File(chunk)) => {
                write_incoming(&mut incoming, &chunk, &tx);
            }
            Err(_) => {
                if let Some(f) = incoming.take() {
                    f.abort();
                }
                let _ = tx.send(UiEvent::Disconnected { reason: "A conexão foi encerrada.".into() });
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }
    }
}

fn send_file(stream: &mut impl Write, path: &Path, tx: &Sender<UiEvent>) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "arquivo".into());
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if write_json(stream, &Msg::FileOffer { name: name.clone(), size }).is_err() {
        return;
    }
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => {
            let _ = write_json(stream, &Msg::FileDone { ok: false });
            return;
        }
    };
    let mut buf = vec![0u8; FILE_CHUNK];
    let mut done = 0u64;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if write_file_chunk(stream, &buf[..n]).is_err() {
                    return;
                }
                done += n as u64;
                let _ = tx.send(UiEvent::FileProgress { name: name.clone(), done, total: size });
            }
            Err(_) => {
                let _ = write_json(stream, &Msg::FileDone { ok: false });
                return;
            }
        }
    }
    let _ = write_json(stream, &Msg::FileDone { ok: true });
}

struct FileReceiver {
    file: File,
    name: String,
    path: PathBuf,
    done: u64,
    total: u64,
    last_report: u64,
}

impl FileReceiver {
    fn start(dir: &Arc<Mutex<String>>, name: &str, size: u64) -> Option<Self> {
        let dir = PathBuf::from(dir.lock().ok()?.clone());
        fs::create_dir_all(&dir).ok()?;
        let clean = Path::new(name)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "arquivo".into());
        let path = unique_path(&dir, &clean);
        let file = File::create(&path).ok()?;
        Some(Self {
            file,
            name: clean,
            path,
            done: 0,
            total: size,
            last_report: 0,
        })
    }

    fn write(&mut self, chunk: &[u8], tx: &Sender<UiEvent>) -> bool {
        match self.file.write_all(chunk) {
            Ok(()) => {
                self.done += chunk.len() as u64;
                if self.done - self.last_report >= 256 * 1024 {
                    self.last_report = self.done;
                    let _ = tx.send(UiEvent::FileProgress {
                        name: self.name.clone(),
                        done: self.done,
                        total: self.total,
                    });
                }
                true
            }
            Err(_) => false,
        }
    }

    fn finish(mut self) -> (String, String) {
        let _ = self.file.flush();
        (self.name, self.path.display().to_string())
    }

    /// Gives up a partial transfer: closes the file and deletes what was written.
    fn abort(self) {
        let FileReceiver { file, path, .. } = self;
        drop(file);
        let _ = fs::remove_file(&path);
    }
}

/// Starts receiving a file, abandoning any partial transfer still in progress.
fn begin_incoming(
    incoming: &mut Option<FileReceiver>,
    dir: &Arc<Mutex<String>>,
    name: &str,
    size: u64,
    tx: &Sender<UiEvent>,
) {
    if let Some(old) = incoming.take() {
        old.abort();
    }
    *incoming = FileReceiver::start(dir, name, size);
    if let Some(f) = incoming {
        let _ = tx.send(UiEvent::FileProgress {
            name: f.name.clone(),
            done: 0,
            total: size,
        });
    }
}

/// Writes one chunk; on a disk error the partial file is removed and reported.
fn write_incoming(incoming: &mut Option<FileReceiver>, chunk: &[u8], tx: &Sender<UiEvent>) {
    let failed = match incoming {
        Some(f) => !f.write(chunk, tx),
        None => false,
    };
    if failed {
        if let Some(f) = incoming.take() {
            f.abort();
        }
        let _ = tx.send(UiEvent::Error {
            text: "Falha ao gravar o arquivo recebido.".into(),
        });
    }
}

/// Ends a transfer: keeps the file when the sender finished, deletes it otherwise.
fn finish_incoming(incoming: &mut Option<FileReceiver>, ok: bool, tx: &Sender<UiEvent>) {
    let Some(f) = incoming.take() else { return };
    if ok {
        let (name, path) = f.finish();
        let _ = tx.send(UiEvent::FileReceived { name, path });
    } else {
        f.abort();
        let _ = tx.send(UiEvent::Error {
            text: "O outro computador não conseguiu enviar o arquivo.".into(),
        });
    }
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for i in 1..1000 {
        let candidate = if ext.is_empty() {
            dir.join(format!("{stem} ({i})"))
        } else {
            dir.join(format!("{stem} ({i}).{ext}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(name)
}

// -------------------------------------------------------------- discovery ---

#[derive(Serialize, Deserialize, Clone)]
struct Beacon {
    name: String,
    desk_id: String,
    port: u16,
    instance: String,
}

#[derive(Clone)]
pub struct Nearby {
    pub name: String,
    pub desk_id: String,
    pub addr: String,
    pub last: Instant,
}

pub struct Discovery {
    pub stop: Arc<AtomicBool>,
    pub peers: Arc<Mutex<Vec<Nearby>>>,
}

pub fn start_discovery(
    instance: String,
    name: Arc<Mutex<String>>,
    port: Arc<AtomicU32>,
    desk_id: String,
) -> Option<Discovery> {
    let group = Ipv4Addr::from(DISCOVERY_MULTICAST_IP);
    // The original tries a few ports around the discovery port
    // (`ad.discovery.port_range=3`); take the first one that is free.
    let mut bound = None;
    for offset in 0..DISCOVERY_PORT_RANGE {
        if let Ok(s) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT + offset)) {
            bound = Some(s);
            break;
        }
    }
    let socket = bound?;
    socket.join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED).ok()?;
    socket.set_multicast_loop_v4(false).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
    let stop = Arc::new(AtomicBool::new(false));
    let peers: Arc<Mutex<Vec<Nearby>>> = Arc::new(Mutex::new(Vec::new()));
    let stop_thread = stop.clone();
    let peers_thread = peers.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 2048];
        let mut last_sent = Instant::now() - Duration::from_secs(10);
        while !stop_thread.load(Ordering::Relaxed) {
            if last_sent.elapsed() >= Duration::from_millis(DISCOVERY_REPEAT_INTERVAL_MS) {
                let beacon = Beacon {
                    name: name.lock().map(|n| n.clone()).unwrap_or_default(),
                    desk_id: desk_id.clone(),
                    port: port.load(Ordering::Relaxed) as u16,
                    instance: instance.clone(),
                };
                if let Ok(data) = serde_json::to_vec(&beacon) {
                    for offset in 0..DISCOVERY_PORT_RANGE {
                        let _ = socket.send_to(&data, (group, DISCOVERY_PORT + offset));
                    }
                }
                last_sent = Instant::now();
            }
            if let Ok((n, src)) = socket.recv_from(&mut buf) {
                if let Ok(beacon) = serde_json::from_slice::<Beacon>(&buf[..n]) {
                    if beacon.instance == instance {
                        continue;
                    }
                    let addr = format!("{}:{}", src.ip(), beacon.port);
                    if let Ok(mut list) = peers_thread.lock() {
                        if let Some(found) = list.iter_mut().find(|p| p.addr == addr) {
                            found.last = Instant::now();
                            found.name = beacon.name;
                        } else {
                            list.push(Nearby {
                                name: beacon.name,
                                desk_id: beacon.desk_id,
                                addr,
                                last: Instant::now(),
                            });
                        }
                    }
                }
            }
            if let Ok(mut list) = peers_thread.lock() {
                list.retain(|p| p.last.elapsed() < Duration::from_millis(DISCOVERY_BUFFER_INTERVAL_MS));
            }
        }
    });
    Some(Discovery { stop, peers })
}

// ------------------------------------------------------------------- misc ---

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("desklivre-test-{tag}-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn wait_until(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        check()
    }

    #[test]
    fn host_and_viewer_exchange_a_frame_and_a_file() {
        let (tx, rx) = channel();
        let host_dir = temp_dir("host");
        let cfg = HostConfig {
            port: 0,
            password: Arc::new(Mutex::new("segredo".into())),
            allow: Arc::new(Mutex::new(true)),
            download_dir: Arc::new(Mutex::new(host_dir.display().to_string())),
            quality: Arc::new(Mutex::new(0)),
            quality_adaptive: Arc::new(Mutex::new(true)),
            monitor: Arc::new(Mutex::new(0)),
            name: Arc::new(Mutex::new("Host de teste".into())),
        };
        let host = start_host(cfg, tx.clone()).expect("host starts");
        let address = format!("127.0.0.1:{}", host.port);

        let session = connect(
            &address,
            "segredo",
            "Viewer de teste",
            Arc::new(Mutex::new(temp_dir("client").display().to_string())),
            tx,
        );

        let mut connected = false;
        let mut got_frame = false;
        let mut seen: Vec<String> = Vec::new();
        wait_until(Duration::from_secs(20), || {
            while let Ok(event) = rx.try_recv() {
                match &event {
                    UiEvent::Connected { peer, .. } => {
                        connected = true;
                        seen.push(format!("Connected {peer}"));
                    }
                    UiEvent::Error { text } => seen.push(format!("Error {text}")),
                    UiEvent::Disconnected { reason } => seen.push(format!("Disconnected {reason}")),
                    UiEvent::HostSession(_) => seen.push("HostSession".into()),
                    _ => {}
                }
            }
            if session.frames.lock().map(|f| f.is_some()).unwrap_or(false) {
                got_frame = true;
            }
            connected && got_frame
        });
        eprintln!(
            "events: {seen:?} connected_flag={} frame={got_frame}",
            session.connected.load(Ordering::Relaxed)
        );
        assert!(connected, "o visualizador conectou");
        assert!(got_frame, "um quadro de tela chegou");

        let source = temp_dir("source").join("ola.txt");
        fs::write(&source, b"ola mundo").unwrap();
        let _ = session.cmd_tx.send(SessionCmd::SendFile(source));
        let received = host_dir.join("ola.txt");
        assert!(
            wait_until(Duration::from_secs(15), || received.exists()
                && fs::read(&received).map(|d| d == b"ola mundo").unwrap_or(false)),
            "o arquivo chegou inteiro no hospedeiro"
        );

        session.stop.store(true, Ordering::Relaxed);
        let _ = session.cmd_tx.send(SessionCmd::Stop);
        host.stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn wrong_password_is_rejected() {
        let (tx, rx) = channel();
        let cfg = HostConfig {
            port: 0,
            password: Arc::new(Mutex::new("segredo".into())),
            allow: Arc::new(Mutex::new(true)),
            download_dir: Arc::new(Mutex::new(temp_dir("reject").display().to_string())),
            quality: Arc::new(Mutex::new(1)),
            quality_adaptive: Arc::new(Mutex::new(true)),
            monitor: Arc::new(Mutex::new(0)),
            name: Arc::new(Mutex::new("Host de teste".into())),
        };
        let host = start_host(cfg, tx.clone()).expect("host starts");
        let address = format!("127.0.0.1:{}", host.port);
        let session = connect(
            &address,
            "senha errada",
            "Viewer de teste",
            Arc::new(Mutex::new(temp_dir("reject-client").display().to_string())),
            tx,
        );

        let mut error = None;
        wait_until(Duration::from_secs(20), || {
            while let Ok(event) = rx.try_recv() {
                if let UiEvent::Error { text } = event {
                    error = Some(text);
                }
            }
            error.is_some()
        });
        let error = error.expect("o erro de senha chegou");
        assert!(error.contains("Senha incorreta"), "erro inesperado: {error}");

        session.stop.store(true, Ordering::Relaxed);
        host.stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn adaptive_quality_drops_recovers_and_resets() {
        let mut effective = 2u8;
        let mut last_chosen = 2u8;
        // A big frame lowers one level per frame, down to the floor.
        next_effective_quality(&mut effective, 2, &mut last_chosen, ADAPTIVE_DOWNSHIFT_BYTES + 1, true);
        assert_eq!(effective, 1);
        next_effective_quality(&mut effective, 2, &mut last_chosen, ADAPTIVE_DOWNSHIFT_BYTES + 1, true);
        assert_eq!(effective, 0);
        next_effective_quality(&mut effective, 2, &mut last_chosen, ADAPTIVE_DOWNSHIFT_BYTES + 1, true);
        assert_eq!(effective, 0, "não desce abaixo de zero");
        // A small frame brings it back up, but never above the person's choice.
        next_effective_quality(&mut effective, 2, &mut last_chosen, ADAPTIVE_UPSHIFT_BYTES - 1, true);
        assert_eq!(effective, 1);
        // A manual preset change wins over the adaptation.
        next_effective_quality(&mut effective, 0, &mut last_chosen, ADAPTIVE_DOWNSHIFT_BYTES + 1, true);
        assert_eq!(effective, 0);
        // With adaptation off the preset is used as-is.
        let mut effective = 1u8;
        next_effective_quality(&mut effective, 2, &mut last_chosen, ADAPTIVE_DOWNSHIFT_BYTES + 1, false);
        assert_eq!(effective, 2);
    }
}
