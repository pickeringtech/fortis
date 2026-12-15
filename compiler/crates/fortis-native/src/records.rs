//! The record stream (stderr, one JSON object per line, sorted keys): runtime failures, observation frames and
//! events, test results and defects, as the definitional interpreter emits them. A program whose standard error is a
//! terminal writes each record as its text instead (LR 4.6, 13; X-1365, D-2348): `fortis_runtime::records::shown`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use fortis_runtime::telemetry;
pub use fortis_runtime::timing::Clock as ActivationClock;
use fortis_runtime::output::{self, Stream};
use fortis_runtime::records::{as_text, shown};

use crate::failure::Failure;
use crate::show::Show;

/// The records a task's reporter buffers before overflow becomes visible (PROG-NFR-13).
pub const OBSERVATION_BOUND: usize = 1000;

/// The fixed storage of a held event (the record at the bound); a longer event is held as its truncation record.
const HELD_BYTES: usize = 16 * 1024;

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
    static DROPPED: Cell<usize> = const { Cell::new(0) };
    /// the record at the bound, held back: a later record turns it into the buffer-overflow record
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
    static CLEANUP: Cell<usize> = const { Cell::new(0) };
    /// the held record when it is an event: written into fixed storage, so holding it back allocates nothing
    static HELD: RefCell<([u8; HELD_BYTES], usize)> = const { RefCell::new(([0; HELD_BYTES], 0)) };
    static CALL_SITE: Cell<Option<(&'static str, u32)>> = const { Cell::new(None) };
    static FILE: RefCell<String> = const { RefCell::new(String::new()) };
    /// Qualified audit call sites and legacy failure-origin names mapped to declaring files.
    static DECL_FILES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

pub fn quiet(value: bool) { QUIET.with(|q| q.set(value)); }

pub fn set_file(f: &str) {
    FILE.with(|x| *x.borrow_mut() = f.to_string());
}

/// The modules a package run loaded, including the entry. An empty list clears the map.
pub fn set_decl_files(pairs: &[(&str, &str)]) {
    DECL_FILES.with(|m| {
        let mut m = m.borrow_mut();
        m.clear();
        for (name, file) in pairs {
            m.entry((*name).to_string()).or_insert_with(|| (*file).to_string());
        }
    });
}

/// A record's string as the interpreter's `json.dumps` writes it: the one rule, `telemetry::json_str` (every character
/// outside printable ASCII a `\u` escape, so U+2028, U+2029 and C1 never end a record's line; X-1295, D-1962).
fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    telemetry::json_str(&mut out, s);
    out
}

