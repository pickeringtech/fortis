//! `fortisc new` (X-1367): it writes a template with the name it is given, in a folder that it makes, and changes nothing
//! that exists; what it cannot finish it leaves no trace of. conformance/tools/showcase_check.py checks, tests, builds and
//! runs what it writes.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()
}

/// An empty folder of one test's own, removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("fortisc-new-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Folder(path)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fortisc"));
        command.arg("new").args(args).current_dir(&self.0).env("FORTIS_ROOT", root());
        command
    }
    fn new_package(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    /// A toolchain root beside the test's folder whose `program` template holds these files.
    fn toolchain(&self, files: &[(String, Vec<u8>)]) -> PathBuf {
        let root = self.0.join("toolchain");
        for (path, data) in files {
            let path = root.join("reference/templates/program").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        root
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn files(folder: &Path) -> BTreeMap<PathBuf, String> {
    let (mut out, mut todo) = (BTreeMap::new(), vec![folder.to_path_buf()]);
    while let Some(next) = todo.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                out.insert(path.strip_prefix(folder).unwrap().to_path_buf(), std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    out
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn a_package_is_its_template_with_the_name_given() {
    let here = Folder::new("written");
    // a layer's files are written over its base's: `data` over `cli`, and `app` over `data`
    for (name, args, templates, runs) in [
        ("shop", &["shop"][..], &["program"][..], "fortis run .     # run it"),
        ("tool", &["tool", "--cli"][..], &["cli"][..], "fortis run .     # list its commands"),
        ("shop.orders", &["--web", "shop.orders"][..], &["web"][..], "fortis run .     # serve it at http://127.0.0.1:8080"),
        ("notes", &["notes", "--data"][..], &["cli", "data"][..], "FORTIS_DEV_ROOT=. fortis run .  # serve it at http://127.0.0.1:8080, with its notes in notes.db"),
        ("site", &["--app", "site"][..], &["cli", "data", "app"][..], "FORTIS_DEV_ROOT=. fortis run .  # serve it at http://127.0.0.1:8080, once .env holds its key (README.md)"),
    ] {
        let out = here.new_package(args);
        assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(0), ""));
        assert_eq!(text(&out.stdout), format!("cd {name}\nfortis test .    # run its tests\n{runs}\n"));
        let mut wanted = BTreeMap::new();
        for template in templates {
            wanted.extend(files(&root().join("reference/templates").join(template)).into_iter().map(|(path, file)| (path, file.replace("starter", name))));
        }
        let written = files(&here.0.join(name));
        assert_eq!(written, wanted);
        assert!(written[Path::new("project.yaml")].contains(&format!("\nname: {name}\n")));
        for path in ["README.md", "AGENTS.md", ".gitignore", "src/main.ft"] {
            assert!(written.contains_key(Path::new(path)), "{path}");
        }
    }
}

#[test]
fn nothing_that_exists_is_changed() {
    let here = Folder::new("exists");
    std::fs::create_dir_all(here.0.join("folder")).unwrap();
    std::fs::write(here.0.join("file"), "mine").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", here.0.join("dangling")).unwrap();
    for name in ["folder", "file", if cfg!(unix) { "dangling" } else { "file" }] {
        let out = here.new_package(&[name]);
        assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(1), ""), "{name}");
        assert_eq!(text(&out.stderr), format!("fortis new: {name} already exists, and is left as it is\n"));
    }
    assert_eq!(std::fs::read_dir(here.0.join("folder")).unwrap().count(), 0);
    assert_eq!(std::fs::read_to_string(here.0.join("file")).unwrap(), "mine");
    assert!(!here.0.join("nowhere").exists());
}

#[test]
fn a_name_no_package_can_have_is_a_record_and_a_bad_command_line_is_not() {
    let here = Folder::new("refused");
    for (name, candidates) in [("my-app", "[\"my_app\"]"), ("../shop", "[\"shop\"]"), (".", "[]"), ("test", "[\"my_test\"]"), ("fortis.shop", "[\"my_fortis.shop\"]")] {
        let out = here.new_package(&[name, "--web"]);
        assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(1), ""), "{name}");
        let record = text(&out.stdout);
        assert_eq!(record.lines().count(), 1, "{record}");
        for part in ["\"code\":\"E-NAM-001\"", "\"rule\":\"LANG-04-10\"", "\"severity\":\"error\"", &format!("\"candidates\":{candidates}"), &format!("\"file\":\"{name}\"")] {
            assert!(record.contains(part), "{part} in {record}");
        }
        assert!(text(&here.new_package(&[name, "--format", "text"]).stdout).starts_with(&format!("{name}:1:1: error E-NAM-001 [LANG-04-10]")));
    }
    for args in [&[][..], &["--web"], &["a", "b"], &["a", "--api"], &["a", "--format"], &["a", "--format", "xml"], &["a", "--cli", "--web"]] {
        let out = here.new_package(args);
        assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(2), ""), "{args:?}");
        assert!(text(&out.stderr).starts_with("fortis new: "), "{args:?}");
    }
    assert_eq!(std::fs::read_dir(&here.0).unwrap().count(), 0);
}

