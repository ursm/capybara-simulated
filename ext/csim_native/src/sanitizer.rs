// The Sanitizer API (HTML "HTML sanitization"): a sanitizer's configuration — which elements, attributes, comments,
// processing instructions and `javascript:` URLs of a markup stay — its built-in ones, the changes a Sanitizer's methods
// make to one, and the parse it governs. The page side holds a configuration as its canonical JSON text (sanitizer.js),
// "default" for the built-in safe default one, and hands it back to the ops here and to the parser's (html_parse.rs),
// which sanitizes as it parses: html_sanitize.rs takes the parser's steps and gives those that build the tree without what
// the configuration takes out.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{json, Map, Value};

use crate::dom::register;
use crate::reflect_keywords::{ELEMENT_EVENT_HANDLERS, FORWARDED_EVENT_HANDLERS};

const HTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";

// A canonical name: an element's or an attribute's, with its namespace.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Name {
    namespace: Option<String>,
    name: String,
}

impl Name {
    fn new(namespace: Option<&str>, name: &str) -> Name {
        Name { namespace: namespace.map(str::to_owned), name: name.to_owned() }
    }
    // A custom data attribute, as both browsers take the name for one: `data-` and anything.
    fn is_custom_data(&self) -> bool {
        self.namespace.is_none() && self.name.starts_with("data-")
    }
    // "Compare sanitizer items": the null namespace first, then by namespace and by name, in code units.
    fn order(&self, other: &Name) -> std::cmp::Ordering {
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let key = |n: &Name| (n.namespace.as_deref().map(units), units(&n.name));
        key(self).cmp(&key(other))
    }
    fn json(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("name".into(), json!(self.name));
        map.insert("namespace".into(), json!(self.namespace));
        map
    }
    fn of_json(value: &Value) -> Option<Name> {
        Some(Name { namespace: value.get("namespace")?.as_str().map(str::to_owned), name: value.get("name")?.as_str()?.to_owned() })
    }
}

// An allowed element, with the attributes allowed or removed on it alone.
#[derive(Clone, Debug, PartialEq)]
struct Element {
    name: Name,
    attributes: Option<Vec<Name>>,
    remove_attributes: Option<Vec<Name>>,
}

// A SanitizerConfig, canonical: of each pair of lists — what is allowed, what is removed — the one it has.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Config {
    elements: Option<Vec<Element>>,
    remove_elements: Option<Vec<Name>>,
    replace_elements: Option<Vec<Name>>,
    instructions: Option<Vec<String>>,
    remove_instructions: Option<Vec<String>>,
    attributes: Option<Vec<Name>>,
    remove_attributes: Option<Vec<Name>>,
    comments: bool,
    data_attributes: Option<bool>,
    javascript_urls: bool,
}

// The elements of the built-in safe default configuration, each with the attributes allowed on it (the elements' own
// definitions' "Sanitization", and the table of the MathML and SVG ones — but its MathML `a`, which neither Chrome's nor
// Firefox's has).
const DEFAULT_HTML: &str = "a:href,hreflang,type abbr address article aside b bdi bdo blockquote:cite body br caption cite code \
    col:span colgroup:span data:value dd del:cite,datetime dfn div dl dt em figcaption figure footer h1 h2 h3 h4 h5 h6 head \
    header hgroup hr html i ins:cite,datetime kbd li:value main mark menu nav ol:reversed,start,type p pre q rp rt ruby s samp \
    search section small span strong sub sup table tbody td:colspan,headers,rowspan tfoot \
    th:abbr,colspan,headers,rowspan,scope thead time:datetime title tr u ul var wbr";
const DEFAULT_MATHML: &str = "math merror mfrac mi mmultiscripts mn \
    mo:fence,form,largeop,lspace,maxsize,minsize,movablelimits,rspace,separator,stretchy,symmetric mover:accent \
    mpadded:depth,height,lspace,voffset,width mphantom mprescripts mroot mrow ms mspace:depth,height,width msqrt mstyle msub \
    msubsup msup mtable mtd:columnspan,rowspan mtext mtr munder:accentunder munderover:accent,accentunder semantics";
