// Navigables (HTML §7.3): each frame container's child navigable — the realm its active document is in, and its target
// name — each top-level one's target name, and each realm's document; and the navigable a target name chooses ("the
// rules for choosing a navigable"). A child navigable is its CONTAINER's: its target name is made from the container's
// `name` when the navigable is first given a document, and stays the navigable's whatever its documents and the
// attribute do after (Chrome: a name set by `window.name` outlives the frame's navigation; a changed `name` attribute
// changes no window's name); it goes with the container leaving its document (`discard`). The container's node document
// is the realm the container node is in — the one it was adopted into. The realms themselves are the host's, which
// tells this side which realm a container's navigable is in (`setFrameRealm`).

use std::collections::HashMap;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::{nid_arg, realm_id, record, utf16_arg, NodeId, RealmArena};

// How deep frames nest: an implementation limit, this driver's own. HTML's iframe chapter has none, its guard against a
// page framing itself being by ancestor URL (`src_leads_nowhere`), and browsers differ (Firefox 159 makes a frame no window nor
// document past depth 9, its `load` never fired, Chrome 157 went on to all 40 asked of it: measured 2026-11-07). A pathologically
// nested page of ever new URLs would build realms without bound and stall the settle loop, so past it a frame is Firefox's.
pub(crate) const MAX_FRAME_DEPTH: u32 = 16;
// How deep a walk of the navigable tree goes at most: past any nesting a page can build, so a corrupt chain ends rather
// than spins.
pub(crate) const MAX_NESTING: usize = 64;

struct Child {
    // The realm the navigable's active document is in — none while it has none yet (an `about:blank` frame no script
    // has looked into) or is between two of them.
    realm: Option<i32>,
    // …and the realm its most recent one was in, kept between two of them: the window its WindowProxy was over until
    // its next document's is made (`set_frame_realm`), or that a proxy is to be dropped with when it is destroyed
    // before then (`discard_navigable`).
    last: Option<i32>,
    name: Vec<u16>,
    // Which navigable it is, of those the isolate made: a container removed and inserted again has a new one (HTML
    // "destroy a child navigable", then its insertion steps' "create a new child navigable"), whose session history and
    // initial about:blank are its own.
    id: u32,
    // The site of its last document whose window a user activated, while its documents are of it: Chrome holds a document
    // activated by what the ones of its site before it were (`RealmArena::ever_activated`).
    activated_site: Option<String>,
}

#[derive(Default)]
pub(crate) struct Navigables {
    children: FxHashMap<NodeId, Child>,
    made: u32,
    // The number of a container's navigable given before it has a document (`reserve_navigable`).
    reserved: FxHashMap<NodeId, u32>,
    // Each nested realm's container — kept once the container's navigable is gone (its container left its document): a
    // window whose browsing context is discarded is no top-level one, its name '' and not to be set.
    containers: FxHashMap<i32, NodeId>,
    // …and, a frame's document navigated away from, the container of the navigable it was of: what a WindowProxy of its
    // window answers for from then on (`realm_now`) — let go of with the container.
    succeeded: FxHashMap<i32, NodeId>,
    // Each nested realm's top-level realm, as it was when the realm became its container's navigable's: its document's
    // environment's top-level origin is that one's, whatever becomes of its container after (HTML "top-level origin").
    tops: FxHashMap<i32, i32>,
    // …and the realm its container's document was in then: its parent's, whatever is made of the container or of the
    // navigable after — a navigation the frame begins unlinks it while its document still unloads.
    parents: FxHashMap<i32, i32>,
    // …the navigable it was the active document of (`Child::id`), kept likewise — its session history the one its
    // navigations record in — and those whose document was the first their navigable had (its initial about:blank, where
    // it is about:blank: HTML "navigate" replaces the entry of one).
    navigable_ids: FxHashMap<i32, u32>,
    firsts: FxHashSet<i32>,
    // The focus (HTML "focused area of the top-level traversable"), as a document holds its part: the child navigable
    // whose container its focused area is, for each realm's document where it is one (`Child::id`) — a frame that
    // navigates holding it on in its next document — and the top-level traversable with system focus, by its window
    // key: the page's until a window of its takes it, its opener's when that one is discarded (`discard_window`), the
    // page's where that is gone too.
    focused_child: FxHashMap<i32, u32>,
    system_focus: i32,
    // …which it has lost to the user agent's own controls: sequential navigation went past the top document's last
    // focusable area (HTML §6.6.5: "the user agent should transfer focus to its own controls"), its focus chain empty
    // until a focusing steps' take it back.
    system_focus_lost: bool,
    // The realm of the script the isolate runs now, which its callbacks are called in: HTML's entry realm — the realm of
    // the most recently entered realm execution context ("prepare to run script"): a script the host evaluates in a
    // realm's document, an event listener another realm's dispatch calls (events.js `invokeEntries`) — none between them.
    entry: Option<i32>,
    // The page's session history (`history`: its number in session_history.rs `HISTORIES`, the host's to say, 0 none).
    pub(crate) history: u64,
    documents: FxHashMap<i32, NodeId>,
    // The windows `window.open` made in this isolate (auxiliary browsing contexts, top-level ones), which the page's
    // event loop — realm 0's — steps with its own, as it does its frames', in the order they were made; none discarded.
    windows: Vec<i32>,
    // Each such window by its KEY — the realm of its first document, which a document it navigates to replaces (a new
    // realm) while the window stays the one window: what a reference to it held across the navigation still asks about
    // — and its realm now.
    window_keys: FxHashMap<i32, i32>,
    window_realms: FxHashMap<i32, i32>,
    // …the browsing context whose document made each: its "one permitted sandboxed navigator", which may navigate it
    // though its sandboxing lets it navigate no other top-level traversable — and its `opener` — a window's by its key,
    // which outlives the documents it navigates to, a frame's or the page's by its realm (`opener_now`).
    openers: FxHashMap<i32, i32>,
    // …and, a frame's document having made it, that frame's navigable, which outlives the realm of the document it had
    // then (`opener_now`).
    frame_openers: FxHashMap<i32, u32>,
    // …and the opener a `window.open` gave a child navigable it chose (`set_opener`), by that navigable: the opener as
    // `openers` has one, and its navigable where it is a frame's.
    child_openers: FxHashMap<u32, (i32, Option<u32>)>,
    // …which a script may close, as no other top-level traversable (HTML "script-closable": one a script created), and
    // those it has: their proxies reporting them closed at once, stepped until the task the close queued discards them
    // (`discard_window`), their realms lingering inert after.
    opened: FxHashSet<i32>,
    closed: FxHashSet<i32>,
    // …and the session history of each, its own top-level traversable's (session_history.rs), made as it is first
    // stepped and gone as it is discarded: what its `history` traverses and its `length` counts.
    window_histories: FxHashMap<i32, crate::session_history::SessionHistory>,
    // The windows whose page disowned their opener (`opener = null`): theirs is null from then on (HTML "disown its
    // opener").
    disowned: FxHashSet<i32>,
    // The realms whose contexts are disposed — or being disposed: neutered (`neuterRealm`) on the way — and not yet
    // dropped: a child navigable whose container is in the document of one, or whose active document is one's, is
    // stepped and counted no more — though it keeps its realm, so a `contentWindow` read of a frame in a discarded
    // document stays null. How many there are the bindings read with no call (`discardedRealms`): none is the common
    // page's, whose `defaultView` reads ask nothing more.
    discarded: FxHashSet<i32>,
    discarded_count: crate::dom::SharedWord,
    // How many realms' contexts were retired (dom.rs `retire_context`) since this realm was the only one: read with no
    // call by every realm's bindings (`__dom.retiredRealms`) before a callback is asked whether its realm is one of them —
    // none, the common page's, keeps a listener's call a load of a word.
    pub(crate) retired: crate::dom::SharedWord,
    // The realms whose documents are being unloaded now — their beforeunload / pagehide / unload firing (HTML's
    // "unload counter" above 0): a navigation of their navigable is ignored meanwhile ("navigate" step 13), so a
    // teardown handler re-navigating its own frame neither tears it down again nor wins over the navigation unloading it.
    pub(crate) unloading: FxHashSet<i32>,
    // …and those whose documents are being asked whether they may be unloaded — their beforeunload firing, the unload
    // counter raised as well ("check if unloading is canceled"), a navigation ignored as above — but not unloaded yet:
    // a frame of one re-navigated from it is asked itself, where a frame of one being unloaded was asked with it. Each
    // whether it is asked as a traversal applies its step (`session_history_takes`).
    pub(crate) prompting: FxHashMap<i32, bool>,
    // …and the walks over a document's tree that raise them (unload_walks.rs).
    pub(crate) walks: crate::unload_walks::Walks,
    // How many realms some realm's event loop steps with its own — child navigables with a realm their active document
    // is in, and those windows — read with no call by every realm's bindings (`__dom.childFrames`): none, the common
    // page's, keeps the event loop's step of its child realms and a dispatch's multi-realm path a load of a word.
    pub(crate) linked: crate::dom::SharedWord,
    // …and those realms, the page's first: the event loop's (`agent_realms_unordered`), kept as they change, which every
    // pick of its next task reads.
    loop_realms: Vec<i32>,
    // The child navigables between two documents — the realm of the last one each had, the window a WindowProxy of it is
    // over still, and its container: one whose next document no build is coming for (a frame built when it is next
    // touched) is made as a WindowProxy of it is used, as its container's `contentWindow` read makes it. How many, the
    // bindings read with no call (`parkedNavigables`): none, the common page's, keeps a proxy's trap a load of a word.
    parked: FxHashMap<i32, NodeId>,
    parked_count: crate::dom::SharedWord,
    // …and the last realms of those destroyed so, no document after it made: a WindowProxy over one reads its browsing
    // context discarded (`lost_navigable`), as a removed frame's does — those not yet dropped from every realm's
    // WindowProxies (`take_lost`) as well.
    lost: FxHashSet<i32>,
    newly_lost: Vec<i32>,
}

impl Navigables {
    // A navigable's number, never given before.
    fn mint(&mut self) -> u32 {
        self.made += 1;
        self.made
    }
    // Whether realm `cid` is a frame's whose NAVIGABLE is gone — its container left its document, the context discarded
    // (`discarded`), its container kept — not one a navigation of the frame replaced, whose navigable (and the
    // WindowProxy a page holds of it) goes on in another realm. (One a navigation replaces reads so between its neutering
    // and its successor's linking, where nothing of its own runs but its backup custom element reactions.)
    pub(crate) fn lost_navigable(&self, cid: i32) -> bool {
        (self.discarded.contains(&cid) && self.containers.contains_key(&cid)) || self.lost.contains(&cid)
    }
    // …and whether its document is fully active (HTML): its context not disposed — by its frame's removal, or a
    // navigation that replaced it.
    pub(crate) fn fully_active(&self, cid: i32) -> bool {
        !self.discarded.contains(&cid)
    }
}

impl RealmArena {
    // The realm `child`'s navigable has its active document in, where some realm's event loop steps it: the child's
    // container in a live realm's document, its own realm live.
    fn stepped_realm(&self, container: NodeId, child: &Child) -> Option<i32> {
        let nav = &self.navigables;
        let parent = self.get(container).map(|n| n.realm)?;
        child.realm.filter(|r| !nav.discarded.contains(r) && !nav.discarded.contains(&parent))
    }
    // …and how many realms are discarded, for the bindings (`discarded_count`).
    fn note_discarded(&mut self) {
        let n = self.navigables.discarded.len() + self.navigables.lost.len();
        self.navigables.discarded_count.set(u32::try_from(n).unwrap_or(u32::MAX));
    }
    fn note_linked(&mut self) {
        let frames: Vec<i32> = self.navigables.children.iter().filter_map(|(&c, child)| self.stepped_realm(c, child)).collect();
        let linked = frames.len() + self.navigables.windows.len();
        self.navigables.linked.set(u32::try_from(linked).unwrap_or(u32::MAX));
        let mut realms = vec![0];
        realms.extend(&self.navigables.windows);
        realms.extend(frames);
        self.navigables.loop_realms = realms;
        self.event_loop.changed();
        // (…and the navigables between two documents, their containers in a live document)
        let nav = &self.navigables;
        let parked: FxHashMap<i32, NodeId> = nav
            .children
            .iter()
            .filter(|&(&c, child)| child.realm.is_none() && self.get(c).is_some_and(|n| !nav.discarded.contains(&n.realm)))
            .filter_map(|(&c, child)| child.last.map(|last| (last, c)))
            .collect();
        // (…one no longer so whose navigable is gone with no document after the last — its container left its document,
        // or that document is discarded — lost, not one that went on to its next document or gave up making it, nor one
        // whose last realm is dropped already: no window of its is left to ask)
        let gone: Vec<i32> = nav
            .parked
            .iter()
            .filter(|&(last, &c)| {
                !parked.contains_key(last)
                    && nav.discarded.contains(last)
                    && !(nav.children.contains_key(&c) && self.get(c).is_some_and(|n| !nav.discarded.contains(&n.realm)))
            })
            .map(|(&last, _)| last)
            .collect();
        self.navigables.parked_count.set(u32::try_from(parked.len()).unwrap_or(u32::MAX));
        self.navigables.parked = parked;
        if !gone.is_empty() {
            self.navigables.lost.extend(&gone);
            self.navigables.newly_lost.extend(gone);
            self.note_discarded();
        }
    }
    // The realms lost so since last asked (`lost`), whose WindowProxies the asker drops from every realm.
    pub(crate) fn take_lost(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.navigables.newly_lost)
    }
    // …and the navigable between two documents whose last one was realm `realm`'s given up on: its next document made
    // nowhere (its build fell back, or failed), it is no longer made as a WindowProxy of it is used.
    pub(crate) fn unpark(&mut self, realm: i32) {
        let Some(container) = self.navigables.parked.get(&realm).copied() else { return };
        if let Some(child) = self.navigables.children.get_mut(&container) {
            child.last = None;
        }
        self.note_linked();
    }
    // The container of the navigable between two documents whose last one was realm `realm`'s (`parked`).
    pub(crate) fn parked_navigable(&self, realm: i32) -> Option<NodeId> {
        self.navigables.parked.get(&realm).copied()
    }
}

// What a target name finds (HTML "the rules for choosing a navigable"): no navigable; one the current navigable is not
// allowed by sandboxing to navigate — which nothing is done for; a frame's navigable — the realm its active document is
// in (none yet: an `about:blank` frame no script has looked into) and its container with the realm its node document is
// in; the top-level traversable of the current one's tree — the realm its document is in; or another top-level
// traversable of its browsing context group, a window of this isolate's (or the page's, from a window's) that is no
// ancestor of it — the realm its document is in.
pub(crate) enum Chosen {
    None,
    Blocked,
    Frame(Option<i32>, (i32, NodeId)),
    TopLevel(i32),
    Window(i32),
}

// What a navigable target name or keyword chooses from a document's navigable (HTML "the rules for choosing a
// navigable", `RealmArena::choose_navigable`): its own; a frame's navigable, by its container (one with no document yet
// among them); the top-level traversable of its own tree — the realm its document is in: 0 the page's, else a window's
// of this isolate (or a discarded frame's own, which is its own top); another top-level traversable of its browsing
// context group a name found — a window's of this isolate, or the page's from a window's; a new one (`_blank`, a name
// none has); or none — one its sandboxing does not let it navigate, a new one while a document is being unloaded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Choice {
    Current,
    Frame(NodeId),
    TopLevel(i32),
    Window(i32),
    New,
    Blocked,
}

// Where a hyperlink followed goes (`RealmArena::link_route`), as the navigable its target chooses has it:
// - `None`: nowhere — a navigable its sandbox does not let it navigate;
// - `Refused`: a new window its document may not open (no `allow-popups`, of the realm the link is in), which its
//   caller says so;
// - `Frame`: a frame a name chose, the realm's navigable — or `Unbuilt`, its container in the realm's document, which
//   has no document yet (its caller makes one, and navigates nothing where it cannot: past the nesting limit, deferred
//   by an activating service worker) — which the document navigates as the host navigates a frame;
// - `Auxiliary`: a new window the host opens as the link is followed, so named ('' for `_blank`), for a name no
//   navigable has or `_blank`;
// - `Navigate`: the realm's navigable — `_self` from a frame or such a window, `_top` or `_parent` from a frame, a name
//   the top-level traversable of a frame's has, a name another top-level traversable of this isolate has — which the
//   document navigates as its location navigates it;
// - `Plan`: a top-level document's link into its own navigable — the page's, a window's `_top` or `_parent` — whose
//   navigation its caller plans (navigation_plan.rs `planNavigation`) with this target — `_top` for a name the page has.
#[derive(Debug, PartialEq)]
pub(crate) enum LinkRoute {
    None,
    Refused,
    Frame(i32),
    Unbuilt(i32, NodeId),
    Auxiliary(Vec<u16>),
    Navigate(i32),
    Plan(Vec<u16>),
}

// Where `window.open` goes (`RealmArena::open_route`), as the navigable its target chooses has it: its own window
// (navigated as its location is), another navigable — the realm its active document is in (none yet: a frame no
// script has looked into) and the WindowProxy its caller returns of it (`OpenWindow`) — it navigates, none (one its
// sandbox does not let it navigate), a new window its document may not open (no `allow-popups`), or a new one, so named
// ('' for `_blank`).
#[derive(Debug, PartialEq)]
pub(crate) enum OpenRoute {
    Own,
    Navigable(Option<i32>, OpenWindow),
    None,
    Refused,
    New(Vec<u16>),
}

// A new window a document opens (HTML "the rules for choosing a navigable", a new top-level traversable chosen), as the
// host makes it (`RealmArena::new_window`): with its opener — an auxiliary browsing context of its opener's browsing
// context group — or without, a browsing context group of its own; its target name; and its popup sandboxing flag set.
#[derive(Debug, PartialEq)]
pub(crate) struct NewWindow {
    pub(crate) opener: bool,
    pub(crate) name: Vec<u16>,
    pub(crate) sandbox: u32,
}

// …that WindowProxy: the caller's `top` or `parent` (`_top`, `_parent`, the top a name found), its container's
// `contentWindow` (a frame a name found — which its caller makes a document for where it has none — as `frames[name]`
// in its container's document has it), or another top-level traversable's window a name found.
#[derive(Debug, PartialEq)]
pub(crate) enum OpenWindow {
    Top,
    Parent,
    Container(NodeId),
    Window,
}

