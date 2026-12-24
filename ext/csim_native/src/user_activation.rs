// User activation (HTML §6.4.3): each Window's last activation timestamp, which an activation-triggering input event
// sets — on its window, its ancestors' and its same-origin descendants' ("activation notification") — and from which
// its window is stickily activated (one was ever set), transiently activated (one was set less than the transient
// activation duration ago) and has it consumed (every window of its top-level traversable's tree set to negative
// infinity). The timestamps are on the event loop's clock (timers.rs `EventLoop`), every window's of the agent; the input events, and what an activation-gated API does,
// are the bindings'.

use crate::dom::{realm, realm_id, RealmArena};

// The transient activation duration: Chrome's and Firefox's five seconds.
const TRANSIENT_DURATION: f64 = 5000.0;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "activationNotify", activation_notify);
    crate::dom::register(scope, ns, "userInputNotify", user_input_notify);
    crate::dom::register(scope, ns, "userActivation", user_activation);
    crate::dom::register(scope, ns, "consumeActivation", consume_activation);
    crate::dom::register(scope, ns, "sourceActivation", source_activation);
    crate::dom::register(scope, ns, "showPickerRefusal", show_picker_refusal);
}

impl RealmArena {
    // HTML "activation notification steps" for realm `realm`'s document: its window, its ancestor navigables' windows
    // and those of its descendant navigables whose documents are of its origin, each activated now on its clock, given
    // history-action activation, and its close watcher manager notified — the initial about:blank window of a frame no script
    // has looked into, whose realm is not made yet, among them (frame_navigation.rs `note_unbuilt_activation`): it is of
    // its container's document's origin, unless a sandbox makes it opaque.
    pub(crate) fn activation_notify(&mut self, realm: i32) {
        let mut windows = vec![realm];
        windows.extend(self.ancestor_realms(realm));
        let descendants = self.descendant_realms(realm);
        let same: Vec<i32> = if descendants.is_empty() {
            descendants
        } else {
            let origin = self.origin_key_of(realm);
            descendants.into_iter().filter(|&d| self.origin_key_of(d) == origin).collect()
        };
        let parents: Vec<i32> = std::iter::once(realm).chain(same.iter().copied()).collect();
        let now = self.event_loop.now();
        for container in self.unbuilt_frames(&parents) {
            if !self.sandboxes_origin(container) {
                self.note_unbuilt_activation(container, now);
            }
        }
        windows.extend(same);
        for window in windows {
            self.note_activated_site(window);
            if let Some(state) = self.realm_state_mut(window) {
                state.last_activation = Some(now);
                state.history_action = true;
                state.close_watchers.notify_user_activation();
            }
        }
    }
    // …and what the initial about:blank window of a frame takes as its realm `realm` is made, of what it had while its
    // realm was not: the activation notifications, its last activation `at`.
    pub(crate) fn inherit_activation(&mut self, realm: i32, at: f64, count: u32) {
        let initial = self.realm_state(realm).is_some_and(|s| s.location.href() == "about:blank");
        if let Some(state) = self.realm_state_mut(realm).filter(|_| initial) {
            state.last_activation = Some(at);
            if count > 0 {
                state.history_action = true;
                state.close_watchers.notify_user_activation();
            }
        }
    }
    // …and its time origin, the time its document was made at `created` — the realm made only as a script first used the
    // frame's window (a frame of the page's 1 s old read 1 ms of `performance.now()`, Chrome 1,002).
    pub(crate) fn backdate_initial_origin(&mut self, realm: i32, created: f64) {
        let initial = self.realm_state(realm).is_some_and(|s| s.location.href() == "about:blank");
        if let Some(origin) = self.realm_state_mut(realm).filter(|_| initial).and_then(|s| s.time_origin.as_mut()) {
            origin.backdate(created);
        }
    }
    fn origin_key_of(&mut self, realm: i32) -> Option<String> {
        self.realm_state_mut(realm).map(|s| s.location.origin_key(realm))
    }
    // Whether the frame `container`'s `sandbox` attribute makes its document's origin opaque (sandbox.rs).
    fn sandboxes_origin(&self, container: crate::dom::NodeId) -> bool {
        crate::sandbox::opaque_origin(None, self.sandbox_attribute(container))
    }
    // Whether realm `realm`'s window has transient activation: its last activation timestamp at or before now, less
    // than the transient activation duration ago.
    pub(crate) fn transiently_activated(&self, realm: i32) -> bool {
        let now = self.event_loop.now();
        self.realm_state(realm).is_some_and(|s| matches!(s.last_activation, Some(t) if now >= t && now < t + TRANSIENT_DURATION))
    }
    // Whether realm `realm`'s window has sticky activation: it was ever activated (a consumed activation sticks).
    pub(crate) fn sticky_activated(&self, realm: i32) -> bool {
        self.realm_state(realm).is_some_and(|s| s.last_activation.is_some())
    }
    // …or a document of its site before it in its navigable was (navigables.rs `Child::activated_site`).
    pub(crate) fn ever_activated(&self, realm: i32) -> bool {
        self.sticky_activated(realm) || self.in_activated_site(realm)
    }
    // HTML "consume user activation" of realm `realm`'s window: every window of its top-level traversable's inclusive
    // descendant navigables that was ever activated, consumed (negative infinity) — what its having transient activation
    // was, too.
    pub(crate) fn consume_activation(&mut self, realm: i32) -> bool {
        let had = self.transiently_activated(realm);
        let top = std::iter::once(realm).chain(self.ancestor_realms(realm)).last().unwrap_or(realm);
        let mut windows = vec![top];
        windows.extend(self.descendant_realms(top));
        // (…the initial about:blank window of a frame whose realm is not made yet among them)
        for container in self.unbuilt_frames(&windows) {
            self.consume_unbuilt_activation(container);
        }
        for window in windows {
            if let Some(state) = self.realm_state_mut(window).filter(|s| s.last_activation.is_some()) {
                state.last_activation = Some(f64::NEG_INFINITY);
            }
        }
        had
    }
}