const DEFAULT_SVG: &str = "a:href,hreflang,type circle:cx,cy,pathLength,r defs desc ellipse:cx,cy,pathLength,rx,ry \
    foreignObject:height,width,x,y g line:pathLength,x1,x2,y1,y2 \
    marker:markerHeight,markerUnits,markerWidth,orient,preserveAspectRatio,refX,refY,viewBox metadata path:d,pathLength \
    polygon:pathLength,points polyline:pathLength,points rect:height,pathLength,rx,ry,width,x,y \
    svg:height,preserveAspectRatio,viewBox,width,x,y text:dx,dy,lengthAdjust,rotate,textLength,x,y \
    textPath:lengthAdjust,method,path,side,spacing,startOffset,textLength title tspan:dx,dy,lengthAdjust,rotate,textLength,x,y";
const DEFAULT_ATTRIBUTES: &str = "dir lang title alignment-baseline baseline-shift clip-path clip-rule color color-interpolation \
    cursor direction display displaystyle dominant-baseline fill fill-opacity fill-rule font-family font-size font-size-adjust \
    font-stretch font-style font-variant font-weight letter-spacing marker-end marker-mid marker-start mathbackground mathcolor \
    mathsize opacity paint-order pointer-events scriptlevel shape-rendering stop-color stop-opacity stroke stroke-dasharray \
    stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit stroke-opacity stroke-width text-anchor text-decoration \
    text-overflow text-rendering transform transform-origin unicode-bidi vector-effect visibility white-space word-spacing \
    writing-mode";
// …what the built-in safe baseline configuration removes, whatever a page's allows.
const UNSAFE_ELEMENTS: [(&str, &str); 8] = [
    (HTML, "base"),
    (HTML, "embed"),
    (HTML, "frame"),
    (HTML, "iframe"),
    (HTML, "object"),
    (HTML, "script"),
    (SVG, "script"),
    (SVG, "use"),
];
// …the event handler content attributes both browsers remove beside those the engine has handlers of: they fire no event
// here, and would where the markup is taken on to.
const OTHER_HANDLERS: [&str; 5] = ["onbegin", "onend", "onfocusin", "onfocusout", "onrepeat"];
// …the elements that are not replaced with their children, and the attributes that navigate, or animate one that does
// (…a MathML element's `href` beside, whatever the element).
const NON_REPLACEABLE: [(&str, &str); 3] = [(HTML, "html"), (SVG, "svg"), (MATHML, "math")];
const NAVIGATING: [(&str, &str, &str); 7] = [
    (HTML, "a", "href"),
    (HTML, "area", "href"),
    (HTML, "form", "action"),
    (HTML, "input", "formaction"),
    (HTML, "button", "formaction"),
    (SVG, "a", "href"),
    (SVG, "a", "xlink:href"),
];
const ANIMATING: [&str; 3] = ["animate", "animateTransform", "set"];

static DEFAULT: LazyLock<Config> = LazyLock::new(|| {
    let elements = [(HTML, DEFAULT_HTML), (MATHML, DEFAULT_MATHML), (SVG, DEFAULT_SVG)].into_iter().flat_map(|(ns, list)| {
        list.split_ascii_whitespace().map(move |entry| {
            let (name, attributes) = entry.split_once(':').unwrap_or((entry, ""));
            let attributes = attributes.split(',').filter(|a| !a.is_empty()).map(|a| Name::new(None, a)).collect();
            Element { name: Name::new(Some(ns), name), attributes: Some(attributes), remove_attributes: None }
        })
    });
    Config {
        elements: Some(elements.collect()),
        remove_elements: None,
        replace_elements: None,
        instructions: Some(Vec::new()),
        remove_instructions: None,
        attributes: Some(DEFAULT_ATTRIBUTES.split_ascii_whitespace().map(|a| Name::new(None, a)).collect()),
        remove_attributes: None,
        comments: false,
        data_attributes: Some(false),
        javascript_urls: false,
    }
});

fn remove<T: PartialEq>(list: &mut Option<Vec<T>>, item: &T) -> bool {
    let Some(at) = list.as_ref().and_then(|l| l.iter().position(|i| i == item)) else { return false };
    list.as_mut().expect("a list with the item").remove(at);
    true
}
fn holds<T: PartialEq>(list: &Option<Vec<T>>, item: &T) -> bool {
    list.as_ref().is_some_and(|l| l.contains(item))
}
fn unique<'a, T: Eq + std::hash::Hash + 'a>(items: impl IntoIterator<Item = &'a T>) -> bool {
    let mut seen = FxHashSet::default();
    items.into_iter().all(|i| seen.insert(i))
}
// …`list` as a set, its items in the order each came first.
fn set_of(list: Vec<Name>) -> Vec<Name> {
    let mut seen = FxHashSet::default();
    list.into_iter().filter(|n| seen.insert(n.clone())).collect()
}

