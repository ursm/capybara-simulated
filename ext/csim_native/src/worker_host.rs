// The host side of a window's workers — what the Browser that runs them on its threads (a window's dedicated and shared
// workers, the session's service workers on the session's host: browser.rb `sw_host`) owes and is owed across those
// threads, which its event loop reads to know whether to wait:
//
// - what is OWED it (`Owed`), each a count the worker threads and the host's thread move at once, with no lock — the
//   replies a worker sends under `ensure` (a BroadcastChannel post's `bcack`, a client's message's `swack`, a controlled
//   fetch's response or its stream's last frame), the plain messages posted to one that it may answer, and the workers
//   still running their first script or a message's handler;
// - the streamed responses still open, by the worker that streams each — so a worker that dies mid-body errors its
//   client's stream and lets go of what each held;
// - a race-network-and-fetch-handler route's network leg, fetched before the fetch event is dispatched, which wins where
//   the time its server took (its counted sleeps) is shorter than the handler's dispatch took (Service Workers "race-network-and-fetch-
//   handler": the first to answer), if its status is ok, and where the handler answers nothing whatever its status;
// - the replies a thread waits for in place, off the event loop — a controlled worker's main script's fetch, a
//   navigation's (`await_reply`), which the worker's thread hands over as it answers;
// - the client ids this window's realms adopted — each a navigation's reserved client's (Service Workers: the reserved
//   client becomes the document's), its realm by it and it by its realm.
//
// One per Browser, which owns it; a session of one window with no worker pays one atomic load per check.

use std::collections::HashMap;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

// What is owed the host, by kind — `owe` / `release` take one of these.
pub(crate) const BROADCAST: usize = 0;
pub(crate) const MESSAGE: usize = 1;
pub(crate) const FETCH: usize = 2;
pub(crate) const POSTED: usize = 3;
const BOOTING: usize = 4;
const BUSY: usize = 5;
const OWED_KINDS: usize = 6;
// The first id of the replies a thread waits for in place that are not a navigation's: far above any realm's own fetch
// ids, so one can never be taken for a page's fetch on the same worker. A navigation's are negative.
const DIRECT_BASE: i64 = 1_000_000_000;
// What a handler that did not answer — no `respondWith` — sends in place of a response.
const FALLTHROUGH: &str = r#"{"fallthrough":true}"#;

#[magnus::wrap(class = "Capybara::Simulated::Native::WorkerHost", free_immediately)]
pub(crate) struct WorkerHost {
    owed: [AtomicUsize; OWED_KINDS],
    // How many times what is owed was let go of all at once (`clear`, `reset`): a release counted before then lets go of
    // nothing — what it was owed for went with it (`release_from`). Its lock is held across a count and the epoch it is
    // read in, so an owe and a clear are each one step to the other.
    epoch: Mutex<u64>,
    state: Mutex<State>,
    answered: Condvar,
    // The agent record of each of its workers (worker_records.rs), and the change any of their waits is told of.
    pub(crate) records: Mutex<crate::worker_records::Records>,
    pub(crate) stirred: Condvar,
    // …and the controller changes its workers made, held for the window's next step (worker_delivery.rs).
    pub(crate) held_changes: Mutex<crate::worker_delivery::HeldChanges>,
    // …and what its workers post it, and the wake of a thread waiting for a post (worker_delivery.rs).
    pub(crate) outbox: Mutex<crate::worker_delivery::Outbox>,
    pub(crate) outbox_posted: Condvar,
    pub(crate) counts: crate::worker_delivery::Counts,
    // The space its window's environment ids are minted in: none for the session's first window, `w<n>-` for its n-th
    // (driver.rb `client_spaces`) — so two windows' realms of one number are two clients.
    space: String,
}

