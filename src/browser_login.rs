//! Sign-in through the user's own Chrome/Edge window.
//! We open a private browser profile on Google's real login page; once the user has signed in
//! we read the session cookies over the browser's local DevTools port, store them, and close it.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PORT: u16 = 9338;
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

pub fn find_browser() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(b) = std::env::var_os(var) {
            let b = PathBuf::from(b);
            c.push(b.join("Microsoft/Edge/Application/msedge.exe"));
            c.push(b.join("Google/Chrome/Application/chrome.exe"));
            c.push(b.join("BraveSoftware/Brave-Browser/Application/brave.exe"));
        }
    }
    for p in ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/microsoft-edge", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"] {
        c.push(PathBuf::from(p));
    }
    c.into_iter().find(|p| p.exists())
}

#[derive(Clone, Debug)]
pub struct Cookie {
    pub domain: String,
    pub name: String,
    pub value: String,
    pub path: String,
    pub secure: bool,
    pub expires: i64,
}

fn http_get(url: &str) -> Option<String> {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build().get(url).call().ok()?.into_string().ok()
}

/// Reads every cookie from a browser listening on the DevTools `port`.
pub fn fetch_cookies(port: u16) -> Result<Vec<Cookie>, String> {
    let v: Value = serde_json::from_str(&http_get(&format!("http://127.0.0.1:{port}/json/version")).ok_or("browser not ready")?).map_err(|e| e.to_string())?;
    let ws = v["webSocketDebuggerUrl"].as_str().ok_or("no debugger url")?.to_string();
    let (mut sock, _) = tungstenite::connect(ws).map_err(|e| e.to_string())?;
    sock.send(tungstenite::Message::text(json!({"id": 1, "method": "Storage.getCookies"}).to_string())).map_err(|e| e.to_string())?;
    loop {
        let m = sock.read().map_err(|e| e.to_string())?;
        if let tungstenite::Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
            if v["id"] == 1 {
                let arr = v["result"]["cookies"].as_array().ok_or("no cookies in reply")?;
                let out = arr
                    .iter()
                    .map(|c| Cookie {
                        domain: c["domain"].as_str().unwrap_or("").to_string(),
                        name: c["name"].as_str().unwrap_or("").to_string(),
                        value: c["value"].as_str().unwrap_or("").to_string(),
                        path: c["path"].as_str().unwrap_or("/").to_string(),
                        secure: c["secure"].as_bool().unwrap_or(false),
                        expires: c["expires"].as_f64().unwrap_or(0.0) as i64,
                    })
                    .collect();
                let _ = sock.close(None);
                return Ok(out);
            }
        }
    }
}

pub fn to_netscape(c: &[Cookie]) -> String {
    let mut o = String::from("# Netscape HTTP Cookie File\n");
    for k in c {
        let d = k.domain.trim_start_matches('.');
        if !(d == "youtube.com" || d.ends_with(".youtube.com") || d == "google.com" || d.ends_with(".google.com")) {
            continue;
        }
        let sub = k.domain.starts_with('.');
        o.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            k.domain,
            if sub { "TRUE" } else { "FALSE" },
            k.path,
            if k.secure { "TRUE" } else { "FALSE" },
            k.expires.max(0),
            k.name,
            k.value
        ));
    }
    o
}

fn kill(child: &mut Child, profile: &Path) {
    let _ = child.kill();
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(400));
    let _ = std::fs::remove_dir_all(profile);
}

/// Opens the login window and waits (up to 10 minutes) for a signed-in session. Blocking: run on a thread.
pub fn run(cancel: Arc<AtomicBool>) -> Result<(), String> {
    let exe = find_browser().ok_or("Couldn't find Chrome or Edge on this computer.")?;
    let profile = crate::settings::config_dir().ok_or("no config folder")?.join("signin-profile");
    let _ = std::fs::remove_dir_all(&profile);
    let mut cmd = Command::new(exe);
    cmd.arg(format!("--remote-debugging-port={PORT}"))
        .arg("--remote-allow-origins=*")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--window-size=520,760", LOGIN_URL]);
    let mut child = cmd.spawn().map_err(|e| format!("couldn't open the browser ({e})"))?;
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(1500));
        if cancel.load(Ordering::Relaxed) {
            kill(&mut child, &profile);
            return Err("cancelled".into());
        }
        if start.elapsed() > Duration::from_secs(600) {
            kill(&mut child, &profile);
            return Err("sign-in timed out".into());
        }
        if matches!(child.try_wait(), Ok(Some(_))) && http_get(&format!("http://127.0.0.1:{PORT}/json/version")).is_none() {
            return Err("the sign-in window was closed before finishing".into());
        }
        let Ok(cookies) = fetch_cookies(PORT) else { continue };
        let txt = to_netscape(&cookies);
        let parsed = crate::yt::parse_cookies_txt(&txt);
        if crate::yt::auth_from_cookies(&parsed).is_some() {
            std::thread::sleep(Duration::from_millis(1500)); // let the YouTube cookies settle
            let cookies = fetch_cookies(PORT).unwrap_or(cookies);
            let path = crate::settings::config_dir().ok_or("no config folder")?.join("yt-cookies-new.txt");
            std::fs::write(&path, to_netscape(&cookies)).map_err(|e| e.to_string())?;
            kill(&mut child, &profile);
            let r = crate::yt::import_cookies(&path).map(|_| ());
            let _ = std::fs::remove_file(&path);
            return r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn reads_cookies_over_devtools_and_signs_in() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // 1st connection: /json/version
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b);
            let body = format!(r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/x"}}"#);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            drop(s);
            // 2nd: websocket
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            let _ = ws.read().unwrap();
            let reply = json!({"id":1,"result":{"cookies":[
                {"name":"__Secure-3PAPISID","value":"PAPI","domain":".youtube.com","path":"/","secure":true,"expires":1900000000.0},
                {"name":"__Secure-3PSID","value":"PSID","domain":".google.com","path":"/","secure":true,"expires":1900000000.0},
                {"name":"x","value":"y","domain":".other.com","path":"/","secure":false,"expires":-1.0}]}});
            ws.send(tungstenite::Message::text(reply.to_string())).unwrap();
        });
        let c = fetch_cookies(port).unwrap();
        assert_eq!(c.len(), 3);
        let t = to_netscape(&c);
        assert!(!t.contains("other.com"));
        let a = crate::yt::auth_from_cookies(&crate::yt::parse_cookies_txt(&t)).expect("signed in");
        assert_eq!(a.sapisid, "PAPI");
    }
}
