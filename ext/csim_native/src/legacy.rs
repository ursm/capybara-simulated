// A legacy platform object with an indexed getter (Web IDL §3.9) made natively: an object of V8's own whose indexed
// properties an interceptor answers from its implementation — `item(i)` (null for an index it does not support) and
// `length()`, the functions its internal fields hold — as Web IDL's [[GetOwnProperty]], [[DefineOwnProperty]],
// [[Delete]], [[Set]] and [[OwnPropertyKeys]] have them: each supported index an own data property, read-only,
// enumerable and configurable (V8 makes its descriptor of the getter's value and the query's attributes), which can be
// neither defined nor deleted; no index set, supported or not. Unlike the
// Proxy `legacyPlatformObject` makes (webidl.js), it is no exotic JS object to V8's serializer, which hands it to the
// bindings' hook (clone.rs) as the platform object it is.

use crate::dom::{dom, register};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "indexedObject", indexed_object);
    register(scope, ns, "allCollectionObject", all_collection_object);
    register(scope, ns, "namedPropertiesObject", named_properties_object);
}

// src/v8_shim.cc: a template's objects made HTML's [[IsHTMLDDA]] ones, and callable — a call of one the function its
// last internal field holds.
unsafe extern "C" {
    fn csim_template_undetectable_callable(t: *mut v8::ObjectTemplate);
}

// The indexed properties of such an object, its implementation's (`get`, `query`, … below).
fn indexed_handler() -> v8::IndexedPropertyHandlerConfiguration<'static> {
    v8::IndexedPropertyHandlerConfiguration::new().getter(get).setter(set).query(query).deleter(delete).definer(define).enumerator(enumerate)
}

// The template, made once per isolate.
fn template<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::ObjectTemplate> {
    if let Some(t) = dom(scope).indexed_template.clone() {
        return v8::Local::new(scope, t);
    }
    let t = v8::ObjectTemplate::new(scope);
    t.set_internal_field_count(2);
    t.set_indexed_property_handler(indexed_handler());
    dom(scope).indexed_template = Some(v8::Global::new(scope, t));
    t
}

// __dom.indexedObject(prototype, item, length) -> a new one, its [[Prototype]] `prototype`.
fn indexed_object(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let template = template(scope);
    let Some(object) = template.new_instance(scope) else { return };
    object.set_internal_field(0, args.get(1).into());
    object.set_internal_field(1, args.get(2).into());
    object.set_prototype(scope, args.get(0));
    rv.set(object.into());
}

// __dom.allCollectionObject(prototype, item, length, named, names, call) -> an HTMLAllCollection (HTML §2.6.2),
// `document.all`: such an object that is also HTML's [[IsHTMLDDA]] one — typeof "undefined", falsy, == null — and
// callable, a call of it `call`'s; its named properties `named(name)`'s (null for none) and `names()`'s, the supported
// names in order — each read-only and unenumerable ([LegacyUnenumerableNamedProperties]), neither defined nor deleted,
// and none a name the object has an own property of or its prototype chain has (Web IDL's named property visibility).
fn all_collection_object(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let template = all_template(scope);
    let Some(object) = template.new_instance(scope) else { return };
    for i in 0..ALL_FIELDS {
        object.set_internal_field(i, args.get(i as i32 + 1).into());
    }
    object.set_prototype(scope, args.get(0));
    rv.set(object.into());
}
// (…its fields: item, length, named, names, call — the last the shim's to read, v8_shim.cc `ALL_CALL_FIELD`)
const ALL_FIELDS: usize = 5;
fn all_template<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::ObjectTemplate> {
    if let Some(t) = dom(scope).all_template.clone() {
        return v8::Local::new(scope, t);
    }
    let t = v8::ObjectTemplate::new(scope);
    t.set_internal_field_count(ALL_FIELDS);
    t.set_indexed_property_handler(indexed_handler());
    t.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_get)
            .query(named_query)
            .deleter(named_delete)
            .definer(named_define)
            .enumerator(named_enumerate),
    );
    // SAFETY: the shim takes the template's handle of this callback's scope, and keeps none.
    unsafe { csim_template_undetectable_callable(&*t as *const v8::ObjectTemplate as *mut v8::ObjectTemplate) };
    dom(scope).all_template = Some(v8::Global::new(scope, t));
    t
}

