// The Geometry Interfaces (Geometry Interfaces 1), generated from their IDL: DOMPoint, DOMRect, DOMQuad, DOMMatrix,
// their read-only forms, and DOMRectList. A matrix's algebra — what each method post-multiplies it by, a CSS transform
// list parsed into one, a point transformed — is native's (dom_matrix.rs); the bindings convert the arguments and read
// the dictionaries. What is left here is each object's state, its internal slots': a point's four coordinates, a rect's
// four numbers, a quad's four points, a matrix's sixteen entries (column-major, m11, m12, …, m44) and whether it is 2D.

import {
  defineDOMRectList,
  defineDOMMatrix,
  defineDOMMatrixReadOnly,
  defineDOMPoint,
  defineDOMPointReadOnly,
  defineDOMQuad,
  defineDOMRect,
  defineDOMRectReadOnly
} from './generated/bindings.js';
import { makeSlots, slotsOf, objectCreate } from './webidl.js';
import {
  dom, listConcat, listEach, listFlatMap, listFrom, listMap, listReduce, listSlice,
  realmHooks
} from './engine.js';
import {
  mathFround, numberIsFinite, objectEntries, objectKeys, reflectApply, typedArrayOf, typedArraySubarray
} from './intrinsics.js';

// ── DOMPoint ──
const pointOf = (o) => slotsOf(o, 'DOMPointReadOnly');
// Its coordinates — one that `reflects` part of an attribute (an SVGPointList's item: svg-values.js), as that has it now —
// and one of them set, the attribute with it: `refresh()` it, `modifying()` before it is, which a read-only one refuses,
// and `modified()` after. One of the SVG DOM's — an item, or a point an `<svg>` made (`userPoint`) — takes no number that
// is not finite, as Chrome's and Firefox's SVGPoint does, where DOMPoint, its other name, takes any.
const coordinatesOf = (o) => {
  const s = pointOf(o);
  if (s.reflects !== undefined) s.reflects.refresh();
  return s.p;
};
const settable = (s, v) => {
  if ((s.finite === true || s.reflects !== undefined) && !numberIsFinite(v)) throw new TypeError('The provided float value is non-finite.');
};
const setCoordinate = (i) => (point, v) => {
  const s = pointOf(point);
  settable(s, v);
  if (s.reflects !== undefined) s.reflects.modifying();
  s.p[i] = v;
  if (s.reflects !== undefined) s.reflects.modified();
};
// (…a DOMPointInit's coordinates, its defaults the binding's)
const pointInit = (d) => [d.x, d.y, d.z, d.w];
// A point of `cls` (a DOMPoint's brand too where it is one) at `p`, made by the platform.
function makePoint(cls, p) {
  const o = objectCreate(cls.prototype);
  makeSlots(o, 'DOMPointReadOnly').p = p;
  if (cls === DOMPoint) makeSlots(o, 'DOMPoint');
  return o;
}

export const DOMPointReadOnly = defineDOMPointReadOnly({
  construct(slots, x, y, z, w) {
    slots.p = [x, y, z, w];
  },
  fromPoint: (self, other) => makePoint(DOMPointReadOnly, pointInit(other)),
  get_x: (point) => coordinatesOf(point)[0],
  get_y: (point) => coordinatesOf(point)[1],
  get_z: (point) => coordinatesOf(point)[2],
  get_w: (point) => coordinatesOf(point)[3],
  // The point transformed by the matrix a DOMMatrixInit makes — always a new DOMPoint.
  matrixTransform: (point, matrix) => transformed(fixUp(matrix).m, coordinatesOf(point))
});
export const DOMPoint = defineDOMPoint(DOMPointReadOnly, {
  construct(slots, x, y, z, w) {
    slots.p = [x, y, z, w];
  },
  fromPoint: (self, other) => makePoint(DOMPoint, pointInit(other)),
  get_x: (point) => coordinatesOf(point)[0],
  set_x: setCoordinate(0),
  get_y: (point) => coordinatesOf(point)[1],
  set_y: setCoordinate(1),
  get_z: (point) => coordinatesOf(point)[2],
  set_z: setCoordinate(2),
  get_w: (point) => coordinatesOf(point)[3],
  set_w: setCoordinate(3)
});
// …a point of the user space's (SVGPoint, its other name), its slots.
export const pointAt = (x, y) => pointOf(makePoint(DOMPoint, [x, y, 0, 1]));
export const userPoint = (x, y) => {
  const s = pointAt(x, y);
  s.finite = true;
  return s.owner;
};
function transformed(m, p) {
  return makePoint(DOMPoint, listFrom(reflectApply(dom.matrixPoint, dom, listConcat([typedArrayOf(Float64Array, m)], p))));
}

