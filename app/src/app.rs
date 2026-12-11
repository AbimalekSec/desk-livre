//! The whole desktop window: home, settings and remote session screens.

use crate::config::{self, Settings};
use crate::net::{
    connect, start_discovery, start_host, Discovery, HostConfig, HostHandle, Nearby,
    Role, SessionCmd, SessionHandle, UiEvent,
};
use crate::protocol::{InputEvent, RemoteKey};
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin,
    PointerButton, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ palette

const BG: Color32 = Color32::from_rgb(13, 18, 28);
const CARD: Color32 = Color32::from_rgb(23, 30, 44);
const CARD2: Color32 = Color32::from_rgb(32, 41, 59);
const INPUT: Color32 = Color32::from_rgb(16, 22, 34);
const BORDER: Color32 = Color32::from_rgb(42, 54, 74);
const TEXT: Color32 = Color32::from_rgb(230, 235, 243);
const MUTED: Color32 = Color32::from_rgb(146, 158, 178);
const ACCENT: Color32 = Color32::from_rgb(45, 212, 191);
const ACCENT_DARK: Color32 = Color32::from_rgb(5, 42, 38);
const BLUE: Color32 = Color32::from_rgb(96, 165, 250);
const DANGER: Color32 = Color32::from_rgb(248, 113, 113);
const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const WARN: Color32 = Color32::from_rgb(251, 191, 36);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Settings,
    Session,
}

#[derive(Clone, Copy)]
enum ToastKind {
    Ok,
    Info,
    Warn,
    Error,
}

impl ToastKind {
    fn color(self) -> Color32 {
        match self {
            ToastKind::Ok => ACCENT,
            ToastKind::Info => BLUE,
            ToastKind::Warn => WARN,
            ToastKind::Error => DANGER,
        }
    }
}

struct Toast {
    text: String,
    kind: ToastKind,
    until: Instant,
}

struct IncomingUi {
    peer: String,
    addr: String,
    decide: Sender<bool>,
    since: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionTab {
    Files,
    Clipboard,
    Chat,
    Info,
}

struct Transfer {
    name: String,
    detail: String,
    done: u64,
    total: u64,
}

/// Frames of a session saved as a numbered JPEG sequence, with a small log.
struct Recording {
    dir: PathBuf,
    frames: u64,
    started: Instant,
}

impl Drop for Recording {
    fn drop(&mut self) {
        let info = format!(
            "Fim: {} s depois\nQuadros gravados: {}\n",
            self.started.elapsed().as_secs(),
            self.frames
        );
        let path = self.dir.join("sessao.txt");
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::write(path, old + &info);
    }
}

struct ChatLine {
    from: String,
    text: String,
    mine: bool,
}

#[derive(Default)]
struct ModState {
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
}

struct SessionUi {
    handle: SessionHandle,
    peer: String,
    role: Role,
    width: u32,
    height: u32,
    texture: Option<TextureHandle>,
    last_seq: u64,
    tab: SessionTab,
    chat: Vec<ChatLine>,
    chat_input: String,
    chat_focused: bool,
    clipboard_text: String,
    clipboard_auto: bool,
    last_clipboard: String,
    last_poll: Instant,
    transfers: Vec<Transfer>,
    progress: Option<(String, u64, u64)>,
    recording: Option<Recording>,
    keyboard: bool,
    panel: bool,
    /// Session features the person left enabled in the settings
    /// (`ad.features.session.chat`, `ad.features.file_manager`,
    /// `ad.features.screen_recording`).
    chat_enabled: bool,
    files_enabled: bool,
    recording_enabled: bool,
    started: Instant,
    last_mouse: Option<(i32, i32)>,
    mouse_down: [bool; 3],
    mods: ModState,
    end_requested: bool,
}

impl SessionUi {
    fn new(handle: SessionHandle, peer: String, role: Role) -> Self {
        let width = handle.width.load(Ordering::Relaxed);
        let height = handle.height.load(Ordering::Relaxed);
        Self {
            handle,
            peer,
            role,
            width,
            height,
            texture: None,
            last_seq: 0,
            tab: SessionTab::Files,
            chat: Vec::new(),
            chat_input: String::new(),
            chat_focused: false,
            clipboard_text: String::new(),
            clipboard_auto: false,
            last_clipboard: String::new(),
            last_poll: Instant::now(),
            transfers: Vec::new(),
            progress: None,
            recording: None,
            keyboard: role == Role::Client,
            panel: true,
            chat_enabled: true,
            files_enabled: true,
            recording_enabled: true,
            started: Instant::now(),
            last_mouse: None,
            mouse_down: [false; 3],
            mods: ModState::default(),
            end_requested: false,
        }
    }

