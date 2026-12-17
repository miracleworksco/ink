use crate::graph::{BinOp, UnOp, Var};

#[derive(Clone, Copy, Debug)]
pub enum Op {
    Const(f64),
    Var(Var),
    Un(UnOp),
    Bin(BinOp),
    /// a = condition, b = value where a < 0, c = value otherwise.
    Select,
    Tag(u32),
    Grid(u32, u8),
    /// At the frame b: a. c is no argument: it indexes `Tape::forms`, the read's form
    /// over x, y, z, whose gradient the point derivatives chain.
    Read,
    /// a, promised k-Lipschitz (k = b) in the frame c.
    Lipschitz,
    /// Value 0.
    Frame,
    Deriv(u8),
    Real,
    /// Known only within the constants a..b, c at a point: never fixed.
    Within(u64),
    /// a = radius, b = frame (`Op::Frame`), c = guard (active where < 0, else 0).
    CornerReach(u32, u32),
}

#[derive(Clone, Copy, Debug)]
pub struct Ins {
    pub op: Op,
    pub out: u32,
    pub a: u32,
    pub b: u32,
    pub c: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    Point,
    Gradient,
    Box,
}

impl Op {
    /// Retired machine instructions beyond its operands', on a Zen 5 core with
    /// AVX-512 (a point's share of its lanes).
    pub fn work(self, pass: Pass) -> usize {
        let [point, gradient, range] = self.works();
        match pass {
            Pass::Point => point,
            Pass::Gradient => gradient,
            Pass::Box => range,
        }
    }

    /// `work` for each pass, point, gradient and box.
    #[inline(always)]
    pub const fn works(self) -> [usize; 3] {
        match self {
            Op::Const(_) | Op::Var(_) => [1, 50, 60],
            Op::Bin(BinOp::Mul) => [1, 117, 300],
            Op::Bin(BinOp::Div) => [2, 130, 255],
            Op::Un(UnOp::Floor) => [1, 65, 275],
            Op::Un(UnOp::Rad | UnOp::Deg) => [15, 65, 350],
            Op::Bin(BinOp::Emax) => [70, 175, 520],
            Op::Un(UnOp::Exp | UnOp::Ln) => [78, 130, 375],
            Op::Un(UnOp::Sin | UnOp::Cos) => [93, 218, 490],
            Op::Un(UnOp::Tan) => [121, 171, 490],
            Op::Bin(BinOp::Atan2) => [120, 235, 690],
            Op::Bin(BinOp::Pow) => [273, 775, 980],
            Op::Grid(..) | Op::Read => [780, 8300, 6300],
            Op::CornerReach(..) => [100, 150, 300],
            _ => [1, 70, 120],
        }
    }
}

impl Ins {
    #[inline(always)]
    pub fn args(&self) -> ([u32; 3], usize) {
        match self.op {
            Op::Const(_) | Op::Var(_) => ([0; 3], 0),
            Op::Un(_) | Op::Tag(_) | Op::Real => ([self.a, 0, 0], 1),
            Op::Bin(_) | Op::Read | Op::Deriv(_) => ([self.a, self.b, 0], 2),
            Op::Select | Op::Grid(..) | Op::Lipschitz | Op::Frame | Op::Within(_) | Op::CornerReach(..) => ([self.a, self.b, self.c], 3),
        }
    }

    #[inline(always)]
    pub(crate) fn remap_args(mut self, mut f: impl FnMut(u32) -> u32) -> Ins {
        let (_, k) = self.args();
        if k > 0 {
            self.a = f(self.a);
        }
        if k > 1 {
            self.b = f(self.b);
        }
        if k > 2 {
            self.c = f(self.c);
        }
        self
    }
}

/// Bits of `Kind::flags`.
pub(super) const SPACE: u8 = 1;
pub(super) const TIME: u8 = 2;
pub(super) const JUMP: u8 = 4;
pub(super) const SELECT: u8 = 8;
pub(super) const SLOPE: u8 = 16;
pub(super) const APART: u8 = 32;
pub(super) const REMAINDER: u8 = 64;
/// It reads its frame's operands too (`Tape::reads`).
pub(super) const FRAME: u8 = 128;

/// Bit of `Kind::reach`: the instruction stays, not the one operand it picks.
pub(super) const STAYS: u8 = 8;

/// An op as building and simplifying a tape read it, mapped to a one-byte index
/// into `KINDS` (`Op::kind`) and looked up rather than matched on every pass. With
/// `compile::Built`, curves.ink's own simplifying, replayed, took ~30% less time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kind {
    /// How many of a, b and c are operands (`Ins::args`).
    pub args: u8,
    /// By choice (`BOTH`, `FIRST`, `SECOND`, any past them as `BOTH`), as `pick`
    /// takes it: bits 0 to 2 the operands read, and `STAYS`.
    pub reach: [u8; 4],
    pub work: [u16; 3],
    pub flags: u8,
}

