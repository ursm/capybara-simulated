// Content Security Policy (CSP Level 3, https://w3c.github.io/webappsec-csp/): a document's or a worker's CSP list
// (header-delivered, report-only, meta-added policies) and the checks made against it: a request's ("should request be
// blocked", §4.1), an element's inline behavior's (§4.2.3), a `javascript:` navigation's and a form submission's (§4.2.4),
// the documents that would frame a response's (frame-ancestors, §6.4.2), a `<base>`'s (§6.3.1), a string compiled to code
// (§4.4), a string at a Trusted Types sink and a Trusted Types policy's creation (trusted_types.rs). What a check finds violated is reported (§5.5): a `securitypolicyviolation` event queued at the element or the
// document — the realm's violations kept until the op that found them queues them (`flush`) — and then its delivery to
// where the policy says, its `report-uri`'s URLs or the endpoint its `report-to` names (reporting.rs). A report-only policy
// reports and blocks nothing. A document with no policy pays next to nothing: every check asks `Csp::is_empty` first, the code
// generation hook an isolate flag.
//
// The driver requests no web app manifest.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::dom::{NodeId, RealmArena};
use crate::mixed_content::Upgrading;
use crate::reporting::{strip_url, Outgoing, Reporting};
use crate::webcrypto::Hash;

const ASCII_WS: [char; 5] = ['\t', '\n', '\x0c', '\r', ' '];

// ── The CSP list as a policy container carries it ──
// One policy a line: `<disposition><source> <serialized policy>` — `E` enforce / `R` report, `H` header / `M` meta —
// after a line of the URL of the document it came with, `SO <url>`, where that is not its own document's: a local URL's
// document has its creator's CSP list, 'self' the creator's origin (§2.2: "a self-origin (an origin which is used when
// matching the 'self' keyword)"), and its `report-uri`s relative to the creator's URL.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Disposition {
    Enforce,
    Report,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Source {
    Header,
    Meta,
}

// "Parse a response's Content Security Policies" (§3.4): `enforce` the Content-Security-Policy values, `report` the
// -Report-Only ones; policies with no directive left out.
pub(crate) fn header_list(enforce: &[String], report: &[String]) -> Option<String> {
    let mut lines = Vec::new();
    for (tag, values) in [("EH ", enforce), ("RH ", report)] {
        // (…a value of several fields joined by newlines — Rack 2's — each field its own)
        for policy in values.iter().flat_map(|v| v.split(['\n', ','])) {
            let policy = policy.trim_matches(ASCII_WS);
            if !directives(policy).is_empty() {
                lines.push(format!("{tag}{policy}"));
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}
fn with_meta(list: Option<&str>, content: &str) -> Option<String> {
    let policy = content.trim_matches(ASCII_WS).replace(['\n', '\r'], " ");
    if directives(&policy).is_empty() {
        return None;
    }
    Some(match list {
        Some(list) => format!("{list}\nEM {policy}"),
        None => format!("EM {policy}"),
    })
}

// The `sandbox` values of the header-delivered enforced policies (sandbox is ignored in report-only and meta).
// (…a document's alone: a worker's script response sandboxes nothing. The directive's initialization, §6.3.2.1, returns
// "Blocked" for a worker without `allow-scripts` and `allow-same-origin`, under an open issue — w3c/webappsec-csp#279,
// "no browser enforces the sandbox directive on workers today" — and against WPT, `sandbox/shared-worker-sandbox.html` and
// `service-worker-sandbox.https.html`, whose workers run in the origin of their URL. Chrome 159 and Firefox 162 run every
// kind of worker, Chrome in an opaque origin, measured 2026-12-22)
pub(crate) fn sandbox_values(list: &str) -> Vec<String> {
    parse_list(list)
        .into_iter()
        .filter(|p| p.disposition == Disposition::Enforce && p.source == Source::Header)
        .filter_map(|p| p.directives.into_iter().find(|d| d.name == "sandbox").map(|d| d.tokens.join(" ")))
        .collect()
}

// The frame-ancestors directive's navigation response check (§6.4.2.1) of a frame's response from `url` that delivers the
// CSP list `list`, `ancestors` the origins of the documents above it: whether an enforced one blocks it — None where none is
// enforced. (…its self-origin the response's; an opaque ancestor's origin, which parses to no URL, matching nothing)
pub(crate) fn ancestors_blocked(list: &str, url: &str, ancestors: &[Option<String>]) -> Option<bool> {
    let policies = parse_list(list);
    let enforced: Vec<&Policy> = policies.iter().filter(|p| p.disposition == Disposition::Enforce && p.directive("frame-ancestors").is_some()).collect();
    (!enforced.is_empty()).then(|| refusing(&enforced, url, ancestors).next().is_some())
}
// …those of `policies` whose frame-ancestors it violates.
fn refusing<'p>(policies: &'p [&'p Policy], url: &str, ancestors: &'p [Option<String>]) -> impl Iterator<Item = &'p Policy> {
    let origin = Origin::of(url);
    let allowed = move |ancestor: &Option<String>, sources: &[Expression]| {
        ancestor.as_deref().and_then(UrlParts::of).is_some_and(|ancestor| list_matches(&ancestor, sources, origin.as_ref(), false))
    };
    policies.iter().copied().filter(move |p| p.directive("frame-ancestors").is_some_and(|d| !ancestors.iter().all(|a| allowed(a, &d.sources))))
}
// …and the reports of what it violates, of report-only ones too, sent to their endpoints alone: they are of no global —
// "no global exists: we haven't processed the navigation to create a Document yet" (§4.2.5) — which a document could see
// them by, or which would be their request's client: no `Referer`, no cookie and an opaque origin (Chrome's request but for
// its `Referer`, the framing page's; Firefox's names the response's origin, and keeps `Referer` and cookies back). Each of the response's URL, as
// Firefox has it, where Chrome says its origin alone, and what it blocked that URL, as §4.2.5 says, where Firefox names the
// ancestor. (…`status` the response's, `reporting` its endpoints, `stand_in` as `RealmArena::report_endpoint` has it)
pub(crate) fn ancestors_reports(list: &str, url: &str, status: u32, ancestors: &[Option<String>], reporting: &Reporting, stand_in: bool) -> Vec<Outgoing> {
    let policies = parse_list(list);
    let reported: Vec<&Policy> = policies.iter().filter(|p| !matches!(p.delivery, Delivery::Nowhere)).collect();
    let mut out = Vec::new();
    for policy in refusing(&reported, url, ancestors) {
        let document = strip_url(url);
        let violation = policy.violation("frame-ancestors", Resource::Url(url.to_owned()));
        let report = Report { document: document.clone(), referrer: String::new(), source: None, status, violation };
        match &policy.delivery {
            Delivery::Nowhere => {}
            Delivery::Uris(uris) => out.extend(endpoint_urls(uris, url).map(|to| Outgoing { url: to, endpoint: None, body: report.deprecated() })),
            Delivery::To(name) => out.extend(reporting.endpoint(name, stand_in).map(|(to, number)| Outgoing {
                url: to,
                endpoint: Some(number),
                body: crate::reporting::serialize("csp-violation", &document, crate::navigator::USER_AGENT, &report.body()),
            })),
        }
    }
    out
}

#[derive(Debug)]
pub(crate) struct Policy {
    text: String,
    directives: Vec<Directive>,
    disposition: Disposition,
    source: Source,
    delivery: Delivery,
}
// Where a policy's reports go (§5.5), beside the event every one fires: to the endpoint its `report-to` names, else to the
// URLs of its `report-uri`, as the directives have them — "report-uri only takes effect if report-to is not present",
// whether its endpoint is there or not.
#[derive(Clone, Debug)]
enum Delivery {
    Nowhere,
    To(String),
    Uris(Vec<String>),
}
#[derive(Debug)]
struct Directive {
    name: String,
    tokens: Vec<String>,
    sources: Vec<Expression>,
}

// "Parse a serialized CSP" (§2.2.1).
fn directives(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for token in text.split(';') {
        let token = token.trim_matches(ASCII_WS);
        // (…nor one whose value is outside the grammar's, "whitespace and VCHAR characters" (§2.3) — a control character —
        // which the algorithm takes and the grammar, WPT (`parsing/invalid-bytes.html`), Chrome and Firefox don't)
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic() || ASCII_WS.contains(&char::from(b))) {
            continue;
        }
        let mut parts = token.split(ASCII_WS).filter(|t| !t.is_empty());
        let Some(name) = parts.next().map(str::to_ascii_lowercase) else { continue };
        if out.iter().any(|(n, _)| *n == name) {
            continue;
        }
        out.push((name, parts.map(str::to_owned).collect()));
    }
    out
}
impl Policy {
    fn parse(text: &str, disposition: Disposition, source: Source) -> Policy {
        let mut directives: Vec<Directive> = directives(text)
            .into_iter()
            .map(|(name, tokens)| Directive { sources: tokens.iter().map(|t| Expression::parse(t)).collect(), name, tokens })
            .collect();
        if source == Source::Meta {
            directives.retain(|d| !matches!(d.name.as_str(), "report-uri" | "frame-ancestors" | "sandbox"));
        }
        let tokens = |name: &str| directives.iter().find(|d| d.name == name).map(|d| d.tokens.clone());
        let delivery = match (tokens("report-to"), tokens("report-uri")) {
            (Some(to), _) => Delivery::To(to.into_iter().next().unwrap_or_default()),
            (None, Some(uris)) => Delivery::Uris(uris),
            (None, None) => Delivery::Nowhere,
        };
        Policy { text: text.to_owned(), directives, disposition, source, delivery }
    }
    // …one of it: of `directive`, by `resource`.
    fn violation(&self, directive: &'static str, resource: Resource) -> Violation {
        Violation {
            policy: self.text.clone(),
            disposition: self.disposition,
            delivery: self.delivery.clone(),
            directive,
            resource,
            sample: String::new(),
            element: None,
        }
    }
    fn directive(&self, name: &str) -> Option<&Directive> {
        self.directives.iter().find(|d| d.name == name)
    }
    // "Should fetch directive execute" (§6.8.4): the first directive of `effective`'s fallback list it has.
    fn governing(&self, effective: &str) -> Option<&Directive> {
        fallback_list(effective).iter().find_map(|name| self.directive(name))
    }
    // Whether it has Trusted Types required at the injection sinks (`require-trusted-types-for 'script'` — so spelled:
    // Chrome 159 and Firefox 162 take no `'SCRIPT'`, which they do an `'ALLOW-DUPLICATES'`).
    fn requires_trusted_types(&self) -> bool {
        self.directive("require-trusted-types-for").is_some_and(|d| d.tokens.iter().any(|t| t == "'script'"))
    }
    // Whether its `trusted-types` refuses the creation of a policy named `name`, one of that name made already where
    // `duplicate`.
    fn refuses_trusted_type_policy(&self, name: &str, duplicate: bool) -> bool {
        let Some(d) = self.directive("trusted-types") else { return false };
        let has = |token: &str| d.tokens.iter().any(|t| t.eq_ignore_ascii_case(token));
        // (…a tt-policy-name of the grammar's characters alone, matched as it is spelled)
        let named = || !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-#=_/@.%".contains(&b)) && d.tokens.iter().any(|t| t == name);
        (duplicate && !has("'allow-duplicates'")) || !(has("*") || named())
    }
    // The algorithm a script-like request's response is reported by the hash of, of the directive that has it: the last
    // of `HASHES` it names.
    fn reported_hash(&self, destination: &str) -> Option<(&'static str, Hash)> {
        let directive = effective_directive(destination).filter(|_| script_like(destination))?;
        let d = self.governing(directive).filter(|d| directive == "script-src-elem" || d.name == "script-src")?;
        HASHES.into_iter().rev().find(|&(_, hash)| has_keyword(&d.sources, Keyword::ReportHash(hash)))
    }
    // "Does resource hint request violate policy?" (§6.7.2.2): a prefetch, no one directive's, allowed what any of the
    // policy's fetch directives allows — its `default-src` among them, which the algorithm's list of names leaves out but
    // its prose has ("governed by the union of servers allowed in all of a policy's directives' source lists", §6.1.3),
    // as Chrome and WPT (resource-hints/) have it.
    fn hint_allowed(&self, url: &UrlParts, origin: Option<&Origin>, redirected: bool) -> bool {
        const FETCH_DIRECTIVES: [&str; 14] = [
            "child-src", "connect-src", "default-src", "font-src", "frame-src", "img-src", "manifest-src", "media-src", "object-src",
            "script-src", "script-src-elem", "style-src", "style-src-elem", "worker-src",
        ];
        self.directives.iter().any(|d| FETCH_DIRECTIVES.contains(&d.name.as_str()) && list_matches(url, &d.sources, origin, redirected))
    }
}

const CAME_WITH: &str = "SO ";

pub(crate) fn parse_list(list: &str) -> Vec<Policy> {
    list.lines()
        .filter_map(|line| {
            let (tag, text) = line.split_at_checked(3)?;
            let (disposition, source) = match tag {
                "EH " => (Disposition::Enforce, Source::Header),
                "RH " => (Disposition::Report, Source::Header),
                "EM " => (Disposition::Enforce, Source::Meta),
                CAME_WITH => return None,
                _ => {
                    debug_assert!(false, "a CSP list line of no tag: {line:?}");
                    return None;
                }
            };
            Some(Policy::parse(text, disposition, source))
        })
        .collect()
}

// "Get fetch directive fallback list" (§6.8.3).
fn fallback_list(directive: &str) -> &'static [&'static str] {
    match directive {
        "script-src-elem" => &["script-src-elem", "script-src", "default-src"],
        "script-src-attr" => &["script-src-attr", "script-src", "default-src"],
        "style-src-elem" => &["style-src-elem", "style-src", "default-src"],
        "style-src-attr" => &["style-src-attr", "style-src", "default-src"],
        "worker-src" => &["worker-src", "child-src", "script-src", "default-src"],
        "connect-src" => &["connect-src", "default-src"],
        "manifest-src" => &["manifest-src", "default-src"],
        "object-src" => &["object-src", "default-src"],
        "frame-src" => &["frame-src", "child-src", "default-src"],
        "media-src" => &["media-src", "default-src"],
        "font-src" => &["font-src", "default-src"],
        "img-src" => &["img-src", "default-src"],
        "child-src" => &["child-src", "default-src"],
        "script-src" => &["script-src", "default-src"],
        "default-src" => &["default-src"],
        _ => &[],
    }
}

