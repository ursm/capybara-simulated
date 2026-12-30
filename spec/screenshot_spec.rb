# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/raster'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# `save_screenshot` rasters the laid-out page (ext/csim_native/src/paint.rs) rather than serializing it. There
# is no second geometry: the painter reads the same boxes every geometry query reads, so these
# assert that what the driver BELIEVES about a box is what lands in the pixels.
RSpec.describe 'save_screenshot', engine_global: true do
  # A small viewport on purpose. Every assertion here is about a handful of pixels at known
  # coordinates, so the raster's SIZE proves nothing — but every pixel of it is painted and
  # crosses to the host.
  #
  # A METHOD, not a constant: a constant assigned inside an `RSpec.describe` block lands at TOP
  # LEVEL, so `VIEWPORT` here collided with the one in scroll_into_view_spec.rb — and did it
  # invisibly, because the size assertion compares the raster against the same constant it was
  # rendered from. The suite failed only on the example that actually depends on the number.
  def viewport = [320, 240]

  # …`media` the WPT media fixtures it serves, each at `/` and its name.
  def page_with(body, css: '', media: [])
    html = %(<!DOCTYPE html><html><head><style>body{margin:0;background:#fff;font:16px sans-serif}#{css}</style></head><body>#{body}</body></html>)
    app = lambda {|env|
      name = env['PATH_INFO'].delete_prefix('/')
      next [200, {'content-type' => 'text/html'}, [html]] unless media.include?(name)

      types = {'.webm' => 'video/webm', '.png' => 'image/png'}
      [200, {'content-type' => types.fetch(File.extname(name))}, [File.binread(File.join(__dir__, 'wpt/media', name))]]
    }
    Capybara.register_driver(:sim_shot) {|a| Capybara::Simulated::Driver.new(a, viewport: viewport) }
    s = simulated_session(app, mode: :sim_shot)
    s.visit '/'
    s
  end

  PNG_MAGIC = "\x89PNG\r\n\x1A\n".b

  def shot(session, **opts)
    path = File.join(Dir.tmpdir, "csim-shot-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot(path, **opts)
    img = Raster.read(path)
    yield img, ->(x, y) { img[x, y].first(3) }, path
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  it 'writes a real PNG the size of the viewport' do
    s = page_with('<div></div>')
    shot(s) do |img, _px, path|
      expect(File.binread(path, 8)).to eq(PNG_MAGIC)
      expect([img.width, img.height]).to eq([320, 240])
    end
  end

  # …a translucent one too, whose borders on the far sides, its shadow and its outline a group's own picture left out.
  it 'paints the borders, the shadow and the outline of a `::backdrop`, faded and moved' do
    css = 'dialog{display:none}::backdrop{inset:0 auto auto 0;width:80px;height:60px;border:10px dashed red;outline:4px solid blue;box-shadow:0 0 0 14px lime;opacity:.5;transform:translate(100px,50px)}'
    s = page_with('<dialog id=d></dialog>', css: "#{css}dialog[open]{display:block;left:0;top:200px;margin:0;width:1px;height:1px;border:0;padding:0}")
    s.execute_script('d.showModal()')
    shot(s) do |_img, px|
      red = ->(points) { points.count {|at| px.(*at) == [255, 128, 128] } }
      expect(red.((110...190).map {|x| [x, 125] })).to be_between(30, 60)
      expect(red.((60...120).map {|y| [195, y] })).to be_between(20, 45)
      expect(px.(202, 90)).to eq([128, 128, 255])
      expect(px.(209, 90)).to eq([128, 255, 128])
      expect(px.(50, 40)).to eq([255, 255, 255])
    end
  end

  it 'paints a box where the layout puts it, with its background and border' do
    s = page_with('<div class="box"></div>',
                  css: '.box{width:200px;height:80px;background:rgb(255,0,0);border:4px solid rgb(0,0,255)}')
    shot(s) do |_img, px, _path|
      expect(px.call(2, 40)).to   eq([0, 0, 255])       # inside the 4px border
      expect(px.call(100, 40)).to eq([255, 0, 0])       # the background
      expect(px.call(250, 40)).to eq([255, 255, 255])   # past the box: the page
      expect(px.call(100, 150)).to eq([255, 255, 255])  # below it
    end
  end

  # An overflow clip is the PADDING box: a child pulled out over the border is clipped where the border begins, and
  # the border stays drawn (Chrome) — where the clip was the border box, the child painted over it.
  it 'clips overflowing content at the padding edge, leaving the border' do
    s = page_with('<div class="c"><div class="k"></div></div>',
                  css: '.c{width:100px;height:60px;border:10px solid rgb(0,0,255);overflow:hidden}' \
                       '.k{margin:-20px;width:200px;height:200px;background:rgb(255,0,0)}')
    shot(s) do |_img, px, _path|
      expect(px.call(5, 40)).to eq([0, 0, 255])     # the border, not the child under it
      expect(px.call(60, 40)).to eq([255, 0, 0])    # the child, inside the padding box
    end
  end

  # …and a clip reaches only what its box CONTAINS: an out-of-flow child escapes every clipper between it and its
  # containing block — a fixed one, the viewport's, escapes them all (Chrome paints it whole).
  it 'leaves a fixed child of a clipping box unclipped' do
    s = page_with('<div class="c"><div class="f"></div></div>',
                  css: '.c{margin:20px;width:100px;height:60px;overflow:hidden}' \
                       '.f{position:fixed;right:5px;top:5px;width:60px;height:200px;background:rgb(0,160,0)}')
    shot(s) do |_img, px, _path|
      expect(px.call(290, 150)).to eq([0, 160, 0])
    end
  end

  it 'paints text in its own colour, on the line the flow put it on' do
    # The run positions come from the flow itself (paint.rs `paint_runs`), so the ink has to land inside
    # the paragraph's own box — which is what a painter that re-derived line breaking would miss.
    s = page_with('<p>Hello painter</p>', css: 'p{color:rgb(0,128,0);margin:0;height:20px}')
    shot(s) do |_img, px, _path|
      inked = (0...320).select {|x| (0...20).any? {|y| c = px.call(x, y); c[1] > 90 && c[0] < 120 && c[2] < 120 } }
      expect(inked).not_to be_empty
      expect(inked.max).to be < 200                     # a 12-character run, not the whole width
      expect(px.call(300, 10)).to eq([255, 255, 255])   # nothing painted past the text
    end
  end

  # …and an ANONYMOUS box has to take a shift like any other, which only a painter can say. CSS Grid §4 wraps
  # a grid's contiguous run of bare text in an anonymous block container item; it is in nobody's child list,
  # so a shift that walks the child lists reaches the TEXT NODES inside it and never the box that holds their
  # runs. Measured, without the anonymous box: the ink lands at rows 2..13 while the item's box sits at 60 —
  # the same failure a table's anonymous cell shows ("painted its text at the unshifted origin"), one spec
  # over. Geometry cannot see it: `getBoundingClientRect` on the grid answers 60 either way,
  # and the anonymous item has no element to ask.
  it 'shifts an anonymous grid item\'s runs with the box that moved' do
    s = page_with('<div class="rel"><div class="g">XXXXXX</div></div>',
                  css: '.rel{position:relative;top:60px;width:300px}.g{display:grid;color:rgb(0,0,0)}')
    shot(s) do |_img, px, _path|
      inked = (0...120).select {|y| (0...200).any? {|x| px.call(x, y).sum < 600 } }
      expect(inked).not_to be_empty
      expect(inked.min).to be >= 55, "the run painted at row #{inked.min}, above the shifted box"
      expect(inked.max).to be < 90
    end
  end

  it 'paints the whole document with full: true' do
    s = page_with('<div class="tall"></div>', css: '.tall{height:2000px;background:rgb(0,0,255)}')
    shot(s) {|img, _px, _path| expect(img.height).to eq(240) }
    shot(s, full: true) do |img, px, _path|
      expect(img.height).to be >= 2000
      expect(px.call(10, 1900)).to eq([0, 0, 255])      # past the viewport, still painted
    end
  end

  # …as tall as the root is laid out, its zoom applied — the viewport's scrolling area, in its pixels: Chrome's and
  # Firefox's `scrollHeight` of a 1000px page under `html { zoom: 2 }` is 2000, its body's 1000.
  it 'paints the whole of a zoomed document with full: true' do
    s = page_with('<div class="tall"></div>', css: 'html{zoom:2}.tall{height:1000px;background:rgb(0,0,255)}')
    expect(s.evaluate_script('[document.documentElement.scrollHeight, document.body.scrollHeight]')).to eq([2000, 1000])
    shot(s, full: true) do |img, px, _path|
      expect(img.height).to be >= 2000
      expect(px.call(10, 1900)).to eq([0, 0, 255])
    end
  end

  it 'follows a scroll offset' do
    s = page_with('<div class="a"></div><div class="b"></div>',
                  css: '.a{height:300px;background:rgb(255,0,0)}.b{height:300px;background:rgb(0,0,255)}')
    s.execute_script('window.scrollTo(0, 300)')
    shot(s) {|_img, px, _path| expect(px.call(10, 10)).to eq([0, 0, 255]) }
  end

  it 'draws a replaced element into its content box' do
    # A 40x40 magenta PNG, inline so the fetch is synchronous.
    png = "iVBORw0KGgoAAAANSUhEUgAAACgAAAAoCAIAAAADnC86AAAALElEQVR4nO3NMQkAAAwDsPo33Zko7AnkT5q+iFgsFo" \
          "vFYrFYLBaLxWKxWLxzzs50NT7y1u0AAAAASUVORK5CYII="
    s = page_with(%(<img src="data:image/png;base64,#{png}" style="width:100px;height:60px;border:5px solid rgb(0,0,0)">))
    shot(s) do |_img, px, _path|
      expect(px.call(2, 30)).to  eq([0, 0, 0])          # the border
      expect(px.call(50, 30)).to eq([255, 0, 255])      # the bitmap, inside it
      expect(px.call(200, 30)).to eq([255, 255, 255])   # past the element
    end
  end

  it 'clips a box to its scroll container' do
    s = page_with('<div class="sc"><div class="in"></div></div>',
                  css: '.sc{width:100px;height:100px;overflow:hidden}.in{width:400px;height:40px;background:rgb(0,200,0)}')
    shot(s) do |_img, px, _path|
      expect(px.call(50, 20)).to  eq([0, 200, 0])       # inside the scroller
      expect(px.call(200, 20)).to eq([255, 255, 255])   # the 400px child, clipped away
    end
  end

  it 'follows an inner scroller offset' do
    s = page_with('<div class="sc" id="sc"><div class="a"></div><div class="b"></div></div>',
                  css: '.sc{width:100px;height:100px;overflow:auto}' \
                       '.a{height:100px;background:rgb(255,0,0)}.b{height:100px;background:rgb(0,0,255)}')
    s.execute_script("document.getElementById('sc').scrollTop = 100")
    shot(s) {|_img, px, _path| expect(px.call(50, 20)).to eq([0, 0, 255]) }
  end

  it 'paints positioned content above in-flow content, by z-index' do
    # `.over` comes FIRST in the DOM, so tree order alone would bury it.
    s = page_with('<div class="over"></div><div class="under"></div><div class="flow"></div>',
                  css: '.over,.under{position:absolute;left:0;top:0;width:100px;height:100px}' \
                       '.over{background:rgb(0,0,255);z-index:2}.under{background:rgb(255,0,0);z-index:1}' \
                       '.flow{width:100px;height:100px;background:rgb(0,200,0)}')
    shot(s) {|_img, px, _path| expect(px.call(50, 50)).to eq([0, 0, 255]) }
  end

  # The appendix E phases inside one context (spec/paint_order_spec.rb holds the same shapes against Chrome's
  # `elementFromPoint`): placement order put the block laid out after a float over it, and a float laid out after
  # an inline-block over that.
  it 'paints a float over the blocks around it and under the inline-level content' do
    s = page_with('<div class="f"></div><div class="b"></div>' \
                  '<div class="line"><span class="ib"></span></div><div class="f late"></div>',
                  css: '.f{float:left;width:100px;height:100px;background:rgb(255,0,0)}.b{height:50px;background:rgb(0,0,255)}' \
                       '.line{clear:both;height:100px}.ib{display:inline-block;width:80px;height:40px;background:rgb(0,200,0)}' \
                       '.late{margin-top:-100px}')
    shot(s) do |_img, px, _path|
      expect(px.call(50, 25)).to eq([255, 0, 0])     # the float, over the block beside it
      expect(px.call(50, 120)).to eq([0, 200, 0])    # the inline-block, over the float placed after it
      expect(px.call(90, 120)).to eq([255, 0, 0])    # …and the float past it
    end
  end

  # …and a block-level REPLACED element's image paints with the lines, over a float laid over its box (Chrome: red at
  # the centre, where drawing the bitmap with the box put the float's blue there).
  it 'paints a block-level image over a float laid over it' do
    s = page_with('<canvas id="c" width="100" height="100" style="display:block"></canvas><div class="f"></div>' \
                  '<script>const g = document.getElementById("c").getContext("2d"); g.fillStyle = "rgb(255,0,0)"; ' \
                  'g.fillRect(0, 0, 100, 100)</script>',
                  css: '.f{float:left;width:100px;height:100px;margin-top:-100px;background:rgb(0,0,255)}')
    shot(s) {|_img, px, _path| expect(px.call(50, 50)).to eq([255, 0, 0]) }
  end

  # A box's text paints with the box — in its context's inline phase — not over everything: a positioned box
  # placed over a paragraph hides its words.
  it 'paints text under a positioned box laid over it' do
    s = page_with('<p>XXXXXXXX</p><div class="over"></div>',
                  css: 'p{margin:0;font-size:32px;color:rgb(0,200,0)}' \
                       '.over{position:absolute;left:0;top:0;width:320px;height:60px;background:rgb(0,0,255)}')
    shot(s) do |_img, px, _path|
      expect((0...320).step(2).all? {|x| (0...60).step(2).all? {|y| px.call(x, y) == [0, 0, 255] } }).to be(true)
    end
  end

  it 'gives each run the advance the flow reserved, so words keep their gaps' do
    # The rasteriser measures a run differently from the flow — for a system font it reports the
    # rounded ink width, where layout sums the face's own `hmtx` advances. Drawing at the
    # rasteriser's width made words overrun the space after them; the painter condenses to the
    # flow's figure instead. What this pins is that the figure travels with the run at all.
    s = page_with('<p id="p">The painter reads the same boxes</p>', css: 'p{margin:0;font:14px sans-serif}')
    runs = s.evaluate_script('RustyRacer.steps.paintRuns()')
    words = runs.map {|r| r['text'] }
    expect(words).to eq(%w[The painter reads the same boxes])
    expect(runs.map {|r| r['width'] }).to all(be > 0)
    # …and each run starts past the end of the one before it: a gap, never an overlap.
    runs.each_cons(2) do |a, b|
      expect(b['x']).to be >= (a['x'] + a['width'])
    end
  end

  # A float whose height is AUTO is laid out TWICE — once to learn the height its band search needs, then
  # again where that search puts it — and only the second placement is real. The first left its text runs
  # behind at the position the float was about to leave: a wrapped row of `float: left` columns painted every
  # label on the row above, piled at the right edge, with the boxes in the right places all along. Geometry
  # cannot see this; only the painter can.
  it 'paints an auto-height float where its second placement put it' do
    s = page_with('<div style="width:200px">' + (1..6).map {|i| %(<div style="float:left;width:60px">c#{i}</div>) }.join + '</div>')
    recorded = s.evaluate_script('RustyRacer.steps.paintRuns()').map {|r| [r['text'], [r['x'].round, r['y'].round]] }
    runs = recorded.to_h
    boxes = s.evaluate_script(<<~JS).to_h {|t, x, y| [t, [x.round, y.round]] }
      [...document.querySelectorAll('div div')].map(e => {
        const r = e.getBoundingClientRect(); return [e.textContent, r.x, r.y];
      })
    JS
    expect(recorded.map(&:first).sort).to eq(%w[c1 c2 c3 c4 c5 c6])   # each recorded ONCE — the probe's
                                                                      # placement must leave no ghost behind
    expect(runs).to eq(boxes)                             # …and where its own box is
    expect(boxes['c4'][1]).to be > boxes['c1'][1]         # …with the row that wrapped genuinely below
  end

  # ONE INVARIANT, everywhere a box moves after it is laid out: its recorded GLYPHS move with it. A flex item
  # is placed on the main axis first and aligned on the cross axis only once its line's size is known; an
  # out-of-flow box is placed against a height nobody knows until its own flow has run; an atomic drops to its
  # line's baseline; a cell takes `vertical-align`; a relative inline carries its content. Each of those left
  # the glyphs behind — `align-items: center` painted its label at the top of the row, a `bottom`-anchored
  # tooltip painted its text below itself, a `left: 30px` span left its word — and GEOMETRY SAW NOTHING WRONG,
  # because every box was right. A box laid out TWICE has the mirror problem: the first layout's runs are a
  # second copy of every glyph, and dropping them by index moved every other box's.
  #
  # So a run belongs to the box that laid it out, a shift carries each box's own runs with it (which is what
  # keeps a `fixed` descendant's glyphs still, since its box deliberately does not move), and a box laid out
  # again marks what it recorded before as dead.
  it 'paints every box that moves after layout where it ended up' do
    {
      'align-items:center'    => '<div style="display:flex;align-items:center;height:60px;width:200px"><div>hi</div></div>',
      'align-items:flex-end'  => '<div style="display:flex;align-items:flex-end;height:60px;width:200px"><div>hi</div></div>',
      'flex-wrap second line' => '<div style="display:flex;flex-wrap:wrap;width:100px"><div style="width:60px">a</div><div style="width:60px">b</div></div>',
      'stretch that grows'    => '<div style="display:flex;align-items:stretch;height:60px;width:200px"><div>hi</div></div>',
      'two stretch items'     => '<div style="display:flex;height:60px;width:200px"><div>aa</div><div>bb</div></div>',
      'stretch + self:center' => '<div style="display:flex;height:60px;width:200px"><div>aa</div><div style="align-self:center">bb</div></div>',
      'plain column'          => '<div style="display:flex;flex-direction:column;width:200px"><div>aa</div><div>bb</div></div>',
      'column flex:1'         => '<div style="display:flex;flex-direction:column;height:60px;width:200px"><div style="flex:1">a</div><div style="flex:1">b</div></div>',
      'column flex:1 + auto'  => '<div style="display:flex;flex-direction:column;height:100px;width:200px"><div style="flex:1">aa</div><div>bb</div></div>',
      'bottom-anchored'       => '<div style="position:relative;height:100px;width:200px"><div style="position:absolute;bottom:10px">tip</div></div>',
      'flex-aligned abspos'   => '<div style="display:flex;align-items:center;height:100px;width:200px;position:relative"><div style="position:absolute">dd</div></div>',
      'fixed in centred item' => '<div style="display:flex;align-items:center;height:60px;width:200px"><div><span style="position:fixed;top:5px;left:100px">fx</span></div></div>',
      'relative inline'       => '<div style="width:200px"><span style="position:relative;left:30px;top:10px">aa</span></div>',
      # …the two shifts this model replaced an index range for, both A/B-proven: an ATOMIC inline drops to its
      # line's baseline after it is laid out (without the per-box shift its glyphs stay at the line's top, 0
      # where the box is at 2), and an out-of-flow box takes its static position from a line `text-align`
      # then moves (run at 14 where the box is at 107). The second needs its containing block already SIZED —
      # with `position: relative` on the line's own block the box is held back instead, and the alignment
      # nudges a static position rather than anything recorded.
      'atomic on a baseline'  => '<div style="width:200px;font-size:24px;line-height:40px">' \
                                 '<span style="display:inline-block;font-size:10px;vertical-align:middle">at</span></div>',
      'static on a centred line' => '<div style="width:200px;text-align:center">' \
                                    '<b>hi</b><span style="position:absolute">st</span></div>',
      # …and a TABLE inside a subtree that moves. Its anonymous cell holds the runs and is in nobody's child
      # list — `anonTableCell` wraps the table's own DOM children, so a walk over the child list reaches
      # those children and never the cell around them, and the cell's own box and runs stayed behind. That
      # hole was FIVE movers wide (measured: each of the shapes below painted its text at the origin while
      # its box sat where the mover put it); the `position: relative` one is the odd case that worked, since
      # a relative block used to be laid out already-shifted. These are the only instrument that can see it.
      'table in a relative block' => '<div style="width:200px"><div style="position:relative;left:30px;top:10px">' \
                                     '<div style="display:table">tt</div></div></div>',
      'table under a relative grandparent' => '<div style="width:200px"><div style="position:relative;top:12px">' \
                                              '<div><div style="display:table">gg</div></div></div></div>',
      'table in an auto-height float' => '<div style="width:200px;overflow:hidden">' \
                                         '<div style="float:left"><div style="display:table">ff</div></div></div>',
      'table in a centred flex item' => '<div style="display:flex;align-items:center;height:60px;width:200px">' \
                                        '<div><div style="display:table">hh</div></div></div>',
      'table on a flex-wrap second line' => '<div style="display:flex;flex-wrap:wrap;width:100px">' \
                                            '<div style="width:60px">a</div><div style="width:60px">' \
                                            '<div style="display:table">bb</div></div></div>',
      'table in a bottom-anchored abspos' => '<div style="position:relative;height:100px;width:200px">' \
                                             '<div style="position:absolute;bottom:10px">' \
                                             '<div style="display:table">cc</div></div></div>',
      'table in an atomic on a baseline' => '<div style="width:200px;font-size:24px;line-height:40px">' \
                                            '<span style="display:inline-block;font-size:10px;vertical-align:middle">' \
                                            '<div style="display:table">dd</div></span></div>',
      # …(the box query below is `div div`, so the table under test is wrapped in a plain div here)
      'table in a middle-aligned cell' => '<table style="border-spacing:0"><tr style="height:60px">' \
                                          '<td style="vertical-align:middle;padding:0"><div>' \
                                          '<div style="display:table">jj</div></div></td></tr></table>'
    }.each do |label, body|
      s = page_with(body)
      runs = s.evaluate_script('RustyRacer.steps.paintRuns()').map {|r| [r['text'], r['x'].round, r['y'].round] }
      boxes = s.evaluate_script(<<~JS).map {|t, x, y| [t, x.round, y.round] }
        [...document.querySelectorAll('div div, span, b')].filter(e => !e.children.length)
          .map(e => { const r = e.getBoundingClientRect(); return [e.textContent, r.x, r.y]; })
      JS
      # Sorted, because the painter's order is PAINT order and the query's is DOM order — a wrapped or
      # aligned line puts them in different sequences. What is asserted is that each glyph run exists exactly
      # ONCE and sits on its own box: a doubled run or one piled on a neighbour fails either way. (Every
      # shape uses DISTINCT labels, which is what the sort rests on — two runs reading the same text could
      # swap boxes and still sort equal. And these pages neither scroll nor transform, so the painter's
      # DOCUMENT coordinates and `getBoundingClientRect`'s viewport ones are the same numbers.)
      expect([label, runs.sort]).to eq([label, boxes.sort])
    end
  end

  # …and the runs a relative inline carries are bucketed onto it as they are RECORDED, by walking from the
  # run's owner up the FLAT tree — the chain of boxes that actually laid it out. Walking `_parent` climbs out
  # of a shadow tree instead: a relative inline in the shadow, wrapping a `<slot>`, never matched the
  # light-DOM run's ancestors, so the box moved and the word stayed.
  it "moves a relative inline's slotted text with it" do
    s = page_with('<div id="h"><b>bb</b></div>')
    s.evaluate_script(<<~JS)
      document.getElementById('h').attachShadow({ mode: 'open' }).innerHTML =
        '<div style="width:200px"><span style="position:relative;left:40px;top:12px"><slot></slot></span></div>'
    JS
    s.evaluate_script('document.body.offsetHeight')
    runs = s.evaluate_script('RustyRacer.steps.paintRuns()').map {|r| [r['text'], r['x'].round, r['y'].round] }
    box  = s.evaluate_script("(r => [r.x, r.y])(document.querySelector('b').getBoundingClientRect())").map(&:round)
    expect(box).to eq([40, 12])          # …the shadow's relative inline moved the slotted box
    expect(runs).to eq([['bb', 40, 12]]) # …and its glyphs went with it
  end

  # A form control's text is the UA's to draw — a text field's CURRENT value (its placeholder while that is empty, in
  # `::placeholder`'s colour, Chrome's rgb(117, 117, 117) by default), a password as bullets, a dropdown's selected
  # option by its rendered label (an empty `label` attribute is its text), a button input's label — and no line of the
  # page's places it — not what the layout happens to lay out of the controls' CHILDREN: a textarea's default text
  # whatever has been typed, every option of a dropdown, and nothing at all for an input.
  it 'paints the text a form control shows' do
    s = page_with(<<~HTML)
      <textarea id="t">default</textarea><input placeholder="ph" style="color:rgb(0,0,255)"><input type="password" value="abc">
      <select><option>one</option><option selected label="">two</option></select><input type="submit">
    HTML
    s.find('#t').set('typed')
    runs = s.evaluate_script('RustyRacer.steps.paintRuns().map((r) => r.text)')
    expect(runs).to eq(%W[typed ph ••• two Submit])
    expect(s.evaluate_script('getComputedStyle(document.querySelector("input"), "::placeholder").color')).to eq('rgb(117, 117, 117)')
  end

  # …and a placeholder is a text field's or a textarea's: a button input's `placeholder` shows nothing (Chrome).
  it 'paints no placeholder on a button input' do
    s = page_with('<input type="submit" value="" placeholder="P1"><input type="button" placeholder="P2">')
    expect(s.evaluate_script('RustyRacer.steps.paintRuns().map((r) => r.text)')).to eq([])
  end

  # A box's OWN overflow clips its content — its text included, which the painter drew clipped only by the boxes
  # AROUND the one that owns it: a narrow input's value, and an `overflow: hidden` line, inked far past the box.
  it 'clips a box’s text to the box' do
    s = page_with(<<~HTML)
      <input style="width:60px" value="WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"><div style="width:60px;overflow:hidden;white-space:nowrap">WWWWWWWWWWWWWWWWWWWWWWW</div>
    HTML
    boxes = s.evaluate_script("['input', 'div'].map((q) => (r => [r.right, r.top, r.bottom])(document.querySelector(q).getBoundingClientRect()))")
    shot(s) do |_img, px, _path|
      boxes.each do |right, top, bottom|
        ink = ((right.ceil + 2)...300).sum {|x| (top.ceil...bottom.floor).count {|y| px.call(x, y).max < 128 } }
        expect(ink).to eq(0)
      end
    end
  end

  # A cell's bare TEXT is vertically aligned in the paint like its block children (§17.5.3) — the UA default is
  # middle. Cell text carries no DOM geometry in this driver (getBoundingClientRect / Range see nothing), so the
  # alignment is observable ONLY through the painter's recorded runs.
  def cell_text_y(va)
    s = page_with(%(<table id="t"><tr><td style="padding:0"><div style="width:20px;height:80px"></div></td>) +
                  %(<td style="padding:0;vertical-align:#{va}">Hi</td></tr></table>), css: 'table{border-spacing:0}')
    runs = s.evaluate_script('RustyRacer.steps.paintRuns()')
    top  = s.evaluate_script("document.getElementById('t').getBoundingClientRect().y")
    hi   = runs.find {|r| r['text'].to_s.include?('Hi') }
    (hi['y'] - top).round(2)
  end
  it 'vertically aligns a cell bare text in the paint (middle default / top / bottom)' do
    top, mid, bot = cell_text_y('top'), cell_text_y('middle'), cell_text_y('bottom')
    expect(top).to eq(0)                                        # top: at the cell content top
    expect(bot - top).to be > 30                                # bottom: pushed to the bottom of the 80px row
    expect(mid - top).to be_within(0.5).of((bot - top) / 2.0)   # middle: exactly halfway (the UA default)
  end

  # A cell's text follows the cell to its final row in the paint: a declared table height makes the rows taller
  # than their content and shifts them down, and the text (recorded runs) moves with the row, not left behind up
  # in the first row.
  it 'paints a cell text on the row the flow placed it (declared-height table)' do
    s = page_with('<table id="t" style="height:200px"><tr><td style="padding:0">R1</td></tr><tr><td style="padding:0">R2</td></tr></table>', css: 'table{border-spacing:0}')
    runs = s.evaluate_script('RustyRacer.steps.paintRuns()')
    top  = s.evaluate_script("document.getElementById('t').getBoundingClientRect().y")
    y = ->(t) { r = runs.find {|x| x['text'].to_s.include?(t) }; (r['y'] - top).round(2) }
    expect(y.('R2')).to be > 90                 # the second row sits in the lower half of the 200px table
    expect(y.('R2') - y.('R1')).to be > 90      # a full row below the first, not stacked at the top
  end

  # ── Transforms ────────────────────────────────────────────────────────────────────────────
  # The painter hands the canvas the matrix and draws in the coordinates layout gave it, so the
  # box, its borders, its bitmap and its text runs all move together. What these pin is that the
  # picture agrees with what `getBoundingClientRect` reports — there is one geometry.

  it 'moves a box and the text inside it together' do
    s = page_with('<div class="t">Hi</div>',
                  css: '.t{width:60px;height:20px;background:rgb(255,0,0);color:rgb(0,0,255);' \
                       'margin:0;transform:translateX(100px)}')
    shot(s) do |_img, px, _path|
      expect(px.call(10, 10)).to  eq([255, 255, 255])   # where the box was laid out
      expect(px.call(130, 10)).to eq([255, 0, 0])       # where the transform puts it
      inked = (0...320).select {|x| (0...20).any? {|y| px.call(x, y)[2] > 150 && px.call(x, y)[0] < 120 } }
      expect(inked).not_to be_empty
      expect(inked.min).to be >= 100                    # the ink travelled with its box
    end
  end

  it 'scales about the transform-origin' do
    # `transform-origin: 0 0` keeps the top-left corner still, so a 2x box covers twice the extent.
    s = page_with('<div class="t"></div>',
                  css: '.t{width:50px;height:50px;background:rgb(0,200,0);' \
                       'transform:scale(2);transform-origin:0 0}')
    shot(s) do |_img, px, _path|
      expect(px.call(2, 2)).to    eq([0, 200, 0])
      expect(px.call(95, 95)).to  eq([0, 200, 0])       # inside the scaled box
      expect(px.call(105, 105)).to eq([255, 255, 255])  # past it
    end
  end

  it 'rotates a box into the quad it is, not into its bounding rectangle' do
    # 90deg about the centre turns a 100x20 bar into a 20x100 one. A painter that drew the
    # bounding rect would fill the whole 100x100 square instead.
    s = page_with('<div class="t"></div>',
                  css: '.t{width:100px;height:20px;background:rgb(255,0,0);transform:rotate(90deg)}')
    shot(s) do |_img, px, _path|
      expect(px.call(50, 50)).to eq([255, 0, 0])        # the bar, stood up
      expect(px.call(10, 10)).to eq([255, 255, 255])    # a corner of the bounding square
      expect(px.call(90, 90)).to eq([255, 255, 255])
    end
  end

  it 'composes a nested transform exactly once' do
    s = page_with('<div class="o"><div class="i"></div></div>',
                  css: '.o{transform:translateX(100px)}' \
                       '.i{width:20px;height:20px;background:rgb(0,0,255);transform:translateX(20px)}')
    shot(s) do |_img, px, _path|
      expect(px.call(130, 10)).to eq([0, 0, 255])       # 100 + 20, applied once
      expect(px.call(110, 10)).to eq([255, 255, 255])   # not the parent's shift alone
      expect(px.call(150, 10)).to eq([255, 255, 255])   # and not applied twice
    end
  end

  # The clip belongs to the CLIPPER, not to what it clips. Drawn under the clipped element's own
  # matrix the scrollport travelled with its child, and ink appeared where a browser paints none.
  it 'holds an overflow clip still while its child transforms out of it' do
    s = page_with('<div class="sc"><div class="in"></div></div>',
                  css: '.sc{width:100px;height:100px;overflow:hidden}' \
                       '.in{width:50px;height:50px;background:rgb(255,0,0);transform:translateX(150px)}')
    shot(s) do |_img, px, _path|
      expect(px.call(170, 25)).to eq([255, 255, 255])   # where the transform sends it: clipped away
      expect(px.call(25, 25)).to  eq([255, 255, 255])   # and it did not stay behind either
    end
  end

  it 'clips in the clipper own space when the clipper is the transformed one' do
    s = page_with('<div class="sc"><div class="in"></div></div>',
                  css: '.sc{width:100px;height:100px;overflow:hidden;transform:translateX(100px)}' \
                       '.in{width:400px;height:40px;background:rgb(0,200,0)}')
    shot(s) do |_img, px, _path|
      expect(px.call(150, 20)).to eq([0, 200, 0])       # inside the moved scrollport
      expect(px.call(50, 20)).to  eq([255, 255, 255])   # the scrollport is not where it was laid out
      expect(px.call(250, 20)).to eq([255, 255, 255])   # the 400px child, still clipped
    end
  end

  # `clip` and `clip-path` (CSS Masking 1) clip what an element paints to the region the hit test leaves it: a point
  # painted the element's is one `elementFromPoint` finds it at, and a point clipped away is neither.
  it 'paints a clip-path where the hit test takes the box, and nothing where it does not' do
    s = page_with('<div class="c"></div>',
                  css: '.c{width:100px;height:100px;background:rgb(255,0,0);clip-path:circle(40px at 50px 50px)}')
    hits = (0...100).map {|x| s.evaluate_script("document.elementFromPoint(#{x} + 0.5, 50.5) === document.querySelector('.c')") }
    shot(s) do |_img, px, _path|
      expect(px.call(50, 50)).to eq([255, 0, 0])
      expect(px.call(4, 4)).to   eq([255, 255, 255])   # a corner of the box, outside the circle
      expect((0...100).map {|x| px.call(x, 50)[1] < 128 }).to eq(hits)
    end
  end

  # `clip` applies to an absolutely positioned element alone, from its border box's corner, `auto` its edge.
  it 'clips an absolutely positioned box to its clip rectangle, and no other' do
    s = page_with('<div class="a"></div><div class="s"></div>',
                  css: '.a{position:absolute;left:0;top:0;width:100px;height:100px;background:rgb(255,0,0);clip:rect(10px,auto,auto,60px)}' \
                       '.s{margin-top:120px;width:100px;height:40px;background:rgb(0,0,255);clip:rect(0,10px,10px,0)}')
    shot(s) do |_img, px, _path|
      expect(px.call(80, 50)).to  eq([255, 0, 0])
      expect(px.call(30, 50)).to  eq([255, 255, 255])   # left of the rectangle
      expect(px.call(80, 5)).to   eq([255, 255, 255])   # above it
      expect(px.call(50, 140)).to eq([0, 0, 255])       # a static box: no clip
    end
  end

  # A clip clips the element's whole group — its children, an out-of-flow one too — in its own space; a `<clipPath>`
  # it names is the union of its children, in the box's bounding-box units where it says so.
  it "clips a group to its element's clip-path, a <clipPath> one and a transformed one" do
    s = page_with(<<~HTML, css: '.g{position:relative;width:100px;height:70px}.k{position:absolute;left:-50px;top:0;width:200px;height:70px;background:rgb(0,160,0)}')
      <div class="g" style="clip-path:inset(0 0 35px 0)"><div class="k"></div></div>
      <div class="g" style="clip-path:url(#halves)"><div class="k"></div></div>
      <div class="g" style="clip-path:inset(15px);transform:translateX(100px)"><div class="k"></div></div>
      <svg width="0" height="0" style="position:absolute"><clipPath id="halves" clipPathUnits="objectBoundingBox">
        <rect width="0.5" height="0.5"/><rect x="0.5" y="0.5" width="0.5" height="0.5"/>
      </clipPath></svg>
    HTML
    shot(s) do |_img, px, _path|
      expect(px.call(50, 17)).to  eq([0, 160, 0])
      expect(px.call(50, 52)).to  eq([255, 255, 255])   # the inset's bottom half
      expect(px.call(120, 17)).to eq([255, 255, 255])   # the child overflowing the box: clipped with it
      expect(px.call(17, 87)).to  eq([0, 160, 0])
      expect(px.call(52, 122)).to eq([0, 160, 0])
      expect(px.call(52, 87)).to  eq([255, 255, 255])   # neither rectangle of the <clipPath>
      expect(px.call(150, 175)).to eq([0, 160, 0])      # the inset, moved with the box
      expect(px.call(105, 175)).to eq([255, 255, 255])
      expect(px.call(195, 175)).to eq([255, 255, 255])
    end
  end

  # A `<video>` paints the frame it represents — the first of its resource, the one `drawImage` draws — fitted into its
  # content box as its `object-fit` says (`contain`, the UA style sheet's), over its background.
  it "paints a video's frame, contained in its box" do
    s = page_with('<video src="/2x2-green.webm"></video>', css: 'video{display:block;width:80px;height:40px;background:rgb(200,200,200)}',
                                                           media: ['2x2-green.webm'])
    s.evaluate_async_script(<<~JS)
      const done = arguments[0], v = document.querySelector('video');
      if (v.readyState >= 2) done(); else v.onloadeddata = () => done();
    JS
    shot(s) do |_img, px, _path|
      expect(px.call(40, 20)).to satisfy {|(r, g, b)| r < 60 && g > 100 && b < 60 }
      expect(px.call(10, 20)).to eq([200, 200, 200])   # the box either side of the square frame
      expect(px.call(70, 20)).to eq([200, 200, 200])
    end
  end

  # A `<clipPath>`'s content is painted as the hit test reads it: styled — a child's own `clip-path` clipping it — and,
  # in `objectBoundingBox` units, under the clipPath's `transform` taken in the user space of what it clips (Chrome and
  # Firefox both rotate this square about the point (0.5px, 0.5px), leaving a triangle at the left edge).
  it "paints a <clipPath>'s content as the hit test reads it" do
    s = page_with(<<~HTML, css: 'div{position:absolute;top:0;width:100px;height:100px;background:#0a0}')
      <svg width="0" height="0" style="position:absolute">
        <clipPath id="a" clipPathUnits="objectBoundingBox" transform="rotate(45 .5 .5)">
          <rect x=".25" y=".25" width=".5" height=".5"/>
        </clipPath>
        <clipPath id="b"><circle cx="50" cy="50" r="40" clip-path="url(#h)"/></clipPath>
        <clipPath id="h"><rect width="50" height="100"/></clipPath>
      </svg>
      <div id="x" style="left:0;clip-path:url(#a)"></div><div id="y" style="left:120px;clip-path:url(#b)"></div>
    HTML
    shot(s) do |_img, px, _path|
      expect(px.call(10, 50)).to eq([0, 170, 0])        # the triangle at the left edge
      expect(px.call(50, 50)).to eq([255, 255, 255])    # not a diamond about the centre
      expect(px.call(150, 50)).to eq([0, 170, 0])       # the circle's left half
      expect(px.call(190, 50)).to eq([255, 255, 255])   # its right half clipped by its own clip-path
    end
    hits = s.evaluate_script('[[10, 50], [50, 50], [150, 50], [190, 50]].map(([x, y]) => document.elementFromPoint(x, y).id || "page")')
    expect(hits).to eq(%w[x page y page])
  end

  # …and its poster frame where `poster` names one: while it has no video to show, and while it is paused at its first
  # frame with its show poster flag set — until it first seeks or plays. A second video naming the same poster, which
  # the page fetched once, shows it too, and so does a third given its `poster` once it is in the document.
  it "paints a video's poster frame until it seeks" do
    s = page_with('<video src="/2x2-green.webm" poster="/poster.png"></video><video poster="/poster.png"></video>',
                  css: 'video{display:block;width:102px;height:77px}', media: ['2x2-green.webm', 'poster.png'])
    s.evaluate_async_script(<<~JS)
      const done = arguments[0], v = document.querySelector('video');
      if (v.readyState >= 2) done(); else v.onloadeddata = () => done();
    JS
    poster = Raster.read(File.join(__dir__, 'wpt/media/poster.png'))
    shot(s) do |_img, px, _path|
      expect(px.call(51, 38)).to eq(poster[51, 38].first(3))        # the 102x77 poster, drawn at its own size
      expect(px.call(20, 77 + 60)).to eq(poster[20, 60].first(3))
    end
    s.execute_script(<<~JS)
      document.querySelector('video').currentTime = 0;
      document.body.append(document.createElement('video'));
      document.querySelectorAll('video')[2].setAttribute('poster', '/poster.png');
    JS
    shot(s) do |_img, px, _path|
      expect(px.call(51, 38)).to satisfy {|(r, g, b)| r < 60 && g > 100 && b < 60 }
      expect(px.call(20, 77 + 60)).to eq(poster[20, 60].first(3))
      expect(px.call(20, 154 + 60)).to eq(poster[20, 60].first(3))
    end
  end

  # (…an image of another origin, whose response no script reads)
  it "paints a background and a poster frame of another origin's", :every_host_local do
    s = page_with(
      '<div></div><video poster="http://other.test/poster.png?video"></video>',
      css:   'div,video{display:block;width:102px;height:77px}div{background:url(http://other.test/poster.png)}',
      media: ['poster.png']
    )
    poster = Raster.read(File.join(__dir__, 'wpt/media/poster.png'))
    shot(s) do |_img, px, _path|
      expect(px.call(20, 60)).to eq(poster[20, 60].first(3))
      expect(px.call(20, 77 + 60)).to eq(poster[20, 60].first(3))
    end
  end

  # …and laid out by its poster frame's size while it shows that, by its video's once it seeks: walked again, not spliced
  # back from the last pass with the poster's (media.rs `video_resized`).
  it 'lays a video out by its frame once it seeks from its poster' do
    s = page_with('<p>a</p><video src="/2x2-green.webm" poster="/poster.png"></video>', css: 'video{display:block}', media: ['2x2-green.webm', 'poster.png'])
    s.evaluate_async_script(<<~JS)
      const done = arguments[0], v = document.querySelector('video');
      if (v.readyState >= 2) done(); else v.onloadeddata = () => done();
    JS
    expect(s.evaluate_script("document.querySelector('video').getBoundingClientRect().width")).to eq(102)
    s.execute_script("document.querySelector('p').textContent = 'b'; document.body.offsetHeight; document.querySelector('video').currentTime = 0")
    expect(s.evaluate_script("document.querySelector('video').getBoundingClientRect().width")).to eq(2)
  end

  # A fieldset's block-start border is painted across the middle of its legend, its background from there on, and none of
  # it behind the legend's border box at its static position (HTML §15.3.12) — round corners, a border wider than the
  # legend, a vertical fieldset, a legend moved off its gap and one its fieldset does not clip, and an outline round the
  # border box, legend and all, where a shadow is of the border's own box. Chrome and Firefox paint each of these pixels
  # alike.
  it "paints a fieldset's border across its legend, with a gap behind it" do
    s = page_with(
      %w[a b c d e f g].map {|id| "<fieldset id=#{id}><legend></legend></fieldset>" }.join,
      css: 'fieldset{position:absolute;margin:0;padding:0;box-sizing:border-box;min-width:0;width:100px;border:4px solid #f00;background:#ff0}legend{padding:0;width:30px;height:20px}' \
           '#a{left:10px;top:10px;height:60px}#a>legend{margin-left:20px}' \
           '#b{left:120px;top:10px;height:60px;border-radius:12px}#b>legend{margin-left:20px}' \
           '#c{left:10px;top:90px;height:60px;border-top-width:40px}' \
           '#d{left:120px;top:90px;width:60px;height:80px;writing-mode:vertical-rl}#d>legend{width:20px;height:30px;margin-top:20px}' \
           '#e{left:200px;top:90px;height:60px}#e>legend{position:relative;left:50px;background:#00f}' \
           '#f{left:10px;top:170px;height:60px;overflow:hidden}#f>legend{background:#00f}' \
           '#g{left:120px;top:180px;height:60px;outline:3px solid #00f;box-shadow:0 0 0 2px #0f0}#g>legend{margin-left:20px}'
    )
    white, red, yellow, blue, green = [255, 255, 255], [255, 0, 0], [255, 255, 0], [0, 0, 255], [0, 255, 0]
    shot(s) do |_img, px, _path|
      expect([[12, 12], [12, 20], [45, 20], [90, 20], [90, 30], [45, 68]].map {|x, y| px.call(x, y) }).to eq([white, red, yellow, red, yellow, red])
      expect([[121, 19], [125, 30], [155, 20], [190, 20]].map {|x, y| px.call(x, y) }).to eq([white, yellow, yellow, red])
      expect([[12, 92], [20, 95], [20, 110], [20, 126], [60, 110]].map {|x, y| px.call(x, y) }).to eq([red, yellow, yellow, yellow, red])
      expect([[178, 100], [168, 100], [168, 125], [168, 160], [122, 130]].map {|x, y| px.call(x, y) }).to eq([white, red, yellow, red, red])
      expect([[210, 100], [260, 100], [290, 100]].map {|x, y| px.call(x, y) }).to eq([yellow, blue, red])
      expect([[20, 172], [20, 189], [80, 172], [80, 180]].map {|x, y| px.call(x, y) }).to eq([blue, blue, white, red])
      expect([[190, 178], [190, 183], [190, 187], [190, 190], [155, 187], [155, 190]].map {|x, y| px.call(x, y) }).to eq([blue, white, green, red, green, yellow])
    end
  end

  # A `border-radius` rounds the background inside the curve of the border edge, the borders between it and the curve
  # of the padding edge — each side's colour up to the line from one corner to the other, a transparent side's part
  # left unpainted (a spinner's gap) — and what an `overflow:
  # hidden` box clips to the curve of its padding edge (CSS Backgrounds 3 §4.3, §4.4), where the hit test finds the
  # page there too.
  it 'rounds a box, its borders and what it clips to its border-radius' do
    s = page_with(
      '<div id="a"></div><div id="b"></div><div id="c"><p></p></div><div id="d"></div>',
      css: 'div{position:absolute;box-sizing:border-box;width:100px;height:60px;top:10px;border-radius:30px}' \
           '#a{left:10px;background:#0a0}' \
           '#b{left:120px;border:10px solid;border-color:#f00 #00f;background:#ff0}' \
           '#c{left:10px;top:80px;overflow:hidden}#c>p{margin:0;width:200px;height:200px;background:#0a0}' \
           '#d{left:120px;top:80px;width:60px;border:12px solid #00f;border-top-color:transparent;border-radius:50%}'
    )
    shot(s) do |_img, px, _path|
      expect(px.call(12, 12)).to eq([255, 255, 255])   # outside each rounded corner: the page
      expect(px.call(12, 82)).to eq([255, 255, 255])
      expect(px.call(122, 12)).to eq([255, 255, 255])
      expect(px.call(40, 12)).to eq([0, 170, 0])       # inside the curve: the background
      expect(px.call(170, 14)).to eq([255, 0, 0])      # the top border, and the right one
      expect(px.call(216, 40)).to eq([0, 0, 255])
      expect(px.call(136, 26)).to eq([255, 255, 0])    # inside the curve of the padding edge: the background
      expect(px.call(60, 110)).to eq([0, 170, 0])      # the child, and none of it past the corner
      expect(px.call(108, 138)).to eq([255, 255, 255])
      expect(px.call(150, 85)).to eq([255, 255, 255])  # a transparent side's part of the ring: none painted
      expect(px.call(150, 135)).to eq([0, 0, 255])
    end
    expect(s.evaluate_script('document.elementFromPoint(108, 138).tagName')).to eq('HTML')
  end

  # Reading a transform reaches `documentBoxOf`, and a style read can move the keys `ensureLayout`
  # gates on — so the paint laid the page out a second time. With the run recorder still armed that
  # pass re-offered every run and the painter drew each of them twice, compositing the text darker.
  # The ink SUM, not the darkest pixel: a run's core is already saturated at its own colour, so a
  # second pass over it changes nothing there. The doubling shows up in the antialiased edges.
  it 'paints each text run once even when the page has a transform on it' do
    css = 'div{margin:0;color:rgb(80,80,80)}' \
          '.t{position:absolute;left:250px;top:0;width:10px;height:10px;transform:scale(3)}'
    plain  = page_with('<div>Test Text</div>', css: css)
    withtf = page_with('<div>Test Text<span class="t"></span></div>', css: css)
    ink = lambda do |session|
      shot(session) do |_img, px, _path|
        (0...200).sum {|x| (0...30).sum {|y| 255 - px.call(x, y)[0] } }
      end
    end
    expect(ink.call(plain)).to be > 0
    expect(ink.call(withtf)).to eq(ink.call(plain))
  end

  # The matrix is in viewport coordinates; a full-page shot moves the whole picture by the root
  # scroll. Testing the cull in the wrong one of those two spaces is off by `(A - I)` times the
  # scroll — zero for a translate, and enough to cull a scaled box unpainted for anything else.
  it 'paints a scaled box on a full-page shot of a scrolled page' do
    s = page_with('<div class="sp"></div><div class="t"></div>',
                  css: '.sp{height:1500px}' \
                       '.t{width:50px;height:50px;background:rgb(255,0,0);transform:scale(2)}')
    s.execute_script('window.scrollTo(0, 1000)')
    shot(s, full: true) {|_img, px, _path| expect(px.call(25, 1525)).to eq([255, 0, 0]) }
  end

  # `documentElement.remove()` is legal, and a browser answers it with a blank page rather than
  # with nothing at all. The painter used to bail on a rootless document and return no image, so
  # `save_screenshot` produced no file — and a WPT reftest that removes the root took the whole
  # file down as a harness error. The one thing to pin is that a raster still comes back.
  it 'paints a blank page for a document with no root element' do
    s = page_with('<p>gone in a moment</p>')
    s.execute_script('document.documentElement.remove()')
    shot(s) do |img, px, path|
      expect(File.binread(path, 8)).to eq(PNG_MAGIC)
      expect([img.width, img.height]).to eq(viewport)
      expect(px.call(10, 10)).to eq([255, 255, 255])
      expect(px.call(160, 120)).to eq([255, 255, 255])
    end
  end

  it 'paints no transparent border and no hidden box' do
    s = page_with('<div class="t"></div><div class="h"><i>hidden</i></div>',
                  css: '.t{width:100px;height:40px;border:10px solid transparent;color:red}' \
                       '.h{width:100px;height:40px;background:red;visibility:hidden}')
    shot(s) do |_img, px, _path|
      expect(px.call(5, 5)).to eq([255, 255, 255])     # the transparent border: the page through it
      expect(px.call(50, 80)).to eq([255, 255, 255])   # the hidden box's background
    end
  end

  # …but a transparent border is still a border: a bitmap fills the content box inside it.
  it 'draws a bitmap inside a transparent border' do
    s = page_with('<canvas id=c width=20 height=20 style="border:10px solid transparent"></canvas>')
    s.execute_script("const g = c.getContext('2d'); g.fillStyle = 'rgb(0,0,0)'; g.fillRect(0, 0, 20, 20)")
    shot(s) do |_img, px, _path|
      expect(px.call(4, 4)).to eq([255, 255, 255])   # the border: the page through it
      expect(px.call(20, 20)).to eq([0, 0, 0])       # the canvas, at its content box
    end
  end

  # A screenshot of a page whose root is gone draws nothing the last one placed: a paint takes the text its own pass
  # placed, and a document with no root places none.
  it 'paints none of the text an earlier paint placed' do
    s = page_with('<p style="font-size:40px;color:red">Hello</p>')
    shot(s) {}
    s.execute_script('document.documentElement.remove()')
    expect(s.evaluate_script('RustyRacer.steps.paintRuns()')).to eq([])
  end

  # Text is drawn in the font layout measured it in, from the same computed values: a font of no size draws nothing
  # (Chrome and Firefox: `font-size: 0` hides the text).
  it 'draws nothing of a font of no size' do
    s = page_with('<p style="margin:0;font-size:0;color:red">zero size text</p><p style="margin:0;font-size:0;color:red">' + 'x' * 40 + '</p>')
    shot(s) do |img, px, _path|
      inked = (0...img.height).flat_map {|y| (0...img.width).select {|x| px.call(x, y) != [255, 255, 255] } }
      expect(inked).to eq([])
    end
  end

  # A screenshot is no page action: it paints in the faces layout measured with and asks for none, as a browser's paint
  # loads no font — what its characters use, the pass that laid them out asked for. A face scoped by `unicode-range` to a
  # character no text uses is never downloaded (CSS Fonts 4 §4.5), a screenshot of that text included.
  it 'starts no font load the page can observe' do
    ahem = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))
    html = '<!DOCTYPE html><meta charset="utf-8"><style>@font-face { font-family: Lazy; src: url(/ahem.ttf); unicode-range: U+41 }</style>' \
           '<p style="font: 20px Lazy, serif">bcd</p>'
    s = simulated_session(->(env) {
      env['PATH_INFO'] == '/ahem.ttf' ? [200, {'content-type' => 'font/ttf'}, [ahem]] : [200, {'content-type' => 'text/html'}, [html]]
    })
    s.visit '/'
    statuses = -> { s.evaluate_script('[...document.fonts].map((f) => f.status).concat(document.fonts.status)') }
    before = statuses.call
    shot(s) {}
    expect([before, statuses.call]).to eq([%w[unloaded loaded], %w[unloaded loaded]])
  end

  # CSS Color 4 §4: what a box of some `opacity` and all in it draw is faded as one picture — a stacking context's, a top layer
  # element's no part of it — an `<svg>`'s among them. The canvas takes the body's background once, over the whole of
  # it (CSS Backgrounds 3 §2.11.2), and a replaced element's content keeps to its rounded corners (§4.3). Chrome 159's and
  # Firefox 161's colours.
  it 'fades a box and what is in it as one' do
    s = page_with(<<~HTML, css: 'body{background:rgba(255,0,0,.5);height:50px}.a{position:absolute}::backdrop{background:#00f;opacity:0}')
      <div class=a style="left:10px;top:10px;width:80px;height:60px;background:#0f0;opacity:.8"><div style="margin:10px;background:#00f;height:30px;opacity:.5"></div><div class=a style="z-index:5;left:40px;top:40px;width:80px;height:20px;background:#ff0"></div></div>
      <div class=a style="z-index:-1;left:130px;top:10px;width:60px;height:60px;background:#00f;opacity:.5"></div>
      <div class=a style="left:200px;top:10px;opacity:.5;overflow:hidden;width:60px;height:60px;border-radius:30px"><div style="width:100px;height:100px;background:#00f"></div></div>
      <div class=a style="left:270px;top:10px;width:40px;height:60px;background:#00f;opacity:0"><i style="position:fixed;left:280px;top:20px;width:9px;height:9px;background:#000"></i></div>
      <div class=a style="left:10px;top:100px;opacity:.1"><dialog id=d style="margin:0;border:0;padding:0;left:10px;top:100px;width:60px;height:40px;background:#fff"></dialog></div>
      <p class=a style="left:80px;top:100px;margin:0;opacity:.5;font:200px/20px 'Liberation Sans'">|</p>
      <svg class=a style="left:140px;top:100px;opacity:.5;background:#ff0" width=60 height=60><rect width=30 height=60 fill=#00f /></svg>
      <svg class=a style="left:210px;top:100px" width=40 height=60><foreignObject width=40 height=60><div style="width:30px;height:50px;background:#00f;opacity:.5"></div></foreignObject></svg>
      <canvas id=c class=a style="left:255px;top:100px;border-radius:50%" width=60 height=60></canvas>
    HTML
    s.execute_script("d.showModal(); const g = c.getContext('2d'); g.fillStyle = '#00f'; g.fillRect(0, 0, 60, 60)")
    pink, blue = [255, 127, 127], [127, 63, 191]
    expected = {
      [15, 15]   => [50, 229, 25],
      [30, 30]   => [50, 127, 127],
      [70, 60]   => [255, 229, 25],
      [124, 60]  => [255, 229, 25],
      [160, 40]  => blue,
      [203, 13]  => pink,
      [230, 40]  => blue,
      [290, 60]  => pink,
      [284, 24]  => pink,
      [40, 120]  => [255, 255, 255],
      [106, 40]  => [127, 63, 63],
      [155, 130] => blue,
      [185, 130] => [255, 191, 63],
      [225, 125] => blue,
      [257, 102] => pink,
      [285, 130] => [0, 0, 255],
      [5, 235]   => pink
    }
    shot(s) do |_img, px, _path|
      off = expected.reject {|at, color| px.call(*at).zip(color).all? {|a, b| (a - b).abs <= 2 } }
      expect(off.to_h {|at, color| [at, {is: px.call(*at), browsers: color}] }).to eq({})
    end
  end

  # Text turned, slanted, stretched or mirrored with its box, the glyphs of a vertical line standing as UAX #50 and
  # `text-orientation` say (CSS Writing Modes 4 §5.1): an "L"'s stem and foot, and the strokes of a "日", where Chrome 159
  # and Firefox 161 both have them.
  it 'draws text under the transform and the writing mode of its box' do
    s = page_with(<<~HTML, css: 'body{font:60px/60px "Liberation Sans"}div{position:absolute;width:60px;height:60px}')
      <div style="left:10px;top:10px;transform:rotate(90deg)">L</div>
      <div style="left:80px;top:10px;transform:scaleX(-1)">L</div>
      <div style="left:160px;top:10px;transform:scaleY(-1)">L</div>
      <div style="left:230px;top:10px;transform-origin:0 0;transform:scale(1.5,1)">L</div>
      <div style="left:10px;top:100px;transform:skewX(-45deg)">L</div>
      <div style="left:80px;top:100px;writing-mode:vertical-rl;height:120px">L&#x65e5;</div>
      <div style="left:160px;top:100px;writing-mode:sideways-lr;height:120px">&#x65e5;L</div>
      <div style="left:240px;top:100px;transform:rotate(180deg);letter-spacing:10px">LL</div>
    HTML
    ink   = [[40, 17], [22, 35], [132, 40], [120, 57], [167, 40], [180, 22], [241, 40], [270, 58], [20, 128], [110, 107], [92, 125], [117, 162], [208, 140], [180, 152], [185, 190], [235, 112], [294, 130]]
    blank = [[17, 40], [97, 40], [180, 57], [117, 150], [117, 177], [245, 150]]
    shot(s) do |_img, px, _path|
      expect(ink.reject {|at| px.call(*at).max < 100 }).to eq([])
      expect(blank.reject {|at| px.call(*at) == [255, 255, 255] }).to eq([])
    end
  end

  # A mark is drawn on the letter it follows though the line is placed a character at a time — a vertical one, a spaced
  # one: "É" as "E" and U+0301, more ink over the letter than an "E" alone.
  it 'draws the marks of a line placed a character at a time' do
    ink = ->(style, text) {
      s = page_with(%(<div style="font:60px/80px 'Liberation Sans';position:absolute;left:20px;top:20px;#{style}">#{text}</div>))
      shot(s) {|img, px, _path| (0...img.height).sum {|y| (0...160).count {|x| px.call(x, y)[0] < 128 } } }
    }
    ['writing-mode:vertical-rl', 'writing-mode:sideways-lr', 'letter-spacing:5px'].each do |style|
      expect(ink.call(style, 'E&#x301;')).to be > ink.call(style, 'E') + 20
    end
  end

  # The canvas's background, the body's here, is in the root's group (Compositing 1 §8.3), what overlaps in it not showing
  # through — Chrome's colours: Firefox leaves the canvas's unfaded — as are the root's own borders.
  it 'fades the canvas with its root' do
    s = page_with('<div style="width:50px;height:50px;background:#00f"></div>', css: 'html{opacity:.5;border-left:20px solid #0f0}body{margin:0;background:#f00}')
    shot(s) do |_img, px, _path|
      expect([[10, 25], [45, 25], [150, 150]].map {|at| px.call(*at) }).to eq([[128, 255, 128], [128, 128, 255], [255, 128, 128]])
    end
  end

  # A placeholder's `opacity`, authors' way of greying one: black at .3 over white is 178 (Chrome and Firefox).
  it 'fades a placeholder' do
    s = page_with('<input placeholder="&#x2588;&#x2588;&#x2588;">', css: 'input{border:0;padding:0;margin:0;font:40px/40px "DejaVu Sans Mono"}input::placeholder{color:#000;opacity:.3}')
    shot(s) {|_img, px, _path| expect(px.call(30, 20)).to all(be_within(2).of(178)) }
  end

  # …all of it, a glyph that reaches past its advance or is larger than its input's font too: as many pixels as unfaded.
  it 'fades a placeholder whole' do
    ink = ->(opacity) {
      s = page_with('<input placeholder="&#xc5;f">', css: "input{border:0;padding:0;margin:0;width:200px;height:100px;font:10px serif}input::placeholder{color:#000;font:italic 60px/100px serif;opacity:#{opacity}}")
      shot(s) {|img, px, _path| (0...100).sum {|y| (0...img.width).count {|x| px.call(x, y)[0] < 250 } } }
    }
    expect(ink.call(0.5)).to be_within(40).of(ink.call(1))
  end

  # `unicode-bidi: plaintext` takes a paragraph's direction from its first strong character outside any isolate (UAX #9
  # P2), as CSS Writing Modes says: an RLI…PDI around Latin text, then Hebrew, is a right-to-left paragraph — the
  # isolate first from the right, its Latin drawn left to right, the Hebrew left of it right to left.
  it "takes a plaintext paragraph's direction past its isolates" do
    s = page_with('<p dir=ltr style="unicode-bidi:plaintext;width:300px">&#x2067;abc&#x2069;&#x5e9;&#x5dc;</p>')
    latin, hebrew = s.evaluate_script('RustyRacer.steps.paintRuns().filter((r) => r.width > 0)')
    expect([latin['rtl'], hebrew['rtl']]).to eq([false, true])
    expect(latin['x'] + latin['width']).to be_within(0.01).of(300)
    expect(hebrew['x'] + hebrew['width']).to be_within(0.01).of(latin['x'])
  end
end