/// An indirect intrinsic uses the invoking expression's position, not its generated adapter's.
pub struct CallSite(Option<(&'static str, u32)>);
impl CallSite {
    pub fn enter(function: &'static str, line: u32) -> Self {
        Self(CALL_SITE.with(|s| s.replace(Some((function, line)))))
    }
}
impl Drop for CallSite { fn drop(&mut self) { CALL_SITE.with(|s| s.set(self.0)); } }
pub fn call_site() -> Option<(&'static str, u32)> { CALL_SITE.with(Cell::get) }

/// Reveal carries its lexical module and full declaration identity, independently of failure-origin names.
pub fn secret_reveal(secret: &str, function: &str, line: u32) {
    let declaration = function.strip_prefix("aspect ").and_then(|s| s.split_whitespace().next()).unwrap_or(function);
    let file = DECL_FILES.with(|m| {
        let m = m.borrow();
        m.get(declaration).or_else(|| function.split_once("::").and_then(|(module, _)| m.get(&format!("{module}::")))).cloned()
    }).unwrap_or_else(|| FILE.with(|x| x.borrow().clone()));
    emit(vec![("kind", q("audit")), ("event", q("secret.reveal")),
        ("secret", q(secret)), ("at", q(&format!("{file}:{line}")))]);
}

/// The record settings of the thread that launches blocking-pool work, which its pool thread takes on (D-1526).
#[derive(Clone)]
pub(crate) struct Settings {
    quiet: bool,
    file: String,
    decl_files: HashMap<String, String>,
}

pub(crate) fn settings() -> Settings {
    Settings {
        quiet: QUIET.with(Cell::get),
        file: FILE.with(|f| f.borrow().clone()),
        decl_files: DECL_FILES.with(|m| m.borrow().clone()),
    }
}

/// Take on `settings` until the guard is dropped.
pub(crate) fn adopt(settings: Settings) -> Adopted {
    let previous = Settings {
        quiet: QUIET.with(|q| q.replace(settings.quiet)),
        file: FILE.with(|f| std::mem::replace(&mut *f.borrow_mut(), settings.file)),
        decl_files: DECL_FILES.with(|m| std::mem::replace(&mut *m.borrow_mut(), settings.decl_files)),
    };
    Adopted(Some(previous))
}
pub(crate) struct Adopted(Option<Settings>);
impl Drop for Adopted {
    fn drop(&mut self) {
        if let Some(s) = self.0.take() {
            QUIET.with(|q| q.set(s.quiet));
            FILE.with(|f| *f.borrow_mut() = s.file);
            DECL_FILES.with(|m| *m.borrow_mut() = s.decl_files);
        }
    }
}

/// Emit one record given as sorted (key, JSON value) pairs; past the bound, one buffer-overflow record counts.
/// Blocking-pool work holds its records for its scheduler, which counts them against the bound when it releases
/// them, in the program's logical order (D-1526). Whether the bound may drop the record is read from its own
/// top-level fields here, before they are formatted, and travels with the line (D-2091).
pub fn emit(fields: Vec<(&str, String)>) {
    emit_in(fields, &[]);
}

/// `emit`, with the order in which the record's text lists its named fields (LR 10.3, 13; X-1227): a log's as its
/// statement writes them, a failure's payload as its error declares it, a frame's as its activation captured them.
fn emit_in(mut fields: Vec<(&str, String)>, order: &[&str]) {
    if QUIET.with(|q| q.get()) { return; }
    let kept = never_dropped(&fields);
    fields.sort_by(|a, b| a.0.cmp(b.0));
    // compact, as every runtime record's line is written (fortis_runtime::records::json_line)
    let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{v}", q(k))).collect();
    let line = shown(format!("{{{}}}", body.join(",")), order);
    if let Err(line) = crate::pool::hold_record(line, kept) {
        emit_line(line, kept);
    }
}

/// What the reporter's bound does with the next record (PROG-NFR-13).
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    Write,
    /// the record at the bound: held back, and written when the run ends unless a later record replaces it
    Hold,
    Drop,
}

/// The reporter's bound, in its one place (PROG-NFR-13; D-2090): every record of the run is counted here, on the
/// scheduler's thread, whichever task wrote it, so the bound is the run's and not each thread's. A pool thread never
/// counts: its records reach here when its scheduler releases them (`pool::release`). Past the bound a record the
/// bound never drops (`kept`) is written and not counted (LR 15; D-1871, X-1274), and any other replaces the held
/// record with one overflow record whose count grows (the interpreter's rule).
fn admit(kept: bool) -> Admit {
    debug_assert!(!crate::pool::on_worker(), "a pool thread counted a record itself (D-2090)");
    let n = COUNT.with(|c| c.get());
    if n >= OBSERVATION_BOUND {
        if kept {
            return Admit::Write;
        }
        PENDING.with(|p| p.borrow_mut().take());
        HELD.with(|h| h.borrow_mut().1 = 0);
        DROPPED.with(|c| c.set(if c.get() == 0 { 2 } else { c.get() + 1 }));
        return Admit::Drop;
    }
    COUNT.with(|c| c.set(n + 1));
    if n + 1 == OBSERVATION_BOUND { Admit::Hold } else { Admit::Write }
}

/// Write one formatted record, counting it against the bound (`admit`). `kept` is `never_dropped` of its fields.
pub(crate) fn emit_line(line: String, kept: bool) {
    match admit(kept) {
        Admit::Write => output::line(Stream::Stderr, &line),
        Admit::Hold => PENDING.with(|p| *p.borrow_mut() = Some(line)),
        Admit::Drop => {}
    }
}

/// A record the reporter's bound never drops, given as `emit`'s (key, JSON value) pairs (LR 15; D-1871, X-1274): a
/// defect's, and the report of a failure escaping `main` (4.6, 10.8), each of which ends the run or its task and
/// gives the exit status. The interpreter's `records.never_dropped`. Only the record's own top-level `kind` and
/// `reported_by` count: a nested object that holds such a pair (a log's `fields`) is not the record's (D-2091).
pub fn never_dropped(fields: &[(&str, String)]) -> bool {
    let value = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
    value("kind") == Some("\"defect\"") || (value("kind") == Some("\"runtime-failure\"") && value("reported_by") == Some("\"main\""))
}

/// The end of a run: the held record, or the overflow record with its final count.
pub fn flush() {
    if let Some(l) = PENDING.with(|p| p.borrow_mut().take()) {
        output::line(Stream::Stderr, &l);
    }
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        let n = std::mem::take(&mut h.1);
        if n > 0 {
            output::write(Stream::Stderr, &h.0[..n]);
        }
    });
    crate::trace::flush();
    let d = DROPPED.with(|c| c.get());
    if d > 0 {
        output::line(Stream::Stderr, &shown(format!("{{\"bound\":{OBSERVATION_BOUND},\"dropped\":{d},\"kind\":\"buffer-overflow\",\"rule\":\"PROG-NFR-13\"}}"), &[]));
    }
}

pub fn enter_cleanup() {
    CLEANUP.with(|c| c.set(c.get() + 1));
}
pub fn leave_cleanup() {
    CLEANUP.with(|c| c.set(c.get().saturating_sub(1)));
}
/// A cleanup or deferred block running (12.1; D-154): a `report` from it says `reported_by: "cleanup"`. The depth
/// is restored when the guard is dropped, also when the block is left by an unwinding (an abandoned cleanup, a
/// failed `expect` in a closure it calls), so a later `report` is never labelled as a cleanup's.
pub struct CleanupDepth(());
impl CleanupDepth {
    pub fn enter() -> Self {
        enter_cleanup();
        CleanupDepth(())
    }
}
impl Drop for CleanupDepth {
    fn drop(&mut self) {
        leave_cleanup();
    }
}
/// The cleanup depth now: above zero while a cleanup or deferred block runs.
pub fn cleanup_depth() -> usize {
    CLEANUP.with(|c| c.get())
}

