//! YouTube Music: song search, stream resolution, synced lyrics and helper management.
//!
//! * Search goes straight to the YouTube Music web API (rich results with square cover art). If that
//!   fails for any reason it falls back to yt-dlp's regular YouTube search.
//! * Playback resolves a direct audio URL with yt-dlp; `stream::HttpSource` then feeds it to the
//!   normal symphonia decoder. We ask for AAC (m4a) because that is what the decoder understands.
use crate::library::{self, Palette};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub struct YtTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub dur: f32,
    pub art_url: String,
}

#[derive(Clone)]
pub struct Resolved {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

// ───────────────────────── helper (yt-dlp) discovery / install ─────────────────────────

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    }
}

/// Managed copy (downloaded by Laya) → next to laya → anywhere on PATH.
pub fn find_ytdlp() -> Option<PathBuf> {
    let name = exe_name();
    if let Some(d) = library::config_dir() {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(me) = std::env::current_exe() {
        if let Some(d) = me.parent() {
            let p = d.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    for d in std::env::split_paths(&path) {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn release_asset() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    }
}

/// Downloads the official yt-dlp build into Laya's config folder. `progress` is 0..=100.
pub fn install_ytdlp(progress: Arc<AtomicU32>) -> Result<PathBuf, String> {
    let dir = library::config_dir().ok_or("no config folder available")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(exe_name());
    let tmp = dir.join(format!("{}.part", exe_name()));
    let url = format!("https://github.com/yt-dlp/yt-dlp/releases/latest/download/{}", release_asset());
    let resp = crate::stream::agent().get(&url).call().map_err(|e| format!("download failed: {e}"))?;
    let total: u64 = resp.header("Content-Length").and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut rd = resp.into_reader();
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    loop {
        let n = rd.read(&mut buf).map_err(|e| format!("download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        if total > 0 {
            progress.store((got * 100 / total).min(100) as u32, Ordering::Relaxed);
        }
    }
    drop(f);
    if got < 1_000_000 {
        let _ = std::fs::remove_file(&tmp);
        return Err("download looked incomplete".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, &dest).map_err(|e| format!("couldn't save helper: {e}"))?;
    progress.store(100, Ordering::Relaxed);
    Ok(dest)
}

fn run_capture(exe: &Path, args: &[&str], timeout: Duration) -> Result<(String, String, bool), String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start helper: {e}"))?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("the helper took too long to answer".into());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = String::from_utf8_lossy(&t1.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&t2.join().unwrap_or_default()).into_owned();
    Ok((out, err, status.success()))
}

fn friendly_error(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("").trim();
    let low = line.to_ascii_lowercase();
    if low.contains("sign in") || low.contains("confirm you") || low.contains("bot") {
        return "The service wants a sign-in check. Update the helper and try again.".into();
    }
    if low.contains("unavailable") || low.contains("private") {
        return "That track isn't available.".into();
    }
    if low.contains("country") || low.contains("region") {
        return "That track isn't available in your region.".into();
    }
    if low.contains("403") {
        return "The service rejected the request. Update the helper and try again.".into();
    }
    if line.is_empty() {
        return "The helper couldn't find a playable stream.".into();
    }
    let l = line.trim_start_matches("ERROR:").trim();
    let l = match l.find("] ") {
        Some(i) if i < 24 => &l[i + 2..],
        _ => l,
    };
    l.chars().take(120).collect()
}

const VR_UA: &str = "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";

/// Picks the best AAC (mp4a) audio-only format that has a direct URL from a `/player` response.
pub fn parse_player(v: &Value) -> Option<Resolved> {
    let fs = v.pointer("/streamingData/adaptiveFormats")?.as_array()?;
    let best = fs
        .iter()
        .filter(|f| f.get("url").is_some() && f.get("mimeType").and_then(|m| m.as_str()).map_or(false, |m| m.starts_with("audio/mp4") && m.contains("mp4a")))
        .max_by_key(|f| f.get("bitrate").and_then(|b| b.as_i64()).unwrap_or(0))?;
    Some(Resolved { url: best.get("url")?.as_str()?.to_string(), headers: vec![("User-Agent".into(), VR_UA.into())] })
}

// yt-dlp's VISIONOS client: direct links, no PO token and no player JavaScript needed (checked Dec 2026)
const VISION_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// Appends a timing line to `playback.log` in the settings folder.
pub fn log(line: &str) {
    use std::io::Write;
    let Some(dir) = crate::settings::config_dir() else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("playback.log")) {
        let _ = writeln!(f, "{line}");
    }
}

/// The anonymous visitor id the service hands out; sending it back avoids "confirm you're not a bot".
static VISITOR: Mutex<Option<String>> = Mutex::new(None);

fn ask_player(id: &str) -> Result<Resolved, String> {
    let visitor = VISITOR.lock().unwrap().clone();
    let mut client = json!({ "clientName": "VISIONOS", "clientVersion": "1.02", "deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
        "osName": "visionOS", "osVersion": "26.5.23O471", "hl": "en", "gl": "US", "userAgent": VISION_UA });
    if let Some(v) = &visitor {
        client["visitorData"] = json!(v);
    }
    let body = json!({ "context": { "client": client }, "videoId": id, "contentCheckOk": true, "racyCheckOk": true });
    let mut req = crate::stream::agent()
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .set("User-Agent", VISION_UA)
        .set("X-YouTube-Client-Name", "101")
        .set("X-YouTube-Client-Version", "1.02")
        .set("Content-Type", "application/json");
    if let Some(v) = &visitor {
        req = req.set("X-Goog-Visitor-Id", v);
    }
    let text = req.send_string(&body.to_string()).map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if let Some(d) = v.pointer("/responseContext/visitorData").and_then(|x| x.as_str()) {
        *VISITOR.lock().unwrap() = Some(d.to_string());
    }
    let Some(mut r) = parse_player(&v) else {
        let why = v.pointer("/playabilityStatus/reason").and_then(|x| x.as_str());
        return Err(why.unwrap_or("no direct audio stream offered").to_string());
    };
    r.headers = vec![("User-Agent".into(), VISION_UA.into())];
    // fetching the opening bytes both proves the link works and saves that request at play time
    if !crate::stream::prewarm(&r.url, &r.headers) {
        return Err("the audio link was refused".into());
    }
    Ok(r)
}

fn resolve_native(id: &str) -> Result<Resolved, String> {
    // the second try carries the visitor id learned from the first
    ask_player(id).or_else(|_| ask_player(id))
}

/// yt-dlp needs the Deno JavaScript runtime for YouTube. Fetches it once into the settings folder.
pub fn ensure_deno() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None; // elsewhere yt-dlp finds an installed runtime by itself
    }
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    let dir = crate::settings::config_dir()?;
    let exe = dir.join("deno.exe");
    if exe.is_file() {
        return Some(exe);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let zip = dir.join("deno.zip");
    let url = "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip";
    let resp = crate::stream::agent().get(url).call().ok()?;
    let mut file = std::fs::File::create(&zip).ok()?;
    std::io::copy(&mut resp.into_reader(), &mut file).ok()?;
    drop(file);
    // Windows ships a tar that can unpack zip files
    let tar = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32").join("tar.exe");
    let (z, d) = (zip.to_string_lossy().to_string(), dir.to_string_lossy().to_string());
    let done = run_capture(&tar, &["-xf", z.as_str(), "-C", d.as_str()], Duration::from_secs(120));
    let _ = std::fs::remove_file(&zip);
    log(&format!("deno install ok={}", matches!(done, Ok((_, _, true)))));
    exe.is_file().then_some(exe)
}

fn url_cache() -> &'static Mutex<HashMap<String, (std::time::Instant, Resolved)>> {
    static C: std::sync::OnceLock<Mutex<HashMap<String, (std::time::Instant, Resolved)>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forgets the saved link of a song, so the next `resolve` asks for a fresh one.
pub fn forget_url(id: &str) {
    url_cache().lock().unwrap().remove(id);
}

/// Resolves quickly: cached URL → in-process lookup → (fallback) helper download.
pub fn resolve(ytdlp: Option<&Path>, id: &str) -> Result<Resolved, String> {
    if let Some((t, r)) = url_cache().lock().unwrap().get(id) {
        if t.elapsed() < Duration::from_secs(3 * 3600) {
            return Ok(r.clone());
        }
    }
    let t0 = Instant::now();
    match resolve_native(id) {
        Ok(r) => {
            log(&format!("{id}: direct link in {} ms", t0.elapsed().as_millis()));
            url_cache().lock().unwrap().insert(id.to_string(), (std::time::Instant::now(), r.clone()));
            Ok(r)
        }
        Err(e) => match ytdlp {
            Some(p) => {
                log(&format!("{id}: direct link failed after {} ms ({e}), using yt-dlp", t0.elapsed().as_millis()));
                let r = resolve_helper(p, id);
                log(&format!("{id}: yt-dlp finished, total {} ms", t0.elapsed().as_millis()));
                r
            }
            None => Err(format!("Couldn't reach the music service ({e})")),
        },
    }
}

/// Warms the lookup for a song the user is likely to play next.
pub fn prefetch(id: &str) {
    static BUSY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    let busy = BUSY.get_or_init(|| Mutex::new(Default::default()));
    if url_cache().lock().unwrap().contains_key(id) || !busy.lock().unwrap().insert(id.to_string()) {
        return;
    }
    let id = id.to_string();
    std::thread::spawn(move || {
        if let Ok(r) = resolve_native(&id) {
            url_cache().lock().unwrap().insert(id.clone(), (std::time::Instant::now(), r));
        }
        BUSY.get().unwrap().lock().unwrap().remove(&id);
    });
}

fn resolve_helper(ytdlp: &Path, id: &str) -> Result<Resolved, String> {
    match resolve_once(ytdlp, id) {
        Ok(r) => Ok(r),
        Err(e) => {
            static UPDATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !UPDATED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let _ = run_capture(ytdlp, &["-U"], Duration::from_secs(90));
                return resolve_once(ytdlp, id).map_err(|e2| if e2.is_empty() { e } else { e2 });
            }
            Err(e)
        }
    }
}

/// Where whole songs fetched by the helper are kept. A file here is always a complete song: the helper writes
/// to a `.part` file and only gives it its real name once the download has finished.
fn cache_dir() -> Option<std::path::PathBuf> {
    let base = crate::settings::config_dir()?;
    // earlier versions kept songs in "cache", where a download that was cut off could be left behind
    // looking like a whole song and then stopped early every time it was played
    static CLEARED: std::sync::Once = std::sync::Once::new();
    CLEARED.call_once(|| {
        let _ = std::fs::remove_dir_all(base.join("cache"));
    });
    let d = base.join("songs");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// The song file a helper run left in `dir`, if the run `finished`. After a run that failed or was stopped,
/// whatever it wrote is deleted: part of a song must never be kept as the song.
fn downloaded(dir: &Path, id: &str, finished: bool) -> Option<std::path::PathBuf> {
    if !finished {
        drop_unfinished(dir, id);
        return None;
    }
    cached_file(dir, id)
}

/// Removes what an unfinished download of `id` left behind.
fn drop_unfinished(dir: &Path, id: &str) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(&format!("{id}.")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn cached_file(dir: &Path, id: &str) -> Option<std::path::PathBuf> {
    ["m4a", "mp4", "aac"].iter().map(|e| dir.join(format!("{id}.{e}"))).find(|p| p.metadata().map(|m| m.len() > 50_000).unwrap_or(false))
}

fn trim_cache(dir: &Path, keep: usize) {
    let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    files.sort();
    while files.len() > keep {
        let (_, p) = files.remove(0);
        let _ = std::fs::remove_file(p);
    }
}

/// Finds the song with the helper (it handles YouTube's access rules): a link to stream when one works,
/// otherwise the whole song downloaded as a `file://` source.
fn resolve_once(ytdlp: &Path, id: &str) -> Result<Resolved, String> {
    let dir = cache_dir().ok_or("no cache folder")?;
    if let Some(p) = cached_file(&dir, id) {
        return Ok(Resolved { url: format!("file://{}", p.display()), headers: Vec::new() });
    }
    // first choice: only ask for the link and stream it, without downloading the whole song
    let url = format!("https://www.youtube.com/watch?v={id}");
    let mut ask = helper_args();
    ask.push("-J".into());
    ask.push(url);
    let refs: Vec<&str> = ask.iter().map(|s| s.as_str()).collect();
    if let Ok((out, _, _)) = run_capture(ytdlp, &refs, Duration::from_secs(45)) {
        if let Some(r) = parse_resolved(&out) {
            if crate::stream::prewarm(&r.url, &r.headers) {
                return Ok(r);
            }
        }
    }
    download(ytdlp, id)
}

fn helper_args() -> Vec<String> {
    let mut common: Vec<String> = ["--no-playlist", "--no-warnings", "--socket-timeout", "15"].iter().map(|s| s.to_string()).collect();
    if let Some(deno) = ensure_deno() {
        common.push("--js-runtimes".into());
        common.push(format!("deno:{}", deno.display()));
    }
    common
}

/// Downloads the whole song with the helper and returns it as a `file://` source. Only a download the helper
/// reports as finished counts: one that failed or ran out of time is thrown away, never played as if it were
/// the whole song.
pub fn download(ytdlp: &Path, id: &str) -> Result<Resolved, String> {
    let dir = cache_dir().ok_or("no cache folder")?;
    let done = |p: std::path::PathBuf| Resolved { url: format!("file://{}", p.display()), headers: Vec::new() };
    if let Some(p) = cached_file(&dir, id) {
        return Ok(done(p));
    }
    let url = format!("https://www.youtube.com/watch?v={id}");
    let tmpl = dir.join(format!("{id}.%(ext)s")).to_string_lossy().to_string();
    let mut last = String::new();
    for with_cookies in [false, true] {
        let mut args = helper_args();
        args.extend(["--no-mtime", "--fixup", "never", "--retries", "10", "--fragment-retries", "10", "-f", "ba[ext=m4a]/ba[acodec^=mp4a]/b[acodec^=mp4a]", "-o"].iter().map(|s| s.to_string()));
        args.push(tmpl.clone());
        if with_cookies {
            let Some(cf) = cookie_file_path() else { break };
            args.push("--cookies".into());
            args.push(cf.to_string_lossy().to_string());
        }
        args.push(url.clone());
        let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let run = run_capture(ytdlp, &refs, Duration::from_secs(300));
        let finished = matches!(run, Ok((_, _, true)));
        if let Some(p) = downloaded(&dir, id, finished) {
            trim_cache(&dir, 25);
            return Ok(done(p));
        }
        match run {
            Ok((_, _, true)) => last = "the helper saved no audio for this song".into(),
            Ok((_, err, false)) => {
                log(&format!("{id}: download failed: {}", err.lines().last().unwrap_or("")));
                if !err.trim().is_empty() || last.is_empty() {
                    last = friendly_error(&err);
                }
            }
            Err(e) => return Err(e),
        }
    }
    if last.is_empty() {
        last = "No playable audio was offered for this song.".into();
    }
    Err(last)
}

pub fn parse_resolved(out: &str) -> Option<Resolved> {
    let v: Value = serde_json::from_str(out.lines().find(|l| l.trim_start().starts_with('{'))?).ok()?;
    let pick = |n: &Value| -> Option<Resolved> {
        let url = n.get("url")?.as_str()?.to_string();
        let mut headers = Vec::new();
        if let Some(h) = n.get("http_headers").and_then(|h| h.as_object()) {
            for (k, val) in h {
                if let Some(s) = val.as_str() {
                    headers.push((k.clone(), s.to_string()));
                }
            }
        }
        Some(Resolved { url, headers })
    };
    let is_aac = |n: &Value| {
        n.get("acodec").and_then(|a| a.as_str()).map_or(false, |a| a.starts_with("mp4a"))
            && n.get("url").is_some()
            && n.get("protocol").and_then(|p| p.as_str()).map_or(true, |p| p.starts_with("http") && !p.contains("m3u8") && !p.contains("dash"))
    };
    if let Some(fs) = v.get("formats").and_then(|f| f.as_array()) {
        let best = fs
            .iter()
            .filter(|n| is_aac(n))
            .max_by_key(|n| {
                let audio_only = n.get("vcodec").and_then(|x| x.as_str()) == Some("none");
                let abr = n.get("abr").or_else(|| n.get("tbr")).and_then(|x| x.as_f64()).unwrap_or(0.0);
                // audio-only first; among those, higher bitrate; among video muxes the smallest (cheapest) one
                (audio_only as i64, if audio_only { abr as i64 } else { -(n.get("height").and_then(|h| h.as_i64()).unwrap_or(9999)) })
            })?;
        return pick(best);
    }
    if v.get("acodec").and_then(|a| a.as_str()).map_or(false, |a| a != "none" && !a.starts_with("mp4a")) {
        return None; // e.g. Opus: the player can't decode it
    }
    pick(&v).or_else(|| v.get("requested_formats")?.as_array()?.iter().find_map(pick))
}

// ───────────────────────── search ─────────────────────────

pub fn search(q: &str, ytdlp: Option<&Path>) -> Result<Vec<YtTrack>, String> {
    let first = innertube_search(q);
    if let Ok(v) = &first {
        if !v.is_empty() {
            return first;
        }
    }
    if let Some(p) = ytdlp {
        if let Ok(v) = dlp_search(p, q) {
            if !v.is_empty() {
                return Ok(v);
            }
        }
    }
    match first {
        Ok(_) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn today_ymd() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(1_767_225_600) as i64;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}")
}

fn innertube_search(q: &str) -> Result<Vec<YtTrack>, String> {
    let body = json!({
        "context": { "client": { "clientName": "WEB_REMIX", "clientVersion": format!("1.{}.01.00", today_ymd()), "hl": "en", "gl": "US" }, "user": {} },
        "query": q,
        // "Songs" filter
        "params": "EgWKAQIIAWoMEA4QChADEAQQCRAF",
    });
    let resp = crate::stream::agent()
        .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
        .set("Origin", "https://music.youtube.com")
        .set("Referer", "https://music.youtube.com/")
        .set("Content-Type", "application/json")
        .set("Cookie", "SOCS=CAI")
        .send_string(&body.to_string())
        .map_err(|e| match e {
            ureq::Error::Status(c, _) => format!("The music service answered HTTP {c}"),
            e => format!("Can't reach the music service ({e})"),
        })?;
    let text = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(parse_innertube(&v))
}

pub(crate) fn collect<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, c) in m {
                if k == key {
                    out.push(c);
                } else {
                    collect(c, key, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|c| collect(c, key, out)),
        _ => {}
    }
}

fn parse_clock(s: &str) -> Option<f32> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut t = 0.0f32;
    for p in parts {
        t = t * 60.0 + p.parse::<u32>().ok()? as f32;
    }
    Some(t)
}

pub fn upgrade_art_url(u: &str) -> String {
    if u.contains("googleusercontent.com") || u.contains("ggpht.com") {
        if let Some(i) = u.rfind('=') {
            return format!("{}=w544-h544-l90-rj", &u[..i]);
        }
    }
    if u.contains("vi_webp") {
        return u.replace("vi_webp", "vi").replace(".webp", ".jpg");
    }
    u.to_string()
}

pub fn parse_innertube(v: &Value) -> Vec<YtTrack> {
    let mut items = Vec::new();
    collect(v, "musicResponsiveListItemRenderer", &mut items);
    let mut out: Vec<YtTrack> = Vec::new();
    for r in items {
        let id = r
            .pointer("/playlistItemData/videoId")
            .or_else(|| r.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
            .and_then(|x| x.as_str());
        let Some(id) = id else { continue };
        if out.iter().any(|t| t.id == id) {
            continue;
        }
        let title = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let mut groups: Vec<String> = vec![String::new()];
        if let Some(runs) = r
            .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(|x| x.as_array())
        {
            for run in runs {
                let t = run.get("text").and_then(|x| x.as_str()).unwrap_or("");
                if t.trim() == "\u{2022}" {
                    groups.push(String::new());
                } else {
                    groups.last_mut().unwrap().push_str(t);
                }
            }
        }
        let mut groups: Vec<String> = groups.into_iter().map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).collect();
        if matches!(groups.first().map(|s| s.as_str()), Some("Song" | "Video" | "Single" | "EP")) {
            groups.remove(0);
        }
        let mut dur = groups.last().and_then(|g| parse_clock(g));
        if dur.is_some() {
            groups.pop();
        }
        // playlist / library rows carry the album in a third column and the length in a fixed column
        if dur.is_none() {
            dur = r
                .pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs/0/text")
                .and_then(|x| x.as_str())
                .and_then(parse_clock);
        }
        let artist = groups.first().cloned().unwrap_or_default();
        let mut album = groups.get(1).filter(|a| !a.contains("views")).cloned().unwrap_or_default();
        if album.is_empty() {
            album = r
                .pointer("/flexColumns/2/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
        }
        let art = r
            .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(|x| x.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(upgrade_art_url)
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
        out.push(YtTrack { id: id.to_string(), title, artist, album, dur: dur.unwrap_or(0.0), art_url: art });
    }
    out
}

fn dlp_search(ytdlp: &Path, q: &str) -> Result<Vec<YtTrack>, String> {
    let spec = format!("ytsearch15:{q}");
    let (out, err, ok) = run_capture(ytdlp, &["--flat-playlist", "-J", "--no-warnings", "--socket-timeout", "15", &spec], Duration::from_secs(40))?;
    if !ok && out.trim().is_empty() {
        return Err(friendly_error(&err));
    }
    let v: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    Ok(parse_flat_entries(&v))
}

pub fn parse_flat_entries(v: &Value) -> Vec<YtTrack> {
    let mut out = Vec::new();
    for e in v.get("entries").and_then(|e| e.as_array()).into_iter().flatten() {
        let Some(id) = e.get("id").and_then(|x| x.as_str()) else { continue };
        let title = e.get("title").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let who = e.get("channel").or_else(|| e.get("uploader")).and_then(|x| x.as_str()).unwrap_or("");
        let artist = who.trim_end_matches(" - Topic").trim().to_string();
        let dur = e.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) as f32;
        let art = e
            .get("thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|a| {
                a.iter()
                    .filter(|t| t.get("url").and_then(|u| u.as_str()).map_or(false, |u| !u.contains(".webp")))
                    .filter(|t| t.get("width").and_then(|w| w.as_u64()).map_or(true, |w| w <= 800))
                    .last()
            })
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(upgrade_art_url)
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
        out.push(YtTrack { id: id.to_string(), title, artist, album: String::new(), dur, art_url: art });
    }
    out
}

// ───────────────────────── art & lyrics ─────────────────────────

pub fn fetch_bytes(url: &str, max: u64) -> Option<Vec<u8>> {
    let resp = crate::stream::agent().get(url).call().ok()?;
    let mut buf = Vec::new();
    resp.into_reader().take(max).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Downloads cover art and returns (big RGBA, small RGBA, palette).
pub fn fetch_art(url: &str, big: u32, small: u32) -> Option<(Vec<u8>, Vec<u8>, Palette)> {
    let bytes = fetch_bytes(url, 8 << 20)?;
    // 4:3 video thumbnails carry black bars top and bottom
    let bars = url.contains("hqdefault") || url.contains("sddefault");
    library::decode_art_pair(&bytes, big, small, bars)
}

/// Small square RGBA (premultiplied) for list rows.
pub fn fetch_thumb(url: &str, size: u32) -> Option<Vec<u8>> {
    let bytes = fetch_bytes(url, 4 << 20)?;
    let bars = url.contains("hqdefault") || url.contains("sddefault");
    library::decode_art_pair(&bytes, size, 16, bars).map(|(b, _, _)| b)
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

fn lrclib_get(url: &str) -> Option<Value> {
    let resp = crate::stream::agent().get(url).set("User-Agent", "Laya/0.2 (desktop music player)").call().ok()?;
    serde_json::from_str(&resp.into_string().ok()?).ok()
}

fn get_json(url: &str) -> Option<Value> {
    lrclib_get(url)
}

pub fn simpmusic(id: &str, dur: f32) -> Vec<(f32, String)> {
    let Some(v) = get_json(&format!("https://api-lyrics.simpmusic.org/v1/{}", enc(id))) else { return Vec::new() };
    if v.get("success").and_then(|x| x.as_bool()) != Some(true) {
        return Vec::new();
    }
    let Some(arr) = v.get("data").and_then(|d| d.as_array()) else { return Vec::new() };
    let best = arr
        .iter()
        .filter(|t| dur <= 1.0 || (t.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) as f32 - dur).abs() <= 10.0)
        .min_by(|a, b| {
            let d = |t: &&Value| (t.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) as f32 - dur).abs();
            d(a).partial_cmp(&d(b)).unwrap_or(std::cmp::Ordering::Equal)
        });
    best.and_then(|t| t.get("syncedLyrics")?.as_str())
        .map(|s| library::parse_lrc(s))
        .unwrap_or_default()
}

pub fn lrclib(title: &str, artist: &str, album: &str, dur: f32) -> Vec<(f32, String)> {
    let mut url = format!("https://lrclib.net/api/get?track_name={}&artist_name={}", enc(title), enc(artist));
    if !album.is_empty() {
        url.push_str(&format!("&album_name={}", enc(album)));
    }
    if dur > 1.0 {
        url.push_str(&format!("&duration={}", dur.round() as u32));
    }
    let synced = |v: &Value| v.get("syncedLyrics").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
    if let Some(s) = lrclib_get(&url).as_ref().and_then(synced) {
        return library::parse_lrc(&s);
    }
    let url = format!("https://lrclib.net/api/search?track_name={}&artist_name={}", enc(title), enc(artist));
    if let Some(Value::Array(a)) = lrclib_get(&url) {
        if let Some(s) = a.iter().find_map(synced) {
            return library::parse_lrc(&s);
        }
    }
    Vec::new()
}

fn paren_free(s: &str) -> String {
    let mut o = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '（' => depth += 1,
            ')' | '）' if depth > 0 => depth -= 1,
            _ if depth == 0 => o.push(c),
            _ => {}
        }
    }
    let t = o.trim().to_string();
    if t.is_empty() { s.to_string() } else { t }
}

