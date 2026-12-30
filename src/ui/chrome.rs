//! Frame composition, ambient background, sidebar, player (mini bar <-> full screen) and toasts.
use super::*;
use crate::glass;
use rayon::prelude::*;

impl App {
    // ───────────────────────── frame ─────────────────────────

    fn pal_delta(&self) -> f32 {
        let mut d = 0.0f32;
        for i in 0..3 {
            for c in 0..3 {
                d = d.max((self.pal[i][c] - self.cv.bg_pal[i][c]).abs());
            }
        }
        d
    }

    pub fn render(&mut self) {
        self.hits.clear();
        self.post.clear();
        self.pglass.clear();
        self.sliders.clear();
        self.vsliders.clear();
        // while the intro hides everything there is no point drawing the page underneath
        if let Some(i) = self.intro.as_mut() {
            if i.covers_app() {
                i.draw(&mut self.cv.frame, self.k);
                return;
            }
        }
        let prof = std::env::var_os("LUSHBEAT_PROF").is_some();
        let t_0 = std::time::Instant::now();

        let np = self.np.x.clamp(0.0, 1.0);
        let k = self.k;
        let (w, h) = (self.w as f32, self.h as f32);
        let mini = [258.0 * k, h - 98.0 * k, w - 272.0 * k, 84.0 * k];
        let full = [14.0 * k, 14.0 * k, w - 28.0 * k, h - 28.0 * k];
        let e = self.np.x;
        let rect = [
            lerp(mini[0], full[0], e),
            lerp(mini[1], full[1], e),
            lerp(mini[2], full[2], e),
            lerp(mini[3], full[3], e),
        ];

        // While the full-screen player is open nothing behind it moves, so the page + glass is drawn once and reused.
        let open = self.np.x > 0.999 && self.np.target > 0.5;
        if !open {
            self.cv.np_cache = None;
        }
        let stale = self.pal_delta() > 0.004 && self.time - self.cv.np_t > 0.25;
        let cached = open && self.cv.np_cache.as_ref().map_or(false, |c| c.len() == self.cv.frame.data().len()) && !stale;
        let mut t_3 = t_0;
        if cached {
            let c = self.cv.np_cache.as_ref().unwrap();
            self.cv.frame.data_mut().copy_from_slice(c);
        } else {
            if self.np.x < 0.001 && self.np.target < 0.5 {
                self.cv.page_snap = None;
                self.cv.frost = None;
            }
            let len = self.cv.frame.data().len();
            let stride = self.w as usize * 4;
            // the morphing player panel (mini bar <-> full screen)
            let mut g = self.glass_params(lerp(30.0 * k, 42.0 * k, np));
            g.tint_a = 0.485;
            g.sat = 1.14;
            // the full-screen player wears a little less glass: a softer rim
            g.highlight = lerp(g.highlight, g.highlight * 0.72, np);
            let sa = 1.0 - smoothstep(0.0, 0.55, np);
            let (sx, sy, sw, sh) = (14.0 * k, 14.0 * k, 228.0 * k, h - 28.0 * k);
            let (x0, y0) = (sx.floor() as usize, sy.floor() as usize);
            let (x1, y1) = (((sx + sw).ceil() as usize).min(self.w as usize), ((sy + sh).ceil() as usize).min(self.h as usize));
            let side_ok = self.cv.side.as_ref().map_or(false, |b| b.len() == (x1 - x0) * 4 * (y1 - y0));
            let hole = [rect[0], rect[1], rect[2], rect[3], g.radius];
            // Arriving at fully open also takes this path, so the animation does not end on a full redraw.
            let snap_ok = (!open || self.cv.np_cache.is_none()) && self.np.x > 0.0 && self.cv.page_snap.as_ref().map_or(false, |s| s.0.len() == len);
            if snap_ok {
                // Opening / closing the player: the page behind it is frozen. It was drawn and frosted once;
                // every frame of the animation only copies pixels, which is what keeps it at full frame rate.
                if self.cv.frost.as_ref().map_or(true, |f| f.len() != len) {
                    let d = &self.cv.page_snap.as_ref().unwrap().0;
                    self.cv.frost = Some(glass::frost_full(d, self.w as usize, self.h as usize, &g));
                }
                let (d, p) = self.cv.page_snap.as_ref().unwrap();
                self.cv.frame.data_mut().copy_from_slice(d);
                self.post = p.clone();
                if sa > 0.01 {
                    if side_ok {
                        let buf = self.cv.side.as_ref().unwrap();
                        let rw = (x1 - x0) * 4;
                        let m = (sa.clamp(0.0, 1.0) * 256.0) as u32;
                        let data = self.cv.frame.data_mut();
                        for (i, y) in (y0..y1).enumerate() {
                            let dst = &mut data[y * stride + x0 * 4..y * stride + x1 * 4];
                            for (d, s) in dst.iter_mut().zip(&buf[i * rw..(i + 1) * rw]) {
                                *d = ((*d as u32 * (256 - m) + *s as u32 * m) >> 8) as u8;
                            }
                        }
                    } else {
                        copy_rect(self.cv.scene.data_mut(), d, stride, x0, y0, x1, y1);
                        let mut sg = self.glass_params(28.0 * k);
                        sg.opacity = sa;
                        glass::draw_fast(&mut self.cv.frame, &self.cv.scene, sx, sy, sw, sh, &sg);
                    }
                }
                self.shadow_around(rect[0], rect[1], rect[2], rect[3], g.radius, 30.0 * k, 10.0 * k, 0.55 * (1.0 - np), hole);
                let frost = self.cv.frost.as_ref().unwrap();
                glass::draw_frosted(&mut self.cv.frame, frost, rect[0], rect[1], rect[2], rect[3], &g);
                if open {
                    self.cv.np_cache = Some(self.cv.frame.data().to_vec());
                    self.cv.np_t = self.time;
                }
            } else {
                let tb = std::time::Instant::now();
                self.draw_bg();
                let tp = std::time::Instant::now();
                self.draw_page();
                if prof {
                    eprintln!("  bg {:.1} page {:.1}", (tp - tb).as_secs_f32() * 1e3, tp.elapsed().as_secs_f32() * 1e3);
                }
                if open {
                    // colours moved on while the player was open: the next close starts from a fresh picture
                    self.cv.page_snap = None;
                    self.cv.frost = None;
                } else if self.cv.page_snap.is_none() && (self.np.x > 0.0 || self.np.target > 0.5) {
                    self.cv.page_snap = Some((self.cv.frame.data().to_vec(), self.post.clone()));
                    self.cv.frost = None;
                }
                // sidebar glass: pre-rendered while the player is closed (nothing moves behind it)
                let side_ok = self.cv.side.as_ref().map_or(false, |b| b.len() == (x1 - x0) * 4 * (y1 - y0));
                if sa > 0.01 {
                    let mut sg = self.glass_params(28.0 * k);
                    if self.np.x < 0.001 && side_ok {
                        let buf = self.cv.side.as_ref().unwrap();
                        let rw = (x1 - x0) * 4;
                        let data = self.cv.frame.data_mut();
                        for (i, y) in (y0..y1).enumerate() {
                            data[y * stride + x0 * 4..y * stride + x1 * 4].copy_from_slice(&buf[i * rw..(i + 1) * rw]);
                        }
                    } else {
                        copy_rect(self.cv.scene.data_mut(), self.cv.frame.data(), stride, x0, y0, x1, y1);
                        if self.np.x < 0.001 {
                            glass::draw_fast(&mut self.cv.frame, &self.cv.scene, sx, sy, sw, sh, &sg);
                            let data = self.cv.frame.data();
                            let mut buf = Vec::with_capacity((x1 - x0) * 4 * (y1 - y0));
                            for y in y0..y1 {
                                buf.extend_from_slice(&data[y * stride + x0 * 4..y * stride + x1 * 4]);
                            }
                            self.cv.side = Some(buf);
                        } else {
                            sg.opacity = sa;
                            glass::draw_fast(&mut self.cv.frame, &self.cv.scene, sx, sy, sw, sh, &sg);
                        }
                    }
                }
                // the glass only looks at what is behind the panel itself
                let (px0, py0) = ((rect[0].floor().max(0.0) as usize).min(self.w as usize), (rect[1].floor().max(0.0) as usize).min(self.h as usize));
                let (px1, py1) = (((rect[0] + rect[2]).ceil().max(0.0) as usize).min(self.w as usize), ((rect[1] + rect[3]).ceil().max(0.0) as usize).min(self.h as usize));
                copy_rect(self.cv.scene.data_mut(), self.cv.frame.data(), stride, px0, py0, px1, py1);
                self.shadow_around(rect[0], rect[1], rect[2], rect[3], g.radius, 30.0 * k, 10.0 * k, 0.55 * (1.0 - np), hole);
                glass::draw_fast(&mut self.cv.frame, &self.cv.scene, rect[0], rect[1], rect[2], rect[3], &g);
                if open {
                    self.cv.np_cache = Some(self.cv.frame.data().to_vec());
                    self.cv.np_t = self.time;
                }
            }
            t_3 = std::time::Instant::now();
        }

        let sa = 1.0 - smoothstep(0.0, 0.55, np);
        if !cached {
            self.draw_sidebar(sa);
            let post = std::mem::take(&mut self.post);
            let pa = 1.0 - smoothstep(0.0, 0.5, np);
            if pa > 0.01 {
                for p in post {
                    match p {
                        Post::Text { s, x, y, px, bold, rgb, a, mw, ls } => {
                            self.txt_ls(&s, x, y, px, bold, rgb, a * pa, mw, ls);
                        }
                        Post::Icon { k, cx, cy, s, rgb, a } => icon(&mut self.cv.frame, k, cx, cy, s, rgb, a * pa),
                        Post::Rect { x, y, w, h, r, rgb, a } => fill_rr(&mut self.cv.frame, x, y, w, h, r, rgb, a * pa),
                    }
                }
            }
        }
        let t_4 = std::time::Instant::now();
        self.draw_player(mini, full, rect);
        self.draw_toast(mini);
        self.draw_modal();
        if let Some(i) = self.intro.as_mut() {
            i.draw(&mut self.cv.frame, self.k);
            self.hits.clear();
        }
        if prof {
            let t_5 = std::time::Instant::now();
            eprintln!("setup+page+glass {:.1} sidebar/post {:.1} player {:.1}", (t_3 - t_0).as_secs_f32() * 1e3, (t_4 - t_3).as_secs_f32() * 1e3, (t_5 - t_4).as_secs_f32() * 1e3);
        }
        self.hover = if self.drag.is_some() { self.hover } else { self.hit_at(self.mouse) };
    }

