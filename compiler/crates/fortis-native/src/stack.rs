//! The call-depth guarantee natively (Language Reference 10.8; X-1285, X-1299; D-1918, D-1976): every activation
//! counts, and the 2,001st live one in a task is the `stack_exhaustion` defect, as on the interpreter and the VM.
//!
//! Every lowered function, method, closure, cleanup and test body that is an activation enters through [`enter`]
//! (an `async` one through [`enter_async`], whose count belongs to the task that polls it). The guard's drop runs
//! after the body's last call, so no call is in tail position and the optimiser never turns unbounded recursion into
//! a loop that would run for ever.
//!
//! The program runs on a thread of its own ([`run`]) whose stack the build sizes for `CALL_DEPTH` activations of the
//! program's largest frame (`fortis-lower`'s `stack_bytes`), so the count, not the stack, ends a deep recursion.
//! Tasks are polled on that thread, a launched task on top of the task that awaits it. The stack's own bound stays
//! as a backstop: when a frame larger than the build allowed, or tasks nested inside tasks each deep in recursion,
//! would overrun it, the same defect ends the program before the real stack overflows.
//!
//! `launchBlocking` work on a blocking-pool thread (D-1526) runs on a stack of the program thread's size, measures
//! the backstop from its own base, and counts its task's activations from none on that thread ([`own_base`]).

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The live activations every backend gives one task, `main`'s (or a test's body) included, before recursion is a
/// defect (LR 10.8).
pub const CALL_DEPTH: usize = 2000;

/// The stack the backstop keeps free below the program's room: what the runtime's own code (formatting, I/O, a
/// value's display) uses at the innermost activation.
pub const RESERVE: usize = 1 << 20;

/// The room a program that never called [`run`] gets (a unit test of the runtime): below the 8 MiB default
/// main-thread stack.
const DEFAULT_ROOM: usize = 7 << 20;

/// The least stack [`run`] gives a program.
pub const MIN_STACK: usize = 64 << 20;

thread_local! {
    /// the live activations of the task running now; the executor swaps each task's count in while it polls it
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    /// the address of the program's stack top, at its entry (0: not recorded)
    static BASE: Cell<usize> = const { Cell::new(0) };
    /// the stack below `BASE` the program may use before the backstop raises the defect
    static ROOM: Cell<usize> = const { Cell::new(DEFAULT_ROOM) };
}

/// The stack [`run`] gave the program's thread (0: not called), which each blocking-pool thread gets too.
static STACK: AtomicUsize = AtomicUsize::new(0);

/// The stack a blocking-pool thread is given: the program thread's, or, where [`run`] was not called (a unit test of
/// the runtime), the 8 MiB default main-thread stack, whose room is `DEFAULT_ROOM`.
pub fn pool_stack() -> usize {
    match STACK.load(Ordering::Relaxed) {
        0 => DEFAULT_ROOM + RESERVE,
        bytes => bytes,
    }
}

/// A blocking-pool thread of `bytes` of stack starts: the room its work's backstop allows.
pub(crate) fn pool_thread(bytes: usize) {
    ROOM.set(bytes.saturating_sub(RESERVE));
}

#[inline(always)]
fn here() -> usize {
    let marker = 0u8;
    std::hint::black_box(&marker) as *const u8 as usize
}

/// Run the program `f` on a thread whose stack is `bytes` (at least [`MIN_STACK`]), reserved lazily by the
/// platform, and wait for it. A program that cannot get its stack is refused before it runs.
pub fn run(bytes: usize, f: impl FnOnce() + Send) {
    let bytes = bytes.max(MIN_STACK);
    STACK.store(bytes, Ordering::Relaxed);
    std::thread::scope(|s| {
        let program = std::thread::Builder::new().name("main".into()).stack_size(bytes).spawn_scoped(s, move || {
            ROOM.set(bytes - RESERVE);
            f()
        });
        match program {
            Ok(h) => {
                if let Err(panic) = h.join() {
                    std::panic::resume_unwind(panic);
                }
            }
            Err(e) => {
                eprintln!("the program cannot start: its stack of {bytes} bytes (LR 10.8) cannot be reserved: {e}");
                std::process::exit(fortis_runtime::failure::EXIT_DEFECT);
            }
        }
    });
}

