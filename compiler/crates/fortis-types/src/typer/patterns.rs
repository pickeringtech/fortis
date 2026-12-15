//! Match, patterns and if-expressions (Language Reference 5.3, 9.8): the pattern half of checker/typer.py.

use crate::decls::named_of_decl;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};

use super::*;
use crate::literals::{assignable, is_strlit, literal_type};
use crate::owners::{Loan, LoanData, Owners};
use crate::types::*;

impl<'a> Typer<'a> {
    /// `break` states recorded during this arm name its bindings. Put back the facts those names had on entry, so a
    /// loop outside the match does not keep this arm's guard facts (the same rule as the arm's residual and exits).
    fn scrub_arm_breaks(&mut self, marks: &[usize], names: &[String], outer: &Facts) {
        let n = marks.len().min(self.break_frames.len());
        for i in 0..n {
            for f in &mut self.break_frames[i].2[marks[i]..] {
                f.restore_names(names, outer);
            }
        }
    }

    pub fn match_(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>, as_statement: bool) -> Type {
        let kids = node.kids();
        let mut moving = kids.iter().any(|k| k.text_is("move"));
        let scrut = kids.iter().filter_map(|k| k.node()).find(|k| k.name() == "expr" || k.name() == "place");
        let form = kids.first().and_then(|k| k.tok()).map(|t| t.rewritten).filter(|f| !f.is_empty());
        if form.is_none() {
            self.mark_consumed(scrut); // a `match` consumes its outcome itself (14); an `if let` tests only an optional (D-2818)
        }
        let scrut_type = self.infer(scrut, env, None);
        let mut st = strip(&scrut_type).clone();
        if is_strlit(&st) {
            st = string_view();
        }
        if !as_statement { self.optional_reading(node, &st, moving); }
        let mut sp = match scrut {
            Some(s) if s.name() == "place" => Some(self.path_of_place(s)),
            other => self.path_of_expr(other),
        };
        st = self.with_part_facts(sp.as_deref(), &st); // a place's parts' values (D-2570)
        // `match copy p` takes apart a duplicate of its own, as of a fresh value (7.5, 9.8; D-2571, D-2811)
        if sp.is_some() && scrut.is_some_and(|s| (!moving && marker_of(s) == Some("copy")) || Self::marked_place(s, "copy")) {
            sp = None;
        }
        if sp.is_some() && !moving && scrut.is_some_and(|s| Self::marked_place(s, "move")) {
            moving = true; // `(move p)`: parentheses keep the marker, so the match consumes `p` (5.6, 9.8; D-2814)
            self.pending = None;
        }
        let quiet = match (form, scrut) {
            (Some(form), Some(scrut)) => self.if_let_quiet(node, form, scrut, &st, sp.as_deref()),
            _ => false,
        };
        if quiet {
            st = unknown("if let"); // the one record is given: the arms see an unknown scrutinee
        }
        // Transfer nested loans before releasing only the consumed holder (7.3; X-802; D-402, D-768).
        // Arm bindings and onward recipients keep the original owner and region, as for a lending temporary.
        let mut scrut_loans: Vec<Loan> = if sp.is_none() { self.carried.iter().filter(|l| l.borrow().holder.is_none()).cloned().collect() } else { vec![] };
        if let (Some(p), true) = (&sp, moving) {
            self.use_place(Some(p), ftok(scrut.unwrap()), "move", env);
            self.own.move_(p);
            if self.use_ok {
                scrut_loans = self.own.loans.iter().filter(|l| l.borrow().holder.as_deref() == Some(p.as_str())).cloned().collect();
                self.own.loans.retain(|l| l.borrow().holder.as_deref() != Some(p.as_str()));
                self.own.holders.remove(p);
            }
        }
        let owning = moving || sp.is_none();
        if sp.is_none() {
            if let Some(scrut) = scrut {
                self.hand_on(Some(scrut)); // the match takes the value apart (R28)
                self.charge_fresh(&scrut_type, ftok(scrut));
            }
        }
        let mut handed: Vec<Loan> = Vec::new();
        let mut owned_arm = false;
        let kw = ctok(kids[0]).clone();
        let arms = node.child_nodes("matchArm");
        let mut covered: BTreeSet<String> = BTreeSet::new();
        let mut catch_all: Option<Token> = None;
        let mut arm_results: Vec<(Type, Token)> = Vec::new();
        let closed = self.closed_variants(&st);
        // a refined integer scrutinee (9.8, X-518): the arms' range intervals together cover its interval, or the
        // uncovered values are named (E-MAT-001); an unrefined integer keeps the catch-all rule
        let pst = self.int_view(&st); // an arithmetic newtype is matched as its representation (6.9, X-1404)
        let scrut_iv: Option<Interval> = if matches!(pst, Type::Refined { .. }) { int_bounds(&pst) } else { None };
        let mut covered_iv: Vec<Interval> = vec![];
        // D-76: each arm runs from the state left when the arms before it did not match (a failed `when` guard keeps its
        // effects); the state after the match joins the arms that complete
        let entry = self.facts.clone();
        let mut residual = entry.clone();
        let mut ends: Vec<Facts> = vec![];
        // each arm starts from the ownership state of the paths that have not matched yet, and the state after the
        // match joins the arms that continue (a move in one arm is not a move in another; D-159 review)
        let own_entry = Self::snapshot_own(&self.own);
        let mut own_residual = Self::snapshot_own(&own_entry);
        let mut own_ends: Vec<Owners> = vec![];
        for arm in &arms {
            self.facts = if iv::fault("match-arms-independent") { entry.clone() } else { residual.clone() };
            // the live arm does not carry the residual's half: an inner join would report it early or drop it
            self.own = own_residual.copy();
            let e = env_new(Some(env));
            let pats = Self::arm_patterns(*arm);
            let pat = pats[0];
            let akids = arm.kids();
            let has_when = akids.iter().any(|k| k.text_is("when"));
            let guard = if has_when {
                akids.iter().enumerate().find(|(i, c)| c.is("expr") && *i < akids.len() - 1).map(|(_, c)| c.node().unwrap())
            } else {
                None
            };
            // A fact about a name this arm binds belongs to this binding only (6.8, 9.8). Drop what an earlier arm
            // recorded under that name before this pattern and its guard establish their own facts. `outer` is what the
            // name meant on entry; residual and exit states put it back, so a later arm or the code after the match
            // does not inherit this binding's guard (a field path of the name included).
            let bound: Vec<String> = pats.iter().flat_map(|p| self.names_in(*p)).collect();
            let outer = self.facts.split_off_names(&bound);
            if pats.len() > 1 {
                let when_tok = akids.iter().filter_map(|k| k.tok()).find(|t| t.text == "when").cloned();
                self.check_alternatives(&pats, when_tok);
            }
            let mut cov: BTreeSet<String> = BTreeSet::new();
            let mut is_catch = false;
            for p in &pats {
                if quiet {
                    for b in self.names_in(*p) {
                        env_set(&e, &b, unknown("if let"), false, "pattern");
                    }
                    continue;
                }
                let mut arm_st = st.clone();
                if core_name(&st) == Some("Failure") {
                    let mut fs = failure_set(&st);
                    fs.identities = fs.identities.difference(&covered).cloned().collect();
                    arm_st = with_failures(arm_st, fs);
                }
                let saved_owner = self.pattern_owner;
                self.pattern_owner = (owning, if closed.is_some() && guard.is_none() { Some(p.id()) } else { None });
                let (c, k) = self.pattern(*p, &arm_st, &e, moving);
                self.pattern_owner = saved_owner;
                cov.extend(c);
                is_catch = is_catch || k;
            }
            let guard_tok = pats.first().map(|p| ftok(*p).clone()).unwrap_or_else(|| ftok(*arm).clone());
            let arm_guards = self.note_guards(&bound, &e, &guard_tok); // an arm's guard (12.3; D-1157)
            let arm_ivs: Vec<Interval> = pats.iter().filter_map(|p| self.pattern_interval(*p, &st)).collect(); // the arm's ranges (9.8)
            let irrefutable = pats.iter().any(|p| self.irrefutable(*p));
            let mut arm_holders = Vec::new();
            let mut arm_obligations = Vec::new();
            if owning {
                for b in bound.clone() {
                    if let Some(bb) = env_local(&e, &b) {
                        if self.is_linear(&bb.ty) {
                            let d = self.depth + 1;
                            self.own.open_obligation(&b, ftok(pat).clone(), d);
                            arm_obligations.push(b.clone());
                        }
                    }
                }
                for p in &pats {
                    let pt = p.direct_tokens();
                    if pt.first().map_or(false, |t| t.text == "is") && !pt.iter().any(|t| t.text == "as") && st.is_named("Failure") {
                        self.discharges.push((pt[0].line, "is-arm without as".into()));
                        self.eff.add("recovers", "proved", Some(pt[0]));
                    }
                }
            }
            let saved_if_let_loans = self.if_let_loans.clone();
            for b in &bound {
                self.if_let_loans.remove(b);
            }
            if let (Some(sp), false) = (&sp, moving) {
                for b in bound.clone() {
                    if env_local(&e, &b).is_some() {
                        env_update(&e, &b, |x| x.kind = "pattern-loan".into());
                        let d = self.depth + 1;
                        let l = self.own.add_loan(sp, "alias", Some(&b), d, ftok(pat).line);
                        self.own.holders.insert(&b, l);
                        arm_holders.push(b.clone());
                        if let Some(form) = form {
                            self.if_let_loans.insert(b.clone(), (form.to_string(), b.clone(), sp.clone())); // its messages name the form written (5.2; X-1414)
                        }
                    }
                }
            } else if !scrut_loans.is_empty() {
                for b in bound.clone() {
                    if let Some(bb) = env_local(&e, &b) {
                        if self.holds_loan(&bb.ty) || ((!moving || matches!(&scrut_type, Type::Loan { .. })) && self.is_bearing(&bb.ty)) {
                            for l in &scrut_loans {
                                let ld = l.borrow().clone();
                                let d = self.depth + 1;
                                crate::journal::loan(&ld.owner, &ld.mode, Some(&b), d, ld.line);
                                let c = Rc::new(RefCell::new(LoanData { owner: ld.owner, mode: ld.mode, holder: Some(b.clone()), depth: d, line: ld.line, nested: true, via: ld.via, parent: ld.parent }));
                                self.own.loans.push(c.clone());
                                self.own.holders.set_default(&b, c);
                            }
                            arm_holders.push(b.clone());
                        }
                    }
                }
            }
            if let Some(sp) = &sp {
                if !arm_ivs.is_empty() {
                    // the arm sees the scrutinee narrowed to the arm's ranges, as a `when` guard narrows (6.3, 9.8, X-518)
                    let mut arm_iv = arm_ivs[0];
                    for wider in &arm_ivs[1..] {
                        arm_iv = iv::hull(Some(arm_iv), Some(*wider)).unwrap();
                    }
                    let base_iv = self.facts.ints.get(sp).copied().unwrap_or_else(|| int_bounds(&pst).unwrap());
                    if let Some(met) = iv::meet(base_iv, arm_iv) {
                        self.facts.ints.insert(sp.clone(), met);
                    }
                }
            }
            if let Some(g) = guard {
                // the arm sees the guard's true state, as an `if` body sees its condition's (6.8, 9.8); a later arm
                // sees the false state, effects included (D-76)
                let before = self.nrecords();
                let (true_f, false_f, _) = self.condition_states(g, &e);
                for r in &mut self.dc.records[before..] {
                    if r.code == "E-TYP-010" && r.message.starts_with("condition has type") {
                        r.message.replace_range(.."condition".len(), "guard");
                        r.fields.insert("primary_span".into(), Json::str("when"));
                    }
                }
                residual = if is_catch || irrefutable { false_f } else { residual.join(&false_f) };
                // own_outside_arm and the own_residual update read self.own, not self.facts. condition_states has
                // typed the guard, so self.own is the post-guard state master snapshotted before the arm body. Take
                // that before the body, and before self.facts becomes the true state the body sees.
                let guarded = self.own_outside_arm(&arm_holders, &arm_obligations);
                own_residual = if is_catch || irrefutable {
                    let mut kept = guarded;
                    Self::retain_half(&own_residual, &mut kept); // replacing the residual must keep a half already found
                    kept
                } else {
                    self.join_own(&own_residual, &guarded)
                };
                self.facts = true_f;
            } else {
                covered.extend(cov);
                covered_iv.extend(arm_ivs.iter().copied()); // a guarded arm counts for no coverage, range or not (9.8)
                if is_catch && catch_all.is_none() {
                    catch_all = Some(ftok(pat).clone());
                }
                if let Some(sp) = &sp {
                    if !arm_ivs.is_empty() {
                        // a later arm knows the scrutinee did not match this arm's ranges (9.8, X-518)
                        let mut cur = residual.ints.get(sp).copied().unwrap_or_else(|| int_bounds(&pst).unwrap());
                        for cut in &arm_ivs {
                            match Self::minus_interval(cur, *cut) {
                                Some(nxt) => cur = nxt,
                                None => break, // wholly cut: no one interval says it, so `cur` stands
                            }
                        }
                        residual.ints.insert(sp.clone(), cur);
                    }
                }
            }
            residual.restore_names(&bound, &outer);
            let body_node = akids.iter().filter_map(|k| k.node()).filter(|k| k.name() == "expr" || k.name() == "block").last();
            let body_node = match body_node {
                Some(b) => b,
                None => continue,
            };
            let mut completes = false;
            let mut arm_frame = None; // the frame the arm leaves with, at its `give`s and its end (13; D-1823)
            let break_at: Vec<usize> = self.break_frames.iter().map(|f| f.2.len()).collect();
            if body_node.name() == "block" {
                self.ctx.push("arm".into());
                self.arm_types.push(vec![]);
                self.arm_loans.push(vec![]);
                self.arm_owned.push(false);
                self.exit_frames.push((self.depth, vec![]));
                self.give_captures.push(vec![]);
                self.give_seen.push(false);
                self.branch_expected.push(expected.cloned());
                self.walk_block(body_node, &e);
                self.branch_expected.pop();
                let gives = self.arm_types.pop().unwrap();
                handed.extend(self.arm_loans.pop().unwrap_or_default());
                owned_arm = self.arm_owned.pop().unwrap_or(false) || owned_arm;
                let gave = self.exit_frames.pop().map(|f| f.1).unwrap_or_default();
                let mut gave_frames = self.give_captures.pop().unwrap_or_default();
                self.ctx.pop();
                self.give_seen.pop();
                let falls = !self.terminates(body_node); // D-76: an early `give` does not stop the arm falling through
                if !gave_frames.is_empty() {
                    if falls {
                        gave_frames.push(self.own.captured.clone());
                    }
                    arm_frame = Some(Self::frame_meet(&gave_frames));
                }
                if !as_statement {
                    if falls {
                        self.typ("E-TYP-110", "match arm block in expression position does not end in `give`".into(), ftok(body_node), "give value", "no give", "match arm", "LANG-05-05");
                    }
                    arm_results.extend(gives);
                }
                completes = !gave.is_empty() || falls;
                ends.extend(gave.into_iter().map(|f| f.sealed(&bound, &outer))); // D-76: the state at every `give`, an early one included
                if falls {
                    ends.push(self.facts.sealed(&bound, &outer));
                }
            } else {
                // the arm's own marker is not the enclosing expression's: a `move` already evaluated beside this
                // match stays pending for its consumer (D-159 review)
                let outer_pending = self.pending.clone();
                self.pending = None;
                let t = self.infer(Some(body_node), &e, expected);
                if !as_statement {
                    self.hand_on(Some(body_node)); // the match expression takes the arm's value (R28)
                }
                let n_carried = self.carried.len();
                handed.extend(self.handed_on(Some(body_node), &t).into_iter().skip(n_carried)); // what the arm's bindings lend; its calls' loans are carried already
                owned_arm = owned_arm || self.owns_value(Some(body_node), &t, &e) || self.has_owned_part(Some(body_node));
                self.branch_value(Some(body_node), &t, "=>"); // an expression arm is its `give` (9.8): the value is handed on (D-159)
                if self.pending.is_none() {
                    self.pending = outer_pending;
                }
                if *strip(&t) != never() {
                    ends.push(self.facts.sealed(&bound, &outer));
                    completes = true;
                }
                arm_results.push((t, ftok(body_node).clone()));
            }
            self.scrub_arm_breaks(&break_at, &bound, &outer);
            self.if_let_loans = saved_if_let_loans;
            self.guards.retain(|g| !arm_guards.iter().any(|a| a.0 == g.0 && a.1 == g.1 && a.2.line == g.2.line && a.2.col == g.2.col)); // an arm's guard ends with it
            for b in &arm_holders {
                self.own.loans.retain(|l| l.borrow().holder.as_deref() != Some(b.as_str()));
                self.own.holders.remove(b);
            }
            for b in &arm_obligations {
                if let Some((tok0, _)) = self.own.forget(b) {
                    self.obl_err("E-OBL-001", format!("the failure `{b}` bound by this arm is not consumed (report, fail, move or match it)"), &tok0, &format!("{}:{}", tok0.line, tok0.col), b, "LANG-10-01");
                }
            }
            if completes {
                let mut arm_end = Self::snapshot_own(&self.own);
                if let Some(frame) = arm_frame {
                    arm_end.captured = frame;
                }
                own_ends.push(arm_end);
            }
        }
        let mat = |missing: Vec<String>, arm: &str| Json::obj([("missing_variants", Json::strs(missing)), ("arm_set", Json::str(arm))]);
        let mut exhaustive = true;
        if let Some(closed) = closed {
            if let Some(ca) = catch_all {
                if core_name(&st) != Some("Failure") { self.rec("E-MAT-002", format!("catch-all arm over the closed type {}: name every case instead", st.show()), "LANG-09-05", &ca, mat(vec![], &st.show())); }
            } else {
                let missing: Vec<String> = closed.iter().filter(|v| !self.covers(v, &covered, &st)).cloned().collect();
                exhaustive = missing.is_empty();
                let corr = if as_statement { self.missing_arms(node, &st, &missing, &kw) } else { None };
                // a failure's case is its error, named as the program names it, never by its identity key
                // (`B@<single>/main`); its arm is `is B` (10.5; D-2016)
                let failure = core_name(&st) == Some("Failure");
                let names: Vec<String> = missing.iter().map(|v| if failure { v.split('@').next().unwrap_or(v).to_string() } else { v.clone() }).collect();
                for (i, v) in names.iter().enumerate() {
                    let case = if failure { format!("is {v}") } else { v.clone() };
                    self.rec_c("E-MAT-001", format!("match over {} does not cover `{case}`", st.show()), "LANG-09-05", &kw, mat(names.clone(), &st.show()), if i == 0 { corr.clone() } else { None });
                }
            }
        } else if scrut_iv.is_some() && catch_all.is_none() && !self.irrefutable_present(&arms) {
            // a refined integer scrutinee (9.8, X-518): exhaustive exactly when the arms' range intervals together
            // cover the scrutinee's interval; the values left out are named with their intervals (E-MAT-001)
            let missing_iv = Self::uncovered(&covered_iv, scrut_iv.unwrap());
            exhaustive = missing_iv.is_empty();
            let names: Vec<String> = missing_iv.iter().map(|(a, b)| format!("{a}..{b}")).collect();
            for nm in &names {
                self.rec("E-MAT-001", format!("match over {} does not cover `{nm}`", st.show()), "LANG-09-05", &kw, mat(names.clone(), &st.show()));
            }
        } else if known(&st) && catch_all.is_none() && !self.irrefutable_present(&arms) {
            exhaustive = false;
            self.rec("E-MAT-001", format!("match over the open type {} has no catch-all arm", st.show()), "LANG-09-05", &kw, mat(vec!["otherwise".into()], &st.show()));
        } else if !known(&st) && catch_all.is_none() && !self.irrefutable_present(&arms) {
            exhaustive = false;
        }
        if !exhaustive {
            ends.push(residual); // D-79: no arm may run; the state is the residual
            own_ends.push(Self::snapshot_own(&own_residual));
        }
        self.facts = if ends.is_empty() { entry } else { Facts::join_all(&ends) };
        if own_ends.is_empty() {
            self.own = own_entry;
        } else {
            let mut joined = Self::snapshot_own(&own_ends[0]);
            for o in &own_ends[1..] {
                joined = self.join_own(&joined, o);
            }
            self.own = joined;
        }
        Self::retain_half(&own_residual, &mut self.own); // a guard's half lives on the residual, not on the arms that continue
        self.report_half();
        if as_statement {
            return void();
        }
        self.take_handed(handed); // the arms' loans go to the expression's consumer (7.3; D-355)
        let res = self.unify_branches(&arm_results, "match arm", expected);
        self.note_owned_part(node, &res, owned_arm); // an arm's own value beside a lent one (7.9; D-389)
        res
    }

