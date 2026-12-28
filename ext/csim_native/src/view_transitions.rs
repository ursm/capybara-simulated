// CSS View Transitions 1 and 2, the engine's part: a document's active view transition as `document.startViewTransition()`
// made it (view-transitions.js, which has its steps, its promises and its callbacks) — the elements each capture names, in
// paint order, and what is noted of each; the tree of pseudo-elements that shows them, `::view-transition` and the groups, the
// image pairs and the images in it; and what the "dynamic view transition style sheet" says of each.
//
// The tree is of ELEMENT-BACKED boxes (dom.rs `is_element_backed`): elements to the style engine and to the layout, none of the
// page's tree. Its root is a generated box of the document element's, its last child in the flat tree — listed among what the
// element has assigned, as a slot's nodes are — and the rest are that one's descendants. (…their rules each one's own, as a
// `style` attribute's are, at the UA's level: no sheet is written, so no page rule is matched again as a frame moves one.)

use rustc_hash::FxHashMap;
use style::properties::{ComputedValues, LonghandId, PropertyDeclarationId};
use style::servo::selector_parser::{PseudoElement, PtNameAndClassSelector};
use style::Atom;
use web_atoms::{ns, LocalName};

use crate::dom::{arena_and_engine, realm, realm_id, NaturalSize, NodeData, NodeId, NodeKind, RealmArena, IN_VIEW_TRANSITION, STATE_HIDDEN, STATE_VIEW_TRANSITION, VIEW_TRANSITION};
use crate::geometry::{has_box, M4};
use crate::hit_test::Painting;
use crate::style::StyleEngine;

// The tag HTML's rendering rules know an old or a new image by: a replaced element's.
pub(crate) const TAG: &str = "::view-transition-image";

// What `vtFrame` answers: the transition over, no animation of its tree's left; going on; or failed, its new state no longer
// there to show.
const FRAME_DONE: i32 = 0;
const FRAME_ANIMATES: i32 = 1;
const FRAME_FAILED: i32 = 2;

// The name of the keyframes that take a group from its old place to its new one, before the group's own.
const GROUP_KEYFRAMES: &str = "-ua-view-transition-group-anim-";

// A document's active view transition.
#[derive(Default)]
pub(crate) struct ViewTransition {
    // Its active types (`:active-view-transition-type()`).
    pub(crate) types: Vec<String>,
    // Whether its document's rendering is suppressed: from the old state's capture until the new one's.
    pub(crate) suppressed: bool,
    // …and whether it needs a rendering update of its own: for the capture, or to see whether anything is animated.
    pub(crate) owes_frame: bool,
    // The snapshot containing block's size at the old state's capture: the viewport's.
    size: [f64; 2],
    // The document element its tree is of.
    element: Option<NodeId>,
    // Its named elements, in the order of their groups.
    captured: Vec<Captured>,
    // The elements a `match-element` named, each by its place here.
    matched: Vec<NodeId>,
    // The nodes of its tree, and by the pseudo-element each is.
    members: FxHashMap<NodeId, Member>,
    boxes: FxHashMap<PseudoElement, NodeId>,
}
// A captured element: what it was in the old state, and which it is in the new.
struct Captured {
    name: String,
    classes: Vec<Atom>,
    old: Option<Figures>,
    new: Option<NodeId>,
}
struct Member {
    // …with its classes, and as an effect targets it, without.
    pseudo: PseudoElement,
    target: PseudoElement,
    rules: String,
}
// What a group takes of its element: its border box's size, the map from the snapshot containing block's corner to where it is
// shown — about the group's centre, its transform's origin — its `backdrop-filter`, and the other values copied.
struct Figures {
    size: [f64; 2],
    transform: String,
    backdrop: String,
    copied: String,
}
const COPIED: [LonghandId; 5] =
    [LonghandId::WritingMode, LonghandId::Direction, LonghandId::TextOrientation, LonghandId::MixBlendMode, LonghandId::ColorScheme];
impl Figures {
    fn place(&self) -> String {
        let [w, h] = self.size;
        format!("width:{w}px;height:{h}px;transform:{};backdrop-filter:{};", self.transform, self.backdrop)
    }
}

// What a document left behind for the transition of the one its navigable came to: its captured elements, and the size of the
// snapshot containing block they were captured in.
pub(crate) struct Inbound {
    captured: Vec<Captured>,
    size: [f64; 2],
}