    /// The ambient background only changes slowly, so it is rendered into a cache a few times per second.
    fn draw_bg(&mut self) {
        let delta = self.pal_delta();
        let interval = if delta > 0.004 { 0.10 } else { 0.5 };
        if self.time - self.cv.bg_t >= interval || self.cv.bg.width() != self.w {
            self.refresh_bg();
            self.cv.bg_t = self.time;
            self.cv.bg_pal = self.pal;
            self.cv.side = None;
        }
        self.cv.frame.data_mut().copy_from_slice(self.cv.bg.data());
    }

    fn refresh_bg(&mut self) {
        let (sw, sh) = (self.cv.small.width() as f32, self.cv.small.height() as f32);
        let b = |v: f32| (v * 255.0) as u8;
        self.cv.small.fill(Color::from_rgba8(b(BASE[0]), b(BASE[1]), b(BASE[2]), 255));
        let t = self.time;
        let big = sw.max(sh);
        for i in 0..5usize {
            let f = i as f32;
            let cx = sw * (0.5 + 0.46 * (t * 0.10 + f * 1.9).sin() * (f * 0.7 + 1.0).cos());
            let cy = sh * (0.5 + 0.44 * (t * 0.08 + f * 2.7).cos());
            let c = self.pal[i % 3];
            let r = big * (0.50 + 0.07 * (t * 0.2 + f).sin());
            let al = if i == 0 { 0.46 } else { 0.34 };
            let col = |a: f32| Color::from_rgba((c[0] * 0.90).min(1.0), (c[1] * 0.90).min(1.0), (c[2] * 0.90).min(1.0), a).unwrap();
            if let Some(sh_) = RadialGradient::new(
                Point::from_xy(cx, cy),
                Point::from_xy(cx, cy),
                r,
                vec![GradientStop::new(0.0, col(al)), GradientStop::new(0.6, col(al * 0.35)), GradientStop::new(1.0, col(0.0))],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut p = Paint::default();
                p.shader = sh_;
                self.cv.small.fill_rect(Rect::from_xywh(0.0, 0.0, sw, sh).unwrap(), &p, Transform::identity(), None);
            }
        }
        // overhead light, then a gentle vignette (both at low resolution)
        glow(&mut self.cv.small, sw * 0.30, -sh * 0.10, sw * 0.62, WHITE, 0.055);
        if let Some(sh_) = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(0.0, sh),
            vec![
                GradientStop::new(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.18).unwrap()),
                GradientStop::new(0.45, Color::from_rgba(0.0, 0.0, 0.0, 0.30).unwrap()),
                GradientStop::new(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.58).unwrap()),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.shader = sh_;
            self.cv.small.fill_rect(Rect::from_xywh(0.0, 0.0, sw, sh).unwrap(), &p, Transform::identity(), None);
        }
        let Canvas { small, bg, grain, .. } = &mut self.cv;
        upscale_grain(small, bg, grain);
    }

    /// Soft drop shadow under a rounded rectangle.
    pub(super) fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, dy: f32, a: f32) {
        crate::fast::shadow_rr(&mut self.cv.frame, x, y, w, h, r, blur, dy, a, None);
    }

    /// Shadow under a cover: when the cover is fully opaque only the part around it needs drawing.
    pub(super) fn shadow_under(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, dy: f32, a: f32, cover_alpha: f32) {
        let hole = (cover_alpha >= 0.99).then_some([x, y, w, h, r]);
        crate::fast::shadow_rr(&mut self.cv.frame, x, y, w, h, r, blur, dy, a, hole);
    }

    /// The same shadow under something opaque: only the part that shows around `hole` is drawn.
    pub(super) fn shadow_around(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, dy: f32, a: f32, hole: [f32; 5]) {
        crate::fast::shadow_rr(&mut self.cv.frame, x, y, w, h, r, blur, dy, a, Some(hole));
    }

    // ───────────────────────── covers ─────────────────────────

    /// Draws the cover for a library track (or a placeholder).
    pub(super) fn cover(&mut self, idx: Option<usize>, x: f32, y: f32, w: f32, h: f32, r: f32, a: f32, big: bool) {
        if let Some(i) = idx {
            if Some(i) == self.cur && self.ytrack.is_none() {
                if big {
                    if let Some(art) = &self.art_big {
                        draw_art(&mut self.cv.frame, art, x, y, w, h, r, a);
                        return;
                    }
                }
            }
            if let Some(Some(t)) = self.thumbs.get(i) {
                draw_art(&mut self.cv.frame, t, x, y, w, h, r, a);
                return;
            }
            let title = self.lib.get(i).map_or(String::new(), |t| t.title.clone());
            self.placeholder(&title, x, y, w, h, r, a);
        } else {
            self.placeholder("", x, y, w, h, r, a);
        }
    }

    /// Cover of a streamed track: the cached thumbnail, the now-playing art if it is the current one, or a placeholder.
    pub(super) fn cover_yt(&mut self, t: &YtTrack, x: f32, y: f32, w: f32, h: f32, r: f32, a: f32) {
        let is_cur = self.ytrack.as_ref().map_or(false, |c| c.id == t.id);
        if is_cur {
            if let Some(art) = &self.art_small {
                draw_art(&mut self.cv.frame, art, x, y, w, h, r, a);
                return;
            }
        }
        if let Some(px) = self.yt_thumbs.get(&t.id).or_else(|| self.pl_thumbs.get(&t.id)) {
            draw_art(&mut self.cv.frame, px, x, y, w, h, r, a);
            return;
        }
        self.placeholder(&t.title, x, y, w, h, r, a);
    }

    pub(super) fn placeholder(&mut self, seed: &str, x: f32, y: f32, w: f32, h: f32, r: f32, a: f32) {
        let hh = (seed_of(seed) % 360) as f32;
        gradient_rr(&mut self.cv.frame, x, y, w, h, r, hsv(hh, 0.45, 0.34), hsv(hh + 40.0, 0.55, 0.14), a);
        icon(&mut self.cv.frame, Icon::Note, x + w * 0.5, y + h * 0.5, w * 0.42, WHITE, 0.32 * a);
    }

    /// Current cover at any size: art if loaded, otherwise whichever placeholder fits.
    fn cover_now(&mut self, x: f32, y: f32, s: f32, r: f32, a: f32) {
        if let Some(t) = self.ytrack.clone() {
            if s > 140.0 * self.k {
                if let Some(art) = &self.art_big {
                    draw_art(&mut self.cv.frame, art, x, y, s, s, r, a);
                    return;
                }
            }
            self.cover_yt(&t, x, y, s, s, r, a);
        } else {
            let cur = self.cur;
            self.cover(cur, x, y, s, s, r, a, true);
        }
    }

    // ───────────────────────── sidebar ─────────────────────────

    fn draw_sidebar(&mut self, sa: f32) {
        if sa < 0.01 {
            return;
        }
        let k = self.k;
        let h = self.h as f32;
        let (sx, sy, sw, sh) = (14.0 * k, 14.0 * k, 228.0 * k, h - 28.0 * k);
        let on = self.np.x < 0.05;
        if on {
            self.hit(ID_BLOCK, sx, sy, sw, sh);
        }
        let acc = self.accent();

        // brand: the app's logo, scaled once for this window and then only copied
        let (lx, ly, ls) = (sx + 24.0 * k, sy + 26.0 * k, 40.0 * k);
        let want = (ls.round() as u32).max(8);
        if self.cv.logo.as_ref().map_or(true, |(n, _)| *n != want) {
            self.cv.logo = logo_at(want).map(|p| (want, p));
        }
        match &self.cv.logo {
            Some((_, pm)) => draw_art(&mut self.cv.frame, pm, lx, ly, ls, ls, 0.0, sa),
            None => dgrad_rr(&mut self.cv.frame, lx, ly, ls, ls, 11.0 * k, (lighten(self.pal[0], 0.15), sa), (self.pal[1], sa)),
        }
        self.txt_ls("Lushbeat", sx + 72.0 * k, sy + 54.0 * k, 23.0 * k, true, WHITE, sa, None, -0.2 * k);

        // navigation
        let idx = match self.page {
            Page::Home => 0.0,
            Page::Search => 1.0,
            Page::Library => 2.0,
            Page::Stream => 1.0,
            Page::Settings | Page::Playlist | Page::Account => 3.0,
        };
        let pa = if matches!(self.page, Page::Settings | Page::Playlist | Page::Account) { 0.0 } else { sa };
        self.pill.set(idx);
        let ih = 46.0 * k;
        let gap = 44.0 * k;
        let y0 = sy + 126.0 * k;
        let ypos = |i: f32| y0 + i * ih + (i - 2.0).clamp(0.0, 1.0) * gap;
        self.txt_ls("BROWSE", sx + 30.0 * k, y0 - 16.0 * k, 10.5 * k, true, WHITE, 0.34 * sa, None, 1.8 * k);

        let py = ypos(self.pill.x);
        let (pxx, pww, phh) = (sx + 12.0 * k, sw - 24.0 * k, 42.0 * k);
        vgrad_rr(&mut self.cv.frame, pxx, py, pww, phh, 14.0 * k, (WHITE, 0.115 * pa), (WHITE, 0.060 * pa));
        stroke_rr(&mut self.cv.frame, pxx + 0.5, py + 0.5, pww - 1.0, phh - 1.0, 14.0 * k, 1.0 * k, WHITE, 0.10 * pa);
        fill_rr(&mut self.cv.frame, pxx + 7.0 * k, py + phh * 0.5 - 9.0 * k, 3.0 * k, 18.0 * k, 1.5 * k, acc, 0.95 * pa);

        let items = [
            (Icon::Home, "Home", Page::Home),
            (Icon::Search, "Search", Page::Stream),
            (Icon::Library, "Library", Page::Library),
        ];
        for (i, (ic, name, pg)) in items.iter().enumerate() {
            let id = ID_NAV + i as u32;
            let hv = self.hov(id);
            let sel: f32 = if *pg == self.page { 1.0 } else { 0.0 };
            let a = lerp(0.58, 1.0, sel.max(hv * 0.85)) * sa;
            let top = ypos(i as f32);
            let cy = top + phh * 0.5;
            icon(&mut self.cv.frame, *ic, sx + 38.0 * k, cy, 21.0 * k, if sel > 0.5 { acc } else { WHITE }, a);
            self.txt_ls(name, sx + 64.0 * k, cy + 5.2 * k, 15.0 * k, true, WHITE, a, None, 0.0);
            if on {
                self.hit(id, pxx, top, pww, phh);
            }
        }

        // playlists: "New playlist", the ones made in Lushbeat, then the account's
        {
            enum Entry {
                New,
                Mine(usize, String, usize),
                Account(usize, String, String),
            }
            let hy = ypos(2.0) + ih + 26.0 * k;
            self.txt_ls("PLAYLISTS", sx + 30.0 * k, hy, 10.5 * k, true, WHITE, 0.34 * sa, None, 1.8 * k);
            let (ih2, bottom) = (38.0 * k, sy + sh - 150.0 * k);
            let mut ty = hy + 12.0 * k;
            let mut list = vec![Entry::New];
            list.extend(self.lpl.iter().enumerate().map(|(i, p)| Entry::Mine(i, p.name.clone(), p.items.len())));
            if self.auth.is_some() {
                list.extend(self.playlists.iter().enumerate().map(|(i, p)| Entry::Account(i, p.id.clone(), p.title.clone())));
            }
            for e in list {
                if ty + ih2 > bottom {
                    break;
                }
                let (id, title, sel) = match &e {
                    Entry::New => (ID_NEWPL, "New playlist".to_string(), false),
                    Entry::Mine(i, name, _) => (ID_LPL + *i as u32, name.clone(), self.page == Page::Playlist && self.lpl_open == *i),
                    Entry::Account(i, _, title) => (ID_PLAYLIST + *i as u32, title.clone(), self.page == Page::Account && self.apl_open == *i),
                };
                let hv = self.hov(id);
                let a = lerp(0.62, 1.0, if sel { 1.0 } else { hv * 0.85 }) * sa;
                if sel || hv > 0.02 {
                    fill_rr(&mut self.cv.frame, sx + 12.0 * k, ty, sw - 24.0 * k, ih2, 12.0 * k, WHITE, (if sel { 0.09 } else { 0.05 * hv }) * sa);
                }
                let (ax, ay, asz) = (sx + 26.0 * k, ty + (ih2 - 26.0 * k) * 0.5, 26.0 * k);
                match &e {
                    Entry::New => {
                        fill_rr(&mut self.cv.frame, ax, ay, asz, asz, 7.0 * k, WHITE, 0.09 * a);
                        stroke_rr(&mut self.cv.frame, ax + 0.5, ay + 0.5, asz - 1.0, asz - 1.0, 7.0 * k, 1.0 * k, WHITE, 0.16 * a);
                        icon(&mut self.cv.frame, Icon::Plus, ax + asz * 0.5, ay + asz * 0.5, 14.0 * k, acc, a);
                    }
                    Entry::Mine(..) => self.placeholder(&title, ax, ay, asz, asz, 7.0 * k, a),
                    Entry::Account(_, pid, _) => {
                        if let Some(px) = self.pl_thumbs.get(pid) {
                            draw_art(&mut self.cv.frame, px, ax, ay, asz, asz, 7.0 * k, a);
                        } else {
                            self.placeholder(&title, ax, ay, asz, asz, 7.0 * k, a);
                        }
                    }
                }
                self.txt(&title, ax + asz + 12.0 * k, ty + ih2 * 0.5 + 4.6 * k, 13.5 * k, sel || matches!(e, Entry::New), WHITE, a, Some(sw - 100.0 * k));
                if on {
                    self.hit(id, sx + 12.0 * k, ty, sw - 24.0 * k, ih2);
                }
                ty += ih2 + 2.0 * k;
            }
        }

        // status + add folder
        if self.scanning {
            let n = self.scan_progress.load(Ordering::Relaxed);
            let pulse = 0.55 + 0.3 * (self.time * 4.0).sin();
            self.txt(&format!("Scanning…  {n}"), sx + 30.0 * k, sy + sh - 140.0 * k, 12.5 * k, false, acc, pulse * sa, None);
        }
        {
            let sel: f32 = if self.page == Page::Settings { 1.0 } else { 0.0 };
            let hv = self.hov(ID_SETTINGS);
            let (rx, ry, rw, rh) = (sx + 12.0 * k, sy + sh - 122.0 * k, sw - 24.0 * k, 42.0 * k);
            if sel > 0.5 {
                vgrad_rr(&mut self.cv.frame, rx, ry, rw, rh, 14.0 * k, (WHITE, 0.115 * sa), (WHITE, 0.060 * sa));
                fill_rr(&mut self.cv.frame, rx + 7.0 * k, ry + rh * 0.5 - 9.0 * k, 3.0 * k, 18.0 * k, 1.5 * k, acc, 0.95 * sa);
            }
            let a = lerp(0.58, 1.0, sel.max(hv * 0.85)) * sa;
            icon(&mut self.cv.frame, Icon::Sliders, sx + 38.0 * k, ry + rh * 0.5, 21.0 * k, if sel > 0.5 { acc } else { WHITE }, a);
            self.txt_ls("Settings", sx + 64.0 * k, ry + rh * 0.5 + 5.2 * k, 15.0 * k, true, WHITE, a, None, 0.0);
            if on {
                self.hit(ID_SETTINGS, rx, ry, rw, rh);
            }
        }
        let (bx, by, bw, bh) = (sx + 14.0 * k, sy + sh - 66.0 * k, sw - 28.0 * k, 46.0 * k);
        let hv = self.hov(ID_ADD);
        let pr = self.prs(ID_ADD);
        fill_rr(&mut self.cv.frame, bx, by + pr * 1.5 * k, bw, bh - pr * 3.0 * k, 15.0 * k, WHITE, (0.05 + 0.09 * hv) * sa);
        stroke_rr(&mut self.cv.frame, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 15.0 * k, 1.0 * k, WHITE, (0.10 + 0.08 * hv) * sa);
        icon(&mut self.cv.frame, Icon::Plus, bx + 28.0 * k, by + bh * 0.5, 17.0 * k, WHITE, (0.72 + 0.28 * hv) * sa);
        self.txt("Add folder", bx + 50.0 * k, by + bh * 0.5 + 5.0 * k, 14.5 * k, true, WHITE, (0.78 + 0.22 * hv) * sa, None);
        if on {
            self.hit(ID_ADD, bx, by, bw, bh);
        }
    }

    // ───────────────────────── controls ─────────────────────────

    pub(super) fn slider(&mut self, id: u32, x: f32, y: f32, w: f32, frac: f32, a: f32, active: bool) {
        let k = self.k;
        let hv = self.hov(id).max(if self.drag == Some(id) { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        let th = lerp(3.5, 6.5, hv) * k;
        fill_rr(&mut self.cv.frame, x, y - th * 0.5, w, th, th * 0.5, WHITE, 0.16 * a);
        let fw = (w * frac.clamp(0.0, 1.0)).max(0.0);
        fill_rr(&mut self.cv.frame, x, y - th * 0.5, fw, th, th * 0.5, WHITE, 0.94 * a);
        if hv > 0.03 {
            fill_circle(&mut self.cv.frame, x + fw, y + 1.0 * k, 8.0 * k * hv, [0.0, 0.0, 0.0], 0.25 * hv * a);
            fill_circle(&mut self.cv.frame, x + fw, y, 7.0 * k * hv, WHITE, a);
        }
        self.sliders.insert(id, (x, w));
        if active {
            self.hit(id, x - 8.0 * k, y - 14.0 * k, w + 16.0 * k, 28.0 * k);
        }
    }

    pub(super) fn round_btn(&mut self, id: u32, cx: f32, cy: f32, r: f32, kind: Icon, isz: f32, a: f32, active: bool) {
        let hv = self.hov(id);
        let pr = self.prs(id);
        let sc = 1.0 + 0.08 * hv - 0.12 * pr;
        fill_circle(&mut self.cv.frame, cx, cy, r * sc, WHITE, (0.11 * hv + 0.09 * pr) * a);
        icon(&mut self.cv.frame, kind, cx, cy, isz * sc, WHITE, (0.86 + 0.14 * hv) * a);
        if active {
            self.hit(id, cx - r, cy - r, 2.0 * r, 2.0 * r);
        }
    }

    /// Shuffle / repeat style toggle: dimmed when off, accent coloured with a dot when on.
    fn toggle_btn(&mut self, id: u32, cx: f32, cy: f32, kind: Icon, on: bool, one: bool, isz: f32, a: f32, active: bool) {
        let k = self.k;
        let hv = self.hov(id);
        let pr = self.prs(id);
        let acc = self.accent();
        let sc = 1.0 + 0.08 * hv - 0.12 * pr;
        let col = if on { acc } else { WHITE };
        let al = if on { 1.0 } else { 0.50 + 0.30 * hv };
        icon(&mut self.cv.frame, kind, cx, cy, isz * sc, col, al * a);
        if on {
            fill_circle(&mut self.cv.frame, cx, cy + isz * 0.62, 1.8 * k, acc, a);
        }
        if one {
            let w = self.cv.fonts.measure("1", isz * 0.44, true);
            self.txt("1", cx - w * 0.5, cy + isz * 0.16, isz * 0.44, true, acc, a, None);
        }
        if active {
            self.hit(id, cx - isz * 0.8, cy - isz * 0.8, isz * 1.6, isz * 1.6);
        }
    }

    pub(super) fn play_btn(&mut self, cx: f32, cy: f32, r: f32, isz: f32, a: f32, active: bool) {
        let k = self.k;
        let hv = self.hov(ID_PLAY);
        let pr = self.prs(ID_PLAY);
        let sc = 1.0 + 0.06 * hv - 0.10 * pr;
        let acc = self.accent();
        let p = self.play_sp.x.clamp(0.0, 1.0);
        glow(&mut self.cv.frame, cx, cy + 2.0 * k, r * 2.1, acc, 0.22 * a * (0.4 + 0.6 * p));
        fill_circle(&mut self.cv.frame, cx, cy + 1.5 * k, r * sc * 1.02, [0.0, 0.0, 0.0], 0.28 * a);
        fill_circle(&mut self.cv.frame, cx, cy, r * sc, WHITE, (0.94 + 0.06 * hv) * a);
        icon(&mut self.cv.frame, Icon::Play, cx, cy, isz * sc * lerp(1.0, 0.6, p), INK, (1.0 - p) * a);
        icon(&mut self.cv.frame, Icon::Pause, cx, cy, isz * sc * lerp(0.6, 1.0, p), INK, p * a);
        if active {
            self.hit(ID_PLAY, cx - r, cy - r, 2.0 * r, 2.0 * r);
        }
    }

    // ───────────────────────── player (mini bar <-> full screen) ─────────────────────────

    fn draw_player(&mut self, mini: [f32; 4], full: [f32; 4], rect: [f32; 4]) {
        let k = self.k;
        let np = self.np.x.clamp(0.0, 1.0);
        let am = 1.0 - smoothstep(0.0, 0.30, np);
        let an = smoothstep(0.62, 1.0, np);
        let mini_on = np < 0.05;
        let np_on = np > 0.95;
        let has = self.has_track();
        let tf = self.title_fade.x.clamp(0.0, 1.0);
        let (title, artist, album, stream) = match self.now() {
            Some(n) => (n.title, n.artist, n.album, n.stream),
            None => ("Nothing playing".to_string(), "Pick a song to start".to_string(), String::new(), false),
        };
        let _ = album;
        let buffering = self.buffering();
        let sub = artist.clone();
        let pos = if self.drag == Some(ID_SEEK) || self.drag == Some(ID_NPSEEK) { self.drag_frac * self.dur() } else { self.pos() };
        let dur = self.dur();
        let frac = if dur > 0.5 { pos / dur } else { 0.0 };
        let dy = rect[1] - mini[1];

        if mini_on {
            self.hit(ID_BLOCK, mini[0], mini[1], mini[2], mini[3]);
            self.hit(ID_EXPAND, mini[0], mini[1], mini[2] * 0.30, mini[3]);
        } else if np_on {
            self.hit(ID_BLOCK, full[0], full[1], full[2], full[3]);
        }

        // geometry of the full-screen layout
        let (fx, fy, fw, fh) = (full[0], full[1], full[2], full[3]);
        let wide = fw > 980.0 * k;
        let left_w = if wide { fw * 0.46 } else { fw };
        // the cover gives way so that the controls and the row of extras under it always fit
        let asz = (left_w * 0.70).min(fh * 0.42).min(fh - 456.0 * k).max(120.0 * k);
        // the player sits in the middle of the window; it moves to the left only while the lyrics are open
        let side_on = wide && self.set.lyrics_show && !self.lyrics.is_empty();
        let side = {
            let sp = self.swv.entry(NP_SIDE_KEY).or_insert_with(|| Spring::tuned(side_on as u8 as f32, 150.0, 24.0));
            sp.set(side_on as u8 as f32);
            sp.x.clamp(0.0, 1.0)
        };
        let lcx = lerp(fx + fw * 0.5, fx + left_w * 0.5, side);
        let art_top = fy + 86.0 * k;
        let sc = lerp(0.88, 1.0, self.art_sc.x.clamp(0.0, 1.2));
        let np_size = asz * sc;
        let np_x = lcx - np_size * 0.5;
        let np_y = art_top + (asz - np_size) * 0.5;
        let acc = self.accent();

        // ── moving background made from the song's cover ──
        if an > 0.01 && has {
            let (key, from_art) = match &self.art_big {
                Some(_) => (self.art_gen as u64 * 2 + 1, true),
                None => (self.pal_t.iter().flatten().fold(2u64, |h, v| h.wrapping_mul(131).wrapping_add((v * 255.0) as u64)) * 2, false),
            };
            // while the next cover is still loading the last one stays
            if key != self.artbg.key && (from_art || self.art_rx.is_none() || self.artbg.key == 0) {
                match &self.art_big {
                    Some(art) => self.artbg.from_art(art, key),
                    None => self.artbg.from_palette(&self.pal_t, key),
                }
            }
            self.artbg.draw(&mut self.cv.frame, rect, lerp(30.0 * k, 42.0 * k, np), an);
        }

        // ── shared cover (morphs between mini and full) ──
        if has {
            let (ax, ay, as_) = (
                lerp(mini[0] + 12.0 * k, np_x, self.np.x),
                lerp(mini[1] + 12.0 * k, np_y, self.np.x),
                lerp(60.0 * k, np_size, self.np.x),
            );
            if an > 0.01 {
                glow(&mut self.cv.frame, ax + as_ * 0.5, ay + as_ * 0.55, as_ * 0.78, self.pal[0], 0.30 * an);
                // the cover is opaque, so only the shadow around it is drawn (a little inside its edge: it breathes)
                let hole = [ax + as_ * 0.02, ay + as_ * 0.02, as_ * 0.96, as_ * 0.96, 24.0 * k];
                self.shadow_around(ax, ay, as_, as_, 24.0 * k, 46.0 * k, 22.0 * k, 0.70 * an, hole);
            } else if am > 0.01 {
                let hole = [ax + 1.0, ay + 1.0, as_ - 2.0, as_ - 2.0, 12.0 * k];
                self.shadow_around(ax, ay, as_, as_, 12.0 * k, 12.0 * k, 4.0 * k, 0.45 * am, hole);
            }
            let rad = lerp(12.0 * k, 24.0 * k, np);
            // gentle "live artwork" motion on the full-screen player: the cover slowly breathes while music plays
            let br = 1.0 + 0.018 * (self.time * 0.9).sin() * an * self.play_sp.x.clamp(0.0, 1.0);
            let (cs, cx, cy) = (as_ * br, ax - as_ * (br - 1.0) * 0.5, ay - as_ * (br - 1.0) * 0.5);
            self.cover_now(cx, cy, cs, rad, 1.0);
            stroke_rr(&mut self.cv.frame, cx + 0.5, cy + 0.5, cs - 1.0, cs - 1.0, rad, 1.0 * k, WHITE, 0.12);
        } else if am > 0.01 {
            fill_rr(&mut self.cv.frame, mini[0] + 12.0 * k, rect[1] + 12.0 * k, 60.0 * k, 60.0 * k, 12.0 * k, WHITE, 0.06 * am);
            icon(&mut self.cv.frame, Icon::Note, mini[0] + 42.0 * k, rect[1] + 42.0 * k, 26.0 * k, WHITE, 0.30 * am);
        }

        // ── mini bar content ──
        if am > 0.01 {
            let ty = mini[1] + dy;
            let tx = mini[0] + 86.0 * k;
            let mw = (mini[2] * 0.25).max(120.0 * k);
            self.txt(&title, tx, ty + 37.0 * k + (1.0 - tf) * 6.0 * k, 15.0 * k, true, WHITE, am * tf, Some(mw));
            let ioff = if stream && has { 17.0 * k } else { 0.0 };
            if ioff > 0.0 {
                icon(&mut self.cv.frame, Icon::Stream, tx + 6.5 * k, ty + 55.0 * k, 14.0 * k, acc, 0.85 * am * tf);
            }
            self.txt(&sub, tx + ioff, ty + 59.0 * k, 12.5 * k, false, WHITE, 0.58 * am * tf, Some(mw - ioff));
            let cx = mini[0] + mini[2] * 0.5;
            let cy = ty + 30.0 * k;
            let (sh_on, rep) = (self.shuffle, self.repeat);
            if mini[2] > 700.0 * k {
                self.toggle_btn(ID_SHUF, cx - 124.0 * k, cy, Icon::Shuffle, sh_on, false, 19.0 * k, am, mini_on);
                self.toggle_btn(ID_REP, cx + 124.0 * k, cy, Icon::Repeat, rep != Repeat::Off, rep == Repeat::One, 19.0 * k, am, mini_on);
            }
            self.round_btn(ID_PREV, cx - 64.0 * k, cy, 21.0 * k, Icon::Prev, 19.0 * k, am, mini_on);
            self.play_btn(cx, cy, 24.0 * k, 22.0 * k, am, mini_on);
            self.round_btn(ID_NEXT, cx + 64.0 * k, cy, 21.0 * k, Icon::Next, 19.0 * k, am, mini_on);
            let bw = (mini[2] * 0.34).min(420.0 * k);
            let by = ty + 66.0 * k;
            self.slider(ID_SEEK, cx - bw * 0.5, by, bw, frac, am, mini_on);
            let (t0, t1) = (fmt_time(pos), fmt_time(dur));
            let w0 = self.cv.fonts.measure(&t0, 11.0 * k, false);
            self.txt(&t0, cx - bw * 0.5 - w0 - 10.0 * k, by + 4.0 * k, 11.0 * k, false, WHITE, 0.5 * am, None);
            self.txt(&t1, cx + bw * 0.5 + 10.0 * k, by + 4.0 * k, 11.0 * k, false, WHITE, 0.5 * am, None);
            if mini[2] > 880.0 * k {
                let vx = mini[0] + mini[2] - 104.0 * k - 112.0 * k;
                icon(&mut self.cv.frame, Icon::Volume, vx - 20.0 * k, ty + 42.0 * k, 19.0 * k, WHITE, 0.62 * am);
                let v = if self.drag == Some(ID_VOL) { self.drag_frac } else { self.volume };
                self.slider(ID_VOL, vx, ty + 42.0 * k, 102.0 * k, v, am, mini_on);
            }
            // the songs that play next
            self.round_btn(ID_QUEUE, mini[0] + mini[2] - 78.0 * k, ty + 42.0 * k, 17.0 * k, Icon::Queue, 18.0 * k, am * 0.9, mini_on && self.modal.is_none());
            self.round_btn(ID_EXPAND, mini[0] + mini[2] - 36.0 * k, ty + 42.0 * k, 17.0 * k, Icon::ChevronUp, 17.0 * k, am * 0.9, mini_on);
        }

        // ── full screen content ──
        if an > 0.01 {
            self.round_btn(ID_CLOSE, fx + 44.0 * k, fy + 46.0 * k, 20.0 * k, Icon::ChevronDown, 20.0 * k, an, np_on);
            self.txt_ls("NOW PLAYING", fx + 78.0 * k, fy + 50.5 * k, 11.5 * k, true, WHITE, 0.55 * an, None, 1.9 * k);
            // source chip
            {
                let label = if stream { "ONLINE" } else { "YOUR LIBRARY" };
                let lw = self.cv.fonts.measure_ls(label, 10.0 * k, true, 1.5 * k);
                let ex = fx + 78.0 * k + self.cv.fonts.measure_ls("NOW PLAYING", 11.5 * k, true, 1.9 * k) + 16.0 * k;
                let (cw, ch) = (lw + 24.0 * k, 22.0 * k);
                fill_rr(&mut self.cv.frame, ex, fy + 35.0 * k, cw, ch, ch * 0.5, if stream { acc } else { WHITE }, if stream { 0.20 } else { 0.09 } * an);
                stroke_rr(&mut self.cv.frame, ex + 0.5, fy + 35.5 * k, cw - 1.0, ch - 1.0, ch * 0.5, 1.0 * k, if stream { acc } else { WHITE }, 0.28 * an);
                self.txt_ls(label, ex + 12.0 * k, fy + 50.0 * k, 10.0 * k, true, if stream { acc } else { WHITE }, 0.95 * an, None, 1.5 * k);
                if self.set.badges && !self.fmt_info.0.is_empty() {
                    let (f, lossless) = self.fmt_info.clone();
                    let hires = lossless && ["24-bit", "32-bit", "96 kHz", "192 kHz", "88.2 kHz", "176.4 kHz"].iter().any(|m| f.contains(m));
                    let text = if hires { format!("HI-RES · {f}") } else if lossless { format!("LOSSLESS · {f}") } else { f.clone() }.to_uppercase();
                    let tw = self.cv.fonts.measure_ls(&text, 10.0 * k, true, 1.2 * k);
                    let bx = ex + cw + 8.0 * k;
                    let col = if lossless { [1.0, 0.82, 0.40] } else { WHITE };
                    fill_rr(&mut self.cv.frame, bx, fy + 35.0 * k, tw + 24.0 * k, ch, ch * 0.5, col, if lossless { 0.16 } else { 0.07 } * an);
                    stroke_rr(&mut self.cv.frame, bx + 0.5, fy + 35.5 * k, tw + 23.0 * k, ch - 1.0, ch * 0.5, 1.0 * k, col, if lossless { 0.35 } else { 0.14 } * an);
                    self.txt_ls(&text, bx + 12.0 * k, fy + 50.0 * k, 10.0 * k, true, col, (if lossless { 0.95 } else { 0.6 }) * an, None, 1.2 * k);
                }
            }

            let tw = (left_w - 90.0 * k).min(asz + 80.0 * k).max(160.0 * k);
            let tx = lcx - tw * 0.5;
            let mut y = art_top + asz + 54.0 * k;
            self.txt_ls(&title, tx, y + (1.0 - tf) * 8.0 * k, 28.0 * k, true, WHITE, an * tf, Some(tw), -0.4 * k);
            y += 32.0 * k;
            self.txt(&sub, tx, y, 17.0 * k, false, acc, an * tf, Some(tw));
            y += 40.0 * k;
            self.slider(ID_NPSEEK, tx, y, tw, frac, an, np_on);
            let (t0, t1) = (fmt_time(pos), fmt_time(dur));
            self.txt(&t0, tx, y + 24.0 * k, 11.5 * k, false, WHITE, 0.5 * an, None);
            let w1 = self.cv.fonts.measure(&t1, 11.5 * k, false);
            self.txt(&t1, tx + tw - w1, y + 24.0 * k, 11.5 * k, false, WHITE, 0.5 * an, None);
            y += 76.0 * k;
            let (sh_on, rep) = (self.shuffle, self.repeat);
            self.toggle_btn(ID_SHUF, lcx - 148.0 * k, y, Icon::Shuffle, sh_on, false, 24.0 * k, an, np_on);
            self.round_btn(ID_PREV, lcx - 86.0 * k, y, 27.0 * k, Icon::Prev, 27.0 * k, an, np_on);
            self.play_btn(lcx, y, 35.0 * k, 32.0 * k, an, np_on);
            self.round_btn(ID_NEXT, lcx + 86.0 * k, y, 27.0 * k, Icon::Next, 27.0 * k, an, np_on);
            self.toggle_btn(ID_REP, lcx + 148.0 * k, y, Icon::Repeat, rep != Repeat::Off, rep == Repeat::One, 24.0 * k, an, np_on);
            y += 62.0 * k;
            let vw = (tw * 0.55).max(120.0 * k);
            icon(&mut self.cv.frame, Icon::Volume, lcx - vw * 0.5 - 22.0 * k, y, 19.0 * k, WHITE, 0.58 * an);
            let v = if self.drag == Some(ID_NPVOL) { self.drag_frac } else { self.volume };
            self.slider(ID_NPVOL, lcx - vw * 0.5, y, vw, v, an, np_on);

            let can = np_on && self.modal.is_none();
            let show_lyr = wide && !self.lyrics.is_empty();
            // lyrics are shown only when asked for; they fade in beside the player as it moves over
            if show_lyr && side > 0.01 {
                let (rx, ry, rw, rh) = (fx + left_w, fy + 40.0 * k, fw - left_w - 56.0 * k, fh - 80.0 * k);
                self.draw_lyrics(rx + (1.0 - side) * 40.0 * k, ry, rw, rh, an * smoothstep(0.35, 1.0, side));
            }
            // the row of extras under the volume: icons that open into a labelled pill under the mouse
            y += 54.0 * k;
            let (lyr_on, rom_on) = (self.set.lyrics_show, self.set.lyrics_roman);
            let q_open = matches!(self.modal, Some(Modal::Queue));
            let row = [
                (ID_QUEUE, Icon::Queue, "Queue", q_open, has),
                (ID_ADDCUR, Icon::ListPlus, "Add to playlist", false, has),
                (ID_LYRICS, Icon::Mic, "Lyrics", lyr_on, show_lyr),
                (ID_ROMAN, Icon::Letters, "English letters", rom_on, show_lyr && lyr_on && self.lyr_foreign),
            ];
            self.dock(&row, lcx, y, an, can);
        }
    }

    /// Where the songs in the queue come from, in a few words.
    fn queue_source(&self) -> &'static str {
        match (self.ytrack.is_some(), self.in_lq().is_some(), self.shuffle) {
            (true, _, false) => "From your search",
            (true, _, true) => "From your search, shuffled",
            (false, true, false) => "From your playlist",
            (false, true, true) => "From your playlist, shuffled",
            (false, false, false) => "From your library",
            (false, false, true) => "From your library, shuffled",
        }
    }

    /// The small cover of a song in the queue.
    fn q_cover(&mut self, it: &QItem, x: f32, y: f32, size: f32, r: f32, a: f32) {
        match &it.yid {
            Some(id) => {
                let tr = YtTrack { id: id.clone(), title: it.title.clone(), artist: it.artist.clone(), album: String::new(), dur: 0.0, art_url: String::new() };
                self.cover_yt(&tr, x, y, size, size, r, a);
            }
            None => self.cover(it.lib, x, y, size, size, r, a, false),
        }
    }

    /// A centred row of round icon buttons. The one under the mouse opens into a pill with its name and gently
    /// pushes its neighbours aside; a button that is switched on glows in the song's colour. A button whose
    /// `shown` is false folds away and the others close the gap.
    fn dock(&mut self, items: &[(u32, Icon, &str, bool, bool)], cx: f32, cy: f32, a: f32, active: bool) {
        let k = self.k;
        let acc = self.accent();
        let (d, gap, px) = (42.0 * k, 12.0 * k, 13.0 * k);
        // how much of each button is there (0 folded away, 1 fully there) and how far it is open
        let mut st = Vec::with_capacity(items.len());
        for &(id, _, label, _, shown) in items {
            let sp = self.swv.entry(DOCK_KEY + id).or_insert_with(|| Spring::tuned(shown as u8 as f32, 210.0, 24.0));
            sp.set(shown as u8 as f32);
            let pres = sp.x.clamp(0.0, 1.0);
            let open = self.hov(id).max(0.0);
            let lw = self.cv.fonts.measure(label, px, true);
            st.push((pres, open, lw));
        }
        let widths: Vec<f32> = st.iter().map(|&(pres, open, lw)| (d + (lw + 16.0 * k) * open) * pres).collect();
        // the row is centred as if every button were closed, so the one under the mouse grows around its own
        // middle and never slides out from under the pointer
        let closed: f32 = st.iter().map(|&(pres, _, _)| (d + gap) * pres).sum::<f32>() - gap;
        let mut x = cx - closed * 0.5;
        for (i, &(id, kind, label, on, shown)) in items.iter().enumerate() {
            let (pres, open, lw) = st[i];
            let slot = (d + gap) * pres;
            let mid = x + d * pres * 0.5;
            x += slot;
            if pres < 0.02 {
                continue;
            }
            let extra = widths[i] - d * pres;
            let before: f32 = (0..i).map(|j| widths[j] - d * st[j].0).sum();
            let after: f32 = (i + 1..items.len()).map(|j| widths[j] - d * st[j].0).sum();
            let mid = mid + (before - after) * 0.5;
            let pr = self.prs(id);
            let hv = self.hov(id).clamp(0.0, 1.0);
            let sc = (0.6 + 0.4 * pres) * (1.0 - 0.06 * pr);
            let (w, h) = ((d + extra / pres.max(0.02)) * sc, d * sc);
            let (bx, by) = (mid - w * 0.5, cy - h * 0.5 - 1.5 * k * hv);
            let al = a * pres;
            let tint = if on { acc } else { WHITE };
            if on || hv > 0.02 {
                glow(&mut self.cv.frame, mid, by + h * 0.62, h * (0.9 + 0.5 * hv), acc, (if on { 0.16 } else { 0.0 } + 0.14 * hv) * al);
            }
            fill_rr(&mut self.cv.frame, bx, by + 2.0 * k, w, h, h * 0.5, [0.0, 0.0, 0.0], (0.16 + 0.14 * hv) * al);
            fill_rr(&mut self.cv.frame, bx, by, w, h, h * 0.5, [0.0, 0.0, 0.0], 0.30 * hv * al);
            vgrad_rr(&mut self.cv.frame, bx, by, w, h, h * 0.5, (tint, (if on { 0.26 } else { 0.10 } + 0.08 * hv) * al), (tint, (if on { 0.14 } else { 0.04 } + 0.05 * hv) * al));
            stroke_rr(&mut self.cv.frame, bx + 0.5, by + 0.5, w - 1.0, h - 1.0, h * 0.5 - 0.5, 1.0 * k, tint, (if on { 0.55 } else { 0.16 } + 0.16 * hv) * al);
            let icol = if on { lighten(acc, 0.35) } else { WHITE };
            icon(&mut self.cv.frame, kind, bx + h * 0.5, by + h * 0.5, 19.0 * k * sc * (1.0 + 0.06 * hv), icol, (if on { 1.0 } else { 0.72 } + 0.28 * hv).min(1.0) * al);
            if open > 0.05 {
                // the name slides out from behind the icon and is cut off at the edge of the pill while it opens
                let room = w - h - 8.0 * k;
                let la = smoothstep(0.25, 0.9, open) * al;
                if room > 6.0 * k {
                    let tx = bx + h - 2.0 * k - 6.0 * k * (1.0 - open);
                    let cut = if room >= lw { None } else { Some(room) };
                    self.txt(label, tx, by + h * 0.5 + px * 0.36, px, true, WHITE, la, cut);
                }
            }
            if active && shown {
                self.hit(id, bx - gap * 0.5, by - 4.0 * k, w + gap, h + 8.0 * k);
            }
        }
    }

    /// Wraps every lyric line for width `w` (cached by key); returns the key.
    fn lyr_ensure(&mut self, w: f32) -> (usize, u32, usize) {
        let k = self.k;
        let px = 34.0 * k;
        let lh = px * 1.28;
        let gap = 26.0 * k;
        let key = (self.lyrics.len(), (w * 10.0) as u32, self.lyrics.iter().map(|(_, s)| s.len()).sum::<usize>());
        if self.lyr_cache.as_ref().map_or(true, |c| c.0 != key) {
            let mut wrapped: Vec<Vec<String>> = Vec::with_capacity(self.lyrics.len());
            for (_, s) in &self.lyrics {
                let s = if s.is_empty() { "♪".to_string() } else { s.clone() };
                wrapped.push(wrap(&mut self.cv.fonts, &s, px, true, w - 10.0 * k));
            }
            let mut centers = Vec::with_capacity(wrapped.len());
            let mut acc = 0.0;
            for l in &wrapped {
                let hh = l.len() as f32 * lh;
                centers.push(acc + hh * 0.5);
                acc += hh + gap;
            }
            // where each word sits on its row, and when it is sung: the fill sweeps across these
            let ls = -0.3 * k;
            let mut rows_all = Vec::with_capacity(wrapped.len());
            for (i, rows) in wrapped.iter().enumerate() {
                // start and end time of every visible character of the line
                let mut times: Vec<(f32, f32)> = Vec::new();
                for &(t0, t1, n) in self.lyr_words.get(i).map(|w| w.as_slice()).unwrap_or(&[]) {
                    for j in 0..n {
                        let (a, b) = (j as f32 / n as f32, (j + 1) as f32 / n as f32);
                        times.push((t0 + (t1 - t0) * a, t0 + (t1 - t0) * b));
                    }
                }
                let mut at = 0usize;
                let mut out_rows = Vec::with_capacity(rows.len());
                for row in rows {
                    let mut toks: Vec<[f32; 4]> = Vec::new();
                    if !times.is_empty() {
                        let chars: Vec<(usize, char)> = row.char_indices().collect();
                        let mut c = 0;
                        while c < chars.len() {
                            if chars[c].1.is_whitespace() {
                                c += 1;
                                continue;
                            }
                            let start = c;
                            while c < chars.len() && !chars[c].1.is_whitespace() {
                                c += 1;
                            }
                            let end_byte = if c < chars.len() { chars[c].0 } else { row.len() };
                            let x0 = if start == 0 { 0.0 } else { self.cv.fonts.measure_ls(&row[..chars[start].0], px, true, ls) + ls };
                            let x1 = self.cv.fonts.measure_ls(&row[..end_byte], px, true, ls);
                            let last = times.len() - 1;
                            let (ta, tb) = (times[at.min(last)].0, times[(at + (c - start) - 1).min(last)].1);
                            at += c - start;
                            toks.push([8.0 * k + x0, 8.0 * k + x1, ta, tb.max(ta + 0.01)]);
                        }
                    }
                    out_rows.push(toks);
                }
                rows_all.push(out_rows);
            }
            self.lyr_rows = rows_all;
            self.lyr_cache = Some((key, wrapped, centers));
            self.lyr_px.clear();
            self.lyr_glow.clear();
        }
        key
    }

    /// While the player is closed, lay out the lyrics and rasterise the lines near the current one a few at a time,
    /// so opening the full-screen player doesn't have to do that work in the middle of its animation.
    pub(super) fn warm_lyrics(&mut self) {
        if self.lyrics.is_empty() || self.np.x > 0.02 || self.np.target > 0.5 {
            return;
        }
        let k = self.k;
        let fw = self.w as f32 - 28.0 * k;
        if fw <= 980.0 * k {
            return;
        }
        let left_w = fw * 0.46;
        let w = fw - left_w - 56.0 * k;
        self.lyr_ensure(w);
        let Some((key, wrapped, centers)) = self.lyr_cache.take() else { return };
        let la = self.lyric_active.max(0.0).round() as usize;
        let mut made = 0;
        for i in la.saturating_sub(1)..(la + 7).min(wrapped.len()) {
            if self.lyr_px.contains_key(&i) {
                continue;
            }
            self.lyr_raster(i, &wrapped[i], w);
            made += 1;
            if made >= 2 {
                break;
            }
        }
        self.lyr_cache = Some((key, wrapped, centers));
    }

    /// Draws one lyric line (all its wrapped rows) into its own picture, and a blurred copy for its glow.
    /// Done once per line; afterwards the line is only copied onto the frame.
    fn lyr_raster(&mut self, i: usize, lines: &[String], w: f32) {
        if self.lyr_px.contains_key(&i) {
            return;
        }
        let k = self.k;
        let (px, lh) = (34.0 * k, 34.0 * k * 1.28);
        let hh = lines.len() as f32 * lh;
        let (pw, ph) = ((w + 16.0 * k).ceil() as u32, (hh + 8.0 * k).ceil() as u32);
        let Some(mut pm) = Pixmap::new(pw.max(1), ph.max(1)) else { return };
        for (j, l) in lines.iter().enumerate() {
            self.cv.fonts.draw_ls(&mut pm, l, 8.0 * k, (j as f32 + 0.8) * lh, px, true, WHITE, 1.0, None, -0.3 * k);
        }
        if self.lyr_glow.len() > 400 {
            self.lyr_glow.clear();
        }
        self.lyr_glow.insert(i, Halo::of(&pm, ((20.0 * k).round() as usize).max(4)));
        self.lyr_px.insert(i, pm);
    }

    fn draw_lyrics(&mut self, x: f32, y: f32, w: f32, h: f32, a: f32) {
        let k = self.k;
        let px = 34.0 * k;
        let lh = px * 1.28;
        let gap = 26.0 * k;
        let key = self.lyr_ensure(w);
        let (wrapped, centers) = match self.lyr_cache.take() {
            Some((k_, w_, c_)) => (w_, c_),
            None => return,
        };
        if centers.is_empty() {
            self.lyr_cache = Some((key, wrapped, centers));
            return;
        }
        let la = self.lyric_active.clamp(0.0, (centers.len() - 1) as f32);
        let (i0, fr) = (la.floor() as usize, la.fract());
        let i1 = (i0 + 1).min(centers.len() - 1);
        let focus = lerp(centers[i0], centers[i1], fr);
        let mid = y + h * 0.5;
        for (i, lines) in wrapped.iter().enumerate() {
            let cy = mid + centers[i] - focus;
            let hh = lines.len() as f32 * lh;
            if cy + hh < y || cy - hh > y + h {
                continue;
            }
            let d = (i as f32 - self.lyric_active).abs();
            let emph = 1.0 - smoothstep(0.0, 1.4, d);
            let edge = smoothstep(0.0, 70.0 * k, cy - y) * smoothstep(0.0, 70.0 * k, y + h - cy);
            // untimed lyrics have no "current" line to lift out
            let alpha = (if self.lyr_plain { 0.26 + 0.52 * (1.0 - smoothstep(0.0, 3.2, d)) } else { lerp(0.26, 1.0, emph) }) * edge * a;
            if alpha < 0.02 {
                continue;
            }
            let off = (1.0 - emph) * -8.0 * k;
            // each lyric line is rasterised once and then just copied onto the frame with its fade
            self.lyr_raster(i, lines, w);
            // word fill: the sung part of the line is fully lit, the rest waits dimmer, with a soft edge between
            let fill: Option<Vec<f32>> = match self.lyr_rows.get(i) {
                Some(rows) if !self.lyr_plain && emph > 0.02 && rows.iter().any(|r| !r.is_empty()) => {
                    let t = self.lyr_clock + 0.04;
                    Some(rows.iter().map(|r| fill_x(r, t)).collect())
                }
                _ => None,
            };
            let (dx, dy) = ((x + off).round() as i32, (cy - hh * 0.5).round() as i32);
            // glow: a soft halo in the song's colour around the line being sung, growing with the words
            if self.set.lyrics_glow && emph > 0.02 {
                if let Some(halo) = self.lyr_glow.get(&i) {
                    let pulse = 0.90 + 0.10 * (self.time * 2.4).sin();
                    let strength = emph * emph * edge * a * pulse * self.set.glow_amount * if self.lyr_plain { 0.5 } else { 1.0 };
                    let col = lighten(self.pal[0], 0.30);
                    blit_halo(&mut self.cv.frame, halo, dx, dy, col, strength, fill.as_deref(), lh, 40.0 * k);
                }
            }
            if let Some(pm) = self.lyr_px.get(&i) {
                match fill {
                    Some(f) => blit_fill(&mut self.cv.frame, pm, dx, dy, alpha.clamp(0.0, 1.0), &f, lh, 26.0 * k, lerp(1.0, 0.42, emph)),
                    None => blit_fill(&mut self.cv.frame, pm, dx, dy, alpha.clamp(0.0, 1.0), &[], lh, 1.0, 1.0),
                }
            }
        }
        self.lyr_cache = Some((key, wrapped, centers));
    }

    /// The small window in the middle of the screen: name a new playlist, or choose one for a song.
    fn draw_modal(&mut self) {
        let Some(modal) = self.modal.clone() else { return };
        let k = self.k;
        let (w, h) = (self.w as f32, self.h as f32);
        let p = self.modal_sp.x.clamp(0.0, 1.0);
        let acc = self.accent();
        // everything behind dims, and a click there closes the window
        self.hits.clear();
        fill_rr(&mut self.cv.frame, 0.0, 0.0, w, h, 0.0, [0.0, 0.0, 0.0], 0.55 * p);
        self.hit(ID_MODAL_CANCEL, 0.0, 0.0, w, h);
        let rows_fit = (((h - 330.0 * k) / (52.0 * k)) as usize).clamp(2, 6);
        // the queue: the song that is playing, then everything after it
        let queue: Vec<QItem> = match &modal {
            Modal::Queue => self.q_cur().and_then(|c| self.q_item(c)).into_iter().chain(self.up_next(usize::MAX)).collect(),
            _ => Vec::new(),
        };
        let n_rows = match &modal {
            Modal::Pick { .. } => self.lpl.len().min(rows_fit) + 1,
            Modal::Name { .. } => 0,
            Modal::Queue => queue.len().clamp(1, (((h - 300.0 * k) / (52.0 * k)) as usize).clamp(3, 9)),
        };
        let cw = (if matches!(modal, Modal::Queue) { 520.0 } else { 440.0 } * k).min(w - 40.0 * k);
        let ch = match &modal {
            Modal::Name { .. } => 236.0 * k,
            Modal::Pick { .. } | Modal::Queue => 110.0 * k + n_rows as f32 * 52.0 * k + 74.0 * k,
        };
        let (cx, cy) = ((w - cw) * 0.5, (h - ch) * 0.5 + (1.0 - p) * 16.0 * k);
        self.shadow(cx, cy, cw, ch, 26.0 * k, 44.0 * k, 18.0 * k, 0.7 * p);
        fill_rr(&mut self.cv.frame, cx, cy, cw, ch, 26.0 * k, [0.062, 0.066, 0.102], 0.985 * p);
        dgrad_rr(&mut self.cv.frame, cx, cy, cw, ch, 26.0 * k, (acc, 0.10 * p), (acc, 0.0));
        stroke_rr(&mut self.cv.frame, cx + 0.5, cy + 0.5, cw - 1.0, ch - 1.0, 26.0 * k, 1.0 * k, WHITE, 0.14 * p);
        self.hit(ID_BLOCK, cx, cy, cw, ch);
        let (tx, tw) = (cx + 28.0 * k, cw - 56.0 * k);
        match modal {
            Modal::Name { then } => {
                self.txt_ls("New playlist", tx, cy + 48.0 * k, 22.0 * k, true, WHITE, p, None, -0.3 * k);
                let sub = if then.is_some() { "The song is added to it straight away." } else { "Give it a name. You can add songs with the + on any song." };
                self.txt(sub, tx, cy + 74.0 * k, 13.0 * k, false, WHITE, 0.55 * p, Some(tw));
                // name field
                let (fy, fh) = (cy + 96.0 * k, 48.0 * k);
                fill_rr(&mut self.cv.frame, tx, fy, tw, fh, 14.0 * k, [0.0, 0.0, 0.0], 0.35 * p);
                stroke_rr(&mut self.cv.frame, tx + 0.5, fy + 0.5, tw - 1.0, fh - 1.0, 14.0 * k, 1.2 * k, acc, 0.75 * p);
                let text = self.modal_text.clone();
                let empty = text.is_empty();
                let maxw = tw - 36.0 * k;
                self.txt(if empty { "My playlist" } else { &text }, tx + 18.0 * k, fy + fh * 0.5 + 5.6 * k, 16.0 * k, false, WHITE, if empty { 0.35 } else { 1.0 } * p, Some(maxw));
                if (self.time * 1.8).sin() > 0.0 {
                    let cw_ = if empty { 0.0 } else { self.cv.fonts.measure(&text, 16.0 * k, false).min(maxw) };
                    fill_rr(&mut self.cv.frame, tx + 19.0 * k + cw_, fy + fh * 0.5 - 10.0 * k, 1.8 * k, 20.0 * k, k, WHITE, 0.9 * p);
                }
                let by = cy + ch - 66.0 * k;
                self.pill_btn(ID_MODAL_CANCEL, cx + cw - 28.0 * k - 236.0 * k, by, 108.0 * k, 42.0 * k, "Cancel", None, false, p, true);
                self.pill_btn(ID_MODAL_OK, cx + cw - 28.0 * k - 118.0 * k, by, 118.0 * k, 42.0 * k, "Create", Some(Icon::Check), true, if empty { 0.5 * p } else { p }, true);
            }
            Modal::Queue => {
                self.txt_ls("Queue", tx, cy + 48.0 * k, 22.0 * k, true, WHITE, p, None, -0.3 * k);
                let left = queue.len().saturating_sub(1);
                let sub = if queue.is_empty() {
                    "Nothing is playing.".to_string()
                } else {
                    format!("{} · {} {} to go", self.queue_source(), left, if left == 1 { "song" } else { "songs" })
                };
                self.txt(&sub, tx, cy + 74.0 * k, 13.0 * k, false, WHITE, 0.55 * p, Some(tw));
                let rh = 52.0 * k;
                let mut ry = cy + 96.0 * k;
                self.modal_scroll = self.modal_scroll.min(queue.len().saturating_sub(n_rows));
                let from = self.modal_scroll;
                let more = queue.len() > n_rows;
                if queue.is_empty() {
                    self.txt("Play a song and what comes next shows up here.", tx, ry + 30.0 * k, 14.0 * k, false, WHITE, 0.45 * p, Some(tw));
                }
                for (n, it) in queue.into_iter().enumerate().skip(from).take(n_rows) {
                    let now = n == 0;
                    let id = ID_UPNEXT + it.slot as u32;
                    let hv = if now { 0.0 } else { self.hov(id) };
                    if now {
                        fill_rr(&mut self.cv.frame, cx + 14.0 * k, ry + 2.0 * k, cw - 28.0 * k, rh - 4.0 * k, 14.0 * k, acc, 0.14 * p);
                    } else if hv > 0.01 {
                        fill_rr(&mut self.cv.frame, cx + 14.0 * k, ry + 2.0 * k, cw - 28.0 * k, rh - 4.0 * k, 14.0 * k, WHITE, 0.07 * hv * p);
                    }
                    self.q_cover(&it, tx, ry + (rh - 36.0 * k) * 0.5, 36.0 * k, 9.0 * k, p);
                    let tag = if now { "PLAYING".to_string() } else { format!("{n}") };
                    let tagw = self.cv.fonts.measure_ls(&tag, 10.0 * k, true, if now { 1.2 * k } else { 0.0 });
                    self.txt(&it.title, tx + 50.0 * k, ry + 23.0 * k, 15.0 * k, true, if now { acc } else { WHITE }, p, Some(tw - 76.0 * k - tagw));
                    self.txt(&it.artist, tx + 50.0 * k, ry + 41.0 * k, 12.0 * k, false, WHITE, 0.5 * p, Some(tw - 76.0 * k - tagw));
                    self.txt_ls(&tag, tx + tw - tagw - 4.0 * k, ry + rh * 0.5 + 3.5 * k, 10.0 * k, true, if now { acc } else { WHITE }, if now { 0.95 } else { 0.35 } * p, None, if now { 1.2 * k } else { 0.0 });
                    if !now {
                        self.hit(id, cx + 14.0 * k, ry, cw - 28.0 * k, rh);
                    }
                    ry += rh;
                }
                self.txt(if more { "Scroll for more · click a song to jump to it" } else { "Click a song to jump to it" }, tx, cy + ch - 36.0 * k, 12.0 * k, false, WHITE, 0.4 * p, Some(tw - 130.0 * k));
                self.pill_btn(ID_MODAL_CANCEL, cx + cw - 28.0 * k - 108.0 * k, cy + ch - 62.0 * k, 108.0 * k, 42.0 * k, "Close", None, false, p, true);
            }
            Modal::Pick { item } => {
                let song = match &item {
                    Item::Yt(t) => t.title.clone(),
                    Item::Local(path) => self.lib_index.get(path).and_then(|&i| self.lib.get(i)).map_or(String::new(), |t| t.title.clone()),
                };
                self.txt_ls("Add to playlist", tx, cy + 48.0 * k, 22.0 * k, true, WHITE, p, None, -0.3 * k);
                self.txt(&song, tx, cy + 74.0 * k, 13.5 * k, false, acc, 0.9 * p, Some(tw));
                let rh = 52.0 * k;
                let mut ry = cy + 96.0 * k;
                let shown = n_rows - 1;
                self.modal_scroll = self.modal_scroll.min(self.lpl.len().saturating_sub(shown));
                let from = self.modal_scroll;
                let names: Vec<(usize, String, usize)> = self.lpl.iter().enumerate().skip(from).take(shown).map(|(i, pl)| (i, pl.name.clone(), pl.items.len())).collect();
                for (i, name, n) in names {
                    let id = ID_PICK + i as u32;
                    let hv = self.hov(id);
                    if hv > 0.01 {
                        fill_rr(&mut self.cv.frame, cx + 14.0 * k, ry + 2.0 * k, cw - 28.0 * k, rh - 4.0 * k, 14.0 * k, WHITE, 0.07 * hv * p);
                    }
                    self.placeholder(&name, tx, ry + (rh - 36.0 * k) * 0.5, 36.0 * k, 36.0 * k, 9.0 * k, p);
                    self.txt(&name, tx + 50.0 * k, ry + 23.0 * k, 15.0 * k, true, WHITE, p, Some(tw - 60.0 * k));
                    self.txt(&format!("{n} {}", if n == 1 { "song" } else { "songs" }), tx + 50.0 * k, ry + 41.0 * k, 12.0 * k, false, WHITE, 0.5 * p, None);
                    self.hit(id, cx + 14.0 * k, ry, cw - 28.0 * k, rh);
                    ry += rh;
                }
                // a new one
                let hv = self.hov(ID_PICK_NEW);
                if hv > 0.01 {
                    fill_rr(&mut self.cv.frame, cx + 14.0 * k, ry + 2.0 * k, cw - 28.0 * k, rh - 4.0 * k, 14.0 * k, WHITE, 0.07 * hv * p);
                }
                fill_rr(&mut self.cv.frame, tx, ry + (rh - 36.0 * k) * 0.5, 36.0 * k, 36.0 * k, 9.0 * k, WHITE, 0.09 * p);
                icon(&mut self.cv.frame, Icon::Plus, tx + 18.0 * k, ry + rh * 0.5, 17.0 * k, acc, p);
                self.txt("New playlist", tx + 50.0 * k, ry + rh * 0.5 + 5.0 * k, 15.0 * k, true, WHITE, p, None);
                self.hit(ID_PICK_NEW, cx + 14.0 * k, ry, cw - 28.0 * k, rh);
                if self.lpl.len() > shown {
                    self.txt("Scroll for more", tx, cy + ch - 40.0 * k, 12.0 * k, false, WHITE, 0.4 * p, None);
                }
                self.pill_btn(ID_MODAL_CANCEL, cx + cw - 28.0 * k - 108.0 * k, cy + ch - 62.0 * k, 108.0 * k, 42.0 * k, "Cancel", None, false, p, true);
            }
        }
    }

    fn draw_toast(&mut self, mini: [f32; 4]) {
        let p = self.toast_sp.x.clamp(0.0, 1.0);
        let Some((msg, _)) = self.toast.clone() else {
            if p < 0.02 {
                return;
            }
            return;
        };
        if p < 0.02 {
            return;
        }
        let k = self.k;
        let w = self.w as f32;
        let tw = self.cv.fonts.measure(&msg, 13.5 * k, false).min(w - 360.0 * k).max(120.0 * k);
        let (bw, bh) = (tw + 56.0 * k, 44.0 * k);
        let bx = mini[0] + (mini[2] - bw) * 0.5;
        let by = mini[1] - 18.0 * k - bh + (1.0 - p) * 18.0 * k;
        let a = p * (1.0 - smoothstep(0.0, 0.5, self.np.x));
        self.shadow(bx, by, bw, bh, bh * 0.5, 22.0 * k, 8.0 * k, 0.5 * a);
        fill_rr(&mut self.cv.frame, bx, by, bw, bh, bh * 0.5, [0.07, 0.075, 0.115], 0.96 * a);
        stroke_rr(&mut self.cv.frame, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, bh * 0.5, 1.0 * k, WHITE, 0.14 * a);
        let acc = self.accent();
        fill_circle(&mut self.cv.frame, bx + 22.0 * k, by + bh * 0.5, 3.5 * k, acc, a);
        self.txt(&msg, bx + 38.0 * k, by + bh * 0.5 + 4.8 * k, 13.5 * k, false, WHITE, 0.95 * a, Some(tw));
    }
}