// "Get the effective directive for request" (§6.8.1).
pub(crate) fn effective_directive(destination: &str) -> Option<&'static str> {
    Some(match destination {
        "manifest" => "manifest-src",
        "object" | "embed" => "object-src",
        "frame" | "iframe" => "frame-src",
        "audio" | "track" | "video" => "media-src",
        "font" => "font-src",
        "image" => "img-src",
        "style" => "style-src-elem",
        "script" | "xslt" | "audioworklet" | "paintworklet" => "script-src-elem",
        "serviceworker" | "sharedworker" | "worker" => "worker-src",
        "report" => return None,
        _ => "connect-src",
    })
}
fn script_like(destination: &str) -> bool {
    matches!(destination, "script" | "audioworklet" | "paintworklet" | "serviceworker" | "sharedworker" | "worker" | "xslt")
}

#[derive(Debug, PartialEq)]
enum Expression {
    Keyword(Keyword),
    Nonce(String),
    Hash(Hash, String),
    Scheme(String),
    Host { scheme: Option<String>, host: String, port: Option<String>, path: Option<String> },
    Star,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyword {
    None,
    SelfOrigin,
    UnsafeInline,
    UnsafeEval,
    StrictDynamic,
    UnsafeHashes,
    ReportSample,
    WasmUnsafeEval,
    TrustedTypesEval,
    UnsafeAllowRedirects,
    ReportHash(Hash),
}

fn is_base64_value(s: &str) -> bool {
    let body = s.trim_end_matches('=');
    !body.is_empty() && s.len() - body.len() <= 2 && body.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_'))
}
const HASHES: [(&str, Hash); 3] =
    [("sha256", Hash::Sha256), ("sha384", Hash::Sha384), ("sha512", Hash::Sha512)];
fn hash_algorithm(name: &str) -> Option<Hash> {
    HASHES.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, h)| h)
}
fn is_scheme(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

impl Expression {
    fn parse(token: &str) -> Expression {
        if let Some(quoted) = token.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
            const KEYWORDS: [(&str, Keyword); 13] = [
                ("none", Keyword::None),
                ("self", Keyword::SelfOrigin),
                ("unsafe-inline", Keyword::UnsafeInline),
                ("unsafe-eval", Keyword::UnsafeEval),
                ("strict-dynamic", Keyword::StrictDynamic),
                ("unsafe-hashes", Keyword::UnsafeHashes),
                ("report-sample", Keyword::ReportSample),
                ("wasm-unsafe-eval", Keyword::WasmUnsafeEval),
                ("trusted-types-eval", Keyword::TrustedTypesEval),
                ("unsafe-allow-redirects", Keyword::UnsafeAllowRedirects),
                ("report-sha256", Keyword::ReportHash(Hash::Sha256)),
                ("report-sha384", Keyword::ReportHash(Hash::Sha384)),
                ("report-sha512", Keyword::ReportHash(Hash::Sha512)),
            ];
            if let Some(&(_, k)) = KEYWORDS.iter().find(|(name, _)| name.eq_ignore_ascii_case(quoted)) {
                return Expression::Keyword(k);
            }
            if let Some((prefix, value)) = quoted.split_once('-') {
                if prefix.eq_ignore_ascii_case("nonce") && is_base64_value(value) {
                    return Expression::Nonce(value.to_owned());
                }
                if let (Some(hash), true) = (hash_algorithm(prefix), is_base64_value(value)) {
                    return Expression::Hash(hash, value.to_owned());
                }
            }
            return Expression::Other;
        }
        if token == "*" {
            return Expression::Star;
        }
        if let Some(scheme) = token.strip_suffix(':').filter(|s| is_scheme(s)) {
            return Expression::Scheme(scheme.to_ascii_lowercase());
        }
        Expression::host(token).unwrap_or(Expression::Other)
    }
    fn host(token: &str) -> Option<Expression> {
        let (scheme, rest) = match token.split_once("://") {
            Some((scheme, rest)) if is_scheme(scheme) => (Some(scheme.to_ascii_lowercase()), rest),
            Some(_) => return None,
            None => (None, token),
        };
        let host_end = rest.find([':', '/']).unwrap_or(rest.len());
        let (host, mut rest) = rest.split_at(host_end);
        let labels = host.strip_prefix("*.").unwrap_or(host);
        let host_ok = host == "*"
            || (!labels.is_empty() && labels.strip_suffix('.').unwrap_or(labels).split('.').all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')));
        if !host_ok {
            return None;
        }
        let mut port = None;
        if let Some(after) = rest.strip_prefix(':') {
            let end = after.find('/').unwrap_or(after.len());
            let p = &after[..end];
            if !(p == "*" || (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))) {
                return None;
            }
            port = Some(p.to_owned());
            rest = &after[end..];
        }
        let path = (!rest.is_empty()).then(|| rest.to_owned());
        if path.as_deref().is_some_and(|p| p.contains([';', ','])) {
            return None;
        }
        Some(Expression::Host { scheme, host: host.to_ascii_lowercase(), port, path })
    }
}

