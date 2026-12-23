//! Détection de visage locale avec YuNet (voir `assets/README.md`).
//!
//! Le réseau n'utilise que des convolutions 1×1 et 3×3 : il est exécuté ici directement,
//! sans moteur d'inférence externe.

use camera_capture::face_tracking::FaceBox;
use core_protocol::Orientation;
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static WEIGHTS: &[u8] = include_bytes!("../assets/yunet_2023mar.f32");

/// Plus grand côté de l'image donnée au réseau.
const NET_LONG_SIDE: usize = 320;
/// Les dimensions d'entrée doivent être multiples du plus grand pas du réseau.
const NET_ALIGN: usize = 32;
/// Seuil bas : le suivi décide ensuite selon qu'il connaît déjà le visage.
const MIN_SCORE: f32 = 0.4;
const MAX_OVERLAP: f32 = 0.3;
/// Intervalle minimal entre deux détections.
const DETECT_INTERVAL: Duration = Duration::from_millis(75);

/// Tenseur « canaux, hauteur, largeur ».
#[derive(Clone)]
struct Tensor {
    c: usize,
    h: usize,
    w: usize,
    data: Vec<f32>,
}

impl Tensor {
    fn zeros(c: usize, h: usize, w: usize) -> Self {
        Self { c, h, w, data: vec![0.0; c * h * w] }
    }

    fn plane(&self, c: usize) -> &[f32] {
        let n = self.h * self.w;
        &self.data[c * n..(c + 1) * n]
    }

    fn relu(mut self) -> Self {
        for v in &mut self.data {
            *v = v.max(0.0);
        }
        self
    }

    fn max_pool2(&self) -> Self {
        let mut out = Self::zeros(self.c, self.h / 2, self.w / 2);
        let (oh, ow) = (out.h, out.w);
        for c in 0..self.c {
            let src = self.plane(c);
            for y in 0..oh {
                let a = &src[2 * y * self.w..][..self.w];
                let b = &src[(2 * y + 1) * self.w..][..self.w];
                let dst = &mut out.data[(c * oh + y) * ow..][..ow];
                for (x, d) in dst.iter_mut().enumerate() {
                    *d = a[2 * x].max(a[2 * x + 1]).max(b[2 * x]).max(b[2 * x + 1]);
                }
            }
        }
        out
    }

    /// Ajoute `small` agrandi deux fois (plus proche voisin).
    fn add_upsampled(mut self, small: &Self) -> Self {
        for c in 0..self.c {
            let src = small.plane(c);
            for y in 0..self.h {
                let row = &src[(y / 2) * small.w..][..small.w];
                let dst = &mut self.data[(c * self.h + y) * self.w..][..self.w];
                for (x, d) in dst.iter_mut().enumerate() {
                    *d += row[x / 2];
                }
            }
        }
        self
    }
}

struct Conv {
    out_c: usize,
    /// Une convolution « par canal » n'a qu'un canal d'entrée par sortie.
    depthwise: bool,
    kernel: usize,
    stride: usize,
    weights: Vec<f32>,
    bias: Vec<f32>,
}

impl Conv {
    fn run(&self, input: &Tensor) -> Tensor {
        let (oh, ow) = (input.h.div_ceil(self.stride), input.w.div_ceil(self.stride));
        let mut out = Tensor::zeros(self.out_c, oh, ow);
        let k = self.kernel;
        let pad = (k / 2) as isize;
        let in_per_out = if self.depthwise { 1 } else { input.c };

        for oc in 0..self.out_c {
            let dst = &mut out.data[oc * oh * ow..][..oh * ow];
            dst.fill(self.bias[oc]);
            for i in 0..in_per_out {
                let src = input.plane(if self.depthwise { oc } else { i });
                let kernel = &self.weights[(oc * in_per_out + i) * k * k..][..k * k];
                if k == 1 {
                    let weight = kernel[0];
                    for (d, s) in dst.iter_mut().zip(src) {
                        *d += weight * s;
                    }
                    continue;
                }
                for y in 0..oh {
                    let row_out = &mut dst[y * ow..][..ow];
                    for ky in 0..k {
                        let sy = (y * self.stride) as isize + ky as isize - pad;
                        if sy < 0 || sy >= input.h as isize {
                            continue;
                        }
                        let row_in = &src[sy as usize * input.w..][..input.w];
                        for kx in 0..k {
                            let weight = kernel[ky * k + kx];
                            let dx = kx as isize - pad;
                            add_shifted(row_out, row_in, dx, self.stride, weight);
                        }
                    }
                }
            }
        }
        out
    }
}

