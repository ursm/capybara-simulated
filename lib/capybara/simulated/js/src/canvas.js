// The 2D canvas: an RGBA bitmap (a Uint8ClampedArray its context's state holds in the engine: canvas_state.rs
// `bitmap`) and the CanvasRenderingContext2D, OffscreenCanvas, ImageData, ImageBitmap, CanvasGradient, CanvasPattern and
// Path2D surfaces over it. What a drawing operation does to the bitmap — its shape's coverage, its paint, the
// compositing operator, the clip, the shadow, the colour space — is native's (canvas.rs, canvas_image.rs), as are
// the drawing state (canvas_state.rs), the paths it builds (canvas_path.rs) and the image file a bitmap is written as
// (image_encode.rs); this side converts the arguments and hands each operation over. An image's bytes decode natively
// too (image_decode.rs), and a line of text is shaped and drawn to a coverage mask natively (text.rs).

import { Blob, blobByteArray, isBlob }                                 from './blob.js';
import { matrix2DComponents, matrixFrom2D } from './geometry.js';
import { askWantedFaces }                                              from './font-metrics.js';
import { isHtml } from './constants.js';
import {
  IntrinsicPromise,
  PLATFORM,
  brandKey,
  bytesToBase64,
  callbackRetired,
  interfaceCheck,
  isObject,
  slotsOf
} from './webidl.js';
import {
  defineCanvasGradient,
  defineCanvasPattern,
  defineImageBitmap,
  defineImageBitmapRenderingContext,
  defineTextMetrics,
  defineCanvasRenderingContext2D,
  defineImageData,
  defineOffscreenCanvas,
  defineOffscreenCanvasRenderingContext2D,
  definePath2D,
  toCanvasRenderingContext2DSettings,
  toImageBitmapRenderingContextSettings, toWebGLContextAttributes
} from './generated/bindings.js';
import { EventTarget, installEventHandlerAttrs } from './events.js';
import { UNSIGNED, reflectNumber, setReflectedNumber } from './reflect.js';
import { isImageRequestElement } from './image-request.js';
import { DOMException, dataCloneError } from './dom-exception.js';
import { tagOf } from './node-identity.js';
import { rareDataOf, realmMember } from './native-query-shadow.js';
import { dom, listEach, listIndexOf, listMap, listSlice, realmHooks } from './engine.js';
import { arrayIsArray, bytesOfView, mathAbs, stringEndsWith, stringSlice, weakRefDeref } from './intrinsics.js';
import { newEntangledPorts, postPlatformMessage, receiveOn } from './message-port.js';

// (…why the engine makes none, canvas.rs `IMAGE_DATA_NO_AREA` …: an array's checks past what any size's can be refused for)
import { IMAGE_DATA_TAINTED, IMAGE_DATA_TOO_LARGE } from './generated/engine/canvas.js';
import { CLONE_DETACHED as BITMAP_DETACHED } from './generated/engine/image_bitmaps.js';
import {
  GOOD as VERDICT_GOOD, BAD as VERDICT_BAD, DETACHED as USABILITY_DETACHED, NO_AREA as USABILITY_NO_AREA,
  NO_AREA_OFFSCREEN as USABILITY_NO_AREA_OFFSCREEN, BROKEN as USABILITY_BROKEN, CROP_NO_AREA, UNDECODABLE
} from './generated/engine/canvas_image.js';
import { STROKE_STYLE, FILL_STYLE } from './generated/engine/canvas_state.js';
import { ENCODE_TAINTED, ENCODE_NO_PIXELS } from './generated/engine/image_encode.js';

// (…past them, a createPattern repetition that is no keyword's)
import { BAD_REPETITION } from './generated/engine/canvas_image.js';

// …what `canvasStack` does to the state: save(), restore(), the state reset to its defaults.
import { SAVE as STATE_SAVE, RESTORE as STATE_RESTORE, RESET as STATE_RESET } from './generated/engine/canvas_state.js';

// …what `canvasTransform` does to the CTM, or reads of it.
import {
  TRANSLATE as CTM_TRANSLATE, SCALE as CTM_SCALE, ROTATE as CTM_ROTATE, TRANSFORM as CTM_TRANSFORM, SET as CTM_SET,
  IDENTITY as CTM_IDENTITY, GET as CTM_GET
} from './generated/engine/canvas_state.js';

// …the fill and stroke style, by the slot `canvasDrawText` paints with one.
import { FILL as PAINT_FILL, STROKE as PAINT_STROKE } from './generated/engine/canvas_state.js';

// …why the engine refuses a stop (canvas_paint.rs `canvasAddColorStop`).
import { OFFSET_OUT_OF_RANGE as STOP_OFFSET_OUT_OF_RANGE, NO_COLOR as STOP_NO_COLOR } from './generated/engine/canvas_paint.js';
// The codes the engine names an image source's kind with, what a drawing op makes of a path (its fill by the nonzero or
// the even-odd rule, its stroke), what `canvasRect` does with a rectangle, a gradient's kind and an OffscreenCanvas's
// transfer refusals.
import { BITMAP as SOURCE_BITMAP, CANVAS as SOURCE_CANVAS, OFFSCREEN as SOURCE_OFFSCREEN, IMAGE as SOURCE_IMAGE, VIDEO as SOURCE_VIDEO } from './generated/engine/canvas_image.js';
import { FILL_NONZERO as SHAPE_FILL, FILL_EVEN_ODD as SHAPE_FILL_EVEN_ODD, STROKE as SHAPE_STROKE } from './generated/engine/canvas_path.js';
import { FILL_RECT as RECT_FILL, CLEAR_RECT as RECT_CLEAR, STROKE_RECT as RECT_STROKE } from './generated/engine/canvas.js';
import { LINEAR as LINEAR_GRADIENT, RADIAL as RADIAL_GRADIENT, CONIC as CONIC_GRADIENT } from './generated/engine/canvas_paint.js';
import { TRANSFER_DETACHED, TRANSFER_HAS_CONTEXT } from './generated/engine/offscreen_canvas.js';

// ImageData (HTML §4.12.5.1.15), generated from its IDL: its width, height, colour space, pixel format and pixel array
// in its slots. Its two constructors are told apart by their first argument (an ImageDataArray, or a width):
//   new ImageData(sw, sh [, settings])               — transparent black pixels, made for it
//   new ImageData(data, sw [, sh [, settings]])      — the array given, its pixels
// A pixel array of the "rgba-unorm8" format is a Uint8ClampedArray, of "rgba-float16" a Float16Array.
const imageDataOf = (o) => slotsOf(o, 'ImageData');
const Bytes = Uint8ClampedArray;
const IMAGE_DATA_WORDS = {
  1: ['The source width or height is zero.', 'IndexSizeError'],
  4: ['The input data length is not a nonzero multiple of the bytes per pixel.', 'InvalidStateError'],
  5: ["The input data length is not a multiple of the width's pixels.", 'IndexSizeError'],
  6: ["The input data length is not the width's and the height's pixels.", 'IndexSizeError'],
  7: ["The input data is not of its pixel format's array type.", 'InvalidStateError'],
  8: ['The source width or height is too large.', 'IndexSizeError']
};
function imageDataRefusal(prefix, refusal) {
  if (refusal === IMAGE_DATA_TOO_LARGE) return new RangeError(prefix + 'Out of memory at ImageData creation.');
  if (refusal === IMAGE_DATA_TAINTED) return new DOMException('The canvas has been tainted by cross-origin data.', 'SecurityError');
  const words = IMAGE_DATA_WORDS[refusal];
  return new DOMException(prefix + words[0], words[1]);
}
const CONSTRUCT_IMAGE_DATA = "Failed to construct 'ImageData': ";
const isFloat16 = (settings) => settings.pixelFormat === 'rgba-float16';
function fillImageData(slots, data, width, height, colorSpace, pixelFormat) {
  slots.width = width;
  slots.height = height;
  slots.data = data;
  slots.colorSpace = colorSpace;
  slots.pixelFormat = pixelFormat;
}
export const ImageData = defineImageData({
  construct_sw_sh_settings(slots, width, height, settings) {
    const data = dom.imageDataAllocate(width, height, isFloat16(settings));
    if (typeof data === 'number') throw imageDataRefusal(CONSTRUCT_IMAGE_DATA, data);
    fillImageData(slots, data, width, height, settings.colorSpace ?? 'srgb', settings.pixelFormat);
  },
  construct_data_sw_sh_settings(slots, data, width, sh, settings) {
    const height = dom.imageDataCheck(data, width, sh, isFloat16(settings));
    if (height < 0) throw imageDataRefusal(CONSTRUCT_IMAGE_DATA, -height);
    fillImageData(slots, data, width, height, settings.colorSpace ?? 'srgb', settings.pixelFormat);
  },
  // (…of a pixel array the engine made)
  init: fillImageData
});

