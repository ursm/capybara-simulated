// Live ranges (DOM §5.5): a Range's boundary points, kept here, and the steps the DOM's mutations run on them — insert,
// remove, replace data, split (§4.2.3, §4.2.4, §4.10, §4.11) — over every live range of the isolate, wherever its tree.
//
// A Range's object is a wrapper of a handle on V8's C++ heap (`__dom.RangeBase`, as a node's is: node_handle.rs), which
// traces the boundary containers' objects — what `startContainer` / `endContainer` hand out, and what keeps them alive
// while the range is — so a range is collected with whatever it is in a cycle with. The arena's ids say where each
// boundary is; a step that moves a boundary to another node is handed that node's object (the removed node's parent, a
// split's new node), so the handle's reference follows. A collected range's entry is freed at the next op on ranges.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use v8::cppgc::{GarbageCollected, Visitor, WeakPersistent};

use crate::dom::{nid_arg, realm_id, NodeId, NodeKind, RealmArena};

// The wrapper tag `Object::wrap` / `unwrap` file the handle under (a node's is 1).
const TAG: u16 = 2;

// What marks an object as a range's (its internal field 0).
static BRAND: u8 = 0;

const START: usize = 0;
const END: usize = 1;
const BOTH: usize = 2;

pub(crate) struct RangeHandle {
    // The range's entry (`Ranges::entries`), or none until a boundary is set; and the queue of the isolate's ranges.
    id: Cell<Option<u32>>,
    dead: RefCell<Weak<Dead>>,
    // The boundary containers' objects, start and end. Written on the main thread only.
    containers: [UnsafeCell<v8::TracedReference<v8::Object>>; 2],
    // The document it is the selection's range of.
    selected_in: Cell<Option<NodeId>>,
}

unsafe impl GarbageCollected for RangeHandle {
    fn trace(&self, visitor: &mut Visitor) {
        for c in &self.containers {
            // SAFETY: the collector reads the reference as TracedReference's barriers allow; nothing here hands one out.
            visitor.trace(unsafe { &*c.get() });
        }
    }
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"RangeHandle"
    }
}

impl Drop for RangeHandle {
    fn drop(&mut self) {
        if let (Some(id), Some(dead)) = (self.id.get(), self.dead.get_mut().upgrade()) {
            dead.ids.lock().unwrap_or_else(|e| e.into_inner()).push(id);
            dead.pending.store(true, Ordering::Release);
        }
    }
}

// The entries of the ranges V8 collected, to be freed.
#[derive(Default)]
pub(crate) struct Dead {
    pending: AtomicBool,
    ids: Mutex<Vec<u32>>,
}

#[derive(Clone, Copy)]
struct Boundary {
    node: NodeId,
    offset: u32,
}

struct Entry {
    handle: WeakPersistent<RangeHandle>,
    points: [Boundary; 2],
    // Where each point is in its node's list (`Ranges::by_node`), so it leaves it in one step.
    listed: [u32; 2],
}

// Every live range of the isolate — and its points by the node each is in, so a step touches the ranges at the nodes
// it changes, not every range there is (a range a script dropped stays an entry until a major collection takes it).
#[derive(Default)]
pub(crate) struct Ranges {
    entries: Vec<Option<Entry>>,
    free: Vec<u32>,
    by_node: rustc_hash::FxHashMap<NodeId, Vec<(u32, u8)>>,
    dead: Arc<Dead>,
    template: Option<v8::Global<v8::FunctionTemplate>>,
}

impl Ranges {
    // Free the entries of collected ranges. One atomic load when there are none.
    fn sweep(&mut self) {
        if !self.dead.pending.swap(false, Ordering::Acquire) {
            return;
        }
        let ids = std::mem::take(&mut *self.dead.ids.lock().unwrap_or_else(|e| e.into_inner()));
        for id in ids {
            let Some(points) = self.entries.get(id as usize).and_then(|e| e.as_ref()).map(|e| e.points) else { continue };
            for (w, p) in points.iter().enumerate() {
                self.unindex(p.node, id, w);
            }
            self.entries[id as usize] = None;
            self.free.push(id);
        }
    }
    // A new range's entry, both points at `point`.
    fn add(&mut self, handle: WeakPersistent<RangeHandle>, point: Boundary) -> u32 {
        let entry = Some(Entry { handle, points: [point; 2], listed: [0; 2] });
        let id = match self.free.pop() {
            Some(id) => {
                self.entries[id as usize] = entry;
                id
            }
            None => {
                self.entries.push(entry);
                self.entries.len() as u32 - 1
            }
        };
        self.list(point.node, id, START);
        self.list(point.node, id, END);
        id
    }
    // Point `w` of range `id` into `node`'s list…
    fn list(&mut self, node: NodeId, id: u32, w: usize) {
        let list = self.by_node.entry(node).or_default();
        let at = list.len() as u32;
        list.push((id, w as u8));
        if let Some(e) = self.entries[id as usize].as_mut() {
            e.listed[w] = at;
        }
    }
    // …and out of it, the last of the list moved into its place.
    fn unindex(&mut self, node: NodeId, id: u32, w: usize) {
        let Some(at) = self.entries.get(id as usize).and_then(|e| e.as_ref()).map(|e| e.listed[w] as usize) else { return };
        let Some(list) = self.by_node.get_mut(&node) else { return };
        if list.get(at) != Some(&(id, w as u8)) {
            debug_assert!(false, "range {id} point {w} is not where its entry lists it");
            return;
        }
        list.swap_remove(at);
        if let Some(&(moved, mw)) = list.get(at) {
            if let Some(e) = self.entries[moved as usize].as_mut() {
                e.listed[mw as usize] = at as u32;
            }
        }
        if list.is_empty() {
            self.by_node.remove(&node);
        }
    }
    // Point `w` of range `id` is `point` now.
    fn place(&mut self, id: u32, w: usize, point: Boundary) {
        let Some(e) = self.entries.get_mut(id as usize).and_then(|e| e.as_mut()) else { return };
        let old = std::mem::replace(&mut e.points[w], point).node;
        if old != point.node {
            self.unindex(old, id, w);
            self.list(point.node, id, w);
        }
    }
    fn point(&self, id: u32, w: usize) -> Boundary {
        self.entries[id as usize].as_ref().expect("an indexed range's entry").points[w]
    }
    // The points in `node`.
    fn at(&self, node: NodeId) -> Vec<(u32, usize)> {
        self.by_node.get(&node).map_or(Vec::new(), |l| l.iter().map(|&(e, w)| (e, w as usize)).collect())
    }
    // The handle of range `id`, apart from the store's borrow — read before anything allocates on V8's heap.
    fn handle(&self, id: u32) -> Option<*const RangeHandle> {
        self.entries.get(id as usize)?.as_ref()?.handle.get().map(|h| h as *const RangeHandle)
    }
    // Each of `points` moved to `to`, and the handles whose references follow it.
    fn move_to(&mut self, points: &[(u32, usize)], to: Boundary) -> Vec<(*const RangeHandle, usize)> {
        let mut moved = Vec::new();
        for &(id, w) in points {
            self.place(id, w, to);
            if let Some(h) = self.handle(id) {
                moved.push((h, w));
            }
        }
        moved
    }
}

