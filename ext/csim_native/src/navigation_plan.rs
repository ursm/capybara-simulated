// What a realm's document planned for its navigable (HTML "plan to navigate"), which the host takes as the task — or the
// user's action — ends: a navigation (a hyperlink followed, the Referer its document sends then,
// a `blob:` one's bytes taken as it is planned for a new window, whose page may revoke the URL first), a form's
// submission (its request as it was submitted: HTML "submit" builds it before it plans the navigation, so a page that
// changes the form or moves it to another document after `submit()` changes nothing it sends), a download — and, a
// top-level document's own (the page's, a window's `window.open` made in this isolate), a navigation its `location`
// began (its URL, whether it replaces the current entry, the document that began it and the Referer that one sends, a
// `blob:` one's blob), a reload, and a frame's form submission that navigates it. A navigation of a top-level document
// supersedes the navigation, submission, location navigation, reload or frame's submission planned before it: the later
// is taken (Chrome navigates to `/b` for `form.submit(); location.href = '/b'`, to the form's for the other order, and
// reloads for `location.href = '/b'; location.reload()`). A frame's are its container's (frame_navigation.rs).

use crate::dom::{realm, realm_id, register};
use crate::session_history::begin_navigation_of;
use crate::session_history::navigation_api::{fire, Firing};

#[derive(Clone)]
pub(crate) struct Navigation {
    url: String,
    // The Referer it sends and the policy container of the document that began it, as it did (`Location`).
    referrer: (String, String),
    container: (String, Option<String>),
    blob: Option<v8::Global<v8::Value>>,
    // Whether the realm's window had transient activation as it was planned: HTML's source snapshot params' "has
    // transient activation", which the navigation's request carries (its user-activation: Fetch's `Sec-Fetch-User`).
    activated: bool,
    // …the number of the navigation it is, its navigable's ongoing one as it was planned (`Location::ongoing`) — 0 of one
    // no document of the page's planned: what a navigation begun before the host goes on with it ends it by.
    ongoing: u64,
    // …whether it replaces the session history entry (navigables.rs `replaces_entry`).
    replace: bool,
    // …and whether its document was asked if it may be unloaded, another navigation having begun after it
    // (location_navigation.rs `ask_of_planned`), which the host then does not ask again.
    asked: bool,
    // (…and the order it was planned in: `plannedNext`)
    planned: u64,
    // …and the one under way as it was planned, which goes on where the user declines it (`declined`).
    before: Option<u64>,
}

// (…its request the bindings' record of it — action, method, enctype, target, rel, encoding and entries — held as made)
pub(crate) struct Submission {
    request: v8::Global<v8::Value>,
    // (…as a hyperlink's navigation: `Navigation`)
    ongoing: u64,
    asked: bool,
    planned: u64,
    before: Option<u64>,
}

// A navigation of the top-level document its `location` began: its URL; whether it replaces the current entry (a
// `location.replace`); the realm whose script began it — none for the document's own declarative refresh, whose Referer is
// taken as its request is made — with the Referer that document sends: its URL and policy, taken as the navigation began
// (HTML: the source document snapshotted); whether the source document had transient
// activation; and a `blob:` URL's blob, taken as it began (a revoke after it does not take it back).
pub(crate) struct Location {
    url: String,
    replace: bool,
    initiator: Option<(i32, String, String)>,
    activated: bool,
    blob: Option<v8::Global<v8::Value>>,
    // …the number of the navigation it is, its navigable's ongoing one as it was planned (HTML "navigate" step 20): the
    // one record of it, which the host goes on with as it takes it (navigate.rs `begun`).
    ongoing: u64,
    // …and, a `javascript:` URL's, the string its script returned: the markup of the document that replaces the one it ran
    // in, at that document's URL, no request made of it (`plan_javascript_document`).
    document: Option<String>,
    // …and the policy container of the document that began it, as it was then (HTML's source snapshot params: "source
    // policy container"), the one a document of a local URL it makes clones — its initiator's, else the document's own
    // (referrer.rs `policy_container`).
    container: (String, Option<String>),
    // …and whether its document was asked if it may be unloaded as it began, or once another did, which the host then does not
    // ask again (location_navigation.rs `may_unload`, `ask_of_planned`).
    prompted: bool,
}

// A form's submission another document made that navigates a top-level document — the page from a frame of its (its target
// `_top`, or a `_parent` that is it), a window of this isolate from any document, its own among them: the form document's
// realm, the request as it was submitted, and the Referer it sends. The navigable's navigation planned last, as its own are (Chrome:
// `location.href = …; frames[0].f.submit()` submits, the other order navigates).
pub(crate) struct FrameSubmission {
    realm: i32,
    request: v8::Global<v8::Value>,
    referrer: FormReferrer,
}

// The Referer a form's submission sends: its document's under its policy, `no-referrer` for its `rel=noreferrer`. HTML
// "submit" plans the navigation, a task, and "navigate" takes the document's policy as that runs: what the task that submits
// does to it after is in it — a `<meta name=referrer>`, a `pushState()` — and what a later one does isn't (Chrome 159 and
// Firefox 162, 2026-12-28). So it is as it was submitted until that task comes (`settleSubmissions`), the host takes it or its
// document goes on to another, whichever is first (`settle`).
pub(crate) struct FormReferrer {
    referrer: (String, String),
    noreferrer: bool,
    settled: bool,
}
impl FormReferrer {
    // …of a form of realm `realm`'s document with link types `rel`, submitted now.
    fn submitted(arena: &mut crate::dom::RealmArena, realm: i32, rel: &str) -> Self {
        let noreferrer = crate::token_list::link_types(rel) & crate::token_list::LINK_NOREFERRER != 0;
        let policy = if noreferrer { "no-referrer" } else { "" };
        FormReferrer { referrer: crate::referrer::navigation_referrer(arena, realm, policy), noreferrer, settled: false }
    }
    // …its document's `own` now, unless it was settled before.
    pub(crate) fn settle(&mut self, own: &(String, String)) {
        if !std::mem::replace(&mut self.settled, true) {
            self.referrer.0.clone_from(&own.0);
            if !self.noreferrer {
                self.referrer.1.clone_from(&own.1);
            }
        }
    }
    // …as the submission of realm `source`'s document is taken. (…as it was submitted where that document is gone)
    fn taken(mut self, arena: &mut crate::dom::RealmArena, source: i32) -> (String, String) {
        if !self.settled && arena.navigables.fully_active(source) {
            self.settle(&crate::referrer::navigation_referrer(arena, source, ""));
        }
        self.referrer
    }
}
// __dom.settleSubmissions(): the task the calling realm's document's form's submission queued — but its navigation itself, which
// the host makes at the event loop's navigation turn, behind whatever else is due.
fn settle_submissions(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let source = realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    let own = crate::referrer::navigation_referrer(arena, source, "");
    arena.frame_navigations.submissions_of(source).for_each(|(_, referrer)| referrer.settle(&own));
    arena.routed_submissions.of(source).for_each(|e| e.referrer.settle(&own));
    for top in std::iter::once(0).chain(arena.stepped_windows()).collect::<Vec<_>>() {
        if let Some(submission) = arena.realm_state_mut(top).and_then(|st| st.navigation_plan.own.submission.as_mut()).filter(|s| s.realm == source) {
            submission.referrer.settle(&own);
        }
    }
}

// A top-level document's location navigation, reload and a submission to it (`FrameSubmission`), and a traversal of its
// session history (`Traversal`, `FrameTraversal`) — of the page, or of a window `window.open` made in this isolate — as a
// flush of the page's tasks stashes them (`flushBegin`); and when the later of them was planned (`PLANNED`), which orders
// the windows' as the host takes them.
#[derive(Default)]
struct Own {
    location: Option<Location>,
    reload: Option<Reload>,
    submission: Option<FrameSubmission>,
    traversal: Option<Traversal>,
    frame_traversal: Option<FrameTraversal>,
    planned: u64,
}

// What the page's document had planned, and was asked of, as a hyperlink's navigation took its place: that one's number, whose
// decline has this one go on (`give_back`), as Chrome 159 and Firefox 162 have it (2026-12-29) — a hyperlink's own, or its
// `location`'s with the order it was planned in. (…not where a form's submission takes its place, whose decline leaves the page
// where it is: HTML's "set the ongoing navigation" and Chrome, where Firefox has the earlier go on)
struct Displaced {
    by: u64,
    plan: DisplacedPlan,
}
enum DisplacedPlan {
    Navigation(Navigation),
    Location(Location, u64),
}

// A traversal of a top-level document's session history that makes its document again (session_history.rs
// `applyTraversal`): the step it goes to — the delta it was asked by, which the page's host judges anew once the tasks
// due before it ran (session_history.rs `Applying`, browser.rb `apply_history_step`) — and the entry the top-level navigable is at there, whose
// document state's resource and request a traversal makes its document of again (HTML "apply the history step") — and
// whether the user asked for it, its request then made by no document (session_history.rs `Queued::by_user`).
pub(crate) struct Traversal {
    pub(crate) step: i64,
    pub(crate) delta: i64,
    pub(crate) entry: u64,
    pub(crate) by_user: bool,
}

// …and one that keeps its document, moving a frame of it: the step it goes to, each navigable whose active entry the step
// moves with the entry and whether that is of the document it is at — what the host applies as it applies the page's
// (browser.rb `traverse_navigables_of`), the traversals queued after it applied then, from the step it went to. No ongoing
// navigation of the window's own: HTML "apply the history step" sets that of the navigables whose documents it changes
// alone (the host cancels the frames').
// (…and the order it was planned in, which the navigation turn makes due: `takeTraversal`)
pub(crate) struct FrameTraversal {
    pub(crate) step: i64,
    pub(crate) changes: Vec<crate::session_history::Change>,
    pub(crate) planned: u64,
    pub(crate) by_user: bool,
}

// A hyperlink's download: its URL, the file name its `download` suggests, the link's referrer policy ('' the document's)
// and a `blob:` URL's blob, taken as it was followed — the page may revoke the URL as soon as `click()` returns.
struct Download {
    url: String,
    filename: String,
    policy: String,
    blob: Option<v8::Global<v8::Value>>,
}
// A reload: whether the document had transient activation as it began, and — one of a document at a `blob:` URL — the
// blob it was made of, taken then (a window's, whose document no session history entry of the host keeps).
pub(crate) struct Reload {
    activated: bool,
    blob: Option<v8::Global<v8::Value>>,
    // …the session history entry it makes the document of again, and the URL the document was at (session_history.rs
    // `entry_to_reload`)…
    entry: Option<(u64, String)>,
    url: String,
    // …and the mark of the document's tasks queued by the time the task that planned it ended — as the host first came
    // to take it (timers.rs `task_mark`): those its history step unloads the document after (`queued_by`, which the
    // host runs first). The traversal queue runs in parallel with the document's tasks: one of them that navigates begins
    // a navigation before the reload's history step is taken, which that navigation supersedes (`plan_location`) —
    // Chrome 156 and Firefox 159 measured: `setTimeout(() => location.href = x, 0); location.reload()` goes to `x`,
    // reloading nothing, on the page and in a pop-up.
    mark: Option<(u64, f64)>,
}

static PLANNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) fn planned_so_far() -> u64 {
    PLANNED.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn next_planned() -> u64 {
    PLANNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

// A navigation of the page its document's Location or `open()` began as the page hid, going on to another: where it goes,
// whether it replaces the entry, its Referer and policy, and whether its source had transient activation.
pub(crate) struct Hidden {
    url: String,
    replace: bool,
    referrer: (String, String),
    activated: bool,
    // …a `blob:` URL's blob, and the origin of the page it left.
    blob: Option<v8::Global<v8::Value>>,
    origin: String,
}

#[derive(Default)]
pub(crate) struct NavigationPlan {
    navigation: Option<Navigation>,
    submission: Option<Submission>,
    // (…the downloads its hyperlinks planned, in order — two clicked in one task both downloaded, as Chrome 156 measured
    // 2026-11-01 downloads them — each its URL, file name, and the referrer policy the hyperlink's `rel` /
    // `referrerpolicy` set, '' none)
    // (…each with the order it was planned in: `plannedNext`)
    download: std::collections::VecDeque<Download>,
    // (…its own: a location navigation, a reload, a frame's submission to it, a traversal of its session history)
    own: Own,
    // Whether the traversal planned ends a navigation of the document that it was not asked of yet — a hyperlink's, a refresh's —
    // and is to be before the traversal asks it in its turn (`traversalEnds`). (…a form's is `submission` still)
    unasked: bool,
    // …and a window's form's submission it ends, whose `navigation` is told of it, and its document asked of it, ahead of the
    // traversal (Chrome 159 and Firefox 162: `navigate` twice, `push` and then `traverse`, whichever was begun first).
    ended: Option<FrameSubmission>,
    // The hyperlink's navigation the host took and is to ask the document of, once what is due before it ran (`asks_now`): what
    // one of those tasks begins, or ends, finds it as if planned still, until its request is made (`navigation_awaited`) or it is
    // declined.
    taken: Option<Navigation>,
    displaced: Option<Displaced>,
    // What the plan was as the host began running the tasks due before a navigation of the document — kept apart while
    // they run (`flushBegin`) — and what they planned, kept once they ran (`flushEnd`): for the host to put back where
    // the navigation commits no document after all (`flushRestore`).
    saved: Option<Own>,
    flushed: Option<Own>,
}

// A form's submission a frame's document made into a new window, which no navigable has yet to plan it (a frame's:
// frame_navigation.rs `HostNavigation::Submit`; a top-level one's: `FrameSubmission`). Chosen as it was submitted, taken at the
// event loop's navigation turn in the order they were made, a form's later one replacing its earlier (HTML "plan to
// navigate").
#[derive(Default)]
pub(crate) struct RoutedSubmissions {
    entries: Vec<RoutedSubmission>,
    saved: Option<Vec<RoutedSubmission>>,
    flushed: Option<Vec<RoutedSubmission>>,
}
struct RoutedSubmission {
    planned: u64,
    source: i32,
    // (…going on past its document, a navigation of it taken after it was planned: `hold_of`)
    held: bool,
    form: crate::dom::NodeId,
    request: v8::Global<v8::Value>,
    route: Route,
    referrer: FormReferrer,
}
impl RoutedSubmissions {
    // The order the first of them was planned in, none for none: the host takes them as the event loop's navigation turn
    // makes them due (frame_navigation.rs `Plans::through`).
    pub(crate) fn first_planned(&self) -> Option<u64> {
        self.entries.iter().map(|e| e.planned).min()
    }
    // Those realm `source`'s document planned going on past it, whose Referer is `own` (`FrameNavigations::hold_planned_of`).
    pub(crate) fn hold_of(&mut self, source: i32, own: &(String, String)) {
        for e in self.of(source) {
            e.held = true;
            e.referrer.settle(own);
        }
    }
    fn of(&mut self, source: i32) -> impl Iterator<Item = &mut RoutedSubmission> {
        self.entries.iter_mut().filter(move |e| e.source == source)
    }
}

// Where a form's submission goes (`route`) — the page's, a frame's: its own navigable, the top-level traversable,
// another frame's — by its container, whatever document it has by the time the host navigates it (none made yet: the
// host makes it one) — a window's of this isolate, by the realm of its document, or a new one — named by its target, ''
// for `_blank` — or none its sandbox lets it navigate.
pub(crate) enum Route {
    SelfTarget,
    Top,
    Frame(crate::dom::NodeId),
    Window(i32),
    NewWindow(Vec<u16>),
    Blocked,
}

// The navigable target `target` chooses from realm `realm`'s document (HTML "the rules for choosing a navigable":
// navigables.rs `choose_navigable`) — the top-level traversable of a frame of a window that window's.
fn route(arena: &crate::dom::RealmArena, realm: i32, target: &[u16]) -> Route {
    use crate::navigables::Choice;
    match arena.choose_navigable(realm, target) {
        Choice::Current => Route::SelfTarget,
        Choice::Frame(container) => Route::Frame(container),
        // (…the page's: its own tree's, or the one a name found from a window's)
        Choice::TopLevel(0) | Choice::Window(0) => Route::Top,
        // (…a window's of this isolate: its own tree's — or a discarded frame's own — or the one a name found from
        // another tree)
        Choice::TopLevel(window) | Choice::Window(window) => Route::Window(window),
        // (…`_blank`'s, named none; a name no navigable of this isolate has — of its browsing context group, which no
        // window of another isolate is of — a new one of its name)
        Choice::New if crate::navigables::target_keyword(&String::from_utf16_lossy(target)) == crate::navigables::TARGET_BLANK => {
            Route::NewWindow(Vec::new())
        }
        Choice::New => Route::NewWindow(target.to_vec()),
        Choice::Blocked => Route::Blocked,
    }
}
impl Own {
    // Whether it holds a navigation the document is yet to be asked of.
    fn asks(&self) -> bool {
        self.submission.is_some() || self.location.as_ref().is_some_and(|l| !l.prompted && l.document.is_none())
    }
    // What a flush planned, `flushed`, put back where nothing was planned since — whether any was.
    fn restore(&mut self, flushed: Own) -> bool {
        let mut restored = false;
        if self.location.is_none() && flushed.location.is_some() {
            self.location = flushed.location;
            restored = true;
        }
        if self.reload.is_none() && flushed.reload.is_some() {
            self.reload = flushed.reload;
            restored = true;
        }
        if self.submission.is_none() && flushed.submission.is_some() {
            self.submission = flushed.submission;
            restored = true;
        }
        if self.traversal.is_none() && flushed.traversal.is_some() {
            self.traversal = flushed.traversal;
            restored = true;
        }
        if self.frame_traversal.is_none() && flushed.frame_traversal.is_some() {
            self.frame_traversal = flushed.frame_traversal;
            restored = true;
        }
        if restored {
            self.planned = self.planned.max(flushed.planned);
        }
        restored
    }
}

impl NavigationPlan {
    // A `download` hyperlink's resource at `url` to be saved as `filename` (`Download`).
    pub(crate) fn plan_download(&mut self, url: String, filename: String, policy: String, blob: Option<v8::Global<v8::Value>>) {
        self.download.push_back(Download { url, filename, policy, blob });
    }
    // What was planned let go, a navigation planned after it — which begins the navigable's ongoing navigation, as the
    // caller has the traversable record (session_history.rs `begin_navigation_of`).
    fn supersede(&mut self) {
        self.let_go();
    }
    // …what was planned let go, by a reload (`plan_reload`): which is no navigation that ends a `javascript:` URL's —
    // HTML "reload a navigable" sets no ongoing navigation, its "apply the reload history step" queued on the traversal
    // queue instead (Firefox 162 runs the script of one begun before a reload, Chrome 159 doesn't; of one begun after it,
    // Chrome does and Firefox doesn't). (…not a traversal moving a frame, which is no navigation of the document's own: HTML "apply the
    // history step" sets the ongoing navigation of the navigables whose documents it changes alone)
    fn let_go(&mut self) {
        self.navigation = None;
        self.submission = None;
        self.displaced = None;
        self.unasked = false;
        self.own = Own { frame_traversal: self.own.frame_traversal.take(), ..Own::default() };
    }
    // The navigation planned, which another is to take the place of: a hyperlink's — the one the host took, as yet the `ongoing`
    // one, too — or a `location`'s of a document to make. (…the document was asked of it by then: location_navigation.rs
    // `ask_of_planned`)
    fn displace(&mut self, ongoing: Option<u64>) -> Option<DisplacedPlan> {
        let location = self.own.location.take_if(|l| l.document.is_none());
        let navigation = self.navigation.take().or(self.taken.take_if(|n| ongoing == Some(n.ongoing)));
        navigation.map(DisplacedPlan::Navigation).or(location.map(|l| DisplacedPlan::Location(l, self.own.planned)))
    }
    // A traversal of the document's window that makes its document again planned (`Traversal`): the navigation planned
    // before it let go — HTML "apply the history step" sets the ongoing navigation to "traversal".
    // …and whether one is planned: a location navigation or a reload planned after it is ignored, HTML "navigate"
    // returning for a navigable whose ongoing navigation is "traversal".
    pub(crate) fn traversal_planned(&self) -> bool {
        self.own.traversal.is_some()
    }
    // …and whether what is planned is a `javascript:` URL's document, which replaces this one before its load
    // (document_lifecycle.rs `load_due_now`).
    pub(crate) fn javascript_document_planned(&self) -> bool {
        self.own.location.as_ref().is_some_and(|l| l.document.is_some())
    }
    // …and whether a location navigation is.
    pub(crate) fn location_planned(&self) -> bool {
        self.own.location.is_some()
    }
    // …and whether what is comes ahead of the load of the document of realm `cid`, the plan's own: a reload it asked for as it
    // was parsed, or a hyperlink's navigation or a form's submission it made.
    pub(crate) fn before_load(&self, cid: i32) -> bool {
        self.navigation.is_some() || self.submission.is_some() || self.own.reload.is_some() || self.own.submission.as_ref().is_some_and(|s| s.realm == cid)
    }
    // (…its document asked whether it may be unloaded for that one all the same, as HTML "navigate" has each navigation ask: Chrome
    // 159 and Firefox 162)
    // (…a window's form's told and asked of as the host takes the traversal: `end_submission`)
    pub(crate) fn plan_traversal(&mut self, traversal: Traversal, page: bool) {
        if !page {
            self.end_submission();
        }
        let unasked = self.unasked
            || self.taken.take().is_some_and(|n| !n.asked)
            || self.navigation.as_ref().is_some_and(|n| !n.asked)
            || self.own.asks();
        let submission = self.submission.take();
        self.supersede();
        (self.unasked, self.submission) = (unasked, submission);
        self.own.traversal = Some(traversal);
        self.own.planned = next_planned();
    }
    fn end_submission(&mut self) {
        self.ended = self.own.submission.take().or(self.ended.take());
    }
    // (…`by_host` one the host applied, which it takes at once: due already)
    pub(crate) fn plan_frame_traversal(&mut self, traversal: FrameTraversal, by_host: bool) {
        let planned = if by_host { 0 } else { next_planned() };
        self.own.frame_traversal = Some(FrameTraversal { planned, ..traversal });
    }
    // The document asked if it may be unloaded.
    pub(crate) fn asked(&mut self) {
        if let Some(taken) = &mut self.taken {
            taken.asked = true;
        }
    }
    // The order the hyperlink's navigation or the form's submission planned, or the navigation taken by the host, that the
    // document is yet to be asked of was planned in, none for none.
    pub(crate) fn unasked_plan(&self) -> Option<u64> {
        let navigation = self.navigation.as_ref().filter(|n| !n.asked).map(|n| n.planned);
        let submission = self.submission.as_ref().filter(|s| !s.asked).map(|s| s.planned);
        navigation.or(submission).or(self.taken.as_ref().filter(|n| !n.asked).map(|n| n.planned))
    }
    // …the submission's, from now on asked of. (…by the host alone: another navigation begun after it ends it unasked,
    // `asks_now` — Chrome 159 for a `location` and a link, Firefox 162 for a `location`)
    pub(crate) fn asks_submission_now(&mut self) -> Option<u64> {
        let submission = self.submission.as_mut().filter(|s| !s.asked)?;
        submission.asked = true;
        Some(submission.planned)
    }
    // …and whether a traversal of either kind waits for the host to apply it: those queued after it wait for it, their
    // steps judged from the one it goes to (session_history.rs `applyTraversal`).
    pub(crate) fn traversal_waiting(&self) -> bool {
        self.own.traversal.is_some() || self.own.frame_traversal.is_some()
    }
}

// The navigation realm `cid`'s navigable is on to that its document is yet to be asked of, from now on asked: the order it was
// planned in, 0 for one the host took, or a traversal planned ended — none for none, nor where it is being asked, or unloaded
// (location_navigation.rs `ask_of_planned`).
pub(crate) fn asks_now(arena: &mut crate::dom::RealmArena, cid: i32) -> Option<u64> {
    if arena.unloading(cid) {
        return None;
    }
    if let Some(container) = arena.live_container(cid) {
        return arena.frame_navigations.asks_now(container);
    }
    let ongoing = crate::session_history::ongoing_navigation_of(arena, cid);
    let opens = arena.window_history(cid).is_some_and(|(history, _)| history.opens(ongoing));
    let plan = &mut arena.realm_state_mut(cid)?.navigation_plan;
    let taken = plan.taken.as_mut().filter(|n| !n.asked && ongoing == Some(n.ongoing));
    let unasked_taken = taken.map(|n| n.asked = true).is_some();
    if std::mem::take(&mut plan.unasked) || unasked_taken {
        return Some(0);
    }
    if let Some(n) = plan.navigation.as_mut().filter(|n| !n.asked) {
        n.asked = true;
        return Some(n.planned);
    }
    // (…not the one a window was opened with: `SessionHistory::opens`)
    let location = plan.own.location.as_mut().filter(|l| !l.prompted && l.document.is_none() && !opens)?;
    location.prompted = true;
    Some(plan.own.planned)
}
// …and let go, where it still stands: its document is not to be unloaded.
pub(crate) fn declined(arena: &mut crate::dom::RealmArena, cid: i32, planned: u64) {
    if let Some(container) = arena.live_container(cid) {
        return arena.frame_navigations.declined(container, planned);
    }
    let Some(plan) = arena.realm_state_mut(cid).map(|st| &mut st.navigation_plan) else { return };
    if planned == 0 {
        if !plan.traversal_waiting() && !give_back(arena, cid) {
            begin_navigation_of(arena, cid, None);
        }
        return;
    }
    if plan.own.planned == planned {
        plan.own.location = None;
    }
    let navigation = plan.navigation.take_if(|n| n.planned == planned).map(|n| (n.ongoing, n.before));
    let submission = plan.submission.take_if(|s| s.planned == planned).map(|s| (s.ongoing, s.before));
    if give_back(arena, cid) {
        return;
    }
    // (…the navigation whose response is awaited under way again)
    if let Some((ongoing, Some(before))) = navigation.or(submission) {
        if crate::session_history::ongoing_navigation_of(arena, cid) == Some(ongoing) {
            crate::session_history::resume_navigation_of(arena, cid, before);
        }
    }
}

// The navigation of realm `cid`'s document that the one under way, declined now, took the place of (`Displaced`) planned again,
// and under way — whether there was one. (…the one declined over, no later one to take its place: `taken`)
fn give_back(arena: &mut crate::dom::RealmArena, cid: i32) -> bool {
    let ongoing = crate::session_history::ongoing_navigation_of(arena, cid);
    let Some(plan) = arena.realm_state_mut(cid).map(|st| &mut st.navigation_plan) else { return false };
    plan.taken = None;
    let Some(displaced) = plan.displaced.take_if(|d| ongoing == Some(d.by)) else { return false };
    let number = match displaced.plan {
        DisplacedPlan::Navigation(navigation) => plan.navigation.insert(navigation).ongoing,
        DisplacedPlan::Location(location, planned) => {
            plan.own.planned = planned;
            plan.own.location.insert(location).ongoing
        }
    };
    crate::session_history::resume_navigation_of(arena, cid, number);
    true
}
// __dom.navigationDeclined(): …the page's document's, the user having declined the navigation the host took.
fn navigation_declined(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    give_back(realm(scope, cid), cid);
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "planNavigation", plan_navigation);
    register(scope, ns, "supersedePlanned", supersede_planned);
    register(scope, ns, "takeNavigation", take_navigation);
    register(scope, ns, "takenAsked", taken_asked);
    register(scope, ns, "navigationDeclined", navigation_declined);
    register(scope, ns, "takeSubmission", take_submission);
    register(scope, ns, "declineSubmission", decline_submission);
    register(scope, ns, "plannedSubmission", planned_submission);
    register(scope, ns, "takeDownload", take_download);
    register(scope, ns, "clickPlanned", click_planned);
    register(scope, ns, "takeLocation", take_location);
    register(scope, ns, "hiddenNavigationBegun", hidden_navigation_begun);
    register(scope, ns, "planAfterHiding", plan_after_hiding);
    register(scope, ns, "takeReload", take_reload);
    register(scope, ns, "takeTraversal", take_traversal);
    register(scope, ns, "traversalEnds", traversal_ends);
    register(scope, ns, "takeWindowNavigations", take_window_navigations);
    register(scope, ns, "windowsPlanned", windows_planned);
    register(scope, ns, "planFormSubmission", plan_form_submission);
    register(scope, ns, "planWindowSubmission", plan_window_submission);
    register(scope, ns, "takeRoutedSubmission", take_routed_submission);
    register(scope, ns, "settleSubmissions", settle_submissions);
    register(scope, ns, "submissionRoute", submission_route);
    register(scope, ns, "takeFrameSubmission", take_frame_submission);
    register(scope, ns, "ownPlanned", own_planned);
    register(scope, ns, "plannedNext", planned_next);
    register(scope, ns, "plannedThrough", planned_through);
    register(scope, ns, "frameNavigationLeft", frame_navigation_left);
    register(scope, ns, "navigationAwaited", navigation_awaited);
    register(scope, ns, "flushedLocation", flushed_location);
    register(scope, ns, "flushedReload", flushed_reload);
    register(scope, ns, "stopOwnLoading", stop_own_loading);
    register(scope, ns, "flushBegin", flush_begin);
    register(scope, ns, "flushEnd", flush_end);
    register(scope, ns, "flushRestore", flush_restore);
}

fn plan<'a>(scope: &'a mut v8::PinScope<'_, '_>) -> &'a mut NavigationPlan {
    let cid = realm_id(scope);
    &mut realm(scope, cid).navigation_plan
}

