//! Source coverage for test runs (Programme 8.1; X-819, X-820).
use fortis_diag::Json;
use fortis_mir::Program;
use fortis_syntax::view::N;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

pub type Site = (u32, u32, u8);
pub fn kind(k: u8) -> &'static str {
    ["if", "match", "coalesce", "or-fail", "or-recover", "catch"][k as usize]
}
thread_local! { static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
pub fn reset_calls() {
    CALLS.with(|c| c.set(0));
}
pub fn calls() -> usize {
    CALLS.with(|c| c.get())
}
fn counted() {
    CALLS.with(|c| c.set(c.get() + 1));
}

#[derive(Clone, Debug, Default)]
pub struct Coverage {
    data: Arc<Mutex<Data>>,
}
#[derive(Debug, Default)]
struct Data {
    modules: BTreeMap<String, Module>,
    trial: std::collections::BTreeSet<String>,
}
#[derive(Clone, Debug, Default)]
struct Module {
    label: String,
    file: String,
    source_file: String,
    lines: BTreeMap<u32, bool>,
    points: std::collections::BTreeSet<(u32, u32)>,
    branches: BTreeMap<(u32, u32, u8, u32), bool>,
    failures: BTreeMap<(String, String), bool>,
    failure_sites: BTreeMap<(u32, u32, String), (String, String)>,
    /// an elaborated module's source line for each line of its text, and the lines past which the text is generated
    /// (fortis-di `origins`, `source_lines`): its report names the source's lines only (D-3016)
    origins: Vec<u32>,
    source_lines: u32,
}

impl Module {
    /// A site's line at the source's, or None for a line in code a kit generated (D-3016); interpreter/coverage.py
    /// through conformance/tools/elaboration.py's `coverage_lines`.
    fn source_line(&self, line: u32) -> Option<u32> {
        if self.origins.is_empty() {
            return Some(line);
        }
        if self.source_lines > 0 && line > self.source_lines {
            return None;
        }
        Some(line.checked_sub(1).and_then(|i| self.origins.get(i as usize)).copied().unwrap_or(line))
    }
    /// The module's line sites at the source's lines: two that land on one line are one, hit when either is.
    fn source_lines_hit(&self) -> BTreeMap<u32, bool> {
        let mut out = BTreeMap::new();
        for (l, h) in &self.lines {
            if let Some(l) = self.source_line(*l) {
                *out.entry(l).or_default() |= *h;
            }
        }
        out
    }
    /// The module's branch sites at the source's lines, likewise.
    fn source_branches(&self) -> BTreeMap<(u32, u32, u8, u32), bool> {
        let mut out = BTreeMap::new();
        for ((l, c, k, o), h) in &self.branches {
            if let Some(l) = self.source_line(*l) {
                *out.entry((l, *c, *k, *o)).or_default() |= *h;
            }
        }
        out
    }
}
fn rules() -> &'static Json {
    static RULES: OnceLock<Json> = OnceLock::new();
    RULES.get_or_init(|| Json::parse(include_str!("../../../../reference/coverage.json")).unwrap())
}
fn rule(key: &str, name: &str) -> bool {
    rules()
        .get(key)
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .any(|x| x.as_str() == Some(name))
}
fn pos(n: N<'_>) -> (u32, u32) {
    n.first_token()
        .map(|t| (t.line as u32, t.col as u32))
        .unwrap_or_default()
}
fn arr(xs: impl IntoIterator<Item = Json>) -> Json {
    Json::Arr(xs.into_iter().collect())
}
fn integer(n: usize) -> Json {
    Json::Int(n as i64)
}
fn counts(hit: usize, total: usize) -> Json {
    Json::obj([("hit", integer(hit)), ("total", integer(total))])
}

/// Resolve package roots and pinned versions through the package loader's visibility table.
pub fn module_imports(
    ps: &fortis_names::resolve::PackageSet,
    pkg: usize,
) -> BTreeMap<String, String> {
    let mut imports = BTreeMap::new();
    for (_, index) in ps.visible_packages(pkg) {
        let p = &ps.packages[index].1;
        let versioned = ps.packages.iter().filter(|(_, q)| q.name == p.name).count() > 1;
        for module in p.modules.keys() {
            let written = format!("{}.{}", p.name, module);
            let target = if versioned {
                format!("{written}@{}", p.version)
            } else {
                written.clone()
            };
            imports.insert(written, target.clone());
            if p.root.as_deref() == Some(module.as_str()) {
                imports.insert(p.name.clone(), target);
            }
        }
    }
    imports
}

