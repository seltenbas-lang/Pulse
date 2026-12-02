//! "Show on Discord" between the phone and Pulse on a computer (which talks to Discord there):
//! small UDP packets on the home network, encrypted and authenticated with a key made from the
//! 6-digit pairing code the computer shows. Without the code a packet can't be read or forged.
//!
//! Packet: b"PLS1", kind (1 = what the phone plays, 2 = the computer's answer), 12-byte nonce,
//! AES-256-GCM ciphertext of a JSON body.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The UDP port Pulse on the computer listens on.
pub const PORT: u16 = 47115;
const MAGIC: &[u8; 4] = b"PLS1";
pub const KIND_PLAYING: u8 = 1;
pub const KIND_ACK: u8 = 2;

/// What the phone is playing. `playing: false` (or no title) clears the Discord status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    /// an https cover image, or ""
    pub cover: String,
    pub playing: bool,
    /// seconds into the song, and its length (0 when unknown)
    pub position: f64,
    pub duration: f64,
    /// the phone's clock when sent (ms): replays of old packets are ignored
    pub sent_ms: u64,
}

/// The computer's answer: who it is, and whether Discord is connected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Ack {
    pub computer: String,
    pub discord: bool,
}

/// A pairing code as typed: its digits only ("482 913" -> "482913").
pub fn clean_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

fn cipher(code: &str) -> Aes256Gcm {
    let key = Sha256::digest(format!("pulse-bridge:{}", clean_code(code)).as_bytes());
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key))
}

/// Seals a body for the network.
pub fn seal<T: Serialize>(code: &str, kind: u8, body: &T) -> Vec<u8> {
    let json = serde_json::to_vec(body).unwrap_or_default();
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let mut out = Vec::with_capacity(17 + json.len() + 16);
    out.extend_from_slice(MAGIC);
    out.push(kind);
    out.extend_from_slice(&nonce);
    // AES-GCM can't fail on a fresh key and nonce
    out.extend(cipher(code).encrypt(&nonce, json.as_slice()).unwrap_or_default());
    out
}

/// Opens a packet: its kind and body, or None when it isn't Pulse's, isn't for this code, or was
/// tampered with.
pub fn open<T: for<'de> Deserialize<'de>>(code: &str, packet: &[u8]) -> Option<(u8, T)> {
    if packet.len() < 17 + 16 || &packet[..4] != MAGIC {
        return None;
    }
    let kind = packet[4];
    let nonce = Nonce::from_slice(&packet[5..17]);
    let plain = cipher(code).decrypt(nonce, &packet[17..]).ok()?;
    Some((kind, serde_json::from_slice(&plain).ok()?))
}

/// A new random 6-digit pairing code.
pub fn new_code() -> String {
    let n = u32::from_le_bytes(Aes256Gcm::generate_nonce(&mut OsRng)[..4].try_into().unwrap_or([0; 4]));
    format!("{:06}", n % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_open_only_with_the_right_code() {
        let np = NowPlaying { title: "Numb".into(), artist: "Linkin Park".into(), playing: true, duration: 187.0, ..Default::default() };
        let p = seal("482 913", KIND_PLAYING, &np);
        assert_eq!(open::<NowPlaying>("482913", &p), Some((KIND_PLAYING, np)));
        assert!(open::<NowPlaying>("482914", &p).is_none(), "another code can't read it");
        let mut bad = p.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(open::<NowPlaying>("482913", &bad).is_none(), "a changed packet is refused");
        assert!(open::<NowPlaying>("482913", b"hello").is_none());
        // the title never travels in the clear
        assert!(!p.windows(4).any(|w| w == b"Numb"));
    }

    #[test]
    fn codes() {
        assert_eq!(clean_code(" 48-29 13 "), "482913");
        let c = new_code();
        assert_eq!(c.len(), 6);
        assert!(c.chars().all(|d| d.is_ascii_digit()));
    }
}
