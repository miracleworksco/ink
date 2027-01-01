//! How an assembly with wires stands in the machine: which way is down there, and what is round it. An assembly is built
//! before anything places it. So the first load that comes to wires in one that is not the root asks; a load that only
//! guesses how they lie finds how each stands; and then they are laid, hanging the right way, round all that is there.
//!
//! Wires of two assemblies go round each other too, those of one after the other (`in_turn`): it takes a load more where
//! they come near.
use super::*;
use crate::V3;
use crate::machine::within;
use ink_core::graph::Graph;
use ink_core::interval::I;
use ink_core::v3::{add, direction, dot, scale, sub};
use rayon::prelude::*;

#[cfg(test)]
thread_local! {
    /// How many times this thread read a design only to find how its assemblies stand.
    pub(crate) static FINDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The root's -z, where the design does not say, with `(gravity ...)`.
const DOWN: V3 = [0.0, 0.0, -1.0];
/// How far past where its wires may come an assembly's surroundings are looked for: a tie has a lock beside them, mm.
const BESIDE: f64 = 10.0;
/// Farther than this a wire does not lean on a part, mm.
const LEANS: f64 = 0.1;

ink_core::saved! {
    /// How the assemblies that have wires stand, as a load is told.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub(crate) enum Downs {
        #[default]
        Unasked,
        /// This load is to find it: it guesses its wires.
        Finding,
        Known(Vec<Stands>, Lay),
    }
}

ink_core::saved! {
    #[derive(Clone, Debug, PartialEq)]
    pub(crate) struct Stands {
        name: String,
        down: V3,
        /// A key of how that turns as the machine moves, where it does.
        turn: Option<u128>,
        /// The box in it that its wires are sure to stay in, and a key of all that comes into that from round it.
        reach: Option<[V3; 2]>,
        round: u128,
    }
}

ink_core::saved! {
    /// Whose wires a load lays.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub(crate) enum Lay {
        #[default]
        All,
        /// Every assembly's, for one of them that was asked for by name.
        Asked,
        /// All but those of these assemblies, by their names: the design places them nowhere, and nothing is asked of them.
        /// One is a pattern that is placed with other arguments, or what an import has besides what is taken from it.
        But(Vec<String>),
    }
}

// Keep the little placement expressions across the two loads, never
// graph indices. The warm cache needs only the fingerprint in Downs.
pub(crate) struct Tilt {
    pub key: u128,
    pub axes: [Tape; 3],
    pub ctx: Ctx,
    pub timed: bool,
    pub dependent: bool,
    pub span: Option<(f64, f64)>,
}

/// What is round an assembly, where its wires may come: each part as a field in the assembly's coordinates, by its path in
/// the machine.
#[derive(Default)]
pub(crate) struct Round {
    name: String,
    fields: Graph,
    parts: Vec<(RoundPart, String)>,
    /// The motion of the machine, where a part of it moves over that.
    span: Option<(f64, f64)>,
}

// Node indices here belong to this round's own graph, never the document that made it.
impl Round {
    pub(super) fn keep(&self, w: &mut Saver, graphs: &mut Vec<Vec<u8>>) -> Option<()> {
        let fields = if self.parts.is_empty() { Vec::new() } else { self.fields.save()? };
        ink_core::saved!(to w; self.name, self.parts, self.span, fields.len());
        graphs.extend(fields);
        Some(())
    }

    pub(super) fn read(r: &mut Loader, file: &ink_kernel::cache::Parts, start: &mut usize) -> Option<Self> {
        let (name, parts, span, count): (_, Vec<(RoundPart, String)>, _, usize) = Save::load(r)?;
        let fields = if count == 0 && parts.is_empty() {
            Graph::new()
        } else {
            Graph::load(&|i, buf| {
                if i >= count {
                    return None;
                }
                file.read_over(start.checked_add(i)?, buf)
            })?
        };
        *start = start.checked_add(count)?;
        let valid = |n: NodeId| (n as usize) < fields.nodes.len();
        parts.iter().all(|((still, moving), _)| valid(*still) && moving.is_none_or(valid)).then_some(Self { name, fields, parts, span })
    }
}

/// A part as it stands where the model loads, and as it goes from there, where wires that move have to know.
type RoundPart = (NodeId, Option<NodeId>);

/// A place of an assembly that has wires.
struct Place {
    def: String,
    path: String,
    at: Xf,
    stands: Stood,
}

/// Where something stands as the model loads: its middle, and its axes.
type Stood = (V3, [V3; 3]);

/// Part of a machine as it is seen from an assembly: its shape, where that stands there, and its path in the machine.
struct Seen {
    shape: NodeId,
    at: Stood,
    /// As a field in the assembly's coordinates that reads t, where it moves there and the assembly has wires that move.
    moving: Option<NodeId>,
    path: String,
}

/// Where what stands `at` a place is to one who stands at `from`. (To a nanometre: what is turned back by turning it on is
/// where it was.)
fn seen_from((from, axes): &Stood, (at, turned): &Stood) -> Stood {
    let near = |v: V3| v.map(|x| (x * 1e9).round() / 1e9 + 0.0);
    let to = |v: V3| near(axes.map(|a| dot(a, v)));
    (to(sub(*at, *from)), turned.map(to))
}

/// The box that all of a wire stays in, however it lies, `long` between these ends and reaching so far `beside` its middle: none
/// of it is farther from the two together than it is long. It holds for every end and length in the intervals.
pub(crate) fn wire_stays([a, b]: [[I; 3]; 2], long: I, beside: f64) -> [I; 3] {
    use ink_core::interval::{bin, hull, un};
    let of = |op: BinOp, a: I, b: I| bin(op, a, b).0;
    let zero = I::point(0.0);
    std::array::from_fn(|i| {
        let across = (0..3).filter(|&j| j != i).fold(zero, |all, j| of(BinOp::Add, all, un(UnOp::Square, of(BinOp::Sub, b[j], a[j]))));
        let along = un(UnOp::Sqrt, of(BinOp::Max, of(BinOp::Sub, un(UnOp::Square, long), across), zero)).hi;
        let twice = of(BinOp::Add, of(BinOp::Add, a[i], b[i]), I::new(-along, along));
        let all = hull(I::new(0.5 * twice.lo, 0.5 * twice.hi), hull(a[i], b[i]));
        of(BinOp::Add, all, I::new(-beside, beside))
    })
}

