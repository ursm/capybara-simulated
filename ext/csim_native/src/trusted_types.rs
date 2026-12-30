// Trusted Types (https://w3c.github.io/trusted-types/dist/spec/): what a Content Security Policy's
// `require-trusted-types-for` and `trusted-types` make of the strings a page hands the APIs that turn one to markup, a
// script or a script's URL — an injection sink. The interfaces and the default policy's callbacks are the bindings'
// (trusted-types.js); here are which sinks an attribute is, what a policy says (csp.rs), the script text of each script
// element, and the strings `eval` and `Function` compile.
//
// None of it is asked of a page no policy of whose isolate requires it: the first that does turns the isolate's realms to
// asking (`note`), each by a word its bindings read with no call (`GEN_TRUSTED_TYPES`), and gives the arena the script
// texts (`RealmArena::script_texts`), which tells the engine — until the last such document is gone (`trusted_types_over`).

use crate::dom::{call_host_step, dom, nid_arg, realm, realm_id, register, NodeId, NodeKind, RealmArena, GEN_TRUSTED_TYPES};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "trustedTypesRequired", required_op);
    register(scope, ns, "trustedTypesMismatch", mismatch_op);
    register(scope, ns, "trustedTypePolicyBlocked", policy_blocked_op);
    register(scope, ns, "trustedAttribute", attribute_op);
    register(scope, ns, "trustedScriptObject", script_object_op);
    register(scope, ns, "trustedScriptRead", script_read_op);
    register(scope, ns, "setScriptText", set_script_text_op);
}

// Realm `cid`'s CSP list has come to be another: where it is the isolate's first to require Trusted Types, every realm's
// sinks ask from now on — a node of its document's another realm's code may write — and the scripts there are have the
// text they have, where the parser or a sink of their own gave it them (`SCRIPT_OWN_TEXT`): one Text at most, where more
// are other nodes' doing, a script of no text of its own then.
pub(crate) fn note(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    if arena.script_texts.is_some() || !arena.csp.requires_trusted_types(true) {
        return;
    }
    arena.sinks_ask(cid, true);
    let scripts = arena.nodes_where(|n| crate::attributes::is_script(n) && n.script_flags & crate::script::SCRIPT_OWN_TEXT != 0);
    let whole = |id: &NodeId| arena.get(*id).is_some_and(|n| n.children.len() <= 1);
    arena.script_texts = Some(scripts.into_iter().filter(whole).map(|id| (id, arena.child_text(id))).collect());
}

// ── An attribute as a sink ──

const HTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";
const XLINK: &str = "http://www.w3.org/1999/xlink";

// "Get Trusted Type data for attribute": the type the attribute `name`, of namespace `attr_ns`, of an element `local` of
// `ns` takes, and the sink it is; none where it is none.
// (…an event handler content attribute's those of any element of the three, a body's or frameset's forwarded ones too:
// WPT `set-event-handlers-content-attributes.tentative.html`, Firefox 162; Chrome 159 has `onreadystatechange` among them,
// which no element has)
fn sink_of(ns: &str, local: &str, name: &str, attr_ns: Option<&str>) -> Option<(&'static str, String)> {
    let html = ns == HTML;
    match (attr_ns, local, name) {
        (None, "iframe", "srcdoc") if html => return Some(("TrustedHTML", "HTMLIFrameElement srcdoc".to_owned())),
        (None, "script", "src") if html => return Some(("TrustedScriptURL", "HTMLScriptElement src".to_owned())),
        (None | Some(XLINK), "script", "href") if ns == SVG => return Some(("TrustedScriptURL", "SVGScriptElement href".to_owned())),
        _ => {}
    }
    let handler = attr_ns.is_none() && matches!(ns, HTML | SVG | MATHML) && crate::event_handlers::is_handler_name(name);
    handler.then(|| ("TrustedScript", format!("Element {name}")))
}

