//! Hand-written rasterisers for the shapes the interface draws on every frame: rounded rectangles
//! (solid, gradient, image), soft shadows and round glows. They do the same job as the general vector
//! path but in tight integer loops, split across cores when the area is large, which is what keeps
//! every animation at the display's refresh rate.
use rayon::prelude::*;
use std::sync::OnceLock;
use tiny_skia::Pixmap;

/// Above this many pixels a shape is drawn on several cores.
const PAR_AREA: usize = 48_000;

#[inline(always)]
pub fn sdf_rr(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

#[inline(always)]
fn div255(x: u32) -> u32 {
    let x = x + 128;
    (x + (x >> 8)) >> 8
}

/// Premultiplied source-over of one pixel. `s` is premultiplied 0..=255, `cov` is 0..=255.
#[inline(always)]
fn over(d: &mut [u8], s: [u32; 4], cov: u32) {
    let c = cov + (cov >> 7);
    let sp: [u32; 4] = std::array::from_fn(|k| (s[k] * c + 128) >> 8);
    let inv = 255 - sp[3].min(255);
    for k in 0..4 {
        d[k] = (sp[k] + div255(d[k] as u32 * inv)).min(255) as u8;
    }
}

fn premul(rgb: [f32; 3], a: f32) -> [u32; 4] {
    let a = a.clamp(0.0, 1.0);
    let f = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
    [f(rgb[0]), f(rgb[1]), f(rgb[2]), (a * 255.0 + 0.5) as u32]
}

fn premul_f(rgb: [f32; 3], a: f32) -> [f32; 4] {
    let a = a.clamp(0.0, 1.0);
    [rgb[0].clamp(0.0, 1.0) * a * 255.0, rgb[1].clamp(0.0, 1.0) * a * 255.0, rgb[2].clamp(0.0, 1.0) * a * 255.0, a * 255.0]
}

/// Runs `f(row index, row pixels)` for rows `y0..y1`, on several cores when `big`.
fn rows<F: Fn(usize, &mut [u8]) + Sync>(pix: &mut Pixmap, y0: usize, y1: usize, big: bool, f: F) {
    let stride = pix.width() as usize * 4;
    if y1 <= y0 || stride == 0 {
        return;
    }
    let data = &mut pix.data_mut()[y0 * stride..y1 * stride];
    if big {
        data.par_chunks_mut(stride).enumerate().for_each(|(j, line)| f(y0 + j, line));
    } else {
        for (j, line) in data.chunks_mut(stride).enumerate() {
            f(y0 + j, line);
        }
    }
}

/// Walks a rounded rectangle row by row: `row(y, first x, coverage per pixel, the pixels)`.
/// Coverage comes from the exact distance to the outline, so edges are anti-aliased at any size.
pub fn raster_rr<F>(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, row: F)
where
    F: Fn(usize, usize, &[u8], &mut [u8]) + Sync,
{
    if !(w > 0.0 && h > 0.0) || !x.is_finite() || !y.is_finite() {
        return;
    }
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let bx0 = (x.floor() as i32).clamp(0, pw);
    let bx1 = ((x + w).ceil() as i32).clamp(0, pw);
    let by0 = (y.floor() as i32).clamp(0, ph);
    let by1 = ((y + h).ceil() as i32).clamp(0, ph);
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let (hw, hh) = (w * 0.5, h * 0.5);
    let (cx, cy) = (x + hw, y + hh);
    // columns that are certainly fully covered: on rows clear of the corners, and on corner rows
    let full_a = ((x + 1.0).ceil() as i32).clamp(bx0, bx1);
    let full_b = ((x + w - 1.0).floor() as i32).clamp(full_a, bx1);
    let cor_a = ((x + r + 1.0).ceil() as i32).clamp(bx0, bx1);
    let cor_b = ((x + w - r - 1.0).floor() as i32).clamp(cor_a, bx1);
    let n = (bx1 - bx0) as usize;
    let big = n * (by1 - by0) as usize > PAR_AREA;
    rows(pix, by0 as usize, by1 as usize, big, |py, line| {
        let mut stack = [0u8; 512];
        let mut heap;
        let cov: &mut [u8] = if n <= 512 {
            &mut stack[..n]
        } else {
            heap = vec![0u8; n];
            &mut heap[..]
        };
        let fy = py as f32 + 0.5;
        let (a, b) = if fy >= y + r && fy <= y + h - r {
            (full_a, full_b)
        } else if fy >= y + 1.0 && fy <= y + h - 1.0 {
            (cor_a, cor_b)
        } else {
            (bx0, bx0)
        };
        let edge = |px: i32| ((0.5 - sdf_rr(px as f32 + 0.5, fy, cx, cy, hw, hh, r)).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        for px in bx0..a {
            cov[(px - bx0) as usize] = edge(px);
        }
        cov[(a - bx0) as usize..(b - bx0) as usize].fill(255);
        for px in b..bx1 {
            cov[(px - bx0) as usize] = edge(px);
        }
        row(py, bx0 as usize, cov, &mut line[bx0 as usize * 4..bx1 as usize * 4]);
    });
}

#[inline(always)]
fn solid_row(s: [u32; 4], cov: &[u8], px: &mut [u8]) {
    let inv = 255 - s[3].min(255);
    for (d, &c) in px.chunks_exact_mut(4).zip(cov) {
        if c == 255 {
            for k in 0..4 {
                d[k] = (s[k] + div255(d[k] as u32 * inv)).min(255) as u8;
            }
        } else if c != 0 {
            over(d, s, c as u32);
        }
    }
}

pub fn fill_rr(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [f32; 3], a: f32) {
    let s = premul(rgb, a);
    raster_rr(pix, x, y, w, h, r, |_, _, cov, px| solid_row(s, cov, px));
}

/// Top-to-bottom gradient between two colours with their own opacity.
pub fn vgrad_rr(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, top: ([f32; 3], f32), bot: ([f32; 3], f32)) {
    let (c0, c1) = (premul_f(top.0, top.1), premul_f(bot.0, bot.1));
    raster_rr(pix, x, y, w, h, r, |py, _, cov, px| {
        let t = ((py as f32 + 0.5 - y) / h).clamp(0.0, 1.0);
        let s: [u32; 4] = std::array::from_fn(|k| (c0[k] + (c1[k] - c0[k]) * t + 0.5) as u32);
        solid_row(s, cov, px);
    });
}

/// Corner-to-corner gradient (top-left to bottom-right) between two colours with their own opacity.
pub fn dgrad_rr(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c0: ([f32; 3], f32), c1: ([f32; 3], f32)) {
    let (s0, s1) = (premul_f(c0.0, c0.1), premul_f(c1.0, c1.1));
    let len2 = (w * w + h * h).max(1e-3);
    let dt = w / len2;
    const ONE: f32 = 65536.0;
    // colours advance by a fixed step per pixel, in 16.16 fixed point
    let step: [i32; 4] = std::array::from_fn(|k| ((s1[k] - s0[k]) * dt * ONE) as i32);
    raster_rr(pix, x, y, w, h, r, |py, x0, cov, px| {
        let t = ((x0 as f32 + 0.5 - x) * w + (py as f32 + 0.5 - y) * h) / len2;
        let mut v: [i32; 4] = std::array::from_fn(|k| ((s0[k] + (s1[k] - s0[k]) * t) * ONE) as i32 + 32768);
        for (d, &c) in px.chunks_exact_mut(4).zip(cov) {
            if c != 0 {
                let s: [u32; 4] = std::array::from_fn(|k| (v[k].clamp(0, 255 << 16) >> 16) as u32);
                if c == 255 {
                    let inv = 255 - s[3];
                    for k in 0..4 {
                        d[k] = (s[k] + div255(d[k] as u32 * inv)).min(255) as u8;
                    }
                } else {
                    over(d, s, c as u32);
                }
            }
            for k in 0..4 {
                v[k] = v[k].wrapping_add(step[k]);
            }
        }
    });
}

/// An image scaled to (w,h) and clipped to a rounded rectangle. `art` is premultiplied RGBA.
pub fn draw_art(pix: &mut Pixmap, art: &Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, alpha: f32) {
    let (aw, ah) = (art.width() as usize, art.height() as usize);
    if aw == 0 || ah == 0 {
        return;
    }
    let src = art.data();
    let (ix, iy) = (aw as f32 / w, ah as f32 / h);
    let (umax, vmax) = (((aw - 1) as i64) << 16, ((ah - 1) as i64) << 16);
    let al = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let ustep = (ix * 65536.0) as i64;
    raster_rr(pix, x, y, w, h, r, |py, x0, cov, px| {
        let v = ((((py as f32 + 0.5 - y) * iy - 0.5) * 65536.0) as i64).clamp(0, vmax);
        let (y0, fy) = ((v >> 16) as usize, ((v >> 8) & 255) as u32);
        let y1 = (y0 + 1).min(ah - 1);
        let (r0, r1) = (&src[y0 * aw * 4..(y0 + 1) * aw * 4], &src[y1 * aw * 4..(y1 + 1) * aw * 4]);
        let mut u = (((x0 as f32 + 0.5 - x) * ix - 0.5) * 65536.0) as i64;
        for (d, &c) in px.chunks_exact_mut(4).zip(cov) {
            if c != 0 {
                let uc = u.clamp(0, umax);
                let (xa, fx) = ((uc >> 16) as usize, ((uc >> 8) & 255) as u32);
                let xb = (xa + 1).min(aw - 1);
                let (a0, b0, a1, b1) = (&r0[xa * 4..xa * 4 + 4], &r0[xb * 4..xb * 4 + 4], &r1[xa * 4..xa * 4 + 4], &r1[xb * 4..xb * 4 + 4]);
                let s: [u32; 4] = std::array::from_fn(|k| {
                    let t = a0[k] as u32 * (256 - fx) + b0[k] as u32 * fx;
                    let b = a1[k] as u32 * (256 - fx) + b1[k] as u32 * fx;
                    (t * (256 - fy) + b * fy + 32768) >> 16
                });
                if c == 255 && al == 255 && s[3] == 255 {
                    d[0] = s[0] as u8;
                    d[1] = s[1] as u8;
                    d[2] = s[2] as u8;
                    d[3] = 255;
                } else {
                    over(d, s, (c as u32 * al + 127) / 255);
                }
            }
            u += ustep;
        }
    });
}

/// Soft round glow: full strength in the middle, 40% halfway out, nothing at the edge.
pub fn glow(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, rgb: [f32; 3], a: f32) {
    if !(r > 1.0) || !cx.is_finite() || !cy.is_finite() {
        return;
    }
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let bx0 = ((cx - r).floor() as i32).clamp(0, pw);
    let bx1 = ((cx + r).ceil() as i32).clamp(0, pw);
    let by0 = ((cy - r).floor() as i32).clamp(0, ph);
    let by1 = ((cy + r).ceil() as i32).clamp(0, ph);
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    // strength by squared distance, so the pixel loop needs no square root
    const N: usize = 1024;
    let a = a.clamp(0.0, 1.0);
    let mut lut = [0u32; N + 1];
    for (i, l) in lut.iter_mut().enumerate().take(N) {
        let t = (i as f32 / N as f32).sqrt();
        let v = if t < 0.5 { 1.0 - 1.2 * t } else { 0.8 * (1.0 - t) };
        *l = (v * a * 65536.0) as u32;
    }
    let col = [(rgb[0].clamp(0.0, 1.0) * 255.0) as u32, (rgb[1].clamp(0.0, 1.0) * 255.0) as u32, (rgb[2].clamp(0.0, 1.0) * 255.0) as u32];
    let inv = N as f32 / (r * r);
    let big = ((bx1 - bx0) * (by1 - by0)) as usize > PAR_AREA;
    rows(pix, by0 as usize, by1 as usize, big, |py, line| {
        let dy = py as f32 + 0.5 - cy;
        let dy2 = dy * dy;
        for (i, d) in line[bx0 as usize * 4..bx1 as usize * 4].chunks_exact_mut(4).enumerate() {
            let dx = (bx0 + i as i32) as f32 + 0.5 - cx;
            let q = (dx * dx + dy2) * inv;
            if q < N as f32 {
                let al = lut[q as usize];
                if al != 0 {
                    let na = 65536 - al;
                    for k in 0..3 {
                        d[k] = ((col[k] * al + d[k] as u32 * na + 32768) >> 16) as u8;
                    }
                    d[3] = ((255 * al + d[3] as u32 * na + 32768) >> 16) as u8;
                }
            }
        }
    });
}

/// How dark a soft shadow is at a distance from its shape (0 = at the outline, 1 = a full blur away).
fn shadow_profile() -> &'static [f32; 257] {
    static P: OnceLock<[f32; 257]> = OnceLock::new();
    P.get_or_init(|| {
        // the falloff of eighteen thin stacked layers, each a little larger and fainter than the last
        let n = 18;
        let mut out = [0f32; 257];
        for (j, o) in out.iter_mut().enumerate() {
            let u = j as f32 / 256.0;
            let mut keep = 1.0f32;
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32;
                if (1.0 - t).powf(1.5) >= u {
                    keep *= 1.0 - 0.085 * (0.55 + 0.45 * t);
                }
            }
            *o = 1.0 - keep;
        }
        out[256] = 0.0;
        out
    })
}

