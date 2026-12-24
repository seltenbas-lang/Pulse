//! A playlist's page, as in Spotify: its cover (a picture of your own, or the first song's), its
//! name (tap to rename), how many songs and how long, Play / Shuffle, and a menu with Rename,
//! Change cover, Remove cover and Delete playlist; a description under the name; songs dragged
//! into a new order by their handle, and the playlists themselves dragged on Home.

use super::*;

impl App {
    fn playlist_at(&self, id: &str) -> Option<usize> {
        self.store
            .list(PLAYLISTS)
            .iter()
            .position(|p| js::str_or_empty(p.get("id")) == id)
    }

    fn open_id(&self) -> Option<String> {
        let p = self.store.list(PLAYLISTS).get(self.playlist?).cloned()?;
        Some(js::str_or_empty(p.get("id")))
    }

    /// The header: name, "12 songs, 47 min" and the cover.
    pub(super) fn refresh_playlist_header(&mut self, p: &Value) {
        let tracks = js::list(p.get("tracks"));
        let secs: f64 = tracks.iter().map(|t| js::num_or_zero(t.get("duration"))).sum();
        let mut sub = plural(tracks.len(), "song");
        if secs >= 1.0 {
            sub = format!("{sub}, {}", total_time(secs));
        }
        self.ui.set_playlist_sub(sub.into());
        self.ui.set_playlist_desc(js::str_or_empty(p.get("description")).into());
        let art = self.playlist_art(p);
        self.ui.set_playlist_art(art);
    }

    /// Play from the top, or shuffled (turns shuffle on, starts at a random song).
    pub(super) fn playlist_play(&mut self, shuffle: bool) {
        let Some(p) = self.playlist.and_then(|i| self.store.list(PLAYLISTS).get(i).cloned()) else {
            return;
        };
        let tracks = js::list(p.get("tracks")).to_vec();
        if tracks.is_empty() {
            return;
        }
        let start = if shuffle {
            if !self.shuffle {
                self.shuffle = true;
                self.store.set("pulse_shuffle", "1");
                self.ui.set_shuffle(true);
            }
            (now_ms() as usize) % tracks.len()
        } else {
            0
        };
        self.play_list(tracks, start);
    }

    pub(super) fn open_playlist_menu(&mut self) {
        let Some(i) = self.playlist else { return };
        let Some(p) = self.store.list(PLAYLISTS).get(i).cloned() else { return };
        let described = !js::str_or_empty(p.get("description")).is_empty();
        let mut items: Vec<SharedString> = vec![
            "Play".into(),
            "Rename".into(),
            if described { "Edit description" } else { "Add description" }.into(),
            "Change cover".into(),
        ];
        if !js::str_or_empty(p.get("cover")).is_empty() {
            items.push("Remove cover".into());
        }
        items.push("Delete playlist".into());
        self.ui.set_menu_title(js::str_or_empty(p.get("name")).into());
        self.ui.set_menu_items(ModelRc::new(VecModel::from(items)));
        self.menu = Some(Menu::Playlist { id: js::str_or_empty(p.get("id")) });
        self.ui.set_menu_open(true);
    }

    pub(super) fn playlist_menu_action(&mut self, id: String, label: &str) {
        match label {
            "Play" => {
                let tracks = self
                    .playlist_at(&id)
                    .map(|i| js::list(self.store.list(PLAYLISTS)[i].get("tracks")).to_vec())
                    .unwrap_or_default();
                self.play_list(tracks, 0);
            }
            "Rename" => self.ask_rename_playlist(id),
            "Add description" | "Edit description" => self.ask_describe_playlist(id),
            "Change cover" => self.choose_playlist_cover(id),
            "Remove cover" => self.set_playlist_cover(&id, None),
            "Delete playlist" => {
                let name = self
                    .playlist_at(&id)
                    .map(|i| js::str_or_empty(self.store.list(PLAYLISTS)[i].get("name")))
                    .unwrap_or_default();
                self.ask(
                    &format!("Delete \"{name}\"?"),
                    "The playlist goes away. The songs stay in your library.",
                    "Delete",
                    "Cancel",
                    updates::Ask::DeletePlaylist(id),
                );
            }
            _ => {}
        }
    }