impl Config {
    // "Canonicalize the configuration": what `self`, a configuration as it was given, leaves out, filled in.
    fn canonicalized(mut self, comments: Option<bool>, javascript_urls: Option<bool>, permissive: bool) -> Config {
        if self.elements.is_none() && self.remove_elements.is_none() {
            self.remove_elements = Some(Vec::new());
        }
        if self.attributes.is_none() && self.remove_attributes.is_none() {
            self.remove_attributes = Some(Vec::new());
        }
        if self.instructions.is_none() && self.remove_instructions.is_none() {
            *(if permissive { &mut self.remove_instructions } else { &mut self.instructions }) = Some(Vec::new());
        }
        self.comments = comments.unwrap_or(permissive);
        if self.attributes.is_some() && self.data_attributes.is_none() {
            self.data_attributes = Some(permissive);
        }
        self.javascript_urls = javascript_urls.unwrap_or(permissive);
        self
    }

    // "Determine whether a configuration is valid".
    fn valid(&self) -> bool {
        let both = |a: bool, b: bool| a && b;
        if both(self.elements.is_some(), self.remove_elements.is_some())
            || both(self.instructions.is_some(), self.remove_instructions.is_some())
            || both(self.attributes.is_some(), self.remove_attributes.is_some())
            || both(self.data_attributes.is_some(), self.attributes.is_none())
        {
            return false;
        }
        // (…an element allowed, removed or replaced once in all, and none replaced that may not be)
        let elements = self.elements.iter().flatten().map(|e| &e.name);
        if !unique(elements.chain(self.remove_elements.iter().flatten()).chain(self.replace_elements.iter().flatten()))
            || !unique(self.instructions.iter().flatten())
            || !unique(self.remove_instructions.iter().flatten())
            || self.replace_elements.iter().flatten().any(non_replaceable)
        {
            return false;
        }
        let global: Vec<&Name> = self.attributes.iter().chain(&self.remove_attributes).flatten().collect();
        let set: FxHashSet<&Name> = global.iter().copied().collect();
        if set.len() != global.len() {
            return false;
        }
        let data = self.data_attributes == Some(true);
        if data && global.iter().any(|a| a.is_custom_data()) {
            return false;
        }
        self.elements.iter().flatten().all(|e| {
            let (allowed, removed) = (e.attributes.as_deref().unwrap_or_default(), e.remove_attributes.as_deref().unwrap_or_default());
            unique(allowed)
                && unique(removed)
                && !allowed.iter().any(|a| set.contains(a) || data && a.is_custom_data())
                && if self.attributes.is_some() {
                    removed.iter().all(|a| set.contains(a))
                } else {
                    !both(e.attributes.is_some(), e.remove_attributes.is_some()) && !removed.iter().any(|a| set.contains(a))
                }
        })
    }

