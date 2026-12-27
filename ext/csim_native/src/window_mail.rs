// What crosses between the windows of a session: a BroadcastChannel post, which reaches the channels of its name and
// storage key in every window (HTML §9.5), and a localStorage change, which fires a `storage` event at the documents of
// its area in every window (HTML §12.2.1 "broadcast"). Each window whose isolate is its own — the session's primary one,
// a window opened without its opener, the driver's — has a mailbox here, by its session: what another window's isolate
// did is put in it from that isolate's thread, and taken by its own as its event loop next runs (`mailTake`, which the
// host asks for where `pending?`), each a task queued then on the event loop of the realm it is for
// (broadcast_channels.rs `receive`, storage_areas.rs `fire`) — and a post handed on to the host for that window's
// workers, the session's service workers among them, which the window that hosts them takes it for. A window of an isolate another window's page hosts
// (`window.open`'s) shares its host's mailbox, as it shares its event loop: what is posted there reaches it at once.
//
// The host makes a window's mailbox with it and tells its isolate of it as each document boots (`setHostWindow`); it relays
// nothing itself but a worker's post (`#broadcast`), whose isolate is a thread of its own.

use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

// A BroadcastChannel post from beyond the isolate: its channel's name, the message as it was serialized (workers.js
// `encodeMessage`), the poster's storage key (realm_location.rs `storage_key_text`), and what the poster's `Date` read
// as it was posted, on its agent's scale — 0 for a post of this window's own worker, whose clock is the window's — and
// the number of the last channel made by then (broadcast_channels.rs `made_so_far`): a channel made since is none it
// reaches. And whether this window's workers are still to be told of it (`relay`): another window's post, which the
// host of that window relayed to its own workers alone.
pub(crate) struct Post {
    pub(crate) name: String,
    pub(crate) data: String,
    pub(crate) key: String,
    pub(crate) sent: f64,
    pub(crate) made: u64,
    pub(crate) relay: bool,
}

// A change to a storage area: the area (its shed and its storage key: storage_areas.rs), the key changed (none for a
// `clear()`), its old and new values, the URL of the document that changed it, and the number of the last document
// begun as it was made (document_state.rs `last_generation`): those of a window's documents that are no later are the
// ones there were.
#[derive(Clone)]
pub(crate) struct Change {
    pub(crate) area: (u64, String, String),
    pub(crate) key: Option<Vec<u16>>,
    pub(crate) old: Option<Vec<u16>>,
    pub(crate) new: Option<Vec<u16>>,
    pub(crate) url: String,
    pub(crate) made: u32,
}

#[derive(Default)]
pub(crate) struct Held {
    pub(crate) posts: Vec<Post>,
    pub(crate) changes: Vec<Change>,
}

// A window's mailbox: its session's partition (`session_partition_new`), the shed of the session's localStorage — the
// one every window of the session has — and what it holds, counted so a window with nothing to take is asked no lock.
pub(crate) struct Mail {
    id: u64,
    session: u64,
    pub(crate) local_storage: u64,
    held: Mutex<Held>,
    count: AtomicUsize,
}

#[derive(Default)]
struct Registry {
    next: u64,
    of: FxHashMap<u64, Weak<Mail>>,
}
static WINDOWS: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
fn windows() -> MutexGuard<'static, Registry> {
    WINDOWS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mail {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn put(&self, put: impl FnOnce(&mut Held)) {
        let mut held = self.held();
        put(&mut held);
        self.count.store(held.posts.len() + held.changes.len(), Ordering::Release);
    }
    pub(crate) fn post(&self, post: Post) {
        self.put(|held| held.posts.push(post));
    }
    pub(crate) fn change(&self, change: Change) {
        self.put(|held| held.changes.push(change));
    }
    // What it holds, taken: in the order each kind was put.
    pub(crate) fn take(&self) -> Held {
        if self.count.load(Ordering::Acquire) == 0 {
            return Held::default();
        }
        let mut held = self.held();
        self.count.store(0, Ordering::Release);
        std::mem::take(&mut *held)
    }
    // The mailboxes of the session's other windows.
    pub(crate) fn others(&self) -> Vec<Arc<Mail>> {
        windows().of.values().filter_map(Weak::upgrade).filter(|m| m.session == self.session && m.id != self.id).collect()
    }
}

// The mailbox of number `id`, for the isolate of its window to hold (`attach`).
fn of(id: u64) -> Option<Arc<Mail>> {
    windows().of.get(&id).and_then(Weak::upgrade)
}

// The shed of session `session`'s localStorage, as any of its windows names it — the one a worker's isolate, which has no
// mailbox, asks for (storage_manager.rs). None for a session of no window.
pub(crate) fn local_storage(session: u64) -> Option<u64> {
    windows().of.values().filter_map(Weak::upgrade).find(|m| m.session == session).map(|m| m.local_storage)
}

