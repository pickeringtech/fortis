//! D-1810, D-1809 (LR 12.5, 12.7): natively, `launchParallel` work runs on the CPU worker pool and `launchBlocking`
//! work on the blocking pool, at once with its siblings. Each program here proves it without a clock: its tasks share
//! no value that changes and each works long enough that it is still running when its siblings start, and the
//! runtime's count of pooled work running at once (`FORTIS_POOL_REPORT`) shows they ran together. The pool's size is
//! forced with `FORTIS_PARALLEL_WORKERS`, and forcing it never changes what a program prints: the programs of the
//! review findings of 11 December (D-3048, D-3049, D-3095, D-3096) print the interpreter's lines on every size.
//!
//! Long enough means `ROUNDS` steps, about 40 ms natively on one core of 5 GHz. At 1.1.0-rc.1 a task took 20,000,000,
//! about 3 ms, no longer than one slice of the operating system's scheduler: on a runner of two hardware threads under
//! load the third pool thread was often first scheduled after a sibling had ended, and three workers ran at most two
//! pieces at once. Pinned to two threads beside busy loops, 42 runs in 160 did so then, and none in 160 with `ROUNDS`.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The steps each task works: about 40 ms natively (the module's note).
const ROUNDS: &str = "400000000";

/// Work the optimiser cannot shorten: 64-bit linear congruential steps.
const MIX: &str = "func mix(seed: Int, rounds: Int) Int {
  let mut x = seed
  let mut i = 0
  while i < rounds {
    x = Int.wrappingAdd(Int.wrappingMul(x, 6364136223846793005), 1442695040888963407)
    i = Int.wrappingAdd(i, 1)
  }
  return x
}

async func mixed(seed: Int, rounds: Int) Int => mix(seed, rounds)
";

/// `program` with `MIX` after its imports, and each task's `ROUNDS`.
fn with_mix(program: &str) -> String {
    let (imports, rest) = program.split_once("\n\n").unwrap();
    format!("{imports}\n\n{MIX}\n{}", rest.replace("ROUNDS", ROUNDS))
}

