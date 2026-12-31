// Trusted Types (https://w3c.github.io/trusted-types/dist/spec/): the values a page's policies make of its strings —
// TrustedHTML, TrustedScript, TrustedScriptURL — the policies and their factory (`trustedTypes`), and what an injection sink
// takes of the value a page hands it ("get Trusted Type compliant string"): what a Content Security Policy requires of it is
// the engine's (trusted_types.rs).
//
// A sink's string on a page no policy of whose isolate requires Trusted Types is itself, by one word read (`plain`). The
// interfaces are made as a realm first needs them (interface-objects.js), as the Sanitizer is.
import { asciiLower } from './ascii.js';
import { HTML_NS } from './constants.js';
import { dom, hooksOf, hostSteps, listAt, listConcat, listJoin, listMap, realmGlobalOf, realmHooks } from './engine.js';
import { GEN_TRUSTED_TYPES } from './generated/engine/dom.js';
import { LAZY_INTERFACES, trustedTypesDefinitions } from './generated/bindings.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { InternalSet, objectSetPrototypeOf, reflectApply, stringIndexOf, stringSlice } from './intrinsics.js';
import { isHtmlDocument } from './mime.js';
import { nodeDocumentOf } from './native-query-shadow.js';
import { localNameOf, namespaceOf, nidOf } from './node-identity.js';
import { PLATFORM, makeSlots, registerInterfacesMadeAsAsked, slotsOf, toDOMString, toUSVString } from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.trustedTypes), (name) => (o) => slotsOf(o, name) !== undefined);
let made = null;
registerLazyInterfaces(LAZY_INTERFACES.trustedTypes, (name) => (made ??= makeInterfaces())[name]);

// ── The sinks ──

const HTML = 'TrustedHTML', SCRIPT = 'TrustedScript', SCRIPT_URL = 'TrustedScriptURL';

// Whether `value` is a string no policy has a say of.
const plain = (value) => typeof value === 'string' && dom.generations[GEN_TRUSTED_TYPES] === 0;

// The string `value` — converted to its member's type already, a string, a trusted value or null — is at a sink that takes
// values of `type`: `node`'s, or this realm's own (a null `node`) — or a TypeError, the member's as any it throws, where the
// default policy and the violation are its document's realm's.
export const trustedHTML = (node, value, sink) => (plain(value) ? value : compliant(HTML, node, value, sink));
export const trustedScript = (node, value, sink) => (plain(value) ? value : compliant(SCRIPT, node, value, sink));
export const trustedScriptURL = (node, value, sink) => (plain(value) ? value : compliant(SCRIPT_URL, node, value, sink));
function compliant(type, node, value, sink) {
  const trusted = slotsOf(value, type);
  if (trusted !== undefined) return trusted.data;
  const input = trustedText(value), realm = dom.trustedTypesRequired(node === null ? undefined : nidOf(node));
  if (realm === undefined || input === null) return input;
  const trustedString = hooksOf(realmGlobalOf(realm)).trustedString(type, input, sink);
  if (trustedString === null) throw new TypeError(`This document requires '${type}' assignment at '${sink}'. The action has been blocked.`);
  return trustedString;
}
// …that of a value a member takes that asks nothing of it: a trusted value's text.
export function trustedText(value) {
  if (typeof value === 'string') return value;
  return (slotsOf(value, HTML) ?? slotsOf(value, SCRIPT) ?? slotsOf(value, SCRIPT_URL))?.data ?? value;
}
// …the text a script element's own sinks (`text`, `textContent`, `innerText`) give it, which it is prepared with no more
// asked of (§4.1.2.2 "update script trustedness"), whenever its document came to require Trusted Types.
export function trustedScriptText(script, value, sink) {
  const text = trustedScript(script, value, sink);
  dom.setScriptText(nidOf(script), text);
  return text;
}
// …of the markups `document.write()` is handed, joined: a sink's but where each is a TrustedHTML.
export function trustedMarkup(doc, values, sink) {
  if (values.length === 1) return trustedHTML(doc, listAt(values, 0), sink);
  let trusted = true;
  const markup = listJoin(listMap(values, (value) => {
    if (slotsOf(value, HTML) === undefined) trusted = false;
    return trustedText(value);
  }), '');
  return trusted ? markup : trustedHTML(doc, markup, sink);
}
// …an attribute's of the element `el` ("get Trusted Type compliant attribute value"): what it is a sink of the engine's to
// say (`trustedAttribute`) — asked where the engine has a member's write come here (attributes.rs `TRUST_ASKED`), so a page
// with no such policy pays nothing for it. `name` as a member is handed it — `setAttribute()`'s, or `setAttributeNS()`'s qualified one, in
// `namespace`, where `qualified` — one the member refuses, a prefix of no namespace's, no sink.
export function trustedAttribute(el, namespace, name, value, qualified) {
  if (!qualified) return attributeValue(el, null, namespaceOf(el) === HTML_NS && isHtmlDocument(nodeDocumentOf(el)) ? asciiLower(name) : name, value);
  const colon = stringIndexOf(name, ':');
  if (namespace === '') namespace = null;
  return colon < 0 ? attributeValue(el, namespace, name, value) : namespace === null ? trustedText(value) : attributeValue(el, namespace, stringSlice(name, colon + 1), value);
}
// …and one the Attr `attr` of `el` — none for one of no element — is written.
export function trustedAttributeNode(el, attr, value) {
  return plain(value) || el == null ? value : attributeValue(el, namespaceOf(attr), localNameOf(attr), value);
}
function attributeValue(el, namespace, name, value) {
  const sink = dom.trustedAttribute(namespaceOf(el), localNameOf(el), name, namespace);
  return sink === null ? trustedText(value) : compliant(sink[0], el, value, sink[1]);
}

