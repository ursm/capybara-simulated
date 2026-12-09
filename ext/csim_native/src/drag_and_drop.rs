// HTML's drag-and-drop processing model (§6.11.5), as the driver's two drags play it: a drag of an element of the page
// onto another (Capybara's `drag_to`) and a drag from outside the page released over an element (`drop`). A mouse the
// driver moves makes no browser drag — only a user's gesture does — so the model is run here, of the points the driver's
// pointer is at: the press on the source; `dragstart` at the source node, whose cancellation leaves the pointer the
// page's (below); the pointer's events canceled as the drag begins (`pointercancel` at the source node and "any other
// follow-up events as required by Pointer Events": pointer.rs `plan_cancel`); and then the model's iterations, one per
// point — the point the pointer enters the target's box at, its centre, and the last, the release — `drag` at the source
// node, `dragenter` at a new current target element with `dragleave` at the one before, `dragover` there, and at the last
// `drop` where there is a drag operation and `dragleave` where there is none, then `dragend` at the source node.
//
// A page that takes the pointer for itself is no drag of the model's: a press whose default action was prevented (jQuery
// UI's draggable cancels it), or a source no ancestor of which is `draggable`, is played as the pointer's moves and its
// release alone, the page doing the rest (SortableJS's fallback, Dragula).
//
// The bindings play the gesture (drag.js `playDrag`) as they play a pointer's and a key's: they ask for it
// (`dragGesture`) and for each step in turn (`dragNext`), answering what the step asks — an element's box, whether the
// event they fired was canceled — and every decision is made here: which mode, which event at which element and point,
// what the drag data store's mode is for it, what the current drag operation comes to, whether there is a drop. Between
// the press, the approach and the release the driver settles the page (`Step::Settle`): a drag takes time, and what a
// page schedules at `dragstart` (SortableJS's ghost class, from a timer) has run before the pointer is over the target.
//
// Where it follows browsers rather than the text: a `dragenter` that is not canceled leaves its element the current
// target element, where HTML moves the target to the body element — Chrome keeps it (measured), and a page that cancels
// `dragover` alone is every drop zone the tutorials write.

use std::collections::VecDeque;

use crate::dom::NodeId;
use crate::pointer::{CANCEL as POINTER_CANCEL, MOVE as POINTER_MOVE, PRESS as POINTER_PRESS, PRESS_PREVENTED, RELEASE as POINTER_RELEASE};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "dragGesture", gesture_op, context_id);
    crate::dom::register(scope, ns, "dragNext", next_op, context_id);
}

type Point = (f64, f64);

// A step of the gesture, as the bindings take it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    // The element scrolled into view; its answer the box the pointer is aimed at (its first client rect, as WebDriver's
    // in-view centre point is of).
    View(NodeId),
    // A gesture of the mouse pointer at the element, at the point, the drop's modifier keys held or not.
    Pointer(u32, NodeId, Point, bool),
    // "Fire a DND event".
    Fire(Fire),
    // The page settled by the driver before the next step.
    Settle,
    // The drag data store no longer the DataTransfer's: the drag is over.
    Release,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fire {
    ty: &'static str,
    target: NodeId,
    related: Option<NodeId>,
    at: Point,
    held: bool,
}

// Where the gesture is: what its next steps are planned from once those planned are taken.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    // The source's box asked for.
    Aim,
    // The press played: its answer decides the mode.
    Pressed,
    // `dragstart` fired.
    Started,
    // The target's box asked for, the page settled since the press.
    Approach,
    // The pointer over the target, the page settled since: the release.
    Over,
    // The last steps handed out.
    Ending,
}

