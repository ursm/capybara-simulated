// A document's or shadow root's `adoptedStyleSheets` (CSSOM §6.6): the list the bindings' ObservableArray reads and writes,
// and what the cascade takes of it — and the sheets a declarative shadow root's `shadowrootadoptedstylesheets` names.

use crate::dom::{dom, nid_arg, realm, realm_id, register, NodeId, RealmArena};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "adoptedSheetCount", count_op);
    register(scope, ns, "adoptedSheetAt", at_op);
    register(scope, ns, "adoptedSheetPut", put_op);
    register(scope, ns, "adoptedSheetsTruncate", truncate_op);
    register(scope, ns, "declarativeSheets", declarative_op);
}

// Whether the sheet `id` contributes rules at `screen`: its disabled flag clear, no style sheet set leaving it out, and
// its media list empty or matching — what a document's or a shadow root's `adoptedStyleSheets` hand its cascade of each.
pub(crate) fn applies_at(engine: Option<&crate::style::StyleEngine>, arena: &RealmArena, screen: crate::style::Screen, id: u32) -> bool {
    let Some(stored) = arena.sheets.get(id).filter(|s| !s.disabled && !s.set_excluded) else { return false };
    let media = String::from_utf16_lossy(&stored.media_text);
    media.is_empty() || crate::style::media_matches(engine, arena, screen, &media)
}
// A document's or shadow root's adopted sheets, in order: each one's id, of the store of `realm` — its node document's,
// every sheet's constructor document being that one (`put_op`). Their CSSStyleSheets, which the
// list keeps alive (the store lets an id go with its object: cssom.js `SHEET_DROPS`), are the root's handle's to hold
// (node_handle.rs `adopted_sheet_objects`). Kept beside the nodes, not in a realm's state: what the realm's cascade takes
// of the root after its owned sheets, and emptied as the root is adopted into another document (adopt.rs), none of
// whose sheets it can hold.
pub(crate) struct AdoptedSheets {
    pub(crate) realm: i32,
    ids: Vec<u32>,
}
impl RealmArena {
    // The adopted sheets of `root` the realm `cid` cascades — its list, where its sheets are of that realm's store — in
    // order…
    pub(crate) fn adopted_of(&self, root: NodeId, cid: i32) -> &[u32] {
        self.adopted_sheets.get(&root).filter(|list| list.realm == cid).map_or(&[], |list| list.ids.as_slice())
    }
}
// …and those of them that apply at `screen` (the arena entered in `cid`).
pub(crate) fn applying(engine: Option<&crate::style::StyleEngine>, arena: &RealmArena, screen: crate::style::Screen, root: NodeId, cid: i32) -> Vec<u32> {
    arena.adopted_of(root, cid).iter().copied().filter(|&id| applies_at(engine, arena, screen, id)).collect()
}
// __dom.adoptedSheetCount(root) -> the length of the document's or shadow root's `adoptedStyleSheets`…
fn count_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return rv.set_uint32(0) };
    rv.set_uint32(dom(scope).arena.adopted_sheets.get(&root).map_or(0, |list| list.ids.len() as u32));
}
// __dom.adoptedSheetAt(root, index) -> …the CSSStyleSheet at `index` in it, undefined past its end…
fn at_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ptr) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let index = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    if !dom(scope).arena.adopted_sheets.get(&root).is_some_and(|list| (index as usize) < list.ids.len()) {
        return;
    }
    // SAFETY: the handle lives while the object, an argument, does.
    let Some(objects) = crate::node_handle::adopted_sheet_objects(scope, unsafe { ptr.as_ref() }, false) else { return };
    if let Some(sheet) = objects.get_index(scope, index) {
        rv.set(sheet);
    }
}
// __dom.adoptedSheetPut(root, index, sheet, id, constructorDocNid) — …`sheet`, the engine's sheet `id`, at `index` in it — in
// place of the one there, or at its end (`index` its length) — as CSSOM's "set an indexed value" has it, `adoptedStyleSheets
// = […]`'s sheets and an index written alike: a constructed one, of the document the root is in, else a NotAllowedError (one
// an owned `<style>` / `<link>` has, its constructor document null; one built in another document, an iframe's) — and the
// cascade it moves stale…
fn put_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ptr) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let index = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let sheet = args.get(2);
    let id = args.get(3).uint32_value(scope).unwrap_or(0);
    let Some(constructor) = nid_arg(scope, &args, 4) else {
        return crate::clone::throw_named(scope, "NotAllowedError", "Can't adopt a non-constructed stylesheet");
    };
    if root_document(scope, root) != Some(constructor) {
        let words = "Failed to set the 'adoptedStyleSheets' property: Sheet constructed in a different document";
        return crate::clone::throw_named(scope, "NotAllowedError", words);
    }
    let d = dom(scope);
    let Some(realm) = d.arena.get(constructor).map(|n| n.realm) else { return };
    let list = d.arena.adopted_sheets.entry(root).or_insert_with(|| AdoptedSheets { realm, ids: Vec::new() });
    // (…a list another realm's store made none of this one's: its sheets were dropped as it was adopted)
    if list.realm != realm {
        *list = AdoptedSheets { realm, ids: Vec::new() };
    }
    let i = index as usize;
    if i < list.ids.len() {
        list.ids[i] = id;
    } else if i == list.ids.len() {
        list.ids.push(id);
    } else {
        return;
    }
    let length = list.ids.len() as u32;
    // SAFETY: the handle lives while the object, an argument, does.
    let Some(objects) = crate::node_handle::adopted_sheet_objects(scope, unsafe { ptr.as_ref() }, true) else { return };
    // (…defined, not set: a setter a page put on `Array.prototype` is never handed the array)
    let Some(key) = v8::String::new(scope, &index.to_string()) else { return };
    objects.create_data_property(scope, key.into(), sheet);
    set_array_length(scope, objects, length);
    moved(scope, root, constructor);
}
// __dom.adoptedSheetsTruncate(root, length) — …and its sheets past `length` gone, the cascade they moved stale.
fn truncate_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(ptr) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let length = args.get(1).uint32_value(scope).unwrap_or(0);
    let sheets = &mut dom(scope).arena.adopted_sheets;
    if length == 0 {
        sheets.remove(&root);
    } else if let Some(list) = sheets.get_mut(&root) {
        list.ids.truncate(length as usize);
    }
    // SAFETY: the handle lives while the object, an argument, does.
    if let Some(objects) = crate::node_handle::adopted_sheet_objects(scope, unsafe { ptr.as_ref() }, false) {
        set_array_length(scope, objects, length);
    }
    if let Some(doc) = root_document(scope, root) {
        moved(scope, root, doc);
    }
}
// …the array `objects` cut to `length` (none grown: a list's length only ever drops to its ids').
pub(crate) fn set_array_length(scope: &mut v8::PinScope<'_, '_>, objects: v8::Local<'_, v8::Array>, length: u32) {
    if objects.length() > length {
        let key = v8::String::new(scope, "length").unwrap();
        let value = v8::Integer::new_from_unsigned(scope, length);
        objects.set(scope, key.into(), value.into());
    }
}
// The document the document or shadow root `root` is in: itself, or its host's node document.
fn root_document(scope: &mut v8::PinScope<'_, '_>, root: NodeId) -> Option<NodeId> {
    if dom(scope).arena.get(root)?.kind == crate::dom::NodeKind::Document {
        return Some(root);
    }
    crate::node_handle::node_document_of(scope, root)
}
// The list of `root`, in the document `doc`, changed: the cascade it moves — a shadow root's, which its document's cascade key
// does not see, or a document's, where it is its realm's active one — stale (sheet_feed.rs `stale_cascade`).
pub(crate) fn moved(scope: &mut v8::PinScope<'_, '_>, root: NodeId, doc: NodeId) {
    let arena = &mut dom(scope).arena;
    let Some(cid) = arena.get(doc).map(|n| n.realm) else { return };
    let arena = realm(scope, cid);
    if root != doc || arena.realm_document(cid) == Some(doc) {
        arena.stale_cascade(cid, root != doc);
    }
}

