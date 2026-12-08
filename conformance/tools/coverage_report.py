#!/usr/bin/env python3
"""Publish line coverage without a percentage gate (R22, X-776).

Python uses coverage.py. The offline Rust equivalent uses rustc's LLVM coverage
instrumentation and llvm-cov's own line totals, per-file segments and HTML report.
It needs the LLVM tools matching rustc, not registry crates or test-count proxies.
"""
import argparse
import html
import json
import os
from pathlib import Path
import shutil
import sys
import time
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from soundness_check import ROOT, command, write_json


def totals(files):
    lines = sum(f['lines'] for f in files.values())
    covered = sum(f['covered'] for f in files.values())
    return {'lines': lines, 'covered': covered,
            'percent': round(100 * covered / lines, 2) if lines else None, 'files': files}


def python_lines(raw):
    groups = {'checker': {}, 'interpreter': {}}
    for name, data in raw['files'].items():
        path = Path(name)
        if path.is_absolute():
            try:
                name = path.relative_to(ROOT).as_posix()
            except ValueError:
                continue
        # a report's file names are `/` paths on every host: grouped by their first part, and ROOT / name's pages
        name = name.replace(os.sep, '/')
        group = name.split('/')[0]
        if group not in groups:
            continue
        hits = data['executed_lines']
        missed = data['missing_lines']
        groups[group][name] = {'covered': len(hits), 'lines': len(hits) + len(missed),
                              'hits': {str(i): 1 for i in hits} | {str(i): 0 for i in missed},
                              'excluded': data.get('excluded_lines', [])}
    return {group: totals(files) for group, files in groups.items()}


def segment_lines(segments):
    """Materialise LLVM's counted source spans; gap regions have no line hits.

    Totals come directly from llvm-cov's summary, which knows macro expansions
    and multiple regions per line. These spans provide a useful source overlay.
    """
    lines = {}
    for index, segment in enumerate(segments):
        line, column, count, has_count, _, *gap = segment
        if not has_count or (gap and gap[0]):
            continue
        end_line, end_column = segments[index + 1][:2] if index + 1 < len(segments) else (line, column + 1)
        stop = end_line + (end_column > 1)
        for n in range(line, max(line + 1, stop)):
            lines[n] = max(lines.get(n, 0), count)
    return lines


def workspace_crates():
    workspace = tomllib.loads((ROOT / 'compiler/Cargo.toml').read_text(encoding='utf-8'))
    return {f'compiler/{member}': tomllib.loads((ROOT / 'compiler' / member / 'Cargo.toml').read_text(encoding='utf-8'))['package']['name']
            for member in workspace['workspace']['members']}


def rust_lines(raw):
    groups = {}
    crates = workspace_crates()
    for unit in raw['data']:
        for data in unit['files']:
            try:
                name = Path(data['filename']).resolve().relative_to(ROOT).as_posix()
            except ValueError:
                continue
            crate = next((crate for directory, crate in crates.items() if name.startswith(directory + '/')), None)
            if crate is None:
                continue
            summary = data['summary']['lines']
            groups.setdefault(crate, {})[name] = {
                'lines': summary['count'], 'covered': summary['covered'],
                'hits': segment_lines(data.get('segments', []))}
    return {group: totals(files) for group, files in groups.items()}


def source_html(name, source, hits):
    rows = []
    hits = {int(k): v for k, v in hits.items()}
    for n, line in enumerate(source.splitlines(), 1):
        cls = 'covered' if hits.get(n, 0) > 0 else 'missed' if n in hits else 'uncounted'
        rows.append(f'<tr class="{cls}"><td>{n}</td><td>{hits.get(n, "")}</td><td><pre>{html.escape(line)}</pre></td></tr>')
    return ('<!doctype html><meta charset="utf-8"><title>' + html.escape(name) + '</title>'
            '<style>body{font:16px monospace}td{padding:0 8px}pre{margin:0}.covered{background:#d9f3df}'
            '.missed{background:#ffd9d9}.uncounted{color:#555}</style><h1>' + html.escape(name) +
            '</h1><table>' + ''.join(rows) + '</table>')


def llvm_tools(sysroot):
    # rustup's llvm-tools-preview is version-matched; distribution Rust usually
    # supplies matching tools on PATH. A version mismatch is reported by merge.
    for lib in Path(sysroot, 'lib/rustlib').glob('*/bin'):
        if (lib / 'llvm-cov').is_file() and (lib / 'llvm-profdata').is_file():
            return str(lib / 'llvm-cov'), str(lib / 'llvm-profdata')
    cov, prof = shutil.which('llvm-cov'), shutil.which('llvm-profdata')
    return (cov, prof) if cov and prof else None