// ── DOMRect ──
const rectOf = (o) => slotsOf(o, 'DOMRectReadOnly');
// Its four numbers, and one of them set, as a point's coordinates are: of one that `reflects` an attribute (a `viewBox`:
// svg-values.js), and of one an `<svg>` made (`userRect`), a finite `float`, as SVGRect, its other name, has them.
const numbersOf = (o) => {
  const s = rectOf(o);
  if (s.reflects !== undefined) s.reflects.refresh();
  return s.r;
};
const setNumber = (i) => (rect, v) => {
  const s = rectOf(rect);
  settable(s, v);
  if (s.reflects !== undefined) s.reflects.modifying();
  s.r[i] = s.finite === true ? mathFround(v) : v;
  if (s.reflects !== undefined) s.reflects.modified();
};
const rectInit = (d) => [d.x, d.y, d.width, d.height];
function makeRect(cls, r) {
  const o = objectCreate(cls.prototype);
  makeSlots(o, 'DOMRectReadOnly').r = r;
  if (cls === DOMRect) makeSlots(o, 'DOMRect');
  return o;
}
// The minimum / maximum of two coordinates, NaN where either is (Geometry Interfaces 1 §3: "the minimum of", Infra).
const min = (a, b) => (a !== a || b !== b ? NaN : a < b ? a : b);
const max = (a, b) => (a !== a || b !== b ? NaN : a > b ? a : b);

// A DOMRectReadOnly of a converted DOMRectInit — `fromRect`'s, and the platform's own, which a page's `fromRect` is none of.
export const readOnlyRectFrom = (init) => makeRect(DOMRectReadOnly, rectInit(init));
export const DOMRectReadOnly = defineDOMRectReadOnly({
  construct(slots, x, y, width, height) {
    slots.r = [x, y, width, height];
  },
  fromRect: (self, other) => readOnlyRectFrom(other),
  get_x: (rect) => numbersOf(rect)[0],
  get_y: (rect) => numbersOf(rect)[1],
  get_width: (rect) => numbersOf(rect)[2],
  get_height: (rect) => numbersOf(rect)[3],
  get_top: (rect) => { const r = numbersOf(rect); return min(r[1], r[1] + r[3]); },
  get_right: (rect) => { const r = numbersOf(rect); return max(r[0], r[0] + r[2]); },
  get_bottom: (rect) => { const r = numbersOf(rect); return max(r[1], r[1] + r[3]); },
  get_left: (rect) => { const r = numbersOf(rect); return min(r[0], r[0] + r[2]); }
});
export const DOMRect = defineDOMRect(DOMRectReadOnly, {
  construct(slots, x, y, width, height) {
    slots.r = [x, y, width, height];
  },
  fromRect: (self, other) => makeRect(DOMRect, rectInit(other)),
  get_x: (rect) => numbersOf(rect)[0],
  set_x: setNumber(0),
  get_y: (rect) => numbersOf(rect)[1],
  set_y: setNumber(1),
  get_width: (rect) => numbersOf(rect)[2],
  set_width: setNumber(2),
  get_height: (rect) => numbersOf(rect)[3],
  set_height: setNumber(3)
});
// …one of the user space's (SVGRect, its other name), its slots.
export const rectAt = (r) => {
  const s = rectOf(makeRect(DOMRect, r));
  s.finite = true;
  return s;
};
export const userRect = (x, y, width, height) => rectAt([x, y, width, height]).owner;

