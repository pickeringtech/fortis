"""LR 4.8: the stability promise's check refuses any removal or change of what the release's baseline holds, and
allows additions (X-1329). Each variant here attacks the rule from another side."""
import copy
import json
import os
import tempfile
import unittest
from unittest.mock import patch

import support  # noqa: F401  (puts conformance/tools on the path)
import stability_check as sc

SOURCE = """\
export enum Mode derive Equatable {
  Fast
  Slow(reason: String), Stuck
  func label(self) String {
    "mode"
  }
}
export class Box {
  export size: Int = 1   // a comment that is no part of the surface
  label: String
  export func area(self) Int {
    if self.size > 0 { self.size } else { 0 }
  }
}
export error Missing {
  code: "box.missing"
  payload { name: String, line: Int }
  message: "no ${name} at ${line}"
}
export mixin Sized {
  func size(self) Int { 1 }
}
export trusted pure func make(size: Int) Box
"""


def changed(source, old, new):
    assert old in source, old
    return source.replace(old, new)


class Members(unittest.TestCase):
    def members(self, source, kind, line):
        return sc.members(kind, source.split("\n"), line)

    def test_what_a_head_does_not_show(self):
        self.assertEqual(self.members(SOURCE, "enum", 1), {"variants": ["Fast", "Slow(reason: String)", "Stuck"]})
        self.assertEqual(self.members(SOURCE, "class", 8), {"fields": ["export size: Int = 1", "label: String"]})
        self.assertEqual(self.members(SOURCE, "error", 15), {"error": 'code: "box.missing" payload { name: String, line: Int }'})
        self.assertEqual(set(self.members(SOURCE, "mixin", 20)), {"whole"})
        self.assertEqual(self.members(SOURCE, "func", 23), {})

    def test_a_message_and_a_comment_may_change(self):
        reworded = changed(SOURCE, 'message: "no ${name} at ${line}"', 'message: "nothing called ${name} (line ${line})"')
        self.assertEqual(self.members(reworded, "error", 15), self.members(SOURCE, "error", 15))
        recommented = changed(SOURCE, "// a comment that is no part of the surface", "// another")
        self.assertEqual(self.members(recommented, "class", 8), self.members(SOURCE, "class", 8))

    def test_each_member_change_is_seen(self):
        for kind, line, old, new in (("enum", 1, "  Fast\n", ""), ("enum", 1, "Slow(reason: String)", "Slow(reason: Int)"),
                                     ("class", 8, "export size: Int = 1", "export size: Int = 2"), ("class", 8, "  label: String\n", ""),
                                     ("error", 15, '"box.missing"', '"box.absent"'), ("error", 15, "line: Int", "line: Int, column: Int"),
                                     ("mixin", 20, "{ 1 }", "{ 2 }")):
            self.assertNotEqual(self.members(changed(SOURCE, old, new), kind, line), self.members(SOURCE, kind, line), (kind, old))

    def test_braces_in_strings_do_not_end_a_body(self):
        source = 'export error E {\n  code: "a.b"\n  message: "{ unbalanced"\n}\nexport func after() Int\n'
        self.assertEqual(len(sc.declaration_text(source.split("\n"), 1)), 4)


def decl(head, kind="func", **extra):
    return dict({"kind": kind, "head": head, "failures": None, "contracts": [], "aspects": []}, **extra)


SURFACE = {
    "fortis.text": {"package": "fortis", "version": "1.0"},
    "fortis.text graphemes": decl("trusted pure func graphemes(text: StringView) Int"),
    "fortis.text Builder": decl("class Builder", kind="class", fields=[]),
    "fortis.text Builder.append": decl("trusted func append(editable self, text: StringView)", kind="method"),
    "fortis.http.server": {"package": "fortis.http", "version": "1.0"},
    "fortis.http.server get": decl("aspect get(path: String)", kind="aspect", whole="00"),
}


