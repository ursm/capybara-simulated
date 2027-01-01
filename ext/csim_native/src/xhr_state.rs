// An XMLHttpRequest's state (XHR §3): its state (UNSENT, OPENED, HEADERS_RECEIVED, LOADING, DONE), its request — method,
// URL and the fragment kept apart from it, open()'s username and password, the synchronous flag, the timeout, the
// credentials mode — the send flag and the upload-complete flag's opposite (an upload in progress, of its body's size),
// when it was sent (the timeout's reference, on the virtual clock; the resource timing's start, on the timeline's),
// whether the fetch in flight was terminated, the response type and override MIME type, the response's status, status
// message and URL, and how often it was opened (a fetch, a delivery or a worker's answer of an earlier open() is
// stale). The steps that read and change them — open(), send(),
// abort()'s and the request error steps' state changes, the setters' checks — are here, and which events each phase
// fires in which state, and where a handler ends it (`Plan`, `xhrNext`); firing them, the fetch, the response body and
// the objects made of it are the bindings' (xhr.js). An XHR's object holds a handle on V8's
// C++ heap (`__dom.XhrBase`, as a header list's does: headers.rs) that owns the state.

use std::cell::RefCell;

use v8::cppgc::{GarbageCollected, Visitor};

// The wrapper tag `Object::wrap` / `unwrap` file the handle under (a node's is 1, … a header list's 7, a drag data
// store's 8).
const TAG: u16 = 9;
// What marks an object as an XHR state's (its internal field 0).
static BRAND: u8 = 0;

const UNSENT: u32 = 0; // IDL: XMLHttpRequest
const OPENED: u32 = 1; // IDL: XMLHttpRequest
const HEADERS_RECEIVED: u32 = 2; // IDL: XMLHttpRequest
const LOADING: u32 = 3; // IDL: XMLHttpRequest
const DONE: u32 = 4; // IDL: XMLHttpRequest

// The response types, as the bindings and the IDL enum name them.
const RESPONSE_TYPES: [&str; 6] = ["", "arraybuffer", "blob", "document", "json", "text"];

#[derive(Default)]
struct XhrState {
    ready: u32,
    method: Vec<u16>,
    url: Vec<u16>,
    fragment: Vec<u16>,
    username: Option<Vec<u16>>,
    password: Option<Vec<u16>>,
    synchronous: bool,
    timeout: u32,
    with_credentials: bool,
    send: bool,
    // Whether its upload's events are to fire — an asynchronous send() of a body whose upload object had listeners, or was
    // the page's (`loadstarts_op`), and none of a request opened again since — XHR's upload complete flag, and whether the
    // body was reported sent (its progress, load and loadend fired once: a long poll's as it parks, not again with its
    // response).
    upload_listener: bool,
    // XHR's own "upload listener": the upload object had event listeners as an asynchronous send() of a body was called —
    // the request's use-CORS-preflight flag.
    upload_listened: bool,
    // The referrer and the referrer policy its request is made with, its client's as send() was called, though its fetch
    // starts a task later (fetch_request.rs `client_referrer`).
    referrer: (String, String),
    upload_complete: bool,
    upload_sent: bool,
    upload_total: f64,
    send_start: Option<f64>,
    timing_start: f64,
    aborted: bool,
    response_type: usize,
    override_mime: Option<crate::mime::MimeType>,
    status: u32,
    status_text: Vec<u16>,
    response_url: Vec<u16>,
    generation: u32,
    // The phases running — a handler of one's events may start another (abort(), a send() after open()) — by id.
    plans: Vec<Plan>,
    next_plan: u32,
}

// The events one phase of the request fires, in their order — send()'s loadstarts (§3.5.6), "process response" and what
// follows it, the request error steps (§3.5.7) — each taken as it comes (`xhrNext`): an event for the bindings to fire,
// the state the spec gives its handlers changed as it is taken, and the phase ended where one of the handlers made the
// send stale (terminated it, opened the request again) or, past the DONE readystatechange, left it not DONE.
struct Plan {
    id: u32,
    generation: u32,
    ops: std::collections::VecDeque<Op>,
}
#[derive(Clone, Copy)]
enum Op {
    // An event: its type (`EV_*`), at the upload or the request, with the progress values `PROGRESS_*` names.
    Fire(u32, bool, u32),
    // The state changed — HEADERS_RECEIVED, LOADING, DONE — before the next event.
    Ready(u32),
    // The phase goes on only while the send is the request's; …and, past DONE, while it is DONE.
    Current,
    CurrentDone,
    // The upload's terminal events, where one is still in progress (the upload-complete flag then set): progress, load
    // and loadend for a body sent; `EV_*` and loadend for one cut short.
    UploadSent,
    UploadCut(u32),
    // What the bindings do in the course of it: the response's facts kept (status, headers, body), or the body cut short.
    Respond,
    BodyError,
    // …or told whether the page has got the upload object; and the upload's loadstart, where its events are to fire.
    AskUpload,
    UploadStart,
}

