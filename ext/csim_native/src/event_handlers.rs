// HTML's event handler content attributes (§8.1.8.1-2): which attribute of an element is one, the event type its
// handler listens for, and which a body or frameset forwards to its Window — from the tables the IDL's event handler
// attributes make (reflect_keywords.rs). The bindings compile and call the handler.

use crate::dom::{nid_arg, realm_id, NodeId, NodeKind, RealmArena};
use crate::reflect_keywords::{ANIMATION_EVENT_HANDLERS, ELEMENT_EVENT_HANDLERS, FORWARDED_EVENT_HANDLERS, NAMED_HANDLER_EVENT_TYPES};

// The event type the handler `name` listens for: its name past `on`, but for HTML's four legacy WebKit-prefixed handlers
// and SVG Animations' three.
pub(crate) fn event_type(name: &str) -> &str {
    NAMED_HANDLER_EVENT_TYPES.iter().find(|(n, _)| *n == name).map_or_else(|| name.get(2..).unwrap_or(""), |&(_, t)| t)
}

// Whether `name` is a body's or frameset's handler its Window has instead (§8.1.8.2).
fn forwarded(name: &str) -> bool {
    FORWARDED_EVENT_HANDLERS.binary_search(&name).is_ok()
}

// The event handlers no element here has as a content attribute — Encrypted Media Extensions' and Fullscreen's — which are
// Trusted Types sinks all the same.
const OTHER_EVENT_HANDLERS: [&str; 4] = ["onencrypted", "onfullscreenchange", "onfullscreenerror", "onwaitingforkey"];
// Whether `name` is the name of an event handler content attribute of some element.
pub(crate) fn is_handler_name(name: &str) -> bool {
    ELEMENT_EVENT_HANDLERS.binary_search(&name).is_ok() || forwarded(name) || ANIMATION_EVENT_HANDLERS.contains(&name) || OTHER_EVENT_HANDLERS.contains(&name)
}

// The attribute `name` (in no namespace) of the element `id` as an event handler content attribute: none where it is
// none of that element's — an element outside HTML, SVG and MathML has none — else whether the handler is its Window's,
// a body's or frameset's forwarded one.
pub(crate) fn inline_handler(arena: &RealmArena, id: NodeId, name: &str) -> Option<bool> {
    let n = arena.get(id).filter(|n| n.kind == NodeKind::Element)?;
    if n.is_html_named("body") || n.is_html_named("frameset") {
        if forwarded(name) {
            return Some(true);
        }
    } else if !(n.is_html() || n.ns == web_atoms::ns!(svg) || n.ns == web_atoms::ns!(mathml)) {
        return None;
    }
    let own = ANIMATION_EVENT_HANDLERS.contains(&name) && crate::smil::is_animation_element(n);
    (own || ELEMENT_EVENT_HANDLERS.binary_search(&name).is_ok()).then_some(false)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "inlineHandler", inline_handler_op);
    crate::dom::register(scope, ns, "handlerForwarded", handler_forwarded_op);
}

// __dom.inlineHandler(nid, name, value, inert) -> [eventType, forwarded, line] for the element's event handler content
// attribute `name` (`inline_handler`) set to `value` (null: removed), or null where it is none — or where its node document's
// Content Security Policy blocks that value, the handler left as it was (HTML's attribute change steps, step 4), its violation
// reported. `line` is where its text begins (those steps' "script location that triggered" them): a parsed attribute's line of
// its document, else the one the running script is at where that is the document's own, 1 else — where Firefox counts from the
// attribute's first line whatever set it, and Chrome from where the parser stands.
fn inline_handler_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_null() };
    let name = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let lines = &mut crate::dom::realm(scope, cid).handler_lines;
    let parsed = lines.get_mut(&id).and_then(|lines| Some(lines.swap_remove(lines.iter().position(|l| l.0 == name)?).1));
    if lines.get(&id).is_some_and(|lines| lines.is_empty()) {
        lines.remove(&id);
    }
    let Some(forwarded) = inline_handler(crate::dom::realm(scope, cid), id, &name) else { return rv.set_null() };
    let node_realm = crate::dom::dom(scope).arena.get(id).map(|n| n.realm);
    if args.get(2).is_string() && crate::dom::dom(scope).csp_seen && node_realm.is_some_and(|r| !crate::dom::realm(scope, r).csp.is_empty()) {
        let value = args.get(2).to_rust_string_lossy(scope);
        let document = crate::dom::node_document(scope, id).filter(|_| !args.get(3).is_true());
        let arena = crate::dom::realm(scope, cid);
        let live = document.is_some_and(|doc| arena.document_states.has_browsing_context(doc));
        let blocked = arena.csp_handler_blocked(id, &value, live);
        crate::csp::flush_of(scope, id);
        if blocked {
            return rv.set_null();
        }
    }
    let ty = v8::String::new(scope, event_type(&name)).unwrap().into();
    let forwarded = v8::Boolean::new(scope, forwarded).into();
    let line = parsed.or_else(|| {
        let (document, url, line, _) = args.get(2).is_string().then(|| crate::script::running_place(scope))??;
        document.then(|| crate::script::document_line(&url, line))
    });
    let line = v8::Integer::new_from_unsigned(scope, line.unwrap_or(1)).into();
    rv.set(v8::Array::new_with_elements(scope, &[ty, forwarded, line]).into());
}

// __dom.handlerForwarded(nid, name) -> whether the element's event handler IDL attribute `name` is its Window's: a body's
// or frameset's forwarded one (§8.1.8.2).
fn handler_forwarded_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let name = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.get(id).is_some_and(|n| n.is_html_named("body") || n.is_html_named("frameset")) && forwarded(&name));
}

#[cfg(test)]
mod tests {
    use crate::reflect_keywords::{ELEMENT_EVENT_HANDLERS, FORWARDED_EVENT_HANDLERS};

    // The generated tables are searched by halves: they must stay sorted.
    #[test]
    fn the_handler_tables_are_sorted() {
        assert!(ELEMENT_EVENT_HANDLERS.is_sorted());
        assert!(FORWARDED_EVENT_HANDLERS.is_sorted());
        assert_eq!(super::event_type("onwebkitanimationend"), "webkitAnimationEnd");
        assert_eq!(super::event_type("onrepeat"), "repeatEvent");
        assert_eq!(super::event_type("onclick"), "click");
    }
}