// The isolate's ranges.
fn ranges<'s>(scope: &'s mut v8::PinScope<'_, '_>) -> &'s mut Ranges {
    &mut crate::dom::dom(scope).ranges
}

// The constructor a Range's object is made with (`__dom.RangeBase`): branded, and a wrapper of a fresh handle.
fn construct(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if args.new_target().is_undefined() {
        return;
    }
    let obj = args.this();
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    obj.set_internal_field(0, brand.into());
    let dead = Arc::downgrade(&ranges(scope).dead);
    let handle = RangeHandle {
        id: Cell::new(None),
        dead: RefCell::new(dead),
        containers: [UnsafeCell::new(v8::TracedReference::empty()), UnsafeCell::new(v8::TracedReference::empty())],
        selected_in: Cell::new(None),
    };
    let heap = scope.get_cpp_heap().expect("RangeBase is installed only on an isolate with a C++ heap");
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, handle);
        v8::Object::wrap::<TAG, RangeHandle>(scope, obj, &ptr);
    }
}

// The handle `value` wraps, or None for anything that is no range's object (the brand first: `unwrap` reads garbage from
// an object it never wrapped).
fn handle_of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<v8::cppgc::UnsafePtr<RangeHandle>> {
    let obj = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = obj.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `construct`, which wrapped a RangeHandle under TAG.
    unsafe { v8::Object::unwrap::<TAG, RangeHandle>(scope, obj) }
}

// `__dom.RangeBase`: the constructor of the isolate's template, made once per isolate.
pub(crate) fn base_function<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Function>> {
    scope.get_cpp_heap()?;
    let template = match ranges(scope).template.clone() {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::FunctionTemplate::new(scope, construct);
            t.set_class_name(v8::String::new(scope, "RangeBase")?);
            t.instance_template(scope).set_internal_field_count(1);
            let global = v8::Global::new(scope, t);
            ranges(scope).template = Some(global);
            t
        }
    };
    template.get_function(scope)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    use crate::dom::register;
    register(scope, ns, "rangeSet", range_set);
    register(scope, ns, "rangeContainer", range_container);
    register(scope, ns, "rangeOffset", range_offset);
    register(scope, ns, "rangesLive", ranges_live);
    register(scope, ns, "isRange", is_range);
    register(scope, ns, "rangeSetPoint", range_set_point);
    register(scope, ns, "rangePointError", range_point_error);
    register(scope, ns, "nodeLength", node_length_op);
    register(scope, ns, "rangeComparePoint", range_compare_point);
    register(scope, ns, "rangeCompareBoundaries", range_compare_boundaries);
    register(scope, ns, "rangeCollapsed", range_collapsed);
    register(scope, ns, "rangeCommonAncestor", range_common_ancestor);
    register(scope, ns, "rangeIntersectsNode", range_intersects_node);
    register(scope, ns, "rangeText", range_text);
    register(scope, ns, "rangeRects", range_rects);
    register(scope, ns, "rangeTextPoints", range_text_points);
}

// ── boundary points in tree order (DOM §5.2) ─────────────────────────────────────────────────────────────────────

// "The position of a boundary point relative to another" — None where they are in different trees.
fn compare(arena: &RealmArena, a: Boundary, b: Boundary) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering::*;
    match arena.tree_order(a.node, b.node)? {
        Equal => Some(a.offset.cmp(&b.offset)),
        Greater => compare(arena, b, a).map(std::cmp::Ordering::reverse),
        Less => {
            // (…`a`'s node an ancestor of `b`'s: after where its child towards `b` is before `a`'s offset)
            let cb = arena.chain(b.node);
            match cb.iter().position(|&n| n == a.node) {
                Some(i) => {
                    let child = cb[i + 1];
                    let index = arena.child_index(child) as u32;
                    Some(if index < a.offset { Greater } else { Less })
                }
                None => Some(Less),
            }
        }
    }
}
// …of two points given as (node, offset).
pub(crate) fn compare_points(arena: &RealmArena, (a, ao): (NodeId, u32), (b, bo): (NodeId, u32)) -> Option<std::cmp::Ordering> {
    compare(arena, Boundary { node: a, offset: ao }, Boundary { node: b, offset: bo })
}
fn ordering_value(o: Option<std::cmp::Ordering>) -> Option<i32> {
    o.map(|o| o as i32)
}

