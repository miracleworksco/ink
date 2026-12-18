use super::bounds::{CodeBounds, prune_form};
use super::{Node, Seen, bin_op, c_bin, c_const, c_sel, c_un, constant_read, grid_step, intern, un_op};
use ink_core::{
    eval::Ctx,
    graph::{BinOp, UnOp, Var},
    tape::{Op, Tape},
};

#[allow(clippy::too_many_arguments)]
fn emit_corner_reach(ta: &Tape, tb: &Tape, r: usize, guard: usize, q: [usize; 3], ctx: &Ctx, code: &mut Vec<Node>, seen: &mut Seen, mut bnds: Option<&mut CodeBounds>) -> usize {
    if code[guard].op == 0 && code[guard].v >= 0. {
        return c_const(code, seen, 0.);
    }
    let q_box = bnds.as_deref_mut().and_then(|b| b.box_of(code, q));
    let ta_q = prune_form(ta, ctx, q_box);
    let tb_q = prune_form(tb, ctx, q_box);
    let (va, ga) = emit_grad(&ta_q, ctx, code, seen, q, bnds.as_deref_mut());
    let (vb, gb) = emit_grad(&tb_q, ctx, code, seen, q, bnds.as_deref_mut());
    let norm = |code: &mut Vec<Node>, seen: &mut Seen, d: [usize; 3]| {
        let s0 = c_un(code, seen, 8, d[0]);
        let s1 = c_un(code, seen, 8, d[1]);
        let s2 = c_un(code, seen, 8, d[2]);
        let s01 = c_bin(code, seen, 15, s0, s1);
        let s = c_bin(code, seen, 15, s01, s2);
        c_un(code, seen, 7, s)
    };
    let na = norm(code, seen, ga);
    let nb = norm(code, seen, gb);
    let ra = c_bin(code, seen, 16, r, va);
    let rb = c_bin(code, seen, 16, r, vb);
    let ka = c_bin(code, seen, 18, ra, na);
    let kb = c_bin(code, seen, 18, rb, nb);
    let qa = [0, 1, 2].map(|k| {
        let step = c_bin(code, seen, 17, kb, gb[k]);
        c_bin(code, seen, 15, q[k], step)
    });
    let qb = [0, 1, 2].map(|k| {
        let step = c_bin(code, seen, 17, ka, ga[k]);
        c_bin(code, seen, 15, q[k], step)
    });
    let qa_box = q_box.and_then(|qb0| bnds.as_deref_mut().and_then(|b| b.shifted_box(code, qb0, r, vb, nb, gb, qa)));
    let qb_box = q_box.and_then(|qb0| bnds.as_deref_mut().and_then(|b| b.shifted_box(code, qb0, r, va, na, ga, qb)));
    let ta_qa = prune_form(ta, ctx, qa_box);
    let tb_qb = prune_form(tb, ctx, qb_box);
    let am = emit_tape(&ta_qa, ctx, code, seen, Some(qa), bnds.as_deref_mut());
    let bm = emit_tape(&tb_qb, ctx, code, seen, Some(qb), bnds);
    let m = c_bin(code, seen, 20, am, bm);
    let reach = c_bin(code, seen, 16, r, m);
    let z = c_const(code, seen, 0.);
    c_sel(code, seen, guard, reach, z)
}

