//! Lyrics: the shared model (lines with word timing), the parsers (LRC, enhanced LRC, TTML, LyricsPlus JSON)
//! and the provider chain.
//!
//! Lyrics providers — credit to lrc.red, BiniLyrics, BetterLyrics, LyricsPlus, SimpMusic, Unison, Megalobiz,
//! KuGou, LRCLIB and Genius.

use serde_json::Value;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// One timed piece of a line: start, end (seconds) and how many visible (non-space) characters it covers.
pub type Word = (f32, f32, usize);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    /// Line start time and text.
    pub lines: Vec<(f32, String)>,
    /// Per line: the timed pieces, in reading order. Their character counts add up to the line's visible characters.
    pub words: Vec<Vec<Word>>,
    /// True when the word timing comes from the source; false when it is spread across the line by word length.
    pub word_synced: bool,
    /// True for lyrics without any timing (they scroll with the song's progress instead).
    pub plain: bool,
}

impl Lyrics {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

fn visible(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

/// A timed text piece as the sources give it: (start, end, text). `end <= start` means "unknown".
type Piece = (f32, f32, String);

/// Builds lyrics from lines of timed pieces. Lines without pieces get their timing estimated.
fn build(raw: Vec<(f32, f32, String, Vec<Piece>)>) -> Lyrics {
    let mut raw: Vec<_> = raw.into_iter().filter(|l| l.0.is_finite() && l.0 >= 0.0).collect();
    raw.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Lyrics::default();
    let mut any_words = false;
    let n = raw.len();
    for i in 0..n {
        let (t, end, text, pieces) = &raw[i];
        let next = raw.get(i + 1).map(|l| l.0);
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let total = visible(&text);
        let mut words: Vec<Word> = Vec::new();
        if pieces.iter().map(|p| visible(&p.2)).sum::<usize>() == total && total > 0 {
            for (j, p) in pieces.iter().enumerate() {
                let c = visible(&p.2);
                if c == 0 {
                    continue;
                }
                // a piece without its own end lasts until the next piece (or the line's end)
                let fallback = pieces.get(j + 1).map(|q| q.0).or(if *end > p.0 { Some(*end) } else { next }).unwrap_or(p.0 + 0.6);
                let e = if p.1 > p.0 { p.1 } else { fallback.max(p.0 + 0.05).min(p.0 + 4.0) };
                words.push((p.0, e, c));
            }
            any_words |= words.len() > 1;
        }
        if words.is_empty() {
            words = estimate(*t, if *end > *t { Some(*end) } else { next }, &text);
        }
        out.lines.push((*t, text));
        out.words.push(words);
    }
    out.word_synced = any_words;
    out
}

/// Spreads a line's words between its start and the next line, by word length.
fn estimate(t: f32, until: Option<f32>, text: &str) -> Vec<Word> {
    let total = visible(text);
    if total == 0 {
        return Vec::new();
    }
    let avail = until.map_or(5.0, |u| (u - t).max(0.2));
    // sung at a natural pace: a long instrumental gap after the line must not stretch it
    let span = (avail * 0.92).min(0.6 + total as f32 * 0.16).max(avail.min(0.4));
    let weight: f32 = text.split_whitespace().map(|w| w.chars().count() as f32 + 1.0).sum();
    let mut at = t;
    let mut out = Vec::new();
    for w in text.split_whitespace() {
        let c = w.chars().count();
        let d = span * (c as f32 + 1.0) / weight;
        out.push((at, at + d * 0.94, c));
        at += d;
    }
    out
}

/// Word timing for a line whose words were rewritten in other letters: each word keeps its moment when the
/// words still match one to one, otherwise they are spread over the time the line took.
pub fn retime(old_text: &str, old: &[Word], new_text: &str) -> Vec<Word> {
    let mut times: Vec<(f32, f32)> = Vec::new();
    for &(t0, t1, n) in old {
        for j in 0..n {
            times.push((t0 + (t1 - t0) * j as f32 / n as f32, t0 + (t1 - t0) * (j + 1) as f32 / n as f32));
        }
    }
    let new: Vec<usize> = new_text.split_whitespace().map(|w| w.chars().count()).collect();
    if times.is_empty() || new.is_empty() {
        return Vec::new();
    }
    let was: Vec<usize> = old_text.split_whitespace().map(|w| w.chars().count()).collect();
    if was.len() == new.len() && was.iter().sum::<usize>() == times.len() {
        let mut at = 0;
        return was
            .iter()
            .zip(&new)
            .map(|(&c, &n)| {
                let w = (times[at].0, times[at + c - 1].1, n);
                at += c;
                w
            })
            .collect();
    }
    let (a, b) = (times[0].0, times[times.len() - 1].1);
    let weight: f32 = new.iter().map(|&c| c as f32 + 1.0).sum();
    let mut at = a;
    new.iter()
        .map(|&c| {
            let d = (b - a) * (c as f32 + 1.0) / weight;
            let w = (at, at + d, c);
            at += d;
            w
        })
        .collect()
}

fn parse_stamp(tag: &str) -> Option<f32> {
    let (m, s) = tag.split_once(':')?;
    let (m, s) = (m.trim().parse::<f32>().ok()?, s.trim().parse::<f32>().ok()?);
    Some(m * 60.0 + s)
}

/// LRC, including enhanced LRC with `<mm:ss.xx>` word stamps.
pub fn parse_lrc(text: &str) -> Lyrics {
    let mut raw = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else { break };
            match parse_stamp(&rest[1..end]) {
                Some(t) => times.push(t),
                None => {
                    times.clear();
                    break;
                }
            }
            rest = &rest[end + 1..];
        }
        if times.is_empty() {
            continue;
        }
        // split "<00:12.30>word <00:12.80>word" into timed pieces
        let (mut clean, mut pieces): (String, Vec<Piece>) = (String::new(), Vec::new());
        let mut cur: Option<f32> = None;
        let mut buf = String::new();
        let mut s = rest.trim();
        while !s.is_empty() {
            if let Some(stripped) = s.strip_prefix('<') {
                if let Some(e) = stripped.find('>') {
                    if let Some(t) = parse_stamp(&stripped[..e]) {
                        if let Some(t0) = cur {
                            pieces.push((t0, t, std::mem::take(&mut buf)));
                        } else {
                            buf.clear();
                        }
                        cur = Some(t);
                        s = &stripped[e + 1..];
                        continue;
                    }
                }
            }
            let ch = s.chars().next().unwrap();
            clean.push(ch);
            buf.push(ch);
            s = &s[ch.len_utf8()..];
        }
        if let Some(t0) = cur {
            pieces.push((t0, 0.0, buf));
        }
        // word stamps only describe the first time tag of a repeated line
        for (n, t) in times.iter().enumerate() {
            raw.push((*t, 0.0, clean.clone(), if n == 0 { pieces.clone() } else { Vec::new() }));
        }
    }
    build(raw)
}

