//! Start-up animation, "sound becomes the name": a beat pulses, opens into ribbons of sound,
//! and their particles gather into the word Lushbeat. Click or press any key to skip.
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
use tiny_skia::Pixmap;

const WORD: &str = "Lushbeat";
/// The app starts showing through here, and the intro is gone at `END`.
pub const FADE: f32 = 3.55;
pub const END: f32 = 4.15;

const BG: [f32; 3] = [7.0, 7.0, 13.0];
/// The logo's colours, left to right: violet → magenta → red
const STOPS: [[f32; 3]; 3] = [[150.0, 70.0, 255.0], [240.0, 40.0, 170.0], [255.0, 60.0, 80.0]];

fn tint(u: f32) -> [f32; 3] {
    let u = u.clamp(0.0, 1.0) * 2.0;
    let (i, f) = if u < 1.0 { (0, u) } else { (1, u - 1.0) };
    std::array::from_fn(|c| STOPS[i][c] + (STOPS[i + 1][c] - STOPS[i][c]) * f)
}

fn ramp(a: f32, b: f32, t: f32) -> f32 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

struct Dot {
    /// target inside the word, relative to the word's top-left
    tx: f32,
    ty: f32,
    /// position along the ribbon it starts from, and which ribbon
    u: f32,
    lane: usize,
    delay: f32,
    swirl: f32,
    size: f32,
}

/// The word rasterised once per window size.
struct Word {
    px: f32,
    w: usize,
    h: usize,
    cov: Vec<u8>,
    glow: Vec<u8>,
    dots: Vec<Dot>,
}

pub struct Intro {
    pub t: f32,
    font: fontdue::Font,
    word: Option<Word>,
    /// The logo mark on black (RGB), scaled for this window: (side, pixels).
    mark: Option<(usize, Vec<u8>)>,
    buf: Vec<u8>,
}

/// The logo mark at `side` pixels; it sits on black, so adding it as light leaves only the mark.
fn mark_at(side: usize) -> Option<(usize, Vec<u8>)> {
    let img = image::load_from_memory(include_bytes!("../assets/logo-mark.png")).ok()?;
    let img = img.resize_exact(side as u32, side as u32, image::imageops::FilterType::Lanczos3).to_rgb8();
    Some((side, img.into_raw()))
}

fn box_blur(src: &mut [u8], w: usize, h: usize, r: usize) {
    let mut line = vec![0u8; w.max(h)];
    let mut run = |data: &mut [u8], start: usize, step: usize, n: usize| {
        for i in 0..n {
            line[i] = data[start + i * step];
        }
        let mut sum: u32 = (0..=r.min(n - 1)).map(|i| line[i] as u32).sum();
        for i in 0..n {
            data[start + i * step] = (sum / (2 * r as u32 + 1)) as u8;
            if i + r + 1 < n {
                sum += line[i + r + 1] as u32;
            }
            if i >= r {
                sum -= line[i - r] as u32;
            }
        }
    };
    for y in 0..h {
        run(src, y * w, 1, w);
    }
    for x in 0..w {
        run(src, x, w, h);
    }
}

fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9);
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x & 0xFFFF) as f32 / 65535.0
}

impl Word {
    fn new(font: &fontdue::Font, px: f32) -> Word {
        let track = -0.018 * px;
        let glyphs: Vec<_> = WORD.chars().map(|c| font.rasterize(c, px)).collect();
        let total: f32 = glyphs.iter().map(|g| g.0.advance_width + track).sum::<f32>() - track;
        let pad = (px * 0.55).ceil() as usize;
        let (w, h) = (total.ceil() as usize + pad * 2, (px * 1.30).ceil() as usize + pad * 2);
        let base = pad as i32 + (px * 0.98) as i32;
        let mut cov = vec![0u8; w * h];
        let mut pen = pad as f32;
        for (m, bmp) in &glyphs {
            let (gx, gy) = ((pen + m.xmin as f32).round() as i32, base - m.height as i32 - m.ymin);
            for row in 0..m.height {
                for col in 0..m.width {
                    let (x, y) = (gx + col as i32, gy + row as i32);
                    if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                        let c = &mut cov[y as usize * w + x as usize];
                        *c = (*c).max(bmp[row * m.width + col]);
                    }
                }
            }
            pen += m.advance_width + track;
        }
        let mut glow = cov.clone();
        let r = (px * 0.11).max(2.0) as usize;
        for _ in 0..3 {
            box_blur(&mut glow, w, h, r);
        }
        let step = (px / 34.0).max(2.0);
        let mut dots = Vec::new();
        let mut y = 0.0;
        while y < h as f32 {
            let mut x = 0.0;
            while x < w as f32 {
                if cov[y as usize * w + x as usize] > 120 {
                    let n = dots.len() as u32 * 7;
                    let u = (x / w as f32 + (hash(n) - 0.5) * 0.35).clamp(0.0, 1.0);
                    dots.push(Dot {
                        tx: x,
                        ty: y,
                        u,
                        lane: (hash(n + 1) * 3.0) as usize % 3,
                        delay: (x / w as f32) * 0.34 + hash(n + 2) * 0.24,
                        swirl: (hash(n + 3) - 0.5) * 2.0,
                        size: 0.55 + hash(n + 4) * 0.75,
                    });
                }
                x += step;
            }
            y += step;
        }
        Word { px, w, h, cov, glow, dots }
    }
}

