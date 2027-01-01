// A document's state that is no node's tree (DOM §4.5, HTML §3.1): its mode (no-quirks, limited-quirks, quirks), its load
// lifecycle (its readiness — loading, interactive, complete — among it: document_lifecycle.rs), whether it has a
// browsing context, whether it is an XMLDocument (the interface's brand — no content type's XML-ness, the node's
// `STATE_XML_DOCUMENT`), whether a scoped custom element registry initialized it, its throw-on-dynamic-markup-insertion
// counter (HTML §8.4.1), and its currently executing script (`currentScript`, HTML §3.1.5: the script element running,
// null in a shadow tree or a module) — and the texts that describe it (DOM §4.5: its URL, its encoding, its content type;
// HTML: the base URL an about: one inherits from its creator, its referrer) and when it was last modified
// (`docText`) — kept by the document's node, let go of with it. The bindings read and write each (`docState`, the
// Document's `_quirks`, `_readyState`, … accessors: dom-nodes.js), and the parser sets the mode it finds.

use rustc_hash::FxHashMap;

use crate::document_lifecycle::Lifecycle;
use crate::dom::{nid_arg, NodeData, NodeId, RealmArena};

#[derive(Clone, Copy)]
struct DocumentState {
    mode: u32,
    // Its load lifecycle — its readiness among it (document_lifecycle.rs).
    lifecycle: Lifecycle,
    flags: u32,
    insertions: u32,
    // Its ignore-destructive-writes counter (HTML §8.4.3): raised while an external classic script it fetched runs, a
    // `document.write` that would open it then ignored.
    destructive_ignored: u32,
    current_script: Option<NodeId>,
    // Its active parser (HTML §13.2): the number of the parse that is it, 0 for none (html_parse.rs `begin_parse`).
    parser: u32,
    // Whether it will declaratively refresh (HTML: a `<meta http-equiv=refresh>` or a `Refresh` header said so already,
    // which no later one undoes): the engine's alone, which no binding writes (declarative_refresh.rs).
    will_refresh: bool,
    // An `execCommand` of its is running: another its events' listeners ask is refused (Chrome, Firefox).
    command_running: bool,
}

impl Default for DocumentState {
    // A document is complete and in no-quirks mode until it says otherwise (DOM "create a document": mode "no-quirks";
    // the parser makes one loading).
    fn default() -> Self {
        DocumentState {
            mode: 0,
            lifecycle: Lifecycle::default(),
            flags: 0,
            insertions: 0,
            destructive_ignored: 0,
            current_script: None,
            parser: 0,
            will_refresh: false,
            command_running: false,
        }
    }
}

// The fields, as the bindings number them (`DOC_*`, document-state.js).
const MODE: u32 = 0;
const READY: u32 = 1;
const FLAGS: u32 = 2;
const INSERTIONS: u32 = 3;
// (…and the number of the document its load lifecycle is of: `Lifecycle::generation`)
const GENERATION: u32 = 5;
// …and the flags (`FLAGS`) that say a document has no browsing context, that a scoped registry initialized it, that it
// is an XMLDocument (the interface's brand, which is no content type's XML-ness: dom.rs `STATE_XML_DOCUMENT`), that it
// allows declarative shadow roots (DOM §4.5), that it is an inert template document (documents.rs), and that it is an
// HTMLDocument (neither brand for one of `new Document()`).
pub(crate) const NO_BROWSING_CONTEXT: u32 = 1;
const CE_INITIALIZED: u32 = 2;
pub(crate) const XML_DOCUMENT_BRAND: u32 = 4;
pub(crate) const ALLOWS_DECLARATIVE: u32 = 8;
pub(crate) const TEMPLATE_CONTENTS: u32 = 16;
pub(crate) const HTML_DOCUMENT_BRAND: u32 = 32;