    // The `allowElement()` steps.
    fn allow_element(&mut self, mut element: Element) -> bool {
        let Some(elements) = &mut self.elements else {
            if element.attributes.is_some() || element.remove_attributes.as_ref().is_some_and(|r| !r.is_empty()) {
                return false;
            }
            let modified = remove(&mut self.replace_elements, &element.name);
            return remove(&mut self.remove_elements, &element.name) || modified;
        };
        let modified = remove(&mut self.replace_elements, &element.name);
        if let Some(global) = &self.attributes {
            let data = self.data_attributes == Some(true);
            element.attributes = element.attributes.map(|list| {
                let list = set_of(list).into_iter();
                list.filter(|a| !global.contains(a) && !(data && a.is_custom_data())).collect()
            });
            element.remove_attributes = element.remove_attributes.map(|list| set_of(list).into_iter().filter(|a| global.contains(a)).collect());
        } else {
            let global = self.remove_attributes.as_deref().unwrap_or_default();
            if let Some(list) = element.attributes.take() {
                let removed = element.remove_attributes.take().unwrap_or_default();
                element.attributes = Some(set_of(list).into_iter().filter(|a| !removed.contains(a) && !global.contains(a)).collect());
            }
            element.remove_attributes = element.remove_attributes.map(|list| set_of(list).into_iter().filter(|a| !global.contains(a)).collect());
        }
        if let Some(at) = elements.iter().position(|e| e.name == element.name) {
            if same_element(&elements[at], &element) {
                return modified;
            }
            elements.remove(at);
        }
        elements.push(element);
        true
    }
    // "Remove an element".
    fn remove_element(&mut self, element: Name) -> bool {
        let modified = remove(&mut self.replace_elements, &element);
        self.disallow(&element).unwrap_or_else(|| {
            let removed = self.remove_elements.get_or_insert_default();
            if removed.contains(&element) {
                return modified;
            }
            removed.push(element);
            true
        }) || modified
    }
    // …`element` out of the allowed elements, where the configuration has them.
    fn disallow(&mut self, element: &Name) -> Option<bool> {
        let elements = self.elements.as_mut()?;
        let at = elements.iter().position(|e| e.name == *element);
        at.map(|at| elements.remove(at));
        Some(at.is_some())
    }
    // The `replaceElementWithChildren()` steps.
    fn replace_element(&mut self, element: Name) -> bool {
        if non_replaceable(&element) {
            return false;
        }
        let modified = self.disallow(&element).unwrap_or(false) | remove(&mut self.remove_elements, &element);
        let replaced = self.replace_elements.get_or_insert_default();
        if replaced.contains(&element) {
            return modified;
        }
        replaced.push(element);
        true
    }
    // The `allowAttribute()` steps.
    fn allow_attribute(&mut self, attribute: Name) -> bool {
        let Some(attributes) = &mut self.attributes else { return remove(&mut self.remove_attributes, &attribute) };
        if self.data_attributes == Some(true) && attribute.is_custom_data() || attributes.contains(&attribute) {
            return false;
        }
        for e in self.elements.iter_mut().flatten() {
            remove(&mut e.attributes, &attribute);
        }
        attributes.push(attribute);
        true
    }
    // "Remove an attribute".
    fn remove_attribute(&mut self, attribute: Name) -> bool {
        let mut modified = remove(&mut self.attributes, &attribute);
        if holds(&self.remove_attributes, &attribute) {
            return false;
        }
        for e in self.elements.iter_mut().flatten() {
            modified |= remove(&mut e.attributes, &attribute) | remove(&mut e.remove_attributes, &attribute);
        }
        if let Some(removed) = &mut self.remove_attributes {
            removed.push(attribute);
            modified = true;
        }
        modified
    }
    // The `setDataAttributes()` steps.
    fn set_data_attributes(&mut self, allow: bool) -> bool {
        if self.attributes.is_none() || self.data_attributes == Some(allow) {
            return false;
        }
        if allow {
            for list in self.elements.iter_mut().flatten().map(|e| &mut e.attributes).chain([&mut self.attributes]).flatten() {
                list.retain(|a| !a.is_custom_data());
            }
        }
        self.data_attributes = Some(allow);
        true
    }
    // "Remove unsafe".
    fn remove_unsafe(&mut self) -> bool {
        let mut modified = false;
        for (ns, name) in UNSAFE_ELEMENTS {
            modified |= self.remove_element(Name::new(Some(ns), name));
        }
        for name in event_handlers() {
            modified |= self.remove_attribute(Name::new(None, name));
        }
        modified | std::mem::replace(&mut self.javascript_urls, false)
    }

    // Whether it takes nothing out of a markup: `{}`'s, for the methods named Unsafe.
    fn keeps_all(&self) -> bool {
        let none = |list: &Option<Vec<Name>>| list.as_ref().is_none_or(Vec::is_empty);
        self.elements.is_none()
            && self.attributes.is_none()
            && none(&self.remove_elements)
            && none(&self.replace_elements)
            && none(&self.remove_attributes)
            && self.instructions.is_none()
            && self.remove_instructions.as_ref().is_none_or(Vec::is_empty)
            && self.comments
            && self.javascript_urls
    }