// "Get Trusted Type compliant string", past the values that are of the type, of this realm's global, which requires them:
// null where it is to throw.
realmHooks.trustedString = (type, input, sink) => throughDefaultPolicy(type, input, sink) ?? (dom.trustedTypesMismatch(sink, input) ? null : input);
// "Process value with a default policy": null for none, or one that makes nothing of it.
realmHooks.throughDefaultPolicy = throughDefaultPolicy;
function throughDefaultPolicy(type, input, sink) {
  const policy = policies === null ? null : factoryOf(policies).defaultPolicy;
  const answer = policy === null ? null : policyValue(slotsOf(policy, 'TrustedTypePolicy'), type, input, [type, sink]);
  return answer ?? null;
}
// (…the engine's, of the strings a script's text, an `eval` and a `javascript:` URL are)
hostSteps.trustedScript = (realm, input, sink) => hooksOf(realmGlobalOf(realm)).throughDefaultPolicy(SCRIPT, input, sink);

// ── The policies ──

const CALLBACKS = { __proto__: null, TrustedHTML: 'createHTML', TrustedScript: 'createScript', TrustedScriptURL: 'createScriptURL' };
// "Get Trusted Type policy value": undefined where the policy has no callback of the type, else the string or the null it
// answers.
function policyValue(policy, type, input, args) {
  const callback = policy[CALLBACKS[type]];
  if (callback === undefined) return undefined;
  const answer = reflectApply(callback, undefined, listConcat([input], args));
  if (answer === null || answer === undefined) return null;
  return type === SCRIPT_URL ? toUSVString(answer) : toDOMString(answer);
}
function create(policy, type, input, args) {
  const answer = policyValue(slotsOf(policy, 'TrustedTypePolicy'), type, input, args);
  if (answer === undefined) {
    throw new TypeError(`Failed to execute '${CALLBACKS[type]}' on 'TrustedTypePolicy': Policy ${policy.name}'s TrustedTypePolicyOptions did not specify a '${CALLBACKS[type]}' member.`);
  }
  return trustedValue(type, answer ?? '');
}
// (…a TrustedScript an object V8 takes as code)
function trustedValue(type, data) {
  const { prototype } = (made ??= makeInterfaces())[type];
  const object = objectSetPrototypeOf(type === SCRIPT ? dom.trustedScriptObject(data) : {}, prototype);
  return makeSlots(object, type, { data }).owner;
}