/// A log statement (13, LANG-13-04): one `log` record on the diagnostic plane (standard error), never on the
/// program's standard output.
pub fn log<T: AsRef<str> + ?Sized>(level: &str, message: &T, function: &str) {
    emit(vec![("kind", q("log")), ("level", q(level)), ("message", q(message.as_ref())), ("function", q(function)), ("rule", q("LANG-13-04"))]);
}

/// A log statement with named fields (13, Q8; X-889): the record also carries `fields`, each field's text, keys
/// sorted as every key of the line.
pub fn log_fields<T: AsRef<str> + ?Sized>(level: &str, message: &T, function: &str, fields: Vec<(&str, String)>) {
    let mut fields = fields;
    let order: Vec<&str> = fields.iter().map(|(k, _)| *k).collect();
    fields.sort_by(|a, b| a.0.cmp(b.0));
    let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{}", q(k), q(v))).collect();
    let obj = format!("{{{}}}", body.join(","));
    emit_in(vec![("kind", q("log")), ("level", q(level)), ("message", q(message.as_ref())), ("function", q(function)), ("fields", obj), ("rule", q("LANG-13-04"))], &order);
}

/// A log field's text (13, Q8; X-889): its value's canonical text (6.10), a JSON string as its own content.
pub fn field_text(canonical: String) -> String {
    if canonical.starts_with('"') {
        if let Ok(crate::codec::J::Str(s)) = crate::codec::parse_text(&canonical) {
            return s;
        }
    }
    canonical
}

/// `report f` and an unhandled failure of `main` (10.6).
pub fn report(f: &Failure, where_: &str) {
    let mut chain = Vec::new();
    let mut c = f.cause.as_deref();
    while let Some(x) = c {
        chain.push(q(x.code));
        c = x.cause.as_deref();
    }
    let payload: Vec<(&str, String)> = f.fields().map(|(k, v)| (*k, v.show())).collect();
    let order: Vec<&str> = payload.iter().map(|(k, _)| *k).collect();
    // the record's payload keys in one order on every runner: sorted, as the interpreter's and the VM's JSON
    // write them (W5); the text a person reads keeps declaration order
    let mut sorted: Vec<&(&str, String)> = payload.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let pairs: Vec<String> = sorted.iter().map(|(k, v)| format!("{}:{}", q(k), q(v))).collect();
    // the message template rendered with the payload as the record shows it (10.3; D-340)
    let message = fortis_runtime::failure::render_message(&f.message, &payload);
    let origin = if f.origin.is_empty() { where_.to_string() } else { f.origin.to_string() };
    // a failure placed in the program names its module's file; any other, the function that reports it (D-57.3)
    let key = if f.line > 0 { format!("{}::", f.module) } else { origin.clone() };
    let file = DECL_FILES.with(|m| m.borrow().get(&key).cloned()).unwrap_or_else(|| FILE.with(|x| x.borrow().clone()));
    let by = if CLEANUP.with(|c| c.get()) > 0 { "cleanup".to_string() } else { where_.to_string() };
    let mut fields = vec![
        ("kind", q("runtime-failure")),
        ("code", q(f.code)),
        ("message", q(&message)),
        ("payload", format!("{{{}}}", pairs.join(","))),
        ("origin", format!("{{\"file\":{},\"function\":{},\"line\":{},\"module\":{}}}", q(&file), q(&origin), f.line, q(f.module))),
        ("cause", format!("[{}]", chain.join(","))),
        ("annotations", format!("[{}]", f.annotations.iter().map(|a| q(a)).collect::<Vec<_>>().join(","))),
        ("reported_by", q(&by)),
        ("rule", q(fortis_runtime::failure::FAILURE_RULE)),
    ];
    if where_ == "supervisor" { fields.push(("task", q(&crate::task::running_task()))); }
    emit_in(fields, &order);
}

/// A field value of a `record`, encoded as the JSON string the interpreter writes (its display).
/// Integers, Booleans and text need no temporary display string; the output buffer owns their encoded bytes.
pub trait Value {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()>;
    /// the display text, for the telemetry adapter (which allocates the canonical record anyway)
    fn text(&self) -> String;
}

impl Value for i64 {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        write!(w, "\"{self}\"")
    }
    fn text(&self) -> String {
        self.to_string()
    }
}

impl Value for bool {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        w.write_all(if *self { b"\"true\"" } else { b"\"false\"" })
    }
    fn text(&self) -> String {
        self.to_string()
    }
}

impl Value for &str {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        write_json(w, self)
    }
    fn text(&self) -> String {
        self.to_string()
    }
}

impl Value for String {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        write_json(w, self)
    }
    fn text(&self) -> String {
        self.clone()
    }
}

/// Any other value, by its display (this one allocates; the lowering uses it only for types without a direct form).
pub struct Shown<'a, T: Show>(pub &'a T);

impl<T: Show> Value for Shown<'_, T> {
    fn write_to(&self, w: &mut dyn std::io::Write) -> std::io::Result<()> {
        write_json(w, &self.0.show())
    }
    fn text(&self) -> String {
        self.0.show()
    }
}