// …its texts, as the bindings number them (`DOC_TEXT_*`): none until set — a document's URL then its realm's, its
// encoding UTF-8, its content type text/html, its referrer (HTML §3.1.2: the URL of the document that navigated to it,
// as its navigation's request sent it) the empty string, its default language (language.rs: its pragma-set default
// language, else its response's Content-Language) unknown — and its last modification time (ms since the epoch: none,
// now).
#[derive(Default)]
struct DocumentTexts {
    texts: [Option<String>; TEXTS],
    last_modified: Option<f64>,
    // Its preferred CSS style sheet set name (CSSOM §6.2.1): the title of the first sheet with one that was added to it
    // and is no alternate (`note_sheet_added`), none until one was — added, not first in tree order.
    preferred_set: Option<String>,
    // …and its base URL as last computed (`document_base_url`), with the base epoch and the fallback base URL it was
    // computed against — none once a text is set.
    base_url: Option<(u64, String, String)>,
    // …and what its Content Security Policy said of the `<base>` it was last computed of, by that element and the URL it
    // names (`base_blocked`).
    base_verdict: Option<(NodeId, String, bool)>,
    // …and the base URL each text of a `style` attribute that has a `var()` was resolved at as the document's URL moved: another
    // element given that text has its URLs of that one too (Chrome and Firefox).
    style_bases: rustc_hash::FxHashMap<String, String>,
}
const TEXTS: usize = 7;
pub(crate) const TEXT_URL: usize = 0;
pub(crate) const TEXT_ENCODING: usize = 1;
pub(crate) const TEXT_CONTENT_TYPE: usize = 2;
pub(crate) const TEXT_ABOUT_BASE: usize = 3;
pub(crate) const TEXT_REFERRER: usize = 4;
// (…and the base URL that overrides its fallback one: DOM "base URL override", a clone's)
pub(crate) const TEXT_BASE_OVERRIDE: usize = 5;
pub(crate) const TEXT_LANGUAGE: usize = 6;

// …its active parser, its throw-on-dynamic-markup-insertion and ignore-destructive-writes counters, and whether its
// active parser was aborted.
#[derive(Default)]
pub(crate) struct MarkupState {
    pub(crate) parser: u32,
    pub(crate) insertions: u32,
    pub(crate) destructive_ignored: u32,
    pub(crate) parser_aborted: bool,
}

#[derive(Default)]
pub(crate) struct DocumentStates(FxHashMap<NodeId, DocumentState>, FxHashMap<NodeId, DocumentTexts>, FxHashMap<NodeId, crate::editing_terms::Settings>);

// The number the last document a Document object began to hold was given (`next_generation`) — one count across the
// process, so a document's number also tells whether it was there as something another window did was done (storage
// events: window_mail.rs `Change`).
static LAST_GENERATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

