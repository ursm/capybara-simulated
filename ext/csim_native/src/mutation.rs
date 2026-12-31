// The DOM's tree mutation algorithms (DOM §4.2.3): what makes an insertion or a replacement valid — the "ensure
// pre-insertion validity" steps and the replace algorithm's checks — over the arena's trees, and the change of a parent's
// children each of them makes (`change_children`; DOM "move", `moveBefore`'s, `move_child`): the engine's edges, steps
// and record in the order the algorithms write and run them (`record_child_list`), the bindings' steps in its course (a
// frame's discarding, a select's reset) called back where they fall, and those it ends with — the custom element
// reactions, the connection walk — the bindings' to take as it returns.

use crate::dom::{nid_arg, node_value, nodes_value, realm, realm_id, NodeId, NodeKind, RealmArena, GEN_DIRTY, GEN_NODES, GEN_SETTLE, GEN_SUBTREE_MARKS, GEN_TREE};

use crate::dom::{
    ATTRIBUTE_NODE, CDATA_SECTION_NODE as CDATA, COMMENT_NODE as COMMENT, DOCUMENT_FRAGMENT_NODE as FRAGMENT, DOCUMENT_NODE as DOCUMENT,
    DOCUMENT_TYPE_NODE as DOCTYPE, ELEMENT_NODE as ELEMENT, PROCESSING_INSTRUCTION_NODE as PI, TEXT_NODE as TEXT,
};

// Why an insertion is refused: a HierarchyRequestError, but for `NotAChild`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Refusal {
    // The parent is no Document, DocumentFragment or Element…
    ParentKind { parent: u32 },
    // …the node is a host-including inclusive ancestor of the parent…
    Ancestor,
    // …the reference child is no child of the parent (a NotFoundError)…
    NotAChild,
    // …the node is no DocumentFragment, DocumentType, Element or CharacterData…
    NodeKind { node: u32 },
    // …a Text node into a Document, a doctype into anything else…
    Placement { node: u32, parent: u32 },
    // …a fragment with more than one element, or a Text node, into a Document…
    FragmentContent,
    // …an element (alone, or a fragment's) where the Document has one, or before its doctype…
    ElementPlacement { node: u32 },
    // …a doctype where the Document has one, or after its element.
    DoctypePlacement,
    // `moveBefore`: node and parent in different shadow-including trees…
    MoveTree,
    // …a node no Element or CharacterData…
    MoveKind { node: u32 },
    // …a Text node into a Document…
    MoveText,
    // …an element where the Document has another.
    MoveElement,
    // The node is in another tree by the time it goes into its parent (`insertion_undone`).
    Taken,
    // Range `insertNode`: a ProcessingInstruction or Comment start node, a parentless Text one, or the node an
    // inclusive ancestor of it.
    RangeStart,
}

impl Refusal {
    // Its exception's name and message.
    fn words(self) -> (&'static str, String) {
        let name = if self == Refusal::NotAChild { "NotFoundError" } else { "HierarchyRequestError" };
        let message = match self {
            Refusal::ParentKind { parent } => format!("Cannot add a child to a {} node", type_name(parent)),
            Refusal::Ancestor => "The new child is an ancestor of the parent".into(),
            Refusal::NotAChild => "The reference child is not a child of this node".into(),
            Refusal::NodeKind { node } => format!("Cannot insert a {} node", type_name(node)),
            Refusal::Placement { node, parent } => format!("A {} node cannot be a child of a {} node", type_name(node), type_name(parent)),
            Refusal::FragmentContent => "Document can contain only one element".into(),
            Refusal::ElementPlacement { node: FRAGMENT } => "Invalid placement of an element in a Document".into(),
            Refusal::ElementPlacement { .. } => "Document can contain only one element child".into(),
            Refusal::DoctypePlacement => "Invalid placement of a doctype in a Document".into(),
            Refusal::MoveTree => "The node and the new parent are not in the same tree".into(),
            Refusal::MoveKind { node } => format!("A {} node cannot be moved", type_name(node)),
            Refusal::MoveText => "A Text node cannot be a child of a Document".into(),
            Refusal::MoveElement => "Document can contain only one element child".into(),
            Refusal::Taken => "The new child has been inserted elsewhere".into(),
            Refusal::RangeStart => "The node may not be inserted at the start of the range".into(),
        };
        (name, message)
    }
    // The exception itself, this realm's — None where making it threw.
    pub(crate) fn exception<'s>(self, scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Value>> {
        let (name, message) = self.words();
        let message = v8::String::new(scope, &message)?;
        crate::clone::dom_exception(scope, message, name)
    }
    pub(crate) fn throw(self, scope: &mut v8::PinScope<'_, '_>) {
        let (name, message) = self.words();
        crate::clone::throw_named(scope, name, &message);
    }
}
// A node type by its interface, as the messages name it.
fn type_name(node_type: u32) -> &'static str {
    match node_type {
        ELEMENT => "Element",
        ATTRIBUTE_NODE => "Attr",
        TEXT => "Text",
        CDATA => "CDATASection",
        PI => "ProcessingInstruction",
        COMMENT => "Comment",
        DOCUMENT => "Document",
        DOCTYPE => "DocumentType",
        FRAGMENT => "DocumentFragment",
        _ => "detached",
    }
}

