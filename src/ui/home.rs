//! The Home shelves: Top picks, Recently played, Find your mood and Stations for you.
use super::*;

/// (name, what is searched, card colour, drawing)
const MOODS: [(&str, &str, [f32; 3], u8); 5] = [
    ("Feeling Blue", "sad songs", [0.16, 0.24, 0.73], 0),
    ("Energy", "high energy workout songs", [0.18, 0.60, 0.24], 1),
    ("Feel Good", "feel good happy songs", [0.97, 0.69, 0.02], 2),
    ("Love", "romantic love songs", [0.96, 0.31, 0.64], 3),
    ("Focus", "focus study instrumental music", [0.98, 0.54, 0.02], 4),
];
const FALLBACK_ARTISTS: [&str; 3] = ["Arijit Singh", "Karan Aujla", "The Weeknd"];

pub(super) enum HomeMsg {
    Releases(Vec<YtTrack>),
    Art(String, u32, Vec<u8>),
}

/// What a station card starts.
enum Station {
    Search(String),
    /// Songs like this one, leaving out the ones already heard.
    Like(String, Vec<String>),
    /// An artist, followed by similar ones.
    Artist(String),
}

impl App {
    fn top_artists(&self) -> Vec<String> {
        let mut count: Vec<(String, usize)> = Vec::new();
        let names = self.recent.iter().map(|t| &t.artist).chain(self.lib.iter().take(200).map(|t| &t.artist));
        for n in names {
            let first = n.split([',', '&', '•']).next().unwrap_or("").trim();
            if first.is_empty() || first.to_lowercase().starts_with("unknown") {
                continue;
            }
            match count.iter_mut().find(|c| c.0 == first) {
                Some(c) => c.1 += 1,
                None => count.push((first.to_string(), 1)),
            }
        }
        count.sort_by(|a, b| b.1.cmp(&a.1));
        let mut out: Vec<String> = count.into_iter().take(3).map(|c| c.0).collect();
        for f in FALLBACK_ARTISTS {
            if out.len() < 3 && !out.iter().any(|a| a == f) {
                out.push(f.to_string());
            }
        }
        out
    }

