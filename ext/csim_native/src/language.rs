// The language of a node (HTML §3.2.6.2 "the lang and xml:lang attributes") — what `:lang()` matches — and its
// document's default language, which a node none of whose ancestors says one has: the pragma-set default language a
// `<meta http-equiv="content-language">` sets (§4.2.5.3), else the one its response's Content-Language header gives.

use web_atoms::ns;

use crate::document_state::TEXT_LANGUAGE;
use crate::dom::{nid_arg, realm_id, NodeId, NodeKind, RealmArena};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

impl RealmArena {
    // `:lang(ranges)`: the element's language matches a range (comma-joined, lowercased) equal to it, extended by it at
    // a subtag boundary, or `*`; an unknown language (lang="", or none at all) none.
    pub(crate) fn matches_lang(&self, id: NodeId, ranges: &str) -> bool {
        let Some(lang) = self.language_of(id).map(str::to_ascii_lowercase).filter(|l| !l.is_empty()) else { return false };
        ranges.split(',').map(str::trim).filter(|r| !r.is_empty()).any(|r| {
            r == "*" || r == lang || (lang.len() > r.len() && lang.starts_with(r) && lang.as_bytes()[r.len()] == b'-')
        })
    }
    // Whether the text of the element `id` is in Chinese or Japanese, by its language's primary subtag.
    pub(crate) fn in_chinese_or_japanese(&self, id: NodeId) -> bool {
        let primary = self.language_of(id).and_then(|tag| tag.split('-').next()).unwrap_or_default();
        ["zh", "ja"].iter().any(|code| primary.eq_ignore_ascii_case(code))
    }
    // "Determine the language of a node": the nearest shadow-including inclusive ancestor's `lang` in the XML namespace,
    // or an HTML or SVG one's own `lang` — else, at the top of a document's tree, that document's default language. A
    // tree in no document has none, where HTML gives a node with no parent element the default language too ("Otherwise
    // … the pragma-set default language"), as Firefox does — its node document's, which the arena, matching with no V8
    // scope, cannot reach (the node's object holds it); Chrome gives it none as here.
    pub(crate) fn language_of(&self, id: NodeId) -> Option<&str> {
        let mut cur = id;
        loop {
            let n = self.get(cur)?;
            if n.kind == NodeKind::Element {
                if let Some(v) = n.ns_attr(XML_NS, "lang") {
                    return Some(v);
                }
                if n.is_html() || n.ns == ns!(svg) {
                    if let Some(v) = n.plain_attr("lang") {
                        return Some(v);
                    }
                }
            }
            match self.shadow_including_parent(cur) {
                Some(p) => cur = p,
                None => return self.document_states.text(cur, TEXT_LANGUAGE).filter(|_| n.kind == NodeKind::Document),
            }
        }
    }

    // The Content-Language pragma of a `<meta>` inserted into a document — its tree, not a shadow tree in it: its
    // `content`, where it holds no comma, up to its first ASCII whitespace after any leading one, is the document's
    // pragma-set default language, where that is not empty. The last to run wins, and nothing undoes it: no removal, and
    // no attribute changed later, as HTML runs it on insertion alone (Firefox; Chrome runs it again on either attribute
    // changing, and takes the `content` as it stands, commas and whitespace and all). Whether it changed the language.
    pub(crate) fn content_language_steps(&mut self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.is_html_named("meta") && sets_content_language(n)) else { return false };
        let Some(content) = n.plain_attr("content").filter(|c| !c.contains(',')) else { return false };
        let Some(candidate) = content.split(|c: char| c.is_ascii_whitespace()).find(|t| !t.is_empty()).map(str::to_owned) else { return false };
        let root = self.root_of(id);
        if self.get(root).is_none_or(|r| r.kind != NodeKind::Document) || self.document_states.text(root, TEXT_LANGUAGE) == Some(candidate.as_str()) {
            return false;
        }
        self.document_states.set_text(root, TEXT_LANGUAGE, Some(candidate));
        self.mutations += 1;
        self.state_epoch += 1;
        self.generations.bump(crate::dom::GEN_STYLE_STATE);
        true
    }
}

// Whether a `<meta>` is in the Content language state: its `http-equiv` `content-language`, ASCII case-insensitively.
pub(crate) fn sets_content_language(n: &crate::dom::NodeData) -> bool {
    n.plain_attr("http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-language"))
}

// The language a Content-Language header gives a document (HTML "language of a node": "language information from a
// higher-level protocol"): its one language tag — none where it names none, or more than one, "in cases where the
// higher-level protocol reports multiple languages, the language of node is unknown" (Chrome takes the first of them,
// Firefox each).
pub(crate) fn language_of_header(value: &str) -> Option<String> {
    let mut tags = value.split(',').map(|t| t.trim_matches([' ', '\t'])).filter(|t| !t.is_empty());
    let tag = tags.next()?;
    tags.next().is_none().then(|| tag.to_owned())
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "contentLanguageSteps", content_language_steps_op);
}

// __dom.contentLanguageSteps(nid): a connected `<meta http-equiv="content-language">`'s steps
// (`content_language_steps`) — every element's language moved with its document's, so its style engine styles
// everything again.
fn content_language_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    if crate::dom::realm(scope, cid).content_language_steps(id) {
        if let Some(engine) = crate::dom::dom(scope).styles.get_mut(&cid) {
            engine.languages_moved();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_gives_one_language_or_none() {
        assert_eq!(language_of_header("de"), Some("de".to_owned()));
        assert_eq!(language_of_header(" en-US \t"), Some("en-US".to_owned()));
        assert_eq!(language_of_header("de, "), Some("de".to_owned()));
        assert_eq!(language_of_header("de, en"), None);
        assert_eq!(language_of_header(""), None);
        assert_eq!(language_of_header(" , "), None);
    }
}
