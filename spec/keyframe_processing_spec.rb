# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What `element.animate()` and `new KeyframeEffect(…)` ACCEPT, and what they report back. Web
# Animations rejects what CSS merely ignores: an easing a stylesheet would drop is a TypeError
# here, and a member that is no animatable property is never even read.
#
# Every figure is Chrome 151-measured on this machine.
RSpec.describe 'processing a keyframes argument' do
  def page
    html = '<!DOCTYPE html><html><head><meta charset="utf-8"></head><body><div id="a">x</div></body></html>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  # Each expression is evaluated with `el` in scope; the result is JSON, or `THROW <name>`.
  def results(*expressions)
    page.evaluate_script(<<~JS)
      (function () {
        const el = document.getElementById('a');
        const t = (fn) => { try { return JSON.stringify(fn()); } catch (e) { return 'THROW ' + e.name; } };
        return [#{expressions.map { |e| "t(() => #{e})" }.join(', ')}];
      })()
    JS
  end

  describe 'the easing' do
    # A keyword is canonical and case-insensitive, and the two step keywords report as the `steps()`
    # they stand for — with the default position omitted.
    it 'reports the canonical form' do
      expect(results(
        "new KeyframeEffect(el, null, {easing: 'EASE-IN'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'step-start'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'step-end'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'cubic-bezier(0,0,1,1)'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'steps(2,jump-none)'}).getTiming().easing"
      )).to eq(['"ease-in"', '"steps(1, start)"', '"steps(1)"', '"cubic-bezier(0, 0, 1, 1)"',
                '"steps(2, jump-none)"'])
    end

    # …and it is CSS syntax carried in a string, so an identifier may be escaped: `\2d` is the `-`,
    # and the space after it is the escape's terminator rather than a token of its own.
    it 'reads an escaped identifier' do
      expect(results("new KeyframeEffect(el, null, {easing: 'Ease\\\\2d in-out'}).getTiming().easing"))
        .to eq(['"ease-in-out"'])
    end

    # `linear()` (css-easing-2) is a list of stops, and its canonical form fills in every position:
    # the first is 0%, the last 100%, a gap is spaced evenly, a stop written with two positions is
    # two stops, and a position never goes backwards.
    it 'canonicalizes a linear() easing, and runs it' do
      expect(results(
        "new KeyframeEffect(el, null, {easing: 'linear(0, 1, 0)'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'linear(0 0% 50%, 1)'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'linear(1 100%, 0 0%)'}).getTiming().easing",
        "new KeyframeEffect(el, null, {easing: 'linear(0)'})"
      )).to eq(['"linear(0 0%, 1 50%, 0 100%)"', '"linear(0 0%, 0 50%, 1 100%)"',
                '"linear(1 100%, 0 100%)"', 'THROW TypeError'])
    end

    it 'samples a linear() easing piecewise' do
      expect(page.evaluate_script(<<~JS)).to eq(%w[0 0.5 1 0.5 0])
        (function () {
          const el = document.getElementById('a');
          const anim = el.animate([{ opacity: '0' }, { opacity: '1' }],
                                  { duration: 1000, fill: 'both', easing: 'linear(0, 1, 0)' });
          anim.pause();
          return [0, 250, 500, 750, 1000].map((t) => { anim.currentTime = t; return getComputedStyle(el).opacity; });
        })()
      JS
    end

    # Everything a browser cannot parse is a TypeError — including the empty string, a CSS-wide
    # keyword, a bezier whose X is outside [0,1], a fractional or non-positive step count, and
    # `jump-none` with too few steps to jump between.
    it 'throws on anything it cannot parse' do
      expect(results(
        "new KeyframeEffect(el, null, {easing: ''})",
        "new KeyframeEffect(el, null, {easing: 'bogus'})",
        "new KeyframeEffect(el, null, {easing: 'inherit'})",
        "new KeyframeEffect(el, null, {easing: 'ease-in-out extra'})",
        "new KeyframeEffect(el, null, {easing: 'cubic-bezier(0,0,2,1)'})",
        "new KeyframeEffect(el, null, {easing: 'steps(2.5)'})",
        "new KeyframeEffect(el, null, {easing: 'steps(0)'})",
        "new KeyframeEffect(el, null, {easing: 'steps(1,jump-none)'})"
      )).to eq(['THROW TypeError'] * 8)
    end
  end

  describe 'the offsets' do
    # An offset is CSS syntax too: a `calc()` is one, and a plain string converts as a number would.
    it 'takes a calc() and a numeric string' do
      expect(results(
        "new KeyframeEffect(el, [{left: '0px', offset: 'calc(0.5)'}, {left: '1px'}]).getKeyframes()[0].offset",
        "new KeyframeEffect(el, [{left: '0px', offset: '0.5'}, {left: '1px'}]).getKeyframes()[0].offset",
        "new KeyframeEffect(el, {left: ['0px', '1px'], offset: 'calc(0.5)'}).getKeyframes()[0].offset"
      )).to eq(%w[0.5 0.5 0.5])
    end

    # …reduced to the number script would write for it, not to the f32 the style engine reduces in (Chrome: 0.2, where
    # an f32 of it reads 0.20000000298023224).
    it 'reduces a calc() to the number script would write' do
      expect(results(
        "new KeyframeEffect(el, [{left: '0px', offset: 'calc(0.1 + 0.1)'}, {left: '1px'}]).getKeyframes()[0].offset"
      )).to eq(%w[0.2])
    end

    # A NULL in a property-indexed offset list means "space this one evenly", not zero.
    it 'spaces a null offset evenly' do
      expect(results(
        "new KeyframeEffect(el, {left: ['0px','1px','2px'], offset: [0, null, 1]}).getKeyframes().map((k) => k.computedOffset)"
      )).to eq(['[0,0.5,1]'])
    end

    # …and they must be loosely sorted, in either form.
    it 'throws on an offset that goes backwards' do
      expect(results(
        "new KeyframeEffect(el, [{left: '0px', offset: 0.6}, {left: '1px', offset: 0.2}])",
        "new KeyframeEffect(el, {left: ['0px','1px'], offset: [0.6, 0.2]})",
        "new KeyframeEffect(el, [{left: '0px', offset: 'abc'}, {left: '1px'}])",
        "new KeyframeEffect(el, [{left: '0px', offset: 2}, {left: '1px'}])"
      )).to eq(['THROW TypeError'] * 4)
    end
  end

  describe 'the composite' do
    # `auto` is a KEYFRAME's answer — "take the effect's" — and the effect itself has no such value.
    it 'throws on an operation neither the keyframe nor the effect has' do
      expect(results(
        "new KeyframeEffect(el, [{left: '0px', composite: 'bogus'}, {left: '1px'}])",
        "new KeyframeEffect(el, {left: ['0px','1px'], composite: 'bogus'})",
        "new KeyframeEffect(el, {left: ['0px','1px']}, {composite: 'bogus'})",
        "new KeyframeEffect(el, {left: ['0px','1px']}, {composite: 'auto'})"
      )).to eq(['THROW TypeError'] * 4)
    end
  end

  describe 'the members' do
    # A member that is no CSS property at all is IGNORED, not carried through as one — which is what
    # feeding `getKeyframes()` back into the constructor does with `computedOffset`.
    it 'drops a member that is no property, and keeps a custom one' do
      expect(results(
        "Object.keys(new KeyframeEffect(el, [{bogusProp: '1', left: '0px'}, {left: '10px'}]).getKeyframes()[0])",
        "Object.keys(new KeyframeEffect(el, new KeyframeEffect(el, [{left: '0px'}, {left: '1px'}]).getKeyframes()).getKeyframes()[0])",
        "new KeyframeEffect(el, [{'--x': '1', left: '0px'}, {left: '10px'}]).getKeyframes()[0]['--x']"
      )).to eq(['["offset","easing","composite","left","computedOffset"]',
                '["offset","easing","composite","left","computedOffset"]',
                '"1"'])
    end

    # …and a member that is a property but NOT ANIMATABLE is never even read: the decision is made
    # from the name, before the value is touched. (A page can see the difference — the tests hold
    # implementations to it with getters that count their own accesses.)
    it 'never reads a non-animatable member' do
      expect(page.evaluate_script(<<~JS)).to eq([0, 'rgb(0, 0, 0)'])
        (function () {
          const el = document.getElementById('a');
          let reads = 0;
          const keyframe = { color: 'rgb(0, 0, 0)', get animationDelay() { reads++; return '1s'; } };
          const effect = new KeyframeEffect(el, [keyframe, { color: 'rgb(100, 100, 100)' }]);
          return [reads, effect.getKeyframes()[0].color];
        })()
      JS
    end
  end

  # Each interface carries its own class string, which is how a page tells an `Animation` from a
  # plain object.
  it 'reports its own class string' do
    expect(results(
      "Object.prototype.toString.call(el.animate(null, 1000))",
      "Object.prototype.toString.call(el.animate(null, 1000).effect)",
      "Object.prototype.toString.call(document.timeline)"
    )).to eq(['"[object Animation]"', '"[object KeyframeEffect]"', '"[object DocumentTimeline]"'])
  end
  # The classes an adversarial review found unpinned — each a Chrome measurement, each a rule this
  # file's other examples pass whichever way it goes.
  describe 'the edges of the surface' do
    # An IDL ENUMERATION attribute IGNORES a value outside the enum. Only a dictionary member or an
    # operation argument throws — so `effect.composite = someVar` must never blow up.
    it 'ignores a bad value on the composite attribute' do
      expect(results(
        "(() => { const e = new KeyframeEffect(el, null, {}); e.composite = 'bogus'; return e.composite; })()",
        "(() => { const e = new KeyframeEffect(el, null, {}); e.composite = 'auto'; return e.composite; })()",
        "(() => { const e = new KeyframeEffect(el, null, {}); e.composite = 'add'; return e.composite; })()"
      )).to eq(['"replace"', '"replace"', '"add"'])
    end

    # `updateTiming` goes through the same funnel the constructor does — it is the same dictionary.
    it 'validates and canonicalizes through updateTiming' do
      expect(results(
        "(() => { const e = new KeyframeEffect(el, null, {}); e.updateTiming({easing: 'EASE-IN'}); return e.getTiming().easing; })()",
        "(() => { const e = new KeyframeEffect(el, null, {}); e.updateTiming({easing: 'bogus'}); return e.getTiming().easing; })()"
      )).to eq(['"ease-in"', 'THROW TypeError'])
    end

    # A property-indexed list is validated WHOLE, including the entries no keyframe reaches: an
    # object with nothing but a bad easing throws, and so does a bad one in the unused tail.
    it 'validates a list entry no keyframe uses' do
      expect(results(
        "new KeyframeEffect(el, {easing: 'bogus'})",
        "new KeyframeEffect(el, {left: ['0px','1px'], easing: ['linear','bogus','x']})"
      )).to eq(['THROW TypeError'] * 2)
    end

    # A member that is ABSENT takes the default; an explicit `null` is a value, and not one of these.
    it 'tells an absent member from an explicit null' do
      expect(results(
        "new KeyframeEffect(el, null, {easing: null})",
        "new KeyframeEffect(el, [{left: '0px', composite: null}, {left: '1px'}])",
        "new KeyframeEffect(el, null, {}).getTiming().easing"
      )).to eq(['THROW TypeError', 'THROW TypeError', '"linear"'])
    end

    # `Number()` is not the CSS number grammar: it takes hex, the empty string, and a fraction where
    # an integer is required.
    it 'parses numbers the way CSS does' do
      expect(results(
        "new KeyframeEffect(el, null, {easing: 'cubic-bezier(0x1,0,1,1)'})",
        "new KeyframeEffect(el, null, {easing: 'cubic-bezier(0,,1,1)'})",
        "new KeyframeEffect(el, null, {easing: 'steps(2.0)'})",
        "new KeyframeEffect(el, null, {easing: 'ease /**/'}).getTiming().easing"
      )).to eq(['THROW TypeError', 'THROW TypeError', 'THROW TypeError', '"ease"'])
    end

    # A member NAME is an IDL attribute: a hyphen belongs to a custom property alone, and the CSS
    # `float` is spelled `cssFloat`. None of the three is even READ.
    it 'never reads a member that is no IDL attribute' do
      expect(page.evaluate_script(<<~JS)).to eq(0)
        (function () {
          const el = document.getElementById('a');
          let reads = 0;
          const keyframe = {};
          for (const member of ['float', 'font-size', 'willChange']) {
            Object.defineProperty(keyframe, member, { get() { reads++; return '1px'; }, enumerable: true });
          }
          new KeyframeEffect(el, [keyframe, { left: '1px' }]);
          return reads;
        })()
      JS
    end

    # Two stops sharing a position are a vertical jump, and the output lands on the FAR side.
    it 'jumps at a duplicated linear() position' do
      expect(page.evaluate_script(<<~JS)).to eq('1')
        (function () {
          const el = document.getElementById('a');
          const anim = el.animate([{ opacity: '0' }, { opacity: '1' }],
                                  { duration: 1000, fill: 'both', easing: 'linear(0, 0.5 50%, 1 50%, 0)' });
          anim.pause();
          anim.currentTime = 500;
          return getComputedStyle(el).opacity;
        })()
      JS
    end

    # …and the timing dictionary is a dictionary like any other.
    it 'validates the timing members' do
      expect(results(
        "new KeyframeEffect(el, null, {iterations: -1})",
        "new KeyframeEffect(el, null, {iterations: NaN})",
        "new KeyframeEffect(el, null, {duration: 'bogus'})",
        "new KeyframeEffect(el, null, {duration: -1})",
        "new KeyframeEffect(el, null, {iterationStart: -1})",
        "new KeyframeEffect(el, null, {delay: Infinity})",
        "new KeyframeEffect(el, null, {fill: 'bogus'})",
        "new KeyframeEffect(el, null, {direction: 'bogus'})"
      )).to eq(['THROW TypeError'] * 8)
    end
  end

  # A member names a keyframe property as that property's own attribute, or a legacy name alias's (`gridColumnGap`,
  # reported as `columnGap`); a vendor-prefixed alias (`webkitTransform`), or the lowercase legacy spelling of a
  # `-webkit-` property (`webkitLineClamp`, whose own is `WebkitLineClamp`), names none (Chrome), and neither does a
  # spelling that is no attribute (`Opacity`).
  it 'reads a member under a legacy name alias, and none under a vendor-prefixed one' do
    expect(results(
      "new KeyframeEffect(el, [{webkitTransform: 'translateX(0px)'}, {webkitTransform: 'translateX(9px)'}]).getKeyframes().map((k) => Object.keys(k).sort())",
      "new KeyframeEffect(el, [{webkitLineClamp: '2'}, {transform: 'none'}]).getKeyframes().map((k) => Object.keys(k).sort())",
      "new KeyframeEffect(el, {gridColumnGap: ['0px', '10px'], wordWrap: ['normal', 'anywhere']}).getKeyframes().map((k) => Object.keys(k).sort())",
      "new KeyframeEffect(el, {Opacity: [0, 1]}).getKeyframes().length"
    )).to eq([
      '[["composite","computedOffset","easing","offset"],["composite","computedOffset","easing","offset"]]',
      '[["composite","computedOffset","easing","offset"],["composite","computedOffset","easing","offset","transform"]]',
      '[["columnGap","composite","computedOffset","easing","offset","overflowWrap"],["columnGap","composite","computedOffset","easing","offset","overflowWrap"]]',
      '0'
    ])
  end

  # A property-indexed member's value converts as Web IDL's union of a value and a sequence of them: an iterable object —
  # a generator, a Set, an array — gives a keyframe a value; any other value (a string, an object with no @@iterator)
  # is one.
  it 'reads an iterable property-indexed value as a sequence' do
    expect(results(
      "el.animate({opacity: (function* () { yield 0; yield 1; })()}, 1000).effect.getKeyframes().map((k) => [k.computedOffset, k.opacity])",
      "el.animate({opacity: new Set([0, 0.5, 1])}, 1000).effect.getKeyframes().map((k) => k.opacity)",
      "el.animate({opacity: [0, 1], offset: (function* () { yield 0; yield 1; })()}, 1000).effect.getKeyframes().map((k) => k.offset)",
      "el.animate({opacity: [0, 1], easing: new Set(['ease-in', 'linear'])}, 1000).effect.getKeyframes().map((k) => k.easing)",
      "el.animate({opacity: {toString() { return '0.3'; }}}, 1000).effect.getKeyframes().map((k) => k.opacity)"
    )).to eq(['[[0,"0"],[1,"1"]]', '["0","0.5","1"]', '[0,1]', '["ease-in","linear"]', '["0.3"]'])
  end

  # "Process a keyframes argument": an @@iterator that is neither undefined, null nor callable is GetMethod's TypeError,
  # not the property-indexed form, and so is one a property's union reads; an item of the list that is neither undefined,
  # null nor an object a TypeError, a null one an empty keyframe. Chrome and Firefox alike.
  it 'refuses an @@iterator that is not callable, and a keyframe that is no object' do
    expect(results(
      'el.animate([5], 1).effect.getKeyframes().length',
      'el.animate([null], 1).effect.getKeyframes().length',
      'el.animate({[Symbol.iterator]: 1, opacity: [0, 1]}, 1).effect.getKeyframes().length',
      'el.animate({opacity: {[Symbol.iterator]: 1}}, 1).effect.getKeyframes().length'
    )).to eq(['THROW TypeError', '1', 'THROW TypeError', 'THROW TypeError'])
  end

  # CSSOM's serialization of each value (Chrome and Firefox alike), whatever the page wrote.
  it 'reports its values serialized' do
    values = {
      transform: 'matrix(2,0,0,2,0,0)',
      color:     'RED',
      width:     'calc(1px + 2px)',
      margin:    '1px  2px',
      clipPath:  'polygon(0 0,1px 1px,2px 2px)',
      boxShadow: '1px 1px red',
      zIndex:    '+1',
      '--foo':   '  a  b ',
      left:      'var(--x,  3px)'
    }
    reported = values.map {|name, value| "el.animate({#{name.to_s.inspect}: [#{value.inspect}, #{value.inspect}]}, 1).effect.getKeyframes()[0][#{name.to_s.inspect}]" }
    expect(results(*reported).map {|value| JSON.parse(value) }).to eq([
      'matrix(2, 0, 0, 2, 0, 0)', 'red', 'calc(3px)', '1px 2px', 'polygon(0px 0px, 1px 1px, 2px 2px)', 'red 1px 1px', '1', 'a  b', 'var(--x,  3px)'
    ])
  end

  it 'has the keyframes of a property-indexed argument whose values do not parse, with none of them' do
    expect(results("el.animate({left: ['bogus', '1p']}, 1).effect.getKeyframes().map((k) => ['left' in k, k.computedOffset])")).to eq(['[[false,0],[false,1]]'])
  end
end
