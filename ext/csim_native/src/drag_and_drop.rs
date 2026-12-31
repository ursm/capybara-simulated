// HTML's drag-and-drop processing model (§6.11.5), run where a drag is made: by the mouse pointer (pointer.rs
// `MousePointer`, which holds the `Drag` here and plans its events among the pointer's own). A press of the primary
// button on a node with a draggable ancestor — an element whose `draggable` is true, an image and a link by default —
// whose default action was not prevented, and then a move, begins it: `dragstart` at the source node, whose cancellation
// leaves the pointer the page's; the pointer's events canceled (`pointercancel` at the source node and "any other
// follow-up events as required by Pointer Events": `plan_cancel`); and from then on every move of the pointer is an
// iteration of the model — `drag` at the source node, `dragenter` at the element the pointer is over where that is not
// the current target element, `dragleave` at the one before, `dragover` at the current one — and its release the drag's
// end: `drop` where there is a drag operation, `dragleave` where there is none, then `dragend` at the source node.
// Whatever moves the pointer drags so: the driver's `drag_to`, which is a press, moves and a release with the page
// settled between them, and a script's pointer actions alike. A drag from outside the page (the driver's `drop` of
// files and strings) is the same model with no source node: no `dragstart`, no `drag`, no `dragend`.
//
// A drag of a selection — a press on what is selected, and a move — is one too, its source node the text pressed or the
// control; and the default action of a `drop` in a text control or an editing host is to insert the drag's text or markup
// there, what was dragged of a selection the user can edit deleted first (`drop_place`; dom-nodes.js `insertDropped`):
// `deleteByDrag`, `insertFromDrop`. Where the drag goes into a frame's document or out of one, each DND event is fired in
// the realm of its target, with a DataTransfer of that realm over the one store (drag.js).
//
// What is not here: the drag feedback image; files dropped on a file input.

use crate::dom::{NodeId, RealmArena};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "dragOutside", outside_op);
    crate::dom::register(scope, ns, "dragEntryPoint", entry_point_op);
}

type Point = (f64, f64);

// A drag under way: its source node (none for a drag from outside the page), the selection dragged where it is one's, the
// current target element, the DataTransfer its events carry and that object's drag data store, whether there is a drag
// operation — the store's, as the event last fired left it — and the DND event last handed out to fire, which says how far its
// end has come.
pub(crate) struct Drag {
    pub(crate) source: Option<NodeId>,
    pub(crate) selection: Option<DraggedSelection>,
    // The editor its drop deletes the selection from, where it does.
    pub(crate) moved: Option<NodeId>,
    pub(crate) current: Option<NodeId>,
    pub(crate) transfer: v8::Global<v8::Value>,
    pub(crate) store: v8::Global<v8::Value>,
    pub(crate) operation: bool,
    pub(crate) fired: Option<&'static str>,
    // The realm it was begun in and that realm's document then: the drag is over with them (pointer.rs
    // `end_stale_drag`).
    pub(crate) realm: i32,
    pub(crate) document: NodeId,
}
// A selection dragged: the text control or the editing host it is all in, none where the user can't edit it, and its start
// and its end, offsets in the control's value; or an image of an editing host's, dragged as if it were selected (Chrome,
// Firefox).
#[derive(Clone, Copy)]
pub(crate) struct DraggedSelection {
    pub(crate) editor: Option<NodeId>,
    pub(crate) range: [(NodeId, u32); 2],
    pub(crate) image: bool,
}
// Where a drop inserts what is dragged: the text control or the editing host, the place in it (an offset in the control's
// value), and the editor what was dragged is deleted from first, none where it is copied — with the image it is, where it is
// one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DropPlace {
    pub(crate) editor: NodeId,
    pub(crate) node: NodeId,
    pub(crate) offset: u32,
    pub(crate) from: Option<NodeId>,
    pub(crate) image: Option<NodeId>,
}
// The drag of the image `source`, one of an editing host's.
pub(crate) fn image_dragged(arena: &RealmArena, source: NodeId) -> Option<DraggedSelection> {
    let parent = arena.get(source).filter(|n| n.is_html_named("img")).and_then(|n| n.parent)?;
    let at = arena.child_index(source) as u32;
    Some(DraggedSelection { editor: Some(arena.editing_root(parent)?), range: [(parent, at), (parent, at + 1)], image: true })
}