/// Record the program's stack base (at its entry).
#[inline(never)]
pub fn init() {
    fortis_runtime::output::install_panic_drain();
    BASE.set(here());
    DEPTH.set(0);
}

/// A blocking-pool thread's work starts: the backstop measures from this thread's own stack, and its task's live
/// activations count from none here (LR 10.8; D-1526), until the guard is dropped.
#[inline(never)]
pub(crate) fn own_base() -> OwnBase {
    OwnBase { base: BASE.replace(here()), depth: DEPTH.replace(0) }
}

pub(crate) struct OwnBase {
    base: usize,
    depth: usize,
}

impl Drop for OwnBase {
    fn drop(&mut self) {
        BASE.set(self.base);
        DEPTH.set(self.depth);
    }
}

/// The guard of one activation of a synchronous function: its count ends with it.
pub struct Depth(());

impl Drop for Depth {
    #[inline(always)]
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get().saturating_sub(1));
    }
}

/// The backstop: the program's stack below its base is past its room.
#[inline(always)]
pub fn check() {
    let base = BASE.get();
    let h = here();
    if base > h && base - h > ROOM.get() {
        exhausted();
    }
}

#[inline(always)]
fn count() {
    let d = DEPTH.get();
    if d >= CALL_DEPTH {
        exhausted();
    }
    DEPTH.set(d + 1);
    check();
}

/// An activation of a synchronous function, method, closure, cleanup or test body starts: past `CALL_DEPTH` live
/// ones in the task it is the defect.
#[inline(always)]
pub fn enter() -> Depth {
    count();
    Depth(())
}

/// The guard of one activation of an `async` function, held in its future: its count belongs to the task that
/// polled it first, which may be suspended, or gone, when the future is dropped.
pub struct TaskDepth {
    task: usize,
}

impl Drop for TaskDepth {
    fn drop(&mut self) {
        if crate::task::depth_owner() == self.task {
            DEPTH.set(DEPTH.get().saturating_sub(1));
        } else {
            crate::task::release_depth(self.task);
        }
    }
}

/// An activation of an `async` function starts, when its future is first polled, in the task polling it.
#[inline(always)]
pub fn enter_async() -> TaskDepth {
    count();
    TaskDepth { task: crate::task::depth_owner() }
}

/// Put `depth` in as the running task's count, and give back the count it replaces (the executor, as it switches
/// to a task and back).
#[inline]
pub fn swap_depth(depth: usize) -> usize {
    DEPTH.replace(depth)
}

/// The running task's live activations.
pub fn depth() -> usize {
    DEPTH.get()
}

#[cold]
#[inline(never)]
fn exhausted() -> ! {
    crate::defect("stack_exhaustion")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nest(n: usize) -> usize {
        let _d = enter();
        if n == 0 {
            depth()
        } else {
            nest(n - 1)
        }
    }

    #[test]
    fn each_activation_counts_and_its_end_takes_it_back() {
        run(MIN_STACK, || {
            init();
            assert_eq!(nest(0), 1);
            assert_eq!(nest(CALL_DEPTH - 1), CALL_DEPTH);
            assert_eq!(depth(), 0);
        });
    }

    #[test]
    fn a_swapped_count_is_the_task_s_own() {
        run(MIN_STACK, || {
            init();
            let _outer = enter();
            let saved = swap_depth(5);
            assert_eq!(nest(0), 6);
            assert_eq!(swap_depth(saved), 5);
            assert_eq!(depth(), 1);
        });
    }

    #[test]
    fn the_program_s_thread_has_the_stack_it_asked_for() {
        // 2,000 activations of a 64 KiB frame fit in a 512 MiB stack (an unoptimised frame copies it), and the
        // backstop stays quiet
        fn big(n: usize) -> usize {
            let _d = enter();
            let frame = std::hint::black_box([n as u8; 64 << 10]);
            if n == 0 { frame[0] as usize } else { big(n - 1) + frame[1] as usize }
        }
        run(512 << 20, || {
            init();
            assert_eq!(big(CALL_DEPTH - 1), (1..CALL_DEPTH).map(|n| n as u8 as usize).sum::<usize>());
        });
    }
}