// __dom.trustedAttribute(ns, localName, name, attrNs) -> `[type, sink]` (`sink_of`), or null.
fn attribute_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [ns, local, name] = [0, 1, 2].map(|i| args.get(i).to_rust_string_lossy(scope));
    let attr_ns = args.get(3).is_string().then(|| args.get(3).to_rust_string_lossy(scope));
    rv.set_null();
    if let Some((ty, sink)) = sink_of(&ns, &local, &name, attr_ns.as_deref()) {
        let items = [crate::subresource_obtain::text(scope, ty), crate::subresource_obtain::text(scope, &sink)];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    }
}

// ── What the policies say ──

// __dom.trustedTypesRequired(nid) -> the realm of the node's document, the calling one for no node, where its CSP list
// requires Trusted Types of a sink (a report-only policy's too), else undefined.
fn required_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = match nid_arg(scope, &args, 0) {
        Some(id) => dom(scope).arena.get(id).map(|n| n.realm),
        None => Some(realm_id(scope)),
    };
    let requires = |s: &crate::dom::RealmState| s.csp.requires_trusted_types(true);
    if let Some(cid) = cid.filter(|&cid| dom(scope).arena.realm_state(cid).is_some_and(requires)) {
        rv.set_int32(cid);
    }
}

// __dom.trustedTypesMismatch(sink, source) -> whether the calling realm's CSP list blocks the string `source` at `sink`
// ("should sink type mismatch violation be blocked"), its violations reported.
fn mismatch_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (sink, source) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    rv.set_bool(mismatch_blocked(scope, cid, &sink, &source));
}

// __dom.trustedTypePolicyBlocked(name, duplicate) -> whether the calling realm's CSP list blocks a policy of that name
// ("should Trusted Type policy creation be blocked"), `duplicate` where it has made one already; its violations reported.
fn policy_blocked_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if realm(scope, cid).csp.is_empty() {
        return rv.set_bool(false);
    }
    let name = args.get(0).to_rust_string_lossy(scope);
    let blocked = realm(scope, cid).csp.trusted_type_policy_blocked(&name, args.get(1).is_true());
    crate::csp::flush(scope, cid);
    rv.set_bool(blocked);
}

// What the default policy of a realm makes of a string at a TrustedScript sink ("process value with a default policy").
enum Processed {
    Script(Vec<u16>),
    // …nothing: there is none, it has no `createScript`, or that returned null or undefined
    Nothing,
    // …and one it threw for, the exception taken: none of what asks here — a script prepared, a string compiled, a
    // navigation — hands it on
    Threw,
}
fn process(scope: &mut v8::PinScope<'_, '_>, cid: i32, input: &[u16], sink: &str) -> Processed {
    v8::tc_scope!(let tc, scope);
    let input = crate::dom::utf16_value(tc, input);
    let sink = crate::subresource_obtain::text(tc, sink);
    let cid = v8::Integer::new(tc, cid).into();
    match call_host_step(tc, "trustedScript", &[cid, input, sink]) {
        None => Processed::Threw,
        Some(answer) if answer.is_string() => Processed::Script(crate::dom::utf16_arg(tc, answer)),
        Some(_) => Processed::Nothing,
    }
}
fn mismatch_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, sink: &str, source: &str) -> bool {
    let blocked = realm(scope, cid).csp.sink_mismatch_blocked(sink, source);
    crate::csp::flush(scope, cid);
    blocked
}
// "Get Trusted Type compliant string" of `input`, a string, at the TrustedScript sink `sink` of realm `cid`, which requires
// Trusted Types: none where it throws.
fn compliant_script(scope: &mut v8::PinScope<'_, '_>, cid: i32, input: &[u16], sink: &str) -> Option<Vec<u16>> {
    match process(scope, cid, input, sink) {
        Processed::Script(text) => Some(text),
        Processed::Threw => None,
        Processed::Nothing => (!mismatch_blocked(scope, cid, sink, &String::from_utf16_lossy(input))).then(|| input.to_vec()),
    }
}