// The name an element declares: its own, or one made for it.
enum Name {
    Given(String),
    Matched,
}
// An element a capture found.
struct Found {
    id: NodeId,
    name: Name,
    classes: Vec<Atom>,
    figures: Figures,
}

impl RealmArena {
    // The transition of the document `id` is in.
    fn transition_of(&self, id: NodeId) -> Option<&ViewTransition> {
        self.realm_state(self.get(id)?.realm)?.view_transition.as_deref()
    }
    // `:active-view-transition`: the document element of a document with one — and `types` its, `:active-view-transition-type()`.
    pub(crate) fn in_view_transition(&self, id: NodeId) -> Option<&ViewTransition> {
        self.transition_of(id).filter(|_| self.parent_of(id).is_some_and(|p| self.is_document(p)))
    }
    // The pseudo-element the box `id` is, one of a transition's tree, with its classes — or, `targeted`, as an effect names it.
    pub(crate) fn transition_pseudo(&self, id: NodeId, targeted: bool) -> Option<&PseudoElement> {
        let member = self.transition_of(id)?.members.get(&id)?;
        Some(if targeted { &member.target } else { &member.pseudo })
    }
    // …and the box of `pseudo`, of document element `id`.
    pub(crate) fn transition_box(&self, id: NodeId, pseudo: &PseudoElement) -> Option<NodeId> {
        let root = self.get(id)?.pseudo_box(VIEW_TRANSITION)?;
        let boxed = *self.transition_of(root)?.boxes.get(pseudo)?;
        self.get(boxed).map(|_| boxed)
    }
    // What the dynamic view transition style sheet says of the box `id`.
    pub(crate) fn transition_rules(&self, id: NodeId) -> Option<&str> {
        Some(&*self.transition_of(id)?.members.get(&id)?.rules).filter(|rules| !rules.is_empty())
    }
    // The nodes of the tree of document element `id`'s transition, its root apart.
    pub(crate) fn transition_nodes(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let root = self.get(id).and_then(|n| n.pseudo_box(VIEW_TRANSITION));
        root.and_then(|root| self.transition_of(root)).into_iter().flat_map(|t| t.members.keys().copied()).filter(move |&n| Some(n) != root)
    }
    // The captured elements of the new state, which the transition shows in its tree's images instead.
    pub(crate) fn shown_in_transition(&self) -> impl Iterator<Item = NodeId> + '_ {
        let animating = self.view_transition.as_ref().filter(|t| !t.members.is_empty());
        animating.into_iter().flat_map(|t| t.captured.iter().filter_map(|c| c.new))
    }
    // Whether realm `realm`'s document has its rendering suppressed for its transition.
    pub(crate) fn rendering_suppressed(&self, realm: i32) -> bool {
        self.realm_state(realm).and_then(|s| s.view_transition.as_ref()).is_some_and(|t| t.suppressed)
    }
    // Whether its transition's tree is over the document's page, or in the place of its suppressed rendering.
    pub(crate) fn covered_by_transition(&self) -> bool {
        self.view_transition.as_ref().is_some_and(|t| t.suppressed || !t.members.is_empty())
    }
    // `parent`'s children changed: where its transition's tree is shown after them, what it has assigned is told.
    pub(crate) fn keep_transition_tree(&mut self, parent: NodeId) {
        if self.view_transition.is_none() {
            return;
        }
        let Some(root) = self.get(parent).and_then(|n| n.pseudo_box(VIEW_TRANSITION)) else { return };
        if let Some(node) = self.get_mut(parent) {
            node.assigned = node.children.iter().copied().chain([root]).collect();
        }
    }
    // A node of the tree, `parent`'s last child there.
    fn transition_node(&mut self, html: NodeId, parent: NodeId, name: &str) -> NodeId {
        let realm = self.get(html).map_or(self.cur, |n| n.realm);
        let node = self.alloc(NodeData {
            local_name: LocalName::from(name),
            ns: ns!(html),
            realm,
            parent: Some(parent),
            generated_of: Some((html, IN_VIEW_TRANSITION as u8)),
            ..NodeData::of_kind(NodeKind::Element, Vec::new())
        });
        self.link_child(parent, node);
        node
    }
}