// The events, as `xhrNext` names their types (the bindings' `XHR_EVENTS`), and the progress values they carry.
const EV_READYSTATECHANGE: u32 = 0;
const EV_LOADSTART: u32 = 1;
const EV_PROGRESS: u32 = 2;
const EV_LOAD: u32 = 3;
const EV_LOADEND: u32 = 4;
const EV_ERROR: u32 = 5;
const EV_ABORT: u32 = 6;
const EV_TIMEOUT: u32 = 7;
const PROGRESS_NONE: u32 = 0;
const PROGRESS_START: u32 = 1; // 0 of 0, not computable
const PROGRESS_UPLOAD_START: u32 = 2; // 0 of the body's size, computable
const PROGRESS_UPLOAD_SENT: u32 = 3; // the body's size of it
const PROGRESS_RESPONSE: u32 = 4; // what arrived, of the Content-Length
// …and what `xhrNext` answers for the steps that are the bindings' own.
const NEXT_DONE: i32 = -1;
const NEXT_RESPOND: i32 = 1000;
const NEXT_BODY_ERROR: i32 = 1001;
const NEXT_ASK_UPLOAD: i32 = 1002;

impl XhrState {
    // DONE, the send flag unset — as every way a request ends leaves it ("handle response end-of-body", the request
    // error steps): a later abort() takes it to UNSENT, where `withCredentials` may be set again.
    fn done(&mut self) {
        self.ready = DONE;
        self.send = false;
    }
    // A phase begun, its id.
    fn begin(&mut self, ops: Vec<Op>) -> u32 {
        self.next_plan += 1;
        let id = self.next_plan;
        self.plans.push(Plan { id, generation: self.generation, ops: ops.into() });
        id
    }
    // The next step of the phase `id`: an event (`type << 8 | upload << 4 | progress`), one of the bindings' own steps,
    // or NEXT_DONE — the phase over, and forgotten.
    fn next(&mut self, id: u32) -> i32 {
        let Some(at) = self.plans.iter().position(|p| p.id == id) else { return NEXT_DONE };
        loop {
            let generation = self.plans[at].generation;
            let Some(op) = self.plans[at].ops.pop_front() else { break };
            let current = !self.aborted && generation == self.generation;
            match op {
                Op::Fire(ty, upload, progress) => return (ty << 8 | u32::from(upload) << 4 | progress) as i32,
                Op::Ready(DONE) => self.done(),
                Op::Ready(ready) => self.ready = ready,
                Op::Current if !current => break,
                Op::CurrentDone if !current || self.ready != DONE => break,
                Op::Current | Op::CurrentDone => {}
                // (…XHR's processRequestEndOfBody: the upload complete, and its events where the listener flag is set —
                // whatever the request error steps did to the flag before)
                Op::UploadSent => {
                    self.upload_complete = true;
                    if self.upload_listener && !std::mem::replace(&mut self.upload_sent, true) {
                        let ops = &mut self.plans[at].ops;
                        for ty in [EV_LOADEND, EV_LOAD, EV_PROGRESS] {
                            ops.push_front(Op::Fire(ty, true, PROGRESS_UPLOAD_SENT));
                        }
                    }
                }
                // (…the request error steps' 6: an upload not yet complete completed, its `reason` and loadend where the
                // listener flag is set)
                Op::UploadCut(reason) => {
                    if !std::mem::replace(&mut self.upload_complete, true) && self.upload_listener {
                        let ops = &mut self.plans[at].ops;
                        ops.push_front(Op::Fire(EV_LOADEND, true, PROGRESS_NONE));
                        ops.push_front(Op::Fire(reason, true, PROGRESS_NONE));
                    }
                }
                Op::AskUpload => return NEXT_ASK_UPLOAD,
                Op::UploadStart => {
                    if self.upload_listener && !self.upload_complete {
                        self.plans[at].ops.push_front(Op::Fire(EV_LOADSTART, true, PROGRESS_UPLOAD_START));
                    }
                }
                Op::Respond => return NEXT_RESPOND,
                // (…the phase's last step: it ends with it)
                Op::BodyError => {
                    self.plans.remove(at);
                    return NEXT_BODY_ERROR;
                }
            }
        }
        self.plans.remove(at);
        NEXT_DONE
    }
    // The network error's response: status 0, no status message, no URL (the bindings drop its body and headers).
    fn clear_response(&mut self) {
        self.status = 0;
        self.status_text.clear();
        self.response_url.clear();
    }
}

pub(crate) struct XhrHandle {
    state: RefCell<XhrState>,
}

unsafe impl GarbageCollected for XhrHandle {
    fn trace(&self, _visitor: &mut Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"XhrHandle"
    }
}

// The constructor an XHR's state is made with (`__dom.XhrBase()`): branded, a wrapper of a fresh state, UNSENT.
fn construct(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if args.new_target().is_undefined() {
        return;
    }
    let obj = args.this();
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    obj.set_internal_field(0, brand.into());
    let method = "GET".encode_utf16().collect();
    let handle = XhrHandle { state: RefCell::new(XhrState { method, ..XhrState::default() }) };
    let heap = scope.get_cpp_heap().expect("XhrBase is installed only on an isolate with a C++ heap");
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, handle);
        v8::Object::wrap::<TAG, XhrHandle>(scope, obj, &ptr);
    }
}

// The state `value` wraps, or None for anything that is no XHR state's object (the brand first: `unwrap` reads garbage
// from an object it never wrapped).
fn state<'h>(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<&'h RefCell<XhrState>> {
    let obj = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = obj.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `construct`, which wrapped an XhrHandle under TAG; the handle lives while its
    // object, the argument, does — through this op.
    let handle = unsafe { v8::Object::unwrap::<TAG, XhrHandle>(scope, obj)? };
    Some(unsafe { &(*(handle.as_ref() as *const XhrHandle)).state })
}