class Surface(unittest.TestCase):
    def problems(self, new):
        return sc.compare_surface(SURFACE, new)

    def test_unchanged_and_grown(self):
        grown = dict(SURFACE, **{"fortis.text words": decl("pure func words(text: StringView) List[String]"),
                                 "fortis.text Builder.clear": decl("func clear(editable self)", kind="method")})
        self.assertEqual(self.problems(copy.deepcopy(SURFACE)), [])
        self.assertEqual(self.problems(grown), [])
        self.assertEqual(sc.additions("surface", SURFACE, grown), 2)

    def test_a_removal_or_a_change_is_refused(self):
        variants = {
            "an export removed": lambda s: s.pop("fortis.text graphemes"),
            "a required parameter added": lambda s: s["fortis.text graphemes"].update(head="trusted pure func graphemes(text: StringView, n: Int) Int"),
            "a modifier dropped": lambda s: s["fortis.text graphemes"].update(head="trusted func graphemes(text: StringView) Int"),
            "a method removed": lambda s: s.pop("fortis.text Builder.append"),
            "a failure added": lambda s: s["fortis.text Builder.append"].update(failures={"identities": ["E"], "open": False}),
            "a contract dropped": lambda s: s["fortis.text graphemes"].update(contracts=["bounded"]),
            "a field removed": lambda s: s["fortis.text Builder"].update(fields=["x: Int"]),
            "a module removed": lambda s: [s.pop(k) for k in [k for k in s if k.startswith("fortis.text")]],
            "a kit's aspect rewritten at the same version": lambda s: s["fortis.http.server get"].update(whole="01"),
        }
        for name, change in variants.items():
            new = copy.deepcopy(SURFACE)
            change(new)
            self.assertTrue(self.problems(new), name)

    def test_a_coercion_mark_adds_a_use(self):
        """LR 8.5 (X-1413): marking a function `coercion` lets a parameter name it and implies `pure`, so the head
        with the mark, and without the `pure` it implies, is the same surface; dropping a modifier is still a change."""
        marked = copy.deepcopy(SURFACE)
        marked["fortis.text graphemes"].update(head="trusted coercion func graphemes(text: StringView) Int")
        self.assertEqual(self.problems(marked), [])
        self.assertEqual(sc.without_coercion("trusted noalloc coercion func trim(text: StringView) StringView from text"),
                         "trusted pure noalloc func trim(text: StringView) StringView from text")
        dropped = copy.deepcopy(SURFACE)
        dropped["fortis.text graphemes"].update(head="coercion func graphemes(text: StringView) Int")
        self.assertTrue(self.problems(dropped))

    def test_a_field_with_an_initialiser_after_the_others_is_growth(self):
        """X-1408: HttpLimits gains `fileBytes: Int<0..1073741824>? = null`; a field without one, or before another, is a change."""
        base = dict(SURFACE, **{"fortis.text Builder": decl("class Builder", kind="class", fields=["export size: Int = 0"])})
        def with_fields(fields):
            new = copy.deepcopy(base)
            new["fortis.text Builder"]["fields"] = fields
            return sc.compare_surface(base, new)
        self.assertEqual(with_fields(["export size: Int = 0", "export limit: Int? = null"]), [])
        self.assertTrue(with_fields(["export size: Int = 0", "export limit: Int"]))
        self.assertTrue(with_fields(["export limit: Int? = null", "export size: Int = 0"]))
        self.assertTrue(with_fields(["export size: Int = 1", "export limit: Int? = null"]))

    def test_a_parameter_with_a_default_after_an_aspects_last_is_growth(self):
        """X-1417: the HTTP aspect gains `scopes: List[String]? = null` after `observe:`; a parameter without a default,
        or before another, or an aspect changed besides, is a change."""
        head = "aspect http[R](method: HttpMethod, path: StringView, observe: ObservationSchema? = null,)"
        base = dict(SURFACE, **{"fortis.http.server http": decl(head, kind="aspect", whole="aa")})
        def with_head(new_head, whole="aa"):
            new = copy.deepcopy(base)
            new["fortis.http.server http"]["head"] = new_head
            new["fortis.http.server http"]["whole"] = whole
            return sc.compare_surface(base, new)
        self.assertEqual(with_head(head.replace("null,)", "null, scopes: List[String]? = null,)")), [])
        self.assertTrue(with_head(head.replace("null,)", "null, scopes: List[String]?,)")))
        self.assertTrue(with_head(head.replace("method:", "scopes: List[String]? = null, method:")))
        self.assertTrue(with_head(head.replace("null,)", "null, scopes: List[String]? = null,)"), whole="bb"))
        self.assertTrue(with_head(head.replace("observe: ObservationSchema? = null,", "")))

    def test_a_kits_major_version_may_break_and_a_core_modules_never(self):
        new = copy.deepcopy(SURFACE)
        new["fortis.http.server get"]["whole"] = "01"
        new["fortis.http.server"]["version"] = "2.0"
        self.assertEqual(self.problems(new), [])
        new["fortis.http.server"]["version"] = "1.1"
        self.assertTrue(self.problems(new))
        new = copy.deepcopy(SURFACE)
        new.pop("fortis.text graphemes")
        new["fortis.text"]["version"] = "2.0"
        self.assertTrue(self.problems(new))

    def test_a_failure_set_narrowed_by_a_written_bound_is_allowed(self):
        """LR 4.4's compatible change 2 (X-1401): a `fails` bound written where there was none closes an open set, and
        a set may narrow, in a core module as in a kit, with no exception listed."""
        old = dict(SURFACE, **{"fortis.text width": decl("trusted pure try func width(text: StringView) Int", failures={"identities": [], "open": True}),
                               "fortis.text pad": decl("pure try func pad(text: StringView) String", failures={"identities": ["A", "B"], "open": False})})
        new = copy.deepcopy(old)
        new["fortis.text width"].update(head="trusted pure try func width(text: StringView) Int fails TextIndex",
                                        failures={"identities": ["TextIndex"], "open": False})
        new["fortis.text pad"].update(failures={"identities": ["A"], "open": False})
        self.assertEqual(sc.compare_surface(old, new), [])
        where = dict(old, **{"fortis.text sorted": decl("pure try func sorted[T](xs: List[T]) List[T] where T implements Comparable", failures={"identities": [], "open": True})})
        grown = copy.deepcopy(where)
        grown["fortis.text sorted"].update(head="pure try func sorted[T](xs: List[T]) List[T] fails A where T implements Comparable",
                                           failures={"identities": ["A"], "open": False})
        self.assertEqual(sc.compare_surface(where, grown), [])

    def test_a_bound_removed_changed_or_widened_is_refused(self):
        """Only a bound written where there was none, and only a set that narrows: everything else about failures is
        a change (LR 4.4, 4.8; X-1401)."""
        bounded = decl("trusted pure try func width(text: StringView) Int fails TextIndex", failures={"identities": ["TextIndex"], "open": False})
        old = dict(SURFACE, **{"fortis.text width": bounded})
        variants = {
            "a bound removed": dict(head="trusted pure try func width(text: StringView) Int", failures={"identities": [], "open": True}),
            "a bound changed": dict(head="trusted pure try func width(text: StringView) Int fails Other", failures={"identities": ["Other"], "open": False}),
            "a bound widened": dict(head="trusted pure try func width(text: StringView) Int fails TextIndex, Other", failures={"identities": ["Other", "TextIndex"], "open": False}),
            "a set widened": dict(failures={"identities": ["Other", "TextIndex"], "open": False}),
            "a set opened": dict(failures={"identities": ["TextIndex"], "open": True}),
            "a bound and another change": dict(head="trusted pure try func width(text: StringView, n: Int) Int fails TextIndex"),
            "a contract changed beside it": dict(contracts=["bounded"]),
        }
        for name, change in variants.items():
            new = copy.deepcopy(old)
            new["fortis.text width"].update(change)
            self.assertTrue(sc.compare_surface(old, new), name)
        opened = dict(SURFACE, **{"fortis.text width": decl("trusted pure try func width(text: StringView) Int", failures={"identities": [], "open": True})})
        new = copy.deepcopy(opened)
        new["fortis.text width"].update(head="trusted pure try func width(text: StringView, n: Int) Int fails TextIndex", failures={"identities": ["TextIndex"], "open": False})
        self.assertTrue(sc.compare_surface(opened, new), "a bound written with another change")
        self.assertFalse(sc.narrowed_failures(None, {"identities": [], "open": False}))
        self.assertTrue(sc.narrowed_failures({"identities": ["A", "B"], "open": True}, {"identities": ["A"], "open": True}))
        self.assertFalse(sc.narrowed_failures({"identities": ["A"], "open": True}, {"identities": ["A", "B"], "open": True}))

    def test_the_kit_a_module_belongs_to(self):
        versions = {"fortis": "1.0", "fortis.http": "1.0", "fortis.security": "1.0", "fortis.codec": "1.0"}
        self.assertEqual([sc.kit_of(m, versions) for m in ("fortis.http.server", "fortis.security.sessions", "fortis.codec.json", "fortis.numeric.math")],
                         ["fortis.http", "fortis.security", "fortis.codec", "fortis"])

    def test_the_live_compatibility_set_is_read(self):
        versions = sc.kit_versions()
        self.assertEqual(versions.get("fortis"), "1.0")
        self.assertIn("fortis.http", versions)
        self.assertNotIn("otlp", versions)


