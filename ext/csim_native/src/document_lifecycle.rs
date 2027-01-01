// A document's load lifecycle (HTML "the end", "update the current document readiness", "completely finish loading",
// "abort a document", the document open steps): its readiness, the DOMContentLoaded and the load "the end" queues for it,
// its being completely loaded — kept with the document's state (document_state.rs) and decided here.
// The bindings ask what is due and fire what that says (bridge.entry.js `loadDocument`, `realmHooks.taskOfTheEnd`,
// `fireWindowLoad`); the events are theirs, the decisions are the engine's.

use crate::dom::{nid_arg, realm_id, NodeId};
use crate::frame_navigation::LOAD_DELAYED;
use crate::navigation_timing::{DOM_COMPLETE, DOM_INTERACTIVE};

pub(crate) const READY_LOADING: u32 = 0;
const READY_INTERACTIVE: u32 = 1;
pub(crate) const READY_COMPLETE: u32 = 2;

#[derive(Clone, Copy)]
pub(crate) struct Lifecycle {
    // Its readiness (HTML "current document readiness"): 0 loading, 1 interactive, 2 complete.
    pub(crate) ready: u32,
    // The number of the document loaded into the Document object — one is used again: a reload in place, the initial
    // about:blank's Window a navigation to a document of its origin keeps, a `document.open()` — what "the end"'s tasks
    // name the document they are for by, a later one's none of theirs (`DocumentStates::next_generation`).
    generation: u32,
    // …and the number it was given as it began to load, which a `document.open()` leaves: what tells whether the
    // document was there as something was done (storage_areas.rs `storage_event_targets`).
    began: u32,
    // Its DOMContentLoaded fired (HTML "the end" step 6, a task), its load fired at its window (step 9, a task once nothing
    // delays it), and its being completely loaded (HTML "completely finish loading": after `pageshow`). (Its page showing,
    // step 9's too, is kept nowhere: what alone reads it is "unload a document", whatever it is — platform-globals.js
    // `fireWindowUnload`.)
    content_loaded: bool,
    load_fired: bool,
    pub(crate) completely_loaded: bool,
    // Its first rendering update came (HTML "has been revealed"): what fired its `pagereveal`, once.
    pub(crate) revealed: bool,
    // Opened (HTML document open steps) since it was loaded: what is written into it the document "the end" is owed for
    // from then on, whose load its container's follows — but where its mute iframe load flag is set: opened while its
    // container's `load` was being fired, the load its written document comes to fires none at that container.
    opened: bool,
    mute_iframe_load: bool,
    // Its window's `load` is being fired (`docLoadNext`'s `DOC_LOAD_FIRE` to `DOC_LOAD_SHOW`) — and it was opened as
    // that was: the load its written document comes to fires none at its window either. HTML's "the end" fires it with
    // no such condition, and asserts the page is not showing, which one opened in its own load handler is about to be:
    // a case its steps do not cover, where Chrome and Firefox both fire no second `load` (csim-bench rvpp
    // `q22_onload_write`).
    load_firing: bool,
    mute_load: bool,
    // Its container's document's load waits on what was written into it (`hold_written_load`) — let go of where that is
    // over and the document was not closed (`release_written_load`).
    written_hold: bool,
    // …and whether for as long as it is open (`hold_opened_load`).
    opened_hold: bool,
    // Its DOMContentLoaded's task over: "the end" has only its load left to do.
    content_loaded_over: bool,
    // …and whether its load was asked for while its `DOMContentLoaded` was being fired, which it follows.
    load_awaits_content: bool,
    // How many aborts have come to it: what a fetch of its begun before the last of them finds cancelled.
    aborts: u32,
    // Aborted while its parser was active (HTML "navigate" → "abort a document and its descendants" → "abort a parser"):
    // "the end" runs for it no more — no DOMContentLoaded, no load of its own, none at its container.
    aborted: bool,
    // …or past its parse, its load yet to fire: what "the end" has left of it goes on, but for that load, which comes to
    // nothing (`abort`).
    load_canceled: bool,
    // Its load, due, waits for a navigation planned before it (frame_navigation.rs `navigates_before_load`), which aborts it as
    // it begins and leaves it to fire where it comes to nothing.
    awaits_navigation: bool,
    // …but one planned already as a script opened it (`open`): what is written loads ahead of it (Chrome 159, Firefox 162).
    opened_past_plan: bool,
}

// A document no parse loads (a `createHTMLDocument` one, a DOMParser's) is complete as it is made (DOM "create a
// document"), and nothing of "the end" is owed it.
impl Default for Lifecycle {
    fn default() -> Self {
        Lifecycle {
            ready: READY_COMPLETE,
            generation: 0,
            began: 0,
            content_loaded: false,
            load_fired: false,
            completely_loaded: false,
            revealed: false,
            opened: false,
            mute_iframe_load: false,
            load_firing: false,
            mute_load: false,
            written_hold: false,
            opened_hold: false,
            content_loaded_over: false,
            load_awaits_content: false,
            aborts: 0,
            aborted: false,
            load_canceled: false,
            awaits_navigation: false,
            opened_past_plan: false,
        }
    }
}

