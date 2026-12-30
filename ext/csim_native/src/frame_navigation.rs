// A frame container's navigation as it goes (HTML §7.4 "navigate", the iframe's "process the iframe attributes" and
// its load event steps): where each one is — its element's `load` fired for it or owed, a scripted navigation's
// response awaited, the old document waiting to be unloaded as the new one's response comes in, a build parked on an
// activating service worker or under way, a reload — which navigation is the container's latest (a load a superseded
// one queued fires for nothing), the URLs it carries — the one it started with, the session history entry it pushes as
// it commits, the document URL a reload keeps — and the documents it carries as bytes: a scripted navigation's
// response the build loads, the one it loaded last (which a reload of a revoked blob: URL loads again), and a blob:
// URL's a `location` navigation took a reference to before the page could revoke it. The container's, whatever
// document it is in or whether it is in one: a frame moved keeps its navigation.

use rustc_hash::FxHashMap;

use std::sync::Arc;

use crate::document_lifecycle::Lifecycle;
use crate::dom::{nid_arg, realm_id, utf16_arg, utf16_value, NodeId, RealmArena};
use crate::navigation_plan::FormReferrer;
use crate::session_history::{Data as EntryData, FramePlace};
use crate::timers::{RESPONSE, UNFETCHED};

// The flags (`__dom.frameNav`) are the bindings' (`frame-nav.js`, which says what each means): a word this side keeps
// for them, a container's navigation's state where the container's other state is.

// The URLs a navigation carries (`__dom.frameNavUrl`).
const URL_SRC: i32 = 0;
const URL_HISTORY: i32 = 1;
const URL_RELOAD: i32 = 2;

// The documents a navigation carries (`__dom.frameContent`), by slot (frame-nav.js `FC_*`): a `javascript:` URL's
// document (`CONTENT_NAV`), the one loaded last (`CONTENT_LOADED`), a blob: URL's a `location` navigation took before the
// page could revoke it (`CONTENT_PENDING_BLOB`).
const CONTENT_NAV: usize = 0;
const CONTENT_LOADED: usize = 1;
const CONTENT_PENDING_BLOB: usize = 2;
const CONTENT_SLOTS: usize = 3;

// A URL without its fragment: what makes two URLs the same document's.
fn unfragmented(url: &[u16]) -> &[u16] {
    url.iter().position(|&c| c == u16::from(b'#')).map_or(url, |at| &url[..at])
}

// A document as bytes: its URL, its body, its content type.
#[derive(Clone, Default)]
pub(crate) struct Content {
    pub(crate) url: Vec<u16>,
    pub(crate) bytes: Vec<u8>,
    pub(crate) content_type: Vec<u16>,
    // The policy container `(referrer policy, CSP list)` the document it makes is made with — a javascript: URL's result
    // its frame's active document's (HTML "evaluate a javascript: URL") — None where the navigation says.
    pub(crate) policies: Option<(String, Option<String>)>,
}

#[derive(Default)]
struct FrameNavigation {
    flags: u32,
    // …the turn its build was parked in (`DEFERRED_SW`), its replay's place among the others'.
    deferred_at: u32,
    // (…which of its navigations a `load` it queued is of: one another superseded fires for nothing — the element's
    // bookkeeping of its loads, `frameLoadBegin` / `load_due`; whether a navigation is the navigable's ongoing one is
    // its traversable's record, session_history.rs `begin_navigation_of`)
    generation: u32,
    // The URL the navigation started with — the `src` attribute's value then, none where it had none (`Some(None)`):
    // what a beforeunload handler rewriting the attribute does not change.
    src: Option<Option<Vec<u16>>>,
    // …and, its attributes' processing having begun it, the `srcdoc` attribute's value then (`Some(None)`: none).
    srcdoc: Option<Option<String>>,
    // The URL and the referrer policy a navigation lazy loading put off is made with, begun since (`lazyFrameResumes`): what its
    // container's attributes gave then, whatever they say now — until another begins.
    resumed: Option<(Option<String>, &'static str)>,
    // What the navigation under way took of the container as it began (`begin`), taken by the document it makes.
    target: Option<TargetSnapshot>,
    // …and whether its container's document's window had transient activation then (`begin`): HTML's source snapshot
    // params', the navigation's request's user-activation (Fetch's `Sec-Fetch-User`).
    activated: bool,
    // …and the Referer its container's document sends for it, as that document and its `referrerpolicy` were then
    // (referrer.rs `navigation_referrer`): a `<meta>`, a `pushState()` or an attribute set since, its request not made yet,
    // is none of it (`frame_referrer`).
    referrer: Option<(String, String)>,
    // …and the policy container of the document that began it, as it did — a host navigation's initiator's (a sibling
    // frame's script, a link targeting it: `HostNavigation::Navigate`); none for one its container's document began, whose
    // own it is, unless a `<meta>` changed that one since (`keep_frame_sources`) — taken by the document it makes
    // (`take_frame_source`, frame_response.rs).
    source: Option<(String, Option<String>)>,
    // …and its container's document's as its initial about:blank document was made, where a `<meta>` changed that one
    // before the realm of the frame's was (`keep_frame_sources`).
    creator: Option<(String, Option<String>)>,
    history: Option<Vec<u16>>,
    reload: Option<Vec<u16>>,
    // When the element's last `load` fired, on the virtual clock: a navigation begun at that same instant waits a
    // nested-timer clamp, so a frame its load handler navigates again on every load is paced, as a network's response
    // paces it (Chrome: ~100 loads a second), rather than running without the clock moving.
    loaded_at: Option<f64>,
    // Whether the build under way waits on the response of its navigation (frame_response.rs `navigate`): that navigation is
    // its navigable's ongoing one till the response is in, a stop cancelling it.
    awaiting_response: bool,
    // …and the response it has, held — with when its fetch began, and of which navigation — until the event loop comes to
    // the time its server took (frame_response.rs `FRAME_LATER`).
    held: Option<(u32, f64, v8::Global<v8::Value>)>,
    // …or, parked on a service worker still activating, when it began and was offered to it (`park_frame_navigation`).
    parked: Option<(f64, f64)>,
    // …and the navigation the host plans to make of it, by the order it was planned in (`HostNavigation`).
    host: Option<(u64, HostNavigation)>,
    // …and a navigation of it begun before a form's submission planned in its place — a `location`'s, a hyperlink's, its
    // `src` attribute's (one a hyperlink of its own document replaces too: `supersede_attribute_navigation`):
    // its fetch under way as it was planned (HTML "navigate", in parallel after its unload check), the form's "plan to
    // navigate" task, queued after it, superseding it as it runs — its request made, nothing made of its response
    // (`take_frame_navigations`: the host fetches it as a superseded one).
    superseded: Option<(u64, HostNavigation)>,
    // Whether the navigation it plans now aborted its document, planned while that one's parser was active
    // (document_state.rs `abort_parsing`): the container's load is then none of that document's (`load_due`).
    aborted_document: bool,
    // …and of the one the host has taken, until it is finalized — or, one that delays it, its container's own `load` is owed
    // (`frameLoadBegin`, `hostCommitBegins`) — whether it delays its container's document's load: all do but a form's its own document
    // submits past its parse (`HostNavigation::Submit`).
    taken: Option<bool>,
    // The realm of the document whose own form's submission let its container's document's load go (`let_container_load`): what it
    // and the container's own load owe is none of that load's, until the navigation is finalized — or none after all.
    let_go: Option<i32>,
    contents: [Option<Content>; CONTENT_SLOTS],
    // The scripts of the `javascript:` URLs navigated to since one whose build is queued (`hold_javascript`), in order.
    javascript: Vec<String>,
    // While its navigable has no realm made: the user activation the window of its initial about:blank document has
    // had (user_activation.rs) — its last activation, on the event loop's clock, and the activation notifications
    // that reached it — which that window takes as its realm is made (navigables.rs `set_frame_realm`).
    activation: Option<(f64, u32)>,
    // The markup of the about:srcdoc document it is at, none for a document of another URL (`document_srcdoc`) — of the
    // one the build under way loads, till it commits (`loading_srcdoc`) — and of the one a traversal goes to
    // (`traversal_srcdoc`, taken by its build), which is no attribute's by then.
    document_srcdoc: Option<String>,
    loading_srcdoc: Option<String>,
    traversal_srcdoc: Option<String>,
    // …and the fragment of the about:srcdoc URL the build under way goes to — a traversal's, a reload's (with its `#`).
    srcdoc_fragment: String,
    // Where the parser that made its container left it in its document (session_history.rs `FramePlace`), none for one a
    // script inserted — and what its first document is made of in place of what its attributes say, its document made again
    // by a traversal: the active entry of the nested history its navigable took up (`place_parsed_frame`), until that
    // document's response is in or another navigation of it begins.
    place: Option<FramePlace>,
    restores: Option<(String, Arc<EntryData>)>,
    // …and when its initial about:blank document was made, on the event loop's clock — as its post-insertion step ran —
    // which that document's time origin is (HTML "create a new browsing context and document"), however much later its
    // realm is made: navigables.rs `set_frame_realm`.
    created: Option<f64>,
    // …and where its navigable comes among those of its document, by the order they were made in (`order_navigable`), till
    // its container leaves the document: an atomic move (`moveBefore`) keeps it.
    order: Option<u64>,
    // The steps of its element's `load` for the navigations begun of it, the latest last (`LoadRun`) — and those that came
    // to run while its build was under way, held (`BUILDING`): what a build makes is what the frame's `load` follows and
    // another build begins from (`frameBuildEnd` hands them back).
    runs: Vec<LoadRun>,
    after_build: Vec<(u32, u32)>,
    // The error document a commit's build of its navigation left to be made as its window is first read
    // (frame_response.rs `FRAME_ERROR`) — till another navigation of it begins.
    error_document: Option<ErrorDocument>,
}

// HTML's target snapshot params of a frame's navigation: the `sandbox` attribute its container had as it began — none for
// none — what the document it makes is sandboxed by, and its `referrerpolicy`'s state, what that document's ancestor
// origins are masked by (realm_location.rs `ancestor_origins`), whatever either attribute says by the time the response
// is in.
#[derive(Clone, Default)]
pub(crate) struct TargetSnapshot {
    pub(crate) sandbox: Option<String>,
    pub(crate) referrer_policy: &'static str,
}

// A network error's document, made later: the URL the navigation failed at, and the sandboxing and the source policy
// container it began with, which the document is made with.
pub(crate) struct ErrorDocument {
    pub(crate) url: String,
    pub(crate) target: TargetSnapshot,
    pub(crate) source: Option<(String, Option<String>)>,
}

// The steps of a container's `load` for one navigation (`frameLoadBegin`), which the bindings run as its tasks, its load gate
// and its microtask come (`frameLoadNext`): what each does next is decided here, from the run's own state.
#[derive(Clone, Copy)]
struct LoadRun {
    id: u32,
    generation: u32,
    // Its document left unloaded on its task, none built (`LOAD_COMMIT`), rather than built (`LOAD_BUILD`).
    commit: bool,
    // The frame's realm as it began, while its document is still to be asked whether it may be unloaded on its first task
    // (`PROMPT_OWED`: HTML "navigate" asks in parallel with the task that began it) — and the one asked, or, asked as it
    // began (`ASKED`), still to be aborted on that task.
    ask: Option<i32>,
    asked: Option<i32>,
    // The load gate its build runs under (bridge.entry.js `subresourceGate`), the page's load waiting for it — and whether
    // its task has taken it.
    gate: Option<u32>,
    gate_taken: bool,
    // Its response in later, as its server took its time (frame_response.rs `FRAME_LATER`): built again then, its `load`
    // waiting for that.
    building: bool,
    load_queued: bool,
    // Its document made: what the frame has is that navigation's.
    built: bool,
    // Another navigation began as its document's `load` was being fired, or since: the container's `load` for that document
    // comes all the same, HTML "completely finish loading" being the end of the load that fires it (`supersede_frame_nav`).
    loaded: bool,
}
impl LoadRun {
    // Whether a superseded navigation's run has a step left that needs it: its document still to ask — HTML "navigate"
    // asks, and only then looks whether it is still the ongoing one — or its build's load gate still to take, which the
    // page's load waits for, or the `load` of a document that had loaded by then. Its other steps come to nothing — its
    // build, its `load` — and come to the same without it.
    fn pending(&self) -> bool {
        self.loaded || self.ask.is_some() || (self.gate.is_some() && !self.gate_taken)
    }
}

// Its element's `load` fired or queued (frame-nav.js `FN_LOAD_FIRED`).
pub(crate) const LOAD_FIRED: u32 = 1 << 0;
// Its old document its own until the new one's response is in (frame-nav.js `FN_COMMIT_PENDING`).
pub(crate) const COMMIT_PENDING: u32 = 1 << 2;
// Its build parked on a still-activating service worker (frame-nav.js `FN_DEFERRED_SW`) — set until the replay that
// `takeSwDeferredFrames` hands it to runs — and (the engine's own bit) handed to one already.
pub(crate) const DEFERRED_SW: u32 = 1 << 3;
const DEFERRED_LISTED: u32 = 1 << 16;
// Its realm being built now: a read of its window the build makes is answered with none, not
// a build again — set and cleared by the build alone (unload_walks.rs `frameBuildBegin` / `frameBuildEnd`).
pub(crate) const BUILDING: u32 = 1 << 4;
// The navigation is a reload (`renavigateFrame`).
const RELOAD_NAV: u32 = 1 << 5;
// The session history entry it pushes as it commits replaces the current one (frame-nav.js `FN_HISTORY_REPLACE`).
const HISTORY_REPLACE: u32 = 1 << 13;
// Its post-insertion step ran: its navigable exists (frame-nav.js `FN_CONTEXT_READY`).
const CONTEXT_READY: u32 = 1 << 6;
// Its `src` refused as its attributes were last processed (`processFrameSrc`).
const SRC_REFUSED: u32 = 1 << 7;
// Its element's `load` for the navigation under way still to fire (frame-nav.js `FN_LOAD_OWED`).
const LOAD_OWED: u32 = 1 << 8;
// Its element's `load` being dispatched (frame-nav.js `FN_LOAD_IN_PROGRESS`, HTML's "iframe load in progress" flag): a
// `document.open()` of its document then mutes the load the written document would fire at it (document_lifecycle.rs).
pub(crate) const LOAD_IN_PROGRESS: u32 = 1 << 9;
// The navigation's document built on a task not run yet (frame-nav.js `FN_BUILD_QUEUED`): a read of the frame's window
// meanwhile is answered with its initial about:blank document's.
pub(crate) const BUILD_QUEUED: u32 = 1 << 10;
// Its document still to be asked whether it may be unloaded (frame-nav.js `FN_PROMPT_OWED`).
const PROMPT_OWED: u32 = 1 << 12;
// Its document asked as its attributes were processed, a script's write of one still to return (dom-nodes.js
// `mayUnloadFrame`): the steps after that on its first task all the same.
const ASKED: u32 = 1 << 19;
// The navigation is an `<object>`'s or an `<embed>`'s processing of its resource (plugins.rs), whose response says whether
// the element has a content navigable at all.
pub(crate) const RESOURCE_NAV: u32 = 1 << 17;
// The document its navigation made a network error's: its `load` on a task of its own (`LOAD_PHASE_QUEUE_LOAD`).
pub(crate) const ERROR_LOADED: u32 = 1 << 15;
// (…a navigation of its navigable to a URL its document or another made — not its attributes' processing: `frame_source`)
const URL_NAV: u32 = 1 << 14;
// Its navigable has been navigated to about:blank: the document made for it, where no script had looked into the frame
// before, is the first realm it has but not its initial about:blank (`RealmArena::navigated_blank`).
const NAVIGATED_BLANK: u32 = 1 << 18;
// Its attributes' navigation put off until the frame nears the viewport (frame-nav.js `FN_PUT_OFF`, `PutOff`).
const PUT_OFF: u32 = 1 << 20;

// A navigation the host makes of a frame's navigable, planned by the frame's own document or a hyperlink or a form that
// targets it (HTML "plan to navigate": the navigable's one, a later one replacing it): to a URL — whether it replaces the
// frame's session history entry, the realm of the document that began it and the Referer that one sends, the container's
// `sandbox` attribute as it began (what the document it makes is sandboxed by), whether that document had transient
// activation — a reload of the document it is at, or a form's submission: its request as it was submitted (form-fields.js
// `formSerialize`), the realm of the form's document and the Referer that one sends. Taken once the event loop's
// navigation turn has run (`Plans::through`), HTML's parallel steps as what is due before them has run.
pub(crate) enum HostNavigation {
    // (…`container` the policy container of the document that began it as it did, HTML's source snapshot params' — what
    // the document of a local URL it makes clones: referrer.rs `policy_container`; `prompted` whether its document was
    // asked if it may be unloaded as it began: location_navigation.rs `may_unload` — `asked` once another had:
    // `ask_of_planned`)
    Navigate {
        url: String,
        replace: bool,
        initiator: i32,
        referrer: (String, String),
        target: TargetSnapshot,
        activated: bool,
        container: (String, Option<String>),
        prompted: bool,
        asked: bool,
    },
    // (…of the session history entry its navigable was at as `reload()` was called, at its URL then (session_history.rs
    // `entry_to_reload`) — a `document.open()` moves the document's URL, not that; of a navigable of no entry, the URL its
    // document was at)
    Reload { entry: Option<(u64, String)>, url: String },
    // (…`held`: going on past its document, which made way for another in place; `delays` whether its container's document's
    // load waits for it: HTML "plan to navigate" queues it with no navigation begun, so that one the frame's own document
    // submits as its `DOMContentLoaded` or its `load` is fired comes after the page's `load` (Chrome 159, Firefox 162) —
    // submitted as it is parsed, ahead of its own load, and the page's waits: Chrome, and the text; not Firefox)
    Submit { request: v8::Global<v8::Value>, source: i32, referrer: FormReferrer, held: bool, delays: bool },
}

type Hosted = FxHashMap<NodeId, (u64, HostNavigation)>;

#[derive(Default)]
pub(crate) struct FrameNavigations(FxHashMap<NodeId, FrameNavigation>, Plans);

// Each form's last plan — the order it was planned in — with the container it plans for: an interactive submission
// supersedes it on whichever navigable it was for.
#[derive(Default)]
struct Plans {
    // (…the navigables' numbers, `FrameNavigation::order`)
    navigables: u64,
    // (…the parked builds' numbers, `FrameNavigation::deferred_at`)
    deferrals: u32,
    // (…the load runs' numbers, `LoadRun::id`)
    load_runs: u32,
    last: FxHashMap<NodeId, (u64, NodeId)>,
    // The host's navigations as a flush of the page's due tasks began, and those the tasks planned
    // (navigation_plan.rs `flushBegin`).
    saved: Option<Hosted>,
    flushed: Option<Hosted>,
    // The event loop's navigation turn (timers.js `queueNavigationTurn`): one task behind what is due — its key while it
    // is queued — as it runs the navigations planned so far due for the host, by the order they were planned in
    // (navigation_plan.rs `next_planned`).
    turn: Option<i64>,
    through: u64,
    // …a word the event loop's step reads after each task, set as a turn has run and until the host is told, where it ends
    // the step (timers.js `runLoopStepBody`).
    turn_due: crate::dom::SharedWord,
    // …and when it last ran, on the virtual clock: one queued at that same instant waits a nested-timer clamp, so a frame
    // its load handlers navigate again on every load is paced, as a network's response paces it, and the clock moves. The
    // agent's, as the turn is: another frame's navigation planned at that instant waits with it.
    turn_ran: Option<f64>,
    // The frames whose attributes' navigation lazy loading put off (`PUT_OFF`), in the order it did.
    put_off: Vec<PutOff>,
    // What the host plans of the frames of windows the page does not take with it, as it goes on to its next document
    // (`set_aside_beyond`).
    aside: Vec<(NodeId, Option<(u64, HostNavigation)>, Option<(u64, HostNavigation)>)>,
}
// A frame's navigation lazy loading put off, HTML's lazy load resumption steps: the URL it goes to — none for a `srcdoc`'s — and
// the referrer policy it is made under, both the attributes' as they were processed; whether that was as it was inserted
// (HTML's initialInsertion); and whether a rendering update has looked at it since (`lazyFramesDue`).
struct PutOff {
    container: NodeId,
    url: Option<String>,
    referrer_policy: &'static str,
    initial: bool,
    seen: bool,
}

impl FrameNavigations {
    // The frames whose navigation lazy loading put off (`Plans::put_off`).
    pub(crate) fn put_off(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.1.put_off.iter().map(|p| p.container)
    }
    // A submission of a form of realm `source`'s document into container `c`'s navigable begun: what the document it makes
    // takes of its container (`TargetSnapshot`) and of the form's document, its policy container, taken now — as they are when
    // the submission's navigation begins, not as an earlier navigation that made no document (a download) began.
    pub(crate) fn begin_submission(arena: &mut crate::dom::RealmArena, c: NodeId, source: i32) {
        let target = arena.target_snapshot(c);
        let container = crate::referrer::policy_container(arena, source);
        let nav = arena.frame_navigation(c);
        (nav.target, nav.source) = (Some(target), Some(container));
    }
    // Whether the host plans a navigation of any frame that is due now.
    pub(crate) fn hosted(&self) -> bool {
        self.0.values().any(|n| n.host.iter().chain(&n.superseded).any(|&(at, _)| at <= self.1.through))
    }
    // …and the submissions realm `source`'s document planned so far going on past it (`held`): its navigation taken now,
    // their tasks — queued before its response, its document still there for them — ahead of what it makes.
    pub(crate) fn hold_planned_of(arena: &mut crate::dom::RealmArena, source: i32) {
        let referrer = crate::referrer::navigation_referrer(arena, source, "");
        for (held, submitted) in arena.frame_navigations.submissions_of(source) {
            *held = true;
            submitted.settle(&referrer);
        }
        arena.routed_submissions.hold_of(source, &referrer);
    }
    // The forms' submissions realm `source`'s document made let go: its reload (Chrome and Firefox send none, measured
    // 2026-11-07), its `stop()`. Whether it had one.
    pub(crate) fn drop_submissions_of(&mut self, source: i32) -> bool {
        let mut dropped = false;
        for nav in self.0.values_mut() {
            dropped |= nav.host.take_if(|(_, h)| matches!(h, HostNavigation::Submit { source: s, .. } if *s == source)).is_some();
        }
        dropped
    }
    // The order the first navigation the host plans of a frame that is due now was planned in — its reloads' (`reload`) or
    // its others' but the forms' — none for none (navigation_plan.rs `plannedNext`).
    pub(crate) fn first_hosted(&self, reload: bool) -> Option<u64> {
        self.0
            .values()
            .flat_map(|n| n.host.iter().chain(&n.superseded))
            .filter(|&&(at, ref h)| at <= self.1.through && !matches!(h, HostNavigation::Submit { .. }) && matches!(h, HostNavigation::Reload { .. }) == reload)
            .map(|&(at, _)| at)
            .min()
    }
    // …and of the first one still to fall due — planned since the navigation turn last ran — none for none: what a
    // window's plan made after it waits behind (navigation_plan.rs `plannedNext`).
    pub(crate) fn first_awaited(&self) -> Option<u64> {
        self.0.values().flat_map(|n| n.host.iter().chain(&n.superseded)).map(|&(at, _)| at).filter(|&at| at > self.1.through).min()
    }
    // Every navigation planned so far due, the navigation turn run or not.
    pub(crate) fn make_all_due(&mut self) {
        self.1.through = crate::navigation_plan::planned_so_far();
    }
    // Every navigation of the frames of realm `cid`'s window planned so far due, the navigation turn run or not, and those the
    // host plans of other windows' frames set aside (`put_back`).
    pub(crate) fn set_aside_beyond(arena: &mut crate::dom::RealmArena, cid: i32) {
        let hosted = arena.frame_navigations.0.iter().filter(|(_, n)| n.host.is_some() || n.superseded.is_some());
        let beyond: Vec<NodeId> = hosted.map(|(&c, _)| c).filter(|&c| arena.get(c).is_some_and(|n| arena.top_level_realm(n.realm) != cid)).collect();
        let frames = &mut arena.frame_navigations;
        for c in beyond {
            let Some(n) = frames.0.get_mut(&c) else { continue };
            frames.1.aside.push((c, n.host.take(), n.superseded.take()));
        }
        frames.make_all_due();
    }
    // …planned again, but where the frame has another planned since.
    pub(crate) fn put_back(&mut self) {
        for (c, host, superseded) in std::mem::take(&mut self.1.aside) {
            let n = self.0.entry(c).or_default();
            n.host = n.host.take().or(host);
            n.superseded = n.superseded.take().or(superseded);
        }
    }
    // Whether a navigation planned in order `at` is due: the navigation turn has run since.
    pub(crate) fn due(&self, at: u64) -> bool {
        at <= self.1.through
    }
    // The order the first form's submission the host plans into a frame was planned in, none for none.
    pub(crate) fn first_submission(&self) -> Option<u64> {
        self.0.values().filter_map(|n| n.host.as_ref().filter(|(_, h)| matches!(h, HostNavigation::Submit { .. })).map(|&(at, _)| at)).min()
    }
    // …and it taken, with the container it navigates.
    pub(crate) fn take_submission(&mut self, at: u64) -> Option<(NodeId, v8::Global<v8::Value>, i32, FormReferrer, bool)> {
        let (&c, nav) = self.0.iter_mut().find(|(_, n)| n.host.as_ref().is_some_and(|&(planned, _)| planned == at))?;
        let Some((_, HostNavigation::Submit { request, source, referrer, held, delays })) = nav.host.take() else { return None };
        nav.taken = Some(delays);
        Some((c, request, source, referrer, held))
    }
    // The navigation planned of container `c`'s navigable that its document is yet to be asked of, asked from now on: the order
    // it was planned in — and that one let go (navigation_plan.rs `asks_now`, `declined`).
    pub(crate) fn asks_now(&mut self, c: NodeId) -> Option<u64> {
        match self.0.get_mut(&c)?.host.as_mut()? {
            (at, HostNavigation::Navigate { prompted: false, asked: asked @ false, .. }) => {
                *asked = true;
                Some(*at)
            }
            _ => None,
        }
    }
    // …the containers of those planned before `at` that are yet to be asked so, in the order they were planned.
    pub(crate) fn unasked_before(&self, at: u64) -> Vec<NodeId> {
        let unasked = |(&c, n): (&NodeId, &FrameNavigation)| match n.host {
            Some((planned, HostNavigation::Navigate { prompted: false, asked: false, .. })) if planned < at => Some((planned, c)),
            _ => None,
        };
        let mut found: Vec<(u64, NodeId)> = self.0.iter().filter_map(unasked).collect();
        found.sort_unstable_by_key(|&(planned, _)| planned);
        found.into_iter().map(|(_, c)| c).collect()
    }
    pub(crate) fn declined(&mut self, c: NodeId, at: u64) {
        if let Some(nav) = self.0.get_mut(&c) {
            nav.host.take_if(|&mut (planned, _)| planned == at);
        }
    }
    // Whether a form's submission is planned to navigate container `c`'s navigable.
    pub(crate) fn submission_planned(&self, c: NodeId) -> bool {
        matches!(self.0.get(&c).and_then(|n| n.host.as_ref()), Some((_, HostNavigation::Submit { .. })))
    }
    // …one of its own document's, realm `cid`'s.
    pub(crate) fn submits_itself(&self, c: NodeId, cid: i32) -> bool {
        matches!(self.0.get(&c).and_then(|n| n.host.as_ref()), Some((_, HostNavigation::Submit { source, .. })) if *source == cid)
    }
    // …which it plans no more.
    pub(crate) fn drop_submission_into(&mut self, c: NodeId) {
        if let Some(nav) = self.0.get_mut(&c) {
            if nav.host.take_if(|(_, h)| matches!(h, HostNavigation::Submit { .. })).is_some() {
                nav.let_go = None;
            }
        }
    }
    // …those realm `source`'s document made: whether each goes on past it (`held`), and its Referer.
    pub(crate) fn submissions_of(&mut self, source: i32) -> impl Iterator<Item = (&mut bool, &mut FormReferrer)> {
        self.0.values_mut().filter_map(move |nav| match &mut nav.host {
            Some((_, HostNavigation::Submit { source: s, held, referrer, .. })) if *s == source => Some((held, referrer)),
            _ => None,
        })
    }
    fn take_hosted(&mut self) -> Hosted {
        self.0.iter_mut().filter_map(|(&c, n)| n.host.take().map(|h| (c, h))).collect()
    }
    // The page's due tasks about to run before it navigates: the host's navigations kept apart, so they plan anew…
    pub(crate) fn flush_begin(&mut self) {
        self.1.saved = Some(self.take_hosted());
    }
    // …they ran: what they planned kept as flushed, what was planned before back…
    pub(crate) fn flush_end(&mut self) {
        self.1.flushed = Some(self.take_hosted());
        for (c, host) in self.1.saved.take().unwrap_or_default() {
            if let Some(nav) = self.0.get_mut(&c) {
                nav.host = Some(host);
            }
        }
    }
    // …and the navigation committed no document: what they planned put back where nothing was planned since — or
    // (`drop`) let go — whether any was.
    pub(crate) fn flush_restore(&mut self, drop: bool) -> bool {
        let Some(flushed) = self.1.flushed.take().filter(|_| !drop) else { return false };
        let mut restored = false;
        for (c, host) in flushed {
            if let Some(nav) = self.0.get_mut(&c).filter(|n| n.host.is_none()) {
                nav.host = Some(host);
                restored = true;
            }
        }
        restored
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.last.is_empty()
    }
    // Whether the container has any navigation's state.
    pub(crate) fn contains(&self, container: NodeId) -> bool {
        self.0.contains_key(&container)
    }
    // The container — or a form — freed: its navigation let go of with it.
    pub(crate) fn forget(&mut self, container: NodeId) {
        self.0.remove(&container);
        self.1.last.remove(&container);
    }
}

impl RealmArena {
    fn frame_navigation(&mut self, container: NodeId) -> &mut FrameNavigation {
        self.frame_navigations.0.entry(container).or_default()
    }
    // The frames in the documents of realms `parents` whose navigables exist but have no realm made — an `about:blank`
    // frame no script has looked into — which an activation of those documents reaches all the same.
    pub(crate) fn unbuilt_frames(&self, parents: &[i32]) -> Vec<NodeId> {
        let parents: rustc_hash::FxHashSet<i32> = parents.iter().copied().collect();
        let ready = |nav: &FrameNavigation| nav.flags & CONTEXT_READY != 0;
        let in_parents = |c: NodeId| self.get(c).is_some_and(|n| parents.contains(&n.realm));
        self.frame_navigations.0.iter().filter(|&(&c, nav)| ready(nav) && in_parents(c) && self.frame_realm(c).is_none() && self.is_connected(c)).map(|(&c, _)| c).collect()
    }
    // Container `container`'s navigable made now, the last of its document's — an `<iframe>`'s or a `<frame>`'s as its
    // post-insertion step runs, an `<object>`'s or an `<embed>`'s as its resource's document is made.
    pub(crate) fn order_navigable(&mut self, container: NodeId) {
        self.frame_navigations.1.navigables += 1;
        let order = self.frame_navigations.1.navigables;
        self.frame_navigation(container).order = Some(order);
    }
    // The containers whose navigables are made, each after its place in the order they were (`FrameNavigation::order`), as
    // the map has them.
    pub(crate) fn navigable_orders(&self) -> impl Iterator<Item = (u64, NodeId)> + '_ {
        self.frame_navigations.0.iter().filter_map(|(&c, nav)| nav.order.map(|order| (order, c)))
    }
    // …and container `container`'s place among them, none for one whose navigable is not made.
    pub(crate) fn navigable_order(&self, container: NodeId) -> Option<u64> {
        self.frame_navigations.0.get(&container).and_then(|nav| nav.order)
    }
    // …one more activation notification reaching such a frame's window, its last at `at` on the event loop's clock…
    pub(crate) fn note_unbuilt_activation(&mut self, container: NodeId, at: f64) {
        let nav = self.frame_navigation(container);
        nav.activation = Some((at, nav.activation.map_or(0, |(_, n)| n) + 1));
    }
    // …its activation consumed (negative infinity), where it had one…
    pub(crate) fn consume_unbuilt_activation(&mut self, container: NodeId) {
        if let Some((at, _)) = self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.activation.as_mut()) {
            *at = f64::NEG_INFINITY;
        }
    }
    // …and what it had, taken as its realm is made.
    pub(crate) fn take_unbuilt_activation(&mut self, container: NodeId) -> Option<(f64, u32)> {
        self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.activation.take())
    }
    // …and when its initial about:blank document was made (`FrameNavigation::created`), taken as its realm is.
    pub(crate) fn take_unbuilt_creation(&mut self, container: NodeId) -> Option<f64> {
        self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.created.take())
    }
    // …and those of containers freed with their realm let go of (a realm's nodes are freed together, past `free_node`).
    pub(crate) fn forget_freed_frame_navigations(&mut self) {
        let freed: Vec<NodeId> = self.frame_navigations.0.keys().copied().filter(|&c| self.get(c).is_none()).collect();
        for container in freed {
            self.frame_navigations.0.remove(&container);
        }
        let freed: Vec<NodeId> = self.frame_navigations.1.last.keys().copied().filter(|&f| self.get(f).is_none()).collect();
        for form in freed {
            self.frame_navigations.1.last.remove(&form);
        }
        let mut put_off = std::mem::take(&mut self.frame_navigations.1.put_off);
        put_off.retain(|p| self.get(p.container).is_some());
        self.frame_navigations.1.put_off = put_off;
    }
    // HTML "will lazy load element steps" of the frame `container`, in document `doc`, as its attributes are processed —
    // `initial`, as it is inserted, when one that navigates to about:blank loads there and then: whether its navigation is put
    // off, the frame's until it nears the viewport, its `loading` turns eager or another navigation of it begins.
    // None of a frame whose document's scripts don't run.
    // (…the load of its container's document waiting for nothing of it meanwhile, but for all of it once it has begun: Chrome 159
    // and Firefox 162, where HTML's "current navigation was lazy loaded" has it wait for none of that either; and one under way
    // already goes on to its end: both)
    fn put_off(&mut self, container: NodeId, doc: Option<NodeId>, initial: bool) -> bool {
        self.let_lazy_go(container);
        let Some(doc) = doc.or_else(|| Some(self.root_of(container)).filter(|&root| self.get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document))) else { return false };
        let lazy = self.get(container).is_some_and(|n| n.is_html_named("iframe") && crate::image_requests::loads_lazily(n))
            && self.is_connected(container)
            && !(initial && self.navigates_to_blank(container, Some(doc)))
            && self.scripting_enabled(doc);
        let Some(node) = self.get(container).filter(|_| lazy) else { return false };
        let referrer_policy = crate::url_ops::referrer_policy_attribute(node);
        let src = if srcdoc(node).is_some() { None } else { Some(resource_attribute(node).unwrap_or_default().to_owned()) };
        let url = src.map(|src| self.parse_document_url(doc, &src).filter(|_| !src.is_empty()).map_or_else(|| "about:blank".to_owned(), |url| url.href().to_owned()));
        self.set_frame_nav(container, PUT_OFF, true);
        self.frame_navigations.1.put_off.push(PutOff { container, url, referrer_policy, initial, seen: false });
        true
    }
    // …put off no more, where it was: begun now, or another of the frame's navigable in its place (`forget_lazy`: HTML
    // "navigate" sets its container's lazy load resumption steps to null).
    fn let_lazy_go(&mut self, container: NodeId) -> Option<PutOff> {
        if !self.frame_nav_has(container, PUT_OFF) {
            return None;
        }
        self.set_frame_nav(container, PUT_OFF, false);
        let put_off = &mut self.frame_navigations.1.put_off;
        put_off.iter().position(|p| p.container == container).map(|at| put_off.remove(at))
    }
    // …nor what it was put off with kept, where it has begun (`FrameNavigation::resumed`).
    fn forget_lazy(&mut self, container: NodeId) {
        self.let_lazy_go(container);
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            nav.resumed = None;
        }
    }
    // …by a navigation of the frame of realm `cid` that makes no document of its own: to a fragment, or to a `javascript:` URL.
    pub(crate) fn let_lazy_frame_go(&mut self, cid: i32) {
        if let Some(container) = self.live_container(cid) {
            self.let_lazy_go(container);
        }
    }
    // Whether a frame of realm `cid`'s document was put off since its last rendering update, which is to look at it.
    pub(crate) fn lazy_frames_unseen(&self, cid: i32) -> bool {
        self.frame_navigations.1.put_off.iter().any(|p| !p.seen && self.get(p.container).is_some_and(|n| n.realm == cid))
    }
}

