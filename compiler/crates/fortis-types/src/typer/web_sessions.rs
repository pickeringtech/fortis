//! Cookie-session checks, shared with checker/web_sessions.py (Platform 8.2).
use super::*;
type Param = (String, Type, String);

impl<'a> Typer<'a> {
    pub fn prepare_web_sessions(&mut self, tree: N<'a>) {
        self.web_session_heads = crate::heads::heads_of_tree(tree).into_iter().map(|h| (self.dc.clone(), h)).collect();
        if let Some(entry) = self.dc.entry_module.as_ref().filter(|e| **e != self.module) {
            for (index, lib) in self.dc.sess.libs.libs.iter().enumerate() {
                let Some(module) = lib.modules.get(entry) else { continue };
                let heads = crate::heads::heads_of_tree(module.tree());
                if !heads.is_empty() {
                    // the entry module's declarations, under its own file: loading a module's tree authorises the
                    // file's generated model code only against that file's own tree, so the tree of another
                    // module under this module's file revoked this module's (D-2557)
                    let mut home = DeclChecker::new(self.dc.sess, index, &module.path, entry, &module.package);
                    home.entry_module = self.dc.entry_module.clone();
                    home.load(module.tree(), false);
                    self.web_session_heads.extend(heads.into_iter().map(|h| (home.clone(), h)));
                }
                break;
            }
        }
    }