// A list of rects (getClientRects): `length`, `item()` and its indices, which read the list it was made with.
const RectList = defineDOMRectList({
  init(list, rects) { list.rects = rects; },
  item: (list, index) => (index < list.rects.length ? list.rects[index] : null),
  get_length: (list) => list.rects.length
});
export const rectList = (rects) => RectList.create(rects);

// ── DOMQuad ──
const quadOf = (o) => slotsOf(o, 'DOMQuad');
function makeQuad(points) {
  const o = objectCreate(DOMQuad.prototype);
  makeSlots(o, 'DOMQuad').points = listMap(points, (p) => makePoint(DOMPoint, p));
  return o;
}
export const DOMQuad = defineDOMQuad({
  construct(slots, p1, p2, p3, p4) {
    slots.points = [makePoint(DOMPoint, pointInit(p1)), makePoint(DOMPoint, pointInit(p2)), makePoint(DOMPoint, pointInit(p3)), makePoint(DOMPoint, pointInit(p4))];
  },
  fromRect(self, other) {
    const parts = rectInit(other), x = parts[0], y = parts[1], w = parts[2], h = parts[3];
    return makeQuad([[x, y, 0, 1], [x + w, y, 0, 1], [x + w, y + h, 0, 1], [x, y + h, 0, 1]]);
  },
  // (…a point it has none of a DOMPointInit of the defaults: Geometry Interfaces "create a DOMQuad from the DOMQuadInit
  // dictionary"; Chrome and Firefox)
  fromQuad: (self, other) => makeQuad(listMap([other.p1, other.p2, other.p3, other.p4], (p) => (p === undefined ? [0, 0, 0, 1] : pointInit(p)))),
  get_p1: (quad) => quadOf(quad).points[0],
  get_p2: (quad) => quadOf(quad).points[1],
  get_p3: (quad) => quadOf(quad).points[2],
  get_p4: (quad) => quadOf(quad).points[3],
  // The smallest rect around the four points, NaN on an axis where one of them is.
  getBounds(quad) {
    const ps = listMap(quadOf(quad).points, (p) => pointOf(p).p);
    const xs = listMap(ps, (p) => p[0]), ys = listMap(ps, (p) => p[1]);
    const left = listReduce(xs, min), top = listReduce(ys, min);
    return makeRect(DOMRect, [left, top, listReduce(xs, max) - left, listReduce(ys, max) - top]);
  }
});

// ── DOMMatrix ──
const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
const NAMES = ['m11', 'm12', 'm13', 'm14', 'm21', 'm22', 'm23', 'm24', 'm31', 'm32', 'm33', 'm34', 'm41', 'm42', 'm43', 'm44'];
const ALIASES = { a: 0, b: 1, c: 4, d: 5, e: 12, f: 13 };

// A matrix's slots, as what it `reflects` has it now (an SVGTransform's `matrix`: svg-values.js, `coordinatesOf`) — and
// changed by `steps`, what it reflects with it. (…one of its entries to a number it may take: `settable`)
const matrixOf = (o) => {
  const s = slotsOf(o, 'DOMMatrixReadOnly');
  if (s !== undefined && s.reflects !== undefined) s.reflects.refresh();
  return s;
};
function modify(matrix, steps) {
  const s = slotsOf(matrix, 'DOMMatrixReadOnly');
  if (s.reflects !== undefined) s.reflects.modifying();
  steps(s);
  if (s.reflects !== undefined) s.reflects.modified();
  return matrix;
}
function makeMatrix(cls, m, is2D) {
  const o = objectCreate(cls.prototype);
  const slots = makeSlots(o, 'DOMMatrixReadOnly');
  slots.m = typedArrayOf(Float64Array, m);
  slots.is2D = is2D;
  if (cls === DOMMatrix) makeSlots(o, 'DOMMatrix');
  return o;
}
// A native answer, `[…m, is2D]`, as a new DOMMatrix.
const answered = (r) => makeMatrix(DOMMatrix, typedArraySubarray(r, 0, 16), r[16] === 1);

