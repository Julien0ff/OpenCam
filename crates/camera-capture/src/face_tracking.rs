//! Cadrage automatique : transforme des visages détectés de temps en temps en un
//! mouvement de caméra continu, calculé à chaque image.

use core_protocol::{FaceMetrics, FaceTrackingConfig, FramingMode};

/// Visage détecté, en coordonnées normalisées (centre et taille entre 0 et 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceBox {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
}

impl FaceBox {
    /// Part de surface commune à deux boîtes (intersection sur union).
    pub fn overlap(&self, other: &Self) -> f32 {
        let side = |c1: f32, s1: f32, c2: f32, s2: f32| {
            ((c1 + s1 / 2.0).min(c2 + s2 / 2.0) - (c1 - s1 / 2.0).max(c2 - s2 / 2.0)).max(0.0)
        };
        let common = side(self.cx, self.w, other.cx, other.w) * side(self.cy, self.h, other.cy, other.h);
        common / (self.w * self.h + other.w * other.h - common).max(1e-6)
    }

    fn area(&self) -> f32 {
        self.w * self.h
    }

    /// Même visage que `other` s'il n'a pas bougé de plus d'une fois sa taille.
    fn is_near(&self, other: &Self) -> bool {
        (self.cx - other.cx).abs() < self.w.max(other.w) && (self.cy - other.cy).abs() < self.h.max(other.h)
    }

    fn union(&self, other: &Self) -> Self {
        let left = (self.cx - self.w / 2.0).min(other.cx - other.w / 2.0);
        let right = (self.cx + self.w / 2.0).max(other.cx + other.w / 2.0);
        let top = (self.cy - self.h / 2.0).min(other.cy - other.h / 2.0);
        let bottom = (self.cy + self.h / 2.0).max(other.cy + other.h / 2.0);
        Self {
            cx: (left + right) / 2.0,
            cy: (top + bottom) / 2.0,
            w: right - left,
            h: bottom - top,
            score: self.score.min(other.score),
        }
    }
}

/// Durée pendant laquelle la vue reste en place après la perte du visage.
const HOLD_SECONDS: f32 = 1.5;
/// Délai avant d'accepter un autre visage quand celui qu'on suit a disparu.
const SWITCH_SECONDS: f32 = 0.6;
/// Score exigé pour commencer à suivre un visage. Celui qu'on suit déjà peut descendre plus
/// bas, par exemple de profil ou dans la pénombre.
const NEW_FACE_SCORE: f32 = 0.6;
/// Mouvement du visage toléré sans bouger, en fraction de la vue.
const DEAD_ZONE: f32 = 0.05;
/// Variation de taille tolérée sans zoomer (logarithme : 0,12 ≈ 12 %).
const ZOOM_DEAD_ZONE: f32 = 0.12;
/// Vitesses maximales, par seconde.
const MAX_PAN_SPEED: f32 = 0.6;
const MAX_ZOOM_SPEED: f32 = 0.8;
/// Zoom gardé même de près, pour laisser la vue se déplacer un peu.
const MIN_FOLLOW_ZOOM: f32 = 1.1;

/// Valeur qui rejoint son but sans à-coup ni dépassement (ressort à amortissement critique).
/// La formule est exacte : le mouvement est le même à 30 et à 60 images par seconde.
#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
}

impl Spring {
    fn at(value: f32) -> Self {
        Self { value, velocity: 0.0 }
    }

    fn step(&mut self, goal: f32, omega: f32, max_speed: f32, dt: f32) {
        let max_error = max_speed * std::f32::consts::E / omega;
        let error = (self.value - goal).clamp(-max_error, max_error);
        let anchor = self.value - error;
        let slope = self.velocity + omega * error;
        let decay = (-omega * dt).exp();
        self.value = anchor + (error + slope * dt) * decay;
        self.velocity = (self.velocity - omega * slope * dt) * decay;
    }
}

/// Un axe de la vue. Il reste immobile tant que la cible s'écarte peu, puis la rejoint
/// complètement avant de se figer à nouveau : s'arrêter au bord de la tolérance
/// laisserait passer le bruit de la détection.
#[derive(Clone, Copy)]
struct Axis {
    spring: Spring,
    goal: f32,
    moving: bool,
}

impl Axis {
    fn at(value: f32) -> Self {
        Self { spring: Spring::at(value), goal: value, moving: false }
    }

