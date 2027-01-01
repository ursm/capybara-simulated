// The script element (HTML §4.12.1): what its type is — "prepare the script element" steps 8-12, which decide whether
// and as what it runs — the engine's to say from its attributes, and its flags the engine's to keep. Running it, fetching
// it, the bindings'.

use crate::dom::{dom, nid_arg, NodeData, NodeId, RealmArena};

// What a script element's type is: none it runs as (a data block), a classic script, a module script, an import map,
// speculation rules.
pub(crate) const DATA_BLOCK: u32 = 0;
pub(crate) const CLASSIC: u32 = 1;
pub(crate) const MODULE: u32 = 2;
pub(crate) const IMPORT_MAP: u32 = 3;
pub(crate) const SPECULATION_RULES: u32 = 4;

// A script element's flags (`NodeData::script_flags`): HTML's "already started" — which one a parser makes has from its
// creation, standing for its parser document, until its end tag prepares it — "force async" — which it is made with, so
// the bit says it is not — and whether its preparation has come to run it, or to put it on the list that does.
pub(crate) const SCRIPT_ALREADY_STARTED: u8 = 1;
pub(crate) const SCRIPT_NOT_FORCE_ASYNC: u8 = 1 << 1;
pub(crate) const SCRIPT_RUN: u8 = 1 << 2;
// …and HTML's "from an external file": whether it had a source URL as it was prepared, whatever became of that since,
// which says whether it fires `load` once it has run ("execute the script element").
pub(crate) const SCRIPT_FROM_EXTERNAL_FILE: u8 = 1 << 3;
// …and whether a parser prepared it: its parser metadata, which the scripts it imports are fetched with (module_map.rs
// `Options`).
pub(crate) const SCRIPT_PARSER_INSERTED: u8 = 1 << 4;
// …and that its tag had an attribute twice (HTML §13.2.2 "duplicate-attribute"), which takes the say of its nonce (csp.rs `csp_nonce`).
pub(crate) const SCRIPT_DUPLICATE_ATTRIBUTES: u8 = 1 << 5;
// …and that a parser or a sink of its own (`text`, `textContent`, `innerText`) gave it text (trusted_types.rs `note`).
pub(crate) const SCRIPT_OWN_TEXT: u8 = 1 << 6;
// …and that the end of a parser's input came in it, no end tag its own: "already started" for good, a fragment's of
// `createContextualFragment` too, whose other scripts run once inserted.
pub(crate) const SCRIPT_UNCLOSED: u8 = 1 << 7;

// The JavaScript MIME type essences (MIME Sniffing §4.6), each matched ASCII case-insensitively.
const JAVASCRIPT_MIME_TYPES: [&str; 16] = [
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];

// Whether `essence` is a JavaScript MIME type's.
pub(crate) fn is_javascript_mime(essence: &str) -> bool {
    JAVASCRIPT_MIME_TYPES.iter().any(|m| m.eq_ignore_ascii_case(essence))
}

// The URL a script element names its source by, as written: an HTML one's `src`, an SVG one's `href` or XLink `href`
// (SVG 2 §15.9) — none for an inline one.
pub(crate) fn script_source(n: &NodeData) -> Option<&str> {
    if n.is_html() { n.plain_attr("src") } else { n.svg_href() }
}
// …and whether the attribute `local` in the namespace `ns` is one of those it is taken from.
pub(crate) fn is_source_attribute(n: &NodeData, ns: &str, local: &str) -> bool {
    if n.is_html() { ns.is_empty() && local == "src" } else { matches!(ns, "" | crate::dom::XLINK_NS) && local == "href" }
}
// Whether a classic script is one no browser of modules runs: an HTML one's `nomodule` (an SVG script has none).
fn is_nomodule(n: &NodeData) -> bool {
    n.is_html() && n.plain_attr("nomodule").is_some()
}

// HTML "prepare the script element" steps 8-12: the script block's type string — `text/javascript` for an empty `type`,
// or none with an empty or no `language`; the `type`, else `text/` and the `language` (which an SVG script has none of) —
// then what it is: classic with the ASCII whitespace round it stripped too, anything else as it is written.
pub(crate) fn script_type(n: &NodeData) -> u32 {
    let given = match (n.plain_attr("type"), n.plain_attr("language").filter(|_| n.is_html())) {
        (Some(""), _) | (None, None | Some("")) => return CLASSIC,
        (Some(t), _) => t.to_owned(),
        (None, Some(l)) => format!("text/{l}"),
    };
    if is_javascript_mime(given.trim_matches(|c: char| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' '))) {
        CLASSIC
    } else if given.eq_ignore_ascii_case("module") {
        MODULE
    } else if given.eq_ignore_ascii_case("importmap") {
        IMPORT_MAP
    } else if given.eq_ignore_ascii_case("speculationrules") {
        SPECULATION_RULES
    } else {
        DATA_BLOCK
    }
}

// What preparing a script element (`prepare`) found it is to do: nothing; fire `error` (an empty `src`, an import map's
// any `src`); run as a classic script; run as a module script — inline, or from its `src`, which the bindings fetch;
// register its import map.
pub(crate) const PREPARE_NONE: u32 = 0;
pub(crate) const PREPARE_ERROR: u32 = 1;
pub(crate) const PREPARE_CLASSIC: u32 = 2;
pub(crate) const PREPARE_MODULE: u32 = 3;
pub(crate) const PREPARE_IMPORT_MAP: u32 = 4;

// Who prepares it: a script no parser is preparing; the parser, at its end tag; and the after-parse pass, a deferred, async or module script out of the lists "the end" runs.
pub(crate) const BY_SCRIPT: u32 = 0;
pub(crate) const BY_PARSER: u32 = 1;
pub(crate) const BY_PARSER_LIST: u32 = 2;
// …and the parser of a streamed fragment (html_stream.rs), at its end tag: as the page's own, but that no style sheet blocks
// its scripts, its document being none the sheets are in.
pub(crate) const BY_STREAM: u32 = 3;

impl RealmArena {
    // Whether realm `realm`'s document is sandboxed against scripts (its sandboxed scripts browsing context flag, HTML
    // §7.6.5), which disables scripting in it: no script of its runs, no event handler content attribute of its
    // compiles, no `javascript:` URL of its is evaluated.
    pub(crate) fn scripts_sandboxed(&self, realm: i32) -> bool {
        self.sandboxed(realm, crate::sandbox::SCRIPTS)
    }
    // Whether scripting is enabled for the nodes of the document `doc`: it has a browsing context, and is not sandboxed
    // against scripts.
    pub(crate) fn scripting_enabled(&self, doc: NodeId) -> bool {
        self.document_states.has_browsing_context(doc) && !self.get(doc).is_some_and(|n| self.scripts_sandboxed(n.realm))
    }
    // HTML "prepare the script element" — for one no parser is preparing (its children changed, it was connected, its
    // `src` set), and for the parser's import maps — as far as the element decides it: an "already started" one, one with
    // neither a `src` nor child text, one not connected, and one whose type runs as nothing here (a data block,
    // speculation rules) do nothing; any other is "already started" from here (and run by the after-parse pass's
    // reckoning), and does nothing as a classic script marked `nomodule`, fires `error` with an empty `src` — an import
    // map with any, there being no external import maps — and else runs, or registers its import map.
    // (…and, `scripting` false — its node document has no browsing context — or its document sandboxed against scripts,
    // "already started" and nothing more: step 19, "scripting is disabled"; so too an inline one its document's Content
    // Security Policy blocks, step 20 — its violation left for the op to report: csp.rs `flush`)
    // (…the parser's script at its end tag — `BY_PARSER`, not `BY_SCRIPT` — is "already started" here from its creation, as
    // the insertion the parser makes prepares nothing, so what says it has been prepared is its having run; one it lists,
    // `list_parser_script` prepares there, and "the end" takes what that decided: `take_listed`)
    pub(crate) fn prepare_script(&mut self, id: NodeId, scripting: bool, by: u32) -> u32 {
        let Some(n) = self.get(id) else { return PREPARE_NONE };
        if n.script_flags & started(by) != 0 {
            return PREPARE_NONE;
        }
        // (…and one no parser is preparing runs no text of the parser's: the line of its document the parser made it on
        // is no line of what it runs, which is counted from its own first, as an inserted script's — Chrome)
        if by == BY_SCRIPT && !self.text_lines.is_empty() {
            self.text_lines.remove(&id);
        }
        if !self.ready_to_start(id) {
            if by != BY_SCRIPT {
                self.leave_preparable(id);
            }
            return PREPARE_NONE;
        }
        let Some(n) = self.get(id) else { return PREPARE_NONE };
        let ty = script_type(n);
        let nomodule = ty == CLASSIC && is_nomodule(n);
        let src = script_source(n).map(str::is_empty);
        let scripting = scripting && !self.scripts_sandboxed(n.realm);
        if let Some(n) = self.get_mut_quietly(id) {
            n.script_flags |= SCRIPT_ALREADY_STARTED | SCRIPT_RUN | if src.is_some() { SCRIPT_FROM_EXTERNAL_FILE } else { 0 };
            n.script_flags |= if by == BY_SCRIPT { 0 } else { SCRIPT_PARSER_INSERTED };
        }
        // (…an inline one whose behavior its document's Content Security Policy blocks, nothing more: step 20)
        let skipped = nomodule || !scripting || (src.is_none() && self.csp_inline_script_blocked(id, by != BY_SCRIPT));
        match (skipped, src, ty) {
            (true, _, _) => PREPARE_NONE,
            (_, Some(true), _) | (_, Some(false), IMPORT_MAP) => PREPARE_ERROR,
            (_, _, MODULE) => PREPARE_MODULE,
            (_, _, IMPORT_MAP) => PREPARE_IMPORT_MAP,
            _ => PREPARE_CLASSIC,
        }
    }
    // The parser's script at its end tag that preparing returns from before it is "already started" — no text yet, not
    // connected, a type that runs nothing: the flag its creation set, in place of HTML's parser document, taken back, so
    // a later change prepares it, as one no parser made — "force async" where it has no `async` ("If parser document is
    // non-null and el does not have an async attribute, then set el's force async to true").
    pub(crate) fn leave_preparable(&mut self, id: NodeId) {
        let Some(n) = self.get_mut_quietly(id) else { return };
        let force_async = if n.plain_attr("async").is_none() { SCRIPT_NOT_FORCE_ASYNC } else { 0 };
        n.script_flags &= !(SCRIPT_ALREADY_STARTED | force_async);
    }
    // Whether preparing the script element `id` goes on to set it "already started": it has a `src` or child text, is
    // connected, and its type runs as something here.
    fn ready_to_start(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if (script_source(n).is_none() && !self.has_script_text(id)) || !self.is_connected(id) {
            return false;
        }
        matches!(script_type(n), CLASSIC | MODULE | IMPORT_MAP)
    }
}