let policies = null;
const factoryOf = (o) => slotsOf(o, 'TrustedTypePolicyFactory');
// The realm's factory: its global's `trustedTypes`.
export const trustedTypePolicies = () => (policies ??= new (made ??= makeInterfaces()).TrustedTypePolicyFactory(PLATFORM));

function createPolicy(factory, name, options) {
  const slots = factoryOf(factory), duplicate = slots.names.has(name);
  const refused = (why) => new TypeError(`Failed to execute 'createPolicy' on 'TrustedTypePolicyFactory': Policy "${name}" ${why}.`);
  if (dom.trustedTypePolicyBlocked(name, duplicate)) throw refused('disallowed');
  if (name === 'default' && slots.defaultPolicy !== null) throw refused('already exists');
  const policy = new made.TrustedTypePolicy(PLATFORM, name, options);
  if (name === 'default') slots.defaultPolicy = policy;
  slots.names.add(name);
  return policy;
}

const PROPERTIES = {
  __proto__: null,
  iframe: { __proto__: null, srcdoc: HTML },
  script: { __proto__: null, innerText: SCRIPT, src: SCRIPT_URL, text: SCRIPT, textContent: SCRIPT }
};

function makeInterfaces() {
  const define = trustedTypesDefinitions();
  const textOf = (type) => ({ stringify: (o) => slotsOf(o, type).data, toJSON: (o) => slotsOf(o, type).data });
  const is = (type) => (factory, value) => slotsOf(value, type) !== undefined;
  return interfacesMade({
    __proto__: null,
    TrustedHTML: define.defineTrustedHTML(textOf(HTML)),
    // (…one converted to a string told the engine, which knows a `Function`'s arguments by it)
    TrustedScript: define.defineTrustedScript({
      ...textOf(SCRIPT),
      stringify(o) {
        const { data } = slotsOf(o, SCRIPT);
        dom.trustedScriptRead(data);
        return data;
      }
    }),
    TrustedScriptURL: define.defineTrustedScriptURL(textOf(SCRIPT_URL)),
    TrustedTypePolicyFactory: define.defineTrustedTypePolicyFactory({
      init(slots) {
        slots.names = new InternalSet();
        slots.defaultPolicy = null;
        slots.emptyHTML = trustedValue(HTML, '');
        slots.emptyScript = trustedValue(SCRIPT, '');
      },
      createPolicy,
      isHTML: is(HTML),
      isScript: is(SCRIPT),
      isScriptURL: is(SCRIPT_URL),
      get_emptyHTML: (factory) => factoryOf(factory).emptyHTML,
      get_emptyScript: (factory) => factoryOf(factory).emptyScript,
      get_defaultPolicy: (factory) => factoryOf(factory).defaultPolicy,
      getAttributeType: (factory, tagName, attribute, elementNs, attrNs) =>
        dom.trustedAttribute(elementNs || HTML_NS, asciiLower(tagName), asciiLower(attribute), attrNs || null)?.[0] ?? null,
      getPropertyType(factory, tagName, property, elementNs) {
        if (property === 'innerHTML' || property === 'outerHTML') return HTML;
        return (elementNs || HTML_NS) === HTML_NS ? PROPERTIES[asciiLower(tagName)]?.[property] ?? null : null;
      }
    }),
    TrustedTypePolicy: define.defineTrustedTypePolicy({
      init(slots, name, options) {
        slots.name = name;
        slots.createHTML = options.createHTML;
        slots.createScript = options.createScript;
        slots.createScriptURL = options.createScriptURL;
      },
      createHTML: (policy, input, args) => create(policy, HTML, input, args),
      createScript: (policy, input, args) => create(policy, SCRIPT, input, args),
      createScriptURL: (policy, input, args) => create(policy, SCRIPT_URL, input, args)
    })
  });
}