impl RealmArena {
    // The target name of the navigable realm `cid`'s document is the active document of: a frame's its container's, a
    // top-level one's — the page's, a window's `window.open` made in this isolate — its session history's, held in its
    // active document state as HTML has it (session_history.rs `State::name`).
    // A window whose document is no longer its navigable's active one — a frame removed, a window discarded, either
    // navigated since — has none: no name, and none to set (HTML's `name` getter, the empty string).
    pub(crate) fn window_name(&self, cid: i32) -> std::borrow::Cow<'_, [u16]> {
        let nav = &self.navigables;
        match nav.containers.get(&cid) {
            Some(container) => nav.children.get(container).filter(|c| c.realm == Some(cid)).map_or(&[][..], |c| &c.name).into(),
            None => crate::session_history::name_of(self.top_history(cid)).unwrap_or_default().into(),
        }
    }
    pub(crate) fn set_window_name(&mut self, cid: i32, name: Vec<u16>) {
        let nav = &mut self.navigables;
        match nav.containers.get(&cid) {
            Some(container) => {
                if let Some(child) = nav.children.get_mut(container).filter(|c| c.realm == Some(cid)) {
                    child.name = name;
                }
            }
            None => crate::session_history::set_name_of(self.top_history(cid), &name),
        }
    }
    // …the number of the session history of the top-level traversable whose active document realm `cid`'s is — 0 for
    // none.
    fn top_history(&self, cid: i32) -> u64 {
        if cid == 0 { self.navigables.history } else { self.window_history(cid).filter(|&(_, window)| window == cid).map_or(0, |(h, _)| h.id()) }
    }
    // Realm `realm`'s document is the active document of `container`'s navigable now, or (None) none is; the navigable
    // made the first time it is given one, its target name the container's `name`. Returns the realm of the document
    // the navigable had before this one, where it had one in another realm: its WindowProxy's window until now (HTML: a
    // browsing context's WindowProxy is one however its active document changes).
    pub(crate) fn set_frame_realm(&mut self, container: NodeId, realm: Option<i32>) -> Option<i32> {
        if !self.navigables.children.contains_key(&container) {
            if realm.is_none() {
                return None;
            }
            let name = self.get(container).and_then(|n| n.plain_attr_units("name")).unwrap_or_default();
            let id = self.navigables.reserved.remove(&container).unwrap_or_else(|| self.navigables.mint());
            self.navigables.children.insert(container, Child { realm: None, last: None, name, id, activated_site: None });
            if self.navigable_order(container).is_none() {
                self.order_navigable(container);
            }
        }
        // (…the document it had leaves: Fullscreen's unloading document cleanup steps, whose documents above it are found
        // by its container)
        if let Some(old) = self.frame_realm(container).filter(|&old| realm != Some(old)) {
            self.fully_exit_fullscreen(old);
        }
        let went_on = self.navigated_blank(container);
        let nav = &mut self.navigables;
        let Some(child) = nav.children.get_mut(&container) else { return None };
        if let Some(old) = child.realm.take() {
            nav.containers.remove(&old);
            if realm.is_some() {
                nav.succeeded.insert(old, container);
            }
        }
        child.realm = realm;
        let first = child.last.is_none() && !went_on;
        let navigable = child.id;
        let previous = realm.and_then(|r| child.last.replace(r).filter(|&last| last != r));
        if let Some(realm) = realm {
            nav.containers.insert(realm, container);
            nav.navigable_ids.insert(realm, navigable);
            if first {
                nav.firsts.insert(realm);
            }
            let activation = self.take_unbuilt_activation(container);
            let parent = self.get(container).map(|n| n.realm).filter(|&p| p != realm);
            let top = parent.map(|p| self.top_level_realm(p));
            self.navigables.tops.insert(realm, top.unwrap_or(realm));
            if let Some(parent) = parent {
                self.navigables.parents.insert(realm, parent);
            }
            if !self.in_activated_site(realm) {
                if let Some(child) = self.navigables.children.get_mut(&container) {
                    child.activated_site = None;
                }
            }
            if let (Some((at, count)), Some(_)) = (activation, parent) {
                self.inherit_activation(realm, at, count);
            }
            if let Some(created) = self.take_unbuilt_creation(container) {
                self.backdate_initial_origin(realm, created);
            }
        }
        self.note_linked();
        previous
    }
    // Whether `container`'s navigable's target name is `name` — its container's `name` while it has no navigable yet.
    pub(crate) fn target_name_is(&self, container: NodeId, node: &crate::dom::NodeData, name: &[u16]) -> bool {
        match self.navigables.children.get(&container) {
            Some(child) => child.name == name,
            None => node.plain_attr_is("name", name),
        }
    }
    // Whether element `id` (`n`) is the container of a child navigable: an `<iframe>` or a `<frame>`, whose window makes one
    // as it is read — an `<object>` or an `<embed>` only once its resource's document made it one (plugins.rs).
    pub(crate) fn holds_navigable(&self, id: NodeId, n: &crate::dom::NodeData) -> bool {
        n.is_frame() || (n.is_plugin() && self.navigables.children.contains_key(&id))
    }
    // The realm whose document is the active document of `container`'s navigable, none for none.
    pub(crate) fn frame_realm(&self, container: NodeId) -> Option<i32> {
        self.navigables.children.get(&container).and_then(|c| c.realm)
    }
    // The realm whose document is now the active document of the navigable realm `realm`'s document was of: its own
    // where it still is, or no frame's; the one the navigable went on to — a frame navigated since (`succeeded`); none
    // where the navigable is between documents.
    pub(crate) fn realm_now(&self, realm: i32) -> Option<i32> {
        let nav = &self.navigables;
        let Some(container) = nav.containers.get(&realm).or_else(|| nav.succeeded.get(&realm)) else { return Some(realm) };
        nav.children.get(container).and_then(|c| c.realm)
    }
    // The container, in realm `parent`'s document, of the navigable realm `realm`'s document is the active document of.
    pub(crate) fn frame_container(&self, parent: i32, realm: i32) -> Option<NodeId> {
        self.live_container(realm).filter(|&c| self.get(c).is_some_and(|n| n.realm == parent))
    }
    // Whether the document of a navigable ABOVE realm `realm`'s is being unloaded now — past being asked, its
    // descendants' documents, the realm's among them, asked with it (HTML "check if unloading is canceled" runs over the
    // descendants before any is unloaded), or being destroyed with it, which asks none.
    pub(crate) fn ancestor_unloading(&self, realm: i32) -> bool {
        let mut at = realm;
        while let Some(parent) = self.live_container(at).and_then(|c| self.get(c)).map(|n| n.realm) {
            if self.navigables.unloading.contains(&parent) {
                return true;
            }
            at = parent;
        }
        false
    }
    // HTML "shared attribute processing steps for iframe and frame elements" step 3: how many navigables among
    // the inclusive ancestors of realm `realm`'s — its own, its container's document's, up — have a document whose URL is
    // `url` but for their fragments (frame_navigation.rs `src_leads_nowhere`, plugins.rs `resource`).
    pub(crate) fn ancestor_documents_at(&self, realm: i32, url: &str) -> usize {
        let url = crate::url_ops::without_fragment(url);
        let at = |r: &i32| self.realm_state(*r).is_some_and(|s| crate::url_ops::without_fragment(s.location.href()) == url);
        std::iter::once(realm).chain(self.ancestor_realms(realm)).filter(at).count()
    }
    // …in whichever realm's document: none for a top-level navigable's realm, or a discarded one's.
    pub(crate) fn live_container(&self, realm: i32) -> Option<NodeId> {
        let nav = &self.navigables;
        nav.containers.get(&realm).copied().filter(|c| nav.children.contains_key(c))
    }
    // The realm of the top-level traversable realm `realm`'s document was made in: its own for a window's, else its
    // container's document's, up — kept for a removed frame, whose container is in no document now.
    pub(crate) fn top_level_realm(&self, realm: i32) -> i32 {
        self.navigables.tops.get(&realm).copied().unwrap_or(realm)
    }
    // The frame type of realm `realm`'s environment as a service-worker client (Service Workers `Client.frameType`):
    // "nested" a child navigable's, "auxiliary" a top-level one a window opened (its opener now, none once disowned),
    // else "top-level".
    pub(crate) fn client_frame_type(&self, realm: i32) -> &'static str {
        if self.top_level_realm(realm) != realm {
            "nested"
        } else if self.window_opener(self.window_key(realm)).is_some() {
            "auxiliary"
        } else {
            "top-level"
        }
    }
    // …none for a realm the tree does not know: no frame's (or one dropped), nor the page's, nor a window's.
    pub(crate) fn known_top_level_realm(&self, realm: i32) -> Option<i32> {
        let nav = &self.navigables;
        let known = realm == 0 || nav.tops.contains_key(&realm) || nav.windows.contains(&realm) || nav.window_keys.contains_key(&realm);
        known.then(|| self.top_level_realm(realm))
    }
    // The number `container`'s navigable is to have, which has no document yet: a frame's that takes up a nested history
    // before it loads (session_history.rs `adopt_nested_history`).
    pub(crate) fn reserve_navigable(&mut self, container: NodeId) -> u32 {
        let id = self.navigables.mint();
        self.navigables.reserved.insert(container, id);
        id
    }
    // `container`'s navigable destroyed — its container left its document. Whether that lost one between two documents
    // (`lost`), whose WindowProxies are then to be dropped.
    pub(crate) fn discard_navigable(&mut self, container: NodeId) -> bool {
        self.navigables.children.remove(&container);
        self.navigables.reserved.remove(&container);
        self.note_linked();
        !self.navigables.newly_lost.is_empty()
    }
    // The realms whose documents are the active documents of the child navigables of realm `cid`'s document — the
    // containers in it — in the order they were made (realm ids only grow).
    pub(crate) fn child_realms(&self, cid: i32) -> Vec<i32> {
        let mut realms: Vec<i32> = self
            .navigables
            .children
            .iter()
            .filter_map(|(&c, child)| self.stepped_realm(c, child).filter(|_| self.get(c).is_some_and(|n| n.realm == cid)))
            .collect();
        realms.sort_unstable();
        realms
    }
    // …and the realms whose event loops realm `cid`'s steps with its own: those, and — the page's — the windows
    // `window.open` made in this isolate, which are top-level traversables of their own, no child of its document (its
    // unload, its load's delay, its frames' tree none of theirs) but stepped by its event loop, the isolate's.
    pub(crate) fn stepped_realms(&self, cid: i32) -> Vec<i32> {
        let mut realms = self.child_realms(cid);
        if cid == 0 {
            realms.extend(&self.navigables.windows);
            realms.sort_unstable();
        }
        realms
    }
    // The realms of the agent's event loop (HTML: one for every window realm of a similar-origin window agent): the page's
    // and the windows' `window.open` made in this isolate, and those of every child navigable's active document under
    // them — in no order: what its steps run the tasks of (timers.rs `agent_first`), kept as they change (`note_linked`).
    // The page's alone, the common page's, a load of a word.
    pub(crate) fn agent_realms_unordered(&self) -> &[i32] {
        if self.agent_realms_alone() || self.navigables.loop_realms.is_empty() {
            return &[0];
        }
        &self.navigables.loop_realms
    }
    // …whether those are the page's alone: no frame of it, nor window, has a realm.
    pub(crate) fn agent_realms_alone(&self) -> bool {
        self.navigables.linked.get() == 0
    }
    // …and in the order the rendering update takes their documents ("update the rendering" step: each document after its
    // container's document, those of one document in the tree order of their containers): the page's tree, then each
    // window's, in the order they were opened.
    pub(crate) fn agent_realms(&self) -> Vec<i32> {
        let mut realms = self.inclusive_descendant_realms(0);
        if self.agent_realms_alone() {
            return realms;
        }
        for &window in &self.navigables.windows {
            realms.extend(self.inclusive_descendant_realms(window));
        }
        realms
    }
    // The realms of realm `realm`'s descendant navigables' active documents — its frames', theirs, … — in no order:
    // never a window `window.open` made, which is a top-level one.
    pub(crate) fn descendant_realms(&self, realm: i32) -> Vec<i32> {
        let mut by_parent: FxHashMap<i32, Vec<i32>> = FxHashMap::default();
        for (&c, child) in &self.navigables.children {
            if let (Some(parent), Some(r)) = (self.get(c).map(|n| n.realm), self.stepped_realm(c, child)) {
                by_parent.entry(parent).or_default().push(r);
            }
        }
        let (mut found, mut parents) = (Vec::new(), vec![realm]);
        while let Some(parent) = parents.pop() {
            let children = by_parent.get(&parent).map_or(&[][..], Vec::as_slice);
            found.extend_from_slice(children);
            parents.extend_from_slice(children);
        }
        found
    }
    // Realm `realm`'s document's child navigables, each its container and the realm of its active document — those stepped
    // (`stepped_realm`) — in no order.
    fn child_containers(&self, realm: i32) -> Vec<(NodeId, i32)> {
        self.navigables
            .children
            .iter()
            .filter(|&(&c, _)| self.get(c).is_some_and(|n| n.realm == realm))
            .filter_map(|(&c, child)| self.stepped_realm(c, child).map(|r| (c, r)))
            .collect()
    }
    // …those realms in the order the navigables were made (`navigable_order`), wherever their containers have gone since.
    pub(crate) fn child_realms_as_made(&self, realm: i32) -> Vec<i32> {
        let mut found = self.child_containers(realm);
        found.sort_by_key(|&(c, r)| (self.navigable_order(c).unwrap_or(u64::MAX), r));
        found.into_iter().map(|(_, r)| r).collect()
    }
    // The realms of the active documents of realm `realm`'s document's child navigables, their containers in
    // shadow-including tree order (HTML "descendant navigables": a document's navigable containers "in shadow-including
    // tree order") — those stepped (`stepped_realm`), as `child_realms`.
    pub(crate) fn child_realms_in_tree_order(&self, realm: i32) -> Vec<i32> {
        let mut found = self.child_containers(realm);
        if found.len() < 2 {
            return found.into_iter().map(|(_, r)| r).collect();
        }
        // (…placed by a walk of the document's shadow-including tree: a host, its shadow tree, then its children — one
        // in no tree of the document, which leaves its navigable, after them in the order it was made)
        let containers: FxHashSet<NodeId> = found.iter().map(|&(c, _)| c).collect();
        let mut place: FxHashMap<NodeId, usize> = FxHashMap::with_capacity_and_hasher(found.len(), Default::default());
        let mut stack: Vec<NodeId> = self.realm_document(realm).into_iter().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if containers.contains(&id) {
                place.insert(id, place.len());
                if place.len() == containers.len() {
                    break;
                }
            }
            stack.extend(n.children.iter().rev());
            stack.extend(n.shadow_root.into_iter().filter_map(|s| self.get(s)).flat_map(|s| s.children.iter().rev()));
        }
        found.sort_by_key(|&(c, r)| (place.get(&c).copied().unwrap_or(usize::MAX), r));
        found.into_iter().map(|(_, r)| r).collect()
    }
    // …and those of realm `root`'s inclusive descendant navigables' (HTML "inclusive descendant navigables"): its own,
    // then each child's inclusive descendants in turn — a tree order.
    pub(crate) fn inclusive_descendant_realms(&self, root: i32) -> Vec<i32> {
        self.inclusive_descendants_walk(root, Self::child_realms_in_tree_order)
    }
    // …each document's children in the order they were made.
    pub(crate) fn inclusive_descendant_realms_as_made(&self, root: i32) -> Vec<i32> {
        self.inclusive_descendants_walk(root, Self::child_realms_as_made)
    }
    fn inclusive_descendants_walk(&self, root: i32, children_of: fn(&Self, i32) -> Vec<i32>) -> Vec<i32> {
        let mut found = Vec::new();
        let mut stack = vec![(root, 0)];
        while let Some((realm, depth)) = stack.pop() {
            found.push(realm);
            if depth < MAX_NESTING {
                stack.extend(children_of(self, realm).into_iter().rev().map(|r| (r, depth + 1)));
            }
        }
        found
    }
    // Whether realm `realm`'s document is realm `root`'s or the active document of one of its descendant navigables:
    // its container in a live document of the tree under `root`, its own realm not discarded.
    pub(crate) fn realm_under(&self, realm: i32, root: i32) -> bool {
        let nav = &self.navigables;
        let mut at = realm;
        for _ in 0..MAX_NESTING {
            if at == root {
                return true;
            }
            if nav.discarded.contains(&at) {
                return false;
            }
            let Some(container) = self.live_container(at).filter(|&c| self.frame_realm(c) == Some(at)) else { return false };
            let Some(parent) = self.get(container).map(|n| n.realm) else { return false };
            at = parent;
        }
        false
    }
    // …and whether it is a child navigable's active document still, of the document its container was in as it was made —
    // whatever became of that one.
    pub(crate) fn still_child(&self, realm: i32) -> bool {
        self.navigables.parents.get(&realm).is_some_and(|&parent| self.realm_under(realm, parent))
    }
    // Whether realm `realm`'s document was a child navigable's active document whose navigable is destroyed now — its
    // container left its document (`discard_navigable`) — not one a navigation replaced, nor a top-level one's.
    pub(crate) fn navigable_destroyed(&self, realm: i32) -> bool {
        let nav = &self.navigables;
        nav.containers.get(&realm).is_some_and(|c| !nav.children.contains_key(c))
    }
    // …and those of its ancestor navigables: its container's document's, up.
    pub(crate) fn ancestor_realms(&self, realm: i32) -> Vec<i32> {
        let mut found = Vec::new();
        let mut at = realm;
        while let Some(parent) = self.live_container(at).and_then(|c| self.get(c)).map(|n| n.realm) {
            found.push(parent);
            at = parent;
        }
        found
    }
    // The origin of the host realm `realm`'s document was served from (`RealmLocation::url_origin`) — for a document of
    // no URL of its own (an about:srcdoc one, an about:blank one that inherited no origin, a data: one), its container's
    // document's, up: whatever a sandbox made of any of their origins.
    pub(crate) fn served_origin(&self, realm: i32) -> String {
        for r in std::iter::once(realm).chain(self.ancestor_realms(realm)) {
            let Some(state) = self.realm_state(r) else { break };
            let origin = state.location.url_origin();
            if origin != "null" {
                return origin.to_owned();
            }
        }
        "null".to_owned()
    }
    // A window `window.open` made in this isolate (realm `realm`, the window `key` — its own for its first document) the
    // page's event loop steps now (`on`) — `opener` the realm whose document made it — or no more: its context discarded.
    // One a script closed is stepped no more once it navigated to another document, the task its close queued gone with
    // the realm it was queued in.
    // (…its session history, and the session storage its opener's document's traversable has, copied: HTML "copy the
    // session storage" of a new auxiliary browsing context — `window.open`'s, never a noopener one, which is no window
    // of this isolate)
    pub(crate) fn set_stepped_window(&mut self, realm: i32, on: bool, opener: Option<i32>, key: i32) {
        let (opener_storage, popup, creation_url) = match opener {
            Some(opener) if on && !self.navigables.window_histories.contains_key(&key) => (
                crate::session_history::session_storage_of(self, opener),
                self.realm_state(opener).map_or(0, |s| crate::sandbox::popup_flags(s.location.sandbox)),
                self.top_level_creation_url(opener),
            ),
            _ => (0, 0, None),
        };
        let stand_in = crate::session_history::loopback_stand_in_of(self.navigables.history);
        let nav = &mut self.navigables;
        nav.windows.retain(|&w| w != realm);
        if on {
            nav.window_keys.insert(realm, key);
            nav.window_realms.insert(key, realm);
            nav.opened.insert(key);
            // (…and the sandboxing its opener's document propagates to the windows it opens, its every document's:
            // HTML's popup sandboxing flag set)
            nav.window_histories.entry(key).or_insert_with(|| {
                let history = crate::session_history::SessionHistory::copying(opener_storage);
                history.set_popup_sandbox(popup);
                history.set_made_by(creation_url, stand_in);
                history
            });
            // (…as it was first made: a navigation of the window keeps it, whatever of the realm it names is gone since)
            // (…a frame's by its navigable, which the documents it navigates to keep: `frame_openers`)
            if let Some(opener) = opener {
                if let Some(&navigable) = nav.navigable_ids.get(&opener) {
                    nav.frame_openers.entry(key).or_insert(navigable);
                }
                let opener = nav.window_keys.get(&opener).copied().unwrap_or(opener);
                nav.openers.entry(key).or_insert(opener);
            }
            if !nav.closed.contains(&key) {
                nav.windows.push(realm);
            }
        }
        self.note_linked();
    }
    // The windows `window.open` made in this isolate that are stepped now, in the order they were made.
    pub(crate) fn stepped_windows(&self) -> Vec<i32> {
        self.navigables.windows.clone()
    }
    pub(crate) fn is_stepped_window(&self, realm: i32) -> bool {
        self.navigables.windows.contains(&realm)
    }
    // …and the realms whose documents are the active documents of child navigables now (each frame's), in no order.
    pub(crate) fn linked_frame_realms(&self) -> Vec<i32> {
        self.navigables.containers.keys().copied().filter(|&r| self.live_container(r).is_some()).collect()
    }
    // The navigable realm `realm`'s document is, or was, the active one of, as its next document's realm names it too.
    pub(crate) fn navigable_of(&self, realm: i32) -> crate::navigation_timing::Navigable {
        use crate::navigation_timing::Navigable;
        match self.navigables.navigable_ids.get(&realm) {
            Some(&id) => Navigable::Frame(id),
            None => Navigable::Window(self.window_key(realm)),
        }
    }
    // The key of realm `realm`'s window: its own, for a realm that is no window's or its first document's.
    fn window_key(&self, realm: i32) -> i32 {
        self.navigables.window_keys.get(&realm).copied().unwrap_or(realm)
    }
    // `window.close()` of window `key`: one a script opened set closing (HTML "is closing") — its opener kept, as a
    // closed window's proxy still reports it, and stepped until the task the close queued discards it (`discard_window`)
    // — and whether it was (any other ignores it, as a browser does a tab the user opened).
    pub(crate) fn close_window(&mut self, key: i32) -> bool {
        let nav = &mut self.navigables;
        nav.opened.contains(&key) && nav.closed.insert(key)
    }
    // …and its close not made after all, the user declining to unload its page: closing no more (`closed` false, a
    // `close()` asked again), as Chrome 157 has it (measured 2026-11-19) — HTML's "definitely close" returns leaving "is
    // closing" set, which whatwg/html#12969 reports as the bug it is: a window no `close()` could close again. Its
    // system focus it never lost: a window closing keeps it until it is discarded (`focus_chain`).
    pub(crate) fn reopen_window(&mut self, key: i32) {
        self.navigables.closed.remove(&key);
    }
    // Whether the script of realm `source`'s document may close the window whose document is realm `target`'s (HTML's
    // Window `close()`, past "script-closable", the window's own to say): `source`'s browsing context familiar with its
    // one, and allowed by sandboxing to navigate it — a cross-site pop-up closes no opener of another origin it did not
    // open, a sandboxed frame without `allow-top-navigation` no top.
    pub(crate) fn close_allowed(&self, source: i32, target: i32) -> bool {
        self.familiar_with(source, target, 0) && self.navigation_allowed(source, target)
    }
    // …and its browsing context discarded, the close's task run: stepped no more, gone as a WindowProxy of it reads it
    // (`lost_navigable`) — no `opener`, `closed` — its realm lingering inert.
    // The realm of the document of the window the system focus went to, where it had it.
    pub(crate) fn discard_window(&mut self, key: i32) -> Option<i32> {
        let nav = &mut self.navigables;
        let &realm = nav.window_realms.get(&key).filter(|_| nav.closed.contains(&key))?;
        nav.windows.retain(|&w| w != realm);
        nav.window_histories.remove(&key);
        nav.lost.insert(realm);
        // (…the system focus, where it had it, its opener's window's — open still — else the page's: Chrome 157 focuses
        // the opener's window as a pop-up closes, measured 2026-11-19)
        let mut returned = None;
        if nav.system_focus == key {
            let opener = nav.openers.get(&key).copied().filter(|o| *o == 0 || nav.window_realms.get(o).is_some_and(|r| nav.windows.contains(r)));
            nav.system_focus = opener.unwrap_or(0);
            returned = Some(nav.window_realms.get(&nav.system_focus).copied().filter(|r| nav.windows.contains(r)).unwrap_or(0));
        }
        self.note_discarded();
        self.note_linked();
        returned
    }
    // The session history of the window realm `realm`'s document is of — a window's `window.open` made in this isolate,
    // or a frame's in its tree — and the realm of the window's document now: none for a realm of the page's tree, nor one
    // no window's document now (a window navigated away from).
    pub(crate) fn window_history(&self, realm: i32) -> Option<(&crate::session_history::SessionHistory, i32)> {
        let top = self.top_level_realm(realm);
        let nav = &self.navigables;
        let key = self.window_key(top);
        if top == 0 || nav.window_realms.get(&key) != Some(&top) || !self.realm_in_tree(realm) {
            return None;
        }
        nav.window_histories.get(&key).map(|h| (h, top))
    }
    pub(crate) fn window_closed(&self, key: i32) -> bool {
        self.navigables.closed.contains(&key)
    }
    // …whether the window of realm `realm` is closing, by its key.
    pub(crate) fn window_closing(&self, realm: i32) -> bool {
        self.window_closed(self.window_key(realm))
    }
    // The realm whose document opened window `key` in this isolate, None for none or for one its page disowned.
    pub(crate) fn window_opener(&self, key: i32) -> Option<i32> {
        if self.navigables.disowned.contains(&key) { None } else { self.opener_now(key) }
    }
    // …of a window realm `realm`, whether its page disowned it or not (`window.opener = null` takes no document's creator
    // from it): None for a realm of no window of this isolate's — the page's, a frame's — and for one its opener is gone.
    pub(crate) fn window_creator(&self, realm: i32) -> Option<i32> {
        self.navigables.window_keys.get(&realm).and_then(|&key| self.opener_now(key))
    }
    // …the realm of the document the browsing context that opened it shows now — a window's, whichever document it
    // navigated to since — None for one whose browsing context is gone: a window closed, a frame removed (HTML: the opener
    // browsing context, discarded, is no WindowProxy's — WPT opener-closed.html).
    fn opener_now(&self, key: i32) -> Option<i32> {
        let nav = &self.navigables;
        self.opener_realm(*nav.openers.get(&key)?, nav.frame_openers.get(&key).copied())
    }
    // …an opener as `openers` has one (a window's key, a frame's or the page's realm) — `frame` its navigable, a
    // frame's — as the realm of the document it shows now.
    fn opener_realm(&self, opener: i32, frame: Option<u32>) -> Option<i32> {
        let nav = &self.navigables;
        // (…a frame's navigable's active document now, whatever it navigated to: none once the frame is removed)
        if let Some(navigable) = frame {
            return self.navigable_active_realm(navigable).filter(|&r| !self.is_dropped(r) && !nav.lost.contains(&r));
        }
        match nav.window_realms.get(&opener) {
            Some(&realm) => (!nav.lost.contains(&realm)).then_some(realm),
            // (…the page's, its traversable closed: the isolate hosts the windows it opened still — Driver `@hosts`)
            None if opener == 0 => (nav.history == 0 || !crate::session_history::closed(nav.history)).then_some(0),
            None => (!self.is_dropped(opener) && !nav.lost.contains(&opener)).then_some(opener),
        }
    }
    // HTML's window open steps, a navigable there was chosen: "If noopener is false, then set targetNavigable's active
    // browsing context's opener browsing context to sourceDocument's browsing context" — realm `target`'s navigable's,
    // to realm `source`'s: a top-level one's as the window that opened one has it (its page having disowned an earlier
    // one no matter), a child navigable's by that navigable (`child_openers`). Its own where it chose itself, as the
    // steps say, and kept by the documents it navigates to from then on: the opener browsing context is the browsing
    // context's — but for a window no script opened, whose next page has none (`forget_own_opener`). Where the browsers part
    // the steps stand: Chrome sets a named frame's and another window's, never its own or its top's; Firefox sets its own at
    // once, and a frame's and a pop-up's stay (measured 2026-12-08, 12-09 and 12-24:
    // win15/p `scen_op` O1-O6, rvw `K04`, `K10`, `L10`-`L16`; spec/window_open_identity_spec.rb).
    pub(crate) fn set_opener(&mut self, target: i32, source: i32) {
        let nav = &mut self.navigables;
        let frame = nav.navigable_ids.get(&source).copied();
        let opener = nav.window_keys.get(&source).copied().unwrap_or(source);
        match nav.navigable_ids.get(&target).copied() {
            Some(child) => {
                nav.child_openers.insert(child, (opener, frame));
            }
            None => {
                let key = nav.window_keys.get(&target).copied().unwrap_or(target);
                nav.openers.insert(key, opener);
                match frame {
                    Some(navigable) => nav.frame_openers.insert(key, navigable),
                    None => nav.frame_openers.remove(&key),
                };
                nav.disowned.remove(&key);
            }
        }
    }
    // The realm whose document's browsing context is the opener of realm `realm`'s — a child navigable's, which has one
    // only as a `window.open` chose it (`set_opener`) — None for none, or once it is gone or disowned (`disown_child`).
    pub(crate) fn child_opener(&self, realm: i32) -> Option<i32> {
        let nav = &self.navigables;
        let &(opener, frame) = nav.child_openers.get(nav.navigable_ids.get(&realm)?)?;
        self.opener_realm(opener, frame)
    }
    pub(crate) fn disown_child(&mut self, realm: i32) {
        if let Some(child) = self.navigables.navigable_ids.get(&realm).copied() {
            self.navigables.child_openers.remove(&child);
        }
    }
    // Whether a task of the agent's is unloading a document or asking whether one may be (HTML: the event loop's
    // termination nesting level is nonzero).
    pub(crate) fn terminating(&self) -> bool {
        !self.navigables.unloading.is_empty() || !self.navigables.prompting.is_empty()
    }
    // …though realm `cid`'s document opens a window all the same as its page hides — in its `pagehide`, its
    // `visibilitychange` — where the page or a window goes on to a new entry, it or a frame of it: Chrome 159 and Firefox
    // 162 both, over HTML's window open steps, "If the event loop's termination nesting level is nonzero, then return
    // null". (Theirs part, Chrome's null, as the document is replaced in its entry — `location.replace()`, a `javascript:`
    // URL's — as it is reloaded, or left by a traversal; in `beforeunload` and `unload`, as a frame alone navigates and as
    // a window closes: null, the text's.)
    pub(crate) fn opens_as_hiding(&self, cid: i32) -> bool {
        self.navigables.walks.hiding_with_page(cid) && crate::session_history::goes_on_from(self, cid)
    }
    // …and an `open()` of its own navigable by it answers its window — navigating it nowhere, but as the page's hides
    // (navigation_plan.rs `plan_hidden`) — while it hides, or is asked whether it may be unloaded: both again. (…in
    // `unload`, which Chrome 159 fires in none of these pages, null.)
    fn answers_own(&self, cid: i32) -> bool {
        self.navigables.walks.hiding(cid) || self.navigables.prompting.contains_key(&cid)
    }
    // (…HTML's opener browsing context is the browsing context's, null once disowned whatever document it shows next)
    // The window realm `realm`'s document is of let go of the session history it owns, which a Browser of its own takes as
    // the window leaves this isolate (browser.rb `hand_over_window_traversable`) — kept here, unowned, until the window's
    // discard lets it go.
    pub(crate) fn release_window_history(&mut self, realm: i32) {
        let key = self.window_key(realm);
        if let Some(history) = self.navigables.window_histories.get(&key) {
            history.release();
        }
    }
    // The page's browsing context left for another group (HTML "obtain a browsing context to use for a navigation
    // response", a cross-origin opener policy's switch): the windows its documents opened have no opener from then on —
    // that browsing context discarded, whose WindowProxy none of theirs reaches (browser.rb `leave_browsing_context_group`).
    pub(crate) fn forget_page_openings(&mut self) {
        let nav = &self.navigables;
        let of_page: Vec<i32> = nav
            .openers
            .iter()
            .filter(|&(key, &opener)| {
                let realm = match nav.frame_openers.get(key) {
                    Some(&navigable) => self.navigable_active_realm(navigable).unwrap_or(0),
                    None => opener,
                };
                self.top_level_realm(realm) == 0
            })
            .map(|(&key, _)| key)
            .collect();
        let nav = &mut self.navigables;
        for key in of_page {
            nav.openers.remove(&key);
            nav.frame_openers.remove(&key);
        }
    }
    // The page a window no script opened navigates to: its browsing context's opener none where that was itself, as an
    // `open(url, '_self')` of the last one's made it. HTML keeps it, the browsing context's; Chrome 159 and Firefox 162 both
    // answer null there — of a window a script opened, which has another, they part.
    pub(crate) fn forget_own_opener(&mut self) {
        let nav = &mut self.navigables;
        if nav.openers.get(&0) == Some(&0) && !nav.frame_openers.contains_key(&0) {
            nav.openers.remove(&0);
        }
    }
    pub(crate) fn disown_opener(&mut self, key: i32) {
        self.navigables.disowned.insert(key);
    }

    // Whether realm `realm`'s document is in the page's browsing-context tree: the page's own (realm 0), or the active
    // document of a child navigable whose container's document is, up to it — a frame removed takes the realms below it
    // out with its own.
    pub(crate) fn realm_in_tree(&self, mut realm: i32) -> bool {
        loop {
            // (…the page's, or a window `window.open` made in this isolate, which the page's event loop steps)
            if realm == 0 || self.navigables.windows.contains(&realm) {
                return true;
            }
            let Some(container) = self.live_container(realm).filter(|&c| self.frame_realm(c) == Some(realm)) else { return false };
            let Some(parent) = self.get(container).map(|n| n.realm) else { return false };
            realm = parent;
        }
    }
    // Whether `doc` is fully active (HTML): the document of its realm, whose document is.
    pub(crate) fn document_fully_active(&self, doc: NodeId) -> bool {
        self.get(doc).is_some_and(|d| self.navigables.documents.get(&d.realm) == Some(&doc) && self.navigables.fully_active(d.realm))
    }
    // The realm whose document nested realm `realm`'s container was in as the realm became its navigable's (`parents`) —
    // None for a top-level one's.
    pub(crate) fn parent_realm(&self, realm: i32) -> Option<i32> {
        self.navigables.parents.get(&realm).copied()
    }
    // Whether realm `realm` is `outer`, or a frame's nested in it, however deep.
    pub(crate) fn encloses(&self, outer: i32, realm: i32) -> bool {
        std::iter::successors(Some(realm), |&r| self.parent_realm(r)).any(|r| r == outer)
    }
    // Whether realm `realm`'s settings prohibit mixed security contexts (Mixed Content §4.3): its own document's origin
    // is potentially trustworthy, or one of its ancestor navigables' documents' is — an https frame of an http page
    // among them, and a loopback page's frames, whatever their scheme (Secure Contexts §3.1; Blink asks the
    // origin's scheme alone — `MixedContentChecker::IsMixedContent`, `ShouldTreatURLSchemeAsRestrictingMixedContent`
    // of its protocol: third_party/blink/renderer/core/loader/mixed_content_checker.cc, read 2026-12-09 — so an http
    // loopback page's frames are none there). By the URL each has: the origin a session visits at by default is no loopback one here, as its requests
    // and cookies are judged (`url_ops::secure_top_level`).
    pub(crate) fn prohibits_mixed_security_contexts(&self, realm: i32) -> bool {
        let mut at = Some(realm);
        let mut steps = 0;
        while let Some(r) = at.filter(|_| steps <= MAX_NESTING) {
            if self.realm_state(r).is_some_and(|s| crate::url_ops::potentially_trustworthy(s.location.origin())) {
                return true;
            }
            at = self.parent_realm(r);
            steps += 1;
        }
        false
    }
    // Whether navigating realm `realm`'s navigable to `url` is blocked as mixed content (Mixed Content §4.4 "Should
    // fetching request be blocked as mixed content?"): never a top-level one's — a navigation request whose target has
    // no parent is let through — nor to a URL potentially trustworthy (a loopback host's is); a frame's to an http URL,
    // where its settings prohibit mixed security contexts.
    pub(crate) fn mixed_content_navigation(&self, realm: i32, url: &str) -> bool {
        self.parent_realm(realm).is_some()
            && url.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("http:"))
            && !crate::url_ops::potentially_trustworthy_url(url)
            && self.prohibits_mixed_security_contexts(realm)
    }
    // What `WindowClient.navigate(url)` of the client at realm `realm` comes to (Service Workers §4.3): "refused" — a
    // TypeError — a `data:` URL of a top-level traversable, navigated to none (Chrome 159 alike, 2026-12-14); "blocked" one
    // that is mixed content, made of no request, its document left as it was, which resolves with null: HTML's navigate
    // throws nothing for it (its fetch is a network error), so navigate(url) rejects at no step 7.4, and
    // w3c/ServiceWorker#1500 (TPAC 2026) and PR #1867 resolve such a blocked navigation with null — Firefox 162's; Chrome
    // rejects, as WPT client-navigate's "mixed-content iframe" asks, allowlisted (measured 2026-12-11); "opaque" a frame's
    // `data:` URL, whose document is of an opaque origin, no client of the worker's wherever it lands, which is a task later:
    // navigated, and null; else "navigate".
    fn client_navigation(&self, realm: i32, url: &str) -> &'static str {
        if self.mixed_content_navigation(realm, url) {
            return "blocked";
        }
        match url.starts_with("data:") {
            true if self.parent_realm(realm).is_none() => "refused",
            true => "opaque",
            false => "navigate",
        }
    }
    // Where nested realm `realm` sits in the navigable tree as it was made: [the realm of the document its container was in
    // (`parent_realm`, 0 for a top-level one's), how deep that puts it — a top-level one's 0, its frames' 1, … (HTML
    // caps nesting: `MAX_FRAME_DEPTH`) — the navigable it was the active document of (0 for none), whether its document
    // was that navigable's first].
    pub(crate) fn realm_tree(&self, realm: i32) -> (i32, u32, u32, bool) {
        let nav = &self.navigables;
        let mut depth = 0;
        let mut at = realm;
        while let Some(&parent) = nav.parents.get(&at).filter(|_| (depth as usize) < MAX_NESTING) {
            depth += 1;
            at = parent;
        }
        (nav.parents.get(&realm).copied().unwrap_or(0), depth, nav.navigable_ids.get(&realm).copied().unwrap_or(0), nav.firsts.contains(&realm))
    }
    // Whether frame realm `realm`'s document is its navigable's initial about:blank (HTML "is initial about:blank"): the
    // first document it had, about:blank yet — whatever fragment it was navigated to or URL a script gave it.
    pub(crate) fn at_initial_about_blank(&self, realm: i32) -> bool {
        self.navigables.firsts.contains(&realm) && self.realm_state(realm).is_some_and(|s| crate::url_ops::url_matches_about_blank(s.location.href()))
    }
    // …another document in realm `realm` in the place of the one it had: that of a string its `javascript:` `src` came to,
    // of a navigation that keeps its Window, or one a script opens (HTML document open steps: "Set document's is initial
    // about:blank to false").
    pub(crate) fn document_succeeded(&mut self, realm: i32) {
        self.navigables.firsts.remove(&realm);
    }
    // The site a user activated a document of realm `realm`'s child navigable in (`Child::activated_site`), kept — and
    // whether it is realm `realm`'s document's.
    pub(crate) fn note_activated_site(&mut self, realm: i32) {
        let Some(container) = self.live_container(realm) else { return };
        let site = self.document_site(realm);
        if let Some(child) = self.navigables.children.get_mut(&container) {
            child.activated_site = site;
        }
    }
    pub(crate) fn in_activated_site(&self, realm: i32) -> bool {
        let activated = self.live_container(realm).and_then(|c| self.navigables.children.get(&c)).and_then(|c| c.activated_site.as_ref());
        activated.is_some_and(|site| self.document_site(realm).as_ref() == Some(site))
    }
    // The site of realm `realm`'s document's origin (realm_location.rs `site`), none for an opaque one's.
    fn document_site(&self, realm: i32) -> Option<String> {
        self.realm_state(realm).and_then(|s| s.location.known_origin_key()).and_then(crate::realm_location::site)
    }
    // The child navigable of container `container`, by its number (`Child::id`) — none for an element that has none.
    pub(crate) fn child_navigable(&self, container: NodeId) -> Option<u32> {
        self.navigables.children.get(&container).map(|c| c.id)
    }
    // …the realms whose documents navigable `id` had, in the order they were made — those not dropped yet.
    pub(crate) fn navigable_realms(&self, id: u32) -> Vec<i32> {
        let mut realms: Vec<i32> = self.navigables.navigable_ids.iter().filter(|&(_, &n)| n == id).map(|(&r, _)| r).collect();
        realms.sort_unstable();
        realms
    }
    // …and those made in realm `realm`'s document's containers (`parents`), whatever became of their containers since —
    // none disposed already (`discarded`), which a frame's navigation away from it left — and in theirs, …: each after
    // those made in its own, the order they are disposed in.
    pub(crate) fn realms_made_under(&self, realm: i32) -> Vec<i32> {
        let nav = &self.navigables;
        let mut made: FxHashMap<i32, Vec<i32>> = FxHashMap::default();
        for (&r, &p) in &nav.parents {
            if !nav.discarded.contains(&r) {
                made.entry(p).or_default().push(r);
            }
        }
        // (…each document's realms taken in the order they were made, their own before them: a walk that takes the
        // last made first, reversed)
        let mut found = Vec::new();
        let mut stack = vec![(realm, 0)];
        while let Some((at, depth)) = stack.pop() {
            if at != realm {
                found.push(at);
            }
            if depth < MAX_NESTING {
                let mut children = made.remove(&at).unwrap_or_default();
                children.sort_unstable();
                stack.extend(children.into_iter().map(|r| (r, depth + 1)));
            }
        }
        found.reverse();
        found
    }
    // The focus moved into realm `realm`'s document — an element of it, or its viewport: each ancestor's focused area its
    // child navigable's container on the way (HTML "focusing steps"), and, `take_system`, the top-level traversable its
    // window is system focus. Whether that changed the focus chain.
    pub(crate) fn set_focused_realm(&mut self, realm: i32, take_system: bool) -> bool {
        let before = self.focus_chain();
        let nav = &mut self.navigables;
        nav.focused_child.remove(&realm);
        let mut at = realm;
        for _ in 0..MAX_NESTING {
            let Some(&parent) = nav.parents.get(&at) else { break };
            if let Some(&child) = nav.navigable_ids.get(&at) {
                nav.focused_child.insert(parent, child);
            }
            at = parent;
        }
        if !take_system {
            self.refresh_focus_hidden();
            return false;
        }
        self.navigables.system_focus = self.window_key(at);
        self.navigables.system_focus_lost = false;
        let changed = self.focus_chain() != before;
        if changed {
            self.refresh_focus_hidden();
        }
        changed
    }
    // …or out of the top-level traversable altogether, to the user agent's controls (`system_focus_lost`). Whether that
    // changed the focus chain.
    pub(crate) fn lose_system_focus(&mut self) -> bool {
        let changed = !self.navigables.system_focus_lost;
        self.navigables.system_focus_lost = true;
        if changed {
            self.refresh_focus_hidden();
        }
        changed
    }
    // Whether realm `realm`'s document is on its top-level traversable's focus chain: each ancestor's focused area its
    // navigable's container, up to a top-level traversable that has not lost the system focus. (Each window's chain its
    // own: every window the driver shows is focused as a headless browser's tab is — only the one the focus left for the
    // user agent's controls is not.)
    pub(crate) fn on_focus_chain(&self, realm: i32) -> bool {
        let nav = &self.navigables;
        let mut at = realm;
        for _ in 0..MAX_NESTING {
            let Some(&parent) = nav.parents.get(&at) else { break };
            if nav.navigable_ids.get(&at).is_none_or(|id| nav.focused_child.get(&parent) != Some(id)) {
                return false;
            }
            at = parent;
        }
        !(nav.system_focus_lost && self.window_key(at) == nav.system_focus)
    }
    // The realms whose documents have focus (HTML "has focus steps"): the top-level traversable's with system focus — the
    // page's where that window is gone — and down each focused area that is a child navigable's container to its active
    // document; a document whose focused child navigable is gone (its container removed) ends it, its focused area its
    // viewport.
    pub(crate) fn focus_chain(&self) -> Vec<i32> {
        let nav = &self.navigables;
        if nav.system_focus_lost {
            return Vec::new();
        }
        let key = nav.system_focus;
        // (…a window closing keeps it until the close is made and it is discarded — HTML moves no focus at `close()`, which
        // only queues "definitely close"; Chrome 157 keeps it on a pop-up whose close is declined, measured 2026-11-19)
        let top = nav.window_realms.get(&key).copied().filter(|r| nav.windows.contains(r)).unwrap_or(0);
        self.window_focus_chain(top)
    }
    // …and those of the top-level traversable whose document is realm `top`'s as its own documents have them, whether
    // or not it has the system focus: down each focused area that is a child navigable's container.
    pub(crate) fn window_focus_chain(&self, top: i32) -> Vec<i32> {
        let nav = &self.navigables;
        let mut chain = vec![top];
        while let Some(next) = chain.last().and_then(|r| nav.focused_child.get(r)).and_then(|&id| self.navigable_active_realm(id)) {
            if chain.len() > MAX_NESTING {
                break;
            }
            chain.push(next);
        }
        chain
    }
    // The realm of child navigable `id`'s active document, where it has one.
    fn navigable_active_realm(&self, id: u32) -> Option<i32> {
        self.navigables.children.values().find(|c| c.id == id).and_then(|c| c.realm)
    }
    // The realm of the active document of the browsing context realm `realm`'s window is of: its own while its document
    // is fully active, the one a navigation of its frame (`navigable_ids`) or its window (`window_keys`) went on to after
    // — what its Location reads (HTML: a Location's relevant Document is "this Location object's relevant global
    // object's browsing context's active document"). Its own where there is none (`browsing_context_gone` tells a
    // removed frame's from one a navigation above it left).
    pub(crate) fn browsing_context_realm(&self, realm: i32) -> i32 {
        let nav = &self.navigables;
        if nav.fully_active(realm) {
            return realm;
        }
        let next = match nav.navigable_ids.get(&realm) {
            Some(&id) => self.navigable_active_realm(id),
            None => nav.window_keys.get(&realm).and_then(|key| nav.window_realms.get(key)).copied(),
        };
        next.filter(|&r| r != realm && !self.is_dropped(r) && self.realm_state(r).is_some()).unwrap_or(realm)
    }
    // Whether realm `realm`'s window has no browsing context any more (HTML: "set document's browsing context to null", as
    // a document is destroyed): its frame removed, or a frame above it, or its pop-up closed. Walked up from its own: a
    // navigable lost (`lost_navigable`) to its container's document, while that is in a live navigable's; a document a
    // navigation of its frame left to that navigable's container, while there is one (`navigable_ids`), and a pop-up's
    // to the document its window is at now. Not a frame whose container stays in a document its parent's NAVIGATION left,
    // whose navigable goes on: WPT opening-the-input-stream/url.window.js reads its Location as its own ("active but not
    // fully active document"), as Chrome and Firefox do (measured 2026-12-22), though HTML destroys that document too,
    // not being kept in a bfcache. Except below the PAGE's navigation, whose next document takes realm 0 and drops the
    // last one's nodes with its child navigables (one document per realm, CLAUDE.md): a frame of the page's left reads
    // about:blank through a Location a pop-up held of it, as HTML has it.
    pub(crate) fn browsing_context_gone(&self, mut realm: i32) -> bool {
        let nav = &self.navigables;
        for _ in 0..MAX_NESTING {
            let up = if nav.lost_navigable(realm) {
                self.live_container(realm)
            } else if nav.fully_active(realm) {
                return false;
            } else if let Some(&id) = nav.navigable_ids.get(&realm) {
                nav.children.iter().find(|(_, child)| child.id == id).map(|(&container, _)| container)
            } else {
                match nav.window_keys.get(&realm).and_then(|key| nav.window_realms.get(key)) {
                    Some(&now) if now != realm => {
                        realm = now;
                        continue;
                    }
                    _ => return false,
                }
            };
            match up.and_then(|c| self.get(c)) {
                Some(container) => realm = container.realm,
                None => return true,
            }
        }
        true
    }
    // HTML "has focus steps" for `doc` (`document.hasFocus()`): a fully active document on the focus chain — its
    // top-level traversable's system focus taken as had, there being no window manager to give it to another.
    pub(crate) fn has_focus(&self, doc: NodeId) -> bool {
        self.document_fully_active(doc) && self.get(doc).is_some_and(|d| self.focus_chain().contains(&d.realm))
    }
    // …realm `cid`'s document, where it has one (a worker's none).
    pub(crate) fn realm_document(&self, cid: i32) -> Option<NodeId> {
        self.navigables.documents.get(&cid).copied()
    }
    pub(crate) fn set_realm_document(&mut self, cid: i32, doc: NodeId) {
        self.navigables.documents.insert(cid, doc);
    }
    // Realm `cid`'s context disposed: its document has no descendants to search any more (a navigable whose active
    // document it still is keeps it: the realm's window, which no frame builds again, answers none — a frame in a
    // discarded document stays without a browsing context); or (`dropped`) gone with its nodes: what is kept for it goes,
    // and the navigables of the containers among its nodes.
    pub(crate) fn forget_navigables_of(&mut self, cid: i32, dropped: bool) {
        let nav = &mut self.navigables;
        nav.documents.remove(&cid);
        if !dropped {
            nav.discarded.insert(cid);
            self.note_discarded();
            self.note_linked();
        } else {
            nav.discarded.remove(&cid);
            nav.lost.remove(&cid);
            nav.unloading.remove(&cid);
            nav.prompting.remove(&cid);
            nav.windows.retain(|&w| w != cid);
            // (…a window's document, whose window goes with it where it is the one the window is at — not one a
            // navigation of the window replaced: its session history, its opener, what a script did to it)
            if let Some(key) = nav.window_keys.remove(&cid) {
                if nav.window_realms.get(&key) == Some(&cid) {
                    nav.window_realms.remove(&key);
                    nav.window_histories.remove(&key);
                    nav.openers.remove(&key);
                    nav.frame_openers.remove(&key);
                    nav.opened.remove(&key);
                    nav.closed.remove(&key);
                    nav.disowned.remove(&key);
                }
            }
            if let Some(container) = nav.containers.remove(&cid) {
                if let Some(child) = nav.children.get_mut(&container).filter(|c| c.realm == Some(cid)) {
                    child.realm = None;
                }
            }
            nav.tops.remove(&cid);
            nav.parents.remove(&cid);
            nav.navigable_ids.remove(&cid);
            nav.firsts.remove(&cid);
            nav.focused_child.remove(&cid);
            self.note_discarded();
            let dead: Vec<NodeId> = self.navigables.children.keys().copied().filter(|&c| self.get(c).is_none()).collect();
            for container in dead {
                self.navigables.children.remove(&container);
            }
            let nav = &mut self.navigables;
            nav.succeeded.retain(|_, c| nav.children.contains_key(c));
            self.note_linked();
            let gone: Vec<i32> = self.navigables.containers.iter().filter(|&(_, &c)| self.get(c).is_none()).map(|(&r, _)| r).collect();
            for realm in gone {
                self.navigables.containers.remove(&realm);
            }
        }
    }

    // A document's document-tree child navigables' containers (HTML §7.3.1): its HTML `<iframe>`s and `<frame>`s, and
    // the `<object>`s and `<embed>`s that have a content navigable (`holds_navigable`), in its own tree — none in a shadow
    // tree, which `window[n]`, `window.length` and `window.frames` do not count — in the order their navigables were made
    // (`navigable_orders`), up to `limit` of them. That is Chrome's and Firefox's order, over HTML's on purpose ("sorted in
    // tree order": the document-tree child navigables): a frame a page puts before the others, or moves there, is the last
    // (measured 2026-12-24; frame_window_order_spec.rb).
    pub(crate) fn child_navigable_containers(&self, doc: NodeId, limit: usize) -> Vec<NodeId> {
        let mut found: Vec<(u64, NodeId)> = self.navigable_orders().filter(|&(_, c)| self.get(c).is_some_and(|n| self.holds_navigable(c, n)) && self.root_of(c) == doc).collect();
        found.sort_unstable_by_key(|&(order, _)| order);
        found.into_iter().take(limit).map(|(_, c)| c).collect()
    }

    // The navigable a target name chooses from realm `current`'s (HTML "find a navigable by target name", its order the
    // UA's — Chrome's, FrameTree::FindFrameForNavigation): the current navigable and its descendants first, then the rest
    // of its top-level traversable's, each before its own — a document's child navigables in the order they were made
    // (`navigable_orders`: Chrome, Firefox), one in a shadow tree too (Chrome finds it). One of the rest a sandboxed
    // document may not navigate ("allowed by sandboxing to navigate": with the sandboxed navigation browsing context flag,
    // its own navigable and its descendants alone, and its top-level traversable where its sandboxing lets it navigate
    // that — `allow-top-navigation`, or `…-by-user-activation` with its window's transient activation) — Chrome leaves
    // it as it was; and a frame it is no origin to navigate (`origin_reaches`) is none it finds, over HTML on purpose, which
    // has the first of the name chosen whatever its origin: Chrome and Firefox go on to the next of the name, or open a
    // new window (measured 2026-12-24; cross_origin_frame_navigation_spec.rb).
    // Then the other top-level traversables of its browsing context group, each with its tree: the page's
    // window and the windows its script opened in this isolate (Chrome: `open('', name)` twice is one window), none of
    // which a document sandboxed against navigation may navigate.
    pub(crate) fn find_navigable(&self, current: i32, name: &[u16]) -> Chosen {
        if name.is_empty() {
            return Chosen::None;
        }
        let own = self.live_container(current).and_then(|c| self.get(c).map(|n| (n.realm, c)));
        if let Some(found) = self.find_in(current, own, name, &|_| true) {
            return found;
        }
        // (…whether the document may navigate a frame, for its origin — one with no document yet by its container's)
        let reached = |found: &Chosen| match *found {
            Chosen::Frame(frame, (parent, _)) => Some(self.origin_reaches(current, frame.unwrap_or(parent))),
            _ => None,
        };
        let mut top = current;
        while let Some(parent) = self.live_container(top).and_then(|c| self.get(c)).map(|n| n.realm) {
            top = parent;
        }
        if top != current {
            match self.find_in(top, None, name, &|found| reached(found).unwrap_or(true)) {
                None => {}
                Some(Chosen::TopLevel(_)) if self.top_navigation_allowed(current) => return Chosen::TopLevel(top),
                Some(found) if !self.sandboxed(current, crate::sandbox::NAVIGATION) => return found,
                Some(_) => return Chosen::Blocked,
            }
        }
        // (…one a document sandboxed against navigation may not navigate is none it finds — a new window then, Chrome — but
        // the window it made itself, whose permitted sandboxed navigator it is; and none it is not familiar with, judged
        // against the navigable the name finds: a cross-origin popup's link naming its opener opens a new window, Firefox
        // — Chrome navigates the opener, a Blink departure from the rules — and a page's naming a frame of another origin
        // in a pop-up it opened does too, the pop-up's own document of another origin as well: WPT
        // targeting-cross-origin-nested-browsing-contexts.html)
        let sandboxed = self.sandboxed(current, crate::sandbox::NAVIGATION);
        // (…each navigable of a window judged by itself, as the search goes on past one it is not familiar with to the next
        // of the name — a frame by its own document, not its window's)
        // (…none closing: its `close()` takes it out of every lookup by name at once, its discard a task later)
        // (…and none of another browsing context group: HTML's search is of the group's set — a pop-up whose opener's page
        // left the group for another, a cross-origin opener policy's switch, is no window that page's names find, nor it
        // the page's)
        let group = |r: i32| self.realm_state(r).map(|s| &s.location.group.0);
        let windows = std::iter::once(0)
            .chain(self.navigables.windows.iter().copied())
            .filter(|&w| w != top && !self.is_dropped(w) && !self.navigables.closed.contains(&self.window_key(w)) && group(w) == group(top));
        let reachable = |w: i32| !sandboxed || self.opener_now(self.window_key(w)) == Some(current);
        let familiar = |found: &Chosen| match *found {
            Chosen::TopLevel(window) => self.familiar_with(current, window, 0),
            _ => reached(found) == Some(true),
        };
        for window in windows.filter(|&w| reachable(w)) {
            match self.find_in(window, None, name, &familiar) {
                Some(Chosen::TopLevel(_)) => return Chosen::Window(window),
                Some(found) => return found,
                None => continue,
            }
        }
        Chosen::None
    }
    // Realm `source`'s document's navigation of realm `target`'s navigable to `url` (absolute): "refused" where it may not
    // navigate it (`navigation_allowed`, asked where `check_allowed`: another window's `location` set — a SecurityError
    // its caller throws), "ignored" for a `javascript:` URL across origins (HTML "navigate to a javascript: URL": the
    // initiator origin same origin-domain with the target's document — a `document.domain` write may make two origins
    // so, or no longer so: realm_location.rs `same_origin_domain`), "ignored" too by a document no longer fully active
    // (its frame removed: Chrome's `Location::SetLocation`, Firefox), else "navigate".
    pub(crate) fn navigation_verdict(&self, source: i32, target: i32, url: &str, check_allowed: bool) -> &'static str {
        if !self.navigables.fully_active(source) {
            return "ignored";
        }
        if check_allowed && (!self.navigation_allowed(source, target) || self.origin_navigation_refused(source, target, url, true)) {
            return "refused";
        }
        let javascript = url.get(..11).is_some_and(|scheme| scheme.eq_ignore_ascii_case("javascript:"));
        if javascript && !self.realms_same_origin_domain(source, target) { "ignored" } else { "navigate" }
    }
    // Whether `url` is a local file's, which a document of realm `source` that is none navigates nowhere: Chrome 159 and Firefox
    // 162, with no event told of it, where HTML makes it a network error's document. (…an about:blank or about:srcdoc document
    // one where its creator's is: its fallback base URL's)
    pub(crate) fn local_file_refused(&mut self, source: i32, url: &str) -> bool {
        let of_file = |arena: &mut Self| arena.realm_document(source).is_some_and(|doc| arena.document_url(doc, true).starts_with("file:"));
        url.starts_with("file:") && !self.enter_known(source).is_some_and(of_file)
    }
    // Whether a navigation of realm `target`'s navigable to `url` (absolute) with history handling "auto" replaces its active
    // session history entry, made by realm `source`'s document — none the user's (HTML "navigate": "If url equals navigable's
    // active document's URL, and either userInvolvement is "browser UI" or initiatorOriginSnapshot is same origin with
    // navigable's active document's origin, then set historyHandling to "replace""): a link to the page it is on,
    // `location.href = location.href`, a visit of its URL. Chrome 159 and Firefox 162 alike, but for a form's POST, which
    // both push where the text would replace. A GET form's to its document's URL Firefox replaces, as the text says, and
    // Chrome pushes.
    pub(crate) fn navigates_in_place(&self, source: Option<i32>, target: i32, url: &str) -> bool {
        self.realm_state(target).is_some_and(|s| s.location.href() == url) && source.is_none_or(|source| self.same_origin(source, target))
    }
    // HTML "familiar with": whether realm `a`'s browsing context is familiar with realm `b`'s — their documents of one
    // origin; `a`'s top-level traversable `b`; `b` an auxiliary one (a window `window.open` made) whose opener `a` is
    // familiar with; or `b` a frame an ancestor of which has a document of `a`'s origin.
    fn familiar_with(&self, a: i32, b: i32, depth: u8) -> bool {
        if self.same_origin(a, b) || self.top_level_realm(a) == b || self.ancestor_realms(b).iter().any(|&r| self.same_origin(a, r)) {
            return true;
        }
        depth < 8 && self.window_opener(self.window_key(b)).is_some_and(|opener| self.familiar_with(a, opener, depth + 1))
    }
    // Whether realms `a`'s and `b`'s documents are of one origin — by their keys, as far as they are known
    // (`RealmLocation::known_origin_key`, none made: a realm that shares an opaque origin was given its key as it did, so
    // an opaque one with none is no other's).
    fn same_origin(&self, a: i32, b: i32) -> bool {
        let key = |r: i32| self.realm_state(r).and_then(|s| s.location.known_origin_key());
        a == b || key(a).is_some_and(|k| key(b) == Some(k))
    }
    // Whether realm `current`'s document may navigate its top-level traversable ("allowed by sandboxing to navigate"): as
    // its window's transient activation lets it — without one, where its sandboxing has no sandboxed top-level
    // navigation without user activation flag; with one, no such flag with user activation.
    fn top_navigation_allowed(&self, current: i32) -> bool {
        use crate::sandbox::{TOP_LEVEL_NAVIGATION, TOP_LEVEL_NAVIGATION_BY_USER_ACTIVATION};
        let flag = if self.transiently_activated(current) { TOP_LEVEL_NAVIGATION_BY_USER_ACTIVATION } else { TOP_LEVEL_NAVIGATION };
        !self.sandboxed(current, flag)
    }
    // HTML "allowed by sandboxing to navigate": whether realm `source`'s document may navigate realm `target`'s navigable —
    // its own or a descendant's always; its own top-level traversable as `top_navigation_allowed` lets it; any other one
    // where its sandboxing has no sandboxed navigation browsing context flag — a top-level one it opened itself, whose one
    // permitted sandboxed navigator it is, all the same.
    pub(crate) fn navigation_allowed(&self, source: i32, target: i32) -> bool {
        if source == target || self.ancestor_realms(target).contains(&source) {
            return true;
        }
        let top_level = self.live_container(target).is_none();
        if top_level && self.ancestor_realms(source).contains(&target) {
            return self.top_navigation_allowed(source);
        }
        !self.sandboxed(source, crate::sandbox::NAVIGATION) || (top_level && self.opener_now(self.window_key(target)) == Some(source))
    }
    // Whether realm `source`'s document is of the origin, or origin-domain, of realm `target`'s or of one above it — itself or
    // an ancestor of it among them.
    fn origin_reaches(&self, source: i32, target: i32) -> bool {
        std::iter::once(target).chain(self.ancestor_realms(target)).any(|r| self.same_origin(source, r) || self.realms_same_origin_domain(source, r))
    }
    // Whether realm `source`'s document's navigation of realm `target`'s navigable — a frame's, or the top-level one above its
    // own — to `url` is one Chrome and Firefox refuse for its origin, though its sandboxing has nothing against it —
    // `by_location` where it is a write of that window's `location`, not a hyperlink's, a form's or `window.open`'s. Over HTML
    // on purpose, whose "allowed by sandboxing to navigate" is all it asks ("If source's active document's active sandboxing
    // flag set does not have its sandboxed navigation browsing context flag set, then return true"): the user ruled for the
    // engines (2026-12-24). Where the two differ, HTML's answer — allowed — stands. Measured 2026-12-24
    // (ancestor_navigation_spec.rb, cross_origin_frame_navigation_spec.rb):
    // - of a document of the origin of the target's, or of one above it (`origin_reaches`): never refused;
    // - of the top-level traversable above it: refused a document no user has activated — Firefox asks for transient
    //   activation, Chrome for any (`ever_activated`) — unless it goes to the top-level document's own origin or registrable
    //   domain, which Chrome lets through, or that origin sandboxed it, with `allow-top-navigation`: a frame of another origin
    //   grants its own frames nothing by the attribute, nor a document itself by its Content-Security-Policy's `sandbox`;
    // - of a frame, wherever it is — above it, beside it, in another window: refused through its `location`, activated or
    //   not, and its parent's by `_parent` without transient activation (with it Firefox allows it, Chrome does not); a name
    //   finds none such (`find_navigable`);
    // - and a `javascript:` URL, which navigates nowhere across origins, is ignored, as Firefox and HTML have it.
    pub(crate) fn origin_navigation_refused(&self, source: i32, target: i32, url: &str, by_location: bool) -> bool {
        let frame = self.live_container(target).is_some();
        if !(frame || self.ancestor_realms(source).contains(&target)) || crate::url_ops::is_javascript_url(url) || self.origin_reaches(source, target) {
            return false;
        }
        if frame {
            return by_location || !self.transiently_activated(source);
        }
        let top = self.realm_state(target).and_then(|s| s.location.known_origin_key());
        !self.sandboxed(source, crate::sandbox::BY_TOP_LEVEL_ORIGIN)
            && !self.ever_activated(source)
            && !top.is_some_and(|origin| crate::realm_location::same_origin_or_domain(url, origin))
    }
    // Whether realm `realm`'s document is of the origin of its top-level traversable's, or is that one.
    pub(crate) fn of_top_level_origin(&self, realm: i32) -> bool {
        self.ancestor_realms(realm).last().is_none_or(|&top| self.same_origin(realm, top))
    }
    // HTML "allowed to download": whether a navigation realm `source`'s document makes (none: the driver's) to a response
    // that is a download may save it — refused where its sandboxing, or the target's, has the sandboxed downloads flag:
    // the target a frame realm `target`'s navigable (none: a top-level one), whose flags are those its document would be
    // made with (its container's `sandbox` attribute as the navigation began — `begun`, where the navigation carries it,
    // else as `frame_target` has it — with its container document's flags).
    pub(crate) fn download_allowed(&self, source: Option<i32>, target: Option<i32>, begun: Option<Option<&str>>) -> bool {
        let flags = |realm: i32| self.realm_state(realm).map_or(0, |s| s.location.sandbox);
        let target = match target.and_then(|t| self.live_container(t)) {
            Some(c) => {
                let around = self.get(c).map_or(0, |n| flags(n.realm));
                let attribute = begun.map_or_else(|| self.frame_target(c).sandbox, |b| b.map(str::to_owned));
                around | crate::sandbox::sandboxing(None, attribute.as_deref())
            }
            // (…a frame with no document yet — its first navigation's — sandboxed by the attribute it began with, the
            // document holding its container the source)
            None => begun.flatten().map_or(0, |a| crate::sandbox::sandboxing(None, Some(a))),
        };
        (source.map_or(0, flags) | target) & crate::sandbox::DOWNLOADS == 0
    }
    // The realm whose navigable `_top` or `_parent` (`keyword`) chooses from realm `current`'s, where its document may
    // navigate it ("allowed by sandboxing to navigate": its own and its descendants alone where its sandboxing has the
    // sandboxed navigation browsing context flag, its top-level traversable as `top_navigation_allowed` lets it) — None
    // where it may not; its own for a top-level one's, whose top and parent it is.
    pub(crate) fn keyword_navigable(&self, current: i32, keyword: u32) -> Option<i32> {
        let parent = self.live_container(current).and_then(|c| self.get(c)).map(|n| n.realm);
        let chosen = match (keyword, parent) {
            (_, None) => return Some(current),
            (TARGET_TOP, Some(_)) => self.top_level_realm(current),
            (_, Some(parent)) => parent,
        };
        let top = chosen == self.top_level_realm(current);
        let allowed = !self.sandboxed(current, crate::sandbox::NAVIGATION) || (top && self.top_navigation_allowed(current));
        allowed.then_some(chosen)
    }
    // Whether the navigable target name `target` chooses from realm `current`'s is a NEW one its document may not make
    // ("the rules for choosing a navigable": with the sandboxed auxiliary navigation browsing context flag — no
    // `allow-popups` — none is chosen): `_blank`, or a name no navigable it may find has.
    pub(crate) fn auxiliary_refused(&self, current: i32, target: &[u16]) -> bool {
        self.sandboxed(current, crate::sandbox::AUXILIARY_NAVIGATION) && self.choose_navigable(current, target) == Choice::New
    }
    // What the target `target` of a hyperlink or a form chooses from realm `current`'s navigable, by the rules an `open()`
    // shares (`choose_by_name`) — a new one none while a document of the agent is being unloaded, or asked whether it may
    // be (`terminating`): the window open steps say so of `open()` alone, and Chrome and Firefox open none for a link
    // clicked in an `unload` handler either (rvw `W02`; in `pagehide` they part).
    pub(crate) fn choose_navigable(&self, current: i32, target: &[u16]) -> Choice {
        let choice = self.choose_by_name(current, target);
        if choice == Choice::New && self.terminating() { Choice::Blocked } else { choice }
    }
    // HTML "the rules for choosing a navigable" for the navigable target name or keyword `target` (`Choice`): the one a
    // keyword names where its document may navigate it (`keyword_navigable`), else the one `find_navigable` finds.
    fn choose_by_name(&self, current: i32, target: &[u16]) -> Choice {
        let keyword = target_keyword(&String::from_utf16_lossy(target));
        match keyword {
            TARGET_SELF => Choice::Current,
            TARGET_BLANK => Choice::New,
            TARGET_TOP | TARGET_PARENT => match self.keyword_navigable(current, keyword) {
                None => Choice::Blocked,
                Some(r) => self.live_container(r).map_or(Choice::TopLevel(r), Choice::Frame),
            },
            _ => match self.find_navigable(current, target) {
                Chosen::None => Choice::New,
                Chosen::Blocked => Choice::Blocked,
                Chosen::Window(w) => Choice::Window(w),
                Chosen::Frame(_, (_, container)) => Choice::Frame(container),
                Chosen::TopLevel(r) => Choice::TopLevel(r),
            },
        }
    }
    // …the realm the active document of the navigable `choice` names is in, from realm `current`'s — none for a new one,
    // none chosen, or a frame's with no document yet.
    pub(crate) fn chosen_realm(&self, current: i32, choice: Choice) -> Option<i32> {
        match choice {
            Choice::Current => Some(current),
            Choice::Frame(container) => self.frame_realm(container),
            Choice::TopLevel(r) | Choice::Window(r) => Some(r),
            Choice::New | Choice::Blocked => None,
        }
    }
    // Where a hyperlink followed in realm `current`'s document — the link in realm `link_realm`'s — with the target
    // `target` goes (`LinkRoute`): a name's frame first (the page's own name as `_top`), then the sandbox's popup
    // refusal, then the keyword's navigable.
    pub(crate) fn link_route(&self, current: i32, link_realm: i32, mut target: Vec<u16>) -> LinkRoute {
        let nested = self.live_container(current).is_some();
        let window = self.realm_state(current).is_some_and(|s| s.identity.is_window());
        let mut keyword = target_keyword(&String::from_utf16_lossy(&target));
        if keyword == TARGET_NAME {
            match self.find_navigable(current, &target) {
                Chosen::Blocked => return LinkRoute::None,
                Chosen::Frame(Some(realm), _) => return LinkRoute::Frame(realm),
                Chosen::Frame(None, (parent, container)) => return LinkRoute::Unbuilt(parent, container),
                Chosen::TopLevel(_) => {
                    target = "_top".encode_utf16().collect();
                    keyword = TARGET_TOP;
                }
                // (…another top-level traversable a name found — a window `window.open` made in this isolate, or the page
                // from one — navigated as `window.open` navigates it: its own plan's)
                Chosen::Window(w) => return LinkRoute::Navigate(w),
                Chosen::None => {}
            }
        }
        if self.auxiliary_refused(link_realm, &target) {
            return LinkRoute::Refused;
        }
        match keyword {
            // (…a new one none where none may be chosen now: `choose_navigable`)
            TARGET_NAME | TARGET_BLANK if self.choose_navigable(current, &target) == Choice::Blocked => LinkRoute::None,
            // (…the page's too, the window made as the link is followed, as `open()` makes one: HTML "follow the
            // hyperlink" chooses the navigable — a new one made there — before it navigates it. Left to a plan the host
            // took once the click's script was done, three links clicked in one task opened one window, and one clicked
            // before an `open()` navigated its window after that one's: Chrome and Firefox, rvw `R11`, `R13`)
            TARGET_NAME | TARGET_BLANK => LinkRoute::Auxiliary(if keyword == TARGET_BLANK { Vec::new() } else { target }),
            TARGET_SELF if nested || window => LinkRoute::Navigate(current),
            TARGET_TOP | TARGET_PARENT if nested => self.keyword_navigable(current, keyword).map_or(LinkRoute::None, LinkRoute::Navigate),
            _ => LinkRoute::Plan(target),
        }
    }
    // Whether realm `realm`'s window is the isolate's page, the top-level window the host made it for, not one `window.open`
    // made in it nor a frame's.
    fn page_window(&self, realm: i32) -> bool {
        self.window_key(realm) == 0 && self.top_level_realm(realm) == realm
    }
    // Whether realm `cid`'s document is the page's: a top-level one's that no `window.open` made.
    pub(crate) fn is_page(&self, cid: i32) -> bool {
        self.top_level_realm(cid) == cid && !self.realm_state(cid).is_some_and(|s| s.identity.is_window())
    }
    // Whether the navigable target `target` chooses from realm `current`'s is its own: `_self`, a top-level one's `_top`
    // or `_parent`, its own name.
    pub(crate) fn targets_own(&self, current: i32, target: &[u16]) -> bool {
        match self.choose_navigable(current, target) {
            Choice::Current => true,
            Choice::TopLevel(r) => r == current,
            Choice::Frame(container) => self.frame_realm(container) == Some(current),
            Choice::Window(_) | Choice::New | Choice::Blocked => false,
        }
    }
    // Where `window.open(url, target)` called in realm `current` goes (`OpenRoute`; HTML "window open steps": an empty
    // target `_blank`, where a link's is its own navigable) — by `window_open`, which asks whether it may open any.
    pub(crate) fn open_route(&self, current: i32, target: &[u16]) -> OpenRoute {
        let blank: Vec<u16>;
        let target = if target.is_empty() {
            blank = "_blank".encode_utf16().collect();
            &blank
        } else {
            target
        };
        // (…this realm's `parent` for `_parent`, and for a name its parent's navigable has)
        let parent_realm = self.live_container(current).and_then(|c| self.get(c)).map(|n| n.realm);
        let parent = target_keyword(&String::from_utf16_lossy(target)) == TARGET_PARENT;
        match self.choose_by_name(current, target) {
            Choice::Current => OpenRoute::Own,
            Choice::TopLevel(r) | Choice::Window(r) if r == current => OpenRoute::Own,
            Choice::Frame(c) if self.frame_realm(c) == Some(current) => OpenRoute::Own,
            Choice::TopLevel(r) => OpenRoute::Navigable(Some(r), if parent { OpenWindow::Parent } else { OpenWindow::Top }),
            Choice::Frame(c) if parent || (self.frame_realm(c).is_some() && self.frame_realm(c) == parent_realm) => {
                OpenRoute::Navigable(self.frame_realm(c), OpenWindow::Parent)
            }
            Choice::Frame(c) => OpenRoute::Navigable(self.frame_realm(c), OpenWindow::Container(c)),
            Choice::Window(w) => OpenRoute::Navigable(Some(w), OpenWindow::Window),
            Choice::Blocked => OpenRoute::None,
            // (…the choice a new one already: refused where its sandbox lets it make none)
            Choice::New if self.sandboxed(current, crate::sandbox::AUXILIARY_NAVIGATION) => OpenRoute::Refused,
            Choice::New if target_keyword(&String::from_utf16_lossy(target)) == TARGET_BLANK => OpenRoute::New(Vec::new()),
            Choice::New => OpenRoute::New(target.to_vec()),
        }
    }
    // Whether a new top-level traversable may be chosen from realm `current`'s navigable (HTML "the rules for choosing a
    // navigable": "If currentNavigable's active window does not have transient activation and the user agent has been
    // configured to not show popups (i.e., the user agent has a 'popup blocker' enabled)", none is — as Chrome and
    // Firefox both ship it: a script's `window.open`, its `click()` of a `target=_blank` link, its `submit()` of such a
    // form, each opens nothing without one, measured 2026-12-08) — `activated` whether that window had it as it chose;
    // the session's say whether it blocks any (the driver's `popup_blocking:`). One chosen consumes the user activation
    // of that window ("consume user activation"), so a second in the same gesture is refused.
    pub(crate) fn popup_allowed(&mut self, current: i32, activated: bool) -> bool {
        if !activated && !self.popups_allowed {
            return false;
        }
        self.consume_activation(current);
        true
    }
    // The new window realm `current`'s document opens for `url` (absolute; '' for none) under the target name `name`,
    // with its opener where `opener` (HTML "the rules for choosing a navigable", "get an element's noopener", the window
    // open steps' `noopener`): without it all the same for a `blob:` URL of another storage partition than its own
    // (File API: a cross-partition blob URL navigation is `noopener`), and from a document of another origin than its
    // top-level one's under a same-origin opener policy ("Set noopener to true. Set name to "_blank"": a window of no
    // name; coop.rs `isolates_opener`) — and sandboxed as its document is, where that propagates to the windows it
    // opens.
    pub(crate) fn new_window(&mut self, current: i32, url: &str, name: Vec<u16>, opener: bool) -> NewWindow {
        let sandbox = crate::sandbox::popup_flags(self.realm_state(current).map_or(0, |s| s.location.sandbox));
        let cross_partition = opener && url.starts_with("blob:") && {
            let site = self.blob_window.and_then(|w| crate::blob_registry::site_of(w, &crate::blob_urls::entry_key(url)));
            !crate::blob_rules::same_partition(self, current, site.as_deref())
        };
        let opener = opener && !cross_partition;
        let top = self.top_level_realm(current);
        if opener && crate::coop::isolates_opener(crate::session_history::opener_policy_of(crate::session_history::traversable_id_of(self, current)), self.same_origin(current, top)) {
            return NewWindow { opener: false, name: Vec::new(), sandbox };
        }
        NewWindow { opener, name, sandbox }
    }
    // …among `realm`'s navigable (`container`'s, or a top-level one) and its descendants, each before its own: the first
    // of the name that `accept` takes.
    fn find_in(&self, realm: i32, container: Option<(i32, NodeId)>, name: &[u16], accept: &dyn Fn(&Chosen) -> bool) -> Option<Chosen> {
        let own = container.map_or(Chosen::TopLevel(realm), |c| Chosen::Frame(Some(realm), c));
        if *self.window_name(realm) == *name && accept(&own) {
            return Some(own);
        }
        let doc = *self.navigables.documents.get(&realm)?;
        let mut frames = self.leaving_elements(doc, true);
        frames.sort_by_key(|&frame| self.navigable_order(frame).unwrap_or(u64::MAX));
        for frame in frames {
            let found = match self.frame_realm(frame) {
                Some(r) => self.find_in(r, Some((realm, frame)), name, accept),
                None => {
                    let unbuilt = Chosen::Frame(None, (realm, frame));
                    (self.get(frame).is_some_and(|n| self.target_name_is(frame, n, name)) && accept(&unbuilt)).then_some(unbuilt)
                }
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    // Whether realm `realm`'s environment is a secure context (HTML "is a secure context"), by its top-level creation URL
    // (`url_ops::secure_top_level`) — a worker's as it was made.
    pub(crate) fn secure_context(&self, realm: i32) -> bool {
        if let Some(secure) = self.realm_state(realm).and_then(|s| s.location.worker_secure) {
            return secure;
        }
        self.top_level_creation_url(realm).is_some_and(|url| crate::url_ops::secure_top_level(&url, self.loopback_stand_in(realm)))
    }
    // …and whether the default host stands for the loopback one in it (url_ops.rs `secure_top_level`): its session's to say, a
    // worker's its being a secure context.
    pub(crate) fn loopback_stand_in(&self, realm: i32) -> bool {
        if let Some(secure) = self.realm_state(realm).and_then(|s| s.location.worker_secure) {
            return secure;
        }
        crate::session_history::loopback_stand_in_of(crate::session_history::traversable_id_of(self, self.top_level_realm(realm)))
    }
    // …that URL: the one its top-level traversable's document is at, or, its initial about:blank, its creator's.
    fn top_level_creation_url(&self, realm: i32) -> Option<String> {
        let top = self.top_level_realm(realm);
        crate::session_history::creation_url_of(crate::session_history::traversable_id_of(self, top)).or_else(|| self.realm_state(top).map(|s| s.location.href().to_owned()))
    }
    // Whether a service worker may control a navigation of the navigable `container` frames — realm `realm`'s own where
    // none: where the environment it makes is a secure context (HTML §8.1.3.5, its top-level creation URL's — the top-
    // level traversable's document's: `url_ops::secure_top_level`) and its document's origin is no opaque one a sandbox
    // makes it — the container's own `sandbox` attribute, or the sandboxing of the document it is in, which every frame
    // of its takes on (`RealmLocation::sandbox`: its containers' and a CSP `sandbox` too) — (Service Workers' "Match
    // Service Worker Registration" finds none for an opaque origin: a sandboxed frame without `allow-same-origin` is
    // uncontrolled).
    pub(crate) fn sw_may_control_navigation(&self, realm: i32, container: Option<NodeId>) -> bool {
        // (…the document the frame is in, for a frame's — its own realm's container's for a realm's own navigation)
        let frame = container.or_else(|| self.live_container(realm)).and_then(|c| self.get(c));
        let around = frame.map(|n| n.realm);
        let own = container.or_else(|| self.live_container(realm)).and_then(|c| self.frame_target(c).sandbox);
        if !self.secure_context(around.unwrap_or(realm)) {
            return false;
        }
        let inherited = around.and_then(|r| self.realm_state(r)).map_or(0, |s| s.location.sandbox);
        (inherited | crate::sandbox::sandboxing(None, own.as_deref())) & crate::sandbox::ORIGIN == 0
    }
}

// __dom.secureContext() -> `secure_context` of the calling realm.
fn secure_context_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(crate::dom::dom(scope).arena.secure_context(cid));
}
// __dom.swMayControlNavigation(container) -> `sw_may_control_navigation` of the frame `container`, or (null) of the
// calling realm's own navigable.
fn sw_may_control_navigation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let container = crate::node_handle::nid_of(scope, args.get(0));
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(crate::dom::dom(scope).arena.sw_may_control_navigation(cid, container));
}

