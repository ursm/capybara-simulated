// HTML "navigate" — one algorithm for the navigation of every navigable that makes a request: the page's (its
// top-level traversable), a window's `window.open` made in an isolate (a top-level traversable of its own), a frame's
// (its document's own, a link's or a form's targeting it, a reload, a traversal), and a frame container's own attribute
// navigation (the build of its `src`, which the bindings make: `Kind::Container`). The engine's steps, one at a time —
// as session_history.rs `Applying` runs a traversal — each a command the host carries out and answers (`Navigation#next`,
// browser.rb `run_navigation`): the host keeps its I/O alone — the Rack app's hop, a service worker's round-trip, the
// documents it makes — and the realms it asks.
//
// The steps, as HTML "navigate" orders them:
// 1. none at all of a document's navigation of a top-level traversable to a `data:` URL that is no download, before it
//    begins (navigation_fetch.rs `start`, `refuses_data`);
// 2. its navigable's ongoing navigation begun — or, one its plan began, that one's number (navigation_plan.rs
//    `Location::ongoing`) — a reload's a fresh one, standing in for HTML's "traversal": what reads it only asks whether
//    the number it holds is still the ongoing one, which a fresh number answers no for every one begun before;
// 3. the page's tasks due run first (`flush`: browser.rb `flush_outgoing_page_init`), its document asked whether it may
//    be unloaded ("check if unloading is canceled", `prompt` — none of a traversal's, asked as its step applied, nor of
//    a script's, asked as it began: location_navigation.rs `may_unload`), a frame's
//    going no further where a navigation begun meanwhile ended it ("navigable's ongoing navigation is no longer
//    navigationId");
// 4. a request into the scope of a service worker still activating waiting for it (Service Workers Handle Fetch: "If
//    activeWorker's state is 'activating', wait for activeWorker's state to become 'activated'") — the host's event loop
//    stepped meanwhile (`wait_sw`) — or, where it can't finish so, the navigation parked (`defer`) and taken again once
//    the worker activates, only where it is still its navigable's ongoing one;
// 5. a frame's entry begun (session_history.rs `begin_frame_entry`), made only as its document is;
// 6. its request (`request`): HTML's source snapshot params and its document state;
// 7. what its URL makes of it before any request (navigation_commit.rs `Step`): about:blank's document, a `blob:` URL's
//    blob, a `data:` URL's response — or its hops, each to a service worker that controls it (`sw_fetch`) or the network
//    (`network`), its redirects followed (navigation_fetch.rs), its reserved client one per chain (`event.resultingClientId`,
//    made anew where a hop crosses origins);
// 8. none of it where a navigation begun as its response was awaited ended it ("this will abort other ongoing
//    navigations": `superseded`);
// 9. the page going on to another document, its frames' navigations planned by then requested ahead of it (`leave_frames`:
//    browser.rb `request_frames_left`);
// 10. the step the host takes (`commit`): the document it makes, a download, none.

use crate::http_cache::Posted;
use std::cell::RefCell;
use std::sync::Arc;

use magnus::{function, method, prelude::*, Error, IntoValue, RArray, RHash, RModule, RString, Ruby, TryConvert, Value};

use crate::csp::RequestCheck;
use crate::navigation_commit::{Commit, Handling, Step};
use crate::navigation_fetch::{blob_load, hands_off, made_for_ruby, start, step_for_ruby, FetchRequest, Hop, NavigationFetch, Outcome};
use crate::mixed_content::{Upgrading, Verdict};
use crate::referrer::http_origin;
use crate::navigation_timing::NavigationType;
use crate::response_headers::ResponseFields;
use crate::session_history::{Data, Initiator, SessionHistory};

// The navigable a navigation is of.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    Page,
    Window,
    Frame,
    Container,
}

impl Kind {
    fn top_level(self) -> bool {
        matches!(self, Kind::Page | Kind::Window)
    }
    // …its service worker client's frame type (Service Workers `Client.frameType`).
    fn frame_type(self) -> &'static str {
        match self {
            Kind::Page => "top-level",
            Kind::Window => "auxiliary",
            Kind::Frame | Kind::Container => "nested",
        }
    }
}

// Where a navigation stands (`Machine::advance`).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Start,
    Flushed,
    Prompted,
    Waited,
    Entry,
    Begun,
    Local,
    Blob,
    BlobPolicy,
    Hop,
    Answered,
    Facts,
    Read,
    Sniffed,
    Discarded,
    Ended,
    Responded,
    Done,
}

// One hop's response as the host answered it, awaiting what the engine makes of it.
#[derive(Default)]
struct Response {
    status: u32,
    fields: Option<ResponseFields>,
    from_worker: bool,
    // …and, a POST's from the network, as its entry keeps it (`NavigationFetch::keep_posted`), where it may.
    posted: Option<Posted>,
}

#[derive(Default)]
struct Machine {
    kind: Kind,
    url: String,
    post: Option<(Vec<u8>, Option<String>)>,
    handling: Option<Handling>,
    replayed: Option<u64>,
    by_user: bool,
    history: Option<SessionHistory>,
    nav: u32,
    number: Option<u64>,
    begun: Option<u64>,
    initiator: Option<Initiator>,
    referrer: Option<(String, String)>,
    // The initiator origin the session history entry a container's build takes up, or reloads, keeps: the host's.
    kept_origin: Option<String>,
    // The policy container of the document that initiated it as it began, `(referrer policy, CSP list)` (HTML's source
    // snapshot params' source policy container): the host's, of the initiator's realm (`source_policy`).
    source_policy: Option<(String, Option<String>)>,
    activated: bool,
    reload: bool,
    // (…a service worker's: the partition its registrations are in, whether the navigable may be controlled at an HTTPS
    // URL, and the top-level site a frame's registration is matched in — none a top-level navigable's, each URL's own)
    sw: Option<(u64, bool, Option<String>)>,
    defers: bool,
    client_space: String,
    client: Option<Initiator>,
    client_id: Option<String>,
    replaces: Option<(String, String)>,
    leaving_origin: Option<String>,
    opened: bool,
    ancestors: Option<Vec<Option<String>>>,
    // (…a frame's: the check of the requests its container's document makes, which its navigations are asked of whoever
    // begins them — `embedder_blocks`)
    embedder: Option<Arc<RequestCheck>>,
    // (…and of the document whose form's submission it is, whose form-action its redirects are asked of)
    form: Option<Arc<RequestCheck>>,
    dest: String,
    stand_in: bool,
    jar: u64,
    blob: Option<(String, Vec<u8>)>,
    flushes: bool,
    // (…whether its document was asked if it may be unloaded as its script began it: location_navigation.rs `may_unload`)
    prompted: bool,
    // (…a frame's navigation a form's submission superseded after its fetch began: its request made, nothing made of
    // its response — frame_navigation.rs `superseded`)
    discards: bool,
    phase: Phase,
    fetch: Option<NavigationFetch>,
    entry: Option<u64>,
    policy: Option<String>,
    // (…the hops: the request's body as it stands, its content type, the reserved client, the mark a top-level
    // navigation's supersession is judged by, the response in hand, and what the last made of it)
    body: Vec<u8>,
    content_type: Option<String>,
    rid: Option<String>,
    mark: Option<(Option<u64>, Option<bool>)>,
    hop_waits: bool,
    pending: Option<Hop>,
    response: Response,
    outcome: Option<Outcome>,
    document_type: Option<String>,
    deferred: bool,
    parked: bool,
    superseded: bool,
}

// A command for the host, `[name, *payload]` — made at once, so no value of its payload is out of the garbage collector's
// sight (a Rust heap `Vec` of them would be) while the next one is made.
struct Cmd(RArray);

fn cmd(ruby: &Ruby, name: &str, payload: &[Value]) -> Cmd {
    Cmd(crate::navigation_fetch::command(ruby, name, payload))
}

// What the host answered of the last command.
enum Answer {
    Nothing,
    Bool(bool),
    Value(Value),
}

impl Answer {
    fn truthy(&self) -> bool {
        match self {
            Answer::Nothing => false,
            Answer::Bool(b) => *b,
            Answer::Value(v) => v.to_bool(),
        }
    }
    fn value(&self) -> Option<Value> {
        match self {
            Answer::Value(v) => Some(*v),
            _ => None,
        }
    }
}

