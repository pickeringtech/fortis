"""`fortis doctor` (X-1373): whether this computer has what Fortis needs, one line for each check, and for each problem the
fix. It reads and runs local programs only, each under a deadline, and never uses the network.

The checks, in order: what this Fortis is (installation.py); the Python that runs it; that its fortisc runs and is the
same version; that `fortis` and `fortisc` on PATH come from one install and version; for an install of install.sh, that
its bin is on PATH; what `fortis build` needs for native executables: Rust's rustc and cargo, as the build starts them
(in the toolchain's root, so RUSTUP_TOOLCHAIN chooses the Rust and a project's rust-toolchain.toml does not; D-2430),
and the C linker; for information only, the Visual Studio Code extension when `code` is on PATH; and, in a package's
folder, that its project.yaml reads.

Each check is a record {"kind": "doctor", "check", "status", "message", "fix"}: `status` is `ok`, `problem` or `info`, and
`fix` is empty when there is nothing to do. Exit status 0 when there is no problem, 1 otherwise."""
from __future__ import annotations

import os
import platform
import shutil
import subprocess
import sys

import installation

RUSTUP = "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
INSTALL = "curl -fsSL https://fortis.picktech.co.uk/install.sh | sh"
EDITORS = "https://fortis.picktech.co.uk/docs/guide/editors.html#visual-studio-code"
EXTENSION = "pickeringtech.fortis"
DEADLINE = 30


def record(check, status, message, fix=""):
    return {"kind": "doctor", "check": check, "status": status, "message": message, "fix": fix}


def ran(argv, cwd=None, deadline=DEADLINE):
    """(exit status, standard output, the first line of standard error) of a program, or (None, "", why) when it does not start
    or does not end in time."""
    try:
        r = subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=deadline)
    except subprocess.TimeoutExpired:
        return None, "", f"it did not answer within {deadline} s"
    except OSError as error:
        return None, "", error.strerror or str(error)
    err = r.stderr.decode("utf-8", "replace").strip().splitlines()
    return r.returncode, r.stdout.decode("utf-8", "replace"), err[0] if err else ""


def again(inst):
    """How to get this Fortis whole again."""
    if inst.kind == "checkout":
        return f"run `make` in {inst.root}"
    if inst.kind == "install.sh":
        return f"install it again: {INSTALL}"
    return "download it again: https://github.com/pickeringtech/fortis/releases"


def check_python():
    version = platform.python_version()
    if sys.version_info >= (3, 12):
        return record("python", "ok", f"Python {version} ({sys.executable})")
    return record("python", "problem", f"Python {version} is older than 3.12, which fortis needs",
                  "install Python 3.12 or later: https://www.python.org/downloads/")


def check_fortisc(inst, fortisc):
    if not os.path.isfile(fortisc):
        if inst.kind in ("checkout", "copy"):
            return record("fortisc", "problem", f"fortisc is not built ({fortisc})", f"run `make` in {inst.root}")
        return record("fortisc", "problem", f"fortisc is missing from {fortisc}", again(inst))
    code, out, why = ran([fortisc, "--version"])
    if code != 0:
        return record("fortisc", "problem", f"fortisc does not run: {why or f'exit status {code}'}", again(inst))
    said = out.strip()
    if said != f"fortisc {inst.version}":
        return record("fortisc", "problem", f"fortisc says `{said}`, and this fortis is {inst.version}", again(inst))
    # a build between two version bumps says the same version: in a checkout, its sources' times tell (F-14)
    import stale_compiler
    newer = stale_compiler.stale_source(fortisc, inst.root)
    if newer:
        return record("fortisc", "problem", f"fortisc is older than {stale_compiler.shown(newer, inst.root)}, a source it is built from",
                      f"run `make` in {inst.root}")
    return record("fortisc", "ok", f"fortisc {inst.version} runs ({fortisc})")


def version_of(root):
    release = installation.release_of(root)
    return str(release.get("version", "?")) if release else installation.checkout_version(root)