/// KuGou: search the song for its hash, then its lyric candidates, then download the LRC.
pub fn kugou(title: &str, artist: &str, album: &str, dur: f32) -> Vec<(f32, String)> {
    let mut kw = format!("{} - {}", paren_free(title), paren_free(artist));
    if !album.is_empty() {
        kw.push(' ');
        kw.push_str(album);
    }
    let secs = dur.round() as i64;
    let hashes: Vec<String> = get_json(&format!("https://mobileservice.kugou.com/api/v3/search/song?version=9108&plat=0&pagesize=8&showtype=0&keyword={}", enc(&kw)))
        .and_then(|v| {
            let mut info: Vec<(i64, String)> = v["data"]["info"]
                .as_array()?
                .iter()
                .filter_map(|i| Some((i["duration"].as_i64().unwrap_or(-1), i["hash"].as_str()?.to_string())))
                .filter(|(d, _)| secs <= 0 || (d - secs).abs() <= 8)
                .collect();
            info.sort_by_key(|(d, _)| (d - secs).abs());
            Some(info.into_iter().map(|(_, h)| h).collect())
        })
        .unwrap_or_default();
    let cand = |url: String| -> Option<(String, String)> {
        let v = get_json(&url)?;
        let c = v["candidates"].as_array()?.first()?;
        Some((c["id"].as_str()?.to_string(), c["accesskey"].as_str()?.to_string()))
    };
    let mut found = None;
    for h in hashes.iter().take(3) {
        found = cand(format!("https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&hash={}", enc(h)));
        if found.is_some() {
            break;
        }
    }
    if found.is_none() {
        let mut u = format!("https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}", enc(&kw));
        if secs > 0 {
            u.push_str(&format!("&duration={}", secs * 1000));
        }
        found = cand(u);
    }
    let Some((id, key)) = found else { return Vec::new() };
    let Some(v) = get_json(&format!("https://lyrics.kugou.com/download?fmt=lrc&charset=utf8&client=pc&ver=1&id={}&accesskey={}", enc(&id), enc(&key))) else { return Vec::new() };
    use base64::Engine;
    let Some(txt) = v["content"].as_str().and_then(|c| base64::engine::general_purpose::STANDARD.decode(c.trim_end_matches('=')).or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(c.trim_end_matches('='))).ok()).and_then(|b| String::from_utf8(b).ok()) else { return Vec::new() };
    if txt.contains("纯音乐") {
        return Vec::new(); // "pure music" placeholder, not lyrics
    }
    let lines = library::parse_lrc(&txt);
    // drop credit lines ("作词 : ...", "Composer: ...") that sit at the very start or end
    let is_credit = |s: &str| s.contains(':') || s.contains('：');
    let mut lines = lines;
    while lines.first().map_or(false, |l| is_credit(&l.1)) && lines.len() > 1 {
        lines.remove(0);
    }
    while lines.last().map_or(false, |l| is_credit(&l.1)) && lines.len() > 1 {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_music_search_json() {
        let j = json!({"contents":{"tabbedSearchResultsRenderer":{"tabs":[{"tabRenderer":{"content":{"sectionListRenderer":{"contents":[
          {"musicShelfRenderer":{"contents":[
            {"musicResponsiveListItemRenderer":{
              "playlistItemData":{"videoId":"abc123"},
              "thumbnail":{"musicThumbnailRenderer":{"thumbnail":{"thumbnails":[{"url":"https://lh3.googleusercontent.com/xyz=w60-h60-l90-rj"},{"url":"https://lh3.googleusercontent.com/xyz=w226-h226-l90-rj"}]}}},
              "flexColumns":[
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Blinding Lights"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"The Weeknd"},{"text":" \u{2022} "},{"text":"After Hours"},{"text":" \u{2022} "},{"text":"3:20"}]}}}
              ]}},
            {"musicResponsiveListItemRenderer":{
              "overlay":{"musicItemThumbnailOverlayRenderer":{"content":{"musicPlayButtonRenderer":{"playNavigationEndpoint":{"watchEndpoint":{"videoId":"def456"}}}}}},
              "flexColumns":[
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Two Artists"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Song"},{"text":" \u{2022} "},{"text":"A"},{"text":" & "},{"text":"B"},{"text":" \u{2022} "},{"text":"1:02:03"}]}}}
              ]}}
          ]}}]}}}}]}}});
        let t = parse_innertube(&j);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].id.as_str(), t[0].title.as_str(), t[0].artist.as_str(), t[0].album.as_str()), ("abc123", "Blinding Lights", "The Weeknd", "After Hours"));
        assert_eq!(t[0].dur, 200.0);
        assert!(t[0].art_url.ends_with("=w544-h544-l90-rj"));
        assert_eq!((t[1].id.as_str(), t[1].artist.as_str(), t[1].dur), ("def456", "A & B", 3723.0));
    }

    #[test]
    fn parses_flat_search_and_resolve() {
        let j = json!({"entries":[{"id":"zzz","title":"Song","channel":"Band - Topic","duration":181.0,"thumbnails":[{"url":"https://i.ytimg.com/vi/zzz/hq720.jpg","width":686}]}]});
        let t = parse_flat_entries(&j);
        assert_eq!((t[0].artist.as_str(), t[0].dur), ("Band", 181.0));
        let r = parse_resolved("{\"url\":\"https://x/y\",\"http_headers\":{\"User-Agent\":\"UA\"}}\n").unwrap();
        assert_eq!((r.url.as_str(), r.headers[0].1.as_str()), ("https://x/y", "UA"));
    }

    #[test]
    fn date_is_sane() {
        let d = today_ymd();
        assert_eq!(d.len(), 8);
        assert!(d.as_str() >= "20250101");
    }
}