// …and the number the last one was given: a document numbered no higher began before now.
pub(crate) fn last_generation() -> u32 {
    LAST_GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

impl DocumentStates {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty() && self.2.is_empty()
    }
    // `doc`'s character encoding, UTF-8 until one is set.
    pub(crate) fn encoding(&self, doc: NodeId) -> &str {
        self.1.get(&doc).and_then(|t| t.texts[TEXT_ENCODING].as_deref()).filter(|e| !e.is_empty()).unwrap_or("UTF-8")
    }
    // `doc`'s referrer (`document.referrer`), none until its load gave it one.
    pub(crate) fn referrer(&self, doc: NodeId) -> Option<&str> {
        self.1.get(&doc).and_then(|t| t.texts[TEXT_REFERRER].as_deref())
    }
    // Whether `doc` has a browsing context — the realm's document and a frame's, not a `createHTMLDocument` /
    // DOMParser / XHR one (`NO_BROWSING_CONTEXT`, document-state.js `DOC_NO_BROWSING_CONTEXT`).
    // A document's mode: 0 no-quirks, 1 limited-quirks, 2 quirks.
    // An `execCommand` of `doc`'s begins: whether it may, none running. …and ends.
    pub(crate) fn command_begin(&mut self, doc: NodeId) -> bool {
        let state = self.0.entry(doc).or_default();
        !std::mem::replace(&mut state.command_running, true)
    }
    pub(crate) fn command_end(&mut self, doc: NodeId) {
        if let Some(state) = self.0.get_mut(&doc) {
            state.command_running = false;
        }
    }
    // What `doc`'s editing commands go by, none until a command said — and to say it.
    pub(crate) fn editing(&self, doc: NodeId) -> Option<&crate::editing_terms::Settings> {
        self.2.get(&doc)
    }
    pub(crate) fn editing_mut(&mut self, doc: NodeId) -> Option<&mut crate::editing_terms::Settings> {
        self.2.get_mut(&doc)
    }
    pub(crate) fn editing_entry(&mut self, doc: NodeId) -> &mut crate::editing_terms::Settings {
        self.2.entry(doc).or_default()
    }
    // …the overrides of its selection, none where no command of its ever said anything and there are none to keep.
    pub(crate) fn set_overrides(&mut self, doc: NodeId, overrides: crate::editing_terms::Overrides) {
        if !overrides.is_empty() || self.2.contains_key(&doc) {
            self.editing_entry(doc).overrides = overrides;
        }
    }
    // What the steps of dynamic markup insertion ask of it (document_lifecycle.rs `markup_steps`).
    pub(crate) fn markup(&self, doc: NodeId) -> MarkupState {
        self.0.get(&doc).map_or_else(MarkupState::default, |s| MarkupState {
            parser: s.parser,
            insertions: s.insertions,
            destructive_ignored: s.destructive_ignored,
            parser_aborted: s.lifecycle.is_aborted(),
        })
    }
    pub(crate) fn mode(&self, doc: NodeId) -> u32 {
        self.0.get(&doc).map_or(0, |s| s.mode)
    }
    pub(crate) fn set_mode(&mut self, doc: NodeId, mode: u32) {
        self.0.entry(doc).or_default().mode = mode;
    }
    // Its active parser's number, 0 for none — and it set.
    pub(crate) fn parser(&self, doc: NodeId) -> u32 {
        self.0.get(&doc).map_or(0, |s| s.parser)
    }
    pub(crate) fn set_parser(&mut self, doc: NodeId, parser: u32) {
        self.0.entry(doc).or_default().parser = parser;
    }
    pub(crate) fn has_browsing_context(&self, doc: NodeId) -> bool {
        self.0.get(&doc).is_none_or(|s| s.flags & NO_BROWSING_CONTEXT == 0)
    }
    // Whether `doc` has the flag `flag`…
    pub(crate) fn flag(&self, doc: NodeId, flag: u32) -> bool {
        self.0.get(&doc).is_some_and(|s| s.flags & flag != 0)
    }
    // …and its `flags` set or cleared.
    pub(crate) fn set_flags(&mut self, doc: NodeId, flags: u32, on: bool) {
        let state = self.0.entry(doc).or_default();
        state.flags = if on { state.flags | flags } else { state.flags & !flags };
    }
    // …and a scoped custom element registry's initialize() of it marked: what an element created in it is associated
    // with from then on (dom-nodes.js `ceInitializedOf`).
    pub(crate) fn mark_ce_initialized(&mut self, doc: NodeId) {
        self.0.entry(doc).or_default().flags |= CE_INITIALIZED;
    }
    // `doc`'s load lifecycle — that of one made by a script, which no parse loads, for one it keeps none of — and it to
    // change (made where it was none).
    pub(crate) fn lifecycle(&self, doc: NodeId) -> Lifecycle {
        self.0.get(&doc).map(|s| s.lifecycle).unwrap_or_default()
    }
    pub(crate) fn lifecycle_mut(&mut self, doc: NodeId) -> &mut Lifecycle {
        &mut self.0.entry(doc).or_default().lifecycle
    }
    // The number of the next document a Document object begins to hold — one count across the process, so a (document,
    // number) pair names one document only, whatever Document object a freed one's id is reused for.
    pub(crate) fn next_generation(&mut self) -> u32 {
        LAST_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel).wrapping_add(1)
    }
    // Whether `doc` will declaratively refresh, and that it will.
    pub(crate) fn will_refresh(&self, doc: NodeId) -> bool {
        self.0.get(&doc).is_some_and(|s| s.will_refresh)
    }
    pub(crate) fn set_will_refresh(&mut self, doc: NodeId, will: bool) {
        self.0.entry(doc).or_default().will_refresh = will;
    }
    // The document freed: its state let go of with it.
    pub(crate) fn forget(&mut self, doc: NodeId) {
        self.0.remove(&doc);
        self.1.remove(&doc);
        self.2.remove(&doc);
    }
}

