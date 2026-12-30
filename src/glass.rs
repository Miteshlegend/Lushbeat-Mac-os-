//! "Liquid glass" compositor (CPU).
//!
//! For each panel we: blur + saturate whatever is behind it, bend the backdrop near the
//! rim with a lens displacement (with a little chromatic aberration), add a tint, a lit
//! specular rim, an inner glow and a soft shadow. Everything is analytic per pixel from a
//! rounded-rectangle signed distance field, so panels can animate (move, resize, morph)
//! every frame at no extra cost.
use crate::anim::*;
use rayon::prelude::*;
use tiny_skia::Pixmap;

#[derive(Clone, Copy)]
pub struct Glass {
    pub radius: f32,
    pub bezel: f32,
    pub refraction: f32,
    pub blur: usize,
    pub tint: [f32; 3],
    pub tint_a: f32,
    pub sat: f32,
    pub shadow: f32,
    pub highlight: f32,
    pub opacity: f32,
}

impl Glass {
    pub fn new(radius: f32) -> Self {
        Self {
            radius,
            bezel: 16.0,
            refraction: 8.0,
            blur: 6,
            tint: [0.030, 0.034, 0.058],
            tint_a: 0.50,
            sat: 1.18,
            shadow: 0.55,
            highlight: 0.62,
            opacity: 1.0,
        }
    }
}

#[inline]
fn sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn box_blur(buf: &mut Vec<[f32; 3]>, w: usize, h: usize, r: usize) {
    if r == 0 || w < 2 || h < 2 {
        return;
    }
    // horizontal (rows in parallel)
    buf.par_chunks_mut(w).for_each(|row| {
        let mut pre = vec![[0f32; 3]; w + 1];
        for i in 0..w {
            for k in 0..3 {
                pre[i + 1][k] = pre[i][k] + row[i][k];
            }
        }
        for i in 0..w {
            let lo = i.saturating_sub(r);
            let hi = (i + r).min(w - 1);
            let n = (hi - lo + 1) as f32;
            for k in 0..3 {
                row[i][k] = (pre[hi + 1][k] - pre[lo][k]) / n;
            }
        }
    });
    // vertical (columns, sequential but cache-friendly enough at low resolution)
    let mut pre = vec![[0f32; 3]; h + 1];
    for x in 0..w {
        for y in 0..h {
            for k in 0..3 {
                pre[y + 1][k] = pre[y][k] + buf[y * w + x][k];
            }
        }
        for y in 0..h {
            let lo = y.saturating_sub(r);
            let hi = (y + r).min(h - 1);
            let n = (hi - lo + 1) as f32;
            for k in 0..3 {
                buf[y * w + x][k] = (pre[hi + 1][k] - pre[lo][k]) / n;
            }
        }
    }
}

