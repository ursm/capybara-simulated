# Vertical writing modes (CSS Writing Modes 4): a box of `writing-mode: vertical-rl / vertical-lr / sideways-*` lays its
# content out in its own frame — its inline axis down the page, its lines stacking right to left or left to right — and a
# box whose writing mode is perpendicular to its parent's is an ORTHOGONAL FLOW ROOT (§7.3), sized along its inline axis
# from the room §7.3.1 makes available and handed to its parent the other way round (`writing_modes.rs`).
#
# The figures are Chrome's and Firefox's, measured headless on this machine with the vendored fonts
# (`FONTCONFIG_FILE=spec/fonts/fonts.conf`), and they are in the file because a measurement nothing re-runs is only the
# memory of one. Where the two engines differ it is a TEXT width — Firefox draws `aa bb` 41.8 long where Chrome and this
# driver draw it 40.05 — never a box rule, and the expectation is Chrome's, Firefox's beside it.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/engine_global'

RSpec.describe 'vertical writing modes', engine_global: true do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:16px/1 sans-serif">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  # The `[x, y, width, height]` of each id, rounded to the hundredth, from a page the Rust walk laid out without declining.
  def rects(body, ids)
    session = simulated_session(page(body))
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      #{ids.to_json}.map(id => {
        const r = document.getElementById(id).getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map(v => Math.round(v * 100) / 100);
      })
    JS
    stats = session.evaluate_script('RustyRacer.steps.nativeLayoutStats()')
    expect(stats['rustFellBack']).to eq({}), "#{body}: the Rust walk declined: #{stats['rustFellBack'].inspect}"
    [ids.zip(got).to_h, session]
  end

  def expect_rects(body, want)
    got, = rects(body, want.keys)
    want.each do |id, rect|
      rect.zip(got[id]).each do |w, g|
        expect(g).to be_within(0.05).of(w), "#{body}: ##{id} #{got[id]}, Chrome #{rect}"
      end
    end
  end

  # Block flow down a vertical inline axis: the children stack from the block-start edge — the RIGHT in `vertical-rl`, the
  # LEFT in `vertical-lr` — each as long as the inline size where it declares no height, and a margin on each of its four
  # physical sides where its writing mode puts it. Chrome and Firefox alike.
  it 'stacks block children along the block axis of a vertical writing mode' do
    expect_rects(
      '<div style="writing-mode:vertical-rl;width:200px;height:100px"><div id="b1" style="width:30px;height:50px"></div>' \
      '<div id="b2" style="width:40px;height:80px"></div><div id="b3" style="width:20px;height:60px;margin:10px"></div></div>',
      'b1' => [170, 0, 30, 50],
      'b2' => [130, 0, 40, 80],
      'b3' => [100, 10, 20, 60]
    )
    expect_rects(
      '<div style="writing-mode:vertical-lr;width:200px;height:100px"><div id="c1" style="width:30px;height:50px"></div>' \
      '<div id="c2" style="width:40px"></div><div id="c3" style="width:20px;height:60px;margin:10px"></div></div>',
      'c1' => [0, 0, 30, 50],
      'c2' => [30, 0, 40, 100],
      'c3' => [80, 10, 20, 60]
    )
  end

  # …its padding and border turned with it: `padding: 5px 10px 15px 20px` stays on the physical sides it names, and a
  # child's margins with it (Chrome and Firefox: 33 from the left, 10 down, 66 of the 78 the content box has).
  it 'keeps padding, borders and margins on their physical sides' do
    expect_rects(
      '<div id="g" style="box-sizing:border-box;writing-mode:vertical-rl;height:100px;padding:5px 10px 15px 20px;border:1px solid">' \
      '<div id="g1" style="width:30px;margin:4px 6px 8px 12px">x</div></div>',
      'g'  => [0, 0, 80, 100],
      'g1' => [33, 10, 30, 66]
    )
  end

  # Lines stack along the block axis: `aa bb cc dd ee ff` in a 50px-long `vertical-rl` box breaks into three columns of a
  # 16px line each (Chrome and Firefox: 48 wide). A `height: 50%` of an auto-height containing block is of the initial
  # containing block's (§7.3.1's fallback; Chrome 312.5 of its 625, Firefox 384 of its 768 — half the viewport both).
  it 'stacks lines along the block axis, and resolves an inline percentage against the viewport where nothing else is definite' do
    got, session = rects(
      '<div style="width:300px"><div id="h1" style="writing-mode:vertical-rl;max-height:50px">aa bb cc dd ee ff</div>' \
      '<div id="h2" style="writing-mode:vertical-rl;height:50%">aa bb</div></div>',
      %w[h1 h2]
    )
    expect(got['h1']).to eq([0, 0, 48, 50])
    expect(got['h2'][3]).to eq(session.evaluate_script('innerHeight') / 2.0)
  end

  # An ORTHOGONAL FLOW ROOT shrinks to fit along its inline axis: a horizontal box in a vertical-rl one is as wide as its
  # text, its lines as many as the width it declares makes, and it stacks from the right like any block (Chrome: 60.48 and
  # 150 wide side by side in 210.48, the second two lines tall; Firefox 61.33 of 211.33 — its `aa bb cc` is longer).
  it 'shrinks an orthogonal flow root to fit along its inline axis' do
    expect_rects(
      '<div id="i" style="writing-mode:vertical-rl;height:200px"><div id="i1" style="writing-mode:horizontal-tb">aa bb cc</div>' \
      '<div id="i2" style="writing-mode:horizontal-tb;width:150px">aa bb cc dd ee ff gg hh ii jj</div></div>',
      'i'  => [0, 0, 210.48, 200],
      'i1' => [150, 0, 60.48, 16],
      'i2' => [0, 0, 150, 32]
    )
    # …and a vertical one in a horizontal flow, its height its text's (Chrome 40.05, Firefox 41.8), out of flow too.
    expect_rects(
      '<div style="height:300px"><div id="f1" style="writing-mode:vertical-rl;margin-top:10px">aa bb</div></div>' \
      '<div style="position:relative;height:300px;width:400px"><div id="j1" style="position:absolute;writing-mode:vertical-lr;left:10px;top:20px">aa bb cc</div></div>',
      'f1' => [0, 10, 16, 40.05],
      'j1' => [10, 330, 16, 60.48]
    )
  end

  # …and one of a declared HEIGHT, its inline size, still shrinks to fit across — as a float, an inline-block and an
  # out-of-flow box, whose block insets stretch its inline size (Chrome and Firefox: each 16 wide; the stretched one 300
  # tall).
  it 'sizes an orthogonal float, inline-block and out-of-flow box of a declared inline size' do
    expect_rects(
      '<div style="width:500px;height:120px"><div id="fl" style="float:left;writing-mode:vertical-rl;height:100px">aa bb</div></div>' \
      '<div style="height:120px"><span id="ib" style="display:inline-block;writing-mode:vertical-rl;height:100px">aa bb</span></div>' \
      '<div style="position:relative;width:500px;height:300px"><div id="ab" style="position:absolute;top:0;bottom:0;writing-mode:vertical-rl">a</div>' \
      '<div id="ad" style="position:absolute;left:100px;top:0;writing-mode:vertical-rl;height:100px;width:40px">a</div></div>',
      'fl' => [0, 0, 16, 100],
      'ib' => [0, 120, 16, 100],
      'ab' => [0, 240, 16, 300],
      'ad' => [100, 240, 40, 100]
    )
  end

  # The padding box an out-of-flow box is positioned in is its containing block's, whose borders stay on the physical sides
  # they name: a `vertical-rl` block's 20px `border-top` puts a `top: 0; left: 0` child 20 down (Chrome and Firefox).
  it 'positions an out-of-flow box in the padding box of a vertical containing block' do
    expect_rects(
      '<div style="position:relative;writing-mode:vertical-rl;border-top:20px solid;width:200px;height:200px">' \
      '<div id="cb" style="position:absolute;top:0;left:0;width:10px;height:10px"></div></div>',
      'cb' => [0, 20, 10, 10]
    )
  end

  # A vertical item of a horizontal flex row is stretched across the row like any (Chrome and Firefox: 16 by 300) — and a
  # horizontal one of a column is flexed along ITS inline axis, which the column runs down: `height: 100%` of 300 shrinks to
  # the 100 its sibling leaves, its content's least inline size being a letter's (Chrome and Firefox).
  it 'flexes an orthogonal item along its own axes' do
    expect_rects(
      '<div style="height:300px;display:flex"><div id="g1" style="writing-mode:vertical-rl">aa bb</div></div>' \
      '<div style="display:flex;flex-direction:column;width:40px;height:300px"><div style="flex:0 0 200px"></div><div id="b" style="writing-mode:vertical-lr;height:100%">x</div></div>',
      'g1' => [0, 0, 16, 300],
      'b'  => [0, 500, 40, 100]
    )
  end

  # …and a vertical picture of a row read through its ratio the row's way round: a `flex: 0 0 30px` 16x16 canvas is 30x30,
  # its main size its block size and its inline size what the ratio makes of that, and one stretched across a 40px row
  # within its `max-height: 10px` is 10x10, its width the ratio's of the 10 (Chrome and Firefox alike).
  it 'sizes an orthogonal picture of a flex row through its ratio' do
    expect_rects(
      '<div style="display:flex;width:40px;height:40px;align-items:flex-start"><canvas id="p1" width="16" height="16" ' \
      'style="writing-mode:vertical-lr;flex:0 0 30px;min-width:0;min-height:0"></canvas></div>' \
      '<div style="display:flex;width:40px;height:40px"><canvas id="p2" width="16" height="16" ' \
      'style="writing-mode:vertical-rl;max-height:10px;min-width:0;min-height:0"></canvas></div>',
      'p1' => [0, 0, 30, 30],
      'p2' => [0, 40, 10, 10]
    )
  end

  # A grid sizes its tracks round an orthogonal item the grid's way round (CSS Grid 2 §12): its declared `width: 60px` — its
  # block size — and its margin are its column's minimum contribution, a `minmax(auto, 0px)` column 65 wide (a sibling
  # stretched across it); its `height: 10px`, its inline size, its row's, 10 tall. It is aligned by its OWN start side for
  # `self-start` / `self-end`, its block-start across a horizontal grid — the left of a `vertical-lr` one, `self-end` its
  # right — and its inline-start down it, the bottom of an rtl one. And its `height: 100%` of an area of an `auto` row is
  # `auto` while the row is sized — the 32px grid's row stays 32 — and then of that 32, its ratio of 1/2 making it 16 wide.
  # Chrome and Firefox alike.
  it 'sizes and aligns the tracks of a grid round an orthogonal item' do
    expect_rects(
      '<div style="display:grid;width:100px;grid:10px 10px / minmax(auto,0px)">' \
      '<div id="a1" style="writing-mode:vertical-lr;width:60px;margin-left:5px"></div><div id="a2"></div></div>' \
      '<div style="display:grid;width:100px;grid-template-rows:minmax(auto,0px)">' \
      '<div id="b1" style="writing-mode:vertical-lr;height:10px">XXXXXXXXXX</div><div></div></div>' \
      '<div style="display:grid;grid:20px / 20px;width:20px"><div id="c1" ' \
      'style="writing-mode:vertical-lr;width:10px;height:10px;justify-self:self-end;align-self:self-end"></div></div>' \
      '<div style="display:grid;grid:20px / 20px;width:20px"><div id="c2" ' \
      'style="writing-mode:vertical-lr;direction:rtl;width:10px;height:10px;justify-self:self-start;align-self:self-start"></div></div>' \
      '<div style="display:grid;height:32px;width:24px"><div id="d1" ' \
      'style="writing-mode:vertical-rl;height:100%;aspect-ratio:1/2;justify-self:start"></div></div>',
      'a1' => [5, 0, 60, 10],
      'a2' => [0, 10, 65, 10],
      'b1' => [0, 20, 100, 10],
      'c1' => [10, 40, 10, 10],
      'c2' => [0, 60, 10, 10],
      'd1' => [0, 70, 16, 32]
    )
  end

  # An orthogonal item's contribution to an `auto` column is its block size with a percentage of its edges of nothing, as
  # anyone's is (CSS Sizing 3 §5.2.1): `padding-left: 10%` is 16 of column, its text's, and the item 17.6 wide in it, the
  # padding a tenth of the 16 then; a float's shrink-to-fit block size puts the padding back, a tenth of its 200px
  # container (36). Before the rows are sized the inline space it has is its area's height as far as that is known — the
  # one `auto` row of a 60px-tall grid stretched to it (CSS Grid 2 §12.1) — so `aa bb cc dd` breaks into two lines of 60,
  # 32 wide, where the initial containing block's 768 would leave it one line. Chrome and Firefox alike.
  it 'sizes an orthogonal item from its percentage edges and the room its area is known to give it' do
    expect_rects(
      '<div style="display:grid;width:200px;grid-template-columns:auto 1fr">' \
      '<div id="a" style="writing-mode:vertical-rl;padding-left:10%;justify-self:start">aa bb</div><div id="b"></div></div>' \
      '<div style="display:grid;width:200px;grid-template-columns:auto 1fr;height:60px">' \
      '<div id="c" style="writing-mode:vertical-rl;padding-top:10%">aa bb cc dd</div><div id="d"></div></div>' \
      '<div style="width:200px"><div id="e" style="writing-mode:vertical-rl;padding-left:10%;float:left">aa bb</div></div>',
      'a' => [0, 0, 17.6, 40.05],
      'b' => [16, 0, 184, 40.05],
      'c' => [0, 40.05, 32, 60],
      'd' => [32, 40.05, 168, 60],
      'e' => [0, 100.05, 36, 40.05]
    )
  end

  # A vertical typographic mode's lines align on the CENTRAL baseline (CSS Inline 3 §4.1: `dominant-baseline: auto` is
  # `central` in `vertical-rl` / `vertical-lr` under `text-orientation: mixed` or `upright`), the middle of each box's
  # content box: a 16px and a 32px run's middles meet (`s`, 17 wide at 76, beside `g`, 36 wide at 66, the odd pixel of the
  # 17 over the middle as Blink's font metrics split it), and an atomic with no baseline of its own is centred between its
  # MARGIN edges (§A.3) — `a`, `p`, `i`, and `c`, whose 6px left margin moves it 3 right of `p`. `sideways` keeps the
  # alphabetic baseline (`w`, hung from its bottom). `text-top` hangs a box from the over side of the parent's text (`t`),
  # and a shift moves it off the central baseline (`h`). Chrome's figures; Firefox sets this text in another face, a 16px
  # run 22 wide, and lines up the same middles — but for `c`, which it puts at 76, centred on neither edge (§A.3 says the
  # margin box's middle, and Chrome agrees).
  #
  # `vertical-align: middle` puts the box's middle on the parent's x-middle baseline, half its x-height over the
  # ALPHABETIC baseline (§4.1 "Use the x-middle baselines"; the central one only under `upright`): `m` at 85.23. The
  # engines disagree with each other, so it is the spec's figure: Chrome puts it half the x-height over the CENTRAL
  # baseline (90.23), Firefox about on the central baseline (84.5, in its face). Likewise `text-bottom` (`b`): the parent's
  # text-under edge, 8 under the central baseline of its 17px box, at 82.5, where Chrome measures 8.5 (82) and Firefox
  # sets it at 78 (in its face).
  it 'aligns the lines of a vertical typographic mode on the central baseline' do
    expect_rects(
      '<div style="writing-mode:vertical-rl;height:300px;width:100px;font:16px monospace">aa ' \
      '<span id="a" style="display:inline-block;width:9px;height:4px"></span></div>' \
      '<div style="writing-mode:vertical-rl;height:300px;width:100px">aa <span id="g" style="font-size:32px">BB</span> ' \
      '<span id="s">cc</span> <canvas id="p" width="10" height="10"></canvas> ' \
      '<span id="c" style="display:inline-block;width:10px;height:10px;margin-left:6px"></span></div>' \
      '<div style="writing-mode:vertical-lr;height:300px;width:100px">aa <span id="i" style="display:inline-block;width:9px;height:4px"></span></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:sideways;height:300px;width:100px">aa ' \
      '<span id="w" style="display:inline-block;width:9px;height:4px"></span></div>' \
      '<div style="writing-mode:vertical-rl;height:300px;width:100px">aa ' \
      '<span id="m" style="vertical-align:middle;display:inline-block;width:9px;height:4px"></span> ' \
      '<span id="t" style="vertical-align:text-top;display:inline-block;width:9px;height:4px"></span> ' \
      '<span id="b" style="vertical-align:text-bottom;display:inline-block;width:9px;height:4px"></span> ' \
      '<span id="h" style="vertical-align:5px;display:inline-block;width:9px;height:4px"></span></div>',
      'a' => [84.5, 28.81, 9, 4],
      'g' => [66, 322.25, 36, 42.69],
      's' => [76, 369.39, 17, 16],
      'p' => [79, 389.84, 10, 10],
      'c' => [82, 404.3, 10, 10],
      'i' => [3.5, 622.25, 9, 4],
      'w' => [87, 922.25, 9, 4],
      'm' => [85.23, 1222.25, 9, 4],
      't' => [90.5, 1230.7, 9, 4],
      'b' => [82.5, 1239.16, 9, 4],
      'h' => [91, 1247.61, 9, 4]
    )
  end

  # …a control on such a line likewise: a text field's and a drop-down's baseline is the middle of the content box of the
  # text they draw (`t`, `l`, beside `s`), and one that draws no text has no baseline of its own, so it is centred between
  # its margin edges as any such box is (`r`, `k`, a radio and a checkbox on a 60px line) — under `sideways` hung from its
  # bottom (`w`). And under `text-orientation: upright` a `middle` box is centred on the central baseline itself, where
  # "the alphabetic and x-height baselines are essentially meaningless" (§4.1): `u`. Chrome's figures; Firefox's are the
  # same but for its face (its 16px run 22 wide) and its radio (14 square), and it puts `u` at 75.5 too, where Chrome
  # puts it half an x-height off (86.06).
  it 'aligns a control on the central baseline of a vertical line' do
    expect_rects(
      '<div style="writing-mode:vertical-rl;height:300px;width:100px">aa <input id="t" value="xy"></div>' \
      '<div style="writing-mode:vertical-rl;height:300px;width:100px">aa <span id="s">bb</span> <select id="l"><option>x</option></select></div>' \
      '<div style="writing-mode:vertical-rl;height:300px;width:100px;line-height:60px">aa <input type="radio" id="r" style="margin:0"> ' \
      '<input type="checkbox" id="k" style="margin:0;width:30px;height:30px"></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:sideways;height:300px;width:100px;line-height:60px">aa ' \
      '<input type="checkbox" id="w" style="margin:0;width:30px;height:30px"></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:upright;height:300px;width:100px;font-size:40px">' \
      '<span id="u" style="vertical-align:middle;display:inline-block;width:9px;height:4px"></span></div>',
      't' => [79, 22.25, 21, 185],
      's' => [82, 322.25, 17, 17.8],
      'l' => [81, 344.5, 19, 29],
      'r' => [63.5, 622.25, 13, 13],
      'k' => [55, 639.7, 30, 30],
      'w' => [65, 922.25, 30, 30],
      'u' => [75.5, 1200, 9, 4]
    )
  end

  # An upright character goes down by the font's vertical advance, and by its ascent and descent where the font has none (CSS
  # Writing Modes 4 §5.1): 44.69 in Arial at 40px, 40 in a CJK face, a space too. Firefox's figures,
  # which are 134 and 80; Chrome rounds an Arial one to 44. A small capital goes down by its own size, 0.7 of the font's: Chrome's
  # 79 and 69, rounded likewise, Firefox having it 0.8.
  it 'advances an upright character by how high it is' do
    expect_rects(
      '<div style="writing-mode:vertical-rl;text-orientation:upright;font:40px/60px Arial;height:400px"><span id="a">iWm</span></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:upright;font:40px/60px Arial;height:400px"><span id="s">i i</span></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:upright;font:40px/60px Noto Sans CJK JP;height:400px"><span id="c">iW</span></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:upright;font:30px/60px Arial;height:400px"><span id="d" style="font-variant:small-caps">Abc</span></div>' \
      '<div style="writing-mode:vertical-rl;text-orientation:upright;font:30px/60px Arial;height:400px"><span id="e" style="font-variant:all-small-caps">ABc</span></div>',
      'a' => [8, 0, 44, 134.06],
      's' => [8, 400, 44, 134.06],
      'c' => [1, 800, 58, 80],
      'd' => [14, 1200, 33, 80.44],
      'e' => [14, 1600, 33, 70.38]
    )
  end

  # …and its line runs from the top down whatever its characters or its `direction`: `upright` "causes the used value of direction
  # to be ltr, and for the purposes of bidi reordering, causes all characters to be treated as strong LTR" (§5.1). Firefox's
  # figures; Chrome has the letters of the Hebrew from the bottom up (66, 44, 22 and 0), and the block of the last at 70.
  it 'lays an upright line out from the top, whatever its direction' do
    upright = 'writing-mode:vertical-rl;text-orientation:upright;width:60px;height:120px;font:20px/60px Noto Sans CJK JP'
    _, session = rects(
      %(<div id="a" style="#{upright}">שלום</div><div id="b" dir="rtl" style="#{upright}">ab</div><div id="c" dir="rtl" style="#{upright};text-align:end">ab</div>) +
      %(<div dir="rtl" style="#{upright}"><p id="d" style="height:40px;margin:0;margin-inline-start:10px">x</p></div>),
      []
    )
    tops = session.evaluate_script(<<~JS)
      ['a', 'b', 'c', 'd'].map(id => {
        const text = document.getElementById(id).firstChild, top = text.parentNode.closest('div').getBoundingClientRect().top;
        return [...text.data].map((_, i) => {
          const range = document.createRange();
          range.setStart(text, i);
          range.setEnd(text, i + 1);
          return Math.round(range.getBoundingClientRect().top - top);
        });
      })
    JS

    expect(tops).to eq([[0, 22, 44, 66], [0, 20], [80, 100], [10]])
  end

  # An orthogonal item's percentage height and keyword bounds are of the inline space it has, its area's height (CSS
  # Writing Modes 4 §7.3.1): in the one `auto` row of a 200px-tall grid, `height: 50%` is 100 — laid out again at that
  # once the row is sized, not left as the `auto` it was while it was — and `max-height: 30%` 60; `min-height: stretch`
  # fills its 100px row, and `max-height: fit-content` is of the 100px grid's row, not of the grid's width. Chrome's
  # figures; Firefox's too, but for `c`, whose `stretch` it leaves 10 tall.
  it 'resolves an orthogonal grid item\'s inline sizes against its area\'s height' do
    expect_rects(
      '<div style="display:grid;height:200px;width:300px;grid-template-columns:auto 1fr">' \
      '<div id="a" style="writing-mode:vertical-rl;height:50%;align-self:start">aa bb cc dd ee ff gg hh</div><div>x</div></div>' \
      '<div style="display:grid;height:200px;width:300px;grid-template-columns:auto 1fr">' \
      '<div id="b" style="writing-mode:vertical-rl;max-height:30%;align-self:start">aa bb cc dd ee ff gg hh</div><div>x</div></div>' \
      '<div style="display:grid;width:50px;height:200px;grid-template-columns:auto 1fr;grid-template-rows:100px">' \
      '<div id="c" style="writing-mode:vertical-rl;min-height:stretch;align-self:start;height:10px">aa</div><div>x</div></div>' \
      '<div style="display:grid;width:300px;height:100px;grid-template-columns:auto 1fr">' \
      '<div id="d" style="writing-mode:vertical-rl;max-height:fit-content;align-self:start">aaaa bb cc dd ee ff gg hh ii jj kk</div><div>x</div></div>',
      'a' => [0, 0, 32, 100],
      'b' => [0, 200, 64, 60],
      'c' => [0, 400, 16, 100],
      'd' => [0, 600, 48, 100]
    )
  end

  # A scroller of `vertical-rl` scrolls from the RIGHT: its content overflows to the left, `scrollLeft` is 0 at rest and
  # negative into the overflow (CSSOM View §4's scrolling area origin), and the child moves with it (Chrome and Firefox:
  # 306 wide, the child at -196 and then -146).
  it 'scrolls a vertical-rl box from its right edge' do
    body = '<div id="e" style="writing-mode:vertical-rl;padding:1px 2px 3px 4px;width:100px;height:100px;overflow:auto">' \
           '<div id="e1" style="width:300px;height:50px"></div></div>'
    got, session = rects(body, %w[e e1])
    expect(got['e1'][0]).to eq(-196)
    expect(session.evaluate_script("[document.getElementById('e').scrollWidth, document.getElementById('e').scrollLeft]")).to eq([306, 0])
    session.execute_script "document.getElementById('e').scrollLeft = -50"
    expect(session.evaluate_script("[document.getElementById('e').scrollLeft, document.getElementById('e1').getBoundingClientRect().x]")).to eq([-50, -146])
  end

  # A box of a writing mode other than its parent's establishes an independent formatting context (§3.1), which no float
  # reaches into: Chrome sets the `vertical-lr` block beside the float, at 16, Firefox below it, at 41.8 down — CSS 2.1
  # §9.5 allows either ("may place it adjacent to such floats if there is sufficient space"), and this layout takes
  # Chrome's. A vertical float shrinks to fit along its own inline axis (both: 16 wide).
  it 'gives a box of another writing mode a formatting context of its own' do
    expect_rects(
      '<div id="c" style="writing-mode:vertical-rl;float:left">aa bb</div><div id="t" style="writing-mode:vertical-lr">x</div>',
      'c' => [0, 0, 16, 40.05],
      't' => [16, 0, 16, 8]
    )
  end

  # The line-over side of a `vertical-lr` line is its block END (§6.4), so an atomic box stands on the baseline by its line-under
  # edge, its left one.
  it 'stands the atomic boxes of a vertical-lr line on its baseline' do
    expect_boxes(
      '<div class="m" style="writing-mode:vertical-lr;line-height:40px"><canvas class="m" width=50 height=20></canvas><canvas class="m" width=70 height=20 style="vertical-align:top"></canvas><canvas class="m" width=60 height=20 style="vertical-align:bottom"></canvas></div>' =>
        [[0, 0, 70, 60], [20, 0, 50, 20], [0, 20, 70, 20], [0, 40, 60, 20]]
    )
  end

  # Boxes share an alignment context's baseline only of "the same block flow direction and same baseline alignment
  # preference", or both of them opposite (CSS Box Alignment 3 §9.2): the item of the other direction is aligned alone.
  it 'aligns the flex items of opposed block flow directions in groups of their own' do
    expect_boxes(
      '<div class="m" style="display:flex;align-items:baseline;writing-mode:vertical-rl;text-orientation:sideways;height:90px;width:80px"><div class="m" style="padding-right:15px;height:20px">a</div><div class="m" style="height:20px">a</div><div class="m" style="height:20px;writing-mode:vertical-lr;padding-left:7px">a</div></div>' =>
        [[0, 0, 80, 90], [43, 0, 37, 20], [43, 20, 22, 20], [0, 40, 29, 20]],
      '<div class="m" style="display:flex;align-items:baseline;writing-mode:vertical-lr;height:90px;width:80px"><canvas class="m" width=20 height=20 style="margin-left:9px"></canvas><canvas class="m" width=30 height=20></canvas><div class="m" style="height:20px;writing-mode:vertical-rl;padding-right:7px">a</div></div>' =>
        [[0, 0, 80, 90], [9, 0, 20, 20], [4, 20, 30, 20], [51, 40, 29, 20]],
      '<div class="m" style="display:flex;align-items:last baseline;writing-mode:vertical-lr;text-orientation:sideways;height:90px;width:80px"><div class="m" style="padding-left:15px;height:20px">a</div><div class="m" style="height:20px;writing-mode:vertical-rl;padding-right:7px">a</div></div>' =>
        [[0, 0, 80, 90], [43, 0, 37, 20], [0, 20, 29, 20]]
    )
  end

  # An orthogonal item's contributions to a row are its min-content and max-content inline sizes (CSS Grid 2 §11.5).
  it 'sizes the row of a grid by an orthogonal item, whose inline size it is' do
    expect_boxes(
      '<div class="m" style="display:inline-grid;grid-template-rows:min-content"><div class="m" style="writing-mode:vertical-lr;line-height:20px"><canvas width=5 height=60></canvas> <canvas width=5 height=60></canvas></div></div>' =>
        [[0, 0, 40, 60], [0, 0, 40, 60]],
      '<div class="m" style="display:inline-grid;grid-template-rows:auto"><div class="m" style="writing-mode:vertical-lr;line-height:20px"><canvas width=5 height=60></canvas><wbr><canvas width=5 height=60></canvas></div></div>' =>
        [[0, 0, 20, 120], [0, 0, 20, 120]],
      '<div class="m" style="display:grid;height:70px;grid-template-rows:1fr auto"><div class="m" style="writing-mode:vertical-lr;line-height:20px"><canvas width=5 height=60></canvas><wbr><canvas width=5 height=60></canvas></div><div class="m" style="height:10px"></div></div>' =>
        [[0, 0, 300, 70], [0, 0, 300, 60], [0, 60, 300, 10]]
    )
  end

  # A percentage of a size not known yet is `auto` in what a box contributes to its parent's intrinsic widths, and resolves
  # once that size is known (CSS Sizing 3 §5.2.1) — the block size of an orthogonal box as the width of any other.
  it 'takes a percentage of an orthogonal box\'s block size for auto in its contribution' do
    expect_boxes(
      '<div class="m" style="display:grid;grid-template-columns:auto;justify-content:start"><div class="m" style="writing-mode:vertical-lr;width:50%"><canvas width=100 height=10></canvas></div></div>' =>
        [[0, 0, 300, 10], [0, 0, 50, 10]],
      '<div class="m" style="display:grid;grid-template-columns:auto;justify-content:start"><div class="m" style="writing-mode:vertical-lr;width:50%"><div style="width:100px;height:10px"></div></div></div>' =>
        [[0, 0, 300, 10], [0, 0, 50, 10]],
      '<div class="m" style="display:grid;grid-template-columns:auto;justify-content:start"><div class="m" style="writing-mode:vertical-lr;max-width:50%"><div style="width:100px;height:10px"></div></div></div>' =>
        [[0, 0, 300, 10], [0, 0, 50, 10]],
      '<div class="m" style="float:left;writing-mode:horizontal-tb"><div class="m" style="writing-mode:vertical-lr;width:50%"><div style="width:100px;height:10px"></div></div></div>' =>
        [[0, 0, 100, 10], [0, 0, 50, 10]],
      '<div class="m" style="display:inline-flex"><div class="m" style="writing-mode:vertical-lr;width:50%"><div style="width:100px;height:10px"></div></div></div>' =>
        [[0, 7, 100, 10], [0, 7, 50, 10]]
    )
  end

  # The row of a vertical item is as tall as the item where its content is not what says so: its ratio, the percentages of
  # its edges, and a table too short for its cells. Chrome's and Firefox's figures.
  it 'sizes the row of a vertical item by its ratio, its edges and its table' do
    expect_boxes(
      '<div class="m" style="display:grid;grid-template-columns:60px"><div class="m" style="writing-mode:vertical-rl;aspect-ratio:1"></div><div class="m">next</div></div>' =>
        [[0, 0, 300, 82], [0, 0, 60, 60], [0, 60, 60, 22]],
      '<div class="m" style="display:grid;grid-template-rows:min-content"><div class="m" style="writing-mode:vertical-rl;aspect-ratio:1/2;min-width:40px">aa bb</div></div>' =>
        [[0, 0, 300, 600], [0, 0, 300, 600]],
      '<div class="m" style="display:grid"><div class="m" style="writing-mode:vertical-lr;padding:10%">aa</div></div>' =>
        [[0, 0, 300, 79], [0, 0, 300, 79]],
      '<div class="m" style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="writing-mode:vertical-lr;padding:calc(5px + 5%)">aa bb</div><p class="m">x</p></div>' =>
        [[0, 0, 300, 61], [0, 0, 32, 61], [32, 16, 268, 29]],
      '<div class="m" style="display:grid"><table class="m" style="height:19px;writing-mode:vertical-lr"><tr><td>bb<td>a</table></div>' =>
        [[0, 0, 300, 39], [0, 0, 300, 39]],
      '<div class="m" style="display:grid;writing-mode:vertical-rl;float:left"><table class="m" style="writing-mode:horizontal-tb;width:10px"><tr><td>bb<td>a</table></div>' =>
        [[0, 0, 39, 28], [0, 0, 39, 28]]
    )
  end

  # A shrink-to-fit box is as wide as its vertical content is in the room it lays it out in: its own height, the most it
  # may be tall where that is `auto` (CSS Writing Modes 4 §7.3.1: "the containing block's inner max size (if that is
  # fixed) floored by its inner min size (if that is fixed)", which a percentage is not), a percentage of either. Chrome's
  # and Firefox's figures.
  it 'shrinks a box to its vertical content as its height breaks that' do
    text = 'a b c d e f g h i j k l m'
    expect_boxes(
      %(<div class="m" style="float:left;height:44px"><div class="m" style="writing-mode:vertical-lr">#{text}</div></div>) =>
        [[0, 0, 154, 44], [0, 0, 154, 44]],
      %(<div class="m" style="display:flex"><div class="m" style="height:44px"><div class="m" style="writing-mode:vertical-lr">#{text}</div></div></div>) =>
        [[0, 0, 300, 44], [0, 0, 154, 44], [0, 0, 154, 44]],
      %(<div class="m" style="float:left;height:44px"><div class="m" style="writing-mode:vertical-lr;height:50%">#{text}</div></div>) =>
        [[0, 0, 286, 44], [0, 0, 286, 22]],
      %(<div class="m" style="float:left;max-height:44px"><div class="m" style="writing-mode:vertical-lr">#{text}</div></div>) =>
        [[0, 0, 154, 44], [0, 0, 154, 44]],
      %(<div class="m" style="float:left;max-height:22px;min-height:44px"><div class="m" style="writing-mode:vertical-lr">#{text}</div></div>) =>
        [[0, 0, 154, 44], [0, 0, 154, 44]],
      %(<div class="m" style="float:left;max-height:44px"><div class="m" style="writing-mode:vertical-lr;height:50%">#{text}</div></div>) =>
        [[0, 0, 286, 22], [0, 0, 286, 22]],
      '<div class="m" style="height:100px;width:200px"><div class="m" style="float:left;max-height:50%"><div class="m" style="writing-mode:vertical-lr">bbb ccc ddd eee</div></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 22, 50], [0, 0, 22, 144]],
      '<div class="m" style="height:100px;width:200px"><div class="m" style="display:inline-block;max-height:calc(50% + 2px)"><div class="m" style="writing-mode:vertical-lr">bbb ccc ddd eee</div></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 22, 52], [0, 0, 22, 144]],
      '<div class="m" style="height:100px;width:200px"><div class="m" style="float:left;max-height:80px;min-height:60%"><div class="m" style="writing-mode:vertical-lr">bbb ccc ddd eee</div></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 44, 80], [0, 0, 44, 80]]
    )
  end

  # A vertical item down a flex column: its automatic minimum is its min-content inline size (CSS Flexbox 1 §4.5), not
  # the length of its one line, and its ratio's height where it is stretched. Chrome's and Firefox's figures.
  it 'floors a vertical item of a flex column at its min-content inline size' do
    item = 'writing-mode:vertical-rl;padding:5px'
    expect_boxes(
      %(<div class="m" style="display:flex;flex-direction:column"><div class="m" style="#{item};flex-basis:50px">aaaa bb cc</div></div>) =>
        [[0, 0, 300, 60], [0, 0, 300, 60]],
      %(<div class="m" style="display:flex;flex-direction:column;height:60px"><div class="m" style="#{item};height:90px">aaaa bb cc</div><div class="m">z</div></div>) =>
        [[0, 0, 300, 60], [0, 0, 300, 48], [0, 48, 300, 22]],
      %(<div class="m" style="display:flex;flex-direction:column;height:60px"><div class="m" style="#{item};aspect-ratio:1">aaaa bb cc</div><div class="m">z</div></div>) =>
        [[0, 0, 300, 60], [0, 0, 300, 300], [0, 300, 300, 22]],
      '<div class="m" style="display:flex;flex-direction:column;height:25px"><div class="m" style="padding:10%;writing-mode:vertical-lr">haabbb cc</div></div>' =>
        [[0, 0, 300, 25], [0, 0, 300, 118]],
      '<div class="m" style="display:flex;flex-direction:column;height:25px"><div class="m" style="display:grid;padding:5%;writing-mode:vertical-lr">haabbb cc</div></div>' =>
        [[0, 0, 300, 25], [0, 0, 300, 88]]
    )
  end

  # …and its content's size its max-content (§9.2 step 3 E: "treating a value of content as max-content"), however little
  # room the column has — and its width what its lines come to at the size it is flexed to (§9.4 step 7). Chrome's and
  # Firefox's figures.
  it 'gives a vertical item of a flex column its max-content inline size, whatever room there is' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;max-height:0"><div class="m" style="flex:none;writing-mode:vertical-lr">aaa bbb</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 67]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:44px"><div class="m" style="flex:none;writing-mode:vertical-lr">aaa bbb</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 67]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:44px;"><div class="m" style="writing-mode:vertical-rl;padding:5px;flex:none;height:min-content">aaaa bb cc</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 48]],
      '<div class="m" style="display:flex;flex-direction:column;height:0;"><div class="m" style="writing-mode:vertical-rl;padding:5px;flex:none">aaaa bb cc</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 106]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:44px;"><div class="m" style="writing-mode:vertical-rl;padding:5px;flex:0 0 min-content">aaaa bb cc</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 48]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:44px;"><div class="m" style="writing-mode:vertical-rl;padding:5px;flex:0 0 content;height:20px">aaaa bb cc</div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 106]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:80px;align-items:flex-start"><div class="m" style="writing-mode:vertical-rl;flex:none">one two three four five six seven</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 22, 317]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:80px;flex-wrap:wrap"><div class="m" style="writing-mode:vertical-rl;flex:none">one two three four five six seven</div><div class="m">z</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 156, 317], [156, 0, 144, 22]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:80px;align-items:flex-start"><div class="m" style="writing-mode:vertical-rl;flex:none;aspect-ratio:1">one two three four five six seven</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 317, 317]],
      '<div class="m" style="display:flex;flex-direction:column;height:80px;flex-wrap:wrap"><div class="m" style="writing-mode:vertical-lr;aspect-ratio:1/2">one two three four five six seven</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 300, 80]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:80px;align-items:flex-start"><div class="m" style="writing-mode:vertical-rl;aspect-ratio:1">one two three four five six seven</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 110, 80]],
      '<div class="m" style="display:flex;flex-direction:column;height:80px;flex-wrap:wrap"><div class="m" style="writing-mode:vertical-lr;aspect-ratio:2">one two three four five six seven</div><div class="m">x</div></div>' =>
        [[0, 0, 300, 80], [0, 0, 225, 80], [225, 0, 75, 22]]
    )
  end

  # …and along a row, its share of the container's width is within its own `min-width` and `max-width`, its `min-height`
  # and `max-height` bounding its lines. Chrome's and Firefox's figures.
  it 'bounds what a vertical item of a flex row gives its container by the bounds across' do
    item = 'writing-mode:vertical-rl;padding:5px'
    expect_boxes(
      %(<div class="m" style="display:inline-flex"><div class="m" style="#{item};max-height:20px">aaaa bb cc</div></div>) =>
        [[0, 0, 76, 30], [0, 0, 76, 30]],
      %(<div class="m" style="display:inline-flex"><div class="m" style="#{item};min-height:120px">aaaa bb cc</div></div>) =>
        [[0, 0, 32, 130], [0, 0, 32, 130]],
      %(<div class="m" style="display:inline-flex"><div class="m" style="#{item};max-height:min-content">aaaa bb cc</div></div>) =>
        [[0, 0, 76, 48], [0, 0, 76, 48]],
      %(<div class="m" style="display:inline-flex"><div class="m" style="#{item};flex-basis:50px;min-width:70px">aaaa bb cc</div></div>) =>
        [[0, 0, 80, 106], [0, 0, 80, 106]],
      '<div class="m" style="display:flex;width:fit-content;height:60px"><div class="m" style="writing-mode:vertical-rl;max-width:min-content">bbb ccc ddd</div></div>' =>
        [[0, 0, 66, 60], [0, 0, 66, 60]],
      '<div class="m" style="display:flex;width:fit-content;height:60px"><div class="m" style="writing-mode:vertical-rl;min-width:max-content">bbb ccc ddd</div></div>' =>
        [[0, 0, 66, 60], [0, 0, 66, 60]],
      '<div class="m" style="display:flex;width:fit-content;height:60px"><div class="m" style="writing-mode:vertical-rl;min-width:fit-content">bbb ccc ddd</div></div>' =>
        [[0, 0, 66, 60], [0, 0, 66, 60]]
    )
  end
  # A vertical replaced box of a ratio alone is as wide as its ratio makes it of the room down its parent, whichever way that
  # aligns it. Chrome's and Firefox's figures.
  it 'makes a vertical picture of a ratio alone as wide as its room down a flex or a grid container has it' do
    picture = ->(style = '') { %(<video class="m" style="writing-mode:vertical-rl;aspect-ratio:4/1;#{style}"></video>) }
    expect_boxes(
      %(<div class="m" style="display:flex;height:100px;align-items:start">#{picture.()}</div>) => [[0, 0, 300, 100], [0, 0, 400, 100]],
      %(<div class="m" style="display:flex;height:100px;flex-wrap:wrap">#{picture.('margin:10px')}</div>) => [[0, 0, 300, 100], [10, 10, 320, 80]],
      %(<div class="m" style="display:flex;height:100px;align-items:start">#{picture.('max-height:50px')}</div>) => [[0, 0, 300, 100], [0, 0, 200, 50]],
      %(<div class="m" style="display:grid">#{picture.()}</div>) => [[0, 0, 300, 0], [0, 0, 0, 0]],
      %(<div class="m" style="display:grid">#{picture.('min-height:50px')}</div>) => [[0, 0, 300, 50], [0, 0, 200, 50]],
      %(<div class="m" style="display:grid;grid-template-rows:minmax(100px,auto);align-items:start">#{picture.()}</div>) => [[0, 0, 300, 100], [0, 0, 400, 100]]
    )
  end
end
