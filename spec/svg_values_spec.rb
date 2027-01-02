# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# The values of the SVG DOM an attribute has one of (SVG 2 §4.5, §4.6): `rect.width.baseVal`, `svg.viewBox.baseVal`, a
# marker's `orientType` and `orientAngle`, an enumeration, a filter primitive's numbers. What Chrome 159 and Firefox 162 both
# answer, but where an example says which of the two parts from the text (measured 2026-12-25).
RSpec.describe 'SVG DOM values' do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><body><svg width="200" height="100" style="font-size: 20px"></svg>
      <script>
        const S = document.querySelector('svg');
        const make = (tag, attrs = {}) => {
          const e = document.createElementNS('http://www.w3.org/2000/svg', tag);
          for (const k in attrs) e.setAttribute(k, attrs[k]);
          return e;
        };
        const add = (tag, attrs) => S.appendChild(make(tag, attrs));
        const name = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
        const round = (n) => +n.toFixed(3);
        const length = (l) => [l.valueAsString, l.unitType, round(l.valueInSpecifiedUnits), round(l.value)];
        const angle = (a) => [a.valueAsString, a.unitType, round(a.valueInSpecifiedUnits), round(a.value)];
        const box = (r) => [r.x, r.y, r.width, r.height];
      </script>
    HTML
  }

  before do
    session.visit '/'
  end

  # …a third as a `float` has it.
  let(:third) { [1.0 / 3].pack('e').unpack1('e') }

  def js(body)
    session.evaluate_script("(() => { #{body} })()")
  end

  describe 'a length' do
    it 'reads in each unit, a percentage along its axis' do
      expect(js(<<~JS)).to eq([['5', 1, 5, 5], ['10%', 2, 10, 20], ['10%', 2, 10, 10], ['10%', 2, 10, 15.811], ['2em', 3, 2, 40], ['1in', 8, 1, 96], ['10vw', 0, 10, 102.4]])
        const r = add('rect', {x: ' 5 ', width: '10%', height: '10%', rx: '2EM', ry: '1in', y: '10vw'});
        return [r.x, r.width, r.height, add('circle', {r: '10%'}).r, r.rx, r.ry, r.y].map((l) => length(l.baseVal));
      JS
    end

    it 'writes the attribute, and follows it' do
      expect(js(<<~JS)).to eq([[true, true, false], '7', '7em', '140em', '50px', ['25%', 2, 25, 50], '3cm', 9, 'NotSupportedError', 'SyntaxError', 'TypeError'])
        const r = add('rect', {width: '5'}), l = r.width.baseVal, out = [];
        const text = () => out.push(r.getAttribute('width'));
        out.push([r.width === r.width, l === r.width.baseVal, l === r.width.animVal]);
        l.value = 7; text();
        l.valueAsString = '7em'; text();
        l.valueInSpecifiedUnits = 140; text();
        l.newValueSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_PX, 50); text();
        l.convertToSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_PERCENTAGE);
        out.push(length(l));
        l.newValueSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_CM, 3); text();
        r.setAttribute('width', '9');
        out.push(l.value, name(() => l.newValueSpecifiedUnits(0, 1)), name(() => { l.valueAsString = '5 px'; }), name(() => { l.value = NaN; }));
        return out;
      JS
    end

    it 'has the initial value of its attribute where that says none' do
      expect(js(<<~JS)).to eq([%w[0 0 0 0], %w[0 0 100% 100%], %w[-10% -10% 120% 120%], %w[0% 0% 100% 100%], %w[0% 0% 100% 0%], %w[50% 50% 50% 50% 50% 0%], %w[0 0 3 3]])
        const texts = (tag, ...members) => members.map((m) => make(tag)[m].baseVal.valueAsString);
        const boxes = ['x', 'y', 'width', 'height'];
        return [texts('rect', ...boxes), texts('svg', ...boxes), texts('filter', ...boxes), texts('feFlood', ...boxes),
                texts('linearGradient', 'x1', 'y1', 'x2', 'y2'), texts('radialGradient', 'cx', 'cy', 'r', 'fx', 'fy', 'fr'),
                texts('marker', 'refX', 'refY', 'markerWidth', 'markerHeight')];
      JS
    end

    # (…where the attribute's is ignored as the error it is, Firefox's and the spec's; a percentage is of an outer `<svg>` too)
    # (…an outer one's natural size, which its view box's ratio has go by the other)
    it "has an `<svg>`'s width or height that a script sets negative, or that is 0, of a length of 0 beside its `viewBox`" do
      expect(js(<<~JS)).to eq([['40x20', '50x25', '0x0', '60x30', '60x20', '40x20'], %w[0x20 50x0 0x0 0x30 0x20 40x20]])
        const size = (style, axes, set) => {
          const [width, height] = ['width', 'height'].map((axis, i) => axes.includes(axis) && set === 0 ? 0 : [50, 20][i]);
          document.body.innerHTML = `<svg width="${width}" height="${height}" viewBox="0 0 2 1" style="${style}"></svg>`;
          const e = document.body.firstChild;
          if (set < 0) axes.forEach((axis) => { e[axis].baseVal.value = set; });
          const box = e.getBoundingClientRect();
          return `${box.width}x${box.height}`;
        };
        return [-7, 0].map((set) => [
          size('', ['width'], set), size('', ['height'], set), size('', ['width', 'height'], set),
          size('height: 30px', ['width'], set), size('aspect-ratio: 3 / 1', ['width'], set), size('width: auto', ['width'], set)
        ]);
      JS
    end

    # (…its inline size what it goes by, its height in a vertical writing mode: Chrome, Firefox)
    it "sizes an `<svg>` of a dimension of 0 by its `viewBox` along its lines" do
      expect(js(<<~JS)).to eq([%w[0x0 40x20], %w[80x40 0x0]])
        return ['horizontal-tb', 'vertical-rl'].map((mode) => ['width="0" height="40"', 'width="40" height="0"'].map((size) => {
          document.body.innerHTML = `<svg ${size} viewBox="0 0 20 10" style="width: auto; height: auto; writing-mode: ${mode}"></svg>`;
          const box = document.body.firstChild.getBoundingClientRect();
          return `${box.width}x${box.height}`;
        }));
      JS
    end

    it "gives an `<svg>` and a `<use>` no size where a script sets a negative one" do
      expect(js(<<~JS)).to eq([[0, 20], [50, 0], [0, 20], [300, 20], [300, 20], [300, 20], [9, 20], [0, 0], [0, 0], [0, 0]])
        const root = (markup) => { document.body.innerHTML = markup; return document.body.firstChild; };
        const svg = (width) => root(`<svg width="${width}" height="20"></svg>`);
        const size = (e) => { const { width, height } = e.getBoundingClientRect(); return [width, height]; };
        const out = [], set = (e, name, number) => { e[name].baseVal.valueInSpecifiedUnits = number; return e; };
        out.push(size(set(svg('50'), 'width', -7)), size(set(svg('50'), 'height', -7)));
        const s = set(svg('5em'), 'width', -7);
        s.setAttribute('class', 'c');
        out.push(size(s), size(s.parentNode.appendChild(s.cloneNode())), size(set(svg('50%'), 'width', -7)), size(svg('-7')));
        s.setAttribute('width', '9');
        document.body.append(s);
        out.push(size(s));
        for (const inner of ['<svg width="50" height="20"><rect width="100%" height="100%"/></svg>', '<svg width="50%" height="20"><rect width="100%" height="100%"/></svg>',
                             '<use width="50" height="20" href="#y"/><symbol id="y"><rect width="100%" height="100%"/></symbol>']) {
          const { width, height } = set(root(`<svg>${inner}</svg>`).firstChild, 'width', -7).getBBox();
          out.push([width, height]);
        }
        return out;
      JS
    end

    # (…Firefox's and the spec's: Chrome keeps a negative one. One a script sets both keep, where SVG 2 §4.3.7 has "the
    # reflecting object is synchronized accordingly", to the initial value, but for one set as a string, where they part)
    it 'takes no attribute that is not of its grammar, nor a negative size, but the number it is set to' do
      expect(js(<<~JS)).to eq([['0', '0', '0', '0', '0', '0'], ['0', '-5'], ['-5', -5, '-5'], ['-20px', '-20px'], ['-3', 0, -3]])
        const texts = ['5,', '5;6', '5.', '5 px', '1e39', 'auto'].map((width) => make('rect', {width}).width.baseVal.valueAsString);
        const negative = make('rect', {x: '-5', width: '-5'}), set = make('rect', {width: '20'}), unit = make('circle', {r: '20'}), text = make('rect', {width: '20'});
        text.x.baseVal.valueAsString = text.width.baseVal.valueAsString = '-3';
        set.width.baseVal.value = -5;
        unit.r.baseVal.newValueSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_PX, -20);
        return [texts, [negative.width.baseVal.valueAsString, negative.x.baseVal.valueAsString],
                [set.getAttribute('width'), set.width.baseVal.value, set.width.animVal.valueAsString],
                [unit.getAttribute('r'), unit.r.baseVal.valueAsString], [text.getAttribute('width'), text.width.baseVal.value, text.x.baseVal.value]];
      JS
    end

    # (…Chrome's and CSS Values', but that Chrome drops a percentage beside a length: Firefox takes none)
    it 'may be a math function' do
      expect(js(<<~JS)).to eq([[0, 3.4028234663852886e+38], ['calc(50% + 10px)', 0, 0, 110], ['min(1em, 5px)', 0, 0, 5], ['0', 1, 0, 0], ['0', 1, 0, 0], '30', ['calc(2em)', 0, 0, 40], ['2em', 3, 2, 40], ['110', '110 3']])
        const of = (width) => add('rect', {width}).width.baseVal, r = add('rect', {width: 'calc(50% + 10px)'}), l = r.width.baseVal, out = [];
        out.push(['calc(NaN * 1px)', 'calc(infinity * 1em)'].map((width) => of(width).value));
        out.push(length(l), length(of('min(1em, 5px)')), length(of('calc(1px + 2deg)')), length(of('var(--x)')));
        l.value = 30;
        out.push(r.getAttribute('width'));
        l.valueAsString = 'calc(2em)';
        out.push(length(l));
        l.convertToSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_EMS);
        out.push(length(l));
        // (…a copy of it in a list, whose lengths are none, its user units)
        const text = add('text', {x: '3'}), copy = text.x.baseVal.insertItemBefore(of('calc(50% + 10px)'), 0);
        out.push([copy.valueAsString, text.getAttribute('x')]);
        return out;
      JS
    end

    # (…Chrome's: Firefox takes a percentage or an em of nothing for one all the same)
    it 'is of no size with nothing to be relative to, and of none in no document' do
      expect(js(<<~JS)).to eq([0, 0, 32, 'NotSupportedError', 'NotSupportedError', 96, '0%'])
        const hidden = document.body.appendChild(document.createElement('div'));
        hidden.style.display = 'none';
        const r = hidden.appendChild(make('svg', {width: 100, height: 100})).appendChild(make('rect', {width: '50%'}));
        const em = r.parentNode.appendChild(make('rect', {width: '2em'}));
        const lone = document.body.appendChild(make('rect', {width: '50%'}));
        const out = [r.width.baseVal.value, lone.width.baseVal.value, em.width.baseVal.value, name(() => make('rect', {width: '50%'}).width.baseVal.value),
                     name(() => make('rect', {width: '2em'}).width.baseVal.value), make('rect', {width: '1in'}).width.baseVal.value];
        r.width.baseVal.value = 5;
        return [...out, r.getAttribute('width')];
      JS
    end

    # (…an outer `<svg>`'s own with a `viewBox` Chrome's: Firefox takes a percentage of that)
    it 'is a percentage of the viewport its element is in' do
      expect(js(<<~JS)).to eq([24, 10, 50, 100, 24])
        const outer = document.body.appendChild(make('svg', {viewBox: '0 0 20 20'}));
        outer.style.cssText = 'width: 24px; height: 24px';
        const inner = outer.appendChild(make('svg', {width: '50%', viewBox: '0 0 100 200'}));
        const of = (parent, tag, attrs) => parent.appendChild(make(tag, attrs)), half = {width: '50%', height: '50%'};
        const rect = of(inner, 'rect', half);
        return [outer.width.baseVal.value, inner.width.baseVal.value, rect.width.baseVal.value, rect.height.baseVal.value,
                of(outer, 'filter').width.baseVal.value];
      JS
    end

    # (…the spec's and Chrome's, Firefox's being 0 — which both have for one taken off, or that is no length: Chrome keeps a
    # negative one)
    it 'is a text\'s advance of a `textLength` there never was, and 0 of one that is gone or invalid' do
      expect(js(<<~JS)).to eq([true, true, '50', 0, 0, 0])
        const t = add('text'), l = t.textLength.baseVal, same = () => round(l.value) === round(t.getComputedTextLength()) && l.value > 0;
        t.textContent = 'hello';
        const out = [same()];
        t.textContent = 'hello, world';
        out.push(same());
        l.value = 50;
        out.push(t.getAttribute('textLength'));
        for (const text of ['abc', '-5', null]) {
          text === null ? t.removeAttribute('textLength') : t.setAttribute('textLength', text);
          out.push(l.value);
        }
        return out;
      JS
      # (…whether or not a script has asked for it before)
      expect(js(<<~JS)).to eq([0, 0, true])
        const given = add('text', {textLength: '50'}), copy = given.cloneNode(true), never = add('text');
        given.after(copy);
        return [given, copy, never].map((t) => {
          t.textContent = 'hello';
          t.removeAttribute('textLength');
          const { value } = t.textLength.baseVal;
          return t === never ? value > 0 : value;
        });
      JS
    end
  end

  it 'refuses a change to the animated value' do
    expect(js(<<~JS)).to eq([*['NoModificationAllowedError'] * 5, '5', 5, 5])
      const s = make('svg', {viewBox: '0 0 1 1', width: '5'}), m = make('marker');
      const out = [name(() => { s.width.animVal.value = 1; }), name(() => s.width.animVal.convertToSpecifiedUnits(0)), name(() => { s.viewBox.animVal.x = 1; }),
                   name(() => { s.preserveAspectRatio.animVal.align = 0; }), name(() => m.orientAngle.animVal.newValueSpecifiedUnits(0, 1))];
      // (…a primitive's no setter at all)
      const g = make('path', {pathLength: '5'});
      g.pathLength.animVal = 9;
      return [...out, s.getAttribute('width'), s.width.animVal.value, g.pathLength.animVal];
    JS
  end

  it 'reads and sets a view box' do
    expect(js(<<~JS)).to eq([[0, 0, 0, 0], [1, 2, 30, 40], '1 2 30 5.5', true, [9, 9, 9, 9], [0, 0, 0, 0], [0, 0, 0, 0], 'TypeError', [0, 0, 7, 0], '0 0 7 0'])
      const s = make('svg'), b = s.viewBox.baseVal, out = [box(b)];
      s.setAttribute('viewBox', '1,2 30 40');
      out.push(box(b));
      b.height = 5.5;
      out.push(s.getAttribute('viewBox'), b === s.viewBox.baseVal);
      s.setAttribute('viewBox', '9 9 9 9'); out.push(box(s.viewBox.animVal));
      s.setAttribute('viewBox', '1 2 -3 4'); out.push(box(b));
      s.setAttribute('viewBox', '1 2 3'); out.push(box(b), name(() => { b.x = Infinity; }));
      b.width = 7;
      return [...out, box(b), s.getAttribute('viewBox')];
    JS
  end

  it 'reads and sets an aspect ratio' do
    expect(js(<<~JS)).to eq([[6, 1], [2, 2], [1, 2], [6, 1], 'xMaxYMax meet', 'none slice', 'TypeError', 'TypeError'])
      const s = make('svg'), p = s.preserveAspectRatio.baseVal, read = () => [p.align, p.meetOrSlice], out = [read()];
      for (const text of [' xMinYMin  slice ', 'none slice', 'xminymin']) {
        s.setAttribute('preserveAspectRatio', text);
        out.push(read());
      }
      p.align = SVGPreserveAspectRatio.SVG_PRESERVEASPECTRATIO_XMAXYMAX;
      out.push(s.getAttribute('preserveAspectRatio'));
      p.align = SVGPreserveAspectRatio.SVG_PRESERVEASPECTRATIO_NONE;
      p.meetOrSlice = SVGPreserveAspectRatio.SVG_MEETORSLICE_SLICE;
      out.push(s.getAttribute('preserveAspectRatio'), name(() => { p.align = 0; }), name(() => { p.meetOrSlice = 3; }));
      return out;
    JS
  end

  it 'reads and sets a marker\'s orient as a type and an angle' do
    expect(js(<<~JS)).to eq([
      const m = make('marker'), a = m.orientAngle.baseVal, type = m.orientType, out = [];
      const read = () => out.push([type.baseVal, ...angle(a)]);
      const text = () => out.push(m.getAttribute('orient'));
      read();
      for (const orient of ['auto', 'auto-start-reverse', '10DEG', '100grad', '0.5turn', ' auto ']) {
        m.setAttribute('orient', orient);
        read();
      }
      m.setOrientToAuto(); text();
      type.baseVal = SVGMarkerElement.SVG_MARKER_ORIENT_ANGLE; text();
      type.baseVal = 3; text();
      const own = S.createSVGAngle();
      own.newValueSpecifiedUnits(SVGAngle.SVG_ANGLETYPE_DEG, 90);
      m.setOrientToAngle(own); text();
      own.value = 5;
      out.push(a.value);
      a.convertToSpecifiedUnits(SVGAngle.SVG_ANGLETYPE_GRAD); text();
      out.push(name(() => { type.baseVal = 0; }), name(() => { a.valueAsString = '10px'; }), name(() => a.convertToSpecifiedUnits(5)), name(() => m.setOrientToAngle({})));
      return out;
    JS
      [2, '0', 1, 0, 0], [1, '0', 1, 0, 0], [3, '0', 1, 0, 0], [2, '10deg', 2, 10, 10], [2, '100grad', 4, 100, 90], [2, '0.5turn', 0, 0.5, 180],
      [2, '0', 1, 0, 0], 'auto', '0', 'auto-start-reverse', '90deg', 90, '100grad', 'TypeError', 'SyntaxError', 'NotSupportedError', 'TypeError'
    ])
  end

  it 'reads and sets enumerations' do
    expect(js(<<~JS)).to eq([[2, 1, 2, 2, 4, 2, 1], [1, 7, 11, 2], 'userSpaceOnUse', 2, 'TypeError', 'TypeError', 'userSpaceOnUse'])
      const initial = [['linearGradient', 'gradientUnits'], ['linearGradient', 'spreadMethod'], ['marker', 'markerUnits'], ['feTurbulence', 'type'],
                       ['feDisplacementMap', 'xChannelSelector'], ['textPath', 'spacing'], ['textPath', 'side']].map(([tag, m]) => make(tag)[m].baseVal);
      const read = [['linearGradient', 'spreadMethod', 'PAD'], ['feComposite', 'operator', 'lighter'], ['feBlend', 'mode', 'difference'],
                    ['textPath', 'side', 'right']].map(([tag, m, v]) => make(tag, {[m]: v})[m].baseVal);
      const g = make('linearGradient'), units = g.gradientUnits;
      units.baseVal = SVGUnitTypes.SVG_UNIT_TYPE_USERSPACEONUSE;
      const out = [initial, read, g.getAttribute('gradientUnits')];
      units.baseVal = 65538;
      out.push(units.animVal, name(() => { units.baseVal = 0; }), name(() => { units.baseVal = 3; }));
      units.baseVal = 1;
      return [...out, g.getAttribute('gradientUnits')];
    JS
  end

  it 'reads and sets numbers, integers and booleans' do
    expect(js(<<~JS)).to eq([0.5, 0, 0.25, '0.1', [1, 1], [3, 1], [2147483647, 1], '1234567', [false, true, false], 'false', 'TypeError'])
      const offset = (offset) => make('stop', {offset}).offset.baseVal, stop = make('stop'), out = [offset('50%'), offset('5px'), offset('.25')];
      stop.offset.baseVal = 0.1;
      out.push(stop.getAttribute('offset'), [make('feFuncR').slope.baseVal, make('feConvolveMatrix').divisor.baseVal]);
      const octaves = (numOctaves) => make('feTurbulence', {numOctaves}).numOctaves.baseVal;
      out.push([octaves('3'), octaves('3.5')], [octaves('99999999999'), octaves('1e1')]);
      const turbulence = make('feTurbulence');
      turbulence.numOctaves.baseVal = 1234567;
      out.push(turbulence.getAttribute('numOctaves'));
      const alpha = (preserveAlpha) => make('feConvolveMatrix', {preserveAlpha}).preserveAlpha.baseVal, c = make('feConvolveMatrix');
      out.push([alpha('TRUE'), alpha('true'), alpha('')]);
      c.preserveAlpha.baseVal = false;
      return [...out, c.getAttribute('preserveAlpha'), name(() => { stop.offset.baseVal = NaN; })];
    JS
  end

  it 'reads and sets the two numbers of an attribute' do
    expect(js(<<~JS)).to eq([[5, 5], [1, 2], '1 7', '7', '3', '1 4', [2, 2], [3, 3], [3, 3], '-2 4', [-2, 4]])
      const b = make('feGaussianBlur', {stdDeviation: '5'}), blur = () => [b.stdDeviationX.baseVal, b.stdDeviationY.baseVal], out = [blur()];
      const text = () => out.push(b.getAttribute('stdDeviation'));
      b.setAttribute('stdDeviation', '1, 2'); out.push(blur());
      b.stdDeviationY.baseVal = 7; text();
      // (…written once where the two are one: both engines')
      b.stdDeviationX.baseVal = 7; text();
      b.setStdDeviation(3, 3); text();
      b.setStdDeviation(1, 4); text();
      const shadow = make('feDropShadow');
      out.push([shadow.stdDeviationX.baseVal, shadow.dx.baseVal]);
      const orders = (c) => [c.orderX.baseVal, c.orderY.baseVal], c = make('feConvolveMatrix');
      out.push(orders(make('feConvolveMatrix', {order: '0 5'})), orders(c));
      c.orderX.baseVal = -2;
      c.orderY.baseVal = 4;
      return [...out, c.getAttribute('order'), orders(c)];
    JS
  end

  it 'keeps the numbers a method sets, to the precision of a float' do
    expect(js(<<~JS)).to eq([third, 16_777_216, '0.333333 1.67772e+07', third, '0.333333'])
      const b = make('feGaussianBlur'), m = make('marker'), a = S.createSVGAngle();
      b.setStdDeviation(1 / 3, 16777217);
      a.value = 1 / 3;
      m.setOrientToAngle(a);
      return [b.stdDeviationX.baseVal, b.stdDeviationY.baseVal, b.getAttribute('stdDeviation'), m.orientAngle.baseVal.value, m.getAttribute('orient')];
    JS
  end

  # The greatest `float`, as Chrome clamps one to a limit of its own; Firefox throws, or writes `Infinitydeg`.
  it 'writes no value past the range of a number' do
    expect(js(<<~JS)).to eq(['3.40282e+38px', true, '3.40282e+38deg', true])
      const l = make('rect', {width: '3e38cm'}).width.baseVal, a = make('marker', {orient: '3e38rad'}).orientAngle.baseVal;
      l.convertToSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_PX);
      a.convertToSpecifiedUnits(SVGAngle.SVG_ANGLETYPE_DEG);
      return [l.valueAsString, Number.isFinite(l.value), a.valueAsString, Number.isFinite(a.value)];
    JS
  end

  it 'answers every member of every element' do
    expect(js(<<~JS)).to eq([[], 'a', 1, '#f'])
      const failed = [];
      for (const name of Object.getOwnPropertyNames(window).filter((n) => /^SVG.+Element$/.test(n))) {
        const { prototype } = window[name];
        const of = name.slice(3, -7), tag = of.startsWith('FE') ? 'fe' + of.slice(2) : of[0].toLowerCase() + of.slice(1);
        const element = [tag, of.toLowerCase(), tag + 'R'].map((t) => make(t)).find((e) => e instanceof window[name]) ?? make('path');
        if (!(element instanceof window[name])) continue;
        for (const [member, { get }] of Object.entries(Object.getOwnPropertyDescriptors(prototype))) {
          try { if (get) get.call(element); } catch (e) { failed.push(`${name}.${member}: ${e.message}`); }
        }
      }
      return [failed, make('feImage', {crossorigin: 'a'}).crossOrigin.baseVal, make('clipPath', {transform: 'scale(2)'}).transform.baseVal.length,
        make('filter', {href: '#f'}).href.baseVal];
    JS
  end

  it 'lays the page out for a percentage alone', engine_global: true do
    expect(js(<<~JS)).to eq([0, 0, 0, 1])
      const r = add('rect'), passes = () => RustyRacer.steps.layoutPasses();
      return ['5px', '2em', '10vw', '10%'].map((width) => {
        r.setAttribute('width', width);
        const before = passes();
        r.width.baseVal.value;
        return passes() - before;
      });
    JS
  end

  it 'has no value for a relative length of no element, and a view box as it is now' do
    expect(js(<<~JS)).to eq(['NotSupportedError', 'NotSupportedError', [5, 6, 7, 8]])
      const l = S.createSVGLength(), svg = make('svg', {viewBox: '1 2 3 4'}), b = svg.viewBox.baseVal, out = [];
      for (const text of ['2vw', '2em']) {
        l.valueAsString = text;
        out.push(name(() => l.value));
      }
      svg.setAttribute('viewBox', '5 6 7 8');
      return [...out, box(b)];
    JS
  end

  # Interfaces of their own, SVG 1.1's, where SVG 2 §4.7 has them aliases of DOMPoint, DOMRect and DOMMatrix: Chrome 159 and
  # Firefox 162. A matrix's numbers are doubles (Chrome's; Firefox's are floats), and what one is multiplied by any
  # DOMMatrix2DInit (Firefox's and SVG 2's; Chrome takes an SVGMatrix alone).
  it 'has points, rects and matrices of interfaces no page makes or clones' do
    expect(js(<<~JS)).to eq([[true, 'TypeError', '[object SVGPoint]', false, 'DataCloneError', '{}']].cycle.first(3).each_with_index.map {|(own, error, _, dom, clone, json), i| [own, error, "[object SVG#{%w[Point Rect Matrix][i]}]", dom, clone, json] })
      return [['Point', S.createSVGPoint()], ['Rect', make('svg', {viewBox: '1 2 3 4'}).viewBox.baseVal], ['Matrix', S.createSVGMatrix()]].map(([kind, value]) => {
        const Own = window['SVG' + kind], Dom = window['DOM' + kind];
        return [value instanceof Own, name(() => new Own()), Object.prototype.toString.call(value), Own === Dom || value instanceof Dom,
                name(() => structuredClone(value)), JSON.stringify(value)];
      });
    JS
  end

  it 'reckons with matrices and points' do
    expect(js(<<~JS)).to eq([
      const entries = (m) => ['a', 'b', 'c', 'd', 'e', 'f'].map((k) => +m[k].toFixed(3));
      const m = Object.assign(S.createSVGMatrix(), {a: 1.1, b: 0.2, c: 0.3, d: 1.4, e: 5, f: 6}), p = Object.assign(S.createSVGPoint(), {x: 1, y: 2});
      const moved = p.matrixTransform(m), flat = S.createSVGMatrix();
      flat.a = 0;
      return [m.scale(2), m.scaleNonUniform(2, 3), m.translate(2, 3), m.rotate(30), m.rotateFromVector(1, 2), m.flipX(), m.flipY(), m.skewX(10), m.skewY(10), m.inverse(), m.multiply(m)].map(entries).concat([
        [+moved.x.toFixed(3), +moved.y.toFixed(3), moved instanceof SVGPoint], p.matrixTransform({e: 5}).x,
        name(() => flat.inverse()), name(() => m.rotateFromVector(0, 0)), name(() => { m.a = NaN; }), name(() => { p.x = Infinity; }), entries(m)
      ]);
    JS
      [2.2, 0.4, 0.6, 2.8, 5, 6], [2.2, 0.4, 0.9, 4.2, 5, 6], [1.1, 0.2, 0.3, 1.4, 8.1, 10.6], [1.103, 0.873, -0.29, 1.112, 5, 6],
      [0.76, 1.342, -0.85, 0.447, 5, 6], [-1.1, -0.2, 0.3, 1.4, 5, 6], [1.1, 0.2, -0.3, -1.4, 5, 6], [1.1, 0.2, 0.494, 1.435, 5, 6],
      [1.153, 0.447, 0.3, 1.4, 5, 6], [0.946, -0.135, -0.203, 0.743, -3.514, -3.784], [1.27, 0.5, 0.75, 2.02, 12.3, 15.4],
      [6.7, 9, true], 6, 'InvalidStateError', 'InvalidAccessError', 'TypeError', 'TypeError', [1.1, 0.2, 0.3, 1.4, 5, 6]
    ])
  end

  it 'reads as it does under a page that changes the prototype of objects' do
    expect(js(<<~JS)).to eq([5, 3, 4])
      Object.prototype.primitive = 77;
      Object.prototype[2] = 'x';
      const got = [make('rect', {width: '5px'}).width.baseVal.value, make('svg', {viewBox: '1 2 3 4'}).viewBox.baseVal.width,
        make('polygon', {points: '4 5'}).points.getItem(0).x];
      delete Object.prototype.primitive;
      delete Object.prototype[2];
      return got;
    JS
  end

  # Where both engines depart from the text.
  # (…of more digits than are written)
  it 'writes a value that differs from the one the attribute has, though it would be written alike' do
    expect(js(<<~JS)).to eq([['123457', 123457], ['123457,0 1,1', 123456], ['translate(123457)', 123457], ['1', 1]])
      const r = add('rect', {width: '123456.789', height: 1}), p = add('polygon', {points: '123456.7 0 1 1'}), g = add('g', {transform: 'translate(123456.7 0)'}), near = add('rect', {width: '1.0000004', height: 1});
      r.width.baseVal.value = 123457;
      p.points[0].x = 123457;
      g.transform.baseVal[0].setTranslate(123457, 0);
      near.width.baseVal.value = 1;
      return [[r.getAttribute('width'), r.getBBox().width], [p.getAttribute('points'), p.getBBox().width], [g.getAttribute('transform'), g.getCTM().e], [near.getAttribute('width'), near.cloneNode().width.baseVal.value]];
    JS
  end

  it 'keeps the unit of a value set, an angle that is one, and takes `auto` for one' do
    expect(js(<<~JS)).to eq(['2.5em', '1grad', '10deg', 'auto', 1, ['width'], %w[left right]])
      const r = add('rect', {width: '1em'}), m = make('marker', {orient: '100grad'}), a = m.orientAngle.baseVal;
      r.width.baseVal.value = 50;
      a.value = 0.9;
      const out = [r.getAttribute('width'), m.getAttribute('orient')];
      m.setAttribute('orient', '10deg');
      m.orientType.baseVal = SVGMarkerElement.SVG_MARKER_ORIENT_ANGLE;
      out.push(m.getAttribute('orient'));
      a.valueAsString = 'auto';
      out.push(m.getAttribute('orient'), m.orientType.baseVal);
      // (…a value set to what it is no mutation)
      const seen = new MutationObserver(() => {});
      seen.observe(r, {attributes: true});
      r.width.baseVal.value = 60;
      r.width.baseVal.value = 60;
      const p = make('polygon', {points: '1,2'}), none = make('polygon', {points: 'x'});
      seen.observe(p, {attributes: true});
      seen.observe(none, {attributes: true});
      p.points.getItem(0).x = 1;
      none.points.clear();
      out.push(seen.takeRecords().map((record) => record.attributeName));
      const path = make('textPath'), sides = [SVGTextPathElement.TEXTPATH_SIDETYPE_LEFT, SVGTextPathElement.TEXTPATH_SIDETYPE_RIGHT];
      return [...out, sides.map((side) => { path.side.baseVal = side; return path.getAttribute('side'); })];
    JS
  end

  # (…the attribute keeps its spelling, as Firefox has it, where Chrome writes its own with no mutation told; where it had
  # none of the value, or a bad one, SVG 2's text has it written, as Firefox does and Chrome does with no mutation told)
  it 'leaves an attribute as it is spelled where its value is set to what it is' do
    expect(js(<<~JS)).to eq([[]] * 11 + [['matrix(1, 0, 0, 1, 1, 2)'], ['0'], ['0'], ['0 0 0 0']])
      const zero = (e) => { e.width.baseVal.value = 0; };
      return [
        ['rect', {width: ' 5.0 '}, (e) => { e.width.baseVal.value = 5; }], ['rect', {width: '5.0PX'}, (e) => { e.width.baseVal.valueAsString = '5px'; }],
        ['stop', {offset: '50%'}, (e) => { e.offset.baseVal = 0.5; }], ['feTurbulence', {numOctaves: '+3'}, (e) => { e.numOctaves.baseVal = 3; }],
        ['svg', {viewBox: '0, 0,10 10'}, (e) => { e.viewBox.baseVal.x = 0; }], ['svg', {preserveAspectRatio: 'xMidYMid'}, (e) => { e.preserveAspectRatio.baseVal.align = 6; }],
        ['polygon', {points: '1 2 3 4'}, (e) => { e.points[0].x = 1; }], ['g', {transform: 'translate(1,2)'}, (e) => e.transform.baseVal[0].setTranslate(1, 2)],
        ['text', {x: '1,2'}, (e) => { e.x.baseVal[0].value = 1; }], ['marker', {orient: '45.0'}, (e) => { e.orientAngle.baseVal.value = 45; }],
        ['feGaussianBlur', {stdDeviation: '3,3'}, (e) => { e.setStdDeviation(3, 3); }],
        ['g', {transform: 'translate(1,2)'}, (e) => { e.transform.baseVal[0].matrix.e = 1; }], ['rect', {width: 'bad'}, zero], ['rect', {}, zero],
        ['svg', {viewBox: '1 2'}, (e) => { e.viewBox.baseVal.x = 0; }]
      ].map(([tag, attrs, change]) => {
        const e = make(tag, attrs), seen = new MutationObserver(() => {});
        seen.observe(e, {attributes: true});
        change(e);
        return seen.takeRecords().map((record) => e.getAttribute(record.attributeName));
      });
    JS
  end

  it 'makes an angle of an `auto` one a marker is set to' do
    expect(js(<<~JS)).to eq(['0', 2])
      const m = make('marker', {orient: 'auto'});
      m.setOrientToAngle(m.orientAngle.baseVal);
      return [m.getAttribute('orient'), m.orientType.baseVal];
    JS
  end

  it 'makes a value of the realm its element is of' do
    expect(js(<<~JS)).to eq([true, true, 5, true])
      const frame = document.body.appendChild(document.createElement('iframe')), theirs = frame.contentWindow;
      const r = frame.contentDocument.createElementNS('http://www.w3.org/2000/svg', 'rect');
      r.setAttribute('width', '5');
      document.body.appendChild(r);
      const width = Object.getOwnPropertyDescriptor(SVGRectElement.prototype, 'width').get.call(r);
      const m = frame.contentDocument.createElementNS('http://www.w3.org/2000/svg', 'marker');
      SVGMarkerElement.prototype.setOrientToAuto.call(m);
      return [width instanceof theirs.SVGAnimatedLength, width === r.width, width.baseVal.value, m.orientAngle.baseVal instanceof theirs.SVGAngle];
    JS
  end

  it 'draws nothing of points that begin with a comma' do
    session.execute_script(<<~JS)
      document.body.innerHTML = '<svg><polygon id=pg points=",0,0 10,0 10,10"/><polyline id=pl points=" 0,0 10,0 10,10"/></svg>';
    JS
    expect(session.evaluate_script('[pg, pl].map((e) => e.getBBox().width)')).to eq([0, 10])
  end
end
