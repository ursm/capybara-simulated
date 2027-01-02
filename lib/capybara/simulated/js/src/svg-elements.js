// The members of SVG's element interfaces (SVG 2, CSS Masking, Filter Effects) no content attribute reflects as the
// generated bindings reflect one — dom-class-aliases.js hands them to the interfaces it makes, as a realm first needs
// one (`svgInterfaceMembers`, and an interface's functions as that is made: a realm is made with no more of them than it
// needs). The geometry is the engine's (svg_geometry.rs): a bounding box, a CTM, a path's length, a text's characters — of the page
// laid out as it stands, as each of them asks (`geometryOf`): an outer `<svg>`'s box places what is in it, and sizes
// its percentages.
import { TEXT_LENGTH_TAKEN, elementFlag } from './element-flags.js';
import { REALM, getAttributeNS, laidOutDomOf, nodeDocumentOf, rareDataOf, sameObject } from './native-query-shadow.js';
import { nidOf, nodeArgOf } from './node-identity.js';
import { madeBy, svgAnimatedStringOf, tokenListOf } from './dom-nodes.js';
import { htmlStyleElementMembers, hyperlinkPartMembers } from './html-elements.js';
import { installEventHandlerAttrs } from './events.js';
import { reflectString, setReflectedString } from './reflect.js';
import { dom, listFirst, newList, realmHooks } from './engine.js';
import { nodeList } from './dom-collections.js';
import { DOMException } from './dom-exception.js';
import { defineSVGUnitTypes } from './generated/bindings.js';
import { svgListOf, svgReadOnlyListOf, svgValueOf, svgValues, svgValuesOf } from './svg-values.js';

// SVGUnitTypes: its constants alone — no object is one.
defineSVGUnitTypes({});

// What another realm's code asks this one to make for an element of this one (dom-nodes.js `madeBy`): a point, a
// rectangle, a matrix of its six numbers, a number, a length, an angle and a transform of no attribute.
Object.assign(REALM, {
  svgPoint: (x, y) => svgValues().point(x, y),
  svgRect: (x, y, width, height) => svgValues().rect(x, y, width, height),
  svgMatrix: (components) => svgValues().matrix(components),
  svgNumber: () => svgValues().number(),
  svgLength: () => svgValues().length(),
  svgAngle: () => svgValues().angle(),
  svgTransform: () => svgValues().transform(),
  svgTransformFrom: (matrix) => svgValues().transformFrom(matrix)
});

