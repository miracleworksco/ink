//! Lazy top-level defs: a file's `def`s are evaluated when first read, so a part imported for
//! one body or one frame does not build the geometry of its others.

use super::*;

/// A top-level `def`, not yet evaluated: a part imported for one body or one frame does not
/// build the geometry of its others. Read, it evaluates as it would have when its file loaded
/// (the same scope, the file's top-level names as they then stood, at top level), once.
pub struct Thunk {
    name: String,
    expr: SExpr,
    env: Rc<Env>,
    file: PathBuf,
    state: std::cell::RefCell<ThunkState>,
}

enum ThunkState {
    /// Not read yet, with its file's top-level fns and defs (`file_scope`) as they stood at the def.
    Pending(Option<Bindings>),
    Forcing,
    Done(Val),
}

impl std::fmt::Debug for Thunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lazy({})", self.name)
    }
}

impl InkEvaluator {
    /// `def NAME EXPR` in `file`, read in `env`: evaluated when first read.
    pub(super) fn eval_def(&mut self, name: &str, expr: &SExpr, env: &Rc<Env>, file: &Path) -> Val {
        Val::Lazy(Rc::new(Thunk {
            name: name.to_string(),
            expr: expr.clone(),
            env: Rc::clone(env),
            file: file.to_path_buf(),
            state: std::cell::RefCell::new(ThunkState::Pending(self.file_scope.get(&env.module).cloned())),
        }))
    }

    /// The value of a lazy def, evaluated on first read; any other value as it is.
    pub(super) fn force(&mut self, v: Val) -> Val {
        let Val::Lazy(t) = v else { return v };
        let was = std::mem::replace(&mut *t.state.borrow_mut(), ThunkState::Forcing);
        let scope = match was {
            ThunkState::Pending(scope) => scope,
            ThunkState::Done(v) => {
                *t.state.borrow_mut() = ThunkState::Done(v.clone());
                return v;
            }
            // Read while it is being evaluated: no def reads itself, as none could in its file's load.
            ThunkState::Forcing => {
                return Val::Opaque(Refusal::new(t.name.clone(), EVAL_ERROR, format!("`{}` reads itself", t.name), "Fix the definition."));
            }
        };
        // As at its file's load: at top level, its file's top-level names as they then stood.
        let saved_flags = (LEVEL.with(|c| c.replace(0.0)), OFF_AXIS.replace(Skip), EXACT_CTX.replace(Skip));
        let saved_scope = match scope {
            Some(s) => self.file_scope.insert(Arc::clone(&t.env.module), s),
            None => self.file_scope.remove(&t.env.module),
        };
        let mut v = match &t.expr {
            SExpr::List(items)
                if let Some(SExpr::Sym(op)) = items.first()
                    && matches!(op.as_str(), "wire-bundle" | "ribbon-cable")
                    && self.binding(&t.env, op).is_none() =>
            {
                let name = t.env.module.ns.as_ref().map_or_else(|| t.name.clone(), |ns| format!("{ns}.{}", t.name));
                self.routed_cable(&name, op)
            }
            _ => self.eval_expr(&t.expr, &t.env, &t.file),
        }
        .unwrap_or_else(|e| poisoned(&t.name, e));
        if let Val::Num(n, _) = &mut v
            && let Some(Ok(names)) = self.ranges.get()
        {
            let public = t.env.module.ns.as_ref().map_or_else(|| t.name.clone(), |ns| format!("{ns}.{}", t.name));
            if names.contains(&public)
                && let Some(&pose) = self.param_overrides.get(&public)
            {
                *n = pose;
            }
        }
        match saved_scope {
            Some(s) => self.file_scope.insert(Arc::clone(&t.env.module), s),
            None => self.file_scope.remove(&t.env.module),
        };
        LEVEL.with(|c| c.set(saved_flags.0));
        OFF_AXIS.with(|c| c.set(saved_flags.1));
        EXACT_CTX.with(|c| c.set(saved_flags.2));
        *t.state.borrow_mut() = ThunkState::Done(v.clone());
        v
    }

    /// The value `name` resolves to in `env`, a lazy def evaluated: in `alias.name`, the
    /// alias too (`(def m lib)` then `m.part`).
    pub(super) fn lookup(&mut self, env: &Env, name: &str) -> Option<Val> {
        if let Some(v) = env.get(name) {
            return Some(self.force(v));
        }
        let (alias, rest) = name.split_once('.')?;
        if !env.is_lazy(alias) {
            return None;
        }
        match self.lookup(env, alias)? {
            Val::Module(m) => m.bindings.get(rest).cloned().map(|v| self.force(v)),
            poison @ Val::Opaque(_) => Some(poison),
            _ => None,
        }
    }

    /// Whether `name` resolves to a closure in `env` or its module (a lazy def evaluated to tell).
    pub(super) fn has_closure(&mut self, env: &Env, name: &str) -> bool {
        if env.has_closure(name) || (env.is_lazy(name) && matches!(self.lookup(env, name), Some(Val::Closure(_)))) {
            return true;
        }
        if let Some(v) = self.file_scope.get(&env.module).and_then(|m| m.get(name)).cloned() {
            return matches!(self.force(v), Val::Closure(_));
        }
        false
    }
}
