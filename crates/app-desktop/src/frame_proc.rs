use core_protocol::Orientation;

/// Partie de l'image à afficher, dans le repère redressé (après rotation, avant miroir).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub cx: f32,
    pub cy: f32,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { cx: 0.5, cy: 0.5, zoom: 1.0 }
    }
}

impl View {
    /// Coin haut gauche et étendue de la vue, sans jamais sortir de l'image.
    fn window(&self) -> (f32, f32, f32) {
        let extent = 1.0 / self.zoom.clamp(1.0, 8.0);
        let half = 0.5 * extent;
        (
            self.cx.clamp(half, 1.0 - half) - half,
            self.cy.clamp(half, 1.0 - half) - half,
            extent,
        )
    }

    /// Position dans l'image affichée d'un point du repère redressé.
    pub fn to_output(self, x: f32, y: f32, mirror_h: bool, mirror_v: bool) -> (f32, f32) {
        let (x0, y0, extent) = self.window();
        let (u, v) = ((x - x0) / extent, (y - y0) / extent);
        (if mirror_h { 1.0 - u } else { u }, if mirror_v { 1.0 - v } else { v })
    }
}

/// Position dans l'image d'origine d'un point du repère redressé.
pub fn upright_to_source(u: f32, v: f32, orientation: Orientation) -> (f32, f32) {
    match orientation {
        Orientation::Deg0 => (u, v),
        Orientation::Deg90 => (v, 1.0 - u),
        Orientation::Deg180 => (1.0 - u, 1.0 - v),
        Orientation::Deg270 => (1.0 - v, u),
    }
}

/// Les deux pixels voisins (décalages en octets) et le poids du second, sur 256.
pub type Tap = (usize, usize, u32);

/// Prépare l'échantillonnage d'un axe. `position` donne la coordonnée source entre 0 et 1.
fn taps(out_len: usize, src_len: usize, stride: usize, position: impl Fn(f32) -> f32) -> Vec<Tap> {
    (0..out_len)
        .map(|i| {
            let p = position((i as f32 + 0.5) / out_len as f32) * src_len as f32 - 0.5;
            let p = p.clamp(0.0, (src_len - 1) as f32);
            let i0 = p as usize;
            let i1 = (i0 + 1).min(src_len - 1);
            (i0 * stride, i1 * stride, ((p - i0 as f32) * 256.0) as u32)
        })
        .collect()
}

/// Échantillonnage d'un plan d'image. Chaque axe de sortie suit un seul axe source :
/// lignes et colonnes se préparent à part.
pub struct Axes {
    pub cols: Vec<Tap>,
    pub rows: Vec<Tap>,
}

impl Axes {
    /// `step` : octets par élément du plan source, `w` × `h` éléments.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        w: usize,
        h: usize,
        step: usize,
        out_w: usize,
        out_h: usize,
        orientation: Orientation,
        mirror_h: bool,
        mirror_v: bool,
        view: View,
    ) -> Self {
        let (x0, y0, extent) = view.window();
        let upright_x = |t: f32| x0 + extent * if mirror_h { 1.0 - t } else { t };
        let upright_y = |t: f32| y0 + extent * if mirror_v { 1.0 - t } else { t };
        let row = w * step;
        if matches!(orientation, Orientation::Deg90 | Orientation::Deg270) {
            Self {
                cols: taps(out_w, h, row, |t| upright_to_source(upright_x(t), 0.0, orientation).1),
                rows: taps(out_h, w, step, |t| upright_to_source(0.0, upright_y(t), orientation).0),
            }
        } else {
            Self {
                cols: taps(out_w, w, step, |t| upright_to_source(upright_x(t), 0.0, orientation).0),
                rows: taps(out_h, h, row, |t| upright_to_source(0.0, upright_y(t), orientation).1),
            }
        }
    }
}

