// CSSStyleProperties' attribute for every supported CSS property (CSSOM §6.7.2's prose): an accessor pair on its
// prototype per spelling, `get <name>` and `set <name>`, each a function of the isolate's own templates — made once an
// isolate, instantiated in a window realm as a page first reaches the prototype (`defineCssAttributes`, style-proxy.js
// `definePropertyAttributes`). The declarations answer a property's read, write and presence in their own traps, so
// these are the reflection surface, called only by a page that takes one off the prototype. Made by the realm's script
// instead, each pair — two closures, the context they close over, the name each is given as an own property, the
// descriptor objects that define them — costs some four times what the template's functions do (perf108): a function
// is made from the SharedFunctionInfo its template keeps, its name and length the template's, and no constructor (no
// `prototype`, as an accessor function has none). Each answers by the realm's steps (`cssAttributeGet` /
// `cssAttributeSet`) of its receiver and the property its spelling names — the template's data, alike in every realm.

use crate::dom::{call_host_step, dom, guarded_op, register, Dom, Op};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "defineCssAttributes", define_css_attributes);
}

// The templates of each spelling's getter and setter, in the order the realms name them — made as the first realm asks,
// and an index into them all a later realm's call is taken as: every realm names the spellings from the list its
// snapshot holds (style-proxy.js `reservePropertyAttributes`), so the same ones in the same order.
pub(crate) type Templates = Vec<[v8::Global<v8::FunctionTemplate>; 2]>;

// __dom.defineCssAttributes(proto, names, properties): `proto` given an enumerable, configurable accessor pair for each of
// `names`, which answers for the property of `properties` at the same index — each the property `proto` has under that
// name already, a dictionary entry replaced in place. True once every one is: anything short of that is left for a later
// call to finish, each pair defined again as it was.
fn define_css_attributes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Ok(proto), Ok(names), Ok(properties)) = (
        v8::Local::<v8::Object>::try_from(args.get(0)),
        v8::Local::<v8::Array>::try_from(args.get(1)),
        v8::Local::<v8::Array>::try_from(args.get(2)),
    ) else {
        return;
    };
    let count = names.length();
    if dom(scope).css_attribute_templates.is_empty() {
        let mut made = Vec::with_capacity(count as usize);
        for i in 0..count {
            let (Some(name), Some(property)) = (string_at(scope, names, i), string_at(scope, properties, i)) else { return };
            let name = name.to_rust_string_lossy(scope);
            let getter = template(scope, attribute_get, property, &format!("get {name}"), 0);
            let setter = template(scope, attribute_set, property, &format!("set {name}"), 1);
            made.push([getter, setter]);
        }
        dom(scope).css_attribute_templates = made;
    }
    assert_eq!(dom(scope).css_attribute_templates.len(), count as usize, "every realm names the same CSS attributes");
    for i in 0..count {
        let Some(name) = string_at(scope, names, i) else { return };
        // (…each a handle of the template the isolate holds, none of its own made and dropped per pair)
        let templates = scope.get_slot::<Dom>().map(|d| d.css_attribute_templates[i as usize].each_ref().map(|t| v8::Local::new(scope, t)));
        let Some([getter, setter]) = templates else { return };
        let (Some(getter), Some(setter)) = (getter.get_function(scope), setter.get_function(scope)) else { return };
        let mut attribute = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter.into());
        attribute.set_enumerable(true);
        attribute.set_configurable(true);
        if proto.define_property(scope, name.into(), &attribute) != Some(true) {
            return;
        }
    }
    rv.set_bool(true);
}
fn string_at<'s>(scope: &mut v8::PinScope<'s, '_>, list: v8::Local<'_, v8::Array>, i: u32) -> Option<v8::Local<'s, v8::String>> {
    list.get_index(scope, i).and_then(|v| v8::Local::<v8::String>::try_from(v).ok())
}
// …one of them: `callback` with the property as its data, named `name`, of `length`, no constructor — and a panic of
// its thrown to the page, as an op's is (`guarded_op`).
fn template<F: Op>(
    scope: &mut v8::PinScope<'_, '_>,
    _callback: F,
    property: v8::Local<'_, v8::String>,
    name: &str,
    length: i32,
) -> v8::Global<v8::FunctionTemplate> {
    let template = v8::FunctionTemplate::builder_raw(v8::MapFnTo::<v8::FunctionCallback>::map_fn_to(guarded_op::<F>))
        .data(property.into())
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    let name = v8::String::new(scope, name).expect("a short string");
    template.set_class_name(name);
    v8::Global::new(scope, template)
}

// A getter's call, of the receiver — its answer the realm's steps', or the exception they threw, which goes on to the
// caller.
fn attribute_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (this, property) = (args.this().into(), args.data());
    if let Some(value) = call_host_step(scope, "cssAttributeGet", &[this, property]) {
        rv.set(value);
    }
}
// …and a setter's, of the value.
fn attribute_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (this, property, value) = (args.this().into(), args.data(), args.get(0));
    call_host_step(scope, "cssAttributeSet", &[this, property, value]);
}