impl Machine {
    // A navigation the host describes — by name: `kind` ('page', 'window', 'frame', 'container'), `url`, `body` and
    // `content_type` (a POST's) — a replay's its entry's where none is given — `handling` ('push', 'replace', 'reload',
    // 'traverse'; none a container's), `traversal` (a top-level traversal's [step, entry]), `replayed` (a reload's or a
    // traversal's entry, which it makes the document of again), `by_user` (the user's: the driver's own, which no
    // document initiates), `traversable` and `navigable` (the session history it is of and its navigable — 0 a
    // top-level one), `begun` (its ongoing navigation's number, where a plan began it), `initiator` (the initiating
    // document as it is now: browser.rb `navigation_source` — none where it is gone, or none began it — its `referrer`
    // and `policy_container` what its source snapshot params take where the navigation names none), `referrer`
    // ([referrer source, policy] a plan's source snapshot params took as it began: else the initiator's), `kept_origin`
    // (a container's whose build makes a session history entry's document again: the initiator origin that one keeps),
    // `source_policy` (likewise, else the initiator's policy container), `activated` (its source snapshot's transient
    // activation), `reload` (a container's reload), `sw` (none where no registration could answer it, else [partition,
    // whether its navigable may be controlled at an HTTPS URL, the top-level site a frame's registration is matched
    // in]), `defers` (whether it may be parked where a worker it waits on can't finish activating — a container's build
    // none: the bindings park it), `client_space` (the window's prefix of reserved client ids), `client` (the
    // navigable's own document, as `initiator`: a replay's of no initiator's client), `replaces` ([client id, origin]
    // of the document it replaces), `leaving_origin` / `opened` (a top-level one's: navigation_commit.rs
    // `Commit::new`), `ancestors` / `dest` / `embedder` (a frame's: the documents above it, its container's destination and
    // the number of its container's document's CSP check), `jar` (the cookie jar), `loopback` (whether its
    // session's default host stands for the loopback one: url_ops.rs `secure_top_level`), `blob` ([type, bytes] of a `blob:`
    // URL's blob as its navigation began) and `flushes` (whether the page's tasks run first), `prompted` (whether its
    // document was asked if it may be unloaded as it began) and `superseded` (a
    // frame's a form superseded after its fetch began: its request made, its response discarded).
    fn new(ruby: &Ruby, params: RHash) -> Result<Self, Error> {
        let get = |key: &str| params.aref::<_, Value>(ruby.to_symbol(key));
        let text = |key: &str| -> Result<Option<String>, Error> { Option::<String>::try_convert(get(key)?) };
        let kind = match text("kind")?.as_deref() {
            Some("page") => Kind::Page,
            Some("window") => Kind::Window,
            Some("frame") => Kind::Frame,
            Some("container") => Kind::Container,
            other => return Err(Error::new(ruby.exception_arg_error(), format!("no navigable kind {other:?}"))),
        };
        // (…a frame's traversal planned at no step of its own: its traversable's step applies it — `Commit::of_frame`)
        let replayed = Option::<u64>::try_convert(get("replayed")?)?;
        let traversal = Option::<(i64, u64)>::try_convert(get("traversal")?)?.or_else(|| (kind == Kind::Frame).then(|| (0, replayed.unwrap_or(0))));
        let handling = match text("handling")? {
            Some(name) => Some(Handling::named(&name, traversal).ok_or_else(|| Error::new(ruby.exception_arg_error(), format!("no history handling {name}")))?),
            None => None,
        };
        // (…the entry a replay makes the document of again, a reload's the active one where none is named: at its URL and,
        // a POST's, that POST again — whatever of them the host names its own)
        let history = Option::<u64>::try_convert(get("traversable")?)?.and_then(SessionHistory::of);
        let nav = Option::<u32>::try_convert(get("navigable")?)?.unwrap_or(0);
        let replayed = replayed.or_else(|| match handling? {
            Handling::Traverse(_, id) => Some(id),
            Handling::Reload => history.as_ref()?.active(nav),
            _ => None,
        });
        let (entry_url, entry_post) = match replayed.zip(history.as_ref()).and_then(|(id, history)| history.replayed(id)) {
            Some((url, data)) => (Some(url), data.post().map(|(body, content_type)| (body.to_vec(), content_type.clone()))),
            None => (None, None),
        };
        let content_type = text("content_type")?;
        let body = Option::<RString>::try_convert(get("body")?)?.map(crate::fetch_rules::ruby_bytes);
        let post = body.map(|body| (body, content_type)).or(entry_post);
        let document = |key: &str| Initiator::from_ruby(ruby, Option::<RHash>::try_convert(get(key)?)?);
        let initiator = document("initiator")?;
        // (…what its source snapshot params take of the initiating document where the host names none — the Referer it
        // sends and its policy container, as the document's one read gave them: browser.rb `navigation_source`)
        let source = Option::<RHash>::try_convert(get("initiator")?)?;
        let snapshot = |key: &str| source.map_or_else(|| Ok(ruby.qnil().as_value()), |h| h.aref::<_, Value>(ruby.to_symbol(key)));
        let given_or_snapshot = |key: &str, of: &str| -> Result<Value, Error> {
            let given = get(key)?;
            if given.is_nil() { snapshot(of) } else { Ok(given) }
        };
        let referrer = given_or_snapshot("referrer", "referrer")?;
        let source_policy = given_or_snapshot("source_policy", "policy_container")?;
        let client = document("client")?;
        let ancestors: Option<RArray> = Option::try_convert(get("ancestors")?)?;
        let ancestors = ancestors.map(|a| a.into_iter().map(Option::<String>::try_convert).collect::<Result<Vec<_>, _>>()).transpose()?;
        let blob = Option::<(Option<String>, RString)>::try_convert(get("blob")?)?.map(|(t, b)| (t.unwrap_or_default(), crate::fetch_rules::ruby_bytes(b)));
        let form = initiator.as_ref().and_then(|i| i.form_check.clone());
        Ok(Machine {
            kind,
            url: text("url")?.or(entry_url).unwrap_or_default(),
            content_type: post.as_ref().and_then(|(_, content_type)| content_type.clone()),
            post,
            handling,
            replayed,
            by_user: get("by_user")?.to_bool(),
            history,
            nav,
            number: None,
            begun: Option::<u64>::try_convert(get("begun")?)?.filter(|n| *n != 0),
            initiator,
            referrer: Option::<(Option<String>, Option<String>)>::try_convert(referrer)?.map(|(s, p)| (s.unwrap_or_default(), p.unwrap_or_default())),
            kept_origin: text("kept_origin")?,
            source_policy: Option::<(Option<String>, Option<String>)>::try_convert(source_policy)?.map(|(p, csp)| (p.unwrap_or_default(), csp)),
            activated: get("activated")?.to_bool(),
            reload: get("reload")?.to_bool(),
            sw: Option::<(u64, bool, Option<String>)>::try_convert(get("sw")?)?,
            defers: get("defers")?.to_bool(),
            client_space: text("client_space")?.unwrap_or_default(),
            client,
            client_id: None,
            replaces: Option::<(Option<String>, Option<String>)>::try_convert(get("replaces")?)?.map(|(c, o)| (c.unwrap_or_default(), o.unwrap_or_default())),
            leaving_origin: text("leaving_origin")?,
            opened: get("opened")?.to_bool(),
            ancestors,
            embedder: Option::<u64>::try_convert(get("embedder")?)?.and_then(crate::csp::request_check),
            form,
            dest: text("dest")?.unwrap_or_else(|| if kind.top_level() { "document".to_owned() } else { "iframe".to_owned() }),
            stand_in: get("loopback")?.to_bool(),
            jar: Option::<u64>::try_convert(get("jar")?)?.unwrap_or(0),
            blob,
            flushes: get("flushes")?.to_bool(),
            prompted: get("prompted")?.to_bool(),
            discards: get("superseded")?.to_bool(),
            phase: Phase::Start,
            fetch: None,
            entry: None,
            policy: None,
            body: Vec::new(),
            rid: None,
            mark: None,
            hop_waits: false,
            pending: None,
            response: Response::default(),
            outcome: None,
            document_type: None,
            deferred: false,
            parked: false,
            superseded: false,
        })
    }

