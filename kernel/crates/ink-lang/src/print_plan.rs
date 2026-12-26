//! One reading of the print instructions for the slicer, mesh export and manufacturing checks.
use ink_core::graph::{Graph, NodeId, Var};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A rigid quarter- or half-turn about a model axis through the origin, named as Ink writes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    #[default]
    AsPlaced,
    RotX180,
    RotX90,
    RotXNeg90,
    RotY90,
    RotYNeg90,
}

impl Orientation {
    /// Every pose that puts a different axis-aligned side of the part down, as placed first.
    pub const ALL: [Self; 6] = [Self::AsPlaced, Self::RotX180, Self::RotX90, Self::RotXNeg90, Self::RotY90, Self::RotYNeg90];

    /// The pose as an Ink transform (`rot-x 180`), or `as-placed`.
    pub fn label(self) -> &'static str {
        match self {
            Self::AsPlaced => "as-placed",
            Self::RotX180 => "rot-x 180",
            Self::RotX90 => "rot-x 90",
            Self::RotXNeg90 => "rot-x -90",
            Self::RotY90 => "rot-y 90",
            Self::RotYNeg90 => "rot-y -90",
        }
    }

    /// `node` turned by this rotation: the field at `p` is the original's at `R^T p`, exactly,
    /// since every turn here only swaps and negates axes.
    pub fn apply(self, g: &mut Graph, node: NodeId) -> NodeId {
        if self == Self::AsPlaced {
            return node;
        }
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let mut neg = |a| g.neg(a);
        let (sx, sy, sz) = match self {
            Self::AsPlaced => unreachable!(),
            Self::RotX180 => (x, neg(y), neg(z)),
            Self::RotX90 => (x, z, neg(y)),
            Self::RotXNeg90 => (x, neg(z), y),
            Self::RotY90 => (neg(z), y, x),
            Self::RotYNeg90 => (z, y, neg(x)),
        };
        g.subst(node, &[(Var::X, sx), (Var::Y, sy), (Var::Z, sz)])
    }
}

impl std::str::FromStr for Orientation {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|o| o.label() == s)
            .ok_or_else(|| format!("unknown print orientation '{s}'. Use as-placed, rot-x 180, rot-x 90, rot-x -90, rot-y 90 or rot-y -90"))
    }
}

impl Serialize for Orientation {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.label())
    }
}

impl<'de> Deserialize<'de> for Orientation {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

impl Orientation {
    fn rotation(self) -> [[f64; 3]; 3] {
        let (axis, angle) = match self {
            Self::AsPlaced => (0, 0.),
            Self::RotX180 => (0, 180.),
            Self::RotX90 => (0, 90.),
            Self::RotXNeg90 => (0, -90.),
            Self::RotY90 => (1, 90.),
            Self::RotYNeg90 => (1, -90.),
        };
        let mut v = [0.; 3];
        v[axis] = 1.;
        crate::transform::axis_swap(v.map(Some), Some(angle)).expect("exact quarter turn")
    }
    /// Positive build direction in the coordinates of the unplaced body.
    pub fn up(self) -> [f64; 3] {
        self.rotation()[2]
    }
}

/// A placement in the mechanism is not a placement on the bed. An explicit
/// rotation is relative to the original body, including when the caller has
/// already turned the part to its print pose.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PrintPlan {
    pub orient: Option<Orientation>,
    pub supports: Option<bool>,
}

impl PrintPlan {
    pub fn read(doc: &crate::Doc, it: &crate::Item) -> Result<Self, String> {
        use crate::Value;
        let body = it.instance.as_ref().and_then(|(name, _)| doc.body(name));
        let attr = |name: &str| it.attrs.iter().chain(body.into_iter().flat_map(|b| b.attrs.iter())).find(|(key, _)| key == name).map(|(_, v)| v);
        let orient = match attr("orient") {
            None => None,
            Some(Value::Str(s)) => Some(s.trim().parse().map_err(|e: String| format!("{}: {e}", it.label))?),
            _ => return Err(format!("{}: orient needs a print orientation in quotes", it.label)),
        };
        let supports = match attr("supports") {
            None => None,
            Some(Value::Field(n, _)) if matches!(doc.g.as_const(*n), Some(0. | 1.)) => Some(doc.g.as_const(*n) == Some(1.)),
            Some(Value::Data(d)) if d.value().is_boolean() => d.value().as_bool(),
            _ => return Err(format!("{}: supports must be true or false", it.label)),
        };
        Ok(Self { orient, supports })
    }

    /// Called only on one part for printing. Never turn members of
    /// a mechanical assembly relative to each other in a scene export.
    pub fn place(self, view: &mut crate::view::ModelView, it: &mut crate::Item) -> Result<(), crate::InkError> {
        if let Some(o) = self.orient
            && o != Orientation::AsPlaced
        {
            if let Some((_, xf)) = &mut it.instance {
                // Remove the assembly rotation while keeping its handedness.
                // Reflect across a vertical plane on the bed so up is unchanged.
                view.read(xf.r.as_flattened())?;
                let r = xf.r.map(|row| row.map(|n| view.doc.scalar(n, &view.ctx)));
                let det = ink_core::v3::det3(&r);
                if !det.is_finite() || det == 0. {
                    return Err(crate::InkError::msg(format!("{} has no definite handedness for printing", it.label)));
                }
                let mut bed = o.rotation();
                if det < 0. {
                    bed[0] = bed[0].map(|v| -v);
                }
                xf.r = bed.map(|row| row.map(|v| view.doc.g.constant(v)));
            } else {
                it.shape = o.apply(&mut view.doc.g, it.shape);
            }
        }
        Ok(())
    }
}
