#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]
mod anim;
mod artbg;
mod audio;
mod discord;
mod draw;
mod fast;
mod fmp4;
mod glass;
#[cfg(any(windows, target_os = "macos"))]
mod host;
mod intro;
mod library;
mod lyrics;
mod media;
mod playlists;
mod queue;
mod settings;
mod browser_login;
mod stream;
mod text;
mod translit;
mod ui;
mod yt;

use std::time::Instant;
use ui::App;

#[cfg(windows)]
fn fine_timer() {
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(p: u32) -> u32;
    }
    unsafe {
        timeBeginPeriod(1);
    }
}
#[cfg(not(windows))]
fn fine_timer() {}

fn has_flag(f: &str) -> bool {
    std::env::args().any(|a| a == f)
}

/// `--size WxH` for the headless tools (default 1280x820).
fn size_arg() -> (u32, u32) {
    std::env::args()
        .skip_while(|a| a != "--size")
        .nth(1)
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
        .unwrap_or((1280, 820))
}

fn parse_args() -> (Option<String>, bool, f32, bool, String) {
    let a: Vec<String> = std::env::args().collect();
    let mut shot = None;
    let (mut np, mut t, mut selftest, mut page) = (false, 6.0f32, false, String::from("home"));
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--screenshot" => {
                shot = a.get(i + 1).cloned();
                i += 1;
            }
            "--np" => np = true,
            "--t" => {
                t = a.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(6.0);
                i += 1;
            }
            "--page" => {
                page = a.get(i + 1).cloned().unwrap_or_default();
                i += 1;
            }
            "--selftest" => selftest = true,
            _ => {}
        }
        i += 1;
    }
    (shot, np, t, selftest, page)
}

