// An ExtendableEvent's lifetime (Service Workers §4.5) — and, a FetchEvent's (§4.7), what its `respondWith` and its
// dispatch come to — on a handle the bindings' event holds (`__dom.ExtendableEventStateBase`): its pending promises count,
// whether any of its extend lifetime promises rejected and whether the platform waits for them all; its respond-with
// entered flag; whether its `handled` is settled, and how; and whether its answer went to the client. (Its wait to respond
// and respond-with error flags are the reactions to `respondWith`'s promise, which carry the outcome on: the bindings'.)
// "Is active", `waitUntil` and `respondWith`'s checks, and Handle Fetch's outcome at each of its turns are here. The
// promises themselves, their reactions and the response are the bindings' (workers.js).

use std::cell::RefCell;

use v8::cppgc::{GarbageCollected, Visitor};

// The wrapper tag `Object::wrap` / `unwrap` file the handle under (offscreen_canvas.rs' 21).
const TAG: u16 = 22;

// What marks an object as an extendable event's (its internal field 0).
static BRAND: u8 = 0;

#[derive(Default)]
struct Lifetime {
    // Its pending promises count, and whether one of its extend lifetime promises rejected.
    pending: u32,
    rejected: bool,
    // Whether the platform waits for them all to settle (`extAwait`): its dispatch is over and one is pending.
    awaited: bool,
    // A FetchEvent's respond-with entered flag (§4.7.1).
    respond_with_entered: bool,
    // …its `handled` promise's outcome — none while pending, whether it fulfilled — and whether the request was answered.
    handled: Option<bool>,
    answered: bool,
}

pub(crate) struct LifetimeHandle {
    lifetime: RefCell<Lifetime>,
}

unsafe impl GarbageCollected for LifetimeHandle {
    fn trace(&self, _visitor: &mut Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"LifetimeHandle"
    }
}

// `new __dom.ExtendableEventStateBase()` — an event's lifetime, nothing pending, no flag set.
fn construct(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if args.new_target().is_undefined() {
        return;
    }
    let obj = args.this();
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    obj.set_internal_field(0, brand.into());
    let handle = LifetimeHandle { lifetime: RefCell::new(Lifetime::default()) };
    let heap = scope.get_cpp_heap().expect("ExtendableEventStateBase is installed only on an isolate with a C++ heap");
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, handle);
        v8::Object::wrap::<TAG, LifetimeHandle>(scope, obj, &ptr);
    }
}

// The lifetime `value` wraps, or None for anything that is no event's (the brand first: `unwrap` reads garbage from an
// object it never wrapped).
fn lifetime<'h>(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<&'h RefCell<Lifetime>> {
    let obj = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = obj.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `construct`, which wrapped a LifetimeHandle under TAG; the handle lives while its
    // object, the argument, does — through this op.
    let handle = unsafe { v8::Object::unwrap::<TAG, LifetimeHandle>(scope, obj)? };
    Some(unsafe { &(*(handle.as_ref() as *const LifetimeHandle)).lifetime })
}

// `__dom.ExtendableEventStateBase`: the constructor of the isolate's template, made once per isolate.
fn base_function<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Function>> {
    scope.get_cpp_heap()?;
    let kept = crate::dom::dom(scope).extendable_event_template.clone();
    let template = match kept {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::FunctionTemplate::new(scope, construct);
            t.set_class_name(v8::String::new(scope, "ExtendableEventStateBase")?);
            t.instance_template(scope).set_internal_field_count(1);
            let global = v8::Global::new(scope, t);
            crate::dom::dom(scope).extendable_event_template = Some(global);
            t
        }
    };
    template.get_function(scope)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    if let (Some(base), Some(name)) = (base_function(scope), v8::String::new(scope, "ExtendableEventStateBase")) {
        ns.set(scope, name.into(), base.into());
    }
    crate::dom::register(scope, ns, "extWaitUntil", wait_until_op, context_id);
    crate::dom::register(scope, ns, "extSettled", settled_op, context_id);
    crate::dom::register(scope, ns, "extAwait", await_op, context_id);
    crate::dom::register(scope, ns, "fetchRespondWith", respond_with_op, context_id);
    crate::dom::register(scope, ns, "fetchDispatched", dispatched_op, context_id);
    crate::dom::register(scope, ns, "fetchFulfilled", fulfilled_op, context_id);
    crate::dom::register(scope, ns, "fetchHandled", handled_op, context_id);
    crate::dom::register(scope, ns, "fetchHandledState", handled_state_op, context_id);
}