// ImageBitmap (HTML §8.10.1), generated from its IDL: a decoded pixel buffer only the platform makes —
// `createImageBitmap`, `OffscreenCanvas.transferToImageBitmap`, a structured clone or a transfer — its state the
// engine's (image_bitmaps.rs: its RGBA pixels, row-major, a wide-profile source's Display P3 rendering beside them, its
// size, its colour space, whether a cross-origin source tainted it, whether it is closed — [[Detached]]: an unusable
// image source), on the handle its slots keep, which lives as long as it does.
const bitmap = defineImageBitmap({
  init(s, pixels, width, height, { colorSpace = 'srgb', pixelsP3 = null, tainted = false } = {}) {
    const displayP3 = colorSpace === 'display-p3';
    s.state = new dom.ImageBitmapStateBase(pixels, width, height, pixelsP3, displayP3, tainted);
  },
  get_width: (s) => dom.imageBitmapSize(s.state, 0),
  get_height: (s) => dom.imageBitmapSize(s.state, 1),
  close: (s) => dom.imageBitmapClose(s.state)
});
const BITMAP = brandKey('ImageBitmap');
const bitmapSlotsOf = (o) => slotsOf(o, BITMAP);
// …its state, as the engine holds it: `{pixels, width, height, pixelsP3, colorSpace, tainted, closed}`, its pixels views
// on the engine's — undefined for anything but an ImageBitmap.
function bitmapOf(o) {
  const s = bitmapSlotsOf(o);
  if (s === undefined) return undefined;
  const b = dom.imageBitmapState(s.state);
  return { pixels: b[0], width: b[1], height: b[2], pixelsP3: b[3], colorSpace: b[4] ? 'display-p3' : 'srgb', tainted: b[5], closed: b[6] };
}
// …the DataCloneError of one that cannot be serialized or transferred (image_bitmaps.rs `clone_refusal`) — and its
// structured clone (it is [Serializable]): copies of its pixels, the rest as it is. A transfer is the same clone, the
// source closed once the whole message is serialized (`closeImageBitmap`), as a message that fails to leaves it open.
export function checkImageBitmapClone(v, done) {
  const refused = dom.imageBitmapCloneRefusal(bitmapSlotsOf(v).state);
  if (refused === 0) return;
  const what = refused === BITMAP_DETACHED ? 'detached' : 'not origin-clean';
  throw dataCloneError(`An ImageBitmap that is ${what} could not be ${done}.`);
}
export function cloneImageBitmap(v) {
  const s = bitmapOf(v);
  return bitmap.create(s.pixels && new Bytes(s.pixels), s.width, s.height,
    { colorSpace: s.colorSpace, pixelsP3: s.pixelsP3 && new Bytes(s.pixelsP3), tainted: s.tainted });
}
export const closeImageBitmap = (v) => dom.imageBitmapClose(bitmapSlotsOf(v).state);

// A <canvas> / OffscreenCanvas source — by what it is, never by asking the page's `getContext`, which would make one
// (with default settings) as it answered.
const isCanvasElement = interfaceCheck('HTMLCanvasElement');

// HTML "check the usability of the image argument", and whether drawing the image taints a canvas, are the engine's
// (canvas_image.rs `judge`), of the source as the bindings classify it: an ImageBitmap's state, a `<canvas>` (whose
// context the engine knows), an OffscreenCanvas's state (its context's with it), an image element, a `<video>` — no
// VideoFrame is made here, and a page's own class of that name is none; anything else (a <p>, a plain object) a
// TypeError.
// (…none of them, the bindings' alone: `SOURCE_NONE`)
const SOURCE_NONE = -1;
// (…an image element: an `<img>`, an SVG `<image>`, an `<input type=image>` — a node, of those)
const isImageElement = (src) => tagOf(src) !== undefined && isImageRequestElement(src);
function sourceKind(src) {
  if (!isObject(src)) return SOURCE_NONE;
  if (bitmapSlotsOf(src)) return SOURCE_BITMAP;
  if (offscreenOf(src)) return SOURCE_OFFSCREEN;
  if (isCanvasElement(src)) return SOURCE_CANVAS;
  if (isImageElement(src)) return SOURCE_IMAGE;
  return isHtml(src, 'video') ? SOURCE_VIDEO : SOURCE_NONE;
}
const sourceHandle = (src, kind) => (kind === SOURCE_BITMAP ? bitmapSlotsOf(src).state : kind === SOURCE_OFFSCREEN ? offscreenOf(src).state : src);
const sourceContext = (src, kind) => (kind === SOURCE_OFFSCREEN ? offscreenOf(src)._ctx?._state ?? null : null);
// …a failing one an InvalidStateError (`USABILITY_*`, the engine's verdicts), as Chrome words them — `broken` its caller's,
// drawImage's of the element.
const USABILITY_WORDS = {
  [USABILITY_DETACHED]: 'The image source is detached.',
  [USABILITY_NO_AREA]: 'The image argument is a canvas element with a width or height of 0.',
  [USABILITY_NO_AREA_OFFSCREEN]: 'The image argument is an OffscreenCanvas element with a width or height of 0.'
};
function usabilityError(failure, reason, broken) {
  return new DOMException(failure + (reason === USABILITY_BROKEN ? broken : USABILITY_WORDS[reason]), 'InvalidStateError');
}

// The drawing-state attributes, by the code the engine names each with (canvas_state.rs): CanvasRenderingContext2D's in
// the order its IDL lists them — and those the context's own steps set or read.
const CONTEXT_ATTRIBUTES = [
  'globalAlpha', 'globalCompositeOperation', 'imageSmoothingEnabled', 'imageSmoothingQuality', 'strokeStyle', 'fillStyle',
  'shadowOffsetX', 'shadowOffsetY', 'shadowBlur', 'shadowColor', 'filter', 'lineWidth', 'lineCap', 'lineJoin', 'miterLimit',
  'lineDashOffset', 'lang', 'font', 'textAlign', 'textBaseline', 'direction', 'letterSpacing', 'fontKerning',
  'fontStretch', 'fontVariantCaps', 'textRendering', 'wordSpacing'
];
// `createImageBitmap(image[, sx, sy, sw, sh][, options])` — async factory, its arguments the bindings' to convert (the
// crop rectangle `crop` — `[sx, sy, sw, sh]`, each a `long` — or null, and an ImageBitmapOptions), its steps the engine's
// (canvas_image.rs), which hand back a bitmap's parts or why they refuse. Rejection contract (per the HTML spec, in this
// order): a given sw/sh of 0 → RangeError; a resizeWidth/resizeHeight of 0 → InvalidStateError; a recognized-but-unusable
// source (empty / broken image, zero-area or oversized canvas, closed ImageBitmap, undecodable Blob, detached ImageData)
// → InvalidStateError; anything that isn't an image source at all → TypeError.
// HTML settles the promise of a bitmap it made by a global task on the bitmap task source, "Queue a global task, using the
// bitmap task source, to resolve promise with imageBitmap", as it rejects one for a Blob that does not decode; the rest of
// its refusals return a rejected promise.
const RESIZE_QUALITIES = ['pixelated', 'low', 'medium', 'high'];
export function createImageBitmap(source, crop, options) {
  return new IntrinsicPromise((resolve, reject) => {
    const steps = new Float64Array(10);
    steps[0] = +(crop !== null);
    if (crop !== null) for (let i = 0; i < 4; i++) steps[i + 1] = crop[i];
    steps[5] = options.resizeWidth ?? NaN;
    steps[6] = options.resizeHeight ?? NaN;
    steps[7] = +(options.imageOrientation === 'flipY');
    steps[8] = +(options.colorSpaceConversion === 'none');
    steps[9] = listIndexOf(RESIZE_QUALITIES, options.resizeQuality);
    const imageData = imageDataOf(source), kind = sourceKind(source);
    let made;
    if (isBlob(source)) {
      made = dom.imageBitmapOfBlob(steps, blobByteArray(source));
    } else if (imageData) {
      made = dom.imageBitmapOfImageData(steps, imageData.data, imageData.pixelFormat === 'rgba-float16', imageData.colorSpace, imageData.width, imageData.height);
    } else if (kind !== SOURCE_NONE) {
      made = dom.imageBitmapOfSource(steps, kind, sourceHandle(source, kind), sourceContext(source, kind));
    } else {
      return reject(new TypeError('createImageBitmap: unsupported image source'));
    }
    if (made === UNDECODABLE) return realmHooks.setTimeout(() => reject(imageBitmapRefusal(VERDICT_BAD)), 0);
    if (typeof made === 'number') return reject(imageBitmapRefusal(made));
    const created = bitmap.create(made[0], made[1], made[2], { colorSpace: made[4] ? 'display-p3' : 'srgb', pixelsP3: made[3], tainted: made[5] });
    realmHooks.setTimeout(() => resolve(created), 0);
  });
}
function imageBitmapRefusal(refusal) {
  if (refusal === CROP_NO_AREA) return new RangeError('createImageBitmap: the crop rect width and height must be non-zero');
  if (refusal === VERDICT_BAD) return new DOMException('the image argument is not usable', 'InvalidStateError');
  return usabilityError('', refusal, 'The image element contains no image data.');
}