// Where a drop on `target` at the point (`x`, `y`) of realm `cid`'s viewport, the drag's data in `store`, inserts it by default: in a text control the user
// can edit, the drag having text (HTML: "a text control … or an editing host or editable element, and the drag data store item
// list contains an item with the drag data item type string "text/plain""), or an editing host, markup being enough
// (Chrome, Firefox) — but none in what is dragged itself (Chrome 159, Firefox 162, 2026-12-29). Moved out of an editor of the
// same document alone (both leave what is dragged into a frame, or out of one).
pub(crate) fn drop_place(scope: &mut v8::PinScope<'_, '_>, store: v8::Local<'_, v8::Value>, target: NodeId, cid: i32, (x, y): Point) -> Option<DropPlace> {
    let has = |scope: &mut v8::PinScope<'_, '_>, format: &str| !crate::drag_data_store::held_text(scope, store, format).is_empty();
    let arena = &crate::dom::dom(scope).arena;
    let control = crate::pointer::is_text_control(arena, target);
    let editor = if control {
        Some(target).filter(|&c| arena.get(c).is_some_and(|n| !n.is_read_only()) && !arena.is_actually_disabled(c))?
    } else {
        arena.editing_root(target)?
    };
    let rich = !control && !arena.get(editor).is_some_and(crate::editing_commands::plaintext_only);
    if !has(scope, "text/plain") && !(rich && has(scope, "text/html")) {
        return None;
    }
    crate::walk_ops::lay_out_around(scope, cid, target).ok()?;
    let (node, offset) = crate::text_geometry::caret_in(scope, cid, x, y, target);
    // (…at 0 in a control that shows no value: pointer.rs `place_in_control`)
    let (node, offset) = if control && node != target { (target, 0) } else { (node, offset) };
    let d = crate::dom::dom(scope);
    let arena = &d.arena;
    if !control && arena.editing_root(node) != Some(editor) {
        return None;
    }
    let drag = d.mouse.drag.as_ref()?;
    let selection = drag.selection.filter(|_| arena.get(drag.document).map(|n| n.realm) == arena.get(target).map(|n| n.realm));
    if selection.is_some_and(|s| !s.image && inside(arena, s.range, (node, offset))) {
        return None;
    }
    let from = selection.and_then(|s| s.editor).filter(|&e| arena.is_connected(e));
    let image = drag.source.filter(|&s| selection.is_some_and(|s| s.image) && arena.is_connected(s));
    Some(DropPlace { editor, node, offset, from, image })
}
// Whether the point `at` is in the range, its ends included.
pub(crate) fn inside(arena: &RealmArena, [start, end]: [(NodeId, u32); 2], at: (NodeId, u32)) -> bool {
    use std::cmp::Ordering::{Greater, Less};
    if start.0 == at.0 && end.0 == at.0 {
        return (start.1..=end.1).contains(&at.1);
    }
    let order = [start, end].map(|edge| crate::ranges::compare_points(arena, at, edge));
    matches!(order, [Some(from), Some(to)] if from != Less && to != Greater)
}

// The centre of a box, as a pointer is aimed at it: whole pixels.
fn centre_of([x, y, w, h]: [f64; 4]) -> Point {
    ((x + w / 2.0).floor(), (y + h / 2.0).floor())
}

// Where a straight line from `pt` to the centre of the box crosses its border — the point a pointer coming from `pt`
// enters the box at; `pt` itself where there is no line (the box's centre is `pt`).
fn entry_point(pt: Point, rect: [f64; 4]) -> Point {
    let c = centre_of(rect);
    let (left, right, top, bottom) = (rect[0], rect[0] + rect[2], rect[1], rect[1] + rect[3]);
    let slope = (c.1 - pt.1) / (c.0 - pt.0);
    if pt.0 <= c.0 {
        let y = slope * (left - pt.0) + pt.1;
        if top <= y && y <= bottom {
            return (left, y);
        }
    }
    if pt.0 >= c.0 {
        let y = slope * (right - pt.0) + pt.1;
        if top <= y && y <= bottom {
            return (right, y);
        }
    }
    if pt.1 <= c.1 {
        let x = (top - pt.1) / slope + pt.0;
        if left <= x && x <= right {
            return (x, top);
        }
    }
    if pt.1 >= c.1 {
        let x = (bottom - pt.1) / slope + pt.0;
        if left <= x && x <= right {
            return (x, bottom);
        }
    }
    pt
}

