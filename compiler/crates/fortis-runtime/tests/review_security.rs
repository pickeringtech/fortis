//! Shared reproductions of the v0.4 security review, D-1268..1276.
#![cfg(all(feature = "http", feature = "data"))]
use fortis_runtime::{data::{Database, ErrorKind}, dispatch::{Answer, Request}, sessions};
use fortis_testkit::{read_cases, Json};
use std::path::PathBuf;
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("fortis-f2-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        // resolved, as the FileSystem adapter gives Database::open a path (macOS: /var is /private/var; D-2227)
        std::fs::create_dir(&path).unwrap(); Self(path.canonicalize().unwrap())
    }
    fn database(&self) -> Database {
        let db = Database::open(self.0.join("sessions.db")).unwrap();
        db.connect().unwrap().execute(fortis_runtime::data::sessions::TABLE, &[]).unwrap(); db
    }
}
impl Drop for Temp { fn drop(&mut self) { sessions::set(None); let _ = std::fs::remove_dir_all(&self.0); } }
fn text<'a>(v: &'a Json, k: &str) -> &'a str { v.get(k).unwrap().as_str().unwrap() }
fn number(v: &Json, k: &str) -> i64 { v.get(k).unwrap().as_i64().unwrap() }
fn config(db: Database, login: &str) -> String { sessions::configure(db, &"k".repeat(32), 2_000_000_000, login).unwrap() }
fn answer(content: &'static str) -> Answer { Answer { status:200, content:Some(content), body:String::new(), extra:vec![], failure:None, log:None } }
#[test]
fn csrf_origins() {
    let temp = Temp::new(); let cfg = config(temp.database(), "/login");
    for row in read_cases("security/csrf_origins.json") {
        sessions::begin(Some(&cfg), &[], 10); let (_, token) = sessions::context();
        let mut headers = vec![("Cookie".into(), format!("{}={token}", sessions::CSRF)), ("X-CSRF-Token".into(), token), ("Host".into(), text(&row.input,"host").into())];
        for origin in row.input.get("origins").unwrap().as_arr().unwrap() { headers.push(("Origin".into(),origin.as_str().unwrap().into())); }
        sessions::begin(Some(&cfg), &headers, 10);
        let req = Request { method:"POST".into(), headers, secure:row.input.get("secure")==Some(&Json::Bool(true)), ..Request::default() };
        assert_eq!(Json::Bool(sessions::refusal(&req).is_none()), row.expect, "{}", row.name);
    }
}
#[test]
fn session_responses() {
    for row in read_cases("security/session_responses.json") {
        let temp = Temp::new(); let db = temp.database();
        let cfg = config(db.clone(),row.input.get("login").and_then(Json::as_str).unwrap_or("/login"));
        let headers = if row.input.get("stale")==Some(&Json::Bool(true)) { vec![("Cookie".into(),format!("{}={}",sessions::SESSION,"0".repeat(64)))] } else { vec![] };
        let now = row.input.get("now").and_then(Json::as_i64).unwrap_or(10);
        sessions::begin(Some(&cfg), &headers, now);
        match text(&row.input,"kind") {
            "redirect" => {
                let result = sessions::auth_answer(&Request {method:"GET".into(),target:text(&row.input,"target").into(),..Request::default()},401);
                assert!(result.extra.contains(&("Location".into(),row.expect.as_str().unwrap().into())),"{}",row.name);
            }
            "page" => {
                let mut result = sessions::page(number(&row.input,"status") as u16,text(&row.input,"code")); sessions::finish(&mut result);
                assert_eq!(result.body,text(&row.expect,"body"),"{}",row.name);
                assert!(result.extra.contains(&("Cache-Control".into(),text(&row.expect,"cache").into())));
            }
            "finish" => {
                if row.input.get("session")==Some(&Json::Bool(false)) { sessions::set(None); }
                let (handle, _) = sessions::context();
                match row.input.get("action").and_then(Json::as_str) {
                    Some("start") => sessions::start(&handle, "{}").unwrap(),
                    Some("end") => sessions::end(&handle).unwrap(),
                    _ => (),
                }
                let mut result = answer(if row.input.get("content").and_then(Json::as_str)==Some("application/json") {"application/json"} else {"text/html; charset=utf-8"});
                if row.input.get("content") == Some(&Json::Null) { result.status = 303; result.content = None; }
                sessions::finish(&mut result);
                assert_eq!(result.extra.iter().find(|(k,_)|k=="Cache-Control").map(|(_,v)|v.as_str()),row.expect.as_str(),"{}",row.name);
            }
            "start" => {
                let (handle,_) = sessions::context(); sessions::start(&handle,"{}").unwrap();
                let mut result=answer("text/html; charset=utf-8"); sessions::finish(&mut result);
                let cookies: Vec<_> = result.extra.iter().filter(|(k,v)|k=="Set-Cookie" && v.starts_with(sessions::SESSION)).collect();
                assert_eq!(cookies.len() as i64,row.expect.as_i64().unwrap()); assert!(!cookies[0].1.contains("Max-Age=0"));
            }
            "expiry" => {
                db.connect().unwrap().execute(&format!("INSERT INTO fortis_sessions VALUES('unpresented','{{}}','{}',{})","a".repeat(64),number(&row.input,"expiry")),&[]).unwrap();
                let (handle,_) = sessions::context(); sessions::start(&handle,"{}").unwrap();
                assert_eq!(db.connect().unwrap().query("SELECT count(*) AS n FROM fortis_sessions WHERE id='unpresented'",&[]).unwrap(),[format!("{{\"n\":{}}}",row.expect.as_i64().unwrap())],"{}",row.name);
            }
            "failed_load" => {
                db.connect().unwrap().execute("DROP TABLE fortis_sessions",&[]).unwrap();
                sessions::begin(Some(&cfg), &[("Cookie".into(),format!("{}={}",sessions::SESSION,"0".repeat(64)))],now);
                assert_eq!(sessions::refusal(&Request::default()).unwrap().failure.as_deref(),row.expect.as_str());
            }
            _ => panic!("unknown case"),
        }
    }
}
#[test]
fn migrations() {
    for row in read_cases("security/migrations.json") {
        let temp=Temp::new(); let db=temp.database(); let directory=temp.0.join("migrations"); std::fs::create_dir(&directory).unwrap();
        let sql=row.input.as_str().unwrap(); std::fs::write(directory.join("0001_a.sql"),sql).unwrap();
        if row.expect==Json::Bool(true) {
            assert_eq!(db.migrate(&directory).unwrap(),1,"{}",row.name);
            let conn=db.connect().unwrap(); conn.execute("INSERT INTO t VALUES(1)",&[]).unwrap();
            assert_eq!(conn.query("SELECT count(*) AS n FROM fortis_migrations",&[]).unwrap(),["{\"n\":1}"]);
            if sql.contains("CREATE TABLE audit") { assert_eq!(conn.query("SELECT a FROM audit",&[]).unwrap(),["{\"a\":1}"]); }
        } else {
            assert_eq!(db.migrate(&directory).unwrap_err().kind,ErrorKind::Unavailable,"{}",row.name);
            assert!(db.connect().unwrap().query("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name != 'fortis_sessions'",&[]).unwrap().is_empty(),"{}",row.name);
        }
    }
}