// Whether a script element blocks the parser (HTML "prepare the script element" step 31): a classic script, inline or
// neither `defer` nor `async` — which take effect on an external one alone; a module is deferred always, and an import
// map or a data block runs nothing.
pub(crate) fn blocks_parser(n: &crate::dom::NodeData) -> bool {
    let deferred = script_source(n).is_some() && (n.plain_attr("defer").is_some() || n.plain_attr("async").is_some());
    script_type(n) == CLASSIC && !deferred
}

// What the parser's end tag decided a script it lists is (HTML "prepare the script element", run once, there): a module
// script or a classic one, of the "set of scripts that will execute as soon as possible" (`async`) or the list of scripts
// to execute after parsing, and — a module's — the URL its `src` parsed to then (`Some(None)` one that did not parse),
// none for an inline one: what "the end" runs it as, whatever became of its attributes since (Chrome and Firefox: a
// deferred script whose `src` an earlier script removed or emptied still runs the one fetched, rv-end-probe
// `c01_defer_src_removed`, `c02_defer_src_emptied`, `c04_async_src_removed`).
#[derive(Clone)]
pub(crate) struct Listed {
    pub(crate) module: bool,
    pub(crate) is_async: bool,
    pub(crate) url: Option<String>,
    // …by the parser of a streamed fragment, whose own list it is on (html-tree-builder.js `runFragment`).
    pub(crate) streamed: bool,
}

// What a script runs by, as its element was when it was prepared: its script text (an inline one's), or the URL its `src`
// parsed to against its document's base URL — none for one that is no URL — and the script's own (`name`), the attribute
// as written for that one.
pub(crate) enum Source {
    Inline(Vec<u16>),
    External { url: Option<String>, name: String },
}
impl Source {
    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Source::Inline(_) => None,
            Source::External { name, .. } => Some(name),
        }
    }
}

impl RealmArena {
    // The parser at the end tag of a script it does not run there — a deferred, async or module one, or one whose type
    // runs nothing: HTML "prepare the script element" for it, once — "already started", "from an
    // external file" where it has a `src`; a classic one marked `nomodule`, or one scripting is disabled for or its
    // document's sandboxing blocks, nothing more (`EndTag::Nothing`); one with an empty `src` its `error` queued, never listed
    // (`EndTag::Error`); else on the list "the end" runs — where it is connected now, the lists kept, not the tree walked
    // again (HTML §13.2.7) — with what was decided (`Listed`) and what it fetches now (`Source`: script_lists.rs
    // `parserScriptBegin`). One preparing returns from before it is "already started" is left preparable
    // (`leave_preparable`).
    pub(crate) fn list_parser_script(&mut self, cid: i32, id: NodeId, doc: NodeId, streamed: bool) -> EndTag {
        let scripting = self.document_states.has_browsing_context(doc);
        let Some(n) = self.get(id) else { return EndTag::Nothing };
        if n.script_flags & SCRIPT_RUN != 0 {
            return EndTag::Nothing;
        }
        if !self.ready_to_start(id) {
            self.leave_preparable(id);
            return EndTag::Nothing;
        }
        let Some(n) = self.get(id) else { return EndTag::Nothing };
        let ty = script_type(n);
        if !matches!(ty, CLASSIC | MODULE) {
            return EndTag::Nothing;
        }
        let src = script_source(n).map(str::to_owned);
        // (…an inline module script `async` too: HTML "prepare the script element" lists it as soon as possible)
        let is_async = (src.is_some() || ty == MODULE) && n.plain_attr("async").is_some();
        let skipped = (ty == CLASSIC && is_nomodule(n)) || !scripting || self.scripts_sandboxed(n.realm);
        let skipped = skipped || (src.is_none() && self.csp_inline_script_blocked(id, true));
        if let Some(n) = self.get_mut_quietly(id) {
            n.script_flags |= SCRIPT_ALREADY_STARTED | SCRIPT_PARSER_INSERTED | if src.is_some() { SCRIPT_FROM_EXTERNAL_FILE } else { 0 };
            if skipped || src.as_deref() == Some("") {
                n.script_flags |= SCRIPT_RUN;
            }
        }
        if skipped {
            return EndTag::Nothing;
        }
        if src.as_deref() == Some("") {
            return EndTag::Error;
        }
        let source = self.source_of(id, doc);
        let listed = Listed { module: ty == MODULE, is_async, url: source.name().map(str::to_owned), streamed };
        if let Some(state) = self.realm_state_mut(cid) {
            if !streamed {
                state.parser_list.push(id);
            }
            state.parser_decided.insert(id, listed.clone());
        }
        EndTag::Listed(listed, source)
    }
    // What the script element `id`, of document `doc`, runs by as it is now (`Source`).
    pub(crate) fn source_of(&mut self, id: NodeId, doc: NodeId) -> Source {
        let Some(src) = self.get(id).and_then(script_source).filter(|s| !s.is_empty()).map(str::to_owned) else {
            return Source::Inline(self.script_text(id));
        };
        let url = self.parse_document_url(doc, &src).map(|u| u.href().to_owned());
        Source::External { name: url.clone().unwrap_or(src), url }
    }
    // …and, prepared out of the list (`BY_PARSER_LIST`), what its end tag decided — taken — and it run by "the end"'s
    // reckoning: none for one that was not listed, or that ran.
    pub(crate) fn take_listed(&mut self, cid: i32, id: NodeId) -> Option<Listed> {
        let listed = self.realm_state_mut(cid)?.parser_decided.remove(&id)?;
        let n = self.get_mut_quietly(id)?;
        if n.script_flags & SCRIPT_RUN != 0 {
            return None;
        }
        n.script_flags |= SCRIPT_RUN;
        Some(listed)
    }
}

// Whether code compiled under the script name `url` is the page's — None for the driver's own: the snapshot's, the
// host's `<eval>` its script runners are compiled under, none at all — and, where it is, whether it is code the page's
// document compiled (an inline script, a handler content attribute, a string timer: `inline://…`, `csim-eval…`), whose
// URL is the document's.
pub(crate) fn page_script(url: &str) -> Option<bool> {
    if url.is_empty() || url.contains(char::is_whitespace) || url == "<snapshot>" || url == "<eval>" {
        return None;
    }
    Some(url.starts_with("inline://") || url.starts_with("csim-eval"))
}

// Where an exception was thrown, by its V8 `stack`: its top frame of the page's (`at f (url:line:col)` / `at
// url:line:col`) — the driver's own skipped (`page_script`), as a browser's bindings are no frame of a stack — as
// `(document, url, line, column)`, `document` where the frame is code the page's document compiled, whose URL is the
// document's: `new Function` and `eval` too (V8's `eval at f (url:L:C), <anonymous>:L:C`), its `url` that of the script
// that evaluated it, where a script of the page's from a URL did ("" otherwise). None for a stack of no such frame.
pub(crate) fn stack_location(stack: &str) -> Option<Place> {
    fn number(s: &str) -> Option<u32> {
        s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten()
    }
    fn line_col(s: &str) -> Option<(&str, u32, u32)> {
        let (rest, col) = s.rsplit_once(':')?;
        let (rest, line) = rest.rsplit_once(':')?;
        Some((rest, number(line)?, number(col)?))
    }
    // (…the place of a frame — after the function's name, which a page may make anything (`foo (bar)`): the last ` (`, as
    // no script URL has a space)
    fn place(frame: &str) -> Option<(&str, u32, u32)> {
        let place = frame.rsplit_once(" (").map_or(frame, |(_, p)| p);
        line_col(place.strip_suffix(')').unwrap_or(place))
    }
    for line in stack.lines() {
        let Some(frame) = line.trim_start().strip_prefix("at ").filter(|_| line.starts_with(char::is_whitespace)) else { continue };
        let evaluated = frame.contains("(eval at ").then(|| frame.strip_suffix(')')?.rsplit_once(", <anonymous>:")).flatten();
        let at = evaluated.and_then(|(origin, lc)| Some((origin, lc.split_once(':')?))).and_then(|(origin, (l, c))| Some((origin, number(l)?, number(c)?)));
        if let Some((origin, l, c)) = at {
            // (…the innermost `eval at` of a chain of them: the script whose code the first evaluation was)
            let outer = origin.rsplit_once("eval at ").map_or(origin, |(_, o)| o);
            let outer = outer.split_once(", <anonymous>").map_or(outer, |(o, _)| o);
            let url = place(outer).map(|(u, _, _)| u).filter(|u| page_script(u) == Some(false)).unwrap_or("");
            return Some((true, url.to_owned(), l, c));
        }
        let Some((url, l, c)) = place(frame) else { continue };
        let Some(document) = page_script(url) else { continue };
        return Some((document, url.to_owned(), l, c));
    }
    None
}