    fn aim(&mut self, target: f32, margin: f32) {
        self.moving |= (target - self.goal).abs() > margin;
        if self.moving {
            self.goal = target;
            self.moving = (target - self.spring.value).abs() > margin * 0.25;
        }
    }
}

pub struct HeadTracker {
    pub config: FaceTrackingConfig,
    pub latest_metrics: FaceMetrics,
    x: Axis,
    y: Axis,
    /// Logarithme du zoom : doubler ou diviser par deux prend le même temps.
    log_zoom: Axis,
    tracked: Option<FaceBox>,
    since_seen: f32,
}

impl Default for HeadTracker {
    fn default() -> Self {
        Self::new(FaceTrackingConfig::default())
    }
}

impl HeadTracker {
    pub fn new(config: FaceTrackingConfig) -> Self {
        Self {
            config,
            latest_metrics: FaceMetrics::default(),
            x: Axis::at(0.5),
            y: Axis::at(0.5),
            log_zoom: Axis::at(0.0),
            tracked: None,
            since_seen: f32::INFINITY,
        }
    }

    /// Oublie le visage et revient à l'image entière, par exemple après une rotation.
    pub fn reset(&mut self) {
        *self = Self::new(self.config.clone());
    }

    /// Prend en compte le résultat d'une détection (vide si aucun visage).
    pub fn observe(&mut self, faces: &[FaceBox]) {
        let largest = |a: &&FaceBox, b: &&FaceBox| a.area().total_cmp(&b.area());
        let seen = match (&self.tracked, self.config.framing_mode) {
            (_, FramingMode::GroupWide) => {
                faces.iter().filter(|f| f.score >= NEW_FACE_SCORE).copied().reduce(|a, b| a.union(&b))
            },
            (Some(old), _) if self.since_seen < SWITCH_SECONDS => {
                faces.iter().filter(|f| f.is_near(old)).max_by(|a, b| a.overlap(old).total_cmp(&b.overlap(old))).copied()
            }
            _ => faces.iter().filter(|f| f.score >= NEW_FACE_SCORE).max_by(largest).copied(),
        };
        let Some(seen) = seen else { return };

        // La taille mesurée varie un peu d'une détection à l'autre.
        let smooth = |old: f32, new: f32| old + (new - old) * 0.4;
        let face = match self.tracked {
            Some(old) if old.is_near(&seen) => FaceBox {
                w: smooth(old.w, seen.w),
                h: smooth(old.h, seen.h),
                ..seen
            },
            _ => seen,
        };
        self.tracked = Some(face);
        self.since_seen = 0.0;

        // Hauteur du visage dans la vue, zoom fixe sans auto-zoom, décalage vers le bas
        // pour laisser les yeux dans le tiers supérieur.
        let (face_ratio, fixed_zoom, headroom) = match self.config.framing_mode {
            FramingMode::HeadAndShoulders => (0.35, 1.35, 0.08),
            FramingMode::Torso => (0.22, 1.22, 0.15),
            FramingMode::GroupWide => (0.14, 1.12, 0.10),
        };
        let zoom = if self.config.auto_zoom {
            let tallest = faces.iter().map(|f| f.h).fold(0.05, f32::max);
            let wanted = match self.config.framing_mode {
                FramingMode::GroupWide => (face_ratio / tallest).min(0.7 / face.w).min(0.7 / face.h),
                _ => face_ratio / face.h.max(0.05),
            };
            let max = self.config.zoom_max.max(MIN_FOLLOW_ZOOM);
            wanted.clamp(self.config.zoom_min.clamp(MIN_FOLLOW_ZOOM, max), max)
        } else {
            fixed_zoom
        };

        self.log_zoom.aim(zoom.ln(), ZOOM_DEAD_ZONE);
        let goal_zoom = self.log_zoom.goal.exp();
        let margin = DEAD_ZONE / goal_zoom;
        let half = 0.5 / goal_zoom.max(1.0);
        // La vue ne peut pas sortir de l'image : viser au-delà créerait un retard au retour.
        self.x.aim(face.cx.clamp(half, 1.0 - half), margin);
        self.y.aim((face.cy + headroom / goal_zoom).clamp(half, 1.0 - half), margin);

        self.latest_metrics = FaceMetrics {
            detected: true,
            center_x: face.cx,
            center_y: face.cy,
            width: face.w,
            height: face.h,
            distance_factor: face_ratio / face.h.max(0.05),
            confidence: face.score,
        };
    }

