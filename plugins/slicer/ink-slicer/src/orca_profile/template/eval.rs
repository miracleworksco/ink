use super::env::{TemplateEnv, Val};
use super::expr::{BinaryOp, Expr, RegexPat, UnaryOp, parse_expr};
use super::regex::regex_search;
use crate::error::{Result, SlicerError};

pub(super) fn eval_expr(src: &str, env: &TemplateEnv<'_>) -> Result<Val> {
    let ast = parse_expr(src)?;
    eval_ast(&ast, env, src)
}

fn eval_ast(expr: &Expr, env: &TemplateEnv<'_>, src: &str) -> Result<Val> {
    match expr {
        Expr::Num(n) => Ok(Val::Num(*n)),
        Expr::Bool(b) => Ok(Val::Bool(*b)),
        Expr::Str(s) => Ok(Val::Str(s.clone())),
        Expr::Var(name) => env.get(name),
        Expr::Index(base, idx) => {
            let b = eval_ast(base, env, src)?;
            let i = eval_ast(idx, env, src)?.as_num()?.round() as i64;
            b.index(i)
        }
        Expr::Call(name, arg_exprs) => {
            let mut args = Vec::with_capacity(arg_exprs.len());
            for a in arg_exprs {
                args.push(eval_ast(a, env, src)?);
            }
            eval_function(name, &args, src)
        }
        Expr::Unary { op, rhs } => {
            let v = eval_ast(rhs, env, src)?;
            match op {
                UnaryOp::Neg => Ok(Val::Num(-v.as_num()?)),
                UnaryOp::Pos => Ok(Val::Num(v.as_num()?)),
                UnaryOp::Not => Ok(Val::Bool(!v.as_bool())),
            }
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Or => Ok(Val::Bool(
                eval_ast(lhs, env, src)?.as_bool() || eval_ast(rhs, env, src)?.as_bool(),
            )),
            BinaryOp::And => Ok(Val::Bool(
                eval_ast(lhs, env, src)?.as_bool() && eval_ast(rhs, env, src)?.as_bool(),
            )),
            BinaryOp::Eq | BinaryOp::Ne => {
                let eq = values_equal(&eval_ast(lhs, env, src)?, &eval_ast(rhs, env, src)?)?;
                Ok(Val::Bool(if matches!(op, BinaryOp::Eq) { eq } else { !eq }))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let a = eval_ast(lhs, env, src)?.as_num()?;
                let b = eval_ast(rhs, env, src)?.as_num()?;
                Ok(Val::Bool(match op {
                    BinaryOp::Lt => a < b,
                    BinaryOp::Le => a <= b,
                    BinaryOp::Gt => a > b,
                    _ => a >= b,
                }))
            }
            BinaryOp::Add => Ok(Val::Num(
                eval_ast(lhs, env, src)?.as_num()? + eval_ast(rhs, env, src)?.as_num()?,
            )),
            BinaryOp::Sub => Ok(Val::Num(
                eval_ast(lhs, env, src)?.as_num()? - eval_ast(rhs, env, src)?.as_num()?,
            )),
            BinaryOp::Mul => Ok(Val::Num(
                eval_ast(lhs, env, src)?.as_num()? * eval_ast(rhs, env, src)?.as_num()?,
            )),
            BinaryOp::Div | BinaryOp::Rem => {
                let a = eval_ast(lhs, env, src)?.as_num()?;
                let b = eval_ast(rhs, env, src)?.as_num()?;
                if b.abs() < 1e-15 {
                    let kind = if matches!(op, BinaryOp::Div) {
                        "division"
                    } else {
                        "modulo"
                    };
                    return Err(SlicerError::InvalidConfig(format!(
                        "{kind} by zero in template expression `{src}`"
                    )));
                }
                Ok(Val::Num(if matches!(op, BinaryOp::Div) {
                    a / b
                } else {
                    a % b
                }))
            }
        },
        Expr::Regex {
            negate,
            lhs,
            pattern,
        } => {
            let haystack = eval_ast(lhs, env, src)?.as_string()?;
            let pat = match pattern {
                RegexPat::Literal(p) => p.clone(),
                RegexPat::Dynamic(e) => eval_ast(e, env, src)?.as_string()?,
            };
            let matched = regex_search(&pat, &haystack)?;
            Ok(Val::Bool(if *negate { !matched } else { matched }))
        }
        Expr::Ternary {
            cond,
            then_br,
            else_br,
        } => {
            if eval_ast(cond, env, src)?.as_bool() {
                eval_ast(then_br, env, src)
            } else {
                eval_ast(else_br, env, src)
            }
        }
    }
}

