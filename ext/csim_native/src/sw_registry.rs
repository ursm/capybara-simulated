// Service workers' registrations (Service Workers §2.2), one registry for the process: each driver browsing session's
// its own partition, holding its registrations and the service workers they are made of — each registration, and each
// client, of a storage key (Storage "obtain a storage key": its origin and the top-level site of the environment that
// made it, `site`), which every lookup a client or a navigation makes is of: a registration a third-party frame of a
// site made is none a first-party document of that site sees, nor one under another top-level site.
//
// A registration is named by a number, and the registration MAP names it by its scope: from a Register job's first
// step until an unregister takes it out of the map — which leaves the registration itself in place, its versions
// running for the clients still using it, until it is cleared. Each holds its versions (the installing, waiting and
// active worker, each a worker's handle), whether a Register job made it (one only its updateViaCache mode was set on
// is the job's, not yet a registration a client sees), its updateViaCache mode and its navigation preload state
// ({enabled, header value}, which survives an update) — and, for the host, the worker it routes a navigation to
// (`serving`: its active worker once that is activated, until it dies) and the one it parks a fetch on while it
// activates (`activating`). A worker is its script's URL, its type, its state, the registration it is a version of —
// and, once a Register or Update job made it its registration's installing worker, where its lifecycle stands
// (`Lifecycle`): which step it takes next, and what of its own phases the worker has finished.
//
// The host reads it to route a navigation to its controller and to settle claims, every realm's registration and
// ServiceWorker objects read it — one registration seen alike wherever a client looks at it.

use rustc_hash::FxHashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use magnus::{IntoValue, IntoValueFromNative, Ruby, Value};

use crate::dom::RealmArena;

// The `realm` of a job no client asked for (Soft Update's: its job's client null).
const NO_CLIENT: i64 = i64::MIN;
// SW "stale": a registration a day past its last update check.
const STALE_AFTER_MS: f64 = 86_400_000.0;

#[derive(Default)]
pub(crate) struct Registration {
    id: u32,
    site: String,
    scope: String,
    mapped: bool,
    registered: bool,
    installing: Option<u32>,
    waiting: Option<u32>,
    active: Option<u32>,
    activating: Option<u32>,
    serving: Option<u32>,
    settings: Settings,
    // Its last update check time (ms), none before the first: a day past it, it is stale.
    last_update_check: Option<f64>,
    // Whether a Soft Update of it is coming, which a worker of its times (`soft_update_later`).
    soft_update_coming: bool,
}

// What a registration's objects read of it whether the map holds it or not: its updateViaCache mode, none before a job
// committed one, and its navigation preload state (the enabled flag, and the header value where one was set).
#[derive(Default)]
struct Settings {
    update_via_cache: Option<String>,
    preload_enabled: bool,
    preload_header: Option<String>,
}

impl Settings {
    fn preload(&self) -> (bool, String) {
        (self.preload_enabled, self.preload_header.clone().unwrap_or_else(|| "true".to_owned()))
    }
}

impl Registration {
    fn versions(&self) -> [Option<u32>; 3] {
        [self.installing, self.waiting, self.active]
    }
    // …its workers, each once, the installing one first.
    fn workers(&self) -> Vec<u32> {
        let mut handles = Vec::new();
        for h in self.versions().into_iter().flatten() {
            if !handles.contains(&h) {
                handles.push(h);
            }
        }
        handles
    }
    fn slot(&mut self, slot: &str) -> Option<&mut Option<u32>> {
        match slot {
            "installing" => Some(&mut self.installing),
            "waiting" => Some(&mut self.waiting),
            "active" => Some(&mut self.active),
            _ => None,
        }
    }
}

struct Worker {
    // (…the top-level site of the storage key it is of: its registration's, its job's as it is spawned)
    site: String,
    script_url: String,
    script_type: String,
    state: String,
    registration: u32,
    lifecycle: Lifecycle,
    // Its script resource map, as an update is judged by it: kept as long as it can be its registration's newest worker,
    // whether its thread is still there or not — let go of as it goes redundant.
    resources: crate::service_worker::ScriptResources,
    // What its isolate made known as it ran, from its own thread: whether it has a `fetch` listener (none known until
    // its initial evaluation ran), whether it added Static Routing rules (which route a request with no fetch listener),
    // and whether its thread is gone — reaped, or ended on its own (a raise).
    fetch: Option<bool>,
    router: bool,
    life: crate::worker_records::Liveness,
    // …and what holds it, set as it runs: `skipWaiting()` called, the extendable message events whose `waitUntil`
    // promises are not all settled, the messages queued to it it has not finished dispatching, and the fetch events it
    // took and has not answered.
    skip_waiting: bool,
    extensions: u32,
    messages: u32,
    fetches: Vec<(i64, i32)>,
    // …and, for the host, whether its next lifecycle step is queued as a task, what a step it took waits for ("install",
    // "activation", "try_activate"), and whether its activating step retired the worker it replaces already.
    step_queued: bool,
    waits: Option<&'static str>,
    retired_outgoing: bool,
    // …and where its own isolate is in its lifecycle events, its thread's to move (`Own`).
    own: Own,
}

// Where a service worker's isolate is in its own lifecycle events (run_worker): its script not run yet; run, waiting for
// the host's Install to reach it; its `install` event's lifetime promises pending; installed, waiting for the host's
// Activate step; its `activate` event's pending; or done — activated, its install failed, or its thread gone. Its thread
// fires each event as the host's step reaches it, and the outcome — every `waitUntil` promise settled, and whether any
// rejected — is the marker the host's step waits on (Service Workers "Install": a rejected one fails the version;
// "Activate": activated regardless).
#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum Own {
    #[default]
    Evaluating,
    Installation,
    Install,
    Activation,
    Activate,
    Done,
}

impl Worker {
    // Whether a request is worth routing to it: one with a `fetch` listener, or not known to have none, or with rules.
    fn intercepts(&self) -> bool {
        self.fetch != Some(false) || self.router
    }
    // Whether it has events pending that extend its lifetime — a message it has not finished, an unsettled `waitUntil` of
    // one, a fetch event unanswered — none for one whose thread is gone.
    fn extended(&self) -> bool {
        !self.life.ended() && (self.extensions > 0 || self.messages > 0 || !self.fetches.is_empty())
    }
    // …or a lifecycle event of its own: its install event's, from its job's end until the step its outcome makes is
    // taken, or its activate event's, from its activating step until its activated one — none for one waiting at Try
    // Activate.
    fn lifecycle_pending(&self) -> bool {
        !self.life.ended() && matches!(self.lifecycle.step, Step::UpdateFound | Step::Installed | Step::Activated)
    }
}

// A version's way from installing to activated (Service Workers §8 Install, Try Activate, Activate), one step at a
// time — each a task of its own, so an observer sees every state between. The worker's isolate runs its install and
// activate events (run_worker): a step that waits on one waits for its marker — whether every install `waitUntil`
// fulfilled (`installed`), and that every activate one settled (`activate_settled`), which the step after it makes the
// worker `activated` by.
#[derive(Default)]
struct Lifecycle {
    step: Step,
    installed: Option<bool>,
    activate_settled: bool,
    activated: bool,
}
impl Lifecycle {
    // The phase of the worker's own its next step waits for, none where that ended — or no step waits for one.
    fn awaits(&self) -> Option<&'static str> {
        match self.step {
            Step::Installed if self.installed.is_none() => Some("install"),
            Step::Activated if !self.activate_settled => Some("activate"),
            _ => None,
        }
    }
}

#[derive(Default, PartialEq)]
enum Step {
    // Not yet installing (a worker spawned, its job not finished), or done.
    #[default]
    Idle,
    UpdateFound,
    Installed,
    Activating,
    Activated,
}

// A Register, Update or Unregister job (Service Workers §8 "Create Job"), queued at its scope until the jobs before it
// there have finished: what it asks — the script (an Update job's: its registration's newest worker's, as update() found
// it), the updateViaCache mode (none for an Update job's) and the worker type — and, for the host running it, the origin
// key of the client that asked. As it runs: its run's place among the
// tasks queued (none where it is not queued), the registration Update found (0 for none yet), what it waits for, the
// worker its script is byte-checked against, and whether its promises settled.
pub(crate) struct Job {
    id: u32,
    kind: String,
    site: String,
    scope: String,
    script_url: String,
    update_via_cache: Option<String>,
    script_type: String,
    registration: u32,
    creator_key: String,
    // (…the URL its client refers by and the referrer policy of its policy container, '' for none — a Soft Update's, of no
    // client: what its script's requests refer by, and its worker's module graph is fetched under where its script's
    // response names none)
    client_referrer: String,
    client_policy: &'static str,
    // (…the number of what its client's CSP list checks its script by: csp.rs `RequestCheck`)
    client_csp: Option<u64>,
    queued: Option<u32>,
    waits: Option<JobWait>,
    against: u32,
    settled: bool,
}

// What a running job waits for: its worker's script to evaluate, then — its promises resolved — that worker's install
// to end (Install finishes the job only then, so a job behind it at the scope waits it out: update-not-allowed "from
// client succeeds while installing", register-wait-forever-in-install-worker).
#[derive(Clone, Copy, PartialEq)]
enum JobWait {
    Evaluation(u32),
    Install(u32),
}