// The request the XHR `value` holds the state of sends (`Request::of_xhr`), or None for anything that is no XHR's state.
pub(crate) fn request_of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<crate::request_state::Request> {
    let s = state(scope, value)?.borrow();
    let (referrer, referrer_policy) = s.referrer.clone();
    let request = crate::request_state::Request::of_xhr(String::from_utf16_lossy(&s.method), String::from_utf16_lossy(&s.url), s.with_credentials, s.upload_listened);
    Some(crate::request_state::Request { referrer, referrer_policy, ..request })
}

// `__dom.XhrBase`: the constructor of the isolate's template, made once per isolate.
fn base_function<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Function>> {
    scope.get_cpp_heap()?;
    let kept = crate::dom::dom(scope).xhr_template.clone();
    let template = match kept {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::FunctionTemplate::new(scope, construct);
            t.set_class_name(v8::String::new(scope, "XhrBase")?);
            t.instance_template(scope).set_internal_field_count(1);
            let global = v8::Global::new(scope, t);
            crate::dom::dom(scope).xhr_template = Some(global);
            t
        }
    };
    template.get_function(scope)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    if let (Some(base), Some(name)) = (base_function(scope), v8::String::new(scope, "XhrBase")) {
        ns.set(scope, name.into(), base.into());
    }
    crate::dom::register(scope, ns, "xhrGet", get_op);
    crate::dom::register(scope, ns, "xhrSet", set_op);
    crate::dom::register(scope, ns, "xhrOpen", open_op);
    crate::dom::register(scope, ns, "xhrCredentials", credentials_op);
    crate::dom::register(scope, ns, "xhrFinal", final_op);
    crate::dom::register(scope, ns, "xhrSend", send_op);
    crate::dom::register(scope, ns, "xhrCurrent", current_op);
    crate::dom::register(scope, ns, "xhrInFlight", in_flight_op);
    crate::dom::register(scope, ns, "xhrTerminate", terminate_op);
    crate::dom::register(scope, ns, "xhrLoadstarts", loadstarts_op);
    crate::dom::register(scope, ns, "xhrUploadGot", upload_got_op);
    crate::dom::register(scope, ns, "xhrRespond", respond_op);
    crate::dom::register(scope, ns, "xhrHead", head_op);
    crate::dom::register(scope, ns, "xhrPart", part_op);
    crate::dom::register(scope, ns, "xhrEnd", end_op);
    crate::dom::register(scope, ns, "xhrErrorSteps", error_steps_op);
    crate::dom::register(scope, ns, "xhrNext", next_op);
    crate::dom::register(scope, ns, "xhrUploadSent", upload_sent_op);
    crate::dom::register(scope, ns, "xhrUnsend", unsend_op);
    crate::dom::register(scope, ns, "xhrSetTimeout", set_timeout_op);
    crate::dom::register(scope, ns, "xhrSetWithCredentials", set_with_credentials_op);
    crate::dom::register(scope, ns, "xhrSetResponseType", set_response_type_op);
    crate::dom::register(scope, ns, "xhrOverrideMimeType", override_mime_type_op);
}

// The fields `xhrGet` / `xhrSet` read and write, as the bindings number them (xhr.js `X_*`).
const READY: u32 = 0;
const STATUS: u32 = 1;
const STATUS_TEXT: u32 = 2;
const RESPONSE_URL: u32 = 3;
const TIMEOUT: u32 = 4;
const WITH_CREDENTIALS: u32 = 5;
const RESPONSE_TYPE: u32 = 6;
const GENERATION: u32 = 7;
const ASYNC: u32 = 8;
const SEND: u32 = 9;
const UPLOAD_ACTIVE: u32 = 10;
const METHOD: u32 = 11;
const URL: u32 = 12;
const FRAGMENT: u32 = 13;
const SEND_START: u32 = 18;
const UPLOAD_TOTAL: u32 = 19;
const TIMING_START: u32 = 20;

fn units<'s>(scope: &mut v8::PinScope<'s, '_>, units: &[u16]) -> v8::Local<'s, v8::Value> {
    crate::dom::utf16_value(scope, units)
}

// __dom.xhrGet(state, field) -> the field (`X_*`): a number, a boolean or a string — the response type its index in
// `RESPONSE_TYPES` (xhr.js names them alike), when it was sent null for none. (14–17 were the override MIME type's essence
// and charset and open()'s username and password, which `xhrFinal` and `xhrCredentials` answer.)
fn get_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let field = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let Some(s) = state(scope, args.get(0)) else { return rv.set_undefined() };
    let s = s.borrow();
    match field {
        READY => rv.set_uint32(s.ready),
        STATUS => rv.set_uint32(s.status),
        TIMEOUT => rv.set_uint32(s.timeout),
        GENERATION => rv.set_uint32(s.generation),
        WITH_CREDENTIALS => rv.set_bool(s.with_credentials),
        ASYNC => rv.set_bool(!s.synchronous),
        SEND => rv.set_bool(s.send),
        UPLOAD_ACTIVE => rv.set_bool(!s.upload_complete),
        RESPONSE_TYPE => rv.set_uint32(s.response_type as u32),
        UPLOAD_TOTAL => rv.set_double(s.upload_total),
        TIMING_START => rv.set_double(s.timing_start),
        SEND_START => match s.send_start {
            Some(at) => rv.set_double(at),
            None => rv.set_null(),
        },
        STATUS_TEXT => rv.set(units(scope, &s.status_text)),
        RESPONSE_URL => rv.set(units(scope, &s.response_url)),
        METHOD => rv.set(units(scope, &s.method)),
        URL => rv.set(units(scope, &s.url)),
        FRAGMENT => rv.set(units(scope, &s.fragment)),
        _ => rv.set_undefined(),
    }
}