/// `s` as a JSON string, escaped as `q` escapes it (`telemetry::write_json_str`), written without building it.
fn write_json(w: &mut dyn std::io::Write, s: &str) -> std::io::Result<()> {
    /// The byte sink as a text sink, keeping the first write error.
    struct Text<'a> {
        w: &'a mut dyn std::io::Write,
        error: Option<std::io::Error>,
    }
    impl std::fmt::Write for Text<'_> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.w.write_all(s.as_bytes()).map_err(|e| {
                self.error = Some(e);
                std::fmt::Error
            })
        }
    }
    let mut text = Text { w, error: None };
    match telemetry::write_json_str(&mut text, s) {
        Ok(()) => Ok(()),
        Err(_) => Err(text.error.unwrap_or_else(|| std::io::Error::other("a record's string could not be written"))),
    }
}

fn write_event(w: &mut dyn std::io::Write, schema: &str, fields: &[(&str, &dyn Value)]) -> std::io::Result<()> {
    w.write_all(b"{\"fields\":{")?;
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            w.write_all(b",")?;
        }
        write_json(w, k)?;
        w.write_all(b":")?;
        v.write_to(w)?;
    }
    w.write_all(b"},\"kind\":\"observation-event\",\"rule\":\"LANG-13-01\",\"schema\":")?;
    write_json(w, schema)?;
    w.write_all(b"}\n")
}

/// `record Schema(field: value, ...)` (13), its fields in key order, encoded for the ordered output writer.
/// Each record owns its encoded bytes (X-814). The record at the stream's bound is held back in fixed
/// storage, as `emit` holds it. The stream carries the values only under `permit-all` (Language Reference 15); under
/// a telemetry policy the canonical permitted record goes to the policy's channel (Platform 6.3).
/// `counted` names a counted schema's labels in declaration order (R12, X-908): the event is also counted under them.
/// Blocking-pool work holds the whole event for its scheduler (`HeldEvent`), which writes it as this does, counted
/// against the run's bound at the point of the logical schedule where the work runs (D-1526, D-2090).
pub fn event_with(schema: &str, version: u32, fields: &[(&str, &dyn Value)], counted: Option<&[&str]>) {
    event_in(schema, version, &[], fields, counted);
}

/// `event_with` of a statement that does not name its fields in key order: `order` is the statement's, in which the
/// record's text lists them (X-1227; D-2348).
pub fn event_in(schema: &str, version: u32, order: &[&str], fields: &[(&str, &dyn Value)], counted: Option<&[&str]>) {
    if crate::pool::on_worker() {
        if let Err(held) = crate::pool::hold_event(HeldEvent::new(schema, version, order, fields, counted)) {
            held.write();
        }
        return;
    }
    write_event_with(schema, version, order, fields, counted);
}

/// An observation event pooled work wrote, held whole (its values as their display text, which `Value::write_to`
/// encodes) until its scheduler releases it: then it is counted, metered and written as `event_with` does on the
/// scheduler's own thread (D-2090).
pub(crate) struct HeldEvent {
    schema: String,
    version: u32,
    order: Vec<String>,
    fields: Vec<(String, String)>,
    counted: Option<Vec<String>>,
}

impl HeldEvent {
    fn new(schema: &str, version: u32, order: &[&str], fields: &[(&str, &dyn Value)], counted: Option<&[&str]>) -> HeldEvent {
        HeldEvent {
            schema: schema.to_string(),
            version,
            order: order.iter().map(|k| k.to_string()).collect(),
            fields: fields.iter().map(|(k, v)| (k.to_string(), v.text())).collect(),
            counted: counted.map(|labels| labels.iter().map(|l| l.to_string()).collect()),
        }
    }

    /// The event as `event_in` takes it.
    fn view<R>(&self, f: impl FnOnce(&str, u32, &[&str], &[(&str, &dyn Value)], Option<&[&str]>) -> R) -> R {
        let order: Vec<&str> = self.order.iter().map(String::as_str).collect();
        let fields: Vec<(&str, &dyn Value)> = self.fields.iter().map(|(k, v)| (k.as_str(), v as &dyn Value)).collect();
        let counted: Option<Vec<&str>> = self.counted.as_ref().map(|labels| labels.iter().map(String::as_str).collect());
        f(&self.schema, self.version, &order, &fields, counted.as_deref())
    }

    /// Write the event on the scheduler's thread.
    pub(crate) fn write(self) {
        self.view(write_event_with);
    }
}