// The live entry of the range `value` is the object of, with the arena — or None for no range's.
fn entry_points(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<[Boundary; 2]> {
    let ptr = handle_of(scope, value)?;
    // SAFETY: the handle lives while its object does, which the caller holds.
    let id = unsafe { ptr.as_ref() }.id.get()?;
    ranges(scope).entries.get(id as usize)?.as_ref().map(|e| e.points)
}

// __dom.rangePointError(nid, offset) -> what a boundary point (`nid`, `offset`) may not be (range_contents.rs
// `point_error`): 0 none, `POINT_DOCTYPE` a doctype's, `POINT_PAST_LENGTH` past its node's length.
const POINT_DOCTYPE: u32 = 1;
const POINT_PAST_LENGTH: u32 = 2;
fn range_point_error(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(nid) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let offset = args.get(1).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let code = match crate::range_contents::point_error(crate::dom::realm(scope, cid), nid, offset) {
        None => 0,
        Some(crate::range_contents::PointError::Doctype) => POINT_DOCTYPE,
        Some(crate::range_contents::PointError::PastLength) => POINT_PAST_LENGTH,
    };
    rv.set_uint32(code);
}
// __dom.nodeLength(nid) -> the "length of a node" (DOM §4.2: a doctype 0, character data its data's, any other its
// children's count), the engine's — not a `data` getter a page may replace.
fn node_length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(nid) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let cid = realm_id(scope);
    rv.set_uint32(crate::range_contents::node_length(crate::dom::realm(scope, cid), nid));
}
// __dom.rangeSetPoint(range, which, node, nid, offset) — DOM "set the start or end" (§5.5), the node and offset checked
// already: the range's start (`which` 0) or end (1) is (`node`, `offset`), and the other point with it where it would
// be in another tree, or on the wrong side.
fn range_set_point(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let which = (args.get(1).uint32_value(scope).unwrap_or(0) as usize).min(END);
    let (Some(nid), Some(points)) = (nid_arg(scope, &args, 3), entry_points(scope, args.get(0))) else { return range_set(scope, args, rv) };
    let offset = args.get(4).uint32_value(scope).unwrap_or(0);
    let point = Boundary { node: nid, offset };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let other = points[1 - which];
    let order = compare(arena, point, other);
    let collapse = match (which, order) {
        (_, None) => true,
        (START, Some(o)) => o == std::cmp::Ordering::Greater,
        (_, Some(o)) => o == std::cmp::Ordering::Less,
    };
    set_range(scope, &args, if collapse { BOTH } else { which });
}
// `range_set`, with `which` decided.
fn set_range(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, which: usize) {
    let Some(ptr) = handle_of(scope, args.get(0)) else { return };
    let (Ok(node), Some(nid)) = (v8::Local::<v8::Object>::try_from(args.get(2)), nid_arg(scope, args, 3)) else { return };
    let offset = args.get(4).uint32_value(scope).unwrap_or(0);
    place(scope, &ptr, which, node, Boundary { node: nid, offset });
}
// The point `which` of the range `ptr` is the handle of (2: both) is `point`, `node` the object of its node.
fn place(scope: &mut v8::PinScope<'_, '_>, ptr: &v8::cppgc::UnsafePtr<RangeHandle>, which: usize, node: v8::Local<'_, v8::Object>, point: Boundary) {
    // SAFETY: the handle lives while its object does, which the caller holds.
    let h = unsafe { ptr.as_ref() };
    let r = ranges(scope);
    r.sweep();
    let id = match h.id.get() {
        Some(id) => id,
        None => {
            let id = r.add(WeakPersistent::new(ptr), point);
            h.id.set(Some(id));
            id
        }
    };
    for w in [START, END] {
        if which == w || which == BOTH {
            r.place(id, w, point);
        }
    }
    for w in [START, END] {
        if which == w || which == BOTH {
            set_point(scope, h, w, node);
        }
    }
    if let Some(doc) = h.selected_in.get() {
        let points = ranges(scope).entries.get(id as usize).and_then(|e| e.as_ref()).map(|e| e.points.map(|b| (b.node, b.offset)));
        crate::content_visibility::hold_selection(scope, doc, points);
    }
}
// `range` is what is selected in document `doc` (none: in no document any more).
pub(crate) fn select_in(scope: &mut v8::PinScope<'_, '_>, range: v8::Local<'_, v8::Value>, doc: Option<NodeId>) {
    if let Some(ptr) = handle_of(scope, range) {
        // SAFETY: the handle lives while its object does, which the caller holds.
        unsafe { ptr.as_ref() }.selected_in.set(doc);
    }
}

// The engine's own setting of a range — the Selection's (selection.rs), of a range it was handed new: its start and end
// (`node`'s object, its slot, the offset), the two in one tree and in order, the end none to collapse it at the start.
// False for no range's object.
pub(crate) fn set_points(
    scope: &mut v8::PinScope<'_, '_>,
    range: v8::Local<'_, v8::Value>,
    start: (v8::Local<'_, v8::Object>, NodeId, u32),
    end: Option<(v8::Local<'_, v8::Object>, NodeId, u32)>
) -> bool {
    let Some(ptr) = handle_of(scope, range) else { return false };
    place(scope, &ptr, 2, start.0, Boundary { node: start.1, offset: start.2 });
    if let Some((node, nid, offset)) = end {
        place(scope, &ptr, END, node, Boundary { node: nid, offset });
    }
    true
}
// …its end alone, which the caller keeps after its start in one tree (Range `insertNode`'s, of a collapsed range)…
pub(crate) fn set_end(scope: &mut v8::PinScope<'_, '_>, range: v8::Local<'_, v8::Value>, end: (v8::Local<'_, v8::Object>, NodeId, u32)) {
    if let Some(ptr) = handle_of(scope, range) {
        place(scope, &ptr, END, end.0, Boundary { node: end.1, offset: end.2 });
    }
}
// …and the engine's reading of one: its start and end as (node, offset), None for no range's object…
pub(crate) fn points(scope: &mut v8::PinScope<'_, '_>, range: v8::Local<'_, v8::Value>) -> Option<[(NodeId, u32); 2]> {
    entry_points(scope, range).map(|p| p.map(|b| (b.node, b.offset)))
}
// …and the object of the node its start's (0) or end's (1) is in.
pub(crate) fn container<'s>(scope: &mut v8::PinScope<'s, '_>, range: v8::Local<'_, v8::Value>, which: usize) -> Option<v8::Local<'s, v8::Object>> {
    let ptr = handle_of(scope, range)?;
    // SAFETY: as `range_container`.
    unsafe { (*ptr.as_ref().containers[which.min(END)].get()).get(scope) }
}