// The driver's drag: its source node (none for a drag from outside the page), the element the driver drops on, the mode
// asked for (`html5:`), the DataTransfer its events carry and that object's drag data store, the drop's modifier keys as
// the bindings gave them, and the model's own state — the current target element, the points, whether the source is a
// link (its dropEffect's default), the steps planned and the one last handed out.
#[derive(Default)]
pub(crate) struct Drag {
    cid: i32,
    source: Option<NodeId>,
    target: Option<NodeId>,
    forced: Option<bool>,
    transfer: Option<v8::Global<v8::Value>>,
    store: Option<v8::Global<v8::Value>>,
    modifiers: Option<v8::Global<v8::Value>>,
    stage: Stage,
    model: bool,
    link: bool,
    current: Option<NodeId>,
    from: Point,
    centre: Point,
    steps: VecDeque<Step>,
    last: Option<Step>,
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
fn dragged_url(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: NodeId) -> Option<(String, bool)> {
    let arena = crate::dom::realm(scope, cid);
    let n = arena.get(source)?;
    let link = n.is_html_named("a");
    let value = n.plain_attr(if link { "href" } else if n.is_html_named("img") { "src" } else { return None })?.to_string();
    let parsed = crate::dom::node_document(scope, source).and_then(|doc| crate::dom::realm(scope, cid).parse_document_url(doc, &value));
    let url = parsed.map_or(value, |u| u.href().to_string());
    (!url.is_empty()).then_some((url, link))
}

impl Drag {
    fn fire(&mut self, ty: &'static str, target: NodeId, related: Option<NodeId>, at: Point, held: bool) {
        self.steps.push_back(Step::Fire(Fire { ty, target, related, at, held }));
    }

    // An iteration of the model with the pointer over the element the driver drops on, at `at`: `drag` at the source
    // node; the current target element that element — `dragenter` at it and `dragleave` at the one before, the new one
    // its related target — where it was another; `dragover` at it.
    fn iterate(&mut self, at: Point) {
        if let Some(source) = self.source {
            self.fire("drag", source, None, at, true);
        }
        let Some(target) = self.target else { return };
        if self.current != Some(target) {
            self.fire("dragenter", target, None, at, true);
            if let Some(previous) = self.current.replace(target) {
                self.fire("dragleave", previous, Some(target), at, true);
            }
        }
        self.fire("dragover", target, None, at, true);
    }

