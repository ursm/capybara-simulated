// A `<select>`'s `<selectedcontent>` elements (HTML "update a select's selectedcontent"): each a snapshot of the select's
// selected option's content — every selected option's, each in a `<div>`, for a multiple select — its children replaced
// by clones of it, in one change. A snapshot: it follows the option's content only when the selection settles or the
// `<selectedcontent>` (re)connects; an update that would leave one as it is leaves it alone (no record), unless
// `force`d — a re-insertion, which re-clones (selectedcontent-mutations).
//
// When it follows is decided here, with the selectedness setting algorithm's runs that settle the selection — each answered
// as a `Reconciled` the bindings take (custom-elements.js `selectReconciled`): the options whose selectedness changed,
// which they tell, and how the select's `<selectedcontent>` follows — now, as a connection or a parse settles it (its
// post-connection steps run in tree order, so a script after it sees it); or at the agent's next microtask, as a change of
// a connected tree does (an option's removal, an atomic move, a value set: selectedcontent-insertion-removal,
// selectedcontent-movebefore) — the update itself the bindings', whose cloning steps it runs.

use crate::cloning::BindingsSteps;
use crate::dom::{nid_arg, realm, realm_id, NodeId, RealmArena};
use crate::element_flags::{EVER_CONNECTED, SELECT_HAS_SELECTED_CONTENT};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "updateSelectedContent", update_selected_content);
    crate::dom::register(scope, ns, "takeSelectedContentUpdates", take_selected_content_updates);
    crate::dom::register(scope, ns, "selectRun", select_run);
    crate::dom::register(scope, ns, "selectChanged", select_changed);
    crate::dom::register(scope, ns, "selectFinalize", select_finalize);
    crate::dom::register(scope, ns, "selectConnected", select_connected);
    crate::dom::register(scope, ns, "selectedContentConnected", selected_content_connected);
    crate::dom::register(scope, ns, "selectNodeParsed", select_node_parsed);
    crate::dom::register(scope, ns, "selectMoved", select_moved);
}

// How a select's `<selectedcontent>` follows a reconcile: not at all (it has none), now, now re-cloned (a re-insertion),
// or at the next microtask — `QUEUED` the first of the agent's queued since it last ran, which the bindings queue.
pub(crate) const CONTENT_NONE: u32 = 0;
pub(crate) const CONTENT_NOW: u32 = 1;
pub(crate) const CONTENT_FORCE: u32 = 2;
pub(crate) const CONTENT_QUEUED: u32 = 3;

// A select's reconcile: the options whose selectedness it changed, and how its `<selectedcontent>` follows.
pub(crate) struct Reconciled {
    pub(crate) select: NodeId,
    pub(crate) changed: Vec<NodeId>,
    pub(crate) content: u32,
}

fn has_flag(arena: &RealmArena, id: NodeId, flag: u16) -> bool {
    arena.get(id).is_some_and(|n| n.element_flags & flag != 0)
}
fn set_flag(arena: &mut RealmArena, id: NodeId, flag: u16) {
    if let Some(n) = arena.get_mut_quietly(id) {
        n.element_flags |= flag;
    }
}

// How `select`'s `<selectedcontent>` follows a change of its selection: now, or (`defer`) at the next microtask — queued
// once however often asked meanwhile — where it has one it keeps mirroring its selection (`SELECT_HAS_SELECTED_CONTENT`:
// an ordinary select pays nothing).
pub(crate) fn content_follows(arena: &mut RealmArena, select: NodeId, defer: bool) -> u32 {
    if !has_flag(arena, select, SELECT_HAS_SELECTED_CONTENT) {
        return CONTENT_NONE;
    }
    if !defer {
        return CONTENT_NOW;
    }
    let first = arena.pending_selected_content.is_empty();
    if arena.pending_selected_content.contains(&select) {
        return CONTENT_NONE;
    }
    arena.pending_selected_content.push(select);
    if first { CONTENT_QUEUED } else { CONTENT_NONE }
}

