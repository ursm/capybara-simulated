// The values of the SVG DOM (SVG 2 §4.5, §4.6), generated from their IDL: the lists — SVGNumberList, SVGLengthList,
// SVGPointList, SVGTransformList and SVGStringList — and the objects the first four hold, a transform's SVGMatrix among
// them; the values an attribute has one of — SVGLength, SVGAngle, SVGPreserveAspectRatio, SVGRect, a number, an integer, a
// boolean, an enumeration — and the animated values all of them are in. Each reflects an attribute of its element both
// ways: it reads as the attribute has it now, and one changed writes the attribute, whose text is the engine's to parse and
// to write (svg_values.rs).
// `animVal` is one of its own, read-only: what an animation element has the attribute show (smil.rs), or its own value.
//
// An item of a list the page holds goes on being the item of its index as the attribute is set, takes its values, and one
// past the end is let go of ("synchronizing a list interface object"): the spec's text and Firefox's; Chrome makes an
// object anew each time one is asked for. Made as a realm first needs one of them (`svgValues`), as its SVG elements'
// interfaces are.
import { LAZY_INTERFACES, svgValuesDefinitions } from './generated/bindings.js';
import { DOMException } from './dom-exception.js';
import { dom, listBuild, listEach, listFlatMap, listIndexOf, listJoin, listLength, listMap, listSplice } from './engine.js';
import { matrix2DComponents, method2D, product2D } from './geometry.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { mathFround, mathMax, mathMin, stringIndexOf, stringSlice, typedArrayOf } from './intrinsics.js';
import { REALM, domOf, getAttributeNS, makingRealmOf, rareDataOf } from './native-query-shadow.js';
import { setReflectedString } from './reflect.js';
import { NO_ARGUMENTS, brandKey, registerInterface, slotsOf } from './webidl.js';

// The text the attribute `attr` of `element` shows: null for one that nothing animates.
const animatedText = (element, attr) => domOf(element)?.smilShown(element, attr) ?? null;

const readOnly = () => new DOMException('The object is read-only.', 'NoModificationAllowedError');
// How many degrees one of each of an angle's units is (svg_values.rs `ANGLE_UNITS`).
const DEGREES = [1, 1, 180 / Math.PI, 0.9, 360];
// A number as a `float`, the greatest there is for one past it, as Chrome clamps it: an attribute can't be written with an
// infinite one.
const MAX_FLOAT = (2 - 2 ** -23) * 2 ** 127;
const finiteFloat = (v) => mathFround(mathMax(-MAX_FLOAT, mathMin(MAX_FLOAT, v)));
const f64 = (numbers) => typedArrayOf(Float64Array, numbers);
// The engine's flat answer as values of `size` numbers each.
const values = (numbers, size) => listBuild((push) => {
  for (let at = 0, n = listLength(numbers); at < n; at += size) push(listBuild((add) => { for (let i = 0; i < size; i++) add(numbers[at + i]); }));
});

// Whether two values `kind.read` answered, a number or a list of what makes one, are the same.
const isSameValue = (a, b) => {
  if (typeof a === 'number') return a === b;
  const length = listLength(a);
  if (length !== listLength(b)) return false;
  for (let i = 0; i < length; i++) if (a[i] !== b[i]) return false;
  return true;
};