    fn send(&self, event: InputEvent) {
        let _ = self.handle.cmd_tx.send(SessionCmd::Input(event));
    }
}

pub struct Shot {
    path: PathBuf,
    frames: u64,
    requested: bool,
    requested_at: Option<Instant>,
    attempts: u32,
    saved: Arc<AtomicBool>,
    done: bool,
}

impl Shot {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            frames: 0,
            requested: false,
            requested_at: None,
            attempts: 0,
            saved: Arc::new(AtomicBool::new(false)),
            done: false,
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        if self.done {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.saved.load(Ordering::Relaxed) {
            self.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.frames < 120 {
            self.frames += 1;
            ctx.request_repaint();
            return;
        }
        // A failed save must not hang the window forever: retry a couple of
        // times and then close anyway.
        if self.requested
            && self
                .requested_at
                .map(|at| at.elapsed() > Duration::from_secs(5))
                .unwrap_or(true)
        {
            if self.attempts >= 3 {
                self.done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.requested = false;
        }
        if !self.requested {
            self.requested = true;
            self.attempts += 1;
            self.requested_at = Some(Instant::now());
            let path = self.path.clone();
            let saved = self.saved.clone();
            let ctx2 = ctx.clone();
            ctx.request_screenshot(move |image| {
                if save_color_image(&path, &image).is_ok() {
                    saved.store(true, Ordering::Relaxed);
                }
                ctx2.request_repaint();
            });
        }
        ctx.request_repaint();
    }
}

fn save_color_image(path: &std::path::Path, image: &egui::ColorImage) -> Result<(), String> {
    let [w, h] = image.resolution();
    let mut rgba = Vec::with_capacity(w * h * 4);
    for p in image.pixels() {
        rgba.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
    }
    let buffer: image::RgbaImage =
        image::ImageBuffer::from_raw(w as u32, h as u32, rgba).ok_or("imagem inválida")?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    buffer.save(path).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------- app

pub struct App {
    settings: Settings,
    screen: Screen,
    connect_addr: String,
    connect_password: String,
    show_password: bool,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    host: Option<HostHandle>,
    host_cfg: Option<HostConfig>,
    discovery: Option<Discovery>,
    name_arc: Arc<Mutex<String>>,
    port_arc: Arc<AtomicU32>,
    incoming: Option<IncomingUi>,
    session: Option<SessionUi>,
    toasts: Vec<Toast>,
    shot: Option<Shot>,
    desk_id: String,
    instance: String,
    /// Monitor change waiting to be applied after
    /// `MONITOR_SWITCH_TIMEOUT_MS` (`ad.session.timeout.monitor_switch`).
    pending_monitor: Option<(usize, Instant)>,
    show_all_recent: bool,
    show_all_favorites: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shot: Option<Shot>) -> Self {
        configure_style(&cc.egui_ctx);
        let settings = Settings::load();
        let (tx, rx) = channel();
        let name_arc = Arc::new(Mutex::new(settings.display_name.clone()));
        let port_arc = Arc::new(AtomicU32::new(settings.port as u32));
        let desk_id = config::desk_id();
        // Random, not just the PID: two machines can easily run the same PID,
        // and discovery must not ignore each other's beacons because of that.
        let instance = format!("{:x}{:x}", std::process::id(), rand::random::<u64>());
        let mut app = Self {
            settings,
            screen: Screen::Home,
            connect_addr: String::new(),
            connect_password: String::new(),
            show_password: false,
            tx,
            rx,
            host: None,
            host_cfg: None,
            discovery: None,
            name_arc,
            port_arc,
            incoming: None,
            session: None,
            toasts: Vec::new(),
            shot,
            desk_id,
            instance,
            pending_monitor: None,
            show_all_recent: false,
            show_all_favorites: false,
        };
        if app.shot.is_none() {
            app.spawn_host();
            app.spawn_discovery();
        }
        app
    }

    fn spawn_host(&mut self) {
        if let Some(host) = self.host.take() {
            host.stop.store(true, Ordering::Relaxed);
        }
        let cfg = HostConfig {
            port: self.settings.port,
            password: Arc::new(Mutex::new(self.settings.password.clone())),
            allow: Arc::new(Mutex::new(self.settings.allow_connections)),
            download_dir: Arc::new(Mutex::new(self.settings.download_dir.clone())),
            quality: Arc::new(Mutex::new(self.settings.quality)),
            quality_adaptive: Arc::new(Mutex::new(self.settings.quality_adaptive)),
            monitor: Arc::new(Mutex::new(self.settings.monitor)),
            name: self.name_arc.clone(),
        };
        self.host_cfg = Some(cfg.clone());
        self.host = start_host(cfg, self.tx.clone());
        if self.host.is_none() {
            self.toast(
                format!("A porta {} já está em uso. Escolha outra nos ajustes.", self.settings.port),
                ToastKind::Error,
            );
        }
    }

    fn spawn_discovery(&mut self) {
        if let Some(d) = self.discovery.take() {
            d.stop.store(true, Ordering::Relaxed);
        }
        self.discovery = start_discovery(
            self.instance.clone(),
            self.name_arc.clone(),
            self.port_arc.clone(),
            self.desk_id.clone(),
        );
    }

    fn sync_live_settings(&mut self) {
        let Some(cfg) = self.host_cfg.clone() else {
            return;
        };
        if let Ok(mut v) = cfg.password.lock() {
            *v = self.settings.password.clone();
        }
        if let Ok(mut v) = cfg.allow.lock() {
            *v = self.settings.allow_connections;
        }
        if let Ok(mut v) = cfg.download_dir.lock() {
            *v = self.settings.download_dir.clone();
        }
        if let Ok(mut v) = cfg.quality.lock() {
            *v = self.settings.quality;
        }
        if let Ok(mut v) = cfg.quality_adaptive.lock() {
            *v = self.settings.quality_adaptive;
        }
        // A monitor change is applied only after the original's switch
        // timeout (`ad.session.timeout.monitor_switch=750`), so a quick
        // sequence of choices does not restart capture each time.
        let live_monitor = cfg.monitor.lock().map(|m| *m).unwrap_or(self.settings.monitor);
        if self.settings.monitor == live_monitor {
            self.pending_monitor = None;
        } else {
            match self.pending_monitor {
                Some((target, since)) if target == self.settings.monitor => {
                    if since.elapsed()
                        >= Duration::from_millis(crate::mechanics::MONITOR_SWITCH_TIMEOUT_MS)
                    {
                        if let Ok(mut v) = cfg.monitor.lock() {
                            *v = self.settings.monitor;
                        }
                        self.pending_monitor = None;
                    }
                }
                _ => self.pending_monitor = Some((self.settings.monitor, Instant::now())),
            }
        }
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toasts.push(Toast { text: text.into(), kind, until: Instant::now() + Duration::from_secs(5) });
    }

    fn apply_settings(&mut self) {
        self.settings.save();
        if let Ok(mut name) = self.name_arc.lock() {
            *name = self.settings.display_name.clone();
        }
        self.port_arc.store(self.settings.port as u32, Ordering::Relaxed);
        if let Some(cfg) = &self.host_cfg {
            if let Ok(mut v) = cfg.password.lock() {
                *v = self.settings.password.clone();
            }
            if let Ok(mut v) = cfg.allow.lock() {
                *v = self.settings.allow_connections;
            }
            if let Ok(mut v) = cfg.download_dir.lock() {
                *v = self.settings.download_dir.clone();
            }
            if let Ok(mut v) = cfg.quality.lock() {
                *v = self.settings.quality;
            }
            if let Ok(mut v) = cfg.quality_adaptive.lock() {
                *v = self.settings.quality_adaptive;
            }
            // The monitor follows through sync_live_settings, after the
            // original's 750 ms switch timeout.
        }
        let port_changed = self.host.as_ref().map(|h| h.port != self.settings.port).unwrap_or(true);
        if port_changed {
            self.spawn_host();
        }
        self.toast("Ajustes salvos.", ToastKind::Ok);
    }

    fn start_connect(&mut self) {
        let address = self.connect_addr.trim().to_string();
        if address.is_empty() {
            self.toast("Digite o endereço do outro computador.", ToastKind::Warn);
            return;
        }
        self.settings.add_recent("", &address);
        self.settings.save();
        let download = Arc::new(Mutex::new(self.settings.download_dir.clone()));
        let handle = connect(
            &address,
            &self.connect_password,
            &self.settings.display_name,
            download,
            self.tx.clone(),
        );
        let mut session = SessionUi::new(handle, address, Role::Client);
        session.clipboard_auto = self.settings.clipboard_sync;
        session.chat_enabled = self.settings.chat_enabled;
        session.files_enabled = self.settings.file_manager_enabled;
        session.recording_enabled = self.settings.screen_recording_enabled;
        self.session = Some(session);
        self.screen = Screen::Session;
        self.connect_password.clear();
    }

    fn pump_events(&mut self, _ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                UiEvent::IncomingRequest(req) => {
                    self.incoming = Some(IncomingUi {
                        peer: req.peer,
                        addr: req.addr,
                        decide: req.decide,
                        since: Instant::now(),
                    });
                }
                UiEvent::HostSession(handle) => {
                    let peer = handle.peer.clone();
                    let is_busy = self.session.is_some();
                    if let Some(old) = self.session.take() {
                        old.handle.stop.store(true, Ordering::Relaxed);
                        let _ = old.handle.cmd_tx.send(SessionCmd::Stop);
                    }
                    self.incoming = None;
                    let mut session = SessionUi::new(handle, peer.clone(), Role::Host);
                    session.clipboard_auto = self.settings.clipboard_sync;
                    session.chat_enabled = self.settings.chat_enabled;
                    session.files_enabled = self.settings.file_manager_enabled;
                    session.recording_enabled = self.settings.screen_recording_enabled;
                    self.session = Some(session);
                    self.screen = Screen::Session;
                    if is_busy {
                        self.toast("Uma nova conexão assumiu a janela.", ToastKind::Info);
                    } else {
                        self.toast(format!("{peer} está conectado a este computador."), ToastKind::Info);
                    }
                }
                UiEvent::Connected { peer, width, height } => {
                    if let Some(s) = &mut self.session {
                        s.peer = peer;
                        s.width = width;
                        s.height = height;
                    }
                }
                UiEvent::Screen { width, height } => {
                    if let Some(s) = &mut self.session {
                        s.width = width;
                        s.height = height;
                    }
                }
                UiEvent::Clipboard { text } => {
                    if let Some(s) = &mut self.session {
                        s.clipboard_text = text.clone();
                        if s.clipboard_auto {
                            clipboard_set(&text);
                            s.last_clipboard = text;
                        }
                    }
                }
                UiEvent::Chat { from, text } => {
                    if let Some(s) = &mut self.session {
                        s.chat.push(ChatLine { from, text, mine: false });
                    }
                }
                UiEvent::FileProgress { name, done, total } => {
                    if let Some(s) = &mut self.session {
                        s.progress = Some((name.clone(), done, total));
                        if let Some(t) = s.transfers.iter_mut().find(|t| t.name == name) {
                            t.done = done;
                            t.total = total;
                        }
                    }
                }
                UiEvent::FileReceived { name, path } => {
                    if let Some(s) = &mut self.session {
                        s.progress = None;
                        s.transfers.push(Transfer {
                            name: name.clone(),
                            detail: path.clone(),
                            done: 1,
                            total: 1,
                        });
                    }
                    self.toast(format!("Arquivo recebido: {name}"), ToastKind::Ok);
                }
                UiEvent::Error { text } => {
                    self.session = None;
                    self.screen = Screen::Home;
                    self.toast(text, ToastKind::Error);
                }
                UiEvent::Disconnected { reason } => {
                    // Only one toast per session: after an Error the session is
                    // already gone and this event would just repeat it.
                    if self.session.is_some() {
                        self.session = None;
                        self.screen = Screen::Home;
                        self.toast(reason, ToastKind::Info);
                    }
                    // ad.session.keep_accept_after_close=0: do not leave a
                    // stale accept window behind.
                    if !crate::mechanics::KEEP_ACCEPT_AFTER_CLOSE {
                        self.incoming = None;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- chrome

    fn header(&mut self, root: &mut Ui, title: Option<&str>) {
        egui::Panel::top("top")
            .exact_size(64.0)
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(22, 10)))
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    logo(ui, 30.0);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(title.unwrap_or("Desk Livre"))
                            .size(19.0)
                            .strong()
                            .color(TEXT),
                    );
                    if title.is_none() {
                        pill(ui, "GRÁTIS • ILIMITADO", ACCENT, ACCENT.gamma_multiply(0.16));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if title.is_some() {
                            if ui.add(Button::new("Voltar").fill(CARD2)).clicked() {
                                self.screen = Screen::Home;
                            }
                        } else if ui.add(Button::new("Ajustes").fill(CARD2)).clicked() {
                            self.screen = Screen::Settings;
                        }
                    });
                });
            });
    }

    fn footer(&mut self, root: &mut Ui) {
        egui::Panel::bottom("bottom")
            .exact_size(38.0)
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(22, 8)))
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Sem limite de tempo  •  Sem assinatura  •  Conexões ilimitadas")
                            .small()
                            .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("Desk Livre 0.1  •  ID {}", self.desk_id))
                                .small()
                                .color(MUTED),
                        );
                    });
                });
            });
    }

    // --------------------------------------------------------------- home

    fn home(&mut self, root: &mut Ui) {
        self.header(root, None);
        self.footer(root);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(root, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    centered(ui, 1000.0, |ui| {
                        ui.add_space(24.0);
                        ui.label(
                            RichText::new("Conecte-se ou seja conectado")
                                .size(27.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                "Acesso remoto livre: sem cronômetro, sem assinatura e sem limite de sessões.",
                            )
                            .color(MUTED),
                        );
                        ui.add_space(18.0);
                        ui.columns(2, |cols| {
                            self.this_desk_card(&mut cols[0]);
                            self.connect_card(&mut cols[1]);
                        });
                        ui.add_space(16.0);
                        self.nearby_section(ui);
                        ui.add_space(28.0);
                    });
                });
            });
    }

    fn this_desk_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.set_min_height(310.0);
            field_label(ui, "ESTE COMPUTADOR");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let color = if self.settings.allow_connections { GREEN } else { MUTED };
                dot(ui, color);
                ui.label(
                    RichText::new(if self.settings.allow_connections {
                        "Pronto para conexões"
                    } else {
                        "Conexões pausadas"
                    })
                    .color(TEXT),
                );
            });
            ui.add_space(12.0);
            let address = config::this_address(self.settings.port);
            ui.label(
                RichText::new(&address)
                    .font(FontId::monospace(25.0))
                    .strong()
                    .color(TEXT),
            );
            ui.label(RichText::new(format!("ID {}", self.desk_id)).small().color(MUTED));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new("Copiar endereço").fill(CARD2)).clicked() {
                    ui.ctx().copy_text(address.clone());
                }
                if ui
                    .add(Button::new("Copiar ID").fill(CARD2))
                    .on_hover_text("Copia o ID deste computador")
                    .clicked()
                {
                    ui.ctx().copy_text(self.desk_id.clone());
                }
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            field_label(ui, "SENHA DE ACESSO NÃO ASSISTIDO");
            ui.horizontal(|ui| {
                let pass = ui.add(
                    TextEdit::singleline(&mut self.settings.password)
                        .password(!self.show_password)
                        .hint_text("Opcional")
                        .desired_width((ui.available_width() - 78.0).max(80.0)),
                );
                if pass.lost_focus() {
                    self.settings.save();
                }
                if ui
                    .add(Button::new(if self.show_password { "Ocultar" } else { "Mostrar" }).fill(CARD2))
                    .clicked()
                {
                    self.show_password = !self.show_password;
                }
            });
            ui.add_space(6.0);
            if ui.checkbox(&mut self.settings.allow_connections, "Aceitar conexões").changed() {
                self.settings.save();
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Sem cronômetro: a sessão dura o quanto você quiser.")
                    .small()
                    .color(MUTED),
            );
            if !self.settings.password.is_empty() {
                ui.label(
                    RichText::new("Com senha, o outro computador entra direto, sem pedir permissão.")
                        .small()
                        .color(MUTED),
                );
            }
        });
    }

    fn connect_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.set_min_height(310.0);
            field_label(ui, "CONECTAR A OUTRO COMPUTADOR");
            ui.add_space(8.0);
            let addr = ui.add(
                TextEdit::singleline(&mut self.connect_addr)
                    .hint_text(format!(
                        "Endereço, ex.: 192.168.0.10:{}",
                        crate::mechanics::DEFAULT_PORT
                    ))
                    .desired_width(f32::INFINITY),
            );
            if addr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.start_connect();
            }
            ui.add_space(6.0);
            ui.add(
                TextEdit::singleline(&mut self.connect_password)
                    .password(true)
                    .hint_text("Senha, se o outro computador pedir")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(10.0);
            if ui
                .add_sized(
                    Vec2::new(ui.available_width(), 40.0),
                    Button::new(RichText::new("Conectar").strong().size(15.0))
                        .fill(ACCENT)
                        .corner_radius(9),
                )
                .clicked()
            {
                self.start_connect();
            }
            ui.add_space(14.0);
            if !self.settings.recent.is_empty() {
                field_label(ui, "RECENTES");
                let recent = self.settings.recent.clone();
                let total = recent.len();
                let limit = if self.show_all_recent {
                    total
                } else {
                    crate::mechanics::BOOK_ITEMS_PER_PAGE
                };
                for entry in recent.into_iter().take(limit) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&entry.address).color(TEXT).monospace());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Conectar").clicked() {
                                self.connect_addr = entry.address.clone();
                                self.start_connect();
                            }
                            let fav = self.settings.is_favorite(&entry.address);
                            if ui.small_button(if fav { "Desfavoritar" } else { "Favoritar" }).clicked() {
                                self.settings.toggle_favorite(&entry.name, &entry.address);
                                self.settings.save();
                            }
                        });
                    });
                }
                if total > crate::mechanics::BOOK_ITEMS_PER_PAGE
                    && ui
                        .small_button(if self.show_all_recent { "Ver menos" } else { "Ver mais" })
                        .clicked()
                {
                    self.show_all_recent = !self.show_all_recent;
                }
                ui.add_space(6.0);
            }
            if !self.settings.favorites.is_empty() {
                field_label(ui, "FAVORITOS");
                let favorites = self.settings.favorites.clone();
                let total = favorites.len();
                let limit = if self.show_all_favorites {
                    total
                } else {
                    crate::mechanics::BOOK_ITEMS_PER_PAGE
                };
                for entry in favorites.into_iter().take(limit) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&entry.address).color(TEXT).monospace());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Conectar").clicked() {
                                self.connect_addr = entry.address.clone();
                                self.start_connect();
                            }
                            if ui.small_button("Remover").clicked() {
                                self.settings.toggle_favorite(&entry.name, &entry.address);
                                self.settings.save();
                            }
                        });
                    });
                }
                if total > crate::mechanics::BOOK_ITEMS_PER_PAGE
                    && ui
                        .small_button(if self.show_all_favorites { "Ver menos" } else { "Ver mais" })
                        .clicked()
                {
                    self.show_all_favorites = !self.show_all_favorites;
                }
            }
        });
    }

    fn nearby_section(&mut self, ui: &mut Ui) {
        let peers: Vec<Nearby> = self
            .discovery
            .as_ref()
            .and_then(|d| d.peers.lock().ok().map(|p| p.clone()))
            .unwrap_or_default();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                field_label(ui, "COMPUTADORES NA REDE");
                pill(ui, "descoberta local", BLUE, BLUE.gamma_multiply(0.14));
            });
            ui.add_space(6.0);
            if peers.is_empty() {
                ui.label(
                    RichText::new(
                        "Nenhum computador encontrado ainda. Abra o Desk Livre no outro computador, na mesma rede.",
                    )
                    .color(MUTED),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    for peer in &peers {
                        Frame::NONE
                            .fill(CARD2)
                            .corner_radius(10)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    dot(ui, GREEN);
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(&peer.name).strong().color(TEXT));
                                        ui.label(RichText::new(format!("{}  •  ID {}", peer.addr, peer.desk_id)).small().color(MUTED));
                                    });
                                    if ui.small_button("Conectar").clicked() {
                                        self.connect_addr = peer.addr.clone();
                                        self.start_connect();
                                    }
                                });
                            });
                    }
                });
            }
        });
    }

    // ----------------------------------------------------------- settings

    fn settings_screen(&mut self, root: &mut Ui) {
        self.header(root, Some("Ajustes"));
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(root, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    centered(ui, 820.0, |ui| {
                        ui.add_space(22.0);
                        card(ui, |ui| {
                            field_label(ui, "GERAL");
                            ui.add_space(8.0);
                            setting_row(ui, "Nome deste computador", "Como ele aparece na rede", |ui| {
                                ui.add(
                                    TextEdit::singleline(&mut self.settings.display_name)
                                        .desired_width(260.0),
                                );
                            });
                            let port_hint =
                                format!("Padrão: {}", crate::mechanics::DEFAULT_PORT);
                            setting_row(ui, "Porta de conexão", &port_hint, |ui| {
                                ui.add(
                                    egui::DragValue::new(&mut self.settings.port)
                                        .range(1024..=65535)
                                        .speed(1.0),
                                );
                            });
                            setting_row(ui, "Aceitar conexões", "Outros computadores podem pedir acesso", |ui| {
                                ui.checkbox(&mut self.settings.allow_connections, "");
                            });
                        });
                        ui.add_space(14.0);
                        card(ui, |ui| {
                            field_label(ui, "SEGURANÇA");
                            ui.add_space(8.0);
                            setting_row(
                                ui,
                                "Senha de acesso não assistido",
                                "Vazia = cada conexão pede permissão",
                                |ui| {
                                    ui.add(
                                        TextEdit::singleline(&mut self.settings.password)
                                            .password(true)
                                            .desired_width(260.0),
                                    );
                                },
                            );
                            ui.label(
                                RichText::new(
                                    "A senha nunca é enviada: os dois lados calculam um resumo dela com um desafio aleatório.",
                                )
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.add_space(14.0);
                        card(ui, |ui| {
                            field_label(ui, "EXIBIÇÃO E ARQUIVOS");
                            ui.add_space(8.0);
                            setting_row(ui, "Qualidade da imagem", "Mais qualidade usa mais rede", |ui| {
                                egui::ComboBox::from_id_salt("quality")
                                    .selected_text(match self.settings.quality {
                                        0 => "Baixa",
                                        1 => "Média",
                                        _ => "Alta",
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.settings.quality, 0, "Baixa");
                                        ui.selectable_value(&mut self.settings.quality, 1, "Média");
                                        ui.selectable_value(&mut self.settings.quality, 2, "Alta");
                                    });
                            });
                            setting_row(
                                ui,
                                "Ajustar a qualidade à conexão",
                                "O original só ajusta quando as opções de imagem e de sessão estão ligadas",
                                |ui| {
                                    ui.checkbox(&mut self.settings.quality_adaptive, "");
                                },
                            );
                            setting_row(
                                ui,
                                "Subamostragem de cor",
                                "Cor mais leve para economizar rede na qualidade baixa",
                                |ui| {
                                    ui.label(
                                        RichText::new(crate::mechanics::quality_subsampling(
                                            self.settings.quality,
                                        ))
                                        .color(TEXT),
                                    );
                                },
                            );
                            let monitors = crate::capture::monitors();
                            let selected = monitors
                                .get(self.settings.monitor)
                                .map(|(name, w, h)| format!("{name} ({w}×{h})"))
                                .unwrap_or_else(|| "Tela principal".into());
                            setting_row(ui, "Tela compartilhada", "Qual monitor este computador mostra", |ui| {
                                egui::ComboBox::from_id_salt("monitor")
                                    .selected_text(selected.clone())
                                    .show_ui(ui, |ui| {
                                        if monitors.is_empty() {
                                            ui.label("Nenhum monitor detectado");
                                        }
                                        for (index, (name, w, h)) in monitors.iter().enumerate() {
                                            ui.selectable_value(
                                                &mut self.settings.monitor,
                                                index,
                                                format!("{name} ({w}×{h})"),
                                            );
                                        }
                                    });
                            });
                            setting_row(ui, "Sincronizar área de transferência", "Copiar e colar entre os computadores", |ui| {
                                ui.checkbox(&mut self.settings.clipboard_sync, "");
                            });
                            setting_row(ui, "Conversa na sessão", "Aba de chat durante a conexão", |ui| {
                                ui.checkbox(&mut self.settings.chat_enabled, "");
                            });
                            setting_row(ui, "Transferência de arquivos", "Aba de arquivos durante a conexão", |ui| {
                                ui.checkbox(&mut self.settings.file_manager_enabled, "");
                            });
                            setting_row(ui, "Gravação da sessão", "Botão de gravar os quadros recebidos", |ui| {
                                ui.checkbox(&mut self.settings.screen_recording_enabled, "");
                            });
                            setting_row(ui, "Pasta de arquivos recebidos", "", |ui| {
                                if ui.add(Button::new("Escolher...").fill(CARD2)).clicked() {
                                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                        self.settings.download_dir = dir.display().to_string();
                                    }
                                }
                            });
                            ui.label(
                                RichText::new(if self.settings.download_dir.is_empty() {
                                    "(pasta padrão do sistema)"
                                } else {
                                    &self.settings.download_dir
                                })
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.add_space(14.0);
                        card(ui, |ui| {
                            field_label(ui, "SOBRE");
                            ui.add_space(8.0);
                            ui.label(RichText::new("Desk Livre 0.1").strong().color(TEXT));
                            ui.label(
                                RichText::new(
                                    "Acesso remoto gratuito e sem limite de tempo. Conexão direta entre computadores, com tela, teclado, mouse, arquivos, área de transferência e conversa.",
                                )
                                .color(MUTED),
                            );
                        });
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_sized(
                                    Vec2::new(160.0, 40.0),
                                    Button::new(RichText::new("Salvar").strong()).fill(ACCENT),
                                )
                                .clicked()
                            {
                                self.apply_settings();
                            }
                            if ui.add_sized(Vec2::new(120.0, 40.0), Button::new("Voltar").fill(CARD2)).clicked() {
                                self.screen = Screen::Home;
                            }
                        });
                        ui.add_space(28.0);
                    });
                });
            });
    }

    // ------------------------------------------------------------ session

    fn session_screen(&mut self, root: &mut Ui) {
        let Some(mut sess) = self.session.take() else {
            self.screen = Screen::Home;
            return;
        };

        if let Ok(mut slot) = sess.handle.frames.lock() {
            if let Some(frame) = slot.take() {
                if frame.seq != sess.last_seq {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [frame.width as usize, frame.height as usize],
                        &frame.rgba,
                    );
                    match &mut sess.texture {
                        Some(texture) => texture.set(image, TextureOptions::LINEAR),
                        None => sess.texture = Some(root.ctx().load_texture("remote", image, TextureOptions::LINEAR)),
                    }
                    if let Some(rec) = &mut sess.recording {
                        if !frame.jpeg.is_empty() {
                            let path = rec.dir.join(format!("quadro_{:06}.jpg", rec.frames + 1));
                            if std::fs::write(&path, &frame.jpeg).is_ok() {
                                rec.frames += 1;
                            }
                        }
                    }
                    sess.last_seq = frame.seq;
                }
            }
        }

        egui::Panel::top("session_top")
            .exact_size(56.0)
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(16, 9)))
            .show(root, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui
                        .add(Button::new(RichText::new("Encerrar").strong()).fill(DANGER.gamma_multiply(0.9)))
                        .clicked()
                    {
                        sess.end_requested = true;
                    }
                    ui.add_space(8.0);
                    let title = if sess.role == Role::Host {
                        format!("Sessão de {}", sess.peer)
                    } else {
                        format!("Conectado a {}", sess.peer)
                    };
                    ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
                    pill(ui, "SEM LIMITE", ACCENT, ACCENT.gamma_multiply(0.16));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new("Tela cheia").fill(CARD2)).clicked() {
                            let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                        }
                        let allowed = sess.handle.input_allowed.load(Ordering::Relaxed);
                        if ui
                            .add(
                                Button::new(if allowed { "Controle ativo" } else { "Só visualizando" })
                                    .fill(if allowed { ACCENT.gamma_multiply(0.25) } else { WARN.gamma_multiply(0.25) }),
                            )
                            .on_hover_text("Liga ou desliga o mouse e o teclado remotos")
                            .clicked()
                        {
                            sess.handle.input_allowed.store(!allowed, Ordering::Relaxed);
                        }
                        if sess.role == Role::Client && sess.recording_enabled {
                            let recording = sess.recording.is_some();
                            if ui
                                .add(
                                    Button::new(if recording { "Parar gravação" } else { "Gravar" })
                                        .fill(if recording { DANGER.gamma_multiply(0.8) } else { CARD2 }),
                                )
                                .on_hover_text("Salva os quadros recebidos como imagens em uma pasta")
                                .clicked()
                            {
                                if recording {
                                    sess.recording = None;
                                } else {
                                    let _ = start_recording(&mut sess);
                                }
                            }
                            if recording {
                                pill(ui, "REC", DANGER, DANGER.gamma_multiply(0.16));
                            }
                        }
                        if sess.role == Role::Client
                            && ui
                                .add(Button::new(if sess.keyboard { "Teclado ativo" } else { "Teclado liberado" }).fill(if sess.keyboard { ACCENT.gamma_multiply(0.25) } else { CARD2 }))
                                .clicked()
                        {
                            sess.keyboard = !sess.keyboard;
                        }
                        if ui
                            .add(Button::new(if sess.panel { "Ocultar painel" } else { "Mostrar painel" }).fill(CARD2))
                            .clicked()
                        {
                            sess.panel = !sess.panel;
                        }
                    });
                });
            });

        if sess.panel {
            egui::Panel::right("session_side")
                .exact_size(330.0)
                .frame(Frame::NONE.fill(CARD).inner_margin(Margin::same(14)))
                .show(root, |ui| session_panel(ui, &mut sess));
        }

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::from_rgb(5, 7, 11)))
            .show(root, |ui| {
                if sess.role == Role::Host {
                    host_view(ui, &mut sess);
                } else {
                    remote_view(ui, &mut sess);
                }
            });

        // optional clipboard mirroring
        if sess.clipboard_auto && sess.last_poll.elapsed() > Duration::from_millis(800) {
            sess.last_poll = Instant::now();
            if let Some(text) = clipboard_get() {
                if !text.is_empty() && text != sess.last_clipboard {
                    let _ = sess.handle.cmd_tx.send(SessionCmd::Clipboard(text.clone()));
                    sess.last_clipboard = text;
                }
            }
        }

        if sess.end_requested {
            sess.handle.stop.store(true, Ordering::Relaxed);
            let _ = sess.handle.cmd_tx.send(SessionCmd::Stop);
            self.screen = Screen::Home;
            self.toast("Sessão encerrada.", ToastKind::Info);
        } else {
            self.session = Some(sess);
        }
    }

    // -------------------------------------------------------------- misc

    fn incoming_modal(&mut self, ctx: &egui::Context) {
        // The host side gives up after the accept timeout; close the window too.
        let expired = self
            .incoming
            .as_ref()
            .map(|r| {
                r.since.elapsed()
                    >= Duration::from_secs(crate::mechanics::INCOMING_ACCEPT_TIMEOUT_SECS)
            })
            .unwrap_or(false);
        if expired {
            self.incoming = None;
            return;
        }
        let Some(req) = &self.incoming else { return };
        let mut answer = None;
        egui::Window::new("Pedido de conexão")
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("{} quer se conectar", req.peer))
                        .size(17.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(RichText::new(format!("Computador: {}", req.addr)).color(MUTED));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Aceitar").fill(ACCENT)).clicked() {
                        answer = Some(true);
                    }
                    if ui.add(Button::new("Recusar").fill(CARD2)).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(accept) = answer {
            let _ = req.decide.send(accept);
            self.incoming = None;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.until > Instant::now());
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
            .interactable(false)
            .show(ctx, |ui| {
                for toast in self.toasts.iter().rev().take(4) {
                    Frame::NONE
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, toast.kind.color()))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&toast.text).color(TEXT));
                        });
                    ui.add_space(6.0);
                }
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump_events(&ctx);
        self.sync_live_settings();
        match self.screen {
            Screen::Home => self.home(ui),
            Screen::Settings => self.settings_screen(ui),
            Screen::Session => self.session_screen(ui),
        }
        self.incoming_modal(&ctx);
        self.toasts_ui(&ctx);
        if self.session.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if let Some(shot) = &mut self.shot {
            shot.tick(&ctx);
        }
    }
}

