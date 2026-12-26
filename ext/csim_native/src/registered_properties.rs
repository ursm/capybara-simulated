// The custom properties a document's scripts registered (css-properties-values-api-1 §4 `CSS.registerProperty()`): its
// [[registeredPropertySet]], which its style engine cascades by, over the `@property` rules of its sheets.

use cssparser::{Parser, ParserInput, SourceLocation};
use style::custom_properties::{self, SpecifiedValue};
use style::properties_and_values::registry::PropertyRegistration;
use style::properties_and_values::rule::{Descriptors, Inherits, PropertyRegistrationError, PropertyRuleName, SyntaxDescriptor};
use style::servo_arc::Arc;
use style::Atom;

// What `registerProperty()` throws: a DOMException's name and message (Chrome's).
type Refused = (&'static str, &'static str);

// "Register a custom property" — as both browsers do, where the draft lets a typed property go without an initial value
// (the guaranteed-invalid one): `initial` is required where `syntax` is not `*`.
fn registration(registered: &[PropertyRegistration], name: &str, syntax: &str, inherits: bool, initial: Option<&str>, base: &str) -> Result<PropertyRegistration, Refused> {
    let syntax_error = |message| ("SyntaxError", message);
    let name = custom_properties::parse_name(name).map_err(|_| syntax_error("Custom property names must start with '--'."))?;
    let name = Atom::from(name);
    if registered.iter().any(|r| r.name.0 == name) {
        return Err(("InvalidModificationError", "The name provided has already been registered."));
    }
    let syntax = SyntaxDescriptor::from_str(syntax, false)
        .map_err(|_| syntax_error("The syntax provided is not a valid custom property syntax."))?;
    let unparsed = syntax_error("The initial value provided does not parse for the given syntax.");
    let url_data = crate::cssom_decl::url_data(base);
    let initial_value = initial.map(|text| {
        let mut input = ParserInput::new(text);
        let value = Parser::new(&mut input).parse_entirely(|input| {
            input.skip_whitespace();
            SpecifiedValue::parse(input, None, &url_data)
        });
        value.map(Arc::new).map_err(|_| unparsed)
    });
    let initial_value = initial_value.transpose()?;
    PropertyRegistration::validate_initial_value(&syntax, initial_value.as_deref()).map_err(|error| match error {
        PropertyRegistrationError::NoInitialValue => syntax_error("An initial value must be provided if the syntax is not '*'."),
        PropertyRegistrationError::InvalidInitialValue => unparsed,
        PropertyRegistrationError::InitialValueNotComputationallyIndependent => {
            syntax_error("The initial value provided is not computationally independent.")
        }
    })?;
    Ok(PropertyRegistration {
        name: PropertyRuleName(name),
        descriptors: Descriptors {
            syntax: Some(syntax),
            inherits: Some(if inherits { Inherits::True } else { Inherits::False }),
            initial_value,
        },
        url_data,
        source_location: SourceLocation { line: 0, column: 0 },
    })
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "registerProperty", register_property_op);
}
// __dom.registerProperty(name, syntax, inherits, initialValue) -> the calling realm's document has the custom property
// registered (`registration`), and its style engine styles by it; or the `[name, message]` of the DOMException it is
// refused with.
fn register_property_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let (name, syntax) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let inherits = args.get(2).is_true();
    let initial = (!args.get(3).is_undefined()).then(|| args.get(3).to_rust_string_lossy(scope));
    let base = crate::document_init::api_base_url(scope, cid);
    let arena = crate::dom::realm(scope, cid);
    match registration(&arena.registered_properties, &name, &syntax, inherits, initial.as_deref(), &base) {
        Ok(registration) => {
            arena.registered_properties.push(registration.clone());
            arena.rules_handed(cid);
            if let Some(engine) = crate::dom::dom(scope).styles.get_mut(&cid) {
                engine.register_property(registration);
            }
        }
        Err((error, message)) => {
            let items = [error, message].map(|text| v8::String::new(scope, text).map_or_else(|| v8::undefined(scope).into(), Into::into));
            rv.set(v8::Array::new_with_elements(scope, &items).into());
        }
    }
}
