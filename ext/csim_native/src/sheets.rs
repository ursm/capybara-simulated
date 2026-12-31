// A realm's style sheets, as the style engine parses them: every `<style>` / `<link>` sheet and constructed sheet the
// page has, each by the id the page side names it with, parsed under the realm's lock (`RealmArena::style_lock`) —
// what the engine cascades (`StyleEngine::set_sheets`, `set_shadow_sheets`) and what CSSOM reads and writes. A sheet is
// made once and parsed again only when the page gives it other text; the `@import`s its parse met wait here for the
// page to fetch them (`import`).

use std::cell::RefCell;
use std::rc::Rc;

use cssparser::{Parser, ParserInput, SourceLocation};
use style::context::QuirksMode;
use style::media_queries::MediaList;
use style::parser::ParserContext;
use style::servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLock};
use style::stylesheets::import_rule::{ImportLayer, ImportSheet, ImportSupportsCondition};
use style::stylesheets::keyframes_rule::Keyframe;
use style::stylesheets::{
    AllowImportRules, CssRule, CssRuleType, CssRuleTypes, CssRules, DocumentStyleSheet, ImportRule, Origin, Stylesheet,
    StylesheetLoader, UrlExtraData,
};
use style::values::CssUrl;
use style_traits::ParsingMode;

// A sheet as the page hands it over: its text, the base URL its `url()`s resolve against, the media list it applies
// under, and whether it is a constructed sheet (`new CSSStyleSheet()`), whose `@import`s are ignored.
pub(crate) struct SheetSource {
    pub(crate) css: String,
    pub(crate) base: String,
    pub(crate) media: String,
    pub(crate) constructed: bool,
    // (…fetched by URL — a `<link>`'s, an `<?xml-stylesheet?>`'s — whose `base` is its location, which its `@import`s are
    // referred by; a `<style>`'s none)
    pub(crate) located: bool,
}

// A sheet of the realm's, and what the engine asks of its text without walking its rules: whether it reads a shadow
// host's descendants (`host_reads_descendants`). Its `version`
// moves when it is made of other text, so a CSSOM rule list of the one before is known for one of another sheet.
pub(crate) struct StoredSheet {
    pub(crate) sheet: DocumentStyleSheet,
    pub(crate) host_has: bool,
    pub(crate) version: u32,
    // A constructed sheet (`new CSSStyleSheet()`), which takes no `@import`.
    pub(crate) constructed: bool,
    // An `@import`ed sheet CSSOM reached (`adopt`): one the engine cascades through the sheet importing it.
    pub(crate) imported: bool,
    // Its CSSOM disabled flag (`StyleSheet.disabled`, a constructed sheet's `disabled` option): a disabled sheet takes
    // no part in the cascade, whatever owns or adopts it. Kept across a `replace` — the same sheet, of other text — as
    // its media list's text as CSSOM serializes it (`mediaText`, which the media list's writes set) and its disallow
    // modification flag (set while a `replace()` is pending: CSSOM §6.1.2).
    pub(crate) disabled: bool,
    pub(crate) media_text: Vec<u16>,
    pub(crate) modification_disallowed: bool,
    // …and whether its origin-clean flag is unset (CSSOM §6.1.2): a sheet of a response that is no CORS-same-origin one —
    // a no-cors request's of another origin, a failed load's — whose rules no script reads nor edits.
    pub(crate) origin_dirty: bool,
    // …and, for a sheet an owner has (`owner`, sheet_owners.rs `ownerSheet`): whether a script unset its disabled flag
    // (`enabled`: it takes part whatever its document's style sheet sets say), and whether those sets left it out when
    // last asked (`set_excluded`: the flag "add a CSS style sheet" set, kept once the owner lets it go).
    pub(crate) owner: Option<crate::dom::NodeId>,
    pub(crate) enabled: bool,
    pub(crate) set_excluded: bool,
    // …and whether it has a location of its own — a `<link>`'s, an `<?xml-stylesheet?>`'s, fetched by URL — which a
    // resource it requests is referred by (CSS Values 4 "fetch a style resource"); a `<style>`'s, a constructed one's
    // none: its document's.
    pub(crate) located: bool,
    // The parse is the store's kept one (`parsed`), which other sheets of the same text share — or one sharing that
    // parse's rules, its `@import`s its own (`interim`): CSSOM takes a copy of its own before it reaches a rule (`own`).
    shared: bool,
    // …and whether an `@import` of its asked for imports of its own, whose sheets land in its rules in place: one no
    // cache may know by its identity (`fixed`), its parse never kept.
    nested: bool,
    // …and, while its `@import`s are under way, what they answer, for the parse to be kept once they all have (`Track`).
    track: Option<Box<Track>>,
    // …and the base URL it has where the parse it shares was made at another — a `<style>`'s that reads no URL, of
    // another document's (`ParseKey::base`) — which the copy CSSOM takes is given (`own`).
    rebase: Option<UrlExtraData>,
}

// A rule a CSSOM object names (cssom_rule.rs): one of a sheet's rules — the engine's own, its `Arc`s cloned in, so it
// is the rule the engine cascades and stays readable once removed — or a keyframe of a `@keyframes`, and the id of the
// sheet it was found in (whose namespaces a selector is read under).
#[derive(Clone)]
pub(crate) enum Rule {
    Css(CssRule),
    Keyframe(Arc<Locked<Keyframe>>),
}
pub(crate) struct RuleRef {
    pub(crate) sheet: u32,
    pub(crate) rule: Rule,
    // The types of the rules it is inside: what a rule inserted into it may be, and — inside a style rule (nesting) —
    // that a selector it is given is relative to its parent's.
    pub(crate) containing: CssRuleTypes,
}