// __dom.rangeComparePoint(range, nid, offset) -> where the point is against the range: -1 before its start, 1 after its
// end, 0 in it; null in another tree.
fn range_compare_point(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(points), Some(nid)) = (entry_points(scope, args.get(0)), nid_arg(scope, &args, 1)) else { return };
    let point = Boundary { node: nid, offset: args.get(2).uint32_value(scope).unwrap_or(0) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    use std::cmp::Ordering::*;
    let value = match (compare(arena, point, points[START]), compare(arena, point, points[END])) {
        (Some(Less), _) => Some(-1),
        (Some(_), Some(Greater)) => Some(1),
        (Some(_), Some(_)) => Some(0),
        _ => None,
    };
    match value {
        Some(v) => rv.set_int32(v),
        None => rv.set_null(),
    }
}

// __dom.rangeCompareBoundaries(range, how, other) -> `compareBoundaryPoints`: START_TO_START 0, START_TO_END 1,
// END_TO_END 2, END_TO_START 3 — the range's point against the other's; null in another tree, undefined where the
// other is no Range.
fn range_compare_boundaries(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let how = args.get(1).uint32_value(scope).unwrap_or(0);
    let (Some(this), Some(other)) = (entry_points(scope, args.get(0)), entry_points(scope, args.get(2))) else { return };
    let (a, b) = match how {
        0 => (this[START], other[START]),
        1 => (this[END], other[START]),
        2 => (this[END], other[END]),
        _ => (this[START], other[END]),
    };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    // (…in another tree where the two ranges' roots differ: each range's points share a root)
    match ordering_value(compare(arena, a, b)) {
        Some(v) => rv.set_int32(v),
        None => rv.set_null(),
    }
}

// __dom.rangeIntersectsNode(range, nid) -> DOM `intersectsNode` (§5.5): whether the node is in the range's tree and
// (its parent, its index) is before the range's end and (its parent, its index + 1) after its start — a root (a shadow
// root included) always is.
fn range_intersects_node(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(points), Some(nid)) = (entry_points(scope, args.get(0)), nid_arg(scope, &args, 1)) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if arena.root_of(nid) != arena.root_of(points[START].node) {
        return rv.set_bool(false);
    }
    let Some(parent) = arena.parent_of(nid) else { return rv.set_bool(true) };
    let offset = arena.child_index(nid) as u32;
    use std::cmp::Ordering::*;
    let before_end = compare(arena, Boundary { node: parent, offset }, points[END]) == Some(Less);
    let after_start = compare(arena, Boundary { node: parent, offset: offset + 1 }, points[START]) == Some(Greater);
    rv.set_bool(before_end && after_start);
}

// __dom.rangeCollapsed(range) -> whether its start is its end.
fn range_collapsed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some([s, e]) = entry_points(scope, args.get(0)) else { return rv.set_bool(true) };
    rv.set_bool(s.node == e.node && s.offset == e.offset);
}