// -------------------------------------------------------------- session UI

fn remote_view(ui: &mut Ui, sess: &mut SessionUi) {
    let area = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(area, Sense::click_and_drag());
    let control = sess.handle.input_allowed.load(Ordering::Relaxed);

    let tex_size = Vec2::new(sess.width.max(1) as f32, sess.height.max(1) as f32);
    let scale = (area.width() / tex_size.x).min(area.height() / tex_size.y).max(0.01);
    let size = tex_size * scale;
    let image_rect = Rect::from_center_size(area.center(), size);

    if let Some(texture) = &sess.texture {
        ui.painter().image(
            texture.id(),
            image_rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let text = if sess.handle.connected.load(Ordering::Relaxed) {
            "Aguardando a imagem do outro computador…"
        } else {
            "Conectando…"
        };
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(18.0),
            MUTED,
        );
        ui.painter().circle_stroke(
            area.center() + Vec2::new(0.0, -40.0),
            14.0,
            Stroke::new(2.0, ACCENT),
        );
    }

    if response.clicked() {
        sess.keyboard = true;
    }

    // mouse position and buttons
    if control && response.hovered() {
        if let Some(pos) = ui.ctx().pointer_latest_pos() {
            if image_rect.contains(pos) {
                let x = ((pos.x - image_rect.min.x) / image_rect.width() * sess.width as f32) as i32;
                let y = ((pos.y - image_rect.min.y) / image_rect.height() * sess.height as f32) as i32;
                if sess.last_mouse != Some((x, y)) {
                    sess.send(InputEvent::MouseMove { x, y });
                    sess.last_mouse = Some((x, y));
                }
            }
        }
        let scroll = ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 1.0 {
            sess.send(InputEvent::Wheel { dy: (scroll / 60.0).round() as i32 });
        }
    }

    for (button, index) in [
        (PointerButton::Primary, 0usize),
        (PointerButton::Secondary, 1),
        (PointerButton::Middle, 2),
    ] {
        if !control {
            sess.mouse_down[index] = false;
            continue;
        }
        if response.drag_started_by(button) {
            sess.mouse_down[index] = true;
            sess.send(InputEvent::MouseButton { button: index as u8, down: true });
        }
        if response.drag_stopped_by(button) {
            sess.mouse_down[index] = false;
            sess.send(InputEvent::MouseButton { button: index as u8, down: false });
        }
        if response.clicked_by(button) {
            sess.send(InputEvent::MouseButton { button: index as u8, down: true });
            sess.send(InputEvent::MouseButton { button: index as u8, down: false });
        }
    }
    if !response.hovered() {
        let mut released = [false; 3];
        for (index, down) in sess.mouse_down.iter_mut().enumerate() {
            if *down {
                *down = false;
                released[index] = true;
            }
        }
        for (index, was_down) in released.into_iter().enumerate() {
            if was_down {
                sess.send(InputEvent::MouseButton { button: index as u8, down: false });
            }
        }
    }

    // keyboard
    if control && sess.keyboard && !sess.chat_focused {
        let events = ui.ctx().input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Key { key, pressed, repeat, modifiers, .. } => {
                    if repeat {
                        continue;
                    }
                    sync_modifiers(sess, modifiers);
                    if let Some(remote) = map_key(key) {
                        let printable = matches!(remote, RemoteKey::Char(_) | RemoteKey::Space);
                        if !printable || modifiers.ctrl || modifiers.alt || modifiers.command {
                            sess.send(InputEvent::Key { key: remote, down: pressed });
                        }
                    }
                }
                egui::Event::Text(text) if !text.is_empty() => {
                    sess.send(InputEvent::Text { text });
                }
                _ => {}
            }
        }
    }

    // hint bar
    let hint = if !control {
        "Só visualizando  •  o mouse e o teclado remotos estão pausados"
    } else if sess.keyboard {
        "Teclado ativo  •  clique em \"Teclado ativo\" para liberar"
    } else {
        "Clique na imagem para controlar o teclado e o mouse"
    };
    let bar = Rect::from_min_max(
        egui::pos2(area.min.x, area.max.y - 30.0),
        egui::pos2(area.max.x, area.max.y),
    );
    ui.painter().rect_filled(bar, CornerRadius::ZERO, Color32::from_black_alpha(140));
    ui.painter().text(
        bar.center(),
        Align2::CENTER_CENTER,
        hint,
        FontId::proportional(13.0),
        MUTED,
    );
}

