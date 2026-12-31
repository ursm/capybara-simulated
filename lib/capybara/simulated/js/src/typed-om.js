// The CSS Typed OM (CSS Typed OM 1): style values as objects — a keyword, a number and its unit, a calculation, a
// transform, an image, a value with `var()`s in it — and the maps of them an element's computed style, its `style`
// attribute and a style rule answer. A value is parsed and serialized by the style engine (typed_om.rs), which tells what
// each comes to; the objects, the arithmetic of the numeric ones (css-numeric.js) and what a map's writes take are here.
//
// Made as a realm first needs one of them (`typedOM`), as the SVG DOM's values are: a page that never asks has none.
import { LAZY_INTERFACES, typedOMDefinitions } from './generated/bindings.js';
import { asciiLower } from './ascii.js';
import { numericArithmetic } from './css-numeric.js';
import { cssPropertyName, isSupportedCssPropertyName } from './css-utils.js';
import { DOMException } from './dom-exception.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import {
  NO_ARGUMENTS, builtList, dom, listAt, listConcat, listEach, listEvery, listFilter, listFirst, listJoin, listMap, listPush,
  listSlice, listSome, listSort, realmHooks
} from './engine.js';
import { matrixOfEntries, matrixStateOf, multipliedMatrices, transformedMatrix } from './geometry.js';
import { InternalSet, mathMax, mathMin, objectKeys, stringIndexOf, typedArrayOf } from './intrinsics.js';
import { sameObject } from './native-query-shadow.js';
import { ownRealm } from './own-realm.js';
import { computedValues, inlineValues } from './style-proxy.js';
import { PLATFORM, registerInterfacesMadeAsAsked, slotsOf } from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.typedOM), (name) => (o) => slotsOf(o, name) !== undefined);

const tangent = Math.tan;

// What the interfaces are made with and answer: made with them, so that a realm that has none of them has none of these
// functions either.
let made = null;
const typedOM = () => (made ??= makeTypedOM());
registerLazyInterfaces(LAZY_INTERFACES.typedOM, (name) => typedOM().interfaces[name]);