impl Lifecycle {
    pub(crate) fn generation(self) -> u32 {
        self.generation
    }
    pub(crate) fn began(self) -> u32 {
        self.began
    }
    // How many aborts have come to it.
    pub(crate) fn aborts(self) -> u32 {
        self.aborts
    }
    // A document begins to load into the Document object (HTML "create and initialize a Document object", the parse
    // that follows), numbered `generation`: loading, nothing of "the end" done for it.
    pub(crate) fn begin(&mut self, generation: u32) {
        *self = Lifecycle { ready: READY_LOADING, generation, began: generation, ..Lifecycle::default() };
    }
    // HTML "update the current document readiness" to `ready`: whether that changed it — what fires `readystatechange`,
    // the bindings' to fire.
    fn update_readiness(&mut self, ready: u32) -> bool {
        std::mem::replace(&mut self.ready, ready) != ready
    }
    // Whether a script opened it (`document.open()`).
    pub(crate) fn is_opened(&self) -> bool {
        self.opened
    }
    // HTML "the end" step 3: `interactive` from `loading` — whether that changed its readiness (none of a document past it).
    pub(crate) fn the_end(&mut self) -> bool {
        self.ready == READY_LOADING && self.update_readiness(READY_INTERACTIVE)
    }
    // HTML "abort a document", up to its load: its parser aborted, where that is active; past its parse, the load it was to
    // fire. (HTML's steps leave it that load, a parse that is over being no active parser. Chrome 159 and Firefox 162 both drop
    // it, for a `stop()` and for a navigation of its navigable, one that makes no document too: a 204, a download.) Where a
    // script holds "the end" that never comes (`waits`, script_lists.rs `end_waits`), it goes no further, as where its parser
    // is aborted: no DOMContentLoaded either (Chrome; Firefox fires it).
    //
    // Whether it aborted either. Its readiness is the bindings' to step on, firing `readystatechange` (`docAbortStep`), and one
    // left waiting on its frames alone the caller's to spare, a `stop()` leaving it its load (`abort_parser_op`).
    pub(crate) fn abort(&mut self, waits: bool) -> bool {
        if self.load_fired || self.is_load_aborted() || self.ready == READY_COMPLETE {
            return false;
        }
        if self.ready == READY_LOADING || waits {
            self.aborted = true;
        } else {
            self.load_canceled = true;
        }
        true
    }
    // HTML "abort a document" of a destroyed one: its active parser aborted, whatever its parse had got to.
    pub(crate) fn abort_active_parser(&mut self) {
        self.aborted = true;
    }
    // Whether it is completely loaded: a navigation of its frame's attributes replaces its entry until then.
    pub(crate) fn is_completely_loaded(&self) -> bool {
        self.completely_loaded
    }
    // Whether its parser was aborted: nothing of "the end" is run for it.
    pub(crate) fn is_aborted(&self) -> bool {
        self.aborted
    }
    // Whether its load never fires: its parser aborted, or what "the end" had left of it (`abort`).
    pub(crate) fn is_load_aborted(&self) -> bool {
        self.aborted || self.load_canceled
    }
    // Whether its `DOMContentLoaded` has fired, or begun to.
    pub(crate) fn is_content_loaded(&self) -> bool {
        self.content_loaded
    }
    // Whether its load has fired, or begun to: nothing more delays it.
    pub(crate) fn is_load_fired(&self) -> bool {
        self.load_fired
    }
    // Whether it was written, its container's load to follow its own — its container's document's held by it, a load fired
    // before "the end"'s task is (a frame removed as its DOMContentLoaded was fired) the container's too.
    pub(crate) fn owes_container_load(&self) -> bool {
        self.written_hold && !self.mute_iframe_load && !self.mute_load
    }
    // Whether it is being parsed: loading, its parser not aborted.
    pub(crate) fn is_parsing(&self) -> bool {
        self.ready == READY_LOADING && !self.aborted
    }
    // HTML document open steps: a document of its own written into it from here, numbered `generation` — "the end" of its
    // parse owed nothing of what the last one had (a task of that one's still queued, for its number, fires nothing) —
    // its container's load muted where it was being fired as it was opened, and loading again: whether that changed its
    // readiness. (…its active parser's "was aborted" none to reset: HTML never resets it, and an open of a document whose
    // parser was aborted returns before it gets here — `markup_steps`)
    // (`planned`: a navigation of its navigable was planned to come before the load of the one it was, `navigates_before_load`)
    fn open(&mut self, generation: u32, muted: bool, planned: bool) -> bool {
        self.generation = generation;
        self.content_loaded = false;
        self.load_fired = false;
        self.completely_loaded = false;
        self.opened = true;
        self.content_loaded_over = false;
        self.load_awaits_content = false;
        self.load_canceled = false;
        self.awaits_navigation = false;
        self.opened_past_plan = planned;
        // (…HTML's mute iframe load flag, which nothing unsets; an open as its own window's `load` is fired mutes the load
        // of what THAT open writes alone, at its window and at its container — `load_due` — a later open's fires again:
        // Chrome and Firefox `fw-load1 fload1 load … fw-load3 fload2`, rvpp `z13`, `k01_self_open_then_later`)
        self.mute_iframe_load |= muted;
        self.mute_load = self.load_firing;
        self.update_readiness(READY_LOADING)
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "renewDocument", renew_op);
    crate::dom::register(scope, ns, "docLoadBegin", load_begin);
    crate::dom::register(scope, ns, "docOpen", open);
    crate::dom::register(scope, ns, "docMarkupSteps", markup_steps_op);
    crate::dom::register(scope, ns, "docContentLoadedDue", content_loaded_due);
    crate::dom::register(scope, ns, "docContentLoadedEnd", content_loaded_end);
    crate::dom::register(scope, ns, "docLoadDue", load_due);
    crate::dom::register(scope, ns, "docLoadNext", load_next);
    crate::dom::register(scope, ns, "svgsHearingLoad", svgs_hearing_load);
    crate::dom::register(scope, ns, "docReleaseWrittenLoad", release_written_load_op);
    crate::dom::register(scope, ns, "docFinishLoading", finish_loading);
    crate::dom::register(scope, ns, "docCompletelyLoaded", completely_loaded);
    crate::dom::register(scope, ns, "docLoadFired", load_fired);
    crate::dom::register(scope, ns, "docAbortParser", abort_parser_op);
    crate::dom::register(scope, ns, "docLoadAborted", load_aborted);
    crate::dom::register(scope, ns, "loadsLeftByNavigations", loads_left_by_navigations);
    crate::dom::register(scope, ns, "letContainerLoad", let_container_load);
    crate::dom::register(scope, ns, "docParserAborted", parser_aborted);
    crate::dom::register(scope, ns, "docAbortStep", abort_step);
    crate::dom::register(scope, ns, "docCompleteInitial", complete_initial);
}

fn lifecycle_of<'s>(scope: &'s mut v8::PinScope<'_, '_>, doc: NodeId) -> &'s mut Lifecycle {
    crate::dom::dom(scope).arena.document_states.lifecycle_mut(doc)
}

// What the document about to load into a realm begins with (HTML "create and initialize a Document object"): its referrer,
// its navigation's — none for one no navigation that sent one made — the referrer policy of its policy container ('' none
// set: the default's), and its Last-Modified time (epoch ms, its response's) — none for one no response gave one.
#[derive(Default)]
pub(crate) struct PendingDocument {
    referrer: Option<String>,
    referrer_policy: String,
    last_modified: Option<f64>,
    language: Option<String>,
}

// What the document about to load into realm `cid` begins with, told so as it is created (document_init.rs
// `documentCreate`) — an empty text none, a time that is no number none.
pub(crate) fn pend_document(arena: &mut crate::dom::RealmArena, cid: i32, referrer: Option<String>, policy: Option<String>, last_modified: Option<f64>, language: Option<String>) {
    let pending = PendingDocument {
        referrer: referrer.filter(|t| !t.is_empty()),
        referrer_policy: policy.unwrap_or_default(),
        last_modified: last_modified.filter(|t| t.is_finite()),
        language: language.filter(|t| !t.is_empty()),
    };
    if let Some(state) = arena.realm_state_mut(cid) {
        state.pending_document = pending;
    }
}

// __dom.renewDocument(docNid): the calling realm's document, which a realm kept for its window's next one of its origin
// (v8_runtime.rb `reuse_window_realm`), left as a new Document is, what the engine holds of it: its origin a new one (no
// `document.domain` written to it), the observers registered on it let go of, its design mode off, visible (the unload of
// the initial one hid that), its initial about:blank one no more, and no credential request active for it.
fn renew_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    crate::realm_location::renew_origin(arena, cid);
    crate::mutation_observers::forget_targets_in(arena, doc);
    arena.renew_fullscreen(cid);
    let renewed = crate::dom::STATE_DESIGN_MODE | crate::dom::STATE_HIDDEN | crate::dom::STATE_INITIAL_ABOUT_BLANK;
    let had = arena.get(doc).map_or(0, |n| n.state);
    if had & renewed != 0 {
        arena.set_state(doc, had & !renewed);
    }
    if let Some(state) = arena.realm_state_mut(cid) {
        state.webauthn_request = None;
    }
}

