//! Settings > Integrations > Show on Discord.
//!
//! On a computer, Pulse sets the Discord status itself (Discord's local RPC, discord_ipc.rs): what
//! it plays, or else what the phone plays. The phone can't (Discord on a phone takes no status from
//! other apps), so it sends what it plays to Pulse on the computer over the Wi-Fi, encrypted with
//! the code Pulse shows there (pulse_core::presence); the computer answers each packet, so the
//! phone's row can say which computer is listening.

use super::*;
use pulse_core::presence::{self, Ack, KIND_ACK, KIND_PLAYING, NowPlaying};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// This device's address on the Wi-Fi (the one its traffic leaves from; nothing is sent to find it).
pub(super) fn local_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Windows Firewall: lets the phone's packets in to Pulse (the rule for this pulse.exe, replacing a
/// "block" one Windows made if its question was answered with Cancel). Asks for admin rights.
#[cfg(windows)]
pub(super) fn allow_in_firewall() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string().replace('\'', "''");
    let script = format!(
        "Get-NetFirewallApplicationFilter -Program '{exe}' -ErrorAction SilentlyContinue | Get-NetFirewallRule | Remove-NetFirewallRule; \
         Remove-NetFirewallRule -DisplayName 'Pulse' -ErrorAction SilentlyContinue; \
         New-NetFirewallRule -DisplayName 'Pulse' -Description 'Pulse: songs from your phone for Discord' -Direction Inbound -Program '{exe}' -Protocol UDP -LocalPort {} -Action Allow -Profile Any",
        presence::PORT
    );
    // PowerShell's -EncodedCommand: the script as UTF-16LE, base64 (no quoting to get wrong)
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let inner = format!("-NoProfile -WindowStyle Hidden -EncodedCommand {}", base64(&bytes));
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &format!("Start-Process powershell -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList '{inner}'")])
        .creation_flags(0x0800_0000) // no console window
        .status()
        .map_err(|e| e.to_string())
        .and_then(|s| if s.success() { Ok(()) } else { Err("Windows didn't allow it".into()) })
}

#[cfg(windows)]
fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// While playing, the computer hears from the phone at least this often (it drops the phone's song
/// after 45 s of silence, e.g. when the phone leaves the Wi-Fi).
const KEEPALIVE: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Link {
    sock: Option<UdpSocket>,
    sent: Option<(String, bool)>,
    sent_at: Option<Instant>,
    bridge: Option<SocketAddr>,
    pub computer: String,
    pub heard_at: Option<Instant>,
    /// why the last packet couldn't be sent (shown in the row)
    pub send_error: Option<String>,
}

/// The computer's side: what plays here, what the phone last said, and whether Discord is there.
/// Shared with the threads that listen for the phone and talk to Discord.
#[cfg(not(target_os = "android"))]
#[derive(Default)]
pub(super) struct Host {
    pub on: bool,
    pub code: String,
    pub local: Option<NowPlaying>,
    pub phone: Option<NowPlaying>,
    pub phone_at: Option<Instant>,
    pub phone_ip: String,
    pub discord: bool,
    /// what Discord said when it refused the last status
    pub discord_error: Option<String>,
    pub port_error: Option<String>,
}

#[cfg(not(target_os = "android"))]
pub(super) type HostRef = Arc<std::sync::Mutex<Host>>;

/// Pulse's Discord application (Discord shows its name, "Pulse").
#[cfg(not(target_os = "android"))]
const CLIENT_ID: &str = "1564605359610400929";
/// No word from the phone for this long (it says so every 15 s while playing): its song goes.
#[cfg(not(target_os = "android"))]
const PHONE_STALE: Duration = Duration::from_secs(45);

#[cfg(not(target_os = "android"))]
fn host_listen(host: HostRef) {
    let sock = match UdpSocket::bind(("0.0.0.0", presence::PORT)) {
        Ok(s) => s,
        Err(e) => {
            host.lock().unwrap().port_error = Some(format!("can't listen for the phone (port {}: {e})", presence::PORT));
            return;
        }
    };
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this computer".into());
    let mut buf = [0u8; 4096];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let (code, on) = {
            let h = host.lock().unwrap();
            (h.code.clone(), h.on)
        };
        if !on {
            continue;
        }
        let Some((KIND_PLAYING, np)) = presence::open::<NowPlaying>(&code, &buf[..n]) else { continue };
        let discord = {
            let mut h = host.lock().unwrap();
            if h.phone.as_ref().is_none_or(|old| np.sent_ms >= old.sent_ms) {
                h.phone = Some(np);
                h.phone_ip = from.ip().to_string();
            }
            h.phone_at = Some(Instant::now());
            h.discord
        };
        let ack = presence::seal(&code, KIND_ACK, &Ack { computer: name.clone(), discord });
        let _ = sock.send_to(&ack, from);
    }
}