/// Draw one glass panel. `scene` is a snapshot of everything that is *behind* the panel.
pub fn draw(dst: &mut Pixmap, scene: &Pixmap, x: f32, y: f32, w: f32, h: f32, g: &Glass) {
    if w < 2.0 || h < 2.0 || g.opacity <= 0.003 {
        return;
    }
    let (iw, ih) = (dst.width() as i32, dst.height() as i32);
    let r = g.radius.min(w * 0.5).min(h * 0.5);
    let (hw, hh) = (w * 0.5, h * 0.5);
    let (cx, cy) = (x + hw, y + hh);
    let shadow_dy = 12.0;
    let sigma = 20.0;

    let bx0 = ((x - 56.0).floor() as i32).clamp(0, iw);
    let bx1 = ((x + w + 56.0).ceil() as i32).clamp(0, iw);
    let by0 = ((y - 56.0).floor() as i32).clamp(0, ih);
    let by1 = ((y + h + 72.0).ceil() as i32).clamp(0, ih);
    let rx0 = (x.floor() as i32).clamp(0, iw);
    let rx1 = ((x + w).ceil() as i32).clamp(0, iw);
    let ry0 = (y.floor() as i32).clamp(0, ih);
    let ry1 = ((y + h).ceil() as i32).clamp(0, ih);
    if rx1 <= rx0 || ry1 <= ry0 {
        // fully off-screen: only a shadow could show, skip
        return;
    }

    // ---- 1. blurred backdrop at half resolution ----
    let ds = 2usize;
    let lw = ((rx1 - rx0) as usize + ds - 1) / ds;
    let lh = ((ry1 - ry0) as usize + ds - 1) / ds;
    let src = scene.data();
    let mut buf = vec![[0f32; 3]; lw * lh];
    buf.par_chunks_mut(lw).enumerate().for_each(|(ly, row)| {
        for lx in 0..lw {
            let mut acc = [0f32; 3];
            let mut n = 0.0;
            for dy in 0..ds {
                for dx in 0..ds {
                    let sx = (rx0 + (lx * ds + dx) as i32).min(rx1 - 1);
                    let sy = (ry0 + (ly * ds + dy) as i32).min(ry1 - 1);
                    let i = ((sy * iw + sx) * 4) as usize;
                    acc[0] += src[i] as f32;
                    acc[1] += src[i + 1] as f32;
                    acc[2] += src[i + 2] as f32;
                    n += 1.0;
                }
            }
            row[lx] = [acc[0] / n / 255.0, acc[1] / n / 255.0, acc[2] / n / 255.0];
        }
    });
    box_blur(&mut buf, lw, lh, g.blur);
    box_blur(&mut buf, lw, lh, (g.blur / 2).max(1));

    let (rx0f, ry0f, dsf) = (rx0 as f32, ry0 as f32, ds as f32);
    let sample = |sx: f32, sy: f32| -> [f32; 3] {
        let u = ((sx - rx0f) / dsf - 0.5).clamp(0.0, (lw - 1) as f32);
        let v = ((sy - ry0f) / dsf - 0.5).clamp(0.0, (lh - 1) as f32);
        let (x0, y0) = (u.floor() as usize, v.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(lw - 1), (y0 + 1).min(lh - 1));
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let mut o = [0f32; 3];
        for k in 0..3 {
            let a = buf[y0 * lw + x0][k] * (1.0 - fx) + buf[y0 * lw + x1][k] * fx;
            let b = buf[y1 * lw + x0][k] * (1.0 - fx) + buf[y1 * lw + x1][k] * fx;
            o[k] = a * (1.0 - fy) + b * fy;
        }
        o
    };

    // ---- 2. shade every pixel from the SDF ----
    let stride = iw as usize * 4;
    let l = (-0.62f32, -0.78f32);
    let g = *g;
    dst.data_mut().par_chunks_mut(stride).enumerate().for_each(|(py, row)| {
        let py = py as i32;
        if py < by0 || py >= by1 {
            return;
        }
        let fy = py as f32 + 0.5;
        for px in bx0..bx1 {
            let fx = px as f32 + 0.5;
            let o = (px * 4) as usize;
            let d = sdf(fx, fy, cx, cy, hw, hh, r);
            if d > 0.5 {
                let dsh = sdf(fx, fy - shadow_dy, cx, cy, hw, hh, r);
                if dsh > sigma * 2.4 {
                    continue;
                }
                let a = g.shadow * g.opacity * (1.0 - smoothstep(-sigma * 0.5, sigma * 2.4, dsh));
                if a > 0.002 {
                    for k in 0..3 {
                        row[o + k] = (row[o + k] as f32 * (1.0 - a)) as u8;
                    }
                }
                continue;
            }
            let e = -d;
            let cov = clamp01(0.5 - d);
            let t = clamp01(1.0 - e / g.bezel);
            let lens = t * t;

            let (mut nx, mut ny) = (0.0f32, 0.0f32);
            if e < g.bezel {
                let gx = sdf(fx + 1.0, fy, cx, cy, hw, hh, r) - sdf(fx - 1.0, fy, cx, cy, hw, hh, r);
                let gy = sdf(fx, fy + 1.0, cx, cy, hw, hh, r) - sdf(fx, fy - 1.0, cx, cy, hw, hh, r);
                let len = (gx * gx + gy * gy).sqrt().max(1e-4);
                nx = gx / len;
                ny = gy / len;
            }

            let mut c = if lens > 0.002 {
                let disp = g.refraction * lens;
                let a = sample(fx - nx * disp, fy - ny * disp);
                let b = sample(fx - nx * disp * 1.06, fy - ny * disp * 1.06);
                let cc = sample(fx - nx * disp * 1.13, fy - ny * disp * 1.13);
                [a[0], b[1], cc[2]]
            } else {
                sample(fx, fy)
            };

            let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            for k in 0..3 {
                c[k] = lum + (c[k] - lum) * g.sat;
                c[k] = c[k] * (1.0 - g.tint_a) + g.tint[k] * g.tint_a;
            }
            // soft top-down sheen
            let ty = ((fy - y) / h).clamp(0.0, 1.0);
            let sheen = 0.030 * (1.0 - ty).powf(1.6);
            for k in 0..3 {
                c[k] += sheen;
            }
            if e < g.bezel {
                let ndl = nx * l.0 + ny * l.1;
                // hairline rim: bright where it faces the light, a faint line elsewhere
                let band = (-e / 0.85).exp();
                let rim = band * (0.14 + 0.86 * ndl.max(0.0)) + band * 0.10 * (-ndl).max(0.0);
                let glow = (-e / (g.bezel * 0.5)).exp() * 0.045 * (ndl + 0.4).max(0.0);
                let add = (rim * 0.75 + glow) * g.highlight;
                for k in 0..3 {
                    c[k] += add;
                }
            }
            let a = cov * g.opacity;
            for k in 0..3 {
                let v = c[k].clamp(0.0, 1.0) * 255.0;
                row[o + k] = (row[o + k] as f32 * (1.0 - a) + v * a) as u8;
            }
        }
    });
}

