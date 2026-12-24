# frozen_string_literal: true
# Native layout — GRID (§12). Native COMPUTES every grid: it sizes the columns itself — px / % / fr, and the
# intrinsic tracks from the items' min/max-content, which it measures itself — runs the row-major placement
# (content rows or `grid-auto-rows`), and lays each item out at its track width; an out-of-flow item is placed
# as a block's abspos child is.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'

RSpec.describe 'native layout grid' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layout(body) = expect_layout_golden(body)

  # Lay `body` out and hand the session back for the ONE figure the example is really about — which a golden
  # cannot supply when it was recorded with the rule wrong.
  def laid_out_session(body)
    session = simulated_session(page(body))
    session.visit '/'
    session
  end

  # The figure Chrome measures for the width of the box marked `id="g"`. A golden holds whatever it was recorded
  # with, so it cannot say the grid's intrinsic answer is the wrong one; Chrome can. The tolerance is for Chrome's
  # LayoutUnit: it snaps every figure to 1/64 px, so a track carrying a fraction can land 1/128 px off ours
  # (80.8828125 against Chrome's 80.890625) — one snap, never more, so anything wider is a real difference.
  # …within 0.01px, which is tight enough that a real track-sizing difference cannot hide in it. `tol` is for
  # the one case native cannot meet: a figure the §12.7 `fr` arithmetic MULTIPLIES. Native measures
  # text from the font file's own advances and lands a hair under Chrome's rounding (54.664 against 54.671875
  # here), and doubling the share doubles the gap — 0.0156, not 0.0078. A SHARED divergence, so no sweep sees
  # it; widen it only where the arithmetic explains the number, never to make a figure fit.
  def expect_chrome_width(body, chrome_w, tol = 0.01)
    w = laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().width")
    expect(w).to be_within(tol).of(chrome_w), "#{body}: #{w}, Chrome #{chrome_w}"
  end

  # …the marked box's own rect against CHROME's (`#m`, where `expect_chrome_width` reads the container `#g`).
  # Within 0.01 like the width helper: these are whole-pixel answers, not sub-pixel glyph advances.
  def expect_chrome_box(body, chrome)
    js = <<~JS
      (() => {
        const b = document.getElementById('m').getBoundingClientRect();
        return [b.x, b.y, b.width, b.height];
      })()
    JS
    got = laid_out_session(body).evaluate_script(js)
    got.each_with_index do |v, i|
      expect(v).to be_within(0.01).of(chrome[i]), "#{body}: #{got.inspect}, Chrome #{chrome.inspect}"
    end
  end

  # …and a child that generates NO BOX is no grid ITEM either: a `<link>` or `<meta>` in the body is
  # `display: none` from the UA STYLESHEET, which the hide cascade did not resolve (see the flex spec). What
  # says so is the COLUMN the next item lands in — its WIDTH is 40 whether or not the metadata took a slot,
  # since it would simply wrap to the next row.
  it 'makes no grid item of a child that generates no box' do
    ['<link rel="stylesheet">', '<meta name="x">', '<div style="display:none"></div>'].each do |boxless|
      body = %(<div style="width:300px"><div style="display:grid;grid-template-columns:40px 40px"><div>a</div>#{boxless}<div id="g">b</div></div></div>)
      box = laid_out_session(body).evaluate_script("(b => [b.x, b.y])(document.getElementById('g').getBoundingClientRect())")
      expect(box).to eq([40, 0]), "#{body}: #{box.inspect}, Chrome [40, 0]"
    end
  end

  # An intrinsic-size KEYWORD width on a grid item is its own content measured against its AREA — `fit-content`
  # the area's room clamped between its min- and max-content. `measure_grid` sizes it from the area, so the
  # pin cannot be measured before the tracks. Chrome's widths.
  it 'sizes a keyword-width grid item from its content against its area' do
    {
      '<div style="display:grid;grid-template-columns:50% 50%"><div id="m" style="width:fit-content">aa bb cc dd ee ff</div><div>zz</div></div>' => 150,
      '<div style="display:grid;grid-template-columns:100px auto"><div id="m" style="width:max-content">aa bb cc</div><div>zz</div></div>'      => 76.8125,
      '<div style="display:grid;grid-template-columns:1fr 2fr"><div id="m" style="width:min-content;margin:0 5px">aa bb cc</div><div>zz</div></div>' => 19.203125
    }.each do |grid, chrome_w|
      body = %(<div style="width:300px;font:16px monospace">#{grid}</div>)
      expect_layout(body)
      session = simulated_session(page(body)); session.visit '/'
      expect(session.evaluate_script("document.getElementById('m').getBoundingClientRect().width")).to be_within(0.05).of(chrome_w)
    end
  end
  it 'matches a fixed 2-column grid with a gap' do
    expect_layout('<div style="display:grid;grid-template-columns:100px 100px;gap:10px;width:300px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
  end
  it 'matches fr-unit columns' do
    expect_layout('<div style="display:grid;grid-template-columns:1fr 2fr;gap:8px;width:320px"><div style="height:25px">a</div><div style="height:25px">b</div></div>')
  end
  it 'matches three columns wrapping to a second row (auto row heights)' do
    expect_layout('<div style="display:grid;grid-template-columns:80px 80px 80px;gap:6px;width:260px"><div style="height:20px">1</div><div style="height:40px">2</div><div style="height:15px">3</div><div style="height:30px">4</div></div>')
  end
  it 'matches a column-spanning item' do
    expect_layout('<div style="display:grid;grid-template-columns:60px 60px 60px;gap:10px;width:220px"><div style="grid-column:span 2;height:20px">wide</div><div style="height:20px">c</div><div style="height:20px">d</div></div>')
  end
  it 'matches items carrying margins' do
    expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:220px"><div style="height:20px;margin:6px 8px">a</div><div style="height:20px">b</div></div>')
  end
  it 'matches items with block-flow subtrees' do
    expect_layout('<div style="display:grid;grid-template-columns:120px 120px;gap:10px;width:260px"><div><div style="height:20px;margin:5px"></div><div style="height:30px"></div></div><div style="height:40px">x</div></div>')
  end
  it 'matches a row-gap distinct from the column-gap' do
    expect_layout('<div style="display:grid;grid-template-columns:70px 70px;gap:4px 24px;width:200px"><div style="height:20px">a</div><div style="height:20px">b</div><div style="height:20px">c</div><div style="height:20px">d</div></div>')
  end
  it 'matches an explicit grid row height' do
    expect_layout('<div style="display:grid;grid-template-columns:80px 80px;grid-auto-rows:50px;gap:6px;width:180px"><div>a</div><div>b</div><div>c</div><div>d</div></div>')
  end
  it 'matches a grid nested as a block child' do
    expect_layout('<div style="width:400px;padding:8px"><div style="height:15px"></div><div style="display:grid;grid-template-columns:90px 90px;gap:10px"><div style="height:20px">a</div><div style="height:30px">b</div></div></div>')
  end
  it 'matches a grid item that is itself a flex container' do
    expect_layout('<div style="display:grid;grid-template-columns:150px 150px;gap:10px;width:320px"><div style="display:flex;gap:5px"><div style="width:40px;height:20px"></div><div style="width:40px;height:30px"></div></div><div style="height:40px">y</div></div>')
  end
  it 'matches an absolutely-positioned grid child placed at the static corner' do
    expect_layout('<div style="display:grid;position:relative;grid-template-columns:100px 100px;gap:10px;width:220px;height:120px"><div style="height:20px">a</div><div style="height:20px">b</div><div style="position:absolute;top:5px;left:5px;width:30px;height:30px">p</div></div>')
  end

  # A grid item's horizontal auto margins are resolved against its track.
  it 'matches a grid item with a horizontal auto margin (centred in its track)' do
    expect_layout('<div style="display:grid;grid-template-columns:200px;width:220px"><div style="width:100px;height:20px;margin:0 auto">a</div></div>')
  end
  # …and an `auto` margin of one is 0 to `getComputedStyle`, where CSSOM has the used one: Chrome and Firefox.
  it 'reports an auto margin of a grid item as 0' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<div style="display:grid;width:300px"><p id="p" style="width:100px;margin:0 10% 0 auto">a</p></div>']] })
    session.visit '/'
    expect(session.evaluate_script("['marginLeft', 'marginRight'].map((p) => getComputedStyle(document.getElementById('p'))[p])")).to eq(%w[0px 30px])
  end
  it 'matches two grid items each auto-margin-centred in their tracks' do
    expect_layout('<div style="display:grid;grid-template-columns:150px 150px;gap:10px;width:320px"><div style="width:80px;height:20px;margin:0 auto">a</div><div style="width:60px;height:20px;margin-left:auto">b</div></div>')
  end
  # A grid nested inside a flex container is a (blockified) grid flex item — computed within its flexed box.
  it 'matches a grid nested inside a flex container (grid flex item)' do
    expect_layout('<div style="display:flex;gap:10px;width:420px"><div style="display:grid;grid-template-columns:80px 80px;gap:6px;width:180px"><div style="height:20px">a</div><div style="height:30px">b</div></div><div style="width:100px;height:40px">z</div></div>')
  end

  # A GRID ITEM that is itself an auto-height flex container with min/max-height: the grid item keeps its min/max-height
  # and its auto height, its line the container's content clamped by them (§9.4 step 15) and its items aligned in that
  # line — NOT in the track-fitted box.
  it 'matches a grid-item flex row whose min-height floors it, items centred in the floored line' do
    expect_layout('<div style="display:grid;grid-template-columns:100px;width:100px"><div style="display:flex;align-items:center;min-height:30px"><div style="width:30px;height:20px"></div></div></div>')
  end
  it 'matches a grid-item flex row whose max-height caps it while its taller content overflows' do
    expect_layout('<div style="display:grid;grid-template-columns:100px;width:100px"><div style="display:flex;align-items:center;max-height:20px"><div style="width:30px;height:60px"></div></div></div>')
  end

  # …and under a DECLARED row (`grid-auto-rows`), where the row is the auto-height item's border box: clamped by the
  # item's min/max-height FIRST, then its items aligned in that — Chrome puts a `max-height: 20px` flex item's
  # `flex-end` content at -2 and a `min-height: 60px` one's at 38; aligning in the 40px row and clamping after
  # puts both at 18. Chrome's figures.
  it 'clamps a row-imposed flex item by its min/max-height before aligning its items' do
    {
      'max-height:20px' => -2, 'min-height:60px' => 38, 'min-height:10px' => 18
    }.each do |decl, y|
      grid = '<div style="font:16px monospace;width:300px"><div style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:40px">'
      body = %(#{grid}<div style="display:flex;#{decl};align-items:flex-end"><span id="m">f</span></div><div>z</div></div></div>)
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(y), decl
    end
  end

  # An absolute / fixed grid container is out of flow, and lays out natively.
  it 'matches an absolutely-positioned grid container in a relative parent' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;top:10px;left:10px;display:grid;grid-template-columns:50px 50px;gap:6px"><div style="height:20px">a</div><div style="height:30px">b</div></div></div>')
  end
  # A FLOATED one lays out natively too. Its auto width is §10.3.5 shrink-to-fit, which is what every other
  # content-sized box gets.
  it 'lays out a floated grid container natively' do
    expect_layout('<div style="width:400px"><div style="float:left;display:grid;grid-template-columns:50px 50px"><div style="height:20px">a</div></div><div style="height:20px"></div></div>')
    # …an AUTO width is the case that matters — the float's own shrink-to-fit rather than the room it sits in —
    # and the band it leaves has to be right for the line beside it, which only a box on that line can show.
    expect_layout('<div style="width:400px"><div style="float:right;display:grid;grid-template-columns:auto auto"><div style="height:12px">aa</div><div style="height:12px">bb</div></div>text beside it <span style="display:inline-block;width:3px;height:3px"></span></div>')
    expect_layout('<div style="width:400px"><div style="float:left;display:inline-grid;grid-template-columns:30px 30px;max-width:40px"><div style="height:9px">a</div><div style="height:9px">b</div></div><div style="clear:both;height:9px"></div></div>')
  end
  # …and a float whose grid holds BARE TEXT is no different: the run is an anonymous ITEM (§4) with a box of
  # its own, so the grid algorithm sizes the column from it exactly as from a wrapped one. BOTH spellings, and the
  # same number for each: that the two agree is the whole claim, and it is a Chrome number besides (63.53125, taken
  # at this file's own default font), so a future change that quietly sizes both wrong cannot pass by the two
  # still matching each other.
  it 'sizes a float\'s grid from its anonymous item, exactly as from a wrapped one' do
    anon = '<div style="width:400px"><div id="g" style="float:left;display:grid;grid-template-columns:auto auto">bare text<div style="height:9px">b</div></div><div style="height:9px"></div></div>'
    item = anon.sub('>bare text<', '><span>bare text</span><')
    [anon, item].each do |body|
      expect_layout(body)
      expect_chrome_width(body, 63.53125)
    end
  end

  # An `inline-grid` that is a flex / grid ITEM is BLOCKIFIED to `grid` (§4), so it lays out as a block-level
  # grid container. Mirrors the inline-flex item.
  it 'matches an inline-grid flex item' do
    expect_layout('<div style="display:flex;width:300px"><div style="display:inline-grid;grid-template-columns:60px 60px;gap:4px"><span>a</span><span>b</span><span>c</span><span>d</span></div><div>sibling</div></div>')
  end
  it 'matches an inline-grid item nested in a grid' do
    expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:300px"><div style="display:inline-grid;grid-template-columns:40px 40px"><span>x</span><span>y</span></div><div>b</div></div>')
  end
  it 'matches an inline-grid flex item in a column container' do
    expect_layout('<div style="display:flex;flex-direction:column;width:200px;height:200px"><div style="display:inline-grid;grid-template-columns:50px 50px"><span>a</span><span>b</span></div></div>')
  end
  # A STANDALONE inline-grid is an atomic inline whose own container native lays out, at the line's
  # shrink-to-fit.
  it 'lays out a standalone inline-grid atomic itself' do
    expect_layout('<div style="width:300px">text <span style="display:inline-grid;grid-template-columns:30px 30px"><div>x</div><div>y</div></span> more text wrapping onward past the edge</div>')
    # …one holding an ANONYMOUS item included: its shrink-to-fit is an intrinsic measure, and the run is an item
    # the grid algorithm sizes a column from like any other.
    expect_layout('<div style="width:300px">text <span style="display:inline-grid;grid-template-columns:30px 30px">x<div>y</div></span> more text wrapping onward past the edge</div>')
  end
  # …and an inline-grid FLEX ITEM is a grid: a flex item is blockified, so nothing here is inline. A
  # `position: sticky` on it is in flow and needs nothing of its own.
  it 'matches an inline-grid flex item, positioned or not' do
    ['position:sticky;top:0;', 'position:relative;', ''].each do |pos|
      expect_layout(%(<div style="display:flex;width:300px"><div style="display:inline-grid;#{pos}grid-template-columns:50px"><span>a</span></div></div>))
    end
  end

  # ── Native COMPUTE path (Phase 1a) ──────────────────────────────────────────────────────────────────────
  # measure_grid sizes the columns itself (fixed / % / plain fr) from the marshalled template + gaps, runs the
  # row-major placement, and lays each item out at its track width (rows are content-height).
  describe 'native column-track compute' do
    it 'matches fixed-px columns' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:300px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches fr columns splitting the free space' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:300px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches a fixed column beside an fr column' do
      expect_layout('<div style="display:grid;grid-template-columns:200px 1fr;width:500px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches weighted fr columns' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 2fr;gap:8px;width:320px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches percentage columns' do
      expect_layout('<div style="display:grid;grid-template-columns:25% 75%;width:400px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches three columns wrapping to a second row with independent row/column gaps' do
      expect_layout('<div style="display:grid;grid-template-columns:80px 80px 80px;gap:10px 20px;width:280px"><div style="height:20px">1</div><div style="height:40px">2</div><div style="height:15px">3</div><div style="height:30px">4</div></div>')
    end
    it 'matches a spanning item (grid-column: span 2)' do
      expect_layout('<div style="display:grid;grid-template-columns:60px 60px 60px;gap:10px;width:200px"><div style="grid-column:span 2;height:20px">wide</div><div style="height:20px">c</div><div style="height:25px">d</div></div>')
    end
    it 'matches an explicit column-start placement' do
      expect_layout('<div style="display:grid;grid-template-columns:50px 50px 50px;width:150px"><div style="grid-column-start:2;height:20px">b</div><div style="height:30px">c</div></div>')
    end
    it 'matches repeat() fr columns' do
      expect_layout('<div style="display:grid;grid-template-columns:repeat(3,1fr);gap:8px;width:320px"><div style="height:20px">1</div><div style="height:30px">2</div><div style="height:15px">3</div></div>')
    end
    it 'matches repeat(auto-fill) fixed columns' do
      expect_layout('<div style="display:grid;grid-template-columns:repeat(auto-fill,80px);gap:10px;width:300px"><div style="height:20px">1</div><div style="height:20px">2</div><div style="height:20px">3</div></div>')
    end
    it 'matches item margins pulled out of the track' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:200px"><div style="height:20px;margin:5px 8px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches a declared container height' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:300px;height:100px"><div>a</div><div>b</div></div>')
    end
    it 'matches a text-block item sized to its track width (content height)' do
      expect_layout('<div style="display:grid;grid-template-columns:120px 1fr;width:400px"><div>The quick brown fox jumps over the lazy dog repeatedly today</div><div style="height:20px">side</div></div>')
    end
    it 'matches a grid with its own padding and border' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px;width:300px;padding:15px;border:2px solid"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches an empty grid (container box from edges only)' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:300px;padding:12px"></div>')
    end
    it 'matches a border-box item narrower than its own padding (width floored at edges)' do
      expect_layout('<div style="display:grid;grid-template-columns:20px 1fr;width:300px"><div style="box-sizing:border-box;padding:40px">a</div><div style="height:10px">b</div></div>')
    end
    it 'matches horizontal % padding on an explicitly-sized grid (resolved against cbW by both)' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:200px;padding:0 10%"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches % vertical padding when the grid width equals its containing block' do
      expect_layout('<div style="width:200px"><div style="display:grid;grid-template-columns:1fr 1fr;padding:10% 0"><div style="height:20px">a</div><div style="height:30px">b</div></div></div>')
    end
    # A grid's own % padding resolves against its CONTAINING BLOCK's width, on both axes (§ CSS Box: a
    # percentage padding is always of the CB width) — which is what Chrome does, so
    # an explicitly-sized grid carrying one lays out natively.
    it 'resolves its own % vertical padding against its containing block' do
      expect_layout('<div style="display:grid;grid-template-columns:1fr 1fr;width:200px;padding:20% 0"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
      expect_layout('<div style="width:400px"><div style="display:grid;grid-template-columns:1fr;width:200px;padding:10%"><div style="height:20px">a</div></div></div>')
    end
  end

  # ── Intrinsic tracks ───────────────────────────────────────────────────────────────────────────────────
  # auto / min-content / max-content / minmax() / fit-content() need each column's content contribution (the
  # items' min/max-content). Native runs the §12.6 maximize + §12.7 fr distribution on the track specs, taking
  # the contribution from its own measure (below).
  describe 'native intrinsic-track compute' do
    it 'matches two auto columns sized to their content' do
      expect_layout('<div style="display:grid;grid-template-columns:auto auto;width:500px"><div style="height:20px">short</div><div style="height:30px">a much longer cell here</div></div>')
    end
    it 'matches auto beside fr (auto to content, fr fills the rest)' do
      expect_layout('<div style="display:grid;grid-template-columns:auto 1fr;width:400px"><div style="height:20px">label</div><div style="height:30px">value fills the rest of the row</div></div>')
    end
    it 'matches minmax(px, 1fr) beside a fixed column' do
      expect_layout('<div style="display:grid;grid-template-columns:minmax(100px,1fr) 200px;width:500px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches minmax(600px,1fr) 1fr with the fr floor refreezing' do
      expect_layout('<div style="display:grid;grid-template-columns:minmax(600px,1fr) 1fr;width:800px"><div style="height:20px">a</div><div style="height:30px">b</div></div>')
    end
    it 'matches min-content beside fr' do
      expect_layout('<div style="display:grid;grid-template-columns:min-content 1fr;width:400px"><div style="height:20px">wordwordword</div><div style="height:30px">rest</div></div>')
    end
    it 'matches max-content beside auto' do
      expect_layout('<div style="display:grid;grid-template-columns:max-content auto;width:500px"><div style="height:20px">some text here</div><div style="height:30px">more content in this column here</div></div>')
    end
    it 'matches fit-content(px) beside fr' do
      expect_layout('<div style="display:grid;grid-template-columns:fit-content(80px) 1fr;width:400px"><div style="height:20px">a longer piece of text than eighty px</div><div style="height:30px">rest</div></div>')
    end
    it 'matches repeat(auto-fit) collapsing to the item count' do
      expect_layout('<div style="display:grid;grid-template-columns:repeat(auto-fit,80px);gap:10px;width:300px"><div style="height:20px">1</div><div style="height:20px">2</div></div>')
    end
  end

  # ── Native min/max-content ─────────────────────────────────────────────────────────────────────────────
  # The items' intrinsic widths measured by native itself (layout.rs `intrinsic_widths` / `text_intrinsic`, on
  # the record tree): a declared width pins, a text
  # block's pen-walk gives the widest line (max) and the widest unbreakable run (min), a block container is
  # its widest child's margin box, then the box's edges and min/max-width. Validated THROUGH the grid: the
  # column a track sizes to is only right when the measure is.
  describe 'native intrinsic measurement' do
    let(:two_auto) { 'display:grid;grid-template-columns:auto auto;width:600px' }
    let(:mc_auto) { 'display:grid;grid-template-columns:max-content auto;width:600px' }

    it 'measures a text item (auto columns: min-content floor, max-content ceiling)' do
      expect_layout(%(<div style="#{two_auto}"><div style="height:20px">short</div><div style="height:30px">a much longer cell here</div></div>))
    end
    it 'measures min-content beside fr (the widest word)' do
      expect_layout('<div style="display:grid;grid-template-columns:min-content 1fr;width:400px"><div style="height:20px">wordwordword and more</div><div style="height:30px">rest</div></div>')
    end
    it 'measures max-content and fit-content(px) tracks' do
      expect_layout('<div style="display:grid;grid-template-columns:max-content auto;width:500px"><div style="height:20px">some text here</div><div style="height:30px">more content in this column here</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:fit-content(80px) 1fr;width:400px"><div style="height:20px">a longer piece of text than eighty px</div><div style="height:30px">rest</div></div>')
    end
    it 'measures minmax() sides that are intrinsic' do
      expect_layout('<div style="display:grid;grid-template-columns:minmax(auto,200px) minmax(min-content,max-content);width:600px"><div>some words in the first</div><div>and some more words in the second column</div></div>')
    end
    it 'pins a declared width (content-box and border-box), then adds the edges' do
      expect_layout(%(<div style="#{two_auto}"><div style="width:150px;padding:0 10px;height:10px">declared</div><div style="box-sizing:border-box;width:150px;padding:0 10px;height:10px">declared</div></div>))
      expect_layout('<div style="display:grid;grid-template-columns:auto 1fr;width:300px"><div style="box-sizing:border-box;width:50px;padding:0 40px;height:10px">x</div><div style="height:10px">b</div></div>')
    end
    it 'clamps the contribution by max-width (below the widest word) and min-width' do
      expect_layout(%(<div style="#{two_auto}"><div style="max-width:40px;height:10px">unbreakableword and more</div><div style="min-width:250px;height:10px">x</div></div>))
    end
    it 'adds an item\'s own padding and border, and counts an auto margin as zero' do
      expect_layout(%(<div style="#{two_auto}"><div style="padding:0 15px;border:3px solid;height:10px">edged item</div><div style="margin:0 auto;height:10px">auto margins</div></div>))
    end
    it 'measures a block-container item by its widest child margin box (a negative margin narrows)' do
      expect_layout(%(<div style="#{two_auto}"><div><div style="margin:0 12px 0 5px;height:10px">nested block words here</div><div style="margin-right:-20px;height:10px">shorter</div></div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div><div style="padding:0 7px;margin:0 9px">child with edges and a few words</div></div><div style="height:10px">b</div></div>))
    end
    it 'measures a mixed block item (anonymous text blocks around a block child — their declared sizing is auto)' do
      expect_layout(%(<div style="#{two_auto}"><div>text before<p style="margin:0 4px">a paragraph in the middle</p>and after</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div>text before is long<p style="margin:0">para</p>and after</div><div>b</div></div>))
    end
    it 'skips an out-of-flow child of an item' do
      expect_layout(%(<div style="#{two_auto}"><div style="position:relative"><p style="margin:0">a</p><div style="position:absolute;width:300px;height:5px">abs</div></div><div style="height:10px">b</div></div>))
    end
    it 'ends a line at <br> (the widest line, not the sum) and breaks at <wbr>' do
      expect_layout(%(<div style="#{two_auto}"><div>one line<br>a much longer second line here<br>three</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div>averyveryverylongword<wbr>splithere and more</div><div style="height:10px">b</div></div>))
    end
    it 'takes a pending space once: a multi-word run glued to the next run (review finding 1)' do
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div>aa bb<b>cc</b></div><div>b</div></div>))
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div style="white-space:nowrap">aa bb<b>cc</b></div><div>b</div></div>))
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div>aa bb<wbr>cc</div><div>b</div></div>))
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div>aa<b> bb cc</b>dd</div><div>b</div></div>))
    end
    it 'measures an item holding only a no-break space as that space (content, not white space)' do
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div>&nbsp;</div><div>b</div></div>))
      expect_layout(%(<div style="display:grid;grid-template-columns:max-content auto;width:600px"><div>x<p style="margin:0">y</p>&nbsp;</div><div>b</div></div>))
    end
    it 'continues a word across edgeless inline boundaries (mixed-font glued word)' do
      expect_layout(%(<div style="#{two_auto}"><div>foo<b>bar</b> baz <i>qux</i>quux</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="font-size:24px">bigger <small>and smaller</small> text</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div><span>nested <span>inline <b>deep</b></span></span></div><div style="height:10px">b</div></div>))
    end
    it 'collapses white space: leading / trailing / newlines, and a later run\'s pending space wins' do
      expect_layout(%(<div style="#{two_auto}"><div>   leading and trailing   </div><div>\n   newlines\n   collapse   </div></div>))
      expect_layout(%(<div style="#{two_auto}"><div>foo <span style="font-size:40px"> </span> bar</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div>a&nbsp;b&nbsp;c glued</div><div style="height:10px">b</div></div>))
    end
    it 'measures letter-spacing and word-spacing into the words' do
      expect_layout(%(<div style="#{two_auto}"><div style="letter-spacing:2px;word-spacing:5px">spaced out letters</div><div style="height:10px">b</div></div>))
    end
    it 'pins a nowrap text item\'s min-content to its max-content' do
      expect_layout(%(<div style="#{two_auto}"><div style="white-space:nowrap;height:10px">never wraps these words</div><div style="height:10px">wraps these words fine</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="white-space:nowrap">plain<br>nowrap<wbr>lines</div><div style="height:10px">b</div></div>))
    end
    it 'measures empty and whitespace-only items as zero' do
      expect_layout(%(<div style="#{two_auto}"><div></div><div>   </div></div>))
    end
    it 'grows the columns an item spans alike and honours an explicit column start' do
      expect_layout('<div style="display:grid;grid-template-columns:auto auto auto;width:600px"><div style="grid-column:span 2">spans two columns with lots of text</div><div>c</div><div style="grid-column:3">explicit third</div><div>x</div><div>yy</div></div>')
    end
    it 'takes the widest item from a later row' do
      expect_layout(%(<div style="#{two_auto}"><div>a</div><div>b</div><div>the widest item sits in the second row</div><div>c</div></div>))
    end

    it 'reads a percentage width / min-width / calc as auto (no basis in an intrinsic measure), from the declared sizing' do
      expect_layout(%(<div style="#{mc_auto}"><div style="width:50%;height:10px">pct width</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="min-width:50%;height:10px">pct min</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="width:calc(50% - 10px);height:10px">calc pct</div><div>b</div></div>))
    end
    # A PERCENTAGE padding / margin resolves to nothing in an intrinsic measure (CSS Sizing 3), and the record
    # carries those basis-less edges beside its cbW-resolved ones, so native measures such a box itself.
    it 'measures a percentage padding / margin itself (the basis-less edges ride the record)' do
      expect_layout(%(<div style="#{two_auto}"><div style="padding-left:10%;height:10px">pct pad</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="margin:0 10%;height:10px">pct margin</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="height:10px">a <span style="padding:0 10%">pct</span> b</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="display:flex"><div style="padding:0 10%;min-width:50px;width:20px;height:10px"></div></div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div><table style="padding:0 10%"><tr><td>hello</td></tr></table></div><div style="height:10px">b</div></div>))
    end
    # A nowrap / pre block CONTAINER pins its lines alone: a `white-space: normal` child and a pair of floats come to
    # their own min-content in it (57.6 and 40, Chrome and Firefox).
    # (…in a `min-content` column, where that is asked at all: an `auto auto` grid this wide never reads one.)
    it 'measures the children of a nowrap / pre block container each by its own mode' do
      mc = 'display:grid;grid-template-columns:min-content auto;width:600px;font:16px monospace'
      expect_layout(%(<div style="#{mc}"><div style="white-space:nowrap"><p style="margin:0">block child under nowrap</p></div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{mc}"><div style="white-space:pre"><p style="margin:0">block child under pre</p></div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{mc}"><div style="white-space:nowrap"><p style="margin:0;white-space:normal">a normal child under nowrap</p></div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{mc}"><div style="white-space:nowrap"><div style="float:left;width:30px;height:5px"></div><div style="float:left;width:40px;height:5px"></div></div><div style="height:10px">b</div></div>))
    end
    it 'puts an edged inline\'s open / close edges on the line and in the word, taking the pending space at its open' do
      expect_layout(%(<div style="#{mc_auto}"><div>with <span style="padding:0 8px">padded span</span> here</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div>aa <span style="margin:0 3px;border:1px solid">bb</span>cc</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div>aa<span style="padding-right:8px"> bb</span> cc</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div>aa <span style="padding:0 4px"><span style="padding:0 2px">deep</span> x</span></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="white-space:nowrap">aa <span style="padding:0 5px">bb</span> cc</div><div>b</div></div>))
      # "any edge" is decided by the open+close float sum (sub-pixel cancelling margins)
      expect_layout(%(<div style="#{mc_auto}"><div>aa <span style="margin-left:-1px;padding-right:0.7px;margin-right:0.3px"> bb</span> cc</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div>aa <span style="margin-left:5px;margin-right:-5px"> bb</span> cc</div><div>b</div></div>))
    end
    it 'breaks between characters for the min-content under break-all / anywhere, not break-word (spaced advances)' do
      expect_layout(%(<div style="#{mc_auto}"><div style="word-break:break-all">breakallword here</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="overflow-wrap:anywhere">anywhereword here</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="overflow-wrap:break-word">breakword words here</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="word-break:break-all;letter-spacing:3px;word-spacing:4px">spaced break all</div><div>b</div></div>))
    end
    it 'measures preserved white-space (pre / pre-wrap: spaces are content, a newline ends the line) and pre-line' do
      expect_layout(%(<div style="#{mc_auto}"><div style="white-space:pre">pre   spaced\nsecond longer line   </div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="white-space:pre-wrap">  wrap   spaced\nsecond longer line   </div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="white-space:pre-wrap">aa <span style="padding:0 5px">bb</span>   cc</div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="white-space:pre-line">aa bb\ncc dd ee\n\nff</div><div>b</div></div>))
    end
    it 'packs floats on a line inside a block-container item (max sums, min stands alone)' do
      expect_layout(%(<div style="#{two_auto}"><div><div style="float:left;width:40px;height:10px"></div><div style="float:left;width:70px;height:10px;margin:0 5px"></div><p style="margin:0">beside floats</p></div><div>b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div><div style="float:left;width:40px;height:10px"></div><div style="float:right;width:70px;height:10px"></div></div><div>b</div></div>))
    end
    it 'measures an atomic inline native lays out itself' do
      expect_layout(%(<div style="#{two_auto}"><div><span style="display:inline-block;width:80px;height:10px"></span> after</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div>an <img style="width:30px"> image</div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div><span style="display:inline-block;vertical-align:middle;width:80px;height:10px"></span> after</div><div style="height:10px">b</div></div>))
    end
    it 'measures a flex-container item: a row sums its items (gap + margins), a wrapping row\'s min is one item, a column takes the widest' do
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex"><div style="width:40px;height:10px"></div><div style="width:60px;height:10px"></div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex;gap:10px"><div>alpha beta</div><div style="margin:0 4px">gamma</div></div><div>b</div></div>))
      expect_layout(%(<div style="display:grid;grid-template-columns:min-content 1fr;width:600px"><div style="display:flex;flex-wrap:wrap;gap:6px"><div>alpha beta</div><div>gamma delta</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex;flex-direction:column"><div>alpha beta gamma</div><div style="margin:0 20px">short</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex;flex-direction:row-reverse"><div style="width:40px;height:10px"></div><div>rev words</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex"><div style="display:flex;gap:3px"><div>nested</div><div>flex</div></div><div>outer</div></div><div>b</div></div>))
    end
    it 'reads a flex item\'s DECLARED sizing (not its used box): flex-basis caps one that may not grow and floors one that may not shrink; min/max-width clamp' do
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex"><div style="flex:0 0 30px;width:60px;height:10px">x</div><div style="flex:1 0 0">grows from zero basis text</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex"><div style="flex-basis:50px;flex-grow:1;padding:0 5px">grow basis</div><div style="min-width:120px">min</div><div style="max-width:20px">capped words</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex"><div style="box-sizing:border-box;flex-basis:50px;padding:0 10px">bb</div><div style="width:50%">pct</div><div style="flex-basis:50%">half</div></div><div>b</div></div>))
    end
    # (A flex container's PERCENTAGE main gap has no basis in an intrinsic measure: native measures the length part,
    # clamped.)
    it 'measures a flex container with a percentage main gap, and a nested grid whatever its items declare' do
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex;column-gap:5%"><div>a</div><div>b</div></div><div>b</div></div>))
      expect_layout(%(<div style="#{mc_auto}"><div style="display:flex;column-gap:calc(5% + 4px)"><div>a</div><div>b</div></div><div>b</div></div>))
      # …a nested GRID is measured natively whether its items are blocks or inline-level: each is an item of its
      # own either way (CSS Grid §4 blockifies them), so the grid algorithm runs over the same set.
      expect_layout(%(<div style="#{two_auto}"><div style="display:grid;grid-template-columns:50px 50px"><span>nested grid words</span><span>x</span></div><div style="height:10px">b</div></div>))
      expect_layout(%(<div style="#{two_auto}"><div style="display:grid;grid-template-columns:50px 50px"><div>nested grid words</div><div>x</div></div><div style="height:10px">b</div></div>))
    end
  end

  # ── Grids in context ───────────────────────────────────────────────────────────────────────────────────
  # A grid that is itself a flex / grid / out-of-flow box (its parent sizes its box, the tracks compute within
  # it), `grid-auto-rows` (rows advance by the declared height; an auto-height item IS that height, clamped by
  # its own min/max), bare text (an anonymous ITEM with a box), an rtl grid (its columns laid out from the right),
  # an empty / invalid template (one full-width column), and an out-of-flow item.
  describe 'computed grids in context' do
    it 'computes a grid that is a flex item, stretched or not' do
      expect_layout('<div style="display:flex;width:400px"><div style="display:grid;grid-template-columns:auto 1fr;flex:1"><div style="height:10px">a</div><div style="height:20px">b</div></div><div style="width:50px;height:60px"></div></div>')
      expect_layout('<div style="display:flex;width:400px;align-items:flex-start"><div style="display:grid;grid-template-columns:auto 1fr;flex:1"><div style="height:10px">a</div><div style="height:20px">b</div></div><div style="width:50px;height:60px"></div></div>')
    end
    it 'computes a grid nested as a grid item, and an absolutely positioned grid' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:400px"><div style="display:grid;grid-template-columns:auto auto"><div>n1</div><div>n2</div></div><div style="height:20px">b</div></div>')
      expect_layout('<div style="position:relative;width:400px;height:200px"><div style="position:absolute;top:10px;left:20px;width:200px;display:grid;grid-template-columns:auto 1fr"><div style="height:10px">a</div><div style="height:20px">b</div></div></div>')
    end
    # A grid item's containing block is its GRID AREA (§12.1) — its TRACK across, its ROW down — not the grid's
    # own content box on the block axis. A golden recorded with that rule wrong would hold it, so every figure
    # here is Chrome's.
    {
      'a percentage height is the ROW\'s, not the grid\'s' =>
        ['<div style="display:grid;grid-template-columns:100px;grid-auto-rows:40px;width:400px;height:300px">' \
         '<div id="m" style="height:50%">a</div></div>', [0, 0, 100, 20]],
      # …and so is a percentage INSET: the height and the offset resolve against one basis.
      'a percentage top is the ROW\'s too' =>
        ['<div style="display:grid;grid-template-columns:100px;grid-auto-rows:40px;width:400px;height:300px">' \
         '<div id="m" style="position:relative;top:50%">a</div></div>', [0, 20, 100, 40]],
      'a percentage bottom, in a grid with no height of its own' =>
        ['<div style="display:grid;grid-template-columns:100px;grid-auto-rows:40px;width:400px">' \
         '<div id="m" style="position:relative;bottom:25%">a</div></div>', [0, -10, 100, 40]],
      # …of a row of its CONTENT's height too, one of two stretched over the grid's 300px.
      'a percentage top in a content row' =>
        ['<div style="display:grid;grid-template-columns:100px;width:400px;height:300px">' \
         '<div id="m" style="position:relative;top:50%">a</div><div>b</div></div>', [0, 75, 100, 150]],
      # …and the INLINE axis, which is the track and not the grid: 50% of a 100px track is 50, and of the
      # 400px grid around it would be 200.
      'a percentage padding is the TRACK\'s' =>
        ['<div style="display:grid;grid-template-columns:100px 1fr;width:400px">' \
         '<div style="padding-left:50%"><b id="m" style="display:inline-block;width:4px;height:4px"></b></div>' \
         '<div>b</div></div>', [50, 10, 4, 4]]
    }.each do |name, (body, chrome)|
      it "resolves a grid item's percentages against its GRID AREA: #{name}" do
        expect_chrome_box(body, chrome)
      end
    end

    it 'computes grid-auto-rows: rows advance by the declared height, an auto-height item is that height' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:40px;width:400px"><div style="height:50%">pct h</div><div>b</div><div style="height:60px">tall</div><div>d</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px;height:300px"><div style="height:50%">pct</div><div style="padding:5px;border:2px solid">edged auto</div><div style="box-sizing:border-box;padding:5px">bb auto</div><div style="min-height:100px">minh</div><div style="max-height:10px">maxh</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;gap:7px;width:400px"><div><p style="margin:20px 0">inner margins</p></div><div style="margin:8px 0">m</div><img style="display:block;width:30px;height:30px"></div>')
    end
    it 'lays a flex-container / nested-grid / table item out within its declared row height' do
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px"><div style="display:flex;align-items:center"><div style="width:10px;height:10px"></div></div><div>b</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px"><div style="display:flex;flex-direction:column;justify-content:flex-end"><div style="width:10px;height:10px"></div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px"><div style="display:grid;grid-template-columns:auto"><div>nested in row</div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:200px;grid-auto-rows:60px;width:400px"><table><tr><td>cell</td></tr></table></div>')
    end
    it 'lays out a flex-container item with a min/max-height under declared rows' do
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px"><div style="display:flex;align-items:center;min-height:100px"><div style="width:10px;height:10px"></div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:60px;width:400px"><div style="display:grid;align-items:end;max-height:30px"><div style="width:10px;height:10px"></div></div></div>')
    end
    # A row SHORTER than an item's own padding and border: the item's border box floors at those and overflows the
    # row, and the grid ends where its rows do: an item taller than a declared row — this one, or a declared
    # height — does not grow the grid (the declared-height one ends at 20, where growing it says 30). Chrome's boxes.
    {
      'percentage padding'  => ['<div id="g" style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:15px;width:300px;font:16px monospace"><div id="m" style="padding:10% 0">aa</div><div>z</div><div style="padding:10% 0">aa</div></div>', [0, 0, 100, 20], 30],
      'length padding'      => ['<div id="g" style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:15px;width:300px;font:16px monospace"><div id="m" style="padding:20px 0">aa</div><div>z</div></div>', [0, 0, 100, 40], 15],
      'a border box'        => ['<div id="g" style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:15px;width:300px;font:16px monospace"><div id="m" style="box-sizing:border-box;padding:20px 0">aa</div><div>z</div></div>', [0, 0, 100, 40], 15],
      'a declared height'   => ['<div id="g" style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:10px;width:300px;font:16px monospace"><div id="m" style="height:30px">aa</div><div>z</div><div>c</div></div>', [0, 0, 100, 30], 20]
    }.each do |name, (body, chrome, grid_h)|
      it "floors an item at its own edges in a shorter declared row, and ends the grid at its rows: #{name}" do
        expect_layout(body)
        expect_chrome_box(body, chrome)
        expect(laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().height")).to eq(grid_h)
      end
    end
    # …and the floor is the BORDER box native imposes, a border-box one too: a table's relative caption resolves its
    # percentage offset against that box, not the bare row (1.5) — Chrome resolves against the table's content box
    # and says 0, a divergence the golden holds.
    it 'imposes the floored row as the border box a border-box table\'s caption offset reads' do
      expect_layout('<div id="g" style="display:grid;grid-template-columns:200px 1fr;grid-auto-rows:15px;width:300px;font:16px monospace"><table style="box-sizing:border-box;padding:20px 0"><caption id="m" style="position:relative;top:10%">cap</caption><tr><td>t</td></tr></table><div>z</div></div>')
    end
    # A row whose figure is only a FLOOR (`minmax(20px, auto)`, the card-grid idiom) grows round a taller item in
    # Chrome, so the grid does not end at the floor: 50, where ending at the floor said 20.
    it 'ends the grid round an item taller than a row that is only a floor' do
      body = '<div id="g" style="display:grid;grid-template-columns:100px 1fr;grid-auto-rows:minmax(20px, auto);width:300px;font:16px monospace"><div id="m" style="height:50px">aa</div><div>z</div></div>'
      expect_layout(body)
      expect(laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().height")).to eq(50)
    end
    it 'stretches an auto-height item to nothing under grid-auto-rows: 0' do
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:0px;width:400px"><div><p style="margin:0">text</p></div><div>b</div></div>')
    end
    it 'resolves a % gap inside an item against the row height it was given (definite at gap time)' do
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:100px;width:400px"><div style="display:grid;grid-template-columns:auto;row-gap:10%"><div>a</div><div>b</div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:100px;width:400px"><div style="display:flex;flex-direction:column;row-gap:10%"><div style="height:10px"></div><div style="height:10px"></div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px;grid-auto-rows:100px;width:400px"><div style="display:flex;flex-wrap:wrap;row-gap:10%"><div style="width:60px;height:10px"></div><div style="width:60px;height:10px"></div></div></div>')
    end
    it 'shifts a relative item by its insets (as Chrome does)' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:400px"><div style="position:relative;top:10px;left:5px;height:20px">rel</div><div style="height:20px">b</div></div>')
    end
    # A DROPDOWN is a leaf to native — its border box comes from its intrinsic size, never from
    # stacking its `<option>`s, which have no box in Chrome at all — so it is laid out like any replaced item.
    it 'lays out a dropdown item' do
      expect_layout('<div style="display:grid;grid-template-columns:100px;width:400px"><select><option>o</option></select></div>')
    end
    # …and the auto height comes from the run's own ROW, not from a line-height floor over an unplaced
    # run: `box_items` gives it the box CSS Grid §4 asks for. The two shapes are unchanged because a
    # content-sized row IS one line-height tall — see `lets a declared row height stand` for the case where
    # the floor and the row part company, which is the one the floor was getting wrong.
    it 'takes an auto height from the row a bare run is placed in' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 1fr;width:400px">bare text<div style="height:10px">a</div><div style="height:20px">b</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px 1fr;width:400px">bare<div style="height:10px">a</div></div>')
    end
    it 'computes an rtl grid, and a missing / invalid template as one column' do
      expect_layout('<div style="display:grid;grid-template-columns:100px 1fr;width:400px;direction:rtl"><div style="height:10px">a</div><div style="height:20px">b</div></div>')
      expect_layout('<div style="display:grid;width:400px"><div style="height:10px">a</div><div style="height:20px">b</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:foo;width:400px"><div style="height:10px">a</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:[a] 1fr;width:400px"><div style="height:10px">a</div></div>')
    end
    it 'places an out-of-flow item at its resolved box while the in-flow items compute' do
      expect_layout('<div style="display:grid;position:relative;grid-template-columns:100px 100px;gap:10px;width:220px"><div style="height:20px">a</div><div style="height:20px">b</div><div style="position:absolute;width:30px;height:30px">p</div><div style="height:20px">c</div></div>')
      expect_layout('<div style="display:grid;position:relative;grid-template-columns:auto 1fr;width:300px"><div style="position:absolute;right:0;top:0;width:30px;height:30px">p</div><div>label text</div><div style="height:20px">b</div></div>')
    end
  end
  # A GRID has an intrinsic width of its own now, and it is the GRID algorithm's (CSS Grid §12.5): every track contributes the figure its own spec names over its column's content, and the gaps
  # between them add on. It used to be a BLOCK's — a pen walked over the items' records — which counted
  # neither the tracks nor the gaps and put two `<span>` items on ONE
  # line (48.41 where Chrome, and the grid's own layout, say 34.2). Chrome figures throughout: a golden
  # holding a rule says nothing about the rule.
  describe 'a grid answers for its own intrinsic width' do
    # …in every context that asks one: a shrink-to-fit float, an abspos box, a table column, a flex item both
    # ways, an outer grid's `min-content` track, an inline-block, a vertical writing mode, and the keyword
    # widths themselves.
    it 'is measured wherever a box is asked what it wants' do
      g = '<div id="g" style="display:grid;grid-template-columns:40px 60px"><div style="width:40px;height:10px"></div><div style="width:70px;height:10px"></div></div>'
      [
        %(<div style="width:max-content">#{g}</div>),
        %(<div style="width:min-content">#{g}</div>),
        %(<div style="width:fit-content">#{g}</div>),
        %(<div style="width:400px"><div style="float:left">#{g}</div></div>),
        %(<div style="width:400px;position:relative"><div style="position:absolute;left:0">#{g}</div><p>x</p></div>),
        %(<table style="border-spacing:0"><tr><td style="padding:0">#{g}</td><td style="padding:0">b</td></tr></table>),
        %(<div style="display:flex;width:400px">#{g}<div style="width:30px;height:10px"></div></div>),
        %(<div style="display:flex;flex-direction:column;width:400px">#{g}</div>),
        %(<div style="display:grid;grid-template-columns:min-content auto;width:400px">#{g}<div>x</div></div>),
        %(<div style="width:400px">text <span style="display:inline-block">#{g}</span> after</div>),
        %(<div style="width:400px"><div style="writing-mode:vertical-lr">#{g}</div></div>)
      ].each {|body| expect_layout(body) }
      # …and the figure itself is the TRACKS' — 40 + 60, not the items' 40 and 70 — plus the gaps.
      expect_chrome_width(%(<div style="width:max-content">#{g}</div>), 100)
      expect_chrome_width(%(<div style="width:max-content">#{g.sub('40px 60px', '40px 60px;gap:8px')}</div>), 108)
    end
    # Each track side answers as its own spec says: a length pins it, an intrinsic keyword takes the column's
    # content, `fit-content` caps it, and a PERCENTAGE — which has nothing to be a percentage of in an intrinsic
    # measure — behaves as `auto` and takes the column's content too.
    it 'sizes each track side the way its own spec names it' do
      mc = ->(tpl, items) { %(<div style="width:max-content"><div id="g" style="display:grid;grid-template-columns:#{tpl}">#{items}</div></div>) }
      two = '<div>bb cc</div><div>dd</div>'
      expect_chrome_width(mc.call('min-content auto', '<div>aa bb</div><div>cc dd</div>'), 50.203125)
      expect_chrome_width(mc.call('50%', '<div>bb cc</div>'), 34.203125)
      expect_chrome_width(mc.call('50%', '<div>bb cc</div>').sub('max-content', 'min-content'), 16)
      expect_chrome_width(mc.call('minmax(90px, 1fr)', '<div>bb cc</div>'), 90)
      expect_chrome_width(mc.call('fit-content(20px)', '<div>bb cc</div>'), 20)
      # …and an `fr` track takes neither its own content nor nothing: §12.7 hands every flexible track the
      # LARGEST share any one of them asks for, times its own flex factor, so `1fr 2fr` over a 34px item and a
      # 16px one is 34 + 68. The MIN-content side expands nothing — there every track is its base size.
      expect_chrome_width(mc.call('1fr 2fr', two), 102.609375)
      expect_chrome_width(mc.call('1fr 2fr', two).sub('max-content', 'min-content'), 32)
      # …and an `auto-fill` repeat is ONE copy here (§7.2.3.2: the available space is indefinite), so its gaps
      # do not multiply either — the grid is laid out at four columns and measured at one.
      expect_chrome_width(mc.call('repeat(auto-fill, minmax(25%, 1fr));gap:10px', two), 34.203125)
      expect_chrome_width(mc.call('repeat(auto-fill, minmax(50px, 1fr));gap:10px', two), 50)
    end
    # …and the copies an intrinsic measure drops are the AUTO repeat's alone: the tracks written out beside it,
    # and a literal `repeat(N, …)`, stay. Each grid is measured at one copy and laid out at as many as it fits.
    it 'drops only the auto repeat\'s extra copies, wherever it sits in the template' do
      [
        ['repeat(auto-fit, minmax(50px, 1fr));gap:10px',           '<div>dd</div>',               'bb cc',  50, 400, 195],
        ['40px repeat(auto-fill, minmax(30px, 1fr)) 20px;gap:5px', '<div>dd</div><div>ee</div>', 'bb cc', 100, 300,  40],
        ['repeat(3, 20px) repeat(auto-fill, 25px);gap:4px',        '<div>b</div>',               'a',      97, 300,  20]
      ].each do |tpl, rest, first, intrinsic_w, room, laid_out_first_col|
        grid = ->(id) { %(<div #{id == :grid ? 'id="g" ' : ''}style="display:grid;grid-template-columns:#{tpl}"><div#{id == :item ? ' id="g"' : ''}>#{first}</div>#{rest}</div>) }
        expect_chrome_width(%(<div style="width:max-content">#{grid.call(:grid)}</div>), intrinsic_w)
        # …and the same template laid out in real room puts the first item in a track sized for the copies that
        # DID fit, so the drop is the measure's alone and has not reached the layout.
        expect_chrome_width(%(<div style="width:#{room}px">#{grid.call(:item)}</div>), laid_out_first_col)
      end
    end
    # …and an item's declared LINES cross unresolved too, because which column a line names depends on how long
    # the list turned out: `-2` is the second line from the END, and the end moves with the copies. Chrome
    # figures for `[x, width]` of the item marked `id="g"` — each side of the declaration read on its OWN (an end
    # that is a `span` does not cancel the start line, and a longhand outranks the shorthand it follows).
    it 'resolves each declared line against its own track count' do
      [
        ['repeat(5, 60px)',                   'grid-column:2 / span 3',                      60, 180],
        ['repeat(5, 60px)',                   'grid-column:-3 / span 2',                    180, 120],
        ['repeat(5, 60px)',                   'grid-column-start:2;grid-column-end:span 2',  60, 120],
        ['repeat(5, 60px)',                   'grid-column:1 / 3;grid-column-start:3',      120,  60],
        ['repeat(5, 60px)',                   'grid-column:2',                               60,  60],
        ['repeat(auto-fill, 60px)',           'grid-column:2 / SPAN 3',                      60, 180],
        ['40px repeat(auto-fill, 60px) 20px', 'grid-column:2 / span 3',                      40, 180]
      ].each do |tpl, place, chrome_x, chrome_w|
        body = %(<div style="width:300px"><div style="display:grid;grid-template-columns:#{tpl}"><div id="g" style="#{place}">g</div><div>a</div></div></div>)
        box = laid_out_session(body).evaluate_script("(b => [b.x, b.width])(document.getElementById('g').getBoundingClientRect())")
        expect(box).to eq([chrome_x, chrome_w]), "#{body}: #{box.inspect}, Chrome [#{chrome_x}, #{chrome_w}]"
      end
      # …and the same lines against a list of ANOTHER length
      cell = ->(grid) { %(<table style="width:400px;border-spacing:0"><tr><td style="padding:0">#{grid}</td><td style="padding:0">x</td></tr></table>) }
      ['repeat(auto-fill,50px) auto', '50px auto'].each do |tpl|
        ['grid-column-start:-2', 'grid-column-start:2', 'grid-column:1 / -1', 'grid-column:span 2'].each do |place|
          expect_layout(cell.call(%(<div style="display:grid;grid-template-columns:#{tpl}"><div style="#{place}">aaaaaa</div><div>b</div></div>)))
        end
      end
    end
    # …and a template that turns out INVALID after the repeat has been read takes the implicit single column with
    # it — there is no repeat left to count.
    it 'forgets the auto repeat when the template it sat in turns out invalid' do
      ['frobnicate', 'repeat(0,10px)'].each do |tail|
        expect_layout(%(<div style="display:grid;grid-template-columns:repeat(auto-fill,50px) #{tail};width:400px"><div>a</div><div>b</div></div>))
      end
    end
    # …and the COUNT itself is native's own: `auto-fill` makes as many copies as its content box fits, `auto-fit`
    # collapses the ones placement leaves empty, and a span resolves against the list that produces. Chrome
    # figures for the item marked `id="g"` — `[x, width]` — since a golden holds whatever it was recorded with.
    it 'counts the auto repeat against its own content box' do
      [
        ['repeat(auto-fit, minmax(80px,1fr));gap:4px',  '<div id="g">a</div><div>b</div>',                       0, 198],
        ['repeat(auto-fill, minmax(80px,1fr));gap:4px', '<div id="g">a</div><div>b</div>',                       0,  97],
        ['repeat(auto-fill,90px);gap:5px',              '<div>a</div><div id="g" style="grid-column:1 / -1">wide</div>', 0, 375],
        ['repeat(auto-fill,90px);gap:5px',              '<div>a</div><div id="g" style="grid-column:span 2">two</div>', 95, 185]
      ].each do |tpl, items, chrome_x, chrome_w|
        body = %(<div style="width:400px"><div style="display:grid;grid-template-columns:#{tpl}">#{items}</div></div>)
        box = laid_out_session(body).evaluate_script("(b => [b.x, b.width])(document.getElementById('g').getBoundingClientRect())")
        expect(box).to eq([chrome_x, chrome_w]), "#{body}: #{box.inspect}, Chrome [#{chrome_x}, #{chrome_w}]"
      end
      # …and the same grid measured INTRINSICALLY makes one copy, so the `1 / -1` item spans that one column
      expect_chrome_width('<div style="width:max-content"><div id="g" style="display:grid;grid-template-columns:repeat(auto-fill, 90px);gap:5px"><div>a</div><div style="grid-column:1 / -1">wide</div></div></div>', 90)
    end
    # A bare `fr` is `minmax(auto, 1fr)`, so it carries the AUTOMATIC minimum every other track has: its
    # column's min-content, which its share cannot fall below. `minmax(0, 1fr)` is how you ask for the share
    # alone. This is the LAYOUT figure, not an intrinsic one — the same base size feeds both.
    it 'floors a bare fr track at its column\'s content, and takes minmax(0, 1fr) at its word' do
      narrow = ->(tpl) { %(<div style="width:60px;display:grid;grid-template-columns:#{tpl}"><div id="g">wwwwwww</div><div>x</div></div>) }
      expect_chrome_width(narrow.call('1fr 1fr'), 80.890625)
      expect_chrome_width(narrow.call('minmax(0,1fr) 1fr'), 30)
      # …and the same base is what an intrinsic measure asks for, so `minmax(0, 1fr)` measures nothing at all
      # where a bare `1fr` measures its column
      mc = ->(tpl) { %(<div style="width:min-content"><div id="g" style="display:grid;grid-template-columns:#{tpl}"><div>wwwwwww</div></div></div>) }
      expect_chrome_width(mc.call('minmax(0,1fr)'), 0)
      expect_chrome_width(mc.call('minmax(10px,1fr)'), 10)
      expect_chrome_width(mc.call('minmax(90px,1fr)'), 90)
      expect_chrome_width(mc.call('1fr'), 80.890625)
    end
    # …and the block arm's own branches: a float packs onto a line, an out-of-flow item sizes nothing, a
    # replaced item brings its intrinsic width, a nested grid answers in turn, a negative margin narrows.
    it 'measures the grid items the way it measures a block child' do
      [
        '<div style="float:left;width:30px;height:8px"></div><div style="float:left;width:35px;height:8px"></div>',
        '<div style="position:absolute;width:300px;height:10px"></div><div style="width:20px;height:10px"></div>',
        %(<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" style="display:block;width:24px;height:10px">),
        '<div style="display:grid;grid-template-columns:25px"><div style="height:6px"></div></div>',
        '<div style="margin-left:-6px;width:30px;height:10px"></div>'
      ].each {|items| expect_layout(%(<div style="width:max-content"><div style="display:grid">#{items}</div></div>)) }
      # …and a `display: contents` child is no item at all: its children are, one each. Native enumerates
      # through one, so the measure is asked of the children that stand in for it. The WIDTH does not say how
      # many items there are: an implicit single column is 44 wide whether the contents element is one item or
      # its two children are, so the COLUMN the second child lands in is the figure that separates them. Chrome
      # puts it in the SECOND (x 30), where one item would have left it under the first at x 0, y 10.
      expect_chrome_width('<div style="width:max-content"><div id="g" style="display:grid"><div style="display:contents"><div style="width:30px;height:10px"></div></div></div></div>', 30)
      expect_chrome_width('<div style="width:max-content"><div id="g" style="display:grid"><div style="display:contents"><div style="width:30px;height:10px"></div><div style="width:44px;height:10px"></div></div></div></div>', 44)
      expect_chrome_box('<div style="display:grid;grid-template-columns:30px 40px;width:400px"><div style="display:contents">' \
                        '<div style="height:10px">a</div><div id="m" style="height:12px">b</div></div></div>', [30, 0, 40, 12])
    end
    # …and INLINE-LEVEL content is content like any other: §4 makes each inline-level child a grid item of its
    # own (blockified), so two `<span>` items are two items in one column and the column is the WIDER of them —
    # not the line the pen used to put them on.
    it 'measures inline-level items as the items they are' do
      {
        '<span>aa bb</span><span>cc</span>'                                => 34.203125,
        '<span style="display:inline-block;width:20px;height:9px"></span>' => 20,
        '<div style="width:9px;height:4px"></div><br>'                     => 9
      }.each do |items, chrome_w|
        expect_chrome_width(%(<div style="width:max-content"><div id="g" style="display:grid">#{items}</div></div>), chrome_w)
      end
    end
    # …and a contiguous run of TEXT is an item like the rest of them (§4), which is what `box_items` wraps it
    # in. It used to be where the algorithm ran out: the intrinsic measure fell to a PEN for such a grid and
    # took the pen's answer with it — 86.4 for `1fr 1fr` where Chrome says 172.81, and 76.8 for a
    # `min-content` column where Chrome says 19.20.
    # The WRAPPED spelling is the control on every line: `aa bb` and `<span>aa bb</span>` must give the one
    # number, and it must be Chrome's.
    it 'sizes a column from an anonymous item, as from a wrapped one' do
      ['aa bb', 'aa bb<div>cc</div>'].each do |items|
        body = %(<div style="width:max-content"><div id="g" style="display:grid">#{items}</div></div>)
        expect_layout(body)
        expect_chrome_width(body, 34.203125)
        # …and the WRAPPED spelling of the same content, which must give that one number too.
        expect_chrome_width(body.sub('>aa bb', '><span>aa bb</span>'), 34.203125)
      end
      expect_layout('<div style="width:max-content"><div style="display:grid"><div>aa bb</div><div>cc</div></div></div>')
    end
    # …and the STUB the real item replaced: a floor at the line-height for a container's auto height whenever
    # it held bare text — a stand-in for the box §4 asks for, and a no-op for a grid, since the item is a placed
    # row whose height is already in the total. It was not merely redundant: with a DECLARED row it overrode
    # one. Measured before removing it, `grid-auto-rows:5px` holding bare text came out 22 tall where Chrome
    # says 5 — and the same grid with the text in a `<span>` gave 5, which is what says the item was never the
    # problem. A grid's record carries no such floor (its `anon_cross` is 0); the Chrome figure below says so.
    # FLEX still needs the stub — its bare text is no item yet — so this cannot be checked by its absence.
    it 'lets a declared row height stand over a grid\'s anonymous item' do
      ['text', '<span>text</span>'].each do |items|
        body = %(<div id="g" style="display:inline-grid;grid-auto-rows:5px;font:16px monospace">#{items}</div>)
        expect_layout(body)
        h = laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().height")
        expect(h).to eq(5), "#{body}: #{h}, Chrome 5"
      end
    end
    # A `calc()` TRACK used to read as no track at all, and ONE invalid track invalidates the whole template, so
    # `calc(25% + 10px) 1fr` was a single full-width column where it is two.
    # Every wrapper too, because each side of a track is reduced on its own: a `minmax` floor, a `fit-content`
    # cap, and an `auto-fill` repeat whose COUNT reads the track's fixed size.
    it 'sizes a calc() track, through minmax, fit-content and an auto-fill repeat' do
      {
        'calc(25% + 10px) 1fr'                => 110,
        'minmax(calc(10% + 5px), 1fr) 60px'   => 340,
        'fit-content(calc(20% + 4px)) 1fr'    => 84,
        'repeat(auto-fill, calc(25% + 10px))' => 110
      }.each do |tracks, chrome_x|
        body = %(<div style="display:grid;width:400px;grid-template-columns:#{tracks}">) +
               %(<div style="height:10px">wwww wwww</div><div id="g" style="height:10px"></div></div>)
        expect_layout(body)
        x = laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().x")
        expect(x).to be_within(0.01).of(chrome_x), "#{tracks}: #g at #{x}, Chrome #{chrome_x}"
      end
    end
    # …and the two halves the pen used to get wrong, each against Chrome: a `1fr 1fr` grid whose second track
    # is the run (§12.7 gives both tracks the larger share) and a `min-content` column, where the item's
    # min-content is its longest WORD and the pen answered with the whole line.
    it 'gives an anonymous item the fr share and the min-content of a word' do
      # §12.7: with no space to fill, `1fr 1fr` gives BOTH tracks the larger share — the run's 54.66, not the
      # 30px box's — so the grid is 109.34 and not the 86.4 the pen used to answer.
      fr = '<div id="g" style="float:left;display:grid;grid-template-columns:1fr 1fr">' \
           '<div style="width:30px;height:14px"></div>plus text</div>'
      expect_layout(fr)
      expect_chrome_width(fr, 109.34375, 0.02)   # …the doubled advance rounding; see `expect_chrome_width`
      # …and a `min-content` column is the item's longest WORD (16, three lines tall), where the pen answered
      # with the whole line.
      mc = '<div id="g" style="display:inline-grid;grid-template-columns:min-content">aa bb cc</div>'
      expect_layout(mc)
      expect_chrome_width(mc, 16)
    end
    # …and a run of pure SPACES is not an anonymous item at all: §4 leaves a whitespace-only run UNRENDERED
    # whatever the `white-space` mode says, so a grid of ten spaces is 0 wide under `pre` as under `normal`.
    # Measuring every character of it says 40 under `pre`; the grid algorithm says 0. This is the shape a spec
    # written from the element side alone would miss.
    it 'renders no anonymous item for whitespace, in any mode' do
      # …every mode, `nowrap` and `pre` included: what never wraps is a LINE, and a
      # grid is not measured with a pen — its items each answer under their own mode.
      ['', 'white-space:normal', 'white-space:pre', 'white-space:pre-wrap', 'white-space:nowrap'].each do |ws|
        expect_chrome_width(%(<div style="width:max-content"><div id="g" style="display:grid;#{ws}">          </div></div>), 0)
        expect_chrome_width(%(<div style="width:max-content"><div id="g" style="display:grid;#{ws}">          <div style="width:20px;height:10px"></div></div></div>), 20)
      end
    end
  end

  # A grid's PERCENTAGES — track sizes, a `fit-content(%)` cap, the implicit full-width column of an empty
  # template, the gaps — go to native unresolved and are resolved against the content box native lays the grid out
  # in (a row gap against its content height where that is definite).
  describe 'percentages resolved against the grid\'s own box' do
    it 'lays out percentage tracks and gaps' do
      items = '<div style="height:10px">a</div><div style="height:14px">bb cc</div><div style="height:8px"></div>'
      [
        ['', ''], ['none', 'gap:5% 10%'], ['50% 50%', ''], ['25% 1fr', 'column-gap:7%'], ['fit-content(30%) auto', ''],
        ['minmax(20%, 1fr) 100px', 'gap:10px'], ['30% minmax(auto, 40%)', 'row-gap:20%;height:120px']
      ].each do |template, extra|
        [%(<div style="width:400px"><div style="display:grid;grid-template-columns:#{template};#{extra}">#{items}</div></div>),
         %(<div style="display:flex;height:150px;width:500px"><div style="display:grid;flex:1;grid-template-columns:#{template};#{extra}">#{items}</div></div>)].each do |body|
          expect_layout(body)
        end
      end
    end
    # …and an IMPOSED height (a flex stretch, both insets) is clamped by the grid's own max-height before its
    # percentage row gap resolves against it: Chrome's second row sits 10% of the CLAMPED 100px down, not of 200.
    it 'resolves a row gap against the clamped imposed height' do
      rows = '<div style="height:20px"></div><div style="height:20px"></div>'
      expect_layout(%(<div style="display:flex;height:200px;width:300px"><div style="display:grid;flex:1;max-height:100px;row-gap:10%">#{rows}</div></div>))
      expect_layout(%(<div style="position:relative;height:200px;width:300px"><div style="position:absolute;top:0;bottom:0;max-height:100px;display:grid;row-gap:10%">#{rows}</div></div>))
    end
    # …where nothing imposes one, an auto-height grid's percentage row gap is nothing to the height its rows come to and
    # a part of that height between them (CSS Grid 2 §12.1), whatever box it is placed in: an out-of-flow grid with no
    # bottom inset, an item of a flex row that does not stretch it.
    it 'resolves a row gap against the height its rows come to under an auto height' do
      rows = '<div style="height:20px"></div><div style="height:20px"></div>'
      expect_layout(%(<div style="position:relative;padding:5%"><div style="position:absolute;top:0;left:0;right:0;display:grid;row-gap:10%">#{rows}</div></div>))
      expect_layout(%(<div style="display:flex;align-items:flex-start;width:300px"><div style="display:grid;row-gap:10%;width:100px">#{rows}</div><div style="width:50px;height:200px"></div></div>))
    end
  end

  # An `auto-fill` repeat that fits EXACTLY — `20%` five times in 1008px, 4.999… copies in floating point — makes the
  # copy Chrome's fixed point makes (review rv56: 4 tracks, the fifth item on a second row).
  it 'counts an auto-fill repeat that fits exactly' do
    body = '<div style="display:grid;width:1008px;grid-template-columns:repeat(auto-fill, 20%)">' + ('<div>a</div>' * 4) + '<div id="m">e</div></div>'
    expect_layout(body)
    expect(laid_out_rect(body).first(2)).to match([be_within(0.05).of(806.4), eq(0)])
  end

  # Grid items whose content a walk once refused to measure: an inline-block holding a `-webkit-sticky` box or an orphan
  # `display: table-row` in a `min-content`, `fit-content()` and `auto` track — beside a nested grid, a table with a
  # column of its own, or another such grid — and a keyword-width item holding a column-only `inline-table`.
  it 'measures a grid item whose content a walk once refused' do
    sticky  = '<span style="display:inline-block"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</span>'
    row     = '<span style="display:inline-block"><div style="display:table-row"><span>aa bb</span></div></span>'
    nested  = '<div style="display:grid;grid-template-columns:min-content;width:60px"><div>n</div></div>'
    table   = '<table style="border-spacing:0"><colgroup><col style="width:20px"><col></colgroup><tr><td style="padding:0">c</td><td style="padding:0">d</td></tr></table>'
    columns = '<div>a<table style="display:inline-table"><colgroup><col style="width:30px"></colgroup></table></div>'
    [
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a #{sticky}</div><div>x</div></div>),
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a #{row}</div><div>x</div></div>),
      '<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a <span style="display:inline-block">ok</span></div><div>x</div></div>',
      %(<div style="display:grid;grid-template-columns:fit-content(200px);width:400px"><div>a #{sticky}</div></div>),
      %(<div style="display:grid;grid-template-columns:fit-content(200px);width:400px"><div>a #{row}</div></div>),
      %(<div style="display:grid;grid-template-columns:auto auto;width:600px"><div>#{sticky} after</div><div style="height:10px">b</div></div>),
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>#{nested}a #{sticky}</div><div>x</div></div>),
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a #{sticky}</div><div>#{nested}</div></div>),
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>#{table}a #{sticky}</div><div>x</div></div>),
      %(<div style="width:400px">#{table}<div style="display:grid;grid-template-columns:min-content;width:200px"><div>a #{sticky}</div></div></div>),
      %(<div style="width:400px"><div style="display:grid;grid-template-columns:min-content"><div>a #{sticky}</div></div>) +
        '<div style="display:grid;grid-template-columns:min-content"><div>a <span style="display:inline-block">ok</span></div></div></div>',
      %(<div style="width:300px"><div style="display:grid;grid-template-columns:50% 50%"><div style="width:fit-content">#{columns}</div><div>zz</div></div></div>),
      %(<div style="width:300px"><div style="display:grid;grid-template-columns:auto auto"><div style="width:fit-content">#{columns}</div><div>zz</div></div></div>),
      '<div style="display:grid;grid-template-columns:100px;width:400px"><select multiple><option>a</option><option>b</option></select></div>'
    ].each {|body| expect_layout(body) }
  end

  # An item's self-alignment in its area (CSS Box Alignment 3 §6): `normal` stretches an auto-height item to its row —
  # an item in a row another item makes 36 tall is 36, a list box in a 100px track 100 — and one aligned to `start` is
  # as wide as its content, 74.64 in a 350px track (Chrome, each).
  it 'aligns a grid item in its area: stretched, or fit to its content under start' do
    [
      [3, 36, '<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a b</div><div id="m">x</div></div>'],
      [2, 100, '<div style="display:grid;grid-template-columns:100px;width:400px"><select id="m" multiple><option>a</option><option>b</option></select></div>'],
      [2, 74.64, '<div style="display:grid;grid-template-columns:350px;width:400px"><div id="m" style="justify-self:start">a long label</div></div>']
    ].each do |index, chrome, body|
      expect_layout(body)
      expect(laid_out_rect(body)[index]).to be_within(0.01).of(chrome), "#{body}: #m rect[#{index}]"
    end
  end

  # A row imposed on an item is its AREA less the item's margins — a `<p>` in a `minmax(40px, auto)` row beside a 52px
  # item is 20 tall, in a 40px row 8 — and auto rows share a definite height, or a `min-height` where the height is auto
  # (§12.8: two rows of 100 in 200), the rows of a template of `auto` tracks alone among them whether an item is in them
  # or not: three rows of 66.67 from `repeat(2, auto)` and three items, one item 113.33 tall in three tracks of 300
  # (Chrome, each).
  it 'stretches rows and the items in them as far as their margins leave' do
    [
      [3, 20, '<div style="font:16px/20px sans-serif;display:grid;grid-auto-rows:minmax(40px,auto);grid-template-columns:200px 200px;width:400px"><p id="m">p</p><div>x</div></div>'],
      [3, 8, '<div style="font:16px/20px sans-serif;display:grid;grid-auto-rows:40px;grid-template-columns:200px;width:400px"><p id="m">p</p></div>'],
      [1, 100, '<div style="font:16px/20px sans-serif;display:grid;grid-template-columns:100px;min-height:200px;width:400px"><div>a</div><div id="m">b</div></div>'],
      [1, 133.33, '<div style="font:16px/20px sans-serif;display:grid;grid-template-rows:repeat(2,auto);height:200px;width:400px"><div>a</div><div>b</div><div id="m">c</div></div>'],
      [3, 113.33, '<div style="font:16px/20px sans-serif;display:grid;grid-template-rows:auto auto auto;height:300px;width:400px"><div id="m">a</div></div>']
    ].each do |index, chrome, body|
      expect_layout(body)
      expect(laid_out_rect(body)[index]).to be_within(0.01).of(chrome), "#{body}: #m rect[#{index}]"
    end
  end

  # An image button with no image is a button labelled by its `alt`, no replaced element, and stretches across its area —
  # as Chrome 159's and Firefox 162's, while one that shows its image keeps the image's size.
  it 'stretches an image button without an image' do
    body = '<div style="font:16px/20px sans-serif;display:grid;grid-template-columns:200px 200px;width:400px"><input type="image" id="m" alt="x"><div style="height:60px"></div></div>'
    expect_layout(body)
    expect(laid_out_rect(body)).to eq([0, 0, 200, 60])
  end

  # A column is as wide as its items' MARGIN boxes: read without them, an item in an `auto` one was squeezed by its own.
  it "sizes a column by its items' margins" do
    {
      'auto 1fr'        => ['<div style="margin:5px;width:30px">a</div>', 40],
      'min-content 1fr' => ['<canvas width="100" height="50" style="margin:0 5px"></canvas>', 110],
      'auto auto 1fr'   => ['<div style="margin:0 20px;width:30px;grid-column:span 2">a</div>', 70]
    }.each do |columns, (item, chrome)|
      body = %(<div style="display:grid;grid-template-columns:#{columns};width:300px">#{item}<div id="m">b</div></div>)
      expect_layout(body)
      expect(laid_out_rect(body)[0]).to eq(chrome), body
    end
  end

  # Where an absolutely positioned child with no inset of its own sits: aligned in the content box as its only item (CSS
  # Grid 2 §9.1), Chrome 159's and Firefox 162's alike.
  it 'aligns an absolutely positioned child at its static position' do
    {
      ''                                                       => [0, 0],
      'place-items:center'                                     => [90, 25],
      'justify-items:end'                                      => [180, 0],
      'place-items:center;padding:5px;width:190px;height:50px' => [90, 25],
      'place-content:center'                                   => [0, 0]
    }.each do |css, at|
      body = %(<div style="display:grid;width:200px;height:60px;#{css}"><b id="m" style="position:absolute;width:20px;height:10px"></b><i>x</i></div>)
      expect_layout(body)
      expect(laid_out_rect(body)).to eq([*at, 20, 10]), body
    end
    expect(laid_out_rect('<div style="display:grid;width:200px;height:60px"><b id="m" style="position:absolute;width:20px;height:10px;place-self:end"></b></div>')).to eq([180, 50, 20, 10])
  end

  # An rtl grid's columns run from the right, and its alignment with them (CSS Grid 2 §9, CSS Box Alignment 3 §4.1).
  it 'lays the columns of an rtl grid out from the right' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px 50px;direction:rtl"><b class=m>a</b><b class=m>b</b></div>' => [[200, 0, 100, 22], [150, 0, 50, 22]],
      '<div style="display:grid;grid-template-columns:100px 50px;direction:rtl;justify-content:end"><b class=m>a</b><b class=m>b</b></div>' => [[50, 0, 100, 22], [0, 0, 50, 22]],
      '<div style="display:grid;grid-template-columns:100px 50px;direction:rtl;justify-content:left;justify-items:right"><b class=m>a</b><b class=m>b</b></div>' => [[140, 0, 10, 22], [40, 0, 10, 22]],
      '<div style="display:grid;grid-template-columns:100px 50px;direction:rtl;justify-content:center;gap:10px"><b class=m>a</b><b class=m>b</b><b class=m style="grid-column:span 2">c</b></div>' => [[130, 0, 100, 22], [70, 0, 50, 22], [70, 32, 160, 22]],
      '<div style="display:grid;grid-template-columns:100px;direction:rtl"><b class=m style="justify-self:end">a</b><b class=m style="justify-self:left">a</b><b class=m style="justify-self:self-start;direction:ltr">b</b></div>' => [[200, 0, 10, 22], [200, 22, 10, 22], [200, 44, 10, 22]]
    )
  end
  # An `auto` margin takes its area's free space before any alignment does, and leaves no item stretched in its axis
  # (§10.2).
  it 'gives the free space of its area to the auto margins of an item' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px;grid-auto-rows:50px"><b class=m style="margin:auto">a</b><b class=m style="margin-left:auto">b</b><b class=m style="margin-top:auto">c</b><b class=m style="margin:auto 10px auto auto;justify-self:start">d</b></div>' => [[45, 14, 10, 22], [90, 50, 10, 50], [0, 128, 100, 22], [80, 164, 10, 22]],
      '<div style="display:grid;grid-template-columns:100px;grid-auto-rows:50px;direction:rtl"><b class=m style="margin-left:auto">a</b><b class=m style="margin:0 auto;width:120px">a</b></div>' => [[290, 0, 10, 50], [180, 50, 120, 50]]
    )
  end
  # …and an absolutely positioned box aligns in its inset-modified containing block (CSS Positioned Layout 3 §4.3), whatever
  # its container is.
  it 'aligns an absolutely positioned box between its insets' do
    expect_boxes(
      '<div style="position:relative;height:80px"><b class=m style="position:absolute;inset:0;place-self:center">a</b></div>' => [[145, 29, 10, 22]],
      '<div style="position:relative;height:80px"><b class=m style="position:absolute;inset:10px 20px;place-self:end;width:30px;height:20px">a</b></div>' => [[250, 50, 30, 20]],
      '<div style="position:relative;height:80px;direction:rtl"><b class=m style="position:absolute;inset:0;justify-self:start;width:30px;height:20px">a</b></div>' => [[270, 0, 30, 20]],
      '<div style="position:relative;height:80px"><b class=m style="position:absolute;inset:0;margin:auto;place-self:end;width:30px;height:20px">a</b></div>' => [[135, 30, 30, 20]],
      '<div style="position:relative;height:80px"><b class=m style="position:absolute;inset:0 auto auto 5px;place-self:end;width:30px;height:20px">a</b></div>' => [[5, 0, 30, 20]],
      '<div style="position:relative;height:80px"><b class=m style="position:absolute;inset:0;place-self:stretch">a</b></div>' => [[0, 0, 300, 80]],
      '<div style="position:relative;height:80px"><img class=m width=30 height=20 style="position:absolute;inset:0;place-self:center"></div>' => [[135, 30, 30, 20]]
    )
  end

  # An item alone in an `auto` or `fr` track gives a grid its minimum contribution as the grid is made as narrow as it goes:
  # nothing of a scroll container, the `min-width` another declares. Chrome, Firefox and WPT (grid-aspect-ratio-027), where
  # CSS Grid 2 §12.5 says the limited min-content contribution.
  it 'sizes a grid as narrow as its items may be' do
    expect_boxes(
      '<div style="display:flex;width:30px"><div class="m" style="display:grid;grid-template-columns:1fr"><div class="m" style="overflow:auto">aaaaaaaa bb</div></div></div>' =>
        [[0, 0, 30, 44], [0, 0, 30, 44]],
      '<div style="display:flex;width:30px"><div class="m" style="display:grid"><div class="m" style="min-width:20px">aaaaaaaa bb</div><div class="m">cccc</div></div></div>' =>
        [[0, 0, 38, 66], [0, 0, 38, 44], [0, 44, 38, 22]],
      '<div style="display:flex;width:30px"><div class="m" style="display:grid"><div class="m">aaaaaaaa bb</div></div></div>' =>
        [[0, 0, 77, 44], [0, 0, 77, 44]],
      '<div class="m" style="display:grid;width:min-content;grid-template-columns:min-content"><div class="m" style="overflow:auto">aaaa bb</div></div>' =>
        [[0, 0, 38, 44], [0, 0, 38, 44]],
      '<div class="m" style="display:grid;width:max-content"><div class="m" style="min-width:0">aaaa bb</div></div>' =>
        [[0, 0, 67, 22], [0, 0, 67, 22]],
      '<div style="display:flex;height:130px"><div class="m" style="display:grid;grid-template-columns:50px 1fr;aspect-ratio:2"><div class="m" style="grid-column:2;overflow:auto"><div style="width:300px">b</div></div></div></div>' =>
        [[0, 0, 260, 130], [50, 0, 210, 130]]
    )
  end

  # …which says what size it has there too, an `auto` margin only where it goes: one of `normal` fills the room, but a table,
  # which keeps its content's size (CSS Positioned Layout 3 §4.1) — at the side its containing block's lines start from.
  # Chrome's and Firefox's figures.
  it 'sizes an absolutely positioned box between its insets by its own alignment' do
    expect_boxes(
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;display:table">a</div></div>' =>
        [[0, 0, 10, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:10px 20px;display:table;margin:auto">a</div></div>' =>
        [[145, 39, 10, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;display:table;margin:5px;width:30px">a</div></div>' =>
        [[5, 5, 30, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;display:table;margin:5px;width:100%;height:100%">a</div></div>' =>
        [[5, 5, 300, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;display:table;aspect-ratio:2">a</div></div>' =>
        [[0, 0, 10, 22]],
      '<div style="position:relative;height:100px;direction:rtl"><div class="m" style="position:absolute;inset:0;display:table">a</div></div>' =>
        [[290, 0, 10, 22]],
      '<div style="position:relative;width:100px;height:100px;margin:0 50px"><div class="m" style="position:absolute;inset:0;display:table">aaaaaaaaaaaaaaaaa</div></div>' =>
        [[50, 0, 163, 22]],
      '<div style="position:relative;width:100px;height:100px;margin:0 100px;direction:rtl"><div class="m" style="position:absolute;inset:0 20px;display:table">aaaaaaaaaaaa</div></div>' =>
        [[65, 0, 115, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin:auto;place-self:center">a</div></div>' =>
        [[145, 39, 10, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin-left:auto;place-self:start">a</div></div>' =>
        [[290, 0, 10, 22]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin:auto">a</div></div>' =>
        [[0, 0, 300, 100]],
      '<div style="position:relative;height:100px;direction:rtl"><div class="m" style="position:absolute;inset:0;width:20px">a</div></div>' =>
        [[280, 0, 20, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;width:20px;direction:rtl">a</div></div>' =>
        [[0, 0, 20, 100]],
      '<div style="position:relative;height:100px;direction:rtl"><div class="m" style="position:absolute;inset:0;width:20px;margin:0 5px 0 10px">a</div></div>' =>
        [[275, 0, 20, 100]],
      '<div style="position:relative;width:100px;height:100px;margin:0 100px;direction:rtl"><div class="m" style="position:absolute;inset:0;width:140px;margin:auto">a</div></div>' =>
        [[60, 0, 140, 100]],
      '<div style="position:relative;height:100px;direction:rtl"><div class="m" style="position:absolute;left:0;width:20px">a</div></div>' =>
        [[0, 0, 20, 22]]
    )
  end

  # An item of a preferred aspect ratio whose height is an intrinsic keyword is not stretched, and its ratio makes its width of no
  # area's height; one whose ratio does make its width is as wide as its content at least (CSS Sizing 4 §4.3).
  it 'makes no width of a height an item is not stretched to' do
    expect_boxes(
      '<div style="display:grid;width:100px;height:100px"><div class="m" style="height:min-content;aspect-ratio:2;overflow:clip"><div>x</div></div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:grid;width:100px;height:100px"><div class="m" style="height:min-content;aspect-ratio:2"><div>x</div></div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:grid;justify-content:start"><table class="m" style="border-spacing:0;height:min-content;aspect-ratio:2"><tr><td style="padding:0;height:50px"></td></tr></table></div>' =>
        [[0, 0, 0, 50]],
      '<div style="display:grid;justify-content:start"><div class="m" style="height:min-content;aspect-ratio:2"><div style="height:50px"></div></div></div>' =>
        [[0, 0, 0, 50]],
      '<div class="m" style="display:grid;width:10px"><div class="m" style="height:60%;aspect-ratio:1"><div class="m">aaaaaaaaaaa a a a a a a a a</div></div></div>' =>
        [[0, 0, 10, 106], [0, 0, 106, 63], [0, 0, 106, 66]],
      '<div class="m" style="display:grid;width:10px"><div class="m" style="display:grid;height:60%;aspect-ratio:1"><div class="m">aaaaaaaaaaa a a a a a a a a</div></div></div>' =>
        [[0, 0, 10, 106], [0, 0, 106, 63], [0, 0, 106, 66]]
    )
  end

  # A `repeat(<n>, …)` writes no more tracks than placement has lines for (10000, Firefox's: §6.5 lets an implementation
  # clamp the grid), however large the count — a billion copies would be gigabytes of tracks.
  it 'clamps a repeat count to the lines a grid has' do
    %w[20000 1000000000].each do |count|
      body = %(<div id="g" style="display:grid;width:max-content;grid-template-columns:repeat(#{count}, 1px) 7px"><div></div></div>)
      expect(laid_out_session(body).evaluate_script("document.getElementById('g').getBoundingClientRect().width")).to eq(10_007), count
    end
  end

  # A grid container's box is no narrower than its own edges, whatever room it is given: its content box floors at zero
  # (CSS Sizing 3 §3.3) — beside a float that leaves less, it goes below.
  it 'keeps a container as wide as its own borders and padding' do
    expect_boxes(
      '<div style="width:10px"><div class="m" style="display:grid;border:10px solid;padding:3px"><div class="m">abc</div></div></div>' =>
        [[0, 0, 26, 48], [13, 13, 29, 22]],
      '<div class="m" style="display:grid;width:5px;border:10px solid;box-sizing:border-box"><div class="m">abc</div></div>' =>
        [[0, 0, 20, 42], [10, 10, 29, 22]],
      '<div style="width:10px"><div class="m" style="display:flex;border:10px solid"><div class="m">abc</div></div></div>' =>
        [[0, 0, 20, 42], [10, 10, 29, 22]]
    )
  end
end