def check_commands(inst):
    """`fortis` and `fortisc` on PATH: both there, and from one install and version."""
    fix = "add this line to your shell's start-up file, then open a new terminal: " + installation.path_line(inst.bin_folders())
    found = {name: shutil.which(name) for name in installation.COMMANDS}
    missing = [name for name, path in found.items() if path is None]
    if missing:
        what = " and ".join(missing)
        return record("commands", "problem", f"{what} {'is' if len(missing) == 1 else 'are'} not on your PATH", fix)
    roots = {name: installation.toolchain_of(path) for name, path in found.items()}
    for name, root in roots.items():
        if root is None:
            return record("commands", "problem", f"the {name} on your PATH ({found[name]}) is not a Fortis that doctor knows",
                          f"remove {found[name]} or put Fortis's folder before it on your PATH: " + installation.path_line(inst.bin_folders()))
    versions = {name: version_of(root) for name, root in roots.items()}
    if roots["fortis"] != roots["fortisc"] or versions["fortis"] != versions["fortisc"]:
        said = ", ".join(f"{name} is {versions[name]} at {found[name]}" for name in installation.COMMANDS)
        return record("commands", "problem", f"fortis and fortisc on your PATH come from two installs: {said}",
                      "remove the one you do not use, or put the other's folder first on your PATH: " + installation.path_line(inst.bin_folders()))
    whose = "this Fortis" if os.path.realpath(roots["fortis"]) == os.path.realpath(inst.root) else f"Fortis at {roots['fortis']}, not this one"
    return record("commands", "ok", f"fortis and fortisc on your PATH are {whose}, {versions['fortis']} ({found['fortis']})")


def check_home_path(inst):
    """For an install of install.sh: its bin folder is on PATH."""
    folder = os.path.join(inst.home, "bin")
    entries = [os.path.realpath(p) for p in os.environ.get("PATH", "").split(os.pathsep) if p]
    if os.path.realpath(folder) in entries:
        return record("path", "ok", f"{folder} is on your PATH")
    return record("path", "problem", f"{folder}, where install.sh put fortis, is not on your PATH",
                  "add this line to your shell's start-up file, then open a new terminal: " + installation.path_line([folder]))


def check_rust(root):
    """rustc and cargo, as `fortis build` starts them: in the toolchain's root, where only RUSTUP_TOOLCHAIN chooses the Rust."""
    chosen = os.environ.get("RUSTUP_TOOLCHAIN", "")
    need = "fortis build needs it to make native executables"
    releases = {}
    for tool in ("rustc", "cargo"):
        path = shutil.which(tool)
        if path is None:
            return record("rust", "problem", f"{tool} is not on your PATH, and {need}", f"install Rust: {RUSTUP}")
        code, out, why = ran([path, "-vV"], cwd=root)
        if code != 0:
            if chosen:
                return record("rust", "problem", f"{tool} does not run the Rust that RUSTUP_TOOLCHAIN={chosen} chooses: {why}",
                              f"rustup toolchain install {chosen}, or unset RUSTUP_TOOLCHAIN")
            if "rustup" in why and "default" in why:
                return record("rust", "problem", f"{tool} does not run, because rustup has no default Rust", "rustup default stable")
            return record("rust", "problem", f"{tool} does not run: {why or f'exit status {code}'}", f"install Rust again: {RUSTUP}")
        releases[tool] = dict(line.split(": ", 1) for line in out.splitlines() if ": " in line)
    rustc = releases["rustc"]
    message = f"Rust {rustc.get('release', '?')} for {rustc.get('host', '?')}, for fortis build"
    if chosen:
        message += f", as RUSTUP_TOOLCHAIN={chosen} chooses"
    return record("rust", "ok", message)


def distribution():
    """This Linux's ID and the IDs it is like, from /etc/os-release."""
    ids = []
    try:
        with open("/etc/os-release", encoding="utf-8") as stream:
            for line in stream:
                key, _, value = line.strip().partition("=")
                if key in ("ID", "ID_LIKE"):
                    ids += value.strip("\"'").split()
    except OSError:
        pass
    return ids


