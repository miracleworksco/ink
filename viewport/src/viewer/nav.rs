pub type V = [f64; 3];
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V, b: f64) -> V {
    [a[0] * b, a[1] * b, a[2] * b]
}
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}

pub const NEAR: f64 = 2.0;
pub const FAR_RADII: f64 = 8.0;
pub const TURN_DEG_PER_PX: f64 = 0.3;
pub const NOTCH: f64 = 0.2;
pub const ZOOM_TAU: f64 = 0.045;
pub const FLY: f64 = 0.25;
pub const STEEPEST: f64 = 89.5;

pub struct CapSpeed {
    pub slide: f64,
    pub zoom: f64,
    pub turn: f64,
    pub power: f64,
    pub dead: f64,
}
pub const CAP: CapSpeed = CapSpeed { slide: 5.0, zoom: 4.0, turn: 7.0, power: 1.5, dead: 0.05 };
pub const CAP_DT: f64 = 0.05;

pub fn cap_speeds(a: [f64; 6], rotate: bool) -> [f64; 6] {
    let on = [true, true, true, rotate, false, rotate];
    std::array::from_fn(|k| if on[k] && a[k].is_finite() { ((a[k].abs() - CAP.dead) / (1.0 - CAP.dead)).clamp(0.0, 1.0).powf(CAP.power) * a[k].signum() } else { 0.0 })
}

fn sanitize_bounds(lo: V, hi: V) -> (V, f64) {
    if !lo.iter().chain(&hi).all(|v| v.is_finite()) {
        return ([0.0; 3], 1.0);
    }
    let lo_n = std::array::from_fn(|k| lo[k].min(hi[k]));
    let hi_n = std::array::from_fn(|k| lo[k].max(hi[k]));
    let middle = mul(add(lo_n, hi_n), 0.5);
    let r = 0.5 * len(sub(hi_n, lo_n));
    let radius = if r.is_finite() && r > 0.0 { r } else { 1.0 };
    (middle, radius)
}

fn finite_pose(p: Pose) -> bool {
    p.eye.iter().all(|v| v.is_finite()) && p.yaw.is_finite() && p.pitch.is_finite()
}

pub fn lens_scale() -> f64 {
    15f64.to_radians().tan()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub eye: V,
    pub yaw: f64,
    pub pitch: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    pub w: f64,
    pub h: f64,
    pub scale: f64,
}

