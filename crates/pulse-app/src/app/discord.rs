//! Settings > Integrations > Show on Discord: what plays here goes to Pulse Bridge on a Windows
//! computer on the same Wi-Fi, which shows it as the Discord status. Packets are encrypted with the
//! pairing code the bridge shows (pulse_core::presence); the bridge answers each one, so the row can
//! say which computer is listening.

use super::*;
use pulse_core::presence::{self, Ack, KIND_ACK, KIND_PLAYING, NowPlaying};
use std::net::{SocketAddr, UdpSocket};

/// While playing, the bridge hears from the phone at least this often (it drops the status after
/// 45 s of silence, e.g. when the phone leaves the Wi-Fi).
const KEEPALIVE: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Link {
    sock: Option<UdpSocket>,
    sent: Option<(String, bool)>,
    sent_at: Option<Instant>,
    bridge: Option<SocketAddr>,
    pub computer: String,
    pub heard_at: Option<Instant>,
}

impl App {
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
        if self.discord_code().len() != 6 {
            return "Enter the 6-digit code that Pulse Bridge shows on your computer".into();
        }
        match self.link.heard_at {
            Some(t) if t.elapsed() < Duration::from_secs(60) => format!("Connected to {}", self.link.computer),
            _ => "Looking for Pulse Bridge on this Wi-Fi… (it answers while a song plays)".into(),
        }
    }

    /// Sends what plays now when it changed, or as a keepalive; then reads the bridge's answers.
    /// `force`: send even if nothing changed (switched on, a new code).
    pub(super) fn discord_update(&mut self, force: bool) {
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
        // to everyone on the Wi-Fi (the bridge isn't known yet, or moved), and to the bridge itself
        let _ = sock.send_to(&packet, ("255.255.255.255", presence::PORT));
        if let Some(b) = self.link.bridge {
            let _ = sock.send_to(&packet, b);
        }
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
            journal(&format!("discord: connected to Pulse Bridge on {}", self.link.computer));
            if self.ui.get_page() == 4 && self.ui.get_settings_page() == 4 {
                self.show_settings_groups();
            }
        }
    }
}