// HTML's selectedness setting algorithm run for `select`, `just` the option just selected (validity.rs `selectedness`,
// which a multiple select's run changes nothing of: it has no implicit default nor single selection to keep), and its
// `<selectedcontent>` following.
pub(crate) fn run(arena: &mut RealmArena, select: NodeId, just: Option<NodeId>, defer: bool) -> Option<Reconciled> {
    if !arena.get(select)?.is_html_named("select") {
        return None;
    }
    let states = arena.selectedness(select, just);
    let changed = arena.apply_option_states(states);
    Some(Reconciled { select, changed, content: content_follows(arena, select, defer) })
}

// A select whose options were built outside the insertion steps and the connect walk — `select.innerHTML = …`,
// `replaceChildren`, a clone, a `<select multiple>` the parser closed — every option initialised from its `selected`
// attribute (a multiple select's too, which the algorithm leaves be) and the algorithm run; a `<selectedcontent>` so built
// (on a detached select, with no connect walk) one it keeps mirroring its selection into from now.
pub(crate) fn finalize(arena: &mut RealmArena, select: NodeId) -> Option<Reconciled> {
    if !arena.get(select)?.is_html_named("select") {
        return None;
    }
    let mut changed = arena.initialise_options(select);
    if !has_flag(arena, select, SELECT_HAS_SELECTED_CONTENT) && !selected_contents(arena, select).is_empty() {
        set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT);
    }
    let mut reconciled = run(arena, select, None, false)?;
    for o in reconciled.changed.drain(..) {
        if !changed.contains(&o) {
            changed.push(o);
        }
    }
    reconciled.changed = changed;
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

// __dom.takeSelectedContentUpdates() -> the selects queued (`content_follows`), in the order queued — none any more.
fn take_selected_content_updates(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let pending = std::mem::take(&mut realm(scope, cid).pending_selected_content);
    rv.set(crate::dom::nodes_value(scope, cid, &pending));
}