// Whether `node` is a host-including inclusive ancestor of `of`: its inclusive ancestor, or one of the host of the
// fragment its root is — a shadow root's host, a template's contents' template — and so on up. (…a node with no
// children, no shadow root and no contents is one only of itself: no walk, as `is_inclusive_ancestor`)
fn host_including_ancestor(arena: &RealmArena, node: NodeId, of: NodeId) -> bool {
    if arena.get(node).is_some_and(|n| n.children.is_empty() && n.shadow_root.is_none() && n.template_content.is_none()) {
        return node == of;
    }
    let mut cur = Some(of);
    while let Some(n) = cur {
        if n == node {
            return true;
        }
        let data = arena.get(n);
        cur = arena.parent_of(n).or_else(|| data.and_then(|d| d.host.or(d.template_host)));
    }
    false
}

// The children of `parent` before (`after` false) or after `child`.
fn siblings(arena: &RealmArena, parent: NodeId, child: NodeId, after: bool) -> Vec<NodeId> {
    let Some(p) = arena.get(parent) else { return Vec::new() };
    let Some(i) = p.children.iter().position(|&c| c == child) else { return Vec::new() };
    if after { p.children[i + 1..].to_vec() } else { p.children[..i].to_vec() }
}

fn kind(arena: &RealmArena, id: NodeId) -> Option<NodeKind> {
    arena.get(id).map(|n| n.kind)
}

// DOM "ensure pre-insertion validity" of `node` (of node type `node_type`) into `parent` (of `parent_type`) before
// `child` — or, `replace`, the replace algorithm's checks of `node` for `child`. A node with no slot (an Attr) is in no
// tree: no ancestor of anything, refused for its kind, in the steps' order.
fn refusal(
    arena: &RealmArena,
    node: Option<NodeId>,
    node_type: u32,
    parent: NodeId,
    parent_type: u32,
    child: Option<Option<NodeId>>,
    replace: bool,
) -> Option<Refusal> {
    if !matches!(parent_type, DOCUMENT | FRAGMENT | ELEMENT) {
        return Some(Refusal::ParentKind { parent: parent_type });
    }
    if node.is_some_and(|node| host_including_ancestor(arena, node, parent)) {
        return Some(Refusal::Ancestor);
    }
    // (…a child given that is no node of the arena — an Attr — is no child of anything)
    if child.is_some_and(|c| c.is_none_or(|c| arena.parent_of(c) != Some(parent))) {
        return Some(Refusal::NotAChild);
    }
    let child = child.flatten();
    if !matches!(node_type, FRAGMENT | DOCTYPE | ELEMENT | TEXT | CDATA | COMMENT | PI) {
        return Some(Refusal::NodeKind { node: node_type });
    }
    if (matches!(node_type, TEXT | CDATA) && parent_type == DOCUMENT) || (node_type == DOCTYPE && parent_type != DOCUMENT) {
        return Some(Refusal::Placement { node: node_type, parent: parent_type });
    }
    if parent_type != DOCUMENT {
        return None;
    }
    // (…a Document holds at most one element and one doctype, the doctype first; a replacement's old child counts not)
    let kids: &[NodeId] = arena.get(parent).map_or(&[], |p| &p.children);
    let except = if replace { child } else { None };
    let has = |k: NodeKind| kids.iter().any(|&c| Some(c) != except && kind(arena, c) == Some(k));
    // (…a document's children of kind Other are its doctype)
    let (has_element, has_doctype) = (has(NodeKind::Element), has(NodeKind::Other));
    let child_is_doctype = !replace && child.is_some_and(|c| kind(arena, c) == Some(NodeKind::Other));
    let doctype_after = child.is_some_and(|c| siblings(arena, parent, c, true).iter().any(|&s| kind(arena, s) == Some(NodeKind::Other)));
    let element_placement = |has_element: bool| has_element || child_is_doctype || doctype_after;
    match node_type {
        FRAGMENT => {
            let content: Vec<NodeKind> = node.and_then(|n| arena.get(n)).map_or(Vec::new(), |n| n.children.iter().filter_map(|&c| kind(arena, c)).collect());
            let elements = content.iter().filter(|&&k| k == NodeKind::Element).count();
            if elements > 1 || content.contains(&NodeKind::Text) {
                return Some(Refusal::FragmentContent);
            }
            (elements == 1 && element_placement(has_element)).then_some(Refusal::ElementPlacement { node: node_type })
        }
        ELEMENT => element_placement(has_element).then_some(Refusal::ElementPlacement { node: node_type }),
        DOCTYPE => {
            let element_before = match child {
                Some(c) => siblings(arena, parent, c, false).iter().any(|&s| kind(arena, s) == Some(NodeKind::Element)),
                None => has(NodeKind::Element),
            };
            (has_doctype || element_before).then_some(Refusal::DoctypePlacement)
        }
        _ => None,
    }
}