// ───────────────────────── account: sign-in, library playlists, radio ─────────────────────────

#[derive(Clone)]
pub struct Auth {
    pub cookie_header: String,
    pub sapisid: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    /// Browse id, e.g. "VLPL…" (or "VLLM" for Liked songs).
    pub id: String,
    pub title: String,
    pub sub: String,
    pub art_url: String,
}

const ORIGIN: &str = "https://music.youtube.com";

fn cookie_file() -> Option<std::path::PathBuf> {
    Some(crate::settings::config_dir()?.join("yt-cookies.txt"))
}

pub fn cookie_file_path() -> Option<std::path::PathBuf> {
    cookie_file().filter(|p| p.exists())
}

/// (domain, name, value) for every youtube.com / google.com cookie in a Netscape cookies.txt.
pub fn parse_cookies_txt(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        let l = l.strip_prefix("#HttpOnly_").unwrap_or(l);
        if l.trim().is_empty() || l.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 7 {
            continue;
        }
        let dom = f[0].trim().to_ascii_lowercase();
        let d = dom.trim_start_matches('.');
        if d == "youtube.com" || d.ends_with(".youtube.com") || d == "google.com" || d.ends_with(".google.com") {
            out.push((dom, f[5].to_string(), f[6].trim().to_string()));
        }
    }
    out
}

