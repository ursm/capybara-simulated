// The list values of the SVG DOM (SVG 2 §4.5.4), generated from their IDL: SVGNumberList, SVGLengthList, SVGPointList,
// SVGTransformList and SVGStringList, the objects the first four hold, and the animated values three of them are in. A
// list reflects an attribute of its element both ways. Its items are the attribute's own (`ValueList`): each reads as the
// attribute has it now, and one changed — or the list — writes the attribute, whose text is the engine's to parse and to
// write (svg_values.rs). `animVal` is a list of its own, read-only: nothing here animates an attribute (SMIL).
//
// An item the page holds goes on being the item of its index as the attribute is set, takes its values, and one past the
// end is let go of ("synchronizing a list interface object"): the spec's text and Firefox's; Chrome makes an object anew
// each time one is asked for. Made as a realm first needs one of them (`svgValues`), as its SVG elements' interfaces are.
import {
  defineSVGAnimatedLengthList, defineSVGAnimatedNumberList, defineSVGAnimatedTransformList, defineSVGLength, defineSVGLengthList,
  defineSVGNumber, defineSVGNumberList, defineSVGPointList, defineSVGStringList, defineSVGTransform, defineSVGTransformList
} from './generated/bindings.js';
import { DOMException } from './dom-exception.js';
import { dom, listBuild, listEach, listFlatMap, listJoin, listLength, listMap, listSplice } from './engine.js';
import { components2D, matrix2DComponents, matrixFrom2D, pointAt, setComponents2D } from './geometry.js';
import { typedArrayOf } from './intrinsics.js';
import { getAttributeNS, laidOutDomOf, sameObject } from './native-query-shadow.js';
import { setReflectedString } from './reflect.js';
import { brandKey, registerInterface, slotsOf } from './webidl.js';

const readOnly = () => new DOMException('The object is read-only.', 'NoModificationAllowedError');
const f64 = (numbers) => typedArrayOf(Float64Array, numbers);
// The engine's flat answer as values of `size` numbers each.
const values = (numbers, size) => listBuild((push) => {
  for (let at = 0, n = listLength(numbers); at < n; at += size) push(listBuild((add) => { for (let i = 0; i < size; i++) add(numbers[at + i]); }));
});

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
    this.items = listBuild(() => {});
  }
  // Its items as the attribute has them now.
  refresh() {
    const text = getAttributeNS(this.element, null, this.attr);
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
  // …about to change, which a read-only one refuses, and changed: the attribute written.
  modifying() {
    if (this.isReadOnly) throw readOnly();
    return this.refresh();
  }
  modified(text = this.kind.text(this.items)) {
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
    this.modified(appended ? this.text + (kind.separator ?? ' ') + kind.text([item]) : undefined);
    return kind.answer(item);
  }
  removed(at, count) {
    const gone = listSplice(this.items, at, count);
    if (!this.kind.primitive) for (let i = 0; i < gone.length; i++) gone[i].reflects = undefined;
    return gone;
  }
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
    inRange(l.list.modifying(), index);
    return l.list.put(index, 1, slotsOfItem(newItem));
  };
  return {
    init(l, element, attr, axis, isReadOnly) { l.list = new ValueList(kind, element, attr, axis, isReadOnly); },
    get_length: length,
    get_numberOfItems: length,
    clear(l) {
      l.list.removed(0, l.list.modifying().length);
      l.list.modified();
    },
    initialize: (l, newItem) => l.list.put(0, l.list.modifying().length, slotsOfItem(newItem)),
    getItem(l, index) {
      const items = l.list.refresh();
      inRange(items, index);
      return kind.answer(items[index]);
    },
    insertItemBefore(l, newItem, index) {
      const { length } = l.list.modifying();
      return l.list.put(index < length ? index : length, 0, slotsOfItem(newItem));
    },
    replaceItem,
    removeItem(l, index) {
      inRange(l.list.modifying(), index);
      const gone = l.list.removed(index, 1)[0];
      l.list.modified();
      return kind.answer(gone);
    },
    appendItem: (l, newItem) => l.list.put(l.list.modifying().length, 0, slotsOfItem(newItem)),
    setter: (l, index, newItem) => { replaceItem(l, newItem, index); }
  };
}

