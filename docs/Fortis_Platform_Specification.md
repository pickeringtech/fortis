# Fortis Platform Specification

**Document:** FSPEC-0.2 / Platform • **Date:** 10 December 2026, for Fortis 1.1.0 (first issued 22 October 2026) • **Status:** normative baseline for the kits, which Fortis 1.1.0 implements. Companion to the Fortis Language Reference and the Fortis Delivery Programme. The overview document (`Fortis_Specification.md`) defines the epistemic conventions that apply here. A code block marked `// accept`, `// reject:` or `// execute:` is extracted into the conformance corpus and held to its marker as the Language Reference's are (its section 0); a block marked `// illustrative` shows a shape and is not run.

## Contents

- [1. Overview: kits, packages and the compatibility set](#1-overview-kits-packages-and-the-compatibility-set)
- [2. Runtime host kit](#2-runtime-host-kit)
- [3. Dependency injection kit](#3-dependency-injection-kit)
- [4. HTTP kit](#4-http-kit)
- [5. Data kit](#5-data-kit)
- [6. Telemetry kit](#6-telemetry-kit)
- [7. Web UI kit (a library)](#7-web-ui-kit-a-library)
- [8. Security kit](#8-security-kit)
- [9. Packages, scaffolds and supply chain](#9-packages-scaffolds-and-supply-chain)
- [10. Configuration and deployment](#10-configuration-and-deployment)
- [11. Developer tooling](#11-developer-tooling)
- [12. Standard contracts](#12-standard-contracts)
- [Appendix A. Requirement ID rename table](#appendix-a-requirement-id-rename-table)

---

## 1. Overview: kits, packages and the compatibility set

A **kit** is a named, separately versioned set of packages that an application imports to get one area of platform behaviour: an HTTP server, a database layer, telemetry, a web UI. Kits sit on top of Fortis Language 1.0 and are ordinary libraries: they are written in Fortis (with trusted Rust adapters where the Language Reference permits), they obey every language rule, and nothing in the language core depends on any of them. An application that imports no kit is a plain Fortis program.

### 1.1 What a kit is

Each kit consists of:

- one or more packages whose names begin with `fortis.` and are listed in 1.2 (`fortis.http` with modules such as `server`; the Web UI kit's five packages `fortis.web.ssr`, `fortis.web.components`, `fortis.web.forms`, `fortis.web.spa`, `fortis.web.pwa`, each with a root module); no kit package is named after a core module (`prelude`, `text`, `collections`, `numeric`, `time`, `money`, `host`), and the Language Reference's longest-declared-prefix rule splits every import unambiguously because 1.2 is the only source of package names;
- a kit version, independent of the language version;
- a published feature-set table stating on which targets the kit's packages exist;
- its own gate in the Delivery Programme and its own acceptance application;
- the aspects it declares (such as `get`, `post`, `transactional`) and, for declarations that are not function-shaped, the declarative heads it defines (`model`, `component`, `context`), each with a versioned validator and a documented elaboration into ordinary typed declarations.

A declarative head is not a parser extension. The Language Reference, section Reserved declaration heads for kits, reserves the head words and fixes their outer syntax; the kit defines what the body means and how it elaborates. The core grammar provides exactly four extension slots, and a kit MUST use only these:

1. **Head blocks**: `model`, `component`, `view`, `context`, `application`, `explore`, each optionally prefixed by `server`, `client` or `hybrid`. The body is validated by the owning kit's versioned schema.
2. **The `inject` member slot**: `[export] inject [lazy] name: Type` inside a class body (Dependency injection kit; `export` exports the field the slot becomes, X-138).
3. **Aspects**: declared by the kit with the core `aspect` mechanism (Language Reference, section Effects and contracts) and applied with `@name(args)` above a function head; these are ordinary declarations and need no slot of their own. There are no attributes on enum variants.
4. **Test tables**: the `cases` syntax of test declarations.

A kit MUST NOT introduce tokens, grammar rules or effects that the core does not already know.

Head words and the observation schema words (`observation`, `required`, `version`, `encoding`) are reserved words of the core and are never imported; an `import` lists the types, functions and aspects a kit package exports.

### 1.2 Kits defined by this document

| Kit | Packages (minimum) | Depends on | Heads it defines |
|---|---|---|---|
| Runtime host | `fortis.runtime` (root module with `Application`, `Server`-style lifecycle types; module `executor`); capability types stay in the core module `fortis.host` | core | `application` |
| Dependency injection | `fortis.di` | host | `context`; the `inject` and `provide` declarations |
| HTTP | one package `fortis.http` with a root module and the modules `server`, `client`, `openapi`, `sdk` (imported as `fortis.http.server`, …) | host, di, telemetry | none; aspects `http`, `get`, `post`, `put`, `patch`, `delete` |
| Data | one package `fortis.data` with a root module and the modules `postgres`, `sqlite`, `jobs`, `cache` | host, di, telemetry | `model`; aspects `job`, `schedule` |
| Mail | one package `fortis.mail`, a single module (4.7; X-1419, for review) | host, http, web | none |
| Telemetry | one package `fortis.telemetry` with a root module and the modules `otel`, `archive`, `finops` | host | none (the `observation` head is core) |
| Web UI | five separate packages, each with a root module: `fortis.web.ssr`, `fortis.web.components`, `fortis.web.forms`, `fortis.web.spa`, `fortis.web.pwa` | http, di, telemetry | `view` (standalone, `fortis.web.ssr`); `component` (with `state`, `resource`, `action`, `view` inside its body, `fortis.web.components`) |
| Security | one package `fortis.security` with a root module and the modules `auth`, `secrets` | host | none |
| Codecs | one package `fortis.codec` with a root module and the modules `json`, `yaml`, `csv`, `toml`, `msgpack`, each providing its `…Serialised`/`…Deserialised` mixins over the core `Encodable`/`Decodable` tree | core (`alloc` feature set) | none |
| Packages and scaffolds | toolchain (`fortis package`, `fortis scaffold`) | core | none (scaffold manifests are YAML) |
| Configuration and deployment | toolchain and `fortis.config` | host | none |
| Developer tooling | toolchain (VM, daemon, agent protocol, dashboard) | core | `explore` |

The last three rows are mostly toolchain components (the package manager, the scaffold engine, the VM, the daemon, the agent protocol), which are not kits (Programme PROG-PRD-38); they are listed for what a project uses of them: the `fortis package` and `fortis scaffold` commands, `fortis.config` and the `explore` head.

### 1.3 The compatibility set

A **compatibility set** is a published tuple: one language version, one version of each kit, one toolchain version. Kits are tested together only within a published set. An application's `project.yaml` names the set it builds against; the lockfile pins every package digest within it.

A kit MAY release a new version without a new language version. A kit MUST NOT require a change to the language core; a kit that needs one files a language change through the Delivery Programme's evolution process and waits for it.

Kit versions follow semantic versioning. A compatibility set is immutable once published.

### 1.4 How a kit is used

```fortis
// illustrative
import fortis.host { Host }
import fortis.runtime { Application }
import fortis.http.server { Router }
import fortis.data.postgres as pg

try func main() {
  let caps = Host.capabilities()            // see section 2
  let app = Application.build(move caps)
  app.run() or fail                         // a failing main reports once and exits 1
}
```

Importing a kit package has no side effects: the Language Reference's rule that imports resolve declarations only applies unchanged. A kit's runtime work begins only when the application calls into it.

### 1.5 Target feature sets

Target feature sets select which kit packages exist for a target; they never change the meaning of code that compiles. The Language Reference separates three things that were previously called "capability": target feature sets (this section), effects (the closed effect set in the Language Reference) and runtime authority values (section 2.2 below). A reference to a package that does not exist on the selected target is a compile error before any native compilation starts.

| Feature set | Available kits |
|---|---|
| `core` | none (language core only) |
| `alloc` | codecs (`fortis.codec`); enables `fortis.collections` growth APIs |
| `host` | runtime host, di, data, telemetry, security, configuration (`fortis.config`), packages |
| `async` | required by host; enables `fortis.runtime.executor` |
| `web` | http, web UI (server side) |
| `browser` | web UI client subset (`fortis.web.spa`, `fortis.web.pwa` client half) |
| `desktop` | desktop host adapter (scaffold; see section 9.4) |

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-01-01 | Kits MUST be separately versioned and tested only within a published compatibility set. | Set manifest validation; mixed-version negative tests. | FND-001 (part), STD-001 |
| PLAT-01-02 | A kit MUST NOT add grammar, tokens or effects beyond those the core reserves. | Extension boundary tests. | PKG-003 |
| PLAT-01-03 | A kit package that is absent on the selected target MUST fail at `check`, before native compilation. | Cross-target negative corpus. | ARC-003 |
| PLAT-01-04 | Importing a kit MUST NOT perform runtime work. | Module initialisation tests. | restates LANG-04-02 for kits |
| PLAT-01-05 | Unused kits MUST NOT be linked into a native executable. | Binary/dependency/startup inspection. | STD-002, NFR-014 |

---

## 2. Runtime host kit

The runtime host kit turns a checked Fortis program into a long-running process: it supplies the native executor adapter (Tokio), I/O readiness, timers and signals, the `application` head and an orderly start and stop. It builds on the **core runtime inventory** that the Language Reference defines and every Fortis program already has without any kit: the cooperative executor interface and its cancellation rule, the task reporter that `report` writes to, the `observation` schema head, the capability types (`FileSystem`, `Network`, `Clock`, `Random`, `Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess`, `RawSql`), `Host.capabilities()`, and `async try func main` as an entry form that the core executor runs. A command-line program that reads files and runs scoped async work therefore needs no kit; an application imports this kit for the production executor adapter, lifecycle and the `application` head.

### 2.1 Executor adapter

`fortis.runtime.executor` implements the executor interface that the Language Reference, section Cleanup, async and concurrency, defines: one cooperative thread per executor for `launch`; `await` as the only cancellation point on the cooperative executor; `launchParallel` and `launchBlocking` as separate pools whose tasks require `Shareable` captures and observe cancellation at `await` and at explicit `checkpoint()` calls. Tokio is the reference native adapter and is wrapped behind this interface; application code never names Tokio.

The executor provides: task scheduling; I/O readiness; timers and deadlines; channels; task supervision; cancellation signalling; shutdown; profiling hooks. Every adapter operation documents cancellation safety and partial effects.

### 2.2 Capabilities are authority values

A **capability** is a value of a nominal type that carries authority to perform a class of I/O. The ten capability types (`FileSystem`, `Network`, `Clock`, `Random`, `Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess`, `RawSql`) are defined by the language core (Language Reference, section Effects and contracts) and re-exported by `fortis.host`; this kit adds the attenuation methods and the adapter that enforces each one. A function with the `io` effect that reads a file MUST receive a `FileSystem` value (or an attenuated derivative) as a parameter; the standard library's I/O functions take their authority explicitly (a capability, or a per-activation authority such as `Db`).

Rules:

- Capabilities are created once per process: by the runtime, which supplies them to the entry `main` as the parameters it declares, or, in an entry `main` that declares none, by one direct call of `Host.capabilities()` (Language Reference 4.6, 11.6). The checker rejects every other use of `Host.capabilities()` (`E-EFF-010`); a backend asked for a second creation stops the run with the runtime-invariant defect (Language Reference 10.8).
- Capabilities are attenuated by methods that return a narrower value: `fs.subtree(path)`, `network.allowHosts(hosts)`, `clock.frozen(instant)`.
- Capabilities are `Shareable` and may be transferred to tasks; a task that was not given a capability cannot acquire one.
- A capability cannot be constructed from its fields, serialized, captured by an observation, or recovered from a `Failure`.
- The static check is by type: an `io`-effect call type-checks only when the required `Authority` type (a capability, or a per-activation authority minted from one) is supplied. OS-level enforcement (sandboxing) is outside this version; the Delivery Programme lists it as future work.

```fortis
// illustrative
try func loadConfig(fs: FileSystem, path: Path) Config {
  let text = fs.readText(path) or fail
  return Config.parse(text) or fail
}
```

**The hosts a `Network` reaches (v1.0.1; D-1061, X-1359).** `network.allowHosts(hosts)`, with a `List[String]`, gives a `Network` that reaches only those of its hosts that are in the list. It looks nothing up and performs no I/O; `network` itself is unchanged.

- It only narrows. A `Network` narrowed twice reaches the hosts in both lists, an empty list reaches none, and a test's `Network` stays limited to loopback (Language Reference 14). Nothing gives back the wider `Network`, or gives or changes the list.
- An entry is one host: a name of letters, digits, `.` and `-` as a URL's host has them, or an IP address. A name is matched whole, without regard to ASCII case or to a final dot: no wildcard, subdomain or suffix matches. An address is matched as an address: an IPv4 address is written in its four decimal parts, an IPv6 address in any spelling, with or without a URL's brackets, and an IPv4-mapped IPv6 address is the IPv4 address it maps. A name never permits an address, or an address a name, whatever the name resolves to. Every port of a listed host is permitted.
- An entry that is no host fails `network.bad_host` where the list is given, with the entry's `index` and never its text: blank text, a URL, a port, a path, user information, a wildcard, an address range, an IPv6 zone, or a name whose last label is a number (`2130706433`, `0x7f.1`, `0177.0.0.1`), which a system's resolver would read as an address.
- The list is enforced where a connection is made, for every client made from that `Network` and every client made from such a client (4.6), and for `network.resolve`. The host is checked before any lookup, on each request and again on each redirect, and a host outside the list fails `network.not_allowed` with the host: nothing is looked up, connected to or sent. The host that is checked is the one the connection is made to, the one TLS names and the one the certificate is verified for; the client reads no proxy variable.
- Listening and serving are not egress and do not read the list. A running server's `client()` is a client of the `Network` the server was started with, so it keeps that list, its own server's `127.0.0.1` included (2.3).
- The addresses a listed name resolves to are checked too (v1.1; X-1420, for review), before anything is connected to; a listed address is reached as before. Each address is in one of six scopes: loopback (127.0.0.0/8, ::1), private (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, fc00::/7), link-local (169.254.0.0/16, fe80::/10), metadata (the addresses clouds serve instance metadata at outside 169.254.0.0/16: 100.100.100.200, 192.0.0.192, 168.63.129.16, fd00:ec2::254, fd20:ce::254, fd00:a9fe:a9fe::1 and fd00:42::42), none (0.0.0.0/8, ::, 224.0.0.0/4, 240.0.0.0/4 with 255.255.255.255, ff00::/8) and public (every other address). An IPv6 address that carries an IPv4 address is in that IPv4 address's scope: IPv4-mapped (::ffff:0:0/96), IPv4-translated (::ffff:0:0:0/96), IPv4-compatible (::/96, but for :: and ::1) and NAT64's well-known prefix (64:ff9b::/96), its last 32 bits, and 6to4 (2002::/16), its bits 16 to 47, so `64:ff9b::a9fe:a9fe` is 169.254.169.254. Teredo (2001::/32) carries two, its client's address (the last 32 bits inverted) and its server's (bits 32 to 63), and is in the scope they share, or in none when they differ (D-3133). Every address under NAT64's local-use prefix (64:ff9b:1::/48) is of scope none, because the address does not determine its destination: RFC 8215 section 5 lets its translator use any mapping, RFC 7757's explicit mappings included (X-1460). A listed name never reaches one; a listed address is reached as it is, and so is any address through a `Network` that was never narrowed. A known limitation: an operator's own translation prefix, outside 64:ff9b::/96 and 64:ff9b:1::/48, is scoped as ordinary IPv6, so narrowing cannot see through such a translator.
  - A listed name never reaches a link-local or metadata address or one of scope none: 169.254.169.254 is where clouds serve instance credentials, and a name that resolves there, or to another spelling of it, is refused. A program that means to reach one lists the address itself.
  - A listed name keeps the scopes of its first usable answer. The first time a narrowed `Network` looks a listed name up in a process and the answer has a usable address (loopback, private or public), its scopes are recorded for that name: public alone when the answer has a public address (its private and loopback addresses are skipped), else the scopes of its loopback and private addresses. Every answer's addresses in another scope are skipped: a public name cannot be turned into a private or loopback address by a later answer or by one beside a public address (DNS rebinding), and a private name stays reachable when its address moves within the private ranges. An answer with no usable address, a lookup that fails and one that passes its deadline record nothing, so a failure of the moment does not decide the name for the process.
  - When no address is left, the call fails `network.not_allowed` with the host, as a name outside the list does; nothing is connected to or sent.
  - Each connection looks the name up once and is made to the addresses checked; nothing looks the name up again between the check and the connection.
  - A test's `Network` reaches loopback addresses only, checked on the addresses too; a name that is not `localhost` or under `.localhost` is still refused before any lookup.
  - Every kit that connects through a `Network` does so through the connect function below: the HTTP client, the mailer (4.7) and PostgreSQL (5.2).
  - A `Network` that was never narrowed reaches every address, as before.

The list is the program's own rule, not an operating-system sandbox. A `Network` and a narrowed one have the same type, so a signature does not say which a function was given. Over `https` the certificate check also refuses a machine that is not the listed name's; the address rules cover plain `http` too, and refuse before anything is sent.

**Looking hosts up and connecting (v1.1; D-1062, X-1420, for review).** The client and `network.resolve` look a host up and connect to it through one connect function, the same on every backend (`interpreter/connect.py`, fortis-runtime's `connect.rs`):

1. An address, `localhost` and a name ending in `.localhost`, in any case and with or without a final dot, need no lookup: `localhost` names are 127.0.0.1 and ::1, in that order (RFC 6761 6.3). A test's `Network` reaches only these and loopback addresses, so a test never asks a resolver anything.
2. Any other name goes to the system's resolver (`getaddrinfo`), so `/etc/hosts`, search domains, the name service switch and macOS's scoped resolvers apply as for every other program on the machine. Fortis keeps no cache of its own: `getaddrinfo` gives no time to live, and the system's caching resolver honours one where the machine has one. A lookup happens only when a connection is opened.
3. The lookup runs on a helper thread, and the call waits for its answer only until its deadline: the client's timeout and the enclosing request's remaining time, or for `network.resolve` 10 seconds or the request's remaining time. A lookup that passes it is the call's timeout (`http.timeout`; `network.unreachable` for `resolve`), and its answer, when it comes, is dropped. At most 16 lookups run at once in a process; one more waits for a helper within its own deadline. A name with no address, or a resolver's failure, is `network.unreachable` with the host.
4. The addresses that the rules above leave are tried in the system's order, interleaved by family (the first address, then the first of the other family, then the second of the first, and so on; RFC 8305 section 4), at most eight of them. Each attempt starts 250 milliseconds after the one before it, or at once when one fails; attempts already started go on, the first connection made is used and the others are closed. When every attempt fails, the call fails `network.unreachable`; when the deadline passes first, the call's timeout. TLS starts on the winning connection only. The VM and native code make each attempt on a thread of its own, which runs until its connection is made or fails, after its race is decided too: at most 256 such attempts run at once in a process, and one more waits for a slot within its call's deadline, as a lookup waits for a helper (D-3131). The interpreter makes its attempts on the calling thread and closes those still under way when the race ends.

`network.resolve(host)` gives the first address that the `Network`'s rules permit, as text (an IPv6 address without brackets, an IPv4-mapped one ending in its IPv4 form); a host that is no host (2.2's reading of an entry: with a port, a path, user information) is `network.unreachable` without a lookup. `tests/cases/http/connect.json` (lookups, the order of attempts, racing on a clock of the test's own, and `resolve`) and `resolved_hosts.json` (the scopes and the rules for addresses) check both languages through the connect function's seams, with no network.

### 2.3 The `application` head and lifecycle

```fortis
// illustrative
application Orders {
  state: OrderBook
  routes: [OrderBook.getOrder, OrderBook.placeOrder, operations]
  readiness: [OrderBook.loaded]
  shutdownDeadline: 20s
}

try func main(network: Network, clock: Clock) {
  Orders.run(network, clock, port: 8080, state: OrderBook.create()) or fail
}
```

`main` stays the entry (X-889): it takes the capabilities as its parameters (Language Reference 4.6), builds the state, and starts the host with a call the head elaborates to. The head's body is the core grammar's entries (Language Reference 16, X-891), one per line, `key: value`; the kit accepts these (X-895):

- `state:` (required) names the state's type, a class or enum without type arguments, possibly through a module alias. Its methods are the routes that use the state, so `self` is the shared state. Every request is a task on a host thread, so the type is `Shareable` (Language Reference 12.7; `E-ASY-003` at `state:`).
- `caller:` names the application's caller type, a class or enum implementing `Identity`, possibly through a module alias (R19, AQ1, AQ2; X-929). `run(authenticate:)` takes an authenticator of it (`Authenticator[Caller]`, 8.2), and every endpoint the head's routes reach that takes a caller (`who`, the parameter whose type implements `Identity`, written with `auth:`) takes this type: another type, or a caller with no `caller:` entry, is `E-APP-002` at the route's entry. Without it, `run` takes an authenticator of `Anonymous`, and no endpoint takes a caller.
- `routes:` (required, not empty) lists in brackets the routes and route groups: a method of the state's type written `State.method` and taking `self`, a read loan, since every request shares the state (never `editable self` or `owned self`; R4, DQ7), a function that takes no parameter of the state's type, each of them an endpoint carrying one of the kit's aspects (`@get`, `@post`, `@put`, `@patch`, `@delete`, or one that specialises them; 4.1, D-1136), or a constant naming a group of routes (`Routes`, 4.1), each possibly through a module alias (`s.Shelf.item`, `s.extras`; D-1111), and a route named twice, plainly, through an alias or in a group, is one route. A list may span lines. The routes it lists are the application's, so two of them, from different entries, that match one request are `E-HTTP-001` (4.1) at the later entry; a group entry's routes include those of every group it names, at any depth, each read in the module that declares it, so a group of another module is checked like the head's own routes, for conflicts and for its endpoints' caller (D-1133); two routes of one group entry are that group's conflict, reported where it is declared (X-897).
- `readiness:` lists the checks `/ready` runs, each a method of the state's type written `State.method` (possibly through a module alias), taking only `self` and returning `Bool`; it may be `try`, and a failure counts as not ready.
- `shutdownDeadline:` is a positive duration literal; without it, 30 s.
- `files:` names a folder whose files the application serves beside its routes (`files: "public"`; 4.2, X-1366): a string literal, one folder's name or several joined by `/`, beside the `project.yaml` of the package that declares the head, or beside the file of a program that is one file. Each name is of ASCII letters, digits, `-`, `_` and `.`, and neither starts nor ends with `.`, so the folder is never the package itself, above it or hidden. The first name is not `src`, `tests`, `config`, `build` or `target`, in any letter case, for a program of one file too: those are the package's own source, tests and configuration, which are not for publishing, and what a build writes, which a lockfile leaves out of a package's digest (Language Reference 4.1), so a dependency's files could change behind it. Refused when the folder is read (4.2): a `project.yaml`, in any letter case, in a folder on the way to the served one or anywhere inside it, since that folder is another package and its source would be published. The program's own package folder is not on that way. Anything else is `E-APP-001` at the value. `check` judges the value alone: the folder may be one that another command writes, so it is judged by 4.2's rules when the program is built, run or tested. A package's `check` still loads the package's directory, the folder with the rest when it is there, and refuses with `E-NAM-001` at the manifest an entry no package can hold (a link to nothing, a pipe, a file that cannot be read, a name that is not UTF-8), which it names (Language Reference 4.1).
- `metrics:` lists in brackets the observation schemas `/metrics` counts, each a schema's name, possibly through a module alias (`metrics: [OrderPlaced]`; 6.6, X-930). Every `record` of a listed schema counts one event; a schema the head does not list is never counted (Language Reference 13). Every field of a listed schema is a label, so its type must have a finite domain known at `check`: `Bool`, an enum without type parameters whose variants carry no payload, or an integer type refined to at most 64 values, never optional. An entry that names no schema, or a schema with any other field, is `E-APP-004` at the entry, naming the first such field; an empty list counts nothing. A schema's counter is its name in snake case followed by `_total`, and each field's label its name in snake case (6.6), so two schemas whose counters are spelt alike (`FooBar` and `Foo_Bar`), two fields of one schema whose labels are, and a schema whose counter begins with `http_` or equals `telemetry_spans_dropped_total`, the host's own families, are `E-APP-004` at the later entry or the schema's (D-1137). In a head that lists `jobs:`, a schema whose counter is `job_runs_total` is `E-APP-004` too (X-1410, for review).
- `jobs:` lists in brackets the jobs and schedules the application runs (5.5; v1.1, X-1410, for review): each a method of the state's type written `State.method` and taking `self` (a read loan, as a route's), or a function that takes no parameter of the state's type, carrying `fortis.jobs`' `@job` or `@schedule`, possibly through a module alias. A list may span lines; it is not empty and names each once (`E-APP-001`). An entry naming something that carries no job aspect, a method of another type, an associated function, or a function taking the state's type is `E-APP-002` at the entry. Two listed jobs whose payloads are one type are `E-APP-005` at the later entry; so is a `Queue[T]` that a route or job the head reaches takes when no listed job's payload is `T`, or in a head without `jobs:` (at the entry that reaches it), and a route that takes a `TaskContext`.

A module declares at most one `application`; a program may declare several, each in a module of its own, and each class's `run` and `start` serve its own head's routes, readiness checks and `files:`, on every backend (D-2401). The head elaborates to a class of its name, exported when the head is, declared after the module (`fortisc elaborate` shows it) with four aliased imports of the kits' modules (`fortis.host`, `fortis.runtime`, `fortis.security`, and `fortis.http.client` so that a test reads what a running server's client answers, X-932):

```fortis
// illustrative: what `application Orders { state: OrderBook  caller: Caller ... }` elaborates to
export class Orders {
  export try func run(network: Network, clock: Clock? = null, port: Int<1..65535> = 8080, tls: owned Tls? = null, authenticate: owned Authenticator[Caller]? = null, state: owned OrderBook, limits: HttpLimits? = null, trustedProxies: List[String] = List.of(), address: String = "127.0.0.1")
  export try func start(network: Network, clock: Clock? = null, port: Int<0..65535> = 0, tls: owned Tls? = null, authenticate: owned Authenticator[Caller]? = null, state: owned OrderBook, limits: HttpLimits? = null, trustedProxies: List[String] = List.of(), address: String = "127.0.0.1") RunningServer
}
```

The imports stand before the module's own lines in the elaborated text, and every record still names the module's own lines, through one mapping: a check record, its correction's edits and its `obligation_origin` (D-2377, D-2800), and a runtime failure's origin and a failed `expect`'s evidence, on every backend (D-1735).

With `jobs:`, the class takes the clock without a default, `run(network: Network, clock: Clock, ...)` and `start(network: Network, clock: Clock, ...)`, the rest unchanged: the clock decides when every run falls due, so `main` says which one (5.5; X-1410, for review). A head without `jobs:` elaborates as above.

`run` serves until shutdown completes; `start` serves on `port` (0 for one the system chooses) and returns the running server, which stops when it is destroyed (a test's form, Language Reference 14). With `tls:` the listener serves HTTPS only (TLS 1.2 and 1.3; v0.3 Q10, X-942): `Tls.load(files, certificate: path, key: path)` of `fortis.runtime` reads the certificate chain (PEM, the server's certificate first) and its private key (PEM: PKCS #8, PKCS #1 or SEC1) through the `FileSystem` it is given, failing with that file system's own failure for a file it cannot read and `http.bad_identity` when the files hold no certificate, no key, or a key that is not the certificate's; the key stays in the host and is never a value the program holds. A connection whose handshake does not complete within the time a request's head has is closed without an answer or a record, and a running server that serves TLS gives a client that asks with `https`, which verifies the server's certificate like any other (4.6). The running server owns the state and the authenticator it serves with and destroys them after it stops. Its `client()` is a `Client` of `fortis.http.client` that sends HTTP/1.1 requests to it over loopback (v0.3 R13, X-932): `send(method, path, headers, body)`, and `get`, `delete`, `post`, `put` and `patch` with a JSON body, each returning a `Response` with its `status`, its `headers` and its `body` (`text()`, and `header(name)` without regard to ASCII case); a request's headers are `Header.of(name, value)`. When the `Network` the server was started with was narrowed by `allowHosts` (2.2), this client keeps the list, so it reaches its own server only if the list has `127.0.0.1`. A request whose method is not a token, whose path does not start with `/`, or whose header is malformed fails `http.bad_request` before it is sent, and a server that cannot be reached fails `network.unreachable`. A client keeps the authority of the `Network` it came from, as an open `File` keeps its `FileSystem`'s (Language Reference 11.6), so its requests are `io` through `Network` and block the calling thread. A test's `Network` is limited to loopback (Language Reference 14), so an application it starts listens on `127.0.0.1` only. A server that `start` started answers while its program waits on a client request or stops it; a program that sleeps or computes does not serve meanwhile, on every backend (X-954). The interpreter evaluates its requests under its baton, the VM on an evaluator thread that takes turns with the program (X-923, X-954), and native code, whose values cannot cross threads, on the program's thread itself (X-941), its workers relaying each request's questions as `serve`'s do. So a request the program sends its own running server is answered while it waits. A handler is different: every backend evaluates one request at a time, so a request a handler sends to the server that is running it is answered only after the handler returns. It waits out the client's 30 s and fails `http.timeout`, and the handler's own request answers 500 unless the handler handles that failure, the same on every backend (the v0.3.0 release review). A `Network` builds clients of its own, with the same `Client` API, its limits and HTTPS (4.6).

**Production limits and proxies (v0.5; X-1040 to X-1043).** `run` and `start`, and the kit's
`serve` and `start`, take `limits: HttpLimits? = null` and `trustedProxies: List[String] = List.of()`
before `address`. Each `Database` field directly held by the state adds a generated `reachable()`
readiness check, in field order, before the explicit `readiness:` checks. The field is identified by resolved
declaration identity, through ordinary module imports and explicit module aliases (X-1069).
Optional and newtype wrappers are not direct `Database` fields. A database held elsewhere
still needs an explicit check. The generated checks are visible in `fortisc elaborate`.
`trustedProxies` lists IPv4 or IPv6 CIDR blocks with a numeric prefix length; an invalid block fails startup
with `runtime.bad_proxy`. Non-positive durations supplied as runtime server settings fail startup with
`runtime.bad_limits` (X-1051).
From a peer within a listed block, the rightmost `X-Forwarded-For` address outside the blocks is the
client address, and `X-Forwarded-Proto` supplies the scheme (`http` or `https`). From other peers both
headers are ignored. IPv4-mapped IPv6 addresses are their IPv4 address for trust matching, client
addresses, rate keys and access records (X-1062). The peer's IPv6 zone is discarded. Repeated
`X-Forwarded-For` fields are joined in order and walked from the right, skipping trusted hops. The
first untrusted hop is the client; hops further left are not read. A hop accepts an IP literal,
IPv4 with a port, or bracketed IPv6 with a port. If the first untrusted hop cannot be parsed, the
peer is retained and one `warn` record reports the fallback without the header value (X-1063).
A chain entirely inside the trusted blocks retains the peer address. A repeated or invalid forwarded scheme retains the connection
scheme (X-1051). These values feed origin checks, cookies, redirects, rate limits and access records.
Session cookies remain `Secure` on every scheme (8.2); local redirects retain the browser’s origin.

**The host (X-886, X-899, X-950, X-960).** `run` and `start` listen on `address` and their port (`address` is their last parameter, as it is the kit's, so a port given by position stays the port), and `address` is loopback (`127.0.0.1`) unless the call names another IPv4 or IPv6 literal (`"0.0.0.0"` or `"::"` for every interface, as a container passes), so a service fails closed; a server started with a test's `Network` listens on loopback whatever it names (Language Reference 14). An address that is no IP literal, or an address or port the host cannot bind, is a startup failure, `runtime.port_unavailable`. The host accepts connections and runs each request as a task on a bounded pool of host threads: as many workers as the machine's available parallelism, never fewer than four, and a queue of sixteen requests per worker. A synchronous handler runs to completion. An `async` or `async try` handler runs its future as the request's task on the cooperative executor (Language Reference 12.3 to 12.5; X-1117). Each request has its own scope tree; its children are joined before the handler ends. A task the handler detaches runs on the request's executor under the host `Supervisor`, as the detached tasks of `main` do: the request's work ends once each one has completed or, past the request's deadline, been cancelled at its next cancellation point, and the supervisor writes its `task-completion` record (LR 12.6). The shutdown deadline bounds that work as it bounds any request in flight (X-1154, for review; D-1834). At the route's or server's deadline the host answers 503 `http.timeout` once and signals cancellation to the async task. At its next cancellation point the task unwinds: scopes cancel and join their children, deferred blocks run and live `Abandonable` values, including `Tx`, are abandoned. A blocking child observes cancellation at `checkpoint()`. A late result is discarded (X-1120). A request past the pool and its queue is answered at once with a 503 problem, `http.overloaded`. The host holds at most twice that many connections open at once, and never fewer than 256: one more is closed as soon as it is accepted, with no answer and no record, before the host spends a thread, a task or a buffer on it (X-961). **The boundary (4.2; PLAT-08-04; X-945).** Both hosts read a request by one rule, before any route or handler sees it (`boundary` in `fortis-runtime` and the interpreter; `tests/cases/http/heads.json`): a request line of at most 8 KiB, else a 414 problem, `http.uri_too_long`; at most 100 header fields, each line of at most 8 KiB and the whole head of at most 64 KiB, else a 431 problem, `http.headers_too_large`; and otherwise a 400 problem, `http.bad_request`, unless every line ends in CRLF, the method is a token, the target is in origin form (or absolute form, whose path and query are the target) of the characters a URI's path and query hold unencoded, the version is `HTTP/1.1` or `HTTP/1.0`, and each field is a token, a colon and a value of visible ASCII, spaces and tabs. Empty lines before a request line are ignored. A body is framed by its one `Content-Length` and is at most 1 MiB (for an upload route, at most its body limit, 4.2), else a 413 problem, `http.too_large`; a second `Content-Length`, or one that is not digits, is a 400 problem, and a request with `Transfer-Encoding` a 411 problem, `http.length_required`, so no request is framed two ways. A connection waits 60 s for a request's first byte and then closes without an answer; the head must arrive within 30 s of its first byte and the body within 30 s of the head, else a 408 problem, `http.timeout`; a body cut short, or not UTF-8 (except an upload route's, which is bytes, 4.2), is a 400 problem, `http.bad_body`; and a response that makes no progress for 30 s closes the connection. A request is admitted to the pool when its head is accepted, and is in flight from then until its answer is sent: a stop waits for it while its body is still arriving, and while its answer is still being written to a client that reads it slowly, within `shutdownDeadline` (D-2402). Each of these refusals closes the connection, and each request the host answers itself has its access record and is counted. These framing bounds still apply alongside the route and server limits (4.1). On an HTTPS listener (`tls:`) the same rule judges what comes through the secured stream once the handshake completes, and a refusal is written through it. The corpus `tests/cases/http/boundary.json` sends malformed requests to a reference service on every backend over loopback, over HTTP and HTTPS (the release check's item 7). SIGTERM or SIGINT on Unix, or a console Ctrl-C or Ctrl-Break event on Windows, stops a host that `run` started (X-1242, X-1232), and destroying the running server stops one that `start` started. Windows has no SIGTERM that another process can send (Python's and the Task Manager's are `TerminateProcess`, a kill no program can answer), so there a harness or service manager starts the program in a process group of its own, where Ctrl-C is off, and sends that group Ctrl-Break, which the interpreter receives as SIGBREAK: the release check's graceful stop means the same on every host (`conformance/tools/hostcmd.py`). On a stop, `ready` answers 503 from then on, the listener closes so intake stops, and a request arriving on a connection still open gets a 503 problem, `http.stopping`. The requests in flight run to completion within `shutdownDeadline`, and then `run` returns and the process exits 0. A request still running at the deadline cannot be cancelled (Language Reference 12.4): the host writes one error record naming it, by request ID and route, and `run` fails with `runtime.shutdown_deadline`, so the process exits 1. A running server the program destroys stops by the same rule, but a destroyed server has no outcome to fail with, its state cannot be destroyed under the handler, and the program cannot go on beside it: so at the deadline the host writes the same record and then one failure line, `runtime.shutdown_deadline` with the number of requests still running, and the process exits 1 at once, on every backend, without waiting for the handler (X-960). A stop whose requests all finish within the deadline returns, and the program goes on. The host is `fortis-runtime`'s `server`, on Tokio and hyper, for the VM and native code, and the interpreter's `server` on Python's standard library; both follow one lifecycle, which `tests/cases/http/lifecycle.json` checks in both languages. The interpreter evaluates one request at a time, as its executor passes one baton between threads. The VM and native code serve the same route table, which the typed IR carries from the head (X-923): each worker's handlers relay the request's questions to the program's thread, which decodes, calls and encodes one request at a time, so the three backends give the same responses and records. Natively the lowering generates the program's handlers from that table, as plain Rust over the program's own types and functions. A handler that stops on a defect or a dynamic check ends its request's task (Language Reference 10.8): on the interpreter and the VM the host answers that request with a 500 problem, `runtime.defect`, writes the reason to standard error and goes on serving; natively the defect aborts the process, as 10.8's native column says (D-1039). The host's own settings are the calls' arguments, so the head names no configuration and reserves no keys; `authenticate:` takes what `fortis.security` builds (8.2). For each request that matches an endpoint with `auth:` or `scopes:`, and only then, the host gives the authenticator the request's credentials, its headers named in lower case and a header sent twice with its values joined (`tests/cases/http/credentials.json`), and checks tokens against the clock `run` was given; the caller it returns, with the scopes its credential holds (8.2; X-1417), is the dispatcher's input, and a refusal is the dispatcher's 401, whose reason the host logs with the request's ID as a failure code and nothing more (X-929), except an issuer's key set that cannot be had, which is the dispatcher's 503. That step may fetch an issuer's key set again, on the request's thread and within its deadline (8.2). The generated class is checked like any other: a `state:` argument of another type is the core's `E-TYP-040` where `main` passes it. Startup failure disposes what was constructed, in reverse order, and reports once at the entry boundary. The process exits with code 1 and one report, as the Language Reference specifies for a failing `main`.

| Code | Rule | Meaning |
|---|---|---|
| E-APP-001 | PLAT-02-07 | the head's body is not in the schema above: an unknown, repeated or missing entry, a value of the wrong form, an empty `routes:` list, an entry listed twice, a deadline that is not a positive duration, a `files:` that is not a folder's name, or a second `application` in the module (a body that is not entries, a prefix or a parameter list is the grammar's `E-SYN-000`, X-891); a module with one is reported by these records alone. Also, when the program is built, run or tested and never at `check`: a `files:` folder that cannot be served (4.2), at the entry, naming the path at fault |
| E-APP-002 | PLAT-02-07 | an entry names the wrong kind of declaration: a `state:` that is not a class or enum, a `caller:` that does not implement `Identity`, a route that is a method of another type, an associated function, a method taking `editable self` or `owned self`, a function taking the state's type, a function or method that carries no aspect of the HTTP kit (D-1136), a declaration that is not a function, method or group, or a route whose caller is not the head's `caller:` type; and an endpoint of the state's type that takes `editable self` or `owned self`, reported where it is declared, so that no route group serves it (R4, DQ7; X-933) |
| E-APP-003 | PLAT-02-07 | a readiness check that is not a method of the state's type taking only `self` and returning `Bool` |
| E-APP-004 | PLAT-02-07 | a `metrics:` entry that names something other than an observation schema, or a schema with a label whose domain is not finite and known at `check` (X-930), a schema whose counter is spelt as another listed schema's or begins with `http_`, or one with two fields spelt as one label (D-1137), or whose counter is `job_runs_total` in a head that lists jobs (X-1410) |
| E-APP-005 | PLAT-02-07 | the head's jobs (5.5; X-1410, for review): two listed jobs with one payload type (at the later entry); a `Queue[T]` of a route or job the head reaches with no listed job taking `T`, or in a head with no `jobs:` (at the entry that reaches it); a route that takes a `TaskContext` |

Shutdown, on signal or on request: stop intake; wait for requests in flight within the deadline; finalise resources; flush permitted telemetry within the remaining deadline; exit. Handlers are not cancelled (4.1). Liveness and readiness are distinct endpoints; readiness checks direct database fields and the critical dependencies the head names.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-02-01 | The executor MUST implement the Language Reference execution model exactly: cooperative single-thread `launch` with `await`-only cancellation; `Shareable`-gated parallel and blocking pools with cancellation at `await` and `checkpoint()`. Native code runs `launchBlocking` work on the blocking pool's OS threads, keeping the logical order of its output, records and traces; the VM runs it on its scheduler's thread (LR 12.5; D-1526). | Executor conformance suite shared with the VM; the quotes showcase's overlap check natively. | implements LANG-12-03, LANG-12-05 in the adapter |
| PLAT-02-02 | Capabilities MUST be unforgeable nominal values obtainable only as the entry `main`'s parameters, or from one direct call of `Host.capabilities()` in an entry `main` that takes none. | Construction/serialization/capture negative tests. | new |
| PLAT-02-03 | Every I/O function in `fortis` MUST take its authority (a capability or a per-activation authority) explicitly. | API inventory lint. | new |
| PLAT-02-04 | Startup and shutdown MUST follow the typed order with accountable cleanup and one report on failure. | Partial startup/drain/deadline tests. | APP-001 |
| PLAT-02-05 | Every executor adapter MUST document cancellation safety and partial effects. | Adapter metadata and fault tests. | ASY-005 |
| PLAT-02-06 | Detached work MUST hold a `Supervisor` capability and a valid owned context. | Request escape/shutdown tests. | ASY-004 |
| PLAT-02-07 | Both checkers MUST validate and elaborate the `application` head alike: its schema (`E-APP-001`), the kinds its entries name (`E-APP-002`, `E-APP-003`, `E-APP-004`), its jobs' payloads and queues (`E-APP-005`, X-1410), a `Shareable` state, and the class with `run` and `start` it elaborates to. Every backend MUST refuse alike a `files:` folder that cannot be served, and serve alike one that can (4.2). | Shared case tables (tests/cases/heads/application.json, metrics.json, jobs.json; tests/cases/http/files.json); `app_head_*` and `job_*` fixtures; checker agreement. | new |

---

## 3. Dependency injection kit

The dependency injection kit lets an application declare what a class needs (`inject`), what supplies it (`provide`) and in which environment (`context`), and then generates the constructors and scope classes that wire everything together. An application imports it to replace hand-written wiring with declarations the compiler checks. It is a library with a code generator, not a runtime registry. This section is the kit's first version (DI schema v1), revised to the subset SP-08 established (Delivery Programme 12; SP-08's decision record).

### 3.1 Elaboration

`inject`, `provide` and `context` are declarative heads defined by this kit. They elaborate to ordinary code **before** ownership checking, so the Language Reference has no DI-specific borrow or effect rules, and the kit never changes a type: a slot is filled with the most direct ordinary expression, which the core checks like any other, and a core diagnostic inside generated code is reported at the declaration it was generated from (with the generated line as `generated_line`).

- every `inject` slot becomes a field of its class where it is written (only the word `inject` leaves the line), so it is a parameter of the class's generated constructor; `export inject` makes it an exported field (X-138), which a context in another module needs, since a generated constructor is callable only where every field is visible (Language Reference 9.2);
- every `context` becomes a class `C` with the associated function `application(inputs)` and one class per scope level it uses (`CApplication`, `CRequest`, …) holding the instances that live at that level;
- every `provide` becomes a factory: a field of its level's class for an instance held at a level, or a method on the outermost level class from which it is resolvable for a transient binding.

A consumer can therefore be constructed manually in tests by calling its generated constructor with explicit arguments.

```fortis
// illustrative
class CheckoutService {
  export inject gateway: Shared[dynamic PaymentGateway]
  export inject clock: Clock
}

context Production(clock: owned Clock) {
  provide Clock using instance move clock
  provide Shared[dynamic PaymentGateway] using StripeGateway { lifetime: application }
  provide Shared[dynamic PaymentGateway] using AdyenGateway
    to [CheckoutService.gateway, PreviewService.gateway]
  provide CheckoutService
}
```

A slot's type is an ordinary field type and says how the slot is filled: an owned value is built fresh by a transient binding or copied from a held one (the core rejects a copy of a value that is not `Copyable`); a `Shared[…]` or `Weak[…]` slot takes `retain()` of a held instance; a factory's plain parameter takes a loan for the call. Since no field stores a loan (Language Reference 7.7, X-137), instances shared between consumers are shared through `Shared`, visible in the consumer's own source, and an interface is injected as `dynamic I` (one boxed value per consumer) or `Shared[dynamic I]` (one instance).

A context's body is one statement per line, in any order, a line that starts with `to`, `replaces` or `{` continuing the `provide` above it; a group, a level's inputs or a context declared twice, or a context whose generated classes the module already declares, is `E-DI-010`. A class or factory a binding names is one the context's module declares or imports by name (`import pkg.module { Name }`).

| Statement | Meaning |
|---|---|
| `parent Name` | the context extends another of its module: its bindings, groups and inputs, the parent's first |
| `session(params)`, `request(params)`, `task(params)`, `transaction(params)` | the inputs of that level's scope; the head's parameters are the application level's |
| `group Name = [Target, …]` | a named set of consumers and slots |
| `provide Key [using Source] [to Target \| to [Target, …]] [replaces] [{ lifetime: level }]` | a binding; `Source` is a class (the key itself when omitted), `instance <expression>` or `factory <function>` |

Binding forms have distinct typed meanings: `using Concrete` constructs through the class's generated constructor with every `inject` slot filled (an ordinary field needs a default, `E-DI-009`); `using instance value` evaluates an existing owned value in its level's constructor, where that level's inputs are in scope; `using factory Factory.create` calls a function whose parameters are filled like slots and which may be `try` and `async`: its effects and fallibility appear on every generated function that calls it (`try` measured by SP-08; `async` factories pending DEL-40s).

| Source | no `lifetime:` | `lifetime: transient` | `lifetime: L` |
|---|---|---|---|
| class or `factory` | built per use | built per use | held at `L` |
| `instance` | held at `application` | `E-DI-010` | held at `L` |

### 3.2 Scopes

Scopes are `application`, `session`, `request`, `task`, `transaction`, `transient`. They form a partial order by containment: `application` contains `session` and `request`; `request` contains `task` and `transaction`; `session` and `request` MUST NOT contain each other; `transient` is contained by everything. A provider at a longer-lived scope MUST NOT hold a value from a shorter-lived scope or from an incomparable one (`E-DI-005`). A contained level is created by a method of its container (`app.request(inputs)`) and holds its own handle of each enclosing instance it uses (a `retain()` of a `Shared`, a copy of a `Copyable` value), so a level class stores no loan; an enclosing instance that is neither is bound as a `Shared` to be used below its level (the core rejects the copy otherwise, at that instance's binding). Instances a scope holds are destroyed in reverse dependency order when the scope ends; an instance a consumer holds through its own `Shared` handle lives as long as that handle, which its declared type says.

### 3.3 Provider selection

Selection is static and deterministic: nearest context first; within a context, exact slot, then exact consumer, then explicit group, then untargeted binding; then the parent context. Equal specificity is an error (`E-DI-002`, as is a binding declared twice); no binding is `E-DI-001`. Registration, declaration, module and import order are irrelevant: the generated code and the plan are the same for every order. A child binding that overlaps a more specific parent binding MUST declare `replaces` (`E-DI-003`, corrected by adding it); `replaces` that overlaps nothing is `E-DI-004`. The resolved graph, with candidates and the reason each was chosen or rejected, is part of the build manifest (3.5).

Activated contexts are immutable. Changing configuration creates a new context value used by scopes created afterwards; existing instances keep their dependencies.

Runtime-dependent provider choice MUST be a closed enum declared in the manifest (`select PaymentGateway by config.payment.provider in [Stripe, Adyen]`); the chosen variant is recorded on the scope instance. SP-08 did not run it (pending DEL-40s): its elaboration is a closed enum and a `match` in the generated factory, which raises no ownership question.

### 3.4 Construction

Eager construction happens at scope creation in dependency order; an eager cycle, or a cycle through transient bindings, is a compile error (`E-DI-006`). A construction that fails (`or fail` on a `try` factory) drops what was already constructed, in reverse order, and reaches the caller once (Platform 2.3).

**Lazy edges are not in DI schema v1** (`inject lazy`, `E-DI-011`). SP-08 found no representation that meets this section's lazy rule (one instance per scope, bounded cycle detection, nothing registered after a failed construction, retry as a new resolution) without sharing or locking the source does not write: a provider that borrows its scope stores a loan, which Language 1.0 never allows; one that owns what it needs constructs on every resolve; caching the first construction needs a lock-protected shared cell whose cost the slot would not show. A later version may add lazy edges with a provider type whose sharing and locking are written at the slot.

### 3.5 Provenance

Provenance is a `host` capability feature, not part of the type checker. **Static provenance** is the plan (`fortis.di.plan/v1`, `fortisc elaborate --plan`): for every context, level and slot, the consumer, the slot, the chosen binding, its package and version, the context, the scope, the specificity and the selection reason, and every rejected candidate with the reason it lost; it has no line numbers, so it is the same for every declaration order, and nothing of it is in the generated code. **Live provenance** is recorded only when the `fortis.di.provenance` package is imported and the `Supervisor` capability enables it (the `application` function then takes it as its last input): the generated code records one event per creation (of a held instance or a transient value), per injection of a held instance and per release of a scope's handle (its `cleanup`: a `Shared` instance another holder retains lives on), carrying the event kind, the binding's index in the plan's order and the level, trivial values only, so no instance's field value is ever recorded and nothing needs redaction. Under the native target plan each `record` queues its own encoded bytes (Language Reference 15, X-814), so a function that asks the wiring for a value while live provenance is on allocates, and its `noalloc` claim is refused (X-839). The elaboration consumes the import: it leaves the elaborated text, as a context does, so it is not an unused import. Correlating the events of one scope instance (instance IDs), the disposal of transient values and of instances a failed construction drops, and the authenticated, redacted inspection below are not in DI schema v1's first measurement and are owned by DEL-40s. Inspection is authenticated, read-only and redacted, and in production is opt-in. History reads the recorded build and configuration, never the current source.

| Code | Rule | Meaning |
|---|---|---|
| E-DI-001 | PLAT-03-02 | no binding provides a slot's key |
| E-DI-002 | PLAT-03-02 | two bindings of equal specificity for one slot, or one binding declared twice |
| E-DI-003 | PLAT-03-02 | a child binding overlaps a more specific parent binding without `replaces` |
| E-DI-004 | PLAT-03-02 | `replaces` overlaps no parent binding |
| E-DI-005 | PLAT-03-04 | an instance depends on one held at a level that is neither its own nor a container of it |
| E-DI-006 | PLAT-03-04 | a construction cycle |
| E-DI-008 | PLAT-03-04 | a `lifetime:` that is not a scope level, or a `parent` that is not a context of the module, or a parent cycle |
| E-DI-009 | PLAT-03-03 | `using Class` of a class the module neither declares nor imports by name, a generic class, or a class with an ordinary field without a default; a `factory` the module neither declares nor imports |
| E-DI-010 | PLAT-03-01 | a statement that is not in DI schema v1, an instance bound transient, or a name declared twice (an input, a group, a context, a generated class) |
| E-DI-011 | PLAT-03-03 | `inject lazy`: lazy edges are not in DI schema v1 (3.4) |

(The numbering skips 007: the design reviewed before SP-08 ran had a loan rule there, a DI-specific borrow rule, and it was removed.)

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-03-01 | DI declarations MUST elaborate to constructor parameters and scope classes before ownership checking. | The core's verdict on each elaborated text equals the program's; manual construction in tests (`conformance/di`, `di_check.py`). | new (D-01) |
| PLAT-03-02 | Provider selection MUST be deterministic and ambiguity-free. | Slot/group/default/context matrix; permutation tests with byte-identical generated code and plans. | DI-001 |
| PLAT-03-03 | Factories MUST satisfy type, effect and failure contracts. | Construction-failure and interface tests. | DI-002 |
| PLAT-03-04 | Longer-to-shorter scope edges and eager cycles MUST fail at `check`. | Scope graph negative corpus. | DI-003 |
| PLAT-03-05 | Active contexts MUST be immutable and versioned. | Existing/new-instance reload tests. (pending DEL-40s: not run by SP-08) | DI-004 |
| PLAT-03-06 | Live provenance MUST be opt-in, authenticated and redacted. | Multi-tenant reconstruction; redaction tests. (pending DEL-40s: not run by SP-08) | DI-005, DI-006 |
| PLAT-03-07 | Test overrides MUST NOT leak across parallel tests. | Parallel contamination suite. (pending DEL-40s: not run by SP-08) | DI-007 |

---

---

## 4. HTTP kit

The HTTP kit gives an application a typed HTTP server and client, generated OpenAPI documents and generated native SDKs, all derived from ordinary Fortis declarations. An application imports it to declare endpoints whose request, response and failure shapes are checked at compile time and published as a contract.

### 4.1 Endpoints are functions with aspects

v0.4 adds pages and URL-encoded forms (X-993). In v0.7 an exported route function or a route method of the
application's state may be `async` or `async try`, with every route aspect and its ordinary properties (X-1117).
The host awaits its future as the request's task (2.3). Its response, access record, metrics, trace, observation
frame and captures follow the same rules as a synchronous handler. HTTP client and data operations remain
synchronous `io`; a handler fans out those calls with `scope` and `launchBlocking`.
File uploads arrive in v1.1: a `Form[T]` whose class has an `Upload` field binds a `multipart/form-data` body (4.2, *Uploads*; X-1408, for review). An application serves a folder of files from v1.1.0 (4.2, X-1366).

For a client stored in state, `let prices = copy self.prices` followed by a `copy prices` capture makes an owned
client for `launchBlocking`; the lambda holds no loan of `self` (Language Reference 8.3, 12.7; X-1125, for review).
Client and database calls retain `block` as well as `io`, so Language Reference 11.1 requires them to run inside
`launchBlocking`. A blocking callback may return an owned `Tx` to the awaiting handler, which can hold it
across a timer await: cancellation abandons it and rolls back, including its retained connection. A transaction
can instead stay in the synchronous child, where cancellation reaches it at `checkpoint()`. This transfers an
owned result; it does not make `Db` or `Tx` Shareable or permit capturing one in a pool callback. Explicit database
calls in the async body remain `E-EFF-020` (X-1126, for review). A served handler's `Clock.sleep` uses elapsed monotonic time;
the controlled clock of an ordinary conformance run is unchanged.

`observe: Schema` attaches the same activation frame as `@observe(Schema)`; omitting it or giving `null` attaches
none. An unhandled failure with a `fallback:` variant is reported once and becomes that variant's public problem
response, using its `responses:` status. An explicit `failures:` mapping takes precedence.

The illustrative awaited data calls below belong to a later release, not v0.7 (X-1117).

An endpoint is an ordinary exported function carrying one of the kit's aspects: `@get`, `@post`, `@put`, `@patch`, `@delete` (specialisations of `@http` for methods without a shortcut). The aspect carries the route, the authorisation requirement, the status map for the response enum, the failure destination, limits and an optional observation schema; there is no `endpoint` head, no DTO requirement and no attribute on enum variants.

```fortis
// illustrative
import fortis.data { Db }
import fortis.http.server { PublicApi, PublicProblem, get, post }
import fortis.security { Authorisation, Identity, Role }

export enum CustomerAccess implements Authorisation[Identity] {
  Read
  Create
  export pure func grantedTo(self, who: Identity) Bool => match self {
    Read => who.hasRole(Role.Staff) || who.hasRole(Role.Admin)
    Create => who.hasRole(Role.Admin)
  }
}

export enum GetCustomerResponse {
  Found(customer: Customer)             // the model encodes itself (section 4.5)
  NotFound
  Unavailable(problem: PublicProblem)
}

export enum CreateCustomerResponse {
  Created(id: CustomerId)
  Unavailable(problem: PublicProblem)
}

@get("/customers/{id}",
  auth: CustomerAccess.Read,
  responses: { Found: 200, NotFound: 404, Unavailable: 503 },
  fallback: Unavailable,
  observe: CustomerOps,
)
export PublicApi async try func getCustomer(db: Db, who: Identity, id: CustomerId) GetCustomerResponse {
  let customer = await Customer.find(db, id) or fail
  if customer == null {
    return NotFound
  }
  capture tier = customer.tier
  return Found(customer: move customer)
}

@post("/customers",
  auth: CustomerAccess.Create,
  responses: { Created: 201, Unavailable: 503 },
  fallback: Unavailable,
  limits: { bodyBytes: 65536, timeout: 5s },
)
export PublicApi async try func createCustomer(
  db: editable Db,
  who: Identity,
  name: owned String<scalars: 1..120>,
  tier: CustomerTier?,
) CreateCustomerResponse {
  let created = await Customer.create(editable db,
    name: move name,
    tier: tier ?? CustomerTier.Standard,
    accountId: who.accountId,
  ) or fail
  return Created(id: created.id)
}
```

**The v0.3 forms (X-889; X-900 to X-902).** An endpoint is a function, or a method of the application's state type, which writes `PublicApi`. A handler returns its body type, which is `Encodable`, with the success status `status:` (200 to 299, 200 by default); `failures:` maps declared errors to statuses from 400 to 599, and any other failure is a 500 problem; an envelope enum with `responses:` stays for an endpoint with several success shapes, and takes no `status:`; each of its entries is a status from 100 to 599, written as an integer literal in any spelling (LR 3.5, 11.8; X-1182, D-1646). `auth:` names a value of a type implementing `Authorisation[C]` (`fortis.security`), and the endpoint then takes `who: C`, `C` implementing `Identity`; `who` is written only with `auth:` or `scopes:`. `scopes:` lists, as a list literal (or `List.of`) of string literals, the scopes the request's credential must all hold (8.2): at least one, each a scope token (RFC 6749 3.3: one or more of `!`, `#` to `[` and `]` to `~`), none twice; it is written with `auth:` or without it, never on a page (whose caller comes from a session, which holds no scopes); an endpoint with `scopes:` alone takes at most one caller, `who` (X-1417, for review). A handler that needs its request's context takes `request: RequestContext` and logs through `request.log`, a `Logger`. The kit's `http` has no hooks: its arguments are metadata the server reads, and the kit's validator judges each application in both checkers. `Routes.of(...)` is a constant naming endpoints and other groups by declaration; the kit exports `health`, `ready` and `metrics` (`GET /health`, `/ready`, `/metrics`) and the group `operations` naming them. A malformed `status:`, `responses:` status, `failures:`, `auth:`, `scopes:` or `who` is `E-TYP-150`, as any argument that does not match its aspect.

```fortis
// illustrative
import fortis.http.server { PublicApi, RequestContext, Routes, get, operations, post }
import fortis.security { Authorisation, Identity }

export class OrderBook {
  limit: Int
  @get("/orders/{id}", auth: OrderAccess.Read, failures: { NoSuchOrder: 404 })
  export PublicApi try func getOrder(self, who: Caller, id: Int<1..>) Int {
    if id > self.limit {
      fail NoSuchOrder(id: id)
    }
    return id
  }
  @post("/orders", status: 201, auth: OrderAccess.Write)
  export PublicApi func placeOrder(self, who: Caller, request: RequestContext, quantity: Int<1..>) Int {
    request.log.info("order placed")
    return quantity
  }
}

const orderRoutes: Routes = Routes.of(OrderBook.getOrder, OrderBook.placeOrder, operations)
```

**Limits (v0.5; X-1036, X-1037, X-1041, X-1042).** `HttpLimits` holds
`bodyBytes: Int<0..1073741824> = 8388608`, `timeout: Duration? = null`, `rate: Rate? = null` and, from v1.1,
`fileBytes: Int<0..1073741824>? = null`, the largest file an upload form takes (4.2, *Uploads*; X-1408, for review).
`Rate` holds `requests: Int<1..1000000>` and `per: Duration`. A route may write
`limits: { bodyBytes: 65536, timeout: 5s, rate: { requests: 10, per: 1min } }`.
Every entry is constant; a non-positive `timeout` or `per` is `E-HTTP-005` (PLAT-04-01),
corrected by supplying a positive duration. The route and server-wide limits both apply: the smaller
body size, file size and timeout win, and a rate must satisfy both token buckets. A `fileBytes` on an endpoint
that binds no upload form is `E-HTTP-005`, a limit that cannot apply, corrected by removing it (X-1408, for review). With no timeout there is no
deadline. The deadline starts when the route matches, including authentication and body reading.
A queued request already past its deadline skips authentication and spends no rate token (D-1360).
At it the client receives 503 `http.timeout`, without waiting for the handler. The handler continues
on its worker, but its result is discarded. A data operation begun after the deadline, or still in
progress at it, fails `data.busy`; an uncommitted transaction rolls back. An outgoing call has at most
the time remaining and fails `http.timeout` when it expires. The access record has status 503 and
`timeout: true`; if the handler started and finishes late, a `warn` record gives its lateness.
A request whose deadline passes before its handler starts does not call the handler or poll its future and
writes no lateness warning, including one waiting for the program thread after binding (X-1070; X-1142,
for review; D-1560). An async handler observes the deadline at its next cancellation point, including the end
of an `await` whose blocking child finishes after the deadline; its following statement does not run (LR 12.4;
D-1561). The server span
ends when the host chooses the response, with its status and failure; the continuing handler keeps
the same trace context for late logs and child operations (X-1052).

A token bucket is per route and key, initially holding `requests` tokens and refilling continuously
at `requests` per `per`. The key is the authenticated identity on `auth:` routes, otherwise the client
address, with an IPv6 address counted by its /64. The complete caller value supplies the identity key;
for data values this is its canonical text, independently of any display method (X-1051). The check follows authentication and authorisation,
before CSRF and body reading. Preflight and dispatch each take a serving slot; waiting for a body
holds neither a worker nor the interpreter evaluator (D-1350). An empty bucket answers 429 `http.rate_limited`, with `Retry-After` in
whole seconds rounded up. Each route keeps at most 10,000 keys, evicting the least recently used;
a refused request refreshes recency but spends no token from either bucket (X-1051).
Counting is per process. The kit's `/health`, `/ready` and `/metrics` take no server-wide limits.

**Pages and forms (v0.4; X-993, X-994, X-997).** A handler may also return `Page`, `Html[Body]` or
`Html[Flow]` from `fortis.web.ssr`, or, from v1.1, `Download` from `fortis.http.server` (4.2, *Downloads*; X-1408, for review). The first three are HTML responses; none needs a JSON codec. The ordinary `status:`
and `failures:` checks still apply. Other fragment categories are not endpoint bodies.
A local path starts with `/` but not `//`, contains no scalar at or below U+0020, none from U+007F
to U+009F, and no backslash; every `%` is followed by two hexadecimal digits. Both `LocalPath.parse`
and the checkers' literal proof use this rule. A string literal where HTTP's `LocalPath` is expected
materialises as that kit value when proved; an unproved literal or expression is refused with
`E-TYP-040`, directing the author to `LocalPath.parse(text) or fail` (X-997, X-1008).

`HEAD` is written with `@http(method: HttpMethod.HEAD, path: ...)`. A `Form[T]` parameter binds the whole form body only on `POST`, `PUT` or `PATCH`, with no other body-bound
parameter (`E-HTTP-002`). `T` is a class whose fields are integers or strings with their refinements, `Bool`,
payload-free enums, `Secret[String]`, `Upload` from `fortis.web.forms` (v1.1, an *upload form*, 4.2; X-1408, for review),
or one optional layer around one of those. `List[Upload]` is not a field type in v1.1. Each unsupported field is
refused with `E-HTTP-002`, naming that field. A form is not a path or query parameter. `Shown[T].text`, `error`
and `input` require a string literal naming a field of `T`; any other argument is `E-FORM-001`, corrected by
writing the field's literal name. These rules use the kit declarations' identities, including qualified imports.

**Dispatch (X-920 to X-922).** The server answers each request in one order. The path is normalised by the rule below (a path that is not one is a 400 problem, `http.bad_path`); the routes the head lists are matched (no template matches: 404, `http.not_found`; one matches for another method: 405, `http.method_not_allowed`, with `Allow`); an endpoint with `auth:` or `scopes:` is authenticated and authorised before anything else of the request is read (an issuer whose keys cannot be had, 8.2: 503, `auth.keys_unavailable`, with the `error` record `authentication unavailable`; no credential the authenticator accepts, or no authenticator given to `run`: 401, `http.unauthorized`, with `WWW-Authenticate: Bearer`; a credential without every scope `scopes:` lists: 403, `http.forbidden`, with `WWW-Authenticate: Bearer error="insufficient_scope", scope="..."`, the listed scopes in their written order joined by a space, and the `warn` record `authorisation refused` whose `scopes` field names them, never the credential's (RFC 6750 3.1; X-1417); a caller the rule does not grant: 403, `http.forbidden`), the scope step before the rule, so a rule never runs for a credential without the endpoint's scopes; an endpoint without `scopes:` answers as before; the path, the query string and the body are bound (a value that does not decode: 422, with the failure's code and the parameter); each coerced parameter's coercion runs, in parameter order (a failure: 422, with the failure's code and the parameter, unless `failures:` maps it); the handler runs, and its failure takes the status `failures:` gives it, or 500. A query string is percent-decoded (`%XX` only), each key names a query-bound parameter, once; an integer, a `Bool`, an enum or a `String` takes its text as written, any other type reads the value as JSON. `lenient: { note: true }` lists the request-bound parameters whose types ignore keys they do not declare, at any depth. The kit's `health` answers 200 with `"ok"`; `ready` answers 200 with `"ready"` while the host serves and every check the head's `readiness:` names returns `true`, and 503 (`http.not_ready`) otherwise; `metrics` answers the registry's exposition (`text/plain; version=0.0.4`). The response echoes the request ID, and a request no route matches is counted under the route `unmatched`. The dispatcher is a function from a request to a response, in `fortis-runtime` for the VM and native code and in the interpreter; the server loop reads requests off sockets and calls it.

**Request binding.** A handler parameter is bound from exactly one place, decided in this order: (1) **server context**, if its type implements the marker interface `ServerContext` (Language Reference 9.5: a marker is implemented only by explicit declaration, so `String` never qualifies). The implementations are the per-request authorities `RequestContext` and `Identity`, which the server adapter mints for each request from the process capabilities; the data kit's `Db` and `Tx` are obtained by calls on the state's `Database` instead (5.2; X-964), and the jobs kit's `Queue` and `TaskContext` are made by its job adapter (5.5). The server makes no other request context: it has no way to make one, so a class of a program or of another package that implements `ServerContext`, in its declaration or in an `implement` block, is bound from nothing, and a request for its route is answered 422, or runs it with `null` where the parameter is optional and the request does not name it, on every backend (D-2355, D-3026); a context that a package declares with a factory the server calls is a later design; a route template or request field naming such a parameter is an error at the aspect (`E-HTTP-004`); (2) the **path**, if the template names it (`{id}`); (3) otherwise the **query string** on `GET`/`DELETE` and the **request body** on `POST`/`PUT`/`PATCH`. A body or query field with no matching parameter is rejected (422), a required parameter the request does not supply is rejected, an optional parameter (`T?`) may be absent, a parameter may be `owned` (the decoder produces the value), and refinements and nominal constructors run before the body executes. A handler that wants a whole structured body takes one parameter of a `Decodable` type instead; a `model` type is never accepted as a request parameter (`E-HTTP-002`), so a request shape is always written out. That holds for a parameter bound from the body or the query string, an optional one or a newtype over a model included, and for a coerced parameter's accepted type, and for a model anywhere inside such a type: a field of a request class, a collection's or a generic type's argument, an optional, a tuple's or a record's element, or a variant's payload (`items: List[Item]`, `order.item: Item`), since the request would still assign the model's columns (D-3001); a coerced parameter's body type may be a model (below). The record's correction is a class of the request's own fields, with `derive Codec`, from which the handler, or a coercion the parameter names, makes the model. Fortis 1.0 accepted such a parameter and decoded every column of the model from the request; refusing it is a soundness fix that Language Reference 4.8 allows, since this section always refused it (D-2326), and refusing a model inside one follows from the same reason, that a request's shape stays apart from a table's (D-3001; the integrator's decision of 10 December 2026, for the owner's review). What this guarantees is exactly that no request is ever assigned into an existing object or a row: the values a request may supply are the handler's parameters and nothing else. It does not decide which of those values the caller is *entitled* to send; whether `accountId` may come from the request or must come from `who.accountId` is the handler's authorisation decision, and writing it as a named argument makes that decision visible, not automatically correct. A capability type (Language Reference 11.6) is not server context: a capability enters a program only through `main` (PLAT-02-02), so an endpoint parameter of one, optional or `Shared` included, is `E-HTTP-002`, corrected by holding the capability, or what `main` makes from it (a `Client` from the `Network`), in the application's state and reaching it through `self`. So it is with the standard library's other authorities that are not server context, the data kit's `Database`, `Db` and `Tx`, which no host makes for a request: a parameter of one is `E-HTTP-002`, corrected by holding the `Database` in the state and obtaining a `Db` or `Tx` from it with a call in the handler; a newtype over any of these is the same parameter. A program's own authority class keeps its rule, that no request supplies one (D-2346). Fortis 1.0 listed the capability types among this rule's implementations and accepted a parameter of one, or of a `Database`, `Db` or `Tx`, which no backend could bind: the interpreter stopped at the first request, the VM answered 422 and native code did not build. Refusing it is a soundness fix that Language Reference 4.8 allows (D-2332; the integrator's decision of 10 December 2026, for the owner's review). Giving an endpoint a capability from the host would be a new feature, for the owner to decide.

**Coerced parameters (X-1413, for review).** A handler parameter with a coercion (Language Reference 8.5) is bound by its **accepted type**, the coercion's parameter type, from the place the rules above give its name: the whole body, a path segment or a query key. The kit decodes that type as it decodes any parameter's (a value that does not decode: 422, with the codec's code), then gives the value to the coercion, after authorisation and before the handler's hooks and body, once per request. A coercion's failure is a binding failure: a problem carrying the failure's code and the parameter's name and never its payload, 422 unless the route's `failures:` maps that error, whose status then answers. The handler never runs, and its `fallback:` never receives the failure; a page endpoint answers the kit's error page with that status. The accepted type follows the binding rules (a `Decodable` type for the body or a query value, the path-type domain for a path segment; `E-HTTP-002` and `E-HTTP-003` otherwise), and a coerced parameter is always bound from the request, never from the server's context or the caller (`E-HTTP-002`). The body type is the handler's own and may be any type, a `model` type included, since the request never assigns into it: the coercion, named in the head, builds it. So `placeOrder(order: OrderRequest coerced by orderRequest)` decodes the body as `orderRequest`'s `OrderForm`, and a body naming an unknown item is answered `{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"orders.unknown_item","requestId":"b07","parameter":"order"}`. OpenAPI (4.4) describes the accepted type and lists the coercion's failure codes among the route's answers.

The kit declares the aspects (the Language Reference, section Effects and contracts, defines the mechanism):

| Aspect | Properties | Behaviour |
|---|---|---|
| `http[R](method, path, responses, auth?, fallback?, observe?, limits, retry?, cache?, location?, lenient?)`; `needs who: Identity` | `responses: VariantMap[R, HttpStatus]` or entries `{ status, media }`, one entry for every variant of `R`, the `fallback` variant included (LR 6.9; X-1173); `auth` is any `Authorisation`; `fallback` is the variant constructor that receives an unhandled failure; `limits`, `retry` and `cache` are nested records with defaults; `lenient` lists parameters that ignore unknown fields | `before`: bind and validate the request into the handler's parameters, enforce limits, check `auth` against `who` (every handler therefore takes `who: Identity`; an anonymous request binds the anonymous identity). `on failure`: with a `fallback`, report once, build a `PublicProblem` from the receipt and return the variant; without one, re-fail |
| `get`, `post`, `put`, `patch`, `delete` | `path` positional, then every `http` property except `method` | `= http(method: …, …rest)`; the canonical spelling, which the formatter produces from `@http(method: GET, …)` |

The aspects `needs PublicApi`, so every handler carries the `PublicApi` contract in its modifier position (section 12).

**Route table and conflicts.** Routes are registered as a compile-time constant so that conflicts are compile errors. A route group is a constant initialised with `Routes.of(...)`; naming one initialised otherwise (`const extras: Routes = raw`) as a group, in `Routes.of` or in the head's `routes:`, is `E-TYP-040`, since no checker would see its routes and no backend would serve them (D-1156): write `Routes.of(raw)`. A group exists only there, when the program is compiled: read or built as a value anywhere else (`copy group` or `Routes.of(…)` in a function, a group passed to a parameter), it is `E-TYP-040`, since no backend holds one at run time (D-3116). The kit's `operations` group is `GET /health`, `GET /ready` and `GET /metrics`, so a program's own route at one of those paths beside it is `E-HTTP-001` like any other conflict (D-1158).

```fortis
// illustrative — src/routes.ft
export const routes = Routes.of(customers.getCustomer, customers.createCustomer, invoices.getInvoice)
```

Two routes conflict when they have the same method and some request path matches both templates. Literal segments must be equal; a `{param}` segment matches any single segment **that parses as the parameter's type**. So that this is decidable, a path parameter's type must come from the closed **path-type domain**: integer types and refinements (decided by interval intersection), `Bool`, enums without payloads (decided by literal sets), `String` with or without a scalar-count refinement (overlaps any literal within the count), and nominal newtypes over those, compared by representation (so `CustomerId` and `OrderId`, both `Int<1..>`, overlap). Any other parameter type in a path is rejected (`E-HTTP-003`), as is a template that is not one: an empty, `.` or `..` segment, a literal segment holding `/ ? # % { }`, or a malformed or repeated `{name}` (X-900). Hence `/customers/{id}` with `id: CustomerId` and `/customers/new` do not conflict, `{a: Int<1..9>}` and `{b: Int<10..20>}` do not, and `{id: String}` with `/customers/new` does (`E-HTTP-001`, naming both functions). There is no precedence rule between literal and parameter segments. Paths are normalised once, by the same rule in the checker and the server: split on `/` first, then percent-decode each segment, then reject a segment that is empty, `.`, `..`, or contains a decoded `/`, then NFC, from Unicode 15.1's tables (LR 6.6); so `/files/a%2Fb` is a 400, never a one-segment or two-segment match, and a `String` path parameter receives its segment in NFC. A template's literal segments are compared in NFC as well, by the server when it matches a request and by the checker when it judges conflicts (and counts a literal's scalars against a `String` refinement), so a literal written decomposed matches exactly the requests the composed one does (X-1169). A template parameter with no handler parameter of that name is an error at the aspect (`E-HTTP-003`). A group's conflicts are judged at its `Routes.of`, over its endpoints and the groups of its own module, and at the head's `routes:`, where every group meets (X-901). `Server.create(network, listen:, routes:, …)` takes the constant; dynamic registration (`Router.add(...)` at run time) is outside PLAT-04-09 and carries the documented reduced guarantee that conflicts are a startup failure.

**Page and session declarations (v0.4; X-1000).** `fortis.http.server` declares `LocalPath.parse(text)`
as a fallible local-path parser and the request's `Session` with fallible `start(caller)` and `end()` methods.
`RequestContext.session` is a `Session`; `RequestContext.csrf` is a `CsrfToken`. These declarations introduce no
web-package dependency (PLAT-07-01). The token's trusted `markup()` supplies the hidden input that an `html` block writes (8.2; X-1012).
`LocalPath.parse` uses the local-path rule above; other input fails `path.invalid` (X-997, X-1008).

### 4.2 Boundary behaviour

**Limit refusals (v0.5; X-1041, X-1042).** A route deadline answers 503 `http.timeout` and an
exhausted rate bucket answers 429 `http.rate_limited` with `Retry-After`. Each is a problem response,
or the ordinary HTML error page for a page route, with the same security and cache headers.

**Response bodies (D-1295).** The host writes no body and no `Content-Length` for a 1xx, 204 or 304 response,
even when the handler returns a value. A HEAD response writes no body; for other statuses its `Content-Length`
is the encoded representation's byte length, as for GET.

**Files (v1.1.0; X-1366).** The files of the folder that the head's `files:` names (2.3) are part of the program.
A native build puts them in the executable, which then reads nothing from the disk to answer a request; the interpreter
and the VM read them once, before the program starts. A request is only ever looked up in that fixed table, by its
whole path, so no request reaches another file, and no `FileSystem` is involved.

The folder holds regular files and folders. Each of these stops the build, the run or the test with `E-APP-001` at
the entry, naming the path, so that nothing is published or left out in silence: a folder that is missing, or is not a
folder; a `project.yaml`, in any letter case, in a folder on the way to the served one or
anywhere inside it, since that folder is another package and its source would be published; a symbolic link, the folder itself included; anything else that is not a regular file or a folder; a name that starts with `.`
(`.env`, `.git`), except the folder `.well-known` directly inside; a name that is not UTF-8; two names that one
address would reach, which are equal in NFC; a file that cannot be read; and more than 10,000 files or 256 MiB in all. For a package, loading it comes first, and
refuses some of these itself (2.3).

- **Which path.** Routes come first and are unchanged: files answer only a path that no route's template matches,
  whatever the method. The path is decoded once, by the router's rule (4.1), and compared whole, case included;
  nothing is normalised further. `/a/b.css` is the file `a/b.css`. `/` is `index.html`, and `/a/` is `a/index.html`;
  one `/` at the end is the only empty segment a path may have. `/a`, where `a/index.html` exists, is a 308 to `/a/`,
  whose `Location` is written from the folder's own name, percent-encoded, without the query string. There are no
  listings: a folder without an `index.html` is not found.
- **Methods.** `GET` and `HEAD`. Another method on a path that has a file or the redirect is the 405 problem, with
  `Allow: GET, HEAD`.
- **Not found.** The 404 problem, `http.not_found`, as for an application without files. When the folder has a
  `404.html` directly inside, that file is the body, for every method, and the status is still 404. A path that the
  router refuses is the 400 problem, `http.bad_path`, as before, except that one ending in a single `/` is now a path,
  found or not.
- **Headers.** `Content-Type` from the name's extension, in any case: `html`, `css`, `js`, `mjs`, `json`, `map`,
  `txt`, `md`, `xml`, `svg`, `webmanifest` (each with `charset=utf-8`), `png`, `jpg`, `jpeg`, `gif`, `webp`, `avif`,
  `ico`, `woff`, `woff2`, `ttf`, `pdf`, `wasm`, `mp4` and `webm`; otherwise `application/octet-stream`. Every file has
  `X-Content-Type-Options: nosniff`, `Cache-Control: no-cache`, so a browser asks again before it reuses a copy, and a
  strong `ETag`, the SHA-256 of its content. `html` and `svg` files, which a browser opens as documents, also have
  `Referrer-Policy: same-origin` and the policy of a page without its `default-src`:
  `Content-Security-Policy: base-uri 'none'; frame-ancestors 'none'; form-action 'self'`. The checked `html` of a page
  can hold no inline script or style, so a page forbids them; a file may have been written with them.
- **Conditional requests.** `If-None-Match` is read as RFC 9110 13.1.2 says: a list, its tags compared without
  regard to `W/`, or `*`. A match is a 304 with the same `ETag` and `Cache-Control` and no body. A field that is not such a list matches nothing.
  There are no ranges and no compression in this version: `Range` and `Accept-Encoding` are ignored.
- **The host.** An application serves its own folder and no other application's. Every file and redirect has the one route label `files` in access records, metrics and traces, never
  its path; a 404 or 405 is `unmatched`, as it is for a route. A file is public: no `auth:` applies to it, and it reads
  no session and sets no cookie. The call's `limits:` apply to all the files together as to one route that sets none of
  its own (4.1), with one rate bucket for each client address, and so do admission and the shutdown deadline (2.3). The
  host answers a file without the program's thread.

The shared tables `tests/cases/http/files.json` and `files_read.json` fix this on every backend.

**Pages and forms (v0.4 R4, R5; X-1005).** A handler returning `Page`, `Html[Body]` or `Html[Flow]`
answers `text/html; charset=utf-8`. A fragment is a page with a null title. `Page.html` writes
`<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>`,
the escaped title, `</title></head><body>`, the fragment's markup and `</body></html>`. A null title uses
the application's head name. `status:` sets the success status; `Page.redirect` instead answers 303 with
`Location` and an empty body, and the kit's redirect to an OpenID Connect issuer (8.4; X-1418), the third kind of
`Page`, answers 303 to the issuer with its binding cookie's `Set-Cookie` and `Cache-Control: no-store`. Non-ASCII characters in `Location` are percent-encoded as UTF-8 bytes;
ASCII characters and existing percent escapes are preserved (X-1007). A declared page failure writes its status and code, never its payload;
an undeclared failure writes 500 and `http.internal_error`. JSON endpoints retain their problem responses.
Every HTML response has X-998's CSP, `X-Content-Type-Options: nosniff` and `Referrer-Policy: same-origin`.
Every HTML response of an application with a session authenticator, other than a file's, including error and session refusal pages, and every response that sets a cookie, including a redirect after starting or ending a session, also carries `Cache-Control: no-store` (X-1020, X-1023).

**Request binding (X-1017, X-1018).** A GET or HEAD page endpoint (returning the kit's `Page`,
`Html[Body]` or `Html[Flow]`) ignores query keys that name none of its query-bound parameters.
A HEAD page endpoint binds its request parameters as GET does. Declared parameters still bind and undergo
the ordinary presence, repetition, decoding and refinement checks.
JSON endpoints retain the 422 refusal for unknown query keys (4.1).
An `application/x-www-form-urlencoded` body sent with `POST`, `PUT` or `PATCH` to an endpoint with no
body-bound parameter is accepted when it holds no field (a form with only a button) or only one `_csrf`
field. The session adapter checks that field before binding (8.2). Any other key, repeated `_csrf` field or
malformed form body retains the 422 refusal. Other methods ignore the body, as before.

A body-bound `Form[T]` takes `application/x-www-form-urlencoded` (optionally `charset=utf-8`,
case-insensitive). Another media type is 415, `http.unsupported_media_type`; malformed percent escapes or
non-UTF-8 decoded bytes are 400, `http.bad_body`. The endpoint's `limits: HttpLimits(bodyBytes: N)` bounds every request body it receives, JSON as well as forms, before any decoding, under the host's body limit; an oversized body is 413, `http.too_large`. Methods that ignore their body are unaffected (X-1022).
`HttpLimits.bodyBytes` defaults to 8 MiB and accepts 0 to 1 GiB (X-1006).
`+` means space. Unknown keys, including `_csrf`, do not enter `T`; CSRF validation belongs to the session
adapter. Each declared field is decoded once. A repeated declared key makes that field invalid and retains
its first value for redisplay. Integers use canonical decimal text; a checkbox is true when present and false
when absent; enums use their variant names. An absent or empty optional field is null. An absent required
field other than a checkbox is invalid. Refinements are checked before `Valid` is constructed. A secret field may be `Secret[String<scalars: a..b>]`, including one optional layer; its inner string refinement is checked at binding, and an out-of-range value re-shows the field's bounds message with empty text (X-1044).
`Invalid` retains one message per failing field and the submitted text, except that secret text is never
retained in `Shown`. Messages describe the type and bounds and never interpolate submitted text.
The shared table `tests/cases/forms/decode.json` fixes their wording and rendered bytes.

`Shown.blank` has empty text and no errors. `text` returns empty text for a secret or an absent field;
`error` returns its message or null. `input` writes a label linked by `for` to the field's `id`, with
`name` equal to the field name, and a text, number, checkbox or password input, or a select containing
every enum variant. A non-optional field other than a checkbox is `required`. Values are re-shown except for passwords; a
checkbox uses `checked`. An error adds `aria-invalid="true"`, `aria-describedby="FIELD-error"` and
a following span with that id. Text escapes `&`, `<`, `>`, NUL and carriage return as `&amp;`, `&lt;`,
`&gt;`, U+FFFD and `&#13;`; double-quoted attributes also escape `"` and `'` as `&quot;` and `&#39;`.

**Uploads (v1.1; X-1408, for review).** `fortis.web.forms` declares `Upload`, a file a browser sent: its `name`,
`mediaType` and `bytes` are exported fields, none of them trusted, with `size()`, the content's length in bytes,
and `detectedType()`. A `Form[T]` whose class has an `Upload` or `Upload?` field is an *upload form*, and its
endpoint an *upload route*. An upload form binds a `multipart/form-data` body of `POST`, `PUT` or `PATCH`, with
exactly one `boundary` parameter of 1 to 70 of RFC 2046's boundary characters, quoted or not; another media type is
415, `http.unsupported_media_type`, and a missing, repeated or malformed boundary is 400, `http.bad_body`. A form
without an `Upload` field keeps the URL-encoded rule above. `Upload` derives nothing, so it is never a JSON body, a
query value or a path segment (`E-HTTP-002`, as for any type that is not `Decodable`).

- **Parts.** The preamble and the epilogue are ignored; each delimiter starts a line, and the closing delimiter must
  be present. A part's head is at most 8 KiB and 16 lines, each ending in CRLF, with one
  `Content-Disposition: form-data` that has a `name` and, for a file, a `filename` (`filename*` is ignored, as RFC 7578
  says senders should not write it); a quoted parameter is taken as written up to its closing quote, except for the
  escapes browsers write, `%22`, `%0D` and `%0A`. A name and a file name must then be UTF-8. A file's
  `Content-Type` is read; a `Content-Transfer-Encoding` other than `binary`, `8bit` or `7bit` is refused. More than
  256 parts, a head past its bounds or malformed, a part cut short or a missing closing delimiter is 400,
  `http.bad_body`. A part's content is never decoded: a nested `multipart/mixed` part is a part like any other.
- **Fields.** A part without a `filename` binds a text field: its content must be UTF-8 (otherwise 400, as for a
  URL-encoded form) and is then decoded as a URL-encoded value is, taken literally, with no `+` or percent decoding.
  A part with a `filename` binds an `Upload` field, and a part with an empty `filename` and no content, which a
  browser sends for an empty file input, is absent. The rules above hold: each declared field is decoded once, a
  repeated one is invalid, a part that names no field is read and dropped, a secret is never re-shown. A missing
  `Upload` is invalid with `Choose a file`; a text part for an `Upload` field, or a file part for a text field, is
  invalid with that field's ordinary message; a file larger than the file limit is invalid with `Choose a file of
  at most N`, N written in MiB or KiB when the limit is a whole number of them, otherwise in bytes. The messages are
  in `tests/cases/forms/decode.json`.
- **The values.** `name` is the file name's last segment after any `/` or `\`, without C0 and C1 controls or
  U+007F, in NFC, and empty when that leaves `.` or `..` or nothing: a name is never a path. `mediaType` is the
  declared type in lower case without its parameters, or `application/octet-stream` when the part declares none or
  one that is not `type/subtype`; the host never reads the content to decide it. `detectedType()` reads the first
  bytes against a fixed table (`tests/cases/forms/signatures.json`: PNG, JPEG, GIF, WebP, AVIF, PDF and ZIP) and is
  null for anything else; SVG and text are never detected. A program that takes only some kinds of file checks
  `detectedType()`, never `mediaType` or `name`.
- **`Shown`.** `input` writes a file input (`type="file"`), `required` unless the field is optional, with the error
  attributes and span of the other inputs and no `value`; `text` is always empty, as a browser cannot be given a
  file back.
- **Limits.** The route's effective `bodyBytes` bounds the whole request and is checked against `Content-Length` before
  any of the body is read (413, `http.too_large`); for an upload route it replaces the host's 1 MiB framing bound, and
  the body is kept as bytes. `fileBytes` (4.1) bounds each file; null means the body's limit. The host holds at most
  64 MiB of upload bodies at once, or twice the largest upload route's body limit if that is more; a request past it
  is 503, `http.overloaded`, before its body is read. An upload body has 30 s from the head plus one second for
  every 64 KiB it declares, else 408, `http.timeout`. The rate limit, authentication and authorisation come first, as
  for every route. Only upload routes change: an application without one frames, limits and answers every request
  as before, byte for byte.
- **CSRF.** The session adapter reads `_csrf` from a multipart part of that name as it reads a URL-encoded field
  (8.2).
- **Keeping a file.** The host holds a body in memory until the handler returns and writes nothing to disk. A file
  is never added to `files:`, which is part of the program; a program keeps an upload where its own authority
  reaches, such as a `FileSystem` subtree its state holds (10.1), under a name it chooses. Access records, traces and
  metrics never carry a file's name, type or content.

The shared tables `tests/cases/forms/multipart.json` (well-formed and hostile bodies) and `signatures.json` drive the
parser and `detectedType()` in both languages, and `conformance/programs/v11_upload_*.ft` send uploads to a service
on every backend.

**Downloads (v1.1; X-1408, for review).** A handler may return the kit's `Download`, made with
`Download.of(bytes, mediaType:, name:)` (`name` optional), to answer a file it keeps, such as an upload. The answer has
the route's `status:`, the content as its body, and these headers: `Content-Type`, the declared type normalised as an
upload's is, with the `charset` the `files:` table gives it, when that table knows the type, otherwise
`application/octet-stream`; `Content-Disposition: attachment`, with `filename` when the name made safe as an upload's
is not empty (each character outside printable ASCII, and `"` and `\`, written `_`), and `filename*` in UTF-8 when that
changed it; `X-Content-Type-Options: nosniff`; `Content-Security-Policy: sandbox; default-src 'none'`; and
`Cache-Control: private, no-cache`. An `<img>` still shows a picture so answered, but no browser opens it as a page
of the site. `Download` is not `Encodable`: it is a body only as a handler's result. The shared table
`tests/cases/http/downloads.json` fixes the headers in both languages, and `conformance/programs/v11_download.ft` the
answers on every backend. The test client reads a response's body as text, so a test checks a download that is UTF-8.

`LocalPath.parse` accepts the local paths defined in 4.1.
`SafeUrl.parse` accepts relative references and the case-insensitive schemes `http`, `https` and `mailto`.
A network-path reference (`//host/…`) is relative but may name another site; a link that must stay on the site takes a `LocalPath`.
It rejects every other scheme and a colon in a relative reference's first path segment, and applies
4.1's character and percent-escape rule. Neither parser trims or decodes the input.
Refusal is `path.invalid` (X-1005).

- External input is decoded, validated and converted to refined nominal types before the handler runs.
- Wire encodings for 64-bit integers, `Decimal`, timestamps, enums, nullability and bytes are explicit per schema; a client that cannot represent a value receives an error, never a truncated value.
- Body, header, decompression, depth and time quotas and streaming backpressure have safe defaults (v0.3's are the host's, 2.3, X-945).
- Identity and authorisation are separate; object and tenant checks run at the action boundary.
- Domain outcomes map to declared variants; operational failures go to one reporter/response adapter. Public problems follow RFC 9457 with safe codes and correlation IDs.
- Pagination uses one encoding: an opaque cursor (`Cursor` nominal type, base64url of a signed, versioned token).
- A timeout after a mutating request is an unknown remote outcome; retry requires an idempotency key.

### 4.3 Closed enums on the wire

A closed source enum cannot hold a value a newer server adds. For every enum that crosses the wire, the codec generator emits a transport enum with an explicit unknown case and a fallible conversion to the domain enum:

```fortis
// illustrative, generated
export enum CustomerTierWire {
  Standard
  Business
  Enterprise
  Unknown(raw: String<scalars: 0..64>)

  export try func toDomain(owned self) CustomerTier {
    return match move self {
      Standard => CustomerTier.Standard
      Business => CustomerTier.Business
      Enterprise => CustomerTier.Enterprise
      Unknown(raw: value) => fail UnknownWireValue(field: "CustomerTier", raw: move value)
    }
  }
}
```

Compatibility is directional. The generator classifies every change as safe-for-requests, safe-for-responses, safe-for-stored-values, or breaking, and the release verifier blocks a breaking change without a version bump.

### 4.4 Schema and SDKs

OpenAPI is generated from the source contract. The pinned version is OpenAPI 3.1.1 (`https://spec.openapis.org/oas/v3.1.1.html`). Constructs that cannot be expressed produce a diagnostic, never an omission.

**The OpenAPI document (v1.1; X-1409, for review).** `fortis openapi DIR|FILE.ft [--application NAME] [--out FILE |
--check FILE]` writes the OpenAPI 3.1.1 document of a program's `application` head, from the route table the typed IR
carries (2.3) and the types it reaches, so it describes the service the backends serve. It checks the program first, as
`fortis build` does: a program with an error gets its records, exit status 1 and no document. A program whose modules
declare several heads names one with `--application`, else the command lists them and exits 2. The document goes to
standard output, or to `FILE` with `--out`; with `--check FILE` it writes nothing and exits 0 when `FILE` holds exactly
the bytes it would write, else 1 with a line naming the command that brings it up to date. The document is JSON, two
spaces of indentation, its keys in a fixed order, and the same program gives the same bytes on every host. It is the
production toolchain's command (`fortisc openapi`); `fortis build`, `run` and `test` write no document.

- **What it holds.** `info` gives the head's name, the manifest's `version:` (`0.0.0` for one file) and the head's
  documentation; `paths` one operation per route, its `operationId` the route's declaration as `routes:` reaches it
  (`OrderBook.placeOrder`; the kit's `health`, `ready` and `metrics`), qualified by its module where two would be
  alike. Path parameters, then query parameters, follow the handler's order, with their path-type domain or type;
  server-context parameters and `who` are never parameters. The body-bound parameters are the `requestBody`: the
  whole body when one class parameter takes it (4.5), else an object with one member per parameter; a `Form[T]` is
  `application/x-www-form-urlencoded`. A `lenient` parameter's schema admits unknown members at any depth. A coerced
  parameter (4.1) is described by its accepted type; its failure codes are among the 422's, whose
  `x-fortis-coercion` names each coerced parameter's coercion, or under the status `failures:` maps them to, and the
  type the handler's body sees never appears (X-1413, for review).
- **Every answer.** Each operation lists, by status, everything it can answer: its success (`status:`, an envelope's
  variants, a page's `text/html` and, for `Page`, 303 with `Location`), its declared `failures:` as problems whose
  `code` is the enumeration of the codes at that status, and the host's answers once the route is matched (PLAT-04-02):
  400 `http.bad_query` (and `http.bad_body` on a form), 401 and 403 with `auth:`, 403 on an unsafe method when the
  program keeps sessions, 413 on a method with a body, 415 on a form, 422 (`codec.invalid`, `codec.unknown_field`, a
  refinement's or a type's own failure), 429, 500 (an undeclared failure's own code) and 503 `http.timeout`. A page
  route's failures and limits answer `text/html`, as the dispatcher writes them; so do, on any route of a program that
  keeps sessions, the CSRF refusal (403) and a session the host cannot load (500), and a page's sign-in redirect is a
  303 with `Location`. The host's answers before any route
  is matched (400, 404, 405, 408, 411, 413, 414, 431, 503) are the components `host.NNN`, listed by the root's
  `x-fortis-host-responses`; every answer has `X-Request-Id`.
- **Types.** A schema describes the JSON wire text of 4.5 exactly, never more narrowly: an integer within ±(2^53 − 1)
  is an integer with its bounds; one reaching beyond is an integer or a digit string, its exact bounds in
  `x-fortis-integer`; a class, an enum and a newtype are components named by the type (module-qualified where two
  types share a name; a generic instance `Page_Order`), each with `x-fortis-type`, its module-qualified name. A
  declaration's documentation (Language Reference 3.7) is its `description`: it becomes public with the document.
- **Authentication.** An endpoint with `auth:` or `scopes:` lists, as alternatives, a scheme for each authenticator
  builder the program's own code calls: `Jwt.verifier`, an issuer's `verifier` and `Bearer.token` are `bearer` (with
  `bearerFormat: JWT` when no `Bearer.token` or `Bearer.scoped` is called beside them), `ApiKeys.header(NAME, …)` is
  `apiKey.NAME`, `Sessions.cookie` is `session`; a program that calls none gets `bearer`, the scheme the host's 401
  names. A key given scopes (`ApiKeys.scoped`, `Bearer.scoped`) is its key's scheme. `x-fortis-auth` gives the rule the
  caller must also pass. With `scopes:` (1.1; X-1417, for review) every alternative lists the endpoint's scopes, as
  OpenAPI 3.1.1's Security Requirement Object allows for any scheme; a session, which holds none, is not offered there;
  the 403 names `WWW-Authenticate`, required when the scope step is the route's only 403; and a program that checks an
  issuer's tokens adds `auth.keys_unavailable` to the 503 of each endpoint that needs a caller. The scheme stays
  `bearer`, never `openIdConnect` or `oauth2`, whose URLs `main` reads from configuration at run time.
- **What it refuses.** `E-HTTP-006` (PLAT-04-11), from this command alone and never from `fortis check`: two routes
  whose templates differ only in their parameters' names, which OpenAPI counts as one path, and an `ApiKeys.header`
  or `ApiKeys.scoped` whose header name is not a constant.

The key order, extensions and mapping are `tests/cases/openapi/`, whose golden documents the generator's tests compare
byte for byte. The release gate (`conformance/tools/openapi_check.py`) validates every document against the official
OpenAPI 3.1 schema, vendored with each file's SHA-256 in `reference/schemas/openapi-3.1/`, and serves each reference
service on the interpreter, the VM and native code: every answer must be one its document describes (the operation
the host matches, a listed status, the media type, the body's schema, a problem's code and the listed headers), and
the exchanges must reach every operation, success and declared failure, and authenticate with every scheme.

Swift, Kotlin and TypeScript SDKs preserve nominal wrappers, optionality, response cases, validators, auth hooks, pagination, cancellation and idempotent retry. Each SDK package ships contract fixtures and compatibility metadata. The oldest supported SDK version is a test target of every release.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-04-01 | Endpoints MUST be checked against handler signatures and the `responses` map of their aspect. | Route/schema mismatch fixtures. | API-001 |
| PLAT-04-02 | Framework-generated responses MUST appear in the resolved OpenAPI document. | Golden documents (`tests/cases/openapi/documents/`); the release gate's contract check on three backends (`conformance/tools/openapi_check.py`). | API-002 |
| PLAT-04-03 | Wire enums MUST have a generated unknown case and fallible domain conversion. | Old-client/new-server roundtrip. | new (T-08) |
| PLAT-04-04 | Generated SDKs MUST preserve wire semantics and precision. | Cross-language roundtrip tests. | API-003 |
| PLAT-04-05 | API changes MUST undergo directional compatibility analysis. | Breaking/nonbreaking corpus. | API-004 |
| PLAT-04-06 | Boundaries MUST validate, authorise and report under explicit contracts. | Tenant/object/error integration tests. | API-005 |
| PLAT-04-07 | The OpenAPI version MUST be pinned to 3.1.1 by versioned URL. | Generator golden tests (`tests/cases/openapi/documents/`); every document validated against the vendored OpenAPI 3.1 schema. | new (P-01) |
| PLAT-04-11 | `fortis openapi` MUST describe every operation the head serves and every answer it can give, MUST be deterministic, and MUST refuse with `E-HTTP-006` what it cannot describe. | Golden documents; the type table; refusal cases; schema validation; the three-backend contract check. | new (X-1409) |

---

### 4.5 Serialisation

JSON request and response bodies use the structural codec of the Language Reference (section Types, built-in interfaces). A response enum is an **envelope**, not a body: it is never encoded, and it does not implement `Encodable`. What must be encodable, recursively, is every payload field of every variant that produces a body, or a handler's body type when it has no `responses:`, and every parameter bound from a request must be `Decodable`; a type failing that is rejected at the aspect, not at run time (`E-HTTP-002`, X-900). `Secret[T]` implements neither, so it can appear in no JSON body. In v0.4, `Page`, `Html[Body]` and `Html[Flow]` responses instead render HTML (4.2). A `Form[T]` parameter decodes a URL-encoded form into `Valid` or `Invalid`, without requiring a JSON codec for `T`; its supported fields include `Secret[String]`, whose submitted text is never retained for redisplay (4.1, 4.2; X-994). The wire rules are fixed by the kit, not chosen per type, so two services never disagree:

| Fortis | JSON |
|---|---|
| nominal `type` newtype | its representation |
| enum without payloads | the variant name as a string |
| enum with payloads | `{ "kind": "Issued", "on": "…" }` |
| `T?` | the value or `null` |
| `Decimal`, `Timestamp` | strings (`"19.99"`, RFC 3339 UTC) |
| `Int64` / `UInt64` | a number within the IEEE-safe range, otherwise a string; the schema states which, so no client truncates silently |
| `Bytes` | base64url |

A response body is derived from the `responses:` map: a variant with one payload field encodes that value as the body; with several, an object keyed by field name; with none, an empty body. `PublicProblem` encodes as RFC 9457 with `application/problem+json`. Media type is JSON unless the map says otherwise (`Found: { status: 200, media: "text/csv" }`); every media encoder consumes the `Encodable` tree, so the payload type must still implement `Encodable`, and the encoder only decides the bytes. Headers are never part of the response enum: standard ones come from aspect properties (`cache: { maxAge: 60s }`, `location: "/customers/{id}"`), and a payload field of type `ResponseHeaders` is removed before the body is derived (so one remaining field is still encoded as a bare value); `ResponseHeaders` holds only `HeaderValue` fields (a bounded ASCII `String` refinement), so the same eligibility walk covers headers and a `Secret[T]` cannot be placed in one. Unknown fields on input are rejected by default; the `http` property `lenient: [name]` lists the parameters that accept and ignore them. Every backend encodes a value by its fields (Language Reference 6.10, D-1130), so the wire form of every `Encodable` type is structural and known at `check`, and OpenAPI generation reads the fields (4.4). Request enums decode through their generated transport type (4.3), so a value from a newer client is a 422 problem, not a crash. Projections from a row to a response use `derive From[Model]` and `to()`; the model itself may be returned directly when the row is the wire shape.

**The v0.3 codec (X-903, X-904).** The wire text is the canonical text of the Language Reference (6.10) with the table's departures and nothing else, so `Map` stays an array of `[key, value]` pairs, `Duration` integer nanoseconds and a `Float` a number. An integer is a JSON number while it lies within the IEEE-safe range (±(2^53 − 1)) and otherwise a string of its canonical text; a decoder accepts only that form, and a string only for a type whose range reaches beyond the safe range, so the schema of an integer type states which forms it can take. `Bytes` are base64url without padding. A variant with a payload is an object whose `kind` names the variant beside its payload fields; a variant without one is its name. Decoding fails as `fromText` does: `codec.unknown_field` for a key the type does not declare, `codec.invalid` for malformed input (a number RFC 8259 does not write among it, such as `01`, `00`, `+1` or `.5`, on every backend; D-1805), a wrong kind, a missing field, an integer in the wrong form or an unknown variant, and a refinement's own failure. Every decoder reads arrays and objects nested at most 128 deep, the bound a token's claims have (X-951): a deeper text, in a body, a response or `fromJson`, is `codec.invalid` on every backend, so its depth never decides how deep a decoder recurses (D-1162). `fortis.codec.json` gives the format to a class through its mixins: `JsonSerialised` provides `toJson()` and `JsonDeserialised` provides `Type.fromJson(input)`. A request body binds the handler's body-bound parameters: each is the body's member of its name, a member no parameter names is `codec.unknown_field`, an absent optional parameter is `null`, and a handler whose one body-bound parameter is a class takes the whole body as that value. A body that does not decode is a 422 problem carrying the failure's code, the request ID and the parameter it concerns, never a value from the request.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-04-08 | Request binding MUST follow the one-place rule of 4.1: a request can supply only the handler's path-, query- and body-bound parameters, never a server-context parameter and never a field of an existing object or row. A body- or query-bound parameter whose name equals the key, a timestamp or a `belongsTo` foreign key of a model the handler writes MUST raise `W-HTTP-002`, since that is where entitlement decisions are usually missed. | Binding corpus; mass-assignment negative tests; lint fixtures. | new |
| PLAT-04-09 | Route conflicts MUST be detected at `check` over the constant route table using parameter types. | Conflict corpus. | new |
| PLAT-04-10 | Wire encodings MUST follow the table in 4.5; every JSON body payload type, header field and media-encoder input MUST be `Encodable` and every JSON request-bound parameter `Decodable`, checked recursively at the aspect; HTML responses and Form parameters MUST follow 4.1 and 4.2; the response enum itself is an envelope and is never encoded. | Codec golden tests; eligibility negatives. | new |

### 4.6 The client

`fortis.http.client` sends HTTP/1.1 requests, over TLS for `https`, and waits for each response (v0.3 R6, X-940). `Client.create(network)` gives a client whose requests go through that `Network`; a running server's `client()` gives one whose paths go to that server over loopback (2.3, X-932). A client is not an authority: like an open `File` it keeps the authority of the `Network` it came from (Language Reference 11.6, X-812), so its requests are `io` through `Network`, and each is a `try` call that blocks the calling thread (`block`), as a request's handler may (X-886).

```fortis
// illustrative
import fortis.host { Network }
import fortis.http.client { Client, Response }

try func latest(network: Network) Order {
  let client = Client.create(network).withTimeout(Duration.seconds(5))
  let r: Response = client.get("https://orders.example/orders/latest") or fail
  return Order.fromJson(r.body) or fail                 // a JSON body goes through the codec (4.5, R7)
}
```

`send(method, target, headers, body)` sends any request; `get` and `delete` send none, and `post`, `put` and `patch` send a JSON body (`Content-Type: application/json`), such as a value's `toJson()`, whose response a program decodes with `Type.fromJson(...)` (4.5). `postForm(target, parts)` (v1.1; X-1408, for review) sends `POST` with a `multipart/form-data` body, as a browser sends a form with files: each part is `FormPart.text(name, value)` or `FormPart.file(name, fileName:, mediaType:, bytes:)`, its name and file name written with `"`, CR and LF as `%22`, `%0D` and `%0A`, and the boundary is `fortis-form-N` for the smallest N whose delimiter appears in no part, so every backend sends the same bytes (`tests/cases/http/multipart_client.json`). A `Response` has its `status`, its `headers` in the order they came (each a `Header` with its `name` and `value`), and its `body` as text, with `header(name)` reading the first header of a name in any case. Hardening is on by default and fails closed (8.3): a call's whole exchange, redirects included, takes at most 30 seconds, a response body at most 8 MiB, and at most 5 redirects are followed; `withTimeout`, `withMaxBody` and `withMaxRedirects` give a client with other limits, and with `withMaxRedirects(0)` a redirect is the response. A certificate is verified for the host against the system's authorities, and `trusting(pem)` gives a client that also trusts the authorities in PEM text. Every failure is one of these codes, carrying the host or the limit and never a header or a body:

| Code | When |
|---|---|
| `http.bad_request` | before anything is sent: a method that is not a token, a target that is not an absolute `http` or `https` URL of visible ASCII without user information (or, on a running server's client, a path starting with `/`), a header whose name is not a token or whose value is not visible ASCII, spaces and tabs, or one the client writes itself (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`) |
| `network.not_allowed` | the host, or a redirect's, is not in the list its `Network` was narrowed to (`allowHosts`, 2.2); nothing is looked up, connected to or sent; or every address its name resolves to is outside the rules (2.2), and nothing is connected to or sent |
| `network.unreachable` | no address for the host, or no connection to any; a test's `Network` reaches loopback only (`localhost`, a name ending in `.localhost`, 127.0.0.0/8, `::1`), so any other host, a redirect's included, without a lookup |
| `http.timeout` | the whole exchange takes longer than the client's timeout, or the request's deadline passes |
| `http.untrusted_certificate` | the server's certificate does not verify for the host |
| `http.tls` | no secure connection can be agreed |
| `http.bad_response` | a response that is not HTTP/1.1 within the limits: a malformed status line, more than 100 header lines or 64 KiB of them, a malformed or conflicting length or chunk, a connection that ends early, is reset or fails its TLS (a record that does not authenticate, an alert), a body read to the end of a TLS connection that ends without the server's `close_notify` (a truncation), or a redirect's `Location` that is not an `http` or `https` reference |
| `http.too_large` | a body longer than the client's limit |
| `http.too_many_redirects` | a redirect past the client's limit |
| `http.insecure_redirect` | an `https` request redirected to `http` |
| `http.bad_body` | a body that is not UTF-8 |
| `http.bad_certificate` | `trusting`'s text holds no certificate, or one that does not parse |

A request is written the same way on every backend: the request line, `Host` (with the port unless it is the scheme's own), the caller's headers in order, `Content-Length` when there is a body or the method is not GET, HEAD or DELETE, and `Connection: close` when the client keeps no idle connection (4.6.1). A redirect (301, 302, 303, 307 or 308 with a `Location`) is resolved against the URL it answers: 303, and 301 or 302 after a POST, continue as GET without a body or `Content-Type`, and a redirect to another origin drops `Authorization`, `Cookie` and `Proxy-Authorization`. Interim 1xx responses are skipped; a HEAD, 204 or 304 response has no body; any other is read by `Content-Length`, chunked, or to the end of the connection, which over TLS ends only with the server's `close_notify`: a TLS connection that ends without it could have been cut short by anyone on the path, so the body is `http.bad_response`, as is any response on a connection that is reset or whose TLS fails (D-3130). A response's header values are read as ISO-8859-1, byte for character. The client is `interpreter/http_client.py` on Python's sockets and `ssl`, and fortis-runtime's `client.rs` on the standard library's sockets and rustls for the VM and native code, each connecting through its language's connect function (`connect.py`, `connect.rs`; 2.2); `tests/cases/http/client.json` and `client_hosts.json` check both against one scripted server, `tests/cases/http/allowed_hosts.json` checks the rule for hosts (2.2) in both languages, `connect.json` and `resolved_hosts.json` the lookup, the racing and the rules for addresses, and `tests/cases/http/client_programs.json` checks that a program prints the same lines on all three backends.

#### 4.6.1 Connections

(v1.1; X-1420, for review; the owner's decision of 9 December.) A connection may serve later requests to the same origin. The VM and native code keep open connections in one pool per process, in fortis-runtime (`pool.rs`); the interpreter writes the same request bytes and reads the response by the same rules, then closes the connection, so it agrees with them in results, not in reuse.

- **Which requests share a connection**: those to the same scheme, host (as the URL writes it, in lower case) and port, from clients with the same trusted authorities (`trusting`), the same `Network` rules (its list, a test's loopback limit, or none) and the same two pool settings. A client is a value: `copy client` and the `with...` methods copy its settings, and the copies share the pool's connections because the pool is the runtime's, not the value's. Two clients made from differently narrowed `Network`s never share a connection.
- **What is written**: a client that keeps connections writes no `Connection` header (HTTP/1.1 keeps the connection by default); one whose idle timeout is zero or less writes `Connection: close`, as v1.0 did for every request.
- **The limits**, each per pool key: `withMaxConnections(count)` (64 unless it says otherwise; `Int<1..1024>`), at most `count` connections open to the origin at once, idle ones included, and a request that finds them all in use waits for one within its deadline (`http.timeout` when it passes); `withIdleTimeout(timeout)` (30 seconds unless it says otherwise), a connection idle for longer is closed and never used, and when the server's response said `Keep-Alive: timeout=N` the connection's own limit is N − 1 seconds if that is lower; zero or less keeps none. At most 256 connections are idle in the whole process; past it, the one idle longest is closed.
- **When a connection goes back to the pool**, all of these hold: the response's status line was `HTTP/1.1`; it had no `Connection: close`; its body was read whole by its `Content-Length` or its last chunk, or it had none (`HEAD`, 204, 304); nothing failed while the request was written or the response read, and the deadline had not passed; and the request did not say `Connection: close`. A body read to the end of the connection, a response over the body limit, a timeout, any failure on the connection, or an HTTP/1.0 answer closes it. A response read whole that the call then refuses (a body that is not UTF-8, `http.bad_body`; a redirect the client will not follow, `http.bad_response`, `http.insecure_redirect` or `http.too_many_redirects`) leaves its connection as clean as any other and gives it back. A redirect's response is read whole and its connection given back before the next hop takes one for its own origin.
- **Health**: before a connection is used again, the pool checks it without blocking; one the server has closed, or on which it has sent bytes no request asked for, is closed and another taken or opened. For TLS the check reads through rustls, so session tickets the server sent after the handshake are healthy and a `close_notify` is a close.
- **One retry, for a connection that went stale.** A server may close an idle connection just as a request is sent on it. A request on a reused connection that fails before any byte of its response arrives is sent once more, on a new connection, within the same deadline, when nothing of the request had been written (any method) or when the method is `GET`, `HEAD`, `OPTIONS`, `PUT` or `DELETE` (RFC 9110's idempotent methods). Otherwise the failure stands: `http.bad_response` for a connection that ended early. A request on a new connection is never retried.
- **TLS**: the configuration (the system's authorities and the client's own) is built once per set of trusted authorities and kept for the process with rustls's session cache, so a new connection to a server it has met resumes its TLS session where the server allows.
- **Native `start`**: a request that waits for a connection waits through the seam that keeps answering the program's own relayed requests (X-924), as a request in flight does.

The pool never sends two requests at once on one connection and holds no response after a call returns. A program sees the same statuses, headers, bodies and failures on every backend for the same servers. Two differences are by design and do not reach a result: how many connections a server sees, and the pool's metric figures (6.6). The one way reuse can reach a result is a server that closes an idle connection just as a request is sent on it: the retry covers idempotent requests, and a `POST` that meets it fails `http.bad_response` where the interpreter, which never reuses, would have sent it; `withIdleTimeout` below the server's own idle limit avoids it. The tracing exporter's own requests (6.6) keep a connection each and write `Connection: close`. `tests/cases/http/pool.json` checks the pool against keep-alive listeners that count the connections they accept, in both languages, each language with its own count of connections.

### 4.7 Mail

`fortis.mail` (v1.1; X-1419, for review) sends email. It is a preview in 1.1.0 (the owner's decision of 10 December):
it may change before Edition 2 (LR 4.8), each change recorded in the stability check's exceptions under X-1419. A
program builds a `Message` and hands it to a `Mailer`, which submits it to the one mail server it was made for over
SMTP (RFC 5321, RFC 6409): with STARTTLS (RFC 3207), with TLS from the first byte (RFC 8314), or in plain text to a
relay that needs neither; it logs in when its settings carry a login. `Mailer.create(network, clock, server)` is made
once in `main` and held in the state, as a `Client` and a `Database` are. A mailer is not an authority: like a client,
it keeps the authority of the `Network` it came from and of the `Clock` that dates its messages (Language Reference
11.6), so `send` is `io` and blocks the calling thread (`block`), as a request's handler and a job may.

```fortis
// illustrative
import fortis.host { Clock, Network, SecretAccess }
import fortis.mail { Address, Mailer, Message, Smtp, SmtpLogin }

try func mailer(network: Network, clock: Clock, secrets: SecretAccess, config: MailConfig) Mailer {
  let outbound = network.allowHosts(List.of(copy config.smtpHost)) or fail
  return Mailer.create(outbound, clock, Smtp(host: copy config.smtpHost, login: SmtpLogin.of(config.smtpUser, config.smtpPassword, secrets))) or fail
}

try func receipt(mailer: Mailer, shop: Address, email: StringView, order: Int) {
  let customer = Address.parse(email) or fail
  mailer.send(Message(sender: copy shop, to: List.of(move customer), subject: "Your order ${order}", text: "Thank you.\n")) or fail
}
```

**Addresses.** `Address.parse(text)` takes `local@domain` in ASCII, at most 254 bytes: the local part a dot-atom of RFC
5322's `atext` (letters, digits and ``!#$%&'*+/=?^_`{|}~-``, dots between, none first, last or doubled), at most 64
bytes; the domain one or more labels of letters, digits and `-` (not first or last), each at most 63 bytes. Anything
else is `mail.bad_address`: a quoted local part, an address literal, a comment, a display name, text that is not
ASCII. The failure carries no payload, since an address is personal data. `withName(name)` gives the address a
display name, which is any text and is checked where the message is sent. Two recipients are the same when their local
parts are equal and their domains are equal without regard to ASCII case.

**A message.** `Message` has `sender` (which writes `From` and the envelope's sender), `to`, `cc`, `bcc` and
`replyTo`, a `subject`, a `text` body that is always sent, an `html` alternative (`Html[Flow]`, the checked fragment of
the `html` binding, Language Reference 16.1), `attachments` (each an `Attachment` with its `name`, `contentType` and
`content` as `Bytes`) and `headers` the program adds (such as `List-Unsubscribe`). Before anything is connected to,
`send` checks the message in this order, and the first fault is `mail.bad_message` with `field` naming it:

1. `recipients`: `to`, `cc` and `bcc` hold 1 to 100 addresses once duplicates are dropped;
2. header text, in the order `subject`, `sender.name`, `replyTo.name`, `to[i].name`, `cc[i].name`, then each
   `attachments[i].name`: no control character (C0, DEL, C1, U+2028, U+2029), so CR and LF never reach a header, and
   at most 998 bytes; a file's name also 1 to 255 bytes, without `/` or `\`;
3. `attachments[i].contentType`: `type/subtype`, both RFC 2045 tokens of at most 127 characters (RFC 6838 4.2), nothing
   after them;
4. `headers[i]`: a field name of visible ASCII without `:`, none of the fifteen the kit writes itself (`Date`, `From`,
   `Sender`, `To`, `Cc`, `Bcc`, `Reply-To`, `Subject`, `Message-ID`, `MIME-Version`, `Content-Type`,
   `Content-Transfer-Encoding`, `Content-Disposition`, `Return-Path`, `Received`, in any case), and a value of visible
   ASCII, spaces and tabs, the whole line at most 998 bytes.

Then the message as written is at most the mailer's limit (10 MiB, or `withMaxSize(bytes)`), and at most the server's
`SIZE` when it announces one, or `mail.too_large` with that `limit`. Nothing can be injected: the kit writes every
header from a typed field, refuses a control character in header text rather than removing it, writes non-ASCII text as
RFC 2047 encoded words, and puts `bcc` into the envelope only; the bodies are encoded, so no line of a body can end the
message or meet a boundary. A program cannot write raw header text, a raw `MAIL FROM` or `RCPT TO`, or the message's
bytes.

**How a message is written**, the same bytes on every backend, with CR LF line ends:

- the headers `Date` (the mailer's clock, UTC: `Thu, 01 Jan 1970 00:00:00 +0000`), `From`, `To` and `Cc` when they
  have addresses, `Reply-To` when given, `Subject`, `Message-ID`, `MIME-Version: 1.0`, the program's headers in order,
  then the content headers. An address is written `Name <local@domain>`, or bare without a name. A display name of
  visible ASCII and spaces without RFC 5322's specials is written as it is, one with specials as a quoted string, and
  any other, or one with a word too long for a line, as RFC 2047 encoded words (`=?UTF-8?B?...?=`, each at most 75
  characters and whole characters); a subject likewise, without the quoted string. A header line is folded before a
  list item or a word that would take it past 78 characters, so no line is ever longer than 998: a fold goes only at a
  single space between two words, and a piece too long for a line of its own, a run of spaces included, is written as
  encoded words;
- the message ID: `<` 32 hexadecimal digits `@` the sender's domain `>`, 128 random bits for a server's mailer, and
  for an outbox's mailer its count from 1 (`00000000000000000000000000000001`);
- the text as `text/plain; charset=utf-8` in quoted-printable (RFC 2045 6.7, lines of at most 76 characters; CR LF, a
  lone CR and a lone LF each end a line). With `html`, a `multipart/alternative` of the text and `text/html;
  charset=utf-8`, quoted-printable, whose content is `<!DOCTYPE html><html><head><meta charset="utf-8"><title>`, the
  subject escaped as the binding escapes text, `</title></head><body>`, the fragment and `</body></html>`. With
  attachments, a `multipart/mixed` of that body and one part per file: `Content-Type: type/subtype; name="..."` and
  `Content-Disposition: attachment; filename="..."` (RFC 2231's `filename*=utf-8''...` for a name that is not visible
  ASCII and spaces), base64 in lines of 76 characters;
- the boundaries `=_fortis_1` for the outer part and `=_fortis_2` for an inner one: `=_` cannot occur in
  quoted-printable or base64, so a boundary never meets the content. Each delimiter after a part starts with a CR LF of
  its own (RFC 2046 5.1.1), so a part's last line keeps its line end.

A link in the HTML part must be absolute to work in a mail reader; the binding admits a relative one. Forms, styles and
scripts are not in `Html[Flow]`.

**Settings.** `Smtp` names the server: `host`, `port` (587 unless given), `security` (`SmtpSecurity.StartTls` unless
given, `Tls`, or `Plain`), `login` and the `hello` name (`localhost` unless given). `Mailer.create` looks nothing up
and fails `mail.bad_settings`, naming the field, for a host that is no host, a `hello` that is neither a domain name
(labels of at most 63 bytes) nor an address literal (an IPv6 one without a zone), a login with `Plain`: a password
never crosses an unencrypted connection, and a user or password holding NUL, which `AUTH PLAIN` uses to separate them.
A mailer allows each message's whole session 60 seconds (`withTimeout`), and `trusting(pem)` gives one that also
trusts the authorities in PEM text (`mail.bad_settings` with `field` `certificates` otherwise). `Plain` may reach any
host its `Network` reaches, such as a relay beside the service; to let a service reach its mail server and nothing
else, `network.allowHosts(List.of(host))` (2.2).

**The login's password.** `SmtpLogin.of(user, password, access)` takes the `Secret[String]` and `SecretAccess`, and
writes the `secret.reveal` audit record for that call's file and line, once, as `reveal` does (8.1). The kit then sends
the password to the server named beside it, inside TLS, and nowhere else; the program never holds it as text. Without
`SecretAccess`, code that holds a `Secret` cannot send it to a server of its own choosing.

**Its failures.** The kit declares its kinds in its own module, each named by its code's last segment; a program names
them through the module (`mail.Rejected`) or imports them:

| Kind | Code | Payload | When |
|---|---|---|---|
| `BadAddress` | `mail.bad_address` | none | `Address.parse`'s text is no address |
| `BadMessage` | `mail.bad_message` | `field` | the message fails its checks; nothing is sent |
| `BadSettings` | `mail.bad_settings` | `field` | `Mailer.create` or `trusting` was given what cannot be used |
| `TooLarge` | `mail.too_large` | `limit` | the message as written is longer than the mailer's limit or the server's |
| `Rejected` | `mail.rejected` | `stage`, `reply`, `status` | the server refused for good (5xx) at `greeting`, `hello`, `sender`, `recipient` or `data` |
| `Deferred` | `mail.deferred` | `stage`, `reply`, `status` | the server refused for now (4xx); the same message may be accepted later |
| `LoginFailed` | `mail.login_failed` | `reply` | the login was refused, or the server offers neither `PLAIN` nor `LOGIN` (`reply` 0) |
| `Insecure` | `mail.insecure` | none | no secure connection could be agreed, or the server does not offer STARTTLS |
| `UntrustedCertificate` | `mail.untrusted_certificate` | none | the server's certificate does not verify for its host |
| `Timeout` | `mail.timeout` | none | the session took longer than the mailer's timeout or the remaining deadline |
| `BadReply` | `mail.bad_reply` | none | the server answered with what is not an SMTP reply |

Connecting fails as the client's does (4.6): `network.not_allowed` before any lookup, `network.unreachable` when no
connection can be made (a test's `Network` reaches loopback only). `stage` is one of five fixed words and `status` an
enhanced status code (RFC 3463) or empty: no failure, record, metric or span holds the server's text, an address, a
subject or a body. A job that sends mail retries every failure; one that should not spend its attempts on `Rejected`,
`BadAddress` and `BadMessage`, which fail the same way every time, matches them and returns.

**Submitting.** One `send` is one SMTP session, within the mailer's timeout and, inside a request or a job's run,
its remaining deadline (`mail.timeout` when it passes):

1. Connecting is the client's (4.6): the host is checked against the `Network`'s rules before any lookup, then looked
   up and connected to. With `Tls`, the TLS handshake follows at once: TLS 1.2 or 1.3, the certificate verified for the
   host against the system's authorities and the mailer's own, on Python's `ssl` and on rustls with ring as the client
   verifies one (8.3). A host written with a final dot (`mail.example.com.`) is looked up as written, and TLS sends
   and checks the name without the dot, on every backend, as PostgreSQL's TLS does too (D-3134). A certificate that
   does not verify is `mail.untrusted_certificate`; any other failure to agree a secure connection is `mail.insecure`.
2. A reply is one or more lines `NNN-text` ending with `NNN text`, each ending CR LF and at most 512 bytes, at most 100
   lines, every line with the same code; anything else, a connection that ends before the reply does included, is
   `mail.bad_reply`. The server's text is never kept: only the code and the enhanced status.
3. The greeting is `220`; then `EHLO` with the mailer's `hello`. A `5xx` is `mail.rejected` and a `4xx` `mail.deferred`,
   with `stage` `greeting` or `hello`. A keyword the `EHLO` reply lists twice keeps its first line's parameters, except
   `AUTH`, whose mechanisms are every `AUTH` line's.
4. With `StartTls`, the `EHLO` reply must list `STARTTLS`, or the session ends with `QUIT` and `mail.insecure` before
   anything else is sent; then `STARTTLS`, whose reply must be `220` (else `QUIT` and `mail.insecure`) and must be all
   the server sent before
   the handshake (else `mail.bad_reply`: bytes sent early would be read as if they came inside TLS, the injection of
   CVE-2011-0411), the handshake, and `EHLO` again, whose reply alone is believed (RFC 3207 4.2).
5. A login only ever goes over TLS: `AUTH PLAIN` (RFC 4616) when the server lists `PLAIN`, else `AUTH LOGIN` when it
   lists `LOGIN`. Neither is `mail.login_failed` with `reply` 0, and a refusal is `mail.login_failed` with its code.
6. `MAIL FROM:<sender>`, with `SIZE=n` when the server announced `SIZE`, then `RCPT TO:<...>` for each recipient in
   order. All or nothing: the first recipient the server refuses ends the transaction with `RSET`, nothing is sent,
   and the failure has `stage` `recipient`; a refused sender has `stage` `sender`. So a retry never sends twice to a
   recipient the server accepted the first time.
7. `DATA`, `354`, the message with every line that starts with `.` given one more (RFC 5321 4.5.2), then `.`; `250` is
   success, and a refusal has `stage` `data`.
8. `QUIT` after success and after every refusal, its reply waited for at most one second; each `send` opens its own
   session.

Pipelining, `8BITMIME` and `SMTPUTF8` are not used: every message is 7-bit by construction. The session is
`interpreter/smtp.py` and fortis-runtime's `smtp.rs`; `tests/cases/mail/smtp.json` runs every rule above in both
languages against one scripted server (`tests/python/mail_kit/scripted_smtp.py`, with the HTTP client's test
certificates), the commands byte for byte and each failure with its payload, and `tests/cases/mail/smtp_programs.json`
checks that a program prints the same lines on all three backends.

**What a mailer emits.** One histogram, `mail_send_duration_seconds{server_address, outcome}` (6.6), with the client's
buckets: `server_address` is the mailer's host (`outbox` for an outbox's mailer), the first 64 distinct values and
then `other`, and `outcome` is `sent`, `rejected`, `deferred` or `failed` (every other failure of a session). A
message that fails its checks is not counted: nothing was sent. With tracing on, each `send` of a server's mailer is
one `CLIENT` span, `mail send`, with `server.address`, `server.port`, `fortis.mail.recipients` (the count) and
`fortis.mail.message_id`; a failure sets its status to `ERROR` and `error.type` to its code; inside a request or a job
run, the span is that activation's child. An outbox's mailer connects to nothing and exports no span.
`conformance/tools/otlp_check.py`'s `mail` mode holds the three backends to the same spans. A mailer writes no record
of its own: a failure reaches a record where it is handled. No address, subject or body, and none of the server's
text, is ever written to a record, a metric or a span.

**The outbox.** `Outbox.create()` makes an empty outbox, held by the host; `outbox.mailer(clock)` a mailer that checks
and writes each message exactly as a server's mailer does, then keeps it instead of connecting; `outbox.sent()` the
messages kept, in order, each a `Sent` with the envelope's `sender` and `recipients`, the `subject`, the `text`, the
HTML document as written, the files' names and the whole message as `data`. A message that fails its checks fails the
same way and is not kept. Writing is one rule, the test's clock starts at the epoch (Language Reference 14) and an
outbox counts its message IDs, so a test's `data` is the same bytes on the interpreter, the VM and native code. The
kit is `interpreter/mail.py`, and fortis-runtime's `mail.rs` for the VM and native code; `tests/cases/mail/address.json`
and `write.json` hold both to the same answers and bytes, and `conformance/packages/exec.mail` prints the same messages
on all three backends.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-04-12 | A mailer MUST write every header from typed fields and refuse control characters in header text; MUST verify the server's certificate and never send a login outside TLS; and MUST send nothing to any recipient when the server refuses one. | `tests/cases/mail/write.json` and `smtp.json` in both languages; `exec.mail` on three backends. | new (X-1419) |

## 5. Data kit

The data kit gives an application typed access to PostgreSQL and SQLite, migrations, transactions, background jobs, schedules, caches and mail. An application imports it to declare models whose storage, queries and migrations are checked offline against a schema manifest, with every query an explicit, visible effect.

### 5.1 Models and queries

A `model` head declares a table-backed class (X-967). In v0.3.1 it elaborates to an ordinary exported class with the columns as exported fields, generated column-only `Equatable` and `Codec` implementations, a typed query builder and the members below. Returning a model from an endpoint exposes exactly its columns, so adding a column is a wire change wherever that happens. The head takes `table:`, exactly one `key` field, column fields with optional constant defaults, and ordinary methods. It has no private field, `cleanup` or `trivial` form. The core grammar defines the body (Language Reference 16; X-970); the kit validates it and elaborates it before ordinary checking. The validator uses `E-DATA-001` for an invalid table declaration, `E-DATA-002` for an invalid key, `E-DATA-003` for an unsupported column type, `E-DATA-004` for an invalid constant default, `E-DATA-005` for a storage-name or generated-member collision (canonical codec operations use `E-MIX-001`, Language Reference 6.10), and `E-DATA-006` for invalid `where` arguments, carrying `model`, `entry` and `candidates` fields (X-973). This retires the interim refusal of X-970. Private fields, `cleanup`, `trivial`, a key default and a raw-string table entry remain excluded by the grammar and are syntax refusals before validation (X-973).

```fortis
// illustrative
export model Customer {
  table: "customers"
  key id: CustomerId
  name: String<scalars: 1..120>
  tier: CustomerTier = CustomerTier.Standard
}
```

`table:` names the table with an ordinary, unescaped double-quoted string literal, without interpolation or a raw-string form (X-973). `key` marks the single primary key; an integer newtype key is generated by the database and is not an argument of `create`, while any other key is. A key has no default (X-970). It cannot be assigned, compound-assigned, lent through `editable` or moved out after construction (`E-DATA-007`, class `Data`, with `model`, `entry` and `candidates`; X-992, integrator decision for the owner's review). Constructing a value with any valid key remains legal. Field mutation is checked through every optional, loan and newtype representation layer with known type arguments substituted; an abstract or unresolved field receiver cannot prove writability and is also `E-DATA-007` (Language Reference 6.10, 16; D-1214). A table name is an ASCII letter or underscore followed by ASCII letters, digits or underscores, excluding the case-insensitive prefix `sqlite_`. Column names insert an underscore before every ASCII uppercase letter after the first character and lowercase ASCII letters; they must be unique ignoring ASCII case after this conversion (X-973). A key is non-optional. Every SQL identifier is double-quoted. Query-building members are `pure`. Every executing member is synchronous `try` with the `block` effect, generic over `C implements Connection`: reads take `conn: C`, writes take `conn: editable C`. Both `Db` and `Tx` explicitly implement the nominal `Connection` marker, and the loan keeps a linear `Tx` with its caller for `commit` (Language Reference 6.12). `Connection` requires `Authority`, but satisfying `Authority` does not imply membership: `Database`, `Console`, `Int` and a generic parameter bounded only by `Authority` are rejected at a connection argument (`E-TYP-090`; X-986). This rule identifies the standard declaration, not an unrelated interface with the same spelling. The table writes `db` for brevity; `tx` is accepted in every connection position (X-967).

| Member | Meaning |
|---|---|
| `Customer.find(db, id)` → `Customer?` | by primary key |
| `Customer.where(field: value, …)` → `CustomerQuery` | equality predicates on non-optional columns, by named field |
| `.limit(n)` | takes `Int<0..>`; zero produces no rows and a count of zero |
| `.all(db)`, `.first(db)`, `.count(db)` | execution; owned rows in key order, the first optional row, or the count |
| `Customer.create(editable db, name: …, …)` → `Customer` | insert; takes every column except a generated key; a column default is the argument's default |
| `customer.save(editable db)` | writes every non-key column at the fixed key; succeeds only when exactly one row changes, otherwise fails with `Conflict(message: "no row with this key")` (X-992) |
| `move customer.delete(editable db)` | deletes the row at the fixed key; requires exactly one affected row, otherwise fails with `Conflict(message: "no row with this key")`; consumes the value on success and failure (X-992) |
| `Customer.createTable(editable db)` | creates a missing table for development and test; never alters one; an existing table with different columns fails, naming the column (X-966) |

A value that was never stored, or whose row another connection deleted, fails `save` and `delete` with the same conflict. A model with only a key uses a no-op update of that key to check that exactly one row exists (X-992).

A `where` call names each non-optional column at most once; positional arguments, unknown names, repeated names
and optional columns are `E-DATA-006`. The checkers generate a query class and fixed statements for each column
combination used in the module, ordered by the columns' declaration order, regardless of call argument order
(X-974). Its values and the limit are bound parameters. An unbounded builder uses an internal negative limit;
source `limit` accepts only non-negative values. `first` returns at most one row within that limit; `count`
counts the rows within it. All row-producing statements order by the primary key.

The generated model has `Codec` and `Equatable` over its columns alone. A payload-free enum column is encoded
and decoded as the canonical variant string even when its declaration derives no codec (X-983). The special
permission is confined to the generated operations; the enum's own methods and interfaces are unchanged.
Equality compares the canonical scalar text of each column, with `null` for an absent optional, in declaration
order (X-984). This defines equality for models containing `Float` without adding `Equatable` to `Float`.
Generated internal names avoid source declarations and columns; generated privileges cannot be gained by naming
a declaration after a helper or by placing a private-intrinsic call in an ordinary model method (X-985).

Property access never runs SQL, there is no global connection and no lazy loading. The runtime first validates the statement's hinted primitive representations, including required nulls and storage-class mismatches, and names a bad column (X-976). Returned rows then decode through the model's generated `Codec`, with per-column refinement, enum and nominal checks; an invalid column fails the reading call with `BadRow`, naming it. The kit declares `Busy` (`data.busy`), `Conflict` (`data.conflict`, a unique, primary-key or foreign-key violation, or a save/delete whose key has no row), `BadRow` (`data.bad_row`, with `column: String` and `message: String` payload fields) and `Unavailable` (`data.unavailable`); `Busy`, `Conflict` and `Unavailable` have a `message: String` payload (X-969, X-971, X-977 revised). A handler maps these errors in `failures:`. Every executing call takes a connection authority, so its caller names authority in its signature (Language Reference 11.6); a `PublicApi` endpoint may run it.

The checkers elaborate the head into ordinary declarations over the kit's trusted intrinsics (X-969). `Sqlite.open(files: FileSystem, path: StringView)` returns `Database`, and `Postgres.open(network: Network, url: Secret[String], poolSize: Int<1..64> = 10, certificates: String? = null)` returns one on PostgreSQL (5.2, *PostgreSQL*; X-1407); `Database.connect(self)` returns `Db`; `Database.reachable(self)` returns `Bool` (false on failure); `Db.transaction(self)` begins a `Tx`; `Tx.commit(owned self)` and `Tx.rollback(owned self)` return `Void`. Open, connect, begin and commit are fallible; rollback and `abandon` preserve a primary failure and report a cleanup failure (5.4). All wait on the database and have `io`, `block` and `alloc`: connection and statement preparation/execution, including readiness probes, commit, rollback and abandonment, can allocate, as can failure and cleanup reporting (D-1212). The private `execute` and `query` operations below have the same effects. The private free functions `execute[C](conn: editable C, sqlite: StringView, postgres: StringView, params: ListView[String]) Int` and `query[C](conn: C, sqlite: StringView, postgres: StringView, params: ListView[String]) List[String]`, both `try` with `C implements Connection`, are the statement boundary (X-971). Each member has one fixed statement per engine, and the connection's engine chooses the one that runs (X-1407). `execute` returns the affected-row count; an insert that needs a generated key uses `query` with `RETURNING`. Each query result is the canonical JSON text of one row object, with model field names as keys. Parameters are canonical JSON value texts bound in order, never inserted into SQL text. Every generated statement starts with a `/*fortis.data {"params":[...],"columns":[...]}*/` header of positional hints (`Int`, `Float`, `Bool`, `String`, each optionally followed by `?`; sized integers erase to `Int` and enums to `String`), as X-976 requires. Select projections alias storage column names to model field names. The statements are fixed at check time; the shared table `tests/cases/data/statements.json` fixes their byte spelling on both engines (X-974, X-1407). Their backend names are `fortis.data.execute` and `fortis.data.query` on all three backends (X-978). These intrinsics are private to the kit, for model elaboration, so there is no raw SQL application path in v0.3.1.

Relations and `W-DATA-001`, typed descriptors with `filter`, `orderBy`, `offset` and `paginate`, optional-column predicates, timestamps, soft deletion, scopes and dirty tracking move to v1.3; `sqlite` blocks and raw blocks arrive in v1.1 (below; X-993, revising X-967). `save` therefore writes every non-key column: concurrent saves of different columns can lose an update unless grouped in a transaction. Per-query metrics move to v0.5 and the generated-class view in `fortis explain` to v0.9.

Since v1.1, a `sqlite` block (Language Reference 16.3) is a statement checked against the models; its value is run by
these members of `fortis.data`, each `try` with `block`, generic over `C implements Connection` (X-993; X-1406, for
review):

| Member | Meaning |
|---|---|
| `Query[R].all(conn: C)` → `List[R]` | every row, in the statement's order |
| `Query[R].first(conn: C)` → `R?` | the first row, or `null` |
| `Change.run(conn: editable C)` → `Int<0..>` | the number of rows the statement changed |
| `ChangeReturning[R].all(conn: editable C)`, `.first(conn: editable C)` | the rows `RETURNING` gives |
| `RawQuery[R].all(conn: editable C, sql: RawSql)`, `.first(conn: editable C, sql: RawSql)` | the rows, decoded by label |
| `RawChange.run(conn: editable C, sql: RawSql)` → `Int<0..>` | the number of rows changed |

Each value holds the statement, its parameters' canonical texts and, for rows, the decoder of one row; only a
block's generated code may make one, and building it is pure. The statement is the block's text with each hole
replaced by `?`, after the header of the model statements (`params`, `columns`) with these keys added: `dialect`
(`sqlite`; a statement for another dialect fails `Unavailable` with `statement for PostgreSQL on a SQLite database`),
`fields` (each result label's field: the runtime keys each row by field, and a label with no field fails `BadRow`
naming it), `scalar` (each row is its one column's value), and, for a raw block, `raw` and `hints` (each field's
type hint, since a raw block's labels are known only when it runs). A row that does not decode fails `BadRow`. A raw statement runs under the migration authorizer of 5.3: no transaction control,
`ATTACH`, pragma, or change to the kit's own tables, each refused with `Unavailable`. The values are immutable; one
built once may run many times.

### 5.2 Type differences

SQLite `STRICT` tables and, since v1.1, PostgreSQL tables support the following columns (X-967, X-1407). `Decimal`, `Timestamp`, `Duration` and `Bytes` columns move to v1.3 (X-993).

| Fortis type | SQLite | PostgreSQL | Notes |
|---|---|---|---|
| `Int`, `Int64`, `UInt32`, `UInt64` | `INTEGER` | `bigint` | `UInt64` above `Int64.max` is rejected on both. |
| `Int32`, `UInt16` | `INTEGER` | `integer` | |
| `Int16`, `Int8`, `UInt8` | `INTEGER` | `smallint` | |
| `Float` | `REAL` | `double precision` | NaN is rejected on write; negative zero is written as zero on both. |
| `Bool` | `INTEGER` | `boolean` | Only 0 and 1 on SQLite. |
| `String` | `TEXT` | `text COLLATE "C"` | UTF-8 enforced on read; PostgreSQL text holds no U+0000, so such a value fails the write with `BadRow`. |
| `fortis.security.PasswordHash` | `TEXT` | `text COLLATE "C"` | The PHC string, available only to generated model storage operations (v0.4 R8, X-993). |
| refinement or nominal `type` of a supported type | underlying representation | its base type's | The model's codec checks the refinement and restores nominal identity on read; the column type follows the base type, never the refinement. |
| closed `enum` without payload | `TEXT` with check constraint | `text COLLATE "C"` with the same check | Canonical variant names; an unknown stored value fails row decoding. The model codec needs no codec derivation on the enum itself (X-983). |
| `T?` for a supported type | nullable column | nullable column | `null` maps to SQL NULL. |

`COLLATE "C"` compares and orders model text by its UTF-8 bytes on PostgreSQL, which is code-point order and what
SQLite does, so `where`, unique keys and key order agree on both engines whatever the server's default collation; a
`String` key's ordering also names it. A generated integer key is a PostgreSQL identity column. PostgreSQL truncates a
name longer than 63 bytes, so a model whose table, column or field name is longer gets an empty PostgreSQL statement
for every member, which the runtime refuses on PostgreSQL alone, before sending anything, with `Unavailable` and
`name longer than PostgreSQL's 63 bytes`; the model checks and works on SQLite as before (X-1407, P-D5).

`PasswordHash` is recognised by its declaration in `fortis.security`, including through an imported alias, never by spelling alone. Neither it nor a containing value has a public `Codec`; a model containing it cannot be a JSON response body. It is not `Displayable`, so printing, interpolation and a structural display derivation are refused. The generated storage codec writes and reads its PHC string without exposing that codec to authored code, including the model's own methods (LR 6.10). All public generated model operations in 5.1 remain available from any module, with the same connection and ownership requirements as for other models (D-1235).

A scalar refinement resolves its base by imported identity, including a qualified or aliased prelude import.
Its bounds are checked against that scalar's domain; an imported nominal type keeps its distinct identity
and is not a prelude scalar alias (D-1207).

A data-kit operation after the request's deadline fails `data.busy`; an operation in progress is interrupted and any uncommitted transaction rolls back (X-1041).

SQLite uses WAL mode and a busy timeout of five seconds; a database still busy at the deadline fails the call with `Busy` (X-969). Each `Db` holds its own connection for its activation. `Database` is a `Shareable` authority minted from `FileSystem`; `Db` and `Tx` are non-copyable authorities and are not `Shareable` (X-964, X-970). While a `Tx` is live, a query through its originating `Db` fails with `Busy`, rather than joining the transaction. The interpreter and Rust runtime bind and decode the same values, including hostile strings, as data.

`Sqlite.open` resolves its path through the supplied `FileSystem`, with the same confinement as file operations. The path names a file and the database must support WAL. An absolute path, a parent escape or a symlink escape fails with the resolver's `fs.outside_root`, carrying the original `path: String`; an empty path, NUL or `:memory:` fails with `path.invalid`, carrying the original `text: String`, as the filesystem path parser does (X-977 revised). A `Tx` keeps its connection alive even after the originating `Db` owner leaves scope.

Every file connection refuses a non-regular file (X-990). Every backend reaches the database file as `FileSystem`'s
opens reach one (10.1), through no link, and holds it while SQLite opens it; only `Sqlite.open` makes it, there,
exclusively, so SQLite itself always opens an existing file and a link raced into the path cannot make the database
file outside the root (D-2106, X-1325). Before any statement the path must still reach the held file through no
link; the Rust runtime also asks SQLite (`SQLITE_FCNTL_HAS_MOVED`) whether its file is the one the path names, with
the walk checked on both sides, and opens with `SQLITE_OPEN_NOFOLLOW`. SQLite opens its side files (`-journal`,
`-wal`, `-shm`) by path, and a link put in for SQLite's own open alone and removed before those checks is not seen
(D-2107). The interpreter uses Python's standard `sqlite3` module with a quoted `mode=rw`
URI and checks `PRAGMA database_list` once when opening the connection, before database setup: the main file must be
the expected canonical path, still reaching the held file (X-991 revised, D-1217, D-2106). A mismatch closes the
connection.
An established connection stays bound to the file it opened: renaming that file or replacing its pathname
does not retarget or invalidate the connection. Every subsequent `connect` validates the path anew.
Initial creation uses exclusive, no-follow file creation relative to no-follow directory handles, so even
a symlink raced into the first open cannot create a file outside the supplied authority. On Windows, which has no such
handles, the interpreter creates the file exclusively and as itself at the end of the held walk that `FileSystem`
uses there (10.1; D-1791, X-1233). SQLite itself
always opens an existing file in the interpreter.
`Sqlite.open` alone may create the file; later `connect` calls open an existing file, and `reachable` is false
if it has disappeared or been replaced by a symlink. These refusals use `Unavailable` with message
`unable to open database file`: the retained Database authority's declared operations do not introduce a
new filesystem error. The initial path resolver still reports `fs.outside_root` for an escape it detects.

Declaring an implementation of `Connection` does not supply a SQLite handle. An executing call on a connection without a backend adapter fails with `Unavailable`, with message `connection has no database adapter`, on every backend (X-979).

A database that cannot be opened, read or written fails with `Unavailable` (`data.unavailable`, payload `message: String`). This includes SQLite CANTOPEN, NOTADB, IOERR, FULL, READONLY, PERM, CORRUPT and NOMEM, refusal of WAL, and any other engine failure except busy, a key conflict or a value that does not fit its column. `Conflict` covers unique, primary-key and foreign-key violations. `BadRow` is for rows and columns only: a stored value that does not decode, a rejected column value (including NaN, an out-of-range integer, NOT NULL or CHECK), or a `createTable` column mismatch. Its `column` is supplied explicitly when known and is empty otherwise; no message text is parsed to invent one (X-977 revised).

Error payloads are identical on all three backends (X-988). Engine errors use fixed messages selected by
SQLite's extended result code for constraints and primary result code otherwise, never a wrapper's display
text or a resolved path. Unknown engine and host errors use `database unavailable`; allocation failure uses
`out of memory`. Invalid bound representations use `invalid TYPE value` (or `invalid scalar value` without a
hint), except Int64 overflow and NaN, which name those cases. Invalid stored representations use
`invalid SQLite storage value for TYPE`, with an empty TYPE when there is no hint. The complete messages are
pinned in `tests/cases/data/values.json`; schema mismatches retain their fixed messages and known column.

Every connection disables trusted schema and enables SQLite's defensive mode before reading the database
(X-989). `trusted_schema=OFF` refuses schema expressions that call functions or virtual tables SQLite has not
marked innocuous. `SQLITE_DBCONFIG_DEFENSIVE` disables SQL features that can deliberately corrupt a database,
including writable schema, journal mode OFF and direct writes to shadow tables. `cell_size_check=ON`
checks b-tree cell sizes when pages are read. The length and trigger-depth limits are explicitly SQLite's
standard 1,000,000,000 bytes and 1,000 levels on every connection. No smaller length limit is imposed:
model String columns have no language-level length bound, so a lower cap would reject otherwise valid values.
No smaller trigger limit is imposed on externally authored databases. These are engine limits, not a service's
resource budget; application refinements can bound stored strings. These settings also apply to
the temporary connection used to compare schemas; `createTable` still never alters an existing table.

Rows return as canonical text for the model's codec to validate. The runtime's fixed SQL carries primitive type hints for
parameters and result columns, so a Float's canonical `"NaN"` is refused while a String with that text remains
ordinary data; nominal and refinement checks remain in the generated codec (X-976). SQLite REAL storage
normalises negative zero to positive zero; it preserves the numerical value, not the zero's sign bit (X-976). An interpreter host needs
SQLite 3.37 or later through Python 3.12 or later's standard `sqlite3` module (X-991 revised). Python's
`setconfig` enables defensive mode and `setlimit` sets the limits; earlier Python versions are below the
repository's supported floor. An older SQLite fails with `Unavailable`. An unavailable database or invalid stored value fails the operation rather than crashing it.

#### PostgreSQL (v1.1)

`Postgres.open(network, url:, poolSize:, certificates:)` in `fortis.data.postgres` opens a PostgreSQL database
through a `Network` authority (X-1407; LR 11.6). It gives the one `Database` class of the kit: models, generated
members, transactions, migrations, sessions, readiness, request deadlines, traces and metrics work as on SQLite, and
the engine is a run-time property of the `Database`, so a program may test on SQLite and run on PostgreSQL.

- **The URL** is a `Secret[String]`: `postgres://` or `postgresql://`, `user[:password]@`, a host (a name, an IPv4
  address or a bracketed IPv6 address), an optional `:port` (5432), an optional `/database` (the user's name) and an
  optional `sslmode=verify-full` (the default) or `sslmode=disable`. User, password and database are
  percent-decoded. Several hosts, a socket directory, any other parameter, any other `sslmode` and an absent user
  fail `Unavailable` with a fixed message that names a parameter's key at most, never a value; no `PG*` variable or
  ambient user is read. No part of the URL reaches a failure, a log, a trace or a display. The table is
  `tests/cases/data/postgres_url.json`.
- **The host** is checked against the `Network` before anything is looked up: outside an `allowHosts` list it fails
  `network.not_allowed` naming the host, and a test's `Network` reaches loopback alone (`network.unreachable`), as
  for the HTTP client (2.2, 4.6). The server is looked up and connected to through the HTTP client's connect function
  (2.2; X-1420, for review): once per connection, a narrowed `Network`'s rules on the addresses (a listed name never
  reaches a link-local or metadata address, and keeps the scopes of its first answer; `network.not_allowed` when none
  is left), and the addresses raced. The cancel request at a deadline uses the same `Network`, and goes to the address
  the connection was made to.
- **TLS** with `verify-full`: the client sends `SSLRequest`, a server that declines fails `Unavailable` (`the server
  does not offer TLS`), and the handshake (TLS 1.2 or 1.3) verifies the chain against the system's authorities, or
  the PEM text `certificates:` gives instead, and the host name. `disable` sends nothing encrypted.
- **Authentication**: SCRAM-SHA-256, a cleartext password only over TLS, and `trust`. MD5, SCRAM with channel
  binding required, Kerberos, GSSAPI, SSPI and any other method fail `Unavailable` with a fixed message naming it.
  Each message is taken only where the protocol puts it: one method request, first; SCRAM's continue, then its final,
  whose server proof must verify; then `AuthenticationOk`, and only after it `ParameterStatus`, `BackendKeyData` and
  `ReadyForQuery`. Anything else, out of order or repeated, fails `Unavailable` (`invalid PostgreSQL message`), and an
  `AuthenticationOk` before the server's proof fails `the server failed SCRAM authentication` (deep review P0-2). A
  server first must name from 4,096 (RFC 7677's least) to 600,000 iterations, so the key's derivation stays well
  within the connect timeout, which is checked around it; any other count fails `the server failed SCRAM
  authentication`.
  PostgreSQL 14 or later is needed. The session sets `client_encoding=UTF8`, `application_name=fortis`,
  `DateStyle=ISO`, `TimeZone=UTC`, `extra_float_digits=3` and `lock_timeout = '5s'`; notices are discarded.
- **The pool**: `Postgres.open` connects once before it returns, so a wrong URL, password or server fails at startup,
  and that connection stays in the pool. A `Database` keeps at most `poolSize` connections; `connect()` takes an
  idle one, opens one below the cap, or waits five seconds for one and then fails `Busy` (`no free connection`). A
  `Db` that leaves scope gives its connection back when it is idle and healthy, and closes it otherwise; one idle for
  10 seconds is checked with a round trip before it is handed out, one idle for 60 seconds is closed, and destroying
  the `Database` closes its idle connections. SQLite keeps no pool.
- **Timeouts**: a new connection (TCP, TLS and authentication) has 10 seconds, then `Unavailable`; a lock held
  elsewhere fails `Busy` after `lock_timeout`; at a request's deadline the client sends PostgreSQL's cancel request,
  waits up to a second for the server, and otherwise closes the connection; the server rolls back an uncommitted
  transaction either way. A statement with no deadline has no limit. `reachable()` answers within five seconds.
- **Failures** are selected by SQLSTATE with fixed messages; no server message text is passed on:

| SQLSTATE | Error | Message |
|---|---|---|
| `23505` unique violation, `23P01` exclusion | `Conflict` | `UNIQUE constraint failed` |
| `23503` foreign key violation | `Conflict` | `FOREIGN KEY constraint failed` |
| `23502` not null violation | `BadRow` | `NOT NULL constraint failed` |
| `23514` check violation | `BadRow` | `CHECK constraint failed` |
| the rest of class `22` | `BadRow` | `value does not fit its column` |
| `40001`, `40P01`, `55P03`, `57014`, `53300` | `Busy` | `database is busy` |
| any other | `Unavailable` | `database unavailable` |

  The messages reuse SQLite's spellings where the meaning is the same, so a duplicate primary key reads `UNIQUE
  constraint failed` on PostgreSQL where SQLite says `PRIMARY KEY constraint failed`. `BadRow.column` is empty for an
  engine refusal on both engines. A bound `String` holding U+0000 fails before it is sent (`invalid String value for
  PostgreSQL`); a stored value decodes by SQLite's rules, with `invalid PostgreSQL storage value for TYPE`. A statement
  binds at most 65,535 parameters, which the protocol counts in 16 bits, and each message it is sent in is at most
  PostgreSQL's limit, 1 GiB less 2 bytes; past either it fails `Unavailable` before anything is sent (`a PostgreSQL
  statement binds at most 65535 parameters`, `statement too large for PostgreSQL`), never cut short. The tables
  are `tests/cases/data/postgres_errors.json` and `postgres_values.json`.

`createTable` on PostgreSQL runs `CREATE TABLE IF NOT EXISTS` and compares the existing table with the model's by
asking PostgreSQL to describe both: the expected table is made as a temporary table from the same statement inside a
transaction (or a savepoint) that rolls back, and the two are compared column by column (type, nullability, default,
identity, collation) and by their constraints, so PostgreSQL's rewriting of expressions cannot make equal tables
differ. A difference fails `BadRow` naming the column; it never alters a table. The session store's table and
statements have PostgreSQL spellings (8.2).

The interpreter's client (`interpreter/postgres.py`, on Python's standard library alone) and fortis-runtime's
(`data/postgres.rs`, on the vendored rustls and ring) play one transcript table against one scripted server
(`tests/cases/data/postgres_wire.json`), byte for byte. The gate's `postgres` step runs the `pg_` programs on all three
backends against a server: `FORTIS_POSTGRES_URL` when set (its user needs `CREATEDB`; each run works in databases of
its own and drops them), otherwise a container of its own from the image `postgres:17-alpine` on a loopback port the
system picks, otherwise it is skipped, and the release record refuses a Linux x86-64 gate that skipped it (P-D17).

### 5.3 Migrations

Since v0.3.1, the explicit development and test call `Model.createTable(editable conn)` creates or checks a model table (X-966).
Its fixed `CREATE TABLE IF NOT EXISTS ... STRICT` statement includes the column types, nullability, primary key,
enum and Boolean checks, and constant defaults. It creates a missing table and never alters an existing one
(X-969). The runtime compares the existing table's ordered columns, nullability, key, defaults and constraints
with this schema, naming a differing column in `BadRow`. It does not apply migrations.

v0.4 supplies `Database.migrate(self, files: FileSystem, directory: StringView) Int`, a blocking,
fallible operation (X-1000). It applies pending numbered SQL files and returns their count; its failures are
`Busy`, `Unavailable` and `MigrationMismatch` (`data.migration_mismatch`, with no payload). It requires the
file-system authority explicitly. Migration classification and backfills move to v1.3 (X-993, X-999).

Files are UTF-8 SQL named `NNNN_name.sql`, numbered contiguously from `0001`, where the name contains ASCII
letters, digits or underscores (X-1011). Other extensions are ignored; a malformed `.sql` name, duplicate
number, gap, or a changed or missing applied file fails `MigrationMismatch` before a pending file runs.
Since v1.1 one folder serves both engines (X-1407): `NNNN_name.sql` is for both, and `NNNN_name.postgres.sql` and
`NNNN_name.sqlite.sql` are for one. For each number the folder holds either one plain file, or one or two engine
files that share one name; anything else fails `MigrationMismatch` on every engine. On an engine a number's file is
its own engine's if there is one and the plain file otherwise, and a number with only the other engine's file is a
gap. The ledger records the name without the engine and the checksum of the bytes that ran. A project on one engine
writes plain files; one that tests on SQLite and runs on PostgreSQL writes a twin where the SQL differs. The table is
`tests/cases/data/migration_files.json`.
Checksums cover the file's exact bytes. Each pending file and its ledger row commit together in a separate
`BEGIN IMMEDIATE` transaction; failure rolls back that file alone. After taking each write lock the runtime
compares the whole applied prefix again, so concurrent migrators cannot apply a file twice. The fixed STRICT
`fortis_migrations` table records number, name, SHA-256 and Unix time in seconds and is compared like a model's
table. Migration SQL cannot control transactions, attach databases, issue pragmas or change the kit's tables: this
ledger, the session store's `fortis_sessions` (8.2) and sign-in's `fortis_openid_flows` (8.4), one list that both
toolchains read from where each table is declared (deep review P1-5); a raw block (Language Reference 16.3) runs under
the same rules. After each file's statements and before its ledger row, a trigger or view the file adds whose SQL
contains a kit table's name, compared case-insensitively whether quoted or not, or a kit table the file makes (by
`ALTER TABLE ... RENAME TO`, whose new name SQLite's authorizer does not see), causes `Unavailable` and rolls the file
back without recording it (X-1021).
The connection retains 5.2's defensive mode, untrusted schema and limits. Files must be regular files inside
the authorised directory; a symbolic link is refused. The directory is reached through no link and held, listed
through its handle, and each file opened relative to it, as `FileSystem`'s reads open one, so a link another process
swaps into its path after the check cannot make migrate read files outside the root (D-1785). An unreadable directory or file, invalid UTF-8 or failed
SQL is `Unavailable`, except database lock contention, which is `Busy`. A trailing SQL fragment is ignored
only when SQLite accepts it as whitespace or a comment; SQLite whitespace is space, tab, LF, CR and form feed.
Other trailing text is executed and a failure rolls back the file, including its earlier statements (D-1294).

On PostgreSQL the ledger is `fortis_migrations(number bigint PRIMARY KEY, name text NOT NULL, checksum text NOT NULL,
applied_at bigint NOT NULL)`, compared like a model's table. Each file runs in its own transaction (read committed)
that first takes an advisory lock and compares the applied prefix again, so concurrent migrators cannot apply a file
twice. Before anything of a file runs, a lexer of psql's rules (`--` and nested `/* */` comments, `'...'`, `E'...'`,
`U&'...'`, `$tag$...$tag$` and `"..."`) splits it into statements and refuses the file with `Unavailable` and a fixed
message naming the keyword and the file's number (`migration 0001: BEGIN is not allowed`) if a statement controls the
transaction (`BEGIN`, `START`, `COMMIT`, `END`, `ROLLBACK`, `ABORT`, `SAVEPOINT`, `RELEASE`, `PREPARE`, `COMMIT
PREPARED`, `ROLLBACK PREPARED`), changes the session beyond the file (`SET` or `RESET` other than `SET LOCAL` and `SET
CONSTRAINTS`, `DISCARD`, `LISTEN`, `UNLISTEN`, `DEALLOCATE`), runs an anonymous block (`DO`, whose SQL can build a
name the check cannot read) or uses `COPY`; if the file names a kit table outside a comment, in any quoting or body,
an `E'...'` string read with its backslash escapes (`migration 0001: names a kit table`); or if it holds a Unicode
escape, `U&'...'` or `U&"..."`, anywhere outside a comment (`migration 0001: U& is not allowed`), since one can spell
a name the check cannot read (deep review P1-5; `tests/cases/data/postgres_split.json`). The check reads names as
written: SQL that a function the file creates builds at run time (`EXECUTE` of a concatenated text) is not read
(D-3126). Each statement then runs in turn and must
leave the file's transaction open; a failing statement rolls the file back alone. `CREATE INDEX CONCURRENTLY`, which
cannot run in a transaction, fails as PostgreSQL fails it.

Published migrations are ordered, checksummed and immutable. Applying them is an explicit call requiring the
`FileSystem` capability and the database's write lock (X-999). v0.4 does not classify data loss, lock or backfill
implications, check old/new binary compatibility, or automatically check migrations at startup. Those checks,
expand/migrate/contract tooling and resumable, idempotent, bounded and observed backfills move to v1.3 (X-993).
Rollback never promises to restore deleted data.

### 5.4 Transactions

A transaction is a linear handle: `Tx` holds a private core `Must` witness (Language Reference 6.12) and implements `Abandonable` (12.4). `db.transaction()` starts `BEGIN IMMEDIATE` and returns the handle (X-969). `move tx.commit()` is fallible and consumes it; `move tx.rollback()` also consumes it. Falling off a block with a live `Tx` is `E-OBL-001`, so a forgotten commit is a compile error. On failure the unwind calls `abandon`, which rolls back. Rollback failure preserves the primary failure and is reported from the cleanup path. Queries are synchronous `try` calls with `block`, so `Customer.find(tx, id) or fail` is the spelling in this slice (X-967). A generated member's `C implements Connection` bound proves the authority it needs; it reads by loan or writes through `editable`, so passing a `Tx` to it does not consume the transaction, and the caller must still commit or roll it back (X-982). Savepoints, an isolation parameter and the `DatabaseOnly` contract move to v1.3 (X-993); outbox and saga helpers also move to v1.3 (X-967).

On PostgreSQL the same rules hold, and the runtime hides two of PostgreSQL's behaviours that would otherwise break
them (X-1407). A failed statement does not end PostgreSQL's transaction, but makes it refuse every later statement:
so each statement of a `Tx` runs under a savepoint in the same round trip, and a failure rolls back to it, leaving
the transaction as it was, as SQLite leaves it (a handler that catches `Conflict` inside a transaction goes on alike on
both engines; P-D8). And every PostgreSQL `Tx` begins `BEGIN ISOLATION LEVEL SERIALIZABLE`, so read-check-write
inside a transaction cannot lose an update, as it cannot under SQLite's one writer; a conflicting transaction fails
`Busy` (`database is busy`) where SQLite would wait for its lock (the owner's decision of 9 December, P-Q2). A
transaction the server ended itself is marked aborted, and later statements and the commit fail
`Unavailable(message: "transaction aborted by PostgreSQL")`.

While the `Tx` is live, every operation through its parent `Db` fails with `Busy`, another `transaction()`
included (X-969). A failed commit consumes the handle and rolls back, and a connection whose rollback fails is not
reused. `rollback` is infallible at the language boundary: a rollback failure produces a structured cleanup report, as `abandon` does; it never becomes an internal error or replaces a failure already unwinding (X-977). `Database.reachable()` opens a connection and runs a trivial query, returning false on failure (X-976).

SQLite may roll back a transaction itself, for example after a trigger's `RAISE(ROLLBACK)` or an engine
failure. Before every operation through a `Tx`, and after every failed statement, the runtime checks the
connection's real transaction state (X-987). An ended transaction is marked aborted and never executes another
statement. The failing operation keeps its original failure; subsequent statements and commit fail with
`Unavailable(message: "transaction aborted by SQLite")`. Commit still consumes the handle. Rollback or abandon
consumes an aborted handle without issuing SQL or reporting another failure. Its parent `Db` remains reserved
until the handle is consumed, then may start a new transaction.

### 5.5 Jobs, schedules, cache, mail

**Jobs and schedules (v1.1; X-1410, for review).** A service declares its background work beside its routes, in the kit module `fortis.jobs` of the Runtime host kit (the durable store of v1.3 will be the Data kit's adapter). A **job** is a function or a method of the state's type marked `@job`; a request, or another job, enqueues it through a typed parameter, `receipts: Queue[SendReceipt]`, and the request answers at once. A **schedule** is one marked `@schedule(every: 1h)` or `@schedule(cron: "0 3 * * *")`, which the host runs on time. The `application` head lists both under `jobs:` (2.3), and its `run` and `start` then take the `Clock` without a default, from which the host mints every run's authority. What follows is the owner's decision of 9 December on each choice the design left open: jobs kept in memory, `every:` and `cron:` both in UTC, waiting runs dropped with a record at a stop, and the `Clock` as the authority a schedule needs.

```fortis
// illustrative
import fortis.jobs { Queue, TaskContext, job, schedule }

export class OrderBook {
  @post("/orders", status: 201, auth: OrderAccess.Write, failures: { JobFull: 503 })
  export PublicApi try func placeOrder(self, who: Caller, receipts: Queue[SendReceipt], order: NewOrder) Order {
    ...
    receipts.enqueue(SendReceipt(order: placed.id, account: who.account)) or fail
    return placed
  }

  @job(retry: { attempts: 5, backoff: 2s })
  export try func sendReceipt(self, receipt: SendReceipt, run: TaskContext) { ... }

  @schedule(cron: "0 3 * * *")
  export try func purge(self) { ... }
}

export application Orders {
  state: OrderBook
  caller: Caller
  routes: [OrderBook.placeOrder, operations]
  jobs: [OrderBook.sendReceipt, OrderBook.purge]
}
```

*What a job takes.* Besides `self` for a method of the state's type: a `@job` takes exactly one **payload**, a parameter whose type is a class or enum the program declares, without type arguments, implementing `Encodable` and `Decodable` (`derive Codec`); the type names the job, so `Queue[T]` is the queue of the one listed job whose payload is `T`. A `@schedule` takes no payload. Either may take at most one `TaskContext` (the run's `id`, 32 hexadecimal digits as a request ID; `job`, its module-qualified name; `attempt`, from 1; and `log`, a `Logger` whose records carry `job` and `run`) and any number of `Queue[U]`, to enqueue other jobs. Nothing else: no capability (D-2332), no `RequestContext`, `Logger` or `Session`, and no caller (a type implementing `Identity`): a run answers no request and acts for no one. Its authority is the state's, through `self`, as a route's is. It returns `Void`; it may be `try`, `async` or `async try`, with every effect a handler may have. A function carries at most one of `@job` and `@schedule`, and no HTTP aspect beside it. A job is an ordinary function otherwise: a test may call one that takes no `TaskContext` or `Queue` directly. Anything else is `E-JOB-002` where the function is declared.

*Enqueueing.* `Queue[T]` is a per-activation authority the host mints, from the `Clock` `run` or `start` was given, for each request and each run that takes one (Language Reference 11.6); the dispatcher binds it as server context (4.1, rule 1), so it is never a path, query or body parameter. A class takes no `where` clause, so the head's validator, not a bound, holds `T` to a listed job's payload (`E-APP-005`). `queue.enqueue(payload)` is `try`, with the effects `fail` and `io` through the queue's own authority and no `block`, so an async handler may call it: it writes the payload's canonical JSON wire text into the job's queue at once and returns, and the run decodes it on the program's thread, so a payload is copied and no loan crosses into a run. It fails `job.full` (`JobFull`) when the job already has its `queue:` bound of runs waiting, and `job.stopping` (`JobStopping`) once the host has begun to stop; a route may map either in `failures:`. Each job's runs start in the order they were enqueued, as its concurrency allows.

*Schedules.* `@schedule` takes exactly one of `every:` and `cron:`. `every: D` is a duration of whole seconds, at least 1 s; its occurrences are the instants that are whole multiples of `D` after the Unix epoch, in UTC (`every: 1h` runs on the hour, `every: 24h` at 00:00 UTC). `cron: "..."` is a string literal or a constant, in UTC: five fields separated by spaces or tabs, minute (0-59), hour (0-23), day of month (1-31), month (1-12, or `JAN` to `DEC`) and day of week (0-7, 0 and 7 both Sunday, or `SUN` to `SAT`), names in any letter case. A field is `*`, a value, a range `a-b`, a step `*/n` or `a-b/n`, or a comma-separated list of those. Both checkers parse it when the program is checked (`checker/cron.py`, `fortis_runtime::cron`, over one table, `tests/cases/jobs/cron.json`) and refuse with `E-JOB-001`, naming the field: a count of fields other than five; a value or name out of its field's range; a range whose start is after its end; a step of 0 or wider than its field (more than its highest value less its lowest); a day of month and a day of week both written other than `*` (cron then runs when either matches, which a reader rarely expects: write one, or two schedules); a text that never fires (`0 0 30 2 *`). Not accepted: a seconds field, `?`, `L`, `W`, `#`, `@daily` and the other macros, and `CRON_TZ`. The first occurrence is the first after the server starts: nothing missed before it, or while the process was down, is caught up. An occurrence is in progress from the moment it falls due (its run may wait for a worker) until it succeeds or fails for the last time; one that falls due while the schedule's previous occurrence is in progress is skipped, recorded and counted, never queued, so a schedule never overlaps itself, and a host behind by several occurrences runs the latest and records the others skipped. Every process runs its own schedules: the in-process store has no lease, so three replicas each run each occurrence.

*Retries, deadlines, concurrency.* The aspects' properties are constants, as a route's `limits:` are:

| Property | Type and default | On | Meaning |
|---|---|---|---|
| `retry:` | `Retry`: `attempts: Int<1..100> = 1`, `backoff: Duration = 1s`, `maxBackoff: Duration = 10min` | both | A run that fails with attempts left waits `min(backoff × 2^(n − 1), maxBackoff)` after its n-th attempt, then runs again with the same payload. No jitter. The default is one attempt: no `retry:` means no retry. Written as a record, `retry: { attempts: 5, backoff: 2s }`, which the kit's validator converts to a `Retry` as the HTTP kit converts `limits:` (4.1). |
| `timeout:` | `Duration? = null` | both | The run's deadline, by 4.1's rule for a route's: at it the run fails `job.timeout`, and is retried like any failure. |
| `concurrency:` | `Int<1..64> = 1` | `@job` | At most this many runs of the job at once. A schedule's is 1. |
| `queue:` | `Int<1..100000> = 1000` | `@job` | At most this many runs waiting (queued, or waiting to retry); past it `enqueue` fails `job.full`. |

Every failure counts, the timeout included. A run that stops on a defect is not retried: on the interpreter and the VM it is `failed` with `runtime.defect` and the host goes on; natively the defect aborts the process, as a handler's does (Language Reference 10.8). A property that is not a constant, a non-positive duration, a `backoff` above its `maxBackoff`, both or neither of `every:` and `cron:`, or an `every:` below 1 s or of a fraction of a second is `E-JOB-001`. The host serves runs on a pool of its own, with as many workers as the request pool has, so a run never takes a request's worker; the interpreter and the VM evaluate one activation at a time on the program's thread, and native code relays each run's calls as it relays a handler's (2.3).

*Where jobs are kept, and what delivery means.* In memory, in the process (the owner's decision of 9 December). A job enqueued is run until one run succeeds or its attempts are spent, while the process runs. A stop drops the runs still waiting and records how many; a crash loses them unrecorded. Exactly once is never promised: a run that fails after part of its work was done is run again, so a job's work must bear repeating. The durable queue (SQLite and PostgreSQL, with leases, idempotency keys and dead letters), time zones and DST with pinned zone data, delayed enqueueing, jitter, cancelling a queued run and catching up missed occurrences are v1.3's.

*Records, metrics, spans.* One `job` record per run, when it ends, as the `access` record is per request: `job` (the module-qualified name), `run`, `attempt`, `trigger` (`queue` or `schedule`), `outcome` (`succeeded`, `retrying`, `failed`), `duration` (decimal seconds), `failure` (the code, when it failed) and `retry` (seconds until the next attempt, when retrying), and `trace` when tracing is on; a skipped occurrence is a `job` record with `outcome: skipped`, no run and no duration. A payload is never written. A run's `log` writes the `log` record with `job` and `run`. `/metrics` adds four families when the head lists jobs (6.6). With tracing on, each run is an `INTERNAL` span named `job ` and the job's name, a child of the span that enqueued it; a scheduled run's starts a trace.

*Shutdown.* The stop of 2.3 covers runs, with one deadline, `shutdownDeadline`, for both: on a stop the scheduler stops and no waiting run starts; the host writes one `warn` record per job that still has waiting runs, `job.dropped` with `job` and `count`, and drops them (the owner's decision of 9 December); from then `enqueue` fails `job.stopping`. Runs in flight go on to completion within the deadline, and a run's own retry does not start; a run still running at the deadline is reported as a request is, by job and run ID, and `run` fails `runtime.shutdown_deadline`.

*Tests.* A server that `start` started runs no job and no schedule by itself; requests still enqueue. The program runs them, on its own thread, one at a time, in a fixed order, through `RunningServer`'s `runJobs()`, which runs every run due at the server's job time (the runs those enqueue included) and returns what ran as a `List[JobRun]`, failing `job.unfinished` past 10,000 runs in one call, and `advance(by: d)`, which moves job time forward by `d`, stopping at each instant something falls due on the way (an occurrence, a retry) and running what is due there, then what is due at the end; a `d` of zero or less moves nothing and runs what is due, as `runJobs()` does. Job time starts at the clock's `now()` when the server starts and moves only by `advance`: wall time and a test's `sleep` never move it, and `advance` moves no `Clock`. So a test gives the same runs and outcomes on every backend, every time, and the same records but for each run's ID and its duration, which is the run's own time. A skipped occurrence's `JobRun` has attempt 1 and no code. A `JobRun` is `job`, `attempt`, `outcome` (`JobOutcome`: `Succeeded`, `Retrying`, `Failed`, `Skipped`) and `code` (the failure's code, or `null`). `run` runs everything by itself, on the given clock's time.

*The typed IR.* The head's route table carries its jobs (`HttpApp.jobs`): each with its function, whether it is a method of the state's type, its kind, its name, its payload type, its parameters' places (`payload`, `task`, `queue` with the job's index), `attempts`, `backoff_ns`, `max_backoff_ns`, `timeout_ns`, `concurrency`, `queue`, and `every_ns` or the cron text; a route's `Queue` parameter is place `queue` with the job's index. `fortisc mir --json` shows them.

| Code | Rule | Meaning |
|---|---|---|
| E-JOB-001 | PLAT-05-06 | a `@job` or `@schedule` value: both or neither of `every:` and `cron:`; a cron text that does not parse, is out of range, restricts both day fields or never fires (naming the field); an `every:` below 1 s or not whole seconds; a non-positive `timeout`, `backoff` or `maxBackoff`; a `backoff` above `maxBackoff`; a value that is not a constant |
| E-JOB-002 | PLAT-05-06 | a job's signature, wherever it is declared: a `@job` without exactly one payload parameter, or whose payload is not a non-generic class or enum of the program implementing `Encodable` and `Decodable`; a `@schedule` with a payload; a parameter that is none of `self`, the payload, one `TaskContext` and `Queue[U]` (a capability, a `RequestContext`, a `Logger`, a caller); a result other than `Void`; `editable self` or `owned self`; both job aspects, or a job aspect beside an HTTP one |

Caches have typed keys, tenant scope, TTL/invalidation, and explicit effects; a hit never bypasses authorisation. Feature flags are typed contextual state. Mail is the module `fortis.mail` (4.7; X-1419); rate limits and idempotency keys for mail are later work.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-05-01 | Field access and rendering MUST NOT execute queries. | Query-count tests. | DAT-001 |
| PLAT-05-02 | The typed builder and checked SQL blocks MUST be the only statically checked query paths; raw SQL MUST require the `RawSql` capability so contracts can exclude it (X-1406, for review). | Injection/schema/cancellation tests. | DAT-002 |
| PLAT-05-03 | The PostgreSQL/SQLite type table MUST be enforced by codecs and target checks. | Per-type roundtrip on both backends. | new (P-02) |
| PLAT-05-04 | Migrations MUST be checksummed, reviewed and restart/concurrency safe. | Upgrade/crash/destructive-diff corpus. | DAT-003 |
| PLAT-05-05 | Transactions MUST be linear handles; SQL rollback and external effects MUST remain distinct. | Forgotten-commit compile-fail; outbox/ack-loss tests. | DAT-004 |
| PLAT-05-06 | Jobs and schedules MUST define retries, delivery, idempotency and lifecycle. | The shared tables `tests/cases/jobs/` and `tests/cases/heads/jobs.json`; `job_*` fixtures; the `exec.jobs` package on three backends; the lifecycle cases (v1.1, X-1410). The durable store's duplicate, lease, DST and dead-letter suite is v1.3's. | JOB-001 |
| PLAT-05-07 | Cache and flag state MUST be typed and tenant-scoped. | Cross-tenant/staleness tests. | CAC-001 |

---

## 6. Telemetry kit

The telemetry kit carries the typed observations that source code captures through validation, archive, projection, aggregation and export. An application imports it to get OpenTelemetry-compatible signals, a complete archive of permitted detail, operator-defined projections and cost attribution, all driven by schemas declared in source and policy declared in YAML.

### 6.1 Division of responsibility

The Language Reference, section Observation statements, defines the whole language-level rule: `capture` is a pure, infallible snapshot into a bounded per-activation frame, checked by definite assignment over every exit including failure and `await`; privacy transforms run before any sink. Everything in this section happens after the frame is complete and is a library and pipeline concern.

An observation schema is versioned by a `version: n` field in its body; a schema without one is version 1. A field change that is not backward compatible (a removed field, a changed type, a tightened bound) requires a new version, and stored records carry the version they were captured under. Projections and exporters name a schema as `Name` (latest) or `Name.vN` (pinned). The `@` symbol applies aspects only and is not used for versions.

Two checks are distinct. **Type checking** of source against its declared contracts (required fields, outcome classes, `noalloc` claims) is configuration-independent: policy that affects it is written in source as a contract applied to the function. **Plan compatibility checking** happens at build time: the target plan and the telemetry plan (destinations, sampling, retention, cardinality limits, provider implementations selected in YAML) are checked against the declared claims, and an incompatible plan fails the build with a diagnostic at the plan or policy site. A plan can fail a build; it can never change whether source type-checks. A YAML file MUST NOT reference object fields, choose capture timing, or add a required field.

**Privacy** is declared in the telemetry plan, as `privacy: { permitted_fields: all | none, transforms: { <Schema> | <Schema.vN>: { <field>: redact | hash | drop } } }`. A transform under `Schema` applies to every version of the schema; one under `Schema.vN` applies to that version alone, ahead of the schema's entry. The runtime's **telemetry adapter** applies the policy inside the producing process, before any byte of a captured value leaves it:
- `redact` writes `[redacted]`;
- `hash` writes `h1:<key-id>:` and the first 16 bytes of HMAC-SHA256 under the deployment key, over the field's declared type and its value;
- `drop` omits the field;
- a field the policy does not name is dropped.

A transformed field's truncation to its bound is never told. The adapter writes the **canonical permitted record** to the producer's channel. It carries the producer's **incarnation** (128 random bits for each process start, unique to it and not a secret; the VM and native code hash a counter and the clock under a key the standard library draws from the operating system's random source, so every tier-1 host has them, X-1230) and its sequence, and the schema version the record was captured under. A frame's record also carries `start` (Unix nanoseconds from the system clock when its activation begins) and `duration` (elapsed nanoseconds from a monotonic clock through its cleanup), both non-negative integers (v0.5 R3, X-252). The clock covers the whole elaborated activation, including its before hooks, after hooks and failure handlers (Language Reference 11.8; X-1074). A `not_started` frame has zero for both. An event has neither field. Backend comparisons check their presence and type, since their values depend on the execution. Without a policy, the task reporter withholds every captured value (Language Reference 15). The toolchain's development plan `permit-all` permits every field unchanged on the record stream.

What each transform reveals is part of the contract:
- `drop`: nothing;
- `redact`: that the field was captured;
- `hash`: equality of values of one declared type under one deployment key (so distinct counts and the order of first occurrence), never the value.

A hashed field is never a metric label.

```fortis
// illustrative
observation OrderProcessing {
  version: 1                          // optional; 1 when omitted
  customerTier: CustomerTier          required: all
  region: Region                      required: all
  provider: PaymentProvider           required: failure
  transactionId: TransactionId?       required: success
  encoding: bounded(512)
}

@observe(OrderProcessing)
async try func processOrder(order: Order) Receipt {
  capture customerTier = order.customer.tier
  capture region = order.customer.address.region
  capture provider = order.payment.provider
  let receipt = await Payments.charge(order) or fail
  capture transactionId = receipt.transactionId
  return receipt
}
```

### 6.2 Completeness per stage

Completeness is defined per stage, because each stage admits different loss:

| Stage | Guarantee | Admitted loss |
|---|---|---|
| Capture | Every applicable required field assigned exactly once (static). | None. |
| Frame completion | Duration and outcome supplied by the runtime; cannot be forged. | None. |
| Aggregation (standard metrics) | Every completed frame counted. | None within process memory bounds; overflow is counted. |
| Persistence (archive/spool) | Per delivery class (6.5). | Declared drop rule. |
| Export | Per delivery class and exporter. | Declared; loss counters emitted. |

"Standard metrics remain complete" means complete at the aggregation stage. Sampling applies to detailed records on a separate branch; sampled counts are labelled as estimates.

### 6.3 Pipeline

capture → validate/redact (in the producing process: the adapter, 6.1) → canonical permitted record → channel → validation and the ledger → optional archive/spool and projections → aggregation → exporters. Archive-before-filter preserves information; it does not make every request write to object storage synchronously. Durable acknowledgement is a separate visible contract.

The archive holds every valid record of every registered schema, whether or not a projection selects it. A record is valid when its schema version is registered, every field it carries is declared there, and every value has its post-transform type (the declared type in full, with its integer range and scalar bound, for a permitted field). A record that is not valid goes to the **ledger** as its identity and a code, never its content. A record with a key written twice at any depth is not valid. The archive keeps the validated record's canonical serialization, never the delivered bytes.

Each consumer keeps the exact set of identities it has applied and commits it atomically with its own state. The consumers are the archive, each projection epoch and the ledger. A delivery is acknowledged only when every consumer has committed it, so after any crash, redelivery is applied by exactly the consumers that lack it. Every directory a consumer writes in, and every ancestor, is durable before anything is written in it. On recovery, every state file the pipeline reads is made durable before anything is acknowledged. At every start, each epoch applies the archived records it lacks, in archive order.

Projections do not depend on the archive. With the archive disabled, full or failing, aggregation continues. A full archive either blocks acknowledgement until there is room, or drops; a drop is final for that identity and is counted.

### 6.4 Projections

```yaml
schema: fortis.project/v1
telemetry:
  privacy:
    permitted_fields: all
    transforms:
      OrderProcessing:
        customerEmail: hash               # joinable within a deployment, never readable
  archive:
    enabled: true
    permitted_fields: all
    spool: filesystem
    format: parquet
    destination: archive.primary
  projections:
    premium_orders:
      source: OrderProcessing.v1          # pinned version; `OrderProcessing` alone means latest
      bind_at: lifecycle_start
      where:
        all:
          - field: region
            in: [UK, IE]
          - field: customerTier
            in: [Business, Enterprise]
      dimensions: [region, customerTier, provider, outcome]
      metrics:
        - name: business.premium_order.duration
          instrument: histogram
          value: duration
          unit: s
      cardinality:
        limit: 1000
        overflow: aggregate
      export: operational.otlp
```

Predicates: typed equality, membership, exclusion, numeric ranges, presence, `all`/`any`/`not`, bounded regex on text fields declared regex-safe, bucketing, explicit sampling. No coercion, no code. A misspelled enum value fails validation against the source schema.

Predicates and dimensions are checked against each field's **post-transform type**:

| Policy action | In the permitted record | Allowed in a plan |
|---|---|---|
| `permit` | the declared type | everything the type allows |
| `hash` | a hash | `present`; a lifecycle key |
| `redact` | `[redacted]` | `present` |
| `drop` | absent | nothing |

A comparison on an absent field is false; `present` tests presence.

Stateful correctness: an up-down projection MUST declare `bind_at: lifecycle_start`. Its membership and dimension keys are evaluated on the lifecycle's start event only, so no field of the end event is ever consulted, and nothing can change between increment and decrement. A lifecycle is one metric's, identified by the producer incarnation and the key field, which must be permitted or hashed. These are counted as anomalies, and a series' balance is never negative:
- an end that arrives before its start;
- a duplicate start or end;
- a key reused;
- a missing key.

Every admitted record takes its tuple's series, in the order the epoch applies records, up to `cardinality.limit`; past the limit, records go to the overflow series. An epoch applies records in archive order wherever the archive holds them, so a live epoch allocates as a replay of the archive would. Dropping a dimension reaggregates. Gauge merging needs an explicit rule.

Plans are versioned. A projection epoch is identified by the projection's definition without `export`. A change to `export` alone is compatible; any other change is a new epoch, which needs a metric name no other epoch has used. A new or reactivated epoch catches up from the archive. Its **coverage** is:
- `complete` when every record ever accepted reached it;
- `archive_partial` after archive drops;
- `since_activation` with no archive to catch up from.

Privacy actions are fixed per schema version for the life of an archive, so a changed policy needs a new schema version. A rejected plan changes nothing. Backfills use isolated destinations or the live destination's deduplicated epochs.

| Code | Rule | Meaning |
|---|---|---|
| E-TEL-001 | PLAT-06-04 | a predicate value not of the field's type (not a variant of its enum, a non-number for `range`), a `range` or histogram `value` on a field that is not numeric, or an unknown `unit` |
| E-TEL-002 | PLAT-06-04 | a schema, version or field the registry does not declare (for an unpinned source, in its latest version) |
| E-TEL-003 | PLAT-06-05 | an up-down projection without `bind_at: lifecycle_start`, or a lifecycle without its key, start or end |
| E-TEL-004 | PLAT-06-01 | a plan outside its own schema (an unknown key, a wrong shape, an option the instrument does not take, an unsupported YAML escape); a transform naming a field or version not declared, or an unknown action; a key that adds a required field, chooses capture timing or names an object field |
| E-TEL-005 | PLAT-06-04 | a use of a transformed field that its post-transform type does not allow, including a redacted or dropped lifecycle key |
| E-TEL-006 | PLAT-06-06 | an incompatible projection change whose epoch reuses another epoch's metric name |
| E-TEL-007 | PLAT-06-08 | a privacy action changed for a schema version the state has already taken records under |

### 6.5 Delivery classes and archive

| Class | Meaning | Admitted loss |
|---|---|---|
| `best_effort` | bounded memory queue | drop-oldest/newest, sampling or bounded block, declared |
| `spooled` | local durability point with retry | loss before spool fsync; loss on spool-media failure |
| `durable` | explicit application operation acknowledging a replicated log, object store or outbox | loss only beyond the acknowledged boundary |

Required sinks: S3-compatible object storage and filesystem. Parquet is the analytic format, JSON Lines for inspection, a versioned binary spool for buffering. Partitioning uses bounded time/service/schema keys. Writes are checksummed with atomic manifest publication; restarts are idempotent. Record identity is the producer incarnation plus its sequence, both fixed by the adapter at capture; redelivery resends the same bytes, and at-least-once delivery is deduplicated by each consumer's applied set (6.3). Replay checks every closed segment's digest and that the archive's records were transformed under the plan's privacy actions, and refuses on a mismatch, naming it, before anything is applied. An exporter outage cannot block application logic. Loss counters use an emergency path that cannot recurse.

### 6.6 OpenTelemetry conventions

The distribution pins the OpenTelemetry API, OTLP protocol and semantic-convention versions in the compatibility set. HTTP duration is in seconds with route templates. Instrument kinds, aggregation and temporality are separate settings. Views select attributes and aggregations with defined overflow. Logging is structured and typed; free text is a debug facility. Trace context crosses supported boundaries without credentials; sensitive baggage is off by default. Sampling a trace does not drop required audit or metric accounting.

**What v0.3 exports** (R10, R11, R12; X-908, X-909; integrator's reading for the owner's review). `/metrics` serves the process's metric registry in the Prometheus text format, version 0.0.4. Its families come in a fixed order, and each family's series are sorted by their label values:
- `http_requests_total{method, route, status}`, a counter;
- `http_request_duration_seconds{method, route}`, a histogram with buckets of 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5 and 10 seconds, its sum written as exact decimal seconds;
- `http_requests_in_flight{route}`, a gauge;
- `http_request_failures_total{route, code}`, a counter by failure code;
- after those, `<name>_total` for each schema the `application` head lists in `metrics:` (2.3, X-930; Language Reference 13), in name order.

A `route` label is always the route template, never the raw path, and a `method` label is the request's method only when it is `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` or `OPTIONS`, and `other` for any other, so no request can add a series the registry keeps without bound (D-1110, X-946); the access record names the method as it came. Label values escape a backslash, a double quote and a line feed. A record written through a request's `Logger` is the `log` record with two more keys, `request` and `route`; its terminal text ends `[request <id> <route>]`. The host writes one `access` record per request, carrying `request`, `method`, `route`, `status`, `duration` (decimal seconds) and `failure` (the failure code, when the request failed); on a terminal it reads `access: POST /orders 422 in 0.003s failed orders.too_many [request <id>]`. The development adapters write the registry's exposition to the file `FORTIS_METRICS_FILE` names when the program ends. In a test run each test activation starts with an empty registry (Language Reference 14's fresh state; D-1060, X-947), so a server a test starts counts that test's requests and records alone, whichever tests ran before it. The tables `tests/cases/telemetry/metrics.json` and `records.json` are the reference for every backend.

**What v0.5 exports** (R1 to R4; X-1038, X-1039). Tracing is off unless the host has an OTLP endpoint. When enabled, it exports spans for four operations: a `SERVER` span named `{method} {route}` for each request, an `INTERNAL` span named by the module-qualified declaration (`module.function` or
`module.Class.method`) for each observed activation (X-1071), a `CLIENT` span named `{operation} {table}` for each data operation, and a `CLIENT` span named `{method}` for each outgoing HTTP exchange. The observation frame record's `function` field is unchanged. The INTERNAL span covers that same outer activation, including all hooks and handlers, and its status follows the outer completion (X-1074): an escaping failure has status `ERROR` with `error.type` equal to `failure`, while a mapped failure leaves status unset (X-1075). Unknown HTTP methods are `_OTHER`. Server attributes are `http.request.method`, `http.route`, `http.response.status_code`, `url.scheme` and `network.protocol.version`; a 5xx has status `ERROR` and `error.type` equal to the failure code. An internal span has `fortis.schema` (`Name.vN`) and `observation.<field>` for exactly the canonical permitted record's fields (6.1), after its privacy transforms. A data operation without a table (connection, readiness, migration and transaction operations, named CONNECT, REACHABLE, MIGRATE, BEGIN, COMMIT and ROLLBACK) is named by its operation alone and has no `db.collection.name` attribute (X-1045; D-1361). Each HTTP redirect exchange is a separate client span and histogram sample. Data attributes are `db.system.name` (`sqlite` or `postgresql`, OpenTelemetry's values; X-1407), `db.operation.name` and, with a table, `db.collection.name`; the database histogram's system label is the same, and a PostgreSQL span never carries the URL or the host. HTTP client attributes are `http.request.method`, `server.address`, `server.port`, `url.scheme` and, when a response exists, `http.response.status_code`. Spans never contain SQL text or parameters, URL paths or queries, headers, cookies, client addresses or secrets. Without a policy they have no captured fields; `permit-all` applies only to the record stream. A client failure's `payload.target` names only its origin (`scheme://host:port`), never a path, query or userinfo; when no valid origin can be read it is empty (X-1064).

Trace IDs (16 bytes) and span IDs (8 bytes) use the operating system's random source. A version-00 W3C Trace Context level 1 `traceparent` with lower-case hexadecimal, exact lengths and non-zero IDs makes the server span its child; malformed values start a new trace. `tracestate` is carried only with an accepted parent. Repeated fields are joined in order; list members follow W3C Trace Context 3.3.1.1, skipping members empty after trimming spaces and tabs before retaining at most the first 32 non-empty members. A value longer than 512 characters, duplicate keys or any malformed member drops the whole `tracestate`, while the parent remains accepted (X-1065). Each outgoing exchange sends its own span's `traceparent` and `tracestate`, and no baggage. The access record and every request `Logger` record carry `trace`, the trace ID. With tracing disabled there is no span, trace key or injected trace header.

The host reads `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` as given, or appends `/v1/traces` to the path of `OTEL_EXPORTER_OTLP_ENDPOINT`, preserving its query and fragment. It accepts only an unset protocol or `http/json` in `OTEL_EXPORTER_OTLP_PROTOCOL` and its `TRACES_` override; another value fails start with `runtime.bad_telemetry`. `OTEL_EXPORTER_OTLP_HEADERS` and its `TRACES_` override are secrets, never diagnostic text. `OTEL_EXPORTER_OTLP_TIMEOUT` is milliseconds, default 10000, written as an ASCII decimal number with an optional sign and exponent, without whitespace or separators. Its value must be at least one nanosecond and less than 2^63 nanoseconds; fractional nanoseconds are discarded. `OTEL_SERVICE_NAME` defaults to the application head's name. `OTEL_TRACES_SAMPLER` accepts `always_on`, `always_off`, `traceidratio`, `parentbased_always_on`, `parentbased_always_off` and `parentbased_traceidratio`, defaulting to `parentbased_always_on`; `OTEL_TRACES_SAMPLER_ARG` is a ratio in 0..1, default 1, using the same ASCII decimal syntax. `OTEL_SDK_DISABLED=true` disables tracing. Other `OTEL_` variables are ignored. Invalid recognised configuration, including a present non-UTF-8 value, fails start without quoting its values. The resource has `service.name`, `service.version` (the package's `version:`, absent for a program that is a single file), the producer incarnation as `service.instance.id`, `telemetry.sdk.name` (`fortis`) and `telemetry.sdk.version` (the toolchain's version, as `fortis --version` prints it; X-1412, for review).

The exporter posts OTLP/HTTP JSON with `Content-Type: application/json`, lowerCamelCase field names, hexadecimal IDs, Unix-nanosecond strings and integer enums. HTTPS verifies certificates as the HTTP client does. A background thread drains a 2048-span queue in batches of at most 512, every five seconds or when a batch fills. A full queue drops the new span. Each batch has one attempt within the configured timeout; failed batches are dropped and counted too. A 2xx JSON response's `partialSuccess.rejectedSpans` adds its non-negative integer count, bounded by the batch size even when the integer exceeds the host's numeric range, to the dropped counter, with no retry and no collector message written. Invalid JSON, including a number with a leading zero, counts as zero. Shutdown flushes within the remaining `shutdownDeadline`; it never extends the deadline. Export failure cannot change a request's status or wait for network I/O on its path.

After the schema counters, `/metrics` adds `db_client_operation_duration_seconds{system, operation, collection}`, then `http_client_request_duration_seconds{method, server_address, status}`, each only once it has a series, then the HTTP client's connections (4.6.1; X-1420, for review), each once it has a series: the gauge `http_client_open_connections{server_address, state}` ("Connections the HTTP client holds open, by server address and state."; `state` is `active`, carrying a request, or `idle`), and the counter `http_client_connections_opened_total{server_address}` ("Connections the HTTP client opened, by server address."), whose ratio to the histogram's count is the share of requests that opened a new connection (one minus it is the share that found a kept one); on the interpreter, which keeps none, `active` is 1 during a call and `idle` always 0, and every call opens one; then `mail_send_duration_seconds{server_address, outcome}` (4.7; X-1419) once it has a series; then `telemetry_spans_dropped_total` when tracing is enabled, then, on every scrape, two gauges without labels (X-1412, for review; the owner's decision of 9 December): `service_ready`, 1 when the host is serving and every readiness check passes, evaluated when `/metrics` is read as `/ready` evaluates them, else 0; and `process_start_time_seconds`, the time the process started, in seconds since the Unix epoch, to the millisecond. Their help texts are "1 when the service is serving and every readiness check passes, else 0." and "The time the process started, in seconds since the Unix epoch." Reading `service_ready` costs what a `/ready` probe costs: one `REACHABLE` operation per database. A counted schema's counter ends in `_total`, so neither gauge can be one. The client histograms use cumulative buckets 0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1, 5 and 10 seconds, followed by `+Inf`, sum and count. Series sort by label values. A data operation without a table retains an empty `collection` histogram label. Client status is the response status or `error`; its method follows the existing bounded metric method rule. `server_address` keeps its first 64 distinct values, then uses `other`, for the client and for mail apart. A mailer's `server_address` is its host, or `outbox`, and its `outcome` is `sent`, `rejected`, `deferred` or `failed`; a message that fails its checks is not counted. Each `send` of a server's mailer is a `CLIENT` span `mail send` with `server.address`, `server.port`, `fortis.mail.recipients` and `fortis.mail.message_id`, whose status is `ERROR`, with `error.type` its code, when it fails. An unused family's absence preserved v0.4's exposition byte for byte until v1.1, whose two gauges end every exposition. Custom observation histograms move to v1.3; `metrics:` remains counters. OTLP metrics and logs, protobuf and gRPC, `OTEL_RESOURCE_ATTRIBUTES`, span events and links, and exporter retries are after v1.0.

**What v1.1 exports for jobs** (5.5; X-1410, for review). Only when the head lists `jobs:`, so a head without jobs exposes exactly what it did, `/metrics` adds four families after `http_request_failures_total`, each series labelled `name` with the job's module-qualified name, which the head bounds: `job_runs_total{name, outcome}`, a counter, whose outcome is the `job` record's (`succeeded`, `retrying`, `failed`, `skipped`); `job_run_duration_seconds{name}`, a histogram with the HTTP buckets; `jobs_waiting{name}` and `jobs_running{name}`, gauges. The label is not `job`, which Prometheus gives every scraped series as its target's. A run's span and record are 5.5's; `fortis metrics --definitions` lists the families, the span and the record with every job's name (6.8).

### 6.7 FinOps

A first-party analytics adapter joins a FOCUS-compatible cost dataset with telemetry and explicit shared-resource allocation models. Outputs state methodology, billing period, cost type, coverage, confidence and unallocated remainder. Sampled traces are not per-request cost. Reprojection records its model version. High-cardinality attribution is archived, not exported as metric labels.

### 6.8 The telemetry definition

`fortis metrics --definitions [DIR|FILE.ft]` writes a program's telemetry definition (X-1412, for review): the families `/metrics` serves with their types, units, help texts and labels, the spans the host exports with their kinds, names and attributes, the records the program writes with their fields, the endpoints, the resource and the settings, and what an operator sets up to collect each signal. It is derived from the checked program and never runs it: a program that does not check gets its records and exit status 1, and no definition. On a terminal it is text; on a pipe, or with `--format json`, it is one JSON document, `fortis.telemetry/v1`, published as `reference/schemas/telemetry.schema.json`, with two-space indentation and keys in the schema's order, byte-identical for the same source and toolchain. A label or attribute lists every value it can take when its domain is closed (a route template, a counted schema's field, a model's table), marked `exact` when every listed value can occur and not when the list is a superset (a status the host could write but the program may never reach); it states a bound or a pattern when its domain is open (an outgoing request's host and status). A program without an `application` head still has a definition: no endpoints, metrics or spans, its records and its exit statuses, which are how such a program is watched. A head that lists `jobs:` adds what its jobs emit (5.5): the four job families, whose `name` label takes each listed job's module-qualified name, the `INTERNAL` span of each run, `job` and the job's name, the `job` record, and the log statements of each run's `run.log` and of the host's stop (X-1410, for review).

The definition is a statement about every backend: whatever the interpreter, the VM or native code emits for the program is in it, and a family, span kind or record kind it lists is emitted when the program reaches it. The gate holds it to that on the example services and a service with jobs (`tests/fixtures/telemetry/jobs-service`), on all three backends, both ways (`conformance/tools/telemetry_definition_check.py`).

**The monitoring kit** (X-1412, for review; standard output for one kind, `--out` for all and `--check` in CI is the owner's decision of 9 December). `fortis metrics --grafana`, `--prometheus` and `--collector` write files made from the definition by fixed rules, with no randomness and no clock, so the same definition gives the same bytes: a Grafana dashboard (the dashboard JSON model at `schemaVersion` 39), a Prometheus scrape configuration, its alert rules and their `promtool test rules` cases, and an OpenTelemetry Collector configuration (the contrib distribution). Each switch writes its files on standard output, the Prometheus files each after a line `# file: NAME`; `--out FOLDER` writes them, with the definition's JSON, as files named by the head's name in snake case. `--out` overwrites only a file the generator wrote (its first line, or a dashboard's `description`, is the generated header, `Generated by fortis metrics VERSION from PACKAGE VERSION. Regenerate it; edit a copy.`) and refuses, with exit status 2 and nothing written, to replace any other. The dashboard's rows are requests, readiness, the database, outgoing HTTP, the counted events and tracing, each only when the definition has its families; every query selects the dashboard's `job` and `instance` variables, and `/health`, `/ready` and `/metrics` are left out of the error and latency figures, never out of the request counts. The scrape job is named by the service's default name, which the dashboard's job variable defaults to. The alerts are the service down for a minute, not ready for two, more than 5% of a route's requests answering 5xx over five minutes with at least five requests, a route's 95th percentile above one second for ten minutes, a database operation's above half a second for ten minutes, more than 5% of outgoing requests to a host failing, and any span dropped: fixed thresholds until the program declares its service levels. Each alert has a test case in which it fires and one in which it does not, built from label values the definition lists.

**The query check** (X-1412, for review). `fortis metrics [DIR] --check PATH...` reads Grafana dashboards (every panel's targets, a collapsed row's panels included, every query variable's query and every annotation's query), Prometheus rules files, Prometheus configurations (and the rules files they name), `promtool` test files and collector configurations, named or found in a named folder, and refuses every query that names a metric, a label or a closed label's value the definition does not have. A histogram's bare name selects nothing and is refused. Prometheus's own `up` and `scrape_*` series, `ALERTS` and `ALERTS_FOR_STATE`, the names that recording rules in the checked files define, and the names `--foreign REGEX` admits are allowed; `job` and `instance` take any value; `!=` and `!~` exclude, so their values are not checked. A regular expression on a closed label must match at least one of its values, fully anchored; a value on an open label is checked against its pattern only. A Grafana variable in a value is checked through its options when the dashboard lists them (a custom or constant variable) and through its own query otherwise. A target on a datasource that is not Prometheus is not read, and the summary counts it. A file with the generated header is generated again and compared, its header apart; a difference is refused as stale, whatever its queries. Whatever the reader cannot read is refused, never passed. The records are the Telemetry class's: for a query, `plan_line` is the query's line, `projection` its panel or rule, `field` the metric, label or value it names, and the fields add `location` (a JSON Pointer or a YAML path), `query`, `offset` (where in the query) and `candidates`. Exit status 1 when there is a record. The check judges names and values, not meaning: a query that names only real things but computes nonsense passes, and so does a dashboard that leaves a family out.

**The live view** (X-1412, for review). `fortis metrics [DIR]`, with no switch, reads a running service's `/metrics` and shows each route's requests, server errors and duration (p50 and p95), readiness from `service_ready`, the database, outgoing HTTP and outgoing mail families (a mail server's share is of the messages it refused, `rejected` or `deferred`; X-1419) and the counted schemas, in the groups and order of the package's definition, and every series the definition does not list (drift). It finds the service where `fortis run` would start it: the port and the address come from the source, or from the configuration field `run` is given, read through `Config.load`'s layers one key at a time (its initialiser; `config/base.yaml`, `config/<stage>.yaml` and, in development and test, `.env` in the development root; the `APP__` variables of the view's own environment), so no other key's value, and no secret's, is read; `--url` names a service elsewhere. It reads every 2 seconds (`--interval`) and redraws the screen; on a pipe, or with `--format json`, each reading is one `metrics-snapshot` record (`reference/schemas/telemetry.schema.json`). `--once` takes one reading, or two `--window` seconds apart, and exits 1 when nothing usable answers or there is drift, so a script can check a deployed service against its source. Its figures for a window are the differences between two readings of one process over the time measured between them, without extrapolation; a change of `process_start_time_seconds` is a restart, after which the figures start again and the definition is derived again; its quantiles are estimated from the histogram's buckets as Prometheus estimates them; every figure is computed exactly and rounded half to even once. A package that serves no `/metrics`, a program without an `application` head or a head whose `routes:` do not list `operations`, is refused with `E-TEL-013` before any connection.

| Code | Rule | Meaning |
|---|---|---|
| E-TEL-008 | PLAT-06-14 | a query names a metric the definition does not have, or a histogram's bare name |
| E-TEL-009 | PLAT-06-14 | a query names a label that none of the families it reads at that point has |
| E-TEL-010 | PLAT-06-14 | an equality value outside a closed label's values, or outside an open label's pattern; a regular expression that matches none of a closed label's values; a variable's option outside them |
| E-TEL-011 | PLAT-06-14 | a query the reader cannot read, or a file that is not a dashboard, a rules file, a Prometheus configuration, a `promtool` test file or a collector configuration |
| E-TEL-012 | PLAT-06-15 | a file with the generated header that is not what the generator now writes |
| E-TEL-013 | PLAT-06-15 | a generator, the query check or the live view asked about a program that serves no `/metrics`: no `application` head, or no `operations` in its `routes:` |

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-06-01 | Type checking MUST be configuration-independent; a telemetry or target plan MAY fail plan compatibility checking at the plan site but MUST NOT change the accept/reject result of type checking. | Same source type-checked under every plan; incompatible-plan diagnostics at the policy site. | OBS-003, CFG-003 (part) |
| PLAT-06-02 | Completeness MUST be defined and tested per stage. | Stage-loss matrix tests (`conformance/telemetry`, `telemetry_check.py`: S1, A1). | TEL-001 (part) |
| PLAT-06-03 | Full permitted detail MUST be preservable before projection filters. | Archive/metric branch comparison (A1). | TEL-001 |
| PLAT-06-04 | Predicates MUST validate against source schema types. | Wrong-enum/unit/presence tests; the plan corpus at its lines (L1). | TEL-002 |
| PLAT-06-05 | Up-down projections MUST bind membership at lifecycle start or be rejected. | Tier-change lifecycle tests at every prefix of several delivery orders (U1). | TEL-003 |
| PLAT-06-06 | Reload and backfill MUST be versioned and prevent double accounting. | Restart/replay/dedup tests: crashes at every disk operation, SIGKILL, reordered and repeated delivery, epochs (D1-D4, E1). | TEL-004 |
| PLAT-06-07 | Export MUST have bounded backpressure and declared durability. | Network/disk-full/partial-upload tests. (pending DEL-55s: the archive's full modes only were run by SP-09) | TEL-005 |
| PLAT-06-08 | Privacy MUST run before every sink and spool. | Secret/PII egress tests: every byte written, on every backend, scanned for canaries; paired inputs (P1-P4). | TEL-006 |
| PLAT-06-09 | Standard telemetry MUST pass the pinned OpenTelemetry conventions. | Golden OTLP tests. (pending DEL-55s) | OBS-004 |
| PLAT-06-10 | Cost outputs MUST disclose data, methodology and unexplained remainder. | Synthetic billing reconciliation. (pending DEL-55s) | FIN-001 |
| PLAT-06-11 | Operators MUST preview and reload compatible plans without changing capture source. | Hot-plan and reprojection tests (compatible reload and catch-up run by SP-09; preview pending DEL-55s). | FIN-002 |
| PLAT-06-12 | `report`, audit events, span status and metric increments MUST stay distinct effects; only `report` consumes a failure. | Valid multi-signal and duplicate-report cases. | OBS-005 |
| PLAT-06-13 | Everything a service emits on any backend (families, series' label names and values, spans' names, kinds, attributes and resource, record kinds and fields) MUST be in its telemetry definition (6.8), and every family, span kind and record kind the definition marks present MUST be emitted when the program reaches it. | `telemetry_definition_check.py` on the example services, three backends each; the comparison's table (`tests/cases/telemetry/truth.json`), whose mutations each fail. | |
| PLAT-06-14 | The query check MUST refuse every query that names a metric, a label or a closed label's value the definition does not have, and MUST refuse what it cannot read (X-1412, for review). | `tests/cases/telemetry/queries.json`: each code, each PromQL form and each Grafana variable form; the file rows of `tests/python/telemetry_kit/test_files.py`. | |
| PLAT-06-15 | The generators MUST write the same bytes for the same definition, and every file they write MUST pass the query check, Grafana's dashboard schema and, where the pinned `promtool` is present, `promtool check config`, `check rules` and `test rules` (X-1412, for review). | `monitoring_check.py`: golden files for three packages, generated twice; the query check on them and on mutated copies; the vendored schemas; promtool when a verified copy is present, reported as not run otherwise. | |

---

## 7. Web UI kit (a library)

The web UI kit is a set of optional packages for server-side rendering, server-managed components, single-page navigation and progressive web apps. An application imports exactly the packages it wants (`fortis.web.ssr` alone gives templates; adding `fortis.web.components` gives reactive components; `fortis.web.spa` and `fortis.web.pwa` add client navigation and offline support). Nothing in the language core, the runtime host or the HTTP kit depends on these packages; a Fortis API server never links them. The kit is "batteries included" in the sense that it ships in the distribution and works with the rest of the platform out of the box, and "a library" in the sense that it is ordinary importable code with its own version.

It also has its own release train. The web platform changes every few weeks and the language far less often, so the `fortis.web.*` packages, `fortis.web.platform` included (7.8), are released separately from the compiler and the core library. Each release states the Language versions it supports and is tested against each of them, and a release of the web packages never waits for, or forces, a compiler release. The distribution carries the latest compatible release, so scaffolds work out of the box, and a project pins whichever compatible release it wants in its lockfile.

### 7.1 Packages

v0.4 ships server-rendered pages and forms through `fortis.web.ssr` and `fortis.web.forms` (X-993).
The component, SPA and PWA packages below, the standalone `view` head, actions, typed routes and links,
typed styles, message catalogues and the generated HTML/ARIA model (7.8) move to v1.8.

| Package | Provides | Requires |
|---|---|---|
| `fortis.web.ssr` | checked fragments `Html[C]`, `HtmlCategory`, `Flow`, `Phrasing`, `Items`, `Rows`, `Body`, `SafeUrl` and `Page`; the standalone `view` head is reserved | http |
| `fortis.web.components` | the `component` head (with `state`, `resource`, `action` body words); server protocol | ssr, di |
| `fortis.web.forms` | `Form[T]`, `Shown[T]`, `Upload` (v1.1, 4.2), accessible inputs and validation binding | ssr |
| `fortis.web.spa` | client navigation, history, prefetch, asset revisions; the client half compiles to WASM under the `browser` feature set | components |
| `fortis.web.pwa` | manifest, service worker, cache policy, local outbox | spa |

v0.4's opaque `Html[C]` has a private `content: String` field, so its generated constructor is unavailable outside its
module (Language Reference 9.2; X-1000). The binding checks that `C` is a supported `HtmlCategory`; the declaration
introduces no class-level interface-bound syntax. `SafeUrl.parse` is fallible; `Page.html`
takes `Html[Body]` and an optional title of 1 to 200 scalars, defaulting to null; `Page.redirect` takes HTTP's
`LocalPath`. `Form[T]` has the variants `Valid(value: T)` and `Invalid(shown: Shown[T])`, following the Language
Reference's uppercase variant rule. `Shown[T].blank`, `text`, `error` and `input` supply the form API. Both web
modules require the `web` feature set. HTML blocks are supplied by the binding; the form-bound handler checks are stated in 4.1.

### 7.2 Execution boundaries

`server component`, `client component` and `hybrid component` state where a component runs. Server components reach browser APIs only through typed bridges. Client components cannot resolve secret or database providers; the DI elaboration rejects it. Server-only packages never enter a browser bundle. Browser code is untrusted by the server.

### 7.3 Component model

**v0.4 fragments (X-996; Language Reference 16.1).** A fenced `html` block is an expression whose value is
`Html[C]`. `Phrasing` contains phrasing content; `Flow` contains flow without forms; `Body` may contain forms;
`Items` contains `li` roots and `Rows` contains `tr` roots. `Phrasing` converts to `Flow`, and `Flow` to `Body`.
A form cannot contain another form or a `Body` hole. Scalar holes use canonical text and contextual escaping;
fragment holes must fit their parent, and URL attribute holes require `SafeUrl`. No arbitrary string becomes
trusted markup. The fixed element inventory, refused contexts and exact escaping table are LR 16.1's.

**Components (v1.8, X-993).** The remainder of this section describes deferred forms, not v0.4 syntax.

A component declares typed inputs, an explicit `state` struct, actions, resources and a view. Rendering is a pure function of the state struct: version 1 rerenders the whole component from its state after each action; there is no derived dependency tracking. Actions have typed inputs and returns, normal effects and failures, a validated request context and their own authorisation check.

```fortis
// illustrative
import fortis.web.components { SafeHtml }

server component Counter {
  state { count: Int<0..1000000> }

  try action increment(editable self) Void {
    let next = self.state.count + 1 or fail
    self.state.count = Int<0..1000000>.validate(next) or fail
  }

  view {
    <button on:click=${increment}>Count: ${self.state.count}</button>
  }
}
```

A `view` body is a raw template region (Language Reference 16): the core lexer does not tokenise it, so template syntax is defined here and nowhere else. Templates support contextual escaping, typed attributes, conditionals, exhaustive matches, keyed loops and child components. Raw HTML requires `SafeHtml`. Event handlers name actions or explicit client handlers.

Resources have a closed state model (`loading`, `ready`, `failed`, optional `idle`/`stale`). Superseded requests are cancelled or ignored by generation token. Every state is rendered or delegated to a declared boundary.

### 7.4 Server protocol

Initial HTML is server rendered. Action calls carry a signed, versioned component reference, the action ID, validated input and a concurrency revision. All client state is untrusted; signatures do not replace authorisation, validation or fresh reads. Private fields and injected services are never serialised. Revision and idempotency controls reject stale and duplicate actions. Multi-instance deployment requires compatible keys and stores. DOM patching preserves focus, selection, composition and keyed identity. Hot reload pins compatible generations or resynchronises without discarding input.

### 7.5 SPA and PWA

`fortis.web.spa` handles back/forward, scroll, redirects, downloads, prefetch limits and asset revisions. `fortis.web.pwa` generates the manifest, icons and service worker with explicit cache and update policy; capabilities are feature-detected. Service workers intercept requests and serve caches; they never execute server actions locally.

Offline data has identity, TTL, size, privacy and logout/tenant invalidation. Mutations use a typed local outbox with stable idempotency keys and pending/failure/conflict UI. Conflict resolution is a user-supplied function:

```fortis
// illustrative
try func resolveDraft(local: Draft, remote: Draft) Resolved
```

There is no built-in last-write-wins. Reconnect revalidates authentication, permissions and schemas. Local migrations are versioned.

### 7.6 Parity and budgets

VM/native parity for this kit covers pure functions and server components. Client (WASM) bundles have measured startup, size and memory budgets separate from server performance. Browser behaviour is tested with real browsers (section 11.5) and is outside VM parity.

### 7.7 Accessibility defaults

Official widgets provide semantic labels, keyboard and focus behaviour, error association, localisation and RTL, time and currency formatting and reduced motion. Scaffolds target WCAG 2.2 AA; reports separate automated evidence from manual requirements. Uploads have quotas, safe paths and scanning hooks. Server validation is authoritative.

### 7.8 Typed client applications

A single-page or progressive web app is checked as thoroughly as a server, so that a client is correct by construction rather than by testing alone:

- **The client model.** A client component's messages are an enum. Its `update` is a function from its state and a message to a new state and the commands to run, and its view is a pure function of its state (the Elm architecture). Commands carry declared capabilities and effects; an update performs none itself. So every state transition is a pure function that can be property-tested, specified (Programme PROG-PRD-19) and replayed from a message log.
- **Browser APIs.** Fetch, storage, history, notifications and the rest are bound from the web platform's WebIDL. Each operation carries its capability, effects and failures, and other JavaScript is reachable only through a declared binding.
- **Templates.** Views are checked against a typed model of HTML and ARIA: what each element may contain, attribute names and value types, event handler signatures, required accessible names and roles. Contextual escaping is proved for every interpolation.
- **Routes, styles and messages.** Routes have typed parameters, and a link to no route is a compile error. Class names and design tokens are typed identifiers, and message catalogs are typed: a missing translation, placeholder or plural form fails the build.
- **One validation.** A form field's validation is the refined type of the server's input, run on the client for feedback and again on the server for authority (PLAT-07-05). With an `api` contract (Programme PROG-PRD-15), a client that disagrees with its server does not compile.
- **Beyond types.** Invariants and specifications over updates, model-based exploration of message sequences in the VM and in real browsers, and convergence of the offline outbox under reordering, duplication and conflict.

**Keeping the definitions current.** The HTML, ARIA and WebIDL definitions are generated, not written. They live in `fortis.web.platform`, a package of the Web UI kit that ships in the distribution with its own version. The core library never depends on it (PLAT-07-01), and a new web platform release needs no compiler release.

- **Sources.** Each release is generated from pinned snapshots of machine-readable sources:
  - the curated extracts of every web specification (WebIDL, elements, events and CSS, as w3c/webref publishes them);
  - the WAI-ARIA roles and properties;
  - the HTML content models, as the Nu HTML Checker's schemas encode them;
  - browser support (MDN's browser-compat-data and the web-features Baseline data).

  A small reviewed overlay adds what no source states in machine-readable form: escaping contexts, accessible-name requirements, and event target types.
- **Cadence and compatibility.**
  - A scheduled job regenerates the package from new snapshots and runs the whole Web UI corpus and the ecosystem regression run (Programme PROG-PRD-25).
  - It proposes the release with its `fortis diff`, which classes each change by compatibility: an added element or attribute is compatible; an obsoleted one becomes a deprecation warning that carries the specification's status, and is removed only after the deprecation window.
  - A change an agent proposes is approved by a person (Programme PROG-AGT-04).
- **Baselines.** A project declares the browsers it supports, as a Baseline year or an explicit list. Using a feature outside that baseline is an error unless the code detects it first with a typed `supported(...)` check, so a feature that is not yet everywhere is handled by construction.
- **An independent oracle.** The generated types are checked against their sources (every element, attribute and WebIDL member has a type, and every type has a source). Every page of the template corpus, rendered, is validated by the Nu HTML Checker, a validator Fortis did not write.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-07-01 | Web UI packages MUST be optional imports; no core, host or HTTP package MAY depend on them. | Dependency graph lint; API-only binary inspection. | new (P-02, user direction) |
| PLAT-07-02 | Client/server/hybrid boundaries MUST be type and capability checked. | Server-secret/import rejection tests. | WEB-001 |
| PLAT-07-03 | Server components MUST rerender from an explicit state struct; no derived tracking in v1. | Render golden tests. | new (P-02) |
| PLAT-07-04 | Resource races and stale responses MUST have defined handling. | Reordered/cancelled response tests. | WEB-002 |
| PLAT-07-05 | Every action MUST validate and authorise independently of client state. | Tamper/replay/object-ID tests. | WEB-003 |
| PLAT-07-06 | SPA navigation MUST preserve history, focus and keyed state. | Cross-browser journeys. | WEB-004 |
| PLAT-07-07 | Offline sync MUST declare outbox, identity and a user conflict function. | Offline/logout/schema/conflict tests. | WEB-005 |
| PLAT-07-08 | UI defaults MUST support accessibility and localisation and disclose manual gaps. | Automated/manual evidence. | WEB-006 |
| PLAT-07-09 | Browser modules MUST exclude server dependencies; parity is limited to pure functions and server components. | WASM/native/VM subset parity. | WEB-007 |
| PLAT-07-21 | The `fortis.web.*` packages MUST be released on their own release train, separately from the compiler and the core library: each release states the Language versions it supports and passes the kit's suite against each, and the distribution ships the latest compatible release. | Release records with the supported-version matrix and its suite results; a web release made with no compiler release. | new (adoption) |
| PLAT-07-22 | The supported matrix MUST include the browser target for the `browser` feature set (`wasm32-unknown-unknown` with its generated JavaScript glue), beside the WASI target, with async running single-threaded on the browser's event loop; every client bundle of the kit's suite builds, starts and passes in three browsers on it. | Matrix row; the suite's client bundles in three browsers. | new (adoption) |
| PLAT-07-10 | Client components MUST follow the typed message architecture of 7.8: messages are an enum; `update` maps state and message to state and commands; the view is a pure function of the state; commands carry their capabilities and effects, and an update performs none. | Client-model corpus; an effect inside an update rejected; message-log replay equal in the VM and three browsers. | new (adoption) |
| PLAT-07-11 | Browser APIs MUST be reached through bindings generated from the web platform's WebIDL, each operation carrying its capability, effects and failures; other JavaScript only through a declared binding. | WebIDL coverage report; a call without its capability rejected. | new (adoption) |
| PLAT-07-12 | Templates MUST be checked against a typed model of HTML and ARIA (element content, attribute names and value types, event handler signatures, accessible names and roles), with contextual escaping proved for every interpolation. | Template corpus with one rejected case per class; escaping proof fixtures. | new (adoption) |
| PLAT-07-13 | Routes MUST be typed: path and query parameters have refined types, a link names a route and supplies its parameters, and an internal link to no route is a compile error. | Route corpus; broken-link rejection. | new (adoption) |
| PLAT-07-14 | Styles SHOULD be referenced through typed identifiers (class names and design tokens) declared in the package; an undefined style is an error and an unused one is reported. | Style corpus. | new (adoption) |
| PLAT-07-15 | Message catalogs MUST be typed: every message a view uses exists in every shipped locale with matching placeholders and plural forms, or the build fails. | Catalog corpus with a missing translation and a mismatched placeholder rejected. | new (adoption) |
| PLAT-07-16 | A form field's validation MUST come from one declaration: the refined type of the server's input, run on the client for feedback and on the server for authority (PLAT-07-05). | Shared-validator fixtures; tampered-client tests. | new (adoption) |
| PLAT-07-18 | The HTML, ARIA, WebIDL and CSS definitions MUST be generated into `fortis.web.platform`, a separately versioned package of the kit, from pinned snapshots of machine-readable sources plus a reviewed overlay; each regeneration is released with its compatibility-classed diff, and an obsoleted definition is deprecated before it is removed. | Regeneration log with source digests; diff per release; deprecation-window fixtures. | new (adoption) |
| PLAT-07-19 | A project MUST declare its browser baseline; a feature outside it is an error unless guarded by a typed `supported(...)` check. | Baseline fixtures with guarded and unguarded uses. | new (adoption) |
| PLAT-07-20 | The generated definitions MUST be checked against their sources in both directions, and every rendered page of the template corpus MUST pass the Nu HTML Checker. | Source-coverage report; validator log over the corpus. | new (adoption) |
| PLAT-07-17 | Client correctness SHOULD be checked beyond types: invariants and specifications over updates (Programme PROG-PRD-19), model-based exploration of message sequences in the VM and in real browsers, and convergence of the offline outbox under reordering, duplication and conflict. | Invariant, exploration and convergence corpora. | new (adoption) |

---

## 8. Security kit

The security kit supplies authentication adapters, session and CSRF handling, HTTP hardening, and the second exit from a secret: `declassify` with registered sanitisers. `Secret[T]` itself and `reveal` are core (`fortis.host`), because the core `Environment.get` returns `Secret[String]?`; the kit re-exports them. An application imports it to get reviewed defaults instead of writing its own cryptography or secret handling.

### 8.1 `Secret[T]`

`Secret[T]` is a nominal wrapper with no codec, no `capture` eligibility, no `Equatable`, and a `Displayable` that renders only a fingerprint, `Secret(` and eight hexadecimal digits of a hash keyed once per process (`Secret(80bed5c1)`; LR 15, 10.1), so interpolating a secret is legal and shows nothing of the value. Exactly two operations return the underlying value:

- `reveal(secret, cap: SecretAccess) T` — returns the value; requires the `SecretAccess` capability; carries the `io` effect because, before returning, it writes `{"kind": "audit", "event": "secret.reveal", "secret": "Secret(xxxxxxxx)", "at": "<file>:<line>"}` to the diagnostic plane (stderr), with the secret's fingerprint and the call site's file and line, never the value (X-1044). The file is that of the lexical module and declaration; methods retain their class identity and closures inherit the file of the declaration containing them (X-1068).
- `declassify(secret, sanitiser: Sanitiser[T, U]) U` — applies a registered sanitiser (tokenisation, keyed hashing, truncation) and returns its result; carries the `io` effect because it writes an audit record naming the sanitiser. `Sanitiser[T, U]` is itself a non-copyable `Authority` minted by `Sanitiser.register` from `SecretAccess`, which is what satisfies the authority rule for `declassify` and for any function that wraps it.

`Sanitiser[T, U]` is a nominal type whose only constructor is `Sanitiser.register(cap: SecretAccess, name: StringView, sanitiser: pure fn(T) U)`. Registration requires the same capability as `reveal`, so a sanitiser cannot be created by code that could not have revealed the secret; the registered name appears in every audit record.

There is no information-flow analysis in version 1: a `Bool` computed from a secret is a `Bool`. Side channels (timing, length, error messages) are outside the guarantee. A hashed identifier's cardinality is a schema classification attribute on the observation field, not taint.

Configuration stores secret references; debugging prints fingerprints.

### 8.2 Authentication and sessions

v0.4 adds cookie sessions and password credentials to the API authenticators of v0.3. OpenID Connect sign-in follows in 1.1 (8.4); WebAuthn and passkeys move to v1.2; v0.5 supplies login throttling through a rate limit on the sign-in route (4.1; X-1037). Adapters use maintained libraries with pinned, reviewed parameters and a migration policy. Authentication is separate from object and tenant authorisation. Coarse authorisation at the HTTP boundary is the `auth:` property of the HTTP aspects, checked by the server adapter against the request identity before the handler; object and tenant checks are explicit calls in the body. The HTTP aspects carry metadata, not hooks (4.1); action boundaries remain later work (7.1). The kit checks that the property or the call is present, not that the rule is right.

Cookie sessions rotate, expire and revoke; state-changing cookie-authenticated actions require CSRF tokens. CORS is explicit.

In v0.4 a session authenticator is the application's only authenticator (X-999); combining one through
`Authenticators.of` is refused by both checkers and guarded at run time. `Sessions.createTable` compares a fixed STRICT table named
`fortis_sessions`, never altering it. Rows hold the SHA-256 of an OS-generated 256-bit identifier, the caller's
canonical JSON, a 256-bit CSRF secret and expiry in Unix seconds. `start` atomically deletes the current row
and creates a new one; `end` deletes the row. Expired rows are refused and deleted.
Each `start` also deletes all rows whose expiry has passed, using the application clock in the same write transaction. The session cookie is
`__Host-fortis-session; HttpOnly; Secure; SameSite=Lax; Path=/`; ending expires it with `Max-Age=0`.
Session operations outside an active request with a session authenticator fail a runtime check (X-1012).
The signing key must contain at least 32 UTF-8 bytes and the lifetime must be positive. Expiry uses the
application clock, rounded down to seconds; subsecond lifetimes round up to one second.

Every HTML response from such an application sets `__Host-fortis-csrf`, also `HttpOnly`, `Secure`,
`SameSite=Lax` and `Path=/`. Its value is a random 256-bit nonce and HMAC-SHA-256 under the session key,
bound to the session identifier and row's CSRF secret when signed in (X-998, X-1012). A valid token is reused
until the session changes. Every POST, PUT, PATCH and DELETE is refused before its handler with a 403 HTML
page unless the cookie is valid and the `X-CSRF-Token` header or single `_csrf` form field matches it in
constant time. Duplicate cookies, token headers or token fields are refused. `Sec-Fetch-Site`, when present,
must equal `same-origin`; otherwise a present `Origin` must match the single Host header and the
effective HTTP or HTTPS scheme, with default ports normalised. The scheme comes from the connection, or from `X-Forwarded-Proto` only when the peer is in `trustedProxies` (2.3; X-1043, D-1260). `request.csrf.markup()` writes the hidden `_csrf` input,
escaping ampersand first, then less-than, greater-than, NUL as U+FFFD, carriage return as `&#13;`, double
quote as `&quot;` and single quote as `&#39;`. The token is a snapshot of the request: `markup` is pure and
reads only its stored value (LR 11.2, 11.3; X-1013). After starting or ending a session, redirect before
showing another form so the next request supplies its fresh token; an old snapshot is refused after rotation.

A form may post only its `_csrf` field to an endpoint with no body-bound parameter, such as a sign-out
handler (X-1018; 4.2). The session adapter still verifies the token before binding or running the handler;
this binding permission does not bypass CSRF validation. Additional body keys remain a 422 refusal.

For a page needing authentication, a GET or HEAD without a caller redirects with 303 to `loginPage`, with
the local request path and query percent-encoded in `next`; other methods answer a 401 page. A refused
authorisation rule answers a 403 page. JSON endpoints retain their v0.3 problem responses. CSRF refusal
is always a page, including on JSON endpoints. A session storage failure writes its error record and
answers 500 `http.internal_error` before authentication, rate enforcement and CSRF (D-1353).

v0.4 places `Sessions` in `fortis.security.sessions`, which depends on the data kit and requires its
`host` feature set (X-1000). `cookie[C](database, key, sessionLifetime, loginPage)` returns `Authenticator[C]`;
`createTable(editable conn)` creates its storage. Importing `fortis.security` alone adds no data dependency.
`PasswordHash.matches`, `Passwords.hash` and `Passwords.dummyMatch` belong to `fortis.security`; the hash is
opaque, with no public constructor. Hashing allocates and uses randomness; matching and dummy matching allocate
scrypt's workspace. Passwords use scrypt with N = 2^17, r = 8 and p = 1, a 16-byte salt from the operating
system's cryptographic random generator and a 32-byte result (X-999, X-1010). The stored PHC string is
`$scrypt$ln=17,r=8,p=1$salt$hash`, with canonical unpadded standard Base64 fields. Matching accepts only that
parameter set and those lengths, compares in constant time, and returns false for malformed hashes.
The hash's encoded representation is the PHC string, not an object exposing private fields.
`dummyMatch` performs the same derivation against a fixed dummy salt and always returns false.

Both checkers require `Sessions.cookie`'s caller type to implement `Identity` and `Codec` (`E-TYP-090`).
In an application, every `Session.start` argument has its head's `caller:` type (`E-TYP-040`); modules shared
by heads use their common caller type. `Authenticators.of` requires proof that both adapters are API credentials:
kit API constructors, `or fail` propagation, immutable local aliases and local factory returns preserve that proof. A session adapter
or an adapter whose origin is unknown, including a parameter or field, is `E-TYP-040`: pass a session directly
to `run(authenticate:)` (X-999, X-1003). `Sessions.cookie` and `Authenticators.of` are called directly, not
stored as function values (`E-TYP-040`); a typed lambda keeps their checks at its direct call. Headless signatures remain generic until checked in an application's context.

API credentials (v0.3; X-926 to X-929) are verified by `fortis.security`'s `Authenticator[C]`, built by calls in `main` from `Secret` keys in the configuration and passed to `run(authenticate:)` (2.3): `Jwt.verifier` for signed tokens (HS256, HS384, HS512, RS256, PS256, ES256, EdDSA), `ApiKeys.header` and `Bearer.token` for opaque keys, each naming a fixed caller and compared in constant time, and `Authenticators.of(first, then)` for both. A key its header carries exactly decides first; then a bearer token goes to the token verifier, which decides; a key header that carries no configured key is `auth.unknown_key`, and no credential at all `auth.missing`. An authenticator holds at most one token verifier, since the first recognises every bearer token: `of` keeps the first one's. A token's header must name the verifier's algorithm, never `none`; its `exp` is required and, with `nbf`, is checked against the clock with 60 seconds' leeway; `iss` and `aud` must equal the verifier's when it names them. The application's own `identify` function turns the verified `Claims` into its caller type. A failure names one fixed `auth.*` code and never a key, token or claim.

**Tokens from an issuer, and scopes (1.1; X-1417, for review).** An issuer's tokens are checked against the keys it
publishes, which the kit keeps fresh. `fortis.security.issuers` holds `Issuer` (kept apart from `fortis.security`, so
that importing that module for API keys adds no HTTP client): `Issuer.create(client, url)` fetches, once each through
`client`, the issuer's metadata from `url` without its final `/` joined with `/.well-known/openid-configuration`
(OpenID Connect Discovery 1.0) and its key set from the metadata's `jwks_uri` (RFC 7517), following no redirect, within
10 seconds or the client's shorter timeout, reading at most 1 MiB. `url` is an `https` URL with a host and no user
information, query or fragment, or an `http` URL whose host is `127.0.0.1`, `[::1]` or `localhost`, of visible ASCII and
at most 255 characters; an endpoint the metadata names follows the same rule but may have a query and be up to 2048
characters. The metadata must be a 200 answer holding one JSON object (each key at most once, nesting at most 128
deep) whose `issuer` equals `url` exactly as text and whose `jwks_uri` is such an endpoint; `authorization_endpoint`
and `token_endpoint`, when present, are endpoints; `end_session_endpoint` is kept when it is one and ignored otherwise;
`id_token_signing_alg_values_supported`, `code_challenge_methods_supported` and
`token_endpoint_auth_methods_supported`, when present, are arrays of strings, and
`authorization_response_iss_parameter_supported` a flag; other members are ignored; else `auth.discovery`. The key
set must be a 200 answer holding an object whose `keys` is an array of at most 64 objects. A key is usable, and kept,
when its `kid`, if any, is text; its `use`, if any, is `sig`; its `key_ops`, if any, are strings including `verify`;
its `alg`, if any, is RS256 or PS256 for `RSA`, ES256 for `EC`, EdDSA for `OKP`; and it is `RSA` with `n` and `e`
(unpadded base64url; `n` of 2048 to 8192 bits counted in whole bytes and odd, `e` odd from 3 to 2^33 - 1), `EC` with
`crv` `P-256` and 32-byte `x` and `y`, or `OKP` with `crv` `Ed25519` and a 32-byte `x`. Any other key is skipped,
never an error (`x5c`, `x5t` and `x5u` are ignored); a set with no usable key, or that is not that object, is
`auth.keys`. `create` also fails as the client does (`network.not_allowed` with the host, before anything is sent,
`network.unreachable`, `http.timeout`, ...), so a service whose egress list forgets the key set's host never starts.
The metadata is read once; the key set is fresh for the answer's `Cache-Control: max-age`, bounded to 5 minutes and 24
hours, or one hour without one, counted on the host's monotonic clock. In the host's authentication step a set past
that is fetched again first, and a token whose `kid` names no held key fetches it again at once, unless a fetch for
an unknown `kid` ran in the last 30 seconds or one in the last 5 minutes did not find this `kid`, so a made-up `kid`
costs one fetch and holds back a rotated key's by 30 seconds at most (D-3145); a bearer token over 8 KiB, which the
check refuses, names no `kid`. One fetch runs at a time per issuer, and holds up no token whose key the set holds: a
token whose `kid` the set lacks waits for the fetch under way. A fetch that fails keeps the held set, writes one `warn`
record `issuer keys not refreshed` whose `reason` field is the failure's code, and is tried again no sooner than a
minute later; a set more than 24 hours past its expiry is not used, and the check fails `auth.keys_unavailable`,
which the dispatcher answers 503 (4.1): the fault is the server's, and a 401 would tell a client to drop a good token.
`issuer.verifier(audience, identify, algorithms)` gives the `Authenticator[C]` (`algorithms` RS256 by default, any of
RS256, PS256, ES256 and EdDSA; empty or with an HMAC algorithm it is `auth.algorithm`; a blank audience is
`auth.audience`), which `run(authenticate:)` takes alone or through `Authenticators.of`, where it is a token verifier
and an API credential. A token from it is checked in this order: at most 8 KiB, three base64url parts, a JSON header
(else `auth.malformed`); its `alg` among the allowed algorithms (else `auth.algorithm`); no `crit`, `jku`, `jwk`,
`x5u` or `x5c`, so a token never names where its key comes from, a `typ`, when present, of `JWT`, `at+jwt` or
`application/at+jwt` in any case, and a `kid`, when present, that is text (else `auth.malformed`); the held usable
key whose `kid` is the header's and that suits its `alg`, or with no `kid` the one key that suits it when the set holds
exactly one (else `auth.key_unknown`); the signature (`auth.signature`); `exp` and `nbf` as for `Jwt.verifier`
(`auth.claims`, `auth.expired`, `auth.not_yet_valid`); `iss` equal to the issuer's identifier (`auth.issuer`); `aud`, a
string or an array, naming the audience (`auth.audience`). An HMAC algorithm is never accepted with an issuer's keys:
that confusion would turn a published key into a shared secret. A program's own call of `authenticate` or `verify`
checks against the set held then and fetches nothing.

A credential has scopes: a token's `scope` and `scp` claims together, each a string split on spaces or an array of
strings; those an API key or bearer key is given by `ApiKeys.scoped(name, key, caller, scopes)` and
`Bearer.scoped(key, caller, scopes)`; a session's are none. `Claims.texts(name)` reads an array claim's strings (empty
for anything else, so a rule looking for a role fails closed) and `Claims.scopes()` the scopes. An endpoint's
`scopes:` (4.1) must all be held, compared whole and with case. `fortis.security.testing` (LR 14) gives a test an
issuer of its own on its loopback network, signing with the kit's fixed test keys or, for EdDSA, keys it makes.

### 8.3 Hardening

HTTP clients verify TLS, limit redirects, bodies and time and the connections they keep, and enforce egress policy: `fortis.http.client` does the first five by default (4.6, 4.6.1). Its egress policy is its `Network`'s: one that `allowHosts` narrowed reaches only the hosts it names (2.2, X-1359), a test's reaches loopback only (X-940), and any other reaches every host. A mailer verifies the server's certificate, upgrades with STARTTLS or uses TLS from the first byte unless told `Plain`, never logs in without TLS, and writes every header itself (4.7). Templates escape by context. XML external entities are disabled; decompression is bounded. All parsers have quotas. Inspection and agent endpoints bind locally by default and need explicit configuration in production.

### 8.4 Sign-in through OpenID Connect (1.1; X-1418, for review)

`fortis.security.openid` signs people in through an OpenID Connect issuer by the authorisation code flow with PKCE
(OpenID Connect Core 1.0, 3.1; RFC 7636). It requires the data kit, as `fortis.security.sessions` does, and builds
on 8.2's `Issuer`. `OpenIdProvider.create(issuer, database, clientId, clientSecret, site, scopes, algorithms)` makes
the application a client of the issuer: `site` is the application's public origin (`https://` and a host, with a
port or not, or `http://` and a loopback host, nothing after it), configuration and never the request's `Host`;
`scopes` must hold `openid` and only scope tokens (default `openid`, `email`, `profile`); `algorithms` (default
RS256) are narrowed to the issuer's `id_token_signing_alg_values_supported` when it lists them, never HMAC. It fails
`auth.client` for a blank client ID, a site that is no origin, scopes or algorithms that cannot be used, metadata
without an authorisation or token endpoint, PKCE methods listed without `S256`, or client authentication methods
listed with neither `client_secret_basic` nor `client_secret_post` (`client_secret_basic` is used unless only the
other is listed); and `network.not_allowed` with the host when the issuer's client may not reach the token endpoint,
checked against its list with nothing sent. `createTable(editable conn)` creates `fortis_openid_flows`, a STRICT
table of sign-ins in progress: the SHA-256 of the state (the key) and of the binding value, the nonce, the PKCE
verifier, the issuer, the client ID, the redirect URI, `next`, the SHA-256 of the session identifier or null, and the
expiry in Unix seconds.

The program writes two handlers. `begin(request, returnTo, next)` draws a state, a nonce and a PKCE verifier, each 32
bytes from the operating system in unpadded base64url; keeps the value of the request's one `__Host-fortis-openid`
cookie of that form, or draws a new one, so that a second click of "sign in" does not spoil the first, and sets the
cookie with it every time (`HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=600`), so that it lives as long as this
flow (D-3146); deletes the expired flows and records this one for 10 minutes by the application's clock,
in one write transaction; and answers 303 to the authorisation endpoint with `response_type=code`, `client_id`,
`redirect_uri` (`site` joined with `returnTo`), `scope`, `state`, `nonce`, `code_challenge` and
`code_challenge_method=S256`, percent-encoded with RFC 3986's unreserved characters kept, after the endpoint's own
query when it has one. `next` is kept when it is a local path and dropped otherwise. `Page` is "a whole HTML document,
a local 303 redirect, or the kit's redirect to an issuer"; only `begin` and `signOut` make the third kind, from the
metadata `main` fetched, so a program's own code still cannot send a browser to another site (4.1).

`complete(request)` reads the request's `code`, `state`, `iss` and `error` itself (a page route ignores query keys
it does not declare), and refuses each step on its own, as `auth.sign_in` (`SignInFailed`) with the reason given:
(1) `state` once and of `begin`'s form, else `auth.state`; (2) in one write transaction the flow whose key is the
state's SHA-256 is read and deleted, so a state completes at most once: none, or past its expiry, is `auth.state`;
(3) the request carries exactly one binding cookie whose SHA-256 equals the flow's, compared in constant time, else
`auth.state`, so a return link carrying someone else's code and state fails in the victim's browser; (4) the flow's
issuer and client are this provider's, its redirect URI without its query or fragment (D-2876) is `site` joined with
this request's path, and each key of that URI's own query has exactly its values there in this request's query,
which the issuer keeps while it appends its own (RFC 6749 3.1.2; D-3146), else `auth.state`, so a flow begun for linking cannot complete as a sign-in, or one begun with another provider here;
(5) when the flow names a session, the request's session is that one, else `auth.state`; (6) `error`:
`access_denied` is `auth.cancelled` (`SignInCancelled`), any other is `auth.provider`; (7) `iss` (RFC 9207), when
present, is the issuer's identifier, and present when the metadata promised it, else `auth.issuer`; (8) `code` once,
of 1 to 2048 visible ASCII characters, else `auth.provider`; (9) the token request: a `POST` of
`grant_type=authorization_code`, `code`, `redirect_uri` and `code_verifier` with the client's authentication, through
the issuer's client, no redirect followed, at most 64 KiB read; anything but 200 with a JSON object holding a string
`id_token` and a `token_type` of `Bearer` in any case is `auth.provider`, and a refusal of the client is its code; the
access and refresh tokens are discarded unread; (10) the ID token: 8.2's checks with the provider's algorithms and the
issuer's keys (the key set refreshed first as for an access token), up to 16 KiB, a `typ` of `JWT` when present, the
client ID as the audience; then `azp`, when present, is the client ID and is present when `aud` names another,
`auth.audience`; `iat` is an integer no later than now plus 60 seconds, `auth.claims`; `nonce` equals the flow's,
compared in constant time, `auth.nonce`; `sub` is a string of 1 to 255 characters, `auth.claims`. For the issuer
`https://accounts.google.com` alone, an `iss` of `accounts.google.com` is accepted too, as Google documents. Now is
the application's clock. It returns a `SignIn`: the issuer, the subject (together the person's identity at that
issuer, which never changes), the verified `claims`, and `next`; `verifiedEmail()` is the `email` claim when
`email_verified` is `true`, else null. The program maps the claims to its caller and calls `request.session.start`,
as after a password; `auth:`, `who`, CSRF, rotation, expiry and revocation are the session's, unchanged. The kit never
links an issuer's account to an existing one by itself, nor by email: linking is a handler of the program's, begun
with `POST` in the signed-in session that the flow then requires.

`signOut(then)` is a 303 to the issuer's end-session endpoint with `client_id` and `post_logout_redirect_uri` (`site`
joined with `then`; RP-Initiated Logout 1.0), or to `then` when the metadata names none; the program ends its own
session first. A refusal of `complete` writes the request's `warn` record `sign-in refused`, whose `reason` field is
the step's code, and the program's handler maps the two declared errors with `failures:`. No verifier, code, token or
client secret reaches a record, a response, a page or a failure, and no state, nonce or binding value reaches one
either, but for the two places the protocol puts them (D-2877): `begin`'s 303 to the issuer, whose `Location` carries
the state and the nonce, and its `Set-Cookie`, which carries the binding value to the browser that began; the client
secret goes only into the token request. A test plays the browser with `fortis.security.testing`'s `signIn` and `declineSignIn`.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-08-01 | Security adapters MUST be maintained, reviewed and version-pinned. | Inventory/review/security suite. | SEC-001 |
| PLAT-08-02 | The underlying value of a `Secret[T]` MUST leave only through `reveal` with capability or `declassify` with a registered sanitiser; its display MUST be the fingerprint; it MUST NOT be encodable or capturable, directly or nested. | Display/codec/capture compile-fail incl. nested; audit tests. |
| PLAT-08-03 | Identity MUST NOT substitute for object/tenant authorisation. | Cross-tenant/escalation tests. | SEC-003 |
| PLAT-08-04 | Untrusted inputs MUST have bounded processing. | Fuzz/resource-exhaustion suite. | SEC-004 |
| PLAT-08-05 | Debug and agent interfaces MUST be authenticated and capability-restricted. | Exposure/privilege tests. | SEC-005, NFR-024 |
| PLAT-08-06 | (1.1; X-1418, for review) A sign-in MUST complete only in the browser that began it, once, within its lifetime, with the issuer, client, route and session it began with, and only with an ID token whose signature, algorithm, issuer, audience, authorised party, times and nonce hold; no token, code or secret may reach a record, response or failure, nor a state, nonce or binding value but in `begin`'s redirect to the issuer and its binding cookie (D-2877). | `tests/cases/auth/openid.json` in both languages; `conformance/programs/exec_x1418_openid_signin.ft` on every backend. |  |
| PLAT-08-07 | (1.1; X-1417, for review) A token from an issuer MUST verify only with a usable key of that issuer's current set, by an allowed asymmetric algorithm, for the verifier's audience; an endpoint's `scopes:` MUST all be held by the credential, else 403 naming them. | `tests/cases/auth/discovery.json`, `jwks.json`, `rotation.json`, `tokens.json` and `tests/cases/http/scopes.json` in both languages; `conformance/programs/exec_x1417_issuer_tokens.ft` on every backend. |  |

---

## 9. Packages, scaffolds and supply chain

This section defines how Fortis code is distributed and reused: packages, their identity and locking, the registry, and scaffolds that generate project and feature code. A library author publishes a package; an application depends on it by name and version and builds offline from a lockfile.

### 9.1 Package model

A package is the distributable unit named in `project.yaml` (`name: acme.billing`). Its public surface is the set of modules listed under `exports:`; `export` declarations in other modules are visible only within the package. Identity is registry, namespace, name, version and content digest. Two incompatible versions of one package have distinct nominal types.

```yaml
schema: fortis.project/v1
name: acme.billing
version: 1.4.0
exports: [billing, billing.invoices, billing.money]
entry: billing.main          # applications only
dependencies:
  fortis: "1.0"
  acme.ledger: "2.1.3"
```

The manifest keys are those of LR 4.1. Dependencies use exact versions from sibling directories; standard kits remain modules of `fortis` (X-1077, X-1080). The registry's `language:` and `compatibility_set:` keys, version ranges and registry identity arrive in v1.4. They are not keys or requirements of the current manifest.

In v0.2 a package may record its lint settings in `project.yaml`:

```yaml
lint:
  level: strict
  enable: [no-local-mutation]
```

`level` is `baseline` or `strict`; when absent it is `baseline`. `enable` is a list of opt-in
lint names, currently `no-local-mutation`; when absent it is empty. Unknown lint keys or names and
wrong value types refuse the manifest with `E-NAM-001`, naming the setting. An absent `lint` section
keeps the defaults. Lints do not alter typing or disable language checks.

`check`, `test`, `run` and `build`, in both toolchains, and the editor service read these settings.
Explicit `--lint-level` replaces the file's level for that command; explicit `--lint` replaces its
opt-in list. These overrides leave the file unchanged (integrator decision X-825 for the owner's
review, v0.2 R27). Settings apply to every module of that package, including `tests/`; v0.2 has no
per-module settings (integrator decision X-826 for the owner's review). Each dependency retains its
own settings. The editor reads the project settings when it opens the package.

A package declares what it contains: library modules, contracts, adapters (with trusted Rust), declarative-head schemas, scaffolds, tests, docs, skills. A lockfile pins every transitive package, feature, native crate, compiler compatibility and provenance record. Vendored, offline builds are required.

### 9.2 Registry and build safety

Registry operations authenticate, checksum, and check archive path/symlink/size safety, signatures, provenance, revocation and licences. A signature proves origin, not semantics.

Install-time and build-time execution of **package-supplied** code is not supported in version 1: a package that contains a Cargo build script or any executable generator of its own is rejected at install. This is distinct from **compiler-owned declarative elaboration**: declaration heads, codecs, DI constructors and scaffold templates are expanded by the toolchain from data (schemas, YAML manifests, templates) that packages supply; packages supply data, never code that runs during install or build. Runtime and FFI crates needed by `fortis` ship vendored and prebuilt per tier-1 target. Sandboxed build scripts are a later deliverable listed in the Delivery Programme.

### 9.3 Scaffolds

Scaffolds are project, feature or component blueprints with a YAML manifest declaring typed parameters, dependencies, provided and required interfaces, generated files, conflicts and verification. `plan` returns a semantic diff; `apply` is bound to the workspace hash and atomic; `verify` runs check, contracts, tests and schemas. Repeated application is idempotent or creates a distinct named instance. Provenance records template version, parameters and generated symbols.

Upgrade in version 1 compares the content hash of each generated file with the hash recorded at generation. Unchanged files are replaced; changed files are left untouched and listed in a conflict report with the new version placed alongside (`file.ft.new`). There is no semantic three-way merge. A starter's `AGENTS.md` holds the generated part for the starter it writes; an upgrade compares only the text outside that part with the starter's, and generates the part again (X-1416, for review).

Official scaffolds: library, CLI, HTTP API, SSR app, SPA/PWA app, worker, scheduler, event consumer, PostgreSQL, SQLite, cache, authentication, API client (Swift/Kotlin/TS), telemetry/archive, desktop host.

### 9.4 Supported combinations

The scaffold option matrix is published machine-readably in three classes: **full** (every combination integration-tested), **representative** (a named subset tested, others compile-checked), **unsupported** (rejected by `plan`). "Every combination tested" is not claimed.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-09-01 | Packages and toolchains MUST be content-locked and build offline. | Clean vendored rebuild. | PKG-001 |
| PLAT-09-02 | Install and build MUST NOT execute package code; build scripts MUST be rejected. | Malicious package tests. | PKG-002, CMP-006 |
| PLAT-09-03 | Package public surface MUST be the `exports:` module list. | Visibility corpus. | new (G-02) |
| PLAT-09-04 | Scaffolds MUST plan/apply/verify atomically with provenance. | Rollback/stale-workspace tests. | SCF-001 |
| PLAT-09-05 | Upgrade MUST replace only unmodified files and report every diverged file. | Hash-diverged corpus. | SCF-002 |
| PLAT-09-06 | The scaffold matrix MUST be published in full/representative/unsupported classes. | Matrix evidence. | SCF-003 |

---

## 10. Configuration and deployment

Project configuration is typed YAML that selects runtime mechanisms, providers, destinations and deployment values. It never changes what source means. This section defines the layering rules, waivers, versioned public schemas and the contents of a deployment bundle.

### 10.1 Configuration

Configuration is an ordinary class, loaded once in `main` through capabilities and passed as a value; there is no global configuration and no ambient `env()`. Nested sections are ordinary classes too, so every field has a type, a default and a name a reviewer can find.

```fortis
// illustrative
export class ListenConfig derive Default {
  export host: String = "127.0.0.1"
  export port: Int<1..65535> = 8080
}
export class DatabaseConfig {
  export url: Secret[Url]
  export poolSize: Int<1..64> = 10
}
export class HttpConfig derive Default {
  export requestTimeout: Duration = 30s
  export corsOrigins: List[Url] = List.of()
}
export class AppConfig {
  export stage: Stage = Stage.Development
  export debug: Bool = false
  export listen: ListenConfig = ListenConfig.default()
  export database: DatabaseConfig
  export http: HttpConfig = HttpConfig.default()
}
```

Inside `main`, which declares the `Environment` and `FileSystem` capabilities and the arguments as its parameters:

```fortis
// illustrative
let config: AppConfig = Config.load(environment, fileSystem, args) or fail
```

**Layers**, lowest to highest precedence: field defaults; `config/base.yaml` then `config/<stage>.yaml`, where `<stage>` is the environment variable `FORTIS_STAGE` (default `development`), read before anything else; a `.env` file in the project root; the process environment; the command-line arguments passed to `load`. Values merge leaf by leaf (a later layer replaces a field, never a whole section); a null in a file means "unset, use the lower layer"; a key appearing twice in one source is an error.

**Keys** map mechanically: `database.poolSize` is `database.pool_size` in a file, `APP__DATABASE__POOL_SIZE` in the environment and `.env`, `--database.pool-size` on the command line. A key names one field, so two fields of one class whose keys are spelt alike (`poolSize` and `pool_size`) make it no configuration class: `Config.load` of it is `E-TYP-040` (D-1137). The loader reads only environment variables under the `APP__` prefix (the application may choose another prefix at `load`), so inherited variables such as `PATH` are ignored; a prefixed variable, a file key or a command-line flag that names no field is a load failure naming the key. A required field with no value is a load failure; a value outside its refinement is a load failure with the compiler's refinement diagnostic. The loader keeps per-field provenance (`config.origin(field)`).

**Security rules the loader enforces:**

- A `Secret[T]` field may be sourced from `.env`, the environment or a secret-provider reference (`ref:vault:prod/db`); a config file may hold only a reference for it, never a literal.
- A non-secret string or `Url` value that carries credentials (userinfo in a URL, `scheme://…@`, anywhere in the value, where a URL ends at white space; or a field or variable whose name, split on case changes and underscores and compared case-insensitively, contains the word `password`, `secret`, `token`, `key`, `credential` or `dsn`, so `apiKey` and `API_KEY` both match) is a load failure unless the field is `Secret[T]`. The name check is a backstop, not a classification: credential-bearing configuration must be declared `Secret`.
- A `Secret[T]` field is never read from the command line; a flag naming one is a load failure, because argv is visible to every process on the host.
- `Environment.get(name)` on the capability returns `Secret[String]?`, never a plain `String`, so a variable read outside the loader is a secret until revealed; `Config.load` unwraps a variable only into a non-secret field whose name passes the check above.
- `.env` is read only when the stage is `development` or `test`; in any other stage its presence is a startup error. A world-readable `.env` is refused on POSIX hosts: one that every user can read, the file having the world-read bit and every directory from the file system's root down to it the world-search bit (X-943). So a `.env` inside a root that only its owner can enter, as a test's file system is (Language Reference 14), is read, and a test can load the secrets its configuration needs from a `.env` it writes (D-1058). The development
root a backend makes when `FORTIS_DEV_ROOT` is unset or empty is likewise a fresh directory that only its owner can
enter (mode 0700 on POSIX), on every backend, so a `.env` a program writes there is read too (D-1297). Its parent is
`TMPDIR` when set and non-empty, otherwise the platform's temporary directory (`/tmp` on POSIX). Its name is
`fortis-dev-` followed by an unpredictable suffix, created exclusively, retrying occupied names; no existing entry
is adopted. If that parent cannot hold the directory, no other parent is tried and the file system has no root:
every operation fails `fs.outside_root` (D-1300). A non-empty `FORTIS_DEV_ROOT` must name an existing directory,
absolute or relative, or a link to one. A missing path, a file or a dangling link gives no root and creates nothing;
an explicitly supplied directory is never removed by the runtime (D-1301). A root the run made is removed with
everything in it when the run ends, however it ends, on every backend (D-1298), with one exception: the VM and native
code cannot remove it when SIGINT or SIGTERM ends them (D-2110). The interpreter removes it on those signals too, and
then dies of the signal, without a traceback, as the other backends do; no Fortis code runs (D-2109, D-2174).
Every root is fixed when its file system is made: the canonical directory, after its links, that `FORTIS_DEV_ROOT`,
the fresh directory, a test's folder
or `subtree`'s path names then. A root that no longer resolves to itself, because a link was put in its own path, has
no directory: every operation fails `fs.outside_root` (X-1238). Every `FileSystem` operation, and every read through a
`FileSystem` (`Config.load`'s layers, `Tls.load`), first resolves its path below the root as before, then opens it
without following any symbolic link: from `/`, one name at a time, each a directory and none a link, through handles
held open, with no-follow on the last name. A link another process swaps into the path between the check and the open
is therefore refused with `fs.outside_root`, never followed, and nothing is read, written, truncated or made outside
the root (D-1305, X-1238). No open waits on what it finds, and each takes only the kind it expects: a read takes a
regular file (otherwise `fs.not_a_file`), and a write opens without blocking and takes a regular file, truncating it
only after that check, so a named pipe, a device, a socket or a directory is the write's `fs.not_found` and keeps what
it holds (D-2103, X-1324). A path is names below the root on the host's own path forms: one with a root, a drive or a
share of its own (`/a`; on Windows also `\a`, `Z:a`, `Z:\a`, `\\server\share`) is `fs.outside_root` before it is
joined to the root (D-2104). The standard libraries open relative to a handle only through `/proc/self/fd` on Linux
(Rust), `O_NOFOLLOW_ANY` on macOS (Rust) and `dir_fd` on POSIX (Python). Windows has none of these, so there the walk
goes from the root of the path's volume by name, and holds every directory on the way open until the operation ends:
each is opened as itself, never what a reparse point names, and shared without deletion, so while it is held no
other process can rename it, remove it or put a link in its place. A reparse point that names another entry (a name
surrogate: a symbolic link, a junction, a mount point) is refused with `fs.outside_root`; any other (a cloud file's
placeholder, a deduplicated or compressed file) is the file or directory it is, and a last name of that kind is opened
again through its filter while the first handle keeps its path (D-2108). The last name is opened as itself, shared
for reading and writing but not for deletion. A volume is a drive or a share in any spelling (`\\.\C:` is
`\\?\C:`); any other device path leaves the root (D-2105). After the last open
every held directory is checked again, through its handle and at its path, and a file being written is truncated only
after that check passes, so a junction made during the open is refused too (D-1783, X-1233). A junction made on the
last, empty directory and removed again between the open and that check is not seen (D-1793). On a host with none of
these opens, every `FileSystem` operation is a loud refusal, the dynamic-check exit naming D-1783, rather than an open
that could follow a link (X-1239).
- `Secret[T]` is not `Encodable` and not capturable, and its `Displayable` rendering is a fingerprint that reveals nothing: `${secret}` shows `Secret(` and eight hexadecimal digits of a hash keyed once per process, never the value, so within one run a secret always shows the same digits, in every task and log record, and another run shows others (`Secret(80bed5c1)`); the fingerprint, `reveal(secret, caps.secrets)` and `declassify` (8.1) are the only three ways anything derived from a secret reaches a non-secret value.
- Reading the environment needs the `Environment` capability, which only `main` creates, so no library reads variables behind the application's back.
- Defaults fail closed: `debug: false`, loopback listen address, TLS verification on, empty CORS origins.

**What v0.3 loads** (R8, X-905; integrator's reading for the owner's review). `Config.load[T]` is in `fortis.config` (Language Reference 15). Its type argument is the annotation of the binding the call initialises, so `main` writes `let config: AppConfig = Config.load(environment, files, args) or fail`. `T` is a class whose fields are each `Bool`, an integer type (a range refinement allowed), `String` (a `scalars:` refinement allowed), `Secret[String]`, an optional of these, or a nested configuration class; `Url`, `Duration`, enumerations and lists wait for a later release. The files are read below the `FileSystem` passed in, which is the project root: `config/base.yaml`, `config/<stage>.yaml` and `.env`, each skipped when absent. A stage name is `[a-z][a-z0-9_-]*`. A configuration file is a YAML subset: nested `key: value` mappings indented with spaces, plain, single- and double-quoted scalars (`\\`, `\"`, `\n` and `\t` escapes), `null` and `~`, and `#` comments; sequences, flow collections, anchors, tags and block scalars are refused. An integer or a boolean must be unquoted. `.env` holds `NAME=value` lines and `#` comments; one pair of matching quotes around a value is removed, and names without the `APP__` prefix are ignored. An argument is `--key=value`, or `--key` followed by its value. A secret in a configuration file is refused even as a reference, since v0.3 has no secret provider. A nested section is built from its own fields' initialisers when any layer sets one of its keys; otherwise it takes the initialiser of the field that holds it, if that field has one. The loader reads the layers in order and stops at the first failure. That failure is one of `config.unknown_key`, `config.missing`, `config.invalid` (a wrong form, a value outside the refinement, a section given a value or a value given a section, a bad stage name), `config.secret_source`, `config.credential`, `config.duplicate`, `config.syntax` or `config.env_file`. Its payload is the key (as written for a key that names no field, otherwise the field's path), the layer that supplied it (`config/base.yaml`, `.env`, `environment`, `arguments`), which is the per-field provenance a report shows, and a fixed reason such as `is outside 1..65535`. It never holds any part of a value. The library's test table, `tests/cases/config/loader.json`, is the reference for every backend.

The v0.5 host reads its recognised `OTEL_` variables independently of `Config.load` (6.6).
`Config.load` still cannot load `Duration` or lists: construct `HttpLimits` and `Rate` with positive
durations in startup code, and construct `trustedProxies` from configured strings. Passing these types
to `run` does not extend the configuration loader's accepted field types. A native binary needs a
base image compatible with the build machine's C library, or a static build. From v1.0.1 two Alpine images for x86-64, and from v1.1.0 for ARM64
too, give the second: `fortis`, the toolchain, whose native build is a static executable, and `fortis-runtime`, to run it
(X-1361, X-1368, for review). A command that writes a container image itself moves to v1.5.

Aspect arguments are compile-time constants, so a route's `limits:` is a fixed ceiling on the endpoint; values that vary per stage (ports, timeouts, origins, rate limits) are configuration applied server-wide through `run(limits:)` or `start(limits:)`, never above the endpoint's ceiling (4.1; X-1041, X-1042).

### 10.2 Public schemas

Versioned public schemas: APIs (OpenAPI), observations, jobs, component state, DI manifest, agent protocol, package manifests, evidence. Internal IR and bytecode are compiler-version-specific. The JSON Schemas are planned deliverables tracked in the Delivery Programme; they validate shape, and the compiler validates semantics.

### 10.3 Deployment bundle

A bundle contains the native binary, assets, configuration schema, OpenAPI document, migration plan, SBOM, provenance and verification evidence, plus health/readiness contracts, graceful shutdown and resource limits. Containers are optional packaging.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-10-01 | Configuration MUST be strict, typed, deterministic and provenance-tracked. | Duplicate/unknown/layer tests. | CFG-001 |
| PLAT-10-02 | Reload MUST be atomic and remain within compiled contracts. | Concurrent/invalid-plan tests. | CFG-002 |
| PLAT-10-03 | Selectors and waivers MUST NOT weaken guarantees; soundness MUST have no waiver. | Rename/expiry/policy tests. | CFG-003 |
| PLAT-10-04 | Persisted and wire schemas MUST have explicit compatibility rules. | Old/new decoder suite. | SCH-001 |
| PLAT-10-05 | Release bundles MUST carry deployment, schema, security and evidence manifests. | Clean deployment and rollback exercise. | DEP-001 |
| PLAT-10-06 | Configuration MUST be loaded through capabilities into a typed class with the layering, key mapping and secret rules of 10.1; a literal secret in a config file or an unknown key MUST fail the load. | Loader corpus; secret-in-file negative tests. | new |

---

## 11. Developer tooling

Developer tooling is the development VM with hot reload, the REPL, replay, the language daemon, the agent protocol, browser testing and the dashboard: toolchain components, not a kit (Programme PROG-PRD-38); what a program sees of them is the `explore` head (1.2). A developer or an agent uses it to edit, check and run a Fortis program with sub-second feedback; production binaries never include it.

### 11.1 Development VM

The VM executes checked IR with source, contract and provenance metadata. It may use tagged values and reference counts internally but never changes source semantics or accepts invalid code. The standard library is implemented once (Rust adapters plus Fortis source); the VM calls it as intrinsics, so VM/native parity applies to the Fortis-source parts. A missing development adapter is an explicit unsupported-capability error.

### 11.2 Reload policy

A reload compiles the edited source into a new **generation**: a checked, validated program whose declarations keep
**identities** across edits. A function is identified by its qualified name. A lambda inherits the identity of the
previous generation's lambda of the same parent with the same structure (environment and body, its own lambdas
included), or with a unique environment. An ambiguous correspondence is a removal and an addition, never a rematch.
Each change between the generations is classified. A **compatible edit** changes only non-generic function bodies
(the exported summary, meaning signature, effects, allocation summary and obligations, and every closure
environment layout unchanged) or adds declarations. Genericity is declared: a body under type parameters is generic
even when no parameter survives in its IR. Every other change is incompatible: a summary, an environment, a
layout, a generic body, a constant, a removal, a method's implementation, or anything the DI elaborator generated.

Generations are pinned per root invocation (a request, a job run, a REPL evaluation, and every task it launches or
detaches): a frame started on generation *n* calls generation *n* code until it completes, so one operation never
mixes two versions. New root invocations use the newest generation. Closures, function values and unstarted
futures carry their function's identity and deep fingerprint (summary, environment, and the layouts of what they
mention), not their generation. A frame resolves them in its own generation, and one that does not resolve is a
version conflict: the invocation ends, runs none of the stale code, and its scope restarts. A root invocation's
result, and a detached task's, is destroyed by the generation that made it.

A compatible reload restarts nothing for its changes: every scope's state is carried as it is (the caps below may
still evict). An incompatible edit restarts, with an explanation, each **affected scope**:

- **dependency**: the changed declaration is in what the scope's factory and handlers reach (calls, dispatch,
  values, lambdas, constants and their initializers, types mentioned), in either generation;
- **state**: the state may hold a value the new generation cannot use (a type it reaches through fields, payloads,
  implementors, captures, future arguments or failures, with type arguments substituted, changed or was removed);
- **entry**: the scope's factory no longer accepts its recorded arguments, so it stops.

Additions restart nothing, but an old invocation that could meet a new value through the state's interior mutability
(a `Mutex`) is cancelled (**old reader**). A restart signals the scope's tasks, drains them without advancing time,
releases the old state on the generation it was valid in, installs the new generation and rebuilds the state there.
A task that cannot finish without time stalls the drain: the scope stops, and its state is kept, pinning its
generation, until the task finishes. The explanation names the rule, the change, and the path from the scope's state or entry point to the
changed declaration.

Old generations are reclaimed when no task and no stalled scope's kept state references them; carried scope
state, code values and completed tasks pin nothing. A **generation cap** (live generations) and a **memory cap**
(the old generations' IR bytes) evict the oldest generation an eviction can free, by restarting the scopes with
invocations on it. A reload is rejected (**bounded admission**) when its drain stalls past a cap, when kept state
pins generations no eviction can free, or when old readers did not drain. Browser DOM state is outside VM parity.

### 11.3 REPL and replay

The REPL has typed cells; redefining a binding uses versioned reload and cannot change a binding's type silently. Replay modes state their fidelity: input-only, controlled-environment, controlled-scheduler, snapshot-inspection. Clock, random, network, filesystem and context adapters are the replayable boundaries; external processes and databases are not rewound. Recordings pin build, configuration, schema and privacy policy.

### 11.4 Agent protocol

Versioned JSON-RPC over stdio or a local socket; authenticated HTTP and an MCP adapter expose the same services. Read operations: workspace snapshot; symbol search and inspect; type/effect/ownership explain; contract origins; DI plan, live and history; test coverage and findings; telemetry plan preview; generated-source mapping. Write/run operations: scaffold plan/apply/upgrade; atomic semantic edit bound to the workspace hash; format and check; selected tests, fuzz, mutation, benchmarks, browser runs; explore/replay/promote; native build; evidence verification. Every operation states capabilities, snapshot, budget and idempotency. Runs return a job ID and structured progress. Permissions separate explanation, code change, command execution, secrets and deployment; skill prose cannot override them.

**Agent briefing** (X-1416, for review). A package's `AGENTS.md` may hold a part generated from the checked package, between a line `<!-- BEGIN fortis agents v1 ... -->` and a line `<!-- END fortis agents -->`: what the package is and the authority it takes; its routes with their `auth:` rule as written, `scopes:`, caller, parameters, answers and `failures:`; the coercions at its boundaries, a route's and a job's; its jobs and schedules with when each runs, its payload, its `retry:` and its failures; its errors; its modules with their documentation summaries and authority; its checked architecture; the observation schemas its `/metrics` counts; and the commands to run. Each fact is one the toolchain's other tools state, from the same derivation (`fortis doc --model`, the route table and its coerced parameters that `fortis openapi` reads, `fortis view --architecture`, and `fortis metrics --definitions`, which also names the head's jobs). A part describes one `application` head: a package that declares several names it with `--application NAME`, as `fortis openapi` does, and the part's commands carry the option. The state's authority is what its type holds, and only a route or job that is a method of the state's type reaches it. `fortis agents DIR` prints the part and `--section NAME` one section whole, past its table's row cap; each checks the package first; `--check` compares the file's part with it and exits 1 when they differ, when the file has no part, or when its markers are malformed or the file is one `--write` refuses (a link, not a regular file, not UTF-8), and 3 when it cannot read it; a row past a table's cap is not in the part, so a change to it alone leaves the part current; `--write` writes it. None of them reads or changes the rest of the file, none starts a process or opens a connection, and no other command reads `AGENTS.md`. The part is at most 16 KiB and holds no line number, count, version or date, so it changes only when a fact it states changes; the part of a package named N is the part of one named `starter` with every `starter` replaced by N. The MCP server's `agents` tool gives the same part, from the code as it is now. The agent skill reads and checks the part and never writes it (PROG-SEC-02). The command's name, the part's place in `AGENTS.md` between its markers, that a person and never an agent writes it, and that every starter ships its part are the owner's decisions of 9 December.

CLI exit codes: 0 success; 1 user diagnostics or test failure; 2 invalid invocation or configuration shape; 3 infrastructure or dependency unavailable; 4 internal tool defect; 5 cancelled.

### 11.5 Browser testing and dashboard

Browser tests use real Chromium, Firefox and WebKit behind a pinned driver adapter (Playwright initially) with role/label locators, auto-waiting and isolated contexts; failure bundles include screenshots, DOM and accessibility snapshots, console and network logs, backend traces and clock controls. Browser binaries are installed explicitly and cached; nothing downloads silently.

The dashboard shows routes and OpenAPI, component and resource state, DI provenance, query and migration plans, traces, captures and projections, findings and replay, tasks and contract explanations. It is a client of the same authenticated APIs as agents. Development binds locally; production requires explicit access configuration.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-11-01 | The VM MUST share checked semantics with native; the standard library MUST be implemented once. | Differential and negative corpus. | restates PROG-VM-01 for developer tooling |
| PLAT-11-02 | Compatible edits (unchanged summary and layouts) MUST reload without restarting unrelated scopes. | Active frame/future tests: `conformance/reload` isolation, migration and classification (SP-07). | VM-002 |
| PLAT-11-03 | Incompatible edits MUST restart the affected scope with an explanation. | Layout/effect/provider change tests: `conformance/reload` restart and explanation checks (SP-07). | VM-003 |
| PLAT-11-04 | Generations MUST be pinned per root invocation and later reclaimed. | Mixed-generation and soak tests: `conformance/reload` retention and soak checks (SP-07). | VM-004 |
| PLAT-11-05 | Replay MUST disclose uncontrolled boundaries. | Mixed real/mock fixtures. | VM-005 |
| PLAT-11-06 | Human and agent tools MUST share semantic and evidence services. | Cross-surface consistency tests. | AGT-001 |
| PLAT-11-07 | Agent edits MUST be atomic and snapshot-bound. | Concurrent/stale edit tests. | AGT-002 |
| PLAT-11-08 | Browser tests MUST be isolated, safe and evidence-producing. | Session/external-effect tests. | TST-005 |

---

## 12. Standard contracts

Named contracts are conjunctions of exactly these elements, and nothing else: the modifiers `pure`, `noalloc`, `async`, `try`, `recovers`; `forbids <effect>` over the eight core effects; `requires capability X`; and `excludes capability X` (the function may not take a parameter of that capability type and may not call, directly or through callees, a function that requires it; the check is transitive over summaries). A contract subtracts; anything a kit wants to *do* around a function (check authorisation, map failures, attach a schema, enforce limits) is an aspect, and anything it wants to check about a declaration that is not function-shaped is a head validator. Contracts are declared with the `contract` head and applied by name in the modifier position of a function head (`export PublicApi async try func …`). Carrying a contract's name does not satisfy it; the checker verifies every predicate.

```fortis
// accept
contract FastCalculation {
  pure
  noalloc
}

contract PublicApi {
  excludes capability RawSql
  forbids recovers
}

contract DatabaseOnly {
  excludes capability Network
  excludes capability Process
}
```

| Contract | Expansion |
|---|---|
| `PureCalculation` | `pure` |
| `FastCalculation` | `pure noalloc` |
| `PublicApi` | `excludes capability RawSql`, `forbids recovers`; the `http` aspects `needs PublicApi` and themselves supply authorisation, limits, the status map and the `HttpRequest` observation |
| `BusinessOperation` | `excludes capability RawSql`, `forbids recovers`; the observation schema is attached with `@observe(Schema)`, whose required fields include the business outcome and denominator |
| `BackgroundJob` | contract part: `requires capability TaskContext`, `forbids recovers`; the policy (payload schema, deadline, idempotency/retry/ack, dead letter, observation) is the `@job(...)` aspect, which `needs BackgroundJob` |
| `DatabaseOnly` | `excludes capability Network`, `excludes capability Process` |
| `DurableAudit` | not a contract: `@audit(Schema)` is a Telemetry aspect whose `after` hook performs an acknowledged persisted write and whose `on failure` re-fails; it `needs` no contract but is rejected on `pure` targets by the ordinary effect rule |
| `NativeAdapter` | not a contract: the `trusted` modifier (Language Reference, Effects and contracts) plus the package validator for adapter metadata (ownership, layout, allocation, cancellation, VM parity adapter) |
| `BrowserAction` | `forbids recovers`; the `action` aspect of the Web UI kit supplies validation, per-action authorisation, revision/idempotency, safe response and resource invalidation |
| `OfflineMutation` | contract part: `excludes capability Network`; the outbox, identity/schema validation, replay/idempotency and the user conflict function are the `@offline(...)` aspect, which `needs OfflineMutation` |
| `ReusableLibrary` | not a contract: a package validator (explicit `exports:`, conformance suite present, documentation for every exported declaration, target support and compatibility baseline declared) |

`Money` lives in the core module `fortis.money`: `Decimal` paired with a `Currency` value carried at run time (`Money.of(Currency.GBP, 10d)`); arithmetic between different currencies fails with `money.currency_mismatch`, arithmetic through named functions (`Money.add`) returning `Outcome`, and explicit versioned rate conversion. There is no operator overloading.

| ID | Requirement | Acceptance evidence | Old ID |
|---|---|---|---|
| PLAT-12-01 | A named contract MUST expand only to modifiers, `forbids <effect>`, `requires capability` and `excludes capability`; every operational or declaration-level requirement MUST be an aspect or a named validator, and the table in 12 MUST be the single authoritative expansion of each name. | Contract-expansion golden tests; validator inventory. |
| PLAT-12-02 | A contract name MUST NOT satisfy a contract; every predicate MUST be checked. | Mis-labelled implementation negative tests. | App. D |

---

## Appendix A. Requirement ID rename table

| Old ID | New ID | Note |
|---|---|---|
| ARC-003 | PLAT-01-03 | |
| MOD-001 | LANG-04-02 (PLAT-01-04 restates it) | |
| STD-001, STD-002 | PLAT-01-01, PLAT-01-05 | |
| ASY-004, ASY-005 | PLAT-02-06, PLAT-02-05 | ASY-001, ASY-002, ASY-003 are LANG-12-03/05 (PLAT-02-01 implements them) |
| APP-001 | PLAT-02-04 | |
| DI-001 … DI-007 | PLAT-03-02 … PLAT-03-07 | |
| API-001 … API-005 | PLAT-04-01, -02, -04, -05, -06 | |
| DAT-001 … DAT-004, JOB-001, CAC-001 | PLAT-05-01 … PLAT-05-07 | |
| OBS-003, OBS-004, OBS-005 | PLAT-06-01, PLAT-06-09, PLAT-06-12 | OBS-001, -002, -006 moved to the Language Reference |
| TEL-001 … TEL-006, FIN-001, FIN-002 | PLAT-06-02 … PLAT-06-11 | |
| WEB-001 … WEB-007 | PLAT-07-02 … PLAT-07-09 | |
| SEC-001 … SEC-005, NFR-024 | PLAT-08-01 … PLAT-08-05 | |
| PKG-001 … PKG-003, SCF-001 … SCF-003, CMP-006 | PLAT-01-02, PLAT-09-01 … PLAT-09-06 | |
| CFG-001 … CFG-003, SCH-001, DEP-001 | PLAT-10-01 … PLAT-10-05 | |
| VM-002 … VM-004, AGT-001, AGT-002, TST-005 | PLAT-11-02 … PLAT-11-08 | VM-001 is PROG-VM-01; VM-005 split (PROG-VM-05 core part) |
| NFR-014 | PROG-NFR-14 (PLAT-01-05 restates it) | |
| Appendix D | section 12 | `FastCalculation` is now `pure noalloc`; `nostate` removed |