// __dom.docLoadBegin(docNid, subresources) -> the number of the document the calling realm's Document object begins to
// load (its `Lifecycle::begin`): what the last document loaded into it had let go of — the realm's load delay, its load
// gates (their elements belong to a document being replaced: left in, they would pile up one dead gate per navigation),
// its preloads, its declarative refresh (it refreshes no more as its last did, and may again), its
// throw-on-dynamic-markup-insertion counter (a write() that V8 termination aborted skips the finally that brings it
// down, and every later write() of a reused document would throw), the scroll offset its root kept (a full document
// load resets it, as a new tab is), its hovered element (a stale one would keep matching `:hover` against detached
// nodes), its mode (an XML or a text parse says none, `load_anew`), what its style engine was handed (sheet_owners.rs
// `forget_cascade_key`), the sheets it fetched and their loads (sheet_fetch.rs `forget`) — its rule set's generation
// moved past theirs — its inert template document, and its font downloads under way (font_files.rs `drop_flights`) —
// and what it begins with taken (`pend_document`), none where none was told: no part of it a previous document's.
fn load_begin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let cid = realm_id(scope);
    crate::documents::forget_template_document(scope, doc);
    let arena = crate::dom::realm(scope, cid);
    let pending = match arena.realm_state_mut(cid) {
        Some(state) => {
            state.load_delay = 0;
            state.load_gates.forget();
            state.refresh_pending = None;
            std::mem::take(&mut state.pending_document)
        }
        None => PendingDocument::default(),
    };
    arena.forget_preloads(doc);
    arena.document_states.set_will_refresh(doc, false);
    if let Some(root) = crate::scroll_boxes::document_element(arena, doc) {
        crate::geometry::unscroll(arena, root);
    }
    arena.document_states.set_text(doc, crate::document_state::TEXT_REFERRER, pending.referrer);
    arena.document_states.set_text(doc, crate::document_state::TEXT_LANGUAGE, pending.language);
    crate::url_ops::inherit_referrer_policy(arena, doc, &pending.referrer_policy);
    crate::pointer::set_hovered(arena, doc, None);
    crate::sheet_owners::forget_cascade_key(arena, cid);
    arena.generations.bump(crate::dom::GEN_CASCADE);
    if arena.document_states.lifecycle(doc).generation() != 0 {
        arena.document_succeeded(cid);
    }
    let states = &mut arena.document_states;
    states.load_anew(doc, pending.last_modified);
    let generation = states.next_generation();
    states.lifecycle_mut(doc).begin(generation);
    rv.set_uint32(generation);
    crate::navigation_timing::loading(crate::dom::dom(scope), cid);
    crate::sheet_fetch::forget(scope, cid);
    crate::font::forget_wanted(cid);
    if let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) {
        let _ = crate::font_files::drop_flights(scope, cid, host, false);
    }
}

// The steps of dynamic markup insertion (HTML §8.4): the document open steps, the document write steps, the document close
// steps — what each does first is the engine's to say (`markup_steps`), and what the open steps leave the document and
// its parser with (`open`); emptying the document and running the parser are the bindings' (dom-nodes.js
// `Document#_open`, html-tree-builder.js).
const STEPS_OPEN: u32 = 0;
const STEPS_WRITE: u32 = 1;
const STEPS_CLOSE: u32 = 2;
// What they do first: return, nothing done; go on — open it, write at the insertion point the script-created parser's
// input ends at, end that parser's input; write at the insertion point of the script its active parser runs; open it
// and then write, there being no insertion point; or throw — an InvalidStateError of an XML document or a raised
// throw-on-dynamic-markup-insertion counter, a SecurityError of a document of another origin than the entry document's.
const MARKUP_RETURN: u32 = 0;
const MARKUP_GO: u32 = 1;
const MARKUP_AT_SCRIPT: u32 = 2;
const MARKUP_OPEN_FIRST: u32 = 3;
const MARKUP_THROW_XML: u32 = 4;
const MARKUP_THROW_COUNTER: u32 = 5;
const MARKUP_THROW_ORIGIN: u32 = 6;
// …with, where it goes on, whether the document's script-created parser runs under the bindings' stream hooks: theirs
// to run it with (html_parse.rs `ActiveParser::streaming`), as the engine decided as it made it — and, from bit
// `MARKUP_PARSER_SHIFT` up, which parse its active parser is, the one to write into or close (0: none).
const MARKUP_STREAMING: u32 = 8;
const MARKUP_PARSER_SHIFT: u32 = 4;
const _: () = assert!(crate::html_parse::MAX_PARSE_ID <= u32::MAX >> MARKUP_PARSER_SHIFT);
#[derive(Clone, Copy, Default)]
struct MarkupFacts {
    xml: bool,
    counter_raised: bool,
    other_origin: bool,
    // Its active parser runs a script — its script nesting level above zero — and is a script-created parser.
    script_running: bool,
    script_created: bool,
    unloading: bool,
    parser_aborted: bool,
    destructive_ignored: bool,
}
// The spec's order is the contract (bailout-exception-vs-return-origin): the throws first, an XML document's before the
// counter's before the origin's (open's own: "same origin" with the entry document, which no `document.domain` write
// moves); then what returns. Write has an insertion point where its active parser runs a script or is a script-created
// one, and opens the document where it has none — unless that would be ignored, its unload counter or its
// ignore-destructive-writes counter raised; close ends a script-created parser's input alone.
fn markup_steps(steps: u32, facts: MarkupFacts) -> u32 {
    if facts.xml {
        return MARKUP_THROW_XML;
    }
    if facts.counter_raised {
        return MARKUP_THROW_COUNTER;
    }
    match steps {
        STEPS_OPEN if facts.other_origin => MARKUP_THROW_ORIGIN,
        STEPS_OPEN if facts.script_running || facts.unloading || facts.parser_aborted => MARKUP_RETURN,
        STEPS_OPEN => MARKUP_GO,
        STEPS_WRITE if facts.parser_aborted => MARKUP_RETURN,
        STEPS_WRITE if facts.script_running => MARKUP_AT_SCRIPT,
        STEPS_WRITE if facts.script_created => MARKUP_GO,
        STEPS_WRITE if facts.unloading || facts.destructive_ignored => MARKUP_RETURN,
        STEPS_WRITE => MARKUP_OPEN_FIRST,
        STEPS_CLOSE if facts.script_created => MARKUP_GO,
        _ => MARKUP_RETURN,
    }
}
// __dom.docMarkupSteps(docNid, steps, entryRealm) -> `markup_steps` of the document as it is — `entryRealm` the entry
// settings object's (-1: no script's), which the open steps alone ask — with `MARKUP_STREAMING` and its active parser.
// (…a call per `document.write`, which a page may make thousands of: one lookup of the document's state)
fn markup_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_uint32(MARKUP_RETURN) };
    let steps = args.get(1).uint32_value(scope).unwrap_or(STEPS_OPEN);
    let entry = args.get(2).int32_value(scope).unwrap_or(-1);
    let Some(cid) = crate::dom::dom(scope).arena.get(doc).map(|n| n.realm) else { return rv.set_uint32(MARKUP_RETURN) };
    let other_origin = steps == STEPS_OPEN && entry >= 0 && entry != cid && !crate::realm_location::realms_same_origin(scope, entry, cid);
    let state = crate::dom::dom(scope).arena.document_states.markup(doc);
    let active = crate::html_parse::active_parser(scope, doc, state.parser);
    let arena = &crate::dom::dom(scope).arena;
    let facts = MarkupFacts {
        xml: !crate::document_state::is_html(arena, Some(doc)),
        counter_raised: state.insertions > 0,
        other_origin,
        script_running: active.script_running,
        script_created: active.script_created,
        unloading: arena.realm_document(cid) == Some(doc) && arena.unloading(cid),
        parser_aborted: state.parser_aborted,
        destructive_ignored: state.destructive_ignored > 0,
    };
    let parser = if active.live { state.parser } else { 0 };
    rv.set_uint32(markup_steps(steps, facts) | if active.streaming { MARKUP_STREAMING } else { 0 } | parser << MARKUP_PARSER_SHIFT);
}