/// Keeps the Discord status in step: what this computer plays, else what the phone plays.
#[cfg(not(target_os = "android"))]
fn host_discord(host: HostRef) {
    use super::discord_ipc::{Discord, activity};
    let mut conn: Option<Discord> = None;
    let mut shown: Option<serde_json::Value> = None;
    let mut next_try = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let want = {
            let h = host.lock().unwrap();
            if !h.on {
                None
            } else if let Some(np) = h.local.as_ref().filter(|np| np.playing && !np.title.is_empty()) {
                Some(np.clone())
            } else {
                let fresh = h.phone_at.is_some_and(|t| t.elapsed() < PHONE_STALE);
                h.phone.as_ref().filter(|np| fresh && np.playing && !np.title.is_empty()).map(|np| {
                    // the time bar: where the song was when the phone last spoke, moved on since
                    let mut np = np.clone();
                    np.position += h.phone_at.map_or(0.0, |t| t.elapsed().as_secs_f64());
                    np
                })
            }
        };
        let act = want.map(|np| activity(&np, now_ms() as u64));
        if conn.is_none() {
            // nothing to show and nothing shown: no need to be connected
            if act.is_none() || Instant::now() < next_try {
                continue;
            }
            conn = Discord::connect(CLIENT_ID);
            host.lock().unwrap().discord = conn.is_some();
            shown = None;
            if conn.is_none() {
                next_try = Instant::now() + Duration::from_secs(10);
                continue;
            }
        }
        let changed = match (&act, &shown) {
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
        if let Ok(refused) = c.set_activity(act.clone()) {
            shown = act;
            host.lock().unwrap().discord_error = refused;
        } else {
            conn = None;
            host.lock().unwrap().discord = false;
            next_try = Instant::now() + Duration::from_secs(2);
        }
    }
}

impl App {
    /// Starts the computer's side (listening for the phone, talking to Discord); not on Android.
    #[cfg(not(target_os = "android"))]
    pub(super) fn start_discord_host(&mut self) {
        let mut code = presence::clean_code(self.store.get("pulse_discord_host_code").unwrap_or(""));
        if code.len() != 6 {
            code = presence::new_code();
            self.store.set("pulse_discord_host_code", code.clone());
            self.persist();
        }
        let host: HostRef = Arc::new(std::sync::Mutex::new(Host { on: self.discord_on(), code, ..Default::default() }));
        for f in [host_listen as fn(HostRef), host_discord] {
            let h = host.clone();
            std::thread::spawn(move || f(h));
        }
        self.host = Some(host);
    }

    /// The computer: a new code for the phone (the old one stops working).
    #[cfg(not(target_os = "android"))]
    pub(super) fn new_discord_code(&mut self) {
        let code = presence::new_code();
        self.store.set("pulse_discord_host_code", code.clone());
        self.persist();
        if let Some(h) = &self.host {
            h.lock().unwrap().code = code;
        }
    }

    /// The code the phone needs (the computer's side), as "123 456".
    #[cfg(not(target_os = "android"))]
    pub(super) fn discord_host_code(&self) -> String {
        let c = self.host.as_ref().map(|h| h.lock().unwrap().code.clone()).unwrap_or_default();
        if c.len() == 6 { format!("{} {}", &c[..3], &c[3..]) } else { c }
    }

    pub(super) fn discord_on(&self) -> bool {
        self.store.get("pulse_discord_presence") == Some("1")
    }

    pub(super) fn discord_code(&self) -> String {
        presence::clean_code(self.store.get("pulse_discord_code").unwrap_or(""))
    }

    /// What the Show on Discord row says.
    pub(super) fn discord_status(&self) -> String {
        if !self.discord_on() {
            return "Off".into();
        }
        #[cfg(not(target_os = "android"))]
        if let Some(h) = &self.host {
            let h = h.lock().unwrap();
            if let Some(e) = &h.port_error {
                return format!("Showing what this computer plays; {e}");
            }
            let discord = match (&h.discord_error, h.discord) {
                (Some(e), true) => format!("Discord refused the status: {e}"),
                (None, true) => "Discord connected".to_string(),
                _ => "Discord isn't open (or nothing to show yet)".to_string(),
            };
            let phone = match h.phone_at {
                Some(t) if t.elapsed() < PHONE_STALE => " · your phone is connected".to_string(),
                _ => " · no word from your phone yet".to_string(),
            };
            return format!("{discord}{phone}");
        }
        if self.discord_code().len() != 6 {
            return "Enter the 6-digit code that Pulse on your computer shows (Settings → Integrations)".into();
        }
        match self.link.heard_at {
            Some(t) if t.elapsed() < Duration::from_secs(60) => format!("Connected to {}", self.link.computer),
            _ => match &self.link.send_error {
                Some(e) => format!("Can't send to your computer ({e})"),
                None if self.link.sent_at.is_none() => "Play a song: Pulse then looks for your computer on this Wi-Fi".into(),
                None => format!(
                    "Looking for Pulse on your computer, on this Wi-Fi… (this phone: {})",
                    local_ip().map_or("no Wi-Fi address".to_string(), |ip| ip.to_string())
                ),
            },
        }
    }