/// Moments all through a motion: evenly apart, where it loads first.
fn moments((a, b): (f64, f64)) -> Vec<f64> {
    std::iter::once(0.0).chain((0..=32).map(|k| a + (b - a) * f64::from(k) / 32.0)).collect()
}

/// What a load found of that.
#[derive(Default)]
pub(crate) enum Hung {
    /// Its wires hang as the design places them, or it is of no use to lay them otherwise.
    #[default]
    Right,
    Asks,
    Otherwise(Vec<Stands>, Lay, HashMap<String, Arc<Tilt>>, Vec<Arc<Round>>),
    /// One of its assemblies stands in two places that ask two shapes of its wires.
    Twice,
    /// Wires that were left unlaid are asked for.
    Lay,
}

impl Doc {
    /// Loads until the wires hang as what is loaded places them.
    pub(super) fn load_hung(
        registry: &'static Registry,
        mut origin: Origin,
        overrides: &[(String, Given)],
        coordinates_of: Option<(String, bool)>,
        claim_materials: bool,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let began = std::time::SystemTime::now();
        // What the loads before the last read is behind that too: they found how the machine stands.
        let before = load::FilesRead::default();
        for _ in 0..12 {
            origin.hung = Default::default();
            origin.left = Default::default();
            let finding = origin.downs == Downs::Finding;
            #[cfg(test)]
            FINDS.set(FINDS.get() + finding as usize);
            let loaded = if finding {
                let origin = Origin { read_as: As::Model, record_construction: false, guessing: None, ..origin.clone() };
                // Inside a simulation it is still the one that simulates: a load that did not know would simulate it again.
                let states = coordinates_of.clone().filter(|(_, states)| *states);
                Self::load_origin_once(registry, origin, overrides, states, false)
            } else {
                Self::load_origin_once(registry, origin.clone(), overrides, coordinates_of.clone(), claim_materials)
            };
            let loaded = loaded.map(|mut d| {
                d.note_reads(&before);
                d
            });
            let loaded = loaded.map_err(|(e, mut files)| {
                files.extend(origin.reads.beyond(files.iter()));
                files.extend(before.beyond(files.iter()));
                (e, files)
            });
            let hung = std::mem::take(&mut *origin.hung.lock().unwrap_or_else(|e| e.into_inner()));
            // What a load that left wires unlaid stumbles over may be one of those.
            let missed = loaded.as_ref().is_err_and(|(e, _)| e.open.is_none()) && origin.left.load(std::sync::atomic::Ordering::Relaxed);
            origin.downs = match (hung, &origin.downs) {
                (Hung::Lay, Downs::Known(stands, _)) => Downs::Known(stands.clone(), Lay::All),
                (_, Downs::Known(stands, Lay::But(_))) if missed => Downs::Known(stands.clone(), Lay::All),
                // (It started from what another load had found of it.)
                (Hung::Lay, Downs::Unasked) => Downs::Finding,
                (_, Downs::Unasked) if missed => Downs::Finding,
                (Hung::Asks, _) => Downs::Finding,
                (Hung::Otherwise(stands, lay, tilts, round), was) => {
                    let lay = if let Downs::Known(_, lay) = was { lay.clone() } else { lay };
                    (origin.tilts, origin.round) = (tilts, round);
                    Downs::Known(stands, lay)
                }
                // (What is wrong with it is said by the load that lays them.)
                (Hung::Right | Hung::Lay, _) if finding => Downs::Known(Vec::new(), Lay::All),
                (Hung::Right | Hung::Twice | Hung::Lay, _) => {
                    // Keep the surrounding fields for machines with moving wires, where finding them
                    // again means guessing all the wires. Leave static loads' small record as it was.
                    if let Ok(d) = &loaded
                        && matches!(origin.downs, Downs::Known(_, Lay::All | Lay::But(_)))
                        && origin.tilts.is_empty()
                        && !origin.read_as.guesses()
                        && d.refused.is_empty()
                        && !d.needs_full_eval()
                        && (origin.round.iter().all(|r| r.parts.is_empty()) || d.assemblies.iter().any(|a| !a.free_wires.is_empty()))
                        && let Some(stood) = warm::stored::Stood::of(&origin, overrides, d)
                    {
                        let read_color = origin.read_color.load(std::sync::atomic::Ordering::Relaxed);
                        stood.keep(d, &origin.downs, &origin.round, began, read_color);
                    }
                    return loaded;
                }
            };
            before.add_of(&loaded);
        }
        Err((InkError::msg("how an assembly's wires lie turns on what is round it, and that on how they lie: make and place nothing by reading them"), before.all()))
    }

    fn hung(&self, what: Hung) {
        if let Some(o) = &self.source {
            *o.hung.lock().unwrap_or_else(|e| e.into_inner()) = what;
        }
    }

    /// Whether the wires of the assembly being built are left unlaid.
    pub(super) fn leaves_unlaid(&self) -> bool {
        let name = &self.building.as_ref().expect("wires are an assembly's").asm.name;
        let Some(o) = self.source.as_ref().filter(|o| matches!(&o.downs, Downs::Known(_, Lay::But(names)) if names.contains(name))) else { return false };
        o.left.store(true, std::sync::atomic::Ordering::Relaxed);
        true
    }

    /// The assemblies with wirings that are nowhere in the machine, nor in another that the file has beside it.
    fn asks_nothing_of(&self) -> Lay {
        let mut asked: HashSet<&str> = HashSet::new();
        let beside = self.top_assemblies().into_iter().filter(|n| self.assembly(n).is_some_and(|a| a.params.is_empty()));
        let mut left: Vec<&str> = self.default_target_name().into_iter().chain(beside).collect();
        while let Some(a) = left.pop().and_then(|n| self.assembly(n)) {
            if asked.insert(&a.name) {
                left.extend(a.instances.iter().map(|i| i.child.as_str()).filter(|n| self.assembly(n).is_some()));
            }
        }
        Lay::But(self.assemblies.iter().filter(|a| (a.unlaid || !a.wirings.is_empty()) && !asked.contains(a.name.as_str())).map(|a| a.name.clone()).collect())
    }

    /// Whether an assembly, or anything in it, has wires that were not laid.
    fn has_unlaid(&self, def: &str) -> bool {
        let (mut seen, mut left) = (HashSet::new(), vec![def]);
        while let Some(a) = left.pop().and_then(|n| self.assembly(n)) {
            if a.unlaid {
                return true;
            }
            left.extend(a.instances.iter().map(|i| i.child.as_str()).filter(|n| self.assembly(n).is_some() && seen.insert(n.to_string())));
        }
        false
    }