impl RealmArena {
    // The mode a document's selectors match in — whether it is in quirks mode (a class or id selector folds ASCII
    // case), whether it is an HTML document (a type selector and an attribute name fold case, where an XML document's
    // do not: its content type's, the node's `STATE_XML_DOCUMENT`) — an HTML no-quirks one's for none.
    pub(crate) fn document_mode(&self, doc: Option<NodeId>) -> (bool, bool) {
        let quirks = doc.and_then(|d| self.document_states.0.get(&d)).is_some_and(|s| s.mode == 2);
        let html = !doc.and_then(|d| self.get(d)).is_some_and(|n| n.state & crate::dom::STATE_XML_DOCUMENT != 0);
        (quirks, html)
    }
    // …and those of documents freed with their realm.
    pub(crate) fn forget_freed_document_states(&mut self) {
        let states = &self.document_states;
        let freed: Vec<NodeId> = states.0.keys().chain(states.1.keys()).copied().filter(|&d| self.get(d).is_none()).collect();
        for doc in freed {
            self.document_states.forget(doc);
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    // (…a fast call: a sheet's cascade key and its owner's sheet memo read the mode on every refresh)
    crate::dom::register_fast(scope, ns, "docState", doc_state, DOC_STATE_FAST, context_id);
    crate::dom::register(scope, ns, "setDocState", set_doc_state);
    // (…and one: a node's name and an element's serialization ask whether its document is an HTML one)
    crate::dom::register_fast(scope, ns, "docIsHtml", doc_is_html, DOC_IS_HTML_FAST, context_id);
    crate::dom::register(scope, ns, "docUrl", doc_url);
    crate::dom::register(scope, ns, "docBaseUrl", doc_base_url);
    crate::dom::register(scope, ns, "docText", doc_text);
    crate::dom::register(scope, ns, "docParseUrl", doc_parse_url);
    crate::dom::register(scope, ns, "setDocText", set_doc_text);
    crate::dom::register(scope, ns, "docLastModified", doc_last_modified);
    crate::dom::register(scope, ns, "docModified", doc_modified);
    crate::dom::register(scope, ns, "currentScript", current_script);
    crate::dom::register(scope, ns, "setCurrentScript", set_current_script);
    crate::dom::register(scope, ns, "ignoreDestructiveWrites", ignore_destructive_writes);
}

// __dom.docState(docNid, field) -> the document's field (0 its mode — 0 no-quirks, 1 limited-quirks, 2 quirks; 1 its
// readiness — 0 loading, 1 interactive, 2 complete; 2 its flags, the bindings'; 3 its markup insertion counter; 5 the
// number of the document its load lifecycle is of). (4, its ignore-destructive-writes counter, is `ignoreDestructiveWrites`'
// alone.)
fn doc_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    // (…the state a document starts with for one the engine holds none of, as the fast call answers)
    let doc = nid_arg(scope, &args, 0);
    let field = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let state = doc.and_then(|d| crate::dom::dom(scope).arena.document_states.0.get(&d).copied()).unwrap_or_default();
    rv.set_uint32(field_of(state, field));
}
fn field_of(state: DocumentState, field: u32) -> u32 {
    match field {
        MODE => state.mode,
        READY => state.lifecycle.ready,
        FLAGS => state.flags,
        INSERTIONS => state.insertions,
        GENERATION => state.lifecycle.generation(),
        _ => 0,
    }
}
fn doc_state_fast(_receiver: v8::Local<v8::Value>, nid: f64, field: i32, options: *mut v8::fast_api::FastApiCallbackOptions) -> i32 {
    let doc = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    let state = crate::dom::fast_dom(options).and_then(|d| d.arena.document_states.0.get(&doc?).copied()).unwrap_or_default();
    i32::try_from(field_of(state, u32::try_from(field).unwrap_or(u32::MAX))).unwrap_or(0)
}
const DOC_STATE_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    doc_state_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Int32.as_info(),
        &[
            v8::fast_api::Type::V8Value.as_info(),
            v8::fast_api::Type::Float64.as_info(),
            v8::fast_api::Type::Int32.as_info(),
            v8::fast_api::Type::CallbackOptions.as_info(),
        ],
        v8::fast_api::Int64Representation::Number,
    ),
)];