class Versions(unittest.TestCase):
    """X-1341 (v1.0 review round 2, claude 2): a kit's change is allowed only by a strictly greater integer major
    version; a version deleted, unreadable or lowered is itself a change."""

    def kit_changed(self, version, package="fortis.http"):
        new = copy.deepcopy(SURFACE)
        new["fortis.http.server get"]["whole"] = "01"
        new["fortis.http.server"].update(version=version, package=package)
        return sc.compare_surface(SURFACE, new)

    def test_only_a_greater_major_allows_a_change(self):
        for version in ("2.0", "2", "3.1.4", "10.0"):
            self.assertEqual(self.kit_changed(version), [], version)
        for version in (None, "", "1.0", "1.9", "0.9", "0", "1", "v2.0", "2.x", "two", "-2.0", "2.0-beta", " 2.0"):
            self.assertTrue(self.kit_changed(version), version)

    def test_a_vanished_or_lowered_version_is_a_change(self):
        for version, want in ((None, "is gone or unreadable"), ("", "is gone or unreadable"), ("1.x", "is gone or unreadable"),
                              ("0.9", "is lowered to 0.9"), ("1.0.0", None), ("1.1", None)):
            new = copy.deepcopy(SURFACE)
            new["fortis.http.server"]["version"] = version
            found = [w for subj, w in sc.compare_surface(SURFACE, new) if subj == "surface fortis.http.server"]
            if want is None:
                self.assertEqual(found, [], version)
            else:
                self.assertTrue(found and want in found[0], (version, found))

    def test_a_module_moved_to_another_package(self):
        self.assertTrue(self.kit_changed("2.0", package="fortis.web"))
        new = copy.deepcopy(SURFACE)
        new["fortis.http.server"]["package"] = "fortis.web"
        self.assertTrue(any("its package" in w for _, w in sc.compare_surface(SURFACE, new)))

    def test_version_of(self):
        self.assertEqual([sc.version_of(v) for v in ("1.0", "2", "1.2.3", None, "", "1.x", "v1")], [(1, 0), (2,), (1, 2, 3), None, None, None, None])


