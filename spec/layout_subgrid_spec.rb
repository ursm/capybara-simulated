# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# SUBGRIDS (CSS Grid 2 §9). Every figure is Chrome's and Firefox's of the same markup, to a pixel, where nothing else is said.
RSpec.describe 'subgrids' do
  # The subgrid's own items size its grid's tracks: "acts as if it was completely empty for track sizing purposes in the
  # subgridded dimension", its items "participat[ing] in the sizing of its parent grid".
  it 'sizes the tracks of a grid by the items of its subgrids' do
    expect_boxes(
      '<div class="m" style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid"><div class="m" style="width:40px;height:9px"></div><div class="m" style="width:10px"></div></div><div class="m"></div><div class="m" style="width:60px;height:9px"></div></div>' =>
        [[0, 0, 300, 18], [0, 0, 100, 9], [0, 0, 40, 9], [40, 0, 10, 9], [0, 9, 40, 9], [40, 9, 60, 9]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid"><div class="m" style="min-width:50px">a</div><div class="m">b</div></div><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid"><div class="m" style="min-width:90px">a</div><div class="m">b</div></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 90, 22], [90, 0, 210, 22], [0, 22, 300, 22], [0, 22, 90, 22], [90, 22, 210, 22]],
      '<div style="display:grid;grid-template-columns:repeat(3,1fr);gap:9px"><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid"><div class="m">a</div><div class="m">b<br>b</div><div class="m">c</div></div><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid"><div class="m">a<br>a</div><div class="m">b</div><div class="m">c</div></div><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid"><div class="m">a</div><div class="m">b</div><div class="m">c<br>c<br>c</div></div></div>' =>
        [[0, 0, 94, 172], [0, 0, 94, 44], [0, 53, 94, 44], [0, 106, 94, 66], [103, 0, 94, 172], [103, 0, 94, 44], [103, 53, 94, 44], [103, 106, 94, 66], [206, 0, 94, 172], [206, 0, 94, 44], [206, 53, 94, 44], [206, 106, 94, 66]],
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px;grid-template-columns:1fr 1fr"><div class="m" style="display:grid;grid-row:span 2;grid-template-rows:subgrid"><div class="m">a<br>a</div><div class="m">b</div></div><div class="m">x</div><div class="m">y</div></div>' =>
        [[0, 0, 150, 200], [0, 0, 150, 44], [0, 44, 150, 156], [150, 0, 150, 44], [150, 44, 150, 156]],
      '<div style="display:grid;grid-template-columns:20% 20% max-content;justify-content:start"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-column:span 3"><div class="m" style="width:50px;height:9px"></div><div class="m" style="width:74px;height:9px"></div></div></div>' =>
        [[0, 0, 120, 9], [0, 0, 50, 9], [60, 0, 74, 9]],
      '<div style="display:grid;grid-template-columns:repeat(3,1fr);gap:9px"><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid;row-gap:4px"><div class="m" style="align-self:center">a</div><div class="m">b<br>b</div></div><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid;row-gap:4px"><div class="m">a<br>a</div><div class="m">b</div><div class="m">c</div></div></div>' =>
        [[0, 0, 94, 118], [0, 11, 94, 22], [0, 48, 94, 44], [103, 0, 94, 118], [103, 0, 94, 44], [103, 48, 94, 44], [103, 96, 94, 22]],
      '<div style="display:grid"><div class="m" style="display:grid;height:120px"><div class="m" style="display:grid;grid-template-rows:subgrid"><div class="m" style="grid-row:span 3;padding:5px;direction:rtl;display:inline-grid;grid-template-columns:subgrid;grid-template-rows:auto 1fr;align-items:baseline"><div class="m" style="grid-column:span 3;margin:auto;margin:3px;writing-mode:vertical-lr;height:76px"></div><div class="m" style="overflow:hidden">aa bb</div><div class="m" style="grid-column:3;height:50%;overflow:hidden">a</div></div><div class="m">a b c</div></div></div></div>' =>
        [[0, 0, 300, 120], [0, 0, 300, 136], [0, 0, 300, 136], [8, 8, 284, 76], [5, 87, 290, 22], [5, 109, 290, 11], [0, 0, 300, 136]],
      '<div style="display:grid"><div class="m" style="display:grid;grid-template-columns:subgrid"><div class="m" style="display:grid;grid-template-columns:40px;grid-template-rows:subgrid;height:120px"><div class="m" style="height:50%">aa</div></div></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 300, 22], [0, 0, 40, 11]]
    )
  end

  # What it takes at its edges is "an extra layer of (potentially negative) margin to the items at those edges", and half
  # of what its own gap differs by one to the others.
  it 'takes the margins, borders and padding of a subgrid, and its gaps, out of the tracks round them' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;padding:0 7px 0 13px;border:1px solid;margin:0 3px"><div class="m" style="width:40px;height:9px"></div><div class="m" style="width:10px"></div></div><div class="m">c</div><div class="m">d</div></div>' =>
        [[3, 0, 72, 11], [17, 1, 40, 9], [57, 1, 10, 9], [0, 11, 57, 22], [57, 11, 21, 22]],
      '<div style="display:grid;grid-template-columns:auto auto auto;justify-content:start;column-gap:10px"><div class="m" style="display:grid;grid-column:span 3;grid-template-columns:subgrid;column-gap:30px"><div class="m" style="width:40px;height:9px"></div><div class="m" style="min-width:10px"></div><div class="m" style="width:20px"></div></div><div class="m">a</div><div class="m" style="width:60px">b</div><div class="m">c</div></div>' =>
        [[0, 0, 160, 9], [0, 0, 40, 9], [70, 0, 40, 9], [140, 0, 20, 9], [0, 9, 50, 22], [60, 9, 60, 22], [130, 9, 30, 22]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;row-gap:8px"><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid;row-gap:20px;padding:10px;border:1px solid"><div class="m">a</div><div class="m">b<br>b</div><div class="m">c</div></div><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid;row-gap:0;padding:5px"><div class="m">a<br>a</div><div class="m">b</div><div class="m">c</div></div></div>' =>
        [[0, 0, 150, 156], [11, 11, 128, 28], [11, 59, 128, 44], [11, 123, 128, 22], [150, 0, 150, 156], [155, 5, 140, 44], [155, 49, 140, 64], [155, 113, 140, 38]],
      '<div style="display:grid;grid-template-columns:auto auto auto;justify-content:space-between"><div class="m" style="display:grid;grid-column:span 3;grid-template-columns:subgrid;column-gap:10px"><div class="m" style="min-width:30px;height:9px"></div><div class="m" style="min-width:10px"></div><div class="m" style="min-width:20px"></div></div></div>' =>
        [[0, 0, 300, 9], [0, 0, 85, 9], [95, 0, 120, 9], [225, 0, 75, 9]]
    )
  end

  # "The subgrid is always stretched in its subgridded dimension(s): the align-self/justify-self properties on it are
  # ignored, as are any specified width/height constraints."
  it 'stretches a subgrid across the tracks it spans' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px 100px"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;width:50px;max-width:20px;justify-self:end"><div class="m">a</div><div class="m">d</div></div></div>' =>
        [[0, 0, 200, 22], [0, 0, 100, 22], [100, 0, 100, 22]],
      '<div style="display:grid;grid-template-columns:100px 100px;grid-template-rows:50px 60px"><div class="m" style="display:grid;grid-row:span 2;grid-template-rows:subgrid;height:20px;align-self:center"><div class="m" style="align-self:center">a</div><div class="m" style="align-self:end">d</div></div></div>' =>
        [[0, 0, 100, 110], [0, 14, 100, 22], [0, 88, 100, 22]],
      '<div style="display:grid;grid-template-columns:50px 50px"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;margin:0 -10px 0 auto"><div class="m">a</div><div class="m">b</div></div></div>' =>
        [[0, 0, 110, 22], [0, 0, 50, 22], [50, 0, 60, 22]]
    )
  end

  # "Each grid item's grid area is clamped to the subgrid's explicit grid", an automatically placed one's too.
  it 'has no implicit tracks in a subgrid' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="display:grid;grid-row:span 2;grid-template-rows:subgrid"><div class="m">a</div><div class="m">b</div><div class="m">c<br>c</div><div class="m">d</div></div><div class="m">x</div><div class="m">x</div></div>' =>
        [[0, 0, 150, 66], [0, 0, 150, 22], [0, 22, 150, 44], [0, 22, 150, 44], [0, 22, 150, 44], [150, 0, 150, 22], [150, 22, 150, 44]],
      '<div style="display:grid;grid-template-columns:100px 90px 50px"><div class="m" style="display:grid;grid-column:2/4;grid-template-columns:subgrid"><div class="m" style="grid-column:-2">a</div><div class="m" style="grid-column:5">b</div><div class="m" style="grid-column:1/9">c</div></div></div>' =>
        [[100, 0, 140, 66], [190, 0, 50, 22], [190, 22, 50, 22], [100, 44, 140, 22]],
      '<div style="display:grid;grid-template-columns:50px 60px 70px"><div class="m" style="display:grid;grid-column:2/4;grid-template-columns:subgrid;direction:rtl;padding-left:5px"><div class="m">a</div><div class="m">b</div></div></div>' =>
        [[50, 0, 130, 22], [110, 0, 70, 22], [55, 0, 55, 22]],
      '<div style="display:grid"><div class="m" style="display:grid;grid-template-columns:30px 1fr;grid-template-rows:subgrid;grid-auto-flow:column"><div class="m" style="width:20px;height:41px;grid-column:1"></div><div class="m" style="width:30px;height:6px"></div><div class="m" style="width:24px;height:12px;grid-column:1"></div><div class="m" style="width:57px;height:32px;grid-row:span 2"></div></div></div>' =>
        [[0, 0, 300, 41], [0, 0, 20, 41], [30, 0, 30, 6], [0, 0, 24, 12], [243, 0, 57, 32]],
      '<div style="display:grid"><div class="m" style="display:grid;grid-template-columns:auto auto;grid-template-rows:subgrid;justify-content:start"><div class="m" style="width:28px;height:28px"></div><div class="m" style="width:67px;height:32px;grid-row:span 2"></div><div class="m" style="width:35px;height:12px"></div><div class="m" style="width:19px;height:15px"></div></div></div>' =>
        [[0, 0, 300, 32], [0, 0, 28, 28], [35, 0, 67, 32], [0, 0, 35, 12], [0, 0, 19, 15]]
    )
  end

  # "The subgridded lines automatically receive the explicitly-assigned line names specified on the corresponding lines of
  # the parent grid", an area's clamped to the subgrid, beside its own.
  it 'names the lines of a subgrid as its grid does' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:[full-start] 20px [content-start] 1fr [content-end] 30px [full-end]"><div class="m" style="display:grid;grid-column:full;grid-template-columns:subgrid"><div class="m" style="grid-column:content">a</div><div class="m" style="grid-column:full">b</div><div class="m" style="grid-column:content-end">c</div></div></div>' =>
        [[0, 0, 300, 66], [20, 0, 250, 22], [0, 22, 300, 22], [270, 44, 30, 22]],
      %(<div style="display:grid;grid-template-columns:20px 100px 40px 60px;grid-template-areas:'gutter info info photos'"><div class="m" style="display:grid;grid-column:2/-1;grid-template-columns:subgrid"><div class="m" style="display:grid;grid-column:2/-1;grid-template-columns:subgrid"><div class="m" style="grid-column:info">a</div><div class="m" style="grid-column:photos">b</div></div></div></div>) =>
        [[20, 0, 200, 22], [120, 0, 100, 22], [120, 0, 40, 22], [160, 0, 60, 22]],
      '<div style="display:grid;grid-template-columns:50px 60px 70px"><div class="m" style="display:grid;grid-column:1/4;grid-template-columns:subgrid [a] [b] [c d] [e]"><div class="m" style="grid-column:b/d">a</div><div class="m" style="grid-column:c/e">b</div></div></div>' =>
        [[0, 0, 180, 22], [50, 0, 60, 22], [110, 0, 70, 22]],
      '<div style="display:grid;grid-template-columns:50px 60px 70px 40px"><div class="m" style="display:grid;grid-column:1/5;grid-template-columns:subgrid [x] repeat(auto-fill,[a] [b]) [z]"><div class="m" style="grid-column:a 2/z">a</div><div class="m" style="grid-column:b">b</div></div></div>' =>
        [[0, 0, 220, 44], [180, 0, 40, 22], [110, 22, 70, 22]]
    )
  end

  # "The grid items of subgrids participate in alignment, including baseline alignment, together with their parent grid's
  # items" (§9, §11). Chrome's figures; Firefox aligns a subgrid's items among themselves alone.
  it 'aligns the items of a subgrid with its grid by their baselines' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:100px 100px"><div class="m" style="align-self:last baseline;padding-bottom:9px">q</div><div class="m" style="display:grid;grid-row:1/3;grid-template-rows:subgrid;align-items:last baseline"><div class="m">a<br>a</div><div class="m">b</div></div></div>' =>
        [[100, 22, 100, 31], [0, 0, 100, 75], [0, 0, 100, 44], [0, 53, 100, 22]],
      '<div style="display:grid;grid-template-columns:100px 100px;grid-template-rows:80px 80px"><div class="m" style="align-self:baseline;padding-top:9px">q</div><div class="m" style="display:grid;grid-row:1/3;grid-template-rows:subgrid;align-items:baseline;padding-top:3px"><div class="m">a<br>a</div><div class="m">b</div></div></div>' =>
        [[100, 0, 100, 31], [0, 0, 100, 160], [0, 9, 100, 44], [0, 80, 100, 22]],
      '<div style="display:grid;grid-template-columns:100px 100px;align-items:baseline"><div class="m" style="display:grid;grid-row:span 2;grid-template-rows:subgrid;align-items:baseline"><div class="m" style="padding-top:15px">a</div><div class="m">d</div></div><div class="m">x</div><div class="m" style="padding-top:7px">y</div></div>' =>
        [[0, 0, 100, 66], [0, 0, 100, 37], [0, 44, 100, 22], [100, 15, 100, 22], [100, 37, 100, 29]]
    )
  end

  # A change in one subgrid moves the items of the next, through the tracks they share: the ones it was laid out in are no
  # longer its own.
  it 'lays a subgrid out again where the tracks it shares are other sizes' do
    html = <<~HTML
      <!doctype html><style>body { margin: 0; font: 16px/22px monospace } section { display: grid; grid-row: span 2; grid-template-rows: subgrid }</style>
      <div style="display: grid; grid-template-columns: 1fr 1fr">
        <section><p style="margin: 0" id="a">a</p><p style="margin: 0">b</p></section>
        <section><p style="margin: 0">a</p><p style="margin: 0" id="d">b</p></section>
      </div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    top = -> { session.evaluate_script("document.getElementById('d').getBoundingClientRect().y") }
    expect(top.call).to eq(22)
    session.execute_script("document.getElementById('a').innerHTML = 'a<br>a<br>a'")
    expect(top.call).to eq(66)
    session.execute_script("document.getElementById('a').textContent = 'a'")
    expect(top.call).to eq(22)
  end

  # What it takes at an edge the track there has room for by itself, whatever is in it: Chrome and Firefox, and what the CSS WG
  # resolved to simplify §9 to (csswg-drafts #7465). The text still has "a hypothetical item" stand for it where that track
  # is empty, as large as the closest item with the edge added, its span "inflated by the number of empty tracks between it
  # and the relevant subgrid's edge(s)" — where one of those is flexible or fixed, the others take none of it, and the item
  # lies over the padding.
  it 'has room for the edges of a subgrid in the tracks at them' do
    expect_boxes(
      '<div class="m" style="display:grid;grid-template-columns:auto 1fr auto"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-column:1/-1;padding:0 16px"><span class="m">aa</span><span class="m">bb</span></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 300, 22], [16, 0, 19, 22], [35, 0, 249, 22]],
      '<div class="m" style="display:grid;height:200px;grid-template-rows:1fr auto auto"><div class="m" style="display:grid;grid-row:span 3;grid-template-rows:subgrid;padding:20px 0"><div class="m">a</div></div></div>' =>
        [[0, 0, 300, 200], [0, 0, 300, 200], [0, 20, 300, 160]],
      '<div class="m" style="display:grid;grid-template-rows:30px auto"><div class="m" style="display:grid;grid-template-rows:subgrid;grid-row:span 2;padding:5px"><div class="m">a<br>b<br>c</div></div></div>' =>
        [[0, 0, 300, 35], [0, 0, 300, 35], [5, 5, 290, 25]],
      '<div class="m" style="display:inline-grid;grid-template-columns:40px auto"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;padding:5px"><div class="m">aaaaaaaaaa</div></div></div>' =>
        [[0, 0, 45, 32], [0, 0, 45, 32], [5, 5, 35, 22]],
      '<div class="m" style="display:inline-grid;grid-template-columns:auto auto"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;padding:20px"></div><div class="m">a</div></div>' =>
        [[0, 0, 40, 62], [0, 0, 40, 40], [0, 40, 20, 22]],
      '<div class="m" style="display:grid;grid-template:auto auto/auto auto"><div class="m" style="display:grid;grid-column:2;grid-row:span 2;grid-template-rows:subgrid;padding:20px 0"></div><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 64], [155, 0, 145, 42], [0, 20, 155, 22], [0, 42, 155, 22]],
      '<div class="m" style="display:inline-grid;grid-template-columns:auto auto auto;column-gap:10px"><div class="m" style="display:grid;grid-column:span 3;grid-template-columns:subgrid;padding:0 20px;column-gap:30px"><div class="m" style="grid-column:2">aa</div></div><div class="m">b</div><div class="m">b</div><div class="m">b</div></div>' =>
        [[0, 0, 99, 44], [0, 0, 99, 22], [40, 0, 19, 22], [0, 22, 20, 22], [30, 22, 39, 22], [79, 22, 20, 22]],
      '<div class="m" style="display:grid"><div class="m" style="display:grid;grid-template-rows:subgrid;grid-row:span 3;padding:9px"><div class="m" style="grid-area:1/1;height:38px"></div><div class="m" style="grid-area:1/2/span 2;height:43px"></div><div class="m" style="grid-area:2/3/span 2;height:5px"></div></div></div>' =>
        [[0, 0, 300, 64], [0, 0, 300, 64], [9, 9, 94, 38], [103, 9, 94, 43], [197, 47, 94, 5]]
    )
  end

  # A vertical item of a subgrid breaks its lines in the height its row is known to have (CSS Grid 2 §12.1 step 1), which is
  # how wide it makes the column: three lines of `aa bb cc dd ee` in 60px. Chrome's and Firefox's figures.
  it 'sizes a column by a vertical item of a subgrid with rows of its own' do
    expect_boxes(
      '<div class="m" style="display:inline-grid"><div class="m" style="display:grid;grid-template-columns:subgrid;height:60px"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div></div></div>' =>
        [[0, 0, 66, 60], [0, 0, 66, 60], [0, 0, 66, 60]],
      '<div class="m" style="display:inline-grid"><div class="m" style="display:grid;grid-template-columns:subgrid;height:60px;grid-template-rows:1fr"><div class="m" style="writing-mode:vertical-rl;justify-self:baseline">aa bb cc dd ee</div></div></div>' =>
        [[0, 0, 66, 60], [0, 0, 66, 60], [0, 0, 66, 60]]
    )
  end

  # …and in the rows the subgrid sizes itself, `1fr` ones of a height it is known to have, through a subgrid of it too (WPT's
  # standalone-axis-size-010 and -011) — a row not sized yet being "infinite" there: one line. Chrome's figures; Firefox has
  # the last one's, the first grid 44 wide, and the second 22, its subgrids going past it.
  it 'sizes a column by a vertical item of a subgrid in the flexible rows of its own' do
    expect_boxes(
      '<div class="m" style="display:inline-grid"><div class="m" style="display:grid;grid-template-columns:subgrid;height:100px;grid-template-rows:repeat(4,1fr)"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div></div></div>' =>
        [[0, 0, 110, 100], [0, 0, 110, 100], [0, 0, 110, 25]],
      '<div class="m" style="display:inline-grid"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-template-rows:100px"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-template-rows:repeat(4,1fr)"><div class="m" style="writing-mode:vertical-lr">aa bb cc dd ee</div></div></div></div>' =>
        [[0, 0, 110, 100], [0, 0, 110, 100], [0, 0, 110, 100], [0, 0, 110, 25]],
      '<div class="m" style="display:inline-grid;height:100px"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-template-rows:repeat(2,1fr)"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div></div></div>' =>
        [[0, 0, 22, 100], [0, 0, 22, 269], [0, 0, 22, 134]]
    )
  end

  # …and where an item beside it has a row its own content sizes: in the rows known before that, then in those the subgrid
  # comes to, a subgrid of it in its own. Chrome's and Firefox's figures (Firefox's last grid 32 wide, the item one line).
  it 'sizes a column by a vertical item of a subgrid in the rows its other items make' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;height:60px"><div class="m" style="writing-mode:vertical-rl;height:50%">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 120, 60], [0, 0, 110, 30], [110, 0, 10, 60]],
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;grid-template-rows:60px auto"><div class="m" style="writing-mode:vertical-rl;height:50%">aa bb cc dd ee</div><div class="m">x</div><div class="m">x</div></div></div>' =>
        [[0, 0, 120, 82], [0, 0, 110, 30], [110, 0, 10, 60], [0, 60, 110, 22]],
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;grid-template-rows:min-content"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 120, 22], [0, 0, 110, 22], [110, 0, 10, 22]],
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;height:60px;align-content:start"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 76, 60], [0, 0, 66, 60], [66, 0, 10, 60]],
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:grid;grid-template-columns:subgrid;grid-column:span 2;grid-template-rows:auto 30px"><div class="m">x</div><div class="m">x</div><div class="m" style="display:grid;grid-template-columns:subgrid;grid-column:span 2;grid-template-rows:min-content"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div></div></div>' =>
        [[0, 0, 120, 52], [0, 0, 110, 22], [110, 0, 10, 22], [0, 22, 120, 30], [0, 22, 110, 22], [110, 22, 10, 22]],
      '<div class="m" style="display:inline-grid;grid-template-columns:auto auto;grid-template-rows:60px"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 76, 60], [0, 0, 76, 60], [0, 0, 66, 60], [66, 0, 10, 60]]
    )
  end

  # …and a grid as wide as its content is asked in the rows its first columns make as well, one that is no subgrid's too.
  # Chrome's and Firefox's figures.
  it 'is as wide as its vertical items are in the rows it comes to' do
    expect_boxes(
      '<div class="m" style="display:grid;width:max-content;grid-template-columns:auto auto;grid-template-rows:min-content"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div>' =>
        [[0, 0, 120, 22], [0, 0, 110, 22], [110, 0, 10, 22]],
      '<div class="m" style="display:grid;width:max-content;grid-template-columns:auto auto;height:60px;align-content:start"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div>' =>
        [[0, 0, 76, 60], [0, 0, 66, 60], [66, 0, 10, 60]],
      '<div class="m" style="display:inline-grid;grid-template-columns:auto auto;grid-template-rows:auto;height:60px"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid"><div class="m" style="writing-mode:vertical-rl;max-height:min-content">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 120, 60], [0, 0, 120, 60], [0, 0, 110, 19], [110, 0, 10, 60]],
      '<div class="m" style="display:grid;width:max-content;grid-template-columns:auto auto"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid;height:60px;align-content:start"><div class="m" style="writing-mode:vertical-rl">aa bb cc dd ee</div><div class="m">x</div></div></div>' =>
        [[0, 0, 76, 60], [0, 0, 76, 60], [0, 0, 66, 60], [66, 0, 10, 60]]
    )
  end

  # An automatic span is one track, a subgrid's as any item's, in Chrome and Firefox — where the text takes it "from the
  # number of explicit tracks specified for that axis by its grid-template-* properties" (§9; "so the author doesn't have
  # to specify the span number in multiple places", its editors say of it, csswg-drafts #6905), here two.
  it 'spans one track however many lines it names' do
    inner = '<div class="m">a</div><div class="m">b</div>'
    expect_boxes(
      %(<div style="display:grid;grid-template-columns:50px 60px 70px"><div class="m" style="display:grid;grid-template-columns:subgrid [x] [y] [z]">#{inner}</div><div class="m">n</div></div>) =>
        [[0, 0, 50, 44], [0, 0, 50, 22], [0, 22, 50, 22], [50, 0, 60, 44]],
      %(<div style="display:grid;grid-template-columns:50px 60px 70px"><div class="m" style="display:grid;grid-column:span 2;grid-template-columns:subgrid [x] [y] [z]">#{inner}</div></div>) =>
        [[0, 0, 110, 22], [0, 0, 50, 22], [50, 0, 60, 22]]
    )
  end
end