struct UrlParts {
    scheme: String,
    host: Option<String>,
    port: Option<u16>,
    path: String,
}
impl UrlParts {
    fn of(url: &str) -> Option<UrlParts> {
        let u = ada_url::Url::parse(url, None).ok()?;
        let scheme = u.protocol().trim_end_matches(':').to_owned();
        let host = Some(u.hostname()).filter(|h| !h.is_empty()).map(|h| h.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase());
        Some(UrlParts { scheme, host, port: u.port().parse().ok(), path: u.pathname().to_owned() })
    }
}
fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}
fn http_scheme(scheme: &str) -> bool {
    matches!(scheme, "http" | "https")
}
fn scheme_part_matches(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || matches!((a, b), ("http", "https") | ("ws", "wss" | "http" | "https") | ("wss", "https"))
}
// "host-part matches" (§6.7.2.10), but for its first step, "If host is not a domain, return "Does Not Match"": an IP address
// is matched as a domain is, as Chrome 159 and Firefox 162 match it (measured 2026-12-22, `127.0.0.1:18999` and
// `127.0.0.2:18999`) — a Capybara server's own address, which a page's policy may name.
fn host_part_matches(pattern: &str, host: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if let Some(rest) = pattern.strip_prefix('*') {
        return host.ends_with(rest);
    }
    pattern.eq_ignore_ascii_case(host)
}
fn port_part_matches(input: Option<&str>, url: &UrlParts) -> bool {
    if input == Some("*") {
        return true;
    }
    let normalized: Option<u32> = input.and_then(|p| p.parse().ok());
    if normalized == url.port.map(u32::from) {
        return true;
    }
    url.port.is_none() && normalized.is_some() && normalized == default_port(&url.scheme).map(u32::from)
}
fn path_part_matches(a: &str, b: &str) -> bool {
    if a.is_empty() || (a == "/" && b.is_empty()) {
        return true;
    }
    let exact = !a.ends_with('/');
    let mut list_a: Vec<&str> = a.split('/').collect();
    let list_b: Vec<&str> = b.split('/').collect();
    if list_a.len() > list_b.len() || (exact && list_a.len() != list_b.len()) {
        return false;
    }
    if !exact {
        list_a.pop();
    }
    let decode = |s: &str| percent_encoding::percent_decode_str(s).collect::<Vec<u8>>();
    list_a.iter().zip(&list_b).all(|(x, y)| decode(x) == decode(y))
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Origin {
    scheme: String,
    host: String,
    port: Option<u16>,
}
impl Origin {
    pub(crate) fn of(serialized: &str) -> Option<Origin> {
        let parts = UrlParts::of(serialized)?;
        Some(Origin { scheme: parts.scheme, host: parts.host?, port: parts.port })
    }
}
// The origin of a document's URL `url`, a `blob:` one's its creator's: none for an opaque one.
fn url_origin(url: &str) -> Option<Origin> {
    Origin::of(&crate::document_init::url_origin(url)?)
}

// "Does url match expression in origin with redirect count?" (§6.7.2.8)
fn url_matches(url: &UrlParts, expression: &Expression, origin: Option<&Origin>, redirected: bool) -> bool {
    match expression {
        Expression::Star => http_scheme(&url.scheme) || origin.is_some_and(|o| o.scheme == url.scheme),
        Expression::Scheme(scheme) => scheme_part_matches(scheme, &url.scheme),
        Expression::Host { scheme, host, port, path } => {
            let Some(url_host) = &url.host else { return false };
            let scheme_ok = match scheme {
                Some(s) => scheme_part_matches(s, &url.scheme),
                None => origin.is_some_and(|o| scheme_part_matches(&o.scheme, &url.scheme)),
            };
            scheme_ok
                && host_part_matches(host, url_host)
                && port_part_matches(port.as_deref(), url)
                && (redirected || path.as_deref().is_none_or(|p| path_part_matches(p, &url.path)))
        }
        Expression::Keyword(Keyword::SelfOrigin) => {
            let Some(o) = origin else { return false };
            let Some(url_host) = &url.host else { return false };
            if o.scheme == url.scheme && o.host == *url_host && o.port == url.port {
                return true;
            }
            let ports = o.port == url.port || (o.port.or(default_port(&o.scheme)) == default_port(&o.scheme) && url.port.or(default_port(&url.scheme)) == default_port(&url.scheme));
            o.host == *url_host && ports && (matches!(url.scheme.as_str(), "https" | "wss") || (o.scheme == "http" && matches!(url.scheme.as_str(), "http" | "ws")))
        }
        _ => false,
    }
}
fn list_matches(url: &UrlParts, list: &[Expression], origin: Option<&Origin>, redirected: bool) -> bool {
    list.iter().any(|e| url_matches(url, e, origin, redirected))
}
fn has_keyword(list: &[Expression], k: Keyword) -> bool {
    list.contains(&Expression::Keyword(k))
}
fn nonce_matches(nonce: &str, list: &[Expression]) -> bool {
    !nonce.is_empty() && list.iter().any(|e| matches!(e, Expression::Nonce(n) if n == nonce))
}
// "Does a source list allow all inline behavior for type?" (§6.7.3.2)
fn allows_all_inline(list: &[Expression], ty: InlineType) -> bool {
    let mut allow = false;
    for e in list {
        match e {
            Expression::Nonce(_) | Expression::Hash(..) => return false,
            Expression::Keyword(Keyword::StrictDynamic) if !ty.styles() => return false,
            Expression::Keyword(Keyword::UnsafeInline) => allow = true,
            _ => {}
        }
    }
    allow
}
fn hash_matches(hash: Hash, expected: &str, source: &[u8]) -> bool {
    crate::data_url::base64_encode(&hash.digest(source)) == expected.replace('-', "+").replace('_', "/")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InlineType {
    Script,
    ScriptAttribute,
    Navigation,
    Style,
    StyleAttribute,
}
impl InlineType {
    fn styles(self) -> bool {
        matches!(self, InlineType::Style | InlineType::StyleAttribute)
    }
    // …an element's own text, which a nonce or a hash can allow: a script's, a style's
    fn block(self) -> bool {
        matches!(self, InlineType::Script | InlineType::Style)
    }
    fn directive(self) -> &'static str {
        match self {
            InlineType::Script | InlineType::Navigation => "script-src-elem",
            InlineType::ScriptAttribute => "script-src-attr",
            InlineType::Style => "style-src-elem",
            InlineType::StyleAttribute => "style-src-attr",
        }
    }
}
// "Does element match source list for type and source?" (§6.7.3.3)
fn element_matches(list: &[Expression], ty: InlineType, nonce: Option<&str>, parser_inserted: bool, source: &str) -> bool {
    if allows_all_inline(list, ty) {
        return true;
    }
    if ty.block() && nonce.is_some_and(|n| nonce_matches(n, list)) {
        return true;
    }
    if ty.block() || has_keyword(list, Keyword::UnsafeHashes) {
        // (…'strict-dynamic' matching a script no parser inserted)
        if ty == InlineType::Script && !parser_inserted && has_keyword(list, Keyword::StrictDynamic) {
            return true;
        }
        let bytes = source.as_bytes();
        return list.iter().any(|e| matches!(e, Expression::Hash(h, v) if hash_matches(*h, v, bytes)));
    }
    false
}
fn script_request_allowed(list: &[Expression], r: &Request<'_>, origin: Option<&Origin>, url: &UrlParts) -> bool {
    if nonce_matches(r.nonce, list) {
        return true;
    }
    if list.iter().any(|e| matches!(e, Expression::Hash(..))) {
        let metadata: Vec<(Hash, &str)> = r
            .integrity
            .split(ASCII_WS)
            .filter_map(|token| {
                let (alg, digest) = token.split('?').next()?.split_once('-')?;
                Some((hash_algorithm(alg)?, digest))
            })
            .collect();
        if !metadata.is_empty() && metadata.iter().all(|(h, d)| list.iter().any(|e| matches!(e, Expression::Hash(eh, ev) if eh == h && ev == d))) {
            return true;
        }
    }
    if has_keyword(list, Keyword::StrictDynamic) {
        return !r.parser_inserted;
    }
    list_matches(url, list, origin, r.redirected)
}

#[derive(Debug)]
pub(crate) enum Resource {
    Url(String),
    Origin(String),
    Inline,
    Eval,
    WasmEval,
    TrustedTypesSink,
    TrustedTypesPolicy,
}
impl Resource {
    // A blocked request's, for `url`: a frame's of another origin its origin alone, as WPT frame-src has it, and Chrome
    // and Firefox — the document whose policy blocks it need not be the one that navigates it, and is to learn no
    // more of where it goes (w3c/webappsec-csp#509).
    fn of_request(url: &str, directive: &str, origin: Option<&Origin>) -> Resource {
        let other = |url: &str| crate::referrer::http_origin(url).filter(|of| Origin::of(of).as_ref() != origin);
        match matches!(directive, "frame-src" | "object-src").then(|| other(url)).flatten() {
            Some(origin) => Resource::Origin(origin),
            None => Resource::Url(url.to_owned()),
        }
    }
}
#[derive(Debug)]
pub(crate) struct Violation {
    policy: String,
    disposition: Disposition,
    delivery: Delivery,
    directive: &'static str,
    resource: Resource,
    sample: String,
    element: Option<NodeId>,
}

// "The first 40 characters" of a text, a violation's sample: its first 40 code units, and the rest of a pair they would split
// (webappsec-csp#704 leaves the unit open; Firefox 162 and WPT — Chrome 159 leaves half a pair).
fn sample_of(text: &str) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        let full = units >= 40;
        units += c.len_utf16();
        full
    });
    &text[..end.map_or(text.len(), |(at, _)| at)]
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Request<'a> {
    pub(crate) url: &'a str,
    pub(crate) destination: &'a str,
    pub(crate) nonce: &'a str,
    pub(crate) integrity: &'a str,
    pub(crate) parser_inserted: bool,
    pub(crate) redirected: bool,
    // Whether its initiator is "prefetch".
    pub(crate) prefetch: bool,
}

