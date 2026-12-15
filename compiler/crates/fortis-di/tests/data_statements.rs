//! SQL, including headers, is shared byte for byte with the Python checker.
use fortis_testkit::Json;
fn check(input:&Json,expected:&Json){
    let source=input.get("source").unwrap().as_str().unwrap();
    let (models,p)=fortis_di::models::analyse(source);assert!(p.is_empty(),"{source}\n{p:?}");
    let model=&models[0];
    let fields=input.get("where").unwrap().as_arr().unwrap().iter().map(|v|model.columns.iter().position(|c|c.name==v.as_str().unwrap()).unwrap()).collect::<Vec<_>>();
    let actual=fortis_di::models::statements(model,&fields);
    let all=expected;
    let expected=expected.get("statements").unwrap();
    for (name,sql) in actual {assert_eq!(Some(sql.as_str()),expected.get(&name).and_then(Json::as_str),"{source}\n{name}");}
    // the same members for PostgreSQL, fixed byte for byte too (X-1407)
    let postgres=fortis_di::models::postgres_statements(model,&fields);
    let wanted=all.get("postgres").expect("a postgres object");
    assert_eq!(postgres.len(),match wanted{Json::Obj(o)=>o.len(),_=>0},"{source}");
    for (name,sql) in postgres {assert_eq!(Some(sql.as_str()),wanted.get(&name).and_then(Json::as_str),"{source}\npostgres {name}");}
}
fortis_testkit::case_tests!("data/statements.json",check;
    column_int,
    optional_int,
    column_int8,
    optional_int8,
    column_int16,
    optional_int16,
    column_int32,
    optional_int32,
    column_int64,
    optional_int64,
    column_uint8,
    optional_uint8,
    column_uint16,
    optional_uint16,
    column_uint32,
    optional_uint32,
    column_uint64,
    optional_uint64,
    column_float,
    optional_float,
    column_bool,
    optional_bool,
    column_string,
    optional_string,
    generated_key,
    generated_key_only,
    string_key,
    nominal_columns,
    enum_columns,
    constant_defaults,
    where_one,
    where_several,
    where_reversed,
    postgres_integer_types,
    negative_zero_default,
    nul_string_default,
    long_name_postgres,
    string_key_where
);