/// An RGB canvas that only ever adds light (or mixes toward a colour).
struct Light<'a> {
    data: &'a mut [u8],
    w: i32,
    h: i32,
}

impl Light<'_> {
    fn add(&mut self, x: i32, y: i32, c: [f32; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let i = ((y * self.w + x) * 4) as usize;
        let a = a.min(1.0);
        for k in 0..3 {
            let v = self.data[i + k] as f32;
            // screen blend: never clips to a flat patch
            self.data[i + k] = (v + (255.0 - v) * c[k] / 255.0 * a) as u8;
        }
    }

    /// soft round point
    fn dot(&mut self, x: f32, y: f32, r: f32, c: [f32; 3], a: f32) {
        let n = r.ceil() as i32 + 1;
        let (ix, iy) = (x.floor() as i32, y.floor() as i32);
        for yy in iy - n..=iy + n {
            for xx in ix - n..=ix + n {
                let d = ((xx as f32 + 0.5 - x).powi(2) + (yy as f32 + 0.5 - y).powi(2)).sqrt();
                let f = (r + 0.5 - d).clamp(0.0, 1.0);
                self.add(xx, yy, c, a * f);
            }
        }
    }
}

/// Height of ribbon `lane` at `u` (0..1 across the screen), in units of the ribbon amplitude.
fn wave(lane: usize, u: f32, t: f32) -> f32 {
    let l = lane as f32;
    let env = (PI * u).sin().max(0.0).powf(1.8);
    env * ((u * (2.1 + 0.55 * l) * TAU - t * (3.4 + 0.7 * l) + l * 2.1).sin() * 0.72 + (u * (5.3 + l) * TAU + t * 2.3 + l).sin() * 0.28)
}

impl Intro {
    pub fn new() -> Intro {
        let font = fontdue::Font::from_bytes(include_bytes!("../assets/Inter-SemiBold.otf") as &[u8], Default::default()).expect("font");
        Intro { t: 0.0, font, word: None, mark: None, buf: Vec::new() }
    }

    pub fn skip(&mut self) {
        self.t = self.t.max(FADE);
    }

    pub fn covers_app(&self) -> bool {
        self.t < FADE
    }

    /// Draws over `frame`; after `FADE` what is already there shows through.
    pub fn draw(&mut self, frame: &mut Pixmap, k: f32) {
        let (w, h) = (frame.width() as usize, frame.height() as usize);
        let t = self.t;
        let px = (132.0 * k).min(w as f32 * 0.155).round();
        if self.word.as_ref().map_or(true, |m| m.px != px) {
            self.word = Some(Word::new(&self.font, px));
        }
        // scaled on the first frame, with the word, so nothing stalls mid-animation
        let side = (px * 1.05).round().max(8.0) as usize;
        if self.mark.as_ref().map_or(true, |(n, _)| *n != side) {
            self.mark = mark_at(side);
        }
        let mut buf = std::mem::take(&mut self.buf);
        buf.resize(w * h * 4, 0);
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.48);