    /// Ownership after a guard, without this arm's pattern loans, for the paths that do not take the arm.
    fn own_outside_arm(&self, holders: &[String], obligations: &[String]) -> Owners {
        let mut o = self.own.copy();
        o.loans.retain(|l| match l.borrow().holder.as_deref() {
            Some(h) => !holders.iter().any(|b| b == h),
            None => true,
        });
        for b in holders {
            o.holders.remove(b);
        }
        for b in obligations {
            o.obligations.remove(b);
        }
        o
    }

    /// `Owners::copy` clears a half-obligation. A match snapshot keeps it until `report_half`.
    fn snapshot_own(o: &Owners) -> Owners {
        let mut s = o.copy();
        s.half = o.half.clone();
        s
    }

    /// A half-obligation already found on `previous` stays on `new`. `Owners::join` keeps only its own pair.
    fn retain_half(previous: &Owners, new: &mut Owners) {
        let mut seen: BTreeSet<String> = new.half.iter().map(|(p, _)| p.clone()).collect();
        for (p, tok) in &previous.half {
            if !seen.contains(p) && !new.obligations.contains(p) {
                seen.insert(p.clone());
                new.half.push((p.clone(), tok.clone()));
            }
        }
    }

    /// Join two arm states. A half-obligation from either side stays one: `Owners::join` keeps only the latest pair.
    fn join_own(&self, left: &Owners, right: &Owners) -> Owners {
        let mut joined = left.join(right);
        Self::retain_half(left, &mut joined);
        Self::retain_half(right, &mut joined);
        joined
    }

