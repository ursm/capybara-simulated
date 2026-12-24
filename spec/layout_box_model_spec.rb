# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# The box model: padding, border and margin participate in geometry. Before this
# the layout produced content-only boxes — a padded block measured its text and
# nothing else, margins moved nothing, and `width` was taken as the border box
# whatever `box-sizing` said. Every expectation below is Chrome 137-measured
# (headless, 1024x768) and noted where we deliberately land within a pixel of it
# (our line box is derived from font-size rather than real glyph metrics).
RSpec.describe 'layout box model' do
  def boxes(body, selectors)
    html = %(<html><body style="margin:0">#{body}</body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    js = <<~JS
      JSON.stringify(#{selectors.to_json}.map(function (sel) {
        var r = document.querySelector(sel).getBoundingClientRect();
        return [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)];
      }))
    JS
    JSON.parse(session.evaluate_script(js))
  end

  it 'grows a box by its padding and borders' do
    # Chrome: 1024 x 58 (20 + ~18 line + 20).
    x, _y, w, h = boxes('<div id="a" style="padding:20px">x</div>', ['#a']).first
    expect([x, w]).to eq([0, 1024])
    expect(h).to be_within(1).of(58)
  end

  it 'treats a declared size as the content box unless box-sizing says otherwise' do
    body = '<div id="c" style="width:200px;height:100px;padding:20px"></div>' \
           '<div id="b" style="width:200px;height:100px;padding:20px;box-sizing:border-box"></div>'
    content, border = boxes(body, ['#c', '#b'])
    expect(content[2..]).to eq([240, 140])   # Chrome: 200 + 20 + 20
    expect(border[2..]).to eq([200, 100])    # border-box: the padding is inside
  end

  it 'offsets a box by its margins and advances the flow past them' do
    # Chrome: #m at x=30 y=30, and #after starts below it.
    body = '<div id="m" style="margin:30px;height:40px"></div><div id="after" style="height:10px"></div>'
    m, after = boxes(body, ['#m', '#after'])
    expect(m[0, 2]).to eq([30, 30])
    expect(after[1]).to eq(100)             # 30 (top margin) + 40 (height) + 30 (bottom margin)
  end

  it 'collapses adjacent vertical margins to the larger of the two' do
    # Chrome: the gap between the two boxes is 30, not 20 + 30.
    body = '<div id="one" style="height:20px;margin-bottom:20px"></div>' \
           '<div id="two" style="height:20px;margin-top:30px"></div>'
    one, two = boxes(body, ['#one', '#two'])
    expect(two[1] - (one[1] + one[3])).to eq(30)
  end

  it 'derives the line box from the font size rather than a fixed height' do
    # Chrome: 13px text -> 15 tall, 20px text -> 23 tall.
    body = '<div id="small" style="font-size:13px">x</div><div id="big" style="font-size:20px">x</div>'
    small, big = boxes(body, ['#small', '#big'])
    expect(small[3]).to be_within(1).of(15)
    expect(big[3]).to be_within(1).of(23)
  end

  # `contain: size | strict` sizes the box as if it had no contents at all (CSS Containment 2 §3.1), which still lay out and
  # overflow it: Chrome and Firefox put the block below a contained 50px child at 0, and the `clear` box below a contained
  # 50px float at its own 30px margin.
  it 'sizes a box under size containment as if it held nothing' do
    %w[size strict].each do |kind|
      b = boxes(%(<div id="a" style="contain:#{kind}"><div style="height:50px"></div></div><div id="b"></div>), ['#a', '#b'])
      expect([kind, b[0][3], b[1][1]]).to eq([kind, 0, 0])
    end
    f = boxes('<div id="a" style="contain:strict"><div style="float:left;width:50px;height:50px"></div></div>' \
              '<div id="b" style="clear:left;margin-top:30px;height:5px"></div>', ['#a', '#b'])
    expect([f[0][3], f[1][1]]).to eq([0, 30])
  end

  # WHICH FACE a CSS family resolves to decides every width on the page, and
  # fontconfig makes that harder than it looks: it answers every name, so a name it
  # SUBSTITUTED (`Arial` → the metric-compatible Liberation Sans, which is what a
  # browser on the same machine draws) is indistinguishable from a name it ignored
  # unless you ask it. Getting that wrong is silent — text is simply measured in the
  # fallback serif — so these are relationships rather than pixel figures.
  it 'resolves a font stack to the face a browser would use' do
    body = %w[Arial sans-serif serif].each_with_index.map {|f, i| %(<span id="f#{i}" style="font-family:#{f}">Wm second</span><br>) }.join +
           %(<span id="fall" style="font-family:'No Such Family XY', Arial">Wm second</span><br>) +
           %(<span id="none" style="font-family:'No Such Family XY'">Wm second</span>)
    arial, sans, serif, fallthrough, unknown = boxes(body, ['#f0', '#f1', '#f2', '#fall', '#none']).map {|b| b[2] }
    # A browser's default sans IS Arial (Chrome asks fontconfig for exactly that),
    # and a substituted face measures as itself — not as the serif fallback.
    expect(arial).to eq(sans)
    expect(arial).not_to eq(serif)
    # An unknown family is skipped and the NEXT one in the stack answers…
    expect(fallthrough).to eq(arial)
    # …while a stack of nothing but unknowns lands on the standard font, a serif.
    expect(unknown).to eq(serif)
  end

  # An inline box's padding grows its border box but NOT the line box it sits on
  # (Chrome: a 12px-font pill with 4px vertical padding measures 22 tall inside a
  # ~14px line).
  it 'keeps inline padding out of the line box' do
    body = '<div id="line" style="font-size:12px">before <span id="pill" style="padding:4px 10px">tag</span></div>'
    line, pill = boxes(body, ['#line', '#pill'])
    expect(pill[3]).to be_within(1).of(22)
    expect(line[3]).to be_within(2).of(14)
  end

  # clientHeight is the PADDING box, and the scrollable range is measured against
  # it — a bordered scroller must reach scrollHeight - clientHeight exactly.
  it 'measures the client box and scroll range inside the borders' do
    html = <<~HTML
      <html><body style="margin:0">
        <div id="s" style="height:50px;width:50px;overflow:scroll;border:1px solid black">
          <div style="height:200px;width:200px"></div>
        </div>
      </body></html>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    m = JSON.parse(session.evaluate_script(<<~JS))
      (function () {
        var e = document.getElementById('s');
        return JSON.stringify({
          rect: Math.round(e.getBoundingClientRect().height),
          client: e.clientHeight, scroll: e.scrollHeight
        });
      })()
    JS
    expect(m['rect']).to eq(52)      # 50 content + 2 borders
    expect(m['client']).to eq(50)    # padding box
    expect(m['scroll']).to eq(200)   # measured from the padding box origin
    # scrollHeight - clientHeight = 150 is what a scroll_to(:bottom) reaches; the
    # scrollTop SETTER doesn't clamp yet (see the note in dom-nodes.js).
  end
  describe 'offsetLeft / offsetTop' do
    # CSSOM-View measures them from the offsetParent's PADDING edge, not its border edge. Reading
    # from the border box put every offset inside a bordered positioned ancestor out by that
    # border — 9 where Chrome says 4 for a 5px one — and WPT's own layout oracle
    # (`check-layout-th.js`, `data-offset-x` / `-y`) is written against exactly this value.
    it 'measures from the padding edge of the offsetParent' do
      body = <<~HTML
        <div id="p" style="position:relative;padding:3px 4px;border:5px solid;width:60px;height:40px">
          <div id="flow" style="height:6px"></div>
          <div id="abs" style="position:absolute;left:0;top:0;height:6px;width:8px"></div>
        </div>
      HTML
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{body}</body>)]] })
      s.visit '/'
      # Chrome: the in-flow child sits at the content origin — 4 / 3 from the padding edge — and
      # the abspos one, whose insets place it AT that padding edge, at 0 / 0.
      expect(s.evaluate_script("(e => [e.offsetLeft, e.offsetTop])(document.getElementById('flow'))")).to eq([4, 3])
      expect(s.evaluate_script("(e => [e.offsetLeft, e.offsetTop])(document.getElementById('abs'))")).to eq([0, 0])
    end

    # CSSOM-View: a `position: fixed` element's offsetParent is null. The verdict must come from
    # the LIVE cascade: nothing on a bare `offsetParent` read forces a layout pass, so a verdict
    # read off the last pass's box (`_lb.fixed`) answers with the position the element HAD — the
    # gBCR here warms exactly that stale state before the style write flips it.
    it 'answers offsetParent null the moment an element becomes position: fixed' do
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<body><div id="t">x</div></body>'] ] })
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq(['BODY', nil])
        (() => {
          const t = document.getElementById('t');
          t.getBoundingClientRect();
          const before = t.offsetParent && t.offsetParent.tagName;
          t.style.position = 'fixed';
          return [before, t.offsetParent && t.offsetParent.tagName];
        })()
      JS
    end

    # CSSOM-View: for a STATIC element, a td / th / table HTML ANCESTOR is an offsetParent as well — so a
    # cell's descendant reports the cell, and a cell / caption / row reports the table, rather than skipping
    # straight to the body. (offsetLeft is measured from that offsetParent's padding edge.)
    it 'makes a td / table an offsetParent for its static descendants' do
      body = <<~HTML
        <table id="tbl" style="border-spacing:0"><caption id="cap">c</caption>
        <tr><td id="td" style="padding:7px"><div id="in" style="width:5px;height:5px"></div></td></tr></table>
      HTML
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{body}</body>)]] })
      s.visit '/'
      expect(s.evaluate_script("document.getElementById('in').offsetParent.id")).to eq('td')
      expect(s.evaluate_script("document.getElementById('td').offsetParent.id")).to eq('tbl')
      expect(s.evaluate_script("document.getElementById('cap').offsetParent.id")).to eq('tbl')
      expect(s.evaluate_script("document.getElementById('in').offsetLeft")).to eq(7)   # from the td's padding edge
    end

    # …but ONLY when the element itself is static: a POSITIONED cell ignores the td/th/table rule and reports
    # the body (Chrome). And the rule is keyed on the HTML ELEMENT, not `display`.
    it 'ignores the td/th/table rule for a positioned element, and keys it on the tag not the display' do
      body = <<~HTML
        <table style="border-spacing:0"><tr><td id="posTd" style="position:relative"></td></tr></table>
        <div style="display:table"><div style="display:table-cell"><div id="inDcell" style="width:5px;height:5px"></div></div></div>
        <table style="border-spacing:0"><tr><td id="tdBlock" style="display:block"><div id="inTdBlock" style="width:5px;height:5px"></div></td></tr></table>
      HTML
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{body}</body>)]] })
      s.visit '/'
      expect(s.evaluate_script("document.getElementById('posTd').offsetParent.tagName")).to eq('BODY')      # positioned → the table doesn't count
      expect(s.evaluate_script("document.getElementById('inDcell').offsetParent.tagName")).to eq('BODY')    # display:table-cell DIV is not a <td>
      expect(s.evaluate_script("document.getElementById('inTdBlock').offsetParent.id")).to eq('tdBlock')    # a real <td> counts even as display:block
    end

    # A `display: contents` td generates no box, so it is not in the box tree — Chrome skips it and returns the
    # next qualifying ancestor (the table), not the box-less cell.
    it 'skips a box-less (display:contents) td as an offsetParent' do
      body = '<table id="tbl" style="border-spacing:0"><tr><td id="td" style="display:contents"><div id="in" style="width:5px;height:5px"></div></td></tr></table>'
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{body}</body>)]] })
      s.visit '/'
      expect(s.evaluate_script("document.getElementById('in').offsetParent.id")).to eq('tbl')
    end
  end

  # `overflow` clips per AXIS. After the CSS Overflow 3 computed-value rule the only box that clips
  # one axis and not the other is `clip` beside `visible` — but that one is real, and asking "does
  # this box clip at all" made a child hanging off the SIDE of an `overflow-y: clip` box invisible
  # to the hit test, i.e. unclickable. Chrome 137-measured.
  describe 'single-axis overflow' do
    def page(body)
      html = %(<html><body style="margin:0">#{body}</body></html>)
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
      session.visit '/'
      session
    end

    it 'hit-tests a child beside an overflow-y: clip box, but not one below it' do
      s = page(<<~HTML)
        <div id="p" style="width: 100px; height: 100px; overflow-y: clip">
          <div id="side" style="position: relative; left: 200px; width: 60px; height: 20px">x</div>
          <div id="under" style="position: relative; top: 200px; width: 60px; height: 20px">y</div>
        </div>
      HTML
      got = s.evaluate_script(<<~JS)
        [document.elementFromPoint(230, 10), document.elementFromPoint(10, 300)]
          .map(e => (e && e.id) || (e && e.tagName) || null)
      JS
      expect(got).to eq(['side', 'HTML'])
    end

    it 'reports the computed overflow the paired axis forces' do
      s = page('<div id="a" style="overflow-x: hidden"></div><div id="b" style="overflow-y: clip"></div>')
      got = s.evaluate_script(<<~JS)
        ['a', 'b'].map(id => {
          const cs = getComputedStyle(document.getElementById(id));
          return [cs.overflowX, cs.overflowY];
        })
      JS
      # `visible` becomes `auto` beside a scrolling value; beside `clip` it stays `visible`.
      expect(got).to eq([%w[hidden auto], %w[visible clip]])
    end

    it 'pairs an axis whose value is a CSS-wide keyword' do
      # `inherit` takes the parent's computed value — and the pairing rule then applies to THAT, so
      # the read has to go through the same resolution the layout engine uses rather than short-
      # circuiting on "this declares a CSS-wide keyword". Chrome: auto / hidden.
      s = page('<div style="overflow: visible"><div id="c" style="overflow-x: inherit; overflow-y: hidden"></div></div>')
      got = s.evaluate_script("(() => { const cs = getComputedStyle(document.getElementById('c')); return [cs.overflowX, cs.overflowY] })()")
      expect(got).to eq(%w[auto hidden])
    end

    it 'does not clip for a CSS-wide keyword or an invalid value' do
      # The keyword set is a WHITELIST: `initial` / `unset` / `revert` all compute to `visible`, and
      # an invalid declaration produces no used value at all. Treating "not the string `visible`"
      # as clipping made every one of them swallow a child that hangs outside the box.
      got = %w[initial unset revert bogus].map {|v|
        s = page(%(<div style="width: 100px; height: 100px; overflow: #{v}"><div id="side" style="position: relative; left: 300px; width: 60px; height: 20px">x</div></div>))
        s.evaluate_script("(() => { const e = document.elementFromPoint(330, 10); return (e && e.id) || (e && e.tagName) })()")
      }
      expect(got).to eq(['side'] * 4)
    end

    it 'does not scroll an overflow: clip box' do
      # `clip` clips AND forbids all scrolling, script included (CSS Overflow 3) — it is not a
      # scroll container, so neither a stored offset nor `scrollIntoView` moves what is inside it.
      s = page('<div id="p" style="width: 100px; height: 100px; overflow: clip"><div id="t" style="margin-top: 400px; height: 20px">t</div></div>')
      got = s.evaluate_script(<<~JS)
        (() => {
          const t = document.getElementById('t');
          const before = t.getBoundingClientRect().y;
          document.getElementById('p').scrollTop = 300;
          t.scrollIntoView();
          return [before, t.getBoundingClientRect().y];
        })()
      JS
      expect(got).to eq([400, 400])
    end

    it 'keeps a sideways overflow in the document scroll range' do
      # The extent union clips per axis too, or the page refuses to scroll to a box the hit test
      # says is visible. Chrome: scrollWidth 1260.
      s = page('<div style="width: 100px; height: 100px; overflow-y: clip"><div style="position: relative; left: 1200px; width: 60px; height: 20px">x</div></div>')
      expect(s.evaluate_script('document.documentElement.scrollWidth')).to eq(1260)
    end
  end

  # clientLeft/clientTop = the used top/left border width (rounded); clientWidth/clientHeight = the padding box
  # (border box minus borders) — EXCEPT a table box, whose clientWidth/clientHeight Blink reports as the whole
  # border box (== offsetWidth/offsetHeight), and a border-collapse table, whose clientLeft/clientTop are the
  # outer HALF of the collapsed border. All Chrome 137.
  describe 'clientLeft/clientTop/clientWidth/clientHeight' do
    def client(body, sel)
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<html><body style='margin:0'>#{body}</body></html>"]] })
      s.visit '/'
      s.evaluate_script(<<~JS)
        (function () { var e = document.querySelector(#{sel.to_json});
          return [e.clientLeft, e.clientTop, e.clientWidth, e.clientHeight]; })()
      JS
    end

    it 'reports a block box border in clientLeft/clientTop and its padding box in clientWidth/clientHeight' do
      expect(client('<div id="t" style="border-left:5px solid;border-top:7px solid;border-right:3px solid;border-bottom:9px solid;padding:10px;width:100px;height:20px"></div>', '#t'))
        .to eq([5, 7, 120, 40])   # borders 5/7; client = 100+20 x 20+20
    end

    it 'reports a table box clientWidth/clientHeight as the whole border box (Blink quirk)' do
      # separate table: border 4, cell 40x20, spacing 0 -> offsetWidth 48; clientWidth is ALSO 48, not 40.
      expect(client('<table id="t" style="border:4px solid;border-collapse:separate;border-spacing:0"><tr><td style="width:40px;height:20px;padding:0">a</td></tr></table>', '#t'))
        .to eq([4, 4, 48, 28])
    end

    it 'reports a collapse table clientLeft/clientTop as the outer half of the collapsed border' do
      # table border 6 vs cells 2 -> outer half max(6,2)/2 = 3; clientWidth == offsetWidth (52).
      expect(client('<table id="t" style="border-collapse:collapse;border:6px solid"><tr><td style="border:2px solid;width:40px;height:20px;padding:0">a</td></tr></table>', '#t'))
        .to eq([3, 3, 52, 32])
    end

    it 'reports zero for a non-rendered element' do
      expect(client('<div id="t" style="display:none;border:5px solid">x</div>', '#t')).to eq([0, 0, 0, 0])
    end

    it 'reports zero for a box-less (display:contents) or non-replaced inline element' do
      # neither generates a border box, so all four metrics are 0 (Chrome) — a replaced/inline-block box does not.
      expect(client('<div id="t" style="display:contents;border:5px solid">x</div>', '#t')).to eq([0, 0, 0, 0])
      expect(client('<span id="t" style="border:5px solid;padding:10px">hi</span>', '#t')).to eq([0, 0, 0, 0])
      expect(client('<span id="t" style="display:inline-block;border:5px solid;padding:10px;width:100px;height:20px">x</span>', '#t')).to eq([5, 5, 120, 40])
    end
  end

  # A box's own min-width / max-width clamp its intrinsic width — its OUTER min/max-content contribution (CSS
  # Sizing 3 §5.1) — so a shrink-to-fit ancestor grows to a descendant's min-width and shrinks to its max-width.
  # Chrome 137-measured (16px monospace). Before this only a child's declared `width` reached the container.
  describe 'a child min/max-width sizes its shrink-to-fit container' do
    def w(body) = boxes(%(<div id="t" style="display:inline-block;font:16px monospace">#{body}</div>), ['#t']).first[2]

    it 'grows an inline-block to a block child min-width' do
      expect(w('<div style="min-width:130px">A</div>')).to eq(130)
    end
    it 'caps an inline-block at a block child max-width, below content' do
      expect(w('<div style="max-width:40px">wwwwwwww</div>')).to eq(40)
    end
    it 'propagates a grandchild min-width through an auto child' do
      expect(w('<div><div style="min-width:110px">A</div></div>')).to eq(110)
    end
    it 'grows a left float to a child min-width' do
      x, _y, fw = boxes('<div style="width:0"><div id="t" style="float:left;font:16px monospace"><div style="min-width:120px">A</div></div></div>', ['#t']).first
      expect(fw).to eq(120)
    end
  end

  # A block in a VERTICAL writing mode fills its containing block along its INLINE axis (the height) and
  # is SHRINK-TO-FIT along its BLOCK axis (the physical width) — the mirror of a horizontal block, which
  # fills its width and fits its height to content. So its width comes from the content, then its own
  # min/max-width (which are in its block axis and DO apply to an ordinary block) clamp it. Chrome-measured.
  describe 'vertical writing-mode block width' do
    def vw(style, inner = '<div style="width:40px;height:90px"></div>')
      boxes(%(<div id="t" style="writing-mode:vertical-lr;#{style}">#{inner}</div>), ['#t']).first
    end

    it 'shrink-wraps the width to content instead of filling the container' do
      expect(vw('')[2]).to eq(40)                        # not the ~1024 a horizontal block would fill to
    end
    it 'clamps the shrink-wrapped width up to min-width' do
      expect(vw('min-width:70px')[2]).to eq(70)
    end
    it 'clamps the shrink-wrapped width down to max-width' do
      expect(vw('max-width:30px')[2]).to eq(30)
    end
    it 'floors then caps, min-width winning content and max-width capping it' do
      expect(vw('min-width:70px;max-width:150px')[2]).to eq(70)
    end
    it 'leaves an explicit width alone' do
      expect(vw('width:200px')[2]).to eq(200)
    end
    it 'centres a shrink-wrapped vertical block under auto horizontal margins' do
      x, _y, w = boxes('<div style="width:300px"><div id="t" style="writing-mode:vertical-lr;margin:0 auto"><div style="width:40px;height:90px"></div></div></div>', ['#t']).first
      expect([x, w]).to eq([130, 40])                    # (300 - 40) / 2 = 130
    end
  end

  # (CSS Sizing 4 §4.4: the transferred minimum over the transferred maximum, its own bounds over both. Chrome and Firefox.)
  it 'transfers a minimum and a maximum height through a ratio to an automatic width' do
    expect_boxes(
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;min-width:30px">ab</div></div>' =>
        [[0, 0, 30, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;overflow:hidden">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;margin:auto">ab</div></div>' =>
        [[19, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;min-height:41px;max-width:70px">ab</div></div>' =>
        [[0, 0, 70, 41]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;min-height:41px;padding:3px">ab</div></div>' =>
        [[0, 0, 88, 47]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:auto 2;min-height:41px;padding:3px;box-sizing:border-box">ab</div></div>' =>
        [[0, 0, 76, 41]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px">abcdef</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;min-height:0">abcdef</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px;display:flex;flex-direction:column"><div class="m" style="aspect-ratio:2;min-height:41px;align-self:start">ab</div></div>' =>
        [[0, 0, 82, 41]],
      '<div style="width:60px;display:flex;flex-direction:column"><div class="m" style="aspect-ratio:2;max-height:11px;align-self:start">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px;display:flow-root"><div class="m" style="aspect-ratio:2;max-height:11px;float:left">ab</div></div>' =>
        [[0, 0, 19, 11]],
      '<div style="width:60px;display:flex"><div class="m" style="aspect-ratio:2;max-height:11px;flex:1">ab</div></div>' =>
        [[0, 0, 60, 11]],
      '<div style="width:60px;display:flex"><div class="m" style="aspect-ratio:2;min-height:41px;flex:1">ab</div></div>' =>
        [[0, 0, 82, 41]],
      '<div style="width:60px;position:relative;height:60px"><div class="m" style="position:absolute;left:0;right:0;aspect-ratio:2;max-height:11px">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px;position:relative;height:60px"><div class="m" style="position:absolute;left:0;right:0;aspect-ratio:2;min-height:41px">ab</div></div>' =>
        [[0, 0, 82, 41]],
      '<div style="width:60px;height:100px"><div class="m" style="aspect-ratio:2;max-height:11%">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11%">ab</div></div>' =>
        [[0, 0, 60, 30]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;height:50%">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;width:100%">ab</div></div>' =>
        [[0, 0, 60, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;width:fit-content">ab</div></div>' =>
        [[0, 0, 19, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;width:max-content">ab</div></div>' =>
        [[0, 0, 19, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;display:flex">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;display:grid">ab</div></div>' =>
        [[0, 0, 22, 11]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:fit-content">ab</div></div>' =>
        [[0, 0, 60, 30]],
      '<div style="width:60px"><div class="m" style="aspect-ratio:2;max-height:11px;min-height:41px">ab</div></div>' =>
        [[0, 0, 82, 41]]
    )
  end

  # (CSS Sizing 3 §3.1, §5.1: `min-content`, `max-content` and `fit-content`, in every place a box is sized. Chrome and Firefox.)
  it 'bounds a width by the content, where a `min-width` or a `max-width` says so' do
    expect_boxes(
      '<div class="m" style="max-width:max-content">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="max-width:min-content">abc de</div>' =>
        [[0, 0, 29, 44]],
      '<div class="m" style="max-width:fit-content">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="min-width:max-content;width:10px">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="min-width:min-content;width:10px">abc de</div>' =>
        [[0, 0, 29, 44]],
      '<div class="m" style="min-width:fit-content;width:10px">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="max-width:max-content;padding:0 5px;box-sizing:border-box">abc de</div>' =>
        [[0, 0, 68, 22]],
      '<div class="m" style="max-width:max-content;padding:0 5px;margin:auto">abc de</div>' =>
        [[116, 0, 68, 22]],
      '<div class="m" style="max-width:max-content;float:left">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="max-width:min-content;float:left;clear:both">abc de</div>' =>
        [[0, 0, 29, 44]],
      '<div class="m" style="max-width:min-content;display:inline-block">abc de</div>' =>
        [[0, 0, 29, 44]],
      '<div class="m" style="max-width:max-content;display:flex"><div class="m">abc</div><div class="m">de</div></div>' =>
        [[0, 0, 48, 22], [0, 0, 29, 22], [29, 0, 19, 22]],
      '<div class="m" style="max-width:min-content;display:flex"><div class="m">abc de</div><div class="m">de</div></div>' =>
        [[0, 0, 48, 44], [0, 0, 29, 44], [29, 0, 19, 44]],
      '<div class="m" style="max-width:max-content;display:grid"><div class="m">abc</div><div class="m">de</div></div>' =>
        [[0, 0, 29, 44], [0, 0, 29, 22], [0, 22, 29, 22]],
      '<div style="display:flex"><div class="m" style="max-width:min-content">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex"><div class="m" style="max-width:max-content;flex:1">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="display:flex"><div class="m" style="min-width:max-content;flex:0 1 5px">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="display:flex;width:30px"><div class="m" style="min-width:min-content">abc de</div><div class="m" style="min-width:max-content">abc de</div></div>' =>
        [[0, 0, 29, 44], [29, 0, 58, 44]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="max-width:min-content">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="max-width:max-content">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="display:grid"><div class="m" style="max-width:max-content">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="max-width:min-content">abc de</div><div class="m">x</div></div>' =>
        [[0, 0, 29, 44], [29, 0, 271, 44]],
      '<div style="position:relative;height:30px"><div class="m" style="max-width:max-content;position:absolute;left:0;right:0">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="position:relative;height:30px"><div class="m" style="max-width:min-content;position:absolute">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="width:40px"><div class="m" style="max-width:fit-content">abc de</div></div>' =>
        [[0, 0, 40, 44]],
      '<div style="width:40px"><div class="m" style="min-width:fit-content;width:5px">abc de</div></div>' =>
        [[0, 0, 40, 44]],
      '<div style="width:40px"><div class="m" style="min-width:max-content">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div style="float:left"><div class="m" style="max-width:min-content">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="float:left"><div class="m" style="min-width:max-content;width:10px">abc de</div></div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="max-width:max-content;width:100%">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<div class="m" style="max-width:max-content;width:200px">abc de</div>' =>
        [[0, 0, 58, 22]],
      '<table class="m" style="max-width:min-content;border-spacing:0"><td style="padding:0">abc de</table>' =>
        [[0, 0, 29, 44]],
      '<table class="m" style="width:100%;max-width:max-content;border-spacing:0"><td style="padding:0">abc de</table>' =>
        [[0, 0, 58, 22]],
      '<img class="m" style="max-width:max-content;width:400px;height:5px">' =>
        [[0, 12, 0, 5]],
      '<canvas class="m" width=20 height=20 style="max-width:max-content;width:100%"></canvas>' =>
        [[0, 0, 20, 20]],
      '<canvas class="m" width=20 height=20 style="min-width:max-content;width:5px"></canvas>' =>
        [[0, 0, 20, 20]],
      '<button class="m" style="max-width:min-content;padding:0;border:0;font:inherit">abc de</button>' =>
        [[0, 0, 29, 44]]
    )
  end

  # (Chrome and Firefox.)
  it 'bounds it so in the boxes that size their content themselves, and where a ratio makes the height' do
    expect_boxes(
      '<div class="m" style="display:flex;height:100px;max-height:min-content"><div class="m">abc</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 29, 100]],
      '<div style="display:flex;flex-direction:column;height:10px"><div class="m" style="min-height:min-content">abc</div><div class="m" style="min-height:0">abc</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 0]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="max-width:max-content"><div class="m" style="width:50%">abc de</div></div></div>' =>
        [[0, 0, 58, 44], [0, 0, 29, 44]],
      '<div style="display:flex;max-width:max-content" class="m"><div class="m" style="flex:1">abc de</div><div class="m" style="flex:1">a</div></div>' =>
        [[0, 0, 67, 44], [0, 0, 34, 44], [34, 0, 34, 44]],
      '<div style="display:inline-flex" class="m"><div class="m" style="flex:0 1 50px;max-width:min-content">abc de</div></div>' =>
        [[0, 0, 29, 44], [0, 0, 29, 44]],
      '<div style="display:grid;grid-template-columns:auto auto;width:100px" class="m"><div class="m" style="min-width:max-content">abc de</div><div class="m">abc de</div></div>' =>
        [[0, 0, 100, 44], [0, 0, 58, 44], [58, 0, 42, 44]],
      '<div style="width:100px"><div class="m" style="max-width:max-content;width:100%;padding:10%">abc de</div></div>' =>
        [[0, 0, 78, 42]],
      '<div style="width:100px"><div class="m" style="max-width:fit-content;padding:10%">abc de fgh ij</div></div>' =>
        [[0, 0, 100, 64]],
      '<div style="width:100px"><div class="m" style="display:inline-block;max-width:max-content;width:500px">abc de fgh ij</div></div>' =>
        [[0, 0, 125, 22]],
      '<div style="width:100px"><div class="m" style="max-width:max-content"><div class="m" style="max-width:min-content">abc de fgh ij</div></div></div>' =>
        [[0, 0, 29, 88], [0, 0, 29, 88]],
      '<div style="width:100px;position:relative"><div class="m" style="max-width:fit-content;width:400px;position:absolute;left:20px">abc de fgh ij</div></div>' =>
        [[20, 0, 80, 44]],
      '<div style="width:100px;position:relative"><div class="m" style="max-width:fit-content;width:400px;position:absolute;left:20px;right:30px">abc de fgh ij</div></div>' =>
        [[20, 0, 50, 88]],
      '<table class="m" style="border-spacing:0"><caption class="m" style="max-width:min-content">ab cd</caption><td class="m" style="padding:0">abc de</table>' =>
        [[0, 0, 58, 66], [0, 0, 19, 44], [0, 44, 58, 22]],
      '<fieldset class="m" style="width:10px;margin:0;border:0;padding:0">abcd ef</fieldset>' =>
        [[0, 0, 38, 44]],
      '<div style="float:left;max-width:60px" class="m"><div class="m" style="min-width:max-content">abc de fgh</div></div>' =>
        [[0, 0, 60, 22], [0, 0, 96, 22]],
      '<div class="m" style="max-width:max-content;aspect-ratio:2;height:50px">a</div>' =>
        [[0, 0, 100, 50]],
      '<div class="m" style="max-width:max-content;aspect-ratio:2">abc de</div>' =>
        [[0, 0, 58, 29]],
      '<div class="m" style="max-width:max-content;contain:size;width:100px">abc de</div>' =>
        [[0, 0, 0, 0]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:min-content;align-self:start">abc de</div></div>' =>
        [[0, 0, 29, 14]]
    )
  end

  # In the block axis every intrinsic-size keyword is the content's height, the height an `auto` one would have (CSS Sizing 3
  # §3.2): a `min-height: min-content` box of a smaller declared height grows to its lines, a `max-height: max-content` one of a
  # larger one shrinks to them — a block, an inline block, a flex item, a grid item stretched or not. Chrome's figures; Firefox
  # takes the keywords for `auto` and `none`.
  it 'sizes a box by its content where its min-height or max-height is a keyword' do
    expect_boxes(
      '<div class="m" style="width:300px"><div class="m" style="height:40px;min-height:min-content">hello<br>world<br>foo</div></div>' =>
        [[0, 0, 300, 66], [0, 0, 300, 66]],
      '<div class="m" style="width:300px"><div class="m" style="height:400px;max-height:max-content">hello<br>world<br>foo</div></div>' =>
        [[0, 0, 300, 66], [0, 0, 300, 66]],
      '<div class="m" style="width:300px"><div class="m" style="height:400px;max-height:fit-content">hello<br>world<br>foo</div></div>' =>
        [[0, 0, 300, 66], [0, 0, 300, 66]],
      '<div class="m" style="width:300px"><div class="m" style="max-height:min-content;overflow:auto;height:300px">hello<br>world</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 44]],
      '<div class="m" style="display:flex;flex-direction:column;height:300px"><div class="m" style="flex:1;max-height:min-content">a<br>b</div></div>' =>
        [[0, 0, 300, 300], [0, 0, 300, 44]],
      '<div class="m" style="display:flex;flex-direction:column;height:10px"><div class="m" style="min-height:max-content;height:0">a<br>b</div></div>' =>
        [[0, 0, 300, 10], [0, 0, 300, 44]],
      '<div class="m" style="display:grid;height:300px"><div class="m" style="max-height:max-content">a<br>b</div></div>' =>
        [[0, 0, 300, 300], [0, 0, 300, 44]],
      '<div class="m" style="display:grid;height:10px;grid-template-rows:10px"><div class="m" style="min-height:max-content">a<br>b</div></div>' =>
        [[0, 0, 300, 10], [0, 0, 300, 44]],
      '<div class="m" style="width:300px"><div class="m" style="display:inline-block;height:400px;max-height:max-content">a<br>b</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 10, 44]],
      '<div class="m" style="width:300px"><div class="m" style="display:grid;height:400px;max-height:max-content">a<br>b</div></div>' =>
        [[0, 0, 300, 400], [0, 0, 300, 400]],
      '<div class="m" style="width:300px"><div class="m" style="height:400px;max-height:max-content;padding:5px;box-sizing:border-box">a<br>b</div></div>' =>
        [[0, 0, 300, 54], [0, 0, 300, 54]],
      '<div class="m" style="width:300px"><div class="m" style="height:4px;min-height:fit-content;border:3px solid">a<br>b</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 50]]
    )
  end

  # A keyword `min-height` or `max-height` of a box of block children is the height they come to, which a declared height
  # lays them out to tell all the same: Chrome's `height: 40px; min-height: min-content` block of three lines is as tall as
  # they are, an inline-block's and a grid item's likewise. (Firefox takes the keywords for `auto` and `none`.)
  it 'sizes a box of block children by them where its min-height or max-height is a keyword' do
    expect_boxes(
      '<div class="m" style="width:300px"><div class="m" style="height:40px;min-height:min-content"><div>a</div><div>b</div><div>c</div></div></div>' =>
        [[0, 0, 300, 66], [0, 0, 300, 66]],
      '<div class="m" style="width:300px"><div class="m" style="height:400px;max-height:max-content"><div>a</div><div>b</div><div>c</div></div></div>' =>
        [[0, 0, 300, 66], [0, 0, 300, 66]],
      '<div class="m" style="width:300px"><div class="m" style="display:inline-block;height:10px;min-height:fit-content"><div>a</div><div>b</div></div></div>' =>
        [[0, 0, 300, 44], [0, 0, 10, 44]],
      '<div class="m" style="display:grid;grid-template-rows:10px;width:300px"><div class="m" style="min-height:max-content"><p>a</p><p>b</p></div></div>' =>
        [[0, 0, 300, 10], [0, 0, 300, 92]],
      '<div class="m" style="width:300px"><div class="m" style="height:10px;min-height:max-content;padding:3px"><div>a</div><div>b</div></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 50]]
    )
  end

  # `stretch` (and `-webkit-fill-available`) is the containing block's room less the box's margins, its border box (CSS Sizing 4
  # §3.1: the stretch-fit size): a 400px block of `max-width: stretch` with 10px margins in 200px is 180 wide, a 20px one of
  # `min-width: stretch` 180 too, a float, a flex item, an inline block and an out-of-flow box alike — and in a shrink-to-fit
  # container it bounds nothing of the container's size. Chrome's figures; Firefox does not know the keyword on these.
  it 'bounds a box by the room it is in where its min-width or max-width is stretch' do
    expect_boxes(
      '<div class="m" style="width:200px"><div class="m" style="max-width:stretch;width:400px;margin:0 10px">x</div></div>' =>
        [[0, 0, 200, 22], [10, 0, 180, 22]],
      '<div class="m" style="width:200px"><div class="m" style="float:left;max-width:stretch;width:400px;margin:0 10px">x</div></div>' =>
        [[0, 0, 200, 0], [10, 0, 180, 22]],
      '<div class="m" style="display:flex;width:200px"><div class="m" style="max-width:stretch;width:400px;flex-shrink:0;margin:0 10px">x</div></div>' =>
        [[0, 0, 200, 22], [10, 0, 180, 22]],
      '<div class="m" style="width:200px"><div class="m" style="max-width:-webkit-fill-available;width:400px;padding:0 5px">x</div></div>' =>
        [[0, 0, 200, 22], [0, 0, 200, 22]],
      '<div class="m" style="width:200px"><div class="m" style="min-width:stretch;width:20px;margin:0 10px">x</div></div>' =>
        [[0, 0, 200, 22], [10, 0, 180, 22]],
      '<div class="m" style="width:200px"><div class="m" style="min-width:stretch;width:20px;padding:0 5px;border:2px solid">x</div></div>' =>
        [[0, 0, 200, 26], [0, 0, 200, 26]],
      '<div class="m" style="width:200px"><div class="m" style="min-width:stretch;width:20px;padding:0 5px;box-sizing:border-box">x</div></div>' =>
        [[0, 0, 200, 22], [0, 0, 200, 22]],
      '<div class="m" style="width:200px"><div class="m" style="display:inline-block;max-width:stretch;width:400px">x</div></div>' =>
        [[0, 0, 200, 22], [0, 0, 200, 22]],
      '<div class="m" style="display:inline-block"><div class="m" style="min-width:stretch">x</div><div class="m" style="width:50px">y</div></div>' =>
        [[0, 0, 50, 44], [0, 0, 50, 22], [0, 22, 50, 22]],
      '<div class="m" style="width:200px;position:relative;height:50px"><div class="m" style="position:absolute;left:10px;max-width:stretch;width:400px">x</div></div>' =>
        [[0, 0, 200, 50], [10, 0, 190, 22]],
      # (…a length once it has its room, which no ratio makes of a height: a content keyword's is, `stretch`'s not)
      '<div class="m" style="width:200px"><div class="m" style="aspect-ratio:1;height:50px;min-width:stretch"></div></div>' =>
        [[0, 0, 200, 50], [0, 0, 200, 50]],
      '<div class="m" style="width:200px"><div class="m" style="aspect-ratio:1;height:300px;max-width:stretch"></div></div>' =>
        [[0, 0, 200, 300], [0, 0, 200, 300]],
      '<div class="m" style="width:200px"><div class="m" style="float:left;aspect-ratio:1;height:50px;min-width:stretch"></div></div>' =>
        [[0, 0, 200, 0], [0, 0, 200, 50]]
    )
  end

  # "Furthermore, the inner size is always floored at zero" (CSS Box Sizing 3 §3.1): a border box is its padding and borders
  # at least, a flex or grid container's as a block's.
  it 'keeps a box capped below its padding and borders as tall as they are, whatever lays its content out' do
    capped = 'padding:10px;border:1px solid;max-height:5px;box-sizing:border-box'
    expect_boxes(
      %(<div class="m" style="display:block;#{capped}"><div class="m">x</div></div>) =>
        [[0, 0, 300, 22], [11, 11, 278, 22]],
      %(<div class="m" style="display:grid;#{capped}"><div class="m">x</div></div>) =>
        [[0, 0, 300, 22], [11, 11, 278, 22]],
      %(<div class="m" style="display:flex;#{capped}"><div class="m">x</div></div>) =>
        [[0, 0, 300, 22], [11, 11, 10, 0]],
      %(<div class="m" style="display:flex;flex-direction:column;#{capped}"><div class="m">x</div></div>) =>
        [[0, 0, 300, 22], [11, 11, 278, 22]],
      %(<div class="m" style="display:grid"><div class="m" style="display:block;#{capped}"><div class="m">x</div></div></div>) =>
        [[0, 0, 300, 22], [0, 0, 300, 22], [11, 11, 278, 22]]
    )
  end
  # The width available to a shrink-to-fit box is the containing block's less its margins (CSS 2.2 §10.3.7, §10.3.9),
  # whatever makes it shrink. Chrome's and Firefox's figures.
  it 'shrinks a box to the room its margins leave' do
    text = 'aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp qq rr'
    expect_boxes(
      %(<div class="m" style="float:left;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<div class="m" style="position:absolute;margin:0 20px">#{text}</div>) =>
        [[20, 0, 509, 22]],
      %(<div class="m" style="width:fit-content;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<div class="m" style="display:inline-block;margin:0 2px">#{text}</div>) =>
        [[2, 0, 296, 44]],
      %(<div class="m" style="display:inline-flex;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<div class="m" style="display:inline-grid;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<div class="m" style="position:relative;width:200px;height:20px"><div class="m" style="position:absolute;margin:0 20px">#{text}</div></div>) =>
        [[0, 0, 200, 20], [20, 0, 160, 88]],
      %(<div class="m" style="position:relative;width:200px;height:20px"><div class="m" style="position:absolute;margin:0 20px;right:0">#{text}</div></div>) =>
        [[0, 0, 200, 20], [20, 0, 160, 88]],
      %(<div class="m" style="display:inline-table;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<div class="m" style="display:inline-block;margin:0 -20px">#{text}</div>) =>
        [[-20, 0, 340, 44]],
      %(<div class="m" style="display:inline-block;margin:0 10%">#{text}</div>) =>
        [[30, 0, 240, 66]],
      %(<div class="m" style="display:inline-block;width:fit-content;margin:0 20px">#{text}</div>) =>
        [[20, 0, 260, 44]],
      %(<fieldset class="m" style="display:inline-block">#{text}</fieldset>) =>
        [[2, 0, 296, 64]]
    )
  end
  # …and one with neither inset given to the room past its static position: "set 'left' to the static position" (§10.3.7).
  # Chrome's and Firefox's figures.
  it 'shrinks an out-of-flow box to the room past its static position' do
    expect_boxes(
      '<div class="m" style="width:200px;position:relative;height:50px;text-align:center"><div class="m" style="position:absolute">some text that is long enough to wrap in it</div></div>' =>
        [[0, 0, 200, 50], [0, 0, 200, 66]],
      '<div class="m" style="width:200px;position:relative;height:50px;direction:rtl">abcdef <span class="m" style="position:absolute;margin-right:-20px">some text that is long enough to wrap in it</span></div>' =>
        [[0, 0, 200, 50], [0, 0, 162, 66]],
      '<div class="m" style="width:200px;position:relative;height:50px;padding-left:30px"><div class="m" style="position:absolute;margin:0 10px">some text that is long enough to wrap in it</div></div>' =>
        [[0, 0, 230, 50], [40, 0, 180, 66]],
      '<div class="m" style="width:60px;position:relative;height:50px"><div style="padding-left:50px"><div class="m" style="position:absolute">some text that is long enough to wrap in it</div></div></div>' =>
        [[0, 0, 60, 50], [50, 0, 58, 198]],
      '<div class="m" style="width:200px;position:relative;height:50px;text-align:center"><span class="m" style="position:absolute">some text that is long enough to wrap in it</span></div>' =>
        [[0, 0, 200, 50], [100, 0, 100, 110]],
      '<div class="m" style="width:200px;position:relative;height:50px;text-align:center">ab<span class="m" style="position:absolute">some text that is long enough to wrap in it</span></div>' =>
        [[0, 0, 200, 50], [110, 0, 90, 132]],
      '<div class="m" style="width:200px;position:relative;height:50px;display:flex;justify-content:center"><div class="m" style="position:absolute;margin:0 10px">some text that is long enough to wrap in it</div></div>' =>
        [[0, 0, 200, 50], [10, 0, 180, 66]],
      '<div class="m" style="width:200px;position:relative;height:50px"><div style="overflow:auto;width:100px;margin-left:60px"><div class="m" style="position:absolute;width:fit-content">some text that is long enough to wrap in it</div></div></div>' =>
        [[0, 0, 200, 50], [60, 0, 140, 66]],
      '<div style="width:200px;position:relative;height:80px"><div class="m" style="display:flex;margin:0 10px 0 40px;padding:0 15px"><div class="m" style="position:absolute">some text that is long enough to wrap in it</div></div></div>' =>
        [[40, 0, 150, 0], [55, 0, 145, 66]],
      '<div style="width:200px;position:relative;height:80px"><div class="m" style="display:flex;margin:0 10px 0 40px;direction:rtl"><div class="m" style="position:absolute">some text that is long enough to wrap in it</div></div></div>' =>
        [[40, 0, 150, 0], [0, 0, 190, 66]],
      '<div style="width:200px;position:relative;height:80px"><div class="m" style="display:grid;margin:0 10px 0 40px"><div class="m" style="position:absolute">some text that is long enough to wrap in it</div></div></div>' =>
        [[40, 0, 150, 0], [40, 0, 160, 66]]
    )
  end

  # `width: stretch` (and `-webkit-fill-available`) makes the margin box as wide as the room it is in, whatever box it is (CSS
  # Sizing 3 §4.2). Chrome's figures; Firefox's too, which knows the prefixed spelling alone.
  it 'fills the room a box is in with its width where that is stretch' do
    expect_boxes(
      '<div style="width:200px"><span class="m" style="display:inline-block;width:stretch;margin:0 5px;padding:0 3px">aa</span></div>' =>
        [[5, 0, 190, 22]],
      '<div style="width:200px"><button class="m" style="width:-webkit-fill-available;border:0;margin:0">aa</button></div>' =>
        [[0, 4, 200, 17]],
      '<div style="width:200px"><div class="m" style="float:left;width:stretch;margin:0 3px">aa</div></div>' =>
        [[3, 0, 194, 22]],
      '<div style="width:200px;position:relative;height:50px"><div class="m" style="position:absolute;left:10px;width:stretch;margin:0 3px">aa</div></div>' =>
        [[13, 0, 184, 22]],
      '<div style="width:200px"><table class="m" cellspacing="0" cellpadding="0" style="width:stretch"><tr><td>aa</td></tr></table></div>' =>
        [[0, 0, 200, 22]],
      '<div style="width:200px;display:flex"><div class="m" style="width:stretch;margin:0 3px">aa</div><div class="m">bb</div></div>' =>
        [[3, 0, 175, 22], [181, 0, 19, 22]],
      '<div style="width:200px;display:flex;flex-direction:column;align-items:center"><div class="m" style="width:stretch;margin:0 3px">aa</div></div>' =>
        [[3, 0, 194, 22]],
      '<div style="width:200px;display:grid;justify-items:center;grid-template-columns:100px 1fr"><div class="m" style="width:stretch;margin:0 3px">aa</div></div>' =>
        [[3, 0, 94, 22]],
      '<div class="m" style="float:left"><div class="m" style="display:inline-block;width:stretch">aa</div><div>bbbb</div></div>' =>
        [[0, 0, 38, 44], [0, 0, 38, 22]],
      '<div style="width:200px"><div style="float:left;width:50px;height:30px"></div><div class="m" style="width:stretch;overflow:hidden">aa</div></div>' =>
        [[50, 0, 150, 22]]
    )
  end

  # …and `height: stretch` as tall as that where a percentage would find a height, and is `auto` where none would — the line's, for
  # a flex item stretched to it.
  it 'fills the room a box is in with its height where that is stretch' do
    expect_boxes(
      '<div style="height:100px;padding:1px"><div class="m" style="height:stretch;margin:5px;padding:2px">aa</div></div>' =>
        [[6, 6, 288, 90]],
      '<div style="height:100px;overflow:hidden"><div class="m" style="height:stretch;margin:5px 0">aa</div></div>' =>
        [[0, 5, 300, 90]],
      '<div style="height:100px"><div class="m" style="height:stretch;box-sizing:border-box;padding:5px"><div class="m" style="height:50%"></div></div></div>' =>
        [[0, 0, 300, 100], [5, 5, 290, 45]],
      '<div><div class="m" style="height:stretch;margin:5px 0">aa</div></div>' =>
        [[0, 5, 300, 22]],
      '<div style="height:100px;position:relative"><div class="m" style="position:absolute;top:10px;height:stretch;margin:5px">aa</div></div>' =>
        [[5, 15, 19, 80]],
      '<div style="height:100px;display:flex;align-items:center"><div class="m" style="height:stretch;margin:5px">aa</div></div>' =>
        [[5, 5, 19, 90]],
      '<div style="height:100px;display:flex;flex-direction:column"><div class="m" style="height:stretch;margin:5px">aa</div><div class="m">bb</div></div>' =>
        [[5, 5, 290, 68], [0, 78, 300, 22]],
      '<div style="display:flex"><div class="m" style="height:stretch;margin:5px">aa</div><div style="height:60px"></div></div>' =>
        [[5, 5, 19, 50]],
      '<div style="display:grid;align-items:center;grid-template-rows:60px"><div class="m" style="height:stretch;margin:5px">aa</div></div>' =>
        [[5, 5, 290, 50]],
      '<div style="height:100px;overflow:hidden"><div class="m" style="min-height:stretch;margin:5px">aa</div></div>' =>
        [[5, 5, 290, 90]],
      '<div style="height:30px;overflow:hidden"><div class="m" style="max-height:stretch;margin:5px 0"><div style="height:50px"></div></div></div>' =>
        [[0, 5, 300, 20]],
      '<div style="height:200px"><div style="height:stretch"><div class="m" style="position:relative;top:50%;height:20px"></div></div></div>' =>
        [[0, 100, 300, 20]],
      '<table cellspacing="0" cellpadding="0"><tr><td style="height:60px"><div class="m" style="height:stretch">aa</div></td></tr></table>' =>
        [[0, 0, 19, 60]]
    )
  end

  # §4.2: a block's margin counts for none where it would collapse with that of the box it is in, one with no border or padding
  # on that side and no formatting context of its own. Chrome's figures; Firefox takes the margins off all the same (90).
  it 'counts no margin that would collapse against a stretch height' do
    expect_boxes(
      '<div style="height:100px"><div class="m" style="height:stretch;margin:5px">aa</div></div>' =>
        [[5, 5, 290, 100]],
      '<div style="height:100px;border-top:1px solid"><div class="m" style="height:stretch;margin:5px">aa</div></div>' =>
        [[5, 6, 290, 95]]
    )
  end

  # CSS Sizing 4 §4: a ratio makes the inline size of a box of a vertical writing mode of its block size and the other way about,
  # no smaller than its content; `min-height: min-content` is the height it makes; a border box squashed to its borders has the
  # ratio of those; and a drop-down is no narrower than its options. Chrome's and Firefox's figures.
  it 'sizes boxes by their aspect ratio' do
    expect_boxes(
      '<div class="m" style="writing-mode:vertical-lr;height:100px;aspect-ratio:1/2"><div style="width:100px"></div></div>' =>
        [[0, 0, 100, 100]],
      '<div class="m" style="writing-mode:vertical-lr;width:100px;aspect-ratio:2"><div style="height:100px"></div></div>' =>
        [[0, 0, 100, 100]],
      '<div style="width:100px;height:60px;position:relative"><div class="m" style="aspect-ratio:2;position:absolute;left:0;right:0;top:0;writing-mode:vertical-lr"></div></div>' =>
        [[0, 0, 100, 50]],
      '<div class="m" style="min-height:min-content;width:100px;aspect-ratio:4"><div style="height:50px"></div></div>' =>
        [[0, 0, 100, 25]],
      '<img class="m" style="display:block;box-sizing:border-box;border:20px solid;aspect-ratio:2;height:20px" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7">' =>
        [[0, 0, 80, 40]],
      '<select class="m" style="display:block;height:50px;aspect-ratio:1;margin:0;padding:0;border:0;font:16px monospace;appearance:none"><option>aaaaaaaaaaaa</option></select>' =>
        [[0, 0, 116, 50]]
    )
  end

  # HTML §15.4.3: a canvas's natural ratio is of the integers its `width` and `height` parse as. Chrome's and Firefox's figures.
  it 'makes the ratio of a canvas of the integers its attributes are' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><canvas width="50%" height="25"></canvas><canvas width="50.5" height="25px"></canvas><canvas width="-5" height="25"></canvas>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("canvas")].map((c) => getComputedStyle(c).aspectRatio)')).to eq(['auto 50 / 25', 'auto 50 / 25', 'auto'])
  end

  # CSS 2 §8.3.1: a `stretch` height that comes to nothing keeps the margins of an empty box apart no more than an `auto` one.
  # Chrome's and Firefox's figures.
  it 'collapses the margins of a box through a stretch height of nothing' do
    expect_boxes(
      '<p class="m" style="margin:0;height:5px"></p><div class="m" style="margin:20px 0;height:stretch"></div><p class="m" style="margin:0;height:5px"></p>' =>
        [[0, 0, 300, 5], [0, 25, 300, 0], [0, 25, 300, 5]],
      '<p class="m" style="margin:0;height:5px"></p><div class="m" style="margin:20px 0;min-height:stretch"></div><p class="m" style="margin:0;height:5px"></p>' =>
        [[0, 0, 300, 5], [0, 25, 300, 0], [0, 25, 300, 5]],
      '<p class="m" style="margin:0;height:5px"></p><div class="m" style="margin:20px 0;height:-webkit-fill-available"><div style="height:7px"></div></div><p class="m" style="margin:0;height:5px"></p>' =>
        [[0, 0, 300, 5], [0, 25, 300, 7], [0, 52, 300, 5]],
      '<div style="height:40px"><p class="m" style="margin:0;height:5px"></p><div class="m" style="margin:20px 0;height:stretch"></div><p class="m" style="margin:0;height:5px"></p></div>' =>
        [[0, 0, 300, 5], [0, 25, 300, 40], [0, 85, 300, 5]]
    )
  end
end
