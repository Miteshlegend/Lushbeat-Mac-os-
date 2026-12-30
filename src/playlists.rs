//! Playlists the user makes inside Lushbeat. They can hold songs from the library and songs found
//! online, and are kept in `playlists.tsv` in the Lushbeat config folder.
use crate::yt::YtTrack;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A file from the library.
    Local(PathBuf),
    /// A song found online.
    Yt(YtTrack),
}

impl Item {
    fn same(&self, other: &Item) -> bool {
        match (self, other) {
            (Item::Local(a), Item::Local(b)) => a == b,
            (Item::Yt(a), Item::Yt(b)) => a.id == b.id,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    pub name: String,
    pub items: Vec<Item>,
}

impl Playlist {
    /// Adds a song at the end. A song that is already in the playlist is not added twice.
    pub fn add(&mut self, item: Item) -> bool {
        if self.items.iter().any(|i| i.same(&item)) {
            return false;
        }
        self.items.push(item);
        true
    }
}

/// A playlist name as it is stored: trimmed, one line, at most 60 characters.
pub fn clean_name(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ").trim().chars().take(60).collect()
}

pub fn parse(text: &str) -> Vec<Playlist> {
    let mut out: Vec<Playlist> = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        match (f[0], out.last_mut()) {
            ("P", _) if f.len() >= 2 => out.push(Playlist { name: f[1].to_string(), items: Vec::new() }),
            ("L", Some(p)) if f.len() >= 2 => p.items.push(Item::Local(PathBuf::from(f[1]))),
            ("Y", Some(p)) if f.len() >= 7 => p.items.push(Item::Yt(YtTrack {
                id: f[1].into(),
                title: f[2].into(),
                artist: f[3].into(),
                album: f[4].into(),
                dur: f[5].parse().unwrap_or(0.0),
                art_url: f[6].into(),
            })),
            _ => {}
        }
    }
    out
}

pub fn serialize(v: &[Playlist]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut o = String::new();
    for p in v {
        o.push_str(&format!("P\t{}\n", clean(&p.name)));
        for i in &p.items {
            match i {
                Item::Local(path) => o.push_str(&format!("L\t{}\n", path.display())),
                Item::Yt(t) => o.push_str(&format!("Y\t{}\t{}\t{}\t{}\t{}\t{}\n", clean(&t.id), clean(&t.title), clean(&t.artist), clean(&t.album), t.dur, clean(&t.art_url))),
            }
        }
    }
    o
}

fn path() -> Option<PathBuf> {
    Some(crate::settings::config_dir()?.join("playlists.tsv"))
}

pub fn load() -> Vec<Playlist> {
    path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(v: &[Playlist]) {
    if let Some(p) = path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, serialize(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Item {
        Item::Yt(YtTrack { id: id.into(), title: "Neon Skyline".into(), artist: "Aurora Vale".into(), album: "Night Drive".into(), dur: 201.0, art_url: "https://example.com/a.jpg".into() })
    }

    #[test]
    fn playlists_survive_saving_and_loading() {
        let v = vec![
            Playlist { name: "Road trip".into(), items: vec![Item::Local(PathBuf::from("/music/a.flac")), song("abc")] },
            Playlist { name: "Empty one".into(), items: vec![] },
        ];
        assert_eq!(parse(&serialize(&v)), v);
    }

    #[test]
    fn a_song_is_added_once() {
        let mut p = Playlist { name: "Gym".into(), items: vec![] };
        assert!(p.add(song("abc")));
        assert!(!p.add(song("abc")));
        assert!(p.add(song("xyz")));
        assert!(p.add(Item::Local(PathBuf::from("/music/a.flac"))));
        assert!(!p.add(Item::Local(PathBuf::from("/music/a.flac"))));
        assert_eq!(p.items.len(), 3);
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(clean_name("  Late\tnight  "), "Late night");
        assert_eq!(clean_name("   "), "");
    }
}