#[test]
fn help_names_each_starter_and_makes_nothing() {
    let here = Folder::new("help");
    let out = here.new_package(&["--help"]);
    assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(0), ""));
    for option in ["--cli", "--web", "--data", "--app"] {
        assert!(text(&out.stdout).contains(&format!("fortis new NAME {option} ")), "{option}");
    }
    for words in ["fortis new [PATH] --upgrade --data|--app", "`fortis upgrade` is another"] {
        assert!(text(&out.stdout).contains(words), "{words}");
    }
    assert_eq!(std::fs::read_dir(&here.0).unwrap().count(), 0);
}

/// Every file of a folder, as bytes, by its path in it.
fn bytes(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    files(folder).into_iter().map(|(path, _)| { let data = std::fs::read(folder.join(&path)).unwrap(); (path, data) }).collect()
}

/// `fortis new --upgrade` (X-1372): a starter is its base with its layers, so a package that `--cli` started and that
/// grew is the starter `fortis new` writes, byte for byte; growing it again changes nothing.
#[test]
fn a_package_grows_into_the_starter_byte_for_byte() {
    let here = Folder::new("grown");
    // each starter that is a layer, and the ways to grow a `--cli` package into it: one layer at a time, or at once
    for (name, wanted, ways) in [("site", "--app", &[&["--data", "--app"][..], &["--app"]][..]), ("notes", "--data", &[&["--data"][..]])] {
        std::fs::create_dir(here.0.join("wanted")).ok();
        let made = here.command(&[name, wanted]).current_dir(here.0.join("wanted")).output().unwrap();
        assert_eq!(made.status.code(), Some(0));
        for steps in ways {
            let _ = std::fs::remove_dir_all(here.0.join(name));
            assert_eq!(here.new_package(&[name, "--cli"]).status.code(), Some(0));
            for step in steps.iter() {
                let out = here.command(&["--upgrade", step]).current_dir(here.0.join(name)).output().unwrap();
                assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(0), ""), "{step}");
                let said = text(&out.stdout);
                assert!(said.starts_with(&format!("{name}: added the ")) && said.contains("  changed  src/main.ft\n") && said.contains("\nfortis test .    # run its tests\n"), "{said}");
            }
            assert_eq!(bytes(&here.0.join(name)), bytes(&here.0.join("wanted").join(name)), "{name} grown by {steps:?}");
            let again = here.command(&["--upgrade", wanted]).current_dir(here.0.join(name)).output().unwrap();
            assert_eq!((again.status.code(), text(&again.stderr).as_str()), (Some(0), ""));
            assert!(text(&again.stdout).ends_with("already: nothing was changed\n"), "{}", text(&again.stdout));
            assert_eq!(bytes(&here.0.join(name)), bytes(&here.0.join("wanted").join(name)));
        }
    }
}

#[test]
fn growing_keeps_what_the_person_wrote_and_never_writes_over_it() {
    let here = Folder::new("kept");
    assert_eq!(here.new_package(&["tool", "--cli"]).status.code(), Some(0));
    let tool = here.0.join("tool");
    // a module both starters hold alike is the person's: it is kept as they changed it, and so is a file of their own
    std::fs::write(tool.join("src/commands.ft"), "// mine\n").unwrap();
    std::fs::write(tool.join("src/extra.ft"), "// mine too\n").unwrap();
    let out = here.new_package(&["tool", "--upgrade", "--data"]);
    assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(0), ""));
    assert!(text(&out.stdout).contains("\ncd tool\nfortis test .    # run its tests\n"), "{}", text(&out.stdout));
    assert_eq!(std::fs::read_to_string(tool.join("src/commands.ft")).unwrap(), "// mine\n");
    assert_eq!(std::fs::read_to_string(tool.join("src/extra.ft")).unwrap(), "// mine too\n");
    // a file the layer changes, changed by the person: nothing at all is written, and the files in the way are named
    std::fs::write(tool.join("src/main.ft"), "// my entry\n").unwrap();
    let before = bytes(&tool);
    let out = here.new_package(&["tool", "--upgrade", "--app"]);
    assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(1), ""));
    assert!(text(&out.stderr).starts_with("fortis new: nothing was changed: --upgrade --app writes the app layer, and these are in the way, changed since `fortis new` wrote them or a migration with the number of one it writes:\n  src/main.ft\nMove each"), "{}", text(&out.stderr));
    assert_eq!(bytes(&tool), before);
}