fn host_view(ui: &mut Ui, sess: &mut SessionUi) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let center = area.center();
    let card = Rect::from_center_size(center, Vec2::new(520.0, 300.0));
    ui.painter().rect_filled(card, CornerRadius::same(18), CARD);
    ui.painter().rect_stroke(
        card,
        CornerRadius::same(18),
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let icon = Rect::from_center_size(center + Vec2::new(0.0, -80.0), Vec2::splat(54.0));
    ui.painter().rect_filled(icon, CornerRadius::same(14), ACCENT.gamma_multiply(0.18));
    ui.painter().circle_filled(icon.center(), 10.0, ACCENT);

    ui.painter().text(
        center + Vec2::new(0.0, -18.0),
        Align2::CENTER_CENTER,
        "Você está sendo controlado",
        FontId::proportional(22.0),
        TEXT,
    );
    ui.painter().text(
        center + Vec2::new(0.0, 14.0),
        Align2::CENTER_CENTER,
        &sess.peer,
        FontId::proportional(17.0),
        ACCENT,
    );
    ui.painter().text(
        center + Vec2::new(0.0, 44.0),
        Align2::CENTER_CENTER,
        "Sem limite de tempo. Encerre quando quiser.",
        FontId::proportional(13.0),
        MUTED,
    );
    let minutes = sess.started.elapsed().as_secs() / 60;
    let seconds = sess.started.elapsed().as_secs() % 60;
    ui.painter().text(
        center + Vec2::new(0.0, 78.0),
        Align2::CENTER_CENTER,
        format!("Sessão ativa há {minutes:02}:{seconds:02}"),
        FontId::proportional(14.0),
        MUTED,
    );
}