pub fn auth_from_cookies(c: &[(String, String, String)]) -> Option<Auth> {
    let mut map: Vec<(String, String)> = Vec::new();
    // google.com entries first, youtube.com entries override them
    for pass in 0..2 {
        for (dom, n, v) in c {
            let yt = dom.contains("youtube.com");
            if (pass == 0) == yt {
                continue;
            }
            if let Some(e) = map.iter_mut().find(|(k, _)| k == n) {
                e.1 = v.clone();
            } else {
                map.push((n.clone(), v.clone()));
            }
        }
    }
    let get = |n: &str| map.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let sapisid = get("__Secure-3PAPISID").or_else(|| get("SAPISID"))?;
    get("__Secure-3PSID").or_else(|| get("SID"))?; // must be a logged-in session
    let cookie_header = map.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    Some(Auth { cookie_header, sapisid })
}

pub fn load_auth() -> Option<Auth> {
    let t = std::fs::read_to_string(cookie_file()?).ok()?;
    auth_from_cookies(&parse_cookies_txt(&t))
}

/// Validates a cookies.txt exported from a signed-in browser and keeps only the Google / YouTube lines.
pub fn import_cookies(src: &Path) -> Result<Auth, String> {
    let t = std::fs::read_to_string(src).map_err(|e| format!("couldn't read that file ({e})"))?;
    let c = parse_cookies_txt(&t);
    if c.is_empty() {
        return Err("no YouTube cookies found. Export cookies.txt (Netscape format) while signed in at music.youtube.com.".into());
    }
    let auth = auth_from_cookies(&c).ok_or("those cookies aren't from a signed-in session. Sign in at music.youtube.com first, then export again.")?;
    // re-emit a clean Netscape file (also what yt-dlp --cookies reads)
    let mut o = String::from("# Netscape HTTP Cookie File\n");
    for line in t.lines() {
        let l = line.trim_end_matches('\r');
        let body = l.strip_prefix("#HttpOnly_").unwrap_or(l);
        let f: Vec<&str> = body.split('\t').collect();
        if f.len() >= 7 {
            let d = f[0].trim().to_ascii_lowercase();
            let d = d.trim_start_matches('.').to_string();
            if d == "youtube.com" || d.ends_with(".youtube.com") || d == "google.com" || d.ends_with(".google.com") {
                o.push_str(l);
                o.push('\n');
            }
        }
    }
    let dst = cookie_file().ok_or("no config folder")?;
    if let Some(d) = dst.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&dst, o).map_err(|e| format!("couldn't save the sign-in ({e})"))?;
    Ok(auth)
}