/// How far a row is filled at time `t`: the x of the fill edge, -inf before its first word, +inf after its last.
fn fill_x(row: &[[f32; 4]], t: f32) -> f32 {
    let Some(last) = row.last() else { return f32::NEG_INFINITY };
    if t >= last[3] {
        return f32::INFINITY;
    }
    let mut x = f32::NEG_INFINITY;
    for w in row {
        if t >= w[3] {
            x = w[1];
        } else if t > w[2] {
            x = lerp(w[0], w[1], (t - w[2]) / (w[3] - w[2]));
            break;
        } else {
            break;
        }
    }
    x
}

/// The blurred shape of a lyric line, with room around it for the blur to spread into.
pub(super) struct Halo {
    a: Vec<u8>,
    w: usize,
    h: usize,
    pad: usize,
}

impl Halo {
    fn of(src: &Pixmap, pad: usize) -> Halo {
        let (sw, sh) = (src.width() as usize, src.height() as usize);
        let (w, h) = (sw + 2 * pad, sh + 2 * pad);
        let mut a = vec![0u8; w * h];
        let sd = src.data();
        for y in 0..sh {
            for x in 0..sw {
                a[(y + pad) * w + x + pad] = sd[(y * sw + x) * 4];
            }
        }
        // three box blurs come close to a smooth bell-shaped blur
        let r = (pad / 3).max(1);
        let mut line = vec![0u32; w.max(h) + 1];
        for _ in 0..3 {
            for y in 0..h {
                let row = &mut a[y * w..(y + 1) * w];
                for i in 0..w {
                    line[i + 1] = line[i] + row[i] as u32;
                }
                for i in 0..w {
                    let (lo, hi) = (i.saturating_sub(r), (i + r + 1).min(w));
                    row[i] = ((line[hi] - line[lo]) / (2 * r + 1) as u32) as u8;
                }
            }
            for x in 0..w {
                for i in 0..h {
                    line[i + 1] = line[i] + a[i * w + x] as u32;
                }
                for i in 0..h {
                    let (lo, hi) = (i.saturating_sub(r), (i + r + 1).min(h));
                    a[i * w + x] = ((line[hi] - line[lo]) / (2 * r + 1) as u32) as u8;
                }
            }
        }
        Halo { a, w, h, pad }
    }
}