// __dom.rangeCommonAncestor(range) -> the nearest inclusive ancestor of both its containers, as `node_value` answers it.
fn range_common_ancestor(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some([s, e]) = entry_points(scope, args.get(0)) else { return };
    let cid = realm_id(scope);
    let found = common_ancestor(crate::dom::realm(scope, cid), s.node, e.node);
    rv.set(crate::dom::node_value(scope, Some(found)));
}
// __dom.rangeTextPoints(range) -> [startNode, startOffset, endNode, endOffset]: the range's points each moved onto the
// Text node beside it where it is between an element's children (`text_point`) — the target range a `beforeinput` of
// an editing action on the selection reports, whose boundaries real browsers give at the deepest text node (a
// `selectAllChildren` selection's `(el, 0)-(el, n)` as `(text, 0)-(text, length)`).
fn range_text_points(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some([s, e]) = entry_points(scope, args.get(0)) else { return };
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let [s, e] = [s, e].map(|p| text_point(arena, p));
    let mut out = Vec::with_capacity(4);
    for p in [s, e] {
        out.push(crate::dom::node_value(scope, Some(p.node)));
        out.push(v8::Integer::new_from_unsigned(scope, p.offset).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
// …and a point so, as a node and an offset: the target range of a deletion's `beforeinput` (editing_delete.rs
// `deletionRange`).
pub(crate) fn text_point_of(arena: &RealmArena, (node, offset): (NodeId, u32)) -> (NodeId, u32) {
    let p = text_point(arena, Boundary { node, offset });
    (p.node, p.offset)
}
// (…a point between an element's children onto the Text node after it, at its start, else the one before it, at its
// end; any other as it is)
fn text_point(arena: &RealmArena, p: Boundary) -> Boundary {
    let is_text = |id: NodeId| arena.get(id).is_some_and(|n| n.node_type() == crate::dom::TEXT_NODE);
    if is_text(p.node) {
        return p;
    }
    let Some(n) = arena.get(p.node) else { return p };
    let at = p.offset as usize;
    if let Some(&after) = n.children.get(at).filter(|&&c| is_text(c)) {
        return Boundary { node: after, offset: 0 };
    }
    let (node, offset) = end_of_text_before(arena, (p.node, p.offset));
    Boundary { node, offset }
}
// …and one right after a Text node at its end alone.
pub(crate) fn end_of_text_before(arena: &RealmArena, (node, offset): (NodeId, u32)) -> (NodeId, u32) {
    let before = (offset as usize).checked_sub(1).and_then(|i| arena.get(node)?.children.get(i).copied());
    match before.filter(|&c| arena.get(c).is_some_and(|n| n.node_type() == crate::dom::TEXT_NODE)) {
        Some(before) => (before, crate::range_contents::node_length(arena, before)),
        None => (node, offset),
    }
}

// The nearest inclusive ancestor of `a` that is an inclusive ancestor of `b` too — `a` where they share no tree.
pub(crate) fn common_ancestor(arena: &RealmArena, a: NodeId, b: NodeId) -> NodeId {
    let (ca, cb) = (arena.chain(a), arena.chain(b));
    let shared = ca.iter().zip(&cb).take_while(|(x, y)| x == y).count();
    if shared == 0 { a } else { ca[shared - 1] }
}

// The node after `id` in tree order — into its children first unless `skip_children` — within `id`'s tree.
fn following(arena: &RealmArena, id: NodeId, skip_children: bool) -> Option<NodeId> {
    if !skip_children {
        if let Some(&c) = arena.get(id).and_then(|n| n.children.first()) {
            return Some(c);
        }
    }
    let mut cur = id;
    loop {
        let parent = arena.parent_of(cur)?;
        let at = arena.child_index(cur);
        if let Some(&next) = arena.get(parent).and_then(|p| p.children.get(at + 1)) {
            return Some(next);
        }
        cur = parent;
    }
}

// __dom.rangeText(range) -> the range's stringifier (DOM §5.5): the start node's data from its offset where it is a Text
// node, the data of every Text node the range contains in tree order, and the end node's up to its offset — or, start
// and end one Text node, its data between them.
fn range_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some([s, e]) = entry_points(scope, args.get(0)) else { return };
    let cid = realm_id(scope);
    let out = text_between(crate::dom::realm(scope, cid), (s.node, s.offset), (e.node, e.offset));
    let value = crate::dom::utf16_value(scope, &out);
    rv.set(value);
}
// …of the range from `start` to `end`.
pub(crate) fn text_between(arena: &RealmArena, start: (NodeId, u32), end: (NodeId, u32)) -> Vec<u16> {
    let (s, e) = (Boundary { node: start.0, offset: start.1 }, Boundary { node: end.0, offset: end.1 });
    let text = |id: NodeId| arena.get(id).filter(|n| n.kind == crate::dom::NodeKind::Text).map(|n| &n.data[..]);
    let slice = |d: &[u16], from: u32, to: u32| d[(from as usize).min(d.len())..(to as usize).min(d.len()).max((from as usize).min(d.len()))].to_vec();
    let mut out: Vec<u16> = Vec::new();
    if let (true, Some(d)) = (s.node == e.node, text(s.node)) {
        out = slice(d, s.offset, e.offset);
    } else {
        if let Some(d) = text(s.node) {
            out.extend(slice(d, s.offset, u32::MAX));
        }
        // (…from the first node after the start point: past a Text start node, or the start container's child at the
        // offset, or what follows the container where the offset is its end)
        let mut cur = match text(s.node) {
            Some(_) => following(arena, s.node, true),
            None => match arena.get(s.node).and_then(|n| n.children.get(s.offset as usize)) {
                Some(&c) => Some(c),
                None => following(arena, s.node, true),
            },
        };
        use std::cmp::Ordering::*;
        while let Some(n) = cur {
            // (…until the end node, whose part follows, or a node that starts at or past the end point)
            if n == e.node || compare(arena, Boundary { node: n, offset: 0 }, e) != Some(Less) {
                break;
            }
            if let Some(d) = text(n) {
                let end = Boundary { node: n, offset: d.len() as u32 };
                if compare(arena, end, e) != Some(Greater) {
                    out.extend_from_slice(d);
                }
            }
            cur = following(arena, n, false);
        }
        if let Some(d) = text(e.node) {
            out.extend(slice(d, 0, e.offset));
        }
    }
    out
}

// What the range from `s` to `e` selects, as CSSOM View's range rects take it — in tree order, each element it contains
// whose parent it does not, and each Text node it contains or partially contains, with the offsets of its part.
pub(crate) enum Selected {
    Element(NodeId),
    Text(NodeId, u32, u32),
}
fn selected(arena: &RealmArena, s: Boundary, e: Boundary) -> Vec<Selected> {
    let text_len = |id: NodeId| arena.get(id).filter(|n| n.kind == crate::dom::NodeKind::Text).map(|n| n.data.len() as u32);
    if let (true, Some(_)) = (s.node == e.node, text_len(s.node)) {
        return vec![Selected::Text(s.node, s.offset, e.offset)];
    }
    let mut out = Vec::new();
    if let Some(len) = text_len(s.node) {
        out.push(Selected::Text(s.node, s.offset, len));
    }
    // (…from the first node after the start point, as `range_text` walks — an element contained taken whole, what is
    // under it only for its text)
    let mut cur = match text_len(s.node) {
        Some(_) => following(arena, s.node, true),
        None => match arena.get(s.node).and_then(|n| n.children.get(s.offset as usize)) {
            Some(&c) => Some(c),
            None => following(arena, s.node, true),
        },
    };
    let mut whole: Option<NodeId> = None;
    use std::cmp::Ordering::Less;
    while let Some(n) = cur {
        // (…into the end node too: its children before the end offset are in it)
        if compare(arena, Boundary { node: n, offset: 0 }, e) != Some(Less) {
            break;
        }
        if n == e.node && text_len(n).is_some() {
            break;
        }
        let len = arena.get(n).map_or(0, |d| if d.kind == crate::dom::NodeKind::Text { d.data.len() } else { d.children.len() }) as u32;
        if compare(arena, Boundary { node: n, offset: len }, e) == Some(Less) {
            match text_len(n) {
                Some(len) => out.push(Selected::Text(n, 0, len)),
                None if arena.is_element(n) && !whole.is_some_and(|w| arena.is_inclusive_ancestor(w, n)) => {
                    out.push(Selected::Element(n));
                    whole = Some(n);
                }
                None => {}
            }
        }
        cur = following(arena, n, false);
    }
    if text_len(e.node).is_some() {
        out.push(Selected::Text(e.node, 0, e.offset));
    }
    out
}

// __dom.rangeRects(range) -> Float64Array [x, y, width, height, …]: the range's client rects (CSSOM View §6.1) — each
// element it selects whose parent it does not, its own client rects; each Text node it selects or partially selects, the
// rects of its part of it (text_geometry.rs `text_rects`) — of the page as it stands;
// with `bounding`, the one rect `getBoundingClientRect` answers of them instead (`bounding_rect`).
fn range_rects(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some([s, e]) = entry_points(scope, args.get(0)) else { return };
    let cid = realm_id(scope);
    // (…a read of each node it selects, in contents nobody sees too: Chrome 159; Firefox 162 of what is where it starts alone)
    let parts = selected(crate::dom::realm(scope, cid), s, e);
    let read: Vec<_> = parts.iter().map(|&(Selected::Element(id) | Selected::Text(id, ..))| id).collect();
    if crate::walk_ops::lay_out_with(scope, cid, crate::content_visibility::Contents::Around(&read)).is_err() {
        return;
    }
    let kept = crate::clip_path::Clips::default();
    for read in read {
        if crate::dom::realm(scope, cid).in_skipped_contents(read, &kept) {
            crate::walk_ops::measured(scope, cid, read);
        }
    }
    let rects = crate::text_geometry::with_text(scope, cid, |arena, g| rects_of(arena, g, &parts)).unwrap_or_default();
    let rects = if args.get(1).boolean_value(scope) { vec![bounding_rect(rects.as_flattened())] } else { rects };
    let flat: Vec<f64> = rects.into_iter().flat_map(crate::geometry::as_read).collect();
    rv.set(crate::dom::f64_array(scope, &flat).into());
}
// …of what a range selects, by the text geometry `g`.
fn rects_of(arena: &RealmArena, g: &crate::text_geometry::TextView, parts: &[Selected]) -> Vec<[f64; 4]> {
    let mut rects = Vec::new();
    for part in parts {
        rects.extend(match part {
            &Selected::Element(el) => crate::geometry::client_rects(arena, el).unwrap_or_default(),
            &Selected::Text(t, from, to) => crate::svg_text::text_rects(arena, t, from, to).unwrap_or_else(|| arena.text_rects(g, t, from, to)),
        });
    }
    rects
}
// …between two points, the first of them not after the second.
pub(crate) fn rects_between(arena: &RealmArena, g: &crate::text_geometry::TextView, (s, so): (NodeId, u32), (e, eo): (NodeId, u32)) -> Vec<[f64; 4]> {
    rects_of(arena, g, &selected_between(arena, (s, so), (e, eo)))
}
// …and what they select.
pub(crate) fn selected_between(arena: &RealmArena, (s, so): (NodeId, u32), (e, eo): (NodeId, u32)) -> Vec<Selected> {
    selected(arena, Boundary { node: s, offset: so }, Boundary { node: e, offset: eo })
}
// The smallest rect around those of `rects` (`[x, y, width, height, …]`) neither zero wide nor zero tall, or where every
// one is, the first — a collapsed range's caret — or, for none, the empty one at the origin (CSSOM View §6.1).
pub(crate) fn bounding_rect(rects: &[f64]) -> [f64; 4] {
    let mut sized = rects.chunks_exact(4).filter(|r| r[2] != 0.0 && r[3] != 0.0).peekable();
    if sized.peek().is_none() {
        return rects.first_chunk::<4>().copied().unwrap_or_default();
    }
    let [mut left, mut top, mut right, mut bottom] = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for r in sized {
        (left, top) = (left.min(r[0]), top.min(r[1]));
        (right, bottom) = (right.max(r[0] + r[2]), bottom.max(r[1] + r[3]));
    }
    [left, top, right - left, bottom - top]
}

// What the contents of the range from `s` to `e` are, as cloning, extracting and deleting them take them (DOM §5.5): its
// common ancestor, the children of that partially contained in it — first and last, as their indexes (None for none) —
// and the run of its children contained in it (from, to). With the start node an inclusive ancestor of the end node there
// is no first partially contained child, and the range collapses to its start; else to after the first one.
struct Contents {
    common: NodeId,
    first_partial: Option<usize>,
    last_partial: Option<usize>,
    contained: std::ops::Range<usize>,
    // Whether a contained child is a doctype — which cloning and extracting refuse.
    doctype: bool,
    // Whether a node partially contained — an inclusive ancestor of one boundary node but not the other — is no Text
    // node, which surrounding refuses.
    partial_non_text: bool,
}

// …as cloning, extracting and deleting a range's contents read it (range_contents.rs): the common ancestor, the first and
// the last partially contained child's index, the contained children's run, and whether a doctype is among them.
pub(crate) fn contents_plan(arena: &RealmArena, sc: NodeId, so: u32, ec: NodeId, eo: u32) -> (NodeId, Option<usize>, Option<usize>, std::ops::Range<usize>, bool) {
    let c = contents(arena, Boundary { node: sc, offset: so }, Boundary { node: ec, offset: eo });
    (c.common, c.first_partial, c.last_partial, c.contained, c.doctype)
}
// …and whether a node partially contained is no Text node, which surroundContents refuses.
pub(crate) fn partial_non_text(arena: &RealmArena, sc: NodeId, so: u32, ec: NodeId, eo: u32) -> bool {
    contents(arena, Boundary { node: sc, offset: so }, Boundary { node: ec, offset: eo }).partial_non_text
}
fn contents(arena: &RealmArena, s: Boundary, e: Boundary) -> Contents {
    let (cs, ce) = chains(arena, s.node, e.node);
    let shared = cs.iter().zip(&ce).take_while(|(x, y)| x == y).count().max(1);
    let common = cs[shared - 1];
    let index = |n: NodeId| arena.child_index(n);
    // (…the child of the common ancestor towards a boundary node, unless that node is an inclusive ancestor of the other)
    let first_partial = cs.get(shared).map(|&c| index(c));
    let last_partial = ce.get(shared).map(|&c| index(c));
    let from = first_partial.map_or(s.offset as usize, |i| i + 1);
    let to = last_partial.unwrap_or(e.offset as usize);
    let kids = arena.get(common).map_or(&[][..], |n| &n.children[..]);
    let contained = from.min(kids.len())..to.min(kids.len()).max(from.min(kids.len()));
    let doctype = kids[contained.clone()].iter().any(|&c| arena.get(c).is_some_and(|n| n.node_type() == crate::dom::DOCUMENT_TYPE_NODE));
    let partial_non_text = cs[shared..].iter().chain(&ce[shared..]).any(|&n| arena.get(n).is_some_and(|n| n.kind != NodeKind::Text));
    Contents { common, first_partial, last_partial, contained, doctype, partial_non_text }
}
// `s`'s and `e`'s inclusive ancestors, each down to it from the other where one is an inclusive ancestor of the other —
// as each partially contained child's contents are, a level at a time — else from their roots. Both walk up a step at a
// time together, so that the walk is as long as the distance between the two, not as the deeper one's depth.
fn chains(arena: &RealmArena, s: NodeId, e: NodeId) -> (Vec<NodeId>, Vec<NodeId>) {
    let (mut cs, mut ce) = (vec![s], vec![e]);
    let reversed = |mut chain: Vec<NodeId>| {
        chain.reverse();
        chain
    };
    loop {
        if cs.last() == Some(&e) {
            return (reversed(cs), vec![e]);
        }
        if ce.last() == Some(&s) {
            return (vec![s], reversed(ce));
        }
        let up_s = cs.last().and_then(|&n| arena.parent_of(n));
        let up_e = ce.last().and_then(|&n| arena.parent_of(n));
        if up_s.is_none() && up_e.is_none() {
            return (reversed(cs), reversed(ce));
        }
        cs.extend(up_s);
        ce.extend(up_e);
    }
}

// __dom.isRange(value) -> whether `value` is a live range's object, any realm's (WebIDL's check for a `Range` argument).
fn is_range(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let yes = handle_of(scope, args.get(0)).is_some();
    rv.set_bool(yes);
}

// __dom.rangesLive() -> how many live ranges the isolate keeps (those V8 collected freed first).
fn ranges_live(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let r = ranges(scope);
    r.sweep();
    let n = r.entries.iter().flatten().count();
    rv.set_uint32(n as u32);
}

// The point `which` of a range (0 its start, 1 its end; 2 both), and the object of the node it is in.
fn set_point(scope: &mut v8::PinScope<'_, '_>, h: &RangeHandle, which: usize, node: v8::Local<'_, v8::Object>) {
    // SAFETY: the main thread, which alone writes the references; the assignment runs TracedReference's barrier.
    unsafe { (*h.containers[which].get()).reset(scope, Some(node)) }
}

// __dom.rangeSet(range, which, node, nid, offset) — the range's start (`which` `START`), end (`END`) or both (`BOTH`) is
// (`node`, `offset`), `nid` the node's slot.
fn range_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let which = args.get(1).uint32_value(scope).unwrap_or(0) as usize;
    set_range(scope, &args, which.min(BOTH));
}

// A TypeError thrown for `this` that is no Range.
fn not_a_range(scope: &mut v8::PinScope<'_, '_>) {
    let message = v8::String::new(scope, "Illegal invocation: the receiver is not a Range.").expect("a short string");
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

// __dom.rangeContainer(range, which) -> its start's (0) or end's (1) container; a TypeError for no range.
fn range_container(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ptr) = handle_of(scope, args.get(0)) else { return not_a_range(scope) };
    let which = (args.get(1).uint32_value(scope).unwrap_or(0) as usize).min(END);
    // SAFETY: the handle lives while its object does, which the caller holds; the main thread writes the reference.
    if let Some(obj) = unsafe { (*ptr.as_ref().containers[which].get()).get(scope) } {
        rv.set(obj.into());
    }
}

// __dom.rangeOffset(range, which) -> its start's (0) or end's (1) offset; a TypeError for no range.
fn range_offset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ptr) = handle_of(scope, args.get(0)) else { return not_a_range(scope) };
    let which = (args.get(1).uint32_value(scope).unwrap_or(0) as usize).min(END);
    // SAFETY: as `range_container`.
    let Some(id) = (unsafe { ptr.as_ref() }).id.get() else { return rv.set_uint32(0) };
    let offset = ranges(scope).entries.get(id as usize).and_then(|e| e.as_ref()).map_or(0, |e| e.points[which].offset);
    rv.set_uint32(offset);
}