#[derive(Default)]
struct State {
    // worker handle → the `[realm, fetch id]` of each response it streams that is still open
    streams: FxHashMap<i64, FxHashSet<(i64, i64)>>,
    // `[realm, fetch id]` → its network leg
    raced: FxHashMap<(i64, i64), Leg>,
    // fetch id → the reply a thread waits for, none until it is handed over
    replies: FxHashMap<i64, Option<String>>,
    direct_seq: i64,
    navigation_seq: i64,
    // realm → the client id it adopted, and back
    clients: FxHashMap<i64, String>,
    realms: HashMap<String, i64>,
    // The shared workers it hosts, by handle, in the order they were made.
    shared: Vec<(i64, SharedWorker)>,
}

// What a SharedWorker constructor is judged by (HTML "SharedWorker constructor"): the constructor URL, name and storage key
// (its origin and top-level site) that find a worker, the type and credentials mode one found must have, and the realms
// connected to it, its owner set, which it is discarded with the last of.
#[derive(Clone, Debug, PartialEq)]
struct SharedWorkerKey {
    url: String,
    name: String,
    origin: String,
    site: String,
}

struct SharedWorker {
    key: SharedWorkerKey,
    worker_type: String,
    credentials: String,
    secure: bool,
    owners: Vec<i64>,
}

impl SharedWorker {
    // Whether a constructor of these options may connect to it.
    fn accepts(&self, worker_type: &str, credentials: &str) -> bool {
        self.worker_type == worker_type && self.credentials == credentials
    }
    fn connect(&mut self, realm: i64) {
        if !self.owners.contains(&realm) {
            self.owners.push(realm);
        }
    }
}

impl State {
    fn connect_shared(&mut self, handle: i64, worker_type: &str, credentials: &str, secure: bool, realm: i64) -> i64 {
        let Some((_, worker)) = self.shared.iter_mut().find(|(h, _)| *h == handle) else { return 0 };
        if !worker.accepts(worker_type, credentials) {
            return -1;
        }
        // (HTML "If workerIsSecureContext is not callerIsSecureContext": as a type or credentials mode of another's)
        if worker.secure != secure {
            return -2;
        }
        worker.connect(realm);
        handle
    }
    fn drop_owners(&mut self, handle: i64, gone: &[i64]) -> bool {
        let Some((_, worker)) = self.shared.iter_mut().find(|(h, _)| *h == handle) else { return false };
        worker.owners.retain(|o| !gone.contains(o));
        !worker.owners.is_empty()
    }
}

struct Leg {
    response: String,
    ok: bool,
    server_ms: f64,
    started: Instant,
}

// The reserved client ids a navigation mints are the process's, unique however many sessions and windows mint them.
static RESERVED_CLIENTS: AtomicU64 = AtomicU64::new(0);