    /// Whether anything placed under `path`, the assembly or body `def`, matches a target with a `*`.
    fn places_like(&self, def: &str, path: &str, target: &str) -> bool {
        let under = || self.assembly(def).is_some_and(|a| a.instances.iter().any(|i| self.places_like(&i.child, &format!("{path}/{}", i.name), target)));
        crate::matches(target, path) || under()
    }

    /// Whether what a target names has wires that were not laid, or may be one of them.
    pub(crate) fn lacks_wires(&self, target: &str) -> bool {
        if target.contains('*') {
            // (What is placed is named first, and has its wires: `targets_like`.)
            let unlaid = self.assemblies.iter().any(|a| a.unlaid && crate::matches(target, &a.name));
            return unlaid && self.default_target_name().is_none_or(|root| !self.places_like(root, root, target));
        }
        let mut path = target.split('/');
        let mut at = path.next().and_then(|n| self.assembly(n));
        for name in path {
            let Some(a) = at.filter(|a| !a.unlaid) else { break };
            at = a.instances.iter().find(|i| i.name == name).and_then(|i| self.assembly(&i.child));
        }
        at.is_some_and(|a| self.has_unlaid(&a.name))
    }

    /// This design, with wires in all that is asked for by name: an assembly it places nowhere has them laid now.
    pub fn laid_for(self, target: Option<&str>) -> R<Doc> {
        if target.is_some_and(|t| self.lacks_wires(t)) { self.with_wires() } else { Ok(self) }
    }

    pub(crate) fn with_wires(&self) -> R<Doc> {
        let Some(mut origin) = self.source.clone() else { return Err(InkError::msg("only a document loaded from a source can be loaded again")) };
        if let Downs::Known(_, lay) = &mut origin.downs {
            *lay = Lay::Asked;
        }
        let mut d = Self::load_origin(self.registry, origin, &self.overrides, None, self.claim_materials).map_err(|(e, _)| e)?;
        // (Where its file was looked for, which this load was told.)
        let had = load::FilesRead::default();
        had.add(self.files_to_watch());
        d.note_reads(&had);
        Ok(d)
    }

    pub(super) fn has_wires(&self) -> bool {
        self.assemblies.iter().any(|a| a.wirings.iter().any(|w| !w.wires.is_empty()))
    }

    /// Which way is down in the assembly being built, as it stands in the design.
    pub(super) fn down_here(&self, at: &Sexp) -> R<V3> {
        let name = &self.building.as_ref().expect("wires are an assembly's").asm.name;
        match self.source.as_ref().map(|o| (&o.downs, o.read_as)) {
            Some((Downs::Known(stands, _), _)) => Ok(stands.iter().find(|s| s.name == *name).map_or(DOWN, |s| s.down)),
            Some((Downs::Unasked, As::Model | As::Pose | As::Drawing | As::Live)) if name != "root" => {
                self.hung(Hung::Asks);
                Err(self.err(at, "how it stands in the machine is not known yet"))
            }
            _ => Ok(DOWN),
        }
    }

    pub(super) fn tilt_here(&self) -> Option<Arc<Tilt>> {
        let name = &self.building.as_ref()?.asm.name;
        self.source.as_ref()?.tilts.get(name).cloned()
    }

    /// Which way is down as what stands at `at` sees it: a fixed number wherever that is the same at every t and every slider, as it is
    /// about an upright axis, however its placement is worked out.
    pub(super) fn gravity_at(&mut self, at: &Xf, world: V3) -> [NodeId; 3] {
        let zero = self.g.constant(0.);
        let v = world.map(|x| self.g.constant(x));
        std::array::from_fn(|i| {
            let down = crate::transform::frame_dot(&mut self.g, zero, at.r.map(|r| r[i]), v);
            let stands = self.load_eval(down);
            let stands = self.g.constant(stands);
            if self.off(down, stands).is_some() { stands } else { down }
        })
    }

    pub(super) fn world_down(&self) -> V3 {
        self.registry.packages.iter().find_map(|p| p.down(self)).and_then(direction).unwrap_or(DOWN)
    }

    /// What is round the assembly being built, where the machine has it, in its coordinates and as far as its wires may come: by
    /// its path in the machine, as the model loads, and as it goes from there.
    pub(super) fn round_here(&mut self) -> Vec<(String, NodeId, Option<NodeId>)> {
        let name = &self.building.as_ref().expect("wires are an assembly's").asm.name;
        let Some(round) = self.source.as_ref().and_then(|o| o.round.iter().find(|r| r.name == *name)).cloned() else { return Vec::new() };
        let nodes: Vec<NodeId> = round.parts.iter().flat_map(|((still, moving), _)| [*still, moving.unwrap_or(*still)]).collect();
        let made = self.g.graft(&round.fields, &nodes, None, &[]);
        let mut out = Vec::new();
        for (n, ((_, moving), path)) in made.chunks(2).zip(&round.parts) {
            n.iter().for_each(|&n| _ = self.placed_labels.entry(n).or_insert_with(|| path.clone()));
            out.push((path.clone(), n[0], moving.map(|_| n[1])));
        }
        out
    }

    /// The motion of what is round the assembly being built, where that moves there.
    pub(super) fn round_span(&self) -> Option<(f64, f64)> {
        let name = &self.building.as_ref()?.asm.name;
        self.source.as_ref()?.round.iter().find(|r| r.name == *name)?.span
    }

    /// The motion of the whole machine, as its own file states it.
    fn machine_span(&self) -> Option<(f64, f64)> {
        self.span_of(Scope { file: 1 }).or(self.spans_hull()).map(|(a, b)| (a.min(0.0), b.max(0.0)))
    }

