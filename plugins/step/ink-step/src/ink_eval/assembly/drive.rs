//! Build the belt from Ink's evaluated route and tooth phase.
use super::super::*;
#[cfg(test)]
use {solidcore_ops::measure::PointClass, std::f64::consts::TAU};

#[cfg(test)]
/// Probe a pulley's rim on the belt plane to find its tooth-land angular datum (degrees from +x,
/// modulo 360/teeth). Std pulleys have a land centered on +x (`datum == 0.0`). `None` where no tooth can be read:
/// that is not a tooth at 0.
fn probe_pulley_datum(body: &Body, [teeth_n, r, z, half_width]: [f64; 4]) -> Option<f64> {
    let step = TAU / teeth_n;
    const SAMPLES: usize = 64;
    let mut read = Vec::new();
    for off in [0.0, 0.5, -0.5] {
        for k in 0..8 {
            let tooth = (k as f64 * teeth_n / 8.0).floor();
            // Asked together: each call to a body makes its search structures anew. A point it cannot place spoils the tooth.
            let metal = |angles: &[f64]| -> Option<Vec<bool>> {
                let at = |a: &f64| {
                    let a = a + tooth * step;
                    [r * a.cos(), r * a.sin(), z + off * half_width]
                };
                crate::step_io::classify_each(body, &angles.iter().map(at).collect::<Vec<_>>()).into_iter().map(|c| Some(c? == PointClass::Inside)).collect()
            };
            let at = |j: usize| j as f64 * step / SAMPLES as f64;
            let Some(solid) = metal(&(0..SAMPLES).map(at).collect::<Vec<_>>()) else { continue };
            let edges: Vec<usize> = (0..SAMPLES).filter(|&j| solid[j] != solid[(j + 1) % SAMPLES]).collect();
            let [e0, e1] = edges[..] else { continue };
            // Where it changes between two samples, a 64th as closely each time.
            let edge = |j: usize| {
                let (mut lo, mut width) = (at(j), step / SAMPLES as f64);
                for _ in 0..5 {
                    width /= SAMPLES as f64;
                    let within = metal(&(1..SAMPLES).map(|k| lo + k as f64 * width).collect::<Vec<_>>())?;
                    lo += within.iter().take_while(|&&m| m == solid[j]).count() as f64 * width;
                }
                Some(lo + 0.5 * width)
            };
            let (Some(a), Some(b)) = (edge(e0), edge(e1)) else { continue };
            let (rise, fall) = if solid[(e0 + 1) % SAMPLES] { (a, b) } else { (b - step, a) };
            let whole = 360.0 / teeth_n;
            let land = (0.5 * (rise + fall)).to_degrees().rem_euclid(whole);
            let land = if land < 1e-7 * whole || whole - land < 1e-7 * whole { 0.0 } else { land };
            // A tooth a set screw's hole has cut into reads off its middle: two teeth must agree.
            if read.iter().any(|&other: &f64| (other - land).abs() < 1e-6 * whole) {
                return Some(land);
            }
            read.push(land);
        }
    }
    read.first().copied()
}

impl InkEvaluator {
    fn call_std(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        let f = self.std_value(name).ok_or_else(|| EvalError::Runtime(format!("std has no '{name}'")))?;
        self.call_value(&f, args, cur_file)
    }

    pub(in crate::ink_eval) fn draw_belt(&mut self, name: &str, solved: &Val, file: &Path) -> Result<SolidVal, EvalError> {
        let invalid = || EvalError::Runtime(format!("invalid belt construction for {name}"));
        let Val::Vec(args) = solved else { return Err(invalid()) };
        let [Val::Vec(route), width, shift, profile] = args.as_slice() else { return Err(invalid()) };
        let made = match route.as_slice() {
            [Val::Str(k), start, circles, end] if k == "route" => {
                self.call_std("belt-route", vec![profile.clone(), start.clone(), circles.clone(), end.clone(), width.clone(), shift.clone()], file)
            }
            [Val::Str(k), circles] if k == "held" => {
                let path = self.call_std("belt-loop-path", vec![circles.clone()], file)?;
                self.call_std("belt-along", vec![profile.clone(), path, width.clone(), Val::Num(1., false), shift.clone()], file)
            }
            [Val::Str(k), circles, teeth] if k == "loop" => {
                self.call_std("sync-belt-around", vec![profile.clone(), circles.clone(), teeth.clone(), width.clone(), shift.clone()], file)
            }
            _ => return Err(invalid()),
        };
        made.and_then(|belt| match belt {
            Val::Solid(s) => Ok(s),
            Val::Opaque(r) => Err(opaque_error(r)),
            other => Err(EvalError::Refused(Refusal::new(
                "drive",
                "class-2-drive-belt",
                format!("drive '{name}' belt evaluated to non-solid value: {other:?}"),
                "Export mesh via `ink mesh`.",
            ))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(name: &str, model: &str) -> Result<ExportScene, EvalError> {
        let ink = std::env::temp_dir().join(format!("ink-step-drive-{name}-{}.ink", std::process::id()));
        fs::write(&ink, format!("(import \"std\")\n{model}")).unwrap();
        let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None);
        let _ = fs::remove_file(ink);
        scene
    }

    /// A belt is timed by this number, so a rim with no tooth to read must not read as one with a tooth at 0.
    #[test]
    fn a_rim_reads_its_tooth_or_nothing() {
        let rim = "(extrude-z (timing-teeth-2d 18 (- (sync-pitch-r 2 18) 0.254) 3 (timing-tooth-2d (get gt2-2mm \"tooth\") (get gt2-2mm \"tooth-height\") (get gt2-2mm \"back\")) 0) -4 4)";
        let read = |shape: &str| {
            let scene = scene(&shape.len().to_string(), &format!("(body p (shape {shape}))\n(assembly root (instance p p))")).unwrap_or_else(|e| panic!("{e}"));
            let body = scene.products.iter().find_map(|p| p.bodies.first()).unwrap().1.built().unwrap().clone();
            probe_pulley_datum(&body, [18.0, 18.0 / std::f64::consts::PI - 0.254 - 0.35, 0.0, 3.0])
        };
        assert_eq!(read(rim), Some(0.0));
        // One of its teeth cut into by a screw.
        let turned = read(&format!("(subtract (rotate-z {rim} -3.21) (move (cylinder-x 1.5 20) 10 0 0))")).unwrap();
        assert!((turned - 16.79).abs() < 1e-6, "{turned}");
        assert_eq!(read("(cylinder-z 5.6 8)"), None);
        assert_eq!(read("(cylinder-z 3 8)"), None);
    }

    #[test]
    fn a_mirrored_or_turned_over_wheel_still_needs_teeth() {
        for at in ["(mirror-y)", "(rot-x 180)"] {
            let stage = format!(
                "(body w (shape (cylinder-z 5 8)))\n(assembly root (instance a w (at {at})) (instance b w (at (move 30 0 0)))\n  (drive loop (timing-belt gt2-2mm 6) (pulley a 18) (pulley b 18) (teeth 48)))"
            );
            let Err(EvalError::Refused(r)) = scene("mirrored", &stage) else { panic!("{at}: not refused") };
            assert_eq!(r.category, "class-2-drive-pulley");
        }
    }
}
