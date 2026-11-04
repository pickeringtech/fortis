"""Batch oracle for the Rust seeded assignability agreement property."""
import json
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from typing_rules.test_rules import typ
from checker.literals import assignable

if __name__ == '__main__':
    pairs = json.load(sys.stdin)
    json.dump([assignable(None, typ(h), typ(w))[0] for h, w in pairs], sys.stdout)