impl ViewTransition {
    // The name an element captured has here (`Name`).
    fn name_of(&mut self, found: &Found) -> String {
        match &found.name {
            Name::Given(name) => name.clone(),
            Name::Matched => {
                let at = self.matched.iter().position(|&n| n == found.id).unwrap_or_else(|| {
                    self.matched.push(found.id);
                    self.matched.len() - 1
                });
                format!("-ua-view-transition-name-{at}")
            }
        }
    }
    // The names of a capture's elements, in their order: none where two share one.
    fn names(&mut self, found: &[Found]) -> Option<Vec<String>> {
        let names: Vec<String> = found.iter().map(|f| self.name_of(f)).collect();
        let mut used = std::collections::HashSet::new();
        names.iter().all(|name| used.insert(name)).then_some(names)
    }
    // The keyframe the group animation `name` starts from, as its declarations.
    pub(crate) fn group_keyframe(&self, name: &str) -> Option<String> {
        let name = name.strip_prefix(GROUP_KEYFRAMES)?;
        let captured = self.captured.iter().find(|c| c.name == name)?;
        captured.new.and(captured.old.as_ref()).map(Figures::place)
    }
    // The pseudo-elements of its tree in the order their animations sort by: by depth, each depth in tree order (Chrome and
    // Firefox).
    fn ranks(&self) -> Vec<PseudoElement> {
        let named = |c: &Captured| PtNameAndClassSelector { name: Some(Atom::from(&*c.name)), classes: Vec::new() };
        let each = |make: fn(Box<PtNameAndClassSelector>) -> PseudoElement| self.captured.iter().map(move |c| make(Box::new(named(c))));
        let images = self.captured.iter().flat_map(|c| [PseudoElement::ViewTransitionOld, PseudoElement::ViewTransitionNew].map(|make| make(Box::new(named(c)))));
        std::iter::once(PseudoElement::ViewTransition).chain(each(PseudoElement::ViewTransitionGroup)).chain(each(PseudoElement::ViewTransitionImagePair)).chain(images).collect()
    }
}