    /// The name on the page: tap it to rename.
    pub(super) fn ask_rename_playlist_open(&mut self) {
        if let Some(id) = self.open_id() {
            self.ask_rename_playlist(id);
        }
    }

    fn ask_rename_playlist(&mut self, id: String) {
        let Some(i) = self.playlist_at(&id) else { return };
        let name = js::str_or_empty(self.store.list(PLAYLISTS)[i].get("name"));
        self.ask("Rename playlist", "", "Save", "Cancel", updates::Ask::RenamePlaylist(id));
        self.ui.set_ask_input(name.into());
        self.ui.set_ask_placeholder("Name".into());
        self.ui.set_ask_input_shown(true);
    }

    /// The description on the page: tap it to edit.
    pub(super) fn ask_describe_playlist_open(&mut self) {
        if let Some(id) = self.open_id() {
            self.ask_describe_playlist(id);
        }
    }

    fn ask_describe_playlist(&mut self, id: String) {
        let Some(i) = self.playlist_at(&id) else { return };
        let text = js::str_or_empty(self.store.list(PLAYLISTS)[i].get("description"));
        self.ask("Description", "", "Save", "Cancel", updates::Ask::DescribePlaylist(id));
        self.ui.set_ask_input(text.into());
        self.ui.set_ask_placeholder("Say what this playlist is about".into());
        self.ui.set_ask_input_shown(true);
    }

    /// An empty description removes it.
    pub(super) fn describe_playlist(&mut self, id: &str, text: &str) {
        let text: String = text.trim().chars().take(300).collect();
        let Some(i) = self.playlist_at(id) else { return };
        let mut pls = self.store.list(PLAYLISTS);
        if text.is_empty() {
            if let Some(o) = pls[i].as_object_mut() {
                o.remove("description");
            }
        } else {
            pls[i]["description"] = json!(text);
        }
        self.save_playlists(pls);
    }

    /// A song dragged by its handle on the open playlist's page.
    pub(super) fn move_playlist_song(&mut self, from: usize, to: usize) {
        let Some(i) = self.playlist else { return };
        let mut pls = self.store.list(PLAYLISTS);
        let Some(tracks) = pls.get_mut(i).and_then(|p| p["tracks"].as_array_mut()) else { return };
        if move_item(tracks, from, to) {
            self.save_playlists(pls);
        }
    }

    /// A playlist card dragged on Home: the order everywhere (Home, the sidebar, "+" menus).
    pub(super) fn move_playlist(&mut self, from: usize, to: usize) {
        let mut pls = self.store.list(PLAYLISTS);
        let open = self.playlist.and_then(|i| pls.get(i)).map(|p| js::str_or_empty(p.get("id")));
        if move_item(&mut pls, from, to) {
            self.save_playlists(pls);
            self.playlist = open.and_then(|id| self.playlist_at(&id));
        }
    }

    pub(super) fn rename_playlist(&mut self, id: &str, name: &str) {
        let name: String = name.trim().chars().take(100).collect();
        let Some(i) = self.playlist_at(id) else { return };
        if name.is_empty() {
            self.toast("A playlist needs a name");
            return;
        }
        let mut pls = self.store.list(PLAYLISTS);
        pls[i]["name"] = json!(name);
        self.save_playlists(pls);
    }

    pub(super) fn delete_playlist(&mut self, id: &str) {
        let Some(i) = self.playlist_at(id) else { return };
        let mut pls = self.store.list(PLAYLISTS);
        let gone = pls.remove(i);
        remove_cover_file(&gone);
        match self.playlist {
            Some(open) if open == i => {
                self.playlist = None;
                self.nav(0);
            }
            Some(open) if open > i => self.playlist = Some(open - 1),
            _ => {}
        }
        self.save_playlists(pls);
        self.toast(&format!("Deleted {}", js::str_or_empty(gone.get("name"))));
    }