class TextMembers(unittest.TestCase):
    """X-1341 (codex 4): every constant and conversion of a type is on the surface with its visibility, which
    `fortisc view --decls` does not report."""
    SOURCE = """\
export enum Colour {
  Red
  Green
  export const count = 2
  export const limit: Int = 10
  const shown = 1
  export const many = List.of(
    1,
    2)

  export convert to Int(self) => 1
  export try convert to Text(owned self) {
    return "c"
  }
}
"""

    def members(self, source):
        return dict(sc.text_members(source.split("\n"), 1))

    def test_constants_and_conversions(self):
        m = self.members(self.SOURCE)
        self.assertEqual(m["count"], {"kind": "const", "head": "export const count = 2", "exported": True})
        self.assertEqual(m["limit"]["head"], "export const limit: Int = 10")
        self.assertEqual(m["shown"], {"kind": "const", "head": "const shown = 1", "exported": False})
        self.assertEqual(m["many"]["head"], "export const many = List.of( 1, 2)")
        self.assertEqual(m["convert to Int"], {"kind": "conversion", "head": "export convert to Int(self)", "exported": True})
        self.assertEqual(m["convert to Text"]["head"], "export try convert to Text(owned self)")
        self.assertEqual(len(m), 6)

    def test_each_change_is_seen(self):
        base = self.members(self.SOURCE)
        for old, new in (("export const count = 2\n", ""), ("count = 2", "count = 3"), ("export const limit", "const limit"),
                         ("limit: Int", "limit: Int32"), ("export convert to Int(self) => 1\n", ""), ("export convert to Int", "convert to Int"),
                         ("convert to Int(self)", "convert to Int(owned self)"), ("export try convert", "export convert"), ("    2)", "    3)")):
            self.assertNotEqual(self.members(changed(self.SOURCE, old, new)), base, old)

    def test_a_conversions_body_may_change(self):
        self.assertEqual(self.members(changed(self.SOURCE, "=> 1", "=> 2")), self.members(self.SOURCE))
        self.assertEqual(self.members(changed(self.SOURCE, 'return "c"', 'return "colour"')), self.members(self.SOURCE))

    def test_the_diff_fixture_is_refused(self):
        # codex 4: conformance/diff/enum-members removes Colour.count, changes Colour.limit, makes Colour.shown private
        # and removes a conversion; every one is a problem, and the private constant added is an addition
        if not os.path.exists(sc.FORTISC):
            self.skipTest("no fortisc")
        flat = lambda side: dict({"m": {"package": "fortis", "version": "1.0"}},
                                 **{f"m {k}": v for k, v in sc.module_surface(os.path.join(sc.ROOT, "conformance/diff/enum-members", side, "colours.ft")).items()})
        old, new = flat("old"), flat("new")
        found = dict(sc.compare_surface(old, new))
        self.assertEqual(sorted(found), ["surface m Colour.convert to Int", "surface m Colour.count", "surface m Colour.limit", "surface m Colour.shown"])
        self.assertIn("exported true is now false", found["surface m Colour.shown"])
        self.assertEqual(sc.additions("surface", old, new), 1)

    def test_a_methods_visibility_is_on_the_surface(self):
        # codex 4: Money.add's `exported` made false changed nothing on the surface
        decls = [{"name": "Money", "member_of": None, "declaration": "class", "exported": True, "head": "class Money", "line": 1, "failures": None},
                 {"name": "add", "member_of": "Money", "declaration": "method", "exported": True, "head": "func add(self) Money", "line": 2, "failures": None}]
        os.makedirs(os.path.join(sc.ROOT, "build", "tests"), exist_ok=True)
        with tempfile.NamedTemporaryFile("w", suffix=".ft", dir=os.path.join(sc.ROOT, "build", "tests"), delete=False, encoding="utf-8", newline="") as fh:
            fh.write("export class Money {\n  export func add(self) Money { self }\n}\n")
        try:
            before = sc.module_surface(fh.name, decls)
            decls[1]["exported"] = False
            after = sc.module_surface(fh.name, decls)
        finally:
            os.unlink(fh.name)
        self.assertEqual((before["Money.add"]["exported"], after["Money.add"]["exported"]), (True, False))
        self.assertTrue(sc.compare_surface({"m": {"package": "fortis"}, "m Money.add": before["Money.add"]},
                                           {"m": {"package": "fortis"}, "m Money.add": after["Money.add"]}))