// Move the handles' references of `moved` to `node`'s object (`Ranges::move_to`).
fn follow(scope: &mut v8::PinScope<'_, '_>, moved: Vec<(*const RangeHandle, usize)>, node: v8::Local<'_, v8::Object>) {
    for (h, w) in moved {
        // SAFETY: a handle a live entry's weak reference named is alive until the next collection, which nothing between
        // `Ranges::handle` and here allocates to start.
        set_point(scope, unsafe { &*h }, w, node);
    }
}

// The live ranges' insert steps (DOM §4.2.3 "insert"): `count` nodes were inserted into `parent` at `index` — a boundary
// in it past that point shifts by them. Run by the engine's insertion (dom.rs `insert_nodes`).
pub(crate) fn inserted(scope: &mut v8::PinScope<'_, '_>, parent: NodeId, index: u32, count: u32) {
    let r = ranges(scope);
    r.sweep();
    for (id, w) in r.at(parent) {
        let p = r.point(id, w);
        if p.offset > index {
            r.place(id, w, Boundary { offset: p.offset + count, ..p });
        }
    }
}

// The nodes holding a boundary that `node` is an inclusive ancestor of, in its tree — the points `node`'s removal moves.
fn inside(arena: &RealmArena, r: &Ranges, node: NodeId) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    for (&n, list) in &r.by_node {
        if arena.is_inclusive_ancestor(node, n) {
            out.extend(list.iter().map(|&(e, w)| (e, w as usize)));
        }
    }
    out
}