#[derive(Default)]
pub(crate) struct Csp {
    list: Option<String>,
    // The URL of the document the list came with, where another's was cloned to be it; else its document's own.
    came_with: Option<String>,
    // How much of `list` its document was made with: before any `<meta>` of its own.
    made_with: usize,
    policies: Arc<Vec<Policy>>,
    pending: Vec<Finding>,
    // What its requests the host makes are checked by (`RequestCheck`), the list's as it is now last: none before a request
    // asks for it.
    checks: Checks,
    // Whether a document around its own has insecure requests upgraded, as it asked last (`upgrades_insecure_requests`).
    upgraded_above: bool,
    // …and whether its session has the loopback stand-in then (`Upgrading`).
    loopback_stand_in: bool,
    // Where the script that asked for the request made now was, one made on a task or a microtask after it (`asked_from`).
    asked_from: Option<Place>,
}
// A place in a script: its source file, stripped for reports (§5.4), its line and its column.
pub(crate) type Place = (String, u32, u32);
impl Csp {
    // The list as a clone of the policy container of the document of the URL `url` has it, that URL with it — a list of no
    // policy too, to which the clone's document may add one (a `<meta>`).
    fn cloned_list(&self, url: &str) -> Option<String> {
        let list = self.list.as_deref();
        if self.came_with.is_some() {
            return list.map(str::to_owned);
        }
        let url = Some(url).filter(|url| url_origin(url).is_some());
        let lines: Vec<String> = url.map(|url| format!("{CAME_WITH}{url}")).into_iter().chain(list.map(str::to_owned)).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
    // …as its document was made with it: what its session history entry keeps (HTML's history policy container), the
    // `<meta>`s its markup adds none of it.
    pub(crate) fn made_with(&self) -> Option<&str> {
        self.list.as_deref().and_then(|list| list.get(..self.made_with)).filter(|list| !list.is_empty())
    }
    pub(crate) fn set(&mut self, list: Option<String>) {
        self.came_with = list.as_deref().and_then(|l| l.lines().next()?.strip_prefix(CAME_WITH)).map(str::to_owned);
        self.policies = Arc::new(list.as_deref().map(parse_list).unwrap_or_default());
        self.made_with = list.as_deref().map_or(0, str::len);
        self.list = list;
        self.pending.clear();
        self.checks = Checks::default();
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.policies.is_empty()
    }
    pub(crate) fn has_header_policy(&self) -> bool {
        self.policies.iter().any(|p| p.source == Source::Header)
    }
    fn add_meta(&mut self, content: &str) {
        if let Some(list) = with_meta(self.list.as_deref(), content) {
            let (pending, checks, made_with) = (std::mem::take(&mut self.pending), std::mem::take(&mut self.checks), self.made_with);
            self.set(Some(list));
            // (…the requests made under the list before it still finding what they find)
            (self.pending, self.checks, self.made_with) = (pending, checks, made_with);
        }
    }
    // Policy `policy` violated: reported, and whether it blocks.
    fn violate(&mut self, policy: usize, directive: &'static str, resource: Resource, sample: Option<&str>, element: Option<NodeId>) -> bool {
        let p = &self.policies[policy];
        let sample = sample
            .filter(|_| p.governing(directive).is_some_and(|d| has_keyword(&d.sources, Keyword::ReportSample)))
            .map(|s| s.chars().take(40).collect())
            .unwrap_or_default();
        self.pending.push(Finding::Violation(Violation { sample, element, ..p.violation(directive, resource) }));
        p.disposition == Disposition::Enforce
    }
    // §4.2.3 — `nonce` the element's where it is nonceable.
    pub(crate) fn inline_blocked(&mut self, element: Option<NodeId>, ty: InlineType, nonce: Option<&str>, parser_inserted: bool, source: &str) -> bool {
        let directive = ty.directive();
        let mut blocked = false;
        for i in 0..self.policies.len() {
            let Some(d) = self.policies[i].governing(directive) else { continue };
            if !element_matches(&d.sources, ty, nonce, parser_inserted, source) {
                blocked |= self.violate(i, directive, Resource::Inline, Some(source), element);
            }
        }
        blocked
    }
    // "Should request be blocked by Content Security Policy?" (§4.1.2), and what it violates report-only (§4.1.1).
    pub(crate) fn request_blocked(&mut self, r: &Request<'_>, origin: Option<&Origin>) -> bool {
        let mut blocked = false;
        for (i, directive) in violated(&self.policies, r, origin, 0) {
            blocked |= self.violate(i, directive, Resource::of_request(r.url, directive, origin), None, None);
        }
        if !blocked {
            self.settle(r, origin);
        }
        blocked
    }
    fn has_reported_hash(&self, destination: &str) -> bool {
        self.policies.iter().any(|p| p.reported_hash(destination).is_some())
    }
    // …whether one of `destination` to `url` would violate any — with no URL yet, whether any governs it — none reported.
    fn may_violate(&self, url: Option<&str>, destination: &str, origin: Option<&Origin>) -> bool {
        match url {
            Some(url) => !violated(&self.policies, &Request { url, destination, ..Request::default() }, origin, 0).is_empty(),
            None => effective_directive(destination).is_some_and(|d| self.policies.iter().any(|p| p.governing(d).is_some())),
        }
    }
    // (…what its redirects are not judged by their URL alone kept for its fetch: `Settled`)
    fn settle(&mut self, r: &Request<'_>, origin: Option<&Origin>) {
        let settled = Settled::of(&self.policies, r, origin);
        if let Some(check) = settled.and_then(|_| self.request_check(origin)) {
            check.settle(r, settled);
        }
    }
    // …the last — none of an empty list.
    fn request_check(&mut self, origin: Option<&Origin>) -> Option<Arc<RequestCheck>> {
        let upgrades = (self.upgraded_above || upgrades_insecure(&self.policies)).then_some(Upgrading { loopback_stand_in: self.loopback_stand_in });
        if self.policies.is_empty() && upgrades.is_none() {
            return None;
        }
        if let Some(current) = self.checks.0.last().filter(|check| check.upgrades == upgrades && Arc::ptr_eq(&check.policies, &self.policies)) {
            return Some(current.clone());
        }
        let mut known = lock(&REQUEST_CHECKS);
        known.live.retain(|_, check| check.strong_count() > 0);
        known.last += 1;
        let check = Arc::new(RequestCheck {
            number: known.last,
            policies: self.policies.clone(),
            upgrades,
            origin: origin.cloned(),
            settled: Mutex::default(),
            found: Mutex::new(Some(Vec::new())),
        });
        known.live.insert(check.number, Arc::downgrade(&check));
        self.checks.0.push(check.clone());
        Some(check)
    }
    // "Does sink type require trusted types?", of the one sink group there is.
    pub(crate) fn requires_trusted_types(&self, report_only_too: bool) -> bool {
        self.policies.iter().any(|p| (report_only_too || p.disposition == Disposition::Enforce) && p.requires_trusted_types())
    }
    // "Should sink type mismatch violation be blocked by Content Security Policy?": `source` at `sink`.
    pub(crate) fn sink_mismatch_blocked(&mut self, sink: &str, source: &str) -> bool {
        const FUNCTIONS: [&str; 4] = ["function anonymous", "async function anonymous", "function* anonymous", "async function* anonymous"];
        let stripped = (sink == "Function").then(|| FUNCTIONS.iter().find_map(|f| source.strip_prefix(f))).flatten();
        let sample = format!("{sink}|{}", sample_of(stripped.unwrap_or(source)));
        self.violate_each(Policy::requires_trusted_types, "require-trusted-types-for", || Resource::TrustedTypesSink, &sample)
    }
    // "Should Trusted Type policy creation be blocked by Content Security Policy?"
    pub(crate) fn trusted_type_policy_blocked(&mut self, name: &str, duplicate: bool) -> bool {
        let refuses = |p: &Policy| p.refuses_trusted_type_policy(name, duplicate);
        self.violate_each(refuses, "trusted-types", || Resource::TrustedTypesPolicy, sample_of(name))
    }
    // …each policy `violated` of, its violation's sample the directive's own, no 'report-sample' to ask for it: whether one
    // blocks.
    fn violate_each(&mut self, violated: impl Fn(&Policy) -> bool, directive: &'static str, resource: impl Fn() -> Resource, sample: &str) -> bool {
        let mut blocked = false;
        for p in self.policies.iter().filter(|p| violated(p)) {
            self.pending.push(Finding::Violation(Violation { sample: sample.to_owned(), ..p.violation(directive, resource()) }));
            blocked |= p.disposition == Disposition::Enforce;
        }
        blocked
    }
    // §4.4 / §4.5.
    pub(crate) fn compilation_blocked(&mut self, code: &str, wasm: bool) -> bool {
        let mut blocked = false;
        // (…'trusted-types-eval' allowing what an enforced policy had pass the default one: CSP §4.4 step 5.3)
        let trusted = !wasm && self.requires_trusted_types(false);
        for i in 0..self.policies.len() {
            let Some(d) = self.policies[i].governing("script-src") else { continue };
            let allowed = has_keyword(&d.sources, Keyword::UnsafeEval) || (trusted && has_keyword(&d.sources, Keyword::TrustedTypesEval)) || (wasm && has_keyword(&d.sources, Keyword::WasmUnsafeEval));
            if !allowed {
                let (resource, sample) = if wasm { (Resource::WasmEval, None) } else { (Resource::Eval, Some(code)) };
                blocked |= self.violate(i, "script-src", resource, sample, None);
            }
        }
        blocked
    }
    // Whether a script's evaluated strings may run, and an `import()` they make be one a policy refuses: what the script's
    // own text shows none of (script.rs `script_enter_op`).
    pub(crate) fn asks_evaluated_imports(&self) -> bool {
        self.policies.iter().any(|p| p.governing("script-src-elem").is_some())
            && self.policies.iter().filter(|p| p.disposition == Disposition::Enforce).all(|p| p.governing("script-src").is_none_or(|d| has_keyword(&d.sources, Keyword::UnsafeEval)))
    }
}

// What a policy finds of a request's response, kept for its document's thread: a violation, or the hash of a script it
// asks to have reported.
#[derive(Debug)]
enum Finding {
    Violation(Violation),
    Hash(HashReport),
}
// A "csp hash report" (§5) of the request for `url`, of `destination`: `hash` '' of a response that is not
// CORS-same-origin — to the endpoint named `endpoint`.
#[derive(Debug)]
struct HashReport {
    endpoint: String,
    url: String,
    destination: String,
    hash: String,
}
impl HashReport {
    // Its body, a JSON text, of the document of the URL `document`, stripped.
    fn body(&self, document: &str) -> String {
        serde_json::json!({
            "destination": self.destination,
            "documentURL": document,
            "hash": self.hash,
            "subresourceURL": self.url,
            "type": "subresource",
        })
        .to_string()
    }
}
// "Potentially report hash" (§4.1.4) of the response to the request for `url`, of `destination`, by each policy whose
// directive runs the script directives' post-request check on it (§6.7.1.2) — a worker's `script-src` alone, any other
// that governs it running worker-src's — `body` its body's bytes, none for a response that is not CORS-same-origin. A
// policy with no `report-to` reports none. (Chrome 159 reports no worker's and no `data:` URL's, which the text does;
// Firefox 162 has no such expression. A classic script of a failed status, whose body the host lets go of, is reported
// by neither Chrome nor this driver)
fn hashes(policies: &[Policy], url: &str, destination: &str, body: impl FnOnce() -> Option<Vec<u8>>) -> Vec<Finding> {
    let asking = |p: &Policy| {
        let Delivery::To(endpoint) = &p.delivery else { return None };
        p.reported_hash(destination).map(|algorithm| (algorithm, endpoint.clone()))
    };
    let asked: Vec<_> = policies.iter().filter_map(asking).collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let body = body();
    let report = |((name, algorithm), endpoint): ((&str, Hash), String)| {
        let hash = body.as_ref().map_or_else(String::new, |body| format!("{name}-{}", crate::data_url::base64_encode(&algorithm.digest(body))));
        Finding::Hash(HashReport { endpoint, url: url.to_owned(), destination: destination.to_owned(), hash })
    };
    asked.into_iter().map(report).collect()
}

// The policies of `policies` the request `r` violates (§6.7.2.1 "Does request violate policy?"), each with the directive
// it violates — but those of the mask `settled`.
fn violated(policies: &[Policy], r: &Request<'_>, origin: Option<&Origin>, settled: u64) -> Vec<(usize, &'static str)> {
    let directive = if r.prefetch { Some("default-src") } else { effective_directive(r.destination) };
    let (Some(directive), Some(url)) = (directive, UrlParts::of(r.url)) else { return Vec::new() };
    let allowed = |policy: &Policy| {
        let Some(d) = policy.governing(directive) else { return true };
        match r.destination {
            _ if r.prefetch => policy.hint_allowed(&url, origin, r.redirected),
            // (…a worker's script asked as a script where script-src stands for worker-src: any other directive that does has
            // worker-src's own check, §6.2.2.1, which reads no 'strict-dynamic' — a worker, which no parser inserts, allowed
            // by it all the same, whichever directive governs: Chrome 159 and Firefox 162, measured 2026-12-22, as an
            // editor proposes the draft say, w3c/webappsec-csp#609; no WPT asserts either)
            destination
                if script_like(destination) && (directive != "worker-src" || d.name == "script-src" || has_keyword(&d.sources, Keyword::StrictDynamic)) =>
            {
                script_request_allowed(&d.sources, r, origin, &url)
            }
            // (…a nonce no directive but script-src's and style-src's asks for: §6.1.13.1)
            "style" if nonce_matches(r.nonce, &d.sources) => true,
            _ => list_matches(&url, &d.sources, origin, r.redirected),
        }
    };
    let judged = |i: usize| i < 64 && settled & 1 << i != 0;
    policies.iter().enumerate().filter(|&(i, p)| !judged(i) && !allowed(p)).map(|(i, _)| (i, directive)).collect()
}

// ── A request's check off its document's thread ──

// What checks the requests the host makes for a document or a worker, on whichever thread it runs — a worker's script, a
// frame's navigation — a `<base>` as its document's base URL is read, a form's submission, and the redirects of any fetch
// of its (Fetch "HTTP-redirect fetch" is a main fetch again, its step 7 asking the CSP list of each URL: fetch_plan.rs):
// its policies, known by a number (`request_check`), and what they find, which its own thread reports (`collect`).
#[derive(Debug)]
pub(crate) struct RequestCheck {
    pub(crate) number: u64,
    policies: Arc<Vec<Policy>>,
    // (…whether its document's insecure requests are upgraded: `upgrades_insecure_requests`)
    pub(crate) upgrades: Option<Upgrading>,
    origin: Option<Origin>,
    // (…by the URL and the destination of the request: a second one of the two, made with no such metadata, is let follow
    // the first's redirects)
    settled: Mutex<HashMap<(String, String), Settled>>,
    // (…none kept once its document or worker is gone, which would have reported them: `Checks`)
    found: Mutex<Option<Vec<Finding>>>,
}
impl PartialEq for RequestCheck {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}
// A list's checks, what they find dropped with it: one that outlives them — a request's under way — finds for nobody.
#[derive(Default)]
struct Checks(Vec<Arc<RequestCheck>>);
impl Drop for Checks {
    fn drop(&mut self) {
        for check in &self.0 {
            check.take_found(None);
        }
    }
}
// What the redirects of a request let through are not judged by their URL alone: the policies its metadata satisfy — a nonce,
// a hash, 'strict-dynamic' — a mask, and its being a prefetch.
#[derive(Clone, Copy, Debug, Default)]
struct Settled {
    policies: u64,
    prefetch: bool,
}
impl Settled {
    // …of the request `r`, none where its URL alone judged it.
    fn of(policies: &[Policy], r: &Request<'_>, origin: Option<&Origin>) -> Option<Settled> {
        if r.prefetch {
            return Some(Settled { policies: 0, prefetch: true });
        }
        if !script_like(r.destination) && r.destination != "style" {
            return None;
        }
        // (…a URL no source expression matches, so what allows it is the request's metadata)
        let judged = violated(policies, &Request { url: "about:blank", ..*r }, origin, 0);
        let mask = (0..policies.len().min(64)).filter(|i| !judged.iter().any(|(j, _)| i == j)).fold(0, |mask, i| mask | 1 << i);
        (mask != 0).then_some(Settled { policies: mask, prefetch: false })
    }
}
// The checks alive, by number, the last number given, and those of the last forms submitted, kept from the submission until
// its navigation holds its own (session_history.rs `Initiator`): the source's policy container goes with a navigation,
// where its document may be gone before the host begins it — its frame removed, its page navigated under a pop-up's.
#[derive(Default)]
struct Known {
    last: u64,
    live: BTreeMap<u64, Weak<RequestCheck>>,
    submitted: VecDeque<Arc<RequestCheck>>,
}
// (…more of them than submissions ever wait at once)
const SUBMITTED: usize = 64;
static REQUEST_CHECKS: Mutex<Known> = Mutex::new(Known { last: 0, live: BTreeMap::new(), submitted: VecDeque::new() });
// …and how many violations wait to be reported.
static FOUND: AtomicUsize = AtomicUsize::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// The check numbered `number`, none where nothing keeps it: its document or worker gone, and no request of it under way.
pub(crate) fn request_check(number: u64) -> Option<Arc<RequestCheck>> {
    lock(&REQUEST_CHECKS).live.get(&number)?.upgrade()
}
fn keep_submitted(check: Arc<RequestCheck>) {
    let mut known = lock(&REQUEST_CHECKS);
    known.submitted.retain(|kept| *kept != check);
    known.submitted.push_back(check);
    // (…the one let go of dropped past the lock)
    let gone = if known.submitted.len() > SUBMITTED { known.submitted.pop_front() } else { None };
    drop(known);
    drop(gone);
}
// Whether `policies` have a document's insecure requests upgraded (Upgrade Insecure Requests §3.1: mixed_content.rs).
fn upgrades_insecure(policies: &[Policy]) -> bool {
    policies.iter().any(|p| p.disposition == Disposition::Enforce && p.directive("upgrade-insecure-requests").is_some())
}
// …those of the policy container a list serialized is of, a navigation's initiator's.
pub(crate) fn list_upgrades_insecure(list: &str) -> bool {
    list.contains("upgrade-insecure-requests") && upgrades_insecure(&parse_list(list))
}
impl RequestCheck {
    // Whether the request for `url`, of `destination`, is blocked.
    pub(crate) fn blocks(&self, url: &str, destination: &str) -> bool {
        let r = Request { url, destination, ..Request::default() };
        let blocked = self.find(url, &r, 0);
        if !blocked {
            self.settle(&r, Settled::of(&self.policies, &r, self.origin.as_ref()));
        }
        blocked
    }
    // …whether its redirect to `target` is. (…reported by the URL the request was made for: §2.4.2, "We use request's url,
    // and not its current url, as the latter might contain information about redirect targets to which the page MUST NOT be
    // given access")
    pub(crate) fn blocks_redirect(&self, url: &str, target: &str, destination: &str) -> bool {
        self.blocks_next(url, target, destination, true)
    }
    // "Should response to request be blocked by Content Security Policy?" (§4.1.3) of a service worker's response to the
    // request, of the URL `response` — its `redirected` whether the request was, not the worker's own fetch of it: "This
    // portion of the check verifies that the page can load the response. That is, that a Service Worker hasn't substituted a
    // file which would violate the page's CSP". (…one of no URL is of the request's, which was asked: Fetch "main fetch". Its path
    // counts where the request was not redirected — §6.7.2.6 passes "request's redirect count" — as in Firefox 162; Chrome 159
    // ignores the path of whatever a worker answers with, as WPT service-worker/fetch-csp.https.html has it)
    pub(crate) fn blocks_response(&self, url: &str, response: &str, destination: &str, redirected: bool) -> bool {
        !response.is_empty() && self.blocks_next(url, response, destination, redirected)
    }
    // …whether what the request for `url` came to, `next`, is: by its URL, but where its own metadata let it through.
    fn blocks_next(&self, url: &str, next: &str, destination: &str, redirected: bool) -> bool {
        let settled = lock(&self.settled).get(&(url.to_owned(), destination.to_owned())).copied().unwrap_or_default();
        // (…its parser metadata settled with the rest: a 'strict-dynamic' that let it through is asked no more)
        let r = Request { url: next, destination, redirected, prefetch: settled.prefetch, parser_inserted: true, ..Request::default() };
        self.find(url, &r, settled.policies)
    }
    // "Is base allowed for document?" (§6.3.1.1), of the URL `url` a `<base>` names: whether it is blocked. (…its violation's
    // resource that URL, as WPT base-uri-deny has it, and Chrome and Firefox, where the draft says "inline")
    fn blocks_base(&self, url: &str) -> bool {
        self.blocks_url("base-uri", url, None)
    }
    // form-action's pre-navigation check (§6.4.1.1) of a form submission to `url` — `redirect` the URL it is redirected to,
    // where one is: whether it is blocked. (…asked of each hop: HTML "create navigation params by fetching")
    pub(crate) fn blocks_form(&self, url: &str, redirect: Option<&str>) -> bool {
        self.blocks_url("form-action", url, redirect)
    }
    // Whether the source list of `directive`, for which no other stands, doesn't match `url`, or what it is redirected to.
    fn blocks_url(&self, directive: &'static str, url: &str, redirect: Option<&str>) -> bool {
        let parts = UrlParts::of(redirect.unwrap_or(url));
        let matches = |d: &Directive| parts.as_ref().is_some_and(|url| list_matches(url, &d.sources, self.origin.as_ref(), redirect.is_some()));
        let violated = self.policies.iter().filter(|p| p.directive(directive).is_some_and(|d| !matches(d)));
        self.found(violated.map(|p| p.violation(directive, Resource::Url(url.to_owned()))))
    }
    // `violations` kept for its thread: whether one blocks.
    fn found(&self, violations: impl Iterator<Item = Violation>) -> bool {
        let violations = Vec::from_iter(violations);
        let blocks = violations.iter().any(|v| v.disposition == Disposition::Enforce);
        self.keep(violations.into_iter().map(Finding::Violation).collect());
        blocks
    }
    fn keep(&self, findings: Vec<Finding>) {
        if let Some(found) = lock(&self.found).as_mut() {
            FOUND.fetch_add(findings.len(), Ordering::Release);
            found.extend(findings);
        }
    }
    // What was found taken, `then` in its place.
    fn take_found(&self, then: Option<Vec<Finding>>) -> Vec<Finding> {
        let found = std::mem::replace(&mut *lock(&self.found), then).unwrap_or_default();
        FOUND.fetch_sub(found.len(), Ordering::Release);
        found
    }
    // What the policies find of `r` kept for its thread, `url` the resource: whether one blocks it.
    fn find(&self, url: &str, r: &Request<'_>, settled: u64) -> bool {
        let origin = self.origin.as_ref();
        let violated = violated(&self.policies, r, origin, settled).into_iter();
        self.found(violated.map(|(i, directive)| self.policies[i].violation(directive, Resource::of_request(url, directive, origin))))
    }
    fn settle(&self, r: &Request<'_>, settled: Option<Settled>) {
        if let Some(settled) = settled {
            lock(&self.settled).insert((r.url.to_owned(), r.destination.to_owned()), settled);
        }
    }
}
// Native.csp_request_blocked(number, url, destination) -> whether the check numbered `number` (nil none) blocks the request
// for `url` of `destination`.
pub(crate) fn request_blocked_for_ruby(number: Option<u64>, url: String, destination: String) -> bool {
    number.and_then(request_check).is_some_and(|check| check.blocks(&url, &destination))
}
// Native.csp_response_hashed(number, url, destination, integrity, body) — `hashes` of the response of `body` to a
// CORS-same-origin request the host made, by the check numbered `number` (nil none); of one its integrity metadata
// refuses, none.
pub(crate) fn response_hashed_for_ruby(number: Option<u64>, url: String, destination: String, integrity: String, body: magnus::RString) {
    let Some(check) = number.and_then(request_check) else { return };
    // (…read at once, nothing of Ruby's running meanwhile)
    let bytes = unsafe { body.as_slice() };
    if !check.policies.iter().any(|p| p.reported_hash(&destination).is_some()) || crate::integrity::integrity_refuses(bytes, &integrity, false) {
        return;
    }
    check.keep(hashes(&check.policies, &url, &destination, || Some(bytes.to_vec())));
}
// …and of realm `cid`'s response the engine took: `body` its bytes, None where it is not CORS-same-origin.
pub(crate) fn response_hashed(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, destination: &str, body: impl FnOnce() -> Option<Vec<u8>>) {
    let csp = &mut crate::dom::realm(scope, cid).csp;
    csp.pending.extend(hashes(&csp.policies, url, destination, body));
    flush(scope, cid);
}
// …whether any of its policies asks for the hash of a response to a request of `destination`.
pub(crate) fn reports_hash(arena: &RealmArena, destination: &str) -> bool {
    !arena.csp.is_empty() && arena.csp.has_reported_hash(destination)
}
// The violations the host found of this isolate's realms' requests (`RequestCheck`) reported, each its own realm's: asked wherever the
// event loop looks for its next task.
// (…none at the line of a script that happens to run then: a redirect's hop is no script's doing)
pub(crate) fn collect(scope: &mut v8::PinScope<'_, '_>) {
    collect_found(scope, false);
}
// …`by_script` whether they are of what the script running now asked for, in place: a worker it makes, a form it submits.
fn collect_found(scope: &mut v8::PinScope<'_, '_>, by_script: bool) {
    if FOUND.load(Ordering::Acquire) == 0 {
        return;
    }
    for cid in crate::dom::dom(scope).arena.realm_ids() {
        flush(scope, cid);
        let mut found = Vec::new();
        for check in &crate::dom::realm(scope, cid).csp.checks.0 {
            found.append(&mut check.take_found(Some(Vec::new())));
        }
        report(scope, cid, found, by_script);
    }
}
impl RealmArena {
    // …of a script the host takes the response of, where a policy asks for its hash (`csp_request_check`).
    pub(crate) fn csp_hash_check(&mut self) -> Option<u64> {
        if reports_hash(self, "script") { self.csp_request_check() } else { None }
    }
    // Whether the insecure requests of realm `realm`'s document are upgraded, by its own policy or that of a document around it,
    // which a document of its own origin and URL has too (Upgrade Insecure Requests §3.3; Chrome 159, Firefox 162, 2026-12-29).
    pub(crate) fn upgrades_insecure_requests(&self, realm: i32) -> bool {
        std::iter::once(realm).chain(self.ancestor_realms(realm)).any(|r| self.upgrades_by_itself(r))
    }
    pub(crate) fn upgrades_by_itself(&self, realm: i32) -> bool {
        self.realm_state(realm).is_some_and(|s| upgrades_insecure(&s.csp.policies))
    }
    // The number of the check of the calling realm's requests the host makes (`RequestCheck`), none where it has no policy, nor
    // a document around it one that upgrades them.
    pub(crate) fn csp_request_check(&mut self) -> Option<u64> {
        self.current_request_check().map(|check| check.number)
    }
    fn current_request_check(&mut self) -> Option<Arc<RequestCheck>> {
        self.csp.upgraded_above = self.ancestor_realms(self.cur()).into_iter().any(|r| self.upgrades_by_itself(r));
        if self.csp.is_empty() && !self.csp.upgraded_above {
            return None;
        }
        self.csp.loopback_stand_in = self.loopback_stand_in(self.cur());
        let origin = self.csp_self_origin();
        self.csp.request_check(origin.as_ref())
    }
    // The calling realm's CSP list's self-origin: that of the URL it came with, else its document's — none for an opaque
    // one.
    pub(crate) fn csp_self_origin(&self) -> Option<Origin> {
        url_origin(self.csp.came_with.as_deref().unwrap_or(self.location.href()))
    }
    // …the list as a policy container cloned of its document's carries it.
    pub(crate) fn csp_container_list(&self) -> Option<String> {
        self.csp.cloned_list(self.location.href())
    }
    // The element `id`'s nonce, where it is nonceable (§6.7.3.1 "Is element nonceable?"): its [[CryptographicNonce]]
    // not empty, and — a script — none of its attributes' names or values naming `<link`, `<script` or `<style`, nor one of
    // them twice in its tag. (…a script's alone, where the draft has any element's: a `<style>`'s nonce counts in Chrome 159
    // and Firefox 162 whatever its tag repeats)
    // (…the nonce a script's request presents too, whose text is the draft's for an inline one: both engines)
    // (…the slot read where the draft reads a `nonce` attribute, as Blink does and WPT asks — `nonce-hiding/`: a nonce
    // HTML hid has an empty attribute, which no nonce-source the draft's text matches, and one set by the IDL attribute
    // alone none)
    pub(crate) fn csp_nonce(&self, id: NodeId) -> Option<String> {
        let n = self.get(id)?;
        if crate::attributes::is_script(n) {
            let dangling = |s: &str| {
                let lower = s.to_ascii_lowercase();
                lower.contains("<link") || lower.contains("<script") || lower.contains("<style")
            };
            let twice = n.script_flags & crate::script::SCRIPT_DUPLICATE_ATTRIBUTES != 0;
            if twice || n.attributes.iter().any(|(k, v)| dangling(k) || dangling(v)) {
                return None;
            }
        }
        Some(String::from_utf16_lossy(&self.nonce(id))).filter(|nonce| !nonce.is_empty())
    }
    // The script element `id`'s inline behavior's check, its text its script text (HTML "prepare the script element"
    // step 20) — against its node document's CSP list, its realm's, whichever realm this one is.
    // (…`parser_inserted` whether a parser made it)
    pub(crate) fn csp_inline_script_blocked(&mut self, id: NodeId, parser_inserted: bool) -> bool {
        self.in_csp_realm_of(id, |arena| {
            let nonce = arena.csp_nonce(id);
            let text = String::from_utf16_lossy(&arena.script_text(id));
            arena.csp.inline_blocked(Some(id), InlineType::Script, nonce.as_deref(), parser_inserted, &text)
        })
    }
    // The event handler content attribute of `id` set to `value`: HTML's attribute change steps, step 4. (…`live`
    // whether its node document has a browsing context: one that has none — a template's contents', a DOMParser's — runs
    // no handler, and what it blocks is no violation: Chrome and Firefox)
    pub(crate) fn csp_handler_blocked(&mut self, id: NodeId, value: &str, live: bool) -> bool {
        self.in_csp_realm_of(id, |arena| {
            let found = arena.csp.pending.len();
            let blocked = arena.csp.inline_blocked(Some(id), InlineType::ScriptAttribute, None, false, value);
            if !live {
                arena.csp.pending.truncate(found);
            }
            blocked
        })
    }
    // The `<style>` `id`'s block's check, its text its child text: HTML "update a style block", step 4.
    pub(crate) fn csp_style_block_blocked(&mut self, id: NodeId) -> bool {
        self.in_csp_realm_of(id, |arena| {
            let nonce = arena.csp_nonce(id);
            let text = String::from_utf16_lossy(&arena.child_text(id));
            arena.csp.inline_blocked(Some(id), InlineType::Style, nonce.as_deref(), false, &text)
        })
    }
    // The `style` attribute of `id`, just added or changed, checked (HTML §3.2.6.5: "if the Should element's inline
    // behavior be blocked by Content Security Policy? algorithm returns "Blocked" when executed upon the attribute's
    // element, "style attribute", and the attribute's value, then the style rules defined in the attribute's value must
    // not be applied to the element"): a blocked one keeps its text and declares nothing (`STYLE_ATTRIBUTE_BLOCKED`).
    // One a CSSOM write made (`NodeData::written_style`) is none of the page's markup — "various CSSOM's cssText setters"
    // are what 'unsafe-eval' would gate (§6.1.13), and no browser does — nor is a clone's, whose source was checked.
    pub(crate) fn csp_style_attribute_set(&mut self, id: NodeId) {
        let Some(css) = self.get(id).filter(|n| n.written_style.is_none()).and_then(|n| n.plain_attr("style")).map(str::to_owned) else { return };
        if self.in_csp_realm_of(id, |arena| arena.csp.inline_blocked(Some(id), InlineType::StyleAttribute, None, false, &css)) {
            if let Some(n) = self.get_mut_quietly(id) {
                n.element_flags |= crate::element_flags::STYLE_ATTRIBUTE_BLOCKED;
            }
        }
    }
    // `check` run against the CSP list of the realm of the node `id`'s node document, false where that list is empty:
    // the realm entered, and left again after.
    fn in_csp_realm_of(&mut self, id: NodeId, check: impl FnOnce(&mut RealmArena) -> bool) -> bool {
        let Some(realm) = self.get(id).map(|n| n.realm) else { return false };
        let cur = self.cur();
        let arena = self.enter(realm);
        let blocked = !arena.csp.is_empty() && check(arena);
        self.enter(cur);
        blocked
    }
    // A `<meta http-equiv=Content-Security-Policy>` inserted (HTML's Content security policy state): its policy added
    // to its document's CSP list, where it is a child of a `<head>`, has a `content`, and its document is this realm's
    // own — none of a document no browsing context has (`createHTMLDocument()`, DOMParser's), whose policy container no
    // window's is.
    pub(crate) fn csp_meta_inserted(&mut self, id: NodeId, realm: i32) {
        let Some(n) = self.get(id) else { return };
        let in_head = n.parent.and_then(|p| self.get(p)).is_some_and(|p| p.is_html_named("head"));
        let Some(content) = n.plain_attr("content").filter(|c| in_head && !c.is_empty()).map(str::to_owned) else { return };
        let root = self.root_of(id);
        if self.realm_document(realm) == Some(root) {
            // (…a `<base>` before it frozen under the list as it was)
            self.document_base_url(root);
            self.keep_frame_sources(realm);
            self.csp.add_meta(&content);
        }
    }
    // Whether the CSP list of the document `doc` blocks a `<base>` of its naming `url` (`RequestCheck::blocks_base`) — a
    // realm's own document's alone, as `csp_meta_inserted`'s — its violations found (`collect`).
    pub(crate) fn csp_base_blocked(&mut self, doc: NodeId, url: &str) -> bool {
        self.in_csp_realm_of(doc, |arena| {
            let origin = arena.csp_self_origin();
            arena.realm_document(arena.cur()) == Some(doc) && arena.csp.request_check(origin.as_ref()).is_some_and(|check| check.blocks_base(url))
        })
    }
}

// Whether `n` is a `<meta>` in the Content security policy state (HTML §4.2.5.3): its `http-equiv`
// `Content-Security-Policy`, ASCII case-insensitively.
pub(crate) fn sets_policy(n: &crate::dom::NodeData) -> bool {
    n.plain_attr("http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-security-policy"))
}

