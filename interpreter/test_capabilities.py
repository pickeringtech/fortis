"""Deterministic test authority, separate from the live host adapters (LR 14, X-817)."""
import os
from tempfile import TemporaryDirectory
from interpreter.values import Capability, ListVal, VOID, FortisError
from interpreter.intrinsics import TimestampVal, temporary_parent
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
    ('environment', 'get'): lambda it, c, a: passed(a[0]),
}


# The variables `fortis test --env NAME` passes to every test's Environment (LR 14; X-1407): names only, each read
# from the process's environment when a test asks for it. Every other name is absent, as before.
PASSED_NAMES: list = []


def pass_environment(names):
    PASSED_NAMES[:] = list(dict.fromkeys(names))


def passed_variables() -> dict:
    """The passed variables that are set: what `Config.load` reads from a test's Environment."""
    return {n: os.environ[n] for n in PASSED_NAMES if n in os.environ}


def passed(name):
    from interpreter.intrinsics import SecretVal
    value = passed_variables().get(name)
    return None if value is None else SecretVal(value)


SUPPLIED: list = []       # the capabilities of the test running now, whose folders a signal removes too (D-2174)


def close_supplied():
    for supplied in list(SUPPLIED):
        supplied.close()


class Supplied:
    def __init__(self, params, seed):
        self.params, self.seed = params, seed
        self.values, self.folders = {}, []
        SUPPLIED.append(self)
        try:
            for name, kind in params:
                state = {}
                if kind == 'Clock': state['frozen'] = TimestampVal(0)
                elif kind == 'Random': state['seed'] = seed
                elif kind == 'Console': state['lines'] = []
                elif kind == 'FileSystem':
                    try:
                        folder = TemporaryDirectory(prefix='fortis-test-', dir=temporary_parent())
                        self.folders.append(folder)
                        state['root'] = os.path.realpath(folder.name)     # a root is canonical (X-1238)
                    except OSError:
                        state['root'] = None
                elif kind == 'Network': state['loopback'] = True      # serves and connects on loopback only (R13, X-932)
                elif kind != 'Environment': raise FortisError('unsupported test capability: ' + kind)
                self.values[name] = TestCapability(kind[0].lower() + kind[1:], state=state)
        except BaseException:
            self.close()
            raise

    def close(self):
        if self in SUPPLIED:
            SUPPLIED.remove(self)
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
