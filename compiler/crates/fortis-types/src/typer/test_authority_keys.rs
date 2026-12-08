//! D-2248: the authority key of another module's contract, kept per typer, is the key that module's context gives
//! afresh, asked once or many times, for every authority the contract names; and checking a module whose functions
//! claim another module's contract gives the same records twice over.
use super::*;

const SOURCE: &str = "import fortis.http.server { PublicApi }\nimport fortis.host { Console }\n\nPublicApi func one(n: Int) Int {\n  return n + 1\n}\n\nPublicApi func two(n: Int) Int {\n  return one(n) + one(n)\n}\n\nPublicApi func three(console: Console, n: Int) Int {\n  console.print(\"three\")\n  return two(n)\n}\n";

#[test]
fn kept_authority_keys_equal_fresh_ones() {
    let parsed = fortis_syntax::parse_module(SOURCE).unwrap();
    let (records, compared) = crate::check::check_parsed_with(&parsed, "keys.ft", |ty| {
        let mut compared = 0;
        let contracts: Vec<DeclRef> = ty.dc.table.decls.iter().filter(|(_, d)| d.kind == "contract" && d.module != ty.dc.module_name).map(|(_, d)| d.clone()).collect();
        for c in &contracts {
            for names in c.items.values() {
                for name in names.iter().chain(["RawSql".to_string(), "NoSuchAuthority".to_string()].iter()) {
                    let fresh = ty.contract_authority_key_in(c, name);
                    assert_eq!(ty.contract_authority_key(c, name), fresh, "{} {name}", c.name);
                    assert_eq!(ty.contract_authority_key(c, name), fresh, "{} {name} (kept)", c.name);
                    compared += 1;
                }
            }
        }
        compared
    });
    assert!(compared > 0, "the module sees another module's contract: {records:?}");
    let again = crate::check::check_parsed(&fortis_syntax::parse_module(SOURCE).unwrap(), "keys.ft");
    assert_eq!(format!("{records:?}"), format!("{again:?}"));
}