fn write_event_with(schema: &str, version: u32, order: &[&str], fields: &[(&str, &dyn Value)], counted: Option<&[&str]>) {
    if let Some(labels) = counted {
        let texts: Vec<(&str, String)> = labels.iter().map(|l| (*l, fields.iter().find(|(k, _)| k == l).map_or(String::new(), |(_, v)| v.text()))).collect();
        let fs: Vec<(&str, &str)> = texts.iter().map(|(k, v)| (*k, v.as_str())).collect();
        fortis_runtime::metrics::registry().count(schema, &fs);
    }
    if let telemetry::Mode::Policy(_) = telemetry::mode() {
        let texts: Vec<(&str, String)> = fields.iter().map(|(k, v)| (*k, v.text())).collect();
        let fs: Vec<(&str, &str)> = texts.iter().map(|(k, v)| (*k, v.as_str())).collect();
        telemetry::observe(&telemetry::Observation { schema, version, function: None, outcome: None, start: None, duration: None, fields: &fs, truncated: &[] });
    }
    let fields = if telemetry::diagnostic_values() { fields } else { &[] };
    if as_text() {
        let mut bytes = Vec::new();
        let _ = write_event(&mut bytes, schema, fields);
        return emit_line(shown(String::from_utf8_lossy(&bytes).trim_end().to_string(), order), false);
    }
    // an observation event is never a record the bound keeps (`never_dropped`)
    match admit(false) {
        Admit::Write => {}
        Admit::Drop => return,
        Admit::Hold => {
            // held back in fixed storage: the record at the bound allocates nothing either
            HELD.with(|h| {
                let mut h = h.borrow_mut();
                let (buf, len) = &mut *h;
                let mut cur = std::io::Cursor::new(&mut buf[..]);
                *len = if write_event(&mut cur, schema, fields).is_ok() {
                    cur.position() as usize
                } else {
                    // longer than the storage: held as the event's truncation record instead
                    let mut cur = std::io::Cursor::new(&mut buf[..]);
                    let _ = (|| -> std::io::Result<()> {
                        use std::io::Write;
                        cur.write_all(b"{\"fields\":{},\"kind\":\"observation-event\",\"rule\":\"LANG-13-01\",\"schema\":")?;
                        write_json(&mut cur, schema)?;
                        cur.write_all(b",\"truncated\":[\"held record\"]}\n")
                    })();
                    cur.position() as usize
                };
            });
            return;
        }
    }
    let mut bytes = Vec::new();
    let _ = write_event(&mut bytes, schema, fields);
    output::write(Stream::Stderr, &bytes);
}

/// Live observation data is held separately from Fortis values. A defect completes these frames
/// before the process exits, without unwinding or running any further user cleanup (LR 13, X-1101).
struct ActiveFrame {
    schema: &'static str,
    version: u32,
    function: &'static str,
    fields: Vec<(&'static str, String)>,
    bounds: &'static [(&'static str, usize)],
    clock: ActivationClock,
    span: Option<fortis_runtime::tracing::Span>,
}

type FrameState = std::sync::Arc<std::sync::Mutex<Option<ActiveFrame>>>;
thread_local! {
    // Task identity separates suspended siblings on the cooperative executor.
    static ACTIVE_FRAMES: RefCell<Vec<(String, FrameState)>> = const { RefCell::new(Vec::new()) };
}

pub struct ObservationFrame(FrameState);
impl ObservationFrame {
    pub fn new(schema: &'static str, version: u32, function: &'static str, span_name: &'static str,
               bounds: &'static [(&'static str, usize)]) -> Self {
        let state = std::sync::Arc::new(std::sync::Mutex::new(Some(ActiveFrame {
            schema, version, function, fields: Vec::new(), bounds,
            clock: ActivationClock::start(), span: start_frame(schema, version, span_name),
        })));
        ACTIVE_FRAMES.with(|frames| frames.borrow_mut().push((crate::task::running_task(), state.clone())));
        Self(state)
    }

    pub fn capture(&mut self, field: &'static str, value: String) {
        if let Some(frame) = self.0.lock().unwrap().as_mut() {
            frame.fields.retain(|(key, _)| *key != field);
            frame.fields.push((field, value));
        }
    }

    pub fn finish(&mut self, outcome: &str) {
        Self::complete(&self.0, outcome);
        self.unregister();
    }

    fn complete(state: &FrameState, outcome: &str) {
        let active = state.lock().unwrap().take();
        if let Some(active) = active {
            frame(active.schema, active.version, active.function, &active.fields, outcome,
                  active.bounds, active.clock.finish(), active.span);
        }
    }

    fn unregister(&self) {
        ACTIVE_FRAMES.with(|frames| frames.borrow_mut().retain(|(_, state)| !std::sync::Arc::ptr_eq(state, &self.0)));
    }
}
impl Drop for ObservationFrame {
    fn drop(&mut self) { self.unregister(); }
}

/// Finish the current task's live activations, innermost first. Do not destroy any program value.
pub fn defect_frames() {
    let task = crate::task::running_task();
    let states = ACTIVE_FRAMES.with(|frames| frames.borrow().iter().rev()
        .filter(|(owner, _)| owner == &task).map(|(_, state)| state.clone()).collect::<Vec<_>>());
    for state in states { ObservationFrame::complete(&state, "defect"); }
}

/// Enter an observed activation's span; only the canonical permitted fields are added at exit.
pub fn start_frame(schema: &str, version: u32, function: &str) -> Option<fortis_runtime::tracing::Span> {
    if !fortis_runtime::tracing::enabled() { return None; }
    fortis_runtime::tracing::start(function, 1,
        vec![("fortis.schema".into(), fortis_runtime::tracing::Attribute::String(format!("{schema}.v{version}")))], None)
}

