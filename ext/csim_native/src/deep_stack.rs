// A stack of its own for what recurses as deep as the page's tree does: the layout, its painting order, the text a page
// renders. The layout takes some 12 KB of stack a level, and the caller's may be any size: a Ruby Fiber's — which is what
// Capybara's lazy results are filtered on — is 512 KB, some forty elements deep, and past it is the end of the process.

use corosensei::stack::DefaultStack;
use corosensei::{CoroutineResult, ScopedCoroutine, Yielder};
use std::cell::RefCell;

// Some twenty thousand levels' worth: address space, of which only the pages once reached are memory.
const SIZE: usize = 256 << 20;

thread_local! {
    // The thread's, kept between passes.
    static STACK: RefCell<Option<DefaultStack>> = const { RefCell::new(None) };
}

// What `f` comes to, run on that stack (on the caller's where there is no address space for one). `f` calls into neither V8
// nor Ruby: each knows the stack it runs on by its addresses.
pub(crate) fn on_deep_stack<R>(f: impl FnOnce() -> R) -> R {
    let Some(mut stack) = STACK.with_borrow_mut(Option::take).or_else(|| DefaultStack::new(SIZE).ok()) else { return f() };
    let coroutine = ScopedCoroutine::with_stack(&mut stack, |_: &Yielder<(), ()>, ()| f());
    let answer = coroutine.scope(|mut coroutine| coroutine.resume(()));
    STACK.set(Some(stack));
    match answer {
        CoroutineResult::Return(answer) => answer,
        CoroutineResult::Yield(()) => unreachable!("`f` is handed nothing to yield by"),
    }
}

#[cfg(test)]
mod tests {
    use super::on_deep_stack;

    fn depth(n: usize) -> usize {
        let frame = std::hint::black_box([n; 1024]);
        if n == 0 { 0 } else { 1 + depth(frame[7] - 1) }
    }

    // (…ten thousand frames of 8 KB, where a test's own thread has 2 MB; within another, too)
    #[test]
    fn holds_what_the_callers_stack_does_not() {
        assert_eq!(on_deep_stack(|| depth(10_000)), 10_000);
        assert_eq!(on_deep_stack(|| on_deep_stack(|| depth(10_000))), 10_000);
    }

    #[test]
    fn a_panic_is_the_callers() {
        let caught = std::panic::catch_unwind(|| on_deep_stack(|| panic!("there")));
        assert_eq!(caught.unwrap_err().downcast_ref::<&str>(), Some(&"there"));
        assert_eq!(on_deep_stack(|| 1), 1);
    }
}