// __dom.lazyFramesDue() -> the frames of the calling realm's document that were put off and are near the viewport now, at the
// rendering update, its layout current (image_requests.rs `lazy_due`): their navigations the bindings' to begin
// (`lazyFrameResumes`).
fn lazy_frames_due(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut put_off = std::mem::take(&mut arena.frame_navigations.1.put_off);
    let ours = put_off.iter_mut().filter(|p| arena.get(p.container).is_some_and(|n| n.realm == cid));
    let waiting = ours
        .map(|p| {
            p.seen = true;
            p.container
        })
        .collect();
    arena.frame_navigations.1.put_off = put_off;
    let due = crate::image_requests::lazy_due(scope, cid, waiting);
    rv.set(crate::dom::nodes_value(scope, cid, &due));
}
// __dom.lazyFrameResumes(containerNid) -> LAZY_*: its navigation put off begun now, to the URL and under the referrer policy it was
// put off with — as that of its insertion, whose build replaces the initial about:blank document a script may have read since,
// or as its attributes' (`frameAttributesNavigate`) — or none put off.
const LAZY_NONE: u32 = 0;
const LAZY_INITIAL: u32 = 1;
const LAZY_ATTRIBUTES: u32 = 2;
fn lazy_frame_resumes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(LAZY_NONE);
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let Some(PutOff { url, referrer_policy, initial, .. }) = arena.let_lazy_go(container) else { return };
    let begun = arena.frame_realm(container).is_some();
    let srcdoc = arena.get(container).and_then(srcdoc).map(str::to_owned);
    arena.frame_navigation(container).resumed = Some((url.clone(), referrer_policy));
    begin(arena, container);
    let nav = arena.frame_navigation(container);
    nav.flags &= !SRC_REFUSED;
    if initial {
        nav.src = Some(url.map(|url| url.encode_utf16().collect()));
        nav.srcdoc = Some(srcdoc);
        if begun {
            nav.flags |= COMMIT_PENDING;
        }
    }
    rv.set_uint32(if initial { LAZY_INITIAL } else { LAZY_ATTRIBUTES });
}
// __dom.frameAttributeSrc(containerNid) -> the URL its attributes navigate it to, as they give it — as they gave it, one lazy
// loading put off — null for none.
fn frame_attribute_src(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    if let Some(src) = attribute_src(crate::dom::realm(scope, cid), container) {
        rv.set(crate::subresource_obtain::text(scope, &src));
    }
}
fn attribute_src(arena: &RealmArena, container: NodeId) -> Option<String> {
    match arena.frame_navigations.0.get(&container).and_then(|nav| nav.resumed.as_ref()) {
        Some((url, _)) => url.clone(),
        None => arena.get(container).and_then(resource_attribute).map(str::to_owned),
    }
}
impl RealmArena {
    // The referrer policy the container's navigation is made under (HTML "process the iframe attributes"): its `referrerpolicy`'s
    // — as it was, of one lazy loading put off.
    pub(crate) fn frame_referrer_policy(&self, container: NodeId) -> &'static str {
        match self.frame_navigations.0.get(&container).and_then(|nav| nav.resumed.as_ref()) {
            Some(&(_, policy)) => policy,
            None => self.get(container).map_or("", crate::url_ops::referrer_policy_attribute),
        }
    }
    // The Referer of the container's navigation under way: as it began (`FrameNavigation::referrer`), else as its document
    // sends one now.
    pub(crate) fn frame_referrer(&mut self, container: NodeId) -> (String, String) {
        match self.frame_navigations.0.get(&container).and_then(|nav| nav.referrer.clone()) {
            Some(referrer) => referrer,
            None => self.frame_referrer_now(container),
        }
    }
    fn frame_referrer_now(&mut self, container: NodeId) -> (String, String) {
        let (entered, policy) = (self.cur(), self.frame_referrer_policy(container));
        let referrer = crate::referrer::navigation_referrer(self, self.get(container).map_or(0, |n| n.realm), policy);
        self.enter(entered);
        referrer
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "frameLoadBegin", frame_load_begin);
    crate::dom::register(scope, ns, "frameLoadNext", frame_load_next);
    crate::dom::register(scope, ns, "renavigateFrame", renavigate_frame);
    crate::dom::register(scope, ns, "frameLoadGate", frame_load_gate);
    crate::dom::register(scope, ns, "frameNav", frame_nav);
    crate::dom::register(scope, ns, "takeHeldJavascript", take_held_javascript);
    crate::dom::register(scope, ns, "frameAttributesNavigate", frame_attributes_navigate);
    crate::dom::register(scope, ns, "takeSwDeferredFrames", take_sw_deferred_frames);
    crate::dom::register(scope, ns, "swDeferredReplays", sw_deferred_replays);
    crate::dom::register(scope, ns, "setFrameNav", set_frame_nav);
    crate::dom::register(scope, ns, "loadDelaySettled", load_delay_settled);
    crate::dom::register(scope, ns, "loadDelayedNow", load_delayed_now);
    crate::dom::register(scope, ns, "loadDueIn", load_due_in);
    crate::dom::register(scope, ns, "loadWaitsOnImages", load_waits_on_images);
    crate::dom::register(scope, ns, "loadTaskOwes", load_task_owes);
    crate::dom::register(scope, ns, "loadTaskPays", load_task_pays);
    crate::dom::register(scope, ns, "supersedeFrameNav", supersede_frame_nav);
    crate::dom::register(scope, ns, "containerDiscarding", container_discarding);
    crate::dom::register(scope, ns, "containerDiscarded", container_discarded);
    crate::dom::register(scope, ns, "frameNavUrl", frame_nav_url);
    crate::dom::register(scope, ns, "setFrameNavUrl", set_frame_nav_url);
    crate::dom::register(scope, ns, "frameLoadFired", frame_load_fired);
    crate::dom::register(scope, ns, "hostCommitBegins", host_commit_begins);
    crate::dom::register(scope, ns, "frameSrcdocCommits", frame_srcdoc_commits);
    crate::dom::register(scope, ns, "frameLoadingSrcdoc", frame_loading_srcdoc);
    crate::dom::register(scope, ns, "frameTraversalSrcdoc", frame_traversal_srcdoc);
    crate::dom::register(scope, ns, "frameNavigationContainer", frame_navigation_container);
    crate::dom::register(scope, ns, "cancelFrameNavigation", cancel_frame_navigation);
    crate::dom::register(scope, ns, "stopFrameLoading", stop_frame_loading);
    crate::dom::register(scope, ns, "stopChildFramesLoading", stop_child_frames_loading);
    crate::dom::register(scope, ns, "navigationTurnQueued", navigation_turn_queued);
    crate::dom::register(scope, ns, "navigationTurnDelay", navigation_turn_delay);
    crate::dom::register(scope, ns, "navigationTurnKey", navigation_turn_key);
    crate::dom::register(scope, ns, "navigationTurnRan", navigation_turn_ran);
    let turn_due = crate::dom::dom(scope).arena.frame_navigations.1.turn_due.store();
    crate::dom::view_word(scope, ns, "navigationTurnDue", turn_due);
    crate::dom::register(scope, ns, "frameNavAsks", frame_nav_asks);
    crate::dom::register(scope, ns, "frameNavigationFinalized", frame_navigation_finalized);
    crate::dom::register(scope, ns, "takeFrameNavigations", take_frame_navigations);
    crate::dom::register(scope, ns, "frameContent", frame_content);
    crate::dom::register(scope, ns, "setFrameContent", set_frame_content);
    crate::dom::register(scope, ns, "frameBlobLoaded", frame_blob_loaded);
    crate::dom::register(scope, ns, "processFrameSrc", process_frame_src);
    crate::dom::register(scope, ns, "lazyFramesDue", lazy_frames_due);
    crate::dom::register(scope, ns, "lazyFrameResumes", lazy_frame_resumes);
    crate::dom::register(scope, ns, "frameAttributeSrc", frame_attribute_src);
    crate::dom::register(scope, ns, "releaseFrameTarget", release_frame_target);
}