    // The configuration as JSON, its members in the order a dictionary converts to an object in; `sorted`, its lists as
    // `get()` answers them.
    fn json(&self, sorted: bool) -> String {
        let names = |list: &Vec<Name>| {
            let mut list: Vec<&Name> = list.iter().collect();
            if sorted {
                list.sort_by(|a, b| a.order(b));
            }
            Value::Array(list.into_iter().map(|n| Value::Object(n.json())).collect())
        };
        let targets = |list: &Vec<String>| {
            let mut list: Vec<&String> = list.iter().collect();
            if sorted {
                list.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            }
            Value::Array(list.into_iter().map(|t| json!({ "target": t })).collect())
        };
        let elements = |list: &Vec<Element>| {
            let mut list: Vec<&Element> = list.iter().collect();
            if sorted {
                list.sort_by(|a, b| a.name.order(&b.name));
            }
            let element = |e: &Element| {
                let mut map = e.name.json();
                map.extend(e.attributes.as_ref().map(|a| ("attributes".to_owned(), names(a))));
                map.extend(e.remove_attributes.as_ref().map(|a| ("removeAttributes".to_owned(), names(a))));
                Value::Object(map)
            };
            Value::Array(list.into_iter().map(element).collect())
        };
        let members = [
            ("attributes", self.attributes.as_ref().map(names)),
            ("comments", Some(json!(self.comments))),
            ("dataAttributes", self.data_attributes.map(Value::Bool)),
            ("elements", self.elements.as_ref().map(elements)),
            ("javascriptURLs", Some(json!(self.javascript_urls))),
            ("processingInstructions", self.instructions.as_ref().map(targets)),
            ("removeAttributes", self.remove_attributes.as_ref().map(names)),
            ("removeElements", self.remove_elements.as_ref().map(names)),
            ("removeProcessingInstructions", self.remove_instructions.as_ref().map(targets)),
            ("replaceWithChildrenElements", self.replace_elements.as_ref().map(names)),
        ];
        Value::Object(members.into_iter().filter_map(|(k, v)| Some((k.to_owned(), v?))).collect()).to_string()
    }
    // …and the configuration of the text the page side holds, `json`'s or "default".
    fn of_text(text: &str) -> Option<Config> {
        if text == "default" {
            return Some(DEFAULT.clone());
        }
        let config: Value = serde_json::from_str(text).ok()?;
        let list = |key: &str| config.get(key).and_then(Value::as_array);
        let names = |list: Option<&Vec<Value>>| list.map(|l| l.iter().filter_map(Name::of_json).collect::<Vec<_>>());
        let targets = |key: &str| list(key).map(|l| l.iter().filter_map(|t| Some(t.get("target")?.as_str()?.to_owned())).collect());
        let element = |e: &Value| {
            let own = |key: &str| names(e.get(key).and_then(Value::as_array));
            Some(Element { name: Name::of_json(e)?, attributes: own("attributes"), remove_attributes: own("removeAttributes") })
        };
        let flag = |key: &str| config.get(key).and_then(Value::as_bool);
        Some(Config {
            elements: list("elements").map(|l| l.iter().filter_map(element).collect()),
            remove_elements: names(list("removeElements")),
            replace_elements: names(list("replaceWithChildrenElements")),
            instructions: targets("processingInstructions"),
            remove_instructions: targets("removeProcessingInstructions"),
            attributes: names(list("attributes")),
            remove_attributes: names(list("removeAttributes")),
            comments: flag("comments")?,
            data_attributes: flag("dataAttributes"),
            javascript_urls: flag("javascriptURLs")?,
        })
    }
}

// A configuration the page side holds the text of, and what the safe methods make of it (none: itself).
pub(crate) struct Held {
    text: String,
    pub(crate) config: Config,
    safe: OnceCell<Option<Rc<Held>>>,
}

impl Held {
    fn new(config: Config) -> Rc<Held> {
        Rc::new(Held { text: config.json(false), config, safe: OnceCell::new() })
    }
    // The configuration of `text`, read once for the many calls that hand it back (the last few of them).
    pub(crate) fn of(text: &str) -> Option<Rc<Held>> {
        thread_local! {
            static LAST: RefCell<Vec<Rc<Held>>> = const { RefCell::new(Vec::new()) };
        }
        LAST.with_borrow_mut(|last| {
            let held = match last.iter().position(|h| h.text == text) {
                Some(at) => last.remove(at),
                None => Rc::new(Held { text: text.to_owned(), config: Config::of_text(text)?, safe: OnceCell::new() }),
            };
            last.insert(0, held.clone());
            last.truncate(4);
            Some(held)
        })
    }
    fn safe(self: &Rc<Held>) -> Rc<Held> {
        let safe = self.safe.get_or_init(|| {
            let mut config = self.config.clone();
            config.remove_unsafe().then(|| Held::new(config))
        });
        safe.as_ref().unwrap_or(self).clone()
    }
}