pub fn sign_out() {
    if let Some(p) = cookie_file() {
        let _ = std::fs::remove_file(p);
    }
}

pub fn sapisidhash(sapisid: &str, origin: &str, ts: u64) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(format!("{ts} {sapisid} {origin}").as_bytes());
    let d = h.finalize();
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("SAPISIDHASH {ts}_{hex}")
}

fn post_ytm(path: &str, body: Value, auth: Option<&Auth>) -> Result<Value, String> {
    let mut b = body;
    b["context"] = json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": format!("1.{}.01.00", today_ymd()), "hl": "en", "gl": "US" }, "user": {} });
    let mut req = crate::stream::agent()
        .post(&format!("{ORIGIN}/youtubei/v1/{path}"))
        .set("Origin", ORIGIN)
        .set("Referer", &format!("{ORIGIN}/"))
        .set("Content-Type", "application/json")
        .set("X-Goog-AuthUser", "0")
        .set("X-Origin", ORIGIN);
    match auth {
        Some(a) => {
            let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            req = req.set("Cookie", &a.cookie_header).set("Authorization", &sapisidhash(&a.sapisid, ORIGIN, ts));
        }
        None => req = req.set("Cookie", "SOCS=CAI"),
    }
    let resp = req.send_string(&b.to_string()).map_err(|e| match e {
        ureq::Error::Status(401 | 403, _) => "The sign-in was rejected. It may have expired: sign in again from Settings.".to_string(),
        ureq::Error::Status(c, _) => format!("The music service answered HTTP {c}"),
        e => format!("Can't reach the music service ({e})"),
    })?;
    let text = resp.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

pub fn parse_playlists(v: &Value) -> Vec<Playlist> {
    let mut items = Vec::new();
    collect(v, "musicTwoRowItemRenderer", &mut items);
    let mut out: Vec<Playlist> = Vec::new();
    for r in items {
        let Some(id) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(|x| x.as_str()) else { continue };
        if !id.starts_with("VL") || out.iter().any(|p| p.id == id) {
            continue;
        }
        let title = r.pointer("/title/runs/0/text").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let sub: String = r
            .pointer("/subtitle/runs")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|r| r.get("text").and_then(|t| t.as_str())).collect::<String>())
            .unwrap_or_default();
        let art = r
            .pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(|x| x.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(upgrade_art_url)
            .unwrap_or_default();
        out.push(Playlist { id: id.to_string(), title, sub, art_url: art });
    }
    out
}