// HTML "shared attribute processing steps for iframe and frame elements" step 3, as the frame `container`'s attributes
// are processed — it is inserted, its `src` or `srcdoc` set or removed: whether its `src` names a document two navigables
// among the inclusive ancestors of its node navigable have, fragments aside (`RealmArena::ancestor_documents_at`), so that
// the steps return null and it navigates nowhere — no document but the one it has, and no `load`. Not for a frame with
// a `srcdoc`, nor one a navigation already carries a document for (a `javascript:` URL's), nor one in no document (it has
// no navigable); and not where the URL matches about:blank — which an empty or absent `src` is too — though the step
// matches that as well: an iframe in an about:blank document would never load, where Chrome and Firefox load it.
// Two, over HTML's text on purpose ("If the document's node navigable has an inclusive ancestor navigable whose active
// document's URL equals url with exclude fragments set to true, then return null", which one is enough for): Chrome and
// Firefox let a document frame itself once, and stop there (measured 2026-12-24; frame_recursion_spec.rb).
// …nor a local file's from a page that is none (`RealmArena::local_file_refused`), either.
fn src_leads_nowhere(arena: &mut crate::dom::RealmArena, container: NodeId) -> bool {
    let Some(node) = arena.get(container).filter(|n| !carries_document(arena, container) && srcdoc(n).is_none()) else { return false };
    let (realm, src) = (node.realm, node.plain_attr("src").unwrap_or_default().to_owned());
    let doc = arena.shadow_including_root(container);
    if src.is_empty() || arena.get(doc).is_none_or(|n| n.kind != crate::dom::NodeKind::Document) {
        return false;
    }
    let Some(url) = arena.parse_document_url(doc, &src) else { return false };
    !crate::url_ops::matches_about_blank(&url) && (arena.ancestor_documents_at(realm, url.href()) > 1 || arena.local_file_refused(realm, url.href()))
}
// A navigation of the container begins — its attributes processed, a scripted navigation of it, one its document makes
// of itself: what the document it makes takes of the container taken now (HTML "navigate": "snapshot target snapshot
// params").
fn begin(arena: &mut crate::dom::RealmArena, container: NodeId) {
    let target = arena.target_snapshot(container);
    let activated = arena.get(container).is_some_and(|n| arena.transiently_activated(n.realm));
    // (…an `<object>`'s or an `<embed>`'s made in a task of its own, by its document as it is then: HTML, and Chrome)
    let referrer = (!arena.get(container).is_some_and(|n| n.is_plugin())).then(|| arena.frame_referrer_now(container));
    let nav = arena.frame_navigation(container);
    nav.target = Some(target);
    nav.activated = activated;
    nav.referrer = referrer;
    nav.source = None;
}
// The frame `container` its document's parser inserted, its attributes being processed (`processFrameSrc`): where it stands in
// the document noted, and, that document made again by a traversal, the nested history of the frame that stood there taken
// up — its document its active entry's from the start, of whatever URL its attributes name now, one `src_leads_nowhere`
// refuses among them (Chrome and Firefox: `<iframe src=a>` gone on to b, its page left and come back to, is at b, `a` never
// fetched) — but where they name a `javascript:` URL, which its initial about:blank runs again (Chrome). Whether it did.
fn place_parsed_frame(arena: &mut crate::dom::RealmArena, cid: i32, container: NodeId) -> bool {
    let Some(node) = arena.get(container).filter(|n| n.is_frame()) else { return false };
    let name = node.plain_attr_units("name").unwrap_or_default();
    let script = srcdoc(node).is_none() && node.plain_attr("src").is_some_and(|src| crate::url_ops::is_javascript_url(src));
    let placed = arena.placed_frames.entry(name.clone()).or_default();
    let place = FramePlace { name, nth: *placed };
    *placed += 1;
    arena.frame_navigation(container).place = Some(place.clone());
    if script || !crate::session_history::restores_frames_of(arena, cid) {
        return false;
    }
    let nav = arena.reserve_navigable(container);
    let restores = crate::session_history::adopt_nested_history(arena, cid, nav, &place);
    let taken = restores.is_some();
    arena.frame_navigation(container).restores = restores;
    taken
}
impl crate::dom::RealmArena {
    // The container's `sandbox` attribute, None for none: an `iframe`'s alone, no other container of a navigable — a
    // `frame`, an `object`, an `embed` — having one (HTML "determining the creation sandboxing flags": "If embedder is an
    // iframe element, …").
    pub(crate) fn sandbox_attribute(&self, container: NodeId) -> Option<&str> {
        self.get(container).filter(|n| n.is_html_named("iframe"))?.plain_attr("sandbox")
    }
    // HTML "snapshot target snapshot params" of the container now — its referrer policy an `iframe`'s alone too ("determine
    // the iframe element referrer policy").
    pub(crate) fn target_snapshot(&self, container: NodeId) -> TargetSnapshot {
        let iframe = self.get(container).filter(|n| n.is_html_named("iframe"));
        TargetSnapshot {
            sandbox: self.sandbox_attribute(container).map(str::to_owned),
            referrer_policy: iframe.map_or("", crate::url_ops::referrer_policy_attribute),
        }
    }
    // What the document the container's navigation makes takes of it: as the navigation under way began, else — one whose
    // start took none, a host's — as it is.
    pub(crate) fn frame_target(&self, container: NodeId) -> TargetSnapshot {
        let begun = self.frame_navigations.0.get(&container).and_then(|nav| nav.target.clone());
        begun.unwrap_or_else(|| self.target_snapshot(container))
    }
    // …and the policy container of the document that began it, taken by the document it makes — none where its
    // container's document began it (`FrameNavigation::source`).
    pub(crate) fn take_frame_source(&mut self, container: NodeId) -> Option<(String, Option<String>)> {
        self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.source.take())
    }
    // …and the one its initial about:blank document clones, likewise.
    pub(crate) fn frame_creator(&self, container: NodeId) -> Option<(String, Option<String>)> {
        self.frame_navigations.0.get(&container).and_then(|nav| nav.creator.clone())
    }
    // The policy container of realm `realm`'s document about to be changed by a `<meta>` of its own: what the documents of
    // its frames clone was read as each navigation began, and as the frame's initial about:blank was made (HTML's source
    // snapshot params, "create a new browsing context and document"), so those not made yet are kept the one it has now.
    pub(crate) fn keep_frame_sources(&mut self, realm: i32) {
        let waits = |arena: &RealmArena, c: NodeId, nav: &FrameNavigation| nav.created.is_some() && arena.frame_realm(c).is_none() || nav.flags & (COMMIT_PENDING | BUILD_QUEUED) != 0;
        let waiting: Vec<NodeId> = self.frame_navigations.0.iter().filter(|(c, nav)| waits(self, **c, nav)).map(|(&c, _)| c).collect();
        if waiting.is_empty() {
            return;
        }
        let policies = crate::referrer::policy_container(self, realm);
        for container in waiting {
            let unmade = self.frame_realm(container).is_none();
            let nav = self.frame_navigation(container);
            nav.source.get_or_insert_with(|| policies.clone());
            if unmade {
                nav.creator.get_or_insert_with(|| policies.clone());
            }
        }
    }
    // …taken by the document it makes: the next navigation's its own.
    pub(crate) fn take_frame_target(&mut self, container: NodeId) -> TargetSnapshot {
        let begun = self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.target.take());
        begun.unwrap_or_else(|| self.target_snapshot(container))
    }
}
// Whether the navigation of the container under way began with its document's window activated
// (`FrameNavigation::activated`).
impl RealmArena {
    pub(crate) fn frame_navigation_activated(&self, container: NodeId) -> bool {
        self.frame_navigations.0.get(&container).is_some_and(|nav| nav.activated)
    }
    pub(crate) fn frame_srcdoc_fragment(&self, container: NodeId) -> String {
        self.frame_navigations.0.get(&container).map_or_else(String::new, |nav| nav.srcdoc_fragment.clone())
    }
    // Where the container's parser left it (`FrameNavigation::place`)…
    pub(crate) fn frame_place(&self, container: NodeId) -> Option<FramePlace> {
        self.frame_navigations.0.get(&container)?.place.clone()
    }
    // …and the entry its first document is made of (`FrameNavigation::restores`): as its build asks for it, and taken as its
    // response is in.
    pub(crate) fn frame_restores(&self, container: NodeId) -> Option<&(String, Arc<EntryData>)> {
        self.frame_navigations.0.get(&container)?.restores.as_ref()
    }
    pub(crate) fn take_frame_restores(&mut self, container: NodeId) -> Option<(String, Arc<EntryData>)> {
        self.frame_navigations.0.get_mut(&container)?.restores.take()
    }
    // The markup of the about:srcdoc document the container's navigable is at, none for another (`document_srcdoc`).
    pub(crate) fn frame_document_srcdoc(&self, container: NodeId) -> Option<String> {
        self.frame_navigations.0.get(&container).and_then(|nav| nav.document_srcdoc.clone())
    }
}
// __dom.releaseFrameTarget(realm): the navigation of frame realm `realm`'s navigable under way made no document (a 204,
// a download): what it took of the container let go, which a later navigation that takes none of its own (a reload, a
// traversal) would otherwise be made with.
fn release_frame_target(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let arena = &mut crate::dom::dom(scope).arena;
    if let Some(nav) = arena.live_container(realm).and_then(|c| arena.frame_navigations.0.get_mut(&c)) {
        nav.target = None;
        nav.referrer = None;
        nav.source = None;
    }
}
// __dom.processFrameSrc(container, initial, parsed) -> SRC_*: the frame's attributes processed — `initial`, as it is inserted;
// `parsed`, one a parser inserts, which may take up a nested history (`place_parsed_frame`) — where they lead: to a navigation,
// begun; nowhere (`src_leads_nowhere`), which its `src` stays refused by until they are processed again, or a navigation of it
// begins (`SRC_REFUSED`) — a build of it made later, on a read, loads none of it, though the ancestors' URLs have moved
// since, or the `src` was set on it while it was in no document; or to one lazy loading puts off (`RealmArena::put_off`), which
// begins later and leaves the one under way as it is — the event loop then to render, which looks at how far the frame is.
const SRC_NAVIGATES: u32 = 0;
const SRC_NOWHERE: u32 = 1;
const SRC_PUT_OFF: u32 = 2;
fn process_frame_src(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return rv.set_uint32(SRC_NAVIGATES) };
    let doc = crate::node_handle::document_nid(scope, args.get(0));
    let cid = realm_id(scope);
    let (initial, parsed) = (args.get(1).is_true(), args.get(2).is_true());
    let arena = crate::dom::realm(scope, cid);
    let nowhere = src_leads_nowhere(arena, container);
    let restored = parsed && place_parsed_frame(arena, cid, container);
    if !nowhere && !restored && arena.put_off(container, doc, initial) {
        crate::timers::wake(scope);
        return rv.set_uint32(SRC_PUT_OFF);
    }
    arena.forget_lazy(container);
    begin(arena, container);
    let nav = arena.frame_navigation(container);
    if !restored {
        nav.restores = None;
    }
    let refused = nowhere && !restored;
    if refused {
        nav.flags |= SRC_REFUSED;
    } else {
        nav.flags &= !SRC_REFUSED;
    }
    rv.set_uint32(if refused { SRC_NOWHERE } else { SRC_NAVIGATES });
}

// What the document a navigation of the container's navigable to `url` loads of a blob: URL is (`frameBlobLoaded`): the
// snapshot its `location` navigation took (`BLOB_SNAPPED`), the document a reload of it loaded last (`BLOB_KEPT`), or
// neither, the blob the URL names now its bindings' to resolve (`BLOB_RESOLVE`).
const BLOB_RESOLVE: u32 = 0;
const BLOB_SNAPPED: u32 = 1;
const BLOB_KEPT: u32 = 2;
// __dom.frameBlobLoaded(containerNid, url, reload, take) -> BLOB_*: the document the navigation loaded last
// (`CONTENT_LOADED`) the snapshot of `url` it carries — moved out of `CONTENT_PENDING_BLOB` where `take`, else left there
// for the navigation to load — or, for a reload of the same document, kept; else none, for the bindings to set.
fn frame_blob_loaded(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(BLOB_RESOLVE);
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let url = utf16_arg(scope, args.get(1));
    let (reload, take) = (args.get(2).is_true(), args.get(3).is_true());
    let cid = realm_id(scope);
    let Some(nav) = crate::dom::realm(scope, cid).frame_navigations.0.get_mut(&container) else { return };
    let answer = if nav.contents[CONTENT_PENDING_BLOB].as_ref().is_some_and(|c| c.url == url) {
        nav.contents[CONTENT_LOADED] = if take { nav.contents[CONTENT_PENDING_BLOB].take() } else { nav.contents[CONTENT_PENDING_BLOB].clone() };
        BLOB_SNAPPED
    } else if reload && nav.contents[CONTENT_LOADED].as_ref().is_some_and(|c| unfragmented(&c.url) == unfragmented(&url)) {
        BLOB_KEPT
    } else {
        nav.contents[CONTENT_LOADED] = None;
        BLOB_RESOLVE
    };
    rv.set_uint32(answer);
}

// __dom.frameContent(containerNid, slot, take) -> the document the navigation carries in `slot` — `[url,
// bytes, contentType]`, its bytes a Uint8Array — or null for none; taken (`take`): carried no more.
fn frame_content(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_null() };
    let slot = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let take = args.get(2).is_true();
    let cid = realm_id(scope);
    let content = crate::dom::realm(scope, cid).frame_navigations.0.get_mut(&container).and_then(|nav| nav.contents.get_mut(slot)).and_then(|c| if take { c.take() } else { c.clone() });
    let Some(content) = content else { return rv.set_null() };
    let url = utf16_value(scope, &content.url);
    let bytes = crate::dom::u8_array(scope, content.bytes);
    let content_type = utf16_value(scope, &content.content_type);
    rv.set(v8::Array::new_with_elements(scope, &[url, bytes, content_type]).into());
}

// The blob a navigation of container `container`'s navigable to a `blob:` URL took as it began, `(url, bytes, type)`,
// carried as its pending blob (`CONTENT_PENDING_BLOB`) — none where it took none, an earlier one's dropped all the same
// (blob_urls.rs `carry_navigation_blob`).
pub(crate) fn carry_pending_blob(scope: &mut v8::PinScope<'_, '_>, container: NodeId, blob: Option<(String, Vec<u8>, String)>) {
    let arena = &mut crate::dom::dom(scope).arena;
    let content = blob.map(|(url, bytes, ty)| Content { url: url.encode_utf16().collect(), bytes, content_type: ty.encode_utf16().collect(), ..Content::default() });
    if content.is_none() && !arena.frame_navigations.0.contains_key(&container) {
        return;
    }
    arena.frame_navigation(container).contents[CONTENT_PENDING_BLOB] = content;
}

impl RealmArena {
    // …the one it carries, and put back.
    pub(crate) fn pending_blob(&self, container: NodeId) -> Option<Content> {
        self.frame_navigations.0.get(&container).and_then(|nav| nav.contents[CONTENT_PENDING_BLOB].clone())
    }
    pub(crate) fn set_pending_blob(&mut self, container: NodeId, blob: Option<Content>) {
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            nav.contents[CONTENT_PENDING_BLOB] = blob;
        }
    }
}