    /// Empty arms for missing payload-free cases of a statement match, inserted before its closing brace.
    fn missing_arms(&self, node: N<'a>, st: &Type, missing: &[String], kw: &Token) -> Option<Json> {
        let d = self.decl_of(st);
        for v in missing {
            let payload_free = match &d {
                Some(d) if d.kind == "enum" => d.variants.get(v).map_or(false, |p| p.is_empty()),
                _ => v == "null" || v == "true" || v == "false",
            };
            if !payload_free {
                return None;
            }
        }
        let close = node.tokens().into_iter().filter(|t| t.kind != Kind::Nl).last()?.clone();
        if close.text != "}" || close.line == kw.line {
            return None;
        }
        let ind = " ".repeat(close.col - 1);
        let text: String = missing.iter().map(|v| format!("{ind}  {v} => {{\n{ind}  }}\n")).collect();
        let f = self.dc.file.clone();
        Some(crate::decls::correction("add the missing arms", vec![crate::decls::edit(&f, close.line, 1, 1, &text)]))
    }

    /// Whether the arms cover case `v` of the scrutinee type: an arm covers it whole, or the arms' nested patterns cover
    /// every case of its payload together (D-79).
    pub fn covers(&self, v: &str, covered: &BTreeSet<String>, st: &Type) -> bool {
        if covered.contains(v) {
            return true;
        }
        let inner: Option<Type> = if st.is_optional() && v == "present" {
            st.opt_inner().cloned()
        } else {
            match st {
                Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && !n.args.is_empty() && (v == "success" || v == "failure") => Some(if v == "success" { n.args[0].clone() } else { with_failures(named("Failure"), failure_set(st)) }),
                _ => match self.decl_of(st) {
                    Some(d) if d.kind == "enum" => match d.variants.get(v) {
                        Some(p) if p.len() == 1 => {
                            let mm = self.recv_subst(st, &d);
                            p.iter().next().map(|(_, t)| self.subst(t, &mm))
                        }
                        _ => None,
                    },
                    _ => None,
                },
            }
        };
        let Some(inner) = inner else { return false };
        let prefix = format!("{v}/");
        let sub: BTreeSet<String> = covered.iter().filter_map(|c| c.strip_prefix(&prefix).map(|s| s.to_string())).collect();
        if sub.is_empty() {
            return false;
        }
        let inner = strip(&inner).clone();
        match self.closed_variants(&inner) {
            Some(cases) => cases.iter().all(|x| self.covers(x, &sub, &inner)),
            None => false,
        }
    }

    pub fn irrefutable_present(&self, arms: &[N<'a>]) -> bool {
        arms.iter().any(|arm| Self::arm_patterns(*arm).iter().any(|p| self.irrefutable(*p)) && !arm.kids().iter().any(|k| k.text_is("when")))
    }

    /// Whether an expression is `copy p` or `move p` of a place (`marker`), through parentheses, which keep a marker
    /// (5.6): `copy p` is an independent duplicate (7.5), which a match over it owns as it owns a fresh value (9.8;
    /// D-2811), and `move p` consumes the place (D-2814). checker/typer.py's `marked_place` is the same test.
    pub fn marked_place(e: N<'a>, marker: &str) -> bool {
        const PASS: &[&str] = &[
            "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr",
            "postfixExpr", "primaryExpr",
        ];
        let mut e = e;
        loop {
            let kids = e.kids();
            if PASS.contains(&e.name()) && kids.len() == 1 {
                match kids[0].node() {
                    Some(k) => e = k,
                    None => return false,
                }
                continue;
            }
            if e.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
                match kids[1].node() {
                    Some(k) => e = k, // `(copy p)` is `copy p` (5.6; D-2815)
                    None => return false,
                }
                continue;
            }
            return e.name() == "markerExpr" && kids.len() == 2 && kids[0].node().is_some_and(|m| m.tokens().first().is_some_and(|t| t.text == marker));
        }
    }

