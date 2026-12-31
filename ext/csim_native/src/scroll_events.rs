// A document's pending scroll and scrollend event targets (CSSOM View §17, "Scrolling events"): each box scrolled since the
// document's last "run the scroll steps" — the document itself for its viewport — in the order first scrolled, each once
// however many times it moved; the rendering update takes them, firing `scroll` and then `scrollend` at each. A
// document's own, which a box of another document is never in.

use rustc_hash::FxHashMap;

use crate::dom::{nid_arg, realm_id, NodeId, RealmArena};

#[derive(Default)]
pub(crate) struct PendingScrollEvents(FxHashMap<NodeId, Vec<Pending>>);
struct Pending {
    target: NodeId,
    // Where it was before the layouts that alone have moved it: None for one anything else has.
    laid_from: Option<[f64; 2]>,
}

impl RealmArena {
    // `target` scrolled in `doc`, and settled there: its `scroll` and its `scrollend`.
    pub(crate) fn queue_scroll_events(&mut self, doc: NodeId, target: NodeId) {
        let pending = self.pending_scroll_events.0.entry(doc).or_default();
        match pending.iter_mut().find(|p| p.target == target) {
            Some(already) => already.laid_from = None,
            None => pending.push(Pending { target, laid_from: None }),
        }
    }
    // …or moved by a layout, from `from` to `to`: one that layouts alone took away and back before its events were fired has
    // none (Chrome 159; Firefox 162 fires them, and leaves off anchoring after a few in a row: a `scroll` listener that shows
    // a box above the anchor, measures it and hides it again would run at every frame).
    pub(crate) fn queue_layout_scroll_events(&mut self, doc: NodeId, target: NodeId, from: [f64; 2], to: [f64; 2]) {
        let pending = self.pending_scroll_events.0.entry(doc).or_default();
        match pending.iter().position(|p| p.target == target) {
            Some(at) if pending[at].laid_from == Some(to) => {
                pending.remove(at);
            }
            Some(_) => {}
            None => pending.push(Pending { target, laid_from: Some(from) }),
        }
    }
    fn take_scroll_events(&mut self, doc: NodeId) -> Vec<NodeId> {
        let pending = self.pending_scroll_events.0.get_mut(&doc).map(std::mem::take).unwrap_or_default();
        pending.into_iter().map(|p| p.target).collect()
    }
    // …whether it has any.
    pub(crate) fn has_scroll_events(&self, doc: NodeId) -> bool {
        self.pending_scroll_events.0.get(&doc).is_some_and(|pending| !pending.is_empty())
    }
    // …and any that layouts alone moved.
    fn has_layout_scrolls(&self, doc: NodeId) -> bool {
        self.pending_scroll_events.0.get(&doc).is_some_and(|pending| pending.iter().any(|p| p.laid_from.is_some()))
    }
    // …and those of documents freed with their realm let go of.
    pub(crate) fn forget_freed_scroll_events(&mut self) {
        let freed: Vec<NodeId> = self.pending_scroll_events.0.keys().copied().filter(|&d| self.get(d).is_none()).collect();
        for doc in freed {
            self.pending_scroll_events.0.remove(&doc);
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "takeScrollEvents", take_scroll_events);
}

// __dom.takeScrollEvents(docNid) -> the document's pending scroll and scrollend event targets, in order, as `nodes_value`
// answers — none pending after. (…what a layout moved laid out as the page is now, which may have it back.)
fn take_scroll_events(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    if crate::dom::realm(scope, cid).has_layout_scrolls(doc) && crate::walk_ops::lay_out_shown(scope, cid).is_err() {
        return;
    }
    let targets = crate::dom::realm(scope, cid).take_scroll_events(doc);
    rv.set(crate::dom::nodes_value(scope, cid, &targets));
}