// How a job settled: the registration a Register or Update job resolves with, the error it rejects with (its name and
// message), whether an Unregister job unregistered one.
#[derive(Default)]
struct Outcome {
    registration: u32,
    error: Option<(&'static str, String)>,
    unregistered: bool,
}

// A service worker client (Service Workers §2.3): a window, frame or worker of the session — its id, URL, type
// ("window", "worker", "sharedworker"), frame type, origin (its document's, which an about:blank one inherits; none for
// one the host could not tell) and the worker controlling it — and whether it is execution ready: a navigation's reserved
// client is a record before its document is (`reserve_client_for_ruby`), none of `matchAll`'s, which `Clients.get`
// waits on until its document commits — the client then — or the navigation makes none (`forget_client_for_ruby`).
pub(crate) struct Client {
    id: String,
    ready: bool,
    // (…the realm it is, by its number in the session — its window's and that window's realm's, a worker client's the
    // negative of its handle: `realm_key`)
    owner: i64,
    site: String,
    url: String,
    kind: String,
    frame_type: String,
    origin: Option<String>,
    controller: Option<u32>,
    // (…when it was last focused, by the count of `Partition::focuses`, 0 for never)
    focused_at: u64,
}

#[derive(Default)]
struct Partition {
    registrations: Vec<Registration>,
    // (…the settings of one cleared, by its number: a realm's object of it outlives it)
    cleared: FxHashMap<u32, Settings>,
    workers: FxHashMap<u32, Worker>,
    jobs: Vec<Job>,
    // (…in the order they were made: Query Service Worker Client Objects lists them so)
    clients: Vec<Client>,
    // (…what counts as focused: the realms of each window's focus chain — navigables.rs `focus_chain`, by session
    // number — and the window that has the system focus, the session's active one)
    focus: FxHashMap<u32, Vec<i64>>,
    active_window: u32,
    // (…and how many times it has moved)
    focuses: u64,
    // `WindowClient.navigate()`s a worker asked of a window's client, each `[worker, client, URL, its number]`, for
    // that window to take as its next navigation intent (it rebuilds the realm, which the delivery cannot do mid-drain).
    client_navs: FxHashMap<u32, Vec<(u32, String, String, i64)>>,
    // The registrations unregistered whose Clear Registration waits — until no client is using one and none of its
    // versions has an event pending — and whether a frame's navigation parked on an activating registration (the
    // engine keeps the frames: frame_navigation.rs `takeSwDeferredFrames`), which a settled registration replays.
    uninstalling: Vec<u32>,
    navs_deferred: bool,
    // (…the jobs' runs, numbered as they are queued)
    jobs_queued: u32,
}

impl Partition {
    // Update Worker State: the worker `handle` in `state` — whether that is a change, which every realm is to be told.
    fn set_state(&mut self, handle: u32, state: &str) -> bool {
        let Some(w) = self.workers.get_mut(&handle) else { return false };
        if state == "redundant" {
            w.waits = None;
            w.resources = Default::default();
        }
        let changed = w.state != state;
        state.clone_into(&mut w.state);
        changed
    }
    // The registration `id`, which a Register job made: one made earlier only to hold its job's updateViaCache mode takes
    // its place in the registration order now, as the registration it then becomes.
    fn register(&mut self, id: u32) -> &mut Registration {
        let list = &mut self.registrations;
        let mut i = list.iter().position(|r| r.id == id).expect("a registration of the partition");
        if !list[i].registered {
            let r = list.remove(i);
            list.push(r);
            i = list.len() - 1;
            list[i].registered = true;
        }
        &mut list[i]
    }
    // The registration the map holds at `scope`, of top-level site `site` (its storage key's: the scope its origin).
    fn mapped(&mut self, site: &str, scope: &str) -> Option<&mut Registration> {
        self.registrations.iter_mut().find(|r| r.mapped && r.site == site && r.scope == scope)
    }
    fn by_id(&mut self, id: u32) -> Option<&mut Registration> {
        self.registrations.iter_mut().find(|r| r.id == id)
    }
    fn settings(&mut self, id: u32) -> Option<&mut Settings> {
        self.registrations.iter_mut().find(|r| r.id == id).map(|r| &mut r.settings).or_else(|| self.cleared.get_mut(&id))
    }
    // Clear Registration: the registration at `i` of the list gone, its settings kept. Its workers.
    fn clear(&mut self, i: usize) -> Vec<u32> {
        let r = self.registrations.remove(i);
        let workers = r.workers();
        self.cleared.insert(r.id, r.settings);
        workers
    }
    // …the one a Register job made there: its number, 0 for none.
    fn registered_at(&mut self, site: &str, scope: &str) -> u32 {
        self.mapped(site, scope).filter(|r| r.registered).map_or(0, |r| r.id)
    }
    // The top-level site of the storage key the worker `handle`'s registration is of — the clients it sees, controls and
    // claims that key's alone — none for a worker of none.
    fn worker_site(&self, handle: u32) -> Option<&str> {
        self.workers.get(&handle).map(|w| w.site.as_str())
    }
}

#[derive(Default)]
struct Registry {
    partitions: FxHashMap<u64, Partition>,
    next_partition: u64,
    next_registration: u32,
    next_job: u32,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

fn lock() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Registry {
    fn partition(&mut self, partition: u64) -> &mut Partition {
        self.partitions.entry(partition).or_default()
    }
    // …one already made: none for a session gone (a reap or a read after it ended makes it no partition again).
    fn existing(&mut self, partition: u64) -> Option<&mut Partition> {
        self.partitions.get_mut(&partition)
    }
    // The registration the map holds at `scope`, made (and mapped) where it holds none.
    fn at(&mut self, partition: u64, site: &str, scope: &str) -> &mut Registration {
        let id = match self.partition(partition).mapped(site, scope).map(|r| r.id) {
            Some(id) => id,
            None => {
                self.next_registration += 1;
                let id = self.next_registration;
                let registration = Registration { id, site: site.to_owned(), scope: scope.to_owned(), mapped: true, ..Registration::default() };
                self.partition(partition).registrations.push(registration);
                id
            }
        };
        self.partition(partition).by_id(id).expect("just found or made")
    }
    // …which a Register job made: one made earlier only to hold its job's updateViaCache mode takes its place in the
    // registration order now, as the registration it then becomes (the job of one that failed left it behind).
    fn registered(&mut self, partition: u64, site: &str, scope: &str) -> &mut Registration {
        let id = self.at(partition, site, scope).id;
        self.partition(partition).register(id)
    }
}

// ── A realm's number in the session ──
// A window's realms are numbered by its isolate (a worker client's realm the negative of its handle); the session's
// number for one is its window's number times WINDOW_SPAN past it — the first window's its own — so what is kept of a
// realm here (a client's, a pending fetch's, a port's holder's) says which window to deliver to. A realm number is
// within ±WINDOW_SPAN / 2 (an isolate's contexts and a session's worker handles are counted far below 2³⁹), and a
// session has fewer than 2²³ windows (i64 holds 2²³ spans): the product neither overflows nor reaches the next span.
const WINDOW_SPAN: i64 = 1 << 40;
pub(crate) fn realm_key_for_ruby(window: u32, realm: i64) -> i64 {
    debug_assert!(window < 1 << 23, "window {window} past the 2^23 a realm's session number holds");
    debug_assert!(realm.abs() < WINDOW_SPAN / 2, "realm {realm} past the span of a window");
    i64::from(window) * WINDOW_SPAN + realm
}
// …and `[window, realm]` a number names.
pub(crate) fn realm_owner_for_ruby(key: i64) -> (u32, i64) {
    let window = (key + WINDOW_SPAN / 2).div_euclid(WINDOW_SPAN);
    (u32::try_from(window).unwrap_or(0), key - window * WINDOW_SPAN)
}

// ── For the host ──
// A new browsing session's partition.
pub(crate) fn partition_new_for_ruby() -> u64 {
    let mut reg = lock();
    reg.next_partition += 1;
    reg.next_partition
}
// A session's registrations and workers gone (its storage cleared, or the session ended).
pub(crate) fn clear_for_ruby(partition: u64) {
    lock().partitions.remove(&partition);
}
// Whether `partition` holds any registration or job — none, and no navigation or fetch has one to match, nor is a
// worker's work waiting (what a navigation asks before it works out the storage key it would match by, and another
// window before it steps the host's work).
pub(crate) fn any_for_ruby(partition: u64) -> bool {
    lock().existing(partition).is_some_and(|p| !p.registrations.is_empty() || !p.jobs.is_empty())
}
// Every registration the map of `partition` holds, in the order made: `[scope, registered, activating, serving, id,
// top-level site]`, a handle nil for none.
#[allow(clippy::type_complexity)]
pub(crate) fn registrations_for_ruby(partition: u64) -> Vec<(String, bool, Option<u32>, Option<u32>, u32, String)> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    p.registrations.iter().filter(|r| r.mapped).map(|r| (r.scope.clone(), r.registered, r.activating, r.serving, r.id, r.site.clone())).collect()
}
// The registration `id`'s versions, `[installing, waiting, active]` — none for a registration gone.
pub(crate) fn versions(partition: u64, id: u32) -> (Option<u32>, Option<u32>, Option<u32>) {
    let [installing, waiting, active] = lock().existing(partition).and_then(|p| p.by_id(id)).map_or([None; 3], |r| r.versions());
    (installing, waiting, active)
}
// A service worker of the session, spawned: its script's URL, type and bytes, 'parsed' until its registration holds it.
// (…its liveness the host's record's of it, `host` the window's that runs it: worker_records.rs `Liveness`)
#[allow(clippy::too_many_arguments)]
pub(crate) fn worker_new_for_ruby(partition: u64, handle: u32, site: String, script_url: String, script_type: String, script: magnus::RString, registration: u32, host: &crate::worker_host::WorkerHost) {
    worker_new_living(partition, handle, site, script_url, script_type, crate::fetch_rules::ruby_bytes(script), registration, host.liveness(i64::from(handle)));
}
#[cfg(test)]
fn worker_new(partition: u64, handle: u32, site: String, script_url: String, script_type: String, script: Vec<u8>, registration: u32) {
    worker_new_living(partition, handle, site, script_url, script_type, script, registration, Default::default());
}
#[allow(clippy::too_many_arguments)]
fn worker_new_living(partition: u64, handle: u32, site: String, script_url: String, script_type: String, script: Vec<u8>, registration: u32, life: crate::worker_records::Liveness) {
    ANY_WORKER.store(true, std::sync::atomic::Ordering::Release);
    let worker = Worker {
        site,
        script_url,
        script_type,
        state: "parsed".to_owned(),
        registration,
        lifecycle: Lifecycle::default(),
        resources: crate::service_worker::ScriptResources { script, imports: Vec::new() },
        fetch: None,
        router: false,
        life,
        skip_waiting: false,
        extensions: 0,
        messages: 0,
        fetches: Vec::new(),
        step_queued: false,
        waits: None,
        retired_outgoing: false,
        own: Own::Evaluating,
    };
    lock().partition(partition).workers.insert(handle, worker);
}
// …a script it imported as it evaluated, its bytes (`ScriptResources`): the worker's own thread's to say, any time.
pub(crate) fn note_import(partition: u64, handle: u32, url: String, body: Vec<u8>) {
    if let Some(w) = lock().existing(partition).and_then(|p| p.workers.get_mut(&handle)) {
        if w.state != "redundant" {
            w.resources.note_import(url, body);
        }
    }
}
// …a module's, for the host, which fetches a module worker's graph.
pub(crate) fn note_import_for_ruby(partition: u64, handle: u32, url: String, body: magnus::RString) {
    note_import(partition, handle, url, crate::fetch_rules::ruby_bytes(body));
}
// The worker `handle`: `[script URL, type, state, registration]`, none for one it has let go.
pub(crate) fn worker(partition: u64, handle: u32) -> Option<(String, String, String, u32)> {
    let mut reg = lock();
    let w = reg.existing(partition)?.workers.get(&handle)?;
    Some((w.script_url.clone(), w.script_type.clone(), w.state.clone(), w.registration))
}
// …whether it has a `fetch` listener, as its script's evaluation left it — and that it added router rules, from its own
// thread as it does: what `Worker::intercepts` reads. (Whether its thread is gone is its liveness cell's: worker_records.rs
// `Liveness`.)
pub(crate) fn set_worker_fetch_for_ruby(partition: u64, handle: u32, on: bool) {
    if let Some(w) = lock().existing(partition).and_then(|p| p.workers.get_mut(&handle)) {
        w.fetch = Some(on);
    }
}
pub(crate) fn note_router_rules(partition: u64, handle: u32) {
    if let Some(w) = lock().existing(partition).and_then(|p| p.workers.get_mut(&handle)) {
        w.router = true;
    }
}
// …whether its thread is there to answer: none reaped it, nor did it end on its own.
pub(crate) fn worker_live_for_ruby(partition: u64, handle: u32) -> bool {
    lock().existing(partition).and_then(|p| p.workers.get(&handle)).is_some_and(|w| !w.life.ended())
}
// …a hold of it set or let go, from whichever thread (`what` "skip_waiting": it called `skipWaiting()`; "extended": one
// more extendable message event's `waitUntil` promises pending, `on`, or one fewer; "message": a message queued to it,
// `on`, or one it finished dispatching): whether it has none of those holds left — a release that may let a successor
// activate — or, of `skipWaiting()`, whether it is a waiting worker, for which the host is about to take Try Activate.
pub(crate) fn hold_for_ruby(partition: u64, handle: u32, what: String, on: bool) -> bool {
    let mut reg = lock();
    let Some(w) = reg.existing(partition).and_then(|p| p.workers.get_mut(&handle)) else { return what != "skip_waiting" };
    match what.as_str() {
        "skip_waiting" => {
            w.skip_waiting = on;
            return w.state == "installed";
        }
        "extended" if on => w.extensions += 1,
        "extended" => w.extensions = w.extensions.saturating_sub(1),
        "message" if on => w.messages += 1,
        "message" => w.messages = w.messages.saturating_sub(1),
        _ => {}
    }
    w.extensions == 0 && w.messages == 0 && w.fetches.is_empty()
}
// …a fetch event of a realm's it took (`on`), or answered, or a request gave up on: where that is the last hold let go and a
// worker waits at Try Activate or a registration to clear, whether to try them again — which most fetch events' ends have no
// one for, this path every controlled request's.
pub(crate) fn fetch_event_for_ruby(partition: u64, handle: u32, realm: i64, fetch: i32, on: bool) -> bool {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return false };
    let Some(w) = p.workers.get_mut(&handle) else { return false };
    if on {
        w.fetches.push((realm, fetch));
        return false;
    }
    let Some(at) = w.fetches.iter().position(|e| *e == (realm, fetch)) else { return false };
    w.fetches.swap_remove(at);
    let released = w.extensions == 0 && w.messages == 0 && w.fetches.is_empty();
    released && (!p.uninstalling.is_empty() || p.workers.values().any(|w| w.waits == Some("try_activate")))
}
// …whether `clients.claim()` is its to call: an active worker, activating or activated (§4.3.4).
pub(crate) fn may_claim_for_ruby(partition: u64, handle: u32) -> bool {
    lock().existing(partition).and_then(|p| p.workers.get(&handle)).is_some_and(|w| matches!(w.state.as_str(), "activating" | "activated"))
}
// …whether its own activation finished (its step "activated").
pub(crate) fn worker_activated_for_ruby(partition: u64, handle: u32) -> bool {
    lock().existing(partition).and_then(|p| p.workers.get(&handle)).is_some_and(|w| w.lifecycle.activated)
}
// …its state moved to `state`: whether that is a change. A redundant one waits for no step any more.
pub(crate) fn set_worker_state_for_ruby(partition: u64, handle: u32, state: String) -> bool {
    lock().existing(partition).is_some_and(|p| p.set_state(handle, &state))
}
// ── The clients ──
// A client noted: its record, made — or, one with its id, refreshed in its place (a client keeps its creation order, and
// its URL: its creation URL, which a document's `history.pushState` leaves — Chrome 158 measured). Its
// controller — the environment's active service worker (Service Workers §2.5) — is the one it was created with
// (`controller`, 0 none: HTML "create and initialize a Document object", a worker's "run a worker" — whose main script's
// fetch may end at another worker's), and from then on the registry's alone to change (a claim, Activate's replacement); a
// refresh carries none (nil) and keeps it. Whether that made a navigation's reserved client execution ready: what
// `Clients.get` of it waits for.
#[allow(clippy::too_many_arguments)]
pub(crate) fn note_client_for_ruby(
    partition: u64,
    id: String,
    owner: i64,
    site: String,
    url: String,
    kind: String,
    frame_type: String,
    origin: Option<String>,
    controller: Option<u32>,
) -> bool {
    let mut reg = lock();
    let clients = &mut reg.partition(partition).clients;
    let client = Client { id, ready: true, owner, site, url, kind, frame_type, origin, controller: controller.filter(|&h| h != 0), focused_at: 0 };
    match clients.iter_mut().find(|c| c.id == client.id) {
        Some(c) => {
            let kept = if c.ready && controller.is_none() { c.controller } else { None };
            let was = std::mem::replace(c, client);
            c.controller = c.controller.or(kept);
            c.focused_at = was.focused_at;
            if was.ready {
                c.url = was.url;
            }
            !was.ready
        }
        None => {
            clients.push(client);
            false
        }
    }
}
// The controller of the client `id` — the worker, and whether it intercepts its requests (it has a `fetch` listener or
// router rules: `Worker::intercepts`) — none for none, or for a client that is none.
pub(crate) fn client_controller_of(partition: u64, id: &str) -> Option<(u32, bool)> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let handle = p.clients.iter().find(|c| c.id == id && c.ready)?.controller?;
    Some((handle, p.workers.get(&handle).is_some_and(Worker::intercepts)))
}
// ── For the bindings ──
// Whether the process has made a service worker at all: until it has, no client has a controller, and a client's read of
// it (every request's) takes no lock.
static ANY_WORKER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "swController", controller_op);
    crate::dom::register(scope, ns, "swClientFacts", client_facts_op);
    crate::dom::register(scope, ns, "swCreationURL", creation_url_op);
}
// __dom.swClientFacts(created) -> what the calling realm's environment is as a service-worker client, the engine's: `[creation
// URL, frame type, origin, top-level site of its storage key]` — its document's URL as it stands (HTML: the creation URL,
// which history.pushState leaves), its navigable's frame type (navigables.rs `client_frame_type`), its document's origin,
// its partition — null for an opaque origin's, which is no client (Service Workers: a client of an opaque origin has no
// storage key a registration is of). Asked as its document is created (`created`) and as it begins loading, where one
// created so was asked of already: null too (one no navigation created — an initial about:blank, a `javascript:` URL's
// result — is a client from its load).
fn client_facts_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let created = args.get(0).is_true();
    let arena = crate::dom::realm(scope, cid);
    let reported = arena.realm_state_mut(cid).is_some_and(|s| std::mem::replace(&mut s.client_reported, created));
    let origin = arena.location.origin().to_owned();
    if origin == "null" || (reported && !created) {
        return rv.set_null();
    }
    let url = arena.location.href().to_owned();
    let frame_type = arena.client_frame_type(cid);
    let site = crate::blob_rules::partition_site(arena, cid);
    let items: Vec<v8::Local<v8::Value>> =
        [url.as_str(), frame_type, origin.as_str(), site.as_str()].iter().filter_map(|s| v8::String::new(scope, s).map(Into::into)).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.swCreationURL() -> the creation URL of the calling realm's client, as the registry keeps it from its first report