// What the document open steps answer (`docOpen`): its readiness changed, its URL moved, its script-created parser runs
// under the bindings' stream hooks, its container's document's load held for it no more — and, from bit
// `OPENED_PARSER_SHIFT` up, which parse that parser is (0: none made).
const OPENED_READY_CHANGED: u32 = 1;
const OPENED_URL_MOVED: u32 = 2;
const OPENED_STREAMING: u32 = 4;
const OPENED_LOAD_RELEASED: u32 = 8;
const OPENED_PARSER_SHIFT: u32 = 4;
const _: () = assert!(crate::html_parse::MAX_PARSE_ID <= u32::MAX >> OPENED_PARSER_SHIFT);
// __dom.docOpen(docNid, entryRealm) -> `OPENED_*`: HTML document open steps 12-18, once the bindings have stopped its
// navigable's loading, erased its listeners and handlers and emptied it — `entryRealm` the entry settings object's. Its
// URL the entry document's (`take_entry_url`); it no initial about:blank any more (a navigation of its window after makes
// a Window of its own); its container's load muted where that container's "iframe load in progress" flag is set (its
// `load` being fired now); in no-quirks mode; a script-created parser its active parser (html_parse.rs
// `begin_script_created`) — a document of its own written into it from here, "the end" of its parse owed nothing of what
// the last one had (`Lifecycle::open`) — and loading.
fn open(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let entry = args.get(1).int32_value(scope).unwrap_or(-1);
    let Some(cid) = crate::dom::dom(scope).arena.get(doc).map(|n| n.realm) else { return rv.set_uint32(0) };
    let moved = take_entry_url(scope, doc, cid, entry);
    let arena = crate::dom::realm(scope, cid);
    if let Some(state) = arena.get(doc).map(|n| n.state) {
        arena.set_state(doc, state & !crate::dom::STATE_INITIAL_ABOUT_BLANK);
    }
    let own = arena.realm_document(cid) == Some(doc);
    if own {
        arena.document_succeeded(cid);
        crate::session_history::frames_written_anew(arena, cid);
    }
    // (…the container whose navigable's active document it is, which another's load does not mute)
    let container = arena.live_container(cid).filter(|&c| own && arena.frame_realm(c) == Some(cid));
    let muted = container.is_some_and(|c| arena.frame_nav_has(c, crate::frame_navigation::LOAD_IN_PROGRESS));
    arena.document_states.set_mode(doc, 0);
    let streaming = own && arena.document_states.has_browsing_context(doc);
    // (…an iframe srcdoc document's: its URL `about:srcdoc` — the realm's own document's its realm's where it carries none)
    let url = if own { Some(arena.document_url(doc, false)) } else { arena.document_states.text(doc, crate::document_state::TEXT_URL).map(str::to_owned) };
    let srcdoc = url.as_deref().is_some_and(crate::url_ops::url_matches_about_srcdoc);
    let parser = crate::html_parse::begin_script_created(scope, cid, doc, streaming, srcdoc);
    let arena = crate::dom::realm(scope, cid);
    if let Some(container) = container {
        // (…a form its document submitted in itself goes nowhere, Chrome 159 and Firefox 162; and its container's load, which
        // the document it was gave up, is what is written's to fire)
        if arena.frame_navigations.submits_itself(container, cid) {
            arena.frame_navigations.drop_submission_into(container);
        }
        if !muted && arena.document_states.lifecycle(doc).is_load_aborted() {
            arena.owe_container_load(container);
        }
    }
    let planned = own && arena.navigates_before_load(cid);
    let states = &mut crate::dom::dom(scope).arena.document_states;
    let generation = states.next_generation();
    let changed = states.lifecycle_mut(doc).open(generation, muted, planned);
    // (…what the document it was held its container's document's load with — a script its parser was paused for, a
    // deferred one "the end" waited on — gone with it)
    let arena = crate::dom::realm(scope, cid);
    let mut released = release_written_load(arena, cid, doc);
    // (…and held from here for as long as this one is open, but where it is opened as that container's own load is fired)
    if !muted {
        hold_opened_load(arena, cid, doc);
        released &= !arena.document_states.lifecycle(doc).opened_hold;
    }
    let flag = |on: bool, bit: u32| if on { bit } else { 0 };
    let flags = flag(changed, OPENED_READY_CHANGED) | flag(moved, OPENED_URL_MOVED) | flag(streaming, OPENED_STREAMING) | flag(released, OPENED_LOAD_RELEASED);
    rv.set_uint32(flags | parser << OPENED_PARSER_SHIFT);
}
// HTML document open steps 12: a fully active document a script of another one opens takes the URL of that one — the
// entry realm's document — its fragment excluded (WPT url.window.js, url-fragment.window.js; Chrome, Firefox), its
// location's origin the URL's from then on but its own origin unchanged (`RealmLocation::take_document_url`), and no
// about base URL; one no longer active, or opened by its own script, keeps its own. A frame's session history entry is
// made where it has none, at the URL it is leaving, which a reload goes to: the document's URL moves, its entry's does
// not. Whether its URL moved.
fn take_entry_url(scope: &mut v8::PinScope<'_, '_>, doc: NodeId, cid: i32, entry: i32) -> bool {
    if entry < 0 || entry == cid {
        return false;
    }
    let arena = crate::dom::realm(scope, cid);
    if !arena.document_fully_active(doc) || arena.is_dropped(entry) {
        return false;
    }
    let Some(entry_doc) = arena.realm_document(entry) else { return false };
    let url = arena.document_url(entry_doc, false);
    let url = url.split('#').next().unwrap_or_default();
    if url == arena.document_url(doc, false) {
        return false;
    }
    if arena.top_level_realm(cid) != cid {
        crate::session_history::ensure_frame_entry(arena, cid);
    }
    arena.location.take_document_url(url);
    arena.note_state_changed();
    arena.document_states.set_text(doc, crate::document_state::TEXT_ABOUT_BASE, None);
    true
}