// The isolate's window's mailbox the one of number `id`, the host's `WindowMailbox#id` (navigables.rs `setHostWindow`).
pub(crate) fn attach(arena: &mut crate::dom::RealmArena, id: u64) {
    if arena.mail.as_ref().is_none_or(|m| m.id != id) {
        arena.mail = of(id);
    }
}

// __dom.mailTake(relays) -> `[taken, name, data, key, …]`: how many posts and changes the window's mailbox held, each
// now tasks of the realms it reaches — a post's deliveries in the order its channels were made, at the time it was sent
// at on this window's clock; a change's `storage` events at the documents of its area there were as it was made — and,
// where the host has workers to relay to (`relays`), each post of another window's they are still to be told of
// (`Post::relay`), as its name, its message on this window's clock, and its storage key.
fn mail_take_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(mail) = crate::dom::dom(scope).arena.mail.clone() else { return };
    let held = mail.take();
    let relays = args.get(0).is_true();
    let mut items: Vec<v8::Local<'_, v8::Value>> = vec![v8::Integer::new_from_unsigned(scope, (held.posts.len() + held.changes.len()) as u32).into()];
    if !held.posts.is_empty() {
        let cid = crate::dom::realm_id(scope);
        let here = crate::agent_clock::step_date(crate::dom::dom(scope), cid).0;
        for post in &held.posts {
            let data = restamped(&post.data, post.sent, here);
            crate::broadcast_channels::receive(scope, &post.name, &data, &post.key, post.made);
            if relays && post.relay {
                items.extend([&post.name, &*data, &post.key].map(|text| -> v8::Local<'_, v8::Value> { v8::String::new(scope, text).map_or_else(|| v8::null(scope).into(), Into::into) }));
            }
        }
    }
    for change in &held.changes {
        crate::storage_areas::fire(scope, change, None);
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// A message's wire with the time it was sent at (workers.js `encodeMessage`'s `a`, the last of it) moved from its
// sender's `Date` to this window's: each window's `Date` runs on a virtual clock of its own, which may stand far from
// another's (one that ran a 30 s timer chain is 29 s on), so a time crosses from one window to another by the distance
// between the two — `sent` what the sender's read as it posted, `here` what this one's reads as it takes it. Carried as
// it was, it held this window's clock at the other's time, and pushed its timers out by the whole distance. (As it was
// where either is not given, or it carries no time.)
fn restamped(data: &str, sent: f64, here: f64) -> std::borrow::Cow<'_, str> {
    let unmoved = std::borrow::Cow::Borrowed(data);
    if !(sent > 0.0 && here > 0.0) {
        return unmoved;
    }
    let Some(from) = data.rfind("\"a\":").map(|i| i + 4) else { return unmoved };
    let to = data[from..].find(|c: char| !"-+.0123456789eE".contains(c)).map_or(data.len(), |n| from + n);
    match data[from..to].parse::<f64>() {
        Ok(at) if at > 0.0 && here != sent => format!("{}{}{}", &data[..from], at + here - sent, &data[to..]).into(),
        _ => unmoved,
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "mailTake", mail_take_op);
}

// ── For the host ─────────────────────────────────────────────────────────────────────────────────────────────────────
#[magnus::wrap(class = "Capybara::Simulated::Native::WindowMailbox", free_immediately)]
pub(crate) struct WindowMailbox(Arc<Mail>);
impl WindowMailbox {
    // .new(session, local_storage)
    fn new(session: u64, local_storage: u64) -> Self {
        let mut reg = windows();
        reg.next += 1;
        let mail = Arc::new(Mail { id: reg.next, session, local_storage, held: Default::default(), count: Default::default() });
        // (…the mailboxes of windows gone since let go of, as one is made)
        reg.of.retain(|_, m| m.strong_count() > 0);
        reg.of.insert(mail.id, Arc::downgrade(&mail));
        WindowMailbox(mail)
    }
    // #id — what its window's isolate is told (`setHostWindow`).
    fn id(&self) -> u64 {
        self.0.id
    }
    // #pending? — something to take, read with no lock: a background window is asked it as each step of the active one
    // decides whether to step it.
    fn is_pending(&self) -> bool {
        self.0.count.load(Ordering::Acquire) > 0
    }
    // #clear — nothing held: its documents, which it was all for, gone (a reset's).
    fn clear(&self) {
        drop(self.0.take());
    }
    // #close — the window closed: no window's post or change reaches it any more.
    fn close(&self) {
        windows().of.remove(&self.0.id);
        self.clear();
    }
    // #broadcast(name, data, key, sent): a post of a worker of this window's — an isolate of its own, whose posts the host
    // relays — for the channels of this window's isolate and, where its storage key is one another window may share
    // (broadcast_channels.rs `reaches_other_windows`), of the session's other windows and their workers: `sent` what
    // this window's `Date` read as it was relayed, the clock its workers follow.
    fn broadcast(&self, name: String, data: String, key: String, sent: f64) {
        let made = crate::broadcast_channels::made_so_far();
        if crate::broadcast_channels::reaches_other_windows(&key) {
            for other in self.0.others() {
                other.post(Post { name: name.clone(), data: data.clone(), key: key.clone(), sent, made, relay: true });
            }
        }
        self.0.post(Post { name, data, key, sent: 0.0, made, relay: false });
    }
}

// Native.message_restamped(data, sent, here) -> `restamped`: what the host carries from one window to another itself — a
// service worker's client's message, a port's across isolates.
fn restamped_for_ruby(data: String, sent: f64, here: f64) -> String {
    restamped(&data, sent, here).into_owned()
}

pub(crate) fn define(native: magnus::RModule, ruby: &magnus::Ruby) -> Result<(), magnus::Error> {
    use magnus::{function, method, Module, Object};
    native.define_module_function("message_restamped", function!(restamped_for_ruby, 3))?;
    let class = native.define_class("WindowMailbox", ruby.class_object())?;
    class.define_singleton_method("new", function!(WindowMailbox::new, 2))?;
    class.define_method("id", method!(WindowMailbox::id, 0))?;
    class.define_method("pending?", method!(WindowMailbox::is_pending, 0))?;
    class.define_method("clear", method!(WindowMailbox::clear, 0))?;
    class.define_method("close", method!(WindowMailbox::close, 0))?;
    class.define_method("broadcast", method!(WindowMailbox::broadcast, 4))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(name: &str) -> Post {
        Post { name: name.into(), data: String::new(), key: "http://a.test http://a.test".into(), sent: 0.0, made: 0, relay: false }
    }

    #[test]
    fn a_mailbox_hands_what_it_holds_over_once() {
        let mail = WindowMailbox::new(u64::MAX - 1, 1);
        assert!(!mail.is_pending());
        mail.0.post(post("a"));
        assert!(mail.is_pending());
        assert_eq!(mail.0.take().posts.len(), 1);
        assert!(!mail.is_pending() && mail.0.take().posts.is_empty());
    }

    #[test]
    fn the_others_are_the_open_windows_of_its_session() {
        let (a, b, elsewhere) = (WindowMailbox::new(u64::MAX - 2, 1), WindowMailbox::new(u64::MAX - 2, 1), WindowMailbox::new(u64::MAX - 3, 1));
        assert!(elsewhere.0.others().is_empty());
        assert_eq!(a.0.others().iter().map(|m| m.id).collect::<Vec<_>>(), [b.id()]);
        b.close();
        assert!(a.0.others().is_empty());
    }

    #[test]
    fn a_session_s_local_storage_is_what_its_windows_name() {
        let window = WindowMailbox::new(u64::MAX - 5, 7);
        assert_eq!(local_storage(u64::MAX - 5), Some(7));
        window.close();
        assert_eq!(local_storage(u64::MAX - 5), None);
    }

    #[test]
    fn a_worker_s_post_reaches_its_window_and_the_others_a_key_may_be_shared_with() {
        let (a, b) = (WindowMailbox::new(u64::MAX - 4, 1), WindowMailbox::new(u64::MAX - 4, 1));
        a.broadcast("n".into(), "d".into(), "http://a.test http://a.test".into(), 5.0);
        a.broadcast("n".into(), "d".into(), "http://a.test opaque:3".into(), 5.0);
        assert_eq!(a.0.take().posts.iter().map(|p| p.sent).collect::<Vec<_>>(), [0.0, 0.0]);
        assert_eq!(b.0.take().posts.iter().map(|p| (p.sent, p.relay)).collect::<Vec<_>>(), [(5.0, true)]);
    }

    #[test]
    fn a_wire_s_time_moves_by_the_distance_between_the_clocks() {
        assert_eq!(restamped(r#"{"k":"b64","a":1000.5}"#, 900.0, 400.0), r#"{"k":"b64","a":500.5}"#);
        assert_eq!(restamped(r#"{"k":"b64","a":1000.5}"#, 0.0, 400.0), r#"{"k":"b64","a":1000.5}"#);
        assert_eq!(restamped(r#"{"k":"b64","a":0}"#, 900.0, 400.0), r#"{"k":"b64","a":0}"#);
        assert_eq!(restamped(r#"{"k":"b64"}"#, 900.0, 400.0), r#"{"k":"b64"}"#);
    }
}
