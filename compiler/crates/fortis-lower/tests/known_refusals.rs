//! The integrator's rule for 1.1.0 (X-1156): no known shape reaches rustc. Each shape below gave E-INT-002 (rustc's own
//! error); the lowering refuses it before writing any Rust, naming the function, the shape and the workaround of its
//! defect record (D-2301, D-2356, D-2379, D-2582, D-1582). The forms beside each that build still build. The owner made it
//! the release rule X-1428 (a release ships with no known E-INT-002): every program under conformance/known-defects that
//! says `// native-refusal: D-N` is held here to its named refusal (`every_named_refusal_program_is_refused_by_name`).
use std::path::Path;

fn lowered(source: &str) -> Result<String, Vec<fortis_lower::LowerError>> {
    let source = source.to_string();
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(move || {
        let root = fortis_names::library::repo_root();
        let lib = fortis_mir::build::LibIndex::load(&root);
        let program = fortis_mir::build_source(&source, "unit.ft", &lib).unwrap_or_else(|_| panic!("does not build: {source}"));
        let options = fortis_lower::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        fortis_lower::lower(&program, &options).map(|l| l.main_rs)
    }).unwrap().join().unwrap()
}

fn known(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/known-defects").join(name)).unwrap()
}

fn refused(source: &str, defect: &str, function: &str, words: &str) {
    let errors = lowered(source).err().unwrap_or_else(|| panic!("not refused: {source}"));
    assert!(errors.iter().any(|e| e.function.ends_with(function) && e.message.contains(defect) && e.message.contains(words)), "{errors:?}");
}

fn built(source: &str) {
    if let Err(errors) = lowered(source) {
        panic!("refused: {errors:?}\n{source}");
    }
}

const TASKS: &str = "import fortis.host { Console }\nasync func measure(job: Int) Int => job\n";

#[test]
fn a_scope_parameter_and_a_synchronous_abandon_are_refused() {
    // D-2582: the record's program, a scope taken by an async function, a task abandoned in a synchronous one
    refused(&known("d2582_task_in_sync_function_native.ft"), "D-2582", "relaunch", "takes the scope `tasks` as a parameter");
    refused(&format!("{TASKS}async func start(tasks: Scope, job: Int) Int {{\n  let t = tasks.launch(measure(job))\n  return await t\n}}\nasync func main(console: Console) {{\n  scope tasks {{\n    let n = await start(tasks, 3)\n    console.print(\"${{n}}\")\n  }}\n}}\n"),
            "D-2582", "start", "takes the scope `tasks`");
    refused(&format!("{TASKS}func stop(t: owned Task[Int]) {{\n  move t.abandon()\n}}\nasync func main(console: Console) {{\n  scope tasks {{\n    let t = tasks.launch(measure(2))\n    stop(move t)\n    console.print(\"stopped\")\n  }}\n}}\n"),
            "D-2582", "stop", "abandons a task");
    // the guide's form: launched and abandoned in the async function that declares the scope
    built(&format!("{TASKS}async func main(console: Console) {{\n  scope tasks {{\n    let t = tasks.launch(measure(2))\n    move t.abandon()\n    console.print(\"stopped\")\n  }}\n}}\n"));
}

#[test]
fn a_codec_bound_is_refused() {
    // D-2301: `where T implements Codec`, `Encodable`, and an interface that requires `Codec`
    refused(&known("d2301_generic_codec_bound_native.ft"), "D-2301", "written", "by `Codec`");
    refused("import fortis.host { Console }\nclass Box derive Codec {\n  export n: Int\n}\nfunc show[T](x: T) String where T implements Encodable {\n  return \"shown\"\n}\nfunc main(console: Console) {\n  console.print(show(Box(n: 3)))\n}\n",
            "D-2301", "show", "by `Encodable`");
    refused("import fortis.host { Console }\ninterface Stored requires Codec {\n  func key(self) Int\n}\nclass Item derive Codec implements Stored {\n  export n: Int\n  export func key(self) Int => self.n\n}\nfunc keyOf[T](x: T) Int where T implements Stored => x.key()\nfunc main(console: Console) {\n  console.print(\"${keyOf(Item(n: 4))}\")\n}\n",
            "D-2301", "keyOf", "by `Stored`");
    // a bound that is not a codec builds
    built("import fortis.host { Console }\nfunc same[T](a: T, b: T) Bool where T implements Equatable => a == b\nfunc main(console: Console) {\n  console.print(\"${same(1, 1)}\")\n}\n");
}