#[derive(Default)]
pub(crate) struct SheetStore {
    // By id — never one used before, so an id the page side kept past a reset (or a drop) names no other sheet.
    sheets: rustc_hash::FxHashMap<u32, StoredSheet>,
    next_id: u32,
    // The rules CSSOM objects name, by handle — never one used before, as a sheet's id — until the object goes.
    rules: rustc_hash::FxHashMap<u32, RuleRef>,
    next_rule: u32,
    pending: RefCell<Vec<PendingImport>>,
    // The URLs of the `@import`ed sheets whose response was no CORS-same-origin one (`import`): a sheet made of one is
    // origin-dirty (`imported_sheet`).
    dirty_imports: std::collections::HashSet<String>,
    // Each parse made, by what it was made of — kept across the realm's pages (a suite loads its app's sheets on every
    // page) and SHARED by every sheet of the same text until CSSOM reaches one, which then takes a copy of its own
    // (`own`): an edit is its owner's alone. One whose `@import`s were fetched is kept once they all have landed, with
    // what they answered (`Kept`); a sheet of its text has `@import`s of its own, fetched again, and IS that parse once
    // each has answered as that parse's did (`interim`, `import`).
    parsed: std::collections::HashMap<ParseKey, Kept>,
    // Whether a sheet of the page's may.
    pub(crate) asks_containers: bool,
    // …and whether one names `scroll-snap-type` (scroll_snap.rs `named`).
    pub(crate) names_snaps: bool,
    // The last identity a page's `@font-face` rule was given (style.rs `FaceIds`) — the realm's, so one never names
    // two rules, whatever style engine the realm has made since.
    pub(crate) last_face: std::cell::Cell<u32>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ParseKey {
    css_hash: u64,
    css_len: usize,
    // (…none for a `<style>`'s text that reads no URL, the same sheet whatever its document's URL: `reads_no_url`)
    base: Option<String>,
    media: String,
    constructed: bool,
    quirks: bool,
}
const PARSED_LIMIT: usize = 64;

// What the engine asks of a sheet's text without walking its rules, read off it once a parse: whether it may ask a
// container its size (container_queries.rs `asks`), or a scroll to snap (scroll_snap.rs `named`), and whether it reads a
// shadow host's descendants (`host_reads_descendants`).
#[derive(Clone, Copy)]
struct Reads {
    containers: bool,
    snaps: bool,
    host_has: bool,
}
impl Reads {
    fn of(css: &str) -> Reads {
        Reads {
            containers: crate::container_queries::asks(css),
            snaps: crate::scroll_snap::named(css),
            host_has: host_reads_descendants(css),
        }
    }
}

// A parse kept (`SheetStore::parsed`): the sheet, what its text reads, and what each `@import` it asked for answered as
// it landed, in the order it asked — none for a sheet that asked for none.
struct Kept {
    sheet: DocumentStyleSheet,
    reads: Reads,
    imports: Rc<[Landed]>,
}
// …one of those `@import`s: where its rule is among the sheet's, the media list its sheet was made with, what answered
// it, and the sheet that made — none where it was refused (a fetch that failed).
struct Landed {
    index: usize,
    media: Arc<Locked<MediaList>>,
    answer: Answer,
    sheet: Option<Arc<Stylesheet>>,
}
// What answered an `@import` (`SheetStore::import`): its request, the URL its response came from, the text it made —
// by hash and length, none for a fetch that failed — and the document's mode.
#[derive(PartialEq, Eq)]
struct Answer {
    url: String,
    referrer: Option<String>,
    location: String,
    css: Option<(u64, usize)>,
    quirks: bool,
}
// A sheet's `@import`s under way: where it is kept once they all have landed, what its text reads,
// where each rule is among its rules and what landed for it — and, for one made of a kept parse (`interim`), that
// parse, as long as every one so far answered as that parse's did. Let go of where an import's sheet asks for imports
// of its own, or CSSOM reaches the sheet (`own`): it is never kept.
struct Track {
    key: ParseKey,
    reads: Reads,
    indices: Vec<usize>,
    landed: Vec<Option<Landed>>,
    from: Option<(DocumentStyleSheet, Rc<[Landed]>)>,
}

fn text_hash(css: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    css.hash(&mut hasher);
    hasher.finish()
}

// An `@import` whose sheet has not arrived: the rule, the absolute URL it asked for, the location of the sheet that
// imports it — its request's referrer (CSS Values 4 "fetch a style resource"); none for a `<style>`'s, whose document's
// it is — and the media list its sheet will be made with. (KNOWN LIMIT: its request is made under its document's
// referrer policy, not under the one the importing sheet's response set.)
struct PendingImport {
    url: String,
    referrer: Option<String>,
    rule: Arc<Locked<ImportRule>>,
    media: Arc<Locked<MediaList>>,
    // The URLs of the sheets that import it, outermost first: one already among them is a cycle.
    chain: Vec<String>,
    // …and, for one of a sheet whose imports are tracked (`Track`), that sheet's id and version, and which of its
    // imports it is.
    of: Option<(u32, u32, usize)>,
}

// What a sheet's `@import`s ask while it is parsed: each is answered with a PENDING rule and noted, and the page
// supplies the sheet by its URL (`SheetStore::import`) — or REFUSED, when the sheet being parsed is among the ones
// importing it (an import cycle, which loads nothing) — or, of a URL that doesn't parse or an empty one (CSS Values: an
// invalid resource), at once with the empty sheet of a failed fetch, as Chrome and Firefox have it (Chrome none for the
// empty).
struct Loader<'a> {
    pending: &'a RefCell<Vec<PendingImport>>,
    chain: Vec<String>,
    referrer: Option<String>,
}

impl StylesheetLoader for Loader<'_> {
    fn request_stylesheet(
        &self,
        url: CssUrl,
        location: SourceLocation,
        lock: &SharedRwLock,
        media: Arc<Locked<MediaList>>,
        supports: Option<ImportSupportsCondition>,
        layer: ImportLayer,
    ) -> Arc<Locked<ImportRule>> {
        let href = url.url().map(|u| u.as_str().to_owned());
        let cycle = href.as_ref().is_some_and(|h| self.chain.contains(h));
        let refused = cycle || supports.as_ref().is_some_and(|s| !s.enabled);
        let sheet = match href {
            _ if refused => ImportSheet::new_refused(),
            Some(_) => ImportSheet::new_pending(),
            None => {
                let nowhere = UrlExtraData::from(url::Url::parse("about:invalid").unwrap());
                ImportSheet::new(Arc::new(parse_sheet(lock, "", nowhere, Origin::Author, media.clone(), AllowImportRules::No, None, QuirksMode::NoQuirks)))
            }
        };
        let rule = Arc::new(lock.wrap(ImportRule { url, stylesheet: sheet, supports, layer, source_location: location }));
        if let (false, Some(url)) = (refused, href) {
            self.pending.borrow_mut().push(PendingImport { url, referrer: self.referrer.clone(), rule: rule.clone(), media, chain: self.chain.clone(), of: None });
        }
        rule
    }
}

