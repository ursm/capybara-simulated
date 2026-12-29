// Mixed Content (https://w3c.github.io/webappsec-mixed-content/) and Upgrade Insecure Requests of a document's or a worker's
// requests: one to an http URL that is not potentially trustworthy is made of https in its place where its document's policy
// has `upgrade-insecure-requests` (Upgrade Insecure Requests §4.1), an http page's too, or where its client's context is one
// that prohibits mixed security contexts and it is for an image, an audio or a video (Mixed Content §4.1), and in such a
// context else is a network error (§4.4) — an image's that a `srcset` or a `<picture>` selects among them. A context prohibits them where its own origin's scheme is
// https, or that of a document above it: the text has a loopback origin's http page prohibit them too, whose images,
// scripts, frames and fetches of another host Chrome 159 and Firefox 162 both load (2026-12-29). An image of an IP address, which
// §4.1 has blocked, both show, Firefox over https as here and Chrome as it is. A top-level
// navigation is never mixed content; a `WindowClient.navigate()` asks of its own (navigables.rs `client_navigation`).

use crate::dom::{NodeId, RealmArena};

// How a policy with `upgrade-insecure-requests` upgrades them: `loopback_stand_in` whether the session's default host stands
// for the loopback one, to which an http page's request stays as it is (url_ops.rs `stands_for_loopback`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Upgrading {
    pub(crate) loopback_stand_in: bool,
}
impl Upgrading {
    fn applies(self, url: &str) -> bool {
        insecure(url) && !(self.loopback_stand_in && crate::url_ops::stands_for_loopback(url))
    }
    // …of a navigation of a top-level traversable to `url` by a document of the origin `source`: a form's submission's
    // (`form`), or one to that origin's host and port, whatever its scheme (§4.1's "upgrade insecure navigations set") — a link
    // to another stays.
    pub(crate) fn navigation(self, url: &str, source: Option<&str>, form: bool) -> Verdict {
        let authority = |origin: &str| origin.split_once("://").map(|(_, authority)| authority.to_owned());
        let own = || crate::referrer::http_origin(url).as_deref().and_then(authority).is_some_and(|to| source.and_then(authority) == Some(to));
        if self.applies(url) && (form || own()) { Verdict::Upgraded(upgraded(url)) } else { Verdict::Allowed }
    }
}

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
// …for `url` and of `destination`, `contexts` the URLs or origins of its client and of the documents above it, `upgrading`
// how its policy has it upgraded whatever it is for, none where it has not.
pub(crate) fn judge<'c>(url: &str, destination: &str, contexts: impl IntoIterator<Item = &'c str>, upgrading: Option<Upgrading>) -> Verdict {
    if !insecure(url) {
        return Verdict::Allowed;
    }
    if !contexts.into_iter().any(prohibits) {
        return if upgrading.is_some_and(|u| u.applies(url)) { Verdict::Upgraded(upgraded(url)) } else { Verdict::Allowed };
    }
    if upgrading.is_some() || upgradeable(destination) {
        Verdict::Upgraded(upgraded(url))
    } else {
        Verdict::Blocked
    }
}
// Whether mixed content of the destination is made of https in its place, whatever the policy (Mixed Content §4.1).
fn upgradeable(destination: &str) -> bool {
    matches!(destination, "image" | "audio" | "video")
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
    // …a request of `destination` that is a network error, and so none a service worker is offered.
    pub(crate) fn mixed_content_refused(&self, realm: i32, url: &str, destination: &str) -> bool {
        !upgradeable(destination) && self.mixed_content_blocked(realm, url)
    }
    // The URL a navigation of realm `target`'s navigable to `url` by realm `source`'s document has its request made of in its
    // place, none where it is made of `url` (navigate.rs `mixed_content`).
    pub(crate) fn upgraded_navigation(&self, source: i32, target: i32, url: &str) -> Option<String> {
        if !insecure(url) {
            return None;
        }
        let above = self.ancestor_realms(target);
        if !std::iter::once(&source).chain(&above).any(|&r| self.upgrades_by_itself(r)) {
            return None;
        }
        let upgrading = Upgrading { loopback_stand_in: self.loopback_stand_in(source) };
        let origin = |r: i32| self.realm_state(r).map(|s| s.location.origin());
        let verdict = match above.is_empty() {
            true => upgrading.navigation(url, origin(source), false),
            false => judge(url, "iframe", above.iter().filter_map(|&r| origin(r)), Some(upgrading)),
        };
        if let Verdict::Upgraded(url) = verdict { Some(url) } else { None }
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
        let blocked = |url, contexts: &[&str]| matches!(judge(url, "script", contexts.iter().copied(), None), Verdict::Blocked);
        assert!(blocked("http://a.test/x.js", &["https://a.test"]));
        assert!(blocked("http://a.test/x.js", &["http://b.test", "https://a.test"]));
        assert!(!blocked("https://a.test/x.js", &["https://a.test"]));
        assert!(!blocked("http://a.test/x.js", &["http://a.test"]));
        assert!(!blocked("http://a.test/x.js", &["http://127.0.0.1"]));
        assert!(!blocked("http://localhost/x.js", &["https://a.test"]));
        assert!(matches!(judge("http://a.test:81/i.png", "image", ["https://a.test"], None), Verdict::Upgraded(url) if url == "https://a.test:81/i.png"));
        let upgrading = |loopback_stand_in| Some(Upgrading { loopback_stand_in });
        assert!(matches!(judge("http://a.test/x.js", "script", ["https://a.test"], upgrading(false)), Verdict::Upgraded(_)));
        assert!(matches!(judge("http://a.test/x.js", "script", ["http://a.test"], upgrading(true)), Verdict::Upgraded(_)));
        assert!(matches!(judge("http://localhost/x.js", "script", ["http://a.test"], upgrading(false)), Verdict::Allowed));
        assert!(matches!(judge("http://www.example.com/x.js", "script", ["http://www.example.com"], upgrading(true)), Verdict::Allowed));
        assert!(matches!(judge("http://www.example.com/x.js", "script", ["http://www.example.com"], upgrading(false)), Verdict::Upgraded(_)));
    }

    #[test]
    fn upgrades_a_navigation_of_the_page_by_its_origin() {
        let from = |source, url, form| matches!(Upgrading { loopback_stand_in: false }.navigation(url, Some(source), form), Verdict::Upgraded(_));
        let upgraded = |url, form| from("http://a.test", url, form);
        assert!(upgraded("http://a.test/x", false) && from("https://a.test", "http://a.test/x", false));
        assert!(!upgraded("http://a.test:8080/x", false));
        assert!(!upgraded("http://b.test/x", false));
        assert!(upgraded("http://b.test/x", true));
        assert!(!upgraded("http://127.0.0.1/x", true));
    }
}