/// Applique la vue, la rotation et le miroir en une passe, avec interpolation bilinéaire :
/// sans elle, un mouvement lent avance par pixels entiers et l'image tremble.
pub fn process_frame(
    rgba: &[u8],
    w: usize,
    h: usize,
    orientation: Orientation,
    mirror_h: bool,
    mirror_v: bool,
    view: View,
) -> (Vec<u8>, usize, usize) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return (rgba.to_vec(), w, h);
    }
    if orientation == Orientation::Deg0 && !mirror_h && !mirror_v && view.zoom <= 1.001 {
        return (rgba.to_vec(), w, h);
    }

    let turned = matches!(orientation, Orientation::Deg90 | Orientation::Deg270);
    let (out_w, out_h) = if turned { (h, w) } else { (w, h) };
    let Axes { cols, rows } = Axes::new(w, h, 4, out_w, out_h, orientation, mirror_h, mirror_v, view);

    let mut out = vec![0u8; out_w * out_h * 4];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4);
    let band = out_h.div_ceil(threads);
    std::thread::scope(|scope| {
        for (chunk, chunk_rows) in out.chunks_mut(band * out_w * 4).zip(rows.chunks(band)) {
            let cols = &cols;
            scope.spawn(move || {
                for (dst, &(r0, r1, fy)) in chunk.chunks_exact_mut(out_w * 4).zip(chunk_rows) {
                    for (px, &(c0, c1, fx)) in dst.chunks_exact_mut(4).zip(cols) {
                        let a = &rgba[r0 + c0..][..4];
                        let b = &rgba[r0 + c1..][..4];
                        let c = &rgba[r1 + c0..][..4];
                        let d = &rgba[r1 + c1..][..4];
                        for i in 0..4 {
                            let top = a[i] as u32 * (256 - fx) + b[i] as u32 * fx;
                            let bottom = c[i] as u32 * (256 - fx) + d[i] as u32 * fx;
                            px[i] = ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8;
                        }
                    }
                }
            });
        }
    });

    (out, out_w, out_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIENTATIONS: [Orientation; 4] =
        [Orientation::Deg0, Orientation::Deg90, Orientation::Deg180, Orientation::Deg270];

    /// Image noire avec un carré blanc de 8 px centré en (`x`, `y`).
    fn dot(w: usize, h: usize, x: usize, y: usize) -> Vec<u8> {
        let mut img = [0u8, 0, 0, 255].repeat(w * h);
        for yy in y - 4..y + 4 {
            for xx in x - 4..x + 4 {
                img[(yy * w + xx) * 4..][..3].fill(255);
            }
        }
        img
    }

    /// Centre de gravité de la lumière, entre 0 et 1.
    fn bright_spot(img: &[u8], w: usize, h: usize) -> (f32, f32) {
        let (mut sx, mut sy, mut sum) = (0.0, 0.0, 0.0);
        for y in 0..h {
            for x in 0..w {
                let v = img[(y * w + x) * 4] as f32;
                sx += v * (x as f32 + 0.5);
                sy += v * (y as f32 + 0.5);
                sum += v;
            }
        }
        (sx / sum / w as f32, sy / sum / h as f32)
    }

    #[test]
    fn the_target_is_centred_for_every_rotation_and_mirror() {
        let (w, h) = (320, 180);
        let img = dot(w, h, 112, 72);
        for orientation in ORIENTATIONS {
            // Position du carré une fois l'image redressée, sans zoom ni miroir.
            let (up, uw, uh) = process_frame(&img, w, h, orientation, false, false, View::default());
            let (cx, cy) = bright_spot(&up, uw, uh);
            for (mh, mv) in [(false, false), (true, false), (false, true), (true, true)] {
                let view = View { cx, cy, zoom: 2.0 };
                let (out, ow, oh) = process_frame(&img, w, h, orientation, mh, mv, view);
                let (x, y) = bright_spot(&out, ow, oh);
                let ok = (x - 0.5).abs() * (ow as f32) < 2.0 && (y - 0.5).abs() * (oh as f32) < 2.0;
                assert!(ok, "{orientation:?} miroir {mh}/{mv} : {x:.3} {y:.3}");
            }
        }
    }

    #[test]
    fn to_output_matches_the_pixels() {
        let (w, h) = (320, 180);
        let img = dot(w, h, 112, 72);
        let view = View { cx: 0.4, cy: 0.45, zoom: 1.6 };
        for (mh, mv) in [(false, false), (true, false), (true, true)] {
            let (out, ow, oh) = process_frame(&img, w, h, Orientation::Deg0, mh, mv, view);
            let (x, y) = bright_spot(&out, ow, oh);
            let (ex, ey) = view.to_output(112.0 / 320.0, 72.0 / 180.0, mh, mv);
            assert!((x - ex).abs() < 0.01 && (y - ey).abs() < 0.01, "{x} {ex} / {y} {ey}");
        }
    }

    #[test]
    fn quarter_turns_keep_every_pixel() {
        let (w, h) = (5, 3);
        let img: Vec<u8> = (0..w * h).flat_map(|i| [i as u8 * 10, 0, 0, 255]).collect();
        let (out, ow, oh) = process_frame(&img, w, h, Orientation::Deg90, false, false, View::default());
        assert_eq!((ow, oh), (3, 5));
        // Rotation horaire : la première ligne est la première colonne lue de bas en haut.
        assert_eq!([out[0], out[4], out[8]], [100, 50, 0]);
    }

    #[test]
    fn a_sub_pixel_move_changes_the_image_gradually() {
        let (w, h) = (320, 180);
        let img = dot(w, h, 160, 90);
        let x_at = |quarter: usize| {
            let view = View { cx: 0.5 + quarter as f32 * 0.25 / w as f32, cy: 0.5, zoom: 2.0 };
            let (out, ow, oh) = process_frame(&img, w, h, Orientation::Deg0, false, false, view);
            bright_spot(&out, ow, oh).0 * ow as f32
        };
        for q in 0..8 {
            let step = x_at(q) - x_at(q + 1);
            assert!((step - 0.5).abs() < 0.1, "pas {q} : {step}");
        }
    }

    #[test]
    fn inconsistent_sizes_do_not_panic() {
        let view = View { cx: 0.2, cy: 0.9, zoom: 3.0 };
        process_frame(&[], 0, 0, Orientation::Deg90, true, false, view);
        process_frame(&[0; 8], 100, 100, Orientation::Deg90, true, false, view);
        process_frame(&[0; 4], 1, 1, Orientation::Deg270, true, true, view);
    }
}