impl WorkerHost {
    // WorkerHost.new(space) — the host of a window whose environment ids are minted in `space`.
    pub(crate) fn new(space: String) -> Self {
        let (records, stirred) = crate::worker_records::new_records();
        WorkerHost { owed: Default::default(), epoch: Mutex::new(0), state: Mutex::new(State { direct_seq: DIRECT_BASE, ..State::default() }), answered: Condvar::new(), records, stirred, held_changes: Mutex::default(), outbox: Mutex::default(), outbox_posted: Condvar::new(), counts: Default::default(), space }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ── What is owed ──
    // #owe(kind, n) -> `n` more of `kind` owed — and the epoch it was owed in, which `release_from` takes.
    pub(crate) fn owe(&self, kind: usize, n: usize) -> u64 {
        let epoch = self.epoch();
        if let Some(count) = self.owed.get(kind) {
            count.fetch_add(n, Ordering::AcqRel);
        }
        *epoch
    }
    fn epoch(&self) -> MutexGuard<'_, u64> {
        self.epoch.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // #release(kind, n) — `n` of `kind` answered: never below none, a reply that answers nothing counted (an `__error`
    // postback) letting go of nothing.
    pub(crate) fn release(&self, kind: usize, n: usize) {
        if let Some(count) = self.owed.get(kind) {
            // (…`fetch_update`, which every toolchain the gem builds on has: its newer name `try_update` is recent)
            #[allow(deprecated)]
            let _ = count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| Some(c.saturating_sub(n)));
        }
    }
    // #release_from(kind, n, epoch) — …owed in `epoch`: none where everything owed was let go of since, which would take
    // the release off what is owed after (a fetch in flight across a session's reset).
    fn release_from(&self, kind: usize, n: usize, epoch: u64) {
        let now = self.epoch();
        if *now == epoch {
            self.release(kind, n);
        }
    }
    fn owed_of(&self, kind: usize) -> usize {
        self.owed.get(kind).map_or(0, |c| c.load(Ordering::Acquire))
    }
    // #owed?(kinds) — whether any of `kinds` (a bit per kind) is owed.
    fn is_owed(&self, kinds: u32) -> bool {
        (0..OWED_KINDS).any(|k| kinds & (1 << k) != 0 && self.owed[k].load(Ordering::Acquire) > 0)
    }
    // #clear — no reply nor answer owed, no stream open: the host's last worker gone, what was owed by
    // it gone with it. (Not the workers still booting or busy, which their own threads let go of as they end.)
    fn clear(&self) {
        let mut epoch = self.epoch();
        *epoch += 1;
        for kind in [BROADCAST, MESSAGE, FETCH, POSTED] {
            self.owed[kind].store(0, Ordering::Release);
        }
        drop(epoch);
        self.lock().streams.clear();
    }
    // #reset — and no race leg, no reply awaited, no client adopted either: the session's reset. (Still not the
    // workers booting or busy: a thread the reset gave up joining lets go of its own as it ends, which a count zeroed
    // here would take off the next session's worker.)
    fn reset(&self) {
        self.clear();
        let mut state = self.lock();
        state.raced.clear();
        state.replies.clear();
        state.clients.clear();
        state.realms.clear();
        state.shared.clear();
        self.answered.notify_all();
    }

    // ── Shared workers ──
    // #shared_worker(handle, url, name, origin, site, type, credentials, secure, realm) { |handle| closing? } -> what a SharedWorker
    // constructor comes to: the handle of the worker of its constructor URL, name and storage key — the block saying of each
    // whether its global's closing flag is set, which HTML's search skips — `realm` one more of its owners; -1 for one of
    // another type or credentials mode and -2 for one whose secure context is not as the caller's, each of which fails the
    // constructor's worker; and, none found, `handle`, the one it is to
    // make, known by these from now on. (The block run with nothing locked: it is the host's, which may switch threads.)
    #[allow(clippy::too_many_arguments)]
    fn shared_worker(ruby: &magnus::Ruby, rb_self: &Self, handle: i64, url: String, name: String, origin: String, site: String, worker_type: String, credentials: String, secure: bool, realm: i64) -> Result<i64, magnus::Error> {
        let key = SharedWorkerKey { url, name, origin, site };
        let found: Vec<i64> = rb_self.lock().shared.iter().filter(|(_, w)| w.key == key).map(|(h, _)| *h).collect();
        for h in found {
            let closing: bool = ruby.yield_value(h)?;
            if !closing {
                return Ok(rb_self.lock().connect_shared(h, &worker_type, &credentials, secure, realm));
            }
        }
        rb_self.lock().shared.push((handle, SharedWorker { key, worker_type, credentials, secure, owners: vec![realm] }));
        Ok(handle)
    }
    // #shared_forget(handle) — it was reaped.
    fn shared_forget(&self, handle: i64) {
        self.lock().shared.retain(|(h, _)| *h != handle);
    }
    // #workers_doomed(realms, kept) -> the workers to terminate as realms go — those `realms` names (`kept` false), or every
    // realm but those (`kept` true): HTML's worker whose owner set is emptied — a dedicated worker's its creator, a shared
    // worker's every realm connected to it, its set let go of those gone. Only a service worker outlives its clients; a
    // nested worker's realm is none of a window's, its maker's going taking it (worker_records.rs `worker_drop`).
    fn workers_doomed(&self, realms: Vec<i64>, kept: bool) -> Vec<i64> {
        let gone = |realm: &i64| realms.contains(realm) != kept;
        let mut doomed = self.owner_facts();
        doomed.retain(|&(handle, kind, realm, nested)| match kind {
            "service" => false,
            "shared" => {
                let mut state = self.lock();
                let owners = state.shared.iter().find(|(h, _)| *h == handle).map_or_else(Vec::new, |(_, w)| w.owners.clone());
                !state.drop_owners(handle, &owners.into_iter().filter(gone).collect::<Vec<_>>())
            }
            _ => !nested && gone(&realm),
        });
        doomed.into_iter().map(|w| w.0).collect()
    }