class Environment(unittest.TestCase):
    """X-1341 (codex 7): the surface is the same in every environment. A toolchain root the module is not under made
    `fortisc view` read a core module as a single program, so `Money.add` failed with `CurrencyMismatch@<single>/main`
    where the baseline holds `CurrencyMismatch`."""

    def test_the_view_runs_with_this_tree_as_its_root(self):
        with patch.dict(os.environ, {"FORTIS_ROOT": "/nowhere", "FORTIS_EDITION": "2", "FORTIS_TEST_EDITION": "2", "OTHER": "kept"}):
            env = sc.view_env()
        self.assertEqual(env["FORTIS_ROOT"], os.path.realpath(sc.ROOT))
        self.assertEqual(sorted(k for k in env if k.startswith("FORTIS_")), ["FORTIS_ROOT"])
        self.assertEqual(env["OTHER"], "kept")

    def test_a_core_module_read_as_a_program_is_refused(self):
        decls = [{"name": "add", "member_of": None, "declaration": "func", "exported": True, "head": "try func add() Int", "line": 1,
                  "failures": {"identities": ["CurrencyMismatch@<single>/main"], "open": True}}]
        with self.assertRaises(RuntimeError):
            sc.module_surface(os.path.join(sc.ROOT, "library", "fortis", "money.ft"), decls)

    def test_the_surface_is_the_same_under_any_caller_root(self):
        if not os.path.exists(sc.FORTISC):
            self.skipTest("no fortisc")
        money = os.path.join(sc.ROOT, "library", "fortis", "money.ft")
        want = sc.module_surface(money)
        # its written bound (X-1401): the standard package's names, never a single program's
        self.assertEqual(want["Money.add"]["failures"], {"identities": ["CurrencyMismatch", "NumericOverflow"], "open": False})
        for root in (os.path.join(sc.ROOT, "compiler", ".."), os.path.join(sc.ROOT, "build"), "/"):
            with patch.dict(os.environ, {"FORTIS_ROOT": root}):
                self.assertEqual(sc.module_surface(money), want, root)