pub(super) fn emit_tape(t: &Tape, ctx: &Ctx, code: &mut Vec<Node>, seen: &mut Seen, coords: Option<[usize; 3]>, mut bnds: Option<&mut CodeBounds>) -> usize {
    let mut map = Vec::with_capacity(t.ssa.len());
    for x in &t.ssa {
        let a = |j: u32| map[j as usize];
        let id = match x.op {
            Op::Const(v) => c_const(code, seen, v),
            Op::Var(Var::X) => coords.map_or_else(|| intern(code, seen, Node { op: 1, a: 0, b: 0, c: 0, v: 0. }), |c| c[0]),
            Op::Var(Var::Y) => coords.map_or_else(|| intern(code, seen, Node { op: 2, a: 0, b: 0, c: 0, v: 0. }), |c| c[1]),
            Op::Var(Var::Z) => coords.map_or_else(|| intern(code, seen, Node { op: 3, a: 0, b: 0, c: 0, v: 0. }), |c| c[2]),
            Op::Var(Var::T) => intern(code, seen, Node { op: 4, a: 0, b: 0, c: 0, v: ctx.t }),
            Op::Var(Var::Param(k)) => c_const(code, seen, ctx.params[k as usize]),
            Op::Un(o @ (UnOp::Rad | UnOp::Deg)) => {
                let c = c_const(code, seen, angle_scale(o));
                c_bin(code, seen, 17, a(x.a), c)
            }
            Op::Un(o) => c_un(code, seen, un_op(o), a(x.a)),
            Op::Bin(o) => c_bin(code, seen, bin_op(o), a(x.a), a(x.b)),
            Op::Select => c_sel(code, seen, a(x.a), a(x.b), a(x.c)),
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => a(x.a),
            Op::Within(_) => a(x.c),
            Op::Frame => c_const(code, seen, 0.),
            Op::Grid(g, m) => {
                let n = Node { op: 25, a: a(x.a), b: a(x.b), c: a(x.c), v: grid_step(g, m) };
                match constant_read(t, code, &n, g, m) {
                    Some(v) => c_const(code, seen, v),
                    None => intern(code, seen, n),
                }
            }
            Op::CornerReach(fa, fb) => {
                let f = &t.ssa[x.b as usize];
                let q = [a(f.a), a(f.b), a(f.c)];
                emit_corner_reach(&t.forms[fa as usize], &t.forms[fb as usize], a(x.a), a(x.c), q, ctx, code, seen, bnds.as_deref_mut())
            }
        };
        map.push(id);
    }
    *map.last().unwrap()
}

fn grad_lincomb(code: &mut Vec<Node>, seen: &mut Seen, fa: usize, da: [usize; 3], fb: usize, db: [usize; 3]) -> [usize; 3] {
    [0, 1, 2].map(|j| {
        let t1 = c_bin(code, seen, 17, fa, da[j]);
        let t2 = c_bin(code, seen, 17, fb, db[j]);
        c_bin(code, seen, 15, t1, t2)
    })
}

fn grad_extremum_j(code: &mut Vec<Node>, seen: &mut Seen, c_a: usize, c_b: usize, half: usize, da: usize, db: usize) -> usize {
    let s = c_bin(code, seen, 15, da, db);
    let avg = c_bin(code, seen, 17, half, s);
    let rhs = c_sel(code, seen, c_b, db, avg);
    c_sel(code, seen, c_a, da, rhs)
}