// A place in a page's script, as `stack_location` says it: whether the script is its document's own code, the script's
// URL, the line and the column.
type Place = (bool, String, u32, u32);

// Where V8 says the exception `e` was thrown — the location of the message it makes of it (an Error's, of where it was
// made, from the frames it keeps of its own, which neither `Error.prepareStackTrace` nor a written `stack` reaches; a
// SyntaxError's, of the place in its text that did not compile) — as `stack_location` says it, None where that is the
// driver's code or none.
fn thrown_at(scope: &mut v8::PinScope<'_, '_>, e: v8::Local<'_, v8::Value>) -> Option<Place> {
    let message = v8::Exception::create_message(scope, e);
    message_place(scope, message)
}
fn message_place(scope: &mut v8::PinScope<'_, '_>, message: v8::Local<'_, v8::Message>) -> Option<Place> {
    let url = message.get_script_resource_name(scope).filter(|n| n.is_string())?.to_rust_string_lossy(scope);
    let document = page_script(&url)?;
    let line = message.get_line_number(scope)? as u32;
    Some((document, url, line, message.get_start_column() as u32 + 1))
}

// The exception the page's code last threw at the driver (`watched`), where V8 has its place from the throw alone: a value
// that is no Error, which keeps no frames of its own.
pub(crate) struct Thrown {
    value: v8::Global<v8::Value>,
    place: Place,
}
// `run`, page code the driver calls and reports the exceptions of — the place of one that is no Error kept for its report
// (`exceptionSite`), as V8 tells it only while it is on its way up; the exception goes on to the caller.
fn watched<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, run: impl FnOnce(&mut v8::PinScope<'s, 'i>) -> Option<v8::Local<'s, v8::Value>>) -> Option<v8::Local<'s, v8::Value>> {
    v8::tc_scope!(let tc, scope);
    let value = crate::error_stacks::calling_page(tc, run);
    if let Some(e) = tc.exception().filter(|e| !e.is_native_error()) {
        // (…of a script with no name, an evaluation's, the document's, as Chrome has it)
        let place = tc.message().and_then(|message| match message.get_script_resource_name(tc) {
            Some(name) if name.is_string() => message_place(tc, message),
            _ => Some((true, String::new(), message.get_line_number(tc)? as u32, message.get_start_column() as u32 + 1)),
        });
        let value = v8::Global::new(tc, e);
        crate::dom::dom(tc).thrown = place.map(|place| Thrown { value, place });
    }
    if tc.has_caught() && !tc.has_terminated() {
        tc.rethrow();
    }
    value
}
// …`call`, the page's callback `f` invoked: its realm the entry realm while it runs, on a page of several — Web IDL "invoke
// a callback function" prepares to run script in it (navigables.rs `entry_realm`).
fn invoked<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, f: v8::Local<'_, v8::Function>, call: impl FnOnce(&mut v8::PinScope<'s, 'i>) -> Option<v8::Local<'s, v8::Value>>) -> Option<v8::Local<'s, v8::Value>> {
    if crate::dom::dom(scope).arena.navigables.linked.get() == 0 {
        return watched(scope, call);
    }
    let realm = f.get_creation_context(scope).and_then(|context| {
        let global = context.global(scope);
        crate::dom::realm_of_global(scope, global)
    });
    let before = realm.map(|realm| crate::dom::dom(scope).arena.navigables.enter(Some(realm)));
    let answer = watched(scope, call);
    if let Some(before) = before {
        crate::dom::dom(scope).arena.navigables.enter(before);
    }
    answer
}
// __dom.callWatched(f, this, ...args) -> what the page's function `f` answers, called with them (`invoked`).
fn call_watched_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let (this, count) = (args.get(1), (args.length() - 2).max(0));
    let answer = if count == 1 {
        invoked(scope, f, |scope| f.call(scope, this, &[args.get(2)]))
    } else {
        let list: Vec<v8::Local<v8::Value>> = (0..count).map(|i| args.get(i + 2)).collect();
        invoked(scope, f, |scope| f.call(scope, this, &list))
    };
    if let Some(value) = answer {
        rv.set(value);
    }
}
// __dom.callListener(f, this, argument) -> …an event listener's, or what gets its `handleEvent`, whose realm the dispatch has
// entered (events.js `invokeEntries`): that of the function an event handler has, which is not its listener's.
fn call_listener_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    if let Some(value) = watched(scope, |scope| f.call(scope, args.get(1), &[args.get(2)])) {
        rv.set(value);
    }
}
// What a plain list of the driver's holds.
fn list_items<'s>(scope: &mut v8::PinScope<'s, '_>, list: v8::Local<'_, v8::Value>) -> Vec<v8::Local<'s, v8::Value>> {
    let list = v8::Local::<v8::Array>::try_from(list).ok();
    list.map_or_else(Vec::new, |list| (0..list.length()).filter_map(|i| list.get_index(scope, i)).collect())
}
// __dom.applyWatched(f, this, args) -> …with `args`, a plain list of the driver's.
fn apply_watched_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let list = list_items(scope, args.get(2));
    let this = args.get(1);
    if let Some(value) = invoked(scope, f, |scope| f.call(scope, this, &list)) {
        rv.set(value);
    }
}
// __dom.constructWatched(f) -> what the page's constructor `f` makes of no argument (`watched`).
fn construct_watched_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    if let Some(value) = watched(scope, |scope| f.new_instance(scope, &[]).map(Into::into)) {
        rv.set(value);
    }
}

// Where the page script running now is, its innermost frame of the page's, as `stack_location` says it.
pub(crate) fn running_place(scope: &mut v8::PinScope<'_, '_>) -> Option<Place> {
    let trace = v8::StackTrace::current_stack_trace(scope, 32)?;
    (0..trace.get_frame_count()).find_map(|i| {
        let frame = trace.get_frame(scope, i)?;
        let url = frame.get_script_name_or_source_url(scope)?.to_rust_string_lossy(scope);
        let document = page_script(&url)?;
        Some((document, url, frame.get_line_number() as u32, frame.get_column() as u32))
    })
}

// The line of its document a `line` of the code named `url` is: an inline script's counted from the line its text begins
// on (`inline://…@N`: bridge.entry.js `executeClassicScript`, where the parser made it), any other's its own.
pub(crate) fn document_line(url: &str, line: u32) -> u32 {
    let start = url.strip_prefix("inline://").and_then(|r| r.split_once('@')).and_then(|(_, n)| n.split('~').next()?.parse::<u32>().ok());
    start.map_or(line, |s| line + s.saturating_sub(1))
}

// __dom.scriptEnter(el, body, url) -> `[label, referring, map]`: HTML "execute the script element" for the classic script
// `el` whose source text is `body`, about to run — `url` the URL of the external file it came from (null: an inline one).
// What it runs as (`label`): its URL, an inline one's `inline://<hash>` — named by its text, hashed for it alone: an
// external one's, a bundle of megabytes, is its URL — with the line of its document its text begins on where the parser
// made it, which its errors are counted from (`text_lines`, taken: it runs once; `exceptionSite`); the referring script
// an `import()` it makes is of (module_map.rs `classic_referring`, `ReferringScript::to_value`) where its text may make one — an external one's
// whatever its text, unscanned; and the URL its text's `sourceMappingURL` comment names, an external one's (`mapping_url`),
// else null.
fn script_enter_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let cid = crate::dom::realm_id(scope);
    let Ok(body) = v8::Local::<v8::String>::try_from(args.get(1)) else { return };
    let url = args.get(2).is_string().then(|| args.get(2).to_rust_string_lossy(scope));
    let (label, referring, map) = match url {
        Some(url) => {
            let units = body.length().min(MAPPING_TAIL);
            let mut tail = vec![0u16; units];
            body.write_v2(scope, (body.length() - units) as u32, &mut tail, v8::WriteFlags::empty());
            let referring = crate::module_map::classic_referring(scope, cid, el, Some(&url));
            (url, referring, mapping_url(&tail))
        }
        None => {
            let text = crate::dom::utf16_arg(scope, body.into());
            let line = crate::dom::realm(scope, cid).text_lines.remove(&el).unwrap_or(0);
            let label = inline_label(crate::dom::realm(scope, cid), cid, &text, line);
            let imports = may_import(&text) || crate::dom::realm(scope, cid).csp.asks_evaluated_imports();
            let referring = if imports { crate::module_map::classic_referring(scope, cid, el, None) } else { Default::default() };
            (label, referring, None)
        }
    };
    let label = v8::String::new(scope, &label).unwrap().into();
    let referring = referring.to_value(scope);
    let map = map.map_or_else(|| v8::null(scope).into(), |m| v8::String::new_from_two_byte(scope, &m, v8::NewStringType::Normal).unwrap().into());
    rv.set(v8::Array::new_with_elements(scope, &[label, referring, map]).into());
}
// The name code of the document's own, `text` from its line `line` on, is compiled under, in a document at the calling
// realm's URL.
fn inline_label(arena: &mut RealmArena, cid: i32, text: &[u16], line: u32) -> String {
    let label = format!("inline://{:x}{}", text_hash(text), if line > 1 { format!("@{line}") } else { String::new() });
    if let Some(state) = arena.realm_state_mut(cid)
        && state.inline_scripts.get(&label).is_none_or(|url| **url != *state.location.href())
    {
        state.inline_scripts.insert(label.clone(), state.location.href().into());
    }
    label
}

