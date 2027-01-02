// DOM §5.5's "clone the contents" and "extract" of a range, and its deletion — the engine's whole: the character data
// at its ends sliced (a copy of the part inside, the data cut), the partially contained children copied shallow and
// filled with what of them it holds, the contained children copied deep, moved into the fragment or removed. Every
// change of children is the engine's change (mutation.rs `change_children`: its record, the live ranges' steps, the
// bindings' steps in its course), every cut its "replace data" (character_data.rs), every copy its clone
// (cloning.rs). What each change ends with — the bindings' disconnections, insertion steps, connections — they take as
// the op returns, in order, with the copies' own cloning steps; the range's new point is theirs to set.

use crate::cloning::{clone_into, BindingsSteps};
use crate::dom::{realm, NodeData, NodeId, NodeKind, RealmArena};
use crate::mutation::{Change, Refusal};
use crate::node_handle::NodeHandle;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "processRangeContents", process_range_contents);
    crate::dom::register(scope, ns, "rangeInsertNode", range_insert_node);
    crate::dom::register(scope, ns, "rangeSurroundContents", range_surround_contents);
}

// What is made of the contents: a copy (`CLONE`), the contents moved into a fragment (`EXTRACT`), or nothing
// (`DELETE`).
const CLONE: u32 = 0;
const EXTRACT: u32 = 1;
const DELETE: u32 = 2;

// Why it throws, before anything changed: a doctype among the contents a clone or an extraction would take.
fn throw_doctype(scope: &mut v8::PinScope<'_, '_>) {
    crate::clone::throw_named(scope, "HierarchyRequestError", "A range containing a doctype cannot be cloned or extracted.");
}

// One run of the algorithm: the realm it runs in, the one whose code asked and the one what it makes is of — the node
// document's (`maker_of`: Chrome) — what it makes, the node document of what it makes, the bindings' steps of a change of
// children, and what it hands back — the changes made, in order, for the bindings to finish, and the copies whose cloning
// steps are the bindings' too.
struct Run<'s> {
    cid: i32,
    caller: i32,
    maker: i32,
    mode: u32,
    doc: Option<v8::Local<'s, v8::Object>>,
    steps: v8::Local<'s, v8::Array>,
    held: Vec<v8::cppgc::Persistent<NodeHandle>>,
    changes: Vec<Change>,
    bindings: BindingsSteps,
    // Whether it cut any data (a change of children is in `changes`).
    cut_any: bool,
}

// The realm the document `doc`'s object is of, realm `cid` for none.
fn maker_in(scope: &mut v8::PinScope<'_, '_>, doc: Option<v8::Local<'_, v8::Object>>, cid: i32) -> i32 {
    let doc = doc.and_then(|d| crate::node_handle::nid_of(scope, d.into()));
    doc.and_then(|d| crate::node_handle::maker_of(scope, d)).unwrap_or(cid)
}

// What a run has left to do, the last first: a list of its own, as a partially contained child nests deeper than the
// stack goes.
enum Work {
    // The contents from a point to another, into a fragment or a partially contained child's copy (none for a
    // deletion)…
    Contents { start: (NodeId, u32), end: (NodeId, u32), frag: Option<NodeId> },
    // …after its first partially contained child, the contained ones…
    Contained { children: Vec<NodeId>, frag: Option<NodeId> },
    // …and the last partially contained one.
    Last { child: NodeId, end: (NodeId, u32), frag: Option<NodeId> },
}