/// The backdrop of a region averaged down 4x, blurred, saturated and tinted. Colours are 0..=255.
fn frost_small(src: &[u8], stride: usize, rx0: usize, ry0: usize, rx1: usize, ry1: usize, g: &Glass) -> (Vec<[f32; 3]>, usize, usize) {
    const DS: usize = 4;
    let (rw, rh) = (rx1 - rx0, ry1 - ry0);
    let (lw, lh) = ((rw + DS - 1) / DS, (rh + DS - 1) / DS);
    let mut buf = vec![[0f32; 3]; lw * lh];
    buf.par_chunks_mut(lw).enumerate().for_each(|(ly, row)| {
        for (lx, out) in row.iter_mut().enumerate() {
            let mut acc = [0u32; 3];
            for dy in 0..DS {
                let sy = (ry0 + ly * DS + dy).min(ry1 - 1);
                for dx in 0..DS {
                    let sx = (rx0 + lx * DS + dx).min(rx1 - 1);
                    let i = sy * stride + sx * 4;
                    acc[0] += src[i] as u32;
                    acc[1] += src[i + 1] as u32;
                    acc[2] += src[i + 2] as u32;
                }
            }
            let n = (DS * DS) as f32 * 255.0;
            *out = [acc[0] as f32 / n, acc[1] as f32 / n, acc[2] as f32 / n];
        }
    });
    let r_small = ((g.blur as f32 * 2.0 / DS as f32).round() as usize).max(1);
    box_blur(&mut buf, lw, lh, r_small);
    box_blur(&mut buf, lw, lh, r_small);
    for c in buf.iter_mut() {
        let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        for k in 0..3 {
            let v = lum + (c[k] - lum) * g.sat;
            c[k] = (v * (1.0 - g.tint_a) + g.tint[k] * g.tint_a).clamp(0.0, 1.0) * 255.0;
        }
    }
    (buf, lw, lh)
}

/// For every full-size column: the two small columns it sits between and how far along it is.
fn column_taps(rw: usize, lw: usize) -> Vec<(u32, u32, f32)> {
    (0..rw)
        .map(|i| {
            let u = ((i as f32 + 0.5) / 4.0 - 0.5).clamp(0.0, (lw - 1) as f32);
            let x0 = u as usize;
            (x0 as u32, (x0 + 1).min(lw - 1) as u32, u - x0 as f32)
        })
        .collect()
}

