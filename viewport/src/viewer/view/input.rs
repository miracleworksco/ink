//! What the viewer is asked: the cursor and buttons, the wheel, a SpaceMouse, the clock; and
//! what is under a pixel.

use super::pace::REST_S;
use super::{Look, Moving, Viewer};
use crate::viewer::nav::{Pose, V, add, len, mul};

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Cursor(f64, f64),
    Press { slide: bool },
    Release,
    Wheel(f64),
    Fit,
    Home,
    Resize(u32, u32),
    Dpi(f64),
    Eye(Pose),
    Lit(Option<bool>),
    Moving(Option<Moving>),
    Cap([f64; 6]),
    CapButton(u32),
    Play(Option<bool>),
    Time(f64),
    March(Option<crate::shapes::March>),
    Unpick,
}

pub const CLICK_PX: f64 = 3.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub part: String,
    pub instance: u32,
    pub at: V,
    pub sure: bool,
}

impl Picked {
    pub fn say(&self) -> String {
        format!("{}  ({:.1}, {:.1}, {:.1}) mm", self.part, self.at[0], self.at[1], self.at[2])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Fit,
    View(f64, f64),
    LockRotation,
    Nothing,
}
pub fn button(b: u32) -> Button {
    use crate::ViewPreset::*;
    let view = |p: crate::ViewPreset| Button::View(p.angles().0, p.angles().1);
    match b {
        2 => Button::Fit,
        3 => view(Top),
        4 => view(Left),
        5 => view(Right),
        6 => view(Front),
        7 => view(Bottom),
        8 => view(Back),
        11 | 12 => view(Iso),
        27 => Button::LockRotation,
        _ => Button::Nothing,
    }
}

impl Viewer {
    pub fn under(&mut self, x: f64, y: f64) -> Option<V> {
        self.under_part(x, y).map(|(p, _, _)| p)
    }

    pub(crate) fn under_part(&mut self, x: f64, y: f64) -> Option<(V, bool, Option<u32>)> {
        if self.drawn.is_none() && self.resting_frame.is_some() {
            self.finish_resting_for_pick();
        }
        let (d, model) = (self.drawn?, self.model.as_ref()?);
        if !(0.0..d.lens.w).contains(&x) || !(0.0..d.lens.h).contains(&y) {
            return None;
        }
        let px = |c: f64, of: f64, n: u32| ((c / of * n as f64).floor().max(0.0) as u64).min(n as u64 - 1);
        let (ix, iy) = (px(x, d.lens.w, d.w), px(y, d.lens.h, d.h));
        let i = iy * d.w as u64 + ix;
        let hit = model
            .pick_pixel(&self.gpu, i)
            .inspect_err(|why| {
                self.warnings.push(format!("picking a surface failed: {why}"));
            })
            .ok()?;
        let c = model.cam;
        let v3 = |a: [f32; 4]| [a[0] as f64, a[1] as f64, a[2] as f64];
        let (sx, sy) = ((2.0 * (ix as f64 + 0.5) / d.w as f64 - 1.0) * c.aspect as f64 * c.scale as f64, (1.0 - 2.0 * (iy as f64 + 0.5) / d.h as f64) * c.scale as f64);
        let dd = add(add(v3(c.fwd), mul(v3(c.right), sx)), mul(v3(c.up), sy));
        let dir = mul(dd, 1.0 / len(dd));
        let eye = v3(c.eye);
        let on_ray = |t: f64| add(eye, mul(dir, t));
        let finished = hit.flags & 4 == 0 && self.provisional.is_none();
        let near = hit.solid.map(|(t, inst)| (t, inst, hit.flags & 8 == 0)).or(hit.veil);
        let mut far = near.map(|(t, inst, sure)| (on_ray(t as f64), t as f64, finished && sure, Some(inst)));
        if d.look != Look::Plain {
            let ray = d.pose.ray(&d.lens, x, y);
            if let Some(f) = model.floor(d.pose.eye, mul(ray, 1.0 / len(ray)))
                && far.is_none_or(|a| f < a.1)
            {
                far = Some((d.pose.along(&d.lens, x, y, f), f, true, None));
            }
        }
        far.map(|(p, _, s, i)| (p, s, i))
    }

