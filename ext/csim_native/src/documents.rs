// What a Document begins as (DOM §4.5 "create a document", HTML §7.5): the spec-empty one its constructor makes, an
// XMLDocument, the one a string is parsed into, `createHTMLDocument`'s and `createDocument`'s, a clone, the inert one
// template contents are in, and a window's own with the skeleton its loads graft onto. The objects are the bindings' to
// make (dom-nodes.js `documentNode`); the document a navigation loads is document_init.rs's.

use web_atoms::{ns, LocalName};

use crate::document_state::{
    ALLOWS_DECLARATIVE, HTML_DOCUMENT_BRAND, NO_BROWSING_CONTEXT, TEMPLATE_CONTENTS, TEXT_ABOUT_BASE, TEXT_BASE_OVERRIDE, TEXT_CONTENT_TYPE, TEXT_ENCODING, TEXT_URL, XML_DOCUMENT_BRAND,
};
use crate::dom::{nid_arg, realm_id, register, utf16_arg, NodeData, NodeId, NodeKind, RealmArena, STATE_XML_DOCUMENT};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "documentMade", document_made);
    register(scope, ns, "documentToParse", document_to_parse);
    register(scope, ns, "htmlDocumentMade", html_document_made);
    register(scope, ns, "xmlDocumentMade", xml_document_made);
    register(scope, ns, "windowDocumentMade", window_document_made);
    register(scope, ns, "inertTemplateDocument", inert_template_document_op);
    register(scope, ns, "setContentType", set_content_type_op);
}

impl RealmArena {
    // `doc`'s content type is `content_type` (none: text/html's, unsaid), and with it whether `doc` is an XML document.
    fn set_content_type(&mut self, doc: NodeId, content_type: Option<String>) {
        let xml = content_type.as_deref().is_some_and(crate::mime::is_xml);
        self.set_typed(doc, content_type, xml);
    }
    fn set_typed(&mut self, doc: NodeId, content_type: Option<String>, xml: bool) {
        self.document_states.set_text(doc, TEXT_CONTENT_TYPE, content_type);
        let had = self.get(doc).map_or(0, |n| n.state);
        let state = if xml { had | STATE_XML_DOCUMENT } else { had & !STATE_XML_DOCUMENT };
        if state != had {
            self.set_state(doc, state);
        }
    }
}

// __dom.setContentType(docNid, type) — the content type of a document a navigation makes, undefined for one whose load says
// none: an XML document where one of its type loads as one (mime.rs `document_kind`: a `text/foo+xml` is a text document),
// and then an XMLDocument, but of `application/xhtml+xml` (dom-nodes.js `setLoadedType`).
fn set_content_type_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let content_type = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let xml = content_type.as_deref().is_some_and(|t| crate::mime::document_kind(t) == crate::mime::DOCUMENT_XML);
    let branded = xml && content_type.as_deref() != Some("application/xhtml+xml");
    let arena = &mut crate::dom::dom(scope).arena;
    arena.document_states.set_flags(doc, XML_DOCUMENT_BRAND, branded);
    arena.document_states.set_flags(doc, HTML_DOCUMENT_BRAND, !branded);
    arena.set_typed(doc, content_type, xml);
}

// __dom.documentMade(docNid, brand) — a document with no browsing context: no children, its URL about:blank, its
// content type application/xml, its mode no-quirks and complete (document_state.rs's defaults); of the interface
// `brand` names (`XML_DOCUMENT_BRAND`, `HTML_DOCUMENT_BRAND`; 0, a Document alone).
fn document_made(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let brand = args.get(1).uint32_value(scope).unwrap_or(0) & (XML_DOCUMENT_BRAND | HTML_DOCUMENT_BRAND);
    let arena = &mut crate::dom::dom(scope).arena;
    arena.document_states.set_flags(doc, NO_BROWSING_CONTEXT | brand, true);
    arena.document_states.set_text(doc, TEXT_URL, Some("about:blank".into()));
    arena.set_content_type(doc, Some("application/xml".into()));
}

// __dom.documentToParse(docNid, contentType, url, declarative) — a document made (`documentMade`) for what a parse puts
// in it: DOMParser's, XMLHttpRequest's, `Document.parseHTMLUnsafe`'s, which allows declarative shadow roots
// (`declarative`). Its URL `url`, none for the about:blank it has.
fn document_to_parse(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let content_type = args.get(1).to_rust_string_lossy(scope);
    let url = (!args.get(2).is_null_or_undefined()).then(|| args.get(2).to_rust_string_lossy(scope)).filter(|url| !url.is_empty());
    let declarative = args.get(3).is_true();
    let arena = &mut crate::dom::dom(scope).arena;
    arena.set_content_type(doc, Some(content_type));
    if url.is_some() {
        arena.document_states.set_text(doc, TEXT_URL, url);
    }
    arena.document_states.set_flags(doc, ALLOWS_DECLARATIVE, declarative);
}