// The pseudo-element of a transition's tree that `text`, its name without its colons, names — one alone.
pub(crate) fn pseudo_named(text: &str) -> Option<PseudoElement> {
    if text == "view-transition" {
        return Some(PseudoElement::ViewTransition);
    }
    let mut input = cssparser::ParserInput::new(text);
    let mut parser = cssparser::Parser::new(&mut input);
    let function = parser.expect_function().ok()?.to_ascii_lowercase();
    let make: fn(Box<PtNameAndClassSelector>) -> PseudoElement = match &*function {
        "view-transition-group" => PseudoElement::ViewTransitionGroup,
        "view-transition-image-pair" => PseudoElement::ViewTransitionImagePair,
        "view-transition-old" => PseudoElement::ViewTransitionOld,
        "view-transition-new" => PseudoElement::ViewTransitionNew,
        _ => return None,
    };
    let name = parser.parse_nested_block(|arg| Ok::<_, cssparser::ParseError<'_, ()>>(Atom::from(&**arg.expect_ident()?))).ok()?;
    Some(make(Box::new(PtNameAndClassSelector { name: Some(name), classes: Vec::new() })))
}

// The pseudo-element `pseudo` is a child of in a transition's tree.
pub(crate) fn pseudo_around(pseudo: &PseudoElement) -> Option<PseudoElement> {
    match pseudo {
        PseudoElement::ViewTransitionGroup(_) => Some(PseudoElement::ViewTransition),
        PseudoElement::ViewTransitionImagePair(named) => Some(PseudoElement::ViewTransitionGroup(named.clone())),
        PseudoElement::ViewTransitionOld(named) | PseudoElement::ViewTransitionNew(named) => Some(PseudoElement::ViewTransitionImagePair(named.clone())),
        _ => None,
    }
}

// Whether `id`, of style `style`, has one box of its own, shown by every box around it: what can be captured.
fn capturable(arena: &RealmArena, id: NodeId) -> bool {
    has_box(arena, id)
        && crate::geometry::column_pieces(arena, id).is_none()
        && !std::iter::successors(crate::geometry::flat_parent(arena, id), |&at| crate::geometry::flat_parent(arena, at)).any(|at| crate::rendered::skips(arena, at))
}
// The elements of the page a capture takes: each with a name, in paint order.
fn found(painting: &mut Painting<'_>, viewport: [f64; 2]) -> Vec<Found> {
    let (arena, Some(engine)) = (painting.arena, painting.engine) else { return Vec::new() };
    let named = |id: NodeId| crate::geometry::box_style(arena, id).filter(|s| s.get_ui().view_transition_name != style::values::computed::ViewTransitionName::none());
    painting
        .in_paint_order(|id| named(id).is_some())
        .into_iter()
        .filter(|&id| capturable(arena, id))
        .filter_map(|id| {
            let style = named(id)?;
            let element = crate::geometry::originating_element(arena, id);
            // (…a name, or a class, of a shadow tree's own is none here)
            let of_document = |scope| engine.scope_root(arena, element, scope).is_none();
            let ui = style.get_ui();
            let name = Some(&ui.view_transition_name).filter(|name| of_document(name.scope))?.value.as_atom();
            let classes = Some(&ui.view_transition_class).filter(|classes| of_document(classes.scope)).map(|classes| classes.value.iter().map(|class| class.0.clone()).collect());
            Some(Found {
                id,
                name: if &**name == "match-element" { Name::Matched } else { Name::Given(name.to_string()) },
                classes: classes.unwrap_or_default(),
                figures: figures(arena, id, &style, viewport)?,
            })
        })
        .collect()
}
fn figures(arena: &RealmArena, id: NodeId, style: &ComputedValues, viewport: [f64; 2]) -> Option<Figures> {
    let value = |longhand: LonghandId| style.computed_value_to_string(PropertyDeclarationId::Longhand(longhand));
    // (…the group's lengths its own, in the zoom it inherits)
    let zoom = arena.layout_root.map_or(1.0, |root| crate::geometry::zoom_of(arena, root));
    let (size, map) = if Some(id) == arena.layout_root {
        (viewport, crate::geometry::translate([0.0; 3]))
    } else {
        let [x, y, w, h] = crate::geometry::laid_out_box(arena, id)?;
        ([w, h], about_centre(crate::geometry::transform_chain(arena, id), [x, y, w, h]))
    };
    Some(Figures {
        size: size.map(|v| v / zoom),
        transform: transform_text(map, zoom),
        backdrop: value(LonghandId::BackdropFilter),
        copied: COPIED.iter().map(|&l| format!("{}:{};", l.name(), value(l))).collect(),
    })
}
// The map of a box at the snapshot containing block's corner, taken about its own centre, that shows it where `chain` shows the
// one at `[x, y]`.
fn about_centre(chain: Option<M4>, [x, y, w, h]: [f64; 4]) -> M4 {
    use crate::geometry::{multiply, translate};
    let Some(chain) = chain else { return translate([x, y, 0.0]) };
    let [cx, cy] = [w / 2.0, h / 2.0];
    multiply(&translate([-cx, -cy, 0.0]), &multiply(&chain, &translate([x + cx, y + cy, 0.0])))
}
fn transform_text(mut m: M4, zoom: f64) -> String {
    m[12] /= zoom;
    m[13] /= zoom;
    let flat = [2, 3, 6, 7, 8, 9, 11, 14].iter().all(|&i| m[i] == 0.0) && m[10] == 1.0 && m[15] == 1.0;
    let list = |values: &[f64]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", ");
    if flat { format!("matrix({})", list(&[m[0], m[1], m[4], m[5], m[12], m[13]])) } else { format!("matrix3d({})", list(&m)) }
}

fn identifier(name: &str) -> String {
    let mut out = String::new();
    let _ = cssparser::serialize_identifier(name, &mut out);
    out
}
fn document_element(arena: &RealmArena, cid: i32) -> Option<NodeId> {
    crate::scroll_boxes::document_element(arena, arena.realm_document(cid)?)
}
// The elements of realm `cid`'s document a capture takes now, laid out as it stands.
fn capture(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Vec<Found> {
    let viewport = crate::viewport::of(scope, cid);
    if crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return Vec::new();
    }
    crate::hit_test::painting_in(scope, cid, |p| found(p, viewport)).unwrap_or_default()
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "vtBegin", begin);
    crate::dom::register(scope, ns, "vtTypes", set_types);
    crate::dom::register(scope, ns, "vtCapture", capture_old);
    crate::dom::register(scope, ns, "vtActivate", activate);
    crate::dom::register(scope, ns, "vtFrame", frame);
    crate::dom::register(scope, ns, "vtClear", clear);
    crate::dom::register(scope, ns, "vtOutbound", outbound);
    crate::dom::register(scope, ns, "vtHandOn", hand_on);
    crate::dom::register(scope, ns, "vtInbound", inbound);
}