fn session_panel(ui: &mut Ui, sess: &mut SessionUi) {
    let mut tabs = vec![(SessionTab::Clipboard, "Transferência")];
    if sess.files_enabled {
        tabs.insert(0, (SessionTab::Files, "Arquivos"));
    }
    if sess.chat_enabled {
        tabs.push((SessionTab::Chat, "Conversa"));
    }
    tabs.push((SessionTab::Info, "Info"));
    ui.horizontal_wrapped(|ui| {
        for (tab, label) in tabs {
            if ui.selectable_label(sess.tab == tab, label).clicked() {
                sess.tab = tab;
            }
        }
    });
    if (sess.tab == SessionTab::Files && !sess.files_enabled)
        || (sess.tab == SessionTab::Chat && !sess.chat_enabled)
    {
        sess.tab = SessionTab::Info;
    }
    // Re-set by the chat tab below: leaving the tab must not keep the remote
    // keyboard blocked because the text field had focus.
    sess.chat_focused = false;
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);

    match sess.tab {
        SessionTab::Files => {
            if ui.add(Button::new("Enviar arquivo...").fill(ACCENT)).clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "arquivo".into());
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    sess.transfers.push(Transfer {
                        name,
                        detail: path.display().to_string(),
                        done: 0,
                        total: size,
                    });
                    let _ = sess.handle.cmd_tx.send(SessionCmd::SendFile(path));
                }
            }
            ui.add_space(8.0);
            if let Some((name, done, total)) = &sess.progress {
                ui.label(RichText::new(format!("Transferindo {name}")).color(TEXT));
                let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).show_percentage());
            }
            ui.add_space(6.0);
            if sess.transfers.is_empty() {
                ui.label(RichText::new("Nenhuma transferência ainda.").color(MUTED));
                ui.label(
                    RichText::new("Os arquivos recebidos vão para a pasta escolhida nos ajustes.")
                        .small()
                        .color(MUTED),
                );
            } else {
                for transfer in &sess.transfers {
                    Frame::NONE
                        .fill(CARD2)
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&transfer.name).strong().color(TEXT));
                            ui.label(RichText::new(&transfer.detail).small().color(MUTED));
                            if transfer.total > 1 {
                                let frac = transfer.done as f32 / transfer.total as f32;
                                ui.add(egui::ProgressBar::new(frac).show_percentage());
                            }
                        });
                    ui.add_space(4.0);
                }
            }
        }
        SessionTab::Clipboard => {
            ui.label(RichText::new("Área de transferência compartilhada").strong().color(TEXT));
            ui.add_space(4.0);
            let mut text = sess.clipboard_text.clone();
            ui.add(
                TextEdit::multiline(&mut text)
                    .desired_rows(6)
                    .interactive(false)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            if ui.add(Button::new("Enviar o que está copiado").fill(ACCENT)).clicked() {
                if let Some(text) = clipboard_get() {
                    let _ = sess.handle.cmd_tx.send(SessionCmd::Clipboard(text));
                }
            }
            if ui.add(Button::new("Copiar para este computador").fill(CARD2)).clicked()
                && !sess.clipboard_text.is_empty()
            {
                clipboard_set(&sess.clipboard_text);
            }
            ui.add_space(8.0);
            ui.checkbox(&mut sess.clipboard_auto, "Sincronizar automaticamente");
            ui.label(
                RichText::new("Com a sincronização ligada, o que você copiar aqui vai para o outro computador (e o contrário).")
                    .small()
                    .color(MUTED),
            );
        }
        SessionTab::Chat => {
            egui::ScrollArea::vertical()
                .max_height(330.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if sess.chat.is_empty() {
                        ui.label(RichText::new("Nenhuma mensagem ainda.").color(MUTED));
                    }
                    for line in &sess.chat {
                        let who = if line.mine { "Você".to_string() } else { line.from.clone() };
                        Frame::NONE
                            .fill(if line.mine { ACCENT.gamma_multiply(0.12) } else { CARD2 })
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.label(RichText::new(who).small().strong().color(if line.mine { ACCENT } else { BLUE }));
                                ui.label(RichText::new(&line.text).color(TEXT));
                            });
                        ui.add_space(4.0);
                    }
                });
            ui.add_space(6.0);
            let input = ui.add(
                TextEdit::singleline(&mut sess.chat_input)
                    .hint_text("Escreva uma mensagem")
                    .desired_width(f32::INFINITY),
            );
            sess.chat_focused = input.has_focus();
            let send = ui.add(Button::new("Enviar").fill(ACCENT)).clicked()
                || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if send && !sess.chat_input.trim().is_empty() {
                let text = sess.chat_input.trim().to_string();
                sess.chat.push(ChatLine { from: "Você".into(), text: text.clone(), mine: true });
                let _ = sess.handle.cmd_tx.send(SessionCmd::Chat(text));
                sess.chat_input.clear();
            }
        }
        SessionTab::Info => {
            info_row(ui, "Outro computador", &sess.peer);
            info_row(ui, "Seu papel", sess.role.label());
            info_row(
                ui,
                "Resolução remota",
                &format!("{} × {}", sess.width, sess.height),
            );
            info_row(ui, "Tipo de conexão", "Direta, pela rede");
            info_row(ui, "Limite de tempo", "Nenhum");
            let seconds = sess.started.elapsed().as_secs();
            info_row(ui, "Tempo conectado", &format!("{:02}:{:02}", seconds / 60, seconds % 60));
            ui.add_space(10.0);
            if ui.add(Button::new("Encerrar sessão").fill(DANGER.gamma_multiply(0.8))).clicked() {
                sess.end_requested = true;
            }
        }
    }
}

