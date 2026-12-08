//! The canonical codec in generated code (Language Reference 6.10; DEL-39): a `rt::codec::Codec` implementation for
//! each Encodable user class and enum, and the static refinement descriptor (`rt::codec::Refine`) of each decoded
//! position, since refinements are erased from native types.

use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::types::*;

/// The codec shape of a position whose Fortis type holds a `Bytes` outside a user type (6.10; D-2001), or None when the
/// value's own `rt::codec::Codec` writes it as the other backends do. A native `Bytes` is a `Vec<u8>`, as a
/// `List[Byte]` is, so a `List[Bytes]`, `Bytes?`, `Map[K, Bytes]`, `(Bytes, Int)` or newtype of `Bytes` names
/// `rt::codec::AsBytes` at each `Bytes`, and every `Bytes` goes through `BytesCodec`. A user class or enum writes its
/// own fields (`impl_for`), so it is `Plain` here.
pub fn shape(t: &Type, prog: &Program) -> Option<String> {
    fn go(t: &Type, prog: &Program, depth: usize) -> (String, bool) {
        let plain = ("rt::codec::Plain".to_string(), false);
        if depth > 32 {
            return plain;
        }
        match strip(t) {
            Type::Optional(i) => {
                let (s, b) = go(i, prog, depth + 1);
                (format!("rt::codec::OptionOf<{s}>"), b)
            }
            Type::Tuple(ts) => {
                let parts: Vec<(String, bool)> = ts.iter().map(|x| go(x, prog, depth + 1)).collect();
                (format!("rt::codec::TupleOf<({},)>", parts.iter().map(|p| p.0.clone()).collect::<Vec<_>>().join(", ")), parts.iter().any(|p| p.1))
            }
            Type::Named(_) | Type::Refined { .. } => {
                let args = args_of(t);
                match name_of(t).unwrap_or("") {
                    "Bytes" | "BytesView" => ("rt::codec::AsBytes".to_string(), true),
                    // a `ListView` is written as the list it views, a `Vec` (`log_fields`)
                    "List" | "ListView" | "Array" | "FixedList" => match args.first() {
                        Some(a) => {
                            let (s, b) = go(a, prog, depth + 1);
                            (format!("rt::codec::ListOf<{s}>"), b)
                        }
                        None => plain,
                    },
                    "Set" => match args.first() {
                        Some(a) => {
                            let (s, b) = go(a, prog, depth + 1);
                            (format!("rt::codec::SetOf<{s}>"), b)
                        }
                        None => plain,
                    },
                    "Map" | "OrderedMap" | "FixedMap" if args.len() >= 2 => {
                        let (k, kb) = go(&args[0], prog, depth + 1);
                        let (v, vb) = go(&args[1], prog, depth + 1);
                        (format!("rt::codec::MapOf<{k}, {v}>"), kb || vb)
                    }
                    // a newtype is its representation natively (types.rs)
                    n => match prog.type_def(n).map(|d| &d.kind) {
                        Some(TypeKind::Newtype { repr }) => go(repr, prog, depth + 1),
                        _ => plain,
                    },
                }
            }
            _ => plain,
        }
    }
    let (s, holds) = go(t, prog, 0);
    holds.then_some(s)
}

const BUILTIN_CODEC: &[&str] = &[
    "Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64", "Byte", "Bool", "Float", "Float32", "Decimal", "String", "StringView", "Scalar", "Bytes",
    "BytesView", "Duration", "Timestamp",
];