#[test]
fn an_exclusive_loan_of_a_trivial_value_is_refused_where_native_code_passes_it_by_value() {
    // D-2379: a trivial class, and a number given by an `if` expression
    let errors = lowered(&known("d2379_returned_trivial_loan_native.ft")).err().expect("refused");
    assert!(errors.iter().any(|e| e.function.ends_with("Box.point") && e.message.contains("D-2379") && e.message.contains("`Point`, a trivial type")), "{errors:?}");
    assert!(errors.iter().any(|e| e.function.ends_with("Pair.pick") && e.message.contains("D-2379") && e.message.contains("from an `if` or a `match` expression")), "{errors:?}");
    // a number lent from a place, in an expression body or a `return` in each branch, builds (D-2314)
    built(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/programs/exec_d2314_returned_scalar_loan.ft")).unwrap());
    built("import fortis.host { Console }\nclass Pair {\n  a: Int\n  b: Int\n  func pick(editable self, flag: Bool) (editable Int from self) {\n    if flag {\n      return editable self.a\n    }\n    return editable self.b\n  }\n}\nfunc main(console: Console) {\n  let mut p = Pair(a: 1, b: 2)\n  console.print(\"${p.pick(false)}\")\n}\n");
}

#[test]
fn a_class_named_as_a_data_type_beside_the_data_kit_is_refused() {
    // D-2356: the program's `Database` beside `Sqlite.open`'s
    refused(&known("d2356_data_type_name_native.ft"), "D-2356", "main", "beside the program's own `Database`");
    // the same class in a program that does not use the kit, and the kit with the class named otherwise, build
    built("import fortis.host { Console }\nclass Database {\n  export name: String\n}\nfunc main(console: Console) {\n  let d = Database(name: \"x\")\n  console.print(d.name)\n}\n");
    built(&known("d2356_data_type_name_native.ft").replace("class Database", "class Store").replace("Database(name", "Store(name"));
}

#[test]
fn a_task_whose_result_is_a_future_borrowing_a_local_is_refused() {
    // D-1582: the record's program (a `dynamic` receiver), and a concrete one
    refused(&known("d1582_borrowed_future_task_result.ft"), "D-1582", "main", "borrows `w`");
    refused("import fortis.host { Console, Clock }\nclass Worker {\n  export async func hold(self, r: Int) Int { return r }\n}\nasync func carry(f: owned Future[Int]) Future[Int] => move f\nasync func main(console: Console, clock: Clock) {\n  let w = Worker()\n  scope tasks {\n    let t = tasks.launch(carry(w.hold(4)))\n    await clock.sleep(5ms)\n    move t.abandon()\n  }\n  console.print(\"end\")\n}\n",
            "D-1582", "main", "borrows `w`");
    // a future that borrows nothing builds
    built("import fortis.host { Console, Clock }\nasync func compute(n: Int) Int => n\nasync func carry(f: owned Future[Int]) Future[Int] => move f\nasync func main(console: Console, clock: Clock) {\n  scope tasks {\n    let t = tasks.launch(carry(compute(5)))\n    await clock.sleep(5ms)\n    move t.abandon()\n  }\n  console.print(\"end\")\n}\n");
}

// ---- the outside review's follow-up: the shapes beside each refusal, and the programs a refusal took too much of

fn rev(name: &str) -> String {
    // the reviewers' programs, kept beside the known defects they neighbour
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/known-defects/review").join(name)).unwrap()
}

#[test]
fn the_neighbours_of_d360_are_refused_by_name() {
    // a loan given as `alias own` in an optional part, a partly generic parameter, an optional parameter, a function
    // value, a lambda, a `dynamic` method
    for (file, callee) in [("d360_alias_in_optional.ft", "`function show`"), ("d360_partly_generic.ft", "`function show`"),
                           ("d360_optional_parameter.ft", "`function show`"), ("d360_function_value.ft", "a function value"),
                           ("d360_lambda.ft", "a function value"), ("d360_dynamic_method.ft", "the method `show`")] {
        refused(&rev(file), "D-360", "main", &format!("passes {callee} a tuple that holds a loan"));
    }
}

#[test]
fn the_neighbours_of_d2305_are_refused_by_name() {
    refused(&rev("d2305_record_field.ft"), "D-1608", "main", "field `f` is a record that holds a closure");
    refused(&rev("d2305_newtype.ft"), "D-2305", "main", "representation is a `List[fn(Int) Int]`");
    refused(&rev("d2305_generic_holder.ft"), "D-2305", "main", "`List[Box[fn(Int) Int]]`");
}

#[test]
fn d1582_refuses_a_borrowing_future_however_it_reaches_the_task_and_only_that() {
    refused(&rev("d1582_moved_future.ft"), "D-1582", "main", "borrows `w`");
    refused(&rev("d1582_future_in_tuple.ft"), "D-1582", "main", "borrows `w`");
    // a value computed from a local before the future is made lends nothing, and neither does a synchronous function's
    // future, whose signature names no loan
    built(&rev("d1582_computed_argument.ft"));
    built("import fortis.host { Console }\nasync func compute(n: Int) Int => n\nfunc make(m: StringView) Future[Int] => compute(m.byteCount())\nasync func carry(f: owned Future[Int]) Future[Int] => move f\nasync func main(console: Console) {\n  let msg = \"hello\"\n  scope tasks {\n    let t = tasks.launch(carry(make(msg)))\n    let f = await t\n    let v = await f\n    console.print(\"${v}\")\n  }\n}\n");
}

#[test]
fn d2356_refuses_a_name_only_where_the_kit_has_a_value_of_it() {
    // `class Db` or `class Tx` beside `Sqlite.open`, which gives a `Database` only: no clash, it builds
    built(&rev("d2356_class_db.ft"));
    built(&rev("d2356_class_db.ft").replace("class Db", "class Tx").replace("Db(name", "Tx(name"));
    // a newtype named `Database`, and a class beside `Postgres.open`
    refused(&rev("d2356_newtype.ft"), "D-2356", "main", "`fortis.data`'s `Database`");
    refused(&rev("d2356_postgres.ft"), "D-2356", "main", "`fortis.data`'s `Database`");
}

#[test]
fn d2379_and_d2582_refuse_their_shapes_in_an_optional_and_a_stored_task() {
    refused(&rev("d2379_optional_loan.ft"), "D-2379", "Box.point", "`Point`, a trivial type");
    refused(&rev("d2582_optional_scope.ft"), "D-2582", "go", "takes the scope `tasks`");
    refused(&rev("d2582_replace_task.ft"), "D-2582", "swap", "stores a task in a collection");
    refused(&rev("d2582_push_task.ft"), "D-2582", "keep", "stores a task in a collection");
    // a Boolean is named as itself
    refused("import fortis.host { Console }\nclass Pair {\n  a: Bool\n  b: Bool\n  func pick(editable self, flag: Bool) (editable Bool from self) => if flag { give editable self.a } else { give editable self.b }\n}\nfunc main(console: Console) {\n  let mut p = Pair(a: true, b: false)\n  {\n    let r = p.pick(true)\n  }\n  console.print(\"${p.a}\")\n}\n",
            "D-2379", "Pair.pick", "an exclusive loan of `Bool` from an `if`");
}

// ---- X-1428 for 1.1.0 (stream H-INT): the open defects whose programs still reached rustc (E-INT-002), each now refused
// by name or built, and a program under conformance/known-defects for every named refusal

fn programs(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/programs").join(name)).unwrap()
}

#[test]
fn a_map_or_a_set_keyed_by_a_map_is_refused() {
    // D-1654: the record's `Map[FixedMap[Int, Int, 2], Int]`, beside a `Set[Map[Int, Int]]` and a key class with a map field
    refused(&known("d1654_map_key_native.ft"), "D-1654", "main", "whose key hashes a");
    refused("import fortis.host { Console }\nfunc main(console: Console) {\n  let s: Set[Set[Int]] = Set.default()\n  console.print(\"${s.count()}\")\n}\n",
            "D-1654", "main", "`Set[Set[Int]]`");
    refused("import fortis.host { Console }\nclass Key derive Equatable, Hashable {\n  export tags: List[Map[Int, Int]]\n}\nfunc count(m: Map[Key, Int]) Int => m.count()\nfunc main(console: Console) {\n  let m: Map[Key, Int] = Map.default()\n  console.print(\"${count(m)}\")\n}\n",
            "D-1654", "count", "whose key hashes a `Map[Int, Int]`");
    // a map given to a type parameter bounded by `Hashable`
    refused("import fortis.host { Console }\nfunc same[T](a: T, b: T) Bool where T implements Hashable => a == b\nfunc main(console: Console) {\n  let mut m: Map[Int, Int] = Map.default()\n  m.set(1, 2)\n  console.print(\"${same(copy m, copy m)}\")\n}\n",
            "D-1654", "main", "gives `same`'s `T`, which must be `Hashable`, a value that hashes a `Map[Int, Int]`");
    // a map of maps, and a class with a map field that derives `Hashable` but is no key (it derives no `Hash` natively)
    built("import fortis.host { Console }\nclass Key derive Equatable, Hashable {\n  export m: Map[Int, Int]\n}\nfunc main(console: Console) {\n  let mut inner: Map[Int, Int] = Map.default()\n  inner.set(1, 2)\n  let k = Key(m: copy inner)\n  let mut byId: Map[Int, Map[Int, Int]] = Map.default()\n  byId.set(7, move inner)\n  console.print(\"${byId.count()} ${k.m.count()}\")\n}\n");
}

#[test]
fn an_associated_function_of_a_class_holding_a_closure_is_refused() {
    // D-2650: a generic class's (E0107) and a plain class's (E0283)
    refused(&known("d2650_closure_class_associated_native.ft"), "D-2650", "main", "calls `Rx.make`");
    refused(&known("d2650_closure_class_associated_native.ft").replace("Rx[Int].make(\"x\", pure fn(t: StringView) Int => t.scalarCount())", "Rx[Int](pattern: \"x\", build: pure fn(t: StringView) Int => t.scalarCount())"),
            "D-2650", "main", "calls `Counter.named`");
    // the constructor where the closure is made with a method with `self`, and a free function that returns the class
    let class = "import fortis.host { Console }\nclass Rx[C] {\n  export pattern: String\n  build: pure fn(StringView) C\n  func run(self, text: StringView) C => (self.build)(text)\n}\n";
    built(&format!("{class}func main(console: Console) {{\n  let r = Rx[Int](pattern: \"y\", build: pure fn(t: StringView) Int => t.byteCount())\n  console.print(\"${{r.run(\"ab\")}}\")\n}}\n"));
    built(&format!("{class}func make() Rx[Int] => Rx[Int](pattern: \"x\", build: pure fn(t: StringView) Int => t.scalarCount())\nfunc main(console: Console) {{\n  let m = make()\n  console.print(\"${{m.run(\"abc\")}}\")\n}}\n"));
}

#[test]
fn different_closures_in_a_collection_no_binding_holds_are_refused() {
    // D-2573: a list literal returned, given to a parameter and nested, and a list of tuples filled by `push`
    refused(&known("d2573_closures_held_elsewhere.ft"), "D-2573", "literal", "a list literal that no local binding");
    refused(&known("d2573_closures_held_elsewhere.ft").replace("  return [fn(x: Int) Int => Int.wrappingSub(x, 1), fn[copy k](x: Int) Int => Int.wrappingAdd(x, k)]", "  let fs: List[fn(Int) Int] = [fn(x: Int) Int => Int.wrappingSub(x, 1), fn[copy k](x: Int) Int => Int.wrappingAdd(x, k)]\n  return fs"),
            "D-2573", "main", "gives `ps` elements that hold different functions");
    let given = "import fortis.host { Console }\nfunc runAll(console: Console, fs: List[fn(Int) Int]) {\n  for f in fs {\n    console.print(\"${f(10)}\")\n  }\n}\nfunc main(console: Console) {\n  let k = 3\n  runAll(console, [fn(x: Int) Int => Int.wrappingSub(x, 1), fn[copy k](x: Int) Int => Int.wrappingAdd(x, k)])\n}\n";
    refused(given, "D-2573", "main", "a list literal");
    refused(&given.replace("runAll(console, [", "let nested: List[List[fn(Int) Int]] = [[").replace("x, k)])", "x, k)]]\n  console.print(\"${nested.count()}\")"), "D-2573", "main", "a list literal");
    // a local binding of a declared `fn` element type, filled by a literal or by `push`; one closure; functions that
    // capture nothing, which rustc makes pointers; a list of tuples given one closure
    built("import fortis.host { Console }\nfunc literal(k: Int) List[fn(Int) Int] {\n  let fs: List[fn(Int) Int] = [fn(x: Int) Int => Int.wrappingSub(x, 1), fn[copy k](x: Int) Int => Int.wrappingAdd(x, k)]\n  return fs\n}\nfunc plain() List[fn(Int) Int] => [fn(x: Int) Int => Int.wrappingSub(x, 1), fn(x: Int) Int => Int.wrappingAdd(x, 1)]\nfunc main(console: Console) {\n  let k = 2\n  let mut gs: List[fn(Int) Int] = List.default()\n  gs.push(fn(x: Int) Int => Int.wrappingAdd(x, 1))\n  gs.push(fn[copy k](x: Int) Int => Int.wrappingMul(x, k))\n  let mut ps: List[(String, fn(Int) Int)] = List.default()\n  ps.push((\"by\", fn[copy k](x: Int) Int => Int.wrappingMul(x, k)))\n  console.print(\"${literal(3).count()} ${plain().count()} ${gs.count()} ${ps.count()}\")\n}\n");
}

#[test]
fn a_view_held_in_a_tuple_or_returned_from_a_slice_binding_is_refused() {
    // D-3053: a `StringView` parameter in a tuple, alone and in a branch join
    refused(&known("d3053_tuple_view_native.ft"), "D-3053", "d", "holds the view `s` in a tuple");
    refused(&known("d3053_tuple_view_native.ft"), "D-3053", "e", "holds the view `s` in a tuple");
    // D-3071: a `StringView`'s slice bound to a local and returned as a loan of the text it views
    refused(&known("d3071_view_slice_returned_natively.ft"), "D-3071", "fromView", "returns `h`");
    // the slice returned as it is made, a `String`'s slice bound and returned, and a tuple of owned text, build
    built("import fortis.host { Console }\ntry func direct(text: String) StringView from text {\n  let v = alias text.trim()\n  return v.slice(0, 1) or fail\n}\ntry func fromString(text: String) StringView from text {\n  let h = text.slice(0, 2) or fail\n  return h\n}\nfunc d(s: String) Int {\n  let r = (1, copy s)\n  return Int.wrappingAdd(r.0, r.1.byteCount())\n}\ntry func main(console: Console) {\n  let s = String.from(\"hello\")\n  let x = direct(alias s) or fail\n  let y = fromString(alias s) or fail\n  console.print(\"${x} ${y} ${d(String.from(\"ab\"))}\")\n}\n");
}

#[test]
fn a_view_binding_given_a_second_parameters_view_is_refused() {
    // D-3170: a `let mut` view given `b`'s view on a path that returns `a`'s, then returned as a loan of `a` (rustc E0621)
    refused(&known("d3170_view_binding_two_parameters_native.ft"), "D-3170", "earlyReturn", "also gives a view of `b`");
    // D-3071's second shape: a view given by both branches of an `if`, held as text of its own
    refused(&known("d3071_view_given_by_branches_native.ft"), "D-3071", "given", "returns `x`");
    // bindings given only views of the result's origin, on every path, lower: D-3100's accepted fixture
    built(&programs("own_d3100_view_join_ok.ft"));
}

#[test]
fn a_lent_optional_coalesced_into_a_value_of_its_own_is_refused() {
    // D-3151: `alias place ?? fallback` whose result the checkers type as a value of its own
    refused(&known("d3151_alias_coalesce_owned_native.ft"), "D-3151", "main", "gives `??` a lent optional (`alias …`)");
    // a copy of the place, and the `??` used where it is read, build
    built("import fortis.host { Console }\nclass R {\n  export code: String?\n}\nfunc main(console: Console) {\n  let kept = R(code: \"b\")\n  let c = copy kept.code ?? \"-\"\n  console.print(\"${c} ${kept.code ?? \"-\"}\")\n}\n");
}

#[test]
fn the_shapes_fixed_here_build() {
    // D-3019: `let _ = …` binds a local natively, `_` written by its byte (`let mut _` does not parse)
    let rs = lowered(&programs("exec_d3019_let_underscore.ft")).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rs.contains("__ft_5f") && !rs.contains("let mut _:") && !rs.contains("let mut _ "), "{rs}");
    // D-2740: an optional field read through a loan is matched as a loan of the place
    let rs = lowered(&programs("exec_d2740_lent_optional_coalesce.ft")).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rs.contains("r.code.as_ref()") && rs.contains("r.item.as_ref()"), "{rs}");
    // D-3150: a read of `_` reads the binding, natively through the name the binding has
    let rs = lowered(&programs("exec_d3150_underscore_read.ft")).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rs.contains("rt::interp!(__ft_5f)") || rs.contains("__ft_5f)"), "{rs}");
    // D-3068: a `let mut` view assigned views is a `&str`
    let rs = lowered(&programs("exec_d3068_assigned_view.ft")).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(rs.contains("let mut here: &str = \"\";"), "{rs}");
}

