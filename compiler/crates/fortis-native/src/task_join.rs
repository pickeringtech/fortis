//! A typed join tree survives bindings and factory returns without boxing its leaves.
use super::*;
use fortis_pin_project::pin_project;

/// Native future representation: a join exposes its leaves to its enclosing join.
/// Ordinary async functions remain one leaf, even when their body awaits a join.
pub trait FutureTree: Future<Output = Async<Self::Value>> {
    type Value;
    fn visit(self: Pin<&mut Self>, visitor: &mut dyn FnMut(&mut dyn JoinOperand));
    fn take_result(self: Pin<&mut Self>) -> Async<Self::Value>;
    fn dispose(self: Pin<&mut Self>, consume: impl FnOnce(Self::Value));
}

pin_project! {
    pub struct Leaf<F: Future> {
        #[pin]
        future: F,
        name: &'static str,
        state: Option<(usize, bool, Option<fortis_runtime::tracing::Context>)>,
        output: Option<F::Output>,
    }
}
impl<F: Future> Leaf<F> {
    pub fn new(name: &'static str, future: F) -> Self {
        Self { future, name, state: None, output: None }
    }
}
impl<F: Future> Future for Leaf<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.project().future.poll(cx)
    }
}
impl<F, T> FutureTree for Leaf<F> where F: Future<Output = Async<T>> {
    type Value = T;
    fn visit(self: Pin<&mut Self>, visitor: &mut dyn FnMut(&mut dyn JoinOperand)) {
        let this = self.project();
        let mut leaf = match this.state.take() {
            Some((n, started, trace_context)) => JoinLeaf {
                fname: this.name, n, started, trace_context, fut: this.future, out: this.output.take(),
            },
            None => JoinLeaf::new(this.name, this.future),
        };
        visitor(&mut leaf);
        *this.state = Some((leaf.n, leaf.started, leaf.trace_context));
        *this.output = leaf.out;
    }
    fn take_result(self: Pin<&mut Self>) -> Async<T> {
        self.project().output.take().unwrap_or(Err(Cancelled))
    }
    fn dispose(self: Pin<&mut Self>, consume: impl FnOnce(T)) {
        if let Some(Ok(value)) = self.project().output.take() { consume(value); }
    }
}

pin_project! {
    pub struct Pair<A, B, DA, DB> {
        #[pin]
        left: A,
        #[pin]
        right: B,
        dispose_left: Option<DA>,
        dispose_right: Option<DB>,
        driver: Driver,
    }
}
#[derive(Default)]
struct Driver {
    started: bool,
    target: usize,
    suspended: bool,
    cancelled: bool,
    launched: bool,
}

pub fn join_values<A, B, DA, DB>(left: FutureValue<A>, right: FutureValue<B>, da: DA, db: DB)
    -> FutureValue<Pair<A, B, DA, DB>>
where A: FutureTree, B: FutureTree, DA: FnOnce(A::Value), DB: FnOnce(B::Value) {
    FutureValue { name: "join", future: Pair { left: left.future, right: right.future,
        dispose_left: Some(da), dispose_right: Some(db), driver: Driver::default() } }
}

