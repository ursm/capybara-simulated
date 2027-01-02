// Focus (HTML §6.6): which elements are FOCUSABLE AREAS, and the order SEQUENTIAL FOCUS NAVIGATION (Tab / Shift-Tab)
// visits them in — the "sequential navigation search algorithm", recursive over focus scopes: the document, a shadow
// root (entered at its host's position) and a slot's assigned nodes (at the slot's). Within a scope the candidates go by
// tabindex, positive values ascending (ties in tree order), then 0 and the elements with none, in tree order; a negative
// tabindex is focusable by click and script but no stop, and a negative host or slot takes its whole scope out of the
// order — it is entered only from inside.

use std::cmp::Ordering;


use std::collections::HashMap;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::content_visibility::Contents;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::geometry::{flat_children, flat_parent};
use crate::reading_flow::{Places, is_boxless, places};
use crate::style::StyleEngine;

// The HTML elements focusable by what they are (an `<input type=hidden>` excepted; a `<summary>` only as its details'
// summary, and an `<option>` while it is shown in its select's picker, below). A `<dialog>` among them — rendered only while
// open — is the UA's to decide (HTML: "if the user agent decided that dialog elements were not generally focusable"), and
// Chrome and Firefox both focus one, by `focus()` and by the dialog focusing steps where it holds nothing else that can take
// focus; Chrome leaves it out of the sequential order (its `tabIndex` -1), as `classify` does.
const FOCUSABLE_TAGS: [&str; 10] = ["input", "textarea", "select", "button", "iframe", "embed", "object", "audio", "video", "dialog"];