// An item's slots as its list has it now, and one changed by `steps`.
const settled = (item) => {
  if (item.reflects !== undefined) item.reflects.refresh();
  return item;
};
function modify(item, steps) {
  if (item.reflects !== undefined) item.reflects.modifying();
  steps(item);
  if (item.reflects !== undefined) item.reflects.modified();
}

// The slots of an object of an interface a list's items are — undefined for anything else, which is what tells one that an
// operation takes.
const itemOf = { __proto__: null };
listEach(['SVGNumber', 'SVGLength', 'SVGTransform'], (name) => {
  const key = brandKey(name);
  itemOf[name] = (o) => slotsOf(o, key);
  registerInterface(name, (o) => itemOf[name](o) !== undefined);
});

function makeSVGValues() {
  const answer = (item) => item.owner;

  // ── numbers ──
  const number = defineSVGNumber({
    init(n, value) { n.value = value; },
    get_value: (n) => settled(n).value,
    set_value(n, v) { modify(n, () => { n.value = v; }); }
  });
  const numberOf = itemOf.SVGNumber;
  const float = (v) => typedArrayOf(Float32Array, [v])[0];
  const numbers = {
    parse: (text) => listMap(values(dom.svgNumbers(text), 1), (v) => float(v[0])),
    text: (items) => listJoin(listMap(items, (n) => dom.svgNumberText(n.value)), ' '),
    make: (value) => numberOf(number.create(value)),
    assign(n, value) { n.value = value; },
    read: (n) => n.value,
    slotsOf: numberOf,
    answer
  };

  // ── lengths ──
  // A length's number and its unit's place in the engine's table (`UNITS`), which SVGLength's types number from 1: past
  // those it numbers, an unknown one.
  const NUMBER = 0, KNOWN_UNITS = 10;
  const unitOf = (type, method) => {
    if (type < 1 || type > KNOWN_UNITS) throw new DOMException(`Failed to execute '${method}' on 'SVGLength': Cannot set value with unknown or invalid units (${type}).`, 'NotSupportedError');
    return type - 1;
  };
  // (…how many user units one of `unit` is: a percentage's or a font's relative to the element the length is of, with
  // none of which neither engine has a value)
  const relative = () => new DOMException('Could not resolve relative length.', 'NotSupportedError');
  const unitPx = (l, unit) => {
    if (unit === NUMBER) return 1;
    const list = l.reflects;
    // (…the page laid out first, as it stands: a percentage is of the viewport the element is in)
    return (list === undefined ? dom : laidOutDomOf(list.element) ?? dom).svgUnitPx(list?.element, unit, list?.axis);
  };
  const pxPer = (l, unit) => {
    const px = unitPx(l, unit);
    if (px !== px) throw relative();
    return px;
  };
  // (…to divide by: none of a percentage of nothing, or of a font of no size)
  const pxInto = (l, unit) => {
    const px = pxPer(l, unit);
    if (px === 0) throw relative();
    return px;
  };
  // …and to convert with, which SVG 2 does for a length of no element too, a percentage of 100 and the initial font size.
  // (Chrome 159 refuses to, Firefox 162 takes each for a user unit.)
  const OF_NO_ELEMENT = { __proto__: null, 1: 1, 2: 16, 3: 8 };
  const convertingPx = (l, unit) => (l.reflects === undefined ? OF_NO_ELEMENT[unit] : undefined) ?? pxInto(l, unit);
  const lengthText = (l) => dom.svgNumberText(l.number) + dom.svgUnitText(l.unit);
  const length = defineSVGLength({
    init(l, number, unit) {
      l.number = number;
      l.unit = unit;
    },
    get_unitType: (l) => (settled(l).unit < KNOWN_UNITS ? l.unit + 1 : 0),
    get_value: (l) => float(settled(l).number * pxPer(l, l.unit)),
    set_value(l, v) {
      modify(l, () => {
        l.number = float(v / pxInto(l, l.unit));
      });
    },
    get_valueInSpecifiedUnits: (l) => settled(l).number,
    set_valueInSpecifiedUnits(l, v) { modify(l, () => { l.number = v; }); },
    get_valueAsString: (l) => lengthText(settled(l)),
    set_valueAsString(l, v) {
      modify(l, () => {
        const parsed = dom.svgLengths(v);
        if (parsed === null || listLength(parsed) !== 2) throw new DOMException(`Failed to set the 'valueAsString' property on 'SVGLength': The value provided ('${v}') is invalid.`, 'SyntaxError');
        lengths.assign(l, parsed);
      });
    },
    newValueSpecifiedUnits(l, type, value) {
      modify(l, () => {
        const unit = unitOf(type, 'newValueSpecifiedUnits');
        l.number = value;
        l.unit = unit;
      });
    },
    convertToSpecifiedUnits(l, type) {
      modify(l, () => {
        const unit = unitOf(type, 'convertToSpecifiedUnits');
        l.number = float(l.number * convertingPx(l, l.unit) / convertingPx(l, unit));
        l.unit = unit;
      });
    }
  });
  const lengthOf = itemOf.SVGLength;
  const lengths = {
    parse(text) {
      const parsed = dom.svgLengths(text);
      return parsed === null ? listBuild(() => {}) : values(parsed, 2);
    },
    text: (items) => listJoin(listMap(items, lengthText), ' '),
    make: (value) => lengthOf(length.create(float(value[0]), value[1])),
    assign(l, value) {
      l.number = float(value[0]);
      l.unit = value[1];
    },
    read: (l) => [l.number, l.unit],
    slotsOf: lengthOf,
    answer
  };

  // ── points ──
  // SVGPoint is DOMPoint's other name, which reflects by its own members (geometry.js `coordinatesOf`).
  const points = {
    parse: (text) => values(dom.svgPoints(text), 2),
    text: (items) => dom.svgPointsText(f64(listFlatMap(items, (point) => [point.p[0], point.p[1]]))),
    make: (value) => pointAt(value[0], value[1]),
    assign(point, value) {
      point.p[0] = value[0];
      point.p[1] = value[1];
    },
    read: (point) => point.p,
    slotsOf: (o) => slotsOf(o, 'DOMPoint'),
    answer
  };

  // ── transforms ──
  // A transform's numbers (`numbers`), as the engine has them: its type, its angle, the centre it turns about, its matrix
  // — which its `matrix`, once asked for, is a DOMMatrix of that reflects it: changed, it makes the transform a `matrix()`.
  const TRANSFORM_NUMBERS = 10, MATRIX = 1, TRANSLATE = 2, SCALE = 3, ROTATE = 4, SKEW_X = 5, SKEW_Y = 6;
  const matrixTransform = (m) => [MATRIX, 0, 0, 0, m[0], m[1], m[2], m[3], m[4], m[5]];
  const componentsOf = (t) => [t.numbers[4], t.numbers[5], t.numbers[6], t.numbers[7], t.numbers[8], t.numbers[9]];
  const setNumbers = (t, now) => {
    t.numbers = now;
    if (t.matrix !== undefined) setComponents2D(t.matrix, componentsOf(t));
  };
  class ReflectingMatrix {
    constructor(transform) { this.transform = transform; }
    refresh() { settled(this.transform); }
    modifying() { if (this.transform.reflects !== undefined) this.transform.reflects.modifying(); }
    modified() {
      const { transform } = this;
      transform.numbers = matrixTransform(components2D(transform.matrix));
      if (transform.reflects !== undefined) transform.reflects.modified();
    }
  }
  const setTo = (type) => (t, x, y, z) => { modify(t, () => { setNumbers(t, dom.svgTransform(type, x, y, z)); }); };
  const transform = defineSVGTransform({
    init(t, numbers) { t.numbers = numbers; },
    get_type: (t) => settled(t).numbers[0],
    get_angle: (t) => settled(t).numbers[1],
    get_matrix(t) {
      const c = componentsOf(settled(t));
      if (t.matrix === undefined) {
        t.matrix = slotsOf(matrixFrom2D(c[0], c[1], c[2], c[3], c[4], c[5]), 'DOMMatrix');
        t.matrix.reflects = new ReflectingMatrix(t);
      }
      return t.matrix.owner;
    },
    setMatrix(t, matrix) {
      const numbers = matrixTransform(matrix2DComponents(matrix));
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
    parse: (text) => values(dom.svgTransforms(text), TRANSFORM_NUMBERS),
    text: (items) => dom.svgTransformsText(flat(items)),
    make: (numbers) => transformOf(transform.create(numbers)),
    assign: setNumbers,
    read: (t) => t.numbers,
    slotsOf: transformOf,
    answer
  };
  const transformFrom = (matrix) => transform.create(matrixTransform(matrix2DComponents(matrix)));

  // ── strings ──
  // requiredExtensions' tokens, white space between; systemLanguage's, commas between.
  const strings = {
    primitive: true,
    parse: (text) => dom.svgStrings(text, false),
    text: (items) => listJoin(items, ' '),
    answer: (v) => v
  };
  const languages = { ...strings, separator: ', ', parse: (text) => dom.svgStrings(text, true), text: (items) => listJoin(items, ', ') };

  const numberList = defineSVGNumberList(listMembers(numbers)), lengthList = defineSVGLengthList(listMembers(lengths));
  const pointList = defineSVGPointList(listMembers(points));
  const transformList = defineSVGTransformList({
    ...listMembers(transforms),
    createSVGTransformFromMatrix: (l, matrix) => transformFrom(matrix),
    consolidate(l) {
      const items = l.list.modifying();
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
  const animatedNumberList = defineSVGAnimatedNumberList(animated(numberList));
  const animatedLengthList = defineSVGAnimatedLengthList(animated(lengthList));
  const animatedTransformList = defineSVGAnimatedTransformList(animated(transformList));
  return {
    __proto__: null,
    interfaces: {
      __proto__: null,
      SVGNumber: number.interface, SVGLength: length.interface, SVGTransform: transform.interface,
      SVGNumberList: numberList.interface, SVGLengthList: lengthList.interface, SVGPointList: pointList.interface,
      SVGTransformList: transformList.interface, SVGStringList: stringList.interface,
      SVGAnimatedNumberList: animatedNumberList.interface, SVGAnimatedLengthList: animatedLengthList.interface,
      SVGAnimatedTransformList: animatedTransformList.interface
    },
    pointList, stringList, animatedNumberList, animatedLengthList, animatedTransformList,
    number: () => number.create(0),
    length: () => length.create(0, NUMBER),
    transform: () => transform.create(matrixTransform([1, 0, 0, 1, 0, 0])),
    transformFrom
  };
}
let made = null;
export const svgValues = () => (made ??= makeSVGValues());

// The getters of an element's members: `[SameObject]`, the list or the animated value of the attribute `attr` — a
// length's along `axis` (0 horizontal, 1 vertical) — made with the interfaces of the element's realm.
export const svgListOf = (type, member, attr, axis) => sameObject(member, (el) => svgValues()[type].create(el, attr, axis, false));
export const svgReadOnlyListOf = (type, member, attr) => sameObject(member, (el) => svgValues()[type].create(el, attr, undefined, true));