        // ground with a slow aurora behind the centre; dithered so it never bands
        let warmth = ramp(0.0, 1.6, t);
        buf.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let dy = (y as f32 - cy) / (h as f32 * 0.46);
            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                let dx = (x as f32 - cx) / (w as f32 * 0.42);
                let f = (1.0 - (dx * dx + dy * dy)).max(0.0);
                let f = f * f * 0.13 * warmth;
                let c = tint(x as f32 / w as f32);
                let n = hash((x as u32).wrapping_mul(73) ^ (y as u32).wrapping_mul(9277)) - 0.5;
                for i in 0..3 {
                    p[i] = (BG[i] + c[i] * f + n + 0.5) as u8;
                }
                p[3] = 255;
            }
        });

        let mut lit = Light { data: &mut buf, w: w as i32, h: h as i32 };
        let white = [255.0, 244.0, 250.0];

        // 1 · the beat: a point of light and two rings
        let core = ramp(0.0, 0.25, t) * (1.0 - ramp(0.62, 0.95, t));
        if core > 0.0 {
            let beat = (-(t - 0.34).powi(2) / 0.006).exp() + 0.7 * (-(t - 0.60).powi(2) / 0.005).exp();
            let r = (5.0 + 6.0 * beat) * k;
            // smooth halo around the point
            let halo = r * 8.0;
            for y in (cy - halo) as i32..=(cy + halo) as i32 {
                for x in (cx - halo) as i32..=(cx + halo) as i32 {
                    let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / halo;
                    lit.add(x, y, tint(0.5), (1.0 - d).max(0.0).powi(3) * 0.45 * core);
                }
            }
            lit.dot(cx, cy, r, white, core);
        }
        for (start, reach) in [(0.34, 250.0), (0.60, 340.0)] {
            let p = (t - start) / 0.9;
            if (0.0..1.0).contains(&p) {
                let r = (8.0 + reach * (1.0 - (1.0 - p).powi(3))) * k;
                let n = (TAU * r / 1.1) as usize;
                for i in 0..n {
                    let a = i as f32 / n as f32 * TAU;
                    lit.dot(cx + r * a.cos(), cy + r * a.sin(), 0.8 * k, tint(0.5 + 0.5 * a.cos()), 0.5 * (1.0 - p).powi(2));
                }
            }
        }

        // 2 · ribbons of sound opening out from the point
        let open = ramp(0.55, 1.25, t);
        let amp = h as f32 * 0.14 * open * (1.0 - ramp(1.55, 2.35, t));
        let ribbons = open * (1.0 - ramp(1.6, 2.3, t));
        if ribbons > 0.0 {
            let half = w as f32 * 0.5 * open;
            for lane in 0..3 {
                for x in (cx - half).max(0.0) as usize..(cx + half).min(w as f32) as usize {
                    let u = x as f32 / w as f32;
                    let y = cy + amp * wave(lane, u, t);
                    let y2 = cy + amp * wave(lane, u + 1.0 / w as f32, t);
                    let edge = (PI * u).sin().max(0.0);
                    let c = tint(u + (lane as f32 - 1.0) * 0.18);
                    let (lo, hi) = (y.min(y2), y.max(y2));
                    let reach = 9.0 * k;
                    for yy in (lo - reach) as i32..=(hi + reach) as i32 {
                        let p = yy as f32 + 0.5;
                        let d = (lo - p).max(p - hi).max(0.0);
                        let line = (1.4 * k - d).clamp(0.0, 1.0);
                        let soft = (1.0 - d / reach).max(0.0).powi(2) * 0.22;
                        lit.add(x as i32, yy, c, (line * 0.85 + soft) * ribbons * edge);
                    }
                }
            }
        }

        let word = self.word.as_ref().unwrap();
        let (ox, oy) = (cx - word.w as f32 * 0.5, cy - word.h as f32 * 0.5);

        // 3 · particles leave the ribbons and gather into the letters
        let fade_dots = 1.0 - ramp(2.45, 2.95, t);
        if t > 0.95 && fade_dots > 0.0 {
            for d in &word.dots {
                let p = ramp(1.25 + d.delay, 2.05 + d.delay, t);
                let born = ramp(0.95 + d.delay * 0.5, 1.35 + d.delay * 0.5, t);
                let sx = d.u * w as f32;
                let sy = cy + h as f32 * 0.14 * wave(d.lane, d.u, t.min(1.25 + d.delay));
                let (tx, ty) = (ox + d.tx, oy + d.ty);
                let bend = (PI * p).sin() * d.swirl * 70.0 * k;
                let x = sx + (tx - sx) * p + bend * 0.6;
                let y = sy + (ty - sy) * p + bend;
                let c = tint((d.tx / word.w as f32) * p + d.u * (1.0 - p));
                let hot = ramp(0.75, 1.0, p) * 0.35;
                let c = std::array::from_fn(|i| c[i] + (white[i] - c[i]) * hot);
                lit.dot(x, y, d.size * k * (1.0 + 0.5 * p), c, born * fade_dots * 0.9);
            }
        }

        // 4 · the name turns solid, glows, and a light runs across it
        let solid = ramp(2.25, 2.85, t);
        if solid > 0.0 {
            let breathe = 1.0 + 0.25 * (-(t - 2.8).powi(2) / 0.05).exp();
            let sweep = -0.25 + 1.5 * ramp(2.75, 3.45, t);
            let (ix, iy) = (ox.round() as i32, oy.round() as i32);
            for y in 0..word.h {
                for x in 0..word.w {
                    let (g, c) = (word.glow[y * word.w + x], word.cov[y * word.w + x]);
                    if g == 0 && c == 0 {
                        continue;
                    }
                    let u = x as f32 / word.w as f32;
                    let col = tint(u);
                    let (sx, sy) = (ix + x as i32, iy + y as i32);
                    lit.add(sx, sy, col, g as f32 / 255.0 * 0.62 * breathe * solid);
                    if c > 0 && sx >= 0 && sy >= 0 && sx < lit.w && sy < lit.h {
                        let v = y as f32 / word.h as f32;
                        let shine = (-((u + (v - 0.5) * 0.12 - sweep) / 0.055).powi(2)).exp();
                        // white at the top melting into the gradient below
                        let lift = (0.80 - (v - 0.34) * 1.7).clamp(0.12, 0.82);
                        let a = c as f32 / 255.0 * solid;
                        let i = ((sy * lit.w + sx) * 4) as usize;
                        for n in 0..3 {
                            let mut to = col[n] + (255.0 - col[n]) * lift;
                            to += (255.0 - to) * shine;
                            lit.data[i + n] = (lit.data[i + n] as f32 * (1.0 - a) + to * a) as u8;
                        }
                    }
                }
            }
        }

        // the logo rises into place above the name
        let show = ramp(2.35, 3.0, t);
        if show > 0.0 {
            if let Some((n, rgb)) = &self.mark {
                let (mx, my) = ((cx - *n as f32 * 0.5).round() as i32, (cy - px * 1.42 + (1.0 - show) * 14.0 * k).round() as i32);
                for y in 0..*n {
                    for x in 0..*n {
                        let p = &rgb[(y * n + x) * 3..][..3];
                        if p[0] | p[1] | p[2] != 0 {
                            lit.add(mx + x as i32, my + y as i32, [p[0] as f32, p[1] as f32, p[2] as f32], show);
                        }
                    }
                }
            }
        }

        // 5 · a small equaliser that dances, then settles into a line
        let eq = ramp(2.45, 2.9, t);
        if eq > 0.0 {
            let calm = ramp(3.0, 3.5, t);
            const N: usize = 27;
            let gap = 9.0 * k;
            let base = cy + px * 0.82;
            for i in 0..N {
                let u = i as f32 / (N - 1) as f32;
                let env = (PI * (0.08 + 0.84 * u)).sin();
                let dance = 0.35 + 0.65 * (t * 9.0 + i as f32 * 1.7).sin().abs() * (0.6 + 0.4 * (t * 5.0 - i as f32 * 0.6).sin());
                let bar = (1.5 + 16.0 * env * dance * (1.0 - calm) * eq) * k;
                let x = cx + (i as f32 - (N - 1) as f32 * 0.5) * gap;
                let mut y = base - bar;
                while y <= base + bar {
                    lit.dot(x, y, 1.6 * k, tint(u), eq * (0.9 - 0.35 * calm));
                    y += k.max(1.0);
                }
            }
        }

        // hand over to the app
        let out = 1.0 - ramp(FADE, END, t);
        let dst = frame.data_mut();
        if out >= 0.999 {
            dst.copy_from_slice(&buf);
        } else {
            let a = (out * 256.0) as u32;
            dst.par_chunks_mut(w * 4).zip(buf.par_chunks(w * 4)).for_each(|(d, s)| {
                for (d, s) in d.iter_mut().zip(s) {
                    *d = ((*s as u32 * a + *d as u32 * (256 - a)) >> 8) as u8;
                }
            });
        }
        self.buf = buf;
    }
}