// Whether the navigation of `container`'s navigable carries the document it is to load (`CONTENT_NAV`), not loaded yet.
pub(crate) fn carries_document(arena: &RealmArena, container: NodeId) -> bool {
    arena.frame_navigations.0.get(&container).is_some_and(|nav| nav.contents[CONTENT_NAV].is_some())
}
// A `javascript:` URL's string result, `markup`, the document the navigation of `container`'s navigable carries at `url`, made
// with the policy container `policies` (`CONTENT_NAV`).
pub(crate) fn carry_document(arena: &mut RealmArena, container: NodeId, url: &str, markup: String, policies: (String, Option<String>)) {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    arena.frame_navigation(container).contents[CONTENT_NAV] = Some(Content {
        url: units(url),
        bytes: markup.into_bytes(),
        content_type: units("text/html;charset=utf-8"),
        policies: Some(policies),
    });
}

// __dom.setFrameContent(containerNid, slot, url, bytes, contentType) — the document the navigation carries in
// `slot`: `url`, `bytes` (a Uint8Array), `contentType`; none where no bytes are given (`setFrameContent(nid, slot)`).
fn set_frame_content(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let slot = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    if slot >= CONTENT_SLOTS {
        return;
    }
    let content = v8::Local::<v8::ArrayBufferView>::try_from(args.get(3)).ok().map(|view| {
        let mut bytes = vec![0u8; view.byte_length()];
        view.copy_contents(&mut bytes);
        let url = utf16_arg(scope, args.get(2));
        let content_type = utf16_arg(scope, args.get(4));
        Content { url, bytes, content_type, policies: None }
    });
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    // (…none carried by a container with no navigation state: nothing to make for it)
    if content.is_none() && !arena.frame_navigations.0.contains_key(&container) {
        return;
    }
    arena.frame_navigation(container).contents[slot] = content;
}

// A form's submission of realm `source`'s document, its request as the bindings made it, planned for the host to navigate
// container `container`'s navigable to, replacing what that planned — and, for an interactive submission (a submit button's,
// an implicit one — not `form.submit()`), the form's last plan on whichever navigable it was for (form-double-submit;
// form.submit() to several frames navigates them all). Its parser goes on: HTML "plan to navigate" queues the navigation that
// aborts it (Chrome and Firefox run the rest of a frame's script and its markup after). `mails` whether its action is a
// `mailto:` URL. Whether it is the frame's document's own, past its parse: what lets its container's document load
// (`let_container_load`).
pub(crate) fn plan_frame_submission(
    scope: &mut v8::PinScope<'_, '_>,
    source: i32,
    container: NodeId,
    form: NodeId,
    request: v8::Global<v8::Value>,
    referrer: FormReferrer,
    interactive: bool,
    mails: bool,
) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    // (…its insertion's request on its way too where another document's script submits: one of the document it is in may yet
    // come before it, in the turn that inserted it — Chrome 159 and Firefox 162 part there)
    let requested = arena.frame_realm(container).is_some() || arena.get(container).is_some_and(|n| n.realm != source);
    let begun = arena.supersede_attribute_navigation(container).filter(|_| requested);
    arena.forget_lazy(container);
    // (…one begun from within the frame, a document nested in its own too, none of its container's document's load once its
    // document's parse is over: that load first, Chrome and Firefox — but one of a `mailto:` URL, which leaves the frame's
    // document its own load)
    let within = arena.frame_realm(container).is_some_and(|frame| arena.encloses(frame, source));
    let delays = !within || mails || !arena.document_past(container, Lifecycle::is_content_loaded);
    let navs = &mut arena.frame_navigations;
    if interactive {
        if let Some(&(at, other)) = navs.1.last.get(&form).filter(|&&(_, other)| other != container) {
            if let Some(nav) = navs.0.get_mut(&other) {
                nav.host.take_if(|&mut (planned, _)| planned == at);
            }
        }
    }
    let at = crate::navigation_plan::next_planned();
    let nav = navs.0.entry(container).or_default();
    if let Some(begun) = nav.host.take_if(|(_, host)| matches!(host, HostNavigation::Navigate { .. })).or(begun) {
        nav.superseded = Some(begun);
    }
    nav.host = Some((at, HostNavigation::Submit { request, source, referrer, held: false, delays }));
    nav.aborted_document = false;
    navs.1.last.insert(form, (at, container));
    match arena.frame_realm(container) {
        // (…a `javascript:` URL's begun before it ended)
        Some(frame) => {
            crate::session_history::begin_navigation_of(arena, frame, None);
        }
        // (…a frame with no document yet made one at its initial about:blank, none of its `src`, which this replaces)
        None => {
            let nav = arena.frame_navigation(container);
            nav.flags |= SRC_REFUSED;
            (nav.src, nav.srcdoc) = (None, None);
        }
    }
    !delays && arena.frame_realm(container) == Some(source)
}
// The destination of the request of a navigation of `container`'s navigable (HTML "create navigation params by
// fetching"): its local name.
pub(crate) fn destination(arena: &RealmArena, container: NodeId) -> &'static str {
    match arena.get(container).map(|n| &*n.local_name) {
        Some("frame") => "frame",
        Some("object") => "object",
        Some("embed") => "embed",
        _ => "iframe",
    }
}
// __dom.frameNavigationContainer(realm) -> [destination, check]: what the container of frame realm `realm`'s navigable gives a
// navigation of it — its `destination` and the number of its document's CSP check (csp.rs `RequestCheck`),
// null for none.
fn frame_navigation_container(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let arena = &mut crate::dom::dom(scope).arena;
    let destination = arena.live_container(realm).map_or("iframe", |container| destination(arena, container));
    let check = arena.parent_realm(realm).and_then(|parent| arena.enter_known(parent)).and_then(|arena| arena.csp_request_check());
    let items = [crate::subresource_obtain::text(scope, destination), crate::referrer::csp_check_value(scope, check)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.hostCommitBegins(containerNid) -> whether a navigation its attributes began was under way: the document the host's
// navigation made about to run — one its `load` handler begins of the frame after it the frame's next.
fn host_commit_begins(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let pending = arena.frame_nav_has(container, COMMIT_PENDING);
    let nav = arena.frame_navigation(container);
    nav.flags &= !(COMMIT_PENDING | PROMPT_OWED | ASKED);
    (nav.src, nav.srcdoc) = (None, None);
    nav.history = None;
    nav.document_srcdoc = None;
    nav.taken.take_if(|delays| *delays);
    rv.set_bool(pending);
}
// __dom.frameSrcdocCommits(containerNid) — the document the container's build loads about to be made: the markup it loaded
// (`frame_source`) the document's from here, what its entry keeps. __dom.frameLoadingSrcdoc(containerNid) -> that markup,
// null for none. __dom.frameTraversalSrcdoc(containerNid, markup) — a traversal's: what its build loads.
fn frame_srcdoc_commits(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let nav = crate::dom::realm(scope, cid).frame_navigation(container);
    nav.document_srcdoc = nav.loading_srcdoc.take();
}
fn frame_loading_srcdoc(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let srcdoc = crate::dom::realm(scope, cid).frame_navigations.0.get(&container).and_then(|nav| nav.loading_srcdoc.clone());
    if let Some(s) = srcdoc.and_then(|s| v8::String::new(scope, &s)) {
        rv.set(s.into());
    }
}
fn frame_traversal_srcdoc(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let srcdoc = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).frame_navigation(container).traversal_srcdoc = Some(srcdoc);
}
// A navigation of realm `realm`'s navigable begun: its document aborted (`Lifecycle::abort`: HTML "navigate" queues "abort a
// document and its descendants", which a parse that runs to its end here has not left yet) — whether it was, its readiness
// then the caller's to step on (`documentAborted`; none for a realm with no document). (…not as a hyperlink's is planned, a
// task to come: its document is parsed to its end, and aborted once that navigation has asked it whether it may be unloaded,
// Firefox 162 and the text, where Chrome 159 aborts it there and then)
pub(crate) fn abort_document(arena: &mut crate::dom::RealmArena, realm: i32) -> bool {
    let Some(doc) = arena.realm_document(realm) else { return false };
    let waits = arena.end_waits(realm, doc);
    let aborted = arena.document_states.lifecycle_mut(doc).abort(waits);
    if aborted {
        arena.enter(realm).settle_target(doc);
    }
    aborted
}
// A navigation of realm `cid`'s navigable, container `container`'s, to `url` — no fragment of its document, which is navigated
// to at once (location_navigation.rs) — planned for the host (`HostNavigation`), replacing the one it planned (a form's of its
// parent's document among them), begun by the document of realm `initiator`: the Referer it sends and its policy container as it was
// then (referrer.rs `navigation_referrer`, `policy_container`); what it takes of the container (`TargetSnapshot`) and `activated` taken now — whether it was:
// none of a navigable traversing, which HTML "navigate" ignores it for. It ends a `javascript:` URL's begun before it
// (session_history.rs `begin_javascript`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_location(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    container: NodeId,
    url: String,
    replace: bool,
    initiator: i32,
    referrer: (String, String),
    source: (String, Option<String>),
    activated: bool,
    prompted: bool,
) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    if crate::session_history::traversing_of(arena, cid) {
        return false;
    }
    let target = arena.target_snapshot(container);
    let aborted = prompted && abort_document(arena, cid);
    // (…a script's assignment, in the task that set its `src`, has none of that one's request made; a hyperlink's does:
    // Chrome 159 and Firefox 162)
    let begun = if prompted {
        arena.stop_attribute_navigation(container);
        None
    } else {
        arena.supersede_attribute_navigation(container)
    };
    arena.forget_lazy(container);
    let nav = arena.frame_navigation(container);
    let begun = begun.or_else(|| nav.host.take_if(|(_, host)| !prompted && matches!(host, HostNavigation::Navigate { prompted: true, .. })));
    nav.superseded = begun.or(nav.superseded.take());
    nav.aborted_document = aborted;
    let host = HostNavigation::Navigate { url, replace, initiator, referrer, target, activated, container: source, prompted, asked: false };
    nav.host = Some((crate::navigation_plan::next_planned(), host));
    crate::session_history::begin_navigation_of(arena, cid, None);
    true
}
impl RealmArena {
    // Its container's `load` owed, for the document written in the place of one that was to fire none.
    pub(crate) fn owe_container_load(&mut self, container: NodeId) {
        self.set_frame_nav(container, LOAD_OWED, true);
    }
    // Realm `cid`'s document, which a form it submitted in itself past its parse is to replace, holds its container's document's
    // load no more, nor does its container's own: the submission's task run (`letContainerLoad`), or the host having taken it.
    // Whether it is so — not of a navigation planned in its place, nor one of a document nested in it still to be taken, which
    // that one's own load comes ahead of.
    pub(crate) fn let_container_load(&mut self, cid: i32) -> bool {
        let Some(container) = self.live_container(cid) else { return false };
        let undelaying = |nav: &FrameNavigation| match &nav.host {
            Some((_, HostNavigation::Submit { source, delays: false, .. })) => *source == cid,
            Some(_) => false,
            None => nav.taken == Some(false),
        };
        let Some(nav) = self.frame_navigations.0.get_mut(&container).filter(|nav| undelaying(nav)) else { return false };
        nav.let_go = Some(cid);
        true
    }
    // …whether it does.
    fn lets_container_load(&self, cid: i32) -> bool {
        self.live_container(cid).and_then(|container| self.frame_navigations.0.get(&container)).is_some_and(|nav| nav.let_go == Some(cid))
    }
    // Whether the event loop's navigation turn (`Plans::turn`) is its next task.
    pub(crate) fn navigation_turn_next(&self) -> bool {
        self.frame_navigations.1.turn.is_some_and(|key| self.runs_next(key))
    }
    // Whether any navigation of realm `cid`'s navigable is planned.
    pub(crate) fn navigation_planned(&self, cid: i32) -> bool {
        match self.live_container(cid) {
            Some(container) => self.frame_navigations.0.get(&container).is_some_and(|nav| nav.host.is_some()),
            None => self.realm_state(cid).is_some_and(|state| state.navigation_plan.location_planned() || state.navigation_plan.before_load(cid)),
        }
    }
    // Whether a navigation planned of realm `cid`'s navigable that aborted nothing as it was comes ahead of its document's load:
    // a hyperlink's or a form's submission of its own, a submission of a document around it, a page's reload as it was parsed —
    // one of a document nested in it lets it load first (Chrome 159 and Firefox 162), as does another document's hyperlink.
    pub(crate) fn navigates_before_load(&self, cid: i32) -> bool {
        match self.live_container(cid) {
            Some(container) => match self.frame_navigations.0.get(&container).and_then(|n| n.host.as_ref()) {
                Some(&(_, HostNavigation::Submit { source, .. })) => source == cid || !self.encloses(cid, source),
                Some(&(_, HostNavigation::Navigate { prompted: false, initiator, .. })) => initiator == cid,
                _ => false,
            },
            None => self.realm_state(cid).is_some_and(|state| state.navigation_plan.before_load(cid)),
        }
    }
}
// …and a reload of its document, replacing the navigation its navigable planned.
pub(crate) fn plan_reload(arena: &mut crate::dom::RealmArena, cid: i32) {
    let Some(container) = arena.live_container(cid) else { return };
    let aborted = abort_document(arena, cid);
    let entry = crate::session_history::entry_to_reload(arena, cid);
    let url = arena.enter_known(cid).map(|a| a.location.href().to_owned()).unwrap_or_default();
    let nav = arena.frame_navigation(container);
    nav.aborted_document = aborted;
    nav.host = Some((crate::navigation_plan::next_planned(), HostNavigation::Reload { entry, url }));
    arena.frame_navigations.drop_submissions_of(cid);
}
// __dom.navigationTurnQueued() -> whether the event loop's navigation turn is queued and not run yet (`Plans::turn`) — its
// task gone with the realm that queued it is none. __dom.navigationTurnDelay() -> how long one queued now waits, its pace.
// __dom.navigationTurnKey(key): the one queued now. __dom.navigationTurnRan(): it runs, what is planned so far due for the
// host.
fn navigation_turn_queued(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &crate::dom::dom(scope).arena;
    rv.set_bool(arena.frame_navigations.1.turn.is_some_and(|key| arena.realm_state(0).is_some_and(|s| s.timers.holds(key))));
}
fn navigation_turn_delay(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &crate::dom::dom(scope).arena;
    let now = arena.event_loop.clock;
    rv.set_double(if arena.frame_navigations.1.turn_ran == Some(now) { FRAME_NAV_PACE_MS } else { 0.0 });
}
fn navigation_turn_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = args.get(0).integer_value(scope);
    crate::dom::dom(scope).arena.frame_navigations.1.turn = key;
}
fn navigation_turn_ran(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut crate::dom::dom(scope).arena;
    let now = arena.event_loop.clock;
    arena.frame_navigations.make_all_due();
    let plans = &mut arena.frame_navigations.1;
    plans.turn = None;
    plans.turn_ran = Some(now);
    plans.turn_due.set(1);
}
// __dom.takeFrameNavigations(kind) -> the navigations of the kind `kind` ("navigate", "reload") the host planned of
// frames and the navigation turn has made due, in the order they were planned, which none plans any more: `[realm, url,
// replace, initiatorRealm, referrerSource, referrerPolicy, [sandbox], activated, superseded, prompted, unbuilt]` each, a reload's `[realm, url]` —
// realm the frame's now, or its parent's where it has none, its container in `unbuilt` then; sandbox null where the container had
// no attribute.
fn take_frame_navigations(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let reloads = args.get(0).to_rust_string_lossy(scope) == "reload";
    let first = args.get(1).is_true();
    let arena = &mut crate::dom::dom(scope).arena;
    let through = arena.frame_navigations.1.through;
    let wanted = |&(at, ref h): &(u64, HostNavigation)| at <= through && !matches!(h, HostNavigation::Submit { .. }) && matches!(h, HostNavigation::Reload { .. }) == reloads;
    // (…in the order planned; the first alone where `first`)
    let mut due: Vec<(u64, NodeId, bool)> = Vec::new();
    for (&c, n) in &arena.frame_navigations.0 {
        due.extend(n.superseded.as_ref().filter(|h| wanted(h)).map(|&(at, _)| (at, c, true)));
        due.extend(n.host.as_ref().filter(|h| wanted(h)).map(|&(at, _)| (at, c, false)));
    }
    due.sort_by_key(|&(at, ..)| at);
    if first {
        due.truncate(1);
    }
    let mut taken: Vec<(u64, i32, HostNavigation, bool, Option<NodeId>)> = Vec::new();
    for (_, c, superseded) in due {
        let realm = arena.frame_realm(c);
        let Some(nav) = arena.frame_navigations.0.get_mut(&c) else { continue };
        let Some((at, mut host)) = (if superseded { nav.superseded.take() } else { nav.host.take() }) else { continue };
        // (…none of a container whose navigable has no document now, nothing to navigate — but a superseded one's request
        // is made all the same, of the initial about:blank document the submission after it navigates, which no script had
        // looked into: made as that is, location.js `takeFrameNavigations`)
        let Some(realm) = realm else {
            if let Some(parent) = arena.get(c).map(|n| n.realm).filter(|_| superseded) {
                taken.push((at, parent, host, superseded, Some(c)));
            }
            continue;
        };
        // (…its navigation begun now, what the document it makes — or a download its response is — takes of the container
        // as it was planned: `frame_target`, `take_frame_target`)
        if !superseded {
            nav.taken = Some(true);
            if let HostNavigation::Navigate { target, container, .. } = &host {
                nav.target = Some(target.clone());
                nav.source = Some(container.clone());
            }
        }
        FrameNavigations::hold_planned_of(arena, realm);
        if let HostNavigation::Reload { entry: Some(entry), url } = &mut host {
            url.clone_from(&entry.1);
            crate::session_history::return_to_reload(arena, realm, entry.clone());
        }
        taken.push((at, realm, host, superseded, None));
    }
    taken.sort_by_key(|&(at, ..)| at);
    let mut items = Vec::with_capacity(taken.len());
    for (_, realm, host, superseded, unbuilt) in taken {
        let unbuilt = match unbuilt {
            Some(c) => crate::dom::nodes_value(scope, realm, &[c]),
            None => v8::null(scope).into(),
        };
        let realm = v8::Integer::new(scope, realm).into();
        let item = match host {
            HostNavigation::Navigate { url, replace, initiator, referrer, target, activated, prompted, asked, .. } => {
                let sandbox = target.sandbox.map_or_else(|| v8::null(scope).into(), |s| v8::String::new(scope, &s).unwrap().into());
                let item = [
                    realm,
                    v8::String::new(scope, &url).unwrap().into(),
                    v8::Boolean::new(scope, replace).into(),
                    v8::Integer::new(scope, initiator).into(),
                    v8::String::new(scope, &referrer.0).unwrap().into(),
                    v8::String::new(scope, &referrer.1).unwrap().into(),
                    v8::Array::new_with_elements(scope, &[sandbox]).into(),
                    v8::Boolean::new(scope, activated).into(),
                    v8::Boolean::new(scope, superseded).into(),
                    v8::Boolean::new(scope, prompted || asked).into(),
                    unbuilt,
                ];
                v8::Array::new_with_elements(scope, &item).into()
            }
            HostNavigation::Reload { url, .. } => {
                let url = crate::subresource_obtain::text(scope, &url);
                v8::Array::new_with_elements(scope, &[realm, url]).into()
            }
            HostNavigation::Submit { .. } => unreachable!("taken one at a time: `take_submission`"),
        };
        items.push(item);
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.cancelFrameNavigation(containerNid) — another navigation of the container's navigable replaces the one a form
// planned, the one the host planned and the one its attributes began (its `src` set — a navigation of whatever navigable it
// has then — the navigable destroyed with the container's removal, a traversal making its document again: HTML "apply the
// history step" sets its ongoing navigation to "traversal").
fn cancel_frame_navigation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).cancel_frame_navigation(container);
}
impl RealmArena {
    fn cancel_frame_navigation(&mut self, container: NodeId) {
        self.stop_attribute_navigation(container);
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            nav.host = None;
            nav.superseded = None;
        }
    }
}

// The document a `javascript:` URL's string makes of container `container`'s navigable, its navigation from now on
// (javascript_urls.rs `document_op`), ends the one under way: the navigation the host plans to make of it let go, and the one
// its attributes began — but not the form submission it plans to navigate to (`planned`), whose navigation HTML "plan to
// navigate" begins in a task after, ending that one, nor a reload, which is no ongoing navigation (navigation_plan.rs `let_go`).
pub(crate) fn cancel_location(arena: &mut RealmArena, container: NodeId) {
    arena.stop_attribute_navigation(container);
    if let Some(nav) = arena.frame_navigations.0.get_mut(&container) {
        nav.host.take_if(|(_, host)| matches!(host, HostNavigation::Navigate { .. }));
        nav.superseded = None;
    }
}