fn values_equal(a: &Val, b: &Val) -> Result<bool> {
    let a = a.scalar_view();
    let b = b.scalar_view();
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => Ok((x - y).abs() <= 1e-9),
        (Val::Bool(x), Val::Bool(y)) => Ok(x == y),
        (Val::Num(x), Val::Bool(y)) | (Val::Bool(y), Val::Num(x)) => {
            Ok((*x - if *y { 1.0 } else { 0.0 }).abs() <= 1e-9)
        }
        (Val::Str(x), Val::Str(y)) => Ok(x == y),
        (Val::Num(x), Val::Str(s)) | (Val::Str(s), Val::Num(x)) => {
            if let Ok(y) = s.trim().parse::<f64>() {
                Ok((x - y).abs() <= 1e-9)
            } else {
                Ok(false)
            }
        }
        _ => Ok(a.as_string()? == b.as_string()?),
    }
}

fn eval_function(name: &str, args: &[Val], src: &str) -> Result<Val> {
    let bad_arity = |want: &str| {
        Err(SlicerError::InvalidConfig(format!(
            "template function `{name}` expects {want} argument(s), got {} in `{src}`",
            args.len()
        )))
    };
    match name {
        "min" | "max" => {
            if args.is_empty() {
                return bad_arity("at least 1");
            }
            let mut m = args[0].as_num()?;
            for a in &args[1..] {
                let v = a.as_num()?;
                m = if name == "min" { m.min(v) } else { m.max(v) };
            }
            Ok(Val::Num(m))
        }
        "int" | "round" | "floor" | "ceil" | "abs" | "float" => {
            if args.len() != 1 {
                return bad_arity("1");
            }
            let x = args[0].as_num()?;
            Ok(Val::Num(match name {
                "int" => x.trunc(),
                "round" => x.round(),
                "floor" => x.floor(),
                "ceil" => x.ceil(),
                "abs" => x.abs(),
                _ => x,
            }))
        }
        "digits" => {
            let (val, min_int, frac) = match args {
                [x, f] => (x.as_num()?, 0usize, f.as_num()?.max(0.0).round() as usize),
                [x, m, f] => (
                    x.as_num()?,
                    m.as_num()?.max(0.0).round() as usize,
                    f.as_num()?.max(0.0).round() as usize,
                ),
                _ => return bad_arity("2 or 3"),
            };
            let neg = val < 0.0;
            let formatted = format!("{:.frac$}", val.abs());
            let (int_part, frac_part) = match formatted.split_once('.') {
                Some((i, f)) => (i, Some(f)),
                None => (formatted.as_str(), None),
            };
            let pad = min_int.saturating_sub(int_part.len());
            let mut s = String::new();
            if neg {
                s.push('-');
            }
            for _ in 0..pad {
                s.push('0');
            }
            s.push_str(int_part);
            if let Some(f) = frac_part {
                s.push('.');
                s.push_str(f);
            }
            Ok(Val::Str(s))
        }
        "size" => {
            if args.len() != 1 {
                return bad_arity("1");
            }
            let n = match &args[0] {
                Val::List(v) => v.len(),
                Val::Str(s) => s.len(),
                _ => 1,
            };
            Ok(Val::Num(n as f64))
        }
        "random" => {
            // Deterministic midpoint so template expansion is always reproducible.
            if args.len() != 2 {
                return bad_arity("2");
            }
            let lo = args[0].as_num()?;
            let hi = args[1].as_num()?;
            Ok(Val::Num((0.5 * (lo + hi)).floor()))
        }
        _ => Err(SlicerError::InvalidConfig(format!(
            "unknown template function `{name}` in `{src}`"
        ))),
    }
}