// (history.pushState leaves it) — what its `ready` matches a registration by (Service Workers §3.4.4) — undefined where
// it is no client.
fn creation_url_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let Some(id) = arena.realm_state(cid).and_then(|s| s.identity.sw_client()) else { return };
    let url = lock().existing(arena.sw_registry).and_then(|p| p.clients.iter().find(|c| c.id == id && c.ready).map(|c| c.url.clone()));
    if let Some(s) = url.and_then(|u| v8::String::new(scope, &u)) {
        rv.set(s.into());
    }
}
// __dom.swController(routing) -> the handle of the worker that controls the calling realm's client — its
// `navigator.serviceWorker.controller`, the controller a worker it makes inherits — 0 for none; `routing`, of one that
// intercepts its requests alone (a controller with no `fetch` listener and no router rules answers none: Handle Fetch
// skips it), what a request of its goes to. The registry's (`client_controller_of`), read as it is asked.
fn controller_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if !ANY_WORKER.load(std::sync::atomic::Ordering::Acquire) {
        return rv.set_uint32(0);
    }
    let routing = args.get(0).is_true();
    let cid = crate::dom::realm_id(scope);
    rv.set_uint32(controller_of(crate::dom::realm(scope, cid), cid, routing));
}
// …realm `cid`'s.
pub(crate) fn controller_of(arena: &RealmArena, cid: i32, routing: bool) -> u32 {
    let controller = arena.realm_state(cid).and_then(|s| s.identity.sw_client()).and_then(|id| client_controller_of(arena.sw_registry, id));
    controller.filter(|c| c.1 || !routing).map_or(0, |c| c.0)
}
// A navigation's reserved client (Service Workers "Handle Fetch": the request's reserved client, an environment whose
// execution ready flag is unset) noted as its request reaches a service worker: a record of its id, its URL, its
// top-level site, its origin and its navigable's frame type, not execution ready — controlled by none, using no registration — where it is none
// already.
pub(crate) fn reserve_client_for_ruby(partition: u64, id: String, site: String, url: String, origin: Option<String>, frame_type: String) {
    let mut reg = lock();
    let clients = &mut reg.partition(partition).clients;
    if clients.iter().all(|c| c.id != id) {
        let kind = "window".to_owned();
        clients.push(Client { id, ready: false, owner: 0, site, url, kind, frame_type, origin, controller: None, focused_at: 0 });
    }
}
// clients.claim() of the worker `handle` at `scope` (Service Workers §4.3.4): each client of its storage key whose longest
// matching registration is that one — of every registration whose lifecycle has an active worker, active or still
// activating (a claim is valid from "activating": comparing against the active ones alone lets a shorter scope's claim
// seize a client a longer one matches, claim-not-using-registration), as the registry knows them — controlled by it,
// "Match Service Worker Registration given storage key and client's creation URL". The realms of those whose controller
// that changed (by their session number), each to be told (Notify Controller Change).
pub(crate) fn claim_for_ruby(partition: u64, handle: u32, scope: String) -> Vec<i64> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let Some(site) = p.worker_site(handle).map(str::to_owned) else { return Vec::new() };
    let mut scopes: Vec<String> =
        p.registrations.iter().filter(|r| r.mapped && r.site == site && (r.registered || r.activating.is_some() || r.serving.is_some())).map(|r| r.scope.clone()).collect();
    if !scopes.contains(&scope) {
        scopes.push(scope.clone());
    }
    let mut told = Vec::new();
    for c in p.clients.iter_mut().filter(|c| c.ready && c.site == site) {
        if c.controller != Some(handle) && crate::service_worker::claims(&c.url, &scope, &scopes) {
            c.controller = Some(handle);
            told.push(c.owner);
        }
    }
    told
}
// …a navigation's reserved client discarded, the navigation having committed no document of it (a download, a 204, a
// failure, a redirect to another origin's): whether there was one, not execution ready — what `Clients.get` of it waits
// for, resolving to none.
pub(crate) fn discard_reserved_client_for_ruby(partition: u64, id: String) -> bool {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return false };
    let before = p.clients.len();
    p.clients.retain(|c| c.ready || c.id != id);
    p.clients.len() != before
}
// …and gone (its context discarded): whether it was a client.
pub(crate) fn forget_client_for_ruby(partition: u64, id: String) -> bool {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return false };
    let before = p.clients.len();
    p.clients.retain(|c| c.id != id);
    p.clients.len() != before
}
// Whether `id` is a navigation's reserved client, not execution ready yet.
pub(crate) fn client_reserved(partition: u64, id: &str) -> bool {
    lock().existing(partition).is_some_and(|p| p.clients.iter().any(|c| c.id == id && !c.ready))
}
// The realm the client `id` is, by its session number (`realm_key`), nil for none.
pub(crate) fn client_owner_for_ruby(partition: u64, id: String) -> Option<i64> {
    lock().existing(partition)?.clients.iter().find(|c| c.id == id && c.ready).map(|c| c.owner)
}
// A window gone: its clients forgotten, its focus and the navigations asked of it with them — whether it had a client.
pub(crate) fn forget_window_for_ruby(partition: u64, window: u32) -> bool {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return false };
    p.focus.remove(&window);
    p.client_navs.remove(&window);
    let before = p.clients.len();
    p.clients.retain(|c| !c.ready || realm_owner_for_ruby(c.owner).0 != window);
    p.clients.len() != before
}
// A `WindowClient.navigate()` of worker `handle` for client `id`, queued for the window whose client it is: that
// window's number, nil where the client is gone.
pub(crate) fn queue_client_nav_for_ruby(partition: u64, handle: u32, id: String, url: String, nav: i64) -> Option<u32> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let window = realm_owner_for_ruby(p.clients.iter().find(|c| c.id == id && c.ready)?.owner).0;
    p.client_navs.entry(window).or_default().push((handle, id, url, nav));
    Some(window)
}
// …and whether the client it navigated, its document's origin `origin` where it landed (None for an opaque one), is one
// the worker `handle` is handed back (SW §4.2.10 `navigate(url)`: a document whose origin is not the service worker's
// resolves null) — none for a worker gone.
pub(crate) fn client_nav_visible_for_ruby(partition: u64, handle: u32, origin: Option<String>) -> bool {
    let Some(origin) = origin else { return false };
    lock().existing(partition).and_then(|p| p.workers.get(&handle)).is_some_and(|w| crate::document_init::url_origin(&w.script_url).as_deref() == Some(origin.as_str()))
}
// …whether any is queued for `window` (every window's, for none), and those queued for it, taken.
pub(crate) fn client_navs_queued_for_ruby(partition: u64, window: Option<u32>) -> bool {
    lock().existing(partition).is_some_and(|p| match window {
        Some(w) => p.client_navs.get(&w).is_some_and(|q| !q.is_empty()),
        None => p.client_navs.values().any(|q| !q.is_empty()),
    })
}
pub(crate) fn take_client_navs_for_ruby(partition: u64, window: u32) -> Vec<(u32, String, String, i64)> {
    lock().existing(partition).and_then(|p| p.client_navs.remove(&window)).unwrap_or_default()
}
// Every client, `[id, url, controller, top-level site]` each, in creation order — and what counts as focused, set: the
// realms of window `window`'s focus chain (navigables.rs `focus_chain`, by session number), and the window that has the
// system focus.
pub(crate) fn clients_for_ruby(partition: u64) -> Vec<(String, String, Option<u32>, String)> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    p.clients.iter().filter(|c| c.ready).map(|c| (c.id.clone(), c.url.clone(), c.controller, c.site.clone())).collect()
}
pub(crate) fn set_focus_for_ruby(partition: u64, window: u32, chain: Vec<i64>) {
    let mut reg = lock();
    let p = reg.partition(partition);
    p.focus.insert(window, chain);
    if window == p.active_window {
        p.note_focus();
    }
}
pub(crate) fn set_active_window_for_ruby(partition: u64, window: u32) {
    let mut reg = lock();
    let p = reg.partition(partition);
    p.active_window = window;
    p.note_focus();
}
// A client as a service worker sees it.
pub(crate) struct ClientSeen {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) kind: String,
    pub(crate) frame_type: String,
    pub(crate) controlled: bool,
    pub(crate) focused: bool,
    pub(crate) ready: bool,
}
impl ClientSeen {
    fn of(p: &Partition, c: &Client, handle: u32) -> Self {
        ClientSeen {
            id: c.id.clone(),
            url: c.url.clone(),
            kind: c.kind.clone(),
            frame_type: c.frame_type.clone(),
            controlled: c.controller == Some(handle),
            focused: p.focused(c),
            ready: c.ready,
        }
    }
}
// The client `id` as the service worker `handle` of `origin` sees it — none where it is none, or of another storage key:
// Clients are of the service worker's (Query Service Worker Client Objects filters on its origin and its top-level site;
// one whose origin is unknown is none of its). One not execution ready yet is what `Clients.get` waits on.
pub(crate) fn client(partition: u64, handle: u32, origin: &str, id: &str) -> Option<ClientSeen> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let site = p.worker_site(handle)?;
    let c = p.clients.iter().find(|c| c.id == id && c.site == site && c.origin.as_deref() == Some(origin))?;
    Some(ClientSeen::of(p, c, handle))
}
// …and Clients.matchAll(): every such client of the worker's origin — of `kind` ("all" for every one), controlled by it
// unless `include_uncontrolled` — the windows that have been focused first, the last one before the others, a window and the
// frames of it that were focused with it in creation order; the other windows next, and the workers last, in that order too.
pub(crate) fn match_clients(partition: u64, handle: u32, origin: &str, include_uncontrolled: bool, kind: &str) -> Vec<ClientSeen> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let Some(site) = p.worker_site(handle) else { return Vec::new() };
    let mut matched: Vec<&Client> = p.clients.iter().filter(|c| {
        c.ready
            && c.site == site
            && c.origin.as_deref() == Some(origin)
            && (include_uncontrolled || c.controller == Some(handle))
            && (kind == "all" || c.kind == kind)
    }).collect();
    matched.sort_by_key(|c| (std::cmp::Reverse(c.focused_at), c.kind != "window"));
    matched.into_iter().map(|c| ClientSeen::of(p, c, handle)).collect()
}
impl Partition {
    // Whether client `c` counts as focused (`WindowClient.focused`, `document.hasFocus()`): a realm of the focus chain
    // of the window that has the system focus.
    fn focused(&self, c: &Client) -> bool {
        self.focus.get(&self.active_window).is_some_and(|chain| chain.contains(&c.owner))
    }
    // The focus moved: the clients that have it now, focused last.
    fn note_focus(&mut self) {
        self.focuses += 1;
        let Some(chain) = self.focus.get(&self.active_window) else { return };
        self.clients.iter_mut().filter(|c| chain.contains(&c.owner)).for_each(|c| c.focused_at = self.focuses);
    }
}

// ── The job queues (Service Workers §8 Schedule Job, Run Job, Finish Job; the Register, Update and Unregister jobs) ──
// The jobs at a scope run one at a time, in order (the scope's job queue), each as a task of the platform's on the
// window's event loop (sw-client.js swQueueJob, which runs it back), and settle the promises waiting on it in
// every realm (swJobSettled). What runs on the network or in an isolate is the host's: the script's fetch and
// byte check, and its worker's spawn — each answered back here.
impl Partition {
    fn job(&mut self, id: u32) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }
    // The job `id`'s run queued, where it is not already.
    fn queue_job(&mut self, id: u32, out: &mut Vec<Cmd>) {
        if !self.job(id).is_some_and(|j| j.queued.is_none()) {
            return;
        }
        self.jobs_queued += 1;
        let place = self.jobs_queued;
        if let Some(j) = self.job(id) {
            j.queued = Some(place);
        }
        out.push(Cmd::QueueJob(id));
    }
    // Resolve / Reject Job Promise: every global's promises waiting on the job (an equivalent job's joined it) settled as
    // `outcome` — once.
    fn answer(&mut self, id: u32, outcome: Outcome, out: &mut Vec<Cmd>) {
        let Some(j) = self.job(id).filter(|j| !j.settled) else { return };
        j.settled = true;
        let Outcome { registration, error, unregistered } = outcome;
        let (name, message) = error.unzip();
        // (…a worker's may never be read: an uncontrolled registration's uninstall clears at once, terminating that very
        // worker — the promise dies with the isolate, like a real terminated worker's)
        out.push(Cmd::Settled(id, registration, j.scope.clone(), name, message, unregistered));
    }
    // Finish Job: the job `id` out of its queue — the next one there queued to run. Committed at once: a realm's
    // promise settles in a task after it (each realm runs its microtasks after the broadcast here), and a page's next
    // register() there finds this job gone from the queue.
    fn finish(&mut self, id: u32, out: &mut Vec<Cmd>) {
        let Some(i) = self.jobs.iter().position(|j| j.id == id) else { return };
        let scope = self.jobs.remove(i).scope;
        if let Some(next) = self.jobs.iter().find(|j| j.scope == scope).map(|j| j.id) {
            self.queue_job(next, out);
        }
    }
    // …settled as `outcome`, and finished: the finish committed first, the next job queued before the realms are told.
    fn conclude(&mut self, id: u32, outcome: Outcome, out: &mut Vec<Cmd>) {
        let mut answers = Vec::new();
        self.answer(id, outcome, &mut answers);
        self.finish(id, out);
        out.extend(answers);
    }
    // …rejected with an error `name`: "Failed to register a ServiceWorker: `what`" (or update, or unregister) — what it
    // made at its scope for its worker's view (`at`), which no version holds, none any more (Update: "If newestWorker is
    // null, then remove registration map[…]").
    fn fail(&mut self, id: u32, name: &'static str, what: &str, out: &mut Vec<Cmd>) {
        let Some(j) = self.job(id) else { return };
        let message = format!("Failed to {} a ServiceWorker: {what}", j.kind);
        let (site, scope) = (j.site.clone(), j.scope.clone());
        self.registrations.retain(|r| r.registered || !r.mapped || r.site != site || r.scope != scope);
        self.conclude(id, Outcome { error: Some((name, message)), ..Outcome::default() }, out);
    }
    // Run Job. The Unregister job: the registration the map holds at the scope out of it — its clear waiting until no
    // client is using it — whether there was one. A Register job at a scope whose newest worker already runs ITS script,
    // under the same type, finishes at once when the updateViaCache mode is unchanged too (register() resolves with the
    // same registration, its workers untouched — multiple-register); a changed mode makes it an update with that mode,
    // whose cache decisions just changed (registration-updateviacache's X-then-Y cases). An Update job rejects where the
    // map holds no registration at its scope (an unregister got there first) or that registration's newest worker runs
    // another script than the one update() found. Then the host fetches the script and byte-checks it against the newest
    // worker — where that runs the same script under the same type — (`job_fetched`).
    // (…none that is not queued: its task finding it run already, by a window that could not wait for that task: browser.rb
    // `step_sw_jobs_in_place`)
    fn run_job(&mut self, id: u32, out: &mut Vec<Cmd>) {
        let Some(j) = self.job(id).filter(|j| j.queued.is_some()) else { return };
        j.queued = None;
        let (kind, site, scope, script_url, script_type, mode) =
            (j.kind.clone(), j.site.clone(), j.scope.clone(), j.script_url.clone(), j.script_type.clone(), j.update_via_cache.clone());
        if kind == "unregister" {
            // (…Unregister's order: the promises resolved, then Try Clear Registration, then Finish Job)
            let mut clear = Vec::new();
            let unregistered = self.unregister(&site, &scope, &mut clear);
            self.answer(id, Outcome { unregistered, ..Outcome::default() }, out);
            out.extend(clear);
            return self.finish(id, out);
        }
        let registration = self.registered_at(&site, &scope);
        if kind == "update" && registration == 0 {
            return self.fail(id, "TypeError", "the registration has been unregistered.", out);
        }
        let newest = self.newest(registration);
        let script = newest.and_then(|h| self.workers.get(&h)).map(|w| (w.script_url.clone(), w.script_type.clone()));
        if kind == "update" && script.as_ref().is_some_and(|(url, _)| *url != script_url) {
            return self.fail(id, "TypeError", "the newest worker's script URL is not the one update() found.", out);
        }
        // (…no worker to compare where its thread is gone: nothing here runs one again on demand as SW's "Run Service Worker"
        // does, so a dead newest worker is an update, which is what brings the registration back)
        let dead = newest.and_then(|h| self.workers.get(&h)).is_some_and(|w| w.life.ended());
        let same_script = !dead && script.as_ref().is_some_and(|(url, ty)| *url == script_url && *ty == script_type);
        if kind == "register" && same_script {
            let current = self.mapped(&site, &scope).and_then(|r| r.settings.update_via_cache.clone());
            if mode.is_some() && current.or_else(|| Some("imports".to_owned())) == mode {
                return self.conclude(id, Outcome { registration, ..Outcome::default() }, out);
            }
        }
        if let Some(j) = self.job(id) {
            j.registration = registration;
            j.against = newest.filter(|_| same_script).unwrap_or(0);
            out.push(Cmd::Fetch(id));
        }
    }
    // Get Newest Worker: the registration `id`'s installing worker, or else its waiting one, or else its active one.
    fn newest(&mut self, id: u32) -> Option<u32> {
        let [installing, waiting, active] = self.by_id(id).map_or([None; 3], |r| r.versions());
        installing.or(waiting).or(active)
    }
    // The job `id`'s worker could not be spawned (`handle` none), or was: the job waits for its script to evaluate.
    fn job_spawned(&mut self, id: u32, handle: Option<u32>, out: &mut Vec<Cmd>) {
        match handle {
            Some(h) => {
                if let Some(j) = self.job(id) {
                    j.waits = Some(JobWait::Evaluation(h));
                }
            }
            None => self.fail(id, "TypeError", "the worker could not be started.", out),
        }
    }
    // The job waiting for `wait`, where one does.
    fn job_waiting(&self, wait: JobWait) -> Option<u32> {
        self.jobs.iter().find(|j| j.waits == Some(wait)).map(|j| j.id)
    }
    // The worker `handle`'s install ended (installed, failed, or its thread gone): the job that made it finished.
    fn install_ended(&mut self, handle: u32, out: &mut Vec<Cmd>) {
        if let Some(id) = self.job_waiting(JobWait::Install(handle)) {
            self.finish(id, out);
        }
    }
}

impl Registry {
    // The job `id`'s script fetched (`error`: "mime", "scope", "blocked", "redirect", or another failure; `changed`: its bytes differ from the
    // newest worker's): a redirect, a non-JS MIME type or a scope past the script's max scope rejects, an unchanged one
    // resolves — committing the job's mode — and a changed one runs: the client announced first (a worker may enumerate
    // its clients while its script evaluates; a worker client's the host's own record), then its worker spawned by the
    // host, of the registration the map holds at the scope, made where it holds none: not one a client sees until the worker
    // evaluates (`job_evaluated`) but the one its `self.registration` is from the first. The registration to spawn it of,
    // none for no worker.
    // (…`checked` the time, where that was an update check of the network's: the registration's last)
    fn job_fetched(&mut self, partition: u64, id: u32, error: Option<&str>, changed: bool, checked: Option<f64>, out: &mut Vec<Cmd>) -> Option<u32> {
        let p = self.existing(partition)?;
        let j = p.job(id)?;
        let (site, scope, mode, registration) = (j.site.clone(), j.scope.clone(), j.update_via_cache.clone(), j.registration);
        let register = j.kind == "register";
        if error.is_none() && checked.is_some() {
            self.at(partition, &site, &scope).last_update_check = checked;
        }
        let Some(p) = self.existing(partition) else { return None };
        match error {
            Some("mime") => p.fail(id, "SecurityError", "the script has an unsupported MIME type.", out),
            Some("blocked") => p.fail(id, "SecurityError", "the script is blocked by Content Security Policy.", out),
            Some("scope") => p.fail(id, "SecurityError", "the scope is outside the script's max scope.", out),
            // (…a registration's, Chrome's and Firefox's; an update's, where the two part, the text's: a network error, a
            // TypeError as any)
            Some("redirect") if register => p.fail(id, "SecurityError", "the script is behind a redirect, which is disallowed.", out),
            Some(_) => p.fail(id, "TypeError", "the script fetch failed.", out),
            None if !changed => {
                if let Some(mode) = mode {
                    self.at(partition, &site, &scope).settings.update_via_cache = Some(mode);
                }
                self.partition(partition).conclude(id, Outcome { registration, ..Outcome::default() }, out);
            }
            None => return Some(self.at(partition, &site, &scope).id),
        }
        None
    }
    // The job's worker `handle` evaluated its script ("Run Service Worker" gates the job): one whose evaluation failed
    // (an importScripts that 404s, a top-level throw, a script that does not parse) ended and the job rejected, with no
    // version ever visible and the registration's mode untouched (registration-updateviacache "not updated if register()
    // rejects"); one that ran Install: the registration's installing worker — a Register job's registration made now, as
    // the map holds it NOW (another job may have made it meanwhile), the job's mode committed — the job's promises
    // resolved, and the job waiting for the install to end.
    fn job_evaluated(&mut self, partition: u64, handle: u32, ok: bool, message: &str, out: &mut Vec<Cmd>) {
        let Some(p) = self.existing(partition) else { return };
        let Some(id) = p.job_waiting(JobWait::Evaluation(handle)) else { return };
        if !ok {
            out.push(Cmd::Terminate(handle));
            return p.fail(id, "TypeError", &format!("the script evaluation failed. {message}"), out);
        }
        let Some(j) = p.job(id) else { return };
        let (kind, site, scope, mode, registration) = (j.kind.clone(), j.site.clone(), j.scope.clone(), j.update_via_cache.clone(), j.registration);
        j.waits = Some(JobWait::Install(handle));
        let registration = if kind == "register" { self.registered(partition, &site, &scope).id } else { registration };
        if let Some(mode) = mode {
            self.at(partition, &site, &scope).settings.update_via_cache = Some(mode);
        }
        let p = self.partition(partition);
        p.install(registration, handle, out);
        p.answer(id, Outcome { registration, ..Outcome::default() }, out);
    }
}