/// Adds a lyric line's glow to the frame as light: brightest behind the letters, fading outwards.
/// With `fill`, only the part of each row that has been sung glows (blended over `soft` pixels).
fn blit_halo(dst: &mut Pixmap, halo: &Halo, dx: i32, dy: i32, rgb: [f32; 3], strength: f32, fill: Option<&[f32]>, row_h: f32, soft: f32) {
    if strength <= 0.004 {
        return;
    }
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let pad = halo.pad as i32;
    let (ox, oy) = (dx - pad, dy - pad);
    // blurring spreads the letters thin, so the light is boosted back up
    let gain = strength * 2.3;
    let col = [rgb[0] * gain, rgb[1] * gain, rgb[2] * gain];
    let dd = dst.data_mut();
    for gy in 0..halo.h as i32 {
        let y = oy + gy;
        if y < 0 || y >= dh {
            continue;
        }
        let fx = match fill {
            Some(f) if !f.is_empty() => {
                let row = ((((gy - pad).max(0)) as f32 / row_h) as usize).min(f.len() - 1);
                f[row]
            }
            _ => f32::INFINITY,
        };
        if fx == f32::NEG_INFINITY {
            continue;
        }
        let x_from = (-ox).max(0);
        let x_to = (halo.w as i32).min(dw - ox);
        for gx in x_from..x_to {
            let v = halo.a[(gy as usize) * halo.w + gx as usize];
            if v == 0 {
                continue;
            }
            let lit = if fx == f32::INFINITY { 1.0 } else { smoothstep(0.0, 1.0, (fx - (gx - pad) as f32) / soft + 0.5) };
            if lit <= 0.0 {
                break;
            }
            let o = v as f32 * lit;
            let di = ((y * dw + ox + gx) * 4) as usize;
            for c in 0..3 {
                dd[di + c] = (dd[di + c] as f32 + col[c] * o).min(255.0) as u8;
            }
        }
    }
}

