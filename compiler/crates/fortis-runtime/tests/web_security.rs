//! Runtime cases shared by VM and native code; Python exercises the same boundaries.
#![cfg(all(feature = "http", feature = "data"))]
use fortis_runtime::{data::{Database, ErrorKind}, sessions, passwords, dispatch::{Request, Answer}};
use std::path::PathBuf;
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("fortis-s1-{}-{}", std::process::id(), NEXT.fetch_add(1,Ordering::Relaxed)));
        // resolved, as the FileSystem adapter gives Database::open a path (macOS: /var is /private/var; D-2227)
        std::fs::create_dir(&path).unwrap(); Self(path.canonicalize().unwrap())
    }
    fn database(&self) -> Database { Database::open(self.0.join("shop.db")).unwrap() }
}
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
#[test]
fn passwords_shared_table() {
    for row in fortis_testkit::read_cases("security/passwords.json") {
        let hash = row.input.get("hash").unwrap().as_str().unwrap();
        let password = row.input.get("password").unwrap().as_str().unwrap();
        assert_eq!(fortis_testkit::Json::Bool(passwords::matches(hash,password)),row.expect,"{}",row.name);
    }
}
#[test]
fn migrations_order_once_changed_gap_missing_and_rollback() {
    let dir = Temp::new(); let database = dir.database();
    let files = dir.0.join("migrations"); std::fs::create_dir(&files).unwrap();
    let write = |name: &str, sql: &str| std::fs::write(files.join(name),sql).unwrap();
    write("0002_insert.sql","INSERT INTO items VALUES(1);");
    write("0001_create.sql","CREATE TABLE items(id INTEGER) STRICT;");
    assert_eq!(database.migrate(&files).unwrap(),2); assert_eq!(database.migrate(&files).unwrap(),0);
    write("0001_create.sql","CREATE TABLE items(id TEXT) STRICT;");
    assert_eq!(database.migrate(&files).unwrap_err().kind,ErrorKind::MigrationMismatch);
    write("0001_create.sql","CREATE TABLE items(id INTEGER) STRICT;");
    write("0004_gap.sql","SELECT 1;");
    assert_eq!(database.migrate(&files).unwrap_err().kind,ErrorKind::MigrationMismatch);
    std::fs::remove_file(files.join("0004_gap.sql")).unwrap();
    write("0003_fail.sql","INSERT INTO items VALUES(2); SELECT * FROM absent;");
    assert_eq!(database.migrate(&files).unwrap_err().kind,ErrorKind::Unavailable);
    assert_eq!(database.connect().unwrap().query("SELECT count(*) AS n FROM items",&[]).unwrap(),["{\"n\":1}"]);
    std::fs::remove_file(files.join("0001_create.sql")).unwrap();
    assert_eq!(database.migrate(&files).unwrap_err().kind,ErrorKind::MigrationMismatch);
}
#[test]
fn migration_cannot_escape_or_weaken_hardening() {
    let dir = Temp::new(); let database = dir.database();
    let files = dir.0.join("migrations"); std::fs::create_dir(&files).unwrap();
    for sql in ["COMMIT;", "PRAGMA trusted_schema=ON;", "ATTACH ':memory:' AS other;", "DELETE FROM fortis_migrations;", "DROP TABLE fortis_migrations;"] {
        std::fs::write(files.join("0001_escape.sql"),sql).unwrap();
        assert_eq!(database.migrate(&files).unwrap_err().kind,ErrorKind::Unavailable,"{sql}");
    }
}
fn response() -> Answer { Answer { status: 200, content: Some("text/html; charset=utf-8"),body: String::new(),extra: vec![],failure:None,log:None } }
#[test]
fn sessions_rotate_expire_and_csrf_is_bound() {
    let dir = Temp::new(); let database = dir.database();
    database.connect().unwrap().execute(fortis_runtime::data::sessions::TABLE,&[]).unwrap();
    let config = sessions::configure(database,"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",2_000_000_000,"/login").unwrap();
    sessions::begin(Some(&config),&[],10);
    let (handle,token) = sessions::context();
    let headers = vec![("Cookie".into(),format!("{}={token}",sessions::CSRF)),("X-CSRF-Token".into(),token.clone())];
    sessions::begin(Some(&config),&headers,10);
    let request = Request { secure: false, method:"POST".into(),target:"/login".into(),headers:headers.clone(),body:String::new(), ..Request::default() };
    assert!(sessions::refusal(&request).is_none());
    let mut cross = request.clone(); cross.headers.push(("Sec-Fetch-Site".into(),"cross-site".into()));
    assert_eq!(sessions::refusal(&cross).unwrap().status,403);
    let mut missing = request.clone(); missing.headers.pop(); assert_eq!(sessions::refusal(&missing).unwrap().status,403);
    assert!(sessions::start(&handle,"{}").is_err()); // stale request handle
    let (handle,_) = sessions::context(); sessions::start(&handle,"{\"name\":\"A\"}").unwrap();
    let mut answer = response(); sessions::finish(&mut answer);
    let cookie = answer.extra.iter().find(|(_,v)| v.starts_with(sessions::SESSION)).unwrap().1.split(';').next().unwrap().to_string();
    assert!(answer.extra.iter().any(|(_,v)| v.contains("HttpOnly; Secure; SameSite=Lax; Path=/")));
    let bound = vec![("Cookie".into(),format!("{cookie}; {}={token}",sessions::CSRF))];
    sessions::begin(Some(&config),&bound,11); assert!(sessions::caller().is_some());
    let mut replay = request; replay.headers = bound; assert!(sessions::refusal(&replay).is_some());
    let (handle,_) = sessions::context(); sessions::start(&handle,"{}").unwrap();
    sessions::begin(Some(&config),&[("Cookie".into(),cookie.clone())],11); assert!(sessions::caller().is_none());
    let (handle,_) = sessions::context(); sessions::start(&handle,"{}").unwrap();
    let mut answer=response(); sessions::finish(&mut answer);
    let cookie=answer.extra.iter().rev().find(|(_,v)|v.starts_with(sessions::SESSION)).unwrap().1.split(';').next().unwrap().to_string();
    sessions::begin(Some(&config),&[("Cookie".into(),cookie)],13); assert!(sessions::caller().is_none());
    let (handle,_) = sessions::context(); sessions::end(&handle).unwrap();
    let mut answer=response(); sessions::finish(&mut answer); assert!(answer.extra.iter().any(|(_,v)|v.contains("Max-Age=0")));
}
#[test]
fn request_contexts_survive_interleaved_program_callbacks() {
    let dir = Temp::new(); let database = dir.database();
    database.connect().unwrap().execute(fortis_runtime::data::sessions::TABLE,&[]).unwrap();
    let config = sessions::configure(database,"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",2_000_000_000,"/login").unwrap();
    sessions::begin(Some(&config),&[],0); let a = sessions::capture(); let (ha,_) = sessions::context();
    sessions::begin(Some(&config),&[],0); let b = sessions::capture(); let (hb,_) = sessions::context();
    { let _guard = sessions::activate(a.clone()); sessions::start(&ha,"\"A\"").unwrap(); }
    { let _guard = sessions::activate(b); sessions::start(&hb,"\"B\"").unwrap(); assert_eq!(sessions::caller().as_deref(),Some("\"B\"")); }
    { let _guard = sessions::activate(a); assert_eq!(sessions::caller().as_deref(),Some("\"A\""));
      let answer = sessions::auth_answer(&Request {method:"HEAD".into(),target:"/private?a=1".into(),..Request::default()},401);
      assert_eq!(answer.status,303); assert!(answer.extra.contains(&("Location".into(),"/login?next=%2Fprivate%3Fa%3D1".into()))); }
    sessions::set(None);
}

