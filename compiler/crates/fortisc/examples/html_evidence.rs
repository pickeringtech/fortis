//! Run the checked HTML corpus on VM and native code without exporting opaque markup.
//! The host adds only a MIR print wrapper after checking the unchanged render() function.
use fortis_mir::model::*;
use fortis_types::types::{string, void};
use fortis_testkit::process::status_within;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
fn command(root: &Path, log: &Path, limit: Duration, program: &str, args: &[String]) {
    let output = fs::File::create(log).unwrap();
    let status = status_within(
        Command::new(program)
            .args(args)
            .current_dir(root)
            .stdout(Stdio::from(output.try_clone().unwrap()))
            .stderr(Stdio::from(output)),
        limit,
    );
    assert!(status.is_some_and(|s| s.success()), "{program}: {status:?}; {}", log.display());
}
fn run(root: PathBuf) {
    let output = root.join("build/html-evidence");
    fs::create_dir_all(&output).unwrap();
    let native = root.join("build/native-runtime");
    command(
        &root,
        &output.join("runtime.log"),
        Duration::from_secs(600),
        "cargo",
        &[
            "build".into(),
            "--release".into(),
            "--offline".into(),
            "-p".into(),
            "fortis-native".into(),
            "--manifest-path".into(),
            root.join("compiler/Cargo.toml").display().to_string(),
            "--target-dir".into(),
            native.display().to_string(),
            // where each library went is in cargo's messages; its layout is not an interface (D-2182)
            "--message-format".into(),
            "json-render-diagnostics".into(),
        ],
    );
    let deps = output.join("deps");
    let rlib = runtime_libraries(&output.join("runtime.log"), &deps);
    let lib = fortis_mir::build::LibIndex::load(&root);
    let core = fortis_mir::library_program(&root, &lib);
    let mut cases = vec![];
    for category in [
        "phrasing",
        "flow",
        "body",
        "items",
        "rows",
        "injection",
        "order",
        "hygiene",
        "fragments",
        "widening",
    ] {
        let file = root.join(format!("conformance/programs/html_b2_{category}.ft"));
        cases.push((
            category.to_string(),
            file.clone(),
            fs::read_to_string(&file).unwrap(),
        ));
    }
    for (category, file, original) in cases {
        let source = format!(
            "import fortis.host {{ Console }}\n{original}\nfunc main(console: Console) {{}}\n"
        );
        let user = fortis_mir::build_source(&source, &file.display().to_string(), &lib)
            .unwrap_or_else(|e| panic!("{category}: {e:?}"));
        let mut program = fortis_mir::link(user, &core);
        let render = program
            .functions
            .iter()
            .find(|f| f.label == "function render")
            .unwrap()
            .clone();
        let main = program
            .functions
            .iter_mut()
            .find(|f| f.label == "function main")
            .unwrap();
        let console = main.params[0].local;
        let console_ty = main.locals[console as usize].ty.clone();
        let call = Expr::new(
            ExprKind::Call {
                callee: Callee::Func(render.name),
                args: vec![],
            },
            render.ret,
            1,
        );
        let markup = Expr::new(
            ExprKind::Field(Box::new(call), "content".into()),
            string(),
            1,
        );
        let print = Expr::new(
            ExprKind::Call {
                callee: Callee::Intrinsic("Console.print".into()),
                args: vec![
                    Arg {
                        param: "self".into(),
                        mode: Mode::Read,
                        value: Expr::new(
                            ExprKind::Place(Place::local(console), Use::Read),
                            console_ty,
                            1,
                        ),
                    },
                    Arg {
                        param: "text".into(),
                        mode: Mode::Read,
                        value: markup,
                    },
                ],
            },
            void(),
            1,
        );
        main.body = Some(Block {
            stmts: vec![Stmt::new(1, StmtKind::Expr(print))],
            line: 1,
            ..Default::default()
        });
        let observed = fortis_vm::run_main(
            &program,
            &file.display().to_string(),
            &[],
            &Default::default(),
        );
        assert_eq!(observed.exit_code, 0, "{category}: {}", observed.text);
        assert_eq!(observed.out.len(), 1);
        let vm = format!("{}\n", observed.out[0]);
        fs::write(output.join(format!("{category}.vm")), &vm).unwrap();
        let options = fortis_lower::Options {
            runtime: root
                .join("compiler/crates/fortis-native")
                .display()
                .to_string(),
            crate_name: format!("html_{category}"),
            file: file.display().to_string(),
            decl_files: vec![],
            tests: false,
        };
        let lowered =
            fortis_lower::lower(&program, &options).unwrap_or_else(|e| panic!("{category}: {e:?}"));
        let rs = output.join(format!("{category}.rs"));
        fs::write(&rs, &lowered.main_rs).unwrap();
        let binary = output.join(&category);
        command(
            &root,
            &output.join(format!("{category}.rustc.log")),
            Duration::from_secs(120),
            "rustc",
            &[
                "--edition=2021".into(),
                "-C".into(),
                "opt-level=1".into(),
                rs.display().to_string(),
                "--extern".into(),
                format!("fortis_native={rlib}"),
                "-L".into(),
                format!("dependency={}", deps.display()),
                "-o".into(),
                binary.display().to_string(),
            ],
        );
        let stdout = fs::File::create(output.join(format!("{category}.native"))).unwrap();
        let stderr = fs::File::create(output.join(format!("{category}.run.log"))).unwrap();
        let status = status_within(
            Command::new(&binary).stdout(Stdio::from(stdout)).stderr(Stdio::from(stderr)),
            Duration::from_secs(30),
        );
        assert!(status.is_some_and(|s| s.success()), "{category}: native {status:?}");
        assert_eq!(
            fs::read(output.join(format!("{category}.native"))).unwrap(),
            vm.as_bytes(),
            "{category}: backend bytes"
        );
        println!("{category}: VM/native identical ({} bytes)", vm.len());
    }
}
fn main() {
    // the tree to check: the argument (a harness built in another checkout, as CI's build job builds it), or this one
    let root = std::env::args_os()
        .nth(1)
        .map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."), PathBuf::from)
        .canonicalize()
        .unwrap();
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || run(root))
        .unwrap()
        .join()
        .unwrap();
}