// __dom.setDocState(docNid, field, value) — the document's field set (its readiness alone of its load lifecycle's: a
// document no parse loads, a DOMParser's, made loading and complete as it is parsed).
fn set_doc_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let field = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    // (…none below 0: the counter's unbalanced decrement stays 0, where a wrapped one would throw at every write)
    let value = u32::try_from(args.get(2).int32_value(scope).unwrap_or(0)).unwrap_or(0);
    let state = crate::dom::dom(scope).arena.document_states.0.entry(doc).or_default();
    match field {
        MODE => state.mode = value.min(2),
        READY => state.lifecycle.ready = value.min(2),
        INSERTIONS => state.insertions = value,
        _ => {}
    }
}

// __dom.ignoreDestructiveWrites(docNid, raise) — the document's ignore-destructive-writes counter raised (`raise`) or
// lowered, none below 0: HTML "execute the script element" steps 4 and 6, around a script from an external file or a
// module script.
fn ignore_destructive_writes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let raise = args.get(1).is_true();
    let state = crate::dom::dom(scope).arena.document_states.0.entry(doc).or_default();
    state.destructive_ignored = if raise { state.destructive_ignored + 1 } else { state.destructive_ignored.saturating_sub(1) };
}

// __dom.currentScript(docNid) -> the document's currently executing script, or null.
fn current_script(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    // (…none that is gone: a script freed since is no node to answer with)
    let arena = &crate::dom::dom(scope).arena;
    let script = doc.and_then(|d| arena.document_states.0.get(&d)).and_then(|s| s.current_script).filter(|&s| arena.get(s).is_some());
    rv.set(crate::dom::node_value(scope, script));
}

// __dom.setCurrentScript(docNid, scriptNid) — the document's currently executing script, none for null.
fn set_current_script(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let script = nid_arg(scope, &args, 1);
    crate::dom::dom(scope).arena.document_states.0.entry(doc).or_default().current_script = script;
}

// __dom.docText(docNid, field) -> the document's text (0 its URL, 1 its encoding, 2 its content type, 3 the base URL of
// an about: one, 4 its referrer), or null where none is set.
fn doc_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    let field = args.get(1).uint32_value(scope).map_or(TEXTS, |f| f as usize);
    let texts = &crate::dom::dom(scope).arena.document_states.1;
    let text = doc.and_then(|d| texts.get(&d)).and_then(|t| t.texts.get(field)).cloned().flatten();
    match text.and_then(|t| v8::String::new(scope, &t)) {
        Some(text) => rv.set(text.into()),
        None => rv.set_null(),
    }
}

// __dom.setDocText(docNid, field, text) — the document's text set (null, or undefined: none).
fn set_doc_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let Some(field) = args.get(1).uint32_value(scope).map(|f| f as usize).filter(|&f| f < TEXTS) else { return };
    let text = (!args.get(2).is_null_or_undefined()).then(|| args.get(2).to_rust_string_lossy(scope));
    crate::dom::dom(scope).arena.document_states.set_text(doc, field, text);
}
impl DocumentStates {
    // …a document loaded into `doc` anew: in no-quirks mode until its parser says otherwise (the initial about:blank before
    // it, whose realm it takes, was in quirks mode), its throw-on-dynamic-markup-insertion counter 0, its Last-Modified time
    // `time`.
    pub(crate) fn load_anew(&mut self, doc: NodeId, time: Option<f64>) {
        let state = self.0.entry(doc).or_default();
        (state.mode, state.insertions) = (0, 0);
        self.2.remove(&doc);
        self.1.entry(doc).or_default().last_modified = time;
    }
    // `doc`'s text `field`, none where none is set.
    pub(crate) fn text(&self, doc: NodeId, field: usize) -> Option<&str> {
        self.1.get(&doc).and_then(|t| t.texts.get(field)).and_then(|t| t.as_deref())
    }
    // …and it is `text` (none: none).
    pub(crate) fn set_text(&mut self, doc: NodeId, field: usize, text: Option<String>) {
        let texts = self.1.entry(doc).or_default();
        texts.texts[field] = text;
        // (…its URL, encoding or inherited base each one the base URL is computed from)
        if matches!(field, TEXT_URL | TEXT_ENCODING | TEXT_ABOUT_BASE | TEXT_BASE_OVERRIDE) {
            texts.base_url = None;
        }
    }
}

