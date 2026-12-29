// The `Link` headers of a document's response (HTML "process link headers"): the engine's parse of them (RFC 8288 §3)
// and what is obtained of them: a preload's resource, into its document's map of them (preload_map.rs), as a `<link>` of the
// same attributes obtains it (link_loads.rs).

use crate::dom::{nid_arg, realm, realm_id, register};
use crate::token_list::{link_types, LINK_MODULEPRELOAD, LINK_PREFETCH, LINK_PRELOAD, LINK_STYLESHEET};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "processLinkHeaders", process_link_headers_op);
}

// A link of a header: its target URI, and its parameters, each by its lowercased name.
#[derive(Debug, PartialEq)]
struct HeaderLink {
    target: String,
    parameters: Vec<(String, String)>,
}
impl HeaderLink {
    fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

// The links of a header's value `value`, its fields combined (RFC 8288 §B.2 "parsing a link field value"): one that does
// not begin with a target between angle brackets ends them, what follows it being none; a parameter written twice is the first.
fn parse(value: &str) -> Vec<HeaderLink> {
    let ows = |c: char| c == ' ' || c == '\t';
    let mut links = Vec::new();
    let mut rest = value.trim_start_matches(|c| ows(c) || c == ',');
    while let Some((target, after)) = rest.strip_prefix('<').and_then(|r| r.split_once('>')) {
        let mut link = HeaderLink { target: target.to_owned(), parameters: Vec::new() };
        rest = after.trim_start_matches(ows);
        // (…up to the comma that ends the link, one in a quoted value none of its ends)
        while let Some(after) = rest.strip_prefix(';') {
            let after = after.trim_start_matches(ows);
            let (name, after) = after.split_at(after.find([' ', '\t', '=', ';', ',']).unwrap_or(after.len()));
            rest = after.trim_start_matches(ows);
            let mut value = String::new();
            if let Some(after) = rest.strip_prefix('=') {
                (value, rest) = parameter_value(after.trim_start_matches(ows));
            }
            let name = name.to_ascii_lowercase();
            if !name.is_empty() && link.parameter(&name).is_none() {
                link.parameters.push((name, value));
            }
            rest = rest.trim_start_matches(|c| c != ';' && c != ',');
        }
        links.push(link);
        rest = rest.trim_start_matches(|c| c != ',').trim_start_matches(|c| ows(c) || c == ',');
    }
    links
}
// …a parameter's value at the start of `input`, and what follows it: a quoted string's, its escapes undone, or the
// characters up to the parameter's end.
fn parameter_value(input: &str) -> (String, &str) {
    let Some(quoted) = input.strip_prefix('"') else {
        let end = input.find([';', ',']).unwrap_or(input.len());
        return (input[..end].trim_end().to_owned(), &input[end..]);
    };
    let (mut value, mut chars) = (String::new(), quoted.chars());
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => value.extend(chars.next()),
            _ => value.push(c),
        }
    }
    (value, chars.as_str())
}

// The link types a header's link is processed for (HTML's "process a link header" steps): a preload's — and a modulepreload's
// and a prefetch's, which HTML has do nothing, Chrome 159 and Firefox 162 what a `<link>` does (measured 2026-12-30). A
// style sheet's neither HTML nor Chrome has do anything, Firefox alone; a preconnect's shows nothing.
const PROCESSED: u32 = LINK_PRELOAD | LINK_MODULEPRELOAD | LINK_PREFETCH;
// …and the attributes of a `<link>` one has (HTML "apply link options from parsed header attributes").
const ATTRIBUTES: [&str; 10] = ["as", "crossorigin", "imagesizes", "imagesrcset", "integrity", "media", "nonce", "referrerpolicy", "rel", "type"];

// __dom.processLinkHeaders(docNid, value, host) -> the steps (link_loads.rs `LINK_LOAD_*`) of the links of the `Link` headers
// of the calling realm's document's response, `value` their fields combined, processed as the document is made — before its
// parse, its viewport known, so both of HTML's phases at once. One that names no destination leaves those after it be, where
// HTML ends there (Chrome and Firefox), and one with an `anchor`, a link of something else than the document, is none (they too).
fn process_link_headers_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(doc), Ok(host)) = (nid_arg(scope, &args, 0), v8::Local::<v8::Function>::try_from(args.get(2))) else { return };
    let value = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let mut steps = Vec::new();
    for link in parse(&value) {
        let rel = link_types(link.parameter("rel").unwrap_or(""));
        if rel & PROCESSED == 0 || rel & LINK_STYLESHEET != 0 || link.parameter("anchor").is_some() {
            continue;
        }
        let (el, held) = crate::editing::make_element(scope, cid, doc, "link");
        if let Some(n) = realm(scope, cid).get_mut(el) {
            n.set_attribute("href", &link.target);
            for (name, value) in link.parameters.iter().filter(|(name, _)| ATTRIBUTES.contains(&name.as_str())) {
                n.set_attribute(name, value);
            }
        }
        if crate::link_loads::header_link_begin(scope, cid, host, (el, held), &mut steps).is_err() {
            return;
        }
    }
    rv.set(crate::link_loads::steps_value(scope, &steps));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(target: &str, parameters: &[(&str, &str)]) -> HeaderLink {
        HeaderLink { target: target.to_owned(), parameters: parameters.iter().map(|&(n, v)| (n.to_owned(), v.to_owned())).collect() }
    }

    #[test]
    fn parses_a_links_target_and_its_parameters() {
        assert_eq!(parse("</a.css>; rel=preload; as=style; nopush"), [link("/a.css", &[("rel", "preload"), ("as", "style"), ("nopush", "")])]);
        assert_eq!(parse(" < /a >;REL = \"x \\\"y\\\"\" ;rel=z"), [link(" /a ", &[("rel", "x \"y\"")])]);
    }

    #[test]
    fn parses_every_link_a_comma_ends() {
        let two = [link("/a,b", &[("imagesrcset", "x 1x, y 2x"), ("as", "image")]), link("/c", &[])];
        assert_eq!(parse("</a,b>; imagesrcset=\"x 1x, y 2x\"; as=image,, </c>"), two);
        assert_eq!(parse("</c>;, x"), [link("/c", &[])]);
        assert!(parse("").is_empty() && parse("/a; rel=preload").is_empty() && parse("</a").is_empty());
    }
}