    fn replays(&self) -> bool {
        matches!(self.handling, Some(Handling::Reload | Handling::Traverse(..)))
    }
    fn traverses(&self) -> bool {
        matches!(self.handling, Some(Handling::Traverse(..)))
    }
    fn method(&self) -> &'static str {
        if self.post.is_some() { "POST" } else { "GET" }
    }
    // Whether its navigable's ongoing navigation still is it (`number`): one of no history always.
    fn ongoing(&self) -> bool {
        match (&self.history, self.number) {
            (Some(history), Some(number)) => history.navigation_ongoing(self.nav, number),
            _ => true,
        }
    }
    // The still-activating worker a request to `url` waits for, matched in `site` (sw_registry.rs `match_worker`,
    // "activating") — none for none.
    fn activating(&self, url: &str, site: &str) -> bool {
        let Some((partition, ..)) = &self.sw else { return false };
        if !url.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) && !url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
            return false;
        }
        crate::sw_registry::match_worker_for_ruby(*partition, site.to_owned(), url.to_owned(), "activating".to_owned()).is_some()
    }
    // …the top-level site a request to `url` is matched in: a frame's container's top-level traversable's, else its own.
    fn sw_site(&self, url: &str) -> String {
        match &self.sw {
            Some((_, _, Some(site))) => site.clone(),
            _ => crate::realm_location::site(url).unwrap_or_default(),
        }
    }

    // Its request (HTML "navigate" step 6 — the source snapshot params of the document that began it — and "create
    // navigation params by fetching" — a replay's of its entry's document state):
    // - its referrer and policy: a reload's or a traversal's those its entry's request was sent with ("referrer entry's
    //   document state's request referrer, referrer policy entry's document state's request referrer policy"), else those
    //   its source snapshot took — a link's policy over its document's; none of the user's;
    // - the initiator origin its entry keeps, a script's replay's or a container's build's of an entry, which Sec-Fetch-Site compares in its initiator's place
    //   ("set request's top-level navigation initiator origin to entry's document state's initiator origin", WPT
    //   history-traversal/document-state): a page another site's link led to is `cross-site` again as it reloads itself, or
    //   as a script goes back to it. Firefox 162 alike; Chrome 159 sends the reloading document's, `same-origin`
    //   (measured 2026-12-24). Where it keeps none — the user's visit made it — the initiator's own, as Chrome's (Firefox's
    //   `none`);
    // - its initiator, whose site Sec-Fetch-Site compares else and whose origin its request is of: the initiating document as
    //   it is now (an about:blank one's its creator's), else — that one gone — the URL it referred by; none of a replay no
    //   document began (the user's, "as if navigable navigated itself": its client the navigable's own document,
    //   `client`, whose origin its redirect-taint is walked with and whose cross-site ancestor makes its cookies
    //   cross-site);
    // - its origin, where it is not its initiator's: the user's replay's — of no client: HTML "If request's client is null"
    //   — the one its entry was first sent with (HTML's document state's initiator origin), `null` an opaque one's; a
    //   script's re-post's its client's, the document that asked for it (`reload_request_spec`);
    // - a top-level replay's of no initiator — the user's — cookies judged by the initiator origin its entry keeps; a
    //   script's by its document's site, as any navigation it begins. HTML "create navigation params by fetching" sets
    //   "request's top-level navigation initiator origin to entry's document state's initiator origin" for both, but
    //   what that origin decides is Fetch's "determine the same-site mode" step 2, which is not applied as written to a
    //   top-level GET (navigation_fetch.rs `Nav::cookies`), and RFC 6265bis §5.2 with WPT cookies/samesite
    //   window-open-reload and form-get-blank-reload ("this is a site-initiated reload, as opposed to a reload
    //   triggered by a user interface element": strictly same-site) judge a script's by the reloading document — Chrome
    //   157 alike; Firefox 159 judges it, and a script's history.back(), by the entry (measured 2026-11-19);
    // - a reload through a user interface element's cross-site where the request it reloads was (RFC 6265bis §5.2) — a
    //   traversal's never: it is no reload.
    // …with what the entry it makes keeps of it: that referrer and policy, its origin (a replay's its entry's), a POST's
    // body.
    fn request(&mut self) -> FetchRequest {
        let replay = self.replays();
        let entry = self.replayed.zip(self.history.as_ref()).filter(|_| replay).and_then(|(id, history)| history.replayed(id)).map(|e| e.1);
        // (…a nested navigable's entry its container's load made, of no request recorded, by its document's referrer:
        // `Data::referred`)
        let referred = entry.as_deref().and_then(|e| e.referred(!self.kind.top_level()));
        let (source, policy) = match referred.or_else(|| self.referrer.clone()) {
            Some((source, policy)) => (Some(source), policy),
            None => (None, String::new()),
        };
        let initiator = match &self.initiator {
            Some(i) => Some(i.url.clone()),
            None if !replay && !self.by_user => source.clone(),
            None => None,
        };
        let opaque = self.initiator.as_ref().is_some_and(|i| i.opaque);
        let traversed = replay && initiator.is_none();
        // (…its client the initiating document — a traversal's of none, the navigable's own document: "as if navigable
        // navigated itself" — whose cross-site ancestor makes its cookies cross-site, Fetch's step 4)
        let client = if traversed { self.client.as_ref() } else { self.initiator.as_ref() };
        self.client_id = client.and_then(|c| c.client_id.clone());
        let cross_site_ancestor = client.is_some_and(|c| c.cross_site_ancestor);
        let client_origin = client.filter(|_| traversed).map(|c| if c.opaque { "null".to_owned() } else { http_origin(&c.url).unwrap_or_else(|| "null".to_owned()) });
        let entry_origin = entry.as_deref().and_then(|e| e.text("origin")).map(str::to_owned);
        let origin = if traversed { entry_origin.clone() } else { None };
        // (…the entry's own a replay's, whose document state it makes the document of again)
        let initiator_origin = || initiator.as_deref().map(|u| if opaque { "null".to_owned() } else { http_origin(u).unwrap_or_else(|| "null".to_owned()) });
        let kept_origin = if replay { entry_origin.clone().or_else(initiator_origin) } else { initiator_origin() };
        let post = self.post.as_ref().map(|(b, ct)| (std::sync::Arc::<[u8]>::from(b.as_slice()), ct.clone()));
        let data = Data::sent(source.clone(), Some(policy.clone()).filter(|p| !p.is_empty() || source.is_some()), kept_origin, post);
        let commit = match (self.kind, &self.history, self.handling) {
            (Kind::Page | Kind::Window, Some(history), Some(handling)) => {
                SessionHistory::of(history.id()).map(|history| Commit::new(history, handling, Some(data), self.leaving_origin.clone(), self.opened))
            }
            (Kind::Frame, Some(history), Some(_)) => SessionHistory::of(history.id()).map(|history| Commit::of_frame(history, self.nav, self.entry, Some(data), self.traverses())),
            _ => None,
        };
        let top_level = self.kind.top_level();
        FetchRequest {
            method: self.method().to_owned(),
            url: self.url.clone(),
            body_empty: self.post.as_ref().is_none_or(|p| p.0.is_empty()),
            referrer: source,
            referrer_policy: policy,
            initiator,
            kept_initiator: if traversed { None } else { entry_origin.clone().filter(|_| replay).or_else(|| self.kept_origin.clone()) },
            origin,
            origin_null: opaque,
            initiator_cross_site_ancestor: cross_site_ancestor,
            ancestors: self.ancestors.clone(),
            dest: self.dest.clone(),
            user_activated: self.activated,
            jar: self.jar,
            sw: self.sw.as_ref().map(|(_, may, site)| (*may, site.clone())),
            reloaded_cross_site: (matches!(self.handling, Some(Handling::Reload)) && self.by_user).then(|| entry.as_deref().and_then(Data::cross_site)).flatten(),
            client_origin,
            traversed_initiator: if top_level && traversed { entry_origin } else { None },
            traversable: if top_level { self.history.as_ref().map(SessionHistory::id) } else { None },
            commit,
        }
    }

    // The reserved client id of a navigation's chain made anew (Service Workers: one per chain, origin-bound).
    fn mint(&self) -> String {
        crate::worker_host::reserved_client_id(&self.client_space)
    }
    // Its next step for the host, which answered the last with `answer` at `now` (the app's clock, a cookie's expiry is
    // judged by) — none once it is done.
    fn advance(&mut self, ruby: &Ruby, answer: Answer, now: f64) -> Result<Option<Cmd>, Error> {
        // (…the hops ended in an outcome: its reserved client let go, then on to what it comes to)
        macro_rules! end_hops {
            ($outcome:expr) => {
                match self.end_hops(ruby, $outcome) {
                    Some(cmd) => return Ok(Some(cmd)),
                    None => continue,
                }
            };
        }
        let mut answer = answer;
        loop {
            let given = std::mem::replace(&mut answer, Answer::Nothing);
            match self.phase {
                Phase::Start => {
                    let replay = self.replays();
                    let begins = || start(&self.url, self.method(), true) != "refused";
                    if self.kind.top_level() && !replay && !self.by_user && !begins() {
                        self.phase = Phase::Done;
                        return Ok(None);
                    }
                    self.number = match (&self.history, self.kind) {
                        (Some(history), Kind::Page | Kind::Window | Kind::Frame) => Some(self.begun.unwrap_or_else(|| history.begin_navigation(self.nav))),
                        _ => None,
                    };
                    self.phase = Phase::Flushed;
                    if self.kind == Kind::Page && self.flushes && !replay {
                        return Ok(Some(cmd(ruby, "flush", &[])));
                    }
                }
                Phase::Flushed => {
                    // (…none where a task of the page's its host ran first — due before its response could be there — ended
                    // it, a reload planned, which no number records yet, too: the user's goes on all the same)
                    if let (Answer::Bool(reloads), false, Some(history), Some(number)) = (&given, self.by_user, &self.history, self.number) {
                        if *reloads || !history.is_page_navigation_ongoing(number) {
                            self.phase = Phase::Done;
                            return Ok(None);
                        }
                    }
                    self.phase = Phase::Prompted;
                    let opens = self.kind == Kind::Window && self.history.as_ref().is_some_and(|h| h.opens(self.number));
                    if self.kind != Kind::Container && !self.prompted && !self.traverses() && !opens {
                        return Ok(Some(cmd(ruby, "prompt", &[self.url.clone().into_value_with(ruby)])));
                    }
                    answer = Answer::Bool(true);
                }
                // (…none where the user declined to unload its document, or a handler removed its frame; a frame's none
                // where a navigation its handlers began ended it)
                Phase::Prompted => {
                    if !given.truthy() || (self.kind == Kind::Frame && !self.ongoing()) {
                        self.phase = Phase::Done;
                        return Ok(None);
                    }
                    // (…nor one handed to external software, a `mailto:` URL's: HTML "navigate" checks if unloading is
                    // canceled before it attempts to create a non-fetch scheme document. Firefox 162 fires `beforeunload`)
                    // (…a container's asked by its bindings, whose response says that it made none — a frame's own ends before
                    // it is one of these: browser.rb `navigate_frame_realm`)
                    if self.kind != Kind::Frame && !self.replays() && !self.by_user && hands_off(&self.url) {
                        if self.kind == Kind::Container {
                            return Ok(Some(self.commit(ruby, Step::None)));
                        }
                        self.phase = Phase::Done;
                        return Ok(None);
                    }
                    self.phase = Phase::Waited;
                }
                Phase::Waited => {
                    // (…none while it is parked; taken again — `resume` — only where it is still its navigable's ongoing
                    // navigation: one begun since, a traversal or a reload applied, replaced it)
                    if self.deferred {
                        return Ok(None);
                    }
                    if std::mem::take(&mut self.parked) && !self.ongoing() {
                        self.phase = Phase::Done;
                        return Ok(None);
                    }
                    let url = self.url.clone();
                    let fetches = start(&url, self.method(), false) == "fetch";
                    let site = self.sw_site(&url);
                    if fetches && self.activating(&url, &site) {
                        // (…a container's build, in a script, can't wait: parked by the bindings, made again once the worker
                        // activates — `deferred`)
                        if self.kind == Kind::Container && self.defers {
                            self.phase = Phase::Done;
                            return Ok(Some(cmd(ruby, "deferred", &[])));
                        }
                        match given {
                            Answer::Nothing => return Ok(Some(cmd(ruby, "wait_sw", &[url.into_value_with(ruby), site.into_value_with(ruby)]))),
                            Answer::Bool(false) if self.defers => {
                                self.deferred = true;
                                self.parked = true;
                                return Ok(Some(cmd(ruby, "defer", &[])));
                            }
                            _ => {}
                        }
                    }
                    // (…a frame's none where a navigation begun in the wait ended it: a top-level one's number moves with
                    // what plans a navigation, which the wait's tasks may do without beginning one — a click superseding
                    // what was planned — and goes on)
                    if self.kind == Kind::Frame && !self.ongoing() {
                        self.phase = Phase::Done;
                        return Ok(None);
                    }
                    self.phase = Phase::Entry;
                    if let (Kind::Frame, Some(Handling::Push | Handling::Replace), false) = (self.kind, self.handling, self.discards) {
                        let replace = matches!(self.handling, Some(Handling::Replace));
                        return Ok(Some(cmd(ruby, "begin_entry", &[self.url.clone().into_value_with(ruby), replace.into_value_with(ruby)])));
                    }
                }
                Phase::Entry => {
                    if let (Kind::Frame, Some(Handling::Push | Handling::Replace)) = (self.kind, self.handling) {
                        self.entry = Option::<u64>::try_convert(given.value().unwrap_or_else(|| ruby.qnil().as_value()))?;
                    }
                    let request = self.request();
                    self.fetch = Some(NavigationFetch::of(request));
                    self.phase = Phase::Begun;
                    return Ok(Some(cmd(ruby, "begin", &[])));
                }
                Phase::Begun => {
                    self.phase = Phase::Local;
                    let fetch = self.fetch.as_ref().expect("made");
                    if fetch.start() == "about_blank" && fetch.asks_policy() && self.kind != Kind::Container {
                        return Ok(Some(cmd(ruby, "policy", &[])));
                    }
                }
                Phase::Local => {
                    if let Answer::Value(v) = given {
                        self.policy = Option::<String>::try_convert(v)?;
                    }
                    if self.kind == Kind::Container {
                        if let Some(cmd) = self.begin_hops(ruby) {
                            return Ok(Some(cmd));
                        }
                        continue;
                    }
                    let fetch = self.fetch.as_ref().expect("made");
                    match fetch.begin_commit(self.policy.take()) {
                        Step::Fetch => {
                            // (…of a scheme a window loads no document of here, none)
                            if self.kind == Kind::Window && !self.url.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("http")) {
                                self.phase = Phase::Done;
                                return Ok(Some(cmd(ruby, "unmodeled", &[])));
                            }
                            if let Some(cmd) = self.begin_hops(ruby) {
                                return Ok(Some(cmd));
                            }
                        }
                        Step::Blob => {
                            self.phase = Phase::Blob;
                            if self.blob.is_none() {
                                self.blob = self.replayed.zip(self.history.as_ref()).and_then(|(id, h)| h.replayed(id)).and_then(|e| e.1.blob().map(|(b, t)| (t.clone(), b.to_vec())));
                            }
                            if self.blob.is_none() {
                                return Ok(Some(cmd(ruby, "blob", &[self.url.clone().into_value_with(ruby)])));
                            }
                        }
                        step => return Ok(Some(self.commit(ruby, step))),
                    }
                }
                Phase::Blob => {
                    if let Some(v) = given.value() {
                        self.blob = Option::<(Option<String>, RString)>::try_convert(v)?.map(|(t, b)| (t.unwrap_or_default(), crate::fetch_rules::ruby_bytes(b)));
                    }
                    self.phase = Phase::BlobPolicy;
                    let fetch = self.fetch.as_ref().expect("made");
                    if let Some((given_type, bytes)) = &self.blob {
                        if !matches!(blob_load(given_type, bytes), crate::mime::Load::Download) && fetch.asks_policy() {
                            return Ok(Some(cmd(ruby, "policy", &[])));
                        }
                    }
                }
                Phase::BlobPolicy => {
                    if let Answer::Value(v) = given {
                        self.policy = Option::<String>::try_convert(v)?;
                    }
                    let fetch = self.fetch.as_ref().expect("made");
                    let blob = self.blob.take();
                    let step = fetch.blob_commit(blob.as_ref().map(|b| b.0.clone()), blob.as_ref().map(|b| b.1.as_slice()), self.policy.take());
                    self.blob = blob;
                    return Ok(Some(self.commit(ruby, step)));
                }
                Phase::Hop => {
                    if self.mark.is_some_and(|m| m.1.is_none()) {
                        self.mark = self.mark.map(|(n, _)| (n, Some(given.truthy())));
                    } else if self.hop_waits {
                        // (…a top-level hop into the scope of a worker still activating waiting what it can, each hop's: no
                        // deferral makes a chain's hop again)
                        self.hop_waits = false;
                        let target = self.fetch.as_ref().expect("made").target();
                        let site = self.sw_site(&target);
                        if self.kind.top_level() && self.activating(&target, &site) {
                            return Ok(Some(cmd(ruby, "wait_sw", &[target.into_value_with(ruby), site.into_value_with(ruby)])));
                        }
                    }
                    if self.form_blocks() || self.embedder_blocks() {
                        end_hops!(Outcome::Fail);
                    }
                    match self.mixed_content() {
                        Verdict::Allowed => {}
                        Verdict::Upgraded(url) => self.fetch.as_ref().expect("made").upgrade(url),
                        Verdict::Blocked if self.plugin() => end_hops!(Outcome::Fail),
                        Verdict::Blocked => end_hops!(Outcome::HandOff),
                    }
                    return self.hop(ruby, now);
                }
                Phase::Answered => {
                    // (…a worker's: nil its leg falling through to the network, false a network error, else its response;
                    // the network's: nil a network error of no response)
                    let value = given.value().filter(|v| !v.is_nil());
                    if self.pending.is_some() {
                        match (&given, value) {
                            (Answer::Bool(false), _) => end_hops!(Outcome::Fail),
                            (_, None) => return self.network(ruby),
                            _ => {}
                        }
                    }
                    self.pending = None;
                    let Some(v) = value.and_then(RArray::from_value) else { end_hops!(Outcome::Fail) };
                    let status: u32 = v.entry(0)?;
                    let headers: Value = v.entry(1)?;
                    // (…a worker's of a URL its container's document refuses: csp.rs `blocks_response`)
                    let from: Option<String> = v.entry(2)?;
                    if let (Some(from), Some(check)) = (from, &self.embedder) {
                        let redirected = self.fetch.as_ref().expect("made").redirected();
                        if check.blocks_response(&self.url, &from, &self.dest, redirected) {
                            end_hops!(Outcome::Fail);
                        }
                    }
                    let posts = self.fetch.as_ref().is_some_and(|f| f.request_method() == "POST");
                    if posts && !self.response.from_worker && !headers.is_nil() {
                        self.response.posted = Posted::of(status, headers)?;
                    }
                    self.response.status = status;
                    self.response.fields = Some(ResponseFields::read(if headers.is_nil() { None } else { Some(headers) })?);
                    self.phase = Phase::Facts;
                    let fetch = self.fetch.as_ref().expect("made");
                    if fetch.wants_facts(self.response.fields.as_ref().expect("read")) {
                        return Ok(Some(cmd(ruby, "coop_facts", &[])));
                    }
                    if let Some(reports) = self.ancestors_reports(ruby)? {
                        return Ok(Some(cmd(ruby, "report", &[reports.as_value()])));
                    }
                }
                Phase::Facts => {
                    let facts = given.value().filter(|v| !v.is_nil()).map(<(String, bool, u32)>::try_convert).transpose()?;
                    let fetch = self.fetch.as_ref().expect("made");
                    let fields = self.response.fields.take().unwrap_or_default();
                    let outcome = match fetch.respond(self.response.status, &fields, (!self.response.from_worker).then_some(now), facts) {
                        Outcome::Download if self.plugin() && fields.unsupported() => Outcome::Document,
                        outcome => outcome,
                    };
                    match outcome {
                        // (…a frame's whose response refuses the documents it would be framed by an error document, whatever it
                        // would come to: HTML "attempt to populate the history entry's document")
                        Outcome::NoContent | Outcome::Download | Outcome::Inline | Outcome::Sniff | Outcome::Document
                            if self.ancestors.as_ref().is_some_and(|ancestors| fields.refuses_ancestors(&fetch.target(), ancestors)) =>
                        {
                            end_hops!(Outcome::Fail)
                        }
                        Outcome::Redirect { to_get, new_client } => {
                            if to_get {
                                self.body.clear();
                                self.content_type = None;
                            }
                            self.phase = Phase::Hop;
                            self.hop_waits = true;
                            if new_client {
                                let rid = self.rid.replace(self.mint());
                                return Ok(Some(cmd(ruby, "discard_client", &[rid.into_value_with(ruby)])));
                            }
                        }
                        // (…one whose body says whether it is a document, and its type: MIME Sniffing's computed MIME type
                        // of its first bytes, mime.rs `load` — the type the document is made as, its headers as they came)
                        Outcome::Sniff => {
                            self.response.fields = Some(fields);
                            self.phase = Phase::Sniffed;
                            return Ok(Some(cmd(ruby, "read_body", &[])));
                        }
                        // (…a document the network's response makes read before it is made, its content codings undone
                        // as it is: one that fails to decode a network error — Fetch "HTTP-network fetch", Chrome's
                        // ERR_CONTENT_DECODING_FAILED and Firefox's "Content Encoding Error" pages alike; a worker's body
                        // one its Response already decoded — read whatever its commit makes of it after, a supersession
                        // or a blocked response's error document, its raw bytes kept as its body (`take_rack_body`))
                        Outcome::Document if !self.response.from_worker => {
                            self.phase = Phase::Read;
                            return Ok(Some(cmd(ruby, "read_body", &[])));
                        }
                        outcome => end_hops!(outcome),
                    }
                }
                Phase::Read => {
                    self.read(&given)?;
                    end_hops!(if matches!(given, Answer::Bool(false)) { Outcome::Fail } else { Outcome::Document })
                }
                Phase::Sniffed => {
                    if matches!(given, Answer::Bool(false)) {
                        end_hops!(Outcome::Fail);
                    }
                    self.read(&given)?;
                    let supplied = self.response.fields.take().and_then(|f| f.content_type);
                    let head = given.value().filter(|v| !v.is_nil()).map(RString::try_convert).transpose()?.map(crate::fetch_rules::ruby_bytes).unwrap_or_default();
                    let outcome = match crate::mime::load(supplied.as_deref(), &head[..head.len().min(1445)]) {
                        crate::mime::Load::Document(essence) => {
                            self.document_type = Some(essence);
                            Outcome::Document
                        }
                        crate::mime::Load::Inline => Outcome::Inline,
                        crate::mime::Load::Download if self.plugin() => Outcome::Document,
                        crate::mime::Load::Download => Outcome::Download,
                    };
                    end_hops!(outcome)
                }
                Phase::Discarded => {
                    self.phase = Phase::Ended;
                    if self.kind.top_level() {
                        return Ok(Some(cmd(ruby, "awaited", &[])));
                    }
                }
                Phase::Ended => {
                    // (…none where a navigation begun as its response was awaited ended it, whose own plan then goes on:
                    // its reserved client discarded, as one of no document is — a top-level one's by what is planned too,
                    // which no number records yet: a reload, a form's — navigation_plan.rs `navigationAwaited`)
                    let superseded = match self.kind {
                        Kind::Page | Kind::Window => self.mark.is_some_and(|(number, awaited)| {
                            self.history.as_ref().and_then(|h| h.ongoing_navigation(self.nav)) != number || Some(given.truthy()) != awaited
                        }),
                        Kind::Frame => self.discards || !self.ongoing(),
                        Kind::Container => false,
                    };
                    if superseded {
                        self.superseded = true;
                        self.phase = Phase::Done;
                        let rid = if matches!(self.outcome, Some(Outcome::Document | Outcome::Inline)) { self.rid.take() } else { None };
                        return Ok(Some(cmd(ruby, "superseded", &[rid.into_value_with(ruby)])));
                    }
                    self.phase = Phase::Responded;
                    if self.kind == Kind::Page && matches!(self.outcome, Some(Outcome::Document | Outcome::Inline | Outcome::Fail)) {
                        return Ok(Some(cmd(ruby, "leave_frames", &[])));
                    }
                }
                Phase::Responded => {
                    let fetch = self.fetch.as_ref().expect("made");
                    // (…none of a response that makes no document, which leaves the one there and what made it)
                    if fetch.request_method() == "POST" {
                        match self.outcome {
                            Some(Outcome::Document | Outcome::Inline) => fetch.keep_posted(self.response.posted.take()),
                            Some(Outcome::Fail) => fetch.keep_posted(None),
                            _ => {}
                        }
                    }
                    let step = fetch.response_commit(self.outcome);
                    return Ok(Some(self.commit(ruby, step)));
                }
                Phase::Done => return Ok(None),
            }
        }
    }

    // A POST's response's body read, `given` the host's answer.
    fn read(&mut self, given: &Answer) -> Result<(), Error> {
        if let (Some(posted), Answer::Value(body)) = (&mut self.response.posted, given) {
            posted.body = crate::fetch_rules::ruby_bytes(RString::try_convert(*body)?);
        }
        Ok(())
    }

    // The hops begun: its body, its reserved client, and — a top-level one's — the mark its supersession is judged by
    // (`awaited`, then the number ongoing).
    fn begin_hops(&mut self, ruby: &Ruby) -> Option<Cmd> {
        if let Some((body, content_type)) = &self.post {
            self.body.clone_from(body);
            // (…a POST's Content-Type the urlencoded default where the form gave none, on the wire and in the SW's
            // `event.request.headers` alike)
            self.content_type = Some(content_type.clone().filter(|c| !c.is_empty()).unwrap_or_else(|| "application/x-www-form-urlencoded".to_owned()));
        }
        self.rid = Some(self.mint());
        self.phase = Phase::Hop;
        self.hop_waits = true;
        if !self.kind.top_level() {
            return None;
        }
        self.mark = Some((self.history.as_ref().and_then(|h| h.ongoing_navigation(self.nav)), None));
        Some(cmd(ruby, "awaited", &[]))
    }

    // Whether it is an `<object>`'s or an `<embed>`'s processing of its resource, which a response of a type of no document is no download for: the
    // element's to make something of (plugins.rs).
    fn plugin(&self) -> bool {
        self.kind == Kind::Container && !self.reload && matches!(self.dest.as_str(), "object" | "embed")
    }

    // Whether the Content Security Policy of the document whose form was submitted blocks the redirect that is its next hop
    // (the first asked as the form was submitted: csp.rs `form_blocked`).
    fn form_blocks(&self) -> bool {
        let Some(check) = &self.form else { return false };
        let fetch = self.fetch.as_ref().expect("made");
        fetch.redirected() && check.blocks_form(&self.url, Some(&fetch.target()))
    }

    // Whether the Content Security Policy of its container's document — frame-src, or what stands for it — blocks its next
    // hop. (…whoever began the navigation. CSP's text asks the policy container of the request, its initiator's, where
    // §6.1.5 says "The frame-src directive restricts the URLs which may be loaded into child navigables" and Chrome and
    // Firefox ask the container's document of one the frame, a link or another document begins: the draft's to fix,
    // w3c/webappsec-csp#400 and #624)
    fn embedder_blocks(&self) -> bool {
        let Some(check) = &self.embedder else { return false };
        let fetch = self.fetch.as_ref().expect("made");
        if fetch.redirected() { check.blocks_redirect(&self.url, &fetch.target(), &self.dest) } else { check.blocks(&self.url, &self.dest) }
    }

    // …and what its next hop is as mixed content under the documents around it, upgraded where its container's document's policy
    // or its initiator's says — a top-level one's by its initiator's alone, no mixed content (`Upgrading::navigation`): blocked, a frame keeps the document it is at, no `load` of its container's fired, whoever navigated it and however far
    // redirected — a script's `location`, a link, a form — and an `<object>`'s or an `<embed>`'s is an error (Chrome 159 and
    // Firefox 162, 2026-12-29, where Fetch's network error would make an error document).
    fn mixed_content(&self) -> Verdict {
        let initiator = self.source_policy.as_ref().and_then(|(_, list)| list.as_deref());
        let upgrading = initiator.is_some_and(crate::csp::list_upgrades_insecure).then_some(Upgrading { loopback_stand_in: self.stand_in });
        let upgrading = upgrading.or(self.form.as_ref().and_then(|form| form.upgrades));
        let target = self.fetch.as_ref().expect("made").target();
        match (&self.ancestors, upgrading) {
            (Some(ancestors), _) => {
                let upgrading = self.embedder.as_ref().and_then(|csp| csp.upgrades).or(upgrading);
                crate::mixed_content::judge(&target, &self.dest, ancestors.iter().flatten().map(String::as_str), upgrading)
            }
            (None, Some(upgrading)) if self.kind.top_level() && !self.traverses() => {
                let source = self.initiator.as_ref().and_then(|i| http_origin(&i.url));
                upgrading.navigation(&target, source.as_deref(), self.form.is_some())
            }
            _ => Verdict::Allowed,
        }
    }

    // A hop made: to the service worker that controls it where one may (`sw_fetch`, its client reserved in the registry
    // from the moment the request reaches one, which `clients.get(event.resultingClientId)` waits on), else the network.
    fn hop(&mut self, ruby: &Ruby, now: f64) -> Result<Option<Cmd>, Error> {
        let fetch = self.fetch.as_ref().expect("made");
        let hop = fetch.hop(now);
        self.phase = Phase::Answered;
        self.response = Response::default();
        // (…a traversal's back to what a POST made its entry's own: none is sent again)
        if let Some(posted) = fetch.posted() {
            let status = posted.status.into_value_with(ruby);
            return Ok(Some(cmd(ruby, "kept", &[status, posted.headers_for_ruby(ruby)?.as_value(), ruby.str_from_slice(&posted.body).as_value()])));
        }
        let Some(worker_site) = hop.worker_site.clone() else {
            return self.network_of(ruby, hop, None);
        };
        let rid = self.rid.clone().unwrap_or_default();
        if let Some((partition, ..)) = &self.sw {
            crate::sw_registry::reserve_client_for_ruby(*partition, rid.clone(), worker_site.clone(), hop.target.clone(), http_origin(&hop.target), self.kind.frame_type().to_owned());
        }
        let request = ruby.hash_new();
        let set = |key: &str, value: Value| request.aset(ruby.to_symbol(key), value);
        set("site", worker_site.into_value_with(ruby))?;
        set("method", hop.method.clone().into_value_with(ruby))?;
        set("body", if self.body.is_empty() { ruby.qnil().as_value() } else { ruby.str_from_slice(&self.body).as_value() })?;
        set("content_type", self.content_type.clone().into_value_with(ruby))?;
        set("is_reload", (matches!(self.handling, Some(Handling::Reload)) || self.reload).into_value_with(ruby))?;
        set("is_history", self.traverses().into_value_with(ruby))?;
        set("dest", self.dest.clone().into_value_with(ruby))?;
        set("referrer_source", hop.ref_source.clone().into_value_with(ruby))?;
        set("origin_url", self.origin_url().into_value_with(ruby))?;
        set("referrer_policy", hop.ref_policy.clone().into_value_with(ruby))?;
        set("site_seed", hop.site.into_value_with(ruby))?;
        set("origin_null", hop.tainted.into_value_with(ruby))?;
        set("client_id", self.client_id.clone().into_value_with(ruby))?;
        let target_origin = http_origin(&hop.target);
        let replaces = self.replaces.as_ref().filter(|(_, origin)| Some(origin.as_str()) == target_origin.as_deref()).map(|r| r.0.clone());
        set("replaces_client_id", replaces.into_value_with(ruby))?;
        set("resulting_client_id", rid.into_value_with(ruby))?;
        set("cookie_cross_site", hop.frame_cross.into_value_with(ruby))?;
        set("navigation_cross_site", fetch.cross_site().into_value_with(ruby))?;
        set("cookie_context", hop.cookies.into_value_with(ruby))?;
        set("network_headers", headers_for_ruby(ruby, &hop.headers).as_value())?;
        let target = hop.target.clone();
        self.response.from_worker = true;
        self.pending = Some(hop);
        Ok(Some(cmd(ruby, "sw_fetch", &[target.into_value_with(ruby), request.as_value()])))
    }
    // …or the network's, a worker's leg falling through to it (its cookies attached then: `cookie_context`).
    fn network(&mut self, ruby: &Ruby) -> Result<Option<Cmd>, Error> {
        let hop = self.pending.take().expect("a hop");
        let cookies = hop.cookies;
        self.response = Response::default();
        self.network_of(ruby, hop, Some(cookies))
    }
    fn network_of(&mut self, ruby: &Ruby, hop: Hop, cookie_context: Option<u32>) -> Result<Option<Cmd>, Error> {
        let body = if self.body.is_empty() { ruby.qnil().as_value() } else { ruby.str_from_slice(&self.body).as_value() };
        // (…nor the GET a POST's redirect goes on as: the page as the POST left it — Chrome 159 and Firefox 162)
        let cacheable = !matches!(self.handling, Some(Handling::Reload)) && !self.reload && self.post.is_none();
        Ok(Some(cmd(ruby, "network", &[
                hop.target.into_value_with(ruby),
                hop.method.into_value_with(ruby),
                headers_for_ruby(ruby, &hop.headers).as_value(),
                body,
                self.content_type.clone().into_value_with(ruby),
                cookie_context.into_value_with(ruby),
                cacheable.into_value_with(ruby),
                hop.frame_cross.into_value_with(ruby),
            ],
        )))
    }
    // The initiating document's URL — an about:blank one's creator's — whose origin is a worker's request's initiator and
    // whose site its preload's Sec-Fetch-Site compares: the referrer source's, that one gone.
    fn origin_url(&self) -> Option<String> {
        match &self.initiator {
            Some(i) => Some(i.url.clone()),
            None if !self.replays() && !self.by_user => self.referrer.as_ref().map(|r| r.0.clone()),
            None => None,
        }
    }
    // The reports of what a frame's response in hand, of a document it would be, violates of its own frame-ancestors (csp.rs
    // `ancestors_reports`), each `[request, body]` as the host sends one (browser.rb `send_report`); none for none.
    fn ancestors_reports(&self, ruby: &Ruby) -> Result<Option<RArray>, Error> {
        let Response { status, fields: Some(fields), .. } = &self.response else { return Ok(None) };
        let (Some(ancestors), Some(list), None) = (&self.ancestors, &fields.csp, fields.redirect_locations(*status)) else { return Ok(None) };
        let url = self.fetch.as_ref().expect("made").target();
        let reporting = crate::reporting::Reporting::of(fields.reporting_endpoints.clone(), &url);
        let reports = crate::csp::ancestors_reports(list, &url, *status, ancestors, &reporting, self.stand_in);
        if reports.is_empty() {
            return Ok(None);
        }
        let out = ruby.ary_new_capa(reports.len());
        for report in reports {
            out.push((report.request_for_ruby(ruby, &url, ancestors)?, report.body))?;
        }
        Ok(Some(out))
    }
    // The hops ended in `outcome`: its reserved client let go but of a document it makes.
    fn end_hops(&mut self, ruby: &Ruby, outcome: Outcome) -> Option<Cmd> {
        self.outcome = Some(outcome);
        self.phase = Phase::Discarded;
        if matches!(outcome, Outcome::Document | Outcome::Inline) {
            return None;
        }
        let rid = self.rid.take();
        Some(cmd(ruby, "discard_client", &[rid.into_value_with(ruby)]))
    }
    // The step the host takes: ['commit', step, its reserved client id (a document's), the type its body said, a `blob:`
    // URL's blob [type, bytes], what a top-level one's document is made of besides its response (`made_for_ruby`)].
    fn commit(&mut self, ruby: &Ruby, step: Step) -> Cmd {
        self.phase = Phase::Done;
        let keeps = matches!(step, Step::Document(None) | Step::Inline(None, None));
        let rid = if keeps { self.rid.take() } else { None };
        let blob = self.blob.take().map(|(t, b)| ruby.ary_from_iter([t.into_value_with(ruby), ruby.str_from_slice(&b).as_value()]).as_value());
        let made = self.kind.top_level().then(|| step.made(self.kind == Kind::Page, self.replays(), self.document_type.as_deref()));
        let made = made.map(|m| made_for_ruby(ruby, m, self.source_policy.clone()));
        let payload = [step_for_ruby(ruby, step).as_value(), rid.into_value_with(ruby), self.document_type.clone().into_value_with(ruby), blob.into_value_with(ruby), made.into_value_with(ruby)];
        cmd(ruby, "commit", &payload)
    }
}

