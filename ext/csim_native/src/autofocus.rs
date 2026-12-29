// HTML autofocus (§6.6.7): each top-level document's AUTOFOCUS CANDIDATES — the elements carrying `autofocus` inserted
// into it or a document in its frames, in the order they came — and its "autofocus processed flag", set once one has
// taken focus, anything has, it is at a fragment, or a dialog has run its focusing steps. The rendering update takes the
// candidates in turn (`autofocus_next`; focus_update.rs `flush_autofocus_candidates`, which asks which navigable a
// candidate's document is in, and whether it can take focus, and asks again where one cannot).

use rustc_hash::FxHashMap;

use crate::dom::{nid_arg, NodeId, NodeKind, RealmArena};

#[derive(Default)]
pub(crate) struct Autofocus {
    // By top-level document: its candidates, and whether its autofocus is processed.
    docs: FxHashMap<NodeId, (Vec<NodeId>, bool)>,
    // …and those owed a flush since their candidates last changed — a rendering update to come for them, which a page
    // with nothing else pending runs.
    pending: rustc_hash::FxHashSet<NodeId>,
    // Whether any element has ever carried `autofocus` — no insertion need ask before one has, in whichever realm — and
    // the buffer every realm's bindings read that from without a call (`autofocusSeen`, a view each).
    seen: bool,
    flag: Option<v8::SharedRef<v8::BackingStore>>,
}

impl Autofocus {
    // An element carries `autofocus`: from now on insertions look for candidates.
    pub(crate) fn note_source(&mut self) {
        if !self.seen {
            self.seen = true;
            if let Some(flag) = &self.flag {
                flag[0].set(1);
            }
        }
    }
    // Whether the top-level document `top` is owed a flush of its candidates — no longer: the flush begins.
    pub(crate) fn take_pending(&mut self, top: NodeId) -> bool {
        self.pending.remove(&top)
    }
    // Whether a top-level document of realm `realm` is owed a flush of its candidates (`pending`).
    pub(crate) fn pending_in(&self, arena: &RealmArena, realm: i32) -> bool {
        self.seen && self.pending.iter().any(|&d| arena.get(d).is_some_and(|n| n.realm == realm))
    }
}

impl RealmArena {
    // The autofocus insertion steps for `node`, inserted into a document whose top-level document is `top`: every element
    // carrying `autofocus` among its shadow-including inclusive descendants, in tree order, appended to `top`'s candidates
    // (moved to the end where it was one already) — none once `top`'s autofocus is processed. Whether `top` has any.
    pub(crate) fn autofocus_insert(&mut self, top: NodeId, node: NodeId) -> bool {
        let mut found = Vec::new();
        let mut stack = vec![node];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if n.kind == NodeKind::Element && n.plain_attr("autofocus").is_some() {
                found.push(id);
            }
            stack.extend(n.children.iter().rev());
            stack.extend(n.shadow_root);
        }
        let (list, processed) = self.autofocus.docs.entry(top).or_default();
        if !*processed {
            for id in found {
                list.retain(|&c| c != id);
                list.push(id);
            }
        }
        let any = !list.is_empty();
        if any {
            self.autofocus.pending.insert(top);
        }
        any
    }

    // `top`'s autofocus is processed: its candidates emptied, and none taken after.
    pub(crate) fn autofocus_processed(&mut self, top: NodeId) {
        self.autofocus.docs.insert(top, (Vec::new(), true));
        self.autofocus.pending.remove(&top);
    }

    // HTML "flush autofocus candidates" for `top`, up to what the bindings decide: where an element is `focused` there,
    // or `top` is at a fragment (its realm's `:target` has an element), its autofocus is processed and none is; else its
    // first candidate still in a document — taken off the list.
    pub(crate) fn autofocus_next(&mut self, top: NodeId, focused: bool) -> Option<NodeId> {
        let (list, processed) = self.autofocus.docs.get(&top)?;
        if *processed || list.is_empty() {
            return None;
        }
        if focused || self.at_fragment(top) {
            self.autofocus_processed(top);
            return None;
        }
        loop {
            let (list, _) = self.autofocus.docs.get_mut(&top)?;
            if list.is_empty() {
                return None;
            }
            let id = list.remove(0);
            let in_document = self.get(id).is_some() && self.get(self.shadow_including_root(id)).is_some_and(|r| r.kind == NodeKind::Document);
            if in_document {
                return Some(id);
            }
        }
    }

    // …and `id`, taken off `top`'s candidates, put back at their head, its turn to come again at the next flush.
    pub(crate) fn autofocus_put_back(&mut self, top: NodeId, id: NodeId) {
        if let Some((list, false)) = self.autofocus.docs.get_mut(&top) {
            list.insert(0, id);
            self.autofocus.pending.insert(top);
        }
    }

    // Whether the document `doc` is at a fragment: it has a target element (§7.4.6.4 its indicated part), connected or not.
    pub(crate) fn at_fragment(&self, doc: NodeId) -> bool {
        self.get(doc).filter(|d| d.kind == NodeKind::Document).is_some_and(|d| self.target_element_of(d.realm, doc).is_some())
    }

    // A dropped or begun-again realm's documents are gone, and their candidates with them; so are the dialogs' records
    // of what they gave focus back to.
    pub(crate) fn forget_dead_focus_records(&mut self) {
        let mut docs = std::mem::take(&mut self.autofocus.docs);
        docs.retain(|&top, _| self.get(top).is_some());
        self.autofocus.docs = docs;
        let mut pending = std::mem::take(&mut self.autofocus.pending);
        pending.retain(|&top| self.get(top).is_some());
        self.autofocus.pending = pending;
        let mut previous = std::mem::take(&mut self.previously_focused);
        previous.retain(|&dialog, &mut p| self.get(dialog).is_some() && self.get(p).is_some());
        self.previously_focused = previous;
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "autofocusInsert", insert_op);
    // (…and the flag, a view on the isolate's one buffer)
    let store = {
        let autofocus = &mut crate::dom::dom(scope).arena.autofocus;
        let seen = autofocus.seen;
        autofocus.flag.get_or_insert_with(|| v8::ArrayBuffer::new_backing_store_from_vec(vec![u8::from(seen)]).make_shared()).clone()
    };
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    if let (Some(view), Some(key)) = (v8::Uint8Array::new(scope, buffer, 0, 1), v8::String::new(scope, "autofocusSeen")) {
        ns.set(scope, key.into(), view.into());
    }
}

