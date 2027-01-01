# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# Baseline self-alignment of grid items in their rows (CSS Box Alignment 3 §9.3, CSS Grid 2 §11.4 / §12.5 step 1):
# `align-self: baseline` lines an item's first baseline up with the deepest of its baseline-sharing group — the items
# whose area starts in the same row — and `last baseline` its last with the group whose area ends there, from the
# bottom. An item with no baseline synthesizes one from its border box's bottom edge. The shim each item is moved by
# counts towards an intrinsically sized row as a margin would, so the row grows round the aligned group; a fixed row
# does not, and the group overflows it. Before this a baseline item sat at the start (the end for `last baseline`) of
# its area and its row was as tall as its tallest item.
#
# Every figure is Chrome 159's and Firefox's alike, in 300px of 16px/22px monospace (fonts.conf), but where noted.
RSpec.describe 'grid baseline alignment' do
  grid = 'display:grid;grid-template-columns:repeat(3,60px)'

  it 'aligns boxes with no baseline by their bottom edges, first and last' do
    expect_boxes(
      %(<div class="m" style="#{grid};grid-template-rows:100px;align-items:baseline"><div class="m" style="height:20px"></div><div class="m" style="height:50px"></div><div class="m" style="height:30px"></div></div>) =>
        [[0, 0, 300, 100], [0, 30, 60, 20], [60, 0, 60, 50], [120, 20, 60, 30]],
      %(<div class="m" style="#{grid};grid-template-rows:100px;align-items:last baseline"><div class="m" style="height:20px"></div><div class="m" style="height:50px"></div><div class="m">x</div></div>) =>
        [[0, 0, 300, 100], [0, 75, 60, 20], [60, 45, 60, 50], [120, 78, 60, 22]]
    )
  end

  it 'grows an auto row round the shimmed group' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="font-size:32px;line-height:40px">A</div><div class="m">b</div><div class="m" style="height:60px"></div></div>) =>
        [[0, 0, 300, 68], [0, 28, 60, 40], [60, 43, 60, 22], [120, 0, 60, 60]],
      %(<div class="m" style="#{grid};align-items:last baseline"><div class="m" style="font-size:32px;line-height:40px">A</div><div class="m">b<br>c</div><div class="m" style="height:60px"></div></div>) =>
        [[0, 0, 300, 68], [0, 28, 60, 40], [60, 21, 60, 44], [120, 0, 60, 60]],
      # (…a margin and a padding above the baseline both count)
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="margin-top:15px">a</div><div class="m" style="padding-top:7px;font-size:24px">b</div><div class="m">c</div></div>) =>
        [[0, 0, 300, 37], [0, 15, 60, 22], [60, 5, 60, 29], [120, 15, 60, 22]]
    )
  end

  it 'keeps the groups of the first and the last baseline apart, and the items aligned otherwise out of both' do
    expect_boxes(
      # (…the stretched item stretches to the row the group grew)
      %(<div class="m" style="#{grid}"><div class="m" style="align-self:baseline;font-size:30px">a</div><div class="m" style="align-self:baseline">b</div><div class="m">c</div></div>) =>
        [[0, 0, 300, 27], [0, 0, 60, 22], [60, 5, 60, 22], [120, 0, 60, 27]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="font-size:30px">a</div><div class="m" style="align-self:last baseline">b</div><div class="m" style="height:10px;align-self:last baseline"></div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 22], [60, 0, 60, 22], [120, 7, 60, 10]]
    )
  end

  it 'puts a spanning item in the group of the row its area starts in' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="grid-row:span 2;font-size:30px">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>) =>
        [[0, 0, 300, 49], [0, 0, 60, 22], [60, 5, 60, 22], [120, 5, 60, 22], [60, 27, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:auto auto"><div class="m" style="font-size:30px">a</div><div class="m" style="grid-row:1 / span 2">b<br>c<br>d</div><div class="m" style="grid-row:2;font-size:30px">e</div></div>) =>
        [[0, 0, 300, 71], [60, 0, 60, 22], [0, 5, 60, 66], [60, 36, 60, 22]]
    )
  end

  it 'overflows a fixed row rather than grow it, past its end too' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:20px"><div class="m" style="font-size:30px">a</div><div class="m">b</div></div>) =>
        [[0, 0, 300, 20], [0, 0, 60, 22], [60, 5, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:20px"><div class="m" style="height:50px"></div><div class="m" style="font-size:30px">a</div></div>) =>
        [[0, 0, 300, 20], [0, 0, 60, 50], [60, 28, 60, 22]],
      # (…a last baseline is not `safe`: the group overflows the row's start, as WPT's grid-minimum-contribution-baseline-
      # shim-vertical-rl has it do across a column too)
      %(<div class="m" style="#{grid};align-items:last baseline;grid-template-rows:20px"><div class="m" style="height:50px"></div><div class="m" style="font-size:30px">a</div></div>) =>
        [[0, 0, 300, 20], [0, -30, 60, 50], [60, -2, 60, 22]],
      # (…a spanning item in the group of a fixed row: its shim in the auto row it also spans)
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:50px auto"><div class="m" style="grid-row:1;font-size:40px">A</div><div class="m" style="grid-row:1 / span 2">b</div></div>) =>
        [[0, 0, 300, 50], [0, 0, 60, 22], [60, 9, 60, 22]],
      %(<div class="m" style="#{grid};align-items:last baseline;grid-template-rows:auto 50px"><div class="m" style="grid-row:1 / span 2">b</div><div class="m" style="grid-row:2;font-size:40px">A</div></div>) =>
        [[0, 0, 300, 50], [0, 28, 60, 22], [60, 19, 60, 22]]
    )
  end

  # The shim is what an item holds short of the deepest of its group — which a negative margin may leave holding less
  # than nothing, the item alone in its group as well.
  it 'shims nothing for an item alone in its group, whatever its margins' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="margin-top:-20px">a</div></div>) =>
        [[0, 0, 300, 2], [0, -20, 60, 22]],
      %(<div class="m" style="#{grid};align-items:last baseline"><div class="m" style="margin-bottom:-20px">a</div></div>) =>
        [[0, 0, 300, 2], [0, 0, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="margin-top:-20px">a</div><div class="m">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 22], [60, 0, 60, 22]]
    )
  end

  it 'keeps a definite flexible row, an auto margin and a last-baseline scroller as the engines do' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:1fr;height:100px"><div class="m" style="height:20px"></div><div class="m" style="height:50px"></div></div>) =>
        [[0, 0, 300, 100], [0, 30, 60, 20], [60, 0, 60, 50]],
      %(<div class="m" style="#{grid};align-items:last baseline"><div class="m" style="overflow:hidden;height:30px">a<br>b</div><div class="m" style="font-size:30px">b</div></div>) =>
        [[0, 0, 300, 30], [0, 0, 60, 30], [60, 8, 60, 22]],
      # (…an `auto` margin takes the room and the item is out of the group: Chrome's figures; Firefox shims it, 5 down in
      # a 27px row)
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="margin-top:auto">a</div><div class="m" style="font-size:30px">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 22], [60, 0, 60, 22]]
    )
  end

  # §11.4: an item whose height depends on the size of an intrinsically sized row it spans takes no part, and is aligned
  # by its fallback alignment — whether a cycle comes about or not.
  it 'leaves out an item whose percentage height hangs on an intrinsic row' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="height:50px"></div><div class="m" style="height:200%"></div></div>) =>
        [[0, 0, 300, 50], [0, 0, 60, 50], [60, 0, 60, 100]],
      # (…a `1fr` row is `minmax(auto, 1fr)`, its minimum intrinsic)
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:1fr;height:100px"><div class="m" style="height:50px"></div><div class="m" style="height:60%"></div></div>) =>
        [[0, 0, 300, 100], [0, 0, 60, 50], [60, 0, 60, 60]],
      # (…but in a fixed row it does take part. Chrome's figures, the spec's; Firefox puts the 60% item at 50 and the other
      # at 0, as if the item's baseline were taken before its percentage was resolved)
      %(<div class="m" style="#{grid};align-items:baseline;grid-template-rows:100px"><div class="m" style="height:50px"></div><div class="m" style="height:60%"></div></div>) =>
        [[0, 0, 300, 100], [0, 10, 60, 50], [60, 0, 60, 60]]
    )
  end

  it 'hangs a scroll container by its edge and an inline grid by its shared baseline' do
    expect_boxes(
      # (…Firefox's grid is 25.5 tall, its flex item at 3.5: its 20px glyph ascent rounds the other way)
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="font-size:30px">a</div><div class="m" style="overflow:hidden;height:10px">b</div><div class="m" style="display:flex;font-size:20px"><span>c</span></div></div>) =>
        [[0, 0, 300, 26], [0, 0, 60, 22], [60, 12, 60, 10], [120, 4, 60, 22]],
      # (…Firefox's x is 16: its `monospace` is another face)
      %(x<div class="m" style="display:inline-grid;grid-template-columns:repeat(2,60px);align-items:baseline"><div class="m" style="font-size:30px;margin-top:10px">a</div><div class="m">b</div></div>) =>
        [[10, 0, 120, 37], [10, 10, 60, 22], [70, 15, 60, 22]]
    )
  end

  # `justify-self: baseline` lines the items of a COLUMN up, the ones whose block axis runs along it by their own
  # baselines, the rest by the ones synthesized from their edges (CSS Box Alignment 3 §9.3).
  it 'aligns the items of a column by their baselines along the inline axis' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px;justify-items:baseline"><canvas class="m" width=20 height=5 style="margin-left:12px"></canvas><canvas class="m" width=30 height=5></canvas></div>' =>
        [[12, 0, 20, 5], [12, 5, 30, 5]],
      '<div style="display:grid;grid-template-columns:auto;justify-content:start"><div class="m" style="writing-mode:vertical-lr;text-orientation:sideways;justify-self:baseline;height:20px;padding-left:15px">a</div><div class="m" style="writing-mode:vertical-lr;text-orientation:sideways;justify-self:baseline;height:20px">a</div></div>' =>
        [[0, 0, 37, 20], [15, 20, 22, 20]],
      '<div style="display:grid;grid-template-columns:90px"><div class="m" style="writing-mode:vertical-rl;text-orientation:sideways;justify-self:baseline;height:20px;padding-right:15px">a</div><div class="m" style="writing-mode:vertical-rl;text-orientation:sideways;justify-self:baseline;height:20px">a</div></div>' =>
        [[53, 0, 37, 20], [53, 20, 22, 20]],
      '<div style="display:grid;grid-template-columns:90px"><div class="m" style="writing-mode:vertical-rl;text-orientation:sideways;justify-self:last baseline;height:20px;padding-left:15px">a</div><div class="m" style="writing-mode:vertical-rl;text-orientation:sideways;justify-self:last baseline;height:20px">a</div></div>' =>
        [[0, 0, 37, 20], [15, 20, 22, 20]]
    )
  end

  # A table's first baseline is its first row's and its last its last row's, its captions none of them (CSS 2.2 §17.5.3).
  it 'aligns a table by the baselines of its rows' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:50px 50px;align-items:last baseline"><div class="m">a</div><table style="border-spacing:0"><tr><td class="m" style="padding:0;width:20px">a</td></tr><tr><td class="m" style="padding:0 0 9px">b</td></tr></table></div>' =>
        [[0, 27, 50, 22], [50, 0, 50, 22], [50, 22, 50, 31]],
      '<div style="display:grid;grid-template-columns:50px 50px;align-items:baseline"><div class="m">a</div><table style="border-spacing:0"><caption style="height:30px">c</caption><tr><td class="m" style="padding:9px 0 0;width:20px">a</td></tr></table></div>' =>
        [[0, 44, 50, 22], [50, 30, 50, 31]]
    )
  end

  # The rendered legend is none of the contents a fieldset takes its baselines from: Chrome and Firefox alike.
  it 'takes no baseline from the rendered legend of a fieldset' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px 100px;align-items:baseline"><b class="m">a</b><fieldset style="margin:0;border:0;padding:0"><legend>l</legend><div class="m" style="padding-top:9px">a</div></fieldset></div>' =>
        [[0, 31, 100, 22], [100, 22, 100, 31]]
    )
  end

  # A horizontal item has the baseline of an axis-compatible writing mode in its column, "vertical-lr if direction is ltr and
  # vertical-rl if direction is rtl" (CSS Box Alignment 3 §9.1), its own: an rtl one's group is on the right, the side its
  # `safe self-start` fallback is on (§4.2). Chrome and Firefox line it up with the ltr ones, at the side the grid's columns
  # start — the second box of each of the first two at 150 and 240, of the third at 281, and those of the last at 0 — which
  # they are to change: "the spec is right, change all the implementations" (csswg-drafts #13539).
  it 'aligns an item of a column by its baseline from the side its own direction starts at' do
    expect_boxes(
      '<div class="m" style="display:grid;grid-template-columns:auto auto;justify-items:baseline"><div class="m">b</div><div class="m" style="direction:rtl">b</div></div>' =>
        [[0, 0, 300, 22], [0, 0, 10, 22], [290, 0, 10, 22]],
      '<div class="m" style="display:grid;grid-template-columns:50px 90px;direction:rtl;justify-items:baseline"><div class="m">a</div><div class="m" style="direction:ltr">b</div></div>' =>
        [[0, 0, 300, 22], [290, 0, 10, 22], [160, 0, 10, 22]],
      '<div class="m" style="display:grid;justify-items:last baseline"><div class="m">b</div><div class="m" style="direction:rtl">b</div><div class="m" style="margin-left:9px">cc</div></div>' =>
        [[0, 0, 300, 66], [281, 0, 10, 22], [0, 22, 10, 22], [281, 44, 19, 22]],
      '<div class="m" style="display:grid;justify-items:baseline"><div class="m" style="direction:rtl;margin-right:9px">b</div><div class="m" style="direction:rtl">b</div></div>' =>
        [[0, 0, 300, 44], [281, 0, 10, 22], [281, 22, 10, 22]],
      # (…overflowing its column past the start, as a `vertical-rl` item does in both: theirs is at 50, on the other side)
      '<div class="m" style="display:grid;grid-template-columns:50px 90px"><div class="m" style="width:211px;grid-column:2;justify-self:baseline;direction:rtl">x</div></div>' =>
        [[0, 0, 300, 22], [-71, 0, 211, 22]],
      '<div class="m" style="display:grid;grid-template-columns:50px 90px"><div class="m" style="width:211px;grid-column:2;justify-self:baseline;writing-mode:vertical-rl">x</div></div>' =>
        [[0, 0, 300, 10], [-71, 0, 211, 10]]
    )
  end

  # CSS Grid 2 §11.4 has an item whose size hangs on a track its content sizes "not participate in baseline alignment";
  # Chrome and Firefox leave out only one with no baseline of its own, which its edges stand in for.
  it 'aligns an item of a percentage size in an intrinsic track by a baseline of its own alone' do
    expect_boxes(
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px">A</div><div class="m">b</div></div>) =>
        [[0, 0, 300, 32], [0, 0, 60, 16], [60, 10, 60, 22]],
      '<div class="m" style="display:grid;justify-items:baseline"><div class="m" style="box-sizing:border-box;writing-mode:vertical-lr;width:50%;padding-left:20px">A</div><div class="m" style="writing-mode:vertical-lr">b</div></div>' =>
        [[0, 0, 300, 19], [0, 0, 150, 10], [20, 10, 22, 10]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="height:50%"></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 11], [60, 0, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="height:50%"><div style="height:5px"></div></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 11], [60, 0, 60, 22]],
      # (…white space that collapses and an empty `<i>` make no line, and an `<i>` with an edge one)
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px"> <i></i> </div><div class="m">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 11], [60, 0, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px"><i style="padding-left:5px"></i></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 32], [0, 0, 60, 16], [60, 10, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px"><span style="white-space:pre-line">&#10;&#10;</span></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 54], [0, 0, 60, 27], [60, 10, 60, 22]],
      # (…nor is a table's caption, a box of another writing mode or a list box with no option one)
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px"><table><caption>q</caption></table></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 32], [0, 0, 60, 16], [60, 0, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><div class="m" style="box-sizing:border-box;height:50%;padding-top:10px"><div style="writing-mode:vertical-rl">q</div></div><div class="m">b</div></div>) =>
        [[0, 0, 300, 22], [0, 0, 60, 11], [60, 0, 60, 22]],
      %(<div class="m" style="#{grid};align-items:baseline"><select size="3" class="m" style="box-sizing:border-box;height:50%;padding-top:10px;margin:0;font:inherit;width:60px"></select><div class="m">b</div></div>) =>
        [[0, 0, 300, 81], [0, 0, 60, 41], [60, 0, 60, 22]]
    )
  end
end
