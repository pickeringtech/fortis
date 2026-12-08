"""Generate the trusted-operation audit inventory from declarations and shared metadata (X-812).

This is a review/build tool, never part of checking a user's program. The shared checker
probes assert effect lower bounds; this inventory makes every trusted operation reviewable.
"""
import json
from pathlib import Path
import re
import sys
ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT), str(ROOT / "conformance/tools")]
import lexer, names, parser
from conformance.generated.fortis_parser import FortisParser
from checker.decls import DeclChecker
from checker.typer import Typer
from checker import effects
from library_check import MODULES, signatures, registered
PATH = ROOT / "reference/library/intrinsic-audit.json"


def derive():
    lib = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))
    # Route locations are evidence pointers, not a claim that text search proves their effects.
    routes = {}
    for backend, directories in {
        "vm": ("compiler/crates/fortis-vm/src",),
        "native": ("compiler/crates/fortis-lower/src",),
    }.items():
        rows = []
        for directory in directories:
            for path in sorted((ROOT / directory).rglob("*.rs")):
                for line, text in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                    for key in re.findall(r'"([A-Za-z][A-Za-z0-9_.]*)"', text):
                        rows.append((key, path.relative_to(ROOT).as_posix() + ":" + str(line)))   # `/` on every host (D-2200)
        routes[backend] = rows
    operations = []
    for short in MODULES:
        path = "library/fortis/" + short + ".ft"
        # Core-body tree equivalence is checked independently by the runtime
        # startup tests; the audit need not repeat the slower recognition work.
        tree = FortisParser(lexer.lex((ROOT / path).read_text(encoding="utf-8"))).parse("module")
        dc = DeclChecker(lib, path, "fortis." + short, "fortis")
        dc.load(tree)
        typer = Typer(dc)
        for key, row in sorted(signatures(str(ROOT / path)).items()):
            if row["body"] or not row["trusted"]:
                continue
            owner, name = key.split(".", 1) if "." in key else (None, key)
            decl = dc.table.get(owner or name)
            sig = decl.methods[name] if owner else decl.sig
            auth = typer.authority_params(sig)
            summary = effects.library_summary(dc.module_name, owner, name, sig.modifiers,
                owner is not None and dc.implements_core_authority(decl), sig.receiver, sorted(auth))
            operations.append({"module": dc.module_name, "owner": owner, "name": name,
                "modifiers": sorted(sig.modifiers), "receiver": sig.receiver,
                "authority": bool(owner and dc.implements_core_authority(decl)),
                "authority_parameters": sorted(auth), "effects": sorted(summary.effects),
                "footprint": sorted(summary.footprint), "terms": [list(k) for k in sorted(summary.terms)],
                "declaration": path + ":" + str(row["line"]),
                "interpreter_registered": registered(key, sig.receiver is not None),
                "vm_routes": sorted({loc for candidate, loc in routes["vm"] if candidate == key}),
                "native_routes": sorted({loc for candidate, loc in routes["native"] if candidate == key})})
    return {"schema": "fortis.intrinsic-audit/v1", "about": "Generated declaration/metadata inventory; backend routes are review pointers. Shared intrinsic_audit cases and calibrated native probes establish effect lower bounds, not the route search.", "operations": operations}


def main():
    document = derive()
    if "--write" in sys.argv:
        PATH.write_text("{\n  \"schema\": " + json.dumps(document["schema"]) + ",\n  \"about\": " + json.dumps(document["about"]) + ",\n  \"operations\": [\n" + ",\n".join("    " + json.dumps(row) for row in document["operations"]) + "\n  ]\n}\n", encoding="utf-8", newline="")
    elif json.loads(PATH.read_text(encoding="utf-8")) != document:
        raise SystemExit("stale intrinsic inventory: python3 -I checker/intrinsic_audit.py --write")
    print(f"intrinsic audit: {len(document['operations'])} trusted operations")


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    main()
