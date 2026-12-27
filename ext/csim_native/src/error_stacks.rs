//! The `stack` of an error as a page sees it: the bindings' own frames left out, as a browser's bindings, C++, are no frame
//! of one — of its text, of the call sites `Error.prepareStackTrace` is given, and of what `Error.stackTraceLimit` counts.
//!
//! V8 keeps an error's frames as it is made, as many as the limit says and the bindings' among them, and hands them to the
//! engine as its `stack` is first read (v8_shim.cc `page_stack`), which leaves the bindings' out. So that the page's are as
//! many as the page asked for, V8 is told to keep more of an error made with page code running beneath the bindings: by the
//! getter `Error.stackTraceLimit` is (v8_shim.cc `stack_trace_limit`), which answers a script the limit it set.
//!
//! (V8 leaves a script of its own type, its inspector's, out of the frames as it takes them, which would do all of this; but
//! it inlines no function of such a script, and a dispatch of an event to one listener took 1.5 times as long, a loop over
//! the tree 1.25 times — csim-bench err1, 2026-12-27. Nor can the type change as an error is made: a compiler thread asks for
//! it twice, and ends the process where the answers differ.)
//!
//! `CSIM_DRIVER_FRAMES` keeps the bindings' frames, for work on the driver.

use crate::dom::{Dom, dom};

// The frames the bindings have between a page's call and the page code it calls, and the most made room for: an event
// dispatched has six to nine.
const FRAMES_BETWEEN: u32 = 10;
const MOST_BETWEEN: u32 = 300;

#[derive(Default)]
pub(crate) struct ErrorStacks {
    // How many calls of the bindings' into page code are running, one within another (`calling_page`).
    page_calls: u32,
    // Whether a page's `Error.prepareStackTrace` is.
    preparing: bool,
}

unsafe extern "C" {
    fn csim_hide_bindings(isolate: v8::UnsafeRawIsolatePtr, context: *const v8::Context);
}

// The errors made in the realm of `context`, entered, from now on have none of the bindings' frames.
pub(crate) fn hide_bindings(scope: &mut v8::PinScope<'_, '_>, context: v8::Local<'_, v8::Context>) {
    if !crate::style::env_flag("CSIM_DRIVER_FRAMES") {
        // SAFETY: `context` is a live context of this isolate, entered on its thread.
        unsafe { csim_hide_bindings(scope.as_raw_isolate_ptr(), &*context) };
    }
}

// `run`, a call of the bindings' into page code.
pub(crate) fn calling_page<'s, 'i, T>(scope: &mut v8::PinScope<'s, 'i>, run: impl FnOnce(&mut v8::PinScope<'s, 'i>) -> T) -> T {
    dom(scope).error_stacks.page_calls += 1;
    let answer = run(scope);
    dom(scope).error_stacks.page_calls -= 1;
    answer
}

fn stacks<'a>(isolate: &'a mut v8::UnsafeRawIsolatePtr) -> Option<&'a mut ErrorStacks> {
    // SAFETY: V8 calls the shim on the isolate's own thread, with no borrow of the engine's state held as JavaScript runs.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(isolate) };
    isolate.get_slot_mut::<Dom>().map(|dom| &mut dom.error_stacks)
}

// How many frames V8 is to keep of an error made now, for the page's among them to be `limit`; or `UNBROKEN` for those above
// the first of the bindings', in a page's `Error.prepareStackTrace` — an error's `stack` read there is V8's own text.
const UNBROKEN: i32 = -1;
#[unsafe(no_mangle)]
extern "C" fn csim_frames_to_keep(mut isolate: v8::UnsafeRawIsolatePtr, limit: i32, in_microtask: bool) -> i32 {
    let Some(stacks) = stacks(&mut isolate).filter(|_| limit > 0) else { return limit };
    if stacks.preparing {
        return UNBROKEN;
    }
    // (…the frames beneath the page code the event loop calls no loss, but where V8 has the async functions that await a
    // microtask's after them)
    let calls = stacks.page_calls.saturating_sub(1) + u32::from(in_microtask);
    limit.saturating_add((calls * FRAMES_BETWEEN).min(MOST_BETWEEN) as i32)
}
#[unsafe(no_mangle)]
extern "C" fn csim_set_preparing(mut isolate: v8::UnsafeRawIsolatePtr, preparing: bool) {
    if let Some(stacks) = stacks(&mut isolate) {
        stacks.preparing = preparing;
    }
}
