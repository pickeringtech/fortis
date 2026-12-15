//! The part, written from its facts (the design's 3.3; X-1416): the preamble and summary, Commands, then one table per
//! subject, each only when the package has what it describes, and More. Nothing is padded to a width or wrapped by
//! one, and no order depends on the package's name, so the part of a package named N is the part of one named
//! `starter` with every `starter` replaced by N (3.5). Text from the code's documentation appears only in table cells
//! and on the `> ` line of the purpose, cut and escaped (3.10).

use crate::caps::{self, cell, CEILING};
use crate::facts::{Facts, Form, Module, Scheme};
use crate::markers::{BEGIN, END};

/// The sections, in the order the part writes them.
pub const SECTIONS: [&str; 10] = ["summary", "commands", "routes", "boundaries", "jobs", "errors", "modules", "architecture", "metrics", "rules"];

const PREAMBLE: &str = "## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*";

/// The option a command that reads one head takes to name this part's head: ` --application NAME` when the package
/// declares several `application` heads, else nothing.
fn application(f: &Facts) -> String {
    match (&f.form, f.others.is_empty()) {
        (Form::Service { application, .. }, false) => format!(" --application {application}"),
        _ => String::new(),
    }
}

/// A table of a section: its rows, and the most it shows in the part.
struct Table {
    header: String,
    rows: Vec<String>,
    cap: usize,
}

/// A section of the part: the text before its table, the table, and the text after it.
struct Section {
    name: &'static str,
    lead: String,
    table: Option<Table>,
    tail: String,
}

impl Section {
    fn fixed(name: &'static str, text: String) -> Section {
        Section { name, lead: text, table: None, tail: String::new() }
    }