// A native answer as `{m, is2D}`.
const matrixState = (r) => ({ m: listFrom(typedArraySubarray(r, 0, 16)), is2D: r[16] === 1 });
// "Create a DOMMatrix from a 2D sequence / a 3D sequence" (6 or 16 numbers; dom_matrix.rs `from_sequence`).
const fromSequence = (a) => matrixState(dom.matrixFromSequence(typedArrayOf(Float64Array, a)));
// "Parse a string into an abstract matrix" (`__dom.matrixParse`): only where the global is a Window.
function fromString(text) {
  if (realmHooks.isWorker) throw new TypeError('DOMMatrix: a string is parsed only in a Window');
  return matrixState(dom.matrixParse(text));
}
// The constructor's init (the binding's union): none the identity, a string parsed, a sequence of 6 or 16.
function fromInit(init) {
  if (init === undefined) return { m: IDENTITY, is2D: true };
  return typeof init === 'string' ? fromString(init) : fromSequence(init);
}
// "Validate and fix up" a DOMMatrixInit (§6.1) — its members the binding's, read in WebIDL's order — into `{m, is2D}`,
// the engine's (dom_matrix.rs `fix_up`): an alias and its entry that disagree, or a 2D one with a 3D entry set, are a
// TypeError.
const fixUp = (d) => matrixState(dom.matrixFixUp(listConcat(listMap(NAMES, (k) => d[k]), listMap(objectKeys(ALIASES), (k) => d[k]), d.is2D)));
// A method of a matrix and the mutating one that ends with `matrix` taking the state of the matrix the other made: each
// of its arguments, the engine's answer (dom_matrix.rs `method`).
const method = (name) => (matrix, ...args) => {
  const s = matrixOf(matrix);
  return answered(dom.matrixMethod(s.m, s.is2D, name, args));
};
const methodSelf = (name) => (matrix, ...args) => modify(matrix, (s) => {
  const made = matrixState(dom.matrixMethod(s.m, s.is2D, name, args));
  s.m = entriesOf(made.m);
  s.is2D = made.is2D;
});
function multiplied(matrix, other) {
  const o = fixUp(other), s = matrixOf(matrix);
  return makeMatrix(DOMMatrix, dom.matrixMultiply(s.m, typedArrayOf(Float64Array, o.m)), s.is2D && o.is2D);
}

