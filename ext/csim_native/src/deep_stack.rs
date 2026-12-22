// A stack of its own for what recurses as deep as the page's tree does: the layout, its painting order, the text a page
// renders. The layout takes some 12 KB of stack a level, and the caller's may be any size: a Ruby Fiber's — which is what
// Capybara's lazy results are filtered on — is 512 KB, some forty elements deep, and past it is the end of the process.
//
// Script nests a tree as deep as it likes (the parser alone has a limit), so no size is enough: a function that calls
// itself once a level goes through `on_deep_stack` at each, which goes on to another stack where the one it is on runs out.
// (One of a crate's, which can't — the `selectors` crate's `:has()` — has the one stack: some millions of elements deep.)

use corosensei::stack::{DefaultStack, Stack};
use corosensei::{CoroutineResult, ScopedCoroutine, Yielder};
use std::cell::{Cell, RefCell};

// One stack's size: address space, of which only the pages once reached are memory.
const SIZE: usize = 256 << 20;
// What must be left of it for `f` to run there: more than anything takes from one `on_deep_stack` to the next.
const ROOM: usize = 1 << 20;
// How much of a stack is kept, as memory, for the next pass: one used further than this is given back.
const KEPT: usize = 32 << 20;

thread_local! {
    // The thread's, kept between passes.
    static SPARE: RefCell<Option<DefaultStack>> = const { RefCell::new(None) };
    // Where the stack the thread is on ends, if it is one of these: past every address where it isn't.
    static END: Cell<usize> = const { Cell::new(usize::MAX) };
    // Whether the stack the thread is on was used further than is kept.
    static LONG: Cell<bool> = const { Cell::new(false) };
}

// What `f` comes to, run on such a stack: the one the caller is on, where it is one with room left. `f` calls into neither
// V8 nor Ruby: each knows the stack it runs on by its addresses.
#[inline]
pub(crate) fn on_deep_stack<R>(f: impl FnOnce() -> R) -> R {
    let here = 0u8;
    let left = (std::hint::black_box(&raw const here) as usize).saturating_sub(END.get());
    if left >= SIZE - KEPT || further(left) { f() } else { on_another(f) }
}

// (…whether the caller's stack, used further than is kept, still has room)
#[cold]
fn further(left: usize) -> bool {
    LONG.set(true);
    left >= ROOM
}

#[cold]
#[inline(never)]
fn on_another<R>(f: impl FnOnce() -> R) -> R {
    let Some(mut stack) = SPARE.with_borrow_mut(Option::take).or_else(|| DefaultStack::new(SIZE).ok()) else {
        // (…no address space for one: the caller's own has to do, where that is none of these — one of these has run out,
        // and the op that panics is the page's error, `guarded_op`, not the end of the process)
        assert!(END.get() == usize::MAX, "no address space for a stack");
        return f();
    };
    let caller = Caller { end: END.replace(stack.limit().get()), long: LONG.replace(false) };
    let coroutine = ScopedCoroutine::with_stack(&mut stack, |_: &Yielder<(), ()>, ()| f());
    let answer = coroutine.scope(|mut coroutine| coroutine.resume(()));
    if !LONG.get() {
        SPARE.set(Some(stack));
    }
    drop(caller);
    match answer {
        CoroutineResult::Return(answer) => answer,
        CoroutineResult::Yield(()) => unreachable!("`f` is handed nothing to yield by"),
    }
}

// The stack the caller was on, the thread's again however `f` ends.
struct Caller {
    end: usize,
    long: bool,
}

impl Drop for Caller {
    fn drop(&mut self) {
        END.set(self.end);
        LONG.set(self.long);
    }
}

#[cfg(test)]
mod tests {
    use super::on_deep_stack;

    fn depth(n: usize) -> usize {
        let frame = std::hint::black_box([n; 1024]);
        if n == 0 { 0 } else { 1 + depth(frame[7] - 1) }
    }

    // (…ten thousand frames of 8 KB, where a test's own thread has 2 MB)
    #[test]
    fn holds_what_the_callers_stack_does_not() {
        assert_eq!(on_deep_stack(|| depth(10_000)), 10_000);
    }

    // (…a hundred thousand: three stacks' worth)
    #[test]
    fn goes_on_to_another_where_one_runs_out() {
        fn deeper(n: usize) -> usize {
            let frame = std::hint::black_box([n; 1024]);
            if n == 0 { 0 } else { 1 + on_deep_stack(|| deeper(frame[7] - 1)) }
        }
        assert_eq!(deeper(100_000), 100_000);
        assert_eq!(on_deep_stack(|| depth(10_000)), 10_000);
    }

    #[test]
    fn a_panic_is_the_callers() {
        let caught = std::panic::catch_unwind(|| on_deep_stack(|| panic!("there")));
        assert_eq!(caught.unwrap_err().downcast_ref::<&str>(), Some(&"there"));
        assert_eq!(on_deep_stack(|| 1), 1);
    }
}