// __dom.docContentLoadedDue(docNid, generation) -> whether "the end"'s DOMContentLoaded task for document `generation`
// fires it — taken: the document is that one still, not aborted, and none was fired for it.
fn content_loaded_due(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let generation = args.get(1).uint32_value(scope).unwrap_or(0);
    let lc = lifecycle_of(scope, doc);
    let due = lc.generation == generation && lc.ready != READY_LOADING && !lc.aborted && !lc.content_loaded;
    lc.content_loaded |= due;
    rv.set_bool(due);
    if due {
        let cid = realm_id(scope);
        crate::navigation_timing::reached(scope, cid, doc, crate::navigation_timing::CONTENT_LOADED_START);
    }
}

// __dom.docContentLoadedEnd(docNid) -> whether its load was asked for meanwhile, and is now due (`load_due_now`): "the
// end"'s DOMContentLoaded task for the document over.
fn content_loaded_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let lc = lifecycle_of(scope, doc);
    lc.content_loaded_over = true;
    rv.set_bool(std::mem::take(&mut lc.load_awaits_content));
    let cid = realm_id(scope);
    crate::navigation_timing::reached(scope, cid, doc, crate::navigation_timing::CONTENT_LOADED_END);
    crate::document_scroll::scroll_content_loaded(scope, cid, doc);
}

// Whether "the end"'s load task is due (`docLoadDue`): not, for a parsed document, or for a written one — whose
// container's load follows its own, but where it was muted.
const NOT_DUE: u32 = 0;
pub(crate) const DUE_PARSED: u32 = 1;
pub(crate) const DUE_WRITTEN: u32 = 2;
const DUE_WRITTEN_MUTED: u32 = 3;

// __dom.docLoadDue(docNid, generation) -> whether "the end"'s load task for document `generation` is due, and for what
// document: the document is that one still, past its parse (interactive), and its load not fired yet.
fn load_due(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_uint32(NOT_DUE) };
    let generation = args.get(1).uint32_value(scope).unwrap_or(0);
    let lc = lifecycle_of(scope, doc);
    rv.set_uint32(match () {
        _ if lc.generation != generation || lc.ready != READY_INTERACTIVE || lc.load_fired => NOT_DUE,
        _ if !lc.opened => DUE_PARSED,
        _ if lc.mute_iframe_load || lc.mute_load => DUE_WRITTEN_MUTED,
        _ => DUE_WRITTEN,
    });
}