impl Pose {
    pub fn axes(&self) -> (V, V, V) {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        let f = [-p.cos() * y.cos(), -p.cos() * y.sin(), -p.sin()];
        let n = (f[0] * f[0] + f[1] * f[1]).sqrt();
        let r = if n > 1e-12 { [f[1] / n, -f[0] / n, 0.0] } else { [-y.sin(), y.cos(), 0.0] };
        let u = [r[1] * f[2], -r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
        (r, u, f)
    }

    pub fn ray(&self, l: &Lens, x: f64, y: f64) -> V {
        let (r, u, f) = self.axes();
        let px = (2.0 * x / l.w - 1.0) * l.w / l.h * l.scale;
        let py = (1.0 - 2.0 * y / l.h) * l.scale;
        add(f, add(mul(r, px), mul(u, py)))
    }

    pub fn project(&self, l: &Lens, p: V) -> (f64, f64, f64) {
        let (r, u, f) = self.axes();
        let v = sub(p, self.eye);
        let z = dot(v, f);
        let (px, py) = (dot(v, r) / z, dot(v, u) / z);
        ((px / (l.w / l.h * l.scale) + 1.0) * 0.5 * l.w, (1.0 - py / l.scale) * 0.5 * l.h, z)
    }

    pub fn along(&self, l: &Lens, x: f64, y: f64, t: f64) -> V {
        let d = self.ray(l, x, y);
        add(self.eye, mul(d, t / len(d)))
    }

    pub fn turned(&self, pivot: V, dyaw: f64, dpitch: f64) -> Pose {
        let (r, u, f) = self.axes();
        let v = sub(pivot, self.eye);
        let c = [dot(v, r), dot(v, u), dot(v, f)];
        let mut to = Pose { eye: self.eye, yaw: self.yaw + dyaw, pitch: (self.pitch + dpitch).clamp(-STEEPEST, STEEPEST) };
        to.yaw = (to.yaw + 180.0).rem_euclid(360.0) - 180.0;
        let (r, u, f) = to.axes();
        to.eye = sub(pivot, add(mul(r, c[0]), add(mul(u, c[1]), mul(f, c[2]))));
        to
    }

    pub fn slid(&self, l: &Lens, depth: f64, dx: f64, dy: f64) -> Pose {
        let (r, u, _) = self.axes();
        let per_px = 2.0 * l.scale * depth / l.h;
        Pose { eye: add(self.eye, add(mul(r, -dx * per_px), mul(u, dy * per_px))), ..*self }
    }

    pub fn zoomed(&self, point: V, k: f64, near: f64, middle: V, far: f64) -> Pose {
        if !(k.is_finite() && k > 0.0 && point.iter().chain(&middle).all(|v| v.is_finite())) {
            return *self;
        }
        let v = sub(self.eye, point);
        let d = len(v);
        if !(d.is_finite() && d > 0.0) {
            return *self;
        }
        let mut k = k;
        if k < 1.0 {
            k = k.max((near / d).min(1.0));
        } else {
            let m = sub(point, middle);
            let (a, b, c) = (dot(v, v), dot(v, m), dot(m, m) - far * far);
            let disc = b * b - a * c;
            let most = if disc > 0.0 && a > 0.0 { (-b + disc.sqrt()) / a } else { 1.0 };
            k = k.min(most.max(1.0));
        }
        Pose { eye: add(point, mul(v, k)), ..*self }
    }

    pub fn fitted(&self, l: &Lens, middle: V, radius: f64) -> Pose {
        let w = if l.w.is_finite() && l.w > 0.0 { l.w } else { 1.0 };
        let h = if l.h.is_finite() && l.h > 0.0 { l.h } else { 1.0 };
        let scale = if l.scale.is_finite() && l.scale > 0.0 { l.scale } else { lens_scale() };
        let radius = if radius.is_finite() && radius > 0.0 { radius } else { 1.0 };
        let half = (scale * (w / h).min(1.0)).atan();
        let (_, _, f) = self.axes();
        Pose { eye: sub(middle, mul(f, radius / half.sin().max(1e-6) * 1.05)), ..*self }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Framing {
    pose: Pose,
    about: V,
    scale: f64,
}

impl Framing {
    fn toward(self, to: Self, s: f64) -> Self {
        if s <= 0.0 {
            return self;
        }
        if s >= 1.0 {
            return to;
        }
        // Rotate both views about their own subjects before blending the framing.
        // A straight line between opposite eyes cuts through the model.
        let turn = (to.pose.yaw - self.pose.yaw + 180.0).rem_euclid(360.0) - 180.0;
        let tilt = to.pose.pitch - self.pose.pitch;
        let a = self.pose.turned(self.about, turn * s, tilt * s);
        let b = to.pose.turned(to.about, turn * (s - 1.0), tilt * (s - 1.0));
        let mix = |u, v| add(u, mul(sub(v, u), s));
        Self { pose: Pose { eye: mix(a.eye, b.eye), ..a }, about: mix(self.about, to.about), scale: self.scale + (to.scale - self.scale) * s }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Nothing,
    Turn(V),
    Slide(f64),
}

pub struct Nav {
    pub pose: Pose,
    pub lens: Lens,
    pub middle: V,
    pub radius: f64,
    pub hold: Hold,
    pub cursor: (f64, f64),
    pub dpi: f64,
    pub about: V,
    zoom: Option<(V, f64)>,
    fly: Option<(Framing, Framing, f64)>,
    last_view: Option<Framing>,
    cap: Option<([f64; 6], V)>,
    cap_axes: [f64; 6],
    cap_rotate: bool,
}

impl Nav {
    pub fn new(lo: V, hi: V, w: f64, h: f64) -> Nav {
        let (middle, radius) = sanitize_bounds(lo, hi);
        let w = if w.is_finite() && w > 0.0 { w } else { 1.0 };
        let h = if h.is_finite() && h > 0.0 { h } else { 1.0 };
        let lens = Lens { w, h, scale: lens_scale() };
        let pose = Pose { eye: middle, yaw: -55.0, pitch: 30.0 }.fitted(&lens, middle, radius);
        Nav {
            pose,
            lens,
            middle,
            radius,
            hold: Hold::Nothing,
            cursor: (w / 2.0, h / 2.0),
            dpi: 1.0,
            about: middle,
            zoom: None,
            fly: None,
            last_view: None,
            cap: None,
            cap_axes: [0.0; 6],
            cap_rotate: true,
        }
    }

    pub fn bounds(&mut self, lo: V, hi: V) {
        if !lo.iter().chain(&hi).all(|v| v.is_finite()) {
            return;
        }
        (self.middle, self.radius) = sanitize_bounds(lo, hi);
    }

    pub fn point(&self, hit: Option<V>) -> V {
        self.point_at(self.cursor, hit)
    }

    pub fn point_at(&self, at: (f64, f64), hit: Option<V>) -> V {
        hit.unwrap_or_else(|| {
            let (_, _, f) = self.pose.axes();
            let z = dot(sub(self.middle, self.pose.eye), f);
            let d = self.pose.ray(&self.lens, at.0, at.1);
            add(self.pose.eye, mul(d, if z > 0.0 { z } else { self.radius }))
        })
    }

    pub fn resize(&mut self, w: f64, h: f64) {
        if w.is_finite() && w > 0.0 && h.is_finite() && h > 0.0 {
            self.lens.w = w;
            self.lens.h = h;
        }
    }

    pub fn press(&mut self, slide: bool, hit: Option<V>) {
        self.fly = None;
        self.zoom = None;
        let p = self.point(hit);
        self.about = p;
        self.hold = if slide { Hold::Slide(self.pose.project(&self.lens, p).2) } else { Hold::Turn(p) };
    }

    pub fn release(&mut self) {
        self.hold = Hold::Nothing;
    }

    pub fn cursor_to(&mut self, x: f64, y: f64) -> bool {
        if !(x.is_finite() && y.is_finite()) {
            return false;
        }
        let (dx, dy) = (x - self.cursor.0, y - self.cursor.1);
        self.cursor = (x, y);
        let dpi = if self.dpi.is_finite() && self.dpi > 0.0 { self.dpi } else { 1.0 };
        match self.hold {
            Hold::Nothing => return false,
            Hold::Turn(p) => self.pose = self.pose.turned(p, -dx * TURN_DEG_PER_PX / dpi, dy * TURN_DEG_PER_PX / dpi),
            Hold::Slide(depth) => self.pose = self.pose.slid(&self.lens, depth, dx, dy),
        }
        true
    }

    pub fn zooming(&self) -> bool {
        self.zoom.is_some()
    }

    pub fn wheel(&mut self, notches: f64, again: bool, hit: Option<V>) {
        if !notches.is_finite() {
            return;
        }
        self.fly = None;
        let left = self.zoom.map_or(0.0, |z| z.1);
        let p = match self.zoom {
            Some((p, _)) if !again => p,
            _ => self.point(hit),
        };
        self.about = p;
        self.zoom = Some((p, left + notches * (1.0 - NOTCH).ln()));
    }

    pub fn fit(&mut self, home: bool) {
        let mut to = self.pose;
        if home {
            (to.yaw, to.pitch) = (-55.0, 30.0);
        }
        self.fly_to(to.fitted(&self.lens, self.middle, self.radius), self.middle);
    }

    pub fn centre(&self) -> (f64, f64) {
        (0.5 * self.lens.w, 0.5 * self.lens.h)
    }

    pub fn cap_starts(&self, axes: [f64; 6]) -> bool {
        self.cap.is_none() && cap_speeds(axes, self.cap_rotate) != [0.0; 6]
    }

    pub fn cap_moving(&self) -> bool {
        self.cap.is_some()
    }

    pub fn cap_to(&mut self, a: [f64; 6], hit: Option<V>) {
        self.cap_axes = a;
        let s = cap_speeds(a, self.cap_rotate);
        if s == [0.0; 6] {
            self.cap = None;
            return;
        }
        (self.fly, self.zoom) = (None, None);
        let p = match self.cap {
            Some((_, p)) => p,
            None => self.point_at(self.centre(), hit),
        };
        self.about = p;
        self.cap = Some((s, p));
    }

    pub fn lock_rotation(&mut self, hit: Option<V>) {
        self.cap_rotate = !self.cap_rotate;
        self.cap_to(self.cap_axes, hit);
    }

    pub fn lock_starts_cap(&self) -> bool {
        self.cap.is_none() && cap_speeds(self.cap_axes, !self.cap_rotate) != [0.0; 6]
    }

    pub fn view(&mut self, yaw: f64, pitch: f64, hit: Option<V>) {
        if !(yaw.is_finite() && pitch.is_finite()) {
            return;
        }
        let p = self.point_at(self.centre(), hit);
        let mut to = Pose { yaw, pitch: pitch.clamp(-STEEPEST, STEEPEST), ..self.pose };
        // Measuring the distance again from a rotated eye can change its last bit.
        let current = Framing { pose: self.pose, about: self.about, scale: self.lens.scale };
        if let Some(last) = self.last_view
            && last == self.fly.map_or(current, |(_, target, _)| target)
            && last.about == p
            && last.scale == self.lens.scale
            && (last.pose.yaw, last.pose.pitch) == (yaw, to.pitch)
        {
            self.zoom = None;
            return;
        }
        let (_, _, f) = to.axes();
        to.eye = sub(p, mul(f, len(sub(p, self.pose.eye))));
        let target = Framing { pose: to, about: p, scale: self.lens.scale };
        if !self.fly.is_some_and(|(_, dest, _)| dest == target) {
            self.about = p;
            self.fly_to(to, p);
        }
        self.last_view = Some(target);
    }

    pub fn put(&mut self, pose: Pose, about: V) {
        if !(finite_pose(pose) && about.iter().all(|v| v.is_finite())) {
            return;
        }
        (self.zoom, self.fly) = (None, None);
        self.pose = Pose { pitch: pose.pitch.clamp(-STEEPEST, STEEPEST), ..pose };
        self.about = about;
    }

    pub fn fly_to(&mut self, to: Pose, about: V) {
        self.fly_with_lens(to, about, self.lens.scale);
    }

    /// Whether this starts a new flight. Repeating a destination keeps the original arrival time.
    pub(super) fn fly_with_lens(&mut self, to: Pose, about: V, scale: f64) -> bool {
        if !(finite_pose(to) && about.iter().all(|v| v.is_finite()) && scale.is_finite() && scale > 0.0) {
            return false;
        }
        self.zoom = None;
        let from = Framing { pose: self.pose, about: self.about, scale: self.lens.scale };
        let pose = Pose { pitch: to.pitch.clamp(-STEEPEST, STEEPEST), ..to };
        let to = Framing { pose, about, scale };
        if self.fly.is_some_and(|(_, target, _)| target == to) {
            return false;
        }
        self.last_view = None;
        if from.pose == pose && from.scale == scale {
            // A click can change the pivot without changing the picture.
            self.about = about;
            self.fly = None;
            return false;
        }
        self.fly = Some((from, to, 0.0));
        true
    }

    fn cap_step(&mut self, s: [f64; 6], p: V, dt: f64) -> V {
        let (r, u, _) = self.pose.axes();
        let d = len(sub(p, self.pose.eye));
        let h = 2.0 * d * self.lens.scale;
        let shift = mul(sub(mul(r, s[0]), mul(u, s[1])), -CAP.slide * h * dt);
        let p = add(p, shift);
        self.pose.eye = add(self.pose.eye, shift);
        self.pose = self.pose.zoomed(p, (CAP.zoom * s[2] * dt).exp(), NEAR, self.middle, FAR_RADII * self.radius);
        self.pose = self.pose.turned(p, (CAP.turn * s[5] * dt).to_degrees(), (CAP.turn * s[3] * dt).to_degrees());
        p
    }

    pub fn gliding(&self) -> bool {
        self.zoom.is_some() || self.fly.is_some() || self.cap.is_some()
    }

    pub fn moving(&self) -> bool {
        self.gliding() || self.hold != Hold::Nothing
    }

    pub fn tick(&mut self, dt: f64) -> bool {
        if !(dt.is_finite() && dt > 0.0) {
            return false;
        }
        let mut moved = false;
        if let Some((p, left)) = self.zoom {
            let take = left * (1.0 - (-dt / ZOOM_TAU).exp());
            let rest = left - take;
            let (take, rest) = if rest.abs() < 0.01 * NOTCH { (left, 0.0) } else { (take, rest) };
            self.pose = self.pose.zoomed(p, take.exp(), NEAR, self.middle, FAR_RADII * self.radius);
            self.zoom = (rest != 0.0).then_some((p, rest));
            moved = true;
        }
        if let Some((from, to, t)) = self.fly {
            let t = t + dt;
            let s = (t / FLY).min(1.0);
            let frame = from.toward(to, s * s * (3.0 - 2.0 * s));
            self.pose = frame.pose;
            self.about = frame.about;
            self.lens.scale = frame.scale;
            self.fly = (s < 1.0).then_some((from, to, t));
            moved = true;
        }
        if let Some((s, p)) = self.cap {
            let p = self.cap_step(s, p, dt.min(CAP_DT));
            self.cap = Some((s, p));
            moved = true;
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> Lens {
        Lens { w: 1600.0, h: 1000.0, scale: lens_scale() }
    }
    fn pose() -> Pose {
        Pose { eye: [900.0, -1300.0, 800.0], yaw: -55.0, pitch: 30.0 }
    }
    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} against {b}");
    }

    #[test]
    fn a_point_projects_to_where_its_ray_came_from() {
        let (l, p) = (lens(), pose());
        for (x, y, t) in [(0.5, 0.5, 300.0), (1599.5, 999.5, 2000.0), (801.0, 77.0, 3.0)] {
            let (sx, sy, z) = p.project(&l, p.along(&l, x, y, t));
            close(sx, x, 1e-9);
            close(sy, y, 1e-9);
            assert!(z > 0.0 && z <= t);
        }
    }

    #[test]
    fn the_axes_are_near_reals() {
        let (r, u, f) = pose().axes();
        for (a, b) in [(r, u), (u, f), (r, f)] {
            close(dot(a, b), 0.0, 1e-12);
        }
        for a in [r, u, f] {
            close(len(a), 1.0, 1e-12);
        }
        close(r[2], 0.0, 0.0);
        assert!(u[2] > 0.0, "up is up");
    }

    #[test]
    fn turning_keeps_the_picked_point_where_it_is_on_the_screen() {
        let (l, mut p) = (lens(), pose());
        let (x, y) = (1234.0, 321.0);
        let pivot = p.along(&l, x, y, 1700.0);
        for i in 0..2000 {
            let a = i as f64 * 0.01;
            p = p.turned(pivot, 0.9 * a.cos(), 0.7 * (0.37 * a).sin() + 0.1);
            let (sx, sy, z) = p.project(&l, pivot);
            close(sx, x, 1e-6);
            close(sy, y, 1e-6);
            close(len(sub(pivot, p.eye)), 1700.0, 1e-6);
            assert!(z > 0.0);
        }
        assert!(p.pitch <= STEEPEST);
    }

    #[test]
    fn fitting_after_a_click_restores_the_pivot_without_a_flight() {
        let mut n = Nav::new([-10.0; 3], [10.0; 3], 800.0, 600.0);
        n.press(false, Some([3.0; 3]));
        n.release();
        n.fit(true);
        assert_eq!(n.about, n.middle);
        assert!(!n.gliding());
    }

    #[test]
    fn lens_changes_glide_and_resume_from_the_displayed_scale() {
        let mut n = Nav::new([-10.0; 3], [10.0; 3], 800.0, 600.0);
        let scale = n.lens.scale;
        n.fly_with_lens(n.pose, n.middle, scale * 2.0);
        assert_eq!(n.lens.scale, scale);
        n.tick(FLY / 2.0);
        close(n.lens.scale, scale * 1.5, 1e-9);
        let target = n.pose;
        n.fly_with_lens(target, n.middle, scale);
        n.tick(FLY / 2.0);
        close(n.lens.scale, scale * 1.25, 1e-9);
        assert!(!n.fly_with_lens(target, n.middle, scale));
        n.tick(FLY / 2.0);
        assert_eq!(n.lens.scale, scale);
        assert!(!n.fly_with_lens(target, n.middle, scale));
        assert!(!n.gliding());
    }

    #[test]
    fn opposite_views_orbit_the_subject_at_constant_distance() {
        let mut n = Nav::new([-10.0; 3], [10.0; 3], 800.0, 600.0);
        n.put(Pose { eye: [0.0, -100.0, 0.0], yaw: -90.0, pitch: 0.0 }, n.middle);
        n.view(90.0, 0.0, Some(n.middle));
        for _ in 0..16 {
            assert!(n.tick(FLY / 16.0));
            let (x, y, depth) = n.pose.project(&n.lens, n.middle);
            close(x, 400.0, 1e-9);
            close(y, 300.0, 1e-9);
            close(depth, 100.0, 1e-9);
        }
        assert_eq!(n.pose.yaw, 90.0);
        assert!(!n.moving());
    }

    #[test]
    fn a_moving_focus_can_be_retargeted_and_interrupted() {
        let mut n = Nav::new([-10.0; 3], [10.0; 3], 800.0, 600.0);
        let initial = n.pose;
        n.fly_to(Pose { eye: [0.0, 300.0, 0.0], yaw: 90.0, pitch: 0.0 }, [0.0, 100.0, 0.0]);
        n.tick(FLY / 2.0);
        assert_eq!(n.about, [0.0, 50.0, 0.0]);
        let halfway = n.pose;
        n.fly_to(initial, n.middle);
        assert_eq!(n.pose, halfway);
        n.press(false, Some(n.about));
        assert!(!n.tick(FLY));
        assert_eq!(n.pose, halfway);
    }

    #[test]
    fn turning_follows_the_hand() {
        let l = lens();
        let mut n = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
        let pivot = n.middle;
        let nearer = add(pivot, mul(sub(n.pose.eye, pivot), 0.1));
        let before = n.pose.project(&l, nearer);
        n.cursor = (800.0, 500.0);
        n.press(false, Some(pivot));
        n.cursor_to(830.0, 520.0);
        let after = n.pose.project(&l, nearer);
        assert!(after.0 > before.0 && after.1 > before.1, "{before:?} to {after:?}");
    }

    #[test]
    fn sliding_keeps_the_grabbed_point_under_the_cursor() {
        let l = lens();
        let mut n = Nav::new([-400.0, -300.0, 0.0], [400.0, 300.0, 700.0], l.w, l.h);
        n.cursor = (500.0, 400.0);
        let grabbed = n.pose.along(&l, 500.0, 400.0, 900.0);
        n.press(true, Some(grabbed));
        for (x, y) in [(510.0, 400.0), (900.0, 130.0), (20.0, 990.0), (1599.0, 3.0)] {
            assert!(n.cursor_to(x, y));
            let (sx, sy, _) = n.pose.project(&l, grabbed);
            close(sx, x, 1e-6);
            close(sy, y, 1e-6);
        }
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor_and_stops_short_of_it() {
        let l = lens();
        let mut n = Nav::new([-400.0, -300.0, 0.0], [400.0, 300.0, 700.0], l.w, l.h);
        n.cursor = (1100.0, 250.0);
        let point = n.pose.along(&l, 1100.0, 250.0, 1500.0);
        for _ in 0..60 {
            n.wheel(1.0, false, Some(point));
            for _ in 0..4 {
                n.tick(1.0 / 60.0);
                let (sx, sy, _) = n.pose.project(&l, point);
                close(sx, 1100.0, 1e-6);
                close(sy, 250.0, 1e-6);
                assert!(len(sub(point, n.pose.eye)) >= NEAR - 1e-9);
            }
        }
        for _ in 0..60 {
            n.tick(1.0 / 60.0);
        }
        assert!(!n.moving());
        close(len(sub(point, n.pose.eye)), NEAR, 1e-9);
        for _ in 0..80 {
            n.wheel(-1.0, false, None);
            for _ in 0..4 {
                n.tick(1.0 / 60.0);
                let (sx, sy, _) = n.pose.project(&l, point);
                close(sx, 1100.0, 1e-5);
                close(sy, 250.0, 1e-5);
            }
        }
        close(len(sub(n.pose.eye, n.middle)), FAR_RADII * n.radius, 1e-6);
    }

    #[test]
    fn one_notch_is_one_notch_however_the_frames_fall() {
        let l = lens();
        let point = [0.0, 0.0, 350.0];
        let run = |dt: f64| {
            let mut n = Nav::new([-400.0, -300.0, 0.0], [400.0, 300.0, 700.0], l.w, l.h);
            let d0 = len(sub(point, n.pose.eye));
            n.wheel(1.0, false, Some(point));
            while n.moving() {
                n.tick(dt);
            }
            len(sub(point, n.pose.eye)) / d0
        };
        close(run(1.0 / 240.0), 1.0 - NOTCH, 1e-12);
        close(run(1.0 / 30.0), 1.0 - NOTCH, 1e-12);
    }

    #[test]
    fn over_empty_space_a_move_is_about_the_cursors_ray_at_the_models_depth() {
        let l = lens();
        let mut n = Nav::new([-400.0, -300.0, 0.0], [400.0, 300.0, 700.0], l.w, l.h);
        n.cursor = (30.0, 40.0);
        let p = n.point(None);
        let (sx, sy, z) = n.pose.project(&l, p);
        close(sx, 30.0, 1e-6);
        close(sy, 40.0, 1e-6);
        close(z, n.pose.project(&l, n.middle).2, 1e-6);
    }

    #[test]
    fn fitting_puts_the_whole_ball_in_the_picture_whatever_its_shape() {
        for (w, h) in [(1600.0, 1000.0), (500.0, 1400.0), (3840.0, 2160.0)] {
            let l = Lens { w, h, scale: lens_scale() };
            let mut n = Nav::new([-400.0, -300.0, 0.0], [400.0, 300.0, 700.0], w, h);
            n.pose = n.pose.turned(n.middle, 77.0, -50.0).zoomed(n.middle, 0.1, NEAR, n.middle, 1e9);
            n.fit(false);
            while n.moving() {
                n.tick(1.0 / 60.0);
            }
            let (yaw, pitch) = (n.pose.yaw, n.pose.pitch);
            close(pitch, -20.0, 1e-9);
            close(yaw, 22.0, 1e-9);
            let d = len(sub(n.middle, n.pose.eye));
            let ball = (n.radius / d).asin();
            let half_v = l.scale.atan();
            let half_h = (l.scale * w / h).atan();
            assert!(ball < half_v.min(half_h) && ball > 0.9 * half_v.min(half_h));
            let (sx, sy, _) = n.pose.project(&l, n.middle);
            close(sx, w / 2.0, 1e-6);
            close(sy, h / 2.0, 1e-6);
        }
    }

    #[test]
    fn the_model_follows_the_cap() {
        let l = lens();
        let start = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
        let pivot = start.middle;
        let nearer = add(pivot, mul(sub(start.pose.eye, pivot), 0.1));
        let push = |k: usize, v: f64, secs: f64| {
            let mut n = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
            let mut a = [0.0; 6];
            a[k] = v;
            n.cap_to(a, Some(pivot));
            let mut t = 0.0;
            while t < secs - 1e-9 {
                n.tick(1.0 / 60.0);
                t += 1.0 / 60.0;
            }
            n
        };
        let before = start.pose.project(&l, pivot);
        let d0 = len(sub(pivot, start.pose.eye));
        let n = push(0, 1.0, 0.1);
        let after = n.pose.project(&l, pivot);
        close(after.0 - before.0, 0.5 * l.h, 1e-6 * l.h);
        close(after.1, before.1, 1e-6);
        assert!(push(1, -1.0, 0.1).pose.project(&l, pivot).1 < before.1);
        close(len(sub(pivot, push(2, -1.0, 0.1).pose.eye)), d0 * (-0.4f64).exp(), 1e-6 * d0);
        assert!(len(sub(pivot, push(2, 1.0, 0.1).pose.eye)) > d0);
        let n = push(5, 1.0, 0.1);
        close(n.pose.yaw - start.pose.yaw, 0.7f64.to_degrees(), 1e-6);
        let (a, b) = (sub(start.pose.eye, pivot), sub(n.pose.eye, pivot));
        assert!(a[0] * b[1] - a[1] * b[0] > 0.0);
        let p = n.pose.project(&l, pivot);
        close(p.0, before.0, 1e-6);
        close(p.1, before.1, 1e-6);
        close(len(b), d0, 1e-6 * d0);
        assert!(push(3, 1.0, 0.1).pose.pitch > start.pose.pitch);
        close(push(5, 0.5, 0.1).pose.yaw - start.pose.yaw, 0.7f64.to_degrees() * (0.45f64 / 0.95).powf(1.5), 1e-6);
        assert_eq!(push(4, 1.0, 0.1).pose, start.pose);
        assert_eq!(cap_speeds([0.04, -0.04, 0.0, 0.0, 0.0, 0.0], true), [0.0; 6]);
        assert!(!push(0, 0.04, 0.1).cap_moving());
        assert_eq!(cap_speeds([0.0, 0.0, 0.5, 1.0, 1.0, 1.0], false), [0.0, 0.0, cap_speeds([0.0, 0.0, 0.5, 0.0, 0.0, 0.0], true)[2], 0.0, 0.0, 0.0]);
        let mut n = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
        n.cap_to([0.0, 0.0, 0.0, 0.0, 0.0, 0.5], Some(nearer));
        n.tick(0.02);
        n.cap_to([0.0, 0.0, 0.0, 0.3, 0.0, 0.8], Some(pivot));
        n.tick(0.02);
        assert_eq!(n.about, nearer);
        let q = n.pose.project(&l, nearer);
        let q0 = start.pose.project(&l, nearer);
        close(q.0, q0.0, 1e-6);
        close(q.1, q0.1, 1e-6);
        n.cap_to([0.0; 6], None);
        assert!(!n.moving() && !n.tick(0.1));
    }

    #[test]
    fn the_lock_applies_to_a_cap_already_held() {
        let l = lens();
        let mut n = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
        n.cap_to([0.0, 0.0, 0.0, 0.0, 0.0, 1.0], Some(n.middle));
        n.tick(0.05);
        let turned = n.pose.yaw;
        assert!(!n.lock_starts_cap());
        n.lock_rotation(None);
        n.tick(0.05);
        assert_eq!(n.pose.yaw, turned, "locked, a held twist still turns the model");
        assert!(!n.moving());
        assert!(n.lock_starts_cap());
        n.lock_rotation(Some(n.middle));
        n.tick(0.05);
        close(n.pose.yaw - turned, (CAP.turn * 0.05f64).to_degrees(), 1e-6);
    }

    #[test]
    fn a_view_button_turns_about_the_middle() {
        let l = lens();
        let mut n = Nav::new([-100.0; 3], [100.0; 3], l.w, l.h);
        let p = [10.0, 5.0, 0.0];
        let d = len(sub(p, n.pose.eye));
        n.view(-90.0, 88.8, Some(p));
        n.tick(FLY / 2.0);
        n.view(-90.0, 88.8, Some(p));
        n.tick(FLY / 2.0);
        assert!(!n.gliding());
        n.view(-90.0, 88.8, Some(p));
        assert!(!n.gliding());
        assert_eq!((n.pose.yaw, n.pose.pitch), (-90.0, 88.8));
        close(len(sub(p, n.pose.eye)), d, 1e-9 * d);
        let c = n.pose.project(&l, p);
        close(c.0, 0.5 * l.w, 1e-6);
        close(c.1, 0.5 * l.h, 1e-6);
    }

    #[test]
    fn non_finite_and_degenerate_inputs_never_poison_camera_state() {
        // NaN, Inf, zero-volume, and zero-size viewport bounds stay finite.
        for (lo, hi, w, h) in [
            ([f64::NAN; 3], [10.0; 3], 800.0, 600.0),
            ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3], 0.0, -5.0),
            ([5.0; 3], [5.0; 3], f64::NAN, 600.0),
            ([10.0; 3], [-10.0; 3], 800.0, 600.0),
        ] {
            let n = Nav::new(lo, hi, w, h);
            assert!(n.pose.eye.iter().all(|v| v.is_finite()), "{:?}", n.pose);
            assert!(n.radius.is_finite() && n.radius > 0.0, "radius {}", n.radius);
            assert!(n.lens.w.is_finite() && n.lens.w > 0.0 && n.lens.h.is_finite() && n.lens.h > 0.0);
        }

        // Exact ±90 deg pitch must produce an orthonormal finite basis (no 0/0 NaN).
        for pitch in [-90.0, 90.0] {
            let (r, u, f) = Pose { eye: [0.0; 3], yaw: 35.0, pitch }.axes();
            for v in [r, u, f] {
                assert!(v.iter().all(|x| x.is_finite()), "pitch {pitch}: {v:?}");
                close(len(v), 1.0, 1e-12);
            }
            close(dot(r, f), 0.0, 1e-12);
            close(dot(u, f), 0.0, 1e-12);
        }

        // Zooming at zero distance or with non-finite k leaves pose intact.
        let p = Pose { eye: [1.0, 2.0, 3.0], yaw: 0.0, pitch: 0.0 };
        assert_eq!(p.zoomed([1.0, 2.0, 3.0], 0.5, NEAR, [0.0; 3], 100.0), p);
        assert_eq!(p.zoomed([0.0; 3], f64::NAN, NEAR, [0.0; 3], 100.0), p);
        assert_eq!(p.zoomed([0.0; 3], -1.0, NEAR, [0.0; 3], 100.0), p);

        // Non-finite interactions and negative/NaN ticks are ignored cleanly.
        let mut n = Nav::new([-10.0; 3], [10.0; 3], 800.0, 600.0);
        let before = n.pose;
        assert!(!n.cursor_to(f64::NAN, 10.0));
        n.wheel(f64::INFINITY, true, None);
        n.view(f64::NAN, 0.0, None);
        n.put(Pose { eye: [f64::INFINITY, 0.0, 0.0], yaw: 0.0, pitch: 0.0 }, [0.0; 3]);
        n.cap_to([f64::NAN, f64::INFINITY, 0.0, 0.0, 0.0, 0.0], None);
        n.bounds([f64::NAN; 3], [10.0; 3]);
        n.resize(0.0, f64::NAN);
        assert!(!n.tick(-0.1));
        assert!(!n.tick(f64::NAN));
        assert_eq!(n.pose, before);
        assert_eq!((n.lens.w, n.lens.h), (800.0, 600.0));
    }
}