class Codes(unittest.TestCase):
    OLD = {"E-NAM-001": {"class": "Names and modules (E-NAM)", "rules": ["LANG-04-03", "LANG-04-08"]}}

    def test_refused_and_allowed(self):
        self.assertEqual(sc.compare_codes(self.OLD, {"E-NAM-001": {"class": "Names and modules (E-NAM)", "rules": ["LANG-04-03", "LANG-04-08", "LANG-04-11"]},
                                                     "E-NAM-099": {"class": "Names and modules (E-NAM)", "rules": []}}), [])
        for new in ({}, {"E-NAM-001": {"class": "Type (E-TYP)", "rules": ["LANG-04-03", "LANG-04-08"]}},
                    {"E-NAM-001": {"class": "Names and modules (E-NAM)", "rules": ["LANG-04-03"]}}):
            self.assertTrue(sc.compare_codes(self.OLD, new), new)

    def test_read_from_the_agent_page(self):
        with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False, dir=os.path.join(sc.ROOT, "build"), encoding="utf-8", newline="") as fh:
            fh.write("# Codes\n\n## Syntax (E-SYN)\n\n| Code | Rule | LR |\n|---|---|---|\n| E-SYN-000 | LANG-03-02, LANG-09-04 | LR 3.2 |\n"
                     "| `W-LNT-001` | - | LR 11 |\n\n## Types (E-TYP)\n\n| E-TYP-040 | LANG-06-01 (most) | LR 6 |\n")
        try:
            with patch.object(sc, "CODES", fh.name):
                self.assertEqual(sc.codes(), {"E-SYN-000": {"class": "Syntax (E-SYN)", "rules": ["LANG-03-02", "LANG-09-04"]},
                                              "W-LNT-001": {"class": "Syntax (E-SYN)", "rules": []},
                                              "E-TYP-040": {"class": "Types (E-TYP)", "rules": ["LANG-06-01"]}})
        finally:
            os.unlink(fh.name)

    def test_every_live_code_is_read(self):
        live = sc.codes()
        self.assertIn("E-NAM-001", live)
        self.assertIn("LANG-04-11", live["E-NAM-001"]["rules"])


SCHEMA = {"type": "object", "required": ["code", "line"], "properties": {
    "code": {"type": "string", "pattern": "^E-[A-Z]+-[0-9]{3}$"}, "line": {"type": "integer", "minimum": 1},
    "severity": {"enum": ["error", "warning"]}, "kind": {"const": "guarantee"},
    "edits": {"type": "array", "items": {"type": "object", "required": ["file"], "properties": {"file": {"type": "string"}}}}},
    "allOf": [{"if": {"properties": {"class": {"const": "Type"}}}, "then": {"properties": {"fields": {"required": ["expected_type"]}}}}]}


