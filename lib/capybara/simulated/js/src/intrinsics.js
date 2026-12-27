// The ECMAScript statics the bindings call once the realm runs a page's script — each read off its namespace or its
// constructor's prototype here, as the bundle loads into the snapshot, before any page exists. The namespaces themselves
// are the realm's own (script/build_bridge.mjs passes them in), but their members are a page's to replace: a page's
// `Reflect.get` would be handed a cross-origin window's raw global, a page's `Object.keys` a Proxy's target, a page's
// `Object.prototype.hasOwnProperty` the object asked about. So no function of the bindings reads one at call time
// (script/check_bridge_statics.mjs holds them to it): a static read inside a function is one of these.
export const reflectApply = Reflect.apply;
export const reflectConstruct = Reflect.construct;
export const reflectDefineProperty = Reflect.defineProperty;
export const reflectDeleteProperty = Reflect.deleteProperty;
export const reflectGet = Reflect.get;
export const reflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor;
export const reflectGetPrototypeOf = Reflect.getPrototypeOf;
export const reflectHas = Reflect.has;
export const reflectIsExtensible = Reflect.isExtensible;
export const reflectOwnKeys = Reflect.ownKeys;
export const reflectSet = Reflect.set;
export const reflectSetPrototypeOf = Reflect.setPrototypeOf;

export const objectAssign = Object.assign;
export const objectCreate = Object.create;
export const objectDefineProperties = Object.defineProperties;
export const objectDefineProperty = Object.defineProperty;
export const objectEntries = Object.entries;
export const objectFreeze = Object.freeze;
export const objectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
export const objectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
export const objectGetOwnPropertyNames = Object.getOwnPropertyNames;
export const objectGetPrototypeOf = Object.getPrototypeOf;
export const objectHasOwn = Object.hasOwn;
export const objectKeys = Object.keys;
export const objectSetPrototypeOf = Object.setPrototypeOf;
export const objectValues = Object.values;
export const objectHasOwnProperty = Object.prototype.hasOwnProperty;
export const objectToString = Object.prototype.toString;
export const objectPrototype = Object.prototype;

export const jsonParse = JSON.parse;
export const jsonStringify = JSON.stringify;

export const arrayIsArray = Array.isArray;
export const arrayJoin = Array.prototype.join;
export const arrayValues = Array.prototype.values;

export const symbolFor = Symbol.for;

export const arrayBufferIsView = ArrayBuffer.isView;

export const numberIsFinite = Number.isFinite;
export const numberIsNaN = Number.isNaN;
export const numberIsSafeInteger = Number.isSafeInteger;

export const stringFromCharCode = String.fromCharCode;

export const mathAbs = Math.abs;
export const mathAtan2 = Math.atan2;
export const mathCeil = Math.ceil;
export const mathFloor = Math.floor;
export const mathFround = Math.fround;
export const mathMax = Math.max;
export const mathMin = Math.min;
export const mathRound = Math.round;
export const mathTrunc = Math.trunc;