// CanvasGradient and CanvasPattern (HTML §4.12.5.1.8), generated from their IDL: opaque objects only a context makes,
// each holding its paint — the engine's (canvas_paint.rs): a gradient's kind, geometry and colour stops, a pattern's
// tile, the axes it repeats on, its colour space and its transform — and a pattern whether it is origin-clean.
const gradient = defineCanvasGradient({
  init(s, paint) { s.paint = paint; },
  // addColorStop(): an offset outside [0, 1] an IndexSizeError (a non-finite one the binding's TypeError), a colour
  // that does not parse a SyntaxError — the engine's to tell, and to keep the stops sorted.
  addColorStop(s, offset, color) {
    const refused = dom.canvasAddColorStop(s.paint, offset, color);
    if (refused === STOP_OFFSET_OUT_OF_RANGE) {
      throw new DOMException(`Failed to execute 'addColorStop' on 'CanvasGradient': The provided value (${offset}) is outside the range (0.0, 1.0).`, 'IndexSizeError');
    }
    if (refused === STOP_NO_COLOR) {
      throw new DOMException(`Failed to execute 'addColorStop' on 'CanvasGradient': The value provided ('${color}') could not be parsed as a color.`, 'SyntaxError');
    }
  }
});
// TextMetrics (HTML §4.12.5.1.10), generated from its IDL: the metrics a measureText found, as the engine answers them
// (canvas_text.rs `canvasMeasureText`: in the order of `METRICS`).
const METRICS = [
  'width',
  'actualBoundingBoxLeft',
  'actualBoundingBoxRight',
  'actualBoundingBoxAscent',
  'actualBoundingBoxDescent',
  'fontBoundingBoxAscent',
  'fontBoundingBoxDescent',
  'emHeightAscent',
  'emHeightDescent',
  'hangingBaseline',
  'alphabeticBaseline',
  'ideographicBaseline'
];
const textMetrics = defineTextMetrics({
  init(s, metrics) { s.metrics = metrics; },
  ...Object.fromEntries(listMap(METRICS, (name, i) => ['get_' + name, (s) => s.metrics[i]]))
});
const GRADIENT = brandKey('CanvasGradient');
const gradientOf = (o) => slotsOf(o, GRADIENT);

// The valid createPattern repetition keywords, in the order the engine names them.
const PATTERN_REPS = ['repeat', 'repeat-x', 'repeat-y', 'no-repeat'];

const pattern = defineCanvasPattern({
  init(s, paint) { s.paint = paint; },
  // setTransform(): the pattern sampled in a space transformed by the matrix of the 2D dictionary (a DOMMatrix's members
  // or an a–f / m11–m42 one; an inconsistent one a TypeError) — one with a non-finite member leaving it as it was.
  setTransform(s, transform) {
    const m = matrix2DComponents(transform);
    dom.canvasPatternTransform(s.paint, m[0], m[1], m[2], m[3], m[4], m[5]);
  }
});
const PATTERN = brandKey('CanvasPattern');
const patternOf = (o) => slotsOf(o, PATTERN);
// A gradient made, of `kind` and its geometry (`a` to `f`, as many as the kind has): its paint, and its interface
// object, which the paint traces back.
function newGradient(kind, a, b, c, d, e, f) {
  const paint = new dom.CanvasPaintBase();
  const made = gradient.create(paint);
  return dom.canvasGradientInit(paint, made, kind, a, b, c, d, e, f) ? made : null;
}
// The paint of a fill or stroke style that is a gradient or a pattern, or undefined.
const paintOf = (v) => (gradientOf(v) ?? patternOf(v))?.paint;

// A path under construction — the context's current default path, and a Path2D's (the CanvasPath IDL mixin's steps):
// the arguments converted as WebIDL converts them, then handed to native (canvas_path.rs `Builder`), which keeps the
// path in `_buf` — its subpaths and current point, curves and arcs flattened on the way in — and writes it in place,
// handing back a bigger array where it outgrows this one. `state`, when given (the context's default path: its drawing
// state, canvas_state.rs), holds the CTM each point is baked through as it is added: a later transform does not move a
// point already in the path. A Path2D has none and keeps user-space points, which the consuming context's CTM maps when
// it paints.
const PATH_OP = {moveTo: 0, lineTo: 1, closePath: 2, rect: 3, bezierCurveTo: 5, quadraticCurveTo: 6,
                 arc: 7, ellipse: 8, arcTo: 9, reset: 10};

class PathBuilder {
  constructor(state) {
    this._state = state || null;
    this._buf = null;
    this.reset();
  }
  get _baked() { return this._state !== null; }
  get _empty() { return dom.canvasPathEmpty(this._buf); }
  _took(r) {
    if (arrayIsArray(r)) throw r[0] === 'RangeError' ? new RangeError(r[1]) : new DOMException(r[1], r[0]);
    if (r) this._buf = r;
  }
  _op(op, a, b, c, d, e, f, g, h) {
    this._took(dom.canvasPath(this._buf, op, this._state, a, b, c, d, e, f, g, h));
  }
  reset() { this._op(PATH_OP.reset); }

  // (…every number one already, the binding's conversion, and an anticlockwise flag made one)
  moveTo(x, y) { this._op(PATH_OP.moveTo, x, y); }
  lineTo(x, y) { this._op(PATH_OP.lineTo, x, y); }
  closePath() { this._op(PATH_OP.closePath); }
  rect(x, y, w, h) { this._op(PATH_OP.rect, x, y, w, h); }
  bezierCurveTo(c1x, c1y, c2x, c2y, x, y) { this._op(PATH_OP.bezierCurveTo, c1x, c1y, c2x, c2y, x, y); }
  quadraticCurveTo(cx, cy, x, y) { this._op(PATH_OP.quadraticCurveTo, cx, cy, x, y); }
  arc(x, y, r, a0, a1, ccw) { this._op(PATH_OP.arc, x, y, r, a0, a1, +ccw); }
  ellipse(x, y, rx, ry, rot, a0, a1, ccw) { this._op(PATH_OP.ellipse, x, y, rx, ry, rot, a0, a1, +ccw); }
  arcTo(x1, y1, x2, y2, r) { this._op(PATH_OP.arcTo, x1, y1, x2, y2, r); }
  // `radii` as the binding converted it — `(unrestricted double or DOMPointInit or sequence<(unrestricted double or
  // DOMPointInit)>)`: a number, a DOMPointInit dictionary, or a list of them.
  roundRect(x, y, w, h, radii = 0) {
    // (…the four the engine can take, own elements no setter on `Array.prototype` sees, and how many the list held)
    const list = { radii: [0, 0, 0, 0, 0, 0, 0, 0], count: 0 };
    if (arrayIsArray(radii)) listEach(radii, (v) => pushRadius(list, v));
    else pushRadius(list, radii);
    const r = list.radii;
    this._took(dom.canvasPathRoundRect(this._buf, this._state, x, y, w, h, list.count, r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]));
  }
}
// A radius, `(unrestricted double or DOMPointInit)` converted, as its x and y: a number both axes', a DOMPointInit its
// `x` and `y`.
function pushRadius(list, v) {
  const point = typeof v !== 'number', rx = point ? v.x : v, ry = point ? v.y : v;
  const at = list.count++ * 2;
  if (at < 8) {
    list.radii[at] = rx;
    list.radii[at + 1] = ry;
  }
}