// __dom.vtBegin(types) — the calling realm's document has an active view transition, of the types of the array `types`.
fn begin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let types = crate::dom::string_list_arg(scope, args.get(0));
    let cid = realm_id(scope);
    let (arena, engine) = arena_and_engine(scope, cid);
    arena.view_transition = Some(Box::new(ViewTransition { owes_frame: true, ..Default::default() }));
    matches_moved(arena, engine, cid, types);
}
// __dom.vtTypes(types) — its types are now those.
fn set_types(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let types = crate::dom::string_list_arg(scope, args.get(0));
    let cid = realm_id(scope);
    let (arena, engine) = arena_and_engine(scope, cid);
    matches_moved(arena, engine, cid, types);
}
// What `:active-view-transition` and `:active-view-transition-type()` match moved: a state of the document element's, which the
// style engine finds as it finds any — and the types there are, which no state tells.
fn matches_moved(arena: &mut RealmArena, engine: Option<&mut StyleEngine>, cid: i32, types: Vec<String>) {
    let had = arena.view_transition.as_mut().map(|t| std::mem::replace(&mut t.types, types.clone()));
    let Some(html) = document_element(arena, cid) else { return };
    arena.note_state_of(html);
    if had.unwrap_or_default() != types
        && let Some(engine) = engine
    {
        engine.custom_states_changed(arena, html);
    }
}

// __dom.vtCapture() -> whether the old state was captured, the document's rendering suppressed from here on: not where two
// elements have one name, or the document has no element.
fn capture_old(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let old = old_state(scope, cid);
    let Some(transition) = realm(scope, cid).view_transition.as_mut() else { return rv.set_bool(false) };
    transition.owes_frame = false;
    let Some(Inbound { captured, size }) = old else { return rv.set_bool(false) };
    (transition.captured, transition.size, transition.suppressed) = (captured, size, true);
    rv.set_bool(true);
}
fn old_state(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<Inbound> {
    document_element(realm(scope, cid), cid)?;
    let found = capture(scope, cid);
    let size = crate::viewport::of(scope, cid);
    let names = realm(scope, cid).view_transition.as_mut()?.names(&found)?;
    let captured = names.into_iter().zip(found).map(|(name, f)| Captured { name, classes: f.classes, old: Some(f.figures), new: None }).collect();
    Some(Inbound { captured, size })
}

// "Resolve the @view-transition rule" for realm `cid`'s document: none for a hidden one.
fn resolved_rule(arena: &RealmArena, engine: Option<&StyleEngine>, cid: i32) -> Option<Vec<String>> {
    let hidden = arena.get(arena.realm_document(cid)?)?.state & STATE_HIDDEN != 0;
    engine.filter(|_| !hidden)?.view_transition_rule()
}

// __dom.vtOutbound() -> the types of the cross-document transition the calling realm's document, being left, begins — null for
// none: where its `@view-transition` rule or the navigation says so.
fn outbound(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope);
    let (arena, engine) = arena_and_engine(scope, cid);
    // (…what the document before left for this one goes with it where it was never revealed)
    crate::session_history::navigation_api::take_transition(arena, cid);
    let Some(types) = resolved_rule(arena, engine.as_deref(), cid) else { return };
    let revealed = arena.realm_document(cid).is_some_and(|doc| arena.document_states.lifecycle(doc).revealed);
    if revealed && document_element(arena, cid).is_some() && crate::session_history::navigation_api::can_transition(arena, cid) {
        rv.set(string_list(scope, &types));
    }
}
// __dom.vtHandOn() -> whether the old state of that transition was captured, for the document its navigable goes on to.
fn hand_on(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let old = old_state(scope, cid);
    rv.set_bool(old.is_some());
    if let Some(old) = old {
        crate::session_history::navigation_api::hand_transition(realm(scope, cid), cid, old);
    }
}
// __dom.vtInbound() -> the types of the cross-document transition the calling realm's document, revealed now, goes on with, its
// active one from here on — null for none: where the document before it captured nothing, its own `@view-transition` rule has
// none, or it began another.
fn inbound(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope);
    let Some(Inbound { captured, size }) = crate::session_history::navigation_api::take_transition(realm(scope, cid), cid) else { return };
    if realm(scope, cid).view_transition.is_some() || crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return;
    }
    let (arena, engine) = arena_and_engine(scope, cid);
    let (Some(engine), Some(_)) = (engine, document_element(arena, cid)) else { return };
    let Some(types) = resolved_rule(arena, Some(&*engine), cid) else { return };
    arena.view_transition = Some(Box::new(ViewTransition { captured, size, ..Default::default() }));
    matches_moved(arena, Some(engine), cid, types.clone());
    rv.set(string_list(scope, &types));
}
fn string_list<'s>(scope: &mut v8::PinScope<'s, '_>, list: &[String]) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<v8::Value>> = list.iter().filter_map(|text| Some(v8::String::new(scope, text)?.into())).collect();
    v8::Array::new_with_elements(scope, &items).into()
}