    fn session_body_at(&self, tok: &Token) -> Option<N<'a>> {
        let holds = |body: &N<'a>| {
            let ts = body.tokens();
            ts.first().zip(ts.last()).is_some_and(|(first, last)|
                (first.line, first.col) <= (tok.line, tok.col) && (tok.line, tok.col) <= (last.line, last.col))
        };
        let found = self.dc.table.decls.values().filter(|d| d.module == self.module)
            .flat_map(|d| d.sig.iter().chain(d.methods.values()))
            .filter_map(|s| s.body).filter(|body| holds(body))
            .min_by_key(|body| body.tokens().len());
        // a test's body is no declaration's: the proof follows its locals as a function's (D-2871)
        found.or_else(|| self.test_block.filter(|block| holds(block)))
    }

    fn session_api_only(&self, e: Option<N<'a>>, body: Option<N<'a>>, seen: &[Vec<(usize, usize)>]) -> bool {
        let Some(e) = e else { return false };
        if seen.len() > 32 { return false }
        let mut ts: Vec<_> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        while ts.first().is_some_and(|t| matches!(t.text.as_str(), "move" | "copy")) { ts.remove(0); }
        let key: Vec<_> = ts.iter().map(|t| (t.line, t.col)).collect();
        if ts.is_empty() || seen.contains(&key) { return false }
        let mut seen = seen.to_vec();
        seen.push(key);
        // Failure propagation preserves the successful adapter; recovery may replace it.
        if let Some(outcome) = e.find("outcomeExpr") {
            let words = outcome.direct_tokens();
            if outcome.tokens().iter().map(|t| (t.line, t.col)).eq(e.tokens().iter().map(|t| (t.line, t.col))) && words.len() >= 2 && words[0].text == "or" && words[1].text == "fail" {
                return self.session_api_only(outcome.child_node("coalesceExpr"), body, &seen);
            }
        }
        if let Some(body) = body {
            let use_at = (ts[0].line, ts[0].col);
            for closure in body.find_all("lambda") {
                let span = closure.tokens();
                if span.first().zip(span.last()).is_some_and(|(first, last)| (first.line, first.col) <= use_at && use_at <= (last.line, last.col)) {
                    if closure.find("lambdaParams").is_some_and(|params| params.find_all("lambdaParam").iter().any(|p| p.tokens()[0].text == ts[0].text)) { return false }
                }
            }
        }
        if ts.len() == 1 {
            let Some(body) = body else { return false };
            let use_at = (ts[0].line, ts[0].col);
            let bindings: Vec<_> = body.find_all("block").into_iter().filter(|block| {
                let span = block.tokens();
                span.first().zip(span.last()).is_some_and(|(first, last)| (first.line, first.col) <= use_at && use_at <= (last.line, last.col))
            }).flat_map(|block| block.child_nodes("statement")).filter_map(|statement| statement.child_node("letStmt"))
                .filter(|n| {
                    let words = n.direct_tokens();
                    words.get(1).is_some_and(|t| t.text == ts[0].text) && (words[0].line, words[0].col) < use_at
                }).collect();
            if bindings.len() != 1 || bindings[0].direct_tokens().iter().any(|t| t.text == "mut") { return false }
            return self.session_api_only(bindings[0].find("expr"), Some(body), &seen);
        }
        let Some(opening) = ts.iter().position(|t| t.text == "(") else { return false };
        if ts.last().unwrap().text != ")" { return false }
        let mut depth = 0;
        for (i, t) in ts[opening..].iter().enumerate() {
            depth += i32::from(t.text == "(") - i32::from(t.text == ")");
            if depth == 0 && opening + i != ts.len() - 1 { return false }
        }
        let path: String = ts[..opening].iter().map(|t| t.text.as_str()).collect();
        if let Some((owner, method)) = path.rsplit_once('.') {
            // `issuer.verifier(...)`, on a value of the kit's `Issuer` (X-1417)
            if method == "verifier" && opening >= 2 && self.issuer_verifiers.contains(&(ts[opening - 1].line, ts[opening - 1].col)) { return true }
            if let Some(d) = self.dc.table.get(owner).filter(|d| d.module == "fortis.security") {
                if matches!((d.name.as_str(), method), ("ApiKeys", "header") | ("ApiKeys", "scoped") | ("Bearer", "token") | ("Bearer", "scoped") | ("Jwt", "verifier")) { return true }
                if d.name == "Authenticators" && method == "of" {
                    return e.find("argList").is_some_and(|al| Self::arg_nodes(Some(al)).into_iter().all(|a| self.session_api_only(Self::arg_expr(a), body, &seen)));
                }
            }
            return false;
        }
        if let Some(body) = body {
            if self.dc.table.decls.values().flat_map(|d| d.sig.iter().chain(d.methods.values())).any(|s| s.body.is_some_and(|b| b.id() == body.id()) && s.params.iter().any(|p| p.0 == path))
                || body.find_all("letStmt").iter().any(|n| n.direct_tokens().get(1).is_some_and(|t| t.text == path)) { return false }
        }
        let Some(d) = self.dc.table.get(&path).filter(|d| d.module == self.module) else { return false };
        let Some(target) = d.sig.as_ref().and_then(|s| s.body) else { return false };
        let mut returns: Vec<_> = target.find_all("statement").into_iter()
            .filter(|st| st.direct_tokens().first().is_some_and(|t| t.text == "return")).map(|st| st.find("expr")).collect();
        if returns.is_empty() && target.find("block").is_none() { returns.push(target.find("expr")); }
        !returns.is_empty() && returns.into_iter().all(|value| self.session_api_only(value, Some(target), &seen))
    }

    pub fn web_session_callable_value(&mut self, owner: &DeclRef<'a>, sig: &Sig<'a>, tok: &Token) -> bool {
        if matches!((owner.module.as_str(), owner.name.as_str(), sig.name.as_str()),
                    ("fortis.security.sessions", "Sessions", "cookie") | ("fortis.security", "Authenticators", "of")) {
            self.typ("E-TYP-040", format!("{}.{} must be called directly so its session checks run: wrap the call in a lambda with typed parameters (Platform 8.2)", owner.name, sig.name), tok,
                     "a direct call", "a stored session-sensitive function", &sig.name, "LANG-06-01");
            return true;
        }
        false
    }

    /// `fortis.security.testing` is test code (LR 14; X-1417): its members are called only in a `test` or `property`
    /// body, a lambda written there, or a function of a package's test module (`E-TYP-120`; checker/typer.py's
    /// `check_test_kit_call`).
    pub fn check_test_kit_call(&mut self, owner: Option<&DeclRef<'a>>, member: &str, tok: &Token) {
        let Some(owner) = owner else { return };
        if owner.module != "fortis.security.testing" || self.in_test_code {
            return;
        }
        if self.dc.sess.libs.libs.get(self.dc.lib).is_some_and(|lib| lib.test_modules.contains(&self.module)) {
            return;
        }
        let actual = if self.current_label.is_empty() { "a function body".to_string() } else { self.current_label.clone() };
        self.typ("E-TYP-120", format!("`{}.{member}` outside a `test` or `property` body or a test module: `fortis.security.testing` is test code (14)", owner.name), tok,
                 "a test or property body, or a test module", &actual, member, "LANG-14-04");
    }

    pub fn check_web_session_call(&mut self, owner: Option<&DeclRef<'a>>, where_: &str, tok: &Token, substitutions: &BTreeMap<String, Type>, args: &[(Param, Type, Option<N<'a>>)]) {
        let Some(owner) = owner else { return };
        if owner.module == "fortis.security.issuers" && owner.name == "Issuer" && where_.ends_with(".verifier") {
            // an issuer's verifier checks tokens, an API credential, which `session_api_only` then proves by this call
            // (X-1417)
            self.issuer_verifiers.insert((tok.line, tok.col));
        }
        if owner.module == "fortis.security.sessions" && owner.name == "Sessions" && where_.ends_with(".cookie") {
            if let Some(caller) = substitutions.get("C").filter(|c| known(c)) {
                for iface in ["Identity", "Codec"] {
                    if !self.dc.proves_interface(strip(caller), iface) {
                        self.typ("E-TYP-090", format!("Sessions.cookie needs `C` to implement {iface}; {} does not (Platform 8.2)", caller.show()), tok, iface, &caller.show(), where_, "LANG-06-10");
                    }
                }
            }
        }
        if owner.module == "fortis.http.server" && owner.name == "Session" && where_.ends_with(".start") {
            if let Some(caller) = substitutions.get("C").filter(|c| known(c)) {
                for (home, head) in self.web_session_heads.clone() {
                    let want = head.caller.as_ref().and_then(|c| home.table.get(&c.text()));
                    let actual = self.decl_of(strip(caller));
                    if !want.zip(actual.as_ref()).is_some_and(|(w, a)| w.name == a.name && w.module == a.module && w.package == a.package && *strip(caller) == crate::decls::named_of_decl(w, vec![])) {
                        let expected = head.caller.as_ref().map_or_else(|| "a caller: entry".into(), |c| c.text());
                        self.typ("E-TYP-040", format!("Session.start needs the caller of application {}: {expected}; got {} (Platform 8.2)", head.name, caller.show()), tok, &expected, &caller.show(), "Session.start", "LANG-06-01");
                    }
                }
            }
        }
        if owner.module == "fortis.security" && owner.name == "Authenticators" && where_.ends_with(".of") {
            let body = self.session_body_at(tok);
            if args.iter().any(|(_, _, e)| !self.session_api_only(*e, body, &[])) {
                self.typ("E-TYP-040", "Authenticators.of needs two provably API-credential authenticators; a session authenticator or unknown adapter cannot be combined: pass the session authenticator directly to run(authenticate:) (Platform 8.2)".into(), tok, "API-credential authenticators", "session or unknown adapter", "Authenticators.of", "LANG-06-01");
            }
        }
    }
}
