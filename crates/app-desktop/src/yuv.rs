//! Images NV12 du décodeur : sortie YUYV à pleine taille et aperçu RGBA réduit,
//! sans passer par une copie RGBA 4K.

use crate::frame_proc::{Axes, View};
use core_protocol::Orientation;

pub struct Nv12 {
    pub data: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// Couleurs BT.709 plutôt que BT.601.
    pub bt709: bool,
}

/// Rotation, miroir et vue à appliquer.
#[derive(Clone, Copy)]
pub struct Framing {
    pub orientation: Orientation,
    pub mirror_h: bool,
    pub mirror_v: bool,
    pub view: View,
}

impl Framing {
    pub fn none(orientation: Orientation) -> Self {
        Self { orientation, mirror_h: false, mirror_v: false, view: View::default() }
    }

    fn is_identity(&self) -> bool {
        self.orientation == Orientation::Deg0
            && !self.mirror_h
            && !self.mirror_v
            && self.view.zoom <= 1.001
    }
}

impl Nv12 {
    pub fn size_for(w: usize, h: usize) -> usize {
        w * h * 3 / 2
    }

    pub fn is_valid(&self) -> bool {
        self.w >= 2
            && self.h >= 2
            && self.w % 2 == 0
            && self.h % 2 == 0
            && self.data.len() == Self::size_for(self.w, self.h)
    }

    pub fn turned_size(&self, orientation: Orientation) -> (usize, usize) {
        match orientation {
            Orientation::Deg0 | Orientation::Deg180 => (self.w, self.h),
            Orientation::Deg90 | Orientation::Deg270 => (self.h, self.w),
        }
    }

    fn planes(&self) -> (&[u8], &[u8]) {
        self.data.split_at(self.w * self.h)
    }

    pub fn to_yuyv(&self, framing: Framing) -> Vec<u8> {
        let (out_w, out_h) = self.turned_size(framing.orientation);
        let (luma, chroma) = self.planes();
        let mut out = vec![0u8; out_w * out_h * 2];

        if framing.is_identity() {
            in_bands(&mut out, out_w * 2, |y, line| {
                let l = &luma[y * self.w..][..self.w];
                let c = &chroma[y / 2 * self.w..][..self.w];
                for ((px, l), c) in line.chunks_exact_mut(4).zip(l.chunks_exact(2)).zip(c.chunks_exact(2)) {
                    px.copy_from_slice(&[l[0], c[0], l[1], c[1]]);
                }
            });
            return out;
        }

        let axes = |w, h, step, ow, oh| {
            Axes::new(w, h, step, ow, oh, framing.orientation, framing.mirror_h, framing.mirror_v, framing.view)
        };
        let fine = axes(self.w, self.h, 1, out_w, out_h);
        let coarse = axes(self.w / 2, self.h / 2, 2, out_w / 2, out_h);
        in_bands(&mut out, out_w * 2, |y, line| {
            let (row, chroma_row) = (fine.rows[y], coarse.rows[y]);
            for ((px, l), &c) in line.chunks_exact_mut(4).zip(fine.cols.chunks_exact(2)).zip(&coarse.cols) {
                px[0] = blend(luma, row, l[0], 0);
                px[1] = blend(chroma, chroma_row, c, 0);
                px[2] = blend(luma, row, l[1], 0);
                px[3] = blend(chroma, chroma_row, c, 1);
            }
        });
        out
    }

    /// Image RGBA dont le grand côté ne dépasse pas `max_side`.
    pub fn to_rgba(&self, framing: Framing, max_side: usize) -> (Vec<u8>, usize, usize) {
        let (full_w, full_h) = self.turned_size(framing.orientation);
        let long = full_w.max(full_h);
        let fit = |side: usize| if long > max_side { (side * max_side / long).max(1) } else { side };
        let (out_w, out_h) = (fit(full_w), fit(full_h));
        let (luma, chroma) = self.planes();
        let axes = |w, h, step| {
            Axes::new(w, h, step, out_w, out_h, framing.orientation, framing.mirror_h, framing.mirror_v, framing.view)
        };
        let fine = axes(self.w, self.h, 1);
        let coarse = axes(self.w / 2, self.h / 2, 2);
        // Coefficients sur 1024, pour des valeurs vidéo de 16 à 235
        let (rv, gu, gv, bu) = if self.bt709 { (1836, 218, 546, 2163) } else { (1634, 401, 832, 2066) };

        let mut out = vec![0u8; out_w * out_h * 4];
        in_bands(&mut out, out_w * 4, |y, line| {
            for ((px, &col), &c) in line.chunks_exact_mut(4).zip(&fine.cols).zip(&coarse.cols) {
                let l = (blend(luma, fine.rows[y], col, 0) as i32 - 16) * 1192;
                let u = chroma[coarse.rows[y].0 + c.0] as i32 - 128;
                let v = chroma[coarse.rows[y].0 + c.0 + 1] as i32 - 128;
                let to_u8 = |value: i32| (value >> 10).clamp(0, 255) as u8;
                px.copy_from_slice(&[to_u8(l + rv * v), to_u8(l - gu * u - gv * v), to_u8(l + bu * u), 255]);
            }
        });
        (out, out_w, out_h)
    }
}