// __dom.xhrSet(state, field, value) — what the send's and the response's steps write: when it was sent, an upload in
// progress or no more and its size, its state as the response arrives (HEADERS_RECEIVED, LOADING, DONE), its status,
// status message and URL, the request URL its credentials were taken out of.
fn set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    enum Value {
        Number(f64),
        Text(Vec<u16>),
        Flag(bool),
    }
    let field = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let value = args.get(2);
    // (…converted as the field takes it, before the state is borrowed)
    let value = match field {
        STATUS_TEXT | RESPONSE_URL | URL => Value::Text(crate::dom::utf16_arg(scope, value)),
        UPLOAD_ACTIVE => Value::Flag(value.is_true()),
        _ => Value::Number(value.number_value(scope).unwrap_or(0.0)),
    };
    let Some(s) = state(scope, args.get(0)) else { return };
    let mut s = s.borrow_mut();
    let whole = |n: f64| if n.is_finite() && n > 0.0 { n.min(f64::from(u32::MAX)) as u32 } else { 0 };
    match (field, value) {
        (READY, Value::Number(n)) => s.ready = whole(n).min(DONE),
        (STATUS, Value::Number(n)) => s.status = whole(n),
        (SEND_START, Value::Number(n)) => s.send_start = Some(n),
        (UPLOAD_TOTAL, Value::Number(n)) => s.upload_total = n,
        (TIMING_START, Value::Number(n)) => s.timing_start = n,
        (STATUS_TEXT, Value::Text(t)) => s.status_text = t,
        (RESPONSE_URL, Value::Text(t)) => s.response_url = t,
        (URL, Value::Text(t)) => s.url = t,
        // (…send()'s upload: the complete flag unset, its events to fire where an asynchronous one's upload object has
        // listeners; or the upload complete with no events of it)
        (UPLOAD_ACTIVE, Value::Flag(true)) => {
            s.upload_listener = s.upload_listened;
            s.upload_complete = false;
            s.upload_sent = false;
        }
        (UPLOAD_ACTIVE, Value::Flag(false)) => {
            s.upload_complete = true;
            s.upload_sent = true;
        }
        _ => {}
    }
}

// XHR "open()"'s checks of its method and URL, in order, each before any state changes (a bad open() leaves the object
// as it was): a method that is no token a SyntaxError, a forbidden one a SecurityError — then the method normalized
// (uppercased only where it case-insensitively is one of the six: `patCH` keeps its case); then the URL parsed against the
// API base URL `api_base` AT OPEN TIME — a `<base>` inserted later does not apply — its query in the document's encoding
// `encoding` (`?ß` is `%DF` under windows-1252), a URL that does not parse a SyntaxError (a malformed URL never reaches
// the network — url/failure; a relative one against a blob: worker's base, Chrome alike), its fragment kept apart: never
// sent, and no part of `responseURL`, but a document response's URL has it. The method, the URL and its fragment; or the
// DOMException's message and name.
fn opened(method: &str, bytes: &[u8], url: &str, api_base: &str, encoding: Option<&str>) -> Result<(String, String, String), (String, &'static str)> {
    if !crate::fetch_rules::is_token(bytes) {
        return Err((format!("'{method}' is not a valid HTTP method."), "SyntaxError"));
    }
    if crate::fetch_rules::forbidden_method(bytes) {
        return Err((format!("'{method}' HTTP method is unsupported."), "SecurityError"));
    }
    let method = crate::fetch_rules::normalized_method(bytes).map_or_else(|| method.to_owned(), str::to_owned);
    let Some(parsed) = crate::url_ops::encoding_parse(url, Some(api_base), encoding) else {
        return Err(("Invalid URL".into(), "SyntaxError"));
    };
    let href = parsed.href();
    Ok(match href.split_once('#') {
        Some((url, fragment)) => (method, url.to_owned(), format!("#{fragment}")),
        None => (method, href.to_owned(), String::new()),
    })
}

// __dom.xhrOpen(state, method, url, async, inDocument, username, password, apiBase, encoding) -> -1 where a
// synchronous request from a document set a response type or a timeout (InvalidAccessError), else whether its
// readystatechange fires — none where it was OPENED already (open-open-send / open-send-open): the open() steps
// (`opened`'s checks a DOMException thrown). The request is the one opened, its username and password (null for none
// given); the response reset, the send flag unset, the fetch terminated — what is still queued for it made stale, as
// the count moves on.
fn open_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = |scope: &mut v8::PinScope<'_, '_>, i: i32| args.get(i).to_rust_string_lossy(scope);
    let (method, url) = (text(scope, 1), text(scope, 2));
    let bytes = crate::fetch_rules::byte_string(scope, args.get(1));
    let api_base = text(scope, 7);
    let encoding = (!args.get(8).is_null_or_undefined()).then(|| text(scope, 8));
    let (method, url, fragment) = match opened(&method, &bytes, &url, &api_base, encoding.as_deref()) {
        Ok(opened) => opened,
        Err((message, name)) => {
            if let Some(message) = v8::String::new(scope, &format!("Failed to execute 'open' on 'XMLHttpRequest': {message}")) {
                crate::clone::throw_dom_exception(scope, message, name);
            }
            return;
        }
    };
    let (method, url, fragment) = (method.encode_utf16().collect(), url.encode_utf16().collect(), fragment.encode_utf16().collect());
    let asynchronous = args.get(3).is_true();
    let in_document = args.get(4).is_true();
    let username = Some(args.get(5)).filter(|u| u.is_string()).map(|u| crate::dom::utf16_arg(scope, u));
    let password = Some(args.get(6)).filter(|p| p.is_string()).map(|p| crate::dom::utf16_arg(scope, p));
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    let mut s = s.borrow_mut();
    if !asynchronous && in_document && (s.response_type != 0 || s.timeout != 0) {
        return rv.set_int32(-1);
    }
    s.generation = s.generation.wrapping_add(1);
    s.method = method;
    s.url = url;
    s.fragment = fragment;
    s.username = username;
    s.password = password;
    s.synchronous = !asynchronous;
    s.aborted = false;
    s.send = false;
    // (…and the upload listener flag unset: an upload of the send before fires nothing past this open())
    s.upload_listener = false;
    s.clear_response();
    let was_opened = s.ready == OPENED;
    s.ready = OPENED;
    rv.set_int32(i32::from(!was_opened));
}

