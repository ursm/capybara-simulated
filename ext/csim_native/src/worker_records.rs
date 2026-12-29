// The agent record of each worker a window runs (HTML §10.2 "run a worker": its agent, its event loop, its global's
// owner set): what the window's event loop and the workers' own threads decide by, the engine's, behind one lock any of
// those threads takes —
//
// - what the worker IS: dedicated, shared or service, the worker that made it (a nested one's parent), the realm that
//   made it, its URL (its script's, after the redirects its main script's fetch followed);
// - its CLOCK, which follows the window's (one virtual time per agent cluster): where on the window's clock it stands,
//   moved on as the window's is and never back but with its window's (a refused context reset), its time origin, and
//   its next timer — so the window's event loop steps to the time a worker's timer falls due (`lockstep_next_at`);
// - the LOCKSTEP: each window step a worker's timer falls within ticks the worker and waits for its answer, a round
//   trip's budget at most — one that leaves a tick unanswered that long runs on its own until it answers one again
//   (`lagging`); a worker asked something by a sender whose step waits (`asked`) is due at once; one blocked waiting on
//   another worker's answer (`blocked`) is waited on no more, and one that answer let go on (`resuming`) is waited for
//   until it waits again;
// - Handle Fetch's waits IN PLACE: the requests a thread waits on a service worker's answer to (`took`, `answered`, the
//   worker's time at each), the waits that hold a window's event loop (`answering`, `awaited`), whether its `activate`
//   ran out, and whether its thread waits on the network — no hang, however long;
// - what it owes: the plain messages posted to it it may still answer (`in_flight`), and the BroadcastChannel names it
//   listens on.
//
// The host keeps the rest — the worker's thread, its inbox, its isolate — which are host I/O. A record goes as the
// worker leaves the window's registry (`worker_drop`): its thread, still running a moment, reads it gone as asked to
// stop, and what it writes after lands nowhere.

use std::collections::HashMap;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::worker_host::WorkerHost;

// The real time a step of the window's waits for a worker running its script to answer its tick (and a request awaited
// in place, a reply the host holds the clock for): one that takes longer is left to run on its own.
pub(crate) const ROUND_TRIP_BUDGET: f64 = 1.0;
// …and a worker still BOOTING — its isolate built, its main script fetched — is waited for: no code of its own runs yet
// that could keep it, so only a hang reaches this.
pub(crate) const BOOT_GUARD: f64 = 10.0;
// The real time a worker at its inbox waits for a message before it catches its clock up to the window's.
pub(crate) const POLL_INTERVAL: f64 = 0.05;
// How far, in the worker's own time, a window waiting on it in place lets it run on.
pub(crate) const ANSWER_VIRTUAL_MS: f64 = 300_000.0;
// …and how far a sync request waiting for an activating worker to activate lets it run on (Handle Fetch's wait).
pub(crate) const ACTIVATION_IN_PLACE_MS: f64 = 1000.0;
// The slice a wait for a worker sleeps at most before it looks again: every change it waits on is told it, so this is a
// guard alone.
const WAIT_SLICE: Duration = Duration::from_millis(10);
// The `answering` key of a wait for the worker's activation (Handle Fetch), beside the fetch ids of the requests waited on.
const ACTIVATION: i64 = i64::MIN;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Dedicated,
    Shared,
    Service,
}

impl Kind {
    fn parse(kind: &str) -> Kind {
        match kind {
            "shared" => Kind::Shared,
            "service" => Kind::Service,
            _ => Kind::Dedicated,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Dedicated => "dedicated",
            Kind::Shared => "shared",
            Kind::Service => "service",
        }
    }
}

// Its thread: running from the moment it is made (its thread's first statement may come later, but a window's step waits
// for a booting worker, and a SharedWorker constructor finds one made in the same task), until it ends — on its own, or
// terminated, or the worker leaves the registry. One cell, shared with the service worker registry's worker of it
// (sw_registry.rs: a worker whose thread is gone routes nothing), so the two never disagree.
#[derive(Clone, Default, Debug)]
pub(crate) struct Liveness(std::sync::Arc<AtomicBool>);

impl Liveness {
    pub(crate) fn ended(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub(crate) fn end(&self) {
        self.0.store(true, Ordering::Release);
    }
}

// A controlled client's request parked on a service worker's activation: `(request, fetch id, realm, abort)`, `abort` the wire
// of the reason the client aborted it for meanwhile ('' for none), where it did.
type ParkedFetch = (String, i64, i64, Option<String>);

#[derive(Debug)]
pub(crate) struct Record {
    kind: Kind,
    parent: Option<i64>,
    realm: i64,
    url: String,
    life: Liveness,
    stopping: bool,
    // ── Its clock, on the window's ──
    // where it stands, and the window's clock as it last looked — the window's going back (a refused context reset's new
    // isolate) taking it back too
    now: f64,
    window_was: f64,
    // its time origin as it was made — its maker's `Date` then, the agent `Date` scale's shift its maker's, and the host's
    // clock offset its maker's (agent_clock.rs `workerOrigin`)
    epoch: f64,
    shift: f64,
    travel: f64,
    // the ms from its clock to its next timer, as it last said (negative for none; none said yet), and when that is on the
    // window's clock
    next_timer: Option<f64>,
    next_timer_at: Option<f64>,
    // ── The lockstep ──
    asked: bool,
    lagging: bool,
    // (…the ticks it was sent and has not answered)
    ticks: u64,
    blocked: u32,
    resuming: bool,
    awaiting: Option<i64>,
    activating: Option<i64>,
    thread_started: bool,
    running_since: Option<Instant>,
    // ── Handle Fetch's waits in place ──
    took: FxHashMap<i64, f64>,
    answered: FxHashMap<i64, f64>,
    answering: FxHashSet<i64>,
    awaited: u32,
    answer_until: Option<f64>,
    activate_done: bool,
    on_network: bool,
    // its inbox: the messages in it, and whether its thread waits on it now
    queued: usize,
    at_inbox: bool,
    // the requests of controlled clients it was sent while activating, parked until it activates
    parked: Vec<ParkedFetch>,
    // ── What it owes ──
    in_flight: usize,
    channels: HashMap<String, i64>,
}

impl Record {
    fn alive(&self) -> bool {
        !self.life.ended()
    }
    // In the lockstep: alive, not blocked on another worker's answer, and not left lagging — but one whose answer came in
    // since, back in it.
    fn lockstep(&mut self) -> bool {
        if !self.alive() || self.blocked > 0 {
            return false;
        }
        if self.lagging && self.ticks == 0 {
            self.lagging = false;
        }
        !self.lagging
    }
    // The time, on the window's clock (`window` now), it is due at in the lockstep: its next timer's — or now, where it was
    // asked something whose sender's step waits on it, which no tick has followed yet: taken at the time it was asked.
    fn due_at(&mut self, window: f64) -> Option<f64> {
        if !self.lockstep() {
            return None;
        }
        if self.asked {
            return Some(window);
        }
        self.next_timer_at
    }
    fn timers_due(&self) -> bool {
        !self.stopping && self.next_timer.is_some_and(|t| t >= 0.0)
    }
    // A step of the window's waits for its answer to a tick sent at `start` until: one running its script a round trip's
    // budget from `start` — or from when it began to run, where that came later; one still booting BOOT_GUARD from it.
    fn deadline(&self, start: Instant) -> Instant {
        match self.running_since {
            Some(since) => start.max(since) + Duration::from_secs_f64(ROUND_TRIP_BUDGET),
            None => start + Duration::from_secs_f64(BOOT_GUARD),
        }
    }
    // Waiting on its inbox, which holds nothing.
    fn idle(&self) -> bool {
        self.at_inbox && self.queued == 0
    }
    // …with no timer set nor a socket or event stream it reads (`reading`): it can answer nothing more of its own accord.
    fn stalled(&self, reading: bool) -> bool {
        self.idle() && self.next_timer.is_some_and(|t| t < 0.0) && !reading
    }
    // Where a quiet poll of its inbox moves its clock to, the window's at `window`: on to its next timer at once while a
    // window waits on it inside its script (`answering`) — no further than such a wait lets it run — a poll interval of
    // real time on while one waits with its loop stopped (`awaited`), else the window's now.
    fn idle_to(&self, window: f64) -> f64 {
        if !self.answering.is_empty() {
            let next = self.now + self.next_timer.unwrap_or(0.0).max(0.0);
            return next.min(self.answer_until.unwrap_or(f64::INFINITY));
        }
        if self.awaited > 0 {
            return self.now + POLL_INTERVAL * 1000.0;
        }
        window
    }
}

// What a worker's requests and its realm carry, as it was made (HTML's worker environment settings): its storage
// partition (its owner document's top-level site; a nested worker's its parent's; a service worker's its registration's),
// its site for cookies (a dedicated or shared worker's, its owner document's — none, `null`, of an opaque origin's; a
// service worker's not kept: its script's URL's), its creator's origin key and agent cluster key, whether it is
// cross-origin isolated and a secure context, its referrer policy (its global's policy container's: HTML "initialize a
// worker global scope's policy container" — its script's response's, a local URL's its creator's) and its creator's,
// which its module graph is fetched under where a module names none — and its CSP list, that container's too, what the
// requests its global makes are checked by (csp.rs `RequestCheck`), and what its creator's are, its module graph's among them. Kept apart from the record, past its leaving the registry: a request its
// thread — or a thread its thread spawned, a keepalive fetch's — still has in flight is the worker's all the same, until
// the session's reset.
#[derive(Clone, Debug, Default)]
struct Identity {
    partition: String,
    site_for_cookies: Option<Option<String>>,
    creator_key: Option<String>,
    cluster_key: Option<String>,
    isolated: bool,
    secure: bool,
    referrer_policy: &'static str,
    creator_policy: &'static str,
    csp: Option<String>,
    reporting: Option<String>,
    csp_check: Option<u64>,
    creator_check: Option<std::sync::Arc<crate::csp::RequestCheck>>,
}

#[derive(Default)]
pub(crate) struct Records {
    map: FxHashMap<i64, Record>,
    identities: FxHashMap<i64, Identity>,
}

impl WorkerHost {
    fn records(&self) -> MutexGuard<'_, Records> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // `f` of worker `handle`'s record, `none` where it has none.
    fn with<R>(&self, handle: i64, none: R, f: impl FnOnce(&mut Record) -> R) -> R {
        match self.records().map.get_mut(&handle) {
            Some(r) => f(r),
            None => none,
        }
    }
    // …and every thread waiting on a change of the records told one came.
    fn stir<R>(&self, handle: i64, none: R, f: impl FnOnce(&mut Record) -> R) -> R {
        let r = self.with(handle, none, f);
        self.stirred.notify_all();
        r
    }