// The checks of DOM "move" (https://dom.spec.whatwg.org/#move, `moveBefore`) of `node` into `parent` before `child` —
// a Document's element child refuses even the node itself.
fn move_refusal(arena: &RealmArena, node: NodeId, node_type: u32, parent: NodeId, parent_type: u32, child: Option<Option<NodeId>>) -> Option<Refusal> {
    if arena.shadow_including_root(node) != arena.shadow_including_root(parent) {
        return Some(Refusal::MoveTree);
    }
    if host_including_ancestor(arena, node, parent) {
        return Some(Refusal::Ancestor);
    }
    if child.is_some_and(|c| c.is_none_or(|c| arena.parent_of(c) != Some(parent))) {
        return Some(Refusal::NotAChild);
    }
    if !matches!(node_type, ELEMENT | TEXT | CDATA | COMMENT | PI) {
        return Some(Refusal::MoveKind { node: node_type });
    }
    if parent_type != DOCUMENT {
        return None;
    }
    if matches!(node_type, TEXT | CDATA) {
        return Some(Refusal::MoveText);
    }
    let another = arena.get(parent).is_some_and(|p| p.children.iter().any(|&c| kind(arena, c) == Some(NodeKind::Element)));
    (node_type == ELEMENT && another).then_some(Refusal::MoveElement)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "checkInsertion", check_insertion);
    crate::dom::register(scope, ns, "changeChildren", change_children_op);
    crate::dom::register(scope, ns, "checkMove", check_move);
    crate::dom::register(scope, ns, "moveChild", move_child_op);
}

// The node type of `node` — an Attr's where it has no slot, the one kind that has none.
fn type_of(arena: &RealmArena, node: Option<NodeId>) -> u32 {
    node.and_then(|n| arena.get(n)).map_or(ATTRIBUTE_NODE, |n| n.node_type())
}
// Why the insertion of `node` (None: an Attr) into `parent` before `child` (None: last) is refused, if it is.
pub(crate) fn insertion_refusal_of(arena: &RealmArena, node: Option<NodeId>, parent: NodeId, child: Option<NodeId>) -> Option<Refusal> {
    refusal(arena, node, type_of(arena, node), parent, type_of(arena, Some(parent)), child.map(Some), false)
}

// __dom.checkInsertion(node, parent, child, replace) -> the first steps of DOM "pre-insert" of the node into the parent
// before `child` (null for none) — or, `replace`, of "replace" `child` with it — each a node's object: its refusal
// thrown (`Refusal`), else the reference child its insertion is before, null for none: `child`, or the replaced child's
// next sibling, or the next sibling of the node itself where that is the node.
fn check_insertion(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let node = crate::node_handle::nid_of(scope, args.get(0));
    let Some(parent) = crate::node_handle::nid_of(scope, args.get(1)) else { return Refusal::ParentKind { parent: ATTRIBUTE_NODE }.throw(scope) };
    let child = (!args.get(2).is_null_or_undefined()).then(|| crate::node_handle::nid_of(scope, args.get(2)));
    let replace = args.get(3).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if let Some(refused) = refusal(arena, node, type_of(arena, node), parent, type_of(arena, Some(parent)), child, replace) {
        return refused.throw(scope);
    }
    let child = child.flatten();
    let mut reference = if replace { child.and_then(|c| arena.sibling(c, 1)) } else { child };
    if reference.is_some() && reference == node {
        reference = reference.and_then(|n| arena.sibling(n, 1));
    }
    rv.set(node_value(scope, reference));
}

// __dom.checkMove(node, parent, child): the checks of DOM "move" of the node into the parent before `child` (null for
// none), each a node's object — its refusal thrown.
fn check_move(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(node), Some(parent)) = (crate::node_handle::nid_of(scope, args.get(0)), crate::node_handle::nid_of(scope, args.get(1))) else {
        return Refusal::MoveTree.throw(scope);
    };
    let child = (!args.get(2).is_null_or_undefined()).then(|| crate::node_handle::nid_of(scope, args.get(2)));
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if let Some(refused) = move_refusal(arena, node, type_of(arena, Some(node)), parent, type_of(arena, Some(parent)), child) {
        refused.throw(scope);
    }
}

// The steps of a change of a parent's children the bindings take in its course, by their index in the `steps` it is
// handed — each called only where there is something for it to do, the commonest change calling none: replace all's
// adopting of its nodes into the parent's node document, after it removed the children (`adopt(parent, nodes)`; the
// other algorithms adopt theirs before the change, the bindings' own first step), a shadow host joining the trees of the
// parent's realm (`shadowHosted(parent)`), the browsing contexts of a removed subtree's frames discarded — their unload
// runs script, which may take more out (`discardFrames(frames)`) — the select a removal asks for a reset
// (`removedFrom(parent, removed, all)`), and a `<source>`'s insertion step (`sourceInserted(node, parent)`). What the
// change ends with past its record — the removed nodes' disconnection, the inserted ones' insertion, connection and
// post-connection steps — the bindings take as it returns (`changeFlags`).
const STEP_ADOPT: u32 = 0;
const STEP_SHADOW_HOSTED: u32 = 1;
const STEP_DISCARD_FRAMES: u32 = 2;
const STEP_REMOVED_FROM: u32 = 3;
const STEP_SOURCE_INSERTED: u32 = 4;

