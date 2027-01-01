// A `<select>`'s `<selectedcontent>` elements (HTML §4.10.17): each a copy of the content of the select's selected option,
// or of a `multiple` select's options, each cloned as an option whose selectedness follows its own ("source option") —
// but the scripts, frames and plugins in them. A snapshot: it follows no later change of the option's content.
//
// When it follows is HTML's: at once where the selection is set, by a script, the user or an attribute, or where the
// parser is done with the selected option ("update a select's descendant selectedcontent elements"); and where an option or
// a `<selectedcontent>` is inserted, removed or moved, once, by the first of an inserted one's post-connection steps or at
// the microtask that queues ("queue an update…": `pending_selected_content`). Each is answered as a `Reconciled` the
// bindings take (custom-elements.js `selectReconciled`): the options whose selectedness changed, which they tell, and the
// update to make, the bindings' as it runs their cloning steps.

use crate::cloning::BindingsSteps;
use crate::dom::{nid_arg, realm, realm_id, NodeData, NodeId, NodeKind, RealmArena, STATE_SELECTED, STATE_SELECTED_INIT};
use crate::element_flags::{EVER_CONNECTED, SELECT_BEING_PARSED, SELECT_HAS_SELECTED_CONTENT};
use crate::validity::Asking;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "updateSelectedContent", update_selected_content);
    crate::dom::register(scope, ns, "selectRun", select_run);
    crate::dom::register(scope, ns, "selectChanged", select_changed);
    crate::dom::register(scope, ns, "selectFinalize", select_finalize);
    crate::dom::register(scope, ns, "selectConnected", select_connected);
    crate::dom::register(scope, ns, "selectedContentConnected", selected_content_connected);
    crate::dom::register(scope, ns, "selectNodeParsed", select_node_parsed);
    crate::dom::register(scope, ns, "selectMoved", select_moved);
}

// How a select's `<selectedcontent>` elements follow a reconcile: not at all; now ("update a select's descendant
// selectedcontent elements"), of a `multiple` select its copies' selectedness alone; now, its options cloned anew ("clone a
// select's options into its descendant selectedcontent elements"), of one that is not `multiple` the same update; now, where
// one is pending ("perform a select's pending selectedcontent update"); or that at a microtask the bindings queue.
pub(crate) const CONTENT_NONE: u32 = 0;
pub(crate) const CONTENT_UPDATE: u32 = 1;
pub(crate) const CONTENT_CLONE: u32 = 2;
pub(crate) const CONTENT_PERFORM: u32 = 3;
pub(crate) const CONTENT_QUEUED: u32 = 4;

// A select's reconcile: the options whose selectedness it changed, and how its `<selectedcontent>` follows.
pub(crate) struct Reconciled {
    pub(crate) select: NodeId,
    pub(crate) changed: Vec<NodeId>,
    pub(crate) content: u32,
}

fn has_flag(arena: &RealmArena, id: NodeId, flag: u16) -> bool {
    arena.get(id).is_some_and(|n| n.element_flags & flag != 0)
}
fn set_flag(arena: &mut RealmArena, id: NodeId, flag: u16, on: bool) {
    if let Some(n) = arena.get_mut_quietly(id) {
        n.element_flags = if on { n.element_flags | flag } else { n.element_flags & !flag };
    }
}

// `update` where `select` has a `<selectedcontent>` (`SELECT_HAS_SELECTED_CONTENT`: an ordinary select pays nothing).
pub(crate) fn content(arena: &RealmArena, select: NodeId, update: u32) -> u32 {
    if has_flag(arena, select, SELECT_HAS_SELECTED_CONTENT) { update } else { CONTENT_NONE }
}
fn is_multiple(arena: &RealmArena, select: NodeId) -> bool {
    arena.get(select).is_some_and(|n| n.plain_attr("multiple").is_some())
}
// Whether the parser is not done with `select`: HTML's "on the stack of open elements", which an aborted one's is empty of.
fn is_being_parsed(arena: &RealmArena, select: NodeId) -> bool {
    has_flag(arena, select, SELECT_BEING_PARSED) && !arena.document_states.lifecycle(arena.shadow_including_root(select)).is_aborted()
}
// HTML "queue an update of a select's descendant selectedcontent elements": the microtask the bindings', where none is
// queued. A `multiple` select the parser is not done with has its options cloned once it is.
pub(crate) fn queue_update(arena: &mut RealmArena, select: NodeId) -> u32 {
    if arena.pending_selected_content.contains(&select) || (is_multiple(arena, select) && is_being_parsed(arena, select)) {
        return CONTENT_NONE;
    }
    let queued = content(arena, select, CONTENT_QUEUED);
    if queued != CONTENT_NONE {
        arena.pending_selected_content.push(select);
    }
    queued
}
// …and whether an option's post-connection steps perform the one pending: not of a `multiple` select, whose options are
// cloned once however many are inserted.
pub(crate) fn option_performs(arena: &RealmArena, select: NodeId) -> bool {
    arena.pending_selected_content.contains(&select) && !is_multiple(arena, select)
}

