// The arithmetic of the Typed OM's numeric values (CSS Typed OM 1 §4): their units, the types those make (§4.2) and how
// types add and multiply, the sum value a calculation comes to (§4.4), and their serialization (§6.7) — of the values'
// slots (typed-om.js makes the objects): `value` and `unit` of a CSSUnitValue; of a CSSMathValue its `operator`, the
// numeric values it is of (`operands`), and its `type`. Made with those objects, for a page that asks for them.
import {
  listEach, listEvery, listFilter, listFind, listJoin, listMap, listSlice, listSome, newList, objectFromList
} from './engine.js';
import { mathMax, mathMin, objectKeys } from './intrinsics.js';
import { slotsOf } from './webidl.js';

export function numericArithmetic() {
  const numericOf = (o) => slotsOf(o, 'CSSNumericValue');

  // ── units ──
  // The base types (`CSSNumericBaseType`), in the order the draft lists them; a type's `powers` are of these, by position,
  // and its `hint` (its percent hint) one of these positions, or null.
  const BASE_TYPES = ['length', 'angle', 'time', 'frequency', 'resolution', 'flex', 'percent'];
  const PERCENT = 6;
  // A unit: its base type's position (null: a number's), the canonical unit of its set of compatible units, and how many of
  // that one of it is. Each relative length is a set of its own.
  function makeUnitTable() {
    const table = { __proto__: null, number: { base: null, canonical: 'number', ratio: 1 }, percent: { base: PERCENT, canonical: 'percent', ratio: 1 } };
    const compatible = (base, canonical, ratios) => listEach(objectKeys(ratios), (unit) => { table[unit] = { base, canonical, ratio: ratios[unit] }; });
    listEach([
      'cap', 'ch', 'em', 'ex', 'ic', 'lh', 'rcap', 'rch', 'rem', 'rex', 'ric', 'rlh', 'vw', 'vh', 'vi', 'vb', 'vmin', 'vmax',
      'svw', 'svh', 'svi', 'svb', 'svmin', 'svmax', 'lvw', 'lvh', 'lvi', 'lvb', 'lvmin', 'lvmax', 'dvw', 'dvh', 'dvi', 'dvb',
      'dvmin', 'dvmax', 'cqw', 'cqh', 'cqi', 'cqb', 'cqmin', 'cqmax'
    ], (unit) => compatible(0, unit, { [unit]: 1 }));
    compatible(0, 'px', { cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, in: 96, pt: 96 / 72, pc: 16, px: 1 });
    compatible(1, 'deg', { deg: 1, grad: 0.9, rad: 180 / Math.PI, turn: 360 });
    compatible(2, 's', { s: 1, ms: 0.001 });
    compatible(3, 'hz', { hz: 1, khz: 1000 });
    compatible(4, 'dppx', { dpi: 1 / 96, dpcm: 2.54 / 96, dppx: 1, x: 1 });
    compatible(5, 'fr', { fr: 1 });
    return table;
  }
  // …the one named `unit` — in lower case — or undefined.
  const unitTable = makeUnitTable();
  const unitNamed = (unit) => unitTable[unit];
  // `value` of `from` in `to`, two units of one set.
  const converted = (value, from, to) => (from === to ? value : value * from.ratio / to.ratio);

  // ── types ──
  const NO_POWERS = [0, 0, 0, 0, 0, 0, 0];
  const typeOfBase = (base) => ({ powers: listMap(NO_POWERS, (none, i) => (i === base ? 1 : 0)), hint: null });
  const typeOf = (slots) => slots.type ?? typeOfBase(unitNamed(slots.unit).base);
  // "Apply the percent hint `hint` to a type."
  function hinted(type, hint) {
    const powers = listSlice(type.powers);
    if (hint !== PERCENT) {
      powers[hint] += powers[PERCENT];
      powers[PERCENT] = 0;
    }
    return { powers, hint };
  }
  // …the hint one of two types has applied to the other: null where they have one each, not the same.
  function agreeing(a, b) {
    if (a.hint === b.hint) return [a, b];
    if (a.hint !== null && b.hint !== null) return null;
    return a.hint === null ? [hinted(a, b.hint), b] : [a, hinted(b, a.hint)];
  }
  const samePowers = (a, b) => listEvery(a.powers, (power, i) => power === b.powers[i]);
  // "Add two types": null where they don't.
  function sumOfTypes(first, second) {
    const pair = agreeing(first, second);
    if (pair === null) return null;
    const a = pair[0], b = pair[1];
    if (samePowers(a, b)) return a;
    if (a.powers[PERCENT] === 0 && b.powers[PERCENT] === 0) return null;
    for (let base = 0; base < PERCENT; base++) {
      if (a.powers[base] === 0 && b.powers[base] === 0) continue;
      const x = hinted(a, base), y = hinted(b, base);
      if (samePowers(x, y)) return x;
    }
    return null;
  }
  // "Multiply two types": null where they don't.
  function productOfTypes(first, second) {
    const pair = agreeing(first, second);
    return pair === null ? null : { powers: listMap(pair[0].powers, (power, i) => power + pair[1].powers[i]), hint: pair[0].hint };
  }
  const invertedType = (type) => ({ powers: listMap(type.powers, (power) => 0 - power), hint: type.hint });
  // …and the type of a calculation: `operator` of values of `types`, null where it has none.
  function typeOfMath(operator, types) {
    if (operator === 'negate') return types[0];
    if (operator === 'invert') return invertedType(types[0]);
    const combine = operator === 'product' ? productOfTypes : sumOfTypes;
    let type = types[0];
    for (let i = 1; i < types.length && type !== null; i++) type = combine(type, types[i]);
    return type;
  }

  // Whether a type matches `<number>`, `<angle>`, `<length>` or `<length-percentage>` (§4.2): `base` its position, null a
  // number's — the percentages in it, where it may have any, resolved against that base.
  function matches(type, base, percentages = false) {
    if (type.hint !== null && !(percentages && type.hint === base)) return false;
    const wanted = (position) => listEvery(type.powers, (power, i) => power === (i === position ? 1 : 0));
    return wanted(base) || (percentages && wanted(PERCENT));
  }
  const LENGTH = 0, ANGLE = 1;

  // `type()`: a CSSNumericType, its members the powers that are not 0 and the percent hint.
  function typeRecord(type) {
    // (…a dictionary's members in the order of their names)
    const members = listMap(['angle', 'flex', 'frequency', 'length', 'percent', 'percentHint', 'resolution', 'time'], (member) => {
      if (member === 'percentHint') return [member, type.hint === null ? undefined : BASE_TYPES[type.hint]];
      return [member, listFind(type.powers, (p, i) => BASE_TYPES[i] === member && p !== 0)];
    });
    return objectFromList(listFilter(members, (member) => member[1] !== undefined));
  }

  // ── sum values ──
  // "Create a sum value": a list of `{ value, units }` — `units` each canonical unit's power — or null where the value
  // comes to none.
  const sameUnits = (a, b) => {
    const names = objectKeys(a);
    return names.length === objectKeys(b).length && listEvery(names, (name) => a[name] === b[name]);
  };
  const scaled = (term, by) => ({ value: term.value * by, units: term.units });
  function productOfUnits(a, b) {
    const units = { __proto__: null };
    listEach([a, b], (map) => listEach(objectKeys(map), (name) => {
      const power = (units[name] ?? 0) + map[name];
      if (power === 0) delete units[name];
      else units[name] = power;
    }));
    return units;
  }
  function typeOfUnits(units) {
    let type = typeOfBase(null);
    listEach(objectKeys(units), (name) => {
      const base = typeOfBase(unitNamed(name).base);
      type = productOfTypes(type, { powers: listMap(base.powers, (power) => power * units[name]), hint: null });
    });
    return type;
  }
  function sumValueOf(slots) {
    if (slots.operands === undefined) {
      const unit = unitNamed(slots.unit);
      const units = { __proto__: null };
      if (unit.base !== null) units[unit.canonical] = 1;
      return [{ value: slots.value * unit.ratio, units }];
    }
    const sums = listMap(slots.operands, (operand) => sumValueOf(numericOf(operand)));
    if (listSome(sums, (sum) => sum === null)) return null;
    switch (slots.operator) {
      case 'sum': return addedSums(sums);
      case 'negate': return listMap(sums[0], (term) => scaled(term, -1));
      case 'product': return multipliedSums(sums);
      case 'invert': return invertedSum(sums[0]);
      default: return comparedSums(slots.operator, sums);
    }
  }
  function addedSums(sums) {
    const terms = newList();
    listEach(sums, (sum) => listEach(sum, (term) => {
      const same = listFind(terms, (t) => sameUnits(t.units, term.units));
      if (same === undefined) terms[terms.length] = scaled(term, 1);
      else same.value += term.value;
    }));
    return typeOfMath('sum', listMap(terms, (term) => typeOfUnits(term.units))) === null ? null : terms;
  }
  function multipliedSums(sums) {
    let terms = [{ value: 1, units: { __proto__: null } }];
    listEach(sums, (sum) => {
      const products = newList();
      listEach(terms, (a) => listEach(sum, (b) => {
        products[products.length] = { value: a.value * b.value, units: productOfUnits(a.units, b.units) };
      }));
      terms = products;
    });
    return terms;
  }
  function invertedSum(sum) {
    if (sum.length > 1) return null;
    const units = { __proto__: null };
    listEach(objectKeys(sum[0].units), (name) => { units[name] = -sum[0].units[name]; });
    return [{ value: 1 / sum[0].value, units }];
  }
  // (…min(), max() and clamp(): each value one term, all of the same units)
  function comparedSums(operator, sums) {
    if (listSome(sums, (sum) => sum.length > 1 || !sameUnits(sum[0].units, sums[0][0].units))) return null;
    const least = operator === 'max' ? mathMax : mathMin;
    let value = sums[0][0].value;
    if (operator === 'clamp') value = mathMax(value, mathMin(sums[1][0].value, sums[2][0].value));
    else listEach(sums, (sum) => { value = least(value, sum[0].value); });
    return [{ value, units: sums[0][0].units }];
  }
  // A term as a CSSUnitValue has it, `[value, unit]`: null where it is of no one unit.
  function unitOfTerm(term) {
    const names = objectKeys(term.units);
    if (names.length === 0) return [term.value, 'number'];
    return names.length === 1 && term.units[names[0]] === 1 ? [term.value, names[0]] : null;
  }
  // `value` of the unit `from` in `to`: null where they are not compatible.
  function convertedTo(value, from, to) {
    const a = unitNamed(from), b = unitNamed(to);
    return a.canonical === b.canonical ? converted(value, a, b) : null;
  }

  // `to(unit)`: a value's number in `unit`, null where it is not of one compatible with it.
  function inUnit(slots, unit) {
    const sum = sumValueOf(slots);
    const term = sum !== null && sum.length === 1 ? unitOfTerm(sum[0]) : null;
    return term === null ? null : convertedTo(term[0], term[1], unit);
  }
  // A numeric value as a timeline takes it (Web Animations 2 §2.4), in milliseconds or, on a progress-based one, in percent: a
  // TypeError for one that is no such value.
  function timeIn(unit, time) {
    const value = inUnit(numericOf(time), unit);
    if (value === null) throw new TypeError(`The time is no value in ${unit}, as its timeline has times`);
    return value;
  }

  // ── serialization ──
  // A unit value: its number as `write` writes one, and its unit — wrapped in `calc()` below `least`, where a function takes
  // none (`perspective()`).
  function unitText(slots, write, least, nested = false) {
    const unit = slots.unit === 'number' ? '' : slots.unit === 'percent' ? '%' : slots.unit;
    const { value } = slots;
    // (…what no number token writes, as `calc()` has it: in one already where `nested`)
    if (value !== value || value === Infinity || value === -Infinity) {
      const name = value !== value ? 'NaN' : value > 0 ? 'infinity' : '-infinity';
      const text = unit === '' ? name : `${name} * 1${unit}`;
      return nested ? text : `calc(${text})`;
    }
    const text = write(value) + unit;
    return least !== undefined && value < least ? `calc(${text})` : text;
  }
  // "Serialize a CSSMathValue": `nested` in another calculation, `bare` with no parentheses of its own.
  function numericText(slots, write, nested = false, bare = false) {
    if (slots.operands === undefined) return unitText(slots, write, undefined, nested);
    const { operator } = slots;
    const part = (operand, inner) => numericText(numericOf(operand), write, true, inner);
    if (operator === 'min' || operator === 'max' || operator === 'clamp') {
      return `${operator}(${listJoin(listMap(slots.operands, (operand) => part(operand, true)), ', ')})`;
    }
    let text;
    if (operator === 'negate') text = `-${part(slots.operands[0], false)}`;
    else if (operator === 'invert') text = `1 / ${part(slots.operands[0], false)}`;
    else {
      const inverse = operator === 'sum' ? 'negate' : 'invert';
      const joins = operator === 'sum' ? [' + ', ' - '] : [' * ', ' / '];
      text = part(slots.operands[0], false);
      listEach(listSlice(slots.operands, 1), (operand) => {
        const inner = numericOf(operand);
        text += inner.operator === inverse ? joins[1] + part(inner.operands[0], false) : joins[0] + part(operand, false);
      });
    }
    return bare ? text : `${nested ? '' : 'calc'}(${text})`;
  }

  return {
    ANGLE, LENGTH, convertedTo, inUnit, matches, numericOf, numericText, sumValueOf, timeIn,
    typeOf, typeOfMath, typeRecord, unitNamed, unitOfTerm, unitText
  };
}