// The attribute list `kind` reads and writes, on `element`: its items' slots — a string's the string itself — as the text
// they were read from (`text`) has them.
class ValueList {
  constructor(kind, element, attr, axis, isReadOnly) {
    this.kind = kind;
    this.element = element;
    this.attr = attr;
    this.axis = axis;
    this.isReadOnly = isReadOnly;
    this.text = null;
    // (…and whether that is the one the list wrote, as `kind` writes it)
    this.written = false;
    // (…and what an item about to be changed is)
    this.was = null;
    this.items = listBuild(() => {});
  }
  // Its items as the attribute has them now.
  refresh() {
    const text = (this.isReadOnly ? animatedText(this.element, this.attr) : null) ?? getAttributeNS(this.element, null, this.attr);
    if (text === this.text) return this.items;
    this.text = text;
    this.written = false;
    const { kind, items } = this, now = text === null ? listBuild(() => {}) : kind.parse(text);
    if (kind.primitive) return (this.items = now);
    for (let i = now.length; i < items.length; i++) items[i].reflects = undefined;
    if (items.length > now.length) listSplice(items, now.length, items.length - now.length);
    for (let i = 0; i < now.length; i++) {
      if (i < items.length) kind.assign(items[i], now[i]);
      else listSplice(items, i, 0, this.attached(kind.make(now[i])));
    }
    return items;
  }
  // …about to change, which a read-only one refuses.
  changing() {
    if (this.isReadOnly) throw readOnly();
    return this.refresh();
  }
  // …an item of it about to be, and changed: the attribute written, where the item is another value than it was, whatever way
  // the attribute spells it — neither engine makes a mutation of a value set to what it is.
  modifying(item) {
    this.changing();
    this.was = this.kind.read(item);
  }
  modified(item) {
    if (isSameValue(this.kind.read(item), this.was)) return;
    const text = this.changed(listIndexOf(this.items, item));
    if (text !== this.text) this.write(text);
  }
  // …the text it is with the item `at` changed: that item's alone written again in the text the list wrote, where a separator
  // stands nowhere else (`kind.separator`; one may in a string) — a chart's line of thousands of points is not written whole for each that moves.
  changed(at) {
    const { kind, items, text } = this, { separator } = kind;
    if (!this.written || kind.primitive || separator === undefined) return kind.text(items);
    let from = 0;
    for (let i = 0; i < at; i++) from = stringIndexOf(text, separator, from) + separator.length;
    const to = stringIndexOf(text, separator, from);
    return stringSlice(text, 0, from) + kind.text([items[at]]) + (to < 0 ? '' : stringSlice(text, to));
  }
  write(text = this.kind.text(this.items)) {
    this.text = text;
    this.written = true;
    setReflectedString(this.element, this.attr, this.text);
  }
  attached(item) {
    item.reflects = this;
    return item;
  }
  // Its items from `at` replaced, `count` of them, by `item`, which is what it answers — by a copy where it is an item
  // of a list already.
  put(at, count, item) {
    const { kind, items } = this;
    if (!kind.primitive) {
      if (item.reflects !== undefined) item.reflects.refresh();
      if (item.reflects !== undefined) item = kind.make(kind.read(item));
      this.attached(item);
    }
    this.removed(at, count);
    // (…one more at the end of what the list wrote written after it alone: a list built an item at a time is not written
    // whole for each)
    const appended = this.written && count === 0 && at > 0 && at === items.length;
    listSplice(items, at, 0, item);
    this.write(appended ? this.text + (kind.separator ?? ' ') + kind.text([item]) : count === 1 ? this.changed(at) : undefined);
    return kind.answer(item);
  }
  removed(at, count) {
    const gone = listSplice(this.items, at, count);
    if (!this.kind.primitive) for (let i = 0; i < gone.length; i++) gone[i].reflects = undefined;
    return gone;
  }
}
// The value `kind` reads and writes of an attribute of one, on `element`: an object's slots, or — a primitive — what they
// would hold, one number of it or two (`order="3 5"`), `initial` where the attribute is absent or none of its grammar: a
// value, or what answers it for the element.
class ReflectedValue {
  constructor(kind, element, attr, initial, axis) {
    this.kind = kind;
    this.element = element;
    this.attr = attr;
    this.initial = initial;
    this.axis = axis;
    this.text = undefined;
    // (…and what a value about to be changed is: null for one the attribute does not give)
    this.was = null;
    this.isInitial = true;
    this.value = undefined;
  }
  // Its value as the attribute has it now.
  refresh() {
    const text = getAttributeNS(this.element, null, this.attr), { initial } = this;
    const isStale = text !== this.text, isComputed = typeof initial === 'function';
    if (isStale) {
      this.text = text;
      const now = text === null ? null : this.kind.parse(text);
      this.isInitial = now === null;
      if (now !== null) this.take(now);
    }
    if (this.isInitial && (isStale || isComputed)) this.take(isComputed ? initial(this.element) : initial);
    return this.value;
  }
  // …and as it shows it, animated or not: what `read` answers.
  shown() {
    const text = animatedText(this.element, this.attr);
    const shown = text === null ? null : (this.kind.animated ?? this.kind).parse(text);
    if (shown !== null) return shown;
    this.refresh();
    return this.read();
  }
  take(now) {
    const { kind } = this;
    if (kind.primitive) this.value = now;
    else if (this.value === undefined) (this.value = kind.make(now)).reflects = this;
    else kind.assign(this.value, now);
  }
  // …about to change, and changed: written, where the attribute gave none or it is another than it was (as a list's item,
  // `ValueList`).
  modifying() {
    this.refresh();
    this.was = this.isInitial ? null : this.read();
  }
  modified() {
    if (this.was !== null && isSameValue(this.read(), this.was)) return;
    const text = this.kind.text(this.value);
    if (text === this.text) return;
    this.kind.writing?.(this, text);
    this.write(text);
  }
  read() { return this.kind.primitive ? this.value : this.kind.read(this.value); }
  write(text = this.kind.text(this.value)) {
    this.isInitial = false;
    this.text = text;
    setReflectedString(this.element, this.attr, text);
  }
  // …a primitive one's number at `index` set, and all of them.
  set(index, number) {
    this.setAll(listMap(this.refresh(), (n, i) => (i === index ? number : n)));
  }
  setAll(numbers) {
    this.modifying();
    this.value = numbers;
    this.modified();
  }
}
// …and the same as its `animVal` has it, an object of its own that nothing changes.
class AnimatedValue {
  constructor(base) {
    this.base = base;
    this.element = base.element;
    this.axis = base.axis;
    this.value = base.kind.make(base.shown());
    this.value.reflects = this;
  }
  refresh() {
    const { base } = this;
    base.kind.assign(this.value, base.shown());
    return this.value;
  }
  modifying() { throw readOnly(); }
}
const inRange = (items, index) => {
  if (index >= items.length) throw new DOMException(`The index provided (${index}) is greater than or equal to the maximum bound (${items.length}).`, 'IndexSizeError');
};

// The members of the list interfaces, whose slots hold their ValueList (`list`): what is passed one is an object's slots
// where its items are objects (`slotsOfItem`).
function listMembers(kind) {
  const slotsOfItem = kind.primitive ? (v) => v : kind.slotsOf;
  const length = (l) => l.list.refresh().length;
  const replaceItem = (l, newItem, index) => {
    inRange(l.list.changing(), index);
    return l.list.put(index, 1, slotsOfItem(newItem));
  };
  return {
    init(l, element, attr, axis, isReadOnly) { l.list = new ValueList(kind, element, attr, axis, isReadOnly); },
    get_length: length,
    get_numberOfItems: length,
    // (…an empty one's attribute left as it is)
    clear(l) {
      const { length } = l.list.changing();
      if (length === 0) return;
      l.list.removed(0, length);
      l.list.write();
    },
    initialize: (l, newItem) => l.list.put(0, l.list.changing().length, slotsOfItem(newItem)),
    getItem(l, index) {
      const items = l.list.refresh();
      inRange(items, index);
      return kind.answer(items[index]);
    },
    insertItemBefore(l, newItem, index) {
      const { length } = l.list.changing();
      return l.list.put(index < length ? index : length, 0, slotsOfItem(newItem));
    },
    replaceItem,
    removeItem(l, index) {
      inRange(l.list.changing(), index);
      const gone = l.list.removed(index, 1)[0];
      l.list.write();
      return kind.answer(gone);
    },
    appendItem: (l, newItem) => l.list.put(l.list.changing().length, 0, slotsOfItem(newItem)),
    setter: (l, index, newItem) => { replaceItem(l, newItem, index); }
  };
}