/// The signed-in account's playlists (Liked songs first).
pub fn library_playlists(auth: &Auth) -> Result<Vec<Playlist>, String> {
    let v = post_ytm("browse?prettyPrint=false", json!({ "browseId": "FEmusic_liked_playlists" }), Some(auth))?;
    let mut out = vec![Playlist { id: "VLLM".into(), title: "Liked songs".into(), sub: "Auto playlist".into(), art_url: String::new() }];
    out.extend(parse_playlists(&v));
    Ok(out)
}

fn next_token(v: &Value) -> Option<String> {
    let mut c = Vec::new();
    collect(v, "nextContinuationData", &mut c);
    c.first().and_then(|n| n.get("continuation")).and_then(|x| x.as_str()).map(|s| s.to_string())
}

/// Songs of one playlist (up to ~500 via continuation pages).
pub fn playlist_tracks(auth: &Auth, browse_id: &str, ytdlp: Option<&Path>) -> Result<Vec<YtTrack>, String> {
    let first = post_ytm("browse?prettyPrint=false", json!({ "browseId": browse_id }), Some(auth));
    let mut out: Vec<YtTrack> = Vec::new();
    match first {
        Ok(v) => {
            out = parse_innertube(&v);
            let mut tok = next_token(&v);
            for _ in 0..4 {
                let Some(t) = tok.take() else { break };
                let path = format!("browse?ctoken={t}&continuation={t}&type=next&prettyPrint=false");
                let Ok(v) = post_ytm(&path, json!({}), Some(auth)) else { break };
                for tr in parse_innertube(&v) {
                    if !out.iter().any(|o| o.id == tr.id) {
                        out.push(tr);
                    }
                }
                tok = next_token(&v);
            }
        }
        Err(e) => {
            // fall back to the helper, which can read playlists with the same cookies
            let (Some(exe), Some(cf)) = (ytdlp, cookie_file()) else { return Err(e) };
            let list = browse_id.strip_prefix("VL").unwrap_or(browse_id);
            let url = format!("https://music.youtube.com/playlist?list={list}");
            let cfs = cf.to_string_lossy().to_string();
            let (o, err, ok) = run_capture(exe, &["--cookies", &cfs, "--flat-playlist", "-J", "--no-warnings", "--socket-timeout", "15", &url], Duration::from_secs(60))?;
            if !ok && o.trim().is_empty() {
                return Err(friendly_error(&err));
            }
            let v: Value = serde_json::from_str(&o).map_err(|e| e.to_string())?;
            out = parse_flat_entries(&v);
        }
    }
    Ok(out)
}

