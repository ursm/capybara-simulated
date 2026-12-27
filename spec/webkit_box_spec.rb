# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# The LEGACY box: `display: -webkit-box` / `-webkit-inline-box` laid out by the `-webkit-box-*` properties, as Chrome and
# Firefox lay it out with their flex layout. The Compat Standard maps the properties onto flexbox (§3.4.4, §3.4.5) and
# says itself the mapping "is known to not be web compatible" (whatwg/compat#87); what both engines do instead, and what
# these shapes hold, is a flex container whose
#   - axis is `-webkit-box-orient` (horizontal the inline axis, vertical the block one), turned by
#     `-webkit-box-direction: reverse`, on one line;
#   - justification is `-webkit-box-pack`, and alignment `-webkit-box-align` — no item's own `align-self`;
#   - items flex by `-webkit-box-flex`, grow and shrink alike, from the automatic basis, with no automatic minimum;
#   - items are ordered by `-webkit-box-ordinal-group`;
#   - inline-level children are NOT blockified into items: each run of them is one anonymous item with its text.
# Flexbox's own properties (`flex-direction`, `justify-content`, `align-items` / `-self`, `flex-grow`, `order`,
# `flex-wrap`) do nothing; the gaps apply. One that clamps its lines is no legacy box (spec/line_clamp_spec.rb).
#
# Every figure is Chrome 159's, on this machine in the vendored fonts; Firefox 162 agrees shape for shape (its own
# monospace advance aside). They part on two parses, left out here: Chrome rejects `-webkit-box-ordinal-group: 0` and
# accepts a negative `-webkit-box-flex`, Firefox the other way round, which is what the style engine does.
RSpec.describe 'the legacy -webkit-box' do
  include ChromeFigures

  it 'inline-level children are no items: each run of them, with the text around it, is ONE anonymous item, and a block child an item of its own' do
    expect_boxes(
      '<div style="display:-webkit-box"><i class="m">aa</i><i class="m">bbbb</i><span class="m">cc</span></div>' =>
        [[0, 0, 19, 22], [19, 0, 38, 22], [58, 0, 19, 22]],
      '<div style="display:-webkit-box"><i class="m">aa</i> text <b class="m">bb</b><div class="m">blk</div><i class="m">cc</i></div>' =>
        [[0, 0, 19, 22], [77, 0, 19, 22], [96, 0, 29, 22], [125, 0, 19, 22]],
      '<div style="display:-webkit-box;-webkit-box-orient:vertical"><span class="m">a</span> t <div class="m">b</div></div>' =>
        [[0, 0, 10, 22], [0, 22, 300, 22]]
    )
  end

  it 'a child that is a part of a table or of a ruby, or an inline one with a block in it, is in an anonymous item too' do
    expect_boxes(
      '<div style="display:-webkit-box"><span class="m"><p class="m" style="margin:0">qq</p></span></div>' =>
        [[0, 0, 19, 22], [0, 0, 19, 22]],
      '<div style="display:-webkit-box"><b class="m">s</b><span class="m"><p class="m" style="margin:0">qq</p></span></div>' =>
        [[0, 0, 10, 22], [0, 22, 19, 22], [0, 22, 19, 22]],
      '<div style="display:-webkit-box"><p class="m" style="margin:0">s</p><span class="m" style="display:table-cell">qq</span></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 22]],
      '<div style="display:-webkit-box"><span class="m" style="display:table-row">a</span><span class="m" style="display:table-row">b</span><p class="m" style="margin:0">z</p></div>' =>
        [[0, 0, 10, 22], [0, 22, 10, 22], [10, 0, 10, 44]],
      '<div style="display:-webkit-box"><p class="m" style="margin:0">s</p><span class="m" style="display:ruby-base">qq</span></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 22]]
    )
  end

  it 'block children are items; `-webkit-box-flex` is both factors over the automatic basis, and there is no automatic minimum — the flexible item shrinks below its long word' do
    expect_boxes(
      '<div style="display:-webkit-box"><div class="m" style="width:200px">aa</div><div class="m" style="width:200px">bbbb</div></div>' =>
        [[0, 0, 200, 22], [200, 0, 200, 22]],
      '<div style="display:-webkit-box"><div class="m" style="width:200px;-webkit-box-flex:1">aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</div><div class="m" style="width:200px">bb</div></div>' =>
        [[0, 0, 100, 22], [100, 0, 200, 22]],
      '<div style="display:-webkit-box"><div class="m" style="-webkit-box-flex:1;width:50px">a</div><div class="m" style="-webkit-box-flex:3;width:50px">b</div></div>' =>
        [[0, 0, 100, 22], [100, 0, 200, 22]],
      '<div style="display:-webkit-box"><div class="m" style="-webkit-box-flex:1">a</div><div class="m" style="-webkit-box-flex:1">bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb</div></div>' =>
        [[0, 0, 7, 22], [7, 0, 293, 22]]
    )
  end

  it '`-webkit-box-pack`, `-webkit-box-align`, `-webkit-box-direction` and `-webkit-box-orient` — the row running the way the inline axis does (rtl)' do
    expect_boxes(
      '<div style="display:-webkit-box;-webkit-box-pack:center;-webkit-box-align:center;height:50px"><div class="m">aa</div><div class="m" style="font-size:32px;line-height:40px">bb</div></div>' =>
        [[121, 14, 19, 22], [140, 5, 38, 40]],
      '<div style="display:-webkit-box;-webkit-box-pack:end;-webkit-box-align:end;height:40px"><div class="m">aa</div><div class="m">bbbb</div></div>' =>
        [[242, 18, 19, 22], [262, 18, 38, 22]],
      '<div style="display:-webkit-box;-webkit-box-pack:justify"><div class="m">aa</div><div class="m">bbbb</div></div>' =>
        [[0, 0, 19, 22], [262, 0, 38, 22]],
      '<div style="display:-webkit-box;-webkit-box-align:baseline"><div class="m">aa</div><div class="m" style="font-size:32px;line-height:40px">bb</div></div>' =>
        [[0, 15, 19, 22], [19, 0, 38, 40]],
      '<div style="display:-webkit-box;-webkit-box-direction:reverse"><div class="m">aa</div><div class="m">bbbb</div></div>' =>
        [[281, 0, 19, 22], [242, 0, 38, 22]],
      '<div style="display:-webkit-box;direction:rtl"><div class="m">aa</div><div class="m">bbbb</div></div>' =>
        [[281, 0, 19, 22], [242, 0, 38, 22]],
      '<div style="display:-webkit-box;height:50px"><div class="m" style="margin:5px">a</div><div class="m">b</div></div>' =>
        [[5, 5, 10, 40], [20, 0, 10, 50]],
      '<div style="display:-webkit-box;-webkit-box-orient:vertical;height:100px;-webkit-box-pack:end;-webkit-box-align:center"><div class="m">a</div><div class="m" style="-webkit-box-flex:1">bb</div></div>' =>
        [[145, 0, 10, 22], [140, 22, 19, 78]],
      '<div style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-box-direction:reverse;height:60px"><div class="m">a</div><div class="m">bb</div></div>' =>
        [[0, 38, 300, 22], [0, 16, 300, 22]]
    )
  end

  it "an item of a horizontal box that declares no width is as wide as its content fits in the box, its min-content width at the least, whatever is beside it" do
    line, wrapped = 'words that go on past the end of the line', '<p class="m" style="margin:0">words that go on past the end of the line</p>'
    expect_boxes(
      "<div style='display:-webkit-box'>#{wrapped}</div>" =>
        [[0, 0, 300, 44]],
      "<div style='display:-webkit-box'>#{wrapped}#{wrapped}<p class='m' style='margin:0'>ab</p></div>" =>
        [[0, 0, 300, 44], [300, 0, 300, 44], [600, 0, 19, 44]],
      "<div style='display:-webkit-box'>#{line}<br>#{line}<p class='m' style='margin:0'>ab</p></div>" =>
        [[300, 0, 19, 88]],
      "<div style='display:-webkit-box'><p class='m' style='margin:0 10px;padding:0 5px'>#{line}</p></div>" =>
        [[10, 0, 280, 44]],
      "<div style='display:-webkit-box'><p class='m' style='margin:0;-webkit-box-flex:1'>#{line}</p><p class='m' style='margin:0;-webkit-box-flex:2'>#{line}</p></div>" =>
        [[0, 0, 200, 88], [200, 0, 100, 88]],
      "<div style='display:-webkit-box'><p class='m' style='margin:0'>#{'w' * 40} ab cd</p><p class='m' style='margin:0'>ab</p></div>" =>
        [[0, 0, 384, 44], [384, 0, 19, 44]],
      "<div style='display:-webkit-box;-webkit-box-pack:center'>#{wrapped}</div>" =>
        [[0, 0, 300, 44]],
      "<div style='display:-webkit-box;-webkit-box-orient:vertical;-webkit-box-align:start'>#{wrapped}<p class='m' style='margin:0'>ab</p></div>" =>
        [[0, 0, 300, 44], [0, 44, 19, 22]]
    )
  end

  it 'a `<br>` that is a part of a table breaks the line, in one and in a block' do
    expect_boxes(
      '<div style="display:-webkit-box"><br style="display:table-row"><i class="m">a</i></div>' =>
        [[0, 22, 10, 22]],
      '<div style="display:-webkit-box"><i class="m">a</i><br style="display:table-cell"><i class="m">b</i></div>' =>
        [[0, 0, 10, 22], [0, 22, 10, 22]],
      '<div><br style="display:table-row"><i class="m">a</i></div>' =>
        [[0, 22, 10, 22]],
      '<div><i class="m">a</i><br style="display:table-row"><br style="display:table-caption"><i class="m">b</i></div>' =>
        [[0, 0, 10, 22], [0, 44, 10, 22]],
      '<div><p style="margin:0">x</p><br style="display:table-cell"><p class="m" style="margin:0">b</p></div>' =>
        [[0, 44, 300, 22]]
    )
  end

  it '`-webkit-box-ordinal-group` orders the items, the anonymous one at the initial 1' do
    expect_boxes(
      '<div style="display:-webkit-box"><div class="m" style="-webkit-box-ordinal-group:3">a</div><div class="m" style="-webkit-box-ordinal-group:2">b</div>text</div>' =>
        [[48, 0, 10, 22], [38, 0, 10, 22]]
    )
  end

  it "flexbox's own properties do nothing on a legacy box — direction, justification, alignment, growth, order, wrapping — but the gap applies" do
    expect_boxes(
      '<div style="display:-webkit-box;flex-direction:column;justify-content:center;align-items:center;height:60px"><div class="m" style="flex-grow:1;align-self:end;order:-1">a</div><div class="m" style="order:-2">bb</div></div>' =>
        [[0, 0, 10, 60], [10, 0, 19, 60]],
      '<div style="display:-webkit-box;gap:20px;flex-wrap:wrap"><div class="m" style="width:200px">a</div><div class="m" style="width:200px">b</div></div>' =>
        [[0, 0, 200, 22], [220, 0, 200, 22]]
    )
  end

  it 'an out-of-flow child is no item; a float is one' do
    expect_boxes(
      '<div style="display:-webkit-box;position:relative"><div class="m" style="position:absolute;left:100px;top:5px">abs</div><div class="m" style="float:right;width:30px">fl</div><div class="m">c</div></div>' =>
        [[100, 5, 29, 22], [0, 0, 30, 22], [30, 0, 10, 22]]
    )
  end

  it '`-webkit-inline-box` is inline-level' do
    expect_boxes(
      '<div>xx <span class="m" style="display:-webkit-inline-box"><i class="m">a</i><div class="m">b</div></span> yy</div>' =>
        [[29, 0, 19, 22], [29, 0, 10, 22], [38, 0, 10, 22]]
    )
  end

  # The boxes paint, and take a hit, in the order of `-webkit-box-ordinal-group` (an item's `order` in a flex container):
  # `#a`, second in it, overlaps `#b` and is on top of it. Chrome and Firefox.
  it 'paints its items in the order of their ordinal group' do
    body = '<div style="display:-webkit-box;width:300px"><div id="a" style="-webkit-box-ordinal-group:2;width:50px;height:20px;margin-left:-30px"></div>' \
           '<div id="b" style="width:50px;height:20px"></div></div>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!doctype html><meta charset=utf-8><body style=\"margin:0\">#{body}"]] })
    session.visit '/'
    expect(session.evaluate_script('document.elementFromPoint(35, 10).id')).to eq('a')
  end
end
