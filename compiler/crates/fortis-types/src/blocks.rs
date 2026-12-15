//! Fenced blocks (LR 3.8): a block's tag selects the installed binding that checks and elaborates it, from the table
//! of `fortis_syntax::blocks::BINDINGS`; a tag that names no installed binding is `E-EMB-001`, whose correction
//! imports the module that installs a known tag (the Python checker's `Typer.block`).
use crate::typer::{ftok, Env, Typer};
use crate::types::*;
use fortis_diag::Json;
use fortis_syntax::view::N;

impl<'a> Typer<'a> {
    pub fn block(&mut self, node: N<'a>, env: &Env, expected: Option<&Type>) -> Type {
        let tk = ftok(node);
        let Ok(block) = fortis_syntax::blocks::scan_block(&tk.text, 0, tk.line, tk.col) else {
            return unknown("malformed block");
        };
        let known = fortis_syntax::blocks::binding(&block.tag);
        // the binding is installed by importing its module; local values never select a verifier
        let installed = known.filter(|b| self.dc.table.decls.iter().any(|(_, d)| d.module == b.module));
        match installed.map(|b| b.tag) {
            Some("html") => self.html_block(node, env, expected),
            Some("regex") => self.regex_block(node, env, expected),
            Some("sqlite") => self.sql_block(node, env, expected),
            _ => {
                let fields = Json::obj([("binding", Json::str(&block.tag)), ("context", Json::str(format!("{} block", block.tag)))]);
                let correction = known.map(|b| {
                    let line = self.path_toks.iter().find(|t| t.text == "import" && t.kind.as_str() == "KW").map_or(1, |t| t.line);
                    let text = format!("import {} {{ {} }}\n", b.module, b.anchor);
                    crate::decls::correction("import the binding's module", vec![crate::decls::edit(&self.dc.file, line, 1, 1, &text)])
                });
                self.rec_c("E-EMB-001", fortis_syntax::blocks::unbound_message(&block.tag), "LANG-16-01", tk, fields, correction);
                unknown("unbound block")
            }
        }
    }
}