// `require-trusted-types-for`'s pre-navigation check (§4.2.1.1) of a navigation realm `source`'s document begins to the
// `javascript:` URL `url`: the URL the default policy made of it, `url` itself where none requires Trusted Types — or where
// only a report-only policy does and the default one refused it, its violation reported — or none where it is blocked.
// (…a default policy that throws a violation too, as Firefox 162 has it; Chrome 159 reports none. One of a frame the parser
// made, as its `src` has it (`parsed`), is no default policy's to pass: neither engine runs it, whatever the policy answers,
// Firefox reporting the violation)
pub(crate) fn navigation_url(scope: &mut v8::PinScope<'_, '_>, source: i32, url: &str, parsed: bool) -> Option<String> {
    const SCHEME: &str = "javascript:";
    let script = url.strip_prefix(SCHEME).filter(|_| realm(scope, source).csp.requires_trusted_types(true));
    let Some(script) = script else { return Some(url.to_owned()) };
    let processed = if parsed { Processed::Nothing } else { process(scope, source, &script.encode_utf16().collect::<Vec<u16>>(), "Location href") };
    let made = match processed {
        Processed::Script(text) => ada_url::Url::parse(format!("{SCHEME}{}", String::from_utf16_lossy(&text)), None).ok().map(|u| u.href().to_owned()),
        Processed::Nothing | Processed::Threw => None,
    };
    made.or_else(|| (!mismatch_blocked(scope, source, "Location href", script)).then(|| url.to_owned()))
}

// ── A script element's script text (§4.1.2) ──

impl RealmArena {
    // Whether the sinks of every realm there is ask the engine from now on, realm `cid` entered again after.
    fn sinks_ask(&mut self, cid: i32, ask: bool) {
        for known in self.known_realms() {
            self.enter(known).generations.set(GEN_TRUSTED_TYPES, ask.into());
        }
        self.enter(cid);
    }
    // A realm is gone, or begun anew: where none left requires Trusted Types, nothing is asked any more.
    pub(crate) fn trusted_types_over(&mut self) {
        if self.script_texts.is_some() && !self.realm_states_mut().any(|s| s.csp.requires_trusted_types(true)) {
            self.script_texts = None;
            self.sinks_ask(self.cur, false);
        }
    }
    // The text the script `id` runs, as its sinks last left it — its child text where no isolate's realm requires Trusted
    // Types.
    pub(crate) fn script_text(&self, id: NodeId) -> Vec<u16> {
        match &self.script_texts {
            None => self.child_text(id),
            Some(texts) => texts.get(&id).cloned().unwrap_or_default(),
        }
    }
    pub(crate) fn has_script_text(&self, id: NodeId) -> bool {
        match &self.script_texts {
            None => self.get(id).is_some_and(|n| n.children.iter().any(|&c| self.get(c).is_some_and(|t| t.kind == NodeKind::Text && !t.data.is_empty()))),
            Some(texts) => texts.get(&id).is_some_and(|t| !t.is_empty()),
        }
    }
    // The parser put `text` at the end of `parent`: a script's own text, which its child text is as long as no one else
    // changes that.
    pub(crate) fn parser_wrote(&mut self, parent: NodeId, text: impl FnOnce() -> Vec<u16>) {
        if self.script_texts.is_some() && self.get(parent).is_some_and(crate::attributes::is_script) {
            self.script_texts.get_or_insert_default().entry(parent).or_default().extend(text());
        }
    }
    fn set_script_text(&mut self, id: NodeId, text: Vec<u16>) {
        if let Some(texts) = &mut self.script_texts {
            texts.insert(id, text);
        }
    }
}

// __dom.setScriptText(nid, text): the script element's script text set, by a sink of its own (`text`, `textContent`,
// `innerText`), which has yet to give it that as its child text.
fn set_script_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let arena = &mut dom(scope).arena;
    if let Some(n) = arena.get_mut_quietly(id) {
        n.script_flags |= crate::script::SCRIPT_OWN_TEXT;
    }
    if arena.script_texts.is_some() {
        let text = crate::dom::utf16_arg(scope, args.get(1));
        dom(scope).arena.set_script_text(id, text);
    }
}