    /// Once all is placed: whether every wire was laid as it hangs there, and round what is there, or how it is to be. An
    /// assembly is drawn once, however often it is placed: its wires have to do in all of its places.
    pub(super) fn downs(&mut self) -> R<()> {
        let Some(root) = self.default_target_name().map(str::to_string).filter(|r| self.assembly(r).is_some()) else { return Ok(()) };
        if self.has_unlaid(&root) {
            self.hung(Hung::Lay);
            return Ok(());
        }
        let Some(told) = self.source.as_ref().map(|o| o.downs.clone()).filter(|_| self.has_wires()) else { return Ok(()) };
        let world = self.world_down();
        let (mut places, at) = (Vec::new(), self.identity());
        self.wired_under(&root, &root, &at, &mut places);
        let items = self.flatten(&root, &at, &root, &[]).map_err(InkError::msg)?;
        let stood = self.all_stand(items.iter().map(|i| i.instance.as_ref().map_or(at, |x| x.1)).chain(places.iter().map(|p| p.at)));
        places.iter_mut().zip(&stood[items.len()..]).for_each(|(p, at)| p.stands = *at);
        let items: Vec<(Item, Stood)> = items.into_iter().zip(stood).collect();
        let turns = self.in_turn(&places);
        // The wires, cores and ties of each that lie as these did: by their paths, and whose they are.
        let mut lying: Vec<(String, usize)> = Vec::new();
        for p in &places {
            let turn = turns.iter().position(|t| *t == p.def).expect("each has its turn");
            for w in &self.assembly(&p.def).expect("it is placed").wirings {
                // (One that was refused is in nothing's way: it has no turn.)
                let wires = w.wires.iter().flat_map(|x| x.bodies().map(move |n| (n, if x.refused.is_some() { usize::MAX } else { turn })));
                lying.extend(wires.chain(w.ties.iter().map(|t| (t.name.as_str(), turn))).map(|(n, turn)| (format!("{}/{}/{n}", p.path, w.name), turn)));
            }
        }
        // Where the machine says that wires of a place may meet what is round it, that is not in their way.
        let contacts: Vec<(String, String, NodeId)> = match places.iter().any(|p| p.path != root) {
            true => self.relations_under(&root).into_iter().filter_map(|r| Some((r.a, r.b, r.zone?))).collect(),
            false => Vec::new(),
        };
        let may_touch = |path: &str| -> Vec<(&str, NodeId)> {
            let wires = |end: &str| lying.iter().any(|(l, _)| within(l, path) && within(l, end));
            contacts.iter().flat_map(|(a, b, zone)| [(a, b, zone), (b, a, zone)]).filter(|(a, b, _)| !within(b, path) && wires(a)).map(|(_, b, zone)| (b.as_str(), *zone)).collect()
        };
        let (mut stands, mut tilts, mut round) = (Vec::new(), HashMap::new(), Vec::new());
        for (turn, def) in turns.iter().enumerate() {
            let here: Vec<&Place> = places.iter().filter(|p| p.def == *def).collect();
            let (down, tilt) = self.down_in(&here, world)?;
            let known = if let Downs::Known(known, _) = &told { known.iter().find(|s| s.name == *def) } else { None };
            let reach = self.wires_reach(def, known.and_then(|s| s.reach));
            // Nothing that is in it; and of wires, those that are laid before its own.
            let before = |label: &str| lying.iter().find(|l| l.0 == label).is_none_or(|l| told != Downs::Finding && l.1 < turn);
            let seen: Vec<Vec<Seen>> =
                here.iter().map(|p| self.seen_near(p, items.iter().filter(|(i, _)| !within(&i.label, &p.path) && before(&i.label)), &may_touch(&p.path), reach)).collect();
            let (all, key) = self.round_of(def, &seen);
            // Only the machine itself has no outside and no second placement. Its search box can grow
            // as guesses become real wires without changing what any wire was laid round.
            let root_only = matches!(here.as_slice(), [p] if p.path == root) && all.parts.is_empty();
            let (mut all, mut new) = (Arc::new(all), Stands { name: def.clone(), down, turn: tilt.as_ref().map(|t| t.key), reach: (!root_only).then_some(reach), round: key });
            // They were laid round something else, and lie as well round this: they stay.
            if let Some(known) = known.filter(|k| k.round != key && **k == Stands { round: k.round, ..new.clone() })
                && let Some(was) = self.source.as_ref().and_then(|o| o.round.iter().find(|r| r.name == *def)).cloned()
                && self.lie_as_well(def, &was, &seen, reach)?
            {
                (all, new) = (was, known.clone());
            }
            if known == Some(&new) {
                self.does_everywhere(def, &here, &seen, reach)?;
            }
            tilts.extend(tilt.map(|t| (def.clone(), t)));
            stands.push(new);
            round.push(all);
        }
        let right = match &told {
            Downs::Known(known, _) => match (known.as_slice(), stands.as_slice()) {
                // A lone moving loom has no other placement to clear and never uses lie_as_well.
                // We searched its full new reach above. Only what it found can change the lay.
                ([was], [now]) if places.len() == 1 && self.has_moving_wires(&now.name) => *was == Stands { reach: was.reach, ..now.clone() },
                _ => *known == stands,
            },
            // Only the root's own wires were laid.
            Downs::Unasked => round.iter().all(|r| r.parts.is_empty()) && stands.iter().all(|s| s.down == DOWN && s.turn.is_none()),
            Downs::Finding => false,
        };
        if !right {
            self.hung(Hung::Otherwise(stands, self.asks_nothing_of(), tilts, round));
        }
        Ok(())
    }