// __dom.xhrCredentials(state, base) -> the credentials the request answers a server's "Basic" challenge with, as its
// `Authorization` carries them (RFC 7617: the base64 of `username:password`, each UTF-8-encoded — Chrome and Firefox,
// csim-bench net44 `authsrv.rb`), null for none: open()'s username and password, which override the URL's userinfo,
// else the URL's, percent-decoded (a malformed escape kept as it is) — the URL's stripped from it either way, as the
// URL setters set them empty, so the request never sends them in its URL (transparent HTTP auth, send-authentication).
fn credentials_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let base = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let Some(s) = state(scope, args.get(0)) else { return };
    let mut s = s.borrow_mut();
    let url = String::from_utf16_lossy(&s.url);
    let decode = |text: &str| -> Vec<u16> {
        let units: Vec<u16> = match percent_encoding::percent_decode_str(text).decode_utf8() {
            Ok(decoded) => decoded.encode_utf16().collect(),
            Err(_) => text.encode_utf16().collect(),
        };
        units
    };
    let (mut user, mut pass) = (None, None);
    if let Some(mut parsed) = crate::url_ops::encoding_parse(&url, base.as_deref(), None) {
        if !parsed.username().is_empty() {
            user = Some(decode(parsed.username()));
        }
        if !parsed.password().is_empty() {
            pass = Some(decode(parsed.password()));
        }
        if user.is_some() || pass.is_some() {
            let _ = parsed.set_username(Some(""));
            let _ = parsed.set_password(Some(""));
            s.url = parsed.href().encode_utf16().collect();
        }
    }
    let user = s.username.clone().or(user);
    let pass = s.password.clone().or(pass);
    drop(s);
    if user.is_none() && pass.is_none() {
        return rv.set_null();
    }
    let pair = format!("{}:{}", String::from_utf16_lossy(&user.unwrap_or_default()), String::from_utf16_lossy(&pass.unwrap_or_default()));
    if let Some(token) = v8::String::new(scope, &crate::data_url::base64_encode(pair.as_bytes())) {
        rv.set(token.into());
    }
}

// __dom.xhrFinal(state, contentType) -> `[mime, isXml, label, document, ascii, blobType]`: XHR "get a final MIME type" and "get a final
// encoding", as the body is first read (from LOADING, when overrideMimeType() can no longer change them) — the override's type
// over the one the response's `Content-Type` gives (Fetch "extract a MIME type"), `text/xml` where it gives none (an
// empty one, `bogus`, `application`), so it parses as XML (responsexml-media-type); whether that is an XML MIME type;
// the final encoding's label, the override's charset over the response's — null for none, or for one that names no
// encoding — whether it reads ASCII as ASCII (`ascii`: UTF-16 doesn't); and whether it has a document response ("set a document response"): where its response type is `document`, of
// an HTML or XML MIME type, or the default one, of an XML one alone (any other — text/plain — a null document:
// responsexml-invalid-type; an HTML response under '' leaves responseXML null — a Turbo / AJAX HTML fetch pays no parse it
// won't read);
// and a blob response's type: the override whole, its parameters with it (the text, and Firefox 162: Chrome 159 leaves them
// out), but the response's essence alone, as both have it.
fn final_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let content_type = args.get(1).to_rust_string_lossy(scope);
    let Some(s) = state(scope, args.get(0)) else { return };
    let response = crate::mime::extract(&content_type);
    let s = s.borrow();
    let charset = |m: Option<&crate::mime::MimeType>| m.and_then(|m| m.parameters.iter().find(|(n, _)| n == "charset").map(|(_, v)| v.clone()));
    let override_charset = charset(s.override_mime.as_ref());
    let given = s.override_mime.as_ref().or(response.as_ref());
    let essence = given.map_or("text/xml", |m| m.essence.as_str());
    let blob_type = s.override_mime.as_ref().map_or_else(|| essence.to_owned(), crate::mime::serialize);
    let is_xml = crate::mime::is_xml(essence);
    let document = match RESPONSE_TYPES[s.response_type] {
        "document" => is_xml || essence == "text/html",
        "" => is_xml,
        _ => false,
    };
    // (…a label that names no encoding none at all — XHR "get a final encoding": "get an encoding" of it, failure null —
    // so an XML response's own declaration decides: Chrome reads `charset=""` and `charset=bogus` so)
    let label = override_charset
        .filter(|c| !c.is_empty())
        .or_else(|| charset(response.as_ref()))
        .filter(|l| encoding_rs::Encoding::for_label(l.as_bytes()).is_some());
    let ascii = label.as_ref().and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())).is_none_or(|e| e.is_ascii_compatible());
    let [essence, blob_type] = [essence, &blob_type].map(|t| v8::String::new(scope, t).map_or_else(|| v8::undefined(scope).into(), Into::into));
    let label_value: v8::Local<'_, v8::Value> = match label.and_then(|l| v8::String::new(scope, &l)) {
        Some(l) => l.into(),
        None => v8::null(scope).into(),
    };
    let items = [essence, v8::Boolean::new(scope, is_xml).into(), label_value, v8::Boolean::new(scope, document).into(), v8::Boolean::new(scope, ascii).into(), blob_type];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.xhrSend(state, uploadListened) -> the open() this send is of (its count, which `xhrCurrent` checks against), or