impl StoredSheet {
    // Whether nothing writes to its rules in place: a kept parse (`SheetStore::parsed`), all its `@import`s landed,
    // which CSSOM takes a copy of before it reaches a rule (`SheetStore::own`).
    pub(crate) fn fixed(&self) -> bool {
        self.shared && self.track.is_none() && !self.nested
    }
}

impl SheetStore {
    pub(crate) fn get(&self, id: u32) -> Option<&StoredSheet> {
        self.sheets.get(&id)
    }

    // A sheet the page did not make — an `@import`ed one CSSOM reaches (`CSSImportRule.styleSheet`) — given an id.
    pub(crate) fn adopt(&mut self, sheet: DocumentStyleSheet) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let stored = StoredSheet {
            sheet,
            host_has: false,
            version: id,
            constructed: false,
            imported: true,
            disabled: false,
            media_text: Vec::new(),
            modification_disallowed: false,
            origin_dirty: false,
            owner: None,
            enabled: false,
            set_excluded: false,
            located: false,
            shared: false,
            nested: false,
            track: None,
            rebase: None,
        };
        self.sheets.insert(id, stored);
        id
    }

    pub(crate) fn rule(&self, handle: u32) -> Option<&RuleRef> {
        self.rules.get(&handle)
    }

    // …and the rule a CSSOM object names by `handle` made another of its kind, in its place (font_feature_rule.rs).
    pub(crate) fn set_rule(&mut self, handle: u32, rule: Rule) {
        if let Some(r) = self.rules.get_mut(&handle) {
            r.rule = rule;
        }
    }
    // The URL the sheet `id` was fetched at, where it was: a `<link>`'s, an `@import`ed one's.
    pub(crate) fn location(&self, lock: &SharedRwLock, id: u32) -> Option<String> {
        self.sheets.get(&id).filter(|s| s.located || s.imported)?;
        self.base(lock, id)
    }
    // …and the base URL it was parsed at.
    pub(crate) fn base(&self, lock: &SharedRwLock, id: u32) -> Option<String> {
        Some(self.sheets.get(&id)?.sheet.0.contents.read_with(&lock.read()).url_data.as_str().to_owned())
    }

    // A handle on `rule` of the sheet `sheet`, for a CSSOM object.
    pub(crate) fn hand_out(&mut self, sheet: u32, rule: Rule, containing: CssRuleTypes) -> u32 {
        let handle = self.next_rule;
        self.next_rule += 1;
        self.rules.insert(handle, RuleRef { sheet, rule, containing });
        handle
    }

    // The CSSOM object naming `handle` is gone.
    pub(crate) fn drop_rule(&mut self, handle: u32) {
        self.rules.remove(&handle);
    }

    // What `@import`s a rule inserted into the sheet asked for (sheet's loader): the URLs, as `make` returns them —
    // referred by `referrer`, the sheet's location where it has one.
    pub(crate) fn loader(&self, chain: Vec<String>, referrer: Option<String>) -> impl StylesheetLoader + '_ {
        Loader { pending: &self.pending, chain, referrer }
    }
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.borrow().len()
    }
    pub(crate) fn waiting_after(&self, before: usize) -> Vec<(String, Option<String>)> {
        self.waiting_since(before)
    }

    // A new sheet of `source` (in a document of `quirks` mode): its id, and the URLs its `@import`s wait for (each with
    // its referrer: `waiting_since`).
    pub(crate) fn make(&mut self, lock: &SharedRwLock, source: &SheetSource, quirks: bool) -> (u32, Vec<(String, Option<String>)>) {
        let before = self.pending.borrow().len();
        let id = self.next_id;
        self.next_id += 1;
        let stored = self.parse(lock, source, quirks, id, id);
        self.sheets.insert(id, stored);
        (id, self.waiting_since(before))
    }

    // The sheet `id` made of `source` instead: the URLs its `@import`s wait for. (A new `Stylesheet`, so the engine,
    // which keeps a sheet by identity, takes it as the new sheet it is.)
    pub(crate) fn replace(&mut self, lock: &SharedRwLock, id: u32, source: &SheetSource, quirks: bool) -> Vec<(String, Option<String>)> {
        let before = self.pending.borrow().len();
        let version = self.next_id;
        self.next_id += 1;
        let stored = self.parse(lock, source, quirks, id, version);
        if let Some(sheet) = self.sheets.get_mut(&id) {
            let (media_text, modification_disallowed) = (std::mem::take(&mut sheet.media_text), sheet.modification_disallowed);
            let (owner, enabled, set_excluded, origin_dirty) = (sheet.owner, sheet.enabled, sheet.set_excluded, sheet.origin_dirty);
            *sheet = StoredSheet { disabled: sheet.disabled, media_text, modification_disallowed, origin_dirty, owner, enabled, set_excluded, ..stored };
        }
        self.waiting_since(before)
    }

    // The sheet `id` applies under `media` now — the same sheet, its rules (and the CSSOM objects naming them) kept.
    pub(crate) fn set_media(&mut self, lock: &SharedRwLock, id: u32, media: &str, quirks: bool) {
        let Some(stored) = self.sheets.get(&id) else { return };
        let url = stored.sheet.0.contents.read_with(&lock.read()).url_data.clone();
        let list = media_list(media, &url, mode(quirks));
        *stored.sheet.0.media.write_with(&mut lock.write()) = list;
    }

    // Whether the sheet `id` is disabled.
    pub(crate) fn disabled(&self, id: u32) -> bool {
        self.sheets.get(&id).is_some_and(|s| s.disabled)
    }

    // The sheet `id`'s media text and disallow modification flag (`StoredSheet::media_text`)…
    pub(crate) fn stored_mut(&mut self, id: u32) -> Option<&mut StoredSheet> {
        self.sheets.get_mut(&id)
    }

    // The page has let go of the sheet `id`.
    pub(crate) fn drop_sheet(&mut self, id: u32) {
        self.sheets.remove(&id);
    }


    // The realm's page was replaced: none of its sheets is the next page's (and none of their ids will be).
    pub(crate) fn reset(&mut self) {
        self.sheets.clear();
        self.rules.clear();
        self.pending.get_mut().clear();
        self.dirty_imports.clear();
        (self.asks_containers, self.names_snaps) = (false, false);
    }

    // Whether the `@import`ed sheet at `url` was made of a response that is no CORS-same-origin one (`import`).
    pub(crate) fn import_origin_dirty(&self, url: &str) -> bool {
        self.dirty_imports.contains(url)
    }

    // The sheet at `url` arrived as `css` (None: no sheet is made for it) for the requests referred by `referrer` (None
    // its document), of a CORS-same-origin response where `clean`, at `location` — the URL its response came from, a
    // redirect's last — which its URLs resolve against: every `@import` waiting for it takes it, and the URLs its own
    // `@import`s wait for are returned, referred by that location — with the sheets that are a kept parse now, their
    // imports all landed (`settle`): each the one it was and the one it is, and its version, for the engine to cascade
    // the kept one in its place (`StyleEngine::swap_sheet`).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn import(
        &mut self,
        lock: &SharedRwLock,
        url: &str,
        referrer: Option<&str>,
        location: &str,
        css: Option<&str>,
        quirks: bool,
        clean: bool,
    ) -> (Vec<(String, Option<String>)>, Vec<(DocumentStyleSheet, DocumentStyleSheet, u32)>) {
        if clean {
            self.dirty_imports.remove(url);
        } else {
            self.dirty_imports.insert(url.to_owned());
        }
        let waiting: Vec<PendingImport> = {
            let mut pending = self.pending.borrow_mut();
            let (hit, rest) = std::mem::take(&mut *pending).into_iter().partition(|p| p.url == url && p.referrer.as_deref() == referrer);
            *pending = rest;
            hit
        };
        let before = self.pending.borrow().len();
        if let Some(css) = css {
            self.note(Reads::of(css));
        }
        let css_key = css.map(|css| (text_hash(css), css.len()));
        let mut settled = Vec::new();
        for p in waiting {
            let answer = Answer { url: url.to_owned(), referrer: referrer.map(str::to_owned), location: location.to_owned(), css: css_key, quirks };
            // (…a tracked sheet's import answered as the kept parse it was made of had it: that parse's sheet for it)
            let track = p.of.and_then(|(id, version, slot)| Some((self.track_mut(id, version)?, slot)));
            let kept = track.and_then(|(t, slot)| t.from.as_ref().map(|(_, imports)| &imports[slot])).filter(|l| l.answer == answer);
            let sheet = match kept {
                Some(l) => l.sheet.clone(),
                None => {
                    let asked = self.pending.borrow().len();
                    let sheet = match (css, url::Url::parse(location)) {
                        (Some(css), Ok(base)) => {
                            let chain = [&p.chain[..], &[url.to_owned()]].concat();
                            let loader = Loader { pending: &self.pending, chain, referrer: Some(location.to_owned()) };
                            let url = UrlExtraData::from(base);
                            Some(Arc::new(parse_sheet(lock, css, url, Origin::Author, p.media.clone(), AllowImportRules::Yes, Some(&loader), mode(quirks))))
                        }
                        _ => None,
                    };
                    // (…the kept parse it was made of had another answer — or this one asks for imports of its own, which
                    // no kept parse tracks)
                    let nested = self.pending.borrow().len() > asked;
                    if let Some((id, version, _)) = p.of {
                        let stored = self.sheets.get_mut(&id).filter(|s| s.version == version);
                        if let Some(stored) = stored {
                            if nested {
                                stored.track = None;
                                stored.nested = true;
                            } else if let Some(t) = stored.track.as_deref_mut() {
                                t.from = None;
                            }
                        }
                    }
                    sheet
                }
            };
            p.rule.write_with(&mut lock.write()).stylesheet = sheet.clone().map_or_else(ImportSheet::new_refused, ImportSheet::new);
            let Some((id, version, slot)) = p.of else { continue };
            if let Some(t) = self.track_mut(id, version) {
                t.landed[slot] = Some(Landed { index: t.indices[slot], media: p.media, answer, sheet });
                if let Some(swap) = self.settle(id) {
                    settled.push(swap);
                }
            }
        }
        (self.waiting_since(before), settled)
    }

    fn track_mut(&mut self, id: u32, version: u32) -> Option<&mut Track> {
        self.sheets.get_mut(&id).filter(|s| s.version == version)?.track.as_deref_mut()
    }

    // The sheet `id` once its last tracked `@import` has landed: the kept parse it was made of, every one of them having
    // answered as that parse's did — or else kept itself, for the next sheet of its text: the one it was and the one it
    // is now (itself, for one kept), and its version — a kept parse either way, which no write reaches in place.

    fn settle(&mut self, id: u32) -> Option<(DocumentStyleSheet, DocumentStyleSheet, u32)> {
        let stored = self.sheets.get_mut(&id)?;
        if stored.track.as_ref()?.landed.iter().any(Option::is_none) {
            return None;
        }
        let track = stored.track.take()?;
        stored.shared = true;
        if let Some((kept, _)) = track.from {
            let was = std::mem::replace(&mut stored.sheet, kept.clone());
            return Some((was, kept, stored.version));
        }
        let (sheet, version) = (stored.sheet.clone(), stored.version);
        let kept = Kept { sheet: sheet.clone(), reads: track.reads, imports: track.landed.into_iter().flatten().collect() };
        self.keep(track.key, kept);
        Some((sheet.clone(), sheet, version))
    }

    fn note(&mut self, reads: Reads) {
        self.asks_containers |= reads.containers;
        self.names_snaps |= reads.snaps;
    }
    fn keep(&mut self, key: ParseKey, kept: Kept) {
        if self.parsed.len() >= PARSED_LIMIT {
            self.parsed.clear();
        }
        self.parsed.insert(key, kept);
    }

    fn parse(&mut self, lock: &SharedRwLock, source: &SheetSource, quirks: bool, id: u32, version: u32) -> StoredSheet {
        let key = ParseKey {
            css_hash: text_hash(&source.css),
            css_len: source.css.len(),
            base: (source.located || source.constructed || !reads_no_url(&source.css)).then(|| source.base.clone()),
            media: source.media.clone(),
            constructed: source.constructed,
            quirks,
        };
        let key_base_free = key.base.is_none();
        let before = self.pending.borrow().len();
        let (sheet, reads, shared, track) = match self.parsed.get(&key) {
            Some(kept) if kept.imports.is_empty() => (kept.sheet.clone(), kept.reads, true, None),
            Some(kept) => {
                let (sheet, from) = (self.interim(lock, source, quirks, kept, id, version), (kept.sheet.clone(), kept.imports.clone()));
                let indices = from.1.iter().map(|l| l.index).collect::<Vec<_>>();
                let landed = indices.iter().map(|_| None).collect();
                let track = Track { key, reads: kept.reads, indices, landed, from: Some(from) };
                (sheet, track.reads, true, Some(Box::new(track)))
            }
            None => {
                let url = UrlExtraData::from(url::Url::parse(&source.base).unwrap_or_else(|_| url::Url::parse("about:blank").unwrap()));
                let imports = if source.constructed { AllowImportRules::No } else { AllowImportRules::Yes };
                // A sheet is the first link of its imports' chain, by its base: a fetched one's its location (a redirect's
                // last URL, where its imports' links are the URLs they were requested at), a `<style>`'s its document's base
                // URL.
                let chain = if source.constructed { Vec::new() } else { vec![source.base.clone()] };
                let media = Arc::new(lock.wrap(media_list(&source.media, &url, mode(quirks))));
                let referrer = source.located.then(|| source.base.clone());
                let loader = Loader { pending: &self.pending, chain, referrer };
                let sheet = parse_sheet(lock, &source.css, url, Origin::Author, media, imports, Some(&loader), mode(quirks));
                let sheet = DocumentStyleSheet(Arc::new(sheet));
                let reads = Reads::of(&source.css);
                // (…kept at once where it asked for no import — its rules are all it will ever have — and once its imports
                // have landed where it did, which their rules are told apart by)
                let mut pending = self.pending.borrow_mut();
                if pending.len() == before {
                    drop(pending);
                    self.keep(key, Kept { sheet: sheet.clone(), reads, imports: Rc::from([]) });
                    (sheet, reads, true, None)
                } else {
                    let guard = lock.read();
                    let rules = sheet.0.contents.read_with(&guard).rules(&guard);
                    let asked = &mut pending[before..];
                    let indices: Vec<usize> = asked.iter().filter_map(|p| rules.iter().position(|r| matches!(r, CssRule::Import(i) if Arc::ptr_eq(i, &p.rule)))).collect();
                    let track = (indices.len() == asked.len()).then(|| {
                        for (slot, p) in asked.iter_mut().enumerate() {
                            p.of = Some((id, version, slot));
                        }
                        let landed = indices.iter().map(|_| None).collect();
                        Box::new(Track { key, reads, indices, landed, from: None })
                    });
                    drop(guard);
                    (sheet, reads, false, track)
                }
            }
        };
        self.note(reads);
        let rebase = key_base_free.then(|| UrlExtraData::from(url::Url::parse(&source.base).unwrap_or_else(|_| url::Url::parse("about:blank").unwrap())));
        StoredSheet {
            sheet,
            host_has: reads.host_has,
            version,
            constructed: source.constructed,
            imported: false,
            disabled: false,
            media_text: Vec::new(),
            modification_disallowed: false,
            origin_dirty: false,
            owner: None,
            enabled: false,
            set_excluded: false,
            located: false,
            shared,
            nested: false,
            track,
            rebase,
        }
    }

    // A sheet of the kept parse `kept`'s text, whose `@import`s were fetched for it: a new sheet holding that parse's
    // rules — the parse is not made again — but `@import`s of its own, each asking for its sheet anew as that parse's
    // did, with the chain and the referrer this sheet gives it, its tracked import `slot` of the sheet `id` of
    // `version`. (They are its own: whether one has landed, and how, is this document's alone.)
    fn interim(&self, lock: &SharedRwLock, source: &SheetSource, quirks: bool, kept: &Kept, id: u32, version: u32) -> DocumentStyleSheet {
        let referrer = source.located.then(|| source.base.clone());
        let url = UrlExtraData::from(url::Url::parse(&source.base).unwrap_or_else(|_| url::Url::parse("about:blank").unwrap()));
        let media = Arc::new(lock.wrap(media_list(&source.media, &url, mode(quirks))));
        let sheet = parse_sheet(lock, "", url, Origin::Author, media, AllowImportRules::Yes, None, mode(quirks));
        let (rules, namespaces, source_map_url, source_url) = {
            let guard = lock.read();
            let contents = kept.sheet.0.contents.read_with(&guard);
            let mut rules = contents.rules(&guard).to_vec();
            let mut pending = self.pending.borrow_mut();
            for (slot, landed) in kept.imports.iter().enumerate() {
                let CssRule::Import(import) = &rules[landed.index] else { continue };
                let i = import.read_with(&guard);
                let rule = ImportRule {
                    url: i.url.clone(),
                    stylesheet: ImportSheet::new_pending(),
                    supports: i.supports.clone(),
                    layer: i.layer.clone(),
                    source_location: i.source_location,
                };
                let rule = Arc::new(lock.wrap(rule));
                let media = Arc::new(lock.wrap(landed.media.read_with(&guard).clone()));
                rules[landed.index] = CssRule::Import(rule.clone());
                pending.push(PendingImport {
                    url: landed.answer.url.clone(),
                    referrer: referrer.clone(),
                    rule,
                    media,
                    chain: vec![source.base.clone()],
                    of: Some((id, version, slot)),
                });
            }
            (rules, contents.namespaces.clone(), contents.source_map_url.clone(), contents.source_url.clone())
        };
        {
            let mut guard = lock.write();
            let contents = Arc::get_mut(sheet.contents.write_with(&mut guard)).expect("a sheet just made");
            contents.rules = Arc::new(lock.wrap(CssRules(rules)));
            contents.namespaces = namespaces;
            contents.source_map_url = source_map_url;
            contents.source_url = source_url;
        }
        DocumentStyleSheet(Arc::new(sheet))
    }

    // CSSOM is about to reach the sheet `id`'s rules: a sheet sharing a kept parse takes a copy of its own first — the
    // one it had and the one it has now, and its version, for the engine to cascade the copy where it cascaded the
    // other as that sheet (the others sharing the parse keep it).
    // (…and a sheet CSSOM reaches is kept for none: its `@import`s still under way land in the copy's rules.)
    pub(crate) fn own(&mut self, id: u32) -> Option<(DocumentStyleSheet, DocumentStyleSheet, u32)> {
        let stored = self.sheets.get_mut(&id)?;
        stored.track = None;
        if !stored.shared {
            return None;
        }
        let copy = DocumentStyleSheet(Arc::new(copy_of(&stored.sheet.0, stored.rebase.as_ref())));
        stored.shared = false;
        // (…the `@import`s under way, at any depth, land in the copy's rules: a sheet sharing a parse has fetched its own)
        let mut pending = self.pending.borrow_mut();
        if !pending.is_empty() {
            let guard = stored.sheet.0.shared_lock.read();
            let mut sheets = vec![(stored.sheet.0.contents.read_with(&guard).rules(&guard), copy.0.contents.read_with(&guard).rules(&guard))];
            while let Some((was, is)) = sheets.pop() {
                for (was, is) in was.iter().zip(is) {
                    let (CssRule::Import(was), CssRule::Import(is)) = (was, is) else { continue };
                    for p in pending.iter_mut().filter(|p| Arc::ptr_eq(&p.rule, was)) {
                        p.rule = is.clone();
                        p.of = None;
                    }
                    let (was, is) = (&was.read_with(&guard).stylesheet, &is.read_with(&guard).stylesheet);
                    if let (Some(was), Some(is)) = (was.as_sheet(), is.as_sheet()) {
                        sheets.push((was.contents.read_with(&guard).rules(&guard), is.contents.read_with(&guard).rules(&guard)));
                    }
                }
            }
        }
        drop(pending);
        Some((std::mem::replace(&mut stored.sheet, copy.clone()), copy, stored.version))
    }

    // (…each with the location of the sheet that imports it, its request's referrer: none for its document)
    fn waiting_since(&self, before: usize) -> Vec<(String, Option<String>)> {
        self.pending.borrow()[before..].iter().map(|p| (p.url.clone(), p.referrer.clone())).collect()
    }
}