/// Blends the two small rows around full-size row `j` into `out`, so each pixel then needs one more blend.
#[inline]
fn blend_rows(buf: &[[f32; 3]], lw: usize, lh: usize, j: usize, out: &mut [[f32; 3]]) {
    let v = ((j as f32 + 0.5) / 4.0 - 0.5).clamp(0.0, (lh - 1) as f32);
    let y0 = v as usize;
    let y1 = (y0 + 1).min(lh - 1);
    let ty = v - y0 as f32;
    let (a, b) = (&buf[y0 * lw..(y0 + 1) * lw], &buf[y1 * lw..(y1 + 1) * lw]);
    for ((o, p), q) in out.iter_mut().zip(a).zip(b) {
        for k in 0..3 {
            o[k] = p[k] + (q[k] - p[k]) * ty;
        }
    }
}

/// Cheap "frosted" panel: the backdrop is averaged down 4x, blurred, saturated and tinted at that tiny
/// size, then painted into the rounded rect as a scaled pattern. Costs a fraction of `draw` and its
/// cost does not grow with the blur radius. No refraction; the look comes from the hairline rim.
pub fn draw_fast(dst: &mut Pixmap, scene: &Pixmap, x: f32, y: f32, w: f32, h: f32, g: &Glass) {
    use crate::draw::rim_rr;
    if w < 2.0 || h < 2.0 || g.opacity <= 0.003 {
        return;
    }
    let (iw, ih) = (scene.width() as i32, scene.height() as i32);
    let rx0 = (x.floor() as i32).clamp(0, iw) as usize;
    let ry0 = (y.floor() as i32).clamp(0, ih) as usize;
    let rx1 = ((x + w).ceil() as i32).clamp(0, iw) as usize;
    let ry1 = ((y + h).ceil() as i32).clamp(0, ih) as usize;
    if rx1 <= rx0 || ry1 <= ry0 {
        return;
    }
    let (rw, rh) = (rx1 - rx0, ry1 - ry0);
    let stride = iw as usize * 4;
    let (buf, lw, lh) = frost_small(scene.data(), stride, rx0, ry0, rx1, ry1, g);
    let taps = column_taps(rw, lw);
    // upscale, round the corners and add the top highlight in one multi-core pass
    let rad = g.radius.min(w * 0.5).min(h * 0.5);
    let (hw, hh) = (w * 0.5, h * 0.5);
    let (cx, cy) = (x + hw, y + hh);
    let op = g.opacity.clamp(0.0, 1.0);
    let top = 0.045 * g.opacity * g.highlight.min(1.0);
    dst.data_mut()[ry0 * stride..ry1 * stride].par_chunks_mut(stride).enumerate().for_each_init(
        || vec![[0f32; 3]; lw],
        |lo, (j, row)| {
            blend_rows(&buf, lw, lh, j, lo);
            let py = (ry0 + j) as f32 + 0.5;
            let hi = (top * (1.0 - (py - y) / h)).clamp(0.0, 1.0);
            let inner_row = py > y + rad && py < y + h - rad;
            for (i, &(x0, x1, tx)) in taps.iter().enumerate() {
                let at = (rx0 + i) * 4;
                let px = (rx0 + i) as f32 + 0.5;
                let inside = inner_row && px > x + 1.0 && px < x + w - 1.0;
                let a = if inside { op } else { (0.5 - sdf(px, py, cx, cy, hw, hh, rad)).clamp(0.0, 1.0) * op };
                if a <= 0.0 {
                    continue;
                }
                let (p, q) = (lo[x0 as usize], lo[x1 as usize]);
                if a >= 1.0 {
                    for k in 0..3 {
                        let c = p[k] + (q[k] - p[k]) * tx;
                        row[at + k] = (c + (255.0 - c) * hi + 0.5) as u8;
                    }
                } else {
                    for k in 0..3 {
                        let c = p[k] + (q[k] - p[k]) * tx;
                        let c = c + (255.0 - c) * hi;
                        row[at + k] = (row[at + k] as f32 * (1.0 - a) + c * a + 0.5) as u8;
                    }
                }
            }
        },
    );
    rim_rr(dst, x, y, w, h, rad, 1.0, g.opacity * (g.highlight / 0.62).min(1.4));
}