/// Adds a pre-rendered lyric line to the frame. Each row is fully lit up to its fill edge and dimmed to
/// `unsung` after it, blended over `soft` pixels so the fill glides instead of stepping.
fn blit_fill(dst: &mut Pixmap, src: &Pixmap, dx: i32, dy: i32, alpha: f32, fill: &[f32], row_h: f32, soft: f32, unsung: f32) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let sd = src.data();
    let dd = dst.data_mut();
    for sy in 0..sh {
        let y = dy + sy;
        if y < 0 || y >= dh {
            continue;
        }
        let row = ((sy as f32 / row_h) as usize).min(fill.len().saturating_sub(1));
        let fx = fill.get(row).copied().unwrap_or(f32::NEG_INFINITY);
        for sx in 0..sw {
            let x = dx + sx;
            if x < 0 || x >= dw {
                continue;
            }
            let si = ((sy * sw + sx) * 4) as usize;
            if sd[si] == 0 && sd[si + 1] == 0 && sd[si + 2] == 0 {
                continue;
            }
            let lit = if fx == f32::INFINITY {
                1.0
            } else if fx == f32::NEG_INFINITY {
                0.0
            } else {
                smoothstep(0.0, 1.0, (fx - sx as f32) / soft + 0.5)
            };
            let o = alpha * (unsung + (1.0 - unsung) * lit);
            let di = ((y * dw + x) * 4) as usize;
            for c in 0..3 {
                dd[di + c] = (dd[di + c] as f32 + sd[si + c] as f32 * o).min(255.0) as u8;
            }
        }
    }
}