/// An `@observe` function's frame, emitted at its exit (13), its values as `event_with` writes them.
pub fn frame(schema: &str, version: u32, function: &str, fields: &[(&str, String)], outcome: &str, bounds: &[(&str, usize)], timing: (u128, u128), span: Option<fortis_runtime::tracing::Span>) {
    let (start, duration) = timing;
    let mut fields: Vec<(&str, String)> = fields.to_vec();
    let truncated = telemetry::bound_fields(&mut fields, bounds);
    let cut: Vec<&str> = truncated.iter().map(|s| s.as_str()).collect();
    let fs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let permitted = telemetry::observe(&telemetry::Observation { schema, version, function: Some(function), outcome: Some(outcome), start: Some(start), duration: Some(duration), fields: &fs, truncated: &cut });
    if let Some(mut span) = span {
        if outcome == "failure" { span.error("failure"); }
        for (field, value) in permitted {
            span.attribute(&format!("observation.{field}"), fortis_runtime::tracing::Attribute::String(value));
        }
        span.finish();
    }
    let fields = if telemetry::diagnostic_values() { &fields[..] } else { &[] };
    let fs: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{}", q(k), q(v))).collect();
    let order: Vec<&str> = fields.iter().map(|(k, _)| *k).collect();
    emit_in(vec![
        ("kind", q("observation-frame")),
        ("start", start.to_string()),
        ("duration", duration.to_string()),
        ("schema", q(schema)),
        ("function", q(function)),
        ("fields", format!("{{{}}}", fs.join(","))),
        ("outcome", q(outcome)),
        // a cut is about the value too: withheld with it
        ("truncated", format!("[{}]", if telemetry::diagnostic_values() { truncated.iter().map(|t| q(t)).collect::<Vec<_>>().join(",") } else { String::new() })),
        ("rule", q("LANG-13-02")),
    ], &order);
}

pub fn test_result(test: &str, case: &str, status: &str, evidence: &str) {
    emit(vec![("kind", q("test-result")), ("test", q(test)), ("case", q(case)), ("status", q(status)), ("evidence", q(evidence)), ("rule", q("LANG-14-02"))]);
}

pub fn defect(class: &str, task: &str) {
    emit(vec![("kind", q("defect")), ("class", q(class)), ("task", q(task)), ("rule", q("LANG-10-06"))]);
}

/// A detached task's completion, observed by its supervisor (12.6).
pub fn task_completion(task: &str, outcome: &str) {
    emit(vec![("kind", q("task-completion")), ("task", q(task)), ("outcome", q(outcome)), ("rule", q("LANG-12-04"))]);
}

/// A task cancelled before it was first polled (12.3).
pub fn task_lifecycle(function: &str, state: &str) {
    emit(vec![("kind", q("task-lifecycle")), ("function", q(function)), ("state", q(state)), ("rule", q("LANG-12-03"))]);
}

/// The program's observed `async` functions: (function, schema, schema version), registered by `main` (D-27).
static OBSERVED: std::sync::OnceLock<&'static [(&'static str, &'static str, u32)]> = std::sync::OnceLock::new();

/// Register the program's observed `async` functions, whose tasks may be cancelled before they start.
pub fn observed(table: &'static [(&'static str, &'static str, u32)]) {
    let _ = OBSERVED.set(table);
}

/// A task cancelled before it started: its `not_started` lifecycle record, then, for an observed function, a frame
/// marked `not_started` without any captured fields (12.3, 13; D-27).
pub fn not_started(function: &str) {
    task_lifecycle(function, "not_started");
    if let Some((_, schema, version)) = OBSERVED.get().and_then(|t| t.iter().find(|(f, _, _)| *f == function)) {
        frame(schema, *version, function, &[], "not_started", &[], (0, 0), None);
    }
}

#[cfg(test)]
mod observation_timing_tests {
    use super::*;

    #[test]
    fn frame_serialises_integer_timing_and_never_started_zeros() {
        for (outcome, timing) in [("success", (123, 43)), ("failure", (123, 43)), ("cancelled", (123, 43)), ("not_started", (0, 0))] {
            // Hold this record in the existing bounded reporter, then inspect exactly what it would write.
            COUNT.with(|c| c.set(OBSERVATION_BOUND - 1));
            frame("S", 1, "observed", &[], outcome, &[], timing, None);
            let line = PENDING.with(|p| p.borrow_mut().take()).unwrap();
            COUNT.with(|c| c.set(0));
            assert!(line.contains(&format!("\"outcome\":\"{outcome}\"")));
            assert!(line.contains(&format!("\"start\":{}", timing.0)));
            assert!(line.contains(&format!("\"duration\":{}", timing.1)));
        }
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn reveal_synthetic_call_sites_use_their_lexical_module() {
        set_file("src/app.ft");
        set_decl_files(&[("aaa::", "src/aaa.ft"), ("bbb::", "src/bbb.ft"),
            ("bbb::function show", "src/bbb.ft")]);
        for function in ["bbb::function show", "bbb::method Box.open", "bbb::lambda@8:4", "bbb::aspect seen before@8 for aaa::function f"] {
            COUNT.with(|c| c.set(OBSERVATION_BOUND - 1));
            secret_reveal("Secret(01234567)", function, 8);
            let line = PENDING.with(|p| p.borrow_mut().take()).unwrap();
            COUNT.with(|c| c.set(0));
            assert!(line.contains("src/bbb.ft:8"), "{function}: {line}");
        }
        set_decl_files(&[]);
        set_file("");
    }

    #[test]
    fn indirect_call_sites_nest_and_restore() {
        assert_eq!(call_site(), None);
        let outer = CallSite::enter("outer", 7);
        { let _inner = CallSite::enter("inner", 9); assert_eq!(call_site(), Some(("inner", 9))); }
        assert_eq!(call_site(), Some(("outer", 7)));
        drop(outer);
        assert_eq!(call_site(), None);
    }
}

#[cfg(test)]
mod live_frame_tests {
    use super::*;