// A node of `data` the last child of `parent`, in the document `doc` (its object) whose tree `parent` is in, made by
// realm `cid`'s code.
fn append(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: v8::Local<'_, v8::Object>, parent: NodeId, data: NodeData) -> NodeId {
    let id = crate::dom::realm(scope, cid).create(data, Some(parent));
    // (…held by the tree it is in)
    drop(crate::node_handle::bare(scope, id, Some(doc), cid));
    id
}
fn append_element(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: v8::Local<'_, v8::Object>, parent: NodeId, name: &str) -> NodeId {
    append(scope, cid, doc, parent, NodeData { local_name: LocalName::from(name), ns: ns!(html), ..NodeData::of_kind(NodeKind::Element, Vec::new()) })
}
// The document an op is given as its first argument: its object and its node.
fn document_arg<'s>(scope: &mut v8::PinScope<'s, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Option<(v8::Local<'s, v8::Object>, NodeId)> {
    let object = v8::Local::<v8::Object>::try_from(args.get(0)).ok()?;
    Some((v8::Local::new(scope, object), crate::node_handle::nid_of(scope, args.get(0))?))
}

// __dom.htmlDocumentMade(document, title) — a document made (`documentMade`) filled as DOM "createHTMLDocument" fills
// its: an HTML document of a doctype and an `html` holding a `head`, with a `title` of the text `title` unless that is
// undefined, and a `body`.
fn html_document_made(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some((object, doc)) = document_arg(scope, &args) else { return };
    let cid = realm_id(scope);
    let title = (!args.get(1).is_undefined()).then(|| utf16_arg(scope, args.get(1)));
    crate::dom::dom(scope).arena.set_content_type(doc, Some("text/html".into()));
    let doctype = NodeData { doctype_ids: Some(Box::default()), ..NodeData::of_kind(NodeKind::Other, "html".encode_utf16().collect()) };
    append(scope, cid, object, doc, doctype);
    let html = append_element(scope, cid, object, doc, "html");
    let head = append_element(scope, cid, object, html, "head");
    if let Some(title) = title {
        let element = append_element(scope, cid, object, head, "title");
        append(scope, cid, object, element, NodeData::of_kind(NodeKind::Text, title));
    }
    append_element(scope, cid, object, html, "body");
}

// __dom.xmlDocumentMade(docNid, namespace) — a document made (`documentMade`) of the content type DOM "createDocument"
// gives its by the namespace it is asked for.
fn xml_document_made(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let content_type = match web_atoms::Namespace::from(args.get(1).to_rust_string_lossy(scope)) {
        ns!(html) => "application/xhtml+xml",
        ns!(svg) => "image/svg+xml",
        _ => "application/xml",
    };
    crate::dom::dom(scope).arena.set_content_type(doc, Some(content_type.into()));
}

// __dom.windowDocumentMade(document, registryCode, registry) — a document made (`documentMade`) the calling realm's
// window's: an HTML document with a browsing context, its URL the window's location, its window's custom element
// registry its registry, loading — so a library that reads its readiness as it runs waits for DOMContentLoaded — and
// allowing declarative shadow roots; with the `html`, `head` and `body` every load of the realm grafts onto.
fn window_document_made(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some((object, doc)) = document_arg(scope, &args) else { return };
    let cid = realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    arena.set_content_type(doc, None);
    arena.document_states.set_text(doc, TEXT_URL, None);
    arena.document_states.set_flags(doc, NO_BROWSING_CONTEXT, false);
    arena.document_states.set_flags(doc, ALLOWS_DECLARATIVE, true);
    arena.document_states.lifecycle_mut(doc).ready = crate::document_lifecycle::READY_LOADING;
    if let Some(handle) = crate::node_handle::handle_of(scope, object.into()) {
        let code = args.get(1).uint32_value(scope).unwrap_or(0);
        // SAFETY: the handle lives while its object, an argument, does.
        unsafe { handle.as_ref() }.set_window_registry(scope, code, v8::Local::<v8::Object>::try_from(args.get(2)).ok());
    }
    let html = append_element(scope, cid, object, doc, "html");
    append_element(scope, cid, object, html, "head");
    append_element(scope, cid, object, html, "body");
}

impl RealmArena {
    // DOM "clone a single node"'s requirements of a Document, and HTML's cloning step: `copy`, just made, has `doc`'s
    // encoding, content type (its type with it), URL, mode and whether it allows declarative shadow roots, its base URL
    // overridden by the one `doc` has now, its about base URL `doc`'s. (Its origin is the realm's either way.)
    fn copy_document(&mut self, doc: NodeId, copy: NodeId) {
        // (…a window's document keeps no URL of its own, its realm's location: the copy, with no window, is given it)
        let (url, base) = (self.document_url(doc, false), self.document_base_url(doc));
        let states = &mut self.document_states;
        let [content_type, encoding, about_base] = [TEXT_CONTENT_TYPE, TEXT_ENCODING, TEXT_ABOUT_BASE].map(|field| states.text(doc, field).map(str::to_owned));
        states.set_text(copy, TEXT_URL, Some(url));
        states.set_text(copy, TEXT_ENCODING, encoding);
        states.set_text(copy, TEXT_ABOUT_BASE, about_base);
        states.set_text(copy, TEXT_BASE_OVERRIDE, Some(base));
        let (mode, declarative) = (states.mode(doc), states.flag(doc, ALLOWS_DECLARATIVE));
        states.set_mode(copy, mode);
        states.set_flags(copy, ALLOWS_DECLARATIVE, declarative);
        self.set_content_type(copy, content_type);
    }
}