/// `out[x] += weight * input[x * stride + dx]`, les pixels hors image valant zéro.
#[inline]
fn add_shifted(out: &mut [f32], input: &[f32], dx: isize, stride: usize, weight: f32) {
    if stride == 1 {
        let n = out.len();
        let (o, i) = match dx {
            -1 => (&mut out[1..], &input[..n - 1]),
            1 => (&mut out[..n - 1], &input[1..]),
            _ => (&mut out[..], input),
        };
        for (d, s) in o.iter_mut().zip(i) {
            *d += weight * s;
        }
        return;
    }
    for (x, d) in out.iter_mut().enumerate() {
        let sx = (x * stride) as isize + dx;
        if sx >= 0 && (sx as usize) < input.len() {
            *d += weight * input[sx as usize];
        }
    }
}

/// Convolution 1×1 puis 3×3 par canal, la brique de base de YuNet.
struct Unit(Conv, Conv);

impl Unit {
    fn run(&self, input: &Tensor) -> Tensor {
        self.1.run(&self.0.run(input))
    }
}

struct WeightReader {
    values: std::vec::IntoIter<f32>,
}

impl WeightReader {
    fn take(&mut self, n: usize) -> Vec<f32> {
        self.values.by_ref().take(n).collect()
    }

    fn conv(&mut self, in_c: usize, out_c: usize, kernel: usize, stride: usize, depthwise: bool) -> Conv {
        let in_per_out = if depthwise { 1 } else { in_c };
        Conv {
            out_c,
            depthwise,
            kernel,
            stride,
            weights: self.take(out_c * in_per_out * kernel * kernel),
            bias: self.take(out_c),
        }
    }

    fn unit(&mut self, in_c: usize, out_c: usize) -> Unit {
        Unit(self.conv(in_c, out_c, 1, 1, false), self.conv(out_c, out_c, 3, 1, true))
    }
}

pub struct FaceDetector {
    stem: Conv,
    /// Onze briques, dans l'ordre du réseau.
    backbone: Vec<Unit>,
    /// Du niveau le plus grossier au plus fin.
    neck: Vec<Unit>,
    /// Têtes `cls`, `bbox`, `obj`, chacune du niveau le plus fin au plus grossier.
    heads: Vec<Unit>,
}

impl Default for FaceDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl FaceDetector {
    pub fn new() -> Self {
        let values: Vec<f32> = WEIGHTS
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let mut r = WeightReader { values: values.into_iter() };

        let stem = r.conv(3, 16, 3, 2, false);
        let backbone = [
            (16, 16),
            (16, 16),
            (16, 32),
            (32, 32),
            (32, 64),
            (64, 64),
            (64, 64),
            (64, 64),
            (64, 64),
            (64, 64),
            (64, 64),
        ]
        .iter()
        .map(|&(i, o)| r.unit(i, o))
        .collect();
        let neck = (0..3).map(|_| r.unit(64, 64)).collect();
        let heads = [1, 1, 1, 4, 4, 4, 1, 1, 1].iter().map(|&o| r.unit(64, o)).collect();
        debug_assert_eq!(r.values.len(), 0, "poids YuNet inattendus");

        Self { stem, backbone, neck, heads }
    }

    /// Cherche les visages dans l'image redressée selon `orientation`.
    /// Les coordonnées renvoyées sont dans ce repère redressé, entre 0 et 1.
    pub fn detect(&self, rgba: &[u8], w: usize, h: usize, orientation: Orientation) -> Vec<FaceBox> {
        if w < 16 || h < 16 || rgba.len() < w * h * 4 {
            return Vec::new();
        }
        let (up_w, up_h) = match orientation {
            Orientation::Deg0 | Orientation::Deg180 => (w, h),
            Orientation::Deg90 | Orientation::Deg270 => (h, w),
        };
        let long = up_w.max(up_h);
        let fit = |side: usize| (side * NET_LONG_SIDE / long).div_ceil(NET_ALIGN).max(1) * NET_ALIGN;
        let input = downscale(rgba, w, h, orientation, fit(up_w), fit(up_h));
        self.infer(&input)
    }

