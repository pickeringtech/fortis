//! X-813: one ordered stdout/stderr writer, outside every executor.
//! The unbounded submission queue never waits for the sink. Synchronous callers
//! wait for acknowledgement, so only executor work can accumulate queued bytes.
#![forbid(unsafe_code)]
use std::cell::Cell;
use std::io::Write;
use std::sync::{mpsc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream { Stdout, Stderr }
type Ack = Option<mpsc::SyncSender<()>>;
enum Message {
    Write(Stream, Vec<u8>, Ack),
    Work(Box<dyn FnOnce() + Send>, Ack),
    Flush(mpsc::SyncSender<()>),
}
pub struct Output { sender: mpsc::Sender<Message> }
impl Output {
    pub fn new(mut sink: impl FnMut(Stream, &[u8]) + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new().name("fortis-output".into()).spawn(move || {
            while let Ok(message) = receiver.recv() {
                let ack = match message {
                    Message::Write(stream, bytes, ack) => { sink(stream, &bytes); ack }
                    Message::Work(work, ack) => { work(); ack }
                    Message::Flush(ack) => Some(ack),
                };
                if let Some(ack) = ack { let _ = ack.send(()); }
            }
        }).expect("start output writer");
        Self { sender }
    }
    pub fn write(&self, stream: Stream, bytes: Vec<u8>, wait: bool) {
        self.submit(wait, |ack| Message::Write(stream, bytes, ack));
    }
    fn work(&self, work: impl FnOnce() + Send + 'static, wait: bool) {
        self.submit(wait, |ack| Message::Work(Box::new(work), ack));
    }
    fn submit(&self, wait: bool, message: impl FnOnce(Ack) -> Message) {
        if wait {
            let (tx, rx) = mpsc::sync_channel(0);
            if self.sender.send(message(Some(tx))).is_ok() { let _ = rx.recv(); }
        } else { let _ = self.sender.send(message(None)); }
    }
    pub fn flush(&self) {
        let (tx, rx) = mpsc::sync_channel(0);
        if self.sender.send(Message::Flush(tx)).is_ok() { let _ = rx.recv(); }
    }
}

static OUTPUT: OnceLock<Output> = OnceLock::new();
thread_local! { static EXECUTOR: Cell<usize> = const { Cell::new(0) }; }
fn sink(stream: Stream, bytes: &[u8]) {
    match stream {
        Stream::Stdout => { let mut out = std::io::stdout().lock(); let _ = out.write_all(bytes); let _ = out.flush(); }
        Stream::Stderr => { let mut out = std::io::stderr().lock(); let _ = out.write_all(bytes); let _ = out.flush(); }
    }
}
/// Marks the physical executor thread, including synchronous helpers called by it.
/// Pool work modelled on this same thread must use the non-waiting path too.
pub struct Executor;
impl Executor {
    pub fn enter() -> Self {
        EXECUTOR.with(|n| n.set(n.get() + 1));
        Self
    }
}
impl Drop for Executor { fn drop(&mut self) { EXECUTOR.with(|n| n.set(n.get() - 1)); } }
pub fn is_executor() -> bool { EXECUTOR.with(|n| n.get() != 0) }
fn current_output() -> Option<&'static Output> {
    if is_executor() { Some(OUTPUT.get_or_init(|| Output::new(sink))) } else { OUTPUT.get() }
}
pub fn write(stream: Stream, bytes: &[u8]) {
    if let Some(output) = current_output() { output.write(stream, bytes.to_vec(), !is_executor()); }
    else { sink(stream, bytes); }
}
pub fn line(stream: Stream, text: &str) {
    if let Some(output) = current_output() {
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes()); bytes.push(b'\n');
        output.write(stream, bytes, !is_executor());
    } else {
        match stream {
            Stream::Stdout => { let mut out = std::io::stdout().lock(); let _ = writeln!(out, "{text}"); let _ = out.flush(); }
            Stream::Stderr => { let mut out = std::io::stderr().lock(); let _ = writeln!(out, "{text}"); }
        }
    }
}
/// Policy channels may name a pipe or /dev/stderr as well as a regular file.
pub fn work(job: impl FnOnce() + Send + 'static) {
    if let Some(output) = current_output() { output.work(job, !is_executor()); } else { job(); }
}
/// Called only at a stopped executor's process boundary, including failure exits.
pub fn flush() { if let Some(output) = OUTPUT.get() { output.flush(); } }
/// Drain even while an outer runtime boundary unwinds.
pub struct Drain;
impl Drop for Drain { fn drop(&mut self) { flush(); } }

/// A panic stops executor work. Preserve Rust's hook bytes and exit status, but
/// first drain all previously submitted output (also for panic=abort builds).
pub fn install_panic_drain() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            flush();
            previous(info);
        }));
    });
}
