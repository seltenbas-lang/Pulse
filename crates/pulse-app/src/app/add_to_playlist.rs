//! "+" on a song: the Add to playlist sheet. The song at the top, New playlist, then every
//! playlist with its cover and a tick when the song is in it; a tap adds or takes it out, and the
//! sheet stays open for more. A search field filters long lists.

use super::*;
use crate::AddRow;

impl App {
    pub(super) fn open_add_menu(&mut self, list: i32, i: usize) {
        let Some(track) = self.list(list).get(i).cloned() else {
            return;
        };
        self.ui.set_add_title(js::str_or_empty(track.get("title")).into());
        self.ui.set_add_artist(js::str_or_empty(track.get("artist")).into());
        let art = self.art(&js::str_or_empty(track.get("thumbnail")));
        self.ui.set_add_art(art);
        self.adding = Some(track);
        self.ui.set_add_filter(SharedString::new());
        self.refresh_add_rows();
        self.ui.set_add_open(true);
    }

    /// The rows for the filter typed (by name, ignoring case and accents).
    pub(super) fn refresh_add_rows(&mut self) {
        let Some(track) = self.adding.clone() else { return };
        let id = canonical_id(&track);
        let q = search_text::normalize_search(&self.ui.get_add_filter());
        let pls = self.store.list(PLAYLISTS);
        self.add_view = (0..pls.len())
            .filter(|&i| q.is_empty() || search_text::normalize_search(&js::str_or_empty(pls[i].get("name"))).contains(&q))
            .collect();
        let rows: Vec<AddRow> = self
            .add_view
            .clone()
            .into_iter()
            .map(|i| {
                let p = &pls[i];
                let tracks = js::list(p.get("tracks"));
                AddRow {
                    title: js::str_or_empty(p.get("name")).into(),
                    subtitle: plural(tracks.len(), "song").into(),
                    art: self.playlist_art(p),
                    contains: tracks.iter().any(|t| canonical_id(t) == id),
                }
            })
            .collect();
        self.ui.set_add_rows(ModelRc::new(VecModel::from(rows)));
        self.ui.set_add_count(pls.len() as i32);
    }

    /// A playlist row: adds the song, or takes it out if it's already there.
    pub(super) fn add_toggle(&mut self, row: usize) {
        let (Some(track), Some(&i)) = (self.adding.clone(), self.add_view.get(row)) else { return };
        let id = canonical_id(&track);
        let mut pls = self.store.list(PLAYLISTS);
        let Some(p) = pls.get_mut(i) else { return };
        let name = js::str_or_empty(p.get("name"));
        let msg = match p["tracks"].as_array_mut() {
            Some(list) if list.iter().any(|t| canonical_id(t) == id) => {
                list.retain(|t| canonical_id(t) != id);
                format!("Removed from {name}")
            }
            Some(list) => {
                list.push(track);
                format!("Added to {name}")
            }
            None => {
                p["tracks"] = json!([track]);
                format!("Added to {name}")
            }
        };
        self.save_playlists(pls);
        self.refresh_add_rows();
        self.toast(&msg);
    }

    /// New playlist with the song in it; the sheet stays open, the new playlist ticked.
    pub(super) fn add_to_new(&mut self) {
        let Some(track) = self.adding.clone() else { return };
        self.new_playlist(Some(track));
        self.ui.set_add_filter(SharedString::new());
        self.refresh_add_rows();
        self.toast("Added to a new playlist");
    }
}