/// Starts saving the viewer's incoming frames as a numbered JPEG sequence.
fn start_recording(sess: &mut SessionUi) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("DeskLivre")
        .join(crate::mechanics::RECORDING_DIR)
        .join(stamp.to_string());
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let info = format!(
        "Desk Livre - gravação de sessão\nOutro computador: {}\nPapel: {}\nResolução: {} x {}\nFormato: {}\nInício (epoch): {}\n",
        sess.peer,
        sess.role.label(),
        sess.width,
        sess.height,
        crate::mechanics::RECORDING_FORMAT,
        stamp
    );
    let _ = std::fs::write(base.join("sessao.txt"), info);
    sess.recording = Some(Recording { dir: base.clone(), frames: 0, started: Instant::now() });
    Ok(base)
}

fn info_row(ui: &mut Ui, label: &str, value: &str) {    ui.horizontal(|ui| {
        ui.label(RichText::new(label).small().color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).color(TEXT));
        });
    });
    ui.add_space(2.0);
}

fn sync_modifiers(sess: &mut SessionUi, modifiers: egui::Modifiers) {
    let wanted = [
        (RemoteKey::Shift, modifiers.shift),
        (RemoteKey::Control, modifiers.ctrl),
        (RemoteKey::Alt, modifiers.alt),
        (RemoteKey::Meta, modifiers.command),
    ];
    let current = [
        sess.mods.shift,
        sess.mods.control,
        sess.mods.alt,
        sess.mods.meta,
    ];
    for (i, (key, down)) in wanted.into_iter().enumerate() {
        if current[i] != down {
            sess.send(InputEvent::Key { key, down });
        }
    }
    sess.mods.shift = modifiers.shift;
    sess.mods.control = modifiers.ctrl;
    sess.mods.alt = modifiers.alt;
    sess.mods.meta = modifiers.command;
}