// __dom.vtActivate() -> whether the new state was captured, and the tree is shown: not where the viewport's size is another, or
// two elements have one name.
fn activate(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(transition) = realm(scope, cid).view_transition.as_mut() else { return rv.set_bool(false) };
    transition.suppressed = false;
    let size = transition.size;
    if crate::viewport::of(scope, cid) != size {
        return rv.set_bool(false);
    }
    let found = capture(scope, cid);
    let (arena, engine) = arena_and_engine(scope, cid);
    let (Some(html), Some(engine)) = (document_element(arena, cid), engine) else { return rv.set_bool(false) };
    let Some(transition) = arena.view_transition.as_mut() else { return rv.set_bool(false) };
    let Some(names) = transition.names(&found) else { return rv.set_bool(false) };
    let mut current = FxHashMap::default();
    for (name, f) in names.into_iter().zip(found) {
        // (…its classes the new state's where it is in it)
        match transition.captured.iter_mut().find(|c| c.name == name) {
            Some(captured) => (captured.new, captured.classes) = (Some(f.id), f.classes),
            None => transition.captured.push(Captured { name, classes: f.classes, old: None, new: Some(f.id) }),
        }
        current.insert(f.id, f.figures);
    }
    transition.owes_frame = true;
    engine.web_animations.transition_order = transition.ranks().into_iter().zip(0..).collect();
    plant(arena, html);
    restyle(arena, engine, &current);
    engine.slot_assignment_changed(arena, html);
    arena.mark_shown(1);
    rv.set_bool(true);
}
// "Setup transition pseudo-elements": the tree of `html`'s document's transition.
fn plant(arena: &mut RealmArena, html: NodeId) {
    let Some(mut transition) = arena.view_transition.take() else { return };
    let root = arena.link_generated(html, VIEW_TRANSITION);
    if let Some(node) = arena.get_mut(root) {
        node.state |= STATE_VIEW_TRANSITION;
    }
    let mut member = |node: NodeId, pseudo: PseudoElement, target: PseudoElement, rules: String| {
        transition.boxes.insert(target.clone(), node);
        transition.members.insert(node, Member { pseudo, target, rules });
    };
    member(root, PseudoElement::ViewTransition, PseudoElement::ViewTransition, String::new());
    for captured in &transition.captured {
        let [pseudo, target] = [captured.classes.clone(), Vec::new()].map(|classes| Box::new(PtNameAndClassSelector { name: Some(Atom::from(&*captured.name)), classes }));
        let mut add = |parent: NodeId, tag: &str, make: fn(Box<PtNameAndClassSelector>) -> PseudoElement, rules: &str| {
            let node = arena.transition_node(html, parent, tag);
            member(node, make(pseudo.clone()), make(target.clone()), rules.to_owned());
            node
        };
        let paired = captured.old.is_some() && captured.new.is_some();
        let group = add(root, "::view-transition-group", PseudoElement::ViewTransitionGroup, "");
        let pair = add(group, "::view-transition-image-pair", PseudoElement::ViewTransitionImagePair, if paired { "isolation:isolate" } else { "" });
        let old = captured.old.as_ref().map(|old| {
            let blend = if paired { "animation-name:-ua-view-transition-fade-out,-ua-mix-blend-mode-plus-lighter" } else { "animation-name:-ua-view-transition-fade-out" };
            (add(pair, TAG, PseudoElement::ViewTransitionOld, blend), old.size)
        });
        if captured.new.is_some() {
            let blend = if paired { "animation-name:-ua-view-transition-fade-in,-ua-mix-blend-mode-plus-lighter" } else { "animation-name:-ua-view-transition-fade-in" };
            add(pair, TAG, PseudoElement::ViewTransitionNew, blend);
        }
        if let Some((image, size)) = old {
            arena.size_transition_image(image, size);
        }
    }
    transition.element = Some(html);
    arena.view_transition = Some(transition);
    arena.keep_transition_tree(html);
}
impl RealmArena {
    fn size_transition_image(&mut self, image: NodeId, [w, h]: [f64; 2]) {
        let size = Some(NaturalSize { width: Some(w), height: Some(h), view_box: None });
        if self.get(image).is_some_and(|n| n.natural_size != size)
            && let Some(node) = self.get_mut(image)
        {
            node.natural_size = size;
        }
    }
}
// "Update pseudo-element styles": each group's rules, and each new image's size, from its element's figures — `current`, or its
// old ones where it is in the new state no more.
fn restyle(arena: &mut RealmArena, engine: &mut StyleEngine, current: &FxHashMap<NodeId, Figures>) {
    let Some(mut transition) = arena.view_transition.take() else { return };
    let mut moved = Vec::new();
    for captured in &transition.captured {
        let Some(figures) = captured.new.and_then(|id| current.get(&id)).or(captured.old.as_ref()) else { continue };
        let named = || Box::new(PtNameAndClassSelector { name: Some(Atom::from(&*captured.name)), classes: Vec::new() });
        let mut rules = figures.place() + &figures.copied;
        if captured.old.is_some() && captured.new.is_some() {
            let name = identifier(&captured.name);
            rules += &format!("animation-name:{GROUP_KEYFRAMES}{name}");
        }
        if let Some(&group) = transition.boxes.get(&PseudoElement::ViewTransitionGroup(named()))
            && let Some(member) = transition.members.get_mut(&group)
            && member.rules != rules
        {
            member.rules = rules;
            moved.push(group);
        }
        if captured.new.is_some()
            && let Some(&image) = transition.boxes.get(&PseudoElement::ViewTransitionNew(named()))
        {
            arena.size_transition_image(image, figures.size);
        }
    }
    arena.view_transition = Some(transition);
    for group in moved {
        arena.get_mut(group);
        engine.transition_rules_changed(arena, group);
    }
}

