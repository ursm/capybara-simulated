// Document's members that set one of its elements (HTML §3.1.3, §3.1.5): where `document.title`'s and `document.body`'s
// setters put what they set. The elements are the bindings' to make and insert, by the DOM's steps.

use crate::dom::{NodeId, RealmArena};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "titlePlace", title_place_op, context_id);
    crate::dom::register(scope, ns, "bodyPlace", body_place_op, context_id);
}

// What a `document.title` write sets the text of.
#[derive(Debug, PartialEq)]
enum TitlePlace {
    // The document's title element.
    Title(NodeId),
    // One made in this parent: an SVG root's first child.
    Svg(NodeId),
    // …an HTML document's head's last.
    Head(NodeId),
}
// (…none for a document element of neither kind, or an HTML one's document with neither a title nor a head)
fn title_place(arena: &RealmArena, doc: NodeId) -> Option<TitlePlace> {
    let root = arena.first_element_child(doc)?;
    let n = arena.get(root)?;
    let svg = n.ns == web_atoms::ns!(svg) && &*n.local_name == "svg";
    if !svg && n.ns != web_atoms::ns!(html) {
        return None;
    }
    if let Some(title) = arena.title_element(doc) {
        return Some(TitlePlace::Title(title));
    }
    if svg {
        return Some(TitlePlace::Svg(root));
    }
    arena.head_element(doc).map(TitlePlace::Head)
}
// __dom.titlePlace(doc) -> `title_place`: [the title element], [null, the parent of the one to make, the child it goes
// before (null for last)], or null for nothing to set.
fn title_place_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(doc) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let arena = &crate::dom::dom(scope).arena;
    let (title, parent, before) = match title_place(arena, doc) {
        None => return,
        Some(TitlePlace::Title(title)) => (Some(title), None, None),
        Some(TitlePlace::Svg(root)) => (None, Some(root), arena.get(root).and_then(|n| n.children.first().copied())),
        Some(TitlePlace::Head(head)) => (None, Some(head), None),
    };
    let values = [title, parent, before].map(|n| crate::dom::node_value(scope, n));
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}

// What a `document.body` write refuses, an HierarchyRequestError: a value that is no HTML `body` or `frameset`, and a
// document with no document element to hold one.
const BODY_REFUSED: u32 = 1;
const BODY_NO_DOCUMENT_ELEMENT: u32 = 2;
// __dom.bodyPlace(doc, value) -> [the parent `value` goes in, the body element it replaces (null: none, it goes last)],
// null where it is the body element already, or `BODY_*`.
fn body_place_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(doc) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let value = crate::node_handle::nid_of(scope, args.get(1));
    let arena = &crate::dom::dom(scope).arena;
    let body = value.filter(|&v| arena.get(v).is_some_and(|n| n.is_html_named("body") || n.is_html_named("frameset")));
    if body.is_none() {
        return rv.set_uint32(BODY_REFUSED);
    }
    let current = arena.body_element(doc);
    if current == body {
        return;
    }
    let Some(parent) = current.map_or_else(|| arena.first_element_child(doc), |c| arena.parent_of(c)) else {
        return rv.set_uint32(BODY_NO_DOCUMENT_ELEMENT);
    };
    let values = [Some(parent), current].map(|n| crate::dom::node_value(scope, n));
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}