fn map_key(key: egui::Key) -> Option<RemoteKey> {
    use egui::Key as K;
    Some(match key {
        K::ArrowDown => RemoteKey::Down,
        K::ArrowLeft => RemoteKey::Left,
        K::ArrowRight => RemoteKey::Right,
        K::ArrowUp => RemoteKey::Up,
        K::Escape => RemoteKey::Escape,
        K::Tab => RemoteKey::Tab,
        K::Backspace => RemoteKey::Backspace,
        K::Enter => RemoteKey::Enter,
        K::Space => RemoteKey::Space,
        K::Insert => RemoteKey::Insert,
        K::Delete => RemoteKey::Delete,
        K::Home => RemoteKey::Home,
        K::End => RemoteKey::End,
        K::PageUp => RemoteKey::PageUp,
        K::PageDown => RemoteKey::PageDown,
        K::CapsLock => RemoteKey::CapsLock,
        K::NumLock => RemoteKey::NumLock,
        K::A => RemoteKey::Char('a'),
        K::B => RemoteKey::Char('b'),
        K::C => RemoteKey::Char('c'),
        K::D => RemoteKey::Char('d'),
        K::E => RemoteKey::Char('e'),
        K::F => RemoteKey::Char('f'),
        K::G => RemoteKey::Char('g'),
        K::H => RemoteKey::Char('h'),
        K::I => RemoteKey::Char('i'),
        K::J => RemoteKey::Char('j'),
        K::K => RemoteKey::Char('k'),
        K::L => RemoteKey::Char('l'),
        K::M => RemoteKey::Char('m'),
        K::N => RemoteKey::Char('n'),
        K::O => RemoteKey::Char('o'),
        K::P => RemoteKey::Char('p'),
        K::Q => RemoteKey::Char('q'),
        K::R => RemoteKey::Char('r'),
        K::S => RemoteKey::Char('s'),
        K::T => RemoteKey::Char('t'),
        K::U => RemoteKey::Char('u'),
        K::V => RemoteKey::Char('v'),
        K::W => RemoteKey::Char('w'),
        K::X => RemoteKey::Char('x'),
        K::Y => RemoteKey::Char('y'),
        K::Z => RemoteKey::Char('z'),
        K::Num0 => RemoteKey::Char('0'),
        K::Num1 => RemoteKey::Char('1'),
        K::Num2 => RemoteKey::Char('2'),
        K::Num3 => RemoteKey::Char('3'),
        K::Num4 => RemoteKey::Char('4'),
        K::Num5 => RemoteKey::Char('5'),
        K::Num6 => RemoteKey::Char('6'),
        K::Num7 => RemoteKey::Char('7'),
        K::Num8 => RemoteKey::Char('8'),
        K::Num9 => RemoteKey::Char('9'),
        K::Minus => RemoteKey::Char('-'),
        K::Equals => RemoteKey::Char('='),
        K::Comma => RemoteKey::Char(','),
        K::Period => RemoteKey::Char('.'),
        K::Slash => RemoteKey::Char('/'),
        K::Semicolon => RemoteKey::Char(';'),
        K::Quote => RemoteKey::Char('\''),
        K::OpenBracket => RemoteKey::Char('['),
        K::CloseBracket => RemoteKey::Char(']'),
        K::Backslash => RemoteKey::Char('\\'),
        K::Backtick => RemoteKey::Char('`'),
        K::F1 => RemoteKey::F(1),
        K::F2 => RemoteKey::F(2),
        K::F3 => RemoteKey::F(3),
        K::F4 => RemoteKey::F(4),
        K::F5 => RemoteKey::F(5),
        K::F6 => RemoteKey::F(6),
        K::F7 => RemoteKey::F(7),
        K::F8 => RemoteKey::F(8),
        K::F9 => RemoteKey::F(9),
        K::F10 => RemoteKey::F(10),
        K::F11 => RemoteKey::F(11),
        K::F12 => RemoteKey::F(12),
        _ => return None,
    })
}