// A copy of `sheet` — a deep one, its `@import`s' sheets copied too — at `url` where given.
fn copy_of(sheet: &Stylesheet, url: Option<&UrlExtraData>) -> Stylesheet {
    let lock = sheet.shared_lock.clone();
    let guard = lock.read();
    let media = Arc::new(lock.wrap(sheet.media.read_with(&guard).clone()));
    let contents = lock.wrap(sheet.contents.read_with(&guard).deep_clone(&lock, url, &guard));
    let disabled = std::sync::atomic::AtomicBool::new(sheet.disabled.load(std::sync::atomic::Ordering::SeqCst));
    drop(guard);
    Stylesheet { contents, media, shared_lock: lock, disabled }
}

// Whether a sheet of `css` reads no URL: nothing in it that resolves against its base URL — no `url(` nor image
// function (`image-set()`'s strings), no `@import`, no substitution (a `var()` or an `attr()`, whose value may be a
// URL), and no escape, which could spell any of those — so that it is the same sheet whatever its base.
fn reads_no_url(css: &str) -> bool {
    const READS: [&[u8]; 6] = [b"url", b"image", b"var(", b"attr(", b"@import", b"\\"];
    let bytes = css.as_bytes();
    !(0..bytes.len()).any(|i| {
        let first = bytes[i].to_ascii_lowercase();
        READS.iter().any(|r| r[0] == first && bytes[i..].len() >= r.len() && bytes[i..i + r.len()].eq_ignore_ascii_case(r))
    })
}