class Schemas(unittest.TestCase):
    def flat(self, schema, keys=("schema", "name")):
        out = {f"d.json {p}": f for p, f in sc.schema_paths(schema).items()}
        out["fortis.project/v1 project.py"] = list(keys)
        return out

    def test_additions_are_allowed(self):
        grown = copy.deepcopy(SCHEMA)
        grown["properties"]["note"] = {"type": "string"}
        grown["properties"]["severity"]["enum"].append("note")
        grown["required"].append("note")
        grown["allOf"].insert(0, {"if": {"properties": {"class": {"const": "Syntax"}}}, "then": {"properties": {"fields": {"required": ["found_token"]}}}})
        self.assertEqual(sc.compare_schemas(self.flat(SCHEMA), self.flat(grown, ("schema", "name", "edition"))), [])

    def test_a_removal_or_a_change_is_refused(self):
        variants = {
            "a property removed": lambda s: s["properties"].pop("line"),
            "a type changed": lambda s: s["properties"]["line"].update(type="string"),
            "a pattern changed": lambda s: s["properties"]["code"].update(pattern="^E-.*$"),
            "a value dropped from an enumeration": lambda s: s["properties"]["severity"].update(enum=["error"]),
            "a constant changed": lambda s: s["properties"]["kind"].update(const="change"),
            "a required field made optional": lambda s: s.update(required=["code"]),
            "a nested item's field removed": lambda s: s["properties"]["edits"]["items"]["properties"].pop("file"),
            "a class's required field dropped": lambda s: s["allOf"][0]["then"]["properties"]["fields"].update(required=[]),
            # grok 4 (v1.0 round 2): a fact either side states is compared (X-1341)
            "a pattern added": lambda s: s["properties"]["line"].update(pattern="^[0-9]+$"),
            "a type removed": lambda s: s["properties"]["line"].pop("type"),
            "a constant added": lambda s: s["properties"]["code"].update(const="E-SYN-001"),
            "a minimum lowered": lambda s: s["properties"]["line"].update(minimum=0),
            "a minimum removed": lambda s: s["properties"]["line"].pop("minimum"),
            "a maximum added": lambda s: s["properties"]["line"].update(maximum=10),
            "a minLength changed": lambda s: s["properties"]["code"].update(minLength=3),
            "a maxLength added": lambda s: s["properties"]["code"].update(maxLength=9),
            "a format added": lambda s: s["properties"]["code"].update(format="uri"),
            "an enumeration added": lambda s: s["properties"]["code"].update(enum=["E-SYN-001"]),
        }
        for name, change in variants.items():
            new = copy.deepcopy(SCHEMA)
            change(new)
            self.assertTrue(sc.compare_schemas(self.flat(SCHEMA), self.flat(new)), name)

    def test_a_manifest_key_removed(self):
        self.assertTrue(sc.compare_schemas(self.flat(SCHEMA), self.flat(SCHEMA, ("schema",))))

    def test_both_manifest_readers_are_read(self):
        keys = sc.manifest_keys()
        self.assertEqual(len(keys), 2)
        for reader, names in keys.items():
            self.assertIn("edition", names, reader)


class Corpus(unittest.TestCase):
    OLD = {"PRG-a": ["accept", "x1"], "PRG-b": ["execute", "x2"], "PKG-c": ["reject", "x3"]}

    def test_refused_and_allowed(self):
        self.assertEqual(sc.compare_corpus(self.OLD, dict(self.OLD, **{"PRG-d": ["accept", "x4"]})), [])
        for name, new in (("removed", {k: v for k, v in self.OLD.items() if k != "PRG-a"}), ("verdict", dict(self.OLD, **{"PRG-a": ["reject", "x1"]})),
                          ("output", dict(self.OLD, **{"PRG-b": ["execute", "x9"]})), ("codes", dict(self.OLD, **{"PKG-c": ["reject", "x0"]}))):
            self.assertTrue(sc.compare_corpus(self.OLD, new), name)

    def test_the_expectation_not_the_text(self):
        live = sc.corpus()
        self.assertEqual(live["PRG-eff_noalloc_ok"][0], "accept")
        self.assertIn(live["PKG-edition.twice"][0], ("reject",))