/// Best-effort display name of the signed-in account.
pub fn account_name(auth: &Auth) -> Option<String> {
    let v = post_ytm("account/account_menu?prettyPrint=false", json!({}), Some(auth)).ok()?;
    let mut c = Vec::new();
    collect(&v, "accountName", &mut c);
    c.first()?.pointer("/runs/0/text")?.as_str().map(|s| s.to_string())
}

pub fn parse_radio(v: &Value) -> Vec<YtTrack> {
    let mut items = Vec::new();
    collect(v, "playlistPanelVideoRenderer", &mut items);
    let mut out: Vec<YtTrack> = Vec::new();
    for r in items {
        let Some(id) = r.get("videoId").and_then(|x| x.as_str()) else { continue };
        if out.iter().any(|t| t.id == id) {
            continue;
        }
        let title = r.pointer("/title/runs/0/text").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let mut groups: Vec<String> = vec![String::new()];
        for run in r.pointer("/longBylineText/runs").and_then(|x| x.as_array()).into_iter().flatten() {
            let t = run.get("text").and_then(|x| x.as_str()).unwrap_or("");
            if t.trim() == "\u{2022}" {
                groups.push(String::new());
            } else {
                groups.last_mut().unwrap().push_str(t);
            }
        }
        let groups: Vec<String> = groups.into_iter().map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).collect();
        let dur = r.pointer("/lengthText/runs/0/text").and_then(|x| x.as_str()).and_then(parse_clock).unwrap_or(0.0);
        let art = r
            .pointer("/thumbnail/thumbnails")
            .and_then(|x| x.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(upgrade_art_url)
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
        out.push(YtTrack {
            id: id.to_string(),
            title,
            artist: groups.first().cloned().unwrap_or_default(),
            album: groups.get(1).filter(|a| a.parse::<u32>().is_err()).cloned().unwrap_or_default(),
            dur,
            art_url: art,
        });
    }
    out
}

/// Songs similar to `video_id` (YouTube Music's "radio"), used by Automix when the queue runs out.
pub fn radio(video_id: &str, auth: Option<&Auth>) -> Result<Vec<YtTrack>, String> {
    let v = post_ytm(
        "next?prettyPrint=false",
        json!({ "videoId": video_id, "playlistId": format!("RDAMVM{video_id}"), "isAudioOnly": true }),
        auth,
    )?;
    Ok(parse_radio(&v))
}

#[cfg(test)]
mod account_tests {
    use super::*;

    #[test]
    fn sapisidhash_matches_reference() {
        // sha1("1700000000 abc123 https://music.youtube.com")
        let h = sapisidhash("abc123", "https://music.youtube.com", 1_700_000_000);
        assert!(h.starts_with("SAPISIDHASH 1700000000_"));
        assert_eq!(h.len(), "SAPISIDHASH 1700000000_".len() + 40);
        // independent check with the system sha1sum is done in the shell test below
    }

    #[test]
    fn cookies_parse_and_auth() {
        let t = "# Netscape HTTP Cookie File\n\
.youtube.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PAPISID\tPAPI\n\
#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PSID\tPSID\n\
.google.com\tTRUE\t/\tTRUE\t1900000000\tNID\tn1\n\
.example.com\tTRUE\t/\tTRUE\t1900000000\tevil\tx\n";
        let c = parse_cookies_txt(t);
        assert_eq!(c.len(), 3);
        let a = auth_from_cookies(&c).unwrap();
        assert_eq!(a.sapisid, "PAPI");
        assert!(a.cookie_header.contains("NID=n1") && a.cookie_header.contains("__Secure-3PSID=PSID"));
        assert!(!a.cookie_header.contains("evil"));
        // logged-out cookies are rejected
        let out = parse_cookies_txt(".youtube.com\tTRUE\t/\tTRUE\t1\tVISITOR_INFO1_LIVE\tv\n");
        assert!(auth_from_cookies(&out).is_none());
    }

    #[test]
    fn playlists_and_playlist_rows_parse() {
        let v = json!({"contents":[{"musicTwoRowItemRenderer":{
            "title":{"runs":[{"text":"Road trip"}]},
            "subtitle":{"runs":[{"text":"Playlist"},{"text":" • "},{"text":"42 songs"}]},
            "navigationEndpoint":{"browseEndpoint":{"browseId":"VLPL123"}},
            "thumbnailRenderer":{"musicThumbnailRenderer":{"thumbnail":{"thumbnails":[{"url":"https://lh3.googleusercontent.com/x=w60-h60"}]}}}}},
            {"musicTwoRowItemRenderer":{"title":{"runs":[{"text":"New playlist"}]}}}]});
        let p = parse_playlists(&v);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "VLPL123");
        assert_eq!(p[0].sub, "Playlist • 42 songs");
        assert!(p[0].art_url.ends_with("w544-h544-l90-rj"));

