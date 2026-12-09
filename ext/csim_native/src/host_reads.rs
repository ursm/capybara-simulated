// What the driver reads of an element for Capybara — `node[name]` (`hostAttribute`), `node.value` (`hostValue`) and a
// trace's short description of it (`hostDescribe`) — off the arena: the IDL attribute the element's own interface has
// of that name where Capybara's other drivers read one (a link's `href` resolved, a list's `start` a number, a control's
// `checked` its checkedness), else its content attribute. Never through a member of a prototype a page may replace — a
// page that redefines `HTMLInputElement.prototype.value` changes what its own scripts read, not what the test sees.
// What only the bindings hold is theirs (`undefined`): a ValidityState object, the rendered text, an image's rendered
// size, a file input's files, a `<base>`'s own resolution. (The members a custom element's author defines the bindings
// read before asking: its interface its author's, which is what any driver of a browser reads there too.)

use crate::dom::{realm_id, NodeData, NodeId, NodeKind, RealmArena, STATE_CUSTOM, STATE_XML_DOCUMENT};
use crate::reflect::{LONG, LONG_NON_NEGATIVE, UNSIGNED, UNSIGNED_POSITIVE, UNSIGNED_RANGE};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "hostAttribute", host_attribute, context_id);
    crate::dom::register(scope, ns, "hostValue", host_value, context_id);
    crate::dom::register(scope, ns, "hostDescribe", host_describe, context_id);
}

// The HTML elements whose interface has the member, by the member's name: a URL's `href` and `src` (a `<base>`'s `href`
// the bindings'), the `disabled` that reflects the content attribute (a `<style>`'s its sheet's), and the constraint
// validation API's `validationMessage`.
const HREF: [&str; 3] = ["a", "area", "link"];
const SRC: [&str; 10] = ["audio", "embed", "frame", "iframe", "img", "input", "script", "source", "track", "video"];
const DISABLED: [&str; 8] = ["button", "fieldset", "input", "link", "optgroup", "option", "select", "textarea"];
const VALIDATED: [&str; 7] = ["button", "fieldset", "input", "object", "output", "select", "textarea"];
// …and the `value` IDL attribute — any other element's `value` its content attribute, as Selenium's atom falls back to
// it where the property is undefined.
const VALUED: [&str; 11] = ["button", "data", "input", "li", "meter", "option", "output", "param", "progress", "select", "textarea"];
// …and the numeric IDL attributes read as the number they reflect (Selenium's `getProperty`: `find('ol')['start']` is
// 5, not "5") where their content attribute is there — each by its element, its content attribute's name and its IDL
// attribute's (either names it: the IDL attribute's as it is, the content attribute's as an attribute's name matches,
// ASCII case-insensitively for an HTML element of an HTML document) and how it reflects it: its kind, default, minimum
// and maximum (reflect.rs). An `<img>`'s `width` and `height` are its rendered size, the bindings'.
const NUMBERS: [(&str, &str, &str, u32, f64, f64, f64); 14] = [
    ("ol", "start", "start", LONG, 1.0, 0.0, 0.0),
    ("li", "value", "value", LONG, 0.0, 0.0, 0.0),
    ("td", "colspan", "colSpan", UNSIGNED_RANGE, 1.0, 1.0, 1000.0),
    ("td", "rowspan", "rowSpan", UNSIGNED_RANGE, 1.0, 0.0, 65534.0),
    ("th", "colspan", "colSpan", UNSIGNED_RANGE, 1.0, 1.0, 1000.0),
    ("th", "rowspan", "rowSpan", UNSIGNED_RANGE, 1.0, 0.0, 65534.0),
    ("input", "maxlength", "maxLength", LONG_NON_NEGATIVE, -1.0, 0.0, 0.0),
    ("input", "minlength", "minLength", LONG_NON_NEGATIVE, -1.0, 0.0, 0.0),
    ("input", "size", "size", UNSIGNED_POSITIVE, 20.0, 0.0, 0.0),
    ("textarea", "cols", "cols", UNSIGNED_POSITIVE, 20.0, 0.0, 0.0),
    ("textarea", "rows", "rows", UNSIGNED_POSITIVE, 2.0, 0.0, 0.0),
    ("textarea", "maxlength", "maxLength", LONG_NON_NEGATIVE, -1.0, 0.0, 0.0),
    ("textarea", "minlength", "minLength", LONG_NON_NEGATIVE, -1.0, 0.0, 0.0),
    ("select", "size", "size", UNSIGNED, 0.0, 0.0, 0.0),
];
const IMAGE_SIZES: [&str; 2] = ["width", "height"];