def compiler_fix():
    ids = distribution()
    for names, command in ((("debian", "ubuntu"), "sudo apt install gcc"), (("fedora", "rhel", "centos"), "sudo dnf install gcc"),
                           (("alpine",), "sudo apk add build-base"), (("arch",), "sudo pacman -S gcc"),
                           (("opensuse", "suse", "sles"), "sudo zypper install gcc")):
        if any(n in ids for n in names):
            return command
    return "install gcc or clang from your system's packages"


def check_linker():
    """The C linker driver that rustc runs for a native executable: `cc`, which on macOS comes with the command line tools."""
    need = "fortis build needs it to link native executables"
    if sys.platform == "darwin":
        code, _, _ = ran(["xcode-select", "-p"])
        if code != 0:
            return record("linker", "problem", f"the Xcode command line tools, which hold the C linker, are not installed, and {need}",
                          "xcode-select --install")
    cc = shutil.which("cc")
    if cc is None:
        return record("linker", "problem", f"there is no C compiler (cc) on your PATH, and {need}",
                      "xcode-select --install" if sys.platform == "darwin" else compiler_fix())
    return record("linker", "ok", f"the C linker is {cc}")


def check_vscode():
    """For information: whether Visual Studio Code, when it is on PATH, has the Fortis extension."""
    code_cli = shutil.which("code")
    if code_cli is None:
        return None
    code, out, why = ran([code_cli, "--list-extensions"])
    if code != 0:
        return record("vscode", "info", f"Visual Studio Code did not list its extensions: {why or f'exit status {code}'}")
    if EXTENSION in (line.strip().lower() for line in out.splitlines()):
        return record("vscode", "info", "Visual Studio Code has the Fortis extension")
    return record("vscode", "info", "Visual Studio Code does not have the Fortis extension", f"set it up as {EDITORS} says")


def check_package(folder):
    """In a package's folder: its project.yaml reads."""
    manifest = os.path.join(folder, "project.yaml")
    if not os.path.isfile(manifest):
        return None
    import project
    import resolve
    try:
        package = project.Package(folder)
    except project.ManifestError as error:
        r = resolve.manifest_record(error, manifest)
        return record("package", "problem", r["message"],
                      f"correct line {r['line']} of project.yaml; `fortis check .` gives the record ({r['code']}) with its correction")
    except Exception as error:      # noqa: BLE001  (whatever stops the package from loading is a problem to report, not a crash)
        return record("package", "problem", f"the package does not load: {error}", "correct it; `fortis check .` gives the record")
    return record("package", "ok", f"project.yaml reads: package {package.name} {package.version}")


def checks(root, fortisc, folder):
    inst = installation.of(root)
    out = [record("install", "info", inst.describe()), check_python(), check_fortisc(inst, fortisc), check_commands(inst)]
    if inst.kind == "install.sh":
        out.append(check_home_path(inst))
    out += [check_rust(root), check_linker(), check_vscode(), check_package(folder)]
    return [r for r in out if r is not None]


def text(r):
    line = f"{r['status']:<8} {r['check']:<9} {r['message']}"
    return f"{line}; fix: {r['fix']}" if r["fix"] else line


def main(argv, root, fortisc, fmt=None):
    """`fortis doctor [--format json|text]`."""
    if argv or fmt not in (None, "json", "text"):
        sys.stderr.write("usage: fortis doctor [--format json|text]\n")
        return 2
    import diagnostics
    found = checks(root, fortisc, os.getcwd())
    as_json = (fmt == "json") if fmt else not sys.stdout.isatty()
    for r in found:
        print(diagnostics.to_json_line(r) if as_json else text(r))
    problems = sum(r["status"] == "problem" for r in found)
    if not as_json:
        print("every check passes" if not problems else f"{problems} problem{'s' if problems != 1 else ''}")
    return 1 if problems else 0