// What a change of children says of itself as it returns, in the flags every realm's bindings read with no call
// (`changeFlags`): whether the parent was connected as it began, whether its insertion was refused — the steps of its own
// removals (a frame's discarding) having left it invalid: its removals stand, and it throws — and whether what it inserted
// asks a select for a reset (validity.rs `affects_selectedness`), which the bindings do once its connection steps ran. An
// engine algorithm's changes say the first and the last of each (`changes_value`).
const CHANGE_CONNECTED: u32 = 1;
const CHANGE_REFUSED: u32 = 1 << 1;
const CHANGE_ASKS_RESET: u32 = 1 << 2;
// …and whether a change of a `<picture>`'s `<source>`s left images owed "update the image data", which the bindings take
// (image_requests.rs `takePictureImages`).
const CHANGE_PICTURE_SOURCES: u32 = 1 << 3;
// …and whether a refused one is a HierarchyRequestError, where a reference child gone from the parent is a NotFoundError.
const CHANGE_MISPLACED: u32 = 1 << 4;

// What `removing` names: no child (an insertion), every child (replace all), or the one.
#[derive(Clone, Copy)]
enum Removing {
    None,
    All,
    Child(NodeId),
}

// Why a change of children throws before it begins (a NotFoundError): the child to remove is none of the parent's.
const REMOVED_NOT_A_CHILD: u32 = 1;

// One step called — undefined as its `this` — or None where it threw, whose exception goes on to the caller, or where
// a node factory threw making its arguments.
fn step(scope: &mut v8::PinScope<'_, '_>, steps: v8::Local<'_, v8::Array>, which: u32, args: &[v8::Local<'_, v8::Value>]) -> Option<()> {
    // (…none with the answers it is handed cut short by a node factory that threw: its exception is what the op ends with)
    if crate::dom::factory_threw(scope) {
        return None;
    }
    let f = v8::Local::<v8::Function>::try_from(steps.get_index(scope, which)?).ok()?;
    let undefined = v8::undefined(scope).into();
    f.call(scope, undefined, args).map(|_| ())
}

// Whether nodes about to go into `parent` are another document's than its node document — DOM "insert" step 7.1's
// adoption with something to do (`adopt`).
pub(crate) fn foreign(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId, nodes: &[NodeId]) -> bool {
    let destination = if realm(scope, cid).get(parent).is_some_and(|p| p.kind == NodeKind::Document) { Some(parent) } else { crate::dom::node_document(scope, parent) };
    nodes.iter().any(|&n| crate::dom::node_document(scope, n) != destination)
}
// …each adopted into it — out of its parent first, the adoption's own removal — by the bindings' step
// (`adopt(parent, nodes)`).
pub(crate) fn adopt(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId, nodes: &[NodeId], steps: v8::Local<'_, v8::Array>) -> Option<()> {
    let parent_object = node_value(scope, Some(parent));
    let list = nodes_value(scope, cid, nodes);
    step(scope, steps, STEP_ADOPT, &[parent_object, list])
}

// A removed subtree's removing steps: its frames' browsing contexts discarded (the bindings'), then the engine's — its
// boxes no longer where anchors placed them (`anchors::removed`), its CSS animations over (`StyleEngine::removed`), a popover hidden, a dialog modal no more, focus, hover and
// the pointer's capture gone with it (dialogs.rs `removing_steps`), in the realm whose tree it left — whose change of an element's state moves
// the settle generation (`note_state_changed`).
fn removing_steps(scope: &mut v8::PinScope<'_, '_>, steps: v8::Local<'_, v8::Array>, node: NodeId, parent: NodeId) -> Option<()> {
    let frames = crate::dom::dom(scope).arena.leaving_elements(node, true);
    let cid = crate::dom::dom(scope).arena.get(node).map(|n| n.realm);
    if !frames.is_empty() {
        let cid = cid.unwrap_or_default();
        let list = nodes_value(scope, cid, &frames);
        step(scope, steps, STEP_DISCARD_FRAMES, &[list])?;
        // (…past what its handlers inserted themselves, which asked)
        crate::dom::dom(scope).arena.frames_discarded = true;
    }
    crate::pointer::removed(scope, node);
    if let Some(cid) = cid {
        let (arena, engine) = crate::dom::arena_and_engine(scope, cid);
        crate::anchors::removed(arena, node);
        arena.unblock_rendering_in(cid, node);
        if let Some(engine) = engine {
            engine.removed(arena, node, arena.timeline_time(cid));
        }
        if arena.removing_steps(node, Some(parent)) {
            arena.note_state_changed();
        }
    }
    Some(())
}