// The parent's object, for the boundaries a removal moves into it — read before any range's handle is.
fn parent_object<'s>(scope: &mut v8::PinScope<'s, '_>, parent: NodeId) -> Option<v8::Local<'s, v8::Object>> {
    v8::Local::<v8::Object>::try_from(crate::dom::node_value(scope, Some(parent))).ok()
}

// …and their removing steps: `node`, at `index` in `parent`, is about to be removed — a boundary inside it collapses to
// (parent, index), and one in the parent past it shifts left. Run by the engine's removal (dom.rs `take_out`).
pub(crate) fn removing(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId, node: NodeId, index: u32) {
    if ranges(scope).by_node.is_empty() {
        return;
    }
    let Some(parent_obj) = parent_object(scope, parent) else { return };
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter(cid);
    let r = &mut d.ranges;
    r.sweep();
    for (id, w) in r.at(parent) {
        let p = r.point(id, w);
        if p.offset > index {
            r.place(id, w, Boundary { offset: p.offset - 1, ..p });
        }
    }
    let points = inside(arena, r, node);
    let moved = r.move_to(&points, Boundary { node: parent, offset: index });
    follow(scope, moved, parent_obj);
}

// …for every child of `parent`, about to be removed one after another, as "replace all" removes them: a boundary inside
// any collapses to (parent, 0), as does one in the parent.
pub(crate) fn removing_all(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId) {
    if ranges(scope).by_node.is_empty() {
        return;
    }
    let Some(parent_obj) = parent_object(scope, parent) else { return };
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter(cid);
    let r = &mut d.ranges;
    r.sweep();
    let points: Vec<_> = inside(arena, r, parent).into_iter().filter(|&(id, w)| r.point(id, w).node != parent).collect();
    for (id, w) in r.at(parent) {
        r.place(id, w, Boundary { node: parent, offset: 0 });
    }
    let moved = r.move_to(&points, Boundary { node: parent, offset: 0 });
    follow(scope, moved, parent_obj);
}

