// The members of SVG's element interfaces (SVG 2, CSS Masking, Filter Effects) no content attribute reflects as the
// generated bindings reflect one — dom-class-aliases.js hands them to the interfaces it makes, as a realm first needs
// one (`svgInterfaceMembers`, its functions made then: a realm is made with no more of them than it needs). The
// geometry is the engine's (svg_geometry.rs): a bounding box, a CTM, a path's length, a text's characters — of the page
// laid out as it stands, as each of them asks (`geometryOf`): an outer `<svg>`'s box places what is in it, and sizes
// its percentages.
import { SVG_NS } from './constants.js';
import { DOMMatrix, DOMPoint, DOMRect, matrixFrom2D } from './geometry.js';
import { findById } from './walk.js';
import { childElementsOf, laidOutDomOf, nodeDocumentOf, parentElementOf, rareDataOf, sameObject } from './native-query-shadow.js';
import { localNameOf, namespaceOf } from './node-identity.js';
import { svgAnimatedStringOf, tokenListFor } from './dom-nodes.js';
import { htmlStyleElementMembers } from './html-elements.js';
import { installEventHandlerAttrs } from './events.js';
import { reflectString, setReflectedString } from './reflect.js';
import { realmHooks } from './engine.js';
import { DOMException } from './dom-exception.js';
import { defineSVGUnitTypes } from './generated/bindings.js';
import { exposeInterface } from './webidl.js';

// SVGUnitTypes: its constants alone — no object is one.
exposeInterface('SVGUnitTypes', defineSVGUnitTypes({}));

// The members of each SVG element interface that has its own, by its name.
export function svgInterfaceMembers() {
  // (…each asked of the realm whose tree `el` is in, laid out: an element moved into a frame's document is the frame's)
  const geometryOf = (el, ask) => {
    const d = laidOutDomOf(el);
    return d === null ? null : ask(d);
  };

  // SVGURIReference's `href`: its `href` attribute, and the deprecated `xlink:href` where that is present and it is not.
  const uriReferenceMembers = { get_href: (el) => svgAnimatedStringOf(el, 'href', 'href', true) };
  // SVGFilterPrimitiveStandardAttributes' `result`, and a primitive's inputs, `in` and `in2`.
  const filterPrimitiveMembers = {
    get_result: (el) => svgAnimatedStringOf(el, 'result', 'result'),
    get_in1: (el) => svgAnimatedStringOf(el, 'in1', 'in'),
    get_in2: (el) => svgAnimatedStringOf(el, 'in2', 'in2')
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
  const matrixOf = (m) => matrixFrom2D(m[0], m[1], m[2], m[3], m[4], m[5]);
  const IDENTITY = [1, 0, 0, 1, 0, 0];
  const svgGraphicsElementMembers = {
    getBBox(el, options) {
      const b = geometryOf(el, (d) => d.svgBBox(el, options.fill, options.stroke));
      return b === null ? new DOMRect(0, 0, 0, 0) : new DOMRect(b[0], b[1], b[2], b[3]);
    },
    getCTM: (el) => matrixOf(geometryOf(el, (d) => d.svgCTM(el, false)) ?? IDENTITY),
    getScreenCTM: (el) => matrixOf(geometryOf(el, (d) => d.svgCTM(el, true)) ?? IDENTITY)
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
      return new DOMPoint(p[0], p[1]);
    }
  };

  // SVGTextContentElement's: the characters it renders, in UTF-16 code units, and their advance.
  const svgTextContentElementMembers = {
    getNumberOfChars: (el) => geometryOf(el, (d) => d.svgTextLength(el)[0]) ?? 0,
    getComputedTextLength: (el) => geometryOf(el, (d) => d.svgTextLength(el)[1]) ?? 0
  };

  // SVGSVGElement's. Its current scale and translation are the zoom and pan of an outermost `<svg>` — one whose parent is
  // no SVG element but a `<foreignObject>` (Chrome) — which nothing here zooms or pans: a scale it is set to is kept and
  // read back, an inner one's 1 and a write to it nothing (Chrome and Firefox); its translation a point of its own.
  const isOutermost = (svg) => {
    const parent = parentElementOf(svg);
    return parent === null || namespaceOf(parent) !== SVG_NS || localNameOf(parent) === 'foreignObject';
  };
  const svgSVGElementMembers = {
    get_currentScale: (svg) => (isOutermost(svg) ? rareDataOf(svg, false)?.currentScale ?? 1 : 1),
    set_currentScale(svg, value) {
      if (isOutermost(svg)) rareDataOf(svg, true).currentScale = value;
    },
    get_currentTranslate: (svg) => sameObject(svg, 'currentTranslate', () => new DOMPoint(0, 0)),
    createSVGPoint: () => new DOMPoint(0, 0),
    createSVGMatrix: () => new DOMMatrix(),
    createSVGRect: () => new DOMRect(0, 0, 0, 0),
    // (…the first element of its subtree, itself not: Chrome and Firefox — a descendant of its id found past it)
    getElementById(svg, id) {
      const found = findById(svg, id);
      if (found !== svg) return found;
      const children = childElementsOf(svg);
      for (let i = 0; i < children.length; i++) {
        const inside = findById(children[i], id);
        if (inside !== null) return inside;
      }
      return null;
    },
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
    SVGTextContentElement: svgTextContentElementMembers,
    SVGSVGElement: svgSVGElementMembers,
    SVGAElement: {
      ...uriReferenceMembers,
      get_target: (a) => svgAnimatedStringOf(a, 'target', 'target'),
      get_relList: (a) => tokenListFor(a, 'rel')
    },
    SVGUseElement: uriReferenceMembers,
    SVGImageElement: uriReferenceMembers,
    SVGScriptElement: uriReferenceMembers,
    SVGTextPathElement: uriReferenceMembers,
    SVGGradientElement: uriReferenceMembers,
    SVGPatternElement: uriReferenceMembers,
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
    SVGFEColorMatrixElement: filterPrimitiveMembers,
    SVGFEComponentTransferElement: filterPrimitiveMembers,
    SVGFECompositeElement: filterPrimitiveMembers,
    SVGFEConvolveMatrixElement: filterPrimitiveMembers,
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