// HTML "the end", its last steps, as the task of a document's load runs them (bridge.entry.js `fireWindowLoad`), one at
// a time — what the bindings do next, `__dom.docLoadNext(phase, runGate) -> what + 16 * phase`, then coming back with
// the phase it names: its DOMContentLoaded where that is still to fire (a frame's build fires its load as it ends,
// before any task of its own: `DOC_LOAD_CONTENT_LOADED`); its style resolved and the images and faces it uses begun
// loading, which its load waits for, where it is not completely loaded (`DOC_LOAD_FLUSH`: HTML leaves open which CSS
// fetches delay the load event, csswg-drafts#1088 — Chrome 156 and Firefox 159 both hold the load for a CSS background
// image, measured 2026-11-01); then its load gates run (`runGate(id)` each: load_gates.rs `flush`) and its load due or
// not (`load_due_now`) — asked again, where something it waits for is in flight, once a frame lazy loading put off that no
// rendering update has looked at was looked at (`DOC_LOAD_LOOK`), as by the one a browser runs meanwhile, ahead of what
// the gates run: one near the viewport delays it from here on — none where it fired already, or something delays it still
// (fired once nothing does), its parent's asked about it (`DOC_LOAD_ASK_PARENT`) where a navigation aborted it; else
// its readiness `complete` (`DOC_LOAD_READY` where that changed it), its load at its window (`DOC_LOAD_FIRE`: from
// here until its page shows a `document.open()` in a handler mutes the load of what is written,
// `Lifecycle::mute_load`, the place of its parent's load, which it delays, kept for it — ahead of what its handlers
// and its container's queue, as the browsers that fire the parent's load in this task have it: timers.rs
// `Timers::load_place`), `pageshow` as its page shows (`DOC_LOAD_SHOW`), "completely finish loading"
// (`DOC_LOAD_FINISH`: the bindings begin the declarative refresh that waited for it, `docFinishLoading`), its
// FontFaceSet pending on the environment no more (`DOC_LOAD_FONTS`), its navigation timing entry queued where one is
// observed (`DOC_LOAD_ENTRY`), and its parent's load asked about again — or, a document opened as its window's `load`
// was being fired, no `load` of its own: its readiness complete, its parent's asked about. Over with `DOC_LOAD_OVER`,
// its load fired by none of it, or `DOC_LOAD_FIRED`.
const DOC_LOAD_OVER: u32 = 0;
const DOC_LOAD_FIRED: u32 = 1;
const DOC_LOAD_CONTENT_LOADED: u32 = 2;
const DOC_LOAD_FLUSH: u32 = 3;
const DOC_LOAD_ASK_PARENT: u32 = 4;
const DOC_LOAD_READY: u32 = 5;
const DOC_LOAD_FIRE: u32 = 6;
const DOC_LOAD_SHOW: u32 = 7;
const DOC_LOAD_FINISH: u32 = 8;
const DOC_LOAD_FONTS: u32 = 9;
const DOC_LOAD_ENTRY: u32 = 10;
const DOC_LOAD_LOOK: u32 = 11;
// …at the phases it names.
const PHASE_BEGIN: u32 = 0;
const PHASE_FLUSH: u32 = 1;
const PHASE_DUE: u32 = 2;
const PHASE_MUTED: u32 = 3;
const PHASE_FIRE: u32 = 4;
const PHASE_SHOW: u32 = 5;
const PHASE_FINISH: u32 = 6;
const PHASE_FONTS: u32 = 7;
const PHASE_ENTRY: u32 = 8;
const PHASE_PARENT: u32 = 9;
const PHASE_OVER: u32 = 10;
const PHASE_FIRED: u32 = 11;
const PHASE_LOOKED: u32 = 12;
fn load_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let phase = args.get(0).uint32_value(scope).unwrap_or(PHASE_OVER);
    let cid = realm_id(scope);
    let step = |what: u32, next: u32| what + 16 * next;
    rv.set_uint32(step(DOC_LOAD_OVER, PHASE_OVER));
    let Some(doc) = crate::dom::realm(scope, cid).realm_document(cid) else { return };
    rv.set_uint32(match phase {
        PHASE_BEGIN => step(DOC_LOAD_CONTENT_LOADED, PHASE_FLUSH),
        PHASE_FLUSH if !lifecycle_of(scope, doc).completely_loaded => step(DOC_LOAD_FLUSH, PHASE_DUE),
        PHASE_FLUSH | PHASE_DUE | PHASE_LOOKED => match load_due_now(scope, cid, doc, args.get(1), phase == PHASE_LOOKED) {
            Due::Not => step(DOC_LOAD_OVER, PHASE_OVER),
            Due::Aborted => step(DOC_LOAD_ASK_PARENT, PHASE_OVER),
            Due::Look => step(DOC_LOAD_LOOK, PHASE_LOOKED),
            Due::Fire { ready_changed, muted } => {
                let next = if muted { PHASE_MUTED } else { PHASE_FIRE };
                if ready_changed { step(DOC_LOAD_READY, next) } else { load_phase(scope, cid, doc, next) }
            }
        },
        phase => load_phase(scope, cid, doc, phase),
    });
}
// __dom.svgsHearingLoad() -> the `<svg>`s of the calling realm's document, in its shadow trees too, that may have a listener of
// `load` (one with no handle has none), the inner ones first: each hears its own ahead of the window's (Chrome).
fn svgs_hearing_load(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let heard = arena.listener_types.heard("load");
    let (mut svgs, mut stack) = (Vec::new(), Vec::from_iter(arena.realm_document(cid).filter(|_| heard)));
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        if crate::svg_geometry::is_svg(n) && &*n.local_name == "svg" && n.link.handle().is_some() {
            svgs.push(id);
        }
        stack.extend(n.shadow_root);
        stack.extend(&n.children);
    }
    svgs.reverse();
    rv.set(crate::dom::nodes_value(scope, cid, &svgs));
}
// …the steps past its load due, from `phase` on.
fn load_phase(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId, phase: u32) -> u32 {
    let step = |what: u32, next: u32| what + 16 * next;
    match phase {
        PHASE_MUTED => step(DOC_LOAD_ASK_PARENT, PHASE_FIRED),
        PHASE_FIRE => {
            crate::document_scroll::scroll_loaded(scope, cid);
            lifecycle_of(scope, doc).load_firing = true;
            crate::navigation_timing::reached(scope, cid, doc, crate::navigation_timing::LOAD_START);
            let arena = &mut crate::dom::dom(scope).arena;
            if let Some(parent) = arena.parent_realm(cid) {
                arena.keep_load_place_for(cid, parent);
            }
            step(DOC_LOAD_FIRE, PHASE_SHOW)
        }
        PHASE_SHOW => {
            lifecycle_of(scope, doc).load_firing = false;
            crate::navigation_timing::reached(scope, cid, doc, crate::navigation_timing::LOAD_END);
            step(DOC_LOAD_SHOW, PHASE_FINISH)
        }
        PHASE_FINISH => step(DOC_LOAD_FINISH, PHASE_FONTS),
        PHASE_FONTS => step(DOC_LOAD_FONTS, PHASE_ENTRY),
        PHASE_ENTRY if crate::perf_timeline::navigation_observed(scope, cid) => step(DOC_LOAD_ENTRY, PHASE_PARENT),
        PHASE_ENTRY => load_phase(scope, cid, doc, PHASE_PARENT),
        PHASE_PARENT => step(DOC_LOAD_ASK_PARENT, PHASE_FIRED),
        PHASE_FIRED => step(DOC_LOAD_FIRED, PHASE_FIRED),
        _ => step(DOC_LOAD_OVER, PHASE_OVER),
    }
}
// Whether the load of realm `cid`'s document `doc` is due as its load task runs (HTML "the end" steps 8-9): not where it
// fired already, or something delays it still (its images, its frames: `load_delayed_here`); `Aborted` where a navigation
// aborted it as it parsed — its load delays its parent's no more; `Look` where something it waits for is in flight and its
// lazy frames are to be looked at first (not `looked` yet); else, its load gates run (`run_gate` each), fired from here,
// nothing delaying it, its readiness `complete` (step 9.1).
enum Due {
    Not,
    Aborted,
    Look,
    Fire { ready_changed: bool, muted: bool },
}
fn load_due_now(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId, run_gate: v8::Local<'_, v8::Value>, looked: bool) -> Due {
    let lc = lifecycle_of(scope, doc);
    if lc.load_fired {
        return Due::Not;
    }
    if lc.is_load_aborted() {
        set_load_delay(scope, cid, 0);
        return Due::Aborted;
    }
    // (…none while its parse has not reached "the end": a document `open()` replaced the parse of is loading until it is
    // closed, its load that written document's — what its parent's waits for meanwhile, as the frame's build asks here
    // whatever became of its parse; Chrome and Firefox. Nor as its `DOMContentLoaded` is being fired, one of whose handlers
    // took out the last frame it waited for: it follows that, both)
    if lc.ready == READY_LOADING || !lc.content_loaded_over {
        lc.load_awaits_content = lc.ready != READY_LOADING;
        hold_load(crate::dom::realm(scope, cid), cid);
        return Due::Not;
    }
    let arena = crate::dom::realm(scope, cid);
    let in_flight = || arena.realm_state(cid).is_some_and(|s| s.load_gates.pending()) || arena.load_delayed_here(cid);
    if !looked && arena.lazy_frames_unseen(cid) && in_flight() {
        return Due::Look;
    }
    if let Ok(run) = v8::Local::<v8::Function>::try_from(run_gate) {
        crate::load_gates::flush(scope, cid, run);
    }
    // (…a gate's work may have fired it: a frame built, whose build fired this one's load re-entrantly — or aborted it: a
    // `stop()` in an `async` script, or as a frame's server took its time)
    let arena = crate::dom::realm(scope, cid);
    let lc = arena.document_states.lifecycle(doc);
    if lc.load_fired {
        return Due::Not;
    }
    if lc.is_load_aborted() {
        set_load_delay(scope, cid, 0);
        return Due::Aborted;
    }
    // (…none where a `javascript:` URL's task, a gate above, planned the document that replaces it: Chrome and Firefox fire no
    // `load` for a document that set `location` to one as it parsed)
    if arena.navigation_plan.javascript_document_planned() {
        return Due::Not;
    }
    let navigates = !arena.document_states.lifecycle(doc).opened_past_plan && arena.navigates_before_load(cid);
    arena.document_states.lifecycle_mut(doc).awaits_navigation = navigates;
    if navigates || arena.load_delayed_here(cid) {
        hold_load(arena, cid);
        return Due::Not;
    }
    set_load_delay(scope, cid, 0);
    let lc = lifecycle_of(scope, doc);
    (lc.load_fired, lc.opened_hold) = (true, false);
    let due = Due::Fire { ready_changed: lc.update_readiness(READY_COMPLETE), muted: lc.mute_load };
    crate::navigation_timing::reached(scope, cid, doc, crate::navigation_timing::DOM_COMPLETE);
    let arena = crate::dom::realm(scope, cid);
    arena.loaded_at = arena.loaded_at.or(Some(arena.event_loop.now()));
    crate::pointer::owe_look(scope, cid);
    due
}
// A child navigable's document `doc`, opened and written into, has something of what was written delaying its load — a
// pending parsing-blocking script its parser is paused for, a deferred one "the end" waits on: its container's
// document's load waits for its own from here (HTML's iframe "delays the load event" of its node document while
// "anything is delaying the load event" of its content document; Chrome and Firefox `w t100 ext inl fload load`,
// csim-bench pp15 `p31_parent_load`).
// (…not as its own window's `load` is being fired: its container's load for the document that loaded is still to come,
// and waits for nothing written in that handler — Chrome and Firefox `fw-load1 fload1`, rvpp `z13`)
pub(crate) fn hold_written_load(arena: &mut crate::dom::RealmArena, cid: i32, doc: NodeId) {
    let contained = arena.realm_document(cid) == Some(doc) && arena.live_container(cid).is_some_and(|c| arena.frame_realm(c) == Some(cid));
    let lc = arena.document_states.lifecycle(doc);
    if contained && lc.opened && !lc.load_firing && arena.realm_state(cid).is_some_and(|s| s.load_delay == 0) {
        hold_load(arena, cid);
        arena.document_states.lifecycle_mut(doc).written_hold = true;
    }
}
// …and one a script opened, which holds it for as long as it is open (Chrome 159 and Firefox 162: until it is closed, or its
// container removed), where HTML has it that "the document open steps do not affect whether a Document is ready for
// post-load tasks or completely loaded".
pub(crate) fn hold_opened_load(arena: &mut crate::dom::RealmArena, cid: i32, doc: NodeId) {
    if arena.document_states.lifecycle(doc).ready != READY_COMPLETE {
        hold_written_load(arena, cid, doc);
        let lc = arena.document_states.lifecycle_mut(doc);
        lc.opened_hold = lc.written_hold;
    }
}
// …and let go of: what was written delays the document's load no more — its script run or dropped, the document not
// closed, or opened anew — so nothing of it delays its container's document's either, where the open itself does not
// (`hold_opened_load`). Whether it was held: the parent's load is the caller's to ask about again.
fn release_written_load(arena: &mut crate::dom::RealmArena, cid: i32, doc: NodeId) -> bool {
    let lc = arena.document_states.lifecycle_mut(doc);
    let held = !lc.opened_hold && std::mem::take(&mut lc.written_hold);
    if held {
        if let Some(state) = arena.realm_state_mut(cid).filter(|s| s.load_delay == LOAD_DELAYED) {
            state.load_delay = 0;
        }
    }
    held
}
// __dom.docReleaseWrittenLoad(docNid) -> `release_written_load` of the document, where its parser is paused for no script
// and it is loading still: a step of its script-created parser's that left it so.
fn release_written_load_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(doc).map(|n| n.realm) else { return };
    let lc = crate::dom::dom(scope).arena.document_states.lifecycle(doc);
    if !lc.written_hold || lc.ready != READY_LOADING || crate::html_parse::paused(scope, doc) {
        return;
    }
    rv.set_bool(release_written_load(crate::dom::realm(scope, cid), cid, doc));
}
// Realm `cid`'s load delayed: its parent's waits for it (a container's load owed stays owed).
fn hold_load(arena: &mut crate::dom::RealmArena, cid: i32) {
    if let Some(state) = arena.realm_state_mut(cid).filter(|s| s.load_delay == 0) {
        state.load_delay = LOAD_DELAYED;
    }
}
fn set_load_delay(scope: &mut v8::PinScope<'_, '_>, cid: i32, delay: u8) {
    if let Some(state) = crate::dom::realm(scope, cid).realm_state_mut(cid) {
        state.load_delay = delay;
    }
}