    fn held(run: impl FnOnce()) -> String {
        COUNT.with(|c| c.set(OBSERVATION_BOUND - 1));
        run();
        COUNT.with(|c| c.set(0));
        PENDING.with(|p| p.borrow_mut().take()).unwrap()
    }

    #[test]
    fn cleanup_defect_finishes_live_frame_once() {
        let mut active = ObservationFrame::new("Seen", 1, "visit", "main.visit", &[]);
        active.capture("value", "42".into());
        assert_eq!(active.0.lock().unwrap().as_ref().unwrap().fields, vec![("value", "42".into())]);
        let line = held(defect_frames);
        assert!(line.contains("\"outcome\":\"defect\""), "{line}");
        assert!(line.contains("\"function\":\"visit\""), "{line}");
        assert!(active.0.lock().unwrap().is_none());
        active.finish("success");
        assert!(PENDING.with(|p| p.borrow().is_none()));
        assert!(ACTIVE_FRAMES.with(|f| f.borrow().is_empty()));
    }

    #[test]
    fn normal_completion_unregisters_and_capture_replaces() {
        let mut active = ObservationFrame::new("Seen", 1, "visit", "main.visit", &[]);
        active.capture("value", "1".into());
        active.capture("value", "2".into());
        assert_eq!(active.0.lock().unwrap().as_ref().unwrap().fields, vec![("value", "2".into())]);
        let line = held(|| active.finish("success"));
        assert!(line.contains("\"outcome\":\"success\""));
        assert!(ACTIVE_FRAMES.with(|f| f.borrow().is_empty()));
    }

    #[test]
    fn suspended_other_task_is_not_completed_by_current_defect() {
        let active = ObservationFrame::new("Seen", 1, "other", "main.other", &[]);
        ACTIVE_FRAMES.with(|f| f.borrow_mut().last_mut().unwrap().0 = "other#1".into());
        defect_frames();
        assert!(active.0.lock().unwrap().is_some());
        drop(active);
        assert!(ACTIVE_FRAMES.with(|f| f.borrow().is_empty()));
    }
}

#[cfg(test)]
mod completed_result_tests {
    use super::*;
    #[test]
    fn supervisor_failure_has_task_attribution_only_for_supervisor() {
        for source in ["supervisor", "abandoned"] {
            COUNT.with(|c| c.set(OBSERVATION_BOUND - 1));
            report(&Failure::new("probe.bad", "failure"), source);
            let line = PENDING.with(|p| p.borrow_mut().take()).unwrap();
            COUNT.with(|c| c.set(0));
            assert_eq!(line.contains("\"task\":\"main\""), source == "supervisor", "{line}");
        }
    }
}

#[cfg(test)]
mod never_dropped_tests {
    use super::*;

    /// D-1871 (LR 15; X-1274): only a defect's record and the report of a failure escaping `main` pass the bound.
    #[test]
    fn only_the_records_that_end_a_run_are_never_dropped() {
        let defect = vec![("kind", q("defect")), ("class", q("out_of_memory")), ("task", q("main")), ("rule", q("LANG-10-06"))];
        let failure = |by: &str| vec![("kind", q("runtime-failure")), ("code", q("late")), ("reported_by", q(by))];
        assert!(never_dropped(&defect));
        assert!(never_dropped(&failure("main")));
        for by in ["report", "cleanup", "supervisor"] {
            assert!(!never_dropped(&failure(by)), "{by}");
        }
        assert!(!never_dropped(&[("kind", q("log")), ("message", q("main"))]));
    }
}

#[cfg(test)]
pub(crate) mod bound_tests {
    //! The reporter's bound in its one place (`admit`; PROG-NFR-13; D-2090, D-2091).
    use super::*;

    /// This thread's reporter: (records counted, records dropped).
    pub(crate) fn state() -> (usize, usize) {
        (COUNT.with(Cell::get), DROPPED.with(Cell::get))
    }

    /// A fresh reporter on this thread, `n` records already counted.
    pub(crate) fn reset(n: usize) {
        COUNT.with(|c| c.set(n));
        DROPPED.with(|c| c.set(0));
        PENDING.with(|p| p.borrow_mut().take());
        HELD.with(|h| h.borrow_mut().1 = 0);
    }