// __dom.frameLoadFired(containerNid, now, committed) — the element's `load` fires now, at `now` on the virtual clock
// (what paces the next: `frameLoadBegin`) — outside `load_due`: the load its document's delayed own reached it with,
// or (`committed`) the one of a navigation the host committed, which is the navigation it
// awaited completing and its load the once-per-navigation one -> `DUE_*`: paid with no event for a document aborted before
// its own (`load_aborted_in`), and none yet where a committed one's is delayed still, which fires this one after it.
fn frame_load_fired(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let Some(at) = args.get(1).number_value(scope) else { return };
    let committed = args.get(2).is_true();
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let frame = arena.frame_realm(container);
    if committed {
        arena.set_frame_nav(container, LOAD_FIRED, true);
    }
    if arena.load_aborted_in(container) {
        return rv.set_uint32(DUE_PAID);
    }
    if committed && frame.is_some_and(|frame| owe_container_load_of(scope, frame)) {
        return rv.set_uint32(DUE_NONE);
    }
    crate::dom::realm(scope, cid).frame_navigation(container).loaded_at = Some(at);
    rv.set_uint32(DUE_FIRE);
}

// __dom.frameNavAsks(containerNid) -> the realm whose document the container's latest navigation asks now whether it may
// be unloaded (`RealmArena::frame_nav_asks`), -1 for none: the one it owes, no document above it asking already.
fn frame_nav_asks(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_int32(-1) };
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).frame_nav_asks(container, None, -1));
}
impl RealmArena {
    // The realm whose document the navigation `generation` of the container (none: its latest) asks now whether it may be
    // unloaded, `asked` the frame's realm as that navigation began — -1 for none. A superseded one's task asks the document
    // it was to ask where it still is the frame's.
    fn frame_nav_asks(&mut self, container: NodeId, generation: Option<u32>, asked: i32) -> i32 {
        let realm = self.frame_realm(container);
        let latest = generation.is_none_or(|g| self.load_latest(container, g));
        if !latest {
            return if self.is_connected(container) && asked >= 0 && realm == Some(asked) { asked } else { -1 };
        }
        if !self.frame_nav_has(container, PROMPT_OWED) {
            return -1;
        }
        self.set_frame_nav(container, PROMPT_OWED, false);
        realm.filter(|&r| !self.ancestor_unloading(r)).unwrap_or(-1)
    }
}
// What HTML "navigate" makes of the URL the container's attributes give, as they are processed: no entry where the frame
// has no document yet (its first navigation, which its initial about:blank's entry takes), a navigation within its document
// (a fragment of it: no `load`, nothing unloaded), or one that adds an entry or replaces the current one.
const ATTR_NAV_NO_ENTRY: u32 = 0;
const ATTR_NAV_FRAGMENT: u32 = 1;
const ATTR_NAV_PUSH: u32 = 2;
const ATTR_NAV_REPLACE: u32 = 3;
// __dom.frameAttributesNavigate(container) -> `[ATTR_NAV_*, url, kind]`, `url` what the navigation goes to, its `srcdoc`'s
// about:srcdoc, about:blank for none, `kind` what the frame's `navigation` is told it is (navigables.rs `replaces_entry`) —
// or, a fragment's, `load` where the container fires its own for it all the same.
// Replaced where its document is not completely loaded (HTML "navigate an iframe or frame"), and where the URL is its
// document's own and of its origin (HTML "navigate", `auto`): `f.src = f.src` loads again and adds nothing, nor does a
// `srcdoc` set on one at about:srcdoc (Chrome and Firefox, `h` flat).
fn frame_attributes_navigate(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let answer = |scope: &mut v8::PinScope<'_, '_>, mut rv: v8::ReturnValue<'_, v8::Value>, code: u32, url: &str, kind: &str| {
        let items = [v8::Integer::new_from_unsigned(scope, code).into(), crate::subresource_obtain::text(scope, url), crate::subresource_obtain::text(scope, kind)];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    };
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return answer(scope, rv, ATTR_NAV_NO_ENTRY, "", "") };
    let doc = crate::node_handle::document_nid(scope, args.get(0));
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let Some(realm) = arena.frame_realm(container) else { return answer(scope, rv, ATTR_NAV_NO_ENTRY, "", "") };
    let Some(node) = arena.get(container) else { return answer(scope, rv, ATTR_NAV_NO_ENTRY, "", "") };
    let srcdoc = srcdoc(node).is_some();
    let src = attribute_src(arena, container).filter(|s| !s.is_empty() && !srcdoc);
    let root = arena.root_of(container);
    let doc = doc.or_else(|| arena.get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document).then_some(root));
    let url = src.zip(doc).and_then(|(src, doc)| arena.parse_document_url(doc, &src));
    let origin = url.as_ref().map(|u| u.origin());
    let url = match url {
        Some(url) => url.href().to_owned(),
        None if srcdoc => "about:srcdoc".to_owned(),
        None => "about:blank".to_owned(),
    };
    let here = arena.enter_known(realm).map(|a| a.location.href().to_owned()).unwrap_or_default();
    let served = arena.served_origin(cid);
    // (…one of another origin than the container's document's told by the container's `load`, or the page could learn of its
    // URL by none coming: Chrome 159 and WPT navigate-cross-origin-iframe-to-same-url-with-fragment-fire-load-event, where
    // HTML and Firefox 162 fire none)
    if !srcdoc && crate::url_ops::is_fragment_navigation(&here, &url) {
        let inherits = here.starts_with("about:") || origin.is_some_and(|o| o == served);
        return answer(scope, rv, ATTR_NAV_FRAGMENT, &url, if inherits { "" } else { "load" });
    }
    let loaded = arena.realm_document(realm).is_none_or(|d| arena.document_states.lifecycle(d).is_completely_loaded());
    let in_place = !loaded || (here == url && origin.is_none_or(|o| o == served));
    let code = if in_place || arena.replaces_entry(Some(cid), realm, &url) { ATTR_NAV_REPLACE } else { ATTR_NAV_PUSH };
    answer(scope, rv, code, &url, if in_place { "replace" } else { "push" });
}

// __dom.renavigateFrame(containerNid, navFrom, isReload, historyUrl, byAttributes, src, begun, prompted, coming, srcdoc) -> whether
// the navigation's steps go on as a task (`coming`: the container's document queues them), its old document the frame's
// till then — false where none is coming for it, the caller unloading that document now. HTML "navigate" of the
// container's navigable, the steps it runs at once (dom-nodes.js `renavigateFrame`): the response it goes to carried in
// slot `navFrom` (-1: none, its URL fetched), the URL it starts with — `src` (null for none), whatever a beforeunload
// handler writes into the attribute after — `byAttributes` where its attributes' processing makes it (`srcdoc` read again),
// a reload (`isReload`), the session history entry it pushes as it commits (`historyUrl`, null for none), the sandboxing
// its host navigation began with (`begun` `[sandbox]`, empty for a form's submission, which `begin_submission` began), its document asked already (`prompted`); the navigation under way superseded.
// (…`srcdoc` its attribute's value as the attributes' processing began it, null for none)
fn renavigate_frame(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let nav_from = args.get(1).int32_value(scope).unwrap_or(-1);
    let is_reload = args.get(2).is_true();
    let history = args.get(3);
    let history = if history.is_null_or_undefined() { None } else { Some(utf16_arg(scope, history)) };
    let by_attributes = args.get(4).is_true();
    let src = args.get(5);
    let src = if src.is_null_or_undefined() { None } else { Some(utf16_arg(scope, src)) };
    let begun = v8::Local::<v8::Array>::try_from(args.get(6)).ok().map(|a| {
        (a.length() > 0).then(|| a.get_index(scope, 0).filter(|v| !v.is_null_or_undefined()).map(|v| v.to_rust_string_lossy(scope)))
    });
    let (prompted, coming) = (args.get(7).is_true(), args.get(8).is_true());
    let srcdoc = args.get(9);
    let srcdoc = if srcdoc.is_null_or_undefined() { None } else { Some(srcdoc.to_rust_string_lossy(scope)) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let now = arena.target_snapshot(container);
    if by_attributes {
        arena.set_frame_nav(container, URL_NAV, false);
    } else {
        arena.forget_lazy(container);
    }
    // (…a frame's in a document, which has the initial one — a fragment's no other document)
    let blank = || src.as_deref().map(String::from_utf16_lossy).is_none_or(|url| url.is_empty() || !url.contains('#') && crate::url_ops::url_matches_about_blank(&url));
    if !is_reload && nav_from < 0 && arena.is_connected(container) && blank() {
        arena.set_frame_nav(container, NAVIGATED_BLANK, true);
    }
    let resource = by_attributes && !is_reload && nav_from < 0 && arena.get(container).is_some_and(|n| n.is_plugin());
    arena.set_frame_nav(container, RESOURCE_NAV, resource);
    let nav = arena.frame_navigation(container);
    // (…the response carried where it lies already — a javascript: URL's result — kept; a reload's the bytes of the document
    // it loaded last — a blob: URL's, revoked since — where that is the one it reloads, its fragment aside, and none where it
    // went on to another since: that one's URL loaded again)
    if is_reload && nav_from == CONTENT_LOADED as i32 {
        let (kept, reload) = (nav.contents[CONTENT_LOADED].as_ref().map(|c| unfragmented(&c.url)), nav.reload.as_deref().map(unfragmented));
        if kept.is_some() && reload.is_some() && kept != reload {
            nav.contents[CONTENT_LOADED] = None;
        }
    }
    match usize::try_from(nav_from).ok().filter(|&slot| slot < CONTENT_SLOTS) {
        Some(CONTENT_NAV) => {}
        Some(slot) => nav.contents[CONTENT_NAV] = nav.contents[slot].clone(),
        None => nav.contents[CONTENT_NAV] = None,
    }
    nav.flags &= !(LOAD_FIRED | SRC_REFUSED);
    nav.src = Some(src);
    nav.srcdoc = by_attributes.then_some(srcdoc);
    match begun {
        Some(sandbox) => {
            let target = nav.target.get_or_insert(now);
            if let Some(sandbox) = sandbox {
                target.sandbox = sandbox;
            }
            nav.referrer = None;
            nav.activated = false;
        }
        None => {
            begin(arena, container);
            arena.frame_navigation(container).restores = None;
        }
    }
    let nav = arena.frame_navigation(container);
    if is_reload { nav.flags |= RELOAD_NAV } else { nav.flags &= !RELOAD_NAV }
    if history.is_none() {
        nav.flags &= !HISTORY_REPLACE;
    }
    nav.history = history;
    arena.supersede_frame_nav(container);
    crate::session_history::begin_navigation_of(arena, cid, Some(container));
    let later = coming && arena.frame_realm(container).is_some() && arena.is_connected(container);
    arena.set_frame_nav(container, COMMIT_PENDING, later);
    arena.set_frame_nav(container, PROMPT_OWED, later && !prompted);
    arena.set_frame_nav(container, ASKED, later && prompted && by_attributes && !is_reload && nav_from < 0);
    rv.set_bool(later);
}

// __dom.takeHeldJavascript(containerNid) -> the scripts held for the container's build (`hold_javascript`), held no more.
fn take_held_javascript(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let held = crate::dom::realm(scope, cid).frame_navigations.0.get_mut(&container).map(|nav| std::mem::take(&mut nav.javascript)).unwrap_or_default();
    let items: Vec<v8::Local<v8::Value>> = held.iter().map(|source| crate::subresource_obtain::text(scope, source)).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.frameNav(containerNid) -> the container's navigation flags.
fn frame_nav(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let cid = realm_id(scope);
    rv.set_uint32(crate::dom::realm(scope, cid).frame_nav(container));
}

// __dom.takeSwDeferredFrames() -> the containers of the calling realm whose builds are parked on a service worker still
// activating (`DEFERRED_SW`) and not yet handed to a replay — handed now — in the order they were parked: what an
// activation's change replays, each parked until its replay runs (its `FN_DEFERRED_SW` cleared then, the bindings').
fn take_sw_deferred_frames(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let ours: Vec<NodeId> = arena.frame_navigations.0.keys().copied().filter(|&c| arena.get(c).is_some_and(|n| n.realm == cid)).collect();
    let mut parked: Vec<(u32, NodeId)> = Vec::new();
    for container in ours {
        let Some(nav) = arena.frame_navigations.0.get_mut(&container) else { continue };
        if nav.flags & (DEFERRED_SW | DEFERRED_LISTED) == DEFERRED_SW {
            nav.flags |= DEFERRED_LISTED;
            parked.push((nav.deferred_at, container));
        }
    }
    parked.sort_unstable_by_key(|&(at, _)| at);
    let items: Vec<v8::Local<v8::Value>> = parked.iter().map(|(_, id)| v8::Number::new(scope, id.to_f64()).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.swDeferredReplays(containerNid) -> whether a build parked on a service worker still activating begins again now,
// its replay's task come (`takeSwDeferredFrames`): parked no more either way, begun again where the container is still
// connected — its whole navigation's steps, the build re-parking where another worker of its scope is activating.
fn sw_deferred_replays(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    arena.set_frame_nav(container, DEFERRED_SW, false);
    rv.set_bool(arena.is_connected(container));
}

// Whether a connected container of realm `cid`'s documents owes its element's `load`: HTML's iframe, which delays its
// document's load event until its load event steps ran.
// (…and those whose navigable is delaying load events: HTML "navigate" sets a child navigable's "is delaying load
// events" as a navigation of it begins, and "finalize a cross-document navigation" clears it — the document it makes
// delaying by its own load from then on, a navigation that makes none (a 204, a download) delaying nothing — and an
// iframe delays its document's load while its content navigable is delaying load events. Here: a navigation planned of
// it, its location's, its reload's or a form's to it, until the host that took it has finalized it — its response in, the
// page's tasks running as its server takes its time, and the document it makes built: browser.rb
// `consume_pending_frame_nav` — and one to a
// `javascript:` URL whose script is to run still, javascript_urls.rs.)
fn frame_loads_owed(arena: &RealmArena, cid: i32) -> bool {
    arena.frame_navigations.0.iter().any(|(&container, nav)| {
        let owed = nav.flags & LOAD_OWED != 0 && (nav.let_go.is_none() || nav.let_go != arena.frame_realm(container));
        (owed || nav.delaying_load_events() || arena.javascript_due_in(container))
            && arena.get(container).is_some_and(|n| n.realm == cid)
            && arena.is_connected(container)
    })
}
// __dom.frameNavigationFinalized(containerNid) -> the realm of the container's document, to ask about its load again, or
// -1: HTML "finalize a cross-document navigation" of the container's navigable — its plan taken (and the document it
// made, which delays the load by its own from here on, or none: a 204, a download, a failure), landed, or cancelled,
// which every one of those paths answers through — clearing its "is delaying load events" where no later navigation
// of it is planned meanwhile (`delaying_load_events`).
fn frame_navigation_finalized(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = nid_arg(scope, &args, 0).and_then(|container| crate::dom::dom(scope).arena.navigation_finalized(container));
    rv.set_int32(realm.unwrap_or(-1));
}
impl RealmArena {
    // (…the container's load it owed for the document that navigation aborted, and made none in the place of, owed no more)
    fn navigation_finalized(&mut self, container: NodeId) -> Option<i32> {
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            nav.taken = None;
            if nav.host.is_none() {
                nav.let_go = None;
            }
        }
        if self.frame_navigations.0.get(&container).is_some_and(FrameNavigation::delaying_load_events) || self.javascript_due_in(container) {
            return None;
        }
        if self.load_aborted_in(container) && !self.frame_nav_has(container, BUILD_QUEUED | COMMIT_PENDING) {
            self.set_frame_nav(container, LOAD_OWED, false);
        }
        self.get(container).map(|node| node.realm)
    }
    // Whether the script of a `javascript:` URL the container's navigable was navigated to is to run still.
    fn javascript_due_in(&self, container: NodeId) -> bool {
        self.frame_realm(container).and_then(|r| self.realm_state(r)).is_some_and(|state| state.javascript_due > 0)
    }
}
impl FrameNavigation {
    // Whether its navigable is delaying load events: a navigation of it planned, or taken and not finalized yet
    // (`frame_loads_owed`), but a form's that delays none (`HostNavigation::Submit`).
    fn delaying_load_events(&self) -> bool {
        self.taken == Some(true) || self.host.as_ref().is_some_and(|(_, planned)| !matches!(planned, HostNavigation::Submit { delays: false, .. }))
    }
}

// A realm's document's load event: delayed, or delayed and its container's load owed to the parent after it (HTML: a
// child navigable's document delays its container's document's load until its own fired; the container's `load` comes
// after it). `RealmState::load_delay`.
pub(crate) const LOAD_DELAYED: u8 = 1;
pub(crate) const CONTAINER_LOAD_OWED: u8 = 2;

// Realm `cid`'s load delay, the realm entered for it (its state there, made where it had none).
fn load_delay_of<'s>(scope: &'s mut v8::PinScope<'_, '_>, cid: i32) -> &'s mut u8 {
    let arena = crate::dom::realm(scope, cid);
    &mut arena.realm_state_mut(cid).expect("the realm entered").load_delay
}

// Whether realm `realm`'s document has its load delayed — its container's load then owed to its parent after it: what the
// parent's frame load steps leave to it.
fn owe_container_load_of(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> bool {
    let held = load_delay_of(scope, realm);
    let delayed = *held != 0;
    if delayed {
        *held = CONTAINER_LOAD_OWED;
    }
    delayed
}

// The task that fires the calling realm's document's load — "the end"'s, or one a settled delay queued — and then the
// container's load it owes its parent (bridge.entry.js `fireLoadTask`): __dom.loadTaskOwes(due) -> whether it owes it —
// a parsed document's (`due` document_lifecycle.rs `DUE_PARSED`, a settled delay's too) where the parent left that to it
// (`owe_container_load_of`), a written one's (`DUE_WRITTEN`, or held for it) its container's own, but where it was muted — and
// __dom.loadTaskPays(owes, fired, due) -> whether it pays it now, the load fired (`fired`) or not: delayed again, the
// container's left to the load that fires once nothing delays it; a written document's whatever its window's load did,
// which an earlier load of its fired already.
fn load_task_owes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let due = args.get(0).uint32_value(scope).unwrap_or(crate::document_lifecycle::DUE_PARSED);
    let cid = realm_id(scope);
    rv.set_bool(match due {
        crate::document_lifecycle::DUE_PARSED => {
            let owed = *load_delay_of(scope, cid) == CONTAINER_LOAD_OWED;
            let arena = crate::dom::realm(scope, cid);
            owed || arena.realm_document(cid).is_some_and(|doc| arena.document_states.lifecycle(doc).owes_container_load())
        }
        due => due == crate::document_lifecycle::DUE_WRITTEN,
    });
}
fn load_task_pays(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (owes, fired) = (args.get(0).is_true(), args.get(1).is_true());
    let written = args.get(2).uint32_value(scope).is_some_and(|due| due != crate::document_lifecycle::DUE_PARSED);
    let cid = realm_id(scope);
    if !fired {
        let delayed = if owes { owe_container_load_of(scope, cid) } else { *load_delay_of(scope, cid) != 0 };
        if !written || delayed {
            return rv.set_bool(false);
        }
    }
    rv.set_bool(owes);
}

// __dom.loadDelaySettled() -> whether the calling realm's document's load was delayed and nothing delays it now
// (`load_delayed_here`): its load due.
fn load_delay_settled(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.realm_state(cid).is_some_and(|s| s.load_delay != 0) && !arena.load_delayed_here(cid));
}
// __dom.loadDelayedNow() -> whether something delays the calling realm's document's load event now: what
// `load_delayed_by_content` counts, or a load gate's work still to run (load_gates.rs). (…not a `javascript:` URL's script,
// whose task is queued already, and which keeps the load's its place)
fn load_delayed_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.load_delayed_by_content(cid) || arena.realm_state(cid).is_some_and(|s| s.load_gates.pending()));
}
// __dom.loadWaitsOnImages() -> whether the calling realm's document's load — or that of a child navigable's document,
// however deep, as an iframe's delays its container's — still to fire, waits on an image the host is fetching on a thread
// of its own: what a visit waits for in real time (browser.rb `await_document_load`), its landing then on the clock.
fn load_waits_on_images(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(waits_on_images(crate::dom::realm(scope, cid), cid));
}
fn waits_on_images(arena: &RealmArena, cid: i32) -> bool {
    let unloaded = arena.realm_document(cid).is_some_and(|doc| !arena.document_states.lifecycle(doc).is_load_fired());
    unloaded && (arena.images_delay_load(cid) || arena.child_realms(cid).into_iter().any(|kid| waits_on_images(arena, kid)))
}
// __dom.loadDueIn() -> how many ms after now the earliest work the calling realm's document's load still waits on is due —
// 0 for work due now — -1 where its load came, or waits on nothing the event loop is to reach (`load_due_at`): what a
// visit steps the event loop to before it returns (browser.rb `await_document_load`).
fn load_due_in(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let clock = crate::dom::realm(scope, cid).event_loop.clock;
    rv.set_double(load_due_at(scope, cid).map_or(-1.0, |at| (at - clock).max(0.0)));
}
// …when, on the clock, of realm `cid`'s document: a load gate's task (a style sheet's, an `@import` level's, a frame's
// build), a script's landing — and, as HTML's iframe delays its document's load by its content's, the same of a child
// navigable's document, however deep; a container's load owed with none of those due, now. (An image's response is a load gate
// too, due as far after its fetch as its server took: image_requests.rs `land_fetched`.)
fn load_due_at(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<f64> {
    let arena = crate::dom::realm(scope, cid);
    let doc = arena.realm_document(cid)?;
    let lc = arena.document_states.lifecycle(doc);
    if lc.is_load_fired() || lc.is_load_aborted() {
        return None;
    }
    let (now, owed) = (arena.event_loop.now(), frame_loads_owed(arena, cid));
    let mut due = arena.realm_state(cid).and_then(|s| s.load_gates.earliest_due());
    let mut earliest = |at: f64| due = Some(due.map_or(at, |d: f64| d.min(at)));
    let fetches = arena.realm_state(cid).map(|s| s.script_lists.landing_fetches()).unwrap_or_default();
    let kids = arena.child_realms(cid);
    for fetch in fetches {
        if let Some(d) = crate::script_fetch::due_in(scope, cid, fetch) {
            earliest(now + d);
        }
    }
    for kid in kids {
        if let Some(at) = load_due_at(scope, kid) {
            earliest(at);
        }
    }
    // (…a media element's delaying it — its fetch's landing, or its tasks queued now: media.rs `media_load_due` — and a
    // container's load owed with nothing of its content's due — its document still to come — now)
    if let Some(at) = crate::dom::realm(scope, cid).media_load_due(cid) {
        earliest(at);
    }
    due.or(owed.then_some(now))
}
impl RealmArena {
    // Whether realm `cid`'s document has a frame in it.
    pub(crate) fn has_frames(&self, cid: i32) -> bool {
        self.frame_navigations.0.keys().any(|&container| self.get(container).is_some_and(|n| n.realm == cid && self.holds_navigable(container, n)) && self.is_connected(container))
    }
    // Whether something delays realm `cid`'s document's load event now: an image's or an audio's request a service worker
    // is yet to answer (subresource_obtain.rs `obtains_delay_load`), a load gate's work under way or one late that holds it
    // (load_gates.rs), its containers' loads still owed (`frame_loads_owed`), and its child navigables' documents whose own load
    // is delayed, but one that lets it load (`lets_container_load`) — and the script of a `javascript:` URL its navigable was
    // navigated to, a frame's, still to run: `load` follows it, or never comes where its string makes another document (Chrome
    // 159, Firefox 162).
    pub(crate) fn load_delayed_here(&self, cid: i32) -> bool {
        self.realm_state(cid).is_some_and(|s| s.javascript_due > 0) || self.load_delayed_by_content(cid)
    }
    // …by all of it but that script.
    fn load_delayed_by_content(&self, cid: i32) -> bool {
        self.images_delay_load(cid)
            || self.obtains_delay_load(cid)
            || self.media_delays_load(cid)
            || self.realm_state(cid).is_some_and(|s| s.load_gates.running() || s.load_gates.holding())
            || frame_loads_owed(self, cid)
            || self.child_realms(cid).into_iter().any(|kid| self.realm_state(kid).is_some_and(|s| s.load_delay != 0) && !self.lets_container_load(kid))
    }
}

// __dom.setFrameNav(containerNid, flags, on) — sets (`on`) or clears the flags (`RealmArena::set_frame_nav`).
fn set_frame_nav(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let flags = args.get(1).uint32_value(scope).unwrap_or(0);
    let on = args.get(2).boolean_value(scope);
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).set_frame_nav(container, flags, on);
    if flags & CONTEXT_READY != 0 {
        crate::window_indices::reflect(scope, container);
    }
}
impl RealmArena {
    // Whether the next document of the container's navigable is the about:blank it was navigated to (`NAVIGATED_BLANK`), not
    // the initial one a read makes while that navigation's build is still queued.
    pub(crate) fn navigated_blank(&self, container: NodeId) -> bool {
        self.frame_nav(container) & (NAVIGATED_BLANK | BUILD_QUEUED) == NAVIGATED_BLANK
    }
    // The container's navigation's flags, the bindings' (none of the engine's own), and whether it has them…
    fn frame_nav(&self, container: NodeId) -> u32 {
        self.frame_navigations.0.get(&container).map_or(0, |n| n.flags & !DEFERRED_LISTED)
    }
    pub(crate) fn frame_nav_has(&self, container: NodeId, flags: u32) -> bool {
        self.frame_nav(container) & flags != 0
    }
    // …and them set (`on`) or cleared.
    pub(crate) fn set_frame_nav(&mut self, container: NodeId, flags: u32, on: bool) {
        if on {
            let parked = flags & DEFERRED_SW != 0 && self.frame_navigation(container).flags & DEFERRED_SW == 0;
            if parked {
                self.frame_navigations.1.deferrals += 1;
                let at = self.frame_navigations.1.deferrals;
                let nav = self.frame_navigation(container);
                nav.deferred_at = at;
                nav.flags &= !DEFERRED_LISTED;
            }
            if flags & CONTEXT_READY != 0 && !self.frame_nav_has(container, CONTEXT_READY) {
                let now = self.event_loop.now();
                self.frame_navigation(container).created = Some(now);
                self.order_navigable(container);
            }
            self.frame_navigation(container).flags |= flags;
        } else if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            // (…a build parked no more no replay's either)
            let flags = if flags & DEFERRED_SW != 0 { flags | DEFERRED_LISTED } else { flags };
            nav.flags &= !flags;
            // (…its navigable destroyed with its post-insertion step undone — the container removed — and what the window
            // of its initial about:blank document had with it: one inserted again is a new one's)
            if flags & CONTEXT_READY != 0 {
                nav.activation = None;
                nav.created = None;
                nav.creator = None;
                nav.order = None;
            }
        }
    }
}

