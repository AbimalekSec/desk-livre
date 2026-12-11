//! Encrypted transport for a session, using the Noise protocol (XX pattern).
//!
//! The viewer is the Noise initiator and the host the responder. The handshake
//! authenticates both sides and gives forward secrecy; after it every byte on
//! the wire is an encrypted, length-prefixed Noise message. The password
//! challenge of the app protocol then runs inside this channel, so even the
//! digest never travels in the clear.
//!
//! Read and write share the [`TransportState`] behind a lock: Noise keeps
//! separate nonces per direction, so a reader thread and the UI thread can use
//! the same state safely - the lock is only held while encrypting/decrypting,
//! never while waiting on the socket.

use snow::{Builder, TransportState};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// Largest plaintext of one Noise message: the spec's 65535-byte message
/// limit minus the 16-byte AEAD tag.
const MAX_PLAINTEXT: usize = 65535 - 16;
/// Ciphertext of one Noise message is the plaintext plus the AEAD tag.
const MAX_CIPHERTEXT: usize = MAX_PLAINTEXT + 16;
/// The XX handshake messages are a few hundred bytes at most.
const HANDSHAKE_MAX: usize = 4096;

fn noise_err(e: snow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("falha na criptografia: {e}"))
}

fn lock(transport: &Arc<Mutex<TransportState>>) -> std::sync::MutexGuard<'_, TransportState> {
    // A poisoned lock still holds a usable cipher state; never panic a session.
    transport.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_handshake(tcp: &mut TcpStream, msg: &[u8]) -> io::Result<()> {
    let len = u16::try_from(msg.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "handshake grande demais"))?;
    tcp.write_all(&len.to_be_bytes())?;
    tcp.write_all(msg)?;
    tcp.flush()
}

fn read_handshake(tcp: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    tcp.read_exact(&mut len)?;
    let len = u16::from_be_bytes(len) as usize;
    if len > HANDSHAKE_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "handshake grande demais"));
    }
    let mut msg = vec![0u8; len];
    tcp.read_exact(&mut msg)?;
    Ok(msg)
}

fn read_plain(
    tcp: &mut TcpStream,
    transport: &Arc<Mutex<TransportState>>,
    plain: &mut Vec<u8>,
    pos: &mut usize,
    out: &mut [u8],
) -> io::Result<usize> {
    if out.is_empty() {
        return Ok(0);
    }
    if *pos >= plain.len() {
        plain.clear();
        *pos = 0;
        let mut len = [0u8; 4];
        tcp.read_exact(&mut len)?;
        let size = u32::from_be_bytes(len) as usize;
        if size <= 16 || size > MAX_CIPHERTEXT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "mensagem cifrada inválida"));
        }
        let mut ciphertext = vec![0u8; size];
        tcp.read_exact(&mut ciphertext)?;
        let mut plaintext = vec![0u8; size];
        let n = lock(transport)
            .read_message(&ciphertext, &mut plaintext)
            .map_err(noise_err)?;
        plaintext.truncate(n);
        *plain = plaintext;
    }
    let n = (plain.len() - *pos).min(out.len());
    out[..n].copy_from_slice(&plain[*pos..*pos + n]);
    *pos += n;
    Ok(n)
}

fn write_plain(
    tcp: &mut TcpStream,
    transport: &Arc<Mutex<TransportState>>,
    data: &[u8],
) -> io::Result<usize> {
    let n = data.len().min(MAX_PLAINTEXT);
    let mut ciphertext = vec![0u8; n + 16];
    let written = lock(transport)
        .write_message(&data[..n], &mut ciphertext)
        .map_err(noise_err)?;
    tcp.write_all(&(written as u32).to_be_bytes())?;
    tcp.write_all(&ciphertext[..written])?;
    tcp.flush()?;
    Ok(n)
}

/// An encrypted stream over a TCP socket; used as-is during the handshake and
/// auth exchange, then split into a reader and a writer for the session.
pub struct SecureStream {
    tcp: TcpStream,
    transport: Arc<Mutex<TransportState>>,
    plain: Vec<u8>,
    pos: usize,
}

impl SecureStream {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.tcp.set_read_timeout(timeout)
    }

    /// Separates the reading and writing halves so one thread can wait on the
    /// socket while the other sends.
    pub fn split(self) -> io::Result<(SecureReader, SecureWriter)> {
        let reader_tcp = self.tcp.try_clone()?;
        Ok((
            SecureReader {
                tcp: reader_tcp,
                transport: self.transport.clone(),
                plain: self.plain,
                pos: self.pos,
            },
            SecureWriter { tcp: self.tcp, transport: self.transport },
        ))
    }
}

impl Read for SecureStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        read_plain(&mut self.tcp, &self.transport, &mut self.plain, &mut self.pos, out)
    }
}

impl Write for SecureStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        write_plain(&mut self.tcp, &self.transport, data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

pub struct SecureReader {
    tcp: TcpStream,
    transport: Arc<Mutex<TransportState>>,
    plain: Vec<u8>,
    pos: usize,
}

impl Read for SecureReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        read_plain(&mut self.tcp, &self.transport, &mut self.plain, &mut self.pos, out)
    }
}

pub struct SecureWriter {
    tcp: TcpStream,
    transport: Arc<Mutex<TransportState>>,
}

impl Write for SecureWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        write_plain(&mut self.tcp, &self.transport, data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn params() -> io::Result<snow::params::NoiseParams> {
    PARAMS
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("parâmetros Noise: {e}")))
}

/// Runs the XX handshake as the connecting side (the viewer).
pub fn handshake_initiator(mut tcp: TcpStream) -> io::Result<SecureStream> {
    let builder = Builder::new(params()?);
    let static_key = builder.generate_keypair().map_err(noise_err)?.private;
    let mut handshake = builder
        .local_private_key(&static_key)
        .map_err(noise_err)?
        .build_initiator()
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_PLAINTEXT];

    // -> e
    let n = handshake.write_message(&[], &mut buf).map_err(noise_err)?;
    write_handshake(&mut tcp, &buf[..n])?;
    // <- e, ee, s, es
    let msg = read_handshake(&mut tcp)?;
    handshake.read_message(&msg, &mut buf).map_err(noise_err)?;
    // -> s, se
    let n = handshake.write_message(&[], &mut buf).map_err(noise_err)?;
    write_handshake(&mut tcp, &buf[..n])?;

    let transport = handshake.into_transport_mode().map_err(noise_err)?;
    Ok(SecureStream { tcp, transport: Arc::new(Mutex::new(transport)), plain: Vec::new(), pos: 0 })
}

/// Runs the XX handshake as the listening side (the host).
pub fn handshake_responder(mut tcp: TcpStream) -> io::Result<SecureStream> {
    let builder = Builder::new(params()?);
    let static_key = builder.generate_keypair().map_err(noise_err)?.private;
    let mut handshake = builder
        .local_private_key(&static_key)
        .map_err(noise_err)?
        .build_responder()
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_PLAINTEXT];

    // <- e
    let msg = read_handshake(&mut tcp)?;
    handshake.read_message(&msg, &mut buf).map_err(noise_err)?;
    // -> e, ee, s, es
    let n = handshake.write_message(&[], &mut buf).map_err(noise_err)?;
    write_handshake(&mut tcp, &buf[..n])?;
    // <- s, se
    let msg = read_handshake(&mut tcp)?;
    handshake.read_message(&msg, &mut buf).map_err(noise_err)?;

    let transport = handshake.into_transport_mode().map_err(noise_err)?;
    Ok(SecureStream { tcp, transport: Arc::new(Mutex::new(transport)), plain: Vec::new(), pos: 0 })
}