// An answer: a string (as code units or text), a number, a boolean, null — the content attribute of a qualified name, to
// be read — or none of the engine's, the bindings' to read.
enum Answer {
    Text(crate::dom::Text),
    Number(f64),
    Bool(bool),
    Null,
    Content(String),
    Bindings,
}

impl Answer {
    fn units(units: Vec<u16>) -> Answer {
        Answer::Text(crate::dom::Text::Units(units))
    }
    fn text(text: &str) -> Answer {
        Answer::Text(crate::dom::Text::Utf8(text.to_owned()))
    }
    fn set(self, scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>) {
        match self {
            Answer::Text(t) => rv.set(t.value(scope)),
            Answer::Number(n) => rv.set_double(n),
            Answer::Bool(b) => rv.set_bool(b),
            Answer::Null | Answer::Content(_) => rv.set_null(),
            Answer::Bindings => rv.set_undefined(),
        }
    }
}

// The element `value` is the object of — and the realm whose arena holds it (the caller's where that realm is gone).
fn element_of(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Option<(NodeId, i32)> {
    let id = crate::node_handle::nid_of(scope, args.get(0))?;
    let caller = realm_id(scope, args);
    let d = crate::dom::dom(scope);
    let cid = d.arena.get(id)?.realm;
    Some((id, if d.arena.enter_known(cid).is_some() { cid } else { caller }))
}

// __dom.hostAttribute(node, name, platform) -> Capybara's `node[name]` (`attribute`), undefined where it is the
// bindings' to read — what the author of a custom element made of the member first (`author_member`, `platform` its
// interface's prototype).
fn host_attribute(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some((id, cid)) = element_of(scope, &args) else { return };
    // (…`checked` and `disabled` booleans, as the engine answers them)
    let name = args.get(1).to_rust_string_lossy(scope);
    let custom = custom(scope, cid, id);
    if custom && author_member(scope, args.get(0), args.get(1), args.get(2), &mut rv, matches!(&*name, "checked" | "disabled")) {
        return;
    }
    // (…a URL resolved against the node document's base URL, which the node's handle names)
    let doc = crate::dom::node_document(scope, id);
    let answer = match attribute(crate::dom::dom(scope), cid, id, doc, &name) {
        Answer::Content(qualified) => crate::attributes::attribute_by_qname(scope, id, qualified).map_or(Answer::Null, Answer::Text),
        answer => answer,
    };
    answer.set(scope, &mut rv);
}

fn attribute(d: &mut crate::dom::Dom, cid: i32, id: NodeId, doc: Option<NodeId>, name: &str) -> Answer {
    let engine = d.styles.get(&cid);
    let arena: &mut RealmArena = d.arena.enter(cid);
    let Some(n) = arena.get(id) else { return Answer::Null };
    let html = |tags: &[&str]| n.is_html() && tags.contains(&&*n.local_name);
    match name {
        "innerText" => return Answer::Bindings,
        "innerHTML" | "outerHTML" => return if n.kind == NodeKind::Element { Answer::Bindings } else { Answer::Null },
        "validity" => return if html(&VALIDATED) { Answer::Bindings } else { Answer::Null },
        "validationMessage" => return if html(&VALIDATED) { Answer::units(arena.validation_message(id)) } else { Answer::text("") },
        "textContent" => {
            return match n.kind {
                NodeKind::Document | NodeKind::Other => Answer::Null,
                NodeKind::Element | NodeKind::Fragment => Answer::units(arena.text_content(id)),
                _ => Answer::units(n.data.clone()),
            };
        }
        "checked" => return Answer::Bool(n.is_html_named("input") && arena.checkedness(n)),
        "disabled" if n.is_html_named("style") => return Answer::Bool(arena.owner_sheet_disabled(id)),
        "disabled" => return Answer::Bool(html(&DISABLED) && n.plain_attr("disabled").is_some()),
        "value" if html(&VALUED) => return idl_value(arena, engine, id, n).unwrap_or(Answer::Bindings),
        "href" if n.is_html_named("base") => return Answer::Bindings,
        "href" | "src" if html(if name == "href" { &HREF } else { &SRC }) => {
            let Some(value) = n.plain_attr(name).map(str::to_owned) else { return Answer::text("") };
            let parsed = doc.and_then(|doc| arena.parse_document_url(doc, &value));
            return Answer::text(parsed.as_ref().map_or(&*value, |u| u.href()));
        }
        _ => {}
    }
    // (…the content attribute's name, which an HTML element of an HTML document matches ASCII case-insensitively)
    let xml = doc.and_then(|d| arena.get(d)).is_some_and(|d| d.state & STATE_XML_DOCUMENT != 0);
    let content = if n.is_html() && !xml { name.to_ascii_lowercase() } else { name.to_owned() };
    if n.is_html_named("img") && IMAGE_SIZES.contains(&content.as_str()) && n.plain_attr(&content).is_some() {
        return Answer::Bindings;
    }
    let number = NUMBERS.iter().find(|&&(tag, attr, idl, ..)| n.is_html_named(tag) && (attr == content || idl == name));
    if let Some(&(_, attr, _, kind, default, min, max)) = number {
        if let Some(value) = n.plain_attr(attr) {
            return Answer::Number(crate::reflect::reflected(Some(value), kind, default, min, max));
        }
    }
    if n.kind != NodeKind::Element {
        return Answer::Null;
    }
    // (…an ARIA IDL attribute, `ariaExpanded`, its `aria-expanded` content attribute — ARIAMixin reflects them: Discourse's
    // `replies_button[:ariaExpanded]`)
    Answer::Content(match name.strip_prefix("aria").filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase())) {
        Some(rest) => format!("aria-{}{}", rest[..1].to_ascii_lowercase(), &rest[1..]),
        None => name.to_owned(),
    })
}

