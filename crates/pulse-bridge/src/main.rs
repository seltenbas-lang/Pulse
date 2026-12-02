//! Pulse Bridge: shows what Pulse plays on your phone as your Discord status ("Listening to
//! Pulse"). The phone sends what it plays over the home network, encrypted with the pairing code
//! shown here (pulse_core::presence); this passes it to the Discord app on this computer.
//! On Windows it lives in the tray; elsewhere it runs in a terminal (for testing).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod discord;
#[cfg(windows)]
mod tray;

use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pulse_core::presence::{self, Ack, KIND_ACK, KIND_PLAYING, NowPlaying};
use serde::{Deserialize, Serialize};

/// Pulse's Discord application (its name, "Pulse", is what Discord shows). Another one can be set
/// as "client_id" in the settings file.
const CLIENT_ID: &str = "1564605359610400929";
/// No word from the phone for this long (it says so every 15 s while playing): the status goes.
const STALE: Duration = Duration::from_secs(45);

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    pub code: String,
    #[serde(default)]
    pub client_id: String,
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Pulse Bridge").join("config.json")
}

pub fn load_config() -> Config {
    let p = config_path();
    if let Some(c) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok())
        && presence::clean_code(&c.code).len() == 6
    {
        return c;
    }
    let c = Config { code: presence::new_code(), client_id: String::new() };
    save_config(&c);
    c
}

pub fn save_config(c: &Config) {
    let p = config_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::to_vec_pretty(c).unwrap_or_default());
}

/// What the tray shows and the Discord loop works from.
#[derive(Default)]
pub struct State {
    pub code: String,
    pub client_id: String,
    pub now: Option<NowPlaying>,
    pub heard_at: Option<Instant>,
    pub phone: String,
    pub discord: bool,
    pub port_error: Option<String>,
}

pub type Shared = Arc<Mutex<State>>;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this computer".into())
}

/// Listens for the phone; answers each packet so the phone can say "Connected to <computer>".
fn listen(state: Shared) {
    let sock = match UdpSocket::bind(("0.0.0.0", presence::PORT)) {
        Ok(s) => s,
        Err(e) => {
            state.lock().unwrap().port_error =
                Some(format!("Port {} is in use ({e}). Is Pulse Bridge already running?", presence::PORT));
            return;
        }
    };
    let name = computer_name();
    let mut buf = [0u8; 4096];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let code = state.lock().unwrap().code.clone();
        let Some((KIND_PLAYING, np)) = presence::open::<NowPlaying>(&code, &buf[..n]) else { continue };
        let discord = {
            let mut s = state.lock().unwrap();
            // a late packet doesn't undo a newer one
            if s.now.as_ref().is_none_or(|old| np.sent_ms >= old.sent_ms) {
                s.now = Some(np);
                s.phone = from.ip().to_string();
            }
            s.heard_at = Some(Instant::now());
            s.discord
        };
        let ack = presence::seal(&code, KIND_ACK, &Ack { computer: name.clone(), discord });
        let _ = sock.send_to(&ack, from);
    }
}

/// Keeps the Discord status in step with the phone; reconnects when Discord (re)starts.
fn discord_loop(state: Shared) {
    let mut conn: Option<discord::Discord> = None;
    let mut shown: Option<serde_json::Value> = None;
    let mut next_try = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let (want, client_id) = {
            let s = state.lock().unwrap();
            let fresh = s.heard_at.is_some_and(|t| t.elapsed() < STALE);
            let want = s
                .now
                .as_ref()
                .filter(|np| fresh && np.playing && !np.title.is_empty())
                .map(|np| (np.clone(), s.heard_at));
            (want, if s.client_id.is_empty() { CLIENT_ID.to_string() } else { s.client_id.clone() })
        };
        // the time bar: where the song was when the phone last spoke, moved on by the time since
        let activity = want.map(|(mut np, at)| {
            if let Some(at) = at {
                np.position += at.elapsed().as_secs_f64();
            }
            discord::activity(&np, now_ms())
        });
        if conn.is_none() {
            if Instant::now() < next_try {
                continue;
            }
            conn = discord::Discord::connect(&client_id);
            state.lock().unwrap().discord = conn.is_some();
            shown = None;
            if conn.is_none() {
                next_try = Instant::now() + Duration::from_secs(5);
                continue;
            }
        }
        // only on a real change (a new song, play/pause, a seek), not twice a second
        let changed = match (&activity, &shown) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                a["details"] != b["details"]
                    || a["state"] != b["state"]
                    || a["assets"] != b["assets"]
                    || a["timestamps"]["start"].as_u64().unwrap_or(0).abs_diff(b["timestamps"]["start"].as_u64().unwrap_or(0)) > 3000
            }
            _ => true,
        };
        if !changed {
            continue;
        }
        let c = conn.as_mut().expect("connected above");
        if c.set_activity(activity.clone()).is_ok() {
            shown = activity;
        } else {
            conn = None;
            state.lock().unwrap().discord = false;
            next_try = Instant::now() + Duration::from_secs(2);
        }
    }
}

fn main() {
    let cfg = load_config();
    let state: Shared = Arc::new(Mutex::new(State {
        code: presence::clean_code(&cfg.code),
        client_id: cfg.client_id.clone(),
        ..Default::default()
    }));
    {
        let s = state.clone();
        std::thread::spawn(move || listen(s));
    }
    {
        let s = state.clone();
        std::thread::spawn(move || discord_loop(s));
    }
    #[cfg(windows)]
    tray::run(state);
    #[cfg(not(windows))]
    console(state);
}

/// Without a tray (Linux, macOS): the code and what's happening, in the terminal.
#[cfg(not(windows))]
fn console(state: Shared) {
    let code = state.lock().unwrap().code.clone();
    println!("Pulse Bridge: pairing code {code}. Enter it in Pulse: Settings → Integrations → Show on Discord.");
    let mut last = String::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let line = status_line(&state.lock().unwrap());
        if line != last {
            println!("{line}");
            last = line;
        }
    }
}

/// One line on what's going on (the tray's status item).
pub fn status_line(s: &State) -> String {
    if let Some(e) = &s.port_error {
        return e.clone();
    }
    let discord = if s.discord { "Discord connected" } else { "Discord not running" };
    match (&s.now, s.heard_at) {
        (Some(np), Some(t)) if t.elapsed() < STALE && np.playing => format!("{discord} · playing {} – {}", np.title, np.artist),
        (_, Some(t)) if t.elapsed() < STALE => format!("{discord} · phone connected, paused"),
        _ => format!("{discord} · waiting for the phone"),
    }
}
