//! Recording and virtual test adapters, separate from live host I/O (X-817).
#![forbid(unsafe_code)]
use std::cell::RefCell;
use fortis_runtime::test_capabilities::Folder;
use fortis_runtime::testing::Json;
use crate::host::{Clock, Console, Random, FileSystem, Environment, Network};
#[derive(Default)]
struct State { lines: Vec<String>, clocks: Vec<i64>, seeds: Vec<u64>, roots: Vec<Option<String>>, folder: Option<Folder> }
thread_local! { static ACTIVE: RefCell<Option<State>> = const { RefCell::new(None) }; }
fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    ACTIVE.with(|s| f(s.borrow_mut().as_mut().expect("test capability outside its activation")))
}
pub fn release() { ACTIVE.with(|s| { s.borrow_mut().take(); }); }
pub(crate) fn print(line: &str) { with(|s| s.lines.push(line.to_string())); }
pub(crate) fn printed() -> Vec<String> { with(|s| s.lines.clone()) }
pub(crate) fn now(i: usize) -> i64 { with(|s| s.clocks[i]) }
pub(crate) struct ClockOverflow;
pub(crate) fn advance(i: usize, ns: i64) {
    let next = with(|s| fortis_runtime::test_capabilities::advance_clock(s.clocks[i], ns));
    let next = next.unwrap_or_else(|| std::panic::resume_unwind(Box::new(ClockOverflow)));
    with(|s| s.clocks[i] = next);
}
pub(crate) fn random(seed: u64) -> usize { with(|s| { let i=s.seeds.len(); s.seeds.push(seed); i }) }
pub(crate) fn seed(i: usize) -> u64 { with(|s| s.seeds[i]) }
pub(crate) fn set_seed(i: usize, seed: u64) { with(|s| s.seeds[i]=seed); }
pub(crate) fn root(i: usize) -> Option<String> { with(|s| s.roots[i].clone()) }
pub(crate) fn subtree(path: String) -> usize { with(|s| { let i=s.roots.len(); s.roots.push(Some(path)); i }) }

pub struct Supplied { kinds: Vec<String>, seed: u64 }
impl Supplied {
    pub fn new(kinds: &[&str], seed: u64) -> std::io::Result<Self> {
        let mut state = State::default();
        for kind in kinds {
            match *kind {
                "Clock" => state.clocks.push(0),
                "Random" => state.seeds.push(seed),
                "Console" | "Environment" | "Network" => {},
                "FileSystem" => {
                    let folder = Folder::new().ok();
                    state.roots.push(folder.as_ref().map(|f| f.path().to_string_lossy().into_owned()));
                    state.folder = folder;
                },
                _ => return Err(std::io::Error::other(format!("unsupported test capability {kind}"))),
            }
        }
        ACTIVE.with(|s| { assert!(s.borrow().is_none(), "nested test activation"); *s.borrow_mut() = Some(state); });
        Ok(Self { kinds: kinds.iter().map(|s| s.to_string()).collect(), seed })
    }
    fn require(&self, kind: &str) { assert!(self.kinds.iter().any(|k| k == kind)); }
    pub fn clock(&self) -> Clock { self.require("Clock"); Clock::testing(0) }
    pub fn console(&self) -> Console { self.require("Console"); Console::recording() }
    pub fn random(&self) -> Random { self.require("Random"); Random::testing(0) }
    pub fn file_system(&self) -> FileSystem { self.require("FileSystem"); FileSystem::testing(0) }
    pub fn environment(&self) -> Environment { self.require("Environment"); Environment::empty() }
    pub fn network(&self) -> Network { self.require("Network"); Network::loopback() }
    pub fn evidence(&self, record: &mut Json, status: &str) {
        if self.kinds.is_empty() { return; }
        if let Json::Obj(fields) = record {
            fields.insert("capabilities".into(), Json::strs(self.kinds.clone()));
            fields.insert("seed".into(), Json::str(self.seed.to_string()));
            if self.kinds.iter().any(|k| k == "Clock") { fields.insert("clock".into(), Json::str("0")); }
            if status != "pass" && self.kinds.iter().any(|k| k == "Console") { fields.insert("printed".into(), Json::strs(printed())); }
        }
    }
}
impl Drop for Supplied { fn drop(&mut self) { release(); } }