// DOM's length of a node (§4.2): its data's for character data, its children's count for any other — a doctype's, none.
pub(crate) fn node_length(arena: &RealmArena, n: NodeId) -> u32 {
    arena.get(n).map_or(0, |d| if is_character_data(arena, n) { d.data.len() } else { d.children.len() }) as u32
}
// What a boundary point no range may have is (DOM §5.5 "set the start or end", and the Selection API's collapse, extend
// and setBaseAndExtent): a doctype's (InvalidNodeTypeError), or one past its node's length (IndexSizeError) — None for
// a point it may.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PointError {
    Doctype,
    PastLength,
}
pub(crate) fn point_error(arena: &RealmArena, nid: NodeId, offset: u32) -> Option<PointError> {
    if arena.get(nid).is_some_and(|n| n.node_type() == crate::dom::DOCUMENT_TYPE_NODE) {
        return Some(PointError::Doctype);
    }
    (offset > node_length(arena, nid)).then_some(PointError::PastLength)
}
fn is_character_data(arena: &RealmArena, n: NodeId) -> bool {
    arena.get(n).is_some_and(|d| matches!(d.kind, NodeKind::Text | NodeKind::Comment | NodeKind::ProcessingInstruction))
}

impl<'s> Run<'s> {
    // A new fragment, in the node document of what the run makes.
    fn fragment(&mut self, scope: &mut v8::PinScope<'s, '_>) -> NodeId {
        let id = realm(scope, self.cid).create(NodeData::of_kind(NodeKind::Fragment, Vec::new()), None);
        self.held.push(crate::node_handle::bare(scope, id, self.doc, self.maker));
        id
    }
    // `nodes` appended to `parent`, each taken out of the parent it has first (DOM "insert" step 6's adoption: a
    // removal of its own).
    fn append(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: NodeId, nodes: &[NodeId]) -> Option<()> {
        for &n in nodes {
            if realm(scope, self.cid).parent_of(n).is_some() {
                self.remove(scope, n)?;
            }
        }
        let change = crate::mutation::insert(scope, self.cid, self.caller, parent, nodes, None, self.steps)?;
        self.changes.push(change);
        Some(())
    }
    // `node` taken out of its parent — none where something before took it out already (a frame's unload among the
    // removals: removing a node with no parent does nothing).
    fn remove(&mut self, scope: &mut v8::PinScope<'s, '_>, node: NodeId) -> Option<()> {
        if realm(scope, self.cid).parent_of(node).is_none() {
            return Some(());
        }
        let change = crate::mutation::remove(scope, self.cid, self.caller, node, self.steps)?;
        self.changes.push(change);
        Some(())
    }
    // A copy of `src` (its descendants with it, `deep`).
    fn copy(&mut self, scope: &mut v8::PinScope<'s, '_>, src: NodeId, deep: bool) -> Option<NodeId> {
        clone_into(scope, self.cid, self.maker, src, None, if deep { crate::cloning::Depth::Whole } else { crate::cloning::Depth::Alone }, self.doc, &mut self.held, &mut self.bindings)
    }
    // A copy of the character data `node` holding its data from `from` to `to`.
    fn slice(&mut self, scope: &mut v8::PinScope<'s, '_>, node: NodeId, from: u32, to: u32) -> Option<NodeId> {
        let copy = self.copy(scope, node, false)?;
        let arena = realm(scope, self.cid);
        let data = arena.get(node)?.data.get(from as usize..to as usize)?.to_vec();
        arena.get_mut_quietly(copy)?.data = data;
        arena.note_marker(copy);
        Some(copy)
    }
    // `count` units of `node`'s data from `offset` cut.
    fn cut(&mut self, scope: &mut v8::PinScope<'s, '_>, node: NodeId, offset: u32, count: u32) -> Option<()> {
        let object = crate::dom::node_value(scope, Some(node));
        if crate::dom::factory_threw(scope) {
            return None;
        }
        let none = v8::String::empty(scope);
        self.cut_any |= count > 0;
        crate::character_data::replace_data(scope, self.caller, node, object, offset as usize, count as usize, none).ok()
    }

