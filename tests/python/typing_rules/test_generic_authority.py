"""Generic connection loans carry authority only through a real Authority bound."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.decls import check_source
from checker.typer import Typer


def check(test, data, expect):
    records, dc = check_source(LIB, data["source"], "authority.ft")
    test.assertEqual(records, [])
    sig = dc.table.decls["probe"].sig
    dc.tparam_bounds = {}
    for name, interface in sig.where:
        dc.tparam_bounds.setdefault(name, set()).add(interface.interface_key())
    typer = Typer(dc)
    test.assertEqual(typer.is_authority(sig.params[0][1]), expect["authority"])
    test.assertEqual(bool(typer.authority_params(sig)), expect["authority"])
    keys = set(expect.get("receiver", ["T"] if expect["authority"] else []))
    test.assertEqual(typer.receiver_authorities(sig.params[0][1]), keys)
    test.assertEqual(typer.receiver_authority_keys(sig.params[0][1]), keys)
    test.assertEqual(typer.authority_keys(sig), keys if expect["authority"] else set())


class GenericAuthority(unittest.TestCase):
    pass


table_tests(GenericAuthority, "data/generic_authority.json", check)