def clear_reports(out):
    """A new measurement cannot inherit reports from a previous commit."""
    for name in ('python.json', 'rust.json', 'report.json', 'index.html'):
        (out / name).unlink(missing_ok=True)
    for name in ('python-html', 'rust-html', 'source'):
        if (out / name).exists():
            shutil.rmtree(out / name)
    for path in out.glob('command-*.log'):
        path.unlink()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--out', type=Path, default=ROOT / 'build/coverage')
    ap.add_argument('--seconds', type=int, default=1500)
    ap.add_argument('--language', choices=('python', 'rust', 'both'), default='both')
    args = ap.parse_args(argv)
    if args.seconds <= 0:
        ap.error('seconds must be positive')
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    clear_reports(out)
    deadline = time.monotonic() + args.seconds
    report = {'version': 1, 'revision': '', 'language': args.language, 'commands': [], 'groups': {}, 'errors': [],
              'workload': 'Python unit suite and Rust workspace unit/integration tests',
              'exclusions': ['Python child processes are not measured; generated Fortis programs are a separate workload.',
                             'Rust standard library, dependencies outside workspace members, and generated native programs are excluded.',
                             'Rust reports instrumented crate files; source not linked into any test executable is listed as unmeasured.',
                             'Line coverage is implementation evidence, never a percentage gate.']}
    def run(argv, env=None):
        obs = command(argv, max(0, deadline - time.monotonic()), env)
        number = len(report['commands'])
        log = out / f'command-{number:02d}.log'
        log.write_text(obs.stdout + '\n' + obs.stderr, errors='backslashreplace', encoding='utf-8', newline='')
        report['commands'].append({'argv': list(map(str, argv)), 'status': obs.status,
                                   'problem': obs.problem, 'seconds': obs.seconds, 'log': log.name})
        return obs
    report['revision'] = run(['git', 'rev-parse', 'HEAD']).stdout.strip()
    if args.language in ('python', 'both'):
        env = {**os.environ, 'COVERAGE_FILE': str(out / '.coverage')}
        raw = out / 'python.json'
        # Do not reuse stale reports when a tool cannot run on this checkout.
        raw.unlink(missing_ok=True)
        # One process: coverage.py does not follow the runner's forked workers.
        obs = run([sys.executable, '-m', 'coverage', 'run', '--source=checker,interpreter',
                   'conformance/tools/unit_check.py', '--jobs', '1'], env)
        if obs.status != 0 or obs.problem:
            report['errors'].append('Python coverage workload failed or coverage.py is unavailable; see its command log.')
        export = run([sys.executable, '-m', 'coverage', 'json', '-o', raw], env)
        rendered = run([sys.executable, '-m', 'coverage', 'html', '-d', out / 'python-html'], env)
        if rendered.status != 0 or rendered.problem:
            report['errors'].append('Python source report failed; see its command log.')
        if export.status == 0 and raw.is_file():
            report['groups'].update(python_lines(json.loads(raw.read_text(encoding='utf-8'))))
    if args.language in ('rust', 'both'):
        sysroot = run(['rustc', '--print', 'sysroot']).stdout.strip()
        tools = llvm_tools(sysroot)
        if not tools:
            report['errors'].append('LLVM tools unavailable. Install llvm-tools-preview for this rustc or matching llvm-cov/llvm-profdata.')
        else:
            llvm_cov, llvm_profdata = tools
            counters = out / 'counters'
            counters.mkdir(exist_ok=True)
            for file in counters.glob('*.profraw'):
                file.unlink()
            env = {**os.environ, 'CARGO_INCREMENTAL': '0', 'RUSTFLAGS': '-C instrument-coverage -C debuginfo=0',  # coverage maps need no DWARF; keeps the build inside a hosted runner's disk
                   'LLVM_PROFILE_FILE': str(counters / '%p-%m.profraw'),
                   'CARGO_TARGET_DIR': str(out / 'rust-target')}
            obs = run(['cargo', 'test', '--offline', '--workspace', '--manifest-path', 'compiler/Cargo.toml',
                       '--message-format=json', '--no-fail-fast'], env)
            if obs.status != 0 or obs.problem:
                report['errors'].append('Rust coverage workload failed or timed out; available counters are still reported.')
            objects = []
            for line in obs.stdout.splitlines():
                try:
                    record = json.loads(line)
                except ValueError:
                    continue
                if record.get('reason') == 'compiler-artifact' and record.get('executable') and record.get('profile', {}).get('test'):
                    objects.append(record['executable'])
            raw_counters = sorted(counters.glob('*.profraw'))
            if not objects or not raw_counters:
                report['errors'].append('No instrumented Rust test executables or counters; coverage is unavailable, not zero.')
            else:
                merged_counters = out / 'merged.profdata'
                merged = run([llvm_profdata, 'merge', '-sparse', *raw_counters, '-o', merged_counters])
                # Raw counters are large once many test processes ran; free the space the reports need.
                for file in raw_counters:
                    file.unlink(missing_ok=True)
                if merged.status != 0:
                    report['errors'].append('LLVM counter merge failed; the LLVM version must match rustc.')
                else:
                    # llvm-cov export may exceed the command log limit. Its JSON
                    # is streamed directly to a file by a bounded wrapper process.
                    export_args = [llvm_cov, 'export', '-instr-profile', str(merged_counters), objects[0]]
                    for obj in objects[1:]:
                        export_args += ['-object', obj]
                    export_args += ['-ignore-filename-regex', '(/rustc/|/.cargo/)']
                    raw = out / 'rust.json'
                    helper = ('import subprocess,sys; '
                              'f=open(sys.argv[1],"wb"); '
                              'sys.exit(subprocess.run(sys.argv[2:],stdout=f,timeout=120).returncode)')
                    exported = run([sys.executable, '-I', '-c', helper, raw, *export_args])
                    if exported.status == 0 and raw.is_file():
                        report['groups'].update(rust_lines(json.loads(raw.read_text(encoding='utf-8'))))
                    else:
                        report['errors'].append('LLVM export failed; see its command log.')
                    show_args = [llvm_cov, 'show', '-format=html', '-output-dir=' + str(out / 'rust-html'),
                                 '-instr-profile', str(merged_counters), objects[0]]
                    for obj in objects[1:]:
                        show_args += ['-object', obj]
                    rendered = run(show_args + ['-ignore-filename-regex', '(/rustc/|/.cargo/)'])
                    if rendered.status != 0 or rendered.problem:
                        report['errors'].append('LLVM source report failed; see its command log.')
                    # The instrumented build is not published; the runner's disk is needed for the pages below.
                    shutil.rmtree(out / 'rust-target', ignore_errors=True)
    # Whatever happened above, the raw counters and instrumented build are not published; free their disk space.
    shutil.rmtree(out / 'rust-target', ignore_errors=True)
    shutil.rmtree(out / 'counters', ignore_errors=True)
    measured = {name for group in report['groups'].values() for name in group['files']}
    report['unmeasured_rust_files'] = sorted(p.relative_to(ROOT).as_posix() for directory in workspace_crates()
                                            for p in (ROOT / directory).rglob('*.rs') if p.relative_to(ROOT).as_posix() not in measured)
    report['status'] = 'partial' if report['errors'] else 'complete'
    report['engines'] = {'python': 'coverage.py', 'rust': 'rustc instrument-coverage and LLVM line counters (offline equivalent)'}
    pages = out / 'source'
    pages.mkdir(exist_ok=True)
    rows = []
    for name, group in sorted(report['groups'].items()):
        rows.append(f'<tr><td>{html.escape(name)}</td><td>{group["covered"]}</td><td>{group["lines"]}</td><td>{group["percent"]}</td></tr>')
        for path, data in group['files'].items():
            source = ROOT / path
            if source.is_file():
                page = pages / (path.replace('/', '__') + '.html')
                page.write_text(source_html(path, source.read_text(encoding='utf-8'), data['hits']), encoding='utf-8', newline='')
    write_json(out / 'report.json', report)
    (out / 'index.html').write_text('<!doctype html><meta charset="utf-8"><title>Fortis line coverage</title>'
                                  '<h1>Fortis line coverage</h1><p>' + html.escape(report['revision']) + '</p>'
                                  '<p>Status: ' + report['status'] + '. Coverage percentages are reports, never gates.</p>'
                                  '<p><a href="python-html/index.html">Python source</a> '
                                  '<a href="rust-html/index.html">Rust source</a> <a href="report.json">Commands and exclusions</a></p>'
                                  '<table><tr><th>Component</th><th>Covered</th><th>Lines</th><th>Percent</th></tr>' + ''.join(rows) + '</table>', encoding='utf-8', newline='')
    print(json.dumps({k: v for k, v in report.items() if k not in ('groups', 'unmeasured_rust_files')}))
    return 0  # An unavailable measurement is published explicitly; it is not a gate.


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
