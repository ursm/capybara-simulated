# frozen_string_literal: true
# Native layout — flex (§9.7). Native SIZES the items (the ROW and COLUMN sizing sections below) and PLACES
# them — main-axis distribution (justify-content + gap + main-axis auto margins), cross-axis alignment
# (align-items/self + cross-axis auto margins + first/last baseline), and the container's own box. Supported:
# row / column in ANY writing mode (a vertical mode's row lays out along Y — `plan.mainIsX` already said so,
# and the gate that refused it was left over from when native's flex axes were physical), nowrap / wrap /
# wrap-reverse, main-axis reverse (row-reverse / column-reverse / rtl ROW), a cross axis running back from the
# far physical edge in EITHER direction (an rtl COLUMN, a `*-rl` mode's ROW, a `sideways-lr` COLUMN, anything
# under `wrap-reverse`), nested flex, position:relative offsets, main- and cross-axis auto item margins, row &
# column min/max-height (incl. declared-height wrapping columns) + a column's cross min/max-width,
# align-items/self:baseline & last baseline, out-of-flow (absolute / fixed) items.
#
# A reversed cross axis is ONE mechanism: native mirrors three things within the container cross — the order
# the lines stack in, where the stack starts, and a `stretch` line's far edge — while each line still runs
# cross-start to cross-end inside itself, because the item keywords arrive physical from the walk. Which
# containers have one is a question about the writing mode, the direction AND the wrap together, and the
# measured table below is the statement of it. `wrap-reverse` is a SECOND flag, not the same one: it is what
# the flow-relative `start` / `end` follow, and a `vertical-rl` row has a reversed cross without it.
#
# A REPLACED item (svg / img / input …) is laid out as a leaf box (see native_layout_replaced_spec).
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'

