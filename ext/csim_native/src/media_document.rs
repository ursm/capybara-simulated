// A media document (HTML §7.5.6 "read media"): what a navigation's response of an image, an audio or a video type is shown
// in — a document of the response's type, holding one element for its media. HTML leaves its markup to the user agent: this is
// Chrome 159's (2026-12-30), but for the zoom a click toggles in it — an image's an `<img>` of the document's URL, on its own
// under a title of its name and size, in a window in the middle of it and no larger; an audio's or a video's a `<video>`
// with controls, played at once.

use percent_encoding::percent_decode_str;

use crate::dom::{realm, realm_id};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "mediaDocumentBegin", begin_op);
    crate::dom::register(scope, ns, "mediaDocumentEnd", end_op);
}

// `s` as an attribute's value or a text in markup.
fn escaped(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}
// The name of the media at `url`: the last segment of its path.
fn name_of(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    percent_decode_str(path.rsplit('/').next().unwrap_or("")).decode_utf8_lossy().into_owned()
}

// The markup of the document at `url` of an image: `size` its natural one, none for data of no image; `framed` whether it is
// a frame's.
fn image_markup(url: &str, size: Option<[u32; 2]>, framed: bool) -> String {
    let title = size.map_or_else(String::new, |[w, h]| format!("<title>{} ({w}×{h})</title>", escaped(&name_of(url))));
    let (body, img) = if framed { ("", "") } else { (" background-color: rgb(14, 14, 14);", " position: absolute; inset: 0px; margin: auto; max-width: 100%; max-height: 100%; background-color: hsl(0, 0%, 90%);") };
    let url = escaped(url);
    format!(
        "<!DOCTYPE html><html style=\"height: 100%;\"><head><meta name=\"viewport\" content=\"width=device-width, minimum-scale=0.1\">{title}</head>\
         <body style=\"margin: 0px; height: 100%;{body}\"><img style=\"display: block;{img}\" src=\"{url}\"></body></html>"
    )
}
// …and of an audio or a video of the type `essence`.
fn player_markup(url: &str, essence: &str) -> String {
    let (url, essence) = (escaped(url), escaped(essence));
    format!(
        "<!DOCTYPE html><html><head><meta name=\"viewport\" content=\"width=device-width\"></head><body style=\"background-color: rgb(0, 0, 0);\">\
         <video controls autoplay name=\"media\" style=\"position: absolute; inset: 0px; margin: auto; max-width: 100%; max-height: 100%;\">\
         <source src=\"{url}\" type=\"{essence}\"></video></body></html>"
    )
}

// The body of the response realm `cid`'s media document is of, at `url`, for the element it is shown in: taken once, a later
// request for it the network's. HTML has the document show the response it was made of: Firefox 162 and, for an image,
// Chrome 159, which asks again for an audio or a video (2026-12-30).
pub(crate) fn take_body(arena: &mut crate::dom::RealmArena, url: &str) -> Option<Vec<u8>> {
    arena.media_document_body.take_if(|(of, _)| of == url).map(|(_, body)| body)
}

// __dom.mediaDocumentBegin(bytes, essence) -> the markup of the calling realm's document, of a response of the type `essence`
// whose body `bytes` is: an image's in the document's list of available images, for its `<img>` to take with no request —
// what is no image, or an audio or a video, kept for its element (`take_body`).
// Its Content Security Policy, which has no say in what the user agent makes of the response, waits for the end of its parse
// (`mediaDocumentEnd`).
fn begin_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let bytes = crate::blob_data::bytes_arg(scope, args.get(0)).unwrap_or_default();
    let essence = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let url = arena.location.href().to_owned();
    let framed = arena.top_level_realm(cid) != cid;
    arena.media_document_csp = Some(std::mem::take(&mut arena.csp));
    let (markup, shown) = if crate::mime::is_image(&essence) {
        let size = crate::image_requests::image_of_document(scope, cid, &url, &bytes);
        (image_markup(&url, size, framed), size.is_some())
    } else {
        (player_markup(&url, &essence), false)
    };
    realm(scope, cid).media_document_body = (!shown).then_some((url, bytes));
    rv.set(crate::subresource_obtain::text(scope, &markup));
}
// __dom.mediaDocumentEnd() — its elements made.
fn end_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if let Some(csp) = arena.media_document_csp.take() {
        arena.csp = csp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_media_document_is_named_by_its_url() {
        assert_eq!(name_of("http://a.test/dir/caf%C3%A9%20%22a%22.png?x=/y#z"), "café \"a\".png");
        let markup = image_markup("http://a.test/a%22&b.png", Some([3, 4]), true);
        assert!(markup.contains("<title>a&quot;&amp;b.png (3×4)</title>"), "{markup}");
        assert!(markup.contains("src=\"http://a.test/a%22&amp;b.png\""), "{markup}");
        assert!(!image_markup("http://a.test/a.png", None, false).contains("<title>"));
    }
}
