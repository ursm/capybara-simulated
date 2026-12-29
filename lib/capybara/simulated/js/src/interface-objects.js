// The interface objects of the interfaces a realm makes as it first needs them (generated/bindings.js
// `LAZY_ELEMENT_INTERFACES`, `LAZY_INTERFACES`): each what a page reads off the global, ahead of the interface's class —
// which a page that walks its globals (a module bundler's copy of `globalThis`, property by property) would have the realm
// make, every member of each, to be given objects it never looks into. So the class — an object of it made, its prototype
// reached — comes as the interface object is first asked for one of the things the class has: its `prototype`, a constant,
// a static member, each a data property all along (dom.rs `defineLazyData`), or its [[Construct]].
//
// A function bound to steps that construct the class: what ECMAScript has with no `prototype` of its own to be in the way of
// one made later, and hands `new.target` on, a page's subclass's or its own.
import { lazyInterfaceObject } from './generated/bindings.js';
import { dom, listEach, realmHooks } from './engine.js';
import { Event, EventTarget } from './events.js';
import { objectDefineProperty, objectKeys, objectSetPrototypeOf, reflectApply, reflectConstruct } from './intrinsics.js';

const FunctionPrototype = Function.prototype, functionBind = FunctionPrototype.bind, ordinaryHasInstance = FunctionPrototype[Symbol.hasInstance];
// The attributes of an interface object's properties (Web IDL §3.7.1, §3.7.5, §3.7.7), as V8 numbers them.
const READ_ONLY = 1, DONT_DELETE = 4;
export const DONT_ENUM = 2;
const PROTOTYPE = ['prototype'], CONSTRUCTOR = ['constructor'];

// Each interface object by its name — those of the interfaces every realm is made with that one here inherits, too — and
// what answers each lazy one's class.
const objects = { __proto__: null, Event, EventTarget }, classes = { __proto__: null };
export function registerInterfaceObject(name, iface) { objects[name] = iface; }
export function registerLazyInterfaces(names, classOf) { listEach(names, (name) => { classes[name] = classOf; }); }

const interfaceObject = (name) => objects[name] ??= lazyInterfaceObject(name, makeInterfaceObject, construct);
const classOf = (name) => classes[name](name);
// (…of the interface object itself where that is what `new` was of: a bound function hands on what it is bound to)
const steps = { __proto__: null };
const construct = (name, args, newTarget) => {
  const iface = classOf(name);
  return reflectConstruct(iface, args, newTarget === steps[name] ? iface : newTarget);
};
function makeInterfaceObject(Steps, parent, length, constants, statics) {
  const name = Steps.name;
  steps[name] = Steps;
  // (…a bound function's `instanceof` is that of what it is bound to, which has no prototype of the interface's)
  objectDefineProperty(Steps, Symbol.hasInstance, { __proto__: null, value: (o) => reflectApply(ordinaryHasInstance, classOf(name), [o]) });
  objectSetPrototypeOf(Steps, parent === null ? FunctionPrototype : interfaceObject(parent));
  const object = reflectApply(functionBind, Steps, [undefined]);
  dom.markPlatformFunction(object);
  objectDefineProperty(object, 'name', { __proto__: null, value: name });
  if (length !== 0) objectDefineProperty(object, 'length', { __proto__: null, value: length });
  const member = (key) => classOf(name)[key];
  dom.defineLazyData(object, PROTOTYPE, member, READ_ONLY | DONT_ENUM | DONT_DELETE);
  if (constants.length !== 0) dom.defineLazyData(object, constants, member, READ_ONLY | DONT_DELETE);
  // (…but for the static members a worker's has not)
  if (statics.length !== 0) dom.defineLazyData(object, realmHooks.exposedMembers?.(name, statics) ?? statics, member, 0);
  return object;
}

// The global's property of each of `names`: its interface object.
export function exposeLazyInterfaces(names) {
  dom.defineLazyData(globalThis, names, interfaceObject, DONT_ENUM);
}
// The class `iface` of the interface `name` just made: its prototype's `constructor` the interface object.
export function interfaceMade(name, iface) {
  dom.defineLazyData(iface.prototype, CONSTRUCTOR, () => interfaceObject(name), DONT_ENUM);
}
export function interfacesMade(interfaces) {
  listEach(objectKeys(interfaces), (name) => interfaceMade(name, interfaces[name]));
  return interfaces;
}