// The methods of String.prototype's whose names Array.prototype's share — `slice`, `indexOf`, `includes`, … — taken as
// the bundle loads, for a string: a call of one by name the build check can't tell from an array's, which it forbids
// (script/check_bridge_statics.mjs); the string's other methods are no array's and stay called by name.
const stringProto = String.prototype;
const stringProtoAt = stringProto.at, stringProtoConcat = stringProto.concat, stringProtoIncludes = stringProto.includes;
const stringProtoIndexOf = stringProto.indexOf, stringProtoLastIndexOf = stringProto.lastIndexOf;
const stringProtoSlice = stringProto.slice;
export const stringAt = (s, i) => reflectApply(stringProtoAt, s, [i]);
export const stringConcat = (s, t) => reflectApply(stringProtoConcat, s, [t]);
export const stringIncludes = (s, t, from) => reflectApply(stringProtoIncludes, s, [t, from]);
export const stringIndexOf = (s, t, from) => reflectApply(stringProtoIndexOf, s, [t, from]);
export const stringLastIndexOf = (s, t, from) => reflectApply(stringProtoLastIndexOf, s, from === undefined ? [t] : [t, from]);
export const stringSlice = (s, start, end) => reflectApply(stringProtoSlice, s, [start, end]);
// …and its others the bindings call, taken likewise: a call of one by name is a page's method called too (the build check
// forbids those as well). None takes a pattern: String.prototype's `replace`, `split`, `match` and the like look the
// pattern's @@replace / @@split / @@match up — on String.prototype for a string, where a page may define one — and a
// RegExp's run its `exec` and read its flags through RegExp.prototype; so a match is `regExpExec`'s, the builtin exec,
// which reads no more than the regexp's own `lastIndex`, and a replacement is written out (`stringReplaceAll`).
const stringProtoStartsWith = stringProto.startsWith, stringProtoEndsWith = stringProto.endsWith;
const stringProtoCharCodeAt = stringProto.charCodeAt, stringProtoTrim = stringProto.trim;
const stringProtoToLowerCase = stringProto.toLowerCase, stringProtoToUpperCase = stringProto.toUpperCase;
const stringProtoIsWellFormed = stringProto.isWellFormed, stringProtoToWellFormed = stringProto.toWellFormed;
const NONE = Object.freeze([]);
export const stringStartsWith = (s, t) => reflectApply(stringProtoStartsWith, s, [t]);
export const stringEndsWith = (s, t) => reflectApply(stringProtoEndsWith, s, [t]);
export const stringCharCodeAt = (s, i) => reflectApply(stringProtoCharCodeAt, s, [i]);
export const stringTrim = (s) => reflectApply(stringProtoTrim, s, NONE);
export const stringToLowerCase = (s) => reflectApply(stringProtoToLowerCase, s, NONE);
export const stringToUpperCase = (s) => reflectApply(stringProtoToUpperCase, s, NONE);
export const stringIsWellFormed = (s) => reflectApply(stringProtoIsWellFormed, s, NONE);
export const stringToWellFormed = (s) => reflectApply(stringProtoToWellFormed, s, NONE);
// (…every occurrence of `from` in `s` replaced by `to`, as `replaceAll` replaces a string's — an empty one before each code
// unit and at the end)
export function stringReplaceAll(s, from, to) {
  if (from.length === 0) {
    let out = to;
    for (let i = 0; i < s.length; i++) out += s[i] + to;
    return out;
  }
  let at = stringIndexOf(s, from);
  if (at === -1) return s;
  let out = '', done = 0;
  for (; at !== -1; at = stringIndexOf(s, from, done)) {
    out += stringSlice(s, done, at) + to;
    done = at + from.length;
  }
  return out + stringSlice(s, done);
}
const regExpProtoExec = RegExp.prototype.exec;
export const regExpExec = (re, s) => reflectApply(regExpProtoExec, re, [s]);
export const regExpTest = (re, s) => regExpExec(re, s) !== null;

