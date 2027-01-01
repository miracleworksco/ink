//! Ask Ink which field operations survive folding and which placed profile
//! coordinates remain independent. Both determine where a max becomes an emax.

use super::*;
use crate::ink_cli::{InkCtx, ink_eval};
use crate::verify::TempDir;

impl InkEvaluator {
    pub(super) fn folded_identity(&self, op: &str, by: &SExpr, env: &Env) -> Option<bool> {
        if matches!(by, SExpr::Num(..)) {
            return Some(true);
        }
        self.probe_identity(op, by, env).ok()
    }

    fn probe_identity(&self, op: &str, by: &SExpr, env: &Env) -> Result<bool, String> {
        let scalar = in_scope(by, env)?;
        // distance::exact reaches the max only if the arithmetic disappears. At
        // (3,4) the distance is then 5 instead of 4. Subtract the unit offset.
        let field = match op {
            "scale" => format!("(* (max x y) (abs {scalar}))"),
            "-" | "offset-shape" => format!("(- (max x y) {scalar})"),
            _ => format!("(+ (max x y) {scalar})"),
        };
        let pts = [[3.0, 4.0, 0.0], [0.0, 4.0, 0.0]];
        let result = self.offset_probe(&env.module, &field, &pts)?;
        match result.values.as_slice() {
            [4.0, 3.0] => Ok(true),
            [3.0, 3.0] => Ok(false),
            _ => Err("Ink did not reproduce the expected shift or scale.".into()),
        }
    }

    pub(super) fn placed_distance(&mut self, rule: Distance, op: &str, args: &[SExpr], env: &Env) -> Distance {
        let Apply(parent) = rule else { return rule };
        // Radius reads x and y, and height reads only z, until placed.
        if parent == 0 && op == "revolve-z" {
            return WORLD;
        }
        let Ok(args) = args.iter().map(|a| in_scope(a, env)).collect::<Result<Vec<_>, _>>() else {
            return Unknown;
        };
        self.offset_maps.push((parent, op.to_owned(), args.join(" "), Arc::clone(&env.module)));
        Apply(self.offset_maps.len())
    }

    pub(super) fn independent_profile_axes(&self, rule: Distance) -> Result<bool, String> {
        let mut index = match rule {
            Skip => return Ok(false),
            WORLD => return Ok(true),
            Apply(index) => index,
            Unknown => return Err("Cannot determine whether Ink rounds this polygon's corners.".into()),
        };
        // Carry a max through the same coordinate substitutions. Each sine
        // perturbs (3,4) by at most 1/8, even after translation. Thus max
        // stays within 1/8 of 4 and hypot within sqrt(2)/8 < 0.2 of 5.
        // The unit offset subtracts 1, leaving disjoint ranges.
        let mut field = "(max (+ 3 (* 0.125 (sin x))) (+ 4 (* 0.125 (sin y))))".to_string();
        let module = &self.offset_maps[index - 1].3;
        while index != 0 {
            let (parent, op, args, scope) = &self.offset_maps[index - 1];
            if scope != module {
                return Err("Cannot replay a placement across module scopes.".into());
            }
            field = format!("({op} {field} {args})");
            index = *parent;
        }
        let result = self.offset_probe(module, &field, &[[0.0; 3]])?;
        match result.values.as_slice() {
            [v] if (2.875..=3.125).contains(v) => Ok(false),
            [v] if (3.8..=4.2).contains(v) => Ok(true),
            _ => Err("Ink did not reproduce the placed corner.".into()),
        }
    }

    fn offset_probe(&self, module: &ModuleKey, field: &str, pts: &[[f64; 3]]) -> Result<crate::ink_cli::InkEvalResult, String> {
        if module.member.is_some() || module.ns.is_some() || self.module_cache.contains_key(module) {
            return Err("Cannot replay the imported module's arguments.".into());
        }
        let file = module.file.to_str().ok_or("The model path is not UTF-8.")?;
        let tmp = TempDir::new("ink-step-identity-")?;
        let model = tmp.path.join("identity.ink");
        let src = format!("(import \"std\")\n(import {file:?})\n(body step-probe (shape (offset-shape {field} 1)))\n");
        fs::write(&model, src).map_err(|e| e.to_string())?;
        let params = self.param_overrides.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>();
        ink_eval(&InkCtx::default(), &model, pts, &tmp.path, "points", Some("step-probe"), &params)
    }
}

/// The imported file supplies global names. Close the expression over local
/// bindings using their original recipes, each in its own lexical scope.
fn in_scope(expr: &SExpr, env: &Env) -> Result<String, String> {
    fn source(expr: &SExpr, names: &mut BTreeSet<String>) -> Result<String, String> {
        Ok(match expr {
            SExpr::Num(n, deg) => format!("{n}{}", if *deg { "deg" } else { "" }),
            SExpr::Str(s) => format!("{s:?}"),
            SExpr::Sym(s) => {
                names.insert(s.clone());
                s.clone()
            }
            SExpr::List(xs) => {
                let parts = xs.iter().map(|x| source(x, names)).collect::<Result<Vec<_>, _>>()?;
                format!("({})", parts.join(" "))
            }
            SExpr::For(_) => return Err("Cannot replay a structural loop as a scalar.".into()),
        })
    }
    let mut names = BTreeSet::new();
    let body = source(expr, &mut names)?;
    let mut args = Vec::new();
    let mut values = Vec::new();
    for name in names {
        let mut scope = env;
        while let Some(parent) = &scope.parent {
            if scope.bindings.contains_key(&name) {
                let recipe = scope.recipes.get(&name).filter(|r| r.env.module == env.module).ok_or_else(|| format!("Cannot recover the expression for local binding `{name}`."))?;
                args.push(name);
                values.push(in_scope(&recipe.expr, &recipe.env)?);
                break;
            }
            scope = parent;
        }
    }
    if args.is_empty() {
        return Ok(body);
    }
    Ok(format!("(apply (lambda ({}) {body}) (vec {}))", args.join(" "), values.join(" ")))
}