// __dom.autofocusInsert(nid) -> whether a flush is owed: HTML's autofocus insertion steps for the inserted node — "Let
// target be the element's node document. If target is not fully active, then return. If target's active sandboxing
// flag set has the sandboxed automatic features browsing context flag, then return. If the allow focus steps given target
// return false, then return. Let topDocument be target's node navigable's top-level traversable's active document"
// (`autofocus_insert`) — and nothing in a document of another origin than any of those round its frame, whatever its frame's
// `allow` grants it (Chrome 159, Firefox 162, 2026-12-28; HTML says so by the focus steps alone, their feature's default
// allowlist 'self').
fn insert_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(node) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(realm) = arena.document_realm_of(node) else { return rv.set_bool(false) };
    let active = arena.realm_document(realm).is_some_and(|d| arena.document_fully_active(d));
    if !active || arena.sandboxed(realm, crate::sandbox::AUTOMATIC_FEATURES) || !crate::focus::allow_focus_steps(arena, realm) {
        return rv.set_bool(false);
    }
    let top = arena.top_level_realm(realm);
    if !arena.ancestor_realms(realm).into_iter().all(|ancestor| crate::realm_location::realms_same_origin(scope, realm, ancestor)) {
        return rv.set_bool(false);
    }
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(top) = arena.realm_document(top) else { return rv.set_bool(false) };
    rv.set_bool(arena.autofocus_insert(top, node));
}

// The end of the dialog focusing steps and the popover focusing steps, `control` focused: its top-level document's
// autofocus processed — no candidate takes focus from it after — where that document is of its document's origin.
pub(crate) fn processed_for(scope: &mut v8::PinScope<'_, '_>, control: NodeId) {
    let arena = &crate::dom::dom(scope).arena;
    let Some(realm) = arena.get(control).map(|n| n.realm) else { return };
    let top = arena.top_level_realm(realm);
    let Some(top_doc) = arena.realm_document(top) else { return };
    if crate::realm_location::realms_same_origin(scope, realm, top) {
        crate::dom::dom(scope).arena.autofocus_processed(top_doc);
    }
}

#[cfg(test)]
mod tests {
    use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
    use web_atoms::ns;

    fn node(arena: &mut RealmArena, parent: Option<NodeId>, kind: NodeKind, name: &str, attrs: &[&str]) -> NodeId {
        let mut n = NodeData::of_kind(kind, Vec::new());
        n.local_name = name.into();
        n.ns = ns!(html);
        n.attributes = attrs.iter().map(|a| (a.to_string(), String::new())).collect();
        arena.create(n, parent)
    }

    #[test]
    fn candidates_in_order_once() {
        let mut arena = RealmArena::default();
        let doc = node(&mut arena, None, NodeKind::Document, "", &[]);
        let body = node(&mut arena, Some(doc), NodeKind::Element, "body", &[]);
        let a = node(&mut arena, Some(body), NodeKind::Element, "input", &["autofocus"]);
        let b = node(&mut arena, Some(body), NodeKind::Element, "input", &["autofocus"]);
        node(&mut arena, Some(body), NodeKind::Element, "input", &[]);
        // (…a subtree's in tree order; one inserted again goes to the end)
        assert!(arena.autofocus_insert(doc, body));
        assert!(arena.autofocus_insert(doc, a));
        assert_eq!(arena.autofocus_next(doc, false), Some(b));
        assert_eq!(arena.autofocus_next(doc, false), Some(a));
        assert_eq!(arena.autofocus_next(doc, false), None);
        // (…with focus taken, processed: nothing after)
        assert!(arena.autofocus_insert(doc, a));
        assert_eq!(arena.autofocus_next(doc, true), None);
        assert!(!arena.autofocus_insert(doc, b));
        assert_eq!(arena.autofocus_next(doc, false), None);
    }
}
