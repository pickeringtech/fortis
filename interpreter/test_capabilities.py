"""Deterministic test authority, separate from the live host adapters (LR 14, X-817)."""
from tempfile import TemporaryDirectory
from interpreter.values import Capability, ListVal, VOID, FortisError
from interpreter.intrinsics import TimestampVal
from interpreter.executor import SleepVal, DefectSignal


class TestCapability(Capability):
    pass


class TestSleep(SleepVal):
    def __init__(self, clock, ns):
        super().__init__(ns)
        self.clock = clock
        self.done = False

    def advance(self):
        if self.done:
            raise FortisError('test sleep awaited twice')
        self.done = True
        ns = self.clock.state['frozen'].ns + max(0, self.ns)
        if ns > 2**63 - 1:
            raise DefectSignal('numeric.overflow')
        self.clock.state['frozen'] = TimestampVal(ns)


def printed(it, cap, args):
    return ListVal(list(cap.state['lines']))


def print_line(it, cap, args):
    cap.state['lines'].append(args[0])
    return VOID



METHODS = {
    ('console', 'print'): print_line,
    ('clock', 'sleep'): lambda it, c, a: TestSleep(c, a[0].ns),
    ('environment', 'get'): lambda it, c, a: None,
}


class Supplied:
    def __init__(self, params, seed):
        self.params, self.seed = params, seed
        self.values, self.folders = {}, []
        try:
            for name, kind in params:
                state = {}
                if kind == 'Clock': state['frozen'] = TimestampVal(0)
                elif kind == 'Random': state['seed'] = seed
                elif kind == 'Console': state['lines'] = []
                elif kind == 'FileSystem':
                    folder = TemporaryDirectory(prefix='fortis-test-')
                    self.folders.append(folder)
                    state['root'] = folder.name
                elif kind != 'Environment': raise FortisError('unsupported test capability: ' + kind)
                self.values[name] = TestCapability(kind[0].lower() + kind[1:], state=state)
        except BaseException:
            self.close()
            raise

    def close(self):
        for folder in self.folders:
            folder.cleanup()

    def __enter__(self): return self
    def __exit__(self, *args): self.close()

    def evidence(self, status):
        if not self.params: return {}
        kinds = [kind for _, kind in self.params]
        out = {'capabilities': kinds, 'seed': str(self.seed)}
        if 'Clock' in kinds: out['clock'] = '0'
        if status != 'pass':
            for name, kind in self.params:
                if kind == 'Console': out['printed'] = list(self.values[name].state['lines'])
        return out