/// Soft drop shadow of a rounded rectangle, computed directly from the distance to its outline.
/// `hole` is an opaque shape (x, y, w, h, radius) that will be drawn on top: pixels under it are skipped.
pub fn shadow_rr(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, dy: f32, a: f32, hole: Option<[f32; 5]>) {
    if a <= 0.003 || w < 2.0 || h < 2.0 || !(blur > 0.5) || !x.is_finite() || !y.is_finite() {
        return;
    }
    let y = y + dy;
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let bx0 = ((x - blur).floor() as i32).clamp(0, pw);
    let bx1 = ((x + w + blur).ceil() as i32).clamp(0, pw);
    let by0 = ((y - blur).floor() as i32).clamp(0, ph);
    let by1 = ((y + h + blur).ceil() as i32).clamp(0, ph);
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let (hw, hh) = (w * 0.5, h * 0.5);
    let (cx, cy) = (x + hw, y + hh);
    let prof = shadow_profile();
    let a = a.clamp(0.0, 1.0);
    let lut: [u32; 257] = std::array::from_fn(|i| 256 - (prof[i] * a * 256.0) as u32);
    let core = lut[0];
    let scale = 256.0 / blur;
    let big = ((bx1 - bx0) * (by1 - by0)) as usize > PAR_AREA;
    rows(pix, by0 as usize, by1 as usize, big, |py, line| {
        let fy = py as f32 + 0.5;
        // the stretch of this row that lies inside the shape: constant darkness, no distance needed
        let (ia, ib) = if fy >= y + r && fy <= y + h - r {
            (x.ceil() as i32, (x + w).floor() as i32)
        } else if fy >= y && fy <= y + h {
            ((x + r).ceil() as i32, (x + w - r).floor() as i32)
        } else {
            (bx0, bx0)
        };
        let (ia, ib) = (ia.clamp(bx0, bx1), ib.clamp(bx0, bx1).max(ia.clamp(bx0, bx1)));
        // the stretch hidden under whatever is drawn on top
        let (ha, hb) = match hole {
            Some([ox, oy, ow, oh, or]) => {
                let or = or.min(ow * 0.5).min(oh * 0.5).max(0.0);
                if fy >= oy + or && fy <= oy + oh - or {
                    ((ox + 1.0).ceil() as i32, (ox + ow - 1.0).floor() as i32)
                } else if fy >= oy + 1.0 && fy <= oy + oh - 1.0 {
                    ((ox + or + 1.0).ceil() as i32, (ox + ow - or - 1.0).floor() as i32)
                } else {
                    (0, 0)
                }
            }
            None => (0, 0),
        };
        let ay = (fy - cy).abs();
        let mut px = bx0;
        while px < bx1 {
            if px >= ha && px < hb {
                px = hb;
                continue;
            }
            let m = if px >= ia && px < ib {
                core
            } else {
                // beside a straight edge the distance is a plain difference; only corners need the full formula
                let ax = (px as f32 + 0.5 - cx).abs();
                let d = if ay <= hh - r {
                    ax - hw
                } else if ax <= hw - r {
                    ay - hh
                } else {
                    sdf_rr(px as f32 + 0.5, fy, cx, cy, hw, hh, r)
                };
                if d >= blur {
                    px += 1;
                    continue;
                }
                lut[((d.max(0.0) * scale) as usize).min(256)]
            };
            let o = px as usize * 4;
            line[o] = ((line[o] as u32 * m) >> 8) as u8;
            line[o + 1] = ((line[o + 1] as u32 * m) >> 8) as u8;
            line[o + 2] = ((line[o + 2] as u32 * m) >> 8) as u8;
            px += 1;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_fill_covers_the_inside_and_leaves_the_outside() {
        let mut p = Pixmap::new(40, 40).unwrap();
        fill_rr(&mut p, 10.0, 10.0, 20.0, 20.0, 6.0, [1.0, 0.0, 0.0], 1.0);
        let at = |x: usize, y: usize| p.data()[(y * 40 + x) * 4..(y * 40 + x) * 4 + 4].to_vec();
        assert_eq!(at(20, 20), vec![255, 0, 0, 255]);
        assert_eq!(at(5, 5), vec![0, 0, 0, 0]);
        // the very corner of the bounding box is outside the rounded corner
        assert_eq!(at(10, 10)[3], 0);
    }

    #[test]
    fn art_draws_its_own_colours() {
        let mut art = Pixmap::new(8, 8).unwrap();
        art.fill(tiny_skia::Color::from_rgba8(10, 200, 30, 255));
        let mut p = Pixmap::new(64, 64).unwrap();
        draw_art(&mut p, &art, 8.0, 8.0, 48.0, 48.0, 8.0, 1.0);
        assert_eq!(&p.data()[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4], &[10, 200, 30, 255]);
    }

    #[test]
    fn shadow_is_darkest_under_the_shape_and_gone_a_blur_away() {
        let mut p = Pixmap::new(100, 100).unwrap();
        p.fill(tiny_skia::Color::WHITE);
        shadow_rr(&mut p, 40.0, 40.0, 20.0, 20.0, 4.0, 10.0, 0.0, 1.0, None);
        let v = |x: usize, y: usize| p.data()[(y * 100 + x) * 4];
        assert!(v(50, 50) < v(36, 50) && v(36, 50) < 255);
        assert_eq!(v(20, 50), 255);
    }
}