fn ttml_time(s: &str) -> Option<f32> {
    let s = s.trim().trim_end_matches('s');
    let mut total = 0.0f32;
    for part in s.split(':') {
        total = total * 60.0 + part.trim().parse::<f32>().ok()?;
    }
    Some(total)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        let before_ok = at == 0 || tag[..at].ends_with(|c: char| c.is_whitespace());
        let rest = tag[at + name.len()..].trim_start();
        if before_ok && rest.starts_with('=') {
            let rest = rest[1..].trim_start();
            let q = rest.chars().next()?;
            if q == '"' || q == '\'' {
                let end = rest[1..].find(q)?;
                return Some(&rest[1..1 + end]);
            }
        }
        from = at + name.len();
    }
    None
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        o.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(e) = rest.find(';').filter(|e| *e <= 10) else {
            o.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..e];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                o.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                o.push('&');
                rest = &rest[1..];
            }
        }
    }
    o.push_str(rest);
    o
}

/// TTML as Apple Music, lrc.red, BetterLyrics and Unison serve it: `<p begin end>` lines holding
/// `<span begin end>` words or syllables. Background vocals, translations and romanisations are left out.
pub fn parse_ttml(xml: &str) -> Lyrics {
    let mut raw = Vec::new();
    let mut rest = xml;
    loop {
        // next "<p " or "<p>" opening tag
        let Some(start) = find_tag(rest, "p") else { break };
        let after = &rest[start..];
        let Some(open_end) = after.find('>') else { break };
        let open = &after[..open_end];
        let body_from = open_end + 1;
        let Some(close) = after[body_from..].find("</p>") else { break };
        let body = &after[body_from..body_from + close];
        rest = &after[body_from + close + 4..];
        let Some(t) = attr(open, "begin").and_then(ttml_time) else { continue };
        let end = attr(open, "end").and_then(ttml_time).unwrap_or(0.0);

        let (mut text, mut pieces): (String, Vec<Piece>) = (String::new(), Vec::new());
        // stack of open spans: (timing if any, skipped)
        let mut stack: Vec<(Option<(f32, f32)>, bool)> = Vec::new();
        let mut s = body;
        while !s.is_empty() {
            if let Some(lt) = s.find('<') {
                let chunk = &s[..lt];
                push_text(chunk, &stack, &mut text, &mut pieces);
                let Some(gt) = s[lt..].find('>') else { break };
                let tag = &s[lt + 1..lt + gt];
                s = &s[lt + gt + 1..];
                if tag.starts_with('/') {
                    stack.pop();
                } else if tag.starts_with("br") {
                    push_text(" ", &stack, &mut text, &mut pieces);
                } else if !tag.ends_with('/') {
                    let role = attr(tag, "ttm:role").or_else(|| attr(tag, "role")).unwrap_or("");
                    let skip = stack.last().map_or(false, |p| p.1) || matches!(role, "x-bg" | "x-translation" | "x-roman");
                    let timing = attr(tag, "begin").and_then(ttml_time).map(|b| (b, attr(tag, "end").and_then(ttml_time).unwrap_or(0.0)));
                    stack.push((timing, skip));
                }
            } else {
                push_text(s, &stack, &mut text, &mut pieces);
                break;
            }
        }
        if visible(&text) > 0 {
            raw.push((t, end, text, pieces));
        }
    }
    build(raw)
}

