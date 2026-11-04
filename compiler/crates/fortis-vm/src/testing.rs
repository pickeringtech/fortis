//! The test runner (Language Reference 14; Programme 8.1 to 8.3; PROG-TST-01, PROG-TST-02; X-131).
//!
//! One runner serves every testing mode of Language 1.0:
//!
//! - **Example tests** (`test "…" { … }`): one case.
//! - **Table tests** (`test "…" cases { … } as row { … }`): one case per row. A row runs alone by its name
//!   (`case`), so a failing row reproduces exactly; a row is already the minimal failing input.
//! - **Properties** (`property "…" forall (…)`): inputs are generated from the parameter types and refinements. Case
//!   `k` draws from a generator seeded by the run's seed and `k`, so a failure replays from the seed and its case.
//!   A failing input is shrunk within the valid domain (each candidate keeps the refinement) while it still fails
//!   the same way.
//! - **Fuzzing** (`fuzz`): every property is also a fuzz target. Inputs are mutated from a corpus and guided by the
//!   branches the VM records; an input that takes a new branch joins the corpus. The corpus persists in a directory
//!   across runs and is minimised to the smallest inputs that keep its coverage. Each case has an execution budget,
//!   so a hang is a finding. A failure is shrunk, saved with its seed, and replays from the saved file (`replay`).
//!
//! Every outcome is a record (PROG-DIA-07): one `test-result` per case, and one `property-failure` for each
//! minimised failure, naming the seed, the original and minimal inputs and the command that replays it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use fortis_diag::Json;
use fortis_mir::model::{Program, TestDef};
use fortis_types::types::Type;

use crate::machine::{Exit, Flow, Frame, Halt, Vm, R};
use crate::sync::Rc;
use crate::value::{TupleVal, Value};

/// What to run and how.
#[derive(Clone, Debug)]
pub struct Options {
    pub test_coverage: Option<crate::coverage::Coverage>,
    /// only the declaration with this title
    pub test: Option<String>,
    /// only this case: a table row's name, or `case K` of a property
    pub case: Option<String>,
    /// the run's seed (by default each property's own, derived from its title)
    pub seed: Option<u64>,
    /// generated cases per property
    pub cases: usize,
    /// execution steps one case may take (X-870): by default the run's allowance, capped at `CASE_STEPS`
    pub fuel: Option<u64>,
    /// steps of shrinking one failure may take
    pub shrink_budget: usize,
    pub fuzz: Option<Fuzz>,
    /// one saved input to run (a failure file written by fuzzing): `{"test": …, "inputs": {…}}`
    pub replay: Option<PathBuf>,
    /// the command a replay names (`fortis test FILE`)
    pub command: String,
    /// the file each declaration's records name, by origin, as `report_files` gives them (D-302)
    pub decl_files: std::collections::HashMap<String, String>,
    /// where the module's snapshots are (by default `snapshots/` beside `file`; X-860)
    pub snapshots: Option<fortis_runtime::snapshot::Store>,
    /// `--update-snapshots`: every snapshot assertion writes its value and passes (X-861)
    pub update_snapshots: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { test_coverage: None, test: None, case: None, seed: None, cases: 100, fuel: None, shrink_budget: 2_000, fuzz: None, replay: None, command: "fortis test".into(), decl_files: Default::default(), snapshots: None, update_snapshots: false }
    }
}

impl Options {
    pub fn from_protocol(p: fortis_runtime::testing::Options, decl_files: std::collections::HashMap<String, String>) -> Self {
        Self { test: p.test, case: p.case, seed: p.seed, cases: p.cases, shrink_budget: p.shrink_budget,
            fuzz: p.fuzz.then(|| Fuzz { budget: p.budget, corpus: p.corpus }), replay: p.replay,
            command: p.command, decl_files, update_snapshots: p.update_snapshots, ..Self::default() }
    }
}