/// X-1428: every program under conformance/known-defects whose header says `// native-refusal: D-N` is refused before
/// any Rust is written, with an E-INT-001 that names D-N. The records check (docs/delivery/tools/limitations.py, the
/// `limitations` step) holds every open defect whose program reached rustc to such a program, so a shape that reaches
/// rustc cannot ship as a known limitation without its named refusal.
#[test]
fn every_named_refusal_program_is_refused_by_name() {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "ft") {
                out.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/known-defects");
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut named = 0;
    let mut wrong = Vec::new();
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        let ids: Vec<String> = source.lines().take_while(|l| l.starts_with("//")).filter_map(|l| l.strip_prefix("// native-refusal: ")).map(|s| s.trim().to_string()).collect();
        for id in ids {
            named += 1;
            match lowered(&source) {
                Ok(_) => wrong.push(format!("{}: builds, where it says native code refuses it ({id})", path.display())),
                Err(errors) if !errors.iter().any(|e| e.message.contains(&format!("({id})")) || e.message.contains(&format!("{id})")) || e.message.contains(&format!("{id};"))) => {
                    wrong.push(format!("{}: refused without naming {id}: {errors:?}", path.display()))
                }
                Err(_) => {}
            }
        }
    }
    assert!(named >= 30, "only {named} programs say native code refuses them");
    assert!(wrong.is_empty(), "{wrong:#?}");
}