    // The contents from (`sc`, `so`) to (`ec`, `eo`), copied or moved into `frag` (none for a deletion) or deleted —
    // and where a range over them collapses to where not to its start, its first partially contained child's after.
    fn process(&mut self, scope: &mut v8::PinScope<'s, '_>, sc: NodeId, so: u32, ec: NodeId, eo: u32, frag: Option<NodeId>) -> Option<Option<(NodeId, u32)>> {
        let mut work = Vec::new();
        let collapse = self.contents(scope, &mut work, (sc, so), (ec, eo), frag)?;
        while let Some(next) = work.pop() {
            match next {
                Work::Contents { start, end, frag } => {
                    self.contents(scope, &mut work, start, end, frag)?;
                }
                // (…copied, moved, or removed)
                Work::Contained { children, frag } => {
                    for child in children {
                        match frag {
                            Some(frag) if self.mode == CLONE => {
                                let copy = self.copy(scope, child, true)?;
                                self.append(scope, frag, &[copy])?;
                            }
                            Some(frag) => self.append(scope, frag, &[child])?,
                            None => self.remove(scope, child)?,
                        }
                    }
                }
                // (…the end node's slice to its offset, or a copy holding what of it the range holds)
                Work::Last { child, end: (ec, eo), frag } => {
                    if is_character_data(realm(scope, self.cid), child) {
                        self.take_data(scope, ec, 0, eo, frag)?;
                    } else {
                        self.partial(scope, &mut work, child, (child, 0), (ec, eo), frag)?;
                    }
                }
            }
        }
        Some(collapse)
    }
    // `process`'s first step, what follows it left in `work`.
    fn contents(&mut self, scope: &mut v8::PinScope<'s, '_>, work: &mut Vec<Work>, start: (NodeId, u32), end: (NodeId, u32), frag: Option<NodeId>) -> Option<Option<(NodeId, u32)>> {
        if start == end {
            return Some(None);
        }
        let ((sc, so), (ec, eo)) = (start, end);
        // (…the one character data node it is inside: its slice)
        if sc == ec && is_character_data(realm(scope, self.cid), sc) {
            self.take_data(scope, sc, so, eo, frag)?;
            return Some(None);
        }
        let (common, first, last, contained, _) = crate::ranges::contents_plan(realm(scope, self.cid), sc, so, ec, eo);
        let kids = &realm(scope, self.cid).get(common)?.children;
        let (first_pc, last_pc) = (first.and_then(|i| kids.get(i).copied()), last.and_then(|i| kids.get(i).copied()));
        let children = kids.get(contained).unwrap_or(&[]).to_vec();
        work.extend(last_pc.map(|child| Work::Last { child, end, frag }));
        work.push(Work::Contained { children, frag });
        // (…the first partially contained child: the start node's slice from its offset, or a copy holding what of it
        // the range holds)
        if let Some(pc) = first_pc {
            let arena = realm(scope, self.cid);
            if is_character_data(arena, pc) {
                let length = node_length(arena, sc);
                self.take_data(scope, sc, so, length, frag)?;
            } else {
                let length = node_length(arena, pc);
                self.partial(scope, work, pc, start, (pc, length), frag)?;
            }
        }
        Some(first.map(|i| (common, i as u32 + 1)))
    }
    // The character data `node`'s from `from` to `to`: a copy holding it in `frag`, and — but for a clone — cut.
    fn take_data(&mut self, scope: &mut v8::PinScope<'s, '_>, node: NodeId, from: u32, to: u32, frag: Option<NodeId>) -> Option<()> {
        if let Some(frag) = frag {
            let slice = self.slice(scope, node, from, to)?;
            self.append(scope, frag, &[slice])?;
        }
        if self.mode != CLONE {
            self.cut(scope, node, from, to - from)?;
        }
        Some(())
    }
    // A partially contained child `child`: a shallow copy of it in `frag`, to hold what of it the range holds (from
    // `start` to `end`) — or, for a deletion, that deleted. What it holds goes straight into the copy, where DOM gathers
    // it in a fragment of its own and appends that once it is done: a move of a subtree no script has seen, from one
    // node no script has seen into another, which walks every node of it — a level at a time, as deep as the point
    // nests. No script runs while the contents move to tell the two apart (a removed frame fires no unload: dom-nodes.js
    // `tearDown`).
    fn partial(&mut self, scope: &mut v8::PinScope<'s, '_>, work: &mut Vec<Work>, child: NodeId, start: (NodeId, u32), end: (NodeId, u32), frag: Option<NodeId>) -> Option<()> {
        let into = match frag {
            Some(frag) => {
                let copy = self.copy(scope, child, false)?;
                self.append(scope, frag, &[copy])?;
                Some(copy)
            }
            None => None,
        };
        work.push(Work::Contents { start, end, frag: into });
        Some(())
    }
}