/// The CPU worker pool's size when `workers` forces it, else the runtime's default: the cores this process may use.
fn pool_size(workers: Option<usize>) -> usize {
    workers.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// Two parallel tasks, each mixing its own data.
const MIXED_TWO: &str = "import fortis.host { Console }

async func main(console: Console) {
  scope tasks {
    let first = tasks.launchParallel(mixed(1, ROUNDS))
    let second = tasks.launchParallel(mixed(2, ROUNDS))
    let a = await first
    let b = await second
    console.print(\"mixed ${a} ${b}\")
  }
}
";

/// Three parallel tasks, each mixing its own data.
const MIXED_THREE: &str = "import fortis.host { Console }

async func main(console: Console) {
  scope tasks {
    let first = tasks.launchParallel(mixed(1, ROUNDS))
    let second = tasks.launchParallel(mixed(2, ROUNDS))
    let third = tasks.launchParallel(mixed(3, ROUNDS))
    let a = await first
    let b = await second
    let c = await third
    console.print(\"mixed ${a} ${b} ${c}\")
  }
}
";

/// A parallel task that sleeps: the sleep waits on the scheduler's clock, so the work stays on its thread.
const NAP: &str = "import fortis.host { Clock, Console }

async func nap(clock: owned Clock) Int {
  await clock.sleep(10ms)
  return 1
}

async func main(clock: Clock, console: Console) {
  scope tasks {
    let t = tasks.launchParallel(nap(move clock))
    let naps = await t
    console.print(\"slept ${naps}\")
  }
}
";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// A folder of this test's own, so two runs at once never share one.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortisc-parallel-pools-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Build `source` (a path, or the text of a program written to `dir`) natively; the executable.
fn build(dir: &Path, name: &str, source: Result<PathBuf, &String>) -> PathBuf {
    let source = source.unwrap_or_else(|text| {
        let path = dir.join(format!("{name}.ft"));
        std::fs::write(&path, text).unwrap();
        path
    });
    let binary = dir.join(name);
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--out"]).arg(&binary).arg(&source).output().unwrap();
    assert!(out.status.success(), "{name}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    binary
}

/// Run `binary` with the CPU worker pool forced to `workers` (None: the default), under a deadline generous for a
/// loaded machine: its standard output and standard error. A run that has not ended by then is stopped and fails.
fn run(binary: &Path, workers: Option<usize>, env: &[(&str, &str)]) -> (String, String) {
    let mut command = Command::new(binary);
    command.env("FORTIS_TELEMETRY", "permit-all").stdout(Stdio::piped()).stderr(Stdio::piped());
    match workers {
        Some(n) => command.env("FORTIS_PARALLEL_WORKERS", n.to_string()),
        None => command.env_remove("FORTIS_PARALLEL_WORKERS"),
    };
    for (k, v) in env {
        command.env(k, v);
    }
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(240);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{} with {workers:?} workers did not end: its tasks did not run at once", binary.display());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}: {}", binary.display(), String::from_utf8_lossy(&out.stderr));
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The most pieces of pooled work that ran at once, from the runtime's `FORTIS_POOL_REPORT` line.
fn at_once(stderr: &str) -> usize {
    stderr.lines().find_map(|l| l.strip_prefix("pool: at most ")?.strip_suffix(" pieces of pooled work ran at once")?.parse().ok()).unwrap_or_else(|| panic!("no pool report: {stderr}"))
}

#[test]
fn parallel_tasks_run_at_once_natively() {
    let dir = folder("mixed");
    let two = build(&dir, "mixed_two", Err(&with_mix(MIXED_TWO)));
    // every task runs at once with its siblings, up to the pool's size: the default pool of a machine of one hardware
    // thread holds one; a forced pool's threads run at once on any machine, the scheduler sharing its cores among them
    for workers in [None, Some(2), Some(8)] {
        let (stdout, stderr) = run(&two, workers, &[("FORTIS_POOL_REPORT", "1")]);
        assert_eq!(stdout, "mixed -8181334356514757631 89796170682512386\n", "{workers:?}");
        assert!(at_once(&stderr) >= 2.min(pool_size(workers)), "{workers:?}: {stderr}");
    }
    // one worker: the second task waits for the first's thread, or runs on the scheduler's, and the result holds
    let (stdout, stderr) = run(&two, Some(1), &[("FORTIS_POOL_REPORT", "1")]);
    assert_eq!((stdout.as_str(), at_once(&stderr)), ("mixed -8181334356514757631 89796170682512386\n", 1));
    let three = build(&dir, "mixed_three", Err(&with_mix(MIXED_THREE)));
    for workers in [Some(3), Some(4)] {
        let (stdout, stderr) = run(&three, workers, &[("FORTIS_POOL_REPORT", "1")]);
        assert_eq!(stdout, "mixed -8181334356514757631 89796170682512386 8360926697879782403\n", "{workers:?}");
        assert!(at_once(&stderr) >= 3, "{workers:?}: {stderr}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_cpu_pool_s_size_never_changes_what_a_program_prints_or_its_trace() {
    let dir = folder("size");
    // (fixture, its `// execute:` output, whether its trace holds whatever the timing: contended atomics retry)
    for (name, expected, traced) in [
        ("exec_atomic_parallel_counter", "200\n", false),
        ("exec_pool_parallel_checkpoint", "recovered -1\n", true),
        ("task_cancel_sync_parallel", "recovered -1 cleaned 1\n", true),
        ("task_parallel_abandoned_failure", "-1\n", true),
    ] {
        let binary = build(&dir, name, Ok(root().join("conformance/programs").join(format!("{name}.ft"))));
        let mut traces = Vec::new();
        for workers in [Some(1), Some(2), None] {
            let (stdout, stderr) = run(&binary, workers, &[("FORTIS_TRACE", "1")]);
            assert_eq!(stdout, expected, "{name} with {workers:?} workers");
            traces.push(stderr.lines().filter(|l| l.contains("\"executor-trace\"")).map(str::to_string).collect::<Vec<_>>());
        }
        if traced {
            assert!(!traces[0].is_empty(), "{name}: no trace");
            assert!(traces.iter().all(|t| *t == traces[0]), "{name}: {traces:?}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn work_a_pool_cannot_take_is_named_by_a_warning_that_never_fails_the_build() {
    // never a silent fallback (E-INT-004; LR 4.1, 12.5): the record names the launch and its reason
    let dir = folder("nap");
    let source = dir.join("nap.ft");
    std::fs::write(&source, NAP).unwrap();
    let binary = dir.join("nap");
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--format", "json", "--out"]).arg(&binary).arg(&source).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // the check's record (on standard output, with the build's other records), at the launch's name; the build's own
    // for that line is not given twice
    let printed = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let found: Vec<&str> = printed.lines().filter(|l| l.contains("\"E-INT-004\"")).collect();
    assert_eq!(found.len(), 1, "{printed}");
    let warning = found[0];
    assert!(warning.contains("\"severity\":\"warning\"") && warning.contains("\"line\":10") && warning.contains("\"column\":19"), "{warning}");
    // a sleep needs a `Clock`, a host authority, which keeps the work there first (D-3048)
    assert!(warning.contains("its argument `clock` holds a host authority"), "{warning}");
    assert_eq!(run(&binary, None, &[]).0, "slept 1\n");
    // work the pool takes is named by none
    let quiet = build(&dir, "mixed_two", Err(&with_mix(MIXED_TWO)));
    let rebuilt = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--format", "json", "--out"]).arg(&quiet).arg(dir.join("mixed_two.ft")).output().unwrap();
    assert!(!String::from_utf8_lossy(&rebuilt.stderr).contains("E-INT-004") && !String::from_utf8_lossy(&rebuilt.stdout).contains("E-INT-004"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_review_programs_print_the_interpreter_s_lines_on_every_pool_size() {
    // review findings of 11 December (Grok and agy, High; D-3048, D-3049, D-3095, D-3096): each program printed other
    // lines natively than on the interpreter, for some pool sizes or some runs. Each is run many times with the CPU pool
    // forced to one worker, two, eight and the default; the lines and the records the interpreter writes must come every
    // time. Those holding a `Shared`, `Weak` or `Mutex` handle are named by `E-INT-004` at build time
    let dir = folder("review");
    let review = root().join("compiler/crates/fortisc/tests/parallel_review");
    // (program, its standard output on the interpreter, a record it writes once on standard error, whether it holds a handle)
    for (name, expected, record, handles) in [
        ("h1_cycle", "started\nresults 0 0\n", None, true),
        ("h2_left", "left 0\n", Some("\"state\":\"not_started\""), true),
        ("h2_order", "a 0\nb 1\ndone 2\n", None, true),
        ("agy1_abandon", "r=0 opened=0 closed=0\n", Some("\"code\":\"demo.boom\""), true),
        ("agy4_mutex", "after scope r=0 locked=0\nafter scope value=0\n", Some("\"code\":\"demo.boom\""), true),
        ("d3096_defer", "done 0\n", Some("\"message\":\"tidy left\""), false),
        // the re-check of 11 December (agy, High; D-3096): a guard's callee, a range bound's callee, a `dynamic` value
        // and a generic helper's value
        ("d3096_guard", "done 0\n", Some("\"message\":\"guard-defer-ran\""), false),
        ("d3096_range", "done 0\n", Some("\"message\":\"range-defer-ran\""), false),
        ("d3096_dynamic", "done 0\n", Some("\"message\":\"dyn-cleanup-ran\""), false),
        ("d3096_generic", "done 0\n", Some("\"message\":\"generic-cleanup-ran\""), false),
        // the deep review of 11 December (P0-4, P0-5; D-3160, D-3161): a codec's operand, and an observed function
        ("p04_codec", "done 0\n", Some("\"message\":\"codec-defer-ran\""), false),
        ("p04_scope", "got 1\n", None, true),
        ("p05_observe", "done 0\n", Some("\"kind\":\"observation-frame\""), false),
        // the second re-check of 11 December (agy, Medium; D-3168): a `Shared` receiver read through
        ("r5_shared_receiver", "got 42\n", None, true),
    ] {
        let source = review.join(format!("{name}.ft"));
        let binary = dir.join(name);
        let built = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--format", "json", "--out"]).arg(&binary).arg(&source).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
        assert!(built.status.success(), "{name}: {said}");
        assert_eq!(said.contains("\"E-INT-004\""), handles, "{name}: {said}");
        let runs = if name.starts_with("d3096") || name.starts_with("p0") { 6 } else { 12 };
        for workers in [Some(1), Some(2), Some(8), None] {
            for _ in 0..runs {
                let (stdout, stderr) = run(&binary, workers, &[]);
                assert_eq!(stdout, expected, "{name} with {workers:?} workers: {stderr}");
                if let Some(record) = record {
                    assert_eq!(stderr.matches(record).count(), 1, "{name} with {workers:?} workers: {stderr}");
                }
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_build_names_a_launch_in_its_own_file_of_a_package() {
    // review finding of 11 December (agy, Medium; D-3098): the check names helper.ft's launch at line 10; the build
    // names main.ft's, at line 10 too, which only it can see (the awaited function is another module's), in main.ft
    let dir = folder("package");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: multifile_warn\nversion: 0.1.0\nedition: \"1\"\nentry: main\n").unwrap();
    std::fs::write(dir.join("src/helper.ft"), "import fortis.host { Clock }\n\nexport async func remoteNap(clock: owned Clock) Int {\n  await clock.sleep(1ms)\n  return 1\n}\n\nexport async func localWarn(clock: owned Clock) Int {\n  scope s {\n    let t = s.launchParallel(remoteNap(move clock))\n    return await t\n  }\n}\n").unwrap();
    std::fs::write(dir.join("src/main.ft"), "import fortis.host { Clock, Console }\nimport multifile_warn.helper { remoteNap, localWarn }\n\nasync func main(clock: Clock, console: Console) {\n  let c1 = clock.frozen(clock.now())\n  let c2 = clock.frozen(clock.now())\n  scope tasks {\n    // line 8\n    // line 9\n    let t1 = tasks.launchParallel(remoteNap(move c1))\n    let t2 = tasks.launch(localWarn(move c2))\n    let r1 = await t1\n    let r2 = await t2\n    console.print(\"${r1} ${r2}\")\n  }\n}\n").unwrap();
    let binary = dir.join("app");
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--format", "json", "--out"]).arg(&binary).arg(&dir).output().unwrap();
    let printed = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{printed}");
    let mut named: Vec<(String, i64)> = printed
        .lines()
        .filter(|l| l.contains("\"E-INT-004\""))
        .map(|l| {
            let file = l.split("\"file\":\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_default().to_string();
            let line = l.split("\"line\":").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            (file, line)
        })
        .collect();
    named.sort();
    // the package's folder as the command named it, absolute here or relative where the temporary folder is below the
    // working directory: each record names its own module's file below it
    let folder = dir.display().to_string().replace('\\', "/");
    let below = |file: &str, module: &str| file.ends_with(&format!("/{module}")) && (file.starts_with(&folder) || folder.ends_with(&file[..file.len() - module.len() - 1]));
    assert_eq!(named.len(), 2, "{printed}");
    assert!(below(&named[0].0, "src/helper.ft") && named[0].1 == 10, "{printed}");
    assert!(below(&named[1].0, "src/main.ft") && named[1].1 == 10, "{printed}");
    assert_eq!(run(&binary, None, &[]).0, "1 1\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn two_launches_on_one_line_are_each_named_once() {
    // re-check of 11 December (agy, Medium; D-3098): on one line the check names the launch whose argument holds a
    // `Shared` handle, and only the build sees that the other's awaited function, in another module, opens a scope;
    // the build names that one and does not repeat the check's
    let dir = folder("one-line");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: oneline\nversion: 0.1.0\nedition: \"1\"\nentry: main\n").unwrap();
    std::fs::write(dir.join("src/helper.ft"), "async func one() Int => 1\n\nexport async func nested() Int {\n  scope inner {\n    let t = inner.launch(one())\n    return await t\n  }\n}\n\nexport async func counted(c: owned Shared[AtomicInt]) Int {\n  discard c.fetchAdd(1)\n  return c.load()\n}\n").unwrap();
    std::fs::write(dir.join("src/main.ft"), "import fortis.host { Console }\nimport oneline.helper { nested, counted }\n\nasync func main(console: Console) {\n  let c = Shared.create(AtomicInt.create(0))\n  scope tasks {\n    let e = Int.wrappingAdd(await tasks.launchParallel(counted(c.retain())), await tasks.launchParallel(nested()))\n    console.print(\"${e}\")\n  }\n}\n").unwrap();
    let binary = dir.join("app");
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(["build", "--format", "json", "--out"]).arg(&binary).arg(&dir).output().unwrap();
    let printed = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{printed}");
    let named: Vec<&str> = printed.lines().filter(|l| l.contains("\"E-INT-004\"") && l.contains("\"line\":7")).collect();
    assert_eq!(named.len(), 2, "{printed}");
    assert!(named.iter().any(|l| l.contains("its argument `c` holds a `Shared`")), "{printed}");
    assert!(named.iter().any(|l| l.contains("`nested` opens a `scope`")), "{printed}");
    assert_eq!(run(&binary, None, &[]).0, "2\n");
    std::fs::remove_dir_all(&dir).unwrap();
}
