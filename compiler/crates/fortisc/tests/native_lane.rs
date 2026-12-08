//! D-2265: native builds that run at once. Programs built by `fortisc native` at the same time, two of them with the
//! same name, each run their own code; the executable rustc builds outside cargo's lock is the one cargo builds; and
//! the rustc wrapper plans the program's compilation and passes every other one to rustc.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn fortisc(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root()).args(args).output().unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fortis-native-lane-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn observed(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.starts_with("===") && !l.starts_with("audit:")).map(String::from).collect()
}

#[test]
fn programs_built_at_once_run_their_own_code() {
    let d = scratch("once");
    // two programs named alike (one crate, fx_twin) and two named apart, each printing its own line
    let mut programs = Vec::new();
    for (dir, name, line) in [("a", "twin", "first twin"), ("b", "twin", "second twin"), ("c", "lane_one", "one"), ("d", "lane_two", "two")] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
        let p = d.join(dir).join(format!("{name}.ft"));
        std::fs::write(&p, format!("import fortis.host {{ Console }}\n\nfunc main(console: Console) {{\n  console.print(\"{line}\")\n}}\n")).unwrap();
        programs.push((p, line));
    }
    for round in 0..2 {
        let outs: Vec<(Output, &str)> = std::thread::scope(|s| {
            let handles: Vec<_> = programs.iter().map(|(p, line)| s.spawn(move || (fortisc(&["native".as_ref(), p.as_os_str()]), *line))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (o, line) in outs {
            assert!(o.status.success(), "round {round}: {}", String::from_utf8_lossy(&o.stderr));
            let seen = observed(&o);
            assert!(seen.iter().any(|l| l.contains(line)), "round {round}: {line}: {seen:?}");
            let other = if line == "first twin" { "second twin" } else { "first twin" };
            assert!(!seen.iter().any(|l| l.contains(other)), "round {round}: {line} ran {other}: {seen:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_executable_is_the_one_cargo_builds() {
    let d = scratch("same");
    let p = d.join("lane_same.ft");
    std::fs::write(&p, "import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print(\"the same\")\n}\n").unwrap();
    let crate_dir = root().join("build/native-prod/fx_lane_same");
    let target = root().join("build/native-prod/target");
    let built = target.join("release").join(format!("fx_lane_same{}", std::env::consts::EXE_SUFFIX));
    let forget = || {
        for e in std::fs::read_dir(target.join("release/.fingerprint")).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("fx_lane_same-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let _ = std::fs::remove_dir_all(root().join("build/native-prod/.out/fx_lane_same"));
    };
    forget();
    let _ = std::fs::remove_dir_all(&crate_dir);
    let o = fortisc(&["native".as_ref(), p.as_os_str()]);
    assert!(o.status.success() && observed(&o).iter().any(|l| l.contains("the same")), "{}", String::from_utf8_lossy(&o.stdout));
    assert!(root().join("build/native-prod/.out/fx_lane_same/stamp").exists(), "rustc compiled the program outside cargo");
    // the crate holds what the lowering wrote, and cargo's lock file
    let mut held: Vec<String> = std::fs::read_dir(&crate_dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    held.sort();
    assert_eq!(held, ["Cargo.lock", "Cargo.toml", "evidence.json", "src"]);
    let planned = std::fs::read(&built).unwrap();
    // cargo builds the same crate itself, its record of it removed
    forget();
    let cargo = Command::new("cargo").args(["build", "--release", "--offline", "--quiet"]).current_dir(&crate_dir).env("CARGO_TARGET_DIR", &target).env_remove("RUSTC_WRAPPER").output().unwrap();
    assert!(cargo.status.success(), "{}", String::from_utf8_lossy(&cargo.stderr));
    assert!(std::fs::read(&built).unwrap() == planned, "cargo's executable differs from the planned one");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_wrapper_plans_the_program_and_passes_the_rest_to_rustc() {
    let d = scratch("shim");
    let plan = d.join("plan.json");
    let shim = |args: &[&str], crate_name: &str| {
        Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).current_dir(&d).env("FORTIS_RUSTC_PLAN", &plan).env("FORTIS_RUSTC_PLAN_CRATE", crate_name).output().unwrap()
    };
    // another crate's compilation, or a probe, goes to rustc
    let version = shim(&["rustc", "-vV"], "fx_shim");
    assert!(version.status.success() && String::from_utf8_lossy(&version.stdout).contains("release:"), "{version:?}");
    assert!(!plan.exists());
    // the program's compilation is written down, not run, and reported as not done
    let planned = shim(&["rustc", "--crate-name", "fx_shim", "--edition=2021", "src/main.rs", "--crate-type", "bin", "--out-dir", "/nowhere"], "fx_shim");
    assert_eq!(planned.status.code(), Some(1));
    let text = std::fs::read_to_string(&plan).unwrap();
    assert!(text.contains("\"--crate-name\"") && text.contains("fx_shim") && text.contains("/nowhere"), "{text}");
    assert!(!d.join("fx_shim").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn builds_of_programs_named_alike_at_once_publish_their_own_executables() {
    let d = scratch("build");
    let lines = ["first build twin", "second build twin", "third build twin"];
    let programs: Vec<(PathBuf, PathBuf, &str)> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            std::fs::create_dir_all(d.join(i.to_string())).unwrap();
            let p = d.join(i.to_string()).join("build_twin.ft");
            std::fs::write(&p, format!("import fortis.host {{ Console }}\n\nfunc main(console: Console) {{\n  console.print(\"{line}\")\n}}\n")).unwrap();
            (p, d.join(i.to_string()).join("program"), *line)
        })
        .collect();
    for round in 0..2 {
        std::thread::scope(|s| {
            for (p, out, _) in &programs {
                s.spawn(move || {
                    let o = fortisc(&["build".as_ref(), "--out".as_ref(), out.as_os_str(), p.as_os_str()]);
                    assert!(o.status.success(), "round {round}: {}", String::from_utf8_lossy(&o.stderr));
                });
            }
        });
        for (_, out, line) in &programs {
            let ran = Command::new(out).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), *line, "round {round}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}