// __dom.compileHandler(body, name, params, scopes, line) -> the function of an event handler content attribute's text
// `body`, `name` its name, `params` its parameters (`event`) and `scopes` the objects of its scope chain, the outermost
// first (HTML "getting the current value of the event handler"); `line` the one of its document the text begins on
// (`inlineHandler`), which the function's code is counted from. What is no function body is a SyntaxError.
// (…the scopes `with` statements round it: V8 takes no Proxy, which a document is, for one of `CompileFunction`'s)
fn compile_handler_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let scopes = list_items(scope, args.get(3));
    let (name, params) = (args.get(1).to_rust_string_lossy(scope), args.get(2).to_rust_string_lossy(scope));
    let text = crate::dom::utf16_arg(scope, args.get(0));
    let line = args.get(4).uint32_value(scope).unwrap_or(1);
    let cid = crate::dom::realm_id(scope);
    let label = inline_label(crate::dom::realm(scope, cid), cid, &text, line);
    let compile = |scope: &mut v8::PinScope<'_, '_>, text: &[u16], params: &[String], before: i32| {
        let params: Vec<_> = params.iter().map(|p| v8::String::new(scope, p).unwrap()).collect();
        let text = v8::String::new_from_two_byte(scope, text, v8::NewStringType::Normal)?;
        let label = v8::String::new(scope, &label).unwrap().into();
        let origin = v8::ScriptOrigin::new(scope, label, -before, 0, false, -1, None, false, false, false, None);
        let mut source = v8::script_compiler::Source::new(text, Some(&origin));
        let (options, reason) = (v8::script_compiler::CompileOptions::NoCompileOptions, v8::script_compiler::NoCacheReason::NoReason);
        v8::script_compiler::compile_function(scope, &mut source, &params, &[], options, reason).map(|f| v8::Global::new(scope, f))
    };
    // (…a text that is no function body by itself, which only one with a `}` can hide: `}, onclick() {`)
    if text.contains(&u16::from(b'}')) && compile(scope, &text, &[], 0).is_none() {
        return;
    }
    let names: Vec<String> = (0..scopes.len()).map(|i| format!("$scope{i}")).collect();
    let withs: String = names.iter().map(|n| format!("with ({n}) ")).collect();
    let factory: Vec<u16> = format!("{withs}{{ return {{ {name}: function ({params}) {{\n").encode_utf16().chain(text.iter().copied()).chain(format!("\n}} }}.{name}; }}").encode_utf16()).collect();
    let Some(factory) = compile(scope, &factory, &names, 1) else { return };
    let undefined = v8::undefined(scope).into();
    if let Some(handler) = v8::Local::new(scope, factory).call(scope, undefined, &scopes) {
        rv.set(handler);
    }
}
// The URL the document the inline script `label` ran in was at: realm `cid`'s, where it ran one of that name, else another's.
fn inline_document(arena: &RealmArena, cid: i32, label: &str) -> Option<std::rc::Rc<str>> {
    let ran = |realm: i32| arena.realm_state(realm).and_then(|state| state.inline_scripts.get(label));
    ran(cid).or_else(|| arena.realm_ids().into_iter().find_map(ran)).cloned()
}
// An inline script's text's hash, what its label names it by: djb2 over its UTF-16 code units.
fn text_hash(text: &[u16]) -> u32 {
    text.iter().fold(5381u32, |h, &c| h.wrapping_shl(5).wrapping_add(h).wrapping_add(u32::from(c)))
}
// Whether a script's text may make an `import()` — `import` as a word, white space, then `(` (or a comment's `/` there):
// one that cannot is compiled with no referring script, which is part of what V8 keys its code by, and names its document's
// URL: a page's inline scripts would be compiled anew at each URL that has them. (…but where a policy asks what an import's
// nonce is and lets strings be evaluated, one of which may import: csp.rs `asks_evaluated_imports`)
fn may_import(text: &[u16]) -> bool {
    const IMPORT: [u16; 6] = [b'i' as u16, b'm' as u16, b'p' as u16, b'o' as u16, b'r' as u16, b't' as u16];
    let word = |c: u16| c < 0x80 && (c as u8).is_ascii_alphanumeric() || c == u16::from(b'_');
    text.windows(IMPORT.len()).enumerate().any(|(at, w)| {
        w == IMPORT
            && (at == 0 || !word(text[at - 1]))
            && text[at + IMPORT.len()..].iter().find(|&&c| !js_space(c)).is_some_and(|&c| c == u16::from(b'(') || c == u16::from(b'/'))
    })
}
// ECMAScript WhiteSpace and LineTerminator: what `\s` is.
fn js_space(c: u16) -> bool {
    matches!(c, 0x09..=0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
// How much of a script's text closing it a `sourceMappingURL` comment is looked for in: a read of that tail alone, an inline
// data: map, which would cost a scan of the whole text, never one.
const MAPPING_TAIL: usize = 512;
// The URL the `sourceMappingURL` comment (`//# …`, or the older `//@ …`) closing `tail` names — with nothing but white space
// after it — or None; never a data: one (the host's twin, for a module: stack_resolver.rb `StackResolver.mapping_url`).
fn mapping_url(tail: &[u16]) -> Option<Vec<u16>> {
    const KEY: &str = "sourceMappingURL=";
    let key: Vec<u16> = KEY.encode_utf16().collect();
    let end = tail.len() - tail.iter().rev().take_while(|&&c| js_space(c)).count();
    let token = tail[..end].iter().rposition(|&c| js_space(c)).map_or(0, |at| at + 1);
    (0..end.saturating_sub(2)).find_map(|at| {
        let slashes = tail[at] == u16::from(b'/') && tail[at + 1] == u16::from(b'/') && matches!(tail[at + 2], 0x23 | 0x40);
        let from = at + 3 + tail[(at + 3).min(end)..end].iter().take_while(|&&c| js_space(c)).count();
        let url = from + key.len();
        (slashes && tail[from.min(end)..end].starts_with(&key) && url < end && url >= token).then(|| tail[url..end].to_vec())
    })
    .filter(|url| !url.starts_with(&"data:".encode_utf16().collect::<Vec<_>>()))
}

// src/v8_shim.cc: the function a bound function calls.
unsafe extern "C" {
    fn csim_bound_target(f: *const v8::Function) -> *const v8::Function;
    fn csim_script_id(script: *const v8::Script) -> i32;
}
// The name of the script the function `f` was compiled in — a bound one's or a callable proxy's target's — where it is a
// page script's of a URL (`page_script`).
fn function_script(scope: &mut v8::PinScope<'_, '_>, f: v8::Local<'_, v8::Value>) -> Option<String> {
    let f = v8::Local::<v8::Function>::try_from(f).ok()?;
    // SAFETY: the shim answers a handle of this callback's scope (a `Local`'s representation), never a null one.
    let f: v8::Local<v8::Function> = unsafe { std::mem::transmute(csim_bound_target(&*f)) };
    let url = f.get_script_origin(scope).resource_name().filter(|n| n.is_string())?.to_rust_string_lossy(scope);
    (page_script(&url) == Some(false)).then_some(url)
}

// __dom.exceptionSite(e, error, where, callback, given) -> `[muted, document, url, line, column]` (`url` '' for code of
// the document's of no URL known) — HTML "report an exception"'s
// location of the exception `e` and whether its errors are muted — or `[muted]` where it says nowhere. Its location where
// V8 says it was thrown (`thrown_at`, which no page's `Error.prepareStackTrace` or written `stack` rewrites), else its
// `stack`'s top frame of the page's (`stack_location`: an Error the driver's own code made, a binding's DOMException) —
// read too where V8's place is the document's code, as an evaluation's names the script that made it; and only after V8
// was asked, as an Error's `stack` once made leaves it no frames of its own to make a message of — and only of an
// `error` (an Error or a DOMException of any realm, the bindings' brand checks), a getter's throw no stack: the report
// is made all the same, as a browser's consults no page getter — else, of one `given` to `reportError()`, where the
// script that calls it is, and of any other where it was thrown (`watched`). Muted where a
// script it came out of is a classic one whose errors are (`muted_scripts`), and, where V8 says nowhere (a thrown string,
// an evaluation's code, whose stack a page may have rewritten), where the script it was run as (`where`, its URL) or the
// callback that threw it is.
// KNOWN GAPS: an Error is judged by where it was MADE, as its report has only it to go by — one a muted script made and
// the page threw is muted, where Chrome reports it at the page's throw; and a script's verdict is its URL's, as last
// fetched (a no-cors and a CORS fetch of one URL share it).
fn exception_site_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let e = args.get(0);
    let thrown = thrown_at(scope, e);
    let mut stack = None;
    if thrown.as_ref().is_none_or(|t| t.0) && args.get(1).is_true() {
        v8::tc_scope!(let tc, scope);
        let key = v8::String::new(tc, "stack").unwrap();
        if let Some(text) = e.to_object(tc).and_then(|o| o.get(tc, key.into())).filter(|t| t.is_string()) {
            stack = stack_location(&text.to_rust_string_lossy(tc));
        }
    }
    let given = args.get(4).is_true();
    if given && thrown.is_none() && stack.is_none() {
        stack = running_place(scope);
    }
    // (…of a value that is no Error, where it was thrown: `watched`)
    let watched = crate::dom::dom(scope).thrown.take().filter(|_| !given);
    if let Some(watched) = watched.filter(|_| thrown.is_none() && stack.is_none()) {
        if v8::Local::new(scope, &watched.value).same_value(e) {
            stack = Some(watched.place);
        }
    }
    let cid = crate::dom::realm_id(scope);
    let mut muted = false;
    if !crate::dom::realm(scope, cid).muted_scripts.is_empty() {
        let mut scripts: Vec<String> = [&thrown, &stack].into_iter().flatten().map(|at| at.1.clone()).collect();
        if thrown.is_none() {
            scripts.push(args.get(2).to_rust_string_lossy(scope));
            scripts.extend(function_script(scope, args.get(3)));
        }
        let muted_scripts = &crate::dom::realm(scope, cid).muted_scripts;
        muted = scripts.iter().any(|url| !url.is_empty() && muted_scripts.contains(url));
    }
    let site = site_value(scope, muted, thrown.or(stack));
    rv.set(site);
}
fn site_value<'s>(scope: &mut v8::PinScope<'s, '_>, muted: bool, place: Option<Place>) -> v8::Local<'s, v8::Value> {
    let muted = v8::Boolean::new(scope, muted).into();
    let Some((document, url, line, column)) = place else { return v8::Array::new_with_elements(scope, &[muted]).into() };
    // (…an inline script's its document's, where it is one that ran, other code of a document's none known)
    let cid = crate::dom::realm_id(scope);
    let of_document = document.then(|| inline_document(&crate::dom::dom(scope).arena, cid, &url).unwrap_or_default());
    let items = [
        muted,
        v8::Boolean::new(scope, document).into(),
        v8::String::new(scope, of_document.as_deref().unwrap_or(&url)).map_or_else(|| v8::undefined(scope).into(), Into::into),
        v8::Integer::new_from_unsigned(scope, document_line(&url, line)).into(),
        v8::Integer::new_from_unsigned(scope, column).into(),
    ];
    v8::Array::new_with_elements(scope, &items).into()
}

// __dom.isNativeError(v) -> whether `v` is an Error of any realm: its [[ErrorData]] — asked of no getter, trap or
// `Symbol.toStringTag` of the page's, as a thrown value's report runs none (a revoked proxy's would throw).
fn is_native_error_op(_: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(args.get(0).is_native_error());
}

// __dom.thrownText(v) -> the text V8 makes of the thrown value `v` for its message, running no code of the page's: what
// a report says of one whose own string conversion throws (a revoked proxy's).
fn thrown_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = v8::Exception::create_message(scope, args.get(0)).get(scope).to_rust_string_lossy(scope);
    let text = text.strip_prefix("Uncaught ").unwrap_or(&text);
    if let Some(text) = v8::String::new(scope, text) {
        rv.set(text.into());
    }
}

