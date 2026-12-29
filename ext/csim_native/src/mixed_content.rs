// Mixed Content (https://w3c.github.io/webappsec-mixed-content/) of a document's or a worker's requests: one to an http
// URL that is not potentially trustworthy, its client's context one that prohibits mixed security contexts, is made of
// https in its place where it is for an image, an audio or a video (§4.1), or where its document's policy has
// `upgrade-insecure-requests` (Upgrade Insecure Requests §3.2), and else is a network error (§4.4) — an image's that a
// `srcset` or a `<picture>` selects among them. A context prohibits them where its own origin's scheme is
// https, or that of a document above it: the text has a loopback origin's http page prohibit them too, whose images,
// scripts, frames and fetches of another host Chrome 159 and Firefox 162 both load (2026-12-29). An image of an IP address, which
// §4.1 has blocked, both show, Firefox over https as here and Chrome as it is. A top-level
// navigation is never mixed content; a `WindowClient.navigate()` asks of its own (navigables.rs `client_navigation`).

use crate::dom::{NodeId, RealmArena};

// Whether a context of the URL or the origin `of` prohibits mixed security contexts by itself.
fn prohibits(of: &str) -> bool {
    of.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https:"))
}
// Whether `url` is one that such a context may not ask for as it is.
fn insecure(url: &str) -> bool {
    url.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http:")) && !crate::url_ops::potentially_trustworthy_url(url)
}

// What becomes of a request.
pub(crate) enum Verdict {
    Allowed,
    // …made of this URL in its place.
    Upgraded(String),
    Blocked,
}
// …for `url` and of `destination`, `contexts` the URLs or origins of its client and of the documents above it, `upgrades`
// whether its policy has it upgraded whatever it is for.
pub(crate) fn judge<'c>(url: &str, destination: &str, contexts: impl IntoIterator<Item = &'c str>, upgrades: bool) -> Verdict {
    if !insecure(url) || !contexts.into_iter().any(prohibits) {
        return Verdict::Allowed;
    }
    if upgrades || matches!(destination, "image" | "audio" | "video") {
        Verdict::Upgraded(upgraded(url))
    } else {
        Verdict::Blocked
    }
}
pub(crate) fn upgraded(url: &str) -> String {
    format!("https{}", &url[4..])
}

impl RealmArena {
    // Whether a request of realm `realm`'s document for `url` is mixed content, whatever its destination and its policy make
    // of it.
    pub(crate) fn mixed_content(&self, realm: i32, url: &str) -> bool {
        insecure(url)
            && std::iter::once(realm)
                .chain(self.ancestor_realms(realm))
                .any(|r| self.realm_state(r).is_some_and(|s| prohibits(s.location.origin())))
    }
    // …and one blocked, its policy upgrading none.
    pub(crate) fn mixed_content_blocked(&self, realm: i32, url: &str) -> bool {
        self.mixed_content(realm, url) && !self.upgrades_insecure_requests(realm)
    }
    // …for the image element `el`, one that is blocked: selected by a `srcset` or a `<picture>` (Fetch's initiator
    // "imageset").
    pub(crate) fn mixed_image_set(&self, realm: i32, el: NodeId, url: &str) -> bool {
        self.mixed_content_blocked(realm, url) && crate::image_requests::uses_srcset_or_picture(self, el)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges_by_scheme_and_destination() {
        let blocked = |url, contexts: &[&str]| matches!(judge(url, "script", contexts.iter().copied(), false), Verdict::Blocked);
        assert!(blocked("http://a.test/x.js", &["https://a.test"]));
        assert!(blocked("http://a.test/x.js", &["http://b.test", "https://a.test"]));
        assert!(!blocked("https://a.test/x.js", &["https://a.test"]));
        assert!(!blocked("http://a.test/x.js", &["http://a.test"]));
        assert!(!blocked("http://a.test/x.js", &["http://127.0.0.1"]));
        assert!(!blocked("http://localhost/x.js", &["https://a.test"]));
        assert!(matches!(judge("http://a.test:81/i.png", "image", ["https://a.test"], false), Verdict::Upgraded(url) if url == "https://a.test:81/i.png"));
        assert!(matches!(judge("http://a.test/x.js", "script", ["https://a.test"], true), Verdict::Upgraded(_)));
    }
}