#[derive(Clone, Debug)]
pub struct Fuzz {
    /// executions per target
    pub budget: usize,
    /// where each target's corpus persists (`DIR/<target>/`), with its failures (`DIR/<target>/failures/`)
    pub corpus: Option<PathBuf>,
}

pub struct Outcome {
    pub coverage_calls: usize,
    pub records: Vec<Json>,
    /// a reported failure's payload keys in declaration order, by its index in `records`: the JSON record sorts
    /// them, and the text a person reads keeps the order the error declares them in, as `fortis test` prints it
    pub payload_orders: HashMap<usize, Vec<String>>,
    pub passed: usize,
    pub failed: usize,
    pub out: Vec<String>,
    pub trace: Vec<String>,
}

/// Run the program's tests as `opts` selects, on a thread with the VM's stack.
pub fn run(prog: &Program, file: &str, opts: &Options) -> Outcome {
    let _output_drain = fortis_runtime::output::Drain;
    let _ = fortis_runtime::telemetry::mode();
    let (prog, file, opts) = (prog, file.to_string(), opts.clone());
    crate::on_big_stack(move || {
        crate::coverage::reset_calls();
        let mut vm = Vm::new(prog, &file);
        vm.test_coverage = opts.test_coverage.clone();
        // a record names the module that declares its origin, relative to its package, as `fortis test` does (D-302)
        vm.decl_files = opts.decl_files.clone();
        let mut store = opts.snapshots.clone().unwrap_or_else(|| fortis_runtime::snapshot::Store::for_file(Path::new(&file), false));
        store.update = opts.update_snapshots;
        vm.snapshots = Some(store);
        Runner { vm, prog, opts, records: vec![], payload_orders: HashMap::new(), passed: 0, failed: 0 }.all()
    })
}

type Args = Vec<(String, Value)>;

struct Runner<'p> {
    vm: Vm<'p>,
    prog: &'p Program,
    opts: Options,
    records: Vec<Json>,
    payload_orders: HashMap<usize, Vec<String>>,
    passed: usize,
    failed: usize,
}

/// FNV-1a: a stable 64-bit hash for seeds and corpus file names.
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// A property's default seed: its title's hash, so a run is reproducible without naming one.
pub fn title_seed(title: &str) -> u64 {
    fnv(title.as_bytes())
}

/// A failing expect's message, `expect:LINE:EVIDENCE`, as its line and its evidence (`actual=… expected=…`).
pub fn expect_parts(m: &str) -> (i64, &str) {
    let (line, _, text) = fortis_runtime::testing::expectation_parts(m);
    (line, text)
}

/// A test result's evidence, the shape `fortis test` gives: what happened, what was expected, and the failing
/// `expect`'s line, or 0 when no expect failed (14).
fn evidence(actual: &str, expected: &str, line: i64) -> Json {
    Json::obj([("actual", Json::str(actual)), ("expected", Json::str(expected)), ("line", Json::Int(line))])
}

/// The status and evidence of one case's result.
fn classify(r: R<Value>) -> (&'static str, Json) {
    let ev = |actual: String, expected: &str| evidence(&actual, expected, 0);
    match r {
        Ok(v) if v.is_failure() => {
            let code = match &v {
                Value::Failure(f) => f.borrow().code.to_string(),
                _ => String::new(),
            };
            ("fail", ev(format!("failure {code}"), "success"))
        }
        Ok(_) | Err(Exit::Flow(Flow::Return(_))) => ("pass", Json::Obj(BTreeMap::new())),
        Err(Exit::Flow(Flow::Fail(v))) => {
            let code = match &v {
                Value::Failure(f) => f.borrow().code.to_string(),
                _ => String::new(),
            };
            ("fail", ev(format!("failure {code}"), "success"))
        }
        Err(Exit::Halt(Halt::Dynamic(m))) if m.starts_with("expect:") => {
            ("fail", fortis_runtime::testing::expectation_evidence(&m))
        }
        Err(Exit::Halt(Halt::Dynamic(m))) if m.starts_with("budget:") => ("error", ev("hang: execution budget exhausted".into(), "the case completes within its budget")),
        Err(Exit::Halt(Halt::Dynamic(m))) => ("error", ev(m, "a well-formed run")),
        Err(Exit::Halt(Halt::Defect(k))) => ("error", ev(format!("defect {k}"), "no defect")),
        Err(Exit::Halt(Halt::Cancel)) => ("error", ev("cancelled".into(), "completion")),
        Err(Exit::Halt(Halt::Shutdown)) => ("error", ev("shutdown".into(), "completion")),
        Err(Exit::Flow(f)) => ("error", ev(format!("{f:?}"), "completion")),
    }
}