// A violation with what its report says of its global: its URL and referrer, stripped, the status of its response, and where
// the script that made it was, where one is known.
struct Report {
    document: String,
    referrer: String,
    source: Option<Place>,
    status: u32,
    violation: Violation,
}
impl Report {
    // "Obtain the blockedURI of a violation's resource" (§5.2).
    fn blocked(&self) -> String {
        match &self.violation.resource {
            Resource::Url(url) => strip_url(url),
            Resource::Origin(origin) => origin.clone(),
            Resource::Inline => "inline".to_owned(),
            Resource::Eval => "eval".to_owned(),
            Resource::WasmEval => "wasm-eval".to_owned(),
            Resource::TrustedTypesSink => "trusted-types-sink".to_owned(),
            Resource::TrustedTypesPolicy => "trusted-types-policy".to_owned(),
        }
    }
    fn disposition(&self) -> &'static str {
        if self.violation.disposition == Disposition::Enforce { "enforce" } else { "report" }
    }
    // "Obtain the deprecated serialization of violation" (§5.3): what a `report-uri` is sent.
    fn deprecated(&self) -> String {
        let v = &self.violation;
        let mut report = serde_json::json!({
            "document-uri": self.document,
            "referrer": self.referrer,
            "blocked-uri": self.blocked(),
            "effective-directive": v.directive,
            "violated-directive": v.directive,
            "original-policy": v.policy,
            "disposition": self.disposition(),
            "status-code": self.status,
            "script-sample": v.sample,
        });
        if let Some((file, line, column)) = &self.source {
            report["source-file"] = file.as_str().into();
            report["line-number"] = (*line).into();
            report["column-number"] = (*column).into();
        }
        serde_json::json!({"csp-report": report}).to_string()
    }
    // …and its CSPViolationReportBody (§5), a JSON text: what a `report-to`'s report has, and a ReportingObserver sees. (…its
    // members in the order Web IDL makes an object of a dictionary's)
    fn body(&self) -> String {
        let v = &self.violation;
        let source = self.source.as_ref();
        serde_json::json!({
            "blockedURL": self.blocked(),
            "columnNumber": source.map(|s| s.2),
            "disposition": self.disposition(),
            "documentURL": self.document,
            "effectiveDirective": v.directive,
            "lineNumber": source.map(|s| s.1),
            "originalPolicy": v.policy,
            "referrer": self.referrer,
            "sample": v.sample,
            "sourceFile": source.map(|s| &s.0),
            "statusCode": self.status,
        })
        .to_string()
    }
}
// The URLs a `report-uri` names, against `base`, the violation's URL — a document's as it is now — or, of an inherited
// policy, that of the document it came with: one that doesn't parse left
// out. (…the draft's is the violation's URL, §5.5, against which no relative one of a `blob:` worker's parses: Chrome 159,
// Firefox 162 — measured 2026-12-22 — and WPT's inside-worker/ have the creator's)
fn endpoint_urls<'u>(uris: &'u [String], base: &'u str) -> impl Iterator<Item = String> + 'u {
    uris.iter().filter_map(move |uri| ada_url::Url::parse(uri, Some(base)).ok().map(|u| u.href().to_owned()))
}