    // The model's last iteration, the user having let go: `drag` at the source node, and then — planned once that is
    // fired, for its cancellation leaves no drag operation — `drop` at the current target element where there is a drag operation, `dragleave` there where there is none;
    // `dragend` at the source node; the store gone; and the pointer, whose events the drag held back, over the element it
    // was let go at — no button of it held, no release of it for the page (Pointer Events: the pointer was canceled).
    fn finish(&mut self, dropped: bool) {
        self.steps.clear();
        if let Some(current) = self.current {
            self.fire(if dropped { "drop" } else { "dragleave" }, current, None, self.centre, true);
        }
        if let Some(source) = self.source {
            self.fire("dragend", source, None, self.centre, true);
        }
        self.steps.push_back(Step::Release);
        if let Some(target) = self.target.filter(|_| self.source.is_some()) {
            self.steps.push_back(Step::Pointer(POINTER_MOVE, target, self.centre, true));
        }
        self.stage = Stage::Ending;
    }
}

// The drag's store, as drag_data_store.rs takes it.
fn store<'s>(scope: &mut v8::PinScope<'s, '_>, drag: &Drag) -> v8::Local<'s, v8::Value> {
    match &drag.store {
        Some(s) => v8::Local::new(scope, s),
        None => v8::undefined(scope).into(),
    }
}

// What the step last handed out answered, taken: the stage's next steps planned where a decision hangs on it.
fn take_answer(scope: &mut v8::PinScope<'_, '_>, drag: &mut Drag, args: &v8::FunctionCallbackArguments<'_>) {
    let Some(last) = drag.last.take() else { return };
    match last {
        Step::View(_) => {
            let mut rect = [0.0; 4];
            for (i, v) in rect.iter_mut().enumerate() {
                *v = args.get(i as i32).number_value(scope).filter(|n| n.is_finite()).unwrap_or(0.0);
            }
            match drag.stage {
                Stage::Aim => {
                    drag.from = centre_of(rect);
                    if let Some(source) = drag.source {
                        drag.steps.push_back(Step::Pointer(POINTER_MOVE | POINTER_PRESS, source, drag.from, false));
                    }
                    drag.stage = Stage::Pressed;
                }
                _ => approach(drag, rect),
            }
        }
        Step::Pointer(..) if drag.stage == Stage::Pressed => {
            let prevented = args.get(0).uint32_value(scope).unwrap_or(0) & PRESS_PREVENTED != 0;
            begin(scope, drag, prevented);
        }
        Step::Fire(f) => {
            let canceled = args.get(0).is_true();
            let s = store(scope, drag);
            crate::drag_data_store::event_fired(scope, s, f.ty, canceled);
            match f.ty {
                // (…a canceled `dragstart` is no drag: the pointer is the page's still, moved and released as one no
                // drag took — Chrome, Firefox)
                "dragstart" if canceled => {
                    drag.model = false;
                    drag.steps.push_back(Step::Release);
                    drag.steps.push_back(Step::Settle);
                    drag.stage = Stage::Started;
                }
                "dragstart" => {
                    drag.steps.push_back(Step::Pointer(POINTER_CANCEL, f.target, drag.from, false));
                    drag.steps.push_back(Step::Settle);
                    drag.stage = Stage::Started;
                }
                // (…a canceled `drag` makes its iteration the last, with no drag operation: HTML)
                "drag" if canceled => {
                    crate::drag_data_store::no_operation(scope, s);
                    drag.finish(false);
                }
                "drag" if drag.stage == Stage::Ending => {
                    let dropped = crate::drag_data_store::has_operation(scope, s);
                    drag.finish(dropped);
                }
                _ => {}
            }
        }
        _ => {}
    }
}

// The mode decided, the press played: the model's where the caller asked for it, or — asked for neither — where the
// press's default action was not prevented and the source has a `draggable` ancestor, which is then the source node;
// its store seeded, `dragstart` fired at it. The pointer's alone otherwise: the page settled, then the moves.
fn begin(scope: &mut v8::PinScope<'_, '_>, drag: &mut Drag, prevented: bool) {
    let Some(pressed) = drag.source else { return };
    let dragged = crate::reflect::draggable_ancestor(crate::dom::realm(scope, drag.cid), pressed);
    drag.model = drag.forced.unwrap_or(!prevented && dragged.is_some());
    if !drag.model {
        drag.steps.push_back(Step::Settle);
        drag.stage = Stage::Started;
        return;
    }
    let source = dragged.unwrap_or(pressed);
    drag.source = Some(source);
    let s = store(scope, drag);
    crate::drag_data_store::begin_drag(scope, s);
    if let Some((url, link)) = dragged_url(scope, drag.cid, source) {
        drag.link = link;
        crate::drag_data_store::seed_url(scope, s, &url);
    }
    drag.fire("dragstart", source, None, drag.from, false);
}

// The pointer brought over the target, its box known: at the point it enters the box, then at its centre — two points,
// so that what reads a direction, or waits for a threshold of movement (jQuery UI's is a pixel), sees the pointer move —
// an iteration of the model at each, or the pointer's own move; then the page settled before the release.
fn approach(drag: &mut Drag, rect: [f64; 4]) {
    let Some(target) = drag.target else { return };
    drag.centre = centre_of(rect);
    drag.stage = Stage::Over;
    // (…a drag from outside the page is over the element as it is let go: one iteration, at its centre)
    if drag.source.is_none() {
        return drag.iterate(drag.centre);
    }
    let entry = entry_point(drag.from, rect);
    for at in [(entry.0.floor(), entry.1.floor()), drag.centre] {
        if drag.model {
            drag.iterate(at);
        } else {
            drag.steps.push_back(Step::Pointer(POINTER_MOVE, target, at, true));
        }
    }
    drag.steps.push_back(Step::Settle);
}

// The stage's next steps, those planned all taken — nothing where it is at its end.
fn plan(scope: &mut v8::PinScope<'_, '_>, drag: &mut Drag) {
    match drag.stage {
        Stage::Started => {
            if let Some(target) = drag.target {
                drag.steps.push_back(Step::View(target));
            }
            drag.stage = Stage::Approach;
        }
        Stage::Over if drag.model => {
            drag.stage = Stage::Ending;
            match drag.source {
                Some(source) => drag.fire("drag", source, None, drag.centre, true),
                None => {
                    let s = store(scope, drag);
                    drag.finish(crate::drag_data_store::has_operation(scope, s));
                }
            }
        }
        Stage::Over => {
            if let Some(target) = drag.target {
                drag.steps.push_back(Step::Pointer(POINTER_RELEASE, target, drag.centre, true));
            }
            drag.stage = Stage::Ending;
        }
        _ => drag.stage = Stage::Idle,
    }
}

// A step as the bindings take it: `[VIEW, element]`; `[POINTER, phases, element, x, y, modifiers | null]`;
// `[FIRE, type, target, relatedTarget, x, y, modifiers | null, buttons, cancelable, dataTransfer]`; `[SETTLE]`;
// `[RELEASE, dataTransfer]`.
const VIEW: u32 = 0;
const POINTER: u32 = 1;
const FIRE: u32 = 2;
const SETTLE: u32 = 3;
const RELEASE: u32 = 4;
fn step_value<'s>(scope: &mut v8::PinScope<'s, '_>, drag: &Drag, step: Step) -> v8::Local<'s, v8::Value> {
    let held = |scope: &mut v8::PinScope<'s, '_>, held: bool| -> v8::Local<'s, v8::Value> {
        match drag.modifiers.as_ref().filter(|_| held) {
            Some(m) => v8::Local::new(scope, m),
            None => v8::null(scope).into(),
        }
    };
    let transfer = |scope: &mut v8::PinScope<'s, '_>| -> v8::Local<'s, v8::Value> {
        match &drag.transfer {
            Some(t) => v8::Local::new(scope, t),
            None => v8::null(scope).into(),
        }
    };
    let kind = |scope: &mut v8::PinScope<'s, '_>, k: u32| -> v8::Local<'s, v8::Value> { v8::Integer::new_from_unsigned(scope, k).into() };
    let items: Vec<v8::Local<v8::Value>> = match step {
        Step::View(el) => vec![kind(scope, VIEW), crate::dom::node_value(scope, Some(el))],
        Step::Pointer(phases, el, at, with) => vec![
            kind(scope, POINTER),
            v8::Integer::new_from_unsigned(scope, phases).into(),
            crate::dom::node_value(scope, Some(el)),
            v8::Number::new(scope, at.0).into(),
            v8::Number::new(scope, at.1).into(),
            held(scope, with),
        ],
        Step::Fire(f) => vec![
            kind(scope, FIRE),
            v8::String::new_from_one_byte(scope, f.ty.as_bytes(), v8::NewStringType::Internalized).unwrap().into(),
            crate::dom::node_value(scope, Some(f.target)),
            crate::dom::node_value(scope, f.related),
            v8::Number::new(scope, f.at.0).into(),
            v8::Number::new(scope, f.at.1).into(),
            held(scope, f.held),
            // (…the button that began the drag still held at `dragstart`, none from then on: Chrome, Firefox)
            v8::Integer::new_from_unsigned(scope, u32::from(f.ty == "dragstart")).into(),
            // (…"If e is not dragleave or dragend, then initialize event's cancelable attribute to true")
            v8::Boolean::new(scope, !matches!(f.ty, "dragleave" | "dragend")).into(),
            transfer(scope),
        ],
        Step::Settle => vec![kind(scope, SETTLE)],
        Step::Release => vec![kind(scope, RELEASE), transfer(scope)],
    };
    v8::Array::new_with_elements(scope, &items).into()
}