// The keyword a navigable target name is, ASCII case-insensitively (HTML "valid navigable target name or keyword"): the
// current navigable for '' and `_self`, its top-level traversable, its parent, a new one for `_blank` — and a name, any
// other, which "the rules for choosing a navigable" find one by.
pub(crate) const TARGET_NAME: u32 = 0;
pub(crate) const TARGET_SELF: u32 = 1;
pub(crate) const TARGET_TOP: u32 = 2;
pub(crate) const TARGET_PARENT: u32 = 3;
pub(crate) const TARGET_BLANK: u32 = 4;
pub(crate) fn target_keyword(target: &str) -> u32 {
    match target {
        "" => TARGET_SELF,
        t if t.eq_ignore_ascii_case("_self") => TARGET_SELF,
        t if t.eq_ignore_ascii_case("_top") => TARGET_TOP,
        t if t.eq_ignore_ascii_case("_parent") => TARGET_PARENT,
        t if t.eq_ignore_ascii_case("_blank") => TARGET_BLANK,
        _ => TARGET_NAME,
    }
}
// The window open steps' features (HTML §7.2.2.1): `features` tokenized ("tokenize the features") — a name and a value
// each, ASCII-lowercased, between feature separators (ASCII whitespace, `=` and `,`), a later one of a name replacing
// the earlier, a legacy alias its feature's name ("normalize a feature name") — and what it sets: OPEN_NOOPENER where `noopener` is set or `noreferrer` is, which implies it,
// OPEN_NOREFERRER where `noreferrer` is ("check if a window feature is set": its value parsed as a boolean feature).
pub(crate) const OPEN_NOOPENER: u32 = 1;
pub(crate) const OPEN_NOREFERRER: u32 = 2;
fn tokenize_features(features: &str) -> HashMap<String, String> {
    let separator = |c: char| c.is_ascii_whitespace() || c == '=' || c == ',';
    let mut tokens = HashMap::new();
    let mut rest = features;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(separator);
        let end = rest.find(separator).unwrap_or(rest.len());
        let name = match rest[..end].to_ascii_lowercase().as_str() {
            "screenx" => "left",
            "screeny" => "top",
            "innerwidth" => "width",
            "innerheight" => "height",
            name => name,
        }
        .to_owned();
        rest = &rest[end..];
        // (…the separators up to its `=`, one that is no separator or a `,` ending its name's: a name with no value)
        let to_eq = rest.find(|c: char| c == '=' || c == ',' || !separator(c)).unwrap_or(rest.len());
        rest = &rest[to_eq..];
        let mut value = String::new();
        if rest.starts_with('=') {
            let skip = rest.find(|c: char| c == ',' || !separator(c)).unwrap_or(rest.len());
            rest = &rest[skip..];
            if !rest.starts_with(',') {
                let end = rest.find(separator).unwrap_or(rest.len());
                value = rest[..end].to_ascii_lowercase();
                rest = &rest[end..];
            }
        }
        if !name.is_empty() {
            tokens.insert(name, value);
        }
    }
    tokens
}
// ("parse a boolean feature": an empty value, `yes` or `true` set, else an integer's other than 0 — none that is no integer)
fn feature_set(tokens: &HashMap<String, String>, name: &str) -> bool {
    tokens.get(name).is_some_and(|v| v.is_empty() || v == "yes" || v == "true" || crate::validity::parse_html_integer(v).is_some_and(|n| n != 0))
}
#[cfg(test)]
pub(crate) fn open_features(features: &str) -> u32 {
    features_set(&tokenize_features(features))
}
fn features_set(tokens: &HashMap<String, String>) -> u32 {
    let noreferrer = feature_set(tokens, "noreferrer");
    if noreferrer {
        OPEN_NOOPENER | OPEN_NOREFERRER
    } else if feature_set(tokens, "noopener") {
        OPEN_NOOPENER
    } else {
        0
    }
}
// The size a new window's content area is asked for (CSSOM View "set up browsing context features"): each dimension
// `width`, `height` parsed as an integer — "If this is an error, set x to 0" — and the
// window resized by it only "If x is not 0" (a value at least 100: "clamped to … a minimum of 100"): one left out, 0 or no
// integer keeps the user agent's default (Firefox, `width=500` alone: 500 × its default height). None for neither.
fn features_size(tokens: &HashMap<String, String>) -> Option<(Option<u32>, Option<u32>)> {
    let dimension = |name| Some(feature_integer(tokens, name)).filter(|&n| n != 0).map(|n| n.clamp(100, i64::from(u32::MAX)) as u32);
    let size = (dimension("width"), dimension("height"));
    (size.0.is_some() || size.1.is_some()).then_some(size)
}
// …and the position of its window: the one asked for — the screen's corner where a coordinate is left out or no integer —
// its own corner kept on the screen (CSSOM View: "Optionally, clamp x in a user-agent-defined manner so that the window
// does not move outside the Web-exposed available screen area"; Chrome 159 and Firefox 162 keep all of it there, which
// on a screen as small as this one would move what WPT open-features-non-integer-* asks for).
fn features_position(tokens: &HashMap<String, String>) -> [i32; 2] {
    [("left", 0), ("top", 1)].map(|(name, axis)| feature_integer(tokens, name).clamp(0, crate::viewport::SCREEN[axis] as i64 - 1) as i32)
}
fn feature_integer(tokens: &HashMap<String, String>, name: &str) -> i64 {
    tokens.get(name).and_then(|v| crate::validity::parse_html_integer(v)).unwrap_or(0)
}
// Whether the features ask for a popup window ("check if a popup window is requested"): `popup` as it says, else any
// feature given (`noopener` and `noreferrer` are none of them) but for those that ask for all of a browser's interface.
fn popup_requested(tokens: &HashMap<String, String>) -> bool {
    if tokens.keys().all(|name| name == "noopener" || name == "noreferrer") {
        return false;
    }
    if tokens.contains_key("popup") {
        return feature_set(tokens, "popup");
    }
    let set = |name| feature_set(tokens, name);
    let resizable = !tokens.contains_key("resizable") || set("resizable");
    !((set("location") || set("toolbar")) && set("menubar") && resizable && set("scrollbars") && set("status"))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "browsingContextDiscarded", browsing_context_discarded);
    crate::dom::register(scope, ns, "documentFullyActive", document_fully_active);
    crate::dom::register(scope, ns, "neuterRealm", neuter_realm);
    crate::dom::register(scope, ns, "windowName", window_name);
    crate::dom::register(scope, ns, "setWindowName", set_window_name);
    crate::dom::register(scope, ns, "setFrameRealm", set_frame_realm);
    crate::dom::register(scope, ns, "frameRealm", frame_realm);
    crate::dom::register(scope, ns, "realmTree", realm_tree);
    crate::dom::register(scope, ns, "clientNavigation", client_navigation_op);
    crate::dom::register(scope, ns, "focusChain", focus_chain);
    crate::dom::register(scope, ns, "hasFocus", has_focus);
    crate::dom::register(scope, ns, "navigableRealms", navigable_realms);
    crate::dom::register(scope, ns, "realmsMadeUnder", realms_made_under);
    crate::dom::register(scope, ns, "discardedRealmList", discarded_realm_list);
    crate::dom::register(scope, ns, "frameContainer", frame_container);
    crate::dom::register(scope, ns, "nested", nested);
    crate::dom::register(scope, ns, "parkedNavigable", parked_navigable);
    crate::dom::register(scope, ns, "parkedNavigableRealm", parked_navigable_realm);
    crate::dom::register(scope, ns, "takeLostNavigables", take_lost_navigables);
    crate::dom::register(scope, ns, "realmNow", realm_now);
    crate::dom::register(scope, ns, "unparkNavigable", unpark_navigable);
    crate::dom::register(scope, ns, "setRealmDocument", set_realm_document);
    crate::dom::register(scope, ns, "targetsOwnNavigable", targets_own_navigable);
    crate::dom::register(scope, ns, "windowOpen", window_open);
    crate::dom::register(scope, ns, "newWindow", new_window);
    crate::dom::register(scope, ns, "setHostWindow", set_host_window);
    crate::dom::register(scope, ns, "auxiliaryRefused", auxiliary_refused);
    crate::dom::register(scope, ns, "linkRoute", link_route);
    crate::dom::register(scope, ns, "followHyperlink", follow_hyperlink);
    crate::dom::register(scope, ns, "downloadAllowed", download_allowed);
    crate::dom::register(scope, ns, "secureContext", secure_context_op);
    crate::dom::register(scope, ns, "swMayControlNavigation", sw_may_control_navigation_op);
    crate::dom::register(scope, ns, "childNavigables", child_navigables);
    crate::dom::register(scope, ns, "childRealms", child_realms);
    crate::dom::register(scope, ns, "steppedRealms", stepped_realms);
    crate::dom::register(scope, ns, "setSteppedWindow", set_stepped_window);
    crate::dom::register(scope, ns, "isSteppedWindow", is_stepped_window_op);
    crate::dom::register(scope, ns, "closeWindow", close_window_op);
    crate::dom::register(scope, ns, "closeWindowNow", close_window_now);
    crate::dom::register(scope, ns, "reopenWindow", reopen_window);
    crate::dom::register(scope, ns, "windowState", window_state);
    crate::dom::register(scope, ns, "forgetPageOpenings", forget_page_openings_op);
    crate::dom::register(scope, ns, "releaseWindowHistory", release_window_history_op);
    crate::dom::register(scope, ns, "discardWindow", discard_window);
    crate::dom::register(scope, ns, "windowClosed", window_closed_op);
    crate::dom::register(scope, ns, "opener", opener_op);
    crate::dom::register(scope, ns, "windowKeyOf", window_key_of);
    crate::dom::register(scope, ns, "windowHasOpener", window_has_opener);
    crate::dom::register(scope, ns, "windowRealmOf", window_realm_of);
    crate::dom::register(scope, ns, "enterRealm", enter_realm);
    crate::dom::register(scope, ns, "exitRealm", exit_realm);
    crate::dom::register(scope, ns, "entryRealm", entry_realm_op);
    crate::dom::register(scope, ns, "listenerRealm", listener_realm_op);
    crate::dom::register(scope, ns, "checkLocationAccess", check_location_access);
    crate::dom::register(scope, ns, "incumbentOperation", incumbent_operation);
    crate::dom::register(scope, ns, "disownOpener", disown_opener);
    crate::dom::register(scope, ns, "ownContainer", own_container);
    crate::dom::register(scope, ns, "frameElement", frame_element_op);
    crate::dom::register(scope, ns, "ancestorOrigins", ancestor_origins_op);
    crate::dom::register(scope, ns, "unloading", unloading);
    crate::dom::register(scope, ns, "targetUnloading", target_unloading);
    let linked = crate::dom::dom(scope).arena.navigables.linked.store();
    crate::dom::view_word(scope, ns, "childFrames", linked);
    let discarded = crate::dom::dom(scope).arena.navigables.discarded_count.store();
    crate::dom::view_word(scope, ns, "discardedRealms", discarded);
    let retired = crate::dom::dom(scope).arena.navigables.retired.store();
    crate::dom::view_word(scope, ns, "retiredRealms", retired);
    let parked = crate::dom::dom(scope).arena.navigables.parked_count.store();
    crate::dom::view_word(scope, ns, "parkedNavigables", parked);
}

