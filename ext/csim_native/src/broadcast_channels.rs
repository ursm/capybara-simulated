// BroadcastChannels (HTML §9.5): every channel of the isolate, every realm's — its realm, its name, the storage key it
// is scoped to (realm_location.rs `storage_key_text`: its realm's top-level site and its origin's KEY, a tuple origin's
// serialization, an opaque one's token), whether it is closed — in the order the
// channels were made, which is the order a post reaches them in ("sorted by creation"). The isolate's (its `Dom`): a
// post in a frame reaches the page's channels as its own, and an inbound one, another window's or a worker's, reaches
// every realm's.
//
// And a post's way to them (HTML "postMessage" steps 6-10): each destination of the isolate — a channel of the poster's
// name and storage key but itself, open — a task queued on its realm's event loop as the post is made (`post_op`), in
// creation order: the agent's event loop runs those of all its realms in the order they were queued (timers.rs
// `EventLoop::seq`), a handler's re-post after them. Beyond the isolate, the session's other windows, each of which
// takes it as its event loop next runs (window_mail.rs, `receive`); the host relays it to the window's workers, isolates
// on threads of their own.
//
// A channel's object is held weakly: one nothing holds receives nothing, and is let go of as a collection takes it. What
// stays with the bindings (broadcast-channel.js) is what is a call or a value — the serialized message, the task each
// delivery is, the event.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use crate::dom::{dom, realm_id, register};

struct Channel {
    realm: i32,
    name: String,
    key: String,
    closed: bool,
    object: v8::Weak<v8::Value>,
}

// The number the last channel made was given — one count across the process, so a channel's number also tells whether
// it was there as a post of another window's was made (`made_so_far`, window_mail.rs `Post::made`).
static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) fn made_so_far() -> u64 {
    LAST.load(std::sync::atomic::Ordering::Acquire)
}

#[derive(Default)]
pub(crate) struct BroadcastChannels {
    // (…in creation order, which its numbers are)
    of: BTreeMap<u64, Channel>,
    // The channels of each name and storage key, in creation order: what a post looks up.
    by_key: HashMap<(String, String), Vec<u64>>,
    // The channels collected since they were last let go of, by their numbers: each weak handle's finalizer's, so a post
    // looks up none a collection took (`sweep`).
    collected: Rc<RefCell<Vec<u64>>>,
}

impl BroadcastChannels {
    // The channels a post to `name` of storage key `key` reaches, in creation order: every open one but the poster
    // (`except`, its number, whichever realm's method posted — 0 for a post from beyond the isolate), each its realm
    // and its number — those made by the time it was posted (`made`, the last channel's number then: a post reaches the
    // channels there are as it is made, and another window's is taken here only later).
    fn targets(&self, name: &str, key: &str, except: u64, made: u64) -> Vec<(i32, u64)> {
        let Some(ids) = self.by_key.get(&(name.to_owned(), key.to_owned())) else { return Vec::new() };
        ids.iter()
            .filter_map(|id| Some((*id, self.of.get(id)?)))
            .filter(|(id, c)| !c.closed && !c.object.is_empty() && *id != except && *id <= made)
            .map(|(id, c)| (c.realm, id))
            .collect()
    }
    // Keep the channels `keep` says, the others let go of.
    fn retain(&mut self, keep: impl Fn(&Channel) -> bool) {
        self.of.retain(|_, c| keep(c));
        let of = &self.of;
        self.by_key.retain(|_, ids| {
            ids.retain(|id| of.contains_key(id));
            !ids.is_empty()
        });
    }
    // The channels collected since the last sweep let go of — a post's, a channel made — so what a post looks up is the
    // channels that live: HTML lets a BroadcastChannel with no listener be collected (broadcast-channel.js holds it
    // while it has one), and a page that makes one per action and drops it pays nothing for those after.
    fn sweep(&mut self) {
        let collected = std::mem::take(&mut *self.collected.borrow_mut());
        if collected.is_empty() {
            return;
        }
        for id in &collected {
            self.of.remove(id);
        }
        let of = &self.of;
        self.by_key.retain(|_, ids| {
            ids.retain(|id| of.contains_key(id));
            !ids.is_empty()
        });
    }
    // A realm's channels, gone with it — its page left, the session reset, its frame removed: a page that reuses its
    // realm (the main one's) never reaches a channel of the one before.
    pub(crate) fn drop_realm(&mut self, cid: i32) {
        self.retain(|c| c.realm != cid);
    }
    // The isolate's slots go after V8 has disposed it, and a weak handle's drop resets its node, freed memory by then:
    // let go of whole (as the Dom's other weak handles are).
    pub(crate) fn leak_weak_handles(&mut self) {
        std::mem::forget(std::mem::take(&mut self.of));
        self.by_key.clear();
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "bcNew", new_op, context_id);
    register(scope, ns, "bcClose", close_op, context_id);
    register(scope, ns, "bcPost", post_op, context_id);
    register(scope, ns, "bcReceive", receive_op, context_id);
    register(scope, ns, "bcChannel", channel_op, context_id);
    register(scope, ns, "bcState", state_op, context_id);
}

