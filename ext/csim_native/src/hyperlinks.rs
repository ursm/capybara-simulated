// The URL an element's `href` content attribute is (HTML §4.6.4 HTMLHyperlinkElementUtils, §4.2.3 `base`): parsed
// against its node document's base URL in the document's encoding — not through the `URL` a page can replace — read a
// component at a time and written one at a time, the URL written back as the attribute.

use ada_url::Url;

use crate::dom::{nid_arg, register, NodeId};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "hyperlinkPart", hyperlink_part_op, context_id);
    register(scope, ns, "hyperlinkSet", hyperlink_set_op, context_id);
    register(scope, ns, "baseHref", base_href_op, context_id);
}

// An `<a>`'s or `<area>`'s url: none where it has no `href` or that is no URL.
fn url_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<Url> {
    let href = crate::dom::dom(scope).arena.get(el)?.plain_attr("href")?.to_owned();
    let doc = document_of(scope, el)?;
    crate::dom::dom(scope).arena.parse_document_url(doc, &href)
}
fn document_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<NodeId> {
    let doc = crate::editing::document_of(scope, el)?;
    crate::node_handle::nid_of(scope, doc.into())
}

// __dom.hyperlinkPart(elNid, part) -> the component `part` of the element's url as the URL interface names it, '' where
// it has none — but ':' for its protocol, and for its `href` the attribute as it is.
fn hyperlink_part_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let part = args.get(1).to_rust_string_lossy(scope);
    let text = match url_of(scope, el) {
        Some(url) => match part.as_str() {
            "href" => url.href().to_owned(),
            "origin" => url.origin(),
            "protocol" => url.protocol().to_owned(),
            "username" => url.username().to_owned(),
            "password" => url.password().to_owned(),
            "host" => url.host().to_owned(),
            "hostname" => url.hostname().to_owned(),
            "port" => url.port().to_owned(),
            "pathname" => url.pathname().to_owned(),
            "search" => url.search().to_owned(),
            "hash" => url.hash().to_owned(),
            _ => String::new(),
        },
        None if part == "protocol" => ":".to_owned(),
        None if part == "href" => {
            let units = crate::dom::dom(scope).arena.get(el).and_then(|n| n.plain_attr_units("href")).unwrap_or_default();
            return rv.set(crate::dom::utf16_value(scope, &units));
        }
        None => String::new(),
    };
    if let Some(text) = v8::String::new(scope, &text) {
        rv.set(text.into());
    }
}

// Whether a component's setter is for `url`: none of a host or a path where its path is opaque, nor of a username,
// password or port where it cannot have one.
fn takes(url: &Url, part: &str) -> bool {
    match part {
        "host" | "hostname" | "pathname" => !crate::url_ops::has_opaque_path(url),
        "username" | "password" | "port" => crate::url_ops::can_have_credentials(url),
        _ => true,
    }
}
// __dom.hyperlinkSet(elNid, part, value) -> what the `href` attribute is to be, the component `part` of the element's
// url set to `value` as the URL interface's setter sets it: the url as it was where that refuses the value, and null —
// the attribute left as it is — where the element has none or one the setter is not for (`takes`).
fn hyperlink_set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let part = args.get(1).to_rust_string_lossy(scope);
    let Some(mut url) = url_of(scope, el).filter(|url| takes(url, &part)) else { return };
    let value = crate::url_ops::usv(scope, args.get(2));
    crate::url_ops::set_part(&mut url, &part, &value);
    if let Some(href) = v8::String::new(scope, url.href()) {
        rv.set(href.into());
    }
}

// __dom.baseHref(baseNid) -> a `<base>`'s `href`: its content attribute ('' where absent) parsed against the document's
// FALLBACK base URL, which no `<base>` changes — a base's own href cannot resolve against itself — in the document's
// encoding; the value as it is where it is no URL.
fn base_href_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let units = crate::dom::dom(scope).arena.get(el).and_then(|n| n.plain_attr_units("href")).unwrap_or_default();
    let doc = document_of(scope, el);
    let arena = &crate::dom::dom(scope).arena;
    let url = doc.and_then(|doc| crate::url_ops::encoding_parse(&String::from_utf16_lossy(&units), Some(&arena.document_url(doc, true)), Some(arena.document_encoding(doc))));
    rv.set(match url {
        Some(url) => v8::String::new(scope, url.href()).map_or_else(|| v8::undefined(scope).into(), Into::into),
        None => crate::dom::utf16_value(scope, &units),
    });
}