// Why `nodes`, out of every tree by now, can no longer go into `parent` before `child`, a frame having been discarded since
// the last insertion: a `navigateerror` listener of its Navigation, whose navigation that ends, may have put one of them into
// another tree, the parent into one of them or an element into the Document, or taken `child` out. The DOM's text checks
// once, before the removals, and Chrome and Firefox again after them (a node that has a parent again a NotFoundError in
// Chrome, a HierarchyRequestError in Firefox).
pub(crate) fn insertion_undone(arena: &mut RealmArena, nodes: &[NodeId], parent: NodeId, child: Option<NodeId>) -> Option<Refusal> {
    if nodes.is_empty() || !std::mem::take(&mut arena.frames_discarded) {
        return None;
    }
    let taken = |n: NodeId| arena.parent_of(n).is_some().then_some(Refusal::Taken);
    nodes.iter().find_map(|&n| taken(n).or_else(|| insertion_refusal_of(arena, Some(n), parent, child)))
}

// DOM §4.2.3's mutation algorithms — "insert", "remove", "replace", "replace all" — are one change of a parent's
// children, made here: the children `removing` names taken out, and `nodes` (out of any fragment, and adopted into the
// parent's node document — but replace all's, adopted here once the children are out: its insertion's step 6.1)
// inserted before `child` (none: last). One childList record says what it took out and put in. What follows is the
// change's steps: the removed subtrees' removing steps and disconnections, then the inserted ones' insertion steps, the
// parent's children changed steps, and their connection and post-connection steps (a script among them runs there, after
// every insertion step: DOM "insert" steps 7, 9 and 11). The steps of a removal — the adoption's, before this, too — may
// leave the insertion invalid (a frame's discarding): it is refused, the removals standing (`CHANGE_REFUSED`). The removed
// nodes, `REMOVED_NOT_A_CHILD`, or None where a step threw.
fn change_children(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    caller: i32,
    parent: NodeId,
    removing: Removing,
    nodes: &[NodeId],
    node_list: v8::Local<'_, v8::Array>,
    child: Option<NodeId>,
    adopt_all: bool,
    steps: v8::Local<'_, v8::Array>,
) -> Option<Result<Vec<NodeId>, u32>> {
    let renewals = crate::dom::dom(scope).arena.sheet_renewals;
    let connected = realm(scope, cid).is_connected(parent);
    let (removed, siblings) = match removing {
        Removing::None => (Vec::new(), None),
        Removing::All => (crate::dom::take_all(scope, cid, parent), None),
        Removing::Child(r) => {
            let arena = realm(scope, cid);
            if arena.parent_of(r) != Some(parent) {
                return Some(Err(REMOVED_NOT_A_CHILD));
            }
            let siblings = (arena.sibling(r, -1), arena.sibling(r, 1));
            crate::dom::take_out(scope, cid, r);
            (vec![r], Some(siblings))
        }
    };
    for &r in &removed {
        realm(scope, cid).parser_form_owners_removed(r);
        if connected {
            crate::media::left_document(scope, r);
        }
        removing_steps(scope, steps, r, parent)?;
    }
    crate::text_tracks::children_removed(scope, parent, &removed);
    // (…the select the removal asked for a reset, where any, and the options it changed — the bindings tell them — its
    // `<selectedcontent>` following at the next microtask: it shows the removed option's content until then,
    // selectedcontent-insertion-removal)
    if let Some(reconciled) = realm(scope, cid).ask_for_reset(parent, &removed, crate::validity::Asking::Removed) {
        let mut answer = Vec::new();
        crate::selected_content::reconciled_value(scope, cid, &reconciled, &mut answer)?;
        step(scope, steps, STEP_REMOVED_FROM, &answer)?;
    }
    if adopt_all {
        let parent_object = node_value(scope, Some(parent));
        step(scope, steps, STEP_ADOPT, &[parent_object, node_list.into()])?;
    }
    let refused = insertion_undone(realm(scope, cid), nodes, parent, child);
    let added: &[NodeId] = if refused.is_some() { &[] } else { nodes };
    if !added.is_empty() {
        // (…each a node of the parent's realm's trees from now on — one another realm made, with all it holds; and the
        // parent itself, kept in this realm where the realm it was in is gone)
        for n in std::iter::once(parent).chain(added.iter().copied()) {
            let arena = realm(scope, cid);
            if arena.get(n).is_some_and(|d| d.realm != cid) && arena.adopt(n) {
                let parent_object = node_value(scope, Some(parent));
                step(scope, steps, STEP_SHADOW_HOSTED, &[parent_object])?;
            }
        }
        crate::dom::insert_nodes(scope, cid, parent, added, child);
        crate::text_tracks::children_inserted(scope, parent, added);
        let arena = realm(scope, cid);
        let sources: Vec<NodeId> = added.iter().copied().filter(|&n| arena.get(n).is_some_and(|d| d.is_html_named("source"))).collect();
        for n in sources {
            let node = node_value(scope, Some(n));
            if crate::dom::factory_threw(scope) {
                return None;
            }
            let parent_object = node_value(scope, Some(parent));
            step(scope, steps, STEP_SOURCE_INSERTED, &[node, parent_object])?;
        }
    }
    if (!removed.is_empty() || !added.is_empty()) && !record_child_list(scope, caller, parent, added, &removed, siblings, Some(renewals)) {
        return None;
    }
    let arena = realm(scope, cid);
    let asks = arena.affects_selectedness(parent, added);
    arena.owe_images_of_change(parent, added, &removed, siblings.and_then(|(_, next)| next));
    let flags = (if connected { CHANGE_CONNECTED } else { 0 })
        | refused.map_or(0, |refusal| if refusal == Refusal::NotAChild { CHANGE_REFUSED } else { CHANGE_REFUSED | CHANGE_MISPLACED })
        | (if asks { CHANGE_ASKS_RESET } else { 0 })
        | (if arena.picture_images_owed.is_empty() { 0 } else { CHANGE_PICTURE_SOURCES });
    crate::dom::dom(scope).arena.change_flags.set(flags);
    Some(Ok(removed))
}

