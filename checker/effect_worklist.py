"""Dependency-driven least fixed points, with SCCs visited callee first (X-755).

Reads are recorded after name/type resolution. Versions describe semantic facts,
not source sites. Discovery visits each unit once; later work is limited to readers
of changed facts. A new edge or unit invalidates the SCC order, never the facts.
"""


class Worklist:
    def __init__(self):
        self.reads, self.evaluations = [], []
        self.versions, self.owners, self.users = {}, {}, {}
        self.dirty, self.edges = set(), []
        self.active, self.unseen, self.ranks = None, 0, None

    def add(self):
        job = len(self.reads)
        self.reads.append({})
        self.evaluations.append(0)
        self.edges.append(set())
        self.ranks = None
        return job

    def begin(self, job):
        self.active = job
        self.dirty.discard(job)
        self.reads[job].clear()

    def read(self, key):
        if self.active is None:
            return
        self.reads[self.active][key] = self.versions.get(key, 0)
        self.users.setdefault(key, set()).add(self.active)
        if key in self.owners:
            self.edge(self.active, self.owners[key])

    def edge(self, caller, callee):
        if callee not in self.edges[caller]:
            self.edges[caller].add(callee)
            self.ranks = None

    def publish(self, key, changed):
        if self.active is None:
            return
        self.owners[key] = self.active
        for caller in self.users.get(key, ()):
            self.edge(caller, self.active)
        if changed:
            self.versions[key] = self.versions.get(key, 0) + 1
            self.dirty.update(self.users.get(key, ()))

    def finish(self):
        self.evaluations[self.active] += 1
        self.active = None

    def next(self):
        if self.unseen < len(self.reads):
            job = self.unseen
            self.unseen += 1
            return job
        self.dirty = {j for j in self.dirty if any(v != self.versions.get(k, 0) for k, v in self.reads[j].items())}
        if not self.dirty:
            return None
        if sum(self.evaluations) > 64 * (len(self.reads) + 1) ** 2:
            raise RuntimeError('effect summaries did not converge')
        if self.ranks is None:
            self.ranks = component_ranks(self.edges)
        return min(self.dirty, key=lambda j: (self.ranks[j], j))


def component_ranks(edges):
    """Iterative Kosaraju: no Python recursion limit for a long call chain."""
    seen, finished = set(), []
    for root in range(len(edges)):
        stack = [(root, False)]
        while stack:
            node, done = stack.pop()
            if done:
                finished.append(node)
            elif node not in seen:
                seen.add(node)
                stack.append((node, True))
                stack.extend((n, False) for n in sorted(edges[node], reverse=True) if n not in seen)
    reverse = [set() for _ in edges]
    for caller, targets in enumerate(edges):
        for callee in targets:
            reverse[callee].add(caller)
    ranks, component = [None] * len(edges), 0
    for root in reversed(finished):
        if ranks[root] is not None:
            continue
        stack = [root]
        while stack:
            node = stack.pop()
            if ranks[node] is not None:
                continue
            ranks[node] = -component
            stack.extend(reverse[node])
        component += 1
    return ranks
