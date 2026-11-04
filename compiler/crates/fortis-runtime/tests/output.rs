//! X-813: the sink may stop, but executor work must continue.
use fortis_runtime::output::{Output, Stream};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

#[test]
fn held_sink_does_not_stop_executor_and_preserves_stream_order() {
    let (entered, entering) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let seen = bytes.clone();
    let mut first = true;
    let output = Arc::new(Output::new(move |stream, data| {
        if first {
            first = false;
            entered.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(10)).expect("test releases sink");
        }
        seen.lock().unwrap().push((stream, data.to_vec()));
    }));
    output.write(Stream::Stdout, b"before\n".to_vec(), false);
    entering.recv_timeout(Duration::from_secs(10)).expect("sink entered");
    let (done, completed) = mpsc::channel();
    let executor = output.clone();
    let task = std::thread::spawn(move || {
        executor.write(Stream::Stderr, b"record\n".to_vec(), false);
        executor.write(Stream::Stdout, b"after\n".to_vec(), false);
        done.send(()).unwrap(); // another task can now complete while the sink is held
    });
    let progressed = completed.recv_timeout(Duration::from_secs(10));
    release.send(()).unwrap();
    task.join().unwrap();
    output.flush();
    progressed.expect("executor output never waits for the sink");
    assert_eq!(*bytes.lock().unwrap(), vec![(Stream::Stdout, b"before\n".to_vec()),
        (Stream::Stderr, b"record\n".to_vec()), (Stream::Stdout, b"after\n".to_vec())]);
}

#[test]
fn synchronous_writes_are_acknowledged_and_flush_is_a_barrier() {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let seen = bytes.clone();
    let output = Output::new(move |_, data| seen.lock().unwrap().extend_from_slice(data));
    output.write(Stream::Stdout, b"a".to_vec(), true);
    assert_eq!(*bytes.lock().unwrap(), b"a");
    output.write(Stream::Stderr, b"b".to_vec(), false);
    output.flush();
    assert_eq!(*bytes.lock().unwrap(), b"ab");
}