// "Prepare the script text" of the script element `id`, about to be prepared (HTML "prepare the script element"): its
// child text, where a sink of its own did not give it that, run through the default policy. False where that threw, which
// prepares it no further.
pub(crate) fn prepare_script_text(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> bool {
    let arena = &mut dom(scope).arena;
    if arena.script_texts.is_none() {
        return true;
    }
    let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return true };
    let (cid, sink) = (n.realm, if n.is_html() { "HTMLScriptElement text" } else { "SVGScriptElement text" });
    let text = arena.child_text(id);
    if text == arena.script_text(id) {
        return true;
    }
    let required = arena.realm_state(cid).is_some_and(|s| s.csp.requires_trusted_types(true));
    let compliant = if required { compliant_script(scope, cid, &text, sink) } else { Some(text) };
    let ran = compliant.is_some();
    if let Some(text) = compliant {
        dom(scope).arena.set_script_text(id, text);
    }
    ran
}

// ── A TrustedScript, as `eval` and `Function` take one ──

unsafe extern "C" {
    fn csim_set_code_like(template: *const v8::ObjectTemplate);
}

// What marks an object as a TrustedScript's (its internal field 0), its text beside it: what src/v8_shim.cc knows one by.
#[unsafe(no_mangle)]
static CSIM_TRUSTED_SCRIPT: u8 = 0;

// __dom.trustedScriptObject(text) -> a new object V8 takes as code (`ObjectTemplate::SetCodeLike`): the bindings' to make a
// TrustedScript of.
fn script_object_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let kept = dom(scope).trusted_script_template.clone();
    let template = match kept {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::ObjectTemplate::new(scope);
            t.set_internal_field_count(2);
            // SAFETY: the shim sets a flag of the template it is handed, a live one.
            unsafe { csim_set_code_like(&*t) };
            dom(scope).trusted_script_template = Some(v8::Global::new(scope, t));
            t
        }
    };
    let Some(object) = template.new_instance(scope) else { return };
    let brand = v8::External::new(scope, std::ptr::addr_of!(CSIM_TRUSTED_SCRIPT) as *mut std::ffi::c_void);
    object.set_internal_field(0, brand.into());
    object.set_internal_field(1, args.get(0).into());
    rv.set(object.into());
}

// The TrustedScripts last converted to a string by their own `toString()`, a page's document requiring Trusted Types: what
// tells the arguments of a `Function` V8 found to be code from ones whose `toString` the page replaced ("isTrusted":
// `Function(p, …, body)` compiles what each argument converted to, which is to be its own text). As many as a function
// is likely to have parameters.
const READS: usize = 256;

// __dom.trustedScriptRead(text)
fn script_read_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if dom(scope).arena.script_texts.is_none() {
        return;
    }
    let text = crate::dom::utf16_arg(scope, args.get(0));
    let reads = &mut dom(scope).trusted_script_reads;
    if reads.len() == READS {
        reads.pop_front();
    }
    reads.push_back(text);
}