/// Whether the native value of `t` implements `rt::codec::Codec` (a generic or lifetime-carrying type does not).
pub fn codec_able(t: &Type, prog: &Program, seen: &mut Vec<String>) -> bool {
    match strip(t) {
        Type::Optional(i) => codec_able(i, prog, seen),
        Type::Tuple(ts) => (2..=4).contains(&ts.len()) && ts.iter().all(|x| codec_able(x, prog, seen)),
        Type::Named(_) | Type::Refined { .. } => {
            let n = name_of(t).unwrap_or("");
            if BUILTIN_CODEC.contains(&n) {
                return true;
            }
            let args = args_of(t);
            match n {
                "List" | "ListView" | "Array" | "FixedList" | "Set" => return args.first().map_or(false, |a| codec_able(a, prog, seen)),
                "Map" | "OrderedMap" | "FixedMap" => return args.len() >= 2 && args[..2].iter().all(|a| codec_able(a, prog, seen)),
                _ => {}
            }
            if seen.iter().any(|s| s == n) {
                return true;
            }
            match prog.type_def(n) {
                Some(d) if d.type_params.is_empty() && d.lifetimes.is_empty() => {
                    seen.push(n.to_string());
                    let ok = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().all(|f| codec_able(&f.ty, prog, seen)),
                        TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| codec_able(ft, prog, seen))),
                        TypeKind::Newtype { repr } => codec_able(repr, prog, seen),
                        _ => false,
                    };
                    seen.pop();
                    ok
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// The user and library types a program encodes or decodes: the types at its codec sites and, recursively, their
/// fields' and variants' types. Only these get a `Codec` impl (a class holding a capability or a `Must` is never
/// encoded, and needs none).
pub fn codec_types(prog: &Program) -> std::collections::BTreeSet<String> {
    let mut roots: Vec<Type> = vec![];
    fn walk_e(e: &Expr, roots: &mut Vec<Type>) {
        if let ExprKind::Codec { target, arg, .. } = &e.kind {
            roots.push(target.clone());
            roots.push(arg.ty.clone());
        }
        // a log statement's named fields are written as their canonical text (13, Q8; X-889)
        if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
            if n == "Session.start" { roots.extend(args.iter().skip(1).map(|a| a.value.ty.clone())); }
            if matches!(n.as_str(), "Sessions.cookie") { roots.push(e.ty.clone()); }
            if matches!(n.as_str(), "log.info" | "log.warn" | "log.error") {
                roots.extend(args.iter().skip(1).map(|a| a.value.ty.clone()));
            }
        }
    }
    for f in &prog.functions {
        if let Some(b) = &f.body {
            fortis_mir_walk(b, &mut |e| walk_e(e, &mut roots));
        }
    }
    // the parameters an `application` head's routes decode and the results they encode (Platform 4.5; X-923)
    roots.extend(crate::http::codec_roots(prog));
    let mut out = std::collections::BTreeSet::new();
    let mut work = roots;
    while let Some(t) = work.pop() {
        match strip(&t) {
            Type::Optional(i) => work.push((**i).clone()),
            Type::Tuple(ts) => work.extend(ts.iter().cloned()),
            Type::Record(fs) => work.extend(fs.iter().map(|(_, x)| x.clone())),
            Type::Named(_) | Type::Refined { .. } => {
                work.extend(args_of(&t));
                let n = name_of(&t).unwrap_or("").to_string();
                if let Some(d) = prog.type_def(&n) {
                    if out.insert(n) {
                        match &d.kind {
                            TypeKind::Class { fields } => work.extend(fields.iter().map(|f| f.ty.clone())),
                            TypeKind::Enum { variants } => work.extend(variants.iter().flat_map(|v| v.fields.iter().map(|(_, ft)| ft.clone()))),
                            TypeKind::Newtype { repr } => work.push(repr.clone()),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Every expression of a block, statements and nested blocks included.
fn fortis_mir_walk(b: &Block, f: &mut dyn FnMut(&Expr)) {
    fn stmt(s: &Stmt, f: &mut dyn FnMut(&Expr)) {
        match &s.kind {
            StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => expr(init, f),
            StmtKind::Assign { value, .. } | StmtKind::Compound { value, .. } | StmtKind::Expr(value) | StmtKind::Discard(value) | StmtKind::Give(value) | StmtKind::Recover(value) | StmtKind::Fail(value) | StmtKind::Capture { value, .. } | StmtKind::Report { value, .. } => expr(value, f),
            StmtKind::Return(Some(e)) => expr(e, f),
            StmtKind::If { cond, then, els } => {
                expr(cond, f);
                fortis_mir_walk(then, f);
                if let Some(e) = els {
                    fortis_mir_walk(e, f);
                }
            }
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => fortis_mir_walk(body, f),
            StmtKind::For { source, body, .. } => {
                match source {
                    ForSource::Range { lo, hi, .. } => {
                        expr(lo, f);
                        expr(hi, f);
                    }
                    ForSource::Items(e) => expr(e, f),
                }
                fortis_mir_walk(body, f);
            }
            StmtKind::Match { scrutinee, arms } => {
                expr(scrutinee, f);
                for a in arms {
                    match &a.body {
                        ArmBody::Expr(e) => expr(e, f),
                        ArmBody::Block(b) => fortis_mir_walk(b, f),
                    }
                }
            }
            StmtKind::Record { fields, .. } => fields.iter().for_each(|(_, e)| expr(e, f)),
            StmtKind::Expect { cond, .. } => expr(cond, f),
            _ => {}
        }
    }
    fn expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
        f(e);
        match &e.kind {
            ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
                expr(a, f);
                expr(b, f);
            }
            ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::TupleField(a, _) | ExprKind::OptField(a, _) | ExprKind::Present(a) | ExprKind::Success(a) | ExprKind::OrFail(a) | ExprKind::Fail(a) | ExprKind::Await(a) | ExprKind::Temp { value: a, .. } | ExprKind::Codec { arg: a, .. } => expr(a, f),
            ExprKind::Catch { value, handler, .. } => {
                expr(value, f);
                fortis_mir_walk(handler, f);
            }
            ExprKind::Call { callee, args } => {
                if let Callee::Value(v) = callee {
                    expr(v, f);
                }
                args.iter().for_each(|a| expr(&a.value, f));
            }
            ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::Record(fields) => fields.iter().for_each(|(_, x)| expr(x, f)),
            ExprKind::Tuple(es) => es.iter().for_each(|x| expr(x, f)),
            ExprKind::Interpolate(parts) => parts.iter().for_each(|p| {
                if let Part::Show(x) = p {
                    expr(x, f)
                }
            }),
            ExprKind::If { cond, then, els } => {
                expr(cond, f);
                fortis_mir_walk(then, f);
                fortis_mir_walk(els, f);
            }
            ExprKind::Match { scrutinee, arms } => {
                expr(scrutinee, f);
                for a in arms {
                    match &a.body {
                        ArmBody::Expr(e) => expr(e, f),
                        ArmBody::Block(b) => fortis_mir_walk(b, f),
                    }
                }
            }
            ExprKind::Block(b) => fortis_mir_walk(b, f),
            _ => {}
        }
    }
    for d in &b.defers {
        fortis_mir_walk(d, f);
    }
    for s in &b.stmts {
        stmt(s, f);
    }
}

fn bound(b: Option<i128>) -> String {
    b.map_or("None".into(), |v| format!("Some({v})"))
}

/// The refinement descriptor of a decoded position, as a constant expression.
pub fn refine(t: &Type, prog: &Program) -> String {
    let none = "rt::codec::Refine::NONE".to_string();
    match strip(t) {
        Type::Optional(i) => refine(i, prog),
        Type::Tuple(ts) => {
            let items: Vec<String> = ts.iter().map(|x| refine(x, prog)).collect();
            if items.iter().all(|i| *i == none) {
                none
            } else {
                format!("rt::codec::Refine {{ items: &[{}], ..rt::codec::Refine::NONE }}", items.join(", "))
            }
        }
        Type::Refined { base, lo, hi, kind } => {
            let inner = refine(&Type::Named(base.clone()), prog);
            let rest = if inner == none { "rt::codec::Refine::NONE".to_string() } else { inner.trim_start_matches("rt::codec::Refine ").trim_start_matches('{').trim_end_matches('}').trim().to_string() };
            let rest = if rest == "rt::codec::Refine::NONE" { rest } else { format!("rt::codec::Refine {{ {rest} }}") };
            match (base.name.as_str(), kind.as_str()) {
                ("String" | "StringView", _) => format!("rt::codec::Refine {{ scalars: Some(({}, {})), ..{rest} }}", bound(*lo), bound(*hi)),
                ("List" | "ListView" | "Set" | "Map" | "OrderedMap" | "Array", _) => format!("rt::codec::Refine {{ length: Some(({}, {})), ..{rest} }}", bound(*lo), bound(*hi)),
                _ => format!("rt::codec::Refine {{ lo: {}, hi: {}, ..{rest} }}", bound(*lo), bound(*hi)),
            }
        }
        Type::Named(n) => {
            let args = &n.args;
            match n.name.as_str() {
                // an `Array[T, N]` decodes from exactly `N` elements: its count travels with it, since the native value
                // is a `Vec` (D-2002)
                "Array" => {
                    let count = args.get(1).and_then(fortis_types::literals::capacity_value).map_or(String::new(), |n| format!("count: Some({n}), "));
                    match args.first().map(|a| refine(a, prog)) {
                        Some(e) if e != none => format!("rt::codec::Refine {{ {count}elem: Some(&{e}), ..rt::codec::Refine::NONE }}"),
                        _ if !count.is_empty() => format!("rt::codec::Refine {{ {count}..rt::codec::Refine::NONE }}"),
                        _ => none,
                    }
                }
                "List" | "ListView" | "FixedList" | "Set" => match args.first().map(|a| refine(a, prog)) {
                    Some(e) if e != none => format!("rt::codec::Refine {{ elem: Some(&{e}), ..rt::codec::Refine::NONE }}"),
                    _ => none,
                },
                "Map" | "OrderedMap" | "FixedMap" => {
                    let k = args.first().map(|a| refine(a, prog)).unwrap_or_else(|| none.clone());
                    let v = args.get(1).map(|a| refine(a, prog)).unwrap_or_else(|| none.clone());
                    if k == none && v == none {
                        none
                    } else {
                        format!("rt::codec::Refine {{ elem: Some(&{k}), value: Some(&{v}), ..rt::codec::Refine::NONE }}")
                    }
                }
                other => match prog.type_def(other).map(|d| &d.kind) {
                    Some(TypeKind::Newtype { repr }) => refine(repr, prog),
                    _ => none,
                },
            }
        }
        _ => none,
    }
}

/// `impl rt::codec::Codec` for a user class or enum, or None when it is not Encodable natively. `default` lowers a
/// field's default value expression.
pub fn impl_for(prog: &Program, t: &TypeDef, default: &mut dyn FnMut(&Expr) -> String) -> Option<String> {
    if !codec_able(&fortis_types::types::named(&t.name), prog, &mut vec![]) {
        return None;
    }
    let name = ident(&t.name);
    if t.name == "PasswordHash" && t.module == "fortis.security" {
        let field = ident("value");
        return Some(format!("impl rt::codec::Codec for {name} {{
            fn enc_text(&self, out: &mut String) {{ rt::codec::Codec::enc_text(&self.{field}, out); }}
            fn enc_bin(&self, out: &mut Vec<u8>) {{ rt::codec::Codec::enc_bin(&self.{field}, out); }}
            fn dec_text(j: &rt::codec::J, r: &rt::codec::Refine) -> rt::codec::D<Self> {{ <String as rt::codec::Codec>::dec_text(j,r).map(|value| Self {{ {field}: value }}) }}
            fn dec_bin(b: &mut rt::codec::Bin, r: &rt::codec::Refine) -> rt::codec::D<Self> {{ <String as rt::codec::Codec>::dec_bin(b,r).map(|value| Self {{ {field}: value }}) }}
        }}\n"));
    }
    // every field holding a `Bytes`, at any depth, goes through its shape (D-2001)
    let enc_field = |f: &str, ty: &Type, text: bool| -> String {
        match (shape(ty, prog), text) {
            (Some(s), true) => format!("rt::codec::enc_text_as::<{s}, _>(&{f}, out);"),
            (Some(s), false) => format!("rt::codec::enc_bin_as::<{s}, _>(&{f}, out);"),
            (None, true) => format!("rt::codec::Codec::enc_text(&{f}, out);"),
            (None, false) => format!("rt::codec::Codec::enc_bin(&{f}, out);"),
        }
    };
    let dec_text_field = |slot: &str, fname: &str, ty: &Type, dflt: Option<String>| -> String {
        let rt_ty = rust_ty(ty, prog);
        let d = match dflt {
            Some(code) => format!("Some((|| -> {rt_ty} {{ {code} }}) as fn() -> {rt_ty})"),
            None => "None".into(),
        };
        match shape(ty, prog) {
            Some(s) => format!("rt::codec::field_as::<{s}, {rt_ty}>({slot}, {fname:?}, &{}, {d})?", refine(ty, prog)),
            None => format!("rt::codec::field::<{rt_ty}>({slot}, {fname:?}, &{}, {d})?", refine(ty, prog)),
        }
    };
    let dec_bin_field = |ty: &Type| -> String {
        match shape(ty, prog) {
            Some(s) => format!("rt::codec::dec_bin_as::<{s}, {}>(b, &{})?", rust_ty(ty, prog), refine(ty, prog)),
            None => format!("<{} as rt::codec::Codec>::dec_bin(b, &{})?", rust_ty(ty, prog), refine(ty, prog)),
        }
    };
    let body = match &t.kind {
        TypeKind::Class { fields } => {
            let names: Vec<String> = fields.iter().map(|f| format!("{:?}", f.name)).collect();
            let mut et = vec!["out.push('{');".to_string()];
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    et.push("out.push(',');".into());
                }
                et.push(format!("rt::codec::text_field_name({:?}, out);", f.name));
                et.push(enc_field(&format!("self.{}", ident(&f.name)), &f.ty, true));
            }
            et.push("out.push('}');".into());
            let mut eb = vec![format!("out.push(rt::codec::T_RECORD); rt::codec::varint(out, {});", fields.len())];
            for f in fields {
                eb.push(enc_field(&format!("self.{}", ident(&f.name)), &f.ty, false));
            }
            let dt: Vec<String> = fields.iter().enumerate().map(|(i, f)| format!("{}: {}", ident(&f.name), dec_text_field(&format!("__f[{i}]"), &f.name, &f.ty, f.default.as_ref().map(|e| default(e))))).collect();
            let db: Vec<String> = fields.iter().map(|f| format!("{}: {}", ident(&f.name), dec_bin_field(&f.ty))).collect();
            format!(
                "    fn enc_text(&self, out: &mut String) {{\n        {}\n    }}\n    fn enc_bin(&self, out: &mut Vec<u8>) {{\n        {}\n    }}\n    fn dec_text(j: &rt::codec::J, _r: &rt::codec::Refine) -> rt::codec::D<Self> {{\n        let __f = rt::codec::fields(j, &[{}])?;\n        Ok({name} {{ {} }})\n    }}\n    fn dec_bin(b: &mut rt::codec::Bin, _r: &rt::codec::Refine) -> rt::codec::D<Self> {{\n        rt::codec::record_header(b, {})?;\n        Ok({name} {{ {} }})\n    }}\n",
                et.join(" "),
                eb.join(" "),
                names.join(", "),
                dt.join(", "),
                fields.len(),
                db.join(", ")
            )
        }
        TypeKind::Enum { variants } => {
            let mut et = vec![];
            let mut eb = vec![];
            let mut dt = vec![];
            let mut db = vec![];
            for (vi, v) in variants.iter().enumerate() {
                let vn = ident(&v.name);
                let binds: Vec<String> = v.fields.iter().map(|(n, _)| ident(n)).collect();
                let pat = if v.fields.is_empty() { format!("{name}::{vn}") } else { format!("{name}::{vn} {{ {} }}", binds.join(", ")) };
                if v.fields.is_empty() {
                    et.push(format!("{pat} => rt::codec::json_string({:?}, out),", v.name));
                    dt.push(format!("({:?}, None) => Ok({pat}),", v.name));
                    // `{"Idle":{}}` is the variant in the canonical text, with no fields, as on the other backends (D-2004)
                    dt.push(format!("({:?}, Some(body)) if rt::codec::canonical_text() => {{ rt::codec::payload_fields(body, &[])?; Ok({pat}) }}", v.name));
                } else {
                    let mut parts = vec![format!("rt::codec::variant_open({:?}, out);", v.name)];
                    for (i, (n, ft)) in v.fields.iter().enumerate() {
                        if i > 0 {
                            parts.push("out.push(',');".into());
                        }
                        parts.push(format!("rt::codec::text_field_name({n:?}, out);"));
                        // a boxed field of a recursive enum encodes through the box (see `boxes_field`)
                        let acc = if crate::boxes_field(prog, &t.name, ft) { format!("(**{})", ident(n)) } else { format!("(*{})", ident(n)) };
                        parts.push(enc_field(&acc, ft, true));
                    }
                    parts.push("rt::codec::variant_close(out);".into());
                    et.push(format!("{pat} => {{ {} }}", parts.join(" ")));
                    let names: Vec<String> = v.fields.iter().map(|(n, _)| format!("{n:?}")).collect();
                    let vals: Vec<String> = v.fields.iter().enumerate().map(|(i, (n, ft))| { let dv = dec_text_field(&format!("__f[{i}]"), n, ft, None); if crate::boxes_field(prog, &t.name, ft) { format!("{}: Box::new({})", ident(n), dv) } else { format!("{}: {}", ident(n), dv) } }).collect();
                    dt.push(format!("({:?}, Some(body)) => {{ let __f = rt::codec::payload_fields(body, &[{}])?; Ok({name}::{vn} {{ {} }}) }}", v.name, names.join(", "), vals.join(", ")));
                }
                let mut bparts = vec![format!("out.push(rt::codec::T_VARIANT); rt::codec::varint(out, {vi}); rt::codec::varint(out, {});", v.fields.len())];
                for (n, ft) in &v.fields {
                    let acc = if crate::boxes_field(prog, &t.name, ft) { format!("(**{})", ident(n)) } else { format!("(*{})", ident(n)) };
                    bparts.push(enc_field(&acc, ft, false));
                }
                eb.push(format!("{pat} => {{ {} }}", bparts.join(" ")));
                let bvals: Vec<String> = v.fields.iter().map(|(n, ft)| { let dv = dec_bin_field(ft); if crate::boxes_field(prog, &t.name, ft) { format!("{}: Box::new({})", ident(n), dv) } else { format!("{}: {}", ident(n), dv) } }).collect();
                let built = if v.fields.is_empty() { format!("{name}::{vn}") } else { format!("{name}::{vn} {{ {} }}", bvals.join(", ")) };
                db.push(format!("{vi} => {{ if b.len()? != {} {{ return rt::codec::bad(\"wrong payload count\"); }} Ok({built}) }}", v.fields.len()));
            }
            let unreachable_arm = if variants.iter().any(|v| v.name.starts_with("__")) { "" } else { "" };
            format!(
                "    fn enc_text(&self, out: &mut String) {{\n        match self {{ {}{unreachable_arm} #[allow(unreachable_patterns)] _ => {{}} }}\n    }}\n    fn enc_bin(&self, out: &mut Vec<u8>) {{\n        match self {{ {} #[allow(unreachable_patterns)] _ => {{}} }}\n    }}\n    fn dec_text(j: &rt::codec::J, _r: &rt::codec::Refine) -> rt::codec::D<Self> {{\n        match rt::codec::variant(j)? {{ {} (v, body) => rt::codec::no_variant(v, body) }}\n    }}\n    fn dec_bin(b: &mut rt::codec::Bin, _r: &rt::codec::Refine) -> rt::codec::D<Self> {{\n        b.expect(rt::codec::T_VARIANT, \"a variant\")?;\n        match b.len()? {{ {} _ => rt::codec::bad(\"variant index out of range\") }}\n    }}\n",
                et.join(" "),
                eb.join(" "),
                dt.join(" "),
                db.join(" ")
            )
        }
        _ => return None,
    };
    Some(format!("impl rt::codec::Codec for {name} {{\n{body}}}\n\n"))
}