// HTML "destroy a child navigable" of a container removed from its document, in two steps around the destruction of its
// documents, which is the bindings' (dom-nodes.js `destroyFrame`, deepest first over the nested tree).
// __dom.containerDiscarding(containerNid) -> [realm, ancestorUnloading]: the realm of its document to destroy — and
// whether a document above it is being unloaded, a navigation away whose "unload a document and its descendants" fires
// its pagehide and unload first — or null: no document, or one whose unloading is under way already (a teardown handler
// of its own navigation removing it: that teardown's to finish; its own `beforeunload`: the prompt's to destroy once its
// handlers are done, unload_walks.rs `end_walk`).
fn container_discarding(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let Some(realm) = arena.frame_realm(container).filter(|&r| !arena.unloading(r)) else { return };
    let above = arena.ancestor_unloading(realm);
    let items = [v8::Integer::new(scope, realm).into(), v8::Boolean::new(scope, above).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.containerDiscarded(containerNid) -> [lostProxies, finalizedRealm]: …then its navigable destroyed — `frameElement`
// none from then on, and, between two documents, the WindowProxies of it kept over the last one's window dropped with it
// (`lostProxies`: navigables.rs `lost`) — so that a container inserted again gets a new one, navigated afresh (HTML's
// insertion steps; Chrome), an atomic move, which runs no removal steps, keeping it: its navigation's state cleared (the
// `load` the destroyed one's navigation queued fires for nothing, its browsing context none until the new one's
// post-insertion step makes it — Chrome: a script inserted before it in the same batch reads a null `contentWindow`
// again), its navigation superseded, the one planned of it cancelled and finalized — the realm whose document's load to
// ask about again, or -1 (`frameNavigationFinalized`) — and the documents it carried, a `javascript:` URL's not yet
// loaded and the one loaded last, gone with it: the new one loads its `src`.
fn container_discarded(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let lost = arena.discard_navigable(container);
    arena.forget_lazy(container);
    arena.set_frame_nav(container, LOAD_FIRED | LOAD_OWED | CONTEXT_READY | BUILD_QUEUED | COMMIT_PENDING | PROMPT_OWED | ASKED | NAVIGATED_BLANK, false);
    arena.supersede_frame_nav(container);
    if let Some(state) = arena.get(container).map(|n| n.realm).and_then(|realm| arena.realm_state_mut(realm)) {
        state.load_gates.forget_frame(container);
    }
    crate::session_history::begin_navigation_of(arena, cid, Some(container));
    arena.cancel_frame_navigation(container);
    let finalized = arena.navigation_finalized(container).unwrap_or(-1);
    if let Some(nav) = arena.frame_navigations.0.get_mut(&container) {
        nav.contents[CONTENT_NAV] = None;
        nav.contents[CONTENT_LOADED] = None;
        (nav.src, nav.srcdoc) = (None, None);
        // (…nor the `load` owed for a document it had loaded: Chrome, Firefox)
        nav.runs.iter_mut().for_each(|r| r.loaded = false);
    }
    crate::window_indices::reflect(scope, container);
    let items = [v8::Boolean::new(scope, lost).into(), v8::Integer::new(scope, finalized).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.supersedeFrameNav(containerNid) — another navigation of the container's is its latest: the one under way
// superseded, by a navigation of its own or a host's that committed first — and the element `load` it owed with it, the
// latest one owing its own as it queues it.
// (…and its child navigable's navigation begun, its ongoing one: session_history.rs `begin_navigation_of`)
fn supersede_frame_nav(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    arena.supersede_frame_nav(container);
    crate::session_history::begin_navigation_of(arena, cid, Some(container));
}
// What HTML "stop loading" the container's navigable cancels, where its document's unload counter is 0: for a document
// opened (dom-nodes.js `_open`), whose document open steps stop only "if ongoing navigation is a navigation ID", the
// navigation its attributes began (`stop_attribute_navigation`) and the host's to a URL — a `location`'s, a link's: HTML
// "navigate" begun as they are. Not a form's still planned, which HTML "plan to navigate" queues with no ongoing navigation
// (Firefox; Chrome cancels it), nor a reload (Firefox; Chrome cancels it too).
// `stop()` (`by_stop`) cancels those too, as Chrome and Firefox do, where the text leaves it to inference. Whether there was
// a navigation to stop.
fn stop_frame(arena: &mut RealmArena, cid: i32, container: NodeId, by_stop: bool) -> bool {
    let frame = arena.frame_realm(container);
    if frame.is_some_and(|r| arena.unloading(r)) {
        return false;
    }
    crate::session_history::begin_navigation_of(arena, cid, Some(container));
    let mut stopped = arena.stop_attribute_navigation(container);
    if arena.frame_navigations.0.get(&container).is_some_and(|nav| nav.awaiting_response) {
        arena.supersede_frame_nav(container);
        arena.take_frame_history_url(container);
        stopped = true;
    }
    if let Some(nav) = arena.frame_navigations.0.get_mut(&container) {
        if nav.host.take_if(|(_, host)| by_stop || matches!(host, HostNavigation::Navigate { .. })).is_some() | nav.superseded.take().is_some() {
            stopped = true;
        }
    }
    if let (true, Some(frame)) = (by_stop, frame) {
        stopped |= crate::navigation_plan::drop_routed(arena, frame);
    }
    // (…a frame with no document yet left at its initial about:blank, a read of its window making none of its `src`: Chrome
    // and Firefox)
    if stopped && frame.is_none() {
        let nav = arena.frame_navigation(container);
        nav.flags |= SRC_REFUSED;
        (nav.src, nav.srcdoc) = (None, None);
    }
    stopped
}
// __dom.stopFrameLoading(containerNid, byStop) -> `stop_frame`.
fn stop_frame_loading(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let by_stop = args.get(1).is_true();
    let cid = realm_id(scope);
    rv.set_bool(stop_frame(crate::dom::realm(scope, cid), cid, container, by_stop));
}
// __dom.stopChildFramesLoading() -> the containers in the calling realm's document, and in its frames' documents down, whose
// navigations `stop()` stopped: it cancels "any instances of the fetch algorithm in the context of document", of a frame's
// navigation its parent began among them (Chrome and Firefox cancel them all, by whichever document's script they began,
// their frames' not yet built too).
fn stop_child_frames_loading(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut realms = vec![cid];
    let mut next = 0;
    while next < realms.len() {
        realms.extend(arena.child_realms(realms[next]));
        next += 1;
    }
    let containers: Vec<(NodeId, i32)> = arena.frame_navigations.0.keys().filter_map(|&c| arena.get(c).filter(|n| realms.contains(&n.realm)).map(|n| (c, n.realm))).collect();
    let stopped: Vec<NodeId> = containers.into_iter().filter(|&(c, realm)| stop_frame(arena, realm, c, true)).map(|(c, _)| c).collect();
    let items: Vec<v8::Local<v8::Value>> = stopped.iter().map(|id| v8::Number::new(scope, id.to_f64()).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
impl RealmArena {
    // The navigation the container's attributes began, its build still to commit — queued (`BUILD_QUEUED`), or the frame
    // at the initial about:blank made meanwhile (`COMMIT_PENDING`) — cancelled: by another navigation of its navigable,
    // which replaces it as the ongoing one (HTML "navigate": a location's, a link's or a form's targeting it, a
    // `window.open` naming it), or by its document opened again ("stop loading"). Its build, run, then keeps the document
    // the frame is at, and the element `load` it owed is owed no more (`supersede_frame_nav`) — the navigation replacing
    // it owes its own. Whether there was one.
    pub(crate) fn stop_attribute_navigation(&mut self, container: NodeId) -> bool {
        if self.frame_nav(container) & (COMMIT_PENDING | BUILD_QUEUED) == 0 {
            return false;
        }
        self.frame_navigation(container).flags &= !(COMMIT_PENDING | BUILD_QUEUED | PROMPT_OWED | ASKED);
        self.supersede_frame_nav(container);
        true
    }
    // …by one HTML plans or begins in a task of its own after it, a form's or a hyperlink's: its request on its way by then,
    // made all the same, nothing made of its response (`FrameNavigation::superseded`; Chrome 159 and Firefox 162) — the
    // navigation the host makes that request of, none where it is made already or makes none.
    fn supersede_attribute_navigation(&mut self, container: NodeId) -> Option<(u64, HostNavigation)> {
        let begun = self.attribute_request(container);
        self.stop_attribute_navigation(container);
        begun.map(|begun| (crate::navigation_plan::next_planned(), begun))
    }
    fn attribute_request(&mut self, container: NodeId) -> Option<HostNavigation> {
        let nav = self.frame_navigations.0.get(&container)?;
        let queued = nav.flags & (COMMIT_PENDING | BUILD_QUEUED) != 0 && nav.flags & (RESOURCE_NAV | DEFERRED_SW) == 0;
        if !queued || nav.awaiting_response || nav.contents[CONTENT_NAV].is_some() || nav.srcdoc != Some(None) {
            return None;
        }
        let src = String::from_utf16_lossy(nav.src.as_ref()?.as_ref()?);
        let (target, activated) = (nav.target.clone().unwrap_or_default(), nav.activated);
        let initiator = self.get(container)?.realm;
        let referrer = self.frame_referrer(container);
        let doc = self.realm_document(initiator)?;
        let entered = self.cur();
        let url = self.enter(initiator).parse_document_url(doc, &src).map(|url| url.href().to_owned());
        let container = crate::referrer::policy_container(self, initiator);
        self.enter(entered);
        Some(HostNavigation::Navigate { url: url?, replace: false, initiator, referrer, target, activated, container, prompted: true, asked: false })
    }
    // Whether a navigation of the frame of realm `cid` is under way: one its container's attributes began, or are to once it
    // nears the viewport, or one the host plans.
    pub(crate) fn frame_navigates(&self, cid: i32) -> bool {
        let Some(nav) = self.live_container(cid).and_then(|c| self.frame_navigations.0.get(&c)) else { return false };
        nav.host.is_some() || nav.flags & (COMMIT_PENDING | BUILD_QUEUED | PUT_OFF) != 0
    }
    // Whether a navigation of the container's navigable to a `javascript:` URL, where the one its attributes began to another
    // has its build to come still, has its script held for that build, which runs them in the order they were navigated to
    // until one's string makes a document (bridge.entry.js `frameWindow`; Chrome 159 and Firefox 162 alike)…
    pub(crate) fn holds_javascript(&self, container: NodeId) -> bool {
        let Some(nav) = self.frame_navigations.0.get(&container).filter(|nav| nav.flags & BUILD_QUEUED != 0) else { return false };
        let javascript = |src: &Vec<u16>| ada_url::Url::parse(String::from_utf16_lossy(src), None).is_ok_and(|url| url.protocol() == "javascript:");
        nav.src.iter().flatten().any(javascript)
    }
    // …and `url`'s held.
    pub(crate) fn hold_javascript(&mut self, container: NodeId, url: &str) {
        self.frame_navigation(container).javascript.push(crate::url_ops::javascript_url_source(url));
    }
    // …and every navigation of the frame of navigable `nav`, a traversal making its document again — HTML "apply the
    // history step" sets its ongoing navigation to "traversal": the one its attributes began and the one the host plans of
    // it (a `location`'s, a link's, a form's of its parent's document), each finalized as it is let go of
    // (`frameNavigationFinalized`): the realm of its container's document, whose load it delays no more — none for a
    // navigable of no live frame.
    pub(crate) fn traversal_cancels_frame(&mut self, nav: u32) -> Option<i32> {
        let container = self.navigable_realms(nav).into_iter().rev().find_map(|r| self.live_container(r))?;
        self.stop_attribute_navigation(container);
        if let Some(n) = self.frame_navigations.0.get_mut(&container) {
            n.host = None;
            n.superseded = None;
        }
        self.get(container).map(|node| node.realm)
    }
    // Whether the load of the document `container`'s navigable has is as far as `reached` asks: not where it is its initial
    // about:blank.
    fn document_past(&self, container: NodeId, reached: fn(&Lifecycle) -> bool) -> bool {
        let realm = self.frame_realm(container).filter(|&realm| !crate::session_history::navigation_api::initial(self, realm));
        realm.and_then(|realm| self.realm_document(realm)).is_some_and(|doc| reached(&self.document_states.lifecycle(doc)))
    }
    // Whether the load of the document its frame has never fires, that aborted before it.
    fn load_aborted_in(&self, container: NodeId) -> bool {
        let doc = self.frame_realm(container).and_then(|frame| self.realm_document(frame));
        doc.is_some_and(|doc| self.document_states.lifecycle(doc).is_load_aborted())
    }
    // (…a response held for it let go of, and the build that waited on it, which its document's load waits for no more)
    pub(crate) fn supersede_frame_nav(&mut self, container: NodeId) {
        // (…its `load` owed still, none of the initial about:blank a read of the frame made meanwhile, and no document asked or
        // left yet for a later one)
        let loaded = self.document_past(container, Lifecycle::is_load_fired);
        let nav = self.frame_navigation(container);
        if loaded && nav.flags & (LOAD_OWED | BUILD_QUEUED | COMMIT_PENDING) == LOAD_OWED {
            let generation = nav.generation;
            nav.runs.iter_mut().filter(|r| r.generation == generation && r.built && !r.building).for_each(|r| r.loaded = true);
        }
        nav.generation = nav.generation.wrapping_add(1);
        nav.error_document = None;
        nav.javascript.clear();
        nav.flags &= !(LOAD_OWED | BUILD_QUEUED);
        nav.parked = None;
        if nav.held.take().is_some() {
            let realm = self.get(container).map(|n| n.realm);
            if let Some(state) = realm.and_then(|r| self.realm_state_mut(r)) {
                state.load_gates.forget_held_frame(container);
            }
        }
    }
    // The navigation of the container whose response its build goes to wait on: its number, whether another has replaced it
    // by the time the response is in — none of it to load then (HTML "abort a document": "discarding any further data
    // received from the network"; "navigate" ends the ongoing one).
    pub(crate) fn await_frame_response(&mut self, container: NodeId) -> u32 {
        let nav = self.frame_navigation(container);
        nav.awaiting_response = true;
        nav.generation
    }
    // The response of navigation `generation` held until its server's time has passed (`held`), the navigation its
    // navigable's ongoing one still — and taken back as its build comes again.
    pub(crate) fn hold_frame_response(&mut self, container: NodeId, generation: u32, started: f64, response: v8::Global<v8::Value>) {
        let nav = self.frame_navigation(container);
        nav.awaiting_response = true;
        nav.held = Some((generation, started, response));
    }
    // (…parked before any response, on a service worker still activating: when it began and was offered to it, which the
    // navigation made again as the worker activates goes on from)
    pub(crate) fn park_frame_navigation(&mut self, container: NodeId, started: f64, offered: f64) {
        self.frame_navigation(container).parked = Some((started, offered));
    }
    pub(crate) fn take_parked_frame_navigation(&mut self, container: NodeId) -> Option<(f64, f64)> {
        self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.parked.take())
    }
    pub(crate) fn frame_response_held(&self, container: NodeId) -> bool {
        self.frame_navigations.0.get(&container).is_some_and(|nav| nav.held.is_some())
    }
    pub(crate) fn take_held_frame_response(&mut self, container: NodeId) -> Option<(u32, f64, v8::Global<v8::Value>)> {
        // (…none of a navigation one begun since superseded)
        self.frame_navigations.0.get_mut(&container).and_then(|nav| nav.held.take().filter(|&(generation, ..)| generation == nav.generation))
    }
    pub(crate) fn frame_response_in(&mut self, container: NodeId, generation: u32) -> bool {
        let nav = self.frame_navigation(container);
        nav.awaiting_response = false;
        nav.generation == generation
    }
    // The history entry the navigation pushes as it commits, let go of: one that makes no document pushes none.
    pub(crate) fn keep_error_document(&mut self, container: NodeId, error: ErrorDocument) {
        self.frame_navigation(container).error_document = Some(error);
    }
    pub(crate) fn take_frame_history_url(&mut self, container: NodeId) {
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            nav.history = None;
        }
    }
    // …and the URL it started with: the response is in.
    pub(crate) fn take_frame_src_url(&mut self, container: NodeId) {
        if let Some(nav) = self.frame_navigations.0.get_mut(&container) {
            (nav.src, nav.srcdoc) = (None, None);
        }
    }
    // …and the document it loaded last, which a reload loads again (a blob: URL's, revoked by then).
    pub(crate) fn keep_frame_loaded(&mut self, container: NodeId, content: Content) {
        self.frame_navigation(container).contents[CONTENT_LOADED] = Some(content);
    }
}

// __dom.frameNavUrl(containerNid, slot, take) -> the URL the navigation carries in the slot (0 the one it started
// with, 1 the history entry it pushes, 2 the URL a reload keeps): undefined where it carries none — and for the first
// a null where the URL it started with was none — let go of when `take`.
fn frame_nav_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let slot = args.get(1).int32_value(scope).unwrap_or(-1);
    let take = args.get(2).is_true();
    let cid = realm_id(scope);
    let Some(nav) = crate::dom::realm(scope, cid).frame_navigations.0.get_mut(&container) else { return };
    let url = match slot {
        URL_SRC => if take { nav.src.take() } else { nav.src.clone() },
        URL_HISTORY => (if take { nav.history.take() } else { nav.history.clone() }).map(Some),
        URL_RELOAD => (if take { nav.reload.take() } else { nav.reload.clone() }).map(Some),
        _ => None,
    };
    match url {
        None => {}
        Some(None) => rv.set_null(),
        Some(Some(units)) => {
            let value = utf16_value(scope, &units);
            rv.set(value);
        }
    }
}

// __dom.setFrameNavUrl(containerNid, slot, url) — the URL the navigation carries in the slot; undefined for none, and
// for the first a null for a navigation that started with none.
fn set_frame_nav_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let slot = args.get(1).int32_value(scope).unwrap_or(-1);
    let v = args.get(2);
    let url = if v.is_undefined() { None } else if v.is_null() { Some(None) } else { Some(Some(utf16_arg(scope, v))) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    // (…none carried by a container with no navigation state: nothing to make for it)
    if url.is_none() && !arena.frame_navigations.0.contains_key(&container) {
        return;
    }
    let nav = arena.frame_navigation(container);
    match slot {
        URL_SRC => (nav.src, nav.srcdoc) = (url, None),
        URL_HISTORY => nav.history = url.flatten(),
        URL_RELOAD => nav.reload = url.flatten(),
        _ => {}
    }
}

// What a frame's document is loaded from (frame_response.rs `frame_response`): the document a navigation carries, its
// `srcdoc`, no URL (the initial about:blank), or a URL of a scheme — about:, data:, javascript:, blob:, or one fetched.
pub(crate) enum FrameSource {
    Navigation(Content),
    Srcdoc(String),
    None,
    About(String),
    Data(String),
    Javascript(String),
    Blob(String),
    Fetch(String),
    ErrorDocument(ErrorDocument),
}
impl FrameSource {
    // …the URL `href`'s, by its scheme.
    fn of(url: &ada_url::Url) -> Self {
        let href = url.href().to_owned();
        match url.protocol() {
            "about:" => FrameSource::About(href),
            "data:" => FrameSource::Data(href),
            "javascript:" => FrameSource::Javascript(href),
            "blob:" => FrameSource::Blob(href),
            _ => FrameSource::Fetch(href),
        }
    }
    // …a session history entry's, at `url`: its about:srcdoc markup, the blob it was made of, else its URL's.
    fn of_entry(url: &str, data: &EntryData) -> Self {
        if let Some(srcdoc) = data.srcdoc() {
            return FrameSource::Srcdoc(srcdoc.to_owned());
        }
        if let Some((bytes, content_type)) = data.blob() {
            let units = |s: &str| s.encode_utf16().collect();
            return FrameSource::Navigation(Content { url: units(url), bytes: bytes.to_vec(), content_type: units(content_type), ..Content::default() });
        }
        ada_url::Url::parse(url, None).map_or(FrameSource::None, |url| Self::of(&url))
    }
}

impl RealmArena {
    // Where a build of the frame `container`'s document — in `doc`, none for the root of its tree — loads it from (HTML
    // "process the iframe attributes"), and its reload flag, both taken with the document URL a reload keeps as it
    // begins — whichever branch it takes, so none leaks to a later load:
    // - the entry of the nested history it took up as its page was made again by a traversal (`place_parsed_frame`);
    // - the document a navigation carries (a `javascript:` URL's), taken, and kept as the document loaded last, which
    //   a reload loads again;
    // - its `srcdoc`;
    // - the URL it navigates to: a reload's kept URL, else the one its navigation started with, else its `src` — none
    //   where that is none, empty or about:blank, refused as its attributes were last processed, or no URL its document
    //   parses; else by its scheme.
    pub(crate) fn frame_source(&mut self, container: NodeId, doc: Option<NodeId>) -> (FrameSource, bool) {
        let nav = self.frame_navigation(container);
        if let Some(error) = nav.error_document.take() {
            return (FrameSource::ErrorDocument(error), false);
        }
        let reload = nav.flags & RELOAD_NAV != 0;
        // (…a navigation of the frame's navigable to a URL — its document's own, a form's, a link's — not its attributes'
        // processing, which alone reads `srcdoc`: HTML "process the iframe attributes"; Chrome and Firefox take a srcdoc
        // frame's form to `about:blank?`)
        let navigated = nav.flags & URL_NAV != 0;
        nav.flags &= !(RELOAD_NAV | URL_NAV);
        nav.loading_srcdoc = None;
        let kept = nav.reload.take();
        if let Some((url, data)) = &nav.restores {
            let source = FrameSource::of_entry(url, data);
            nav.srcdoc_fragment = url.find('#').map(|at| url[at..].to_owned()).unwrap_or_default();
            nav.loading_srcdoc = data.srcdoc().map(str::to_owned);
            return (source, false);
        }
        let reload_url = kept.filter(|_| reload).map(|url| String::from_utf16_lossy(&url));
        // (…the fragment its URL has, where that matches about:srcdoc: what it was at, or a traversal's — an empty one
        // kept as `#`, which the URL API's `hash` reads as none)
        let going_to = reload_url.clone().or_else(|| nav.src.clone().flatten().map(|url| String::from_utf16_lossy(&url)));
        let srcdoc_at = going_to.and_then(|url| ada_url::Url::parse(&url, None).ok()).filter(crate::url_ops::matches_about_srcdoc);
        nav.srcdoc_fragment = srcdoc_at
            .and_then(|url| url.href().find('#').map(|at| url.href()[at..].to_owned()))
            .unwrap_or_default();
        // (…a reload of a document at about:srcdoc goes to no URL: it is its markup again, below)
        let reload_url = reload_url.filter(|url| !crate::url_ops::url_matches_about_srcdoc(url));
        if let Some(srcdoc) = nav.traversal_srcdoc.take() {
            nav.loading_srcdoc = Some(srcdoc.clone());
            return (FrameSource::Srcdoc(srcdoc), reload);
        }
        if let Some(content) = nav.contents[CONTENT_NAV].take() {
            nav.contents[CONTENT_LOADED] = Some(content.clone());
            return (FrameSource::Navigation(content), reload);
        }
        let (started, began_with) = (nav.src.clone(), nav.srcdoc.clone());
        let refused = nav.flags & SRC_REFUSED != 0;
        // (…its `srcdoc`, but for a reload of the document it went on to since: one of a URL that matches not about:srcdoc)
        let went_on = reload_url.is_some();
        // (…a reload of a srcdoc document its own markup, its entry's, whatever the attribute says now)
        let own = self.frame_navigations.0.get(&container).and_then(|nav| nav.document_srcdoc.clone()).filter(|_| reload && !went_on);
        if let Some(srcdoc) = own {
            self.frame_navigation(container).loading_srcdoc = Some(srcdoc.clone());
            return (FrameSource::Srcdoc(srcdoc), reload);
        }
        let Some(node) = self.get(container) else { return (FrameSource::None, reload) };
        // (…refused, a `srcdoc` has only `stop()` to refuse it: `src_leads_nowhere` asks about a `src` where it has none)
        // (…as it was when the navigation began, whatever a `beforeunload` handler writes there: Chrome 159, Firefox 162)
        let markup = began_with.unwrap_or_else(|| srcdoc(node).map(str::to_owned));
        if let Some(srcdoc) = markup.filter(|_| !went_on && !refused && !navigated) {
            self.frame_navigation(container).loading_srcdoc = Some(srcdoc.clone());
            return (FrameSource::Srcdoc(srcdoc), reload);
        }
        // (…a reload's URL, else the one its navigation started with, else its `src` — that refused by its attributes'
        // processing none, but not a reload's nor that of a navigation under way, which a refused change leaves to go on)
        let src = match (&reload_url, &started) {
            (Some(url), _) => Some(url.clone()),
            (None, Some(started)) => started.as_ref().map(|u| String::from_utf16_lossy(u)),
            (None, None) if refused => None,
            (None, None) => resource_attribute(node).map(str::to_owned),
        };
        let root = self.root_of(container);
        let doc = doc.or_else(|| self.get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document).then_some(root));
        let url = src.filter(|s| !s.is_empty() && s != "about:blank").zip(doc).and_then(|(s, doc)| self.parse_document_url(doc, &s));
        let source = match url {
            None => FrameSource::None,
            Some(url) => FrameSource::of(&url),
        };
        (source, reload)
    }
}

// The container's `load` as its navigation's load event steps begin (`frameLoadBegin`): fired or queued already; at once,
// inside the insertion that navigates it to about:blank; its document built first, on a load gate's task, then its load;
// its load as a task — paced, where its last `load` fired this instant, by a nested-timer clamp; or, where no document is
// built as it connects and the frame has one to leave, that one unloaded on the navigation's task, then its load.
const LOAD_NONE: u32 = 0;
const LOAD_NOW: u32 = 1;
const LOAD_BUILD: u32 = 2;
const LOAD_TASK: u32 = 3;
const LOAD_COMMIT: u32 = 4;
const FRAME_NAV_PACE_MS: f64 = 4.0;
// …and as it comes to fire (`load_due`): nothing (a navigation superseded it, or its document's own delayed load
// fires it after itself), the load it owed paid with no event (its container gone), or its `load`.
const DUE_NONE: u32 = 0;
const DUE_PAID: u32 = 1;
const DUE_FIRE: u32 = 2;

// __dom.frameLoadBegin(container, initialInsertion, now, host) -> [step, delay, run, source]
// of the container's `load` (`LOAD_*`, its delay in virtual ms, the run of its steps: `LoadRun`, and the source of the task
// that begins them, as `timerAdd` takes it): once per navigation — not on
// every connect step, nor its own build; a removal and a reassigned `src` / `srcdoc` clear the guard — owed from now until
// it fires, delaying its document's own; at once on its initial insertion where it navigates to about:blank (Chrome and
// Firefox: inside the `appendChild`, which a listener added after it never sees); else, where its document is built as
// it connects (`builds_eagerly`), that build — a `blob:` `src` snapshotted now,
// so a revoke right after the insertion still loads: the navigation took its reference here — then its load. `host`
// the bindings' (subresource-host.js), `now` the virtual clock.
fn frame_load_begin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let answer = |scope: &mut v8::PinScope<'_, '_>, mut rv: v8::ReturnValue<'_, v8::Value>, step: u32, delay: f64, run: u32, source: i32| {
        let items = [v8::Integer::new_from_unsigned(scope, step).into(), v8::Number::new(scope, delay).into(), v8::Integer::new_from_unsigned(scope, run).into(), v8::Integer::new(scope, source).into()];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    };
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return answer(scope, rv, LOAD_NONE, 0.0, 0, RESPONSE) };
    let initial = args.get(1).is_true();
    let now = args.get(2).number_value(scope).unwrap_or(0.0);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(3)) else { return answer(scope, rv, LOAD_NONE, 0.0, 0, RESPONSE) };
    let doc = crate::node_handle::document_nid(scope, args.get(0));
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if arena.frame_nav_has(container, LOAD_FIRED) {
        return answer(scope, rv, LOAD_NONE, 0.0, 0, RESPONSE);
    }
    arena.set_frame_nav(container, LOAD_FIRED | LOAD_OWED, true);
    // (…its insertion's to what its attributes gave then, whatever they say by its build)
    let given = arena.get(container).filter(|n| initial && n.is_frame()).map(|n| (resource_attribute(n).map(|src| src.encode_utf16().collect()), srcdoc(n).map(str::to_owned)));
    let nav = arena.frame_navigation(container);
    if let Some((src, srcdoc)) = given.filter(|_| nav.src.is_none() && nav.restores.is_none() && nav.contents[CONTENT_NAV].is_none()) {
        nav.src = Some(src);
        nav.srcdoc = Some(srcdoc);
    }
    nav.taken.take_if(|delays| *delays);
    let generation = nav.generation;
    let delay = if nav.loaded_at.is_some_and(|at| now - at < FRAME_NAV_PACE_MS) { FRAME_NAV_PACE_MS } else { 0.0 };
    if initial && arena.navigates_to_blank(container, doc) {
        let run = arena.begin_load_run(container, generation, false);
        return answer(scope, rv, LOAD_NOW, 0.0, run, RESPONSE);
    }
    if !arena.builds_eagerly(container, doc) {
        let commit = arena.frame_nav_has(container, COMMIT_PENDING);
        let run = arena.begin_load_run(container, generation, commit);
        return answer(scope, rv, if commit { LOAD_COMMIT } else { LOAD_TASK }, delay, run, RESPONSE);
    }
    let held = arena.frame_navigations.0.get(&container).is_some_and(|n| n.contents[CONTENT_NAV].is_some() || n.restores.is_some());
    let src = arena.get(container).and_then(|node| navigated_src(arena.frame_navigations.0.get(&container), node)).filter(|_| !held);
    let url = src.as_deref().zip(doc).and_then(|(src, doc)| arena.parse_document_url(doc, src)).map(|u| u.href().to_owned());
    let srcdoc = arena.get(container).is_some_and(|n| srcdoc(n).is_some());
    let javascript = src.filter(|_| !srcdoc && url.as_deref().is_some_and(|url| url.starts_with("javascript:")));
    if let Some(url) = url.filter(|u| crate::fetch_rules::fetch_route(u, 0, "") == crate::fetch_rules::ROUTE_BLOB) {
        let Ok(response) = crate::subresource_obtain::scheme_response(scope, host, &url) else { return };
        if let Some((bytes, content_type)) = response {
            let content_type = if content_type.is_empty() { "text/html".to_owned() } else { content_type };
            let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
            let content = Content { url: units(&url), bytes, content_type: units(&content_type), policies: None };
            crate::dom::realm(scope, cid).frame_navigation(container).contents[CONTENT_NAV] = Some(content);
        }
    }
    let arena = crate::dom::realm(scope, cid);
    arena.set_frame_nav(container, BUILD_QUEUED, true);
    // (…a `javascript:` URL's script the one its `src` gives now: `hold_javascript`)
    let scripted = javascript.is_some();
    if let Some(src) = javascript {
        arena.frame_navigation(container).src.get_or_insert_with(|| Some(src.encode_utf16().collect()));
    }
    // (…a `javascript:` URL's script a task in turn, a `srcdoc` ahead of what a network gives, whichever was inserted first:
    // Chrome 159, Firefox 162)
    let source = if scripted {
        0
    } else if srcdoc && !held {
        UNFETCHED
    } else {
        RESPONSE
    };
    let run = arena.begin_load_run(container, generation, false);
    answer(scope, rv, LOAD_BUILD, delay, run, source);
}
// The container's `load` for the navigation of run `run` as it comes to fire (`DUE_*`), at `now` on the virtual clock (kept as
// when its last `load` fired, which paces the next).
fn load_due(scope: &mut v8::PinScope<'_, '_>, cid: i32, container: NodeId, run: &LoadRun, now: f64) -> u32 {
    let arena = crate::dom::realm(scope, cid);
    if !arena.is_connected(container) {
        return DUE_PAID;
    }
    if run.loaded {
        arena.frame_navigation(container).loaded_at = Some(now);
        return DUE_FIRE;
    }
    if !arena.load_latest(container, run.generation) {
        return DUE_NONE;
    }
    // (…none past the nesting limit, which makes it no document: navigables.rs `MAX_FRAME_DEPTH`)
    if arena.realm_tree(cid).1 >= crate::navigables::MAX_FRAME_DEPTH {
        return DUE_PAID;
    }
    // (…none, and none owed, for a document whose navigable planned another navigation while its parser was active — its
    // location set, a form submitted to it, its reload: HTML "navigate" aborts it ("abort a document and its
    // descendants" → "abort a parser"), and an aborted document completes no load. The navigation's document, where it makes one, owes
    // the container a load of its own as it begins; one that makes none — a 204, a download — leaves the container's
    // document waiting on nothing, as Chrome fires only its page's load. One planned by its load's handlers once it
    // loaded leaves its load the container's to fire: "completely finish loading" queues it as the load task ends.)
    if arena.frame_navigations.0.get(&container).is_some_and(|n| n.aborted_document && n.host.is_some()) {
        return DUE_PAID;
    }
    // (…nor in a document that has unloaded, its realm's document gone — a navigation of its navigable replaced it: Chrome
    // fires none of its frames' loads, rv-sf-probe `u_nested`. One the navigation aborted that is still active — a 204, a
    // download, a navigation stopped, which make no document — fires them still: `t_204_late`)
    if arena.realm_document(cid).is_none() {
        return DUE_PAID;
    }
    // (…nor for a document aborted before its load — a `stop()`, a navigation that made no document: Chrome and Firefox fire
    // neither its load nor this one)
    if arena.load_aborted_in(container) {
        return DUE_PAID;
    }
    // (…none yet where the frame's document has its load delayed — its images fetched — which fires this one with its
    // own, after it: the container's load comes after its document's)
    if let Some(frame) = arena.frame_realm(container) {
        if owe_container_load_of(scope, frame) {
            return DUE_NONE;
        }
    }
    crate::dom::realm(scope, cid).frame_navigation(container).loaded_at = Some(now);
    DUE_FIRE
}