// Path2D (HTML §4.12.5.1.6), generated from its IDL: a standalone path usable with fill(path) / stroke(path) /
// clip(path) / isPointInPath(path, …), its PathBuilder in its slots — built from the CanvasPath methods, copied from
// another Path2D (any realm's), or read from SVG path data.
const pathOf = (o) => slotsOf(o, 'Path2D')?.path;
export const Path2D = definePath2D({
  construct(slots, path) {
    const builder = new PathBuilder();
    const other = pathOf(path);
    if (other) builder._buf = listSlice(other._buf);
    else if (path !== undefined) builder._took(dom.canvasPathSvg(builder._buf, path));
    slots.path = builder;
  },
  // addPath(): another path's subpaths appended through the matrix of the 2D dictionary given (the identity where none
  // is) — nothing for a path of none, before that matrix is made (and an inconsistent one refused: the dictionary's
  // conversion is this side's), nor where it has a non-finite member (canvas_path.rs `canvasPathAdd`).
  addPath(self, path, transform) {
    const added = pathOf(path);
    if (added._empty) return;
    const builder = pathOf(self);
    builder._took(dom.canvasPathAdd(builder._buf, added._buf, matrix2DComponents(transform)));
  },
  closePath: (self) => pathOf(self).closePath(),
  moveTo: (self, x, y) => pathOf(self).moveTo(x, y),
  lineTo: (self, x, y) => pathOf(self).lineTo(x, y),
  quadraticCurveTo: (self, cpx, cpy, x, y) => pathOf(self).quadraticCurveTo(cpx, cpy, x, y),
  bezierCurveTo: (self, cp1x, cp1y, cp2x, cp2y, x, y) => pathOf(self).bezierCurveTo(cp1x, cp1y, cp2x, cp2y, x, y),
  arcTo: (self, x1, y1, x2, y2, radius) => pathOf(self).arcTo(x1, y1, x2, y2, radius),
  rect: (self, x, y, w, h) => pathOf(self).rect(x, y, w, h),
  roundRect: (self, x, y, w, h, radii) => pathOf(self).roundRect(x, y, w, h, radii),
  arc: (self, x, y, radius, startAngle, endAngle, counterclockwise) => pathOf(self).arc(x, y, radius, startAngle, endAngle, counterclockwise),
  ellipse: (self, x, y, radiusX, radiusY, rotation, startAngle, endAngle, counterclockwise) =>
    pathOf(self).ellipse(x, y, radiusX, radiusY, rotation, startAngle, endAngle, counterclockwise)
});

// The 2D rendering context's engine: image blit + readback (drawImage / getImageData / putImageData) plus rectangle +
// arbitrary-path rasterization (fill / stroke / clip) through the current transform, with solid-colour and gradient
// paints, shadows, and compositing. A Path2D can be filled / stroked / clipped directly. It is no interface of its own:
// a CanvasRenderingContext2D or an OffscreenCanvasRenderingContext2D (below) keeps one in its slots, the canvas keeps it
// as its context (`_ctx`), and its methods are the interface's steps, called by the binding with the arguments it
// converted (gen_bindings.mjs `engine`): an attribute's `get_x()` / `set_x(v)`, an operation's its name, an overload's
// the name of the arguments it takes.
class Context2D {
  get_canvas() { return this._canvas; }
  // (…the PredefinedColorSpace its bitmap holds values in)
  get _colorSpace() { return dom.canvasColorSpace(this._state); }

  // (…`settings` getContext's options, converted: `contextOf`)
  constructor(canvas, settings, Interface) {
    this._canvas = canvas;
    // (…those settings and its drawing state the engine's: canvas_state.rs)
    const size = canvasSize(canvas);
    this._state = new dom.CanvasStateBase(settings, size[0], size[1], canvas);
    this._newPath();
    this.wrapper = new Interface(PLATFORM, this);   // the interface's object, which the page holds
    this._interface = Interface.name;
  }

  // (…the current default path, empty, which bakes the CTM into each point: the rest of a context's reset the engine's,
  // `canvasStack`'s and `canvasResize`'s)
  _newPath() { this._pathObj = new PathBuilder(this._state); }
  // (…its canvas's width or height set)
  _resize(size) {
    dom.canvasResize(this._state, size[0], size[1]);
    this._newPath();
  }

  // A drawing-state attribute (its code: `CONTEXT_ATTRIBUTES`), read and written as the engine has it — each setter
  // ignoring a value out of its range, a fill or stroke style that is a gradient or a pattern that object, and what a
  // colour's `currentColor` and a `font`'s relative units resolve against read off the canvas element (canvas_state.rs
  // `canvasSet`).
  _get(attribute) { return dom.canvasGet(this._state, attribute); }
  _set(attribute, value) {
    const paint = attribute === FILL_STYLE || attribute === STROKE_STYLE ? paintOf(value) : undefined;
    dom.canvasSet(this._state, attribute, paint ?? value, this._canvas);
  }

  // (…their coordinates doubles, a non-finite one the binding's TypeError)
  createLinearGradient(x0, y0, x1, y1) {
    return newGradient(LINEAR_GRADIENT, x0, y0, x1, y1);
  }
  createRadialGradient(x0, y0, r0, x1, y1, r1) {
    const made = newGradient(RADIAL_GRADIENT, x0, y0, r0, x1, y1, r1);
    if (!made) throw new DOMException('negative radius', 'IndexSizeError');
    return made;
  }
  createConicGradient(startAngle, x, y) {
    return newGradient(CONIC_GRADIENT, startAngle, x, y);
  }

  // createPattern(image, repetition): a tiled-image fill/stroke style — HTML's steps in their order: the image's usability
  // checked first (an InvalidStateError for a failing one, `null` for a bad one — a still-loading, srcless or zero-size
  // image, a video with no frame — whatever the repetition), then an empty repetition (null too, by the binding's
  // [LegacyNullToEmptyString]) 'repeat', any other non-keyword (`undefined` → "undefined" included) a SyntaxError.
  createPattern(image, repetition) {
    // (…none that is no CanvasImageSource, a type error the binding's union refuses before)
    const kind = sourceKind(image);
    if (kind === SOURCE_NONE) throw new TypeError('createPattern: the image is not a usable image source');
    const paint = new dom.CanvasPaintBase();
    const made = pattern.create(paint);
    const repeats = listIndexOf(PATTERN_REPS, repetition === '' ? 'repeat' : repetition);
    const refused = dom.canvasCreatePattern(paint, made, this._state, kind, sourceHandle(image, kind), sourceContext(image, kind), repeats);
    if (refused === VERDICT_BAD) return null;
    if (refused === BAD_REPETITION) throw new DOMException('bad repetition', 'SyntaxError');
    if (refused !== VERDICT_GOOD) throw usabilityError(this._failure('createPattern'), refused, "Source image is in the 'broken' state.");
    return made;
  }

  // The drawing-state stack, the engine's: save() pushes a copy of the state — its transform, clip, styles and the rest —
  // and restore() pops it back (none: nothing). The current path is NOT part of it: it persists across them, per spec.
  save() { dom.canvasStack(this._state, STATE_SAVE); }
  restore() { dom.canvasStack(this._state, STATE_RESTORE); }
  // setLineDash(segments): ignored where a segment is negative or not finite, an odd list doubled — the engine's.
  setLineDash(segments) {
    const dash = new Float64Array(segments.length);
    for (let i = 0; i < dash.length; i++) dash[i] = segments[i];
    dom.canvasLineDash(this._state, dash);
  }
  getLineDash() { return dom.canvasLineDash(this._state); }

