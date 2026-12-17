//! Solving a setup: stepping the lattice to a steady state, or to a
//! stated spread of its means, and reading the answer.

use super::*;

/// Steps between samples of the means, at most (fewer in short intervals).
pub(crate) const STRIDE: usize = 20;

/// Observations per check interval of the averages (`stats::Averager`),
/// each its quantities' means over an eighth of it. MSER-5 needs ten
/// observations before it can call a run stationary, and cuts in whole
/// batches of five: one an interval, an open-air car (its interval 5.6 of
/// its lengths, set by the box's sound and flow) was settled within 23 of
/// its lengths but averaged only after 226.
const BLOCKS: usize = 8;

/// Retimes a solve takes at most: each brings the density spread and speed
/// back to the setup's, so more mean a flow that keeps growing.
const RETIMES: usize = 6;

/// Steps per check interval and per sample for a lattice: two of the box's
/// acoustic periods, or a twentieth of the time the flow takes to cross it
/// (by advection, or diffusion if faster) if longer.
pub(crate) fn interval(dims: [usize; 3], l: &Lattice) -> (usize, usize) {
    let span = *dims.iter().max().unwrap() as f64;
    let nu_lb = (l.tau - 0.5) / 3.0;
    let cross = (span / l.u_lb).min(span * span / nu_lb);
    let sound = 4.0 * span * 3f64.sqrt();
    let want = (2.0 * sound).max(cross / 20.0).max(64.0) as usize;
    let stride = STRIDE.min(want / 8);
    (stride * want.div_ceil(stride), stride)
}

/// An observation of the averages (`solve`), from the monitor's momentum
/// and energy and the means: per body its momentum, kinetic energy and the
/// force on its walls, per port its flow and pressure, the whole force,
/// each section's flow, each piece's force; and which entries are the
/// monitor's (the state at its read, not means).
fn observe(lb: &Lbm, mon: &gpu::Watch, means: &Means, nports: usize) -> (Vec<f64>, Vec<bool>) {
    let c = lb.lattice.c();
    let (mut x, mut at_end) = (vec![], vec![]);
    for b in 0..lb.bodies.len() {
        let (m, k, _) = mon[&(b as u32)];
        x.extend(m.map(|v| v * c).iter().chain([k * c * c].iter()).chain(means.body_force[b].iter()));
        at_end.extend([true; 4].iter().chain([false; 3].iter()));
    }
    for j in 0..nports {
        x.extend([means.flow[j], means.pressure[j]]);
    }
    x.extend(means.force);
    x.extend(&means.section_flow);
    x.extend(means.piece_force.iter().flatten());
    at_end.resize(x.len(), false);
    (x, at_end)
}

