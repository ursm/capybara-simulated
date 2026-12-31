# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/layout_measure'
require_relative 'support/chrome_figures'

# Which way a flex line RUNS. `flex-direction` names the axes in flow terms — `row` is the inline
# axis, `column` the block one — and the layout took them physically: `row` ran left-to-right and
# `column` top-to-bottom whatever the container's `writing-mode` and `direction` said. So a
# `vertical-rl` row stacked its items across the page instead of down it, and an RTL row packed
# them from the left. Two thirds of Chrome's writing-mode matrix disagreed with us.
#
# Three reversals live on these axes and they are NOT the same question, which is most of what this
# file pins:
#   - where the main axis physically points (`rtl`, `-reverse`, a vertical mode);
#   - where the cross axis physically points (a vertical mode, `wrap-reverse`);
#   - and `flex-direction: -reverse` by itself, which is the only one `justify-content: start` — a
#     FLOW-relative keyword — follows.
#
# Every figure is Chrome 151-measured on this machine, in a 200x120 container with `gap: 10px` and
# three 40x30 items unless the example says otherwise.
RSpec.describe 'flex axes' do
  include LayoutMeasure

  # The three items' `[x, y]` inside the container, as offsets from its own origin.
  def axes(container, items: 3, item: 'width:40px;height:30px')
    body = %(<div id="c" style="width:200px;height:120px;display:flex;gap:10px;#{container}">) +
           (0...items).map {|i| %(<div id="i#{i}" style="#{item}">#{i}</div>) }.join + '</div>'
    boxes, = measure(body, ['#c'] + (0...items).map {|i| "#i#{i}" })
    c = boxes.shift
    boxes.map {|b| [(b[0] - c[0]).round, (b[1] - c[1]).round] }
  end

  # The baseline: an LTR horizontal row runs across the page, and its cross axis down it.
  it 'runs a horizontal-tb row across the page' do
    expect(axes('')).to eq([[0, 0], [50, 0], [100, 0]])
  end

  # `direction: rtl` puts the inline axis's start at the RIGHT, so the row packs from there — and
  # this is a `row`, not a `row-reverse`: the items are still in source order along the axis.
  it 'packs an RTL row from the right' do
    expect(axes('direction:rtl')).to eq([[160, 0], [110, 0], [60, 0]])
  end

  # `row-reverse` reverses the axis inside the flow, so an RTL one runs left-to-right again.
  it 'un-reverses an RTL row-reverse' do
    expect(axes('direction:rtl;flex-direction:row-reverse')).to eq([[0, 0], [50, 0], [100, 0]])
  end

  # A vertical writing mode turns the inline axis DOWN the page, so a `row` stacks — and the cross
  # axis is the block one, which `vertical-rl` runs right-to-left, putting the items at the far edge.
  it 'runs a vertical-rl row down the page' do
    expect(axes('writing-mode:vertical-rl')).to eq([[160, 0], [160, 40], [160, 80]])
  end

  it 'runs a vertical-lr row down the page against the near edge' do
    expect(axes('writing-mode:vertical-lr')).to eq([[0, 0], [0, 40], [0, 80]])
  end

  # …and a `column` in that mode runs across the page, from the block-start edge.
  it 'runs a vertical-rl column across the page from the right' do
    expect(axes('writing-mode:vertical-rl;flex-direction:column')).to eq([[160, 0], [110, 0], [60, 0]])
  end

  # Both reversals at once: `vertical-rl` + `rtl` + `row` runs UP the page (the inline axis is
  # bottom-to-top) with its cross at the right.
  it 'stacks a vertical-rl RTL row from the bottom' do
    expect(axes('writing-mode:vertical-rl;direction:rtl')).to eq([[160, 90], [160, 50], [160, 10]])
  end

  # The GAPS stay flow-relative: `column-gap` is the gap along the INLINE axis whatever direction
  # that axis points, so it spaces a vertical-rl row's items vertically — and `row-gap` does not.
  it 'takes the main gap from column-gap in a vertical row' do
    expect(axes('writing-mode:vertical-rl;column-gap:20px', item: 'width:40px;height:30px;flex:none'))
      .to eq([[160, 0], [160, 50], [160, 100]])
    # …and `row-gap` leaves the main axis on the `gap: 10px` shorthand's figure.
    expect(axes('writing-mode:vertical-rl;row-gap:20px', item: 'width:40px;height:30px;flex:none'))
      .to eq([[160, 0], [160, 40], [160, 80]])
  end

  # `justify-content` distributes along the main axis wherever it points.
  it 'centres along a vertical main axis' do
    expect(axes('writing-mode:vertical-rl;justify-content:center')).to eq([[160, 5], [160, 45], [160, 85]])
  end

  # `align-items` places across it: `center` is symmetric, but `flex-end` is the far end of the
  # CROSS axis, which `vertical-rl` points left.
  it 'aligns across a horizontal cross axis' do
    expect(axes('writing-mode:vertical-rl;align-items:center')).to eq([[80, 0], [80, 40], [80, 80]])
    expect(axes('writing-mode:vertical-rl;align-items:flex-end')).to eq([[0, 0], [0, 40], [0, 80]])
  end

  # `start` / `end` are FLOW relative and do not follow the physical direction of the axis: an RTL
  # row's main-start IS its right edge, so `justify-content: start` leaves the items there — where
  # `flex-start` on a `row-reverse` follows the reversal instead.
  it 'keeps justify-content: start at the flow start of an RTL row' do
    expect(axes('direction:rtl;justify-content:start')).to eq([[160, 0], [110, 0], [60, 0]])
    # …and a `row-reverse` in the same flow runs left-to-right, so its flow start is the FAR end of
    # where it runs: the items pack against the right edge in source order.
    expect(axes('direction:rtl;flex-direction:row-reverse;justify-content:start')).to eq([[60, 0], [110, 0], [160, 0]])
  end

  # …and `align-self: start` is the cross axis's flow start, which in `vertical-rl` is the right
  # edge — the far physical one.
  it 'puts align-items: start at the cross flow start' do
    expect(axes('writing-mode:vertical-rl;align-items:start')).to eq([[160, 0], [160, 40], [160, 80]])
  end

  # (The height is the row's inline size, definite where it is the least one too. Chrome and Firefox.)
  it 'resolves a percentage height in the least height of a vertical row, where its width is asked' do
    expect_boxes(
      '<div class="m" style="writing-mode:vertical-lr;display:flex;min-height:50px"><div class="m" style="aspect-ratio:1;height:50%"></div><div class="m" style="width:8px;height:5px"></div></div>' =>
        [[0, 0, 25, 50], [0, 0, 25, 25], [0, 25, 8, 5]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex;height:50px"><div class="m" style="aspect-ratio:1;height:50%"></div><div class="m" style="width:8px;height:5px"></div></div>' =>
        [[0, 0, 25, 50], [0, 0, 25, 25], [0, 25, 8, 5]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex"><div class="m" style="display:flex;min-height:50px"><div class="m" style="aspect-ratio:1;height:50%"></div><div class="m" style="width:8px;height:5px"></div></div></div>' =>
        [[0, 0, 25, 50], [0, 0, 25, 50], [0, 0, 25, 25], [0, 25, 8, 5]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex;min-height:50px"><div class="m" style="aspect-ratio:1;height:50%"></div></div>' =>
        [[0, 0, 25, 50], [0, 0, 25, 25]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex;min-height:50px"><canvas class="m" width=20 height=10 style="height:50%"></canvas></div>' =>
        [[0, 0, 50, 50], [0, 0, 50, 25]],
      '<div class="m" style="display:inline-flex;flex-direction:column;height:50px"><div class="m" style="flex:1"><canvas class="m" width=20 height=10 style="height:50%"></canvas></div></div>' =>
        [[0, 0, 20, 50], [0, 0, 20, 50], [0, 0, 50, 25]],
      '<div class="m" style="display:inline-flex;flex-direction:column;height:50px"><canvas class="m" width=20 height=10 style="flex:1"></canvas></div>' =>
        [[0, 0, 20, 50], [0, 0, 20, 50]]
    )
  end

  # `left` and `right` are physical sides wherever the main axis is horizontal, a vertical writing mode's column among them, and
  # `start` on a vertical block axis (CSS Box Alignment 3 §4.4). Chrome's and Firefox's figures.
  it 'justifies to the left and the right of a horizontal block axis' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;writing-mode:vertical-rl;width:100px;justify-content:left"><div class="m" style="width:50px;height:50px"></div></div>' =>
        [[0, 0, 50, 50]],
      '<div style="display:flex;flex-direction:column;writing-mode:vertical-lr;width:100px;justify-content:right"><div class="m" style="width:50px;height:50px"></div></div>' =>
        [[50, 0, 50, 50]],
      '<div style="display:flex;flex-direction:column-reverse;writing-mode:vertical-rl;width:100px;justify-content:right"><div class="m" style="width:50px;height:50px"></div></div>' =>
        [[50, 0, 50, 50]],
      '<div style="display:flex;flex-direction:column;height:100px;justify-content:right"><div class="m" style="width:50px;height:50px"></div></div>' =>
        [[0, 0, 50, 50]]
    )
  end

  # An item of a wrapping column whose height is flexed is as wide as its ratio makes of that, and so is its line (CSS Flexbox 1
  # §9.4 step 7). Chrome's and Firefox's figures.
  it 'makes an item of a wrapping column as wide as its ratio makes of its flexed height' do
    expect_boxes(
      '<div style="display:inline-flex;flex-flow:column wrap;height:100px"><div class="m" style="aspect-ratio:1;min-height:0;height:50px;flex:1"></div></div>' =>
        [[0, 0, 100, 100]],
      '<div style="display:flex;flex-flow:column wrap;height:100px"><div class="m" style="flex:1 1 60px;aspect-ratio:1;min-height:0;align-self:start"></div><div class="m" style="flex:1 1 60px;aspect-ratio:2;min-height:0;align-self:start"></div></div>' =>
        [[0, 0, 100, 100], [100, 0, 200, 100]]
    )
  end

  # …and no narrower than its content where it declares a height. Chrome's and Firefox's figures.
  it 'keeps an item of a column that its ratio sizes as wide as its content' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;flex-wrap:wrap;height:50px"><div class="m" style="height:25%;max-height:50%;aspect-ratio:2;flex:1 1 100px;align-self:start"><div style="width:200px"></div></div></div>' =>
        [[0, 0, 200, 25]],
      '<div style="display:flex;flex-direction:column;height:50px"><div class="m" style="height:25%;max-height:50%;aspect-ratio:2;flex:1 1 100px;align-self:start"><div style="width:200px"></div></div></div>' =>
        [[0, 0, 200, 25]]
    )
  end

  # The size a ratio makes is no less than the edges it holds, and grows from there. Chrome's and Firefox's figures.
  it 'flexes an item of a column from the edges its ratio leaves no room for' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;align-items:flex-start;width:100px;height:200px"><div class="m" style="box-sizing:border-box;border:solid transparent;border-width:50px 0;width:40px;aspect-ratio:1;flex:1 0 auto"></div><div class="m" style="flex:1 0 0px"></div></div>' =>
        [[0, 0, 40, 150], [0, 150, 0, 50]]
    )
  end
end