/// Copies the pixels of one rectangle between two pictures of the same size.
fn copy_rect(dst: &mut [u8], src: &[u8], stride: usize, x0: usize, y0: usize, x1: usize, y1: usize) {
    if x1 <= x0 {
        return;
    }
    for y in y0..y1 {
        dst[y * stride + x0 * 4..y * stride + x1 * 4].copy_from_slice(&src[y * stride + x0 * 4..y * stride + x1 * 4]);
    }
}

/// The app's logo (rounded corners, transparent outside them) at `size` pixels.
fn logo_at(size: u32) -> Option<Pixmap> {
    let img = image::load_from_memory(include_bytes!("../../assets/logo.png")).ok()?;
    let img = img.resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
    let mut data = img.into_raw();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for c in &mut px[..3] {
            *c = (*c as u32 * a / 255) as u8;
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(size, size)?)
}

fn lighten(c: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(c[0], 1.0, t), lerp(c[1], 1.0, t), lerp(c[2], 1.0, t)]
}

/// Parallel bilinear upscale of the low-res ambient canvas with film grain baked in.
fn upscale_grain(src: &Pixmap, dst: &mut Pixmap, grain: &[i8]) {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (dw, dh) = (dst.width() as usize, dst.height() as usize);
    let sd = src.data();
    let xs: Vec<(usize, usize, f32)> = (0..dw)
        .map(|x| {
            let fx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            (x0 * 4, (x0 + 1).min(sw - 1) * 4, fx - x0 as f32)
        })
        .collect();
    dst.data_mut().par_chunks_mut(dw * 4).enumerate().for_each_init(
        || vec![0f32; sw * 4],
        |mix, (y, row)| {
            let fy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let ty = fy - y0 as f32;
            let (r0, r1) = (&sd[y0 * sw * 4..(y0 + 1) * sw * 4], &sd[y1 * sw * 4..(y1 + 1) * sw * 4]);
            // blend the two source rows once, then every pixel only blends sideways
            for ((m, a), b) in mix.iter_mut().zip(r0).zip(r1) {
                *m = *a as f32 + (*b as f32 - *a as f32) * ty;
            }
            let g = &grain[(y & 255) * 256..(y & 255) * 256 + 256];
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let (a, b, tx) = xs[x];
                let n = g[x & 255] as f32;
                for c in 0..3 {
                    px[c] = (mix[a + c] + (mix[b + c] - mix[a + c]) * tx + n).clamp(0.0, 255.0) as u8;
                }
                px[3] = 255;
            }
        },
    );
}