// `css` parsed as a sheet of `origin` at `url`, under `media`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_sheet(
    lock: &SharedRwLock,
    css: &str,
    url: UrlExtraData,
    origin: Origin,
    media: Arc<Locked<MediaList>>,
    imports: AllowImportRules,
    loader: Option<&dyn StylesheetLoader>,
    quirks: QuirksMode,
) -> Stylesheet {
    Stylesheet::from_str(css, url, origin, media, lock.clone(), loader, None, quirks, imports)
}

fn mode(quirks: bool) -> QuirksMode {
    if quirks { QuirksMode::Quirks } else { QuirksMode::NoQuirks }
}

// A `media` attribute's list (none for an empty one).
pub(crate) fn media_list(media: &str, url: &UrlExtraData, quirks: QuirksMode) -> MediaList {
    if media.is_empty() {
        return MediaList::empty();
    }
    let mut context = ParserContext::new(
        Origin::Author,
        url,
        Some(CssRuleType::Media),
        ParsingMode::DEFAULT,
        quirks,
        Default::default(),
        None,
        None,
        Default::default(),
    );
    let mut input = ParserInput::new(media);
    MediaList::parse(&mut context, &mut Parser::new(&mut input))
}

// Whether `css` holds a compound with both a `:host` and a `:has()` — read off the text, ASCII case-insensitively, a
// compound running to the next whitespace, combinator, comma, brace or semicolon outside parentheses, and a nested
// rule's `&` taken for a `:host` where its parent rule's selector names one (an at-rule's block passing its parent's
// on), comments and strings passed over: a `:has()` inside a `:host()` argument reads the host's light descendants, and one beside a `:host` its shadow
// tree's, as the featureless host's children there are (`:host:has()`). Either way the host's match moves with a
// change under it that the relative selector invalidation, which collects neither, does not see.
pub(crate) fn host_reads_descendants(css: &str) -> bool {
    let lower = blank_comments_and_strings(css.to_ascii_lowercase());
    // (…per open block, whether its rule's selector names a `:host`; and whether the prelude being read does so far)
    let mut blocks: Vec<bool> = Vec::new();
    let mut prelude = false;
    let (mut depth, mut compound_start, mut prelude_start) = (0, 0, 0);
    for (i, c) in lower.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            _ => {}
        }
        if depth > 0 || !(c.is_ascii_whitespace() || "<>+~,{};".contains(c)) {
            continue;
        }
        let compound = &lower[compound_start..i];
        compound_start = i + 1;
        let parent = blocks.last().copied().unwrap_or(false);
        let host = compound.contains(":host") || parent && compound.contains('&');
        if host && compound.contains(":has(") {
            return true;
        }
        prelude |= host;
        match c {
            '{' => blocks.push(prelude || parent && lower[prelude_start..i].trim_start().starts_with('@')),
            '}' => drop(blocks.pop()),
            ';' => {}
            _ => continue,
        }
        prelude = false;
        prelude_start = i + 1;
    }
    false
}

