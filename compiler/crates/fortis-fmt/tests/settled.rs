//! D-2386: one check of a package finds the modules `fmt` only lays out. It must find exactly the modules that every
//! stage before the layout leaves alone, and their layout must be the text those stages give.
use fortis_fmt::{format_file, format_migrating_options_in, migrate, Settled, Unit};
use std::path::{Path, PathBuf};

/// Each module with its text and whether it is settled in a package that checks, in one that does not, and under
/// `--no-migrate` in one that checks.
const MODULES: &[(&str, &str, [bool; 3])] = &[
    ("rules", "export contract Fast {\n  pure\n}\n", [true, true, true]),
    ("plain", "export func  plain( n:Int )Int=>n\n\n\n\nfunc unused( ) { }\n", [true, true, true]),
    ("voids", "func nothing() Void {\n}\n", [false, false, false]),
    ("marker", "func mark() Int {\n  let mut xs = List.of(1)\n  editable xs.push(2)\n  return xs.count()\n}\n", [false, true, false]),
    ("facts", "import settled.pkg.rules { Fast }\n\nFast func double(n: Int) Int => Int.wrappingAdd(n, n)\n", [false, true, false]),
    ("arms", "func arm(n: Int) Int => match n {\n  1 => 0\n  2 => 0\n  otherwise => n\n}\n", [false, true, false]),
    ("handler", "try func ok() Int => 1\n\ntest \"handled\" {\n  expect (ok() or fail) == 1\n}\n", [false, false, true]),
];

fn package(tag: &str, extra: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-settled-{tag}-{}", std::process::id())).join("settled.pkg");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "schema: fortis.project/v1\nname: settled.pkg\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n").unwrap();
    for (name, text) in extra {
        std::fs::write(dir.join("src").join(format!("{name}.ft")), text).unwrap();
    }
    dir
}

/// `fmt`'s text for a module through every stage.
fn staged(src: &str, dir: &Path, file: &Path, migrating: bool) -> String {
    let migrated = if migrating { migrate::migrate(src, false, &migrate::facts_in_package(dir, file)) } else { src.to_string() };
    format_migrating_options_in(&migrated, Unit::Package { dir, file }, migrating).unwrap().0
}

fn judge(tag: &str, main: &str, column: usize) {
    let mut texts: Vec<(&str, &str)> = MODULES.iter().map(|(name, text, _)| (*name, *text)).collect();
    texts.push(("main", main));
    let dir = package(tag, &texts);
    let migrating = column != 2;
    let settled = Settled::of(&dir, None, migrating);
    for (name, text, want) in MODULES {
        let file = dir.join("src").join(format!("{name}.ft"));
        let only = settled.only_laid_out(&file, text, false);
        let full = staged(text, &dir, &file, migrating);
        assert_eq!(only, want[column], "{tag}: {name}: {full}");
        if only {
            assert_eq!(format_file(text, Unit::Package { dir: &dir, file: &file }).unwrap(), full, "{tag}: {name}");
        }
        // another text than the one that was judged is never settled by that judgement
        assert!(!settled.only_laid_out(&file, &format!("{text}\n"), false));
        // the same module from an editor's buffer, whatever its file holds
        std::fs::write(&file, "const other = 1\n").unwrap();
        assert_eq!(Settled::of(&dir, Some((&file, text)), migrating).only_laid_out(&file, text, false), want[column], "{tag}: {name} from a buffer");
        std::fs::write(&file, text).unwrap();
    }
    std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

const MAIN: &str = "func main() {\n}\n";

#[test]
fn a_package_that_checks() {
    judge("checks", MAIN, 0);
}

#[test]
fn a_package_with_a_type_error_is_laid_out_without_typed_rewrites() {
    judge("error", "func main() {\n  let n: Int = true\n  discard n\n}\n", 1);
}

#[test]
fn a_package_that_checks_without_migration() {
    judge("no-migrate", MAIN, 2);
}

#[test]
fn a_package_that_does_not_load_has_no_settled_module() {
    let dir = package("unloaded", &[("plain", MODULES[1].1), ("main", MAIN)]);
    std::fs::write(dir.join("project.yaml"), "unknown: 1\n").unwrap();
    let file = dir.join("src").join("plain.ft");
    assert!(!Settled::of(&dir, None, true).only_laid_out(&file, MODULES[1].1, false));
    std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}