// __dom.processRangeContents(startNode, startOffset, endNode, endOffset, mode, steps) -> [fragment, collapseNode,
// collapseOffset, changes, …], or undefined where it threw — a doctype contained (`throw_doctype`), or making the
// answer: the contents cloned (`mode` 0), extracted (1) or deleted (2) — the fragment null for a deletion, the collapse
// point null where the range collapses to its start; then the count of changes and each one as `[parent, added,
// removed, flags]`, for the bindings to finish in order; then the copies whose cloning steps are the bindings' too, as
// `cloneTree` answers them.
fn process_range_contents(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(sc), Some(ec)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let (so, eo) = (args.get(1).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0));
    let mode = args.get(4).uint32_value(scope).unwrap_or(DELETE);
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(5)) else { return };
    let caller = crate::dom::realm_id(scope);
    let Some(cid) = crate::dom::dom(scope).arena.get(sc).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let arena = realm(scope, cid);
    if mode != DELETE && !(sc == ec && (so == eo || is_character_data(arena, sc))) && crate::ranges::contents_plan(arena, sc, so, ec, eo).4 {
        return throw_doctype(scope);
    }
    // (…what it makes, in the start node's node document — or the start node's, a document)
    let start = crate::dom::node_value(scope, Some(sc));
    if crate::dom::factory_threw(scope) {
        return;
    }
    let doc = match crate::dom::dom(scope).arena.get(sc).map(|n| n.kind) {
        Some(NodeKind::Document) => v8::Local::<v8::Object>::try_from(start).ok(),
        _ => crate::editing::document_of(scope, sc),
    };
    // (…the steps re-rooted in this scope, as the run's other handles are)
    let steps = v8::Local::new(scope, steps);
    let maker = maker_in(scope, doc, cid);
    let mut run = Run { cid, caller, maker, mode, doc, steps, held: Vec::new(), changes: Vec::new(), bindings: Vec::new(), cut_any: false };
    let frag = (mode != DELETE).then(|| run.fragment(scope));
    // (…what changed handed back whatever stopped it — a cut a script's steps had made impossible: the changes made are
    // the bindings' to finish, and the range collapses to its start)
    let collapse = run.process(scope, sc, so, ec, eo, frag).flatten();
    // (…each answer made, and none past a node factory that threw: its exception is what the op ends with)
    let mut out: Vec<v8::Local<'_, v8::Value>> = vec![crate::dom::node_value(scope, frag)];
    if crate::dom::factory_threw(scope) {
        return;
    }
    match collapse {
        Some((node, offset)) => {
            out.push(crate::dom::node_value(scope, Some(node)));
            if crate::dom::factory_threw(scope) {
                return;
            }
            out.push(v8::Integer::new_from_unsigned(scope, offset).into());
        }
        None => {
            let null: v8::Local<'_, v8::Value> = v8::null(scope).into();
            out.extend([null, null]);
        }
    }
    let changes = crate::mutation::changes_value(scope, cid, &run.changes);
    if crate::dom::factory_threw(scope) {
        return;
    }
    out.extend(changes);
    let triples = crate::cloning::bindings_value(scope, cid, &run.bindings);
    if crate::dom::factory_threw(scope) {
        return;
    }
    out.extend(triples);
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// A deletion of the contents from (`sc`, `so`) to (`ec`, `eo`) — an editing command's (editing_delete.rs) — by realm
// `caller`'s code: the changes it made, for the bindings to finish, and whether it deleted anything at all (data cut or
// a node removed); None where something stopped it (a node factory that threw, a step that threw), the changes it made
// before then lost with the op's exception.
#[allow(clippy::too_many_arguments)]
pub(crate) fn delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    cid: i32,
    caller: i32,
    steps: v8::Local<'s, v8::Array>,
    sc: NodeId,
    so: u32,
    ec: NodeId,
    eo: u32,
) -> Option<(Vec<Change>, bool)> {
    let mut run = Run { cid, caller, maker: cid, mode: DELETE, doc: None, steps, held: Vec::new(), changes: Vec::new(), bindings: Vec::new(), cut_any: false };
    run.process(scope, sc, so, ec, eo, None)?;
    let any = run.cut_any || !run.changes.is_empty();
    Some((run.changes, any))
}