    pub fn put_eye(&mut self, pose: Pose, about: V, scale: f64, fly: bool) {
        let same_lamp = self.model.as_ref().and_then(|m| m.lamp_yaw) == Some(pose.yaw);
        let Some(nav) = self.nav.as_mut() else { return };
        if fly {
            self.dirty |= nav.fly_with_lens(pose, about, scale);
        } else {
            // Even a stationary eye can take over from a flight or change the pivot.
            let before = nav.pose;
            nav.put(pose, about);
            if nav.lens.scale != scale || nav.pose != before || !same_lamp {
                (self.dirty, self.leapt) = (true, true);
            }
            nav.lens.scale = scale;
        }
        self.aim_lamp(Some(pose.yaw));
    }

    pub fn cancel_click(&mut self) {
        self.click_from = None;
    }

    pub fn pick(&mut self, x: f64, y: f64) {
        self.picked = match self.under_part(x, y) {
            Some((at, sure, Some(i))) => {
                let i = self.model.as_ref().map_or(i, |m| m.whole(i));
                let part = self.model.as_ref().and_then(|m| m.names.get(i as usize).cloned()).unwrap_or_else(|| format!("part {i}"));
                Some(Picked { part, instance: i, at, sure })
            }
            _ => None,
        };
        self.reshow = true;
    }

    pub fn input(&mut self, input: Input) {
        let _within = self.gpu.keeper.enter();
        // A new SpaceMouse gesture picks a pivot. Ignore jitter and locked
        // axes, but keep their readings so unlocking a held cap still works.
        let cap_starts = self.nav.as_ref().is_some_and(|n| match input {
            Input::Cap(a) => n.cap_starts(a),
            Input::CapButton(b) if button(b) == Button::LockRotation => n.lock_starts_cap(),
            _ => false,
        });
        if cap_starts
            || matches!(input, Input::Wheel(_) | Input::Resize(..))
            || matches!(input, Input::CapButton(b) if matches!(button(b), Button::View(..)))
            || matches!(input, Input::Eye(p) if self.nav.as_ref().is_some_and(|n| n.pose != p))
        {
            self.cancel_resting();
        }
        if let Input::Resize(w, h) = input {
            let size = (w.max(1), h.max(1));
            if self.size != size {
                self.drawn = None;
                self.show_was = None;
                self.kept = None;
            }
            self.size = size;
            (self.dirty, self.leapt) = (true, true);
        }
        if let Input::Dpi(d) = input
            && d.is_finite()
            && d > 0.0
        {
            self.dpi = d;
        }
        if let Input::Lit(to) = input {
            self.lit = to.unwrap_or(!self.lit);
            (self.dirty, self.leapt) = (true, true);
        }
        if let Input::Play(to) = input {
            self.playing = to.unwrap_or(!self.playing) && self.model.as_ref().is_some_and(|m| m.span().is_some());
            self.dirty = true;
        }
        if let Input::Time(t) = input
            && t.is_finite()
            && self.time != t
        {
            self.time = t;
            self.dirty = true;
            self.come_to();
            self.sought |= self.playing;
        }
        if let Input::March(to) = input
            && let Some(m) = self.model.as_mut()
            && let Some(now) = m.passes.march()
        {
            use crate::shapes::March;
            let asked = m.passes.wanted().unwrap_or(now);
            let next = to.unwrap_or(if asked == March::Sampling { March::Proving } else { March::Sampling });
            if m.passes.set_march(&self.gpu.device, next) {
                m.make_moving(&self.gpu);
                if next != now {
                    (self.dirty, self.leapt) = (true, true);
                }
            } else if let Some((_, _, of)) = m.passes.preparing() {
                self.warnings.push(format!("the {} march asked for at {:.3} s: its {of} shaders being made", next.name(), self.born.elapsed().as_secs_f64()));
            }
        }
        if let Input::Unpick = input {
            self.reshow |= self.picked.take().is_some();
        }
        if let Input::Moving(to) = input {
            self.moving_look = to.unwrap_or(match self.moving_look {
                Moving::Draft | Moving::Always => Moving::Real,
                Moving::Real => Moving::Draft,
            });
        }
        if self.dirty || self.resting_frame.as_ref().is_some_and(|r| r.picture.drawn.look != self.look(false)) {
            self.cancel_resting();
        }
        let Some(cursor) = self.nav.as_ref().map(|n| n.cursor) else { return };
        let centre = self.nav.as_ref().unwrap().centre();
        let hit = match input {
            Input::Press { .. } => self.under(cursor.0, cursor.1),
            Input::Wheel(_) if !self.zoom_kept(cursor) => self.under(cursor.0, cursor.1),
            _ if cap_starts => self.under(centre.0, centre.1),
            Input::CapButton(b) if matches!(button(b), Button::View(..)) => self.under(centre.0, centre.1),
            _ => None,
        };
        let again = !self.zoom_kept(cursor);
        match input {
            Input::Press { slide: false } => self.click_from = Some(cursor),
            Input::Press { slide: true } => self.click_from = None,
            Input::Cursor(x, y) if self.click_from.is_some_and(|c| (x - c.0).hypot(y - c.1) > CLICK_PX * self.dpi) => self.click_from = None,
            Input::Release if self.click_from.take().is_some() => self.pick(cursor.0, cursor.1),
            _ => {}
        }
        let nav = self.nav.as_mut().unwrap();
        match input {
            Input::Cursor(x, y) => self.dirty |= nav.cursor_to(x, y),
            Input::Press { slide } => nav.press(slide, hit),
            Input::Release => nav.release(),
            Input::Wheel(n) => {
                nav.wheel(n, again, hit);
                if again {
                    self.zoom_from = cursor;
                }
            }
            Input::Fit => nav.fit(false),
            Input::Home => {
                nav.fit(true);
                self.aim_lamp(None);
            }
            Input::Resize(..) => nav.resize(self.size.0 as f64, self.size.1 as f64),
            Input::Dpi(d) if d.is_finite() && d > 0.0 => nav.dpi = d,
            Input::Dpi(_) => {}
            Input::Eye(p) => {
                if p.eye.iter().chain([&p.yaw, &p.pitch]).all(|v| v.is_finite()) && nav.pose != p {
                    nav.pose = p;
                    (self.dirty, self.leapt) = (true, true);
                    self.aim_lamp(None);
                }
            }
            Input::Lit(_) | Input::Moving(_) | Input::Play(_) | Input::Time(_) | Input::March(_) | Input::Unpick => {}
            Input::Cap(a) => {
                self.dirty |= cap_starts || nav.cap_moving();
                nav.cap_to(a, hit);
            }
            Input::CapButton(b) => match button(b) {
                Button::Fit => nav.fit(false),
                Button::View(yaw, pitch) => {
                    nav.view(yaw, pitch, hit);
                    self.aim_lamp(Some(yaw));
                }
                Button::LockRotation => {
                    self.dirty |= cap_starts || nav.cap_moving();
                    nav.lock_rotation(hit);
                }
                Button::Nothing => {}
            },
        }
        if self.dirty || !self.still() {
            self.cancel_resting();
        }
    }