// The phases of a load run's steps (`frameLoadNext`): its navigation's task (`LOAD_PHASE_RUN`) — on the first, where its
// document is to be asked whether it may be unloaded, that alone; the build under its load gate, then its `load` queued
// (`LOAD_PHASE_BUILD`), or the build alone, held while another was under way (`LOAD_PHASE_BUILD_ONLY`); its `load`
// (`LOAD_PHASE_FIRE`), or at once, inside the insertion (`LOAD_PHASE_FIRE_NOW`) — those the bindings run — and those the
// bindings come back with, its answer to the step it was handed.
const LOAD_PHASE_RUN: u32 = 0;
const LOAD_PHASE_BUILD: u32 = 1;
const LOAD_PHASE_BUILD_ONLY: u32 = 2;
const LOAD_PHASE_FIRE: u32 = 3;
const LOAD_PHASE_FIRE_NOW: u32 = 4;
const LOAD_PHASE_ASKED: u32 = 5;
const LOAD_PHASE_ASK_DONE: u32 = 6;
const LOAD_PHASE_GATE_TAKEN: u32 = 7;
const LOAD_PHASE_BUILT: u32 = 8;
const LOAD_PHASE_BUILT_ONLY: u32 = 9;
const LOAD_PHASE_QUEUE_LOAD: u32 = 10;
const LOAD_PHASE_COMMITTED: u32 = 11;
const LOAD_PHASE_END: u32 = 12;
// What the bindings do next (`frameLoadNext`), then coming back with the phase it names: nothing more; ask realm `arg`'s
// document whether it may be unloaded (answer 1: it may); abort realm `arg`'s document and its descendants; end the
// navigation, declined ("finalize a cross-document navigation"); queue the run's task again; take load gate `arg`; build the
// frame (answer: the milliseconds its response is late by, `frameLater`); queue the build again under a load gate that
// holds the page's load, that late; unload the document the frame leaves (`commitFrameNavigation`); queue its `load` as a
// microtask; fire it (`arg` 1: inside the insertion); pay it with none fired.
const LOAD_DONE: u32 = 0;
const LOAD_ASK: u32 = 1;
const LOAD_ABORT: u32 = 2;
const LOAD_FINALIZE: u32 = 3;
const LOAD_QUEUE: u32 = 4;
const LOAD_TAKE_GATE: u32 = 5;
const LOAD_BUILD_NOW: u32 = 6;
const LOAD_LATER: u32 = 7;
const LOAD_UNLOAD: u32 = 8;
const LOAD_MICROTASK: u32 = 9;
const LOAD_FIRE: u32 = 10;
const LOAD_PAY: u32 = 11;

