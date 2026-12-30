//! The moving background of the full-screen player: the song's cover, melted into soft colour.
//! It is sampled on a small grid (a few thousand pixels) and scaled up, so it stays cheap every frame.
use rayon::prelude::*;
use tiny_skia::Pixmap;

const T: usize = 24;
type Tex = Vec<[f32; 3]>;

#[derive(Default)]
pub struct ArtBg {
    cur: Tex,
    prev: Tex,
    /// Which picture `cur` was made from.
    pub key: u64,
    mix: f32,
    phase: f32,
}

/// Averages the cover down to a tiny picture, softens it and lifts its colour.
fn finish(mut t: Tex) -> Tex {
    for _ in 0..2 {
        let s = t.clone();
        for y in 0..T {
            for x in 0..T {
                let mut m = [0.0f32; 3];
                for (dx, dy) in [(0, 0), (0, 1), (2, 1), (1, 0), (1, 2), (1, 1)] {
                    let p = s[(y + dy).saturating_sub(1).min(T - 1) * T + (x + dx).saturating_sub(1).min(T - 1)];
                    for c in 0..3 {
                        m[c] += p[c] / 6.0;
                    }
                }
                t[y * T + x] = m;
            }
        }
    }
    for p in t.iter_mut() {
        let l = 0.3 * p[0] + 0.59 * p[1] + 0.11 * p[2];
        for c in p.iter_mut() {
            *c = (l + (*c - l) * 1.45).clamp(0.0, 1.0);
        }
    }
    t
}

impl ArtBg {
    fn set(&mut self, t: Tex, key: u64) {
        self.prev = if self.cur.is_empty() { t.clone() } else { self.blended() };
        self.cur = t;
        self.key = key;
        self.mix = 0.0;
    }

    fn blended(&self) -> Tex {
        let m = self.mix;
        self.cur.iter().zip(&self.prev).map(|(a, b)| [b[0] + (a[0] - b[0]) * m, b[1] + (a[1] - b[1]) * m, b[2] + (a[2] - b[2]) * m]).collect()
    }

    pub fn from_art(&mut self, art: &Pixmap, key: u64) {
        let (w, h) = (art.width() as usize, art.height() as usize);
        let d = art.data();
        let mut t = vec![[0.0f32; 3]; T * T];
        for y in 0..T {
            for x in 0..T {
                let (mut m, mut n) = ([0u32; 3], 0u32);
                for yy in (y * h / T..(y + 1) * h / T).step_by(3) {
                    for xx in (x * w / T..(x + 1) * w / T).step_by(3) {
                        let i = (yy * w + xx) * 4;
                        for c in 0..3 {
                            m[c] += d[i + c] as u32;
                        }
                        n += 1;
                    }
                }
                let n = n.max(1) as f32 * 255.0;
                t[y * T + x] = [m[0] as f32 / n, m[1] as f32 / n, m[2] as f32 / n];
            }
        }
        self.set(finish(t), key);
    }

    /// For a song without a cover: patches of its theme colours.
    pub fn from_palette(&mut self, pal: &[[f32; 3]; 3], key: u64) {
        let t = (0..T * T).map(|i| pal[((i % T) / 9 + (i / T) / 7) % 3]).collect();
        self.set(finish(t), key);
    }

    pub fn step(&mut self, dt: f32, playing: bool) {
        self.phase += dt * if playing { 1.0 } else { 0.25 };
        self.mix = (self.mix + dt / 1.2).min(1.0);
    }