// A change of children one of the engine's own algorithms made (range_contents.rs, `normalize`), which the bindings
// finish as its op returns, in order (`changeFinished`): the parent, the nodes it added and removed, and whether the
// parent was connected as it began.
pub(crate) type Change = (NodeId, Vec<NodeId>, Vec<NodeId>, bool);
// …made by `change_children` — with none added where it refused them (`insertion_undone`)…
fn changed(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, parent: NodeId, removing: Removing, nodes: &[NodeId], child: Option<NodeId>, steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    let connected = realm(scope, cid).is_connected(parent);
    let empty = v8::Array::new(scope, 0);
    let removed = change_children(scope, cid, caller, parent, removing, nodes, empty, child, false, steps)?.ok()?;
    let flags = crate::dom::dom(scope).arena.change_flags.get();
    let added = if flags & CHANGE_REFUSED != 0 { Vec::new() } else { nodes.to_vec() };
    Some((parent, added, removed, connected))
}
// …`nodes` inserted into `parent` before `child` (none: last)…
pub(crate) fn insert(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, parent: NodeId, nodes: &[NodeId], child: Option<NodeId>, steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    changed(scope, cid, caller, parent, Removing::None, nodes, child, steps)
}
// …`node` taken out of its parent…
pub(crate) fn remove(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, node: NodeId, steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    let parent = realm(scope, cid).parent_of(node)?;
    changed(scope, cid, caller, parent, Removing::Child(node), &[], None, steps)
}
// …`old` replaced by `new`, nodes in no tree, in one change…
pub(crate) fn replace(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, old: NodeId, new: &[NodeId], steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    let arena = realm(scope, cid);
    let (parent, next) = (arena.parent_of(old)?, arena.sibling(old, 1));
    changed(scope, cid, caller, parent, Removing::Child(old), new, next, steps)
}
// …every child of `parent` taken out…
pub(crate) fn remove_all(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, parent: NodeId, steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    changed(scope, cid, caller, parent, Removing::All, &[], None, steps)
}
// …and every child of `parent` replaced by `nodes`, nodes in no tree of its node document (DOM "replace all")…
pub(crate) fn replace_all(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, parent: NodeId, nodes: &[NodeId], steps: v8::Local<'_, v8::Array>) -> Option<Change> {
    changed(scope, cid, caller, parent, Removing::All, nodes, None, steps)
}
// …and the changes as the page has them: their count, then each `[parent, added, removed, flags]` (`CHANGE_*`) — cut short where
// a node factory threw (`factory_threw`, which the caller asks).
pub(crate) fn changes_value<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, changes: &[Change]) -> Vec<v8::Local<'s, v8::Value>> {
    let mut out: Vec<v8::Local<'s, v8::Value>> = vec![v8::Integer::new_from_unsigned(scope, changes.len() as u32).into()];
    for (parent, added, removed, connected) in changes {
        out.push(node_value(scope, Some(*parent)));
        for nodes in [added, removed] {
            if crate::dom::factory_threw(scope) {
                return out;
            }
            out.push(nodes_value(scope, cid, nodes));
        }
        if crate::dom::factory_threw(scope) {
            return out;
        }
        let arena = realm(scope, cid);
        let asks = arena.affects_selectedness(*parent, added);
        let flags = (if *connected { CHANGE_CONNECTED } else { 0 })
            | (if asks { CHANGE_ASKS_RESET } else { 0 })
            | (if arena.picture_images_owed.is_empty() { 0 } else { CHANGE_PICTURE_SOURCES });
        out.push(v8::Integer::new_from_unsigned(scope, flags).into());
    }
    out
}

