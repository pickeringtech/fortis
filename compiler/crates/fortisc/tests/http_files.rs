//! Platform 4.2 (v1.1.0; X-1366): the VM and native code serve an application's files alike. The first row of
//! tests/cases/http/files.json is a program and its folder; every other row sends its requests on one connection and
//! expects exactly its answers: the status, every header but the date, the request's ID and `Connection`, the body, and the
//! route its access record names. The folder is deleted before the first request, so no request reads it, and the native
//! executable serves from a directory of its own. tests/python/http_kit/test_files.py holds the interpreter to the same
//! rows, and fortis-runtime/tests/files.rs the reading of a folder.
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant};

use fortis_testkit::{process, read_cases, Case, Json};

const MANIFEST: &str = "schema: fortis.project/v1\nname: site\nversion: 1.0.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn s<'a>(j: &'a Json, k: &str) -> &'a str {
    j.get(k).and_then(Json::as_str).unwrap_or("")
}

fn list(j: Option<&Json>) -> &[Json] {
    j.and_then(Json::as_arr).map_or(&[], |v| v.as_slice())
}

fn content(given: &Json) -> Vec<u8> {
    if let Some(text) = given.as_str() {
        return text.as_bytes().to_vec();
    }
    if let Some(hex) = given.get("hex").and_then(Json::as_str) {
        return (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    }
    let repeat = given.get("repeat").and_then(Json::as_arr).unwrap();
    repeat[0].as_str().unwrap().repeat(repeat[1].as_i64().unwrap() as usize).into_bytes()
}

fn site_files(site: &Case) -> BTreeMap<String, Vec<u8>> {
    match site.input.get("files") {
        Some(Json::Obj(files)) => files.iter().map(|(p, c)| (p.clone(), content(c))).collect(),
        _ => panic!("the first row is the site"),
    }
}

/// The site in a new directory of this name, which is the native crate's too.
fn write_site(name: &str, site: &Case) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-files-{}", std::process::id())).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let files = site_files(site).into_iter().map(|(p, c)| (format!("public/{p}"), c));
    for (path, data) in files.chain([("project.yaml".into(), MANIFEST.into()), ("src/main.ft".into(), s(&site.input, "program").into())]) {
        let at = dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, data).unwrap();
    }
    dir
}

fn clean(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir(dir.parent().unwrap()); // once the last test has gone
}

fn fortisc(args: &[&str], at: &Path) -> Output {
    process::output_within(Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).arg(at).current_dir(root()), Duration::from_secs(600))
}

struct Served {
    child: Child,
    port: u16,
    err: PathBuf,
}

/// A port that no listener holds and that this process has not given to another of its tests, which run side by side: two
/// that were given one port both started a server, and one of them then asked the other's. It is below the range that the
/// system lends outgoing connections (D-1041); another process may still take it first, and `start` then draws again.
fn free_port() -> u16 {
    static GIVEN: std::sync::Mutex<std::collections::BTreeSet<u16>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut given = GIVEN.lock().unwrap();
    let first = std::process::id() as u64 * 7919;
    let ports = (0..12768).map(|i| 20000 + ((first + i * 31) % 12768) as u16);
    let port = ports.into_iter().find(|p| !given.contains(p) && TcpListener::bind(("127.0.0.1", *p)).is_ok()).expect("a free port from 20000 to 32767");
    given.insert(port);
    port
}