impl Coverage {
    pub fn add_source(
        &mut self,
        module: &str,
        label: &str,
        file: &str,
        source: &str,
        prog: &Program,
    ) -> Result<(), String> {
        self.add_source_with_imports(module, label, file, source, prog, &BTreeMap::new())
    }

    pub fn add_source_with_imports(
        &mut self,
        module: &str,
        label: &str,
        file: &str,
        source: &str,
        prog: &Program,
        imports: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        counted();
        let parsed =
            fortis_syntax::parse_module(source).map_err(|e| format!("coverage source: {e:?}"))?;
        let root = N::new(&parsed.root, &parsed.toks);
        let mut m = Module {
            label: label.into(),
            file: file.into(),
            source_file: file.into(),
            origins: prog.origins.get(module).cloned().unwrap_or_default(),
            ..Default::default()
        };
        let mut scope = BTreeMap::<String, (String, String)>::new();
        for t in &prog.types {
            if t.module == module {
                scope.insert(
                    t.name.split('@').next().unwrap().into(),
                    (t.module.clone(), t.name.clone()),
                );
            }
        }
        for imp in fortis_syntax::view::imports(root) {
            let target = imp.path.join(".");
            let target = imports.get(&target).unwrap_or(&target);
            let alias = imp
                .alias
                .as_deref()
                .unwrap_or_else(|| imp.path.last().unwrap());
            for t in &prog.types {
                if &t.module != target {
                    continue;
                }
                let name = t.name.split('@').next().unwrap();
                if imp
                    .members
                    .as_ref()
                    .is_some_and(|xs| xs.iter().any(|x| x == name))
                {
                    scope.insert(name.into(), (target.clone(), t.name.clone()));
                }
                if imp.members.is_none() {
                    scope.insert(format!("{alias}.{name}"), (target.clone(), t.name.clone()));
                }
            }
        }
        fn branch(m: &mut Module, p: (u32, u32), kind: u8, outcome: u32) {
            m.branches.entry((p.0, p.1, kind, outcome)).or_insert(false);
        }
        fn scan(
            n: N<'_>,
            active: bool,
            owner: &str,
            m: &mut Module,
            scope: &BTreeMap<String, (String, String)>,
            prog: &Program,
        ) {
            if rule("excluded", n.name()) {
                return;
            }
            let own;
            let owner = if matches!(n.name(), "classDecl" | "enumDecl" | "mixinDecl") {
                own = n
                    .direct_tokens()
                    .iter()
                    .find(|t| t.kind == fortis_syntax::lexer::Kind::Upper)
                    .map(|t| t.text.clone())
                    .unwrap_or_default();
                &own
            } else {
                owner
            };
            if matches!(n.name(), "funcHead" | "methodHead") {
                if let Some(clause) = n.find("failureClause") {
                    let ts = n.direct_tokens();
                    let name = if let Some(member) = n.find("memberName") {
                        member.first_token().unwrap().text.clone()
                    } else {
                        let at = ts.iter().position(|t| t.text == "func").unwrap();
                        ts[at + 1].text.clone()
                    };
                    let label = if owner.is_empty() {
                        name
                    } else {
                        format!("{owner}.{name}")
                    };
                    for ty in clause.child_nodes("typeRef") {
                        let display = ty
                            .tokens()
                            .iter()
                            .map(|t| t.text.as_str())
                            .collect::<String>();
                        let identity = scope
                            .get(&display)
                            .map(|(_, id)| id.clone())
                            .unwrap_or_else(|| display.clone());
                        let identity = if prog.failure_identity(&identity).is_empty() {
                            match prog.type_def(&identity).map(|t| &t.kind) {
                                Some(fortis_mir::TypeKind::Error { code, .. }) => code.clone(),
                                _ => identity,
                            }
                        } else {
                            identity
                        };
                        let key = (label.clone(), display);
                        m.failure_sites
                            .insert((pos(n).0, pos(n).1, identity), key.clone());
                        m.failures.insert(key, false);
                    }
                }
            }
            let active = active || rule("roots", n.name());
            if active && rule("lines", n.name()) {
                m.lines.entry(pos(n).0).or_insert(false);
                m.points.insert(pos(n));
            }
            let kids = n.kids();
            if active {
                match n.name() {
                    "ifStmt" | "ifExpr" => {
                        for (i, k) in kids.iter().enumerate() {
                            if k.text_is("if") {
                                let p = pos(kids[i + 1].node().unwrap());
                                branch(m, p, 0, 0);
                                branch(m, p, 0, 1);
                            }
                        }
                    }
                    "coalesceExpr" | "outcomeExpr" if kids.len() > 1 => {
                        let k = if n.name() == "coalesceExpr" {
                            2
                        } else if kids[1].text_is("catch") {
                            5
                        } else if kids[2].text_is("fail") {
                            3
                        } else {
                            4
                        };
                        let t = kids[1].tok().unwrap();
                        let p = (t.line as u32, t.col as u32);
                        branch(m, p, k, 0);
                        branch(m, p, k, 1);
                    }
                    "matchArm" => {
                        branch(m, pos(n), 1, 0);
                        if kids.iter().any(|k| k.text_is("when")) {
                            branch(m, pos(n), 1, 1);
                        }
                    }
                    _ => {}
                }
            }
            for c in kids {
                if let Some(c) = c.node() {
                    scan(c, active, owner, m, scope, prog);
                } else if active {
                    if let Some(t) = c
                        .tok()
                        .filter(|t| t.kind == fortis_syntax::lexer::Kind::Str)
                    {
                        for (k, src) in fortis_types::typer::expr::hole_sources(t)
                            .iter()
                            .enumerate()
                        {
                            if let Some(p) = fortis_types::typer::expr::hole_tree_at(t, k, src) {
                                scan(N::new(&p.root, &p.toks), true, owner, m, scope, prog);
                            }
                        }
                    }
                }
            }
        }
        scan(root, false, "", &mut m, &scope, prog);
        self.data.lock().unwrap().modules.insert(module.into(), m);
        Ok(())
    }
    pub fn points(&self, points: &[fortis_mir::SourcePoint]) {
        counted();
        let mut data = self.data.lock().unwrap();
        let mut keys = vec![];
        for p in points {
            if let Some(m) = data.modules.get_mut(p.module.as_ref()) {
                if m.points.contains(&(p.line, p.column)) {
                    m.lines.insert(p.line, true);
                    keys.push(format!("l:{}:{}", m.label, p.line));
                }
            }
        }
        data.trial.extend(keys);
    }
    pub fn branch(&self, module: &str, site: Site, outcome: u32) {
        counted();
        let mut data = self.data.lock().unwrap();
        let key = data.modules.get_mut(module).and_then(|m| {
            m.branches
                .get_mut(&(site.0, site.1, site.2, outcome))
                .map(|h| {
                    *h = true;
                    format!(
                        "b:{}:{}:{}:{}:{outcome}",
                        m.label,
                        site.0,
                        site.1,
                        kind(site.2)
                    )
                })
        });
        if let Some(k) = key {
            data.trial.insert(k);
        }
    }
    pub fn failure(&self, points: &[fortis_mir::SourcePoint], identity: &str) {
        counted();
        let mut data = self.data.lock().unwrap();
        for p in points {
            let key = data.modules.get_mut(p.module.as_ref()).and_then(|m| {
                let key = m
                    .failure_sites
                    .get(&(p.line, p.column, identity.into()))?
                    .clone();
                m.failures.insert(key.clone(), true);
                Some(format!("f:{}:{}:{}", m.label, key.0, key.1))
            });
            if let Some(k) = key {
                data.trial.insert(k);
            }
        }
    }
    pub fn start_trial(&self) {
        self.data.lock().unwrap().trial.clear();
    }
    pub fn trial_keys(&self) -> std::collections::BTreeSet<String> {
        self.data.lock().unwrap().trial.clone()
    }
    pub fn source_file(&self, module: &str, path: &str) {
        if let Some(m) = self.data.lock().unwrap().modules.get_mut(module) {
            m.source_file = path.into();
        }
    }
    /// An elaborated module's last line of source (fortis-di `source_lines`): its lines past it are generated, and its
    /// report leaves them out (D-3016).
    pub fn source_lines(&self, module: &str, lines: usize) {
        if let Some(m) = self.data.lock().unwrap().modules.get_mut(module) {
            m.source_lines = lines as u32;
        }
    }
    pub fn merge(&self, other: &Self) {
        if Arc::ptr_eq(&self.data, &other.data) {
            return;
        }
        let rows: Vec<_> = other
            .data
            .lock()
            .unwrap()
            .modules
            .values()
            .cloned()
            .collect();
        let mut data = self.data.lock().unwrap();
        for row in rows {
            let key = format!("{}\0{}", row.label, row.source_file);
            if let Some(m) = data.modules.get_mut(&key) {
                for (k, h) in row.lines {
                    *m.lines.entry(k).or_default() |= h;
                }
                for (k, h) in row.branches {
                    *m.branches.entry(k).or_default() |= h;
                }
                for (k, h) in row.failures {
                    *m.failures.entry(k).or_default() |= h;
                }
            } else {
                data.modules.insert(key, row);
            }
        }
    }
    pub fn records(&self) -> Vec<Json> {
        let data = self.data.lock().unwrap();
        let mut out = vec![];
        let mut totals = [(0, 0); 3];
        let mut modules: Vec<_> = data.modules.values().collect();
        modules.sort_by_key(|m| &m.label);
        for m in modules {
            let (lines, branches) = (m.source_lines_hit(), m.source_branches());
            let cs = [
                (lines.values().filter(|h| **h).count(), lines.len()),
                (
                    branches.values().filter(|h| **h).count(),
                    branches.len(),
                ),
                (
                    m.failures.values().filter(|h| **h).count(),
                    m.failures.len(),
                ),
            ];
            for i in 0..3 {
                totals[i].0 += cs[i].0;
                totals[i].1 += cs[i].1;
            }
            out.push(Json::obj([
                ("kind", Json::str("coverage")),
                ("module", Json::str(&m.label)),
                ("file", Json::str(&m.file)),
                ("rule", Json::str("PROG-TST-01")),
                ("lines", counts(cs[0].0, cs[0].1)),
                ("branches", counts(cs[1].0, cs[1].1)),
                ("failures", counts(cs[2].0, cs[2].1)),
                (
                    "line_hits",
                    arr(lines.iter().map(|(n, h)| {
                        Json::obj([("line", integer(*n as usize)), ("hit", Json::Bool(*h))])
                    })),
                ),
                (
                    "branch_hits",
                    arr(branches.iter().map(|((l, c, k, o), h)| {
                        Json::obj([
                            ("line", integer(*l as usize)),
                            ("column", integer(*c as usize)),
                            ("kind", Json::str(kind(*k))),
                            ("outcome", integer(*o as usize)),
                            ("hit", Json::Bool(*h)),
                        ])
                    })),
                ),
                (
                    "failure_hits",
                    arr(m.failures.iter().map(|((f, e), h)| {
                        Json::obj([
                            ("function", Json::str(f)),
                            ("failure", Json::str(e)),
                            ("hit", Json::Bool(*h)),
                        ])
                    })),
                ),
            ]));
        }
        out.push(Json::obj([
            ("kind", Json::str("coverage")),
            ("module", Json::str("total")),
            ("file", Json::str("")),
            ("rule", Json::str("PROG-TST-01")),
            ("lines", counts(totals[0].0, totals[0].1)),
            ("branches", counts(totals[1].0, totals[1].1)),
            ("failures", counts(totals[2].0, totals[2].1)),
            ("line_hits", arr([])),
            ("branch_hits", arr([])),
            ("failure_hits", arr([])),
        ]));
        out
    }
    pub fn lcov(&self) -> String {
        let data = self.data.lock().unwrap();
        let mut out = String::new();
        let mut modules: Vec<_> = data.modules.values().collect();
        modules.sort_by_key(|m| &m.label);
        for m in modules {
            out += &format!("TN:\nSF:{}\n", m.source_file);
            let (lines, branches) = (m.source_lines_hit(), m.source_branches());
            for (n, h) in &lines {
                out += &format!("DA:{n},{}\n", *h as u8);
            }
            let mut sites = BTreeMap::new();
            for ((l, c, k, o), h) in &branches {
                let next = sites.len();
                let block = sites.entry((l, c, k)).or_insert(next);
                out += &format!("BRDA:{l},{block},{o},{}\n", *h as u8);
            }
            out += &format!(
                "LF:{}\nLH:{}\nBRF:{}\nBRH:{}\nend_of_record\n",
                lines.len(),
                lines.values().filter(|h| **h).count(),
                branches.len(),
                branches.values().filter(|h| **h).count()
            );
        }
        out
    }
}