/// X-1416: AGENTS.md is compared outside its generated part, and the part is generated again from the grown package.
#[test]
fn growing_regenerates_the_briefing_and_compares_only_the_persons_text() {
    let here = Folder::new("briefed");
    let agents = |dir: &Path, args: &[&str]| Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("agents").args(args).arg(dir).env("FORTIS_ROOT", root()).output().unwrap();
    assert_eq!(here.new_package(&["tool", "--cli"]).status.code(), Some(0));
    let tool = here.0.join("tool");
    assert_eq!(agents(&tool, &["--check"]).status.code(), Some(0), "a new package's part is current");
    // a part the person changed (as --write does after a change) is not in the way, and the grown package's is current
    let text = std::fs::read_to_string(tool.join("AGENTS.md")).unwrap();
    std::fs::write(tool.join("AGENTS.md"), text.replace("- **Modules:** 2.", "- **Modules:** 3.")).unwrap();
    let out = here.new_package(&["tool", "--upgrade", "--data"]);
    assert_eq!((out.status.code(), text_of(&out.stderr).as_str()), (Some(0), ""));
    assert!(text_of(&out.stdout).contains("  changed  AGENTS.md\n"), "{}", text_of(&out.stdout));
    assert_eq!(agents(&tool, &["--check"]).status.code(), Some(0), "the grown package's part is current");
    // the person's own text changed: AGENTS.md is in the way, and nothing is written
    let text = std::fs::read_to_string(tool.join("AGENTS.md")).unwrap();
    std::fs::write(tool.join("AGENTS.md"), text.replace("# Working in this package", "# Working here")).unwrap();
    let before = bytes(&tool);
    let out = here.new_package(&["tool", "--upgrade", "--app"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text_of(&out.stderr).contains("\n  AGENTS.md\n"), "{}", text_of(&out.stderr));
    assert_eq!(bytes(&tool), before);
    // a grown package that does not check keeps the new starter's part, and is told to write it once it checks
    std::fs::write(tool.join("AGENTS.md"), text).unwrap();
    std::fs::write(tool.join("src/extra.ft"), "func broken() {\n  let x: Int = \"no\"\n}\n").unwrap();
    let out = here.new_package(&["tool", "--upgrade", "--app"]);
    assert_eq!((out.status.code(), text_of(&out.stderr).as_str()), (Some(0), ""));
    assert!(text_of(&out.stdout).ends_with("run fortis agents --write . once it does\n"), "{}", text_of(&out.stdout));
    let wanted = std::fs::read_to_string(root().join("reference/templates/app/AGENTS.md")).unwrap().replace("starter", "tool");
    assert_eq!(std::fs::read_to_string(tool.join("AGENTS.md")).unwrap(), wanted);
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn a_migration_of_the_persons_with_the_number_of_the_layers_is_in_the_way() {
    let here = Folder::new("numbered");
    assert_eq!(here.new_package(&["tool", "--cli"]).status.code(), Some(0));
    let tool = here.0.join("tool");
    std::fs::create_dir(tool.join("migrations")).unwrap();
    std::fs::write(tool.join("migrations/0001_mine.sql"), "CREATE TABLE mine (id INTEGER);\n").unwrap();
    // a folder where the layer writes a file is in the way too
    std::fs::create_dir_all(tool.join("src/notes.ft")).unwrap();
    let before = bytes(&tool);
    let out = here.new_package(&["tool", "--upgrade", "--data"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains(":\n  migrations/0001_mine.sql\n  src/notes.ft\n"), "{}", text(&out.stderr));
    assert_eq!(bytes(&tool), before);
    assert!(tool.join("src/notes.ft").is_dir());
}

/// A toolchain root beside the test's folder whose `cli` starter and `data` layer keep their errors in `src/errors.ft`,
/// the layer adding one (the owner's convention of 9 December 2026), and a `cli` package of it, `tool`, made by
/// `fortis new` with that toolchain.
fn errors_toolchain(here: &Folder) -> (PathBuf, PathBuf) {
    let root = here.0.join("errors-toolchain");
    let command = "export error UnknownCommand {\n  code: \"cli.unknown_command\"\n  payload { name: String }\n}\n";
    for (path, text) in [
        ("cli/project.yaml", "schema: fortis.project/v1\nname: starter\nversion: 0.1.0\n".to_string()),
        ("cli/src/main.ft", "// the command-line entry\n".to_string()),
        ("cli/src/errors.ft", format!("// The errors this package exports.\n\n{command}")),
        ("data/src/main.ft", "// the data layer's entry\n".to_string()),
        ("data/src/notes.ft", "// the data layer's model\n".to_string()),
        ("data/src/errors.ft", format!("// The errors this package exports.\n\n{command}\nexport error NoSuchNote {{\n  code: \"notes.no_such_note\"\n  payload {{ id: Int }}\n}}\n")),
    ] {
        let path = root.join("reference/templates").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    assert_eq!(here.command(&["tool", "--cli"]).env("FORTIS_ROOT", &root).output().unwrap().status.code(), Some(0));
    (root, here.0.join("tool"))
}

/// `src/errors.ft`, where a package keeps the errors it exports, is the person's to add to: growing the package keeps
/// it, and adds the layer's errors that it lacks at its end, by their names; one that it declares otherwise stops the
/// upgrade, which then writes nothing and names it.
#[test]
fn growing_keeps_the_persons_errors_and_adds_the_layers() {
    let here = Folder::new("errors");
    let (root, tool) = errors_toolchain(&here);
    let errors = tool.join("src/errors.ft");
    let mine = format!("{}\nexport error Busy {{\n  code: \"tool.busy\"\n}}\n", std::fs::read_to_string(&errors).unwrap());
    std::fs::write(&errors, &mine).unwrap();
    let out = here.command(&["tool", "--upgrade", "--data"]).env("FORTIS_ROOT", &root).output().unwrap();
    assert_eq!((out.status.code(), text(&out.stderr).as_str()), (Some(0), ""));
    let said = text(&out.stdout);
    assert!(said.contains("\n  kept     src/errors.ft (NoSuchNote added at its end)\n") && said.contains("\n  changed  src/main.ft\n") && said.contains("\n  new      src/notes.ft\n"), "{said}");
    assert_eq!(std::fs::read_to_string(&errors).unwrap(), format!("{mine}\nexport error NoSuchNote {{\n  code: \"notes.no_such_note\"\n  payload {{ id: Int }}\n}}\n"));
    let again = here.command(&["tool", "--upgrade", "--data"]).env("FORTIS_ROOT", &root).output().unwrap();
    assert!(text(&again.stdout).ends_with("already: nothing was changed\n"), "{}", text(&again.stdout));
}

#[test]
fn an_error_of_the_persons_with_the_name_of_the_layers_is_in_the_way() {
    let here = Folder::new("clash");
    let (root, tool) = errors_toolchain(&here);
    let errors = tool.join("src/errors.ft");
    let mine = format!("{}\nexport error NoSuchNote {{\n  code: \"tool.no_such_note\"\n}}\n", std::fs::read_to_string(&errors).unwrap());
    std::fs::write(&errors, &mine).unwrap();
    // a file in the way as well: both are named, and nothing at all is written
    std::fs::write(tool.join("src/main.ft"), "// my entry\n").unwrap();
    let before = bytes(&tool);
    let out = here.command(&["tool", "--upgrade", "--data"]).env("FORTIS_ROOT", &root).output().unwrap();
    assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(1), ""));
    assert_eq!(text(&out.stderr), "fortis new: nothing was changed: --upgrade --data writes the data layer, and these are in the way, \
        changed since `fortis new` wrote them or a migration with the number of one it writes:\n  src/main.ft\nMove each out of the \
        package's folder and run it again, then bring your changes into the new file.\nAnd src/errors.ft, which it keeps and adds \
        the layer's errors to, declares or imports these otherwise:\n  NoSuchNote (src/errors.ft:8)\nGive each of yours another name, and \
        change its uses, or write it as the layer does; then run it again.\n--upgrade grows a package that `fortis new NAME --cli` \
        or `--data` started.\n");
    assert_eq!(bytes(&tool), before);
    // a file that does not parse cannot be read for its errors: it is in the way, as any other changed file is
    std::fs::write(tool.join("src/main.ft"), "// the command-line entry\n").unwrap();
    std::fs::write(&errors, "export error {\n").unwrap();
    let out = here.command(&["tool", "--upgrade", "--data"]).env("FORTIS_ROOT", &root).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains(" writes:\n  src/errors.ft\nMove each"), "{}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(&errors).unwrap(), "export error {\n");
}

#[test]
fn upgrade_needs_a_package_and_a_layer() {
    let here = Folder::new("upgrade");
    for (args, status, words) in [
        (&["--upgrade", "--data"][..], 1, "holds no package"),
        (&["nowhere", "--upgrade", "--app"], 1, "holds no package"),
        (&["--upgrade"], 2, "start a new one with fortis new NAME\n"),
        (&["--upgrade", "--cli"], 2, "start a new one with fortis new NAME --cli\n"),
        (&["--upgrade", "--web"], 2, "start a new one with fortis new NAME --web\n"),
        (&["--upgrade", "--data", "--app"], 2, "ask for two packages"),
    ] {
        let out = here.new_package(args);
        assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(status), ""), "{args:?}");
        assert!(text(&out.stderr).contains(words), "{args:?}: {}", text(&out.stderr));
    }
    assert_eq!(std::fs::read_dir(&here.0).unwrap().count(), 0);
}

#[test]
fn a_template_that_cannot_be_read_makes_no_folder() {
    let here = Folder::new("unread");
    let toolchain = here.toolchain(&[("a.md".into(), b"starter".to_vec()), ("b.md".into(), vec![0xff])]);
    for args in [&["shop"][..], &["shop", "--web"]] {                // one file that is not UTF-8, and no `web` at all
        let out = here.command(args).env("FORTIS_ROOT", &toolchain).output().unwrap();
        assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(3), ""));
        assert!(text(&out.stderr).starts_with("fortis new: cannot read this toolchain's template "));
        assert!(!here.0.join("shop").exists());
    }
}