// -1 where the request is not OPENED or is sent already (InvalidStateError): the send flag set, and its upload listener as
// `uploadListened` says (there is a body, and the upload object had listeners), of an asynchronous one.
fn send_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(-1) };
    let mut s = s.borrow_mut();
    if s.ready != OPENED || s.send {
        return rv.set_int32(-1);
    }
    s.send = true;
    s.upload_listened = !s.synchronous && args.get(1).is_true();
    s.referrer = crate::fetch_request::client_referrer(scope);
    rv.set_double(f64::from(s.generation));
}

// __dom.xhrCurrent(state, generation) -> whether the send of the open() counted `generation` is still the request's: not
// terminated, nor the request opened again — from a handler of its own events too, after which it fires none.
fn current_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let generation = args.get(1).uint32_value(scope);
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let s = s.borrow();
    rv.set_bool(!s.aborted && generation == Some(s.generation));
}

// __dom.xhrInFlight(state) -> whether abort() runs the request error steps: OPENED with the send flag set,
// HEADERS_RECEIVED or LOADING (before the send flag it changes no state: send-data-unexpected-tostring).
fn in_flight_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let s = s.borrow();
    rv.set_bool((s.ready == OPENED && s.send) || s.ready == HEADERS_RECEIVED || s.ready == LOADING);
}

// __dom.xhrTerminate(state) — the request error steps' state, with no events: a synchronous request's body cut short
// or timed out, the fetch terminated, DONE with the network error's response, its send flag unset and its upload
// complete (`xhrErrorSteps` the phase that fires them).
fn terminate_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return };
    let mut s = s.borrow_mut();
    s.aborted = true;
    s.done();
    s.upload_complete = true;
    s.clear_response();
}

// __dom.xhrLoadstarts(state) -> the phase of an asynchronous send()'s loadstarts (`xhrNext`): the request's, 0 of 0, and —
// where its handler leaves the send the request's — the upload's, 0 of the body's size, where there is one to send and its
// events are to fire. (…of a request to its own origin, where the page has got the upload object by then, whether or not
// anything listens there yet: Chrome 159, Firefox 162, where XHR's flag is set by the listeners as send() is called. To
// another origin the two part, Firefox as the text)
fn loadstarts_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    let mut s = s.borrow_mut();
    let mut ops = vec![Op::Fire(EV_LOADSTART, false, PROGRESS_START), Op::Current];
    if !s.upload_complete {
        if !s.upload_listener && to_own_origin(scope, &s) {
            ops.push(Op::AskUpload);
        }
        ops.extend([Op::UploadStart, Op::Current]);
    }
    rv.set_double(f64::from(s.begin(ops)));
}

// Whether the request is to its client's own origin.
fn to_own_origin(scope: &mut v8::PinScope<'_, '_>, s: &XhrState) -> bool {
    let cid = crate::dom::realm_id(scope);
    let url = ada_url::Url::parse(String::from_utf16_lossy(&s.url), None);
    url.is_ok_and(|url| crate::dom::dom(scope).arena.realm_state(cid).is_some_and(|client| client.location.origin() == url.origin()))
}

// __dom.xhrUploadGot(state): the page has got the upload object, as `NEXT_ASK_UPLOAD` asked.
fn upload_got_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(s) = state(scope, args.get(0)) {
        s.borrow_mut().upload_listener = true;
    }
}

// __dom.xhrRespond(state, ok, bodyArrived, bodyCut) -> the phase of the fetch's outcome (XHR "process response" and the
// events after it, `xhrNext`), or 0 for a synchronous request's network error — send()'s NetworkError, no events:
// - a network error (not `ok`): DONE, its response the network error's, at once; then the request error steps' events
//   for `error` (`error_steps`, each fired whatever a handler of one does — XHR "handle errors");
// - a response: the upload's progress, load and loadend where one is in progress (an asynchronous request's: the body
//   fully sent), the response's facts kept (`NEXT_RESPOND`), then — asynchronously — HEADERS_RECEIVED, LOADING where
//   bytes arrived (`bodyArrived`), progress; then a body the network cut short (`bodyCut`) the bindings' to end
//   (`NEXT_BODY_ERROR`: the request error steps, or send()'s NetworkError), else DONE, load and loadend.
fn respond_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (ok, arrived, cut) = (args.get(1).is_true(), args.get(2).is_true(), args.get(3).is_true());
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    let mut s = s.borrow_mut();
    let ops = if !ok {
        s.done();
        s.clear_response();
        if s.synchronous {
            s.upload_complete = true;
            return rv.set_int32(0);
        }
        error_steps(EV_ERROR)
    } else {
        let mut ops = head_steps(s.synchronous);
        if !s.synchronous {
            ops.extend(body_steps(arrived));
        }
        ops.extend(end_steps(cut));
        ops
    };
    rv.set_double(f64::from(s.begin(ops)));
}
// (…a synchronous request's upload complete with no events of it: no listener flag)
fn head_steps(synchronous: bool) -> Vec<Op> {
    let mut ops = vec![Op::UploadSent, Op::Current, Op::Respond];
    if !synchronous {
        ops.extend([Op::Ready(HEADERS_RECEIVED), Op::Fire(EV_READYSTATECHANGE, false, PROGRESS_NONE), Op::Current]);
    }
    ops
}
fn body_steps(arrived: bool) -> Vec<Op> {
    let mut ops = Vec::new();
    if arrived {
        ops.extend([Op::Ready(LOADING), Op::Fire(EV_READYSTATECHANGE, false, PROGRESS_NONE), Op::Current]);
    }
    ops.extend([Op::Fire(EV_PROGRESS, false, PROGRESS_RESPONSE), Op::Current]);
    ops
}
fn end_steps(cut: bool) -> Vec<Op> {
    if cut {
        return vec![Op::BodyError];
    }
    vec![
        Op::Ready(DONE),
        Op::Fire(EV_READYSTATECHANGE, false, PROGRESS_NONE),
        Op::CurrentDone,
        Op::Fire(EV_LOAD, false, PROGRESS_RESPONSE),
        Op::Fire(EV_LOADEND, false, PROGRESS_RESPONSE),
    ]
}