// Is `id` a focusable area: an element not actually disabled, with a valid `tabindex` — else focusable by its kind, a
// hyperlink, or editable — in no `inert` subtree, and being rendered or the fallback content of a rendered `<canvas>`,
// which generates no box of its own yet stays focusable. Nothing is rendered in a document that is not fully active —
// one a navigation replaced, or its frame's removal discarded, its realm's script still running (Chrome and Firefox,
// measured: its `focus()` focuses nothing). Rendered as a box that can take focus: not skipped (a closed
// `<details>`'s content) and not `visibility: hidden`, whose boxes "cannot receive focus" (CSS Display 3 §4; Chrome and
// Firefox, measured).
pub(crate) fn focusable(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> bool {
    click_focusable(engine, arena, id, now) || scrollable_region(engine, arena, id, now)
}
// …or the scrollable region of an element, which `focus()` and the keyboard focus but no press does: one its user scrolls,
// with something in it past its edge, by however little — but a text area's or a list box's own, which takes the focus as the
// control or, disabled, not at all (Chrome and Firefox, where HTML §6.6.2 has the scrollable regions "of elements that are being
// rendered and are not inert"; of a disabled button or fieldset Firefox does as HTML says, Chrome not). Asked of a layout: with none that is current it answers no and asks for
// one, on which the question is put again (rendered.rs `with_engine_in`).
fn scrollable_region(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> bool {
    let laid_out = crate::walk_ops::laid_out(arena) && !arena.lacks(Contents::Scrollers(&[id]));
    if arena.get(id).is_none_or(|n| n.is_html_named("textarea") || n.is_html_named("select")) {
        return false;
    }
    if laid_out && !arena.get(id).and_then(|n| crate::geometry::laid(arena, n)).is_some_and(|b| b.clip & crate::layout::CLIP_SCROLLS != 0) {
        return false;
    }
    engine.flush(arena, now);
    let scrolls = crate::scroll_boxes::user_scrolls(arena, id);
    if scrolls == [false; 2] || arena.is_inert(id) || arena.layout_root == Some(id) || !crate::rendered::rendered(engine, arena, id, false, true, None, now) {
        return false;
    }
    if !laid_out {
        arena.layout_asked.set(true);
        return false;
    }
    std::iter::zip(scrolls, crate::geometry::overflows_port(arena, id)).any(|(scrolls, overflows)| scrolls && overflows)
}
fn click_focusable(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> bool {
    let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
    if arena.is_actually_disabled(id) || !candidate(arena, id, n) {
        return false;
    }
    if !arena.document_fully_active(arena.shadow_including_root(id)) {
        return false;
    }
    // (…and not inert, as its style, which may have it shown by a transition alone, says by now)
    let rendered = |engine: &mut StyleEngine, id| crate::rendered::rendered(engine, arena, id, false, true, None, now) && !arena.is_inert(id);
    if n.is_html_named("area") {
        return !arena.is_inert(id) && area_image(arena, id).is_some_and(|img| rendered(engine, img));
    }
    if rendered(engine, id) {
        return true;
    }
    // (…a canvas's fallback content where a box of its style would be one that can take focus there: Chrome and Firefox)
    let canvas = element_ancestors(arena, id).find(|&p| arena.get(p).is_some_and(|p| p.is_html_named("canvas")));
    canvas.is_some_and(|canvas| {
        rendered(engine, canvas)
            && crate::rendered::rendered(engine, arena, id, true, true, Some(canvas), now)
            && !arena.is_inert(id)
            && engine.shown(arena, id, now) == 1
            && crate::style::primary_style(arena, id).is_some_and(|s| !s.get_box().clone_display().is_contents())
    })
}
// The `<img>` the image map an `<area>` is in is associated with — the first of its tree that shows its nearest `<map>`
// ancestor (image_map.rs `map_of`) — whose being rendered makes the area's
// shape a focusable area ("the shapes of area elements in an image map associated with an img element that is being
// rendered"), the area itself what `document.activeElement` reads (Chrome and Firefox; WPT autofocus-area).
fn area_image(arena: &RealmArena, area: NodeId) -> Option<NodeId> {
    let map = element_ancestors(arena, area).find(|&p| arena.get(p).is_some_and(|p| p.is_html_named("map")))?;
    descendants(arena, arena.root_of(map)).into_iter().find(|&img| crate::image_map::map_of(arena, img) == Some(map))
}
fn candidate(arena: &RealmArena, id: NodeId, n: &NodeData) -> bool {
    if tabindex(n).is_some() {
        return true;
    }
    if n.is_html() {
        let tag = &*n.local_name;
        if FOCUSABLE_TAGS.contains(&tag) {
            return !(tag == "input" && n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")));
        }
        if tag == "summary" && arena.is_details_summary(id) {
            return true;
        }
        if tag == "option" && arena.picker_option(id).is_some() {
            return true;
        }
    }
    // (…a link in an editing host is text its user edits: no focus stop, nor does `focus()` move to it — Chrome, Firefox)
    (n.is_hyperlink() && !arena.is_editable(id)) || editing_host(arena, id)
}
// A valid `tabindex`: an integer by the HTML rules, in the range of the IDL attribute's `long` (Chrome and Firefox,
// measured, ignore one past it).
fn tabindex(n: &NodeData) -> Option<i64> {
    n.plain_attr("tabindex").and_then(crate::validity::parse_html_integer).filter(|t| i32::try_from(*t).is_ok())
}
// Whether a focusable element is left out of the sequential order: a negative `tabindex`, or a `<dialog>` or an
// `<option>` with none that is no editing host.
fn out_of_sequence(n: &NodeData) -> bool {
    tabindex(n).map_or((n.is_html_named("option") || n.is_html_named("dialog")) && n.contenteditable_state() != Some(true), |t| t < 0)
}
// An editing host itself (element_state.rs `editing_host`): one its own attribute makes one, or a design-mode
// document's document element.
fn editing_host(arena: &RealmArena, id: NodeId) -> bool {
    let Some(n) = arena.get(id) else { return false };
    match n.contenteditable_state() {
        Some(own) => own,
        None => n.is_html() && design_mode_root(arena, id),
    }
}
fn design_mode_root(arena: &RealmArena, id: NodeId) -> bool {
    arena.parent_of(id).and_then(|p| arena.get(p)).is_some_and(|p| p.kind == NodeKind::Document && p.state & crate::dom::STATE_DESIGN_MODE != 0)
}
// The element ancestors of `id`, nearest first, up to the first node that is none (a shadow root, a document).
fn element_ancestors(arena: &RealmArena, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(arena.parent_of(id), |&p| arena.parent_of(p)).take_while(|&p| arena.is_element(p))
}

// ── sequential navigation ────────────────────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    // A focus stop of its own…
    Stop,
    // …a scope owner that is none (a slot, a host that delegates focus or is not focusable)…
    Owner,
    // …or both: a focusable host that does not delegate.
    Both,
}

// What the scope of an owner holds.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    // Its popovers alone, or — of a stop that owns none — nothing: what it has in it is of the scope it is in itself.
    Popovers,
    // The shadow tree of a host, or the nodes of a slot…
    Tree,
    // …or what is in an element of a reading flow: a reading flow container, or an item of one.
    Flow,
}

struct Item {
    el: NodeId,
    kind: Kind,
    // An owner's scope — built even where it is left out of the order, so focus a script put inside it still moves.
    sub: Option<Scope>,
    holds: Holds,
    // Whether that scope joins the order (not for a negative tabindex).
    included: bool,
    group: i64,
    // Its place in the scope's tree order.
    tree_pos: usize,
}

impl Item {
    fn stop(&self) -> bool {
        self.kind != Kind::Owner
    }
    fn entered(&self) -> Option<&Scope> {
        self.sub.as_ref().filter(|_| self.included)
    }
}

struct Scope {
    owner: Option<NodeId>,
    // The candidates in tree order, and their indices in navigation order.
    tree: Vec<Item>,
    order: Vec<usize>,
}

struct Navigator<'a> {
    engine: &'a mut StyleEngine,
    arena: &'a RealmArena,
    now: f64,
    // Each radio button group's stop, by its tree, name and form owner, found once a navigation.
    radio_stops: HashMap<(NodeId, String, Option<NodeId>), Option<NodeId>>,
    // The showing popovers with a popover trigger, by trigger, in tree order, and each one's trigger: HTML makes such a
    // popover's "associated focus navigation owner" its trigger, so its contents follow the trigger in the order, out of
    // their place in the tree.
    triggered: FxHashMap<NodeId, Vec<NodeId>>,
    owned: &'a FxHashMap<NodeId, NodeId>,
}

impl Navigator<'_> {
    fn focusable(&mut self, id: NodeId) -> bool {
        focusable(self.engine, self.arena, id, self.now)
    }

    // `el` as the scope it is in has it — `flow` the places of the items of the reading flow it is in, where it is in one:
    // an owner there, whose contents are navigated together, and where its own `tabindex` puts it nowhere else (Chrome).
    fn classify(&mut self, el: NodeId, flow: Option<&Places>) -> Option<Item> {
        let arena = self.arena;
        let n = arena.get(el)?;
        let tabindex = tabindex(n);
        // (…nor, with no `tabindex`, is a `contenteditable` in an editing host already a stop: Chrome, Firefox)
        let nested = || tabindex.is_none() && n.contenteditable_state() == Some(true) && arena.parent_of(el).is_some_and(|p| arena.is_editable(p));
        let negative = out_of_sequence(n) || nested();
        let group = if negative || flow.is_some() { 0 } else { tabindex.unwrap_or(0) };
        let slot = n.is_html_named("slot");
        let delegates = n.shadow_root.and_then(|root| arena.get(root)).is_some_and(|r| r.shadow_is(crate::dom::SHADOW_DELEGATES_FOCUS));
        // (…and what a document in design mode holds is no stop: Chrome, Firefox)
        let own = places(arena, el).filter(|_| !design_mode_root(arena, el));
        let holds = if slot || n.shadow_root.is_some() {
            Holds::Tree
        } else if own.is_some() || flow.is_some() {
            Holds::Flow
        } else {
            Holds::Popovers
        };
        // (…the popovers of a popover trigger are in its scope, after the rest)
        let popovers = self.triggered.get(&el).cloned().unwrap_or_default();
        let stop = |nav: &mut Self| !negative && nav.focusable(el) && !nav.unrepresentative_radio(el);
        if holds == Holds::Popovers && popovers.is_empty() {
            return stop(self).then_some(Item { el, kind: Kind::Stop, sub: None, holds, included: true, group, tree_pos: 0 });
        }
        let mut nodes = if holds == Holds::Popovers { Vec::new() } else { flat_children(arena, n).to_vec() };
        nodes.extend(popovers);
        let sub = match own.as_ref().or(flow.filter(|_| is_boxless(arena, el))) {
            Some(places) => self.flow_scope(el, &nodes, places),
            None => self.scope(Some(el), &nodes),
        };
        // (…what is in an element of a reading flow is out of the order with it where it is its `tabindex` that has it out, not
        // where it is a control or an editing host that is no stop itself: Chrome, whatwg/html#10613)
        let included = !negative || holds == Holds::Flow && tabindex.is_none_or(|t| t >= 0);
        let kind = if !slot && !delegates && stop(self) { Kind::Both } else { Kind::Owner };
        Some(Item { el, kind, sub: Some(sub), holds, included, group, tree_pos: 0 })
    }

    // A radio button group is ONE stop: its focusable checked member, else its first focusable one. A named radio button
    // that is not that is no stop at all (the arrow keys move within the group).
    fn unrepresentative_radio(&mut self, el: NodeId) -> bool {
        let arena = self.arena;
        let Some(n) = arena.get(el) else { return false };
        let Some(name) = n.plain_attr("name").filter(|s| !s.is_empty() && n.is_html_named("input") && n.input_type() == "radio") else { return false };
        let key = (arena.root_of(el), name.to_owned(), arena.form_owner(el));
        if let Some(&stop) = self.radio_stops.get(&key) {
            return stop.is_some_and(|s| s != el);
        }
        let mut first = None;
        let mut checked = None;
        let mut stack = vec![key.0];
        while let Some(c) = stack.pop() {
            let Some(o) = arena.get(c) else { continue };
            stack.extend(o.children.iter().rev().copied());
            let member = o.is_html_named("input")
                && o.input_type() == "radio"
                && o.plain_attr("name") == Some(name)
                && arena.form_owner(c) == key.2;
            if !member || !self.focusable(c) {
                continue;
            }
            first.get_or_insert(c);
            if arena.is_checked(c) {
                checked = Some(c);
                break;
            }
        }
        let stop = checked.or(first);
        self.radio_stops.insert(key, stop);
        stop.is_some_and(|s| s != el)
    }

    // The scope of `nodes` (a shadow root's children, a slot's assigned nodes, the document's): its candidates, an
    // owner's contents being a scope of their own.
    fn scope(&mut self, owner: Option<NodeId>, nodes: &[NodeId]) -> Scope {
        let mut tree = Vec::new();
        let mut stack: Vec<NodeId> = nodes.iter().rev().copied().collect();
        while let Some(el) = stack.pop() {
            if self.arena.get(el).is_none_or(|n| n.kind != NodeKind::Element) {
                continue;
            }
            // (…a showing popover its trigger owns is in the trigger's scope, not where the tree has it)
            if self.owned.get(&el).is_some_and(|&trigger| owner != Some(trigger)) {
                continue;
            }
            let item = on_deep_stack(|| self.classify(el, None));
            // (…and what a document in design mode holds is no stop: Chrome, Firefox)
            let descend = !design_mode_root(self.arena, el) && item.as_ref().is_none_or(|x| x.holds == Holds::Popovers);
            if let Some(mut item) = item {
                item.tree_pos = tree.len();
                tree.push(item);
            }
            if descend {
                stack.extend(self.arena.get(el).map(|n| n.children.to_vec()).unwrap_or_default().into_iter().rev());
            }
        }
        self.leave_out_regions(&mut tree);
        let mut order: Vec<usize> = (0..tree.len()).filter(|&i| tree[i].group > 0).collect();
        order.sort_by_key(|&i| tree[i].group);
        order.extend((0..tree.len()).filter(|&i| tree[i].group <= 0));
        Scope { owner, tree, order }
    }
    // …of `nodes` in a reading flow, each an item of its own at its place (reading_flow.rs) — what a slot with no box is
    // given in its stead, and last what has no place: one that is not rendered, a popover.
    fn flow_scope(&mut self, owner: NodeId, nodes: &[NodeId], places: &Places) -> Scope {
        let arena = self.arena;
        let mut tree = Vec::new();
        let mut stack: Vec<NodeId> = nodes.iter().rev().copied().collect();
        while let Some(el) = stack.pop() {
            let Some(n) = arena.get(el).filter(|n| n.kind == NodeKind::Element) else { continue };
            if self.owned.get(&el).is_some_and(|&trigger| owner != trigger) {
                continue;
            }
            if n.is_html_named("slot") && is_boxless(arena, el) {
                stack.extend(flat_children(arena, n).iter().rev());
            } else {
                tree.extend(on_deep_stack(|| self.classify(el, Some(places))));
            }
        }
        self.leave_out_regions(&mut tree);
        let mut order: Vec<usize> = (0..tree.len()).collect();
        order.sort_by_key(|&i| places.get(&tree[i].el).map_or((true, None), |place| (false, Some(*place))));
        Scope { owner: Some(owner), tree, order }
    }
}