// The violations realm `cid`'s checks found reported: "report a violation" (§5.5) — a task queued for each, the bindings'
// `securityPolicyViolation` (csp.js), which fires the event at its element, or at its document where it has none or the
// element is in another tree by then, and then has its reports sent (`Delivery`). Its source location
// the page script's running now, or that asked for what is done now (`asked_from`), where one is.
pub(crate) fn flush(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let pending = std::mem::take(&mut crate::dom::realm(scope, cid).csp.pending);
    report(scope, cid, pending, true);
}
// …`pending` of its, found by the script running now, where one is (`by_script`), or by the host's own work.
fn report(scope: &mut v8::PinScope<'_, '_>, cid: i32, pending: Vec<Finding>, by_script: bool) {
    if pending.is_empty() {
        return;
    }
    let arena = crate::dom::realm(scope, cid);
    let href = arena.location.href().to_owned();
    // (…its document's response's: a worker's script's always an ok one)
    let status = if http_scheme(href.split(':').next().unwrap_or("")) { arena.response_status.unwrap_or(200) } else { 0 };
    let document = strip_url(&href);
    let referrer = arena.realm_document(cid).and_then(|doc| arena.document_states.referrer(doc)).map(strip_url).unwrap_or_default();
    let here = if by_script { current_location(scope, &href).or_else(|| crate::dom::realm(scope, cid).csp.asked_from.clone()) } else { None };
    let Some(step) = crate::dom::host_step(scope, "securityPolicyViolation") else { return };
    for finding in pending {
        let violation = match finding {
            Finding::Violation(violation) => violation,
            Finding::Hash(hash) => {
                // (…"If global is not a Window, return")
                if crate::dom::realm(scope, cid).realm_document(cid).is_some() {
                    report_hash(scope, cid, &hash, &document);
                }
                continue;
            }
        };
        // (…an element's the line its text began on, where the parser made it and no script is running, at its first column —
        // the engines have the text's first character's there, or this)
        let source = here.clone().or_else(|| {
            let line = *crate::dom::realm(scope, cid).text_lines.get(&violation.element?)?;
            Some((document.clone(), line, 1))
        });
        let r = Report { document: document.clone(), referrer: referrer.clone(), source, status, violation };
        let (blocked, v) = (r.blocked(), &r.violation);
        let (file, line, column) = r.source.as_ref().map_or(("", 0, 0), |(file, line, column)| (file.as_str(), *line, *column));
        let texts = [&document, &referrer, blocked.as_str(), v.directive, &v.policy, file, &v.sample, r.disposition()];
        let mut items: Vec<v8::Local<v8::Value>> = texts.iter().map(|t| crate::subresource_obtain::text(scope, t)).collect();
        for n in [status, line, column] {
            items.push(v8::Integer::new_from_unsigned(scope, n).into());
        }
        let fields = v8::Array::new_with_elements(scope, &items).into();
        let delivery = delivery_value(scope, cid, &r, &href);
        let element = crate::dom::node_value(scope, v.element);
        let realm = v8::Integer::new(scope, cid).into();
        crate::timers::queue_task_at(scope, cid, step, &[realm, element, fields, delivery]);
    }
}
// …a hash's report generated and queued, of the document of the URL `document` — a task's, as a violation's is.
fn report_hash(scope: &mut v8::PinScope<'_, '_>, cid: i32, hash: &HashReport, document: &str) {
    let Some(step) = crate::dom::host_step(scope, "cspHashReport") else { return };
    let realm = v8::Integer::new(scope, cid).into();
    let endpoint = crate::subresource_obtain::text(scope, &hash.endpoint);
    let body = crate::subresource_obtain::text(scope, &hash.body(document));
    crate::timers::queue_task_at(scope, cid, step, &[realm, endpoint, body]);
}
// …what is delivered of `r`, a violation of realm `cid`'s of the URL `href`, once its event has fired: the requests of its
// `report-uri`, `[request, body]` each, or its `report-to`'s name and body, `[name, body]`, for the report the bindings
// generate (reporting.js) — undefined for neither.
fn delivery_value<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, r: &Report, href: &str) -> v8::Local<'s, v8::Value> {
    use crate::subresource_obtain::text;
    let items: Vec<v8::Local<v8::Value>> = match &r.violation.delivery {
        Delivery::Nowhere => return v8::undefined(scope).into(),
        Delivery::To(name) => vec![text(scope, name), text(scope, &r.body())],
        Delivery::Uris(uris) => {
            let base = crate::dom::realm(scope, cid).csp.came_with.clone();
            let body = text(scope, &r.deprecated());
            let request = |to: String| {
                let request = crate::fetch_request::report_request(scope, cid, &to, None).into();
                v8::Array::new_with_elements(scope, &[request, body]).into()
            };
            endpoint_urls(uris, base.as_deref().unwrap_or(href)).map(request).collect()
        }
    };
    v8::Array::new_with_elements(scope, &items).into()
}
// The source file, line and column of the page script running now — its innermost frame of the page's: one from a URL
// its URL's, code its document compiled (an inline script, a handler, `eval`) its document's `document` — or none. (…a
// file no URL names, which a `sourceURL` comment may be, the empty string.)
fn current_location(scope: &mut v8::PinScope<'_, '_>, document: &str) -> Option<Place> {
    let (of_document, url, line, column) = crate::script::running_place(scope)?;
    let file = if of_document { strip_url(document) } else { ada_url::Url::parse(&url, None).map_or_else(|_| String::new(), |u| strip_url(u.href())) };
    Some((file, crate::script::document_line(&url, line), column))
}