#[inline(always)]
fn blend(plane: &[u8], (r0, r1, fy): (usize, usize, u32), (c0, c1, fx): (usize, usize, u32), i: usize) -> u8 {
    let at = |offset: usize| plane[offset + i] as u32;
    let top = at(r0 + c0) * (256 - fx) + at(r0 + c1) * fx;
    let bottom = at(r1 + c0) * (256 - fx) + at(r1 + c1) * fx;
    ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8
}

/// Remplit chaque ligne de `out`, réparties sur quelques fils.
fn in_bands(out: &mut [u8], line_len: usize, fill: impl Fn(usize, &mut [u8]) + Sync) {
    let lines = out.len() / line_len;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4);
    let band = lines.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (i, chunk) in out.chunks_mut(band * line_len).enumerate() {
            let fill = &fill;
            scope.spawn(move || {
                for (j, line) in chunk.chunks_exact_mut(line_len).enumerate() {
                    fill(i * band + j, line);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_proc::process_frame;

    /// Gauche rouge, droite bleue, quart haut gauche plus clair (BT.601).
    fn picture(w: usize, h: usize) -> Nv12 {
        let mut data = vec![0u8; Nv12::size_for(w, h)];
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = if x >= w / 2 { 41 } else if y < h / 2 { 120 } else { 81 };
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                let uv = if x >= w / 4 { [240, 110] } else { [90, 240] };
                data[w * h + y * w + x * 2..][..2].copy_from_slice(&uv);
            }
        }
        Nv12 { data, w, h, bt709: false }
    }

    #[test]
    fn colours_are_right() {
        let (rgba, w, h) = picture(64, 32).to_rgba(Framing::none(Orientation::Deg0), 1280);
        assert_eq!((w, h), (64, 32));
        let at = |x: usize, y: usize| &rgba[(y * w + x) * 4..][..3];
        let near = |got: &[u8], want: [i32; 3]| got.iter().zip(want).all(|(g, w)| (*g as i32 - w).abs() < 4);
        assert!(near(at(5, 28), [255, 0, 0]), "{:?}", at(5, 28));
        assert!(near(at(60, 28), [0, 0, 255]), "{:?}", at(60, 28));
    }

    #[test]
    fn rotations_and_mirrors_match_the_rgba_path() {
        let img = picture(64, 32);
        let (flat, w, h) = img.to_rgba(Framing::none(Orientation::Deg0), 1280);
        for orientation in [Orientation::Deg0, Orientation::Deg90, Orientation::Deg180, Orientation::Deg270] {
            for (mirror_h, mirror_v) in [(false, false), (true, false), (false, true)] {
                let view = View { cx: 0.4, cy: 0.45, zoom: 1.5 };
                let framing = Framing { orientation, mirror_h, mirror_v, view };
                let (a, aw, ah) = img.to_rgba(framing, 1280);
                let (b, bw, bh) = process_frame(&flat, w, h, orientation, mirror_h, mirror_v, view);
                assert_eq!((aw, ah), (bw, bh));
                // Les bords de couleur diffèrent d'un pixel : on compare les coins.
                for (x, y) in [(2, 2), (aw - 3, 2), (2, ah - 3), (aw - 3, ah - 3)] {
                    let (p, q) = (&a[(y * aw + x) * 4..][..3], &b[(y * aw + x) * 4..][..3]);
                    assert!(p.iter().zip(q).all(|(p, q)| p.abs_diff(*q) < 12), "{orientation:?} {p:?} {q:?}");
                }
                let yuyv = img.to_yuyv(framing);
                assert_eq!(yuyv.len(), aw * ah * 2);
                let corner = (yuyv[0], yuyv[1]);
                let red = a[0] > 128;
                assert!(if red { corner.0 > 70 && corner.1 < 110 } else { corner.0 < 50 && corner.1 > 220 }, "{corner:?}");
            }
        }
    }

    #[test]
    fn untouched_images_are_copied_exactly_and_previews_are_reduced() {
        let img = picture(64, 32);
        let yuyv = img.to_yuyv(Framing::none(Orientation::Deg0));
        assert_eq!(&yuyv[..4], &[120, 90, 120, 240]);
        assert_eq!(&yuyv[yuyv.len() - 4..], &[41, 240, 41, 110]);
        let (rgba, w, h) = img.to_rgba(Framing::none(Orientation::Deg90), 16);
        assert_eq!((w, h, rgba.len()), (8, 16, 8 * 16 * 4));
    }
}
