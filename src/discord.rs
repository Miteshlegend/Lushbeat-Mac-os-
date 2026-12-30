//! Discord Rich Presence over the local Discord IPC pipe (no extra crates).
//! Shows "Listening to <song>" with a progress bar while something plays.
use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, PartialEq, Debug)]
pub struct Activity {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub dur: f32,
    pub pos: f32,
    pub playing: bool,
}

pub enum Msg {
    Set(Option<Activity>),
    Config(String), // application id ("" = disabled)
}

/// Application ID baked into the build. Once you create the free Discord application and put its ID here,
/// nobody has to paste anything: the feature just works whenever Discord is running.
pub const DEFAULT_APP_ID: &str = "1584821617295491158";

pub static DETECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn effective_id(user: &str) -> String {
    if user.is_empty() { DEFAULT_APP_ID.to_string() } else { user.to_string() }
}

/// Background check for a running Discord (used for the status line in Settings).
pub fn start_detector() {
    std::thread::spawn(|| loop {
        DETECTED.store(connect().is_some(), std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(4));
    });
}

pub struct Rpc {
    tx: Sender<Msg>,
}

impl Rpc {
    pub fn start() -> Rpc {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || worker(rx));
        Rpc { tx }
    }
    pub fn set_id(&self, id: &str) {
        let _ = self.tx.send(Msg::Config(id.to_string()));
    }
    pub fn set(&self, a: Option<Activity>) {
        let _ = self.tx.send(Msg::Set(a));
    }
}

trait Pipe: Read + Write {}
impl<T: Read + Write> Pipe for T {}

fn connect() -> Option<Box<dyn Pipe>> {
    for n in 0..10 {
        #[cfg(windows)]
        {
            let p = format!(r"\\.\pipe\discord-ipc-{n}");
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(p) {
                return Some(Box::new(f));
            }
        }
        #[cfg(unix)]
        {
            let base = std::env::var("XDG_RUNTIME_DIR").or_else(|_| std::env::var("TMPDIR")).unwrap_or_else(|_| "/tmp".into());
            for dir in [base.clone(), format!("{base}/snap.discord"), format!("{base}/app/com.discordapp.Discord")] {
                if let Ok(s) = std::os::unix::net::UnixStream::connect(format!("{dir}/discord-ipc-{n}")) {
                    return Some(Box::new(s));
                }
            }
        }
    }
    None
}

fn frame(op: u32, json: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + json.len());
    v.extend_from_slice(&op.to_le_bytes());
    v.extend_from_slice(&(json.len() as u32).to_le_bytes());
    v.extend_from_slice(json.as_bytes());
    v
}

fn read_frame(p: &mut dyn Pipe) -> Option<(u32, String)> {
    let mut h = [0u8; 8];
    p.read_exact(&mut h).ok()?;
    let op = u32::from_le_bytes(h[0..4].try_into().ok()?);
    let len = u32::from_le_bytes(h[4..8].try_into().ok()?) as usize;
    if len > 1 << 20 {
        return None;
    }
    let mut b = vec![0u8; len];
    p.read_exact(&mut b).ok()?;
    Some((op, String::from_utf8_lossy(&b).into_owned()))
}

fn clip(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.chars().count() < 2 { format!("{t}  ") } else { t } // Discord needs at least 2 characters
}

pub fn payload(a: Option<&Activity>, pid: u32, nonce: u64) -> String {
    let act = match a {
        Some(a) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
            let mut o = serde_json::json!({
                "type": 2,
                "details": clip(&a.title, 120),
                "state": clip(&if a.artist.is_empty() { "Unknown artist".to_string() } else { a.artist.clone() }, 120),
                "assets": { "large_text": clip(&if a.album.is_empty() { a.title.clone() } else { a.album.clone() }, 120) },
            });
            if a.art_url.starts_with("http") {
                o["assets"]["large_image"] = serde_json::Value::String(a.art_url.clone());
            }
            if a.playing && a.dur > 1.0 {
                let start = now - a.pos as i64;
                o["timestamps"] = serde_json::json!({ "start": start, "end": start + a.dur as i64 });
            }
            if !a.playing {
                o["state"] = serde_json::Value::String(clip(&format!("Paused · {}", a.artist), 120));
            }
            o
        }
        None => serde_json::Value::Null,
    };
    serde_json::json!({ "cmd": "SET_ACTIVITY", "args": { "pid": pid, "activity": act }, "nonce": nonce.to_string() }).to_string()
}