/// Solve to a steady state, judged per connected body of fluid, one rule
/// for every body, driven or not: the means over a check interval of its
/// momentum, its kinetic energy, the force on its walls and what each of
/// its ports answers (a pressure port's flow, against itself or a
/// thousandth of the body's largest port flow; another port's pressure,
/// against the spread of the body's port pressures or its dynamic pressure,
/// the larger) change by under `tol`
/// from the interval before (the first interval from the start), the
/// first three against the body's own scale, the largest it has had: its
/// rms speed and its force, at the start or at any check (a body nothing
/// drives a flow through, whose steady flow is none, against the flow's
/// speed scale, its ports against the flow's largest port flow). So a slow body
/// beside a fast one is judged on its own; a flow that coasts (uniform, in
/// a periodic box) is steady at once; and a decaying one (a cavity nothing
/// drives) is unsteady while what is left of its motion still moves
/// against the speed it started at: against its own present speed it would
/// change by the same fraction every interval, steady never or (decaying
/// slowly) at once. The lattice's flow is weakly compressible, and sound
/// rings in the box: between ports and off its walls and free-slip faces,
/// at periods up to a quarter wave along its longest side (4 L sqrt 3
/// steps), barely damped (at a box's wavelengths the viscous damping is
/// slow). A flow is steady when its means over two such periods hold
/// (`interval`). A body whose density spread passes twice
/// `density_spread` is retimed. No more than `max_steps` are run: an
/// interval the limit cuts short decides nothing. A value not finite is
/// divergence, an error.
///
/// A flow that is not steady (turbulent, shedding) is averaged instead.
/// Every check interval that is not steady gives `BLOCKS` observations
/// (its eighths' means) of each body's momentum, kinetic energy and wall
/// force and each port's flow and pressure (and the whole force); MSER-5 cuts the start's transient, and
/// the spread of what is kept comes from its integrated autocorrelation
/// time (`stats`): the averaging window opens past the cut when the run is
/// first stationary and stays open, the cell means with it
/// (`Lbm::open_window`). It stops when the run is stationary
/// and every answer the steady rule judges (a body's wall force, a port's
/// flow and pressure; its momentum and energy only stationary, `stats::
/// Averager::asked`) is known to 1% of that rule's scale at 95% (`SPREAD`),
/// the window spanning at least `stats::MIN_TAUS` of each one's
/// autocorrelation time. The report gives the window's means,
/// their 95% half-widths and the rms fluctuation of each port's flow and
/// pressure and of the force (`Regime`, `Spread`).
/// Whether something drives a flow through body `b` (`BodyReport::through`):
/// a body force, a moving wall, a velocity or flow-rate inlet, or ports at
/// two pressures.
fn driven_through(s: &Setup, lb: &Lbm, b: usize) -> bool {
    let ports: Vec<(usize, &Port)> = (0..s.ports.len()).filter(|&j| lb.port_bodies[j].contains(&b)).map(|j| (j, &s.ports[j])).collect();
    let pressures: Vec<f64> = ports.iter().filter_map(|(_, p)| if let Drive::Pressure(v) = p.drive { Some(v) } else { None }).collect();
    // (a moving box face, or a free one, `Bodies::moved`; a moving wall of
    // the field, its records' motion)
    let rec = &lb.vox.rec;
    s.accel.iter().any(|g| *g != 0.0)
        || lb.vox.bodies.moved[b]
        || rec.cell.iter().zip(&rec.wall_motion).any(|(&c, m)| m.iter().any(|w| *w != 0) && lb.vox.bodies.label[c as usize] as usize == b)
        || ports.iter().any(|(j, p)| match p.drive {
            Drive::Flow(q) => q != 0.0,
            Drive::Velocity(u) => u.iter().any(|v| *v != 0.0),
            Drive::Speed(v) => v != 0.0,
            Drive::Profile(_) => (0..rec.len()).any(|r| rec.port[r] == *j as u32 + 1 && lb.vox.profile[r] != [0.0; 3]),
            Drive::Pressure(_) => false,
        })
        || pressures.iter().any(|p| *p != pressures[0])
}