  // The current transformation matrix, the engine's to multiply: each transform method a no-op where an argument is not
  // finite (NaN / ±Infinity) — the matrix kept rather than poisoned. setTransform(transform) takes the matrix of a 2D
  // dictionary (the identity where none is given).
  translate(x, y) { dom.canvasTransform(this._state, CTM_TRANSLATE, x, y); }
  scale(x, y) { dom.canvasTransform(this._state, CTM_SCALE, x, y); }
  rotate(rad) { dom.canvasTransform(this._state, CTM_ROTATE, rad); }
  transform(a, b, c, d, e, f) { dom.canvasTransform(this._state, CTM_TRANSFORM, a, b, c, d, e, f); }
  setTransform(a, b, c, d, e, f) { dom.canvasTransform(this._state, CTM_SET, a, b, c, d, e, f); }
  setTransformMatrix(transform) {
    const m = matrix2DComponents(transform);
    dom.canvasTransform(this._state, CTM_SET, m[0], m[1], m[2], m[3], m[4], m[5]);
  }
  resetTransform() { dom.canvasTransform(this._state, CTM_IDENTITY); }
  // getTransform() — the current CTM as a fresh (2D) DOMMatrix.
  getTransform() {
    const m = this._ctm();
    return matrixFrom2D(m[0], m[1], m[2], m[3], m[4], m[5]);
  }
  _ctm() { return dom.canvasTransform(this._state, CTM_GET); }

  // ── Path building ───────────────────────────────────────────────────────
  // The current default path lives in a PathBuilder (as a Path2D's does); the
  // building methods delegate to it. beginPath() replaces it with a fresh one.
  beginPath() { this._pathObj.reset(); }
  moveTo(x, y) { this._pathObj.moveTo(x, y); }
  lineTo(x, y) { this._pathObj.lineTo(x, y); }
  closePath() { this._pathObj.closePath(); }
  rect(x, y, w, h) { this._pathObj.rect(x, y, w, h); }
  roundRect(x, y, w, h, radii) { this._pathObj.roundRect(x, y, w, h, radii); }
  bezierCurveTo(a, b, c, d, e, f) { this._pathObj.bezierCurveTo(a, b, c, d, e, f); }
  quadraticCurveTo(a, b, c, d) { this._pathObj.quadraticCurveTo(a, b, c, d); }
  arc(a, b, c, d, e, f) { this._pathObj.arc(a, b, c, d, e, f); }
  ellipse(a, b, c, d, e, f, g, h) { this._pathObj.ellipse(a, b, c, d, e, f, g, h); }
  arcTo(a, b, c, d, e) { this._pathObj.arcTo(a, b, c, d, e); }

  // ── Drawing: one operation, handed to the rasterizer ──
  // The draw-path operations take the path given — a Path2D's PathBuilder — or null for the current default path, and
  // are the engine's (canvas.rs `canvasDrawPath`, `canvasClip`, canvas_path.rs `canvasHit`).
  //
  // fill([path,] fillRule): rasterize the path, subpaths implicitly closed, under the winding rule.
  _drawPath(path, how) {
    path ??= this._pathObj;
    dom.canvasDrawPath(this._state, how, path._buf, path._baked);
  }
  fillPath(path, fillRule) { this._drawPath(path, fillRule === 'evenodd' ? SHAPE_FILL_EVEN_ODD : SHAPE_FILL); }

  // stroke([path]): the path thickened by the pen (lineWidth, lineCap / lineJoin, the dash pattern) and painted in one
  // nonzero pass — the union covers overlaps exactly once, so a translucent strokeStyle doesn't darken at corners.
  stroke(path) { this._drawPath(path, SHAPE_STROKE); }

  // clip([path,] fillRule): intersect the clip region with the path, so subsequent draws are masked. Part of the drawing
  // state (save/restore'd); clip() only ever shrinks the region.
  clip(path, fillRule) {
    path ??= this._pathObj;
    dom.canvasClip(this._state, fillRule === 'evenodd' ? SHAPE_FILL_EVEN_ODD : SHAPE_FILL, path._buf, path._baked);
  }

  // isPointInPath([path,] x, y, fillRule) — is the point, in canvas coordinate space (unaffected by the current
  // transform), inside the path under the winding rule, as fill() would paint it (`__dom.canvasHit`)? A point exactly
  // on the boundary is inside; under a non-invertible CTM nothing is.
  isPointInPath(path, x, y, fillRule) {
    path ??= this._pathObj;
    return dom.canvasHit(this._state, fillRule === 'evenodd' ? SHAPE_FILL_EVEN_ODD : SHAPE_FILL, path._buf, path._baked, x, y);
  }

  // isPointInStroke([path,] x, y) — is the point (in canvas coordinate space) on the stroke? Tested against the stroke
  // stroke() would paint, so caps, joins, a non-uniform pen and the dash pattern are all honoured exactly (a point just
  // past a butt-capped dash end is outside).
  isPointInStroke(path, x, y) {
    path ??= this._pathObj;
    return dom.canvasHit(this._state, SHAPE_STROKE, path._buf, path._baked, x, y);
  }

  // Reset the bitmap to transparent black and the context to its default state.
  reset() {
    dom.canvasStack(this._state, STATE_RESET);
    this._newPath();
  }
  getContextAttributes() { return dom.canvasContextAttributes(this._state); }
  isContextLost() { return false; }
  // drawFocusIfNeeded([path,] element): if `element` is focused and is fallback
  // content of this canvas, draw a focus ring along the path — so keyboard / AT users
  // can see which control the path represents. A real UA paints a platform-styled ring;
  // we stroke a 2px opaque outline of the path, which satisfies the observable contract
  // (the canvas changes only when the associated element is actually focused).
  drawFocusIfNeeded(path, element) {
    path ??= this._pathObj;
    dom.canvasFocusRing(this._state, this._canvas, element, path._buf, path._baked);
  }

  // ── Text ──
  // What a text op is drawn with (`__dom.canvasFontFace`): the face the font's family stack resolves to at its weight,
  // style and stretch — as a page's text does (font_resolve.rs `handle`: its `@font-face` where the
  // document declares one, else the system face fontconfig gives it) — its native handle (font.rs), which the engine
  // shapes and draws the line with, reading the canvas element's direction and its root's font size where the state
  // asks for them (canvas_text.rs `Setting::of`).
  _face() {
    return dom.canvasFontFace(this._state) ?? -1;
  }

  // measureText(text): the line's metrics, its advance widened by its spacing, its bounding box from the anchor
  // `textAlign` puts it at — the engine's (canvas_text.rs `canvasMeasureText`). (…the `unicode-range` faces its characters
  // asked for begun loading as it measures: Firefox `loading` right after, csim-bench rv `u2c` — font-metrics.js
  // `askWantedFaces`; so as a text is drawn)
  measureText(text) {
    const metrics = dom.canvasMeasureText(this._state, text, this._face(), this._canvas);
    askWantedFaces();
    return textMetrics.create(metrics);
  }

  // fillText / strokeText: the line drawn at (x, y) with the fill or the stroke style, condensed to `maxWidth` — the
  // engine's (canvas_text.rs `canvasDrawText`).
  fillText(text, x, y, maxWidth) { this._drawText(text, x, y, maxWidth, PAINT_FILL); }
  strokeText(text, x, y, maxWidth) { this._drawText(text, x, y, maxWidth, PAINT_STROKE); }
  _drawText(text, x, y, maxWidth, slot) {
    dom.canvasDrawText(this._state, text, x, y, maxWidth, slot, this._face(), this._canvas);
    askWantedFaces();
  }

  // fillRect, clearRect, strokeRect: the engine's, its early returns with them (canvas.rs `canvasRect`).
  fillRect(x, y, w, h) { dom.canvasRect(this._state, RECT_FILL, x, y, w, h); }
  clearRect(x, y, w, h) { dom.canvasRect(this._state, RECT_CLEAR, x, y, w, h); }
  strokeRect(x, y, w, h) { dom.canvasRect(this._state, RECT_STROKE, x, y, w, h); }

  // drawImage(): `source` a CanvasImageSource (the binding's union), drawn from its rectangle (sx, sy, sw, sh) to
  // (dx, dy, dw, dh) — the sizes it does not give undefined — HTML's steps in their order the engine's (canvas_image.rs
  // `canvasDrawImage`), which answers the reason a failing source is an InvalidStateError.
  drawImage(source, sx, sy, sw, sh, dx, dy, dw, dh) {
    const kind = sourceKind(source);
    const failing = dom.canvasDrawImage(this._state, kind, sourceHandle(source, kind), sourceContext(source, kind), sx, sy, sw, sh, dx, dy, dw, dh);
    if (failing) throw usabilityError(this._failure('drawImage'), failing, "The HTMLImageElement provided is in the 'broken' state.");
  }

