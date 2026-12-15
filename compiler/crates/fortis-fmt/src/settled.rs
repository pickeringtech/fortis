//! The modules of a package that `fortis fmt` only lays out, found by one check of the package (D-2386).
//!
//! Each stage before the layout (`migrate`, `old_forms`, `conversions`, the reading forms, the inferred facts) checks the
//! whole package with the module's text in it, and each module went through every stage: formatting the 16 modules of
//! examples/apps/ledger checked it 64 times. On a module with nothing to rewrite, every stage sees the same check of the
//! same texts, so one check answers them all, for every module of the package at once. A module that any stage would
//! change or write a note on is not settled, and goes through the stages as before.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fortis_diag::paths::canonical;
use fortis_syntax::view::N;
use fortis_syntax::{Parsed, Token};
use fortis_types::check::check_units_with;
use fortis_types::{facts, redundant};

/// The settled modules of one package: each one's file, and the text it was judged with.
pub struct Settled {
    modules: HashMap<PathBuf, String>,
    migrating: bool,
}

impl Settled {
    /// The settled modules of the package at `dir`, as its files are now, with `text` in place of one file's own text
    /// when given; `migrating` is false under `--no-migrate`. A package that does not load or resolve has none.
    pub fn of(dir: &Path, text: Option<(&Path, &str)>, migrating: bool) -> Settled {
        let home = canonical(dir).ok();
        let given = text.and_then(|(file, src)| Some((canonical(file).ok()?, src)));
        // the text, and whether a stage that needs a check with no record would change it
        let mut found: Vec<(PathBuf, String, bool)> = Vec::new();
        let records = check_units_with(dir, text, |ty, file, parsed| {
            let Some(file) = canonical(file).ok().filter(|f| home.as_ref().is_some_and(|h| f.starts_with(h))) else { return };
            let src = match &given {
                Some((of, src)) if *of == file => src.to_string(),
                _ => match std::fs::read_to_string(&file) {
                    Ok(src) => src,
                    Err(_) => return,
                },
            };
            // the stages check the text as it is written, so the tree that was checked must be that text's own
            let Ok(own) = fortis_syntax::parse_module(&src) else { return };
            if !same_tokens(&own, parsed) || !plain(&own, &src) {
                return;
            }
            let typed = typed(&own, &src, ty, migrating);
            found.push((file, src, typed));
        });
        // every stage leaves a module of a package with any record as it is, after its `Void` results and modifiers
        let accepted = records.as_ref().is_some_and(|r| r.iter().all(redundant::proof_warning));
        let modules = found.into_iter().filter(|(_, _, typed)| !(accepted && *typed)).map(|(file, src, _)| (file, src)).collect();
        Settled { modules, migrating }
    }

    /// The settled modules as the caller judged them, for one module whose package's check it already has (the language
    /// server's; D-2422): `file` with the text `src` when `settled`, else none. A module is settled when its text is
    /// `plain`, and, in a package whose check has no record, when no stage would rewrite it (`typed`), as `of` judges each
    /// module.
    pub fn judged(file: &Path, src: &str, settled: bool, migrating: bool) -> Settled {
        let modules = canonical(file).ok().filter(|_| settled).map(|f| (f, src.to_string())).into_iter().collect();
        Settled { modules, migrating }
    }

    /// Whether formatting the module at `file`, whose text is `src`, only lays it out (`format_file`); `entry` as in
    /// `migrate::migrate`.
    pub fn only_laid_out(&self, file: &Path, src: &str, entry: bool) -> bool {
        canonical(file).ok().and_then(|f| self.modules.get(&f)).is_some_and(|judged| judged == src) && !(self.migrating && crate::migrate::pending(src, entry))
    }
}

/// Whether every stage leaves a module whose parse is `own` and text `src` as it is, after its `Void` results and its
/// modifiers' order, whatever the check of its package gives (`of`).
pub fn plain(own: &Parsed, src: &str) -> bool {
    redundant::void_returns(own).is_empty() && crate::canonical_modifiers(src) == src
}

/// Whether a stage that needs a check with no record would change the module (`of`): `ty` is its typer after its final
/// pass in the package's check.
pub fn typed(own: &Parsed, src: &str, ty: &fortis_types::typer::Typer, migrating: bool) -> bool {
    let reading = fortis_types::migrate::found(own, src, ty);
    !ty.redundant_markers.is_empty()
        || ty.dc.records.iter().any(|r| redundant::proof_warning(r) && r.correction.is_some())
        || (migrating && crate::conversions::pending(src, N::new(&own.root, &own.toks), ty))
        || reading.iter().any(|edit| migrating || !crate::retired(edit))
        || !facts::contract_facts(own, ty).is_empty()
}

fn same_tokens(a: &Parsed, b: &Parsed) -> bool {
    let place = |t: &Token| (t.kind, t.line, t.col);
    a.toks.len() == b.toks.len() && a.toks.iter().zip(&b.toks).all(|(x, y)| place(x) == place(y) && x.text == y.text)
}