fn find_tag(s: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    let pat = format!("<{name}");
    while let Some(i) = s[from..].find(&pat) {
        let at = from + i;
        match s[at + pat.len()..].chars().next() {
            Some(c) if c == '>' || c.is_whitespace() => return Some(at),
            _ => from = at + pat.len(),
        }
    }
    None
}

fn push_text(chunk: &str, stack: &[(Option<(f32, f32)>, bool)], text: &mut String, pieces: &mut Vec<Piece>) {
    if chunk.is_empty() || stack.last().map_or(false, |p| p.1) {
        return;
    }
    let chunk = unescape(chunk);
    let timing = stack.iter().rev().find_map(|p| p.0);
    if chunk.trim().is_empty() {
        // whitespace between words: one space, attached to the word before it
        if !text.is_empty() && !text.ends_with(' ') {
            text.push(' ');
            if let Some(last) = pieces.last_mut() {
                last.2.push(' ');
            }
        }
        return;
    }
    text.push_str(&chunk);
    match timing {
        Some((b, e)) => pieces.push((b, e, chunk)),
        // untimed text inside a timed line rides along with the word before it
        None => match pieces.last_mut() {
            Some(last) => last.2.push_str(&chunk),
            None => {}
        },
    }
}

/// LyricsPlus ("KPOE") JSON: lines with a `syllabus` of timed syllables, all in milliseconds.
pub fn parse_lyricsplus(v: &Value) -> Lyrics {
    let Some(arr) = v.get("lyrics").and_then(|l| l.as_array()) else { return Lyrics::default() };
    let ms = |x: &Value| x.as_f64().map(|n| n as f32 / 1000.0);
    let mut raw = Vec::new();
    for l in arr {
        let Some(t) = l.get("time").and_then(ms) else { continue };
        let end = l.get("duration").and_then(ms).map_or(0.0, |d| t + d);
        let mut pieces: Vec<Piece> = Vec::new();
        if let Some(sy) = l.get("syllabus").and_then(|s| s.as_array()) {
            for p in sy {
                if p.get("isBackground").and_then(|b| b.as_bool()) == Some(true) {
                    continue;
                }
                let (Some(pt), Some(txt)) = (p.get("time").and_then(ms), p.get("text").and_then(|x| x.as_str())) else { continue };
                let pe = p.get("duration").and_then(ms).map_or(0.0, |d| pt + d);
                pieces.push((pt, pe, txt.to_string()));
            }
        }
        let text = if pieces.is_empty() { l.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string() } else { pieces.iter().map(|p| p.2.as_str()).collect() };
        if visible(&text) > 0 {
            raw.push((t, end, text, pieces));
        }
    }
    build(raw)
}