    /// What `run` writes to standard error on this thread, its output held meanwhile.
    pub(crate) fn written(run: impl FnOnce()) -> Vec<String> {
        let lines = std::rc::Rc::new(RefCell::new(Vec::new()));
        let sink = lines.clone();
        let hold = output::hold(move |item| {
            if let output::Held::Write(Stream::Stderr, bytes) = item {
                sink.borrow_mut().push(String::from_utf8(bytes).unwrap());
            }
        });
        run();
        drop(hold);
        let out = lines.borrow().clone();
        out
    }

    #[test]
    fn admit_counts_holds_and_drops_as_the_interpreter_does() {
        for (counted, kept, admitted, after) in [
            (0, false, Admit::Write, (1, 0)),
            (OBSERVATION_BOUND - 2, false, Admit::Write, (OBSERVATION_BOUND - 1, 0)),
            (OBSERVATION_BOUND - 1, false, Admit::Hold, (OBSERVATION_BOUND, 0)),
            (OBSERVATION_BOUND - 1, true, Admit::Hold, (OBSERVATION_BOUND, 0)),
            (OBSERVATION_BOUND, false, Admit::Drop, (OBSERVATION_BOUND, 2)),
            (OBSERVATION_BOUND, true, Admit::Write, (OBSERVATION_BOUND, 0)),
            (5, true, Admit::Write, (6, 0)),
        ] {
            reset(counted);
            assert_eq!(admit(kept), admitted, "{counted} counted, kept {kept}");
            assert_eq!(state(), after, "{counted} counted, kept {kept}");
        }
        reset(OBSERVATION_BOUND);
        assert_eq!(admit(false), Admit::Drop);
        assert_eq!(admit(false), Admit::Drop);
        assert_eq!(admit(true), Admit::Write);
        assert_eq!(state(), (OBSERVATION_BOUND, 3), "the replaced record counts once, then each dropped one");
        reset(0);
    }

    #[test]
    fn a_nested_kind_field_does_not_pass_the_bound() {
        // a log whose `fields` hold `kind: defect` is a log: past the bound it is dropped and counted (D-2091)
        reset(OBSERVATION_BOUND);
        let out = written(|| log_fields("info", "late", "main", vec![("kind", "defect".to_string())]));
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(state(), (OBSERVATION_BOUND, 2));
        let out = written(|| log_fields("info", "late", "main", vec![("kind", "runtime-failure".to_string()), ("reported_by", "main".to_string())]));
        assert!(out.is_empty(), "{out:?}");
        let out = written(|| log("info", "\"kind\": \"defect\"", "main"));
        assert!(out.is_empty(), "a message that spells the pair is not the record's kind either: {out:?}");
        assert_eq!(state(), (OBSERVATION_BOUND, 4));
        // the records that end a run pass it, uncounted
        let out = written(|| defect("contract_violation", "main"));
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("\"kind\":\"defect\""), "{out:?}");
        let out = written(|| report(&Failure::new("late", "late"), "main"));
        assert_eq!(out.len(), 1);
        assert_eq!(state(), (OBSERVATION_BOUND, 4));
        reset(0);
    }

    #[test]
    fn never_dropped_reads_only_the_top_level_fields() {
        let log = |fields: &str| vec![("kind", q("log")), ("fields", fields.to_string()), ("message", q("m"))];
        assert!(!never_dropped(&log("{\"kind\": \"defect\"}")));
        assert!(!never_dropped(&log("{\"kind\": \"runtime-failure\", \"reported_by\": \"main\"}")));
        assert!(!never_dropped(&[("kind", q("runtime-failure")), ("payload", "{\"reported_by\": \"main\"}".to_string()), ("reported_by", q("report"))]));
        assert!(never_dropped(&[("kind", q("defect"))]));
    }

    /// The bytes `write_event` encodes for these fields, as the stream carries them under `permit-all`.
    fn encoded(schema: &str, fields: &[(&str, &dyn Value)]) -> String {
        let mut bytes = Vec::new();
        write_event(&mut bytes, schema, fields).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_held_event_writes_what_the_event_writes() {
        // pooled work holds an event as its fields' display text; written on the scheduler's thread it is the same
        // record, value for value, and is counted there (D-2090)
        let text = "quote \" and \u{2028} line";
        let owned = String::from("owned");
        let shown = crate::Decimal::parse("1.25d").unwrap();
        let fields: [(&str, &dyn Value); 6] = [("a", &-7i64), ("b", &true), ("c", &text), ("d", &owned), ("e", &Shown(&shown)), ("f", &false)];
        let direct = encoded("Sample", &fields);
        let held = HeldEvent::new("Sample", 2, &["c", "a"], &fields, Some(&["a", "c"]));
        assert_eq!(held.view(|schema, version, order, fields, counted| (encoded(schema, fields), version, order.join(","), counted.map(|c| c.join(",")))), (direct.clone(), 2, "c,a".to_string(), Some("a,c".to_string())));
        assert!(direct.contains("\"a\":\"-7\""), "{direct}");
        assert!(direct.contains("\\u2028"), "{direct}");
        reset(OBSERVATION_BOUND - 2);
        let out = written(|| HeldEvent::new("Sample", 2, &[], &fields, None).write());
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(state(), (OBSERVATION_BOUND - 1, 0), "counted on the thread that writes it");
        reset(0);
    }
}