// Why Range `insertNode` or `surroundContents` stops: the insertion refused, or a step threw — its exception the op's.
enum Stop {
    Refused(Refusal),
    Threw,
}

// __dom.rangeInsertNode(range, node, steps) -> [refusal, parent, end, changes…] — the changes made, as `[parent, added, removed, flags]`,
// for the bindings to finish in order (mutation.rs `changes_value`), and why the insertion was refused (mutation.rs
// `Refusal`), theirs to throw then, or null; and the point after what went in, a collapsed range's end once what they finish has
// run its scripts: Range `insertNode(node)` (DOM §5.5). `steps` the bindings' steps of a change of children (mutation.rs
// `change_children`).
fn range_insert_node(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let range = args.get(0);
    let node = crate::node_handle::nid_of(scope, args.get(1));
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let cid = crate::dom::realm_id(scope);
    let mut changes = Vec::new();
    let inserted = insert_node(scope, cid, range, node, steps, &mut changes);
    let Some(answer) = insertion_value(scope, inserted) else { return };
    let mut out = answer.to_vec();
    out.extend(crate::mutation::changes_value(scope, cid, &changes));
    if crate::dom::factory_threw(scope) {
        return;
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
// …what the bindings are told of the insertion: its refusal, then the parent and the offset there after what went in.
fn insertion_value<'s>(scope: &mut v8::PinScope<'s, '_>, inserted: Result<(NodeId, u32), Stop>) -> Option<[v8::Local<'s, v8::Value>; 3]> {
    let null = v8::null(scope).into();
    match inserted {
        Ok((parent, end)) => Some([null, object_of(scope, parent).ok()?.into(), v8::Integer::new_from_unsigned(scope, end).into()]),
        Err(Stop::Refused(refusal)) => Some([refusal.exception(scope)?, null, null]),
        Err(Stop::Threw) => None,
    }
}
// …the node (None: an Attr) inserted at the range's start — before the second half of a Text start node split at its
// offset, else before the start node's child at it — out of its parent first, a fragment's children in its place, each
// adopted into the parent's node document; the parent, and the offset there after what went in. The changes it made in
// `changes`; a refusal comes before any, but that of a node whose own removal left it nowhere to go.
fn insert_node(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    range: v8::Local<'_, v8::Value>,
    node: Option<NodeId>,
    steps: v8::Local<'_, v8::Array>,
    changes: &mut Vec<Change>,
) -> Result<(NodeId, u32), Stop> {
    let Some([(sc, so), _]) = crate::ranges::points(scope, range) else { return Err(Stop::Threw) };
    let arena = realm(scope, cid);
    let Some(start) = arena.get(sc) else { return Err(Stop::Threw) };
    // (…a Text start node, for insertNode's purposes, a Text or a CDATASection node: both split at the offset)
    let start_is_text = start.kind == NodeKind::Text;
    if matches!(start.kind, NodeKind::Comment | NodeKind::ProcessingInstruction)
        || (start_is_text && start.parent.is_none())
        || node.is_some_and(|n| arena.is_inclusive_ancestor(n, sc))
    {
        return Err(Stop::Refused(Refusal::RangeStart));
    }
    let mut reference = if start_is_text { Some(sc) } else { start.children.get(so as usize).copied() };
    let Some(parent) = reference.map_or(Some(sc), |r| arena.parent_of(r)) else { return Err(Stop::Threw) };
    // (…the insertion validated before anything changes: an invalid node — a Document — refused without a split)
    if let Some(refusal) = crate::mutation::insertion_refusal_of(arena, node, parent, reference) {
        return Err(Stop::Refused(refusal));
    }
    let Some(node) = node else { return Err(Stop::Threw) };
    if start_is_text {
        let start_object = crate::ranges::container(scope, range, 0).ok_or(Stop::Threw)?;
        let (tail, split) = crate::character_data::split_text(scope, cid, sc, start_object.into(), so as usize, steps).ok_or(Stop::Threw)?;
        changes.extend(split);
        reference = Some(tail);
    }
    if reference == Some(node) {
        reference = realm(scope, cid).sibling(node, 1);
    }
    // (…out of its parent — by its adoption, where it is another document's: its disconnection before its adoption, as
    // their reactions are enqueued)
    let foreign = crate::mutation::foreign(scope, cid, parent, &[node]);
    if !foreign && realm(scope, cid).parent_of(node).is_some() {
        changes.push(crate::mutation::remove(scope, cid, cid, node, steps).ok_or(Stop::Threw)?);
    }
    let arena = realm(scope, cid);
    let fragment = arena.get(node).is_some_and(|n| n.kind == NodeKind::Fragment);
    let nodes = if fragment { arena.get(node).map_or_else(Vec::new, |n| n.children.to_vec()) } else { vec![node] };
    if fragment && !nodes.is_empty() {
        changes.push(crate::mutation::remove_all(scope, cid, cid, node, steps).ok_or(Stop::Threw)?);
    }
    if !nodes.is_empty() {
        if foreign {
            crate::mutation::adopt(scope, cid, parent, &nodes, steps).ok_or(Stop::Threw)?;
        }
        // (…validated again, as DOM's "pre-insert" does here, after what its own removal ran)
        if let Some(refusal) = crate::mutation::insertion_undone(realm(scope, cid), &nodes, parent, reference) {
            return Err(Stop::Refused(refusal));
        }
    }
    let arena = realm(scope, cid);
    let at = reference.map_or_else(|| node_length(arena, parent), |r| arena.child_index(r) as u32);
    let end = at + nodes.len() as u32;
    if !nodes.is_empty() {
        changes.push(crate::mutation::insert(scope, cid, cid, parent, &nodes, reference, steps).ok_or(Stop::Threw)?);
    }
    Ok((parent, end))
}
// The object of the node in slot `id` — none where its node factory threw.
fn object_of<'s>(scope: &mut v8::PinScope<'s, '_>, id: NodeId) -> Result<v8::Local<'s, v8::Object>, Stop> {
    let value = crate::dom::node_value(scope, Some(id));
    if crate::dom::factory_threw(scope) {
        return Err(Stop::Threw);
    }
    v8::Local::<v8::Object>::try_from(value).map_err(|_| Stop::Threw)
}

// __dom.rangeSurroundContents(range, newParent, steps) -> [refusal, parent, end, fragment, changes…, copies…]: Range
// `surroundContents(newParent)` (DOM §5.5) up to the append, refused before anything changes by an exception thrown — a
// partially contained node that is no Text node, a new parent that is a Document, a DocumentType or a DocumentFragment,
// a doctype contained — else the contents extracted into a fragment (the range collapsing as an extraction collapses
// it), the new parent's children removed and the new parent inserted where they were (`insertNode`, whose answer comes
// first): a refusal of the new parent — after the extraction, whose changes stand: the bindings
// finish them, then throw. Then the changes as `changes_value` gives them, then the copies whose cloning steps are the
// bindings' (`cloning::bindings_value`): a partially contained Text node's. The fragment's append and the selection are
// the bindings' next steps, after they finished these changes: a change's connected steps run over its subtree as it is
// when they finish, so children appended to the new parent in the same answer would be connected twice — with its
// insertion and with their own.
fn range_surround_contents(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let range = args.get(0);
    // (…an Attr, which has no slot, no such kind: refused as the insertion refuses it, after the extraction)
    let new_parent = crate::node_handle::nid_of(scope, args.get(1));
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let cid = crate::dom::realm_id(scope);
    let Some([(sc, so), (ec, eo)]) = crate::ranges::points(scope, range) else { return };
    let arena = realm(scope, cid);
    if crate::ranges::partial_non_text(arena, sc, so, ec, eo) {
        return crate::clone::throw_named(scope, "InvalidStateError", "Failed to execute 'surroundContents' on 'Range': The range partially selects a non-Text node.");
    }
    if new_parent.and_then(|p| arena.get(p)).is_some_and(|n| matches!(n.kind, NodeKind::Document | NodeKind::Fragment | NodeKind::Other)) {
        return crate::clone::throw_named(scope, "InvalidNodeTypeError", "Failed to execute 'surroundContents' on 'Range': The new parent is a Document, DocumentType or DocumentFragment node.");
    }
    if crate::ranges::contents_plan(realm(scope, cid), sc, so, ec, eo).4 {
        return throw_doctype(scope);
    }
    crate::cloning::begin_clone(scope);
    // (…what the extraction makes, in the start node's node document — or the start node's, a document)
    let Ok(start) = object_of(scope, sc) else { return };
    let doc = match realm(scope, cid).get(sc).map(|n| n.kind) {
        Some(NodeKind::Document) => Some(start),
        _ => crate::editing::document_of(scope, sc),
    };
    let steps = v8::Local::new(scope, steps);
    let maker = maker_in(scope, doc, cid);
    let mut run = Run { cid, caller: cid, maker, mode: EXTRACT, doc, steps, held: Vec::new(), changes: Vec::new(), bindings: Vec::new(), cut_any: false };
    let frag = run.fragment(scope);
    let inserted = surround(scope, &mut run, range, (sc, so), (ec, eo), frag, new_parent);
    let Some(answer) = insertion_value(scope, inserted) else { return };
    let mut out = answer.to_vec();
    out.push(crate::dom::node_value(scope, Some(frag)));
    out.extend(crate::mutation::changes_value(scope, cid, &run.changes));
    if crate::dom::factory_threw(scope) {
        return;
    }
    out.extend(crate::cloning::bindings_value(scope, cid, &run.bindings));
    if crate::dom::factory_threw(scope) {
        return;
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
// …its steps past the refusals up to the append, `frag` the fragment the contents go into.
fn surround<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    run: &mut Run<'s>,
    range: v8::Local<'_, v8::Value>,
    (sc, so): (NodeId, u32),
    (ec, eo): (NodeId, u32),
    frag: NodeId,
    new_parent: Option<NodeId>,
) -> Result<(NodeId, u32), Stop> {
    let cid = run.cid;
    // (…whatever stopped the extraction — a cut a script's steps had made impossible — leaving the range at its start,
    // as the extraction's own op does; a node factory that threw, the op's exception)
    let collapse = run.process(scope, sc, so, ec, eo, Some(frag)).flatten();
    if crate::dom::factory_threw(scope) {
        return Err(Stop::Threw);
    }
    let (node, offset) = collapse.unwrap_or((sc, so));
    let object = object_of(scope, node)?;
    crate::ranges::set_points(scope, range, (object, node, offset), None);
    // (…a child at a time, a mutation record each, as Chrome and Firefox have it — from the first, Chrome's order — where
    // the text's "replace all with null within newParent" is one record)
    for child in new_parent.and_then(|p| realm(scope, cid).get(p)).map_or_else(Vec::new, |n| n.children.to_vec()) {
        // (…one a script's steps took elsewhere left there)
        if realm(scope, cid).parent_of(child) == new_parent {
            run.changes.push(crate::mutation::remove(scope, cid, cid, child, run.steps).ok_or(Stop::Threw)?);
        }
    }
    insert_node(scope, cid, range, new_parent, run.steps, &mut run.changes)
}