// A typed array's kind, length and views — %TypedArray%.prototype's accessors and methods taken as the bundle loads,
// which a page's replacement would be handed the bindings' bytes by — and one made of a list's elements by index (as
// `TypedArray.from(list)` would through the list's iterator, a page's to replace). `typedArrayKind` is the array's
// constructor name, or undefined for anything that is no typed array.
const typedArrayProto = Object.getPrototypeOf(Uint8Array.prototype);
const typedArrayTag = Object.getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get;
const typedArrayLengthGet = Object.getOwnPropertyDescriptor(typedArrayProto, 'length').get;
const typedArrayProtoSubarray = typedArrayProto.subarray, typedArrayProtoSet = typedArrayProto.set;
const typedArrayProtoFill = typedArrayProto.fill;
const TYPED_ARRAYS = {
  __proto__: null,
  Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array,
  BigInt64Array, BigUint64Array
};
export const typedArrayKind = (v) => reflectApply(typedArrayTag, v, []);
export const typedArrayLength = (v) => reflectApply(typedArrayLengthGet, v, []);
export const typedArraySubarray = (v, start, end) => reflectApply(typedArrayProtoSubarray, v, [start, end]);
export const typedArraySet = (v, source, offset) => reflectApply(typedArrayProtoSet, v, [source, offset]);
export const typedArrayFill = (v, value, start, end) => reflectApply(typedArrayProtoFill, v, [value, start, end]);
export const typedArrayConstructorOf = (v) => TYPED_ARRAYS[typedArrayKind(v)];
// …and an ArrayBufferView's buffer, offset and length — a typed array's or a DataView's, by the internal slots its
// accessors read (as Web IDL's BufferSource reads them, a page's getters never) — and an ArrayBuffer's length; a view of
// bytes over a view's own window; a WeakRef's target; and an object watched by a FinalizationRegistry — `held` handed to
// its cleanup once it is collected — or watched no more.
const typedArrayBufferGet = Object.getOwnPropertyDescriptor(typedArrayProto, 'buffer').get;
const typedArrayByteOffsetGet = Object.getOwnPropertyDescriptor(typedArrayProto, 'byteOffset').get;
const typedArrayByteLengthGet = Object.getOwnPropertyDescriptor(typedArrayProto, 'byteLength').get;
const dataViewBufferGet = Object.getOwnPropertyDescriptor(DataView.prototype, 'buffer').get;
const dataViewByteOffsetGet = Object.getOwnPropertyDescriptor(DataView.prototype, 'byteOffset').get;
const dataViewByteLengthGet = Object.getOwnPropertyDescriptor(DataView.prototype, 'byteLength').get;
const arrayBufferByteLengthGet = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get;
const weakRefDerefOf = WeakRef.prototype.deref;
const registryRegister = FinalizationRegistry.prototype.register, registryUnregister = FinalizationRegistry.prototype.unregister;
const viewGet = (typed, data, v) => reflectApply(typedArrayKind(v) === undefined ? data : typed, v, []);
export const viewBuffer = (v) => viewGet(typedArrayBufferGet, dataViewBufferGet, v);
export const viewByteOffset = (v) => viewGet(typedArrayByteOffsetGet, dataViewByteOffsetGet, v);
export const viewByteLength = (v) => viewGet(typedArrayByteLengthGet, dataViewByteLengthGet, v);
export const bytesOfView = (v, Bytes = Uint8Array) => new Bytes(viewBuffer(v), viewByteOffset(v), viewByteLength(v));
// (…a SharedArrayBuffer's length its own getter's: the realm installs its constructor after the snapshot is made)
export function byteLengthOf(v) {
  if (arrayBufferIsView(v)) return viewByteLength(v);
  try {
    return reflectApply(arrayBufferByteLengthGet, v, []);
  } catch {
    return v.byteLength;
  }
}
export const weakRefDeref = (ref) => reflectApply(weakRefDerefOf, ref, []);
export const watchCollection = (registry, object, held) => reflectApply(registryRegister, registry, [object, held, object]);
export const unwatchCollection = (registry, object) => reflectApply(registryUnregister, registry, [object]);
export function typedArrayOf(TypedArray, list, map) {
  const n = arrayIsArray(list) ? list.length : typedArrayLength(list), out = new TypedArray(n);
  for (let i = 0; i < n; i++) out[i] = map === undefined ? list[i] : map(list[i], i);
  return out;
}