// `css` with each comment and quoted string, its delimiters included, turned to spaces — the rest where it was.
fn blank_comments_and_strings(css: String) -> String {
    let mut bytes = css.into_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let end = match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                (i + 2..bytes.len().saturating_sub(1)).find(|&j| bytes[j..].starts_with(b"*/")).map_or(bytes.len(), |j| j + 2)
            }
            quote @ (b'"' | b'\'') => {
                let mut j = i + 1;
                // (…a string token ends at a newline it holds unescaped, too — CSS Syntax §4.3.5)
                while j < bytes.len() && bytes[j] != quote && bytes[j] != b'\n' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                (j + 1).min(bytes.len())
            }
            _ => {
                i += 1;
                continue;
            }
        };
        bytes[i..end].fill(b' ');
        i = end;
    }
    // (…whole characters blanked, from one ASCII delimiter to the next)
    String::from_utf8(bytes).expect("UTF-8 blanked between ASCII delimiters")
}

#[cfg(test)]
mod tests {
    use super::*;

    // A `:has()` inside a `:host()` is found, and one beside a `:host` in its compound; one in another compound is not.
    #[test]
    fn a_host_condition_reading_descendants_is_found_in_the_text() {
        assert!(host_reads_descendants(":host(:has(.f)) p { margin: 1px }"));
        assert!(host_reads_descendants("p {} :HOST(.x:HAS(> b)) { color: red }"));
        assert!(!host_reads_descendants(":host(.x) p { color: red } .a:has(.b) { color: red }"));
        assert!(!host_reads_descendants(":host p:has(b) { color: red }"));
        assert!(!host_reads_descendants(":host(.x) p:has(b) { color: red }"));
        assert!(host_reads_descendants(":host(:is(.a, .b):has(i)) p { color: red }"));
        assert!(host_reads_descendants(":host:has(section h1) div { color: red }"));
        assert!(host_reads_descendants("div {}\n:has(> b):HOST{color:red}"));
        assert!(host_reads_descendants(":is(:host:has(i)) p { color: red }"));
        assert!(!host_reads_descendants(":host > p:has(b), .x:has(:nth-child(2n+1)) { color: red }"));
        assert!(host_reads_descendants(":host { color: red; &:has(.on) { color: blue } }"));
        assert!(host_reads_descendants(":host(.x), div { @media screen { &:HAS(> i) { color: blue } } }"));
        assert!(!host_reads_descendants(":host { color: red } p { &:has(.on) { color: blue } }"));
        assert!(!host_reads_descendants(":host { & p:has(.on) { color: blue } }"));
        assert!(host_reads_descendants(":host { content: \"}\"; /* { ) */ &:has(.on) { color: blue } }"));
        assert!(!host_reads_descendants("p::after { content: ':host:has(i)' }"));
        assert!(host_reads_descendants("p { content: ')' } :host:has(a b) { color: red }"));
        assert!(host_reads_descendants("p { content: 'x\n} :host:has(i) { color: red }"));
    }

