//! Spotify playlists and albums, read from Spotify's public embed page (what a website shows when
//! it embeds a playlist): its name and, for each song, the title, the artists and the length. No
//! Spotify account or sign-in is needed, but only public playlists can be read, and the embed page
//! lists at most the first 100 songs. Pulse then finds each song on YouTube Music.

use crate::http::Net;
use serde_json::Value;

/// A song as Spotify lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub title: String,
    /// "Artist, Other artist"
    pub artist: String,
    /// seconds (0 when unknown)
    pub duration: f64,
}

/// A Spotify link or URI -> ("playlist" | "album", id), e.g.
/// `https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=…`,
/// `https://open.spotify.com/intl-nl/album/…`, `spotify:playlist:…`.
pub fn link(s: &str) -> Option<(&'static str, String)> {
    let s = s.trim();
    let rest = if let Some(r) = s.strip_prefix("spotify:") {
        r.replace(':', "/")
    } else {
        let i = s.find("open.spotify.com/")? + "open.spotify.com/".len();
        s[i..].to_string()
    };
    let mut parts = rest.split('/').filter(|p| !p.is_empty() && !p.starts_with("intl-") && *p != "embed");
    let kind = match parts.next()? {
        "playlist" => "playlist",
        "album" => "album",
        _ => return None,
    };
    let id: String = parts.next()?.chars().take_while(char::is_ascii_alphanumeric).collect();
    (!id.is_empty()).then_some((kind, id))
}

/// The name and the songs of a public playlist or album.
pub async fn songs(net: &Net, kind: &str, id: &str) -> crate::Result<(String, Vec<Song>)> {
    let html = net
        .text(&format!("https://open.spotify.com/embed/{kind}/{id}"), crate::http::DESKTOP_UA)
        .await?;
    parse(&html).ok_or_else(|| "Spotify didn't show this playlist (is it public?)".into())
}

/// The song on YouTube Music: of the first results for "title artist", the one whose length is
/// closest to Spotify's (within 10 s), else the first. None when nothing is found.
pub async fn find(net: &Net, song: &Song) -> Option<crate::Entry> {
    let q = format!("{} {}", search_title(&song.title), song.artist.replace(',', ""));
    let hits = crate::youtube::music_search(net, q.trim(), 5).await.ok()?;
    if song.duration > 0.0 {
        let near = hits
            .iter()
            .filter(|h| h.duration > 0.0 && (h.duration - song.duration).abs() <= 10.0)
            .min_by(|a, b| (a.duration - song.duration).abs().total_cmp(&(b.duration - song.duration).abs()));
        if let Some(h) = near {
            return Some(h.clone());
        }
    }
    hits.into_iter().next()
}

/// The title to search with: without Spotify's " - 2009 Remaster" style ending, which YouTube
/// Music's titles rarely have.
fn search_title(title: &str) -> &str {
    match title.rfind(" - ") {
        Some(i) if title[i..].to_lowercase().contains("remaster") => &title[..i],
        _ => title,
    }
}

/// Reads the embed page's data (its `__NEXT_DATA__` JSON).
pub fn parse(html: &str) -> Option<(String, Vec<Song>)> {
    let start = html.find(r#"<script id="__NEXT_DATA__" type="application/json">"#)?;
    let body = &html[start..];
    let body = &body[body.find('>')? + 1..];
    let body = &body[..body.find("</script>")?];
    let data: Value = serde_json::from_str(body).ok()?;
    let entity = &data["props"]["pageProps"]["state"]["data"]["entity"];
    let name = entity["name"].as_str().or(entity["title"].as_str()).unwrap_or("Spotify").to_string();
    let songs = entity["trackList"]
        .as_array()?
        .iter()
        .filter_map(|t| {
            let title = t["title"].as_str()?.trim().to_string();
            (!title.is_empty()).then(|| Song {
                title,
                // Spotify puts a no-break space after the commas
                artist: t["subtitle"].as_str().unwrap_or("").replace('\u{a0}', " ").trim().to_string(),
                duration: t["duration"].as_f64().unwrap_or(0.0) / 1000.0,
            })
        })
        .collect();
    Some((name, songs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert_eq!(link("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc"), Some(("playlist", "37i9dQZF1DXcBWIGoYBM5M".into())));
        assert_eq!(link("https://open.spotify.com/intl-nl/album/4aawyAB9vmqN3uQ7FjRGTy"), Some(("album", "4aawyAB9vmqN3uQ7FjRGTy".into())));
        assert_eq!(link("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"), Some(("playlist", "37i9dQZF1DXcBWIGoYBM5M".into())));
        assert_eq!(link("https://open.spotify.com/embed/playlist/abc123"), Some(("playlist", "abc123".into())));
        assert_eq!(link("https://open.spotify.com/track/3sK8wGT43QFpWrvNQsrQya"), None);
        assert_eq!(link("https://www.youtube.com/playlist?list=PL1"), None);
    }

    #[test]
    fn embed_page() {
        let html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"type":"playlist","name":"Road trip","trackList":[{"uri":"spotify:track:1","title":"DtMF","subtitle":"Bad Bunny","duration":237117},{"title":"Global Warming (feat. Sensato)","subtitle":"Pitbull, Sensato","duration":85400},{"title":"","subtitle":"x"}]}}}}}}</script></html>"#;
        let (name, songs) = parse(html).unwrap();
        assert_eq!(name, "Road trip");
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0], Song { title: "DtMF".into(), artist: "Bad Bunny".into(), duration: 237.117 });
        assert_eq!(songs[1].artist, "Pitbull, Sensato");
        assert!(parse("<html>nothing</html>").is_none());
        let nbsp = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"A","trackList":[{"title":"T","subtitle":"Pitbull,\u00a0Sensato"}]}}}}}}</script>"#;
        assert_eq!(parse(nbsp).unwrap().1[0].artist, "Pitbull, Sensato");
        assert_eq!(search_title("Hungry Like the Wolf - 2009 Remaster"), "Hungry Like the Wolf");
        assert_eq!(search_title("Bad - Live"), "Bad - Live");
    }
}