impl Navigator<'_> {
    // A scrollable region is a stop only where nothing in it is one: its keys scroll it from there too (Chrome; Firefox stops
    // at each. HTML leaves it to the platform's conventions).
    fn leave_out_regions(&self, tree: &mut Vec<Item>) {
        let region = |it: &Item| it.stop() && self.arena.get(it.el).is_some_and(|n| !candidate(self.arena, it.el, n));
        for i in (0..tree.len()).rev().filter(|&i| region(&tree[i])).collect::<Vec<_>>() {
            let el = tree[i].el;
            let within = |it: &&Item| self.arena.is_inclusive_ancestor(el, it.el);
            let own = tree[i].entered().is_some_and(|s| s.edge(false).is_some());
            if own {
                tree[i].kind = Kind::Owner;
            } else if tree[i + 1..].iter().take_while(within).any(|it| it.included && (it.stop() || it.entered().is_some_and(|s| s.edge(false).is_some()))) {
                tree.remove(i);
            }
        }
        for (i, it) in tree.iter_mut().enumerate() {
            it.tree_pos = i;
        }
    }
}

impl Scope {
    fn item(&self, k: usize) -> &Item {
        &self.tree[self.order[k]]
    }

    // The first (last, `reverse`) stop inside the scope, entering the scopes it includes.
    fn edge(&self, reverse: bool) -> Option<NodeId> {
        let mut ks: Box<dyn Iterator<Item = usize>> = if reverse { Box::new((0..self.order.len()).rev()) } else { Box::new(0..self.order.len()) };
        ks.find_map(|k| self.enter(self.item(k), reverse))
    }
    // What stepping onto `x` lands on: itself where it is a stop (after its scope, backwards), else the edge of its
    // scope.
    fn enter(&self, x: &Item, reverse: bool) -> Option<NodeId> {
        if !reverse && x.stop() {
            return Some(x.el);
        }
        if let Some(e) = x.entered().and_then(|s| s.edge(reverse)) {
            return Some(e);
        }
        (reverse && x.stop()).then_some(x.el)
    }