// A delivery of `message` to each channel of `targets`, a task of its realm's event loop (broadcast-channel.js
// `bcTask`) — `crossed` one from beyond the isolate, another agent's, run at the time it was sent at; the isolate's own
// realms are one agent's, on one clock.
fn queue(scope: &mut v8::PinScope<'_, '_>, targets: Vec<(i32, u64)>, message: v8::Local<'_, v8::Value>, origin: &str, crossed: bool) {
    if targets.is_empty() {
        return;
    }
    let Some(origin) = v8::String::new(scope, origin) else { return };
    for (realm, id) in targets {
        // (…none for a channel not eligible for messaging: its document no longer fully active — a removed frame's)
        if !dom(scope).arena.navigables.fully_active(realm) {
            continue;
        }
        let args = [
            v8::Integer::new(scope, realm).into(),
            v8::Number::new(scope, id as f64).into(),
            message,
            origin.into(),
            v8::Boolean::new(scope, crossed).into(),
        ];
        crate::dom::call_host_step(scope, "bcTask", &args);
    }
}

// __dom.bcPost(id, message, origin) -> the poster's storage key where the post is the host's to relay to the window's
// workers, null for a channel that posts to no one (closed, gone with its realm, or its document not fully active): `message` — as it was serialized —
// queued for every other open channel of the poster's name and storage key in this isolate, in creation order, as
// `origin`'s (the posting document's, serialized), and put in the mailbox of each of the session's other windows, where
// the key is one another window's isolate may share (`reaches_other_windows`).
fn post_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let id = id_arg(scope, args.get(0));
    let d = dom(scope);
    d.broadcast_channels.sweep();
    let channel = d.broadcast_channels.of.get(&id).filter(|c| !c.closed);
    // (…nor one not eligible for messaging: a channel made in a frame removed since, or before)
    let Some((realm, name, key)) = channel.filter(|c| d.arena.navigables.fully_active(c.realm)).map(|c| (c.realm, c.name.clone(), c.key.clone())) else { return };
    let targets = d.broadcast_channels.targets(&name, &key, id, u64::MAX);
    let origin = args.get(2).to_rust_string_lossy(scope);
    queue(scope, targets, args.get(1), &origin, false);
    let others = dom(scope).arena.mail.as_ref().filter(|_| reaches_other_windows(&key)).map(|mail| mail.others()).unwrap_or_default();
    if !others.is_empty() {
        let data = args.get(1).to_rust_string_lossy(scope);
        let sent = crate::agent_clock::step_date(dom(scope), realm).0;
        let made = made_so_far();
        for other in others {
            other.post(crate::window_mail::Post { name: name.clone(), data: data.clone(), key: key.clone(), sent, made, relay: true });
        }
    }
    if let Some(key) = v8::String::new(scope, &key) {
        rv.set(key.into());
    }
}

