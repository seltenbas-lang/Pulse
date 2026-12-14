//! Listening time: how long each song really played, day by day (pulse_listened:
//! {"days": {day number: {song id: seconds}}, "songs": {song id: the song}}). On repeat shows the
//! total and each song's time for the week / month / all time; Pulse Wrapped (Settings → About)
//! shows the year: time, top songs and top artists.

use super::*;

/// The Wrapped page's songs, for play / like / add / menu.
pub(super) const WRAPPED: i32 = 10;
const WRAPPED_PAGE: i32 = 9;
const DAY_MS: f64 = 86_400_000.0;

impl App {
    /// Every tick: counts the time the current song plays; saved every 30 s and when the song changes.
    pub(super) fn count_listening(&mut self) {
        let now = Instant::now();
        let id = self.current.as_ref().map(canonical_id).unwrap_or_default();
        if id != self.listen.2 {
            self.save_listening();
            self.listen.2 = id;
        }
        if self.p_is_playing() {
            // capped: a tick that comes late (app asleep) doesn't count the gap
            self.listen.1 += now.duration_since(self.listen.0).as_secs_f64().min(2.0);
        }
        self.listen.0 = now;
        // shortcut: up to 30 s of listening is lost if Pulse is closed; save on exit if that matters
        if self.listen.1 >= 30.0 {
            self.save_listening();
        }
    }

    fn save_listening(&mut self) {
        let secs = std::mem::take(&mut self.listen.1);
        let id = self.listen.2.clone();
        if id.is_empty() || secs < 1.0 {
            return;
        }
        let day = ((now_ms() / DAY_MS).floor() as u64).to_string();
        let mut all = self.store.json(LISTENED, json!({}));
        if !all.is_object() {
            all = json!({});
        }
        let before = all["days"][&day][&id].as_f64().unwrap_or(0.0);
        all["days"][&day][&id] = json!((before + secs).round());
        if let Some(t) = self.current.as_ref().filter(|t| canonical_id(t) == id) {
            all["songs"][&id] = t.clone();
        }
        self.store.set_json(LISTENED, &all);
        self.refresh_home();
    }

    /// Seconds per song (most first) and in all, for the days `from..=to`.
    fn listened(&self, from: f64, to: f64) -> (f64, Vec<(Value, f64)>) {
        let all = self.store.json(LISTENED, json!({}));
        let mut per: HashMap<String, f64> = HashMap::new();
        if let Some(days) = all["days"].as_object() {
            for (d, songs) in days {
                if !d.parse::<f64>().is_ok_and(|d| d >= from && d <= to) {
                    continue;
                }
                for (id, s) in songs.as_object().into_iter().flatten() {
                    *per.entry(id.clone()).or_default() += s.as_f64().unwrap_or(0.0);
                }
            }
        }
        let total = per.values().sum();
        let mut songs: Vec<(Value, f64)> = per
            .into_iter()
            .filter_map(|(id, s)| Some((all["songs"].get(&id)?.clone(), s)))
            .collect();
        songs.sort_by(|a, b| b.1.total_cmp(&a.1));
        (total, songs)
    }

    /// On repeat, once there is listening time: the most played songs of the period with their
    /// time, and the total ("You listened 3 hr 12 min").
    pub(super) fn refresh_listening(&mut self, window: f64) {
        let today = (now_ms() / DAY_MS).floor();
        let from = if window.is_finite() { today - (window / DAY_MS).round() + 1.0 } else { f64::NEG_INFINITY };
        let (total, songs) = self.listened(from, today);
        self.ui.set_on_repeat_time(if total >= 60.0 {
            format!("You listened {} in all", playlist_edit::total_time(total)).into()
        } else {
            SharedString::new()
        });
        if songs.is_empty() {
            return;
        }
        let top: Vec<(Value, f64)> = songs.into_iter().take(5).collect();
        self.on_repeat = top.iter().map(|(t, _)| t.clone()).collect();
        let rows = self.timed_rows(&top);
        self.ui.set_on_repeat(rows);
    }