// What answers the members of an SVG element interface by its name: undefined for one that has none of its own.
export function svgInterfaceMembers() {
  // (…each asked of the realm whose tree `el` is in, laid out: an element moved into a frame's document is the frame's)
  const geometryOf = (el, ask) => {
    const d = laidOutDomOf(el);
    return d === null ? null : ask(d);
  };

  // An attribute's length along an axis — neither, a circle's `r`: SVG 2 §8.9's diagonal — and the rectangle of four of
  // them, its sides `size` where the element has neither; a number, an enumeration of its keywords, of which it is the
  // `initial`th without one, and the units an element's lengths are in.
  const HORIZONTAL = 0, VERTICAL = 1, NEITHER = 2;
  const lengthOf = (attr, axis, initial = '0') => svgValueOf(attr, (v, el) => v.lengthOf(el, attr, axis, initial, false));
  const sizeOf = (attr, axis, initial = '0') => svgValueOf(attr, (v, el) => v.lengthOf(el, attr, axis, initial, true));
  const boxMembers = (at = '0', size = '0') => ({
    get_x: lengthOf('x', HORIZONTAL, at),
    get_y: lengthOf('y', VERTICAL, at),
    get_width: sizeOf('width', HORIZONTAL, size),
    get_height: sizeOf('height', VERTICAL, size)
  });
  const numberOf = (attr, initial) => svgValueOf(attr, (v, el) => v.numberOf(el, attr, initial));
  // (…a pair's: `stdDeviationX` and `stdDeviationY` of `stdDeviation`)
  const X = 0, Y = 1;
  const numberOfPair = (attr, index, initial) => svgValueOf(attr + 'XY'[index], (v, el) => v.numberOfPair(el, attr, index, initial));
  const enumerationOf = (attr, keywords, initial = 1) => svgValueOf(attr, (v, el) => v.enumerationOf(el, attr, keywords, initial));
  const USER_SPACE = 1, BOUNDING_BOX = 2;
  const unitsOf = (attr, initial) => enumerationOf(attr, ['userSpaceOnUse', 'objectBoundingBox'], initial);
  const numbersOf = (attr) => svgListOf('animatedNumberList', attr, attr);

  // SVGURIReference's `href`: its `href` attribute, and the deprecated `xlink:href` where that is present and it is not.
  const uriReferenceMembers = () => ({ get_href: svgAnimatedStringOf('href', 'href', true) });
  // SVGFitToViewBox's.
  const aspectRatioMembers = () => ({ get_preserveAspectRatio: svgValueOf('preserveAspectRatio', (v, el) => v.aspectRatioOf(el)) });
  const viewBoxMembers = () => ({ get_viewBox: svgValueOf('viewBox', (v, el) => v.viewBoxOf(el)), ...aspectRatioMembers() });
  // SVGFilterPrimitiveStandardAttributes', and with them those of a primitive of one input, `in`, and of two, `in2`.
  const filterPrimitiveMembers = () => ({ ...boxMembers('0%', '100%'), get_result: svgAnimatedStringOf('result', 'result') });
  const inputMember = () => ({ get_in1: svgAnimatedStringOf('in1', 'in') });
  const oneInputMembers = () => ({ ...filterPrimitiveMembers(), ...inputMember() });
  const twoInputMembers = () => ({ ...oneInputMembers(), get_in2: svgAnimatedStringOf('in2', 'in2') });
  const offsetMembers = (initial) => ({ get_dx: numberOf('dx', initial), get_dy: numberOf('dy', initial) });
  // (…`setStdDeviation(x, y)`, its `stdDeviation` attribute set to both)
  const stdDeviationMembers = (initial) => ({
    get_stdDeviationX: numberOfPair('stdDeviation', X, initial),
    get_stdDeviationY: numberOfPair('stdDeviation', Y, initial),
    setStdDeviation(el, x, y) { svgValuesOf(el).setNumberPair(el, 'stdDeviation', x, y, initial); }
  });
  const kernelUnitLengthMembers = () => ({
    get_kernelUnitLengthX: numberOfPair('kernelUnitLength', X),
    get_kernelUnitLengthY: numberOfPair('kernelUnitLength', Y)
  });
  const EDGE_MODES = ['duplicate', 'wrap', 'none'], DUPLICATE = 1, NONE = 3;
  const CHANNELS = ['R', 'G', 'B', 'A'], ALPHA = 4;
  const lightPointMembers = () => ({ get_x: numberOf('x'), get_y: numberOf('y'), get_z: numberOf('z') });

  // SVGTests', whose lists are of strings.
  const testsMembers = () => ({
    get_requiredExtensions: svgListOf('stringList', 'requiredExtensions', 'requiredExtensions'),
    get_systemLanguage: svgListOf('stringList', 'systemLanguage', 'systemLanguage')
  });
  // SVGAnimationElement's: its times are its timeline's (smil.rs), in seconds.
  const animationElementMembers = () => ({
    ...testsMembers(),
    get_targetElement: (el) => dom.smilTarget(nidOf(el)),
    getStartTime(el) {
      const start = dom.smilStartTime(nidOf(el));
      if (start === null) throw new DOMException("Failed to execute 'getStartTime' on 'SVGAnimationElement': No current interval.", 'InvalidStateError');
      return start;
    },
    getCurrentTime: (el) => dom.smilCurrentTime(nidOf(el)),
    getSimpleDuration(el) {
      const duration = dom.smilSimpleDuration(nidOf(el));
      if (duration === null) throw new DOMException("Failed to execute 'getSimpleDuration' on 'SVGAnimationElement': No simple duration defined.", 'NotSupportedError');
      return duration;
    },
    beginElement(el) { dom.smilAddInstance(nidOf(el), false, 0); },
    beginElementAt(el, offset) { dom.smilAddInstance(nidOf(el), false, offset); },
    endElement(el) { dom.smilAddInstance(nidOf(el), true, 0); },
    endElementAt(el, offset) { dom.smilAddInstance(nidOf(el), true, offset); },
    installEventHandlers: installEventHandlerAttrs
  });

  // SVGGraphicsElement's: its bounding box in its user space — its geometry's, its stroke's, or both, as `options` asks
  // (SVGBoundingBoxOptions; `markers` and `clipped` add nothing, no marker or clip path being laid out) — an empty one for
  // an element not rendered or outside an `<svg>` in a document; and its CTMs, to its viewport and to the page's — the
  // identity outside a rendered `<svg>` (Chrome and Firefox).
  const IDENTITY = [1, 0, 0, 1, 0, 0], EMPTY = [0, 0, 0, 0];
  const svgGraphicsElementMembers = () => ({
    get_transform: svgListOf('animatedTransformList', 'transform', 'transform'),
    ...testsMembers(),
    getBBox(el, options) {
      const b = geometryOf(el, (d) => d.svgBBox(el, options.fill, options.stroke)) ?? EMPTY;
      return madeBy(el, 'svgRect', b[0], b[1], b[2], b[3]);
    },
    getCTM: (el) => madeBy(el, 'svgMatrix', geometryOf(el, (d) => d.svgCTM(el, false)) ?? IDENTITY),
    getScreenCTM: (el) => madeBy(el, 'svgMatrix', geometryOf(el, (d) => d.svgCTM(el, true)) ?? IDENTITY)
  });

  // SVGGeometryElement's: whether a point of its user space is in its fill or its stroke, and its path's length and the
  // point a distance along it, clamped to it — an InvalidStateError for a path of no points (Chrome and Firefox).
  const svgGeometryElementMembers = () => ({
    get_pathLength: numberOf('pathLength'),
    isPointInFill: (el, point) => geometryOf(el, (d) => d.svgPointIn(el, point.x, point.y, false)) ?? false,
    isPointInStroke: (el, point) => geometryOf(el, (d) => d.svgPointIn(el, point.x, point.y, true)) ?? false,
    getTotalLength: (el) => geometryOf(el, (d) => d.svgTotalLength(el)) ?? 0,
    getPointAtLength(el, distance) {
      const p = geometryOf(el, (d) => d.svgPointAtLength(el, distance));
      if (p === null) throw new DOMException("Failed to execute 'getPointAtLength' on 'SVGGeometryElement': The element's path is empty.", 'InvalidStateError');
      return madeBy(el, 'svgPoint', p[0], p[1]);
    }
  });

  // SVGTextContentElement's: the characters it renders, in UTF-16 code units, and their advance — its `textLength` where
  // it names none; and each of them by its number, an IndexSizeError for none of that number (svg_text.rs).
  const textAdvance = (el) => geometryOf(el, (d) => d.svgTextLength(el)[1]) ?? 0;
  const hasBeenGivenLength = (el) => getAttributeNS(el, null, 'textLength') !== null || elementFlag(el, TEXT_LENGTH_TAKEN);
  const charsOf = (found, member) => {
    if (found === null) throw new DOMException(`Failed to execute '${member}' on 'SVGTextContentElement': The charnum provided is greater than or equal to the number of characters.`, 'IndexSizeError');
    return found;
  };
  const charOf = (el, at, member) => charsOf(geometryOf(el, (d) => d.svgTextChar(el, at)), member);
  const svgTextContentElementMembers = () => ({
    get_textLength: sizeOf('textLength', HORIZONTAL, (el) => (hasBeenGivenLength(el) ? 0 : textAdvance(el))),
    get_lengthAdjust: enumerationOf('lengthAdjust', ['spacing', 'spacingAndGlyphs']),
    getNumberOfChars: (el) => geometryOf(el, (d) => d.svgTextLength(el)[0]) ?? 0,
    getComputedTextLength: textAdvance,
    getSubStringLength: (el, at, count) => charsOf(geometryOf(el, (d) => d.svgSubstringLength(el, at, count)), 'getSubStringLength'),
    getStartPositionOfChar(el, at) {
      const c = charOf(el, at, 'getStartPositionOfChar');
      return madeBy(el, 'svgPoint', c[0], c[1]);
    },
    getEndPositionOfChar(el, at) {
      const c = charOf(el, at, 'getEndPositionOfChar');
      return madeBy(el, 'svgPoint', c[2], c[3]);
    },
    getExtentOfChar(el, at) {
      const c = charOf(el, at, 'getExtentOfChar');
      return madeBy(el, 'svgRect', c[4], c[5], c[6], c[7]);
    },
    getRotationOfChar: (el, at) => charOf(el, at, 'getRotationOfChar')[8],
    getCharNumAtPosition: (el, point) => geometryOf(el, (d) => d.svgCharAt(el, point.x, point.y)) ?? -1,
    selectSubString(el, at, count) {
      const range = charsOf(geometryOf(el, (d) => d.svgSubstringRange(el, at, count)), 'selectSubString');
      realmHooks.select(range[0][0], range[1], range[0][1], range[2], nodeDocumentOf(el));
    }
  });

  // SVGTextPositioningElement's: where its characters go, each list's lengths along its axis.
  const svgTextPositioningElementMembers = () => ({
    get_x: svgListOf('animatedLengthList', 'x', 'x', HORIZONTAL),
    get_y: svgListOf('animatedLengthList', 'y', 'y', VERTICAL),
    get_dx: svgListOf('animatedLengthList', 'dx', 'dx', HORIZONTAL),
    get_dy: svgListOf('animatedLengthList', 'dy', 'dy', VERTICAL),
    get_rotate: svgListOf('animatedNumberList', 'rotate', 'rotate')
  });

  // A `<polyline>`'s and a `<polygon>`'s SVGAnimatedPoints.
  const pointsMembers = () => ({
    get_points: svgListOf('pointList', 'points', 'points'),
    get_animatedPoints: svgReadOnlyListOf('pointList', 'animatedPoints', 'points')
  });

  // SVGSVGElement's. Its current scale and translation are "an additional transform applied to the SVG" (SVG 2 §5.13.2; Chrome —
  // Firefox's do nothing), an outermost `<svg>`'s (svg_geometry.rs `svgIsOutermost`): an inner one's scale is 1 and a write to it
  // nothing, its translation a point that moves nothing (Chrome and Firefox).
  const isOutermost = (svg) => dom.svgIsOutermost(nidOf(svg));
  const currentTranslate = sameObject('currentTranslate', (svg) => svgValues().watchedPoint(() => { setView(svg); }));
  const setView = (svg) => {
    const { x, y } = svgValues().pointOf(currentTranslate(svg));
    dom.svgSetView(nidOf(svg), rareDataOf(svg, true).currentScale ?? 1, x, y);
  };
  // …and the graphics elements in it that a rectangle meets, or holds whole (svg_geometry.rs `graphics_within`).
  const graphicsWithin = (svg, r, enclosed, ancestor) => nodeList(geometryOf(svg, (d) => d.svgGraphicsWithin(svg, r.x, r.y, r.width, r.height, enclosed, ancestor)) ?? newList());
  const allWithin = (svg, r, enclosed, element) => geometryOf(svg, (d) => d.svgAllWithin(svg, r.x, r.y, r.width, r.height, enclosed, element)) ?? false;
  const svgSVGElementMembers = () => ({
    ...boxMembers('0', '100%'),
    ...viewBoxMembers(),
    get_currentScale: (svg) => (isOutermost(svg) ? rareDataOf(svg, false)?.currentScale ?? 1 : 1),
    set_currentScale(svg, value) {
      if (!isOutermost(svg)) return;
      rareDataOf(svg, true).currentScale = value;
      setView(svg);
    },
    get_currentTranslate: currentTranslate,
    createSVGPoint: (svg) => madeBy(svg, 'svgPoint', 0, 0),
    createSVGMatrix: (svg) => madeBy(svg, 'svgMatrix', IDENTITY),
    createSVGNumber: (svg) => madeBy(svg, 'svgNumber'),
    createSVGLength: (svg) => madeBy(svg, 'svgLength'),
    createSVGAngle: (svg) => madeBy(svg, 'svgAngle'),
    createSVGTransform: (svg) => madeBy(svg, 'svgTransform'),
    createSVGTransformFromMatrix: (svg, matrix) => madeBy(svg, 'svgTransformFrom', matrix),
    createSVGRect: (svg) => madeBy(svg, 'svgRect', 0, 0, 0, 0),
    // (…the first element of its subtree, itself not: Chrome and Firefox)
    getElementById: (svg, id) => listFirst(dom.elementById(nodeArgOf(svg), id, true)) ?? null,
    getIntersectionList: (svg, rect, ancestor) => graphicsWithin(svg, rect, false, ancestor),
    getEnclosureList: (svg, rect, ancestor) => graphicsWithin(svg, rect, true, ancestor),
    checkIntersection: (svg, element, rect) => allWithin(svg, rect, false, element),
    checkEnclosure: (svg, element, rect) => allWithin(svg, rect, true, element),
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
    // (…the timeline of its SVG document fragment: svg_timelines.rs)
    getCurrentTime: (svg) => dom.svgCurrentTime(nidOf(svg)),
    setCurrentTime(svg, seconds) { dom.setSvgCurrentTime(nidOf(svg), seconds); },
    animationsPaused: (svg) => dom.svgAnimationsPaused(nidOf(svg)),
    pauseAnimations(svg) { dom.pauseSvgAnimations(nidOf(svg), true); },
    unpauseAnimations(svg) { dom.pauseSvgAnimations(nidOf(svg), false); },
    // (…WindowEventHandlers' its own, forwarded to no Window as a body's are)
    installEventHandlers: installEventHandlerAttrs
  });

  // SVGMarkerElement's: `orient` reflecting its attribute, which `orientType` and `orientAngle` are the parts of.
  const svgMarkerElementMembers = () => ({
    ...viewBoxMembers(),
    get_refX: lengthOf('refX', HORIZONTAL),
    get_refY: lengthOf('refY', VERTICAL),
    get_markerUnits: enumerationOf('markerUnits', ['userSpaceOnUse', 'strokeWidth'], 2),
    get_markerWidth: sizeOf('markerWidth', HORIZONTAL, '3'),
    get_markerHeight: sizeOf('markerHeight', VERTICAL, '3'),
    get_orientType: svgValueOf('orientType', (v, marker) => v.orientTypeOf(marker)),
    get_orientAngle: svgValueOf('orientAngle', (v, marker) => v.orientAngleOf(marker)),
    get_orient: (marker) => reflectString(marker, 'orient'),
    set_orient(marker, value) { setReflectedString(marker, 'orient', value); },
    setOrientToAuto(marker) { svgValuesOf(marker).setOrientToAuto(marker); },
    setOrientToAngle(marker, angle) { svgValuesOf(marker).setOrientToAngle(marker, angle); }
  });

  return (name) => {
    switch (name) {
      case 'SVGGraphicsElement': return svgGraphicsElementMembers();
      case 'SVGGeometryElement':
      case 'SVGPathElement': return svgGeometryElementMembers();
      case 'SVGPolylineElement':
      case 'SVGPolygonElement': return pointsMembers();
      case 'SVGRectElement': return { ...boxMembers(), get_rx: sizeOf('rx', HORIZONTAL), get_ry: sizeOf('ry', VERTICAL) };
      case 'SVGCircleElement': return { get_cx: lengthOf('cx', HORIZONTAL), get_cy: lengthOf('cy', VERTICAL), get_r: sizeOf('r', NEITHER) };
      case 'SVGEllipseElement': return {
        get_cx: lengthOf('cx', HORIZONTAL),
        get_cy: lengthOf('cy', VERTICAL),
        get_rx: sizeOf('rx', HORIZONTAL),
        get_ry: sizeOf('ry', VERTICAL)
      };
      case 'SVGLineElement': return {
        get_x1: lengthOf('x1', HORIZONTAL),
        get_y1: lengthOf('y1', VERTICAL),
        get_x2: lengthOf('x2', HORIZONTAL),
        get_y2: lengthOf('y2', VERTICAL)
      };
      case 'SVGTextContentElement': return svgTextContentElementMembers();
      case 'SVGTextPositioningElement': return svgTextPositioningElementMembers();
      case 'SVGTextPathElement': return {
        ...uriReferenceMembers(),
        get_startOffset: lengthOf('startOffset', HORIZONTAL),
        get_method: enumerationOf('method', ['align', 'stretch']),
        get_spacing: enumerationOf('spacing', ['auto', 'exact'], 2),
        get_side: enumerationOf('side', ['left', 'right'])
      };
      case 'SVGSVGElement': return svgSVGElementMembers();
      case 'SVGSymbolElement':
      case 'SVGViewElement': return viewBoxMembers();
      case 'SVGAElement': return {
        ...uriReferenceMembers(),
        ...hyperlinkPartMembers,
        get_target: svgAnimatedStringOf('target', 'target'),
        get_relList: tokenListOf('rel')
      };
      case 'SVGUseElement': return { ...uriReferenceMembers(), ...boxMembers() };
      case 'SVGImageElement': return { ...uriReferenceMembers(), ...boxMembers(), ...aspectRatioMembers() };
      case 'SVGForeignObjectElement': return boxMembers();
      case 'SVGScriptElement':
      case 'SVGMPathElement': return uriReferenceMembers();
      case 'SVGAnimationElement': return animationElementMembers();
      case 'SVGGradientElement': return {
        ...uriReferenceMembers(),
        get_gradientUnits: unitsOf('gradientUnits', BOUNDING_BOX),
        get_gradientTransform: svgListOf('animatedTransformList', 'gradientTransform', 'gradientTransform'),
        get_spreadMethod: enumerationOf('spreadMethod', ['pad', 'reflect', 'repeat'])
      };
      case 'SVGLinearGradientElement': return {
        get_x1: lengthOf('x1', HORIZONTAL, '0%'),
        get_y1: lengthOf('y1', VERTICAL, '0%'),
        get_x2: lengthOf('x2', HORIZONTAL, '100%'),
        get_y2: lengthOf('y2', VERTICAL, '0%')
      };
      case 'SVGRadialGradientElement': return {
        get_cx: lengthOf('cx', HORIZONTAL, '50%'),
        get_cy: lengthOf('cy', VERTICAL, '50%'),
        get_r: sizeOf('r', NEITHER, '50%'),
        get_fx: lengthOf('fx', HORIZONTAL, '50%'),
        get_fy: lengthOf('fy', VERTICAL, '50%'),
        get_fr: sizeOf('fr', NEITHER, '0%')
      };
      case 'SVGStopElement': return { get_offset: svgValueOf('offset', (v, el) => v.fractionOf(el, 'offset')) };
      case 'SVGPatternElement': return {
        ...uriReferenceMembers(),
        ...viewBoxMembers(),
        ...boxMembers(),
        get_patternUnits: unitsOf('patternUnits', BOUNDING_BOX),
        get_patternContentUnits: unitsOf('patternContentUnits', USER_SPACE),
        get_patternTransform: svgListOf('animatedTransformList', 'patternTransform', 'patternTransform')
      };
      case 'SVGClipPathElement': return {
        get_clipPathUnits: unitsOf('clipPathUnits', USER_SPACE),
        get_transform: svgListOf('animatedTransformList', 'transform', 'transform')
      };
      case 'SVGMaskElement': return {
        ...boxMembers('-10%', '120%'),
        get_maskUnits: unitsOf('maskUnits', BOUNDING_BOX),
        get_maskContentUnits: unitsOf('maskContentUnits', USER_SPACE)
      };
      case 'SVGFilterElement': return {
        ...uriReferenceMembers(),
        ...boxMembers('-10%', '120%'),
        get_filterUnits: unitsOf('filterUnits', BOUNDING_BOX),
        get_primitiveUnits: unitsOf('primitiveUnits', USER_SPACE)
      };
      // (…its `type`, `media` and `title` reflected; its sheet and the sheet's disabled flag an HTML `<style>`'s)
      case 'SVGStyleElement': return {
        get_disabled: htmlStyleElementMembers.get_disabled,
        set_disabled: htmlStyleElementMembers.set_disabled,
        get_sheet: htmlStyleElementMembers.get_sheet
      };
      case 'SVGMarkerElement': return svgMarkerElementMembers();
      case 'SVGFEBlendElement': return {
        ...twoInputMembers(),
        get_mode: enumerationOf('mode', [
          'normal', 'multiply', 'screen', 'darken', 'lighten', 'overlay', 'color-dodge', 'color-burn', 'hard-light', 'soft-light',
          'difference', 'exclusion', 'hue', 'saturation', 'color', 'luminosity'
        ])
      };
      case 'SVGFEColorMatrixElement': return {
        ...oneInputMembers(),
        get_type: enumerationOf('type', ['matrix', 'saturate', 'hueRotate', 'luminanceToAlpha']),
        get_values: numbersOf('values')
      };
      case 'SVGComponentTransferFunctionElement': return {
        get_type: enumerationOf('type', ['identity', 'table', 'discrete', 'linear', 'gamma']),
        get_tableValues: numbersOf('tableValues'),
        get_slope: numberOf('slope', 1),
        get_intercept: numberOf('intercept'),
        get_amplitude: numberOf('amplitude', 1),
        get_exponent: numberOf('exponent', 1),
        get_offset: numberOf('offset')
      };
      case 'SVGFECompositeElement': return {
        ...twoInputMembers(),
        get_operator: enumerationOf('operator', ['over', 'in', 'out', 'atop', 'xor', 'arithmetic', 'lighter']),
        get_k1: numberOf('k1'),
        get_k2: numberOf('k2'),
        get_k3: numberOf('k3'),
        get_k4: numberOf('k4')
      };
      case 'SVGFEConvolveMatrixElement': return {
        ...oneInputMembers(),
        ...kernelUnitLengthMembers(),
        get_orderX: svgValueOf('orderX', (v, el) => v.positiveIntegerOfPair(el, 'order', X, 3)),
        get_orderY: svgValueOf('orderY', (v, el) => v.positiveIntegerOfPair(el, 'order', Y, 3)),
        get_kernelMatrix: numbersOf('kernelMatrix'),
        get_divisor: numberOf('divisor', 1),
        get_bias: numberOf('bias'),
        get_targetX: svgValueOf('targetX', (v, el) => v.integerOf(el, 'targetX')),
        get_targetY: svgValueOf('targetY', (v, el) => v.integerOf(el, 'targetY')),
        get_edgeMode: enumerationOf('edgeMode', EDGE_MODES, DUPLICATE),
        get_preserveAlpha: svgValueOf('preserveAlpha', (v, el) => v.booleanOf(el, 'preserveAlpha'))
      };
      case 'SVGFEDiffuseLightingElement': return {
        ...oneInputMembers(),
        ...kernelUnitLengthMembers(),
        get_surfaceScale: numberOf('surfaceScale', 1),
        get_diffuseConstant: numberOf('diffuseConstant', 1)
      };
      case 'SVGFESpecularLightingElement': return {
        ...oneInputMembers(),
        ...kernelUnitLengthMembers(),
        get_surfaceScale: numberOf('surfaceScale', 1),
        get_specularConstant: numberOf('specularConstant', 1),
        get_specularExponent: numberOf('specularExponent', 1)
      };
      case 'SVGFEDistantLightElement': return { get_azimuth: numberOf('azimuth'), get_elevation: numberOf('elevation') };
      case 'SVGFEPointLightElement': return lightPointMembers();
      case 'SVGFESpotLightElement': return {
        ...lightPointMembers(),
        get_pointsAtX: numberOf('pointsAtX'),
        get_pointsAtY: numberOf('pointsAtY'),
        get_pointsAtZ: numberOf('pointsAtZ'),
        get_specularExponent: numberOf('specularExponent', 1),
        get_limitingConeAngle: numberOf('limitingConeAngle')
      };
      case 'SVGFEDisplacementMapElement': return {
        ...twoInputMembers(),
        get_scale: numberOf('scale'),
        get_xChannelSelector: enumerationOf('xChannelSelector', CHANNELS, ALPHA),
        get_yChannelSelector: enumerationOf('yChannelSelector', CHANNELS, ALPHA)
      };
      case 'SVGFEDropShadowElement': return { ...oneInputMembers(), ...offsetMembers(2), ...stdDeviationMembers(2) };
      case 'SVGFEGaussianBlurElement': return {
        ...oneInputMembers(),
        ...stdDeviationMembers(0),
        get_edgeMode: enumerationOf('edgeMode', EDGE_MODES, NONE)
      };
      case 'SVGFEImageElement': return {
        ...filterPrimitiveMembers(),
        ...uriReferenceMembers(),
        ...aspectRatioMembers(),
        get_crossOrigin: svgAnimatedStringOf('crossOrigin', 'crossorigin')
      };
      case 'SVGFEMorphologyElement': return {
        ...oneInputMembers(),
        get_operator: enumerationOf('operator', ['erode', 'dilate']),
        get_radiusX: numberOfPair('radius', X),
        get_radiusY: numberOfPair('radius', Y)
      };
      case 'SVGFEOffsetElement': return { ...oneInputMembers(), ...offsetMembers(0) };
      case 'SVGFETurbulenceElement': return {
        ...filterPrimitiveMembers(),
        get_baseFrequencyX: numberOfPair('baseFrequency', X),
        get_baseFrequencyY: numberOfPair('baseFrequency', Y),
        get_numOctaves: svgValueOf('numOctaves', (v, el) => v.integerOf(el, 'numOctaves', 1)),
        get_seed: numberOf('seed'),
        get_stitchTiles: enumerationOf('stitchTiles', ['stitch', 'noStitch'], 2),
        get_type: enumerationOf('type', ['fractalNoise', 'turbulence'], 2)
      };
      case 'SVGFEFloodElement':
      case 'SVGFEMergeElement': return filterPrimitiveMembers();
      case 'SVGFEComponentTransferElement':
      case 'SVGFETileElement': return oneInputMembers();
      case 'SVGFEMergeNodeElement': return inputMember();
    }
    return undefined;
  };
}