// Schedule Job: a job of `kind` ("register", "update" — of the registration `registration`, of its newest worker's
// script, none for a registration with no worker: update()'s InvalidStateError — or "unregister") at `scope`, asked by
// the client `realm`, which refers by the URL `client_referrer` under its policy container's policy, `client_policy`,
// `client_csp` the check of its requests by that container's CSP list (nil none) — its number, and what the host does: its run queued where no job is before it at the scope. A job equivalent to the last one
// queued there (Register and Update jobs: the same script, type and mode; Unregister jobs: the same scope) whose promises
// have not settled is that job: its number, not to run again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn schedule_job_for_ruby(
    partition: u64,
    kind: String,
    site: String,
    scope: String,
    script_url: String,
    update_via_cache: Option<String>,
    script_type: String,
    registration: u32,
    realm: i64,
    creator_key: String,
    client_referrer: String,
    client_policy: String,
    client_csp: Option<u64>,
) -> Option<(u32, Vec<Cmd>)> {
    let mut reg = lock();
    let p = reg.partition(partition);
    // (…update() of a service worker's own, while it is installing, none either: update() step 4)
    if kind == "update" && realm < 0 && p.workers.get(&(realm.unsigned_abs() as u32)).is_some_and(|w| w.state == "installing") {
        return None;
    }
    let (script_url, script_type) = if kind == "update" {
        let w = p.newest(registration).and_then(|h| p.workers.get(&h))?;
        (w.script_url.clone(), w.script_type.clone())
    } else {
        (script_url, script_type)
    };
    let last = p.jobs.iter_mut().rev().find(|j| j.site == site && j.scope == scope);
    let runs = last.is_none();
    if let Some(last) = last.filter(|j| {
        !j.settled
            && j.kind == kind
            && (kind == "unregister" || (j.script_url == script_url && j.script_type == script_type && j.update_via_cache == update_via_cache))
    }) {
        return Some((last.id, Vec::new()));
    }
    reg.next_job += 1;
    let id = reg.next_job;
    let job = Job {
        id,
        kind,
        site,
        scope,
        script_url,
        update_via_cache,
        script_type,
        registration: 0,
        creator_key,
        client_referrer,
        client_policy: crate::url_ops::known_policy(&client_policy),
        client_csp,
        queued: None,
        waits: None,
        against: 0,
        settled: false,
    };
    let p = reg.partition(partition);
    p.jobs.push(job);
    let mut out = Vec::new();
    if runs {
        p.queue_job(id, &mut out);
    }
    Some((id, out))
}
// A Soft Update of the registration of the worker `handle` coming, the registration's: the worker that times it — its active
// one, which a worker activated before it is due takes over from (`continue_activating`).
pub(crate) fn soft_update_later_for_ruby(partition: u64, handle: u32) -> Option<u32> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let id = p.workers.get(&handle)?.registration;
    let r = p.by_id(id)?;
    r.soft_update_coming = true;
    r.active.or(Some(handle))
}
// Soft Update (Service Workers §8), which Handle Fetch runs for a non-subresource request: an Update job for the registration of
// the worker `handle`, of its newest worker's script — none for a registration with no worker, or out of the map — asked by
// no client, an equivalent one joined: what the host does.
pub(crate) fn soft_update_for_ruby(partition: u64, handle: u32) -> Vec<Cmd> {
    let scheduled = {
        let mut reg = lock();
        let Some(p) = reg.existing(partition) else { return Vec::new() };
        let Some(id) = p.workers.get(&handle).map(|w| w.registration) else { return Vec::new() };
        if let Some(r) = p.by_id(id) {
            r.soft_update_coming = false;
        }
        let Some((site, scope)) = p.mapped_scope(id) else { return Vec::new() };
        let origin = ada_url::Url::parse(&scope, None).map_or_else(|_| String::new(), |u| u.origin().to_owned());
        (id, site, scope, origin)
    };
    let (id, site, scope, origin) = scheduled;
    schedule_job_for_ruby(partition, "update".to_owned(), site, scope, String::new(), None, String::new(), id, NO_CLIENT, origin, String::new(), String::new(), None).map_or_else(Vec::new, |(_, cmds)| cmds)
}
// …and, a subresource request's, only that of a stale registration (a read every controlled request makes).
pub(crate) fn soft_update_if_stale_for_ruby(partition: u64, handle: u32, now: f64) -> Vec<Cmd> {
    let stale = {
        let mut reg = lock();
        let Some(p) = reg.existing(partition) else { return Vec::new() };
        let Some(id) = p.workers.get(&handle).map(|w| w.registration) else { return Vec::new() };
        p.by_id(id).is_some_and(|r| r.last_update_check.is_some_and(|at| now - at > STALE_AFTER_MS))
    };
    if stale { soft_update_for_ruby(partition, handle) } else { Vec::new() }
}
// The job `id` run (`swRunJob`): what the host does.
pub(crate) fn run_job_for_ruby(partition: u64, id: u32) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.run_job(id, &mut out);
    }
    out
}
// What the host needs to make a fetch of its script's (service_worker.rs `ServiceWorkerUpdate`): its URLs, its mode — the job's
// own, or its registration's, "imports" where neither says — the map of the worker it is byte-checked against, and whether
// its registration is stale at `now` (ms).
pub(crate) fn update_check(partition: u64, id: u32, now: f64) -> Option<crate::service_worker::UpdateCheck> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let j = p.job(id)?;
    let (scope, script_url, own, module, site, against) = (j.scope.clone(), j.script_url.clone(), j.update_via_cache.clone(), j.script_type == "module", j.site.clone(), j.against);
    let update_via_cache = own.or_else(|| p.mapped(&site, &scope).and_then(|r| r.settings.update_via_cache.clone())).unwrap_or_else(|| "imports".to_owned());
    let newest = p.workers.get(&against).map(|w| w.resources.clone());
    let stale = p.mapped(&site, &scope).is_some_and(|r| !r.workers().is_empty() && r.last_update_check.is_some_and(|at| now - at > STALE_AFTER_MS));
    Some(crate::service_worker::UpdateCheck { scope, script_url, update_via_cache, module, newest, stale })
}
// What the host spawns for it: `[scope, script URL, mode, type, creator key, the top-level site of its storage key, the URL
// its client refers by, its client's referrer policy, the check of its client's requests]`, nil for one finished.
#[allow(clippy::type_complexity)]
pub(crate) fn job_for_ruby(partition: u64, id: u32) -> Option<(String, String, Option<String>, String, String, String, String, &'static str, Option<u64>)> {
    let mut reg = lock();
    let j = reg.existing(partition)?.job(id)?;
    Some((j.scope.clone(), j.script_url.clone(), j.update_via_cache.clone(), j.script_type.clone(), j.creator_key.clone(), j.site.clone(), j.client_referrer.clone(), j.client_policy, j.client_csp))
}
// …its script fetched (`job_fetched`): [the registration the host spawns its worker of, nil for none, what the host does].
pub(crate) fn job_fetched_for_ruby(partition: u64, id: u32, error: Option<String>, changed: bool, checked: Option<f64>) -> (Option<u32>, Vec<Cmd>) {
    let mut out = Vec::new();
    let spawn = lock().job_fetched(partition, id, error.as_deref(), changed, checked, &mut out);
    (spawn, out)
}
// …its worker spawned, as `handle` (none where the host could not start it): what the host does.
pub(crate) fn job_spawned_for_ruby(partition: u64, id: u32, handle: Option<u32>) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.job_spawned(id, handle, &mut out);
    }
    out
}
// The worker `handle` evaluated its script (`job_evaluated`): what the host does.
pub(crate) fn job_evaluated_for_ruby(partition: u64, handle: u32, ok: bool, message: String) -> Vec<Cmd> {
    let mut out = Vec::new();
    lock().job_evaluated(partition, handle, ok, &message, &mut out);
    out
}
// The worker `handle` reaped: a job its worker owed an evaluation outcome fails with it (its worker thread posts the
// outcome before it exits, so one still owed never comes), and a job whose install it was finishes — neither may hold its
// scope's queue for good. What the host does.
pub(crate) fn job_worker_gone_for_ruby(partition: u64, handle: u32) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        if let Some(id) = p.job_waiting(JobWait::Evaluation(handle)) {
            p.fail(id, "TypeError", "the worker ended before its script evaluated.", &mut out);
        }
        p.install_ended(handle, &mut out);
    }
    out
}
// Whether a job that can run now has yet to settle its promises: what a worker answering on one may be waiting for. One
// behind another at its scope waits for that one to finish, which may be an Install no window's step is taking.
pub(crate) fn job_under_way_for_ruby(partition: u64) -> bool {
    lock().existing(partition).is_some_and(|p| p.jobs.iter().enumerate().any(|(i, j)| !j.settled && !p.jobs[..i].iter().any(|e| e.site == j.site && e.scope == j.scope)))
}
// The jobs whose run is queued, in the order queued — the outgoing page's tasks, the new page's to run.
pub(crate) fn queued_jobs_for_ruby(partition: u64) -> Vec<u32> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let mut queued: Vec<(u32, u32)> = p.jobs.iter().filter_map(|j| j.queued.map(|place| (place, j.id))).collect();
    queued.sort_unstable();
    queued.into_iter().map(|(_, id)| id).collect()
}
// The registrations a Register job made that the map holds for a client of `origin` (its storage key: an opaque one has
// none) — `[id, scope]` each, in the order made — and Match Service Worker Registration: of those, the one whose scope is
// the longest prefix of `url` (plain string starts-with on the serialized scope), nil for none.
pub(crate) fn registrations_of(partition: u64, site: &str, origin: &str) -> Vec<(u32, String)> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    of_key(p, site, origin).map(|r| (r.id, r.scope.clone())).collect()
}
pub(crate) fn match_registration(partition: u64, site: &str, origin: &str, url: &str) -> Option<(u32, String)> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let matched = of_key(p, site, origin).filter(|r| url.starts_with(&r.scope));
    matched.max_by_key(|r| r.scope.len()).map(|r| (r.id, r.scope.clone()))
}
// …of the storage key whose top-level site is `site` and whose origin is `origin`.
fn of_key<'a>(p: &'a Partition, site: &'a str, origin: &'a str) -> impl Iterator<Item = &'a Registration> {
    let same = move |scope: &str| origin != "null" && ada_url::Url::parse(scope, None).is_ok_and(|u| u.origin() == origin);
    p.registrations.iter().filter(move |r| r.mapped && r.registered && r.site == site && same(&r.scope))
}

// The worker `handle` finished a phase of its own: its install ('install', `ok` whether every `waitUntil` fulfilled) or
// its activation ('activate'). The step that waits for it is queued, a task as every step is: what the worker did to its
// clients before — a claim's `controllerchange` — is a task of theirs queued ahead of it.
pub(crate) fn phase_ended_for_ruby(partition: u64, handle: u32, phase: String, ok: bool) -> Vec<Cmd> {
    let mut out = Vec::new();
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return out };
    let Some(w) = p.workers.get_mut(&handle) else { return out };
    match phase.as_str() {
        "install" => w.lifecycle.installed = Some(ok),
        "activate" => w.lifecycle.activate_settled = true,
        _ => return out,
    }
    if w.waits == Some(phase.as_str()) {
        p.queue_step(handle, &mut out);
    }
    out
}
// The claims `clients.claim()` made (each its worker), in the order they are applied — each with the scope of the
// registration its worker serves or activates for, one whose registration left the map since claiming nothing — the
// LONGEST scope first: where nested-scope workers claim in the same drain, the deeper registration is in place before the
// shallower one runs, or a client the shallow claim transiently seized would see a spurious extra `controllerchange`.
pub(crate) fn claim_order_for_ruby(partition: u64, claims: Vec<u32>) -> Vec<(u32, String)> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let scope_of = |h: u32| p.registrations.iter().find(|r| r.mapped && (r.serving == Some(h) || r.activating == Some(h))).map(|r| r.scope.clone());
    let mut ordered: Vec<(u32, String)> = claims.into_iter().filter_map(|h| scope_of(h).map(|scope| (h, scope))).collect();
    ordered.sort_by_key(|(_, scope)| std::cmp::Reverse(scope.len()));
    ordered
}

// A service worker whose making failed before its thread ran (its spawn raised half way): its registry entry gone, as if
// never made — the job it was made for fails as Run Service Worker's failure does (Update: "If runResult is failure",
// Reject Job Promise with a TypeError and Finish Job), what the host does.
pub(crate) fn worker_unmade_for_ruby(partition: u64, handle: u32, job: Option<u32>) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.workers.remove(&handle);
        if let Some(id) = job {
            p.job_spawned(id, None, &mut out);
        }
    }
    out
}

// ── A service worker's own lifecycle events, its thread's (`Own`) ──
// Its script ran: the host's Install may reach it.
pub(crate) fn own_evaluated_for_ruby(partition: u64, handle: u32) {
    own(partition, handle, (), |w| w.own = Own::Installation);
}
// The host's step reached it with its `event` ("install" or "activate"): whether to fire it — the one it waits for, else
// none (an `activate` never fires for a version whose install failed, nor twice).
pub(crate) fn own_fire_for_ruby(partition: u64, handle: u32, event: String) -> bool {
    own(partition, handle, false, |w| {
        let next = match (w.own, event.as_str()) {
            (Own::Installation, "install") => Own::Install,
            (Own::Activation, "activate") => Own::Activate,
            _ => return false,
        };
        w.own = next;
        true
    })
}
// Its event's lifetime promises all settled, `ok` none rejected: the marker the host's step waits on, `[phase, ok]` —
// "install" (`ok` whether the version installed), "activate" — none where no event of its was pending.
pub(crate) fn own_settled_for_ruby(partition: u64, handle: u32, ok: bool) -> Option<(&'static str, bool)> {
    own(partition, handle, None, |w| match w.own {
        Own::Install => {
            w.own = if ok { Own::Activation } else { Own::Done };
            Some(("install", ok))
        }
        Own::Activate => {
            w.own = Own::Done;
            Some(("activate", true))
        }
        _ => None,
    })
}
// Its thread ended with an event of its still to come or pending, which it can never settle now: the marker that ends it
// all the same — an unfinished install a failed one, an unfinished activation activated (Service Workers "Activate"
// ignores how its event ends).
pub(crate) fn own_abandoned_for_ruby(partition: u64, handle: u32) -> Option<(&'static str, bool)> {
    own(partition, handle, None, |w| {
        let marker = match w.own {
            Own::Installation | Own::Install => ("install", false),
            Own::Activation | Own::Activate => ("activate", true),
            Own::Evaluating | Own::Done => return None,
        };
        w.own = Own::Done;
        Some(marker)
    })
}
fn own<R>(partition: u64, handle: u32, none: R, f: impl FnOnce(&mut Worker) -> R) -> R {
    match lock().existing(partition).and_then(|p| p.workers.get_mut(&handle)) {
        Some(w) => f(w),
        None => none,
    }
}