function makeTypedOM() {
  const {
    defineCSSImageValue, defineCSSKeywordValue, defineCSSMathClamp, defineCSSMathInvert, defineCSSMathMax,
    defineCSSMathMin, defineCSSMathNegate, defineCSSMathProduct, defineCSSMathSum, defineCSSMathValue,
    defineCSSMatrixComponent, defineCSSNumericArray, defineCSSNumericValue, defineCSSPerspective, defineCSSRotate,
    defineCSSScale, defineCSSSkew, defineCSSSkewX, defineCSSSkewY, defineCSSStyleValue, defineCSSTransformComponent,
    defineCSSTransformValue, defineCSSTranslate, defineCSSUnitValue, defineCSSUnparsedValue,
    defineCSSVariableReferenceValue, defineStylePropertyMap, defineStylePropertyMapReadOnly
  } = typedOMDefinitions();
  const {
    ANGLE, LENGTH, convertedTo, inUnit, matches, numericOf, numericText, sumValueOf, timeIn,
    typeOf, typeOfMath, typeRecord, unitNamed, unitOfTerm, unitText
  } = numericArithmetic();

  const valueOf = (o) => slotsOf(o, 'CSSStyleValue');
  const componentOf = (o) => slotsOf(o, 'CSSTransformComponent');
  const syntaxError = (message) => new DOMException(message, 'SyntaxError');

  // The members that make a value make one of the realm of the object they are called on (own-realm.js `ownRealm`), a list of
  // several alone the caller's (Web IDL's sequence): every object of these carries its realm.
  const REALM = {};
  const ownMembers = (name, members) => ownRealm(REALM, name, (o) => slotsOf(o, name), members);

  // ── numeric values ──
  const newUnit = (value, unit) => new CSSUnitValue(PLATFORM, value, unit);
  // "Rectify a numberish value."
  const rectified = (v) => (typeof v === 'number' ? newUnit(v, 'number') : v);
  const rectifiedAll = (values) => listMap(values, rectified);
  const typesOf = (values) => listMap(values, (v) => typeOf(numericOf(v)));
  // A calculation: the CSSMathValue of `operator` over `operands`, a TypeError where their types make none.
  function math(operator, operands) {
    switch (operator) {
      case 'sum': return new CSSMathSum(PLATFORM, operands);
      case 'product': return new CSSMathProduct(PLATFORM, operands);
      case 'negate': return new CSSMathNegate(PLATFORM, operands);
      case 'invert': return new CSSMathInvert(PLATFORM, operands);
      case 'min': return new CSSMathMin(PLATFORM, operands);
      case 'max': return new CSSMathMax(PLATFORM, operands);
      default: return new CSSMathClamp(PLATFORM, operands);
    }
  }
  function fillMath(slots, operator, operands) {
    if (operands.length === 0) throw syntaxError(`A ${operator} takes at least one value`);
    const type = typeOfMath(operator, typesOf(operands));
    if (type === null) throw new TypeError(`The types of the values of a ${operator} are not compatible`);
    slots.operator = operator;
    slots.operands = operands;
    slots.type = type;
    slots.realm = REALM;
  }
  const isUnit = (v, unit) => numericOf(v).unit !== undefined && (unit === undefined || numericOf(v).unit === unit);
  // "Negate" and "invert" a value: a calculation of one undone, a unit value's own number where that says it.
  function negated(v) {
    const slots = numericOf(v);
    if (slots.operator === 'negate') return slots.operands[0];
    return isUnit(v) ? newUnit(-slots.value, slots.unit) : math('negate', builtList([v]));
  }
  function inverted(v) {
    const slots = numericOf(v);
    if (slots.operator === 'invert') return slots.operands[0];
    if (!isUnit(v, 'number')) return math('invert', builtList([v]));
    if (slots.value === 0) throw new RangeError('A value cannot be divided by zero');
    return newUnit(1 / slots.value, 'number');
  }
  // `self` and `values` as the operands of `operator`: its own operands where it is one itself, and one unit value where
  // they are all of a unit.
  function combined(self, operator, values, combine) {
    const slots = numericOf(self);
    const operands = listConcat(slots.operator === operator ? slots.operands : [self], values);
    const { unit } = numericOf(operands[0]);
    if (unit !== undefined && listEvery(operands, (v) => isUnit(v, unit))) {
      let result = numericOf(operands[0]).value;
      listEach(listSlice(operands, 1), (v) => { result = combine(result, numericOf(v).value); });
      return newUnit(result, unit);
    }
    return math(operator, operands);
  }
  const plus = (a, b) => a + b;
  function multiplied(self, values) {
    const slots = numericOf(self);
    const operands = listConcat(slots.operator === 'product' ? slots.operands : [self], values);
    const others = listFilter(operands, (v) => !isUnit(v, 'number'));
    if (others.length > 1 || !listEvery(others, (v) => isUnit(v))) return math('product', operands);
    let result = 1;
    listEach(operands, (v) => { result *= numericOf(v).value; });
    return newUnit(result, others.length === 0 ? 'number' : numericOf(others[0]).unit);
  }
  // "Equal numeric values": the same tree, of the same numbers.
  function equalNumeric(a, b) {
    const x = numericOf(a), y = numericOf(b);
    if (x.operator !== y.operator) return false;
    if (x.operator === undefined) return x.unit === y.unit && x.value === y.value;
    return x.operands.length === y.operands.length && listEvery(x.operands, (operand, i) => equalNumeric(operand, y.operands[i]));
  }
  const knownUnit = (unit) => {
    const name = asciiLower(unit);
    if (unitNamed(name) === undefined) throw syntaxError(`Invalid unit: ${unit}`);
    return name;
  };
  function toUnit(self, unit) {
    const name = knownUnit(unit), value = inUnit(numericOf(self), name);
    if (value === null) throw new TypeError(`Cannot convert to ${unit}`);
    return newUnit(value, name);
  }
  function toSum(self, units) {
    const names = listMap(units, knownUnit);
    const sum = sumValueOf(numericOf(self));
    let terms = sum === null ? null : listMap(sum, unitOfTerm);
    if (terms === null || listSome(terms, (term) => term === null)) throw new TypeError('The value is no sum of unit values');
    if (names.length === 0) {
      listSort(terms, (a, b) => (a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0));
      return math('sum', listMap(terms, (term) => newUnit(term[0], term[1])));
    }
    const operands = listMap(names, (name) => {
      let value = 0;
      terms = listFilter(terms, (term) => {
        const more = convertedTo(term[0], term[1], name);
        if (more !== null) value += more;
        return more === null;
      });
      return newUnit(value, name);
    });
    if (terms.length > 0) throw new TypeError('The value has a unit that none of those given is compatible with');
    return math('sum', operands);
  }

  // ── serialization ──
  const written = (n) => dom.cssNumberText(n);
  // (…a number in full, for the style engine to read)
  const exact = (n) => `${n}`;
  // (…its members kept apart where one would else run together with the next into a token of neither)
  function unparsedText(slots) {
    let text = '', last = '';
    listEach(slots.members, (member) => {
      const next = typeof member === 'string' ? member : referenceText(slotsOf(member, 'CSSVariableReferenceValue'));
      if (next === '') return;
      text += last !== '' && dom.cssRunsTogether(last, next) ? `/**/${next}` : next;
      last = next;
    });
    return text;
  }
  const referenceText = ({ variable, fallback }) => `var(${variable}${fallback === null ? '' : `,${unparsedText(valueOf(fallback))}`})`;
  // "Serialize a CSSStyleValue", its numbers as `write` writes one.
  function styleText(slots, write = written) {
    if (slots.CSSNumericValue) return numericText(slots, write);
    if (slots.CSSKeywordValue) return dom.cssEscape(slots.value);
    if (slots.CSSUnparsedValue) return unparsedText(slots);
    if (slots.CSSTransformValue) return listJoin(listMap(slots.components, (c) => componentText(componentOf(c), write)), ' ');
    return slots.text;
  }
  function componentText(slots, write = written) {
    const text = (v) => numericText(numericOf(v), write);
    if (slots.CSSTranslate) return slots.is2D ? `translate(${text(slots.x)}, ${text(slots.y)})` : `translate3d(${text(slots.x)}, ${text(slots.y)}, ${text(slots.z)})`;
    if (slots.CSSRotate) return slots.is2D ? `rotate(${text(slots.angle)})` : `rotate3d(${text(slots.x)}, ${text(slots.y)}, ${text(slots.z)}, ${text(slots.angle)})`;
    // (…both its values, where the draft leaves out one equal to the other: both browsers')
    if (slots.CSSScale) return slots.is2D ? `scale(${text(slots.x)}, ${text(slots.y)})` : `scale3d(${text(slots.x)}, ${text(slots.y)}, ${text(slots.z)})`;
    if (slots.CSSSkew) {
      const ay = numericOf(slots.ay);
      return ay.unit !== undefined && ay.value === 0 ? `skew(${text(slots.ax)})` : `skew(${text(slots.ax)}, ${text(slots.ay)})`;
    }
    if (slots.CSSSkewX) return `skewX(${text(slots.ax)})`;
    if (slots.CSSSkewY) return `skewY(${text(slots.ay)})`;
    if (slots.CSSPerspective) {
      const length = numericOf(slots.length);
      if (length === undefined) return `perspective(${styleText(valueOf(slots.length))})`;
      return `perspective(${length.unit !== undefined ? unitText(length, write, 0) : numericText(length, write)})`;
    }
    const { m } = matrixStateOf(slots.matrix);
    return dom.matrixText(slots.is2D ? flat(m) : m, slots.is2D);
  }

  // ── transforms ──
  const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  // A 4×4 matrix with nothing but its 2D entries.
  const flat = (m) => typedArrayOf(Float64Array, [m[0], m[1], 0, 0, m[4], m[5], 0, 0, 0, 0, 1, 0, m[12], m[13], 0, 1]);
  const isFlat = (m) => listEvery([2, 3, 6, 7, 8, 9, 11, 14], (i) => m[i] === 0) && m[10] === 1 && m[15] === 1;
  // The number a component's value comes to in `unit`.
  function used(v, unit) {
    const value = inUnit(numericOf(v), unit);
    if (value === null) throw new TypeError(`The value cannot be converted to ${unit}`);
    return value;
  }
  // `toMatrix()`, as `{ m, is2D }`: a 2D matrix of a 3D component too, where it comes to one — both browsers', where the
  // draft has it 2D as the component is.
  function usedMatrix(component) {
    const { m, is2D } = componentMatrix(componentOf(component));
    return { m, is2D: is2D || isFlat(m) };
  }
  function componentMatrix(slots) {
    const { is2D } = slots;
    const by = (method, args) => transformedMatrix(IDENTITY, is2D, method, args);
    if (slots.CSSTranslate) return by('translate', [used(slots.x, 'px'), used(slots.y, 'px'), is2D ? 0 : used(slots.z, 'px')]);
    if (slots.CSSScale) return by('scale', [used(slots.x, 'number'), used(slots.y, 'number'), is2D ? 1 : used(slots.z, 'number'), 0, 0, 0]);
    if (slots.CSSRotate) {
      if (is2D) return by('rotate', [used(slots.angle, 'deg'), undefined, undefined]);
      return by('rotateAxisAngle', [used(slots.x, 'number'), used(slots.y, 'number'), used(slots.z, 'number'), used(slots.angle, 'deg')]);
    }
    if (slots.CSSMatrixComponent) {
      const matrix = matrixStateOf(slots.matrix);
      return { m: is2D ? flat(matrix.m) : matrix.m, is2D };
    }
    const m = listSlice(IDENTITY);
    if (slots.CSSPerspective) {
      // (…none for `none`, and no less than 1px)
      if (numericOf(slots.length) !== undefined) {
        const length = used(slots.length, 'px');
        m[11] = -1 / (length < 1 ? 1 : length);
      }
      return { m, is2D };
    }
    const slope = (angle) => tangent(used(angle, 'rad'));
    if (slots.ax !== undefined) m[4] = slope(slots.ax);
    if (slots.ay !== undefined) m[1] = slope(slots.ay);
    return { m, is2D };
  }

  // ── what the style engine answers ──
  // A value as typed_om.rs writes one: `[kind, …]`, the kinds numbered here as there (`Value`).
  const KEYWORD = 1, UNPARSED = 2, IMAGE = 3, UNIT = 4, MATH = 5, TRANSFORM = 6;
  const MATH_OPERATORS = ['sum', 'product', 'negate', 'invert', 'min', 'max', 'clamp'];
  const TRANSLATE = 0, ROTATE = 1, SCALE = 2, SKEW = 3, SKEW_X = 4, SKEW_Y = 5, PERSPECTIVE = 6;
  // …as its object, of the property `property`: `[UNPARSED, segment…]`, `[UNIT, value, unit]`, `[MATH, operator,
  // operand…]`, `[TRANSFORM, component…]` and `[kind, text]`.
  function reified(property, value) {
    switch (value[0]) {
      case KEYWORD: return new CSSKeywordValue(PLATFORM, value[1]);
      case UNPARSED: return unparsed(value);
      case IMAGE: return new CSSImageValue(PLATFORM, value[1]);
      case UNIT: return newUnit(value[1], value[2]);
      case MATH: return math(MATH_OPERATORS[value[1]], reifiedAll(property, listSlice(value, 2)));
      case TRANSFORM: return new CSSTransformValue(PLATFORM, listMap(listSlice(value, 1), reifiedComponent));
      default: return new CSSStyleValue(PLATFORM, property, value[1]);
    }
  }
  const reifiedAll = (property, values) => listMap(values, (value) => reified(property, value));
  // (…a segment a string, or `[name, fallback]`, a `var()`)
  const unparsed = (value) => new CSSUnparsedValue(PLATFORM, listMap(listSlice(value, 1), (segment) =>
    (typeof segment === 'string' ? segment : new CSSVariableReferenceValue(PLATFORM, segment[0], segment[1] === null ? null : unparsed(segment[1])))));
  // (…`[kind, is2D, value…]`, or `[MATRIX, is2D, entry…]`)
  function reifiedComponent(component) {
    const is2D = component[1];
    if (component[0] > PERSPECTIVE) return new CSSMatrixComponent(PLATFORM, matrixOfEntries(listSlice(component, 2), is2D), is2D);
    const v = reifiedAll(null, listSlice(component, 2));
    switch (component[0]) {
      case TRANSLATE: return new CSSTranslate(PLATFORM, v[0], v[1], v[2], is2D);
      case ROTATE: return new CSSRotate(PLATFORM, v[0], v[1], v[2], v[3], is2D);
      case SCALE: return new CSSScale(PLATFORM, v[0], v[1], v[2], is2D);
      case SKEW: return new CSSSkew(PLATFORM, v[0], v[1]);
      case SKEW_X: return new CSSSkewX(PLATFORM, v[0]);
      case SKEW_Y: return new CSSSkewY(PLATFORM, v[0]);
      default: return new CSSPerspective(PLATFORM, v[0]);
    }
  }

  // ── parsing ──
  // A property's name as a map or `parse()` takes it: a TypeError for what is none.
  // (…a legacy alias the property itself, CSS Cascade 5 §3.1.1: Chrome's, where the style engine and Firefox make a
  // shorthand of it)
  const LEGACY_ALIASES = { __proto__: null, '-webkit-perspective': 'perspective', '-webkit-transform': 'transform' };
  const isCustom = (name) => stringIndexOf(name, '--') === 0;
  function propertyNamed(property) {
    const given = cssPropertyName(property), name = LEGACY_ALIASES[given] ?? given;
    if (isCustom(name) ? name.length === 2 : !isSupportedCssPropertyName(name)) throw new TypeError(`Invalid property name: ${property}`);
    return name;
  }
  function parsed(property, text) {
    const name = propertyNamed(property), values = dom.typedParse(name, text);
    if (values === null) throw new TypeError(`Invalid value for ${name}: ${text}`);
    return reifiedAll(name, values);
  }

  // ── writing a map ──
  // What `set()` and `append()` write of `values`, each as the property `name` takes it, joined as the list they are.
  function writtenText(name, values) {
    const single = values.length === 1;
    return listJoin(listMap(values, (value) => {
      const slots = typeof value === 'string' ? undefined : valueOf(value);
      if (slots === undefined ? hasReference(name, value) : slots.CSSUnparsedValue) {
        if (!single) throw new TypeError('A value with a var() in it is the only one of its property');
      } else if (slots?.property !== undefined && slots.property !== name) {
        throw new TypeError(`The value is one of ${slots.property}, not ${name}`);
      } else if (slots !== undefined && slots.property === undefined && isCustom(name) && hasReference(name, styleText(slots, exact))) {
        // (…any tokens are a custom property's, and an object none but an unparsed one's: `CSS.px(1)` matches a length, and
        // no `<declaration-value>` — Chrome's; Firefox takes it)
        throw new TypeError(`${name} takes tokens, no such value`);
      }
      return slots === undefined ? value : valueText(name, slots);
    }), ', ');
  }
  // (…any text a custom property's, but a CSS-wide keyword)
  const hasReference = (name, text) => {
    const values = dom.typedParse(name, text);
    return values !== null && values[0][0] === UNPARSED;
  };
  // …an object's text for the property: one its grammar has no such number for in `calc()`, which takes any and is clamped
  // to it; and a bare number none for the length `0` would be.
  function valueText(name, slots) {
    const text = styleText(slots, exact);
    if (slots.unit === undefined || isCustom(name)) return text;
    // (…`0` a length too, where the property takes one)
    if (slots.unit === 'number' && slots.value === 0 && dom.typedParse(name, '1') === null) throw new TypeError(`${name} takes no number`);
    return dom.typedParse(name, text) === null && dom.typedTakesNumbers(name) ? `calc(${text})` : text;
  }
  function write(source, name, text) {
    // (…nothing in it no value of a custom property's either, which its grammar would have: both browsers')
    if (text === '' || dom.typedParse(name, text) === null) throw new TypeError(`Invalid value for ${name}: ${text}`);
    source.set(name, text);
  }
  function setValues(source, property, values) {
    const name = propertyNamed(property);
    if (values.length === 0) throw new TypeError(`No value for ${name}`);
    if (values.length > 1 && !dom.typedIsList(name)) throw new TypeError(`${name} takes a single value`);
    write(source, name, writtenText(name, values));
  }
  function appendValues(source, property, values) {
    const name = propertyNamed(property);
    if (!dom.typedIsList(name)) throw new TypeError(`${name} is no list of values`);
    if (values.length === 0) return;
    const text = writtenText(name, values), current = source.read(name);
    if (hasReference(name, text) || current !== null && current[0][0] === UNPARSED) throw new TypeError('A value with a var() in it is no list to append to');
    write(source, name, current === null ? text : `${source.text(name)}, ${text}`);
  }

  // The members of an indexed list a page may change: an index past its end none's but the next one's.
  function indexed(listOfObject) {
    return {
      get_length: (o) => listOfObject(o).length,
      getter: (o, i) => listAt(listOfObject(o), i) ?? null,
      setter(o, i, v) {
        const list = listOfObject(o);
        if (i > list.length) throw new RangeError(`The index ${i} is past the end of the list`);
        if (i === list.length) listPush(list, v);
        else list[i] = v;
      }
    };
  }

  // ── the interfaces ──
  const textOf = (o) => styleText(valueOf(o));
  const CSSStyleValue = defineCSSStyleValue({
    init(slots, property, text) {
      slots.property = property;
      slots.text = text;
    },
    stringify: textOf,
    parse: (self, property, text) => parsed(property, text)[0],
    parseAll: (self, property, text) => builtList(parsed(property, text))
  });

  // ── unparsed values, keywords and images ──
  const fillUnparsed = (slots, members) => { slots.members = members; };
  const CSSUnparsedValue = defineCSSUnparsedValue(CSSStyleValue, {
    init: fillUnparsed,
    construct: fillUnparsed,
    ...indexed((o) => valueOf(o).members)
  });
  const variableNamed = (variable) => {
    if (!isCustom(variable) || variable.length === 2) throw new TypeError(`Invalid custom property name: ${variable}`);
    return variable;
  };
  const referenceOf = (o) => slotsOf(o, 'CSSVariableReferenceValue');
  const fillReference = (slots, variable, fallback) => {
    slots.variable = variableNamed(variable);
    slots.fallback = fallback;
  };
  const CSSVariableReferenceValue = defineCSSVariableReferenceValue({
    init: fillReference,
    construct: fillReference,
    get_variable: (o) => referenceOf(o).variable,
    set_variable(o, v) { referenceOf(o).variable = variableNamed(v); }
  });
  const keywordNamed = (value) => {
    if (value === '') throw new TypeError('A keyword is not empty');
    return value;
  };
  const fillKeyword = (slots, value) => { slots.value = keywordNamed(value); };
  const CSSKeywordValue = defineCSSKeywordValue(CSSStyleValue, {
    init: fillKeyword,
    construct: fillKeyword,
    get_value: (o) => valueOf(o).value,
    set_value(o, v) { fillKeyword(valueOf(o), v); }
  });
  const CSSImageValue = defineCSSImageValue(CSSStyleValue, {
    // (…of no property in particular, any that takes an image taking it: both browsers', where the draft has it one of the
    // property it was parsed for)
    init(slots, text) { slots.text = text; }
  });

  // ── numeric values ──
  const least = (operator, pick) => (self, values) => combined(self, operator, rectifiedAll(values), pick);
  const CSSNumericValue = defineCSSNumericValue(CSSStyleValue, {
    ...ownMembers('CSSNumericValue', {
      add: (self, values) => combined(self, 'sum', rectifiedAll(values), plus),
      sub: (self, values) => combined(self, 'sum', listMap(rectifiedAll(values), negated), plus),
      mul: (self, values) => multiplied(self, rectifiedAll(values)),
      div: (self, values) => multiplied(self, listMap(rectifiedAll(values), inverted)),
      min: least('min', mathMin),
      max: least('max', mathMax),
      to: toUnit,
      toSum
    }),
    equals: (self, values) => listEvery(rectifiedAll(values), (value) => equalNumeric(self, value)),
    type: (self) => typeRecord(typeOf(numericOf(self))),
    parse(self, text) {
      const value = dom.typedNumeric(text);
      if (value === null) throw syntaxError(`Invalid math expression: ${text}`);
      // (…a calculation of types that don't go together a syntax error here)
      try {
        return reified(null, value);
      } catch {
        throw syntaxError(`Invalid math expression: ${text}`);
      }
    }
  });
  const fillUnit = (slots, value, unit) => {
    slots.value = value;
    slots.unit = unit;
    slots.realm = REALM;
  };
  const CSSUnitValue = defineCSSUnitValue(CSSNumericValue, {
    init: fillUnit,
    construct(slots, value, unit) {
      const name = asciiLower(unit);
      if (unitNamed(name) === undefined) throw new TypeError(`Invalid unit: ${unit}`);
      fillUnit(slots, value, name);
    },
    get_value: (o) => numericOf(o).value,
    set_value(o, v) { numericOf(o).value = v; }
  });
  const numericArray = defineCSSNumericArray({
    init(slots, values) { slots.values = values; },
    get_length: (slots) => slots.values.length,
    getter: (slots, i) => listAt(slots.values, i) ?? null
  });
  const CSSMathValue = defineCSSMathValue(CSSNumericValue, {});
  const operand = (i) => (o) => numericOf(o).operands[i];
  // (…of a list of values, `values` an object of them; …)
  const listed = (name, operator) => ({
    init: (slots, operands) => fillMath(slots, operator, operands),
    construct: (slots, args) => fillMath(slots, operator, rectifiedAll(args)),
    ...ownMembers(name, {
      get_values(o) {
        const slots = numericOf(o);
        return (slots.values ??= numericArray.create(slots.operands));
      }
    })
  });
  // (…of one)
  const single = (operator) => ({
    init: (slots, operands) => fillMath(slots, operator, operands),
    construct: (slots, arg) => fillMath(slots, operator, rectifiedAll([arg])),
    get_value: operand(0)
  });
  const CSSMathSum = defineCSSMathSum(CSSMathValue, listed('CSSMathSum', 'sum'));
  const CSSMathProduct = defineCSSMathProduct(CSSMathValue, listed('CSSMathProduct', 'product'));
  const CSSMathMin = defineCSSMathMin(CSSMathValue, listed('CSSMathMin', 'min'));
  const CSSMathMax = defineCSSMathMax(CSSMathValue, listed('CSSMathMax', 'max'));
  const CSSMathNegate = defineCSSMathNegate(CSSMathValue, single('negate'));
  const CSSMathInvert = defineCSSMathInvert(CSSMathValue, single('invert'));
  const CSSMathClamp = defineCSSMathClamp(CSSMathValue, {
    init: (slots, operands) => fillMath(slots, 'clamp', operands),
    construct: (slots, lower, value, upper) => fillMath(slots, 'clamp', rectifiedAll([lower, value, upper])),
    get_lower: operand(0),
    get_value: operand(1),
    get_upper: operand(2)
  });

  // ── transforms ──
  const CSSTransformComponent = defineCSSTransformComponent({
    stringify: (o) => componentText(componentOf(o)),
    get_is2D: (o) => componentOf(o).is2D,
    // (…a skew always 2D, a perspective never: set to no effect)
    set_is2D(o, v) {
      const slots = componentOf(o);
      if (slots.fixed !== true) slots.is2D = v;
    },
    ...ownMembers('CSSTransformComponent', {
      toMatrix(o) {
        const { m, is2D } = usedMatrix(o);
        return matrixOfEntries(m, is2D);
      }
    })
  });
  const fillComponent = (slots, is2D) => {
    slots.is2D = is2D;
    slots.realm = REALM;
  };
  // An attribute's value, of the type it takes: a TypeError for another.
  const typed = (base, percentages) => (v) => {
    const value = rectified(v);
    if (!matches(typeOf(numericOf(value)), base, percentages)) throw new TypeError(`The value is of no type that is ${base === null ? 'a number' : base === ANGLE ? 'an angle' : 'a length'}`);
    return value;
  };
  const number = typed(null, false), angle = typed(ANGLE, false), length = typed(LENGTH, false), lengthPercentage = typed(LENGTH, true);
  const setters = (name, types) => {
    const members = { __proto__: null };
    listEach(objectKeys(types), (member) => { members[`set_${member}`] = (o, v) => { componentOf(o)[member] = types[member](v); }; });
    return ownMembers(name, members);
  };
  const translation = (slots, x, y, z, is2D) => {
    slots.x = lengthPercentage(x);
    slots.y = lengthPercentage(y);
    slots.z = z === undefined ? newUnit(0, 'px') : length(z);
    fillComponent(slots, is2D);
  };
  const CSSTranslate = defineCSSTranslate(CSSTransformComponent, {
    init: translation,
    construct: (slots, x, y, z) => translation(slots, x, y, z, z === undefined),
    ...setters('CSSTranslate', { x: lengthPercentage, y: lengthPercentage, z: length })
  });
  const rotation = (slots, x, y, z, by, is2D) => {
    slots.x = number(x);
    slots.y = number(y);
    slots.z = number(z);
    slots.angle = angle(by);
    fillComponent(slots, is2D);
  };
  const CSSRotate = defineCSSRotate(CSSTransformComponent, {
    init: rotation,
    construct_angle: (slots, by) => rotation(slots, 0, 0, 1, by, true),
    construct_x_y_z_angle: (slots, x, y, z, by) => rotation(slots, x, y, z, by, false),
    ...setters('CSSRotate', { x: number, y: number, z: number, angle })
  });
  const scaling = (slots, x, y, z, is2D) => {
    slots.x = number(x);
    slots.y = number(y);
    slots.z = number(z === undefined ? 1 : z);
    fillComponent(slots, is2D);
  };
  const CSSScale = defineCSSScale(CSSTransformComponent, {
    init: scaling,
    construct: (slots, x, y, z) => scaling(slots, x, y, z, z === undefined),
    ...setters('CSSScale', { x: number, y: number, z: number })
  });
  const skewed = (name, types, fill) => ({ init: fill, construct: fill, ...setters(name, types) });
  const fillFixed = (slots, is2D) => {
    fillComponent(slots, is2D);
    slots.fixed = true;
  };
  const CSSSkew = defineCSSSkew(CSSTransformComponent, skewed('CSSSkew', { ax: angle, ay: angle }, (slots, ax, ay) => {
    slots.ax = angle(ax);
    slots.ay = angle(ay);
    fillFixed(slots, true);
  }));
  const CSSSkewX = defineCSSSkewX(CSSTransformComponent, skewed('CSSSkewX', { ax: angle }, (slots, ax) => {
    slots.ax = angle(ax);
    fillFixed(slots, true);
  }));
  const CSSSkewY = defineCSSSkewY(CSSTransformComponent, skewed('CSSSkewY', { ay: angle }, (slots, ay) => {
    slots.ay = angle(ay);
    fillFixed(slots, true);
  }));
  // (…a length, or the keyword `none`)
  const perspectiveLength = (v) => {
    if (typeof v !== 'string' && numericOf(v) !== undefined) return length(v);
    const keyword = typeof v === 'string' ? new CSSKeywordValue(PLATFORM, v) : v;
    if (asciiLower(valueOf(keyword).value) !== 'none') throw new TypeError(`Invalid keyword: ${valueOf(keyword).value}`);
    return keyword;
  };
  const perspective = (slots, v) => {
    slots.length = perspectiveLength(v);
    fillFixed(slots, false);
  };
  const CSSPerspective = defineCSSPerspective(CSSTransformComponent, { init: perspective, construct: perspective, ...setters('CSSPerspective', { length: perspectiveLength }) });
  const CSSMatrixComponent = defineCSSMatrixComponent(CSSTransformComponent, {
    init(slots, matrix, is2D) {
      slots.matrix = matrix;
      fillComponent(slots, is2D);
    },
    construct(slots, matrix, options) {
      const state = matrixStateOf(matrix);
      slots.matrix = matrixOfEntries(state.m, state.is2D);
      fillComponent(slots, options.is2D ?? state.is2D);
    },
    set_matrix(o, v) { componentOf(o).matrix = v; }
  });
  const fillTransform = (slots, components) => {
    if (components.length === 0) throw new TypeError('A transform has at least one component');
    slots.components = components;
    slots.realm = REALM;
  };
  const componentsOf = (o) => valueOf(o).components;
  const is2D = (o) => listEvery(componentsOf(o), (c) => componentOf(c).is2D);
  const CSSTransformValue = defineCSSTransformValue(CSSStyleValue, {
    init: fillTransform,
    construct: fillTransform,
    ...indexed(componentsOf),
    get_is2D: is2D,
    ...ownMembers('CSSTransformValue', {
      toMatrix(o) {
        const matrices = listMap(componentsOf(o), usedMatrix);
        let m = IDENTITY;
        listEach(matrices, (matrix) => { m = multipliedMatrices(m, matrix.m); });
        return matrixOfEntries(m, listEvery(matrices, (matrix) => matrix.is2D));
      }
    })
  });

  // ── maps ──
  const sourceOf = (o) => slotsOf(o, 'StylePropertyMapReadOnly').source;
  const { valuesOf } = ownMembers('StylePropertyMapReadOnly', {
    valuesOf(o, name) {
      const values = sourceOf(o).read(name);
      return values === null ? NO_ARGUMENTS : reifiedAll(name, values);
    }
  });
  const init = (slots, source) => {
    slots.source = source;
    slots.realm = REALM;
  };
  const StylePropertyMapReadOnly = defineStylePropertyMapReadOnly({
    init,
    get: (o, property) => listFirst(valuesOf(o, propertyNamed(property))),
    getAll: (o, property) => builtList(valuesOf(o, propertyNamed(property))),
    has: (o, property) => sourceOf(o).read(propertyNamed(property)) !== null,
    get_size: (o) => sourceOf(o).size(),
    pairAt(o, i) {
      const name = sourceOf(o).nameAt(i);
      return name === undefined ? undefined : [name, builtList(valuesOf(o, name))];
    }
  });
  const StylePropertyMap = defineStylePropertyMap(StylePropertyMapReadOnly, {
    init,
    set: (o, property, values) => { setValues(sourceOf(o), property, values); },
    append: (o, property, values) => { appendValues(sourceOf(o), property, values); },
    delete: (o, property) => { sourceOf(o).remove(propertyNamed(property)); },
    clear: (o) => { sourceOf(o).clear(); }
  });

  const interfaces = interfacesMade({
    __proto__: null, CSSStyleValue, CSSUnparsedValue, CSSVariableReferenceValue, CSSKeywordValue, CSSImageValue,
    CSSNumericValue, CSSUnitValue, CSSNumericArray: numericArray.interface, CSSMathValue, CSSMathSum, CSSMathProduct,
    CSSMathNegate, CSSMathInvert, CSSMathMin, CSSMathMax, CSSMathClamp, CSSTransformComponent, CSSTransformValue, CSSTranslate,
    CSSRotate, CSSScale, CSSSkew, CSSSkewX, CSSSkewY, CSSPerspective, CSSMatrixComponent, StylePropertyMapReadOnly, StylePropertyMap
  });
  realmHooks.withholdWindowOnlyMembers?.(interfaces);
  return {
    interfaces,
    newUnit,
    timeIn,
    textOf,
    numeric: (text) => reified(null, dom.typedNumeric(text)),
    propertyMap: (source) => new StylePropertyMap(PLATFORM, source),
    readOnlyPropertyMap: (source) => new StylePropertyMapReadOnly(PLATFORM, source)
  };
}

// ── what the platform asks of them ──
export const propertyMap = (source) => typedOM().propertyMap(source);
export const attributeStyleMapOf = sameObject('attributeStyleMap', (el) => propertyMap(inlineValues(el)));
export const computedStyleMapOf = sameObject('computedStyleMap', (el) => typedOM().readOnlyPropertyMap(computedValues(el)));
// A factory of the `CSS` namespace's (§4.6), named as its unit is written: `CSS.Q(1)`.
export const unitValue = (name, value) => typedOM().newUnit(value, asciiLower(name));
// A CSSNumberish time as a time-based timeline has it, in milliseconds…
export const timeOf = (time) => (time === null || typeof time === 'number' ? time : typedOM().timeIn('ms', time));
// …and as a progress-based one does, in percent: a number is none.
export function percentOf(time) {
  if (typeof time === 'number') throw new TypeError('The time is a number, on a timeline whose times are percentages');
  return time === null ? null : typedOM().timeIn('percent', time);
}
// A style value as CSS writes it.
export const styleValueText = (value) => typedOM().textOf(value);
// …and the numeric value `text`, one, is.
export const numericValue = (text) => typedOM().numeric(text);