    pub fn draw(&self, frame: &mut Pixmap, rect: [f32; 4], radius: f32, alpha: f32) {
        if self.cur.is_empty() || alpha <= 0.004 {
            return;
        }
        let tex = self.blended();
        let [rx, ry, rw, rh] = rect;
        let (gw, gh) = (((rw / 12.0) as usize).clamp(24, 200), ((rh / 12.0) as usize).clamp(18, 130));
        let t = self.phase;
        // mirrored repeat with bilinear sampling
        let fold = |v: f32| {
            let v = v.rem_euclid(2.0);
            (if v > 1.0 { 2.0 - v } else { v }) * (T - 1) as f32
        };
        let sample = |u: f32, v: f32| {
            let (x, y) = (fold(u), fold(v));
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(T - 1), (y0 + 1).min(T - 1));
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let mut o = [0.0f32; 3];
            for c in 0..3 {
                let a = tex[y0 * T + x0][c] * (1.0 - fx) + tex[y0 * T + x1][c] * fx;
                let b = tex[y1 * T + x0][c] * (1.0 - fx) + tex[y1 * T + x1][c] * fx;
                o[c] = a * (1.0 - fy) + b * fy;
            }
            o
        };
        // three copies of the cover turning and drifting at their own speeds
        let layers: [(f32, f32, f32); 3] = [(0.09, 0.85, 0.0), (-0.13, 1.35, 2.1), (0.17, 1.9, 4.3)];
        let turns = layers.map(|(s, z, o)| {
            let (sn, cs) = (t * s + o).sin_cos();
            (sn * z, cs * z, 0.5 + 0.32 * (t * 0.11 + o).sin(), 0.5 + 0.32 * (t * 0.09 + o * 1.7).cos())
        });
        let asp = rw / rh.max(1.0);
        let mut grid = vec![[0.0f32; 3]; gw * gh];
        for (i, g) in grid.iter_mut().enumerate() {
            let (px, py) = (((i % gw) as f32 / (gw - 1) as f32 - 0.5) * asp, (i / gw) as f32 / (gh - 1) as f32 - 0.5);
            // a slow swirl bends the picture like liquid
            let wx = px + 0.16 * (py * 3.1 + t * 0.42).sin();
            let wy = py + 0.16 * (px * 2.6 - t * 0.33).cos();
            let mut col = [0.0f32; 3];
            for (n, &(sn, cs, ox, oy)) in turns.iter().enumerate() {
                let s = sample(ox + (wx * cs - wy * sn) * 0.6, oy + (wx * sn + wy * cs) * 0.6);
                let w = [0.45, 0.33, 0.22][n];
                for c in 0..3 {
                    col[c] += s[c] * w;
                }
            }
            // kept dark enough for white text on top
            let l = 0.3 * col[0] + 0.59 * col[1] + 0.11 * col[2];
            let shade = (0.34 / l.max(0.05)).min(0.95) * (1.0 - 0.34 * (px * px / (asp * asp) + py * py)) * (1.0 - 0.16 * (py + 0.5));
            *g = col.map(|c| (c * shade).clamp(0.0, 1.0) * 255.0);
        }
        let (fw, fh) = (frame.width() as usize, frame.height() as usize);
        let (x0, y0) = (rx.max(0.0) as usize, ry.max(0.0) as usize);
        let (x1, y1) = (((rx + rw) as usize).min(fw), ((ry + rh) as usize).min(fh));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let r = radius.min(rw * 0.5).min(rh * 0.5);
        let a = alpha.min(1.0);
        frame.data_mut()[y0 * fw * 4..y1 * fw * 4].par_chunks_mut(fw * 4).enumerate().for_each(|(row, line)| {
            let y = (y0 + row) as f32 + 0.5;
            let gy = ((y - ry) / rh * (gh - 1) as f32).clamp(0.0, (gh - 1) as f32 - 0.001);
            let (j, ty) = (gy as usize, gy.fract());
            let dy = (ry + r - y).max(y - (ry + rh - r)).max(0.0);
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = (rx + r - px).max(px - (rx + rw - r)).max(0.0);
                let cover = if dx > 0.0 && dy > 0.0 { (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0) } else { 1.0 };
                let m = a * cover;
                if m <= 0.0 {
                    continue;
                }
                let gx = ((px - rx) / rw * (gw - 1) as f32).clamp(0.0, (gw - 1) as f32 - 0.001);
                let (i, tx) = (gx as usize, gx.fract());
                let (p, q, s, u) = (grid[j * gw + i], grid[j * gw + i + 1], grid[(j + 1) * gw + i], grid[(j + 1) * gw + i + 1]);
                // fine dither so the slow gradients do not band
                let n = ((x.wrapping_mul(73) ^ (y0 + row).wrapping_mul(151)) & 15) as f32 / 16.0;
                let d = &mut line[x * 4..x * 4 + 3];
                for c in 0..3 {
                    let v = (p[c] + (q[c] - p[c]) * tx) * (1.0 - ty) + (s[c] + (u[c] - s[c]) * tx) * ty + n;
                    d[c] = (d[c] as f32 * (1.0 - m) + v * m) as u8;
                }
            }
        });
    }
}
