//! Design values shared by the whole app.
//!
//! This is the Rust mirror of `mechanics.json`. `cargo test` checks the two
//! against each other (`origin::tests::mechanics_sheet_matches_code`), so the
//! sheet and the running app cannot drift apart.
//!
//! Some values now come from the real AnyDesk program, recovered by unpacking
//! the loader's LZMA payload (see `MECHANICS.md`); the rest are our own design
//! decisions. Each constant says which it is.

/// The person asked for a completely free app, so there is no timer at all.
/// Kept as a named value (rather than simply absent) so the decision is visible.
#[allow(dead_code)]
pub const SESSION_TIME_LIMIT_SECS: Option<u64> = None;

/// One active session on screen; a second request has to wait.
#[allow(dead_code)]
pub const CONCURRENT_SESSIONS: usize = 1;

/// TCP port for a direct connection.
///
/// Our own choice: the original's AnyNet listener defaults to an OS-assigned
/// port (`ad.anynet.listen_port=0`), but Desk Livre needs a known port so
/// another computer can connect by address.
pub const DEFAULT_PORT: u16 = 7070;

/// UDP multicast group the original uses for local discovery
/// (`ad.discovery.multicast_ip=239.255.102.18`, `multicast_port=50001`).
pub const DISCOVERY_MULTICAST_IP: [u8; 4] = [239, 255, 102, 18];

/// UDP port of the discovery multicast group (`ad.discovery.multicast_port`).
pub const DISCOVERY_PORT: u16 = 50001;

/// How often a discovery beacon is sent (`ad.discovery.repeat_interval=1000`).
pub const DISCOVERY_REPEAT_INTERVAL_MS: u64 = 1000;

/// Beacons per discovery round (`ad.discovery.repeat_limit=10`). Recorded but
/// not wired: Desk Livre keeps one beacon per interval.
#[allow(dead_code)]
pub const DISCOVERY_REPEAT_LIMIT: u32 = 10;

/// How long a silent peer stays in the nearby list
/// (`ad.discovery.buffer_interval=5000`).
pub const DISCOVERY_BUFFER_INTERVAL_MS: u64 = 5000;

/// Number of UDP ports tried around the discovery port
/// (`ad.discovery.port_range=3`).
pub const DISCOVERY_PORT_RANGE: u16 = 3;

/// Digits in the numeric desk id (grouped like 123 456 789).
pub const DESK_ADDRESS_DIGITS: usize = 9;

/// Screen frames captured per second: the original's
/// `ad.image.target_fps` default is 60.
pub const CAPTURE_FPS: u32 = 60;

/// Delay between captures, derived from the frame rate.
pub const FRAME_INTERVAL_MS: u64 = 1000 / CAPTURE_FPS as u64;

/// JPEG quality for low, medium and high.
pub const JPEG_QUALITY: [u8; 3] = [45, 65, 80];

/// Largest frame width for low, medium and high.
pub const MAX_FRAME_WIDTH: [u32; 3] = [1280, 1920, 2560];

/// Quality preset the original starts with (`ad.image.quality_preset=0`).
pub const QUALITY_PRESET_DEFAULT: u8 = 0;

/// The original adapts the quality to the link (`ad.image.quality_adaptive=true`).
/// Recorded for the sheet; our encoder still uses a fixed quality per level.
#[allow(dead_code)]
pub const QUALITY_ADAPTIVE_DEFAULT: bool = true;

/// Bytes per file-transfer message.
pub const FILE_CHUNK: usize = 64 * 1024;

/// How long an incoming request waits for accept/refuse.
pub const INCOMING_ACCEPT_TIMEOUT_SECS: u64 = 45;

/// The original has clipboard synchronisation on by default
/// (`ad.session.sync_clipbrd=true`). Text and file clipboard are two separate
/// switches in the original (`ad.session.sync_clipbrd_files`, read by
/// `sub_109629e0` at `0x109629e0`); Desk Livre only transfers text.
pub const CLIPBOARD_SYNC_DEFAULT: bool = true;

