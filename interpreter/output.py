"""X-813: process-wide ordered output, with no sink wait on executor threads."""
import atexit
from contextlib import contextmanager
from queue import SimpleQueue
import threading


class Output:
    def __init__(self, sink):
        self.queue = SimpleQueue()
        self.sink = sink
        self.error = None
        self.thread = threading.Thread(target=self._run, name='fortis-output', daemon=True)
        self.thread.start()

    def _run(self):
        while True:
            item = self.queue.get()
            if item is None:
                return
            stream, text, done = item
            try:
                if stream is not None and self.error is None:
                    self.sink(stream, text)
            except Exception as error:
                self.error = error
            finally:
                if done is not None:
                    done.set()

    def write(self, stream, text, wait=False):
        done = threading.Event() if wait else None
        self.queue.put((stream, text, done))
        if done is not None:
            done.wait()
            if self.error is not None:
                raise self.error

    def flush(self):
        self.write(None, None, wait=True)

    def close(self):
        try:
            self.flush()
        finally:
            self.queue.put(None)
            self.thread.join()


def _sink(stream, text):
    stream.write(text)
    stream.flush()


_output = None
_local = threading.local()
_lock = threading.Lock()


@contextmanager
def executor():
    depth = getattr(_local, 'depth', 0)
    _local.depth = depth + 1
    try:
        yield
    finally:
        _local.depth = depth


def write(stream, text):
    global _output
    if _output is None and getattr(_local, "depth", 0):
        with _lock:
            if _output is None:
                _output = Output(_sink)
    if _output is None:
        _sink(stream, text)
    else:
        _output.write(stream, text, wait=not getattr(_local, 'depth', 0))


def flush():
    if _output is not None:
        _output.flush()


atexit.register(flush)