// __dom.runningScriptMuted() -> whether the script of the page's that is running — the top frame of the stack that is a
// page script's (`page_script`) — is a classic one whose errors are muted (`muted_scripts`): the script a promise it
// rejected was rejected by (HTML HostPromiseRejectionTracker). At once false where no script is muted, as a page's
// rejections are many and its muted scripts few.
fn running_script_muted_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let cid = crate::dom::realm_id(scope);
    if crate::dom::realm(scope, cid).muted_scripts.is_empty() {
        return;
    }
    let Some(trace) = v8::StackTrace::current_stack_trace(scope, RUNNING_SCRIPT_FRAMES) else { return };
    for i in 0..trace.get_frame_count() {
        let Some(name) = trace.get_frame(scope, i).and_then(|f| f.get_script_name_or_source_url(scope)) else { continue };
        let url = name.to_rust_string_lossy(scope);
        match page_script(&url) {
            Some(false) => return rv.set_bool(crate::dom::realm(scope, cid).muted_scripts.contains(&url)),
            Some(true) => return,
            None => {}
        }
    }
}
// (…as deep as the driver's own frames go beneath a promise rejected: the rejection tracker's call into the bindings)
const RUNNING_SCRIPT_FRAMES: usize = 16;

// __dom.scriptOnStack() -> whether script runs beneath the caller — HTML's JavaScript execution context stack not empty,
// as "clean up after running script" asks after a callback: a microtask running (its realm's queue: a checkpoint inside
// one does nothing), or a frame of the page's on the stack (`driver_frame`'s other) — code the page made with `eval` or
// `new Function` included, as a handler attribute's is. The driver's own frames are no script's: an event the host fires
// through the bindings has an empty stack beneath its listeners, one a page's `dispatchEvent` fires the page's. Where no
// stack can be had, script is taken to be running: no checkpoint is the one that cannot run a page's microtasks early.
// (…every realm's frames in the trace, as every realm of the isolate shares one security token — rusty_racer's; a trace
// leaves out the frames of another's, which would read as no script)
fn script_on_stack_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if scope.get_current_context().get_microtask_queue().is_running_microtasks() {
        return rv.set_bool(true);
    }
    // (…asked of as many frames as the bindings' own go beneath a callback, and of more where they all were: a trace is
    // taken of the frames there are, so a limit above the stack costs nothing, one below it a second trace — the parser's
    // script run at its end tag is some twenty frames down, its `load`'s checkpoint asking from there)
    let mut limit = STACK_FRAMES;
    loop {
        let Some(trace) = v8::StackTrace::current_stack_trace(scope, limit) else { return rv.set_bool(true) };
        let count = trace.get_frame_count();
        for i in 0..count {
            let Some(frame) = trace.get_frame(scope, i) else { continue };
            if !driver_frame(scope, &frame) {
                return rv.set_bool(true);
            }
        }
        if count < limit {
            return rv.set_bool(false);
        }
        limit *= 4;
    }
}
const STACK_FRAMES: usize = 32;
// The page's script the topmost frame not the driver's is of (`driver_frame`), by the script id and name of its code —
// code an `eval` or a `Function` made looked through to the page's frame that called it (the script that made it, as an
// `eval` does; a `Function` made earlier, its caller's: the stack holds no maker, nor can a frame's host-defined options
// be read). None where no page's script is on the stack, nor for such code the driver called (a listener, a timer's
// callback, an event handler the driver compiled).
pub(crate) struct PageFrame {
    pub(crate) id: i32,
    pub(crate) name: String,
}
pub(crate) fn page_frame(scope: &mut v8::PinScope<'_, '_>) -> Option<PageFrame> {
    // (…asked of more frames where the driver's and the evals' were all there were: `script_on_stack`)
    let mut limit = STACK_FRAMES;
    loop {
        let trace = v8::StackTrace::current_stack_trace(scope, limit)?;
        let count = trace.get_frame_count();
        let mut through_eval = false;
        for i in 0..count {
            let Some(frame) = trace.get_frame(scope, i) else { continue };
            if frame.is_eval() {
                through_eval = true;
            } else if !driver_frame(scope, &frame) {
                let name = frame.get_script_name_or_source_url(scope).map(|n| n.to_rust_string_lossy(scope)).unwrap_or_default();
                return Some(PageFrame { id: frame.get_script_id() as i32, name });
            } else if through_eval {
                return None;
            }
        }
        if count < limit {
            return None;
        }
        limit *= 4;
    }
}
// Whether `frame` is the driver's own code: the snapshot's (`<snapshot>`), the host's script runners' (`<eval>`), or of
// no script name — never code evaluated, which is the page's. Any other name is a page's script, whatever it holds (a
// `data:` URL's spaces: `page_script` reads names out of a stack's text, which these come from V8 apart from).
fn driver_frame(scope: &mut v8::PinScope<'_, '_>, frame: &v8::StackFrame) -> bool {
    if frame.is_eval() {
        return false;
    }
    let Some(name) = frame.get_script_name_or_source_url(scope) else { return true };
    // (…told by its length before its text, which the page's are seldom of)
    match name.length() {
        0 => true,
        6 | 10 => matches!(name.to_rust_string_lossy(scope).as_str(), "<eval>" | "<snapshot>"),
        _ => false,
    }
}

// …the script at `url` muted, or no longer: what its response was as it was fetched.
pub(crate) fn note_muted(arena: &mut crate::dom::RealmArena, url: &str, muted: bool) {
    if muted {
        arena.muted_scripts.insert(url.to_owned());
    } else {
        arena.muted_scripts.remove(url);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "exceptionSite", exception_site_op);
    crate::dom::register(scope, ns, "callWatched", call_watched_op);
    crate::dom::register(scope, ns, "applyWatched", apply_watched_op);
    crate::dom::register(scope, ns, "callListener", call_listener_op);
    crate::dom::register(scope, ns, "constructWatched", construct_watched_op);
    crate::dom::register(scope, ns, "isNativeError", is_native_error_op);
    crate::dom::register(scope, ns, "thrownText", thrown_text_op);
    crate::dom::register(scope, ns, "scriptEnter", script_enter_op);
    crate::dom::register(scope, ns, "compileHandler", compile_handler_op);
    crate::dom::register(scope, ns, "runningScriptMuted", running_script_muted_op);
    crate::dom::register(scope, ns, "scriptOnStack", script_on_stack_op);
    crate::dom::register(scope, ns, "scriptBlocksParser", script_blocks_parser_op);
    crate::dom::register(scope, ns, "scriptType", script_type_op);
    crate::dom::register(scope, ns, "scriptSource", script_source_op);
    crate::dom::register(scope, ns, "scriptSupports", script_supports_op);
    crate::dom::register(scope, ns, "scriptFlags", script_flags_op);
    crate::dom::register(scope, ns, "setScriptFlags", set_script_flags_op);
    crate::dom::register(scope, ns, "prepareScript", prepare_script_op);
    crate::dom::register(scope, ns, "runClassicScript", run_classic_script_op);
    crate::dom::register(scope, ns, "classicScriptParses", classic_script_parses_op);
    crate::dom::register(scope, ns, "scriptCompiledBefore", script_compiled_before_op);
}