fn non_replaceable(element: &Name) -> bool {
    NON_REPLACEABLE.iter().any(|(ns, name)| element.namespace.as_deref() == Some(ns) && element.name == *name)
}
// Whether two allowed elements say the same, whatever the order their lists are in.
fn same_element(a: &Element, b: &Element) -> bool {
    let same = |a: &Option<Vec<Name>>, b: &Option<Vec<Name>>| match (a, b) {
        (Some(a), Some(b)) => a.len() == b.len() && a.iter().all(|n| b.contains(n)),
        (None, None) => true,
        _ => false,
    };
    same(&a.attributes, &b.attributes) && same(&a.remove_attributes, &b.remove_attributes)
}
fn event_handlers() -> impl Iterator<Item = &'static str> {
    let forwarded = FORWARDED_EVENT_HANDLERS.iter().filter(|h| ELEMENT_EVENT_HANDLERS.binary_search(h).is_err());
    ELEMENT_EVENT_HANDLERS.iter().chain(forwarded).copied().chain(OTHER_HANDLERS)
}

// What a parse does with an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Keep,
    Remove,
    Replace,
}

// A configuration as a parse asks it: its lists by name.
pub(crate) struct Rules<'a> {
    config: &'a Config,
    elements: Option<FxHashMap<Key<'a>, &'a Element>>,
    removed: FxHashSet<Key<'a>>,
    replaced: FxHashSet<Key<'a>>,
    attributes: FxHashSet<Key<'a>>,
}
// (…the null namespace `""`, as the DOM's records have it)
type Key<'a> = (&'a str, &'a str);

impl<'a> Rules<'a> {
    pub(crate) fn of(config: &'a Config) -> Rules<'a> {
        fn key(name: &Name) -> Key<'_> {
            (name.namespace.as_deref().unwrap_or(""), &name.name)
        }
        let set = |list: &'a Option<Vec<Name>>| list.iter().flatten().map(key).collect::<FxHashSet<_>>();
        Rules {
            config,
            elements: config.elements.as_ref().map(|l| l.iter().map(|e| (key(&e.name), e)).collect()),
            removed: set(&config.remove_elements),
            replaced: set(&config.replace_elements),
            attributes: set(if config.attributes.is_some() { &config.attributes } else { &config.remove_attributes }),
        }
    }
    pub(crate) fn comments(&self) -> bool {
        self.config.comments
    }
    // "Check if a sanitizer config allows processing instruction target".
    pub(crate) fn allows_instruction(&self, target: &str) -> bool {
        let listed = |list: &Option<Vec<String>>| list.as_ref().map(|l| l.iter().any(|t| t == target));
        listed(&self.config.instructions).unwrap_or_else(|| !listed(&self.config.remove_instructions).unwrap_or(false))
    }
    // "Get the sanitizer action for an element name".
    pub(crate) fn action(&self, ns: &str, name: &str) -> Action {
        if self.replaced.contains(&(ns, name)) {
            Action::Replace
        } else if self.elements.as_ref().map_or_else(|| self.removed.contains(&(ns, name)), |e| !e.contains_key(&(ns, name))) {
            Action::Remove
        } else {
            Action::Keep
        }
    }
    // "Check if a sanitizer config allows an attribute".
    pub(crate) fn allows(&self, element: (&str, &str), ns: &str, name: &str, value: &str) -> bool {
        let is = |n: &Name| n.name == name && n.namespace.as_deref().unwrap_or("") == ns;
        let own = self.elements.as_ref().and_then(|e| e.get(&element));
        let allowed = own.and_then(|e| e.attributes.as_ref()).map(|l| l.iter().any(is));
        let listed = self.attributes.contains(&(ns, name));
        if own.and_then(|e| e.remove_attributes.as_ref()).is_some_and(|l| l.iter().any(is)) {
            return false;
        }
        let kept = if self.config.attributes.is_some() {
            let data = self.config.data_attributes == Some(true) && ns.is_empty() && name.starts_with("data-");
            listed || allowed == Some(true) || data
        } else {
            allowed.unwrap_or(!listed)
        };
        kept && (self.config.javascript_urls || !scripted(element, ns, name, value))
    }
}

// Whether an attribute navigates to a `javascript:` URL as its element is activated, or animates one that would.
fn scripted((element_ns, element): (&str, &str), ns: &str, name: &str, value: &str) -> bool {
    let xlink = ns == crate::dom::XLINK_NS;
    if !ns.is_empty() && !xlink {
        return false;
    }
    let navigates = element_ns == MATHML && name == "href"
        || NAVIGATING.iter().any(|&(e_ns, e, a)| {
            let (a, of_xlink) = a.strip_prefix("xlink:").map_or((a, false), |a| (a, true));
            (e_ns, e, a, of_xlink) == (element_ns, element, name, xlink)
        });
    if navigates {
        return ada_url::Url::parse(value, None).is_ok_and(|u| u.protocol() == "javascript:");
    }
    element_ns == SVG && !xlink && name == "attributeName" && ANIMATING.contains(&element) && names_href(value)
}