    // The step from the item at `k` in navigation order: `exiting` its scope (after it, so forward past it, backward
    // onto it where it is a stop), or having just landed on it (so forward into its scope first).
    fn step(&self, k: usize, reverse: bool, exiting: bool) -> Option<NodeId> {
        let at = self.item(k);
        if !reverse {
            if !exiting && at.kind == Kind::Both {
                if let Some(e) = at.entered().and_then(|s| s.edge(false)) {
                    return Some(e);
                }
            }
            return (k + 1..self.order.len()).find_map(|i| self.enter(self.item(i), false));
        }
        if exiting && at.kind == Kind::Both {
            return Some(at.el);
        }
        (0..k).rev().find_map(|i| self.enter(self.item(i), true))
    }
    // The step from a LEFT-OUT owner (a negative host or slot) at `pos` in tree order: the nearest stop after (before)
    // it in tree order.
    fn step_from_tree(&self, pos: usize, reverse: bool) -> Option<NodeId> {
        let near: Box<dyn Iterator<Item = &Item>> = if reverse { Box::new(self.tree[..pos].iter().rev()) } else { Box::new(self.tree[pos + 1..].iter()) };
        near.into_iter().find_map(|x| self.enter(x, reverse))
    }
    // …or from a place that is none of its items': `after(s)` whether `s` lies after it (Less) or before it (Greater).
    fn step_from_place(&self, after: impl Fn(NodeId) -> Ordering, reverse: bool) -> Option<NodeId> {
        if reverse {
            self.tree.iter().rev().filter(|x| after(x.el) == Ordering::Greater).find_map(|x| self.enter(x, true))
        } else {
            self.tree.iter().filter(|x| after(x.el) == Ordering::Less).find_map(|x| self.enter(x, false))
        }
    }

    // The scopes from this one down to the one that holds the node `point` is at as an item — left-out scopes included — and
    // its index in that one's navigation order.
    fn locate<'s>(&'s self, point: StartingPoint, chain: &mut Vec<&'s Scope>) -> Option<usize> {
        chain.push(self);
        for k in 0..self.order.len() {
            let it = self.item(k);
            if point == StartingPoint::Node(it.el) {
                return Some(k);
            }
            if let Some(found) = it.sub.as_ref().and_then(|s| s.locate(point, chain)) {
                return Some(found);
            }
        }
        chain.pop();
        None
    }
    // …or down to the one `node`, no item of any, is in, which is the answer: in a popover by way of its trigger (`owned`).
    fn around<'s>(&'s self, arena: &RealmArena, owned: &FxHashMap<NodeId, NodeId>, node: NodeId, chain: &mut Vec<&'s Scope>) -> &'s Scope {
        let mut scope = self;
        chain.push(scope);
        let mut path: Vec<NodeId> = outward(arena, owned, node).collect();
        while let Some(at) = path.pop() {
            let by_popover = path.last().is_some_and(|below| owned.contains_key(below));
            let inner = scope.tree.iter().find(|x| x.el == at && (x.holds != Holds::Popovers || by_popover)).and_then(|x| x.sub.as_ref());
            if let Some(inner) = inner {
                scope = inner;
                chain.push(scope);
            }
        }
        scope
    }

    fn flatten(&self, out: &mut Vec<NodeId>) {
        for k in 0..self.order.len() {
            let it = self.item(k);
            if it.stop() {
                out.push(it.el);
            }
            if let Some(s) = it.entered() {
                s.flatten(out);
            }
        }
    }
}

// `node` and what it is in, out to the root: a popover in its trigger (`owned`), each gone out of so once — of two popovers that
// have each other's trigger the walk ends where it would come round.
fn outward<'a>(arena: &'a RealmArena, owned: &'a FxHashMap<NodeId, NodeId>, node: NodeId) -> impl Iterator<Item = NodeId> + 'a {
    let mut left = FxHashSet::default();
    std::iter::successors(Some(node), move |&n| match owned.get(&n) {
        Some(&trigger) => left.insert(n).then_some(trigger),
        None => flat_parent(arena, n),
    })
}
// The showing popovers of each trigger, in tree order, and the trigger of each — but for one whose trigger is in it, which is where
// it is in the tree (Chrome; Firefox passes it over). Of popovers that have each other's triggers none is come to (both).
fn popover_owners(arena: &RealmArena) -> (FxHashMap<NodeId, Vec<NodeId>>, FxHashMap<NodeId, NodeId>) {
    let mut triggered = arena.popovers.triggered();
    triggered.retain(|&trigger, popovers| {
        popovers.retain(|&p| std::iter::successors(Some(trigger), |&n| flat_parent(arena, n)).all(|n| n != p));
        popovers.sort_by(|&a, &b| tree_order(arena, a, b));
        !popovers.is_empty()
    });
    let owned = triggered.iter().flat_map(|(&trigger, popovers)| popovers.iter().map(move |&p| (p, trigger))).collect();
    (triggered, owned)
}