// __dom.parkedNavigableRealm(realm) -> the realm whose document holds the container of the navigable between two
// documents whose last one was realm `realm`'s, or -1 (`parked_navigable`) — whose `parkedNavigable` it is to make.
fn parked_navigable_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return rv.set_int32(-1) };
    let arena = &crate::dom::dom(scope).arena;
    rv.set_int32(arena.parked_navigable(realm).and_then(|c| arena.get(c)).map_or(-1, |n| n.realm));
}
// __dom.parkedNavigable(realm) -> that container, of this realm's document, or null.
fn parked_navigable(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return rv.set_null() };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let container = arena.parked_navigable(realm).filter(|&c| arena.get(c).is_some_and(|n| n.realm == cid));
    rv.set(crate::dom::node_value(scope, container));
}

// __dom.windowName() -> this realm's navigable's target name (`window.name`).
fn window_name(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let name = crate::dom::realm(scope, cid).window_name(cid).into_owned();
    if let Some(s) = v8::String::new_from_two_byte(scope, &name, v8::NewStringType::Normal) {
        rv.set(s.into());
    }
}

// __dom.setWindowName(name) — `window.name = name`, or the host naming a new top-level window.
fn set_window_name(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let name = utf16_arg(scope, args.get(0));
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).set_window_name(cid, name);
}

