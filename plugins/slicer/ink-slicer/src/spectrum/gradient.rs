//! Median-cut quantization of placed Ink paint. The samples choose colors and
//! thresholds only. Each cut is evaluated on the original continuous field.

use super::Palette;
use crate::{Result, SlicerError};
use ink_core::eval::{eval_point, eval_points, eval_points_many};
use ink_core::graph::{Graph, NodeId};
use ink_core::tape::Tape;
use ink_kernel::query::bounds;
use ink_lang::view::ModelView;

fn color_bytes(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|x| (255.0 * x.clamp(0.0, 1.0)).round() as u8)
}

impl Palette {
    /// Balance bead volumes independently on disconnected bodies. Otherwise a
    /// tall relief can borrow color from a short patch. Conservatively merge
    /// touching bounds (including transitive contacts) to avoid internal seams.
    pub(crate) fn mix_components(
        &self,
        view: &mut ModelView,
        id: usize,
        nodes: Vec<NodeId>,
        lo: [f64; 3],
        hi: [f64; 3],
    ) -> Vec<Vec<NodeId>> {
        if nodes.len() < 2 || self.swatches[id].components.len() == 1 {
            return vec![nodes];
        }
        type Region = (NodeId, [f64; 3], [f64; 3]);
        let mut components: Vec<Vec<Region>> = Vec::new();
        for node in nodes {
            let Some((a, b, _)) = bounds(&view.clipped(node), &view.ctx, lo, hi) else {
                continue;
            };
            let mut connected = vec![(node, a, b)];
            let mut i = 0;
            while i < components.len() {
                if components[i]
                    .iter()
                    .any(|&(_, c, d)| (0..3).all(|k| a[k] <= d[k] && c[k] <= b[k]))
                {
                    connected.extend(components.remove(i));
                } else {
                    i += 1;
                }
            }
            components.push(connected);
        }
        components
            .into_iter()
            .map(|group| group.into_iter().map(|(node, _, _)| node).collect())
            .collect()
    }

    pub(crate) fn regions(
        &self,
        view: &mut ModelView,
        shape: NodeId,
        rgb: [NodeId; 3],
        lo: [f64; 3],
        hi: [f64; 3],
        bands: usize,
    ) -> Result<Vec<(usize, NodeId, [f64; 3])>> {
        let channels = rgb.map(|n| Tape::new(&view.doc.g, n));
        let mut samples = if rgb.iter().any(|&n| view.doc.g.depends_on_spatial(n)) {
            let solid = view.clipped(shape);
            let Some((lo, hi, _)) = bounds(&solid, &view.ctx, lo, hi) else {
                return Ok(Vec::new());
            };
            // Sample inside this leaf, so small instances and masked gradients
            // get their own budget independent of the surrounding assembly.
            let n = (2 * bands).max(16);
            let points: Vec<_> = (0..n * n * n)
                .map(|i| {
                    let cell = [i % n, (i / n) % n, i / (n * n)];
                    std::array::from_fn(|a| {
                        lo[a] + (hi[a] - lo[a]) * (cell[a] as f64 + 0.5) / n as f64
                    })
                })
                .collect();
            let mut values = Vec::new();
            eval_points(&solid, &view.ctx, &points, &mut values);
            let inside: Vec<_> = points
                .into_iter()
                .zip(&values)
                .filter_map(|(p, d)| (*d <= 0.0).then_some(p))
                .collect();
            if inside.is_empty() {
                return Err(SlicerError::InvalidGeometry(
                    "no solid samples in painted gradient".into(),
                ));
            }
            let paint = Tape::many(&channels.each_ref());
            eval_points_many(&paint, &view.ctx, &inside, &mut values);
            values.as_chunks::<3>().0.to_vec()
        } else {
            vec![
                channels
                    .each_ref()
                    .map(|t| eval_point(t, &view.ctx, [0.0; 3])),
            ]
        };
        for c in samples.iter_mut().flatten() {
            if !c.is_finite() {
                return Err(SlicerError::InvalidGeometry(
                    "non-finite Full Spectrum color".into(),
                ));
            }
            *c = c.clamp(0.0, 1.0);
        }
        if self.explicit {
            if samples.len() != 1 {
                return Err(SlicerError::InvalidConfig(
                    "explicit CMYKW assignments require constant paint".into(),
                ));
            }
            return Ok(vec![(
                self.exact(color_bytes(samples[0]))?,
                shape,
                samples[0],
            )]);
        }
        let mut regions = Vec::new();
        self.cut(
            &mut view.doc.g,
            shape,
            rgb,
            &mut samples,
            bands,
            &mut regions,
        );
        Ok(regions)
    }

    fn cut(
        &self,
        g: &mut Graph,
        shape: NodeId,
        rgb: [NodeId; 3],
        samples: &mut [[f64; 3]],
        bands: usize,
        out: &mut Vec<(usize, NodeId, [f64; 3])>,
    ) {
        if bands > 1 {
            let mut low = [1.0_f64; 3];
            let mut high = [0.0_f64; 3];
            for c in samples.iter() {
                for a in 0..3 {
                    low[a] = low[a].min(c[a]);
                    high[a] = high[a].max(c[a]);
                }
            }
            let (low, high) = (color_bytes(low), color_bytes(high));
            let a = (0..3).max_by_key(|&i| high[i] - low[i]).unwrap();
            if high[a] > low[a] {
                samples.sort_unstable_by(|u, v| u[a].total_cmp(&v[a]));
                let left = bands / 2;
                let desired = samples.len() * left / bands;
                // Never put identical paint values on opposite sides of a cut.
                let i = (1..samples.len())
                    .filter(|&i| color_bytes(samples[i - 1])[a] < color_bytes(samples[i])[a])
                    .min_by_key(|i| i.abs_diff(desired))
                    .unwrap();
                let threshold = g.constant(f64::midpoint(samples[i - 1][a], samples[i][a]));
                let d = g.sub(rgb[a], threshold);
                let air = g.constant(1.0);
                let lt = g.select(d, d, air);
                let ge = g.neg(d);
                let below = g.max(shape, lt);
                let above = g.max(shape, ge);
                let (lower, upper) = samples.split_at_mut(i);
                let start = out.len();
                self.cut(g, below, rgb, lower, left, out);
                self.cut(g, above, rgb, upper, bands - left, out);
                // One recipe on both sides needs no internal zero surface.
                if out.len() == start + 2 && out[start].0 == out[start + 1].0 {
                    out.pop();
                    out[start].1 = shape;
                }
                return;
            }
        }
        let mean = std::array::from_fn(|a| {
            samples.iter().map(|c| c[a]).sum::<f64>() / samples.len() as f64
        });
        let (id, _) = self.nearest(color_bytes(mean));
        let matched = self.swatches[id].rgb.map(|c| f64::from(c) / 255.0);
        out.push((id, shape, matched));
    }
}