// __dom.changeChildren(parentNid, removing, nodes, childNid, adoptAll, steps, callerRealm) -> the removed nodes (as
// `nodes_value` answers; undefined for none), or `REMOVED_NOT_A_CHILD`: `change_children`, `removing` -1 for no child,
// -2 for every child, else the child's nid; `nodes` the nodes to insert; `childNid` -1 for none; `adoptAll` whether
// replace all's nodes are to be adopted (the bindings know where none is: each already a parentless node of the parent's
// document); `steps` the bindings' steps, by index (`STEP_*`); `callerRealm` the realm whose code made the change, whose
// generations its record moves. Whether the parent was connected, and whether the change was refused, in `changeFlags` —
// cleared first, where the change throws before it begins.
fn change_children_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    crate::dom::dom(scope).arena.change_flags.set(0);
    let Some(parent) = nid_arg(scope, &args, 0) else { return };
    let removing = match args.get(1).integer_value(scope) {
        Some(-1) => Removing::None,
        Some(-2) => Removing::All,
        _ => match nid_arg(scope, &args, 1) {
            Some(r) => Removing::Child(r),
            None => return,
        },
    };
    let (Ok(node_list), Ok(steps)) = (v8::Local::<v8::Array>::try_from(args.get(2)), v8::Local::<v8::Array>::try_from(args.get(5))) else { return };
    let mut nodes = Vec::with_capacity(node_list.length() as usize);
    for i in 0..node_list.length() {
        let Some(node) = node_list.get_index(scope, i) else { return };
        // (…a node with no slot is none the engine holds: nothing to insert)
        let Some(nid) = crate::node_handle::nid_of(scope, node) else { return };
        nodes.push(nid);
    }
    let child = nid_arg(scope, &args, 3);
    let adopt_all = matches!(removing, Removing::All) && !nodes.is_empty() && args.get(4).is_true();
    let cid = realm_id(scope);
    let caller = args.get(6).int32_value(scope).unwrap_or(cid);
    match change_children(scope, cid, caller, parent, removing, &nodes, node_list, child, adopt_all, steps) {
        Some(Ok(removed)) => {
            if !removed.is_empty() {
                let list = nodes_value(scope, cid, &removed);
                rv.set(list);
            }
        }
        Some(Err(refusal)) => rv.set_uint32(refusal),
        None => {}
    }
}

// DOM "move" (`moveBefore`) of `node` into `parent` before `child` (none: last) — the checks passed — as its edges and
// the engine's moving steps go: out of its old parent and into the new one with the live ranges' and NodeIterators'
// steps of each, the scroll offsets in it kept and the sheets of its `<link>`s (it stays connected: none of the bindings' removing or insertion steps
// — the engine's radio group and registry steps of an insertion run, as Chrome's do: a checked radio moved into
// another group unchecks the rest of it), recorded as a removal from the old parent and an insertion into the new one;
// a form the parser gave a control in it no longer its owner where they are no longer in the same tree (HTML's moving
// steps); and the focused or hovered element moved with it — the old ancestors' `:focus-within` / `:hover` ending and
// the new ones' beginning, a flip of state no setter sees (`note_state_changed`). The parent it left — None where a
// node factory threw making its records.
fn move_child(scope: &mut v8::PinScope<'_, '_>, cid: i32, caller: i32, parent: NodeId, node: NodeId, child: Option<NodeId>) -> Option<Option<NodeId>> {
    let renewals = crate::dom::dom(scope).arena.sheet_renewals;
    let arena = realm(scope, cid);
    // (…"if child is node, set child to node's next sibling": a move before itself is none)
    let child = if child == Some(node) { arena.sibling(node, 1) } else { child };
    let old = arena.parent_of(node);
    let (previous, next) = (arena.sibling(node, -1), arena.sibling(node, 1));
    let scrolls = arena.scrolls_in(node);
    arena.moving = true;
    if old.is_some() {
        crate::dom::take_out(scope, cid, node);
    }
    crate::dom::insert_nodes(scope, cid, parent, &[node], child);
    let arena = realm(scope, cid);
    arena.moving = false;
    arena.scrolls_kept(scrolls);
    if old != Some(parent) {
        if let Some(old) = old {
            crate::text_tracks::children_removed(scope, old, &[node]);
        }
        crate::text_tracks::children_inserted(scope, parent, &[node]);
    }
    // (…a removal from the old parent and an insertion into the new one, to an observer)
    if old.is_some_and(|old| !record_child_list(scope, caller, old, &[], &[node], Some((previous, next)), None)) {
        return None;
    }
    if !record_child_list(scope, caller, parent, &[node], &[], None, Some(renewals)) {
        return None;
    }
    let arena = realm(scope, cid);
    // (…a move of an `<img>` or a `<source>`, into a `<picture>`, out of one or within it, as its removal and its insertion:
    // Chrome 159 and Firefox 162, HTML's moving steps those of an `<img>` or a `<source>` moved out alone)
    if let Some(old) = old {
        arena.owe_images_of_change(old, &[], &[node], next);
    }
    arena.owe_images_of_change(parent, &[node], &[], None);
    arena.parser_form_owners_removed(node);
    let carried = |id: Option<NodeId>| id.is_some_and(|f| arena.shadow_including_ancestor(node, f));
    if old != Some(parent) && (carried(arena.focus) || carried(arena.hover) || carried(arena.active)) {
        arena.note_state_changed();
    }
    Some(old)
}

// __dom.moveChild(nodeNid, parentNid, childNid, callerRealm) -> the parent the node left (`move_child`; null for none);
// `childNid` -1 for none, `callerRealm` the realm whose code moved it, whose generations its records move.
fn move_child_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(node), Some(parent)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    let child = nid_arg(scope, &args, 2);
    let cid = realm_id(scope);
    let caller = args.get(3).int32_value(scope).unwrap_or(cid);
    // (…nothing past a node factory that threw making its records: its exception is what the op ends with)
    let Some(old) = move_child(scope, cid, caller, parent, node, child) else { return };
    // (…into an inert or a hidden subtree: a focused descendant loses the focus)
    crate::focus_update::changed_around(scope, node);
    // (…a frame moved into a shadow tree is none of its window's any more, one moved out of it is)
    crate::window_indices::reflect(scope, node);
    rv.set(node_value(scope, old));
}

