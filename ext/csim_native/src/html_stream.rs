// A streamed fragment parse (HTML "stream HTML"): the HTML fragment parser of `streamHTML()` and the like, kept among the live
// parses (html_parse.rs `Parses`) from the call on and fed by the chunks its WritableStream is written (html-streams.js).
// It builds as a page's own insertions do, straight into its target: its root `<html>` is redirected there
// (insertion_location.rs). It is no document's active parser — a script it runs writes to the page's — and has no end but the
// one the stream's close gives its input.

use crate::dom::{nid_arg, realm_id, register, NodeId};
use crate::html_parse::{fragment_tokenizer, parser_op, sanitizer_of, start_stream};

// What is a streamed fragment's alone of a parse.
pub(crate) struct Streamed {
    // Its parser sanitizer configuration,
    pub(crate) sanitizer: Option<std::rc::Rc<crate::sanitizer::Held>>,
    // …the child of its target it inserts before, if any,
    pub(crate) before: Option<NodeId>,
    // …and whether its scripts run, at their end tags, as its target's document's.
    pub(crate) run_scripts: bool,
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "htmlStream", html_stream);
    register(scope, ns, "htmlStreamAborted", html_stream_aborted);
}

// __dom.htmlStream(targetNid, beforeNid, contextNid, document, sanitizer, runScripts) -> the number of a parse begun (HTML
// "initialize an HTML fragment parser") of what goes into the target before a child of it, or last, in the context of the
// element `contextNid`, of `document` — 0 for one that panicked.
fn html_stream(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(0);
    parser_op(scope, None, &mut rv, &[0], |scope, rv| {
        let [target, before, context]: [Option<NodeId>; 3] = [0, 1, 2].map(|k| nid_arg(scope, &args, k));
        let Some(target) = target else { return };
        let cid = realm_id(scope);
        let Some(doc) = crate::node_handle::nid_of(scope, args.get(3)) else { return };
        let document = v8::Local::<v8::Object>::try_from(args.get(3)).ok().map(|d| v8::Local::new(scope, d));
        let tokenizer = fragment_tokenizer(crate::dom::realm(scope, cid), context, Some(doc), true);
        let streamed = Streamed { sanitizer: sanitizer_of(scope, args.get(4)), before, run_scripts: args.get(5).is_true() };
        let to = crate::insertion_location::Location { parent: target, before };
        if let Some(id) = start_stream(scope, cid, (doc, document), tokenizer, to, streamed) {
            rv.set_uint32(id);
        }
    });
}

// __dom.htmlStreamAborted(id) -> the pending parsing-blocking script of the parse, for the bindings to let go of (0 for none):
// the parser aborted (`abort_stream`), which blocks rendering on that script no more.
fn html_stream_aborted(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let prepared = crate::html_parse::abort_stream(scope, id);
    let cid = realm_id(scope);
    crate::script_lists::unblock_rendering_on(crate::dom::realm(scope, cid), cid, prepared);
    rv.set_uint32(prepared);
}