impl Partition {
    // The worker `handle`'s next lifecycle step, taken: "updatefound", "installed", "install_failed", "activating" —
    // where Try Activate lets it (`may_activate`) — or "activated"; else what it waits for: "install" or "activate"
    // (its own phase), "try_activate" (the verdict), or "done" (no step left — finished, failed, redundant, or none).
    fn advance(&mut self, handle: u32) -> &'static str {
        let may_activate = may_activate(self, handle);
        let Some(w) = self.workers.get_mut(&handle) else { return "done" };
        if w.state == "redundant" {
            w.lifecycle.step = Step::Idle;
            return "done";
        }
        let lc = &mut w.lifecycle;
        if let Some(phase) = lc.awaits() {
            return phase;
        }
        let (next, taken) = match lc.step {
            Step::Idle => return "done",
            Step::UpdateFound => (Step::Installed, "updatefound"),
            Step::Installed if lc.installed == Some(true) => (Step::Activating, "installed"),
            Step::Installed => (Step::Idle, "install_failed"),
            Step::Activating if !may_activate => return "try_activate",
            Step::Activating => (Step::Activated, "activating"),
            Step::Activated => {
                lc.activated = true;
                (Step::Idle, "activated")
            }
        };
        lc.step = next;
        taken
    }
}
// ── Try Activate and Try Clear Registration ──
// Whether the worker `handle` (the registration's outgoing active one) is used by a client: Try Activate's "no service
// worker client is using the registration" — one controlled by it, or one whose MATCHED registration is the one it
// serves, controlled or not: an unclaimed in-scope document holds the handover too. Matching by URL keeps the verdict
// deterministic — a client's controller is re-reported by realms and can read stale for a moment (the activation.https
// flake), its URL and the scope do not. (Try Clear's "using" is the controller alone: `clearable`.)
fn controls_clients(p: &Partition, handle: u32) -> bool {
    let serving = p.registrations.iter().find(|r| r.mapped && r.serving == Some(handle));
    p.clients.iter().filter(|c| c.ready).any(|c| {
        c.controller == Some(handle)
            || serving.is_some_and(|r| c.site == r.site && scope_match(p, &c.site, &c.url, false).is_some_and(|(_, m)| m == r.scope))
    })
}
// Try Activate's verdict for the worker `candidate` of its registration: no outgoing active worker to displace, or one
// not still activating (whose successor's activation is delayed) with no events pending — which holds an installed
// successor even past skipWaiting (activation.https "skipWaiting bypasses no controllee requirement": it bypasses only
// the controllee half) — and either no client using the registration or the candidate having skipped waiting.
fn may_activate(p: &Partition, candidate: u32) -> bool {
    let Some(w) = p.workers.get(&candidate) else { return false };
    let Some(outgoing) = p.registrations.iter().find(|r| r.id == w.registration).and_then(|r| r.active) else { return true };
    if outgoing == candidate {
        return true;
    }
    let held = p.workers.get(&outgoing).is_some_and(|o| o.state == "activating" || o.extended());
    !held && (w.skip_waiting || !controls_clients(p, outgoing))
}
impl Partition {
    // Try Clear Registration's verdict for the registration `id`: no client controlled by its active worker, and no
    // version with an event pending ("Service Worker Has No Pending Events") — a message's, an extendable message event's,
    // its install or activate event's.
    fn clearable(&self, id: u32) -> bool {
        let Some(r) = self.registrations.iter().find(|r| r.id == id) else { return true };
        if r.active.is_some_and(|a| self.clients.iter().any(|c| c.controller == Some(a))) {
            return false;
        }
        r.workers().iter().filter_map(|h| self.workers.get(h)).all(|w| !w.extended() && !w.lifecycle_pending())
    }
    // Try Clear Registration for each registration unregistered: one no client is using and none of whose versions has
    // an event pending cleared — it gone, its versions with it, then each worker redundant in every realm (a
    // `statechange` listener already finding the registration empty, as in Chrome), then the isolates ended. The verdict
    // is the registry's, so the clear rides the same wakeups as Try Activate: every hold-clearing transition (a client
    // gone, an extension drained, a message dispatched, a worker reaped, a step taken) tries it again.
    fn try_clear(&mut self, out: &mut Vec<Cmd>) {
        let (ready, waiting): (Vec<u32>, Vec<u32>) = std::mem::take(&mut self.uninstalling).into_iter().partition(|&id| self.clearable(id));
        self.uninstalling = waiting;
        for id in ready {
            let Some(i) = self.registrations.iter().position(|r| r.id == id) else { continue };
            let handles = self.clear(i);
            for &h in &handles {
                Self::tell_state(h, "redundant", out);
            }
            for &h in &handles {
                out.push(Cmd::Terminate(h));
            }
        }
    }
    // The Unregister job at `scope`: the registration out of the map (one made at the scope later is a new one, its mode
    // and navigation preload state its own), which every realm's registration object of it sees at once — one with no
    // version left gone at once, another's Clear Registration waiting (`try_clear`) — and a navigation parked on its
    // activation, which now never comes, replayed against the network. Whether the map held one.
    fn unregister(&mut self, site: &str, scope: &str, out: &mut Vec<Cmd>) -> bool {
        let Some(i) = self.registrations.iter().position(|r| r.mapped && r.site == site && r.scope == scope) else { return false };
        let r = &mut self.registrations[i];
        r.mapped = false;
        if r.workers().is_empty() {
            self.clear(i);
        } else {
            self.uninstalling.push(r.id);
        }
        self.try_clear(out);
        self.retry_navs(out);
        true
    }
    // The frame navigations parked on an activating registration replayed (`navs_deferred`).
    fn retry_navs(&mut self, out: &mut Vec<Cmd>) {
        if std::mem::take(&mut self.navs_deferred) {
            out.push(Cmd::RetryNavs);
        }
    }
}
// Try Clear Registration (`try_clear`): what the host does.
pub(crate) fn try_clear_for_ruby(partition: u64) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.try_clear(&mut out);
    }
    out
}
// A frame's navigation parked on an activating registration (`navs_deferred`).
pub(crate) fn defer_navigation_for_ruby(partition: u64) {
    if let Some(p) = lock().existing(partition) {
        p.navs_deferred = true;
    }
}
// …and the ones parked replayed (`retry_navs`): what the host does.
pub(crate) fn retry_navs_for_ruby(partition: u64) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.retry_navs(&mut out);
    }
    out
}
// ── Matching (Service Workers "Match Service Worker Registration") ──
// The worker a request of `url` goes to and its registration's scope: of the registrations the map holds, the one whose
// scope is the longest to cover it — its worker serving it (its active one, activated), or one activating at a scope
// as long (Activate has made it the registration's active worker: an update wins the tie over the outgoing one) whose
// thread is alive and, unless `activating`, whose activation finished.
fn scope_match<'p>(p: &'p Partition, site: &str, url: &str, activating: bool) -> Option<(u32, &'p str)> {
    let mut best: Option<(u32, &str)> = None;
    let longer = |best: &Option<(u32, &str)>, scope: &str, tie: bool| best.is_none_or(|(_, b)| scope.len() > b.len() || (tie && scope.len() == b.len()));
    for r in p.registrations.iter().filter(|r| r.mapped && r.site == site) {
        if let Some(h) = r.serving.filter(|_| url.starts_with(&r.scope) && longer(&best, &r.scope, false)) {
            best = Some((h, &r.scope));
        }
    }
    for r in p.registrations.iter().filter(|r| r.mapped && r.site == site) {
        let Some(h) = r.activating.filter(|_| url.starts_with(&r.scope) && longer(&best, &r.scope, true)) else { continue };
        if p.workers.get(&h).is_some_and(|w| !w.life.ended() && (activating || w.lifecycle.activated)) {
            best = Some((h, &r.scope));
        }
    }
    best
}
// The worker that controls what `url` names, for an environment of top-level site `site`, for the host: `mode` "served" — the registration matched, its worker as it
// stands; "navigation" — the worker a navigation to it goes to
// through its fetch event, one that intercepts and is alive; "client" — the controller of a client made at it, an
// activating worker's too (Handle Fetch sets a reserved client's active service worker before it asks whether that
// handles fetches at all, let alone waits for it); "activating" — the still-activating worker a request to it is to
// wait for, where its registration is the one matched, it intercepts and is alive. `[handle, intercepts, script URL,
// scope]`, nil for none.
pub(crate) fn match_worker_for_ruby(partition: u64, site: String, url: String, mode: String) -> Option<(u32, bool, String, String)> {
    let mut reg = lock();
    let p = reg.existing(partition)?;
    let (handle, scope) = match mode.as_str() {
        "served" => scope_match(p, &site, &url, false)?,
        "navigation" => scope_match(p, &site, &url, false).filter(|(h, _)| p.workers.get(h).is_some_and(|w| !w.life.ended() && w.intercepts()))?,
        "client" => scope_match(p, &site, &url, true).filter(|(h, _)| p.workers.get(h).is_some_and(|w| !w.life.ended()))?,
        "activating" => {
            let covering = |r: &&Registration| r.mapped && r.site == site && r.activating.is_some() && url.starts_with(&r.scope);
            let r = p.registrations.iter().filter(covering).max_by_key(|r| r.scope.len())?;
            if scope_match(p, &site, &url, false).is_some_and(|(_, s)| s.len() > r.scope.len()) {
                return None;
            }
            let h = r.activating?;
            p.workers.get(&h).filter(|w| !w.life.ended() && !w.lifecycle.activated && w.intercepts())?;
            (h, r.scope.as_str())
        }
        _ => return None,
    };
    let (intercepts, script_url) = p.workers.get(&handle).map_or((true, String::new()), |w| (w.intercepts(), w.script_url.clone()));
    Some((handle, intercepts, script_url, scope.to_owned()))
}
// The service worker controlling a dedicated or shared worker made at `url` (a worker client), for an environment of
// top-level site `site`; nil for none. One whose script URL is a real one is matched against the registrations' scopes as
// any client is ("client"), whatever its creator is doing (clients-matchall-client-types: a dedicated worker an
// out-of-scope page makes is controlled). A blob: one's URL is opaque — a UUID no scope could cover — so it takes its
// creator's live controller, `creator` (handed over at `new Worker(…)`: control usually arrives after load by
// `clients.claim()`, so one snapshotted as the realm was built is stale — clients-matchall-blob-url-worker), a shared one
// none, of no single creator. A data: one is of an opaque origin of its own, which no service worker controls
// (local-url-inherit-controller; Chrome 156 and Firefox 159 alike, measured 2026-11-02).
pub(crate) fn worker_client_controller_for_ruby(partition: u64, site: String, url: String, shared: bool, creator: u32) -> Option<u32> {
    if url.starts_with("http:") || url.starts_with("https:") {
        return match_worker_for_ruby(partition, site, url, "client".to_owned()).map(|(h, ..)| h);
    }
    (url.starts_with("blob:") && !shared && creator != 0 && worker_live_for_ruby(partition, creator)).then_some(creator)
}
// ── What the host does ──
// What a job's or a lifecycle's step makes the host do, in order — the registry's state committed first, each a Ruby
// array `[kind, *arguments]`.
#[derive(Debug, PartialEq)]
pub(crate) enum Cmd {
    // Update Worker State, at its turn: the worker in the state, every realm told where that is a change (a realm that
    // makes its ServiceWorker of the worker in a listener of an earlier one makes it in the state before, and sees its
    // `statechange`).
    State(u32, &'static str),
    // The worker's isolate ended.
    Terminate(u32),
    // The registration's `updatefound` fired, and its installing worker's install event: Install's order, a worker told
    // first, and a client's listener's message behind its install event.
    UpdateFound(u32, u32),
    // The worker activating (Update Worker State, as `State`) and its activate event fired, its own global told that
    // first — and, ahead of anything a client sends it once told it is activating, that event.
    Activate(u32),
    // A client — the realm it is, by its session number — controlled by another worker now: Notify Controller Change.
    Controller(i64),
    // The worker's next step queued as a task of the window's.
    QueueStep(u32),
    // A Soft Update of its registration coming, the worker's to time.
    SoftUpdateLater(u32),
    // The rest of the worker's step taken, once what came before it was done.
    Continue(u32),
    // The registrations unregistered tried to clear, once that was.
    TryClear,
    // Try Activate taken again for every worker waiting at it, once that was.
    TryActivate,
    // What waited for the worker's activation let go on.
    Activated(u32),
    // The frame navigations parked on an activating registration replayed.
    RetryNavs,
    // The job's run queued as a task of the window's.
    QueueJob(u32),
    // The job's script fetched.
    Fetch(u32),
    // Every realm's promises waiting on the job settled: the registration, its scope, the error's name and message,
    // whether an Unregister job unregistered one.
    Settled(u32, u32, String, Option<&'static str>, Option<String>, bool),
}

impl IntoValue for Cmd {
    fn into_value_with(self, ruby: &Ruby) -> Value {
        match self {
            Cmd::State(handle, state) => ("state", handle, state).into_value_with(ruby),
            Cmd::Terminate(handle) => ("terminate", handle).into_value_with(ruby),
            Cmd::UpdateFound(id, handle) => ("update_found", id, handle).into_value_with(ruby),
            Cmd::Activate(handle) => ("activate", handle).into_value_with(ruby),
            Cmd::Controller(owner) => ("controller", owner).into_value_with(ruby),
            Cmd::QueueStep(handle) => ("queue_step", handle).into_value_with(ruby),
            Cmd::SoftUpdateLater(handle) => ("soft_update", handle).into_value_with(ruby),
            Cmd::Continue(handle) => ("continue", handle).into_value_with(ruby),
            Cmd::TryClear => ("try_clear",).into_value_with(ruby),
            Cmd::TryActivate => ("try_activate",).into_value_with(ruby),
            Cmd::Activated(handle) => ("activated", handle).into_value_with(ruby),
            Cmd::RetryNavs => ("retry_navs",).into_value_with(ruby),
            Cmd::QueueJob(id) => ("queue_job", id).into_value_with(ruby),
            Cmd::Fetch(id) => ("fetch", id).into_value_with(ruby),
            Cmd::Settled(id, registration, scope, error, message, unregistered) => {
                ("settled", id, registration, scope, error, message, unregistered).into_value_with(ruby)
            }
        }
    }
}

// SAFETY: a Cmd holds no Ruby value.
unsafe impl IntoValueFromNative for Cmd {}

// ── The lifecycle, as the host takes its steps (Service Workers §8 Install, Try Activate, Activate) ──

impl Partition {
    fn set_version(&mut self, id: u32, slot: &str, handle: Option<u32>) {
        if let Some(s) = self.by_id(id).and_then(|r| r.slot(slot)) {
            *s = handle;
        }
        if let Some(w) = handle.and_then(|h| self.workers.get_mut(&h)) {
            w.registration = id;
        }
    }
    fn mapped_scope(&self, id: u32) -> Option<(String, String)> {
        self.registrations.iter().find(|r| r.id == id && r.mapped).map(|r| (r.site.clone(), r.scope.clone()))
    }
    // A version retired: redundant, and its isolate ended.
    fn retire(handle: u32, out: &mut Vec<Cmd>) {
        Self::tell_state(handle, "redundant", out);
        out.push(Cmd::Terminate(handle));
    }
    fn tell_state(handle: u32, state: &'static str, out: &mut Vec<Cmd>) {
        out.push(Cmd::State(handle, state));
    }
    // The worker's next step queued, where it is not already.
    fn queue_step(&mut self, handle: u32, out: &mut Vec<Cmd>) {
        if let Some(w) = self.workers.get_mut(&handle).filter(|w| !w.step_queued) {
            w.step_queued = true;
            out.push(Cmd::QueueStep(handle));
        }
    }
    // …where no phase of its own is to end first, begun by the step just taken: that queues it (`phase_ended_for_ruby`).
    fn queue_step_after_phase(&mut self, handle: u32, out: &mut Vec<Cmd>) {
        let Some(w) = self.workers.get_mut(&handle) else { return };
        w.waits = w.lifecycle.awaits();
        if w.waits.is_none() {
            self.queue_step(handle, out);
        }
    }
    // Install: the job's worker `handle` evaluated, the registration `id`'s installing worker now — superseding one
    // still installing there (an update supersedes a pending worker, NOT the active one, and a WAITING worker keeps
    // waiting until the newer one is installed: skip-waiting.https) — its lifecycle begun.
    fn install(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        let (pending, active) = self.by_id(id).map_or((None, None), |r| (r.installing, r.active));
        self.set_version(id, "installing", Some(handle));
        if let Some(p) = pending.filter(|&p| Some(p) != active && p != handle) {
            Self::retire(p, out);
        }
        if let Some(w) = self.workers.get_mut(&handle) {
            w.lifecycle.step = Step::UpdateFound;
        }
        Self::tell_state(handle, "installing", out);
        self.queue_step(handle, out);
    }
    // The worker `handle`'s next step taken — the task queued for it, or Try Activate's wait resumed — or, where it
    // waits, what for.
    fn step(&mut self, handle: u32, out: &mut Vec<Cmd>) {
        let Some(w) = self.workers.get_mut(&handle) else { return };
        w.step_queued = false;
        let id = w.registration;
        let taken = self.advance(handle);
        if let Some(w) = self.workers.get_mut(&handle) {
            w.waits = matches!(taken, "install" | "activate" | "try_activate").then_some(taken);
        }
        match taken {
            "updatefound" => {
                out.push(Cmd::UpdateFound(id, handle));
                self.queue_step_after_phase(handle, out);
            }
            "installed" => self.installed(id, handle, out),
            "install_failed" => self.install_failed(id, handle, out),
            "activating" => self.activating(id, handle, out),
            "activated" => self.activated(id, handle, out),
            _ => {}
        }
    }
    // installing → installed: the waiting worker. A version already SITTING there is retired now — per Update State
    // "installed", the previous waiting worker goes redundant the moment a newer one reaches installed (skip-waiting.https:
    // url2 redundant once url3 installs) — and, its install event no longer pending, a registration unregistered
    // meanwhile cleared, where nothing else holds it (`waitUntil`'s steps).
    fn installed(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        let (installing, waiting) = self.by_id(id).map_or((None, None), |r| (r.installing, r.waiting));
        self.set_version(id, "waiting", Some(handle));
        if installing == Some(handle) {
            self.set_version(id, "installing", None);
        }
        if let Some(old) = waiting.filter(|&w| w != handle) {
            Self::retire(old, out);
        }
        Self::tell_state(handle, "installed", out);
        self.install_ended(handle, out);
        out.push(Cmd::TryClear);
        self.queue_step(handle, out);
    }
    // …or its install failed (a rejected install `waitUntil` — Install "installFailed"): redundant without ever occupying
    // the waiting or active slot, and a registration left with no version at all leaves the map (a failed install must not
    // resurrect an unregistered scope — unregister-then-register-new-script — nor leave a phantom registration a later
    // getRegistration() would find).
    fn install_failed(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        if self.by_id(id).is_some_and(|r| r.installing == Some(handle)) {
            self.set_version(id, "installing", None);
        }
        Self::retire(handle, out);
        if let Some((site, scope)) = self.mapped_scope(id).filter(|_| self.by_id(id).is_some_and(|r| r.workers().is_empty())) {
            self.unregister(&site, &scope, out);
        } else {
            // (…one unregistered already, which only its install's event held, cleared now)
            out.push(Cmd::TryClear);
        }
        self.install_ended(handle, out);
    }
    // installed → activating, once Try Activate allows it: the one it replaces retired first (Activate's order — its
    // `statechange` seeing the registration as it was), then the rest (`continue_activating`).
    fn activating(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        let outgoing = self.by_id(id).and_then(|r| r.active).filter(|&o| o != handle);
        match outgoing {
            Some(o) => {
                if let Some(w) = self.workers.get_mut(&handle) {
                    w.retired_outgoing = true;
                }
                Self::retire(o, out);
                out.push(Cmd::Continue(handle));
            }
            None => self.continue_activating(id, handle, out),
        }
    }
    // …the active worker now — its activate event dispatched, on its own thread, ahead of anything a client sends it once
    // told it is activating (a `clients.claim()` asked then is an active worker's) — and the host told it EXISTS but is
    // still activating (Handle Fetch parks functional events against the scope until it is activated:
    // fetch-waits-for-activate), where the map still holds it. Every client using the registration takes it as its
    // controller now (Activate: Notify Controller Change) — a worker whose thread ended its active worker all the same.
    fn continue_activating(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        // (…none for one made redundant meanwhile, which no step revives)
        if self.workers.get(&handle).is_none_or(|w| w.state == "redundant") {
            return;
        }
        let waiting = self.by_id(id).and_then(|r| r.waiting);
        self.set_version(id, "active", Some(handle));
        if waiting == Some(handle) {
            self.set_version(id, "waiting", None);
        }
        out.push(Cmd::Activate(handle));
        // (…a Soft Update the worker it replaces was timing, its time gone with it)
        if self.by_id(id).is_some_and(|r| r.soft_update_coming) {
            out.push(Cmd::SoftUpdateLater(handle));
        }
        if let Some(r) = self.registrations.iter_mut().find(|r| r.id == id && r.mapped) {
            r.activating = Some(handle);
        }
        self.controllers_replaced(id, handle, out);
        self.queue_step_after_phase(handle, out);
    }
    // Activate's "for each client using registration": each one an earlier version of the registration `id` controls, not
    // one merely in its scope, controlled by the worker `handle` now.
    fn controllers_replaced(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        if !self.workers.contains_key(&handle) {
            return;
        }
        let workers = &self.workers;
        for c in self.clients.iter_mut().filter(|c| c.ready) {
            if c.controller.is_some_and(|h| h != handle && workers.get(&h).is_some_and(|w| w.registration == id)) {
                c.controller = Some(handle);
                out.push(Cmd::Controller(c.owner));
            }
        }
    }
    // …→ activated, once its activation completed: the worker serving its scope — before the state flips, a synchronous
    // `statechange` listener reading `navigator.serviceWorker.controller` already seeing the claim its activate handler
    // made — while it is still its registration's active worker and the map still holds that; a registration
    // unregistered meanwhile cleared, where nothing else holds it; and what waited for the activation let go on, the
    // registry complete.
    fn activated(&mut self, id: u32, handle: u32, out: &mut Vec<Cmd>) {
        if self.registrations.iter().any(|r| r.id == id && r.mapped && r.active == Some(handle)) {
            let r = self.register(id);
            r.serving = Some(handle);
            r.activating = None;
        }
        Self::tell_state(handle, "activated", out);
        out.push(Cmd::TryClear);
        // (…a successor Try Activate held while this one was still activating tried again: the extend lifetime promises
        // of the active worker settled, as Install's note has it — the worker's state read as the command before set it)
        out.push(Cmd::TryActivate);
        out.push(Cmd::Activated(handle));
    }
}

// The worker `handle`'s queued step taken (`swStep`): what the host does.
pub(crate) fn step_for_ruby(partition: u64, handle: u32) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        p.step(handle, &mut out);
    }
    out
}
// …the rest of its activating step, once the worker it replaces was retired.
pub(crate) fn continue_for_ruby(partition: u64, handle: u32) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition) {
        let id = p.workers.get_mut(&handle).and_then(|w| std::mem::take(&mut w.retired_outgoing).then_some(w.registration));
        if let Some(id) = id {
            p.continue_activating(id, handle, &mut out);
        }
    }
    out
}
// …a step that waits at Try Activate taken again, its holds perhaps let go — and one that has yet to come to it, its worker
// installed, taken now.
pub(crate) fn try_activate_for_ruby(partition: u64, handle: u32) -> Vec<Cmd> {
    let mut out = Vec::new();
    if let Some(p) = lock().existing(partition).filter(|p| p.workers.get(&handle).is_some_and(|w| w.waits == Some("try_activate") || (w.step_queued && w.state == "installed"))) {
        p.step(handle, &mut out);
    }
    out
}
// The workers waiting at Try Activate — each taken again in turn by the host, its effects carried out before the next is
// asked.
pub(crate) fn try_activate_waiting_for_ruby(partition: u64) -> Vec<u32> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let mut waiting: Vec<u32> = p.workers.iter().filter(|(_, w)| w.waits == Some("try_activate")).map(|(&h, _)| h).collect();
    waiting.sort_unstable();
    waiting
}
// The workers whose next step is queued — the outgoing page's tasks, the new page's to run.
pub(crate) fn queued_steps_for_ruby(partition: u64) -> Vec<u32> {
    let mut reg = lock();
    let Some(p) = reg.existing(partition) else { return Vec::new() };
    let mut queued: Vec<u32> = p.workers.iter().filter(|(_, w)| w.step_queued).map(|(&h, _)| h).collect();
    queued.sort_unstable();
    queued
}