    // ── What it is ──
    // #worker_new(handle, kind, parent, realm, url, at, window, epoch, shift, travel) — a worker made: `kind` "dedicated",
    // "shared" or "service", its parent worker (nil for none) and making realm, its URL, the window's time it was made at
    // (its clock starts there, and it is due then: a booting worker runs its script before the window steps past it) and
    // the window's clock as the host read it (which `at`, a nested worker's maker's read of it on another thread, may be
    // ahead of: no going back), and its time origin's epoch, shift and travel — or false, none made, where its parent worker
    // is gone: one made on its parent's thread as another drops that (`worker_drop`) would be no one's to terminate.
    #[allow(clippy::too_many_arguments)]
    fn worker_new(&self, handle: i64, kind: String, parent: Option<i64>, realm: i64, url: String, at: f64, window: f64, epoch: f64, shift: f64, travel: f64) -> bool {
        let record = Record {
            kind: Kind::parse(&kind),
            parent,
            realm,
            url,
            life: Liveness::default(),
            stopping: false,
            now: at,
            window_was: window,
            epoch,
            shift,
            travel,
            next_timer: None,
            next_timer_at: Some(at),
            asked: false,
            lagging: false,
            ticks: 0,
            blocked: 0,
            resuming: false,
            awaiting: None,
            activating: None,
            thread_started: false,
            running_since: None,
            took: FxHashMap::default(),
            answered: FxHashMap::default(),
            answering: FxHashSet::default(),
            awaited: 0,
            answer_until: None,
            activate_done: false,
            on_network: false,
            queued: 0,
            at_inbox: false,
            parked: Vec::new(),
            in_flight: 0,
            channels: HashMap::new(),
        };
        let mut records = self.records();
        let owned = parent.is_none_or(|p| records.map.contains_key(&p));
        if owned {
            records.map.insert(handle, record);
        }
        owned
    }
    // #worker_drop(handle) -> `[kind, posts, parked, made]`: what it was, the plain messages posted to it it never answered,
    // which the host lets go of, the requests parked on its activation, which the network answers now, and the workers it
    // made, to terminate with it: their Worker objects live in its isolate — its record gone; nil for none.
    #[allow(clippy::type_complexity)]
    fn worker_drop(&self, handle: i64) -> Option<(&'static str, usize, Vec<ParkedFetch>, Vec<i64>)> {
        let mut records = self.records();
        let gone = records.map.remove(&handle);
        let made = records.map.iter().filter(|(_, r)| r.parent == Some(handle)).map(|(h, _)| *h).collect();
        drop(records);
        if let Some(r) = &gone {
            r.life.end();
        }
        self.stirred.notify_all();
        gone.map(|r| (r.kind.name(), r.in_flight, r.parked, made))
    }
    // #worker_unmade(handle) — a worker whose making failed before its thread ran: its record and its identity gone, as if
    // never made.
    fn worker_unmade(&self, handle: i64) {
        let mut records = self.records();
        if let Some(r) = records.map.remove(&handle) {
            r.life.end();
        }
        records.identities.remove(&handle);
        drop(records);
        self.stirred.notify_all();
    }
    // #workers_clear — every record gone, and every worker's identity: the session's reset.
    fn workers_clear(&self) {
        let mut records = self.records();
        records.map.clear();
        records.identities.clear();
        drop(records);
        self.stirred.notify_all();
    }
    // #worker_identity(handle, partition, site_for_cookies, creator_key, cluster_key, group, isolated, secure,
    // [referrer_policy, csp, csp_check]) — what its requests and its realm carry, as it was made (`Identity`): its site for cookies its
    // creator's document's, `site_for_cookies` (nil for an opaque one's) — a nested worker's its parent's — none where its
    // creator's origin is opaque (a sandboxed frame's), and none of its own a service worker's; its agent cluster (HTML "obtain a dedicated/shared worker agent") a dedicated worker's its creator's, `cluster_key`, a
    // shared or service worker's one of its own in the browsing context group `group` (its record made first:
    // `#worker_new`); `container` its creator's policy container — its referrer
    // policy, its CSP list and what that checks its requests by (nil for none) — which a worker of a local URL keeps a clone
    // of, and the response of any other's replaces (`worker_script_policy`).
    #[allow(clippy::too_many_arguments)]
    fn worker_identity(&self, handle: i64, partition: String, site_for_cookies: Option<String>, creator_key: Option<String>, cluster_key: Option<String>, group: String, isolated: bool, secure: bool, container: (String, Option<String>, Option<u64>)) {
        let mut records = self.records();
        let (kind, parent) = records.map.get(&handle).map_or((None, None), |r| (Some(r.kind), r.parent));
        let site_for_cookies = match (kind, parent) {
            (Some(Kind::Service), _) => None,
            _ if creator_key.as_deref().is_some_and(crate::realm_location::is_opaque_origin_key) => Some(None),
            (_, Some(parent)) => Some(records.identities.get(&parent).and_then(|i| i.site_for_cookies.clone().flatten())),
            _ => Some(site_for_cookies),
        };
        let cluster_key = match kind {
            Some(Kind::Shared | Kind::Service) => Some(format!("{group}|worker:{handle}")),
            _ => cluster_key,
        };
        let (referrer_policy, csp, check) = container;
        let referrer_policy = crate::url_ops::known_policy(&referrer_policy);
        // (…held while the worker may ask it: a shared one's creator may be gone by then)
        let creator_check = check.and_then(crate::csp::request_check);
        let identity =
            Identity { partition, site_for_cookies, creator_key, cluster_key, isolated, secure, referrer_policy, creator_policy: referrer_policy, csp, reporting: None, csp_check: None, creator_check };
        records.identities.insert(handle, identity);
    }
    // #worker_script_policy(handle, policy, csp, reporting) — its script came of a response that sets referrer policy `policy`
    // ('' none) and the CSP list `csp` (nil none): its policy container is made of that response — and `reporting` names the
    // endpoints of its reports (nil none).
    fn worker_script_policy(&self, handle: i64, policy: String, csp: Option<String>, reporting: Option<String>) {
        if let Some(i) = self.records().identities.get_mut(&handle) {
            i.referrer_policy = crate::url_ops::known_policy(&policy);
            i.csp = csp;
            i.reporting = reporting;
        }
    }
    // #worker_csp(handle) -> its CSP list, nil for none — which its realm answers the number of its requests' check for
    // (#worker_csp_checked(handle, number)): #worker_csp_check(handle), nil for none.
    fn worker_csp(&self, handle: i64) -> Option<String> {
        self.identity(handle, None, |i| i.csp.clone())
    }
    // #worker_reporting(handle) -> the endpoints its script's response names, as its header has them (reporting.rs).
    fn worker_reporting(&self, handle: i64) -> Option<String> {
        self.identity(handle, None, |i| i.reporting.clone())
    }
    fn worker_csp_checked(&self, handle: i64, number: Option<u64>) {
        if let Some(i) = self.records().identities.get_mut(&handle) {
            i.csp_check = number;
        }
    }
    fn worker_csp_check(&self, handle: i64) -> Option<u64> {
        self.identity(handle, None, |i| i.csp_check)
    }
    // #worker_module_csp_check(handle) -> the number of the check of its module graph's requests, its creator's: the graph's
    // fetch client (`#worker_module_policy`).
    fn worker_module_csp_check(&self, handle: i64) -> Option<u64> {
        self.identity(handle, None, |i| i.creator_check.as_ref().map(|check| check.number))
    }
    // #worker_referrer_policy(handle) -> its policy container's referrer policy, '' for none — what its requests are made
    // under where they name none, a nested worker's script's among them.
    fn worker_referrer_policy(&self, handle: i64) -> &'static str {
        self.identity(handle, "", |i| i.referrer_policy)
    }
    // #worker_module_policy(handle) -> the referrer policy its module graph's imports are fetched under: its script's
    // response's where it names one, else its creator's — the graph's fetch client is its creator's environment (HTML
    // "run a worker": "fetch a module worker script graph" given the outside settings; "fetch a single module script" a
    // module response's `Referrer-Policy` for its descendants). (A module that names one of its own below it not told
    // apart: its graph's own. And a service worker's creator is its Register or Update job's client, whose environment
    // its graph is fetched with — Service Workers' Update: "fetch a module worker script graph given job's serialized
    // script url, job's client, …" — a Soft Update's none, the default.)
    fn worker_module_policy(&self, handle: i64) -> &'static str {
        self.identity(handle, "", |i| if i.referrer_policy.is_empty() { i.creator_policy } else { i.referrer_policy })
    }
    fn identity<R>(&self, handle: i64, none: R, f: impl FnOnce(&Identity) -> R) -> R {
        self.records().identities.get(&handle).map_or(none, f)
    }
    // #worker_partition(handle) -> its storage partition; nil for none.
    fn worker_partition(&self, handle: i64) -> Option<String> {
        self.identity(handle, None, |i| Some(i.partition.clone()))
    }
    // #worker_site_for_cookies(handle) -> `[site]` its own site for cookies — `[nil]`, an opaque one's none — or nil where it
    // keeps none (a service worker; none known).
    fn worker_site_for_cookies(&self, handle: i64) -> Option<(Option<String>,)> {
        self.identity(handle, None, |i| i.site_for_cookies.clone().map(|s| (s,)))
    }
    // Its creator's origin key, and (#worker_cluster_key(handle)) its agent cluster key.
    fn worker_creator_key(&self, handle: i64) -> Option<String> {
        self.identity(handle, None, |i| i.creator_key.clone())
    }
    fn worker_cluster_key(&self, handle: i64) -> Option<String> {
        self.identity(handle, None, |i| i.cluster_key.clone())
    }
    // #worker_origin_key(handle, url) -> the origin key its realm takes, its script at `url`, where that URL's origin is not
    // it (HTML "run a worker": its origin the script response's): a blob: script's its creator's — a blob URL carries no
    // origin a worker could take of its own — a data: one's a fresh opaque origin, its own, which neither its creator nor
    // another data: worker shares; nil for any other, whose realm keys its URL's origin.
    fn worker_origin_key(&self, handle: i64, url: String) -> Option<String> {
        if url.starts_with("blob:") {
            self.worker_creator_key(handle)
        } else if url.starts_with("data:") {
            Some(crate::realm_location::opaque_origin_key(format!("worker{handle}")))
        } else {
            None
        }
    }
    // #worker_client_origin(handle, url) -> the origin of the worker client it is, its script at `url`, which a service
    // worker filters the clients it sees by: its URL's, an http(s) one's — a blob: script's its creator's
    // (`worker_origin_key`), where that is an http(s) origin — none for any other, an opaque one no service worker sees.
    fn worker_client_origin(&self, handle: i64, url: String) -> Option<String> {
        match self.worker_origin_key(handle, url.clone()) {
            Some(key) => crate::referrer::http_origin(&key).filter(|origin| *origin == key),
            None => crate::referrer::http_origin(&url),
        }
    }
    // #worker_request_client(handle) -> the worker as the client of a request it makes is judged by the network, `[URL,
    // origin, ancestors' origins, referrer source]` (fetch_request.rs `swRequestClient`, a document's): its URL, which it
    // refers by, and its origin serialized — an opaque one's `null` — no ancestors a worker has; nil for none.
    fn worker_request_client(&self, handle: i64) -> Option<(String, String, Vec<Option<String>>, String)> {
        let url = self.worker_url(handle)?;
        let origin = match self.worker_origin_key(handle, url.clone()) {
            Some(key) if crate::realm_location::is_opaque_origin_key(&key) => "null".to_owned(),
            Some(key) => key,
            None => crate::referrer::http_origin(&url).unwrap_or_else(|| "null".to_owned()),
        };
        Some((url.clone(), origin, Vec::new(), url))
    }
    // #worker_isolated?(handle) / #worker_secure?(handle) -> whether it is cross-origin isolated / a secure context.
    fn worker_isolated(&self, handle: i64) -> bool {
        self.identity(handle, false, |i| i.isolated)
    }
    fn worker_secure(&self, handle: i64) -> bool {
        self.identity(handle, true, |i| i.secure)
    }
    // The liveness cell of worker `handle` — a new one, ended, where it has no record.
    pub(crate) fn liveness(&self, handle: i64) -> Liveness {
        self.with(handle, None, |r| Some(r.life.clone())).unwrap_or_else(|| {
            let gone = Liveness::default();
            gone.end();
            gone
        })
    }
    // #worker_kind(handle) -> "dedicated", "shared" or "service"; nil for none.
    fn worker_kind(&self, handle: i64) -> Option<&'static str> {
        self.with(handle, None, |r| Some(r.kind.name()))
    }
    // #worker_parent(handle) -> the worker that made it, nil for none.
    pub(crate) fn worker_parent(&self, handle: i64) -> Option<i64> {
        self.with(handle, None, |r| r.parent)
    }
    // Each worker's handle, whether it is a service worker or a shared one, its realm and whether a worker made it: what
    // its owners are (worker_host.rs `workers_doomed`).
    pub(crate) fn owner_facts(&self) -> Vec<(i64, &'static str, i64, bool)> {
        self.records().map.iter().map(|(&h, r)| (h, r.kind.name(), r.realm, r.parent.is_some())).collect()
    }
    // #worker_url(handle) / #worker_url_set(handle, url) — its URL: its script's, after the redirects its fetch followed.
    fn worker_url(&self, handle: i64) -> Option<String> {
        self.with(handle, None, |r| Some(r.url.clone()))
    }
    fn worker_url_set(&self, handle: i64, url: String) {
        self.with(handle, (), |r| r.url = url);
    }
    // #worker_epoch(handle) -> its time origin as it was made, `[epoch, shift, travel]`; nil for one gone.
    fn worker_epoch(&self, handle: i64) -> Option<(f64, f64, f64)> {
        self.with(handle, None, |r| Some((r.epoch, r.shift, r.travel)))
    }

    // ── Its thread ──
    // #worker_ended(handle) — its thread ended, on its own or terminated; its timers none.
    fn worker_ended(&self, handle: i64) {
        self.stir(handle, (), |r| {
            r.life.end();
            r.next_timer = Some(-1.0);
            r.next_timer_at = None;
        });
    }
    // #worker_thread_started(handle) — its thread runs, building its isolate; #await_thread_started(handle, seconds) — its
    // maker's thread waits for that at most `seconds`, the GVL released: the worker's boot begun beside the maker's script,
    // not left to whenever the scheduler next hands its thread the GVL — at the maker's next call of the host's, as late
    // as its step's end, where the lockstep then waits out the whole boot.
    fn worker_thread_started(&self, handle: i64) {
        self.stir(handle, (), |r| r.thread_started = true);
    }
    fn await_thread_started(&self, handle: i64, seconds: f64) -> Result<(), magnus::Error> {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        crate::gvl::without_gvl(|| {
            let mut records = self.records();
            while records.map.get(&handle).is_some_and(|r| !r.thread_started) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return;
                }
                records = self.stirred.wait_timeout(records, left).unwrap_or_else(PoisonError::into_inner).0;
            }
        })
    }
    // #worker_script_began(handle) — booted: its script runs from now, what a window's wait on it is counted against.
    fn worker_script_began(&self, handle: i64) {
        self.stir(handle, (), |r| r.running_since = Some(Instant::now()));
    }
    // #worker_ran_for(handle) -> the real seconds since its script began to run; nil while it boots.
    fn worker_ran_for(&self, handle: i64) -> Option<f64> {
        self.with(handle, None, |r| r.running_since.map(|s| s.elapsed().as_secs_f64()))
    }
    // #worker_alive?(handle) -> whether its thread runs.
    fn worker_alive(&self, handle: i64) -> bool {
        self.with(handle, false, |r| r.alive())
    }
    // #worker_gone?(handle) -> whether its thread ended, or it left the window's registry: it answers nothing more.
    fn worker_gone(&self, handle: i64) -> bool {
        self.with(handle, true, |r| r.life.ended())
    }
    // #worker_stop(handle) — the session boundary asked it to stop; #worker_stopping?(handle) — whether it was, or it is
    // gone from the window's registry.
    fn worker_stop(&self, handle: i64) {
        self.stir(handle, (), |r| r.stopping = true);
    }
    fn worker_stopping(&self, handle: i64) -> bool {
        self.with(handle, true, |r| r.stopping)
    }

    // ── Its clock ──
    // #worker_clock_step(handle, to, window) -> the ms its clock moved on to `to`, never back — but back to the window's
    // where the window's (now `window`) went back.
    fn worker_clock_step(&self, handle: i64, to: f64, window: f64) -> f64 {
        self.with(handle, 0.0, |r| {
            if window < r.window_was {
                r.now = window;
            }
            r.window_was = window;
            let to = to.max(r.now);
            let moved = to - r.now;
            r.now = to;
            moved
        })
    }
    // #worker_now(handle) -> where on the window's clock it stands; nil for none.
    fn worker_now(&self, handle: i64) -> Option<f64> {
        self.with(handle, None, |r| Some(r.now))
    }
    // #worker_timers_left(handle, next_timer, ticks) — its loop came round: the ms to its next timer (negative for none),
    // and the ticks of the window's it ran, answered by it — which a step waits on.
    fn worker_timers_left(&self, handle: i64, next_timer: f64, ticks: u64) {
        self.stir(handle, (), |r| {
            r.next_timer = Some(next_timer);
            r.next_timer_at = (next_timer >= 0.0).then(|| r.now + next_timer);
            r.ticks = r.ticks.saturating_sub(ticks);
        });
    }
    // #worker_at_inbox(handle) -> the real seconds it waits on its inbox for: none at all while a window waits inside its
    // script on its answer and it has a timer to run — its time going as fast as its own work — else a poll interval. Waiting
    // there, it is no worker a window's step waits for (`resuming`).
    fn worker_at_inbox(&self, handle: i64) -> f64 {
        self.stir(handle, POLL_INTERVAL, |r| {
            r.resuming = false;
            r.at_inbox = true;
            if !r.answering.is_empty() && r.timers_due() { 0.0 } else { POLL_INTERVAL }
        })
    }
    // #worker_off_inbox(handle, took) — its thread back from its inbox, a message taken (`took`) or none.
    fn worker_off_inbox(&self, handle: i64, took: bool) {
        self.with(handle, (), |r| {
            r.at_inbox = false;
            if took {
                r.queued = r.queued.saturating_sub(1);
            }
        });
    }
    // #inbox_queued(handle) — a message put in its inbox (before it is: the count never short of what is in it).
    fn inbox_queued(&self, handle: i64) {
        self.with(handle, (), |r| r.queued += 1);
    }
    // #worker_at_inbox?(handle) -> whether its thread waits on its inbox now, whatever is in it.
    fn is_at_inbox(&self, handle: i64) -> bool {
        self.with(handle, false, |r| r.at_inbox)
    }
    // #inbox_pending? -> whether a live worker has a message in its inbox it has not taken.
    fn inbox_pending(&self) -> bool {
        self.records().map.values().any(|r| r.alive() && r.queued > 0)
    }
    // #sw_parked?(reading) -> whether every live service worker waits on its inbox, which holds nothing, with nothing read
    // for it off its thread — none of `reading`, the workers a socket's or an event stream's reader pushes into.
    fn sw_parked(&self, reading: Vec<i64>) -> bool {
        self.records().map.iter().all(|(h, r)| r.kind != Kind::Service || !r.alive() || (r.idle() && !reading.contains(h)))
    }
    // #workers_parked?(reading) -> …every live worker, of any kind: what one owes it posts only as the window's steps move
    // it on — a timer the window's clock brings due, a message a step sends it.
    fn workers_parked(&self, reading: Vec<i64>) -> bool {
        self.records().map.iter().all(|(h, r)| !r.alive() || (r.idle() && !reading.contains(h)))
    }
    // #workers_caught_up? -> whether every live worker has run what it was posted, or leaves the window's ticks unanswered
    // (`lagging`).
    fn workers_caught_up(&self) -> bool {
        self.records().map.values().all(|r| !r.alive() || r.idle() || (r.lagging && r.ticks > 0))
    }
    // #worker_idle_to(handle, window) -> where a quiet poll of its inbox moves its clock to (`Record::idle_to`).
    fn worker_idle_to(&self, handle: i64, window: f64) -> f64 {
        self.with(handle, window, |r| r.idle_to(window))
    }
    // #worker_timers_pending? -> whether a worker not asked to stop has a timer set.
    fn worker_timers_pending(&self) -> bool {
        self.records().map.values().any(Record::timers_due)
    }
    // #worker_next_timer -> the ms until the soonest of them, -1 for none.
    fn worker_next_timer(&self) -> f64 {
        self.records().map.values().filter(|r| r.timers_due()).filter_map(|r| r.next_timer).reduce(f64::min).unwrap_or(-1.0)
    }
    // #sw_next_timer_at -> the soonest time, on the window's clock, a live service worker has a timer set for; nil for none.
    fn sw_next_timer_at(&self) -> Option<f64> {
        self.records().map.values().filter(|r| r.kind == Kind::Service && r.alive()).filter_map(|r| r.next_timer_at).reduce(f64::min)
    }

    // ── The lockstep ──
    // #worker_asked(handle) — asked something whose sender's step waits on it: due at once, taken at the time it was asked.
    fn worker_asked(&self, handle: i64) {
        self.with(handle, (), |r| r.asked = true);
    }
    // #lockstep_next_at(window) -> the soonest time, on the window's clock (now `window`), a worker in the lockstep is due at;
    // nil for none.
    fn lockstep_next_at(&self, window: f64) -> Option<f64> {
        self.records().map.values_mut().filter_map(|r| r.due_at(window)).reduce(f64::min)
    }
    // #lockstep_due(now) -> the workers due by `now`, each to be ticked — behind what it was asked, which the tick's answer
    // covers.
    fn lockstep_due(&self, now: f64) -> Vec<i64> {
        let mut records = self.records();
        let mut due = Vec::new();
        for (handle, r) in &mut records.map {
            if r.due_at(now).is_some_and(|at| at <= now) {
                r.ticks += 1;
                r.asked = false;
                due.push(*handle);
            }
        }
        due
    }
    // #lockstep_await(handles, ago) — the ticks those were sent, at a pass of the window's that began `ago` seconds ago,
    // waited for: each one that does not answer in time (`Record::deadline`) left lagging — but one blocked meanwhile on
    // another worker's answer, which waits on the window, counted as answered — then every worker an answer let go on
    // (`resuming`) waited for, until it waits again. With the GVL released: the workers' threads run meanwhile.
    // An interrupt of the waiting thread (Thread#raise, Timeout, a signal) ends the wait at once: Ruby's unblocking function
    // flags it and wakes the condition variable (`interrupted`), the ticks not answered by then left as they are.
    fn lockstep_await(&self, handles: Vec<i64>, ago: f64) -> Result<(), magnus::Error> {
        let start = Instant::now().checked_sub(Duration::from_secs_f64(ago.max(0.0))).unwrap_or_else(Instant::now);
        let cancel = AtomicBool::new(false);
        crate::gvl::without_gvl_interruptibly(&|| self.interrupted(&cancel), || self.lockstep_wait(handles, start, &cancel))
    }
    // Ruby interrupts a thread that waits with the GVL released (gvl.rs `without_gvl_interruptibly`): `cancel` set, and
    // every wait on the records or the outbox woken to read it.
    pub(crate) fn interrupted(&self, cancel: &AtomicBool) {
        cancel.store(true, Ordering::Release);
        // (…under each lock, so a waiter between its check and its wait cannot miss the wakeup)
        drop(self.records());
        self.stirred.notify_all();
        drop(self.outbox.lock());
        self.outbox_posted.notify_all();
    }
    fn lockstep_wait(&self, handles: Vec<i64>, start: Instant, cancel: &AtomicBool) {
        let cancelled = || cancel.load(Ordering::Acquire);
        {
            let mut records = self.records();
            for handle in handles {
                if cancelled() {
                    return;
                }
                let answered = loop {
                    if cancelled() {
                        return;
                    }
                    let Some(r) = records.map.get_mut(&handle) else { break false };
                    if !r.alive() {
                        break false;
                    }
                    if r.blocked > 0 {
                        break true;
                    }
                    if r.ticks == 0 {
                        break true;
                    }
                    let left = r.deadline(start).saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break false;
                    }
                    records = self.stirred.wait_timeout(records, left.min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
                };
                if let Some(r) = records.map.get_mut(&handle) {
                    r.lagging = !answered;
                }
            }
            loop {
                if cancelled() {
                    return;
                }
                let now = Instant::now();
                let waiting = records.map.values().filter(|r| r.resuming && !r.lagging && r.alive()).map(|r| r.deadline(start)).filter(|d| *d > now).min();
                let Some(deadline) = waiting else { break };
                records = self.stirred.wait_timeout(records, (deadline - now).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
            }
        }
    }
    // #resuming? -> whether a worker an answer let go on is still at work on it, in the lockstep.
    fn is_resuming(&self) -> bool {
        self.records().map.values().any(|r| r.resuming && !r.lagging && r.alive())
    }
    // #awaits_worker? -> whether a worker waits in place on another worker's answer — one the window's steps bring.
    fn awaits_worker(&self) -> bool {
        self.records().map.values().any(|r| r.blocked > 0)
    }

    // ── Handle Fetch's waits in place ──
    // #worker_blocked(handle, fetch_id) — worker `handle`'s thread waits in place for another worker's answer to
    // `fetch_id` (a main script, a sync XHR): blocked meanwhile, its timers unable to run, no worker the window's steps
    // wait on; #worker_unblocked(handle) — …no more.
    fn worker_blocked(&self, handle: i64, fetch_id: i64) {
        self.stir(handle, (), |r| {
            r.blocked += 1;
            r.resuming = false;
            r.awaiting = Some(fetch_id);
        });
    }
    fn worker_unblocked(&self, handle: i64) {
        self.stir(handle, (), |r| {
            r.awaiting = None;
            r.activating = None;
            r.blocked = r.blocked.saturating_sub(1);
        });
    }
    // #worker_awaits_activation(handle, sw) — …or for service worker `sw`'s activation, its main script's hop being into
    // that worker's scope (Handle Fetch: "wait for activeWorker's state to become activated"): blocked the same, until
    // #worker_unblocked.
    fn worker_awaits_activation(&self, handle: i64, sw: i64) {
        self.stir(handle, (), |r| {
            r.blocked += 1;
            r.resuming = false;
            r.activating = Some(sw);
        });
    }
    // #activation_out(sw) — service worker `sw` is activated, at a step of the window's: every worker waiting on it let go
    // on (`resuming`), which the window's next step waits for — its script fetched and run at the time the activation
    // came, before the window's time goes past it.
    fn activation_out(&self, sw: i64) {
        let mut records = self.records();
        for r in records.map.values_mut() {
            if r.activating == Some(sw) {
                r.resuming = true;
            }
        }
        drop(records);
        self.stirred.notify_all();
    }
    // #await_resumed(handle, seconds) -> whether worker `handle` was let go on (`resuming`), its thread waiting at most
    // `seconds` for it with the GVL released.
    fn await_resumed(&self, handle: i64, seconds: f64) -> Result<bool, magnus::Error> {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        crate::gvl::without_gvl(|| {
            let mut records = self.records();
            loop {
                if records.map.get(&handle).is_none_or(|r| r.resuming) {
                    return true;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return false;
                }
                records = self.stirred.wait_timeout(records, left).unwrap_or_else(PoisonError::into_inner).0;
            }
        })
    }
    // #resume_awaiting(fetch_id) — the answer to `fetch_id` is out: the worker waiting on it let go on (`resuming`), which a
    // step of the window's waits for.
    fn resume_awaiting(&self, fetch_id: i64) {
        let mut records = self.records();
        for r in records.map.values_mut() {
            if r.awaiting == Some(fetch_id) {
                r.resuming = true;
            }
        }
        drop(records);
        self.stirred.notify_all();
    }
    // #wait_begin(worker, fetch_id, stops_window, by_window) — a thread waits in place for `worker`'s answer to
    // `fetch_id`: a window's (`by_window`) — whose event loop, where the wait holds it up (`stops_window`), runs nothing
    // meanwhile: the worker's time runs on for it, to its next timer at once, until its answer is out — or a worker's.
    fn wait_begin(&self, worker: i64, fetch_id: i64, stops_window: bool, by_window: bool) {
        if !by_window {
            return;
        }
        self.stir(worker, (), |r| {
            r.awaited += 1;
            if stops_window {
                r.answering.insert(fetch_id);
            }
        });
    }
    // #wait_spent(worker, fetch_id, answered) -> the worker's time spent on it so far, from when it took the request — to its
    // answer where that is out (`answered`); nil before it took it.
    fn wait_spent(&self, worker: i64, fetch_id: i64, answered: bool) -> Option<f64> {
        self.with(worker, None, |r| {
            let took = *r.took.get(&fetch_id)?;
            let at = if answered { r.answered.get(&fetch_id).copied().unwrap_or(r.now) } else { r.now };
            Some(at - took)
        })
    }
    // #wait_end(worker, fetch_id, timed_out, by_window) -> `[moved, follow]`: the wait over, the worker's time it took — no
    // more than `timed_out`, the wait's own timeout where that ran out (one past ANSWER_VIRTUAL_MS too: a timeout is told
    // before a give-up, `answer_wait_for_ruby`), else than ANSWER_VIRTUAL_MS, past which it gave up — and, a window's wait
    // the worker's last, the time on the window's clock its window follows it to.
    fn wait_end(&self, worker: i64, fetch_id: i64, timed_out: Option<f64>, by_window: bool) -> (f64, Option<f64>) {
        let limit = timed_out.unwrap_or(ANSWER_VIRTUAL_MS);
        self.stir(worker, (0.0, None), |r| {
            let took = r.took.remove(&fetch_id);
            let answered = r.answered.remove(&fetch_id);
            let moved = took.map_or(0.0, |t| (answered.unwrap_or(r.now) - t).clamp(0.0, limit));
            r.answering.remove(&fetch_id);
            let mut follow = None;
            if by_window {
                r.awaited = r.awaited.saturating_sub(1);
                follow = (r.awaited == 0).then_some(r.now);
            }
            (moved, follow)
        })
    }
    // #worker_stalled?(handle, reading) -> `Record::stalled`.
    fn worker_stalled(&self, handle: i64, reading: bool) -> bool {
        self.with(handle, false, |r| r.stalled(reading))
    }
    // #on_network(handle, on) / #on_network?(handle) — its thread waits on the network, its own fetch's: no hang.
    fn on_network(&self, handle: i64, on: bool) {
        self.with(handle, (), |r| r.on_network = on);
    }
    fn is_on_network(&self, handle: i64) -> bool {
        self.with(handle, false, |r| r.on_network)
    }
    // #fetch_taken(handle, fetch_id) — it took a request a thread waits on in place, at its time now: what the wait counts
    // from.
    fn fetch_taken(&self, handle: i64, fetch_id: i64) {
        self.with(handle, (), |r| {
            r.took.insert(fetch_id, r.now);
        });
    }
    // #answered_in_place(handle, fetch_id) — it answered one: its own time back on the window's; the answer's time what its
    // waiter counts to.
    fn answered_in_place(&self, handle: i64, fetch_id: i64) {
        self.stir(handle, (), |r| {
            r.answering.remove(&fetch_id);
            if r.took.contains_key(&fetch_id) {
                r.answered.insert(fetch_id, r.now);
            }
        });
    }
    // #activation_wait_begin(handle) -> its time now: a sync request waits in place for its activation (Handle Fetch), its
    // time running on for it to its next timer at once, no further than ACTIVATION_IN_PLACE_MS.
    fn activation_wait_begin(&self, handle: i64) -> f64 {
        self.with(handle, 0.0, |r| {
            r.answer_until = Some(r.now + ACTIVATION_IN_PLACE_MS);
            r.awaited += 1;
            r.answering.insert(ACTIVATION);
            r.now
        })
    }
    // #activation_wait(handle, began, reading) -> what the wait comes to at a poll: "activated", "wait",
    // "stalled" (it can do nothing more of its own), or "give up" — its thread gone, or ACTIVATION_IN_PLACE_MS of its time
    // gone since `began`.
    fn activation_wait(&self, handle: i64, began: f64, reading: bool) -> &'static str {
        self.with(handle, "give up", |r| {
            if r.activate_done {
                "activated"
            } else if !r.alive() || r.now - began >= ACTIVATION_IN_PLACE_MS {
                "give up"
            } else if r.stalled(reading) {
                "stalled"
            } else {
                "wait"
            }
        })
    }
    // #activation_wait_end(handle, began) -> [activated, the worker's time the wait took].
    fn activation_wait_end(&self, handle: i64, began: f64) -> (bool, f64) {
        self.stir(handle, (false, 0.0), |r| {
            r.answering.remove(&ACTIVATION);
            r.answer_until = None;
            r.awaited = r.awaited.saturating_sub(1);
            (r.activate_done, r.now - began)
        })
    }
    // #fetch_parked(handle, partition, request, fetch_id, realm) -> whether a controlled client's request to it is parked
    // until it activates (Handle Fetch: "If activeWorker's state is activating, wait for activeWorker's state to become
    // activated") — not where the registry of `partition` has it activated already. Decided under the records' lock, which
    // taking what is parked takes too: the activation's flush (`fetches_unparked`) comes after the registry notes it, so a
    // request is either parked before the flush takes the list, or sees the worker activated.
    fn fetch_parked(&self, handle: i64, partition: u64, request: String, fetch_id: i64, realm: i64) -> bool {
        let mut records = self.records();
        let Some(r) = records.map.get_mut(&handle) else { return false };
        if crate::sw_registry::worker_activated_for_ruby(partition, handle as u32) {
            return false;
        }
        r.parked.push((request, fetch_id, realm, None));
        true
    }
    // #parked_fetch_aborted(handle, fetch_id, realm, reason) -> whether the request a client aborted is one parked on it: the
    // reason's wire kept with it, the worker told as it takes the request.
    fn parked_fetch_aborted(&self, handle: i64, fetch_id: i64, realm: i64, reason: String) -> bool {
        self.with(handle, false, |r| {
            let Some(parked) = r.parked.iter_mut().find(|p| (p.1, p.2) == (fetch_id, realm)) else { return false };
            parked.3 = Some(reason);
            true
        })
    }
    // #fetches_unparked(handle) -> the requests parked on its activation, taken.
    fn fetches_unparked(&self, handle: i64) -> Vec<ParkedFetch> {
        self.with(handle, Vec::new(), |r| std::mem::take(&mut r.parked))
    }
    // #worker_activate_done(handle) — its `activate` event's lifetime promises settled, at its time.
    fn worker_activate_done(&self, handle: i64) {
        self.stir(handle, (), |r| r.activate_done = true);
    }

    // ── What it owes ──
    // #worker_posted(handle) — a plain message posted to it, which it may answer; #worker_posts_answered(handles) — one
    // answered by each.
    fn worker_posted(&self, handle: i64) {
        self.with(handle, (), |r| r.in_flight += 1);
    }
    pub(crate) fn worker_posts_answered(&self, handles: Vec<i64>) {
        let mut records = self.records();
        for handle in handles {
            if let Some(r) = records.map.get_mut(&handle) {
                r.in_flight = r.in_flight.saturating_sub(1);
            }
        }
    }
    // #bc_listen(handle, name, delta) — its BroadcastChannels of `name`, `delta` more of them; #bc_listening?(handle, name)
    // -> whether it has one.
    fn bc_listen(&self, handle: i64, name: String, delta: i64) {
        self.with(handle, (), |r| *r.channels.entry(name).or_default() += delta);
    }
    fn bc_listening(&self, handle: i64, name: String) -> bool {
        self.with(handle, false, |r| r.channels.get(&name).is_some_and(|n| *n > 0))
    }
    // #broadcast_receivers(name, except) -> [handles, asked]: the workers a BroadcastChannel post to `name` is relayed to
    // — every one whose thread has not ended (one still booting among them: its inbox is there, and its thread will
    // drain it; one ended never would), but `except`, the worker that posted it — in the order they were made, each
    // owing the host the reply it sends once it has taken it (`BROADCAST`: what a settle waits for). One with a channel
    // of that name is asked (`worker_asked`: due at once, taken at the time it was posted at) — not every worker of the
    // window: one idle worker beside a page whose frames chatter on a channel made each post a round trip to it —
    // `asked` whether any was. Which of its channels hear it is the worker's isolate's to say, by the post's storage
    // key (broadcast_channels.rs `receive`).
    fn broadcast_receivers(&self, name: String, except: Option<i64>) -> (Vec<i64>, bool) {
        let mut records = self.records();
        let mut asked = false;
        let mut handles = Vec::new();
        for (&handle, r) in records.map.iter_mut().filter(|(handle, r)| r.alive() && Some(**handle) != except) {
            handles.push(handle);
            if r.channels.get(&name).is_some_and(|n| *n > 0) {
                r.asked = true;
                asked = true;
            }
        }
        handles.sort_unstable();
        self.owe(crate::worker_host::BROADCAST, handles.len());
        (handles, asked)
    }
}