// __dom.scriptCompiledBefore(label, length) — whether the classic script `label` of `length` code units was compiled in
// this isolate before, from the code the host's bytecode cache keeps of it (engine.js `runScript`), which it is compiled
// from now where it was not: V8's compilation cache, the isolate's, holds the code of every script it compiled, keyed by
// its source and origin, so the same script run again — the same bundle on the next page — compiles at the cost of a
// lookup, its text never copied out to the host. A label and a length is a guess at the source, which only the cache's own
// lookup is sure of: a script of the same length under the same URL and of another text is compiled in full, never run
// as the other. Nor does the record outlive the cache: a collection that cleared it (`compilation_cache_clears`) has
// every script asking the host's cache again.
fn script_compiled_before_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let label = args.get(0).to_rust_string_lossy(scope);
    let length = args.get(1).uint32_value(scope).unwrap_or(0);
    let clears = compilation_cache_clears();
    let dom = crate::dom::dom(scope);
    if dom.compiled_scripts_clears != clears {
        dom.compiled_scripts.clear();
        dom.compiled_scripts_clears = clears;
    }
    rv.set_bool(!dom.compiled_scripts.insert((label, length)));
}

// How many collections have cleared an isolate's compilation cache — any isolate's: what the host's records of what an
// isolate compiled (`scriptCompiledBefore`, v8_runtime.rb `@compiled_module_urls`) are good for only as long as this
// stands where it stood as they were begun. V8 clears the cache, at the start, in every collection of all it can
// (`Heap::CollectAllAvailableGarbage`, which tells its callbacks so): `LowMemoryNotification` — rusty_racer's after a
// script ran out of heap, the specs' full collection (node_handle.rs `collectGarbage`) — its own last resort at the
// heap's limit, and a heap snapshot's. (`MemoryPressureNotification`'s critical level clears it in no collection, and
// tells no callback: nothing here sends one.) Counted for the process, not the isolate — a callback's data would outlive
// the isolate's slots, which go before its teardown collection — so a worker's clears the window's records as well,
// which then ask the host's bytecode cache once more: a cost, never a script run as another.
static COMPILATION_CACHE_CLEARS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn compilation_cache_clears() -> u64 {
    COMPILATION_CACHE_CLEARS.load(std::sync::atomic::Ordering::Relaxed)
}

unsafe extern "C" fn count_compilation_cache_clear(_isolate: v8::UnsafeRawIsolatePtr, _type: v8::GCType, flags: v8::GCCallbackFlags, _data: *mut std::ffi::c_void) {
    if flags.0 & v8::GCCallbackFlags::kGCCallbackFlagCollectAllAvailableGarbage.0 != 0 {
        COMPILATION_CACHE_CLEARS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

// …counted in `isolate` from now on: once an isolate, as its engine state is made (dom.rs `dom`).
pub(crate) fn count_compilation_cache_clears(isolate: &mut v8::Isolate) {
    isolate.add_gc_prologue_callback(count_compilation_cache_clear, std::ptr::null_mut(), v8::GCType::kGCTypeMarkSweepCompact);
}

// __dom.runClassicScript(label, source, referring, cache, stale) — HTML "run a classic script": `source` compiled as a
// Script of the calling realm, named `label` (its URL, an inline one's `inline://…`: what its errors' stacks name), its
// record carrying the referring script `referring` (`scriptEnter`; 0: none) for the `import()`s it makes, and run —
// ECMA-262 ScriptEvaluation, so its top-level declarations are the realm's global ones, a `let` / `const` /
// `class` in the global lexical environment every later script shares, a redeclaration of one a SyntaxError
// GlobalDeclarationInstantiation throws before any of it runs. What it throws — its SyntaxError, its own throw — is
// left pending, thrown at the caller as the op returns.
// A script the host's bytecode cache keeps the code of (engine.js `runScript`) is compiled from `cache`, a Uint8Array,
// and `stale()` called where the engine refused it — compiled here, from the very string the page has, so the isolate's
// compilation cache keys the script by it: the same bundle run on the next page — the text the isolate holds of it
// (subresource_obtain.rs `held_text_in`) — is found by that string's identity, where a copy of it made by the host
// was compared with it in full on every page.
fn run_classic_script_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(source) = v8::Local::<v8::String>::try_from(args.get(1)) else { return };
    let referring = crate::module_map::ReferringScript::of_value(scope, args.get(2));
    let host_defined = (referring.number != 0).then(|| {
        let options = v8::PrimitiveArray::new(scope, 1);
        let number = v8::Number::new(scope, referring.number as f64);
        options.set(scope, 0, number.into());
        options.into()
    });
    let origin = v8::ScriptOrigin::new(scope, args.get(0), 0, 0, false, -1, None, false, false, false, host_defined);
    let compiled = match v8::Local::<v8::Uint8Array>::try_from(args.get(3)) {
        Ok(cache) => {
            // (…read where the array keeps it, which `args` keeps alive through the compile: a host's blob is never on
            // the engine's heap)
            let mut storage = [0; v8::TYPED_ARRAY_MAX_SIZE_IN_HEAP];
            let bytes = cache.get_contents(&mut storage);
            let mut source = v8::script_compiler::Source::new_with_cached_data(source, Some(&origin), v8::script_compiler::CachedData::new(bytes));
            let script = v8::script_compiler::compile(scope, &mut source, v8::script_compiler::CompileOptions::ConsumeCodeCache, v8::script_compiler::NoCacheReason::NoReason);
            // (…a compile that failed after the refusal left its SyntaxError pending, and no code a fresh blob could be
            // made of)
            if script.is_some()
                && source.get_cached_data().is_some_and(|data| data.rejected())
                && let Ok(stale) = v8::Local::<v8::Function>::try_from(args.get(4))
            {
                // (…what the host's step throws no part of the script's run)
                v8::tc_scope!(let tc, scope);
                let undefined = v8::undefined(tc).into();
                stale.call(tc, undefined, &[]);
            }
            script
        }
        Err(_) => v8::Script::compile(scope, source, Some(&origin)),
    };
    if let Some(script) = compiled {
        // (…its code's script id the referring script a frame of it is: module_map.rs `activeScript`)
        if referring.number != 0 {
            let cid = crate::dom::realm_id(scope);
            let id = unsafe { csim_script_id(&*script) };
            crate::module_map::note_referring_script(scope, cid, id, referring);
        }
        watched(scope, |scope| script.run(scope));
    }
}
// __dom.classicScriptParses(source) — whether `source` parses as a classic script: one that does not has an error to
// rethrow (HTML "create a classic script"), told from one that threw as it ran.
fn classic_script_parses_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(source) = v8::Local::<v8::String>::try_from(args.get(0)) else { return };
    v8::tc_scope!(let tc, scope);
    rv.set_bool(v8::Script::compile(tc, source, None).is_some());
}
// Capybara::Simulated::Native.javascript_content(content_type) -> whether a response's `Content-Type` (Fetch "extract a
// MIME type") is a JavaScript MIME type, for the host's worker and service worker scripts.
pub(crate) fn javascript_content_for_ruby(content_type: String) -> bool {
    javascript_content(&content_type)
}
pub(crate) fn javascript_content(content_type: &str) -> bool {
    crate::mime::extract(content_type).is_some_and(|m| is_javascript_mime(&m.essence))
}
// Whether a module script's response may be one of its `kind` — the destination its module type fetches with (HTML
// "fetch a single module script"): a JSON module's (`json`) a JSON MIME type (`application/json`, `text/json`, any
// `+json`), a CSS module's (`style`) `text/css`, a text module's (`text`) any, any other a JavaScript MIME type.
pub(crate) fn module_content(content_type: &str, kind: &str) -> bool {
    match kind {
        "text" => true,
        "json" => crate::mime::extract(content_type).is_some_and(|m| crate::mime::is_json(&m.essence)),
        "style" => crate::mime::extract(content_type).is_some_and(|m| m.essence == "text/css"),
        _ => crate::mime::extract(content_type).is_some_and(|m| is_javascript_mime(&m.essence)),
    }
}

// The keywords of a `<link>`'s `as` (HTML): the preload destinations — what a `rel=preload` fetches — and the module
// preload destinations — what a `rel=modulepreload` does (a script-like one, `json`, `style`, `text`).
const PRELOAD_DESTINATIONS: [&str; 6] = ["fetch", "font", "image", "script", "style", "track"];
const MODULE_PRELOAD_DESTINATIONS: [&str; 9] = ["audioworklet", "paintworklet", "script", "serviceworker", "sharedworker", "worker", "json", "style", "text"];
fn as_keyword(as_value: &str) -> Option<&'static str> {
    PRELOAD_DESTINATIONS.iter().chain(&MODULE_PRELOAD_DESTINATIONS).copied().find(|d| d.eq_ignore_ascii_case(as_value))
}
// The destination a `<link rel=modulepreload>` fetches with, by its `as` (HTML "fetch and process the linked resource",
// modulepreload): the module preload destination it names, `script` for an `as` in no state (missing, empty, or naming
// no destination: `invalid-dest`); None for one naming a destination no module is (`audio`, `image`, `fetch`,
// `document`, …), which fetches nothing and fails — WPT preload/modulepreload-as.html, Chrome — and so for `text`, a module
// preload destination as the text has it, of a module both import, in Chrome 159 and Firefox 162.
pub(crate) fn modulepreload_destination(as_value: &str) -> Option<&'static str> {
    // (…the request destinations an `as` may name: Fetch's, `fetch` the empty one's keyword)
    const DESTINATIONS: [&str; 24] = [
        "audio", "audioworklet", "document", "embed", "fetch", "font", "frame", "iframe", "image", "json", "manifest", "object",
        "paintworklet", "report", "script", "serviceworker", "sharedworker", "style", "text", "track", "video", "webidentity",
        "worker", "xslt",
    ];
    let Some(named) = DESTINATIONS.iter().copied().find(|d| d.eq_ignore_ascii_case(as_value)) else { return Some("script") };
    MODULE_PRELOAD_DESTINATIONS.iter().copied().find(|d| *d == named && named != "text")
}
// The destination a `<link rel=preload>` fetches with (HTML "translate a preload destination"): the preload destination
// its `as` names, `fetch` the empty one — None for any other (missing, empty, no keyword, a module's alone: `json`,
// `worker`), which fetches nothing (Chrome and Firefox: no request, no event).
pub(crate) fn preload_destination(as_value: &str) -> Option<&'static str> {
    let named = as_keyword(as_value).filter(|d| PRELOAD_DESTINATIONS.contains(d))?;
    Some(if named == "fetch" { "" } else { named })
}