// __dom.planNavigation(url, target, referrerPolicy): a hyperlink's navigation planned — a `blob:` URL's blob taken as it
// was followed (blob_urls.rs `navigation_blob`) — where the navigable its target chooses (HTML "follow the
// hyperlink") is its own or its tree's top, superseding what the page planned before where that is the page's own. None
// for any other the bindings route before they plan (navigables.rs `linkRoute`): a frame's, which they navigate where
// they reach it (dom-nodes.js `anchorActivateNavigate`), another top-level traversable's, a new one — made as the link is
// followed — or one its sandbox keeps it from navigating. -> whether it is the page's, planned by a task of the event loop's or
// with another under way, for the host to go on to at the navigation turn (browser.rb `take_frame_navigations_due`).
fn plan_navigation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::navigables::Choice;
    let text = |scope: &mut v8::PinScope<'_, '_>, i: i32| args.get(i).to_rust_string_lossy(scope);
    let (url, referrer_policy) = (text(scope, 0), text(scope, 2));
    let target = crate::dom::utf16_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let choice = arena.choose_navigable(cid, &target);
    if !matches!(choice, Choice::Current | Choice::TopLevel(_)) {
        return;
    }
    if arena.local_file_refused(cid, &url) {
        return;
    }
    let chosen = arena.chosen_realm(cid, choice);
    if let Some(chosen) = chosen {
        // (…nor by a document a `beforeunload` listener took away)
        if crate::location_navigation::ask_of_planned(scope, chosen).is_none() || !realm(scope, cid).navigables.fully_active(cid) {
            return;
        }
    }
    let arena = realm(scope, cid);
    let in_place = chosen.is_some_and(|chosen| arena.navigates_in_place(Some(cid), chosen, &url));
    let replace = chosen.is_some_and(|chosen| arena.replaces_entry(Some(cid), chosen, &url));
    // (…what it takes of its document taken ahead of the listeners it is told to: location_navigation.rs `navigate`)
    let referrer = crate::referrer::navigation_referrer(arena, cid, &referrer_policy);
    let container = crate::referrer::policy_container(arena, cid);
    let blob = crate::blob_urls::navigation_blob(scope, &url);
    let arena = realm(scope, cid);
    // (…told its `navigation`, but by a navigable traversing, which HTML "navigate" ignores it of)
    if let Some(chosen) = chosen.filter(|&chosen| !traversal_begun(arena, chosen)) {
        let kind = if in_place { "replace" } else { "push" };
        if fire(scope, chosen, Firing { kind, url: &url, same_document: false, initiator: cid, download: None }) != Some(true) {
            return;
        }
    }
    let arena = realm(scope, cid);
    let page = arena.is_page(cid);
    let activated = arena.transiently_activated(cid);
    // (…none of a navigable traversing: HTML "navigate" ignores it)
    if page && arena.navigation_plan.traversal_planned() {
        arena.navigation_plan.unasked = true;
        return;
    }
    let (before, ongoing, displaced) = if page { begin_in_plan(arena, cid) } else { (None, 0, None) };
    arena.navigation_plan.displaced = displaced;
    arena.navigation_plan.navigation = Some(Navigation { url, referrer, container, blob, activated, ongoing, replace, asked: false, planned: next_planned(), before });
    rv.set_bool(before.is_some() || page && crate::dom::dom(scope).arena.event_loop.stepping());
}

// …begun, what the page of realm `cid` planned before it superseded: the navigation under way until then, its number, and what it
// took the place of.
fn begin_in_plan(arena: &mut crate::dom::RealmArena, cid: i32) -> (Option<u64>, u64, Option<Displaced>) {
    // (…that one's own where the one it stands in for was never asked of)
    let under_way = crate::session_history::ongoing_navigation_of(arena, cid);
    let plan = &mut arena.navigation_plan;
    let stood_for = plan.navigation.as_ref().map(|n| n.before).or(plan.submission.as_ref().map(|s| s.before));
    let displaced = plan.displace(under_way);
    plan.supersede();
    let before = stood_for.unwrap_or(under_way);
    let ongoing = begin_navigation_of(arena, cid, None);
    (before, ongoing, displaced.map(|plan| Displaced { by: ongoing, plan }))
}

// …a form's request told whether its realm's window had transient activation as it was submitted.
fn note_activation(scope: &mut v8::PinScope<'_, '_>, request: v8::Local<'_, v8::Object>, activated: bool) {
    if let Some(key) = v8::String::new(scope, "userActivated") {
        let value = v8::Boolean::new(scope, activated);
        request.set(scope, key.into(), value.into());
    }
}

// __dom.supersedePlanned(): a navigation of the top-level document planned elsewhere (a traversal making its document again,
// a location's, a click's) — the navigation, the submission, the location navigation, the reload and a frame's submission
// planned before it taken by none.
fn supersede_planned(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    // (…not a traversal's, which a navigation of the navigable it traverses is ignored by: HTML "navigate")
    if arena.navigation_plan.traversal_planned() {
        return;
    }
    arena.navigation_plan.supersede();
    begin_navigation_of(arena, cid, None);
}

// Whether a navigation or a submission the script of realm `cid`'s `javascript:` URL planned — that one's navigation numbered
// `navigation`, 0 for one a frame was made at — is yet for the host to take: it outranks the document the script's string result
// would make (javascript_urls.rs), as one planned before it doesn't.
pub(crate) fn navigation_planned(arena: &crate::dom::RealmArena, cid: i32, navigation: u64) -> bool {
    // (…a frame's: its container's to plan)
    arena.live_container(cid).is_some_and(|c| arena.frame_navigations.submission_planned(c))
        || arena.realm_state(cid).is_some_and(|st| {
            let plan = &st.navigation_plan;
            plan.submission.is_some() || plan.navigation.is_some() && !crate::session_history::javascript_due_of(arena, cid, navigation)
        })
}