// __dom.setFrameRealm(containerNid, realm) -> the realm of the navigable's document before, or -1 — realm `realm`'s
// document (-1: none) is the active document of the container's navigable, the container this realm's.
fn set_frame_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_int32(-1) };
    let realm = args.get(1).int32_value(scope).filter(|&r| r >= 0);
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).set_frame_realm(container, realm).unwrap_or(-1));
    // (…an `<object>`'s navigable made with its first document)
    crate::window_indices::reflect(scope, container);
}

// __dom.frameRealm(containerNid) -> the realm the container's navigable's active document is in, or -1.
fn frame_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return rv.set_int32(-1) };
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).frame_realm(container).unwrap_or(-1));
}

// __dom.frameContainer(realm) -> the container in this realm's document whose navigable realm `realm`'s document is the
// active document of, or null (another realm's frame, or a top-level one).
fn frame_container(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(-1);
    let cid = realm_id(scope);
    let container = crate::dom::realm(scope, cid).frame_container(cid, realm);
    rv.set(crate::dom::node_value(scope, container));
}

// __dom.nested() -> whether this realm's document is a child navigable's — a frame's — rather than a top-level
// traversable's (the page's, a window's): by the tree as it was when the realm became its container's navigable's
// (`top_level_realm`), so a frame removed since is one still.
fn nested(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).top_level_realm(cid) != cid);
}