// …of an `attributeName`: "href", or that of any prefix, declared or not, where the text has `xlink:href` alone (Chrome 159
// and Firefox 162; of none, `:href`, and of two, `a:b:href`, Chrome keeps it as the text does, and Firefox doesn't).
fn names_href(value: &str) -> bool {
    value.strip_suffix("href").is_some_and(|prefix| prefix.is_empty() || prefix.strip_suffix(':').is_some_and(|p| !p.is_empty() && !p.contains(':')))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "sanitizerConfig", sanitizer_config);
    register(scope, ns, "sanitizerGet", sanitizer_get);
    register(scope, ns, "sanitizerChange", sanitizer_change);
}

// A dictionary's member the bindings converted, none where it has none.
fn member<'s>(scope: &mut v8::PinScope<'s, '_>, dict: v8::Local<'s, v8::Object>, key: &str) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8::String::new(scope, key)?;
    dict.get(scope, key.into()).filter(|v| !v.is_undefined())
}
fn list<'s, T>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>, read: impl Fn(&mut v8::PinScope<'s, '_>, v8::Local<'s, v8::Value>) -> Option<T>) -> Vec<T> {
    let Ok(array) = v8::Local::<v8::Array>::try_from(value) else { return Vec::new() };
    (0..array.length()).filter_map(|i| array.get_index(scope, i).and_then(|v| read(scope, v))).collect()
}
// "Canonicalize a sanitizer name": a string's in `default`, a dictionary's in its own, the empty string the null one.
fn name_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>, default: Option<&str>) -> Option<Name> {
    let Ok(dict) = v8::Local::<v8::Object>::try_from(value) else {
        return Some(Name::new(default, &value.to_rust_string_lossy(scope)));
    };
    let name = member(scope, dict, "name")?.to_rust_string_lossy(scope);
    let namespace = member(scope, dict, "namespace").filter(|n| !n.is_null()).map(|n| n.to_rust_string_lossy(scope)).filter(|n| !n.is_empty());
    Some(Name { namespace, name })
}
fn attributes_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>, key: &str) -> Option<Vec<Name>> {
    let dict = v8::Local::<v8::Object>::try_from(value).ok()?;
    let value = member(scope, dict, key)?;
    Some(list(scope, value, |scope, v| name_of(scope, v, None)))
}
fn elements_of<'s>(scope: &mut v8::PinScope<'s, '_>, dict: v8::Local<'s, v8::Object>, key: &str) -> Option<Vec<Name>> {
    let value = member(scope, dict, key)?;
    Some(list(scope, value, |scope, v| name_of(scope, v, Some(HTML))))
}
// "Canonicalize a sanitizer element with attributes": a dictionary's without either list one that removes none.
fn element_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>) -> Option<Element> {
    let name = name_of(scope, value, Some(HTML))?;
    let attributes = attributes_of(scope, value, "attributes");
    let remove_attributes = attributes_of(scope, value, "removeAttributes").or_else(|| attributes.is_none().then(Vec::new));
    Some(Element { name, attributes, remove_attributes })
}
fn target_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>) -> Option<String> {
    let target = match v8::Local::<v8::Object>::try_from(value) {
        Ok(dict) => member(scope, dict, "target")?,
        Err(_) => value,
    };
    Some(target.to_rust_string_lossy(scope))
}
fn targets_of<'s>(scope: &mut v8::PinScope<'s, '_>, dict: v8::Local<'s, v8::Object>, key: &str) -> Option<Vec<String>> {
    let value = member(scope, dict, key)?;
    Some(list(scope, value, target_of))
}
// "Configure a sanitizer" by `dict`, a SanitizerConfig the bindings converted: none where it is not valid.
fn configured<'s>(scope: &mut v8::PinScope<'s, '_>, dict: v8::Local<'s, v8::Object>, permissive: bool) -> Option<Config> {
    let elements = member(scope, dict, "elements").map(|v| list(scope, v, element_of));
    let mut flag = |key: &str| member(scope, dict, key).map(|v| v.is_true());
    let (comments, data_attributes, javascript_urls) = (flag("comments"), flag("dataAttributes"), flag("javascriptURLs"));
    let config = Config {
        elements,
        remove_elements: elements_of(scope, dict, "removeElements"),
        replace_elements: elements_of(scope, dict, "replaceWithChildrenElements"),
        instructions: targets_of(scope, dict, "processingInstructions"),
        remove_instructions: targets_of(scope, dict, "removeProcessingInstructions"),
        attributes: attributes_of(scope, dict.into(), "attributes"),
        remove_attributes: attributes_of(scope, dict.into(), "removeAttributes"),
        comments: false,
        data_attributes,
        javascript_urls: false,
    };
    Some(config.canonicalized(comments, javascript_urls, permissive)).filter(Config::valid)
}

