//! Deferred future transfer, kept separate from expression typing.
use super::*;
use crate::effects::Deferred;
use crate::future_effects as future;

impl<'a> Typer<'a> {
    pub fn future_operation(&self, value: &Type, operation: &str) -> Summary {
        if let Some(info) = value.deferred() { return future::flat(if operation == "poll" { &info.poll } else { &info.destroy }); }
        let mut out = Summary { cancels: matches!(value, Type::Fn { .. }), authority_exclusions: Some(BTreeSet::new()), ..Summary::default() };
        for effect in ["alloc", "io", "mutate", "nondet"] { out.add_uncertain(effect, "proved", "possible", None); }
        // a `dynamic fn`'s destruction is charged without `block`, as a `dynamic I`'s is: no closure whose environment's
        // destruction may block becomes one (11.3; X-881, X-875)
        if matches!(value, Type::Fn { dynamic: false, .. }) { out.add_uncertain("block", "proved", "possible", None); }
        else if operation != "destroy" { out.add_uncertain("recovers", "proved", "possible", None); }
        out
    }

    pub fn resolve_future_summary(&mut self, summary: &Summary, mapping: &BTreeMap<String, Type>, tok: &Token, receiver: Option<String>, places: &[(String, String)], env: &Env) -> Summary {
        let saved = std::mem::take(&mut self.eff);
        self.import_call(summary, tok, receiver, places, env, false);
        self.instantiate_terms(summary, mapping, tok, true);
        let (cancels, parameters) = self.cancellation(self.eff.cancels, &self.eff.cancel_params.clone(), mapping, tok);
        self.eff.cancels = cancels;
        self.eff.cancel_params = parameters;
        let mut guards = Vec::new();
        for (t, d, p) in self.eff.cancel_guards.clone() {
            let (d, p) = self.cancellation(d, &p, mapping, tok);
            let guard = (self.subst(&t, mapping), d, p);
            if !guards.contains(&guard) { guards.push(guard); }
        }
        self.eff.cancel_guards = guards;
        std::mem::replace(&mut self.eff, saved)
    }

    pub fn resolve_future_type(&mut self, value: Type, mapping: &BTreeMap<String, Type>, tok: &Token, receiver: Option<String>, places: &[(String, String)], env: &Env) -> Type {
        future::map_values(value, "", &mut |mut n, _| {
            if let Some(info) = n.deferred().cloned() {
                let poll = self.resolve_future_summary(&info.poll, mapping, tok, receiver.clone(), places, env);
                let destroy = self.resolve_future_summary(&info.destroy, mapping, tok, receiver.clone(), places, env);
                // the parameter values the proof waits on take the proofs of the arguments the call binds (D-1612)
                let (mut pool_safe, mut pool_params) = (info.pool_safe, BTreeSet::new());
                for key in &info.pool_params {
                    match mapping.get(key) {
                        None => { pool_params.insert(key.clone()); }
                        Some(actual) => match Self::env_proof(actual) {
                            Some(more) => pool_params.extend(more),
                            None => pool_safe = false,
                        },
                    }
                }
                n.set_deferred(Some(Box::new(Deferred { pool_params, pool_safe, poll, destroy })));
            }
            n
        })
    }

    pub fn complete_future_values(&self, value: Type) -> Type {
        future::map_values(value, "", &mut |mut n, _| {
            if n.deferred().is_none() {
                n.set_deferred(Some(Box::new(Deferred { pool_params: BTreeSet::new(), pool_safe: false, poll: self.future_operation(&n, "poll"), destroy: self.future_operation(&n, "destroy") })));
            }
            n
        })
    }

    pub fn note_future_return(&mut self, value: &Type) {
        let shaped = self.ret_type.as_ref().filter(|t| !matches!(t, Type::Unknown(_))).map(|t| self.with_closure(t, value));
        let value = shaped.as_ref().unwrap_or(value);
        if !future::facts(Some(value)).is_empty() {
            self.eff.returned = Some(match &self.eff.returned {
                None => value.clone(),
                Some(previous) => self.with_closure(previous, value),
            });
        }
    }

    pub fn import_future(&mut self, value: &Type, tok: &Token, pool: bool) {
        let mut summary = self.future_operation(value, "poll");
        summary.cancel_guards = self.check_cancellation_guards(&summary.cancel_guards, &BTreeMap::new(), tok);
        let saved = self.eff.needs_auth;
        self.eff.imports(&summary, Some(tok), if pool { &["fail", "block"] } else { &["fail"] });
        self.eff.footprint.extend(summary.footprint.iter().cloned());
        for ((parameter, operation), claims) in &summary.terms { self.eff.term(parameter, operation, claims); }
        if !summary.authorities.is_empty() { self.eff.needs_auth = saved; }
    }
}