// (…its entries a typed array of its own: no `%TypedArray%.from`, nor the iterator, a page may have replaced)
const Entries = Float64Array;
function entriesOf(m) {
  const entries = new Entries(16);
  for (let i = 0; i < 16; i++) entries[i] = m[i];
  return entries;
}
// Its entries and their aliases, as the read-only form reads them; the mutable one writes them too — setting one that
// is 0 (or 1) in every 2D matrix to anything else makes it 3D (`matrixKeeps2D`).
function entries(writable) {
  const impl = {};
  listEach(NAMES, (k, i) => {
    impl[`get_${k}`] = (matrix) => matrixOf(matrix).m[i];
    if (!writable) return;
    impl[`set_${k}`] = (matrix, v) => {
      modify(matrix, (s) => {
        settable(s, v);
        s.m[i] = v;
        if (s.is2D && !dom.matrixKeeps2D(i, v)) s.is2D = false;
      });
    };
  });
  for (let j = 0, list = objectEntries(ALIASES); j < list.length; j++) {
    const k = list[j][0], i = list[j][1];
    impl[`get_${k}`] = (matrix) => matrixOf(matrix).m[i];
    if (writable) impl[`set_${k}`] = (matrix, v) => { modify(matrix, (s) => { settable(s, v); s.m[i] = v; }); };
  }
  return impl;
}
// (…`fromFloat32Array` / `fromFloat64Array`: a 6- or 16-element array's — the binding's buffer conversion)
const fromArray = (cls, array) => { const c = fromSequence(array); return makeMatrix(cls, c.m, c.is2D); };
const fromMatrix = (cls, other) => { const c = fixUp(other); return makeMatrix(cls, c.m, c.is2D); };
// The 2D components [a, b, c, d, e, f] of a DOMMatrix2DInit (the bindings' dictionary), validated and fixed up as
// `fromMatrix` takes one — a canvas's transform — and a 2D DOMMatrix of six components: through no member a page may
// have replaced on DOMMatrix.
export const matrix2DComponents = (init) => components2D(fixUp(init));
// …and the six of a matrix made here, read and written by its slots.
export const components2D = ({ m }) => [m[0], m[1], m[4], m[5], m[12], m[13]];
export function setComponents2D(s, c) {
  s.m = typedArrayOf(Float64Array, [c[0], c[1], 0, 0, c[2], c[3], 0, 0, 0, 0, 1, 0, c[4], c[5], 0, 1]);
  s.is2D = true;
}
export const matrixFrom2D = (a, b, c, d, e, f) => makeMatrix(DOMMatrix, [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1], true);
// …one of the SVG DOM's (SVGMatrix, DOMMatrix's other name), as `userPoint` is.
export const userMatrix = (m) => {
  const matrix = matrixFrom2D(m[0], m[1], m[2], m[3], m[4], m[5]);
  slotsOf(matrix, 'DOMMatrixReadOnly').finite = true;
  return matrix;
};
export const DOMMatrixReadOnly = defineDOMMatrixReadOnly({
  construct(slots, init) {
    const made = fromInit(init);
    slots.m = entriesOf(made.m);
    slots.is2D = made.is2D;
  },
  ...entries(false),
  fromMatrix: (self, other) => fromMatrix(DOMMatrixReadOnly, other),
  fromFloat32Array: (self, array) => fromArray(DOMMatrixReadOnly, array),
  fromFloat64Array: (self, array) => fromArray(DOMMatrixReadOnly, array),
  get_isIdentity: (matrix) => dom.matrixIsIdentity(matrixOf(matrix).m),
  translate: method('translate'),
  scale: method('scale'),
  scaleNonUniform: method('scaleNonUniform'),
  scale3d: method('scale3d'),
  rotate: method('rotate'),
  rotateFromVector: method('rotateFromVector'),
  rotateAxisAngle: method('rotateAxisAngle'),
  skewX: method('skewX'),
  skewY: method('skewY'),
  flipX: method('flipX'),
  flipY: method('flipY'),
  inverse: method('inverse'),
  multiply: multiplied,
  transformPoint: (matrix, point) => transformed(matrixOf(matrix).m, pointInit(point)),
  toFloat32Array: (matrix) => new Float32Array(matrixOf(matrix).m),
  toFloat64Array: (matrix) => new Float64Array(matrixOf(matrix).m),
  // (…a Window's)
  stringify(matrix) {
    const { m, is2D } = matrixOf(matrix);
    return dom.matrixText(m, is2D);
  }
});
export const DOMMatrix = defineDOMMatrix(DOMMatrixReadOnly, {
  construct(slots, init) {
    const made = fromInit(init);
    slots.m = entriesOf(made.m);
    slots.is2D = made.is2D;
  },
  ...entries(true),
  fromMatrix: (self, other) => fromMatrix(DOMMatrix, other),
  fromFloat32Array: (self, array) => fromArray(DOMMatrix, array),
  fromFloat64Array: (self, array) => fromArray(DOMMatrix, array),
  multiplySelf(matrix, other) {
    const o = fixUp(other);
    return modify(matrix, (s) => {
      s.m = dom.matrixMultiply(s.m, typedArrayOf(Float64Array, o.m));
      s.is2D = s.is2D && o.is2D;
    });
  },
  preMultiplySelf(matrix, other) {
    const o = fixUp(other);
    return modify(matrix, (s) => {
      s.m = dom.matrixMultiply(typedArrayOf(Float64Array, o.m), s.m);
      s.is2D = s.is2D && o.is2D;
    });
  },
  translateSelf: methodSelf('translate'),
  scaleSelf: methodSelf('scale'),
  scale3dSelf: methodSelf('scale3d'),
  rotateSelf: methodSelf('rotate'),
  rotateFromVectorSelf: methodSelf('rotateFromVector'),
  rotateAxisAngleSelf: methodSelf('rotateAxisAngle'),
  skewXSelf: methodSelf('skewX'),
  skewYSelf: methodSelf('skewY'),
  invertSelf: methodSelf('inverse'),
  setMatrixValue(matrix, transformList) {
    const c = fromString(transformList);
    return modify(matrix, (s) => {
      s.m = typedArrayOf(Float64Array, c.m);
      s.is2D = c.is2D;
    });
  }
});