/// The payload keys of a reported failure in declaration order: `declared` is the VM's `k=v,k=v` field in that
/// order, `record` the JSON record whose payload holds the keys. A value may hold `,` or `=`, so a segment counts
/// only when its key is one of the record's and not yet seen; any key left over follows in sorted order.
pub fn payload_order(declared: &str, record: &Json) -> Vec<String> {
    let keys: Vec<String> = match record.get("payload") {
        Some(Json::Obj(m)) => m.keys().cloned().collect(),
        _ => return vec![],
    };
    let mut out: Vec<String> = Vec::new();
    for seg in declared.split(',') {
        if let Some((k, _)) = seg.split_once('=') {
            if keys.iter().any(|x| x == k) && !out.iter().any(|x| x == k) {
                out.push(k.to_string());
            }
        }
    }
    for k in keys {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// Convert a validated wire input into fresh VM storage. The checked type determines representation.
fn decode(prog: &Program, ty: &Type, d: &Json, j: &Json) -> Option<Value> {
    use crate::value::{shared, EnumVal, Obj, OrderedMap, RecordVal, freeze};
    use fortis_mir::model::TypeKind;
    use fortis_types::types::{core_name, int_bounds};
    use fortis_runtime::testing as p;
    let child_domain = |key: &str| d.get(key);
    if let Type::Optional(inner) = ty { return if *j == Json::Null {Some(Value::Null)} else {decode(prog, inner, child_domain("item")?, j)}; }
    if let Type::Tuple(ts) = ty {
        let ds = d.get("items")?.as_arr()?; let xs = j.get("tuple")?.as_arr()?;
        return Some(Value::Tuple(Rc::new(TupleVal::from(ts.iter().zip(ds).zip(xs).map(|((t, d), v)| decode(prog, t, d, v)).collect::<Option<Vec<_>>>()?))));
    }
    if let Type::Record(fs) = ty {
        let ds = d.get("fields")?.as_arr()?;
        return Some(Value::Record(shared(RecordVal::from(fs.iter().map(|(n, t)| {
            let dom = ds.iter().find_map(|x| { let a = x.as_arr()?; (a[0].as_str()? == n).then_some(&a[1]) })?;
            Some((Rc::from(n.as_str()), decode(prog, t, dom, j.get(n)?)?))
        }).collect::<Option<Vec<_>>>()?))));
    }
    let n = match ty { Type::Named(n) | Type::Refined {base: n, ..} => n, _ => return None };
    if int_bounds(ty).is_some() { return p::integer(j).map(Value::Int); }
    match core_name(ty) {
        Some("Bool") => return j.as_bool().map(Value::Bool), Some("Void") => return Some(Value::Void),
        Some("Float") => return j.get("float")?.as_str()?.parse().ok().map(Value::Float),
        Some("Float32") => return j.get("float")?.as_str()?.parse().ok().map(Value::F32),
        Some("BigInt") => return p::integer(j).map(Value::Int),
        Some("Decimal") => return fortis_runtime::Decimal::from_int(p::integer(j)?).ok().map(Value::Dec),
        Some("Duration") => return Some(Value::Dur(p::integer(j)? as i64)),
        Some("Timestamp") => return Some(Value::Time(p::integer(j)? as i64)),
        Some("Scalar") => return Some(Value::Scalar(Rc::from(char::from_u32(p::integer(j)? as u32)?.to_string()))),
        Some("String") => return j.as_str().map(Value::str),
        Some("Bytes") => { let h = j.get("bytes")?.as_str()?; return Some(Value::Bytes(Rc::new((0..h.len()/2).map(|i| u8::from_str_radix(&h[2*i..2*i+2],16).ok()).collect::<Option<Vec<_>>>()?))); }
        Some(k @ ("List" | "Array" | "Set")) => {
            let vs = j.as_arr()?.iter().map(|v| decode(prog, &n.args[0], child_domain("item")?, v)).collect::<Option<Vec<_>>>()?;
            return Some(match k { "List" => Value::list(vs), "Array" => Value::Array(shared(vs)), _ => { let mut m = OrderedMap::default(); for v in vs {m.insert(freeze(&v).ok()?, v, Value::Void);} Value::Set(shared(m)) } });
        }
        Some("Map" | "OrderedMap") => {
            let mut m = OrderedMap::default();
            for x in j.as_arr()? { let a = x.as_arr()?; let key = decode(prog, &n.args[0], child_domain("key")?, &a[0])?; let value = decode(prog, &n.args[1], child_domain("value")?, &a[1])?; m.insert(freeze(&key).ok()?, key, value); }
            return Some(Value::Map(shared(m)));
        }
        _ => {}
    }
    let def = prog.type_def(&n.name)?;
    let substitutions: BTreeMap<_, _> = def.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
    let fields = |fs: &[(String, Type)], dom: &Json, values: &Json| -> Option<Vec<(Rc<str>, Value)>> {
        let ds = dom.get("fields")?.as_arr()?;
        fs.iter().map(|(name, ty)| {
            let dt = ds.iter().find_map(|x| { let a = x.as_arr()?; (a[0].as_str()? == name).then_some(&a[1]) })?;
            Some((Rc::from(name.as_str()), decode(prog, &substitute(ty, &substitutions), dt, values.get(name)?)?))
        }).collect()
    };
    match &def.kind {
        TypeKind::Newtype {repr} => decode(prog, &substitute(repr, &substitutions), d.get("value")?, j),
        TypeKind::Class {fields: fs} => Some(Value::Obj(shared(Obj::new(Rc::from(n.name.as_str()), fields(&fs.iter().map(|f| (f.name.clone(), f.ty.clone())).collect::<Vec<_>>(), d, j)?)))),
        TypeKind::Enum {variants} => {
            let name = j.get("variant")?.as_str()?;
            let v = variants.iter().find(|v| v.name == name)?;
            let dom = d.get("variants")?.as_arr()?.iter().find_map(|x| {let a = x.as_arr()?; (a[0].as_str()? == name).then_some(&a[1])})?;
            Some(Value::Enum(Rc::new(EnumVal {ty: Rc::from(n.name.as_str()), variant: Rc::from(name), fields: fields(&v.fields, dom, j.get("fields")?)?})))
        }
        _ => None,
    }
}
fn substitute(t: &Type, map: &BTreeMap<String, Type>) -> Type {
    let mut t = t.clone();
    match &mut t {
        Type::TypeParam(n) => return map.get(n).cloned().unwrap_or(t),
        Type::Named(n) | Type::Refined {base: n, ..} => n.args = n.args.iter().map(|a| substitute(a, map)).collect(),
        Type::Optional(i) => **i = substitute(i, map),
        Type::Tuple(ts) => *ts = ts.iter().map(|a| substitute(a, map)).collect(),
        Type::Record(fs) => for (_, t) in fs { *t = substitute(t, map); },
        _ => {}
    }
    t
}

impl<'p> Runner<'p> {
    fn all(mut self) -> Outcome {
        if let Some(path) = self.opts.replay.clone() {
            self.replay(&path);
        } else {
            for t in &self.prog.tests {
                if self.opts.test.as_ref().map_or(false, |x| *x != t.title) {
                    continue;
                }
                let Ok(fi) = self.vm.func_index(&t.function) else { continue };
                if t.kind == "test" {
                    self.table(t, fi);
                } else {
                    self.property(t, fi);
                }
            }
            for (title, reason) in &self.prog.unbuilt_tests {
                self.result(title, "", "error", evidence(&format!("unbuilt: {reason}"), "a built test", 0));
            }
        }
        if self.passed + self.failed == 0 && (self.opts.test.is_some() || self.opts.case.is_some() || self.opts.replay.is_some()) {
            self.result("runner", "selection", "error", evidence("no selected test or valid saved property", "a valid property input", 0));
        }
        Outcome { coverage_calls: crate::coverage::calls(), records: self.records, payload_orders: self.payload_orders, passed: self.passed, failed: self.failed, out: self.vm.out, trace: self.vm.trace }
    }

    fn result(&mut self, test: &str, case: &str, status: &str, evidence: Json) {
        if status == "pass" {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        self.records.push(Json::obj([("kind", Json::str("test-result")), ("test", Json::str(test)), ("case", Json::str(case)), ("status", Json::str(status)), ("evidence", evidence), ("rule", Json::str("LANG-14-02"))]));
    }

    /// One case: the function called with `args` under the case budget; with `cover`, the branches it took.
    fn case(&mut self, fi: usize, args: Args, cover: bool) -> (&'static str, Json, HashSet<(usize, u32)>) {
        self.vm.test_failure_site = None;
        let budget = self.opts.fuel.unwrap_or_else(fortis_runtime::testing::steps::budget);
        self.vm.fuel = Some(budget);
        self.vm.fuel_ended = false;
        self.vm.abandoned = false;
        self.vm.cleanup_left = fortis_runtime::testing::steps::ceiling();
        self.vm.coverage = (cover && self.vm.test_coverage.is_none()).then(HashSet::new);
        if cover {if let Some(c)=&self.vm.test_coverage {c.start_trial();}}
        self.vm.obs.push(None);
        let first = self.vm.reports.len();
        let first_failure = self.vm.failure_lines.len();
        let r = self.vm.call(fi, args, &[]);
        // the steps the ended case's cleanups took: the largest region is reported (X-879)
        fortis_runtime::testing::steps::region(fortis_runtime::testing::steps::ceiling().saturating_sub(self.vm.cleanup_left));
        self.vm.obs.pop();
        // every record the case wrote, in the order it wrote them and before its result, as `fortis test`, `fortisc vm`
        // and native code write them: a log record (13, LANG-13-04), and a reported failure (`report e`, 10.6,
        // LANG-10-06) as the structured record its failure line carries, which is the interpreter's
        let mut failures = self.vm.failure_lines[first_failure.min(self.vm.failure_lines.len())..].iter();
        for rec in self.vm.reports[first.min(self.vm.reports.len())..].iter() {
            match rec.first().filter(|(k, _)| k == "kind").map(|(_, v)| v.as_str()) {
                Some("log") => {
                    let mut fields: Vec<(&str, Json)> = rec.iter().map(|(k, v)| (k.as_str(), Json::str(v))).collect();
                    fields.push(("rule", Json::str("LANG-13-04")));
                    self.records.push(Json::obj(fields));
                }
                Some("runtime-failure") => {
                    if let Some(line) = failures.next() {
                        if let Ok(j) = Json::parse(line) {
                            let declared = rec.iter().find(|(k, _)| k == "payload").map(|(_, v)| v.as_str()).unwrap_or("");
                            self.payload_orders.insert(self.records.len(), payload_order(declared, &j));
                            self.records.push(j);
                        }
                    }
                }
                _ => {}
            }
        }
        self.vm.out.clear();
        self.vm.reports.truncate(first);
        self.vm.failure_lines.truncate(first_failure);
        if self.opts.fuel.is_none() {
            fortis_runtime::testing::steps::spend(budget, self.vm.fuel.unwrap_or(0));
        }
        self.vm.fuel = None;
        self.vm.fuel_ended = false;
        self.vm.abandoned = false;
        let cov = self.vm.coverage.take().unwrap_or_default();
        let (s, mut e) = classify(r);
        if s == "fail" {
            if let (Some((line, col)), Json::Obj(fields)) = (self.vm.test_failure_site.take(), &mut e) {
                fields.insert("line".into(), Json::Int(line as i64));
                fields.insert("column".into(), Json::Int(col as i64));
            }
        }
        (s, e, cov)
    }

    fn table(&mut self, t: &TestDef, fi: usize) {
        let row_param = self.prog.functions[fi].params.last().map(|p| p.name.clone());
        let mut rows: Vec<(String, Args)> = Vec::new();
        if t.cases.is_empty() {
            rows.push((String::new(), vec![]));
        }
        for (name, rec) in &t.cases {
            let mut fr = Frame { locals: vec![], func: fi, consumed: None, lent: std::collections::HashSet::new(), owned: std::collections::HashSet::new(), ret_lent: true, live: Vec::new() };
            let v = self.vm.eval(&mut fr, rec).unwrap_or(Value::Null);
            rows.push((name.clone(), row_param.clone().map(|p| vec![(p, v)]).unwrap_or_default()));
        }
        for (name, args) in rows {
            if self.opts.case.as_ref().map_or(false, |c| *c != name) {
                continue;
            }
            let seed = self.opts.seed.unwrap_or_else(|| fortis_runtime::testing::fnv(&t.title));
            let supplied = match crate::test_capabilities::Supplied::new(&t.capabilities, seed) {
                Ok(s) => s,
                Err(e) => { self.result(&t.title, &name, "error", evidence(&format!("cannot supply test capabilities: {e}"), "a fresh test environment", 0)); continue; }
            };
            let mut bound = supplied.args.clone();
            bound.extend(args);
            let (status, ev, _) = self.case(fi, bound, false);
            self.result(&t.title, &name, status, ev);
            supplied.evidence(self.records.last_mut().unwrap(), status);
        }
    }

    fn protocol_options(&self) -> fortis_runtime::testing::Options {
        fortis_runtime::testing::Options {
            test: self.opts.test.clone(), case: self.opts.case.clone(), seed: self.opts.seed, cases: self.opts.cases,
            shrink_budget: self.opts.shrink_budget, fuzz: self.opts.fuzz.is_some(),
            budget: self.opts.fuzz.as_ref().map_or(10000, |f| f.budget),
            corpus: self.opts.fuzz.as_ref().and_then(|f| f.corpus.clone()), replay: self.opts.replay.clone(),
            command: self.opts.command.clone(), backend: "vm".into(), update_snapshots: self.opts.update_snapshots,
        }
    }
    fn property(&mut self, t: &TestDef, fi: usize) {
        let options = self.protocol_options();
        let records = fortis_runtime::testing::property(&t.title, &t.domain, &options, |input, quiet| {
            let fields = t.domain.get("fields").and_then(Json::as_arr).unwrap();
            let args: Option<Args> = t.generators.iter().zip(fields).map(|((n, ty), field)| {
                Some((n.clone(), decode(self.prog, ty, &field.as_arr()?[1], input.get(n)?)?))
            }).collect();
            let Some(args) = args else { return ("error".into(), evidence("cannot construct checked property input", "a valid input", 0), Default::default()); };
            let first = self.records.len();
            let (status, ev, coverage) = self.case(fi, args, options.fuzz);
            // Trial records are not test outcomes. Only example/table executions publish body records.
            if quiet { self.records.truncate(first); }
            (status.into(), ev, self.vm.test_coverage.as_ref().filter(|_|options.fuzz).map(|c|c.trial_keys()).unwrap_or_else(||coverage.into_iter().map(|(f,b)| format!("{f}/{b}")).collect()))
        });
        for r in records {
            if r.get("kind").and_then(Json::as_str) == Some("test-result") {
                if r.get("status").and_then(Json::as_str) == Some("pass") { self.passed += 1; } else { self.failed += 1; }
            }
            self.records.push(r);
        }
    }
    fn replay(&mut self, path: &Path) {
        let saved = fortis_runtime::testing::read_replay(path);
        let title = saved.as_ref().ok().and_then(|j| j.get("test")).and_then(Json::as_str);
        if let Some(t) = title.and_then(|title| self.prog.tests.iter().find(|t| t.title == title && t.kind == "property" && self.opts.test.as_ref().map_or(true, |selected| selected == title))) {
            if let Ok(fi) = self.vm.func_index(&t.function) { self.property(t, fi); return; }
        }
        self.result("runner", "selection", "error", evidence(fortis_runtime::testing::selection_reason(saved.as_ref().err().map(String::as_str)), "a valid property input", 0));
    }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn missing_replay_has_the_shared_selection_error() {
        let o = Options { replay: Some(std::path::PathBuf::from("/nonexistent-fortis-t1-replay.json")), ..Options::default() };
        let out = run(&Program::default(), "unit.ft", &o);
        assert_eq!((out.passed, out.failed), (0,1));
        assert_eq!(out.records, vec![fortis_runtime::testing::error("runner", "selection", "no selected test or valid saved property")]);
    }
    #[test] fn wire_decoding_uses_fresh_storage() {
        let domain = Json::parse(r#"{"kind":"list","lo":1,"hi":3,"item":{"kind":"int","lo":"1","hi":"100"}}"#).unwrap();
        let ty = fortis_types::types::named_args("List", vec![fortis_types::types::int()]);
        let input = Json::Arr(vec![Json::Int(7)]);
        let a = decode(&Program::default(), &ty, &domain, &input).unwrap();
        let b = decode(&Program::default(), &ty, &domain, &input).unwrap();
        if let Value::List(xs) = a {xs.borrow_mut().clear();} else {panic!();}
        assert_eq!(crate::value::display(&b), "[7]");
    }
    #[test] fn typed_domain_retains_numeric_representation() {
        let d = Json::parse(r#"{"kind":"int","representation":"Duration","lo":"-1000","hi":"1000"}"#).unwrap();
        assert!(matches!(decode(&Program::default(), &fortis_types::types::named("Duration"), &d, &Json::Int(42)), Some(Value::Dur(42))));
    }
    #[test] fn evidence_identifies_the_expectation_site() {
        let (s,e) = classify(Err(Exit::Halt(Halt::Dynamic("expect:12:actual=3 expected=== 4".into()))));
        assert_eq!(s, "fail"); assert_eq!(e.get("line"), Some(&Json::Int(12)));
    }
    #[test] fn a_reported_payload_reads_in_declaration_order() {
        let rec = Json::parse(r#"{"payload": {"high": "10", "low": "0", "value": "11"}}"#).unwrap();
        assert_eq!(payload_order("value=11,low=0,high=10", &rec), vec!["value", "low", "high"]);
        // a value holding `,` and `=` does not reorder the keys; a key the field lacks follows, sorted
        let rec = Json::parse(r#"{"payload": {"a": "x,low=1", "low": "2", "z": "3"}}"#).unwrap();
        assert_eq!(payload_order("low=2,a=x,low=1", &rec), vec!["low", "a", "z"]);
        assert!(payload_order("", &Json::parse("{}").unwrap()).is_empty());
    }
}