// The bindings' own collections — what they keep a realm's state in, which a page must not read nor be handed: a Map,
// a Set, a WeakMap or a WeakSet whose methods are the ones the bundle took as it loaded (on a prototype of its own, no
// prototype above it a page could reach but the collection's own), and whose iterators step by the `next` the bundle
// took too — none of `Map.prototype`'s, `Set.prototype`'s or `%MapIteratorPrototype%`'s a page may have replaced is
// called with the collection or its contents. Made empty, or of an array's elements, or of another collection's.
const mapProto = Map.prototype, setProto = Set.prototype, weakMapProto = WeakMap.prototype, weakSetProto = WeakSet.prototype;
const mapEntries = mapProto.entries, mapKeys = mapProto.keys, mapValues = mapProto.values, mapForEach = mapProto.forEach;
const setValues = setProto.values, setForEach = setProto.forEach, setAdd = setProto.add, mapSet = mapProto.set;
const mapIteratorNext = Object.getPrototypeOf(new Map().entries()).next;
const setIteratorNext = Object.getPrototypeOf(new Set().values()).next;
const sizeOf = (proto) => Object.getOwnPropertyDescriptor(proto, 'size').get;
const iterating = (native, next) => {
  const it = { __proto__: null, next: () => reflectApply(next, native, []) };
  it[Symbol.iterator] = () => it;
  return it;
};
// (…each method its own property, as the namespace's are, and the prototype frozen: an internal collection a page came
// to hold would still change none of them)
function ownMethods(proto, methods, size) {
  for (const name of Reflect.ownKeys(methods)) {
    Object.defineProperty(proto, name, { __proto__: null, value: methods[name], writable: false, enumerable: false, configurable: false });
  }
  if (size) Object.defineProperty(proto, 'size', { __proto__: null, get: size, enumerable: false, configurable: false });
  Object.freeze(proto);
}
// (…filled from `items`: an array's elements by index, a Map's entries or a Set's members by the `forEach` taken here —
// never by an iterator a page may have replaced — or another iterable of the bindings' own by its iterator)
function fill(collection, items, add, pairs) {
  if (items === undefined || items === null) return;
  if (arrayIsArray(items)) {
    for (let i = 0; i < items.length; i++) {
      if (pairs) reflectApply(add, collection, [items[i][0], items[i][1]]);
      else reflectApply(add, collection, [items[i]]);
    }
  } else if (items instanceof Map) {
    reflectApply(mapForEach, items, [(v, k) => { if (pairs) reflectApply(add, collection, [k, v]); else reflectApply(add, collection, [[k, v]]); }]);
  } else if (items instanceof Set) {
    reflectApply(setForEach, items, [(v) => { reflectApply(add, collection, [v]); }]);
  } else {
    // (…any other iterable, the bindings' own — an internal collection's iterator, a generator of theirs)
    for (const item of items) {
      if (pairs) reflectApply(add, collection, [item[0], item[1]]);
      else reflectApply(add, collection, [item]);
    }
  }
}
export class InternalMap extends Map {
  constructor(items) {
    super();
    fill(this, items, mapSet, true);
  }
}
ownMethods(InternalMap.prototype, {
  get: mapProto.get, set: mapSet, has: mapProto.has, delete: mapProto.delete, clear: mapProto.clear, forEach: mapForEach,
  keys() { return iterating(reflectApply(mapKeys, this, []), mapIteratorNext); },
  values() { return iterating(reflectApply(mapValues, this, []), mapIteratorNext); },
  entries() { return iterating(reflectApply(mapEntries, this, []), mapIteratorNext); },
  [Symbol.iterator]() { return iterating(reflectApply(mapEntries, this, []), mapIteratorNext); }
}, sizeOf(mapProto));
export class InternalSet extends Set {
  constructor(items) {
    super();
    fill(this, items, setAdd, false);
  }
}
ownMethods(InternalSet.prototype, {
  add: setAdd, has: setProto.has, delete: setProto.delete, clear: setProto.clear, forEach: setForEach,
  keys() { return iterating(reflectApply(setValues, this, []), setIteratorNext); },
  values() { return iterating(reflectApply(setValues, this, []), setIteratorNext); },
  [Symbol.iterator]() { return iterating(reflectApply(setValues, this, []), setIteratorNext); }
}, sizeOf(setProto));
export class InternalWeakMap extends WeakMap {
  constructor() {
    super();
  }
}
ownMethods(InternalWeakMap.prototype, { get: weakMapProto.get, set: weakMapProto.set, has: weakMapProto.has, delete: weakMapProto.delete });
export class InternalWeakSet extends WeakSet {
  constructor() {
    super();
  }
}
ownMethods(InternalWeakSet.prototype, { add: weakSetProto.add, has: weakSetProto.has, delete: weakSetProto.delete });

// `fn` named `name` — what a function the bindings make for the platform answers for `name`, where the function it is
// made of has another: an attribute's getter `get x`, an operation's `x`.
export function named(fn, name) {
  objectDefineProperty(fn, 'name', { __proto__: null, value: name, writable: false, enumerable: false, configurable: true });
  return fn;
}
