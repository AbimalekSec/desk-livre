//! Wire protocol shared by the host and the viewer.
//!
//! Every message is framed as: one byte kind, four bytes big-endian length,
//! then the payload. Control messages are JSON, screen frames are JPEG and
//! file contents are raw bytes.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PROTO_VERSION: u32 = 2;
pub const K_JSON: u8 = 1;
pub const K_FRAME: u8 = 2;
pub const K_FILE: u8 = 3;
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// A key of the remote keyboard, in a shape both sides understand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteKey {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Shift,
    Control,
    Alt,
    Meta,
    Space,
    CapsLock,
    NumLock,
    F(u8),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMove { x: i32, y: i32 },
    MouseButton { button: u8, down: bool },
    Wheel { dy: i32 },
    Key { key: RemoteKey, down: bool },
    Text { text: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    Hello { version: u32, name: String, desk_id: String },
    Challenge { salt: String },
    Auth { digest: String, name: String },
    AuthOk { name: String, width: u32, height: u32 },
    AuthFail { reason: String },
    /// Sent again when the shared monitor (or its resolution) changes mid-session.
    Screen { width: u32, height: u32 },
    Input(InputEvent),
    Clipboard { text: String },
    Chat { from: String, text: String },
    FileOffer { name: String, size: u64 },
    FileDone { ok: bool },
    Bye { reason: String },
}

pub enum ReadItem {
    Msg(Msg),
    Frame { width: u32, height: u32, jpeg: Vec<u8> },
    File(Vec<u8>),
}

fn header(kind: u8, len: usize) -> io::Result<[u8; 5]> {
    let len = u32::try_from(len)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "mensagem grande demais"))?;
    let mut hdr = [0u8; 5];
    hdr[0] = kind;
    hdr[1..].copy_from_slice(&len.to_be_bytes());
    Ok(hdr)
}

pub fn write_json<W: Write>(stream: &mut W, msg: &Msg) -> io::Result<()> {
    let data = serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    stream.write_all(&header(K_JSON, data.len())?)?;
    stream.write_all(&data)?;
    stream.flush()
}

pub fn write_frame<W: Write>(stream: &mut W, width: u32, height: u32, jpeg: &[u8]) -> io::Result<()> {
    stream.write_all(&header(K_FRAME, 8 + jpeg.len())?)?;
    stream.write_all(&width.to_be_bytes())?;
    stream.write_all(&height.to_be_bytes())?;
    stream.write_all(jpeg)?;
    stream.flush()
}

pub fn write_file_chunk<W: Write>(stream: &mut W, data: &[u8]) -> io::Result<()> {
    stream.write_all(&header(K_FILE, data.len())?)?;
    stream.write_all(data)?;
    stream.flush()
}

pub fn read_item<R: Read>(stream: &mut R) -> io::Result<ReadItem> {
    let mut hdr = [0u8; 5];
    stream.read_exact(&mut hdr)?;
    // Validate the kind before trusting the length: an unknown kind must not
    // be able to make us allocate up to MAX_MESSAGE.
    match hdr[0] {
        K_JSON | K_FRAME | K_FILE => {}
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("tipo de mensagem desconhecido: {other}"),
            ))
        }
    }
    let len = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "mensagem grande demais"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    match hdr[0] {
        K_JSON => {
            let msg = serde_json::from_slice(&buf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            Ok(ReadItem::Msg(msg))
        }
        K_FRAME => {
            if buf.len() < 8 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "quadro inválido"));
            }
            let width = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
            let height = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
            Ok(ReadItem::Frame { width, height, jpeg: buf[8..].to_vec() })
        }
        _ => Ok(ReadItem::File(buf)),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Digest used for the password handshake: sha256(salt + password).
pub fn digest_for(salt: &str, password: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(password.as_bytes());
    hex(&hasher.finalize())
}

/// Constant-time comparison of two hex digests, so a peer cannot learn the
/// expected digest byte by byte from response timing.
pub fn digest_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Random challenge salt. The length follows the original's 8-byte auth salt
/// (`FUN_106888f0` at `0x106888f0` calls `func_0x111fece4(8, ...)`).
pub fn random_salt() -> String {
    use rand::RngCore;
    let mut buf = [0u8; crate::mechanics::AUTH_SALT_BYTES];
    rand::thread_rng().fill_bytes(&mut buf);
    hex(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_comparison_is_exact() {
        assert!(digest_eq("abcd", "abcd"));
        assert!(!digest_eq("abcd", "abce"));
        assert!(!digest_eq("abcd", "abc"));
        assert!(!digest_eq("", "0"));
        assert!(digest_eq("", ""));
    }
}
