"use strict";
// Tests the extension without Visual Studio Code:
//
//     node editors/vscode/test.js                  the protocol, against small servers written here
//     node editors/vscode/test.js fortis [FOLDER]  and the whole extension, against a real `fortis lsp`, with files in FOLDER
//
// A test that waits for something gives up after a minute. tests/python/documentation/test_editors.py runs the first, and the
// gate's `lsp` step (conformance/tools/lsp_check.py) the second.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const Module = require("node:module");
const path = require("node:path");
const { pathToFileURL, fileURLToPath } = require("node:url");
const { Client, Reader, frame } = require("./client.js");

const tests = [];
const test = (title, run) => tests.push([title, run]);

async function until(what, holds) {
  const deadline = Date.now() + 60000;
  for (;;) {
    const got = holds();
    if (got) return got;
    if (Date.now() > deadline) throw new Error(`never: ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

// -- the protocol -------------------------------------------------------------------------------------------------------

test("a message is read wherever the chunks end, and its length counts bytes", () => {
  const sent = [{ id: 1, result: "café \u{1F600}" }, { method: "x", params: { text: "a\r\n\r\nb" } }, { id: 2 }];
  const bytes = Buffer.concat(sent.map(frame));
  for (const size of [1, 2, 3, 7, 50, bytes.length]) {
    const got = [];
    const reader = new Reader((message) => got.push(message));
    for (let i = 0; i < bytes.length; i += size) reader.push(bytes.subarray(i, i + size));
    assert.deepEqual(got, sent);
  }
  const other = [];
  new Reader((message) => other.push(message)).push(Buffer.from('Content-Type: x\r\ncontent-length: 2\r\n\r\n{}'));
  assert.deepEqual(other, [{}]);
  assert.throws(() => new Reader(() => {}).push(Buffer.from("X: 1\r\n\r\n{}")), /without its length/);
  assert.throws(() => new Reader(() => {}).push(Buffer.alloc(9000, "usage: ")), /no message of the protocol/);
});

/** A server of a few lines: BODY is run for each message `m`, with `say(message)`, `seen` (all so far) and `frame`. */
function server(body, handlers = {}, options = {}) {
  const program = `const { Reader, frame } = require(${JSON.stringify(path.join(__dirname, "client.js"))}); const seen = [];
    const say = (m) => process.stdout.write(frame({ jsonrpc: "2.0", ...m }));
    const reader = new Reader((m) => { seen.push(m);
      if (m.method === "initialize") return say({ id: m.id, result: { capabilities: {}, serverInfo: { name: "small", version: "1" } } });
      if (m.method === "shutdown") return say({ id: m.id, result: null });
      if (m.method === "exit") process.exit(0);
      ${body} });
    process.stdin.on("data", (c) => reader.push(c)); process.stdin.on("end", () => process.exit(1));`;
  const events = [];
  const client = new Client(process.execPath, {
    notification: (method, params) => events.push({ method, params }), log: (text) => events.push({ log: text }), ended: (reason) => events.push({ ended: reason }), ...handlers,
  }, { args: ["-e", program], delay: 20, ...options });
  return { client, events };
}

test("a burst of edits is sent once, and before any question about the text", async () => {
  const { client } = server('if (m.method === "seen") say({ id: m.id, result: seen.slice(1, -1) });', {}, { delay: 60000 });
  await client.start();
  client.open("file:///a.ft", 1, "a");
  let text = "a";
  for (let i = 2; i < 50; i++) client.change("file:///a.ft", () => ({ version: i, text: (text += "b") }));
  client.change("file:///gone.ft", () => ({ version: 1, text: "x" }));
  client.close("file:///gone.ft");
  const seen = await client.request("seen", {});
  assert.deepEqual(seen.map((m) => m.method), ["initialized", "textDocument/didOpen", "textDocument/didClose", "textDocument/didChange"]);
  assert.deepEqual(seen[3].params, { textDocument: { uri: "file:///a.ft", version: 49 }, contentChanges: [{ text: "ab" }] });
  await client.stop();
});

test("questions are asked one at a time, and one that is no longer wanted is not asked", async () => {
  const { client } = server('if (m.method === "slow") setTimeout(() => say({ id: m.id, result: seen.filter((x) => x.id > 1).map((x) => x.params.n) }), 100); if (m.method === "bad") say({ id: m.id, error: { code: 1, message: "no" } });');
  await client.start();
  let typing = true;
  const wanted = () => !typing;
  const first = client.request("slow", { n: 0 });
  const dropped = [1, 2, 3, 4].map((n) => client.request("slow", { n }, () => false));
  const refused = assert.rejects(client.request("bad", { n: 5 }), /no/);
  const last = client.request("slow", { n: 6 }, wanted);
  typing = false; // what counts is whether it is wanted when its turn comes
  assert.deepEqual(await first, [0]);
  assert.deepEqual(await Promise.all(dropped), [undefined, undefined, undefined, undefined]);
  await refused;
  assert.deepEqual(await last, [0, 5, 6]);
  await client.stop();
});

test("an edit is sent once typing pauses, with no question asked", async () => {
  const { client, events } = server('if (m.method === "textDocument/didChange") say({ method: "got", params: m.params.contentChanges[0].text });');
  await client.start();
  client.change("file:///a.ft", () => ({ version: 2, text: "typed" }));
  assert.deepEqual(await until("the edit arrives", () => events[0]), { method: "got", params: "typed" });
  await client.stop();
});

test("a refusal rejects its own question, and a question of the server's is refused", async () => {
  const { client } = server('if (m.method === "bad") { say({ id: 99, method: "workspace/configuration", params: {} }); say({ id: m.id, error: { code: -32803, message: "not formatted" } }); } if (m.method === "good") say({ id: m.id, result: seen.find((x) => x.id === 99).error.code });');
  await client.start();
  await assert.rejects(client.request("bad", {}), /not formatted/);
  assert.equal(await client.request("good", {}), -32601);
  await client.stop();
  await assert.rejects(client.request("good", {}), /not running/);
});

test("a server that ends says so once, with its last words, and stopping one says nothing", async () => {
  const { client, events } = server('if (m.method === "die") { process.stderr.write("first\\nthe reason\\n", () => process.exit(3)); }');
  await client.start();
  await assert.rejects(client.request("die", {}), /status 3: the reason/);
  assert.deepEqual(events.filter((e) => e.ended), [{ ended: "it ended with status 3: the reason" }]);
  await client.stop();
  const quiet = server("");
  await quiet.client.start();
  await quiet.client.stop();
  assert.deepEqual(quiet.events, []);
  assert.equal(quiet.client.process.exitCode, 0);
});

test("a server that answers nothing is stopped by force", async () => {
  const { client } = server("", {}, { patience: 200 });
  await client.start();
  client.process.stdin.write(frame({ jsonrpc: "2.0", method: "x" }));
  client.write = () => {}; // it never hears `shutdown`
  client.process.stdin.end = () => {};
  await client.stop();
  assert.ok(client.process.signalCode || client.process.exitCode !== null);
});

test("a command that is no language server is refused with the reason", async () => {
  const start = (command, args, options) => new Client(command, { log() {}, notification() {}, ended() { assert.fail("it never started"); } }, { args, ...options }).start();
  await assert.rejects(start("fortis-no-such-command", []), /no such command/);
  await assert.rejects(start(process.execPath, ["-e", 'console.error("fortis: build the production tools first"); process.exitCode = 3']), /status 3: fortis: build the production tools first/);
  await assert.rejects(start(process.execPath, ["-e", 'process.stdout.write("hello\\r\\n\\r\\n"); setTimeout(() => {}, 60000)']), /without its length/);
  await assert.rejects(start(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { hello: 200 }), /did not answer/);
});

// -- the extension, with a stand-in for the parts of Visual Studio Code's interface that it uses -----------------------------

function editor({ trusted = true, command }) {
  const shown = { messages: [], status: [], log: "", diagnostics: new Map(), item: {} };
  const on = {};
  const event = (title) => (run) => ((on[title] = run), { dispose() {} });
  class Position { constructor(line, character) { Object.assign(this, { line, character }); } }
  class Range {
    constructor(a, b, c, d) { this.start = new Position(a, b); this.end = new Position(c, d); }
    isEqual(o) { return JSON.stringify(this) === JSON.stringify(o); }
  }
  class Uri {
    constructor(text) { this.text = text; this.scheme = text.split(":")[0]; }
    static parse(text) { return new Uri(text); }
    toString() { return this.text; }
  }
  class WorkspaceEdit { constructor() { this.edits = []; } replace(uri, range, newText) { this.edits.push({ uri: uri.toString(), range, newText }); } }
  const provide = {};
  const vscode = {
    Position, Range, Uri, WorkspaceEdit,
    Diagnostic: class { constructor(range, message, severity) { Object.assign(this, { range, message, severity }); } },
    CodeAction: class { constructor(title, kind) { Object.assign(this, { title, kind }); } },
    DocumentSymbol: class { constructor(title, detail, kind, range, selectionRange) { Object.assign(this, { name: title, detail, kind, range, selectionRange }); } },
    TextEdit: { replace: (range, newText) => ({ range, newText }) },
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 }, LanguageStatusSeverity: { Information: 0, Warning: 1, Error: 2 }, CodeActionKind: { QuickFix: { value: "quickfix" } },
    workspace: {
      isTrusted: trusted, textDocuments: [], getConfiguration: () => ({ get: () => command }),
      createFileSystemWatcher: () => ({ onDidCreate: event("created"), onDidChange: event("written"), onDidDelete: event("deleted"), dispose() {} }),
      onDidOpenTextDocument: event("open"), onDidChangeTextDocument: event("change"), onDidSaveTextDocument: event("save"), onDidCloseTextDocument: event("close"),
      onDidGrantWorkspaceTrust: event("trust"), onDidChangeConfiguration: event("configuration"),
    },
    window: {
      createOutputChannel: () => ({ append: (t) => (shown.log += t), appendLine: (t) => (shown.log += `${t}\n`), show() {}, dispose() {} }),
      showErrorMessage: async (text) => void shown.messages.push(text), setStatusBarMessage: (text) => shown.status.push(text),
    },
    languages: {
      createDiagnosticCollection: () => ({ set: (uri, list) => shown.diagnostics.set(uri.toString(), list), clear: () => shown.diagnostics.clear(), dispose() {} }),
      createLanguageStatusItem: () => Object.assign(shown.item, { dispose() {} }),
      registerCodeActionsProvider: (_, p) => ((provide.actions = p), { dispose() {} }), registerDocumentFormattingEditProvider: (_, p) => ((provide.format = p), { dispose() {} }),
      registerDocumentSymbolProvider: (_, p) => ((provide.symbols = p), { dispose() {} }),
    },
    commands: { registerCommand: (title, run) => ((on[title] = run), { dispose() {} }), executeCommand() {} },
  };
  const load = Module._load;
  Module._load = (request, ...rest) => (request === "vscode" ? vscode : load(request, ...rest));
  delete require.cache[require.resolve("./extension.js")];
  const extension = require("./extension.js");
  Module._load = load;
  const context = { subscriptions: [] };
  return {
    vscode, shown, on, provide, start: () => extension.activate(context),
    async finish() { await extension.deactivate(); for (const part of context.subscriptions) part.dispose(); },
    open(file, text, languageId = "fortis") {
      const document = { uri: new Uri(pathToFileURL(file).href), languageId, version: 1, text, getText() { return this.text; } };
      vscode.workspace.textDocuments.push(document);
      if (on.open) on.open(document);
      return document;
    },
    type(document, text) { document.text = text; document.version += 1; on.change({ document, contentChanges: [{}] }); },
  };
}

/** A text with edits applied; positions count UTF-16 units, as a JavaScript string does. */
function applied(text, edits) {
  const lines = text.split("\n");
  const at = ({ line, character }) => lines.slice(0, line).reduce((n, l) => n + l.length + 1, 0) + character;
  for (const e of [...edits].sort((a, b) => at(b.range.start) - at(a.range.start))) text = text.slice(0, at(e.range.start)) + e.newText + text.slice(at(e.range.end));
  return text;
}

test("nothing is started in an untrusted workspace", async () => {
  const at = editor({ trusted: false, command: "fortis-no-such-command" });
  const document = at.open(__filename, "func main() {}\n");
  await at.start();
  at.type(document, "func\n");
  await at.on["fortis.restart"]();
  assert.deepEqual([at.shown.messages, at.shown.log], [[], ""]); // the command, which does not exist, was not tried
  assert.match(at.shown.item.text, /not trusted/);
  assert.equal(await at.provide.format.provideDocumentFormattingEdits(document, {}, {}), undefined);
  // once it is trusted, it is
  at.vscode.workspace.isTrusted = true;
  await at.on.trust();
  assert.match(at.shown.messages[0], /cannot be started: there is no such command\. The setting fortis\.path/);
  await at.finish();
});

// One misspelt name, whose record has the correction, after characters that are two UTF-16 units each.
const FAULT = 'pure func twice(total: Int<0..9>) (String, Int) => ("\u{1F600}\u{1F600}", totl * 2)\n';

function realTests(command, folder) {
  test("diagnostics, a quick fix, formatting and the outline come from the server", async () => {
    const at = editor({ command });
    const file = path.join(folder, "editor session.ft"); // a space, which the file's address escapes
    fs.writeFileSync(file, "func main() {}\n");
    const other = at.open(path.join(folder, "notes.txt"), "func (", "plaintext");
    const document = at.open(file, FAULT); // open before the server is ready, and not saved
    await at.start();
    const uri = document.uri.toString();
    const first = (await until("a diagnostic", () => (at.shown.diagnostics.get(uri) || []).length && at.shown.diagnostics.get(uri)))[0];
    assert.deepEqual([first.source, first.severity, first.code], ["fortis", 0, "E-NAM-001"]);
    assert.equal(FAULT.slice(first.range.start.character, first.range.end.character), "totl");
    const token = { isCancellationRequested: false };
    const [action] = await at.provide.actions.provideCodeActions(document, first.range, { diagnostics: [first] }, token);
    assert.deepEqual(action.diagnostics, [first]);
    assert.deepEqual(new Set(action.edit.edits.map((e) => e.uri)), new Set([uri]));
    const fixed = applied(FAULT, action.edit.edits);
    assert.equal(fixed, FAULT.replace("totl", "total"));
    at.type(document, fixed);
    await until("the quick fix clears it", () => at.shown.diagnostics.get(uri).length === 0);
    // formatting, and a text that is refused, right after an edit that has not been sent
    at.type(document, 'func main() {\n        let s = "\u{1F600}"\n}\n');
    const edits = await at.provide.format.provideDocumentFormattingEdits(document, { tabSize: 2, insertSpaces: true }, token);
    assert.equal(applied(document.text, edits), 'func main() {\n  let s = "\u{1F600}"\n}\n');
    at.type(document, "func (\n");
    assert.equal(await at.provide.format.provideDocumentFormattingEdits(document, { tabSize: 2, insertSpaces: true }, token), undefined);
    assert.match(at.shown.status[0], /not formatted/);
    at.type(document, "class Box {\n  export side: Int\n\n  export pure func double(self) Int => self.side\n}\n");
    const [box] = await at.provide.symbols.provideDocumentSymbols(document, token);
    assert.deepEqual([box.name, box.kind, box.children.map((c) => c.name)], ["Box", 4, ["double"]]); // SymbolKind.Class is 4 in the editor, 5 in the protocol
    at.on.close(document);
    at.on.close(other);
    await until("closing the file clears it", () => at.shown.diagnostics.get(uri).length === 0);
    assert.equal(fs.readFileSync(file, "utf8"), "func main() {}\n"); // nothing was written
    await at.finish();
    assert.deepEqual(at.shown.messages, []);
  });

  test("a server that dies is started again, with the files that are open", async () => {
    const at = editor({ command });
    await at.start();
    const document = at.open(path.join(folder, "again.ft"), "func main() {\n  missing()\n}\n");
    const uri = document.uri.toString();
    await until("a diagnostic", () => (at.shown.diagnostics.get(uri) || []).length);
    const pid = Number(/pid (\d+)/.exec(at.shown.log)?.[1]);
    process.kill(pid, "SIGKILL");
    await until("it is cleared", () => !at.shown.diagnostics.has(uri));
    await until("it is back", () => (at.shown.diagnostics.get(uri) || []).length);
    await at.finish();
  });
}

async function main([command, folder]) {
  if (command) realTests(command, fs.realpathSync(folder || fs.mkdtempSync(path.join(require("node:os").tmpdir(), "fortis-editor-"))));
  let failed = 0;
  for (const [title, run] of tests) {
    try {
      await run();
      console.log(`ok: ${title}`);
    } catch (error) {
      failed += 1;
      console.log(`FAILED: ${title}\n${error.stack}`);
    }
  }
  console.log(`${tests.length - failed} of ${tests.length} passed`);
  process.exit(failed ? 1 : 0);
}

main(process.argv.slice(2));
