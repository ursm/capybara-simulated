# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSSOM's RESOLVED value is the USED one for the box properties — `width` / `height`, the
# paddings, the border widths and the margins — whenever the element has a box. Everything
# else resolves to its computed value.
#
# Before this the style side answered with whatever the AUTHOR wrote: `10em`, `50%`, or `''`
# for an auto width. So a page that read a size back through the style API got a string it
# could not do arithmetic on, and the driver disagreed with itself — `getBoundingClientRect`
# had the real number all along, from the same box. There is ONE geometry; this is the other
# view of it.
#
# The figures below are Chrome 151's, measured on this exact page (headless, 1024x768): all
# fifteen matched byte for byte.
RSpec.describe 'CSSOM resolved values' do
  def session_for(body)
    html = <<~HTML
      <!DOCTYPE html><html><head><style>
        body { margin: 0; width: 800px; font: 16px Arial }
        .box { padding: 1em; border: 2px solid; box-sizing: border-box }
      </style></head><body>#{body}</body></html>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  def read(session, id, *props)
    session.evaluate_script(
      "(() => { const c = getComputedStyle(document.getElementById('#{id}')); " \
      "return #{props.inspect}.map(k => c[k]); })()"
    )
  end

  # A percentage width is USED against the containing block, and `box-sizing: border-box`
  # makes the reported figure the BORDER box — Chrome reports the 400px the element occupies,
  # not the 380px of content inside it.
  it 'resolves a percentage width to the used border box' do
    s = session_for('<div id="t" class="box" style="width:50%"></div>')
    expect(read(s, 't', 'width', 'paddingLeft', 'borderLeftWidth')).to eq(['400px', '16px', '2px'])
  end

  # `auto` is the one an author can't compute for themselves, and the one every layout script
  # actually wants: the width the block took.
  it 'resolves an auto width to the width the block took' do
    s = session_for('<div id="t" class="box"></div>')
    expect(read(s, 't', 'width')).to eq(['800px'])
  end

  # An `auto` MARGIN reports the distributed figure, not the keyword: centring a 160px box in
  # 800px leaves 279px on the `1px` border's each side. Percentage padding resolves against
  # the containing block's WIDTH, on every side.
  it 'resolves auto margins and percentage padding to their distributed figures' do
    s = session_for('<div id="t" style="width:10em; padding:5%; margin:0 auto; border:1px solid"></div>')
    expect(read(s, 't', 'width', 'paddingLeft', 'marginLeft', 'marginRight'))
      .to eq(['160px', '40px', '279px', '279px'])
  end

  # `min-width` / `max-width` are never used values, so the clamp shows up in `width` itself.
  it 'reports a clamped width as the clamped figure' do
    s = session_for('<div id="t" style="width:10em; max-width:50px"></div>')
    expect(read(s, 't', 'width')).to eq(['50px'])
  end

  # With NO BOX there is no used value, and the resolved value falls back to the COMPUTED one:
  # a relative length is still absolutized (`10em` → `160px`, `max-width: 30em` → `480px`),
  # but `height: auto` stays `auto` and a percentage padding stays `2%` — a browser has nothing
  # to resolve them against either.
  it 'reports the computed value for an element with no box' do
    s = session_for('<div id="t" style="display:none; width:10em; height:auto; max-width:30em; padding:2%"></div>')
    expect(read(s, 't', 'width', 'height', 'maxWidth', 'paddingLeft'))
      .to eq(['160px', 'auto', '480px', '2%'])
  end

  # `width` does not APPLY to a non-replaced inline box, and `display: contents` generates no
  # box at all — so neither owes a used value, and both report the computed `10em`.
  it 'reports the computed width where a box has no used size' do
    s = session_for('<span id="i" style="width:10em">x</span>' \
                    '<div id="c" style="display:contents; width:10em"></div>')
    expect([read(s, 'i', 'width'), read(s, 'c', 'width')]).to eq([['160px'], ['160px']])
    # …a keyword or a percentage likewise, declared or not: Chrome, `auto` and `50%`.
    s = session_for('<span id="k" style="width:auto;height:50%">x</span>')
    expect(read(s, 'k', 'width', 'height')).to eq(['auto', '50%'])
  end

  # `min-*` / `max-*` clamp the size the box actually took, which for an AUTO height is only known
  # once the flow has been laid out. Clamping earlier — while the height is still the 0 placeholder
  # the flow back-fills — froze the box at its `min-height` however tall its content grew, and
  # `min-height: 100vh` on a page shell put every following sibling under the fold. Chrome 151 on
  # this page: 300 and 50.
  it 'clamps the height the flow produced, not the placeholder it starts from' do
    s = session_for('<div id="min" style="min-height:100px"><div style="height:300px"></div></div>' \
                    '<div id="max" style="max-height:50px"><div style="height:300px"></div></div>')
    rect = ->(id) { s.evaluate_script("document.getElementById('#{id}').getBoundingClientRect().height") }
    expect([rect.call('min'), rect.call('max')]).to eq([300, 50])
  end

  # Auto-margin distribution is only for a box CSS distributes for — an in-flow block (§10.3.3) or
  # an abspos stretched between both insets (§10.3.7). A float's `auto` margin is zero (§10.3.5),
  # so is an inline's, and an over-constrained block balances on the trailing side.
  # Every figure here is Chrome 151's on the same page — but the inline's, which is Firefox's: a margin applies to an
  # inline box, so CSSOM's resolved value is the used one, where Chrome reports the keyword as written.
  it 'distributes an auto margin only where CSS distributes it' do
    s = session_for(<<~HTML)
      <div style="width:500px; position:relative; height:300px">
        <div id="float" style="float:left; width:100px; margin:0 auto"></div>
        <div id="block" style="width:100px; margin:0 auto"></div>
        <div id="one" style="position:absolute; left:0; width:100px; margin:0 auto"></div>
        <div id="both" style="position:absolute; left:0; right:0; width:100px; margin:0 auto"></div>
        <div id="over" style="width:600px; margin:0 auto"></div>
        <span id="inline" style="margin-left:auto">x</span>
      </div>
    HTML
    out = s.evaluate_script(<<~JS)
      (() => {
        const q = id => { const e = document.getElementById(id), c = getComputedStyle(e);
          return [e.getBoundingClientRect().x, c.marginLeft, c.marginRight]; };
        return {float: q('float'), block: q('block'), one: q('one'),
                both: q('both'), over: q('over'), inline: q('inline')};
      })()
    JS
    expect(out['float']).to  eq([0, '0px', '0px'])       # §10.3.5 — and the box does NOT move
    expect(out['block']).to  eq([200, '200px', '200px'])
    expect(out['one']).to    eq([0, '0px', '0px'])       # one inset: nothing to distribute
    expect(out['both']).to   eq([200, '200px', '200px']) # §10.3.7
    expect(out['over'][1..]).to eq(['0px', '-100px'])    # over-constrained: the remainder is real
    expect(out['inline'][1..]).to eq(['0px', '0px'])
  end

  # …and an inline box's percentage and `calc()` margins and padding are the used values the line laid it out with,
  # resolved against its containing block (Firefox; Chrome reports `10%` / `calc(5% + 3px)` as written).
  it "reports an inline box's margins and padding as used values" do
    s = session_for(<<~HTML)
      <div style="width:400px">aa <span id="s" style="margin:0 10%;padding:0 calc(5% + 3px)">bb</span>
        cc <span id="t" style="margin-left:calc(5% + 3px);margin-right:auto">dd</span></div>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq(%w[40px 23px 23px 0px])
      (() => {
        const s = getComputedStyle(document.getElementById('s')), t = getComputedStyle(document.getElementById('t'));
        return [s.marginLeft, s.paddingLeft, t.marginLeft, t.marginRight];
      })()
    JS
  end

  # A CUSTOM property computes to the token stream that was written — Chrome hands `--gap: 2em`
  # back as `2em`. Absolutizing it changed what design-token code reads back out.
  it 'leaves a custom property as written' do
    s = session_for('<div id="t" style="--gap:2em; --raw:3em 4px; letter-spacing:2em"></div>')
    out = s.evaluate_script(
      "(() => { const c = getComputedStyle(document.getElementById('t')); " \
      "return [c.getPropertyValue('--gap'), c.getPropertyValue('--raw'), c.letterSpacing]; })()"
    )
    expect(out).to eq(['2em', '3em 4px', '32px'])       # …while a real property still absolutizes
  end

  # `inline-size` / `block-size` name the same two boxes by FLOW, and swap with the writing mode.
  it 'reports the flow-relative sizes as the same used boxes' do
    s = session_for('<div id="h" style="box-sizing:border-box; width:50%; padding:1em; border:2px solid">x</div>' \
                    '<div id="v" style="writing-mode:vertical-rl; width:120px; height:60px"></div>')
    out = s.evaluate_script(
      "(() => { const q = id => { const c = getComputedStyle(document.getElementById(id)); " \
      "return [c.inlineSize, c.blockSize]; }; return [q('h'), q('v')]; })()"
    )
    expect(out).to eq([['400px', '54px'], ['60px', '120px']])
  end

  # Absolutizing a computed value is TOKEN-wise, and a quoted string is DATA rather than a value
  # to rewrite: `quotes` carries the punctuation a `::before` renders and `grid-template-areas`
  # the names a rule refers to, so `</1em>` and the area called `1em` have to survive intact.
  # (Chrome 151 reports exactly what was written for both, and `3em` next to them as `48px`.)
  it 'absolutizes the lengths outside a quoted string and none inside one' do
    s = session_for('<style>#t { quotes: "<1em>" "</1em>" }</style>' \
                    '<div id="t" style="letter-spacing:3em; grid-template-areas:\'a 1em\'"></div>')
    expect(read(s, 't', 'letterSpacing', 'quotes', 'gridTemplateAreas'))
      .to eq(['48px', '"<1em>" "</1em>"', '"a 1em"'])
  end
  # A border of no style takes no room, and `getComputedStyle` says so (css-backgrounds-3 §3.3: the used width is 0) — where
  # the computed value, the Typed OM's, stays what was declared, and an outline's and a column rule's are resolved to
  # it. (Chrome 159 and Firefox 162, 2026-12-26.)
  it "resolves a styleless border's widths to the 0px they take, an outline's and a column rule's to the declared ones" do
    s = session_for('')
    read = lambda do |css|
      s.evaluate_script(<<~JS)
        (() => {
          const e = document.body.appendChild(document.createElement('div'));
          e.style.cssText = 'width: 10px; border-width: 1px; outline-width: 2px; column-rule-width: 3px; #{css}';
          const style = getComputedStyle(e), map = e.computedStyleMap();
          const widths = ['Top', 'Right', 'Bottom', 'Left', ''].map((side) => style[`border${side}Width`]);
          return [...widths, style.outlineWidth, style.columnRuleWidth, `${map.get('border-top-width')}`, e.offsetWidth];
        })()
      JS
    end
    expect(read.call('')).to eq(['0px', '0px', '0px', '0px', '0px', '2px', '3px', '1px', 10])
    expect(read.call('border-style: hidden; outline-style: none')).to eq(['0px', '0px', '0px', '0px', '0px', '2px', '3px', '1px', 10])
    expect(read.call('border-style: solid')).to eq(['1px', '1px', '1px', '1px', '1px', '2px', '3px', '1px', 12])
  end

  # css-sizing-3 §3.1.1: "the resolved value of this keyword is zero for boxes of all [CSS2] display types … when aspect-ratio
  # is auto. It also resolves to zero when no box is generated". (…as Firefox has it, 2027-01-01; Chrome says zero of an
  # `aspect-ratio` too)
  it 'reports an automatic minimum of a flex or grid item, or a box with an aspect ratio' do
    session = session_for(<<~HTML)
      <div id=ratio style="aspect-ratio: 1"></div><div id=block></div><div style="display: flex"><i id=item></i><i id=gone style="display: none"></i></div>
      <div id=none style="aspect-ratio: 1; display: none"></div><div id=contents style="aspect-ratio: 1; display: contents"></div>
    HTML
    expect(%w[ratio block item gone none contents].map {|id| read(session, id, 'minWidth', 'minHeight') }).to eq(
      [%w[auto auto], %w[0px 0px], %w[auto auto], %w[0px 0px], %w[0px 0px], %w[0px 0px]]
    )
  end

  # HTML §15.5.3, of a one-line text control: "the used value of the 'line-height' property must be a length value that is no
  # smaller than what the used value would be for 'line-height: normal'". (…Firefox, 2027-01-01; Chrome reports the declared)
  it 'reports a text field\'s line height as no less than the normal one' do
    session = session_for('<input id=low style="line-height: 1px"><input id=high style="line-height: 90px"><input id=zoomed style="line-height: 1px; zoom: 2"><p id=p style="line-height: 1px">x</p>')
    normal = session.evaluate_script('(() => { low.style.lineHeight = "normal"; const box = document.createElement("div"); box.style.font = getComputedStyle(low).font; box.style.lineHeight = "normal"; box.textContent = "x"; document.body.append(box); low.style.lineHeight = "1px"; return box.offsetHeight })()')
    low, high, zoomed, paragraph = %w[low high zoomed p].flat_map {|id| read(session, id, 'lineHeight') }
    expect([low, high, paragraph]).to eq(["#{normal}px", '90px', '1px'])
    expect(zoomed.to_f).to be_within(1).of(normal)
  end
end