/// What a flow's setup would refuse, found before a step and without a
/// GPU: its geometry (its ports' contact and overlap, what its fluid
/// connects) and its lattice's relaxation time. Its answer: the ports that
/// share a body of fluid, each group in order of the ports, the groups in
/// order of their first. A refined setup (which takes no ports) is checked
/// for its relaxation time on its finest cells alone.
pub fn preflight(s: &Setup, ctx: &Ctx) -> Result<Vec<Vec<usize>>, Error> {
    if s.levels > 1 {
        return Ok(vec![]);
    }
    let d = Domain::new(s, ctx)?;
    Lattice::choose(s.h, d.nu, s.density, d.speed, d.pressure, s.lattice_speed, s.density_spread)?;
    // (a port between two bodies joins them)
    let n = d.port_bodies.len();
    let mut group: Vec<usize> = (0..n).collect();
    for a in 0..n {
        for b in a + 1..n {
            let (ga, gb) = (group[a], group[b]);
            if ga != gb && d.port_bodies[a].iter().any(|x| d.port_bodies[b].contains(x)) {
                let (keep, gone) = (ga.min(gb), ga.max(gb));
                group.iter_mut().filter(|g| **g == gone).for_each(|g| *g = keep);
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = vec![];
    for k in 0..n {
        match groups.iter_mut().find(|g| group[g[0]] == group[k]) {
            Some(g) => g.push(k),
            None => groups.push(vec![k]),
        }
    }
    Ok(groups)
}

pub fn solve(s: &Setup, ctx: &Ctx) -> Result<Solution, Error> {
    solve_with(s, ctx, &mut |_| true)
}

/// How far a solve has got, for `solve_with`'s watch.
pub struct Progress<'a> {
    /// Cells per axis, and their size (mm).
    pub dims: [usize; 3],
    pub h: f64,
    /// The cells it was asked on (mm; `Setup::h`): `h`, but where a refined
    /// flow took a level of its own (`own_level`), whose cells `h` then is.
    pub res: f64,
    /// The lattice, once built (None while its geometry is classified).
    pub lattice: Option<Lattice>,
    pub adapter: &'a str,
    pub fluid_cells: usize,
    pub steps: usize,
    /// The step of the next check, steps per check, and times retimed
    /// (`Report`).
    pub next_check: usize,
    pub interval: usize,
    pub retimes: usize,
    /// The checks so far (`Report::history`), steady under `tol`.
    pub history: &'a [(usize, f64)],
    pub tol: f64,
    /// Seconds building the lattice, and stepping it.
    pub setup_seconds: f64,
    pub seconds: f64,
    /// Seconds the answer takes once stepping stops, as its reads and walks
    /// of the cells took on the lattice as built (`solve_with`).
    pub answer_seconds: f64,
}

/// What a solve says that went on without another process's turn on its
/// GPU (`gpu::Turn`).
const BESIDE: &str = "another process had the GPU's turn, and a flow with a time limit does not wait for it: it ran beside that process's work";

/// `solve`, telling `watch` how far it has got: before classifying the
/// geometry (its answer not heeded: a lattice is built before anything can
/// be reported), once the lattice is built, after every sample's steps (the
/// GPU waited for to within them, `Gpu::pace`) and after every check that
/// does not end it. A watch that answers false stops it there, as if its
/// steps ran out: the report is of the state reached (stopped after a
/// check, the means of its interval; between checks, those since the last,
/// `Regime`), `stopped`.
///
/// A GPU the driver loses mid-solve (wgpu panics at its next use) is an
/// error naming the loss, not a panic, where the device is one this solve
/// opened; any other panic, and any in `watch`, is passed on as it was. The
/// next solve opens another device.
///
/// A solve whose thread does not wait for another process's turn on its
/// GPU (`wait_for_turns`) and went on without one warns of it.
pub fn solve_with(s: &Setup, ctx: &Ctx, watch: &mut dyn FnMut(&Progress) -> bool) -> Result<Solution, Error> {
    // a panic in the caller's watch is the caller's, passed on as it was
    struct Caller(Box<dyn std::any::Any + Send>);
    let mut watched = |p: &Progress| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch(p))) {
        Ok(go) => go,
        Err(e) => std::panic::panic_any(Caller(e)),
    };
    gpu::beside();
    let (r, lost) = gpu::solving(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solve_on(s, ctx, &mut watched))));
    match r {
        Ok(Ok(mut sol)) if gpu::beside() => {
            sol.report.warnings.push(BESIDE.into());
            Ok(sol)
        }
        Ok(r) => r,
        Err(p) => match (p.downcast::<Caller>(), lost) {
            (Ok(c), _) => std::panic::resume_unwind(c.0),
            (Err(_), Some(why)) => Err(Error::Gpu(format!("the GPU was lost mid-solve ({why}); solve again"))),
            (Err(p), None) => std::panic::resume_unwind(p),
        },
    }
}