// __dom.docFinishLoading(docNid) -> the document completely loaded (HTML "completely finish loading"): the declarative
// refresh that waited for it, `[delayMs, url]`, its delay beginning now (declarative_refresh.rs) — or null for none.
fn finish_loading(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    lifecycle_of(scope, doc).completely_loaded = true;
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if arena.realm_document(cid) != Some(doc) {
        return;
    }
    if let Some(due) = arena.realm_state_mut(cid).and_then(|state| state.refresh_pending.take()) {
        rv.set(crate::declarative_refresh::refresh_value(scope, due));
    }
}

// __dom.docAbortParser(docNid, imagesCancelled, replaced) -> whether the document's parser, or what "the end" had left of
// it, was aborted now (`Lifecycle::abort`): HTML "abort a document", `stop()`'s, `imagesCancelled` whether it cancelled an
// image of the document's. Past its DOMContentLoaded, a fetch of its own cancelled means no load, a frame's does not: one with frames
// and none of its own has its load fire all the same. This follows Chrome and Firefox, as measured (rvfn
// `a_*`, `kk_pstop`, `k_pstop_t0`, `h_t0_img`, 2026-11-06), and is not derived from the text, which leaves a parse that is
// over no active parser to abort. (…but for a document a navigation of its navigable aborts, `replaced`: its load fires
// none the same — Chrome, rv-sf-probe `u_nested`)
fn abort_parser_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let images = args.get(1).is_true();
    let replaced = args.get(2).is_true();
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let own = images || replaced || arena.realm_state(cid).is_some_and(|s| s.load_gates.own_fetches());
    let frames_only = !own && arena.document_states.lifecycle(doc).content_loaded_over && arena.has_frames(cid);
    let waits = arena.end_waits(cid, doc);
    let lc = lifecycle_of(scope, doc);
    lc.aborts = lc.aborts.wrapping_add(1);
    let aborted = !frames_only && lc.abort(waits);
    if aborted {
        crate::dom::realm(scope, cid).settle_target(doc);
    }
    rv.set_bool(aborted);
}
// __dom.docLoadAborted() — the calling realm's document aborted: nothing of it delays its parent's load any more. (…its
// container's load is owed still, to the navigation that aborted it: frame_navigation.rs `navigation_finalized`)
fn load_aborted(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    set_load_delay(scope, cid, 0);
}
// __dom.loadsLeftByNavigations() -> the realms whose document's load, due, waited for a navigation that was planned before it
// and is no more — begun, which aborted it, or come to nothing: its load to be asked for again — undefined for none.
fn loads_left_by_navigations(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut crate::dom::dom(scope).arena;
    let mut left: Vec<i32> = Vec::new();
    for cid in std::iter::once(0).chain(arena.linked_frame_realms()).chain(arena.stepped_windows()) {
        let Some(doc) = arena.realm_document(cid).filter(|&doc| arena.document_states.lifecycle(doc).awaits_navigation) else { continue };
        if !arena.navigates_before_load(cid) {
            arena.document_states.lifecycle_mut(doc).awaits_navigation = false;
            left.push(cid);
        }
    }
    if !left.is_empty() {
        let items: Vec<v8::Local<v8::Value>> = left.into_iter().map(|cid| v8::Integer::new(scope, cid).into()).collect();
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    }
}
// __dom.letContainerLoad() -> whether the calling realm's document, a frame's, lets its container's document load: the task of the
// form's submission it made in itself has come (frame_navigation.rs `let_container_load`) — but where the host takes that next, or
// the document's own load waits for something still (an image of its), whose steps the load then follows: its `navigate` and
// `beforeunload` events (Chrome 159 and Firefox 162).
fn let_container_load(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(!arena.navigation_turn_next() && !arena.load_delayed_here(cid) && arena.let_container_load(cid));
}
// __dom.docParserAborted(docNid) -> whether the document's active parser was aborted: HTML's flag, which the document open
// and write steps return at, and what the parse leaves off at, "the end" none.
fn parser_aborted(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(lifecycle_of(scope, doc).aborted);
}
// __dom.docAbortStep(docNid) -> whether HTML "abort a parser" moved the aborted document's readiness on, to `interactive`
// and then to `complete` (each time a `readystatechange` to fire), false where it is there. (…one aborted past its parse
// `complete` at once, as Chrome and Firefox have it, but not ahead of its DOMContentLoaded, which it still fires)
fn abort_step(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let lc = lifecycle_of(scope, doc);
    let (next, step) = if lc.ready == READY_LOADING { (READY_INTERACTIVE, DOM_INTERACTIVE) } else { (READY_COMPLETE, DOM_COMPLETE) };
    let moved = (lc.aborted || (lc.load_canceled && lc.content_loaded)) && lc.update_readiness(next);
    if moved {
        let cid = realm_id(scope);
        crate::navigation_timing::reached(scope, cid, doc, step);
    }
    rv.set_bool(moved);
}
// __dom.docCompletelyLoaded(docNid) -> whether the document is completely loaded — before it is, a navigation it plans
// replaces its session history entry, and what waits for it waits.
fn completely_loaded(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(crate::dom::dom(scope).arena.document_states.lifecycle(doc).completely_loaded);
}