impl RealmArena {
    fn begin_load_run(&mut self, container: NodeId, generation: u32, commit: bool) -> u32 {
        self.frame_navigations.1.load_runs = self.frame_navigations.1.load_runs.wrapping_add(1);
        let id = self.frame_navigations.1.load_runs;
        // (…a plugin's as its response makes a document: bridge.entry.js `frameWindow`)
        let ask = (self.frame_nav_has(container, PROMPT_OWED) && !self.frame_nav_has(container, RESOURCE_NAV)).then(|| self.frame_realm(container).unwrap_or(-1));
        let asked = self.frame_realm(container).filter(|_| self.frame_nav_has(container, ASKED));
        let nav = self.frame_navigation(container);
        nav.runs.retain(|r| r.generation == generation || r.pending());
        nav.runs.push(LoadRun { id, generation, commit, ask, asked, gate: None, gate_taken: false, building: false, load_queued: false, built: false, loaded: false });
        id
    }
    fn load_run(&mut self, container: NodeId, id: u32) -> Option<&mut LoadRun> {
        self.frame_navigations.0.get_mut(&container)?.runs.iter_mut().find(|r| r.id == id)
    }
    // A run of the container's before run `id` whose document had loaded, its `load` still to fire (`LoadRun::loaded`):
    // taken, that `load` the caller's to fire. Whether there was one.
    fn take_loaded_run(&mut self, container: NodeId, id: u32) -> bool {
        let runs = &mut self.frame_navigation(container).runs;
        let owed = runs.iter().position(|r| r.loaded && r.id != id);
        owed.map(|at| runs.remove(at)).is_some()
    }
    // A step of run `id` come to run while the frame's build is under way: held till it ends.
    fn hold_load_step(&mut self, container: NodeId, id: u32, phase: u32) {
        self.frame_navigation(container).after_build.push((id, phase));
    }
    // The steps held while the build was under way, which the bindings run again as it ends (`frameBuildEnd`).
    pub(crate) fn take_after_build(&mut self, container: NodeId) -> Vec<(u32, u32)> {
        self.frame_navigations.0.get_mut(&container).map(|n| std::mem::take(&mut n.after_build)).unwrap_or_default()
    }
    // Whether the frame's navigation is still navigation `generation`.
    fn load_latest(&self, container: NodeId, generation: u32) -> bool {
        self.frame_navigations.0.get(&container).is_some_and(|n| n.generation == generation)
    }
}

// The next thing run `id`'s steps do as the bindings run phase `phase` of them, `answer` theirs to the last step — `(what,
// the phase to come back with, its argument)` (`LOAD_*`): the order of HTML "navigate"'s steps for an iframe, its build
// (`frameWindow`) and the iframe load event steps.
fn load_next(scope: &mut v8::PinScope<'_, '_>, cid: i32, container: NodeId, id: u32, mut phase: u32, mut answer: f64, now: f64) -> (u32, u32, i64) {
    let done = (LOAD_DONE, LOAD_PHASE_RUN, 0);
    loop {
        let arena = crate::dom::realm(scope, cid);
        let Some(run) = arena.load_run(container, id).map(|r| *r) else {
            // (…a run gone — its `load` fired, or a superseded navigation's with nothing left to do: `LoadRun::pending` — whose
            // `load` is owed no more, but paid where its container is gone, as its own steps would have)
            let fire = matches!(phase, LOAD_PHASE_FIRE | LOAD_PHASE_FIRE_NOW | LOAD_PHASE_QUEUE_LOAD);
            return if fire && !arena.is_connected(container) { (LOAD_PAY, LOAD_PHASE_RUN, 0) } else { done };
        };
        // (…none of a navigable destroyed meanwhile — its container's document no longer fully active, a handler of the
        // document it asked having removed a frame above it: HTML "navigate" makes no document of a destroyed navigable,
        // and Chrome runs none, life.rb `bu-remove-parent`)
        if !arena.navigables.fully_active(cid) {
            return done;
        }
        let latest = arena.load_latest(container, run.generation);
        let update = |arena: &mut RealmArena, change: &dyn Fn(&mut LoadRun)| {
            if let Some(r) = arena.load_run(container, id) {
                change(r);
            }
        };
        match phase {
            LOAD_PHASE_RUN => {
                // (…its first task, where its document is to be asked: that alone, the rest on a task after it — what its
                // handlers queue, a message to the page, runs with that document still the frame's)
                if let Some(asked) = run.ask {
                    update(arena, &|r| r.ask = None);
                    let realm = arena.frame_nav_asks(container, Some(run.generation), asked);
                    if realm >= 0 {
                        update(arena, &|r| r.asked = Some(realm));
                        return (LOAD_ASK, LOAD_PHASE_ASKED, realm.into());
                    }
                    return (LOAD_QUEUE, LOAD_PHASE_RUN, 0);
                }
                if latest && run.asked.is_some() && arena.frame_nav_has(container, ASKED) {
                    arena.set_frame_nav(container, ASKED, false);
                    (phase, answer) = (LOAD_PHASE_ASKED, 1.0);
                    continue;
                }
                if run.commit {
                    if !latest {
                        return done;
                    }
                    if arena.frame_nav_has(container, COMMIT_PENDING) {
                        return (LOAD_UNLOAD, LOAD_PHASE_COMMITTED, 0);
                    }
                    phase = LOAD_PHASE_COMMITTED;
                    continue;
                }
                match run.gate {
                    Some(gate) => {
                        update(arena, &|r| r.gate_taken = true);
                        return (LOAD_TAKE_GATE, LOAD_PHASE_GATE_TAKEN, gate.into());
                    }
                    None => phase = LOAD_PHASE_QUEUE_LOAD,
                }
            }
            // (…none going on where the user declines to unload it — HTML "navigate", aborted: the document the frame's own,
            // its container's load delayed by the navigation no more — and, going on, its document aborted with its
            // descendants where its load has yet to fire: HTML "navigate", "queue a global task … to abort a document and
            // its descendants given navigable's active document" — a parse that waits on a server's time stops there, and
            // "the end" with it (rv-sf-probe `y_frame_resrc150`, `z_frame_module_abort`), the container's load, which the
            // navigation owes now, still held)
            LOAD_PHASE_ASKED => {
                if answer == 0.0 {
                    return (LOAD_FINALIZE, LOAD_PHASE_RUN, 0);
                }
                let realm = run.asked.unwrap_or(-1);
                let loading = arena.realm_document(realm).is_some_and(|d| !arena.document_states.lifecycle(d).is_load_fired());
                if latest && loading {
                    return (LOAD_ABORT, LOAD_PHASE_ASK_DONE, realm.into());
                }
                phase = LOAD_PHASE_ASK_DONE;
            }
            LOAD_PHASE_ASK_DONE => return (LOAD_QUEUE, LOAD_PHASE_RUN, 0),
            LOAD_PHASE_COMMITTED => return (LOAD_MICROTASK, LOAD_PHASE_RUN, 0),
            LOAD_PHASE_GATE_TAKEN => phase = LOAD_PHASE_QUEUE_LOAD,
            // The build (`frameWindow`), where the navigation is still the frame's latest, the frame connected and not built
            // already — a read of its `contentWindow` as its parent parsed made it, and reaching into a frame that has a
            // document in flight is how a planned navigation got lost (reparent-form-during-planned-navigation-task).
            // (…after the `load` owed for the document its frame had loaded, `LoadRun::loaded`, where the page's `load` flushes
            // this build ahead of that one's microtask)
            LOAD_PHASE_BUILD | LOAD_PHASE_BUILD_ONLY => {
                if !arena.frame_nav_has(container, BUILDING) && arena.take_loaded_run(container, id) {
                    return (LOAD_FIRE, phase, 1);
                }
                let then = if phase == LOAD_PHASE_BUILD { LOAD_PHASE_QUEUE_LOAD } else { u32::MAX };
                if arena.frame_nav_has(container, BUILDING) {
                    arena.hold_load_step(container, id, LOAD_PHASE_BUILD_ONLY);
                } else if latest {
                    arena.set_frame_nav(container, BUILD_QUEUED, false);
                    update(arena, &|r| r.built = true);
                    let built = arena.frame_realm(container).is_some() && !arena.frame_nav_has(container, COMMIT_PENDING);
                    if arena.is_connected(container) && !built {
                        return (LOAD_BUILD_NOW, if then == u32::MAX { LOAD_PHASE_BUILT_ONLY } else { LOAD_PHASE_BUILT }, 0);
                    }
                }
                if then == u32::MAX {
                    return done;
                }
                phase = then;
            }
            // (…its response in later: built again then, under a gate that holds the page's load, its `load` waiting)
            LOAD_PHASE_BUILT | LOAD_PHASE_BUILT_ONLY => {
                let building = answer > 0.0;
                update(arena, &|r| r.building = building);
                let then = if phase == LOAD_PHASE_BUILT { LOAD_PHASE_QUEUE_LOAD } else { u32::MAX };
                if building {
                    arena.set_frame_nav(container, BUILD_QUEUED, true);
                    return (LOAD_LATER, if then == u32::MAX { LOAD_PHASE_END } else { then }, 0);
                }
                if then == u32::MAX {
                    return done;
                }
                phase = then;
            }
            // Its `load` as a microtask, once: after the build, whoever ran it — the page's `load` flushing it ahead of the
            // task, whose handler's message to the page comes after the `load` of its frame — none while it is to be built
            // again, nor while it is parked on a service worker still activating (Handle Fetch waits for 'activated'), which
            // begins it all again as the activation settles (`takeSwDeferredFrames`).
            LOAD_PHASE_QUEUE_LOAD => {
                if run.load_queued || run.building || arena.frame_nav_has(container, DEFERRED_SW) {
                    return done;
                }
                update(arena, &|r| r.load_queued = true);
                // (…an error document's on a task, as HTML fires every one: after that of the violation of the policy that
                // blocked it, queued as its request was made — Chrome, measured 2026-12-22, where Firefox fires no `load`)
                if arena.frame_nav_has(container, ERROR_LOADED) {
                    arena.set_frame_nav(container, ERROR_LOADED, false);
                    return (LOAD_QUEUE, LOAD_PHASE_FIRE, 0);
                }
                return (LOAD_MICROTASK, LOAD_PHASE_RUN, 0);
            }
            // (…none while its build is under way: after it)
            LOAD_PHASE_FIRE | LOAD_PHASE_FIRE_NOW => {
                if arena.frame_nav_has(container, BUILDING) {
                    arena.hold_load_step(container, id, LOAD_PHASE_FIRE);
                    return done;
                }
                let due = load_due(scope, cid, container, &run, now);
                if let Some(nav) = crate::dom::realm(scope, cid).frame_navigations.0.get_mut(&container) {
                    nav.runs.retain(|r| r.id != id);
                }
                return match due {
                    DUE_PAID => (LOAD_PAY, LOAD_PHASE_END, 0),
                    DUE_FIRE => (LOAD_FIRE, LOAD_PHASE_END, i64::from(phase == LOAD_PHASE_FIRE_NOW)),
                    _ => done,
                };
            }
            _ => return done,
        }
    }
}
// __dom.frameLoadNext(container, run, phase, answer, now) -> the next thing the bindings do (`load_next`), as one number:
// `what + phase * 16 + arg * 256` — a double, its argument (a realm's number, a load gate's) whole up to 2^45.
fn frame_load_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(0.0);
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let id = args.get(1).uint32_value(scope).unwrap_or(0);
    let phase = args.get(2).uint32_value(scope).unwrap_or(u32::MAX);
    let answer = args.get(3).number_value(scope).unwrap_or(0.0);
    let now = args.get(4).number_value(scope).unwrap_or(0.0);
    let cid = realm_id(scope);
    let (what, next, arg) = load_next(scope, cid, container, id, phase, answer, now);
    rv.set_double(f64::from(what) + f64::from(next) * 16.0 + arg as f64 * 256.0);
}
// __dom.frameLoadGate(container, run, gate, source) — the load gate run `run`'s build runs under (`LoadRun::gate`), its task of
// source `source`.
fn frame_load_gate(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let id = args.get(1).uint32_value(scope).unwrap_or(0);
    let gate = args.get(2).uint32_value(scope);
    let cid = realm_id(scope);
    if let Some(run) = crate::dom::realm(scope, cid).load_run(container, id) {
        run.gate = gate;
    }
    if let Some(gate) = gate {
        let source = args.get(3).int32_value(scope).unwrap_or(RESPONSE);
        crate::load_gates::task_source(scope, cid, gate, source);
    }
}

// The URL a container's navigation goes to, as its attributes give it: the one the navigation under way started with,
// else its `src` — none where it has none.
fn navigated_src(nav: Option<&FrameNavigation>, node: &crate::dom::NodeData) -> Option<String> {
    match nav.and_then(|n| n.src.as_ref()) {
        Some(started) => started.as_ref().map(|u| String::from_utf16_lossy(u)),
        None => resource_attribute(node).map(str::to_owned),
    }
}
// …the attribute that names a container's resource: an `<object>`'s `data`, any other's `src`.
fn resource_attribute(node: &crate::dom::NodeData) -> Option<&str> {
    node.plain_attr(if node.is_html_named("object") { "data" } else { "src" })
}
// …and the document an `<iframe>`'s `srcdoc` gives it, none any other container's.
fn srcdoc(node: &crate::dom::NodeData) -> Option<&str> {
    node.plain_attr("srcdoc").filter(|_| node.is_html_named("iframe"))
}

impl RealmArena {
    // Whether the frame `container`'s attributes — in `doc`, none for the root of its tree — navigate it to about:blank
    // (HTML "shared attribute processing steps for iframe and frame elements": no response a navigation carries for it, no
    // `srcdoc`, and a URL — the one its navigation started with, else its `src` — that is none, empty, failing to parse
    // against its node document's base, or one that matches about:blank): on its initial insertion, the iframe load event
    // steps run at once, not on a task ("process the iframe attributes").
    fn navigates_to_blank(&mut self, container: NodeId, doc: Option<NodeId>) -> bool {
        let nav = self.frame_navigations.0.get(&container);
        if nav.is_some_and(|n| n.contents[CONTENT_NAV].is_some()) {
            return false;
        }
        if let Some((url, _)) = self.frame_restores(container) {
            return crate::url_ops::url_matches_about_blank(url);
        }
        let Some(node) = self.get(container) else { return false };
        if srcdoc(node).is_some() {
            return false;
        }
        let src = navigated_src(nav, node).unwrap_or_default();
        if src.is_empty() {
            return true;
        }
        let root = self.root_of(container);
        let Some(doc) = doc.or_else(|| self.get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document).then_some(root)) else { return false };
        self.parse_document_url(doc, &src).is_none_or(|url| crate::url_ops::matches_about_blank(&url))
    }
}

impl RealmArena {
    // Whether a frame container's document is built as it connects — as its document parses, whatever origin either is
    // (HTML "process the iframe attributes" navigates it then; Chrome and Firefox fetch a cross-origin frame, and the
    // frames its document holds, with the page) — not left for its `contentWindow` to make: one a navigation carries a
    // response for, a `srcdoc` one, and one whose URL — the one its navigation started with, else its `src` — is not
    // about:blank's. An about: URL, an empty one and one that does not parse are an empty document, made as its window is
    // read — but for a frame with a document to leave, which makes it on the navigation's task: `contentDocument` is that
    // one's after it. An `<object>`'s or an `<embed>`'s always is: its response says what the element shows.
    fn builds_eagerly(&mut self, container: NodeId, doc: Option<NodeId>) -> bool {
        if !self.get(container).is_some_and(|n| n.is_frame()) {
            return self.get(container).is_some_and(|n| n.is_plugin());
        }
        let nav = self.frame_navigations.0.get(&container);
        if nav.is_some_and(|n| n.contents[CONTENT_NAV].is_some()) {
            return true;
        }
        if let Some((url, _)) = self.frame_restores(container) {
            return !crate::url_ops::url_matches_about_blank(url);
        }
        let Some(node) = self.get(container) else { return false };
        if srcdoc(node).is_some() {
            return nav.is_none_or(|n| n.flags & SRC_REFUSED == 0);
        }
        let leaving = nav.is_some_and(|n| n.flags & COMMIT_PENDING != 0);
        let Some(src) = navigated_src(nav, node) else { return leaving };
        let s = src.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        if s.is_empty() || s.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("about:")) {
            return leaving;
        }
        // (…a node of the realm's own document keeps none of its own: that document is its tree's root, a frame built
        // only as it is connected)
        let root = self.root_of(container);
        let Some(doc) = doc.or_else(|| self.get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document).then_some(root)) else { return false };
        self.parse_document_url(doc, s).is_some()
    }
}