// The select a `<selectedcontent>` shows the selection of (HTML "recalculate a selectedcontent element's disabledness"):
// its nearest — none for a disabled one, in an option, another `<selectedcontent>` or a second select. `moved` a node and
// the parent it had, which it is looked for from instead.
fn content_select(arena: &RealmArena, content: NodeId, moved: Option<(NodeId, NodeId)>) -> Option<NodeId> {
    let parent = |id: NodeId| match moved {
        Some((node, old)) if node == id => Some(old),
        _ => arena.parent_of(id),
    };
    let mut select = None;
    let mut at = parent(content);
    while let Some(n) = at.and_then(|id| arena.get(id)).filter(|n| n.kind == NodeKind::Element) {
        match if n.is_html() { &*n.local_name } else { "" } {
            "select" if select.is_none() => select = at,
            "select" | "option" | "selectedcontent" => return None,
            _ => {}
        }
        at = at.and_then(parent);
    }
    select
}
// Notes that `select` has a `<selectedcontent>` where one of `nodes`, inserted into it, is or holds one.
pub(crate) fn contents_inserted(arena: &mut RealmArena, select: NodeId, nodes: &[NodeId]) -> bool {
    let found = nodes.iter().any(|&n| {
        !arena.get(n).is_some_and(|d| d.is_html_named("option"))
            && arena.find_in_tree(n, |id, d| d.is_html_named("selectedcontent") && content_select(arena, id, None) == Some(select)).is_some()
    });
    if found {
        set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT, true);
    }
    found
}
// …and the `<selectedcontent>` elements of a subtree about to be connected (`elements` its elements with a connection
// step, connection_steps.rs) whose selects are in it too, an update of each queued: performed by the first of the steps, in
// this walk, that finds it pending.
pub(crate) fn contents_connecting(arena: &mut RealmArena, elements: &[NodeId]) {
    for &id in elements {
        if !arena.get(id).is_some_and(|n| n.is_html_named("selectedcontent")) {
            continue;
        }
        if let Some(select) = content_select(arena, id, None).filter(|s| elements.contains(s)) {
            set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT, true);
            queue_update(arena, select);
        }
    }
}

// HTML's selectedness setting algorithm run for `select`, `just` the option just selected (validity.rs `selectedness`,
// which a multiple select's run changes nothing of: it has no implicit default nor single selection to keep), and its
// `<selectedcontent>` following where that changed something, or something `had_changed` before.
fn run(arena: &mut RealmArena, select: NodeId, just: Option<NodeId>, had_changed: bool) -> Option<Reconciled> {
    if !arena.get(select)?.is_html_named("select") {
        return None;
    }
    let states = arena.selectedness(select, just);
    let changed = arena.apply_option_states(states);
    let content = if had_changed || !changed.is_empty() { content(arena, select, CONTENT_UPDATE) } else { CONTENT_NONE };
    Some(Reconciled { select, changed, content })
}

// A select whose options were built outside the insertion steps and the connect walk, every option initialised from its
// `selected` attribute (a multiple select's too, which the algorithm leaves be) and the algorithm run: one whose children
// were replaced wholesale (`select.innerHTML = …`, `replaceChildren`: `INSERTED`), whose `<selectedcontent>` follows as an
// insertion's does; one a fragment's parser built and closed (`PARSED`), which shows its options at once; or a clone
// (`CLONED`), whose `<selectedcontent>` has a clone of what its source's had.
pub(crate) const FINALIZE_INSERTED: u32 = 0;
pub(crate) const FINALIZE_PARSED: u32 = 1;
pub(crate) const FINALIZE_CLONED: u32 = 2;
pub(crate) fn finalize(arena: &mut RealmArena, select: NodeId, how: u32) -> Option<Reconciled> {
    if !arena.get(select)?.is_html_named("select") {
        return None;
    }
    let mut changed = arena.initialise_options(select);
    if !has_flag(arena, select, SELECT_HAS_SELECTED_CONTENT) && !selected_contents(arena, select).is_empty() {
        set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT, true);
    }
    let mut reconciled = run(arena, select, None, false)?;
    for o in reconciled.changed.drain(..) {
        if !changed.contains(&o) {
            changed.push(o);
        }
    }
    reconciled.changed = changed;
    reconciled.content = match how {
        FINALIZE_PARSED if is_multiple(arena, select) || arena.first_selected_option(select).is_some() => content(arena, select, CONTENT_CLONE),
        FINALIZE_PARSED | FINALIZE_CLONED => CONTENT_NONE,
        _ if arena.is_connected(select) => queue_update(arena, select),
        _ => CONTENT_NONE,
    };
    Some(reconciled)
}