impl Lifetime {
    // "Add lifetime promise": one more pending.
    fn add(&mut self) {
        self.pending += 1;
    }
    // …one of them settled — a microtask after, as "add lifetime promise" has it — `fulfilled` or not: whether the platform's
    // wait for them all is over, and how — `Some(ok)`, every one fulfilled — none where it waits on, or waits for none.
    fn settled(&mut self, fulfilled: bool) -> Option<bool> {
        self.pending = self.pending.saturating_sub(1);
        self.rejected |= !fulfilled;
        (self.pending == 0 && std::mem::take(&mut self.awaited)).then_some(!self.rejected)
    }
    // The platform's wait for them all, its dispatch over: over at once where none is pending — `Some(ok)` — else waited
    // for (`settled`).
    fn wait(&mut self) -> Option<bool> {
        self.awaited = self.pending > 0;
        (!self.awaited).then_some(!self.rejected)
    }
    // Its `handled` settled `ok` or not, where it is not yet: whether it is now.
    fn settle_handled(&mut self, ok: bool) -> bool {
        if self.handled.is_some() {
            return false;
        }
        self.handled = Some(ok);
        true
    }
}

// What a fetch event comes to (Service Workers "Create Fetch Event and Dispatch", "Handle Fetch"), its realm's to carry
// out (constants.js): the network's to answer, a network error, the promise `respondWith` was given waited for, and — that
// fulfilled — its Response delivered: buffered whole, or streamed frame by frame. A response whose body is a stream goes
// incrementally to a realm's fetch whose answer rides the event loop; not to a thread waiting for it in place (`in_place`:
// a navigation's, a synchronous request's), nor to a worker client (`realm` negative: the frames route to realms alone).
const OUTCOME_NETWORK: u32 = 0;
const OUTCOME_NETWORK_ERROR: u32 = 1;
const OUTCOME_WAIT: u32 = 2;
const OUTCOME_BUFFERED: u32 = 3;
const OUTCOME_STREAMED: u32 = 4;

impl Lifetime {
    // …its dispatch over: `respondWith` entered, it waits; else a canceled one's a network error, another's the network's.
    fn dispatched(&self, canceled: bool) -> u32 {
        match (self.respond_with_entered, canceled) {
            (true, _) => OUTCOME_WAIT,
            (false, true) => OUTCOME_NETWORK_ERROR,
            (false, false) => OUTCOME_NETWORK,
        }
    }
    // …and what `respondWith`'s promise fulfilled with, of response type `kind` — none for no Response, or for a network
    // error's: that is a network error ("respond-with error flag"; Fetch's HTTP fetch, a response of type "error").
    fn fulfilled(kind: Option<&str>, stream: bool, in_place: bool, realm: i32) -> u32 {
        match kind {
            None | Some("error") => OUTCOME_NETWORK_ERROR,
            Some(_) if stream && !in_place && realm >= 0 => OUTCOME_STREAMED,
            Some(_) => OUTCOME_BUFFERED,
        }
    }
}

// What answering a fetch event's request does (`fetchHandled`), as bits: the answer goes to the client — the first only:
// whatever came of it after, the request is answered — and its `handled` promise settles now.
const ANSWER: u32 = 1;
const SETTLE: u32 = 2;

// The exception an op throws, an InvalidStateError of `message`.
fn invalid_state(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    if let Some(message) = v8::String::new(scope, message) {
        crate::clone::throw_dom_exception(scope, message, "InvalidStateError");
    }
}

// __dom.extWaitUntil(state, isTrusted, dispatching) — `waitUntil(f)`'s checks (§4.5.2): an untrusted event refuses it, as
// does one not active — its dispatch flag unset (`dispatching`) and nothing pending — each an InvalidStateError; else the
// promise added to its lifetime promises.
fn wait_until_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return };
    if !args.get(1).is_true() {
        return invalid_state(scope, "Failed to execute 'waitUntil' on 'ExtendableEvent': The event handler is untrusted.");
    }
    if !args.get(2).is_true() && l.borrow().pending == 0 {
        return invalid_state(scope, "Failed to execute 'waitUntil' on 'ExtendableEvent': The event handler is already finished.");
    }
    l.borrow_mut().add();
}

// __dom.extSettled(state, fulfilled) -> one of its lifetime promises settled, a microtask after (`settled`): -1 where the
// platform waits on, or waits for none; else whether every one fulfilled (1) or not (0), the wait over.
fn settled_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return rv.set_int32(-1) };
    let over = l.borrow_mut().settled(args.get(1).is_true());
    rv.set_int32(over.map_or(-1, i32::from));
}

// __dom.extAwait(state) -> the platform's wait for its lifetime promises, its dispatch over (`wait`): whether every one
// fulfilled (1) or not (0) where none is pending, else -1 — the last to settle ends it (`extSettled`).
fn await_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return rv.set_int32(1) };
    let over = l.borrow_mut().wait();
    rv.set_int32(over.map_or(-1, i32::from));
}