// `normalize()` merges the text node `merged` (at `index` in `parent`) into the text node `node` (object `node_obj`),
// whose data ran `length` units before it (DOM §4.4 normalize): a boundary in the merged node moves into
// `node`, past those units, and one in the parent at the merged node's index to `node`'s `length`.
pub(crate) fn merge(scope: &mut v8::PinScope<'_, '_>, node: NodeId, node_obj: v8::Local<'_, v8::Object>, merged: NodeId, parent: NodeId, index: u32, length: u32) {
    let r = ranges(scope);
    r.sweep();
    let mut moved = Vec::new();
    for (id, w) in r.at(merged) {
        let offset = r.point(id, w).offset + length;
        moved.extend(r.move_to(&[(id, w)], Boundary { node, offset }));
    }
    let at_index: Vec<_> = r.at(parent).into_iter().filter(|&(id, w)| r.point(id, w).offset == index).collect();
    moved.extend(r.move_to(&at_index, Boundary { node, offset: length }));
    follow(scope, moved, node_obj);
}

// DOM "replace data" steps 8-11 (character_data.rs): `count` code units at `offset` of the node's data were replaced by
// `length` units — a boundary inside the replaced span clamps to `offset`, one after it shifts by the difference.
pub(crate) fn replace_data(scope: &mut v8::PinScope<'_, '_>, node: NodeId, offset: u32, count: u32, length: u32) {
    let r = ranges(scope);
    r.sweep();
    for (id, w) in r.at(node) {
        let p = r.point(id, w);
        if p.offset <= offset {
            continue;
        }
        let to = if p.offset <= offset + count { offset } else { p.offset - count + length };
        r.place(id, w, Boundary { offset: to, ..p });
    }
}

// The "split" steps of the live ranges (DOM §4.11 "split a Text node" step 7): `node` was split at `offset`, its tail
// now the node `new_nid` (object `new_obj`) at `slot` in the parent (none for no parent) — a boundary past the split
// point moves into the new node, and one in the parent at its slot shifts right.
pub(crate) fn split(
    scope: &mut v8::PinScope<'_, '_>,
    node: NodeId,
    offset: u32,
    new_nid: NodeId,
    new_obj: v8::Local<'_, v8::Object>,
    parent: Option<NodeId>,
    slot: u32,
) {
    let r = ranges(scope);
    r.sweep();
    if let Some(parent) = parent {
        for (id, w) in r.at(parent) {
            let p = r.point(id, w);
            if p.offset == slot {
                r.place(id, w, Boundary { offset: p.offset + 1, ..p });
            }
        }
    }
    let mut moved = Vec::new();
    for (id, w) in r.at(node) {
        let p = r.point(id, w);
        if p.offset > offset {
            moved.extend(r.move_to(&[(id, w)], Boundary { node: new_nid, offset: p.offset - offset }));
        }
    }
    follow(scope, moved, new_obj);
}

#[cfg(test)]
mod tests {
    use super::bounding_rect;

    #[test]
    fn bounds_the_sized_rects_else_the_first() {
        assert_eq!(bounding_rect(&[]), [0.0; 4]);
        assert_eq!(bounding_rect(&[5.0, 6.0, 0.0, 10.0, 1.0, 1.0, 0.0, 0.0]), [5.0, 6.0, 0.0, 10.0]);
        assert_eq!(bounding_rect(&[5.0, 6.0, 0.0, 10.0, 10.0, 20.0, 30.0, 10.0, 0.0, 40.0, 5.0, 5.0]), [0.0, 20.0, 40.0, 25.0]);
    }
}