  // getImageData(): the rectangle's pixels, read and refused by the engine (canvas.rs `canvasGetImageData`), in the colour
  // space the settings ask for, this context's where they name none.
  getImageData(x, y, w, h, settings) {
    const colorSpace = settings.colorSpace ?? this._colorSpace;
    const data = dom.canvasGetImageData(this._state, x, y, w, h, isFloat16(settings), colorSpace);
    if (typeof data === 'number') throw imageDataRefusal(this._failure('getImageData'), data);
    return new ImageData(PLATFORM, data, mathAbs(w), mathAbs(h), colorSpace, settings.pixelFormat);
  }

  // putImageData(): an ImageData's (`image` its slots) dirty rectangle — the whole of it where none is given — put at
  // (dx, dy), the engine's (canvas.rs `canvasPutImageData`); one whose array's buffer is detached an InvalidStateError.
  putImageData(image, dx, dy, drX, drY, drW, drH) {
    const detached = dom.canvasPutImageData(this._state, image.data, image.pixelFormat === 'rgba-float16', image.colorSpace,
                                                         image.width, image.height, dx, dy, drX, drY, drW, drH);
    if (detached) throw new DOMException(this._failure('putImageData') + 'The source data has been detached.', 'InvalidStateError');
  }

  // createImageData(): a new ImageData of transparent black — the absolute magnitude of the size given, and its
  // settings, in this context's colour space where they name none — and createImageDataLike(), of the size and settings
  // of an ImageData (`image` its slots).
  createImageData(sw, sh, settings) {
    return this._blankImageData(mathAbs(sw), mathAbs(sh), settings);
  }
  createImageDataLike(image) {
    return this._blankImageData(image.width, image.height, image);
  }
  _blankImageData(w, h, settings) {
    const data = dom.imageDataAllocate(w, h, isFloat16(settings));
    if (typeof data === 'number') throw imageDataRefusal(this._failure('createImageData'), data);
    return new ImageData(PLATFORM, data, w, h, settings.colorSpace ?? this._colorSpace, settings.pixelFormat);
  }
  // The overloads, each by the arguments it takes (the path one taking a Path2D, the other the current default path).
  setTransform_transform(transform) { this.setTransformMatrix(transform); }
  setTransform_a_b_c_d_e_f(a, b, c, d, e, f) { this.setTransform(a, b, c, d, e, f); }
  fill_fillRule(fillRule) { this.fillPath(null, fillRule); }
  fill_path_fillRule(path, fillRule) { this.fillPath(pathOf(path), fillRule); }
  stroke_none() { this.stroke(null); }
  stroke_path(path) { this.stroke(pathOf(path)); }
  clip_fillRule(fillRule) { this.clip(null, fillRule); }
  clip_path_fillRule(path, fillRule) { this.clip(pathOf(path), fillRule); }
  isPointInPath_x_y_fillRule(x, y, fillRule) { return this.isPointInPath(null, x, y, fillRule); }
  isPointInPath_path_x_y_fillRule(path, x, y, fillRule) { return this.isPointInPath(pathOf(path), x, y, fillRule); }
  isPointInStroke_x_y(x, y) { return this.isPointInStroke(null, x, y); }
  isPointInStroke_path_x_y(path, x, y) { return this.isPointInStroke(pathOf(path), x, y); }
  drawFocusIfNeeded_element(element) { this.drawFocusIfNeeded(null, element); }
  drawFocusIfNeeded_path_element(path, element) { this.drawFocusIfNeeded(pathOf(path), element); }
  drawImage_image_dx_dy(image, dx, dy) { this.drawImage(image, 0, 0, undefined, undefined, dx, dy); }
  drawImage_image_dx_dy_dw_dh(image, dx, dy, dw, dh) { this.drawImage(image, 0, 0, undefined, undefined, dx, dy, dw, dh); }
  drawImage_image_sx_sy_sw_sh_dx_dy_dw_dh(image, sx, sy, sw, sh, dx, dy, dw, dh) { this.drawImage(image, sx, sy, sw, sh, dx, dy, dw, dh); }
  createImageData_imageData(imageData) { return this.createImageDataLike(imageDataOf(imageData)); }
  createImageData_sw_sh_settings(sw, sh, settings) { return this.createImageData(sw, sh, settings); }
  putImageData_imageData_dx_dy(imageData, dx, dy) {
    const image = imageDataOf(imageData);
    this.putImageData(image, dx, dy, 0, 0, image.width, image.height);
  }
  putImageData_imageData_dx_dy_dirtyX_dirtyY_dirtyWidth_dirtyHeight(imageData, dx, dy, x, y, w, h) {
    this.putImageData(imageDataOf(imageData), dx, dy, x, y, w, h);
  }

  // An exception's message prefix for an operation of this context's interface (Chrome's).
  _failure(op) { return `Failed to execute '${op}' on '${this._interface}': `; }
}

// …and a drawing-state attribute's steps, each its code's (`CONTEXT_ATTRIBUTES`).
listEach(CONTEXT_ATTRIBUTES, (name, attribute) => {
  Context2D.prototype[`get_${name}`] = function () { return this._get(attribute); };
  Context2D.prototype[`set_${name}`] = function (v) { this._set(attribute, v); };
});

// CanvasRenderingContext2D (HTML §4.12.5.1) and OffscreenCanvasRenderingContext2D (§4.12.5.3), generated from their
// IDL: made by the platform alone (a canvas's getContext), the engine in their slots and every member that engine's —
// the binding resolving the overloads and converting the arguments. (The offscreen one has the same members but the
// focus ring's, drawFocusIfNeeded, and its `canvas` is an OffscreenCanvas.)
const contextSteps = { init(slots, engine) { slots.engine = engine; } };
export const CanvasRenderingContext2D = defineCanvasRenderingContext2D(contextSteps);
export const OffscreenCanvasRenderingContext2D = defineOffscreenCanvasRenderingContext2D(contextSteps);

// The engine of an ImageBitmapRenderingContext (HTML §4.12.5.2.2), kept as a 2D context's is: its output bitmap in the
// engine's state (canvas_state.rs), `_size` the one a transfer gave it — null in the "blank" bitmap mode, whose
// transparent black is as large as its canvas.
class BitmapRenderer {
  get_canvas() { return this._canvas; }
  get _colorSpace() { return dom.canvasColorSpace(this._state); }
  constructor(canvas, settings, Interface) {
    const size = canvasSize(canvas);
    this._canvas = canvas;
    this._size = null;
    this._state = new dom.CanvasStateBase({ alpha: true }, size[0], size[1], canvas, !settings.alpha);
    this.wrapper = new Interface(PLATFORM, this);
    this._interface = Interface.name;
  }
  // (…the canvas's width or height set: "If the context's bitmap mode is set to blank, run the steps to set an
  // ImageBitmapRenderingContext's output bitmap")
  _resize(size) { if (this._size === null) dom.canvasTransferBitmap(this._state, this._canvas, null, size[0], size[1]); }
  transferFromImageBitmap(image) {
    const state = image && bitmapSlotsOf(image).state, blank = canvasSize(this._canvas);
    const size = state && bitmapStateSize(state);
    if (!dom.canvasTransferBitmap(this._state, this._canvas, state, blank[0], blank[1])) {
      throw new DOMException("Failed to execute 'transferFromImageBitmap' on 'ImageBitmapRenderingContext': The input ImageBitmap has been detached", 'InvalidStateError');
    }
    this._size = size;
  }
}
const bitmapStateSize = (state) => [dom.imageBitmapSize(state, 0), dom.imageBitmapSize(state, 1)];
export const ImageBitmapRenderingContext = defineImageBitmapRenderingContext(contextSteps);