fn main() {
    let (shot, np, t, selftest, page) = parse_args();
    if let Some(i) = std::env::args().position(|a| a == "--streamtest") {
        // --streamtest <url>: open a progressive HTTP source and decode it, then seek
        let url = std::env::args().nth(i + 1).unwrap_or_default();
        let gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        let t0 = Instant::now();
        let src = match stream::HttpSource::open(&url, vec![], 1, gen) {
            Ok(s) => s,
            Err(e) => return println!("open failed: {e}"),
        };
        let mut d = match audio::Dec::open_source(Box::new(src), "m4a") {
            Some(d) => d,
            None => return println!("decode: unsupported"),
        };
        println!("opened in {:?}: {} Hz, {} ch", t0.elapsed(), d.rate, d.ch);
        let (mut buf, mut frames) = (Vec::new(), 0usize);
        while d.next(&mut buf) {
            frames += buf.len() / d.ch;
            buf.clear();
        }
        println!("decoded {:.2}s", frames as f32 / d.rate as f32);
        println!("seek(2.0): {}", d.seek(2.0));
        let mut n = 0;
        while d.next(&mut buf) {
            n += buf.len() / d.ch;
            buf.clear();
        }
        println!("after seek: {:.2}s remain", n as f32 / d.rate as f32);
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--yttest") {
        // --yttest <video id>: find the song's link, then decode the whole song and report where it ends
        let id = std::env::args().nth(i + 1).unwrap_or_default();
        let t0 = Instant::now();
        let r = match yt::resolve(None, &id) {
            Ok(r) => r,
            Err(e) => return println!("resolve failed: {e}"),
        };
        println!("resolved in {:?}", t0.elapsed());
        let gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        if let Some(out) = std::env::args().nth(i + 2) {
            // --yttest <video id> <file>: save the song's audio instead
            use std::io::Read;
            let mut bytes = Vec::new();
            return match stream::HttpSource::open(&r.url, r.headers, 1, gen).map(|mut s| s.read_to_end(&mut bytes)) {
                Ok(Ok(n)) => println!("saved {n} bytes: {:?}", std::fs::write(&out, &bytes)),
                e => println!("download failed: {e:?}"),
            };
        }
        let src = match stream::HttpSource::open(&r.url, r.headers, 1, gen) {
            Ok(s) => s,
            Err(e) => return println!("open failed: {e}"),
        };
        let mut d = match audio::Dec::open_source(Box::new(src), "m4a") {
            Some(d) => d,
            None => return println!("decode: unsupported"),
        };
        println!("opened in {:?}: {} Hz, {} ch, listed {:.1}s, {}", t0.elapsed(), d.rate, d.ch, d.duration, d.fmt);
        let (mut buf, mut frames) = (Vec::new(), 0usize);
        while d.next(&mut buf) {
            frames += buf.len() / d.ch.max(1);
            buf.clear();
        }
        println!("decoded {:.2}s of {:.2}s in {:?}, connection lost: {}", frames as f64 / d.rate as f64, d.duration, t0.elapsed(), d.broken);
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--suggesttest") {
        // --suggesttest <text>: ask for search suggestions and print them
        let q = std::env::args().nth(i + 1).unwrap_or_default();
        let t0 = Instant::now();
        let v = yt::suggest(&q);
        println!("{} suggestions in {:.2}s: {v:?}", v.len(), t0.elapsed().as_secs_f32());
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--lyricstest") {
        // --lyricstest <title> <artist> [seconds]: ask the lyrics sources and report what came back
        let arg = |n: usize| std::env::args().nth(i + n).unwrap_or_default();
        let q = lyrics::Query { title: arg(1), artist: arg(2), album: String::new(), dur: arg(3).parse().unwrap_or(0.0), video_id: None };
        let t0 = Instant::now();
        let l = lyrics::fetch(&q);
        println!("{} lines in {:.1}s, word-synced: {}, untimed: {}", l.lines.len(), t0.elapsed().as_secs_f32(), l.word_synced, l.plain);
        for (n, (t, text)) in l.lines.iter().take(4).enumerate() {
            println!("{t:7.2}  {text}  {:?}", l.words[n].iter().map(|w| (w.0, w.1)).collect::<Vec<_>>());
        }
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--romantest") {
        // --romantest <text>: the text in English letters, worked out here and as Google Translate gives it
        let t = std::env::args().nth(i + 1).unwrap_or_default();
        let lines: Vec<String> = t.lines().map(str::to_string).collect();
        println!("here:   {:?}", translit::offline_all(&lines));
        println!("online: {:?}", translit::online(&lines));
        return;
    }
    if selftest {
        let f = std::env::args().last().unwrap_or_default();
        let path = std::path::Path::new(&f);
        let meta = audio::read_meta(path, true);
        match meta {
            Some(m) => println!("meta: '{}' / '{}' / '{}' dur={:.2}s art={}", m.title, m.artist, m.album, m.duration, m.art.is_some()),
            None => println!("meta: unreadable"),
        }
        if let Some(mut d) = audio::Dec::open(path) {
            let mut buf = Vec::new();
            let mut frames = 0usize;
            while d.next(&mut buf) {
                frames += buf.len() / d.ch;
                buf.clear();
            }
            println!("decoded {} frames @ {} Hz, {} ch => {:.2}s", frames, d.rate, d.ch, frames as f32 / d.rate as f32);
            if d.seek(1.0) {
                let mut n = 0;
                while d.next(&mut buf) {
                    n += buf.len() / d.ch;
                    buf.clear();
                }
                println!("after seek(1.0s): {} frames remain", n);
            }
        } else {
            println!("decode: failed to open");
        }
        return;
    }
    if has_flag("--bench") {
        let (bw, bh) = size_arg();
        let scale = std::env::args().skip_while(|a| a != "--scale").nth(1).and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let mut app = App::demo(bw, bh, scale);
        app.play_idx_demo(3);
        if page == "stream" {
            app.demo_stream(Some(1));
        }
        if np {
            app.open_np_demo();
        }
        for _ in 0..90 {
            app.update(1.0 / 60.0);
            app.render();
        }
        let t0 = Instant::now();
        let n = 120;
        for _ in 0..n {
            app.update(1.0 / 60.0);
            app.render();
        }
        let steady = t0.elapsed().as_secs_f32() * 1000.0 / n as f32;
        if has_flag("--trans") {
            for open in [true, false, true, false] {
                app.set_np_target_demo(open);
                let mut ts = Vec::new();
                for _ in 0..45 {
                    let t = Instant::now();
                    app.update(1.0 / 60.0);
                    let tu = t.elapsed().as_secs_f32() * 1000.0;
                    app.render();
                    ts.push(t.elapsed().as_secs_f32() * 1000.0);
                    if has_flag("--frames") && tu > 1.0 {
                        println!("   (update took {tu:.1} ms)");
                    }
                }
                let mx = ts.iter().cloned().fold(0.0, f32::max);
                println!("{} : max {:.1} ms, avg {:.1} ms", if open { "open " } else { "close" }, mx, ts.iter().sum::<f32>() / ts.len() as f32);
                if has_flag("--frames") {
                    println!("   {}", ts.iter().map(|t| format!("{t:.0}")).collect::<Vec<_>>().join(" "));
                }
            }
        }
        println!("{steady:.2} ms/frame");
        return;
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--introframes").nth(1) {
        // --introframes <dir>: render the start-up animation to PNGs at 60 fps
        let mut app = App::demo(1280, 820, 1.0);
        app.play_idx_demo(3);
        for _ in 0..90 {
            app.update(1.0 / 60.0);
            app.render();
        }
        app.start_intro_demo();
        let (mut worst, mut ms, total) = (0.0f32, Vec::new(), ((intro::END + 0.8) * 60.0) as usize);
        for i in 0..total {
            app.update(1.0 / 60.0);
            let t0 = Instant::now();
            app.render();
            let took = t0.elapsed().as_secs_f32() * 1000.0;
            worst = worst.max(took);
            ms.push(took);
            app.cv.frame.save_png(format!("{dir}/{i:04}.png")).expect("png");
        }
        ms.sort_by(f32::total_cmp);
        println!("{total} frames, median render {:.1} ms, slowest {worst:.1} ms", ms[ms.len() / 2]);
        return;
    }
    if let Some(out) = shot {
        let (w, h) = size_arg();
        let mut app = App::demo(w, h, 1.0);
        if has_flag("--helper-missing") {
            app.set_helper_missing_demo();
        }
        if page == "stream" || has_flag("--yt") {
            app.demo_stream(if has_flag("--playing") || np { Some(1) } else { None });
        } else {
            app.play_idx_demo(3);
        }
        match page.as_str() {
            "library" => app.set_page_demo(ui::Page::Library),
            "search" => app.set_page_demo(ui::Page::Search),
            "settings" => {
                app.set_page_demo(ui::Page::Settings);
                if let Some(v) = std::env::args().skip_while(|a| a != "--scroll").nth(1).and_then(|v| v.parse::<f32>().ok()) {
                    app.set_scroll_demo(v);
                }
            }
            _ => {}
        }
        if has_flag("--signed") {
            app.demo_account();
        }
        if has_flag("--playlists") || has_flag("--playlist") {
            let modal = std::env::args().skip_while(|a| a != "--modal").nth(1).unwrap_or_default();
            app.demo_playlists(has_flag("--playlist"), &modal);
        }
        if has_flag("--queue") {
            app.demo_queue(has_flag("--shuffle"));
        }
        if has_flag("--suggest") {
            app.demo_suggestions();
        }
        if has_flag("--lyrics") {
            app.set.lyrics_show = true;
        }
        if has_flag("--acctpl") {
            app.demo_account_playlist();
        }
        if has_flag("--hindi") {
            app.demo_hindi_lyrics(has_flag("--roman"));
        }
        let dt = 1.0 / 60.0;
        app.render();
        for _ in 0..30 {
            app.update(dt);
        }
        if np {
            app.open_np_demo();
        }
        let frames = (t * 60.0) as usize;
        for _ in 0..frames {
            app.update(dt);
        }
        // --hover X Y: put the mouse there and let the hover animation run for --ht seconds (default: to the end)
        if let Some(i) = std::env::args().position(|a| a == "--hover") {
            let num = |n: usize| std::env::args().nth(i + n).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let ht = std::env::args().skip_while(|a| a != "--ht").nth(1).and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
            app.render();
            app.mouse_move(num(1), num(2));
            for _ in 0..(ht * 60.0) as usize {
                app.update(dt);
                app.render();
            }
        }
        app.render();
        app.cv.frame.save_png(&out).expect("png");
        println!("wrote {out}");
        return;
    }
    // a few render threads are enough; one per core wastes CPU waking up every frame
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let _ = rayon::ThreadPoolBuilder::new().num_threads((cores / 4).clamp(2, 4)).build_global();
    std::thread::spawn(|| {
        yt::ensure_deno();
    });
    fine_timer();
    #[cfg(any(windows, target_os = "macos"))]
    host::run();
    #[cfg(not(any(windows, target_os = "macos")))]
    eprintln!("Lushbeat's window runs on Windows 10 and 11. Here only the tools work: --screenshot, --bench, --selftest.");
}
