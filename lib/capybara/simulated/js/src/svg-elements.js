// The members of SVG's element interfaces (SVG 2, CSS Masking, Filter Effects) no content attribute reflects as the
// generated bindings reflect one — dom-class-aliases.js hands them to the interfaces it makes, as a realm first needs
// one (`svgInterfaceMembers`, its functions made then: a realm is made with no more of them than it needs). The
// geometry is the engine's (svg_geometry.rs): a bounding box, a CTM, a path's length, a text's characters — of the page
// laid out as it stands, as each of them asks (`geometryOf`): an outer `<svg>`'s box places what is in it, and sizes
// its percentages.
import { userMatrix, userPoint } from './geometry.js';
import { REALM, laidOutDomOf, nodeDocumentOf, rareDataOf, sameObject } from './native-query-shadow.js';
import { nidOf, nodeArgOf } from './node-identity.js';
import { madeBy, svgAnimatedStringOf, tokenListOf } from './dom-nodes.js';
import { htmlStyleElementMembers } from './html-elements.js';
import { installEventHandlerAttrs } from './events.js';
import { reflectString, setReflectedString } from './reflect.js';
import { dom, listFirst, realmHooks } from './engine.js';
import { DOMException } from './dom-exception.js';
import { defineSVGUnitTypes } from './generated/bindings.js';
import { svgListOf, svgReadOnlyListOf, svgValues } from './svg-values.js';

// SVGUnitTypes: its constants alone — no object is one.
defineSVGUnitTypes({});

// What another realm's code asks this one to make for an element of this one (dom-nodes.js `madeBy`): a point, and a
// matrix of its six numbers, a number, a length and a transform of no list.
Object.assign(REALM, {
  svgPoint: userPoint,
  svgMatrix: userMatrix,
  svgNumber: () => svgValues().number(),
  svgLength: () => svgValues().length(),
  svgTransform: () => svgValues().transform(),
  svgTransformFrom: (matrix) => svgValues().transformFrom(matrix)
});