// __dom.fetchRespondWith(state, dispatching) — `respondWith(r)`'s steps (§4.7.2) as far as the event's state goes: its
// dispatch flag unset, or `respondWith` entered already, an InvalidStateError; else the promise one of its lifetime
// promises, and `respondWith` entered. (Its propagation flags are the event's: the bindings set them.)
fn respond_with_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return };
    if !args.get(1).is_true() {
        return invalid_state(scope, "respondWith called outside the fetch event dispatch");
    }
    if l.borrow().respond_with_entered {
        return invalid_state(scope, "respondWith called twice");
    }
    let mut l = l.borrow_mut();
    l.add();
    l.respond_with_entered = true;
}

// __dom.fetchDispatched(state, canceled) -> what the fetch event comes to as its dispatch is over (`dispatched`).
fn dispatched_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return rv.set_uint32(OUTCOME_NETWORK) };
    rv.set_uint32(l.borrow().dispatched(args.get(1).is_true()));
}

// __dom.fetchFulfilled(responseType, stream, inPlace, realm) -> what the fetch event comes to as `respondWith`'s
// promise fulfilled (`fulfilled`), `responseType` undefined for what is no Response.
fn fulfilled_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let kind = (!args.get(0).is_undefined()).then(|| args.get(0).to_rust_string_lossy(scope));
    let realm = args.get(3).int32_value(scope).unwrap_or(0);
    rv.set_uint32(Lifetime::fulfilled(kind.as_deref(), args.get(1).is_true(), args.get(2).is_true(), realm));
}

// __dom.fetchHandled(state, ok, answer) -> the fetch event handled `ok` or not — a response, the network's to answer, or a
// network error (Handle Fetch: `handled` resolved, or rejected with a "NetworkError" DOMException) — and, `answer`, its
// request answered: what that does (ANSWER | SETTLE). A streamed response is handled as its head goes; a buffered one
// whose body is a stream as its head is too, its answer after (Chrome and Firefox: a navigation's stream that errors or
// never closes).
fn handled_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return rv.set_uint32(0) };
    let mut l = l.borrow_mut();
    let settle = l.settle_handled(args.get(1).is_true());
    let answer = args.get(2).is_true() && !std::mem::replace(&mut l.answered, true);
    rv.set_uint32(u32::from(answer) * ANSWER | u32::from(settle) * SETTLE);
}

// __dom.fetchHandledState(state) -> its `handled` promise's outcome: -1 pending, 1 fulfilled, 0 rejected.
fn handled_state_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(l) = lifetime(scope, args.get(0)) else { return rv.set_int32(-1) };
    rv.set_int32(l.borrow().handled.map_or(-1, i32::from));
}

#[cfg(test)]
mod tests {
    use super::*;

    // The platform's wait is over when the last pending promise settles — those added while others were pending too — and
    // it is a rejection where any one rejected, whichever settled last; over at once where none is pending.
    #[test]
    fn the_wait_for_lifetime_promises_ends_with_the_last_pending() {
        let mut l = Lifetime::default();
        assert_eq!(l.wait(), Some(true));
        l.add();
        l.add();
        assert_eq!(l.wait(), None);
        assert_eq!(l.settled(false), None);
        l.add();
        assert_eq!(l.settled(true), None);
        assert_eq!(l.settled(true), Some(false));
        assert_eq!(l.settled(true), None);
    }

    // A fetch event: waits where `respondWith` was entered; its fulfilment with no Response a network error; a stream goes
    // frame by frame to a realm waiting on its event loop alone; `handled` settled once, the first outcome kept.
    #[test]
    fn a_fetch_event_comes_to_its_outcome_once() {
        let mut l = Lifetime::default();
        assert_eq!(l.dispatched(false), OUTCOME_NETWORK);
        assert_eq!(l.dispatched(true), OUTCOME_NETWORK_ERROR);
        l.respond_with_entered = true;
        assert_eq!(l.dispatched(true), OUTCOME_WAIT);
        assert_eq!(Lifetime::fulfilled(Some("basic"), true, false, 3), OUTCOME_STREAMED);
        assert_eq!(Lifetime::fulfilled(Some("basic"), true, true, 3), OUTCOME_BUFFERED);
        assert_eq!(Lifetime::fulfilled(Some("basic"), true, false, -1), OUTCOME_BUFFERED);
        assert_eq!(Lifetime::fulfilled(Some("error"), false, false, 3), OUTCOME_NETWORK_ERROR);
        assert_eq!(Lifetime::fulfilled(None, false, false, 3), OUTCOME_NETWORK_ERROR);
        assert!(l.settle_handled(true));
        assert!(!l.settle_handled(false));
        assert_eq!(l.handled, Some(true));
    }
}