// __dom.docLastModified(docNid) -> when the document was last modified (ms since the epoch), or null for none known (its
// load's: `load_anew`).
fn doc_last_modified(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return rv.set_null() };
    match crate::dom::dom(scope).arena.document_states.1.get(&doc).and_then(|t| t.last_modified) {
        Some(time) => rv.set_double(time),
        None => rv.set_null(),
    }
}
// __dom.docModified(docNid, value): …it was at the time a response's Last-Modified gives, `value`.
fn doc_modified(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let time = crate::response_headers::last_modified(&args.get(1).to_rust_string_lossy(scope));
    crate::dom::dom(scope).arena.document_states.1.entry(doc).or_default().last_modified = time;
}

// __dom.docIsHtml(docNid) -> whether the document is an HTML document: its content type no XML MIME type, as the
// bindings set the node's STATE_XML_DOCUMENT with it (`document_mode`) — one the engine holds no node of is.
fn doc_is_html(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    rv.set_bool(is_html(&crate::dom::dom(scope).arena, doc));
}
pub(crate) fn is_html(arena: &RealmArena, doc: Option<NodeId>) -> bool {
    !doc.and_then(|d| arena.get(d)).is_some_and(|n| n.state & crate::dom::STATE_XML_DOCUMENT != 0)
}
fn doc_is_html_fast(_receiver: v8::Local<v8::Value>, nid: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> bool {
    let doc = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    crate::dom::fast_dom(options).is_none_or(|d| is_html(&d.arena, doc))
}
const DOC_IS_HTML_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    doc_is_html_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Bool.as_info(),
        &[v8::fast_api::Type::V8Value.as_info(), v8::fast_api::Type::Float64.as_info(), v8::fast_api::Type::CallbackOptions.as_info()],
        v8::fast_api::Int64Representation::Number,
    ),
)];