impl<A, B, DA, DB> FutureTree for Pair<A, B, DA, DB>
where A: FutureTree, B: FutureTree, DA: FnOnce(A::Value), DB: FnOnce(B::Value) {
    type Value = (A::Value, B::Value);
    fn visit(self: Pin<&mut Self>, visitor: &mut dyn FnMut(&mut dyn JoinOperand)) {
        let this = self.project();
        this.left.visit(visitor);
        this.right.visit(visitor);
    }
    fn take_result(self: Pin<&mut Self>) -> Async<Self::Value> {
        let this = self.project();
        Ok((this.left.take_result()?, this.right.take_result()?))
    }
    fn dispose(self: Pin<&mut Self>, _consume: impl FnOnce(Self::Value)) {
        let this = self.project();
        // A partial tuple cannot be returned. Each subtree retains its own typed consumer.
        this.left.dispose(this.dispose_left.take().unwrap());
        this.right.dispose(this.dispose_right.take().unwrap());
    }
}
impl<A, B, DA, DB> Future for Pair<A, B, DA, DB>
where A: FutureTree, B: FutureTree, DA: FnOnce(A::Value), DB: FnOnce(B::Value) {
    type Output = Async<(A::Value, B::Value)>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.as_ref().project_ref().driver.started {
            if let Err(c) = begin_join() { return Poll::Ready(Err(c)); }
            self.as_mut().project().driver.started = true;
            self.as_mut().visit(&mut |_| {}); // register every leaf before any starts
        }
        loop {
            let mut this = self.as_mut().project();
            if cancelled() && !this.driver.cancelled {
                this.driver.cancelled = true;
                resumed();
                let mut cancel = |leaf: &mut dyn JoinOperand| {
                    if !leaf.done() { let (f, n) = leaf.identity(); trace(|| format!("cancel {f}#{n}")); }
                };
                this.left.as_mut().visit(&mut cancel);
                this.right.as_mut().visit(&mut cancel);
                this.driver.suspended = false;
            }
            let mut count = 0;
            let mut target = None;
            let mut inspect = |leaf: &mut dyn JoinOperand| {
                if count == this.driver.target { target = Some((leaf.done(), leaf.identity())); }
                count += 1;
            };
            this.left.as_mut().visit(&mut inspect);
            this.right.as_mut().visit(&mut inspect);
            let Some((done, (f, n))) = target else {
                if this.driver.cancelled {
                    self.as_mut().dispose(|_| {});
                    return Poll::Ready(join_cancelled());
                }
                return Poll::Ready(self.take_result());
            };
            if done {
                if this.driver.suspended { this.driver.suspended = false; resumed(); }
                if !this.driver.cancelled { trace(|| format!("join {f}#{n}")); }
                this.driver.target += 1;
                continue;
            }
            if !this.driver.suspended {
                this.driver.suspended = true;
                trace(|| format!("suspend {}", current_name()));
            }
            if !this.driver.launched { this.driver.launched = true; bump(); return Poll::Pending; }
            let before = with(|e| e.progress);
            let mut completed = false;
            let mut poll = |leaf: &mut dyn JoinOperand| {
                if !completed && !leaf.done() { completed = leaf.poll(cx); }
            };
            this.left.visit(&mut poll);
            this.right.visit(&mut poll);
            if with(|e| e.progress) == before { return Poll::Pending; }
        }
    }
}