// The element's `value` IDL attribute, as its interface has it — an input's by its value mode (none for a file input's,
// whose files the bindings hold), a textarea's the value it edits, a select's its first selected option's, an option's
// its value, a meter's and a progress's their numbers, an output's its text, a `<li>`'s its reflected number, a button's
// or a data's its attribute — '' for an element with none.
fn idl_value(arena: &RealmArena, engine: Option<&crate::style::StyleEngine>, id: NodeId, n: &NodeData) -> Option<Answer> {
    if !n.is_html() {
        return Some(Answer::text(""));
    }
    let colour = |v: &str| crate::input_value::colour_value(engine, arena, v);
    Some(match &*n.local_name {
        "input" => Answer::Text(arena.input_value(n, n.input_type(), &colour)?),
        "textarea" => Answer::units(arena.relevant_value_with(n, &colour)),
        "select" => Answer::units(arena.selected_options(id, true).first().map(|&(_, o)| arena.option_value(o)).unwrap_or_default()),
        "option" => Answer::units(arena.option_value(id)),
        "meter" => Answer::Number(crate::reflect::meter_value_of(n, 0)),
        "progress" => Answer::Number(crate::reflect::progress_value_of(n, 0)),
        "output" => Answer::units(arena.text_content(id)),
        "li" => Answer::Number(crate::reflect::reflected(n.plain_attr("value"), LONG, 0.0, 0.0, 0.0)),
        "button" | "data" | "param" => Answer::units(n.plain_attr_units("value").unwrap_or_default()),
        _ => Answer::text(""),
    })
}

// __dom.hostValue(node, platform) -> Capybara's `node.value`, as its Selenium driver reads it — a custom element's
// author's `value` first (`author_member`) — a select's selected options' values (a list for a multiple one, the first
// or '' else), an input's or a textarea's value (undefined for a file input's, the bindings'), an output's text, any
// other element's `value` attribute or ''; null for no element.
fn host_value(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some((id, cid)) = element_of(scope, &args) else { return };
    if custom(scope, cid, id) {
        if let Some(name) = v8::String::new(scope, "value") {
            if author_member(scope, args.get(0), name.into(), args.get(1), &mut rv, false) {
                return;
            }
        }
    }
    let answer = {
        let d = crate::dom::dom(scope);
        let engine = d.styles.get(&cid);
        let arena: &RealmArena = d.arena.enter(cid);
        let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return };
        if n.is_html_named("select") && n.plain_attr("multiple").is_some() {
            Err(arena.selected_options(id, false).into_iter().map(|(_, o)| arena.option_value(o)).collect::<Vec<_>>())
        } else if n.is_html() && matches!(&*n.local_name, "input" | "textarea" | "select" | "output") {
            Ok(idl_value(arena, engine, id, n).unwrap_or(Answer::Bindings))
        } else {
            Ok(Answer::units(n.plain_attr_units("value").unwrap_or_default()))
        }
    };
    match answer {
        Ok(answer) => answer.set(scope, &mut rv),
        Err(values) => {
            let items: Vec<v8::Local<'_, v8::Value>> = values.iter().map(|v| crate::dom::utf16_value(scope, v)).collect();
            rv.set(v8::Array::new_with_elements(scope, &items).into());
        }
    }
}