fn emit_grad(t: &Tape, ctx: &Ctx, code: &mut Vec<Node>, seen: &mut Seen, coords: [usize; 3], mut bnds: Option<&mut CodeBounds>) -> (usize, [usize; 3]) {
    let z = c_const(code, seen, 0.);
    let one = c_const(code, seen, 1.);
    let z3 = [z; 3];
    let mut map: Vec<(usize, [usize; 3])> = Vec::with_capacity(t.ssa.len());
    for x in &t.ssa {
        let a = |j: u32| map[j as usize];
        let out = match x.op {
            Op::Const(v) => (c_const(code, seen, v), z3),
            Op::Var(Var::X) => (coords[0], [one, z, z]),
            Op::Var(Var::Y) => (coords[1], [z, one, z]),
            Op::Var(Var::Z) => (coords[2], [z, z, one]),
            Op::Var(Var::T) => (intern(code, seen, Node { op: 4, a: 0, b: 0, c: 0, v: ctx.t }), z3),
            Op::Var(Var::Param(k)) => (c_const(code, seen, ctx.params[k as usize]), z3),
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => a(x.a),
            Op::Within(_) => (a(x.c).0, z3),
            Op::Frame => (z, z3),
            Op::Grid(g, m) => {
                let (pa, pb, pc) = (a(x.a), a(x.b), a(x.c));
                let n = Node { op: 25, a: pa.0, b: pb.0, c: pc.0, v: grid_step(g, m) };
                if let Some(v) = constant_read(t, code, &n, g, m) {
                    map.push((c_const(code, seen, v), z3));
                    continue;
                }
                let val = intern(code, seen, n);
                let mut d = z3;
                for axis in 0..3 {
                    let Some(dm) = t.grids[g as usize].derivative(m, axis) else { continue };
                    let dn = Node { op: 25, a: pa.0, b: pb.0, c: pc.0, v: grid_step(g, dm) };
                    let p = intern(code, seen, dn);
                    let dq = [pa.1, pb.1, pc.1][axis];
                    for j in 0..3 {
                        let term = c_bin(code, seen, 17, p, dq[j]);
                        d[j] = c_bin(code, seen, 15, d[j], term);
                    }
                }
                (val, d)
            }
            Op::CornerReach(fa, fb) => {
                let f = &t.ssa[x.b as usize];
                let q = [a(f.a).0, a(f.b).0, a(f.c).0];
                (emit_corner_reach(&t.forms[fa as usize], &t.forms[fb as usize], a(x.a).0, a(x.c).0, q, ctx, code, seen, bnds.as_deref_mut()), z3)
            }
            Op::Un(o @ (UnOp::Rad | UnOp::Deg)) => {
                let c = c_const(code, seen, angle_scale(o));
                let (v, d) = a(x.a);
                (c_bin(code, seen, 17, v, c), d.map(|dj| c_bin(code, seen, 17, dj, c)))
            }
            Op::Un(o) => {
                let (v0, d0) = a(x.a);
                let (val, df) = match o {
                    UnOp::Neg => (c_un(code, seen, 5, v0), c_const(code, seen, -1.)),
                    UnOp::Abs => {
                        let val = c_un(code, seen, 6, v0);
                        let neg = c_un(code, seen, 5, v0);
                        let m1 = c_const(code, seen, -1.);
                        let pos = c_sel(code, seen, neg, one, z);
                        (val, c_sel(code, seen, v0, m1, pos))
                    }
                    UnOp::Sqrt => {
                        let val = c_un(code, seen, 7, v0);
                        let half = c_const(code, seen, 0.5);
                        (val, c_bin(code, seen, 18, half, val))
                    }
                    UnOp::Square => {
                        let two = c_const(code, seen, 2.);
                        (c_un(code, seen, 8, v0), c_bin(code, seen, 17, two, v0))
                    }
                    UnOp::Exp => {
                        let val = c_un(code, seen, 9, v0);
                        (val, val)
                    }
                    UnOp::Ln => {
                        let val = c_un(code, seen, 10, v0);
                        let inv = c_bin(code, seen, 18, one, v0);
                        let neg = c_un(code, seen, 5, v0);
                        (val, c_sel(code, seen, neg, inv, z))
                    }
                    UnOp::Sin => (c_un(code, seen, 11, v0), c_un(code, seen, 12, v0)),
                    UnOp::Cos => {
                        let val = c_un(code, seen, 12, v0);
                        let sv = c_un(code, seen, 11, v0);
                        (val, c_un(code, seen, 5, sv))
                    }
                    UnOp::Tan => {
                        let tv = c_un(code, seen, 13, v0);
                        let t2 = c_un(code, seen, 8, tv);
                        (tv, c_bin(code, seen, 15, one, t2))
                    }
                    UnOp::Floor => (c_un(code, seen, 14, v0), z),
                    #[allow(unreachable_patterns)]
                    _ => unreachable!(),
                };
                (val, [0, 1, 2].map(|j| c_bin(code, seen, 17, df, d0[j])))
            }
            Op::Bin(o) => {
                let ((va, da), (vb, db)) = (a(x.a), a(x.b));
                match o {
                    BinOp::Add => (c_bin(code, seen, 15, va, vb), [0, 1, 2].map(|j| c_bin(code, seen, 15, da[j], db[j]))),
                    BinOp::Sub => (c_bin(code, seen, 16, va, vb), [0, 1, 2].map(|j| c_bin(code, seen, 16, da[j], db[j]))),
                    BinOp::Mul => (c_bin(code, seen, 17, va, vb), grad_lincomb(code, seen, vb, da, va, db)),
                    BinOp::Div => {
                        let val = c_bin(code, seen, 18, va, vb);
                        let fa = c_bin(code, seen, 18, one, vb);
                        let nval = c_un(code, seen, 5, val);
                        let fb = c_bin(code, seen, 18, nval, vb);
                        (val, grad_lincomb(code, seen, fa, da, fb, db))
                    }
                    BinOp::Min | BinOp::Max => {
                        let val = c_bin(code, seen, bin_op(o), va, vb);
                        let (c_a, c_b) = if o == BinOp::Min {
                            (c_bin(code, seen, 16, va, vb), c_bin(code, seen, 16, vb, va))
                        } else {
                            (c_bin(code, seen, 16, vb, va), c_bin(code, seen, 16, va, vb))
                        };
                        let half = c_const(code, seen, 0.5);
                        (val, [0, 1, 2].map(|j| grad_extremum_j(code, seen, c_a, c_b, half, da[j], db[j])))
                    }
                    BinOp::Atan2 => {
                        let val = c_bin(code, seen, 21, va, vb);
                        let a2 = c_un(code, seen, 8, va);
                        let b2 = c_un(code, seen, 8, vb);
                        let r2 = c_bin(code, seen, 15, a2, b2);
                        let fa = c_bin(code, seen, 18, vb, r2);
                        let nva = c_un(code, seen, 5, va);
                        let fb = c_bin(code, seen, 18, nva, r2);
                        (val, grad_lincomb(code, seen, fa, da, fb, db))
                    }
                    BinOp::Pow => {
                        let val = c_bin(code, seen, 22, va, vb);
                        let bm1 = c_bin(code, seen, 16, vb, one);
                        let pbm1 = c_bin(code, seen, 22, va, bm1);
                        let raw_fa = c_bin(code, seen, 17, vb, pbm1);
                        let vb_fl = c_un(code, seen, 14, vb);
                        let b_frac = c_bin(code, seen, 16, vb, vb_fl);
                        let b_frac_abs = c_un(code, seen, 6, b_frac);
                        let not_int = c_un(code, seen, 5, b_frac_abs);
                        let when_neg = c_sel(code, seen, not_int, z, raw_fa);
                        let neg_base_nonint = c_sel(code, seen, va, when_neg, raw_fa);
                        let vb_abs = c_un(code, seen, 6, vb);
                        let b_nz = c_un(code, seen, 5, vb_abs);
                        let fa = c_sel(code, seen, b_nz, neg_base_nonint, z);
                        let lva = c_un(code, seen, 10, va);
                        let raw_fb = c_bin(code, seen, 17, val, lva);
                        let nva = c_un(code, seen, 5, va);
                        let fb = c_sel(code, seen, nva, raw_fb, z);
                        (val, grad_lincomb(code, seen, fa, da, fb, db))
                    }
                    BinOp::Emax => {
                        let val = c_bin(code, seen, 23, va, vb);
                        let m = c_bin(code, seen, 19, va, vb);
                        let both_pos = c_un(code, seen, 5, m);
                        let av = c_bin(code, seen, 18, va, val);
                        let bv = c_bin(code, seen, 18, vb, val);
                        let ea = c_bin(code, seen, 19, av, one);
                        let eb = c_bin(code, seen, 19, bv, one);
                        let ba = c_bin(code, seen, 16, vb, va);
                        let ab = c_bin(code, seen, 16, va, vb);
                        let half = c_const(code, seen, 0.5);
                        let d = [0, 1, 2].map(|j| {
                            let t1 = c_bin(code, seen, 17, ea, da[j]);
                            let t2 = c_bin(code, seen, 17, eb, db[j]);
                            let ed = c_bin(code, seen, 15, t1, t2);
                            let md = grad_extremum_j(code, seen, ba, ab, half, da[j], db[j]);
                            c_sel(code, seen, both_pos, ed, md)
                        });
                        (val, d)
                    }
                }
            }
            Op::Select => {
                let (c, _) = a(x.a);
                let ((vb, db), (ve, de)) = (a(x.b), a(x.c));
                (c_sel(code, seen, c, vb, ve), [0, 1, 2].map(|j| c_sel(code, seen, c, db[j], de[j])))
            }
        };
        map.push(out);
    }
    *map.last().unwrap()
}

pub(super) fn angle_scale(op: UnOp) -> f64 {
    match op {
        UnOp::Rad => std::f64::consts::PI / 180.0,
        UnOp::Deg => 180.0 / std::f64::consts::PI,
        _ => unreachable!(),
    }
}