    // ── Streamed responses ──
    // #stream_opened(handle, realm, fetch_id) — worker `handle` began streaming the response to that fetch.
    fn stream_opened(&self, handle: i64, realm: i64, fetch_id: i64) {
        self.lock().streams.entry(handle).or_default().insert((realm, fetch_id));
    }
    // #stream_closed(handle, realm, fetch_id) — …and sent its last frame.
    fn stream_closed(&self, handle: i64, realm: i64, fetch_id: i64) {
        if let Some(open) = self.lock().streams.get_mut(&handle) {
            open.remove(&(realm, fetch_id));
        }
    }
    // #stream_framed(kind, handle, realm, fetch_id) — …a frame of `kind` of it about to be delivered: its head opens the
    // stream, its last frame (`fr_close`, `fr_error`) closes it.
    fn stream_framed(&self, kind: magnus::Symbol, handle: i64, realm: i64, fetch_id: i64) -> Result<(), magnus::Error> {
        match kind.name()?.as_ref() {
            "fr_start" => self.stream_opened(handle, realm, fetch_id),
            "fr_close" | "fr_error" => self.stream_closed(handle, realm, fetch_id),
            _ => {}
        }
        Ok(())
    }
    // #streams_gone(handle) -> the `[realm, fetch id]` of each response worker `handle` was streaming, which it never
    // ends now — the fetch each held answered.
    fn streams_gone(&self, handle: i64) -> Vec<(i64, i64)> {
        let open: Vec<(i64, i64)> = self.lock().streams.remove(&handle).map(|open| open.into_iter().collect()).unwrap_or_default();
        self.release(FETCH, open.len());
        open
    }

    // ── Race legs ──
    // #race_leg(realm, fetch_id, response, ok, server_ms) — the network leg of that fetch, fetched as its event is
    // dispatched: its response (the respondWith wire), whether its status is an ok one, and the delay the server modeled.
    // (…none kept for a navigation no thread waits for any more: its race was decided as its wait ended, and a leg the
    // worker got to only after would linger until the page is made again — a client fetch's leg is always in first, the
    // worker fetching it before it dispatches the event its handler answers)
    fn race_leg(&self, realm: i64, fetch_id: i64, response: String, ok: bool, server_ms: f64) {
        let mut state = self.lock();
        if fetch_id < 0 && !state.replies.contains_key(&fetch_id) {
            return;
        }
        state.raced.insert((realm, fetch_id), Leg { response, ok, server_ms, started: Instant::now() });
    }
    // #race_winner(realm, fetch_id, handler_response) -> `[the network leg's response, the time its server took]` where it wins
    // over the handler's — the handler fell through, or its status is ok and that time shorter than the handler's dispatch
    // took — nil where the handler's stands or no leg ran. The leg is let go of either way: the race is decided once.
    fn race_winner(&self, realm: i64, fetch_id: i64, handler_response: Option<String>) -> Option<(String, f64)> {
        let leg = self.lock().raced.remove(&(realm, fetch_id))?;
        let handler_ms = leg.started.elapsed().as_secs_f64() * 1000.0;
        // (…a mark that may have its times beside it: `WireReply`)
        let fell_through = || handler_response.and_then(|r| crate::sw_request::WireReply::parsed(r.as_bytes())).is_some_and(|r| r.given("fallthrough"));
        (leg.ok && leg.server_ms < handler_ms || fell_through()).then_some((leg.response, leg.server_ms))
    }
    // #races_clear — every leg let go of: a realm's fetch ids begin again with a new document.
    fn races_clear(&self) {
        self.lock().raced.clear();
    }

