//! Discord's local RPC (what the Discord app offers programs on the same computer): a named pipe on
//! Windows (\\.\pipe\discord-ipc-N), a Unix socket elsewhere. Frames are a little-endian opcode and
//! length, then JSON. Opcode 0 is the handshake, 1 a command.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

trait Pipe: Read + Write + Send {}
impl<T: Read + Write + Send> Pipe for T {}

pub struct Discord {
    pipe: Box<dyn Pipe>,
    reader: Box<dyn Read + Send>,
    nonce: u64,
}

fn frame(op: u32, body: &Value) -> Vec<u8> {
    let json = body.to_string().into_bytes();
    let mut out = Vec::with_capacity(8 + json.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend(json);
    out
}

/// Reads one frame: (opcode, body).
fn read_frame(r: &mut (impl Read + ?Sized)) -> std::io::Result<(u32, Value)> {
    let mut head = [0u8; 8];
    r.read_exact(&mut head)?;
    let op = u32::from_le_bytes(head[..4].try_into().unwrap_or_default());
    let len = u32::from_le_bytes(head[4..].try_into().unwrap_or_default()) as usize;
    if len > 1 << 20 {
        return Err(std::io::Error::other("frame too big"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// Where Discord listens, in the order it uses.
fn endpoints() -> Vec<String> {
    let mut out = Vec::new();
    for i in 0..10 {
        if cfg!(windows) {
            out.push(format!(r"\\.\pipe\discord-ipc-{i}"));
        } else {
            for dir in [std::env::var("XDG_RUNTIME_DIR").ok(), std::env::var("TMPDIR").ok(), Some("/tmp".into())]
                .into_iter()
                .flatten()
            {
                out.push(format!("{}/discord-ipc-{i}", dir.trim_end_matches('/')));
            }
        }
    }
    out
}

#[cfg(windows)]
fn connect_one(path: &str) -> Option<(Box<dyn Pipe>, Box<dyn Read + Send>)> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
    let reader = f.try_clone().ok()?;
    Some((Box::new(f), Box::new(reader)))
}

#[cfg(unix)]
fn connect_one(path: &str) -> Option<(Box<dyn Pipe>, Box<dyn Read + Send>)> {
    let s = std::os::unix::net::UnixStream::connect(path).ok()?;
    let reader = s.try_clone().ok()?;
    Some((Box::new(s), Box::new(reader)))
}

impl Discord {
    /// Connects to the running Discord app and introduces Pulse (the handshake). None when Discord
    /// isn't running or doesn't answer.
    ///
    /// Reads and writes take turns: on Windows the pipe is one file, and a read left waiting on it
    /// would hold up every write (the status would never arrive). So every message is followed by
    /// reading Discord's answer to it, and nothing reads in between.
    pub fn connect(client_id: &str) -> Option<Self> {
        for path in endpoints() {
            let Some((mut pipe, reader)) = connect_one(&path) else { continue };
            if pipe.write_all(&frame(0, &json!({ "v": 1, "client_id": client_id }))).is_err() {
                continue;
            }
            // the answer (READY) on a helper thread, so a Discord that never answers can't hang Pulse
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut reader = reader;
                let r = read_frame(&mut reader);
                let _ = tx.send((r, reader));
            });
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok((Ok((1, body)), reader)) if body["evt"] == "READY" => return Some(Self { pipe, reader, nonce: 0 }),
                Ok((Ok((_, body)), _)) => eprintln!("Discord refused the handshake: {body}"),
                Ok((Err(e), _)) => eprintln!("Discord closed the connection at {path}: {e}"),
                Err(_) => eprintln!("Discord didn't answer at {path}"),
            }
        }
        None
    }

    /// Sets (or with None, clears) the status. Err when the connection is gone; Ok(Some(reason))
    /// when Discord refused this status.
    pub fn set_activity(&mut self, activity: Option<Value>) -> std::io::Result<Option<String>> {
        self.nonce += 1;
        let cmd = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": format!("pulse-{}", self.nonce),
        });
        self.pipe.write_all(&frame(1, &cmd))?;
        self.pipe.flush()?;
        // Discord answers every command; read until the answer to this one
        loop {
            let (op, body) = read_frame(&mut *self.reader)?;
            match op {
                // closed by Discord
                2 => return Err(std::io::Error::other(body["message"].as_str().unwrap_or("closed").to_string())),
                // ping: answer with pong
                3 => {
                    self.pipe.write_all(&frame(4, &body))?;
                    continue;
                }
                _ => {}
            }
            if body["nonce"] != cmd["nonce"] {
                continue;
            }
            if body["evt"] == "ERROR" {
                let why = body["data"]["message"].as_str().unwrap_or("an error").to_string();
                eprintln!("Discord refused the status: {body}");
                return Ok(Some(why));
            }
            return Ok(None);
        }
    }
}

/// Discord wants 2-128 characters in its text fields.
fn field(s: &str) -> String {
    let mut t: String = s.trim().chars().take(128).collect();
    while t.chars().count() < 2 {
        t.push(' ');
    }
    t
}

/// The "Listening to Pulse" status for a song: title, artist, its cover, and the time bar.
pub fn activity(np: &pulse_core::presence::NowPlaying, now_ms: u64) -> Value {
    let mut a = json!({
        "type": 2,
        "details": field(&np.title),
        "state": field(&if np.artist.is_empty() { "Pulse".to_string() } else { np.artist.clone() }),
    });
    if np.duration > 0.0 {
        let start = now_ms.saturating_sub((np.position.max(0.0) * 1000.0) as u64);
        a["timestamps"] = json!({ "start": start, "end": start + (np.duration * 1000.0) as u64 });
    }
    let cover = if np.cover.starts_with("https://") { np.cover.as_str() } else { ICON };
    // no large_text: Discord shows it as a third line (the album) under the artist
    a["assets"] = json!({ "large_image": cover, "small_image": ICON, "small_text": "Pulse" });
    // the member list shows the song ("Listening to <title>") rather than the app's name
    a["status_display_type"] = json!(2);
    a
}

/// Pulse's icon, for songs without a cover and as the small picture.
const ICON: &str = "https://raw.githubusercontent.com/seltenbas-lang/pulse-pc/418abcdb03f74c221217ef28c97f06037ecd38eb/crates/pulse-app/icons/pulse.png";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = frame(1, &json!({"cmd": "X"}));
        assert_eq!(&f[..4], &1u32.to_le_bytes());
        let (op, body) = read_frame(&mut f.as_slice()).unwrap();
        assert_eq!((op, body["cmd"].as_str()), (1, Some("X")));
    }

    #[test]
    fn listening_status() {
        let np = pulse_core::presence::NowPlaying {
            title: "Numb".into(),
            artist: "Linkin Park".into(),
            cover: "https://i.ytimg.com/vi/x/hqdefault.jpg".into(),
            playing: true,
            position: 30.0,
            duration: 187.0,
            sent_ms: 0,
        };
        let a = activity(&np, 100_000);
        assert_eq!(a["type"], 2);
        assert_eq!(a["details"], "Numb");
        assert_eq!(a["timestamps"]["start"], 70_000);
        assert_eq!(a["timestamps"]["end"], 257_000);
        assert_eq!(a["assets"]["large_image"], np.cover);
        assert_eq!(field("A"), "A ");
    }
}
