# An inline box holding a block-level box is BROKEN around it (CSS 2.1 §9.2.1.1, CSS Display 3 §2.5): its content up
# to the block is a piece of it on the lines before, the block a sibling of those lines' anonymous block, and the rest
# of it a piece on the lines after — its start edges on the first piece, its end edges on the last, the block moved with
# its relative offset. `<a href><div class="card">…</div></a>` is the shape every app has.
#
# Until 2026-12-21 the walk laid such an inline out as a BLOCK of its own element: its pieces never joined the lines
# around them (`aa <span>bb<div>…</div></span> ee` 80 tall where Chrome says 60), its padding and border were a block's
# around the card, its `width` and `height` sized it, and `getClientRects()` answered its one block where Chrome and
# Firefox answer its pieces — the first one empty for a link around a card, which is where a WebDriver pointer is aimed.
#
# The figures are Chrome's, measured headless on this machine in the specs' fonts (16px/20px monospace below), and
# Firefox 162 agrees with every one but three, named where they are: the rect of the RUN OF BLOCKS, where Chrome's is the
# anonymous block box around them, across the whole block, the one this driver gives, and Firefox lists the run's own
# boxes (100 wide for a 100px block) — both hit-test the broken inline there; and two where Firefox has the spec's answer
# and Chrome another, which this driver follows Firefox in (an empty last piece of a containing block, an empty first
# piece a margin collapses through).
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