// __dom.sanitizerConfig(input, safe, sanitizer) -> the configuration `input` makes — "default", a Sanitizer's (its text)
// or a SanitizerConfig the bindings converted: a Sanitizer's own (`sanitizer`), or that of a parse, `safe` where it has
// what is unsafe removed, and undefined where it leaves the whole of a markup in; null for one that is not valid.
fn sanitizer_config(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (input, safe, sanitizer) = (args.get(0), args.get(1).is_true(), args.get(2).is_true());
    let given = input.is_string().then(|| input.to_rust_string_lossy(scope));
    // (…the default one safe as it is)
    if given.as_deref() == Some("default") {
        return rv.set(input);
    }
    let held = match given {
        Some(text) => Held::of(&text),
        None => v8::Local::<v8::Object>::try_from(input).ok().and_then(|dict| {
            let dict = v8::Local::new(scope, dict);
            configured(scope, dict, !safe).map(Held::new)
        }),
    };
    let Some(mut held) = held else { return rv.set_null() };
    if safe {
        held = held.safe();
    }
    if sanitizer || !held.config.keeps_all() {
        answer(scope, &held.text, rv);
    }
}

// __dom.sanitizerGet(config) -> the text of the object `get()` answers.
fn sanitizer_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(held) = Held::of(&args.get(0).to_rust_string_lossy(scope)) {
        answer(scope, &held.config.json(true), rv);
    }
}

// __dom.sanitizerChange(config, method, argument) -> the configuration as the Sanitizer method `method` leaves it, null
// where it changes nothing.
fn sanitizer_change(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(mut config) = Held::of(&args.get(0).to_rust_string_lossy(scope)).map(|h| h.config.clone()) else { return rv.set_null() };
    let (method, argument) = (args.get(1).to_rust_string_lossy(scope), v8::Local::new(scope, args.get(2)));
    let modified = match method.as_str() {
        "allowElement" => element_of(scope, argument).is_some_and(|e| config.allow_element(e)),
        "removeElement" => name_of(scope, argument, Some(HTML)).is_some_and(|e| config.remove_element(e)),
        "replaceElementWithChildren" => name_of(scope, argument, Some(HTML)).is_some_and(|e| config.replace_element(e)),
        "allowAttribute" => name_of(scope, argument, None).is_some_and(|a| config.allow_attribute(a)),
        "removeAttribute" => name_of(scope, argument, None).is_some_and(|a| config.remove_attribute(a)),
        "allowProcessingInstruction" => target_of(scope, argument).is_some_and(|t| allow(&mut config.instructions, &mut config.remove_instructions, t)),
        "removeProcessingInstruction" => target_of(scope, argument).is_some_and(|t| allow(&mut config.remove_instructions, &mut config.instructions, t)),
        "setComments" => std::mem::replace(&mut config.comments, argument.is_true()) != argument.is_true(),
        "setJavascriptURLs" => std::mem::replace(&mut config.javascript_urls, argument.is_true()) != argument.is_true(),
        "setDataAttributes" => config.set_data_attributes(argument.is_true()),
        "removeUnsafe" => config.remove_unsafe(),
        _ => false,
    };
    if modified {
        answer(scope, &config.json(false), rv);
    } else {
        rv.set_null();
    }
}
// A processing instruction's target into `to`, the list it is to be in, where the configuration has that one, or out of
// the other: whether either changed.
fn allow(to: &mut Option<Vec<String>>, from: &mut Option<Vec<String>>, target: String) -> bool {
    match to {
        Some(list) if list.contains(&target) => false,
        Some(list) => {
            list.push(target);
            true
        }
        None => remove(from, &target),
    }
}
fn answer(scope: &mut v8::PinScope<'_, '_>, text: &str, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(text) = v8::String::new(scope, text) {
        rv.set(text.into());
    }
}