// The members of each SVG element interface that has its own, by its name.
export function svgInterfaceMembers() {
  // (…each asked of the realm whose tree `el` is in, laid out: an element moved into a frame's document is the frame's)
  const geometryOf = (el, ask) => {
    const d = laidOutDomOf(el);
    return d === null ? null : ask(d);
  };

  // SVGURIReference's `href`: its `href` attribute, and the deprecated `xlink:href` where that is present and it is not.
  const uriReferenceMembers = { get_href: svgAnimatedStringOf('href', 'href', true) };
  // SVGFilterPrimitiveStandardAttributes' `result`, and a primitive's inputs, `in` and `in2`.
  const filterPrimitiveMembers = {
    get_result: svgAnimatedStringOf('result', 'result'),
    get_in1: svgAnimatedStringOf('in1', 'in'),
    get_in2: svgAnimatedStringOf('in2', 'in2')
  };
  // (…`setStdDeviation(x, y)`, its `stdDeviation` attribute set to both)
  const stdDeviationMembers = {
    ...filterPrimitiveMembers,
    setStdDeviation(el, x, y) { setReflectedString(el, 'stdDeviation', x + ' ' + y); }
  };

  // SVGGraphicsElement's: its bounding box in its user space — its geometry's, its stroke's, or both, as `options` asks
  // (SVGBoundingBoxOptions; `markers` and `clipped` add nothing, no marker or clip path being laid out) — an empty one for
  // an element not rendered or outside an `<svg>` in a document; and its CTMs, to its viewport and to the page's — the
  // identity outside a rendered `<svg>` (Chrome and Firefox).
  const IDENTITY = [1, 0, 0, 1, 0, 0], EMPTY = [0, 0, 0, 0];
  const svgGraphicsElementMembers = {
    get_transform: svgListOf('animatedTransformList', 'transform', 'transform'),
    // (…SVGTests', whose lists are of strings)
    get_requiredExtensions: svgListOf('stringList', 'requiredExtensions', 'requiredExtensions'),
    get_systemLanguage: svgListOf('stringList', 'systemLanguage', 'systemLanguage'),
    getBBox(el, options) {
      const b = geometryOf(el, (d) => d.svgBBox(el, options.fill, options.stroke)) ?? EMPTY;
      return madeBy(el, 'clientRect', b[0], b[1], b[2], b[3]);
    },
    getCTM: (el) => madeBy(el, 'svgMatrix', geometryOf(el, (d) => d.svgCTM(el, false)) ?? IDENTITY),
    getScreenCTM: (el) => madeBy(el, 'svgMatrix', geometryOf(el, (d) => d.svgCTM(el, true)) ?? IDENTITY)
  };

  // SVGGeometryElement's: whether a point of its user space is in its fill or its stroke, and its path's length and the
  // point a distance along it, clamped to it — an InvalidStateError for a path of no points (Chrome and Firefox).
  const svgGeometryElementMembers = {
    isPointInFill: (el, point) => geometryOf(el, (d) => d.svgPointIn(el, point.x, point.y, false)) ?? false,
    isPointInStroke: (el, point) => geometryOf(el, (d) => d.svgPointIn(el, point.x, point.y, true)) ?? false,
    getTotalLength: (el) => geometryOf(el, (d) => d.svgTotalLength(el)) ?? 0,
    getPointAtLength(el, distance) {
      const p = geometryOf(el, (d) => d.svgPointAtLength(el, distance));
      if (p === null) throw new DOMException("Failed to execute 'getPointAtLength' on 'SVGGeometryElement': The element's path is empty.", 'InvalidStateError');
      return madeBy(el, 'svgPoint', p[0], p[1]);
    }
  };

  // SVGTextContentElement's: the characters it renders, in UTF-16 code units, and their advance.
  const svgTextContentElementMembers = {
    getNumberOfChars: (el) => geometryOf(el, (d) => d.svgTextLength(el)[0]) ?? 0,
    getComputedTextLength: (el) => geometryOf(el, (d) => d.svgTextLength(el)[1]) ?? 0
  };

  // SVGTextPositioningElement's: where its characters go, each list's lengths along its axis.
  const HORIZONTAL = 0, VERTICAL = 1;
  const svgTextPositioningElementMembers = {
    get_x: svgListOf('animatedLengthList', 'x', 'x', HORIZONTAL),
    get_y: svgListOf('animatedLengthList', 'y', 'y', VERTICAL),
    get_dx: svgListOf('animatedLengthList', 'dx', 'dx', HORIZONTAL),
    get_dy: svgListOf('animatedLengthList', 'dy', 'dy', VERTICAL),
    get_rotate: svgListOf('animatedNumberList', 'rotate', 'rotate')
  };

  // A `<polyline>`'s and a `<polygon>`'s SVGAnimatedPoints, and a filter primitive's list of numbers.
  const pointsMembers = {
    get_points: svgListOf('pointList', 'points', 'points'),
    get_animatedPoints: svgReadOnlyListOf('pointList', 'animatedPoints', 'points')
  };
  const numbersOf = (attr) => svgListOf('animatedNumberList', attr, attr);

  // SVGSVGElement's. Its current scale and translation are the zoom and pan of an outermost `<svg>` (svg_geometry.rs
  // `svgIsOutermost`), which nothing here zooms or pans: a scale it is set to is kept and read back, an inner one's 1
  // and a write to it nothing (Chrome and Firefox); its translation a point of its own.
  const isOutermost = (svg) => dom.svgIsOutermost(nidOf(svg));
  const svgSVGElementMembers = {
    get_currentScale: (svg) => (isOutermost(svg) ? rareDataOf(svg, false)?.currentScale ?? 1 : 1),
    set_currentScale(svg, value) {
      if (isOutermost(svg)) rareDataOf(svg, true).currentScale = value;
    },
    get_currentTranslate: sameObject('currentTranslate', () => userPoint(0, 0)),
    createSVGPoint: (svg) => madeBy(svg, 'svgPoint', 0, 0),
    createSVGMatrix: (svg) => madeBy(svg, 'svgMatrix', IDENTITY),
    createSVGNumber: (svg) => madeBy(svg, 'svgNumber'),
    createSVGLength: (svg) => madeBy(svg, 'svgLength'),
    createSVGTransform: (svg) => madeBy(svg, 'svgTransform'),
    createSVGTransformFromMatrix: (svg, matrix) => madeBy(svg, 'svgTransformFrom', matrix),
    createSVGRect: (svg) => madeBy(svg, 'clientRect', 0, 0, 0, 0),
    // (…the first element of its subtree, itself not: Chrome and Firefox)
    getElementById: (svg, id) => listFirst(dom.elementById(nodeArgOf(svg), id, true)) ?? null,
    // (…its document's selection emptied, where it has one)
    deselectAll(svg) {
      const doc = nodeDocumentOf(svg);
      if (realmHooks.getSelection(doc)) realmHooks.collapseSelection(null, 0, doc);
    },
    // (…the deprecated methods that do nothing, `suspendRedraw`'s handle 1, as Chrome's and Firefox's)
    suspendRedraw: () => 1,
    unsuspendRedraw() {},
    unsuspendRedrawAll() {},
    forceRedraw() {},
    // (…WindowEventHandlers' its own, forwarded to no Window as a body's are)
    installEventHandlers: installEventHandlerAttrs
  };

  return {
    __proto__: null,
    SVGGraphicsElement: svgGraphicsElementMembers,
    SVGGeometryElement: svgGeometryElementMembers,
    SVGPathElement: svgGeometryElementMembers,
    SVGPolylineElement: pointsMembers,
    SVGPolygonElement: pointsMembers,
    SVGTextContentElement: svgTextContentElementMembers,
    SVGTextPositioningElement: svgTextPositioningElementMembers,
    SVGSVGElement: svgSVGElementMembers,
    SVGAElement: {
      ...uriReferenceMembers,
      get_target: svgAnimatedStringOf('target', 'target'),
      get_relList: tokenListOf('rel')
    },
    SVGUseElement: uriReferenceMembers,
    SVGImageElement: uriReferenceMembers,
    SVGScriptElement: uriReferenceMembers,
    SVGTextPathElement: uriReferenceMembers,
    SVGGradientElement: {
      ...uriReferenceMembers,
      get_gradientTransform: svgListOf('animatedTransformList', 'gradientTransform', 'gradientTransform')
    },
    SVGPatternElement: {
      ...uriReferenceMembers,
      get_patternTransform: svgListOf('animatedTransformList', 'patternTransform', 'patternTransform')
    },
    SVGFilterElement: uriReferenceMembers,
    // (…its `type`, `media` and `title` reflected; its sheet and the sheet's disabled flag an HTML `<style>`'s)
    SVGStyleElement: {
      get_disabled: htmlStyleElementMembers.get_disabled,
      set_disabled: htmlStyleElementMembers.set_disabled,
      get_sheet: htmlStyleElementMembers.get_sheet
    },
    // (…`orient` reflecting its attribute, `setOrientToAuto()` setting it to `auto`)
    SVGMarkerElement: {
      get_orient: (marker) => reflectString(marker, 'orient'),
      set_orient(marker, value) { setReflectedString(marker, 'orient', value); },
      setOrientToAuto(marker) { setReflectedString(marker, 'orient', 'auto'); }
    },
    SVGFEBlendElement: filterPrimitiveMembers,
    SVGFEColorMatrixElement: { ...filterPrimitiveMembers, get_values: numbersOf('values') },
    SVGFEComponentTransferElement: filterPrimitiveMembers,
    SVGComponentTransferFunctionElement: { get_tableValues: numbersOf('tableValues') },
    SVGFECompositeElement: filterPrimitiveMembers,
    SVGFEConvolveMatrixElement: { ...filterPrimitiveMembers, get_kernelMatrix: numbersOf('kernelMatrix') },
    SVGFEDiffuseLightingElement: filterPrimitiveMembers,
    SVGFEDisplacementMapElement: filterPrimitiveMembers,
    SVGFEDropShadowElement: stdDeviationMembers,
    SVGFEFloodElement: filterPrimitiveMembers,
    SVGFEGaussianBlurElement: stdDeviationMembers,
    SVGFEImageElement: { ...filterPrimitiveMembers, ...uriReferenceMembers },
    SVGFEMergeElement: filterPrimitiveMembers,
    SVGFEMergeNodeElement: filterPrimitiveMembers,
    SVGFEMorphologyElement: filterPrimitiveMembers,
    SVGFEOffsetElement: filterPrimitiveMembers,
    SVGFESpecularLightingElement: filterPrimitiveMembers,
    SVGFETileElement: filterPrimitiveMembers,
    SVGFETurbulenceElement: filterPrimitiveMembers
  };
}