/// The runtime's `fortis_native` rlib, and `deps` holding a link to (or a copy of) each other library its build
/// produced, from cargo's artifact messages in `log` (cargo 1.100 changed its directory layout, D-2182).
fn runtime_libraries(log: &Path, deps: &Path) -> String {
    let _ = fs::remove_dir_all(deps);
    fs::create_dir_all(deps).unwrap();
    let mut rlib = String::new();
    for line in fs::read_to_string(log).unwrap_or_default().lines() {
        let Ok(m) = fortis_diag::Json::parse(line) else { continue };
        if m.get("reason").and_then(|r| r.as_str()) != Some("compiler-artifact") {
            continue;
        }
        let name = m.get("target").and_then(|t| t.get("name")).and_then(|n| n.as_str()).unwrap_or("").to_string();
        for file in m.get("filenames").and_then(|f| f.as_arr()).into_iter().flatten().filter_map(|f| f.as_str()) {
            let path = Path::new(file);
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "rlib" | "rmeta" | "so" | "dylib" | "dll") {
                continue;
            }
            if name == "fortis_native" {
                if ext == "rlib" {
                    rlib = file.to_string();
                }
            } else if let Some(base) = path.file_name() {
                let to = deps.join(base);
                if fs::hard_link(path, &to).is_err() {
                    let _ = fs::copy(path, &to);
                }
            }
        }
    }
    assert!(!rlib.is_empty(), "cargo reported no rlib for fortis-native; {}", log.display());
    rlib
}