    fn link(css: &str) -> SheetSource {
        SheetSource { css: css.to_owned(), base: "http://h/a.css".to_owned(), media: String::new(), constructed: false, located: true }
    }
    fn style(css: &str, base: &str) -> SheetSource {
        SheetSource { css: css.to_owned(), base: base.to_owned(), media: String::new(), constructed: false, located: false }
    }
    // The sheet of the store's sheet `id`, and its `@import` rule's sheet's rule count (None: none arrived).
    fn sheet_of(store: &SheetStore, id: u32) -> DocumentStyleSheet {
        store.get(id).unwrap().sheet.clone()
    }
    fn imported_rules(store: &SheetStore, lock: &SharedRwLock, id: u32) -> Option<usize> {
        let guard = lock.read();
        let sheet = sheet_of(store, id);
        let rules = sheet.0.contents.read_with(&guard).rules(&guard);
        let CssRule::Import(i) = &rules[0] else { panic!("no import first") };
        let i = i.read_with(&guard);
        i.stylesheet.as_sheet().map(|s| s.contents.read_with(&guard).rules(&guard).len())
    }
    const IMPORTING: &str = "@import 'i.css'; p { color: red }";
    const IMPORT: &str = "http://h/i.css";

    // A sheet of a text whose `@import`s were fetched is kept once they have landed; the next sheet of that text asks for
    // them again, and is that very parse once they answer as they did — or its own, with what they answered, where
    // they answer otherwise.
    #[test]
    fn a_sheet_whose_imports_answer_as_the_kept_parse_did_becomes_that_parse() {
        let lock = SharedRwLock::new();
        let mut store = SheetStore::default();
        let (a, waiting) = store.make(&lock, &link(IMPORTING), false);
        assert_eq!(waiting, vec![(IMPORT.to_owned(), Some("http://h/a.css".to_owned()))]);
        assert!(!store.get(a).unwrap().fixed());
        let (_, kept) = store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {} i {}"), false, true);
        assert!(kept.len() == 1 && Arc::ptr_eq(&kept[0].0 .0, &kept[0].1 .0) && Arc::ptr_eq(&kept[0].1 .0, &sheet_of(&store, a).0));
        assert!(store.get(a).unwrap().fixed());

        let (b, waiting) = store.make(&lock, &link(IMPORTING), false);
        assert_eq!(waiting, vec![(IMPORT.to_owned(), Some("http://h/a.css".to_owned()))]);
        assert!(!Arc::ptr_eq(&sheet_of(&store, b).0, &sheet_of(&store, a).0));
        assert_eq!(imported_rules(&store, &lock, b), None);
        assert!(!store.get(b).unwrap().fixed());
        let (_, kept) = store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {} i {}"), false, true);
        assert_eq!(kept.len(), 1);
        assert!(Arc::ptr_eq(&kept[0].1 .0, &sheet_of(&store, a).0));
        assert_eq!(kept[0].2, store.get(b).unwrap().version);
        assert!(Arc::ptr_eq(&sheet_of(&store, b).0, &sheet_of(&store, a).0));
        assert!(store.get(b).unwrap().fixed());

        let (c, _) = store.make(&lock, &link(IMPORTING), false);
        let (_, kept) = store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {}"), false, true);
        assert!(kept.len() == 1 && Arc::ptr_eq(&kept[0].0 .0, &kept[0].1 .0) && Arc::ptr_eq(&kept[0].1 .0, &sheet_of(&store, c).0));
        assert!(!Arc::ptr_eq(&sheet_of(&store, c).0, &sheet_of(&store, a).0));
        assert_eq!(imported_rules(&store, &lock, c), Some(1));
        assert_eq!(imported_rules(&store, &lock, a), Some(2));
    }