    /// Rows whose artist line ends in the time listened: "Artist · 12 min 4 sec".
    fn timed_rows(&mut self, songs: &[(Value, f64)]) -> ModelRc<TrackRow> {
        let list: Vec<Value> = songs.iter().map(|(t, _)| t.clone()).collect();
        let rows = self.rows(&list);
        let rows: Vec<TrackRow> = rows
            .iter()
            .zip(songs)
            .map(|(mut r, (_, s))| {
                let time = playlist_edit::total_time(*s);
                r.artist = if r.artist.is_empty() { time.into() } else { format!("{} · {time}", r.artist).into() };
                r
            })
            .collect();
        ModelRc::new(VecModel::from(rows))
    }

    /// Settings → About → Pulse Wrapped: this year's listening.
    pub(super) fn open_wrapped(&mut self) {
        self.save_listening();
        let today = (now_ms() / DAY_MS).floor();
        let year = year_of_day(today as i64);
        let (total, songs) = self.listened(first_day_of(year) as f64, today);
        self.ui.set_wrapped_year(year.to_string().into());
        let minutes = (total / 60.0).round() as u64;
        self.ui.set_wrapped_total(format!("{} minutes", thousands(minutes)).into());
        self.ui.set_wrapped_sub(
            if songs.is_empty() {
                "Play some music: Pulse counts how long you listen, from now on.".to_string()
            } else {
                format!("{} across {}", playlist_edit::total_time(total), plural(songs.len(), "song"))
            }
            .into(),
        );
        // artists: everyone named on a song shares its time
        let mut artists: Vec<(String, f64, Value)> = Vec::new();
        for (t, s) in &songs {
            for name in js::str_or_empty(t.get("artist")).split([',', '&']).map(str::trim).filter(|n| !n.is_empty()) {
                match artists.iter_mut().find(|a| a.0.eq_ignore_ascii_case(name)) {
                    Some(a) => a.1 += s,
                    None => artists.push((name.to_string(), *s, t.clone())),
                }
            }
        }
        artists.sort_by(|a, b| b.1.total_cmp(&a.1));
        let tiles: Vec<Tile> = artists
            .into_iter()
            .take(5)
            .map(|(name, s, t)| Tile {
                title: name.into(),
                subtitle: playlist_edit::total_time(s).into(),
                art: self.art(&js::str_or_empty(t.get("thumbnail"))),
                kind: 1,
            })
            .collect();
        self.ui.set_wrapped_artists(ModelRc::new(VecModel::from(tiles)));
        let top: Vec<(Value, f64)> = songs.into_iter().take(10).collect();
        let art = top.first().map(|(t, _)| self.art(&js::str_or_empty(t.get("thumbnail")))).unwrap_or_default();
        self.ui.set_wrapped_art(art);
        self.wrapped = top.iter().map(|(t, _)| t.clone()).collect();
        let rows = self.timed_rows(&top);
        self.ui.set_wrapped_songs(rows);
        self.nav(WRAPPED_PAGE);
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The year of a day number (days since 1970-01-01), proleptic Gregorian (Howard Hinnant's
/// civil_from_days).
fn year_of_day(z: i64) -> i64 {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(m <= 2)
}

/// Day number of 1 January of `year`.
fn first_day_of(year: i64) -> i64 {
    let y = year - 1;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    // 1 January is day 306 of the March-based year before
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + 306;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        assert_eq!(year_of_day(0), 1970);
        assert_eq!(first_day_of(1970), 0);
        assert_eq!(first_day_of(2026), 20_454);
        assert_eq!(year_of_day(20_453), 2025);
        assert_eq!(year_of_day(20_454), 2026);
        assert_eq!(first_day_of(2024) + 366, first_day_of(2025));
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(12), "12");
    }
}