class Baseline(unittest.TestCase):
    def test_exceptions_allow_a_named_change(self):
        with tempfile.TemporaryDirectory(dir=os.path.join(sc.ROOT, "build")) as base:
            for part in sc.PARTS:
                with open(sc.baseline_path(part, base), "w", encoding="utf-8", newline="") as fh:
                    fh.write(sc.dump({"PRG-a": ["accept", "x1"]} if part == "corpus" else {}))
            current = {"surface": {}, "codes": {}, "schemas": {}, "corpus": {"PRG-a": ["reject", "x1"]}}
            with patch.object(sc, "frozen_problems", lambda base=None: []):
                problems, allowed, _ = sc.check(current, base)
                self.assertEqual([s for s, _ in problems], ["corpus PRG-a"])
                with open(os.path.join(base, "exceptions.json"), "w", encoding="utf-8", newline="") as fh:
                    json.dump({"exceptions": [{"subject": "corpus PRG-a", "id": "X-0", "reason": "a soundness fix"}]}, fh)
                problems, allowed, _ = sc.check(current, base)
                self.assertEqual((problems, [s for s, _ in allowed]), ([], ["corpus PRG-a"]))

    def test_a_missing_baseline_is_refused(self):
        with tempfile.TemporaryDirectory(dir=os.path.join(sc.ROOT, "build")) as base:
            # the missing files alone: once v1.0.0 is tagged, the frozen baseline has findings of its own here (D-2282)
            with patch.object(sc, "frozen_problems", lambda base=None: []):
                problems, _, _ = sc.check({p: {} for p in sc.PARTS}, base)
            self.assertEqual(len([s for s, _ in problems if s.startswith("baseline")]), 4)
            with patch.object(sc, "frozen_problems", lambda base=None: [("baseline x", "differs from the tag's")]):
                self.assertIn(("baseline x", "differs from the tag's"), sc.check({p: {} for p in sc.PARTS}, base)[0])

    def test_frozen_once_tagged(self):
        with patch.object(sc, "tagged", lambda tag=sc.TAG: True):
            self.assertEqual(sc.write(os.path.join(sc.ROOT, "build", "never-written")), 1)
        self.assertFalse(os.path.exists(os.path.join(sc.ROOT, "build", "never-written")))

    def test_exceptions_only_grow_once_tagged(self):
        old = json.dumps({"about": "a", "exceptions": [{"subject": "corpus PRG-a", "id": "X-0", "reason": "r"}]})
        grown = json.dumps({"about": "a", "exceptions": [{"subject": "corpus PRG-a", "id": "X-0", "reason": "r"},
                                                         {"subject": "corpus PRG-b", "id": "Q8", "reason": "s"}]})
        self.assertTrue(sc.exceptions_grown(old, grown))
        self.assertTrue(sc.exceptions_grown(old, old))
        self.assertFalse(sc.exceptions_grown(grown, old))                                   # one removed
        self.assertFalse(sc.exceptions_grown(old, grown.replace('"r"', '"changed"')))     # one changed
        self.assertFalse(sc.exceptions_grown(old, grown.replace('"about": "a"', '"about": "b"')))
        self.assertFalse(sc.exceptions_grown(old, "not json"))

    def test_one_entry_per_line(self):
        text = sc.dump({"b": {"y": 1, "x": [2]}, "a": ["accept", "x"]})
        self.assertEqual(text, '{\n"a": ["accept", "x"],\n"b": {"x": [2], "y": 1}\n}\n')
        self.assertEqual(json.loads(text), {"a": ["accept", "x"], "b": {"x": [2], "y": 1}})

    def test_invalid_invocation(self):
        self.assertEqual(sc.main(["--bogus"]), 2)


if __name__ == "__main__":
    unittest.main()