    // CSSOM reaching a sheet whose imports are under way takes a copy, which they land in — and which is never kept.
    #[test]
    fn imports_under_way_land_in_the_copy_cssom_took() {
        let lock = SharedRwLock::new();
        let mut store = SheetStore::default();
        let (a, _) = store.make(&lock, &link(IMPORTING), false);
        store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {}"), false, true);
        let (b, _) = store.make(&lock, &link(IMPORTING), false);
        let (was, copy, _) = store.own(b).unwrap();
        assert!(!Arc::ptr_eq(&was.0, &copy.0));
        let (_, kept) = store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {}"), false, true);
        assert!(kept.is_empty());
        assert!(Arc::ptr_eq(&sheet_of(&store, b).0, &copy.0));
        assert_eq!(imported_rules(&store, &lock, b), Some(1));
        assert!(!store.get(b).unwrap().fixed());
        // (…and the parse kept before is as it was)
        assert_eq!(imported_rules(&store, &lock, a), Some(1));
    }

    // An import of a sheet sharing a kept parse that answers otherwise and asks for an import of its own: the sheet is
    // never fixed — that import lands in its rules in place — and lands in the copy CSSOM takes before it does.
    #[test]
    fn an_import_asking_for_imports_of_its_own_lands_in_the_copy_and_is_never_fixed() {
        let lock = SharedRwLock::new();
        let mut store = SheetStore::default();
        store.make(&lock, &link(IMPORTING), false);
        store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("b {}"), false, true);
        let (b, _) = store.make(&lock, &link(IMPORTING), false);
        let (waiting, kept) = store.import(&lock, IMPORT, Some("http://h/a.css"), IMPORT, Some("@import 'deep.css'; b {}"), false, true);
        assert_eq!(waiting, vec![("http://h/deep.css".to_owned(), Some(IMPORT.to_owned()))]);
        assert!(kept.is_empty());
        assert!(!store.get(b).unwrap().fixed());
        let (_, copy, _) = store.own(b).unwrap();
        store.import(&lock, "http://h/deep.css", Some(IMPORT), "http://h/deep.css", Some("d {} e {}"), false, true);
        let guard = lock.read();
        let rules = copy.0.contents.read_with(&guard).rules(&guard);
        let CssRule::Import(i) = &rules[0] else { panic!("no import first") };
        let imported = i.read_with(&guard).stylesheet.as_sheet().unwrap().clone();
        let rules = imported.contents.read_with(&guard).rules(&guard);
        let CssRule::Import(deep) = &rules[0] else { panic!("no nested import first") };
        let deep = deep.read_with(&guard).stylesheet.as_sheet().map(|s| s.contents.read_with(&guard).rules(&guard).len());
        assert_eq!(deep, Some(2));
    }

    // A `<style>` whose text reads no URL shares its parse across documents of other URLs; CSSOM's copy has its own.
    #[test]
    fn a_style_reading_no_url_shares_its_parse_across_documents() {
        assert!(reads_no_url(":root { --a: 1, 2, 3 } p { color: red }"));
        assert!(!reads_no_url("p { background: URL(x.png) }"));
        assert!(!reads_no_url("p { background: image-set('x.png' 1x) }"));
        assert!(!reads_no_url("p { color: var(--a) }"));
        assert!(!reads_no_url("p { b\\61 ckground: u\\72l(x) }"));
        let lock = SharedRwLock::new();
        let mut store = SheetStore::default();
        let (a, _) = store.make(&lock, &style("p { color: red }", "http://h/one"), false);
        let (b, _) = store.make(&lock, &style("p { color: red }", "http://h/two"), false);
        assert!(Arc::ptr_eq(&sheet_of(&store, a).0, &sheet_of(&store, b).0));
        let (_, copy, _) = store.own(b).unwrap();
        assert_eq!(copy.0.contents.read_with(&lock.read()).url_data.as_str(), "http://h/two");
        let (c, _) = store.make(&lock, &style("p { color: var(--a) }", "http://h/one"), false);
        let (d, _) = store.make(&lock, &style("p { color: var(--a) }", "http://h/two"), false);
        assert!(!Arc::ptr_eq(&sheet_of(&store, c).0, &sheet_of(&store, d).0));
    }
}