RSpec.describe 'block-in-inline', engine_global: true do
  def page(body, pages = {})
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:16px/20px monospace">#{body}</body></html>)
    Rack::Builder.new {
      run ->(env) {
        [200, {'content-type' => 'text/html; charset=utf-8'}, [pages.fetch(env['PATH_INFO'], html)]]
      }
    }.to_app
  end

  def visit(body)
    session = simulated_session(page(body))
    session.visit '/'
    session.evaluate_script 'document.body.offsetHeight'
    stats = session.evaluate_script('RustyRacer.steps.nativeLayoutStats()')
    expect(stats['rustFellBack']).to eq({}), "#{body}: the Rust walk declined: #{stats['rustFellBack'].inspect}"
    session
  end

  # Each id'd element's border box and client rects, `[x, y, width, height]`.
  def boxes(session)
    session.evaluate_script(<<~JS)
      (() => {
        const r4 = (r) => [r.x, r.y, r.width, r.height];
        const out = {};
        for (const n of document.querySelectorAll('[id]')) out[n.id] = {box: r4(n.getBoundingClientRect()), rects: [...n.getClientRects()].map(r4)};
        return out;
      })()
    JS
  end

  def near?(got, want)
    got.size == want.size && got.flatten.zip(want.flatten).all? {|g, w| (g - w).abs <= 0.5 }
  end

  # A figure KNOWN to differ from Chrome for a reason of its own, which is not the break's: the driver's answer, held as
  # any other, and Chrome's beside it — which it must still differ from, or the gap closed and the figure is to move.
  gap = ->(driver, chrome) { {driver:, chrome:} }

  # body, then each id'd element's Chrome figures: `box` its border box, `rects` its client rects.
  {
    # …the pieces JOIN the lines around them: 60, where a block of its own made 80.
    'puts its pieces on the lines around the block' => [
      '<div id="p" style="width:400px">aa <span id="t">bb<div id="d">ins</div></span> ee</div>',
      {
        p: {box: [0, 0, 400, 60]},
        d: {box: [0, 20, 400, 20]},
        t: {rects: [[28.81, -1, 19.2, 22], [0, 20, 400, 20], [0, 39, 0, 22]]}
      }
    ],
    'puts the pieces of a display: block child on the lines too' => [
      '<div id="p" style="width:400px">aa <span id="s">bb<i id="i" style="display:block">cc</i>dd</span> ee</div>',
      {
        p: {box: [0, 0, 400, 60]},
        i: {box: [0, 20, 400, 20]},
        s: {rects: [[28.81, -1, 19.2, 22], [0, 20, 400, 20], [0, 39, 19.2, 22]]}
      }
    ],
    # …a link around a card: an empty piece at either end of it, of no size, and the card's run between them.
    'breaks a link around a card' => [
      '<div id="p" style="width:400px"><a id="a" href="#"><div id="d">card</div></a></div>',
      {
        p: {box: [0, 0, 400, 20]},
        a: {box: [0, 0, 400, 20], rects: [[0, 0, 0, 0], [0, 0, 400, 20], [0, 20, 0, 0]]}
      }
    ],
    # …its padding, border and margin are an inline box's, on its first and last pieces, and none of the block's: the
    # card is as wide as its block, at its left.
    'puts its edges on its first and last pieces, not around the block' => [
      '<div id="p" style="width:400px"><a id="a" href="#" style="padding:10px 6px;margin:5px 9px">t1<div id="d" style="height:20px">card</div>t2</a></div>',
      {
        d: {box: [0, 20, 400, 20]},
        p: {box: [0, 0, 400, 60]},
        a: {rects: [[9, -11, 25.2, 42], [0, 20, 400, 20], [0, 29, 25.2, 42]]}
      }
    ],
    # …and its `width` and `height` are none: they do not apply to a non-replaced inline box.
    'sizes nothing by its width and height' => [
      '<div id="p" style="width:400px"><span id="s" style="width:50px;height:80px"><div id="d">x</div></span></div>',
      {
        p: {box: [0, 0, 400, 20]},
        d: {box: [0, 0, 400, 20]},
        s: {rects: [[0, 0, 0, 0], [0, 0, 400, 20], [0, 20, 0, 0]]}
      }
    ],
    # …its relative offset moves the block with it (CSS 2.1 §9.2.1.1), and the run's rect.
    'moves the block with its relative offset' => [
      '<div id="p" style="width:400px"><a id="a" href="#" style="position:relative;left:10px;top:5px">t1<div id="d">card</div>t2</a></div>',
      {
        p: {box: [0, 0, 400, 60]},
        d: {box: [10, 25, 400, 20]},
        a: {rects: [[10, 4, 19.2, 22], [10, 25, 400, 20], [10, 44, 19.2, 22]]}
      }
    ],
    # …and each of those around it by its own: an outer box's run of blocks is not moved by an inner one's offset
    # (Firefox, listing the block's own box there as for every run of blocks, has `o`'s at 12, 27).
    'moves each run of blocks by the offsets of its own box and those around it' => [
      '<div id="p" style="width:400px"><span id="o" style="position:relative;left:5px;top:3px">o' \
      '<span id="s" style="position:relative;left:7px;top:4px">s<div id="d">x</div>t</span>u</span></div>',
      {
        d: {box: [12, 27, 400, 20]},
        o: {rects: [[5, 2, 19.22, 22], [5, 23, 400, 20], [5, 42, 19.22, 22]]},
        s: {rects: [[21.61, 6, 9.61, 22], [12, 27, 400, 20], [12, 46, 9.61, 22]]}
      }
    ],
    # …its `vertical-align` raises what is in its pieces, as an unbroken one's does.
    'raises the content of its pieces by its vertical-align' => [
      '<div id="p" style="width:400px">aa <span style="vertical-align:10px">bb<b id="b">cc</b><div>x</div></span></div>',
      {b: {box: [48.02, -1, 19.2, 22]}}
    ],
    # …every inline box around the block is broken around it, each with its own edges.
    'breaks every inline box around the block' => [
      '<div id="p" style="width:400px"><span id="o" style="padding:0 2px"><span id="s" style="padding:0 5px">x<div id="d">blk</div>y</span></span></div>',
      {
        d: {box: [0, 20, 400, 20]},
        p: {box: [0, 0, 400, 60]},
        o: {rects: [[0, -1, 16.61, 22], [0, 20, 400, 20], [0, 39, 16.61, 22]]},
        s: {rects: [[2, -1, 14.61, 22], [0, 20, 400, 20], [0, 39, 14.61, 22]]}
      }
    ],
    # …a run of blocks with only white space between them is one rect of it.
    'is one rect across a run of blocks' => [
      '<div id="p" style="width:400px"><a id="a" href="#">t1<div id="d">1</div> <div id="e" style="width:50px">2</div>t2</a></div>',
      {
        p: {box: [0, 0, 400, 80]},
        e: {box: [0, 40, 50, 20]},
        a: {rects: [[0, -1, 19.2, 22], [0, 20, 400, 40], [0, 59, 19.2, 22]]}
      }
    ],
    # …an empty piece is where the line's alignment puts a line of nothing: at its start edge, the right one in rtl.
    'puts its empty pieces where the alignment puts an empty line' => [
      '<div id="p" style="width:300px;text-align:right"><a id="a" href="#"><div style="width:100px">c</div></a></div>',
      {a: {box: [0, 0, 300, 20], rects: [[300, 0, 0, 0], [0, 0, 300, 20], [300, 20, 0, 0]]}}
    ],
    'puts its empty pieces at the start of an rtl line' => [
      '<div id="p" dir="rtl" style="width:300px"><div id="i" style="display:inline;direction:ltr"><div>blk</div></div></div>',
      {i: {box: [0, 0, 300, 20], rects: [[300, 0, 0, 0], [0, 0, 300, 20], [300, 20, 0, 0]]}}
    ],
    # …a percentage height inside it resolves against the block around it, the inline box being none.
    'leaves a percentage height to the block around it' => [
      '<div id="p" style="height:200px;width:400px"><span id="s"><div id="d" style="height:50%">pct</div></span></div>',
      {d: {box: [0, 0, 400, 100]}}
    ],
    # …and when it is positioned, its CONTAINING BLOCK for an absolute box runs from its first piece's start to its last
    # piece's end (CSS 2.1 §10.1, 4.: "the top and left content edges of the first box generated by the ancestor, and the
    # bottom and right … of the last box"), from a box inside the block it is broken around as well as one in its last
    # piece; Firefox agrees.
    'is a containing block from its first piece to its last' => [
      '<div id="p" style="width:400px"><a id="a" href="#" style="position:relative">t1<div id="d" style="height:50px">card</div>' \
      '<span id="b" style="position:absolute;top:0;right:0;bottom:0">badge</span>t2</a></div>',
      {b: {box: [-28.81, -1, 48.02, 92]}}
    ],
    'is a containing block to a box inside the block it is broken around' => [
      '<div id="p" style="width:400px"><a id="a" href="#" style="position:relative">t0<div id="d">card' \
      '<span id="x" style="position:absolute;right:0;bottom:0">BADGE</span></div>t1</a></div>',
      {x: {box: [-28.81, 41, 48.02, 20]}}
    ],
    # (…where its last piece is EMPTY — nothing in it but the absolute box — that piece is the last box all the same, as
    # Firefox has it, its right edge at 0: Chrome passes over it, to the first piece's end at 19.2)
    'is a containing block to its last piece where that piece is empty' => [
      '<div id="p" style="width:400px"><a id="a" href="#" style="position:relative">t0<div id="d">card</div>' \
      '<span id="x" style="position:absolute;right:0;top:0">BADGE</span></a></div>',
      {x: {box: gap.([-48.02, -1, 48.02, 20], [-28.81, -1, 48.02, 20])}}
    ],
    # …and the block's margins collapse with its siblings' through the empty pieces, as through any empty line.
    'collapses the margins through its empty pieces' => [
      '<div id="p" style="width:400px"><div id="x" style="margin-bottom:10px">x</div><a id="a" href="#"><div id="d" style="margin:20px 0">card</div></a><div id="y" style="margin-top:15px">y</div></div>',
      {
        p: {box: [0, 0, 400, 100]},
        d: {box: [0, 40, 400, 20]},
        y: {box: [0, 80, 400, 20]},
        # (…its first, empty piece is where a collapsed-through box's top edge goes by CSS 2.1 §8.3.1 — below the margin
        # above it, 30 — as Firefox has it, and where an unbroken empty `<span>` between the two is in Chrome too; Chrome
        # puts the broken one's at 40)
        a: {rects: gap.([[0, 30, 0, 0], [0, 40, 400, 20], [0, 80, 0, 0]], [[0, 40, 0, 0], [0, 40, 400, 20], [0, 80, 0, 0]])}
      }
    ]
  }.each do |name, (body, figures)|
    it name do
      got = boxes(visit(body))
      figures.each do |id, want|
        want.each do |kind, figure|
          answer = got[id.to_s][kind.to_s]
          expected = figure.is_a?(Hash) ? figure[:driver] : figure
          expect(near?(answer, expected)).to be(true), "#{id} #{kind}: #{answer.inspect}, expected #{expected.inspect}"
          next unless figure.is_a?(Hash)

          expect(near?(answer, figure[:chrome])).to be(false), "#{id} #{kind}: now Chrome's #{figure[:chrome].inspect} — the gap closed"
        end
      end
    end
  end

  # A hit on the run of blocks beside a narrower block lands on the broken inline, as on its pieces; on the block
  # itself, the block — it paints above the inline around it; and beside a piece, the block it is in.
  it 'is hit-tested by its pieces and by the run of blocks' do
    session = visit('<div id="p" style="width:400px">aa <span id="s">bb<div id="d" style="width:100px">ins</div></span> ee</div>')
    hits = session.evaluate_script('[[200, 30], [50, 30], [100, 10], [35, 10], [200, 50]].map(([x, y]) => document.elementFromPoint(x, y).id)')
    expect(hits).to eq(%w[s d p s p])
  end

  # Capybara clicks a link around a card on the card: its first client rect is an empty piece, and the pointer is aimed
  # at the first one with an area, as ChromeDriver aims it (`getFirstNonZeroWidthHeightRect`).
  it 'clicks a link around a card' do
    session = simulated_session(page(
      '<div style="width:400px"><a id="a" href="/next"><div style="margin:10px 0;padding:8px">card body</div></a></div>',
      '/next' => '<!doctype html><meta charset="utf-8"><p>next</p>'
    ))
    session.visit '/'
    session.find('#a').click
    expect(session).to have_current_path('/next')
  end

  # The run's rect goes across the block whichever way its lines run (Chrome; Firefox has the run's own boxes, as above).
  {
    'vertical-rl' => [[272, 0, 27, 24], [230, 0, 40, 200], [202, 0, 27, 24], [202, 0, 97, 200]],
    'vertical-lr' => [[2, 0, 27, 24], [30, 0, 40, 200], [72, 0, 27, 24], [2, 0, 97, 200]],
    'sideways-lr' => [[1, 176, 27, 24], [30, 0, 40, 200], [71, 176, 27, 24], [1, 0, 97, 200]]
  }.each do |mode, rects|
    it "has the run of blocks across its block in #{mode}" do
      session = visit(<<~HTML)
        <div style="font: 20px/30px monospace; writing-mode: #{mode}; width: 300px; height: 200px"><span id="s">aa<p style="margin: 0; width: 40px; height: 50px">bb</p>cc</span></div>
      HTML
      got = session.evaluate_script('[...s.getClientRects(), s.getBoundingClientRect()].map((r) => [r.x, r.y, r.width, r.height].map(Math.round))')
      expect(got).to eq(rects)
    end
  end
end