    /// Once per start, after the library scan: new releases and pictures for the shelves.
    pub(super) fn home_tick(&mut self) {
        if let Some(rx) = &self.home_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    HomeMsg::Releases(v) => self.releases = v,
                    HomeMsg::Art(key, size, rgba) => {
                        if let Some(px) = IntSize::from_wh(size, size).and_then(|s| Pixmap::from_vec(rgba, s)) {
                            self.home_art.insert(key, px);
                        }
                    }
                }
                self.awake = 0.5;
            }
        }
        if let Some((pg, res)) = self.station_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.station_rx = None;
            // the user may have started something else in the meantime
            if pg == self.play_gen {
                match res {
                    Ok(v) if !v.is_empty() => self.play_yt(v, 0),
                    Ok(_) => self.toast("Nothing was found for that station."),
                    Err(e) => self.toast(e),
                }
            }
        }
        if self.demo || self.scanning || !self.home_artists.is_empty() || self.page != Page::Home {
            return;
        }
        self.home_artists = self.top_artists();
        let artists = self.home_artists.clone();
        let recent = self.recent.first().map(|t| (t.id.clone(), t.art_url.clone()));
        let exe = self.ytdlp.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let art = |key: String, url: &str, size: u32| {
                if let Some(rgba) = yt::fetch_thumb(url, size) {
                    let _ = tx.send(HomeMsg::Art(key, size, rgba));
                }
            };
            if let Some((id, url)) = recent {
                art(id, &url, 360);
            }
            let mut releases: Vec<YtTrack> = Vec::new();
            for (i, name) in artists.iter().enumerate() {
                if i < 2 {
                    if let Ok(v) = yt::search(&format!("{name} new song"), exe.as_deref()) {
                        if let Some(t) = v.into_iter().find(|t| !releases.iter().any(|r| r.id == t.id)) {
                            art(t.id.clone(), &t.art_url, 360);
                            releases.push(t);
                            let _ = tx.send(HomeMsg::Releases(releases.clone()));
                        }
                    }
                }
                if let Ok(v) = yt::search(name, exe.as_deref()) {
                    for (j, t) in v.iter().take(3).enumerate() {
                        art(format!("artist:{i}:{j}"), &t.art_url, 160);
                    }
                }
            }
        });
        self.home_rx = Some(rx);
    }

    fn start_station(&mut self, s: Station, name: &str) {
        let exe = self.ytdlp.clone();
        let auth = self.auth.clone();
        let pg = self.play_gen;
        let (tx, rx) = mpsc::channel();
        self.toast(format!("Starting {name}…"));
        std::thread::spawn(move || {
            let res = match s {
                Station::Search(q) => yt::search(&q, exe.as_deref()),
                Station::Like(id, heard) => yt::radio(&id, auth.as_ref()).map(|v| v.into_iter().filter(|t| !heard.contains(&t.id)).collect()),
                Station::Artist(a) => yt::search(&a, exe.as_deref()).map(|mut v| {
                    if let Some(first) = v.first() {
                        let more = yt::radio(&first.id, auth.as_ref()).unwrap_or_default();
                        v.truncate(8);
                        let extra: Vec<YtTrack> = more.into_iter().filter(|t| !v.iter().any(|x| x.id == t.id)).collect();
                        v.extend(extra);
                    }
                    v
                }),
            };
            let _ = tx.send((pg, res));
        });
        self.station_rx = Some(rx);
    }

    fn my_station(&mut self) {
        let s = match self.recent.first() {
            Some(t) => Station::Like(t.id.clone(), Vec::new()),
            None => Station::Search("top hits".into()),
        };
        self.start_station(s, "your station");
    }

    pub(super) fn home_click(&mut self, n: u32) {
        match n {
            0 | 20 => self.my_station(),
            1 | 3 => {
                let i = if n == 1 { 0 } else { 1 };
                if i < self.releases.len() {
                    let l = self.releases.clone();
                    self.play_yt(l, i);
                } else {
                    self.start_station(Station::Search("new songs this week".into()), "new releases");
                }
            }
            2 => self.start_station(Station::Search(MOODS[1].1.into()), "Energy"),
            10..=14 => {
                let m = MOODS[(n - 10) as usize];
                self.start_station(Station::Search(m.1.into()), m.0);
            }
            21 => {
                let heard: Vec<String> = self.recent.iter().map(|t| t.id.clone()).collect();
                let s = match heard.len() {
                    0 => Station::Search("new music discovery mix".into()),
                    len => {
                        let i = self.rand() as usize % len;
                        Station::Like(heard[i].clone(), heard)
                    }
                };
                self.start_station(s, "Discovery Station");
            }
            22..=24 => {
                if let Some(a) = self.home_artists.get((n - 22) as usize).cloned() {
                    self.start_station(Station::Artist(a.clone()), &format!("{a} & similar artists"));
                }
            }
            _ => {}
        }
    }

    /// Hover lift and entrance shared by every card: returns its rectangle and opacity.
    fn card_box(&mut self, id: u32, x: f32, y: f32, w: f32, h: f32, i: usize, a: f32) -> ([f32; 4], f32) {
        let k = self.k;
        let hv = self.hov(id);
        let pr = self.prs(id);
        let e = ease_out_cubic((self.page_t - 0.05 * i as f32) / 0.5);
        let sc = 1.0 + 0.03 * hv - 0.03 * pr;
        let (bw, bh) = (w * sc, h * sc);
        let b = [x - (bw - w) * 0.5, y + (1.0 - e) * 20.0 * k - (bh - h) * 0.5 - 3.0 * k * hv, bw, bh];
        self.shadow_under(b[0], b[1], b[2], b[3], 18.0 * k, (22.0 + 8.0 * hv) * k, (10.0 + 3.0 * hv) * k, (0.45 + 0.15 * hv) * a * e, a * e);
        (b, a * e)
    }

    fn card_end(&mut self, id: u32, b: [f32; 4], a: f32, on: bool) {
        let k = self.k;
        stroke_rr(&mut self.cv.frame, b[0] + 0.5, b[1] + 0.5, b[2] - 1.0, b[3] - 1.0, 18.0 * k, 1.0 * k, WHITE, 0.10 * a);
        if on {
            self.hit(id, b[0], b[1], b[2], b[3]);
        }
    }

    fn art_at(&mut self, key: &str, seed: &str, x: f32, y: f32, s: f32, r: f32, a: f32) {
        if let Some(px) = self.home_art.get(key).or_else(|| self.pl_thumbs.get(key)) {
            draw_art(&mut self.cv.frame, px, x, y, s, s, r, a);
        } else {
            self.placeholder(seed, x, y, s, s, r, a);
        }
    }

    pub(super) fn top_picks(&mut self, x: f32, y: f32, cw: f32, a: f32, on: bool) -> f32 {
        let k = self.k;
        let gap = 22.0 * k;
        let n = (((cw + gap) / (190.0 * k + gap)) as usize).clamp(2, 4);
        let w = ((cw - gap * (n - 1) as f32) / n as f32).min(250.0 * k);
        let h = w * 1.32;
        self.section("Top picks for you", x, y, a);
        let top = y + 44.0 * k;
        for i in 0..n {
            let id = ID_HOME + i as u32;
            let (b, al) = self.card_box(id, x + i as f32 * (w + gap), top, w, h, i, a);
            let [bx, by, bw, bh] = b;
            let r = 18.0 * k;
            let (label, title, sub): (&str, String, String) = match i {
                0 => ("Made for you", "Your station".into(), self.recent.first().map_or("Songs picked for you".into(), |t| format!("Inspired by {}", t.title))),
                2 => ("Mood for you", "Energy".into(), "Keep it moving with high-voltage tracks".into()),
                _ => match self.releases.get(if i == 1 { 0 } else { 1 }) {
                    Some(t) => ("New release", t.title.clone(), t.artist.clone()),
                    None => ("New release", "Fresh music".into(), "This week's new songs".into()),
                },
            };
            match i {
                0 => {
                    gradient_rr(&mut self.cv.frame, bx, by, bw, bh, r, [0.98, 0.45, 0.30], [0.93, 0.10, 0.34], al);
                    // nested chevrons
                    for (j, o) in [0.0f32, 0.2, 0.4].iter().enumerate() {
                        let tip = (bx + bw * (0.94 - o), by + bh * 0.44);
                        let (dx, dy) = (bw * 0.42, bh * 0.30);
                        let pts = [(tip.0 - dx, tip.1 - dy), tip, (tip.0 - dx, tip.1 + dy)];
                        self.line(&pts, false, (2.6 - 0.4 * j as f32) * k, WHITE, (0.55 - 0.13 * j as f32) * al);
                    }
                }
                2 => {
                    gradient_rr(&mut self.cv.frame, bx, by, bw, bh, r, [0.10, 0.74, 0.30], [0.02, 0.56, 0.20], al);
                    self.mood_art(1, bx + bw * 0.5, by + bh * 0.40, bw * 0.40, al);
                }
                _ => {
                    let rel = self.releases.get(if i == 1 { 0 } else { 1 }).map(|t| t.id.clone()).unwrap_or_default();
                    fill_rr(&mut self.cv.frame, bx, by, bw, bh, r, [0.07, 0.06, 0.09], al);
                    self.art_at(&rel, &title, bx, by, bw, r, al);
                }
            }
            vgrad_rr(&mut self.cv.frame, bx, by + bh * 0.52, bw, bh * 0.48, r, ([0.0, 0.0, 0.0], 0.0), ([0.0, 0.0, 0.0], 0.82 * al));
            let (tx, tw) = (bx + 16.0 * k, bw - 32.0 * k);
            self.txt(label, tx, by + bh - 58.0 * k, 11.5 * k, true, WHITE, 0.72 * al, Some(tw));
            self.txt(&title, tx, by + bh - 36.0 * k, 16.0 * k, true, WHITE, al, Some(tw));
            self.txt(&sub, tx, by + bh - 16.0 * k, 12.0 * k, false, WHITE, 0.78 * al, Some(tw));
            self.card_end(id, b, al, on);
        }
        44.0 * k + h + 34.0 * k
    }

    fn line(&mut self, pts: &[(f32, f32)], close: bool, width: f32, rgb: [f32; 3], a: f32) {
        if a <= 0.003 {
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        if close {
            pb.close();
        }
        self.stroke_path(pb, width, rgb, a);
    }

    fn stroke_path(&mut self, pb: PathBuilder, width: f32, rgb: [f32; 3], a: f32) {
        let Some(path) = pb.finish() else { return };
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba(rgb[0], rgb[1], rgb[2], a.clamp(0.0, 1.0)).unwrap());
        paint.anti_alias = true;
        let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        self.cv.frame.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    /// The line drawing on a mood card, centred on (cx, cy) with half-size `s`.
    fn mood_art(&mut self, kind: u8, cx: f32, cy: f32, s: f32, a: f32) {
        let k = self.k;
        let (w, al) = (1.8 * k, 0.75 * a);
        let p = |x: f32, y: f32| (cx + x * s, cy + y * s);
        match kind {
            0 => {
                for i in 0..6 {
                    let f = i as f32;
                    let (rx, ry) = (s * (0.95 - 0.13 * f), s * (0.24 - 0.025 * f));
                    let y = cy - s * 0.66 + f * s * 0.27;
                    let mut pb = PathBuilder::new();
                    if let Some(r) = Rect::from_xywh(cx - rx, y - ry, 2.0 * rx, 2.0 * ry) {
                        pb.push_oval(r);
                    }
                    self.stroke_path(pb, w, [0.55, 0.85, 1.0], al);
                }
            }
            1 => self.line(&[p(-0.15, -0.95), p(0.9, -0.95), p(0.15, -0.1), p(0.9, -0.1), p(-0.9, 0.95), p(-0.1, 0.12), p(-0.9, 0.12)], true, w, [0.97, 0.95, 0.75], al),
            2 => {
                let mut pb = PathBuilder::new();
                pb.move_to(cx, cy - s);
                for (ex, ey) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
                    pb.quad_to(cx + (ex + ey) * 0.0, cy, cx + ex * s, cy + ey * s);
                }
                self.stroke_path(pb, w, WHITE, al);
            }
            3 => {
                let mut pb = PathBuilder::new();
                pb.move_to(cx, cy + s * 0.85);
                pb.cubic_to(cx - s * 1.5, cy - s * 0.2, cx - s * 0.75, cy - s * 1.25, cx, cy - s * 0.4);
                pb.cubic_to(cx + s * 0.75, cy - s * 1.25, cx + s * 1.5, cy - s * 0.2, cx, cy + s * 0.85);
                self.stroke_path(pb, w, WHITE, al);
            }
            _ => {
                for r in [1.0f32, 0.72, 0.46, 0.22] {
                    let mut pb = PathBuilder::new();
                    pb.push_circle(cx, cy, s * r);
                    self.stroke_path(pb, w, WHITE, al);
                }
            }
        }
    }

    pub(super) fn recently_played(&mut self, x: f32, y: f32, cw: f32, a: f32, on: bool) -> f32 {
        if self.recent.is_empty() {
            return 0.0;
        }
        let k = self.k;
        let (cs, gap) = (148.0 * k, 22.0 * k);
        let n = (((cw + gap) / (cs + gap)) as usize).clamp(1, 8);
        self.section("Recently played", x, y, a);
        let items: Vec<(String, String, String)> = self.recent.iter().take(n).map(|t| (t.id.clone(), t.title.clone(), t.artist.clone())).collect();
        for (i, (vid, title, artist)) in items.iter().enumerate() {
            let cx = x + i as f32 * (cs + gap);
            self.shelf_card(ID_RECENT + i as u32, cx, y + 44.0 * k, cs, title, artist, self.pl_thumbs.contains_key(vid), vid, i, a, on);
        }
        44.0 * k + cs + 70.0 * k
    }

    fn row_size(&self, cw: f32) -> (usize, f32, f32) {
        let k = self.k;
        let gap = 22.0 * k;
        let n = (((cw + gap) / (132.0 * k + gap)) as usize).clamp(2, 5);
        (n, ((cw - gap * (n - 1) as f32) / n as f32).min(182.0 * k), gap)
    }

    pub(super) fn moods(&mut self, x: f32, y: f32, cw: f32, a: f32, on: bool) -> f32 {
        let k = self.k;
        let (n, cs, gap) = self.row_size(cw);
        // a narrow window wraps the moods onto more rows, so none is lost
        self.section("Find your mood", x, y, a);
        for (i, m) in MOODS.iter().enumerate() {
            let id = ID_HOME + 10 + i as u32;
            let cx = x + (i % n) as f32 * (cs + gap);
            let cy = y + 44.0 * k + (i / n) as f32 * (cs + 62.0 * k);
            let (b, al) = self.card_box(id, cx, cy, cs, cs, i, a);
            fill_rr(&mut self.cv.frame, b[0], b[1], b[2], b[3], 18.0 * k, m.2, al);
            self.mood_art(m.3, b[0] + b[2] * 0.5, b[1] + b[3] * 0.52, b[2] * 0.34, al);
            self.txt(m.0, cx, cy + cs + 24.0 * k, 14.0 * k, true, WHITE, al, Some(cs));
            self.txt("Station", cx, cy + cs + 42.0 * k, 12.0 * k, false, WHITE, 0.5 * al, Some(cs));
            self.card_end(id, b, al, on);
        }
        44.0 * k + MOODS.len().div_ceil(n) as f32 * (cs + 62.0 * k) + 12.0 * k
    }

    pub(super) fn stations(&mut self, x: f32, y: f32, cw: f32, a: f32, on: bool) -> f32 {
        let k = self.k;
        let (n, cs, gap) = self.row_size(cw);
        self.section("Stations for you", x, y, a);
        let artists = if self.home_artists.is_empty() { self.top_artists() } else { self.home_artists.clone() };
        let count = 2 + artists.len();
        const ARTIST_COL: [([f32; 3], [f32; 3]); 3] = [([0.45, 0.17, 0.0], [1.0, 0.38, 0.0]), ([0.30, 0.27, 0.0], [0.78, 0.68, 0.02]), ([0.48, 0.24, 0.0], [1.0, 0.50, 0.04])];
        for i in 0..count {
            let id = ID_HOME + 20 + i as u32;
            let cx = x + (i % n) as f32 * (cs + gap);
            let cy = y + 44.0 * k + (i / n) as f32 * (cs + 78.0 * k);
            let (b, al) = self.card_box(id, cx, cy, cs, cs, i, a);
            let [bx, by, s, _] = b;
            let r = 18.0 * k;
            let title = match i {
                0 => {
                    gradient_rr(&mut self.cv.frame, bx, by, s, s, r, [1.0, 0.42, 0.45], [0.92, 0.08, 0.30], al);
                    for j in 0..3 {
                        let t = bx + s * (0.92 - 0.24 * j as f32);
                        self.line(&[(t - s * 0.34, by + s * 0.16), (t, by + s * 0.5), (t - s * 0.34, by + s * 0.84)], false, 2.2 * k, WHITE, 0.45 * al);
                    }
                    "Your Station".to_string()
                }
                1 => {
                    gradient_rr(&mut self.cv.frame, bx, by, s, s, r, [0.28, 0.14, 0.62], [0.08, 0.52, 0.56], al);
                    for j in 0..4 {
                        let t = bx + s * (0.90 - 0.17 * j as f32);
                        self.line(&[(bx + s * 0.04, by + s * (0.08 + 0.09 * j as f32)), (t, by + s * 0.5), (bx + s * 0.04, by + s * (0.92 - 0.09 * j as f32))], false, 2.0 * k, [0.62, 0.66, 1.0], 0.6 * al);
                    }
                    "Discovery Station".to_string()
                }
                _ => {
                    let j = i - 2;
                    let (c0, c1) = ARTIST_COL[j % 3];
                    gradient_rr(&mut self.cv.frame, bx, by, s, s, r, c0, c1, al);
                    for (m, (ox, oy, d)) in [(0.07, 0.07, 0.62), (0.60, 0.46, 0.34), (0.32, 0.67, 0.28)].iter().enumerate() {
                        self.art_at(&format!("artist:{j}:{m}"), &artists[j], bx + s * ox, by + s * oy, s * d, s * d * 0.5, al);
                    }
                    format!("{} & Similar Artists", artists[j])
                }
            };
            self.txt(&title, cx, cy + cs + 24.0 * k, 14.0 * k, true, WHITE, al, Some(cs));
            self.txt("Radio Station", cx, cy + cs + 42.0 * k, 12.0 * k, false, WHITE, 0.5 * al, Some(cs));
            self.card_end(id, b, al, on);
        }
        44.0 * k + count.div_ceil(n) as f32 * (cs + 78.0 * k)
    }
}
