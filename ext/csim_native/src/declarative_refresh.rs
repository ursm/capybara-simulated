// HTML's shared declarative refresh steps — a `<meta http-equiv=refresh>` inserted, a `Refresh` response header — the
// engine's: what the value says (a delay in seconds and, optionally, a URL), whether the document refreshes at all (its
// sandboxing may block a `<meta>`'s), where to, and when its delay begins: as the document has completely loaded, or now,
// where it has (`RealmState::refresh`). The bindings wait out the delay, ask for the URL where the refresh still stands and
// navigate (location.js `realmHooks.declarativeRefresh`).
//
// Of two the one that comes due first is the document's, the later where they come due together (Chrome 159, Firefox 162),
// where HTML has the first alone: "If document's will declaratively refresh is true, then return". And `stop()`, in the
// document or one round it, lets go of it, as does a navigation the document's Location or a link of it begins (both again),
// neither of which HTML's "if the user has not canceled the redirect" says.

use crate::dom::{nid_arg, realm, realm_id, register, NodeId, RealmArena};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "declarativeRefresh", declarative_refresh_op);
    register(scope, ns, "refreshDue", refresh_due_op);
    register(scope, ns, "refreshesAtOnce", refreshes_at_once_op);
}

// A document's declarative refresh: what it waits for, in milliseconds, and where it goes; `due` the event loop's time it is
// up at, none before the document has completely loaded; and `number` which one it is, that the bindings' timer asks by.
pub(crate) struct Refresh {
    delay: f64,
    url: String,
    due: Option<f64>,
    number: u32,
}

// The value's parts: its delay in seconds and the URL string it names, none for the document's own — None where it is
// no refresh (HTML's steps 2-10: no digits and no ".", a delay followed by anything but a separator).
fn parse(input: &str) -> Option<(f64, Option<&str>)> {
    let ws = |c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ');
    let mut rest = input.trim_start_matches(ws);
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (time, after) = rest.split_at(digits);
    if time.is_empty() && !after.starts_with('.') {
        return None;
    }
    let time = if time.is_empty() { 0.0 } else { time.parse::<f64>().unwrap_or(f64::MAX) };
    rest = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !rest.is_empty() {
        if !rest.starts_with(|c: char| c == ';' || c == ',' || ws(c)) {
            return None;
        }
        rest = rest.trim_start_matches(ws);
        if rest.starts_with([';', ',']) {
            rest = &rest[1..];
        }
        rest = rest.trim_start_matches(ws);
    }
    if rest.is_empty() {
        return Some((time, None));
    }
    // (…an optional `url=` before it, each letter of either case, white space around its "=": a "u" that begins no whole
    // `url=` leaves the URL what the value has from it, quotes and all — HTML's "parse" — and otherwise a quoted one is
    // taken up to its closing quote, where it has one: "skip quotes")
    let bytes = rest.as_bytes();
    let url = if bytes[0].eq_ignore_ascii_case(&b'u') {
        let tail = (bytes.len() >= 3 && bytes[1..3].eq_ignore_ascii_case(b"rl")).then(|| rest[3..].trim_start_matches(ws));
        match tail.and_then(|t| t.strip_prefix('=')) {
            Some(value) => unquoted(value.trim_start_matches(ws)),
            None => rest,
        }
    } else {
        unquoted(rest)
    };
    Some((time, Some(url)))
}

// …a URL string from its opening quote, if any, up to its closing one, where it has one.
fn unquoted(url: &str) -> &str {
    match url.chars().next().filter(|&c| c == '"' || c == '\'') {
        Some(quote) => url[1..].split(quote).next().unwrap_or(""),
        None => url,
    }
}