// The link or the image a drag of `source` is of, whose URL and markup it carries: an HTML `a` with an `href` it is in —
// an image in a link drags the LINK's URL, Chrome and Firefox both; the source node is the image in Chrome, the link in
// Firefox, and Chrome's is taken — else an HTML `img`.
pub(crate) fn dragged_element(arena: &RealmArena, source: NodeId) -> Option<NodeId> {
    let link = std::iter::successors(Some(source), |&n| arena.parent_of(n)).find(|&n| arena.get(n).is_some_and(|a| a.is_html_named("a") && a.plain_attr("href").is_some()));
    link.or_else(|| Some(source).filter(|&n| arena.get(n).is_some_and(|n| n.is_html_named("img"))))
}
// The URL a drag of the element seeds its store with, as the user agent's own drag of a link or an image does (HTML's
// drag-and-drop initiation: "a list of URLs"): an HTML `a`'s `href`, an HTML `img`'s `src`, parsed relative to its
// document — as written where that is no URL.
pub(crate) fn dragged_url(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: NodeId) -> Option<String> {
    let arena = crate::dom::realm(scope, cid);
    let n = arena.get(dragged_element(arena, source)?)?;
    let value = n.plain_attr(if n.is_html_named("a") { "href" } else { "src" })?.to_string();
    let parsed = crate::dom::node_document(scope, source).and_then(|doc| crate::dom::realm(scope, cid).parse_document_url(doc, &value));
    let url = parsed.map_or(value, |u| u.href().to_string());
    (!url.is_empty()).then_some(url)
}

// __dom.dragOutside(dataTransfer, store): a drag from outside the page begun — what `store` holds dragged, with no source
// node — for the pointer's next move to bring over the page and its release to drop.
fn outside_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    crate::drag_data_store::begin_drag(scope, args.get(1));
    let (transfer, store) = (v8::Global::new(scope, args.get(0)), v8::Global::new(scope, args.get(1)));
    let realm = crate::dom::realm_id(scope);
    let d = crate::dom::dom(scope);
    let Some(document) = d.arena.realm_document(realm) else { return };
    d.mouse.drag = Some(Drag { source: None, selection: None, moved: None, current: None, transfer, store, operation: false, fired: None, realm, document });
}

// __dom.dragEntryPoint(fromX, fromY, x, y, width, height) -> [x, y, centreX, centreY]: where a pointer coming from the
// point enters the box (`entry_point`), and the box's centre, in whole pixels — the two points a drag is brought over
// its target by, so that what reads a direction, or waits for a threshold of movement, sees the pointer move.
fn entry_point_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut n = [0.0; 6];
    for (i, v) in n.iter_mut().enumerate() {
        *v = args.get(i as i32).number_value(scope).filter(|n| n.is_finite()).unwrap_or(0.0);
    }
    let rect = [n[2], n[3], n[4], n[5]];
    let (entry, centre) = (entry_point((n[0], n[1]), rect), centre_of(rect));
    let out = [entry.0.floor(), entry.1.floor(), centre.0, centre.1].map(|v| v8::Number::new(scope, v).into());
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enters_a_box_where_the_line_to_its_centre_crosses_its_border() {
        let rect = [100.0, 100.0, 50.0, 20.0];
        assert_eq!(centre_of(rect), (125.0, 110.0));
        assert_eq!(entry_point((0.0, 110.0), rect), (100.0, 110.0));
        assert_eq!(entry_point((300.0, 110.0), rect), (150.0, 110.0));
        assert_eq!(entry_point((125.0, 0.0), rect), (125.0, 100.0));
        assert_eq!(entry_point((125.0, 500.0), rect), (125.0, 120.0));
        assert_eq!(entry_point((125.0, 110.0), rect), (125.0, 110.0));
    }
}