impl Kind {
    pub(super) const fn of(op: Op) -> Kind {
        let (args, flags) = match op {
            Op::Const(_) | Op::Var(Var::Param(_)) => (0, 0),
            Op::Var(Var::X | Var::Y | Var::Z) => (0, SPACE),
            Op::Var(Var::T) => (0, TIME),
            Op::Un(UnOp::Floor) => (1, JUMP),
            Op::Un(_) | Op::Tag(_) | Op::Real => (1, 0),
            Op::Bin(BinOp::Atan2) => (2, JUMP),
            Op::Bin(BinOp::Min | BinOp::Max) => (2, APART),
            Op::Bin(BinOp::Sub) => (2, REMAINDER),
            Op::Deriv(0..3) => (2, SLOPE),
            Op::Bin(_) | Op::Deriv(_) => (2, 0),
            Op::Read => (2, FRAME),
            Op::CornerReach(..) => (3, FRAME),
            Op::Select => (3, SELECT),
            Op::Grid(..) | Op::Lipschitz | Op::Frame | Op::Within(_) => (3, 0),
        };
        let all = STAYS | ((1 << args) - 1);
        let reach = match op {
            Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => [all, 1, 2, all],
            Op::Select => [all, 2, 4, all],
            Op::Lipschitz => [all, 1, all, all],
            _ => [all; 4],
        };
        let w = op.works();
        Kind { args, reach, work: [w[0] as u16, w[1] as u16, w[2] as u16], flags }
    }
}

/// One op of each kind, at its index.
const ONE_OF_EACH: [Op; 25] = [
    Op::Const(0.0),
    Op::Var(Var::X),
    Op::Var(Var::T),
    Op::Var(Var::Param(0)),
    Op::Un(UnOp::Floor),
    Op::Un(UnOp::Rad),
    Op::Un(UnOp::Exp),
    Op::Un(UnOp::Sin),
    Op::Un(UnOp::Tan),
    Op::Un(UnOp::Neg),
    Op::Bin(BinOp::Add),
    Op::Bin(BinOp::Sub),
    Op::Bin(BinOp::Mul),
    Op::Bin(BinOp::Div),
    Op::Bin(BinOp::Min),
    Op::Bin(BinOp::Emax),
    Op::Bin(BinOp::Atan2),
    Op::Bin(BinOp::Pow),
    Op::Select,
    Op::Grid(0, 0),
    Op::Read,
    Op::Lipschitz,
    Op::Deriv(0),
    Op::CornerReach(0, 0),
    Op::Frame,
];

pub(super) const KINDS: [Kind; ONE_OF_EACH.len()] = {
    let mut k = [Kind { args: 0, reach: [0; 4], work: [0; 3], flags: 0 }; ONE_OF_EACH.len()];
    let mut i = 0;
    while i < k.len() {
        k[i] = Kind::of(ONE_OF_EACH[i]);
        i += 1;
    }
    k
};

impl Op {
    /// Its index in `KINDS`.
    #[inline(always)]
    pub(super) fn kind(self) -> u8 {
        match self {
            Op::Const(_) => 0,
            Op::Var(Var::X | Var::Y | Var::Z) => 1,
            Op::Var(Var::T) => 2,
            Op::Var(Var::Param(_)) => 3,
            Op::Un(UnOp::Floor) => 4,
            Op::Un(UnOp::Rad | UnOp::Deg) => 5,
            Op::Un(UnOp::Exp | UnOp::Ln) => 6,
            Op::Un(UnOp::Sin | UnOp::Cos) => 7,
            Op::Un(UnOp::Tan) => 8,
            Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square) | Op::Tag(_) | Op::Real => 9,
            Op::Bin(BinOp::Add) | Op::Deriv(3..) => 10,
            Op::Bin(BinOp::Sub) => 11,
            Op::Bin(BinOp::Mul) => 12,
            Op::Bin(BinOp::Div) => 13,
            Op::Bin(BinOp::Min | BinOp::Max) => 14,
            Op::Bin(BinOp::Emax) => 15,
            Op::Bin(BinOp::Atan2) => 16,
            Op::Bin(BinOp::Pow) => 17,
            Op::Select => 18,
            Op::Grid(..) => 19,
            Op::Read => 20,
            Op::Lipschitz => 21,
            Op::Deriv(_) => 22,
            Op::CornerReach(..) => 23,
            Op::Frame | Op::Within(_) => 24,
        }
    }
}