// `[select, changed options, content]` (`Reconciled`), as `node_value` / `nodes_value` answer them — undefined past a node
// factory that threw, whose exception the op ends with.
pub(crate) fn reconciled_value<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, r: &Reconciled, out: &mut Vec<v8::Local<'s, v8::Value>>) -> Option<()> {
    let select = crate::dom::node_value(scope, Some(r.select));
    if crate::dom::factory_threw(scope) {
        return None;
    }
    let changed = crate::dom::nodes_value(scope, cid, &r.changed);
    if crate::dom::factory_threw(scope) {
        return None;
    }
    out.extend([select, changed, v8::Integer::new_from_unsigned(scope, r.content).into()]);
    Some(())
}
fn answer(scope: &mut v8::PinScope<'_, '_>, cid: i32, reconciled: &[Reconciled], rv: &mut v8::ReturnValue<'_, v8::Value>) {
    let mut out = Vec::new();
    for r in reconciled {
        if reconciled_value(scope, cid, r, &mut out).is_none() {
            return;
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// __dom.selectRun(select) -> `[select, changed, content]` (`run`) of a select whose selection a form's reset set, or an empty
// list for an element that is no select.
fn select_run(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let reconciled = nid_arg(scope, &args, 0).and_then(|s| run(realm(scope, cid), s, None, true));
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectChanged(element, multiple) -> the same (`run`) of the select an attribute of `element` — the select itself,
// or an option or an optgroup in it — bears on, its display size or an option's disabledness another now: a drop-down box
// with no option selected has its first one not disabled, and one no longer `multiple` (`multiple`: that attribute it is)
// keeps the first of those selected — its options cloned as it becomes it. An empty list for an element in no select.
fn select_changed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let element = nid_arg(scope, &args, 0);
    let multiple = args.get(1).is_true();
    let arena = realm(scope, cid);
    let select = element.and_then(|e| arena.element_ancestor(e, &web_atoms::ns!(html), "select", true));
    let reconciled = select.and_then(|s| {
        let first = arena.first_selected_option(s);
        let mut reconciled = run(arena, s, first, multiple)?;
        if multiple && is_multiple(arena, s) {
            reconciled.content = content(arena, s, CONTENT_CLONE);
        }
        Some(reconciled)
    });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectFinalize(select, how) -> `[select, changed, content]` (`finalize`, `FINALIZE_*`), or an empty list.
fn select_finalize(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let how = args.get(1).uint32_value(scope).unwrap_or(FINALIZE_INSERTED);
    let reconciled = nid_arg(scope, &args, 0).and_then(|s| finalize(realm(scope, cid), s, how));
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectConnected(select) -> `[select, changed, content]`: a select a connect batch (re)connected options of, once
// every option is initialised — the algorithm run: the single select's implicit default materialised, its authored
// `selected` options deduped. A select connected from here on.
fn select_connected(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(select) = nid_arg(scope, &args, 0) else { return rv.set(v8::Array::new(scope, 0).into()) };
    let arena = realm(scope, cid);
    let reconciled = run(arena, select, None, false);
    set_flag(arena, select, EVER_CONNECTED, true);
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectedContentConnected(selectedcontent) -> `[select, [], CONTENT_PERFORM]`: a `<selectedcontent>`'s
// post-connection steps, which perform its select's pending update. An empty list for one that has none.
fn selected_content_connected(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let content = nid_arg(scope, &args, 0);
    let arena = realm(scope, cid);
    let select = content.and_then(|c| content_select(arena, c, None)).filter(|s| arena.pending_selected_content.contains(s));
    let reconciled = select.map(|select| Reconciled { select, changed: Vec::new(), content: CONTENT_PERFORM });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectNodeParsed(node, popped) -> `[select, changed, content]`, or an empty list: a node of a customizable select
// the parser paused at (html_parse.rs `select_node`), its childList record queued already — inserted, or (`popped`) its
// end tag: its insertion and post-connection steps, or its children parsed steps, before the parser goes on. An option
// inserted runs the algorithm, and where that changed the selection, or it is selected itself, the `<selectedcontent>` is
// updated — with nothing yet: its content is, once the parser is done with it. A `<selectedcontent>` inserted has every
// one of its select updated, those before it that have content of their own too. Those of a `multiple` select, whose
// options change nothing meanwhile, once the parser is done with the select.
fn select_node_parsed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let popped = args.get(1).is_true();
    let node = nid_arg(scope, &args, 0);
    let arena = realm(scope, cid);
    let reconciled = node.and_then(|node| {
        let named = |a: &RealmArena, name: &str| a.get(node).is_some_and(|n| n.is_html_named(name));
        if popped && named(arena, "select") {
            set_flag(arena, node, SELECT_BEING_PARSED, false);
            return if is_multiple(arena, node) { finalize(arena, node, FINALIZE_PARSED) } else { None };
        }
        let option = named(arena, "option");
        let select = if option { arena.option_select(node) } else { content_select(arena, node, None) }?;
        if !option {
            set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT, true);
        }
        set_flag(arena, select, SELECT_BEING_PARSED, true);
        if is_multiple(arena, select) {
            return None;
        }
        if popped {
            return arena.is_selected(node).then(|| Reconciled { select, changed: Vec::new(), content: content(arena, select, CONTENT_UPDATE) });
        }
        let initialised = if option { arena.initialise_options(node) } else { Vec::new() };
        let shown = !option || arena.is_selected(node);
        let mut reconciled = run(arena, select, None, shown)?;
        reconciled.changed.extend(initialised);
        if !arena.is_connected(select) {
            reconciled.content = CONTENT_NONE;
        }
        Some(reconciled)
    });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectMoved(node, oldParent) -> `[select, changed, content, …]`: what an atomic move of `node` (`moveBefore`)
// asks of the selects at both ends — the destination's reset, the moved option winning where it is selected; the
// source's, where it is another, which may need a fresh default — and of the select of a `<selectedcontent>` moved into
// it, or enabled by the move, the select's own out of an `<option>` too. A move within a select changes nothing of it, but the order of a `multiple` one's options.
// Each `<selectedcontent>` follows at the next microtask; the selection itself settles now.
fn select_moved(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (Some(node), old_parent) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return rv.set(v8::Array::new(scope, 0).into()) };
    let arena = realm(scope, cid);
    let mut reconciled = Vec::new();
    let parent = arena.parent_of(node);
    // (…the ancestor walks first, O(depth), and only into a select the subtree's, O(subtree): a morph library's moves are
    // into none — rule 3)
    let select = parent.and_then(|p| arena.html_ancestor(p, "select", true));
    let old_select = old_parent.and_then(|p| arena.html_ancestor(p, "select", true));
    if let Some(parent) = parent.filter(|_| select.is_some()) {
        reconciled.extend(arena.ask_for_reset(parent, &[node], Asking::Moved { within: select == old_select }));
    }
    if let Some(old) = old_parent.filter(|_| old_select.is_some() && old_select != select) {
        reconciled.extend(arena.ask_for_reset(old, &[node], Asking::Removed));
    }
    let disabling = |old: NodeId| ["option", "selectedcontent"].iter().any(|name| arena.html_ancestor(old, name, true).is_some());
    if select.is_some() || old_select.is_some() || old_parent.is_some_and(disabling) {
        let mut enabled = Vec::new();
        arena.find_in_tree(node, |id, d| {
            if d.is_html_named("selectedcontent") {
                let now = content_select(arena, id, None);
                let shows = now.filter(|_| now != content_select(arena, id, old_parent.map(|old| (node, old))));
                enabled.extend(shows.filter(|s| !enabled.contains(s)));
            }
            false
        });
        for select in enabled {
            set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT, true);
            let content = queue_update(arena, select);
            reconciled.push(Reconciled { select, changed: Vec::new(), content });
        }
    }
    answer(scope, cid, &reconciled, &mut rv);
}

// The `<selectedcontent>` elements of `select`, in tree order — but the disabled ones (`content_select`).
fn selected_contents(arena: &RealmArena, select: NodeId) -> Vec<NodeId> {
    let mut found = Vec::new();
    let mut stack: Vec<NodeId> = arena.get(select).map_or_else(Vec::new, |n| n.children.iter().rev().copied().collect());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        if n.is_html_named("selectedcontent") {
            // (…all of them disabled in a select that is in an option, a `<selectedcontent>` or a select itself)
            if found.is_empty() && content_select(arena, id, None) != Some(select) {
                break;
            }
            found.push(id);
        } else if !(n.is_html_named("option") || n.is_html_named("select")) {
            stack.extend(n.children.iter().rev());
        }
    }
    found
}
// What of an option's content no `<selectedcontent>` has a copy of (HTML "is excluded from a selectedcontent").
fn excluded(n: &NodeData) -> bool {
    crate::attributes::is_script(n) || ["frame", "iframe", "embed", "object"].iter().any(|name| n.is_html_named(name))
}

// The copies of options (HTML "source option") in `select`'s `<selectedcontent>` elements given the selectedness of those
// they are copies of; those it changed.
fn update_copies(arena: &mut RealmArena, select: NodeId) -> Vec<NodeId> {
    let mut states = Vec::new();
    for content in selected_contents(arena, select) {
        for &copy in arena.get(content).map_or(&[][..], |n| &n.children) {
            let Some(&source) = arena.option_sources.get(&copy) else { continue };
            let Some(state) = arena.get(copy).map(|n| n.state) else { continue };
            states.push((copy, if arena.is_selected(source) { state | STATE_SELECTED } else { state & !STATE_SELECTED }));
        }
    }
    arena.apply_option_states(states)
}

// __dom.updateSelectedContent(selectNid, content, steps) -> `[copies, copies…, changes…]` as `editInsert` answers them, or
// the options in one whose selectedness it changed alone (`update_copies`), as `nodes_value` answers; undefined where it
// changed nothing. `content` a `CONTENT_*`.
fn update_selected_content(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let update = args.get(1).uint32_value(scope).unwrap_or(CONTENT_UPDATE);
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let caller = realm_id(scope);
    // (…nothing for an ordinary select, as an option of one is set to what it is: rule 3)
    let Some(cid) = crate::dom::dom(scope).arena.get(select).filter(|n| n.element_flags & SELECT_HAS_SELECTED_CONTENT != 0).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let arena = realm(scope, cid);
    let multiple = is_multiple(arena, select);
    if multiple && update == CONTENT_UPDATE {
        let changed = update_copies(arena, select);
        rv.set(crate::dom::nodes_value(scope, cid, &changed));
        return;
    }
    let pending = arena.pending_selected_content.iter().position(|&s| s == select);
    if update == CONTENT_PERFORM && pending.is_none() {
        return;
    }
    if let Some(at) = pending {
        arena.pending_selected_content.remove(at);
    }
    if multiple && is_being_parsed(arena, select) {
        return;
    }
    let targets = selected_contents(arena, select);
    let options: Vec<NodeId> = if multiple { arena.list_of_options(select) } else { arena.first_selected_option(select).into_iter().collect() };
    let steps = v8::Local::new(scope, steps);
    let (mut changes, mut copies, mut held): (Vec<crate::mutation::Change>, BindingsSteps, Vec<_>) = (Vec::new(), Vec::new(), Vec::new());
    'targets: for target in targets {
        let doc = crate::editing::document_of(scope, target);
        let maker = crate::node_handle::maker_of(scope, target).unwrap_or(cid);
        let mut clones = Vec::new();
        for &option in &options {
            let parent = if multiple {
                let Some(copy) = crate::cloning::clone_into(scope, cid, maker, option, None, crate::cloning::Depth::Alone, doc, &mut held, &mut copies) else { break 'targets };
                clones.push(copy);
                let arena = realm(scope, cid);
                let selected = if arena.is_selected(option) { STATE_SELECTED } else { 0 };
                let state = arena.get(copy).map_or(0, |n| n.state) & !STATE_SELECTED | STATE_SELECTED_INIT | selected;
                arena.set_state(copy, state);
                arena.option_sources.insert(copy, option);
                Some(copy)
            } else {
                None
            };
            for c in realm(scope, cid).get(option).map_or_else(Vec::new, |n| n.children.to_vec()) {
                if realm(scope, cid).get(c).is_none_or(excluded) {
                    continue;
                }
                // (…a copy not made — its factory threw — ends the update: what it changed so far the op's answer)
                let Some(copy) = crate::cloning::clone_into(scope, cid, maker, c, parent, crate::cloning::Depth::But(excluded), doc, &mut held, &mut copies) else { break 'targets };
                if parent.is_none() {
                    clones.push(copy);
                }
            }
        }
        let Some(change) = crate::mutation::replace_all(scope, cid, caller, target, &clones, steps) else { break };
        changes.push(change);
    }
    if changes.is_empty() {
        return;
    }
    let mut out: Vec<v8::Local<'_, v8::Value>> = vec![v8::Integer::new_from_unsigned(scope, copies.len() as u32).into()];
    out.extend(crate::cloning::bindings_value(scope, cid, &copies));
    out.extend(crate::mutation::changes_value(scope, cid, &changes));
    if crate::dom::factory_threw(scope) {
        return;
    }
    drop(held);
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
