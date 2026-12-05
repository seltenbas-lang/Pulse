//! Importing a Spotify playlist or album (a link pasted into the search bar, or Settings >
//! Integrations > Import playlists from Spotify): its songs are read from Spotify's public page,
//! each is found on YouTube Music, and the ones found become a Pulse playlist of the same name.

use super::*;
use pulse_net::spotify;

/// Songs looked up at the same time.
const AT_ONCE: usize = 4;

impl App {
    /// `q` is a Spotify playlist or album link: imports it and returns true.
    pub(super) fn try_spotify_import(&mut self, q: &str) -> bool {
        let Some((kind, id)) = spotify::link(q) else { return false };
        self.ui.invoke_drop_focus();
        self.ui.set_page(6);
        self.results.clear();
        self.refresh_lists();
        self.ui.set_status("Reading the Spotify playlist…".into());
        let net = self.net.clone();
        self.rt.spawn(async move {
            let (name, songs) = match spotify::songs(&net, kind, &id).await {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("Couldn't read the Spotify playlist: {e}");
                    later(move |a| a.ui.set_status(msg.into()));
                    return;
                }
            };
            let total = songs.len();
            if total == 0 {
                later(|a| a.ui.set_status("That Spotify playlist is empty".into()));
                return;
            }
            // look the songs up a few at a time, keeping Spotify's order
            let mut found: Vec<Option<Value>> = vec![None; total];
            let mut done = 0;
            for (chunk_no, chunk) in songs.chunks(AT_ONCE).enumerate() {
                let mut set = tokio::task::JoinSet::new();
                for (k, song) in chunk.iter().enumerate() {
                    let (net, song, i) = (net.clone(), song.clone(), chunk_no * AT_ONCE + k);
                    set.spawn(async move { (i, spotify::find(&net, &song).await) });
                }
                while let Some(Ok((i, hit))) = set.join_next().await {
                    found[i] = hit.map(|e| entry_track(&e, "ytmusic"));
                    done += 1;
                }
                let msg = format!("Finding the songs on YouTube Music… {done} of {total}");
                later(move |a| {
                    if a.ui.get_page() == 6 {
                        a.ui.set_status(msg.clone().into());
                    }
                });
            }
            let tracks: Vec<Value> = found.into_iter().flatten().collect();
            later(move |a| a.finish_spotify_import(&name, tracks, total));
        });
        true
    }

    fn finish_spotify_import(&mut self, name: &str, tracks: Vec<Value>, total: usize) {
        if tracks.is_empty() {
            self.ui.set_status("None of the songs were found on YouTube Music".into());
            return;
        }
        let n = tracks.len();
        let mut pls = self.store.list(PLAYLISTS);
        let id = pulse_core::backup::new_playlist_id(now_ms() as u64, self.seed);
        pls.push(json!({ "id": id, "name": name, "tracks": tracks, "createdAt": now_ms() }));
        self.store.set_json(PLAYLISTS, &Value::Array(pls.clone()));
        self.persist();
        self.ui.set_status(SharedString::new());
        self.refresh_all();
        self.open_playlist(pls.len() - 1);
        self.toast(&if n == total {
            format!("Imported \"{name}\": {}", plural(n, "song"))
        } else {
            format!("Imported \"{name}\": {n} of {total} songs (the others weren't found)")
        });
    }
}