    fn wired_under(&mut self, def: &str, path: &str, at: &Xf, out: &mut Vec<Place>) {
        let Some(a) = self.assembly(def) else { return };
        if a.wirings.iter().any(|w| !w.wires.is_empty()) {
            out.push(Place { def: def.into(), path: path.into(), at: *at, stands: Default::default() });
        }
        for (name, child, there) in a.instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at)).collect::<Vec<_>>() {
            let there = self.compose(&there, at);
            self.wired_under(&child, &format!("{path}/{name}"), &there, out);
        }
    }

    /// The assemblies that have wires, in the order those are laid where they come near: what is in one before it, as it
    /// is wired before it is put there, and else the one with the thickest wire first. Of two alike that is told by where their
    /// wires end in the machine, and not by a name or by how long they came out, which another load may change.
    fn in_turn(&self, places: &[Place]) -> Vec<String> {
        let alike = |def: &str| {
            let wires: Vec<&crate::wiring::Wire> = self.assembly(def).into_iter().flat_map(|a| &a.wirings).flat_map(|w| &w.wires).collect();
            let mut ends: Vec<V3> = Vec::new();
            for x in &wires {
                for (k, stretch) in [x.stretches.first(), x.stretches.last()].into_iter().enumerate() {
                    // (Where a jacket ends is found as its cores are laid.)
                    if let Some(own) = stretch.and_then(|s| s.ends).filter(|_| x.loose.iter().all(|l| l.side != k)) {
                        let (line, on) = own[k];
                        ends.push(on.map_or(line[0], |on| (0..3).fold(on.t.map(|n| self.load_eval(n)), |p, j| add(p, scale(on.r.map(|row| self.load_eval(row[j])), line[0][j])))));
                    }
                }
                ends.extend(x.loose.iter().map(|l| l.at[1][0]));
            }
            let there = |p: &Place| ends.iter().map(|e| (0..3).fold(p.stands.0, |at, j| add(at, scale(p.stands.1[j], e[j])))).chain([p.stands.0]).collect::<Vec<_>>();
            let mut spots: Vec<[i64; 3]> = places.iter().filter(|p| p.def == def).flat_map(there).map(|at| at.map(|x| (x * 1e6).round() as i64)).collect();
            spots.sort_unstable();
            let thick = wires.iter().map(|w| w.make.radius).fold(0.0, f64::max);
            (thick, spots)
        };
        let names: std::collections::BTreeSet<&str> = places.iter().map(|p| p.def.as_str()).collect();
        let mut left: Vec<(&str, (f64, Vec<[i64; 3]>))> = names.into_iter().map(|def| (def, alike(def))).collect();
        left.sort_by(|(_, a), (_, b)| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut left: Vec<&str> = left.into_iter().map(|l| l.0).collect();
        let mut out: Vec<String> = Vec::new();
        while !left.is_empty() {
            let holds = |of: &str, def: &str| places.iter().filter(|p| p.def == of).any(|p| places.iter().any(|q| q.def == def && q.path != p.path && within(&q.path, &p.path)));
            let next = left.iter().position(|of| !left.iter().any(|def| def != of && holds(of, def))).expect("no assembly is in itself");
            out.push(left.remove(next).into());
        }
        out
    }

    /// Placements as they stand where the model loads.
    fn all_stand(&self, at: impl Iterator<Item = Xf>) -> Vec<Stood> {
        self.stand_at(&at.collect::<Vec<_>>(), &[0.0]).into_iter().map(|at| at[0]).collect()
    }

    /// Placements all through the machine's motion: evenly apart, where it loads first.
    fn stand_over(&self, at: &[Xf]) -> Vec<Vec<Stood>> {
        let moves = |x: &Xf| x.t.into_iter().chain(x.r.concat()).any(|n| self.g.depends_on_t(n));
        let times: Vec<f64> = match self.machine_span().filter(|_| at.iter().any(moves)) {
            Some(span) => moments(span),
            None => vec![0.0],
        };
        self.stand_at(at, &times)
    }

    fn stand_at(&self, at: &[Xf], times: &[f64]) -> Vec<Vec<Stood>> {
        if at.is_empty() {
            return Vec::new();
        }
        // Its middle, and then its axes one by one.
        let nodes: Vec<NodeId> = at.iter().flat_map(|x| x.t.into_iter().chain((0..3).flat_map(move |k| x.r.map(|row| row[k])))).collect();
        let mut out = Vec::new();
        ink_core::eval::eval_times_many(&Tape::from_roots(&self.g, &nodes), &self.load_ctx_for(&nodes), [0.0; 3], times, &mut out);
        let vector = |x: &[f64], k: usize| std::array::from_fn(|i| x[3 * k + i]);
        let stood = |x: &[f64]| (vector(x, 0), std::array::from_fn(|k| vector(x, k + 1)));
        (0..at.len()).map(|n| out.chunks(nodes.len()).map(|moment| stood(&moment[12 * n..12 * (n + 1)])).collect()).collect()
    }

    /// What stands `at` a place, as one who stands in `p` sees it go by, in the assembly's coordinates: none where neither goes
    /// anywhere to the other, whatever carries the two.
    fn goes_by(&mut self, shape: NodeId, at: &Xf, p: &Place) -> Option<NodeId> {
        let both = self.stand_over(&[*at, p.at]);
        let seen: Vec<Stood> = both[0].iter().zip(&both[1]).map(|(it, me)| seen_from(me, it)).collect();
        let near = |a: &V3, b: &V3| (0..3).all(|i| (a[i] - b[i]).abs() <= 1e-6);
        let along = seen.iter().all(|s| near(&s.0, &seen[0].0) && (0..3).all(|k| near(&s.1[k], &seen[0].1[k])));
        if along && !self.g.depends_on_t(shape) {
            return None;
        }
        let back = self.inverse(&p.at);
        let at = self.compose(at, &back);
        let map = self.inverse_map(&at);
        Some(self.g.subst(shape, &map))
    }

    /// Whether an assembly has wires that bend as the machine moves.
    fn has_moving_wires(&self, def: &str) -> bool {
        self.assembly(def).is_some_and(|a| !a.free_wires.is_empty())
    }

    /// Which way is down in an assembly, in all of its places, and how that turns where it does.
    #[allow(clippy::type_complexity)]
    fn down_in(&mut self, here: &[&Place], world: V3) -> R<(V3, Option<Arc<Tilt>>)> {
        let mut out: Option<(V3, Option<Arc<Tilt>>)> = None;
        for p in here {
            let axes = self.gravity_at(&p.at, world);
            let timed = axes.iter().any(|&n| self.g.depends_on_t(n));
            let turn = (timed || !self.params_read(&axes).is_empty()).then(|| {
                let ctx = self.load_ctx_for(&axes);
                let span = self.spans_hull();
                let dependent = !self.solves_read(&axes).is_empty();
                let mut key = crate::graph::Fingerprint::default();
                self.g.fingerprint(&axes, &ctx.params, false, &mut key);
                key.word(dependent as u64);
                if let Some((a, b)) = span {
                    key.f64(a).f64(b);
                }
                Arc::new(Tilt { key: key.value(), axes: axes.map(|n| Tape::new(&self.g, n)), ctx, timed, dependent, span })
            });
            let down = seen_from(&([0.0; 3], p.stands.1), &(world, [[0.0; 3]; 3])).0;
            match &out {
                Some((o, t)) if *o != down || t.as_ref().map(|t| t.key) != turn.as_ref().map(|t| t.key) => {
                    let what = format!("which hang by their weight, and it stands two ways up: as {} and as {}", here[0].path, p.path);
                    return Err(self.twice(&p.def, &what));
                }
                Some(_) => {}
                None => out = Some((down, turn)),
            }
        }
        Ok(out.expect("it is placed"))
    }

    /// Where the wires of an assembly are written.
    fn wires_at(&self, def: &str) -> (String, u32) {
        let site = self.assembly(def).and_then(|a| a.wirings.iter().find(|w| !w.wires.is_empty())?.site.clone());
        site.map_or_else(Default::default, |(file, line, _)| (file.to_string(), line))
    }

    /// What is not shown clear once the time is up may be clear: then it says nothing of how wires lie.
    fn in_time(&mut self, def: &str) -> R<()> {
        if !self.nobody_waits()() {
            return Ok(());
        }
        let (file, line) = self.wires_at(def);
        Err(InkError { file, line, ..self.unwaited(&Sexp::new(SK::List(Arc::new([])), 0, 0)) })
    }

    fn twice(&self, def: &str, what: &str) -> InkError {
        self.hung(Hung::Twice);
        let (file, line) = self.wires_at(def);
        InkError {
            file,
            line,
            hint: Some("give each place an assembly of its own, or write the wiring in the assembly that places them, which can name what is in them: (wire NAME INSTANCE/PART/PORT/PIN ...)".into()),
            ..InkError::msg(format!("assembly '{def}' has wires, {what}"))
        }
    }

    /// The box, in an assembly, that its wires stay in whichever way they go: none is farther from its two ends together than
    /// it is long. As `known` where that will do, and else with some to spare.
    fn wires_reach(&self, def: &str, known: Option<[V3; 2]>) -> [V3; 2] {
        // Each by its two ends, wherever those go, how long and how thick it is, and how far it is kept from all else.
        let mut wires: Vec<([V3; 2], f64, f64)> = Vec::new();
        let mut ends: Vec<Option<Xf>> = Vec::new();
        for w in &self.assembly(def).expect("it is placed").wirings {
            let keeps = w.clearance.unwrap_or(0.0) + BESIDE;
            for x in &w.wires {
                // (What lies in a cable chain is in its links.)
                let free = x.stretches.iter().filter_map(|s| Some((s.ends?, s.length, x.make.radius)));
                for (at, long, radius) in free.chain(x.loose.iter().map(|c| (c.at.map(|at| (at, None)), c.length, c.make.radius))) {
                    wires.push((at.map(|e| e.0[0]), long, radius + keeps));
                    ends.extend(at.map(|e| e.1));
                }
            }
        }
        let moves: Vec<Xf> = ends.iter().flatten().copied().collect();
        let mut stood = self.stand_over(&moves).into_iter();
        let still: Vec<Stood> = vec![([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])];
        let ends: Vec<Vec<Stood>> = ends.iter().map(|on| on.map_or_else(|| still.clone(), |_| stood.next().expect("one each"))).collect();
        let box_of = |spare: bool| {
            let mut out = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
            for ((at, long, beside), on) in wires.iter().zip(ends.chunks(2)) {
                for k in 0..on[0].len().max(on[1].len()) {
                    let place = |i: usize| {
                        let (mid, axes) = &on[i][k.min(on[i].len() - 1)];
                        (0..3).fold(*mid, |p, j| add(p, scale(axes[j], at[i][j])))
                    };
                    let long = long * if spare { 1.2 } else { 1.0 };
                    let stays = wire_stays([place(0), place(1)].map(|p| p.map(I::point)), I::point(long), *beside);
                    for i in 0..3 {
                        out[0][i] = out[0][i].min(stays[i].lo);
                        out[1][i] = out[1][i].max(stays[i].hi);
                    }
                }
            }
            out
        };
        let least = box_of(false);
        let Some(known) = known else { return box_of(true) };
        let does = (0..3).all(|i| known[0][i] <= least[0][i] && least[1][i] <= known[1][i]);
        let wide = if does { known } else { box_of(true) };
        [std::array::from_fn(|i| known[0][i].min(wide[0][i])), std::array::from_fn(|i| known[1][i].max(wide[1][i]))]
    }

    /// Those of `items` that come into this box of an assembly in its place `p`, as the machine stands where it loads: each
    /// without where its wires `may_touch` it.
    fn seen_near<'a>(&mut self, p: &Place, items: impl Iterator<Item = &'a (Item, Stood)>, may_touch: &[(&str, NodeId)], [lo, hi]: [V3; 2]) -> Vec<Seen> {
        let middle = self.identity();
        let mut items: Vec<((NodeId, Xf, Stood), &Item)> = items.map(|(i, at)| ((i.shape, i.instance.as_ref().map_or(middle, |x| x.1), *at), i)).collect();
        let mut nodes: Vec<NodeId> = Vec::new();
        for ((shape, xf, at), i) in &mut items {
            let mut node = self.placed_field(i);
            let zones: Vec<NodeId> = may_touch.iter().filter(|(on, _)| within(&i.label, on)).map(|z| z.1).collect();
            for &zone in &zones {
                let out = self.g.neg(zone);
                node = self.g.max(node, out);
            }
            if !zones.is_empty() {
                (*shape, *xf, *at) = (node, middle, ([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
            }
            nodes.push(node);
        }
        // The box round that box, in the machine.
        let (at, axes) = &p.stands;
        let mid = (0..3).fold(*at, |m, k| add(m, scale(axes[k], 0.5 * (lo[k] + hi[k]))));
        let round = std::array::from_fn(|i| {
            let half: f64 = (0..3).map(|k| axes[k][i].abs() * 0.5 * (hi[k] - lo[k])).sum();
            I::new(mid[i] - half, mid[i] + half)
        });
        let ctx = self.load_ctx_for(&nodes);
        let near = self.route_near(&nodes, &[round], &ctx);
        // (To wires that move all that moves there may come near.)
        let follows = self.has_moving_wires(&p.def);
        let moving: Vec<Option<NodeId>> = items.iter().map(|((shape, xf, _), _)| self.goes_by(*shape, xf, p).filter(|_| follows)).collect();
        let near: Vec<_> = items.into_iter().zip(nodes).zip(moving).zip(near).filter(|(n, near)| *near || n.1.is_some()).map(|n| n.0).collect();
        // Wires are laid again where what is near them has changed. In a drawing they lie where they were laid as a slider
        // moves it, as all wires do that ride one part (`sliders_held`): it moves live.
        if !near.is_empty() {
            let mut read = self.params_read(&near.iter().map(|n| n.0.1).chain(p.at.r.concat()).chain(p.at.t).collect::<Vec<_>>());
            read.retain(|&k| self.drawing.is_none() || !self.is_slider(k));
            self.found_of(read, &ctx);
        }
        near.into_iter().map(|((((shape, _, at), i), _), moving)| Seen { shape, at: seen_from(&p.stands, &at), moving, path: i.label.clone() }).collect()
    }

    /// What is seen from an assembly, in a graph, in its coordinates.
    fn seen_in(&self, g: &mut Graph, seen: &[&Seen]) -> Vec<NodeId> {
        let shapes: Vec<NodeId> = seen.iter().map(|s| s.shape).collect();
        let ctx = self.load_ctx_for(&shapes);
        let made = g.graft(&self.g, &shapes, Some(ctx.t), &ctx.params);
        let xyz = [Var::X, Var::Y, Var::Z];
        let mut place = |(shape, s): (NodeId, &&Seen)| {
            let (at, axes) = &s.at;
            let off: [NodeId; 3] = std::array::from_fn(|i| {
                let (x, by) = (g.var(xyz[i]), g.constant(at[i]));
                g.sub(x, by)
            });
            let map = std::array::from_fn::<_, 3, _>(|k| {
                let along = std::array::from_fn::<_, 3, _>(|i| {
                    let a = g.constant(axes[k][i]);
                    g.mul(a, off[i])
                });
                (xyz[k], along.into_iter().reduce(|a, b| g.add(a, b)).expect("three"))
            });
            g.subst(shape, &map)
        };
        made.into_iter().zip(seen).map(&mut place).collect()
    }

    /// All that is seen round an assembly from its places, once each and in an order that turns on what they are alone.
    fn round_of(&self, def: &str, seen: &[Vec<Seen>]) -> (Round, u128) {
        let (mut fields, seen) = (Graph::new(), seen.iter().flatten().collect::<Vec<_>>());
        let still = self.seen_in(&mut fields, &seen);
        let moving = self.seen_going(&mut fields, &seen);
        let span = self.machine_span().filter(|_| moving.iter().any(Option::is_some));
        let mut all: Vec<(u128, (RoundPart, String))> = Vec::new();
        for ((still, moving), s) in still.into_iter().zip(moving).zip(&seen) {
            let mut key = crate::graph::Fingerprint::default();
            fields.fingerprint(&std::iter::once(still).chain(moving).collect::<Vec<_>>(), &[], false, &mut key);
            all.push((key.value(), ((still, moving), s.path.clone())));
        }
        all.sort();
        all.dedup_by_key(|a| a.0);
        let mut key = crate::graph::Fingerprint::default();
        all.iter().for_each(|a| _ = key.key(a.0));
        if let Some((a, b)) = span {
            key.f64(a).f64(b);
        }
        (Round { name: def.into(), fields, parts: all.into_iter().map(|a| a.1).collect(), span }, key.value())
    }

    /// The same as they go by, those that do: each reads t.
    fn seen_going(&self, g: &mut Graph, seen: &[&Seen]) -> Vec<Option<NodeId>> {
        let nodes: Vec<NodeId> = seen.iter().filter_map(|s| s.moving).collect();
        let mut made = g.graft(&self.g, &nodes, None, &self.load_ctx_for(&nodes).params).into_iter();
        seen.iter().map(|s| s.moving.map(|_| made.next().expect("one each"))).collect()
    }

    /// The bodies a wiring made in an assembly, by their paths there: its wires that lie, their cores, and its ties if asked.
    fn wire_bodies(&mut self, def: &str, ties: bool) -> R<Vec<(NodeId, String)>> {
        let id = self.identity();
        let bodies = self.flatten(def, &id, def, &[]).map_err(InkError::msg)?;
        let wirings = &self.assembly(def).expect("it is placed").wirings;
        let wires = |w: &crate::wiring::Wiring| w.wires.iter().filter(|x| x.refused.is_none()).flat_map(|x| x.bodies()).map(str::to_string).collect::<Vec<_>>();
        let names = wirings.iter().flat_map(|w| wires(w).into_iter().chain(w.ties.iter().map(|t| t.name.clone()).filter(move |_| ties)).map(move |n| format!("{}/{n}", w.name)));
        Ok(names.filter_map(|n| Some((bodies.iter().find(|i| i.label[def.len() + 1..] == *n)?.shape, n))).collect())
    }

    /// How near something is that a wire of an assembly leans on.
    fn leans(&self, def: &str) -> f64 {
        self.assembly(def).expect("it is placed").wirings.iter().filter_map(|w| w.clearance).fold(0.0, f64::max) + LEANS
    }

    /// Whether the wires of an assembly, laid round what `was` there, lie as well round what is `seen` there now: they lean on
    /// nothing that is in one of those and not in the other. (Of wires that move that is not asked, and one that was refused may lie now.)
    fn lie_as_well(&mut self, def: &str, was: &Round, seen: &[Vec<Seen>], reach: [V3; 2]) -> R<bool> {
        if self.has_moving_wires(def) || self.assembly(def).is_some_and(|a| a.wirings.iter().flat_map(|w| &w.wires).any(|x| x.refused.is_some())) {
            return Ok(false);
        }
        let mut g = Graph::new();
        let now = self.seen_in(&mut g, &seen.iter().flatten().collect::<Vec<_>>());
        let was = g.graft(&was.fields, &was.parts.iter().map(|((still, _), _)| *still).collect::<Vec<_>>(), None, &[]);
        let still = ([0.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let own: Vec<Seen> = self.wire_bodies(def, true)?.into_iter().map(|(shape, path)| Seen { shape, at: still, moving: None, path }).collect();
        let own = self.seen_in(&mut g, &own.iter().collect::<Vec<_>>());
        let [before, after] = [&was, &now].map(|of| g.fingerprint_roots(of, &[], false));
        let other = |of: &[NodeId], keys: &[u128], theirs: &[u128]| of.iter().zip(keys).filter(|(_, k)| !theirs.contains(k)).map(|(n, _)| *n).collect::<Vec<_>>();
        let changed = [other(&was, &before, &after), other(&now, &after, &before)].concat();
        let [Some(lies), Some(changed)] = [own, changed].map(|of| of.into_iter().reduce(|a, b| g.min(a, b))) else { return Ok(true) };
        let mm = g.constant(self.leans(def));
        let near = g.sub(lies, mm);
        let both = g.max(near, changed);
        let bounds = std::array::from_fn(|i| I::new(reach[0][i], reach[1][i]));
        let apart = services::route::solids::shared(&g, both, &Ctx::new(0.0, Vec::new()), bounds, self.finest()).is_none();
        if !apart {
            self.in_time(def)?;
        }
        Ok(apart)
    }

    /// Whether the wires of one place of an assembly may come to those of another: each stay in this box of theirs.
    fn may_meet(&self, p: &Place, q: &Place, [lo, hi]: [V3; 2]) -> bool {
        if p.at.t.into_iter().chain(p.at.r.concat()).chain(q.at.t).chain(q.at.r.concat()).any(|n| self.g.depends_on_t(n)) {
            return true;
        }
        let (at, axes) = seen_from(&p.stands, &q.stands);
        let mid = (0..3).fold(at, |m, k| add(m, scale(axes[k], 0.5 * (lo[k] + hi[k]))));
        (0..3).all(|i| {
            let half: f64 = (0..3).map(|k| axes[k][i].abs() * 0.5 * (hi[k] - lo[k])).sum();
            mid[i] - half <= hi[i] && lo[i] <= mid[i] + half
        })
    }

    /// The wires of an assembly placed more than once were laid round all that is round any of its places: that is where
    /// they lie in each of them, unless they lean on something in one place where there is nothing in another. (On one bench
    /// under both, or on two alike, they lie as well in either.)
    fn does_everywhere(&mut self, def: &str, here: &[&Place], seen: &[Vec<Seen>], reach: [V3; 2]) -> R<()> {
        if here.len() < 2 {
            return Ok(());
        }
        let wires = self.wire_bodies(def, false)?;
        let follows = self.has_moving_wires(def);
        let copy = |me: &mut Self, from: &Place, of: &Place| -> Vec<Seen> {
            let one = |(shape, n): &(NodeId, String)| Seen {
                shape: *shape,
                at: seen_from(&from.stands, &of.stands),
                moving: follows.then(|| me.goes_by(*shape, &of.at, from)).flatten(),
                path: format!("{}/{n}", of.path),
            };
            wires.iter().map(one).collect()
        };
        let bounds = std::array::from_fn(|i| I::new(reach[0][i], reach[1][i]));
        let mut g = Graph::new();
        // Wires that move are asked at moments all through the motion, and so is what goes by them.
        let all_seen = |me: &Self, g: &mut Graph, seen: &[Seen]| -> Vec<NodeId> {
            let seen: Vec<&Seen> = seen.iter().collect();
            me.seen_in(g, &seen).into_iter().zip(me.seen_going(g, &seen)).map(|(still, moving)| moving.unwrap_or(still)).collect()
        };
        let moments = match self.machine_span().filter(|_| follows) {
            Some(span) => moments(span),
            None => vec![0.0],
        };
        let own = copy(self, here[0], here[0]);
        let own = all_seen(self, &mut g, &own);
        // What is round each place: the machine, and the wires of the others.
        let mut round: Vec<Vec<(NodeId, String)>> = Vec::new();
        let mut theirs: Vec<Vec<(NodeId, String)>> = Vec::new();
        for (p, seen) in here.iter().zip(seen) {
            let nodes = all_seen(self, &mut g, seen);
            round.push(nodes.into_iter().zip(seen.iter().map(|s| s.path.clone())).collect());
            let near: Vec<&Place> = here.iter().copied().filter(|q| q.path != p.path && self.may_meet(p, q, reach)).collect();
            let others: Vec<Seen> = near.into_iter().flat_map(|q| copy(self, p, q)).collect();
            theirs.push(all_seen(self, &mut g, &others).into_iter().zip(others.into_iter().map(|o| o.path)).collect());
        }
        let keys: Vec<Vec<u128>> = round.iter().map(|s| g.fingerprint_roots(&s.iter().map(|s| s.0).collect::<Vec<_>>(), &[], false)).collect();
        let nothing = g.constant(1e9);
        let unions: Vec<NodeId> = round.iter().map(|of| of.iter().fold(nothing, |all, o| g.min(all, o.0))).collect();
        let lies = own.iter().fold(nothing, |all, &n| g.min(all, n));
        let mm = g.constant(self.leans(def));
        let near = g.sub(lies, mm);
        for (k, p) in here.iter().enumerate() {
            let only: Vec<(NodeId, &str)> =
                round[k].iter().zip(&keys[k]).filter(|(_, key)| !keys.iter().all(|theirs| theirs.contains(key))).map(|((n, path), _)| (*n, path.as_str())).collect();
            let only: Vec<(NodeId, &str)> = only.into_iter().chain(theirs[k].iter().map(|(n, path)| (*n, path.as_str()))).collect();
            if only.is_empty() {
                continue;
            }
            // In what is here, and out of all that is round another place, not by a hair: or on the wires of another.
            let least = unions.iter().enumerate().filter(|(q, _)| *q != k).map(|(_, &n)| n).reduce(|a, b| g.max(a, b)).expect("it is placed twice");
            let hair = g.constant(LEANS);
            let out = g.sub(hair, least);
            let [on_parts, on_wires] = [&round[k], &theirs[k]].map(|of| of.iter().fold(nothing, |all, o| g.min(all, o.0)));
            let on_parts = g.max(on_parts, out);
            let on = g.min(on_parts, on_wires);
            let both = g.max(near, on);
            let finest = self.finest();
            let leans_at = |&t: &f64| Some((services::route::solids::shared(&g, both, &Ctx::new(t, Vec::new()), bounds, finest)?, t));
            let Some((at, t)) = moments.par_iter().find_map_first(leans_at) else { continue };
            self.in_time(def)?;
            let ctx = Ctx::new(t, Vec::new());
            // The one of its places that has nothing there.
            let bare = (0..here.len()).filter(|q| *q != k).max_by(|a, b| {
                let far = |q: usize| ink_core::eval::eval_point(&Tape::new(&g, unions[q]), &ctx, at);
                far(*a).total_cmp(&far(*b))
            });
            let bare = here[bare.expect("it is placed twice")];
            let far = |n: NodeId| ink_core::eval::eval_point(&Tape::new(&g, n), &ctx, at);
            let wire = own.iter().zip(&wires).min_by(|a, b| far(*a.0).total_cmp(&far(*b.0))).expect("it has wires").1;
            let wire = &wire.1;
            let on = only.iter().min_by(|a, b| far(a.0).total_cmp(&far(b.0))).expect("there is one").1;
            let what = format!("and one shape for all its places: as {} its wire '{wire}' lies on '{on}', and there is nothing for it to lie on as {}", p.path, bare.path);
            return Err(self.twice(def, &what));
        }
        Ok(())
    }
}