impl RealmArena {
    // HTML's shared declarative refresh steps for document `doc` of realm `cid` and the value `input` — a `<meta>`'s
    // (`meta`) or a `Refresh` header's: the delay in milliseconds and the URL to navigate to once it is up, or None for
    // none: a document with no browsing context, a value that is none, a URL that fails to parse or is a `javascript:`
    // one, and a `<meta>` whose document's sandboxing blocks automatic features.
    fn declarative_refresh(&mut self, cid: i32, doc: NodeId, input: &str, meta: bool) -> Option<(f64, String)> {
        if !self.document_states.has_browsing_context(doc) || meta && self.sandboxed(cid, crate::sandbox::AUTOMATIC_FEATURES) {
            return None;
        }
        let (seconds, url) = parse(input)?;
        // (…none named its document's URL, as it is — its fragment kept, a navigation to it a fragment one — where a named
        // one, an empty one too, is parsed against its base URL)
        let url = match url {
            Some(url) => self.parse_document_url(doc, url)?,
            None => ada_url::Url::parse(&self.document_url(doc, false), None).ok()?,
        };
        if url.protocol().eq_ignore_ascii_case("javascript:") {
            return None;
        }
        Some(((seconds * 1000.0).min(f64::from(i32::MAX)), url.href().to_owned()))
    }
    // The refresh of realm `cid`'s document, which has completely loaded, its delay begun: that and its number.
    pub(crate) fn begin_refresh(&mut self, cid: i32) -> Option<(f64, u32)> {
        let now = self.event_loop.now();
        let refresh = self.realm_state_mut(cid)?.refresh.as_mut()?;
        refresh.due = Some(now + refresh.delay);
        Some((refresh.delay, refresh.number))
    }
    // …let go of.
    pub(crate) fn cancel_refresh(&mut self, cid: i32) {
        if let Some(state) = self.realm_state_mut(cid) {
            state.refresh = None;
        }
    }
    // Whether the document of realm `cid` refreshes with no delay: what has `document.open()` abort its requests, as a
    // navigation under way does — and the refresh still comes, which is the text's (whatwg/html#4003) and Firefox 162's:
    // Chrome 159 lets go of it.
    pub(crate) fn refreshes_at_once(&mut self, cid: i32) -> bool {
        self.realm_state_mut(cid).and_then(|state| state.refresh.as_ref()).is_some_and(|refresh| refresh.delay == 0.0)
    }
}

// __dom.declarativeRefresh(docNid, input, meta) -> `[delayMs, number]` (`declarative_refresh`) where its delay begins now —
// the document completely loaded — or null: none, one kept till it is, or one that would come due after the one there is.
fn declarative_refresh_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let input = args.get(1).to_rust_string_lossy(scope);
    let meta = args.get(2).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let Some((delay, url)) = arena.declarative_refresh(cid, doc, &input, meta) else { return };
    let loaded = arena.document_states.lifecycle(doc).is_completely_loaded();
    let now = arena.event_loop.now();
    let Some(state) = arena.realm_state_mut(cid) else { return };
    if state.refresh.as_ref().is_some_and(|other| other.due.map_or(delay > other.delay, |due| now + delay > due)) {
        return;
    }
    state.refreshes += 1;
    state.refresh = Some(Refresh { delay, url, due: None, number: state.refreshes });
    if loaded && let Some(begun) = arena.begin_refresh(cid) {
        rv.set(refresh_value(scope, begun));
    }
}
// `[delayMs, number]` of a refresh begun.
pub(crate) fn refresh_value<'s>(scope: &mut v8::PinScope<'s, '_>, (delay, number): (f64, u32)) -> v8::Local<'s, v8::Value> {
    let items = [v8::Number::new(scope, delay).into(), v8::Integer::new_from_unsigned(scope, number).into()];
    v8::Array::new_with_elements(scope, &items).into()
}
// __dom.refreshesAtOnce() -> `refreshes_at_once`, of the calling realm's document.
fn refreshes_at_once_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).refreshes_at_once(cid));
}
// __dom.refreshDue(number) -> the URL the calling realm's document refreshes to, the refresh of that number up — undefined
// where another took its place, or it was let go of.
fn refresh_due_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let number = args.get(0).uint32_value(scope);
    let cid = realm_id(scope);
    let Some(state) = realm(scope, cid).realm_state_mut(cid) else { return };
    if let Some(refresh) = state.refresh.take_if(|refresh| Some(refresh.number) == number)
        && let Some(url) = v8::String::new(scope, &refresh.url)
    {
        rv.set(url.into());
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    // HTML's steps: a delay of digits or one starting at ".", a separator, an optional `url=`, a quoted URL cut at its
    // closing quote — and none for a value with neither digits nor ".", or a delay run into anything else.
    #[test]
    fn parses_as_html_does() {
        assert_eq!(parse("0; url=/x"), Some((0.0, Some("/x"))));
        assert_eq!(parse("  5 ,URL = '/y' tail"), Some((5.0, Some("/y"))));
        assert_eq!(parse("1.5;\"/z\""), Some((1.0, Some("/z"))));
        assert_eq!(parse(".5"), Some((0.0, None)));
        assert_eq!(parse("3"), Some((3.0, None)));
        assert_eq!(parse("3 /w"), Some((3.0, Some("/w"))));
        assert_eq!(parse("3; u '/v'"), Some((3.0, Some("u '/v'"))));
        assert_eq!(parse("urlx; /a"), None);
        assert_eq!(parse("3x"), None);
        assert_eq!(parse("2; ur=/q"), Some((2.0, Some("ur=/q"))));
    }
}