// The registrations of a session made already (none for one gone).
fn registrations_mut(reg: &mut Registry, partition: u64) -> &mut [Registration] {
    reg.existing(partition).map_or(&mut [], |p| p.registrations.as_mut_slice())
}
// A worker gone: no registration routes a navigation to it any more — at once, from whichever thread reaped it. (Its
// record stays, for the session: a client it controlled is still matched to its registration by it, as Activate moves
// the client on.)
pub(crate) fn forget_worker_for_ruby(partition: u64, handle: u32) {
    for r in registrations_mut(&mut lock(), partition).iter_mut().filter(|r| r.serving == Some(handle)) {
        r.serving = None;
    }
}
// …and one that never reached activated activates no registration any more — forgotten on the main thread, after the
// reap (a claim it made in between still finds its scope).
pub(crate) fn forget_activating_for_ruby(partition: u64, handle: u32) {
    for r in registrations_mut(&mut lock(), partition).iter_mut().filter(|r| r.activating == Some(handle)) {
        r.activating = None;
    }
}
// The mapped registration's updateViaCache mode — nil where none was set — and setting it.
pub(crate) fn update_via_cache_for_ruby(partition: u64, site: String, scope: String) -> Option<String> {
    lock().existing(partition).and_then(|p| p.mapped(&site, &scope)).and_then(|r| r.settings.update_via_cache.clone())
}
// Its navigation preload state, `[enabled, header value]`: none where the map holds no registration there.
pub(crate) fn navigation_preload_for_ruby(partition: u64, site: String, scope: String) -> Option<(bool, String)> {
    lock().existing(partition).and_then(|p| p.mapped(&site, &scope)).map(|r| r.settings.preload())
}
// What an object of the registration `id` reads of it: `[updateViaCache mode, preload enabled, preload header value]`,
// none for no registration of the session's — and its navigation preload state set, a nil one left as it is.
pub(crate) fn registration_settings(partition: u64, id: u32) -> Option<(Option<String>, bool, String)> {
    lock().existing(partition)?.settings(id).map(|s| {
        let (enabled, header) = s.preload();
        (s.update_via_cache.clone(), enabled, header)
    })
}
pub(crate) fn set_navigation_preload(partition: u64, id: u32, enabled: Option<bool>, header: Option<String>) {
    let mut reg = lock();
    let Some(s) = reg.existing(partition).and_then(|p| p.settings(id)) else { return };
    s.preload_enabled = enabled.unwrap_or(s.preload_enabled);
    s.preload_header = header.or_else(|| s.preload_header.take());
}

#[cfg(test)]
mod tests {
    use super::*;

