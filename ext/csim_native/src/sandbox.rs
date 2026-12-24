// A document's sandboxing flag set (HTML §7.6.5): what its container's `sandbox` attribute and every `sandbox` directive
// of its response's Content-Security-Policy restrict — each source a flag set of its own ("parse a sandboxing
// directive"), the document's their union, with the flags its parent's document has (HTML "determine the creation
// sandboxing flags") — one bit each.

const ASCII_WS: [char; 5] = ['\t', '\n', '\x0c', '\r', ' '];

pub(crate) const NAVIGATION: u32 = 1 << 0;
pub(crate) const AUXILIARY_NAVIGATION: u32 = 1 << 1;
pub(crate) const TOP_LEVEL_NAVIGATION: u32 = 1 << 2;
pub(crate) const TOP_LEVEL_NAVIGATION_BY_USER_ACTIVATION: u32 = 1 << 3;
pub(crate) const PLUGINS: u32 = 1 << 4;
pub(crate) const ORIGIN: u32 = 1 << 5;
pub(crate) const FORMS: u32 = 1 << 6;
pub(crate) const POINTER_LOCK: u32 = 1 << 7;
pub(crate) const SCRIPTS: u32 = 1 << 8;
pub(crate) const AUTOMATIC_FEATURES: u32 = 1 << 9;
pub(crate) const DOCUMENT_DOMAIN: u32 = 1 << 10;
pub(crate) const PROPAGATES_TO_AUXILIARY: u32 = 1 << 11;
pub(crate) const MODALS: u32 = 1 << 12;
pub(crate) const ORIENTATION_LOCK: u32 = 1 << 13;
pub(crate) const PRESENTATION: u32 = 1 << 14;
pub(crate) const DOWNLOADS: u32 = 1 << 15;
pub(crate) const CUSTOM_PROTOCOLS_NAVIGATION: u32 = 1 << 16;
pub(crate) const STORAGE_ACCESS_BY_USER_ACTIVATION: u32 = 1 << 17;
// …and beside them, no flag of HTML's: whether the sandboxing is the top-level document's origin's doing, which its
// `allow-top-navigation` then speaks for (navigables.rs `ancestor_navigation_refused`; given by `frame_origins`, handed
// down with the flags).
pub(crate) const BY_TOP_LEVEL_ORIGIN: u32 = 1 << 18;

// HTML "parse a sandboxing directive": the flags a token list (an attribute's value, a directive's value) sets — every
// one, but those its tokens lift, split on ASCII whitespace and compared ASCII case-insensitively.
fn flags(tokens: &str) -> u32 {
    let has = |name: &str| tokens.split(ASCII_WS).any(|t| t.eq_ignore_ascii_case(name));
    let mut set = NAVIGATION | PLUGINS | DOCUMENT_DOMAIN;
    let mut unless = |token: bool, flag: u32| {
        if !token {
            set |= flag;
        }
    };
    unless(has("allow-popups"), AUXILIARY_NAVIGATION);
    unless(has("allow-top-navigation"), TOP_LEVEL_NAVIGATION);
    unless(has("allow-top-navigation-by-user-activation") || has("allow-top-navigation"), TOP_LEVEL_NAVIGATION_BY_USER_ACTIVATION);
    unless(has("allow-same-origin"), ORIGIN);
    unless(has("allow-forms"), FORMS);
    unless(has("allow-pointer-lock"), POINTER_LOCK);
    unless(has("allow-scripts"), SCRIPTS | AUTOMATIC_FEATURES);
    unless(has("allow-popups-to-escape-sandbox"), PROPAGATES_TO_AUXILIARY);
    unless(has("allow-modals"), MODALS);
    unless(has("allow-orientation-lock"), ORIENTATION_LOCK);
    unless(has("allow-presentation"), PRESENTATION);
    unless(has("allow-downloads"), DOWNLOADS);
    unless(
        has("allow-top-navigation-to-custom-protocols") || has("allow-popups") || has("allow-top-navigation"),
        CUSTOM_PROTOCOLS_NAVIGATION,
    );
    unless(has("allow-storage-access-by-user-activation"), STORAGE_ACCESS_BY_USER_ACTIVATION);
    set
}

// The popup sandboxing flag set of a window a document whose active sandboxing flag set is `own` opens: those flags,
// where they propagate to the auxiliary browsing contexts it opens — no `allow-popups-to-escape-sandbox` — else none
// (HTML "the rules for choosing a navigable").
pub(crate) fn popup_flags(own: u32) -> u32 {
    if own & PROPAGATES_TO_AUXILIARY != 0 { own } else { 0 }
}

// The flags a document its container's `sandbox` attribute (None for none) and its response's CSP (None for none)
// sandbox has of them — none where neither sandboxes it.
pub(crate) fn sandboxing(csp: Option<&str>, attribute: Option<&str>) -> u32 {
    let directives = csp.map(crate::csp::sandbox_values).unwrap_or_default();
    directives.iter().map(String::as_str).chain(attribute).fold(0, |set, s| set | flags(s))
}

// …and whether its origin is an opaque one of them.
pub(crate) fn opaque_origin(csp: Option<&str>, attribute: Option<&str>) -> bool {
    sandboxing(csp, attribute) & ORIGIN != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    // A Content-Security-Policy header's CSP list.
    fn header(value: &str) -> Option<String> {
        crate::csp::header_list(&[value.to_owned()], &[])
    }

    #[test]
    fn a_sandbox_restricts_unless_every_source_grants_the_origin() {
        assert!(!opaque_origin(None, None));
        assert!(opaque_origin(None, Some("")));
        assert!(!opaque_origin(None, Some("allow-scripts ALLOW-SAME-ORIGIN")));
        assert!(opaque_origin(header("default-src 'self'; SANDBOX allow-scripts").as_deref(), None));
        assert!(!opaque_origin(header("sandbox allow-same-origin; sandbox").as_deref(), None));
        assert!(opaque_origin(header("sandbox allow-same-origin, sandbox").as_deref(), Some("allow-same-origin")));
        assert!(!opaque_origin(header("script-src 'none'").as_deref(), None));
    }

    #[test]
    fn a_token_lifts_its_flags_and_no_source_none() {
        assert_eq!(sandboxing(None, None), 0);
        let all = sandboxing(None, Some(""));
        assert!(all & SCRIPTS != 0 && all & AUXILIARY_NAVIGATION != 0 && all & PROPAGATES_TO_AUXILIARY != 0);
        let scripts = sandboxing(None, Some("ALLOW-SCRIPTS\tallow-popups"));
        assert_eq!(scripts & (SCRIPTS | AUTOMATIC_FEATURES | AUXILIARY_NAVIGATION | CUSTOM_PROTOCOLS_NAVIGATION), 0);
        assert!(scripts & FORMS != 0 && scripts & ORIGIN != 0 && scripts & NAVIGATION != 0);
        assert_eq!(sandboxing(None, Some("allow-top-navigation")) & (TOP_LEVEL_NAVIGATION | TOP_LEVEL_NAVIGATION_BY_USER_ACTIVATION), 0);
        // (…two sources, their union: what either restricts)
        assert!(sandboxing(header("sandbox allow-scripts").as_deref(), Some("allow-forms")) & (SCRIPTS | FORMS) == SCRIPTS | FORMS);
    }
}