// …of a script that navigates realm `cid`'s document, or another by it.
pub(crate) fn running_place(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<Place> {
    let href = crate::dom::realm(scope, cid).location.href().to_owned();
    current_location(scope, &href)
}

// `Place` as the bindings hold it, `[file, line, column]`, undefined for none, and back.
pub(crate) fn place_value<'s>(scope: &mut v8::PinScope<'s, '_>, place: Option<Place>) -> v8::Local<'s, v8::Value> {
    let Some((file, line, column)) = place else { return v8::undefined(scope).into() };
    let items = [crate::subresource_obtain::text(scope, &file), v8::Integer::new_from_unsigned(scope, line).into(), v8::Integer::new_from_unsigned(scope, column).into()];
    v8::Array::new_with_elements(scope, &items).into()
}
pub(crate) fn place_of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Place> {
    let place = v8::Local::<v8::Array>::try_from(value).ok()?;
    let [file, line, column] = [0, 1, 2].map(|i| place.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    Some((file.to_rust_string_lossy(scope), line.uint32_value(scope).unwrap_or(0), column.uint32_value(scope).unwrap_or(0)))
}
// Where the script running now is, for a request it asks realm `cid` for that is made after it — to `url` (None: one not
// chosen yet), of `destination`: none of one no policy is violated by, whose place no violation would tell — a walk of the
// stack for each request of a page with a policy. (…a redirect's violation tells none)
pub(crate) fn asking_place(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: Option<&str>, destination: &str) -> Option<Place> {
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() || !arena.csp.may_violate(url, destination, arena.csp_self_origin().as_ref()) {
        return None;
    }
    running_place(scope, cid)
}
// …and as it is made: the violations it finds `place`'s, up to the next one's.
pub(crate) fn asked_from(arena: &mut RealmArena, place: Option<Place>) {
    arena.csp.asked_from = place;
}

// "Should request be blocked by Content Security Policy?" (§4.1.2) for the request of the script element `el` for `url`,
// against its node document's CSP list: its cryptographic nonce metadata the element's nonce, its integrity metadata
// what `integrity` reads (asked only where there is a list), its parser metadata whether the parser made it (`parser`)
// — its violations reported.
pub(crate) fn script_element_request_blocked(scope: &mut v8::PinScope<'_, '_>, el: NodeId, url: &str, integrity: impl FnOnce(&RealmArena) -> String, parser: bool) -> bool {
    let Some(cid) = crate::dom::dom(scope).arena.get(el).map(|n| n.realm) else { return false };
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() {
        return false;
    }
    let (nonce, integrity) = (arena.csp_nonce(el).unwrap_or_default(), integrity(arena));
    let origin = arena.csp_self_origin();
    let request = Request { url, destination: "script", nonce: &nonce, integrity: &integrity, parser_inserted: parser, ..Request::default() };
    let blocked = arena.csp.request_blocked(&request, origin.as_ref());
    flush(scope, cid);
    blocked
}

// "Should request be blocked by Content Security Policy?" for realm `cid`'s request for `url` of the subresource plan
// `plan` (its destination, whether it is a prefetch: subresource_plan.rs), its cryptographic nonce metadata the nonce of
// `el` where an element makes it — its violations reported. No script element's (`script_element_request_blocked`) nor
// a module graph's (`module_request_blocked`), whose metadata say more.
pub(crate) fn request_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, plan: u32, el: Option<NodeId>) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() {
        return false;
    }
    let (destination, prefetch) = (crate::subresource_plan::destination(plan), crate::subresource_plan::prefetch(plan));
    let (nonce, integrity) = match el.filter(|_| matches!(destination, "script" | "style")) {
        Some(el) => (arena.csp_nonce(el).unwrap_or_default(), arena.get(el).and_then(|n| n.plain_attr("integrity")).unwrap_or("").to_owned()),
        None => Default::default(),
    };
    let origin = arena.csp_self_origin();
    let request = Request { url, destination, nonce: &nonce, integrity: &integrity, prefetch, ..Request::default() };
    let blocked = arena.csp.request_blocked(&request, origin.as_ref());
    flush(scope, cid);
    blocked
}
// …whether an image at `url` that realm `cid`'s document needs no request for, another having it, is its to show: what that
// violates report-only reported, as a request would — and, blocked by an enforced one, nothing, which its request reports.
pub(crate) fn image_shared(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() {
        return true;
    }
    if image_refused(arena, url) {
        return false;
    }
    let origin = arena.csp_self_origin();
    arena.csp.request_blocked(&image_request(url), origin.as_ref());
    flush(scope, cid);
    true
}
// …whether an enforced policy of the realm entered refuses it, nothing reported.
pub(crate) fn image_refused(arena: &crate::dom::RealmArena, url: &str) -> bool {
    let policies = &arena.csp.policies;
    violated(policies, &image_request(url), arena.csp_self_origin().as_ref(), 0).iter().any(|&(i, _)| policies[i].disposition == Disposition::Enforce)
}
fn image_request(url: &str) -> Request<'_> {
    Request { url, destination: "image", ..Request::default() }
}

// …a plugin's of no URL, an `<object>`'s or an `<embed>`'s chosen by its `type` alone: "it MUST be blocked if object-src's
// value is 'none', but will otherwise be allowed" (§6.1.11) — an empty list, which matches nothing too, that value.
pub(crate) fn plugin_without_url(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let csp = &mut crate::dom::realm(scope, cid).csp;
    if csp.is_empty() {
        return;
    }
    let matches_none = |list: &[Expression]| !list.iter().any(|e| matches!(e, Expression::Scheme(_) | Expression::Host { .. } | Expression::Star | Expression::Keyword(Keyword::SelfOrigin)));
    let violated: Vec<usize> = (0..csp.policies.len()).filter(|&i| csp.policies[i].governing("object-src").is_some_and(|d| matches_none(&d.sources))).collect();
    for policy in violated {
        csp.violate(policy, "object-src", Resource::Url(String::new()), None, None);
    }
    flush(scope, cid);
}

// …for a navigation of the navigable of `container`, of realm `cid`'s document, to a `data:` or `blob:` URL, which no
// request of the host's makes (navigate.rs `embedder_blocks`).
pub(crate) fn frame_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, container: NodeId) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() {
        return false;
    }
    let destination = crate::frame_navigation::destination(arena, container);
    let origin = arena.csp_self_origin();
    let blocked = arena.csp.request_blocked(&Request { url, destination, ..Request::default() }, origin.as_ref());
    flush(scope, cid);
    blocked
}

// Whether the form-action of realm `cid`'s document blocks the submission of a form of its whose request is `request`
// (form-fields.js `formSerialize`) — a `javascript:` URL's too, HTML's "navigate to a javascript: URL" — which else
// carries the number of the check its redirects are asked of (`formCheck`: navigate.rs).
// (…asked as the form is submitted, before it chooses a navigable, and one blocked making no navigation, as Chrome,
// Firefox and WPT form-action-src-blocked have it, where HTML's first hop of its fetch makes an error document)
pub(crate) fn form_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, request: v8::Local<'_, v8::Object>) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if !arena.csp.policies.iter().any(|p| p.directive("form-action").is_some()) && !arena.upgrades_insecure_requests(cid) {
        return false;
    }
    let Some(check) = arena.current_request_check() else { return false };
    let blocked = check.blocks_form(&crate::form_entries::request_url(scope, request), None);
    collect_found(scope, true);
    if let Some(key) = v8::String::new(scope, "formCheck") {
        let number = v8::Number::new(scope, check.number as f64);
        request.set(scope, key.into(), number.into());
    }
    keep_submitted(check);
    blocked
}

// Realm `cid`'s CSP list, the list its policy container was made with.
pub(crate) fn set_list(scope: &mut v8::PinScope<'_, '_>, cid: i32, list: Option<String>) {
    let csp = &mut crate::dom::realm(scope, cid).csp;
    csp.set(list);
    let has_policy = !csp.is_empty();
    crate::dom::dom(scope).csp_seen |= has_policy;
    crate::trusted_types::note(scope, cid);
}

// …whether one of `url` might be, none of it reported: a look that makes no request.
pub(crate) fn request_may_be_blocked(arena: &mut RealmArena, url: &str, destination: &str) -> bool {
    if arena.csp.is_empty() {
        return false;
    }
    let origin = arena.csp_self_origin();
    let pending = std::mem::take(&mut arena.csp.pending);
    let blocked = arena.csp.request_blocked(&Request { url, destination, ..Request::default() }, origin.as_ref());
    arena.csp.pending = pending;
    blocked
}

// "Should request be blocked by Content Security Policy?" for a module graph's request `request` of realm `cid` past its
// entry's, its nonce and parser metadata those of the script that refers it (module_map.rs `Options`) — its violations
// reported.
pub(crate) fn module_request_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, request: &Request<'_>) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if arena.csp.is_empty() {
        return false;
    }
    let origin = arena.csp_self_origin();
    let blocked = arena.csp.request_blocked(request, origin.as_ref());
    flush(scope, cid);
    blocked
}

// The violations the checks of the node `el`'s realm found, reported (`flush`).
pub(crate) fn flush_of(scope: &mut v8::PinScope<'_, '_>, el: NodeId) {
    if let Some(cid) = crate::dom::dom(scope).arena.get(el).map(|n| n.realm) {
        flush(scope, cid);
    }
}

// ── Ops ──

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "cspMetaSteps", meta_steps_op);
    crate::dom::register(scope, ns, "baseSteps", base_steps_op);
    crate::dom::register(scope, ns, "cspStringCompilationBlocked", string_compilation_op);
    crate::dom::register(scope, ns, "formActionBlocked", form_action_blocked_op);
    crate::dom::register(scope, ns, "asDriverScript", as_driver_script);
    crate::dom::register(scope, ns, "cspCollect", collect_op);
    crate::dom::register(scope, ns, "cspAskingPlace", asking_place_op);
    crate::dom::register(scope, ns, "cspAskedFrom", asked_from_op);
}

// __dom.formActionBlocked(request) -> `form_blocked`, for the calling realm's document: a submission the host makes.
fn form_action_blocked_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(request) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(form_blocked(scope, cid, request));
}

// __dom.cspCollect(): what the host found violated, of what the script running now asked it for, reported now (`collect`).
fn collect_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    collect_found(scope, true);
}