// The element sequential navigation moves focus to from `current` (the focused element; None for none) in the document
// `doc`, forwards or `reverse`: stepping out scope by scope from where `current` is an item, else — focused but no item
// (not focusable, a negative tabindex) — from its place in tree order, which only tells where
// the order goes on while that order IS tree order. None past its end: the user agent's own controls take focus (HTML
// §6.6.5 "sequential focus navigation": "the user agent should transfer focus to its own controls"; Chrome leaves the
// document, its body the active element — Firefox, with no controls in a headless window, keeps it). With nothing focused
// (focus came back from them), its first (last) element; none where nothing is focusable.
pub(crate) fn next(engine: &mut StyleEngine, arena: &RealmArena, doc: NodeId, current: Option<StartingPoint>, reverse: bool, now: f64) -> Option<NodeId> {
    let children = arena.get(doc)?.children.to_vec();
    let (triggered, owned) = popover_owners(arena);
    // (…on from a popover's trigger, into the popover, though the trigger be no stop — one that showing it left inert, one of
    // `tabindex=-1`: Chrome, Firefox)
    let into_popover = !reverse && matches!(current, Some(StartingPoint::Node(cur)) if triggered.contains_key(&cur));
    let root = Navigator { engine, arena, now, radio_stops: HashMap::new(), triggered, owned: &owned }.scope(None, &children);
    if let Some(point) = current {
        let mut chain = Vec::new();
        if let Some(k) = root.locate(point, &mut chain) {
            let at = chain.last()?.item(k);
            // (…and on into a reading flow container from it, though it be no stop: Chrome)
            let inside = at.sub.as_ref().filter(|_| into_popover || (!reverse && at.holds == Holds::Flow)).and_then(|sub| sub.edge(false));
            return inside.or_else(|| step_out(&chain, k, reverse));
        }
        let scope = root.around(arena, &owned, point.scope_node(arena), &mut chain);
        return scope.step_from_place(|s| point.order(arena, s), reverse).or_else(|| leave(&chain, reverse));
    }
    root.edge(reverse).or_else(|| {
        let mut flat = Vec::new();
        root.flatten(&mut flat);
        if reverse { flat.last().copied() } else { flat.first().copied() }
    })
}
fn step_out(chain: &[&Scope], k: usize, reverse: bool) -> Option<NodeId> {
    let scope = *chain.last()?;
    let at = scope.item(k);
    // (…a left-out owner a script focused is no part of the order: it goes on from its place in tree order)
    let next = if at.kind == Kind::Owner && !at.included { scope.step_from_tree(at.tree_pos, reverse) } else { scope.step(k, reverse, false) };
    next.or_else(|| leave(chain, reverse))
}
// …out of the last scope of `chain`, past its owner in the one before, and so on.
fn leave(chain: &[&Scope], reverse: bool) -> Option<NodeId> {
    let (scope, chain) = chain.split_last()?;
    let (parent, owner) = (chain.last()?, scope.owner?);
    let past = || {
        let item = parent.tree.iter().find(|x| x.el == owner)?;
        if item.included {
            parent.step(parent.order.iter().position(|&i| parent.tree[i].el == owner)?, reverse, true)
        } else {
            parent.step_from_tree(item.tree_pos, reverse)
        }
    };
    past().or_else(|| leave(chain, reverse))
}

// A document's sequential focus navigation starting point: a node, or — that node, or a node holding it, removed —
// the place in its parent's children it was taken out of, just after `after` (none: at their start). HTML leaves where
// the point goes as its node is removed to the user agent; Chrome and Firefox keep it where the node was, so Tab goes on
// to what came after it and Shift+Tab to what came before (WPT sequential-focus-navigation-starting-point). `within` is
// what it was in of the flat tree, the slot or the host that has the order: of a host's child, its slot, where Firefox goes on
// from among the rest of what that was given; Chrome goes on past the slot.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum StartingPoint {
    Node(NodeId),
    Gap { parent: NodeId, after: Option<NodeId>, within: NodeId },
}

impl StartingPoint {
    // The node the point is at or in.
    pub(crate) fn anchor(self) -> NodeId {
        match self {
            StartingPoint::Node(n) | StartingPoint::Gap { parent: n, .. } => n,
        }
    }
    // …and what the order has it in, where that is still in the document.
    fn scope_node(self, arena: &RealmArena) -> NodeId {
        match self {
            StartingPoint::Gap { parent, within, .. } if arena.shadow_including_root(within) == arena.shadow_including_root(parent) => within,
            _ => self.anchor(),
        }
    }
    // Whether `s` lies after the point (Less) or before it (Greater) in tree order: a gap after `after` has it and its
    // subtree before it; one at the start of `parent`'s children has `parent` before it, its subtree after.
    fn order(self, arena: &RealmArena, s: NodeId) -> Ordering {
        match self {
            StartingPoint::Node(n) => tree_order(arena, n, s),
            StartingPoint::Gap { after: Some(a), .. } => {
                if s == a || arena.shadow_including_ancestor(a, s) { Ordering::Greater } else { tree_order(arena, a, s) }
            },
            StartingPoint::Gap { parent, after: None, .. } => {
                if s == parent { Ordering::Greater } else { tree_order(arena, parent, s) }
            },
        }
    }
}

