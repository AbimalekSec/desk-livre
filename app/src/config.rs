//! Settings, address book and machine identity, saved as JSON.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

/// How many past addresses are remembered. The address book shows them a page
/// at a time (`ad.abook.items_per_page`), so this is only the storage cap.
const RECENT_MAX: usize = 100;

#[derive(Clone, Serialize, Deserialize)]
pub struct BookEntry {
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub last: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub display_name: String,
    pub port: u16,
    pub password: String,
    pub allow_connections: bool,
    pub quality: u8,
    /// Adjust the image quality to the link. The original only does this when
    /// both its image and session switches are on (`FUN_1096e440`).
    #[serde(default = "default_true")]
    pub quality_adaptive: bool,
    pub clipboard_sync: bool,
    /// Session feature switches, on by default like the original
    /// (`ad.features.session.chat`, `ad.features.file_manager`,
    /// `ad.features.screen_recording`).
    #[serde(default = "default_chat")]
    pub chat_enabled: bool,
    #[serde(default = "default_files")]
    pub file_manager_enabled: bool,
    #[serde(default = "default_recording")]
    pub screen_recording_enabled: bool,
    pub download_dir: String,
    #[serde(default)]
    pub monitor: usize,
    pub recent: Vec<BookEntry>,
    pub favorites: Vec<BookEntry>,
}

fn default_true() -> bool {
    true
}

fn default_chat() -> bool {
    crate::mechanics::CHAT_ENABLED_DEFAULT
}

fn default_files() -> bool {
    crate::mechanics::FILE_MANAGER_ENABLED_DEFAULT
}

fn default_recording() -> bool {
    crate::mechanics::SCREEN_RECORDING_ENABLED_DEFAULT
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            display_name: local_name(),
            port: crate::mechanics::DEFAULT_PORT,
            password: String::new(),
            allow_connections: true,
            quality: crate::mechanics::QUALITY_PRESET_DEFAULT,
            quality_adaptive: crate::mechanics::QUALITY_ADAPTIVE_DEFAULT,
            clipboard_sync: crate::mechanics::CLIPBOARD_SYNC_DEFAULT,
            chat_enabled: crate::mechanics::CHAT_ENABLED_DEFAULT,
            file_manager_enabled: crate::mechanics::FILE_MANAGER_ENABLED_DEFAULT,
            screen_recording_enabled: crate::mechanics::SCREEN_RECORDING_ENABLED_DEFAULT,
            download_dir: dirs::download_dir()
                .or_else(dirs::home_dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            monitor: 0,
            recent: Vec::new(),
            favorites: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let path = config_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(mut s) = serde_json::from_str::<Settings>(&text) {
                if s.display_name.trim().is_empty() {
                    s.display_name = local_name();
                }
                return s;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }

    pub fn add_recent(&mut self, name: &str, address: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.recent.retain(|e| e.address != address);
        self.recent.insert(0, BookEntry { name: name.to_string(), address: address.to_string(), last: now });
        self.recent.truncate(RECENT_MAX);
    }

    pub fn toggle_favorite(&mut self, name: &str, address: &str) {
        if let Some(pos) = self.favorites.iter().position(|e| e.address == address) {
            self.favorites.remove(pos);
        } else {
            self.favorites.push(BookEntry { name: name.to_string(), address: address.to_string(), last: 0 });
        }
    }

    pub fn is_favorite(&self, address: &str) -> bool {
        self.favorites.iter().any(|e| e.address == address)
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("DeskLivre")
        .join("config.json")
}

pub fn local_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Meu computador".to_string())
}

/// The address other machines can use on this network.
pub fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("8.8.8.8:80")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

/// A stable numeric desk id, grouped like 123 456 789.
pub fn desk_id() -> String {
    let seed = format!("{}|desk-livre|{}", local_name(), std::env::consts::OS);
    let digest = Sha256::digest(seed.as_bytes());
    let digits = crate::mechanics::DESK_ADDRESS_DIGITS;
    let modulus = 10u32.pow(digits as u32);
    let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % modulus;
    let s = format!("{n:0width$}", width = digits);
    s.as_bytes()
        .chunks(3)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn this_address(port: u16) -> String {
    format!("{}:{}", local_ip(), port)
}