// __dom.takeNavigation() -> [url, [referrerSource, referrerPolicy], blob, activated, ongoing, replace, [source referrer policy,
// source CSP list], asked] of the navigation planned, which the realm
// plans no more — or null.
fn take_navigation(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    if let Some(values) = navigation_taken(scope) {
        rv.set(v8::Array::new_with_elements(scope, &values).into());
    }
}
fn navigation_taken<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<[v8::Local<'s, v8::Value>; 8]> {
    let n = plan(scope).navigation.take()?;
    plan(scope).taken = Some(n.clone());
    let blob = n.blob.map_or_else(|| v8::undefined(scope).into(), |b| v8::Local::new(scope, b));
    let url = v8::String::new(scope, &n.url)?;
    let referrer = [v8::String::new(scope, &n.referrer.0)?.into(), v8::String::new(scope, &n.referrer.1)?.into()];
    let referrer = v8::Array::new_with_elements(scope, &referrer).into();
    let container = container_value(scope, n.container);
    let (activated, replace) = (v8::Boolean::new(scope, n.activated).into(), v8::Boolean::new(scope, n.replace).into());
    let (ongoing, asked) = (v8::Number::new(scope, n.ongoing as f64).into(), v8::Boolean::new(scope, n.asked).into());
    Some([url.into(), referrer, blob, activated, ongoing, replace, container, asked])
}

// __dom.takenAsked() -> whether the document was asked of the navigation the host took (`takeNavigation`) since, by one of the
// tasks due before it.
fn taken_asked(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(plan(scope).taken.as_ref().is_none_or(|n| n.asked));
}

// __dom.takeSubmission() -> the request of the submission planned, which the realm plans no more, or null: `prompted` where the
// document was asked of it already (`ask_of_page_plan`).
fn take_submission(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(Submission { request, asked, .. }) = plan(scope).submission.take() else { return };
    let request = v8::Local::new(scope, request);
    if let (true, Ok(object), Some(key)) = (asked, v8::Local::<v8::Object>::try_from(request), v8::String::new(scope, "prompted")) {
        let value = v8::Boolean::new(scope, true);
        object.set(scope, key.into(), value.into());
    }
    rv.set(request);
}

// __dom.declineSubmission(): that submission let go, its `navigate` event canceled: the navigation under way before it goes on.
fn decline_submission(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if let Some(planned) = arena.navigation_plan.submission.as_ref().map(|s| s.planned) {
        declined(arena, cid, planned);
    }
}
// __dom.plannedSubmission() -> …that request, planned still.
fn planned_submission(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(request) = plan(scope).submission.as_ref().map(|s| s.request.clone()) else { return };
    rv.set(v8::Local::new(scope, request));
}

// __dom.takeDownload() -> [url, filename, realm, policy, blob] of a download a document of this isolate planned — the calling
// realm's, else a frame's, else a window's: each realm keeps its own plan, and a frame's script (a timer's, one the driver
// runs in it) plans one the host takes as any task ends — `realm` the one whose document planned it, the download's
// initiator — which it plans no more, or null.
fn take_download(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    if let Some(values) = download_taken(scope) {
        rv.set(v8::Array::new_with_elements(scope, &values).into());
    }
}
fn download_taken<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<[v8::Local<'s, v8::Value>; 5]> {
    let cid = first_download_of(scope)?;
    let Download { url, filename, policy, blob, .. } = realm(scope, cid).navigation_plan.download.pop_front()?;
    let blob = blob.map_or_else(|| v8::undefined(scope).into(), |b| v8::Local::new(scope, b));
    let (url, filename, policy) = (v8::String::new(scope, &url)?, v8::String::new(scope, &filename)?, v8::String::new(scope, &policy)?);
    Some([url.into(), filename.into(), v8::Integer::new(scope, cid).into(), policy.into(), blob])
}
// …the realm whose document planned the next one.
fn first_download_of(scope: &mut v8::PinScope<'_, '_>) -> Option<i32> {
    let own = realm_id(scope);
    let arena = &crate::dom::dom(scope).arena;
    let others: Vec<i32> = arena.linked_frame_realms().into_iter().chain(arena.stepped_windows()).filter(|&r| r != own).collect();
    std::iter::once(own).chain(others).find(|&cid| !realm(scope, cid).navigation_plan.download.is_empty())
}

// __dom.clickPlanned() -> what a click's release left planned for the host to take: a submission (`CLICK_SUBMIT`), a
// hyperlink's navigation or a download (`CLICK_FOLLOW`), or null for neither.
const CLICK_SUBMIT: u32 = 0;
const CLICK_FOLLOW: u32 = 1;
fn click_planned(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    if plan(scope).submission.is_some() {
        rv.set_uint32(CLICK_SUBMIT);
    } else if plan(scope).navigation.is_some() || first_download_of(scope).is_some() {
        rv.set_uint32(CLICK_FOLLOW);
    }
}

// The navigation of the page realm `source`'s document begins as the page hides — in its `pagehide`, its
// `visibilitychange` — going on to another (navigables.rs `opens_as_hiding`), kept for the document that comes to make
// (`plan_after_hiding`), where that is of the page's origin: Chrome 159 and Firefox 162 both end at its URL then, over HTML
// "navigate", "If navigable's active document's unload counter is greater than 0, then … return" — and both leave another
// site's page be, Firefox another origin's too, as the text has it. They part on the way: Chrome loads that document first
// and makes an entry of both, as here, Firefox lets it go unmade. (…a location's or an `open()`'s alone: a link's Firefox
// ignores, a form's both do. And of the page's alone: of a frame's document and a pop-up's Firefox makes it and Chrome
// doesn't, as they part where it is replaced in its entry, reloaded or left by a traversal, so the text stands there.)
pub(crate) fn plan_hidden(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: i32, url: String, replace: bool, policy: &str, activated: bool) {
    let arena = realm(scope, cid);
    let hiding = arena.opens_as_hiding(cid) || arena.opens_as_hiding(source);
    if !arena.is_page(cid) || !hiding || crate::url_ops::is_fragment_navigation(arena.location.href(), &url) || url.starts_with("javascript:") {
        return;
    }
    let origin = arena.location.origin().to_owned();
    let referrer = crate::referrer::navigation_referrer(arena, source, policy);
    let replace = replace || arena.replaces_entry(Some(source), cid, &url);
    let blob = crate::blob_urls::navigation_blob(scope, &url);
    realm(scope, cid).navigables.walks.hidden = Some(Hidden { url, replace, referrer, activated, blob, origin });
}
// __dom.hiddenNavigationBegun() -> whether the page's unloading, done now, left one.
fn hidden_navigation_begun(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).navigables.walks.hidden.is_some());
}
// __dom.planAfterHiding(): the page, its next document loaded, navigated on as the one it left asked — unless that document
// is of another origin or at that URL, or navigates the page itself.
fn plan_after_hiding(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let Some(Hidden { url, replace, referrer: (source, policy), activated, blob, origin }) = arena.navigables.walks.hidden.take() else { return };
    let plan = &arena.navigation_plan;
    let planned = plan.own.location.is_some() || plan.own.reload.is_some() || plan.navigation.is_some() || plan.submission.is_some();
    // (…an opaque origin the same as no other)
    if planned || origin == "null" || arena.location.origin() != origin || arena.location.href() == url {
        return;
    }
    let container = crate::referrer::policy_container(arena, cid);
    plan_location(scope, cid, url, replace, Some((cid, source, policy)), container, activated, blob, false);
}