impl RealmArena {
    // The document `doc`'s preferred style sheet set name (`DocumentTexts::preferred_set`).
    pub(crate) fn preferred_set(&self, doc: NodeId) -> Option<&str> {
        self.document_states.1.get(&doc).and_then(|t| t.preferred_set.as_deref())
    }
    // …that of `doc`, where it has none yet: the title of a sheet added to it (CSSOM "add a CSS style sheet" step 2).
    pub(crate) fn prefer_set(&mut self, doc: NodeId, title: &str) {
        let texts = self.document_states.1.entry(doc).or_default();
        texts.preferred_set.get_or_insert_with(|| title.to_owned());
    }
    // …and the documents of realm `cid` with none again: a page load begins its document anew.
    pub(crate) fn forget_preferred_sets(&mut self, cid: i32) {
        let docs: Vec<NodeId> = self.document_states.1.keys().copied().filter(|&d| self.get(d).is_some_and(|n| n.realm == cid)).collect();
        for doc in docs {
            if let Some(texts) = self.document_states.1.get_mut(&doc) {
                texts.preferred_set = None;
            }
        }
    }
    // The document `doc`'s URL — its own, where a load or its creation gave it one, else its realm's (a window's live
    // document keeps none: it is the realm's `location`) — or, with `fallback_base`, HTML's "fallback base URL": that
    // URL, but for an about:blank / about:srcdoc document the base URL it inherited from its creator, where it has one
    // (an opaque URL can be no base). '' where it has none at all.
    pub(crate) fn document_url(&self, doc: NodeId, fallback_base: bool) -> String {
        let texts = self.document_states.1.get(&doc);
        let text = |field: usize| texts.and_then(|t| t.texts[field].as_deref()).filter(|t| !t.is_empty());
        let realm = || self.get(doc).and_then(|n| self.realm_state(n.realm)).map(|s| s.location.href());
        let url = text(TEXT_URL).or_else(realm).filter(|u| !u.is_empty());
        if !fallback_base {
            return url.unwrap_or_default().to_owned();
        }
        let url = url.unwrap_or("about:blank");
        let about = url.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("about:"));
        match text(TEXT_ABOUT_BASE) {
            Some(base) if about => base.to_owned(),
            _ => url.to_owned(),
        }
    }
    // HTML "document base URL": its first `<base>`'s frozen one ("set the frozen base URL": the URL it names, or the
    // fallback base URL where that is none, or its Content Security Policy blocks it), else its override, else the fallback. Kept against the base epoch, which moves with a
    // `<base>` linked, unlinked or freed or its `href` written — the parser's included — and with no other write a page
    // makes; and against the fallback, which a navigation can change with the epoch where it was (the live document is
    // reused across visits).
    pub(crate) fn document_base_url(&mut self, doc: NodeId) -> String {
        let fallback = self.document_url(doc, true);
        let epoch = self.base_epoch;
        let texts = self.document_states.1.get(&doc);
        if let Some((_, _, href)) = texts.and_then(|t| t.base_url.as_ref()).filter(|(e, f, _)| *e == epoch && *f == fallback) {
            return href.clone();
        }
        let encoding = self.document_states.encoding(doc);
        let named = crate::url_ops::base_element_url(self, doc, &fallback, Some(encoding));
        let frozen = named.map(|(base, url)| url.filter(|url| !self.base_blocked(doc, base, url)).unwrap_or_else(|| fallback.clone()));
        let href = frozen
            .or_else(|| self.document_states.text(doc, TEXT_BASE_OVERRIDE).map(str::to_owned))
            .unwrap_or_else(|| fallback.clone());
        // (…none kept for a document freed, which a page can still hold: nothing would let go of it)
        if self.get(doc).is_some() {
            self.document_states.1.entry(doc).or_default().base_url = Some((epoch, fallback, href.clone()));
        }
        href
    }
    // The base URL of the current realm's document is about to move — a `<base>` in or out of a tree, or its `href` written,
    // or the document's own URL: what was parsed at the one it has keeps it (Chrome and Firefox). So the elements' `style`
    // attributes that can name a URL, which the style engine parses as it comes to them, keep the block they make now; and
    // the engine takes the new base for what is parsed from here on (sheet_feed.rs `rekey`).
    pub(crate) fn base_moves(&mut self) {
        let Some(doc) = self.realm_document(self.cur()) else { return };
        let base = self.document_base_url(doc);
        self.base_moves_from(doc, &base);
        if let Some(texts) = self.document_states.1.get_mut(&doc) {
            texts.style_bases.clear();
        }
    }
    // The base URL the `style` attribute `css` of an element of `doc` is parsed at, where that is not the one the document has.
    pub(crate) fn style_base(&self, doc: NodeId, css: &str) -> Option<&str> {
        self.document_states.1.get(&doc)?.style_bases.get(css).map(String::as_str)
    }
    // …of the realm's document `doc`, from `base` — all but those in the tree of another document, or in a template's
    // contents, whose document is another.
    fn base_moves_from(&mut self, doc: NodeId, base: &str) {
        let quirks = self.document_mode(Some(doc)).0;
        // (…by a function of images or a `var()`, whatever its case, or an escape that may spell one)
        let images = |css: &str| ["url(", "src(", "image-set(", "var("].iter().any(|name| css.contains(name)) || css.contains('\\');
        let names_url = |n: &NodeData| n.style_declarations().is_some_and(|css| css.contains('(') && images(&css.to_ascii_lowercase()));
        let declaring: Vec<NodeId> = self.element_ids().filter(|&id| self.get(id).is_some_and(names_url)).collect();
        let contents: rustc_hash::FxHashSet<NodeId> = if declaring.is_empty() { Default::default() } else { self.element_ids().filter_map(|id| self.get(id)?.template_content).collect() };
        for id in declaring {
            let root = self.shadow_including_root(id);
            if root != doc && (self.is_document(root) || contents.contains(&root)) {
                continue;
            }
            let css = self.get(id).and_then(NodeData::style_declarations).unwrap_or_default();
            let base = self.style_base(doc, css).unwrap_or(base).to_owned();
            if css.to_ascii_lowercase().contains("var(") {
                let css = css.to_owned();
                self.document_states.1.entry(doc).or_default().style_bases.insert(css, base.clone());
            }
            let Some(node) = self.get_mut_quietly(id) else { continue };
            let key = crate::cssom_decl::Key::new(node.style_declarations().unwrap_or_default(), crate::cssom_decl::Kind::Style, quirks, &base);
            let block = crate::cssom_decl::WrittenStyle::kept(node.written_style.take(), &key);
            node.written_style = Some(Box::new(block));
        }
        self.stale_cascade(self.cur(), false);
    }
    // The current realm's URL is `url`, its document the one it was — its base URL with it (`base_moves`), where no `<base>`
    // says otherwise, but for a fragment, which no base has a use of.
    pub(crate) fn set_document_location(&mut self, url: &str) {
        fn place(url: &str) -> &str {
            url.split('#').next().unwrap_or_default()
        }
        let doc = self.realm_document(self.cur()).filter(|_| place(self.location.href()) != place(url));
        let had = doc.map(|doc| (doc, self.document_base_url(doc)));
        self.location.set_url(url);
        if let Some((doc, base)) = had {
            if place(&self.document_base_url(doc)) != place(&base) {
                self.base_moves_from(doc, &base);
            }
        }
        // (…a URL change observable progress: the settle generation moves on it as on a DOM mutation)
        self.note_state_changed();
    }
    // Whether the CSP list of the document `doc` blocks the URL `url` its first `<base>`, `base`, names — asked once of the
    // two: as the element is inserted or its `href` written, a policy added after it asked nothing of it (csp.rs
    // `csp_meta_inserted`).
    fn base_blocked(&mut self, doc: NodeId, base: NodeId, url: &str) -> bool {
        let verdict = self.document_states.1.get(&doc).and_then(|t| t.base_verdict.as_ref());
        if let Some((.., blocked)) = verdict.filter(|(b, u, _)| *b == base && u == url) {
            return *blocked;
        }
        let blocked = self.csp_base_blocked(doc, url);
        self.document_states.1.entry(doc).or_default().base_verdict = Some((base, url.to_owned(), blocked));
        blocked
    }
    // Its encoding's label, which a special URL's query is encoded in.
    pub(crate) fn document_encoding(&self, doc: NodeId) -> &str {
        self.document_states.encoding(doc)
    }
    // HTML "encoding-parse a URL" relative to `doc`: `value` parsed against its base URL, a special URL's query in its
    // encoding — None where that is no URL.
    pub(crate) fn parse_document_url(&mut self, doc: NodeId, value: &str) -> Option<ada_url::Url> {
        let base = self.document_base_url(doc);
        crate::url_ops::encoding_parse(value, Some(&base), Some(self.document_states.encoding(doc)))
    }
}

// __dom.docUrl(docNid[, fallbackBase]) -> the document's URL (`document_url`), or with `fallbackBase` its fallback base
// URL.
fn doc_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let fallback_base = args.get(1).is_true();
    let url = match nid_arg(scope, &args, 0) {
        Some(doc) => crate::dom::dom(scope).arena.document_url(doc, fallback_base),
        None => String::new(),
    };
    rv.set(v8::String::new(scope, &url).unwrap().into());
}

// __dom.docParseUrl(docNid, value) -> `value` parsed relative to the document (`parse_document_url`), serialized, or
// null where it is no URL.
fn doc_parse_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let value = crate::url_ops::usv(scope, args.get(1));
    let Some(url) = crate::dom::dom(scope).arena.parse_document_url(doc, &value) else { return };
    if let Some(href) = v8::String::new(scope, url.href()) {
        rv.set(href.into());
    }
}
// __dom.docBaseUrl(docNid) -> the document's base URL (`document_base_url`).
fn doc_base_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = match nid_arg(scope, &args, 0) {
        Some(doc) => crate::dom::dom(scope).arena.document_base_url(doc),
        None => String::new(),
    };
    rv.set(v8::String::new(scope, &url).unwrap().into());
}