// The implementation's named property `key` of the object the interceptor runs on: none for a symbol, a name the object
// has an own property of or its prototype chain has (none for a null one), or one the implementation does not support
// (null).
fn named<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'_, v8::Name>, args: &v8::PropertyCallbackArguments<'_>) -> Option<v8::Local<'s, v8::Value>> {
    let name = v8::Local::<v8::String>::try_from(key).ok()?;
    let holder = args.holder();
    if !visible(scope, holder, name)? {
        return None;
    }
    let f = holder.get_internal_field(scope, 2).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())?;
    let undefined = v8::undefined(scope).into();
    f.call(scope, undefined, &[name.into()]).filter(|v| !v.is_null_or_undefined())
}
// …whether a supported name `name` is visible as a property of `holder` (Web IDL's named property visibility): none the
// object has an own property of, nor its prototype chain has (a null one none).
fn visible(scope: &mut v8::PinScope<'_, '_>, holder: v8::Local<'_, v8::Object>, name: v8::Local<'_, v8::String>) -> Option<bool> {
    if holder.has_real_named_property(scope, name.into())? {
        return Some(false);
    }
    match holder.get_prototype(scope).filter(|p| p.is_object()).and_then(|p| p.to_object(scope)) {
        Some(prototype) => prototype.has(scope, name.into()).map(|has| !has),
        None => Some(true),
    }
}
fn named_get(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    match named(scope, key, &args) {
        Some(value) => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}
fn named_query(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    if named(scope, key, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    let attributes = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM;
    rv.set(v8::Integer::new(scope, attributes.as_u32() as i32));
    v8::Intercepted::kYes
}
// (…a visible one neither deleted nor defined: refused, as Web IDL's [[Delete]] and [[DefineOwnProperty]] of a legacy
// platform object refuse it — any other name the ordinary steps)
fn named_delete(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    if named(scope, key, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}
fn named_define(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    _descriptor: &v8::PropertyDescriptor,
    args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    if named(scope, key, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}
// (…its visible supported names, of the implementation's `names()`, which [[OwnPropertyKeys]] lists — unenumerable as
// they are)
fn named_enumerate(scope: &mut v8::PinScope<'_, '_>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Array>) {
    let holder = args.holder();
    let Some(f) = holder.get_internal_field(scope, 3).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok()) else { return };
    let undefined = v8::undefined(scope).into();
    let Some(names) = f.call(scope, undefined, &[]).and_then(|v| v8::Local::<v8::Array>::try_from(v).ok()) else { return };
    let mut shown = Vec::new();
    for i in 0..names.length() {
        let Some(name) = names.get_index(scope, i).and_then(|n| v8::Local::<v8::String>::try_from(n).ok()) else { continue };
        if visible(scope, holder, name) == Some(true) {
            shown.push(name.into());
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &shown));
}

// __dom.namedPropertiesObject(prototype, named, classString) -> the named properties object of a [Global] interface (Web IDL
// §3.7.4: a window's WindowProperties), its [[Prototype]] `prototype`, its @@toStringTag `classString`: its named properties
// `named(name)`'s (null for none), but a name its prototype chain has, each writable, configurable and unenumerable
// ([LegacyUnenumerableNamedProperties]); none set on it, defined or deleted, nor the object made non-extensible (V8
// makes none with an interceptor so), nor its prototype changed. (…a name the global or its interface prototype object has
// of its own, above it on the chain, still its own here — as named-access-on-the-window-object/prototype.html, Chrome and
// Firefox have it: the literal visibility algorithm would hide it.) V8's own interceptor, not a Proxy: a strict script's
// assignment to a name declared nowhere is a ReferenceError, where V8, with a Proxy on the global's prototype chain, defines
// it from a script's own top level. (So is one to a name an element alone has, Chrome's: by the text, and in Firefox, the window has that name,
// and the assignment makes it its own.)
fn named_properties_object(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let template = named_properties_template(scope, args.get(2));
    // (…its prototype that of the function it is an instance of: an immutable one is set no other way)
    let Some(function) = template.get_function(scope) else { return };
    let Some(key) = v8::String::new(scope, "prototype") else { return };
    function.set(scope, key.into(), args.get(0));
    let Some(object) = function.new_instance(scope, &[]) else { return };
    object.set_internal_field(0, args.get(1).into());
    rv.set(object.into());
}
fn named_properties_template<'s>(scope: &mut v8::PinScope<'s, '_>, class_string: v8::Local<'_, v8::Value>) -> v8::Local<'s, v8::FunctionTemplate> {
    if let Some(t) = dom(scope).named_properties_template.clone() {
        return v8::Local::new(scope, t);
    }
    let function = v8::FunctionTemplate::new(scope, |_: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments<'_>, _: v8::ReturnValue<'_, v8::Value>| {});
    let t = function.instance_template(scope);
    t.set_internal_field_count(1);
    t.set_immutable_proto();
    let tag = v8::Symbol::get_to_string_tag(scope);
    t.set_with_attr(tag.into(), class_string.into(), v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM);
    t.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(properties_get)
            .setter(properties_set)
            .query(properties_query)
            .deleter(properties_delete)
            .definer(properties_define),
    );
    // (…a name that is an array index, `<div id=0>`, a key V8 hands the indexed handler)
    type Scope<'a, 'b, 'c> = &'a mut v8::PinScope<'b, 'c>;
    t.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new()
            .getter(|scope: Scope<'_, '_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>| {
                let name = index_name(scope, index);
                properties_get(scope, name, args, rv)
            })
            .setter(|scope: Scope<'_, '_, '_>, index: u32, value: v8::Local<'_, v8::Value>, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, ()>| {
                let name = index_name(scope, index);
                properties_set(scope, name, value, args, rv)
            })
            .query(|scope: Scope<'_, '_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Integer>| {
                let name = index_name(scope, index);
                properties_query(scope, name, args, rv)
            })
            .deleter(|scope: Scope<'_, '_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Boolean>| {
                let name = index_name(scope, index);
                properties_delete(scope, name, args, rv)
            })
            .definer(|scope: Scope<'_, '_, '_>, index: u32, descriptor: &v8::PropertyDescriptor, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, ()>| {
                let name = index_name(scope, index);
                properties_define(scope, name, descriptor, args, rv)
            }),
    );
    dom(scope).named_properties_template = Some(v8::Global::new(scope, function));
    function
}
fn index_name<'s>(scope: &mut v8::PinScope<'s, '_>, index: u32) -> v8::Local<'s, v8::Name> {
    v8::Integer::new_from_unsigned(scope, index).to_string(scope).expect("a number has a string").into()
}
// (…the implementation asked first: a read of a global there is none of, a `typeof Foo`, comes here, and it knows the names
// its elements have)
fn properties_named<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'_, v8::Name>, args: &v8::PropertyCallbackArguments<'_>) -> Option<v8::Local<'s, v8::Value>> {
    let name = v8::Local::<v8::String>::try_from(key).ok()?;
    let holder = args.holder();
    let f = holder.get_internal_field(scope, 0).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())?;
    let undefined = v8::undefined(scope).into();
    let value = f.call(scope, undefined, &[name.into()]).filter(|v| !v.is_null_or_undefined())?;
    visible(scope, holder, name)?.then_some(value)
}
fn properties_get(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    let Some(value) = properties_named(scope, key, &args) else { return v8::Intercepted::kNo };
    rv.set(value);
    v8::Intercepted::kYes
}
fn properties_query(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    if properties_named(scope, key, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set(v8::Integer::new(scope, v8::PropertyAttribute::DONT_ENUM.as_u32() as i32));
    v8::Intercepted::kYes
}
// (An ordinary [[Set]]: a setter it inherits, `__proto__`'s, runs, and no property is made of any other name.)
fn properties_set(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    value: v8::Local<'_, v8::Value>,
    args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    let holder = args.holder();
    let set = inherited_setter(scope, holder, key).and_then(|f| f.call(scope, holder.into(), &[value]));
    rv.set_bool(set.is_some());
    v8::Intercepted::kYes
}
fn inherited_setter<'s>(scope: &mut v8::PinScope<'s, '_>, holder: v8::Local<'_, v8::Object>, key: v8::Local<'_, v8::Name>) -> Option<v8::Local<'s, v8::Function>> {
    let set = v8::String::new(scope, "set")?;
    let mut proto = holder.get_prototype(scope)?;
    while let Ok(o) = v8::Local::<v8::Object>::try_from(proto) {
        if let Ok(descriptor) = v8::Local::<v8::Object>::try_from(o.get_own_property_descriptor(scope, key)?) {
            // (…its own `set`, which a data property's has none of)
            if !descriptor.has_own_property(scope, set.into())? {
                return None;
            }
            return v8::Local::<v8::Function>::try_from(descriptor.get(scope, set.into())?).ok();
        }
        proto = o.get_prototype(scope)?;
    }
    None
}
fn properties_delete(_scope: &mut v8::PinScope<'_, '_>, _key: v8::Local<'_, v8::Name>, _args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    rv.set_bool(false);
    v8::Intercepted::kYes
}
fn properties_define(
    _scope: &mut v8::PinScope<'_, '_>,
    _key: v8::Local<'_, v8::Name>,
    _descriptor: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    rv.set_bool(false);
    v8::Intercepted::kYes
}

// The implementation's answer for index `i` of the object the interceptor runs on: its item, or None where it does not
// support the index (or threw, which propagates).
fn item<'s>(scope: &mut v8::PinScope<'s, '_>, holder: v8::Local<'_, v8::Object>, i: u32) -> Option<v8::Local<'s, v8::Value>> {
    let f = holder.get_internal_field(scope, 0).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())?;
    let undefined = v8::undefined(scope).into();
    let index = v8::Integer::new_from_unsigned(scope, i).into();
    f.call(scope, undefined, &[index]).filter(|v| !v.is_null())
}
fn length(scope: &mut v8::PinScope<'_, '_>, args: &v8::PropertyCallbackArguments<'_>) -> u32 {
    let Some(f) = args.holder().get_internal_field(scope, 1).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok()) else {
        return 0;
    };
    let undefined = v8::undefined(scope).into();
    f.call(scope, undefined, &[]).and_then(|v| v.uint32_value(scope)).unwrap_or(0)
}