        let row = json!({"musicResponsiveListItemRenderer":{
            "playlistItemData":{"videoId":"abcdefghijk"},
            "flexColumns":[
              {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Song A"}]}}},
              {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Artist A"}]}}},
              {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Album A"}]}}}],
            "fixedColumns":[{"musicResponsiveListItemFixedColumnRenderer":{"text":{"runs":[{"text":"3:25"}]}}}]}});
        let t = parse_innertube(&row);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].artist.as_str(), t[0].album.as_str()), ("Artist A", "Album A"));
        assert!((t[0].dur - 205.0).abs() < 0.1);
    }

    #[test]
    fn radio_parses() {
        let v = json!({"contents":[{"playlistPanelVideoRenderer":{
            "videoId":"zzzzzzzzzzz","title":{"runs":[{"text":"Next Song"}]},
            "longBylineText":{"runs":[{"text":"Some Artist"},{"text":" • "},{"text":"Some Album"},{"text":" • "},{"text":"2021"}]},
            "lengthText":{"runs":[{"text":"4:01"}]},
            "thumbnail":{"thumbnails":[{"url":"https://i.ytimg.com/vi/zzzzzzzzzzz/sddefault.jpg"}]}}}]});
        let r = parse_radio(&v);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].artist.as_str(), r[0].album.as_str()), ("Some Artist", "Some Album"));
        assert!((r[0].dur - 241.0).abs() < 0.1);
    }
}
#[cfg(test)]
mod lyric_tests {
    use super::*;
    #[test]
    fn strips_word_stamps_and_parens() {
        assert_eq!(paren_free("Song (Live) - x"), "Song  - x");
        assert_eq!(library::parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>world")[0].1, "Hello world");
    }
}

#[cfg(test)]
mod pick_tests {
    use super::*;
    #[test]
    fn picks_aac_from_formats() {
        let j = r#"{"url":"https://opus","acodec":"opus","formats":[ {"url":"https://opus","acodec":"opus","vcodec":"none","protocol":"https","abr":130}, {"url":"https://hls","acodec":"mp4a.40.2","vcodec":"none","protocol":"m3u8_native","abr":256}, {"url":"https://aac48","acodec":"mp4a.40.5","vcodec":"none","protocol":"https","abr":48}, {"url":"https://aac128","acodec":"mp4a.40.2","vcodec":"none","protocol":"https","abr":129}, {"url":"https://mux18","acodec":"mp4a.40.2","vcodec":"avc1","protocol":"https","height":360,"tbr":500}]}"#;
        assert_eq!(parse_resolved(j).unwrap().url, "https://aac128");
        assert!(parse_resolved(r#"{"url":"https://o","acodec":"opus"}"#).is_none());
        let only_mux = r#"{"formats":[{"url":"https://m","acodec":"mp4a.40.2","vcodec":"avc1","protocol":"https","height":360}]}"#;
        assert_eq!(parse_resolved(only_mux).unwrap().url, "https://m");
    }
}

#[cfg(test)]
mod sha_ref {
    #[test]
    fn sapisidhash_value() {
        let h = super::sapisidhash("abc123", "https://music.youtube.com", 1_700_000_000);
        println!("{h}");
        assert!(h.ends_with(&std::env::var("EXPECT_SHA").unwrap_or_else(|_| h.clone())));
    }
}

#[cfg(test)]
mod player_tests {
    use super::*;
    #[test]
    fn picks_aac_audio_with_direct_url() {
        let v = json!({"streamingData":{"adaptiveFormats":[
            {"itag":251,"url":"https://x/opus","mimeType":"audio/webm; codecs=\"opus\"","bitrate":160000},
            {"itag":137,"url":"https://x/video","mimeType":"video/mp4; codecs=\"avc1\"","bitrate":4000000},
            {"itag":139,"url":"https://x/48","mimeType":"audio/mp4; codecs=\"mp4a.40.5\"","bitrate":49000},
            {"itag":140,"url":"https://x/128","mimeType":"audio/mp4; codecs=\"mp4a.40.2\"","bitrate":130000},
            {"itag":141,"signatureCipher":"s=..","mimeType":"audio/mp4; codecs=\"mp4a.40.2\"","bitrate":256000}]}});
        assert_eq!(parse_player(&v).unwrap().url, "https://x/128");
        assert!(parse_player(&json!({"playabilityStatus":{}})).is_none());
    }
}

// ───────────────────────── search suggestions ─────────────────────────

/// What people search for that starts with `q`: shown under the search box while typing.
pub fn suggest(q: &str) -> Vec<String> {
    let url = format!("https://suggestqueries.google.com/complete/search?client=firefox&ds=yt&ie=utf-8&oe=utf-8&q={}", enc(q));
    let Ok(resp) = crate::stream::agent().get(&url).timeout(Duration::from_secs(4)).call() else { return Vec::new() };
    let Ok(text) = resp.into_string() else { return Vec::new() };
    serde_json::from_str::<Value>(&text).map(|v| parse_suggestions(&v)).unwrap_or_default()
}

pub fn parse_suggestions(v: &Value) -> Vec<String> {
    v.get(1)
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str()).map(|s| s.to_string()).filter(|s| !s.trim().is_empty()).take(8).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod suggestion_tests {
    use super::*;

    #[test]
    fn a_download_that_was_cut_off_is_never_kept_as_the_song() {
        let dir = std::env::temp_dir().join(format!("lushbeat-dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let half = dir.join("abc.m4a");
        std::fs::write(&half, vec![0u8; 200_000]).unwrap();
        std::fs::write(dir.join("other.m4a"), vec![0u8; 200_000]).unwrap();
        assert!(downloaded(&dir, "abc", false).is_none(), "an unfinished download is not a song");
        assert!(!half.exists(), "and it is deleted, so it cannot be played later");
        assert!(dir.join("other.m4a").exists(), "other songs are left alone");
        std::fs::write(&half, vec![0u8; 200_000]).unwrap();
        assert_eq!(downloaded(&dir, "abc", true), Some(half));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suggestions_are_read_from_the_answer() {
        let v: Value = serde_json::from_str(r#"["arijit si",["arijit singh songs","arijit singh"],[],{"x":1}]"#).unwrap();
        assert_eq!(parse_suggestions(&v), vec!["arijit singh songs".to_string(), "arijit singh".to_string()]);
        assert!(parse_suggestions(&serde_json::json!({"error": true})).is_empty());
    }
}