// …`copy` (`copy_object`) made `doc`'s (`object`) so, and given its custom element registry where that is a scoped one.
pub(crate) fn copy(scope: &mut v8::PinScope<'_, '_>, object: v8::Local<'_, v8::Value>, doc: NodeId, copy_object: v8::Local<'_, v8::Object>, copy: NodeId) {
    crate::dom::dom(scope).arena.copy_document(doc, copy);
    let (Some(from), Some(to)) = (crate::node_handle::handle_of(scope, object), crate::node_handle::handle_of(scope, copy_object.into())) else { return };
    // SAFETY: each handle lives while its object, an argument, does.
    let (from, to) = unsafe { (from.as_ref(), to.as_ref()) };
    if crate::dom::dom(scope).arena.ce_reactions.is_scoped_registry(from.registry()) {
        crate::ce_reactions::copy_registry(scope, from, to);
        crate::dom::dom(scope).arena.document_states.mark_ce_initialized(copy);
    }
}

// HTML "appropriate template contents owner document" of `doc`: its associated inert template document — one with no
// browsing context, of its kind (HTML or XML) — made the first time one of its templates has contents, and kept in its
// rare data; an inert template document is its own.
pub(crate) fn inert_template_document<'s>(scope: &mut v8::PinScope<'s, '_>, doc: v8::Local<'_, v8::Object>) -> Option<v8::Local<'s, v8::Object>> {
    let nid = crate::node_handle::nid_of(scope, doc.into())?;
    if crate::dom::dom(scope).arena.document_states.flag(nid, TEMPLATE_CONTENTS) {
        return Some(v8::Local::new(scope, doc));
    }
    if let Some(kept) = template_document_slot(scope, doc, None) {
        return Some(kept);
    }
    let recv = v8::undefined(scope).into();
    let made = crate::dom::host_step(scope, "newDocument")?.call(scope, recv, &[])?;
    let inert = v8::Local::<v8::Object>::try_from(made).ok()?;
    let inert_nid = crate::node_handle::nid_of(scope, made)?;
    let arena = &mut crate::dom::dom(scope).arena;
    if crate::document_state::is_html(arena, Some(nid)) {
        arena.set_content_type(inert_nid, Some("text/html".into()));
    }
    arena.document_states.set_flags(inert_nid, TEMPLATE_CONTENTS, true);
    template_document_slot(scope, doc, Some(inert.into()));
    Some(inert)
}
// The inert template document `doc`'s rare data keeps — as `set` (undefined: none) leaves it.
fn template_document_slot<'s>(scope: &mut v8::PinScope<'s, '_>, doc: v8::Local<'_, v8::Object>, set: Option<v8::Local<'_, v8::Value>>) -> Option<v8::Local<'s, v8::Object>> {
    let handle = crate::node_handle::handle_of(scope, doc.into())?;
    // SAFETY: the handle lives while its object, the caller's, does.
    let record = crate::node_handle::rare_record(scope, unsafe { handle.as_ref() }, set.is_some())?;
    let key = v8::String::new(scope, "inertTemplateDocument")?;
    if let Some(value) = set {
        record.set(scope, key.into(), value)?;
    }
    record.get(scope, key.into()).and_then(|v| v8::Local::<v8::Object>::try_from(v).ok())
}
// …of the document `doc`, where one of its templates has had contents.
pub(crate) fn template_document_of(scope: &mut v8::PinScope<'_, '_>, doc: NodeId) -> Option<NodeId> {
    let object = v8::Local::<v8::Object>::try_from(crate::dom::node_value(scope, Some(doc))).ok()?;
    let kept = template_document_slot(scope, object, None)?;
    crate::node_handle::nid_of(scope, kept.into())
}
// …let go of as the next document loads into the Document object `doc`, which may be of the other kind.
pub(crate) fn forget_template_document(scope: &mut v8::PinScope<'_, '_>, doc: NodeId) {
    let object = crate::dom::node_value(scope, Some(doc));
    let Ok(object) = v8::Local::<v8::Object>::try_from(object) else { return };
    let none = v8::undefined(scope).into();
    template_document_slot(scope, object, Some(none));
}

// __dom.inertTemplateDocument(document) -> `inert_template_document`.
fn inert_template_document_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(doc) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    if let Some(inert) = inert_template_document(scope, doc) {
        rv.set(inert.into());
    }
}