impl RealmArena {
    // The starting point as `child` leaves `parent`: where it was in the tree where it, or a node it was in, is taken out
    // — and where it was just after `child`, just after what came before that.
    pub(crate) fn starting_point_removing(&mut self, parent: NodeId, child: NodeId) {
        let Some(point) = self.focus_start else { return };
        let gone = |n: NodeId| n == child || self.shadow_including_ancestor(child, n);
        let within = match point {
            StartingPoint::Gap { parent: p, after, within } if !gone(p) => {
                if after != Some(child) {
                    return;
                }
                within
            },
            _ if gone(point.anchor()) => flat_parent(self, child).unwrap_or(parent),
            _ => return,
        };
        self.focus_start = Some(StartingPoint::Gap { parent, after: self.sibling(child, -1), within });
    }
}
// Shadow-including tree order: a shadow root before its host's children. Nodes in no common tree compare equal.
fn tree_order(arena: &RealmArena, a: NodeId, b: NodeId) -> Ordering {
    let chain = |x: NodeId| {
        let mut c: Vec<NodeId> = std::iter::successors(Some(x), |&n| arena.get(n).and_then(|d| d.parent.or(d.host))).collect();
        c.reverse();
        c
    };
    let (ca, cb) = (chain(a), chain(b));
    let common = ca.iter().zip(&cb).take_while(|(x, y)| x == y).count();
    if common == 0 || a == b {
        return Ordering::Equal;
    }
    let (Some(&x), Some(&y)) = (ca.get(common), cb.get(common)) else { return ca.len().cmp(&cb.len()) };
    let place = |n: NodeId| arena.get(n).map_or(i64::MIN, |d| if d.host.is_some() { i64::MIN } else { d.position });
    place(x).cmp(&place(y))
}

// What HTML's focusing steps focus for `id` (`focus()`, the driver's focusing): a shadow host that delegates focus its
// focusable area (`focusable_area`), a label that is no focusable area itself its labeled control — each focused in
// turn as `id` would be — else `id`, where it is a focusable area; None for nothing.
pub(crate) fn focus_target(engine: &mut StyleEngine, arena: &RealmArena, mut id: NodeId, now: f64) -> Option<NodeId> {
    // (…a chain of them bounded: each step goes down a shadow tree or across to a control)
    for _ in 0..64 {
        if delegating_root(arena, id).is_some() {
            id = focusable_area(engine, arena, id, now)?;
        } else if arena.get(id).is_some_and(|n| n.is_html_named("label")) && !focusable(engine, arena, id, now) {
            id = arena.labeled_control(id)?;
        } else {
            return focusable(engine, arena, id, now).then_some(id);
        }
    }
    None
}

// What a press on `id` focuses (HTML: a click focuses the nearest element up from its target that can take it): the
// first of its flat-tree inclusive ancestors that is a focusable area or a shadow host delegating focus (pressing it moves
// focus into its shadow tree, shadow-dom/focus/click-focus-delegatesFocus-click.html) — the focusable element around a
// pressed icon; None where none can, the viewport's.
pub(crate) fn press_target(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> Option<NodeId> {
    std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(arena, n))
        .take_while(|&n| arena.is_element(n))
        .find(|&n| click_focusable(engine, arena, n, now) || delegating_root(arena, n).is_some())
}

// HTML "get the focusable area" for a shadow host whose shadow root delegates focus — what its focusing steps focus,
// being no focusable area itself: the focused element, where it is under the host (a slotted node's, or one in a nested
// tree, keeps focus), else the host's focus delegate. (The other focusable areas an element stands for — an image map's
// shape, a navigable's document — are not asked here.) None for any other element.
pub(crate) fn focusable_area(engine: &mut StyleEngine, arena: &RealmArena, host: NodeId, now: f64) -> Option<NodeId> {
    delegating_root(arena, host)?;
    match arena.focus.filter(|&f| arena.shadow_including_ancestor(host, f)) {
        Some(focused) => Some(focused),
        None => on_deep_stack(|| focus_delegate(engine, arena, host, now)),
    }
}
// HTML's "focus delegate" of `target` — a shadow host's in its shadow tree, none where that does not delegate focus; any
// other element's among its own descendants (what the dialog focusing steps focus, a dialog's from those in the
// sequential order — whatwg/html#8199): the autofocus delegate — the first
// descendant carrying `autofocus` that is a focusable area or stands for one — else the first descendant that is one or
// stands for one, in tree order: the tree's own descendants, a nested shadow host standing for its own focusable area
// (so the path to what is found delegates focus at every shadow boundary), a slotted node none of the tree's.
pub(crate) fn focus_delegate(engine: &mut StyleEngine, arena: &RealmArena, target: NodeId, now: f64) -> Option<NodeId> {
    let root = match arena.get(target)?.shadow_root {
        Some(_) => delegating_root(arena, target)?,
        None => target,
    };
    if let Some(found) = autofocus_delegate(engine, arena, root, now) {
        return Some(found);
    }
    let area = |engine: &mut StyleEngine, id: NodeId| {
        if focusable(engine, arena, id, now) { Some(id) } else { focusable_area(engine, arena, id, now) }
    };
    // (…a dialog's only among those in the sequential order: a `tabindex=-1` button is passed over for the next)
    let dialog = arena.get(target)?.is_html_named("dialog");
    descendants(arena, root).into_iter().find_map(|d| match area(engine, d) {
        Some(found) if dialog && found == d && arena.get(d).is_some_and(out_of_sequence) => None,
        other => other,
    })
}
// HTML's "autofocus delegate" of `root`'s descendants (a focus trigger of "other"): the first carrying `autofocus` that is
// a focusable area or stands for one — that area.
fn autofocus_delegate(engine: &mut StyleEngine, arena: &RealmArena, root: NodeId, now: f64) -> Option<NodeId> {
    descendants(arena, root)
        .into_iter()
        .filter(|&d| arena.get(d).is_some_and(|n| n.plain_attr("autofocus").is_some()))
        .find_map(|d| if focusable(engine, arena, d, now) { Some(d) } else { focusable_area(engine, arena, d, now) })
}
fn delegating_root(arena: &RealmArena, host: NodeId) -> Option<NodeId> {
    arena.get(host)?.shadow_root.filter(|&r| arena.get(r).is_some_and(|r| r.shadow_is(crate::dom::SHADOW_DELEGATES_FOCUS)))
}
// The elements under `root` in tree order — not into a shadow tree.
pub(crate) fn descendants(arena: &RealmArena, root: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = arena.get(root).map_or_else(Vec::new, |n| n.children.iter().rev().copied().collect());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { continue };
        out.push(id);
        stack.extend(n.children.iter().rev());
    }
    out
}

