# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSSOM's declaration blocks are the style engine's (cssom_decl.rs): what `el.style` and `rule.style` parse, accept and
# serialize is what the page is styled with.
RSpec.describe 'CSSOM declaration blocks' do
  def page(head = '')
    html = "<!DOCTYPE html><html><head>#{head}</head><body></body></html>"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # A write keeps the block it made, and the element's style is computed from THAT block — its serialization in the
  # attribute rounds a number to six significant digits. Through `setProperty` and through `cssText` alike; an element
  # merely given the same TEXT parses its own.
  it 'computes an element style from the block a write made, not from its text' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const mk = () => { const d = document.createElement('div'); document.body.appendChild(d); return d; };
        const a = mk(), b = mk(), c = mk();
        a.style.width = '12345.6789px';
        b.setAttribute('style', a.getAttribute('style'));
        c.style.cssText = 'width: 12345.6789px';
        return [a.getAttribute('style'), a, b, c].map((v) => (typeof v === 'string' ? v : v.getBoundingClientRect().width));
      })()
    JS
    expect(got).to eq(['width: 12345.7px;', 12345.679, 12345.7, 12345.679])
  end

  # A property name is ASCII-lowercased (CSSOM `setProperty` step 2): `font-\u212Aerning`, a Kelvin sign for its K,
  # names no property — no write, no read, no removal — and a priority is ASCII case-insensitive (Chrome:
  # `["","","","font-kerning: none; width: 1px !important;"]`).
  it 'names a property by its ASCII-lowercased name alone' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div'), K = 'font-\\u212Aerning';
        document.body.append(d);
        d.style.setProperty(K, 'none');
        const a = d.style.cssText;
        d.style.setProperty('font-kerning', 'none');
        const b = [d.style.getPropertyValue(K), getComputedStyle(d).getPropertyValue(K)];
        d.style.removeProperty(K);
        d.style.setProperty('width', '1px', 'IMPORTANT');
        return [a, ...b, d.style.cssText];
      })()
    JS
    expect(got).to eq(['', '', '', 'font-kerning: none; width: 1px !important;'])
  end

  # A rule's own text and its `style` are one block, as the engine parses it: what the engine does not implement is in
  # neither (Chrome: identical text for both).
  it 'serializes a rule and its style alike' do
    got = page('<style>#a { width: 1.23456789px; -moz-default-appearance: button }</style>').evaluate_script(<<~JS)
      (() => { const r = document.styleSheets[0].cssRules[0]; return [r.cssText, r.style.cssText]; })()
    JS
    expect(got).to eq(['#a { width: 1.23457px; }', 'width: 1.23457px;'])
  end

  # Each rule's block takes what that rule may declare: a keyframe no animation property, a page its `size`, a face its
  # descriptors (Chrome: `opacity: 0;`, `size: a4;`, `font-family: Foo; src: url("foo.woff");`).
  it 'holds what each kind of rule may declare' do
    head = '<style>@keyframes k { from { opacity: 0 } } @page { size: A4 } @font-face { font-family: Foo; src: url(foo.woff) }</style>'
    got = page(head).evaluate_script(<<~JS)
      (() => {
        const rules = document.styleSheets[0].cssRules, frame = rules[0].cssRules[0], pg = rules[1], face = rules[2];
        frame.style.animationName = 'x';
        frame.style.setProperty('color', 'red');
        return [frame.style.cssText, pg.style.cssText, face.style.cssText, face.style.getPropertyValue('font-family')];
      })()
    JS
    expect(got).to eq(['opacity: 0; color: red;', 'size: a4;', 'font-family: Foo; src: url("foo.woff");', 'Foo'])
  end

  # The engine's internal properties are no page's to see — not to `CSS.supports`, not in a block (Chrome has none).
  it 'keeps the engine internal properties out of the page' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div');
        d.setAttribute('style', '-moz-default-appearance: button; color: red');
        return [CSS.supports('-moz-default-appearance', 'none'), CSS.supports('display', 'grid'), d.style.length, d.style.cssText];
      })()
    JS
    expect(got).to eq([false, true, 1, 'color: red;'])
  end

  # The block a write made stops being the element's once its attribute holds any other text — set back to the text it
  # had, the attribute is parsed afresh.
  it 'lets the written block go when the attribute is written over' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div');
        document.body.appendChild(d);
        d.style.width = '123.4567891px';
        const t = d.getAttribute('style');
        d.setAttribute('style', 'width: 5px');
        d.setAttribute('style', t);
        return getComputedStyle(d).width;
      })()
    JS
    expect(got).to eq('123.457px')
  end

  # Editing one rule rebuilds the sheet the engine cascades from, and every OTHER rule goes back as it was written — not
  # as CSSOM serializes it, which rounds its numbers.
  it 'leaves the rules an edit did not touch as they were written' do
    head = '<style>#a { width: 12345.6789px; border-block-start: 3px solid red; border-block-end: 7px dashed blue } #c { color: red }</style>'
    got = page(head).evaluate_script(<<~JS)
      (() => {
        const a = document.createElement('div'); a.id = 'a'; document.body.appendChild(a);
        const read = () => [a.getBoundingClientRect().width, getComputedStyle(a).borderBottomWidth];
        const before = read();
        document.styleSheets[0].cssRules[1].style.color = 'blue';
        document.styleSheets[0].insertRule('#b { color: green }', 2);
        return [before, read()];
      })()
    JS
    expect(got).to eq([[12345.679, '7px'], [12345.679, '7px']])
  end

  # The written block is the element's only in a document of the base and mode it was written in: one made in a
  # template's contents, whose base is `about:blank`, does not keep its `url()` unresolved once the element is in the
  # page (Chrome and Firefox resolve it against the page).
  it 'resolves a block written in another document against the one its element is in' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const t = document.createElement('template');
        t.innerHTML = '<p></p>';
        const e = t.content.firstElementChild;
        e.style.backgroundImage = 'url(tw.png)';
        document.body.appendChild(e);
        return getComputedStyle(e).backgroundImage;
      })()
    JS
    expect(got).to eq('url("http://www.example.com/tw.png")')
  end

  # CSS Backgrounds 4 §2.4's `border-area || text`, and the origin that goes with the borders' area in the shorthand: Chrome
  # and Firefox. (The two in `-webkit-background-clip`, an alias, are Firefox's.)
  it 'takes border-area and text together, in either order' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const el = document.body.appendChild(document.createElement('i'));
        const set = (name, value) => { el.style = ''; el.style[name] = value; return [el.style[name], el.style.backgroundOrigin, el.style.backgroundClip]; };
        return [
          ...['text border-area', 'text, border-area text', 'border-area padding-box', 'text text'].map((v) => set('backgroundClip', v)[0]),
          ...['red border-area', 'red text border-area', 'red padding-box border-area text', 'red padding-box text'].map((v) => set('background', v))
        ];
      })()
    JS
    expect(got).to eq([
      'border-area text', 'text, border-area text', '', '',
      ['border-area red', 'border-box', 'border-area'],
      ['border-area text red', 'border-box', 'border-area text'],
      ['padding-box border-area text red', 'padding-box', 'border-area text'],
      ['padding-box text red', 'padding-box', 'text']
    ])
  end

  # The shorthands of the longhands a page has (Chrome: each takes its value and serializes it back) — written from an
  # inline script, which runs before any style is computed: what the engine parses must not wait for it.
  it 'takes the container, offset, timeline and position-try shorthands' do
    html = <<~HTML
      <!DOCTYPE html><html><body><div id="d"></div><script>
        const d = document.getElementById('d'), out = [];
        for (const [p, v] of [['container', 'card / inline-size'], ['offset', 'path("M0 0 L 100 0") 20px auto 30deg'], ['scroll-timeline', '--t x'],
                              ['view-timeline', '--v block'], ['animation-range', 'entry 10% exit 90%'],
                              ['position-try', 'most-height flip-block']]) {
          d.removeAttribute('style');
          d.style.setProperty(p, v);
          out.push(d.style.cssText);
        }
        window.got = out;
      </script></body></html>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    expect(s.evaluate_script('window.got')).to eq([
      'container: card / inline-size;', 'offset: path("M 0 0 L 100 0") 20px auto 30deg;', 'scroll-timeline: --t x;', 'view-timeline: --v;',
      'animation-range: entry 10% exit 90%;', 'position-try: most-height flip-block;'
    ])
  end

  # A keyframe holds no `!important` declaration, so an important write to one is no write at all — not one that takes
  # the property out of the block.
  it 'writes nothing important into a keyframe' do
    head = '<style>@keyframes k { from { opacity: 0; animation-timing-function: linear } }</style>'
    got = page(head).evaluate_script(<<~JS)
      (() => {
        const frame = document.styleSheets[0].cssRules[0].cssRules[0];
        frame.style.setProperty('opacity', '0.5', 'important');
        return frame.style.cssText;
      })()
    JS
    expect(got).to eq('opacity: 0; animation-timing-function: linear;')
  end

  # `border-block` sets one value for both sides, so two different sides serialize as their longhands — not as the
  # start side alone (Chrome: `border-block-start: 1px solid red; border-block-end: 2px dashed blue;`, and `border-block:
  # 3px solid red;` for two equal ones).
  it 'serializes border-block only where both sides agree' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div');
        d.style.cssText = 'border-block-start: 1px solid red; border-block-end: 2px dashed blue';
        const e = document.createElement('div');
        e.style.cssText = 'border-block-start: 3px solid red; border-block-end: 3px solid red';
        return [d.style.cssText, d.style.borderBlock, e.style.cssText];
      })()
    JS
    expect(got).to eq(['border-block-start: 1px solid red; border-block-end: 2px dashed blue;', '', 'border-block: 3px solid red;'])
  end

  # `subgrid` is a track list the engine parses, so `@supports` says so (Discourse refuses to boot without it).
  it 'parses subgrid' do
    got = page.evaluate_script("[CSS.supports('(grid-template-rows: subgrid)'), CSS.supports('grid-template-columns', 'subgrid [a] [b]')]")
    expect(got).to eq([true, true])
  end

  # A declaration's supported property indices are its own properties (Web IDL's legacy platform object, CSSOM's
  # `getter item(index)`): listed first by [[OwnPropertyKeys]], each the name at it, enumerable, read-only and
  # configurable, none definable — an inline style's, a computed style's, and a detached element's empty one; an index
  # past them an ordinary lookup, undefined (Chrome and Firefox). Its property attributes stay its prototype's accessors
  # (Firefox; Chrome makes them own).
  it 'has its indices as own properties, read-only' do
    got = page.evaluate_script(<<~'JS')
      (() => {
        const p = document.createElement('p'); document.body.append(p);
        const st = p.style; st.color = 'red'; st.backgroundColor = 'blue';
        const computed = getComputedStyle(p), empty = getComputedStyle(document.createElement('p'));
        const strictSet = () => { 'use strict'; try { st[0] = 'x'; return 'set'; } catch (e) { return e.name; } };
        const define = () => { try { Object.defineProperty(st, '0', { value: 'x' }); return 'defined'; } catch (e) { return e.name; } };
        return [
          Object.keys(st), Object.getOwnPropertyNames(st), Object.getOwnPropertyDescriptor(st, '1'),
          Object.getOwnPropertyDescriptor(st, '2'), Object.hasOwn(st, 'color'), strictSet(), st[0], define(),
          delete st[0], delete st[2],
          Object.keys(computed).length === computed.length, Object.getOwnPropertyDescriptor(computed, '0').value === computed.item(0),
          Object.keys(empty), st[2] === undefined, computed[computed.length] === undefined, 2 in st
        ];
      })()
    JS
    expect(got).to eq([
      %w[0 1], %w[0 1], {'value' => 'background-color', 'writable' => false, 'enumerable' => true, 'configurable' => true},
      nil, false, 'TypeError', 'color', 'TypeError',
      false, true,
      true, true,
      [], true, true, false
    ])
  end

  # A family of one identifier is written without the quotes it was given — where CSSOM keeps a string a string, Chrome and
  # Firefox write `Lato` — one that would read as another value without them keeps them, a generic family neither knows
  # (`emoji`, `ui-serif`) none. (One of several words keeps them
  # too, as the text has it and Chrome; Firefox writes those bare.)
  it 'writes a font family of one identifier without quotes' do
    got = page.evaluate_script(<<~'JS')
      ['"Lato"', "'Lato'", 'Lato', '"serif"', '"inherit"', '"1x"', '"a,b"', '"Lato Medium"', 'Lato  Medium', '"Lato", serif', 'emoji', '"emoji"', '"ui-serif"', '"math"'].map((family) => {
        const d = document.createElement('div');
        d.style.fontFamily = family;
        document.body.append(d);
        return [d.style.fontFamily, getComputedStyle(d).fontFamily];
      })
    JS
    expect(got).to eq([
      'Lato', 'Lato', 'Lato', '"serif"', '"inherit"', '"1x"', '"a,b"', '"Lato Medium"', 'Lato Medium', 'Lato, serif', 'emoji', 'emoji', 'ui-serif', '"math"'
    ].map {|family| [family, family] })
  end

  # (css-fonts-4 §2.7: `font` resets it, `font-variant` takes it)
  it 'has font-variant-emoji among the longhands of font and font-variant' do
    got = page.evaluate_script(<<~'JS')
      ['font-variant: small-caps text', 'font-variant: unicode common-ligatures', 'font-variant: text emoji', 'font-variant-emoji: text; font: 12px serif', 'font: 12px serif; font-variant-emoji: text'].map((css) => {
        const { style } = Object.assign(document.createElement('p'), { style: css });
        return [style.fontVariant, style.fontVariantEmoji, style.font];
      })
    JS
    expect(got).to eq([
      ['small-caps text', 'text', ''],
      ['common-ligatures unicode', 'unicode', ''],
      ['', '', ''],
      ['normal', 'normal', '12px serif'],
      ['text', 'text', '']
    ])
  end

  it 'takes no CSS-wide keyword among the font families' do
    got = page.evaluate_script(<<~'JS')
      ['"x", revert-layer', 'x, revert-rule', 'x, inherit', 'revert-layer', '"x", "revert-layer"'].map((family) => CSS.supports('font-family', family))
    JS
    expect(got).to eq([false, false, false, true, true])
  end

  # (Chrome 159 and Firefox 162 each know some of these; the text all of them)
  it 'takes the highlight and cue pseudo-elements and the time pseudo-classes' do
    got = page.evaluate_script(<<~'JS')
      (() => {
        const style = document.head.appendChild(document.createElement('style'));
        style.textContent = 'p::target-text, p::spelling-error, p::grammar-error, p::search-text, video::cue, p:past, p:future { color: red }';
        return style.sheet.cssRules[0]?.selectorText;
      })()
    JS
    expect(got).to eq('p::target-text, p::spelling-error, p::grammar-error, p::search-text, video::cue, p:past, p:future')
  end

  # (Chrome 159)
  it 'serializes an outline as its width, style and color, and the count of a steps() resolved' do
    got = page.evaluate_script(<<~'JS')
      (() => {
        const p = document.body.appendChild(document.createElement('p'));
        p.style.cssText = 'outline: blue dotted 2px; transition-timing-function: steps(calc(2 + sign(10em - 1px)))';
        return [p.style.outline, getComputedStyle(p).outline, getComputedStyle(p).transitionTimingFunction];
      })()
    JS
    expect(got).to eq(['2px dotted blue', '2px dotted rgb(0, 0, 255)', 'steps(3)'])
  end

  it 'serializes `all` of its longhands set one by one' do
    got = page.evaluate_script(<<~'JS')
      (() => {
        const { style } = document.body.appendChild(document.createElement('p'));
        style.all = 'initial';
        const longhands = [...style];
        style.cssText = '';
        for (const name of longhands) style.setProperty(name, 'initial');
        const values = [style.all];
        style.color = 'inherit';
        values.push(style.all);
        style.setProperty('color', 'initial', 'important');
        values.push(style.all);
        for (const name of longhands) style.setProperty(name, 'inherit', 'important');
        return [...values, style.all, style.getPropertyPriority('all'), style.cssText];
      })()
    JS
    expect(got).to eq(['initial', '', '', 'inherit', 'important', 'all: inherit !important;'])
  end

  # css-align-3 §4.1: "A legacy value alias for flow-start" (Chrome 159; Firefox 162 has no `flow-start`).
  it 'computes flex-start and flex-end to flow-start and flow-end' do
    got = page.evaluate_script(<<~JS)
      (() => {
        const div = document.body.appendChild(document.createElement('div'));
        div.style.cssText = 'display: flex; flex-direction: column; height: 100px; width: 100px; align-items: flex-end; justify-content: safe flex-end; align-content: flow-start';
        const child = div.appendChild(document.createElement('p'));
        child.style.cssText = 'margin: 0; width: 10px; height: 10px';
        const style = getComputedStyle(div), at = () => { const a = div.getBoundingClientRect(), b = child.getBoundingClientRect(); return [b.x - a.x, b.y - a.y]; };
        const flex = at();
        div.style.alignItems = div.style.justifyContent = 'flow-end';
        const flow = at();
        div.style.alignItems = div.style.justifyContent = 'flow-start';
        return [div.style.cssText.includes('flow'), style.alignItems, style.justifyContent, style.alignContent, flex, flow, at()];
      })()
    JS
    expect(got).to eq([true, 'flow-start', 'flow-start', 'flow-start', [90, 90], [90, 90], [0, 0]])
  end

  # Pointer Events §8.1 (Chrome 159; Firefox 162 has `pan-x` and `pan-y` alone): one of an axis.
  it 'takes the directions of touch-action' do
    values = ['pan-left', 'pan-down pinch-zoom pan-right', 'pan-x pan-up', 'pan-left pan-right', 'pan-x pan-left', 'pan-left none']
    got    = page.evaluate_script("#{values.to_json}.map((v) => { const s = document.createElement('p').style; s.touchAction = v; return s.touchAction; })")
    expect(got).to eq(['pan-left', 'pan-right pan-down pinch-zoom', 'pan-x pan-up', '', '', ''])
  end

  it 'has no property of a draft no browser ships' do
    got = page.evaluate_script(<<~'JS')
      (() => {
        const { style } = document.body.appendChild(document.createElement('p')), names = ['masonry-auto-flow', 'link-parameters'];
        style.cssText = 'all: initial; color: red';
        const listed = [...style, ...getComputedStyle(document.body)];
        return names.map((name) => [listed.includes(name), CSS.supports(name, 'initial'), name in style]);
      })()
    JS
    expect(got).to eq([[false, false, false]] * 2)
  end
end