// The slots of a list's item, or of an attribute's value, as the attribute has it now, and one changed by `steps`.
const settled = (item) => {
  if (item.reflects !== undefined) item.reflects.refresh();
  return item;
};
function modify(item, steps) {
  if (item.reflects !== undefined) item.reflects.modifying(item);
  steps(item);
  if (item.reflects !== undefined) item.reflects.modified(item);
}

// The slots of an object of an interface an operation takes one of — undefined for anything else, which is what tells one.
const itemOf = { __proto__: null };
listEach(['SVGPoint', 'SVGRect', 'SVGMatrix', 'SVGNumber', 'SVGLength', 'SVGAngle', 'SVGTransform'], (name) => {
  const key = brandKey(name);
  itemOf[name] = (o) => slotsOf(o, key);
  registerInterface(name, (o) => itemOf[name](o) !== undefined);
});

function makeSVGValues() {
  const {
    defineSVGAngle, defineSVGAnimatedAngle, defineSVGAnimatedBoolean, defineSVGAnimatedEnumeration, defineSVGAnimatedInteger,
    defineSVGAnimatedLength, defineSVGAnimatedLengthList, defineSVGAnimatedNumber, defineSVGAnimatedNumberList,
    defineSVGAnimatedPreserveAspectRatio, defineSVGAnimatedRect, defineSVGAnimatedTransformList, defineSVGLength, defineSVGLengthList,
    defineSVGMatrix, defineSVGNumber, defineSVGNumberList, defineSVGPoint, defineSVGPointList, defineSVGPreserveAspectRatio, defineSVGRect,
    defineSVGStringList, defineSVGTransform, defineSVGTransformList
  } = svgValuesDefinitions();
  const answer = (item) => item.owner;
  // The members of an interface whose attributes are its slots' numbers, `names`.
  const numberMembers = (names) => {
    const members = {};
    listEach(names, (name) => {
      members[`get_${name}`] = (o) => settled(o)[name];
      members[`set_${name}`] = (o, v) => { modify(o, () => { o[name] = v; }); };
    });
    return members;
  };

  // ── numbers ──
  const number = defineSVGNumber({
    init(n, value) { n.value = value; },
    get_value: (n) => settled(n).value,
    set_value(n, v) { modify(n, () => { n.value = v; }); }
  });
  const numberOf = itemOf.SVGNumber;
  const numbers = {
    primitive: false,
    separator: ' ',
    parse: (text) => listMap(values(dom.svgNumbers(text), 1), (v) => mathFround(v[0])),
    text: (items) => listJoin(listMap(items, (n) => dom.svgNumberText(n.value)), ' '),
    make: (value) => numberOf(number.create(value)),
    assign(n, value) { n.value = value; },
    read: (n) => n.value,
    slotsOf: numberOf,
    answer
  };

  // ── lengths ──
  // A length's number and its unit's place in the engine's table (`UNITS`), which SVGLength's types number from 1: past
  // those it numbers, an unknown one — or the math function it is (`math`, its text), whose number and unit are none.
  const NUMBER = 0, PERCENTAGE = 1, KNOWN_UNITS = 10;
  const unitOf = (type, method) => {
    if (type < 1 || type > KNOWN_UNITS) throw new DOMException(`Failed to execute '${method}' on 'SVGLength': Cannot set value with unknown or invalid units (${type}).`, 'NotSupportedError');
    return type - 1;
  };
  // (…how many user units one of `unit` is: a percentage's, a font's or a viewport's relative to the element the length is
  // of, with none of which neither engine has a value)
  const relative = () => new DOMException('Could not resolve relative length.', 'NotSupportedError');
  const engineOf = (l) => (l.reflects === undefined ? null : domOf(l.reflects.element)) ?? dom;
  const resolved = (px) => {
    if (px !== px) throw relative();
    return px;
  };
  const pxPer = (l, unit) => (unit === NUMBER ? 1 : resolved(engineOf(l).svgUnitPx(l.reflects?.element, unit, l.reflects?.axis)));
  const userUnits = (l) => (l.math === undefined ? l.number * pxPer(l, l.unit) : resolved(engineOf(l).svgMathPx(l.math, l.reflects?.element, l.reflects?.axis)));
  // (…so many user units in one of `px`: 0 of a percentage of nothing, or of a font of no size, as Chrome has it)
  const inUnit = (value, px) => (px === 0 ? 0 : finiteFloat(value / px));
  // …and to convert with, which SVG 2 does for a length of no element too, a percentage of 100 and the initial font size.
  // (Chrome 159 refuses to, Firefox 162 takes each for a user unit.)
  const OF_NO_ELEMENT = { __proto__: null, 1: 1, 2: 16, 3: 8 };
  const convertingPx = (l, unit) => (l.reflects === undefined ? OF_NO_ELEMENT[unit] : undefined) ?? pxPer(l, unit);
  const lengthText = (l) => l.math ?? dom.svgNumberText(l.number) + dom.svgUnitText(l.unit);
  const setLength = (l, number, unit, math) => {
    l.number = number;
    l.unit = unit;
    l.math = math;
  };
  const length = defineSVGLength({
    init: setLength,
    get_unitType(l) {
      const { math, unit } = settled(l);
      return math === undefined && unit < KNOWN_UNITS ? unit + 1 : 0;
    },
    get_value: (l) => finiteFloat(userUnits(settled(l))),
    set_value(l, v) { modify(l, () => { setLength(l, inUnit(v, pxPer(l, l.unit)), l.unit); }); },
    get_valueInSpecifiedUnits: (l) => settled(l).number,
    set_valueInSpecifiedUnits(l, v) { modify(l, () => { setLength(l, v, l.unit); }); },
    get_valueAsString: (l) => lengthText(settled(l)),
    // (…one out of its attribute's range is written there, and read from it again, its initial value: SVG 2 §4.3.7, where Chrome
    // keeps the number, as both engines do one the other setters set, and Firefox refuses it)
    set_valueAsString(l, v) {
      const isOut = () => l.reflects?.kind.parse(v) === null;
      modify(l, () => {
        const parsed = (l.reflects?.kind ?? lengths).parseOne(v);
        if (parsed === null) throw new DOMException(`Failed to set the 'valueAsString' property on 'SVGLength': The value provided ('${v}') is invalid.`, 'SyntaxError');
        oneLength.assign(l, parsed);
        if (isOut()) l.reflects.write();
      });
      if (isOut()) l.reflects.text = undefined;
    },
    newValueSpecifiedUnits(l, type, value) {
      modify(l, () => { setLength(l, value, unitOf(type, 'newValueSpecifiedUnits')); });
    },
    convertToSpecifiedUnits(l, type) {
      modify(l, () => {
        const unit = unitOf(type, 'convertToSpecifiedUnits');
        const value = l.math === undefined ? l.number * convertingPx(l, l.unit) : userUnits(l);
        setLength(l, inUnit(value, convertingPx(l, unit)), unit);
      });
    }
  });
  const lengthOf = itemOf.SVGLength;
  const lengths = {
    primitive: false,
    separator: ' ',
    parse(text) {
      const parsed = dom.svgLengths(text);
      return parsed === null ? listBuild(() => {}) : values(parsed, 2);
    },
    // (…its number, its unit, and no math function)
    parseOne(text) {
      const parsed = dom.svgLengths(text);
      return parsed !== null && listLength(parsed) === 2 ? [parsed[0], parsed[1], undefined] : null;
    },
    text: (items) => listJoin(listMap(items, lengthText), ' '),
    make: (value) => lengthOf(length.create(mathFround(value[0]), value[1])),
    assign(l, value) { setLength(l, mathFround(value[0]), value[1]); },
    // (…a list's has no math function: a copy of one that is, the user units it comes to)
    read: (l) => (l.math === undefined ? [l.number, l.unit] : [userUnits(l), NUMBER]),
    slotsOf: lengthOf,
    answer
  };
  // …the one an attribute has.
  const parseLength = (text) => {
    const parsed = lengths.parseOne(text);
    if (parsed !== null) return parsed;
    const math = dom.svgMathText(text);
    return math === null ? null : [0, NUMBER, math];
  };
  const oneLength = {
    primitive: false,
    parse: parseLength,
    parseOne: parseLength,
    text: lengthText,
    make: (value) => lengthOf(length.create(mathFround(value[0]), value[1], value[2])),
    assign(l, value) { setLength(l, mathFround(value[0]), value[1], value[2]); },
    read: (l) => [l.number, l.unit, l.math]
  };
  const nonNegativeLength = {
    ...oneLength,
    parse(text) {
      const parsed = parseLength(text);
      return parsed === null || parsed[0] < 0 ? null : parsed;
    },
    // (…a negative one a script sets told from the attribute's: dom.rs `write_negative`)
    writing({ element, attr, value }, text) {
      if (value.number < 0) domOf(element).svgNegativeLength(element, attr, text);
    },
    // (…an animated one as it comes: Chrome and Firefox)
    animated: oneLength
  };

  // ── points ──
  const setPoint = (p, x, y) => {
    p.x = mathFround(x);
    p.y = mathFround(y);
  };
  const point = defineSVGPoint({
    init: setPoint,
    ...numberMembers(['x', 'y']),
    matrixTransform(p, matrix) {
      const c = matrix2DComponents(matrix), { x, y } = settled(p);
      return point.create(c[0] * x + c[2] * y + c[4], c[1] * x + c[3] * y + c[5]);
    }
  });
  const pointOf = itemOf.SVGPoint;
  const points = {
    primitive: false,
    separator: ' ',
    parse: (text) => values(dom.svgPoints(text), 2),
    text: (items) => dom.svgPointsText(f64(listFlatMap(items, (p) => [p.x, p.y]))),
    make: (value) => pointOf(point.create(value[0], value[1])),
    assign(p, value) { setPoint(p, value[0], value[1]); },
    read: (p) => [p.x, p.y],
    slotsOf: pointOf,
    answer
  };

  // ── matrices ──
  const MATRIX_MEMBERS = ['a', 'b', 'c', 'd', 'e', 'f'];
  const componentsOf = (m) => listMap(MATRIX_MEMBERS, (name) => m[name]);
  const setComponents = (m, components) => { listEach(MATRIX_MEMBERS, (name, i) => { m[name] = components[i]; }); };
  // (…a method of one makes another: `args` what DOMMatrix's of the name `name` takes for its own)
  const matrixMethod = (name, args = () => NO_ARGUMENTS) => (m, x, y) => matrix.create(method2D(componentsOf(settled(m)), name, args(x, y)));
  const inverted = matrixMethod('inverse'), rotatedToward = matrixMethod('rotateFromVector', (x, y) => [x, y]);
  const matrix = defineSVGMatrix({
    init: setComponents,
    ...numberMembers(MATRIX_MEMBERS),
    multiply: (m, other) => matrix.create(product2D(componentsOf(settled(m)), matrix2DComponents(other))),
    inverse(m) {
      const { a, b, c, d } = settled(m);
      if (a * d - b * c === 0) throw new DOMException("Failed to execute 'inverse' on 'SVGMatrix': The matrix is not invertible.", 'InvalidStateError');
      return inverted(m);
    },
    translate: matrixMethod('translate', (x, y) => [x, y, 0]),
    scale: matrixMethod('scaleNonUniform', (scale) => [scale, scale]),
    scaleNonUniform: matrixMethod('scaleNonUniform', (x, y) => [x, y]),
    rotate: matrixMethod('rotate', (angle) => [angle]),
    rotateFromVector(m, x, y) {
      if (x === 0 || y === 0) throw new DOMException("Failed to execute 'rotateFromVector' on 'SVGMatrix': Arguments cannot be zero.", 'InvalidAccessError');
      return rotatedToward(m, x, y);
    },
    flipX: matrixMethod('flipX'),
    flipY: matrixMethod('flipY'),
    skewX: matrixMethod('skewX', (angle) => [angle]),
    skewY: matrixMethod('skewY', (angle) => [angle])
  });
  const matrixOf = itemOf.SVGMatrix;

  // ── transforms ──
  // A transform's numbers (`numbers`), as the engine has them: its type, its angle, the centre it turns about, its matrix
  // — which its `matrix`, once asked for, is an SVGMatrix of that reflects it: changed, it makes the transform a `matrix()`.
  const TRANSFORM_NUMBERS = 10, MATRIX = 1, TRANSLATE = 2, SCALE = 3, ROTATE = 4, SKEW_X = 5, SKEW_Y = 6;
  const matrixTransform = (m) => [MATRIX, 0, 0, 0, m[0], m[1], m[2], m[3], m[4], m[5]];
  const numbersOfMatrix = (t) => [t.numbers[4], t.numbers[5], t.numbers[6], t.numbers[7], t.numbers[8], t.numbers[9]];
  const setNumbers = (t, now) => {
    t.numbers = now;
    if (t.matrix !== undefined) setComponents(t.matrix, numbersOfMatrix(t));
  };
  class ReflectingMatrix {
    constructor(transform) { this.transform = transform; }
    refresh() { settled(this.transform); }
    modifying() { if (this.transform.reflects !== undefined) this.transform.reflects.modifying(this.transform); }
    modified() {
      const { transform } = this;
      transform.numbers = matrixTransform(componentsOf(transform.matrix));
      if (transform.reflects !== undefined) transform.reflects.modified(transform);
    }
  }
  const setTo = (type) => (t, x, y, z) => { modify(t, () => { setNumbers(t, dom.svgTransform(type, x, y, z)); }); };
  const transform = defineSVGTransform({
    init(t, numbers) { t.numbers = numbers; },
    get_type: (t) => settled(t).numbers[0],
    get_angle: (t) => settled(t).numbers[1],
    get_matrix(t) {
      settled(t);
      if (t.matrix === undefined) {
        t.matrix = matrixOf(matrix.create(numbersOfMatrix(t)));
        t.matrix.reflects = new ReflectingMatrix(t);
      }
      return t.matrix.owner;
    },
    setMatrix(t, to) {
      const numbers = matrixTransform(matrix2DComponents(to));
      modify(t, () => { setNumbers(t, numbers); });
    },
    setTranslate: setTo(TRANSLATE),
    setScale: setTo(SCALE),
    setRotate: setTo(ROTATE),
    setSkewX: setTo(SKEW_X),
    setSkewY: setTo(SKEW_Y)
  });
  const transformOf = itemOf.SVGTransform;
  const flat = (items) => f64(listFlatMap(items, (t) => values(t.numbers, TRANSFORM_NUMBERS)[0]));
  const transforms = {
    primitive: false,
    parse: (text) => values(dom.svgTransforms(text), TRANSFORM_NUMBERS),
    text: (items) => dom.svgTransformsText(flat(items)),
    make: (numbers) => transformOf(transform.create(numbers)),
    assign: setNumbers,
    read: (t) => t.numbers,
    slotsOf: transformOf,
    answer
  };
  const transformFrom = (of) => transform.create(matrixTransform(matrix2DComponents(of)));

  // ── strings ──
  // requiredExtensions' tokens, white space between; systemLanguage's, commas between.
  const strings = {
    primitive: true,
    parse: (text) => dom.svgStrings(text, false),
    text: (items) => listJoin(items, ' '),
    answer: (v) => v
  };
  const languages = { ...strings, separator: ', ', parse: (text) => dom.svgStrings(text, true), text: (items) => listJoin(items, ', ') };

  // ── angles ──
  // An angle's number, its unit's place in the engine's table (`ANGLE_UNITS`), which SVGAngle's types number from 1 but for
  // the last, a turn; and which SVG_MARKER_ORIENT_* it is, `auto` 0 as an angle.
  const AUTO = 1, ANGLE = 2, AUTO_START_REVERSE = 3, KNOWN_ANGLE_UNITS = 4;
  const UNSPECIFIED = 0;
  const angleUnitOf = (type, method) => {
    if (type < 1 || type > KNOWN_ANGLE_UNITS) throw new DOMException(`Failed to execute '${method}' on 'SVGAngle': Cannot set value with unknown or invalid units (${type}).`, 'NotSupportedError');
    return type - 1;
  };
  const angleText = (a) => dom.svgNumberText(a.number) + dom.svgAngleUnitText(a.unit);
  const setAngle = (a, number, unit, orient = ANGLE) => {
    a.number = number;
    a.unit = unit;
    a.orient = orient;
  };
  const angle = defineSVGAngle({
    init: setAngle,
    get_unitType(a) {
      const { unit } = settled(a);
      return unit < KNOWN_ANGLE_UNITS ? unit + 1 : 0;
    },
    get_value(a) {
      const { number, unit } = settled(a);
      return finiteFloat(number * DEGREES[unit]);
    },
    set_value(a, v) { modify(a, () => { setAngle(a, finiteFloat(v / DEGREES[a.unit]), a.unit); }); },
    get_valueInSpecifiedUnits: (a) => settled(a).number,
    set_valueInSpecifiedUnits(a, v) { modify(a, () => { setAngle(a, v, a.unit); }); },
    get_valueAsString: (a) => angleText(settled(a)),
    set_valueAsString(a, v) {
      modify(a, () => {
        const parsed = orients.parse(v);
        if (parsed === null) throw new DOMException(`Failed to set the 'valueAsString' property on 'SVGAngle': The value provided ('${v}') is invalid.`, 'SyntaxError');
        orients.assign(a, parsed);
      });
    },
    newValueSpecifiedUnits(a, type, value) {
      modify(a, () => { setAngle(a, value, angleUnitOf(type, 'newValueSpecifiedUnits')); });
    },
    convertToSpecifiedUnits(a, type) {
      modify(a, () => {
        const unit = angleUnitOf(type, 'convertToSpecifiedUnits');
        setAngle(a, finiteFloat(a.number * DEGREES[a.unit] / DEGREES[unit]), unit);
      });
    }
  });
  const angleOf = itemOf.SVGAngle;
  const orients = {
    primitive: false,
    parse(text) {
      if (text === 'auto') return [0, UNSPECIFIED, AUTO];
      if (text === 'auto-start-reverse') return [0, UNSPECIFIED, AUTO_START_REVERSE];
      const parsed = dom.svgAngle(text);
      return parsed === null ? null : [parsed[0], parsed[1], ANGLE];
    },
    text: (a) => (a.orient === AUTO ? 'auto' : a.orient === AUTO_START_REVERSE ? 'auto-start-reverse' : angleText(a)),
    make: (value) => angleOf(angle.create(mathFround(value[0]), value[1], value[2])),
    assign(a, value) { setAngle(a, mathFround(value[0]), value[1], value[2]); },
    read: (a) => [a.number, a.unit, a.orient]
  };
  // …a marker's `orient` as its `orientType`, an enumeration's: an angle set to be one stays what it is.
  class OrientType {
    constructor(orient) { this.orient = orient; }
    refresh() { return [this.orient.refresh().orient]; }
    shown() { return [this.orient.shown()[2]]; }
    set(index, type) {
      const { orient } = this;
      orient.modifying();
      const a = orient.value;
      if (type === ANGLE && a.orient === ANGLE && !orient.isInitial) return;
      setAngle(a, 0, UNSPECIFIED, type);
      orient.modified();
    }
  }

  // ── aspect ratios ──
  const ALIGNS = ['none', 'xMinYMin', 'xMidYMin', 'xMaxYMin', 'xMinYMid', 'xMidYMid', 'xMaxYMid', 'xMinYMax', 'xMidYMax', 'xMaxYMax'];
  const MEET_OR_SLICE = ['meet', 'slice'], MID_YMID = 6, MEET = 1;
  // (…a member set to the number of one of its `keywords`, from 1)
  const keywordSetter = (member, keywords) => (ratio, v) => {
    modify(ratio, () => {
      if (v < 1 || v > keywords.length) throw new TypeError(`Failed to set the '${member}' property on 'SVGPreserveAspectRatio': The value provided (${v}) is invalid.`);
      ratio[member] = v;
    });
  };
  const aspectRatio = defineSVGPreserveAspectRatio({
    init(ratio, align, meetOrSlice) {
      ratio.align = align;
      ratio.meetOrSlice = meetOrSlice;
    },
    get_align: (ratio) => settled(ratio).align,
    set_align: keywordSetter('align', ALIGNS),
    get_meetOrSlice: (ratio) => settled(ratio).meetOrSlice,
    set_meetOrSlice: keywordSetter('meetOrSlice', MEET_OR_SLICE)
  });
  const aspectRatioKey = brandKey('SVGPreserveAspectRatio');
  const aspectRatios = {
    primitive: false,
    parse(text) {
      const words = dom.svgStrings(text, false), count = listLength(words);
      const align = listIndexOf(ALIGNS, words[0]) + 1, meetOrSlice = count === 2 ? listIndexOf(MEET_OR_SLICE, words[1]) + 1 : MEET;
      return count > 2 || align === 0 || meetOrSlice === 0 ? null : [align, meetOrSlice];
    },
    text: (ratio) => ALIGNS[ratio.align - 1] + ' ' + MEET_OR_SLICE[ratio.meetOrSlice - 1],
    make: (value) => slotsOf(aspectRatio.create(value[0], value[1]), aspectRatioKey),
    assign(ratio, value) {
      ratio.align = value[0];
      ratio.meetOrSlice = value[1];
    },
    read: (ratio) => [ratio.align, ratio.meetOrSlice]
  };

  // ── view boxes ──
  const setRect = (rect, x, y, width, height) => {
    rect.x = mathFround(x);
    rect.y = mathFround(y);
    rect.width = mathFround(width);
    rect.height = mathFround(height);
  };
  const rect = defineSVGRect({ init: setRect, ...numberMembers(['x', 'y', 'width', 'height']) });
  const viewBoxes = {
    primitive: false,
    parse(text) {
      const r = dom.svgNumbers(text);
      return listLength(r) === 4 && r[2] >= 0 && r[3] >= 0 ? r : null;
    },
    text: (box) => listJoin(listMap(viewBoxes.read(box), (n) => dom.svgNumberText(n)), ' '),
    make: (r) => itemOf.SVGRect(rect.create(r[0], r[1], r[2], r[3])),
    assign(box, r) { setRect(box, r[0], r[1], r[2], r[3]); },
    read: ({ x, y, width, height }) => [x, y, width, height]
  };

  // ── primitives ──
  // A number, or a pair of them whose second is the first where it is not given: written once where the two are one, as
  // both engines have it.
  const onceOrTwice = (text) => (value) => text(value[0]) + (value.length === 2 && value[1] !== value[0] ? ' ' + text(value[1]) : '');
  const numberText = onceOrTwice((n) => dom.svgNumberText(n)), integerText = onceOrTwice((n) => '' + n);
  const numeric = (parse, text = numberText, accepts = () => true) => {
    const ofCount = (most) => ({
      primitive: true,
      parse(attribute) {
        const parsed = parse(attribute), count = parsed === null ? 0 : listLength(parsed);
        if (count === 0 || count > most) return null;
        const value = most === 1 ? [parsed[0]] : [parsed[0], parsed[count - 1]];
        return accepts(value[0]) && accepts(value[value.length - 1]) ? value : null;
      },
      text
    });
    return { one: ofCount(1), pair: ofCount(2) };
  };
  const oneOf = (keywords) => ({
    primitive: true,
    parse(text) {
      const at = listIndexOf(keywords, text);
      return at < 0 ? null : [at + 1];
    },
    text: (value) => keywords[value[0] - 1]
  });
  const booleans = {
    primitive: true,
    parse: (text) => (text === 'true' ? [true] : text === 'false' ? [false] : null),
    text: (value) => (value[0] ? 'true' : 'false')
  };

  const numberList = defineSVGNumberList(listMembers(numbers)), lengthList = defineSVGLengthList(listMembers(lengths));
  const pointList = defineSVGPointList(listMembers(points));
  const transformList = defineSVGTransformList({
    ...listMembers(transforms),
    createSVGTransformFromMatrix: (l, of) => transformFrom(of),
    consolidate(l) {
      const items = l.list.changing();
      return items.length === 0 ? null : l.list.put(0, items.length, transforms.make(dom.svgTransformsProduct(flat(items))));
    }
  });
  const stringList = defineSVGStringList({
    ...listMembers(strings),
    init(l, element, attr) { l.list = new ValueList(attr === 'systemLanguage' ? languages : strings, element, attr, undefined, false); }
  });
  // An attribute's base value and its animated one.
  const animated = (list) => ({
    init(a, element, attr, axis) {
      a.baseVal = list.create(element, attr, axis, false);
      a.animVal = list.create(element, attr, axis, true);
    }
  });
  // …of an attribute of one value, `reflected`, whose objects are the values themselves.
  const animatedObject = {
    init(a, reflected) {
      a.baseVal = reflected.refresh().owner;
      a.animVal = new AnimatedValue(reflected).value.owner;
    }
  };
  const primitiveOf = (a) => a.reflected.refresh()[a.index];
  const animatedPrimitive = {
    init(a, reflected, index) {
      a.reflected = reflected;
      a.index = index;
    },
    get_baseVal: primitiveOf,
    set_baseVal(a, v) { a.reflected.set(a.index, v); },
    get_animVal: (a) => a.reflected.shown()[a.index]
  };
  const animatedLength = defineSVGAnimatedLength(animatedObject), animatedAngle = defineSVGAnimatedAngle(animatedObject);
  const animatedRect = defineSVGAnimatedRect(animatedObject);
  const animatedAspectRatio = defineSVGAnimatedPreserveAspectRatio(animatedObject);
  const animatedNumber = defineSVGAnimatedNumber(animatedPrimitive), animatedInteger = defineSVGAnimatedInteger(animatedPrimitive);
  const animatedBoolean = defineSVGAnimatedBoolean(animatedPrimitive);
  const animatedEnumeration = defineSVGAnimatedEnumeration({
    ...animatedPrimitive,
    init(a, reflected, count) {
      animatedPrimitive.init(a, reflected, 0);
      a.count = count;
    },
    set_baseVal(a, v) {
      if (v < 1 || v > a.count) throw new TypeError(`Failed to set the 'baseVal' property on 'SVGAnimatedEnumeration': The enumeration value provided (${v}) is invalid.`);
      a.reflected.set(a.index, v);
    }
  });
  const animatedNumberList = defineSVGAnimatedNumberList(animated(numberList));
  const animatedLengthList = defineSVGAnimatedLengthList(animated(lengthList));
  const animatedTransformList = defineSVGAnimatedTransformList(animated(transformList));
  // The value two members of an element have between them: a pair's numbers, an `orient`'s angle and its type.
  const shared = (el, attr, make) => {
    const rare = rareDataOf(el, true), key = 'svgValue:' + attr;
    return rare[key] ?? (rare[key] = make());
  };
  const orientOf = (marker) => shared(marker, 'orient', () => new ReflectedValue(orients, marker, 'orient', [0, UNSPECIFIED, ANGLE]));
  // (…set by one of the marker's methods, which writes the attribute whatever it was: the text, and Chrome)
  const setOrient = (marker, value) => {
    const orient = orientOf(marker);
    orients.assign(orient.refresh(), value);
    orient.write();
  };
  // …an element's animated value of the attribute `attr`, `initial` where that says none.
  const single = (animatedType, { one }) => (el, attr, initial = 0) => animatedType.create(new ReflectedValue(one, el, attr, [initial]), 0);
  const pairOf = ({ pair }, el, attr, initial) => shared(el, attr, () => new ReflectedValue(pair, el, attr, [initial, initial]));
  const paired = (animatedType, kind) => (el, attr, index, initial = 0) => animatedType.create(pairOf(kind, el, attr, initial), index);
  const floats = numeric((text) => listMap(dom.svgNumbers(text), (n) => mathFround(n))), integers = numeric(dom.svgIntegers, integerText);
  // (…a `<stop>`'s `offset` a percentage too)
  const fractions = numeric((text) => {
    const parsed = lengths.parseOne(text);
    return parsed === null || parsed[1] > PERCENTAGE ? null : [mathFround(parsed[1] === PERCENTAGE ? parsed[0] / 100 : parsed[0])];
  });
  return {
    __proto__: null,
    interfaces: interfacesMade({
      __proto__: null,
      SVGPoint: point.interface, SVGRect: rect.interface, SVGMatrix: matrix.interface, SVGNumber: number.interface, SVGLength: length.interface,
      SVGAngle: angle.interface, SVGTransform: transform.interface, SVGPreserveAspectRatio: aspectRatio.interface,
      SVGNumberList: numberList.interface, SVGLengthList: lengthList.interface, SVGPointList: pointList.interface,
      SVGTransformList: transformList.interface, SVGStringList: stringList.interface,
      SVGAnimatedNumberList: animatedNumberList.interface, SVGAnimatedLengthList: animatedLengthList.interface,
      SVGAnimatedTransformList: animatedTransformList.interface,
      SVGAnimatedBoolean: animatedBoolean.interface, SVGAnimatedEnumeration: animatedEnumeration.interface,
      SVGAnimatedInteger: animatedInteger.interface, SVGAnimatedNumber: animatedNumber.interface,
      SVGAnimatedLength: animatedLength.interface, SVGAnimatedAngle: animatedAngle.interface,
      SVGAnimatedRect: animatedRect.interface, SVGAnimatedPreserveAspectRatio: animatedAspectRatio.interface
    }),
    pointList, stringList, animatedNumberList, animatedLengthList, animatedTransformList,
    // (…a length's `initial` its text, or what answers its number of user units)
    lengthOf: (el, attr, axis, initial, isNonNegative) => animatedLength.create(new ReflectedValue(
      isNonNegative ? nonNegativeLength : oneLength, el, attr,
      typeof initial === 'function' ? (of) => [initial(of), NUMBER, undefined] : parseLength(initial), axis
    )),
    numberOf: single(animatedNumber, floats),
    numberOfPair: paired(animatedNumber, floats),
    setNumberPair(el, attr, x, y, initial) { pairOf(floats, el, attr, initial).setAll([x, y]); },
    fractionOf: single(animatedNumber, fractions),
    integerOf: single(animatedInteger, integers),
    positiveIntegerOfPair: paired(animatedInteger, numeric(dom.svgIntegers, integerText, (n) => n > 0)),
    booleanOf: (el, attr) => animatedBoolean.create(new ReflectedValue(booleans, el, attr, [false]), 0),
    enumerationOf: (el, attr, keywords, initial) => animatedEnumeration.create(new ReflectedValue(oneOf(keywords), el, attr, [initial]), keywords.length),
    orientTypeOf: (marker) => animatedEnumeration.create(new OrientType(orientOf(marker)), AUTO_START_REVERSE),
    orientAngleOf: (marker) => animatedAngle.create(orientOf(marker)),
    viewBoxOf: (el) => animatedRect.create(new ReflectedValue(viewBoxes, el, 'viewBox', [0, 0, 0, 0])),
    aspectRatioOf: (el) => animatedAspectRatio.create(new ReflectedValue(aspectRatios, el, 'preserveAspectRatio', [MID_YMID, MEET])),
    setOrientToAuto(marker) { setOrient(marker, [0, UNSPECIFIED, AUTO]); },
    setOrientToAngle(marker, a) {
      const { number, unit } = settled(angleOf(a));
      setOrient(marker, [number, unit, ANGLE]);
    },
    point: (x, y) => point.create(x, y),
    pointOf,
    // …a point no attribute has, `changed` told of each write to it.
    watchedPoint(changed) {
      const made = point.create(0, 0);
      pointOf(made).reflects = { refresh() {}, modifying() {}, modified: changed };
      return made;
    },
    rect: (x, y, width, height) => rect.create(x, y, width, height),
    matrix: (components) => matrix.create(components),
    number: () => number.create(0),
    length: () => length.create(0, NUMBER),
    angle: () => angle.create(0, UNSPECIFIED),
    transform: () => transform.create(matrixTransform([1, 0, 0, 1, 0, 0])),
    transformFrom
  };
}
let made = null;
export const svgValues = REALM.svgValues = () => (made ??= makeSVGValues());
registerLazyInterfaces(LAZY_INTERFACES.svgValues, (name) => svgValues().interfaces[name]);

// The getter of an element's `member`, [SameObject]: the value `make` makes of it, of the interfaces of the realm the
// element is of (`makingRealmOf`), whichever realm's getter is called.
export const svgValueOf = (member, make) => (el) => {
  const rare = rareDataOf(el, true);
  return rare[member] ?? (rare[member] = make(svgValuesOf(el), el));
};
// …the values of that realm.
export const svgValuesOf = (el) => (makingRealmOf(el) ?? REALM).svgValues();
// …the list, or the animated value of one, of the attribute `attr` — a length's along `axis` (0 horizontal, 1 vertical).
export const svgListOf = (type, member, attr, axis) => svgValueOf(member, (v, el) => v[type].create(el, attr, axis, false));
export const svgReadOnlyListOf = (type, member, attr) => svgValueOf(member, (v, el) => v[type].create(el, attr, undefined, true));