    // What the host's steps do to the registry, made directly.
    fn part<R>(p: u64, f: impl FnOnce(&mut Partition) -> R) -> R {
        f(lock().existing(p).expect("a partition made"))
    }
    // (…a Register job made the registration at `scope`: its number)
    fn note_registered(p: u64, scope: String) -> u32 {
        lock().registered(p, "", &scope).id
    }
    // (…the registration `id`'s installing worker, its job's worker evaluated)
    fn install(p: u64, id: u32, handle: u32) -> Vec<Cmd> {
        let mut out = Vec::new();
        part(p, |q| q.install(id, handle, &mut out));
        out
    }
    fn number_at(p: u64, site: String, scope: String) -> u32 {
        lock().existing(p).map_or(0, |q| q.registered_at(&site, &scope))
    }
    // (…the Unregister job at `scope`: whether the map held one)
    fn unregister(p: u64, scope: String) -> (bool, Vec<Cmd>) {
        let mut out = Vec::new();
        let had = part(p, |q| q.unregister("", &scope, &mut out));
        (had, out)
    }
    fn set_update_via_cache(p: u64, scope: String, mode: String) {
        lock().at(p, "", &scope).settings.update_via_cache = Some(mode);
    }
    fn set_version(p: u64, id: u32, slot: String, handle: Option<u32>) {
        part(p, |q| q.set_version(id, &slot, handle));
    }
    fn begin_lifecycle(p: u64, handle: u32) {
        part(p, |q| q.workers.get_mut(&handle).expect("a worker made").lifecycle.step = Step::UpdateFound);
    }
    fn advance(p: u64, handle: u32) -> &'static str {
        part(p, |q| q.advance(handle))
    }
    fn awaits_activation(p: u64, handle: u32) -> bool {
        part(p, |q| q.workers.get(&handle).is_some_and(|w| w.lifecycle.step == Step::Activating))
    }
    fn note_activating(p: u64, scope: String, handle: u32) {
        lock().at(p, "", &scope).activating = Some(handle);
    }
    fn activated(p: u64, scope: String, handle: u32) {
        let mut reg = lock();
        let r = reg.registered(p, "", &scope);
        r.serving = Some(handle);
        r.activating = None;
    }

    // A client `navigate()` landed in is handed back where its document's origin is the worker's — whatever the client's
    // URL was before — and not where it is another's, an opaque one (a sandbox's), or the worker is gone.
    #[test]
    fn a_navigated_client_is_visible_where_it_landed_in_the_workers_origin() {
        let p = partition_new_for_ruby();
        worker_new(p, 4, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 1);
        assert!(client_nav_visible_for_ruby(p, 4, Some("https://a.test".into())));
        assert!(!client_nav_visible_for_ruby(p, 4, Some("https://b.test".into())));
        assert!(!client_nav_visible_for_ruby(p, 4, None));
        assert!(!client_nav_visible_for_ruby(p, 5, Some("https://a.test".into())));
    }

    // A realm's session number says its window — a worker client's (a negative realm) too — and a window gone takes its
    // clients, and the navigations asked of them, with it.
    #[test]
    fn a_client_is_kept_with_the_window_whose_realm_it_is() {
        for (window, realm) in [(0, 0), (0, 5), (0, -3), (2, 0), (2, 7), (2, -1), (9, -(1 << 30))] {
            assert_eq!(realm_owner_for_ruby(realm_key_for_ruby(window, realm)), (window, realm));
        }
        let p = partition_new_for_ruby();
        let note = |id: &str, owner: i64| note_client_for_ruby(p, id.into(), owner, String::new(), "https://a.test/".into(), "window".into(), "top-level".into(), None, None);
        note("w", realm_key_for_ruby(0, 0));
        note("x", realm_key_for_ruby(1, 4));
        assert_eq!(client_owner_for_ruby(p, "x".into()), Some(realm_key_for_ruby(1, 4)));
        assert_eq!(queue_client_nav_for_ruby(p, 3, "x".into(), "https://a.test/n".into(), 1), Some(1));
        assert!(queue_client_nav_for_ruby(p, 3, "gone".into(), "https://a.test/n".into(), 2).is_none());
        assert!(client_navs_queued_for_ruby(p, None) && client_navs_queued_for_ruby(p, Some(1)) && !client_navs_queued_for_ruby(p, Some(0)));
        assert_eq!(take_client_navs_for_ruby(p, 1).len(), 1);
        assert!(!client_navs_queued_for_ruby(p, None));
        queue_client_nav_for_ruby(p, 3, "x".into(), "https://a.test/n".into(), 3);
        assert!(forget_window_for_ruby(p, 1));
        assert!(!forget_window_for_ruby(p, 1));
        assert!(!client_navs_queued_for_ruby(p, None));
        assert_eq!(clients_for_ruby(p).len(), 1);
        clear_for_ruby(p);
    }

    // A registration is of a storage key: one a third-party frame of other.test made under a.test is none a first-party
    // other.test document sees — its lookups, its navigations, its clients — and the other way round.
    #[test]
    fn keeps_each_registration_and_client_by_its_storage_key() {
        let p = partition_new_for_ruby();
        let (a, other) = ("https://a.test".to_owned(), "https://other.test".to_owned());
        let id = {
            let mut reg = lock();
            let r = reg.registered(p, &a, "https://other.test/");
            r.serving = Some(1);
            r.id
        };
        worker_new(p, 1, a.clone(), "https://other.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        part(p, |q| q.workers.get_mut(&1).expect("a worker made").registration = id);
        assert_eq!(registrations_of(p, &a, &other), [(id, "https://other.test/".to_owned())]);
        assert_eq!(registrations_of(p, &other, &other), []);
        assert_eq!(match_registration(p, &other, &other, "https://other.test/x"), None);
        assert_eq!(number_at(p, other.clone(), "https://other.test/".into()), 0);
        let navigation = |site: &str| match_worker_for_ruby(p, site.into(), "https://other.test/x".into(), "navigation".into()).map(|m| m.0);
        assert_eq!((navigation(&a), navigation(&other)), (Some(1), None));
        note_client_for_ruby(p, "third".into(), 0, a.clone(), "https://other.test/f".into(), "window".into(), "nested".into(), Some(other.clone()), None);
        note_client_for_ruby(p, "first".into(), 0, other.clone(), "https://other.test/".into(), "window".into(), "top-level".into(), Some(other.clone()), None);
        let seen: Vec<String> = match_clients(p, 1, &other, true, "all").into_iter().map(|c| c.id).collect();
        assert_eq!(seen, ["third"]);
        assert!(client(p, 1, &other, "first").is_none());
    }

    #[test]
    fn has_the_host_take_each_lifecycle_step_in_order() {
        let p = partition_new_for_ruby();
        let id = note_registered(p, "https://a.test/".into());
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        assert_eq!(install(p, id, 1), [Cmd::State(1, "installing"), Cmd::QueueStep(1)]);
        // (…one step a task: updatefound, then the install phase waited for, then installed and Try Activate)
        assert_eq!(step_for_ruby(p, 1), [Cmd::UpdateFound(id, 1)]);
        assert!(step_for_ruby(p, 1).is_empty());
        assert!(try_activate_for_ruby(p, 1).is_empty());
        assert_eq!(phase_ended_for_ruby(p, 1, "install".into(), true), [Cmd::QueueStep(1)]);
        assert_eq!(step_for_ruby(p, 1), [Cmd::State(1, "installed"), Cmd::TryClear, Cmd::QueueStep(1)]);
        assert_eq!(step_for_ruby(p, 1), [Cmd::Activate(1)]);
        assert!(step_for_ruby(p, 1).is_empty());
        // (…its activation's end a step as well, which the worker is not activated before)
        assert_eq!(phase_ended_for_ruby(p, 1, "activate".into(), true), [Cmd::QueueStep(1)]);
        assert!(!worker_activated_for_ruby(p, 1));
        assert_eq!(step_for_ruby(p, 1), [Cmd::State(1, "activated"), Cmd::TryClear, Cmd::TryActivate, Cmd::Activated(1)]);
        assert!(worker_activated_for_ruby(p, 1));
        assert_eq!(match_worker_for_ruby(p, String::new(), "https://a.test/x".into(), "navigation".into()).map(|m| m.0), Some(1));
        // (…an update replacing it: the outgoing worker retired before the versions move, the rest continued after, the client
        // the outgoing one controls the new one's, one merely in scope none)
        let note = |id: &str, owner, controller| {
            note_client_for_ruby(p, id.into(), owner, String::new(), "https://a.test/x".into(), "window".into(), "top-level".into(), None, controller);
        };
        note("using", 5, Some(1));
        note("in scope", 6, None);
        worker_new(p, 2, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        install(p, id, 2);
        step_for_ruby(p, 2);
        phase_ended_for_ruby(p, 2, "install".into(), true);
        hold_for_ruby(p, 2, "skip_waiting".into(), true);
        step_for_ruby(p, 2);
        assert_eq!(step_for_ruby(p, 2), [Cmd::State(1, "redundant"), Cmd::Terminate(1), Cmd::Continue(2)]);
        assert_eq!(versions(p, id), (None, Some(2), Some(1)));
        assert_eq!(
            continue_for_ruby(p, 2),
            [Cmd::Activate(2), Cmd::Controller(5)]
        );
        assert_eq!(versions(p, id), (None, None, Some(2)));
        assert!(queued_steps_for_ruby(p).is_empty());
        assert_eq!(phase_ended_for_ruby(p, 2, "activate".into(), true), [Cmd::QueueStep(2)]);
        assert_eq!(queued_steps_for_ruby(p), [2]);
        // (…a refresh carrying none keeps it, one carrying 0 makes it none)
        note("using", 5, None);
        assert!(part(p, |q| q.clients.iter().any(|c| c.id == "using" && c.controller == Some(2))));
        note("using", 5, Some(0));
        assert!(part(p, |q| q.clients.iter().any(|c| c.id == "using" && c.controller.is_none())));
        clear_for_ruby(p);
    }

    #[test]
    fn a_fetch_event_holds_its_worker_a_wakeup_only_where_one_waits() {
        let p = partition_new_for_ruby();
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        assert!(!fetch_event_for_ruby(p, 1, 0, 7, true));
        assert!(part(p, |q| q.workers[&1].extended()));
        assert!(!fetch_event_for_ruby(p, 1, 0, 7, false));
        assert!(!part(p, |q| q.workers[&1].extended()));
        fetch_event_for_ruby(p, 1, 0, 7, true);
        fetch_event_for_ruby(p, 1, 5, 7, true);
        part(p, |q| q.uninstalling.push(9));
        assert!(!fetch_event_for_ruby(p, 1, 0, 7, false));
        assert!(!fetch_event_for_ruby(p, 1, 0, 7, false));
        assert!(fetch_event_for_ruby(p, 1, 5, 7, false));
        clear_for_ruby(p);
    }

    #[test]
    fn a_job_behind_another_at_its_scope_is_none_under_way() {
        let p = partition_new_for_ruby();
        let schedule = |scope: &str| schedule_job_for_ruby(p, "register".into(), String::new(), scope.into(), format!("{scope}a.js"), Some("imports".into()), "classic".into(), 0, 0, String::new(), String::new(), String::new(), None).unwrap().0;
        let first = schedule("s/");
        let _behind = schedule_job_for_ruby(p, "unregister".into(), String::new(), "s/".into(), String::new(), None, String::new(), 0, 0, String::new(), String::new(), String::new(), None);
        assert!(job_under_way_for_ruby(p));
        part(p, |q| q.job(first).unwrap().settled = true);
        assert!(!job_under_way_for_ruby(p));
        clear_for_ruby(p);
    }

    #[test]
    fn a_soft_update_is_an_update_job_of_the_newest_worker_s_script_joining_an_equivalent() {
        let p = partition_new_for_ruby();
        let id = note_registered(p, "https://a.test/".into());
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), id);
        assert!(soft_update_for_ruby(p, 9).is_empty());
        // (…its registration has no version yet: no job)
        assert!(soft_update_for_ruby(p, 1).is_empty());
        install(p, id, 1);
        let cmds = soft_update_for_ruby(p, 1);
        let [Cmd::QueueJob(job)] = cmds[..] else { panic!("{cmds:?}") };
        assert_eq!(job_for_ruby(p, job).map(|j| (j.1, j.2, j.4)), Some(("https://a.test/sw.js".to_owned(), None, "https://a.test".to_owned())));
        assert!(soft_update_for_ruby(p, 1).is_empty());
        // (…one coming is the registration's: timed by its worker, and by the one that replaces it before it is due)
        set_version(p, id, "active".into(), Some(1));
        assert_eq!(soft_update_later_for_ruby(p, 1), Some(1));
        worker_new(p, 2, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), id);
        let replaced = |p| part(p, |q| { let mut out = Vec::new(); q.continue_activating(id, 2, &mut out); out });
        assert!(replaced(p).contains(&Cmd::SoftUpdateLater(2)));
        soft_update_for_ruby(p, 2);
        assert!(!replaced(p).contains(&Cmd::SoftUpdateLater(2)));
        // (…its client announced to no one: there is none)
        assert_eq!(run_job_for_ruby(p, job), [Cmd::Fetch(job)]);
        assert_eq!(job_fetched_for_ruby(p, job, None, true, Some(1000.0)).1, []);
        job_spawned_for_ruby(p, job, None);
        assert!(soft_update_if_stale_for_ruby(p, 1, 1000.0 + STALE_AFTER_MS).is_empty());
        assert_eq!(soft_update_if_stale_for_ruby(p, 1, 1001.0 + STALE_AFTER_MS).len(), 1);
        clear_for_ruby(p);
    }

    #[test]
    fn a_claim_takes_the_clients_whose_longest_match_is_its_registration() {
        let p = partition_new_for_ruby();
        note_registered(p, "https://a.test/".into());
        let longer = note_registered(p, "https://a.test/x/".into());
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        worker_new(p, 2, "other".into(), "https://a.test/x/sw.js".into(), "classic".into(), Vec::new(), longer);
        let note = |id: &str, url: &str, site: &str| {
            note_client_for_ruby(p, id.into(), 0, site.into(), url.into(), "window".into(), "top-level".into(), None, None);
        };
        note("top", "https://a.test/p", "");
        note("deep", "https://a.test/x/p", "");
        note("elsewhere", "https://a.test/p", "other");
        reserve_client_for_ruby(p, "reserved".into(), String::new(), "https://a.test/q".into(), None, "top-level".into());
        part(p, |q| q.clients.iter_mut().find(|c| c.id == "top").expect("a client").owner = 4);
        assert_eq!(claim_for_ruby(p, 1, "https://a.test/".into()), [4]);
        // (…a client it controls already none to tell again)
        assert!(claim_for_ruby(p, 1, "https://a.test/".into()).is_empty());
        let controller = |id: &str| part(p, |q| q.clients.iter().find(|c| c.id == id).and_then(|c| c.controller));
        assert_eq!(controller("top"), Some(1));
        assert_eq!(controller("deep"), None);
        assert_eq!(controller("elsewhere"), None);
        assert_eq!(controller("reserved"), None);
        clear_for_ruby(p);
    }

    #[test]
    fn a_reserved_client_is_no_client_until_its_document_reports_itself() {
        let p = partition_new_for_ruby();
        let origin = || Some("https://a.test".to_owned());
        reserve_client_for_ruby(p, "r".into(), String::new(), "https://a.test/next".into(), origin(), "top-level".into());
        // (…none of matchAll's, nor anything's to route to, but a record `get` waits on)
        assert!(clients_for_ruby(p).is_empty());
        assert_eq!(client_owner_for_ruby(p, "r".into()), None);
        assert_eq!(p_client(p, "r"), Some(false));
        // (…its document's report makes it execution ready — and says so — another's report says nothing)
        assert!(note_client_for_ruby(p, "r".into(), 3, String::new(), "https://a.test/next".into(), "window".into(), "top-level".into(), origin(), None));
        assert!(!note_client_for_ruby(p, "r".into(), 3, String::new(), "https://a.test/next".into(), "window".into(), "top-level".into(), origin(), None));
        assert_eq!(client_owner_for_ruby(p, "r".into()), Some(3));
        // (…a ready one is never discarded as a reserved one; an unused reservation is)
        assert!(!discard_reserved_client_for_ruby(p, "r".into()));
        reserve_client_for_ruby(p, "s".into(), String::new(), "https://a.test/dl".into(), origin(), "top-level".into());
        assert!(discard_reserved_client_for_ruby(p, "s".into()));
        assert!(p_client(p, "s").is_none());
        clear_for_ruby(p);
    }
    fn p_client(p: u64, id: &str) -> Option<bool> {
        lock().existing(p)?.clients.iter().find(|c| c.id == id).map(|c| c.ready)
    }

    #[test]
    fn clears_an_unregistered_registration_once_no_client_uses_it() {
        let p = partition_new_for_ruby();
        let scope = || "https://a.test/".to_owned();
        let id = note_registered(p, scope());
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        set_version(p, id, "active".into(), Some(1));
        activated(p, scope(), 1);
        note_client_for_ruby(p, "c".into(), 0, String::new(), "https://a.test/".into(), "window".into(), "top-level".into(), None, Some(1));
        defer_navigation_for_ruby(p);
        // (…out of the map at once, the parked navigation replayed, the clear waiting on the client)
        let (had, cmds) = unregister(p, scope());
        assert!(had);
        assert_eq!(cmds, [Cmd::RetryNavs]);
        assert!(registrations_for_ruby(p).is_empty());
        assert_eq!(versions(p, id), (None, None, Some(1)));
        assert!(try_clear_for_ruby(p).is_empty());
        // (…the client gone: the versions emptied, then the worker redundant, then ended)
        forget_client_for_ruby(p, "c".into());
        assert_eq!(try_clear_for_ruby(p), [Cmd::State(1, "redundant"), Cmd::Terminate(1)]);
        assert_eq!(versions(p, id), (None, None, None));
        assert!(retry_navs_for_ruby(p).is_empty());
        assert_eq!(unregister(p, scope()), (false, Vec::new()));
        clear_for_ruby(p);
    }

    #[test]
    fn lets_a_worker_activate_as_try_activate_has_it() {
        let p = partition_new_for_ruby();
        let scope = || "https://a.test/".to_owned();
        let id = note_registered(p, scope());
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        worker_new(p, 2, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        set_version(p, id, "active".into(), Some(1));
        activated(p, scope(), 1);
        set_version(p, id, "waiting".into(), Some(2));
        let verdict = || may_activate(lock().existing(p).expect("made"), 2);
        // (…no client using the registration: it may)
        assert!(verdict());
        // (…an in-scope client holds it, controlled or not — unless the candidate skipped waiting)
        note_client_for_ruby(p, "c".into(), 0, String::new(), "https://a.test/page".into(), "window".into(), "top-level".into(), None, None);
        assert!(!verdict());
        hold_for_ruby(p, 2, "skip_waiting".into(), true);
        assert!(verdict());
        // (…but the outgoing worker's pending events hold it even past skipWaiting, until the last is let go)
        hold_for_ruby(p, 1, "message".into(), true);
        assert!(!hold_for_ruby(p, 1, "extended".into(), true));
        assert!(!verdict());
        assert!(!hold_for_ruby(p, 1, "message".into(), false));
        assert!(hold_for_ruby(p, 1, "extended".into(), false));
        assert!(verdict());
        // (…nor while the outgoing worker is still activating, skipWaiting or not)
        set_worker_state_for_ruby(p, 1, "activating".into());
        assert!(!verdict());
        set_worker_state_for_ruby(p, 1, "activated".into());
        assert!(verdict());
        // (…one whose thread is gone holds nothing)
        hold_for_ruby(p, 1, "extended".into(), true);
        part(p, |q| q.workers[&1].life.end());
        assert!(verdict());
        clear_for_ruby(p);
    }

    #[test]
    fn a_worker_s_own_events_fire_each_once_and_end_in_their_markers() {
        let p = partition_new_for_ruby();
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        // (…nothing fires before its script ran, nor ends: no marker of an evaluation that failed)
        assert!(!own_fire_for_ruby(p, 1, "install".into()));
        assert_eq!(own_abandoned_for_ruby(p, 1), None);
        own_evaluated_for_ruby(p, 1);
        assert!(!own_fire_for_ruby(p, 1, "activate".into()));
        assert!(own_fire_for_ruby(p, 1, "install".into()));
        assert!(!own_fire_for_ruby(p, 1, "install".into()));
        assert_eq!(own_settled_for_ruby(p, 1, true), Some(("install", true)));
        assert_eq!(own_settled_for_ruby(p, 1, true), None);
        assert!(own_fire_for_ruby(p, 1, "activate".into()));
        // (…a thread gone mid-activation activates all the same)
        assert_eq!(own_abandoned_for_ruby(p, 1), Some(("activate", true)));
        assert_eq!(own_abandoned_for_ruby(p, 1), None);
        // (…an install that rejected, or a thread gone before it settled, fails the version: no activate after)
        worker_new(p, 2, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        own_evaluated_for_ruby(p, 2);
        own_fire_for_ruby(p, 2, "install".into());
        assert_eq!(own_settled_for_ruby(p, 2, false), Some(("install", false)));
        assert!(!own_fire_for_ruby(p, 2, "activate".into()));
        worker_new(p, 3, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        own_evaluated_for_ruby(p, 3);
        assert_eq!(own_abandoned_for_ruby(p, 3), Some(("install", false)));
        clear_for_ruby(p);
    }

    #[test]
    fn extendable_message_events_hold_their_worker_until_the_last_settles() {
        let p = partition_new_for_ruby();
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        assert!(!hold_for_ruby(p, 1, "extended".into(), true));
        assert!(!hold_for_ruby(p, 1, "extended".into(), true));
        assert!(!hold_for_ruby(p, 1, "extended".into(), false));
        assert!(part(p, |q| q.workers[&1].extended()));
        assert!(hold_for_ruby(p, 1, "extended".into(), false));
        assert!(hold_for_ruby(p, 1, "extended".into(), false));
        clear_for_ruby(p);
    }

    #[test]
    fn matches_a_request_to_the_worker_its_longest_scope_routes_to() {
        let p = partition_new_for_ruby();
        let m = |url: &str, mode: &str| match_worker_for_ruby(p, String::new(), url.into(), mode.into()).map(|r| (r.0, r.3));
        worker_new(p, 1, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        worker_new(p, 2, String::new(), "https://a.test/app/sw.js".into(), "classic".into(), Vec::new(), 0);
        activated(p, "https://a.test/".into(), 1);
        note_activating(p, "https://a.test/app/".into(), 2);
        // (…the longer scope's worker still activating: a client takes it, a navigation waits for it)
        assert_eq!(m("https://a.test/app/x", "client"), Some((2, "https://a.test/app/".into())));
        assert_eq!(m("https://a.test/app/x", "navigation"), Some((1, "https://a.test/".into())));
        assert_eq!(m("https://a.test/app/x", "activating"), Some((2, "https://a.test/app/".into())));
        // (…its activation finished: it serves, and none is waited for)
        part(p, |q| q.workers.get_mut(&2).expect("a worker made").lifecycle.activated = true);
        assert_eq!(m("https://a.test/app/x", "navigation"), Some((2, "https://a.test/app/".into())));
        assert_eq!(m("https://a.test/app/x", "activating"), None);
        // (…an update activating at the same scope wins the tie over the outgoing one; a dead one routes nothing)
        worker_new(p, 3, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        note_activating(p, "https://a.test/".into(), 3);
        assert_eq!(m("https://a.test/y", "client"), Some((3, "https://a.test/".into())));
        part(p, |q| q.workers[&3].life.end());
        assert_eq!(m("https://a.test/y", "client"), Some((1, "https://a.test/".into())));
        // (…one known to have no fetch listener and no rules takes no navigation; rules make it one that does)
        set_worker_fetch_for_ruby(p, 1, false);
        assert_eq!(m("https://a.test/y", "navigation"), None);
        note_router_rules(p, 1);
        assert_eq!(m("https://a.test/y", "navigation"), Some((1, "https://a.test/".into())));
        assert_eq!(m("https://b.test/", "client"), None);
        clear_for_ruby(p);
    }

    #[test]
    fn keeps_the_clients_a_service_worker_sees() {
        let p = partition_new_for_ruby();
        // (…the worker's registration's storage key the clients' it sees: theirs, of no top-level site here)
        let id = note_registered(p, "https://a.test/".into());
        worker_new(p, 5, String::new(), "https://a.test/sw.js".into(), "classic".into(), Vec::new(), 0);
        part(p, |q| q.workers.get_mut(&5).expect("a worker made").registration = id);
        let a = || Some("https://a.test".to_owned());
        note_client_for_ruby(p, "w".into(), 0, String::new(), "https://a.test/".into(), "window".into(), "top-level".into(), a(), Some(5));
        note_client_for_ruby(p, "f".into(), 0, String::new(), "https://a.test/f".into(), "window".into(), "nested".into(), a(), None);
        note_client_for_ruby(p, "x".into(), 0, String::new(), "https://b.test/".into(), "window".into(), "nested".into(), Some("https://b.test".into()), None);
        note_client_for_ruby(p, "k".into(), 0, String::new(), "https://a.test/k.js".into(), "worker".into(), "none".into(), a(), Some(5));
        let ids = |v: Vec<ClientSeen>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(match_clients(p, 5, "https://a.test", false, "window")), ["w"]);
        assert_eq!(ids(match_clients(p, 5, "https://a.test", true, "all")), ["w", "f", "k"]);
        note_client_for_ruby(p, "f".into(), 7, String::new(), "https://a.test/f".into(), "window".into(), "nested".into(), a(), None);
        set_focus_for_ruby(p, 0, vec![7]);
        assert_eq!(ids(match_clients(p, 5, "https://a.test", true, "window")), ["f", "w"]);
        assert!(client(p, 5, "https://a.test", "x").is_none());
        part(p, |q| q.clients.iter_mut().find(|c| c.id == "f").expect("a client").controller = Some(5));
        assert_eq!(client(p, 5, "https://a.test", "f").map(|c| c.focused), Some(true));
        assert_eq!(client_controller_of(p, "f"), Some((5, true)));
        // Refreshed in place, its controller kept where the refresh carries none, its creation URL kept, gone when
        // forgotten.
        note_client_for_ruby(p, "w".into(), 0, String::new(), "https://a.test/2".into(), "window".into(), "top-level".into(), a(), None);
        assert_eq!(clients_for_ruby(p)[0], ("w".into(), "https://a.test/".into(), Some(5), String::new()));
        assert!(forget_client_for_ruby(p, "w".into()));
        assert!(!forget_client_for_ruby(p, "w".into()));
        clear_for_ruby(p);
    }

    #[test]
    fn queues_jobs_by_scope_and_joins_an_equivalent_one() {
        let p = partition_new_for_ruby();
        let schedule_as = |kind: &str, scope: &str, url: &str, registration: u32, realm: i64, policy: &str| {
            schedule_job_for_ruby(p, kind.into(), String::new(), scope.into(), url.into(), Some("imports".into()), "classic".into(), registration, realm, String::new(), "http://a.test/page".into(), policy.into(), Some(1))
        };
        let schedule = |kind: &str, scope: &str, url: &str, registration: u32, realm: i64| schedule_as(kind, scope, url, registration, realm, "no-referrer");
        let (a, cmds) = schedule("register", "s/", "s/a.js", 0, 0).expect("scheduled");
        assert_eq!(cmds, [Cmd::QueueJob(a)]);
        // (…an equivalent one joined, its client the first's: that job's client policy kept)
        assert_eq!(schedule_as("register", "s/", "s/a.js", 0, 3, "origin"), Some((a, Vec::new())));
        let (b, cmds) = schedule("register", "s/", "s/b.js", 0, 0).expect("scheduled");
        assert!(cmds.is_empty());
        let (c, cmds) = schedule("unregister", "t/", "", 0, 0).expect("scheduled");
        assert_eq!(cmds, [Cmd::QueueJob(c)]);
        assert_eq!(queued_jobs_for_ruby(p), [a, c]);
        // (…update() of a registration with no worker is no job)
        assert_eq!(schedule("update", "t/", "", 9, 0), None);
        // (…an Unregister job at a scope the map holds nothing at answers false; the next job at its scope, none, queued)
        assert_eq!(run_job_for_ruby(p, c), [Cmd::Settled(c, 0, "t/".into(), None, None, false)]);
        assert!(job_for_ruby(p, c).is_none());
        // (…a Register job fetches its script, a changed one spawning its worker, which it waits on)
        assert_eq!(run_job_for_ruby(p, a), [Cmd::Fetch(a)]);
        assert_eq!(job_for_ruby(p, a), Some(("s/".into(), "s/a.js".into(), Some("imports".into()), "classic".into(), String::new(), String::new(), "http://a.test/page".into(), "no-referrer", Some(1))));
        let (made, cmds) = job_fetched_for_ruby(p, a, None, true, None);
        assert!(made.is_some_and(|id| id != 0));
        assert!(cmds.is_empty());
        worker_new(p, 4, String::new(), "s/a.js".into(), "classic".into(), Vec::new(), 0);
        assert!(job_spawned_for_ruby(p, a, Some(4)).is_empty());
        assert_eq!(number_at(p, String::new(), "s/".into()), 0);
        // (…evaluated, Install resolves its promises — and a register() now no longer joins it — and finishes it only once
        // the install ends: the next job queued then)
        let cmds = job_evaluated_for_ruby(p, 4, true, String::new());
        let id = number_at(p, String::new(), "s/".into());
        assert_eq!(cmds, [Cmd::State(4, "installing"), Cmd::QueueStep(4), Cmd::Settled(a, id, "s/".into(), None, None, false)]);
        let (a2, cmds) = schedule("register", "s/", "s/a.js", 0, 0).expect("scheduled");
        assert_ne!(a2, a);
        assert!(cmds.is_empty());
        assert_eq!(step_for_ruby(p, 4), [Cmd::UpdateFound(id, 4)]);
        assert_eq!(phase_ended_for_ruby(p, 4, "install".into(), true), [Cmd::QueueStep(4)]);
        assert_eq!(step_for_ruby(p, 4), [Cmd::State(4, "installed"), Cmd::QueueJob(b), Cmd::TryClear, Cmd::QueueStep(4)]);
        // (…another script is fetched to run: its worker gone before it evaluated, it rejects)
        assert_eq!(run_job_for_ruby(p, b), [Cmd::Fetch(b)]);
        job_spawned_for_ruby(p, b, Some(5));
        let message = "Failed to register a ServiceWorker: the worker ended before its script evaluated.";
        assert_eq!(
            job_worker_gone_for_ruby(p, 5),
            [Cmd::QueueJob(a2), Cmd::Settled(b, 0, "s/".into(), Some("TypeError"), Some(message.into()), false)]
        );
        // (…the same script and mode again resolves at once)
        assert_eq!(run_job_for_ruby(p, a2), [Cmd::Settled(a2, id, "s/".into(), None, None, false)]);
        // (…update() takes the newest worker's script, and an equivalent one joins it)
        let (u, _) = schedule("update", "s/", "", id, 0).expect("scheduled");
        assert_eq!(schedule("update", "s/", "", id, 0), Some((u, Vec::new())));
        assert_eq!(run_job_for_ruby(p, u), [Cmd::Fetch(u)]);
        assert_eq!(job_for_ruby(p, u).map(|j| j.1), Some("s/a.js".to_owned()));
        // (…byte-checked against the newest worker's map: its imports as its own thread noted them)
        lock().existing(p).unwrap().workers.get_mut(&4).unwrap().resources.note_import("s/i.js".to_owned(), b"i".to_vec());
        let check = update_check(p, u, 0.0).unwrap();
        assert_eq!(check.newest.map(|n| n.imports), Some(vec![("s/i.js".to_owned(), b"i".to_vec())]));
        assert_eq!(job_fetched_for_ruby(p, u, None, false, Some(1000.0)), (None, vec![Cmd::Settled(u, id, "s/".into(), None, None, false)]));
        // (…stale a day past the check it made, which only a registration with a worker to compare with can be)
        let (u2, _) = schedule("update", "s/", "", id, 0).expect("scheduled");
        assert!(!update_check(p, u2, 1000.0 + STALE_AFTER_MS).unwrap().stale);
        assert!(update_check(p, u2, 1001.0 + STALE_AFTER_MS).unwrap().stale);
        run_job_for_ruby(p, u2);
        job_fetched_for_ruby(p, u2, None, false, None);
        // (…a service worker's own unregister() is a job as a client's is, a client's joining it)
        let (r, _) = schedule("unregister", "s/", "", 0, -4).expect("scheduled");
        assert_eq!(schedule("unregister", "s/", "", 0, 0), Some((r, Vec::new())));
        // (…answered before its registration clears, as Unregister has it)
        let cmds = run_job_for_ruby(p, r);
        assert_eq!(cmds[0], Cmd::Settled(r, 0, "s/".into(), None, None, true));
        clear_for_ruby(p);
        let p = partition_new_for_ruby();
        assert_eq!(number_at(p, String::new(), "s/".into()), 0);
        note_registered(p, "s/".into());
        assert_ne!(number_at(p, String::new(), "s/".into()), 0);
        let short = note_registered(p, "https://a.test/".into());
        let long = note_registered(p, "https://a.test/x/".into());
        note_registered(p, "https://b.test/".into());
        let a = || "https://a.test".to_owned();
        assert_eq!(match_registration(p, "", &a(), "https://a.test/x/y"), Some((long, "https://a.test/x/".into())));
        assert_eq!(match_registration(p, "", &a(), "https://a.test/y"), Some((short, "https://a.test/".into())));
        assert_eq!(match_registration(p, "", "null", "https://a.test/y"), None);
        let of_a: Vec<u32> = registrations_of(p, "", "https://a.test").into_iter().map(|r| r.0).collect();
        assert_eq!(of_a, [short, long]);
        clear_for_ruby(p);
    }

    #[test]
    fn steps_a_version_from_installing_to_activated() {
        let p = partition_new_for_ruby();
        worker_new(p, 3, String::new(), "a/sw.js".into(), "classic".into(), Vec::new(), 0);
        assert_eq!(advance(p, 3), "done");
        begin_lifecycle(p, 3);
        assert_eq!(advance(p, 3), "updatefound");
        assert_eq!(advance(p, 3), "install");
        phase_ended_for_ruby(p, 3, "install".into(), true);
        assert_eq!(advance(p, 3), "installed");
        assert!(awaits_activation(p, 3));
        // (…held at Try Activate while the active worker it replaces controls a client, let go once that one goes)
        let id = note_registered(p, "https://a.test/".into());
        worker_new(p, 9, String::new(), "a/sw.js".into(), "classic".into(), Vec::new(), 0);
        set_version(p, id, "active".into(), Some(9));
        set_version(p, id, "waiting".into(), Some(3));
        note_client_for_ruby(p, "c".into(), 0, String::new(), "https://b.test/".into(), "window".into(), "top-level".into(), None, Some(9));
        assert_eq!(advance(p, 3), "try_activate");
        forget_client_for_ruby(p, "c".into());
        assert_eq!(advance(p, 3), "activating");
        assert_eq!(advance(p, 3), "activate");
        phase_ended_for_ruby(p, 3, "activate".into(), true);
        assert_eq!(advance(p, 3), "activated");
        assert_eq!(advance(p, 3), "done");
        // A failed install ends it; a redundant worker takes no step.
        worker_new(p, 4, String::new(), "a/sw.js".into(), "classic".into(), Vec::new(), 0);
        begin_lifecycle(p, 4);
        assert_eq!(advance(p, 4), "updatefound");
        phase_ended_for_ruby(p, 4, "install".into(), false);
        assert_eq!(advance(p, 4), "install_failed");
        assert_eq!(advance(p, 4), "done");
        worker_new(p, 5, String::new(), "a/sw.js".into(), "classic".into(), Vec::new(), 0);
        begin_lifecycle(p, 5);
        set_worker_state_for_ruby(p, 5, "redundant".into());
        assert_eq!(advance(p, 5), "done");
        clear_for_ruby(p);
    }

    #[test]
    fn keeps_a_registration_from_its_job_to_its_clear() {
        let p = partition_new_for_ruby();
        let id = note_registered(p, "a/".into());
        worker_new(p, 7, String::new(), "a/sw.js".into(), "classic".into(), Vec::new(), 0);
        set_version(p, id, "installing".into(), Some(7));
        note_activating(p, "a/".into(), 7);
        assert_eq!(registrations_for_ruby(p), [("a/".into(), true, Some(7), None, id, String::new())]);
        activated(p, "a/".into(), 7);
        activated(p, "b/".into(), 7);
        set_navigation_preload(p, id, Some(true), None);
        assert_eq!(navigation_preload_for_ruby(p, String::new(), "a/".into()), Some((true, "true".into())));
        note_activating(p, "a/".into(), 8);
        forget_worker_for_ruby(p, 7);
        forget_worker_for_ruby(p, 8);
        assert_eq!(registrations_for_ruby(p)[0], ("a/".into(), true, Some(8), None, id, String::new()));
        forget_activating_for_ruby(p, 8);
        assert_eq!(registrations_for_ruby(p)[0], ("a/".into(), true, None, None, id, String::new()));
        // A scope its job only set a mode on is no registration yet, and takes its place when one is made there.
        set_update_via_cache(p, "c/".into(), "all".into());
        note_registered(p, "b/".into());
        note_registered(p, "c/".into());
        let order: Vec<String> = registrations_for_ruby(p).into_iter().map(|r| r.0).collect();
        assert_eq!(order, ["a/", "b/", "c/"]);
        // Unregistered, it leaves the map — its version, which nothing holds, cleared with it.
        let (had, cmds) = unregister(p, "a/".into());
        assert!(had);
        assert_eq!(cmds, [Cmd::State(7, "redundant"), Cmd::Terminate(7)]);
        assert_eq!(unregister(p, "a/".into()), (false, Vec::new()));
        assert_eq!(navigation_preload_for_ruby(p, String::new(), "a/".into()), None);
        assert_eq!(versions(p, id), (None, None, None));
        let again = note_registered(p, "a/".into());
        assert_ne!(again, id);
        // …its settings its objects' still, the one's made at the scope since its own.
        assert_eq!(registration_settings(p, id), Some((None, true, "true".into())));
        assert_eq!(registration_settings(p, again), Some((None, false, "true".into())));
        assert!(set_worker_state_for_ruby(p, 7, "redundant".into()));
        assert_eq!(worker(p, 7), Some(("a/sw.js".into(), "classic".into(), "redundant".into(), id)));
        clear_for_ruby(p);
        forget_worker_for_ruby(p, 7);
        assert!(lock().partitions.get(&p).is_none());
    }
}
