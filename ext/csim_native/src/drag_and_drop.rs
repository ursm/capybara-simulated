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
// What is not here: a drag of a selection (a press in selected text); the drag feedback image; the default action of a
// `drop` into a text control or an editing host (text/plain inserted there, `insertFromDrop`); and a drag across a
// frame's edge — the pointer plays a gesture in ONE realm (`MousePointer::cid`), so a drag begun in a document ends
// in it, and an element of another document is no target of it (the driver's `drag_to` between a page and its frame
// says the element is stale). Each is the pointer's to grow: the steps of a gesture played in the realm of each one's
// target, the DataTransfer made anew in that realm over the one store.

use crate::dom::NodeId;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "dragOutside", outside_op, context_id);
    crate::dom::register(scope, ns, "dragEntryPoint", entry_point_op, context_id);
}

type Point = (f64, f64);

// A drag under way: its source node (none for a drag from outside the page), the current target element, the
// DataTransfer its events carry and that object's drag data store, whether the source is a link (its dropEffect's
// default), whether there is a drag operation — the store's, as the event last fired left it — and the DND event last
// handed out to fire, which says how far its end has come.
pub(crate) struct Drag {
    pub(crate) source: Option<NodeId>,
    pub(crate) current: Option<NodeId>,
    pub(crate) transfer: v8::Global<v8::Value>,
    pub(crate) store: v8::Global<v8::Value>,
    pub(crate) link: bool,
    pub(crate) operation: bool,
    pub(crate) fired: Option<&'static str>,
    // The realm it was begun in and that realm's document then: the drag is over with them (pointer.rs
    // `end_stale_drag`).
    pub(crate) realm: i32,
    pub(crate) document: NodeId,
}

// HTML, of a `dragenter` fired at the immediate user selection that is NOT canceled: "If the immediate user selection
// is a text control … or an editing host or editable element, and the drag data store item list has an item with the
// drag data item type string "text/plain" … Set the current target element to the immediate user selection anyway. If
// the immediate user selection is the body element: Leave the current target element unchanged. Otherwise: Fire a DND
// event named dragenter at the body element, if there is one, or at the Document object, if not. Then, set the current
// target element to the body element, regardless of whether that event was canceled or not."
//
// A NAMED DIVERGENCE, the coordinator's ruling of 2026-12-09 pending the user's: Chrome and Firefox make the element the
// current target element whether or not its `dragenter` was canceled — identical in all four combinations of a canceled
// `dragenter` and a canceled `dragover` (real input, measured 2026-12-09: a page that cancels `dragover` alone gets the
// `drop` at its element in both, where the text above would drop it on the body) — and whatwg/html#11608 reports the
// same of all three engines. `true`: as the browsers; `false`: as the text reads.
pub(crate) const UNCANCELED_DRAGENTER_KEEPS_TARGET: bool = true;
// What a `dragenter` at `entered` that was `canceled` or not leaves to do: the current target element it (`Ok`), or a
// second `dragenter` to fire, at the body element `Err` holds, which is then the current target element.
pub(crate) fn target_after_dragenter(entered: NodeId, canceled: bool, takes_text: bool, body: Option<NodeId>) -> Result<Option<NodeId>, NodeId> {
    if canceled || UNCANCELED_DRAGENTER_KEEPS_TARGET || takes_text {
        return Ok(Some(entered));
    }
    match body {
        // (…"Leave the current target element unchanged")
        Some(body) if body == entered => Ok(None),
        Some(body) => Err(body),
        None => Ok(Some(entered)),
    }
}

// The body element of the document `node` is in: its document element's first `body` or `frameset` child.
pub(crate) fn body_of(arena: &crate::dom::RealmArena, node: NodeId) -> Option<NodeId> {
    let html = arena.get(arena.root_of(node))?.children.iter().copied().find(|&c| arena.get(c).is_some_and(|n| n.is_html_named("html")))?;
    arena.get(html)?.children.iter().copied().find(|&c| arena.get(c).is_some_and(|n| n.is_html_named("body") || n.is_html_named("frameset")))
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

// The URL a drag of the element seeds its store with, as the user agent's own drag of a link or an image does (HTML's
// drag-and-drop initiation: "a list of URLs"): an HTML `a`'s `href`, an HTML `img`'s `src`, parsed relative to its
// document — as written where that is no URL — and whether it is a link's.
pub(crate) fn dragged_url(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: NodeId) -> Option<(String, bool)> {
    let arena = crate::dom::realm(scope, cid);
    // (…an image in a link drags the LINK's URL — Chrome and Firefox both; the source node is the image in Chrome, the
    // link in Firefox, and Chrome's is taken)
    let link_of = std::iter::successors(Some(source), |&n| arena.parent_of(n)).find(|&n| arena.get(n).is_some_and(|a| a.is_html_named("a") && a.plain_attr("href").is_some()));
    let n = arena.get(link_of.unwrap_or(source))?;
    let link = link_of.is_some();
    let value = n.plain_attr(if link { "href" } else if n.is_html_named("img") { "src" } else { return None })?.to_string();
    let parsed = crate::dom::node_document(scope, source).and_then(|doc| crate::dom::realm(scope, cid).parse_document_url(doc, &value));
    let url = parsed.map_or(value, |u| u.href().to_string());
    (!url.is_empty()).then_some((url, link))
}


// __dom.dragOutside(dataTransfer, store): a drag from outside the page begun — what `store` holds dragged, with no source
// node — for the pointer's next move to bring over the page and its release to drop.
fn outside_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    crate::drag_data_store::begin_drag(scope, args.get(1));
    let (transfer, store) = (v8::Global::new(scope, args.get(0)), v8::Global::new(scope, args.get(1)));
    let realm = crate::dom::realm_id(scope, &args);
    let d = crate::dom::dom(scope);
    let Some(document) = d.arena.realm_document(realm) else { return };
    d.mouse.drag = Some(Drag { source: None, current: None, transfer, store, link: false, operation: false, fired: None, realm, document });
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

    #[test]
    fn an_uncanceled_dragenter_keeps_its_element_the_target_as_browsers_do() {
        let (el, body) = (NodeId { idx: 7, generation: 0 }, NodeId { idx: 3, generation: 0 });
        assert_eq!(target_after_dragenter(el, true, false, Some(body)), Ok(Some(el)));
        assert_eq!(target_after_dragenter(el, false, false, Some(body)), if UNCANCELED_DRAGENTER_KEEPS_TARGET { Ok(Some(el)) } else { Err(body) });
        assert_eq!(target_after_dragenter(el, false, true, Some(body)), Ok(Some(el)));
    }
}