// The gesture's next step to the bindings — "fire a DND event"'s store mode and dropEffect set as its event is handed
// out, the store let go of at the drag's end — or, at the gesture's end, true.
fn answer_next(scope: &mut v8::PinScope<'_, '_>, drag: &mut Drag, mut rv: v8::ReturnValue<'_, v8::Value>) {
    // (…none past its realm's end: a listener's navigation)
    if crate::dom::dom(scope).arena.enter_known(drag.cid).is_none() {
        drag.steps.clear();
        drag.stage = Stage::Idle;
    }
    loop {
        let Some(step) = drag.steps.pop_front() else {
            if drag.stage == Stage::Idle {
                break;
            }
            plan(scope, drag);
            continue;
        };
        let s = store(scope, drag);
        match step {
            Step::Fire(f) => crate::drag_data_store::event_firing(scope, s, f.ty, drag.link),
            Step::Release => crate::drag_data_store::end_drag(scope, s),
            _ => {}
        }
        drag.last = Some(step);
        let value = step_value(scope, drag, step);
        return rv.set(value);
    }
    *drag = Drag::default();
    rv.set_bool(true);
}

// (…a gesture is taken out of the isolate's state while a step of it is worked out: its store is read through `scope`)
fn with_drag(scope: &mut v8::PinScope<'_, '_>, f: impl FnOnce(&mut v8::PinScope<'_, '_>, &mut Drag)) {
    let mut drag = std::mem::take(&mut crate::dom::dom(scope).drag);
    f(scope, &mut drag);
    crate::dom::dom(scope).drag = drag;
}

