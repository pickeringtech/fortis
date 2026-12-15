//! What the part states, as plain data: each fact read from a derivation another tool already makes (the
//! documentation model of `fortis doc --model`, the typed IR's route table that `fortis openapi` reads, the
//! architecture `fortis view --architecture` prints, the head's counted schemas that `fortis metrics --definitions`
//! names), and nothing that changes on a routine edit: no line number, count of tests, effect, version or date
//! (the design's 3.5). `gather` fills it; `render` writes it.

/// What the package is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    /// an `entry:` whose `main` has no `application` head beside it
    Program,
    /// an `application` head; `page` when a route answers a page (a web app)
    Service { application: String, module: String, page: bool },
    /// no entry
    Library,
}

/// One authority a declaration takes or holds, and the parameter or field that brings it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub name: String,
    pub via: Option<String>,
}

/// One module of `src/` (test modules are not listed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// its qualified name, `notes.main`
    pub name: String,
    /// its path in the package, `main`, `billing.errors`
    pub path: String,
    /// its file, as the package writes it: `src/main.ft`
    pub file: String,
    pub exported: bool,
    /// what the module's `main` takes through its parameters, in their order
    pub main: Vec<String>,
    /// what its other functions and methods take through their parameters and `main` does not, in code point order
    pub takes: Vec<String>,
    /// each type whose fields hold authority, and what they hold, both in code point order
    pub holds: Vec<(String, Vec<String>)>,
    /// its documentation summary
    pub says: Option<String>,
    /// it declares `extend` blocks, whose methods no card describes, so what they take is not stated (D-2842)
    pub extends: bool,
}

impl Module {
    /// Whether any of its declarations takes or holds authority.
    pub fn authority(&self) -> bool {
        !self.main.is_empty() || !self.takes.is_empty() || !self.holds.is_empty()
    }

    /// The module is an `errors` module (`src/errors.ft`, or `src/billing/errors.ft`).
    pub fn errors(&self) -> bool {
        self.path == "errors" || self.path.ends_with(".errors")
    }
}

/// One exported error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: String,
    pub name: String,
    /// its module's qualified name
    pub module: String,
    pub file: String,
    /// whether its module is an `errors` module
    pub in_errors: bool,
    /// its payload's fields and types, `id: Int`
    pub payload: Option<String>,
    pub says: Option<String>,
}

/// One route of the head's `routes:`, in their order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub method: String,
    pub template: String,
    /// as OpenAPI's `operationId` names it: `Notes.add`
    pub handler: String,
    /// the `auth:` rule as written, or None for anyone
    pub auth: Option<String>,
    /// the route's `scopes:`, as written
    pub scopes: Vec<String>,
    /// the handler is a method of the state's type, so it reaches what the state holds
    pub on_state: bool,
    /// the caller type, when the handler takes `who`
    pub caller: Option<String>,
    /// the route's `limits:`, shortened: `body 65536 bytes`, `5s`, `5 per 1min`
    pub limits: Vec<String>,
    /// what it takes, by where each comes from: `path id: Int<1..>`, `body NewNote`, `request`
    pub takes: Vec<String>,
    /// its success statuses with what they carry: `201 Note`, `204`, `200 page, or 303`
    pub answers: String,
    /// the `failures:` map: (the error's name, its status)
    pub failures: Vec<(String, u16)>,
    /// the route answers a page
    pub page: bool,
    /// the route takes a form
    pub form: bool,
}

impl Route {
    /// The route needs a caller: it has `auth:` or `scopes:` (Platform 4.1; X-1417).
    pub fn needs_caller(&self) -> bool {
        self.auth.is_some() || !self.scopes.is_empty()
    }
}

/// A parameter of a route or a job that a coercion turns into another type (LR 8.5; Platform 4.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boundary {
    /// the route (`POST /orders`) or the job
    pub at: String,
    pub parameter: String,
    /// the accepted type, and from where: `body OrderForm`
    pub arrives: String,
    /// the type the handler gets
    pub gets: String,
    /// the coercion's declaration
    pub coercion: String,
    /// its failure set's named kinds
    pub fails: Vec<String>,
    /// the set is open (an `as` conversion's failure, a library's)
    pub open: bool,
    /// a job's parameter, which its run coerces, so a failure is the run's (Platform 5.5); else a route's
    pub job: bool,
}

/// One entry of the head's `jobs:`, in its order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub name: String,
    /// when it runs: `when enqueued: POST /orders`, `every 1h, UTC`, `cron \`0 3 * * *\`, UTC`
    pub runs: String,
    /// its payload type, or None for a schedule
    pub payload: Option<String>,
    /// `retry:` as written and what it means, or `1 attempt`
    pub retry: String,
    /// the named kinds of its failure set
    pub fails: Vec<String>,
    /// the set is open
    pub open: bool,
    /// a method of the state's type, so it reaches what the state holds; a free function reaches no state
    pub on_state: bool,
}

/// The security schemes of the authenticators `main` builds, in the order `fortis openapi` lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// a bearer token: a JWT one when `jwt` (`Jwt.verifier`, `Issuer.verifier` and no `Bearer.*`)
    Bearer { jwt: bool },
    /// an API key in this header
    ApiKey(String),
    /// a session cookie
    Session,
}

/// The checked architecture (`fortis view --architecture`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Architecture {
    pub style: String,
    /// each layer (`domain`, `application`, `adapters`, then `root`) with its modules: (qualified name, the
    /// dependency it comes from, when another package's, and what it holds as `fortis view --architecture` says)
    pub layers: Vec<(String, Vec<(String, Option<String>, Vec<String>)>)>,
    /// each port: its name and module, and its adapters, each a class and its module
    pub ports: Vec<Port>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub module: String,
    pub adapters: Vec<(String, String)>,
}

/// One observation schema the head's `metrics:` counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counted {
    pub schema: String,
    pub version: u32,
    /// its family: `sign_in_attempt_total` (LR 13)
    pub family: String,
    /// its fields with their types, each a label
    pub labels: Vec<(String, String)>,
}

/// The facts of a package's part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub name: String,
    pub edition: u32,
    pub form: Form,
    /// the modules `exports:` names, qualified
    pub exports: Vec<String>,
    /// the entry module, qualified
    pub entry: Option<String>,
    /// the documentation summary of the entry module, or of a library's first exported module
    pub purpose: Option<String>,
    /// the file the purpose is read from: `src/main.ft`
    pub purpose_file: String,
    /// what `main` takes, in parameter order: each authority's type
    pub main_takes: Vec<String>,
    /// `main` takes the command line
    pub main_args: bool,
    /// the head's state type as the head writes it, and the authority its fields hold
    pub state: Option<(String, Vec<Held>)>,
    /// the head's `caller:`
    pub caller: Option<String>,
    pub schemes: Vec<Scheme>,
    /// the package's other `application` heads, each (name, module), when it declares several and this part is one's
    pub others: Vec<(String, String)>,
    pub routes: Vec<Route>,
    /// the kit's routes the head adds: `/health`, `/ready`, `/metrics`
    pub operations: Vec<String>,
    pub boundaries: Vec<Boundary>,
    pub jobs: Vec<Job>,
    pub errors: Vec<Error>,
    pub modules: Vec<Module>,
    pub architecture: Option<Architecture>,
    /// the head lists `metrics:` or serves `/metrics`: its counted schemas
    pub metrics: Option<Vec<Counted>>,
    /// every dependency but `fortis`, with its version
    pub dependencies: Vec<(String, String)>,
    /// the manifest has `specs:`
    pub specs: bool,
}
