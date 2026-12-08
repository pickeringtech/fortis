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

/// Output written on a thread that holds it: native blocking-pool work (D-1526) hands what it writes to its
/// scheduler, which releases it on the executor's thread at the point of the program's logical schedule.
pub enum Held { Write(Stream, Vec<u8>), Work(Box<dyn FnOnce() + Send>) }
type Holder = Box<dyn FnMut(Held)>;
thread_local! { static HOLDER: std::cell::RefCell<Option<Holder>> = const { std::cell::RefCell::new(None) }; }
/// While alive, this thread's output goes to the holder instead of the writer.
pub struct Hold(Option<Holder>);
pub fn hold(holder: impl FnMut(Held) + 'static) -> Hold {
    Hold(HOLDER.with(|h| h.borrow_mut().replace(Box::new(holder))))
}
impl Drop for Hold {
    fn drop(&mut self) { let previous = self.0.take(); HOLDER.with(|h| *h.borrow_mut() = previous); }
}
/// Whether the thread holds its output; the item is made only then.
fn held(item: impl FnOnce() -> Held) -> bool {
    HOLDER.with(|h| match h.borrow_mut().as_mut() { Some(holder) => { holder(item()); true } None => false })
}
/// Release held output in its order, as if it were written now.
pub fn release(item: Held) {
    match item { Held::Write(stream, bytes) => write(stream, &bytes), Held::Work(job) => work(job) }
}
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
    if held(|| Held::Write(stream, bytes.to_vec())) { return; }
    if let Some(output) = current_output() { output.write(stream, bytes.to_vec(), !is_executor()); }
    else { sink(stream, bytes); }
}
pub fn line(stream: Stream, text: &str) {
    if held(|| { let mut bytes = Vec::with_capacity(text.len() + 1); bytes.extend_from_slice(text.as_bytes()); bytes.push(b'\n'); Held::Write(stream, bytes) }) { return; }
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
    let mut job = Some(job);
    if held(|| Held::Work(Box::new(job.take().unwrap()))) { return; }
    let job = job.unwrap();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn a_held_thread_hands_its_output_to_the_holder_in_order_and_release_replays_it() {
        let held = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = held.clone();
        let guard = hold(move |item| sink.borrow_mut().push(item));
        line(Stream::Stdout, "one");
        write(Stream::Stderr, b"two");
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ran.clone();
        work(move || flag.store(true, std::sync::atomic::Ordering::SeqCst));
        drop(guard);
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "held work waits for its release");
        let items: Vec<Held> = held.borrow_mut().drain(..).collect();
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[0], Held::Write(Stream::Stdout, b) if b == b"one\n"));
        assert!(matches!(&items[1], Held::Write(Stream::Stderr, b) if b == b"two"));
        // released under another holder, the items arrive as they were written
        let again = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = again.clone();
        let outer = hold(move |item| sink.borrow_mut().push(item));
        for item in items {
            release(item);
        }
        drop(outer);
        let again = again.borrow();
        assert!(matches!(&again[0], Held::Write(Stream::Stdout, b) if b == b"one\n"));
        assert!(matches!(&again[1], Held::Write(Stream::Stderr, b) if b == b"two"));
        assert!(matches!(&again[2], Held::Work(_)));
    }

    #[test]
    fn hold_restores_the_previous_holder() {
        let outer_items = Rc::new(std::cell::Cell::new(0));
        let count = outer_items.clone();
        let outer = hold(move |_| count.set(count.get() + 1));
        {
            let _inner = hold(|_| {});
            line(Stream::Stdout, "inner");
        }
        line(Stream::Stdout, "outer");
        drop(outer);
        assert_eq!(outer_items.get(), 1);
    }
}