    /// An `if let` test's expression as written: the parentheses the reading puts around a test that moves more than a
    /// place (`iflets`, marked "paren") are no tokens of the source, so a correction edits inside them (D-2819).
    /// checker/typer.py's `written_test` is the same.
    fn written_test(scrut: N<'a>) -> N<'a> {
        let mut e = scrut;
        loop {
            let kids = e.kids();
            if kids.len() == 1 {
                match kids[0].node() {
                    Some(k) => e = k,
                    None => return scrut,
                }
                continue;
            }
            if kids.len() == 3 && kids[0].tok().is_some_and(|t| t.rewritten == "paren") {
                return kids[1].node().unwrap_or(scrut);
            }
            return scrut;
        }
    }

    /// Whether `e != null` reads as a test of `e`: `Some(true)` for an expression no looser than `!=` binds, `None` for
    /// `&&` or `||` (whose test belongs inside the block), `Some(false)` for another looser one (it needs parentheses).
    /// checker/typer.py's `null_test_operand` is the same.
    fn null_test_operand(e: N<'a>) -> Option<bool> {
        const LOOSE: &[&str] = &["expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr"];
        let mut e = e;
        loop {
            let kids = e.kids();
            if LOOSE.contains(&e.name()) && kids.len() == 1 {
                match kids[0].node() {
                    Some(k) => e = k,
                    None => return Some(false),
                }
                continue;
            }
            if matches!(e.name(), "orExpr" | "andExpr") {
                return None;
            }
            return Some(!LOOSE.contains(&e.name()));
        }
    }

    /// The judgements of a match the parse layer wrote for an `if let` or a `while let` (5.2, 5.3; X-1414): its pattern
    /// is `present(name)`, else the match is one E-MAT-006 at the pattern, with the correction for Swift's `if let x = e`
    /// and for `present(_)` (rule 1); and its scrutinee is optional, else it is one E-TYP-040 at the pattern (rule 2).
    /// True when either record is given: the arms are then typed against an unknown scrutinee, so that the generated
    /// `null` arm and the match's coverage add none. checker/typer.py's `if_let_quiet` is the same.
    pub fn if_let_quiet(&mut self, node: N<'a>, form: &str, scrut: N<'a>, st: &Type, sp: Option<&str>) -> bool {
        let Some(arm) = node.child_nodes("matchArm").into_iter().next() else { return false };
        let pat = Self::arm_patterns(arm)[0];
        let ts = pat.direct_tokens();
        let inner: Vec<N<'a>> = pat.kids().iter().filter_map(|k| k.node()).filter(|k| k.name() == "pattern").collect();
        let bound: Vec<C<'a>> = if inner.len() == 1 { inner[0].kids() } else { vec![] };
        let named = bound.len() == 1 && bound[0].tok().is_some_and(|t| t.kind == Kind::Lower);
        let shown: String = pat.tokens().iter().map(|t| t.text.as_str()).collect();
        let fields = || Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(&shown))]);
        let head = ts.first().map(|t| t.text.as_str());
        let file = self.dc.file.clone();
        if head == Some("present") && named && bound[0].tok().is_some_and(|t| t.text != "_") {
            // the pattern the form takes
        } else if ts.len() == 1 && pat.kids().len() == 1 && ts[0].kind == Kind::Lower && ts[0].text != "_" {
            let x = ts[0].clone();
            let corr = crate::decls::correction("test the optional", vec![crate::decls::edit(&file, x.line, x.col, crate::decls::tok_end(&x), &format!("present({})", x.text))]);
            self.rec_c("E-MAT-006", format!("{} `{form}` pattern is `present({})`: `{form} present({}) = …` (5.2)", if form == "if let" { "an" } else { "a" }, x.text, x.text), "LANG-05-03", &x, fields(), Some(corr));
            return true;
        } else if head == Some("present") && named {
            let kids = node.kids();
            let at = kids.iter().position(|k| k.node().is_some_and(|n| n.same(scrut))).unwrap_or(0);
            let brace = kids[at + 1..].iter().filter_map(|k| k.tok()).find(|t| t.text == "{").cloned(); // at `let`
            let written = Self::written_test(scrut);
            let st_toks = written.tokens();
            let corr = match (brace, st_toks.first(), st_toks.last()) {
                (Some(brace), Some(first), Some(last)) => {
                    let simple = Self::null_test_operand(written) == Some(true);
                    let span = |line: usize, col: usize, end_line: usize, end_col: usize, text: &str| {
                        Json::obj([
                            ("file", Json::str(&file)),
                            ("line", Json::Int(line as i64)),
                            ("column", Json::Int(col as i64)),
                            ("end_line", Json::Int(end_line as i64)),
                            ("end_column", Json::Int(end_col as i64)),
                            ("replacement", Json::str(text)),
                        ])
                    };
                    let end = crate::decls::tok_end(last);
                    Some(crate::decls::correction("test for null", vec![
                        span(brace.line, brace.col, first.line, first.col, if simple { "" } else { "(" }),
                        span(last.line, end, last.line, end, if simple { " != null" } else { ") != null" }),
                    ]))
                }
                _ => None,
            };
            let at = ts[0].clone();
            self.rec_c("E-MAT-006", format!("`{form} present(_) = …` binds nothing: test `… != null` (5.2)"), "LANG-05-03", &at, fields(), corr);
            return true;
        } else {
            let at = ftok(pat).clone();
            self.rec("E-MAT-006", format!("`{form}` tests an optional; match an enum, an outcome or a failure with `match`, whose arms name every case (9.8)"), "LANG-05-03", &at, fields());
            return true;
        }
        if known(st) && !st.is_optional() {
            let what = match sp {
                Some(p) => format!("`{p}`"),
                None => "the value".to_string(),
            };
            let joined = if Self::null_test_operand(scrut).is_none() { "; test the condition inside the block" } else { "" };
            let shown = st.show();
            let at = ts[0].clone();
            self.typ("E-TYP-040", format!("`{form} present(…)` tests an optional; {what} is {shown}{joined}"), &at, "T?", &shown, "present", "LANG-05-03");
            return true;
        }
        false
    }

    /// An arm's patterns: one, or the alternatives of an or-pattern `A | B` (9.8, X-345).
    pub fn arm_patterns(arm: N<'a>) -> Vec<N<'a>> {
        arm.child_nodes("pattern")
    }

    /// The alternatives of an or-pattern bind no names and are not `otherwise`, and the arm takes no guard (9.8, X-345):
    /// the arm body sees the same bindings, none, whichever alternative matched, and nothing runs twice.
    fn check_alternatives(&mut self, pats: &[N<'a>], when_tok: Option<Token>) {
        let set = pats.iter().map(|q| q.tokens().iter().map(|t| t.text.as_str()).collect::<String>()).collect::<Vec<_>>().join(" | ");
        if let Some(wt) = when_tok {
            self.rec("E-MAT-003", "an or-pattern arm takes no `when` guard: match the guarded cases in arms of their own".into(), "LANG-09-05", &wt, Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(&set))]));
        }
        for p in pats {
            let ts = p.direct_tokens();
            if ts.first().map_or(false, |t| t.text == "otherwise") {
                let t0 = ts[0].clone();
                self.rec("E-MAT-003", "`otherwise` cannot be an alternative of an or-pattern: write it as its own last arm".into(), "LANG-09-05", &t0, Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str("otherwise"))]));
                continue;
            }
            let mut seen: Vec<String> = Vec::new();
            for b in self.names_in(*p) {
                if seen.contains(&b) {
                    continue;
                }
                seen.push(b.clone());
                let bt = p.tokens().into_iter().find(|t| t.text == b).cloned().unwrap_or_else(|| ftok(*p).clone());
                self.rec(
                    "E-MAT-003",
                    format!("an alternative of an or-pattern binds `{b}`: alternatives bind no names; match the cases apart, or use `_`"),
                    "LANG-09-05",
                    &bt,
                    Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(&set))]),
                );
            }
        }
    }

    pub fn irrefutable(&self, pat: N<'a>) -> bool {
        let ts = pat.direct_tokens();
        if ts.is_empty() {
            return false;
        }
        let w0 = ts[0].text.as_str();
        if w0 == "_" || w0 == "otherwise" || (ts.len() == 1 && ts[0].kind == Kind::Lower) {
            return true;
        }
        if w0 == "(" || w0 == "{" {
            return pat.child_nodes("pattern").into_iter().all(|p| self.irrefutable(p));
        }
        false
    }

    pub fn closed_variants(&self, st: &Type) -> Option<Vec<String>> {
        if st.is_optional() {
            return Some(vec!["present".into(), "null".into()]);
        }
        let st = match st {
            Type::Refined { base, .. } => Type::Named(base.clone()),
            other => other.clone(),
        };
        if let Type::Named(n) = &st {
            if core_name(&st) == Some("Failure") && !failure_set(&st).open { return Some(failure_set(&st).identities.into_iter().collect()); }
            if n.package.is_empty() && n.name == "Outcome" {
                return Some(vec!["success".into(), "failure".into()]);
            }
            if n.package.is_empty() && n.name == "Bool" {
                return Some(vec!["true".into(), "false".into()]);
            }
            if let Some(d) = self.decl_of(&st) {
                if d.kind == "enum" {
                    return Some(d.variants.keys().cloned().collect());
                }
            }
        }
        None
    }

    /// Bind the pattern's names in env against the scrutinee type; (covered cases, is catch-all).
    /// A `_` or a bare `otherwise` binds nothing, so in a pattern that owns what it matches (an owning `match`, a
    /// destructuring `let`) it destroys the value or part it matches: a linear one is lost, E-OBL-001, at the top level
    /// or nested (9.8: `_` only for non-linear fields; D-976). A `Failure` is discharged there, as an `is` arm without
    /// `as` discharges it (10.5), so the function must be `recovers` (10.4; D-979), and a catch-all arm over a closed
    /// type is E-MAT-002 already.
    fn wildcard_drop(&mut self, pat: N<'a>, st: &Type, tok: &Token) {
        let (owning, reported) = self.pattern_owner;
        if !owning {
            return;
        }
        let s = strip(st).clone();
        if known(&s) && core_name(&s) == Some("Failure") {
            self.discharges.push((tok.line, "wildcard over a failure".into())); // discharged: recovers effect (D-979)
            self.eff.add("recovers", "proved", Some(tok));
            return;
        }
        if reported == Some(pat.id()) || !known(&s) || !self.is_linear(st) {
            return;
        }
        let origin = format!("{}:{}", tok.line, tok.col);
        self.obl_err("E-OBL-001", format!("`{}` matches the linear value {} and binds nothing, so it is destroyed here without being consumed: bind it to a name and consume it (`_` and `otherwise` discard only non-linear values; 9.8)", tok.text, s.show()), tok, &origin, "wildcard pattern", "LANG-10-01");
    }

    pub fn pattern(&mut self, pat: N<'a>, st: &Type, env: &Env, moving: bool) -> (BTreeSet<String>, bool) {
        for b in self.names_in(pat) {
            self.own.reinit(&b);
            self.own.close_obligation(&b, 0, "rebound");
        }
        let mut ts: Vec<&Token> = pat.direct_tokens();
        let words: Vec<String> = ts.iter().map(|t| t.text.clone()).collect();
        let subs = pat.child_nodes("pattern");
        if ts.is_empty() {
            if let Some(C::N(k0)) = pat.kid(0) {
                if k0.name() == "rangePattern" {
                    return self.range_pattern(k0, st);
                }
                if k0.name() == "literal" {
                    ts = k0.tokens();
                }
            }
        }
        if ts.is_empty() {
            return (BTreeSet::new(), false);
        }
        let head = ts[0];
        let one = |s: &str| -> BTreeSet<String> { [s.to_string()].into_iter().collect() };
        if head.text == "_" {
            self.wildcard_drop(pat, st, head);
            return (BTreeSet::new(), true);
        }
        if head.text == "otherwise" {
            if ts.len() >= 3 {
                env_set(env, &ts[2].text, st.clone(), false, "pattern");
            } else {
                self.wildcard_drop(pat, st, head);
            }
            return (BTreeSet::new(), true);
        }
        if ts.len() == 1 && head.kind == Kind::Lower {
            env_set(env, &head.text, st.clone(), false, "pattern");
            return (BTreeSet::new(), true);
        }
        if head.text == "true" || head.text == "false" {
            if known(st) && core_name(st) != Some("Bool") {
                let names = diagnostic_types(&[&boolean(), st]);
                self.typ("E-TYP-040", format!("literal pattern {} against {}", names[0], names[1]), head, &names[1], &names[0], "pattern", "LANG-06-01");
            }
            return (one(&head.text), false);
        }
        if pat.kid(0).map_or(false, |k| k.is("literal")) {
            if head.kind == Kind::Dec && crate::effects::lowering_allocates("decimal_literal") { self.eff.add("alloc", "proved", Some(head)); }
            let lt = self.stamp_literal(literal_type(pat.tokens()[0]));
            if known(st) {
                let a = if is_strlit(&lt) { string_view() } else { lt };
                // an integer literal over an arithmetic newtype is read as it, as its range patterns are (9.8, 6.9; X-1404)
                let view = if head.kind == Kind::Int { self.int_view(st) } else { st.clone() };
                let (ok, _) = assignable(&a, &view);
                if ok == Some(false) && *st != string() {
                    let displays = diagnostic_types(&[&a, &st]);
                    self.typ("E-TYP-040", format!("literal pattern {} against {}", displays[0], displays[1]), head, &displays[1], &displays[0], "pattern", "LANG-06-01");
                }
            }
            if core_name(st) == Some("Bool") {
                return (one(&head.text), false);
            }
            return (BTreeSet::new(), false);
        }
        if head.text == "null" {
            if known(st) && !st.is_optional() {
                self.typ("E-TYP-040", format!("`null` pattern against {}, which is not optional", st.show()), head, "T?", &st.show(), "null", "LANG-06-08");
            }
            return (one("null"), false);
        }
        if head.text == "present" {
            if known(st) && !st.is_optional() {
                self.typ("E-TYP-040", format!("`present` pattern against {}, which is not optional", st.show()), head, "T?", &st.show(), "present", "LANG-06-08");
            }
            let inner = st.opt_inner().cloned().unwrap_or_else(|| unknown(""));
            let Some(s0) = subs.first() else { return (one("present"), false) };
            // D-79: `present(0)` covers one present value, not every one; an irrefutable inner pattern covers the case, and
            // refutable ones cover it only together (`present(true)` and `present(false)` over Bool?)
            let (icov, icatch) = self.pattern(*s0, &inner, env, moving);
            if icatch || self.irrefutable(*s0) || iv::fault("match-final-dropped") {
                return (one("present"), false);
            }
            return (icov.iter().map(|c| format!("present/{c}")).collect(), false);
        }
        if head.text == "success" || head.text == "failure" {
            let mut inner = unknown("");
            match st {
                Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && !n.args.is_empty() => {
                    inner = if head.text == "success" { n.args[0].clone() } else { with_failures(named("Failure"), failure_set(st)) };
                }
                _ => {
                    if known(st) {
                        self.typ("E-TYP-040", format!("`{}` pattern against {}, which is not an Outcome", head.text, st.show()), head, "Outcome[T]", &st.show(), &head.text, "LANG-06-01");
                    }
                }
            }
            let Some(s0) = subs.first() else { return (one(&head.text), false) };
            let (icov, icatch) = self.pattern(*s0, &inner, env, moving); // D-79, as for `present`
            if icatch || self.irrefutable(*s0) {
                return (one(&head.text), false);
            }
            return (icov.iter().map(|c| format!("{}/{c}", head.text)).collect(), false);
        }
        if head.text == "is" {
            let ei = if ts.len() > 3 && ts[1].kind == Kind::Lower && ts[2].text == "." { 3 } else { 1 };
            let ename = ts[1..=ei].iter().map(|t| t.text.as_str()).collect::<String>();
            let unlent = match st { Type::Loan { inner, .. } => inner.as_ref(), t => t };
            if let Type::Dynamic(iface) = unlent.clone() {
                return self.dynamic_is_pattern(pat, &ts, &words, ei, &ename, &iface, env, moving);
            }
            if known(st) && core_name(st) != Some("Failure") {
                let displays = diagnostic_types(&[&st, &named("Failure")]);
                self.typ("E-TYP-040", format!("`is` pattern against {}, which is not a {expected}", displays[0], expected = displays[1]), head, &displays[1], &displays[0], "is", "LANG-06-01");
            }
            let ed = self.dc.table.get(&ename).cloned();
            let payload: BTreeMap<String, Type> = match &ed {
                Some(ed) if ed.kind == "error" => ed.payload.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                _ => {
                    let cands = self.error_candidates(&ename);
                    self.rec("E-NAM-001", format!("`{ename}` is not a declared error"), "LANG-04-08", ts[1], Self::nam(&ename, cands));
                    ed.as_ref().map(|ed| ed.payload.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
                }
            };
            let order: Vec<(String, Type)> = match &ed {
                Some(ed) => ed.payload.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                None => vec![],
            };
            let _ = payload;
            self.pattern_fields(pat, &order, env, moving, ts[ei], &ename, false, None);
            let fs = ed.as_ref().map(|d| FailureSet::singleton(named_of_decl(d, vec![]).named_ref().unwrap().interface_key())).unwrap_or_else(FailureSet::open);
            if let Some(i) = words.iter().position(|w| w == "as") {
                env_set(env, &ts[i + 1].text, with_failures(named("Failure"), fs.clone()), false, "pattern");
            }
            return (fs.identities, false);
        }
        if head.text == "(" {
            let items: Vec<Type> = match st {
                Type::Tuple(items) => items.clone(),
                _ => vec![unknown(""); subs.len()],
            };
            if let Type::Tuple(it) = st {
                if it.len() != subs.len() {
                    self.typ("E-TYP-040", format!("tuple pattern of {} against {}", subs.len(), st.show()), head, &st.show(), &format!("{} elements", subs.len()), "pattern", "LANG-06-01");
                }
            } else if known(st) {
                self.typ("E-TYP-040", format!("tuple pattern against {}", st.show()), head, "a tuple", &st.show(), "pattern", "LANG-06-01");
            }
            for (p, t) in subs.iter().zip(items.iter()) {
                self.pattern(*p, t, env, moving);
            }
            return (BTreeSet::new(), subs.iter().all(|p| self.irrefutable(*p)));
        }
        if head.text == "{" {
            let fields: BTreeMap<String, Type> = match st {
                Type::Record(fs) => fs.iter().cloned().collect(),
                _ => BTreeMap::new(),
            };
            if known(st) && !matches!(st, Type::Record(_)) {
                self.typ("E-TYP-040", format!("record pattern against {}", st.show()), head, "an anonymous record", &st.show(), "pattern", "LANG-06-01");
            }
            let keys: Vec<&Token> = ts.iter().filter(|t| t.kind == Kind::Lower).copied().collect();
            for (k, p) in keys.iter().zip(subs.iter()) {
                let t = fields.get(&k.text).cloned().unwrap_or_else(|| unknown(""));
                self.pattern(*p, &t, env, moving);
            }
            let rest: Vec<(String, Type)> = fields.iter().filter(|(f, _)| !keys.iter().any(|k| k.text == **f)).map(|(f, t)| (f.clone(), t.clone())).collect();
            self.left_out_drop(&rest, head, "the record pattern");
            return (BTreeSet::new(), subs.iter().all(|p| self.irrefutable(*p)));
        }
        if head.kind == Kind::Upper {
            let d = self.decl_of(st);
            if let Some(d) = &d {
                if d.kind == "enum" {
                    let payload = match d.variants.get(&head.text) {
                        Some(p) => p.clone(),
                        None => {
                            self.rec("E-NAM-001", format!("{} has no variant `{}`", d.name, head.text), "LANG-09-05", head, Self::nam(&head.text, d.variants.sorted_keys()));
                            return (BTreeSet::new(), false);
                        }
                    };
                    let mm = self.recv_subst(st, d);
                    let fields: Vec<(String, Type)> = payload.iter().map(|(k, v)| (k.clone(), self.subst(v, &mm))).collect();
                    let what = format!("the variant pattern `{}`", head.text);
                    let covs = self.pattern_fields(pat, &fields, env, moving, head, &format!("{}.{}", d.name, head.text), false, Some(&what));
                    // D-79: a variant is covered by irrefutable payload patterns, or, for a one-field payload, by refutable
                    // ones that cover the field's cases together (`Flag(true)` and `Flag(false)`)
                    if self.field_patterns(pat).iter().all(|fp| self.irrefutable(*fp)) {
                        return (one(&head.text), false);
                    }
                    if payload.len() == 1 && covs.len() == 1 {
                        let (cov, catch) = &covs[0];
                        return (if *catch { one(&head.text) } else { cov.iter().map(|c| format!("{}/{c}", head.text)).collect() }, false);
                    }
                    return (BTreeSet::new(), false);
                }
                if d.kind == "class" {
                    if self.dc.table.get(&head.text).map_or(true, |p| named_of_decl(p, vec![]) != named_of_decl(d, vec![])) {
                        self.typ("E-TYP-040", format!("pattern {} against {}", head.text, st.show()), head, &st.show(), &head.text, "pattern", "LANG-06-01");
                        return (BTreeSet::new(), false);
                    }
                    let mat = |arm: &str| Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(arm))]);
                    self.class_pattern_uses.insert((head.line, head.col));
                    if !moving {
                        self.rec("E-MAT-002", format!("destructuring class {} needs `match move` / `let … = move` (9.8)", d.name), "LANG-09-06", head, mat(&d.name));
                    }
                    if d.has_cleanup {
                        self.rec("E-MAT-002", format!("class {} has a cleanup and cannot be destructured", d.name), "LANG-09-06", head, mat(&d.name));
                    }
                    if self.foreign(d) {
                        // a class pattern names every field, so like the constructor it needs them all visible here (9.8; D-882)
                        let hidden: Vec<String> = d.fields.iter().filter(|(_, (_, exp, _))| !exp).map(|(f, _)| f.clone()).collect();
                        if !hidden.is_empty() {
                            let s = if hidden.len() > 1 { "s" } else { "" };
                            let list = hidden.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ");
                            self.rec("E-NAM-004", format!("class pattern {}(…) is not usable here: field{s} {list} not exported ({} is declared in {})", d.name, d.name, d.module), "LANG-09-02", head, Self::nam(&d.name, hidden));
                        }
                    }
                    let mm = self.recv_subst(st, d);
                    let fields: Vec<(String, Type)> = d.fields.iter().map(|(k, v)| (k.clone(), self.subst(&v.0, &mm))).collect();
                    let saved_owner = self.pattern_owner;
                    if !moving || d.has_cleanup {
                        self.pattern_owner = (false, None); // the destructure is refused already (E-MAT-002)
                    }
                    self.pattern_fields(pat, &fields, env, moving, head, &d.name.clone(), true, None);
                    self.pattern_owner = saved_owner;
                    // D-79: a class destructure always matches only when every field pattern is irrefutable
                    let always = self.field_patterns(pat).iter().all(|fp| self.irrefutable(*fp));
                    return (BTreeSet::new(), always);
                }
            }
            if known(st) {
                self.typ("E-TYP-040", format!("pattern {} against {}", head.text, st.show()), head, &st.show(), &head.text, "pattern", "LANG-06-01");
            } else {
                for p in pat.find_all("pattern") {
                    if !p.same(pat) {
                        for b in self.names_in(p) {
                            env_set(env, &b, unknown("pattern binding"), false, "pattern");
                        }
                    }
                }
            }
            return (BTreeSet::new(), false);
        }
        (BTreeSet::new(), false)
    }

    /// A range pattern (9.8, X-517): over the integer types only, with the bounds of a refinement (X-512). An empty
    /// or inverted range, a bound that does not fold and a bound outside the base's own range are E-MAT-005; a range
    /// over a scrutinee that is not an integer type is E-TYP-040. A range covers no named case and is never a
    /// catch-all: interval coverage is computed in match_ (X-518).
    fn range_pattern(&mut self, rp: N<'a>, st: &Type) -> (BTreeSet<String>, bool) {
        let tok = ftok(rp).clone();
        let shown: String = rp.tokens().iter().map(|t| t.text.as_str()).collect();
        let view = self.int_view(st); // an arithmetic newtype's bounds are read as it (9.8, 6.9; X-1404)
        let st = &view;
        if known(st) && int_bounds(st).is_none() {
            self.typ("E-TYP-040", format!("range pattern against {}, which is not an integer type", st.show()), &tok, "an integer type", &st.show(), &shown, "LANG-06-01");
            return (BTreeSet::new(), false);
        }
        let Some(base) = core_name(st) else { return (BTreeSet::new(), false) };
        let Some(full) = int_types(base) else { return (BTreeSet::new(), false) };
        let (lo, hi, mut why) = self.dc.range_of(rp, base);
        if why.is_none() {
            for b in [lo, hi].into_iter().flatten() {
                if b < full.0 || b > full.1 {
                    why = Some(format!("the bound {b} is outside {base}'s own range [{}, {}]", full.0, full.1));
                    break;
                }
            }
        }
        if why.is_none() && lo.unwrap_or(full.0) > hi.unwrap_or(full.1) {
            why = Some("the range is empty".into());
        }
        if let Some(why) = why {
            self.rec("E-MAT-005", format!("the range pattern `{shown}` is not well formed: {why}"), "LANG-09-05", &tok, Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(&st.show()))]));
        }
        (BTreeSet::new(), false)
    }

    /// The interval a range pattern matches over the scrutinee type, clipped to the base's own range (9.8), or None
    /// for every other pattern and for a range the typer has already rejected (E-MAT-005).
    fn pattern_interval(&mut self, pat: N<'a>, st: &Type) -> Option<Interval> {
        let Some(C::N(rp)) = pat.kid(0) else { return None };
        if rp.name() != "rangePattern" {
            return None;
        }
        let view = self.int_view(st);
        let Some(base) = core_name(&view) else { return None };
        let Some(full) = int_types(base) else { return None };
        let (lo, hi, why) = self.dc.range_of(rp, base);
        if why.is_some() || [lo, hi].into_iter().flatten().any(|b| b < full.0 || b > full.1) {
            return None;
        }
        let low = lo.unwrap_or(full.0);
        let high = hi.unwrap_or(full.1);
        if low <= high {
            Some((low, high))
        } else {
            None
        }
    }

    /// The interval `cur` less the values `cut` matches, where one interval can say it (9.8): cutting an end trims it,
    /// cutting the middle leaves `cur` (the domain has no unions) and a cut covering `cur` leaves nothing sayable.
    fn minus_interval(cur: Interval, cut: Interval) -> Option<Interval> {
        let (lo, hi) = cur;
        let (clo, chi) = cut;
        if clo <= lo && hi <= chi {
            return None;
        }
        if clo <= lo {
            return Some((chi + 1, hi));
        }
        if chi >= hi {
            return Some((lo, clo - 1));
        }
        Some(cur)
    }

    /// The intervals of `whole` the covered intervals leave out, ascending (9.8, X-518).
    fn uncovered(covered: &[Interval], whole: Interval) -> Vec<Interval> {
        let mut out: Vec<Interval> = vec![];
        let mut cur = whole.0;
        let mut sorted = covered.to_vec();
        sorted.sort();
        for (lo, hi) in sorted {
            if hi < cur {
                continue;
            }
            if lo > cur {
                out.push((cur, (lo - 1).min(whole.1)));
            }
            cur = cur.max(hi + 1);
            if cur > whole.1 {
                return out;
            }
        }
        if cur <= whole.1 {
            out.push((cur, whole.1));
        }
        out
    }

    /// The first part of a `let` pattern that can fail to match a value of `st`, or none (5.1; D-243). A `let`
    /// destructures a class, tuple or record, so a variant, a literal, a range (9.8), `null`, `present(…)`,
    /// `success(…)`, `failure(…)` or `is …` pattern is refutable at any depth; `_` and a name always match. A
    /// pattern the typer has already rejected against its type is left to that record.
    pub fn let_refutable(&self, pat: N<'a>, st: &Type) -> Option<N<'a>> {
        let ts = pat.direct_tokens();
        let subs = pat.child_nodes("pattern");
        if ts.is_empty() {
            return match pat.kid(0) {
                Some(C::N(k0)) if k0.name() == "rangePattern" => Some(pat), // a range pattern can fail to match (9.8; E-MAT-004)
                Some(C::N(k0)) if k0.name() == "literal" => Some(pat),
                _ => None,
            };
        }
        let head = ts[0];
        if head.text == "_" || head.text == "otherwise" || (ts.len() == 1 && head.kind == Kind::Lower) {
            return None;
        }
        if head.text == "(" {
            let items: Vec<Type> = match st {
                Type::Tuple(items) => items.clone(),
                _ => vec![unknown(""); subs.len()],
            };
            return subs.iter().zip(items.iter()).find_map(|(p, t)| self.let_refutable(*p, t));
        }
        if head.text == "{" {
            let fields: Vec<(String, Type)> = match st {
                Type::Record(fs) => fs.iter().map(|(k, t)| (k.clone(), t.clone())).collect(),
                _ => vec![],
            };
            let keys: Vec<&Token> = ts.iter().filter(|t| t.kind == Kind::Lower).copied().collect();
            return keys.iter().zip(subs.iter()).find_map(|(k, p)| {
                let ft = fields.iter().find(|(n, _)| *n == k.text).map(|(_, t)| t.clone()).unwrap_or_else(|| unknown(""));
                self.let_refutable(*p, &ft)
            });
        }
        if head.kind == Kind::Upper {
            let d = self.decl_of(st)?;
            if d.kind == "enum" {
                return Some(pat);
            }
            if d.kind != "class" || self.dc.table.get(&head.text).map_or(true, |p| named_of_decl(p, vec![]) != named_of_decl(&d, vec![])) {
                return None;
            }
            let mm = self.recv_subst(st, &d);
            let pfs = pat.find("patternFields").map(|n| n.child_nodes("patternField")).unwrap_or_default();
            for pf in pfs {
                let pts = pf.direct_tokens();
                let Some(sub) = pf.find("pattern") else { continue };
                let named = if pts.len() > 1 && pts[0].kind == Kind::Lower && pts[1].text == ":" { d.fields.iter().find(|(k, _)| **k == pts[0].text).map(|(_, v)| self.subst(&v.0, &mm)) } else { None };
                if let Some(r) = self.let_refutable(sub, &named.unwrap_or_else(|| unknown(""))) {
                    return Some(r);
                }
            }
            return None;
        }
        Some(pat)
    }

    /// The pattern of each field of a variant or class pattern.
    /// DQ1 (X-889, X-894): `is Class` over a `dynamic I` is the checked way out of `dynamic`. It matches when the value
    /// behind the interface is that class: a non-generic class that implements I. `as p` binds the value as the class,
    /// owned in a moving match and lent otherwise; field patterns destructure it as a class pattern does (9.8), so they
    /// need a moving match and name every field. It covers no case of its own: a `_` arm takes the rest.
    #[allow(clippy::too_many_arguments)]
    /// The candidates of `is X` where X is no declared error: every error the table holds, as before, but of the
    /// standard library's failure kinds (fortis.prelude and fortis.host, 10.3; X-1401) only those within two edits
    /// of X, so a misspelt kind is named and every other record keeps the list it always had (checker/typer.py
    /// `error_candidates`).
    fn error_candidates(&self, ename: &str) -> Vec<String> {
        let mut cands: Vec<String> = self
            .dc
            .table
            .decls
            .iter()
            .filter(|(_, v)| v.kind == "error" && (!matches!(v.module.as_str(), "fortis.prelude" | "fortis.host") || edit_distance(ename, &v.name) <= 2))
            .map(|(k, _)| k.clone())
            .collect();
        cands.sort();
        cands
    }

    fn dynamic_is_pattern(&mut self, pat: N<'a>, ts: &[&Token], words: &[String], ei: usize, ename: &str, iface: &NamedT, env: &Env, moving: bool) -> (BTreeSet<String>, bool) {
        let head = ts[0];
        let binding = words.iter().position(|w| w == "as").map(|i| ts[i + 1].text.clone());
        let dyn_show = Type::Dynamic(iface.clone()).show();
        let unbound = |this: &mut Self| {
            for fp in this.field_patterns(pat) {
                this.pattern(fp, &unknown(""), env, moving);
            }
            if let Some(b) = &binding {
                env_set(env, b, unknown(""), false, "pattern");
            }
            (BTreeSet::new(), false)
        };
        let decl = self.dc.table.get(ename).cloned();
        let d = match decl {
            Some(d) if d.kind == "class" => d,
            other => {
                let what = match &other {
                    None => "is not declared".to_string(),
                    Some(d) => format!("is {} {}", if d.kind.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" }, d.kind),
                };
                self.typ("E-TYP-040", format!("`is {ename}` against {dyn_show}: {ename} {what}; the checked pattern out of `dynamic` names a class (9.8)"), head, "a class", ename, "is", "LANG-09-06");
                return unbound(self);
            }
        };
        if !d.type_params.is_empty() {
            self.typ("E-TYP-040", format!("`is {ename}` against {dyn_show}: {ename} is generic, and a `dynamic` value does not carry its type arguments (9.8)"), head, "a non-generic class", ename, "is", "LANG-09-06");
            return unbound(self);
        }
        let ct = named_of_decl(&d, vec![]);
        if self.bound_holds(&ct, iface) == Some(false) {
            let names = diagnostic_types(&[&ct, &iface.as_type()]);
            self.typ("E-TYP-040", format!("`is {ename}` against {dyn_show}: {} does not implement {}, so no such value is ever one (9.8)", names[0], names[1]), head, &names[1], &names[0], "is", "LANG-09-06");
            return unbound(self);
        }
        let mat = |arm: &str| Json::obj([("missing_variants", Json::Arr(vec![])), ("arm_set", Json::str(arm))]);
        if !self.field_patterns(pat).is_empty() || pat.find("patternFields").is_some() {
            if let Some(b) = &binding {
                self.rec("E-MAT-002", format!("`is {ename}(…) as {b}` destructures the value, so nothing whole is left to bind: write the fields or `as`, not both (9.8)"), "LANG-09-06", head, mat(&d.name));
                return unbound(self);
            }
            let refutable = self.field_patterns(pat).into_iter().find(|fp| {
                let ts = fp.tokens();
                !(ts.len() == 1 && (ts[0].text == "_" || ts[0].kind == Kind::Lower))
            });
            if let Some(fp) = refutable {
                let at = fp.tokens()[0];
                self.rec("E-MAT-002", format!("`is {ename}(…)` against {dyn_show}: each field binds a name or `_`; test a field in the arm's `when` (9.8)"), "LANG-09-06", at, mat(&d.name));
                return unbound(self);
            }
            self.class_pattern_uses.insert((head.line, head.col));
            if !moving {
                self.rec("E-MAT-002", format!("destructuring class {} needs `match move` / `let … = move` (9.8)", d.name), "LANG-09-06", head, mat(&d.name));
            }
            if d.has_cleanup {
                self.rec("E-MAT-002", format!("class {} has a cleanup and cannot be destructured", d.name), "LANG-09-06", head, mat(&d.name));
            }
            if self.foreign(&d) {
                let hidden: Vec<String> = d.fields.iter().filter(|(_, (_, exp, _))| !exp).map(|(f, _)| f.clone()).collect();
                if !hidden.is_empty() {
                    let s = if hidden.len() > 1 { "s" } else { "" };
                    let list = hidden.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ");
                    self.rec("E-NAM-004", format!("class pattern {}(…) is not usable here: field{s} {list} not exported ({} is declared in {})", d.name, d.name, d.module), "LANG-09-02", head, Self::nam(&d.name, hidden));
                }
            }
            let fields: Vec<(String, Type)> = d.fields.iter().map(|(k, v)| (k.clone(), v.0.clone())).collect();
            let saved_owner = self.pattern_owner;
            if !moving || d.has_cleanup {
                self.pattern_owner = (false, None); // the destructure is refused already (E-MAT-002)
            }
            self.pattern_fields(pat, &fields, env, moving, ts[ei], &d.name.clone(), true, None);
            self.pattern_owner = saved_owner;
            return (BTreeSet::new(), false);
        }
        if let Some(b) = &binding {
            env_set(env, b, ct.clone(), false, "pattern");
        }
        (BTreeSet::new(), false)
    }

    pub fn field_patterns(&self, pat: N<'a>) -> Vec<N<'a>> {
        match pat.find("patternFields") {
            Some(pfs) => pfs.child_nodes("patternField").into_iter().filter_map(|pf| pf.find("pattern")).collect(),
            None => vec![],
        }
    }

    /// Bind each field pattern; return each typed field pattern's (covered cases, is catch-all) in order (D-79). With
    /// `drops_rest` (a variant pattern), each payload field the pattern leaves out is matched by `_` (9.8; D-986).
    #[allow(clippy::too_many_arguments)]
    pub fn pattern_fields(&mut self, pat: N<'a>, fields: &[(String, Type)], env: &Env, moving: bool, tok: &Token, label: &str, require_all: bool, drops_rest: Option<&str>) -> Vec<(BTreeSet<String>, bool)> {
        let mut covs: Vec<(BTreeSet<String>, bool)> = vec![];
        let pfs = match pat.find("patternFields") {
            Some(pf) => pf.child_nodes("patternField"), // its own, not a nested pattern's
            None => vec![],
        };
        let names_: Vec<String> = fields.iter().map(|(k, _)| k.clone()).collect();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (i, pf) in pfs.iter().enumerate() {
            let ts = pf.direct_tokens();
            let sub = pf.find("pattern");
            let fname;
            if !ts.is_empty() && ts[0].kind == Kind::Lower && ts.len() > 1 && ts[1].text == ":" {
                fname = ts[0].text.clone();
                if !names_.contains(&fname) {
                    self.rec("E-NAM-001", format!("{label} has no field `{fname}`"), "LANG-09-05", ts[0], Self::nam(&fname, names_.clone()));
                    continue;
                }
            } else {
                if require_all {
                    self.typ("E-TYP-130", format!("class destructure of {label} names every field"), ftok(*pf), "field: pattern", "positional", label, "LANG-09-06");
                }
                if i >= names_.len() {
                    let s = if names_.len() != 1 { "s" } else { "" };
                    self.typ("E-TYP-130", format!("{label} has {} payload field{s}", names_.len()), ftok(*pf), &names_.len().to_string(), &(i + 1).to_string(), label, "LANG-09-05");
                    continue;
                }
                fname = names_[i].clone();
            }
            seen.insert(fname.clone());
            let ft = fields.iter().find(|(k, _)| *k == fname).map(|(_, t)| t.clone()).unwrap();
            if let Some(sub) = sub {
                covs.push(self.pattern(sub, &ft, env, moving));
            }
        }
        if require_all {
            let missing: Vec<String> = names_.iter().filter(|f| !seen.contains(*f)).cloned().collect();
            if !missing.is_empty() {
                let s = if missing.len() > 1 { "s" } else { "" };
                self.typ("E-TYP-050", format!("destructure of {label} lacks field{s} {}", missing.join(", ")), tok, &missing.join(", "), "absent", label, "LANG-09-06");
            }
        }
        if let Some(what) = drops_rest {
            let rest: Vec<(String, Type)> = fields.iter().filter(|(f, _)| !seen.contains(f)).cloned().collect();
            self.left_out_drop(&rest, tok, what);
        }
        covs
    }

    /// A payload or record field that a variant or record pattern leaves out (a bare `Has`, `Both(a: a)`, `{ n: n }`)
    /// is matched by `_` (9.8, X-876; D-986): in a pattern that owns what it matches it is destroyed, so a linear one is
    /// E-OBL-001 and a `Failure` is discharged, adding `recovers` (10.4; D-979), as `_` written out would be.
    fn left_out_drop(&mut self, rest: &[(String, Type)], tok: &Token, what: &str) {
        if !self.pattern_owner.0 {
            return;
        }
        for (fname, ft) in rest {
            let s = strip(ft).clone();
            if !known(&s) {
                continue;
            }
            if core_name(&s) == Some("Failure") {
                self.discharges.push((tok.line, "left-out failure field".into())); // discharged: recovers effect (D-986)
                self.eff.add("recovers", "proved", Some(tok));
            } else if self.is_linear(ft) {
                let origin = format!("{}:{}", tok.line, tok.col);
                self.obl_err("E-OBL-001", format!("{what} leaves out the linear field `{fname}` ({}), so it is destroyed here without being consumed: a left-out field is matched by `_`; name it in the pattern and consume it (9.8)", s.show()), tok, &origin, fname, "LANG-10-01");
            }
        }
    }

    pub fn names_in(&self, pat: N<'a>) -> Vec<String> {
        let mut out = Vec::new();
        let ts = pat.direct_tokens();
        let words: Vec<&str> = ts.iter().map(|t| t.text.as_str()).collect();
        if let Some(i) = words.iter().position(|w| *w == "as") {
            out.push(ts[i + 1].text.clone());
        }
        if words.first() == Some(&"otherwise") && ts.len() >= 3 {
            out.push(ts[2].text.clone());
        }
        if ts.len() == 1 && ts[0].kind == Kind::Lower && ts[0].text != "_" {
            out.push(ts[0].text.clone());
        }
        for sub in pat.find_all("pattern") {
            if !sub.same(pat) {
                out.extend(self.names_in(sub));
            }
        }
        out
    }

    pub fn if_expr(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let mut results: Vec<(Type, Token)> = Vec::new();
        let entry = self.facts.clone();
        self.arm_loans.push(vec![]);
        self.arm_owned.push(false);
        let entry_frame = self.own.captured.clone();
        let mut frames = Vec::new();
        let ends = self.if_expr_paths(node, env, expected, &mut results, &mut frames);
        let handed = self.arm_loans.pop().unwrap_or_default();
        let owned = self.arm_owned.pop().unwrap_or(false);
        // D-76: each branch runs from its condition's state, and the expression's value comes from one of them; the state
        // after is the join of the branches that complete, never the last branch walked
        self.facts = if ends.is_empty() { entry } else { Facts::join_all(&ends) };
        self.own.captured = if frames.is_empty() { entry_frame } else { Self::frame_meet(&frames) }; // the observation frame too (13; D-1823)
        self.take_handed(handed); // the branches' loans go to the expression's consumer (7.3; D-355)
        let res = self.unify_branches(&results, "if-expression branch", expected);
        self.note_owned_part(node, &res, owned); // a branch's own value beside a lent one (7.9; D-389)
        res
    }

    /// Walk an if-expression's branches, each from the state its condition gives; return the end states of those that
    /// complete (D-76), and add their observation frames to `frames` (13; D-1823).
    fn if_expr_paths(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>, results: &mut Vec<(Type, Token)>, frames: &mut Vec<crate::owners::Ordered<String>>) -> Vec<Facts> {
        let mut ends: Vec<Facts> = vec![];
        let mut nxt = self.facts.clone(); // the state the next block starts from
        let mut other = self.facts.clone(); // the state when every condition so far was false
        let mut other_frame = self.own.captured.clone(); // the frame then: a branch does not see another's captures
        let mut has_else = false;
        for c in node.kids() {
            if c.text_is("else") {
                has_else = true;
                continue;
            }
            match c.name() {
                Some("expr") => {
                    let cond = c.node().unwrap();
                    self.facts = other.clone();
                    self.own.captured = other_frame.clone();
                    let (yes, no, _) = self.condition_states(cond, env);
                    nxt = yes;
                    other = no;
                    other_frame = self.own.captured.clone();
                }
                Some("block") => {
                    let b = c.node().unwrap();
                    self.facts = nxt.clone();
                    self.own.captured = other_frame.clone();
                    self.ctx.push("ifexpr".into());
                    self.arm_types.push(vec![]);
                    self.exit_frames.push((self.depth, vec![]));
                    self.give_captures.push(vec![]);
                    self.branch_expected.push(expected.cloned());
                    self.walk_block(b, env);
                    self.branch_expected.pop();
                    let gives = self.arm_types.pop().unwrap();
                    let gave = self.exit_frames.pop().map(|f| f.1).unwrap_or_default();
                    frames.extend(self.give_captures.pop().unwrap_or_default());
                    self.ctx.pop();
                    let falls = !self.terminates(b); // D-76: an early `give` does not stop the branch falling through
                    if falls {
                        self.typ("E-TYP-110", "if-expression branch does not end in `give`".into(), ftok(b), "give value", "no give", "if expression", "LANG-05-05");
                    }
                    results.extend(gives);
                    ends.extend(gave); // D-76: the state at every `give`, an early one included
                    if falls {
                        ends.push(self.facts.clone());
                        frames.push(self.own.captured.clone());
                    }
                    nxt = other.clone();
                }
                Some("ifExpr") => {
                    let n = c.node().unwrap();
                    self.facts = other.clone();
                    self.own.captured = other_frame.clone();
                    let mut sub: Vec<(Type, Token)> = Vec::new();
                    ends.extend(self.if_expr_paths(n, env, expected, &mut sub, frames));
                    let t = self.unify_branches(&sub, "if-expression branch", expected);
                    results.push((t, ftok(n).clone()));
                }
                _ => {}
            }
        }
        if !has_else {
            ends.push(other);
            frames.push(other_frame);
        }
        ends
    }

    pub fn condition(&mut self, expr: N<'a>, env: &Env) {
        let t0 = self.infer(Some(expr), env, None);
        let t = strip(&t0).clone();
        if !known(&t) {
            return;
        }
        if core_name(&t) != Some("Bool") || t.is_optional() {
            let tk = ftok(expr);
            let span = expr.tokens().iter().take(6).map(|x| x.text.clone()).collect::<Vec<_>>().join(" ");
            let names = diagnostic_types(&[&t, &boolean()]);
            self.typ("E-TYP-010", format!("condition has type {}, not {}", names[0], names[1]), tk, &names[1], &names[0], &span, "LANG-05-03");
        }
    }
}

/// The edit distance between two names (fortis-names `levenshtein`, conformance/tools/names.py `levenshtein`).
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(ca != *cb));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The ownership marker an expression is, below its single-child wrappers and parentheses (`copy p`, `(alias p)`),
/// else None (7.5). checker/typer.py's `marker_of`.
fn marker_of(e: N<'_>) -> Option<&'static str> {
    let mut e = e;
    loop {
        let kids = e.kids();
        if e.name() == "markerExpr" {
            let text = kids.first().and_then(|k| k.tokens().first().map(|t| t.text.clone()))?;
            return ["copy", "alias", "move", "editable"].into_iter().find(|m| *m == text);
        }
        if e.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") {
            e = kids[1].node()?;
            continue;
        }
        if kids.len() != 1 {
            return None;
        }
        e = kids[0].node()?;
    }
}