// …and of an asynchronous request's response that comes in parts, `xhrRespond`'s apart:
// __dom.xhrHead(state) -> the phase of its head;
// __dom.xhrPart(state, arrived) -> …of a part of its body, or, none having `arrived` at its end, its one progress;
// __dom.xhrEnd(state, cut) -> …of its end, or of its being cut short.
fn head_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    begin_steps(scope, &args, rv, head_steps(false));
}
fn part_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    begin_steps(scope, &args, rv, body_steps(args.get(1).is_true()));
}
fn end_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    begin_steps(scope, &args, rv, end_steps(args.get(1).is_true()));
}
fn begin_steps(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>, ops: Vec<Op>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    rv.set_double(f64::from(s.borrow_mut().begin(ops)));
}

// __dom.xhrErrorSteps(state, event) -> the phase of XHR's request error steps for `event` (EV_ABORT, EV_TIMEOUT,
// EV_ERROR): the fetch terminated, DONE with the network error's response at once — the DONE readystatechange's handler
// sees it (abort-during-loading) — then that readystatechange, the upload's `event` and loadend where one is still in
// progress as its handler leaves it (one that opened and sent again has its own), the request's `event` and loadend.
fn error_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let event = args.get(1).uint32_value(scope).filter(|e| matches!(*e, EV_ABORT | EV_TIMEOUT | EV_ERROR)).unwrap_or(EV_ABORT);
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    let mut s = s.borrow_mut();
    s.aborted = true;
    s.done();
    s.clear_response();
    let mut ops = error_steps(event);
    // (…a time-out told an upload the page has got by then alone, as `xhrLoadstarts` has it: Chrome, Firefox, which part
    // over the other two)
    if event == EV_TIMEOUT && !s.upload_complete && !s.upload_listener && to_own_origin(scope, &s) {
        ops.insert(1, Op::AskUpload);
    }
    rv.set_double(f64::from(s.begin(ops)));
}
// The request error steps' events for `event`, each fired whatever a handler of one does: the DONE readystatechange, the
// upload's `event` and loadend where one is still in progress as its handler leaves it, the request's `event` and loadend.
fn error_steps(event: u32) -> Vec<Op> {
    vec![
        Op::Fire(EV_READYSTATECHANGE, false, PROGRESS_NONE),
        Op::UploadCut(event),
        Op::Fire(event, false, PROGRESS_NONE),
        Op::Fire(EV_LOADEND, false, PROGRESS_NONE),
    ]
}

// __dom.xhrUploadSent(state) -> the phase of an upload sent before any response (a long poll's request, held once its
// body is in): its progress, load and loadend where one is in progress — a later abort fires it none.
fn upload_sent_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(0) };
    rv.set_double(f64::from(s.borrow_mut().begin(vec![Op::UploadSent])));
}

// __dom.xhrNext(state, phase) -> the phase's next step (`XhrState::next`).
fn next_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(1).uint32_value(scope).unwrap_or(0);
    let Some(s) = state(scope, args.get(0)) else { return rv.set_int32(NEXT_DONE) };
    rv.set_int32(s.borrow_mut().next(id));
}

// __dom.xhrUnsend(state) -> whether a DONE request went back to UNSENT, its response the network error's — abort()'s
// last step, unless an abort / loadend handler opened it again (open-during-abort).
fn unsend_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let mut s = s.borrow_mut();
    if s.ready != DONE {
        return rv.set_bool(false);
    }
    s.ready = UNSENT;
    s.clear_response();
    rv.set_bool(true);
}

// __dom.xhrSetTimeout(state, ms, inDocument) -> whether the timeout was set: not for a synchronous request from a
// document once opened (InvalidAccessError).
fn set_timeout_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ms = args.get(1).uint32_value(scope).unwrap_or(0);
    let in_document = args.get(2).is_true();
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let mut s = s.borrow_mut();
    if s.synchronous && in_document && s.ready != UNSENT {
        return rv.set_bool(false);
    }
    s.timeout = ms;
    rv.set_bool(true);
}

// __dom.xhrSetWithCredentials(state, on) -> whether it was set: only while UNSENT or OPENED with the send flag unset
// (InvalidStateError) — loadstart-and-state sets it during loadstart.
fn set_with_credentials_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let on = args.get(1).is_true();
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let mut s = s.borrow_mut();
    if (s.ready != UNSENT && s.ready != OPENED) || s.send {
        return rv.set_bool(false);
    }
    s.with_credentials = on;
    rv.set_bool(true);
}