// __dom.dragGesture(source | null, target, html5, dataTransfer, store, modifiers) -> the first step of the driver's
// drag of `source` onto `target` — the model's or the pointer's as `html5` says (true, false; neither: as the press
// decides), `modifiers` what the bindings give a pointer's point for the keys held at the drop — or, with no source, of a
// drag from outside the page released over `target`, `store` holding what is dragged. The DataTransfer is the one every
// event of it carries, `store` its drag data store. False where there is nothing to drag or to drop on.
fn gesture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let element = |scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>| -> Option<NodeId> {
        crate::node_handle::nid_of(scope, v).filter(|&id| crate::dom::dom(scope).arena.is_element(id))
    };
    let outside = args.get(0).is_null_or_undefined();
    let source = element(scope, args.get(0));
    let Some(target) = element(scope, args.get(1)).filter(|_| outside || source.is_some()) else { return rv.set_bool(false) };
    let forced = args.get(2);
    let keep = |scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>| (!v.is_null_or_undefined()).then(|| v8::Global::new(scope, v));
    let mut drag = Drag {
        cid,
        source,
        target: Some(target),
        forced: forced.is_boolean().then(|| forced.is_true()),
        transfer: keep(scope, args.get(3)),
        store: keep(scope, args.get(4)),
        modifiers: keep(scope, args.get(5)),
        ..Drag::default()
    };
    match source {
        Some(source) => {
            drag.steps.push_back(Step::View(source));
            drag.stage = Stage::Aim;
        }
        // (…a drag from outside the page is the model's from the moment it is over the page)
        None => {
            let s = store(scope, &drag);
            crate::drag_data_store::begin_drag(scope, s);
            drag.model = true;
            drag.stage = Stage::Started;
        }
    }
    with_drag(scope, |scope, held| {
        *held = drag;
        answer_next(scope, held, rv);
    });
}

// __dom.dragNext(answer…) -> the gesture's next step, the step last handed out answered: a VIEW's the element's box
// (`x, y, width, height`), a POINTER's what its gesture answered, a FIRE's whether its event was canceled; true at its end.
fn next_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    with_drag(scope, |scope, drag| {
        take_answer(scope, drag, &args);
        answer_next(scope, drag, rv);
    });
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
    fn iterates_the_model_over_one_target() {
        let (source, target) = (NodeId { idx: 1, generation: 0 }, NodeId { idx: 2, generation: 0 });
        let mut drag = Drag { source: Some(source), target: Some(target), model: true, ..Drag::default() };
        drag.iterate((1.0, 2.0));
        drag.iterate((3.0, 4.0));
        let fired: Vec<&str> = drag.steps.iter().map(|s| match s { Step::Fire(f) => f.ty, _ => "" }).collect();
        assert_eq!(fired, ["drag", "dragenter", "dragover", "drag", "dragover"]);
        drag.finish(true);
        let fired: Vec<&str> = drag.steps.iter().map(|s| match s { Step::Fire(f) => f.ty, Step::Release => "release", Step::Pointer(..) => "pointer", _ => "" }).collect();
        assert_eq!(fired, ["drop", "dragend", "release", "pointer"]);
    }
}