// What a <canvas> that gave the control of its bitmap to an OffscreenCanvas (`transferControlToOffscreen()`) has in place of
// a context (HTML's "placeholder" context mode): the bitmap that canvas last pushed to it — kept as a `bitmaprenderer`
// context's, whose size is the element's natural one — transparent black of the element's own size to begin with.
class Placeholder {
  constructor(canvas) {
    const size = canvasSize(canvas);
    this._canvas = canvas;
    this._state = new dom.CanvasStateBase({ alpha: true }, size[0], size[1], canvas, false);
    this.show(bitmap.create(null, size[0], size[1]));
  }
  // (…its `width` and `height` "leave" it as it is)
  _resize() {}
  // `image`, an ImageBitmap, shown from now on. The element's `width` and `height` attributes become its size where they
  // give another (Chrome and Firefox; the text has the natural size alone follow it).
  show(image) {
    const canvas = this._canvas, state = bitmapSlotsOf(image).state, size = this._size = bitmapStateSize(state);
    dom.canvasTransferBitmap(this._state, canvas, state, 0, 0);
    const was = canvasSize(canvas);
    if (was[0] === size[0] && was[1] === size[1]) return;
    setReflectedNumber(canvas, 'width', UNSIGNED, 300, size[0]);
    setReflectedNumber(canvas, 'height', UNSIGNED, 150, size[1]);
  }
}
const placeholderOf = (canvas) => {
  const ctx = surfaceOf(canvas)._ctx;
  return ctx instanceof Placeholder ? ctx : null;
};
// …and the link an OffscreenCanvas has to it, held weakly: `show(image)`, and `end()`, the end of a channel to it that
// crosses to another isolate, whose messages are the ImageBitmaps pushed.
function linkTo(canvas) {
  const held = new WeakRef(canvas);
  const show = (image) => {
    const shown = weakRefDeref(held);
    if (shown !== undefined) placeholderOf(shown).show(image);
  };
  return {
    show,
    end() {
      const ports = newEntangledPorts();
      receiveOn(ports[0], (image, failed) => { if (!failed) show(image); });
      return realmHooks.portToEnd(ports[1]);
    }
  };
}
// …the link such an end makes, where it has crossed to.
function linkAt(end) {
  const port = realmHooks.endToPort(end);
  return { show: (image) => postPlatformMessage(port, image), end: () => realmHooks.portToEnd(port) };
}
// The rendering update's part: what this realm's OffscreenCanvases drew since the last pushed to the <canvas> elements that
// show them.
realmHooks.showCanvases = () => listEach(dom.canvasesOwed(), (canvas) => {
  const s = offscreenOf(canvas), ctx = s._ctx;
  s.placeholder.show(imageOf(ctx, dom.canvasCopyBitmap(ctx._state), bitmapSize(canvas)));
});

// A canvas's getContext(): its context, made the first time as `contextId` says — null for one asked of a canvas whose
// context is of another kind, and for a kind that is not modelled (WebGL, WebGPU). The options are converted first, whatever
// comes of it, and a getter of theirs may have made the canvas its context, or transferred its control: Chrome and Firefox.
function contextOf(canvas, contextId, options, Interface2D, prefix) {
  const Engine = contextId === '2d' ? Context2D : contextId === 'bitmaprenderer' ? BitmapRenderer : null;
  // (…"if options is not an object, then set options to null")
  const given = isObject(options) ? options : null;
  const settings = Engine === Context2D ? toCanvasRenderingContext2DSettings(given, prefix)
    : Engine === BitmapRenderer ? toImageBitmapRenderingContextSettings(given, prefix)
      : contextId === 'webgl' || contextId === 'webgl2' || contextId === 'experimental-webgl' ? toWebGLContextAttributes(given, prefix) : null;
  if (placeholderOf(canvas) !== null && listIndexOf(CONTEXT_IDS, contextId) >= 0) {
    throw new DOMException(prefix + 'Cannot get context from a canvas that has transferred its control to offscreen.', 'InvalidStateError');
  }
  if (Engine === null) return null;
  const surface = surfaceOf(canvas);
  if (!surface._ctx) {
    surface._ctx = new Engine(canvas, settings, Engine === Context2D ? Interface2D : ImageBitmapRenderingContext);
    if (surface.placeholder) dom.canvasShownElsewhere(surface._ctx._state, canvas, surface.rtl);
  }
  return surface._ctx instanceof Engine ? surface._ctx.wrapper : null;
}
const CONTEXT_IDS = ['2d', 'bitmaprenderer', 'webgl', 'webgl2', 'experimental-webgl', 'webgpu'];
// …and how large its bitmap is: as the canvas is, but for one a transfer gave it.
const bitmapSize = (canvas) => surfaceOf(canvas)._ctx?._size ?? canvasSize(canvas);

// OffscreenCanvas (HTML §4.12.5.3), generated from its IDL: an EventTarget whose size and whether a transfer detached it
// are the engine's (offscreen_canvas.rs, its slots' `state`), its context in its slots — under the name a <canvas>
// element keeps its own by, so one `surfaceOf` serves both — and its bitmap its context's, the engine's; with the link to
// the <canvas> that shows it (`linkTo`), null for none, and the directionality it inherits from that.
const offscreenOf = (o) => slotsOf(o, 'OffscreenCanvas');
// …its width and height, and whether it is detached, as its slots `s` say.
const offscreenSize = (s) => [dom.offscreenCanvasSize(s.state, 0), dom.offscreenCanvasSize(s.state, 1)];
// (…the colour space of an ImageBitmap of its context's, a gamma-encoded one: a linear one's twin)
const withoutLinear = (space) => (stringEndsWith(space, '-linear') ? stringSlice(space, 0, -7) : space);
// …an ImageBitmap of `pixels`, the context `ctx`'s, of the size it has.
const imageOf = (ctx, pixels, size) => bitmap.create(pixels, size[0], size[1],
  { colorSpace: withoutLinear(ctx._colorSpace), tainted: !dom.canvasOriginClean(ctx._state) });
const offscreenDetached = (s) => dom.offscreenCanvasDetached(s.state);
// A canvas's context: an OffscreenCanvas's slots', a <canvas> element's rare data's.
const surfaceOf = (canvas) => offscreenOf(canvas) ?? rareDataOf(canvas, true);
// …its width and height, an OffscreenCanvas's (the engine's) or a <canvas>'s attributes — never the members a page may
// replace —
function canvasSize(canvas) {
  const offscreen = offscreenOf(canvas);
  if (offscreen) return offscreenSize(offscreen);
  return [htmlCanvasElementMembers.get_width(canvas), htmlCanvasElementMembers.get_height(canvas)];
}
// A canvas's bitmap reset to transparent black (sized anew) and its 2D context's state (transform, clip, styles) — an
// OffscreenCanvas's width or height assigned, a <canvas>'s `width` / `height` attribute set (dom-nodes.js), even to the
// value it had: the `canvas.width = canvas.width` clear idiom.
export function resetBitmap(canvas) {
  const ctx = surfaceOf(canvas)._ctx;
  if (!ctx) return;
  ctx._resize(canvasSize(canvas));
}
function resize(canvas, axis, v) {
  dom.offscreenCanvasResize(offscreenOf(canvas).state, axis, v);
  resetBitmap(canvas);
}
export const OffscreenCanvas = defineOffscreenCanvas(EventTarget, {
  construct(slots, width, height) {
    slots.state = new dom.OffscreenCanvasStateBase(width, height);
    slots._ctx = null;
    slots.placeholder = null;
    slots.rtl = false;
  },
  get_width: (canvas) => dom.offscreenCanvasSize(offscreenOf(canvas).state, 0),
  set_width: (canvas, v) => resize(canvas, 0, v),
  get_height: (canvas) => dom.offscreenCanvasSize(offscreenOf(canvas).state, 1),
  set_height: (canvas, v) => resize(canvas, 1, v),
  getContext(canvas, contextId, options) {
    detachedCheck(offscreenOf(canvas), 'getContext');
    return contextOf(canvas, contextId, options, OffscreenCanvasRenderingContext2D, "Failed to execute 'getContext' on 'OffscreenCanvas': ");
  },
  // transferToImageBitmap(): its bitmap as an ImageBitmap (inheriting its origin-clean flag), and its own reset to
  // transparent black — an InvalidStateError for one with no context.
  transferToImageBitmap(canvas) {
    const s = offscreenOf(canvas);
    detachedCheck(s, 'transferToImageBitmap');
    if (!s._ctx) throw new DOMException("Failed to execute 'transferToImageBitmap' on 'OffscreenCanvas': Cannot transfer an ImageBitmap from an OffscreenCanvas with no context", 'InvalidStateError');
    const size = bitmapSize(canvas);
    return imageOf(s._ctx, dom.canvasTakeBitmap(s._ctx._state), size);
  },
  // convertToBlob(): a tainted bitmap and one with no pixels reject at once, in that order; the bitmap is serialised
  // at the call, and the promise settled in a task: with the Blob, or an EncodingError.
  convertToBlob(canvas, options) {
    const s = offscreenOf(canvas);
    detachedCheck(s, 'convertToBlob');
    const file = encodedFile(canvas, options.type, options.quality ?? NaN);
    if (file === ENCODE_NO_PIXELS) throw new DOMException('The canvas has no pixels.', 'IndexSizeError');
    const blob = fileBlob(file);
    return new IntrinsicPromise((resolve, reject) => realmHooks.setTimeout(() => {
      if (blob) resolve(blob);
      else reject(new DOMException('The bitmap could not be encoded.', 'EncodingError'));
    }, 0));
  },
  installEventHandlers: installEventHandlerAttrs
});
// (…one transferred away is detached: what it was asked to do is an InvalidStateError)
function detachedCheck(s, op) {
  if (offscreenDetached(s)) throw new DOMException(`Failed to execute '${op}' on 'OffscreenCanvas': The OffscreenCanvas is detached.`, 'InvalidStateError');
}
// …and its transfer (it is [Transferable]): refused for one detached already (a DataCloneError) or with a context (an
// InvalidStateError, its transfer steps'); then a new one of its size, a bitmap of transparent black — the source
// detached, its bitmap unset, once the whole message is serialized (`detachOffscreenCanvas`).
export function checkOffscreenCanvasTransfer(v) {
  const s = offscreenOf(v), refused = dom.offscreenCanvasTransferRefusal(s.state, s._ctx !== null);
  if (refused === TRANSFER_DETACHED) throw dataCloneError('An OffscreenCanvas could not be transferred because it was detached.');
  if (refused === TRANSFER_HAS_CONTEXT) throw new DOMException('An OffscreenCanvas could not be transferred because it had a rendering context.', 'InvalidStateError');
}
export function transferredOffscreenCanvas(v) {
  const s = offscreenOf(v), size = offscreenSize(s);
  return shownBy(new OffscreenCanvas(size[0], size[1]), s.placeholder, s.rtl);
}
// (…`offscreen` with the link to the <canvas> that shows it, and the directionality it inherits)
function shownBy(offscreen, placeholder, rtl) {
  const s = offscreenOf(offscreen);
  s.placeholder = placeholder;
  s.rtl = rtl;
  return offscreen;
}
// …the end of the channel to that <canvas> one crosses to another isolate with, null where none shows it.
export const placeholderEnd = (v) => offscreenOf(v).placeholder?.end() ?? null;
export function detachOffscreenCanvas(v) {
  dom.offscreenCanvasDetach(offscreenOf(v).state);
}