fn solve_on(s: &Setup, ctx: &Ctx, watch: &mut dyn FnMut(&Progress) -> bool) -> Result<Solution, Error> {
    let t0 = std::time::Instant::now();
    let nports = s.ports.len();
    let mut history: Vec<(usize, f64)> = vec![];
    watch(&Progress {
        dims: s.dims(),
        h: s.h,
        res: s.h,
        lattice: None,
        adapter: "",
        fluid_cells: 0,
        steps: 0,
        next_check: 0,
        interval: 0,
        retimes: 0,
        history: &history,
        tol: s.tol,
        setup_seconds: 0.0,
        seconds: 0.0,
        answer_seconds: 0.0,
    });
    let mut lb = Lbm::new(s, ctx)?;
    let mut mass0 = lb.mass();
    let setup_seconds = t0.elapsed().as_secs_f64();
    // The answer's reads of the cells (the state and its means) and walks
    // of them (the walls' y+, the cells' links, the ports' flows), timed
    // once: what it takes once stepping stops.
    let answer = std::time::Instant::now();
    lb.fields(false);
    lb.fields(true);
    lb.y_plus(false);
    lb.cell_links();
    lb.port_flows();
    let answer_seconds = answer.elapsed().as_secs_f64();
    let (mut iv, mut stride) = lb.interval();
    let t1 = std::time::Instant::now();
    let progress = |lb: &Lbm, next_check: usize, iv: usize, retimes: usize, history: &[(usize, f64)], watch: &mut dyn FnMut(&Progress) -> bool| {
        watch(&Progress {
            dims: lb.dims,
            h: lb.lattice.dx,
            res: s.h,
            lattice: Some(lb.lattice),
            adapter: lb.adapter(),
            fluid_cells: lb.fluid_cells,
            steps: lb.steps,
            next_check,
            interval: iv,
            retimes,
            history,
            tol: s.tol,
            setup_seconds,
            seconds: t1.elapsed().as_secs_f64(),
            answer_seconds,
        })
    };
    let mut stopped = !progress(&lb, iv.min(s.max_steps), iv, 0, &history, watch);
    // Per body: the last check's mean momentum and kinetic energy (sums over
    // its cells, mm/s) and force; at first the start's, uniform at the
    // initial velocity, pushing as the reference pressure does.
    let u0 = s.initial_velocity;
    let k0 = ink_core::v3::dot(u0, u0);
    let mut means = lb.means();
    let mut prev: Vec<(V3, f64, V3)> = lb.bodies.iter().zip(&means.body_force).map(|(b, f)| (u0.map(|u| u * b.cells as f64), k0 * b.cells as f64, *f)).collect();
    // Per body, the largest rms speed and force it has had.
    let mut scale: Vec<(f64, f64)> = vec![(k0.sqrt(), 0.0); lb.bodies.len()];
    // The bodies nothing drives a flow through: their steady flow is none,
    // so their changes are judged against the flow's speed scale and its
    // largest port flow, not their own motion, which is the lattice's
    // noise (a dead-end pocket beside a driven channel read changes of 1e-3,
    // noise against noise, and settled only when the noise dipped).
    let still: Vec<bool> = (0..lb.bodies.len()).map(|b| !driven_through(s, &lb, b)).collect();
    let ports_by_body: Vec<Vec<usize>> = (0..lb.bodies.len()).map(|b| (0..nports).filter(|&j| lb.port_bodies[j].contains(&b)).collect()).collect();
    // Per port, its last flow and pressure (at rest at the start).
    let mut answers: Vec<(f64, f64)> = vec![(0.0, 0.0); nports];
    let (mut converged, mut change, mut spread_now, mut retimes) = (false, f64::INFINITY, 0.0, 0);
    // where the flow was fastest at the last check, and the restart a
    // divergence took (at most one)
    let (mut peak, mut restarted): (Option<(f64, V3)>, Option<String>) = (None, None);
    let mut changes = vec![f64::NAN; lb.bodies.len()];
    // The averages: per interval not steady, the observed quantities and
    // the series' means and variances; whether they settled.
    let mut avg = stats::Averager::default();
    let mut ser: Vec<Vec<(f64, f64)>> = vec![];
    let mut settled = false;
    let mut scales: Vec<f64> = vec![];
    while !stopped && lb.steps < s.max_steps {
        let span = iv.min(s.max_steps - lb.steps);
        let next = lb.steps + span;
        lb.reset_means();
        let mut done = 0;
        // the interval's observations: each block's means, from the running
        // means at its ends (n samples in: n M_n - n0 M_n0 over n - n0, the
        // means affine in the samples), the momentum and energy at its end
        let mut blocks: Vec<Vec<f64>> = vec![];
        let mut last: (f64, Vec<f64>) = (0.0, vec![]);
        // the window gathers whole check intervals, as the averages do: a
        // last interval cut short enters neither
        while done < span {
            let m = stride.min(span - done);
            lb.run(m);
            lb.sample_into(span == iv);
            done += m;
            if span == iv && done * BLOCKS >= (blocks.len() + 1) * span {
                let (x, at_end) = observe(&lb, &lb.gpu.monitor(), &lb.means(), nports);
                let n = lb.running.samples as f64;
                let block = x.iter().enumerate().map(|(i, v)| if at_end[i] { *v } else { (n * v - last.0 * last.1.get(i).unwrap_or(&0.0)) / (n - last.0) }).collect();
                blocks.push(block);
                last = (n, x);
            }
            lb.gpu.pace();
            if !progress(&lb, next, iv, retimes, &history, watch) {
                stopped = true;
                break;
            }
        }
        lb.hold_mass(mass0);
        let mon = lb.gpu.monitor();
        means = lb.means();
        let l = lb.lattice;
        if !mon.values().all(|(m, k, _)| k.is_finite() && m.iter().all(|v| v.is_finite())) || !means.body_force.iter().flatten().chain(&means.flow).all(|v| v.is_finite()) {
            // A flow that diverges all the same (one too fast for its
            // lattice: the D3Q19 collision before let a quiet stream's
            // disturbances grow near tau 1/2,
            // which the cumulant on D3Q27 does not): its state lost, it starts
            // again from rest once, at a time step 0.6 times as long, if that
            // leaves tau - 1/2 at 1e-3 or more. Diverging again, or with no
            // room, it stops: a flow that diverges at one time step mostly
            // diverges at the next (a rolling derby wheel was restarted six
            // times, tau down to 1/2 + 3e-5, and answered -638 mN), and its
            // runs are paid for.
            let where_ = match peak {
                Some((v, p)) => format!(
                    "at its last check it was fastest, {:.0} mm/s ({:.2} of the lattice's sound), at {:?} mm",
                    v,
                    v / (l.c() / 3f64.sqrt()),
                    p.map(|x| (x * 100.0).round() / 100.0)
                ),
                None => "before its first check".into(),
            };
            let room = (l.tau - 0.5) * 0.6 >= 1e-3;
            if restarted.is_none() && room && !stopped {
                let dt = 0.6 * l.dt;
                let note = format!(
                    "the flow diverged by step {} at lattice speed {:.3} ({where_}): started again {} at {:.3} (a time step 0.6 times \
                     as long), its steps counted from there",
                    lb.steps,
                    l.u_lb,
                    if u0 == [0.0; 3] { "from rest" } else { "at its initial velocity" },
                    0.6 * l.u_lb
                );
                lb.warnings.push(note.clone());
                restarted = Some(note);
                lb.restart(dt)?;
                mass0 = lb.mass();
                retimes += 1;
                peak = None;
                (iv, stride) = lb.interval();
                (avg, ser) = (stats::Averager::default(), vec![]);
                let start = lb.means();
                prev = lb.bodies.iter().zip(&start.body_force).map(|(b, f)| (u0.map(|u| u * b.cells as f64), k0 * b.cells as f64, *f)).collect();
                scale = vec![(k0.sqrt(), 0.0); lb.bodies.len()];
                answers = vec![(0.0, 0.0); nports];
                // (said at once, as the run goes)
                if !progress(&lb, lb.steps + iv.min(s.max_steps), iv, retimes, &history, watch) {
                    stopped = true;
                }
                continue;
            }
            return Err(Error::Diverged(format!(
                "the flow diverged by step {} (tau {:.4}, lattice speed {:.3}; {where_}){}: the grid is too coarse for it, or the speed \
                 scale too low (the flow is faster than `speed`)",
                lb.steps,
                l.tau,
                l.u_lb,
                match &restarted {
                    Some(n) => format!(", after a restart ({n})"),
                    None if !room => ", not restarted: a shorter time step would leave tau within 1e-3 of 1/2".into(),
                    None => String::new(),
                }
            )));
        }
        // where the flow is fastest, for a divergence to name
        {
            let (u, _) = lb.fields(false);
            let (mut v, mut at) = (0.0f64, 0);
            for (id, w) in u.iter().enumerate() {
                let m = w.iter().map(|c| (*c as f64) * (*c as f64)).sum::<f64>().sqrt();
                if lb.vox.kind[id] & 3 != geometry::SOLID && m > v {
                    (v, at) = (m, id);
                }
            }
            peak = Some((v, lb.node(at)));
        }
        // The lattice's flow is nearly incompressible only while its density
        // varies little across a body, and its speed is well under the
        // lattice's sound. Density differences go as dt^2 (a viscous
        // pressure drop as nu_lb u_lb, an inertial one as u_lb^2), speeds as
        // dt: a flow whose own differences pass twice the spread asked, or
        // whose rms speed passes twice the lattice speed asked, is restarted
        // at the time step that brings it back (and its averages with it).
        // (a body open to a free stream is not judged by it: its time step
        // is its stream's, its pressure differences a few dynamic pressures
        // that follow from that, but its largest less its smallest takes
        // the spikes at its sharp edges, where the pressure of a potential
        // flow has no bound: an Ahmed body on 10 mm cells at lattice speed
        // 0.05 read a spread of 5.0%, 0.7% without its 0.1% most extreme
        // cells, and was retimed to 0.014, 3.5 times the steps)
        spread_now = mon.values().map(|v| v.2).fold(0.0, f64::max);
        let judged = mon.iter().filter(|(b, _)| !lb.law.get(**b as usize).is_some_and(|w| w.free)).map(|(_, v)| v.2).fold(0.0, f64::max);
        let rms = lb.bodies.iter().enumerate().map(|(b, body)| (mon[&(b as u32)].1 / body.cells as f64).sqrt()).fold(0.0, f64::max);
        // stopped, the state reached is reported as it is
        if stopped {
            break;
        }
        if judged > 2.0 * s.density_spread || rms > 2.0 * s.lattice_speed {
            if retimes == RETIMES {
                return Err(Error::Setup(format!(
                    "the flow keeps outgrowing its lattice: the density varies by {:.1}% and the rms speed is {:.3} cells per step \
                     by step {} after {RETIMES} shorter time steps (now {:.3e} s)",
                    100.0 * judged,
                    rms,
                    lb.steps,
                    l.dt
                )));
            }
            let dt = l.dt * (s.density_spread / judged.max(1e-30)).sqrt().min(s.lattice_speed / rms);
            lb.retime(dt)?;
            mass0 = lb.mass();
            retimes += 1;
            (iv, stride) = lb.interval();
            (avg, ser) = (stats::Averager::default(), vec![]);
            continue;
        }
        if span < iv {
            break;
        }
        let c = l.c();
        let d = |a: V3, b: V3| ink_core::v3::norm(ink_core::v3::sub(a, b));
        // a change against a scale of 0 (nothing has moved) is none
        let rel = |dv: f64, of: f64| if dv == 0.0 { 0.0 } else { dv / of };
        change = 0.0;
        let mut sc_x = vec![];
        let mut port_scale = vec![(0.0f64, 0.0f64); nports];
        let all_qmax = means.flow.iter().fold(0.0f64, |a, q| a.max(q.abs()));
        for (b, body) in lb.bodies.iter().enumerate() {
            let (m, k, _) = mon[&(b as u32)];
            let (m, k, f) = (m.map(|v| v * c), k * c * c, means.body_force[b]);
            let n = body.cells as f64;
            let (mp, kp, fp) = prev[b];
            let sc = &mut scale[b];
            sc.0 = sc.0.max((k / n).sqrt());
            sc.1 = sc.1.max(ink_core::v3::norm(f));
            let s0 = if still[b] { sc.0.max(lb.speed) } else { sc.0 };
            let mut cb = rel(d(m, mp) / n, s0).max(rel((k - kp).abs() / n, s0 * s0)).max(rel(d(f, fp), sc.1));
            sc_x.extend([n * s0; 3].iter().chain([n * s0 * s0].iter()).chain([sc.1; 3].iter()));
            // its ports' answers
            let ports = &ports_by_body[b];
            let qmax = if still[b] { all_qmax } else { ports.iter().fold(0.0f64, |a, &j| a.max(means.flow[j].abs())) };
            let (plo, phi) = ports.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, z), &j| (a.min(means.pressure[j]), z.max(means.pressure[j])));
            // pressures against the body's: its ports' spread, or its
            // dynamic pressure if more (sound rings in a port's pressure
            // as the flow's own differences go to nothing, past a sphere)
            let dynamic = 0.5 * s.density * (sc.0 * 1e-3).powi(2);
            for &j in ports {
                let (q, p) = (means.flow[j], means.pressure[j]);
                cb = cb.max(match s.ports[j].drive {
                    Drive::Pressure(_) => {
                        port_scale[j].0 = port_scale[j].0.max(q.abs().max(1e-3 * qmax));
                        rel((q - answers[j].0).abs(), q.abs().max(1e-3 * qmax))
                    }
                    _ => {
                        port_scale[j].1 = port_scale[j].1.max((phi - plo).max(dynamic));
                        rel((p - answers[j].1).abs(), (phi - plo).max(dynamic))
                    }
                });
            }
            prev[b] = (m, k, f);
            changes[b] = cb;
            change = change.max(cb);
        }
        answers = means.flow.iter().zip(&means.pressure).map(|(q, p)| (*q, *p)).collect();
        history.push((lb.steps, change));
        if change < s.tol {
            converged = true;
            break;
        }
        // not steady: the interval's observations of the averages, each
        // entry's scale (`observe`; the whole force is reported, not
        // judged: its bodies' are)
        sc_x.extend(port_scale.into_iter().flat_map(|(q, p)| [q, p]));
        sc_x.extend([0.0; 3]);
        // each section's flow, observed (not judged) in the same window as
        // the ports' flows (`section_flows`)
        sc_x.extend(vec![0.0; means.section_flow.len()]);
        // and each piece's force
        sc_x.extend(vec![0.0; 3 * means.piece_force.len()]);
        // the answers asked to be known: the forces on the walls, the ports'
        // flows and pressures (a body's momentum and energy only stationary)
        avg.asked = (0..sc_x.len()).map(|i| i >= 7 * lb.bodies.len() || i % 7 >= 4).collect();
        scales = sc_x;
        ser.push(lb.series());
        // the window opens, or closes: the cell means with it, one window
        if avg.push(blocks, scales.iter().map(|sc| SPREAD * sc).collect()) {
            lb.open_window();
        } else if avg.start.is_none() {
            lb.close_window();
        }
        let w = avg.window();
        if w.settled() {
            settled = true;
            break;
        }
        stopped = lb.steps < s.max_steps && !progress(&lb, lb.steps + iv.min(s.max_steps - lb.steps), iv, retimes, &history, watch);
    }
    lb.finish();
    let seconds = t1.elapsed().as_secs_f64();
    let measured = lb.steps > 0;
    let (velocity, pressure) = lb.fields(false);
    // the averages, where the flow was not steady: the kept window's means,
    // their half-widths, and the series' rms over it
    let window = (!converged).then(|| avg.window()).filter(|w| w.kept > 0);
    let averaged = window.map(|w| {
        let kept = &ser[w.start / BLOCKS..];
        let rms: Vec<f64> = (0..kept[0].len())
            .map(|k| {
                let m = kept.iter().map(|v| v[k].0).sum::<f64>() / kept.len() as f64;
                (kept.iter().map(|v| v[k].1 + (v[k].0 - m).powi(2)).sum::<f64>() / kept.len() as f64).sqrt()
            })
            .collect();
        (w, rms)
    });
    let dt_iv = iv as f64 * lb.lattice.dt;
    // the cell means: the window's where the flow was averaged (one
    // window), else the running means'; their time is what they cover
    let windowed = averaged.is_some() && lb.window_samples().is_some_and(|k| k > 0);
    let fields = lb.covered(windowed) as f64 * lb.lattice.dt;
    let regime = match &averaged {
        None if converged => Regime::Steady,
        None => Regime::Unsteady { transient: 0.0, averaged: 0.0, fields, stationary: false, settled: false },
        Some((w, _)) => {
            let dt = dt_iv / BLOCKS as f64;
            Regime::Unsteady { transient: w.start as f64 * dt, averaged: w.kept as f64 * dt, fields, stationary: w.stationary, settled }
        }
    };
    let ((mean_velocity, mean_pressure), rms_speed) = if windowed {
        let (u, p, r) = lb.window_fields();
        ((u, p), Some(r))
    } else {
        (lb.fields(true), None)
    };
    // per body, at the observations' offsets (`observe`)
    let nb = lb.bodies.len();
    let at = |q: usize| averaged.as_ref().map(|(w, _)| w.mean[q]);
    let spread = |q: usize, k: usize| averaged.as_ref().map(|(w, r)| Spread { half_width: w.half_width[q], rms: r[k] });
    let flow_of = |j: usize| at(7 * nb + 2 * j).unwrap_or(means.flow[j]);
    let force = std::array::from_fn(|a| at(7 * nb + 2 * nports + a).unwrap_or(means.force[a]));
    let flows: Vec<Option<f64>> = (0..nports).map(|k| measured.then(|| flow_of(k))).collect();
    let each = section_flows(averaged.as_ref().map(|(w, _)| w), 7 * nb + 2 * nports + 3, &means.section_flow);
    let reynolds = lb.reynolds(&each.into_iter().map(|q| measured.then_some(q)).collect::<Vec<_>>());
    let ports = s
        .ports
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let cells = &lb.port_cells[k];
            let n = cells.len() as f64;
            let mut u = [0.0; 3];
            for &id in cells {
                for a in 0..3 {
                    u[a] += mean_velocity[id][a] as f64 / n;
                }
            }
            let pressure = if measured { at(7 * nb + 2 * k + 1).unwrap_or(means.pressure[k]) } else { f64::NAN };
            PortReport {
                name: p.name.clone(),
                pressure: if let Drive::Pressure(v) = p.drive { v } else { pressure },
                flow: flows[k].unwrap_or(f64::NAN),
                velocity: u,
                cells: lb.vox.port.iter().filter(|p| **p as usize == k + 1).count(),
                section: lb.section(k),
                reynolds: reynolds[k],
                flow_spread: spread(7 * nb + 2 * k, 2 * k),
                pressure_spread: spread(7 * nb + 2 * k + 1, 2 * k + 1),
            }
        })
        .collect();
    let y_plus = lb.y_plus(windowed);
    let bodies = lb
        .bodies
        .iter()
        .enumerate()
        .map(|(b, body)| {
            let met: Vec<usize> = (0..nports).filter(|&j| lb.port_bodies[j].contains(&b)).collect();
            let through = driven_through(s, &lb, b);
            let force = std::array::from_fn(|a| at(7 * b + 4 + a).unwrap_or(means.body_force[b][a]));
            let wall_law = lb.wall_law(b);
            BodyReport { cells: body.cells, driven: body.driven, through, change: changes[b], force, ports: met, y_plus: y_plus[b], wall_law }
        })
        .collect();
    let max_speed = mean_velocity.iter().filter(|v| v[0].is_finite()).map(|v| ink_core::v3::norm(v.map(|x| x as f64))).fold(0.0, f64::max);
    let (port_of, links) = lb.cell_links();
    let port_flow = lb.port_flows();
    let force_spread = (0..3).map(|a| spread(7 * nb + 2 * nports + a, 2 * nports + a)).collect::<Option<Vec<Spread>>>().map(|v| [v[0], v[1], v[2]]);
    let base = 7 * nb + 2 * nports + 3 + means.section_flow.len();
    let pieces = lb
        .pieces
        .iter()
        .enumerate()
        .map(|(g, (tag, _))| {
            let (q, k) = (base + 3 * g, 2 * nports + 3 + 3 * g);
            PieceReport {
                tag: *tag,
                force: std::array::from_fn(|a| at(q + a).unwrap_or(means.piece_force[g][a])),
                force_spread: (0..3).map(|a| spread(q + a, k + a)).collect::<Option<Vec<Spread>>>().map(|v| [v[0], v[1], v[2]]),
                unsettled: lb.levels.as_ref().is_some_and(|l| l.cut.get(g).is_some_and(|c| *c)).then_some(RIDING_CUT),
            }
        })
        .collect();
    let report = Report {
        lattice: Some(lb.lattice),
        adapter: lb.adapter().to_string(),
        cells: lb.cells(),
        fluid_cells: lb.fluid_cells,
        boundary_cells: lb.boundary_cells,
        steps: lb.steps,
        converged: converged || settled,
        stopped,
        history,
        regime,
        change,
        interval: iv,
        retimes,
        density_spread: spread_now,
        mass_change: lb.mass() / mass0 - 1.0,
        force,
        force_spread,
        pieces,
        ports,
        bodies,
        speed: lb.speed,
        max_speed,
        warnings: lb.warnings.clone(),
        mlups: lb.cells() as f64 * lb.steps as f64 / seconds.max(1e-9) / 1e6,
        seconds,
        setup_seconds,
    };
    Ok(Solution {
        origin: lb.origin,
        h: lb.lattice.dx,
        dims: lb.dims,
        velocity,
        pressure,
        mean_velocity,
        mean_pressure,
        rms_speed,
        body: lb.vox.bodies.label.clone(),
        port_of,
        links,
        periodic: lb.vox.periodic,
        port_flow,
        level: lb.level.clone(),
        report,
    })
}