    /// Change cover: the picture is kept in the app's folder (covers/<id>-<time>.img; a new name
    /// each time, so the old picture isn't shown from memory).
    fn choose_playlist_cover(&mut self, id: String) {
        (self.platform.pick_image)(Box::new(move |bytes| {
            later(move |a| {
                if image::guess_format(&bytes).is_err() {
                    a.toast("That file isn't a picture Pulse can show");
                    return;
                }
                let dir = a.platform.data_dir.join("covers");
                let path = dir.join(format!("{}-{}.img", file_safe(&id), now_ms() as u64));
                if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &bytes)) {
                    a.toast(&format!("Couldn't keep the picture: {e}"));
                    return;
                }
                a.set_playlist_cover(&id, Some(format!("file://{}", path.display())));
            });
        }));
    }

    fn set_playlist_cover(&mut self, id: &str, cover: Option<String>) {
        let Some(i) = self.playlist_at(id) else { return };
        let mut pls = self.store.list(PLAYLISTS);
        remove_cover_file(&pls[i]);
        match cover {
            Some(c) => pls[i]["cover"] = json!(c),
            None => {
                if let Some(o) = pls[i].as_object_mut() {
                    o.remove("cover");
                }
            }
        }
        self.save_playlists(pls);
    }

    pub(super) fn save_playlists(&mut self, pls: Vec<Value>) {
        self.store.set_json(PLAYLISTS, &Value::Array(pls));
        self.persist();
        self.refresh_all();
    }
}

/// A playlist's own picture, if it has one and the file is here (a backup from another device
/// carries the path but not the file: then the first song's cover is shown).
pub(super) fn own_cover(p: &Value) -> Option<String> {
    let c = js::str_or_empty(p.get("cover"));
    let path = c.strip_prefix("file://")?;
    std::path::Path::new(path).exists().then_some(c)
}

fn remove_cover_file(p: &Value) {
    if let Some(c) = own_cover(p) {
        let _ = std::fs::remove_file(c.trim_start_matches("file://"));
    }
}

/// Moves `from` to `to`; false if either is out of range or they're the same.
fn move_item(v: &mut Vec<Value>, from: usize, to: usize) -> bool {
    if from == to || from >= v.len() || to >= v.len() {
        return false;
    }
    let x = v.remove(from);
    v.insert(to, x);
    true
}

fn file_safe(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// Spotify's playlist length: "47 min 30 sec", "1 hr 23 min".
pub(super) fn total_time(secs: f64) -> String {
    let s = secs.round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h} hr {m} min")
    } else if m > 0 && s > 0 {
        format!("{m} min {s} sec")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{s} sec")
    }
}

#[cfg(test)]
mod tests {
    use super::{move_item, total_time};
    use serde_json::json;

    #[test]
    fn moves() {
        let mut v = vec![json!(0), json!(1), json!(2), json!(3)];
        assert!(move_item(&mut v, 0, 2));
        assert_eq!(v, vec![json!(1), json!(2), json!(0), json!(3)]);
        assert!(move_item(&mut v, 3, 0));
        assert_eq!(v, vec![json!(3), json!(1), json!(2), json!(0)]);
        assert!(!move_item(&mut v, 1, 1));
        assert!(!move_item(&mut v, 1, 4));
    }

    #[test]
    fn playlist_length() {
        assert_eq!(total_time(45.0), "45 sec");
        assert_eq!(total_time(1800.0), "30 min");
        assert_eq!(total_time(47.0 * 60.0 + 30.4), "47 min 30 sec");
        assert_eq!(total_time(83.0 * 60.0 + 59.0), "1 hr 23 min");
    }
}