// Whether a script's response is refused before it runs, its fetch a network error (Fetch "main fetch"): its MIME type
// one a script never is — "should response to request be blocked due to its MIME type?": `audio/*`, `image/*`,
// `video/*`, `text/csv` — or, with `X-Content-Type-Options: nosniff` (`nosniff`, the header's value), one that is no
// JavaScript MIME type. (Its `integrity`, any request's, is the judge's: subresource_judge.rs `judge`.)
pub(crate) fn script_response_refused(content_type: &str, nosniff: &str) -> bool {
    let essence = crate::mime::extract(content_type).map(|m| m.essence);
    let never = essence.as_deref().is_some_and(|e| {
        ["audio/", "image/", "video/"].iter().any(|p| e.starts_with(p)) || e == "text/csv"
    });
    let sniffed = crate::fetch_rules::blocked_by_nosniff("script", content_type, nosniff);
    never || sniffed
}
// The encoding a classic script's response decodes with (HTML "fetch a classic script"): its `Content-Type`'s charset
// where that names one ("legacy extract an encoding": a label of none as good as none), else its document's.
pub(crate) fn classic_script_encoding(content_type: &str, document_charset: &str) -> &'static str {
    let charset = crate::mime::extract(content_type).and_then(|m| m.parameters.into_iter().find(|(n, _)| n == "charset").map(|(_, v)| v));
    charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .or_else(|| encoding_rs::Encoding::for_label(document_charset.as_bytes()))
        .map_or("UTF-8", |e| e.name())
}
// `HTMLScriptElement.supports(type)` (HTML §4.12.1.1): whether `type` names a script type this UA runs — what
// `prepare_script` runs: a classic script, a module and an import map; speculation rules, a type it knows, it does not.
fn supports(ty: &str) -> bool {
    matches!(ty, "classic" | "module" | "importmap")
}
// __dom.scriptSupports(type) -> `supports`.
fn script_supports_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ty = args.get(0).to_rust_string_lossy(scope);
    rv.set_bool(supports(&ty));
}

// __dom.scriptType(nid) -> what the script element's type is (`script_type`: `DATA_BLOCK`, `CLASSIC`, …).
fn script_type_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(DATA_BLOCK) };
    rv.set_uint32(dom(scope).arena.get(id).map_or(DATA_BLOCK, script_type));
}

// __dom.scriptSource(nid) -> the URL the script element names its source by, as written (`script_source`); undefined for
// an inline one.
fn script_source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let source = dom(scope).arena.get(id).and_then(script_source).map(str::to_owned);
    if let Some(source) = source.and_then(|s| v8::String::new(scope, &s)) {
        rv.set(source.into());
    }
}

// __dom.scriptFlags(nid) -> the script element's flags (`SCRIPT_*`).
fn script_flags_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    rv.set_uint32(dom(scope).arena.get(id).map_or(0, |n| u32::from(n.script_flags)));
}

// __dom.setScriptFlags(nid, mask, bits) — the script element's flags under `mask` become `bits`.
fn set_script_flags_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let mask = args.get(1).uint32_value(scope).unwrap_or(0) as u8;
    let bits = args.get(2).uint32_value(scope).unwrap_or(0) as u8;
    // (…no input to any memo of the arena, nor to a layout: a write that moves none)
    if let Some(n) = dom(scope).arena.get_mut_quietly(id) {
        n.script_flags = (n.script_flags & !mask) | (bits & mask);
    }
}

// What the parser's script at its end tag comes to where the parser does not run it there (`list_parser_script`).
pub(crate) enum EndTag {
    Nothing,
    Error,
    Listed(Listed, Source),
}

impl RealmArena {
    // The first of realm `cid`'s list of scripts to execute after parsing, in the order their end tags put them on it, taken
    // — none where none is left — of what its end tags listed, which leaves the `async` ones (`take_parser_async`).
    pub(crate) fn take_parser_next(&mut self, cid: i32) -> Option<NodeId> {
        let state = self.realm_state(cid)?;
        let at = state.parser_list.iter().position(|id| !listed_async(state, *id))?;
        Some(self.realm_state_mut(cid)?.parser_list.remove(at))
    }
    // …and which that is, left on the list.
    pub(crate) fn peek_parser_next(&self, cid: i32) -> Option<NodeId> {
        let state = self.realm_state(cid)?;
        state.parser_list.iter().copied().find(|id| !listed_async(state, *id))
    }
    // Whether the script `id` of that list is a module's.
    pub(crate) fn listed_module(&self, cid: i32, id: NodeId) -> bool {
        self.realm_state(cid).and_then(|state| state.parser_decided.get(&id)).is_some_and(|l| l.module)
    }
    // None of realm `cid`'s listed scripts runs: its parser aborted (HTML "abort a parser").
    pub(crate) fn forget_parser_scripts(&mut self, cid: i32) {
        if let Some(state) = self.realm_state_mut(cid) {
            state.parser_list.clear();
            state.parser_decided.clear();
        }
    }
}
// What of the `async` external scripts its end tags listed — the realm's parser's "set of scripts that will execute as soon
// as possible" — `take_parser_async` takes: every one (`waited` false); where its parser has waited on a fetch, every one
// whose fetch has landed by now (`waited`: `parser_waits`, script_fetch.rs `due_now`), none where it has not. A fetch
// takes no time here unless its server's does, so with the parser's first wait every one of the document's has landed
// whose server took none — as a browser's parser waiting has fetched ahead (Chrome and Firefox: one listed after a
// parser-blocking script still runs before DOMContentLoaded, csim-bench rvfn `y_after_block`) — and one whose server took
// time lands as its task comes, after DOMContentLoaded where that is later (both: `b inl dcl a`, r13 `q_asyblk_150_0`,
// `p_asyblk_50_0`).
pub(crate) fn take_parser_async(scope: &mut v8::PinScope<'_, '_>, cid: i32, waited: bool) -> Vec<NodeId> {
    let arena = crate::dom::realm(scope, cid);
    let Some(state) = arena.realm_state(cid).filter(|state| !waited || state.parser_waited) else { return Vec::new() };
    let listed = state.parser_list.clone();
    let candidates: Vec<NodeId> = listed.into_iter().filter(|id| listed_async(state, *id)).collect();
    let mut taken = Vec::with_capacity(candidates.len());
    for id in candidates {
        if !waited || crate::script_fetch::due_now(scope, cid, id) {
            taken.push(id);
        }
    }
    if let Some(state) = crate::dom::realm(scope, cid).realm_state_mut(cid) {
        state.parser_list.retain(|id| !taken.contains(id));
    }
    taken
}
// …whether a listed script is an `async` external one, as its end tag decided.
fn listed_async(state: &crate::dom::RealmState, id: NodeId) -> bool {
    state.parser_decided.get(&id).is_some_and(|l| l.is_async)
}
impl RealmArena {
    // The mark the realm's parser spins the event loop by as it waits on a fetch — a pending parsing-blocking script's, a
    // style sheet's that blocks a script, a deferred script's in "the end" — 0 for no spin
    // (timers.rs `spin_mark`): the tasks queued by now run before the fetch lands, as its response is a task queued as it
    // began (Chrome and Firefox: a zero timer set before a parser-blocking script, or before or after a deferred one, runs
    // before it — r13 `p_t0blk_*`, `p_t0dfr_*`, `q_dfrt0_0`, `q_t0css`). `lands`: a wait of the parser's own, with which its
    // async scripts land (`take_parser_async`'s `waited`).
    pub(crate) fn parser_waits(&mut self, cid: i32, lands: bool) -> f64 {
        if lands {
            if let Some(state) = self.realm_state_mut(cid) {
                state.parser_waited = true;
            }
        }
        self.spin_mark().map_or(0.0, |mark| mark as f64)
    }
}

// "Prepare the script text" of the script `id`, where preparing it `by` whom goes on to it — trusted_types.rs — false where
// it goes no further: one the parser prepares left preparable then.
pub(crate) fn prepare_text(scope: &mut v8::PinScope<'_, '_>, id: NodeId, by: u32) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.script_texts.is_none() || !arena.is_connected(id) || arena.get(id).is_none_or(|n| n.script_flags & started(by) != 0) {
        return true;
    }
    let prepared = crate::trusted_types::prepare_script_text(scope, id);
    if !prepared && by != BY_SCRIPT {
        crate::dom::dom(scope).arena.leave_preparable(id);
    }
    prepared
}
// The flag that says a script prepared `by` whom has been (`prepare_script`).
fn started(by: u32) -> u8 {
    if by == BY_SCRIPT { SCRIPT_ALREADY_STARTED } else { SCRIPT_RUN }
}

// __dom.scriptBlocksParser(nid) -> whether the script element blocks the parser (`blocks_parser`).
fn script_blocks_parser_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = nid_arg(scope, &args, 0);
    rv.set_bool(id.and_then(|id| crate::dom::dom(scope).arena.get(id)).is_some_and(blocks_parser));
}