// Whether node `id`, put in, taken out or its children changed, may lay something out: not a comment, nor an element HTML's sheet
// hides wherever it is, unless the page's shows it.
fn lays_out(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_none_or(|node| {
        let hidden = || ["style", "script", "link", "meta", "title", "template"].iter().any(|name| node.is_html_named(name));
        node.kind != NodeKind::Comment && (!hidden() || crate::geometry::has_box(arena, id))
    })
}
// DOM "queue a tree mutation record" for a change of `target`'s children — `added` put in, `removed` taken out, the
// siblings either side (`siblings`; for an insertion alone, those of the nodes it put in where they still are) — and what
// moves with it: the target realm's layout marks (the target, its subtree where it is an element or a shadow root — what
// the selectors read of a child list, positions, `:empty`, a `:has()` above — and each node put in with its subtree,
// measured where it is now); the calling realm's settle, tree and nodes generations and the observations a
// change schedules; and, where the change gave a sheet owner a new sheet (the count `renewals` was at as it began), the
// cascade — the version too on a page with shadow trees, whose sheets are handed to the style engine by it. False where
// a node factory threw making the record's answers (none queued): the caller goes no further, its exception what the op
// ends with.
pub(crate) fn record_child_list(
    scope: &mut v8::PinScope<'_, '_>,
    caller: i32,
    target: NodeId,
    added: &[NodeId],
    removed: &[NodeId],
    siblings: Option<(Option<NodeId>, Option<NodeId>)>,
    renewals: Option<u32>,
) -> bool {
    let Some(cid) = crate::dom::dom(scope).arena.get(target).map(|n| n.realm) else { return true };
    let arena = realm(scope, cid);
    arena.note_children_change(target, added, removed, siblings);
    if lays_out(arena, target) && added.iter().chain(removed).any(|&n| lays_out(arena, n)) {
        arena.note_felt();
    }
    let generations = &arena.generations;
    generations.bump(GEN_DIRTY);
    if arena.get(target).is_some_and(|n| n.kind == NodeKind::Element || n.host.is_some()) {
        generations.bump(GEN_SUBTREE_MARKS);
    }
    for _ in added {
        generations.bump(GEN_SUBTREE_MARKS);
        generations.bump(GEN_DIRTY);
    }
    // (…the calling realm's generations, and the target's, where its code is another's: what a memo of the tree's realm
    // keys on moves with the tree)
    for moved in [caller, cid].into_iter().take(if caller == cid { 1 } else { 2 }) {
        let generations = &realm(scope, moved).generations;
        for which in [GEN_SETTLE, GEN_TREE, GEN_NODES] {
            generations.bump(which);
        }
        crate::dom::dom(scope).arena.observers.note_observations(moved);
    }
    if renewals.is_some_and(|r| r != crate::dom::dom(scope).arena.sheet_renewals) {
        // (…the walk to the target's root only here, where a sheet came or went: never on the commonest change)
        let arena = realm(scope, cid);
        let (in_shadow, shadow_hosts) = (arena.get(arena.root_of(target)).is_some_and(|r| r.host.is_some()), arena.shadow_hosts);
        let dom = crate::dom::dom(scope);
        dom.arena.stale_cascade(cid, in_shadow);
        if shadow_hosts {
            dom.arena.stale_cascade(cid, true);
        }
    }
    // (…the record's arrays made only where an observer is to have it)
    if !crate::mutation_observers::observed(realm(scope, cid), target, &crate::mutation_observers::Change::ChildList) {
        return true;
    }
    let (previous, next) = siblings.unwrap_or_else(|| {
        let arena = realm(scope, cid);
        let still = |n: &NodeId| arena.parent_of(*n) == Some(target);
        (added.first().filter(|n| still(n)).and_then(|&n| arena.sibling(n, -1)), added.last().filter(|n| still(n)).and_then(|&n| arena.sibling(n, 1)))
    });
    // (…each answer made, and no record past a node factory that threw: its exception is what the op ends with)
    let target_object = node_value(scope, Some(target));
    let mut answers = [target_object; 4];
    for (k, nodes) in [added, removed].into_iter().enumerate() {
        if crate::dom::factory_threw(scope) {
            return false;
        }
        answers[k] = nodes_value(scope, cid, nodes);
    }
    for (k, node) in [previous, next].into_iter().enumerate() {
        if crate::dom::factory_threw(scope) {
            return false;
        }
        answers[2 + k] = node_value(scope, node);
    }
    if crate::dom::factory_threw(scope) {
        return false;
    }
    let [added, removed, previous, next] = answers;
    let kind = v8::Integer::new(scope, 0).into();
    let null: v8::Local<'_, v8::Value> = v8::null(scope).into();
    let fields = [kind, target_object, added, removed, previous, next, null, null, null];
    crate::mutation_observers::queue_record(scope, cid, target, &fields);
    true
}

