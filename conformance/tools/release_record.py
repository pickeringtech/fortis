"""DEL-44 (DW-09): the release-evidence record of Language 1.0, with integrity, attestation and correctness apart.

`python3 -I conformance/tools/release_record.py` writes each acceptance application's resolved contract manifest
(acceptance/<app>/contracts.json) and, in the maintainers' checkout, the release record in the delivery plan, which
the plan's own verifier, sharing no code with this tool, verifies independently. The delivery plan is a maintainers'
planning file: a checkout without it writes the contract manifests and says that it skipped the record.

It establishes, as executed facts:

- **PROG-FND-01**: the core inventory of Programme 2.1 (modules, capability types, runtime inventory, language
  areas) matches the Language Reference's table of contents, the core package's modules and the compatibility set.
- **PROG-FND-05**: every guarantee an acceptance application relies on names its checker, its scope and its trust
  assumptions (the build manifest's transitive trusted operations), in the application's contract manifest.
- **PROG-FND-07**: no kit is installed (the standard library holds only the core package), the core
  conformance results were produced so, and the toolchain has no plugin mechanism (no dynamic loading anywhere).
- **PROG-DEL-05**: the release scope (G0–G3) depends on no G4–G7 unit, and its acceptance runs need no kit.
- **PROG-NFR-16**: every critical or high defect is fixed, or open with a release-blocking review record
  (the delivery plan's safety review) that names its decision.

- **DEL-44 criterion 10** (PROG-PRD-23, editions): both checkers accept a manifest stating `edition: 1` and refuse an
  edition they do not know with E-NAM-001; on each toolchain `migrate` moves a package that states no edition to
  edition 1 (`--check` lists the edit and exits 1, the migration exits 0 and writes `edition: 1`, and `--check` then
  finds nothing, X-1330); the Language Reference fixes edition 1; the migration corpus passes before and after (the
  full tier's `migration` step), and the two-edition fixture is the test-only edition 2 of both checkers' unit tests
  (the owner's Q2, X-1236), run by `unit` and `cargo-test`. Those steps count only from a Linux x86-64 report that
  DW-08 accepts.
- **DW-10**: every open defect that accepts an invalid program, rejects a valid one, makes one module's records
  depend on another's imports or load order, or makes a backend fail on a program the checker accepted, and every
  open security defect (X-1331) (its `kind`, DW10_KINDS), is fixed or carries a review record in the safety review; a
  review whose decision is release-blocking blocks.

and aggregates the other done-when items from their own checks' outputs (plan_check, release results, acceptance
run logs, the matrix, the privilege check, the readability registration and the tier-1 hosts' reports). The
record states `releasable` only when every item holds; otherwise it lists what blocks the release.

**DW-08** reads one report per tier-1 host (X-963, X-1348): Linux x86-64 runs the full tier with `--thorough`, Linux
ARM64 the quick tier with cargo test, and macOS ARM64 the build and cargo test, at the candidate:
the first on GitHub's runners, the other two on the owner's Mac or GitHub's (X-1352). The reports (`gate.py --json`, and for macOS tier1.py's own report.json, from the candidate's release.yml and
tier1.yml artefacts) are put in build/tier1/HOST.json, or as a sharded run's reports in build/tier1/HOST/*.json, for
each HOST of TIER1 (X-1236). macOS's report must be at this commit, of the build mode, with verdict PASS, from that
system and machine, its build and its Cargo tests both passed (judge_build). Each gate report must be at this
commit, of its tier, with verdict PASS, run on that host's system and machine (the report's `host`), not narrowed by
a change plan, and together they must run every step of the tier (gate.tier_steps) and pass it, with the `cargo-test`
and `acceptance-a2` steps passed (X-1330). A step may be skipped only where the host and the tier permit it (the
quick tier's omissions and the facilities the host's system lacks, permitted_skips), with the reason the gate gives
it; so on Linux x86-64's full tier every step passes (X-1340). **DW-11** reads the documentation steps
(`docs`, `docset`, `cite`, `terms`, `site`) from the Linux x86-64 full tier's reports.

**DW-02** holds only for the release's own results (not a `subset` run) at this commit, with a result on every
backend for every fixture linked to a LANG rule as release_results.py finds them in the tree (never the results'
own rows), each at this commit (resolved, never matched as a prefix), with its `expected` and `observed`, on the
fixture as it is now, and each PASS or an accepted refusal (X-1330).
"""
import datetime
import hashlib
import json
import os
import platform
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
OUT = os.path.join(ROOT, "docs", "delivery", "release", "record.json")
APPS = ["a", "a2"]
CORE_MODULES = ["prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex"]
CAPABILITIES = ["FileSystem", "Network", "Clock", "Random", "Environment", "Process", "Supervisor", "Console", "SecretAccess", "RawSql"]
# Programme 2.1's language areas, each with the Language Reference section that defines it
AREAS = {
    "lexical grammar": "3. Lexical structure", "statements": "5. Statements and expressions", "modules and packages": "4. Modules and packages",
    "types and refinements": "6. Types", "ownership with lexical loans": "7. Ownership", "linear outcomes": "10. Outcomes and failures",
    "the closed effect set": "11. Effects and contracts", "synchronous defer, async/await, scope": "12. Cleanup, async and concurrency",
    "the observation schema head": "13. Observation schemas and statements", "the core runtime inventory": "15. Core runtime inventory",
}
# each guarantee a declaration can carry: (checker, scope)
GUARANTEES = {
    "pure": ("effect checker (fortis-types effects; E-EFF-001…)", "transitive: the function and everything it calls (11.3)"),
    "noalloc": ("effect checker, then the plan-compatibility step at build (E-EFF-030)", "transitive: the function and everything it calls (11.3, 11.4)"),
    "try": ("obligation checker (E-OBL): every outcome is consumed exactly once", "every caller (10.2)"),
    "async": ("the core executor's contract (12.3) and the loan checker across suspension points", "the function and the tasks it launches"),
    "recovers": ("obligation checker: no failure escapes", "the function (10.5)"),
    "trusted": ("none: a trusted claim is an assumption, listed under trust", "the function"),
    "contract": ("contract checker (11.5)", "transitive: the function and everything it calls"),
    "refinement": ("interval domain at compile time; validation where it cannot prove (6.3, E-REF)", "the value's type, wherever it flows"),
    "view": ("ownership checker: the view's loan cannot outlive its origin (7.6, E-OWN)", "the caller's block"),
    "owned": ("ownership checker: the argument is moved and the caller cannot use it again (7.1, E-OWN)", "the call"),
    "observe": ("observation checker: required fields assigned before each exit (13, E-OBS)", "the function's exits"),
}
# X-963, X-1348: each tier-1 host and what verifies it at the candidate, a tier of the gate or `build` (tier1.py's build
# and Cargo tests); their reports are read from TIER1_DIR. Windows is no tier-1 host.
TIER1 = {"linux-x86_64": "full", "linux-arm64": "quick", "macos-arm64": "build"}
TIER1_DIR = os.path.join(ROOT, "build", "tier1")
TIER1_STEPS = ("cargo-test", "acceptance-a2")
# the system and machine each tier-1 host's gate report must name (gate.py's `host`, from Python's platform module)
TIER1_HOSTS = {"linux-x86_64": ("Linux", ("x86_64", "AMD64")), "macos-arm64": ("Darwin", ("arm64", "aarch64")),
               "windows-x86_64": ("Windows", ("AMD64", "x86_64")), "linux-arm64": ("Linux", ("aarch64", "arm64"))}