#[test]
fn csrf_form_fields_shared_table() {
    let dir = Temp::new(); let database = dir.database();
    database.connect().unwrap().execute(fortis_runtime::data::sessions::TABLE,&[]).unwrap();
    let config = sessions::configure(database,"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",2_000_000_000,"/login").unwrap();
    for row in fortis_testkit::read_cases("security/csrf_fields.json") {
        sessions::begin(Some(&config),&[],0); let (_, token) = sessions::context();
        // a multipart form's `_csrf` part is read as a URL-encoded field is (Platform 4.2, 8.2; X-1408)
        let kind = row.input.get("contentType").and_then(|k| k.as_str()).unwrap_or("application/x-www-form-urlencoded").to_string();
        let mut headers = vec![("Cookie".into(),format!("{}={token}",sessions::CSRF)),("Content-Type".into(),kind)];
        if row.input.get("header") == Some(&fortis_testkit::Json::Bool(true)) { headers.push(("X-CSRF-Token".into(),token.clone())); }
        sessions::begin(Some(&config),&headers,0);
        let req = Request {method:"POST".into(),target:"/login".into(),headers,body:row.input.get("body").unwrap().as_str().unwrap().replace("TOKEN",&token),..Request::default()};
        if !req.headers.iter().any(|(k,_)| k.eq_ignore_ascii_case("x-csrf-token")) {
            let mut head=req.clone(); head.body.clear();
            assert!(sessions::preflight(&head).is_none());
            head.headers.push(("Origin".into(),"https://evil.test".into()));
            assert_eq!(sessions::preflight(&head).unwrap().status,403);
        }
        assert_eq!(fortis_testkit::Json::Bool(sessions::refusal(&req).is_none()),row.expect,"{}",row.name);
    }
    sessions::set(None);
}

#[test]
fn malformed_stored_csrf_secret_is_a_storage_failure() {
    let dir = Temp::new(); let database = dir.database();
    database.connect().unwrap().execute(fortis_runtime::data::sessions::TABLE,&[]).unwrap();
    let config = sessions::configure(database.clone(),"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk",2_000_000_000,"/login").unwrap();
    sessions::begin(Some(&config),&[],0); let (handle,_) = sessions::context(); sessions::start(&handle,"{}").unwrap();
    let mut answer = response(); sessions::finish(&mut answer);
    let cookie = answer.extra.iter().find(|(_,v)| v.starts_with(sessions::SESSION)).unwrap().1.split(';').next().unwrap().to_string();
    database.connect().unwrap().execute("UPDATE fortis_sessions SET csrf='☃'",&[]).unwrap();
    sessions::begin(Some(&config),&[("Cookie".into(),cookie)],0);
    assert!(sessions::load_failed());
    assert_eq!(sessions::preflight(&Request {method:"GET".into(),..Request::default()}).unwrap().status,500);
    assert_eq!(sessions::refusal(&Request {method:"GET".into(),..Request::default()}).unwrap().status,500);
    sessions::set(None);
}
