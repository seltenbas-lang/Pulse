//! Settings of the Audio sheet's equalizer tab: the 10 bands of the original's EQ chain
//! (32 Hz … 16 kHz, ±12 dB each), kept where the original kept them (`pulse_audio_settings`
//! `eqBands`), with a few presets.

use super::*;

/// The presets (dB for each band, 32 Hz … 16 kHz), in the order of the tab's chips.
pub(super) const EQ_PRESETS: [(&str, [f64; 10]); 6] = [
    ("Flat", [0.0; 10]),
    ("Bass boost", [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Treble boost", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0]),
    ("Vocal", [-2.0, -2.0, -1.0, 0.0, 2.0, 4.0, 4.0, 3.0, 1.0, 0.0]),
    ("Rock", [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 2.0, 3.0, 4.0]),
    ("Electronic", [5.0, 4.0, 1.0, 0.0, -2.0, 1.0, 0.0, 2.0, 4.0, 5.0]),
];

impl App {
    /// The EQ as stored (a restored backup's low / mid / high count too).
    pub(super) fn stored_eq(&self) -> EqSettings {
        let s = self.audio_settings();
        let n = |v: &Value| v.as_f64().unwrap_or(0.0);
        let mut eq = EqSettings { low: n(&s["eq"]["low"]), mid: n(&s["eq"]["mid"]), high: n(&s["eq"]["high"]), ..Default::default() };
        for (i, b) in js::list(s.get("eqBands")).iter().take(10).enumerate() {
            eq.bands[i] = n(b);
        }
        eq.clamped()
    }

    /// Plays with `eq` and shows its bands (and which preset they are) in the sheet.
    pub(super) fn show_eq(&mut self, eq: EqSettings) {
        self.eq_flat = eq.is_flat();
        self.player.set_eq(eq);
        let bands: Vec<f32> = eq.bands.iter().map(|b| *b as f32).collect();
        self.ui.set_eq_bands(ModelRc::new(VecModel::from(bands)));
        let same = |p: &[f64; 10]| eq.low == 0.0 && eq.mid == 0.0 && eq.high == 0.0 && p.iter().zip(eq.bands).all(|(a, b)| (a - b).abs() < 0.01);
        self.ui.set_eq_preset(EQ_PRESETS.iter().position(|p| same(&p.1)).map_or(-1, |i| i as i32));
    }

    fn save_eq(&mut self, eq: EqSettings) {
        let mut s = self.audio_settings();
        s["eqBands"] = json!(eq.bands);
        s["eq"] = json!({ "low": eq.low, "mid": eq.mid, "high": eq.high });
        self.store.set_json("pulse_audio_settings", &s);
        self.persist();
        self.show_eq(eq);
    }

    /// A band's slider moved (dB).
    pub(super) fn eq_band(&mut self, i: usize, db: f64) {
        let mut eq = self.stored_eq();
        if let Some(b) = eq.bands.get_mut(i) {
            *b = db.round().clamp(-12.0, 12.0);
        }
        self.save_eq(eq);
    }

    /// A preset chip.
    pub(super) fn eq_preset(&mut self, i: usize) {
        let bands = EQ_PRESETS.get(i).map_or([0.0; 10], |p| p.1);
        self.save_eq(EqSettings { bands, ..Default::default() });
    }

    /// "Reset audio settings": the EQ goes flat too.
    pub(super) fn eq_reset(&mut self) {
        self.save_eq(EqSettings::default());
    }
}