// __dom.declarativeSheets(root, templateNid) -> `[text, url, …]`: the CSS of the sheets the `shadowrootadoptedstylesheets` of
// the template the declarative shadow root `root` is made of names, each with the URL it is of, for the bindings to construct
// and adopt; the attribute, as written, the root's from here (getHTML gives it back). None for a root in another document
// than the calling realm's (template contents' inert one), which can adopt no sheet constructed in this one.
// (…each specifier through the document's import map, a specifier it maps its address — one that resolves to none, a bare one
// no map has or one it maps to null, no sheet at all — and fetched as a CSS module script is (sheet_fetch.rs
// `css_module_text`, as the tentative WPT tests take the attribute: the module map's): a fetched one that fails — no
// `text/css`, or none to load — leaving its placeholder sheet empty (shadowrootadoptedstylesheets-async-fetch-failure), a
// `data:` / `blob:` one no sheet at all)
fn declarative_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (Some(root), Some(template)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    let arena = realm(scope, cid);
    let written = arena.get(template).and_then(|n| n.attr_units("shadowrootadoptedstylesheets").map(std::borrow::Cow::into_owned));
    let Some(written) = written else { return };
    let names = String::from_utf16_lossy(&written);
    if let Some(n) = arena.get_mut_quietly(root) {
        n.adopted_sheets_attr = Some(written.into_boxed_slice());
    }
    let doc = root_document(scope, root);
    let arena = realm(scope, cid);
    let Some(doc) = doc.filter(|&d| arena.realm_document(cid) == Some(d)) else { return };
    let base = arena.document_base_url(doc);
    let Some(host) = crate::dom::host_step(scope, "subresourceHost") else { return };
    let mut out: Vec<v8::Local<v8::Value>> = Vec::new();
    for specifier in names.split_ascii_whitespace() {
        let Some(url) = crate::module_map::resolve(scope, cid, specifier, &base) else { continue };
        // (…a network error, of one its document's Content Security Policy blocks)
        let css = if crate::csp::module_request_blocked(scope, cid, &crate::csp::Request { url: &url, destination: "style", ..Default::default() }) {
            None
        } else {
            let Ok(css) = crate::sheet_fetch::css_module_text(scope, cid, host, &url) else { return };
            css
        };
        let network = !matches!(crate::fetch_rules::fetch_route(&url, 0, ""), crate::fetch_rules::ROUTE_DATA | crate::fetch_rules::ROUTE_BLOB);
        let Some(css) = css.or_else(|| network.then(String::new)) else { continue };
        out.push(crate::subresource_obtain::text(scope, &css));
        out.push(crate::subresource_obtain::text(scope, &url));
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