// __dom.selectRun(select, just, defer) -> `[select, changed, content]` (`run`) — `just` the option just selected, or
// none — or an empty list for an element that is no select.
fn select_run(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let select = nid_arg(scope, &args, 0);
    let just = nid_arg(scope, &args, 1);
    let defer = args.get(2).is_true();
    let reconciled = select.and_then(|s| run(realm(scope, cid), s, just, defer));
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectChanged(element) -> the same (`run`) of the select an attribute of `element` — the select itself, or an option
// or an optgroup in it — bears on, its display size or an option's disabledness another now: a drop-down box with no option
// selected has its first one not disabled, and one no longer `multiple` keeps the first of those selected. An empty list for
// an element in no select.
fn select_changed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let element = nid_arg(scope, &args, 0);
    let arena = realm(scope, cid);
    let select = element.and_then(|e| arena.element_ancestor(e, &web_atoms::ns!(html), "select", true));
    let reconciled = select.and_then(|s| {
        let first = arena.first_selected_option(s);
        run(arena, s, first, false)
    });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectFinalize(select) -> `[select, changed, content]` (`finalize`), or an empty list.
fn select_finalize(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let reconciled = nid_arg(scope, &args, 0).and_then(|s| finalize(realm(scope, cid), s));
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectConnected(select, perOption) -> `[select, changed, content]`: a select a connect batch (re)connected
// options of, once every option is initialised — the algorithm run (the single select's implicit default materialised,
// its authored `selected` options deduped), but where its `<selectedcontent>` reconciled it as each option connected
// (`perOption`: validity.rs `OPTION_PER_OPTION`) — and its `<selectedcontent>` following: re-cloned where the select
// was connected before (moved, re-inserted: a tree mutation, which replaces its children with fresh clones even where
// they would serialize the same — selectedcontent-mutations test8), now where it is first. A select connected from
// here on.
fn select_connected(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(select) = nid_arg(scope, &args, 0) else { return rv.set(v8::Array::new(scope, 0).into()) };
    let per_option = args.get(1).is_true();
    let arena = realm(scope, cid);
    let again = has_flag(arena, select, EVER_CONNECTED);
    let reconciled = if per_option {
        Some(Reconciled { select, changed: Vec::new(), content: CONTENT_NONE })
    } else {
        run(arena, select, None, false)
    };
    let reconciled = reconciled.map(|mut r| {
        if again && has_flag(arena, select, SELECT_HAS_SELECTED_CONTENT) {
            r.content = CONTENT_FORCE;
        }
        r
    });
    set_flag(arena, select, EVER_CONNECTED);
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectedContentConnected(selectedcontent) -> `[select, [], content]`: a `<selectedcontent>` connected (parsed,
// appended, re-inserted) — its select one that keeps mirroring its selection from now, into it now, its post-connection
// step: a first connection fills it (an update that changes nothing where the parse mirrored it already), a
// re-connection re-clones (a tree mutation, which records). An empty list for one in no select.
fn selected_content_connected(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let sc = nid_arg(scope, &args, 0);
    let arena = realm(scope, cid);
    let reconciled = sc.and_then(|sc| {
        let select = arena.html_ancestor(sc, "select", false)?;
        set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT);
        let again = has_flag(arena, sc, EVER_CONNECTED);
        set_flag(arena, sc, EVER_CONNECTED);
        Some(Reconciled { select, changed: Vec::new(), content: if again { CONTENT_FORCE } else { CONTENT_NOW } })
    });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectNodeParsed(node, popped) -> `[select, changed, content]`, or an empty list: a node of a customizable select
// the parser paused at (html_parse.rs `select_node`), its childList record queued already — inserted, or (`popped`) its
// end tag. A `<selectedcontent>` inserted makes its select one that keeps mirroring its selection from then on — eagerly,
// as the connect walk only reaches it at the next drain — and it or an option inserted re-runs the algorithm: a
// just-inserted selected option supersedes the previous selection, clearing the selectedcontent (the option's content
// fills in at its end tag), and a selectedcontent after its options mirrors the selected one
// (option-before-selectedcontent) — but one before any option keeps its authored content until the selected option is
// parsed. An option closed — its content complete — is mirrored, where it is the selected one. A `<select multiple>`,
// with no implicit selection to track, reconciles ONCE as it closes, replacing the authored content
// (selectedcontent-mutations test6). All idempotent: the connect walk's later runs change nothing.
fn select_node_parsed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let popped = args.get(1).is_true();
    let node = nid_arg(scope, &args, 0);
    let arena = realm(scope, cid);
    let reconciled = node.and_then(|node| {
        let select = arena.html_ancestor(node, "select", true)?;
        let named = |a: &RealmArena, name: &str| a.get(node).is_some_and(|n| n.is_html_named(name));
        if named(arena, "selectedcontent") {
            set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT);
        }
        let multiple = arena.get(select)?.plain_attr("multiple").is_some();
        if !popped {
            let options = named(arena, "option") || arena.find_in_tree(select, |_, d| d.is_html_named("option")).is_some();
            (!multiple && options).then(|| run(arena, select, None, false)).flatten()
        } else if named(arena, "option") {
            (!multiple).then(|| Reconciled { select, changed: Vec::new(), content: content_follows(arena, select, false) })
        } else if multiple {
            finalize(arena, node)
        } else {
            None
        }
    });
    answer(scope, cid, reconciled.as_slice(), &mut rv);
}

// __dom.selectMoved(node, oldParent) -> `[select, changed, content, …]`: what an atomic move of `node` (`moveBefore`)
// asks of the selects at both ends — the destination's reset, the moved option winning where it is selected; the
// source's, where it moved out of another parent, which may need a fresh default — and, a `<selectedcontent>` moved
// into a select (or a subtree holding one), that select one that keeps mirroring its selection from now. Each
// `<selectedcontent>` follows at the next microtask, unlike a fresh insertion's (selectedcontent-movebefore); the
// selection itself settles now.
fn select_moved(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (Some(node), old_parent) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return rv.set(v8::Array::new(scope, 0).into()) };
    let arena = realm(scope, cid);
    let mut reconciled = Vec::new();
    let parent = arena.parent_of(node);
    if let Some(parent) = parent {
        reconciled.extend(arena.ask_for_reset(parent, &[node], true, true));
    }
    if let Some(old) = old_parent.filter(|&old| Some(old) != parent) {
        reconciled.extend(arena.ask_for_reset(old, &[node], false, true));
    }
    // (…the ancestor walk first, O(depth), and only into a select the subtree's, O(subtree): a morph library's moves are
    // into none — rule 3)
    if let Some(select) = parent.and_then(|p| arena.html_ancestor(p, "select", true)) {
        if arena.find_in_tree(node, |_, d| d.is_html_named("selectedcontent")).is_some() {
            set_flag(arena, select, SELECT_HAS_SELECTED_CONTENT);
            let content = content_follows(arena, select, true);
            reconciled.push(Reconciled { select, changed: Vec::new(), content });
        }
    }
    answer(scope, cid, &reconciled, &mut rv);
}

// The `<selectedcontent>` elements of `select`, in tree order — but one in an option, in another or in a select in it, which
// is disabled (HTML "recalculate a selectedcontent element's disabledness").
fn selected_contents(arena: &RealmArena, select: NodeId) -> Vec<NodeId> {
    let mut found = Vec::new();
    let mut stack: Vec<NodeId> = arena.get(select).map_or_else(Vec::new, |n| n.children.iter().rev().copied().collect());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        if n.is_html_named("selectedcontent") {
            found.push(id);
        } else if !(n.is_html_named("option") || n.is_html_named("select")) {
            stack.extend(n.children.iter().rev());
        }
    }
    found
}