// __dom.vtFrame() -> "handle transition frame" (`FRAME_*`).
fn frame(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let animates = {
        let (arena, engine) = arena_and_engine(scope, cid);
        document_element(arena, cid).zip(engine).is_some_and(|(html, engine)| engine.web_animations.animates_transition(html))
    };
    let Some(transition) = realm(scope, cid).view_transition.as_mut() else { return rv.set_int32(FRAME_DONE) };
    transition.owes_frame = false;
    let size = transition.size;
    if !animates {
        return rv.set_int32(FRAME_DONE);
    }
    if crate::viewport::of(scope, cid) != size || crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return rv.set_int32(FRAME_FAILED);
    }
    let arena = &*realm(scope, cid);
    let mut current = FxHashMap::default();
    for id in arena.shown_in_transition() {
        let measured = if capturable(arena, id) { crate::geometry::box_style(arena, id).and_then(|style| figures(arena, id, &style, size)) } else { None };
        let Some(measured) = measured else { return rv.set_int32(FRAME_FAILED) };
        current.insert(id, measured);
    }
    let (arena, engine) = arena_and_engine(scope, cid);
    if let Some(engine) = engine {
        restyle(arena, engine, &current);
    }
    rv.set_int32(FRAME_ANIMATES);
}

// __dom.vtClear() — "clear view transition": the document has none, and its tree is gone. (…the document element it is of may
// be the document's no longer: the one there now matches otherwise too)
fn clear(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (arena, mut engine) = arena_and_engine(scope, cid);
    let planted = arena.view_transition.as_ref().and_then(|t| t.element).and_then(|html| Some((html, arena.get(html)?.pseudo_box(VIEW_TRANSITION)?)));
    if let (Some((_, root)), Some(engine)) = (planted, engine.as_mut()) {
        engine.node_left(arena, root);
    }
    let Some(transition) = arena.view_transition.take() else { return };
    if let Some((html, _)) = planted {
        if let Some(node) = arena.get_mut(html) {
            node.assigned = Vec::new();
        }
        arena.unlink_generated(html, VIEW_TRANSITION);
        arena.mark_shown(1);
    }
    if let Some(html) = document_element(arena, cid) {
        arena.note_state_of(html);
        if let Some(engine) = engine.filter(|_| !transition.types.is_empty()) {
            engine.custom_states_changed(arena, html);
        }
    }
    transition.members.into_keys().for_each(|node| arena.free_node(node));
}