// __dom.clientNavigation(realm, url) -> `client_navigation`.
fn client_navigation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let url = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let verdict = crate::dom::realm(scope, cid).client_navigation(realm, &url);
    rv.set(v8::String::new(scope, verdict).unwrap().into());
}
// __dom.realmTree(realm) -> [parent realm, depth, navigable, first] (`Navigables::realm_tree`), and the number of the
// top-level traversable whose session history its navigable's entries are in, 0 for none (session_history.rs
// `traversable_id_of`).
fn realm_tree(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let (parent, depth, navigable, first) = arena.realm_tree(realm);
    let traversable = crate::session_history::traversable_id_of(arena, realm);
    let top = arena.known_top_level_realm(realm).unwrap_or(-1);
    let items = [
        v8::Integer::new(scope, parent).into(),
        v8::Integer::new_from_unsigned(scope, depth).into(),
        v8::Integer::new_from_unsigned(scope, navigable).into(),
        v8::Boolean::new(scope, first).into(),
        v8::Number::new(scope, traversable as f64).into(),
        v8::Integer::new(scope, top).into(),
    ];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.focusChain() -> the realms whose documents have focus (`focus_chain`).
fn focus_chain(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let chain = crate::dom::dom(scope).arena.focus_chain();
    rv.set(realm_array(scope, &chain));
}
// __dom.hasFocus(docNid) -> `document.hasFocus()` (`has_focus`).
fn has_focus(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    rv.set_bool(doc.is_some_and(|doc| crate::dom::dom(scope).arena.has_focus(doc)));
}
// __dom.navigableRealms(id) / __dom.realmsMadeUnder(realm) -> realm ids (`navigable_realms` / `realms_made_under`).
fn navigable_realms(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let realms = crate::dom::realm(scope, cid).navigable_realms(id);
    rv.set(realm_array(scope, &realms));
}
fn realms_made_under(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let realms = crate::dom::realm(scope, cid).realms_made_under(realm);
    rv.set(realm_array(scope, &realms));
}
// __dom.discardedRealmList() -> the realms whose contexts are disposed and not yet dropped (`discarded`): a frame the
// page removed or navigated, a window reloaded, a frame of a page left while a window it opened is kept — whose arenas,
// the documents a script of a kept window may still read through a WindowProxy it held (Chrome measured: its title and
// text its document's), the host drops as the page goes and no window is kept (v8_runtime.rb `dispose_frame_realms`).
fn discarded_realm_list(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut realms: Vec<i32> = crate::dom::dom(scope).arena.navigables.discarded.iter().copied().collect();
    realms.sort_unstable();
    rv.set(realm_array(scope, &realms));
}
pub(crate) fn realm_array<'s>(scope: &mut v8::PinScope<'s, '_>, realms: &[i32]) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<'_, v8::Value>> = realms.iter().map(|&r| v8::Integer::new(scope, r).into()).collect();
    v8::Array::new_with_elements(scope, &items).into()
}

// __dom.takeLostNavigables() -> the realms whose navigables were destroyed between two documents since last asked
// (`take_lost`).
fn take_lost_navigables(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let lost = crate::dom::realm(scope, cid).take_lost();
    let values: Vec<v8::Local<'_, v8::Value>> = lost.into_iter().map(|r| v8::Integer::new(scope, r).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}

// __dom.realmNow(realm) -> the realm whose document is now the active document of the navigable realm `realm`'s
// document was of (`realm_now`), -1 for none: what a WindowProxy of that document's window answers to (HTML: one
// however its navigable's active document changes) — a message posted by the script of a document navigated away from
// sourced by it.
fn realm_now(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return rv.set_int32(-1) };
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).realm_now(realm).unwrap_or(-1));
}

// __dom.unparkNavigable(realm) — the navigable between two documents whose last one was realm `realm`'s given up on
// (`unpark`).
fn unpark_navigable(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return };
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).unpark(realm);
}

// __dom.setRealmDocument(docNid) — this realm's window's document.
fn set_realm_document(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).set_realm_document(cid, doc);
}

// __dom.auxiliaryRefused(target[, nid]) -> `RealmArena::auxiliary_refused` of the realm the element `nid` — the link,
// the form — is in, of the calling realm's for none (`open()`'s: its window's).
fn auxiliary_refused(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = utf16_arg(scope, args.get(0));
    let cid = realm_id(scope);
    let id = crate::dom::nid_arg(scope, &args, 1);
    let arena = crate::dom::realm(scope, cid);
    let realm = id.and_then(|id| arena.get(id)).map_or(cid, |n| n.realm);
    rv.set_bool(arena.auxiliary_refused(realm, &target));
}
// __dom.downloadAllowed(source, target[, begun]) -> `RealmArena::download_allowed`, each realm -1 for none, `begun` the
// `[attribute]` the navigation carries where it is no frame's own (else the container's snapshot: frame_navigation.rs
// `frame_target`).
fn download_allowed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = |scope: &mut v8::PinScope<'_, '_>, i: i32| args.get(i).int32_value(scope).filter(|r| *r >= 0);
    let (source, target) = (realm(scope, 0), realm(scope, 1));
    let begun = v8::Local::<v8::Array>::try_from(args.get(2)).ok().map(|a| {
        a.get_index(scope, 0).filter(|v| !v.is_null_or_undefined()).map(|v| v.to_rust_string_lossy(scope))
    });
    rv.set_bool(crate::dom::dom(scope).arena.download_allowed(source, target, begun.as_ref().map(Option::as_deref)));
}
// __dom.followHyperlink(nid, newWindow) -> what HTML "follow the hyperlink" of the hyperlink `nid` comes to, in the calling
// realm — its node document's, whose bindings follow it — as `[how, url, target, features]`, undefined for nothing more to
// do: nothing from a document that is not fully active (step 1: an `<a>`'s "cannot navigate"), nor for an `href` (an SVG
// `<a>`'s XLink one where it has none) that parses to no URL against its document's base URL, nor for a `javascript:` URL
// whose script this navigable runs (javascript_urls.rs `run`). Its target `_blank` where
// the user asked for a new window (`newWindow`: a trusted click with Control, Meta or Shift held), else its own
// (url_ops.rs `element_target`). A `javascript:` URL's script run in another navigable that target
// chooses goes through the window open steps ("open", `features` its noopener's: a new window with none has
// an opaque origin, which runs no javascript: URL of this document's — Chrome); a `download` link's resource of
// this document's origin, a `blob:` or `data:` URL's included, planned to be saved (none from a document sandboxed
// against downloads: HTML "allowed to download"), under the referrer policy its
// `rel` / `referrerpolicy` set (Firefox 159 follows both and Chrome 156 the attribute: measured 2026-10-31); anything
// else navigated there ("navigate") — another origin's `download` link too, in Chrome and Firefox, where the text has the
// attribute alone decide: what comes is a page to show, but for a response that downloads of itself.
fn follow_hyperlink(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let new_window = args.get(1).is_true();
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let cid = realm_id(scope);
    let target = if new_window { "_blank".encode_utf16().collect() } else { crate::url_ops::element_target(scope, id) };
    let arena = crate::dom::realm(scope, cid);
    if !arena.document_fully_active(doc) {
        return;
    }
    let Some(node) = arena.get(id) else { return };
    let (href, download, policy) = (node.hyperlink_href().map(str::to_owned), node.plain_attr("download").map(str::to_owned), crate::url_ops::hyperlink_referrer_policy(node));
    let Some(url) = href.and_then(|href| arena.parse_document_url(doc, &href)) else { return };
    let (how, features) = if url.protocol() == "javascript:" {
        if arena.targets_own(cid, &target) {
            crate::javascript_urls::run(scope, cid, url.href(), Some(cid));
            return;
        }
        let rel = arena.get(id).and_then(|n| n.plain_attr("rel")).unwrap_or_default();
        ("open", if crate::token_list::noopener(crate::token_list::link_types(rel), &String::from_utf16_lossy(&target)) { "noopener" } else { "" })
    } else if let Some(download) = download.filter(|_| matches!(url.protocol(), "blob:" | "data:") || url.origin() == arena.location.origin()) {
        let realm = arena.get(id).map_or(cid, |n| n.realm);
        if !arena.sandboxed(realm, crate::sandbox::DOWNLOADS) {
            let policy = policy.to_owned();
            let firing = crate::session_history::navigation_api::Firing { kind: "push", url: url.href(), same_document: false, initiator: cid, download: Some(&download) };
            if crate::session_history::navigation_api::fire(scope, cid, firing) != Some(true) {
                return;
            }
            let blob = crate::blob_urls::navigation_blob(scope, url.href());
            crate::dom::realm(scope, cid).navigation_plan.plan_download(url.href().to_owned(), download, policy, blob);
        }
        return;
    } else {
        ("navigate", "")
    };
    let items = [
        v8::String::new(scope, how).unwrap().into(),
        v8::String::new(scope, url.href()).unwrap().into(),
        crate::dom::utf16_value(scope, &target),
        v8::String::new(scope, features).unwrap().into(),
    ];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.linkRoute(target, nid, url) -> `[route, at, container]`: `RealmArena::link_route` of a hyperlink to `url` — the
// element `nid` — followed in the calling realm: "none", "refused", "forbidden" (its parent or its top, which it may
// not navigate there: `origin_navigation_refused`), "frame" (`at` its realm), "unbuilt" (`at` the realm
// its container `container` is in), "auxiliary" (`at` the name, and whether the link's window had transient activation,
// which choosing a new window consumed; none for a local file: `local_file_refused`), "blocked" (a new window the pop-up blocker refuses), "navigate" (`at` the
// realm), "plan" (`at` the target).
fn link_route(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = utf16_arg(scope, args.get(0));
    let url = args.get(2).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let id = crate::dom::nid_arg(scope, &args, 1);
    let arena = crate::dom::realm(scope, cid);
    let link_realm = id.and_then(|id| arena.get(id)).map_or(cid, |n| n.realm);
    let mut activated = false;
    let (kind, at, container) = match arena.link_route(cid, link_realm, target) {
        LinkRoute::Frame(realm) | LinkRoute::Navigate(realm) if arena.origin_navigation_refused(cid, realm, &url, false) => ("forbidden", None, None),
        LinkRoute::None => ("none", None, None),
        LinkRoute::Refused => ("refused", None, None),
        LinkRoute::Frame(realm) => ("frame", Some(v8::Integer::new(scope, realm).into()), None),
        LinkRoute::Unbuilt(parent, c) => ("unbuilt", Some(v8::Integer::new(scope, parent).into()), Some(c)),
        // (…a new window the pop-up blocker refuses none: `popup_allowed`, the link's document's window's activation)
        LinkRoute::Auxiliary(_) if arena.local_file_refused(link_realm, &url) => ("none", None, None),
        LinkRoute::Auxiliary(name) => {
            activated = arena.transiently_activated(link_realm);
            if arena.popup_allowed(link_realm, activated) { ("auxiliary", Some(crate::dom::utf16_value(scope, &name)), None) } else { ("blocked", None, None) }
        }
        LinkRoute::Navigate(realm) => ("navigate", Some(v8::Integer::new(scope, realm).into()), None),
        LinkRoute::Plan(target) => ("plan", Some(crate::dom::utf16_value(scope, &target)), None),
    };
    let container = crate::dom::node_value(scope, container);
    if crate::dom::factory_threw(scope) {
        return;
    }
    let at = at.unwrap_or_else(|| v8::null(scope).into());
    let items = [v8::String::new(scope, kind).unwrap().into(), at, container, v8::Boolean::new(scope, activated).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// A realm id argument — none for anything but an int32 (no `valueOf` run to make one).
pub(crate) fn realm_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<i32> {
    value.is_int32().then(|| value.int32_value(scope)).flatten()
}
// A new window as the bindings and the host take it: `{opener, name, sandbox}` (`NewWindow`).
fn new_window_members<'s>(scope: &mut v8::PinScope<'s, '_>, window: &NewWindow) -> [(&'static str, v8::Local<'s, v8::Value>); 3] {
    [
        ("opener", v8::Boolean::new(scope, window.opener).into()),
        ("name", crate::dom::utf16_value(scope, &window.name)),
        ("sandbox", v8::Integer::new_from_unsigned(scope, window.sandbox).into()),
    ]
}
// __dom.windowOpen(url, target, features) -> HTML's window open steps for `window.open` in the calling realm, from its
// URL parsed (`url`, absolute; '' for none) to the navigable its target chooses (`RealmArena::open_route`), as a record:
// - `route`: "own"; "navigable" — `realm` the one its document is in (-1 for none yet), `window` "top", "parent",
//   "container" (`container` it) or "window"; "forbidden" (its parent or its top, which it may not navigate to `url`:
//   `origin_navigation_refused`) — `window` "top" where that is the top-level one, whose WindowProxy the call returns
//   all the same (Firefox, as HTML has it once a navigable is chosen; Chrome null), else '' (null, both); "none" (step 1,
//   the event loop's termination nesting level nonzero: a document of the agent being unloaded or asked whether it may
//   be, but one hiding its page as the top-level navigable goes on to another (`opens_as_hiding`) and its own navigable
//   opened (`answers_own`); one its sandbox does not let it navigate; or the calling realm's document not fully active: it has no browsing
//   context to choose a navigable from); "refused" (a new one its sandbox lets it make none of); "blocked" (a new one the
//   pop-up blocker refuses: `popup_allowed`); or "new";
// - `silent`: whether the call returns no WindowProxy of a navigable there was — the features set `noopener`, and the
//   target is none of `_self`, `_parent` and `_top` (step 18). Without `noopener`, that navigable has the calling
//   document's browsing context its opener from here on (step 16.2, `set_opener`);
// - `made`, for "new": the window the host makes — `opener`, `name`, `sandbox` (`NewWindow`, with its opener unless the
//   features say `noopener`), `noreferrer` whether its navigation sends no Referer, `size` what the features ask its
//   content area to be ([width, height], each null for the default: `features_size` — null for neither), `position`
//   where on the screen it is to be (`features_position`), `popup` whether they ask for a popup window, `activated`
//   whether the calling window had transient activation, which choosing it consumed, `url` the URL the host opens it
//   at — none ('') for a `javascript:` URL, whose script its initial about:blank runs where the calling document may
//   (focus_update.rs `windowOpened`), no document of its own made.
fn window_open(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let target = utf16_arg(scope, args.get(1));
    let tokens = tokenize_features(&args.get(2).to_rust_string_lossy(scope));
    let set = features_set(&tokens);
    let noopener = set & OPEN_NOOPENER != 0;
    let keyword = matches!(target_keyword(&String::from_utf16_lossy(&target)), TARGET_TOP | TARGET_PARENT) || String::from_utf16_lossy(&target).eq_ignore_ascii_case("_self");
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let route = if arena.navigables.fully_active(cid) { arena.open_route(cid, &target) } else { OpenRoute::None };
    let route = if arena.terminating() && !arena.opens_as_hiding(cid) && !(matches!(route, OpenRoute::Own) && arena.answers_own(cid)) { OpenRoute::None } else { route };
    let mut made = None;
    let (kind, at, window, container) = match route {
        OpenRoute::Own => {
            if !noopener {
                arena.set_opener(cid, cid);
            }
            ("own", None, "", None)
        }
        OpenRoute::Navigable(Some(realm), _) if !url.is_empty() && arena.origin_navigation_refused(cid, realm, &url, false) => {
            ("forbidden", None, if arena.live_container(realm).is_none() { "top" } else { "" }, None)
        }
        OpenRoute::Navigable(realm, window) => {
            if let Some(realm) = realm.filter(|_| !noopener) {
                arena.set_opener(realm, cid);
            }
            let at = Some(realm.unwrap_or(-1));
            match window {
                OpenWindow::Top => ("navigable", at, "top", None),
                OpenWindow::Parent => ("navigable", at, "parent", None),
                OpenWindow::Container(c) => ("navigable", at, "container", Some(c)),
                OpenWindow::Window => ("navigable", at, "window", None),
            }
        }
        OpenRoute::None => ("none", None, "", None),
        OpenRoute::Refused => ("refused", None, "", None),
        // (…none for a local file: Chrome null, Firefox throwing)
        OpenRoute::New(_) if arena.local_file_refused(cid, &url) => ("none", None, "", None),
        OpenRoute::New(name) => {
            let activated = arena.transiently_activated(cid);
            if arena.popup_allowed(cid, activated) {
                made = Some((arena.new_window(cid, &url, name, !noopener), activated));
                ("new", None, "", None)
            } else {
                ("blocked", None, "", None)
            }
        }
    };
    let container = crate::dom::node_value(scope, container);
    if crate::dom::factory_threw(scope) {
        return;
    }
    let null: v8::Local<'_, v8::Value> = v8::null(scope).into();
    let made = match made {
        Some((window, activated)) => {
            let size = features_size(&tokens).map_or(null, |(w, h)| {
                let size = [w, h].map(|d| d.map_or(null, |d| v8::Integer::new_from_unsigned(scope, d).into()));
                v8::Array::new_with_elements(scope, &size).into()
            });
            let position = features_position(&tokens).map(|c| v8::Integer::new(scope, c).into());
            let position = v8::Array::new_with_elements(scope, &position).into();
            let [opener, name, sandbox] = new_window_members(scope, &window);
            let members = [
                opener,
                name,
                sandbox,
                ("noreferrer", v8::Boolean::new(scope, set & OPEN_NOREFERRER != 0).into()),
                ("size", size),
                ("position", position),
                ("popup", v8::Boolean::new(scope, popup_requested(&tokens)).into()),
                ("activated", v8::Boolean::new(scope, activated).into()),
                ("url", v8::String::new(scope, if url.starts_with("javascript:") { "" } else { &url }).unwrap().into()),
            ];
            record(scope, &members).into()
        }
        None => null,
    };
    let members = [
        ("route", v8::String::new(scope, kind).unwrap().into()),
        ("realm", at.map_or(null, |realm| v8::Integer::new(scope, realm).into())),
        ("window", v8::String::new(scope, window).unwrap().into()),
        ("container", container),
        ("silent", v8::Boolean::new(scope, noopener && !keyword).into()),
        ("made", made),
    ];
    rv.set(record(scope, &members).into());
}
// __dom.newWindow(url, name, opener) -> the new window the calling realm's document opens for a hyperlink followed or a
// form submitted, as the host makes it (`{opener, name, sandbox}`: `RealmArena::new_window`) — the pop-up blocker
// asked as each was chosen (`linkRoute`, navigation_plan.rs `planFormSubmission`).
fn new_window(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let name = utf16_arg(scope, args.get(1));
    let opener = args.get(2).is_true();
    let cid = realm_id(scope);
    let window = crate::dom::realm(scope, cid).new_window(cid, &url, name, opener);
    let members = new_window_members(scope, &window);
    rv.set(record(scope, &members).into());
}
// __dom.setHostWindow(mail, popupBlocking, touch, autoplay): what the host tells the isolate of its window as each
// document boots — its mailbox (window_mail.rs), whether the session blocks pop-ups (the driver's `popup_blocking:`),
// whether its pointer is a touchscreen, its documents' devices answering by it from now on, and whether its media
// elements play with no user activation (media.rs `allowed_to_play`); the number of its blob URL registry is
// blob_registry.rs `setBlobWindow`.
fn set_host_window(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let mail = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let touch = args.get(2).is_true();
    let d = crate::dom::dom(scope);
    crate::window_mail::attach(&mut d.arena, mail);
    d.arena.popups_allowed = !args.get(1).is_true();
    d.arena.autoplay = args.get(3).is_true();
    if d.touch_input != touch {
        d.touch_input = touch;
        for state in d.arena.realm_states_mut() {
            state.generations.bump(crate::dom::GEN_MEDIA);
        }
    }
}
// __dom.targetsOwnNavigable(target) -> whether the navigable target `target` chooses from the calling realm's
// (`RealmArena::choose_navigable`) is its own: `_self`, a top-level one's `_top` or `_parent`, its own name.
fn targets_own_navigable(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = utf16_arg(scope, args.get(0));
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).targets_own(cid, &target));
}
// __dom.childNavigables(docNid, limit) -> the containers of the document's document-tree child navigables, in their order —
// the first `limit` of them, where it is given (`window[n]` asks for n + 1) — as `nodes_value` answers.
fn child_navigables(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let limit = if args.get(1).is_undefined() { usize::MAX } else { args.get(1).uint32_value(scope).unwrap_or(0) as usize };
    let cid = realm_id(scope);
    let found = crate::dom::realm(scope, cid).child_navigable_containers(doc, limit);
    rv.set(crate::dom::nodes_value(scope, cid, &found));
}