    fn infer(&self, input: &Tensor) -> Vec<FaceBox> {
        let b = &self.backbone;
        let run = |x: &Tensor, i: usize| b[i].run(x).relu();

        let x = run(&self.stem.run(input).relu(), 0).max_pool2();
        let x = run(&run(&x, 1), 2);
        let x = run(&run(&x, 3), 4).max_pool2();
        let fine = run(&run(&x, 5), 6);
        let mid = run(&run(&fine.max_pool2(), 7), 8);
        let coarse = run(&run(&mid.max_pool2(), 9), 10);

        let coarse = self.neck[0].run(&coarse).relu();
        let mid = self.neck[1].run(&mid.add_upsampled(&coarse)).relu();
        let fine = self.neck[2].run(&fine.add_upsampled(&mid)).relu();

        let mut faces = Vec::new();
        for (level, (features, stride)) in [(&fine, 8.0), (&mid, 16.0), (&coarse, 32.0)].into_iter().enumerate() {
            let cls = self.heads[level].run(features);
            let bbox = self.heads[3 + level].run(features);
            let obj = self.heads[6 + level].run(features);
            for i in 0..cls.data.len() {
                let score = (sigmoid(cls.data[i]) * sigmoid(obj.data[i])).sqrt();
                if score < MIN_SCORE {
                    continue;
                }
                let (col, row) = ((i % cls.w) as f32, (i / cls.w) as f32);
                let at = |c: usize| bbox.plane(c)[i];
                faces.push(FaceBox {
                    cx: (col + at(0)) * stride / input.w as f32,
                    cy: (row + at(1)) * stride / input.h as f32,
                    w: at(2).exp() * stride / input.w as f32,
                    h: at(3).exp() * stride / input.h as f32,
                    score,
                });
            }
        }
        remove_duplicates(faces)
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Garde la meilleure boîte de chaque groupe qui se recouvre.
fn remove_duplicates(mut faces: Vec<FaceBox>) -> Vec<FaceBox> {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<FaceBox> = Vec::new();
    for face in faces {
        if kept.iter().all(|k| k.overlap(&face) < MAX_OVERLAP) {
            kept.push(face);
        }
    }
    kept
}

/// Réduit et redresse l'image, en BGR comme l'attend YuNet.
/// Chaque pixel de sortie est la moyenne de 3×3 points répartis sur sa surface.
fn downscale(rgba: &[u8], w: usize, h: usize, orientation: Orientation, net_w: usize, net_h: usize) -> Tensor {
    const TAPS: usize = 3;
    let mut out = Tensor::zeros(3, net_h, net_w);
    let n = net_w * net_h;
    let norm = 1.0 / (TAPS * TAPS) as f32;
    let steps = |len: usize| -> Vec<f32> {
        (0..len * TAPS).map(|i| (i as f32 + 0.5) / (len * TAPS) as f32).collect()
    };
    let (us, vs) = (steps(net_w), steps(net_h));

    for y in 0..net_h {
        for x in 0..net_w {
            let mut sum = [0u32; 3];
            for &v in &vs[y * TAPS..][..TAPS] {
                for &u in &us[x * TAPS..][..TAPS] {
                    let (su, sv) = crate::frame_proc::upright_to_source(u, v, orientation);
                    let sx = ((su * w as f32) as usize).min(w - 1);
                    let sy = ((sv * h as f32) as usize).min(h - 1);
                    let p = &rgba[(sy * w + sx) * 4..][..3];
                    for (s, &c) in sum.iter_mut().zip(p) {
                        *s += c as u32;
                    }
                }
            }
            for c in 0..3 {
                out.data[c * n + y * net_w + x] = sum[2 - c] as f32 * norm;
            }
        }
    }
    out
}

struct Job {
    frame: Arc<Vec<u8>>,
    w: usize,
    h: usize,
    orientation: Orientation,
}

type SharedResult = Arc<Mutex<Option<(Orientation, Vec<FaceBox>)>>>;

/// Détecte les visages dans son propre fil, pour ne jamais retarder la vidéo.
/// Le fil s'arrête quand le `FaceWorker` est libéré.
pub struct FaceWorker {
    jobs: SyncSender<Job>,
    result: SharedResult,
    last_submit: Option<Instant>,
}

impl FaceWorker {
    pub fn spawn() -> std::io::Result<Self> {
        let (jobs, incoming) = sync_channel::<Job>(1);
        let result: SharedResult = Arc::default();
        let shared = result.clone();
        std::thread::Builder::new().name("face-detect".into()).spawn(move || {
            let detector = FaceDetector::new();
            while let Ok(job) = incoming.recv() {
                let faces = detector.detect(&job.frame, job.w, job.h, job.orientation);
                *shared.lock().unwrap() = Some((job.orientation, faces));
            }
        })?;
        Ok(Self { jobs, result, last_submit: None })
    }

    /// Vrai si une nouvelle image serait utile maintenant.
    pub fn wants_frame(&self) -> bool {
        self.last_submit.is_none_or(|t| t.elapsed() >= DETECT_INTERVAL)
    }

    /// Propose une image. Elle est ignorée si la détection précédente n'est pas finie.
    pub fn submit(&mut self, frame: Arc<Vec<u8>>, w: usize, h: usize, orientation: Orientation) {
        match self.jobs.try_send(Job { frame, w, h, orientation }) {
            Ok(()) => self.last_submit = Some(Instant::now()),
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Dernier résultat pas encore lu, s'il correspond à l'orientation courante.
    pub fn take_result(&self, orientation: Orientation) -> Option<Vec<FaceBox>> {
        let (seen, faces) = self.result.lock().unwrap().take()?;
        (seen == orientation).then_some(faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Centre et taille du visage selon le fichier ONNX d'origine exécuté par tract, en 640×640.
    const REF: [f32; 4] = [0.523, 0.349, 0.094, 0.201];

    /// Photo du site : une femme de trois-quarts, une main levée à côté du visage.
    fn photo() -> (Vec<u8>, usize, usize) {
        let img = image::load_from_memory(include_bytes!("../../../website/assets/poster.jpg"))
            .unwrap()
            .to_rgba8();
        let (w, h) = img.dimensions();
        (img.into_raw(), w as usize, h as usize)
    }

    #[test]
    fn matches_the_reference_runtime() {
        let (rgba, w, h) = photo();
        let input = downscale(&rgba, w, h, Orientation::Deg0, 640, 640);
        let faces = FaceDetector::new().infer(&input);
        assert_eq!(faces.len(), 1, "{faces:?}");
        let f = faces[0];
        for (got, want) in [(f.cx, REF[0]), (f.cy, REF[1]), (f.w, REF[2]), (f.h, REF[3])] {
            assert!((got - want).abs() < 0.015, "{f:?}");
        }
    }

    #[test]
    fn finds_the_face_and_not_the_hand() {
        let (rgba, w, h) = photo();
        let faces = FaceDetector::new().detect(&rgba, w, h, Orientation::Deg0);
        assert_eq!(faces.len(), 1, "{faces:?}");
        assert!((faces[0].cx - REF[0]).abs() < 0.03 && (faces[0].cy - REF[1]).abs() < 0.04, "{faces:?}");
    }

    #[test]
    fn finds_the_face_in_a_rotated_image() {
        let (rgba, w, h) = photo();
        // L'image tournée de 90° antihoraire est redressée par une orientation de 90°.
        let mut turned = vec![0u8; rgba.len()];
        for y in 0..h {
            for x in 0..w {
                let (tx, ty) = (y, w - 1 - x);
                turned[(ty * h + tx) * 4..][..4].copy_from_slice(&rgba[(y * w + x) * 4..][..4]);
            }
        }
        let faces = FaceDetector::new().detect(&turned, h, w, Orientation::Deg90);
        assert_eq!(faces.len(), 1, "{faces:?}");
        assert!((faces[0].cx - REF[0]).abs() < 0.03 && (faces[0].cy - REF[1]).abs() < 0.04, "{faces:?}");
    }

    #[test]
    fn ignores_a_skin_coloured_wall() {
        let rgba: Vec<u8> = [205u8, 160, 130, 255].repeat(320 * 180);
        assert!(FaceDetector::new().detect(&rgba, 320, 180, Orientation::Deg0).is_empty());
    }

    #[test]
    fn survives_odd_or_inconsistent_sizes() {
        let d = FaceDetector::new();
        assert!(d.detect(&[], 0, 0, Orientation::Deg0).is_empty());
        assert!(d.detect(&[0; 100], 1920, 1080, Orientation::Deg90).is_empty());
        assert!(d.detect(&vec![0; 17 * 400 * 4], 17, 400, Orientation::Deg270).is_empty());
    }
}