impl Served {
    fn start(mut command: Command, limited: bool, dir: &Path) -> Served {
        for _ in 0..5 {
            let port = free_port();
            let err = dir.join(format!("stderr-{limited}.txt"));
            command.env("APP__PORT", port.to_string()).env("APP__LIMITED", limited.to_string()).stdout(std::process::Stdio::null()).stderr(std::fs::File::create(&err).unwrap());
            let mut child = process::served(&mut command).spawn().unwrap();
            let until = Instant::now() + Duration::from_secs(90);
            loop {
                let ended = child.try_wait().unwrap();
                if ended.is_none() && TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    return Served { child, port, err };
                }
                let said = std::fs::read_to_string(&err).unwrap_or_default();
                if ended.is_some() && said.contains("runtime.port_unavailable") {
                    break;
                }
                assert!(ended.is_none() && Instant::now() < until, "the site did not start: {said}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        panic!("no free port");
    }

    /// The route of the request's access record, which the host writes before it answers.
    fn route(&self, id: &str) -> String {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            for line in std::fs::read_to_string(&self.err).unwrap().lines().filter(|l| l.starts_with('{') && l.contains(id)) {
                if let Some(route) = Json::parse(line).ok().as_ref().and_then(|r| r.get("route")).and_then(Json::as_str) {
                    return route.to_string();
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no access record names {id}");
    }

    fn stop(mut self) -> Option<i32> {
        process::stop(&mut self.child);
        process::wait_within(&mut self.child, Duration::from_secs(60)).and_then(|s| s.code())
    }
}

/// A test that fails leaves no server behind.
impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Answer {
    status: i64,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct Connection {
    out: TcpStream,
    input: BufReader<TcpStream>,
}

impl Connection {
    fn open(port: u16) -> Connection {
        let out = TcpStream::connect(("127.0.0.1", port)).unwrap();
        out.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        Connection { input: BufReader::new(out.try_clone().unwrap()), out }
    }

    fn send(&mut self, request: &Json, id: &str) {
        let mut head = format!("{} {} HTTP/1.1\r\nHost: site.example\r\nX-Request-Id: {id}\r\n", s(request, "method"), s(request, "target"));
        for h in list(request.get("headers")) {
            head += &format!("{}: {}\r\n", h.as_arr().unwrap()[0].as_str().unwrap(), h.as_arr().unwrap()[1].as_str().unwrap());
        }
        let body = request.get("body").and_then(Json::as_str);
        if let Some(b) = body {
            head += &format!("Content-Length: {}\r\n", b.len());
        }
        self.out.write_all(format!("{head}\r\n{}", body.unwrap_or("")).as_bytes()).unwrap();
    }

    fn get(&mut self, target: &str, id: &str) {
        self.send(&Json::parse(&format!("{{\"method\":\"GET\",\"target\":\"{target}\"}}")).unwrap(), id);
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.input.read_line(&mut line).unwrap();
        line.trim_end_matches(['\r', '\n']).to_string()
    }

    fn answer(&mut self, method: &str) -> Answer {
        let first = self.line();
        let status = first.split(' ').nth(1).unwrap_or_else(|| panic!("no answer: {first:?}")).parse().unwrap();
        let mut headers = BTreeMap::new();
        loop {
            let line = self.line();
            let Some((name, value)) = line.split_once(':') else { break };
            let again = headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
            assert!(again.is_none() || name.eq_ignore_ascii_case("connection"), "{name} is sent twice");
        }
        let length = if method == "HEAD" || status == 304 { 0 } else { headers["content-length"].parse().unwrap() };
        let mut body = vec![0; length];
        self.input.read_exact(&mut body).unwrap();
        Answer { status, headers, body }
    }
}

fn check_row(served: &Served, files: &BTreeMap<String, Vec<u8>>, row: &Case, failures: &mut Vec<String>) {
    let mut connection = Connection::open(served.port);
    let requests = list(row.input.get("requests"));
    assert_eq!(requests.len(), row.expect.as_arr().unwrap().len(), "{}", row.name);
    for (i, (request, expect)) in requests.iter().zip(row.expect.as_arr().unwrap()).enumerate() {
        let method = s(request, "method");
        let target: String = s(request, "target").chars().take(60).collect();
        connection.send(request, &format!("{}-{i}", &row.name[..row.name.len().min(50)]));
        let mut got = connection.answer(method);
        let id = got.headers.remove("x-request-id").expect("a request ID");
        for k in ["date", "connection"] {
            got.headers.remove(k);
        }
        let mut wrong = Vec::new();
        let sent = match (expect.get("code").and_then(Json::as_str), expect.get("file").and_then(Json::as_str)) {
            _ if method == "HEAD" => vec![],
            (Some(code), _) => {
                let given = Json::parse(&String::from_utf8_lossy(&got.body)).unwrap_or(Json::Null);
                if s(&given, "code") != code {
                    wrong.push(format!("the code {:?}", s(&given, "code")));
                }
                got.body.clone()
            }
            (_, Some(file)) => files[file].clone(),
            _ => s(expect, "body").as_bytes().to_vec(),
        };
        if expect.get("code").is_some() {
            got.headers.remove("content-length");
        }
        let Some(Json::Obj(wanted)) = expect.get("headers") else { panic!("{}: headers", row.name) };
        let wanted: BTreeMap<String, String> = wanted.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect();
        if Some(got.status) != expect.get("status").and_then(Json::as_i64) {
            wrong.push(format!("the status {}", got.status));
        }
        if got.headers != wanted {
            wrong.push(format!("the headers {:?}", got.headers));
        }
        if got.body != sent {
            wrong.push(format!("a body of {} bytes", got.body.len()));
        }
        let route = served.route(&id);
        if route != s(expect, "route") {
            wrong.push(format!("the route {route}"));
        }
        if !wrong.is_empty() {
            failures.push(format!("{} {i} ({method} {target}): {}", row.name, wrong.join(", ")));
        }
    }
    if row.input.get("close").is_some() {
        let mut rest = Vec::new();
        let _ = connection.input.read_to_end(&mut rest);
        assert!(rest.is_empty(), "{}: the connection goes on", row.name);
    }
}

/// What no row says: slow clients hold nobody else, no series has a path, and a stop waits for a file.
fn check_host(served: Served, large: usize) {
    let mut slow: Vec<Connection> = (0..40).map(|_| Connection::open(served.port)).collect();
    for (i, c) in slow.iter_mut().enumerate() {
        c.get("/large.bin", &format!("slow-{i}"));
    }
    let mut quick = Connection::open(served.port);
    let began = Instant::now();
    for i in 0..20 {
        quick.get(["/app.css", "/count"][i % 2], &format!("quick-{i}"));
        assert_eq!(quick.answer("GET").status, 200);
    }
    assert!(began.elapsed() < Duration::from_secs(20), "slow clients held the others");
    quick.get("/metrics", "metrics");
    let text = String::from_utf8(quick.answer("GET").body).unwrap();
    assert!(text.contains("route=\"files\"") && !text.contains("app.css") && !text.contains("large.bin"), "{text}");
    drop(quick);
    let mut last = slow.pop().unwrap();
    drop(slow);
    // a request answered but not yet read when the host is asked to stop is read whole
    let stopping = std::thread::spawn(move || served.stop());
    std::thread::sleep(Duration::from_millis(500));
    let got = last.answer("GET");
    assert_eq!((got.status, got.body.len()), (200, large));
    drop(last);
    assert_eq!(stopping.join().unwrap(), Some(0), "the exit status after the stop");
}

fn check_backend(name: &str, dir: &Path, rows: &[Case], command: impl Fn() -> Command) {
    let files = site_files(&rows[0]);
    let start = |limited| Served::start(command(), limited, dir);
    let (plain, limited) = (start(false), start(true));
    // the files are the program's from here on
    std::fs::remove_dir_all(dir.join("public")).unwrap();
    let mut failures = Vec::new();
    for row in &rows[1..] {
        check_row(if row.input.get("limited").is_some() { &limited } else { &plain }, &files, row, &mut failures);
    }
    assert!(failures.is_empty(), "{name}: {} requests failed:\n{}", failures.len(), failures.join("\n"));
    check_host(plain, files["large.bin"].len());
    assert_eq!(limited.stop(), Some(0), "{name}: the exit status after the stop");
}

#[test]
fn the_vm_serves_the_table() {
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_vm", &rows[0]);
    check_backend("vm", &dir, &rows, || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
        c.arg("vm").arg(&dir).current_dir(root());
        c
    });
    clean(&dir);
}

#[test]
fn an_executable_serves_the_table_alone() {
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_native", &rows[0]);
    let exe = dir.join("alone").join("served");
    let built = fortisc(&["build", "--out", &exe.to_string_lossy()], &dir);
    assert!(built.status.success(), "{}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
    // the build's manifest names each file it put in the executable, by the digest of its `ETag`
    let manifest = std::fs::read_to_string(format!("{}.build.json", exe.display())).unwrap();
    let Json::Obj(listed) = &rows[0].expect else { panic!("the site's files") };
    for (path, entry) in listed {
        let digest = entry.as_arr().unwrap()[1].as_str().unwrap();
        assert!(manifest.contains(digest), "{path} is not an input of the build");
    }
    check_backend("native", &dir, &rows, || {
        let mut c = Command::new(&exe);
        c.current_dir(exe.parent().unwrap());
        c
    });
    clean(&dir);
}

/// The review of X-1366: an executable is made of one build's table and that build's content, or the build fails. A crate left
/// with other content is written again, and one that cannot be written stops the build; neither is ever published.
#[cfg(unix)]
#[test]
fn a_build_never_mixes_two_contents() {
    use std::os::unix::fs::PermissionsExt;
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_stale", &rows[0]);
    let (page, exe) = (dir.join("public").join("app.css"), dir.join("served"));
    let crate_src = root().join("build/native-build/fb_http_files_stale/src");
    let (content, main) = (crate_src.join("files.bin"), crate_src.join("main.rs"));
    let build = |text: &str| {
        std::fs::write(&page, text).unwrap();
        fortisc(&["build", "--out", &exe.to_string_lossy()], &dir)
    };
    let serves = |text: &str| {
        let mut command = Command::new(&exe);
        command.current_dir(&dir);
        let served = Served::start(command, false, &dir);
        let mut c = Connection::open(served.port);
        c.get("/app.css", "page");
        let got = c.answer("GET");
        assert_eq!((got.status, String::from_utf8(got.body).unwrap()), (200, text.to_string()));
        drop(c);
        assert_eq!(served.stop(), Some(0));
    };
    assert!(build("withdrawn text").status.success());
    serves("withdrawn text");
    // the content an earlier build left cannot be written to, and the new text has the same length, or is longer
    for text in ["published text", "published text that is much longer than the one before it"] {
        std::fs::set_permissions(&content, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(build(text).status.success());
        serves(text);
    }
    // another content in the crate, with the same table and the same stamp, is written again
    let held = std::fs::read(&content).unwrap();
    std::fs::write(&content, vec![b'x'; held.len()]).unwrap();
    let text = "published text that is much longer than the one before it";
    assert!(build(text).status.success());
    assert!(std::fs::read(&content).unwrap() == held);
    serves(text);
    // a crate that cannot be written stops the build and leaves the executable as it was (root can write anywhere)
    for locked in [&content, &main] {
        let before = std::fs::read(&exe).unwrap();
        let _ = std::fs::remove_file(locked);
        std::fs::create_dir(locked).unwrap();
        let got = build("never published");
        std::fs::remove_dir(locked).unwrap();
        let said = String::from_utf8_lossy(&got.stdout).into_owned() + &String::from_utf8_lossy(&got.stderr);
        assert!(!got.status.success() && said.contains(&format!("src/{}", locked.file_name().unwrap().to_string_lossy())), "{said}");
        assert!(std::fs::read(&exe).unwrap() == before);
    }
    assert!(build("published at last").status.success());
    serves("published at last");
    clean(&dir);
}

/// The review of X-1366: an entry of the folder that no package can hold is named by both toolchains where the package is
/// loaded, at every command, and a file of terabytes is refused by its size, before it is read.
#[cfg(target_os = "linux")]
#[test]
fn an_entry_no_package_can_hold_is_named() {
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_entries", &rows[0]);
    let public = dir.join("public");
    let text = |o: &Output| String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    let records = |o: &Output| -> Vec<String> { text(o).lines().filter(|l| l.starts_with('{')).map(str::to_string).collect() };
    let reference = |command: &str| {
        let mut c = Command::new(process::python());
        process::output_within(c.arg("-I").arg(root().join("bin/fortis")).args([command, "--format", "json"]).arg(&dir).current_dir(root()), Duration::from_secs(60))
    };
    let pipe = public.join("pipe");
    std::os::unix::fs::symlink("nowhere", public.join("gone")).unwrap();
    for name in ["gone", "pipe"] {
        if name == "pipe" {
            std::fs::remove_file(public.join("gone")).unwrap();
            assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        }
        for command in ["check", "test", "build"] {
            let got = fortisc(&[command, "--format", "json"], &dir);
            assert!(!got.status.success() && records(&got).len() == 1 && text(&got).contains(&format!("cannot read package entry public/{name}")), "{command}: {}", text(&got));
            if command != "build" {
                assert_eq!(records(&reference(command)), records(&got), "{command}");
            }
        }
    }
    std::fs::remove_file(&pipe).unwrap();
    std::fs::File::create(public.join("sparse.bin")).unwrap().set_len(8 << 40).unwrap();
    let began = Instant::now();
    assert!(fortisc(&["check"], &dir).status.success());
    let (got, wanted) = (fortisc(&["test", "--format", "json"], &dir), reference("test"));
    assert!(text(&got).contains("public/sparse.bin: the folder's files are more than 268435456 bytes in all"), "{}", text(&got));
    assert_eq!(records(&wanted), records(&got));
    assert!(began.elapsed() < Duration::from_secs(60), "the file was read");
    clean(&dir);
}

/// The second review of X-1366: another package's source is served by no backend, whether the folder is inside that package or
/// holds it. Every command gives the interpreter's record, which names the package.
#[test]
fn another_packages_source_is_never_served() {
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_inner", &rows[0]);
    std::fs::remove_dir_all(dir.join("public")).unwrap(); // not served here, so `test` would call its source file ignored
    let records = |o: &Output| -> Vec<String> { (String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)).lines().filter(|l| l.starts_with('{')).map(str::to_string).collect() };
    for (folder, package) in [("inner/src", "inner"), ("web", "web/inner")] {
        for (path, text) in [("project.yaml", MANIFEST.replace("name: site", "name: inner")), ("src/main.ft", "func main() {\n}\n".to_string())] {
            let at = dir.join(package).join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
        std::fs::write(dir.join("src/main.ft"), s(&rows[0].input, "program").replace("\"public\"", &format!("\"{folder}\""))).unwrap();
        let mut command = Command::new(process::python());
        let wanted = records(&process::output_within(command.arg("-I").arg(root().join("bin/fortis")).args(["run", "--format", "json"]).arg(&dir).current_dir(root()), Duration::from_secs(120)));
        assert!(wanted.len() == 1 && wanted[0].contains(&format!("cannot be served: {package}: it holds a project.yaml")), "{wanted:?}");
        for command in ["vm", "build", "native", "test"] {
            let got = fortisc(&[command, "--format", "json"], &dir);
            assert_eq!((records(&got), got.status.code()), (wanted.clone(), Some(1)), "{command} {folder}");
        }
    }
    clean(&dir);
}

/// Two applications in one program, each in a module of its own: each serves its own routes and its own folder, never the
/// other's, on the VM and natively as on the interpreter (D-2401; tests/python/http_kit/test_files.py).
#[test]
fn one_applications_files_are_never_anothers() {
    let dir = std::env::temp_dir().join(format!("fortis-files-{}", std::process::id())).join("http_files_two");
    let app = |name: &str, state: &str, path: &str, files: &str| {
        format!("import fortis.http.server {{ PublicApi, get }}\n\nexport class {state} {{\n  export n: Int\n\n  @get(\"/{path}\")\n  export PublicApi func {path}(self) Int => self.n\n}}\n\nexport application {name} {{\n  state: {state}\n  routes: [{state}.{path}]\n{files}}}\n")
    };
    let main = "import fortis.host { Console, Network }\nimport two.admin { Admin, Desk }\nimport two.shop { Shop, Shelf }\n\ntry func main(network: Network, console: Console) {\n  let shop = Shop.start(network, state: Shelf(n: 1)) or fail\n  let admin = Admin.start(network, state: Desk(n: 2)) or fail\n  let paths: List[String] = List.of(\"/shelf\", \"/desk\", \"/a.txt\")\n  for path in paths {\n    let s = shop.client().get(path) or fail\n    let a = admin.client().get(path) or fail\n    console.print(\"${path} ${s.status} ${a.status}\")\n  }\n}\n";
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("public")).unwrap();
    std::fs::write(dir.join("public/a.txt"), "a").unwrap();
    std::fs::write(dir.join("project.yaml"), MANIFEST.replace("name: site", "name: two")).unwrap();
    std::fs::write(dir.join("src/main.ft"), main).unwrap();
    std::fs::write(dir.join("src/admin.ft"), app("Admin", "Desk", "desk", "  files: \"public\"\n")).unwrap();
    std::fs::write(dir.join("src/shop.ft"), app("Shop", "Shelf", "shelf", "")).unwrap();
    let wanted = "/shelf 200 404|/desk 404 200|/a.txt 404 200";
    for command in ["vm", "native"] {
        let got = fortisc(&[command], &dir);
        let said = String::from_utf8_lossy(&got.stdout).into_owned() + &String::from_utf8_lossy(&got.stderr);
        assert!(got.status.success() && said.lines().any(|l| l == format!("observed: {wanted}")), "{command}: {said}");
    }
    clean(&dir);
}

/// A folder that cannot be served stops every command that would build, run or test the program, with the record the
/// interpreter gives, and `check` never reads it.
#[test]
fn a_folder_that_cannot_be_served_is_refused_alike() {
    let rows = read_cases("http/files.json");
    let dir = write_site("http_files_refused", &rows[0]);
    std::fs::write(dir.join("public").join(".env"), "KEY=1").unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let records = |o: &Output| -> Vec<String> { (text(&o.stdout) + &text(&o.stderr)).lines().filter(|l| l.starts_with('{')).map(str::to_string).collect() };
    let mut command = Command::new(process::python());
    let reference = process::output_within(command.arg("-I").arg(root().join("bin/fortis")).args(["run", "--format", "json"]).arg(&dir).current_dir(root()), Duration::from_secs(120));
    let wanted = records(&reference);
    assert_eq!((wanted.len(), reference.status.code()), (1, Some(1)), "{}", text(&reference.stderr));
    assert!(wanted[0].contains("E-APP-001") && wanted[0].contains("public/.env: its name starts with `.`"), "{wanted:?}");
    // `check` neither reads the folder nor calls a source file in it ignored (E-NAM-008)
    let checked = fortisc(&["check", "--format", "json"], &dir);
    assert_eq!((checked.status.code(), text(&checked.stdout)), (Some(0), String::new()));
    for args in [&["build", "--format", "json"][..], &["vm", "--format", "json"], &["vm", "--program", "--format", "json"], &["native", "--format", "json"], &["test", "--format", "json"]] {
        let got = fortisc(args, &dir);
        assert_eq!((records(&got), got.status.code()), (wanted.clone(), Some(1)), "{args:?}: {}{}", text(&got.stdout), text(&got.stderr));
    }
    clean(&dir);
}
