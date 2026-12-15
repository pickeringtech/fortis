"use strict";
// The editor's side of the Language Server Protocol (LSP 3.17), as far as `fortis lsp` speaks it, over the server's standard
// input and output. Nothing here knows Visual Studio Code: extension.js does, and test.js runs both without it.

const { spawn } = require("node:child_process");

/** A message as the protocol frames it: its length in bytes, a blank line, then JSON. */
function frame(message) {
  const body = Buffer.from(JSON.stringify(message), "utf8");
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "latin1"), body]);
}

/** Cuts what the server writes into messages, wherever its chunks end, and gives each to `deliver`. */
class Reader {
  constructor(deliver) {
    this.deliver = deliver;
    this.rest = Buffer.alloc(0);
  }

  push(chunk) {
    this.rest = Buffer.concat([this.rest, chunk]);
    for (;;) {
      const blank = this.rest.indexOf("\r\n\r\n");
      if (blank < 0) {
        if (this.rest.length > 8192) throw new Error("it wrote something that is no message of the protocol");
        return;
      }
      const length = /^content-length: *(\d+)\s*$/im.exec(this.rest.toString("latin1", 0, blank));
      if (!length) throw new Error("it wrote a message without its length");
      const end = blank + 4 + Number(length[1]);
      if (this.rest.length < end) return;
      const body = this.rest.toString("utf8", blank + 4, end);
      this.rest = this.rest.subarray(end);
      this.deliver(JSON.parse(body));
    }
  }
}

/**
 * One run of the server.
 *
 * `handlers.notification(method, params)` is given what the server says unasked, `handlers.log(text)` what it writes to
 * standard error, and `handlers.ended(reason)` is called once if it ends without being stopped.
 */
class Client {
  constructor(command, handlers, { args = ["lsp"], cwd, delay = 150, patience = 2000, hello = 20000 } = {}) {
    Object.assign(this, { command, args, cwd, handlers, delay, patience, hello });
    this.waiting = new Map(); // the requests not yet answered, by id
    this.changed = new Map(); // the documents edited since they were last sent: uri -> a function that reads the document
    this.turn = Promise.resolve(); // the last question asked
    this.nextId = 1;
    this.ready = false;
    this.over = false;
    this.lastWords = "";
  }

  /** Start the server and agree the protocol. Rejects with the reason when that fails. */
  async start() {
    this.process = spawn(this.command, this.args, { cwd: this.cwd, stdio: "pipe", windowsHide: true });
    const reader = new Reader((message) => this.receive(message));
    this.process.stdout.on("data", (chunk) => {
      try {
        reader.push(chunk);
      } catch (error) {
        this.end(error.message);
        this.process.kill();
      }
    });
    this.process.stderr.on("data", (chunk) => {
      this.lastWords = (this.lastWords + chunk.toString("utf8")).slice(-2000);
      this.handlers.log(chunk.toString("utf8"));
    });
    // a write to a server that has gone fails here; its exit says why
    this.process.stdin.on("error", () => {});
    this.process.on("error", (error) => this.end(error.code === "ENOENT" ? "there is no such command" : error.message));
    this.exited = new Promise((resolve) => this.process.on("close", (status, signal) => {
      const said = this.lastWords.trim().split("\n").pop();
      this.end(`it ended with ${signal ? `signal ${signal}` : `status ${status}`}${said ? `: ${said}` : ""}`);
      resolve();
    }));
    // a command of the same name that is no language server may wait for ever
    const late = setTimeout(() => {
      this.end("it did not answer");
      this.process.kill();
    }, this.hello);
    const { serverInfo, capabilities } = await this.ask("initialize", {
      processId: process.pid,
      rootUri: null,
      capabilities: { general: { positionEncodings: ["utf-16"] }, textDocument: { publishDiagnostics: { versionSupport: true } } },
    }).finally(() => clearTimeout(late));
    this.ready = true;
    this.notify("initialized", {});
    this.serverInfo = serverInfo;
    return capabilities;
  }

  receive(message) {
    if (message.method !== undefined) {
      if (message.id === undefined) this.handlers.notification(message.method, message.params);
      else this.write({ id: message.id, error: { code: -32601, message: `${message.method} is not served` } });
      return;
    }
    const request = this.waiting.get(message.id);
    this.waiting.delete(message.id);
    if (!request) return;
    if (message.error) request.reject(new Error(message.error.message));
    else request.resolve(message.result);
  }

  /** The server has gone, or speaks another language: every open question is answered with the reason. */
  end(reason) {
    if (this.over) return;
    const wasReady = this.ready;
    this.over = true;
    this.ready = false;
    clearTimeout(this.timer);
    for (const request of this.waiting.values()) request.reject(new Error(reason));
    this.waiting.clear();
    if (wasReady && !this.stopping) this.handlers.ended(reason);
  }

  write(message) {
    if (!this.over) this.process.stdin.write(frame({ jsonrpc: "2.0", ...message }));
  }

  ask(method, params) {
    return new Promise((resolve, reject) => {
      if (this.over) return reject(new Error("the language server is not running"));
      const id = this.nextId++;
      this.waiting.set(id, { resolve, reject });
      this.write({ id, method, params });
    });
  }

  notify(method, params) {
    if (this.ready) this.write({ method, params });
  }

  /**
   * Ask the server something about the documents as they are now: the edits it has not seen go first.
   *
   * One question is asked at a time, because the server checks the package as it is before it answers each, and an editor has
   * questions at every pause in the typing. One that is no longer `wanted` when its turn comes is not asked, and is answered
   * undefined, so a package that takes seconds to check is checked as it is now, and not as it was at each pause.
   */
  request(method, params, wanted = () => true) {
    const answer = this.turn.then(() => {
      if (!wanted()) return undefined;
      if (!this.ready) throw new Error("the language server is not running");
      this.flush();
      return this.ask(method, params);
    });
    this.turn = answer.catch(() => {});
    return answer;
  }

  // -- documents: the server takes whole texts ----------------------------------------------------------------------

  open(uri, version, text) {
    this.notify("textDocument/didOpen", { textDocument: { uri, languageId: "fortis", version, text } });
  }

  /** A document was edited. Its text is read and sent once typing pauses, so a burst of edits is one check. */
  change(uri, read) {
    this.changed.set(uri, read);
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.flush(), this.delay);
  }

  flush() {
    clearTimeout(this.timer);
    for (const [uri, read] of this.changed) {
      const { version, text } = read();
      this.notify("textDocument/didChange", { textDocument: { uri, version }, contentChanges: [{ text }] });
    }
    this.changed.clear();
  }

  saved(uri) {
    this.flush();
    this.notify("textDocument/didSave", { textDocument: { uri } });
  }

  close(uri) {
    this.changed.delete(uri);
    this.notify("textDocument/didClose", { textDocument: { uri } });
  }

  /** End the server as the protocol asks, or by force when it does not answer in time. */
  async stop() {
    if (!this.process) return;
    this.stopping = true;
    const late = setTimeout(() => this.process.kill(), this.patience);
    if (this.ready) await this.ask("shutdown", null).then(() => this.notify("exit", null), () => {});
    this.process.stdin.end();
    if (this.process.pid !== undefined) await this.exited;
    clearTimeout(late);
  }
}

module.exports = { Client, Reader, frame };