fn get(scope: &mut v8::PinScope<'_, '_>, i: u32, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    match item(scope, args.holder(), i) {
        Some(value) => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

// (…no index set, and none defined: refused — V8 throws a TypeError where its caller throws on a refusal)
fn set(
    _scope: &mut v8::PinScope<'_, '_>,
    _i: u32,
    _value: v8::Local<'_, v8::Value>,
    _args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    rv.set_bool(false);
    v8::Intercepted::kYes
}
fn define(
    _scope: &mut v8::PinScope<'_, '_>,
    _i: u32,
    _descriptor: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    rv.set_bool(false);
    v8::Intercepted::kYes
}

fn query(scope: &mut v8::PinScope<'_, '_>, i: u32, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    if i >= length(scope, &args) {
        return v8::Intercepted::kNo;
    }
    rv.set(v8::Integer::new(scope, v8::PropertyAttribute::READ_ONLY.as_u32() as i32));
    v8::Intercepted::kYes
}

// (…a supported index not deleted, an unsupported one the ordinary deletion)
fn delete(scope: &mut v8::PinScope<'_, '_>, i: u32, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    if i >= length(scope, &args) {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}

fn enumerate(scope: &mut v8::PinScope<'_, '_>, args: v8::PropertyCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Array>) {
    let n = length(scope, &args);
    let indices: Vec<v8::Local<v8::Value>> = (0..n).map(|i| v8::Integer::new_from_unsigned(scope, i).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &indices));
}