// __dom.hostDescribe(node) -> what a trace's short form of an element takes off it, `[id, class]`: its `id` and the first
// of its classes (ASCII whitespace-separated) — so a node of ten utility classes does not drown the trace; null for no
// element.
fn host_describe(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some((id, cid)) = element_of(scope, &args) else { return };
    let arena: &RealmArena = crate::dom::dom(scope).arena.enter(cid);
    let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return };
    let class = n.plain_attr("class").and_then(|c| c.split_ascii_whitespace().next()).unwrap_or("").to_owned();
    let element_id = n.plain_attr("id").unwrap_or("").to_owned();
    let parts: Vec<v8::Local<'_, v8::Value>> = [element_id, class].iter().map(|s| v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)).collect();
    rv.set(v8::Array::new_with_elements(scope, &parts).into());
}

// Whether element `id` is a custom element — an HTML element of an author's definition, autonomous or customized
// built-in — whose author's members are read first.
fn custom(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    crate::dom::dom(scope).arena.enter(cid).get(id).is_some_and(|n| n.is_html() && n.state & STATE_CUSTOM != 0)
}
// What a custom element's author made of its member `name`, read as Selenium's atom reads a property, set as `rv` — a
// boolean where `boolean` — and whether there was one: none where the engine's answer stands instead — no such member
// of the author's (on the element itself, or on its class chain below `platform`, the prototype of the interface it is
// made with), a method, a member that reads null or undefined, or a getter that throws (its exception dropped: a read
// of the test's, not the page's). Deciding runs no page code — the chain is walked without a trap, and a page's Proxy
// on it ends the walk, as nothing of the author's that its traps would have to tell — only the author's getter runs.
fn author_member(
    scope: &mut v8::PinScope<'_, '_>,
    element: v8::Local<'_, v8::Value>,
    name: v8::Local<'_, v8::Value>,
    platform: v8::Local<'_, v8::Value>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    boolean: bool,
) -> bool {
    author_member_set(scope, element, name, platform, rv, boolean).is_some()
}
fn author_member_set(
    scope: &mut v8::PinScope<'_, '_>,
    element: v8::Local<'_, v8::Value>,
    name: v8::Local<'_, v8::Value>,
    platform: v8::Local<'_, v8::Value>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    boolean: bool,
) -> Option<()> {
    let platform = v8::Local::new(scope, platform);
    let element = v8::Local::<v8::Object>::try_from(v8::Local::new(scope, element)).ok()?;
    let name = v8::Local::<v8::Name>::try_from(v8::Local::new(scope, name)).ok()?;
    // (…the element's own properties its target's where it is the bindings' Proxy — a `<form>`, whose named properties
    // are none of its author's)
    let mut at = match v8::Local::<v8::Proxy>::try_from(element) {
        Ok(proxy) => v8::Local::<v8::Object>::try_from(proxy.get_target(scope)).ok()?,
        Err(_) => element,
    };
    let owner = loop {
        if at.strict_equals(platform) || at.is_proxy() {
            return None;
        }
        if at.has_real_named_property(scope, name)? {
            break at;
        }
        at = at.get_prototype(scope).and_then(|p| v8::Local::<v8::Object>::try_from(p).ok())?;
    };
    let descriptor = v8::Local::<v8::Object>::try_from(owner.get_own_property_descriptor(scope, name)?).ok()?;
    let caught = std::pin::pin!(v8::TryCatch::new(scope));
    let caught = &mut caught.init();
    let value = match own_field(caught, descriptor, "value") {
        Some(value) if value.is_function() => return None,
        Some(value) => value,
        None => {
            let getter = v8::Local::<v8::Function>::try_from(own_field(caught, descriptor, "get")?).ok()?;
            let value = getter.call(caught, element.into(), &[]);
            if caught.has_caught() {
                return None;
            }
            value?
        }
    };
    if value.is_null_or_undefined() {
        return None;
    }
    if boolean {
        rv.set_bool(value.boolean_value(caught));
    } else {
        rv.set(value);
    }
    Some(())
}
// …a property descriptor's field `key`, where it has one of its own (none read through a prototype a page may have
// given a `get` or a `value`).
fn own_field<'s>(scope: &mut v8::PinScope<'s, '_>, descriptor: v8::Local<'s, v8::Object>, key: &str) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8::String::new(scope, key)?;
    if descriptor.has_own_property(scope, key.into())? { descriptor.get(scope, key.into()) } else { None }
}