RSpec.describe 'native layout flex' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layout(body) = expect_layout_golden(body)

  # A child that generates NO BOX is no flex ITEM: a `<link>` or `<meta>` written in the body is
  # `display: none` from the UA STYLESHEET, which is neither an author rule (so the hide cascade never saw it)
  # nor one of the tags the visibility walk knows by name. It was once laid out as an item — the item after it
  # moved 100px — and `visible?` said true of it. The UA's own display is part of the hide cascade now, so
  # `boxlessChild` is the one question every child list asks. Chrome figures.
  it 'makes no flex item of a child that generates no box' do
    [
      ['<link rel="stylesheet">',                              7.109375],
      ['<meta name="x">',                                      7.109375],
      # …and the ones that already worked, kept as the controls that say WHICH half was missing: `<style>` is a
      # tag the visibility walk knows, and the other two are author rules the hide cascade always resolved.
      ['<style>.q{}</style>',                                  7.109375],
      ['<div hidden style="width:40px;height:40px"></div>',    7.109375],
      ['<div style="display:none;width:40px"></div>',          7.109375]
    ].each do |boxless, chrome_x|
      body = %(<div style="width:300px"><div style="display:flex"><div>a</div>#{boxless}<div id="g">b</div></div></div>)
      with_simulated_session(page(body)) do |session|
        session.visit '/'
        x = session.evaluate_script("document.getElementById('g').getBoundingClientRect().x")
        expect(x).to be_within(0.01).of(chrome_x), "#{body}: #{x}, Chrome #{chrome_x}"
      end
    end
  end

  # A wrap COLUMN whose stretching item holds `mid` (the block whose used width is the percentage's basis)
  # holding `pct`, beside a fixed box.
  def wrap_col_pct(mid, pct)
    %(<div style="display:flex;flex-direction:column;width:300px;flex-wrap:wrap"><div><div style="#{mid}">) +
      %(<div style="#{pct}">some rather longer words here to measure</div></div></div>) +
      %(<div style="width:30px;height:20px"></div></div>)
  end

  # …and a marked descendant's X, for an example whose figure is a position rather than a size.
  def marked_box_x(body)
    with_simulated_session(page(body)) do |session|
      session.visit '/'
      session.evaluate_script("document.getElementById('m').getBoundingClientRect().x")
    end
  end

  # …and one MARKED descendant's, for an example whose figure is inside an item rather than the item itself.
  def marked_box(body)
    with_simulated_session(page(body)) do |session|
      session.visit '/'
      session.evaluate_script("(function () { var r = document.getElementById('m').getBoundingClientRect();
                                 return [r.width, r.height]; })()")
    end
  end

  # Every item's box relative to its container, for an example that has to say WHERE the boxes landed and
  # not only that the golden holds it. The container is the body's first element, or the one marked
  # `id="c"` where that is nested.
  def item_boxes(body)
    with_simulated_session(page(body)) do |session|
      session.visit '/'
      session.evaluate_script(<<~JS)
        (function () {
          var c = document.getElementById('c') || document.body.firstElementChild, o = c.getBoundingClientRect();
          return Array.prototype.map.call(c.children, function (e) {
            var r = e.getBoundingClientRect();
            return [r.x - o.x, r.y - o.y, r.width, r.height];
          });
        })()
      JS
    end
  end

  def first_item_box(body) = item_boxes(body).first

  it 'matches justify-content:space-between across three items' do
    expect_layout('<div style="display:flex;justify-content:space-between;width:600px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches justify-content:center with a column gap' do
    expect_layout('<div style="display:flex;justify-content:center;gap:20px;width:600px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches align-items:center with mixed item heights' do
    expect_layout('<div style="display:flex;align-items:center;height:100px;width:400px"><div style="width:50px;height:30px"></div><div style="width:50px;height:60px"></div></div>')
  end

  it 'matches align-items:flex-end and a per-item align-self' do
    expect_layout('<div style="display:flex;align-items:flex-end;height:100px;width:400px"><div style="width:50px;height:30px"></div><div style="width:50px;height:40px;align-self:center"></div></div>')
  end

  it 'matches align-items:baseline across text items of different font sizes' do
    expect_layout('<div style="display:flex;align-items:baseline;width:400px;font-size:16px"><div style="font-size:32px">Ag</div><div>xy</div></div>')
  end

  it 'matches align-items:baseline with a text-less box (synthesised bottom-edge baseline grows the line)' do
    expect_layout('<div style="display:flex;align-items:baseline;width:400px"><div style="font-size:32px">Ag</div><div style="width:40px;height:60px"></div></div>')
  end

  it 'matches a single align-self:baseline item beside flex-start items' do
    expect_layout('<div style="display:flex;align-items:flex-start;height:100px;width:400px"><div style="font-size:32px">Ag</div><div style="align-self:baseline">xy</div></div>')
  end

  it 'matches align-items:baseline with a top margin folded into the ascent' do
    expect_layout('<div style="display:flex;align-items:baseline;width:400px;font-size:16px"><div style="font-size:32px;margin-top:10px">Ag</div><div>xy</div></div>')
  end

  it 'matches align-items:baseline where an item has no text (box baseline) and another does' do
    expect_layout('<div style="display:flex;align-items:baseline;height:120px;width:400px"><div style="width:30px;height:40px"></div><div style="font-size:24px">Mg</div><div style="width:30px;height:20px"></div></div>')
  end

  it 'matches align-items:last baseline anchoring the group at the cross-end' do
    expect_layout('<div style="display:flex;align-items:last baseline;height:80px;width:400px;font-size:16px"><div style="font-size:32px">Ag</div><div>xy</div></div>')
  end

  it 'matches align-items:last baseline with a text-less box (bottom-edge baseline)' do
    expect_layout('<div style="display:flex;align-items:last baseline;height:90px;width:400px"><div style="font-size:32px">Ag</div><div style="width:40px;height:60px"></div></div>')
  end

  it 'matches coexisting first- and last-baseline groups (align-self per item)' do
    expect_layout('<div style="display:flex;height:80px;width:400px;font-size:16px"><div style="align-self:baseline;font-size:32px">Ag</div><div style="align-self:last baseline">xy</div></div>')
  end

  it 'matches the default stretch (items with no cross size fill the line)' do
    expect_layout('<div style="display:flex;height:80px;width:400px"><div style="width:60px"></div><div style="width:60px"></div></div>')
  end

  it 'matches items carrying block-flow subtrees (descendant boxes)' do
    expect_layout('<div style="display:flex;gap:10px;width:500px"><div style="width:120px"><div style="height:20px;margin:5px"></div><div style="height:30px"></div></div><div style="width:120px;height:40px"></div></div>')
  end

  it 'matches a text-block item wrapping at its flex-resolved width' do
    expect_layout('<div style="display:flex;width:400px"><div style="width:150px">some wrapping words that run onto a couple of lines here inside the item</div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches item horizontal margins folded into the main axis' do
    expect_layout('<div style="display:flex;width:600px"><div style="width:100px;height:30px;margin:0 15px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a main-axis auto margin pushing an item (and the rest) apart' do
    expect_layout('<div style="display:flex;width:600px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px;margin-left:auto"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches two main-axis auto margins splitting the free space' do
    expect_layout('<div style="display:flex;width:600px"><div style="width:100px;height:30px;margin-right:auto"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a main-axis auto margin on a row-reverse item' do
    expect_layout('<div style="display:flex;flex-direction:row-reverse;width:600px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px;margin-right:auto"></div></div>')
  end

  it 'matches a cross-axis auto margin centring a row item vertically (margin:auto on the cross)' do
    expect_layout('<div style="display:flex;height:90px;width:400px"><div style="width:100px;height:30px;margin-top:auto;margin-bottom:auto"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a single cross-axis auto margin pushing a row item to the far edge' do
    expect_layout('<div style="display:flex;height:90px;width:400px"><div style="width:100px;height:30px;margin-top:auto"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a cross-axis auto margin centring a column item horizontally' do
    expect_layout('<div style="display:flex;flex-direction:column;width:200px"><div style="width:50px;height:30px;margin-left:auto;margin-right:auto"></div></div>')
  end

  it 'matches an over-constrained cross-axis auto margin (item taller than the line sits flush)' do
    expect_layout('<div style="display:flex;height:20px;width:400px"><div style="width:100px;height:30px;margin-top:auto"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches margin:auto on one item (both axes) centring it in a definite row' do
    expect_layout('<div style="display:flex;height:90px;width:400px"><div style="width:100px;height:30px;margin:auto"></div></div>')
  end

  # An AUTO-height row's lines are its content's cross size clamped by its min/max-height (css-flexbox §9.4 step 15),
  # and its items align in that: centred in the 100 at 35 and 25 (Chrome and Firefox).
  it 'matches a row whose min-height grows the cross the items align in (the app-shell min-height)' do
    body = '<div style="display:flex;align-items:center;min-height:100px;width:400px"><div style="width:80px;height:30px"></div><div style="width:80px;height:50px"></div></div>'
    expect_layout(body)
    a, b = item_boxes(body)
    expect([a[1], b[1]]).to eq([35, 25])
  end

  # A DEFINITE height is clamped before the content is laid out in it — a column item handed back its AUTO layout
  # whenever the imposed number equals it, including one its own max-height has just CUT to that number, keeps its
  # lines aligned in the 55 they came to (y 35 and 0 against Chrome's 25 and -10).
  it 'lays a clamped column item out again at the height it was cut to' do
    body = '<div style="display:flex;flex-direction:column;height:120px"><div id="c" style="display:flex;flex-wrap:wrap-reverse;width:70px;max-height:45px">' \
           '<div style="width:30px;height:20px"></div><div style="width:45px;height:35px"></div></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 25, 30, 20], [0, -10, 45, 35]])   # Chrome
  end
  # …and a percentage height inside an item a min-height floored resolves against the floor (Chrome 45): native
  # imposes the height there too rather than laying the item out at auto again.
  it 'resolves a percentage height against the floor a column item\'s min-height raised it to' do
    body = '<div style="display:flex;flex-direction:column;width:300px;height:150px"><div style="min-height:60%">' \
           '<div id="m" style="height:50%;width:50%">nested</div></div><div style="height:20px"></div></div>'
    expect_layout(body)
    expect(marked_box(body)).to eq([150, 45])   # Chrome
  end

  it 'matches a row whose max-height caps the box while the taller content overflows it' do
    expect_layout('<div style="display:flex;align-items:center;max-height:20px;width:400px"><div style="width:80px;height:30px"></div><div style="width:80px;height:50px"></div></div>')
  end

  it 'matches a declared row height clamped up by min-height' do
    expect_layout('<div style="display:flex;align-items:flex-end;height:40px;min-height:90px;width:400px"><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches align-items:stretch filling a row grown by min-height' do
    expect_layout('<div style="display:flex;min-height:120px;width:400px"><div style="width:80px"></div><div style="width:80px"></div></div>')
  end

  it 'matches a wrapping row whose min-height grows the cross for align-content to distribute' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;align-content:center;min-height:200px;width:180px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches a column whose min-height floors the main extent for justify-content (page-shell min-h-screen)' do
    expect_layout('<div style="display:flex;flex-direction:column;justify-content:center;min-height:200px;width:100px"><div style="height:30px"></div><div style="height:30px"></div></div>')
  end

  it 'matches a column whose max-height shrinks flex items to fit the capacity' do
    expect_layout('<div style="display:flex;flex-direction:column;max-height:40px;width:100px"><div style="height:30px"></div><div style="height:30px"></div><div style="height:30px"></div></div>')
  end

  it 'matches a column whose max-height caps the box while non-shrinking items overflow it' do
    expect_layout('<div style="display:flex;flex-direction:column;max-height:40px;width:100px"><div style="height:30px;flex-shrink:0"></div><div style="height:30px;flex-shrink:0"></div><div style="height:30px;flex-shrink:0"></div></div>')
  end

  it 'matches a column whose declared height is clamped up by min-height' do
    expect_layout('<div style="display:flex;flex-direction:column;justify-content:flex-end;height:40px;min-height:90px;width:100px"><div style="height:30px"></div></div>')
  end

  it 'matches a column-reverse grown by min-height (items run up from the bottom)' do
    expect_layout('<div style="display:flex;flex-direction:column-reverse;min-height:200px;width:100px"><div style="height:30px"></div><div style="height:30px"></div></div>')
  end

  it 'matches a % main-gap in a min-height column (nothing: the floor makes its height no definite one)' do
    expect_layout('<div style="display:flex;flex-direction:column;min-height:200px;row-gap:10%;width:100px"><div style="height:30px"></div><div style="height:30px"></div></div>')
  end

  it 'matches a wrapping row with min-height and a % row-gap (cross-gap basis is content height = 0, not the floor)' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;min-height:200px;row-gap:50%;width:100px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches a column clamped by min-width on its cross axis (width resolved before layout)' do
    expect_layout('<div style="display:flex;flex-direction:column;min-width:200px;width:100px;align-items:center"><div style="width:40px;height:30px"></div><div style="width:60px;height:30px"></div></div>')
  end

  it 'matches a column clamped by max-width on its cross axis' do
    expect_layout('<div style="display:flex;flex-direction:column;max-width:80px;width:200px"><div style="height:30px"></div><div style="height:30px"></div></div>')
  end

  it 'matches a declared-height wrapping column (lines break + justify within the declared height)' do
    expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;justify-content:center;height:100px;min-height:80px;width:300px"><div style="width:40px;height:30px"></div><div style="width:40px;height:30px"></div><div style="width:40px;height:30px"></div><div style="width:40px;height:30px"></div></div>')
  end

  it 'matches a wrapping auto-height column with only a min-height (no capacity, stays one line)' do
    expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;min-height:200px;width:100px"><div style="width:40px;height:30px"></div><div style="width:40px;height:30px"></div></div>')
  end

  # A flex ITEM that is itself a flex container with an AUTO height + min/max-height: its line is its content's cross
  # size clamped by them (§9.4 step 15) — a min-height FLOOR aligns the items in the floored line (the Avo
  # `field-wrapper` row), a max-height CAP lets a taller row overflow.
  it 'matches a flex-item row whose min-height floors its content, items centered in the floored line' do
    expect_layout('<div style="display:flex;width:400px"><div style="display:flex;align-items:center;min-height:80px;flex:1"><div style="width:50px;height:30px"></div></div></div>')
  end
  it 'matches a flex-item row whose min-height floors its content, items at flex-end of the floored line' do
    expect_layout('<div style="display:flex;width:400px"><div style="display:flex;align-items:flex-end;min-height:80px;flex:1"><div style="width:50px;height:30px"></div></div></div>')
  end
  it 'matches a flex-item row whose max-height caps the box while its taller content overflows' do
    expect_layout('<div style="display:flex;width:400px"><div style="display:flex;align-items:center;max-height:20px;flex:1"><div style="width:50px;height:50px"></div></div></div>')
  end
  it 'matches a flex-item column whose min-height floors the main extent for justify-content' do
    expect_layout('<div style="display:flex;width:400px"><div style="display:flex;flex-direction:column;justify-content:space-between;min-height:120px;flex:1"><div style="width:40px;height:20px"></div><div style="width:40px;height:20px"></div></div></div>')
  end
  it 'matches a cross-stretched flex-item row with a NON-binding min-height (box on the stretch extent)' do
    expect_layout('<div style="display:flex;height:200px;width:400px"><div style="display:flex;flex-direction:column;justify-content:space-between;min-height:100px;flex:1"><div style="width:40px;height:20px"></div><div style="width:40px;height:20px"></div></div></div>')
  end
  # A box the FLOW made definite (a stretch) whose clamp BINDS: the stretched size is clamped FIRST and the items
  # are aligned in what is left (css-flexbox §9.4 step 11), not in the pre-clamp stretch with the box cut around
  # them afterwards (50 and 10). Native clamps before it lays the content out, and gives Chrome's figure.
  it 'aligns the items of a cross-stretched flex row in the stretch its max-height clamped' do
    body = '<div style="display:flex;height:120px;align-items:stretch;width:400px"><div id="c" style="display:flex;max-height:80px;align-items:center">' \
           '<div style="width:50px;height:20px"></div></div></div>'
    expect_layout(body)
    expect(first_item_box(body)).to eq([0, 30, 50, 20])   # Chrome
  end
  it 'aligns the items of a cross-stretched flex row in the stretch its min-height floored' do
    body = '<div style="display:flex;height:40px;align-items:stretch;width:400px"><div id="c" style="display:flex;min-height:120px;align-items:center">' \
           '<div style="width:50px;height:20px"></div></div></div>'
    expect_layout(body)
    expect(first_item_box(body)).to eq([0, 50, 50, 20])   # Chrome
  end

  it 'matches percentage vertical padding on a flex container that fills its parent (width == cb, no basis divergence)' do
    expect_layout('<div style="width:400px"><div style="display:flex;padding:10% 5%"><div style="width:50px;height:30px"></div><div style="width:50px;height:40px"></div></div></div>')
  end

  it 'matches a % main-gap in a cross-stretched column (height definite via stretch, not declared)' do
    expect_layout('<div style="display:flex;height:200px;align-items:stretch;width:100px"><div style="display:flex;flex-direction:column;row-gap:50%"><div style="width:30px;height:20px"></div><div style="width:30px;height:20px"></div></div></div>')
  end

  it 'matches a flex container nested inside a block' do
    expect_layout('<div style="padding:8px"><div style="display:flex;gap:10px;width:400px"><div style="width:80px;height:30px"></div><div style="width:80px;height:50px"></div></div></div>')
  end

  it 'matches a nested flex row (a flex item that is itself a flex container, f2)' do
    expect_layout('<div style="display:flex;gap:20px;align-items:center;height:120px;width:500px"><div style="display:flex;justify-content:space-between;width:200px;height:40px"><div style="width:50px;height:30px"></div><div style="width:50px;height:30px"></div></div><div style="width:100px;height:60px"></div></div>')
  end

  it 'matches an out-of-flow (absolute) flex child positioned by its insets' do
    expect_layout('<div style="position:relative;display:flex;width:300px;height:100px"><div style="width:50px;height:20px"></div><div style="position:absolute;top:10px;left:20px;width:40px;height:30px"></div></div>')
  end

  it 'matches an out-of-flow flex child at its justify/align static position (no insets)' do
    expect_layout('<div style="position:relative;display:flex;justify-content:center;align-items:center;width:300px;height:100px"><div style="width:50px;height:20px"></div><div style="position:absolute;width:40px;height:30px"></div></div>')
  end

  # …and the static corner it aligns in is the one the placement is HANDED, not the content box read when the
  # container was laid out: an inline-flex is dropped onto its line's baseline after that, and the box inside it
  # goes down with it (Chrome: y 34, where the captured origin left it at the container's pre-drop 20).
  it 'aligns an absolute flex child in the corner the container ended up at' do
    body = '<div style="position:relative;margin:20px 0 15px"><span style="display:inline-flex"><div id="t" style="position:absolute;width:10px;height:10px"></div></span></div>'
    expect_layout(body)
    with_simulated_session(page(body)) do |session|
      session.visit '/'
      expect(session.evaluate_script("(b => [b.x, b.y])(document.getElementById('t').getBoundingClientRect())")).to eq([0, 34])
    end
  end

  # An item that ends up LARGER than the main size it was assigned — a table, which is never smaller than its own
  # content — is what the line distributes around: the free space `justify-content` shares, the far edge a
  # reversed axis measures from, and where its neighbours start (Chrome: the table at 53.57 in a centred 300px
  # row, and at y 146 in a 200px `column-reverse`).
  it 'distributes a flex line around an item that grew past its main size' do
    [
      ['<div style="display:flex;justify-content:center;width:300px"><table id="t" style="flex:0 0 60px;min-width:0;border-spacing:2px"><caption style="white-space:nowrap">caption text that is wide</caption><tr><td>x</td></tr></table><div style="width:40px;height:20px">y</div></div>', 'x', 53.57],
      ['<div style="display:flex;flex-direction:column-reverse;width:300px;height:200px"><table id="t" style="flex:0 0 10px;min-height:0;border-spacing:2px"><caption>cap</caption><tr><td style="height:30px">x</td></tr></table><div style="width:40px;height:20px">y</div></div>', 'y', 146]
    ].each do |body, axis, at|
      expect_layout(body)
      with_simulated_session(page(body)) do |session|
        session.visit '/'
        expect(session.evaluate_script("document.getElementById('t').getBoundingClientRect().#{axis}")).to be_within(0.02).of(at), body
      end
    end
  end

  it 'matches an absolute flex child with its own block subtree' do
    expect_layout('<div style="position:relative;display:flex;width:300px;height:100px"><div style="width:50px;height:20px"></div><div style="position:absolute;top:5px;right:5px;width:80px;height:60px"><div style="height:10px;margin:4px"></div><div style="height:20px"></div></div></div>')
  end

  it 'matches an out-of-flow child excluded from an auto-height row sizing and justify' do
    expect_layout('<div style="position:relative;display:flex;justify-content:center;width:300px"><div style="width:50px;height:20px"></div><div style="position:absolute;inset:0;height:80px"></div></div>')
  end

  it 'matches an absolute flex child in a column' do
    expect_layout('<div style="position:relative;display:flex;flex-direction:column;width:200px;height:300px"><div style="width:60px;height:40px"></div><div style="position:absolute;bottom:10px;right:10px;width:50px;height:50px"></div></div>')
  end

  # An abspos / fixed flex CONTAINER is out of flow: it is placed by its insets / static position and native lays
  # out its items within it — the position never enters the flex sizing. A STICKY one
  # is in flow and lays out like a static one. (Before this, the flex gate rejected any non-static position.)
  it 'matches an absolutely-positioned flex container placed by insets' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;top:10px;left:20px;display:flex;gap:8px"><div style="width:40px;height:30px"></div><div style="width:40px;height:50px"></div></div></div>')
  end
  it 'matches an absolutely-positioned flex container sized by left+right insets' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;left:10px;right:40px;top:5px;display:flex;justify-content:space-between"><div style="width:40px;height:30px"></div><div style="width:40px;height:30px"></div></div></div>')
  end
  it 'matches a fixed-position flex container' do
    expect_layout('<div style="width:300px;height:100px"><div style="position:fixed;top:5px;left:5px;display:flex"><div style="width:30px;height:30px"></div><div style="width:30px;height:30px"></div></div></div>')
  end
  it 'matches a sticky flex container' do
    expect_layout('<div style="width:300px;height:400px"><div style="position:sticky;top:0;display:flex"><div style="width:30px;height:30px"></div></div></div>')
  end
  # An abspos flex container is SELF-SIZED, and its binding min-height is the auto-height case: its line clamped to
  # the 80, the item centred in it at 25 (Chrome).
  it 'aligns an abspos flex row whose min-height binds as an auto-height row' do
    body = '<div style="position:relative;width:300px;height:200px"><div id="c" style="position:absolute;top:0;left:0;display:flex;align-items:center;min-height:80px">' \
           '<div style="width:40px;height:30px"></div></div></div>'
    expect_layout(body)
    expect(first_item_box(body)[1]).to eq(25)
  end
  # …but BETWEEN two insets its height is definite — the span — and the clamp comes before anything is laid out in it
  # or an auto margin splits what it leaves (CSS 2.1 §10.6.4 / §10.7). Aligning the items in the unclamped span and
  # cutting the box afterwards puts them at 85 and 10 (Chrome: 25 and 50), and gives an auto margin nothing to take
  # (0 where Chrome says 60).
  it 'aligns an abspos flex row between two insets in the height its max-height clamped' do
    body = '<div style="position:relative;width:300px;height:200px"><div id="c" style="position:absolute;top:0;bottom:0;left:0;display:flex;align-items:center;max-height:80px">' \
           '<div style="width:40px;height:30px"></div></div></div>'
    expect_layout(body)
    expect(first_item_box(body)).to eq([0, 25, 40, 30])   # Chrome
  end
  it 'aligns an abspos flex row between two insets in the height its min-height floored' do
    body = '<div style="position:relative;width:300px;height:40px"><div id="c" style="position:absolute;top:0;bottom:0;left:0;display:flex;align-items:flex-end;min-height:80px">' \
           '<div style="width:40px;height:30px"></div></div></div>'
    expect_layout(body)
    expect(first_item_box(body)).to eq([0, 50, 40, 30])   # Chrome
  end
  it 'centres an abspos box between two insets by auto margins around the height its max-height clamped' do
    body = '<div id="c" style="position:relative;width:300px;height:200px"><div style="position:absolute;top:0;bottom:0;left:0;width:50px;max-height:80px;margin:auto 0"></div></div>'
    expect_layout(body)
    expect(first_item_box(body)).to eq([0, 60, 50, 80])   # Chrome
  end
  it 'matches an abspos flex row with a NON-binding min-height (box on its content extent)' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;top:0;left:0;display:flex;align-items:center;min-height:20px"><div style="width:40px;height:60px"></div></div></div>')
  end

  it 'matches a fixed-position flex child' do
    expect_layout('<div style="display:flex;width:300px;height:100px"><div style="width:50px;height:20px"></div><div style="position:fixed;top:30px;left:40px;width:40px;height:30px"></div></div>')
  end

  it 'matches a flex column stacking items (auto height)' do
    expect_layout('<div style="display:flex;flex-direction:column;width:200px"><div style="width:80px;height:30px"></div><div style="width:120px;height:50px"></div></div>')
  end

  it 'matches a column with a row gap and align-items:center (cross on X)' do
    expect_layout('<div style="display:flex;flex-direction:column;align-items:center;gap:12px;width:300px"><div style="width:80px;height:30px"></div><div style="width:140px;height:40px"></div></div>')
  end

  it 'matches a column with justify-content:space-between at a definite height' do
    expect_layout('<div style="display:flex;flex-direction:column;justify-content:space-between;height:300px;width:200px"><div style="width:80px;height:30px"></div><div style="width:80px;height:40px"></div><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches a column with block-flow item subtrees (descendant boxes)' do
    expect_layout('<div style="display:flex;flex-direction:column;gap:8px;width:300px"><div style="width:200px"><div style="height:20px;margin:4px"></div></div><div style="width:150px;height:40px"></div></div>')
  end

  it 'matches a row nested inside a column' do
    expect_layout('<div style="display:flex;flex-direction:column;gap:10px;width:400px"><div style="display:flex;justify-content:center;gap:6px;width:300px;height:40px"><div style="width:60px;height:30px"></div><div style="width:60px;height:30px"></div></div><div style="width:120px;height:50px"></div></div>')
  end

  it 'matches a column with justify-content:right (physical keyword → start on the block axis)' do
    expect_layout('<div style="display:flex;flex-direction:column;justify-content:right;height:200px;width:200px"><div style="width:50px;height:30px"></div><div style="width:50px;height:30px"></div></div>')
  end

  it 'matches an auto-height column with a percentage row-gap (resolves to 0)' do
    expect_layout('<div style="display:flex;flex-direction:column;width:200px;row-gap:10%"><div style="width:50px;height:30px"></div><div style="width:50px;height:30px"></div></div>')
  end

  it 'matches a wrapping row (items break onto a second line, auto height stacks them)' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;width:250px"><div style="width:100px;height:30px"></div><div style="width:100px;height:40px"></div><div style="width:100px;height:20px"></div></div>')
  end

  it 'matches a wrapping row with a column-gap, row-gap, and align-items:center' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;column-gap:10px;row-gap:12px;align-items:center;width:260px"><div style="width:100px;height:30px"></div><div style="width:100px;height:50px"></div><div style="width:100px;height:20px"></div></div>')
  end

  it 'matches a wrapping row with align-content:space-between at a definite height' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;align-content:space-between;height:200px;width:250px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a wrapping row with align-content:center' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;align-content:center;height:200px;width:250px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches a wrapping column (items break into a second column)' do
    expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;height:80px;width:300px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div><div style="width:120px;height:30px"></div></div>')
  end

  it 'keeps an auto-height wrapping column as a single line (no FP split)' do
    expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;row-gap:0.13px"><div>one</div><div>two</div><div>three</div><div>four</div><div>five</div><div>six</div></div>')
  end

  it 'matches a uniform all-stretch wrapping row under align-content:stretch' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;width:250px;height:200px"><div style="width:100px"></div><div style="width:100px"></div><div style="width:100px"></div></div>')
  end

  it 'matches a uniform all-explicit wrapping row under align-content:stretch' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;width:250px;height:200px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches row-reverse (items packed from the right, first item rightmost)' do
    expect_layout('<div style="display:flex;flex-direction:row-reverse;width:600px"><div style="width:100px;height:30px;margin-right:20px"></div><div style="width:100px;height:40px"></div><div style="width:100px;height:20px"></div></div>')
  end

  it 'matches row-reverse with justify-content and a gap' do
    expect_layout('<div style="display:flex;flex-direction:row-reverse;justify-content:space-between;gap:10px;width:600px"><div style="width:100px;height:30px"></div><div style="width:100px;height:30px"></div></div>')
  end

  it 'matches column-reverse at a definite height (items from the bottom)' do
    expect_layout('<div style="display:flex;flex-direction:column-reverse;height:200px;width:200px"><div style="width:50px;height:30px"></div><div style="width:50px;height:40px"></div></div>')
  end

  it 'matches row-reverse with justify-content:left (physical keyword → the reversed main-end)' do
    expect_layout('<div style="display:flex;flex-direction:row-reverse;justify-content:left;width:500px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>')
  end

  # `wrap-reverse` turns the cross axis round, which native mirrors: the stack order, where it starts, and a
  # `stretch` line's far edge. Measured in Chrome, three 20px items one per line in a 90px container — each
  # line grown to 30 by the default `align-content: stretch` — the first item sits at 70 where a plain `wrap`
  # leaves it at 0. Both halves of that move: the FIRST line is the lowest (its line spans 60..90), and an
  # unstretchable `stretch` item sits at its line's cross-START, which is that line's BOTTOM edge.
  it('matches flex-wrap:wrap-reverse') { expect_layout('<div style="display:flex;flex-wrap:wrap-reverse;width:120px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>') }
  it 'stacks a wrap-reverse row from the far edge' do
    rows = '<div style="width:60px;height:20px"></div>' * 3
    expect(first_item_box(%(<div style="display:flex;flex-wrap:wrap-reverse;width:100px;height:90px">#{rows}</div>))[1]).to eq(70)
    expect(first_item_box(%(<div style="display:flex;flex-wrap:wrap;width:100px;height:90px">#{rows}</div>))[1]).to eq(0)
    # …and `align-items: flex-start`, which follows the AXIS, puts it at the same 70 without the line grow
    expect(first_item_box(%(<div style="display:flex;flex-wrap:wrap-reverse;align-items:flex-start;width:100px;height:90px">#{rows}</div>))[1]).to eq(70)
  end
  # align-content:stretch with lines that MIX stretch-filled and explicit cross sizes: the row grows its lines
  # from their NATURAL crosses, so the mix is computed.
  it 'matches a mixed stretch/explicit wrap under align-content:stretch' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;width:250px;height:200px"><div style="width:100px"></div><div style="width:100px"></div><div style="width:100px;height:50px"></div></div>')
  end
  # An rtl flex ROW reverses the main axis (first item at the right).
  it 'matches an rtl flex row (main axis reversed, first item at the right)' do
    expect_layout('<div style="display:flex;direction:rtl;width:400px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>')
  end
  # An rtl flex COLUMN packs its items from the RIGHT edge (its cross axis runs right→left). `crossAlignPhysical`
  # flips each item's align onto the physical cross, so native's forward-frame placement lands them correctly —
  # a non-stretching `stretch` item at the right too.
  it 'matches an rtl flex column (items packed from the right)' do
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;width:200px;height:120px"><div style="height:30px"></div><div style="width:60px;height:40px"></div></div>')
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;align-items:center;width:200px;height:120px"><div style="width:50px;height:30px"></div><div style="width:70px;height:40px"></div></div>')
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;align-items:flex-end;width:200px;height:120px"><div style="width:50px;height:30px"></div><div style="width:70px;height:40px"></div></div>')
  end
  # A `stretch` item that can't fill its line sits at the cross-start — the RIGHT edge here — whether it's short
  # of the width (a max-width, or an explicit width), OVER it (a min-width), or aligned by self: `stretch` maps to
  # flex-end on a reversed cross unconditionally (flipping only an explicitly-sized item once left a min/max-clamped
  # one wrongly at the LEFT).
  it 'matches an rtl flex column whose stretch item is clamped short of / past its line' do
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;width:200px;height:120px"><div style="max-width:60px;height:30px"></div><div style="height:30px"></div></div>')
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;width:200px;height:120px"><div style="min-width:300px;height:30px"></div></div>')
    expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;align-items:stretch;width:200px;height:120px"><div style="max-width:40px;height:30px;align-self:stretch"></div></div>')
  end
  # A baseline GROUP is anchored as a whole — `baseline` at its line's cross-START, `last baseline` at its
  # cross-END — so WHICH PHYSICAL EDGE each of those is swaps on a reversed cross. Measured in Chrome, a 90px
  # row of a 12px and a 32px item (a 37px group): `baseline` puts them at 18/0 and, under `wrap-reverse`, at
  # 71/53 — and `last baseline` is the same pair the other way round.
  it 'anchors a baseline group at the end of the cross axis it actually has' do
    items = '<div style="font-size:12px">a</div><div style="font-size:32px">A</div>'
    ['baseline', 'last baseline'].each do |a|
      ['', 'flex-wrap:wrap-reverse;'].each do |w|
        expect_layout(%(<div style="display:flex;#{w}align-items:#{a};width:400px;height:90px">#{items}</div>))
      end
    end
    # …and the swap itself, asserted outright: the group moves to the other edge of the line.
    plain = first_item_box(%(<div style="display:flex;align-items:baseline;width:400px;height:90px">#{items}</div>))[1]
    flipped = first_item_box(%(<div style="display:flex;flex-wrap:wrap-reverse;align-items:baseline;width:400px;height:90px">#{items}</div>))[1]
    expect([plain, flipped]).to eq([18, 71])
  end
  # `align-content` takes a BASELINE keyword that lines have no baseline to share for, so it falls back —
  # and the two spellings fall back differently. Chrome, three 20px lines in a 90px row: `baseline` /
  # `first baseline` land where `flex-start` does (0/20/40, no line grow) and `last baseline` where `normal`
  # does (0/30/60); under `wrap-reverse`, 70/50/30 against 70/40/10.
  it 'falls a baseline align-content back the way each spelling does' do
    lines = '<div style="width:60px;height:20px"></div>' * 3
    stack = ->(wrap, k) {
      item_boxes(%(<div style="display:flex;flex-wrap:#{wrap};width:100px;height:90px;align-content:#{k}">#{lines}</div>)).map {|box| box[1] }
    }
    # Chrome, measured. The two fallbacks are different places, which is what makes the pairing below a claim.
    {'wrap' => [[0, 20, 40], [0, 30, 60]], 'wrap-reverse' => [[70, 50, 30], [70, 40, 10]]}.each do |wrap, (first, last)|
      expect(stack.call(wrap, 'baseline')).to eq(first), wrap
      expect(stack.call(wrap, 'first baseline')).to eq(first), wrap
      expect(stack.call(wrap, 'last baseline')).to eq(last), wrap
      # …which are exactly where each spelling's twin lands
      expect(stack.call(wrap, 'flex-start')).to eq(first), wrap
      expect(stack.call(wrap, 'normal')).to eq(last), wrap
      ['baseline', 'first baseline', 'last baseline'].each do |k|
        expect_layout(%(<div style="display:flex;flex-wrap:#{wrap};width:100px;height:90px;align-content:#{k}">#{lines}</div>))
      end
    end
  end
  it('matches an rtl flex column with a cross auto margin') { expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;width:200px;height:120px"><div style="width:50px;height:30px;margin-left:auto"></div></div>') }
  it('matches an rtl WRAPPING flex column') { expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;direction:rtl;width:200px;height:60px"><div style="width:40px;height:30px"></div><div style="width:50px;height:40px"></div></div>') }
  # A multi-line container whose lines mix a stretching item and a fixed one: `align-content: stretch` grows each
  # line from its NATURAL cross, and a stretched box already holds its share, so the lines cannot be rebuilt from the
  # final boxes. Chrome's boxes.
  it 'places a wrap container whose lines mix stretching and fixed items' do
    body = '<div style="display:flex;flex-wrap:wrap;width:150px;height:100px;font:16px monospace"><div><div style="height:100%">some rather longer ' \
           'words <b>bold <table style="display:inline-table"><colgroup><col style="width:20px"></colgroup></table> tail</b> more</div></div>' \
           '<div style="width:30px;height:20px"></div></div>'
    expect_layout(body)
    chrome = [[0, 0, 150, 88], [0, 88, 30, 20]]
    item_boxes(body).zip(chrome).each do |got, want|
      got.zip(want).each {|g, w| expect(g).to be_within(0.05).of(w) }
    end
  end
  # …and a column whose max-height breaks its lines breaks them on the HYPOTHETICAL sizes, not the final ones — here
  # with a half-empty inline-table in the first item — and the lines are [a b] [c]. Chrome's boxes.
  it 'breaks a wrapping column into lines on the hypothetical sizes' do
    body = '<div style="display:flex;flex-direction:column;flex-wrap:wrap;max-height:50px;width:200px"><div style="width:20px;height:20px">' \
           '<table style="display:inline-table"><colgroup><col style="width:20px"></colgroup></table></div><div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 0, 20, 20], [0, 20, 20, 20], [100, 0, 20, 20]])
  end
  # A WRAPPING auto-height column with a max-height breaks its lines against that capacity, and its main size is the
  # TALLEST line's — the cap where its items overrun it, else their extent: 30 here, not the capacity (40).
  it 'places a wrapping auto-height column whose max-height breaks its lines, the box its tallest line' do
    body = '<div style="display:flex;flex-direction:column;flex-wrap:wrap;max-height:40px;width:300px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 0, 80, 30], [150, 0, 80, 30]])   # Chrome
    body = '<div style="display:flex;flex-direction:column;flex-wrap:wrap;width:100px;max-height:50px"><div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 0, 20, 20], [0, 20, 20, 20], [50, 0, 20, 20]])   # Chrome: two lines of 40 and 20, the box 40
  end
  # …and so is one that is itself a flex item (beside a sibling holding a percentage-height absolute box): its
  # height is still AUTO, not a declared one every line takes as its extent (a review found 867 of 2,000 of its
  # shapes read it as declared once).
  # Every line is justified within the box (the tallest line, 40), so the short line's third item sits at 20.
  it 'justifies the lines of a wrapping max-height column that is itself a flex item' do
    body = '<div style="display:flex;align-items:flex-start;width:300px"><div id="c" style="display:flex;flex-direction:column;flex-wrap:wrap;' \
           'max-height:50px;width:200px;justify-content:flex-end"><div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div>' \
           '<div style="width:20px;height:20px"></div></div><div style="width:10px;height:10px"><div style="position:absolute;height:10%;width:2px"></div></div></div>'
    expect_layout(body)
    expect(item_boxes(body).first(3)).to eq([[0, 0, 20, 20], [0, 20, 20, 20], [100, 20, 20, 20]])   # Chrome
  end
  # …and one with no DEFINITE height at all — a wrapping column inside a definite-height column, its items
  # holding `min()` widths.
  it 'justifies each line of a wrapping column item with no definite height within the tallest' do
    item = '<div style="width:30px;height:20px"><div style="width:min(50%,10px);height:2px"></div></div>'
    body = '<div style="display:flex;flex-direction:column;height:120px"><div id="c" style="display:flex;flex-direction:column;flex-wrap:wrap;' \
           "width:70px;max-height:45px;justify-content:center\">#{item * 3}</div></div>"
    expect_layout(body)
    a, b, c = item_boxes(body)
    # (…within the 45 its `max-height` leaves of the 60 it asks for, css-flexbox §9.2 step 3: Firefox, where Chrome has it
    # as tall as its longer line, 40)
    expect([a, b]).to eq([[0, 2.5, 30, 20], [0, 22.5, 30, 20]])
    expect(c[1]).to eq(12.5)
  end
  # A min-height ABOVE the max-height wins (CSS 2 §10.7): the column has room for all three, one line of 60.
  it 'lets a min-height above the max-height set the capacity a wrapping column breaks against' do
    body = '<div style="display:flex;flex-direction:column;flex-wrap:wrap;max-height:30px;min-height:60px;width:200px"><div style="width:20px;height:20px"></div>' \
           '<div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 0, 20, 20], [0, 20, 20, 20], [0, 40, 20, 20]])   # Chrome
    body = '<div style="display:flex;flex-direction:column;flex-wrap:wrap;max-height:30px;min-height:60px;width:200px;justify-content:flex-end">' \
           '<div style="width:20px;height:20px"></div><div style="width:20px;height:20px"></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 20, 20, 20], [0, 40, 20, 20]])   # Chrome
  end
  # A flex container's own % padding resolves against its CONTAINING BLOCK's width on both axes (§ CSS Box),
  # which is Chrome's rule — so an explicitly-sized container carrying one lays out
  # natively, and so does an item whose own % padding joins its flex base.
  it('matches percentage vertical padding on an explicitly-sized flex container') { expect_layout('<div style="width:400px"><div style="display:flex;flex-direction:column;width:100px;padding-top:10%"><div style="width:80px;height:30px"></div></div></div>') }
  it('matches a flex item whose own percentage padding joins its base') { expect_layout('<div style="display:flex;width:400px"><div style="padding:0 10%">a b</div><div style="flex:1">x</div></div>') }
  # A ROW's own % vertical padding reaches its cross size too (the container's content box, which decides where
  # its items align and how tall an auto-height one is).
  it('matches percentage vertical padding on a flex ROW whose width differs from its containing block') { expect_layout('<div style="width:400px"><div style="display:flex;width:200px;padding:10% 0"><div>a</div></div></div>') }
  it('matches a percentage-padded ROW aligning its items in the cross axis') { expect_layout('<div style="width:400px"><div style="display:flex;width:200px;padding:10% 0;align-items:center;height:200px"><div>a</div><div style="height:60px">b</div></div></div>') }
  it('matches a percentage-padded WRAPPING row distributing its lines') { expect_layout('<div style="width:400px"><div style="display:flex;width:200px;padding:10% 0;flex-wrap:wrap;align-content:center;height:200px"><div>a</div></div></div>') }
  # An item MEASURED inside another container converts its flex-basis / min / max-width with the BASIS-LESS
  # edges, as every intrinsic figure does — and an `auto` margin is zero per SIDE, not for both.
  it('matches a percentage-padded item inside an intrinsically measured flex container') { expect_layout('<div style="display:flex;width:400px"><div style="display:flex"><div style="padding:0 10%;min-width:50px;width:20px;height:10px"></div></div><div>x</div></div>') }
  it('matches an auto margin beside a real one on a measured item') { expect_layout('<div style="display:flex;width:400px"><div style="display:flex"><div style="margin-left:auto;margin-right:30px;width:50px;height:10px"></div></div><div>x</div></div>') }
  it('matches a percentage-padded TABLE measured inside a flex item') { expect_layout('<div style="display:flex;width:400px"><div><table style="padding:0 10%"><tr><td>hello</td></tr></table></div><div>x</div></div>') }
  # A shrink-to-fit COLUMN item and a row item's automatic MINIMUM both carry the item's own percentage padding
  # (the mirror of the row base's correction; Chrome floors the shrinking item at 52 in a 100px row).
  it('matches a percentage-padded shrink-to-fit column item') { expect_layout('<div style="width:400px"><div style="display:flex;flex-direction:column;align-items:flex-start"><div style="padding:0 10%">hello there</div></div></div>') }
  it('matches a percentage-padded item floored by its automatic minimum') { expect_layout('<div style="display:flex;width:100px"><div style="padding:0 10%;flex-shrink:1">hello there</div><div style="width:90px;flex-shrink:0">x</div></div>') }
  it('matches a percentage padding item beside a fixed one') { expect_layout('<div style="display:flex;width:400px"><div style="padding-left:10%">a</div><div style="width:80px">b</div></div>') }
  it('matches an inline-block item with an explicit size (blockified)') { expect_layout('<div style="display:flex;width:400px"><span style="display:inline-block;width:80px;height:30px"></span><div style="width:80px;height:30px"></div></div>') }
  # An INLINE-FLEX flex item is BLOCKIFIED (§4: inline-flex → flex): it lays out as a block-level flex container
  # (at its flex-resolved box, its own items flexed within it), not as an atomic inline. (An atomic inline-flex
  # is native's own too -- see native_layout_inline_atomic_spec.)
  it('matches an inline-flex flex item (blockified to flex — items flexed within it)') { expect_layout('<div style="display:flex;width:400px"><div style="display:inline-flex;gap:8px;align-items:center"><div style="width:30px;height:30px"></div><div style="width:20px;height:40px"></div></div><div style="width:50px;height:20px"></div></div>') }
  it('matches an inline-flex flex item with justify-content:space-between') { expect_layout('<div style="display:flex;width:400px"><div style="display:inline-flex;justify-content:space-between;width:200px"><div style="width:30px;height:30px"></div><div style="width:20px;height:30px"></div></div></div>') }
  it('matches an inline-flex COLUMN flex item') { expect_layout('<div style="display:flex;width:400px"><div style="display:inline-flex;flex-direction:column"><div style="width:30px;height:30px"></div><div style="width:30px;height:20px"></div></div></div>') }
  it('matches an inline-flex GRID item (blockified to flex)') { expect_layout('<div style="display:grid;grid-template-columns:200px;width:200px"><div style="display:inline-flex;gap:6px;align-items:center"><div style="width:30px;height:30px"></div><div style="width:20px;height:40px"></div></div></div>') }
  # `float` does not apply to a flex item (§4): it neither floats nor goes out of flow — the item is laid out as
  # an ordinary flex item with its float ignored, so native places it as one rather than declining.
  # The CONTAINER being floated is a different question from an ITEM being floated, and it declined until the
  # gate refusing it was found to have no reason (see the grid spec's twin). Its auto width is §10.3.5
  # shrink-to-fit; what has to be right beside it is the BAND, which only a box on the line beside the float
  # and a block after it can show.
  it 'lays out a floated flex container natively' do
    expect_layout('<div style="width:400px"><div style="float:left;display:flex"><div style="width:35px;height:12px"></div><div style="width:25px;height:20px"></div></div>text beside it <span style="display:inline-block;width:3px;height:3px"></span></div>')
    expect_layout('<div style="width:400px"><div style="float:right;display:flex;flex-direction:column">some floated container text</div><div style="height:9px"></div></div>')
    expect_layout('<div style="width:400px"><div style="float:left;display:inline-flex;flex-wrap:wrap;max-width:60px"><div style="width:35px;height:12px"></div><div style="width:35px;height:12px"></div></div><div style="clear:both;height:9px"></div></div>')
  end
  it('matches a floated flex item (float ignored — laid out as an ordinary item)') { expect_layout('<div style="display:flex;width:400px"><div style="float:left;width:80px;height:30px"></div><div style="width:80px;height:40px"></div></div>') }
  it('matches a floated flex item with align-items:center (float ignored)') { expect_layout('<div style="display:flex;align-items:center;width:400px;height:100px"><div style="float:left;width:80px;height:30px"></div><div style="width:80px;height:50px"></div></div>') }
  it('matches a floated flex item with flex-grow (float ignored, grows to fill)') { expect_layout('<div style="display:flex;width:400px"><div style="float:left;flex:1;height:30px"></div><div style="width:80px;height:30px"></div></div>') }
  it('matches a nested wrap-reverse flex item') { expect_layout('<div style="display:flex;width:400px"><div style="display:flex;flex-wrap:wrap-reverse;width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>') }
  it('matches a flex container with min-height AND percentage vertical padding') { expect_layout('<div style="width:400px"><div style="display:flex;flex-direction:column;min-height:100px;padding-top:10%;width:100px"><div style="width:80px;height:30px"></div></div></div>') }
  it 'lays out a cross-stretched column its max-height clamped, against the clamped room' do
    body = '<div style="display:flex;height:300px;width:400px"><div id="c" style="display:flex;flex-direction:column;max-height:100px;row-gap:20%;width:100px">' \
           '<div style="height:20px"></div><div style="height:30px"></div></div></div>'
    expect_layout(body)
    expect(item_boxes(body)).to eq([[0, 0, 100, 20], [0, 40, 100, 30]])   # Chrome
  end
  # A flex-ITEM flex ROW whose min-height floors its own (auto) content lays out natively: its line is the content's
  # cross clamped by min-height (§9.4 step 15), the child centred in the 120 at 45 (Chrome).
  it('matches an auto-height min-height ROW that is itself a flex item (its line floored, the items aligned in it)') { expect_layout('<div style="display:flex;flex-direction:column;width:300px"><div style="display:flex;align-items:center;min-height:120px;width:200px"><div style="width:50px;height:30px"></div></div></div>') }
  # An inline-flex container is an ATOMIC inline in its parent's line, and native lays it out ITSELF now -- at
  # the line's shrink-to-fit, which is its intrinsic width.
  it('matches an inline-flex container as an atomic inline') { expect_layout('<div style="display:inline-flex;width:400px"><div style="width:80px;height:30px"></div></div>') }
  # Bare (non-whitespace) text directly in a flex container is an ANONYMOUS flex item (§4, `boxItems`): a box of its own
  # on the line, which its siblings are placed beside and which the line's cross size and baseline come from. Until
  # 2026-09-28 nothing laid it out — it floored the container's auto cross size at a line-height and nothing
  # else, so the text was drawn nowhere and the items took its room. Chrome's figures for `#m`: [x, y] and the
  # container's height.
  {
    'beside a short item' => ['<div id="f" style="display:flex;width:400px">loose text<div id="m" style="width:80px;height:10px"></div></div>', 61.77, 0, 18],
    'beside a tall item' => ['<div id="f" style="display:flex;width:400px">loose text<div id="m" style="width:80px;height:40px"></div></div>', 61.77, 0, 40],
    'between two items under space-between' => ['<div id="f" style="display:flex;justify-content:space-between;width:400px"><div style="width:80px;height:20px"></div>middle<div id="m" style="width:80px;height:20px"></div></div>', 320, 0, 20],
    'alone in a column' => ['<div id="f" style="display:flex;flex-direction:column;width:200px"><div id="m">only</div>text</div>', 0, 0, 36],
    'under a declared height' => ['<div id="f" style="display:flex;height:50px;width:400px">text<div id="m" style="width:80px;height:10px"></div></div>', 24, 0, 50],
    'before items with a main gap' => ['<div id="f" style="display:flex;gap:15px;width:400px">lead<div id="m" style="width:60px;height:20px"></div><div style="width:60px;height:20px"></div></div>', 41.66, 0, 20],
    'beside a centred short item' => ['<div id="f" style="display:flex;align-items:center;width:400px">text<div id="m" style="width:80px;height:10px"></div></div>', 24, 4, 18],
    'beside a flex-end short item' => ['<div id="f" style="display:flex;align-items:flex-end;width:400px">text<div id="m" style="width:80px;height:10px"></div></div>', 24, 8, 18],
    'beside a baseline-aligned short item' => ['<div id="f" style="display:flex;align-items:baseline;width:400px">text<div id="m" style="width:80px;height:10px"></div></div>', 24, 4, 18]
  }.each do |what, (body, x, y, height)|
    it "lays bare text out as an anonymous item #{what}" do
      expect_layout(body)
      rect = laid_out_rect(body)
      expect(rect.first(2)).to match([be_within(0.05).of(x), be_within(0.05).of(y)])
      expect(laid_out_rect(body, 'f')[3]).to eq(height)
    end
  end
  # …and a flex ITEM that is such a container is floored at what its content asks: its bare text is an anonymous item
  # (`boxItems`), so its automatic minimum is its ITEMS' contributions summed (§9.9.1). Avo's sortable table header (a
  # `flex: 1 1 0%` link holding a label and a sort icon, in a nowrap cell) is Chrome's 62 — the label and the icon, not
  # the label alone (42) nor the icon alone (20).
  it 'floors a flex item holding bare text at its items' do
    header = '<table style="border-spacing:0"><tr><th style="padding:0 12px;white-space:nowrap;font:16px sans-serif">' \
             '<div style="display:flex;width:100%%"><a id="m" style="flex:1 1 0%%;display:flex;font-size:12px">Is writer%s</a></div></th></tr></table>'
    icon = '<span style="margin-left:4px;width:16px;height:16px;display:inline-block"></span>'
    with_icon = format(header, icon)
    expect_layout(with_icon)
    expect(laid_out_rect(with_icon)[2]).to be_within(0.05).of(62)
    text_only = format(header, '')
    expect_layout(text_only)
    expect(laid_out_rect(text_only)[2]).to be_within(0.05).of(42)
    ['aa bb<div style="width:30px;height:5px"></div>cc dd ee', 'aa<br>bbbbbb cc', '<span style="width:16px;height:5px;display:inline-block"></span>lead text'].each do |kids|
      ['', 'text-indent:10px;', 'text-indent:10px each-line;', 'text-indent:-5px hanging;', 'white-space:pre;'].each do |style|
        expect_layout(%(<div style="display:flex;width:40px;font:14px monospace"><div style="flex:1 1 0%;display:flex;#{style}">#{kids}</div><div style="width:10px;height:5px"></div></div>))
      end
    end
    # …a `<wbr>` in the run is an opportunity INSIDE the anonymous item, no item of its own (Chrome: 48, `bbbbbb`)
    wbr = '<div style="display:flex;width:40px"><div id="m" style="flex:1 1 0%;display:flex">aaa<wbr>bbbbbb</div></div>'
    expect_layout(wbr)
    expect(laid_out_rect(wbr)[2]).to be_within(0.05).of(48)
    # …and text either side of an OUT-OF-FLOW child is two items, which it separates and is no part of (Chrome: 30.22,
    # `ab` and `cd` side by side).
    oof = '<div style="display:flex;width:20px"><div id="m" style="display:flex">ab<span style="position:absolute">oof</span>cd</div></div>'
    expect_layout(oof)
    expect(laid_out_rect(oof)[2]).to be_within(0.05).of(30.22)
    # …and under a white-space that does not wrap, an item's text is ONE unbreakable token, a wide character no
    # opportunity: `nowrap` CJK broken per character would be 16 wide, where Chrome says 127.53 (review rv51).
    body = '<div style="display:flex;width:400px"><div id="m" style="display:flex;flex:0 0 min-content;white-space:nowrap">日本語のテキスト</div></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[2]).to be_within(0.5).of(127.53)
  end
  # An item EXACTLY as wide as the room its line leaves stays on that line, to a LINE's tolerance: Discourse's
  # navigation bar (`width: calc(100% - 0px)` beside a zero-width clearfix `::before`, in a 368.56px wrapping row)
  # once wrapped on the last bit. The whitespace-only `display: table` pseudo is 0 wide, as in Chrome (it took an
  # EQUAL SHARE, 184, until 2026-09-30), so the section sits at Chrome's 10.72.
  it 'keeps an item exactly as wide as its line on it' do
    body = '<style>.c::before{display:table;content:" "}</style><div style="width:390px;padding:0 10.72px;box-sizing:border-box">' \
           '<div class="c" style="display:flex;flex-wrap:wrap"><section id="m" style="width:calc(100% - 0px);height:5px"></section></div></div>'
    expect_layout(body)
    rect = laid_out_rect(body)
    expect(rect[1]).to eq(0)
    expect(rect[0]).to be_within(0.05).of(10.72)
  end
  it 'matches a WRAPPING row where the line-height floor exceeds the stacked line (align-content shares the surplus)' do
    expect_layout('<div style="display:flex;flex-wrap:wrap;align-content:center;width:400px">text<div style="width:60px;height:8px"></div></div>')
  end
  # A flex item is BLOCKIFIED (§4): an inline / inline-block item lays out as a block-level flex item.
  it('matches an inline element as a flex item (blockified)') { expect_layout('<div style="display:flex;gap:10px;width:400px"><label>Save changes</label><div style="width:80px;height:20px"></div></div>') }
  it('matches an inline-block element as a flex item') { expect_layout('<div style="display:flex;gap:10px;width:400px"><span style="display:inline-block">a tag here</span><div style="width:80px;height:20px"></div></div>') }
  it('matches an auto-width inline flex item whose text sets its size') { expect_layout('<div style="display:flex;width:500px"><label>one two three four</label><div style="width:100px;height:20px"></div></div>') }
  it('matches an inline flex item with an explicit width and block content') { expect_layout('<div style="display:flex;gap:8px;width:400px"><span style="display:inline-block;width:120px"><div style="height:20px;margin:4px"></div></span><div style="width:80px;height:30px"></div></div>') }
  it('matches several inline items with justify-content') { expect_layout('<div style="display:flex;justify-content:space-between;width:500px"><label>alpha</label><label>beta</label><label>gamma</label></div>') }
  it('matches an AUTO-width inline-block item carrying block children') { expect_layout('<div style="display:flex;width:400px"><span style="display:inline-block"><div style="height:20px">aaa</div><div style="width:60px;height:30px"></div></span><div style="width:80px;height:20px"></div></div>') }
  it('matches an inline flex item alongside align-items:center') { expect_layout('<div style="display:flex;align-items:center;height:80px;width:400px"><label>centered label</label><div style="width:60px;height:40px"></div></div>') }

  # A replaced element is a LEAF (see native_layout_replaced_spec) — as an in-flow item and as an out-of-flow
  # (abspos) one — so these lay out rather than decline.
  it('matches a replaced (img) item') { expect_layout('<div style="display:flex;width:400px"><img src="x.png" style="width:80px;height:30px"><div style="width:80px;height:30px"></div></div>') }
  it('matches an absolute replaced (img) flex child') { expect_layout('<div style="position:relative;display:flex;width:400px;height:100px"><div style="width:80px;height:30px"></div><img src="x.png" style="position:absolute;top:0;left:0;width:40px;height:30px"></div>') }
  it('matches a position:sticky flex item') { expect_layout('<div style="display:flex;width:400px"><div style="position:sticky;top:0;width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>') }

  # A `position: relative` inset shifts the box and its subtree; native applies the shift in place(), so these
  # lay out rather than decline.
  it 'matches a relative flex container with an inset (shifts the whole subtree)' do
    expect_layout('<div style="display:flex;position:relative;top:20px;left:30px;width:400px"><div style="width:80px;height:30px"></div><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches a relative BLOCK with an inset (shifts the whole subtree)' do
    expect_layout('<div style="position:relative;top:15px;left:25px;width:400px"><div style="height:30px"></div></div>')
  end

  it 'matches a relative flex ITEM with an inset (moves the item, not its siblings)' do
    expect_layout('<div style="display:flex;gap:10px;width:400px"><div style="width:80px;height:30px;position:relative;top:8px;left:12px"></div><div style="width:80px;height:30px"></div></div>')
  end

  it 'matches a relative block whose relative child shifts under it' do
    expect_layout('<div style="position:relative;left:20px;width:300px"><div style="height:20px"></div><div style="position:relative;top:5px;left:10px;height:20px"></div></div>')
  end

  # A content-box flex item's min/max-height clamp its CONTENT box, so as BORDER-box figures they carry its edges:
  # a `max-height: 50px; padding: 10px` item is a 70px box, not 50 (review finding, grid Phase 3).
  it 'clamps a content-box item with vertical edges by its max/min-height as border-box figures' do
    expect_layout('<div style="display:flex;align-items:flex-start;width:400px"><div style="max-height:50px;padding:10px"><div style="height:100px"></div></div></div>')
    expect_layout('<div style="display:flex;align-items:flex-start;width:400px"><div style="min-height:50px;padding:10px"><div style="height:10px"></div></div></div>')
    expect_layout('<div style="display:flex;align-items:flex-start;width:400px"><div style="display:grid;grid-template-columns:50px;max-height:50px;padding:10px"><div style="height:100px"></div></div></div>')
  end

  # ── Native ROW sizing ─────────────────────────────────────────────────────────────────────────────────
  # The items' widths resolved by the native engine (layout.rs `flex_row_sizes`): flex base (basis / width /
  # content), the automatic minimum (min-content, zero when the item scrolls), declared min/max, line breaking on
  # hypothetical sizes, grow / shrink with freezing, the equal-share fallback for an item that measured nothing,
  # then stretch as an imposed height.
  describe 'native row sizing' do
    let(:row) { 'display:flex;width:400px' }

    it 'grows in proportion to flex-grow and shrinks declared widths to fit' do
      expect_layout(%(<div style="#{row}"><div style="flex:1">one</div><div style="flex:2">two words</div></div>))
      expect_layout(%(<div style="#{row}"><div style="width:300px">a</div><div style="width:300px">b</div></div>))
      expect_layout(%(<div style="#{row}"><div style="width:100px;flex-shrink:0">fixed</div><div style="width:500px">shrinks a lot of text</div></div>))
    end
    it 'bases an item on its content (max-content) and floors it at its min-content unless min-width says otherwise' do
      expect_layout(%(<div style="#{row}"><div>short</div><div>a somewhat longer text item here</div><div style="flex:1">grow</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1">verylongunbreakablewordthatoverflowsthecontainerwidth</div><div style="flex:1">short</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;min-width:0">verylongunbreakablewordthatoverflows</div><div style="flex:1">short</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;overflow-x:hidden">verylongunbreakablewordthatoverflowsthecontainerwidth</div><div style="flex:1">short</div></div>))
    end
    it 'clamps by min/max-width, freezing the clamped item and re-sharing what it gave up' do
      expect_layout(%(<div style="#{row}"><div style="flex:1;max-width:80px">capped</div><div style="flex:1">rest</div><div style="flex:1;min-width:200px">floor</div></div>))
    end
    it 'reads flex-basis as a content-box length (border-box per box-sizing), a percentage, and the intrinsic keywords' do
      expect_layout(%(<div style="#{row}"><div style="flex:0 0 100px;padding:0 10px">basis pad</div><div style="flex:0 0 100px;box-sizing:border-box;padding:0 10px">bb</div><div style="flex:1 1 0%">z</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex-basis:content;width:300px">content basis</div><div style="flex-basis:max-content">max</div><div style="flex-basis:min-content">min content basis</div><div style="flex-basis:fit-content">fit here</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;width:50%">pct</div><div style="flex:none;width:25%">quarter</div></div>))
    end
    it 'scales flex factors below one against the initial free space' do
      expect_layout(%(<div style="#{row}"><div style="flex:1 0.25 200px">quarter</div><div style="flex:1 0.25 200px">quarter</div><div style="width:100px">x</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:0.5">half grow</div></div>))
    end
    it 'breaks lines on the hypothetical sizes and stacks them by align-content' do
      expect_layout(%(<div style="#{row};flex-wrap:wrap;gap:10px"><div style="width:150px;height:10px"></div><div style="width:150px;height:20px"></div><div style="width:150px;height:30px"></div></div>))
      expect_layout(%(<div style="#{row};flex-wrap:wrap;gap:10px;align-content:center;height:200px"><div style="width:150px;height:10px"></div><div style="width:150px;height:20px"></div><div style="width:150px;height:30px"></div></div>))
      expect_layout(%(<div style="#{row};flex-wrap:wrap"><div style="flex:1 1 150px;height:10px"></div><div style="flex:1 1 150px;height:20px"></div><div style="flex:1 1 150px;height:30px"></div></div>))
      expect_layout(%(<div style="#{row};flex-wrap:wrap;height:150px;align-content:stretch"><div style="width:300px;height:10px"></div><div style="width:300px">stretchy</div></div>))
    end
    it 'stretches an auto-height item to its line as an imposed height, its own min/max-height still clamping' do
      expect_layout(%(<div style="#{row}"><div style="flex:1"><div style="height:10px"></div></div><div style="flex:1"><div style="height:30px"></div></div></div>))
      expect_layout(%(<div style="#{row};align-items:center"><div style="flex:1;height:10px"></div><div style="flex:1;height:30px"></div></div>))
      expect_layout(%(<div style="#{row};height:100px"><div style="flex:1"><div style="height:10px"></div></div><div style="flex:1;max-height:30px"><div style="height:50px"></div></div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;display:flex;align-items:center;min-height:50px"><div style="width:10px;height:10px"></div></div><div style="width:50px;height:80px">y</div></div>))
    end
    it 'gives an item that measured nothing, or whose content is all out of flow, its zero' do
      expect_layout(%(<div style="#{row}"><div style="flex:1"></div><div style="flex:1"><div></div></div><div style="width:50px">y</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1"><div style="position:absolute;width:30px;height:30px"></div></div><div style="width:50px">y</div></div>))
    end
    # A nested flex container's items are BLOCKIFIED for its content measure (CSS Flexbox §4): inline items do
    # not join into one word, inline-blocks are not atomics, and the container's own `white-space` pins nothing
    # (review finding).
    it 'measures a nested flex item\'s keyword basis and automatic minimum with its items blockified' do
      expect_layout('<div style="display:flex;width:100px"><div style="flex:1;display:flex"><span>aaaa</span><span>bbbb</span></div><div style="width:90px">y</div></div>')
      expect_layout('<div style="display:flex;width:100px"><div style="flex:1;display:flex;flex-basis:max-content"><span>aaaa</span> <span>bbbb</span></div><div style="width:90px">y</div></div>')
      expect_layout('<div style="display:flex;width:100px"><div style="flex:1;display:flex;flex-basis:content"><span style="display:inline-block">aaaa</span><span style="display:inline-block">bbbb</span></div><div style="width:90px">y</div></div>')
      expect_layout('<div style="display:flex;width:120px"><a style="display:flex;gap:8px"><span>Brand</span><span>tagline</span></a><div style="display:flex;gap:12px"><a>One</a><a>Two</a></div></div>')
      expect_layout('<div style="display:flex;width:100px"><div style="flex:1;display:flex;white-space:nowrap"><div style="white-space:normal">aa bb cc dd</div></div><div style="width:90px">y</div></div>')
    end
    it 'keeps margins, gaps, auto margins, order, reverse and relative offsets on the native path' do
      expect_layout(%(<div style="#{row}"><div style="flex:1;margin:5px 8px">m</div><div style="flex:1;margin-left:auto;width:50px">auto</div></div>))
      expect_layout(%(<div style="#{row};gap:20px"><div style="flex:1">a</div><div style="flex:1">b</div><div style="flex:1">c</div></div>))
      expect_layout(%(<div style="#{row}"><div style="order:2;flex:1">second</div><div style="order:1;width:50px">first</div></div>))
      expect_layout(%(<div style="#{row};flex-direction:row-reverse"><div style="flex:1">a</div><div style="width:50px">b</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;position:relative;top:3px">rel</div><div style="width:50px">y</div></div>))
      expect_layout(%(<div style="#{row}"><div style="flex:1;display:flex"><div style="flex:1">nested</div><div>x</div></div><div style="width:50px">y</div></div>))
    end
  end

  # ── Native COLUMN sizing ──────────────────────────────────────────────────────────────────────────────
  # The items' sizes resolved by the native engine (layout.rs `flex_column_sizes`, up to placement): the cross
  # (width) first — declared, stretched to the line, or shrink-to-fit — then each item's flex base (basis / declared height / its content height MEASURED at that
  # width, the declared height set aside), the automatic minimum, line breaking against a definite height or a
  # max-height cap, `align-content` growing the lines and re-stretching their items, and the heights shared
  # against the definite height, a min-height floor the items underrun, or a max-height cap they overrun.
  describe 'native column sizing' do
    let(:col) { 'display:flex;flex-direction:column;width:300px' }

    it 'measures content heights for the bases and shares a definite height by flex-grow' do
      expect_layout(%(<div style="#{col}"><div>one line</div><div>two lines of text that wrap around here in the column</div></div>))
      expect_layout(%(<div style="#{col};height:300px"><div style="flex:1">a</div><div style="flex:2">b</div></div>))
      expect_layout(%(<div style="#{col};height:200px;gap:10px"><div style="flex:1">a</div><div style="flex:1">b</div></div>))
    end
    it 'shrinks a declared-height item (its automatic minimum is its content, capped by the declaration)' do
      expect_layout(%(<div style="#{col};height:100px"><div style="flex:1">a</div><div style="height:200px">tall</div><div style="flex:1">c</div></div>))
      expect_layout(%(<div style="#{col};height:100px"><div style="flex:1"><p style="margin:0">a</p><p style="margin:0">b</p><p style="margin:0">c</p></div><div style="height:80px">tall</div></div>))
      expect_layout(%(<div style="#{col};height:100px"><div style="flex:1;min-height:0"><p style="margin:0">a</p><p style="margin:0">b</p><p style="margin:0">c</p></div><div style="height:80px">tall</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1"><div style="height:500px"></div></div><div style="height:30px">footer</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1;overflow-y:auto"><div style="height:500px"></div></div><div style="height:30px">footer</div></div>))
    end
    it 'divides a min-height floor the items underrun and a max-height cap they overrun' do
      expect_layout(%(<div style="#{col};min-height:200px"><div style="flex:1">a</div><div>b</div></div>))
      expect_layout(%(<div style="#{col};min-height:40px"><div style="height:20px"></div><div style="height:20px"></div><div style="height:20px"></div></div>))
      expect_layout(%(<div style="#{col};max-height:100px"><div style="height:200px;flex-shrink:1">shrinks</div></div>))
      expect_layout(%(<div style="#{col};max-height:100px"><div style="height:200px;min-height:150px">cannot</div></div>))
    end
    it 'sizes the cross axis: stretch fills, an aligned item shrinks to fit, declared / min / max widths clamp' do
      expect_layout(%(<div style="#{col};align-items:flex-start"><div>start aligned</div><div style="width:50px">fixed</div></div>))
      expect_layout(%(<div style="#{col};align-items:center"><div>centered text</div><div style="margin:0 auto">auto</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1;width:100px">declared width</div><div style="height:30px;width:400px">wide</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1;max-width:60px">capped width text</div><div style="height:30px;min-width:350px">min</div></div>))
    end
    it 'reads flex-basis as a length (content-box per box-sizing) or a percentage of the definite main size' do
      expect_layout(%(<div style="#{col}"><div style="flex:0 0 120px;padding:10px">basis pad</div><div style="flex:0 0 120px;box-sizing:border-box;padding:10px">bb</div><div style="flex-basis:50%">half</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex-basis:50%">half</div><div style="flex:1;max-height:30px"><div style="height:60px"></div></div><div style="flex:1;min-height:80px">min</div></div>))
      expect_layout(%(<div style="#{col}"><div style="flex:1 1 0;min-height:auto">zero basis text</div><div>b</div></div>))
    end
    it 'wraps against a definite height, sizes each line to its widest item, and re-stretches to the grown line' do
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap"><div style="height:60px;width:50px"></div><div style="height:60px;width:70px"></div><div style="height:60px;width:30px"></div></div>))
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap"><div style="height:60px">stretch me</div><div style="height:60px">and me too</div><div style="height:60px">x</div></div>))
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap;align-content:center"><div style="height:60px;width:50px"></div><div style="height:60px;width:70px"></div></div>))
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap;gap:5px 20px"><div style="height:60px;width:50px"></div><div style="height:60px;width:70px"></div><div style="height:60px;width:30px"></div></div>))
    end
    it 'keeps justify, reverse, auto margins, relative offsets, out-of-flow children and nesting on the native path' do
      expect_layout(%(<div style="#{col};height:200px;flex-direction:column-reverse"><div style="flex:1">a</div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col};height:200px;justify-content:center"><div style="height:30px">a</div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="margin-top:auto;height:30px">pushed down</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1;position:relative;left:10px">rel</div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1">a</div><div style="position:absolute;width:30px;height:30px"></div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1;display:flex;flex-direction:column"><div style="flex:1">nested col</div><div>x</div></div><div>b</div></div>))
      expect_layout(%(<div style="display:flex;width:400px"><div style="flex:1;display:flex;flex-direction:column"><div style="flex:1">col in row</div><div>x</div></div><div style="width:50px;height:120px"></div></div>))
    end
    # A descendant declaring a percentage: native resolves it (`with_percent_sizes`) against the box it is laying
    # the child out in, afresh on every measure — the item's provisional size while it measures it, its final one
    # when it lays it out.
    it 'sizes an item whose subtree declares a plain percentage natively' do
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div style="height:50%">pct</div></div><div style="flex:1 1 auto">plain</div></div>))
      expect_layout('<div style="display:flex;width:400px"><div><div style="height:150%">pct</div></div><div style="height:40px;width:50px"></div></div>')
      expect_layout(%(<div style="display:flex;width:400px"><div><div style="padding:0 10%">pct</div></div><div style="width:30px"></div></div>))
      expect_layout(%(<div style="#{col};width:400px"><div><div style="width:50%;min-height:20%">pct</div></div></div>))
      # …and one inside a LINEAR `calc()`: it travels as the pair `px + frac x basis` and native resolves it at the
      # basis it has, exactly as it does a plain one.
      # The ITEM's box is asserted beside the golden, and against CHROME, because a golden only says the layout
      # did not move: this increment put new arithmetic on the native side.
      calc_row = '<div style="display:flex;width:400px"><div><div id="m" style="height:calc(50% + 2px)">pct</div></div><div style="height:40px;width:50px"></div></div>'
      expect_layout(calc_row)
      expect(marked_box(calc_row)).to eq([19.546875, 22])   # Chrome 153
      calc_col = %(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div id="m" style="height:calc(50% + 2px)">pct</div></div><div style="flex:1 1 auto">plain</div></div>)
      expect_layout(calc_col)
      expect(marked_box(calc_col)).to eq([300, 52])         # Chrome 153
    end
    # …and one under a TABLE part — a VERTICAL table's cell here — and one in any math function: a `min()` / `max()` /
    # `clamp()` over lines, nested, crossing or inside a `calc()` sum, travels as a program since 2026-09-26. (An
    # OUT-OF-FLOW box's is placed against its containing block once every size is final.)
    # A LINEAR `calc()` is in the arm above; the figure that used to be cited here (`height: calc(50% + 2px)` in a
    # wrapping row, 55.5 against Chrome's 58) is now 22, Chrome's own.
    it 'sizes an item over a percentage under a table part or inside a math function' do
      route = %(<div style="#{col};flex-wrap:wrap;height:200px;font:16px monospace"><div style="align-self:flex-start">) +
              '<table style="writing-mode:vertical-rl"><tr><td style="min-width:40%">aa</td><td>bb</td></tr></table></div><div style="width:30px;height:20px"></div></div>'
      expect_layout(route)
      # …and a percentage beside a container length, the small viewport's where no container answers
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div style="height:calc(50% + 1cqh)">pct</div></div><div style="flex:1 1 auto">plain</div></div>))
      # …where a comparison inside a `calc()` sum — scaled and subtracted too — is native's as the rest are
      [%(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div style="min-height:calc(100% - 2 * min(25%, 40px))">pct</div></div><div style="flex:1 1 auto">plain</div></div>),
       '<div style="display:flex;width:400px"><div><div style="min-height:calc(min(50%, calc(10% + 40px), 80px) / 2 + 5px)">pct</div></div><div style="height:40px;width:50px"></div></div>'].each do |body|
        expect_layout(body)
      end
      # …where a comparison function over affine operands is native's: the size travels as its PROGRAM and native
      # evaluates it at whichever basis it measures at — two lines that cross beside a constant included. Chrome's
      # box for the row; the column is 60 here and 60.39 in Chrome, whose flexed item comes out ~1px taller around
      # the same min-height.
      row3 = '<div style="display:flex;width:400px"><div><div id="m" style="min-height:min(50%, calc(10% + 40px), 80px)">pct</div></div><div style="height:40px;width:50px"></div></div>'
      expect_layout(row3)
      expect(marked_box(row3)).to eq([19.546875, 20])   # Chrome
      col3 = %(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div id="m" style="min-height:max(10px, 50%, calc(40% + 20px))">pct</div></div><div style="flex:1 1 auto">plain</div></div>)
      expect_layout(col3)
      expect_shared_gap(marked_box(col3)[1], shared: 60, chrome: 60.390625, what: col3)
      row = '<div style="display:flex;width:400px"><div><div id="m" style="min-height:min(50%,80px)">pct</div></div><div style="height:40px;width:50px"></div></div>'
      expect_layout(row)
      expect(marked_box(row)).to eq([19.546875, 20])
      column = %(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div id="m" style="min-height:clamp(10px,50%,80px)">pct</div></div><div style="flex:1 1 auto">plain</div></div>)
      expect_layout(column)
      expect(marked_box(column)).to eq([300, 50])
      # …and one with a constant beside two percentage lines, where one line always wins: `max(10%, 5%, 1px)` is `10%`
      # floored at 1 — it took a line and DROPPED the constant once (a gap 0.5 wide where CSS says 1), and was declined
      # after that until the walk learned to drop the losing line instead. Two lines that CROSS beside a constant were
      # no clamp of one and declined until 2026-09-26, and one inside a `calc()` sum too; a program is all of them.
      # Chrome's figures.
      gap = '<div style="display:flex;column-gap:max(10%, 5%, 1px);width:5px"><div style="width:1px;height:10px"></div><div style="width:1px;height:10px"></div></div>'
      expect_layout(gap)
      expect(item_boxes(gap)[1][0]).to eq(2)   # Chrome
      crossing = gap.sub('max(10%, 5%, 1px)', 'max(10%, calc(5% + 3px), 1px)')
      expect_layout(crossing)
      expect(item_boxes(crossing)[1][0]).to be_within(0.01).of(4.125)   # Chrome: a 3.25 gap, both items shrunk
      in_calc = gap.sub('max(10%, 5%, 1px)', 'calc(max(10%, calc(5% + 3px), 1px) + 0px)')
      expect_layout(in_calc)
      expect(item_boxes(in_calc)[1][0]).to be_within(0.01).of(4.125)   # Chrome
      expect_layout('<div style="position:relative;display:flex;width:400px"><div><div style="position:absolute;height:50%;width:10px"></div>pct</div>' \
                    '<div style="height:40px;width:50px"></div></div>')
      # …and neither is a NON-linear one on it, nor any percentage UNDER it: the whole subtree is laid out there.
      # Chrome: the absolute box 30 x 10, and 100 x 18 around its child.
      [
        '<div style="position:relative;display:flex;flex-direction:column;width:400px"><div><div style="position:absolute;top:0;width:min(50%, 30px);height:10px"></div>pct</div>' \
        '<div style="height:40px;width:50px"></div></div>',
        '<div style="position:relative;display:flex;width:400px"><div><div style="position:absolute;top:0;width:100px"><div style="height:min(50%, 80px)">x</div></div>pct</div>' \
        '<div style="height:40px;width:50px"></div></div>'
      ].each do |body|
        expect_layout(body)
      end
    end

    # An atomic written through a `display: contents` wrapper inside a MIXED block, whose record hangs under the
    # anonymous group: the route is asked by BOX (`layoutParent`), where the flat-tree parent stopped at the wrapper
    # (119 against 102). Native hands the group's content the mixed block's own basis, not the group's auto height,
    # so its percentage HEIGHT resolves. Chrome's boxes.
    it 'sizes an item holding an atomic through `contents` in a mixed block natively' do
      {
        %(<div style="#{col};height:120px"><div style="flex:1"><div style="height:100%">lead<p>para</p><span style="display:contents"><span id="m" style="display:inline-block;width:20px;height:50%">a</span></span></div></div><div>z</div></div>) => [20, 51],
        %(<div style="#{col};height:120px"><div style="flex:1"><div style="height:100%"><p>para</p><b>b <span style="display:contents"><img id="m" style="width:12px;height:50%"></span></b></div></div><div>z</div></div>) => [12, 51]
      }.each do |body, size|
        expect_layout(body)
        expect(marked_box(body)).to eq(size)
      end
    end
    # …and an inline BOX's percentage EDGE, at any depth: it has no record, but its fractions ride the inline table and
    # native resolves them against the content width of the block laying the line out — the item's natural one when
    # it measures a wrapping column's item, its final one when it lays it out. Resolved against the FINAL width for
    # both, the item comes out 54 tall where Chrome says 36.
    it 'measures an item holding an inline box\'s percentage edge natively' do
      wrap = 'display:flex;flex-direction:column;flex-wrap:wrap;height:60px'
      [%(<div style="#{wrap}"><div>bold <i style="padding-left:20%">inl</i> tail words</div><div style="height:40px">z</div><div style="width:170px;height:30px"></div></div>),
       %(<div style="#{wrap}"><div><b>bold <i style="padding-left:20%">inl</i> tail</b> words</div><div style="height:40px">z</div><div style="width:170px;height:30px"></div></div>)].each do |body|
        expect_layout(body)
        expect(first_item_box(body)[3]).to eq(36)   # Chrome
      end
    end

    # …and an ATOMIC written inside an inline box hangs under the text block of the block around it, which is its
    # containing block too (an inline box is none), so where that block is the record's parent — not a mixed
    # block's anonymous group — its percentage travels as a fraction like a direct child's.
    # Chrome: the span is 50 tall in a 100px stretched row, 20 in the 40px line an auto one gets.
    it 'sizes an item holding an atomic whose percentage sits inside an inline box natively' do
      {
        '<div style="display:flex;width:400px;height:100px">' => 50,
        '<div style="display:flex;width:400px">'              => 20
      }.each do |open, h|
        body = %(#{open}<div><div style="height:100%">words <b>b <span id="m" style="display:inline-block;height:50%;width:20px"></span></b></div></div><div style="height:40px;width:50px"></div></div>)
        expect_layout(body)
        expect(laid_out_rect(body)[3]).to eq(h)
      end
    end

    # …and a GRID inside the item: a grid item's containing block is its GRID AREA — its TRACK across, its ROW
    # down — not the GRID's content box, and native resolves its percentages per track, so the fraction travels
    # and the item is sized natively.
    # The BASIS itself is the grid spec's business and is asserted there against Chrome
    # (`native_layout_grid_spec`, "resolves a grid item's percentages against its GRID AREA"); what these hold
    # is the flex layout around it.
    it 'sizes an item holding a grid whose own item declares a percentage natively' do
      expect_layout('<div style="display:flex;width:400px"><div><div style="display:grid;height:100%"><div style="height:50%">pct</div></div></div><div style="height:40px;width:50px"></div></div>')
      expect_layout(%(<div style="#{col};height:200px"><div style="flex:1 1 auto"><div style="display:grid;height:100%"><div style="height:50%">pct</div></div></div><div style="flex:1 1 auto">plain</div></div>))
      expect_layout('<div style="display:flex;width:400px"><div><div style="display:grid;grid-template-columns:100px 1fr"><div style="padding-left:50%">a</div><div>b</div></div></div><div style="height:40px;width:50px"></div></div>')
    end

    # Review findings: a base-measured item shrunk below its measure keeps its floor; a `wrap` column that never
    # breaks still shrinks its items to fit and places its line by align-content; a multi-line column stacks its
    # lines from their NATURAL crosses (a clamped stretch item does not shrink its line); a border-box container
    # is never shorter than its own edges.
    it 'floors a base-measured item at its measure when the line shrinks it' do
      expect_layout(%(<div style="#{col};height:50px"><div>a<br>b<br>c</div><div style="height:40px">b</div></div>))
      expect_layout(%(<div style="#{col};height:50px"><div style="flex-basis:content;height:70px">a<br>b<br>c</div></div>))
      expect_layout(%(<div style="#{col};height:50px"><div style="flex-shrink:1">a<br>b<br>c<br>d</div><div style="flex-shrink:1">a<br>b<br>c<br>d</div></div>))
      expect_layout(%(<div style="#{col};height:50px"><div style="flex:1 1 auto">a<br>b<br>c<br>d<br>e</div></div>))
    end
    it 'treats a wrap column as multi-line even when it never breaks (shrink-to-fit items, align-content placement)' do
      expect_layout(%(<div style="#{col};flex-wrap:wrap;align-content:center"><div>one</div><div>two</div></div>))
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap;align-content:center"><div>one</div></div>))
      expect_layout(%(<div style="#{col};flex-wrap:wrap;align-content:flex-end;min-height:100px"><div>one</div><div>two</div></div>))
    end
    it 'stacks a multi-line column\'s lines from their natural crosses and closes the last stretched line at the edge' do
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap;width:200px"><div style="height:60px;max-width:20px">text here</div><div style="height:60px">b</div><div style="height:60px">c</div></div>))
      expect_layout(%(<div style="#{col};height:100px;flex-wrap:wrap;width:200px"><div style="height:60px;width:20px"></div><div style="height:60px;width:20px"></div><div style="height:60px;width:20px"></div><div style="height:60px;width:20px"></div><div style="height:60px;width:20px"></div></div>))
    end
    it 'floors a flex-basis below a declared height at the item\'s content (the floor binds at the base, on any line)' do
      expect_layout(%(<div style="#{col};height:200px"><div style="flex-basis:20px;height:100px">a<br>b<br>c</div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col}"><div style="flex-basis:20px;height:100px">a<br>b<br>c</div><div style="height:30px">b</div></div>))
      expect_layout(%(<div style="#{col};flex-wrap:wrap;height:70px"><div style="flex-basis:20px;height:100px">a<br>b<br>c</div><div style="height:30px">b</div></div>))
    end
    # …and a WRAP column's STRETCHING item is measured at its shrink-to-fit width and then RE-STRETCHED, so the
    # BASIS of any percentage in its subtree moves between the measure and the final layout; each resolves against
    # the box it is laid out in at the time.
    it 'takes a wrap column\'s stretching item natively even when its subtree declares a percentage' do
      [%(<div style="#{col};flex-wrap:wrap"><div><div style="padding-top:50%">x</div></div></div>),
       %(<div style="#{col};flex-wrap:wrap"><div><div style="width:50%">some text words here to wrap</div></div><div>two</div></div>)].each do |body|
        expect_layout(body)
      end
      # …and the same container with the item NOT stretching was native before and stays native
      expect_layout(%(<div style="#{col};flex-wrap:wrap"><div style="align-self:flex-start"><div style="width:50%">some text words here to wrap</div></div><div>two</div></div>))
    end
    # …and a percentage MARGIN under such an item resolves against the width the box around it actually got — not
    # `cbW − its own edges` on the rule that a block fills its containing block, which a box in a vertical writing
    # mode, one sized by an intrinsic keyword and one under a min/max clamp do not. What each arm asserts is its
    # recorded GOLDEN, which is blind to an error it was recorded with, so the Chrome column belongs here too.
    # Measured 153, this shape, the mid box's width and the percentage margin it gives:
    #   (plain)  300 / 30      max-width:100px  100 / 10      min-width:600px       600 / 60
    #   fit-content 300 / 30   width:120px      120 / 12      width:50%             150 / 15
    #   min-inline-size:600px  600 / 60
    #   writing-mode:vertical-rl  Chrome 36 wide / margin 30.23; native 268.34 wide / margin 26.83 —
    #     here the BOX diverges too, and by more than the margin does, because this mid box holds TEXT and
    #     this engine lays none of it vertically. It is the one divergence this increment leaves standing,
    #     and `layout_margin_collapsing_spec`'s vertical arm
    #     is where it is written down — over a shape with no text, where the boxes agree at 80x200 and only
    #     the AXIS the percentage asks differs. The same rule, two different amounts of it.
    # (`fit-content` is 300 here and 80 in that spec, and that is the keyword doing exactly what it says: the
    # room on offer is NARROWER than max-content here — the text wants more than 300 — and WIDER there,
    # where the content is one 80px box in a 300px block.)
    {
      'a vertical writing mode' => 'writing-mode:vertical-rl',
      'a max-width clamp'       => 'max-width:100px',
      'a min-width clamp'       => 'min-width:600px',
      'an intrinsic keyword'    => 'width:fit-content',
      'a logical clamp'         => 'min-inline-size:600px',
      'a declared length'       => 'width:120px',
      'a declared percentage'   => 'width:50%',
      'a plain block'           => ''
    }.each do |name, mid|
      it "takes a wrap column's stretching item over a box sized by #{name}" do
        expect_layout(wrap_col_pct(mid, 'margin:10% 0'))
      end
    end
    # …and a percentage inside an ATOMIC inline (whose children's records hang under it, so native has their basis)
    # or on a table's CAPTION (which `measure_table` resolves).
    it 'sizes a wrap column natively over a percentage inside an inline-block or on a caption' do
      expect_layout(%(<div style="display:flex;flex-direction:column;width:300px;height:150px;flex-wrap:wrap"><div style="align-self:flex-start"><div style="display:inline-block"><div style="width:50%">some rather longer words here to measure</div></div></div><div style="width:30px;height:20px"></div></div>))
      expect_layout(%(<div style="display:flex;flex-direction:column;width:300px;height:150px;flex-wrap:wrap"><div style="align-self:flex-start"><div style="display:inline-block"><div style="min-height:50%;padding:0 10%">some rather longer words here to measure</div></div></div><div style="width:30px;height:20px"></div></div>))
      expect_layout('<div style="display:flex;width:300px"><table style="border-spacing:2px"><caption style="height:50%">a caption that wraps over several words here</caption><tr><td>a</td><td>bb cc</td></tr></table><div>y</div></div>')
    end
    # …and a table PART's percentage native resolves itself: a cell's `width` (its column's), `padding` (the table's,
    # `measure_table`), `height` (no basis) and a row's `height` (its minimum) — and its `min-width` / `max-width`,
    # which reach nothing.
    # …and a BLOCK inside a `display: inline` box, which native lays out as an atomic holding it: the block's record
    # hangs under that atomic, whose basis native has, `display: contents` between them or not.
    it 'sizes natively over a percentage on a block inside an inline box' do
      expect_layout('<div style="display:flex;width:300px;height:100px"><div><div style="height:100%">words <b>b <span style="display:contents"><div style="height:50%">blk</div></span></b></div></div><div style="width:30px;height:40px"></div></div>')
      expect_layout(%(<div style="#{col};height:120px"><div style="flex:1"><div style="height:100%">words <b>b <div style="padding-left:20%;width:50%">blk</div></b></div></div><div>z</div></div>))
    end
    it 'sizes a column natively over a table whose parts declare percentages native resolves' do
      ['width:40%', 'padding:0 10%', 'height:50%', 'min-width:30%', 'max-width:20%', 'width:calc(40% + 10px)'].each do |decl|
        expect_layout(%(<div style="#{col};height:200px;font:16px monospace"><table style="border-spacing:2px"><tr><td style="#{decl}">aa bb</td><td>cc</td></tr></table><div style="width:40px">y</div></div>))
      end
      expect_layout(%(<div style="#{col};height:200px;font:16px monospace"><table style="border-spacing:2px"><tr style="height:50%"><td>aa</td></tr><tr><td>bb</td></tr></table><div>y</div></div>))
      # (…a wrap column's stretched and shrink-to-fit items, a 80% table and a clamped padding among them — the review's)
      expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;width:300px;height:200px;font:16px monospace"><div><table style="width:80%"><tr><td style="padding:0 10%">aa bb cc</td><td>dd</td></tr></table></div><div style="width:30px;height:20px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;width:300px;height:200px;font:16px monospace"><div style="align-self:flex-start"><table><tr><td style="padding:0 clamp(2px, 8%, 20px)">aa bb</td><td>cc</td></tr></table></div><div style="width:30px;height:20px"></div></div>')
    end
    it 'floors a border-box flex container at its own border and padding' do
      expect_layout(%(<div style="#{col};box-sizing:border-box;height:5px;padding:10px"><div>x</div></div>))
      expect_layout('<div style="display:flex;width:400px;box-sizing:border-box;height:5px;padding:10px"><div>x</div></div>')
    end
  end

  # ── Native BASELINES ──────────────────────────────────────────────────────────────────────────────────
  # A baseline-aligned item hangs from its own first (or last) baseline, which native now reads from its
  # laid-out lines (`Box::first_baseline`): a text block's line top + ascent,
  # a block / grid / flex container's from its first in-flow child that has one (flex items in flex order,
  # reversed for a *-reverse direction), a scrolling item's clamped into its box, and the bottom margin edge
  # where no line is there to give one.
  describe 'native baselines' do
    let(:base) { 'display:flex;align-items:baseline;width:400px' }

    it 'aligns text items of different sizes on their first line baselines' do
      expect_layout(%(<div style="#{base}"><div>small text</div><div style="font-size:32px">BIG</div><div style="font-size:12px">tiny</div></div>))
      expect_layout(%(<div style="#{base}"><div style="line-height:40px">tall line</div><div style="font-size:32px;line-height:1">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div>text <b style="font-size:28px">bold big</b> more</div><div>x</div></div>))
      expect_layout(%(<div style="#{base}"><div style="white-space:pre">pre\nsecond</div><div style="font-size:32px">BIG</div></div>))
    end
    it 'takes a block item\'s baseline from its first in-flow child with a line, skipping empty blocks' do
      expect_layout(%(<div style="#{base}"><div><p style="margin:0">first para</p><p style="margin:0;font-size:24px">second</p></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div><div style="height:20px"></div><p style="margin:0">after empty block</p></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="position:relative"><p style="margin:0">a</p><div style="position:absolute;font-size:40px">abs</div></div><div style="font-size:32px">BIG</div></div>))
    end
    it 'synthesises the bottom margin edge for an item with no line, and counts a <br>\'s empty line' do
      expect_layout(%(<div style="#{base}"><div style="height:40px;width:40px"></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div><div></div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div><br>after br</div><div style="font-size:32px">BIG</div></div>))
    end
    it 'adds the item\'s top margin and edges, clamps a scrolling item\'s baseline into its box' do
      expect_layout(%(<div style="#{base}"><div style="padding:10px;border:2px solid;margin-top:7px">padded</div><div style="font-size:32px;margin-bottom:9px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="overflow:hidden;height:8px">clipped text</div><div style="font-size:32px">BIG</div></div>))
    end
    it 'aligns last baselines on the last line' do
      expect_layout('<div style="display:flex;align-items:last baseline;width:400px"><div>line one<br>line two<br>line three</div><div style="font-size:32px">BIG</div></div>')
      expect_layout(%(<div style="#{base}"><div>two lines of wrapping text in a narrow item here we go</div><div style="font-size:32px;width:250px">BIG</div></div>))
    end
    it 'reads a nested flex / grid container\'s baseline from its items in flex order, reversed for *-reverse' do
      expect_layout(%(<div style="#{base}"><div style="display:flex"><div style="font-size:24px">nested</div><div>row</div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="display:flex;flex-direction:row-reverse"><div style="font-size:24px">a</div><div>b</div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="display:flex;flex-direction:column"><div style="font-size:24px">col a</div><div>col b</div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="display:flex;flex-direction:column-reverse"><div style="font-size:24px">col a</div><div>col b</div></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base};direction:rtl"><div><div style="font-size:24px">rtl a</div></div><div style="font-size:32px">BIG</div></div>))
    end
    # A grid ITEM is measurable — native answers for it with the grid algorithm — so a grid baseline item
    # takes the NATIVE path, one holding a contiguous run of TEXT included: `gridItems` wraps the run in the
    # anonymous ITEM box CSS Grid §4 asks for, and the run's own BASELINE is what the line then hangs from
    # (`baselineCandidates` reads that list for a grid, not the raw children — measured, an `inline-grid`
    # around bare text put the marker beside it at y 18 where Chrome says 13).
    it 'matches a nested grid baseline item' do
      [
        '<div>g1</div><div style="font-size:24px">g2</div>',
        'g1<div style="font-size:24px">g2</div>'
      ].each do |items|
        expect_layout(%(<div style="#{base}"><div style="display:grid;grid-template-columns:1fr 1fr">#{items}</div><div style="font-size:32px">BIG</div></div>))
      end
    end
    # Review findings: a block holding both inline content and block
    # children reads whichever comes first / last DOWN THE FLOW; a `position: relative` child's offset moves the
    # box, not its baseline; a preserved newline's empty line is a line a baseline reads from; and the line's
    # baseline is the ascent the flow grew it to, not a second scan of what sits on it.
    it 'merges a block\'s own lines and its block children in flow order' do
      expect_layout('<div style="display:flex;align-items:last baseline;width:400px"><div>text<p style="margin:0">para</p></div><div style="font-size:32px">BIG</div></div>')
      expect_layout(%(<div style="#{base}"><div><p style="margin:0">para</p>text</div><div style="font-size:32px">BIG</div></div>))
    end
    it 'orders by flow, not by y: a negative margin does not make a later block come first' do
      expect_layout(%(<div style="#{base}"><div>text<p style="margin:-30px 0 0">para</p></div><div style="font-size:32px">BIG</div></div>))
      expect_layout('<div style="display:flex;align-items:last baseline;width:400px"><div><p style="margin:0 0 -30px">para</p>text</div><div style="font-size:32px">BIG</div></div>')
      expect_layout(%(<div style="#{base}"><div><p style="margin:0">para</p><p style="margin:-40px 0 0">up</p></div><div style="font-size:32px">BIG</div></div>))
    end
    it 'ignores a relative child\'s offset for the baseline' do
      expect_layout(%(<div style="#{base}"><div><p style="position:relative;top:10px;margin:0">a</p></div><div style="font-size:32px">BIG</div></div>))
    end
    it 'reads a baseline from the empty line a preserved newline leaves' do
      expect_layout(%(<div style="display:flex;align-items:last baseline;width:400px"><div style="white-space:pre">a\n\n</div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="white-space:pre">\n\na</div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="white-space:pre-line">\n\na</div><div style="font-size:32px">BIG</div></div>))
    end
    it 'takes the line\'s baseline from the ascent the flow used (an empty inline, an open edge, a <br> in a larger inline)' do
      expect_layout(%(<div style="#{base}"><div>a<span style="font-size:40px"></span>b</div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="width:120px">aaaa aaaa aaaa<span style="font-size:40px;padding-left:5px"> bbbbb</span></div><div style="font-size:32px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div><span style="font-size:40px"><br></span>text</div><div style="font-size:32px">BIG</div></div>))
      expect_layout('<div style="display:flex;align-items:last baseline;width:400px"><div>text<span style="font-size:40px"><br></span></div><div style="font-size:32px">BIG</div></div>')
    end
    it 'keeps wrapped and mixed-alignment rows native' do
      expect_layout(%(<div style="#{base};flex-wrap:wrap"><div style="width:300px">wrapped one</div><div style="font-size:32px;width:300px">BIG</div></div>))
      expect_layout(%(<div style="#{base}"><div style="align-self:flex-start;height:50px">start</div><div>base</div><div style="font-size:32px">BIG</div></div>))
    end
    # …and one holding a `vertical-align` shift or an atomic inline hangs by its own lines' baseline. Chrome puts the
    # plain item beside them at y 4.33 and 16.
    it 'sizes a baseline item holding a vertical-align or an atomic inline natively' do
      {
        %(<div style="#{base}"><div>text <sup>sup</sup> more</div><div id="m">x</div></div>)                                                    => 4.33,
        %(<div style="#{base}"><div>text <span style="display:inline-block;height:30px;width:10px"></span> more</div><div id="m">x</div></div>) => 16
      }.each do |body, y|
        expect_layout(body)
        expect(laid_out_rect(body)[1]).to be_within(0.01).of(y)
      end
    end
  end

  # A VERTICAL writing mode's flex container lays out along the axes `flexAxisPlan` already computes — a `row`
  # there runs down Y, which is the COLUMN routine — so it needs no geometry of its own.
  #
  # What is left to say there is the CROSS axis running backwards, which is the same rule a horizontal mode has
  # and not a vertical one of its own — and WHICH containers those are depends on the `direction` as much as on
  # the mode, so the table below is the statement of it rather than a sentence here.
  describe 'a vertical writing mode' do
    WRITING_MODES = %w[vertical-rl vertical-lr sideways-rl sideways-lr].freeze

    # WHICH WAY the cross axis runs, spelled OUT rather than recomputed: a spec that re-derives the rule
    # agrees with the implementation even when both are wrong. `+` runs from the near physical edge; `←` runs
    # back from the FAR one — an rtl COLUMN (cross = the inline axis), a `*-rl` mode's ROW (cross = a block
    # axis pointing left), a `sideways-lr` ROW (pointing up). Every one of them is placed natively; the table
    # is here because it is the input native mirrors within, and because which containers those are is a
    # question about the mode AND the direction together, never the mode alone.
    #
    #                         row  row-rev  column  column-rev
    VERTICAL_CROSS = {
      %w[vertical-rl ltr] => %w[←   ←        +       +],
      %w[vertical-rl rtl] => %w[←   ←        ←       ←],
      %w[vertical-lr ltr] => %w[+   +        +       +],
      %w[vertical-lr rtl] => %w[+   +        ←       ←],
      %w[sideways-rl ltr] => %w[←   ←        +       +],
      %w[sideways-rl rtl] => %w[←   ←        ←       ←],
      %w[sideways-lr ltr] => %w[+   +        ←       ←],
      %w[sideways-lr rtl] => %w[+   +        +       +]
    }.freeze
    FLEX_DIRECTIONS = %w[row row-reverse column column-reverse].freeze

    it 'places a row and a column in every vertical mode, whichever way the cross axis runs' do
      VERTICAL_CROSS.each do |(wm, dir), cells|
        FLEX_DIRECTIONS.each_with_index do |fd, i|
          %w[nowrap wrap wrap-reverse].each do |wrap|
            expect_layout(%(<div style="writing-mode:#{wm};direction:#{dir};display:flex;flex-direction:#{fd};flex-wrap:#{wrap};width:200px;height:150px"><div style="width:30px;height:20px"></div><div style="width:40px;height:50px"></div></div>))
          end
        end
      end
    end

    # …and the table is a GEOMETRY claim, not a description of a gate: `align-items: flex-start` follows the
    # cross AXIS, so it puts a lone item at the far physical edge exactly where the table says `←`. Reading it
    # off the laid-out page is what keeps the table honest — the golden example above holds whatever direction
    # it was recorded with, right or not.
    it 'starts the cross axis at the edge the table names' do
      VERTICAL_CROSS.each do |(wm, dir), cells|
        FLEX_DIRECTIONS.each_with_index do |fd, i|
          body = %(<div style="writing-mode:#{wm};direction:#{dir};display:flex;flex-direction:#{fd};align-items:flex-start;width:200px;height:150px"><div style="width:30px;height:20px"></div></div>)
          x, y, = first_item_box(body)
          # Every mode here is VERTICAL, so a row lays out along Y and its cross is X; a column the other way.
          at, far_edge = fd.start_with?('column') ? [y, 130] : [x, 170]
          expect(at).to eq(cells[i] == '←' ? far_edge : 0), "#{wm} #{dir} #{fd} (#{cells[i]}): #{[x, y].inspect}"
        end
      end
    end

    # `wrap-reverse` turns the cross axis round on top of whatever the flow already did, which is why the two
    # cannot be one flag: a `vertical-rl` ROW's cross runs backwards with no wrap keyword in sight, and
    # `wrap-reverse` there makes it FORWARD. Measured in Chrome over the whole table above: every cell
    # inverts. What follows the WRAP REVERSAL rather than the physical direction is the flow-relative
    # `start` / `end` pair, which the align-content example below is the statement of.
    it 'takes wrap-reverse and the flow apart' do
      shell = '<div style="writing-mode:vertical-rl;display:flex;align-items:flex-start;width:200px;height:150px'
      expect(first_item_box(%(#{shell}"><div style="width:30px;height:20px"></div></div>))[0]).to eq(170)
      expect(first_item_box(%(#{shell};flex-wrap:wrap-reverse"><div style="width:30px;height:20px"></div></div>))[0]).to eq(0)
    end

    # …and an OUT-OF-FLOW child, whose static position is measured ALONG the cross axis rather than flipped
    # onto it by `crossAlignPhysical` — so it is the one thing that needs the axis's physical direction as its
    # own input. Read off `direction` alone, it is wrong for a `vertical-rl` row, whose cross runs right→left
    # with no `rtl` in sight: the box lands the whole cross free space away (x=0 against 170).
    it 'places an out-of-flow child against the cross axis it actually has' do
      VERTICAL_CROSS.each do |(wm, dir), cells|
        ['', 'align-self:center', 'align-self:flex-end'].each do |a|
          FLEX_DIRECTIONS.each_with_index do |fd, i|
            next if cells[i] == '-'

            expect_layout(%(<div style="writing-mode:#{wm};direction:#{dir};display:flex;flex-direction:#{fd};position:relative;width:200px;height:150px"><div style="position:absolute;#{a};width:30px;height:20px"></div><div style="width:10px;height:10px"></div></div>))
          end
        end
      end
    end

    # A cross-axis auto margin is PHYSICAL on both sides — it splits the room left inside the item's own line,
    # which has no direction — so what the walk owes native is the physical near/far pair and not the axis's.
    # Naming the axis-start side made `margin-left: auto` on a right-to-left cross read as the trailing one.
    it 'splits a cross auto margin on the physical sides, whichever way the axis runs' do
      VERTICAL_CROSS.each do |(wm, dir), cells|
        FLEX_DIRECTIONS.each_with_index do |fd, i|
          shell = %(<div style="writing-mode:#{wm};direction:#{dir};display:flex;flex-direction:#{fd};width:200px;height:150px">)
          ['margin-left:auto', 'margin-right:auto', 'margin-top:auto', 'margin-bottom:auto', 'margin:auto'].each do |m|
            expect_layout(%(#{shell}<div style="#{m};width:30px;height:20px"></div></div>))
          end
        end
      end
    end

    it 'distributes and aligns in a vertical mode' do
      WRITING_MODES.each do |wm|
        %w[flex-start center space-between space-around flex-end].each do |j|
          expect_layout(%(<div style="writing-mode:#{wm};display:flex;justify-content:#{j};gap:8px;width:200px;height:150px"><div style="width:80px;height:20px"></div><div style="width:80px;height:20px"></div></div>))
        end
        %w[flex-start center stretch flex-end].each do |a|
          expect_layout(%(<div style="writing-mode:#{wm};display:flex;align-items:#{a};width:200px;height:150px"><div style="width:30px;height:20px"></div><div>ab</div></div>))
        end
      end
    end

    # …and by its items' baselines, which lie across a vertical row as they do a horizontal one: from the side its blocks
    # start at, or end at for `last baseline`.
    it 'aligns the items of a vertical row by their baselines' do
      ['baseline', 'first baseline', 'last baseline'].each do |a|
        WRITING_MODES.each do |wm|
          expect_layout(%(<div style="writing-mode:#{wm};display:flex;align-items:#{a};width:200px;height:150px"><div style="font-size:24px">Ag</div><div>x</div></div>))
          expect_layout(%(<div style="writing-mode:#{wm};display:flex;width:200px;height:150px"><div style="align-self:#{a}"><div style="height:30px">a</div><div>b</div></div><div style="align-self:#{a}">y</div></div>))
          expect_layout(%(<div style="writing-mode:#{wm};display:flex;flex-direction:row-reverse;width:150px;height:150px"><div style="align-self:#{a};width:30px;height:20px"></div><div style="align-self:#{a};width:20px;height:40px"></div></div>))
        end
        # …a horizontal one
        expect_layout(%(<div style="display:flex;align-items:#{a};width:200px"><div style="font-size:24px">Ag</div><div>x</div></div>))
      end
    end

    # `align-content` is the other reader of the reversed cross, and its three steps each see a different
    # keyword: a DISTRIBUTION with no free space falls back to its own alignment first (`space-between` to
    # `flex-start`, which follows the axis; `space-around` / `-evenly` to safe centre, which is flow `start`
    # and does not), the flow-relative pair resolves onto the axis second, and only the result is mirrored.
    it 'stacks lines by align-content in every vertical mode, overflowing or not' do
      %w[flex-start flex-end start end center space-between space-around space-evenly stretch].each do |ac|
        WRITING_MODES.each do |wm|
          %w[ltr rtl].each do |dir|
            %w[wrap wrap-reverse].each do |wrap|
              shell = %(<div style="writing-mode:#{wm};direction:#{dir};display:flex;flex-wrap:#{wrap};align-content:#{ac};width:100px;height:90px">)
              expect_layout(%(#{shell}<div style="width:60px;height:20px"></div><div style="width:60px;height:20px"></div><div style="width:60px;height:20px"></div></div>))
              # …and the same lines OVERFLOWING their container, which is where the two fallbacks part
              expect_layout(%(#{shell}<div style="width:60px;height:40px"></div><div style="width:60px;height:40px"></div><div style="width:60px;height:40px"></div></div>))
            end
          end
        end
      end
    end
  end

  # Whether a flex container's height is its CONTENT's (`item_auto_height`) is said only where it is measured at
  # auto; everywhere else the declaration says it, and native clears it where it imposes one. A vertical-mode
  # container with a DECLARED height that took the flag recomputed its cross from its content (4800 of the vflex
  # sweep's shapes).
  describe 'the auto-height flag' do
    it 'takes a declared height at its word' do
      items = '<div style="width:30px;height:20px"></div><div style="width:40px;height:50px"></div>'
      [
        %(<div style="writing-mode:vertical-rl;display:flex;align-items:flex-end;width:60px;height:60px;align-content:center">#{items}</div>),
        %(<div style="display:flex;flex-wrap:wrap;align-content:space-between;width:60px;height:120px">#{items}</div>),
        %(<div style="display:flex;min-height:90px;align-items:center">#{items}</div>),
        %(<div style="display:flex;height:40px"><div style="display:flex;align-items:flex-end">#{items}</div></div>)
      ].each do |body|
        expect_layout(body)
      end
    end
  end

  # A percentage FLEX-BASIS (and `flex: 1`, whose basis is 0%) and percentage GAPS go to native unresolved and are
  # resolved against the sizes it lays the container out at: a row's content width, a column's definite main size
  # or its min-height floor, the definite content height across a row — without them a wrapping column of `flex: 1`
  # items lost its basis (1280 of the colwrap sweep's shapes).
  describe 'percentage bases and gaps' do
    # A `calc()` GAP was a silent ZERO: `lengthOrFraction` knew a bare length and a bare percentage and nothing
    # else — `lengthPx`'s three regexes match no `calc(` at all — so `gap: calc(…)` fell through to `GAP_NONE` and
    # the row packed its items edge to edge. A golden recorded with that zero holds it, which is why these assert
    # CHROME's number.
    # The `1rem` spelling was broken TOO and is no control: the hole was `lengthPx`'s, not the percentage's.
    # `10%` is the control — its own arm was always there.
    it 'opens a calc() gap, percentage or not' do
      {
        'calc(10% + 2px)'  => 92,     # 50 + (40 + 2)
        'calc(1rem + 2px)' => 68,     # 50 + 18
        '10%'              => 90
      }.each do |gap, chrome_x|
        body = %(<div style="display:flex;width:400px;gap:#{gap}"><div style="width:50px;height:10px"></div>) +
               %(<div id="m" style="width:50px;height:10px"></div></div>)
        expect_layout(body)
        x = marked_box_x(body)
        expect(x).to be_within(0.01).of(chrome_x), "gap:#{gap}: #m at #{x}, Chrome #{chrome_x}"
      end
      # …and the GRID's own gap, which reads the same `gapSpec`.
      grid = '<div style="display:grid;width:400px;grid-template-columns:50px 50px;gap:calc(10% + 2px)">' \
             '<div style="height:10px"></div><div id="m" style="height:10px"></div></div>'
      expect_layout(grid)
      expect(marked_box_x(grid)).to be_within(0.01).of(92)
    end
    # …and a COMPARISON function over ONE affine operand with constant bounds is `clamp(lo, px + frac x basis,
    # hi)` — a form the record carries (the bounds beside the pair) and native evaluates, so it takes the
    # native path like the rest. It was a silent ZERO before, and a decline for one build in between.
    # FLEX and GRID both, because the grid's gaps travel a path of their own: wiring only the flex pair once left
    # the grid 20px out.
    it 'evaluates a min() / clamp() gap natively, flex and grid' do
      {
        'min(10%, 20px)'        => 70,
        'clamp(5px, 10%, 12px)' => 62
      }.each do |gap, chrome_x|
        [%(<div style="display:flex;width:400px;gap:#{gap}"><div style="width:50px;height:10px"></div>) +
           %(<div id="m" style="width:50px;height:10px"></div></div>),
         %(<div style="display:grid;width:400px;grid-template-columns:50px 50px;gap:#{gap}">) +
           %(<div style="height:10px"></div><div id="m" style="height:10px"></div></div>)].each do |body|
          expect_layout(body)
          x = marked_box_x(body)
          expect(x).to be_within(0.01).of(chrome_x), "gap:#{gap}: #m at #{x}, Chrome #{chrome_x}"
        end
      end
    end
    # …and a gap capped by ANOTHER LINE goes native too, because the bounds are affine as well: `min(10%, 20%)`
    # is `10%` held under `20%`. It was the case that forced the generalisation — a bound that is a constant
    # covers `min(10%, 20px)` and nothing more, and the form left over was a silent ZERO (a 400px row packed edge
    # to edge) and then a decline.
    it 'evaluates a gap capped by another percentage natively' do
      body = '<div style="display:flex;width:400px;gap:min(10%, 20%)"><div style="width:50px;height:10px"></div>' \
             '<div id="m" style="width:50px;height:10px"></div></div>'
      expect_layout(body)
      expect(marked_box_x(body)).to be_within(0.01).of(90)   # Chrome 153: a 40px gap
    end
    # A gap whose BOUND is the percentage and whose value is not — `max(10px, 30%)`, the length floored at a line —
    # is asked at the basis too: passed it only where the value has a fraction, the floor resolves at 0 and the gap
    # opens 10 where Chrome opens 30% of the row.
    # A baseline item's ascent is its margin box's, on the basis its percentage margins resolve against — read at
    # none, a `margin-top: 10%` item loses its margin from the ascent it hangs by, 55 where Chrome says 40.
    # A STRETCHED row item's size is definite (§9.8), so a percentage height under it resolves against it even where
    # the stretch comes to the height the item measured — laid out again only where the two differed, a
    # `height: 10%` child stayed 0 (Chrome 2.19, overflowing the 22px item). Native reached 2.2 only where a `vw`
    # margin rounded the room 4e-15 off the measure. The row twin of 2c7fd42c's column rule; Chrome's figures.
    it 'resolves a percentage height against a stretched row item that came to its own height' do
      [
        '<div style="display:flex;width:300px;font:16px monospace"><div>aa bb cc dd<div id="m" style="height:10%"></div></div><div>z</div></div>',
        '<div style="display:flex;width:300px;font:16px monospace"><div><p style="margin:0">aa bb</p><div id="m" style="height:10%"></div></div><div>z</div></div>',
        '<div style="display:flex;width:300px;font:16px monospace"><div style="margin:max(2vw, 5%) 0">aa bb cc dd<div id="m" style="height:min(10%, 20%, 30px)"></div></div><div>z</div></div>'
      ].each do |body|
        expect_layout(body)
        expect(marked_box(body)[1]).to be_within(0.02).of(2.188), body   # Chrome
      end
    end
    # A `flex-basis: content` item's base is its CONTENT, its declared height set aside — so where it flexes to exactly
    # that it is laid out at auto, and a percentage height under it resolves to nothing. Native imposed the declared
    # height's claim anyway and gave the `50%` child 25 (the WPT's `flex-basis-content-percentage-height`, Chrome 0);
    # an `auto` basis keeps the declared height definite (Chrome 100 for `height: 100%` in a `height: 100px` item).
    it 'lays a flex-basis: content column item that came to its content out at auto' do
      {
        '<div style="display:flex;flex-direction:column"><div style="flex:1 1 content;height:200px;min-height:0"><div style="height:50px;width:50px"></div><div id="m" style="height:50%;width:50px"></div></div></div>' => 0,
        '<div style="display:flex;flex-direction:column"><div style="flex:1 1 content;height:100px;min-height:0"><div id="m" style="height:100%;width:50px"></div></div></div>' => 0,
        '<div style="display:flex;flex-direction:column"><div style="flex:1 1 auto;height:100px;min-height:0"><div id="m" style="height:100%;width:50px"></div></div></div>' => 100
      }.each do |body, h|
        expect_layout(body)
        expect(marked_box(body)[1]).to eq(h), body   # Chrome
      end
    end
    it 'hangs a baseline item by the ascent of its percentage-margined box' do
      body = '<div id="c" style="display:flex;align-items:baseline;width:400px;height:200px;font:16px monospace">' \
             '<div style="margin-top:10%">a<table style="display:inline-table"><colgroup><col style="width:20px"></colgroup></table></div><div style="font-size:30px">b</div></div>'
      expect_layout(body)
      expect(first_item_box(body)[1]).to eq(40)   # Chrome
    end
    # A gap is never NEGATIVE — CSS clamps a math function to the property's range, and Chrome opens nothing:
    # `calc(20px - min(50%, 300px))` in a 300px row is 0, not -130, and so is one in an intrinsic measure (a float's
    # flex), flex and grid alike. Chrome's figures.
    it 'floors a negative gap at zero' do
      {
        '<div style="font:16px monospace"><div style="display:flex;float:left;column-gap:calc(23% - 19px)"><div>a</div><div id="m" style="width:5px;height:5px"></div></div></div>' => 9.609375,
        '<div style="font:16px monospace;width:300px"><div style="display:flex;column-gap:calc(20px - min(50%, 300px))"><div>a</div><div id="m" style="width:5px;height:5px"></div></div></div>' => 9.609375,
        '<div style="font:16px monospace;width:300px"><div style="display:grid;grid-template-columns:auto auto;column-gap:calc(20px - 50%)"><div>a</div><div id="m" style="width:5px;height:5px"></div></div></div>' => 152.3
      }.each do |body, x|
        expect_layout(body)
        expect(marked_box_x(body)).to be_within(0.02).of(x), body
      end
    end
    it 'resolves a gap whose bound is the percentage against the basis' do
      ['display:flex', 'display:grid;grid-template-columns:auto 1fr'].each do |disp|
        body = %(<div style="#{disp};width:400px;column-gap:max(10px, 30%)"><div style="width:50px;height:10px"></div>) +
               %(<div id="m" style="width:50px;height:10px"></div></div>)
        expect_layout(body)
        expect(marked_box_x(body)).to be_within(0.01).of(170), disp   # Chrome
      end
    end
    # A min/max-height that is a comparison function is its PROGRAM's figure — resolved as the bare pair,
    # `min(calc(200px - 50%), 60px)` in a 120px column floored the item at 140, where Chrome says 60.
    it 'resolves an item\'s comparison-function min-height by its program' do
      body = '<div id="c" style="display:flex;flex-direction:column;height:120px"><div style="min-height:min(calc(200px - 50%), 60px)">' \
             'a<div style="max-width:30%"></div></div></div>'
      expect_layout(body)
      expect(first_item_box(body)[3]).to eq(60)   # Chrome
    end
    # A size resolved as a comparison function (a program native evaluates) is never below zero, and a NEGATIVE
    # maximum is a maximum of zero, not none. `min(10%, calc(20% - 100px), calc(100% - 400px))` is -100 in 300px:
    # unfloored, it gives a 2px-bordered box a border box of 0, and read as none, it leaves a
    # `max-width: calc(10% - 100px)` item at its 12px of content. Chrome: 4, both.
    it 'floors a negative size at zero' do
      block = '<div id="c" style="width:300px"><div style="width:min(10%, calc(20% - 100px), calc(100% - 400px));border:2px solid">x</div></div>'
      expect_layout(block)
      expect(first_item_box(block)[2]).to eq(4)   # Chrome
      ['max-width:calc(10% - 100px)', 'max-width:min(10%, calc(20% - 100px), calc(100% - 400px))'].each do |max|
        item = %(<div id="c" style="width:300px;display:flex"><div style="#{max};border:2px solid">x</div></div>)
        expect_layout(item)
        expect(first_item_box(item)[2]).to eq(4), max   # Chrome
      end
    end
    # …and a DECLARED `normal` longhand is a gap of none, which stops at the longhand instead of falling
    # through to the shorthand: `gap: 20px; column-gap: normal` opened 20px where Chrome opens nothing.
    it 'lets a normal longhand cancel the shorthand gap' do
      ['display:flex', 'display:grid;grid-template-columns:50px 50px'].each do |disp|
        body = %(<div style="#{disp};width:400px;gap:20px;column-gap:normal"><div style="width:50px;height:10px"></div>) +
               %(<div id="m" style="width:50px;height:10px"></div></div>)
        expect_layout(body)
        expect(marked_box_x(body)).to eq(50), disp
      end
    end

    it 'resolves them against native\'s own sizes' do
      items = '<div style="flex:1;width:40px;height:30px">a</div><div style="flex-basis:30%;width:60px;height:20px"></div><div style="width:50px;height:25px"></div>'
      ['flex-direction:column;flex-wrap:wrap;height:60px;width:200px', 'flex-direction:column;min-height:90px;gap:10%;width:200px',
       'flex-direction:row;gap:5px 12%;width:300px;height:120px', 'flex-direction:row;flex-wrap:wrap;row-gap:15%;width:120px;height:200px;max-height:100px',
       'flex-direction:column;row-gap:20%;width:200px'].each do |container|
        body = %(<div style="display:flex;#{container}">#{items}</div>)
        expect_layout(body)
      end
    end
    # …where an auto-height out-of-flow container's height is not definite when its percentages resolve (its row
    # gap is nothing and a percentage basis auto there); and a basis that is a percentage only after `inherit`
    # resolves is still one.
    # A container whose own padding is a percentage NATIVE resolves hands a `calc()` basis its main size less that
    # padding — the padding as resolved, not the length part the record carries.
    it 'resolves a calc() basis against the container less its resolved padding' do
      expect_layout('<div style="width:400px;height:300px"><div style="display:flex;flex-direction:column;padding:5% 0;height:50%"><div style="flex-basis:calc(20% + 5px)">a</div></div></div>')
    end
    # …and resolves a LINEAR `calc()` basis itself, the constant term riding beside the fraction — and a COMPARISON
    # one as its program. Chrome: 70 wide in
    # a 300px row, 50 tall in a 200px column; 90 for `max(30%, 10px)` and for three operands whose lines cross, 30 tall
    # for a `clamp()` in the column.
    it 'resolves a linear calc() basis natively' do
      {
        '<div style="display:flex;width:300px"><div id="m" style="flex-basis:calc(20% + 10px);flex-shrink:0">a</div><div>b</div></div>'                                      => [2, 70],
        '<div style="display:flex;flex-direction:column;width:300px;height:200px"><div id="m" style="flex-basis:calc(20% + 10px);flex-shrink:0">a</div><div>b</div></div>' => [3, 50],
        '<div style="display:flex;width:300px"><div id="m" style="flex-basis:max(30%, 10px);flex-shrink:0">a</div><div>b</div></div>'                                        => [2, 90],
        '<div style="display:flex;width:300px"><div id="m" style="flex-basis:min(40%, calc(20% + 30px), 100px);flex-shrink:0">a</div><div>b</div></div>'                      => [2, 90],
        '<div style="display:flex;flex-direction:column;width:300px;height:200px"><div id="m" style="flex-basis:clamp(10px, 20%, 30px);flex-shrink:0">a</div><div>b</div></div>' => [3, 30]
      }.each do |body, (index, size)|
        expect_layout(body)
        expect(laid_out_rect(body)[index]).to eq(size)
      end
    end
    # …and one that comes to less than nothing is nothing.
    it 'takes a negative percentage basis as zero' do
      body = '<div style="display:flex;width:300px"><div id="m" style="flex-basis:calc(10% - 100px);flex-grow:1;min-width:0">a</div>' \
             '<div style="flex:none;width:30px"></div><div style="flex:1 1 0px;min-width:0">b</div></div>'
      expect_layout(body)
      expect(laid_out_rect(body)[2]).to eq(135)
    end
    # …and a column with only a `min-height` has no definite main size for one to be of.
    it 'resolves a percentage basis of a column that has only a min-height as its content' do
      body = '<div style="display:flex;flex-direction:column;width:200px;min-height:150px"><div id="m" style="flex-basis:20%">a</div></div>'
      expect_layout(body)
      expect(laid_out_rect(body)[3]).to eq(18)
    end
    # …and a column stretched to its GRID row is definite for one, as Chrome's is.
    it 'resolves a percentage basis against the grid row a column is stretched to' do
      body = '<div style="display:grid;grid-template-rows:100px;width:200px"><div style="display:flex;flex-direction:column">' \
             '<div id="m" style="flex-basis:80%">a</div></div></div>'
      expect_layout(body)
      expect(laid_out_rect(body)[3]).to eq(80)
    end
    it 'keeps an out-of-flow container\'s auto height indefinite, and a percentage inherited' do
      two = '<div style="width:300px;height:20px"></div><div style="width:300px;height:20px"></div>'
      expect_layout(%(<div style="position:relative;padding:5%;width:400px;height:400px"><div style="position:absolute;display:flex;flex-wrap:wrap;row-gap:20%;width:300px">#{two}</div></div>))
      expect_layout(%(<div style="position:relative;padding:5%;width:400px;height:400px"><div style="position:absolute;display:flex;flex-direction:column;width:300px"><div style="flex-basis:50%;height:20px"></div><div style="height:20px"></div></div></div>))
      expect_layout('<div style="display:flex;width:400px;flex-basis:50%"><div style="flex-basis:inherit;flex-grow:0">x</div><div>y</div></div>')
      # …while a percentage inside a math function is not a fraction of the main size (500 would be; this is 300)
      expect_layout('<div style="display:flex;width:1000px"><div style="flex-basis:min(50%, 300px);flex-shrink:0">x</div><div>y</div></div>')
    end
  end

  # A FLEXED item's size is definite (css-flexbox §9.8), so a percentage height inside it resolves against that size.
  # Reusing the item's measuring layout — where the same percentage read an indefinite basis as nothing — whenever
  # the flexed size comes to the same number is right only where a `position: fixed` descendant happens to refuse
  # the reuse (the second shape). Native lays such an item out again, and gives Chrome's boxes.
  it 'resolves a percentage height inside a flexed column item against its flexed size' do
    img = '<span id="m" style="display:inline-block;width:5px;height:40%"></span>'
    [%(<div style="display:flex;flex-direction:column;height:180px"><div>t#{img}<div>b</div></div></div>),
     %(<div style="display:flex;flex-direction:column;height:180px"><div>t#{img}<div>b</div><i style="position:fixed"></i></div></div>)].each do |body|
      expect_layout(body)
      expect(marked_box(body)).to eq([5, 14.4])   # Chrome 14.39
    end
    body = '<div style="display:flex;flex-direction:column;height:300px"><div><div id="m" style="height:50%">x</div></div></div>'
    expect_layout(body)
    expect(marked_box(body)[1]).to eq(9)          # Chrome
    body = '<span style="display:inline-flex;flex-direction:column;height:50px;justify-content:flex-end;width:80px">' \
           '<div><div id="m" style="position:relative;top:10%;height:10%">bb bb bb bb cc</div></div></span>'
    expect_layout(body)
    expect(marked_box(body)[1]).to be_within(0.05).of(3.59)   # Chrome
  end

  # Flex items whose content a walk once refused to size: an inline-block holding a `-webkit-sticky` box or an orphan
  # `display: table-row`, in a row and in a column, and a column-only `inline-table` under a baseline-aligned grid item
  # and in a table cell.
  it 'sizes a flex item whose content a walk once refused' do
    columns = '<div>a<table style="display:inline-table"><colgroup><col style="width:30px"></colgroup></table></div>'
    [
      '<span style="display:inline-block"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</span>',
      '<span style="display:inline-block"><div style="display:table-row"><span>aa bb</span></div></span>',
      '<span style="display:inline-block">ok</span>'
    ].each do |atomic|
      expect_layout(%(<div style="display:flex;width:300px"><div>a #{atomic}</div><div style="flex:1">x</div></div>))
      expect_layout(%(<div style="display:flex;flex-direction:column;width:300px;height:200px"><div>a #{atomic}</div><div>x</div></div>))
    end
    expect_layout(%(<div style="width:400px">#{columns}</div>))
    expect_layout(
      %(<div style="display:flex;align-items:baseline;width:400px"><div style="display:grid;grid-template-columns:1fr min-content"><div>g1</div><div>#{columns}</div></div>) +
        '<div style="font-size:32px">BIG</div></div>'
    )
    expect_layout(
      '<table style="font:16px monospace"><tr><td><div style="display:flex"><div>x<table style="display:inline-table"><colgroup><col style="width:20px"></colgroup></table></div></div>' \
      '<span style="display:inline-block"><div style="display:table-row">aa bb</div></span></td></tr></table>'
    )
  end

  # A line's items are as wide as they ask to be with no height of their own: the one a stretch gives them, and a
  # percentage of it through a ratio, comes after.
  it 'asks an item for its width before its line has a height' do
    expect_boxes(
      '<div style="display:flex;justify-content:space-between"><div><a style="display:flex"><span class="m" style="flex:1"><canvas class="m" width="20" height="10" style="height:100%;vertical-align:top"></canvas></span><b class="m">Brand</b></a></div><div>menu</div></div>' =>
        [[0, 0, 20, 22], [0, 0, 44, 22], [20, 0, 48, 22]],
      '<div style="display:flex;justify-content:space-between"><div><a style="display:flex"><span class="m" style="flex:1"><canvas class="m" width="20" height="10" style="min-height:100%;vertical-align:top"></canvas></span><b class="m">Brand</b></a></div><div>menu</div></div>' =>
        [[0, 0, 20, 22], [0, 0, 44, 22], [20, 0, 48, 22]],
      '<div style="display:inline-flex"><div><div style="display:flex"><div class="m" style="flex:1"><div class="m" style="height:100%;aspect-ratio:2"></div></div><b class="m">Brand</b></div></div></div>' =>
        [[0, 0, 0, 22], [0, 0, 44, 22], [0, 0, 48, 22]]
    )
  end

  # What finds no height while a box is measured has one once the box is stretched to its line or its area, though that be
  # the height it came to without (CSS Flexbox §9.8): a gap's percentage, and the width a ratio makes of an item. Chrome's
  # and Firefox's figures.
  it 'lays a stretched box out again where a gap or a ratio in it had no height to be of' do
    expect_boxes(
      '<div style="display:grid"><div class="m" style="display:flex;flex-direction:column;gap:50%">a<div class="m"></div></div></div>' =>
        [[0, 0, 300, 22], [0, 33, 300, 0]],
      '<div style="display:grid"><div class="m" style="display:flex;flex-wrap:wrap;row-gap:50%"><div class="m" style="width:60%"></div><div class="m" style="width:60%">a</div></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 180, 0], [0, 11, 180, 22]],
      '<div style="display:flex"><div class="m" style="display:flex"><div class="m" style="aspect-ratio:2"></div>a</div></div>' =>
        [[0, 0, 10, 22], [0, 0, 44, 22]],
      '<div style="display:flex"><div class="m" style="display:flex">a<canvas class="m" width="40" height="20"></canvas></div></div>' =>
        [[0, 0, 50, 22], [10, 0, 44, 22]]
    )
  end

  # A `min-height` makes no height definite, so a percentage of the column is none — a size's, a bound's, a `flex-basis`'s
  # or a gap's.
  it 'gives a percentage nothing of a column that has only a min-height' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;min-height:120px"><canvas class="m" width="20" height="10" style="height:50%;align-self:start"></canvas><div class="m" style="height:50%">a</div><div class="m" style="flex:0 0 50%">b</div></div>' =>
        [[0, 0, 20, 10], [0, 10, 300, 22], [0, 32, 300, 22]],
      '<div style="display:flex;flex-direction:column;min-height:120px;gap:10%"><div class="m" style="flex:0 0 calc(50% + 10px)">a</div><div class="m" style="min-height:50%">b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 22]],
      '<div style="display:flex;flex-direction:column;min-height:120px"><div class="m" style="max-height:10%">a<br>b</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 44], [0, 44, 300, 22]]
    )
  end

  # …but the height its aspect ratio gives a column is one, no taller than the column may be.
  it 'gives a percentage the height of a column of an aspect ratio' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;aspect-ratio:2;width:200px"><div class="m" style="height:50%">a</div><div class="m" style="flex:0 0 30%">b</div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 50], [0, 50, 200, 30]],
      '<div class="m" style="display:flex;flex-direction:column;aspect-ratio:2;width:200px;row-gap:20%"><div class="m" style="min-height:50%">a</div><div class="m">b</div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 50], [0, 70, 200, 22]],
      '<div class="m" style="display:flex;flex-direction:column;aspect-ratio:2;width:200px;max-height:60px"><div class="m" style="height:50%">a</div><div class="m">b</div></div>' =>
        [[0, 0, 200, 60], [0, 0, 200, 30], [0, 30, 200, 22]]
    )
  end

  # …and so is the one its container gives it, be it the height it came to without: a grid's row, a line's cross size, the
  # main size of a column (CSS Flexbox §9.8).
  it 'gives a percentage the height a column is stretched or flexed to' do
    expect_boxes(
      '<div style="display:grid"><div class="m" style="display:flex;flex-direction:column;min-height:90px"><div class="m" style="flex:1;overflow:auto">a<br>b<br>c</div><div class="m" style="flex:1">d</div></div></div>' =>
        [[0, 0, 300, 90], [0, 0, 300, 45], [0, 45, 300, 45]],
      '<div style="display:flex"><div class="m" style="display:flex;flex-direction:column;min-height:90px;row-gap:10%"><div class="m" style="flex:0 0 50%">a</div><div class="m">d</div></div></div>' =>
        [[0, 0, 10, 90], [0, 0, 10, 45], [0, 54, 10, 22]],
      '<div style="display:flex;flex-direction:column;height:150px"><div class="m" style="display:flex;flex-direction:column;min-height:90px"><div class="m" style="flex:0 0 50%">a</div></div></div>' =>
        [[0, 0, 300, 90], [0, 0, 300, 45]],
      '<div style="display:flex;flex-direction:column;aspect-ratio:2"><div class="m" style="display:flex;flex-direction:column;min-height:90px"><div class="m" style="height:50%">a</div><div class="m" style="flex:0 0 30%">a</div></div></div>' =>
        [[0, 0, 300, 90], [0, 0, 300, 45], [0, 45, 300, 27]]
    )
  end

  # CSS Flexbox §7.2.3: a percentage `flex-basis` of an indefinite size is `content` — the item's height is set aside.
  it 'sizes an item of a percentage basis by its content in a column of no definite height' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;min-height:200px"><div>h</div><main class="m" style="flex:1;height:300px">x</main><div>f</div></div>' =>
        [[0, 0, 300, 200], [0, 22, 300, 156]],
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="flex:1;height:120px">a</div></div>' =>
        [[0, 0, 300, 22], [0, 0, 300, 22]],
      '<div class="m" style="display:flex;flex-direction:column"><canvas class="m" width="20" height="10" style="flex:1;width:60px;height:120px"></canvas></div>' =>
        [[0, 0, 300, 30], [0, 0, 60, 30]],
      '<div class="m" style="width:25px;display:flex;flex-direction:column"><div class="m" style="display:table;height:70px;flex:0 1 30%">cccc bb</div></div>' =>
        [[0, 0, 25, 44], [0, 0, 38, 44]]
    )
  end

  # A percentage `min-height` that finds no height to be of is no minimum at all (CSS 2.2 §10.7), the automatic one
  # included: the item, or the box a ratio makes a height for, is as short as its size says, its content overflowing it.
  # Chrome's and Firefox's figures.
  it 'gives a percentage min-height of no definite height no automatic minimum' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="flex:2 1 20px;min-height:50%">a<br>b</div></div>' =>
        [[0, 0, 300, 20], [0, 0, 300, 20]],
      '<div class="m" style="display:flex;flex-direction:column;max-height:30px"><div class="m" style="min-height:calc(50% + 5px)">a<br>b</div></div>' =>
        [[0, 0, 300, 30], [0, 0, 300, 30]],
      '<div class="m" style="aspect-ratio:2;width:20px;min-height:50%">a<br>b</div>' =>
        [[0, 0, 20, 10]],
      '<div class="m" style="display:flex;flex-direction:column;aspect-ratio:2;width:20px;min-height:50%"><div>a<br>b</div></div>' =>
        [[0, 0, 20, 10]]
    )
  end

  # A stretched item of a column is as wide as it (CSS Flexbox §9.4), whatever its ratio makes of a height it declares.
  # Chrome's and Firefox's figures.
  it 'stretches an item of an aspect ratio and a height to its column' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:4;height:120px"></div><div class="m" style="aspect-ratio:4;height:40px"></div></div>' =>
        [[0, 0, 300, 120], [0, 120, 300, 40]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:4;height:40px;flex-basis:content">a</div><div class="m" style="aspect-ratio:4;height:40px;align-self:start">a</div></div>' =>
        [[0, 0, 300, 75], [0, 75, 160, 40]],
      '<div style="display:flex;flex-direction:column;height:200px"><div class="m" style="aspect-ratio:4;height:120px;flex:1"></div></div>' =>
        [[0, 0, 300, 200]]
    )
  end

  # The flex base size of an item of a preferred aspect ratio is the height that makes of the width it has whatever height it
  # declares (§9.2 step 3 B) where its basis is its content's, and so is the least it shrinks to.
  it 'bases an item of a ratio in a column on its own width' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column"><div class="m" style="width:80px;height:40px;aspect-ratio:2;flex:1"><div style="height:160px">a</div></div></div>' =>
        [[0, 0, 80, 40]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="align-self:start;height:40px;aspect-ratio:2;flex:1 1 50%"><div style="height:160px">a</div></div></div>' =>
        [[0, 0, 80, 40]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="width:80px;height:20px;aspect-ratio:2;flex:1"><div style="height:160px">a</div></div></div>' =>
        [[0, 0, 80, 40]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="width:80px;height:60px;aspect-ratio:2;flex:1"><div style="height:160px">a</div></div></div>' =>
        [[0, 0, 80, 60]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="height:60px;aspect-ratio:2;flex:1"><div style="height:160px">a</div></div></div>' =>
        [[0, 0, 300, 150]],
      '<div style="display:flex;flex-direction:column"><canvas class="m" width="40" height="20" style="align-self:start;height:60px;flex:1"></canvas></div>' =>
        [[0, 0, 40, 20]],
      '<div style="display:flex;flex-direction:column;flex-wrap:wrap"><div class="m" style="aspect-ratio:2;flex:1;height:20px"><div style="height:30px;width:90px"></div></div></div>' =>
        [[0, 0, 300, 45]],
      '<div style="display:flex;flex-direction:column;flex-wrap:wrap"><div class="m" style="aspect-ratio:2;flex:1;width:80px;height:20px"><div style="height:60px"></div></div></div>' =>
        [[0, 0, 80, 40]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:2;align-self:start">a</div></div>' =>
        [[0, 0, 44, 22]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:2;align-self:start;flex:1">a</div></div>' =>
        [[0, 0, 44, 22]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:2;align-self:start;flex-basis:content;height:80px">a</div></div>' =>
        [[0, 0, 44, 22]],
      '<div style="display:flex;flex-direction:column;flex-basis:content"><canvas class="m" width="30" height="20" style="align-self:start;flex-basis:content;height:30px"></canvas></div>' =>
        [[0, 0, 30, 20]],
      '<div style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:1;max-width:100%"><div style="width:50px;height:80px"></div></div></div>' =>
        [[0, 0, 80, 80]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:4;flex-basis:content;height:120px"></div></div>' =>
        [[0, 0, 300, 0], [0, 0, 0, 0]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:4;flex-basis:content;height:120px"><p class="m" style="margin:0;width:40px;height:30px"></p></div></div>' =>
        [[0, 0, 300, 30], [0, 0, 120, 30], [0, 0, 40, 30]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:4;flex:1;height:120px"><p class="m" style="margin:0;width:40px;height:30px"></p></div></div>' =>
        [[0, 0, 300, 30], [0, 0, 120, 30], [0, 0, 40, 30]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:4;flex:0 0 0px;height:120px"><p class="m" style="margin:0;width:40px;height:30px"></p></div></div>' =>
        [[0, 0, 300, 30], [0, 0, 120, 30], [0, 0, 40, 30]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:4;flex:0 0 50px;height:120px"><p class="m" style="margin:0;width:40px;height:30px"></p></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 200, 50], [0, 0, 40, 30]]
    )
  end

  # …where it is neither stretched nor of a width of its own, down to its min-content.
  it 'makes the width of an item of a ratio of the height it flexes to' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;min-height:60px"><canvas class="m" width="20" height="10" style="flex:1;align-self:start"></canvas></div>' =>
        [[0, 0, 120, 60]],
      '<div style="display:flex;flex-direction:column;height:80px"><div class="m" style="aspect-ratio:2;align-self:start;flex:1">a</div></div>' =>
        [[0, 0, 160, 80]],
      '<div style="display:flex;flex-direction:column;height:80px"><div class="m" style="aspect-ratio:2;align-self:center;flex:1;max-width:100px">a</div></div>' =>
        [[100, 0, 100, 80]],
      '<div style="display:flex;flex-direction:column;height:80px"><div class="m" style="aspect-ratio:2;align-self:start;flex:1;min-height:0">a</div><p class="m">b</p></div>' =>
        [[0, 0, 52, 26], [0, 42, 300, 22]],
      '<div style="display:flex;flex-direction:column;height:50px"><div class="m" style="aspect-ratio:2;align-self:start;height:80px">a</div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;height:50px"><canvas class="m" width="40" height="80" style="align-self:start;min-height:0"></canvas></div>' =>
        [[0, 0, 25, 50]],
      '<div style="display:flex;flex-direction:column;height:50px"><canvas class="m" width="40" height="20" style="align-self:center;flex:1"></canvas></div>' =>
        [[100, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;height:50px"><canvas class="m" width="40" height="20" style="align-self:start;flex:1;max-width:50px"></canvas></div>' =>
        [[0, 0, 50, 50]],
      '<div style="display:flex;flex-direction:column;height:80px"><div class="m" style="aspect-ratio:2;align-self:start;flex:1"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 160, 80], [0, 0, 160, 40]]
    )
  end

  # A table's main size is its wrapper's, the captions' height a part of it; its flex base size is the table's own (CSS Tables 3
  # §3.7), with the captions on top.
  it "flexes a table's wrapper, its captions in it" do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;height:80px"><table class="m" style="border-spacing:0;height:80px;overflow:hidden"><caption>cp</caption><tr><td style="padding:0">aa</table><div style="height:300px;flex:none"></div></div>' =>
        [[0, 0, 300, 44]],
      '<div style="display:flex;flex-direction:column;height:80px"><table class="m" style="border-spacing:0;height:80px"><caption>cp</caption><tr><td style="padding:0">aa</table><div style="height:300px;flex:none"></div></div>' =>
        [[0, 0, 300, 44]],
      '<div style="display:flex;flex-direction:column;height:200px"><table class="m" style="border-spacing:0;flex:1"><caption>cp</caption><tr class="m"><td style="padding:0">aa</table></div>' =>
        [[0, 0, 300, 200], [0, 22, 300, 178]],
      '<div style="display:flex;flex-direction:column;height:200px"><table class="m" style="border-spacing:0;flex:1;height:60px"><caption>cp</caption><tr class="m"><td style="padding:0">aa</table></div>' =>
        [[0, 0, 300, 200], [0, 22, 300, 178]],
      '<div style="display:flex;flex-direction:column;height:200px"><table class="m" style="border-spacing:0;flex:1 1 auto;height:60px"><caption>cp</caption><tr class="m"><td style="padding:0">aa</table></div>' =>
        [[0, 0, 300, 200], [0, 22, 300, 178]],
      '<div style="display:flex;flex-direction:column;height:200px"><table class="m" style="border-spacing:0;min-height:90px;flex:1"><caption>cp</caption><tr class="m"><td style="padding:0">aa</table></div>' =>
        [[0, 0, 300, 200], [0, 22, 300, 178]]
    )
  end

  # A flexed main size is definite in a container of a definite one (§9.8): in a column of none, an item of no height of its
  # own gives the percentages in it nothing, and is as tall as it flexed to all the same.
  it 'gives a percentage nothing of what its item flexes to in a column of no height' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1 1 auto"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 22]],
      '<div style="display:flex;flex-direction:column;max-height:30px"><div class="m" style="flex:0 1 auto;min-height:0"><div class="m" style="height:50%">a</div><div style="height:40px"></div></div></div>' =>
        [[0, 0, 300, 30], [0, 0, 300, 22]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;display:flex"><div class="m" style="height:50%">a</div><div class="m">b</div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 10, 22], [10, 0, 10, 60]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;display:flex;flex-direction:column"><div class="m" style="height:50%">a</div><div class="m" style="flex:1">b</div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 22], [0, 22, 300, 38]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;overflow:auto"><div class="m" style="height:100%">a</div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 22]],
      '<div style="display:flex;flex-direction:column;min-height:60px;flex-wrap:wrap"><div class="m" style="flex:1"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 22]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;padding:3px;border:1px solid;box-sizing:border-box"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 300, 60], [4, 4, 292, 22]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;padding:3px;border:1px solid"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 300, 60], [4, 4, 292, 22]],
      '<div style="display:flex;flex-direction:column;min-height:60px"><div class="m" style="flex:1;max-height:50px"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 22]],
      '<div class="m" style="display:flex;flex-direction:column;height:200px"><table class="m" style="border-spacing:0"><tr class="m"><td class="m" style="padding:0"><div class="m" style="height:50%"></div></td><td class="m" style="padding:0">dddddd a<br>c</td></tr></table></div>' =>
        [[0, 0, 300, 200], [0, 0, 300, 44], [0, 0, 300, 44], [0, 0, 0, 44], [0, 22, 0, 0], [0, 0, 300, 44]]
    )
  end

  # …but an INLINE size is definite always (csswg-drafts #1679): that of an item whose inline axis runs down the column, or
  # of a container whose own does.
  it 'gives a percentage the inline size of a vertical item or container' do
    expect_boxes(
      '<div style="display:flex;min-height:60px;writing-mode:vertical-rl"><div class="m" style="flex:1;writing-mode:horizontal-tb"><div class="m" style="height:50%">a</div></div></div>' =>
        [[0, 0, 10, 60], [0, 0, 10, 30]],
      '<div style="display:flex;min-height:60px;writing-mode:vertical-rl"><div class="m" style="writing-mode:horizontal-tb"><div class="m" style="height:50%">a</div><div style="height:40px">b</div></div></div>' =>
        [[0, 0, 10, 62], [0, 0, 10, 31]]
    )
  end

  # An item is as wide as its ratio makes of the height it flexed to, one of a keyword width too — and as it was where it did
  # not.
  it 'leaves the width of an item of a ratio that did not flex' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:1/2;align-self:start;display:flex"><canvas class="m" width="40" height="20"></canvas></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 40, 80], [0, 0, 160, 80]],
      '<div class="m" style="display:flex;flex-direction:column;height:200px"><div class="m" style="width:min-content;aspect-ratio:2;flex:1">a</div></div>' =>
        [[0, 0, 300, 200], [0, 0, 400, 200]],
      '<div class="m" style="display:flex;flex-direction:column;flex-wrap:wrap;max-height:100px"><table class="m" style="border-spacing:0"><caption>cp</caption><tr><td style="padding:0"><div style="width:70px;height:30px"></div></table><div class="m" style="height:75px"></div></div>' =>
        [[0, 0, 300, 75], [0, 0, 185, 52], [185, 0, 115, 75]],
      # (Chrome has the table 70 tall, its caption in that; Firefox 92 as here)
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><table class="m" style="border-spacing:0;aspect-ratio:1;width:max-content"><caption>c</caption><tr><td style="padding:0"><div style="width:70px;height:30px"></div></table></div>' =>
        [[0, 0, 300, 92], [0, 0, 70, 92]],
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><table class="m" style="border-spacing:0;aspect-ratio:2;height:100%"><tr><td style="padding:0"><canvas width="20" height="60" style="display:block"></canvas></table></div>' =>
        [[0, 0, 300, 60], [0, 0, 120, 60]]
    )
  end

  # …but a table its rows make taller than its `max-height` is as wide as its ratio makes of that: with a height of its own
  # in Chrome and Firefox, with none in Chrome (Firefox has it 70 wide).
  it 'takes the width of a table past its `max-height` from that' do
    table = '<table class="m" style="border-spacing:0;aspect-ratio:2;%s"><tr><td style="padding:0"><div style="width:70px;height:120px"></div></table>'
    expect_boxes(
      %(<div class="m" style="display:flex;flex-direction:column;align-items:start">#{format(table, 'height:140px;max-height:100px')}</div>) =>
        [[0, 0, 300, 120], [0, 0, 200, 120]],
      %(<div class="m" style="display:flex;flex-direction:column;align-items:start;height:200px">#{format(table, 'height:140px;max-height:100px')}</div>) =>
        [[0, 0, 300, 200], [0, 0, 200, 120]],
      %(<div class="m" style="display:flex;flex-direction:column;align-items:start">#{format(table, 'max-height:100px')}</div>) =>
        [[0, 0, 300, 120], [0, 0, 200, 120]]
    )
  end

  # …and so is one of a `flex-basis` or a percentage height, as tall as its rows make it (Chrome and Firefox); but one of
  # `flex-basis: content` is as wide as its content, whatever height it declares (Firefox; Chrome has it 280x140), and a
  # `min-height` is the grid's, the caption beside it (Firefox; Chrome has the two 100 tall, and 200 wide as well).
  it 'takes the width of a table of a main size of its own from its ratio' do
    column = '<div class="m" style="display:flex;flex-direction:column;align-items:start"><table class="m" style="border-spacing:0;%s">%s<tr><td style="padding:0"><div style="width:30px;height:60px"></div></table></div>'
    expect_boxes(
      format(column, 'aspect-ratio:1;flex:none;flex-basis:60px', '') =>
        [[0, 0, 300, 60], [0, 0, 60, 60]],
      format(column, 'aspect-ratio:1;flex:1;height:50%', '') =>
        [[0, 0, 300, 60], [0, 0, 60, 60]],
      format(column, 'aspect-ratio:2;flex:0 0 content;height:140px', '') =>
        [[0, 0, 300, 60], [0, 0, 30, 60]],
      format(column, 'aspect-ratio:2;min-height:100px', '<caption style="height:20px"></caption>') =>
        [[0, 0, 300, 120], [0, 0, 200, 120]]
    )
  end

  # The height of a vertical row is its inline size, which is never indefinite once its content has sized it: a percentage is
  # of that, and an item's own contribution to it what its percentage as `auto` is.
  it 'measures a percentage against the inline size of a vertical flex container' do
    expect_boxes(
      '<div class="m" style="display:flex;writing-mode:vertical-lr;min-height:60px"><div class="m" style="height:100%"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 90, 60], [0, 0, 90, 60]],
      '<div class="m" style="display:flex;writing-mode:vertical-lr;min-height:60px"><div class="m" style="flex:none;height:50%"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 90, 60], [0, 0, 90, 30]],
      '<div class="m" style="display:flex;writing-mode:vertical-rl"><div class="m" style="flex:1 1 50%;height:40px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 90, 40], [0, 0, 90, 40]]
    )
  end

  # The main size of an item of a definite `flex-basis` is definite (Flexbox §9.8), whatever it flexes to and where its
  # automatic minimum holds it — in a column of no definite height too. (Chrome and Firefox.)
  it 'finds the height of a percentage in an item of a definite flex-basis' do
    item = ->(flex) { %(<div class="m" style="flex:#{flex}"><div class="m" style="height:50%;width:9px">z</div><div style="height:30px"></div></div>) }
    expect_boxes(
      %(<div style="display:flex;flex-direction:column">#{item['0 0 20px']}</div>)                 => [[0, 0, 300, 52], [0, 0, 9, 26]],
      %(<div style="display:flex;flex-direction:column">#{item['1 1 0px']}</div>)                  => [[0, 0, 300, 52], [0, 0, 9, 26]],
      %(<div style="display:flex;flex-direction:column;max-height:40px">#{item['0 1 20px']}</div>) => [[0, 0, 300, 52], [0, 0, 9, 26]],
      %(<div style="display:flex;flex-direction:column;contain:size">#{item['0 0 20px']}</div>)    => [[0, 0, 300, 52], [0, 0, 9, 26]],
      %(<div style="display:flex;flex-direction:column">#{item['0 0 auto']}</div>)                 => [[0, 0, 300, 52], [0, 0, 9, 22]],
      %(<div style="display:flex;flex-direction:column">#{item['0 0 50%']}</div>)                  => [[0, 0, 300, 52], [0, 0, 9, 22]]
    )
  end
end