// __dom.cspAskingPlace(url) -> `[file, line, column]`, where the script asking for a request to be made on a task after it is
// (`asking_place`), or undefined; __dom.cspAskedFrom(place): what is made from here on is asked for from there, undefined
// ending it.
fn asking_place_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    if crate::dom::realm(scope, cid).csp.is_empty() {
        return;
    }
    let url = args.get(0).to_rust_string_lossy(scope);
    let place = asking_place(scope, cid, Some(&url), "");
    rv.set(place_value(scope, place));
}
fn asked_from_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let place = place_of(scope, args.get(0));
    let cid = crate::dom::realm_id(scope);
    asked_from(crate::dom::realm(scope, cid), place);
}

// __dom.cspMetaSteps(nid): a connected `<meta http-equiv=Content-Security-Policy>`'s steps (`csp_meta_inserted`), in
// its node document's realm.
fn meta_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let Some(realm) = crate::dom::dom(scope).arena.get(id).map(|n| n.realm) else { return };
    let arena = crate::dom::realm(scope, realm);
    arena.csp_meta_inserted(id, realm);
    if !arena.csp.is_empty() {
        crate::dom::dom(scope).csp_seen = true;
        crate::trusted_types::note(scope, realm);
    }
}

// __dom.baseSteps(nid): a connected `<base>`'s steps — its document's base URL frozen, which its Content Security Policy
// may block (document_state.rs `base_blocked`).
fn base_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    arena.document_base_url(arena.root_of(id));
    collect_found(scope, true);
}

// __dom.cspStringCompilationBlocked(code) -> whether the calling realm's CSP list blocks compiling the string `code` — a
// string timer's handler (HTML timer initialization steps: EnsureCSPDoesNotBlockStringCompilation), its violation reported.
fn string_compilation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    if crate::dom::realm(scope, cid).csp.is_empty() {
        return rv.set_bool(false);
    }
    let code = args.get(0).to_rust_string_lossy(scope);
    let blocked = crate::dom::realm(scope, cid).csp.compilation_blocked(&code, false);
    flush(scope, cid);
    rv.set_bool(blocked);
}

// __dom.asDriverScript(run) -> `run()`: a script the test runs (`evaluate_script`, `execute_script`,
// `evaluate_async_script`) in the calling realm, from its compiling to the microtask checkpoint after it: the strings that
// realm compiles meanwhile — the script's own `eval`, a page function's it calls — no Content Security Policy governs. WebDriver's
// "execute a function body" is "not associated with any particular element, and is therefore not subject to the document
// CSP directives"; how far that goes it leaves open. Chrome 159 lets the realm compile for as long as the evaluation takes,
// as here (CDP's `Runtime.evaluate`, `allowUnsafeEvalBlockedByCSP`) — another realm's `eval`, WebAssembly and what a later
// task compiles governed again; Firefox 162 lets the script's own code compile whenever it runs, and no function of the
// page's it calls (measured 2026-12-22). Both govern a string timer, and the scripts and handlers it puts in the page.
// (…the one it runs in — a dialog's listener evaluating, an app answering its request — running on as it returns; and
// ended here however it ends, one terminated running no `finally` of its own)
fn as_driver_script(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(run) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = crate::dom::realm_id(scope);
    let before = crate::dom::dom(scope).driver_script.replace(cid);
    let undefined = v8::undefined(scope).into();
    let result = run.call(scope, undefined, &[]);
    crate::dom::dom(scope).driver_script = before;
    if let Some(result) = result {
        rv.set(result);
    }
}

// What src/v8_shim.cc has compiled: a string `eval` or `Function` was handed, the text V8 made of a `Function`'s arguments
// that are TrustedScripts all, a TrustedScript `eval` was handed, or WebAssembly.
pub(crate) const COMPILES_TRUSTED_ARGUMENTS: u32 = 1;
pub(crate) const COMPILES_TRUSTED_SCRIPT: u32 = 2;
const COMPILES_WASM: u32 = 3;

// src/v8_shim.cc's hook: whether what the realm of `context` compiles to code — `kind` — is
// blocked by its document's CSP list, its violation reported. Nothing is asked of an isolate where no
// document had a policy, nor of a test's script's (`asDriverScript`).
#[unsafe(no_mangle)]
extern "C" fn csim_codegen_blocked(isolate: v8::UnsafeRawIsolatePtr, context: *const v8::Context, source: *const v8::Value, kind: u32) -> bool {
    let mut ptr = isolate;
    // SAFETY: V8 calls the hook on the isolate's own thread, inside its compile, no borrow of the engine's state held.
    let iso = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut ptr) };
    match iso.get_slot_mut::<crate::dom::Dom>() {
        Some(d) if d.csp_seen => {}
        _ => return false,
    }
    // SAFETY: the shim hands handles of the hook's own scope (a `Local`'s representation), never null ones.
    let (context, source): (v8::Local<v8::Context>, v8::Local<v8::Value>) = unsafe { (std::mem::transmute(context), std::mem::transmute(source)) };
    v8::callback_scope!(unsafe scope, context);
    // (…the handles it makes in a scope of its own, not the compile's)
    v8::scope!(let scope, scope);
    let global = context.global(scope);
    let Some(cid) = crate::dom::realm_of_global(scope, global) else { return false };
    if crate::dom::dom(scope).arena.enter_known(cid).is_none_or(|a| a.csp.is_empty()) {
        return false;
    }
    if kind != COMPILES_WASM {
        if crate::dom::dom(scope).driver_script == Some(cid) {
            return false;
        }
        let code = crate::dom::utf16_arg(scope, source);
        return crate::trusted_types::compilation_blocked(scope, cid, &code, kind);
    }
    let blocked = crate::dom::realm(scope, cid).csp.compilation_blocked("", true);
    flush(scope, cid);
    blocked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(text: &str) -> Csp {
        let mut csp = Csp::default();
        csp.set(header_list(&[text.to_owned()], &[]));
        csp
    }
    fn request<'a>(url: &'a str, destination: &'a str) -> Request<'a> {
        Request { url, destination, parser_inserted: true, ..Request::default() }
    }

    #[test]
    fn a_header_list_splits_on_commas_and_keeps_disposition() {
        let l = header_list(&["script-src 'self', img-src 'none'".to_owned()], &["default-src *".to_owned(), "  ".to_owned()]).unwrap();
        assert_eq!(l, "EH script-src 'self'\nEH img-src 'none'\nRH default-src *");
        assert_eq!(parse_list(&l)[2].disposition, Disposition::Report);
        assert_eq!(sandbox_values("EH sandbox allow-scripts\nRH sandbox\nEM sandbox"), vec!["allow-scripts"]);
    }

    #[test]
    fn requests_match_hosts_schemes_ports_paths_and_self() {
        let origin = Origin::of("http://site.test:8000");
        let mut csp = list("img-src 'self' https://*.cdn.test/img/ data:; script-src 'none'");
        let blocked = |csp: &mut Csp, url: &str, dest: &str| csp.request_blocked(&request(url, dest), origin.as_ref());
        assert!(!blocked(&mut csp, "http://site.test:8000/a.png", "image"));
        assert!(blocked(&mut csp, "http://site.test:9000/a.png", "image"));
        assert!(!blocked(&mut csp, "https://x.cdn.test/img/a.png", "image"));
        assert!(blocked(&mut csp, "https://cdn.test/img/a.png", "image"));
        assert!(!blocked(&mut csp, "data:image/png,x", "image"));
        assert!(blocked(&mut csp, "http://site.test:8000/a.js", "script"));
        assert!(!blocked(&mut csp, "http://evil.test/f.woff", "font"));
    }

    #[test]
    fn a_request_to_an_ip_address_matches_a_host_source_naming_it() {
        let mut csp = list("script-src http://127.0.0.1:3000");
        assert!(!csp.request_blocked(&request("http://127.0.0.1:3000/a.js", "script"), None));
        assert!(csp.request_blocked(&request("http://127.0.0.2:3000/a.js", "script"), None));
    }

    #[test]
    fn a_worker_is_a_script_where_script_src_stands_for_worker_src_or_strict_dynamic_does() {
        let worker = |policy: &str| list(policy).request_blocked(&Request { parser_inserted: false, ..request("http://a.test/w.js", "worker") }, None);
        assert!(!worker("script-src 'strict-dynamic'"));
        for directive in ["worker-src", "child-src", "default-src"] {
            assert!(!worker(&format!("{directive} 'strict-dynamic'")));
            assert!(worker(&format!("{directive} 'nonce-n0'")));
        }
        assert!(worker("default-src 'strict-dynamic'; script-src 'nonce-n0'"));
        assert!(worker("script-src 'strict-dynamic'; worker-src 'self'"));
        assert!(!worker("script-src 'none'; child-src http://a.test"));
    }

    #[test]
    fn a_check_keeps_what_the_host_finds_for_its_thread() {
        let mut csp = list("worker-src 'self'");
        let check = csp.request_check(Origin::of("http://a.test").as_ref()).unwrap();
        assert!(!request_blocked_for_ruby(Some(check.number), "http://a.test/w.js".to_owned(), "worker".to_owned()));
        assert!(check.blocks_redirect("http://a.test/w.js", "http://b.test/w.js", "worker"));
        assert!(matches!(lock(&check.found).as_deref(), Some([Finding::Violation(Violation { directive: "worker-src", resource: Resource::Url(url), .. })]) if url == "http://a.test/w.js"));
        assert!(check.blocks_response("http://a.test/w.js", "http://b.test/w.js", "worker", false));
        assert!(!check.blocks_response("http://a.test/w.js", "", "worker", false));
        let paths = list("img-src http://a.test/img/").request_check(None).unwrap();
        let answered = |redirected| paths.blocks_response("http://a.test/img/a.png", "http://a.test/other.png", "image", redirected);
        assert!(answered(false) && !answered(true));
        let number = check.number;
        // (…its worker gone, it blocks and keeps nothing)
        drop(csp);
        assert!(check.blocks_redirect("http://a.test/w.js", "http://b.test/w.js", "worker"));
        assert!(lock(&check.found).is_none());
        drop(check);
        assert!(!request_blocked_for_ruby(Some(number), "http://b.test/w.js".to_owned(), "worker".to_owned()));
    }

    #[test]
    fn a_script_is_reported_by_the_strongest_hash_its_directive_names() {
        let hashed = |policy: &str, destination: &str| {
            let csp = list(policy);
            hashes(&csp.policies, "http://a.test/a.js#f", destination, || Some(b"x".to_vec()))
                .into_iter()
                .map(|f| match f {
                    Finding::Hash(h) => h.hash,
                    Finding::Violation(_) => unreachable!(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(hashed("script-src * 'report-sha256'; report-to e", "script"), ["sha256-LXEWQrcmsEQBYnyp+6wy9chTD7GQPMTbAiWHF5IaSIE="]);
        assert!(hashed("default-src * 'report-sha512' 'report-sha256'; report-to e", "script")[0].starts_with("sha512-"));
        assert_eq!(hashed("script-src * 'report-sha256'; report-to e", "worker").len(), 1);
        for (policy, destination) in [
            ("script-src * 'report-sha256'", "script"),
            ("script-src * 'report-sha256'; script-src-elem *; report-to e", "script"),
            ("default-src * 'report-sha256'; report-to e", "worker"),
            ("default-src * 'report-sha256'; report-to e", "style"),
        ] {
            assert!(hashed(policy, destination).is_empty(), "{policy} {destination}");
        }
    }

    #[test]
    fn string_compilation_needs_unsafe_eval() {
        assert!(list("default-src 'self'").compilation_blocked("1", false));
        assert!(!list("script-src 'unsafe-eval'").compilation_blocked("1", false));
        assert!(!list("img-src 'none'").compilation_blocked("1", false));
        assert!(!list("script-src 'wasm-unsafe-eval'").compilation_blocked("", true));
        // (…and the imports of what is compiled so asked of a script-src)
        assert!(list("script-src 'nonce-n0' 'unsafe-eval'").asks_evaluated_imports());
        assert!(!list("script-src 'nonce-n0'").asks_evaluated_imports());
        assert!(!list("img-src 'none'").asks_evaluated_imports());
    }
}