pub(crate) fn new_records() -> (std::sync::Mutex<Records>, Condvar) {
    (std::sync::Mutex::new(Records::default()), Condvar::new())
}

pub(crate) fn define(class: magnus::RClass) -> Result<(), magnus::Error> {
    use magnus::{method, Module};
    class.const_set("ROUND_TRIP_BUDGET", ROUND_TRIP_BUDGET)?;
    class.const_set("BOOT_GUARD", BOOT_GUARD)?;
    class.const_set("POLL_INTERVAL", POLL_INTERVAL)?;
    class.define_method("worker_new", method!(WorkerHost::worker_new, 10))?;
    class.define_method("worker_drop", method!(WorkerHost::worker_drop, 1))?;
    class.define_method("worker_unmade", method!(WorkerHost::worker_unmade, 1))?;
    class.define_method("workers_clear", method!(WorkerHost::workers_clear, 0))?;
    class.define_method("worker_kind", method!(WorkerHost::worker_kind, 1))?;
    class.define_method("worker_identity", method!(WorkerHost::worker_identity, 9))?;
    class.define_method("worker_script_policy", method!(WorkerHost::worker_script_policy, 4))?;
    class.define_method("worker_reporting", method!(WorkerHost::worker_reporting, 1))?;
    class.define_method("worker_csp", method!(WorkerHost::worker_csp, 1))?;
    class.define_method("worker_csp_checked", method!(WorkerHost::worker_csp_checked, 2))?;
    class.define_method("worker_csp_check", method!(WorkerHost::worker_csp_check, 1))?;
    class.define_method("worker_module_csp_check", method!(WorkerHost::worker_module_csp_check, 1))?;
    class.define_method("worker_referrer_policy", method!(WorkerHost::worker_referrer_policy, 1))?;
    class.define_method("worker_module_policy", method!(WorkerHost::worker_module_policy, 1))?;
    class.define_method("worker_origin_key", method!(WorkerHost::worker_origin_key, 2))?;
    class.define_method("worker_client_origin", method!(WorkerHost::worker_client_origin, 2))?;
    class.define_method("worker_request_client", method!(WorkerHost::worker_request_client, 1))?;
    class.define_method("worker_partition", method!(WorkerHost::worker_partition, 1))?;
    class.define_method("worker_site_for_cookies", method!(WorkerHost::worker_site_for_cookies, 1))?;
    class.define_method("worker_cluster_key", method!(WorkerHost::worker_cluster_key, 1))?;
    class.define_method("worker_isolated?", method!(WorkerHost::worker_isolated, 1))?;
    class.define_method("worker_secure?", method!(WorkerHost::worker_secure, 1))?;
    class.define_method("worker_parent", method!(WorkerHost::worker_parent, 1))?;
    class.define_method("worker_url", method!(WorkerHost::worker_url, 1))?;
    class.define_method("worker_url_set", method!(WorkerHost::worker_url_set, 2))?;
    class.define_method("worker_epoch", method!(WorkerHost::worker_epoch, 1))?;
    class.define_method("worker_ended", method!(WorkerHost::worker_ended, 1))?;
    class.define_method("worker_script_began", method!(WorkerHost::worker_script_began, 1))?;
    class.define_method("worker_ran_for", method!(WorkerHost::worker_ran_for, 1))?;
    class.define_method("worker_alive?", method!(WorkerHost::worker_alive, 1))?;
    class.define_method("worker_gone?", method!(WorkerHost::worker_gone, 1))?;
    class.define_method("worker_stop", method!(WorkerHost::worker_stop, 1))?;
    class.define_method("worker_stopping?", method!(WorkerHost::worker_stopping, 1))?;
    class.define_method("worker_clock_step", method!(WorkerHost::worker_clock_step, 3))?;
    class.define_method("worker_now", method!(WorkerHost::worker_now, 1))?;
    class.define_method("worker_timers_left", method!(WorkerHost::worker_timers_left, 3))?;
    class.define_method("worker_at_inbox", method!(WorkerHost::worker_at_inbox, 1))?;
    class.define_method("worker_idle_to", method!(WorkerHost::worker_idle_to, 2))?;
    class.define_method("worker_off_inbox", method!(WorkerHost::worker_off_inbox, 2))?;
    class.define_method("inbox_queued", method!(WorkerHost::inbox_queued, 1))?;
    class.define_method("worker_at_inbox?", method!(WorkerHost::is_at_inbox, 1))?;
    class.define_method("inbox_pending?", method!(WorkerHost::inbox_pending, 0))?;
    class.define_method("sw_parked?", method!(WorkerHost::sw_parked, 1))?;
    class.define_method("workers_caught_up?", method!(WorkerHost::workers_caught_up, 0))?;
    class.define_method("workers_parked?", method!(WorkerHost::workers_parked, 1))?;
    class.define_method("worker_timers_pending?", method!(WorkerHost::worker_timers_pending, 0))?;
    class.define_method("worker_next_timer", method!(WorkerHost::worker_next_timer, 0))?;
    class.define_method("sw_next_timer_at", method!(WorkerHost::sw_next_timer_at, 0))?;
    class.define_method("worker_asked", method!(WorkerHost::worker_asked, 1))?;
    class.define_method("lockstep_next_at", method!(WorkerHost::lockstep_next_at, 1))?;
    class.define_method("lockstep_due", method!(WorkerHost::lockstep_due, 1))?;
    class.define_method("lockstep_await", method!(WorkerHost::lockstep_await, 2))?;
    class.define_method("resuming?", method!(WorkerHost::is_resuming, 0))?;
    class.define_method("awaits_worker?", method!(WorkerHost::awaits_worker, 0))?;
    class.define_method("worker_blocked", method!(WorkerHost::worker_blocked, 2))?;
    class.define_method("worker_unblocked", method!(WorkerHost::worker_unblocked, 1))?;
    class.define_method("resume_awaiting", method!(WorkerHost::resume_awaiting, 1))?;
    class.define_method("worker_awaits_activation", method!(WorkerHost::worker_awaits_activation, 2))?;
    class.define_method("activation_out", method!(WorkerHost::activation_out, 1))?;
    class.define_method("await_resumed", method!(WorkerHost::await_resumed, 2))?;
    class.define_method("worker_thread_started", method!(WorkerHost::worker_thread_started, 1))?;
    class.define_method("await_thread_started", method!(WorkerHost::await_thread_started, 2))?;
    class.define_method("wait_begin", method!(WorkerHost::wait_begin, 4))?;
    class.define_method("wait_spent", method!(WorkerHost::wait_spent, 3))?;
    class.define_method("wait_end", method!(WorkerHost::wait_end, 4))?;
    class.define_method("worker_stalled?", method!(WorkerHost::worker_stalled, 2))?;
    class.define_method("on_network", method!(WorkerHost::on_network, 2))?;
    class.define_method("on_network?", method!(WorkerHost::is_on_network, 1))?;
    class.define_method("fetch_taken", method!(WorkerHost::fetch_taken, 2))?;
    class.define_method("answered_in_place", method!(WorkerHost::answered_in_place, 2))?;
    class.define_method("activation_wait_begin", method!(WorkerHost::activation_wait_begin, 1))?;
    class.define_method("activation_wait", method!(WorkerHost::activation_wait, 3))?;
    class.define_method("activation_wait_end", method!(WorkerHost::activation_wait_end, 2))?;
    class.define_method("fetch_parked", method!(WorkerHost::fetch_parked, 5))?;
    class.define_method("parked_fetch_aborted", method!(WorkerHost::parked_fetch_aborted, 4))?;
    class.define_method("fetches_unparked", method!(WorkerHost::fetches_unparked, 1))?;
    class.define_method("worker_activate_done", method!(WorkerHost::worker_activate_done, 1))?;
    class.define_method("worker_posted", method!(WorkerHost::worker_posted, 1))?;
    class.define_method("worker_posts_answered", method!(WorkerHost::worker_posts_answered, 1))?;
    class.define_method("bc_listen", method!(WorkerHost::bc_listen, 3))?;
    class.define_method("bc_listening?", method!(WorkerHost::bc_listening, 2))?;
    class.define_method("broadcast_receivers", method!(WorkerHost::broadcast_receivers, 2))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_with(kind: &str) -> WorkerHost {
        let host = WorkerHost::new(String::new());
        host.worker_new(1, kind.into(), None, 0, "https://a.test/w.js".into(), 100.0, 100.0, 0.0, 0.0, 0.0);
        host
    }

    #[test]
    fn a_worker_s_clock_follows_the_window_s_and_goes_back_only_with_it() {
        let host = host_with("dedicated");
        // (…made at a time ahead of the window's clock as the host read it: no going back to that read)
        host.worker_new(2, "dedicated".into(), None, 0, "u".into(), 120.0, 100.0, 0.0, 0.0, 0.0);
        assert_eq!(host.worker_clock_step(2, 100.0, 100.0), 0.0);
        assert_eq!(host.worker_now(2), Some(120.0));
        assert_eq!(host.worker_clock_step(1, 150.0, 150.0), 50.0);
        assert_eq!(host.worker_clock_step(1, 120.0, 150.0), 0.0);
        assert_eq!(host.worker_now(1), Some(150.0));
        // (…the window's clock back — a refused context reset's new isolate — takes it back)
        assert_eq!(host.worker_clock_step(1, 10.0, 10.0), 0.0);
        assert_eq!(host.worker_now(1), Some(10.0));
        assert_eq!(host.worker_clock_step(9, 10.0, 10.0), 0.0);
    }

    #[test]
    fn a_worker_is_due_in_the_lockstep_at_its_timer_or_at_once_where_asked() {
        let host = host_with("dedicated");
        // (…booting, due at the time it was made)
        assert_eq!(host.lockstep_next_at(100.0), Some(100.0));
        host.worker_timers_left(1, 30.0, 0);
        assert_eq!(host.lockstep_next_at(100.0), Some(130.0));
        assert!(host.lockstep_due(120.0).is_empty());
        host.worker_asked(1);
        assert_eq!(host.lockstep_next_at(120.0), Some(120.0));
        assert_eq!(host.lockstep_due(120.0), vec![1]);
        // (…the tick covers what it was asked)
        assert_eq!(host.lockstep_next_at(120.0), Some(130.0));
        host.worker_timers_left(1, -1.0, 1);
        assert_eq!(host.lockstep_next_at(120.0), None);
    }

    #[test]
    fn a_lagging_worker_is_back_in_the_lockstep_once_it_answers() {
        let host = host_with("dedicated");
        host.worker_timers_left(1, 0.0, 0);
        assert_eq!(host.lockstep_due(100.0), vec![1]);
        assert_eq!(host.lockstep_due(100.0), vec![1]);
        assert!(!host.workers_caught_up());
        host.with(1, (), |r| r.lagging = true);
        assert!(host.workers_caught_up());
        assert_eq!(host.lockstep_next_at(100.0), None);
        // (…each of them: the answer to an earlier tick is none to the last)
        host.worker_timers_left(1, 0.0, 1);
        assert_eq!(host.lockstep_next_at(100.0), None);
        host.worker_timers_left(1, 0.0, 1);
        assert_eq!(host.lockstep_next_at(100.0), Some(100.0));
    }

    #[test]
    fn a_blocked_worker_is_no_worker_the_lockstep_waits_on() {
        let host = host_with("dedicated");
        host.worker_blocked(1, 5);
        assert!(host.awaits_worker());
        assert_eq!(host.lockstep_next_at(100.0), None);
        host.resume_awaiting(5);
        assert!(host.is_resuming());
        host.worker_unblocked(1);
        assert!(!host.awaits_worker());
        host.worker_at_inbox(1);
        assert!(!host.is_resuming());
        host.worker_thread_started(1);
        assert!(host.with(1, false, |r| r.thread_started));
        // (…and one waiting on a service worker's activation let go on by that one's alone)
        host.worker_awaits_activation(1, 7);
        host.activation_out(8);
        assert!(!host.is_resuming());
        host.activation_out(7);
        assert!(host.is_resuming());
        host.worker_unblocked(1);
        assert!(!host.awaits_worker());
    }

    #[test]
    fn a_wait_in_place_counts_the_worker_s_time_from_its_take_to_its_answer() {
        let host = host_with("service");
        host.wait_begin(1, 7, true, true);
        assert_eq!(host.wait_spent(1, 7, false), None);
        host.fetch_taken(1, 7);
        host.worker_timers_left(1, 40.0, 0);
        // (…its time runs on to its next timer at once while the window waits inside its script)
        assert_eq!(host.worker_at_inbox(1), 0.0);
        assert_eq!(host.worker_idle_to(1, 100.0), 140.0);
        host.worker_clock_step(1, 140.0, 100.0);
        host.answered_in_place(1, 7);
        host.worker_clock_step(1, 200.0, 200.0);
        assert_eq!(host.wait_spent(1, 7, true), Some(40.0));
        assert_eq!(host.wait_end(1, 7, Some(30.0), true), (30.0, Some(200.0)));
        assert_eq!(host.worker_idle_to(1, 250.0), 250.0);
    }

    #[test]
    fn an_activation_wait_runs_the_worker_on_no_further_than_it_lets_it() {
        let host = host_with("service");
        let began = host.activation_wait_begin(1);
        host.worker_timers_left(1, 5000.0, 0);
        assert_eq!(host.worker_idle_to(1, 100.0), 100.0 + ACTIVATION_IN_PLACE_MS);
        assert_eq!(host.activation_wait(1, began, false), "wait");
        host.worker_clock_step(1, 100.0 + ACTIVATION_IN_PLACE_MS, 100.0);
        assert_eq!(host.activation_wait(1, began, false), "give up");
        host.worker_activate_done(1);
        assert_eq!(host.activation_wait(1, began, false), "activated");
        assert_eq!(host.activation_wait_end(1, began), (true, ACTIVATION_IN_PLACE_MS));
        assert_eq!(host.with(1, 0, |r| r.awaited), 0);
    }

    #[test]
    fn a_stalled_worker_has_no_timer_and_nothing_to_read() {
        let host = host_with("service");
        host.worker_at_inbox(1);
        assert!(!host.worker_stalled(1, false));
        host.worker_timers_left(1, -1.0, 0);
        assert!(host.worker_stalled(1, false));
        assert!(host.sw_parked(vec![]));
        assert!(!host.worker_stalled(1, true));
        assert!(!host.sw_parked(vec![1]));
        // (…a message in its inbox, or its thread off it, is work)
        host.inbox_queued(1);
        assert!(!host.worker_stalled(1, false) && host.inbox_pending() && !host.sw_parked(vec![]));
        host.worker_off_inbox(1, true);
        assert!(!host.inbox_pending());
        assert!(!host.worker_stalled(1, false));
    }

    #[test]
    fn a_dropped_worker_hands_back_what_it_owes_and_reads_as_stopping() {
        let host = host_with("dedicated");
        host.worker_posted(1);
        host.worker_posted(1);
        host.worker_posts_answered(vec![1, 3]);
        assert!(!host.worker_stopping(1));
        assert!(host.fetch_parked(1, u64::MAX, "{}".into(), 4, 0));
        assert!(host.fetch_parked(1, u64::MAX, "{}".into(), 4, 7));
        assert!(host.parked_fetch_aborted(1, 4, 7, "why".into()));
        assert!(!host.parked_fetch_aborted(1, 5, 0, "why".into()));
        assert_eq!(host.worker_drop(1), Some(("dedicated", 1, vec![("{}".to_owned(), 4, 0, None), ("{}".to_owned(), 4, 7, Some("why".to_owned()))], vec![])));
        assert!(host.worker_stopping(1));
        assert_eq!(host.worker_drop(1), None);
        assert!(!host.fetch_parked(1, u64::MAX, "{}".into(), 5, 0));
    }

    #[test]
    fn a_dropped_worker_hands_back_the_workers_it_made_and_makes_no_more() {
        let host = host_with("dedicated");
        let nested = |handle, parent| host.worker_new(handle, "dedicated".into(), Some(parent), 0, "u".into(), 0.0, 0.0, 0.0, 0.0, 0.0);
        assert!(nested(2, 1) && nested(3, 2));
        assert_eq!(host.worker_drop(1).map(|gone| gone.3), Some(vec![2]));
        assert!(!nested(4, 1));
        assert_eq!(host.worker_drop(4), None);
        assert_eq!(host.worker_drop(2).map(|gone| gone.3), Some(vec![3]));
    }

    #[test]
    fn a_lockstep_wait_gives_up_on_a_worker_ended() {
        let host = host_with("dedicated");
        // (…its thread ended: no tick of it answered, the wait over at once)
        host.worker_ended(1);
        let began = Instant::now();
        host.lockstep_wait(vec![1], began, &AtomicBool::new(false));
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(host.with(1, false, |r| r.lagging));
    }

    #[test]
    fn a_lockstep_wait_ends_as_the_worker_answers_its_tick() {
        let host = std::sync::Arc::new(host_with("dedicated"));
        host.worker_script_began(1);
        assert_eq!(host.lockstep_due(100.0), vec![1]);
        let worker = std::sync::Arc::clone(&host);
        let answering = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            worker.worker_timers_left(1, -1.0, 1);
        });
        let began = Instant::now();
        host.lockstep_wait(vec![1], began, &AtomicBool::new(false));
        answering.join().unwrap();
        assert!(began.elapsed() < Duration::from_millis(ROUND_TRIP_BUDGET as u64 * 1000));
        assert!(!host.with(1, true, |r| r.lagging));
    }

    #[test]
    fn a_lockstep_wait_ends_as_it_is_cancelled() {
        let host = std::sync::Arc::new(host_with("dedicated"));
        host.worker_script_began(1);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let (h, c) = (std::sync::Arc::clone(&host), std::sync::Arc::clone(&cancel));
        let interrupting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            c.store(true, Ordering::Release);
            drop(h.records());
            h.stirred.notify_all();
        });
        let began = Instant::now();
        host.lockstep_wait(vec![1], began, &cancel);
        interrupting.join().unwrap();
        assert!(began.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn a_worker_s_identity_outlives_its_record_until_the_reset() {
        let host = host_with("dedicated");
        host.worker_identity(1, "https://a.test".into(), None, Some("https://a.test".into()), None, String::new(), false, true, (String::new(), None, None));
        host.worker_drop(1);
        assert_eq!(host.worker_partition(1).as_deref(), Some("https://a.test"));
        assert_eq!(host.worker_site_for_cookies(1), Some((None,)));
        // (…a service worker keeps none; a nested worker its parent's, none of an opaque origin's creator)
        let identity = |handle, kind: &str, parent, site: Option<&str>, creator_key: &str| {
            host.worker_new(handle, kind.into(), parent, 0, "u".into(), 0.0, 0.0, 0.0, 0.0, 0.0);
            host.worker_identity(handle, String::new(), site.map(Into::into), Some(creator_key.into()), None, String::new(), false, true, (String::new(), None, None));
            host.worker_site_for_cookies(handle)
        };
        assert_eq!(identity(2, "service", None, Some("x"), "https://a.test"), None);
        assert_eq!(identity(3, "dedicated", None, Some("x"), "https://a.test"), Some((Some("x".into()),)));
        assert_eq!(identity(4, "dedicated", Some(3), None, "https://a.test"), Some((Some("x".into()),)));
        assert_eq!(identity(5, "dedicated", Some(3), None, &crate::realm_location::opaque_origin_key("t".into())), Some((None,)));
        host.workers_clear();
        assert_eq!(host.worker_partition(1), None);
    }

    #[test]
    fn the_soonest_timer_is_of_the_workers_not_stopping() {
        let host = host_with("service");
        host.worker_new(2, "dedicated".into(), Some(1), 0, "u".into(), 0.0, 0.0, 0.0, 0.0, 0.0);
        host.worker_timers_left(1, 20.0, 0);
        host.worker_timers_left(2, 10.0, 0);
        assert_eq!(host.worker_next_timer(), 10.0);
        assert_eq!(host.sw_next_timer_at(), Some(120.0));
        host.worker_stop(2);
        assert_eq!(host.worker_next_timer(), 20.0);
        host.worker_ended(1);
        assert!(!host.worker_timers_pending());
        assert_eq!(host.sw_next_timer_at(), None);
    }
}