/// The whole picture frosted once, at full size. While a panel grows or shrinks over a picture that does
/// not change, each frame then only has to copy the part of this that the panel covers.
pub fn frost_full(src: &[u8], w: usize, h: usize, g: &Glass) -> Vec<u8> {
    let stride = w * 4;
    let (buf, lw, lh) = frost_small(src, stride, 0, 0, w, h, g);
    let taps = column_taps(w, lw);
    let mut out = vec![255u8; src.len()];
    out.par_chunks_mut(stride).enumerate().for_each_init(
        || vec![[0f32; 3]; lw],
        |lo, (j, row)| {
            blend_rows(&buf, lw, lh, j, lo);
            for (d, &(x0, x1, tx)) in row.chunks_exact_mut(4).zip(&taps) {
                let (p, q) = (lo[x0 as usize], lo[x1 as usize]);
                for k in 0..3 {
                    d[k] = (p[k] + (q[k] - p[k]) * tx + 0.5) as u8;
                }
            }
        },
    );
    out
}

/// Paints a glass panel from a picture frosted earlier with `frost_full`.
pub fn draw_frosted(dst: &mut Pixmap, frost: &[u8], x: f32, y: f32, w: f32, h: f32, g: &Glass) {
    use crate::draw::rim_rr;
    if w < 2.0 || h < 2.0 || frost.len() != dst.data().len() {
        return;
    }
    let (iw, ih) = (dst.width() as i32, dst.height() as i32);
    let rx0 = (x.floor() as i32).clamp(0, iw) as usize;
    let ry0 = (y.floor() as i32).clamp(0, ih) as usize;
    let rx1 = ((x + w).ceil() as i32).clamp(0, iw) as usize;
    let ry1 = ((y + h).ceil() as i32).clamp(0, ih) as usize;
    if rx1 <= rx0 || ry1 <= ry0 {
        return;
    }
    let stride = iw as usize * 4;
    let rad = g.radius.min(w * 0.5).min(h * 0.5);
    let (hw, hh) = (w * 0.5, h * 0.5);
    let (cx, cy) = (x + hw, y + hh);
    let top = 0.045 * g.highlight.min(1.0);
    // columns that are certainly inside on rows clear of the corners
    let ia = ((x + 1.0).ceil() as usize).clamp(rx0, rx1);
    let ib = ((x + w - 1.0).floor().max(0.0) as usize).clamp(ia, rx1);
    dst.data_mut()[ry0 * stride..ry1 * stride].par_chunks_mut(stride).zip(frost[ry0 * stride..ry1 * stride].par_chunks(stride)).enumerate().for_each(|(j, (row, fr))| {
        let py = (ry0 + j) as f32 + 0.5;
        let hi = ((top * (1.0 - (py - y) / h)).clamp(0.0, 1.0) * 256.0) as u32;
        let lit = |f: u8| (f as u32 + (((255 - f as u32) * hi) >> 8)) as u8;
        let (a, b) = if py > y + rad && py < y + h - rad { (ia, ib) } else { (rx0, rx0) };
        let edge = |from: usize, to: usize, row: &mut [u8]| {
            for i in from..to {
                let cov = (0.5 - sdf(i as f32 + 0.5, py, cx, cy, hw, hh, rad)).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let c = (cov * 256.0) as u32;
                for k in 0..3 {
                    let o = i * 4 + k;
                    row[o] = ((row[o] as u32 * (256 - c) + lit(fr[o]) as u32 * c) >> 8) as u8;
                }
            }
        };
        edge(rx0, a, row);
        for (d, f) in row[a * 4..b * 4].chunks_exact_mut(4).zip(fr[a * 4..b * 4].chunks_exact(4)) {
            d[0] = lit(f[0]);
            d[1] = lit(f[1]);
            d[2] = lit(f[2]);
        }
        edge(b, rx1, row);
    });
    rim_rr(dst, x, y, w, h, rad, 1.0, (g.highlight / 0.62).min(1.4));
}
