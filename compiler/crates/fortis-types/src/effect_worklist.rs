//! Dependency-driven least fixed points. Resolved summary reads determine the
//! graph; SCCs run callee first, and only readers of changed facts run again.
use std::collections::{BTreeMap, BTreeSet};

pub struct Worklist<K: Ord> {
    reads: Vec<BTreeMap<K, usize>>,
    pub evaluations: Vec<usize>,
    versions: BTreeMap<K, usize>,
    owners: BTreeMap<K, usize>,
    users: BTreeMap<K, BTreeSet<usize>>,
    dirty: BTreeSet<usize>,
    edges: Vec<BTreeSet<usize>>,
    active: Option<usize>,
    unseen: usize,
    ranks: Option<Vec<isize>>,
}

impl<K: Ord> Default for Worklist<K> {
    fn default() -> Self {
        Self { reads: vec![], evaluations: vec![], versions: BTreeMap::new(), owners: BTreeMap::new(),
            users: BTreeMap::new(), dirty: BTreeSet::new(), edges: vec![], active: None, unseen: 0, ranks: None }
    }
}

impl<K: Ord + Clone> Worklist<K> {
    pub fn add(&mut self) -> usize {
        let job = self.reads.len();
        self.reads.push(BTreeMap::new()); self.evaluations.push(0); self.edges.push(BTreeSet::new()); self.ranks = None;
        job
    }
    pub fn begin(&mut self, job: usize) {
        self.active = Some(job); self.dirty.remove(&job); self.reads[job].clear();
    }
    pub fn read(&mut self, key: K) {
        let Some(job) = self.active else { return };
        self.reads[job].insert(key.clone(), *self.versions.get(&key).unwrap_or(&0));
        self.users.entry(key.clone()).or_default().insert(job);
        if let Some(&callee) = self.owners.get(&key) { self.edge(job, callee); }
    }
    fn edge(&mut self, caller: usize, callee: usize) {
        if self.edges[caller].insert(callee) { self.ranks = None; }
    }
    pub fn publish(&mut self, key: K, changed: bool) {
        let Some(job) = self.active else { return };
        self.owners.insert(key.clone(), job);
        let users = self.users.get(&key).cloned().unwrap_or_default();
        for &caller in &users { self.edge(caller, job); }
        if changed {
            *self.versions.entry(key).or_default() += 1;
            self.dirty.extend(users);
        }
    }
    pub fn finish(&mut self) {
        self.evaluations[self.active.take().expect("active summary unit")] += 1;
    }
    pub fn next(&mut self) -> Option<usize> {
        if self.unseen < self.reads.len() { let job = self.unseen; self.unseen += 1; return Some(job); }
        self.dirty.retain(|&j| self.reads[j].iter().any(|(k, v)| *v != *self.versions.get(k).unwrap_or(&0)));
        if self.dirty.is_empty() { return None; }
        assert!(self.evaluations.iter().sum::<usize>() <= 64 * (self.reads.len() + 1).pow(2), "effect summaries did not converge");
        if self.ranks.is_none() { self.ranks = Some(component_ranks(&self.edges)); }
        let ranks = self.ranks.as_ref().unwrap();
        self.dirty.iter().min_by_key(|&&j| (ranks[j], j)).copied()
    }
}

fn component_ranks(edges: &[BTreeSet<usize>]) -> Vec<isize> {
    // Iterative Kosaraju also handles call chains longer than the host stack.
    let mut seen = vec![false; edges.len()];
    let mut finished = vec![];
    for root in 0..edges.len() {
        let mut stack = vec![(root, false)];
        while let Some((node, done)) = stack.pop() {
            if done { finished.push(node); }
            else if !seen[node] {
                seen[node] = true; stack.push((node, true));
                stack.extend(edges[node].iter().rev().filter(|&&n| !seen[n]).map(|&n| (n, false)));
            }
        }
    }
    let mut reverse = vec![BTreeSet::new(); edges.len()];
    for (caller, targets) in edges.iter().enumerate() { for &callee in targets { reverse[callee].insert(caller); } }
    let mut ranks = vec![None; edges.len()];
    let mut component = 0;
    for root in finished.into_iter().rev() {
        if ranks[root].is_some() { continue; }
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if ranks[node].is_some() { continue; }
            ranks[node] = Some(-component); stack.extend(reverse[node].iter().copied());
        }
        component += 1;
    }
    ranks.into_iter().map(Option::unwrap).collect()
}