/// Untimed lyrics: one entry per line, no timing.
pub fn plain(lines: Vec<String>) -> Lyrics {
    let lines: Vec<(f32, String)> = lines.into_iter().map(|l| (0.0, l.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    let words = vec![Vec::new(); lines.len()];
    Lyrics { lines, words, word_synced: false, plain: true }
}

/// A `.lrc` file next to the track.
pub fn find_local(track: &Path) -> Lyrics {
    match std::fs::read_to_string(track.with_extension("lrc")) {
        Ok(t) => parse_lrc(&t),
        Err(_) => Lyrics::default(),
    }
}

// ───────────────────────── providers ─────────────────────────

#[derive(Clone)]
pub struct Query {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub dur: f32,
    pub video_id: Option<String>,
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

const UA: &str = "Lushbeat/0.2 (desktop music player)";
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn get_text(url: &str, ua: &str) -> Option<String> {
    let resp = crate::stream::agent().get(url).set("User-Agent", ua).timeout(Duration::from_secs(12)).call().ok()?;
    resp.into_string().ok()
}

fn get_json(url: &str) -> Option<Value> {
    serde_json::from_str(&get_text(url, UA)?).ok()
}

/// Letters and digits only, lower-case, without bracketed extras: how names are compared.
fn norm(s: &str) -> String {
    let mut o = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' | '（' => depth += 1,
            ')' | ']' | '）' if depth > 0 => depth -= 1,
            _ if depth == 0 && c.is_alphanumeric() => o.extend(c.to_lowercase()),
            _ => {}
        }
    }
    if o.is_empty() {
        s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
    } else {
        o
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// lrc.red catalogue search (also reachable as BiniLyrics): picks the matching recording, then loads its TTML.
fn lrc_red(base: &str, q: &Query) -> Option<Lyrics> {
    let v = get_json(&format!("{base}?track={}&artist={}", enc(&q.title), enc(&q.artist)))?;
    let url = pick_lrc_red(&v, q)?;
    let l = parse_ttml(&get_text(&url, UA)?);
    (!l.is_empty()).then_some(l)
}

fn pick_lrc_red(v: &Value, q: &Query) -> Option<String> {
    let mut best: Option<(i32, f32, String)> = None;
    for r in v.get("results")?.as_array()? {
        let (Some(name), Some(url)) = (r["track_name"].as_str(), r["lyricsUrl"].as_str()) else { continue };
        if !url.starts_with("https://") || !same_name(name, &q.title) {
            continue;
        }
        if let Some(a) = r["artist_name"].as_str() {
            if !q.artist.is_empty() && !same_name(a, &q.artist) {
                continue;
            }
        }
        let off = r["duration"].as_f64().map_or(0.0, |d| (d as f32 - q.dur).abs());
        if q.dur > 1.0 && off > 6.0 {
            continue;
        }
        // word timing first, then the closest length
        let rank = if r["timing_type"].as_str() == Some("word") { 0 } else { 1 };
        if best.as_ref().map_or(true, |b| (rank, off) < (b.0, b.1)) {
            best = Some((rank, off, url.to_string()));
        }
    }
    best.map(|b| b.2)
}

fn betterlyrics(q: &Query) -> Option<Lyrics> {
    let mut u = format!("https://api.betterlyrics.org/getLyrics?s={}&a={}&al={}", enc(&q.title), enc(&q.artist), enc(&q.album));
    if q.dur > 1.0 {
        u.push_str(&format!("&d={}", q.dur.round() as u32));
    }
    let v = get_json(&u)?;
    let l = parse_ttml(v.get("ttml")?.as_str()?);
    (!l.is_empty()).then_some(l)
}

fn lyricsplus(q: &Query) -> Option<Lyrics> {
    for base in ["https://lyricsplus.binimum.org", "https://lyricsplus.prjktla.my.id"] {
        let mut u = format!("{base}/v2/lyrics/get?title={}&artist={}", enc(&q.title), enc(&q.artist));
        if !q.album.is_empty() {
            u.push_str(&format!("&album={}", enc(&q.album)));
        }
        if q.dur > 1.0 {
            u.push_str(&format!("&duration={}", q.dur.round() as u32));
        }
        let Some(v) = get_json(&u) else { continue };
        // the service answers with its best guess: make sure it names this song
        if let Some(t) = v["metadata"]["title"].as_str() {
            if !same_name(t, &q.title) {
                return None;
            }
        }
        let l = parse_lyricsplus(&v);
        if !l.is_empty() {
            return Some(l);
        }
    }
    None
}

fn unison(q: &Query) -> Option<Lyrics> {
    let mut u = format!("https://unison.boidu.dev/lyrics?song={}&artist={}", enc(&q.title), enc(&q.artist));
    if !q.album.is_empty() {
        u.push_str(&format!("&album={}", enc(&q.album)));
    }
    if q.dur > 1.0 {
        u.push_str(&format!("&duration={}", q.dur.round() as u32));
    }
    let v = get_json(&u)?;
    if v["success"].as_bool() != Some(true) {
        return None;
    }
    let d = &v["data"];
    let text = d["lyrics"].as_str()?;
    if d["syncType"].as_str().unwrap_or("").eq_ignore_ascii_case("plain") {
        return None;
    }
    let l = if text.trim_start().starts_with('<') { parse_ttml(text) } else { parse_lrc(text) };
    (!l.is_empty()).then_some(l)
}

fn megalobiz(q: &Query) -> Option<Lyrics> {
    let page = get_text(&format!("https://www.megalobiz.com/search/all?qry={}&display=more", enc(&format!("{} {}", q.title, q.artist))), BROWSER_UA)?;
    let link = megalobiz_link(&page, q)?;
    let page = get_text(&format!("https://www.megalobiz.com{link}"), BROWSER_UA)?;
    let l = megalobiz_lrc(&page)?;
    (!l.is_empty()).then_some(l)
}

/// First search hit whose name carries the song's title.
fn megalobiz_link(page: &str, q: &Query) -> Option<String> {
    let mut rest = page;
    while let Some(i) = rest.find("href=\"/lrc/maker/") {
        let s = &rest[i + 6..];
        let end = s.find('"')?;
        let link = &s[..end];
        rest = &s[end..];
        let name = link.trim_start_matches("/lrc/maker/");
        if norm(&name.replace('+', " ")).contains(&norm(&q.title)) {
            return Some(link.to_string());
        }
    }
    None
}

/// The LRC text sits in `<span id="lrc_…_lyrics">` with `<br>` line breaks.
fn megalobiz_lrc(page: &str) -> Option<Lyrics> {
    let mut from = 0;
    while let Some(i) = page[from..].find("<span id=\"lrc_") {
        let at = from + i;
        let open_end = at + page[at..].find('>')?;
        if page[at..open_end].contains("_lyrics") {
            let body_end = open_end + page[open_end..].find("</span>")?;
            let body = page[open_end + 1..body_end].replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
            return Some(parse_lrc(&unescape(&strip_tags(&body))));
        }
        from = open_end;
    }
    None
}

fn strip_tags(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut skip = false;
    for c in s.chars() {
        match c {
            '<' => skip = true,
            '>' if skip => skip = false,
            _ if !skip => o.push(c),
            _ => {}
        }
    }
    o
}

/// Genius has words only (no timing): asked last, when nothing timed was found.
fn genius(q: &Query) -> Option<Lyrics> {
    let v: Value = serde_json::from_str(&get_text(&format!("https://genius.com/api/search/multi?q={}", enc(&format!("{} {}", q.title, q.artist))), BROWSER_UA)?).ok()?;
    let mut url = None;
    'find: for sec in v["response"]["sections"].as_array()? {
        for hit in sec["hits"].as_array().into_iter().flatten() {
            let r = &hit["result"];
            let (Some(t), Some(u)) = (r["title"].as_str(), r["url"].as_str()) else { continue };
            let artist_ok = r["primary_artist"]["name"].as_str().map_or(false, |a| q.artist.is_empty() || same_name(a, &q.artist));
            if hit["type"].as_str() == Some("song") && same_name(t, &q.title) && artist_ok && u.starts_with("https://genius.com/") {
                url = Some(u.to_string());
                break 'find;
            }
        }
    }
    let l = plain(genius_lines(&get_text(&url?, BROWSER_UA)?));
    (l.lines.len() > 3).then_some(l)
}

/// The words live in `<div data-lyrics-container="true">` blocks; section headers like [Chorus] are dropped.
fn genius_lines(page: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(i) = rest.find("data-lyrics-container=\"true\"") {
        let s = &rest[i..];
        let Some(gt) = s.find('>') else { break };
        let s = &s[gt + 1..];
        // the block ends where its <div> closes (it holds nested <div>s for annotations)
        let (mut depth, mut at, mut end) = (1, 0, s.len());
        while let Some(lt) = s[at..].find('<') {
            let p = at + lt;
            if s[p..].starts_with("<div") {
                depth += 1;
            } else if s[p..].starts_with("</div") {
                depth -= 1;
                if depth == 0 {
                    end = p;
                    break;
                }
            }
            at = p + 1;
        }
        let body = s[..end].replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
        for line in unescape(&strip_tags(&body)).lines() {
            let line = line.trim();
            if !line.is_empty() && !(line.starts_with('[') && line.ends_with(']')) {
                out.push(line.to_string());
            }
        }
        rest = &s[end..];
    }
    out
}

/// Asks every timed source at once and takes the answers in priority order: a word-timed answer wins,
/// otherwise the first line-timed one. Genius (words only) is asked when nothing timed was found.
pub fn fetch(q: &Query) -> Lyrics {
    type Provider = Box<dyn FnOnce(&Query) -> Option<Lyrics> + Send>;
    let from_lines = |l: Vec<(f32, String)>| -> Option<Lyrics> {
        let l = build(l.into_iter().map(|(t, s)| (t, 0.0, s, Vec::new())).collect());
        (!l.is_empty()).then_some(l)
    };
    let providers: Vec<Provider> = vec![
        // lrc.red, with BiniLyrics (the same catalogue behind another address) as its stand-in
        Box::new(|q| lrc_red("https://lrc.red/api/v1", q).or_else(|| lrc_red("https://lyrics-api.binimum.org/", q))),
        Box::new(betterlyrics),
        Box::new(lyricsplus),
        Box::new(unison),
        Box::new(move |q| q.video_id.as_deref().and_then(|id| from_lines(crate::yt::simpmusic(id, q.dur)))),
        Box::new(move |q| from_lines(crate::yt::kugou(&q.title, &q.artist, &q.album, q.dur))),
        Box::new(move |q| from_lines(crate::yt::lrclib(&q.title, &q.artist, &q.album, q.dur))),
        Box::new(megalobiz),
    ];
    let n = providers.len();
    let (tx, rx) = mpsc::channel();
    for (i, p) in providers.into_iter().enumerate() {
        let (tx, q) = (tx.clone(), q.clone());
        std::thread::spawn(move || {
            let _ = tx.send((i, p(&q)));
        });
    }
    drop(tx);
    let mut got: Vec<Option<Option<Lyrics>>> = vec![None; n];
    let deadline = Instant::now() + Duration::from_secs(14);
    loop {
        // settled once nothing still pending could beat what has arrived
        let mut settled = true;
        for g in &got {
            match g {
                None => {
                    settled = false;
                    break;
                }
                Some(Some(l)) if l.word_synced => break,
                _ => {}
            }
        }
        if settled {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok((i, l)) => got[i] = Some(l),
            Err(_) => break,
        }
    }
    let done: Vec<Lyrics> = got.into_iter().flatten().flatten().collect();
    if let Some(l) = done.iter().find(|l| l.word_synced).or(done.first()) {
        return l.clone();
    }
    genius(q).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewritten_words_keep_their_moment() {
        // same number of words: each keeps its own time
        let old = vec![(1.0, 2.0, 3), (2.0, 3.0, 2), (3.0, 5.0, 2)];
        assert_eq!(retime("तुम ही हो", &old, "Tum hi ho"), vec![(1.0, 2.0, 3), (2.0, 3.0, 2), (3.0, 5.0, 2)]);
        // another number of words: spread over the line, counts match the new text
        let r = retime("君の名は", &[(10.0, 14.0, 4)], "Kimi no na wa");
        assert_eq!(r.iter().map(|w| w.2).collect::<Vec<_>>(), vec![4, 2, 2, 2]);
        assert!((r[0].0 - 10.0).abs() < 1e-3 && (r[3].1 - 14.0).abs() < 1e-3);
        assert!(retime("", &[], "x").is_empty());
    }

    const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata><ttm:agent type="person" xml:id="v1"/></metadata></head><body dur="3:21.570"><div begin="27.395" end="48.621"><p begin="27.395" end="28.960" ttm:agent="v1"><span begin="27.395" end="27.549">I</span> <span begin="27.549" end="27.740">been</span> <span begin="27.740" end="28.077">tryna</span> <span begin="28.077" end="28.960">call</span></p><p begin="1:00.5" end="1:03.0"><span begin="1:00.5" end="1:01.0">e</span><span begin="1:01.0" end="1:01.5">nough</span> <span begin="1:01.5" end="1:02.0">Tom &amp; I</span> <span ttm:role="x-bg"><span begin="1:02.0" end="1:03.0">(ooh)</span></span></p></div></body></tt>"#;

    #[test]
    fn ttml_gives_word_timing() {
        let l = parse_ttml(TTML);
        assert!(l.word_synced);
        assert_eq!(l.lines[0], (27.395, "I been tryna call".to_string()));
        assert_eq!(l.words[0], vec![(27.395, 27.549, 1), (27.549, 27.740, 4), (27.740, 28.077, 5), (28.077, 28.960, 4)]);
        // syllables join into one word, entities are decoded, background vocals are left out
        assert_eq!(l.lines[1].1, "enough Tom & I");
        assert_eq!(l.lines[1].0, 60.5);
        assert_eq!(l.words[1].iter().map(|w| w.2).collect::<Vec<_>>(), vec![1, 5, 5]);
    }

    #[test]
    fn word_counts_always_cover_the_line() {
        for l in [parse_ttml(TTML), parse_lrc("[00:01.00]Hello there world\n[00:04.00]<00:04.00>One <00:04.50>two <00:05.00>three\n[00:09.00]\n")] {
            for (i, (_, text)) in l.lines.iter().enumerate() {
                assert_eq!(l.words[i].iter().map(|w| w.2).sum::<usize>(), visible(text), "{text}");
            }
        }
    }

    #[test]
    fn enhanced_lrc_has_word_timing() {
        let l = parse_lrc("[00:04.00]<00:04.00>One <00:04.50>two <00:05.00>three\n[00:08.00]Next");
        assert!(l.word_synced);
        assert_eq!(l.lines[0].1, "One two three");
        assert_eq!(l.words[0][0], (4.0, 4.5, 3));
        assert_eq!(l.words[0][1], (4.5, 5.0, 3));
        // the last word has no end stamp: it lasts until the next line at most
        assert!(l.words[0][2].1 > 5.0 && l.words[0][2].1 <= 8.0);
    }

    #[test]
    fn plain_lrc_is_spread_across_the_line() {
        let l = parse_lrc("[00:10.00]Hello there\n[00:12.00]Bye");
        assert!(!l.word_synced && !l.plain);
        let w = &l.words[0];
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, 10.0);
        // words follow each other, in order, and finish before the next line starts
        assert!(w[0].1 <= w[1].0 + 1e-3 && w[1].1 <= 12.0);
    }

    #[test]
    fn lyricsplus_json() {
        let v: Value = serde_json::from_str(r#"{"type":"Word","lyrics":[{"time":27395,"duration":1565,"text":"I been tryna call","syllabus":[{"time":27395,"duration":154,"text":"I "},{"time":27549,"duration":191,"text":"been "},{"time":27740,"duration":337,"text":"tryna "},{"time":28077,"duration":883,"text":"call"}]}]}"#).unwrap();
        let l = parse_lyricsplus(&v);
        assert!(l.word_synced);
        assert_eq!(l.lines[0].1, "I been tryna call");
        assert!((l.words[0][3].1 - 28.96).abs() < 1e-3);
    }

    #[test]
    fn picks_the_word_timed_recording_of_the_right_length() {
        let v: Value = serde_json::from_str(r#"{"results":[
            {"artist_name":"The Weeknd, ROSALÍA","duration":216,"lyricsUrl":"https://lrc.red/s/B.ttml","timing_type":"line","track_name":"Blinding Lights (Remix)"},
            {"artist_name":"The Weeknd","duration":200,"lyricsUrl":"https://lrc.red/s/C.ttml","timing_type":"line","track_name":"Blinding Lights"},
            {"artist_name":"The Weeknd","duration":201,"lyricsUrl":"https://lrc.red/s/A.ttml","timing_type":"word","track_name":"Blinding Lights"},
            {"artist_name":"Someone Else","duration":200,"lyricsUrl":"https://lrc.red/s/D.ttml","timing_type":"word","track_name":"Other Song"}]}"#).unwrap();
        let q = Query { title: "Blinding Lights".into(), artist: "The Weeknd".into(), album: String::new(), dur: 200.0, video_id: None };
        assert_eq!(pick_lrc_red(&v, &q).as_deref(), Some("https://lrc.red/s/A.ttml"));
    }

    #[test]
    fn genius_page_lines() {
        let page = r#"<div data-lyrics-container="true" class="x">[Verse 1]<br/>First <a href="/1"><span>line</span></a><br/><div class="ad"><div>skip&amp;keep</div></div>Second line</div><p>footer</p>"#;
        assert_eq!(genius_lines(page), vec!["First line", "skip&keepSecond line"]);
        let l = plain(vec!["a".into(), "b".into()]);
        assert!(l.plain && l.words.len() == 2);
    }

    #[test]
    fn megalobiz_page() {
        let q = Query { title: "Blinding Lights".into(), artist: "The Weeknd".into(), album: String::new(), dur: 200.0, video_id: None };
        let search = r#"<a href="/lrc/maker/Other+Song.111">x</a><a href="/lrc/maker/The+Weeknd+Blinding+Lights.54321">y</a>"#;
        assert_eq!(megalobiz_link(search, &q).as_deref(), Some("/lrc/maker/The+Weeknd+Blinding+Lights.54321"));
        let page = r#"<span id="lrc_54321_title">t</span><span id="lrc_54321_lyrics">[00:27.39]I been tryna call<br>[00:30.18]I&#39;ve been on my own</span>"#;
        let l = megalobiz_lrc(page).unwrap();
        assert_eq!(l.lines[1], (30.18, "I've been on my own".to_string()));
    }
}