fn pct(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Picks the cover URL out of an iTunes Search response when the result really is the same song.
pub fn pick_itunes_art(v: &serde_json::Value, title: &str, artist: &str) -> Option<String> {
    let lo = |x: &str| x.to_lowercase();
    let (t, a) = (lo(title), lo(artist.split(&[',', '&'][..]).next().unwrap_or("").trim()));
    for r in v.get("results")?.as_array()? {
        let rt = lo(r.get("trackName").and_then(|x| x.as_str()).unwrap_or(""));
        let ra = lo(r.get("artistName").and_then(|x| x.as_str()).unwrap_or(""));
        if (rt.contains(&t) || t.contains(&rt)) && !rt.is_empty() && (a.is_empty() || ra.contains(&a) || a.contains(&ra)) {
            let u = r.get("artworkUrl100")?.as_str()?;
            return Some(u.replace("100x100bb", "600x600bb"));
        }
    }
    None
}

/// Finds a cover for songs that have none (your own files) so Discord can show it instead of the app logo.
fn lookup_cover(title: &str, artist: &str) -> String {
    let q = pct(&format!("{title} {artist}"));
    let url = format!("https://itunes.apple.com/search?term={q}&entity=song&limit=5");
    let ag = ureq::AgentBuilder::new().timeout(Duration::from_secs(4)).build();
    let Ok(resp) = ag.get(&url).call() else { return String::new() };
    let Ok(txt) = resp.into_string() else { return String::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else { return String::new() };
    pick_itunes_art(&v, title, artist).unwrap_or_default()
}

fn worker(rx: Receiver<Msg>) {
    let mut covers: std::collections::HashMap<(String, String), String> = Default::default();
    let mut id = String::new();
    let mut want: Option<Activity> = None;
    let mut sent: Option<Option<Activity>> = None;
    let mut pipe: Option<Box<dyn Pipe>> = None;
    let mut nonce = 0u64;
    let mut last_try = std::time::Instant::now() - Duration::from_secs(60);
    loop {
        match rx.recv_timeout(Duration::from_millis(1500)) {
            Ok(Msg::Config(i)) => {
                if i != id {
                    id = i;
                    pipe = None;
                    sent = None;
                }
            }
            Ok(Msg::Set(a)) => want = a,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Set(a) => want = a,
                Msg::Config(i) => {
                    if i != id {
                        id = i;
                        pipe = None;
                        sent = None;
                    }
                }
            }
        }
        if id.is_empty() {
            if let Some(p) = pipe.as_mut() {
                nonce += 1;
                let _ = p.write_all(&frame(1, &payload(None, std::process::id(), nonce)));
            }
            pipe = None;
            continue;
        }
        if pipe.is_none() && last_try.elapsed() > Duration::from_secs(5) {
            last_try = std::time::Instant::now();
            if let Some(mut p) = connect() {
                let hs = serde_json::json!({ "v": 1, "client_id": id }).to_string();
                if p.write_all(&frame(0, &hs)).is_ok() && read_frame(p.as_mut()).is_some() {
                    pipe = Some(p);
                    sent = None;
                }
            }
        }
        let Some(p) = pipe.as_mut() else { continue };
        if sent.as_ref() == Some(&want) {
            continue;
        }
        // a seek / resume moves the progress bar; ignore sub-3s position drift to stay inside Discord's rate limit
        if let (Some(Some(s)), Some(w)) = (sent.as_ref(), want.as_ref()) {
            if s.title == w.title && s.artist == w.artist && s.playing == w.playing && (s.pos - w.pos).abs() < 3.0 && w.playing == false {
                continue;
            }
        }
        if let Some(w) = want.as_mut() {
            if !w.art_url.starts_with("http") {
                let key = (w.title.clone(), w.artist.clone());
                let c = covers.entry(key).or_insert_with(|| lookup_cover(&w.title, &w.artist)).clone();
                w.art_url = c;
            }
        }
        let Some(p) = pipe.as_mut() else { continue };
        nonce += 1;
        let ok = p.write_all(&frame(1, &payload(want.as_ref(), std::process::id(), nonce))).is_ok() && read_frame(p.as_mut()).is_some();
        if ok {
            sent = Some(want.clone());
        } else {
            pipe = None;
        }
    }
}

/// Reads text from the Windows clipboard (used to paste the Discord application id).
pub fn clipboard_text() -> Option<String> {
    #[cfg(windows)]
    unsafe {
        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(h: isize) -> i32;
            fn CloseClipboard() -> i32;
            fn GetClipboardData(f: u32) -> isize;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalLock(h: isize) -> *const u16;
            fn GlobalUnlock(h: isize) -> i32;
        }
        if OpenClipboard(0) == 0 {
            return None;
        }
        let h = GetClipboardData(13); // CF_UNICODETEXT
        let mut out = None;
        if h != 0 {
            let p = GlobalLock(h);
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        return out;
    }
    #[cfg(target_os = "macos")]
    return std::process::Command::new("pbpaste").output().ok().and_then(|o| String::from_utf8(o.stdout).ok());
    #[allow(unreachable_code)]
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn itunes_cover_matching() {
        let v = serde_json::json!({"results":[
            {"trackName":"Other","artistName":"Someone","artworkUrl100":"https://a/100x100bb.jpg"},
            {"trackName":"Nadaaniyan","artistName":"Akshath","artworkUrl100":"https://a/b/100x100bb.jpg"}]});
        assert_eq!(pick_itunes_art(&v, "nadaaniyan", "Akshath").unwrap(), "https://a/b/600x600bb.jpg");
        assert!(pick_itunes_art(&v, "Missing", "Akshath").is_none());
    }
    #[test]
    fn builds_listening_activity() {
        let a = Activity { title: "Song".into(), artist: "Me".into(), album: "LP".into(), art_url: "https://x/y.jpg".into(), dur: 200.0, pos: 20.0, playing: true };
        let v: serde_json::Value = serde_json::from_str(&payload(Some(&a), 1, 7)).unwrap();
        assert_eq!(v["args"]["activity"]["type"], 2);
        assert_eq!(v["args"]["activity"]["details"], "Song");
        assert_eq!(v["args"]["activity"]["assets"]["large_image"], "https://x/y.jpg");
        let s = v["args"]["activity"]["timestamps"]["start"].as_i64().unwrap();
        let e = v["args"]["activity"]["timestamps"]["end"].as_i64().unwrap();
        assert_eq!(e - s, 200);
        let n: serde_json::Value = serde_json::from_str(&payload(None, 1, 8)).unwrap();
        assert!(n["args"]["activity"].is_null());
    }
    #[test]
    fn frame_layout() {
        let f = frame(1, "{}");
        assert_eq!(&f[0..4], &1u32.to_le_bytes());
        assert_eq!(&f[4..8], &2u32.to_le_bytes());
        assert_eq!(&f[8..], b"{}");
    }
}