// ── structured clone (each is serializable but the list) ──
// A geometry object's serialization — any realm's, by its slots, read off them rather than its getters (which a page
// can shadow): its interface and its numbers; undefined for anything else, a DOMRectList among them (no [Serializable]
// interface's, refused as every such platform object is: structured-clone.js `describe`).
function serializeGeometry(v) {
  const point = pointOf(v), rect = rectOf(v), quad = quadOf(v), matrix = matrixOf(v);
  if (point) return { kind: slotsOf(v, 'DOMPoint') ? 'DOMPoint' : 'DOMPointReadOnly', n: coordinatesOf(v) };
  if (rect) return { kind: slotsOf(v, 'DOMRect') ? 'DOMRect' : 'DOMRectReadOnly', n: numbersOf(v) };
  if (quad) return { kind: 'DOMQuad', n: listFlatMap(quad.points, (p) => pointOf(p).p) };
  if (matrix) return { kind: slotsOf(v, 'DOMMatrix') ? 'DOMMatrix' : 'DOMMatrixReadOnly', n: matrix.m, is2D: matrix.is2D };
  return undefined;
}
// …and the object again, in this realm (each array of numbers its own).
const GEOMETRY = { DOMPoint, DOMPointReadOnly, DOMRect, DOMRectReadOnly, DOMMatrix, DOMMatrixReadOnly };
function deserializeGeometry({ kind, n, is2D }) {
  if (kind === 'DOMQuad') return makeQuad(listMap([0, 4, 8, 12], (i) => listFrom(listSlice(n, i, i + 4))));
  if (kind === 'DOMPoint' || kind === 'DOMPointReadOnly') return makePoint(GEOMETRY[kind], listFrom(n));
  if (kind === 'DOMRect' || kind === 'DOMRectReadOnly') return makeRect(GEOMETRY[kind], listFrom(n));
  // (…a 2D one serialized as its six entries, so the others come back the 2D matrix's own +0 and 1)
  const c = is2D ? fromSequence([n[0], n[1], n[4], n[5], n[12], n[13]]) : { m: listFrom(n), is2D: false };
  return makeMatrix(GEOMETRY[kind], c.m, c.is2D);
}
// …and its serialization — a structured clone's (structured-clone.js `cloneDescribe`) — and the object from one.
export function geometryRecord(v) {
  const serialized = serializeGeometry(v);
  return serialized && { __csimType: 'Geometry', ...serialized, n: listFrom(serialized.n) };
}
export const geometryFromRecord = deserializeGeometry;