    fn zoom_kept(&self, cursor: (f64, f64)) -> bool {
        let far = (cursor.0 - self.zoom_from.0).hypot(cursor.1 - self.zoom_from.1);
        self.nav.as_ref().is_some_and(|n| n.zooming()) && far <= 3.0 * self.dpi
    }

    pub fn tick(&mut self, dt: f64) {
        if !(dt.is_finite() && dt >= 0.0) {
            return;
        }
        let _within = self.gpu.keeper.enter();
        if let (true, Some((t0, t1, _))) = (self.playing, self.model.as_ref().and_then(|m| m.span())) {
            self.time = crate::motion::play(self.time, dt, (t0, t1));
            self.dirty = true;
        }
        let dt = dt.min(0.1);
        self.asked = self.asked.map(|s| s + dt);
        // (Where no time passes there is no hand.)
        if dt == 0.0 || self.asked.is_some_and(|s| s >= REST_S) {
            self.stop_sliding();
        }
        if let Some(n) = &mut self.nav {
            self.dirty |= n.tick(dt);
            if self.rested == Some(n.pose) {
                self.rest += dt;
            } else {
                (self.rest, self.rested) = (0.0, Some(n.pose));
            }
        }
        if self.dirty || !self.still() {
            self.cancel_resting();
        }
    }
}