// ── the ops ──────────────────────────────────────────────────────────────────────────────────────────────────────────
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "documentFocus", document_focus_op);
    crate::dom::register(scope, ns, "activeElement", active_element_op);
}

// __dom.documentFocus(docNid, hover) -> the element the realm of the document has focused (or, `hover`, hovered) — its
// state (`RealmState::focus` / `hover`, which STATE_FOCUSED / STATE_HOVERED written there name — and which a removal's
// steps take off the elements that leave: dialogs.rs `removing_steps`), whichever realm asks — as `node_value` answers
// it, or null.
fn document_focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_null() };
    let hover = args.get(1).is_true();
    let arena = &crate::dom::dom(scope).arena;
    let found = arena
        .get(doc)
        .filter(|d| d.kind == NodeKind::Document)
        .and_then(|d| arena.realm_state(d.realm))
        .and_then(|st| if hover { st.hover } else { st.focus });
    rv.set(crate::dom::node_value(scope, found));
}

// DocumentOrShadowRoot's `activeElement` (HTML §6.6.4) of `root`, a document or a shadow root whose node document is
// `doc`: the DOM anchor of that document's focused area — the element its realm has focused where it is in the document,
// else the document itself (its viewport: nothing focused, or a document no window shows, which focuses nothing) —
// retargeted against the root; none where that is in another tree; for the document, its body element, else its
// document element, else none.
fn active_element(arena: &RealmArena, root: NodeId, doc: NodeId) -> Option<NodeId> {
    let d = arena.get(doc).filter(|d| d.kind == NodeKind::Document)?;
    let focus = arena.realm_state(d.realm).and_then(|st| st.focus);
    let focused = focus.filter(|&f| arena.get(f).is_some() && arena.shadow_including_root(f) == doc);
    let candidate = crate::event_path::retarget_node(arena, focused.unwrap_or(doc), root);
    if arena.root_of(candidate) != root {
        return None;
    }
    if candidate != doc {
        return Some(candidate);
    }
    let root = || arena.first_element_child(doc).filter(|&e| !arena.get(e).is_some_and(|n| n.is_html_named("html")));
    arena.relative(doc, crate::dom::RELATIVE_BODY).or_else(root)
}
// __dom.activeElement(rootNid, docNid) -> `active_element`, as `node_value` answers it, or null.
fn active_element_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(root), Some(doc)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1)) else { return rv.set_null() };
    let found = active_element(&crate::dom::dom(scope).arena, root, doc);
    rv.set(crate::dom::node_value(scope, found));
}