// __dom.childRealms() -> this realm's child realms (`RealmArena::child_realms`), ids ascending.
fn child_realms(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let realms = crate::dom::realm(scope, cid).child_realms(cid);
    rv.set(realm_array(scope, &realms));
}
// __dom.steppedRealms() -> the realms the calling realm's event loop steps with its own (`stepped_realms`).
fn stepped_realms(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let realms = crate::dom::realm(scope, cid).stepped_realms(cid);
    rv.set(realm_array(scope, &realms));
}

// __dom.setSteppedWindow(realm, on, opener, key) — a window `window.open` made in this isolate stepped by the page's event
// loop (`on`), the realm `opener` its maker (none where undefined), the window `key` (the realm's own where undefined),
// or no more (`RealmArena::set_stepped_window`).
fn set_stepped_window(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return };
    let on = args.get(1).is_true();
    let opener = realm_arg(scope, args.get(2));
    let key = realm_arg(scope, args.get(3)).unwrap_or(realm);
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).set_stepped_window(realm, on, opener, key);
}

// __dom.isSteppedWindow() -> whether the calling realm is such a window's: one whose tasks the page's event loop runs.
fn is_stepped_window_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::dom(scope).arena.is_stepped_window(cid));
}

// The ops below are of the calling realm's window — by its key: that of the window `window.open` made whose document it is,
// which outlives the realms its navigations replace it with, so a reference held across one still asks about the window it
// is, else the realm's id (`window_key`).
// __dom.closeWindow() -> what a script's `close()` of it comes to: `CLOSE_QUEUED`, closing at once — `closed`, no window its
// name finds — keeping the system focus until its browsing context is discarded (`focus_chain`, `discard_window`), and
// closed as a task of its event loop (HTML "close a top-level traversable"), which the bindings queue; `CLOSE_PAGE`, the
// isolate's page — a window of a browsing context group of its own — the host's to close the same way, where it is
// script-closable (Browser#script_close); or `CLOSE_NONE`: one the user opened, as a browser ignores it, a frame's, one
// closing already, and any where the calling script's browsing context — the entry realm's — may not (`close_allowed`).
const CLOSE_NONE: u32 = 0;
const CLOSE_QUEUED: u32 = 1;
const CLOSE_PAGE: u32 = 2;
fn close_window_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let source = entry_realm(scope, cid).unwrap_or(cid);
    let arena = crate::dom::realm(scope, cid);
    let key = arena.window_key(cid);
    rv.set_uint32(if !arena.close_allowed(source, cid) {
        CLOSE_NONE
    } else if arena.close_window(key) {
        CLOSE_QUEUED
    } else if arena.page_window(cid) {
        CLOSE_PAGE
    } else {
        CLOSE_NONE
    });
}
// __dom.closeWindowNow() -> whether it was, closed by the user (Capybara's `Window#close`) with no page asked: false for one
// gone already.
fn close_window_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let open = !arena.navigables.lost_navigable(cid);
    if open {
        arena.close_window(arena.window_key(cid));
    }
    rv.set_bool(open);
}
// __dom.reopenWindow() — `reopen_window`.
fn reopen_window(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    arena.reopen_window(arena.window_key(cid));
}
// __dom.windowState() -> whether it is gone — its browsing context discarded, 2 — or closing, 1, or neither, 0.
fn window_state(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_uint32(if arena.navigables.lost_navigable(cid) { 2 } else { u32::from(arena.window_closing(cid)) });
}
// __dom.windowClosed() -> HTML's Window `closed`: its browsing context gone, or it or — the page's — its top-level traversable
// closing (session_history.rs `traversable_closing`).
fn window_closed_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let closing = arena.navigables.lost_navigable(cid) || arena.window_closing(cid);
    rv.set_bool(closing || arena.page_window(cid) && crate::session_history::traversable_closing(arena.navigables.history));
}
// __dom.opener() -> the realm of the document its browsing context's opener shows now — the window that opened a top-level one,
// or the one whose `window.open` last chose it, a frame's too, which has one only so (`set_opener`) — -1 for none: its own
// browsing context gone, or one its page disowned. __dom.disownOpener(): it did (`opener = null`).
fn opener_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let opener = if arena.navigables.lost_navigable(cid) {
        None
    } else if arena.top_level_realm(cid) == cid {
        arena.window_opener(arena.window_key(cid))
    } else {
        arena.child_opener(cid)
    };
    rv.set_int32(opener.unwrap_or(-1));
}
fn disown_opener(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if arena.top_level_realm(cid) == cid {
        arena.disown_opener(arena.window_key(cid));
    } else {
        arena.disown_child(cid);
    }
}
// __dom.windowHasOpener(realm) -> whether the browsing context of the window realm `realm` is an auxiliary one whose opener is
// there, not disowned (`window_opener`): one whose target name a navigation to another origin keeps (navigation_commit.rs).
fn window_has_opener(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(-1);
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let key = arena.navigables.window_keys.get(&realm).copied();
    rv.set_bool(key.is_some_and(|key| arena.window_opener(key).is_some()));
}
// __dom.releaseWindowHistory() — `release_window_history` of the calling realm's window.
fn release_window_history_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).release_window_history(cid);
}
// __dom.forgetPageOpenings() — `forget_page_openings`.
fn forget_page_openings_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).forget_page_openings();
}
// __dom.discardWindow() — the window closed discarded (`discard_window`), the system focus it had given back with its events
// (focus_update.rs `window_takes_system_focus`), and its realm inert (dom.rs `discard_realm`): no task of it runs after, a
// message posted to it after its close among them (HTML: a task whose document is not fully active is not runnable).
fn discard_window(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if let Some(top) = arena.discard_window(arena.window_key(cid)) {
        crate::focus_update::window_takes_system_focus(scope, top);
    }
    crate::dom::discard_realm(scope, cid);
}
// __dom.windowKeyOf(realm) -> the key of the window realm `realm`'s document is a document of, -1 for a realm that is no
// window's (`window_keys`).
fn window_key_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(-1);
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).navigables.window_keys.get(&realm).copied().unwrap_or(-1));
}
// __dom.windowRealmOf(key) -> the realm of the document window `key` is at now, -1 for none: no such window, or one gone
// with its page (`window_realms`).
fn window_realm_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = args.get(0).int32_value(scope).unwrap_or(-1);
    let cid = realm_id(scope);
    rv.set_int32(crate::dom::realm(scope, cid).navigables.window_realms.get(&key).copied().unwrap_or(-1));
}
// __dom.enterRealm(realm) -> the entry realm before — realm `realm`'s script about to run, the entry realm while it does
// (`Navigables::entry`; -1 none: no realm entered by name, the entered context's — `entry_realm`) — and
// __dom.exitRealm(before): it ran, the one before the entry realm again (-1 none).
fn enter_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).filter(|&r| r >= 0);
    let cid = realm_id(scope);
    let nav = &mut crate::dom::realm(scope, cid).navigables;
    let before = std::mem::replace(&mut nav.entry, realm);
    rv.set_int32(before.unwrap_or(-1));
}
fn exit_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let before = args.get(0).int32_value(scope).filter(|&r| r >= 0);
    let cid = realm_id(scope);
    crate::dom::realm(scope, cid).navigables.entry = before;
}
// The entry realm — that of HTML's entry settings object: the one entered by name, else that of V8's entered — or, as a
// microtask runs, its — context, the host having entered the context of the script it runs and of the task it dispatches, a
// promise job its handler's (HTML: a job's script's settings object is its entry): realm `cid`, whose op is asking, where
// that is the current one, asked of nothing more. None for a context of no realm's (`realm_of_global`).
pub(crate) fn entry_realm(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<i32> {
    if let Some(entry) = crate::dom::dom(scope).arena.navigables.entry {
        return Some(entry);
    }
    let entered = scope.get_entered_or_microtask_context();
    if entered == scope.get_current_context() {
        return Some(cid);
    }
    let global = entered.global(scope);
    crate::dom::realm_of_global(scope, global)
}
// __dom.entryRealm() -> `entry_realm`, -1 for none.
fn entry_realm_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_int32(entry_realm(scope, cid).unwrap_or(-1));
}
// __dom.listenerRealm() -> the realm entered by name — of the event listener running, of the script the host runs — -1 for
// none.
fn listener_realm_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_int32(crate::dom::dom(scope).arena.navigables.entry.unwrap_or(-1));
}
// __dom.checkLocationAccess(): a SecurityError where the entry settings object's script may not use the members of the calling
// realm's Location (HTML: "If this's relevant Document is non-null and its origin is not same origin-domain with the entry
// settings object's origin, then throw"): it may where its browsing context is gone, its relevant Document null; where
// the entry realm (`entry_realm`) is that Document's — this one's, or the next one's where a navigation replaced this
// one's (`browsing_context_realm`); and where it is same origin-domain with that one (realm_location.rs
// `same_origin_domain`). An entered context of no realm's may not: fail CLOSED.
fn check_location_access(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    location_accessible(scope, cid);
}
// …realm `cid`'s: whether it may, the SecurityError thrown where not.
fn location_accessible(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let entry = entry_realm(scope, cid);
    let arena = &crate::dom::dom(scope).arena;
    // (…its relevant Document its browsing context's active one: the next document's where a navigation replaced its own)
    let active = arena.browsing_context_realm(cid);
    let allowed = arena.browsing_context_gone(cid) || entry.is_some_and(|e| e == active || arena.realms_same_origin_domain(active, e));
    if !allowed {
        crate::clone::throw_named(scope, "SecurityError", "Blocked a frame from accessing a cross-origin frame.");
    }
    allowed
}
// __dom.incumbentOperation(steps, name, length) -> an operation `name` of `length` arguments, a native function of this
// realm, whose call is `steps.call(this, incumbent, ...args)` — `incumbent` the global of the incumbent realm, HTML's
// incumbent settings object's: the realm of the script that called it, V8's incumbent context (that of the topmost
// JavaScript function on the stack). A native function pushes no JavaScript frame of its own, so V8 finds its caller —
// where `steps`, a function of the realm that made the operation, would find themselves. A callback the bindings run —
// `queueMicrotask`'s, a timer's, a listener's — has their own frame under it, the realm that queued it. A promise
// reaction job that is the operation itself (`p.then(w.postMessage.bind(w, …))`) has none of its own: V8 finds the
// topmost JavaScript frame under the checkpoint that runs the job — the bindings code driving the event loop, the realm
// whose task or script ran the checkpoint; the job's own context (`GetEnteredOrMicrotaskContext`) only where no
// JavaScript is on the stack — where HTML's HostMakeJobCallback keeps the incumbent of the `then` that queued it. V8
// records no incumbent with a promise reaction job (a justified gap, CLAUDE.md).
// (Whose it is: `postMessage`'s source — HTML "window post message steps" 8 —, a Location's navigation's initiator
// — "Location-object navigate"'s source document, location_navigation.rs `allowed_navigation` — and the incumbent a [[Set]] on a
// Document hands its `incumbent` members: webidl.js `legacyPlatformObject`.)
fn incumbent_operation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(steps) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let name = args.get(1).to_rust_string_lossy(scope);
    let length = args.get(2).int32_value(scope).unwrap_or(0);
    let operation = v8::Function::builder(call_with_incumbent)
        .data(steps.into())
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    let (Some(operation), Some(name)) = (operation, v8::String::new(scope, &name)) else { return };
    operation.set_name(name);
    rv.set(operation.into());
}
// src/v8_shim.cc: V8's incumbent context.
unsafe extern "C" {
    fn csim_incumbent_context(isolate: v8::UnsafeRawIsolatePtr) -> *const v8::Context;
}
fn call_with_incumbent(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(steps) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    // SAFETY: the shim answers a handle of this callback's scope (a `Local`'s representation), never a null one: a
    // callback runs with a context entered.
    let incumbent: v8::Local<v8::Context> = unsafe { std::mem::transmute(csim_incumbent_context(scope.as_raw_isolate_ptr())) };
    let mut argv: Vec<v8::Local<v8::Value>> = vec![incumbent.global(scope).into()];
    argv.extend((0..args.length()).map(|i| args.get(i)));
    if let Some(result) = steps.call(scope, args.this().into(), &argv) {
        rv.set(result);
    }
}
// __dom.ownContainer() -> the container whose navigable this realm's document is the active document of — its
// `frameElement`, before its origin is asked — or null: a top-level one's, or a frame's removed or navigated away from.
fn own_container(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let container = arena.live_container(cid).filter(|&c| arena.frame_realm(c) == Some(cid));
    rv.set(crate::dom::node_value(scope, container));
}