/// A write that fails part way: no file of the command may pass 1000 bytes, as on a full disk, and the second one would.
#[cfg(unix)]
#[test]
fn a_write_that_fails_leaves_nothing() {
    use std::os::unix::process::CommandExt;
    let here = Folder::new("full");
    let toolchain = here.toolchain(&[("a.md".into(), vec![b'a'; 10]), ("src/b.ft".into(), vec![b'b'; 5000])]);
    let mut command = here.command(&["shop"]);
    command.env("FORTIS_ROOT", &toolchain);
    // SAFETY: signal and setrlimit are async-signal-safe, and change only the child
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            libc::setrlimit(libc::RLIMIT_FSIZE, &libc::rlimit { rlim_cur: 1000, rlim_max: 1000 });
            Ok(())
        });
    }
    let out = command.output().unwrap();
    assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(3), ""));
    assert!(text(&out.stderr).starts_with("fortis new: cannot write shop/src/b.ft: "), "{}", text(&out.stderr));
    assert!(!here.0.join("shop").exists());
}

/// An interrupt as soon as the folder is there, with 3,000 files still to write: the folder is whole all the same.
#[cfg(unix)]
#[test]
fn an_interrupt_leaves_no_half_of_a_folder() {
    let here = Folder::new("interrupted");
    let many: Vec<(String, Vec<u8>)> = (0..3000).map(|n| (format!("src/f{n}.ft"), b"starter".to_vec())).collect();
    let toolchain = here.toolchain(&many);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let name = format!("shop{signal}");
        let mut child = here.command(&[&name]).env("FORTIS_ROOT", &toolchain).stdout(std::process::Stdio::null()).spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !here.0.join(&name).exists() {
            assert!(std::time::Instant::now() < deadline, "{name} was never made");
            std::thread::yield_now();
        }
        // SAFETY: the child is not yet waited for, so its ID is its own
        unsafe { libc::kill(child.id() as libc::pid_t, signal) };
        let status = child.wait().unwrap();
        assert_eq!(files(&here.0.join(&name)).len(), many.len(), "{status}");
    }
}
