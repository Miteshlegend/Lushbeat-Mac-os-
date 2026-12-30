//! Progressive HTTP audio source.
//!
//! A background thread downloads the file in `Range` chunks into memory while the decoder
//! reads from it. Reads block until the bytes they need have arrived, so playback can start
//! after the first chunk and seeking anywhere simply waits for that region to be fetched.
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use symphonia::core::io::MediaSource;

const FIRST_CHUNK: u64 = 128 * 1024; // ≈ 8 s of AAC: playback starts as soon as this arrives
const CHUNK: u64 = 512 * 1024;
/// A chunk that fails is asked for again this often (about a minute and a half) before the song is
/// handed back to be reconnected with a fresh link: a short network hiccup must not end it.
const MAX_TRIES: u32 = 40;
/// A link the server refuses outright (expired, or tied to another network) is given up on quickly.
const MAX_REFUSED: u32 = 3;
const MAX_BYTES: u64 = 400 * 1024 * 1024;
pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

struct St {
    buf: Vec<u8>,
    total: Option<u64>,
    done: bool,
    err: Option<String>,
}

struct Shared {
    st: Mutex<St>,
    cv: Condvar,
}

pub struct HttpSource {
    sh: Arc<Shared>,
    pos: u64,
    gen: u64,
    cur_gen: Arc<AtomicU64>,
}

/// One shared agent so connections (and their TLS handshakes) are reused between lookups, probes and chunks.
pub fn agent() -> ureq::Agent {
    static A: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    A.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .max_idle_connections_per_host(8)
            .user_agent(UA)
            .build()
    })
    .clone()
}

fn request(
    ag: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    range: Option<(u64, u64)>,
) -> Result<ureq::Response, String> {
    let mut r = ag.get(url);
    for (k, v) in headers {
        let kl = k.to_ascii_lowercase();
        if matches!(kl.as_str(), "range" | "host" | "accept-encoding" | "content-length" | "connection") {
            continue;
        }
        r = r.set(k, v);
    }
    if let Some((a, b)) = range {
        r = r.set("Range", &format!("bytes={a}-{b}"));
    }
    match r.call() {
        Ok(resp) => Ok(resp),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(e) => Err(format!("network error: {e}")),
    }
}

/// Parses `Content-Range: bytes a-b/total`.
fn content_range_total(resp: &ureq::Response) -> Option<u64> {
    let h = resp.header("Content-Range")?;
    h.rsplit('/').next()?.trim().parse().ok()
}

type Warm = std::collections::HashMap<String, (Vec<u8>, Option<u64>)>;
fn warm_cache() -> &'static Mutex<Warm> {
    static W: std::sync::OnceLock<Mutex<Warm>> = std::sync::OnceLock::new();
    W.get_or_init(|| Mutex::new(Warm::new()))
}

/// Downloads the first few seconds of a stream ahead of time so pressing play starts instantly.
/// Returns false if the link does not actually serve audio.
pub fn prewarm(url: &str, headers: &[(String, String)]) -> bool {
    if warm_cache().lock().unwrap().contains_key(url) {
        return true;
    }
    let ag = agent();
    let Ok(resp) = request(&ag, url, headers, Some((0, FIRST_CHUNK - 1))) else { return false };
    if resp.status() != 206 {
        return resp.status() == 200;
    }
    let total = content_range_total(&resp);
    let mut buf = Vec::new();
    if resp.into_reader().take(FIRST_CHUNK).read_to_end(&mut buf).is_err() || buf.is_empty() {
        return false;
    }
    let mut c = warm_cache().lock().unwrap();
    if c.len() >= 16 {
        c.clear();
    }
    c.insert(url.to_string(), (buf, total));
    true
}

impl HttpSource {
    /// Performs the first request synchronously (so errors surface immediately and the total
    /// length is known), then keeps downloading in the background.
    pub fn open(url: &str, headers: Vec<(String, String)>, gen: u64, cur_gen: Arc<AtomicU64>) -> Result<HttpSource, String> {
        let ag = agent();
        let warm = warm_cache().lock().unwrap().remove(url);
        let (first, partial, total, pre) = match warm {
            Some((bytes, total)) => (None, true, total, bytes),
            None => {
                let f = request(&ag, url, &headers, Some((0, FIRST_CHUNK - 1)))?;
                let partial = f.status() == 206;
                let total = if partial { content_range_total(&f) } else { f.header("Content-Length").and_then(|s| s.trim().parse().ok()) };
                (Some(f), partial, total, Vec::new())
            }
        };
        if let Some(t) = total {
            if t > MAX_BYTES {
                return Err("stream is too large".into());
            }
        }
        let sh = Arc::new(Shared {
            st: Mutex::new(St {
                buf: { let mut b = Vec::with_capacity(total.unwrap_or(4 << 20) as usize); b.extend_from_slice(&pre); b },
                total,
                done: false,
                err: None,
            }),
            cv: Condvar::new(),
        });
        {
            let sh = sh.clone();
            let url = url.to_string();
            let cg = cur_gen.clone();
            std::thread::spawn(move || download(ag, url, headers, sh, first, partial, gen, cg));
        }
        Ok(HttpSource { sh, pos: 0, gen, cur_gen })
    }
}