// __dom.frameElement() -> the same — null to a document not same origin-domain with its node document, a cross-origin or a
// sandboxed one (HTML §7.2.3.4: by the origins' keys and domains, an opaque one shared — a child that inherited it — same, a
// new one not).
fn frame_element_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let container = arena.live_container(cid).filter(|&c| arena.frame_realm(c) == Some(cid));
    let container = container.filter(|&c| arena.get(c).is_some_and(|n| arena.realms_same_origin_domain(cid, n.realm)));
    rv.set(crate::dom::node_value(scope, container));
}
// __dom.ancestorOrigins() -> the calling realm's document's ancestor origins list (HTML's Location `ancestorOrigins`):
// its ancestors' origins, nearest first, as they were when it was made (realm_location.rs `ancestor_origins`) — null where
// the Location has no relevant Document: its browsing context gone, or gone on to another document (HTML's of a document
// destroyed, no bfcache keeping one here; Chrome and Firefox alike, WPT location-ancestor-origins-inactive-document) —
// else a SecurityError where `check_location_access` says so.
fn ancestor_origins_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = &crate::dom::dom(scope).arena;
    if arena.browsing_context_gone(cid) || arena.browsing_context_realm(cid) != cid {
        return rv.set_null();
    }
    if !location_accessible(scope, cid) {
        return;
    }
    let origins = crate::dom::realm(scope, cid).location.ancestor_origins();
    let items: Vec<v8::Local<v8::Value>> = origins.iter().filter_map(|o| v8::String::new(scope, o)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.unloading(realm) -> whether the realm's document is being unloaded or asked whether it may be now — its unload
// counter above 0, a navigation of its navigable ignored.
fn unloading(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = args.get(0).int32_value(scope).unwrap_or(-1);
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).unloading(realm));
}
impl RealmArena {
    // Whether realm `realm`'s document is being unloaded, or asked whether it may be: a navigation it makes then ignored.
    pub(crate) fn unloading(&self, realm: i32) -> bool {
        self.navigables.unloading.contains(&realm) || self.navigables.prompting.contains_key(&realm)
    }
    // Whether the session history takes the entry realm `realm`'s document makes now (HTML "URL and history update
    // steps", whose entry the traversable's session history traversal queue finalizes after the steps queued before it:
    // "finalize a same-document navigation"). None while its document is being unloaded (HTML "apply the history step"
    // unloads the displayed document and then activates the next one's entry, in one job of that queue, before the
    // entry's own steps: "If targetNavigable's active session history entry is not targetEntry, then return") — nor
    // while it is asked whether it may be unloaded as a traversal applies its step, which goes to that step the same way
    // (Chrome and Firefox). One its beforeunload makes as a navigation begins is taken: "navigate" asks it on the queue
    // before the fetch, the entry finalized long before the navigation's own (Chrome 156: the step kept, measured
    // 2026-11-01). Chrome keeps a pagehide's too — the spec's explicit step over it.
    pub(crate) fn session_history_takes(&self, realm: i32) -> bool {
        !self.navigables.unloading.contains(&realm) && self.navigables.prompting.get(&realm) != Some(&true)
    }
}
// __dom.targetUnloading(target) -> whether the navigable target name `target` chooses from the calling realm — its own
// for none or `_self`, its parent's or its top's, a named one's — has its active document being unloaded, or asked
// whether it may be: a hyperlink or a form that would navigate it then ignored (HTML "navigate", the unload counter
// above 0 — as `location`'s is, location.js `navigateTo`).
fn target_unloading(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = utf16_arg(scope, args.get(0));
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let realm = arena.chosen_realm(cid, arena.choose_navigable(cid, &target));
    rv.set_bool(realm.is_some_and(|realm| arena.unloading(realm)));
}

// __dom.browsingContextDiscarded() -> whether the realm's window's browsing context is discarded — a removed frame's
// (`lost_navigable`): its `closed` true, its document's `defaultView` none, through a reference captured before.
fn browsing_context_discarded(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::dom(scope).arena.navigables.lost_navigable(cid));
}

// __dom.documentFullyActive([docNid]) -> whether the realm's document is fully active (`fully_active`): what nothing
// waiting on it — an image's data, a lock request — goes ahead without; or, given one, whether that document is,
// whichever realm asks.
fn document_fully_active(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = (args.length() > 0).then(|| nid_arg(scope, &args, 0));
    let cid = realm_id(scope);
    let arena = &crate::dom::dom(scope).arena;
    rv.set_bool(match doc {
        Some(doc) => doc.is_some_and(|doc| arena.document_fully_active(doc)),
        None => arena.navigables.fully_active(cid),
    });
}

// __dom.neuterRealm(realm): realm `realm`'s context is being disposed — its frame removed, or a navigation replacing it —
// its document fully active no more from now on, before anything of its own runs again on the way (its backup custom
// element reactions; `discard_realm` marks it so too, after them), and its context retired: no callback of it runs
// (dom.rs `retire_context`).
fn neuter_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(cid) = args.get(0).int32_value(scope) else { return };
    crate::dom::retire_context(scope, cid);
    let arena = &mut crate::dom::dom(scope).arena;
    arena.navigables.discarded.insert(cid);
    arena.note_discarded();
    arena.note_linked();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{NodeData, NodeKind};
    use web_atoms::ns;

    fn element(arena: &mut RealmArena, parent: NodeId, name: &str, attrs: &[(&str, &str)]) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = name.into();
        n.ns = ns!(html);
        n.attributes = attrs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
        arena.create(n, Some(parent))
    }
    // Realm `realm`'s document, with a body.
    fn document(arena: &mut RealmArena, realm: i32) -> NodeId {
        arena.enter(realm);
        let doc = arena.create(NodeData::of_kind(NodeKind::Document, Vec::new()), None);
        arena.set_realm_document(realm, doc);
        element(arena, doc, "body", &[])
    }

    #[test]
    fn a_document_navigates_a_frame_or_what_is_above_it_by_its_origin() {
        let mut arena = RealmArena::default();
        // The page (0) holds a frame (1), which holds another (2).
        let page = document(&mut arena, 0);
        let outer = element(&mut arena, page, "iframe", &[]);
        let body = document(&mut arena, 1);
        let inner = element(&mut arena, body, "iframe", &[]);
        document(&mut arena, 2);
        arena.set_frame_realm(outer, Some(1));
        arena.set_frame_realm(inner, Some(2));
        let origins = |arena: &mut RealmArena, of: [&str; 3]| {
            for (r, origin) in (0..).zip(of) {
                arena.enter(r);
                arena.location.set_document_origin(Some(origin.to_owned()));
            }
        };
        let (a, b, c) = ("https://www.a.test", "https://b.test", "https://c.test");
        let refused = |arena: &RealmArena, target: i32, url: &str| [true, false].map(|by_location| arena.origin_navigation_refused(2, target, url, by_location));
        origins(&mut arena, [a, b, c]);
        assert_eq!(refused(&arena, 0, "https://c.test/"), [true, true]);
        assert_eq!(refused(&arena, 1, "https://c.test/"), [true, true]);
        // (…to the page's own registrable domain, of its scheme; and a `javascript:` URL is another check's)
        assert_eq!(refused(&arena, 0, "https://pay.a.test:8443/"), [false, false]);
        assert_eq!(refused(&arena, 0, "http://a.test/"), [true, true]);
        assert_eq!(refused(&arena, 0, "javascript:void 0"), [false, false]);
        // (…itself, and what is under it)
        assert_eq!(refused(&arena, 2, "https://c.test/"), [false, false]);
        assert!(!arena.origin_navigation_refused(0, 2, "https://c.test/", true));
        // (…of the origin of what it navigates, or of one above that)
        origins(&mut arena, [a, b, b]);
        assert_eq!((refused(&arena, 0, "https://c.test/"), refused(&arena, 1, "https://c.test/")), ([true, true], [false, false]));
        origins(&mut arena, [a, b, a]);
        assert_eq!((refused(&arena, 0, "https://c.test/"), refused(&arena, 1, "https://c.test/")), ([false, false], [false, false]));
        // (…and a frame beside it, "s", which it finds by no name either but where its origin reaches it: the next of the name)
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        for (r, origin) in [(3, b), (4, c)] {
            arena.enter(0);
            let beside = element(&mut arena, page, "iframe", &[("name", "s")]);
            document(&mut arena, r);
            arena.set_frame_realm(beside, Some(r));
            arena.location.set_document_origin(Some(origin.to_owned()));
        }
        origins(&mut arena, [a, b, c]);
        assert!(arena.origin_navigation_refused(2, 3, "https://c.test/", true) && !arena.origin_navigation_refused(2, 4, "https://c.test/", true));
        let found = |arena: &RealmArena, from: i32| arena.chosen_realm(from, arena.choose_navigable(from, &units("s")));
        assert_eq!((found(&arena, 1), found(&arena, 2), found(&arena, 0)), (Some(3), Some(4), Some(3)));
        origins(&mut arena, [a, b, "https://d.test"]);
        assert_eq!(arena.choose_navigable(2, &units("s")), Choice::New);
    }

    #[test]
    fn a_target_chooses_a_navigable_by_keyword_or_name() {
        let mut arena = RealmArena::default();
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        // The page (0) holds a frame "a" (realm 1), which holds a frame "b" no document was made for yet, and a frame "s".
        let page = document(&mut arena, 0);
        let a = element(&mut arena, page, "iframe", &[("name", "a")]);
        let sibling = element(&mut arena, page, "iframe", &[("name", "s")]);
        let body = document(&mut arena, 1);
        let b = element(&mut arena, body, "iframe", &[("name", "b")]);
        arena.set_frame_realm(a, Some(1));
        for r in [0, 1] {
            arena.enter(r);
            arena.location.set_document_origin(Some("https://a.test".to_owned()));
        }
        let choose = |arena: &RealmArena, from: i32, target: &str| arena.choose_navigable(from, &units(target));
        assert_eq!(choose(&arena, 1, ""), Choice::Current);
        assert_eq!(choose(&arena, 1, "_SELF"), Choice::Current);
        assert_eq!(choose(&arena, 1, "_top"), Choice::TopLevel(0));
        assert_eq!(choose(&arena, 1, "_Parent"), Choice::TopLevel(0));
        assert_eq!(choose(&arena, 1, "_blank"), Choice::New);
        assert_eq!(choose(&arena, 1, "a"), Choice::Frame(a));
        assert_eq!(choose(&arena, 0, "b"), Choice::Frame(b));
        assert_eq!(choose(&arena, 1, "s"), Choice::Frame(sibling));
        assert_eq!(choose(&arena, 0, "none"), Choice::New);
        // (…a top-level one's parent and top its own)
        assert_eq!(choose(&arena, 0, "_parent"), Choice::TopLevel(0));
        // (…the realm each has a document in: none for a frame with no document yet, nor for a new one)
        assert_eq!(arena.chosen_realm(1, Choice::Frame(a)), Some(1));
        assert_eq!(arena.chosen_realm(0, Choice::Frame(b)), None);
        assert_eq!(arena.chosen_realm(1, Choice::Current), Some(1));
        assert_eq!(arena.chosen_realm(1, Choice::New), None);
        // (…a document sandboxed against navigation may choose its own navigable and its descendants, but neither its
        // top without `allow-top-navigation` nor a sibling's, which it may not navigate; a new one still)
        arena.enter(1);
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some(""));
        assert_eq!(choose(&arena, 1, "_top"), Choice::Blocked);
        assert_eq!(choose(&arena, 1, "s"), Choice::Blocked);
        assert_eq!(choose(&arena, 1, "a"), Choice::Frame(a));
        assert_eq!(choose(&arena, 1, "b"), Choice::Frame(b));
        assert_eq!(choose(&arena, 1, "none"), Choice::New);
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-top-navigation"));
        assert_eq!(choose(&arena, 1, "_top"), Choice::TopLevel(0));
        // (…and where a link followed in either goes: a name's frame — one with no document yet its container — the
        // keyword's navigable from a frame, a new window the host opens, the page's own plan)
        arena.location.sandbox = 0;
        let route = |arena: &RealmArena, from: i32, target: &str| arena.link_route(from, from, units(target));
        assert_eq!(route(&arena, 0, "a"), LinkRoute::Frame(1));
        assert_eq!(route(&arena, 0, "b"), LinkRoute::Unbuilt(1, b));
        assert_eq!(route(&arena, 1, "_parent"), LinkRoute::Navigate(0));
        assert_eq!(route(&arena, 1, ""), LinkRoute::Navigate(1));
        assert_eq!(route(&arena, 1, "w"), LinkRoute::Auxiliary(units("w")));
        assert_eq!(route(&arena, 1, "_BLANK"), LinkRoute::Auxiliary(Vec::new()));
        assert_eq!(route(&arena, 0, "_self"), LinkRoute::Plan(units("_self")));
        // (…the page's own name `_top`: the page navigated from a frame, planned from the page — its session history's)
        let history = crate::session_history::SessionHistory::new();
        arena.navigables.history = history.id();
        arena.set_window_name(0, units("p"));
        assert_eq!(route(&arena, 1, "p"), LinkRoute::Navigate(0));
        assert_eq!(route(&arena, 0, "p"), LinkRoute::Plan(units("_top")));
        // (…a frame's link refused a new window without `allow-popups`, and none past its sandbox)
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some(""));
        assert_eq!(route(&arena, 1, "w"), LinkRoute::Refused);
        assert_eq!(route(&arena, 1, "s"), LinkRoute::None);
        assert_eq!(route(&arena, 1, "_top"), LinkRoute::None);
        // (…a target its own — `_self`, a top-level one's `_top`, its own name — and a frame of its own document)
        arena.location.sandbox = 0;
        assert!(arena.targets_own(1, &units("")) && arena.targets_own(1, &units("a")) && arena.targets_own(0, &units("_top")));
        assert!(arena.targets_own(0, &units("p")) && !arena.targets_own(1, &units("_top")) && !arena.targets_own(0, &units("a")));
        // (…and where `window.open` goes from either: its own window, another navigable, a new one named)
        assert_eq!(arena.open_route(1, &units("_self")), OpenRoute::Own);
        assert_eq!(arena.open_route(1, &units("_top")), OpenRoute::Navigable(Some(0), OpenWindow::Top));
        assert_eq!(arena.open_route(1, &units("_parent")), OpenRoute::Navigable(Some(0), OpenWindow::Parent));
        assert_eq!(arena.open_route(1, &units("a")), OpenRoute::Own);
        assert_eq!(arena.open_route(0, &units("b")), OpenRoute::Navigable(None, OpenWindow::Container(b)));
        assert_eq!(arena.open_route(0, &units("")), OpenRoute::New(Vec::new()));
        assert_eq!(arena.open_route(0, &units("w")), OpenRoute::New(units("w")));
        // (…a window the page opened (realm 2): a link naming it from the page navigates it, and one in it naming the
        // page navigates the page — familiar with it, the page its opener — but a link in another window, opened by no
        // one it is familiar with, finds neither)
        for r in [0, 1] {
            arena.enter(r);
            arena.location.set_document_origin(Some("http://a.test".to_owned()));
        }
        arena.enter(2);
        arena.location.set_document_origin(Some("http://a.test".to_owned()));
        arena.set_stepped_window(2, true, Some(0), 2);
        arena.set_window_name(2, units("pop"));
        assert_eq!(route(&arena, 0, "pop"), LinkRoute::Navigate(2));
        assert_eq!(route(&arena, 2, "p"), LinkRoute::Navigate(0));
        arena.enter(3);
        arena.location.set_document_origin(Some("http://b.test".to_owned()));
        arena.navigables.windows.push(3);
        assert_eq!(route(&arena, 3, "pop"), LinkRoute::Auxiliary(units("pop")));
        // (…each navigable of another window judged by its own document: in a window of another origin (realm 4) no one
        // opened, a frame "x" of its origin (realm 5) the page is not familiar with, and one after it of the page's origin
        // (realm 6) that it is — the search going on past the first to the second, HTML "find a navigable by target name")
        let other = document(&mut arena, 4);
        let x5 = element(&mut arena, other, "iframe", &[("name", "x")]);
        let x6 = element(&mut arena, other, "iframe", &[("name", "x")]);
        document(&mut arena, 5);
        document(&mut arena, 6);
        arena.set_frame_realm(x5, Some(5));
        arena.set_frame_realm(x6, Some(6));
        for (r, origin) in [(4, "http://c.test"), (5, "http://c.test"), (6, "http://a.test")] {
            arena.enter(r);
            arena.location.set_document_origin(Some(origin.to_owned()));
        }
        arena.navigables.windows.push(4);
        assert_eq!(choose(&arena, 0, "x"), Choice::Frame(x6));
        // (…and none where neither is a navigable it is familiar with)
        arena.enter(6);
        arena.location.set_document_origin(Some("http://c.test".to_owned()));
        assert_eq!(choose(&arena, 0, "x"), Choice::New);
        // (…a location navigation: a javascript: URL ignored across origins, one its sandbox does not allow refused)
        assert_eq!(arena.navigation_verdict(0, 2, "JavaScript:void 0", false), "navigate");
        assert_eq!(arena.navigation_verdict(3, 2, "javascript:void 0", false), "ignored");
        assert_eq!(arena.navigation_verdict(3, 2, "http://a.test/", false), "navigate");
        arena.enter(1);
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-scripts"));
        assert_eq!(arena.navigation_verdict(1, 0, "http://a.test/", true), "refused");
        assert_eq!(arena.navigation_verdict(1, 1, "http://a.test/", true), "navigate");
        // (…opaque origins: two new ones none's, one shared by its key the same)
        arena.location.sandbox = 0;
        for (r, origin) in [(2, "null"), (3, "null")] {
            arena.enter(r);
            arena.location.set_document_origin(Some(origin.to_owned()));
        }
        assert_eq!(arena.navigation_verdict(3, 2, "javascript:void 0", false), "ignored");
        for r in [2, 3] {
            arena.enter(r);
            arena.location.set_document_origin(Some("null|k".to_owned()));
        }
        assert_eq!(arena.navigation_verdict(3, 2, "javascript:void 0", false), "navigate");
    }

    #[test]
    fn a_new_window_is_chosen_with_transient_activation_which_it_consumes_or_with_the_blocker_off() {
        let mut arena = RealmArena::default();
        document(&mut arena, 0);
        arena.activation_notify(0);
        let activated = arena.transiently_activated(0);
        assert!(activated && arena.popup_allowed(0, activated));
        // (…consumed: a second in the same gesture has none, and is refused)
        let activated = arena.transiently_activated(0);
        assert!(!activated && !arena.popup_allowed(0, activated));
        // (…one whose window had it as it was chosen — a form's, routed after — goes through all the same)
        assert!(arena.popup_allowed(0, true));
        arena.popups_allowed = true;
        assert!(arena.popup_allowed(0, false));
    }

    #[test]
    fn a_new_window_keeps_its_opener_and_name_and_is_sandboxed_as_its_opener_propagates() {
        let mut arena = RealmArena::default();
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        document(&mut arena, 0);
        assert_eq!(arena.new_window(0, "http://a.test/p", units("w"), true), NewWindow { opener: true, name: units("w"), sandbox: 0 });
        assert_eq!(arena.new_window(0, "", Vec::new(), false), NewWindow { opener: false, name: Vec::new(), sandbox: 0 });
        // (…a blob: URL no registry knows the partition of is its own: its opener kept)
        assert!(arena.new_window(0, "blob:http://a.test/0b0e3e7c", Vec::new(), true).opener);
        arena.enter(0);
        let flags = crate::sandbox::sandboxing(None, Some("allow-popups"));
        arena.location.sandbox = flags;
        assert_eq!(arena.new_window(0, "http://a.test/p", Vec::new(), true).sandbox, flags);
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-popups allow-popups-to-escape-sandbox"));
        assert_eq!(arena.new_window(0, "http://a.test/p", Vec::new(), true).sandbox, 0);
    }

    #[test]
    fn a_target_keyword_is_matched_ascii_case_insensitively() {
        assert_eq!(target_keyword(""), TARGET_SELF);
        assert_eq!(target_keyword("_SELF"), TARGET_SELF);
        assert_eq!(target_keyword("_Top"), TARGET_TOP);
        assert_eq!(target_keyword("_parent"), TARGET_PARENT);
        assert_eq!(target_keyword("_BLANK"), TARGET_BLANK);
        // (…a name, any other — one a Unicode case folding would make a keyword too)
        assert_eq!(target_keyword("_ſelf"), TARGET_NAME);
        assert_eq!(target_keyword("_blank "), TARGET_NAME);
        assert_eq!(target_keyword("frame"), TARGET_NAME);
    }

    #[test]
    fn a_popup_window_is_requested_by_any_feature_but_a_whole_browsers() {
        let popup = |features| popup_requested(&tokenize_features(features));
        assert!(!popup("") && !popup("noopener,noreferrer") && !popup("popup=0,location=no"));
        assert!(popup("popup") && popup("noopener,popup") && popup("location=yes") && popup("resizable") && popup("left=0"));
        assert!(!popup("location,menubar,scrollbars,status") && !popup("toolbar,menubar,resizable,scrollbars,status"));
        assert!(popup("location,menubar,resizable=no,scrollbars,status") && popup("location,menubar,scrollbars"));
    }
    #[test]
    fn the_window_is_asked_at_a_position_by_either_name() {
        let position = |features| features_position(&tokenize_features(features));
        assert_eq!(position("left=141, screenY = 3"), [141, 3]);
        assert_eq!(position("top=x"), [0, 0]);
        assert_eq!(position("left=-204,top=5000"), [0, 767]);
    }
    #[test]
    fn the_open_features_are_tokenized_and_their_booleans_parsed() {
        assert_eq!(open_features(""), 0);
        assert_eq!(open_features("noopener"), OPEN_NOOPENER);
        assert_eq!(open_features(" NoOpener = YES "), OPEN_NOOPENER);
        assert_eq!(open_features("width=100,noopener"), OPEN_NOOPENER);
        assert_eq!(open_features("noopener=1px"), OPEN_NOOPENER);
        assert_eq!(open_features("noreferrer"), OPEN_NOOPENER | OPEN_NOREFERRER);
        // (…a value that is no boolean nor an integer, or 0, unset; a later one of a name the one it has)
        assert_eq!(open_features("noopener=no"), 0);
        assert_eq!(open_features("noopener=0"), 0);
        assert_eq!(open_features("noopener,noopener=0"), 0);
        // (…`=`, `,` and whitespace all separate: a name with no value after its `,` is set)
        assert_eq!(open_features("noopener,width=0"), OPEN_NOOPENER);
        assert_eq!(open_features("noopener=,x"), OPEN_NOOPENER);
        assert_eq!(open_features("noopener x"), OPEN_NOOPENER);
        assert_eq!(open_features("=noopener=no"), 0);
        assert_eq!(open_features("noopenerx"), 0);
    }
}

