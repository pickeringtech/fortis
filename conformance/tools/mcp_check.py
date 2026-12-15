"""v0.9 R10, R13: `fortis mcp` answers its four tools exactly as the batch commands do (PROG-AGT-01).

`python3 -I conformance/tools/mcp_check.py [--json] [--sample N]` drives `fortisc mcp DIR` with scripted clients
written here (newline-delimited JSON-RPC over the server's standard input and output, MCP revision 2025-06-18) and
compares each answer with the command that defines it:

1. **Protocol**: `initialize` answers the client's revision when it is served and the newest otherwise; `tools/list`
   names `check`, `view`, `explain` and `agents`, each read-only, with input and output schemas; `ping` answers; an unknown tool
   or argument is -32602 and an unknown method -32601; a notification has no answer.
2. **check**: one server per package of conformance/packages, the showcases, examples/apps and the
   acceptance applications: `check` gives `fortisc check --format json DIR`'s records, and `check` of a module
   `fortisc check --format json FILE`'s (the one per-module path, with its fallbacks; D-1742), in the batch order.
   Every result carries a snapshot of 64 hex digits.
3. **Files**: a server over examples: `check` of each .ft file there but the ledger's (`in_ledger`) gives `fortisc check --format json FILE`'s.
4. **Edits**: in a copy under build/mcp-check, a module changed on disk: `check` gives the batch check of the copy,
   with a new snapshot; the text restored gives the first snapshot again.
5. **view**: for each .ft file of examples, its lines, declarations, a symbol and a query are
   `fortisc view --json`'s, as are the queries listed. Each file has a server of its own, and the servers run side by
   side, as the packages' do.
6. **explain**: each code of docs/agent/codes.md (read here, independently) gives its rows; each function of the
   examples gives its `fortisc effects --format json` rows.
7. **Outside**: a path outside the served directory is refused, with the snapshot.
8. **Fallbacks and snapshots** (D-1742, D-1746), in a scratch package: `check` of a module beside a sibling that does
   not parse, and beside one with a name error, is `fortisc check FILE`'s; a `.ft` file that is no module, checked or
   viewed, is in the snapshot, which changes when the file does.
9. **Malformed lines** (D-1744): a line that is not UTF-8, one that is not JSON and one that is not a request are each
   answered with an error, and the requests after them are answered; the session ends with status 0.
10. **agents** (X-1416): on each package's server of 2, `agents` gives `fortisc agents DIR`'s part as its `text`, or, for
   a package that does not check, the records the command prints; for a package of several application heads, which
   the command refuses until `--application` names one (exit status 2), an invalid-params error naming them.

`--sample N` (the quick tier) takes every Nth package and file, the edited package always.
"""
import collections
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402  (the host's executable name and a pipe read under a deadline; D-2218, D-2219)
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
WORK = os.path.join(ROOT, "build", "mcp-check")
DEADLINE = 300
PROTOCOL = "2025-06-18"
EDITED = "acme.app"
BROKEN_NAME = "\nfunc mcpCheckEdit() Int {\n  return mcpCheckUndeclared\n}\n"
SNAPSHOT = re.compile(r"[0-9a-f]{64}")


class Failure(Exception):
    pass


def canonical(record):
    return json.dumps(record, sort_keys=True, ensure_ascii=False)


def record_path(file):
    return os.path.normpath(file if os.path.isabs(file) else os.path.join(ROOT, file))


def shown(path):
    """A path as the report names it: relative to the checkout, with `/` on every host (D-2200)."""
    return os.path.relpath(path, ROOT).replace(os.sep, "/")


def code_rows(markdown):
    """Every code's rows of the agent mode's code table: the cells under their table's header (lowercased), with the
    section heading as `class`."""
    rows = collections.defaultdict(list)
    heading, header = "", None
    for line in markdown.split("\n"):
        if line.startswith("## "):
            heading = line[3:].strip()
        if not line.lstrip().startswith("|"):
            header = None
            continue
        body = line.strip()[1:]
        if body.endswith("|") and not body.endswith("\\|"):
            body = body[:-1]
        cells = [c.replace("\x00", "|").strip() for c in body.replace("\\|", "\x00").split("|")]
        if header is None:
            header = [c.lower() for c in cells]
            continue
        if re.fullmatch(r"[A-Z]+-[A-Z]+-\d+", cells[0]):
            rows[cells[0]].append(dict({"class": heading}, **dict(zip(header, cells))))
    return rows


class Client:
    """A scripted MCP client of one server process."""

    def __init__(self, directory, log):
        self.log = open(log, "ab")
        self.proc = subprocess.Popen([FORTISC, "mcp", directory], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log)
        self.reader = hostcmd.Reader(self.proc.stdout)
        self.buf = b""
        self.next_id = 0

    def send(self, message):
        self.proc.stdin.write(json.dumps(message, ensure_ascii=False).encode("utf-8") + b"\n")
        self.proc.stdin.flush()

    def line(self, deadline):
        while b"\n" not in self.buf:
            left = deadline - time.time()
            if left <= 0:
                # what the server's threads are doing tells a hang from slow work, and from a server waiting for input
                alive = self.proc.poll() is None
                raise Failure(f"no answer within {DEADLINE} s (alive: {alive})"
                              + (f"; its threads (name, state, CPU, waiting in): {'; '.join(hostcmd.threads(self.proc.pid))}" if alive else ""))
            chunk = self.reader.read(left)
            if chunk is None:
                continue
            if not chunk:
                raise Failure(f"the server closed its output (status {self.proc.poll()})")
            self.buf += chunk
        line, _, self.buf = self.buf.partition(b"\n")
        return json.loads(line.decode("utf-8"))

    def request(self, method, params=None):
        self.next_id += 1
        message = {"jsonrpc": "2.0", "id": self.next_id, "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)
        try:
            answer = self.line(time.time() + DEADLINE)
        except Failure as e:
            # the request a server did not answer is named
            asked = f"{method} {params['name']}" if method == "tools/call" else method
            raise Failure(f"{asked}: {e}") from None
        if answer.get("id") != self.next_id:
            raise Failure(f"an answer to another request: {answer}")
        return answer

    def tool(self, name, arguments):
        return self.request("tools/call", {"name": name, "arguments": arguments})

    def start(self):
        r = self.request("initialize", {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "mcp_check", "version": "1"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        return r

    def stop(self):
        self.proc.stdin.close()
        try:
            status = self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
            status = None
        self.log.close()
        return status


def structured(answer):
    """A tool result's structured content, checked against its text content and for its snapshot."""
    result = answer.get("result")
    if result is None:
        raise Failure(f"no result: {answer}")
    content = result["structuredContent"]
    if json.loads(result["content"][0]["text"]) != content:
        raise Failure("the text content is not the structured content")
    if not SNAPSHOT.fullmatch(content.get("snapshot", "")):
        raise Failure(f"no snapshot: {content}")
    return result.get("isError", False), content


def batch(args):
    r = subprocess.run([FORTISC] + args, cwd=ROOT, capture_output=True, text=True, timeout=DEADLINE, encoding="utf-8")
    return r.returncode, r.stdout, r.stderr


def batch_records(target):
    status, out, err = batch(["check", "--format", "json", target])
    if status not in (0, 1):
        raise Failure(f"fortisc check {target}: exit {status}: {err[-300:]}")
    return [json.loads(l) for l in out.splitlines() if l.startswith("{")]


def packages():
    base = os.path.join(ROOT, "conformance", "packages")
    out = sorted(os.path.join(base, d) for d in os.listdir(base) if os.path.isfile(os.path.join(base, d, "project.yaml")))
    for b in ("examples/showcase", "examples/apps"):
        for dirpath, dirs, files in os.walk(os.path.join(ROOT, b)):
            dirs.sort()
            if "project.yaml" in files:
                out.append(dirpath)
                dirs[:] = []
    return out + [os.path.join(ROOT, p) for p in ("acceptance/a", "acceptance/a2")]


def first_module(pkg):
    for sub in ("src", "tests"):
        found = []
        for dirpath, dirs, files in os.walk(os.path.join(pkg, sub)):
            found += [os.path.join(dirpath, f) for f in files if f.endswith(".ft")]
        if found:
            return sorted(found)[0]
    return None


def lines(counter):
    return [l[:240] for l in sorted(counter.elements())][:6]


def compare(failures, what, got, want):
    """The server's records are the batch command's, in its order."""
    if [canonical(r) for r in got] == [canonical(r) for r in want]:
        return True
    got_c, want_c = collections.Counter(map(canonical, got)), collections.Counter(map(canonical, want))
    if got_c == want_c:
        failures.append({"what": what, "order": "the same records in another order"})
    else:
        failures.append({"what": what, "server_only": lines(got_c - want_c), "batch_only": lines(want_c - got_c)})
    return False


def check_package(pkg):
    """One server over a package: its records, and one module's. Returns (failures, counts)."""
    failures, counts = [], collections.Counter()
    name = shown(pkg)
    c = Client(pkg, os.path.join(WORK, "servers.log"))
    try:
        c.start()
        want = batch_records(pkg)
        error, got = structured(c.tool("check", {}))
        counts["packages"] += 1
        if not error and compare(failures, f"check {name}", got["records"], want):
            counts["packages equal"] += 1
        module = first_module(pkg)
        if module is not None:
            error, got = structured(c.tool("check", {"path": module}))
            mine = batch_records(module)
            counts["modules"] += 1
            if not error and compare(failures, f"check {shown(module)}", got["records"], mine):
                counts["modules equal"] += 1
        # 10. the briefing (X-1416): the command's part, or the records of a package that does not check
        status, out, err = batch(["agents", "--format", "json", pkg])
        answer = c.tool("agents", {})
        counts["briefings"] += 1
        several = status == 2 and "several application heads" in err
        error, got = (None, {}) if several else structured(answer)
        if several:
            # the command refuses until --application names a head; the tool answers invalid params, naming them
            if "several application heads" in (answer.get("error") or {}).get("message", ""):
                counts["briefings equal"] += 1
            else:
                failures.append({"what": f"agents {name}", "status": status, "stderr": err[-300:], "server": str(answer)[:300]})
        elif status == 0 and not error:
            if got.get("text") == out:
                counts["briefings equal"] += 1
            else:
                failures.append({"what": f"agents {name}", "server": str(got.get("text"))[:300], "batch": out[:300]})
        elif status == 1 and error:
            if compare(failures, f"agents {name}", got.get("records", []), [json.loads(l) for l in out.splitlines() if l.startswith("{")]):
                counts["briefings equal"] += 1
        else:
            failures.append({"what": f"agents {name}", "status": status, "isError": error, "stderr": err[-300:], "server": str(got)[:300]})
    except Failure as e:
        failures.append({"what": f"session over {name}", "error": str(e)})
    finally:
        if c.proc.poll() is None and c.stop() != 0:
            failures.append({"what": f"the server over {name} did not end with status 0"})
    return failures, counts


def in_ledger(directory):
    """Whether a directory is the ledger's, examples/apps/ledger, whose modules step 2 checks through the package's server, as
    it did when they were in pilot/. A server for each of its 16 files as well reads the whole 3,700-line package again for
    every answer: 1,280 of the step's 1,382 seconds on two threads, and past its 30 minutes on a slower machine (D-2295)."""
    return "ledger" in os.path.relpath(directory, os.path.join(ROOT, "examples", "apps")).split(os.sep)


def check_example(f):
    """One server over examples, for one file of it: its records, its views and its functions' effects. Returns
    (failures, counts)."""
    failures, counts = [], collections.Counter()
    name = shown(f)
    c = Client(os.path.join(ROOT, "examples"), os.path.join(WORK, "servers.log"))
    try:
        c.start()
        error, got = structured(c.tool("check", {"path": f}))
        counts["files"] += 1
        # a module of a package under examples is no module of the directory served: it is checked alone
        if not error and compare(failures, f"check {name}", got["records"], batch_records(f)):
            counts["files equal"] += 1
        views = [({"path": f}, ["view", "--json", f]), ({"path": f, "decls": True}, ["view", "--json", "--decls", f]), ({"path": f, "query": "try"}, ["view", "--json", "--query", "try", f])]
        status, out, _ = batch(["view", "--json", "--decls", f])
        decls = [json.loads(l) for l in out.splitlines() if l.startswith("{")]
        if decls:
            views.append(({"path": f, "symbol": decls[0]["name"]}, ["view", "--json", "--symbol", decls[0]["name"], f]))
        for arguments, command in views:
            status, out, err = batch(command)
            error, got = structured(c.tool("view", arguments))
            want = [json.loads(l) for l in out.splitlines() if l.strip()]
            counts["views"] += 1
            if status == 0 and not error and got["lines"] == want:
                counts["views equal"] += 1
            elif status != 0 and error and got["error"] == err.strip():
                counts["views refused as view refuses"] += 1
            else:
                failures.append({"what": f"view {arguments}", "server": str(got)[:300], "view": (out or err)[:300]})
        # explain: every function of the file
        status, out, _ = batch(["effects", "--format", "json", f])
        rows = [r for r in (json.loads(l) for l in out.splitlines() if l.startswith("{")) if r.get("kind") == "effects"]
        for fn in sorted({r["name"] for r in rows}):
            error, got = structured(c.tool("explain", {"function": fn, "path": f}))
            want = [r for r in rows if r["name"] == fn or r["name"].endswith("." + fn)]
            counts["functions"] += 1
            if not error and got["rows"] == want and got["records"] == []:
                counts["functions equal"] += 1
            else:
                failures.append({"what": f"explain {fn} in {name}", "server": str(got)[:300], "effects": str(want)[:300]})
    except Failure as e:
        failures.append({"what": f"the session for {name}", "error": str(e)})
    finally:
        if c.proc.poll() is None and c.stop() != 0:
            failures.append({"what": f"the server for {name} did not end with status 0"})
    return failures, counts


def fallbacks(failures, counts):
    """Section 8 (D-1742, D-1746): in a scratch package under build/mcp-check, a module beside a sibling that does not parse and beside
    one with a name error, and a .ft file that is no module."""
    scratch = os.path.join(WORK, "fallbacks")
    shutil.rmtree(scratch, ignore_errors=True)
    os.makedirs(os.path.join(scratch, "src"))
    os.makedirs(os.path.join(scratch, "scripts"))
    app, lib, tool = (os.path.join(scratch, f) for f in ("src/app.ft", "src/lib.ft", "scripts/tool.ft"))
    files = {
        os.path.join(scratch, "project.yaml"): "schema: fortis.project/v1\nname: probe\nversion: 0.1.0\nentry: app\nexports: []\ndependencies:\n  fortis: \"1.0\"\n",
        app: "import fortis.host { Console }\nimport probe.lib { double }\n\nfunc main(console: Console) {\n  console.print(\"${double(200)}\")\n}\n",
        lib: "export func double(x: Int<0..100>) Int => x * 2\n",
        tool: "func main() {}\n",
    }
    for p, t in files.items():
        with open(p, "w", encoding="utf-8", newline="") as out:
            out.write(t)
    c = Client(scratch, os.path.join(WORK, "servers.log"))
    try:
        c.start()
        for what, text in (("a sibling that does not parse", files[lib] + "export func oops() Int => \n"), ("a sibling with a name error", "import probe.nothere { zed }\n" + files[lib]), ("a clean sibling", files[lib])):
            with open(lib, "w", encoding="utf-8", newline="") as out:
                out.write(text)
            error, got = structured(c.tool("check", {"path": app}))
            want = batch_records(app)
            counts["fallbacks"] += 1
            if not error and compare(failures, f"check of a module beside {what}", got["records"], want):
                counts["fallbacks equal"] += 1
            if what != "a clean sibling" and not want:
                failures.append({"what": f"fortisc check of a module beside {what} gives no record"})
        # the snapshot covers a .ft file that is no module, checked or viewed
        _, package = structured(c.tool("check", {}))
        _, checked = structured(c.tool("check", {"path": tool}))
        _, viewed = structured(c.tool("view", {"path": os.path.join(scratch, "scripts")}))
        with open(tool, "w", encoding="utf-8", newline="") as out:
            out.write("func main() {\n  let x = 1\n}\n")
        _, checked2 = structured(c.tool("check", {"path": tool}))
        _, viewed2 = structured(c.tool("view", {"path": os.path.join(scratch, "scripts")}))
        _, package2 = structured(c.tool("check", {}))
        counts["snapshots"] += 1
        if checked["snapshot"] != package["snapshot"] and checked2["snapshot"] != checked["snapshot"] and viewed2["snapshot"] != viewed["snapshot"] and package2["snapshot"] == package["snapshot"]:
            counts["snapshots cover the files answered about"] += 1
        else:
            failures.append({"what": "the snapshot covers a .ft file that is no module", "snapshots": [x["snapshot"][:12] for x in (package, checked, checked2, viewed, viewed2, package2)]})
    except Failure as e:
        failures.append({"what": "the session over the fallback package", "error": str(e)})
    finally:
        if c.proc.poll() is None and c.stop() != 0:
            failures.append({"what": "the server over the fallback package did not end with status 0"})


def malformed(failures, counts):
    """Section 9 (D-1744): lines that are not requests, each answered; the session goes on to its end."""
    proc = subprocess.Popen([FORTISC, "mcp", os.path.join(ROOT, "examples")], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    data = json.dumps({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": PROTOCOL, "capabilities": {}}}).encode() + b"\n"
    data += b'{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E-\xff"}}}\n'
    data += b"{not json\n"
    data += b"[1, 2]\n"
    data += b'{"jsonrpc":"2.0","id":2,"method":"ping"}\r\n'
    try:
        out, _ = proc.communicate(data, timeout=DEADLINE)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.communicate()
        failures.append({"what": "malformed lines: the server did not end"})
        return
    answers = [json.loads(l) for l in out.decode("utf-8").splitlines() if l.strip()]
    codes = [a.get("error", {}).get("code") for a in answers]
    counts["malformed sessions"] += 1
    if codes == [None, -32700, -32700, -32600, None] and answers[-1].get("id") == 2 and proc.returncode == 0:
        counts["malformed sessions answered"] += 1
    else:
        failures.append({"what": "malformed lines are answered and the session goes on", "codes": codes, "status": proc.returncode})


def pooled(fn, items, failures, counts):
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(2, min(8, os.cpu_count() or 2))) as pool:
        for f, n in pool.map(fn, items):
            failures += f
            counts.update(n)


def main(argv):
    started = time.time()
    sample = int(argv[argv.index("--sample") + 1]) if "--sample" in argv else 1
    if not os.path.exists(FORTISC):
        print("mcp check: build the production tools first (cargo build --release)")
        return 1
    os.makedirs(WORK, exist_ok=True)
    open(os.path.join(WORK, "servers.log"), "w", encoding="utf-8", newline="").close()
    failures, counts = [], collections.Counter()
    examples = os.path.join(ROOT, "examples")
    c = Client(examples, os.path.join(WORK, "servers.log"))
    try:
        # 1. the protocol
        for asked, answered in ((PROTOCOL, PROTOCOL), ("2024-11-05", "2024-11-05"), ("1999-01-01", PROTOCOL)):
            r = c.request("initialize", {"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "mcp_check", "version": "1"}})
            if r.get("result", {}).get("protocolVersion") != answered or "tools" not in r["result"].get("capabilities", {}):
                failures.append({"what": f"initialize asking {asked}", "answer": r})
        c.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        tools = c.request("tools/list")["result"]["tools"]
        if [t["name"] for t in tools] != ["check", "view", "explain", "agents"]:
            failures.append({"what": "tools/list", "tools": [t["name"] for t in tools]})
        for t in tools:
            if t.get("annotations", {}).get("readOnlyHint") is not True or t["inputSchema"].get("type") != "object" or "snapshot" not in t["outputSchema"]["required"]:
                failures.append({"what": f"the tool {t['name']}", "tool": t})
        if c.request("ping").get("result") != {}:
            failures.append({"what": "ping"})
        for what, answer, code in (("an unknown tool", c.tool("write", {}), -32602), ("an unknown argument", c.tool("check", {"file": "x"}), -32602),
                                   ("an unknown method", c.request("resources/list"), -32601)):
            if answer.get("error", {}).get("code") != code:
                failures.append({"what": what, "answer": answer})
        counts["protocol"] += 1

        status, out, _ = batch(["view", "--json", "--queries"])
        error, got = structured(c.tool("view", {"queries": True}))
        if error or got["lines"] != [json.loads(l) for l in out.splitlines() if l.strip()]:
            failures.append({"what": "view queries"})
        table = code_rows(open(os.path.join(ROOT, "docs", "agent", "codes.md"), encoding="utf-8").read())
        for code in sorted(table)[::sample]:
            error, got = structured(c.tool("explain", {"code": code}))
            counts["codes"] += 1
            if not error and got["rows"] == table[code]:
                counts["codes equal"] += 1
            else:
                failures.append({"what": f"explain {code}", "server": str(got)[:300], "table": str(table[code])[:300]})
        # 7. outside
        for outside in (os.path.join(ROOT, "conformance", "corpus", "LR-10.1-01.ft"), "/"):
            error, got = structured(c.tool("check", {"path": outside}))
            if not error or "outside the package directory" not in got.get("error", ""):
                failures.append({"what": f"check {outside} outside the served directory", "server": got})
    except Failure as e:
        failures.append({"what": "the session over examples", "error": str(e)})
    finally:
        if c.proc.poll() is None and c.stop() != 0:
            failures.append({"what": "the server over examples did not end with status 0"})

    # 3, 5, 6. files, view and explain: one server over examples for each file
    files = sorted(os.path.join(dp, f) for dp, _, fs in os.walk(examples) for f in fs if f.endswith(".ft") and not in_ledger(dp))[::sample]
    pooled(check_example, files, failures, counts)
    # 2. one server per package
    pooled(check_package, packages()[::sample], failures, counts)

    # 4. edits on disk, in a copy
    copy = os.path.join(WORK, "packages")
    shutil.rmtree(copy, ignore_errors=True)
    shutil.copytree(os.path.join(ROOT, "conformance", "packages"), copy)
    pkg = os.path.join(copy, EDITED)
    module = first_module(pkg)
    original = open(module, encoding="utf-8").read()
    c = Client(pkg, os.path.join(WORK, "servers.log"))
    try:
        c.start()
        _, first = structured(c.tool("check", {}))
        with open(module, "w", encoding="utf-8", newline="") as out:
            out.write(original + BROKEN_NAME)
        _, edited = structured(c.tool("check", {}))
        counts["edits"] += 1
        if compare(failures, "check after an edit on disk", edited["records"], batch_records(pkg)) and edited["snapshot"] != first["snapshot"]:
            counts["edits equal"] += 1
        with open(module, "w", encoding="utf-8", newline="") as out:
            out.write(original)
        _, restored = structured(c.tool("check", {}))
        counts["edits"] += 1
        if restored["snapshot"] == first["snapshot"] and compare(failures, "check after the text is restored", restored["records"], first["records"]):
            counts["edits equal"] += 1
        elif restored["snapshot"] != first["snapshot"]:
            failures.append({"what": "the restored text has another snapshot"})
    except Failure as e:
        failures.append({"what": "the session over the edited copy", "error": str(e)})
    finally:
        if c.proc.poll() is None and c.stop() != 0:
            failures.append({"what": "the server over the edited copy did not end with status 0"})
        with open(module, "w", encoding="utf-8", newline="") as out:
            out.write(original)

    # 8. fallbacks and snapshots, in the copy
    fallbacks(failures, counts)
    # 9. malformed lines
    malformed(failures, counts)

    seconds = round(time.time() - started)
    for k in sorted(counts):
        print(f"{k}: {counts[k]}")
    for f in failures[:40]:
        print("FAIL " + json.dumps(f, ensure_ascii=False)[:1200])
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"counts": counts, "failures": failures, "seconds": seconds, "sample": sample}, open(os.path.join(ROOT, "build", "mcp.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"mcp check: {'OK' if not failures else f'FAILED ({len(failures)})'} in {seconds} s")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