pub fn render(r: &Json) -> String {
    let count = |key: &str, field: &str| r.get(key).unwrap().get(field).unwrap().as_i64().unwrap();
    let (hit, total) = (count("lines", "hit"), count("lines", "total"));
    let percent = if total == 0 {
        100
    } else {
        (hit * 100 + total / 2) / total
    };
    let mut out = format!(
        "{:<20} lines {hit}/{total}  {percent}%   branches {}/{}   failures {}/{}",
        r.get("module").unwrap().as_str().unwrap(),
        count("branches", "hit"),
        count("branches", "total"),
        count("failures", "hit"),
        count("failures", "total")
    );
    let missing: Vec<_> = r
        .get("line_hits")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .filter(|x| x.get("hit") == Some(&Json::Bool(false)))
        .map(|x| {
            format!(
                "{}:{}",
                r.get("file").unwrap().as_str().unwrap(),
                x.get("line").unwrap().as_i64().unwrap()
            )
        })
        .collect();
    if !missing.is_empty() {
        out += &format!("\n  uncovered: {}", missing.join(", "));
    }
    let missing: Vec<_> = r
        .get("failure_hits")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .filter(|x| x.get("hit") == Some(&Json::Bool(false)))
        .map(|x| {
            format!(
                "{} fails {}",
                x.get("function").unwrap().as_str().unwrap(),
                x.get("failure").unwrap().as_str().unwrap()
            )
        })
        .collect();
    if !missing.is_empty() {
        out += &format!("\n  never failed: {}", missing.join(", "));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub enabled: bool,
    /// A decimal percentage as an exact fraction, so rounding never changes an exit.
    pub minimum: Option<(u128, u128)>,
    pub output: Option<String>,
}
impl Options {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut o = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--coverage" => o.enabled = true,
                "--coverage-out" => {
                    o.enabled = true;
                    o.output = Some(it.next().ok_or("--coverage-out requires a value")?.clone());
                }
                "--coverage-min" => {
                    o.enabled = true;
                    let raw = it.next().ok_or("--coverage-min requires a value")?;
                    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
                    if whole.is_empty()
                        || !whole
                            .bytes()
                            .chain(fraction.bytes())
                            .all(|c| c.is_ascii_digit())
                        || fraction.len() > 18
                    {
                        return Err(
                            "invalid --coverage-min: use 0 to 100 with at most 18 decimal places"
                                .into(),
                        );
                    }
                    let scale = 10u128.pow(fraction.len() as u32);
                    let n = whole
                        .parse::<u128>()
                        .ok()
                        .and_then(|n| n.checked_mul(scale))
                        .and_then(|n| {
                            n.checked_add(if fraction.is_empty() {
                                0
                            } else {
                                fraction.parse::<u128>().ok()?
                            })
                        })
                        .ok_or("invalid --coverage-min")?;
                    if n > 100 * scale {
                        return Err("invalid --coverage-min: use 0 to 100".into());
                    }
                    o.minimum = Some((n, scale));
                }
                _ => {}
            }
        }
        Ok(o)
    }
    pub fn below(&self, hit: u64, total: u64) -> bool {
        self.minimum
            .is_some_and(|(n, d)| total != 0 && u128::from(hit) * 100 * d < n * u128::from(total))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn merging_is_idempotent_and_commutative() {
        use super::*;
        let one = |line: u32, hit: bool| {
            let c = Coverage::default();
            c.data.lock().unwrap().modules.insert(
                "unit".into(),
                Module {
                    label: "unit".into(),
                    file: "unit.ft".into(),
                    source_file: "unit.ft".into(),
                    lines: BTreeMap::from([(line, hit)]),
                    ..Default::default()
                },
            );
            c
        };
        fortis_testkit::forall(
            |r| (r.between(1, 100) as u32, r.between(1, 100) as u32),
            200,
            Some(819),
            |(a, b)| {
                let x = one(*a, true);
                let y = one(*b, false);
                let left = Coverage::default();
                left.merge(&x);
                left.merge(&y);
                left.merge(&x);
                left.merge(&left);
                let right = Coverage::default();
                right.merge(&y);
                right.merge(&x);
                assert_eq!(left.records(), right.records());
            },
        );
    }
    use super::*;
    #[test]
    fn exact_threshold_and_invalid_flags() {
        let parse =
            |xs: &[&str]| Options::parse(&xs.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        for xs in [
            vec!["--coverage-min", "-1"],
            vec!["--coverage-min", "101"],
            vec!["--coverage-min", "nan"],
            vec!["--coverage-min"],
            vec!["--coverage-out"],
        ] {
            assert!(parse(&xs).is_err());
        }
        let o = parse(&["--coverage-min", "90"]).unwrap();
        assert!(!o.below(9, 10));
        assert!(o.below(899, 1000));
        assert!(!o.below(0, 0));
        assert!(!parse(&["--coverage-min", "89.9"]).unwrap().below(899, 1000));
        for xs in [
            vec!["--coverage"],
            vec!["--coverage-out", "cover.lcov"],
            vec!["--coverage-min", "90"],
        ] {
            assert!(parse(&xs).unwrap().enabled);
        }
    }
}