// A hop's network headers as the host reads them: [[name, value], …].
fn headers_for_ruby(ruby: &Ruby, headers: &[(&'static str, Vec<u8>)]) -> RArray {
    let out = ruby.ary_new_capa(headers.len());
    for (name, value) in headers {
        let _ = out.push((*name, ruby.str_from_slice(value)));
    }
    out
}

// Native::Navigation — the navigation, for the host (`Machine`).
#[magnus::wrap(class = "Capybara::Simulated::Native::Navigation", free_immediately)]
pub(crate) struct Navigation(RefCell<Machine>);

impl Navigation {
    // Navigation.new(params) -> a navigation (`Machine::new`).
    fn new(ruby: &Ruby, params: RHash) -> Result<Self, Error> {
        Ok(Navigation(RefCell::new(Machine::new(ruby, params)?)))
    }
    // #next(answer, now) -> its next step for the host, `[name, *payload]`, which answered the last with `answer` — nil
    // once it is done (`Machine::advance`):
    // - ['flush'] -> whether the page's tasks, run, planned a reload of it (navigation_plan.rs `flushedReload`), nil
    //   where none ran or it goes on whatever they planned; ['prompt'] -> whether its document may be unloaded;
    // - ['wait_sw', url, site] -> whether the worker it waits on activated ("stalled": false); ['defer']: parked — #next
    //   again, once the worker activated or died, goes on with it where it is still its navigable's ongoing navigation;
    //   ['deferred'] (a container's): none — its build parks it;
    // - ['begin_entry', url, replace] -> the number of the frame entry it begins; ['begin']: it goes on to its request;
    // - ['policy'] -> the opener policy a document of a local scheme inherits; ['blob', url] -> [type, bytes] of a `blob:`
    //   URL's blob, nil none;
    // - ['awaited'] -> what is planned that no number records yet (navigation_plan.rs `navigationAwaited`);
    // - ['sw_fetch', url, request] -> a worker's response [status, headers] (its body the host's), nil none (the network
    //   next), false a network error; ['network', url, method, headers, body, content type, cookie context,
    //   whether the HTTP cache may answer it, whether it is a frame's under another site's page] -> [status, headers],
    //   nil a network error; ['kept', status, headers, body]: the response its entry kept of a POST, answered as the
    //   network's; ['read_body'] -> the response's body, its content codings undone — false where they fail to decode;
    //   ['coop_facts'] -> [origin, initial about:blank, popup sandboxing flags] of the document it leaves; ['report',
    //   reports]: a frame's response's own reports (`ancestors_reports`);
    //   ['discard_client', id]: a reserved client let go;
    // - ['superseded', client id], ['unmodeled'], ['commit', step, client id, document type, blob, made] (the step:
    //   navigation_fetch.rs `step_for_ruby`; a `blob:` URL's blob [type, bytes]; what a top-level one's document is made of
    //   besides its response, `made_for_ruby`): its end.
    fn next(ruby: &Ruby, rb_self: &Self, answer: Value, now: f64) -> Result<Option<RArray>, Error> {
        let answer = if answer.is_nil() {
            Answer::Nothing
        } else if answer.is_kind_of(ruby.class_true_class()) || answer.is_kind_of(ruby.class_false_class()) {
            Answer::Bool(answer.to_bool())
        } else {
            Answer::Value(answer)
        };
        Ok(rb_self.0.borrow_mut().advance(ruby, answer, now)?.map(|Cmd(out)| out))
    }
    // #close: the host done with it, whatever became of it — another navigation ended it, the host failed in it — what it
    // holds let go (`NavigationFetch::close`); none of one parked (`deferred?`).
    fn close(&self) {
        if let Some(fetch) = self.0.borrow().fetch.as_ref() {
            fetch.close();
        }
    }
    // #replay? / #target / #request_method / #redirected? / #referrer / #coop_switch? / #deferred? / #superseded?: what the
    // host's steps read of it — whether it is a reload or a traversal, its URL as it stands, the method its last request
    // was made with, whether a redirect made it, the Referer it sent, whether its responses need a browsing context group
    // switch; whether it is parked or superseded.
    fn replay(&self) -> bool {
        self.0.borrow().replays()
    }
    fn target(&self) -> String {
        let m = self.0.borrow();
        m.fetch.as_ref().map_or_else(|| m.url.clone(), NavigationFetch::target)
    }
    fn request_method(&self) -> String {
        let m = self.0.borrow();
        m.fetch.as_ref().map_or_else(|| m.method().to_owned(), NavigationFetch::request_method)
    }
    fn redirected(&self) -> bool {
        self.0.borrow().fetch.as_ref().is_some_and(NavigationFetch::redirected)
    }
    fn referrer(&self) -> Option<String> {
        self.0.borrow().fetch.as_ref().and_then(NavigationFetch::referrer)
    }
    fn coop_switch(&self) -> bool {
        self.0.borrow().fetch.as_ref().is_some_and(NavigationFetch::coop_switch)
    }
    // #timing(redirected, responded, interim): what the entry a frame's container's document files of it is told of its hops,
    // whose servers took so long (resource_timing.rs `Chain`), as a subresource's plan tells it (`FetchPlan#timing`).
    fn timing(&self, redirected: f64, responded: f64, interim: Option<f64>) -> (bool, bool, bool, f64, f64, Option<f64>) {
        let chain = self.0.borrow().fetch.as_ref().map(NavigationFetch::timing).unwrap_or_default();
        (chain.allowed, chain.crossed, self.redirected(), redirected, responded, interim)
    }
    // #navigated(fetched, encoded, decoded, took, interim, cached, worker, answer, began): how the navigation came to the document it makes, as the
    // document's timing reads it (navigation_timing.rs `navigated_of`) — `fetched` whether a response made it, its
    // body's sizes on the wire and decoded, `took` how long its servers did, `interim` the first interim response of the last, `cached` whether it came of a cache ("cache") or was revalidated there ("validated"), and
    // its service worker's part of it (`Fetched`: Browser's `NavigationTimes`).
    fn navigated(ruby: &Ruby, rb_self: &Self, fetched: bool, encoded: f64, decoded: f64, took: [f64; 3], interim: Option<f64>, cached: Option<String>, worker: Option<(Option<f64>, f64, Option<String>)>, answer: Option<String>, began: Option<f64>) -> RArray {
        let m = rb_self.0.borrow();
        let kind = match m.handling {
            Some(Handling::Reload) => NavigationType::Reload,
            Some(Handling::Traverse(..)) => NavigationType::BackForward,
            _ => NavigationType::Navigate,
        };
        let out = ruby.ary_new_from_values(&[kind.name().into_value_with(ruby)]);
        if let Some(f) = m.fetch.as_ref().filter(|_| fetched).map(|fetch| fetch.fetched(encoded, decoded, took, cached)) {
            let facts = [
                f.status.into_value_with(ruby),
                f.redirects.into_value_with(ruby),
                f.crossed_origins.into_value_with(ruby),
                f.encoded.into_value_with(ruby),
                f.decoded.into_value_with(ruby),
                f.content_encoding.into_value_with(ruby),
                f.server_timing.into_value_with(ruby),
            ];
            let _ = out.cat(&facts);
            let _ = out.cat(&f.took.map(|ms| ms.into_value_with(ruby)));
            let _ = out.push(f.cached);
            let (dispatched, left, routed) = worker.map_or((None, None, None), |(dispatched, left, routed)| (dispatched, Some(left), routed));
            let _ = out.cat(&[dispatched, left].map(|ms| ms.into_value_with(ruby)));
            let _ = out.push(answer);
            let _ = out.push(began);
            let _ = out.push(interim);
            let _ = out.push(routed);
        }
        out
    }
    fn deferred(&self) -> bool {
        self.0.borrow().deferred
    }
    fn superseded(&self) -> bool {
        self.0.borrow().superseded
    }
    // #ongoing?: whether its navigable is on to it still, none begun since having ended it.
    fn ongoing(&self) -> bool {
        self.0.borrow().ongoing()
    }
    // #resume: a parked navigation (`defer`) taken again — #next goes on with it, its wait asked anew.
    fn resume(&self) {
        self.0.borrow_mut().deferred = false;
    }
}

pub(crate) fn define(native: RModule, ruby: &Ruby) -> Result<(), Error> {
    let class = native.define_class("Navigation", ruby.class_object())?;
    class.define_singleton_method("new", function!(Navigation::new, 1))?;
    class.define_method("next", method!(Navigation::next, 2))?;
    class.define_method("close", method!(Navigation::close, 0))?;
    class.define_method("replay?", method!(Navigation::replay, 0))?;
    class.define_method("target", method!(Navigation::target, 0))?;
    class.define_method("request_method", method!(Navigation::request_method, 0))?;
    class.define_method("redirected?", method!(Navigation::redirected, 0))?;
    class.define_method("referrer", method!(Navigation::referrer, 0))?;
    class.define_method("coop_switch?", method!(Navigation::coop_switch, 0))?;
    class.define_method("timing", method!(Navigation::timing, 3))?;
    class.define_method("navigated", method!(Navigation::navigated, 9))?;
    class.define_method("deferred?", method!(Navigation::deferred, 0))?;
    class.define_method("superseded?", method!(Navigation::superseded, 0))?;
    class.define_method("ongoing?", method!(Navigation::ongoing, 0))?;
    class.define_method("resume", method!(Navigation::resume, 0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A page whose session history has one entry, reached by a POST from `origin`'s document referred by `referer`.
    fn page_with_entry(origin: &str, referer: &str) -> (SessionHistory, u64) {
        let history = SessionHistory::new();
        let post = Some((std::sync::Arc::<[u8]>::from(&b"q=1"[..]), None));
        let mut data = Data::sent(Some(referer.to_owned()), Some("unsafe-url".to_owned()), Some(origin.to_owned()), post);
        data.set_cross_site(true);
        let id = history.record_page_entry("https://a.test/r".to_owned(), false, data).expect("an entry");
        (history, id)
    }
    fn document(url: &str, cross_site_ancestor: bool) -> Initiator {
        Initiator { url: url.to_owned(), cross_site_ancestor, client_id: Some(format!("c {url}")), ..Initiator::default() }
    }

    #[test]
    fn a_replay_is_referred_as_its_entry_was_and_a_scripts_is_its_documents_own() {
        let (history, id) = page_with_entry("https://b.test", "https://b.test/form");
        let mut script = Machine {
            handling: Some(Handling::Reload),
            replayed: Some(id),
            history: SessionHistory::of(history.id()),
            initiator: Some(document("https://a.test/r", false)),
            referrer: Some(("https://a.test/r".to_owned(), String::new())),
            post: Some((b"q=1".to_vec(), None)),
            ..Machine::default()
        };
        let request = script.request();
        assert_eq!((request.referrer.as_deref(), request.referrer_policy.as_str()), (Some("https://b.test/form"), "unsafe-url"));
        // (…its origin and its client its document's, the one that asked; its cookies judged by that one's site)
        assert_eq!((request.origin, request.initiator.as_deref(), request.traversed_initiator), (None, Some("https://a.test/r"), None));
        assert_eq!(script.client_id.as_deref(), Some("c https://a.test/r"));
        assert_eq!(request.reloaded_cross_site, None);
    }

    #[test]
    fn a_users_replay_is_of_the_origin_its_entry_was_first_sent_with() {
        let (history, id) = page_with_entry("https://b.test", "https://b.test/form");
        let mut users = Machine {
            handling: Some(Handling::Reload),
            replayed: Some(id),
            by_user: true,
            history: SessionHistory::of(history.id()),
            client: Some(document("https://a.test/r", false)),
            post: Some((b"q=1".to_vec(), None)),
            ..Machine::default()
        };
        let request = users.request();
        assert_eq!((request.origin.as_deref(), request.initiator), (Some("https://b.test"), None));
        assert_eq!((request.traversed_initiator.as_deref(), request.client_origin.as_deref()), (Some("https://b.test"), Some("https://a.test")));
        // (…a reload through a user interface element cross-site where the request it reloads was: RFC 6265bis §5.2)
        assert_eq!(request.reloaded_cross_site, Some(true));
        assert_eq!(users.client_id.as_deref(), Some("c https://a.test/r"));
    }

    #[test]
    fn a_users_frame_traversal_has_its_documents_cross_site_ancestor() {
        let mut frame = Machine {
            kind: Kind::Frame,
            handling: Some(Handling::Traverse(0, 0)),
            by_user: true,
            client: Some(document("https://a.test/f2", true)),
            referrer: Some(("https://a.test/top".to_owned(), String::new())),
            ..Machine::default()
        };
        let request = frame.request();
        assert!(request.initiator_cross_site_ancestor);
        assert_eq!((request.initiator, request.traversed_initiator, request.traversable), (None, None, None));
    }

    #[test]
    fn a_navigation_of_a_document_gone_since_is_of_the_url_it_referred_by() {
        let mut gone = Machine { kind: Kind::Window, handling: Some(Handling::Push), referrer: Some(("https://a.test/x".to_owned(), "no-referrer".to_owned())), ..Machine::default() };
        let request = gone.request();
        assert_eq!((request.initiator.as_deref(), request.referrer_policy.as_str()), (Some("https://a.test/x"), "no-referrer"));
        assert_eq!(gone.client_id, None);
    }
}