// The parts of the text V8 compiles for `Function(p1, …, body)`: `(function anonymous(p1,…\n) {\nbody\n})`, whose function
// ECMA-262 has with no parentheses round it ("sourceText"). None for any other text, an `eval`'s.
fn function_text(code: &[u16]) -> Option<&[u16]> {
    const KINDS: [&str; 4] = ["function anonymous(", "function* anonymous(", "async function anonymous(", "async function* anonymous("];
    let inner = code.strip_prefix(&[u16::from(b'(')])?.strip_suffix(&[u16::from(b')')])?;
    let starts = |kind: &&str| inner.len() > kind.len() && inner.iter().zip(kind.bytes()).all(|(&u, b)| u == u16::from(b));
    KINDS.iter().any(starts).then_some(inner)
}
// Whether the function text `code` is that of the texts `reads` ends with: the last its body, those before it its
// parameters.
fn made_of(code: &[u16], reads: &std::collections::VecDeque<Vec<u16>>) -> bool {
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let Some(params) = reads.back().and_then(|body| code.strip_suffix(&*[units("\n) {\n"), body.clone(), units("\n}")].concat())) else { return false };
    let Some(open) = params.iter().position(|&u| u == u16::from(b'(')) else { return false };
    let mut left = &params[open + 1..];
    if left.is_empty() {
        return true;
    }
    for param in reads.iter().rev().skip(1) {
        let Some(rest) = left.strip_suffix(&**param) else { return false };
        match rest.split_last() {
            None => return true,
            Some((&comma, rest)) if comma == u16::from(b',') => left = rest,
            Some(_) => return false,
        }
    }
    false
}

// Whether realm `cid`'s CSP list blocks compiling `code` (CSP "EnsureCSPDoesNotBlockStringCompilation"), its Trusted Types'
// part first: a text no TrustedScript gave is the default policy's to leave as it is, or it is not compiled — `kind` what
// it is of (`COMPILES_TRUSTED_SCRIPT`…).
pub(crate) fn compilation_blocked(scope: &mut v8::PinScope<'_, '_>, cid: i32, code: &[u16], kind: u32) -> bool {
    if kind != crate::csp::COMPILES_TRUSTED_SCRIPT && realm(scope, cid).csp.requires_trusted_types(true) {
        let function = function_text(code);
        let reads = std::mem::take(&mut dom(scope).trusted_script_reads);
        if kind != crate::csp::COMPILES_TRUSTED_ARGUMENTS || function.is_none_or(|f| !made_of(f, &reads)) {
            let (text, sink) = function.map_or((code, "eval"), |f| (f, "Function"));
            if compliant_script(scope, cid, text, sink).as_deref() != Some(text) {
                return true;
            }
        }
    }
    let code = String::from_utf16_lossy(code);
    let blocked = realm(scope, cid).csp.compilation_blocked(&code, false);
    crate::csp::flush(scope, cid);
    blocked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attribute_is_a_sink_by_its_element_and_its_namespace() {
        let of = |ns, local, name, attr_ns| sink_of(ns, local, name, attr_ns).map(|(ty, sink)| format!("{ty}|{sink}"));
        assert_eq!(of(HTML, "div", "onclick", None).as_deref(), Some("TrustedScript|Element onclick"));
        assert_eq!(of(HTML, "div", "onclick", Some("x")), None);
        assert_eq!(of("x", "div", "onclick", None), None);
        assert_eq!(of(HTML, "script", "href", None), None);
        assert_eq!(of(SVG, "script", "href", Some(XLINK)).as_deref(), Some("TrustedScriptURL|SVGScriptElement href"));
        assert_eq!(of(HTML, "iframe", "srcdoc", None).as_deref(), Some("TrustedHTML|HTMLIFrameElement srcdoc"));
        assert_eq!(of(HTML, "div", "onclock", None), None);
    }

    #[test]
    fn a_function_is_made_of_the_texts_its_arguments_were() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let reads = |list: &[&str]| list.iter().map(|s| units(s)).collect();
        let code = units("(function anonymous(a,b = 1\n) {\nreturn a\n})");
        let function = function_text(&code).unwrap();
        assert!(made_of(function, &reads(&["before", "a", "b = 1", "return a"])));
        assert!(!made_of(function, &reads(&["b = 1", "return a"])));
        assert!(!made_of(function, &reads(&["a", "b = 1", "return  a"])));
        assert!(!made_of(function, &reads(&[])));
        let plain = units("(async function* anonymous(\n) {\nreturn a\n})");
        assert!(made_of(function_text(&plain).unwrap(), &reads(&["return a"])));
        assert_eq!(function_text(&units("function anonymous(\n) {\n\n}")), None);
    }
}
