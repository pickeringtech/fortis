"use strict";
// Fortis in Visual Studio Code: starts `fortis lsp` and shows what it says. The grammar and the language's settings work without
// it, and it starts nothing until the workspace is trusted: a checked package names other files, and its folder chose them.

const os = require("node:os");
const path = require("node:path");
const vscode = require("vscode");
const { Client } = require("./client.js");

const FILES = { language: "fortis", scheme: "file" };
// a server that ends this often in this time is not started again unasked
const ENDS = 4;
const WITHIN = 3 * 60 * 1000;

let session;

const toRange = ({ start, end }) => new vscode.Range(start.line, start.character, end.line, end.character);
const ours = (document) => document.languageId === FILES.language && document.uri.scheme === FILES.scheme;
const name = (document) => ({ uri: document.uri.toString() });

function toDiagnostic(given) {
  const severity = [undefined, vscode.DiagnosticSeverity.Error, vscode.DiagnosticSeverity.Warning, vscode.DiagnosticSeverity.Information, vscode.DiagnosticSeverity.Hint][given.severity];
  const diagnostic = new vscode.Diagnostic(toRange(given.range), given.message, severity);
  diagnostic.source = given.source;
  diagnostic.code = given.code;
  return diagnostic;
}

function toAction(given, shown) {
  const action = new vscode.CodeAction(given.title, vscode.CodeActionKind.QuickFix);
  action.edit = new vscode.WorkspaceEdit();
  for (const [uri, edits] of Object.entries(given.edit.changes)) {
    for (const edit of edits) action.edit.replace(vscode.Uri.parse(uri), toRange(edit.range), edit.newText);
  }
  action.diagnostics = shown.filter((d) => given.diagnostics.some((g) => g.code === d.code && g.message === d.message && toRange(g.range).isEqual(d.range)));
  return action;
}

function toSymbol(given) {
  const symbol = new vscode.DocumentSymbol(given.name, given.detail || "", given.kind - 1, toRange(given.range), toRange(given.selectionRange)); // LSP counts kinds from 1
  symbol.children = (given.children || []).map(toSymbol);
  return symbol;
}

class Session {
  constructor() {
    this.output = vscode.window.createOutputChannel("Fortis");
    this.diagnostics = vscode.languages.createDiagnosticCollection("fortis");
    this.status = vscode.languages.createLanguageStatusItem("fortis", FILES);
    this.status.name = "Fortis";
    this.ends = [];
    this.turn = Promise.resolve(); // starts and stops, one at a time
  }

  dispose() {
    clearTimeout(this.again);
    clearTimeout(this.telling);
    for (const part of [this.output, this.diagnostics, this.status]) part.dispose();
  }

  say(text, severity) {
    this.status.text = text;
    this.status.severity = severity === undefined ? vscode.LanguageStatusSeverity.Information : severity;
  }

  /** The command to run: the setting, with `~` as the home folder. */
  command() {
    const command = (vscode.workspace.getConfiguration("fortis").get("path") || "").trim() || "fortis";
    return /^~[\\/]/.test(command) ? path.join(os.homedir(), command.slice(2)) : command;
  }

  restart() {
    clearTimeout(this.again);
    this.turn = this.turn.then(() => this.halt()).then(() => this.start());
    return this.turn;
  }

  async halt() {
    const client = this.client;
    this.client = undefined;
    this.diagnostics.clear();
    if (client) await client.stop();
  }

  async start() {
    if (!vscode.workspace.isTrusted) return this.say("Not checked: the workspace is not trusted", vscode.LanguageStatusSeverity.Warning);
    const command = this.command();
    const client = new Client(command, {
      notification: (method, params) => this.told(client, method, params),
      log: (text) => this.output.append(text),
      ended: (reason) => this.ended(client, reason),
    }, { cwd: os.homedir() }); // never the workspace's folder, where a file of the command's name could stand for it
    this.client = client;
    try {
      await client.start();
    } catch (error) {
      this.client = undefined;
      this.say("The language server is not running", vscode.LanguageStatusSeverity.Error);
      this.output.appendLine(`${command} lsp: ${error.message}`);
      this.offer(`Fortis: \`${command} lsp\` cannot be started: ${error.message}. The setting fortis.path names the command.`, "Open Settings");
      return;
    }
    this.output.appendLine(`${command} lsp: ${client.serverInfo.name} ${client.serverInfo.version}, pid ${client.process.pid}`);
    this.say(`Fortis ${client.serverInfo.version}`);
    for (const document of vscode.workspace.textDocuments) this.opened(document);
  }

  /** Show a message, not waiting for its buttons. */
  offer(message, ...buttons) {
    vscode.window.showErrorMessage(message, ...buttons).then((chosen) => {
      if (chosen === "Open Settings") vscode.commands.executeCommand("workbench.action.openSettings", "fortis.path");
      if (chosen === "Show Log") this.output.show();
      if (chosen === "Restart") this.restart();
    });
  }