// A post from beyond the isolate — another window's, a worker's, or, in a worker, its window's — of the storage key
// `key`, queued for the channels of its name and that key here that there were as it was made (`made`), in creation
// order: its origin the one the key serializes.
pub(crate) fn receive(scope: &mut v8::PinScope<'_, '_>, name: &str, data: &str, key: &str, made: u64) {
    let channels = &mut dom(scope).broadcast_channels;
    channels.sweep();
    let targets = channels.targets(name, key, 0, made);
    let Some(message) = v8::String::new(scope, data) else { return };
    queue(scope, targets, message.into(), crate::realm_location::key_origin(key), true);
}
// __dom.bcReceive(name, data, key): `receive` — a worker's, which the host hands each post of its window's as it takes
// it: the channels it has then.
fn receive_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let [name, data, key] = [0, 1, 2].map(|i| args.get(i).to_rust_string_lossy(scope));
    receive(scope, &name, &data, &key, u64::MAX);
}

fn id_arg(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> u64 {
    v.number_value(scope).map_or(0, |n| n as u64)
}

// __dom.bcNew(channel, name) -> the number of `channel`, a new open one of the calling realm's, of that name and the
// realm's storage key.
fn new_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = realm_id(scope, &args);
    let name = args.get(1).to_rust_string_lossy(scope);
    let key = crate::realm_location::storage_key_text(&mut dom(scope).arena, realm);
    let channels = &mut dom(scope).broadcast_channels;
    channels.sweep();
    let id = LAST.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    let collected = Rc::clone(&channels.collected);
    let object = v8::Weak::with_finalizer(scope, args.get(0), Box::new(move |_| collected.borrow_mut().push(id)));
    let channels = &mut dom(scope).broadcast_channels;
    channels.by_key.entry((name.clone(), key.clone())).or_default().push(id);
    channels.of.insert(id, Channel { realm, name, key, closed: false, object });
    rv.set_double(id as f64);
}
// __dom.bcClose(id): the channel closed — it receives nothing, a delivery queued for it before included.
fn close_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, args.get(0));
    if let Some(c) = dom(scope).broadcast_channels.of.get_mut(&id) {
        c.closed = true;
    }
}
// __dom.bcState(id) -> 1 for an open channel, 2 for a closed one, 0 for one its realm took with it (a detached frame's,
// whose posts reach no one and throw nothing).
fn state_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, args.get(0));
    rv.set_int32(dom(scope).broadcast_channels.of.get(&id).map_or(0, |c| if c.closed { 2 } else { 1 }));
}
// __dom.bcChannel(id) -> the channel a delivery is for, or null where it is closed or gone since the post.
fn channel_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, args.get(0));
    let channels = std::mem::take(&mut dom(scope).broadcast_channels);
    let object = channels.of.get(&id).filter(|c| !c.closed).and_then(|c| c.object.to_local(scope));
    dom(scope).broadcast_channels = channels;
    match object {
        Some(o) => rv.set(o),
        None => rv.set_null(),
    }
}

// Whether a post scoped to storage key `key` (realm_location.rs `storage_key_text`) reaches the channels of the
// session's other windows: none where its origin or its top-level site is opaque — an opaque origin is its own agent
// cluster's, which no other window's isolate holds, and its key a token minted per realm, unique only within its
// isolate: two unrelated opaque origins of two windows may mint the same one, and a BroadcastChannel never bridges
// distinct opaque origins. (A same-isolate opaque peer is reached in the isolate's own queue; a blob worker of an
// inherited one by its inbox.)
pub(crate) fn reaches_other_windows(key: &str) -> bool {
    !key.split(' ').any(crate::realm_location::is_opaque_origin_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opaque_origin_or_site_reaches_no_other_window() {
        assert!(reaches_other_windows("http://a.test http://a.test"));
        assert!(!reaches_other_windows("http://a.test opaque:7"));
        assert!(!reaches_other_windows("opaque:3 http://a.test"));
    }
}