    // ── Replies awaited in place ──
    // #await_direct -> a fetch id a thread waits for the reply to in place (`await_reply`), not a navigation's.
    fn await_direct(&self) -> i64 {
        let mut state = self.lock();
        state.direct_seq += 1;
        let id = state.direct_seq;
        state.replies.insert(id, None);
        id
    }
    // #await_navigation -> …a navigation's.
    fn await_navigation(&self) -> i64 {
        let mut state = self.lock();
        state.navigation_seq -= 1;
        let id = state.navigation_seq;
        state.replies.insert(id, None);
        id
    }
    // WorkerHost.direct?(fetch_id) -> whether `fetch_id` is one a thread waits for in place that is not a navigation's
    // (`await_direct`), whose reply never rides the event loop's delivery — nor is it raced.
    fn is_direct(fetch_id: i64) -> bool {
        fetch_id > DIRECT_BASE
    }
    // #answer(fetch_id, reply) -> whether a thread waits for that reply, now handed over to it.
    fn answer(&self, fetch_id: i64, reply: String) -> bool {
        let mut state = self.lock();
        match state.replies.get_mut(&fetch_id) {
            Some(slot) => {
                *slot = Some(reply);
                drop(state);
                self.answered.notify_all();
                true
            }
            None => false,
        }
    }
    // #await_reply(fetch_id, seconds) -> the reply to `fetch_id` once it is handed over, waiting at most `seconds` for it
    // with the GVL released (the worker's thread runs meanwhile) — nil where it is not in by then. The wait is let go of
    // as it is answered; a caller that gives up lets go of it (`forget_reply`).
    fn await_reply(&self, fetch_id: i64, seconds: f64) -> Result<Option<String>, magnus::Error> {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        crate::gvl::without_gvl(|| {
            let mut state = self.lock();
            loop {
                match state.replies.get_mut(&fetch_id) {
                    None => return None,
                    Some(slot @ Some(_)) => {
                        let reply = slot.take();
                        state.replies.remove(&fetch_id);
                        return reply;
                    }
                    Some(None) => {}
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                state = self.answered.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
            }
        })
    }
    // #awaiting?(fetch_id) -> whether a thread still waits for the reply to `fetch_id`, not handed over yet nor let go of
    // (a session's reset lets go of every one).
    fn is_awaiting(&self, fetch_id: i64) -> bool {
        self.lock().replies.contains_key(&fetch_id)
    }
    // #forget_reply(fetch_id) — no thread waits for it any more: a reply handed over after is dropped.
    fn forget_reply(&self, fetch_id: i64) {
        self.lock().replies.remove(&fetch_id);
    }

    // ── Client ids ──
    // A context's service-worker Client id is its environment's id (HTML: each document a new environment, the id its
    // navigation reserved — `event.resultingClientId` — a worker's its own), every one in the window's space:
    // a navigation's reserved one (`reserved_client_id`, which a navigation's machine mints of the same space, handed
    // it as its `client_space`), which its document's realm adopts; `client-<realm>` for a realm
    // that adopted none (a frame built outside a navigation's chain); `client-worker-<handle>` for a dedicated or shared
    // worker, distinct from a realm's, so the client-message router tells a worker client from a browsing context.
    //
    // #adopt_client(realm, client_id) — realm `realm`'s document adopted the reserved client `client_id`: its id that one,
    // the one it had before naming nothing.
    fn adopt_client(&self, realm: i64, client_id: String) {
        let mut state = self.lock();
        if let Some(old) = state.clients.insert(realm, client_id.clone()) {
            state.realms.remove(&old);
        }
        state.realms.insert(client_id, realm);
    }
    // #client_id(realm) -> realm `realm`'s client id — a worker's where it is the negative of its handle: the one its document adopted (the page's realm 0 one per document,
    // though the realm is reused across them), else its own.
    fn client_id(&self, realm: i64) -> String {
        if realm < 0 {
            return self.worker_client_id(-realm);
        }
        self.lock().clients.get(&realm).cloned().unwrap_or_else(|| format!("client-{}{realm}", self.space))
    }
    // #worker_client_id(handle) -> worker `handle`'s.
    fn worker_client_id(&self, handle: i64) -> String {
        format!("client-{}worker-{handle}", self.space)
    }
    // #client_realm(client_id) -> the realm a client id names, nil for none: one a document that is gone adopted names
    // none, the page's realm's next document's another.
    fn client_realm(&self, client_id: String) -> Option<i64> {
        if let Some(&realm) = self.lock().realms.get(&client_id) {
            return Some(realm);
        }
        let own = client_id.strip_prefix("client-")?.strip_prefix(self.space.as_str())?;
        own.bytes().all(|b| b.is_ascii_digit()).then(|| own.parse().ok()).flatten()
    }
    // #reserved_client_id -> a navigation's reserved client id in its space, made anew.
    fn reserved_client_id(&self) -> String {
        reserved_client_id(&self.space)
    }
    // #forget_client(realm) — realm `realm` is gone, the id it adopted with it.
    fn forget_client(&self, realm: i64) {
        let mut state = self.lock();
        if let Some(old) = state.clients.remove(&realm) {
            state.realms.remove(&old);
        }
    }
}

// A navigation's reserved client id, made anew — numbered the process's, in the window's `space` (navigate.rs
// `Machine::mint`, `WorkerHost#reserved_client_id`).
pub(crate) fn reserved_client_id(space: &str) -> String {
    format!("client-{space}nav{}", RESERVED_CLIENTS.fetch_add(1, Ordering::Relaxed) + 1)
}

pub(crate) fn define(native: magnus::RModule, ruby: &magnus::Ruby) -> Result<(), magnus::Error> {
    use magnus::{function, method, Module, Object};
    let class = native.define_class("WorkerHost", ruby.class_object())?;
    for (name, value) in [
        ("BROADCAST", BROADCAST),
        ("MESSAGE", MESSAGE),
        ("FETCH", FETCH),
        ("POSTED", POSTED),
        ("BOOTING", BOOTING),
        ("BUSY", BUSY),
    ] {
        class.const_set(name, value)?;
    }
    class.const_set("FALLTHROUGH", FALLTHROUGH)?;
    class.define_singleton_method("new", function!(WorkerHost::new, 1))?;
    class.define_singleton_method("direct?", function!(WorkerHost::is_direct, 1))?;
    class.define_method("owe", method!(WorkerHost::owe, 2))?;
    class.define_method("release", method!(WorkerHost::release, 2))?;
    class.define_method("release_from", method!(WorkerHost::release_from, 3))?;
    class.define_method("owed", method!(WorkerHost::owed_of, 1))?;
    class.define_method("owed?", method!(WorkerHost::is_owed, 1))?;
    class.define_method("clear", method!(WorkerHost::clear, 0))?;
    class.define_method("reset", method!(WorkerHost::reset, 0))?;
    class.define_method("shared_worker", method!(WorkerHost::shared_worker, 9))?;
    class.define_method("shared_forget", method!(WorkerHost::shared_forget, 1))?;
    class.define_method("workers_doomed", method!(WorkerHost::workers_doomed, 2))?;
    class.define_method("stream_framed", method!(WorkerHost::stream_framed, 4))?;
    class.define_method("streams_gone", method!(WorkerHost::streams_gone, 1))?;
    class.define_method("race_leg", method!(WorkerHost::race_leg, 5))?;
    class.define_method("race_winner", method!(WorkerHost::race_winner, 3))?;
    class.define_method("races_clear", method!(WorkerHost::races_clear, 0))?;
    class.define_method("await_direct", method!(WorkerHost::await_direct, 0))?;
    class.define_method("await_navigation", method!(WorkerHost::await_navigation, 0))?;
    class.define_method("answer", method!(WorkerHost::answer, 2))?;
    class.define_method("await_reply", method!(WorkerHost::await_reply, 2))?;
    class.define_method("awaiting?", method!(WorkerHost::is_awaiting, 1))?;
    class.define_method("forget_reply", method!(WorkerHost::forget_reply, 1))?;
    class.define_method("adopt_client", method!(WorkerHost::adopt_client, 2))?;
    class.define_method("client_id", method!(WorkerHost::client_id, 1))?;
    class.define_method("worker_client_id", method!(WorkerHost::worker_client_id, 1))?;
    class.define_method("client_realm", method!(WorkerHost::client_realm, 1))?;
    class.define_method("reserved_client_id", method!(WorkerHost::reserved_client_id, 0))?;
    class.define_method("forget_client", method!(WorkerHost::forget_client, 1))?;
    crate::worker_records::define(class)?;
    crate::worker_delivery::define(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_client_id_is_minted_in_the_windows_space_and_read_back() {
        let host = WorkerHost::new("w2-".into());
        assert_eq!(host.client_id(3), "client-w2-3");
        assert_eq!(host.worker_client_id(5), "client-w2-worker-5");
        assert_eq!(host.client_realm("client-w2-3".into()), Some(3));
        // (…another window's, a worker's, a reserved one none of its realms adopted: none)
        for id in ["client-3", "client-w2-worker-5", "client-w2-", "client-w2-+3"] {
            assert_eq!(host.client_realm(id.into()), None, "{id}");
        }
        let reserved = host.reserved_client_id();
        assert!(reserved.starts_with("client-w2-nav"));
        assert_eq!(host.client_realm(reserved.clone()), None);
        host.adopt_client(0, reserved.clone());
        assert_eq!((host.client_id(0), host.client_realm(reserved.clone())), (reserved.clone(), Some(0)));
        host.forget_client(0);
        assert_eq!((host.client_id(0), host.client_realm(reserved)), ("client-w2-0".to_owned(), None));
    }

    fn hosting_one() -> WorkerHost {
        let host = WorkerHost::new(String::new());
        let key = SharedWorkerKey { url: "u".into(), name: "n".into(), origin: "o".into(), site: "s".into() };
        host.lock().shared.push((7, SharedWorker { key, worker_type: "classic".into(), credentials: "same-origin".into(), secure: true, owners: vec![1] }));
        host
    }

    #[test]
    fn a_shared_worker_found_takes_a_connection_only_of_its_type_and_credentials() {
        let host = hosting_one();
        let mut state = host.lock();
        assert_eq!(state.connect_shared(7, "module", "same-origin", true, 2), -1);
        assert_eq!(state.connect_shared(7, "classic", "include", true, 2), -1);
        assert_eq!(state.connect_shared(7, "classic", "same-origin", false, 2), -2);
        assert_eq!(state.connect_shared(7, "classic", "same-origin", true, 2), 7);
        assert_eq!(state.connect_shared(7, "classic", "same-origin", true, 2), 7);
        assert_eq!(state.connect_shared(9, "classic", "same-origin", true, 2), 0);
        assert_eq!(state.shared[0].1.owners, [1, 2]);
    }

    #[test]
    fn a_shared_worker_has_an_owner_left_until_the_last_goes() {
        let host = hosting_one();
        let mut state = host.lock();
        state.connect_shared(7, "classic", "same-origin", true, 2);
        assert!(state.drop_owners(7, &[1]));
        assert!(!state.drop_owners(7, &[2]));
        assert!(!state.drop_owners(9, &[]));
    }

    #[test]
    fn a_release_never_goes_below_none() {
        let host = WorkerHost::new(String::new());
        host.owe(FETCH, 2);
        host.release(FETCH, 3);
        assert_eq!(host.owed_of(FETCH), 0);
        host.owe(MESSAGE, 1);
        assert!(host.is_owed(1 << MESSAGE));
        assert!(!host.is_owed(1 << FETCH | 1 << BROADCAST));
    }

    #[test]
    fn a_worker_gone_lets_go_of_the_streams_it_held() {
        let host = WorkerHost::new(String::new());
        host.owe(FETCH, 2);
        host.stream_opened(7, 0, 1);
        host.stream_opened(7, 3, 1);
        host.stream_closed(7, 3, 1);
        assert_eq!(host.streams_gone(7), vec![(0, 1)]);
        assert_eq!(host.owed_of(FETCH), 1);
        assert_eq!(host.streams_gone(7), vec![]);
    }

    #[test]
    fn a_race_is_decided_once() {
        let host = WorkerHost::new(String::new());
        host.race_leg(0, 1, "net".into(), true, 0.0);
        std::thread::sleep(Duration::from_millis(2));
        let won = |id, handler: &str| host.race_winner(0, id, Some(handler.into())).map(|(response, _)| response);
        assert_eq!(won(1, "handler").as_deref(), Some("net"));
        assert_eq!(won(1, "handler"), None);
        // (…a slower server loses to the handler, but not to one that fell through)
        host.race_leg(0, 2, "net".into(), true, 60_000.0);
        assert_eq!(won(2, "handler"), None);
        for (id, reply) in [(3, FALLTHROUGH), (4, r#"{"took":1,"fallthrough":true,"t":[0,0,0]}"#)] {
            host.race_leg(0, id, "net".into(), true, 60_000.0);
            assert_eq!(won(id, reply).as_deref(), Some("net"));
        }
        // (…nor does one that found nothing, however fast)
        for (id, reply, winner) in [(5, "handler", None), (6, FALLTHROUGH, Some("net"))] {
            host.race_leg(0, id, "net".into(), false, 0.0);
            assert_eq!(won(id, reply).as_deref(), winner);
        }
    }

    #[test]
    fn a_navigation_leg_after_its_wait_is_let_go_of() {
        let host = WorkerHost::new(String::new());
        let id = host.await_navigation();
        host.race_leg(0, id, "net".into(), true, 0.0);
        host.forget_reply(id);
        assert_eq!(host.race_winner(0, id, Some(FALLTHROUGH.into())), Some(("net".into(), 0.0)));
        host.race_leg(0, id, "late".into(), true, 0.0);
        assert!(host.lock().raced.is_empty());
    }

    #[test]
    fn a_reply_reaches_only_the_thread_awaiting_it() {
        let host = WorkerHost::new(String::new());
        let id = host.await_navigation();
        assert!(id < 0 && !WorkerHost::is_direct(id));
        let direct = host.await_direct();
        assert!(WorkerHost::is_direct(direct));
        assert!(!WorkerHost::is_direct(5));
        assert!(host.answer(id, "r".into()));
        assert!(!host.answer(12, "r".into()));
        host.forget_reply(direct);
        assert!(!host.answer(direct, "late".into()));
    }

    #[test]
    fn a_release_from_before_a_clear_lets_go_of_nothing() {
        let host = WorkerHost::new(String::new());
        let before = host.owe(FETCH, 1);
        host.clear();
        let after = host.owe(FETCH, 1);
        host.release_from(FETCH, 1, before);
        assert_eq!(host.owed_of(FETCH), 1);
        host.release_from(FETCH, 1, after);
        assert_eq!(host.owed_of(FETCH), 0);
    }

    #[test]
    fn an_adopted_client_names_its_realm_alone() {
        let host = WorkerHost::new(String::new());
        host.adopt_client(4, "client-nav1".into());
        host.adopt_client(4, "client-nav2".into());
        assert_eq!(host.client_realm("client-nav1".into()), None);
        assert_eq!(host.client_realm("client-nav2".into()), Some(4));
        host.forget_client(4);
        assert_eq!(host.client_id(4), "client-4");
    }
}