BACKENDS = ("interpreter", "vm", "native")
# DW-11: the documentation set's conformance report and citation check (DEL-49), from the full tier
DOC_STEPS = ("docs", "docset", "cite", "terms", "site")
# DW-10: the defect kinds it names, each with the clause of the criterion it falls under
DW10_KINDS = {
    "soundness": "accepts an invalid program", "false-acceptance": "accepts an invalid program",
    "false-rejection": "rejects a valid program", "false rejection": "rejects a valid program",
    "record-order": "makes records depend on another module's imports or load order",
    "loud-refusal": "a backend fails on an accepted program", "native-refusal": "a backend fails on an accepted program",
    "backend-fails": "a backend fails on an accepted program", "wrong-result": "a backend fails on an accepted program",
    "wrong result": "a backend fails on an accepted program", "crash": "a backend fails on an accepted program",
    "lost-failure": "a backend fails on an accepted program", "hang": "a backend fails on an accepted program",
    "backends-disagree": "a backend fails on an accepted program", "backends disagree": "a backend fails on an accepted program",
    # an open security record breaks a guarantee the platform states (X-343): judged with the rest (X-1331)
    "security": "breaks a guarantee the platform states",
}
# the decisions a review of a defect that is not fixed may carry (docs/delivery/tools/safety_review.py)
OPEN_DECISIONS = ("release-blocking", "accepted")
BASELINE_TRUST = ["the generated crate is #![forbid(unsafe_code)] Rust checked by rustc (natively)", "the fortis-native runtime crate and the Rust standard library",
                  "the development VM's own checks (on the VM)", "the host adapters behind each capability the entry receives"]


def shown(p):
    """`p` relative to ROOT with `/`, as the record names a file on every host (D-2200); on Windows, a file on another
    drive than the checkout by its absolute path, with `/`."""
    try:
        return os.path.relpath(p, ROOT).replace(os.sep, "/")
    except ValueError:
        return os.path.abspath(p).replace(os.sep, "/")


def sha_file(p):
    return hashlib.sha256(open(p, "rb").read()).hexdigest()


def sha_tree(d):
    """The digest of the files under `d`: each one's relative path, with `/`, and its bytes, in the order of those
    paths, so a tree has one digest on every host (D-2200)."""
    h = hashlib.sha256()
    for base, dirs, files in sorted(os.walk(d), key=lambda w: w[0][len(d):].replace(os.sep, "/")):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(base, f)
            h.update(os.path.relpath(p, d).replace(os.sep, "/").encode())
            h.update(open(p, "rb").read())
    return h.hexdigest()


def library_packages(library):
    """The packages the standard library's folder holds: its directories (its README is no package)."""
    return sorted(d for d in os.listdir(library) if os.path.isdir(os.path.join(library, d)))


def load(rel):
    p = os.path.join(ROOT, rel)
    return json.load(open(p, encoding="utf-8")) if os.path.exists(p) else None