// What HTML's "dialog focusing steps" focus for a dialog opening: the dialog where it carries `autofocus`, else its focus
// delegate, else the dialog itself.
pub(crate) fn dialog_focus_control(engine: &mut StyleEngine, arena: &RealmArena, dialog: NodeId, now: f64) -> NodeId {
    if arena.get(dialog).is_some_and(|n| n.plain_attr("autofocus").is_some()) {
        return dialog;
    }
    focus_delegate(engine, arena, dialog, now).unwrap_or(dialog)
}
// …and the "popover focusing steps" for a popover shown (no dialog): the popover where it carries `autofocus`, else its
// autofocus delegate, else none.
fn popover_control(engine: &mut StyleEngine, arena: &RealmArena, popover: NodeId, now: f64) -> Option<NodeId> {
    if arena.get(popover).is_some_and(|n| n.plain_attr("autofocus").is_some()) {
        return Some(popover);
    }
    autofocus_delegate(engine, arena, popover, now)
}
// …each asked of the style engine of the element's realm (rendered.rs `ask_engine`).
use crate::rendered::ask_engine;
// …and whether `el` is a focusable area (`focusable`), what focusing it focuses (`focus_target`), what a press on it
// focuses (`press_target`).
pub(crate) fn focusable_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<Option<bool>> {
    ask_engine(scope, el, |engine, arena, now| focusable(engine, arena, el, now))
}
// …HTML "get the focusable area" for `el`, focused: none in a frame that is not rendered (`frames_rendered`).
pub(crate) fn focus_target_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<Option<NodeId>> {
    if !in_rendered_frames(scope, el) {
        return Some(None);
    }
    Some(ask_engine(scope, el, |engine, arena, now| focus_target(engine, arena, el, now))?.flatten())
}
// …and HTML "get the focusable area" for `el` where it is none itself: itself where it is one, else a delegating shadow
// host's focusable area.
pub(crate) fn focusable_area_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<Option<NodeId>> {
    if !in_rendered_frames(scope, el) {
        return Some(None);
    }
    Some(ask_engine(scope, el, |engine, arena, now| if focusable(engine, arena, el, now) { Some(el) } else { focusable_area(engine, arena, el, now) })?.flatten())
}
fn in_rendered_frames(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> bool {
    let realm = crate::dom::dom(scope).arena.document_realm_of(el);
    realm.is_none_or(|realm| crate::rendered::frames_rendered(scope, realm, true))
}
pub(crate) fn press_target_of(scope: &mut v8::PinScope<'_, '_>, n: NodeId) -> Option<Option<NodeId>> {
    Some(ask_engine(scope, n, |engine, arena, now| press_target(engine, arena, n, now))?.flatten())
}
pub(crate) fn dialog_focus_control_of(scope: &mut v8::PinScope<'_, '_>, dialog: NodeId) -> Option<NodeId> {
    Some(ask_engine(scope, dialog, |engine, arena, now| dialog_focus_control(engine, arena, dialog, now))?.unwrap_or(dialog))
}
pub(crate) fn autofocus_delegate_of(scope: &mut v8::PinScope<'_, '_>, doc: NodeId) -> Option<Option<NodeId>> {
    Some(ask_engine(scope, doc, |engine, arena, now| autofocus_delegate(engine, arena, doc, now))?.flatten())
}
pub(crate) fn popover_focus_control(scope: &mut v8::PinScope<'_, '_>, popover: NodeId) -> Option<Option<NodeId>> {
    Some(ask_engine(scope, popover, |engine, arena, now| popover_control(engine, arena, popover, now))?.flatten())
}
// HTML's "allow focus steps" for the document of realm `realm`: allowed to use the "focus-without-user-activation"
// feature (permissions_policy.rs: any is, but one in a frame whose `allow` denies it), or its window transiently
// activated. What `focus()`, `window.focus()`, autofocus and the dialog and popover focusing steps ask first.
pub(crate) fn allow_focus_steps(arena: &mut RealmArena, realm: i32) -> bool {
    // (…its activation read on its own event loop's clock: the realm entered)
    let arena = arena.enter(realm);
    crate::permissions_policy::allowed_to_use(arena, realm, "focus-without-user-activation") || arena.transiently_activated(realm)
}
// HTML's "focusing steps" for `el` (focus_update.rs) — the viewport not scrolled, as the dialogs' and popovers' steps ask
// (None: a script was terminated).
pub(crate) fn run_focusing_steps(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<()> {
    crate::focus_update::focusing_steps(scope, crate::focus_update::Target::Element(el), crate::focus_update::By::Script).map(drop)
}
// The element the document `node` is in has focused — its realm's, whichever realm asks; none for a document the
// realm made that is not the one it shows (a DOMParser's), which has no focus of its own.
pub(crate) fn document_focus(arena: &RealmArena, node: NodeId) -> Option<NodeId> {
    let root = arena.shadow_including_root(node);
    let doc = arena.get(root).filter(|d| d.kind == NodeKind::Document)?;
    arena.realm_state(doc.realm)?.focus.filter(|&f| arena.shadow_including_root(f) == root)
}
// A dialog's "previously focused element", kept as it opens: what its document has focused…
pub(crate) fn dialog_opening(arena: &mut RealmArena, dialog: NodeId) {
    match document_focus(arena, dialog) {
        Some(focused) => arena.previously_focused.insert(dialog, focused),
        None => arena.previously_focused.remove(&dialog),
    };
}
// …and, closing it, that element — taken — where focus goes back to it: still in a document, and the dialog was modal
// or holds the focus — in the FLAT tree, over HTML on purpose: "close the dialog" asks that the focus be "a
// shadow-including inclusive descendant of subject", which an element slotted into a dialog of a shadow tree is not, but
// Chrome and Firefox both give the focus back from one (measured 2026-12-24; WPT dialog-focus-previous-outside).
pub(crate) fn dialog_focus_restore(arena: &mut RealmArena, dialog: NodeId, was_modal: bool) -> Option<NodeId> {
    let previous = arena.previously_focused.remove(&dialog)?;
    let in_document = arena.get(arena.shadow_including_root(previous)).is_some_and(|r| r.kind == NodeKind::Document);
    let holds = document_focus(arena, dialog).is_some_and(|f| crate::geometry::flat_inclusive_ancestor(arena, dialog, f));
    (in_document && (was_modal || holds)).then_some(previous)
}

// HTML §6.6.5 "sequential focus navigation" across navigables: from `current` in realm `cid`'s document (None: from its
// starting point, else its start) forwards or `reverse` — a navigable container the order comes to entered, the focus
// going to the first (last) element of its document's order, or to it where that has none (`navigate_into`); past the end of
// a child navigable's document on from its container in its parent's ("Otherwise, starting point is a focusable area in
// a child navigable. Set starting point to that child navigable's parent and return to the step labeled loop"; Chrome and
// Firefox) — the realm of the element focus goes to, and the element. None past the end of the top-level document's: the
// user agent's own controls take focus (`next`).
pub(crate) fn focus_navigation(scope: &mut v8::PinScope<'_, '_>, mut cid: i32, mut current: Option<NodeId>, reverse: bool) -> Option<(i32, NodeId)> {
    let mut from_start = current.is_none();
    loop {
        if let Some(el) = sequential_next(scope, cid, current, from_start, reverse) {
            return Some(navigate_into(scope, cid, el, reverse));
        }
        let arena = &crate::dom::dom(scope).arena;
        let container = arena.live_container(cid).filter(|&c| arena.frame_realm(c) == Some(cid))?;
        cid = arena.get(container)?.realm;
        current = Some(container);
        from_start = false;
    }
}
// …to `el` of realm `cid`: where it is a container, into its document, to the first (last) element there — and to the
// container itself, its document's viewport, where that has none (Chrome and Firefox, WPT chrome-object-tab-focus-bug;
// HTML's search goes on past such a container).
fn navigate_into(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, reverse: bool) -> (i32, NodeId) {
    let Some(child) = child_document_realm(&crate::dom::dom(scope).arena, el) else { return (cid, el) };
    match sequential_next(scope, child, None, false, reverse) {
        Some(first) => navigate_into(scope, child, first, reverse),
        None => (cid, el),
    }
}
// The realm of the document of the navigable `el` contains, where it is a container whose document is live.
pub(crate) fn child_document_realm(arena: &RealmArena, el: NodeId) -> Option<i32> {
    arena.frame_realm(el).filter(|&c| !arena.is_dropped(c) && arena.realm_document(c).is_some())
}
// `next` in realm `cid`'s document by its own style engine — from `current`, or, with none, from its starting point where
// `from_start` and it is in the document yet, else from its start.
fn sequential_next(scope: &mut v8::PinScope<'_, '_>, cid: i32, current: Option<NodeId>, from_start: bool, reverse: bool) -> Option<NodeId> {
    crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
        let doc = arena.realm_document(cid)?;
        let start = from_start.then(|| arena.focus_start.filter(|s| arena.shadow_including_root(s.anchor()) == doc)).flatten();
        on_deep_stack(|| next(engine, arena, doc, current.map(StartingPoint::Node).or(start), reverse, now))
    })
    .flatten()
}