// ---- N4 (D-1617): a function that returns a future from several `return`s
pin_project! {
    /// The future one of several `return`s gave (D-1617): each return's state machine is its own type, so a
    /// function with more than one is lowered to a nest of choices, `first` for one return and `rest` for the
    /// others. It is the chosen future itself, and a join sees its leaves as before; nothing is boxed.
    #[project = ChoiceProj]
    pub enum Choice<A, B> {
        First { #[pin] future: A },
        Rest { #[pin] future: B },
    }
}
pub fn first<A, B>(value: FutureValue<A>) -> FutureValue<Choice<A, B>> {
    FutureValue { name: value.name, future: Choice::First { future: value.future } }
}
pub fn rest<A, B>(value: FutureValue<B>) -> FutureValue<Choice<A, B>> {
    FutureValue { name: value.name, future: Choice::Rest { future: value.future } }
}
impl<A: Future, B: Future<Output = A::Output>> Future for Choice<A, B> {
    type Output = A::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.project() {
            ChoiceProj::First { future } => future.poll(cx),
            ChoiceProj::Rest { future } => future.poll(cx),
        }
    }
}
impl<A: FutureTree, B: FutureTree<Value = A::Value>> FutureTree for Choice<A, B> {
    type Value = A::Value;
    fn visit(self: Pin<&mut Self>, visitor: &mut dyn FnMut(&mut dyn JoinOperand)) {
        match self.project() {
            ChoiceProj::First { future } => future.visit(visitor),
            ChoiceProj::Rest { future } => future.visit(visitor),
        }
    }
    fn take_result(self: Pin<&mut Self>) -> Async<Self::Value> {
        match self.project() {
            ChoiceProj::First { future } => future.take_result(),
            ChoiceProj::Rest { future } => future.take_result(),
        }
    }
    fn dispose(self: Pin<&mut Self>, consume: impl FnOnce(Self::Value)) {
        match self.project() {
            ChoiceProj::First { future } => future.dispose(consume),
            ChoiceProj::Rest { future } => future.dispose(consume),
        }
    }
}
// ---- end N4

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_of_returned_futures_is_the_chosen_future_and_its_join_leaves() {
        fn pick(flag: bool) -> FutureValue<impl FutureTree<Value = (i32, i32)>> {
            if flag {
                return first(join_values(FutureValue::new("a", async { Ok(1) }), FutureValue::new("b", async { Ok(2) }), drop, drop));
            }
            rest(join_values(FutureValue::new("b", async { Ok(2) }), FutureValue::new("a", async { Ok(1) }), drop, drop))
        }
        set_tracing(true);
        let result = block_on(async { Ok::<_, Cancelled>((pick(true).await?, pick(false).await?)) });
        assert_eq!(result, Ok(((1, 2), (2, 1))));
        let trace = take_trace();
        assert!(trace.iter().any(|s| s == "launch a#1") && trace.iter().any(|s| s == "launch b#2"));
        assert!(!trace.iter().any(|s| s.contains("join#")));
    }

    #[test]
    fn bound_nested_tree_has_only_leaf_identities_and_reconstructs_results() {
        set_tracing(true);
        let result = block_on(async {
            let inner = join_values(FutureValue::new("b", async { Ok(2) }),
                FutureValue::new("c", async { Ok(3) }), drop, drop);
            join_values(FutureValue::new("a", async { Ok(1) }), inner, drop, drop).await
        });
        assert_eq!(result, Ok((1, (2, 3))));
        let trace = take_trace();
        assert_eq!(&trace[..3], ["launch a#1", "launch b#2", "launch c#3"]);
        assert!(!trace.iter().any(|s| s.contains("join#")));
    }

    #[test]
    fn cancelled_tree_finishes_all_leaves_then_consumes_in_flattened_order() {
        for failed in [false, true] {
            let consumed = RefCell::new(Vec::new());
            let record = |n| consumed.borrow_mut().push(n);
            let result = block_on(async {
                let scope = Scope::new();
                let _parent = scope.launch("parent", async {
                    let inner = join_values(
                        FutureValue::new("mid", async { awaited(sleep(1_000_000)).await?; Ok(if failed { Err(2) } else { Ok(2) }) }),
                        FutureValue::new("slow", async { let r = awaited(sleep(20_000_000)).await; record(0); r?; Ok(3) }),
                        |r: Result<i32, i32>| record(r.unwrap_or_else(|n| n)), record);
                    join_values(FutureValue::new("fast", async { awaited(sleep(1_000_000)).await?; Ok(1) }),
                        inner, record, |_| panic!("partial tuple must use leaf consumers")).await
                });
                scope.waiting(awaited(sleep(5_000_000))).await?;
                scope.finish().await
            });
            assert_eq!(result, Ok(()));
            assert_eq!(*consumed.borrow(), [0, 1, 2]);
        }
    }

    #[test]
    fn cancellation_before_first_poll_never_registers_or_starts_leaves() {
        let result = block_on(async {
            let scope = Scope::new();
            let _child = scope.launch("cold", async {
                join_values(FutureValue::new("a", async { panic!("cold leaf polled"); Ok(1) }),
                    FutureValue::new("b", async { Ok(2) }), drop, drop).await
            });
            scope.finish().await
        });
        assert_eq!(result, Ok(()));
    }
}