    /// Sends what plays now when it changed, or as a keepalive; then reads the bridge's answers.
    /// `force`: send even if nothing changed (switched on, a new code).
    pub(super) fn discord_update(&mut self, force: bool) {
        #[cfg(not(target_os = "android"))]
        if let Some(h) = self.host.clone() {
            let _ = force;
            let on = self.discord_on();
            let local = self.current.as_ref().filter(|_| self.p_is_playing()).map(|t| NowPlaying {
                title: js::str_or_empty(t.get("title")),
                artist: js::str_or_empty(t.get("artist")),
                cover: js::str_or_empty(t.get("thumbnail")),
                playing: true,
                position: self.p_position(),
                duration: self.player.duration().max(js::num_or_zero(t.get("duration"))),
                sent_ms: now_ms() as u64,
            });
            let mut h = h.lock().unwrap();
            h.on = on;
            h.local = local;
            return;
        }
        let code = self.discord_code();
        let on = self.discord_on() && code.len() == 6;
        let playing = on && self.current.is_some() && self.p_is_playing();
        let title = self.current.as_ref().map(|t| js::str_or_empty(t.get("title"))).unwrap_or_default();
        let key = (title.clone(), playing);
        let due = self.link.sent_at.is_none_or(|t| t.elapsed() >= KEEPALIVE);
        let changed = self.link.sent.as_ref() != Some(&key);
        // off, and nothing was showing: nothing to say
        if !on && self.link.sent.as_ref().is_none_or(|s| !s.1) {
            return;
        }
        if !(force || changed || (playing && due)) {
            self.discord_read_acks(&code);
            return;
        }
        let np = match self.current.as_ref().filter(|_| playing) {
            Some(t) => NowPlaying {
                title,
                artist: js::str_or_empty(t.get("artist")),
                cover: js::str_or_empty(t.get("thumbnail")),
                playing: true,
                position: self.p_position(),
                duration: self.player.duration().max(js::num_or_zero(t.get("duration"))),
                sent_ms: now_ms() as u64,
            },
            // paused, stopped or switched off: the status goes
            None => NowPlaying { sent_ms: now_ms() as u64, ..Default::default() },
        };
        // the code it was sent with: switching off still clears the status that's showing
        let code = if code.len() == 6 { code } else { return };
        if self.link.sock.is_none() {
            self.link.sock = UdpSocket::bind("0.0.0.0:0").ok().inspect(|s| {
                let _ = s.set_broadcast(true);
                let _ = s.set_nonblocking(true);
            });
        }
        let Some(sock) = &self.link.sock else { return };
        let packet = presence::seal(&code, KIND_PLAYING, &np);
        // to everyone on the Wi-Fi (the computer isn't known yet, or moved): the plain broadcast and
        // this network's own (some routers pass only one of them); to the address typed in, if any;
        // and to the computer that answered last
        let mut to = vec![SocketAddr::from(([255, 255, 255, 255], presence::PORT))];
        if let Some(ip) = local_ip() {
            let o = ip.octets();
            to.push(SocketAddr::from(([o[0], o[1], o[2], 255], presence::PORT)));
        }
        if let Ok(ip) = self.store.get("pulse_discord_pc").unwrap_or("").trim().parse::<Ipv4Addr>() {
            to.push(SocketAddr::from((ip, presence::PORT)));
        }
        to.extend(self.link.bridge);
        let mut sent_any = false;
        let mut error = None;
        for addr in to {
            match sock.send_to(&packet, addr) {
                Ok(_) => sent_any = true,
                Err(e) => {
                    journal(&format!("discord: sending to {addr}: {e}"));
                    error = Some(format!("{addr}: {e}"));
                }
            }
        }
        self.link.send_error = if sent_any { None } else { error };
        self.link.sent = Some((np.title.clone(), playing));
        self.link.sent_at = Some(Instant::now());
        self.discord_read_acks(&code);
    }

    fn discord_read_acks(&mut self, code: &str) {
        let Some(sock) = &self.link.sock else { return };
        let mut buf = [0u8; 2048];
        let mut heard = false;
        while let Ok((n, from)) = sock.recv_from(&mut buf) {
            if let Some((KIND_ACK, ack)) = presence::open::<Ack>(code, &buf[..n]) {
                let fresh = self.link.heard_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60));
                self.link.bridge = Some(SocketAddr::new(from.ip(), presence::PORT));
                self.link.computer = ack.computer;
                self.link.heard_at = Some(Instant::now());
                heard = heard || fresh;
            }
        }
        if heard {
            journal(&format!("discord: connected to Pulse on {}", self.link.computer));
            if self.ui.get_page() == 4 && self.ui.get_settings_page() == 4 {
                self.show_settings_groups();
            }
        }
    }
}
