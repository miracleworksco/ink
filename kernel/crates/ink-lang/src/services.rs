use super::*;
use ink_core::interval::{self, I};

mod cache;
mod ends;
pub(crate) mod route;
mod z_slab;

use cache::{Snap, cached_stl_mesh, record_slab_grid};

const SIGNED: &str = "the distance to the mesh's triangles, negative inside the solid they enclose (a point is inside when a line from it \
    to far away crosses the mesh an odd number of times: whichever way its facets face; where it crosses itself, overlaps cancel): the solid's \
    signed distance unless triangles overlap in one plane (as where touching bodies share a face: parity cancels them, the distance still counts \
    them); sampled in floating point, with no error bound: measured_error is the deviation measured";

pub(super) struct LoadBounds {
    tape: Arc<Tape>,
    pub(crate) found: Option<(V3, V3, f64)>,
}

pub(super) fn profile_slab(g: &mut Graph, f: NodeId) -> NodeId {
    let (z, one) = (g.var(Var::Z), g.constant(1.0));
    let z = g.un(UnOp::Abs, z);
    let slab = g.sub(z, one);
    g.max(f, slab)
}

impl Doc {
    pub fn named_parts(&self, body: &str, shape: NodeId) -> Vec<u32> {
        use crate::graph::Node;
        let g = &self.g;
        let mut named = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![shape];
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            let node = &g.nodes[n as usize];
            if let Node::Tag(t, _) = *node
                && g.tag_names[t as usize] != body
            {
                named.push(t);
                if self.body(&g.tag_names[t as usize]).is_some() {
                    continue;
                }
            }
            let (ch, k) = node.children();
            stack.extend_from_slice(&ch[..k]);
        }
        named.sort_unstable();
        named.dedup();
        named
    }

    pub(super) fn bounded_at_load(&mut self, e: &Sexp, name: &str, f: NodeId, ctx: &Ctx) -> R<LoadBounds> {
        use ink_kernel::stop::Limit;
        let field = Arc::new(Tape::new(&self.g, f));
        // Catalog parts often ask for the same profile hundreds of times. Use
        // the complete region key, including parameter spans and the window.
        let key = crate::cache::region_key(crate::code(), "load bounds", &[&field], ctx, self.domain(), |fp| {
            let (strict, owned) = self.g.rules();
            fp.word(f as u64).word(strict as u64).word(owned as u64);
        })
        .0;
        if let Some(&(reach, found)) = key.as_ref().and_then(|k| self.load_boxes.get(k)) {
            let c = self.clip(f, reach.lo, reach.hi);
            return Ok(LoadBounds { tape: Arc::new(Tape::new(&self.g, c)), found });
        }
        let reach = crate::reach::reach_with_limit(&field, self.domain(), ctx, Limit::NEVER);
        if !reach.whole {
            return Err(self.err_hint(
                e,
                format!("{name}: the shape is unbounded or not proven bounded (a half-space, an unclipped lattice, or a field interval bounds cannot bound at infinity)"),
                Some("intersect it with a containing shape first, e.g. (max (box 40 40 40) f)".into()),
            ));
        }
        let c = self.clip(f, reach.lo, reach.hi);
        let tape = Arc::new(Tape::new(&self.g, c));
        let found = crate::query::bounds_with_limit(&tape, ctx, reach.lo, reach.hi, Limit::NEVER).expect("unlimited bounds");
        if let Some(key) = key {
            self.load_boxes.insert(key, (reach, found));
        }
        Ok(LoadBounds { tape, found })
    }

    pub(super) fn grid_key(&self, name: &str, res: Option<f64>, region: Option<(V3, V3)>, field: Option<NodeId>, stl: &[u8], params: &[f64], inner: &[String]) -> u128 {
        let mut fp = crate::graph::Fingerprint::default();
        fp.str(name).f64(res.unwrap_or(-1.0)).word(inner.len() as u64);
        inner.iter().for_each(|w| _ = fp.str(w));
        fp.word(region.is_some() as u64);
        if let Some((lo, hi)) = region {
            lo.iter().chain(&hi).for_each(|c| _ = fp.f64(*c));
        }
        match field {
            Some(f) => self.g.fingerprint(&[f], params, false, fp.word(1)),
            None => {
                fp.word(0).word(stl.len() as u64).raw(stl);
            }
        }
        crate::cache::key(crate::code(), fp.value())
    }

    fn grid_layout(&self, e: &Sexp, lo: V3, hi: V3, h: f64, shift: f64) -> R<(f64, V3, [usize; 3], usize)> {
        if !(h > 0.0 && h.is_finite()) {
            return Err(self.err(e, "grid spacing must be positive and finite"));
        }
        let pad = 3.0 * h;
        let origin: V3 = std::array::from_fn(|a| lo[a] - pad - shift);
        let mut dims = [0usize; 3];
        for a in 0..3 {
            let span = ((hi[a] + pad - origin[a]) / h).ceil();
            if !(0.0..64_000_000.0).contains(&span) {
                return Err(self.err(e, "grid is too large. Increase (res ...)"));
            }
            dims[a] = (span as usize + 1).max(2);
        }
        let total =
            dims[0].checked_mul(dims[1]).and_then(|n| n.checked_mul(dims[2])).ok_or_else(|| self.err(e, format!("grid of {dims:?} points is too large. Increase (res ...)")))?;
        if total > 64_000_000 {
            return Err(self.err(e, format!("grid of {dims:?} points is too large. Increase (res ...)")));
        }
        Ok((pad, origin, dims, total))
    }

    fn sampled_grid(&mut self, name: &str, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        use rayon::prelude::*;
        let usage = "usage: (grid-bake field [(res mm)]), (redistance field [(res mm)]) or (import-stl \"file.stl\" [(res mm)] [(region (x0 y0 z0) (x1 y1 z1))])";
        let Some((src, opts)) = args.split_first() else { return Err(self.err_hint(e, "missing argument", Some(usage.into()))) };
        let (mut res, mut region) = (None, None);
        for o in opts {
            match o.list() {
                Some([h, v]) if h.sym() == Some("res") => res = Some(self.cell_size(v, env)?),
                Some([h, a, b]) if h.sym() == Some("region") && name == "import-stl" => {
                    let (lo, hi) = (self.const_v3(a)?, self.const_v3(b)?);
                    if (0..3).any(|k| !(lo[k] < hi[k])) {
                        return Err(self.err_hint(o, "region: its first corner must be below its second on every axis", Some(usage.into())));
                    }
                    region = Some((lo, hi));
                }
                _ => return Err(self.err_hint(o, "bad option", Some(usage.into()))),
            }
        }
        let step = |ext: f64| res.unwrap_or(ext / 128.0).max(ext * 1e-4);
        let at_form = format!("{}:{}", self.file, e.line);
        let mut inner: Vec<String> = Vec::new();
        let mut from: Vec<Arc<crate::grid::Source>> = Vec::new();
        let (field, stl, what) = if name == "import-stl" {
            let SK::Str(rel) = &src.k else { return Err(self.err(src, "import-stl path must be a string")) };
            let path = self.find(src, rel)?;
            let bytes =
                load::read_file(&path).inspect_err(|_| self.files_read.push((path.clone(), None))).map_err(|er| self.err(src, format!("cannot read {}: {er}", shown(&path))))?;
            self.read(&shown(&path), Some(&path), &bytes);
            let what = match region {
                Some((lo, hi)) => format!("{rel} in the region ({} {} {}) ({} {} {})", lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]),
                None => rel.clone(),
            };
            (None, bytes, what)
        } else {
            let f = self.field(src, env)?;
            self.check_materialized_speed(src, f)?;
            self.bake(&[f]);
            from = self.inexact_inputs(&[f], &[]).samples;
            inner = from.iter().map(|s| s.what.clone()).collect();
            let mut text = src.to_string();
            if text.chars().count() > 80 {
                text = text.chars().take(77).chain("...".chars()).collect();
            }
            (Some(f), Vec::new(), text)
        };
        let ctx = self.load_ctx_for(field.as_slice());
        let kind = match name {
            "import-stl" => "mesh",
            "grid-bake" => "bake",
            _ => "redistance",
        };
        let key = self.grid_key(name, res, region, field, &stl, &ctx.params, &inner);
        let finish = |d: &mut Doc, c: Snap| -> Value {
            if let Some(r) = res.filter(|&r| c.h > r) {
                let smaller = if name == "import-stl" { "sample a smaller (region ...)" } else { "sample a smaller field" };
                let w = format!("{name} '{what}' ({at_form}): (res {r}) is under 1e-4 of the grid's largest extent, so it is sampled at {}; {smaller} to sample finer", c.h);
                d.warn_once(w);
            }
            if c.open {
                let w = format!("import-stl '{what}' ({at_form}): {}", c.note.as_deref().unwrap_or_default());
                d.warn_once(w);
            }
            let source = crate::grid::Source {
                what: what.clone(),
                at: at_form.clone(),
                kind,
                res: c.h,
                band: c.band.map(|(err, outside)| crate::grid::Band { err, outside }),
                measured: c.measured,
                note: c.note,
                unit: "",
                span: None,
                component: None,
                undecided: crate::inexact::undecided_from(&from),
            };
            let data = Arc::new(crate::grid::GridData::new(c.origin, c.h, c.dims, c.values).with_source(source));
            if let Some((z0, z1)) = c.slab_z {
                record_slab_grid(&data, z0, z1, c.h);
            }
            if let Some(s) = data.source().filter(|_| !from.is_empty()) {
                d.found_from.push((s.clone(), from.clone()));
            }
            let at = [d.g.var(Var::X), d.g.var(Var::Y), d.g.var(Var::Z)];
            let mut f = d.g.grid(data, at);
            if let Some((lo, hi)) = c.cut {
                for k in 0..3 {
                    let (l, h) = (d.g.constant(lo[k]), d.g.constant(hi[k]));
                    let below = d.g.sub(l, at[k]);
                    let above = d.g.sub(at[k], h);
                    f = d.g.max(f, below);
                    f = d.g.max(f, above);
                }
            }
            let reason = match name {
                "import-stl" => "import-stl",
                "grid-bake" => "grid-bake",
                _ => "redistance",
            };
            d.record_opaque(f, reason);
            Value::Field(f, None)
        };
        if let Some(c) = Snap::kept(key).or_else(|| crate::cache::load::<Snap>("grids", key)) {
            crate::cache::served();
            Snap::keep(key, &c);
            return Ok(finish(self, c));
        }
        let sized = |d: &Doc, lo: V3, hi: V3| -> R<()> {
            let ext = crate::query::max_extent(lo, hi);
            let h = step(ext);
            let pts: f64 = (0..3).map(|a| (hi[a] - lo[a]) / h + 7.0).product();
            if !(pts <= 64e6) {
                return Err(d.err(
                    e,
                    format!("{name}: a grid of {pts:.2e} points is too large. Increase (res ...){}", if name == "import-stl" { ", or sample a (region ...)" } else { "" }),
                ));
            }
            Ok(())
        };
        enum Src {
            Field(Arc<Tape>),
            Mesh(Arc<crate::grid::MeshDistance>),
            Surface(crate::grid::MeshDistance, Arc<Tape>),
        }
        let (source, lo, hi) = if let Some(f) = field {
            let LoadBounds { tape, found } = self.bounded_at_load(e, name, f, &ctx)?;
            let (lo, hi, _) = found.ok_or_else(|| self.err(e, format!("{name} of an empty field")))?;
            sized(self, lo, hi)?;
            if name == "grid-bake" {
                (Src::Field(Arc::new(Tape::new(&self.g, f))), lo, hi)
            } else {
                // Fast exact 2D-contour + closed-form z-extrusion path for z-slab redistance
                // (e.g. std's opening-2d and its shifted second redistance).
                if let Some(slab) = z_slab::detect(&self.g, f, &ctx) {
                    let h = step(crate::query::max_extent(lo, hi));
                    let (_, origin, dims, _) = self.grid_layout(e, lo, hi, h, 0.0)?;
                    let tape_2d = Tape::new(&self.g, slab.field_2d);
                    if let Some(values) = z_slab::redistance(&tape_2d, &ctx, lo, hi, origin, h, dims, &slab) {
                        if ink_kernel::stop::reached() {
                            return Err(self.stopped(e));
                        }
                        let snap = Snap {
                            origin,
                            h,
                            dims,
                            values,
                            band: None,
                            measured: None,
                            note: Some(
                                "the distance to a mesh of the field's surface (meshed at half the grid spacing), whose distance from that surface is not bounded: no error bound"
                                    .into(),
                            ),
                            cut: None,
                            open: false,
                            slab_z: Some((slab.z0, slab.z1)),
                        };
                        crate::cache::computed();
                        crate::cache::store("grids", key, &snap);
                        Snap::keep(key, &snap);
                        return Ok(finish(self, snap));
                    }
                    if ink_kernel::stop::reached() {
                        return Err(self.stopped(e));
                    }
                }
                let hm = 0.5 * step(crate::query::max_extent(lo, hi));
                let m = crate::mesh::mesh_in_time(&tape, &ctx, lo, hi, hm).ok_or_else(|| self.stopped(e))?;
                if m.tris.is_empty() {
                    return Err(self.err(e, "redistance: the field has no surface"));
                }
                let md = crate::grid::MeshDistance::from_indexed_unsigned_in_time(m.verts, &m.tris).ok_or_else(|| self.stopped(e))?;
                (Src::Surface(md, tape), lo, hi)
            }
        } else {
            let md = cached_stl_mesh(&stl).ok_or_else(|| self.stopped(e))?.map_err(|m| self.err(src, m))?;
            let (mut lo, mut hi) = md.bounds();
            if let Some((rlo, rhi)) = region {
                lo = std::array::from_fn(|k| lo[k].max(rlo[k]));
                hi = std::array::from_fn(|k| hi[k].min(rhi[k]));
                if (0..3).any(|k| lo[k] > hi[k]) {
                    return Err(self.err(e, "import-stl: the region holds none of the mesh's box"));
                }
            }
            sized(self, lo, hi)?;
            (Src::Mesh(md), lo, hi)
        };
        let h = step(crate::query::max_extent(lo, hi));
        // Offset mesh grids by an irrational-looking fraction of a step so lines miss edges and vertices at round coordinates.
        let shift = if matches!(source, Src::Mesh(_)) { 0.381_966_011_250_105_1 * h } else { 0.0 };
        let (pad, origin, dims, total) = self.grid_layout(e, lo, hi, h, shift)?;
        let point = |n: usize| -> V3 {
            let [i, j, k] = crate::grid::ijk(n, dims);
            [origin[0] + h * i as f64, origin[1] + h * j as f64, origin[2] + h * k as f64]
        };
        let mut unclear = 0;
        let samples: Vec<f64> = match &source {
            Src::Field(t) => {
                let runs: Vec<Option<Vec<f64>>> = (0..total.div_ceil(4096))
                    .into_par_iter()
                    .map(|chunk| {
                        if ink_kernel::stop::reached() {
                            return None;
                        }
                        let start = chunk * 4096;
                        let end = (start + 4096).min(total);
                        let pts: Vec<V3> = (start..end).map(point).collect();
                        let mut out = Vec::with_capacity(end - start);
                        crate::eval::eval_points(t, &ctx, &pts, &mut out);
                        Some(out)
                    })
                    .collect();
                runs.into_iter().collect::<Option<Vec<_>>>().map(|r| r.concat())
            }
            Src::Mesh(md) => {
                let (v, u) = md.sample(origin, h, dims);
                unclear = u;
                Some(v)
            }
            Src::Surface(md, t) => ink_kernel::octree::grid_inside(t, &ctx, origin, h, dims).and_then(|(inside, _)| md.sample_signed_by(origin, h, dims, &inside)),
        }
        .filter(|_| !ink_kernel::stop::reached())
        .ok_or_else(|| self.stopped(e))?;
        // Grids keep f32s: a finite sample past their range would become infinite.
        if samples.par_iter().any(|&v| v.is_finite() && !(v as f32).is_finite()) {
            let v = samples.iter().find(|v| v.is_finite() && !(**v as f32).is_finite()).unwrap();
            return Err(self.err_hint(e, format!("{name}: a sample is {v:e}, past the range of the grid's numbers (about 3.4e38)"), Some("scale the field down".into())));
        }
        let values: Vec<f32> = samples.par_iter().map(|&v| v as f32).collect();
        let scale = (0..3).map(|a| origin[a].abs().max((origin[a] + h * (dims[a] - 1) as f64).abs())).fold(0.0, f64::max);
        let geometry_round = 1e-9 * (1.0 + scale);
        let cells: [usize; 3] = std::array::from_fn(|a| dims[a] - 1);
        let at = |i: usize, j: usize, k: usize| values[crate::grid::index([i, j, k], dims)] as f64;
        let probes: Vec<([usize; 3], V3, f64)> = if matches!(&source, Src::Field(_) | Src::Mesh(_)) {
            let (nx, layer, thresh) = (dims[0], dims[0] * dims[1], 1.8 * h);
            let by_k: Vec<Vec<([usize; 3], V3, f64)>> = (0..cells[2])
                .into_par_iter()
                .map(|k| {
                    let mut out = Vec::new();
                    let (k0, k1, pz) = (k * layer, (k + 1) * layer, origin[2] + h * (k as f64 + 0.5));
                    for j in 0..cells[1] {
                        let (r00, r10, r01, r11, py) = (k0 + j * nx, k0 + (j + 1) * nx, k1 + j * nx, k1 + (j + 1) * nx, origin[1] + h * (j as f64 + 0.5));
                        for i in 0..cells[0] {
                            let c = [
                                values[r00 + i] as f64,
                                values[r00 + i + 1] as f64,
                                values[r10 + i] as f64,
                                values[r10 + i + 1] as f64,
                                values[r01 + i] as f64,
                                values[r01 + i + 1] as f64,
                                values[r11 + i] as f64,
                                values[r11 + i + 1] as f64,
                            ];
                            if c.iter().map(|v| v.abs()).fold(f64::INFINITY, f64::min) < thresh {
                                let mean = c.iter().sum::<f64>() * 0.125;
                                out.push(([i, j, k], [origin[0] + h * (i as f64 + 0.5), py, pz], mean));
                            }
                        }
                    }
                    out
                })
                .collect();
            let near_len: usize = by_k.iter().map(Vec::len).sum();
            let stride = near_len.div_ceil(250_000).max(1);
            by_k.into_iter().flatten().step_by(stride).collect()
        } else {
            Vec::new()
        };
        let deviation = |truth: &(dyn Fn([usize; 3], V3) -> Option<f64> + Sync)| -> Option<(f64, usize)> {
            let (m, k) = probes
                .par_iter()
                .filter_map(|(c, p, i)| if ink_kernel::stop::reached() { None } else { truth(*c, *p).map(|t| (i - t).abs()) })
                .fold(|| (0.0, 0), |(m, k), d| (f64::max(m, d), k + 1))
                .reduce(|| (0.0, 0), |a, b| (a.0.max(b.0), a.1 + b.1));
            (k > 0).then_some((m, k))
        };
        let interpolant = |p: V3| -> f64 {
            let (mut idx, mut t) = ([0usize; 3], [0.0; 3]);
            for a in 0..3 {
                let u = ((p[a] - origin[a]) / h).clamp(0.0, (dims[a] - 1) as f64);
                idx[a] = (u.floor() as usize).min(dims[a] - 2);
                t[a] = u - idx[a] as f64;
            }
            (0..8)
                .map(|m: usize| {
                    let o = [m & 1, (m >> 1) & 1, m >> 2];
                    let w: f64 = (0..3).map(|a| if o[a] == 1 { t[a] } else { 1.0 - t[a] }).product();
                    w * at(idx[0] + o[0], idx[1] + o[1], idx[2] + o[2])
                })
                .sum()
        };
        let on_mesh = |md: &crate::grid::MeshDistance| -> (f64, usize) {
            let pts: Vec<V3> = md.surface_points().into_iter().filter(|p| (0..3).all(|a| lo[a] <= p[a] && p[a] <= hi[a])).collect();
            let stride = pts.len().div_ceil(250_000).max(1);
            let pts: Vec<V3> = pts.into_iter().step_by(stride).collect();
            (pts.par_iter().map(|p| interpolant(*p).abs()).reduce(|| 0.0, f64::max), pts.len())
        };
        let (band, measured, note, cut) = match &source {
            Src::Field(t) if !inner.is_empty() => (
                None,
                deviation(&|_, p| Some(crate::eval::eval_point(t, &ctx, p))),
                Some(format!("the field baked reads sampled data ({}): no error bound to what that was sampled from", inner.join(", "))),
                None,
            ),
            Src::Mesh(md) => {
                let whole = region.is_none_or(|(rlo, rhi)| {
                    let (mlo, mhi) = md.bounds();
                    (0..3).all(|k| rlo[k] <= mlo[k] && mhi[k] <= rhi[k])
                });
                let odd = md.odd_edges();
                let note = match (odd, unclear) {
                    (0, 0) => SIGNED.to_string(),
                    (0, k) => format!("{SIGNED}; {k} lines of the grid meet an edge or vertex of the mesh: their points are signed by its facets' normals"),
                    _ => format!("the mesh is not closed ({odd} edges with an odd number of triangles), so it bounds no solid: sampled as its facets face"),
                };
                let cut = (!whole).then(|| {
                    let (rlo, rhi) = region.unwrap();
                    (std::array::from_fn(|k| rlo[k].max(lo[k] - 0.5 * pad)), std::array::from_fn(|k| rhi[k].min(hi[k] + 0.5 * pad)))
                });
                let measured = md.probe_max_deviation(&probes).map(|(m, k)| {
                    let (s, j) = on_mesh(md);
                    (m.max(s), k + j)
                });
                (None, measured, Some(note), cut)
            }
            Src::Field(t) => {
                let top: V3 = std::array::from_fn(|a| origin[a] + h * (dims[a] - 1) as f64);
                let gb: [I; 3] = std::array::from_fn(|a| I::new(origin[a], top[a]));
                let g = crate::eval::eval_interval_grad(t, &ctx, gb);
                let l = interval::lipschitz(&g);
                let band = l.is_finite().then(|| {
                    let round = (0..total)
                        .into_par_iter()
                        .map(|n| {
                            if ink_kernel::stop::reached() {
                                return 0.0;
                            }
                            let p = point(n);
                            let v = values[n] as f64;
                            let r = crate::eval::eval_interval(t, &ctx, p.map(I::point), None);
                            (v - r.lo).abs().max((r.hi - v).abs())
                        })
                        .reduce(|| 0.0, f64::max);
                    let place = interval::mul_up(l, geometry_round);
                    (interval::add_up(interval::add_up(crate::grid::Source::interpolation_bound(h, l), round.next_up()), place), None)
                });
                let note = match band {
                    Some(_) => format!("the field's slope is at most {l:.6} over the grid (interval bounds)"),
                    None => "the field's slope is not bounded over the grid: no error bound".into(),
                };
                (band, deviation(&|_, p| Some(crate::eval::eval_point(t, &ctx, p))), Some(note), None)
            }
            Src::Surface(..) => (
                None,
                None,
                Some("the distance to a mesh of the field's surface (meshed at half the grid spacing), whose distance from that surface is not bounded: no error bound".into()),
                None,
            ),
        };
        if ink_kernel::stop::reached() {
            return Err(self.stopped(e));
        }
        let open = matches!(&source, Src::Mesh(md) if md.odd_edges() > 0);
        let snap = Snap { origin, h, dims, values, band, measured, note, cut, open, slab_z: None };
        crate::cache::computed();
        crate::cache::store("grids", key, &snap);
        Snap::keep(key, &snap);
        Ok(finish(self, snap))
    }

    fn check_materialized_speed(&self, e: &Sexp, f: NodeId) -> R<()> {
        if crate::motion::needs_speed(self, f) {
            return Err(self.err(e, "cannot materialize a field reading a speed before its drive is checked in the claim's scope"));
        }
        Ok(())
    }

    pub(crate) fn load_scope(&mut self, e: &Sexp, f: NodeId, what: &str) -> R<Ctx> {
        self.check_materialized_speed(e, f)?;
        self.found_by_one(f);
        let mut ctx = self.load_ctx_for(&[f]);
        // (Its bounds say at once what never reads t: its value is walked, all of what is in a route's way.)
        if self.g.depends_on_t(f) && self.g.value_depends_on(f, |v| v == Var::T) {
            let Some((a, b)) = self.span_here() else {
                return Err(self.err_hint(
                    e,
                    format!("{what}: found at load, it holds over the file's motion, and none is stated before it"),
                    Some("state (t-span A B) before it, or bound the shape before it moves (one that does not read t)".into()),
                ));
            };
            let span = (a.min(0.0), b.max(0.0));
            ctx.t_span = Some(span);
            self.load_t.push((span, self.form_at.clone()));
        }
        let ranged = self.found_of(self.params_read(&[f]), &ctx);
        for &(k, band) in &ranged {
            ctx.params[k] = ink_core::eval::span_mid(band);
        }
        ctx.p_spans = ink_core::eval::ParamSpans::new(ranged.iter().map(|&(k, b)| (k as u32, b)));
        Ok(ctx)
    }

    /// What is found at load by reading the params `ks` holds at their values, and over the bands of those that have one:
    /// these.
    pub(crate) fn found_of(&mut self, ks: Vec<usize>, ctx: &Ctx) -> Vec<(usize, (f64, f64))> {
        let ranged: Vec<(usize, (f64, f64))> = ks
            .iter()
            .filter_map(|&k| {
                let v = ctx.params[k];
                let (lo, hi) = self.ranged.iter().find(|r| r.0 == k).map(|r| r.1).or_else(|| self.params[k].band(v))?;
                Some((k, (lo.min(v), hi.max(v))))
            })
            .collect();
        self.pin(&ks.iter().copied().filter(|k| !ranged.iter().any(|r| r.0 == *k)).collect::<Vec<_>>());
        for &(k, band) in &ranged {
            self.covered.push((k, band, self.form_at.clone()));
        }
        self.baked.borrow_mut().extend(ranged.iter().map(|r| r.0));
        ranged
    }

    pub(super) fn eval_services(&mut self, name: &str, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        match name {
            "grid-bake" | "import-stl" | "redistance" => self.sampled_grid(name, e, args, env),
            "bounds" => {
                let usage = "usage: (bounds field [default [(ends x|y|z res)]]) gives (vec (vec x0 y0 z0) (vec x1 y1 z1)); (runs x|y|z res) instead gives axial intervals; default where empty";
                let (f, default, ends) = match args {
                    [f] => (f, None, None),
                    [f, d] => (f, Some(d), None),
                    [f, d, option] => {
                        let Some((kind @ ("ends" | "runs"), [axis, res])) = option.head_args() else { return Err(self.err(e, usage)) };
                        let Some(i) = ["x", "y", "z"].iter().position(|a| Some(*a) == axis.sym()) else { return Err(self.err(axis, format!("{kind} expects x, y or z"))) };
                        (f, Some(d), Some((i, self.cell_size(res, env)?, kind == "runs")))
                    }
                    _ => return Err(self.err(e, usage)),
                };
                let fe = f;
                let f = self.field(f, env)?;
                let mut sampled = self.inexact_inputs(&[f], &[]);
                if self.measures(&sampled.estimated) {
                    sampled.estimated.clear();
                }
                if !sampled.solved.is_empty() {
                    self.exact_at_load(fe, f)?;
                }
                let ctx = self.load_scope(fe, f, "bounds of a field that reads t")?;
                let load = self.bounded_at_load(e, "bounds", f, &ctx)?;
                let mut found = load.found;
                let bounds = found.map(|(lo, hi, _)| std::array::from_fn(|k| I::new(lo[k], hi[k])));
                let field = |d: &mut Doc, c| Value::Field(sampled.estimated.iter().fold(c, |c, why| d.estimated(why, c)), None);
                if let (Some((axis, res, true)), Some(b)) = (ends, bounds) {
                    if !sampled.samples.is_empty() {
                        return Err(self.err(e, "cannot certify runs of a sampled field"));
                    }
                    let bands = ends::runs(&mut self.g, f, &load.tape, &ctx, b, axis, res);
                    if !bands.is_empty() {
                        return Ok(Value::list(bands.into_iter().map(|[a, b]| Value::list(vec![field(self, a), field(self, b)])).collect()));
                    }
                    found = None;
                }
                // The box of an estimate is one.
                let v3 = |d: &mut Doc, p: V3, high| {
                    let number = |(i, c): (usize, &f64)| {
                        let c = if let Some((_, res, _)) = ends.filter(|(axis, _, _)| *axis == i) {
                            ends::end(&mut d.g, f, &load.tape, &ctx, bounds.unwrap(), i, high, res)
                        } else {
                            d.g.constant(*c)
                        };
                        field(d, c)
                    };
                    Value::list(p.iter().enumerate().map(number).collect())
                };
                match (found, sampled.samples.is_empty(), default) {
                    (Some((lo, hi, _)), true, _) => Ok(Value::list(vec![v3(self, lo, false), v3(self, hi, true)])),
                    (Some((lo, hi, _)), false, _) => Ok(self.measured_box(e, fe, lo, hi, &sampled.samples)),
                    (None, true, Some(d)) if sampled.estimated.is_empty() => self.eval(d, env),
                    (None, true, Some(_)) => Err(self.err(
                        e,
                        format!("bounds found nothing in an estimate ({}): whether it is empty is not known, so no default stands in for it", sampled.estimated.join("; ")),
                    )),
                    (None, true, None) => Err(self.err(e, "bounds of an empty shape")),
                    (None, false, _) => Err(self.err_hint(
                        e,
                        format!(
                            "bounds found no interior in sampled data ({}): whether it is empty is measured, so no default stands in for it",
                            crate::inexact::sampled_from(&sampled.samples)
                        ),
                        Some("bound the shape it was sampled from, or claim it empty: (require none (empty f))".into()),
                    )),
                }
            }
            "profile-reach" => {
                let usage = "usage: (profile-reach profile): how far a 2D profile (a field in x, y) reaches from its origin, proven; \
                             one that reads z is taken over every z in [-1, 1] (sweep-varying's sections)";
                let [f] = args else { return Err(self.err_hint(e, "bad profile-reach", Some(usage.into()))) };
                let fe = f;
                let f = self.field(f, env)?;
                self.exact_at_load(fe, f)?;
                let ctx = self.load_scope(fe, f, "profile-reach of a profile that reads t")?;
                let reads_z = self.g.value_depends_on(f, |v| matches!(v, Var::Z));
                let f = profile_slab(&mut self.g, f);
                let LoadBounds { tape, found } = self.bounded_at_load(e, "profile-reach", f, &ctx)?;
                let Some((mut lo, mut hi, _)) = found else {
                    return Err(self.err_hint(e, "profile-reach of an empty profile", Some(usage.into())));
                };
                if !reads_z {
                    (lo[2], hi[2]) = (0.0, 0.0);
                }
                let size = (hi[0] - lo[0]).max(hi[1] - lo[1]);
                // A drive's wheels ask it of the same few tooth profiles, one after another.
                let key = crate::cache::region_key(crate::code(), "profile reach", &[&tape], &ctx, (lo, hi), |fp| _ = fp.word(reads_z as u64)).0;
                let r = key.and_then(|k| self.load_reaches.get(&k).copied()).unwrap_or_else(|| {
                    let found = crate::query::radial_extent_with_limit(&tape, &ctx, (lo, hi), reads_z, 1e-3 * size, 1 << 16, ink_kernel::stop::Limit::NEVER);
                    found.map_or(0.0, |e| e.1)
                });
                self.load_reaches.extend(key.map(|k| (k, r)));
                Ok(Value::Field(self.g.constant(r), None))
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_slab_redistance_matches_exact_box_and_opening() {
        let src = r#"
            (import "std")
            (def rect (polygon (vec (vec -10 -6) (vec 10 -6) (vec 10 6) (vec -10 6))))
            (def slab (redistance (max rect (- (abs z) 4)) (res 0.5)))
            (def opened (opening-2d rect 2.0 0.25))
            (body b1 (shape slab))
            (body b2 (shape (extrude-z opened 0 2)))
        "#;
        static CORE: crate::Registry = crate::Registry::new(&[]);
        let doc = Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), &[]).unwrap();
        let ctx = doc.load_ctx();
        let b1 = doc.bodies.iter().find(|b| b.name == "b1").unwrap().shape;
        let t1 = Tape::new(&doc.g, b1);
        for (p, want, tol) in [
            ([0.0, 0.0, 0.0], -4.0, 0.25),
            ([0.0, 0.0, 2.0], -2.0, 0.02),
            ([8.0, 0.0, 0.0], -2.0, 0.02),
            ([11.0, 0.0, 0.0], 1.0, 0.02),
            ([0.0, 0.0, 5.0], 1.0, 0.02),
            ([11.0, 7.0, 5.0], 3.0f64.sqrt(), 0.03),
        ] {
            let got = crate::eval::eval_point(&t1, &ctx, p);
            assert!((got - want).abs() < tol, "slab at {p:?}: got {got}, want {want}");
        }
        let b2 = doc.bodies.iter().find(|b| b.name == "b2").unwrap().shape;
        let t2 = Tape::new(&doc.g, b2);
        // Rounded rect with r=2: corner at (10, 6) has fillet center (8, 4) of radius 2 -> corner diag distance from (10,6) is 2*(sqrt(2)-1) ~ 0.828
        let corner_d = crate::eval::eval_point(&t2, &ctx, [10.0, 6.0, 1.0]);
        assert!((corner_d - (2.0 * (2.0f64.sqrt() - 1.0))).abs() < 0.15, "opened corner at (10,6,1): got {corner_d}");
        assert!(crate::eval::eval_point(&t2, &ctx, [9.9, 0.0, 1.0]) < 0.0);
        assert!(crate::eval::eval_point(&t2, &ctx, [10.1, 0.0, 1.0]) > 0.0);
    }
}