// __dom.updateSelectedContent(selectNid, force, steps) -> `[copies, copies…, changes…]` as `editInsert` answers them;
// undefined where it changed nothing.
fn update_selected_content(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let force = args.get(1).is_true();
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let caller = realm_id(scope);
    let Some(cid) = crate::dom::dom(scope).arena.get(select).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let arena = realm(scope, cid);
    let targets = selected_contents(arena, select);
    if targets.is_empty() {
        return;
    }
    let multiple = arena.get(select).is_some_and(|n| n.plain_attr("multiple").is_some());
    let options: Vec<NodeId> = arena.selected_options(select, !multiple).into_iter().map(|(_, o)| o).collect();
    let sources: Vec<Vec<NodeId>> = options.iter().map(|&o| arena.get(o).map_or_else(Vec::new, |n| n.children.to_vec())).collect();
    // (…what one shows when it is as it should be: the content serialized, each option's in a `<div>` for a multiple
    // select)
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut want = Vec::new();
    for &o in &options {
        if multiple {
            want.extend(units("<div>"));
        }
        want.extend(crate::serialize::html(arena, o, false, false, &[]));
        if multiple {
            want.extend(units("</div>"));
        }
    }
    let steps = v8::Local::new(scope, steps);
    let (mut changes, mut copies, mut held): (Vec<crate::mutation::Change>, BindingsSteps, Vec<_>) = (Vec::new(), Vec::new(), Vec::new());
    'targets: for target in targets {
        // (…one an outer one's replacement took out, which the content model forbids anyway, skipped)
        let arena = realm(scope, cid);
        if arena.get(target).is_none_or(|n| n.parent.is_none()) || (!force && crate::serialize::html(arena, target, false, false, &[]) == want) {
            continue;
        }
        let doc = crate::editing::document_of(scope, target);
        let maker = crate::node_handle::maker_of(scope, target).unwrap_or(cid);
        let mut clones = Vec::new();
        for kids in &sources {
            let parent = if multiple {
                let (div, hold) = crate::editing::make_element(scope, cid, target, "div");
                held.push(hold);
                clones.push(div);
                Some(div)
            } else {
                None
            };
            for &c in kids {
                // (…a copy not made — its factory threw — ends the update: what it changed so far the op's answer)
                let Some(copy) = crate::cloning::clone_into(scope, cid, maker, c, parent, true, doc, &mut held, &mut copies) else { break 'targets };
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
