"""The heap of a process that runs one `fortis` command (D-2239).

Before a command's program runs, the process builds structures that live until it ends: the parsed core library, the
checked module, the loaded declarations. Python's cyclic garbage collector traverses every one of them at each full
collection and again when the process ends, which cost about half of the CPU of `fortis run` on a small program. Once
such a structure is built, `settle` moves every object that exists into the collector's permanent generation, which
it never traverses: an object still referenced is freed as before when its references go, and only cyclic garbage
made while the command was preparing is kept until the process ends.

Settling is on only in a `fortis check|run|test|effects` process (bin/fortis enables it) and only until the program
starts running (bin/fortis disables it first): nothing the program makes is ever settled, so its values, finalizers
included, are collected exactly as before. A process that checks or runs many programs (the conformance tools, the
unit suite) never enables it.

Any process, those included, settles the first build of each long-lived structure (`settle_first`: the core library's
signature modules, its parsed bodies) as long as no interpreter has been made in it: a full collection first, so every
finalizer of garbage made until then runs as a collection would run it, then the survivors are settled (in a `fortis`
command's process, where settling is on, it settles as `settle` does). No program value exists before an interpreter
does."""
import gc

_STATE = {"enabled": False, "started": False, "settled": set()}


def enable() -> None:
    _STATE["enabled"] = True


def disable() -> None:
    """The program is about to run: settle nothing more."""
    _STATE["enabled"] = False


def enabled() -> bool:
    return _STATE["enabled"]


def settle() -> None:
    """Move every object that now exists out of the collector's sight, when settling is on."""
    if _STATE["enabled"]:
        gc.freeze()


def interpreter_made() -> None:
    """An interpreter exists now, and with it a program's values may: `settle_first` settles nothing more."""
    _STATE["started"] = True


def settle_first(what: str) -> None:
    """The first build of `what` in this process, before any interpreter: collect, then settle what survives. A
    `fortis` command's process, where settling is on, settles as `settle` does, with no collection first."""
    if _STATE["started"] or what in _STATE["settled"]:
        return
    _STATE["settled"].add(what)
    if not _STATE["enabled"]:
        gc.collect()
    gc.freeze()