fn fail(sh: &Shared, msg: String) {
    let mut st = sh.st.lock().unwrap();
    st.err = Some(msg);
    sh.cv.notify_all();
}

fn pump(resp: ureq::Response, sh: &Shared, gen: u64, cur_gen: &AtomicU64) -> Result<(), String> {
    let mut rd = resp.into_reader();
    let mut tmp = vec![0u8; 64 * 1024];
    loop {
        if cur_gen.load(Ordering::Relaxed) != gen {
            return Err("cancelled".into());
        }
        let n = rd.read(&mut tmp).map_err(|e| format!("download interrupted: {e}"))?;
        if n == 0 {
            return Ok(());
        }
        let mut st = sh.st.lock().unwrap();
        st.buf.extend_from_slice(&tmp[..n]);
        if st.buf.len() as u64 > MAX_BYTES {
            return Err("stream is too large".into());
        }
        sh.cv.notify_all();
    }
}

fn download(
    ag: ureq::Agent,
    url: String,
    headers: Vec<(String, String)>,
    sh: Arc<Shared>,
    first: Option<ureq::Response>,
    partial: bool,
    gen: u64,
    cur_gen: Arc<AtomicU64>,
) {
    if let Some(first) = first {
        if let Err(e) = pump(first, &sh, gen, &cur_gen) {
            // with range support the loop below picks up where this stopped
            if !partial {
                return fail(&sh, e);
            }
            crate::yt::log(&format!("first chunk failed: {e}"));
        }
    }
    if !partial {
        // server ignored Range and sent the whole file
        let mut st = sh.st.lock().unwrap();
        st.done = true;
        sh.cv.notify_all();
        return;
    }
    // a dropped or refused chunk must not end the song: resume from the last byte received
    let mut tries = 0u32;
    loop {
        if cur_gen.load(Ordering::Relaxed) != gen {
            return fail(&sh, "cancelled".into());
        }
        let (have, total) = {
            let st = sh.st.lock().unwrap();
            (st.buf.len() as u64, st.total)
        };
        if matches!(total, Some(t) if have >= t) {
            break;
        }
        let result = request(&ag, &url, &headers, Some((have, have + CHUNK - 1))).and_then(|resp| {
            if resp.status() != 206 {
                return Err("server stopped honouring range requests".to_string());
            }
            pump(resp, &sh, gen, &cur_gen)
        });
        let got = sh.st.lock().unwrap().buf.len() as u64;
        if got > have {
            tries = 0;
            continue;
        }
        if total.is_none() && (result.is_ok() || result.as_ref().err().map_or(false, |e| e == "HTTP 416")) {
            break; // length unknown and nothing more came: that was the whole file
        }
        tries += 1;
        let why = result.err().unwrap_or_else(|| "stream ended early".into());
        crate::yt::log(&format!("chunk at byte {have} failed (try {tries}): {why}"));
        let refused = matches!(why.as_str(), "HTTP 401" | "HTTP 403" | "HTTP 404" | "HTTP 410");
        if tries >= if refused { MAX_REFUSED } else { MAX_TRIES } {
            return fail(&sh, why);
        }
        // wait in short steps so a song the user left is dropped at once
        let wait = (250 * tries as u64).min(2500);
        for _ in 0..wait / 50 {
            if cur_gen.load(Ordering::Relaxed) != gen {
                return fail(&sh, "cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let mut st = sh.st.lock().unwrap();
    st.done = true;
    sh.cv.notify_all();
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut st = self.sh.st.lock().unwrap();
        loop {
            if self.cur_gen.load(Ordering::Relaxed) != self.gen {
                return Err(io::Error::new(io::ErrorKind::Other, "cancelled"));
            }
            let have = st.buf.len() as u64;
            if self.pos < have {
                let n = out.len().min((have - self.pos) as usize);
                let s = self.pos as usize;
                out[..n].copy_from_slice(&st.buf[s..s + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if st.done {
                return Ok(0);
            }
            if let Some(e) = &st.err {
                return Err(io::Error::new(io::ErrorKind::Other, e.clone()));
            }
            st = self.sh.cv.wait_timeout(st, Duration::from_millis(100)).unwrap().0;
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let total = self.sh.st.lock().unwrap().total;
        let np = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => match total {
                Some(t) => t as i128 + d as i128,
                None => return Err(io::Error::new(io::ErrorKind::Unsupported, "unknown length")),
            },
        };
        if np < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
        }
        self.pos = np as u64;
        Ok(self.pos)
    }
}

impl MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.sh.st.lock().unwrap().total
    }
}