def run(cmd, timeout=3600, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", cwd=ROOT, timeout=timeout, **kw)
    return r.returncode, r.stdout, r.stderr


def contract_manifest(app):
    """The guarantees of one acceptance application, each with its checker, scope and trust assumptions."""
    src = os.path.join(ROOT, "acceptance", app)
    _, so, _ = run([FORTISC, "view", "--decls", "--json", os.path.join("acceptance", app, "src")])
    decls = [json.loads(l) for l in so.splitlines() if l.startswith("{")]
    exe = os.path.join(ROOT, "build", "release-record", app)
    os.makedirs(os.path.dirname(exe), exist_ok=True)
    code, so, se = run([FORTISC, "build", "--format", "json", "--out", exe, os.path.join("acceptance", app)], timeout=1800)
    manifest = json.load(open(exe + ".build.json", encoding="utf-8")) if code == 0 and os.path.exists(exe + ".build.json") else {}
    trust = {t["operation"]: t for t in manifest.get("trust", [])}
    functions = manifest.get("functions", {})
    out = []
    for d in decls:
        if d["declaration"] not in ("func", "class"):
            continue
        head = d["head"]
        kinds = [m for m in d["modifiers"] if m in GUARANTEES]
        kinds += ["contract"] * bool(d["contracts"])
        kinds += ["refinement"] * bool(re.search(r"\bInt<[^>]*>", head))
        kinds += ["view"] * bool(re.search(r"\)\s*\S.*\bfrom\b", head) or "alias " in head)
        kinds += ["owned"] * bool(re.search(r"\bowned\b", head))
        kinds += ["observe"] * any(a.startswith("@observe") for a in d.get("aspects", []))
        if not kinds:
            continue
        name = f"{d['member_of']}.{d['name']}" if d.get("member_of") else d["name"]
        t = next((v for k, v in trust.items() if k.endswith("::" + name.replace(".", "::")) or k.endswith("." + name) or k.endswith("::" + d["name"])), None)
        f = next((v for k, v in functions.items() if k.endswith("::" + name.replace(".", "::")) or k.endswith("." + name) or k.endswith("::" + d["name"])), None)
        out.append({
            # fortisc names a file it found under a directory with the host's separator: the manifest, with `/`
            "declaration": name, "file": d["path"].replace(os.sep, "/"), "line": d["line"], "head": head,
            "guarantees": [{"kind": k, "checker": GUARANTEES[k][0], "scope": GUARANTEES[k][1]} for k in dict.fromkeys(kinds)],
            "contracts": d["contracts"],
            "effects": (f or {}).get("effects"), "authorities": (f or {}).get("authorities"),
            "trust": {"baseline": BASELINE_TRUST, "operations": (t or {}).get("assumptions", []), "trusted_effects": (t or {}).get("trusted_effects", [])},
        })
    doc = {"schema": "fortis.contracts/v1", "application": app, "rule": "PROG-FND-05", "build_manifest": shown(exe + ".build.json") if manifest else None,
           "built": code == 0, "guarantees": out}
    json.dump(doc, open(os.path.join(src, "contracts.json"), "w", encoding="utf-8", newline=""), indent=1)
    return doc


def host_reports(host, tier1_dir=None):
    """The gate reports of one tier-1 host: build/tier1/HOST.json, or a sharded run's build/tier1/HOST/*.json."""
    tier1_dir = tier1_dir or TIER1_DIR
    one = os.path.join(tier1_dir, host + ".json")
    many = os.path.join(tier1_dir, host)
    paths = [one] if os.path.isfile(one) else sorted(os.path.join(many, f) for f in os.listdir(many) if f.endswith(".json")) if os.path.isdir(many) else []
    out = []
    for p in paths:
        try:
            with open(p, encoding="utf-8") as fh:
                out.append(json.load(fh))
        except (OSError, ValueError):
            out.append({"verdict": f"unreadable ({shown(p)})"})
    return out


def report_steps(reports):
    """Each step's status over a host's reports (a sharded run's steps are spread over its shards, and a split step's
    parts, `name[i/n]`, count together: the step passes only when every part ran and passed; a skipped part is a part
    not passed, since the gate never skips one part of a step, X-1340)."""
    steps, parts = {}, {}
    for r in reports:
        for st in r.get("steps", []):
            name = str(st.get("step"))
            if "[" in name:
                parts.setdefault(name.split("[")[0], {})[name] = st.get("status") if parts.get(name.split("[")[0], {}).get(name) != "pass" else "pass"
            elif steps.get(name) != "pass":
                steps[name] = st.get("status")
    for base, got in parts.items():
        want = {f"{base}[{i}/{n}]" for n in {int(p.split("/")[1].rstrip("]")) for p in got} for i in range(1, n + 1)}
        bad = sorted(p for p in want if got.get(p) != "pass")
        steps[base] = "pass" if not bad else f"{len(bad)} of {len(want)} parts not passed ({', '.join(bad[:3])})"
    return steps


# the platform each tier-1 host's gate runs on (Python's sys.platform), whose omissions gate.platform_skip names
HOST_PLATFORM = {"linux-x86_64": "linux", "macos-arm64": "darwin", "windows-x86_64": "win32", "linux-arm64": "linux"}


def permitted_skips(host, tier):
    """The steps a tier-1 host's report may skip, each with the reason the gate writes for it (X-1340): the quick
    tier's omissions (gate.QUICK_SKIPS) and the operating-system facilities the host lacks (gate.platform_skip). Any
    other step of the tier must run and pass: on Linux x86-64's full tier, every one."""
    sys.path.insert(0, HERE)
    import gate  # noqa: E402
    out = {}
    if tier == "quick":
        out.update({n: f"quick tier: {why}" for n, why in gate.QUICK_SKIPS.items()})
    plat = HOST_PLATFORM.get(host)
    for n in sorted(set(gate.WINDOWS_SKIPS) | set(gate.NON_LINUX_SKIPS)):
        why = gate.platform_skip(n, host=plat) if plat else None
        if why and n not in out:
            out[n] = f"platform {plat}: {why}"
    # the PostgreSQL server the `postgres` step needs: another host may lack it, Linux x86-64 may not (X-1407, P-D17)
    if plat and host != "linux-x86_64" and "postgres" not in out:
        import postgres_server  # noqa: E402
        out["postgres"] = postgres_server.SKIP
    return out


def skip_reasons(reports):
    """Each skipped step's reasons over a host's reports: the first line of its tail, as the gate writes it."""
    out = {}
    for r in reports:
        for st in r.get("steps", []):
            if st.get("status") == "skipped":
                tail = st.get("tail")
                why = tail[0] if isinstance(tail, list) and tail and isinstance(tail[0], str) else None
                out.setdefault(str(st.get("step")), set()).add(why)
    return out


def tier_inventory(tier):
    """The steps a tier runs, from the gate itself (X-1330): a host's reports must account for every one."""
    sys.path.insert(0, HERE)
    import gate  # noqa: E402
    return [name for name, _, _ in gate.tier_steps(tier)]


def judge_build(host, reports, head):
    """(holds, detail) for a host verified by the build and the Cargo tests (tier1.py --mode build; X-1348): one report,
    at commit `head`, of that mode, verdict PASS, from the host's system and machine, with both checks passed."""
    if len(reports) != 1:
        return False, f"{host} (build): {len(reports) or 'no'} tier-1 report{'s' if len(reports) > 1 else ''} in {shown(TIER1_DIR)}, not one"
    r, (system, machines), problems = reports[0], TIER1_HOSTS.get(host, (None, ())), []
    if r.get("schema") != "fortis.tier1/v1" or r.get("mode") != "build":
        problems.append(f"a report of the {r.get('mode') or r.get('tier') or 'unknown'} mode")
    if r.get("commit") != head:
        problems.append(f"a report at {str(r.get('commit') or 'no commit')[:12]}, not {head[:12]}")
    if r.get("verdict") != "PASS":
        problems.append(f"verdict {r.get('verdict')}")
    if (r.get("system"), r.get("machine") in machines) != (system, True):
        problems.append(f"a report from {r.get('system') or 'no named system'} {r.get('machine') or ''}".rstrip() + f", not {host}")
    checks = {c.get("check"): c.get("status") for c in r.get("checks", []) if isinstance(c, dict)}
    problems += [f"{need} {checks.get(need, 'not run')}" for need in ("cargo-build", "cargo-test") if checks.get(need) != "pass"]
    return (False, f"{host} (build): " + "; ".join(problems)) if problems else (True, f"{host} (build): PASS, the build and every Cargo test")


def judge_host(host, tier, reports, head, inventory=None):
    """(holds, detail) for one tier-1 host: every report at commit `head`, of `tier` (the full one with --thorough),
    verdict PASS, on the host's system and machine, not narrowed by a change plan; every step of the tier accounted
    for (run and passed, or skipped with its reason), and the steps of TIER1_STEPS passed (X-1330). A `--combine`
    report (no steps) gives its shards' verdict. A host verified by the build alone is judge_build's."""
    if tier == "build":
        return judge_build(host, reports, head)
    if not reports:
        return False, f"{host} ({tier}): no gate report in {shown(TIER1_DIR)}"
    inventory = tier_inventory(tier) if inventory is None else inventory
    system, machines = TIER1_HOSTS.get(host, (None, ()))
    problems = []
    for r in reports:
        combined = "shards" in r and "steps" not in r
        commit = r.get("commit") or (r.get("unit") or {}).get("commit") or ""
        if not combined and commit != head:
            problems.append(f"a report at {commit[:12] or 'no commit'}, not {head[:12]}")
        if r.get("tier") != tier:
            problems.append(f"a report of the {r.get('tier')} tier")
        if tier == "full" and not combined and not r.get("thorough"):
            problems.append("a report without --thorough")
        if r.get("verdict") != "PASS":
            problems.append(f"verdict {r.get('verdict')}")
        if r.get("plan"):
            problems.append("a report narrowed by a change plan (--changed)")
        if not combined:
            h = r.get("host") or {}
            if (h.get("system"), h.get("machine") in machines) != (system, True):
                problems.append(f"a report from {h.get('system') or 'no named system'} {h.get('machine') or ''}".rstrip() + f", not {host}")
    steps = report_steps(reports)
    missing = [n for n in inventory if n not in steps]
    if missing:
        problems.append(f"{len(missing)} steps of the {tier} tier not run ({', '.join(missing[:6])}{', ...' if len(missing) > 6 else ''})")
    # a skip counts only where the host and the tier permit it, with the gate's reason for it (X-1340): a step skipped
    # elsewhere, or without its reason, is a step not seen to pass
    allowed, reasons = permitted_skips(host, tier), skip_reasons(reports)
    if host == "linux-x86_64" and steps.get("postgres") == "skipped":
        problems.append("the postgres step was skipped: a Linux x86-64 release gate runs fortis.data against a PostgreSQL "
                        "server (FORTIS_POSTGRES_URL, or Docker with postgres:17-alpine; X-1407)")
    unpermitted = [n for n in inventory if steps.get(n) == "skipped" and n not in allowed and n not in TIER1_STEPS]
    if unpermitted:
        problems.append(f"{len(unpermitted)} steps skipped that the {tier} tier on {host} must run ({', '.join(unpermitted[:6])}{', ...' if len(unpermitted) > 6 else ''})")
    unreasoned = [n for n in inventory if steps.get(n) == "skipped" and n in allowed and reasons.get(n) != {allowed[n]}]
    if unreasoned:
        problems.append(f"{len(unreasoned)} steps skipped without the reason the gate gives them ({', '.join(unreasoned[:6])})")
    problems += [f"{n} {steps[n]}" for n in inventory if n in steps and steps[n] not in ("pass", "skipped") and n not in TIER1_STEPS]
    problems += [f"{need} {steps.get(need, 'not run')}" for need in TIER1_STEPS if steps.get(need) != "pass"]
    if problems:
        return False, f"{host} ({tier}): " + "; ".join(dict.fromkeys(problems))
    skipped = sorted(n for n, st in steps.items() if st == "skipped")
    return True, f"{host} ({tier}): PASS, {sum(st == 'pass' for st in steps.values())} steps passed" + (f", skipped {', '.join(skipped)}" if skipped else "")


def dw10(defects, reviews):
    """DW-10: the open defects of DW10_KINDS without a review decision, and those reviewed as release-blocking."""
    named = [d for d in defects if d.get("status") == "open" and d.get("kind") in DW10_KINDS]
    unreviewed = [d["id"] for d in named if reviews.get(d["id"], {}).get("decision") not in OPEN_DECISIONS]
    blocking = [d["id"] for d in named if reviews.get(d["id"], {}).get("decision") == "release-blocking"]
    return named, unreviewed, blocking


def safety(defects, reviews):
    """PROG-NFR-16: the critical and high defects that are not fixed and have no fitting review decision (an open one
    needs release-blocking or accepted; a closed or duplicate one its own), and the open ones whose review decides
    release-blocking (the decision read as written, X-1330)."""
    unfixed = [d for d in defects if d.get("severity") in ("critical", "high") and d.get("status") != "fixed"]
    fits = {"open": OPEN_DECISIONS, "closed": ("closed",), "duplicate": ("duplicate",)}
    unreviewed = [d["id"] for d in unfixed if reviews.get(d["id"], {}).get("decision") not in fits.get(d.get("status"), OPEN_DECISIONS)]
    blocking = [d["id"] for d in unfixed if d.get("status") == "open" and reviews.get(d["id"], {}).get("decision") == "release-blocking"]
    return unreviewed, blocking


def resolve_commit(name, cache={}):
    """The full commit a name resolves to in this repository, or None: an empty, ambiguous or unknown name binds no
    result to the release (X-1330)."""
    if not isinstance(name, str) or not name.strip():
        return None
    if name not in cache:
        code, out, _ = run(["git", "rev-parse", "--verify", "--quiet", f"{name}^{{commit}}"], timeout=60)
        cache[name] = out.strip() if code == 0 and out.strip() else None
    return cache[name]


def accepted_refusal(r, peers, register, reviews, loud):
    """Whether an ACCEPTED result is what the owner's Q5 accepts (X-1235), judged from the register and the review,
    never from the result's word: a loud native refusal (`loud`) of a fixture the VM and the interpreter pass, named by
    an open defect whose review decides `accepted` (X-1340, as the plan's verifier judges it)."""
    d = register.get(r.get("defect"), {})
    named = r.get("id") in d.get("results", {}).get("fixtures", []) and r.get("backend") in d.get("results", {}).get("backends", [])
    return (r.get("backend") == "native" and d.get("status") == "open" and named and reviews.get(d.get("id"), {}).get("decision") == "accepted"
            and bool(loud.search(r.get("observed") or "")) and peers.get("vm", {}).get("status") == "PASS"
            and peers.get("interpreter", {}).get("status") == "PASS")


def dw02(release, head, fixtures, digest=None, resolve=None, defects=None, reviews=None):
    """DW-02 as executed facts (X-1330): (holds, problems). `fixtures` maps each fixture linked to a LANG rule, found
    from the tree (release_results.linked), to its path; each needs a result on every backend, at commit `head`,
    with its expected and observed, on the fixture as it is now, PASS or an accepted refusal. A subset run is never
    the release's results. Every result must be for a linked fixture, at that fixture's path, on a release backend,
    once; a PASS observes what it expects; an ACCEPTED one is a loud native refusal carried by an open defect whose
    review accepts it (`defects`, `reviews`: the register and the safety review by defect), so the record holds only
    what the plan's verifier would (X-1340)."""
    resolve = resolve or resolve_commit
    sys.path.insert(0, HERE)
    from release_results import LOUD  # noqa: E402
    if digest is None:
        from release_results import sha as digest  # noqa: E402
    register = {d.get("id"): d for d in (defects or [])}
    reviews = reviews or {}
    problems = []
    rows = release.get("results", [])
    if "subset" in release:
        problems.append("the results are a subset run")
    if not rows:
        problems.append("there are no results")
    if resolve(release.get("commit")) != head:
        problems.append(f"the results are for {release.get('commit') or 'no commit'}, not {head[:7]}")
    seen, twice = {}, []
    for r in rows:
        key = (r.get("id"), r.get("backend"))
        if key in seen:
            twice.append(f"{key[0]} on {key[1]}")
        seen[key] = r
    unlinked = [f"{k[0]} on {k[1]}" for k in sorted(seen, key=str) if k[0] not in fixtures]
    misplaced = [f"{k[0]} on {k[1]} names {r.get('path')!r}" for k, r in sorted(seen.items(), key=str) if k[0] in fixtures and r.get("path") != fixtures[k[0]]]
    offend = [f"{k[0]} on {k[1]}" for k in sorted(seen, key=str) if k[1] not in BACKENDS]
    unequal = [f"{k[0]} on {k[1]}" for k, r in sorted(seen.items(), key=str) if r.get("status") == "PASS" and r.get("observed") != r.get("expected")]
    peers = {}
    for (fid, be), r in seen.items():
        peers.setdefault(fid, {})[be] = r
    unaccepted = [f"{k[0]} on {k[1]}" for k, r in sorted(seen.items(), key=str)
                  if r.get("status") == "ACCEPTED" and not accepted_refusal(r, peers.get(k[0], {}), register, reviews, LOUD)]
    missing = [f"{fid} on {be}" for fid in sorted(fixtures) for be in BACKENDS if (fid, be) not in seen]
    unbound = [f"{k[0]} on {k[1]}" for k, r in sorted(seen.items(), key=str) if resolve(r.get("commit")) != head]
    unobserved = [f"{k[0]} on {k[1]}" for k, r in sorted(seen.items(), key=str) if not isinstance(r.get("expected"), str) or not isinstance(r.get("observed"), str)]
    shas = {}
    for r in rows:
        if r.get("path") not in shas:
            try:
                shas[r.get("path")] = digest(r["path"])
            except (OSError, KeyError, TypeError, ValueError):
                shas[r.get("path")] = None
    stale = [f"{r.get('id')} on {r.get('backend')}" for r in rows if shas.get(r.get("path")) is None or r.get("sha256") != shas[r.get("path")]]
    failing = [f"{k[0]} on {k[1]}" for k, r in sorted(seen.items(), key=str) if r.get("status") not in ("PASS", "ACCEPTED")]
    for what, keys in (("missing", missing), ("not at this commit", unbound), ("without an expected or observed", unobserved),
                       ("stale or naming no fixture", stale), ("neither PASS nor an accepted refusal", failing),
                       ("given twice", twice), ("for no fixture linked to a LANG rule", unlinked), ("not at their fixture's path", misplaced),
                       ("on no release backend", offend), ("PASS without observing what they expect", unequal),
                       ("ACCEPTED but not a loud native refusal of a fixture the VM and the interpreter pass, carried by an accepted open defect", unaccepted)):
        if keys:
            problems.append(f"{len(keys)} results {what} (first {keys[0]})")
    return not problems, problems


def dw02_counts(rows):
    """Each backend's results counted as the verifier recounts them: pass, known defect, accepted refusal, fail."""
    by = {}
    for r in rows:
        c = by.setdefault(r["backend"], {"PASS": 0, "KNOWN": 0, "ACCEPTED": 0, "other": 0})
        c[r["status"] if r["status"] in ("PASS", "KNOWN", "ACCEPTED") else "other"] += 1
    return by


def dw02_detail(commit, head, by):
    return f"commit {commit} (HEAD {head[:7]}); " + "; ".join(
        f"{b}: {c['PASS']} pass, {c['KNOWN']} known defect, {c['ACCEPTED']} accepted refusal, {c['other']} fail" for b, c in sorted(by.items()))


MANIFEST = "schema: fortis.project/v1\nname: release.edition\nversion: 1.0.0\nedition: {edition}\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n"
PROGRAM = "import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print(\"edition\")\n}\n"
# a v0.x package: no `edition` key, so migrate moves it to edition 1; one test, so both runs test something
UNSTATED = "schema: fortis.project/v1\nname: release.migrate\nversion: 1.0.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n"
TEST = "test \"arithmetic\" {\n  expect 1 + 1 == 2\n}\n"


def edition_probe(edition):
    """A one-module package stating `edition`, under build/release-record; its directory, relative to ROOT."""
    d = os.path.join(ROOT, "build", "release-record", f"edition-{edition}")
    os.makedirs(os.path.join(d, "src"), exist_ok=True)
    for rel, text in (("project.yaml", MANIFEST.format(edition=edition)), (os.path.join("src", "main.ft"), PROGRAM)):
        with open(os.path.join(d, rel), "w", encoding="utf-8", newline="") as fh:
            fh.write(text)
    return os.path.relpath(d, ROOT)


def migration_probe(name):
    """A fresh one-module package with one test that states no edition, under build/release-record/NAME; its
    directory, relative to ROOT."""
    import shutil
    d = os.path.join(ROOT, "build", "release-record", name)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(os.path.join(d, "src"))
    os.makedirs(os.path.join(d, "tests"))
    for rel, text in (("project.yaml", UNSTATED), (os.path.join("src", "main.ft"), PROGRAM), (os.path.join("tests", "main_test.ft"), TEST)):
        with open(os.path.join(d, rel), "w", encoding="utf-8", newline="") as fh:
            fh.write(text)
    return os.path.relpath(d, ROOT)


def migrate_facts(name, cmd, probe=None, runner=None):
    """`migrate` exercised on one toolchain (X-1330): `--check` on a package that states no edition lists the edition
    line and exits 1, the migration exits 0 and writes `edition: 1`, and `--check` afterwards exits 0. (facts,
    problems)."""
    runner = runner or (lambda args: run(args, timeout=1800))
    d = probe or migration_probe("migrate-" + name.replace("/", "-"))
    manifest = os.path.join(ROOT, d, "project.yaml")
    facts, problems = [], []
    tail = lambda so, se: (se.strip() or so.strip()).splitlines()[-1][:80] if (se.strip() or so.strip()) else ""
    code, so, se = runner(cmd + ["migrate", d, "--check"])
    (facts if code == 1 and "edition: 1" in so + se else problems).append(f"{name} migrate --check on a package stating no edition: exit {code}" + ("" if code == 1 else f" ({tail(so, se)})"))
    code, so, se = runner(cmd + ["migrate", d])
    with open(manifest, encoding="utf-8") as fh:
        written = re.search(r"^edition: 1$", fh.read(), re.M) is not None
    (facts if code == 0 and written else problems).append(f"{name} migrate: exit {code}, " + ("`edition: 1` written" if written else "no `edition: 1` written") + ("" if code == 0 else f" ({tail(so, se)})"))
    code, so, se = runner(cmd + ["migrate", d, "--check"])
    (facts if code == 0 else problems).append(f"{name} migrate --check after it: exit {code}")
    return facts, problems


def codes_in(text):
    """The error codes of a check's JSON records."""
    out = set()
    for line in text.splitlines():
        try:
            r = json.loads(line) if line.startswith("{") else {}
        except ValueError:
            continue
        if r.get("severity", "error") == "error" and str(r.get("code", "")).startswith("E-"):
            out.add(r["code"])
    return sorted(out)


def editions(lr, steps, host=(True, "")):
    """DEL-44 criterion 10 as executed facts: (holds, detail). `steps` are the Linux x86-64 full tier's, and count
    only when `host`, DW-08's judgement of that report, accepts it (X-1330)."""
    facts, problems = [], []
    one, unknown = edition_probe(1), edition_probe(99)
    for name, cmd in (("bin/fortis", [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis")]), ("fortisc", [FORTISC])):
        code, so, _ = run(cmd + ["check", "--format", "json", one], timeout=600)
        (facts if code == 0 and not codes_in(so) else problems).append(f"{name} check of `edition: 1`: exit {code}, codes {codes_in(so)}")
        code, so, _ = run(cmd + ["check", "--format", "json", unknown], timeout=600)
        (facts if code != 0 and "E-NAM-001" in codes_in(so) else problems).append(f"{name} check of `edition: 99`: exit {code}, codes {codes_in(so)}")
        # the plan's form, `fortis migrate [DIR] [--check]`: an edition-1 package has nothing to migrate, so it exits 0
        code, _, se = run(cmd + ["migrate", one, "--check"], timeout=1800)
        (facts if code == 0 else problems).append(f"{name} migrate DIR --check on edition 1: exit {code}" + (f" ({se.strip().splitlines()[-1][:80]})" if code and se.strip() else ""))
        # and a package that states no edition is migrated to edition 1 (X-1330)
        f, p = migrate_facts(name, cmd)
        facts += f
        problems += p
    (facts if re.search(r"\bedition 1\b", lr) else problems).append("the Language Reference fixes edition 1" if re.search(r"\bedition 1\b", lr) else "the Language Reference names no edition 1")
    if not host[0]:
        problems.append("the full tier's migration, unit and cargo-test steps are not counted: DW-08 does not accept the Linux x86-64 report (" + host[1][:160] + ")")
    else:
        for st in ("migration", "unit", "cargo-test"):
            (facts if steps.get(st) == "pass" else problems).append(f"full tier {st}: {steps.get(st, 'not run')}")
    return not problems, ("; ".join(problems) if problems else "; ".join(facts))


def main(argv):
    items, blocking = [], []

    def item(key, rule, ok, detail, evidence=None):
        items.append({"item": key, "rule": rule, "holds": bool(ok), "detail": detail, "evidence": evidence or []})
        if not ok:
            blocking.append(f"{key}: {detail}")
        print(f"{'PASS' if ok else 'FAIL'} {key} ({rule}): {detail}"[:400])

    _, head, _ = run(["git", "rev-parse", "HEAD"])
    head = head.strip()
    _, dirty, _ = run(["git", "status", "--porcelain", "--untracked-files=no"])
    # a file git does not track is no change to the commit, but the integrity digests below read it: the record names
    # each one, so a dirty tree's record names every entry that makes it dirty (X-1328; D-2120)
    _, untracked, _ = run(["git", "status", "--porcelain", "--untracked-files=all"])
    # PROG-FND-01: the core inventory
    lr = open(os.path.join(ROOT, "docs", "Fortis_Language_Reference.md"), encoding="utf-8").read()
    toc = re.findall(r"^## (\d+\. .+)$", lr, re.M)
    host = open(os.path.join(ROOT, "library", "fortis", "host.ft"), encoding="utf-8").read()
    compat = open(os.path.join(ROOT, "library", "fortis", "compatibility.yaml"), encoding="utf-8").read()
    present = sorted(f[:-3] for f in os.listdir(os.path.join(ROOT, "library", "fortis")) if f.endswith(".ft"))
    missing = [a for a, s in AREAS.items() if s not in toc] + [m for m in CORE_MODULES if m not in present] + [c for c in CAPABILITIES if f"export class {c} " not in host]
    extra = [m for m in present if m not in CORE_MODULES]
    host_parts = all(x in host for x in ("export class Secret[T]", "export class Host", "capabilities()", "reveal"))
    item("core inventory", "PROG-FND-01", not missing and not extra and host_parts and re.search(r'^  fortis: "1.0"$', compat, re.M),
         f"{len(AREAS)} language areas in the Language Reference's contents, {len(CORE_MODULES)} core modules and no others, {len(CAPABILITIES)} capability types, Secret, reveal and Host.capabilities(); missing {missing}, extra {extra}",
         ["docs/Fortis_Language_Reference.md", "library/fortis", "library/fortis/compatibility.yaml"])
    # PROG-FND-05: contract manifests
    docs = [contract_manifest(a) for a in APPS]
    complete = all(d["built"] and d["guarantees"] and all(g["guarantees"] and all(x["checker"] and x["scope"] for x in g["guarantees"]) and g["trust"]["baseline"] for g in d["guarantees"]) for d in docs)
    item("resolved contract manifests", "PROG-FND-05", complete, "; ".join(f"{d['application']}: {len(d['guarantees'])} guaranteed declarations, each with checker, scope and trust" for d in docs),
         [f"acceptance/{a}/contracts.json" for a in APPS])
    # PROG-FND-07 and PROG-DEL-05: kits absent
    lib = library_packages(os.path.join(ROOT, "library"))
    rs = [os.path.join(dp, f) for dp, dn, fn in os.walk(os.path.join(ROOT, "compiler", "crates")) for f in fn if f.endswith((".rs", ".toml"))]
    plugins = [shown(p) for p in rs if re.search(r"libloading|dlopen|dlsym|LoadLibrary", open(p, encoding="utf-8").read())]
    item("no kit installed; no compiler plugins", "PROG-FND-07", lib == ["fortis"] and not plugins,
         f"library holds {lib}; dynamic loading in the toolchain: {plugins or 'none'}; the core results below were produced with this library",
         ["library", "compiler/crates"])
    sys.path.insert(0, HERE)
    import planning  # noqa: E402
    if not planning.optional(planning.PLAN_TOOLS, "release-record", "the release record (the contract manifests above are written)"):
        return 0
    sys.path.insert(0, os.path.join(ROOT, "docs", "delivery", "tools"))
    import chunks  # noqa: E402  (defines the units; writes nothing unless run as a program)
    core_gate = {"G0", "G1", "G2", "G3"}
    graph = {c["id"]: c for c in chunks.C + chunks.GROUPS + chunks.MILESTONES}
    unknown = sorted({d for c in chunks.C for d in c["depends"] if d not in graph})
    later = sorted(f"{u} -> {d}" for u, c in graph.items() if c.get("gate") in core_gate for d in c["depends"] if d not in graph or graph[d].get("gate") not in core_gate)
    specs = [load(f"acceptance/{a}/spec.json") or {} for a in APPS]
    kit_imports = [a for a in APPS for dp, _, fn in os.walk(os.path.join(ROOT, "acceptance", a, "src")) for f in fn
                       if re.search(r"^\s*import\s+fortis\.(?!(?:" + "|".join(CORE_MODULES) + r")\b)\w", open(os.path.join(dp, f), encoding="utf-8").read(), re.M)]
    item("releasable without any G4–G7 deliverable", "PROG-DEL-05", graph and not later and not unknown and not kit_imports,
         f"{sum(1 for v in graph.values() if v.get('gate') in core_gate)} G0–G3 units depend on none of the {sum(1 for v in graph.values() if v.get('gate') not in core_gate)} G4–G7 units ({later or 'no such edge'}); acceptance applications import no kit ({kit_imports or 'none'})",
         ["docs/delivery/tools/chunks.py"])
    # PROG-NFR-16: the safety review
    defects = (load("docs/delivery/defects.json") or {}).get("defects", [])
    review = {r["defect"]: r for r in (load("docs/delivery/safety-review.json") or {}).get("reviews", [])}
    unreviewed, blockers = safety(defects, review)
    item("safety defects reviewed", "PROG-NFR-16", not unreviewed, f"{len(defects)} defects; unresolved critical/high without a fitting review: {unreviewed or 'none'}; reviewed as release-blocking: {blockers or 'none'}",
         ["docs/delivery/defects.json", "docs/delivery/safety-review.json"])
    # DW-10: every open correctness defect fixed or carrying a review record (the owner's Q5: a loud refusal accepted)
    named, unreviewed10, blockers10 = dw10(defects, review)
    accepted10 = [i for i in (d["id"] for d in named) if review.get(i, {}).get("decision") == "accepted"]
    item("DW-10 every open correctness defect fixed or carrying a review record", "DEL-44 DW-10", not unreviewed10,
         f"{len(named)} open defects of the kinds DW-10 names; without a review decision: {unreviewed10 or 'none'}; accepted with a review record: {len(accepted10)}; release-blocking: {blockers10 or 'none'}",
         ["docs/delivery/defects.json", "docs/delivery/safety-review.json"])
    blockers = sorted(set(blockers) | set(blockers10), key=lambda i: [int(x) for x in re.findall(r"\d+", i)])
    if blockers:
        blocking.append(f"release-blocking defects: {', '.join(blockers)}")
    # the aggregated items, each from its own check's output
    code, so, _ = run([sys.executable, "-I", os.path.join(ROOT, "docs", "delivery", "tools", "plan_check.py"), "--release", "--all-errors"], timeout=1800)
    errors = [l[3:] for l in so.splitlines() if l.startswith(" - ")]
    reasons = {}
    for e in errors:
        reasons[e.rsplit(": ", 1)[-1]] = reasons.get(e.rsplit(": ", 1)[-1], 0) + 1
    tail = ["plan check: OK" if code == 0 else f"{len(errors)} release errors: " + ", ".join(f"{n} {r}" for r, n in sorted(reasons.items(), key=lambda x: -x[1]))]
    release = load("conformance/release/results.json") or {}
    rows = release.get("results", [])
    by = dw02_counts(rows)
    item("DW-01 G0–G3 passed, everything owned (plan_check --release)", "PROG-DEL-01, PROG-FND-06", code == 0, tail[0][:200], ["docs/delivery/status.json", "docs/delivery/ownership.json"])
    # a loud native refusal carried under the owner's Q5 (ACCEPTED, release_results.py) does not fail the item; a known
    # release-blocking defect, a failure, a missing or unbound result, or a subset run does (X-1330)
    from release_results import linked  # noqa: E402
    ok02, problems02 = dw02(release, head, {fid: e[0] for fid, e in linked().items()}, defects=defects, reviews=review)
    item("DW-02 every LANG- rule's fixtures pass on all three backends at this commit", "PROG-TST-06, PROG-TST-07", ok02,
         dw02_detail(release.get("commit"), head, by) + ("" if ok02 else "; " + "; ".join(problems02)), ["conformance/release/results.json"])
    logs = {a: load(f"acceptance/{a}/run-log.json") or {} for a in APPS}
    item("DW-05 A and A2 on the interpreter, the VM and native", "PROG-NFR-06",
         all(l.get("semantic_correctness", {}).get("passed") for l in logs.values()) and all(set(s.get("backends", [])) == {"interpreter", "vm", "native"} for s in specs),
         "; ".join(f"{a}: {'passed' if l.get('semantic_correctness', {}).get('passed') else 'not passed'} on {', '.join(s.get('backends', []))}" for (a, l), s in zip(logs.items(), specs)),
         [f"acceptance/{a}/run-log.json" for a in APPS])
    matrix = load("build/matrix.json") or {}
    item("DW-06 the supported matrix", "PROG-DEL-04", matrix.get("checks") and all(c["ok"] for c in matrix["checks"]), f"{matrix.get('entries')} entries, {sum(c['ok'] for c in matrix.get('checks', []))}/{len(matrix.get('checks', []))} checks pass",
         ["reference/matrix.json"])
    reg = os.path.join(ROOT, "docs", "delivery", "readability", "PREREGISTRATION.sha256")
    ok = os.path.exists(reg) and all(sha_file(os.path.join(ROOT, p)) == h for h, p in (l.split("  ", 1) for l in open(reg, encoding="utf-8").read().splitlines() if l))
    item("DW-07 readability pre-registered (study deferred with a recorded justification)", "PROG-AGT-05", ok and os.path.exists(os.path.join(ROOT, "docs", "delivery", "readability", "DEFERRAL.md")),
         "registration and materials match their recorded digests; the study is not run (DEFERRAL.md)", ["docs/delivery/readability"])
    # DW-08 (X-963, X-1348): each tier-1 host's report at this commit
    hosts = {h: (host_reports(h), t) for h, t in TIER1.items()}
    judged = {h: judge_host(h, t, reps, head) for h, (reps, t) in hosts.items()}
    item("DW-08 the tier-1 hosts verified at the candidate: the full tier on Linux x86-64, the quick tier and cargo test on Linux ARM64, the build and cargo test on macOS ARM64",
         "Programme 4.3; X-963", all(ok for ok, _ in judged.values()), "; ".join(d for _, d in judged.values()), [shown(TIER1_DIR)])
    full_steps = report_steps(hosts["linux-x86_64"][0])
    # DW-11: the documentation set's conformance report and citation check at the release commit (DEL-49)
    item("DW-11 the documentation set covers the core in both modes", "PROG-AGT-07", judged["linux-x86_64"][0] and all(full_steps.get(s) == "pass" for s in DOC_STEPS),
         "the full tier at this commit: " + ", ".join(f"{s} {full_steps.get(s, 'not run')}" for s in DOC_STEPS), [shown(TIER1_DIR)])
    # DEL-44 criterion 10: editions (PROG-PRD-23)
    ok, detail = editions(lr, full_steps, judged["linux-x86_64"])
    item("editions: edition 1 fixed, stated, checked per package, and migrated to", "PROG-PRD-23", ok, detail,
         ["docs/Fortis_Language_Reference.md", "conformance/tools/project.py", "compiler/crates/fortis-names/src/project.rs"])
    priv = load("build/privilege.json") or {}
    item("least privilege for build, generator, test and agent contexts", "PROG-SEC-02", priv.get("checks") and all(c["ok"] for c in priv["checks"]),
         f"{sum(c['ok'] for c in priv.get('checks', []))}/{len(priv.get('checks', []))} privilege checks pass", ["docs/delivery/privileges.json"])
    # integrity: what the record speaks for
    subjects = {}
    for rel in ["conformance/release/results.json", "conformance/execution/results.json", "conformance/checker/results.json", "conformance/results.json",
                "reference/matrix.json", "docs/delivery/privileges.json", "docs/delivery/defects.json", "docs/delivery/safety-review.json",
                "docs/delivery/readability/PREREGISTRATION.sha256", "docs/Fortis_Language_Reference.md", "docs/Fortis_Delivery_Programme.md",
                "docs/Fortis_Platform_Specification.md", "library/fortis/compatibility.yaml"] + [f"acceptance/{a}/{f}" for a in APPS for f in ("run-log.json", "spec.json", "contracts.json")]:
        p = os.path.join(ROOT, rel)
        if os.path.exists(p):
            subjects[rel] = sha_file(p)
    for rel in ["library/fortis", "conformance/programs", "conformance/packages"] + [f"acceptance/{a}/src" for a in APPS]:
        subjects[rel + "/"] = sha_tree(os.path.join(ROOT, rel))
    if os.path.isdir(TIER1_DIR):
        subjects[shown(TIER1_DIR) + "/"] = sha_tree(TIER1_DIR)
    subjects["compiler/target/release/fortisc"] = sha_file(FORTISC)
    _, rustc_v, _ = run(["rustc", "--version"])
    _, git_tree, _ = run(["git", "rev-parse", "HEAD^{tree}"])
    record = {
        "schema": "fortis.release-record/v1", "release": "Fortis Language 1.0", "commit": head, "tree": git_tree.strip(),
        "uncommitted_changes": [l[3:] for l in dirty.splitlines()],
        "untracked_files": [l[3:] for l in untracked.splitlines() if l.startswith("?? ")],
        "integrity": {"algorithm": "sha256", "subjects": subjects,
                      "about": "each file's sha256, or for a directory (ending /) the sha256 of its files' relative paths and bytes in sorted order"},
        "attestation": {"builder": "conformance/tools/release_record.py", "produced": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
                        "environment": {"host": platform.platform(), "python": platform.python_version(), "rustc": rustc_v.strip()},
                        "invocations": ["python3 -I docs/delivery/tools/plan_check.py --release", "python3 -I conformance/tools/release_results.py",
                                        "python3 -I acceptance/run.py a", "python3 -I acceptance/run.py a2", "python3 -I conformance/tools/matrix_check.py --json",
                                        "python3 -I conformance/tools/privilege_check.py --json", "python3 -I docs/delivery/tools/safety_review.py --check",
                                        "the tier-1 hosts' reports in build/tier1 (release.yml and tier1.yml at the candidate)"],
                        "signature": None,
                        "about": "unsigned: the project has no release signing key yet; the verifier binds the record to its subjects' digests and the commit, and a signature over this record is added when the owner provides a key"},
        "correctness": {"items": items, "blocking": blocking, "releasable": not blocking},
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    json.dump(record, open(OUT, "w", encoding="utf-8", newline=""), indent=1)
    print(f"\n{len(items)} items, {sum(i['holds'] for i in items)} hold; " + ("releasable" if not blocking else f"not releasable: {len(blocking)} blocking"))
    print(f"release record: {shown(OUT)}")
    return 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