// The navigation of realm `cid`'s top-level document to `url` planned (`Location`), superseding what it planned before —
// `initiator` the realm whose script began it, with the Referer its document sends (referrer.rs `navigation_referrer`), none
// for the document's own refresh; `container` the policy container of the document that began it; `blob` a `blob:` URL's blob, which a
// revoke after it began does not take back (blob_urls.rs `navigation_blob`): each as it was when it began — `prompted` whether
// its document was asked already (`Location::prompted`). None while a traversal is planned (`traversal_planned`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_location(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    url: String,
    replace: bool,
    initiator: Option<(i32, String, String)>,
    container: (String, Option<String>),
    activated: bool,
    blob: Option<v8::Global<v8::Value>>,
    prompted: bool,
) {
    let arena = realm(scope, cid);
    if arena.navigation_plan.traversal_planned() {
        arena.navigation_plan.unasked |= !prompted;
        return;
    }
    let arena = arena.enter(cid);
    arena.navigation_plan.supersede();
    let ongoing = begin_navigation_of(arena, cid, None);
    // (…its document aborted: HTML "navigate", as a frame's is — not yet by a hyperlink's)
    if prompted || initiator.is_none() {
        crate::frame_navigation::abort_document(arena, cid);
    }
    let plan = &mut arena.navigation_plan;
    plan.own.location = Some(Location { url, replace, initiator, activated, blob, ongoing, document: None, container, prompted });
    plan.own.planned = next_planned();
}
// The string the script of realm `cid`'s top-level document's `javascript:` URL, its navigation numbered `navigation`, returned,
// `markup`, planned as the document that replaces it at its URL — HTML "navigate to a javascript: URL" finalizing its navigation
// with a new entry in place of the active one, on the traversal queue, so off the stack of the script that made it. It is its
// navigable's navigation from here, ending the one under way and the `javascript:` URLs begun after it, and a later one ends it
// (`location.href = '/x'; location.href = 'javascript:"…"'` ends on the string's document in Firefox 162, on `/x` in Chrome 159: the
// text's answer). What its script did to the ongoing navigation is no reason for none: a `stop()` in it, a `document.open()`, a
// `history.back()` make the document all the same (Chrome, and for the traversal Firefox, measured). None beside a location
// navigation its script began, which would replace it at once (both browsers make none, the state they end in the same), nor
// beside the document of a `javascript:` URL before it, which both browsers go on to make, nor a reload or a window's traversal
// planned, whose document its navigable goes on to make.
pub(crate) fn plan_javascript_document(arena: &mut crate::dom::RealmArena, cid: i32, navigation: u64, markup: String) {
    let begun_since = !crate::session_history::javascript_due_of(arena, cid, navigation);
    let own = &arena.navigation_plan.own;
    if own.location.as_ref().is_some_and(|l| begun_since || l.document.is_some()) || own.reload.is_some() || own.traversal.is_some() {
        return;
    }
    let ongoing = begin_navigation_of(arena, cid, None);
    let url = arena.location.href().to_owned();
    let plan = &mut arena.navigation_plan;
    plan.navigation = None;
    plan.own.location = Some(Location { url, replace: true, initiator: None, activated: false, blob: None, ongoing, document: Some(markup), container: Default::default(), prompted: false });
    plan.own.planned = next_planned();
}
// Realm `cid`'s top-level document's reload planned, superseding what it planned before — `activated` whether its window
// had transient activation as it began, and its document's blob where that is at a `blob:` URL (`Reload`, blob_urls.rs
// `navigation_blob`). None while a traversal is planned. (…which ends a location navigation or a hyperlink's before it as its
// history step is applied — "apply the history step" step 8.4: "Set navigable's ongoing navigation to "traversal"" — but no
// `javascript:` URL's, which a reload never makes the ongoing navigation of: `let_go`)
pub(crate) fn plan_reload(scope: &mut v8::PinScope<'_, '_>, cid: i32, activated: bool) {
    let arena = realm(scope, cid);
    if arena.navigation_plan.traversal_planned() {
        return;
    }
    let here = arena.location.href().to_owned();
    let blob = crate::blob_urls::navigation_blob(scope, &here);
    let arena = realm(scope, cid);
    arena.navigation_plan.let_go();
    // (…one that is being parsed goes on, its reload a step of its history to come: Firefox 162 and the text, where Chrome 159
    // aborts the parse)
    if !arena.realm_document(cid).is_some_and(|doc| arena.document_states.lifecycle(doc).is_parsing()) {
        crate::frame_navigation::abort_document(arena, cid);
    }
    let entry = crate::session_history::entry_to_reload(arena, cid);
    arena.navigation_plan.own.reload = Some(Reload { activated, blob, entry, url: here, mark: None });
    arena.navigation_plan.own.planned = next_planned();
    arena.frame_navigations.drop_submissions_of(cid);
}
// __dom.takeLocation() -> [url, replace, initiatorRealm, referrerSource, referrerPolicy, activated, blob, ongoing, document,
// [source referrer policy, source CSP list], prompted]
// of the location navigation planned (initiatorRealm and the Referer null for the document's own refresh, blob undefined for none,
// document null for all but a `javascript:` URL's), which it plans no more — or null.
fn take_location(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(l) = plan(scope).own.location.take() else { return };
    let items = location_items(scope, l);
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
fn location_items<'s>(scope: &mut v8::PinScope<'s, '_>, l: Location) -> Vec<v8::Local<'s, v8::Value>> {
    let container = container_value(scope, l.container);
    let (realm, source, policy) = match l.initiator {
        Some((realm, source, policy)) => (
            v8::Integer::new(scope, realm).into(),
            v8::String::new(scope, &source).unwrap().into(),
            v8::String::new(scope, &policy).unwrap().into(),
        ),
        None => (v8::null(scope).into(), v8::null(scope).into(), v8::null(scope).into()),
    };
    vec![
        v8::String::new(scope, &l.url).unwrap().into(),
        v8::Boolean::new(scope, l.replace).into(),
        realm,
        source,
        policy,
        v8::Boolean::new(scope, l.activated).into(),
        l.blob.map_or_else(|| v8::undefined(scope).into(), |b| v8::Local::new(scope, b)),
        v8::Number::new(scope, l.ongoing as f64).into(),
        text_or_null(scope, l.document),
        container,
        v8::Boolean::new(scope, l.prompted).into(),
    ]
}
// __dom.windowsPlanned() -> whether a window `window.open` made in this isolate has a navigation of its own planned —
// a location's, a reload's, a traversal's, one moving a frame of it — or a traversal queued that makes a document again,
// its task still to plan it: what the host's drain takes (`takeWindowNavigations`, history.js
// `applyWindowTraversals`) as it takes the page's, round after round while any is left.
fn windows_planned(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    for w in crate::dom::dom(scope).arena.stepped_windows() {
        if crate::dom::dom(scope).arena.window_history(w).is_some_and(|(h, _)| h.queued_documents()) {
            return rv.set_bool(true);
        }
        let plan = &realm(scope, w).navigation_plan;
        if plan.traversal_waiting() || plan.own.location.is_some() || plan.own.reload.is_some() {
            return rv.set_bool(true);
        }
    }
    rv.set_bool(false);
}
// __dom.takeWindowNavigations() -> the navigations the windows `window.open` made in this isolate planned of their own,
// in the order they were planned, which they plan no more: `[realm, "location", …takeLocation's]` — `"javascript"` for a
// `javascript:` URL's document (`plan_javascript_document`) — `[realm, "reload", activated, blob, url]` and `[realm, "traverse",
// step, entry, by user]` (`Traversal`) — after the
// traversals that move a frame of one, whose tasks ran before them: `[realm, "traverse_navigables", step,
// navigable, entry, same document, …]` (`FrameTraversal`). A window closed is stepped no more,
// and plans none the host takes — nor one closing, whose navigation the task its close queued aborts (HTML "destroy a
// top-level traversable"): taken, and let go.
fn take_window_navigations(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    // (…the window whose plan was made first alone, where `first`: `plannedNext`)
    let windows = if args.get(0).is_true() { first_planned_window(scope).into_iter().collect() } else { crate::dom::dom(scope).arena.stepped_windows() };
    let mut taken = Vec::new();
    let mut waiting = Vec::new();
    let mut frames = Vec::new();
    for w in windows {
        let closing = crate::dom::dom(scope).arena.window_closing(w);
        // (…one moving a frame of it once it is due, as the page's: `takeTraversal`)
        let due = frame_traversal_due(scope, w);
        if let Some(t) = realm(scope, w).navigation_plan.own.frame_traversal.take_if(|_| due).filter(|_| !closing) {
            frames.push((w, t));
        }
        let mut own = std::mem::take(&mut realm(scope, w).navigation_plan.own);
        realm(scope, w).navigation_plan.own.frame_traversal = own.frame_traversal.take();
        // (…a location's or a reload's let go where a traversal its window queued makes its document again: its task,
        // which plans that traversal, goes ahead of them — HTML "apply the history step" sets the ongoing navigation to
        // "traversal", as the page's does: browser.rb `apply_planned_traversals_before_navigations` — not one that makes
        // a frame's document again alone, nor a `javascript:` URL's document, which goes first, the traversal waiting for
        // it: session_history.rs `applyTraversal`)
        let arena = &crate::dom::dom(scope).arena;
        let javascript_document = own.location.as_ref().is_some_and(|l| l.document.is_some());
        if own.traversal.is_none() && !javascript_document && arena.window_history(w).is_some_and(|(h, _)| h.queued_replacing()) {
            let plan = &mut realm(scope, w).navigation_plan;
            plan.ended = own.submission.take().or(plan.ended.take());
            plan.unasked |= own.asks();
            own = Own::default();
        }
        // (…a reload's left planned while a task queued on the window's event loop before it is still to run — which the
        // host runs first: `[realm, "queued", mark]` in its place — as the page's is: `take_reload`)
        if own.location.is_none() && own.reload.is_some() {
            let arena = realm(scope, w);
            arena.navigation_plan.own = own;
            if let Some(queued) = reload_queued(arena) {
                waiting.push((w, queued));
                continue;
            }
            own = std::mem::take(&mut realm(scope, w).navigation_plan.own);
        }
        if (own.location.is_some() || own.reload.is_some() || own.traversal.is_some() || own.submission.is_some()) && !crate::dom::dom(scope).arena.window_closing(w) {
            taken.push((own.planned, w, own));
        }
    }
    taken.sort_by_key(|&(planned, ..)| planned);
    let mut items = Vec::new();
    for (w, t) in frames {
        let item = [vec![v8::Integer::new(scope, w).into()], frame_traversal_items(scope, t)].concat();
        items.push(v8::Array::new_with_elements(scope, &item).into());
    }
    for (w, queued) in waiting {
        let item = [v8::Integer::new(scope, w).into(), v8::String::new(scope, "queued").unwrap().into(), v8::Number::new(scope, queued as f64).into()];
        items.push(v8::Array::new_with_elements(scope, &item).into());
    }
    for (_, w, own) in taken {
        // (…a traversal's document asked of the navigations it ends first, as the page's is: browser.rb
        // `consume_planned_traversal`)
        if own.traversal.is_some() && crate::location_navigation::ask_of_planned(scope, w).is_none() {
            return;
        }
        // (…and, of a form's submission it ends, `[window, "ended", formRealm, request, …route_items]`: told, then asked)
        if let Some(s) = realm(scope, w).navigation_plan.ended.take().filter(|_| own.traversal.is_some()) {
            let item = window_submission_items(scope, w, "ended", s);
            items.push(v8::Array::new_with_elements(scope, &item).into());
        }
        let realm = v8::Integer::new(scope, w).into();
        if let Some(s) = own.submission.filter(|_| own.location.is_none() && own.reload.is_none()) {
            let item = window_submission_items(scope, w, "submit", s);
            items.push(v8::Array::new_with_elements(scope, &item).into());
            continue;
        }
        let item: Vec<v8::Local<v8::Value>> = match (own.location, own.reload, own.traversal) {
            (Some(l), ..) => {
                let kind = if l.document.is_some() { "javascript" } else { "location" };
                [vec![realm, v8::String::new(scope, kind).unwrap().into()], location_items(scope, l)].concat()
            }
            (None, Some(r), _) => {
                if let Some(entry) = r.entry {
                    crate::session_history::return_to_reload(&crate::dom::dom(scope).arena, w, entry);
                }
                vec![
                    realm,
                    v8::String::new(scope, "reload").unwrap().into(),
                    v8::Boolean::new(scope, r.activated).into(),
                    r.blob.map_or_else(|| v8::undefined(scope).into(), |b| v8::Local::new(scope, b)),
                    v8::String::new(scope, &r.url).unwrap().into(),
                ]
            }
            (None, None, Some(t)) => vec![
                realm,
                v8::String::new(scope, "traverse").unwrap().into(),
                v8::Number::new(scope, t.step as f64).into(),
                v8::Number::new(scope, t.entry as f64).into(),
                v8::Boolean::new(scope, t.by_user).into(),
            ],
            (None, None, None) => continue,
        };
        items.push(v8::Array::new_with_elements(scope, &item).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// …a form's: `[window, kind, formRealm, request, …route_items]`, its own document's or another's.
fn window_submission_items<'s>(scope: &mut v8::PinScope<'s, '_>, window: i32, kind: &str, s: FrameSubmission) -> Vec<v8::Local<'s, v8::Value>> {
    let route = if s.realm == window { Route::SelfTarget } else { Route::Window(window) };
    let referrer = s.referrer.taken(&mut crate::dom::dom(scope).arena, s.realm);
    let head = [v8::Integer::new(scope, window).into(), v8::String::new(scope, kind).unwrap().into()];
    [head.as_slice(), &routed_items(scope, s.realm, &s.request, route, &referrer, false)].concat()
}
// …a traversal moving a frame: `["traverse_navigables", by user, step, navigable, entry, same document, …]`
// (`FrameTraversal`).
fn frame_traversal_items<'s>(scope: &mut v8::PinScope<'s, '_>, t: FrameTraversal) -> Vec<v8::Local<'s, v8::Value>> {
    let mut item = vec![
        v8::String::new(scope, "traverse_navigables").unwrap().into(),
        v8::Boolean::new(scope, t.by_user).into(),
        v8::Number::new(scope, t.step as f64).into(),
    ];
    for (nav, id, same_document) in t.changes {
        item.push(v8::Integer::new_from_unsigned(scope, nav).into());
        item.push(v8::Number::new(scope, id as f64).into());
        item.push(v8::Boolean::new(scope, same_document).into());
    }
    item
}
// __dom.takeTraversal(frames) -> the traversal of its session history the calling realm's document — the page's — planned,
// which it plans no more: `["traverse", delta, by user]` of one making its document again (`Traversal`: the host's to judge anew
// from its delta, session_history.rs `Applying`), one moving a frame of it as `takeWindowNavigations` gives it —
// none of that kind before it is due (`frame_traversal_due`) — or null. Its traversable told whether one is still planned
// (session_history.rs `planned_for_host`).
fn take_traversal(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let due = frame_traversal_due(scope, cid);
    let own = &mut plan(scope).own;
    let item = if let Some(t) = own.frame_traversal.take_if(|_| due) {
        Some(frame_traversal_items(scope, t))
    } else {
        own.traversal.take().map(|t| {
            vec![v8::String::new(scope, "traverse").unwrap().into(), v8::Number::new(scope, t.delta as f64).into(), v8::Boolean::new(scope, t.by_user).into()]
        })
    };
    let waiting = plan(scope).traversal_waiting();
    crate::session_history::note_planned_of(&crate::dom::dom(scope).arena, cid, waiting);
    match item {
        Some(item) => rv.set(v8::Array::new_with_elements(scope, &item).into()),
        None => rv.set_null(),
    }
}
// Whether realm `cid`'s navigable is being traversed, which ignores a navigation of it — not one whose traversal the host has yet
// to take: its document is told of one begun meanwhile, and asked (`plan_traversal`).
pub(crate) fn traversal_begun(arena: &crate::dom::RealmArena, cid: i32) -> bool {
    crate::session_history::traversing_of(arena, cid) && !arena.realm_state(cid).is_some_and(|st| st.navigation_plan.traversal_planned())
}
// __dom.traversalEnds(takes) -> whether the traversal planned ends a navigation of the calling realm's document it is yet to be told
// or asked of (`plan_traversal`) — `takes`, which is let go of.
fn traversal_ends(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let plan = plan(scope);
    let ends = plan.traversal_planned() && (plan.submission.is_some() || plan.unasked);
    if ends && args.get(0).is_true() {
        (plan.submission, plan.unasked) = (None, false);
    }
    rv.set_bool(ends);
}
// Whether the traversal moving a frame top-level realm `top`'s document planned is due for the host: once the event loop's
// navigation turn has run since a task planned it, as the host's navigations of frames are, behind the tasks due before it
// (frame_navigation.rs `Plans::through`) — at once where the host applied it itself.
fn frame_traversal_due(scope: &mut v8::PinScope<'_, '_>, top: i32) -> bool {
    let at = realm(scope, top).navigation_plan.own.frame_traversal.as_ref().map(|t| t.planned);
    at.is_some_and(|at| crate::dom::dom(scope).arena.frame_navigations.due(at))
}
// A policy container as the host takes it: `[referrer policy, CSP list]`.
fn container_value<'s>(scope: &mut v8::PinScope<'s, '_>, (policy, csp): (String, Option<String>)) -> v8::Local<'s, v8::Value> {
    let items = [v8::String::new(scope, &policy).unwrap().into(), text_or_null(scope, csp)];
    v8::Array::new_with_elements(scope, &items).into()
}
// A text for the bindings, null for none.
fn text_or_null<'s>(scope: &mut v8::PinScope<'s, '_>, text: Option<String>) -> v8::Local<'s, v8::Value> {
    match text.and_then(|t| v8::String::new(scope, &t)) {
        Some(s) => s.into(),
        None => v8::null(scope).into(),
    }
}
// __dom.takeReload() -> whether the document had transient activation as the reload planned began, which it plans no
// more — undefined for none.
// The mark of the tasks queued on the document's event loop the reload its plan holds waits on, where some are still to
// run: those queued by the time the host first comes to take it, its mark taken then (`Reload::mark`) — none for none,
// or no reload.
fn reload_queued(arena: &mut crate::dom::RealmArena) -> Option<u64> {
    let now = arena.task_mark();
    let reload = arena.navigation_plan.own.reload.as_mut()?;
    let mark = *reload.mark.get_or_insert(now);
    arena.queued_by(mark)
}
// (…`[mark]` instead while tasks queued on its document's event loop before it are still to run: `reload_queued`, which
// the host runs first)
fn take_reload(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if let Some(queued) = reload_queued(realm(scope, cid)) {
        let mark = v8::Number::new(scope, queued as f64).into();
        return rv.set(v8::Array::new_with_elements(scope, &[mark]).into());
    }
    if let Some(reload) = plan(scope).own.reload.take() {
        if let Some(entry) = reload.entry {
            crate::session_history::return_to_reload(&crate::dom::dom(scope).arena, cid, entry);
        }
        // (…its document, whose parse it let go on, aborted now)
        crate::frame_navigation::abort_document(realm(scope, cid), cid);
        let _ = crate::location_navigation::finish_aborted(scope, cid);
        rv.set_bool(reload.activated);
    }
}
// What `planFormSubmission` made of a submission: nothing the event loop's navigation turn takes, one it does, none at all —
// a new window its document's sandbox refuses or the pop-up blocker does, or a navigable above its own it may not navigate
// (navigables.rs `origin_navigation_refused`; what the bindings say so of) — or a new window chosen, which the bindings
// have the host make before its navigation is planned (`planWindowSubmission`), or an action of a `javascript:` URL, which
// they navigate the navigable chosen to.
const FORM_PLANNED: u32 = 0;
const FORM_PLANNED_TURN: u32 = 1;
const FORM_POPUP_REFUSED: u32 = 2;
const FORM_POPUP_BLOCKED: u32 = 3;
const FORM_NEW_WINDOW: u32 = 4;
const FORM_FORBIDDEN: u32 = 5;
const FORM_JAVASCRIPT: u32 = 6;
// …and one of a frame's document in itself, past its parse, which holds its container's document's load no more once its task has
// run (`letContainerLoad`).
const FORM_PLANNED_OWN: u32 = 7;
// __dom.planFormSubmission(formNid, request, interactive) -> FORM_*: HTML "submit" from its action on, the calling realm's
// document's form's, its request as the bindings made it (form-fields.js `formSerialize`) — ended where the action is no
// URL (step 14), the navigable it chooses is being unloaded ("navigate"; a teardown handler's submit: `unloading`) or its
// document's form-action blocks it (csp.rs `form_blocked`) — planned
// by what it navigates (HTML "plan to navigate"): a frame's navigable its own (frame_navigation.rs `planFrameSubmission`), its
// target's frame or its own — whichever the realm's — and of a frame's document, the page's plan where it chooses the page
// (`FrameSubmission`), else the host's route (`RoutedSubmissions`); a top-level document's own plan where it chooses no frame,
// routed by the host as it is taken (a click's returns it to the driver: `takeSubmission`). A new window is made as the form
// is submitted, as a hyperlink's is as it is followed (navigables.rs `link_route`): HTML "submit" chooses the navigable
// before it plans to navigate it, so three submissions in one task open three windows (Chrome and Firefox, rvw `V11`).
fn plan_form_submission(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(FORM_PLANNED);
    let (Some(form), Ok(object)) = (crate::dom::nid_arg(scope, &args, 0), v8::Local::<v8::Object>::try_from(args.get(1))) else { return };
    let interactive = args.get(2).is_true();
    let cid = realm_id(scope);
    let target = crate::dom::member(scope, object, "target").map_or_else(Vec::new, |v| crate::dom::utf16_arg(scope, v));
    let rel = crate::dom::member(scope, object, "rel").map_or_else(String::new, |v| v.to_rust_string_lossy(scope));
    let action = crate::dom::member(scope, object, "action").map_or_else(String::new, |v| v.to_rust_string_lossy(scope));
    let arena = realm(scope, cid);
    if arena.auxiliary_refused(cid, &target) {
        return rv.set_uint32(FORM_POPUP_REFUSED);
    }
    if ada_url::Url::parse(&action, None).is_err() || arena.chosen_realm(cid, arena.choose_navigable(cid, &target)).is_some_and(|r| arena.unloading(r)) {
        return;
    }
    if crate::csp::form_blocked(scope, cid, object) {
        return;
    }
    let arena = realm(scope, cid);
    // (…a navigation of the navigable it chose, a hyperlink's, asked of first)
    if let Some(chosen) = arena.chosen_realm(cid, arena.choose_navigable(cid, &target)) {
        if crate::location_navigation::ask_of_planned(scope, chosen).is_none() || [chosen, cid].iter().any(|&r| !realm(scope, cid).navigables.fully_active(r)) {
            return;
        }
    }
    let arena = realm(scope, cid);
    // (…replacing the session history entry of a document not completely loaded yet, where the navigable it navigates is
    // its own: HTML "plan to navigate" of "submit" — the host applies it to that navigable alone)
    let replace = arena.realm_document(cid).is_some_and(|doc| !arena.document_states.lifecycle(doc).completely_loaded);
    let route = route(arena, cid, &target);
    if matches!(route, Route::Blocked) {
        return;
    }
    let arena = realm(scope, cid);
    if arena.chosen_realm(cid, arena.choose_navigable(cid, &target)).is_some_and(|r| arena.origin_navigation_refused(cid, r, &action, false)) {
        return rv.set_uint32(FORM_FORBIDDEN);
    }
    if arena.local_file_refused(cid, &action) {
        return;
    }
    let activated = realm(scope, cid).transiently_activated(cid);
    // (…a new window chosen now, as it is submitted — HTML "submit" applies the rules for choosing a navigable — none
    // where the pop-up blocker refuses it, and the activation it was chosen with consumed: navigables.rs
    // `popup_allowed`)
    let opens_window = matches!(route, Route::NewWindow(_));
    if opens_window && !realm(scope, cid).popup_allowed(cid, activated) {
        return rv.set_uint32(FORM_POPUP_BLOCKED);
    }
    note_activation(scope, object, activated);
    if opens_window {
        return rv.set_uint32(FORM_NEW_WINDOW);
    }
    // (…a `javascript:` URL's script run as any other's is, the navigation under way going on past it: Chrome 159 and Firefox
    // 162 — but in place of a submission planned before it, one to a `javascript:` URL too, HTML's and Firefox's answer)
    if action.starts_with("javascript:") {
        let arena = realm(scope, cid);
        let choice = arena.choose_navigable(cid, &target);
        if let crate::navigables::Choice::Frame(c) = choice {
            arena.frame_navigations.drop_submission_into(c);
        }
        if let Some(chosen) = arena.chosen_realm(cid, choice) {
            let arena = realm(scope, chosen);
            if let Some(c) = arena.live_container(chosen) {
                arena.frame_navigations.drop_submission_into(c);
            }
            arena.navigation_plan.submission = None;
            arena.navigation_plan.own.submission = None;
            crate::session_history::submit_javascript_of(arena, chosen);
        }
        return rv.set_uint32(FORM_JAVASCRIPT);
    }
    if let Some(key) = v8::String::new(scope, "replace") {
        let value = v8::Boolean::new(scope, replace);
        object.set(scope, key.into(), value.into());
    }
    let request = v8::Global::new(scope, args.get(1));
    let arena = &mut crate::dom::dom(scope).arena;
    let referrer = FormReferrer::submitted(arena, cid, &rel);
    let nested = arena.top_level_realm(cid) != cid;
    let frame = match route {
        Route::Frame(c) => Some(c),
        Route::SelfTarget if nested => match arena.live_container(cid) {
            Some(c) => Some(c),
            None => return,
        },
        _ => None,
    };
    if let Some(container) = frame {
        let own = crate::frame_navigation::plan_frame_submission(scope, cid, container, form, request, referrer, interactive, action.starts_with("mailto:"));
        return rv.set_uint32(if own { FORM_PLANNED_OWN } else { FORM_PLANNED_TURN });
    }
    // (…a window's of this isolate — its own form's too — on that window's plan, which a later navigation of it replaces)
    let window = match route {
        Route::Window(w) => Some(w),
        Route::SelfTarget if !nested && !arena.is_page(cid) => Some(cid),
        _ => None,
    };
    if let Some(w) = window {
        plan_top_level_submission(scope, w, cid, request, referrer);
        return rv.set_uint32(FORM_PLANNED_TURN);
    }
    // (…the page's own plan, what a click returns to the driver: `takeSubmission`)
    if arena.is_page(cid) {
        let top = realm(scope, cid);
        // (…to be told and asked of alone while a traversal of it is planned: `plan_traversal`)
        let (before, ongoing, _) = if top.navigation_plan.traversal_planned() { (None, 0, None) } else { begin_in_plan(top, cid) };
        top.navigation_plan.submission = Some(Submission { request, ongoing, asked: false, planned: next_planned(), before });
        // (…at the navigation turn, as a hyperlink's: `plan_navigation`)
        if before.is_some() || top.event_loop.stepping() {
            rv.set_uint32(FORM_PLANNED_TURN);
        }
        return;
    }
    match route {
        Route::Top => plan_top_level_submission(scope, 0, cid, request, referrer),
        route => {
            let entries = &mut crate::dom::dom(scope).arena.routed_submissions.entries;
            entries.retain(|e| e.form != form);
            entries.push(RoutedSubmission { planned: next_planned(), source: cid, held: false, form, request, route, referrer });
        }
    }
    rv.set_uint32(FORM_PLANNED_TURN);
}
// …into top-level realm `top`'s navigable, planned in its plan in place of what that planned.
// (…none while a traversal of it is planned, which its document is asked of alone: `plan_traversal`)
fn plan_top_level_submission(scope: &mut v8::PinScope<'_, '_>, top: i32, source: i32, request: v8::Global<v8::Value>, referrer: FormReferrer) {
    let arena = realm(scope, top);
    if arena.navigation_plan.traversal_planned() {
        if arena.is_page(top) {
            arena.navigation_plan.unasked = true;
        } else {
            arena.navigation_plan.ended = Some(FrameSubmission { realm: source, request, referrer });
        }
        return;
    }
    arena.navigation_plan.supersede();
    begin_navigation_of(arena, top, None);
    arena.navigation_plan.own.submission = Some(FrameSubmission { realm: source, request, referrer });
    arena.navigation_plan.own.planned = next_planned();
}
// __dom.planWindowSubmission(window, request): the calling realm's document's form's submission — its request as
// `planFormSubmission` was given it — into the new window the host made for it, a realm `window` of this isolate: planned
// in that window's plan, which the event loop's navigation turn takes, as one into a window a name found is.
fn plan_window_submission(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (true, Ok(object)) = (args.get(0).is_int32(), v8::Local::<v8::Object>::try_from(args.get(1))) else { return };
    let Some(window) = args.get(0).int32_value(scope) else { return };
    let rel = crate::dom::member(scope, object, "rel").map_or_else(String::new, |v| v.to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    let referrer = FormReferrer::submitted(&mut crate::dom::dom(scope).arena, cid, &rel);
    let request = v8::Global::new(scope, args.get(1));
    plan_top_level_submission(scope, window, cid, request, referrer);
}
// A submission as the host carries it out (HTML "submit" steps 20-23, "plan to navigate"), of realm `source`'s document,
// its target having chosen `route`, its action `action`: `[how, at, own, script, referrerSource, referrerPolicy,
// container]` — `how` what navigates: "page" the page's navigable (`at` 0); "window" a window's of this isolate (`at` the
// realm of its document: the form's own, or its target's); "frame" a frame's navigable (`at` the realm of the document it
// has now: the form's own, or its target's), or "unbuilt" one with none made yet (`at` the realm of its container's
// document, `container` the container, which the bindings make it one: location.js `builtRoute`) — "none" where the
// container is gone; "new_window" one made for it (`at` the name it opens under, '' for `_blank`: Browser#
// `open_form_window`); "blocked" none, its sandbox letting it navigate none. `own` whether it navigates the form
// document's own navigable — whose session history entry a submission of a document not completely loaded replaces
// (`planFormSubmission`) — `script` whether its action is a `javascript:` URL, whose script the document it navigates
// runs, no request made of it (HTML "navigate to a javascript: URL"), and its Referer the form document's, under its
// policy or `noreferrer`'s (`FormReferrer`).
fn route_items<'s>(scope: &mut v8::PinScope<'s, '_>, source: i32, route: Route, action: &str, referrer: &(String, String)) -> [v8::Local<'s, v8::Value>; 7] {
    let arena = &crate::dom::dom(scope).arena;
    let own = match route {
        Route::SelfTarget => true,
        Route::Top => arena.is_page(source),
        Route::Window(window) => window == source,
        Route::Frame(c) => arena.frame_realm(c) == Some(source),
        Route::NewWindow(_) | Route::Blocked => false,
    };
    let (how, realm, container) = match route {
        Route::SelfTarget if arena.is_page(source) => ("page", Some(0), None),
        Route::SelfTarget if arena.top_level_realm(source) == source => ("window", Some(source), None),
        Route::SelfTarget => ("frame", Some(source), None),
        Route::Top => ("page", Some(0), None),
        Route::Frame(c) => match (arena.frame_realm(c), arena.get(c).map(|n| n.realm)) {
            (Some(r), _) => ("frame", Some(r), None),
            (None, Some(parent)) => ("unbuilt", Some(parent), Some(c)),
            // (…a container gone with its document: nothing to navigate)
            (None, None) => ("none", None, None),
        },
        Route::Window(window) => ("window", Some(window), None),
        Route::NewWindow(_) => ("new_window", None, None),
        Route::Blocked => ("blocked", None, None),
    };
    let at: v8::Local<v8::Value> = match (realm, &route) {
        (Some(r), _) => v8::Integer::new(scope, r).into(),
        (None, Route::NewWindow(name)) => crate::dom::utf16_value(scope, name),
        _ => v8::null(scope).into(),
    };
    let container = match (container, realm) {
        (Some(c), Some(parent)) => crate::dom::nodes_value(scope, parent, &[c]),
        _ => v8::null(scope).into(),
    };
    let script = ada_url::Url::parse(action, None).is_ok_and(|url| url.protocol() == "javascript:");
    [
        v8::String::new(scope, how).unwrap().into(),
        at,
        v8::Boolean::new(scope, own).into(),
        v8::Boolean::new(scope, script).into(),
        v8::String::new(scope, &referrer.0).unwrap().into(),
        v8::String::new(scope, &referrer.1).unwrap().into(),
        container,
    ]
}
// …of a submission whose request is `request` (form-fields.js `formSerialize`): its action that request's.
fn request_route<'s>(scope: &mut v8::PinScope<'s, '_>, source: i32, request: &v8::Global<v8::Value>, route: Route, referrer: &(String, String)) -> [v8::Local<'s, v8::Value>; 7] {
    let request = v8::Local::new(scope, request);
    let action = v8::Local::<v8::Object>::try_from(request)
        .ok()
        .and_then(|object| crate::dom::member(scope, object, "action"))
        .map_or_else(String::new, |v| v.to_rust_string_lossy(scope));
    route_items(scope, source, route, &action, referrer)
}
// __dom.submissionRoute(realm, target, rel, action) -> `route_items` of a form's submission of realm `realm`'s document with
// target `target`, link types `rel` and action `action` — what the host asks of a submission it makes for the user (the
// page's or an entered frame's form submitted).
fn submission_route(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let target = crate::dom::utf16_arg(scope, args.get(1));
    let rel = args.get(2).to_rust_string_lossy(scope);
    let action = args.get(3).to_rust_string_lossy(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    let referrer = FormReferrer::submitted(arena, realm, &rel).referrer;
    let route = route(arena, realm, &target);
    let items = route_items(scope, realm, route, &action, &referrer);
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.takeRoutedSubmission(framed) -> the first of the submissions that navigate as the host routes them, in the order they
// were made, which none plans any more — a frame's a form plans (frame_navigation.rs `HostNavigation::Submit`), and those
// `RoutedSubmissions` holds: `[realm, request, …route_items]`. None of a document no longer fully active, its form's task
// gone with it (HTML "plan to navigate"); null where none is left. One at a time: the one before may have given the frame
// chosen a new document. (…`framed` one into a frame alone)
fn take_routed_submission(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let framed_alone = args.get(0).is_true();
    loop {
        let arena = &mut crate::dom::dom(scope).arena;
        let routed = arena.routed_submissions.first_planned().filter(|&at| !framed_alone && arena.frame_navigations.due(at));
        let framed = arena.frame_navigations.first_submission().filter(|&at| arena.frame_navigations.due(at));
        if let Some(at) = framed.filter(|&at| routed.is_none_or(|r| at < r)) {
            let Some((container, request, source, referrer, held)) = arena.frame_navigations.take_submission(at) else { continue };
            if !held && !arena.navigables.fully_active(source) {
                continue;
            }
            crate::frame_navigation::FrameNavigations::begin_submission(arena, container, source);
            let referrer = referrer.taken(arena, source);
            return rv.set(routed_item(scope, source, &request, Route::Frame(container), referrer, true));
        }
        let Some(at) = routed else { return };
        let entries = &mut arena.routed_submissions.entries;
        let Some(first) = entries.iter().position(|e| e.planned == at) else { return };
        let e = entries.remove(first);
        if !e.held && !arena.navigables.fully_active(e.source) {
            continue;
        }
        let referrer = e.referrer.taken(arena, e.source);
        return rv.set(routed_item(scope, e.source, &e.request, e.route, referrer, true));
    }
}
// `[realm, request, …route_items]` of a submission of realm `source`'s document — but its container, where `container` is
// false: one whose route chooses no frame.
fn routed_item<'s>(scope: &mut v8::PinScope<'s, '_>, source: i32, request: &v8::Global<v8::Value>, route: Route, referrer: (String, String), container: bool) -> v8::Local<'s, v8::Value> {
    let item = routed_items(scope, source, request, route, &referrer, container);
    v8::Array::new_with_elements(scope, &item).into()
}
fn routed_items<'s>(scope: &mut v8::PinScope<'s, '_>, source: i32, request: &v8::Global<v8::Value>, route: Route, referrer: &(String, String), container: bool) -> Vec<v8::Local<'s, v8::Value>> {
    let route = request_route(scope, source, request, route, referrer);
    let route = if container { &route[..] } else { &route[..6] };
    [[v8::Integer::new(scope, source).into(), v8::Local::new(scope, request)].as_slice(), route].concat()
}
// __dom.takeFrameSubmission() -> `[realm, request, …route_items]` of that submission, which it plans no more — the page's
// navigable its route, its container none — or null.
fn take_frame_submission(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(s) = plan(scope).own.submission.take() else { return };
    let referrer = s.referrer.taken(&mut crate::dom::dom(scope).arena, s.realm);
    rv.set(routed_item(scope, s.realm, &s.request, Route::Top, referrer, false));
}
// __dom.stopOwnLoading(byStop) -> whether a top-level document had a navigation of it planned, let go now: HTML "stop loading"
// its navigable where its unload counter is 0 (a frame's are its container's: frame_navigation.rs `stop_frame`) — its
// location's, a link's, its reload (Chrome and Firefox, `document.open()` and `stop()` alike), and `stop()` (`byStop`) a form's
// still planned too, as they do; not a traversal's.
fn stop_own_loading(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let by_stop = args.get(0).is_true();
    let cid = realm_id(scope);
    let top = realm(scope, cid);
    if top.unloading(cid) {
        return rv.set_bool(false);
    }
    begin_navigation_of(top, cid, None);
    let plan = plan(scope);
    let mut stopped = plan.own.location.take().is_some();
    stopped |= plan.navigation.take().is_some();
    stopped |= plan.own.reload.take().is_some();
    if by_stop {
        stopped |= plan.submission.take().is_some();
        stopped |= plan.own.submission.take().is_some();
    }
    rv.set_bool(stopped);
}
// The submissions frame realm `realm`'s document made let go, whatever they navigate: `stop()` of its navigable. Whether it
// had one.
pub(crate) fn drop_routed(arena: &mut crate::dom::RealmArena, realm: i32) -> bool {
    let routed = &mut arena.routed_submissions.entries;
    let count = routed.len();
    routed.retain(|e| e.source != realm);
    let dropped = routed.len() != count;
    arena.frame_navigations.drop_submissions_of(realm) || dropped
}
// What `ownPlanned` answers, a bit each: a location navigation, a reload, a frame's submission planned; the host's
// navigation of a frame planned (frame_navigation.rs `HostNavigation`), a frame's submission it routes
// (`RoutedSubmissions`); the location navigation a `javascript:` URL's document; a traversal of its session history
// planned (`takeTraversal`).
pub(crate) const OWN_LOCATION: u32 = 1 << 0;
pub(crate) const OWN_RELOAD: u32 = 1 << 1;
pub(crate) const OWN_SUBMISSION: u32 = 1 << 2;
pub(crate) const OWN_FRAME_NAVIGATION: u32 = 1 << 3;
pub(crate) const OWN_ROUTED_SUBMISSION: u32 = 1 << 4;
pub(crate) const OWN_JAVASCRIPT_DOCUMENT: u32 = 1 << 5;
pub(crate) const OWN_TRAVERSAL: u32 = 1 << 6;
// …the host's for a frame's navigable, the two of them.
pub(crate) const OWN_FRAMES_PLANNED: u32 = OWN_FRAME_NAVIGATION | OWN_ROUTED_SUBMISSION;
// __dom.ownPlanned() -> which of the `OWN_*` is planned, 0 for none.
fn own_planned(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &crate::dom::dom(scope).arena;
    let routed = arena.routed_submissions.first_planned().is_some_and(|at| arena.frame_navigations.due(at));
    let bit = |set: bool, bit: u32| if set { bit } else { 0 };
    let frames = bit(arena.frame_navigations.hosted(), OWN_FRAME_NAVIGATION) | bit(routed, OWN_ROUTED_SUBMISSION);
    let plan = plan(scope);
    let own = &plan.own;
    let document = own.location.as_ref().is_some_and(|l| l.document.is_some());
    let bits = bit(own.location.is_some(), OWN_LOCATION)
        | bit(own.reload.is_some(), OWN_RELOAD)
        | bit(own.submission.is_some(), OWN_SUBMISSION)
        | bit(document, OWN_JAVASCRIPT_DOCUMENT)
        | bit(plan.traversal_waiting(), OWN_TRAVERSAL);
    rv.set_uint32(bits | frames);
}
// What the host takes of what the documents of this isolate planned, kind by kind — each a take of the host's, by name
// (`Native.plan_take_kinds`, browser.rb `PLAN_TAKES`): the page's location navigation, its reload, a frame's form
// submitted to it, its own form's submission, its hyperlink's navigation, a download, the frames'
// navigations, their reloads, the forms' submissions the host routes, the windows' own.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum TakeKind {
    Location,
    Reload,
    FrameToPage,
    Submission,
    Navigation,
    Download,
    FrameNavigation,
    FrameReload,
    FrameSubmission,
    Window,
}
pub(crate) const TAKE_KIND_NAMES: [&str; 10] = [
    "location",
    "reload",
    "frame_to_page",
    "submission",
    "navigation",
    "download",
    "frame_navigation",
    "frame_reload",
    "frame_submission",
    "window",
];
// Native.plan_take_kinds -> `TAKE_KIND_NAMES`, by `TakeKind`.
pub(crate) fn plan_take_kinds() -> Vec<&'static str> {
    TAKE_KIND_NAMES.to_vec()
}
// The order the next plan of a window `window.open` made in this isolate was made in — a traversal waiting, a document
// queued, before any — none for none.
fn window_planned_at(scope: &mut v8::PinScope<'_, '_>, w: i32) -> Option<u64> {
    let queued = crate::dom::dom(scope).arena.window_history(w).is_some_and(|(h, _)| h.queued_documents());
    let plan = &realm(scope, w).navigation_plan;
    if queued || plan.traversal_waiting() {
        Some(0)
    } else if plan.own.location.is_some() || plan.own.reload.is_some() || plan.own.submission.is_some() {
        Some(plan.own.planned)
    } else {
        None
    }
}
// …the window whose next plan was made first.
fn first_planned_window(scope: &mut v8::PinScope<'_, '_>) -> Option<i32> {
    let windows = crate::dom::dom(scope).arena.stepped_windows();
    windows.into_iter().filter_map(|w| window_planned_at(scope, w).map(|at| (at, w))).min().map(|(_, w)| w)
}
// __dom.plannedNext(mask) -> the kind (`TakeKind`, of those `mask` names by bit) of the plan made first of all a document
// of this isolate planned — the calling realm's, the page's — or -1 for none: the one queue they are, taken in the order
// it was planned in, each a take of one plan, the host asking again after it. HTML: a `location`, a hyperlink, a reload
// begin their navigation as they are planned, its fetch under way at once; a form's "plan to navigate" is a task queued
// after them, which runs ahead of their responses — the documents that made them still there for it (frame_navigation.rs
// `hold_planned_of`) — and supersedes, as it is planned, the one of its navigable (`plan_frame_submission`: Chrome, one
// load). A frame's plan is there once the event loop's navigation turn has made it due.
// (…`through` the last plan a pass takes, 0 any: one made by what the pass took — a document that navigates itself as it
// loads — is the next pass's, at the next turn or drain, as a browser's next task: `plannedThrough`)
fn planned_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use TakeKind as K;
    let mask = args.get(0).uint32_value(scope).unwrap_or(0);
    let through = args.get(1).number_value(scope).filter(|t| *t > 0.0).map_or(u64::MAX, |t| t as u64);
    let mut best: Option<(u64, TakeKind)> = None;
    let mut consider = |kind: TakeKind, at: Option<u64>| {
        if let Some(at) = at.filter(|&at| mask & (1 << kind as u8) != 0 && at <= through) {
            if best.is_none_or(|(b, _)| at < b) {
                best = Some((at, kind));
            }
        }
    };
    let arena = &crate::dom::dom(scope).arena;
    let frames = &arena.frame_navigations;
    consider(K::FrameNavigation, frames.first_hosted(false));
    consider(K::FrameReload, frames.first_hosted(true));
    let routed = arena.routed_submissions.first_planned().filter(|&at| frames.due(at));
    let framed = frames.first_submission().filter(|&at| frames.due(at));
    consider(K::FrameSubmission, routed.into_iter().chain(framed).min());
    let windows = arena.stepped_windows();
    // (…a window's behind a frame's planned before it that the navigation turn has yet to make due: the one queue's
    // order, `/f /w /g` for a frame's, a window's and a frame's `location` set in one task — where a turn that ran at this
    // instant already paces the next, a drain before it took the window's alone)
    let awaited = frames.first_awaited();
    let window_at = windows.into_iter().filter_map(|w| window_planned_at(scope, w)).min().filter(|&at| awaited.is_none_or(|frame| at < frame));
    consider(K::Window, window_at);
    // (…a download ahead of them all: it is under way as it is planned, and no navigation planned with it ends it — nor may
    // one take the document that asked for it from under it)
    consider(K::Download, first_download_of(scope).map(|_| 0));
    let plan = plan(scope);
    let own = &plan.own;
    consider(K::Location, own.location.as_ref().map(|_| own.planned));
    consider(K::Reload, own.reload.as_ref().map(|_| own.planned));
    consider(K::FrameToPage, own.submission.as_ref().map(|_| own.planned));
    consider(K::Submission, plan.submission.as_ref().filter(|_| !plan.traversal_planned()).map(|s| s.planned));
    consider(K::Navigation, plan.navigation.as_ref().map(|n| n.planned));
    rv.set_int32(best.map_or(-1, |b| i32::from(b.1 as u8)));
}
// __dom.frameNavigationLeft() -> the kind (`TakeKind`) of the navigation of a frame planned first of those the host is yet to
// take, -1 for none: all of them due now, the page going on to its next document (browser.rb `request_frames_left`).
// (…of its own frames: a pop-up's, which stay, are set aside until none of the page's is left)
fn frame_navigation_left(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use TakeKind as K;
    let cid = realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    crate::frame_navigation::FrameNavigations::set_aside_beyond(arena, cid);
    let frames = &mut arena.frame_navigations;
    let planned = [(frames.first_hosted(false), K::FrameNavigation), (frames.first_hosted(true), K::FrameReload), (frames.first_submission(), K::FrameSubmission)];
    let first = planned.into_iter().filter_map(|(at, kind)| at.map(|at| (at, kind))).min_by_key(|&(at, _)| at);
    if first.is_none() {
        frames.put_back();
    }
    rv.set_int32(first.map_or(-1, |(_, kind)| i32::from(kind as u8)));
}
// __dom.plannedThrough() -> the order of the last plan made so far (`next_planned`): what a pass of the host's takes
// takes up to (`plannedNext`).
fn planned_through(_scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(planned_so_far() as f64);
}
// __dom.navigationAwaited() -> whether the calling realm's document has planned what will navigate it once the host takes it, which
// no ongoing navigation of its records yet: a reload (HTML "apply the reload history step" sets it to "traversal"), a form's
// submission or a hyperlink's of its own navigable. What a fetch under way is ended by as well as by its number
// (navigate.rs `awaited`). (…asked as its request is made: what the host took is a fetch from then on)
fn navigation_awaited(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let plan = plan(scope);
    plan.taken = None;
    rv.set_bool(plan.own.reload.is_some() || plan.own.submission.is_some() || plan.submission.is_some() || plan.navigation.is_some());
}
// __dom.flushedLocation() -> whether the tasks of the flush just over planned a location navigation of the calling realm's
// document (`flushEnd`): what goes on after a `javascript:` URL's document, in its place here (browser.rb
// `commit_javascript_document`).
fn flushed_location(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(plan(scope).flushed.as_ref().is_some_and(|own| own.location.as_ref().is_some_and(|l| l.document.is_none())));
}
// __dom.flushedReload() -> …or a reload of it: what ends the navigation under way they were run before (navigate.rs).
fn flushed_reload(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(plan(scope).flushed.as_ref().is_some_and(|own| own.reload.is_some()));
}
// __dom.flushBegin(): the tasks due before a navigation of the page about to run — what it planned kept apart, so they
// plan anew, and what each window `window.open` made in this isolate planned, and the host of its frames (they run on
// the page's event loop).
// __dom.flushEnd(): …they ran — what they planned kept as flushed, what was planned before back.
// __dom.flushRestore(drop) -> [whether any was, realms]: the navigation committed no document — what the flushed tasks
// planned put back where nothing was planned since — or (`drop`) what they planned let go, `realms` those of the
// top-level documents whose traversal it let go so: the traversals queued behind it, which waited for it, have a task
// no more, the bindings' to queue them one (history.js `requeueTraversals`). (One that commits a document drops
// the page's with the rest of its plan: the page load's reset.)
fn traversables(scope: &mut v8::PinScope<'_, '_>) -> Vec<i32> {
    let cid = realm_id(scope);
    std::iter::once(cid).chain(crate::dom::dom(scope).arena.stepped_windows()).collect()
}
fn flush_begin(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    for r in traversables(scope) {
        let plan = &mut realm(scope, r).navigation_plan;
        plan.saved = Some(std::mem::take(&mut plan.own));
    }
    let arena = &mut crate::dom::dom(scope).arena;
    arena.frame_navigations.flush_begin();
    arena.routed_submissions.saved = Some(std::mem::take(&mut arena.routed_submissions.entries));
}
fn flush_end(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    for r in traversables(scope) {
        let plan = &mut realm(scope, r).navigation_plan;
        let saved = plan.saved.take().unwrap_or_default();
        plan.flushed = Some(std::mem::replace(&mut plan.own, saved));
    }
    let arena = &mut crate::dom::dom(scope).arena;
    arena.frame_navigations.flush_end();
    let routed = &mut arena.routed_submissions;
    routed.flushed = Some(std::mem::replace(&mut routed.entries, routed.saved.take().unwrap_or_default()));
}
fn flush_restore(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let drop = args.get(0).is_true();
    let mut restored = false;
    let mut orphaned = Vec::new();
    for r in traversables(scope) {
        let plan = &mut realm(scope, r).navigation_plan;
        let Some(flushed) = plan.flushed.take() else { continue };
        if drop {
            if flushed.traversal.is_some() || flushed.frame_traversal.is_some() {
                crate::session_history::end_traversal_of(&crate::dom::dom(scope).arena, r);
                orphaned.push(r);
            }
            continue;
        }
        let navs: Vec<u32> = match (&flushed.traversal, &flushed.frame_traversal) {
            (Some(_), _) => vec![0],
            (_, Some(f)) => f.changes.iter().filter(|c| !c.2).map(|c| c.0).collect(),
            _ => Vec::new(),
        };
        restored |= plan.own.restore(flushed);
        // (…a traversal put back the host's to take again, its navigables traversing again)
        if !navs.is_empty() && plan.traversal_waiting() {
            crate::session_history::replan_of(&crate::dom::dom(scope).arena, r, navs.into_iter());
        }
    }
    let arena = &mut crate::dom::dom(scope).arena;
    restored |= arena.frame_navigations.flush_restore(drop);
    // (…a frame's routed submission put back where its form routes none since)
    if let Some(flushed) = arena.routed_submissions.flushed.take().filter(|_| !drop) {
        let routed = &mut arena.routed_submissions;
        for e in flushed {
            if !routed.entries.iter().any(|c| c.form == e.form) {
                routed.entries.push(e);
                restored = true;
            }
        }
    }
    let items = [v8::Boolean::new(scope, restored).into(), crate::navigables::realm_array(scope, &orphaned)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