// ---------------------------------------------------------------- helpers

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD;
    style.visuals.window_stroke = Stroke::new(1.0, BORDER);
    style.visuals.extreme_bg_color = INPUT;
    style.visuals.faint_bg_color = CARD2;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    style.visuals.widgets.noninteractive.bg_fill = CARD;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.inactive.bg_fill = CARD2;
    style.visuals.widgets.inactive.weak_bg_fill = CARD2;
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 54, 74);
    style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(42, 54, 74);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.active.bg_fill = ACCENT.gamma_multiply(0.3);
    style.visuals.widgets.active.weak_bg_fill = ACCENT.gamma_multiply(0.3);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    for w in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.noninteractive,
    ] {
        w.corner_radius = CornerRadius::same(8);
    }
    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::proportional(24.0),
    );
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(15.0));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(15.0));
    ctx.set_style_of(egui::Theme::Dark, style);
}

fn centered(ui: &mut Ui, max_width: f32, add: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    let padding = ((available - max_width) / 2.0).max(0.0);
    ui.horizontal(|ui| {
        ui.add_space(padding);
        ui.allocate_ui_with_layout(
            Vec2::new(max_width.min(available - padding), 0.0),
            Layout::top_down(Align::Min),
            add,
        );
    });
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(16)
        .inner_margin(Margin::same(20))
        .show(ui, add);
}

fn pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    Frame::NONE
        .fill(bg)
        .corner_radius(20)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).strong().color(fg));
        });
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).strong().color(MUTED));
}

fn setting_row(ui: &mut Ui, title: &str, hint: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).color(TEXT));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).small().color(MUTED));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
    ui.add_space(4.0);
}

fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same((size * 0.28) as u8), ACCENT);
    let inner = rect.shrink(size * 0.22);
    let monitor1 = Rect::from_min_size(
        inner.min,
        Vec2::new(inner.width() * 0.62, inner.height() * 0.5),
    );
    painter.rect_filled(monitor1, CornerRadius::same(3), ACCENT_DARK);
    let monitor2 = Rect::from_min_size(
        inner.min + Vec2::new(inner.width() * 0.3, inner.height() * 0.3),
        Vec2::new(inner.width() * 0.7, inner.height() * 0.55),
    );
    painter.rect_stroke(
        monitor2,
        CornerRadius::same(3),
        Stroke::new(2.0, ACCENT_DARK),
        StrokeKind::Inside,
    );
}

fn clipboard_get() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn clipboard_set(text: &str) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        let _ = clipboard.set_text(text.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_handle() -> SessionHandle {
        let (tx, _rx) = channel();
        SessionHandle {
            cmd_tx: tx,
            stop: Arc::new(AtomicBool::new(false)),
            input_allowed: Arc::new(AtomicBool::new(true)),
            peer: "Computador de teste".into(),
            frames: Arc::new(Mutex::new(None)),
            width: Arc::new(AtomicU32::new(1920)),
            height: Arc::new(AtomicU32::new(1080)),
            connected: Arc::new(AtomicBool::new(true)),
        }
    }

    fn run_frame(ui_fn: impl FnMut(&mut Ui)) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(1120.0, 760.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, ui_fn);
        assert!(!output.shapes.is_empty(), "a tela desenhou algo");
        output.textures_delta.clear();
    }

    #[test]
    fn viewer_session_screen_renders() {
        let mut sess = SessionUi::new(fake_handle(), "Computador de teste".into(), Role::Client);
        sess.clipboard_text = "texto".into();
        sess.chat.push(ChatLine { from: "Outro".into(), text: "Oi".into(), mine: false });
        run_frame(|ui| {
            session_panel(ui, &mut sess);
            remote_view(ui, &mut sess);
        });
    }

    #[test]
    fn host_session_screen_renders() {
        let mut sess = SessionUi::new(fake_handle(), "Computador de teste".into(), Role::Host);
        sess.tab = SessionTab::Chat;
        run_frame(|ui| {
            session_panel(ui, &mut sess);
            host_view(ui, &mut sess);
        });
    }

    #[test]
    fn keys_map_to_remote_keys() {
        assert_eq!(map_key(egui::Key::Enter), Some(RemoteKey::Enter));
        assert_eq!(map_key(egui::Key::F5), Some(RemoteKey::F(5)));
        assert_eq!(map_key(egui::Key::A), Some(RemoteKey::Char('a')));
        assert_eq!(map_key(egui::Key::ArrowLeft), Some(RemoteKey::Left));
    }
}