    /// The section with `shown` of its table's rows (all of them when None).
    fn text(&self, shown: Option<usize>) -> String {
        let mut out = self.lead.clone();
        if let Some(t) = &self.table {
            let n = shown.unwrap_or(t.rows.len()).min(t.rows.len());
            if n > 0 {
                out.push_str("\n\n");
                // a list of lines (the ports) has no header row
                let mut lines: Vec<&str> = if t.header.is_empty() { Vec::new() } else { vec![t.header.as_str()] };
                lines.extend(t.rows[..n].iter().map(String::as_str));
                out.push_str(&lines.join("\n"));
            }
            if n < t.rows.len() {
                out.push_str("\n\n");
                out.push_str(&caps::more_line(t.rows.len() - n, self.name));
            }
        }
        if !self.tail.is_empty() {
            out.push_str("\n\n");
            out.push_str(&self.tail);
        }
        out
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn code(s: &str) -> String {
    format!("`{s}`")
}

fn codes(items: &[String]) -> Vec<String> {
    items.iter().map(|s| code(s)).collect()
}

/// An authority in plain words, for a program's first line.
fn plain(authority: &str) -> String {
    match authority {
        "Console" => "the console".into(),
        "FileSystem" => "the file system".into(),
        "Network" => "the network".into(),
        "Clock" => "the clock".into(),
        "Random" => "randomness".into(),
        "Environment" => "the environment".into(),
        "Process" => "processes".into(),
        "Supervisor" => "the supervisor".into(),
        "SecretAccess" => "secrets".into(),
        "RawSql" => "raw SQL".into(),
        other => code(other),
    }
}

/// Each authority once, in the order first given.
fn distinct<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// What a module's declarations take and hold, as the Modules table's cell writes it: `` `main`: Console,
/// FileSystem; other functions take Database; `Store` holds Database ``, or `none`.
pub fn authority_cell(m: &Module) -> String {
    let mut parts = Vec::new();
    if !m.main.is_empty() {
        parts.push(format!("`main`: {}", m.main.join(", ")));
    }
    if !m.takes.is_empty() {
        let who = if m.main.is_empty() { "functions take" } else { "other functions take" };
        parts.push(format!("{who} {}", m.takes.join(", ")));
    }
    for (name, held) in &m.holds {
        parts.push(format!("`{name}` holds {}", held.join(", ")));
    }
    if parts.is_empty() { "none".into() } else { parts.join("; ") }
}

/// What one module takes and holds, for the summary: `takes Console and FileSystem`, `holds Database`.
fn module_authority(m: &Module) -> String {
    let takes = distinct(m.main.iter().chain(&m.takes));
    let holds = distinct(m.holds.iter().flat_map(|(_, h)| h));
    match (takes.is_empty(), holds.is_empty()) {
        (false, true) => format!("takes {}", and(&takes)),
        (true, false) => format!("holds {}", and(&holds)),
        _ => format!("takes {} and holds {}", and(&takes), and(&holds)),
    }
}

fn first_line(f: &Facts) -> String {
    let exports = if f.exports.is_empty() { String::new() } else { format!("; it exports {}", and(&codes(&f.exports))) };
    let lead = format!("**{}**, edition {}", f.name, f.edition);
    match &f.form {
        Form::Program => {
            let mut words: Vec<String> = f.main_takes.iter().map(|a| plain(a)).collect();
            if f.main_args {
                words.push("the command line".into());
            }
            let takes = if words.is_empty() { "nothing".to_string() } else { and(&words) };
            let entry = f.entry.clone().unwrap_or_default();
            format!("{lead}: a program{exports}. Its entry is `main` in `{entry}`, which takes {takes}.")
        }
        Form::Service { application, module, page } => {
            format!("{lead}: a web {}, the application `{application}` in `{module}`{exports}.", if *page { "app" } else { "service" })
        }
        Form::Library => format!("{lead}: a library{exports}."),
    }
}

fn authority_line(f: &Facts) -> String {
    match &f.form {
        Form::Service { .. } => {
            let main = if f.main_takes.is_empty() { "`main` takes no authority.".to_string() } else { format!("`main` takes {}.", and(&f.main_takes)) };
            // only a route or job that is a method of the state's type reaches what the state holds (the typed IR's
            // `on_state`); a free function reaches no state
            let on_state = f.routes.iter().filter(|r| r.on_state).count() + f.jobs.iter().filter(|j| j.on_state).count();
            let all = f.routes.len() + f.jobs.len();
            let what = if f.jobs.is_empty() { "routes" } else { "routes and jobs" };
            let who = if on_state == all { format!("The {what}") } else { format!("The {what} that are methods of the state") };
            let rest = if on_state == all { String::new() } else { format!(" The other {what} are free functions: they reach no state.") };
            let state = match &f.state {
                None => format!("The {what} reach no state: the head names none."),
                Some((name, _)) if on_state == 0 => format!("No route or job is a method of the state `{name}`: none reaches it."),
                Some((name, held)) if held.is_empty() => format!("{who} reach only what the state `{name}` holds: no authority.{rest}"),
                Some((name, held)) => {
                    // in code point order: the order of the state's fields is no fact an agent needs
                    let mut names = distinct(held.iter().map(|h| &h.name));
                    names.sort();
                    let parts: Vec<String> = names
                        .iter()
                        .map(|n| {
                            let mut via: Vec<String> = held.iter().filter(|h| &h.name == n).filter_map(|h| h.via.as_ref()).map(|v| format!("`self.{v}`")).collect();
                            via.sort();
                            via.dedup();
                            if via.is_empty() { n.clone() } else { format!("{n} ({})", via.join(", ")) }
                        })
                        .collect();
                    format!("{who} reach what the state `{name}` holds: {}.{rest}", parts.join(", "))
                }
            };
            format!("{main} {state}")
        }
        _ => {
            let unread: Vec<String> = f.modules.iter().filter(|m| m.extends && !m.authority()).map(|m| code(&m.name)).collect();
            if !unread.is_empty() {
                // what an `extend` block's methods take no card states (D-2842): say so, never `none`
                let with: Vec<&Module> = f.modules.iter().filter(|m| m.authority()).collect();
                let known = with.iter().map(|m| format!("`{}` {}", m.name, module_authority(m))).collect::<Vec<_>>().join("; ");
                let known = if known.is_empty() { String::new() } else { format!("{known}. ") };
                return format!("{known}What the `extend` blocks of {} take is not stated: no card describes their methods.", and(&unread));
            }
            let with: Vec<&Module> = f.modules.iter().filter(|m| m.authority()).collect();
            let others = f.modules.len() - with.len();
            let rest = match others {
                0 => String::new(),
                1 => " The other module takes none.".to_string(),
                n => format!(" The other {n} modules take none."),
            };
            match with.as_slice() {
                [] => "no module takes or holds any.".to_string(),
                [one] => {
                    let what = module_authority(one);
                    let (verb, list) = what.split_once(' ').unwrap_or((&what, ""));
                    if what.contains(" and holds ") {
                        format!("only `{}` {what}.{rest}", one.name)
                    } else {
                        format!("only `{}` {verb} any: {list}.{rest}", one.name)
                    }
                }
                many => format!("{}.{rest}", many.iter().map(|m| format!("`{}` {}", m.name, module_authority(m))).collect::<Vec<_>>().join("; ")),
            }
        }
    }
}

fn callers_line(f: &Facts) -> Option<String> {
    let caller = f.caller.as_ref()?;
    // the security schemes `fortis openapi` lists, from the same reading of what `main` builds
    let ways: Vec<String> = f
        .schemes
        .iter()
        .map(|s| match s {
            Scheme::Bearer { jwt: true } => "with a JWT bearer token".to_string(),
            Scheme::Bearer { jwt: false } => "with a bearer token".to_string(),
            Scheme::ApiKey(h) => format!("with an API key in the header `{}`", caps::escape(h)),
            Scheme::Session => "signed in with a session cookie".to_string(),
        })
        .collect();
    let how = if ways.is_empty() { String::new() } else { format!(", {}", ways.join(", or ")) };
    Some(format!("- **Callers:** `{caller}` (the head's `caller:`){how}."))
}

fn operations_phrase(f: &Facts) -> String {
    if f.operations.is_empty() {
        return String::new();
    }
    let all = ["/health", "/ready", "/metrics"].iter().all(|p| f.operations.iter().any(|o| o == p));
    let paths = and(&codes(&f.operations));
    if all && f.operations.len() == 3 { format!("; `operations` adds {paths}") } else { format!("; the kit's routes add {paths}") }
}

fn routes_line(f: &Facts) -> Option<String> {
    if !matches!(f.form, Form::Service { .. }) {
        return None;
    }
    let n = f.routes.len();
    let with = f.routes.iter().filter(|r| r.needs_caller()).count();
    let rule = if f.routes.iter().any(|r| !r.scopes.is_empty()) { "`auth:` or `scopes:`" } else { "`auth:`" };
    let count = match (n, with) {
        (0, _) => "none of its own".to_string(),
        (_, 0) => format!("{n}, none with {rule}"),
        (n, w) if n == w => format!("{n}, all with {rule}"),
        (n, w) => format!("{n}, {w} with {rule}"),
    };
    let mut line = format!("- **Routes:** {count}{}.", operations_phrase(f));
    if !f.jobs.is_empty() {
        let schedules = f.jobs.iter().filter(|j| j.payload.is_none()).count();
        let jobs = f.jobs.len() - schedules;
        let word = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let what = match (jobs, schedules) {
            (j, 0) => word(j, "job", "jobs"),
            (0, s) => word(s, "schedule", "schedules"),
            (j, s) => format!("{} and {}", word(j, "job", "jobs"), word(s, "schedule", "schedules")),
        };
        line.push_str(&format!(" **Jobs:** {what}."));
    }
    Some(line)
}

fn errors_line(f: &Facts) -> String {
    let n = f.errors.len();
    if n == 0 {
        return "- **Errors:** none: no module exports an error.".into();
    }
    let mut in_errors: Vec<String> = Vec::new();
    for e in f.errors.iter().filter(|e| e.in_errors) {
        if !in_errors.contains(&e.file) {
            in_errors.push(e.file.clone());
        }
    }
    let elsewhere = f.errors.iter().filter(|e| !e.in_errors).count();
    let mut other_files: Vec<String> = Vec::new();
    for e in f.errors.iter().filter(|e| !e.in_errors) {
        if !other_files.contains(&e.file) {
            other_files.push(e.file.clone());
        }
    }
    let place = match (in_errors.is_empty(), elsewhere) {
        (false, 0) => format!("in {}", and(&codes(&in_errors))),
        (false, m) => format!("in {}, and {m} in other modules", and(&codes(&in_errors))),
        (true, _) if other_files.len() <= 3 => format!("in {}", and(&codes(&other_files))),
        (true, _) => format!("in {} modules", other_files.len()),
    };
    format!("- **Errors:** {n}, {place}.")
}

fn summary(f: &Facts) -> Section {
    // the commands the preamble names take the head's name when the package declares several
    let a = application(f);
    let preamble = PREAMBLE.replace("`fortis agents --check .`", &format!("`fortis agents --check .{a}`")).replace("`fortis agents .`", &format!("`fortis agents .{a}`"));
    let mut out = format!("{preamble}\n\n{}\n\n", first_line(f));
    let purpose = match &f.purpose {
        Some(p) => caps::cut(&caps::one_line(p), caps::PURPOSE),
        None => format!("(no documentation: {} has no // run at its top)", f.purpose_file),
    };
    out.push_str(&format!("> {purpose}\n\n"));
    let mut list = vec![format!("- **Authority:** {}", authority_line(f))];
    if !f.others.is_empty() {
        let others: Vec<String> = f.others.iter().map(|(name, module)| format!("`{name}` in `{module}`")).collect();
        list.push(format!("- **Applications:** this part describes one head; the package also declares {}: `fortis agents . --application NAME` prints the part of each.", and(&others)));
    }
    list.extend(callers_line(f));
    list.extend(routes_line(f));
    list.push(errors_line(f));
    if let Some(a) = &f.architecture {
        list.push(format!("- **Architecture:** {}, checked.", a.style));
    }
    let deps = if f.dependencies.is_empty() {
        "none beyond `fortis`".to_string()
    } else {
        f.dependencies.iter().map(|(n, v)| format!("`{n}` {v}")).collect::<Vec<_>>().join(", ")
    };
    list.push(format!("- **Modules:** {}. **Dependencies:** {deps}.", f.modules.len()));
    out.push_str(&list.join("\n"));
    Section::fixed("summary", out)
}

fn commands(f: &Facts) -> Section {
    let check = format!("fortis agents --check .{}", application(f));
    let mut lines = vec!["fortis check . --format json", "fortis test . --format json", "fortis fmt --write .", check.as_str()];
    if !f.dependencies.is_empty() {
        lines.push("fortis lock --check .");
    }
    if f.specs {
        lines.push("fortis trace ./");
    }
    let mut out = format!("### Commands\n\n```sh\n{}\n```", lines.join("\n"));
    // a run line only for a package with an entry: `fortis run` refuses one without
    match (&f.form, f.main_args, f.entry.is_some()) {
        (_, _, false) => {}
        (Form::Program, true, _) => out.push_str("\n\nRun it with `fortis run . -- ARGUMENTS`: `main` takes the command line."),
        _ => out.push_str("\n\nRun it with `fortis run .`."),
    }
    Section::fixed("commands", out)
}

fn routes(f: &Facts) -> Option<Section> {
    if f.routes.is_empty() {
        return None;
    }
    let rows = f
        .routes
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = Vec::new();
            if let Some(rule) = &r.auth {
                parts.push(code(&caps::escape(rule)));
            }
            if !r.scopes.is_empty() {
                parts.push(format!("scopes {}", r.scopes.iter().map(|x| code(&caps::escape(x))).collect::<Vec<_>>().join(", ")));
            }
            if r.needs_caller() {
                if let Some(c) = &r.caller {
                    parts.push(format!("caller `{c}`"));
                }
            }
            let mut access = if parts.is_empty() { "anyone".to_string() } else { parts.join(", ") };
            if !r.limits.is_empty() {
                access.push_str(&format!("; {}", r.limits.join(", ")));
            }
            let takes = if r.takes.is_empty() { "nothing".to_string() } else { r.takes.join(", ") };
            let failures = if r.failures.is_empty() { "none".to_string() } else { r.failures.iter().map(|(n, s)| format!("`{n}` {s}")).collect::<Vec<_>>().join(", ") };
            format!(
                "| `{} {}` | `{}` | {} | {} | {} | {} |",
                r.method,
                caps::escape(&r.template),
                r.handler,
                cell(&access, caps::CELL),
                cell(&takes, caps::CELL),
                cell(&r.answers, caps::CELL),
                cell(&failures, caps::CELL)
            )
        })
        .collect();
    let mut tail = vec!["Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map.".to_string()];
    if f.routes.iter().any(|r| !r.scopes.is_empty()) {
        tail.push("A route with `auth:` or `scopes:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller or the caller lacks a scope.".into());
    } else if f.routes.iter().any(|r| r.auth.is_some()) {
        tail.push("A route with `auth:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller.".into());
    }
    if f.schemes.contains(&Scheme::Session) && f.routes.iter().any(|r| matches!(r.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE")) {
        tail.push("A form posted from another site is refused 403.".into());
    }
    tail.push(format!("The whole contract: `fortis openapi .{}`.", application(f)));
    Some(Section {
        name: "routes",
        lead: "### Routes".into(),
        table: Some(Table { header: "| Route | Handler | Access | Takes | Answers | `failures:` |\n|---|---|---|---|---|---|".into(), rows, cap: caps::ROWS }),
        tail: tail.join(" "),
    })
}

fn boundaries(f: &Facts) -> Option<Section> {
    if f.boundaries.is_empty() {
        return None;
    }
    let rows = f
        .boundaries
        .iter()
        .map(|b| {
            let mut fails = codes(&b.fails).join(", ");
            if b.open {
                fails = if fails.is_empty() { "open".into() } else { format!("{fails}, and others") };
            }
            if fails.is_empty() {
                fails = "none".into();
            }
            format!("| `{}` | `{}` | {} | `{}` | `{}` | {} |", caps::escape(&b.at), b.parameter, cell(&b.arrives, caps::CELL), caps::escape(&b.gets), b.coercion, cell(&fails, caps::CELL))
        })
        .collect();
    Some(Section {
        name: "boundaries",
        lead: "### Boundaries".into(),
        table: Some(Table { header: "| Where | Parameter | Arrives as | The body gets | Coercion | Fails |\n|---|---|---|---|---|---|".into(), rows, cap: caps::SHORT_ROWS }),
        tail: {
            let mut tail = Vec::new();
            if f.boundaries.iter().any(|b| !b.job) {
                tail.push("A route's coercion runs after the request is read and before the handler; its failure answers 422 with its code and the parameter's name, unless `failures:` maps it.");
            }
            if f.boundaries.iter().any(|b| b.job) {
                tail.push("A job's coercion runs when its run starts, on the payload the queue carries; its failure is the run's.");
            }
            tail.join(" ")
        },
    })
}

fn jobs(f: &Facts) -> Option<Section> {
    if f.jobs.is_empty() {
        return None;
    }
    let rows = f
        .jobs
        .iter()
        .map(|j| {
            let mut fails = codes(&j.fails).join(", ");
            if j.open {
                fails = if fails.is_empty() { "open".into() } else { format!("{fails}, and others") };
            }
            if fails.is_empty() {
                fails = "none".into();
            }
            let payload = j.payload.as_ref().map_or("none".to_string(), |p| format!("`{p}`"));
            format!("| `{}` | {} | {} | {} | {} |", j.name, cell(&j.runs, caps::CELL), payload, cell(&j.retry, caps::CELL), cell(&fails, caps::CELL))
        })
        .collect();
    Some(Section {
        name: "jobs",
        lead: "### Jobs".into(),
        table: Some(Table { header: "| Job | Runs | Payload | Retry | Fails |\n|---|---|---|---|---|".into(), rows, cap: caps::SHORT_ROWS }),
        tail: {
            let reach = if f.jobs.iter().all(|j| j.on_state) {
                "it reaches what the state holds"
            } else if f.jobs.iter().any(|j| j.on_state) {
                "a method of the state reaches what the state holds, and a free function no state"
            } else {
                "a free function reaches no state"
            };
            format!("A run acts for no caller and takes no capability: {reach}. Waiting runs are kept in memory: a stop drops them, with one `job.dropped` record per job. Tests drive runs with `server.runJobs()` and `server.advance(by:)`.")
        },
    })
}

fn errors(f: &Facts) -> Section {
    if f.errors.is_empty() {
        return Section::fixed("errors", "### Errors\n\nNone: no module exports an error.".into());
    }
    let rows = f
        .errors
        .iter()
        .map(|e| {
            let name = if e.in_errors { format!("`{}`", e.name) } else { format!("`{}` (in `{}`)", e.name, e.module) };
            let payload = e.payload.as_ref().map_or("none".to_string(), |p| format!("`{}`", caps::escape(p)));
            let says = e.says.as_ref().map_or("none".to_string(), |s| cell(s, caps::QUOTED));
            format!("| `{}` | {name} | {payload} | {says} |", caps::escape(&e.code))
        })
        .collect();
    Section {
        name: "errors",
        lead: "### Errors".into(),
        table: Some(Table { header: "| Code | Error | Payload | Says |\n|---|---|---|---|".into(), rows, cap: caps::ROWS }),
        tail: String::new(),
    }
}

fn modules(f: &Facts) -> Section {
    let rows = f
        .modules
        .iter()
        .map(|m| {
            let name = if m.exported { format!("`{}` (exported)", m.name) } else { format!("`{}`", m.name) };
            let says = m.says.as_ref().map_or("none".to_string(), |s| cell(s, caps::QUOTED));
            let authority = match (m.extends, m.authority()) {
                (false, _) => authority_cell(m),
                (true, false) => "not stated: no card describes its `extend` blocks' methods".to_string(),
                (true, true) => format!("{}; its `extend` blocks' methods: not stated", authority_cell(m)),
            };
            format!("| {name} | {} | {says} |", cell(&authority, caps::CELL))
        })
        .collect();
    Section {
        name: "modules",
        lead: "### Modules".into(),
        table: Some(Table { header: "| Module | Authority | Says |\n|---|---|---|".into(), rows, cap: caps::ROWS }),
        tail: String::new(),
    }
}

/// The Architecture section: its layers' table is written whole; its ports are the rows the caps count.
fn architecture(f: &Facts) -> Option<Section> {
    let a = f.architecture.as_ref()?;
    let mut lead = "### Architecture\n\n| Layer | Modules | Authority |\n|---|---|---|".to_string();
    for (layer, modules) in &a.layers {
        let names: Vec<String> = modules.iter().map(|(m, from, _)| match from { Some(p) => format!("`{m}` (from `{p}`)"), None => format!("`{m}`") }).collect();
        // what each module's types hold, as `fortis view --architecture` says (a dependency's too); the root's `main` by
        // what it takes, as Modules says
        let held: Vec<String> = modules
            .iter()
            .filter_map(|(m, _, holds)| match f.modules.iter().find(|x| &x.name == m) {
                Some(x) if layer == "root" && x.authority() => Some(authority_cell(x)),
                _ if layer != "root" && !holds.is_empty() => Some(format!("`{m}` holds {}", holds.join(", "))),
                _ => None,
            })
            .collect();
        let held = if held.is_empty() { "none".to_string() } else { held.join("; ") };
        let names = if names.is_empty() { "none".to_string() } else { names.join(", ") };
        lead.push_str(&format!("\n| {layer} | {} | {} |", cell(&names, caps::CELL), cell(&held, caps::CELL)));
    }
    let rows = a
        .ports
        .iter()
        .map(|p| match p.adapters.as_slice() {
            [] => format!("`{}` (`{}`) has no adapter.", p.name, p.module),
            adapters => format!("`{}` (`{}`) is implemented by {}.", p.name, p.module, and(&adapters.iter().map(|(c, m)| format!("`{c}` (`{m}`)")).collect::<Vec<_>>())),
        })
        .collect();
    Some(Section {
        name: "architecture",
        lead,
        table: Some(Table { header: String::new(), rows, cap: caps::SHORT_ROWS }),
        tail: "`fortis check` refuses an import outward (E-ARC-001), a kit in an inner layer (E-ARC-002) and authority in an inner layer (E-ARC-003).".into(),
    })
}

fn metrics(f: &Facts) -> Option<Section> {
    let counted = f.metrics.as_ref()?;
    let served = f.operations.iter().any(|o| o == "/metrics");
    let closing = "Every family, label and value: `fortis metrics --definitions .`.";
    if counted.is_empty() {
        let lead = if served {
            // with `jobs:`, the host's four job families too (Platform 6.6; X-1410)
            let families = if f.jobs.is_empty() { "request families" } else { "request and job families" };
            format!("### Metrics\n\n`/metrics` serves the host's {families}; the head counts no observation schema of its own. {closing}")
        } else {
            format!("### Metrics\n\n`/metrics` is not served: the head's `routes:` has no `operations`. {closing}")
        };
        return Some(Section::fixed("metrics", lead));
    }
    let lead = if served {
        format!("### Metrics\n\n`/metrics` is served (`operations`){}. The head's `metrics:` counts:", if f.jobs.is_empty() { "" } else { ", with the host's job families" })
    } else {
        "### Metrics\n\n`/metrics` is not served: the head's `routes:` has no `operations`. The head's `metrics:` counts:".to_string()
    };
    let rows = counted
        .iter()
        .map(|c| {
            let labels = if c.labels.is_empty() { "none".to_string() } else { c.labels.iter().map(|(n, t)| format!("`{n}: {t}`")).collect::<Vec<_>>().join(", ") };
            format!("| `{}` v{} | `{}` | {} |", c.schema, c.version, c.family, cell(&labels, caps::CELL))
        })
        .collect();
    Some(Section { name: "metrics", lead, table: Some(Table { header: "| Schema | Family | Labels |\n|---|---|---|".into(), rows, cap: caps::SCHEMAS }), tail: closing.into() })
}

fn more(f: &Facts) -> Section {
    let mut rows = vec![
        "| every declaration, with what it takes, does and fails with | `fortis doc --model .` |".to_string(),
        "| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |".to_string(),
    ];
    if matches!(f.form, Form::Service { .. }) {
        rows.push(format!("| the HTTP contract | `fortis openapi .{}` |", application(f)));
        rows.push("| what it emits, and how to collect it | `fortis metrics --definitions .` |".into());
    }
    let a = application(f);
    rows.push(format!("| this part, as the code stands, or one section whole | `fortis agents .{a}`, `fortis agents .{a} --section NAME`; the MCP tool `agents` (`fortis mcp .`) |"));
    Section::fixed("more", format!("### More\n\n| For | Run |\n|---|---|\n{}", rows.join("\n")))
}

/// Every section the package has, in the part's order.
fn sections(f: &Facts) -> Vec<Section> {
    let mut out = vec![summary(f), commands(f)];
    out.extend(routes(f));
    out.extend(boundaries(f));
    out.extend(jobs(f));
    out.push(errors(f));
    out.push(modules(f));
    out.extend(architecture(f));
    out.extend(metrics(f));
    out.push(more(f));
    out
}

/// The part with `shown[i]` rows of each section's table.
fn layout(all: &[Section], shown: &[Option<usize>]) -> String {
    let body: Vec<String> = all.iter().zip(shown).map(|(s, n)| s.text(*n)).collect();
    format!("{BEGIN}\n{}\n{END}\n", body.join("\n\n"))
}

/// The generated part, markers included, each line ended by a line feed: every table up to its cap, filled in the
/// sections' order while the part stays within the ceiling; a table that stops early, and every later one, says how
/// many rows it left out and which command lists them.
pub fn part(f: &Facts) -> String {
    let all = sections(f);
    // the fixed text first: every table empty
    let mut shown: Vec<Option<usize>> = all.iter().map(|s| s.table.as_ref().map(|_| 0)).collect();
    let mut full = true;
    for i in 0..all.len() {
        let Some(t) = &all[i].table else { continue };
        let want = t.rows.len().min(t.cap);
        if !full {
            continue;
        }
        while shown[i].unwrap_or(0) < want {
            shown[i] = Some(shown[i].unwrap_or(0) + 1);
            if layout(&all, &shown).len() > CEILING {
                shown[i] = Some(shown[i].unwrap_or(1) - 1);
                full = false;
                break;
            }
        }
    }
    layout(&all, &shown)
}

/// One section whole, without its row cap, as `--section NAME` prints it; Err(why) when the package has nothing for
/// it, or the name is no section's (the second field: whether the name is unknown).
pub fn section(f: &Facts, name: &str) -> Result<String, (String, bool)> {
    if !SECTIONS.contains(&name) {
        return Err((format!("no section {name}: the sections are {}", SECTIONS.join(", ")), true));
    }
    let why = match name {
        "routes" if !matches!(f.form, Form::Service { .. }) => Some("no routes: no module declares an application head"),
        "routes" => Some("no routes: the head lists only the kit's routes"),
        "boundaries" => Some("no boundaries: no route or job parameter is coerced"),
        "jobs" if !matches!(f.form, Form::Service { .. }) => Some("no jobs: no module declares an application head"),
        "jobs" => Some("no jobs: the head lists no `jobs:`"),
        "architecture" => Some("no architecture: `project.yaml` declares no `architecture:`"),
        "metrics" => Some("no metrics: no head serves `/metrics` or lists `metrics:`"),
        "rules" => Some("no business rules: `project.yaml` sets no `rules:`"),
        _ => None,
    };
    match sections(f).into_iter().find(|s| s.name == name) {
        Some(s) => Ok(format!("{}\n", s.text(None))),
        None => Err((why.unwrap_or("nothing to say").to_string(), false)),
    }
}
