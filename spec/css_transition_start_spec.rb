# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# WHEN a transition starts. A browser compares the property's computed value against what it
# computed at the last STYLE CHANGE EVENT, and the two halves of that sentence are what this file
# pins: which moments are style change events, and what "computed value" means when the element
# does not declare the property at all.
#
# Every figure is Chrome 151-measured on this machine.
RSpec.describe 'starting a transition' do
  def page(markup, style = '')
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               body { margin: 0; font: 16px Arial }
               #{style}
             </style></head><body>#{markup}</body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  # The idiom every page uses to start a transition: give the element its `transition` declaration,
  # force a reflow, then change the value. The reflow is a STYLE FLUSH — a browser recomputes style
  # there, and that computation is what the change is then measured against.
  it 'treats a forced reflow as a style change event' do
    s = page('<div id="a" class="box"></div>', <<~CSS)
      .box  { background-color: rgb(0,0,0); width: 50px; height: 50px }
      .how  { transition: background-color 2s linear }
      .to   { background-color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('rgb(0, 0, 0)')
      (function () {
        const a = document.getElementById('a');
        a.classList.add('how');
        document.body.offsetWidth;              // the flush
        a.classList.add('to');
        return getComputedStyle(a).backgroundColor;
      })()
    JS
  end

  # The transition model is armed by the FIRST `transition` declaration the document sees, and an
  # inline one arms it at the attribute write — not when the element's style is first parsed,
  # which for an element nobody has read is after the change it should have measured (the width
  # jumped straight to 200px where the rule-declared control below read 100px).
  it 'arms the model from an inline declaration on an element nobody read' do
    s = page('<div id="a" style="transition: width 1s linear; width: 100px"></div>')
    expect(s.evaluate_script(<<~JS)).to eq('100px')
      (function () {
        const a = document.getElementById('a');
        a.style.width = '200px';
        return getComputedStyle(a).width;
      })()
    JS
  end

  # …and a computed-value READ is one too, which is the other way a page forces the recalc.
  it 'treats a computed-value read as a style change event' do
    s = page('<div id="a" class="box"></div>', <<~CSS)
      .box  { background-color: rgb(0,0,0); width: 50px; height: 50px }
      .how  { transition: background-color 2s linear }
      .to   { background-color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('rgb(0, 0, 0)')
      (function () {
        const a = document.getElementById('a');
        a.classList.add('how');
        getComputedStyle(a).backgroundColor;
        a.classList.add('to');
        return getComputedStyle(a).backgroundColor;
      })()
    JS
  end

  # A property the element does not declare still HAS a computed value — the one it inherits — and
  # a change to that is a change to transition. A theme switch moves `color` on one element and
  # every descendant that asks for it transitions (Chrome-measured: the child reports the old
  # colour, and `getAnimations()` names its own run).
  it 'starts on a change to an inherited value' do
    s = page('<div id="p" class="c"><div id="k" class="kid">x</div></div>', <<~CSS)
      .c      { color: rgb(0,0,0) }
      .c.to   { color: rgb(100,100,100) }
      .kid.how { transition: color 2s linear }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq(['rgb(0, 0, 0)', 'color'])
      (function () {
        const p = document.getElementById('p'), k = document.getElementById('k');
        k.classList.add('how');
        document.body.offsetWidth;
        p.classList.add('to');
        return [getComputedStyle(k).color, k.getAnimations().map((a) => a.transitionProperty).join('+')];
      })()
    JS
  end

  # The comparison is between COMPUTED values, not between the two declared texts: `padding-left:
  # 1em` does not change when `font-size` does, but what it computes to doubles — and that is a
  # change (Chrome: the child reports `10px`, the old em, while the new one is 20).
  it 'starts on a computed value that changed under an unchanged declaration' do
    s = page('<div id="p" class="c"><div id="k" class="kid">x</div></div>', <<~CSS)
      .c       { font-size: 10px }
      .c.to    { font-size: 20px }
      .kid     { padding-left: 1em }
      .kid.how { transition: padding-left 2s linear }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq(['10px', 'padding-left'])
      (function () {
        const p = document.getElementById('p'), k = document.getElementById('k');
        k.classList.add('how');
        document.body.offsetWidth;
        p.classList.add('to');
        return [getComputedStyle(k).paddingLeft,
                k.getAnimations().map((a) => a.transitionProperty).join('+')];
      })()
    JS
  end

  # …and a change inherited from an element that is transitioning the same property starts a run of its OWN, to the
  # parent's end value: the after-change style inherits from the parent's after-change style, and "both transitions
  # will run" (css-transitions-1 §3; Firefox). Chrome, and WPT properties-value-inherit-001, keep the 2013 draft's rule,
  # which started none.
  it 'starts a run of its own under a transitioning parent' do
    s = page('<div id="p" class="c"><div id="k" class="kid">x</div></div>', <<~CSS)
      .c       { color: rgb(0,0,0) }
      .c.to    { color: rgb(100,100,100) }
      .c.how   { transition: color 2s linear }
      .kid     { color: inherit }
      .kid.how { transition: color 2s linear }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq(['rgb(0, 0, 0)', 1, 1])
      (function () {
        const p = document.getElementById('p'), k = document.getElementById('k');
        p.classList.add('how');
        k.classList.add('how');
        document.body.offsetWidth;
        p.classList.add('to');
        return [getComputedStyle(k).color, p.getAnimations().length, k.getAnimations().length];
      })()
    JS
  end

  # `getAnimations()` lists transitions in composite order: by the style change event that started each — older first —
  # and by property name within one (Chrome, Firefox and the style engine alike).
  it 'lists transitions by the event that started them, then by name' do
    s = page('<div id="e"></div><div id="f"></div>',
             '#e, #f { transition: all 100s linear; color: rgb(0, 0, 0); width: 10px; opacity: 1 }')
    expect(s.evaluate_script(<<~JS)).to eq(%w[width opacity color color opacity width])
      (function () {
        const e = document.getElementById('e'), f = document.getElementById('f');
        getComputedStyle(e).width; getComputedStyle(f).width;
        e.style.width = '20px'; getComputedStyle(e).width;
        e.style.opacity = '0.5'; getComputedStyle(e).opacity;
        e.style.color = 'rgb(9, 9, 9)'; getComputedStyle(e).color;
        f.style.width = '20px'; f.style.opacity = '0.5'; f.style.color = 'rgb(9, 9, 9)';
        getComputedStyle(f).width; getComputedStyle(f).opacity; getComputedStyle(f).color;
        return e.getAnimations().concat(f.getAnimations()).map((a) => a.transitionProperty);
      })()
    JS
  end

  # An element that has just appeared has no before-change style, so it lands on its value rather
  # than transitioning to it — the flush must not invent a baseline for one that was not rendered.
  it 'does not transition an element that has just appeared' do
    s = page('<div id="a" class="how" style="display:none"></div>', <<~CSS)
      .how { background-color: rgb(0,0,0); transition: background-color 2s linear }
      .to  { background-color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('rgb(100, 100, 100)')
      (function () {
        const a = document.getElementById('a');
        document.body.offsetWidth;
        a.style.display = 'block';
        a.classList.add('to');
        return getComputedStyle(a).backgroundColor;
      })()
    JS
  end

  # Two reads in a row with NOTHING changed between them are one style change event, not two: the
  # second must not measure against the first, or nothing ever looks changed.
  it 'treats consecutive reads with nothing dirty as one event' do
    s = page('<div id="a" class="box"></div>', <<~CSS)
      .box  { background-color: rgb(0,0,0); width: 50px; height: 50px }
      .how  { transition: background-color 2s linear }
      .to   { background-color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('rgb(0, 0, 0)')
      (function () {
        const a = document.getElementById('a');
        a.classList.add('how');
        getComputedStyle(a).backgroundColor;
        getComputedStyle(a).backgroundColor;
        a.classList.add('to');
        return getComputedStyle(a).backgroundColor;
      })()
    JS
  end

  # …and the everyday pair — the transition and the value written together, after something has
  # looked once — transitions from the value that read saw.
  it 'starts on a transition and a value written together' do
    s = page('<div id="a" class="box"></div>', '.box { background-color: rgb(0,0,0) }')
    expect(s.evaluate_script(<<~JS)).to eq('rgb(0, 0, 0)')
      (function () {
        const a = document.getElementById('a');
        getComputedStyle(a).backgroundColor;
        a.style.transition = 'background-color 2s linear';
        a.style.backgroundColor = 'rgb(100,100,100)';
        return getComputedStyle(a).backgroundColor;
      })()
    JS
  end

  # A flow-relative name and its physical twin are ONE value, and one baseline: `block-size` and
  # `height` in a block transition from what the block computed to, not from a value the other name
  # was last seen with.
  it 'keeps one baseline for a flow-relative pair' do
    s = page('<div id="a"></div>', <<~CSS)
      #a    { block-size: 0px; height: 200px; transition: block-size 10s linear -5s, height 10s linear -5s }
      #a.to { block-size: 100px; height: 300px }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('250px')
      (function () {
        const a = document.getElementById('a');
        getComputedStyle(a).height;
        a.classList.add('to');
        return getComputedStyle(a).height;
      })()
    JS
  end

  # The flush RECORDS; it fires nothing. Events belong to the rendering update, which is where a
  # browser dispatches them (Chrome fires no `transitionrun` / `transitionstart` / `transitionend`
  # around a forced `offsetWidth`, however many transitions it starts).
  it 'fires nothing from the flush itself' do
    s = page('<div id="a" class="box"></div>', <<~CSS)
      .box  { background-color: rgb(0,0,0); width: 50px; height: 50px }
      .how  { transition: background-color 2s linear }
      .to   { background-color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq([])
      (function () {
        const log = [];
        for (const t of ['transitionrun', 'transitionstart', 'transitionend', 'animationstart']) {
          document.addEventListener(t, () => log.push(t));
        }
        const a = document.getElementById('a');
        a.classList.add('how');
        document.body.offsetWidth;
        a.classList.add('to');
        getComputedStyle(a).backgroundColor;
        return log;
      })()
    JS
  end

  # A shadow child inherits from its HOST — style descends the flat tree — so a change on the host
  # is a change on it.
  it 'inherits a change through the flat tree' do
    s = page('<div id="h" class="host"></div>', <<~CSS)
      .host    { color: rgb(0,0,0) }
      .host.to { color: rgb(100,100,100) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq('rgb(0, 0, 0)')
      (function () {
        const h = document.getElementById('h');
        const root = h.attachShadow({ mode: 'open' });
        root.innerHTML = '<style>div { transition: color 2s linear }</style><div id="s">s</div>';
        const kid = root.getElementById('s');
        getComputedStyle(kid).color;
        h.classList.add('to');
        return getComputedStyle(kid).color;
      })()
    JS
  end

  # The before-change style is what the element HAD when the change came. A value a `:focus` rule was considered for is
  # kept under the style state it was read in, and one read before the focus moved was carried into the next style
  # change as the before-change colour: a transition from black ran on a button that had been red since it took focus.
  # Chrome: red, no transition.
  it 'measures the change against the style state the element was in, not one it left' do
    s = page('<button id="b">b</button>', '#b:focus { color: rgb(255, 0, 0) } .t { transition: color 10s linear }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const b = document.getElementById('b');
        getComputedStyle(b).color;
        b.focus();
        document.body.offsetWidth;
        getComputedStyle(b).width;
        b.className = 't';
        return [getComputedStyle(b).color, b.getAnimations().length];
      })()
    JS
    expect(got).to eq(['rgb(255, 0, 0)', 0])
  end

  # A pseudo-element that had no style — its element inserted or shown, a `content` or a `display` given it — starts from
  # its own starting style (css-transitions-2 §3.3), as an element does. Chrome and Firefox.
  it "starts a pseudo-element's transition from its @starting-style" do
    s = page('<div id="w"></div><dialog id="g">d</dialog>', <<~CSS)
      #a::before, #b.on::before, #c::before, #d::before, #e.on::before { content: 'x'; opacity: 1; transition: opacity 1s linear }
      #c { display: none } #c.on { display: block }
      #d::before { display: none } #d.on::before { display: inline }
      #e { opacity: 0.3 }
      #f.on { display: list-item } #f::marker { color: rgb(0, 100, 0); transition: color 1s linear }
      #g::backdrop { opacity: 1; transition: opacity 1s linear }
      @starting-style {
        #a::before, #b.on::before, #c::before, #d::before, #g::backdrop { opacity: 0 }
        #e.on::before { opacity: inherit }
        #f::marker { color: rgb(0, 0, 0) }
      }
    CSS
    got = s.evaluate_script(<<~JS)
      (() => {
        const started = () => {
          const all = document.getAnimations().map((a) => {
            const name = a.transitionProperty;
            return [a.effect.target.id + a.effect.pseudoElement, ...a.effect.getKeyframes().map((k) => k[name])].join(' ');
          });
          document.getAnimations().forEach((a) => a.cancel());
          return all.sort();
        };
        document.getElementById('w').innerHTML = [...'abcdef'].map((id) => `<div id="${id}">t</div>`).join('');
        document.body.offsetWidth;
        const inserted = started();
        for (const id of 'bcdef') document.getElementById(id).className = 'on';
        document.getElementById('g').showModal();
        document.body.offsetWidth;
        return [inserted, started()];
      })()
    JS
    expect(got).to eq([
      ['a::before 0 1'],
      ['b::before 0 1', 'c::before 0 1', 'd::before 0 1', 'e::before 0.3 1', 'f::marker rgb(0, 0, 0) rgb(0, 100, 0)', 'g::backdrop 0 1']
    ])
  end

  # (…whose style before the move is what the one after it is measured against: DOM "move" keeps the element's state)
  it 'starts one as moveBefore() takes an element where another rule matches it' do
    s = page('<section id="a"><div id="item"></div></section><section id="b"></section>', <<~CSS)
      section { position: relative }
      #item   { width: 100px; height: 100px; position: absolute; left: 0; transition: left 10s }
      #b #item { left: 400px }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq([1, '0px'])
      (() => {
        item.getBoundingClientRect();
        b.moveBefore(item, null);
        return [item.getAnimations().length, getComputedStyle(item).left];
      })()
    JS
  end
end