// The canvas's bitmap serialised as an image file (image_encode.rs `canvasEncode`): `[mime, bytes]` — an unsupported type is
// PNG — why not (a SecurityError for a tainted one, thrown here, and `ENCODE_NO_PIXELS`), or null for a size the format
// cannot hold. `type` is a string and `quality` a number already, NaN for none.
function encodedFile(canvas, type, quality) {
  const ctx = surfaceOf(canvas)._ctx, size = bitmapSize(canvas);
  const file = dom.canvasEncode(ctx ? ctx._state : null, size[0], size[1], type, quality);
  if (file === ENCODE_TAINTED) throw new DOMException('The canvas has been tainted by cross-origin data.', 'SecurityError');
  return file;
}
// toBlob / toDataURL's `quality` (`any`: only a Number is one, NaN for none).
const qualityOf = (quality) => typeof quality === 'number' ? quality : NaN;
// …a file as a Blob, or null for none.
const fileBlob = (file) => (isObject(file) ? new Blob([file[1]], {type: file[0]}) : null);

// HTMLCanvasElement's members (HTML §4.12.5), as dom-class-aliases.js installs them with the generated binding: its
// width and height (unsigned long, 300 × 150 by default — the attributes' change steps reset its bitmap), its context —
// the engine, its interface's object `wrapper` — and its bitmap serialised.
export const htmlCanvasElementMembers = {
  get_width: (canvas) => reflectNumber(canvas, 'width', UNSIGNED, 300, 0, 0),
  set_width: (canvas, value) => setSize(canvas, 'width', 300, value),
  get_height: (canvas) => reflectNumber(canvas, 'height', UNSIGNED, 150, 0, 0),
  set_height: (canvas, value) => setSize(canvas, 'height', 150, value),
  getContext: realmMember('canvasContext', (canvas, type, options) => contextOf(canvas, type, options, CanvasRenderingContext2D, "Failed to execute 'getContext' on 'HTMLCanvasElement': ")),
  // (…a tainted canvas throws; the bitmap is serialised NOW — the spec serialises a copy taken at the call, so a draw
  // after it is not in the file — and the callback invoked with the Blob, or null, in a task, an exception it throws
  // reported)
  toBlob(canvas, callback, type, quality) {
    const blob = fileBlob(encodedFile(canvas, type, qualityOf(quality)));
    realmHooks.setTimeout(() => { if (!callbackRetired(callback)) callback(blob); }, 0);
  },
  toDataURL(canvas, type, quality) {
    const file = encodedFile(canvas, type, qualityOf(quality));
    return isObject(file) ? 'data:' + file[0] + ';base64,' + bytesToBase64(file[1]) : 'data:,';
  },
  // transferControlToOffscreen(): an OffscreenCanvas of its size, whose bitmap it shows from now on.
  transferControlToOffscreen: realmMember('canvasControl', (canvas) => {
    const surface = surfaceOf(canvas);
    if (surface._ctx) {
      throw new DOMException("Failed to execute 'transferControlToOffscreen' on 'HTMLCanvasElement': " + (placeholderOf(canvas) !== null
        ? 'Cannot transfer control from a canvas for more than one time.'
        : 'Cannot transfer control from a canvas that has a rendering context.'), 'InvalidStateError');
    }
    const size = canvasSize(canvas);
    surface._ctx = new Placeholder(canvas);
    return shownBy(new OffscreenCanvas(size[0], size[1]), linkTo(canvas), dom.directionality(canvas));
  })
};
function setSize(canvas, name, initial, value) {
  if (placeholderOf(canvas) !== null) {
    throw new DOMException(`Failed to set the '${name}' property on 'HTMLCanvasElement': Cannot resize canvas after call to transferControlToOffscreen().`, 'InvalidStateError');
  }
  setReflectedNumber(canvas, name, UNSIGNED, initial, value);
}

// An ImageBitmap's, an ImageData's or a transferred OffscreenCanvas's serialization (structured-clone.js): its state, its
// pixels a byte view the serialization carries — undefined for anything else, and a DataCloneError for an
// OffscreenCanvas not being transferred (`transferSet` the transferables moving with it) — and the object again, in the receiving realm.
// Hooks, as the clone's module is in an import cycle with this one.
const byteView = (a) => bytesOfView(a);
const fromByteView = (v) => v && bytesOfView(v, Bytes);
realmHooks.canvasSerialization = {
  record(v, transferSet) {
    const b = bitmapOf(v);
    if (b) {
      checkImageBitmapClone(v, 'cloned');
      return {
        __csimType: 'ImageBitmap', width: b.width, height: b.height, colorSpace: b.colorSpace, tainted: b.tainted,
        pixels: b.pixels && byteView(b.pixels), pixelsP3: b.pixelsP3 && byteView(b.pixelsP3)
      };
    }
    const d = imageDataOf(v);
    if (d) return { __csimType: 'ImageData', width: d.width, height: d.height, colorSpace: d.colorSpace, pixelFormat: d.pixelFormat, data: byteView(d.data) };
    const c = offscreenOf(v);
    if (c) {
      if (!transferSet?.has(v)) throw dataCloneError('An OffscreenCanvas could not be cloned because it was not transferred.');
      const size = offscreenSize(c);
      return { __csimType: 'OffscreenCanvas', width: size[0], height: size[1], rtl: c.rtl };
    }
    return undefined;
  },
  // (…`end` that of the channel to the <canvas> that shows an OffscreenCanvas, where one crossed with it)
  fromRecord(r, end) {
    if (r.__csimType === 'ImageBitmap') {
      return bitmap.create(fromByteView(r.pixels), r.width, r.height, { colorSpace: r.colorSpace, tainted: r.tainted, pixelsP3: fromByteView(r.pixelsP3) });
    }
    if (r.__csimType === 'OffscreenCanvas') return shownBy(new OffscreenCanvas(r.width, r.height), end == null ? null : linkAt(end), r.rtl);
    return new ImageData(PLATFORM, dom.imageDataArrayOver(r.data, isFloat16(r)), r.width, r.height, r.colorSpace, r.pixelFormat);
  }
};