// __dom.prepareScript(nid, by) -> `[what, url, text]`: what preparing the script element found it is to do, prepared `by` whom
// (`prepare_script`: `PREPARE_NONE`, …; `BY_*`), scripting disabled for it where its node document has no browsing context —
// and, of a module or a classic one, what it runs by as it is now (`Source`), a change of its attributes or its text before
// it runs changing nothing: an external one's URL, null for a `src` that is none, or an inline one's text (`url` undefined).
fn prepare_script_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let (id, by) = (nid_arg(scope, &args, 0), args.get(1).uint32_value(scope).unwrap_or(BY_SCRIPT));
    let found = id.and_then(|id| Some((id, crate::node_handle::node_document_of(scope, id)?)));
    let found = found.filter(|&(id, _)| prepare_text(scope, id, by));
    let arena = crate::dom::realm(scope, cid);
    let what = found.map_or(PREPARE_NONE, |(id, doc)| arena.prepare_script(id, arena.document_states.has_browsing_context(doc), by));
    let source = found.filter(|_| matches!(what, PREPARE_MODULE | PREPARE_CLASSIC)).map(|(id, doc)| arena.source_of(id, doc));
    let undefined: v8::Local<v8::Value> = v8::undefined(scope).into();
    let (url, text) = match source {
        Some(Source::External { url, .. }) => (crate::subresource_obtain::text_or_null(scope, url.as_deref()), undefined),
        Some(Source::Inline(text)) => (undefined, crate::dom::utf16_value(scope, &text)),
        None => (undefined, undefined),
    };
    let items = [v8::Integer::new_from_unsigned(scope, what).into(), url, text];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
    if let Some(id) = id {
        crate::csp::flush_of(scope, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use web_atoms::ns;

    use crate::dom::{NodeData, NodeKind};

    // A modulepreload's `as`: a module preload destination as it names it, `script` for none or no keyword, nothing
    // for any other destination (`fetch` its own: none); and what a module of each kind takes.
    #[test]
    fn a_modulepreload_fetches_by_its_as_and_a_module_takes_its_kinds_type() {
        assert_eq!(modulepreload_destination(""), Some("script"));
        assert_eq!(modulepreload_destination("bogus"), Some("script"));
        assert_eq!(modulepreload_destination("Style"), Some("style"));
        assert_eq!(modulepreload_destination("worker"), Some("worker"));
        assert_eq!(modulepreload_destination("image"), None);
        assert_eq!(modulepreload_destination("fetch"), None);
        assert_eq!(modulepreload_destination("text"), None);
        assert_eq!((preload_destination("Style"), preload_destination("fetch")), (Some("style"), Some("")));
        assert_eq!((preload_destination(""), preload_destination("bogus")), (None, None));
        assert_eq!((preload_destination("audio"), preload_destination("worker")), (None, None));
        assert_eq!((modulepreload_destination("audio"), modulepreload_destination("track")), (None, None));
        assert!(module_content("text/javascript; charset=utf-8", "script"));
        assert!(!module_content("text/javascript", "style") && !module_content("text/javascript", "json"));
        assert!(module_content("text/css", "style") && module_content("application/ld+json", "json"));
        assert!(module_content("text/plain", "text") && !module_content("text/plain", "script"));
        let of_type = |content_type: &str, ty| module_content(content_type, crate::module_map::destination(ty));
        assert!(of_type("application/json", 1) && !of_type("text/javascript", 1));
        assert!(!of_type("application/json", 0) && of_type("text/plain", 3));
    }

    #[test]
    fn an_exception_is_located_at_its_pages_top_frame() {
        let stack = "Error: x\n    at f (<snapshot>:1:2)\n    at g (http://a/s.js:10:5)\n    at http://a/t.js:3:4";
        assert_eq!(stack_location(stack), Some((false, "http://a/s.js".to_owned(), 10, 5)));
        assert_eq!(stack_location("E\n    at http://a/t.js:3:4"), Some((false, "http://a/t.js".to_owned(), 3, 4)));
        assert_eq!(stack_location("E\n    at h (eval at run (<snapshot>:1:1), <anonymous>:7:9)"), Some((true, String::new(), 7, 9)));
        // (…an evaluation's code named by the script of a URL that evaluated it, the innermost of a chain)
        assert_eq!(stack_location("E\n    at h (eval at f (http://a/s.js:1:2), <anonymous>:7:9)"), Some((true, "http://a/s.js".to_owned(), 7, 9)));
        assert_eq!(stack_location("E\n    at eval (eval at g (eval at f (http://a/s.js:1:2), <anonymous>:3:4), <anonymous>:1:7)"), Some((true, "http://a/s.js".to_owned(), 1, 7)));
        assert_eq!(stack_location("E\n    at eval (eval at http://a/s.js:1:5, <anonymous>:2:3)"), Some((true, "http://a/s.js".to_owned(), 2, 3)));
        assert_eq!(stack_location("E\n    at inline://3:2:1"), Some((true, "inline://3".to_owned(), 2, 1)));
        assert_eq!(stack_location("E\n    at inline://3@12~1:2:1"), Some((true, "inline://3@12~1".to_owned(), 2, 1)));
        assert_eq!((super::document_line("inline://3@12~1", 2), super::document_line("inline://3", 2), super::document_line("http://a/s.js", 2)), (13, 2, 2));
        assert_eq!(stack_location("no frames"), None);
        // (…a function name of parentheses its own, the location after the last ` (`; a URL of them kept)
        assert_eq!(stack_location("E\n    at foo (bar) (http://a/s.js:3:22)"), Some((false, "http://a/s.js".to_owned(), 3, 22)));
        assert_eq!(stack_location("E\n    at a(b (http://a/s.js:6:31)"), Some((false, "http://a/s.js".to_owned(), 6, 31)));
        assert_eq!(stack_location("E\n    at f (http://a/x(1).js:3:4)"), Some((false, "http://a/x(1).js".to_owned(), 3, 4)));
        assert_eq!(stack_location("E\n    at Promise.all (index 0)\n    at http://a/s.js:1:2"), Some((false, "http://a/s.js".to_owned(), 1, 2)));
        assert_eq!(stack_location("E\n    at http://a/s.js:+1:2"), None);
        assert_eq!(stack_location("E\n    at runScript (<eval>:34:99)\n    at http://a/s.js:1:2"), Some((false, "http://a/s.js".to_owned(), 1, 2)));
    }

    fn script(attrs: &[(&str, &str)]) -> NodeData {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = "script".into();
        n.ns = ns!(html);
        n.attributes = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        n
    }

    #[test]
    fn types_a_script_as_prepare_the_script_element_does() {
        assert_eq!(script_type(&script(&[])), CLASSIC);
        assert_eq!(script_type(&script(&[("type", "")])), CLASSIC);
        assert_eq!(script_type(&script(&[("language", "")])), CLASSIC);
        assert_eq!(script_type(&script(&[("type", " Text/JavaScript\\n")])), DATA_BLOCK);
        assert_eq!(script_type(&script(&[("type", " Text/JavaScript\n")])), CLASSIC);
        assert_eq!(script_type(&script(&[("type", "text/jscript")])), CLASSIC);
        assert_eq!(script_type(&script(&[("type", "text/javascript; charset=utf-8")])), DATA_BLOCK);
        assert_eq!(script_type(&script(&[("language", "JavaScript1.5")])), CLASSIC);
        assert_eq!(script_type(&script(&[("language", "vbscript")])), DATA_BLOCK);
        assert_eq!(script_type(&script(&[("type", "MODULE")])), MODULE);
        assert_eq!(script_type(&script(&[("type", " module")])), DATA_BLOCK);
        assert_eq!(script_type(&script(&[("type", "importmap")])), IMPORT_MAP);
        assert_eq!(script_type(&script(&[("type", "importmap ")])), DATA_BLOCK);
        assert_eq!(script_type(&script(&[("type", "speculationrules")])), SPECULATION_RULES);
        assert_eq!(script_type(&script(&[("type", "text/template")])), DATA_BLOCK);
    }

    #[test]
    fn a_script_response_is_refused_as_fetch_says() {
        let ok = |ct: &str, nosniff: &str| !script_response_refused(ct, nosniff);
        assert!(ok("text/javascript", "") && ok("text/plain", "") && ok("", ""));
        assert!(!ok("image/png", "") && !ok("text/csv", "") && !ok("video/mp4; codecs=x", ""));
        assert!(!ok("text/plain", "nosniff") && !ok("", "NoSniff, x") && ok("application/javascript", "nosniff"));
    }
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    fn map(s: &str) -> Option<String> {
        mapping_url(&u(s)).map(|m| String::from_utf16_lossy(&m))
    }

    #[test]
    fn hash_is_djb2_of_the_code_units() {
        assert_eq!(text_hash(&u("")), 5381);
        assert_eq!(format!("{:x}", text_hash(&u("a"))), "2b606");
    }

    #[test]
    fn an_import_call_is_one_a_word_ending_in_import_is_not() {
        assert!(may_import(&u("import('./x.js')")));
        assert!(may_import(&u("x; import\n (y)")));
        assert!(may_import(&u("import/**/('y')")));
        assert!(!may_import(&u("reimport('y')")));
        assert!(!may_import(&u("import x from 'y'")));
        assert!(!may_import(&u("important(1)")));
    }

    #[test]
    fn the_closing_comment_names_the_map() {
        assert_eq!(map("f()\n//# sourceMappingURL=app.js.map\n"), Some("app.js.map".into()));
        assert_eq!(map("//@ sourceMappingURL=a.map"), Some("a.map".into()));
        assert_eq!(map("//#sourceMappingURL=a.map  "), Some("a.map".into()));
        assert_eq!(map("//# sourceMappingURL=a.map\nmore()"), None);
        assert_eq!(map("//# sourceMappingURL=a b"), None);
        assert_eq!(map("//# sourceMappingURL=data:application/json,{}"), None);
        assert_eq!(map("//# sourceMappingURL="), None);
        assert_eq!(map("x//# sourceMappingURL=http://h//#sourceMappingURL=y"), Some("http://h//#sourceMappingURL=y".into()));
    }
}