// HTML "activation triggering input event": a keydown but Escape's, a mousedown, a mouse's pointerdown, any other
// pointer's pointerup, a touchend.
fn activation_triggering(event_type: &str, key: &str, pointer_type: &str) -> bool {
    match event_type {
        "keydown" => key != "Escape",
        "mousedown" | "touchend" => true,
        "pointerdown" => pointer_type == "mouse",
        "pointerup" => pointer_type != "mouse",
        _ => false,
    }
}

// __dom.activationNotify() — the activation notification steps for the calling realm's document (the driver's own
// grant of it, `test_driver.bless`)…
fn activation_notify(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    realm(scope, cid).activation_notify(cid);
}
// …and __dom.userInputNotify(type, key, pointerType): those steps where an event of `type` (a keydown of `key`, a
// pointer event of `pointerType`) fired at a user's action is an activation triggering one, run before it is dispatched.
fn user_input_notify(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let [event_type, key, pointer_type] = [0, 1, 2].map(|i| args.get(i).to_rust_string_lossy(scope));
    if activation_triggering(&event_type, &key, &pointer_type) {
        activation_notify(scope, args, rv);
    }
}

// What `userActivation` asks of a window (navigator.js): whether it has sticky activation, or transient activation.
const STICKY: u32 = 0;
const TRANSIENT: u32 = 1;

// __dom.userActivation(kind) -> whether the calling realm's window has the activation `kind` names.
fn user_activation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let kind = args.get(0).uint32_value(scope).unwrap_or(u32::MAX);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let active = match kind {
        STICKY => arena.realm_state(cid).is_some_and(|s| s.last_activation.is_some()),
        TRANSIENT => arena.transiently_activated(cid),
        _ => false,
    };
    rv.set_bool(active);
}

// __dom.sourceActivation(realm) -> HTML's source snapshot params' "has transient activation" for a navigation the
// document of realm `realm` begins (the calling realm's where none is given): whether its window has transient
// activation now, which the navigation's request then carries (its user-activation, Fetch's `Sec-Fetch-User`).
fn source_activation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let source = args.get(0).int32_value(scope).filter(|&r| r >= 0).unwrap_or(cid);
    rv.set_bool(realm(scope, cid).transiently_activated(source));
}

// __dom.consumeActivation() -> whether the calling realm's window had transient activation, which is consumed
// (`RealmArena::consume_activation`).
fn consume_activation(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).consume_activation(cid));
}

// What `showPicker()` refuses with (HTML's showPicker steps), in their order: a control that is not mutable — disabled
// (an InvalidStateError), read-only — a document cross-origin with its top-level one (a SecurityError: a pure origin
// compare, `document.domain` relaxing nothing; a file or a colour input exempt), no transient activation (a
// NotAllowedError), and a select not being rendered (a NotSupportedError) — in contents `content-visibility: hidden`
// skips too, as WPT and Chrome have it; none consumes it.
const PICKER_DISABLED: u32 = 1;
const PICKER_READ_ONLY: u32 = 2;
const PICKER_CROSS_ORIGIN: u32 = 3;
const PICKER_NO_ACTIVATION: u32 = 4;
const PICKER_NOT_RENDERED: u32 = 5;
// __dom.showPickerRefusal(control) -> the refusal (`PICKER_*`) of a `showPicker()` of the control, or 0 — its window's
// activation consumed.
fn show_picker_refusal(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return rv.set_uint32(0) };
    let arena = realm(scope, cid);
    let Some(n) = arena.get(id) else { return rv.set_uint32(0) };
    let input = n.is_html_named("input");
    let exempt = input && matches!(n.input_type(), "file" | "color");
    if arena.is_actually_disabled(id) {
        return rv.set_uint32(PICKER_DISABLED);
    }
    if input && n.is_read_only() {
        return rv.set_uint32(PICKER_READ_ONLY);
    }
    let top = std::iter::once(cid).chain(arena.ancestor_realms(cid)).last().unwrap_or(cid);
    if !exempt && top != cid && arena.origin_key_of(top) != arena.origin_key_of(cid) {
        return rv.set_uint32(PICKER_CROSS_ORIGIN);
    }
    if !arena.transiently_activated(cid) {
        return rv.set_uint32(PICKER_NO_ACTIVATION);
    }
    if !input && crate::rendered::rendered_in(scope, cid, id, true, true) == Some(false) {
        return rv.set_uint32(PICKER_NOT_RENDERED);
    }
    realm(scope, cid).consume_activation(cid);
    rv.set_uint32(0);
}

#[cfg(test)]
mod tests {
    use super::activation_triggering;

    #[test]
    fn triggers_on_the_input_events_html_names() {
        assert!(activation_triggering("keydown", "a", ""));
        assert!(!activation_triggering("keydown", "Escape", ""));
        assert!(activation_triggering("mousedown", "", ""));
        assert!(activation_triggering("pointerdown", "", "mouse") && !activation_triggering("pointerdown", "", "touch"));
        assert!(activation_triggering("pointerup", "", "pen") && !activation_triggering("pointerup", "", "mouse"));
        assert!(activation_triggering("touchend", "", "") && !activation_triggering("click", "", "mouse"));
    }
}