  /** The server ended by itself: start it again, unless it keeps ending. */
  ended(client, reason) {
    if (client !== this.client) return;
    this.client = undefined;
    this.diagnostics.clear();
    this.output.appendLine(`the language server ended: ${reason}`);
    const now = Date.now();
    this.ends = [...this.ends.filter((t) => now - t < WITHIN), now];
    if (this.ends.length < ENDS) {
      this.again = setTimeout(() => this.restart(), 500);
      return;
    }
    this.ends = [];
    this.say("The language server is not running", vscode.LanguageStatusSeverity.Error);
    this.offer(`Fortis: the language server ended ${ENDS} times in a few minutes: ${reason}`, "Restart", "Show Log");
  }

  told(client, method, params) {
    if (client !== this.client) return;
    if (method === "textDocument/publishDiagnostics") this.diagnostics.set(vscode.Uri.parse(params.uri), params.diagnostics.map(toDiagnostic));
    else if (method === "window/showMessage") this.offer(params.message);
    else if (method === "window/logMessage") this.output.appendLine(params.message);
  }

  opened(document) {
    if (this.client && ours(document)) this.client.open(document.uri.toString(), document.version, document.getText());
  }

  edited({ document, contentChanges }) {
    if (this.client && ours(document) && contentChanges.length) this.client.change(document.uri.toString(), () => ({ version: document.version, text: document.getText() }));
  }

  saved(document) {
    if (this.client && ours(document)) this.client.saved(document.uri.toString());
  }

  closed(document) {
    if (this.client && ours(document)) this.client.close(document.uri.toString());
  }

  /** A file changed on disk, by this editor or another program (a branch switched). Many at once are told together. */
  touched(uri, type) {
    this.files = this.files || [];
    this.files.push({ uri: uri.toString(), type });
    clearTimeout(this.telling);
    this.telling = setTimeout(() => {
      if (this.client) this.client.notify("workspace/didChangeWatchedFiles", { changes: this.files });
      this.files = [];
    }, 200);
  }

  /** The server's answer, or undefined: with no server, when it refuses, or when the editor no longer wants it. */
  async ask(method, params, token, refused) {
    if (!this.client) return undefined;
    try {
      const answer = await this.client.request(method, params, () => !token.isCancellationRequested);
      return token.isCancellationRequested ? undefined : answer;
    } catch (error) {
      this.output.appendLine(`${method}: ${error.message}`);
      if (refused) refused(error.message);
      return undefined;
    }
  }

  async provideCodeActions(document, range, context, token) {
    const only = context.only ? [context.only.value] : undefined;
    const answer = await this.ask("textDocument/codeAction", { textDocument: name(document), range: { start: range.start, end: range.end }, context: { diagnostics: [], only } }, token);
    return answer && answer.map((action) => toAction(action, context.diagnostics));
  }

  async provideDocumentFormattingEdits(document, options, token) {
    const refused = (why) => vscode.window.setStatusBarMessage(`Fortis: ${why}`, 8000); // not a dialog: format on save asks often
    const answer = await this.ask("textDocument/formatting", { textDocument: name(document), options: { tabSize: options.tabSize, insertSpaces: options.insertSpaces } }, token, refused);
    return answer && answer.map((edit) => vscode.TextEdit.replace(toRange(edit.range), edit.newText));
  }

  async provideDocumentSymbols(document, token) {
    const answer = await this.ask("textDocument/documentSymbol", { textDocument: name(document) }, token);
    return answer && answer.map(toSymbol);
  }
}

async function activate(context) {
  session = new Session();
  const watcher = vscode.workspace.createFileSystemWatcher("**/{*.ft,project.yaml,fortis.lock}");
  context.subscriptions.push(
    session,
    watcher,
    watcher.onDidCreate((uri) => session.touched(uri, 1)),
    watcher.onDidChange((uri) => session.touched(uri, 2)),
    watcher.onDidDelete((uri) => session.touched(uri, 3)),
    vscode.workspace.onDidOpenTextDocument((document) => session.opened(document)),
    vscode.workspace.onDidChangeTextDocument((event) => session.edited(event)),
    vscode.workspace.onDidSaveTextDocument((document) => session.saved(document)),
    vscode.workspace.onDidCloseTextDocument((document) => session.closed(document)),
    vscode.workspace.onDidGrantWorkspaceTrust(() => session.restart()),
    vscode.workspace.onDidChangeConfiguration((event) => event.affectsConfiguration("fortis.path") && session.restart()),
    vscode.languages.registerCodeActionsProvider(FILES, session, { providedCodeActionKinds: [vscode.CodeActionKind.QuickFix] }),
    vscode.languages.registerDocumentFormattingEditProvider(FILES, session),
    vscode.languages.registerDocumentSymbolProvider(FILES, session),
    vscode.commands.registerCommand("fortis.restart", () => session.restart()),
  );
  await session.restart();
}

async function deactivate() {
  if (session) await session.halt();
}

module.exports = { activate, deactivate };