// __dom.docLoadFired(docNid) -> whether its load has fired, or begun to: nothing more delays it.
fn load_fired(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(crate::dom::dom(scope).arena.document_states.lifecycle(doc).is_load_fired());
}

// __dom.docCompleteInitial(docNid) — a new window's initial about:blank, which no parse makes (HTML "create a new
// browsing context and document"): complete and completely loaded as it is made — no DOMContentLoaded, no load, no
// `pageshow`, which only "the end" of a parse fires, nor any later.
fn complete_initial(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let lc = lifecycle_of(scope, doc);
    *lc = Lifecycle {
        ready: READY_COMPLETE,
        generation: lc.generation,
        content_loaded: true,
        load_fired: true,
        completely_loaded: true,
        ..Lifecycle::default()
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_loaded_again_owes_the_end_anew() {
        let mut lc = Lifecycle::default();
        assert_eq!(lc.ready, READY_COMPLETE);
        lc.begin(1);
        assert!(lc.update_readiness(READY_INTERACTIVE));
        lc.content_loaded = true;
        lc.load_fired = true;
        lc.begin(2);
        assert_eq!((lc.generation, lc.ready), (2, READY_LOADING));
        assert!(!lc.content_loaded && !lc.load_fired && !lc.aborted);
    }

    #[test]
    fn a_readiness_update_says_whether_it_changed_it() {
        let mut lc = Lifecycle::default();
        assert!(!lc.update_readiness(READY_COMPLETE));
        assert!(lc.update_readiness(READY_LOADING));
    }

    #[test]
    fn an_abort_is_of_the_parse_or_of_the_load_it_was_to_fire() {
        let mut lc = Lifecycle::default();
        assert!(!lc.abort(false));
        lc.begin(1);
        assert!(lc.abort(false));
        assert!(lc.is_aborted() && !lc.abort(false));
        lc.begin(2);
        assert!(!lc.is_load_aborted());
        lc.the_end();
        assert!(lc.abort(false));
        assert!(!lc.is_aborted() && lc.is_load_aborted() && !lc.abort(false));
        assert!(lc.open(3, false, false));
        assert!(!lc.is_load_aborted());
        lc.the_end();
        assert!(lc.abort(true) && lc.is_aborted());
        lc.begin(4);
        lc.the_end();
        lc.load_fired = true;
        assert!(!lc.abort(false));
    }

    #[test]
    fn an_open_document_owes_its_written_content_the_end() {
        let mut lc = Lifecycle::default();
        lc.begin(1);
        lc.update_readiness(READY_COMPLETE);
        lc.content_loaded = true;
        lc.load_fired = true;
        assert!(lc.open(2, true, false));
        assert_eq!((lc.generation, lc.began, lc.ready), (2, 1, READY_LOADING));
        assert!(!lc.content_loaded && !lc.load_fired && lc.opened && lc.mute_iframe_load);
        assert!(!lc.open(3, false, false));
        assert!(lc.mute_iframe_load);
        lc.begin(4);
        assert!(!lc.opened && !lc.mute_iframe_load);
    }
}

#[cfg(test)]
mod markup_tests {
    use super::*;

    #[test]
    fn the_steps_throw_before_they_return_in_their_order() {
        let every = MarkupFacts {
            xml: true,
            counter_raised: true,
            other_origin: true,
            script_running: true,
            script_created: true,
            unloading: true,
            parser_aborted: true,
            destructive_ignored: true,
        };
        assert_eq!(markup_steps(STEPS_OPEN, every), MARKUP_THROW_XML);
        assert_eq!(markup_steps(STEPS_OPEN, MarkupFacts { xml: false, ..every }), MARKUP_THROW_COUNTER);
        let foreign = MarkupFacts { other_origin: true, script_running: true, unloading: true, parser_aborted: true, ..Default::default() };
        assert_eq!(markup_steps(STEPS_OPEN, foreign), MARKUP_THROW_ORIGIN);
        for returns in [
            MarkupFacts { script_running: true, ..Default::default() },
            MarkupFacts { unloading: true, ..Default::default() },
            MarkupFacts { parser_aborted: true, ..Default::default() }
        ] {
            assert_eq!(markup_steps(STEPS_OPEN, returns), MARKUP_RETURN);
        }
        assert_eq!(markup_steps(STEPS_OPEN, MarkupFacts { script_created: true, destructive_ignored: true, ..Default::default() }), MARKUP_GO);
    }

    #[test]
    fn write_writes_at_an_insertion_point_and_opens_where_there_is_none() {
        // (…no origin check of write's own: its open's; an aborted parser its one return before the insertion point)
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { other_origin: true, ..Default::default() }), MARKUP_OPEN_FIRST);
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { parser_aborted: true, script_running: true, ..Default::default() }), MARKUP_RETURN);
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { script_running: true, script_created: true, ..Default::default() }), MARKUP_AT_SCRIPT);
        // (…its unload and ignore-destructive-writes counters asked only where it is to open)
        let ignoring = MarkupFacts { unloading: true, destructive_ignored: true, ..Default::default() };
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { script_running: true, ..ignoring }), MARKUP_AT_SCRIPT);
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { script_created: true, ..ignoring }), MARKUP_GO);
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { destructive_ignored: true, ..Default::default() }), MARKUP_RETURN);
        assert_eq!(markup_steps(STEPS_WRITE, MarkupFacts { unloading: true, ..Default::default() }), MARKUP_RETURN);
    }

    #[test]
    fn close_ends_a_script_created_parser_alone() {
        assert_eq!(markup_steps(STEPS_CLOSE, MarkupFacts { xml: true, ..Default::default() }), MARKUP_THROW_XML);
        assert_eq!(markup_steps(STEPS_CLOSE, MarkupFacts { counter_raised: true, ..Default::default() }), MARKUP_THROW_COUNTER);
        assert_eq!(markup_steps(STEPS_CLOSE, MarkupFacts { other_origin: true, script_created: true, ..Default::default() }), MARKUP_GO);
        assert_eq!(markup_steps(STEPS_CLOSE, MarkupFacts { script_running: true, ..Default::default() }), MARKUP_RETURN);
    }
}