    /// Avance d'une image et renvoie la vue : centre horizontal, centre vertical, zoom.
    pub fn step(&mut self, dt: f32) -> (f32, f32, f32) {
        let dt = dt.clamp(0.0, 0.25);
        self.since_seen += dt;
        if !self.config.enabled {
            self.tracked = None;
        }
        // Quelques détections manquées ne doivent pas faire clignoter le cadre affiché.
        self.latest_metrics.detected = self.config.enabled && self.since_seen < 0.3;

        let mut omega = 1.5 + 12.0 * self.config.smoothness.clamp(0.0, 1.0);
        if !self.config.enabled || self.since_seen > HOLD_SECONDS {
            for (axis, rest) in [(&mut self.x, 0.5), (&mut self.y, 0.5), (&mut self.log_zoom, 0.0)] {
                axis.goal = rest;
                axis.moving = false;
            }
            if self.config.enabled {
                omega = 1.2;
            }
        }
        for (axis, max_speed) in [
            (&mut self.x, MAX_PAN_SPEED),
            (&mut self.y, MAX_PAN_SPEED),
            (&mut self.log_zoom, MAX_ZOOM_SPEED),
        ] {
            axis.spring.step(axis.goal, omega, max_speed, dt);
        }

        (self.x.spring.value, self.y.spring.value, self.log_zoom.spring.value.exp().max(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: usize = 60;
    /// Une détection toutes les cinq images, comme en usage réel.
    const DETECT_EVERY: usize = 5;

    fn tracker(mode: FramingMode) -> HeadTracker {
        HeadTracker::new(FaceTrackingConfig { enabled: true, framing_mode: mode, ..Default::default() })
    }

    fn face(cx: f32, cy: f32, h: f32) -> FaceBox {
        FaceBox { cx, cy, w: h * 0.45, h, score: 0.9 }
    }

    /// Fait tourner le suivi et renvoie la vue de chaque image.
    fn run(
        t: &mut HeadTracker,
        seconds: f32,
        fps: usize,
        detect_every: usize,
        faces: impl Fn(f32) -> Vec<FaceBox>,
    ) -> Vec<(f32, f32, f32)> {
        (0..(seconds * fps as f32) as usize)
            .map(|i| {
                if i % detect_every == 0 {
                    t.observe(&faces(i as f32 / fps as f32));
                }
                t.step(1.0 / fps as f32)
            })
            .collect()
    }

    /// Plus grand déplacement d'une image à la suivante, pour un axe donné.
    fn max_step(views: &[(f32, f32, f32)], axis: impl Fn(&(f32, f32, f32)) -> f32) -> f32 {
        views.windows(2).map(|p| (axis(&p[1]) - axis(&p[0])).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn detection_noise_does_not_move_the_view() {
        let mut t = tracker(FramingMode::HeadAndShoulders);
        run(&mut t, 6.0, FPS, DETECT_EVERY, |_| vec![face(0.6, 0.45, 0.2)]);
        let noisy = run(&mut t, 4.0, FPS, DETECT_EVERY, |s| {
            let n = (s * 97.0).sin() * 0.01;
            vec![face(0.6 + n, 0.45 - n, 0.2 * (1.0 + n * 4.0))]
        });
        assert!(max_step(&noisy, |v| v.0) < 1e-4);
        assert!(max_step(&noisy, |v| v.1) < 1e-4);
        assert!(max_step(&noisy, |v| v.2) < 1e-3);
    }

    #[test]
    fn a_sudden_move_is_followed_smoothly_without_overshoot() {
        let mut t = tracker(FramingMode::HeadAndShoulders);
        run(&mut t, 6.0, FPS, DETECT_EVERY, |_| vec![face(0.35, 0.45, 0.2)]);
        let views = run(&mut t, 6.0, FPS, DETECT_EVERY, |_| vec![face(0.65, 0.45, 0.12)]);
        let last = *views.last().unwrap();
        assert!((last.0 - 0.65).abs() < 0.04, "{last:?}");
        assert!(views.iter().all(|v| v.0 <= last.0 + 0.002 && v.2 <= last.2 + 0.01));
        assert!(max_step(&views, |v| v.0) <= MAX_PAN_SPEED / FPS as f32 * 1.05);
        assert!(max_step(&views, |v| v.2.ln()) <= MAX_ZOOM_SPEED / FPS as f32 * 1.05);
    }

    #[test]
    fn a_lost_face_holds_the_view_then_widens_slowly() {
        let mut t = tracker(FramingMode::HeadAndShoulders);
        let before = *run(&mut t, 8.0, FPS, DETECT_EVERY, |_| vec![face(0.6, 0.45, 0.15)]).last().unwrap();
        let lost = run(&mut t, 12.0, FPS, DETECT_EVERY, |_| vec![]);
        let at = |s: f32| lost[(s * FPS as f32) as usize];
        assert!((at(1.3).2 - before.2).abs() < 0.01 && (at(1.3).0 - before.0).abs() < 0.01);
        assert!(at(2.5).2 < before.2 && at(2.5).2 > 1.05, "{:?}", at(2.5));
        assert!((lost.last().unwrap().2 - 1.0).abs() < 0.02);
        assert!(max_step(&lost, |v| v.2.ln()) <= MAX_ZOOM_SPEED / FPS as f32 * 1.05);
    }

    #[test]
    fn a_second_similar_face_does_not_steal_the_view() {
        let mut t = tracker(FramingMode::Torso);
        run(&mut t, 6.0, FPS, DETECT_EVERY, |_| vec![face(0.3, 0.45, 0.1)]);
        let views = run(&mut t, 6.0, FPS, DETECT_EVERY, |s| {
            let other = if (s * 10.0) as usize % 2 == 0 { 0.095 } else { 0.11 };
            vec![face(0.75, 0.45, other), face(0.3, 0.45, 0.1)]
        });
        assert!(views.iter().all(|v| (v.0 - 0.3).abs() < 0.03));
    }

    #[test]
    fn a_doubtful_face_is_kept_but_never_picked() {
        let doubtful = |x: f32| vec![FaceBox { score: 0.45, ..face(x, 0.45, 0.2) }];
        let mut t = tracker(FramingMode::HeadAndShoulders);
        let views = run(&mut t, 3.0, FPS, DETECT_EVERY, |_| doubtful(0.7));
        assert_eq!(*views.last().unwrap(), (0.5, 0.5, 1.0));

        run(&mut t, 3.0, FPS, DETECT_EVERY, |_| vec![face(0.6, 0.45, 0.2)]);
        let views = run(&mut t, 5.0, FPS, DETECT_EVERY, |_| doubtful(0.62));
        assert!(views.last().unwrap().0 > 0.55);
    }

    #[test]
    fn another_face_is_accepted_once_the_first_has_left() {
        let mut t = tracker(FramingMode::HeadAndShoulders);
        run(&mut t, 4.0, FPS, DETECT_EVERY, |_| vec![face(0.3, 0.45, 0.2)]);
        let views = run(&mut t, 6.0, FPS, DETECT_EVERY, |_| vec![face(0.7, 0.45, 0.2)]);
        assert!(views.last().unwrap().0 > 0.6);
    }

    #[test]
    fn the_wide_shot_keeps_everyone() {
        let mut t = tracker(FramingMode::GroupWide);
        let (x, _, zoom) =
            *run(&mut t, 8.0, FPS, DETECT_EVERY, |_| vec![face(0.3, 0.4, 0.08), face(0.7, 0.5, 0.1)]).last().unwrap();
        let half = 0.5 / zoom;
        assert!(x - half < 0.27 && x + half > 0.73, "{x} {zoom}");
    }

    #[test]
    fn the_motion_does_not_depend_on_the_frame_rate() {
        let path = |fps, every| {
            let mut t = tracker(FramingMode::HeadAndShoulders);
            run(&mut t, 3.0, fps, every, |_| vec![face(0.7, 0.4, 0.15)])
        };
        let (slow, fast) = (path(30, 3), path(60, 6));
        for (i, s) in slow.iter().enumerate() {
            let f = fast[2 * i + 1];
            assert!((s.0 - f.0).abs() < 0.005 && (s.2 - f.2).abs() < 0.02, "{i} : {s:?} {f:?}");
        }
    }

    #[test]
    fn switching_it_off_returns_to_the_full_image() {
        let mut t = tracker(FramingMode::HeadAndShoulders);
        run(&mut t, 4.0, FPS, DETECT_EVERY, |_| vec![face(0.7, 0.4, 0.15)]);
        t.config.enabled = false;
        let end = (0..5 * FPS).map(|_| t.step(1.0 / FPS as f32)).last().unwrap();
        assert!((end.0 - 0.5).abs() < 0.01 && end.2 < 1.001, "{end:?}");
        assert!(!t.latest_metrics.detected);
    }
}