// __dom.xhrSetResponseType(state, type, inDocument) -> 0 where it was set — or ignored: 'document' where the global is
// no Window, which has no document response — 1 once the response is LOADING or DONE (InvalidStateError), 2 for a
// synchronous request from a document (InvalidAccessError).
fn set_response_type_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let name = args.get(1).to_rust_string_lossy(scope);
    let in_document = args.get(2).is_true();
    let Some(s) = state(scope, args.get(0)) else { return rv.set_uint32(0) };
    let Some(kind) = RESPONSE_TYPES.iter().position(|t| *t == name) else { return rv.set_uint32(0) };
    if name == "document" && !in_document {
        return rv.set_uint32(0);
    }
    let mut s = s.borrow_mut();
    if s.ready == LOADING || s.ready == DONE {
        return rv.set_uint32(1);
    }
    if in_document && s.synchronous {
        return rv.set_uint32(2);
    }
    s.response_type = kind;
    rv.set_uint32(0);
}

// __dom.xhrOverrideMimeType(state, mime) -> whether the override MIME type was set (XHR `overrideMimeType()`): `mime`
// parsed — application/octet-stream for one that does not parse, a `charset` of it dropped with it — the final MIME
// type and its charset, given, the final encoding's (`final_op`); not once the response is LOADING or DONE
// (InvalidStateError). It survives open().
fn override_mime_type_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mime = args.get(1).to_rust_string_lossy(scope);
    let Some(s) = state(scope, args.get(0)) else { return rv.set_bool(false) };
    let mut s = s.borrow_mut();
    if s.ready == LOADING || s.ready == DONE {
        return rv.set_bool(false);
    }
    s.override_mime = Some(override_mime(&mime));
    rv.set_bool(true);
}
// …`mime` parsed so.
fn override_mime(mime: &str) -> crate::mime::MimeType {
    crate::mime::parse(mime).unwrap_or_else(|| crate::mime::MimeType { essence: "application/octet-stream".to_owned(), parameters: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(s: &mut XhrState, id: u32) -> Vec<i32> {
        std::iter::from_fn(|| Some(s.next(id)).filter(|&n| n != NEXT_DONE)).collect()
    }
    const fn ev(ty: u32, upload: bool, progress: u32) -> i32 {
        (ty << 8 | (upload as u32) << 4 | progress) as i32
    }

    // An asynchronous request with an upload: the upload's three, the response's facts, HEADERS_RECEIVED, LOADING,
    // progress, DONE, load, loadend; its state DONE at the end.
    #[test]
    fn a_response_runs_its_events_in_order() {
        let mut s = XhrState { ready: OPENED, send: true, upload_listener: true, ..Default::default() };
        let id = s.begin(vec![Op::UploadSent, Op::Current, Op::Respond, Op::Ready(HEADERS_RECEIVED), Op::Fire(EV_READYSTATECHANGE, false, 0), Op::Current, Op::Ready(DONE), Op::Fire(EV_READYSTATECHANGE, false, 0), Op::CurrentDone, Op::Fire(EV_LOAD, false, PROGRESS_RESPONSE)]);
        assert_eq!(steps(&mut s, id), vec![
            ev(EV_PROGRESS, true, PROGRESS_UPLOAD_SENT),
            ev(EV_LOAD, true, PROGRESS_UPLOAD_SENT),
            ev(EV_LOADEND, true, PROGRESS_UPLOAD_SENT),
            NEXT_RESPOND,
            ev(EV_READYSTATECHANGE, false, 0),
            ev(EV_READYSTATECHANGE, false, 0),
            ev(EV_LOAD, false, PROGRESS_RESPONSE),
        ]);
        assert_eq!((s.ready, s.send), (DONE, false));
        assert!(s.plans.is_empty());
    }

    // A handler that opens the request again ends the phase at its next check; the request error steps fire all of
    // theirs, an upload's only where one is still in progress.
    #[test]
    fn a_stale_send_ends_its_phase() {
        let mut s = XhrState { ready: OPENED, send: true, ..Default::default() };
        let id = s.begin(vec![Op::Fire(EV_LOADSTART, false, PROGRESS_START), Op::Current, Op::Fire(EV_LOADSTART, true, PROGRESS_UPLOAD_START)]);
        assert_eq!(s.next(id), ev(EV_LOADSTART, false, PROGRESS_START));
        s.generation += 1;
        assert_eq!(s.next(id), NEXT_DONE);
        let id = s.begin(vec![Op::Fire(EV_READYSTATECHANGE, false, 0), Op::UploadCut(EV_ABORT), Op::Fire(EV_ABORT, false, 0)]);
        assert_eq!(steps(&mut s, id), vec![ev(EV_READYSTATECHANGE, false, 0), ev(EV_ABORT, false, 0)]);
    }

    // overrideMimeType's argument parsed: application/octet-stream with no parameter for one that does
    // not parse (a `charset` on it dropped).
    #[test]
    fn an_override_mime_type_is_parsed_and_falls_back_to_octet_stream() {
        let parsed = |mime| crate::mime::serialize(&override_mime(mime));
        assert_eq!(parsed("Text/HTML;Charset=\"Shift_JIS\""), "text/html;charset=Shift_JIS");
        assert_eq!(parsed("text/plain"), "text/plain");
        assert_eq!(parsed("bogus;charset=utf-8"), "application/octet-stream");
    }
}
