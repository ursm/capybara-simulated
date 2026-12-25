# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The list values of the SVG DOM (SVG 2 §4.5.4): `points`, `transform.baseVal`, a text's `x` and `rotate`, the tokens of
# `requiredExtensions` and `systemLanguage`. What Chrome 159 and Firefox 162 both answer, but where the two part — an
# item's identity, what a cleared list leaves its attribute, what is between two numbers written — SVG 2's text, which
# is Firefox's (measured 2026-12-25).
RSpec.describe 'SVG DOM lists' do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><body><svg width="200" height="100" style="font-size: 20px"></svg>
      <script>
        const S = document.querySelector('svg');
        const add = (tag, attrs = {}) => {
          const e = document.createElementNS('http://www.w3.org/2000/svg', tag);
          for (const k in attrs) e.setAttribute(k, attrs[k]);
          return S.appendChild(e);
        };
        const point = (x, y) => Object.assign(S.createSVGPoint(), {x, y});
        const xy = (list) => Array.from(list, (p) => [p.x, p.y]);
        const name = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
        const round = (n) => +n.toFixed(3);
        const matrix = (t) => ['a', 'b', 'c', 'd', 'e', 'f'].map((k) => round(t.matrix[k]));
        const transforms = (list) => Array.from(list, (t) => [t.type, round(t.angle), ...matrix(t)]);
        const lengths = (list) => Array.from(list, (l) => [l.valueAsString, l.unitType, round(l.valueInSpecifiedUnits), round(l.value)]);
      </script>
    HTML
  }

  before do
    session.visit '/'
  end

  def js(body)
    session.evaluate_script("(() => { #{body} })()")
  end

  it 'reads a list by index, item and iterator' do
    expect(js(<<~JS)).to eq([[[0, 0], [10, 0], [10, 10]], 3, 3, true, true, true, %w[0 1 2], [true, false], nil, 'IndexSizeError', 'TypeError', true, false])
      const p = add('polygon', {points: '0,0 10,0 10,10'}), {points} = p;
      return [xy(points), points.length, points.numberOfItems, p.points === points, points[0] === points.getItem(0),
              points[0] === points[0], Object.keys(points), ['0' in points, '5' in points], points[9] ?? null,
              name(() => points.getItem(9)), name(() => points.getItem()),
              points[Symbol.iterator] === Array.prototype[Symbol.iterator], p.animatedPoints === points];
    JS
  end

  it 'writes the attribute as an item or the list changes, and follows the attribute' do
    expect(js(<<~JS)).to eq(['5.5,0 10,0 10,10', [true, 2, 1, true], '99,2 3,4', 1, nil, 7])
      const p = add('polygon', {points: '0,0 10,0 10,10'}), {points} = p, first = points[0], last = points[2], out = [];
      first.x = 5.5;
      out.push(p.getAttribute('points'));
      p.setAttribute('points', '1,2 3,4');
      out.push([points === p.points, points.length, first.x, first === points[0]]);
      first.x = 99;
      out.push(p.getAttribute('points'));
      // (…an item past the attribute's end no item any more)
      last.x = 7;
      p.setAttribute('points', '1,2');
      out.push(points.length);
      p.removeAttribute('points');
      out.push(p.getAttribute('points'), last.x);
      return out;
    JS
  end

  it 'inserts, replaces and removes items' do
    expect(js(<<~JS)).to eq([
      const p = add('polygon', {points: '1,2 3,4'}), {points} = p, out = [], text = () => p.getAttribute('points');
      const own = point(7, 8);
      out.push(points.appendItem(own) === own, text());
      own.x = 70;
      out.push(text());
      out.push(points.appendItem(points[0]) === points[0], text());
      points.insertItemBefore(point(1000, 0), 1);
      points.insertItemBefore(point(-1, 0), 99);
      out.push(text());
      points.replaceItem(point(2, 0), 0);
      const head = points[0];
      out.push(points.removeItem(0) === head, text());
      points[0] = point(42, 0);
      out.push(text(), name(() => { points[50] = own; }), name(() => points.removeItem(99)), name(() => points.appendItem({x: 1, y: 1})));
      out.push(points.initialize(own) !== own, text());
      points.clear();
      out.push(text());
      return out;
    JS
      true, '1,2 3,4 7,8', '1,2 3,4 70,8', false, '1,2 3,4 70,8 1,2', '1,2 1000,0 3,4 70,8 1,2 -1,0', true,
      '1000,0 3,4 70,8 1,2 -1,0', '42,0 3,4 70,8 1,2 -1,0', 'IndexSizeError', 'IndexSizeError', 'TypeError', true, '70,8', ''
    ])
  end

  it 'reads what is of the grammar, and none of what is not' do
    expect(js(<<~JS)).to eq([[[1, 2]], [[1, 2]], [], [], [[1, 2], [3, 4]], [[10, -2], [-3.5, 0.5]], [], [], '0.1,0.333333 1e+07,123457 1e-07,0'])
      const p = add('polygon');
      const read = ['1,2 3', '1,2 3,', '1 2 x 3 4', '1,2,,3,4', '  1 2 3 4  ', '1e1 -2-3.5.5', '10 20px', ',1,2'].map((v) => {
        p.setAttribute('points', v);
        return xy(p.points);
      });
      p.points.clear();
      for (const [x, y] of [[0.1, 1 / 3], [1e7, 123456.789], [1e-7, -0]]) p.points.appendItem(point(x, y));
      return [...read, p.getAttribute('points')];
    JS
  end

  it 'refuses a change to the animated value' do
    expect(js(<<~JS)).to eq(['NoModificationAllowedError'] * 5 + ['1,2', 'translate(1)', [[1, 2]]])
      const p = add('polygon', {points: '1,2'}), g = add('g', {transform: 'translate(1)'});
      return [name(() => p.animatedPoints.clear()), name(() => { p.animatedPoints[0].x = 5; }), name(() => g.transform.animVal.clear()),
              name(() => g.transform.animVal[0].setScale(1, 1)), name(() => { g.transform.animVal[0].matrix.e = 3; }),
              p.getAttribute('points'), g.getAttribute('transform'), xy(p.animatedPoints)];
    JS
  end

  it 'reads and sets transforms' do
    expect(js(<<~JS)).to eq([
      const g = add('g', {transform: 'translate(10,20) rotate(30) scale(2)'}), list = g.transform.baseVal, t = list[0], out = [];
      const text = () => g.getAttribute('transform').split(' rotate(30)')[0];
      out.push(transforms(list), [g.transform === g.transform, t.matrix === t.matrix, t.matrix instanceof SVGMatrix]);
      t.setTranslate(1, 2); out.push(text());
      t.setRotate(90, 10, 20); out.push(text(), matrix(t));
      t.setRotate(45, 0, 0); out.push(text());
      t.setScale(2, 3); out.push(text());
      t.setSkewX(45); out.push(text(), t.angle);
      t.setSkewY(45); out.push(text());
      t.setMatrix({a: 2, e: 5}); out.push(text(), t.type);
      t.matrix.f = 9; out.push(text());
      list[1].matrix.e = 5;
      out.push([list[1].type, list[1].angle]);
      return out;
    JS
      [[2, 0, 1, 0, 0, 1, 10, 20], [4, 30, 0.866, 0.5, -0.5, 0.866, 0, 0], [3, 0, 2, 0, 0, 2, 0, 0]], [true, true, true],
      'translate(1, 2)', 'rotate(90, 10, 20)', [0, 1, -1, 0, 30, 10], 'rotate(45)', 'scale(2, 3)', 'skewX(45)', 45, 'skewY(45)',
      'matrix(2, 0, 0, 1, 5, 0)', 1, 'matrix(2, 0, 0, 1, 5, 9)', [1, 0]
    ])
  end

  # (…the text the list wrote kept but for the item, whichever it is: what writing every item again gives)
  it 'writes a changed item in the text of the others' do
    expect(js(<<~JS)).to eq(['9,2 3,4 5,6', '9,2 3,4 7,8', '9,2 0.5,-1 7,8', '9,2 0.5,-1 1,1', '1em 2px 7', '1em 2px 9%', '4 5 6', 'a, b', 'a, a, b, x'])
      const p = add('polygon', {points: '1 2 3 4 5 6'}), t = add('text', {x: '1em, 2px, 3', rotate: '4,5,7'}), out = [], {points} = p;
      const put = (f) => { f(); out.push(p.getAttribute('points')); };
      put(() => { points[0].x = 9; });
      put(() => points.replaceItem(point(7, 8), 2));
      put(() => { points[1].x = 0.5; points[1].y = -1; });
      put(() => { points[2] = point(1, 1); });
      t.x.baseVal[2].value = 7; out.push(t.getAttribute('x'));
      t.x.baseVal[2].valueAsString = '9%'; out.push(t.getAttribute('x'));
      t.rotate.baseVal[2].value = 6; out.push(t.getAttribute('rotate'));
      const r = add('rect', {systemLanguage: 'a,c'});
      r.systemLanguage.replaceItem('b', 1); out.push(r.getAttribute('systemLanguage'));
      // (…a string may have the separator in it)
      r.systemLanguage.replaceItem('a, b', 1);
      r.systemLanguage.appendItem('c');
      r.systemLanguage.replaceItem('x', 2); out.push(r.getAttribute('systemLanguage'));
      return out;
    JS
  end

  it 'has a drag handler move an element' do
    expect(js(<<~JS)).to eq(['translate(33, 44)', 33, [41, 52]])
      const r = add('rect', {width: 10, height: 10}), list = r.transform.baseVal;
      if (list.length === 0 || list.getItem(0).type !== SVGTransform.SVG_TRANSFORM_TRANSLATE) {
        const t = S.createSVGTransform();
        t.setTranslate(0, 0);
        list.insertItemBefore(t, 0);
      }
      list.getItem(0).setTranslate(33, 44);
      const box = r.getBoundingClientRect();
      return [r.getAttribute('transform'), r.getCTM().e, [box.x, box.y]];
    JS
  end

  it 'consolidates a transform list, and makes a transform of a matrix' do
    expect(js(<<~JS)).to eq(['matrix(2, 0, 0, 2, 10, 20)', true, 1, nil, [[1, 0, 3, 0, 0, 1, 0, 0]], [false, 'translate(1)', 'translate(1)']])
      const g = add('g', {transform: 'translate(10,20) scale(2)'}), {baseVal} = g.transform, one = baseVal.consolidate();
      const a = add('g', {transform: 'translate(1)'}), b = add('g'), item = a.transform.baseVal[0];
      return [g.getAttribute('transform'), one === baseVal[0], baseVal.length, add('g').transform.baseVal.consolidate(),
              transforms([S.createSVGTransformFromMatrix({a: 3})]),
              [b.transform.baseVal.appendItem(item) === item, a.getAttribute('transform'), b.getAttribute('transform')]];
    JS
  end

  it 'reads the transforms of the grammar, a gradient\'s and a pattern\'s too' do
    expect(js(<<~JS)).to eq([2, 1, 0, 0, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0, 4, 4])
      const g = add('g'), count = (v) => { g.setAttribute('transform', v); return g.transform.baseVal.length; };
      return [...['translate(1 2),scale(3)', 'rotate(30 1 2)', 'rotate(30 1)', 'foo(1)', 'translate(1) foo(2) scale(2)', 'matrix(1 2 3 4 5 6)',
               'skewX(10)skewY(20)', ' translate ( 1 , 2 ) ', 'none', 'translate(1px, 2px)', 'rotate(30deg)', 'Translate(1)',
               'scale(2)translate(1', 'translate(1,2),'].map(count),
              add('linearGradient', {gradientTransform: 'rotate(5)'}).gradientTransform.baseVal[0].type,
              add('pattern', {patternTransform: 'rotate(5)'}).patternTransform.baseVal[0].type];
    JS
  end

  it 'reads and sets the lengths and numbers of a text' do
    expect(js(<<~JS)).to eq([
      const t = add('text', {x: '10 20% 3em', y: '10%', rotate: '10 20'}), x = t.x.baseVal, out = [lengths(x), lengths(t.y.baseVal), t.dx.baseVal.length];
      const text = () => t.getAttribute('x');
      x[0].value = 55; x[1].value = 55; x[2].valueInSpecifiedUnits = 1.5;
      out.push(text());
      x[2].valueAsString = '1in'; out.push(text(), name(() => { x[2].valueAsString = 'foo'; }));
      x[2].convertToSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_CM); out.push(text(), round(x[2].value));
      x[2].newValueSpecifiedUnits(8, 2); out.push(text(), name(() => x[2].newValueSpecifiedUnits(0, 2)), name(() => x[2].newValueSpecifiedUnits(11, 2)));
      const own = S.createSVGLength();
      own.valueAsString = '5mm';
      t.y.baseVal.appendItem(own);
      out.push(t.getAttribute('y'), name(() => { own.valueAsString = '2em'; S.createSVGLength().newValueSpecifiedUnits(2, 5); }));
      const n = S.createSVGNumber();
      n.value = 4.5;
      t.rotate.baseVal.appendItem(n);
      t.rotate.baseVal[0].value = 11.1;
      out.push(t.getAttribute('rotate'), t.rotate.baseVal[0].value);
      const detached = S.createSVGLength();
      detached.valueAsString = '50%';
      out.push(name(() => detached.value));
      // (…converted all the same, with SVG 2's bases)
      detached.valueAsString = '48px';
      detached.convertToSpecifiedUnits(SVGLength.SVG_LENGTHTYPE_EMS);
      out.push(detached.valueAsString);
      return out;
    JS
      [['10', 1, 10, 10], ['20%', 2, 20, 40], ['3em', 3, 3, 60]], [['10%', 2, 10, 10]], 0, '55 27.5% 1.5em', '55 27.5% 1in', 'SyntaxError',
      '55 27.5% 2.54cm', 96, '55 27.5% 2in', 'NotSupportedError', 'NotSupportedError', '10% 5mm', 'none', '11.1 20 4.5',
      11.100000381469727, 'NotSupportedError', '3em'
    ])
  end

  it 'has a filter primitive\'s numbers, and lengths of what is none' do
    expect(js(<<~JS)).to eq([[0, 1, 0.5], [1, 2], [3], [], [], 7])
      const numbers = (list) => Array.from(list.baseVal, (n) => n.value), t = add('text');
      const count = (v) => { t.setAttribute('x', v); return lengths(t.x.baseVal); };
      return [numbers(add('feFuncR', {tableValues: '0 1 0.5'}).tableValues), numbers(add('feColorMatrix', {values: '1 2'}).values),
              numbers(add('feConvolveMatrix', {kernelMatrix: '3'}).kernelMatrix), count('1 x 3'), count('calc(1px + 2px) 3'),
              count('1ex 1px 1cm 1mm 1in 1pt 1pc').length];
    JS
  end

  it 'has the lengths of every unit CSS has, relative ones as the element and its root are set' do
    expect(js(<<~JS)).to eq([[['10vw', 0, 10, 102.4], ['1rem', 0, 1, 16], ['2em', 3, 2, 40], ['3lh', 0, 3, 90]], [true] * 9, '5vw', '5vw 1rem 2em 3lh', [0, 0], [['2rem', 0, 2, 32], ['2em', 3, 2, 40]]])
      S.style.lineHeight = '30px';
      const t = add('text', {x: '10vw 1rem 2em 3lh'}), {baseVal} = t.x, out = [lengths(baseVal)];
      const probe = document.body.appendChild(document.createElement('div'));
      probe.style.cssText = 'font-size: 20px; line-height: 30px';
      out.push(['ex', 'ch', 'cap', 'ic', 'rlh', 'vh', 'vmin', 'vmax', 'dvi'].map((unit) => {
        probe.style.width = '10' + unit;
        const [length] = add('text', {x: '10' + unit}).x.baseVal;
        return Math.abs(length.value - probe.getBoundingClientRect().width) < 0.05;
      }));
      baseVal[0].value = innerWidth / 20;
      out.push(baseVal[0].valueAsString, t.getAttribute('x'), ['1turn', '1foo'].map((x) => add('text', {x}).x.baseVal.length));
      // (…with no `zoom` in it, the root's neither)
      document.documentElement.style.zoom = 2;
      return [...out, lengths(add('text', {x: '2rem 2em'}).x.baseVal)];
    JS
  end

  it 'takes no number that is not finite, and reads none' do
    expect(js(<<~JS)).to eq([%w[TypeError] * 6, '1,2', 'translate(1)', [true, true], [0, 0, 0, 0, 1], [0, 0, 1]])
      const p = add('polyline', {points: '1,2'}), g = add('g', {transform: 'translate(1)'}), {matrix} = g.transform.baseVal[0];
      const refused = [
        () => { p.points[0].x = NaN; }, () => { p.points[0].y = Infinity; }, () => { matrix.a = NaN; }, () => { matrix.e = -Infinity; },
        () => { S.createSVGPoint().x = undefined; }, () => { S.createSVGMatrix().d = NaN; }
      ].map(name);
      const free = [Object.assign(new DOMPoint(), {x: NaN}).x, Object.assign(new DOMMatrix(), {a: NaN}).a].map(Number.isNaN);
      return [refused, p.getAttribute('points'), g.getAttribute('transform'), free,
              ['5. 1', '1 5.', '1.,2', '1e39 1', '.5 5'].map((points) => add('polyline', {points}).points.length),
              ['5.', '5.em', '.5'].map((x) => add('text', {x}).x.baseVal.length)];
    JS
  end

  it 'writes a list built an item at a time as it writes one whole' do
    expect(js(<<~JS)).to eq(['0,0 1,1 2,2 3,3', '7,8 5,5', '1 2em 3', 'scale(2) rotate(5)', true])
      const p = add('polyline'), q = add('polyline', {points: ' 7 8 '}), t = add('text', {x: '1,2em'}), g = add('g', {transform: 'scale(2,2)'});
      for (let i = 0; i < 4; i++) p.points.appendItem(point(i, i));
      q.points.appendItem(point(9, 9));
      q.points.replaceItem(point(5, 5), 1);
      const length = S.createSVGLength(), turn = S.createSVGTransform();
      length.value = 3;
      t.x.baseVal.appendItem(length);
      turn.setRotate(5, 0, 0);
      g.transform.baseVal.appendItem(turn);
      // (…none of it whole for each: a point more, or moved, takes far less than one taken out, which does write the whole list)
      const many = add('polyline', {points: Array.from({length: 5000}, (_, i) => `${i + 0.5},${i}`).join(' ')}).points;
      const took = (change) => {
        const from = performance.now();
        for (let i = 0; i < 100; i++) change(i);
        return performance.now() - from;
      };
      many.appendItem(point(0, 0));
      const appending = took((i) => many.appendItem(point(i, i))), moving = took((i) => { many[i * 50].x = i; }), writing = took(() => many.removeItem(0));
      return [p.getAttribute('points'), q.getAttribute('points'), t.getAttribute('x'), g.getAttribute('transform'), Math.max(appending, moving) * 3 < writing || [appending, moving, writing]];
    JS
  end

  it 'has the strings of a conditional processing attribute' do
    expect(js(<<~JS)).to eq([%w[a b c], %w[en ja fr], true, 'zz', 'a b c zz', 'en, ja, fr, de', 'r', 'q r c zz', 'q', 'r c zz', [''], 0, 'IndexSizeError', ''])
      const g = add('g', {requiredExtensions: 'a b  c', systemLanguage: 'en, ja,fr'}), e = g.requiredExtensions, out = [];
      const text = () => g.getAttribute('requiredExtensions');
      out.push([...e], [...g.systemLanguage], g.systemLanguage === g.systemLanguage, e.appendItem('zz'), text());
      g.systemLanguage.appendItem('de');
      out.push(g.getAttribute('systemLanguage'));
      e[0] = 'q';
      out.push(e.replaceItem('r', 1), text(), e.removeItem(0), text());
      out.push([...add('rect', {systemLanguage: ''}).systemLanguage], add('rect').systemLanguage.length, name(() => e.getItem(50)));
      e.clear();
      out.push(text());
      return out;
    JS
  end

  it 'has interfaces no script constructs' do
    expect(js(<<~JS)).to eq([[], 'TypeError', 'TypeError', '[object SVGTransformList]', 4, true])
      const names = ['SVGPointList', 'SVGTransformList', 'SVGLengthList', 'SVGNumberList', 'SVGStringList', 'SVGTransform', 'SVGLength',
                     'SVGNumber', 'SVGAnimatedTransformList', 'SVGAnimatedLengthList', 'SVGAnimatedNumberList'];
      return [names.filter((n) => typeof window[n] !== 'function' || !(n in window)), name(() => new SVGTransform()), name(() => new SVGPointList()),
              String(add('g').transform.baseVal), SVGTransform.SVG_TRANSFORM_ROTATE, add('g').transform instanceof SVGAnimatedTransformList];
    JS
  end
end