/// Entries per page in the address book (`ad.abook.items_per_page=10`, in the
/// default config block at inner image `0x113994d8`).
pub const BOOK_ITEMS_PER_PAGE: usize = 10;

/// `ad.session.keep_accept_after_close=0` (key at `0x119a88a4`, read by
/// `sub_106861c0` at `0x10686458`): the accept window is not kept after a
/// session closes.
pub const KEEP_ACCEPT_AFTER_CLOSE: bool = false;

/// Feature switches that are on in the original's defaults:
/// `ad.features.session.chat=true` (key `0x119a85bc`),
/// `ad.features.file_manager=true` (key `0x119a4de8`) and
/// `ad.features.screen_recording=true` (key `0x119a3274`).
pub const CHAT_ENABLED_DEFAULT: bool = true;
pub const FILE_MANAGER_ENABLED_DEFAULT: bool = true;
pub const SCREEN_RECORDING_ENABLED_DEFAULT: bool = true;

/// Monitor switch delays: `ad.session.timeout.monitor_switch=750`,
/// `.after_mouse=5000` and `.after_focus=3000` (keys at `0x119f8604`,
/// `0x119f85d4` and `0x119f8644`). The base delay debounces a monitor change in
/// Desk Livre; the mouse/focus delays are recorded for automatic switching,
/// which this version does not do yet.
pub const MONITOR_SWITCH_TIMEOUT_MS: u64 = 750;
#[allow(dead_code)]
pub const MONITOR_SWITCH_AFTER_MOUSE_MS: u64 = 5000;
#[allow(dead_code)]
pub const MONITOR_SWITCH_AFTER_FOCUS_MS: u64 = 3000;

/// Bytes of the random salt used by the original's AnyNet authentication.
/// `FUN_106888f0` (`0x106888f0`) asks for 8 bytes (`func_0x111fece4(8, ...)`)
/// before generating `ad.anynet.token_salt`.
pub const AUTH_SALT_BYTES: usize = 8;

/// Colour subsampling per quality descriptor, as printed by `FUN_109da850`
/// (`0x109da850`): descriptor 0 is `420` (string `0x119fde54`) and descriptor 1
/// is `444` (string `0x119fde84`). The same function reads luma bits at offset
/// `+5` and chroma bits at `+6` of the descriptor.
pub const QUALITY_SUBSAMPLING: [&str; 2] = ["4:2:0", "4:4:4"];

/// Adaptive quality only works when BOTH the image setting and the session
/// setting allow it: `FUN_1096e440` (`0x1096e440`) reads
/// `ad.image.quality_adaptive` (`0x119f87e0`) and `ad.session.quality_adaptive`
/// (`0x119f87fc`) and returns their AND.
pub fn adaptive_quality_enabled(image: bool, session: bool) -> bool {
    image && session
}

/// Bytes of JPEG at which the adaptive step lowers / restores one quality
/// level. These thresholds are our own design; the original's adaptation
/// formula was not recovered.
pub const ADAPTIVE_DOWNSHIFT_BYTES: usize = 260_000;
pub const ADAPTIVE_UPSHIFT_BYTES: usize = 90_000;

/// Folder under the app's config directory where session recordings go.
pub const RECORDING_DIR: &str = "gravacoes";

/// A recording is a numbered sequence of JPEG frames plus a text log.
pub const RECORDING_FORMAT: &str = "JPEG frame sequence";

/// The original's idle auto-disconnect (`ad.security.auto_disconnect.timeout=600`
/// seconds). Not adopted: the person asked for no time limit.
#[allow(dead_code)]
pub const ORIGINAL_IDLE_DISCONNECT_SECS: u64 = 600;

pub fn jpeg_quality(level: u8) -> u8 {
    JPEG_QUALITY[(level as usize).min(JPEG_QUALITY.len() - 1)]
}

pub fn max_frame_width(level: u8) -> u32 {
    MAX_FRAME_WIDTH[(level as usize).min(MAX_FRAME_WIDTH.len() - 1)]
}

pub fn quality_subsampling(level: u8) -> &'static str {
    QUALITY_SUBSAMPLING[(level as usize).min(QUALITY_SUBSAMPLING.len() - 1)]
}
