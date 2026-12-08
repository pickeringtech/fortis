"""Observation activation timing (LR 13, Platform 6.1): real system and monotonic clocks."""
import time
from dataclasses import dataclass


@dataclass(frozen=True)
class Clock:
    unix_ns: int
    monotonic_ns: int

    @classmethod
    def start(cls):
        return cls(max(0, time.time_ns()), time.monotonic_ns())

    def finish(self):
        return self.unix_ns, max(0, time.monotonic_ns() - self.monotonic_ns)