/// Each section's flow (mm^3/s) for the report: its mean over the
/// averaging window (observations from `base` on), the window the ports'
/// flows and the cell means are averaged over, where the flow was averaged;
/// else the last interval's (`last`).
pub(crate) fn section_flows(window: Option<&stats::Window>, base: usize, last: &[f64]) -> Vec<f64> {
    (0..last.len()).map(|i| window.map_or(last[i], |w| w.mean[base + i])).collect()
}

/// The adapter the solver would run on, or why there is none.
/// A warning where the driver hides a GPU from this process
/// (`gpu::hidden`): which, and the adapter run on instead.
pub(crate) fn gpu_warning(adapter: &str) -> Option<String> {
    let h = gpu::hidden();
    (!h.is_empty()).then(|| {
        format!(
            "ran on {adapter}: the NVIDIA driver hides the {} from this program (on a machine with ATS and non-ATS GPUs its Vulkan \
             shows one kind; an application profile with DeviceModalityPreference 1 matching this executable's file name shows the ATS GPUs)",
            h.join(" and ")
        )
    })
}

pub fn gpu_available() -> Result<String, String> {
    gpu::adapter(1, 0, 0, 0, (0, 0), 256, None)
        .map(|(a, _)| {
            let i = a.get_info();
            format!("{} ({:?})", i.name, i.device_type)
        })
        .map_err(|e| e.to_string())
}
