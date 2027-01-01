# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# Multi-column layout (css-multicol-1) and the fragmentation it is made of (css-break-3): what is in a container laid out
# in columns, a box a column ends in with a rectangle in each column it reaches.
#
# Every figure is Chrome 159's and Firefox's alike, to a pixel, in 16px/20px monospace (fonts.conf), but where noted.
RSpec.describe 'multi-column layout' do
  # The client rects of the `.m`s of each shape, on a page of its own.
  def expect_fragments(shapes)
    html = shapes.keys.map {|shape| "<section>#{shape}</section>" }.join
    got  = laid_out(html).evaluate_script(<<~JS)
      [...document.querySelectorAll('section')].map((s) => {
        const at = s.getBoundingClientRect();
        return [...s.querySelectorAll('.m')].map((m) => [...m.getClientRects()].map((r) => [r.x - at.x, r.y - at.y, r.width, r.height].map((v) => Math.round(v * 10) / 10)));
      })
    JS

    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # …and their heights alone.
  def heights_of(shapes)
    heights = laid_out(shapes.map {|shape| "<section>#{shape}</section>" }.join).evaluate_script(
      "[...document.querySelectorAll('section > .m')].map((m) => m.offsetHeight)"
    )
    shapes.zip(heights).to_h
  end

  def laid_out(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0; font: 16px/20px monospace } section { display: flow-root }</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  def columns(style, content) = %(<div class="m" style="width:400px;#{style}">#{content}</div>)
  def box(height, style = '') = %(<div class="m" style="height:#{height}px;#{style}"></div>)
  def solid(height) = box(height, 'contain:size')
  def spanner = box(10, 'column-span:all')
  def within(style, *content) = %(<div class="m" style="#{style}">#{content.join}</div>)
  # A flex row of two items, 120px and 60px tall.
  def row(style = '') = within("display:flex;#{style}", box(120, 'width:50px'), box(60, 'width:50px'))
  # Two columns of 190px, 210px apart, and two of 90px, 100px apart, in one of those;
  def two   = 'columns:2;gap:20px'
  def inner = 'columns:2;gap:10px'
  # …the first two filled one after the other to 100px.
  def fill = 'columns:2;gap:20px;column-fill:auto;height:100px'

  it 'has as many columns as fit, of the used width (§3.4)' do
    expect_fragments(
      columns('columns:3;gap:20px', box(30) * 3) =>
        [[[0, 0, 400, 30]], [[0, 0, 120, 30]], [[140, 0, 120, 30]], [[280, 0, 120, 30]]],
      columns('columns:120px;gap:20px', box(30) * 3) =>
        [[[0, 0, 400, 30]], [[0, 0, 120, 30]], [[140, 0, 120, 30]], [[280, 0, 120, 30]]],
      columns('columns:2 120px;gap:20px', box(30) * 2) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30]], [[210, 0, 190, 30]]],
      columns('columns:500px', box(30)) =>
        [[[0, 0, 400, 30]], [[0, 0, 400, 30]]],
      columns('columns:2', box(30) * 2) =>
        [[[0, 0, 400, 30]], [[0, 0, 192, 30]], [[208, 0, 192, 30]]],
      columns('columns:2;column-gap:10%', box(30) * 2) =>
        [[[0, 0, 400, 30]], [[0, 0, 180, 30]], [[220, 0, 180, 30]]]
    )
  end

  it 'goes from the right in a right-to-left container, and down in a vertical one' do
    expect_fragments(
      columns('columns:3;gap:20px;direction:rtl', %(#{box(30, 'width:40px')}#{box(30, 'width:40px')}#{box(30, 'width:40px')})) =>
        [[[0, 0, 400, 30]], [[360, 0, 40, 30]], [[220, 0, 40, 30]], [[80, 0, 40, 30]]],
      %(<div class="m" style="writing-mode:vertical-rl;height:220px;width:100px;columns:2;gap:20px;column-fill:auto"><div class="m" style="width:150px"></div></div>) =>
        [[[0, 0, 100, 220]], [[0, 0, 100, 100], [50, 120, 50, 100]]]
    )
  end

  it 'breaks a block over the columns, its border and padding at its own ends' do
    expect_fragments(
      columns('columns:3;gap:20px', box(90)) =>
        [[[0, 0, 400, 30]], [[0, 0, 120, 30], [140, 0, 120, 30], [280, 0, 120, 30]]],
      columns('columns:2;gap:20px', box(60, 'border:5px solid;padding:5px 0')) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40], [210, 0, 190, 40]]]
    )
  end

  it 'breaks between lines, and leaves two of a paragraph on each side where it can' do
    expect_fragments(
      # Text is a pixel up and a pixel taller than its line in Chrome; Firefox has the same lines
      columns('columns:2;gap:20px', %(<span class="m">l0</span><br><span class="m">l1</span><br><span class="m">l2</span><br><span class="m">l3</span><br><span class="m">l4</span>)) =>
        [[[0, 0, 400, 60]], [[0, -1, 19.2, 22]], [[0, 19, 19.2, 22]], [[0, 39, 19.2, 22]], [[210, -1, 19.2, 22]], [[210, 19, 19.2, 22]]],
      columns('columns:2;gap:20px', %(<p class="m" style="margin:0"><span class="m">l0</span><br><span class="m">l1</span><br><span class="m">l2</span></p>)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40], [210, 0, 190, 20]], [[0, -1, 19.2, 22]], [[0, 19, 19.2, 22]], [[210, -1, 19.2, 22]]],
      columns('columns:3;gap:20px', %(<p class="m" style="margin:0"><span class="m">l0</span><br><span class="m">l1</span><br><span class="m">l2</span><br><span class="m">l3</span></p>)) =>
        [[[0, 0, 400, 40]], [[0, 0, 120, 40], [140, 0, 120, 40]], [[0, -1, 19.2, 22]], [[0, 19, 19.2, 22]], [[140, -1, 19.2, 22]], [[140, 19, 19.2, 22]]]
    )
  end

  it 'drops the margins at a break' do
    expect_fragments(
      # the last margin counts to what is shared out: Chrome. Firefox: 100 tall
      columns('columns:2;gap:20px', %(#{box(40, 'margin:10px 0')}#{box(40, 'margin:10px 0')}#{box(40, 'margin:10px 0')}#{box(40, 'margin:10px 0')})) =>
        [[[0, 0, 400, 105]], [[0, 10, 190, 40]], [[0, 60, 190, 40]], [[210, 0, 190, 40]], [[210, 50, 190, 40]]]
    )
  end

  it 'keeps the last margin in a box with the padding after it (CSS Fragmentation 3 §4.1)' do
    card = %(<div class="m" style="padding:12px"><p class="m" style="margin:16px 0">text</p></div>)

    expect_fragments(
      columns('columns:2;gap:20px', card * 3) =>
        [[[0, 0, 400, 152]], [[0, 0, 190, 76]], [[12, 28, 166, 20]], [[0, 76, 190, 76]], [[12, 104, 166, 20]], [[210, 0, 190, 76]], [[222, 28, 166, 20]]]
    )
  end

  it 'keeps the padding of a box with the last box in it, one to be kept together or not' do
    kept = %(<div class="m" style="padding:12px">#{box(30, 'break-inside:avoid')}</div>)

    expect_fragments(
      columns('columns:2;gap:20px', kept * 3) =>
        [[[0, 0, 400, 108]], [[0, 0, 190, 54]], [[12, 12, 166, 30]], [[0, 54, 190, 54]], [[12, 66, 166, 30]], [[210, 0, 190, 54]], [[222, 12, 166, 30]]],
      columns('columns:2;gap:20px', %(<div class="m" style="padding:10px 0"><div style="padding:5px 0">#{box(20, 'margin:12px 0') * 2}</div></div>#{box(60)})) =>
        [[[0, 0, 400, 106]], [[0, 0, 190, 106]], [[0, 27, 190, 20]], [[0, 59, 190, 20]], [[210, 0, 190, 60]]],
      # (…where it does not fit, the box ends with what is in it: Chrome. Firefox does not break it)
      columns('columns:3;gap:20px;height:100px;column-fill:auto', %(#{box(20)}<div class="m" style="padding:30px">#{box(50)}</div>#{box(50)})) =>
        [[[0, 0, 400, 100]], [[0, 0, 120, 20]], [[140, 0, 120, 80], [280, 0, 120, 30]], [[170, 30, 60, 50]], [[280, 30, 120, 50]]]
    )
  end

  it 'keeps together what asks for it and what is of one piece' do
    expect_fragments(
      columns('columns:2;gap:20px', %(#{box(20)}<div class="m" style="break-inside:avoid">#{box(30) * 2}</div>#{box(20)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20]], [[0, 20, 190, 60]], [[0, 20, 190, 30]], [[0, 50, 190, 30]], [[210, 0, 190, 20]]],
      columns('columns:2;gap:20px', %(#{box(20)}<div class="m" style="break-inside:avoid-column">#{box(30) * 2}</div>#{box(20)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20]], [[0, 20, 190, 60]], [[0, 20, 190, 30]], [[0, 50, 190, 30]], [[210, 0, 190, 20]]],
      # Chrome; Firefox moves the third box to the second column whole, 50 tall
      columns('columns:2;gap:20px', %(#{box(30)}#{box(20, 'break-after:avoid')}#{box(30)}#{box(20)})) =>
        [[[0, 0, 400, 70]], [[0, 0, 190, 30]], [[0, 30, 190, 20]], [[0, 50, 190, 20], [210, 0, 190, 10]], [[210, 10, 190, 20]]],
      columns('columns:2;gap:20px', %(#{box(20)}<div class="m" style="overflow:hidden;height:60px"></div>#{box(20)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20]], [[0, 20, 190, 60]], [[210, 0, 190, 20]]],
      columns('columns:2;gap:20px', %(#{box(20)}<canvas class="m" width="50" height="60" style="display:block"></canvas>#{box(20)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20]], [[0, 20, 50, 60]], [[210, 0, 190, 20]]]
    )
  end

  it 'breaks beside a box to be kept together that overflows the one around it' do
    expect_fragments(
      columns('columns:2;gap:20px', %(#{box(20)}<div style="height:0">#{box(30, 'break-inside:avoid;overflow:clip')}</div>#{box(10)}#{box(70, 'break-inside:avoid')})) =>
        [[[0, 0, 400, 70]], [[0, 0, 190, 20]], [[0, 20, 190, 30]], [[0, 20, 190, 10]], [[210, 0, 190, 70]]],
      columns('columns:2;gap:20px', %(#{box(20)}<div style="height:0">#{box(30, 'break-inside:avoid')}</div>#{box(10)}#{box(70, 'break-inside:avoid')})) =>
        [[[0, 0, 400, 70]], [[0, 0, 190, 20]], [[0, 20, 190, 30]], [[0, 20, 190, 10]], [[210, 0, 190, 70]]],
      # (…in a column it has room in)
      columns('columns:2;gap:20px', %(<div style="height:0">#{box(60, 'break-inside:avoid')}</div>#{box(20)})) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 60]], [[0, 0, 190, 20]]]
    )
  end

  it 'balances boxes that are to be kept together' do
    expect_fragments(
      columns('columns:3;gap:20px', [50, 80, 30, 120, 60, 40, 90].map {|height| box(height, 'break-inside:avoid') }.join) =>
        [[[0, 0, 400, 180]], [[0, 0, 120, 50]], [[0, 50, 120, 80]], [[0, 130, 120, 30]], [[140, 0, 120, 120]], [[140, 120, 120, 60]], [[280, 0, 120, 40]], [[280, 40, 120, 90]]]
    )
  end

  it 'has nothing of what is not shown: a closed details, what a box clips' do
    details = %(<details class="m"><summary style="list-style:none">s</summary><div style="height:300px"></div></details>)

    expect_fragments(
      columns('columns:2;gap:20px', details * 2) =>
        [[[0, 0, 400, 20]], [[0, 0, 190, 20]], [[210, 0, 190, 20]]],
      columns('columns:2;gap:20px', %(#{box(60)}<div class="m" style="height:60px;overflow:clip"><div style="height:200px"></div></div>)) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 60]], [[210, 0, 190, 60]]],
      columns('columns:2;gap:20px', %(#{box(30)}<div class="m" style="contain:paint;height:50px"><div style="height:200px"></div></div>#{box(30)})) =>
        [[[0, 0, 400, 55]], [[0, 0, 190, 30]], [[0, 30, 190, 25], [210, 0, 190, 25]], [[210, 25, 190, 30]]],
      columns('columns:3;gap:20px', %(<div class="m" style="height:20px;overflow:clip;break-inside:avoid">a<br>b<br><span class="m">c</span></div>#{box(50)})) =>
        [[[0, 0, 400, 23.3]], [[0, 0, 120, 20]], [[0, 39, 9.6, 22]], [[0, 20, 120, 3.3], [140, 0, 120, 23.3], [280, 0, 120, 23.3]]],
      # (…though one too tall to be kept together is broken)
      columns('columns:2;gap:20px;height:80px;column-fill:auto', %(<div class="m" style="overflow:clip;break-inside:avoid"><div style="height:200px"></div></div>#{box(20)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 80], [210, 0, 190, 80], [420, 0, 190, 40]], [[420, 40, 190, 20]]],
      columns('columns:2;gap:20px', %(<div class="m" style="height:50px;padding:10px;overflow:clip"><div style="height:120px"></div></div>#{box(50)})) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 60], [210, 0, 190, 10]], [[210, 10, 190, 50]]]
    )
  end

  it 'breaks the box an inline one has around blocks into pieces a column wide' do
    expect_fragments(
      columns('columns:3;gap:20px', %(<span class="m">#{box(60)}</span>)) =>
        [[[0, 0, 400, 20]], [[0, 0, 0, 0], [0, 0, 120, 20], [140, 0, 120, 20], [280, 0, 120, 20], [280, 20, 0, 0]], [[0, 0, 120, 20], [140, 0, 120, 20], [280, 0, 120, 20]]]
    )
  end

  it 'ends a column with a box of no height, and one at its static position' do
    expect_fragments(
      columns('columns:2;gap:20px', %(#{box(60)}#{box(0)}<div class="m" style="position:absolute;width:20px;height:20px"></div>#{box(60)})) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 60]], [[0, 60, 190, 0]], [[0, 60, 20, 20]], [[210, 0, 190, 60]]],
      columns('columns:2;gap:20px', %(#{box(40)}<div class="m" style="height:0;overflow:hidden"><p style="height:50px"></p></div>#{box(40)})) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40]], [[0, 40, 190, 0]], [[210, 0, 190, 40]]],
      # (Chrome; Firefox makes the columns as tall as the text, 60)
      columns('columns:2;gap:20px', %(#{box(40)}<div class="m" style="height:0"><span class="m">abc</span></div>#{box(40)})) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40]], [[0, 40, 190, 0]], [[0, 39, 28.8, 22]], [[210, 0, 190, 40]]],
      # (…of more lines than one the column has no room for)
      columns('columns:2;gap:20px', %(#{box(40)}<div class="m" style="height:0;break-inside:avoid"><span class="m">a</span><br>b</div>)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40]], [[210, 0, 190, 0]], [[210, -1, 9.6, 22]]],
      # (…a box it is the first of starting there with it, in what room is left)
      columns('columns:2;gap:20px;height:100px;column-fill:auto', %(#{box(70)}<div class="m">#{box(0)}#{box(60, 'break-inside:avoid')}</div>)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[0, 70, 190, 30], [210, 0, 190, 60]], [[0, 70, 190, 0]], [[210, 0, 190, 60]]],
      # (…of the height it is given, where it is given one)
      columns('columns:2;gap:20px;height:100px;column-fill:auto', %(#{box(70)}<div class="m" style="height:80px">#{box(0)}#{box(60, 'break-inside:avoid')}</div>)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[0, 70, 190, 30], [210, 0, 190, 50]], [[0, 70, 190, 0]], [[210, 0, 190, 60]]],
      # (…but one on a line is with it)
      columns('columns:2;gap:20px', %(a<br>b<br><i class="m" style="position:absolute;width:20px;height:20px"></i>c<br>d)) =>
        [[[0, 0, 400, 40]], [[210, 0, 20, 20]]]
    )
  end

  it 'fills the columns one after the other, or balances them, in the height it has, and goes on past them' do
    expect_fragments(
      columns('columns:2;gap:20px;height:100px;column-fill:auto', box(60) * 2) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 60]], [[0, 60, 190, 40], [210, 0, 190, 20]]],
      columns('columns:2;gap:20px;height:100px', box(60) * 2) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 60]], [[210, 0, 190, 60]]],
      columns('columns:2;gap:20px;height:50px;column-fill:auto', box(180)) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 50], [210, 0, 190, 50], [420, 0, 190, 50], [630, 0, 190, 30]]],
      columns('columns:2;gap:20px;max-height:50px', box(140)) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 50], [210, 0, 190, 50], [420, 0, 190, 40]]]
    )
  end

  it 'spans all columns, the content before and after balanced by itself (§6)' do
    expect_fragments(
      columns('columns:2;gap:20px', %(#{box(40)}#{box(30, 'column-span:all')}#{box(60)})) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 30]], [[0, 50, 190, 30], [210, 50, 190, 30]]],
      columns('columns:2;gap:20px', %(#{box(40, 'margin-bottom:10px')}#{box(30, 'column-span:all;margin:15px 0')}#{box(60, 'margin-top:5px')})) =>
        [[[0, 0, 400, 117.5]], [[0, 0, 190, 25], [210, 0, 190, 15]], [[0, 40, 400, 30]], [[0, 90, 190, 27.5], [210, 85, 190, 32.5]]],
      columns('columns:2;gap:20px', %(<div class="m">#{box(40)}#{box(30, 'column-span:all')}#{box(60)}</div>)) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 50, 190, 30], [210, 50, 190, 30]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 30]], [[0, 50, 190, 30], [210, 50, 190, 30]]],
      columns('columns:2;gap:20px', %(<div class="m" style="height:100px">#{box(40)}#{box(30, 'column-span:all')}</div>)) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 50, 190, 30], [210, 50, 190, 30]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 30]]],
      columns('columns:2;gap:20px', %(<div class="m" style="display:flow-root">#{box(40)}#{box(30, 'column-span:all')}</div>)) =>
        [[[0, 0, 400, 35]], [[0, 0, 190, 35], [210, 0, 190, 35]], [[0, 0, 190, 35], [210, 0, 190, 5]], [[210, 5, 190, 30]]]
    )
  end

  it 'is as wide as its columns take where it shrinks to fit' do
    expect_fragments(
      %(<div class="m" style="columns:2;gap:20px;float:left"><div class="m" style="width:50px;height:20px"></div></div>) =>
        [[[0, 0, 120, 10]], [[0, 0, 50, 10], [70, 0, 50, 10]]],
      %(<div class="m" style="columns:70px 3;gap:20px;float:left"><div class="m" style="width:50px;height:20px"></div></div>) =>
        [[[0, 0, 250, 6.7]], [[0, 0, 50, 6.7], [90, 0, 50, 6.7], [180, 0, 50, 6.7]]]
    )
  end

  it 'places an out-of-flow box with its containing block' do
    expect_fragments(
      columns('columns:2;gap:20px', %(#{box(30)}<div class="m" style="position:relative;height:30px"><div class="m" style="position:absolute;top:5px;left:5px;width:10px;height:10px"></div></div>)) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30]], [[210, 0, 190, 30]], [[215, 5, 10, 10]]],
      columns('columns:2;gap:20px;position:relative', %(#{box(60)}<div class="m" style="position:absolute;bottom:0;right:0;width:10px;height:10px"></div>)) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30], [210, 0, 190, 30]], [[390, 20, 10, 10]]],
      columns('columns:2;gap:20px;position:relative', %(#{box(30)}#{box(20)}<div class="m" style="position:absolute;width:10px;height:10px"></div>)) =>
        [[[0, 0, 400, 25]], [[0, 0, 190, 25], [210, 0, 190, 5]], [[210, 5, 190, 20]], [[210, 25, 10, 10]]]
    )
  end

  it 'breaks a float, a flex column and a table between rows' do
    expect_fragments(
      columns('columns:2;gap:20px', %(<div class="m" style="float:left;width:50px;height:20px"></div>#{box(60)})) =>
        [[[0, 0, 400, 30]], [[0, 0, 50, 20]], [[0, 0, 190, 30], [210, 0, 190, 30]]],
      columns('columns:2;gap:20px', %(<div class="m" style="display:flex;flex-direction:column">#{box(30) * 2}</div>)) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30], [210, 0, 190, 30]], [[0, 0, 190, 30]], [[210, 0, 190, 30]]],
      # Chrome; Firefox breaks no `display: table` of its own rows, 60 tall
      columns('columns:2;gap:20px', %(<div class="m" style="display:table;width:100%"><div class="m" style="display:table-row"><div style="display:table-cell;height:30px"></div></div><div class="m" style="display:table-row"><div style="display:table-cell;height:30px"></div></div></div>)) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30], [210, 0, 190, 30]], [[0, 0, 190, 30]], [[210, 0, 190, 30]]]
    )
  end

  it 'breaks what goes on side by side each by itself (CSS Fragmentation 3 §4.4)' do
    expect_fragments(
      # (…each of the two broken between its own boxes, and the row as tall as the longer comes to)
      # (Firefox stretches no item of a row that grew: 20 of the first in the second column)
      columns(fill, box(40) + within('display:flex', within('width:50px', solid(50), solid(20)), within('width:50px', solid(30), solid(40))) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[0, 40, 190, 60], [210, 0, 190, 40]], [[0, 40, 50, 60], [210, 0, 50, 40]], [[0, 40, 50, 50]], [[210, 0, 50, 20]], [[50, 40, 50, 60], [260, 0, 50, 40]], [[50, 40, 50, 30]], [[260, 0, 50, 40]], [[210, 40, 190, 10]]],
      # (…all of it in the next column where one of them has no room to start)
      columns(fill, box(70) + within('display:flex', within('width:50px', solid(40)), within('width:50px', box(40)))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[210, 0, 190, 40]], [[210, 0, 50, 40]], [[210, 0, 50, 40]], [[260, 0, 50, 40]], [[260, 0, 50, 40]]],
      # (…a grid; Firefox breaks in no row of one that a column has room for)
      columns(fill, box(40) + within('display:grid;grid-template-columns:50px 50px', within('', solid(50), solid(20)), within('', solid(30), solid(40))) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[0, 40, 190, 60], [210, 0, 190, 40]], [[0, 40, 50, 60], [210, 0, 50, 40]], [[0, 40, 50, 50]], [[210, 0, 50, 20]], [[50, 40, 50, 60], [260, 0, 50, 40]], [[50, 40, 50, 30]], [[260, 0, 50, 40]], [[210, 40, 190, 10]]],
      # (…the cells of a table; Firefox breaks in no row of one that a column has room for)
      columns(fill, box(40) + within('display:table;width:100px', within('display:table-cell;width:50px;vertical-align:top', solid(50), solid(20)), within('display:table-cell;width:50px;vertical-align:top', solid(30), solid(40))) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[0, 40, 100, 60], [210, 0, 100, 40]], [[0, 40, 50, 60], [210, 0, 50, 40]], [[0, 40, 50, 50]], [[210, 0, 50, 20]], [[50, 40, 50, 60], [260, 0, 50, 40]], [[50, 40, 50, 30]], [[260, 0, 50, 40]], [[210, 40, 190, 10]]],
      # (…a float beside the box after it)
      columns(fill, box(40) + within('display:flow-root', within('float:left;width:50px', solid(50), solid(20)), box(30)) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[0, 40, 190, 60], [210, 0, 190, 20]], [[0, 40, 50, 60], [210, 0, 50, 20]], [[0, 40, 50, 50]], [[210, 0, 50, 20]], [[0, 40, 190, 30]], [[210, 20, 190, 10]]]
    )
  end

  it 'keeps a row of a table whole where it is at most half as tall as a column and as it is wide (CSS Tables 3 §6.1)' do
    expect_fragments(
      # (Firefox; Chrome breaks in every row)
      columns(fill, box(80) + within('display:table;width:50px', within('display:table-row', within('display:table-cell', box(50))))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[210, 0, 50, 50]], [[210, 0, 50, 50]], [[210, 0, 50, 50]], [[210, 0, 50, 50]]],
      # (Chrome; Firefox breaks in none)
      columns(fill, box(80) + within('display:table;width:50px', within('display:table-row', within('display:table-cell', box(51))))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 50, 20], [210, 0, 50, 31]], [[0, 80, 50, 20], [210, 0, 50, 31]], [[0, 80, 50, 20], [210, 0, 50, 31]], [[0, 80, 50, 20], [210, 0, 50, 31]]],
      # (…a break before a cell one before its row: Chrome)
      columns(fill, within('display:table;width:50px', within('display:table-row', within('display:table-cell', box(20))), within('display:table-row', within('display:table-cell;break-before:column', box(20))))) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [210, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]]],
      # (…and nothing in a table spans the columns: Firefox)
      columns(fill, within('display:table-row', within('width:50px;height:20px;column-span:all'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 20]], [[0, 0, 50, 20]]]
    )
  end

  it 'breaks a wall of cards between their rows and between the cards' do
    expect_fragments(
      columns('columns:3;gap:20px', within('margin-bottom:10px', solid(40), within('display:flex', box(20, 'width:20px;contain:size'), within('width:60px', solid(20), solid(20)))) * 4) =>
        [[[0, 0, 400, 130]], [[0, 0, 120, 80]], [[0, 0, 120, 40]], [[0, 40, 120, 40]], [[0, 40, 20, 20]], [[20, 40, 60, 40]], [[20, 40, 60, 20]], [[20, 60, 60, 20]], [[0, 90, 120, 40], [140, 0, 120, 40]], [[0, 90, 120, 40]], [[140, 0, 120, 40]], [[140, 0, 20, 20]], [[160, 0, 60, 40]], [[160, 0, 60, 20]], [[160, 20, 60, 20]], [[140, 50, 120, 80]], [[140, 50, 120, 40]], [[140, 90, 120, 40]], [[140, 90, 20, 20]], [[160, 90, 60, 40]], [[160, 90, 60, 20]], [[160, 110, 60, 20]], [[280, 0, 120, 80]], [[280, 0, 120, 40]], [[280, 40, 120, 40]], [[280, 40, 20, 20]], [[300, 40, 60, 40]], [[300, 40, 60, 20]], [[300, 60, 60, 20]]],
      columns('columns:3;gap:20px', within('margin-bottom:10px;break-inside:avoid', solid(40), within('display:flex', box(20, 'width:20px;contain:size'), within('width:60px', solid(20), solid(20)))) * 4) =>
        [[[0, 0, 400, 170]], [[0, 0, 120, 80]], [[0, 0, 120, 40]], [[0, 40, 120, 40]], [[0, 40, 20, 20]], [[20, 40, 60, 40]], [[20, 40, 60, 20]], [[20, 60, 60, 20]], [[0, 90, 120, 80]], [[0, 90, 120, 40]], [[0, 130, 120, 40]], [[0, 130, 20, 20]], [[20, 130, 60, 40]], [[20, 130, 60, 20]], [[20, 150, 60, 20]], [[140, 0, 120, 80]], [[140, 0, 120, 40]], [[140, 40, 120, 40]], [[140, 40, 20, 20]], [[160, 40, 60, 40]], [[160, 40, 60, 20]], [[160, 60, 60, 20]], [[140, 90, 120, 80]], [[140, 90, 120, 40]], [[140, 130, 120, 40]], [[140, 130, 20, 20]], [[160, 130, 60, 40]], [[160, 130, 60, 20]], [[160, 150, 60, 20]]]
    )
  end

  it 'takes the gap at a break, and leaves a margin of an item' do
    expect_fragments(
      # (Firefox ends the first piece with its row)
      columns(fill, box(60) + within('display:grid;row-gap:40px', box(20), box(30))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 60]], [[0, 60, 190, 40], [210, 0, 190, 30]], [[0, 60, 190, 20]], [[210, 0, 190, 30]]],
      # (Firefox leaves the rest of the gap)
      columns(fill, box(60) + within('display:flex;flex-wrap:wrap;row-gap:40px', box(20, 'width:100%'), box(30, 'width:100%'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 60]], [[0, 60, 190, 40], [210, 0, 190, 30]], [[0, 60, 190, 20]], [[210, 0, 190, 30]]],
      columns(fill, box(60) + within('display:flex;flex-wrap:wrap', box(20, 'width:100%'), box(30, 'width:100%;margin-top:40px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 60]], [[0, 60, 190, 40], [210, 0, 190, 50]], [[0, 60, 190, 20]], [[210, 20, 190, 30]]],
      # (…and starts a column at a forced one inside: Chrome)
      columns(fill, box(10) + within('display:grid;row-gap:40px', box(20), box(30, 'break-before:column'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 10]], [[0, 10, 190, 90], [210, 0, 190, 30]], [[0, 10, 190, 20]], [[210, 0, 190, 30]]]
    )
  end

  it 'goes on after a box of a height it is given where that ends, whatever is in it' do
    expect_fragments(
      columns(fill, box(30) + within('height:90px', solid(40), solid(50)) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 30]], [[0, 30, 190, 70], [210, 0, 190, 20]], [[0, 30, 190, 40]], [[210, 0, 190, 50]], [[210, 20, 190, 20]]],
      # (…what overflows it in the columns it reaches, the box of no height there)
      columns('columns:3;gap:20px;column-fill:auto;height:60px', box(20) + within('height:30px', box(130)) + box(20)) =>
        [[[0, 0, 400, 60]], [[0, 0, 120, 20]], [[0, 20, 120, 30], [140, 0, 120, 0], [280, 0, 120, 0]], [[0, 20, 120, 40], [140, 0, 120, 60], [280, 0, 120, 30]], [[0, 50, 120, 10], [140, 0, 120, 10]]],
      # (…before a spanner too)
      columns('columns:2;gap:20px', box(20) + within('height:20px', box(100)) + spanner + box(20)) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 20]], [[0, 20, 190, 20], [210, 0, 190, 0]], [[0, 20, 190, 40], [210, 0, 190, 60]], [[0, 60, 400, 10]], [[0, 70, 190, 10], [210, 70, 190, 10]]]
    )
  end

  it 'breaks before the end edge of a box with the float it is as tall as, and leaves an item its margin' do
    expect_fragments(
      columns(fill, box(40) + within('display:flow-root;border-bottom:2px solid', within('float:left;width:50px', box(28), box(32))) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[210, 0, 190, 62]], [[210, 0, 50, 60]], [[210, 0, 50, 28]], [[210, 28, 50, 32]], [[210, 62, 190, 20]]],
      # (…what is beside the float going on where that ends, not the box)
      columns(fill, box(50) + within('display:flow-root', within('float:left;width:50px', solid(30), solid(30), solid(30)), box(35), solid(30)) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 50]], [[0, 50, 190, 50], [210, 0, 190, 60]], [[0, 50, 50, 50], [210, 0, 50, 60]], [[0, 50, 50, 30]], [[210, 0, 50, 30]], [[210, 30, 50, 30]], [[0, 50, 190, 35]], [[210, 0, 190, 30]], [[210, 60, 190, 10]]],
      # (…a margin past the end of the column: Firefox; Chrome breaks before the row)
      columns(fill, box(30) + within('display:flex', within('width:50px;margin-bottom:20px', box(60)), box(90, 'width:50px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 30]], [[0, 30, 190, 70], [210, 0, 190, 20]], [[0, 30, 50, 70]], [[0, 30, 50, 60]], [[50, 30, 50, 70], [260, 0, 50, 20]]]
    )
  end

  it 'goes on after a row that broke as after any box' do
    tall = within('display:flex', box(120, 'width:50px'))

    expect_fragments(
      # (…one to be kept whole right after the row goes on in the next column by itself)
      columns(fill, tall + box(90, 'break-inside:avoid')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 20]], [[0, 0, 50, 100], [210, 0, 50, 20]], [[420, 0, 190, 90]]],
      columns('columns:3;gap:20px', within('display:flex;height:100px') + box(90, 'break-inside:avoid')) =>
        [[[0, 0, 400, 90]], [[0, 0, 120, 90], [140, 0, 120, 10]], [[280, 0, 120, 90]]],
      # (…one a negative margin takes up is as far above where the row ends)
      columns(fill, tall + box(30, 'margin-top:-10px')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 20]], [[0, 0, 50, 100], [210, 0, 50, 20]], [[210, 10, 190, 30]]],
      # (…and what overflows a box before the row stays where it is)
      columns(fill, within('height:20px', box(60)) + within('display:flex', box(110, 'width:50px')) + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 20]], [[0, 0, 190, 60]], [[0, 20, 190, 80], [210, 0, 190, 30]], [[0, 20, 50, 80], [210, 0, 50, 30]], [[210, 30, 190, 10]]]
    )
  end

  it 'leaves what comes before a row that broke, or is placed against the box it is in, where it is' do
    broken = [[[0, 0, 190, 60], [210, 0, 190, 60]], [[0, 0, 190, 60], [210, 0, 190, 60]], [[0, 0, 50, 60], [210, 0, 50, 60]], [[50, 0, 50, 60]]]

    expect_fragments(
      columns('columns:2;gap:20px', within('position:relative', row, box(15, 'position:absolute;top:30px;width:20px'))) =>
        [[[0, 0, 400, 60]], *broken, [[0, 30, 20, 15]]],
      columns('columns:2;gap:20px', within('position:relative', row, box(15, 'position:absolute;bottom:0;width:20px'))) =>
        [[[0, 0, 400, 60]], *broken, [[210, 45, 20, 15]]],
      columns('columns:2;gap:20px', within('position:relative', row, within('position:absolute;inset:0'))) =>
        [[[0, 0, 400, 60]], *broken, [[0, 0, 190, 60], [210, 0, 190, 60]]],
      # (…as tall as its insets leave it, whatever the row's break makes of the box)
      columns('columns:2;gap:20px', within('position:relative', row, within('position:absolute;top:10px;bottom:10px;right:0;width:20px'))) =>
        [[[0, 0, 400, 60]], *broken, [[170, 10, 20, 50], [380, 0, 20, 50]]],
      columns(fill, within('position:relative;margin-top:-12px', box(30), within('position:absolute;inset:0'))) =>
        [[[0, 0, 400, 100]], [[0, -12, 190, 30]], [[0, -12, 190, 30]], [[0, -12, 190, 30]]],
      columns('columns:2;gap:20px', within('position:relative;margin-top:-12px', box(30), within('position:absolute;inset:0')) + box(30)) =>
        [[[0, 0, 400, 24]], [[0, -12, 190, 30]], [[0, -12, 190, 30]], [[0, -12, 190, 30]], [[0, 18, 190, 6], [210, 0, 190, 24]]],
      # (…wholly above that box, up from its top)
      columns(fill, box(50) + within('position:relative', box(15, 'position:absolute;width:20px;bottom:calc(100% + 5px)'), solid(20) * 4)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 50]], [[0, 50, 190, 50], [210, 0, 190, 40]], [[0, 30, 20, 15]], [[0, 50, 190, 20]], [[0, 70, 190, 20]], [[210, 0, 190, 20]], [[210, 20, 190, 20]]],
      columns('columns:3;gap:20px', box(50) + within('position:relative', box(15, 'position:absolute;width:20px;bottom:100%'), solid(20) * 4) + solid(20) * 3) =>
        [[[0, 0, 400, 70]], [[0, 0, 120, 50]], [[0, 50, 120, 20], [140, 0, 120, 60]], [[0, 35, 20, 15]], [[0, 50, 120, 20]], [[140, 0, 120, 20]], [[140, 20, 120, 20]], [[140, 40, 120, 20]], [[280, 0, 120, 20]], [[280, 20, 120, 20]], [[280, 40, 120, 20]]],
      # (…before the first column of a box it is in that is out of flow too; Firefox has a piece of the first box there as well)
      columns(fill, within('transform:translateX(0)', box(150), within('position:absolute;width:20px;height:150px', within('position:fixed;top:0;width:20px;height:150px')))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 50]], [[0, 0, 190, 100], [210, 0, 190, 50]], [[210, 50, 20, 50], [420, 0, 20, 100]], [[0, 0, 20, 100], [210, 0, 20, 50]]],
      # (…one placed against a box around the container is across where its static position is)
      within('position:relative;width:400px', columns('columns:2;gap:20px', box(120) + box(10, 'position:absolute;bottom:0;width:20px'))) =>
        [[[0, 0, 400, 60]], [[0, 0, 400, 60]], [[0, 0, 190, 60], [210, 0, 190, 60]], [[210, 50, 20, 10]]],
      # (…a row a negative margin takes up beside what is before it)
      columns(fill, box(80) + row('margin-top:-30px')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 50, 190, 50], [210, 0, 190, 70]], [[0, 50, 50, 50], [210, 0, 50, 70]], [[50, 50, 50, 50], [260, 0, 50, 10]]],
      columns(fill, box(20) + box(40) + row('margin-top:-30px')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 20]], [[0, 20, 190, 40]], [[0, 30, 190, 70], [210, 0, 190, 50]], [[0, 30, 50, 70], [210, 0, 50, 50]], [[50, 30, 50, 60]]]
    )
  end

  it 'has a box a negative margin takes up beside a row that did not break where it would be after any box' do
    expect_fragments(
      columns(fill, within('display:flex', box(100, 'width:50px'), box(20, 'width:50px')) + box(20, 'contain:size;margin-top:-10px')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[0, 0, 50, 100]], [[50, 0, 50, 20]], [[210, 0, 190, 20]]],
      # (…a row in gutters)
      columns('columns:2;gap:20px', within('display:flex;margin:-6px', within('width:50px;padding:6px', box(80)), within('width:50px;padding:6px', box(40))) + solid(80)) =>
        [[[0, 0, 400, 86]], [[-6, -6, 202, 92]], [[-6, -6, 62, 92]], [[0, 0, 50, 80]], [[56, -6, 62, 92]], [[62, 0, 50, 40]], [[210, 0, 190, 80]]],
      # (…and one to be kept together goes on whole after a row that broke)
      columns('columns:3;gap:20px', row + box(30, 'margin-top:-10px;break-inside:avoid') + box(40)) =>
        [[[0, 0, 400, 70]], [[0, 0, 120, 70], [140, 0, 120, 50]], [[0, 0, 50, 70], [140, 0, 50, 50]], [[50, 0, 50, 60]], [[140, 40, 120, 30]], [[280, 0, 120, 40]]],
      columns('columns:3;gap:20px', row + box(60, 'margin-top:-20px;break-inside:avoid')) =>
        [[[0, 0, 400, 60]], [[0, 0, 120, 60], [140, 0, 120, 60]], [[0, 0, 50, 60], [140, 0, 50, 60]], [[50, 0, 50, 60]], [[280, 0, 120, 60]]]
    )
  end

  it 'has what is past the end of a box in pieces, or above its start, past or above that' do
    broken = [[[0, 20, 190, 70], [210, 0, 190, 50]], [[0, 20, 190, 70], [210, 0, 190, 50]], [[0, 20, 50, 70], [210, 0, 50, 50]], [[50, 20, 50, 60]]]

    expect_fragments(
      columns('columns:2;gap:20px', box(20) + within('position:relative', row, box(15, 'position:absolute;bottom:-8px;width:20px')) + box(40)) =>
        [[[0, 0, 400, 90]], [[0, 0, 190, 20]], *broken, [[210, 43, 20, 15]], [[210, 50, 190, 40]]],
      columns('columns:2;gap:20px', box(20) + within('position:relative', row, box(15, 'position:absolute;top:100%;width:20px')) + box(40)) =>
        [[[0, 0, 400, 90]], [[0, 0, 190, 20]], *broken, [[210, 50, 20, 15]], [[210, 50, 190, 40]]],
      # (…at its static position; Firefox has a piece of the box there too)
      columns(fill, within('position:relative', solid(120), box(15, 'position:absolute;width:20px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 120]], [[0, 0, 190, 120]], [[210, 20, 20, 15]]],
      # (…an item taller than its line, after a row that broke)
      columns(fill, within('display:flex', box(150, 'width:50px'), box(20, 'width:50px')) + within('display:flex;align-items:flex-end;height:20px', box(40, 'width:50px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 50]], [[0, 0, 50, 100], [210, 0, 50, 50]], [[50, 0, 50, 20]], [[210, 50, 190, 20]], [[210, 30, 50, 40]]],
      # (…an empty box that ends one with padding ends in the column that one does)
      columns('columns:3;gap:20px', within('padding-bottom:8px', box(80), box(0, 'margin-top:10px')) + solid(20) * 4) =>
        [[[0, 0, 400, 60]], [[0, 0, 120, 60], [140, 0, 120, 38]], [[0, 0, 120, 60], [140, 0, 120, 20]], [[140, 30, 120, 0]], [[140, 38, 120, 20]], [[280, 0, 120, 20]], [[280, 20, 120, 20]], [[280, 40, 120, 20]]],
      # (…and an empty box below a margin that goes out of the one around it is no more of that; Firefox's columns are 50 tall)
      columns('columns:2;gap:20px', box(30) + within('', box(20), box(20, 'margin:16px 0'), box(0))) =>
        [[[0, 0, 400, 51]], [[0, 0, 190, 30]], [[0, 30, 190, 21], [210, 0, 190, 20]], [[0, 30, 190, 20]], [[210, 0, 190, 20]], [[210, 36, 190, 0]]]
    )
  end

  it 'goes on after a row where its longest item ends' do
    expect_fragments(
      columns('columns:2;gap:20px', within('display:flex', within('width:50px', box(120)), within('width:50px;margin-top:-10px', box(60))) + box(20)) =>
        [[[0, 0, 400, 70]], [[0, 0, 190, 70], [210, 0, 190, 50]], [[0, 0, 50, 70], [210, 0, 50, 50]], [[0, 0, 50, 70], [210, 0, 50, 50]], [[50, -10, 50, 80], [260, 0, 50, 50]], [[50, -10, 50, 60]], [[210, 50, 190, 20]]],
      columns('columns:2;gap:20px', within('display:flex;height:70px', within('width:50px'), box(100, 'width:50px;align-self:center')) + box(20)) =>
        [[[0, 0, 400, 45]], [[0, 0, 190, 45], [210, 0, 190, 25]], [[0, 0, 50, 45], [210, 0, 50, 25]], [[50, -15, 50, 60], [260, 0, 50, 40]], [[210, 25, 190, 20]]],
      # (…beside one longer than its column, which is of one piece; Chrome goes on after it with nothing of the row)
      columns(fill, within('display:flex', within('width:50px', solid(130)), within('width:50px')) + box(40)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 130], [210, 0, 190, 30]], [[0, 0, 50, 130]], [[0, 0, 50, 130]], [[50, 0, 50, 100], [260, 0, 50, 30]], [[210, 30, 190, 40]]]
    )
  end

  it 'breaks a row by where its items are in it' do
    expect_fragments(
      # (…an item in the middle of its line starts in the next column by itself; Firefox's row is as much longer)
      columns(fill, box(50) + within('display:flex;align-items:center', box(24, 'width:24px;contain:size'), box(80, 'width:50px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 50]], [[0, 50, 190, 50], [210, 0, 190, 30]], [[210, 0, 24, 24]], [[24, 50, 50, 50], [234, 0, 50, 30]]],
      # (…and one at its end is no taller than it is)
      columns(fill, box(20) + within('display:flex;align-items:flex-end', within('width:50px', box(28)), box(150, 'width:50px'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 20]], [[0, 20, 190, 80], [210, 0, 190, 70]], [[210, 42, 50, 28]], [[210, 42, 50, 28]], [[50, 20, 50, 80], [260, 0, 50, 70]]],
      # (…the padding below the taller of two goes with it)
      columns('columns:3;gap:20px', within('display:flex;padding:8px', solid(60), box(20))) =>
        [[[0, 0, 400, 76]], [[0, 0, 120, 76]], [[8, 8, 0, 60]], [[8, 8, 0, 20]]],
      # (…an item as tall as its line leaves out no margin in it at a break, another does; Firefox's row there is 111 tall)
      columns(fill, within('display:flex', within('width:50px', solid(90), box(5, 'margin-bottom:16px'))) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 11]], [[0, 0, 50, 100], [210, 0, 50, 11]], [[0, 0, 50, 90]], [[0, 90, 50, 5]], [[210, 11, 190, 20]]],
      columns(fill, within('display:flex;align-items:center', within('width:50px', solid(90), box(5, 'margin-bottom:16px')), box(20, 'width:50px')) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[0, 0, 50, 100]], [[0, 0, 50, 90]], [[0, 90, 50, 5]], [[50, 45.5, 50, 20]], [[210, 0, 190, 20]]],
      # (…but not one of a grid, which moves with its row)
      columns(fill, box(80) + within('display:grid;grid-template-columns:50px 50px;align-items:center', box(40), solid(20))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[210, 0, 190, 40]], [[210, 0, 50, 40]], [[260, 10, 50, 20]]],
      # (…nor one of a box to be kept whole; Firefox's text is 16px wide)
      columns('columns:2;gap:20px', within('break-inside:avoid;display:flex;align-items:baseline;margin-bottom:10px', solid(60), within('', 'a')) * 3) =>
        [[[0, 0, 400, 138]], [[0, 0, 190, 64]], [[0, 0, 0, 60]], [[0, 44, 9.6, 20]], [[0, 74, 190, 64]], [[0, 74, 0, 60]], [[0, 118, 9.6, 20]], [[210, 0, 190, 64]], [[210, 0, 0, 60]], [[210, 44, 9.6, 20]]],
      # (…and a line of them after a forced break starts with their margins: Chrome; Firefox's second item is 50px up)
      columns(fill, within('display:flex;flex-wrap:wrap', box(150, 'width:90px'), box(100, 'width:90px;margin-top:50px'), box(150, 'width:50px;margin-top:50px'), box(100, 'width:50px;margin-top:100px;break-before:column'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 100], [420, 0, 190, 100], [630, 0, 190, 100]], [[0, 0, 90, 100], [210, 0, 90, 50]], [[90, 50, 90, 50], [300, 0, 90, 50]], [[420, 50, 50, 50], [630, 0, 50, 100]], [[680, 0, 50, 100]]]
    )
  end

  it 'keeps a float whole, and starts nothing past the end of a column' do
    expect_fragments(
      # (…a box of no height around a float, to be kept whole; Firefox has a piece of it at the float's end too)
      columns('columns:2;gap:20px', within('break-inside:avoid', box(80, 'float:left;width:50px')) + box(20, 'clear:both')) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 0]], [[0, 0, 50, 80]], [[210, 0, 190, 20]]],
      # (…one in a margin a break takes)
      columns(fill, solid(100) + box(20, 'float:right;width:40px') + box(20, 'margin:10px 0')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[360, 0, 40, 20]], [[210, 0, 190, 20]]],
      # (…what overflows a box in one to be kept whole is no part of it)
      columns('columns:2;gap:20px', within('break-inside:avoid', within('height:30px', solid(20), solid(20))) + solid(30)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 30]], [[0, 0, 190, 30]], [[0, 0, 190, 20]], [[0, 20, 190, 20]], [[210, 0, 190, 30]]],
      # (…what starts at the end of a column that something of one piece makes longer, or past it)
      columns(fill, box(110, 'float:left;width:40px;contain:size') + box(100) + box(60)) =>
        [[[0, 0, 400, 100]], [[0, 0, 40, 110]], [[0, 0, 190, 100]], [[210, 0, 190, 60]]],
      columns(fill, solid(120) + box(40, 'margin-top:-15px') + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 120]], [[210, 0, 190, 40]], [[210, 40, 190, 10]]],
      # (…a box of no height after a spanner, below it)
      columns('columns:2;gap:20px', box(30) + spanner + box(0)) =>
        [[[0, 0, 400, 25]], [[0, 0, 190, 15], [210, 0, 190, 15]], [[0, 15, 400, 10]], [[0, 25, 190, 0]]]
    )
  end

  # (Chrome; Firefox forces no break to a column.)
  it 'starts a column at a break forced after what went on beside, and between rows' do
    filled = 'columns:3;gap:20px;column-fill:auto;height:100px'
    row    = ->(height, style = '') { within("display:table-row;#{style}", within('display:table-cell', box(height))) }

    expect_fragments(
      columns(filled, box(40) + within('display:flex;break-after:column', box(80, 'width:50px')) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 120, 40]], [[0, 40, 120, 60], [140, 0, 120, 20]], [[0, 40, 50, 60], [140, 0, 50, 20]], [[280, 0, 120, 20]]],
      columns(filled, box(40) + within('display:flow-root;break-after:column', box(80, 'float:left;width:50px')) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 120, 40]], [[0, 40, 120, 60], [140, 0, 120, 20]], [[0, 40, 50, 60], [140, 0, 50, 20]], [[280, 0, 120, 20]]],
      columns(filled, box(40) + box(80, 'float:left;width:50px') + box(20, 'break-before:column;clear:left')) =>
        [[[0, 0, 400, 100]], [[0, 0, 120, 40]], [[0, 40, 50, 60], [140, 0, 50, 20]], [[280, 0, 120, 20]]],
      # (…one after the box before comes ahead of the wait for the float: Firefox too)
      columns(filled, box(120, 'float:left;width:50px') + box(40, 'break-after:column') + box(20, 'clear:left') + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [140, 0, 50, 20]], [[0, 0, 120, 40]], [[140, 20, 120, 20]], [[140, 40, 120, 10]]],
      columns(filled, box(250, 'float:left;width:50px') + box(40, 'break-after:column') + box(20, 'clear:left') + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [140, 0, 50, 100], [280, 0, 50, 50]], [[0, 0, 120, 40]], [[280, 50, 120, 20]], [[280, 70, 120, 10]]],
      # (…and one a new block formatting context waits for, as wide as leaves it no room beside)
      columns(filled, box(120, 'float:left;width:50px') + box(40, 'break-after:column') + box(20, 'overflow:hidden;width:100px') + box(10)) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [140, 0, 50, 20]], [[0, 0, 120, 40]], [[140, 20, 100, 20]], [[140, 40, 120, 10]]],
      columns(fill, within('display:table;width:50px', row.(20), row.(20, 'break-before:column'))) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [210, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]]],
      columns(fill, within('display:table;width:50px', row.(20, 'break-after:column'), row.(20))) =>
        [[[0, 0, 400, 100]], [[0, 0, 50, 100], [210, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[0, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]], [[210, 0, 50, 20]]]
    )
  end

  # (Firefox forces no break to a column: alike where the first box fills its column, by Chrome where it doesn't.)
  it 'takes the floats after a box a break is forced after to the next column, and a block that clears them below' do
    float   = box(10, 'float:left;width:20px')
    cleared = box(10, 'clear:left')
    first   = ->(height) { box(height, 'break-after:column') }

    expect_fragments(
      columns(fill, first.(100) + float)               => [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[210, 0, 20, 10]]],
      columns(fill, first.(100) + float + box(10))     => [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[210, 0, 20, 10]], [[210, 0, 190, 10]]],
      columns(fill, first.(100) + float + cleared)     => [[[0, 0, 400, 100]], [[0, 0, 190, 100]], [[210, 0, 20, 10]], [[210, 10, 190, 10]]],
      columns(fill, first.(40) + float + cleared)      => [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[210, 0, 20, 10]], [[210, 10, 190, 10]]],
      columns(fill, first.(40) + 'x' + float + 'x<br>') => [[[0, 0, 400, 100]], [[0, 0, 190, 40]], [[210, 0, 20, 10]]]
    )
  end

  it 'balances boxes of a height they are given with what overflows them (Chrome: 249 tall)' do
    boxes = (0...20).map {|k| within("height:#{20 + k * 7 % 31}px", 'a<br>b') }.join

    expect(laid_out(columns('columns:3', boxes)).evaluate_script("document.querySelector('.m').getBoundingClientRect().height")).to eq(249)
  end

  it 'ends a box around a spanner with what is before it, and starts it again after' do
    expect_fragments(
      columns('columns:2;gap:20px', within('', box(40), spanner) + box(20)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 30, 190, 0]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 10]], [[0, 30, 190, 10], [210, 30, 190, 10]]],
      columns('columns:2;gap:20px', box(40) + within('', spanner, box(20))) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[210, 20, 190, 0], [0, 30, 190, 10], [210, 30, 190, 10]], [[0, 20, 400, 10]], [[0, 30, 190, 10], [210, 30, 190, 10]]],
      columns('columns:2;gap:20px', within('', solid(40), solid(20), spanner, box(20))) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 40], [210, 0, 190, 20], [0, 50, 190, 10], [210, 50, 190, 10]], [[0, 0, 190, 40]], [[210, 0, 190, 20]], [[0, 40, 400, 10]], [[0, 50, 190, 10], [210, 50, 190, 10]]]
    )
  end

  # (Chrome gives a box of 1e7px a piece for each column, up to the 2^25px a length may have, and Firefox does not answer.)
  it 'cuts a box of any length into so many columns and no more' do
    tall    = ['calc(infinity * 1px)', '3e9px', '1e7px']
    columns = ->(content) { %(<div style="width:300px;columns:3;gap:0;column-fill:auto;height:10px">#{content}</div>) }
    counts  = ->(content) { laid_out(columns.(content)).evaluate_script("[...document.querySelectorAll('.m')].map((e) => e.getClientRects().length)") }

    # (…what clears a float further down than a length without end is where that ends, and what is cut after them is cut)
    cleared = ->(h) { %(<div style="padding-bottom:#{h}"><div class="m" style="float:left"><div style="height:19px"></div><div style="height:40px;contain:size"></div></div></div><div class="m" style="clear:both"></div>) }
    expect(tall.map {|h| counts.(%(<div style="display:flex"><div>#{cleared.(h)}</div><div class="m" style="height:25px;width:5px"></div></div>)) }).to eq([[3, 1, 3]] * 3)
    expect(tall.map {|h| counts.(%(<div class="m" style="height:#{h}"></div>)) }).to all(match([be_between(1, 10_001)]))
    expect(counts.(%(<div style="display:flex">#{%(<div class="m" style="width:1px;height:1e7px"></div>) * 300}</div>)).sum).to be_between(300, 1 << 20)
  end

  # (…Firefox shares the content of the third, "auto" of no height, out among the columns another way: 35 tall.)
  it 'breaks a nested container with the columns it is in' do
    expect_fragments(
      columns(two, within(inner, box(40) * 2) + box(30)) =>
        [[[0, 0, 400, 35]], [[0, 0, 190, 35], [210, 0, 190, 5]], [[0, 0, 90, 35], [100, 0, 90, 5]], [[100, 5, 90, 30], [210, 0, 90, 5], [310, 0, 90, 5]], [[210, 5, 190, 30]]],
      columns(fill, box(70) + within(inner, box(40), box(80)) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[0, 70, 190, 30], [210, 0, 190, 30]], [[0, 70, 90, 30], [100, 70, 90, 10]], [[100, 80, 90, 20], [210, 0, 90, 30], [310, 0, 90, 30]], [[210, 30, 190, 20]]],
      columns(two, within("#{inner};column-fill:auto", box(40), box(80))) =>
        [[[0, 0, 400, 30]], [[0, 0, 190, 30], [210, 0, 190, 30]], [[0, 0, 90, 30], [100, 0, 90, 10]], [[100, 10, 90, 20], [210, 0, 90, 30], [310, 0, 90, 30]]],
      columns(fill, box(70) + within("#{inner};height:60px", box(20)) + box(20)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[0, 70, 190, 30], [210, 0, 190, 30]], [[0, 70, 90, 10], [100, 70, 90, 10]], [[210, 30, 190, 20]]],
      columns(fill, box(80) + within(inner, within('columns:3;gap:0', box(180)))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 190, 20], [210, 0, 190, 10]], [[0, 80, 90, 20], [100, 80, 90, 20], [210, 0, 90, 10], [310, 0, 90, 10]], [[0, 80, 30, 20], [30, 80, 30, 20], [60, 80, 30, 20], [100, 80, 30, 20], [130, 80, 30, 20], [160, 80, 30, 20], [210, 0, 30, 10], [240, 0, 30, 10], [270, 0, 30, 10], [310, 0, 30, 10], [340, 0, 30, 10], [370, 0, 30, 10]]],
      columns(fill, box(80) + within("#{inner};direction:rtl", box(100))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 190, 20], [210, 0, 190, 30]], [[100, 80, 90, 20], [0, 80, 90, 20], [310, 0, 90, 30], [210, 0, 90, 30]]],
      columns("#{fill};direction:rtl", box(80) + within(inner, box(100))) =>
        [[[0, 0, 400, 100]], [[210, 0, 190, 80]], [[210, 80, 190, 20], [0, 0, 190, 30]], [[310, 80, 90, 20], [210, 80, 90, 20], [100, 0, 90, 30], [0, 0, 90, 30]]],
      columns(fill, box(80) + within("#{inner};break-inside:avoid", box(100))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[210, 0, 190, 50]], [[210, 0, 90, 50], [310, 0, 90, 50]]],
      columns(fill, box(80) + within("#{inner};padding:10px 0;border:5px solid", box(100))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 190, 20], [210, 0, 190, 60]], [[5, 95, 85, 5], [100, 95, 85, 5], [215, 0, 85, 45], [310, 0, 85, 45]]],
      columns(fill, box(80) + within(inner, within('', box(40), box(40, 'break-before:column')))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 190, 20], [210, 0, 190, 20]], [[0, 80, 90, 20], [100, 80, 90, 20], [210, 0, 90, 20], [310, 0, 90, 20]], [[0, 80, 90, 20], [100, 80, 90, 20]], [[210, 0, 90, 20], [310, 0, 90, 20]]],
      columns(fill, %(<div class="m" style="display:flex">#{within("#{inner};width:190px", box(300))}</div>)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 50]], [[0, 0, 190, 100], [210, 0, 190, 50]], [[0, 0, 90, 100], [100, 0, 90, 100], [210, 0, 90, 50], [310, 0, 90, 50]]]
    )
  end

  it 'breaks a nested container with a spanner, and in it' do
    expect_fragments(
      columns(fill, box(80) + within(inner, box(20), spanner, box(60))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 80]], [[0, 80, 190, 20], [210, 0, 190, 30]], [[0, 80, 90, 10], [100, 80, 90, 10]], [[0, 90, 190, 10]], [[210, 0, 90, 30], [310, 0, 90, 30]]],
      columns(fill, box(70) + within(inner, box(60), spanner, box(20))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 70]], [[0, 70, 190, 30], [210, 0, 190, 20]], [[0, 70, 90, 30], [100, 70, 90, 30]], [[210, 0, 190, 10]], [[210, 10, 90, 10], [310, 10, 90, 10]]],
      columns(fill, box(90) + within(inner, box(40, 'column-span:all'), box(20))) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 90]], [[0, 90, 190, 10], [210, 0, 190, 40]], [[0, 90, 190, 10], [210, 0, 190, 30]], [[210, 30, 90, 10], [310, 30, 90, 10]]]
    )
  end

  # (…the first is Chrome's: Firefox balances the box alone, 37.5 tall.)
  it 'balances the last margin before a spanner with the content where the spanner is in the container itself' do
    expect_fragments(
      columns(two, box(30, 'margin-bottom:20px') + spanner + box(20)) =>
        [[[0, 0, 400, 45]], [[0, 0, 190, 25], [210, 0, 190, 5]], [[0, 25, 400, 10]], [[0, 35, 190, 10], [210, 35, 190, 10]]],
      columns('columns:1', box(30, 'margin-bottom:20px') + spanner + box(20)) =>
        [[[0, 0, 400, 80]], [[0, 0, 400, 30]], [[0, 50, 400, 10]], [[0, 60, 400, 20]]],
      columns('columns:1', within('', box(30, 'margin-bottom:20px'), spanner, box(20))) =>
        [[[0, 0, 400, 60]], [[0, 0, 400, 30], [0, 40, 400, 20]], [[0, 0, 400, 30]], [[0, 30, 400, 10]], [[0, 40, 400, 20]]],
      columns(two, within('', box(30, 'margin-bottom:20px'), spanner, box(20))) =>
        [[[0, 0, 400, 35]], [[0, 0, 190, 15], [210, 0, 190, 15], [0, 25, 190, 10], [210, 25, 190, 10]], [[0, 0, 190, 15], [210, 0, 190, 15]], [[0, 15, 400, 10]], [[0, 25, 190, 10], [210, 25, 190, 10]]]
    )
  end

  it 'keeps what overflows a box before the spanner after it' do
    expect_fragments(
      columns(two, within('height:20px', box(60)) + spanner + box(20)) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 20], [210, 0, 190, 0]], [[0, 0, 190, 30], [210, 0, 190, 30]], [[0, 30, 400, 10]], [[0, 40, 190, 10], [210, 40, 190, 10]]],
      columns(two, within('height:30px', box(20), spanner, box(40))) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 10], [210, 0, 190, 10], [0, 20, 190, 10], [210, 20, 190, 0]], [[0, 0, 190, 10], [210, 0, 190, 10]], [[0, 10, 400, 10]], [[0, 20, 190, 20], [210, 20, 190, 20]]],
      columns(two, box(60, 'float:left;width:50px') + spanner + box(20)) =>
        [[[0, 0, 400, 50]], [[0, 0, 50, 30], [210, 0, 50, 30]], [[0, 30, 400, 10]], [[0, 40, 190, 10], [210, 40, 190, 10]]],
      columns(two, within('padding:5px', box(30), box(0, 'margin-top:10px'))) =>
        [[[0, 0, 400, 25]], [[0, 0, 190, 25], [210, 0, 190, 25]], [[5, 5, 180, 20], [215, 0, 180, 10]], [[215, 20, 180, 0]]]
    )
  end

  it 'has a piece of a box between the spanners in it with the edge of one between the two' do
    expect_fragments(
      columns(two, within('', box(40), within('', spanner), spanner)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 30, 190, 0], [0, 40, 190, 0]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[210, 20, 190, 0], [0, 30, 190, 0]], [[0, 20, 400, 10]], [[0, 30, 400, 10]]],
      columns(two, within('', box(40), spanner, spanner)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 40, 190, 0]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 10]], [[0, 30, 400, 10]]]
    )
  end

  # (…Firefox has a piece of no height more: of the box around in the third, of the box itself in the fourth.)
  it 'balances columns as long as the out-of-flow boxes in them need' do
    expect_fragments(
      columns(two, within('position:relative', box(60), box(100, 'position:absolute;top:0;width:20px'))) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 50], [210, 0, 190, 10]], [[0, 0, 190, 50], [210, 0, 190, 10]], [[0, 0, 20, 50], [210, 0, 20, 50]]],
      columns('columns:1', within('position:relative', box(20), box(100, 'position:absolute;top:20px;width:20px'))) =>
        [[[0, 0, 400, 120]], [[0, 0, 400, 20]], [[0, 0, 400, 20]], [[0, 20, 20, 100]]],
      columns(two, within('position:relative', box(60), box(100, 'position:absolute;width:20px'))) =>
        [[[0, 0, 400, 80]], [[0, 0, 190, 60]], [[0, 0, 190, 60]], [[0, 60, 20, 20], [210, 0, 20, 80]]],
      columns(two, within('position:relative', box(60), box(50, 'position:absolute;bottom:-40px;width:20px'))) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 50], [210, 0, 190, 10]], [[0, 0, 190, 50], [210, 0, 190, 10]], [[210, 0, 20, 50]]],
      columns('columns:1', within('position:relative', box(150, 'position:absolute;top:0;width:20px'), spanner)) =>
        [[[0, 0, 400, 160]], [[0, 0, 400, 0], [0, 160, 400, 0]], [[0, 0, 20, 150]], [[0, 150, 400, 10]]]
    )
  end

  # (…the pieces of the paragraph are Chrome's: Firefox has the one with the line in it alone.)
  it 'starts a line below a float where that ends' do
    expect_fragments(
      columns(fill, box(110, 'float:left;width:190px') + within('', '1')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100], [210, 0, 190, 10]], [[0, 0, 190, 100], [210, 0, 190, 30]]],
      columns("#{fill};height:90px", box(110, 'float:left;width:190px') + within('padding-top:10px', '1<br>2')) =>
        [[[0, 0, 400, 90]], [[0, 0, 190, 90], [210, 0, 190, 20]], [[0, 0, 190, 90], [210, 0, 190, 60]]]
    )
  end

  it 'moves a spanner by its own offsets and none of a relative box around it' do
    shift = 'position:relative;top:7px;left:3px'
    expect_fragments(
      columns(two, within(shift, box(40), spanner, box(40))) =>
        [[[0, 0, 400, 50]], [[3, 7, 190, 20], [213, 7, 190, 20], [3, 37, 190, 20], [213, 37, 190, 20]], [[3, 7, 190, 20], [213, 7, 190, 20]], [[0, 20, 400, 10]], [[3, 37, 190, 20], [213, 37, 190, 20]]],
      columns(two, within(shift, box(40), box(10, 'column-span:all;position:relative;top:2px'))) =>
        [[[0, 0, 400, 30]], [[3, 7, 190, 20], [213, 7, 190, 20], [3, 37, 190, 0]], [[3, 7, 190, 20], [213, 7, 190, 20]], [[0, 22, 400, 10]]],
      columns(two, %(<span style="#{shift}">a#{spanner}</span>)) =>
        [[[0, 0, 400, 30]], [[0, 20, 400, 10]]]
    )
  end

  it 'has the box around a spanner in the first column of a right-to-left container' do
    expect_fragments(
      columns("#{two};direction:rtl", within('', spanner, box(40))) =>
        [[[0, 0, 400, 30]], [[210, 0, 190, 0], [210, 10, 190, 20], [0, 10, 190, 20]], [[0, 0, 400, 10]], [[210, 10, 190, 20], [0, 10, 190, 20]]],
      columns("#{two};direction:rtl", within('', box(40), spanner)) =>
        [[[0, 0, 400, 30]], [[210, 0, 190, 20], [0, 0, 190, 20], [210, 30, 190, 0]], [[210, 0, 190, 20], [0, 0, 190, 20]], [[0, 20, 400, 10]]],
      columns("#{two};direction:rtl", box(40) + box(0, 'display:flex;column-span:all') + box(40)) =>
        [[[0, 0, 400, 40]], [[210, 0, 190, 20], [0, 0, 190, 20]], [[0, 20, 400, 0]], [[210, 20, 190, 20], [0, 20, 190, 20]]]
    )
  end

  it 'puts an out-of-flow box beside a spanner in the first column' do
    page = laid_out(%(<div style="width:400px;columns:2;gap:20px;direction:rtl"><div style="column-span:all;height:10px"></div><div id="a" style="position:absolute;top:0;width:20px;height:10px"></div><div style="height:40px"></div></div>))
    expect(page.evaluate_script('a.getBoundingClientRect().x')).to eq(380)
  end

  it 'lays out the `column-span: all` boxes in a table with `columns`, which is no container of any' do
    expect_fragments(
      %(<div dir="rtl" style="width:300px"><div class="m" style="display:table;columns:2">#{spanner}</div></div>) =>
        [[[300, 0, 0, 10]], [[300, 0, 0, 10]]],
      %(<div dir="rtl" style="width:300px"><div class="m" style="display:table;columns:2;transform:rotate(90deg)">#{spanner}</div></div>) =>
        [[[295, 5, 10, 0]], [[295, 5, 10, 0]]]
    )
  end

  # Neither the time nor the memory of a level in another is that of the two multiplied: containers past the eighth level, or
  # past the pieces there are for all of them together, are of one piece.
  it 'cuts containers in containers into so many pieces and no more' do
    nested = ->(levels, style, content) { (%(<div class="m" style="gap:0;#{style}">) * levels) + content + ('</div>' * levels) }
    counts = ->(html) { laid_out(html).evaluate_script("[...document.querySelectorAll('.m')].map((e) => e.getClientRects().length)") }

    expect(counts.(nested.(40, 'columns:2', box(40) * 20)).sum).to be_between(60, 10_000)
    expect(counts.(nested.(4, 'columns:50;column-fill:auto;height:1px', box(30_000) * 5))).to all(be_between(1, 10_001))
  end

  # Figures both browsers have.
  it 'keeps the end edge of a nested container with what is in it' do
    expect_fragments(
      columns(fill, box(75) + within("#{inner};border:4px solid", box(36)) + box(9)) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 75]], [[210, 0, 190, 26]], [[214, 4, 86, 18], [310, 4, 86, 18]], [[210, 26, 190, 9]]],
      columns(two, within("#{inner};padding:20px 0") + box(10)) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40]], [[210, 0, 190, 10]]],
      columns(two, within("#{inner};padding:20px 0", box(4)) + box(10)) =>
        [[[0, 0, 400, 42]], [[0, 0, 190, 42]], [[0, 20, 90, 2], [100, 20, 90, 2]], [[210, 0, 190, 10]]]
    )
  end

  it 'has all the pieces of a container two levels down' do
    expect_fragments(
      columns('columns:4;gap:0;height:30px;column-fill:auto', within('columns:1', within('columns:2;gap:0', box(180)))) =>
        [[[0, 0, 400, 30]], [[0, 0, 100, 30], [100, 0, 100, 30], [200, 0, 100, 30]], [[0, 0, 100, 30], [100, 0, 100, 30], [200, 0, 100, 30]],
         [[0, 0, 50, 30], [50, 0, 50, 30], [100, 0, 50, 30], [150, 0, 50, 30], [200, 0, 50, 30], [250, 0, 50, 30]]]
    )
  end

  it 'shares nothing out of a container with no height for `column-fill: auto` to fill' do
    expect_fragments(
      columns('columns:2;gap:20px;column-fill:auto', within('columns:1;column-fill:auto;min-height:100px')) =>
        [[[0, 0, 400, 100]], [[0, 0, 190, 100]]],
      columns('columns:1;column-fill:auto', within("#{inner};column-fill:auto", box(100, 'overflow:hidden')) + box(30)) =>
        [[[0, 0, 400, 130]], [[0, 0, 400, 100]], [[0, 0, 195, 100]], [[0, 100, 400, 30]]],
      columns(two, within("#{inner};column-fill:auto;min-height:120px")) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 60], [210, 0, 190, 60]]]
    )
  end

  it 'balances columns around a nested container that is to be kept together' do
    expect_fragments(
      columns(two, box(40) + within('break-inside:avoid', within("#{inner};height:60px", box(130)))) =>
        [[[0, 0, 400, 60]], [[0, 0, 190, 40]], [[210, 0, 190, 60]], [[210, 0, 190, 60]], [[210, 0, 90, 60], [310, 0, 90, 60], [410, 0, 90, 10]]],
      columns("#{two};height:50px", within("#{inner};position:relative", box(120), box(60, 'position:absolute;top:10px;left:0;width:9px'))) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 35], [210, 0, 190, 25]], [[0, 0, 90, 35], [100, 0, 90, 35], [210, 0, 90, 25], [310, 0, 90, 25]], [[0, 10, 9, 25], [210, 0, 9, 35]]]
    )
  end

  # (…Chrome's: Firefox shares the first out otherwise, 3.73 tall, and starts the spanner of the second at the top of a column.)
  it 'has a place for everything around a spanner in a nested container' do
    expect_fragments(
      columns('columns:3;gap:5px', within('columns:2;gap:0', within('column-span:all;break-before:column', box(5), box(5, 'break-before:column')))) =>
        [[[0, 0, 400, 5]], [[0, 0, 130, 5], [135, 0, 130, 5]], [[0, 0, 130, 5], [135, 0, 130, 5]], [[0, 0, 130, 5]], [[135, 0, 130, 5]]],
      columns('columns:1;gap:10px;height:70px', box(120) + within('columns:2;gap:10px', within('height:10px', box(90)), box(0), spanner)) =>
        [[[0, 0, 400, 70]], [[0, 0, 400, 70], [410, 0, 400, 50]], [[410, 50, 400, 20], [820, 0, 400, 35]], [[410, 50, 195, 10], [615, 50, 195, 0], [820, 0, 195, 0], [1025, 0, 195, 0]], [[410, 50, 195, 20], [615, 50, 195, 20], [820, 0, 195, 25], [1025, 0, 195, 25]], [[410, 60, 195, 0]], [[820, 25, 400, 10]]]
    )
  end

  it 'lays out a spanner that shows less than it has, in the columns of no height around its container' do
    text = '<div style="margin:10px 0">text here text here text here text here text here text here</div>'
    page = laid_out(%(<div style="columns:1;max-height:0"><div><div style="columns:2"><div style="column-span:all;overflow:hidden;display:table">#{text}</div></div></div></div><div id="a">after</div>))
    expect(page.evaluate_script('a.getBoundingClientRect().y')).to eq(0)
  end

  it 'has an out-of-flow box in the column its empty box ends' do
    expect_fragments(
      columns(two, box(100) + within('', box(5, 'position:absolute;top:0;width:5px')) + box(160, 'break-inside:avoid')) =>
        [[[0, 0, 400, 160]], [[0, 0, 190, 100]], [[0, 100, 190, 0]], [[0, 0, 5, 5]], [[210, 0, 190, 160]]]
    )
  end

  it 'scrolls a box around a container to the columns that overflow it, in a column as out of any' do
    page = laid_out(%(<div style="width:400px;columns:1;height:80px"><div id="a"><div style="columns:2;gap:10px;height:20px"><div style="height:140px"></div></div></div></div>))
    expect(page.evaluate_script('a.scrollWidth')).to eq(1425)
  end

  # `break-before: always` forces a break in the columns too (css-break-4 §3.1), where Chrome and Firefox drop it: the
  # figures are Chrome's of `break-before: column`.
  it 'starts a column at a forced break' do
    forced = [[[0, 0, 400, 25]], [[0, 0, 120, 10]], [[140, 0, 120, 25], [280, 0, 120, 5]], [[280, 5, 120, 20]]]

    expect_fragments(
      columns('columns:3;gap:20px', %(#{box(10)}#{box(30, 'break-before:always')}#{box(20)})) => forced,
      columns('columns:3;gap:20px', %(#{box(10)}#{box(30, 'break-before:column')}#{box(20)})) => forced,
      columns('columns:3;gap:20px', %(#{box(10, 'break-after:column')}#{box(30)}#{box(20)}))  => forced
    )
  end

  # (Chrome's: Firefox takes no forced break here.)
  it 'balances the columns of a box with a forced break in it to no more than it takes' do
    narrow = ->(*content) { columns('columns:3;gap:0;width:300px', content.join) }
    broken = [box(30, 'break-after:column'), box(30), box(60, 'break-inside:avoid;margin-top:20px')]
    parted = [box(70, 'break-after:column'), box(60), box(40)]
    last   = within('padding:3px 0', box(90, 'break-inside:avoid;break-after:column'))
    after  = [box(30, 'break-after:column'), box(110)]
    shapes = {
      narrow.(within('', box(90, 'margin-top:-10px'), box(30, 'break-before:column')))    => 40,
      narrow.(within('margin-top:-10px', box(90), box(30, 'break-before:column')))        => 40,
      narrow.(within('max-height:250px', *broken), box(40))                               => 100,
      narrow.(within('margin-top:-30px;max-height:250px', *parted), box(30))              => 65,
      # (…the break after the last box in one is after that: Firefox's height too)
      narrow.(within('padding:8px 0', box(0, 'margin-top:-60px'), last))                  => 52,
      narrow.(within('margin-top:-10px;padding:7px 0', *after), box(40))                  => 79,
      narrow.(within('margin-top:-10px;max-height:300px', *after), box(40))               => 75,
      narrow.(within('float:left;width:50px', *after), box(20), box(40, 'clear:both'))    => 75
    }
    expect(heights_of(shapes.keys)).to eq(shapes)
  end

  # (Chrome's heights: Firefox breaks a box where its content is broken too, at less)
  it 'balances the columns of a box shorter than its content by what the breaks in that leave of it to each' do
    into   = ->(count, *content) { columns("columns:#{count};gap:0;width:300px", content.join) }
    broken = box(30, 'break-after:column')
    past   = within('height:26px', box(63))
    shapes = {
      into.(3, within('max-height:70px', broken, broken, box(30)), box(20))                             => 30,
      into.(3, within('max-height:50px', broken, broken, box(30)))                                      => 30,
      into.(4, within('max-height:40px', broken, box(30)), box(20))                                     => 15,
      into.(2, box(20), within('max-height:40px', broken, box(30)), box(20))                            => 50,
      into.(3, within('max-height:60px', within('max-height:40px', broken, box(30)), box(30)), box(20)) => 30,
      into.(2, within('max-height:70px', past, box(40, 'break-before:column'), box(20)), box(90))       => 134,
      into.(3, within('min-height:70px;margin-top:-10px', broken, broken, box(30)), box(20))            => 60,
      # (…all of its own `height` before the first of them)
      into.(3, within('height:250px', broken, box(30)), box(20))                                        => 125,
      into.(2, within('height:100px', broken, box(110)), box(40))                                       => 110
    }
    expect(heights_of(shapes.keys)).to eq(shapes)
  end

  # (Chrome's heights: Firefox's too, but for the first and the last)
  it 'balances the columns of a table, a grid or a flex container with a break in it by all of its height' do
    into  = ->(style, *content) { columns('columns:3;gap:0;width:300px', within(style, *content) + box(20)) }
    parts = [box(30, 'break-after:column'), box(30)]
    long  = [box(30, 'break-after:column'), box(60)]
    cell  = '<div style="display:table-row"><div style="display:table-cell">%s</div></div>'
    item  = '<div style="flex:none">%s</div>'
    shapes = {
      into.('display:table;width:100%', cell % parts.join)                      => 50,
      into.('display:grid;margin-top:-10px', item % parts.join)                 => 50,
      into.('display:grid;margin-top:-10px', item % long.join)                  => 80,
      into.('display:flex;flex-direction:column;height:40px', item % long.join) => 60
    }
    expect(heights_of(shapes.keys)).to eq(shapes)
  end

  # Firefox has neither these values nor `orphans` and `widows`: the figures here and below are Chrome's.
  it 'starts none at a break of pages, nor one a box avoids' do
    filled = 'columns:3;gap:0;width:300px;height:100px;column-fill:auto'

    expect_fragments(
      columns(filled, %(<div style="height:20px"></div>#{box(20, 'break-before:page')}))  => [[[0, 0, 300, 100]], [[0, 20, 100, 20]]],
      columns(filled, %(<div style="height:20px"></div>#{box(20, 'break-before:recto')})) => [[[0, 0, 300, 100]], [[0, 20, 100, 20]]],

      columns(filled, %(<div style="height:80px"></div><div style="height:20px"></div>#{box(20, 'break-before:avoid-column')})) =>
        [[[0, 0, 300, 100]], [[100, 20, 100, 20]]]
    )
  end

  it 'leaves `orphans` lines before a break and `widows` after it (css-break-3 §3.3)' do
    text = ->(above, lines, style) {
      paragraph = %(<div class="m" style="#{style}">#{(1..lines).to_a.join('<br>')}</div>)
      columns('columns:3;gap:0;width:300px;height:100px;column-fill:auto', %(<div style="height:#{above}px"></div>#{paragraph}))
    }

    expect_fragments(
      text.(40, 4, 'orphans:1;widows:1') => [[[0, 0, 300, 100]], [[0, 40, 100, 60], [100, 0, 100, 20]]],
      text.(60, 5, 'orphans:3')          => [[[0, 0, 300, 100]], [[100, 0, 100, 100]]],
      text.(20, 6, 'widows:4')           => [[[0, 0, 300, 100]], [[0, 20, 100, 80], [100, 0, 100, 80]]]
    )
  end

  it 'answers a box in several columns by all of them' do
    session = laid_out(%(<div id="c" style="width:400px;columns:2;gap:20px;position:relative"><div style="height:30px"></div><div id="b" style="height:60px"></div></div>))

    expect(session.evaluate_script(<<~JS)).to eq([[0, 0, 400, 45], [0, 30, 400, 45], 'b', 'b', 'c'])
      (() => {
        const {x, y, width, height} = b.getBoundingClientRect();
        const at = (x, y) => document.elementFromPoint(x, y).id;
        return [[x, y, width, height], [b.offsetLeft, b.offsetTop, b.offsetWidth, b.offsetHeight], at(5, 40), at(215, 5), at(200, 10)];
      })()
    JS
  end

  # A spanner is stacked, clipped and hit as the container's own, whatever the box it is written in does: at a point of the
  # first piece of that box, two of the spanner — a box over it, positioned before the container, reaching down to its middle —
  # and one of the second piece.
  it 'hits a spanner by its container, not by what is around it there' do
    around = {
      ''                                      => %w[a o s s b],
      'position:relative'                     => %w[a o s s b],
      'position:relative;z-index:1'           => %w[a o s s b],
      'opacity:.5'                            => %w[a o s s b],
      'isolation:isolate'                     => %w[a o s s b],
      'position:relative;z-index:-1'          => %w[c o s s c],
      'position:relative;top:25px'            => %w[c a s s c],
      'position:relative;top:25px;opacity:.5' => %w[c a s s c],
      'overflow:clip;width:100px'             => %w[a o s s b],
      # (…Firefox leaves the second piece out)
      'clip-path:inset(0 100px 0 0)'          => %w[a o s s b]
    }
    got = around.to_h {|style, _|
      session = laid_out(<<~HTML)
        <div id="o" style="position:absolute;top:30px;width:400px;height:20px"></div>
        <div id="c" style="width:400px;columns:2;gap:0"><div style="#{style}"><div id="a" style="height:60px"></div><div id="s" style="column-span:all;height:40px"></div><div id="b" style="height:60px"></div></div></div>
      HTML
      [style, session.evaluate_script('[[10, 10], [10, 40], [10, 60], [350, 60], [10, 90]].map(([x, y]) => document.elementFromPoint(x, y).id)')]
    }

    expect(got).to eq(around)
  end

  it 'paints a spanner so too' do
    around = {
      'opacity:.5'                           => [[128, 128, 255], [255, 0, 0], [255, 0, 0]],
      'clip-path:inset(0 100px 0 0)'         => [[0, 0, 255], [255, 0, 0], [255, 0, 0]],
      'overflow:clip;width:100px'            => [[0, 0, 255], [255, 0, 0], [255, 0, 0]],
      'position:relative;top:10px;z-index:1' => [[255, 255, 255], [0, 0, 255], [255, 0, 0]]
    }
    got = around.to_h {|style, _|
      session = laid_out(%(<div style="width:400px;columns:2;gap:0"><div style="background:rgb(0, 0, 255);#{style}"><div style="height:60px"></div><div style="column-span:all;height:40px;background:rgb(255, 0, 0)"></div><div style="height:60px"></div></div></div>))
      image   = Raster.new(session.driver.browser.screenshot_png(full: false))
      [style, [[10, 5], [310, 35], [310, 60]].map {|x, y| image[x, y].first(3) }]
    }

    expect(got).to eq(around)
  end

  # Chrome's; Firefox answers by the box's first piece, 53 for 106.
  it 'gives a box in several columns the size of its pieces one after the other' do
    session = laid_out(<<~HTML)
      <div style="width:400px;columns:2">
        <div id="b" style="position:relative;height:100px;border:2px solid;padding:3px">
          <div id="wide" style="width:300px;height:20px"></div>
          <div id="abs" style="position:absolute;top:10%;left:10%;width:50%;height:50%"></div>
        </div>
      </div>
    HTML

    expect(session.evaluate_script(<<~JS)).to eq([188, 106, 303, 106, '182px', '100px', '94px', '53px'])
      (() => {
        const own = getComputedStyle(b), inner = getComputedStyle(abs);
        return [b.clientWidth, b.clientHeight, b.scrollWidth, b.scrollHeight, own.width, own.height, inner.width, inner.height];
      })()
    JS
  end

  # Chrome's; Firefox has the height of what is in the first column alone.
  it 'scrolls a box in the columns as if they were one after the other in one' do
    session = laid_out(<<~HTML)
      <div style="width:400px;columns:2">
        <div class="s" style="height:100px;white-space:nowrap">word word word word word word word word word</div>
      </div>
      <div style="width:400px;columns:3">
        <div class="s" style="height:20px">some long words that go on and on in several lines of text over the columns here and on</div>
      </div>
      <div style="width:400px;columns:2">
        <div class="s" style="height:30px"><div style="width:300px;height:50px"></div></div>
      </div>
      <div style="width:400px;columns:2">
        <div class="s" style="height:10px;display:grid">a<br>b<br>c</div>
      </div>
      <div style="width:400px;columns:2">
        <div style="position:relative;height:120px"><div class="s" style="height:40px"><i style="position:absolute;top:90px;width:300px;height:9px"></i></div></div>
      </div>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('.s')].map((s) => [s.scrollWidth, s.scrollHeight])")).to eq(
      [[422, 100], [123, 160], [300, 50], [192, 60], [192, 40]]
    )
  end

  it 'places and transforms a box by where it is with the columns one after the other' do
    session = laid_out(<<~HTML)
      <div style="width:400px;columns:2">
        <div style="position:relative;height:100px"><div id="a" style="position:absolute;right:10px;top:60px;width:10px;height:10px"></div></div>
      </div>
      <div style="width:400px;columns:2"><div id="t" style="height:140px;transform:translate(10%, 10%)"></div></div>
    HTML

    expect(session.evaluate_script(<<~JS)).to eq(['172px', '60px', 19.2])
      [getComputedStyle(a).left, getComputedStyle(a).top, Math.round(t.getBoundingClientRect().x * 10) / 10]
    JS
  end

  # (…whose own offset moves no spanner: Chrome and Firefox, but that Chrome's `offsetParent` is the relative box.)
  it 'reports the offsets of a spanner past a relative box between it and the container' do
    offsets = lambda {|shift, own = '', inline: false|
      around, ends = inline ? ['<a>', '</a>'] : []
      page = laid_out(<<~HTML)
        <div style="width:400px;columns:2;gap:20px;margin-left:30px"><div style="position:relative;#{shift}"><div style="height:40px"></div>#{around}<div id="s" style="column-span:all;height:10px;#{own}"><div id="i" style="height:5px"></div></div>#{ends}</div></div>
      HTML
      page.evaluate_script('[s.offsetTop, s.offsetLeft, s.offsetParent.tagName]')
    }

    expect(offsets.('top:7px;left:5px')).to                                       eq([20, 30, 'BODY'])
    expect(offsets.('top:7px;left:5px', 'position:relative;top:4px;left:3px')).to eq([24, 33, 'BODY'])
    expect(offsets.('direction:rtl;margin-left:9px')).to                          eq([20, 30, 'BODY'])
    expect(offsets.('top:7px;left:5px', inline: true)).to                         eq([20, 30, 'BODY'])
  end

  it 'reports the offsets of an out-of-flow box in an inline box in the columns from that' do
    session = laid_out('<div style="width:400px;columns:2;gap:20px">ab<span style="position:relative">cd<i id="s" style="position:absolute;width:9px;height:9px"></i>ef</span></div>')

    expect(session.evaluate_script('[s.offsetTop, s.offsetLeft, s.offsetParent.tagName]')).to eq([1, 19, 'SPAN'])
  end

  # (…the box around it being no containing block of its: Chrome and Firefox.)
  it 'sticks a spanner for as long as its container goes on, whatever the box around it does' do
    ys = lambda {|style, inside, after = '', inline: false|
      around, ends = inline ? ['<a>', '</a>'] : []
      session = laid_out(<<~HTML)
        <div style="width:400px;columns:2;gap:20px"><div style="#{style}"><div style="height:50px"></div>#{around}<div id="s" style="column-span:all;position:sticky;top:5px;height:10px"></div>#{ends}#{inside}</div>#{after}</div>
        <div style="height:2000px"></div>
      HTML
      session.evaluate_script('[0, 20, 40, 60, 100, 200].map((y) => (scrollTo(0, y), s.getBoundingClientRect().y))')
    }
    rest = '<div style="height:80px"></div>'

    ['', 'position:relative;top:3px', 'position:sticky;top:5px'].each do |style|
      expect(ys.(style, rest)).to eq([25, 5, 5, 5, -35, -135]), style
    end
    expect(ys.('', '', rest)).to eq([25, 5, 5, 5, -35, -135])
    expect(ys.('', rest, inline: true)).to eq([25, 5, 5, 5, -35, -135])
  end

  it 'has a box at its static position in a spanner once, whatever is around that' do
    expect_fragments(
      columns(two, within('position:relative', box(40), within('column-span:all;height:10px', 'ab', box(9, 'position:absolute;width:9px')), box(40))) =>
        [[[0, 0, 400, 50]], [[0, 0, 190, 20], [210, 0, 190, 20], [0, 30, 190, 20], [210, 30, 190, 20]], [[0, 0, 190, 20], [210, 0, 190, 20]], [[0, 20, 400, 10]], [[0, 40, 9, 9]], [[0, 30, 190, 20], [210, 30, 190, 20]]]
    )
  end

  # (…the second box at 160 is Chrome's: Firefox holds it by the rectangle around the pieces of its `<div>`, at -50.)
  it 'sticks a box in the columns for as long as its containing block goes on in one' do
    held = '<div class="s" style="position:sticky;top:5px;height:10px"></div>'
    session = laid_out(<<~HTML)
      <div style="width:400px;columns:2">#{held}<div style="height:110px"></div></div>
      <div style="width:400px;columns:2"><div>#{held}<div style="height:110px"></div></div></div>
      <div style="width:400px;columns:2"><div class="s" style="position:sticky;top:5px;height:120px"></div></div>
      <div style="height:2000px"></div>
    HTML
    at = ->(y) { session.evaluate_script("(scrollTo(0, #{y}), [...document.querySelectorAll('.s')].map((s) => s.getBoundingClientRect().y))") }

    expect([0, 40, 100, 160].to_h {|y| [y, at.(y)] }).to eq(0 => [5, 60, 120], 40 => [5, 20, 80], 100 => [-50, 5, 20], 160 => [-110, 5, -40])
  end

  it 'has the lines of a text where the columns have them' do
    session = laid_out('<p id="p" style="margin:0;width:400px;columns:3;gap:20px">aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp qqq rrr</p>')

    expect(session.evaluate_script(<<~JS)).to eq([[0, 0], [0, 1], [140, 0], [140, 1], [280, 0], [280, 1]])
      (() => {
        const range = document.createRange();
        range.selectNodeContents(p);
        return [...range.getClientRects()].map((r) => [r.x, Math.round((r.y + r.height / 2 - 10) / 20)]);
      })()
    JS
  end

  it 'scrolls to the columns that overflow' do
    session = laid_out('<div id="s" style="width:200px;height:50px;overflow:auto;columns:2;gap:20px;column-fill:auto"><div id="b" style="height:240px"></div></div>')

    # (Firefox's; Chrome leaves the scroll bar its room: 750 of 35)
    expect(session.evaluate_script('[s.scrollWidth, s.scrollHeight]')).to eq([530, 50])
    expect(session.evaluate_script('(s.scrollLeft = 1000, [s.scrollLeft, b.getBoundingClientRect().x])')).to eq([330, -330])
  end

  it 'lays them out again as what is in them changes' do
    session = laid_out(columns('columns:2;gap:20px', %(#{box(30)}<div class="m" id="b" style="height:30px"><p style="margin:0"></p></div>)))
    rects   = "[...document.querySelectorAll('.m')].map((m) => [...m.getClientRects()].map((r) => [r.x, r.y, r.width, r.height]))"

    expect(session.evaluate_script(rects)).to eq([[[0, 0, 400, 30]], [[0, 0, 190, 30]], [[210, 0, 190, 30]]])
    session.execute_script("b.style.height = '90px'")
    expect(session.evaluate_script(rects)).to eq([[[0, 0, 400, 60]], [[0, 0, 190, 30]], [[0, 30, 190, 30], [210, 0, 190, 60]]])
    session.execute_script("b.parentNode.style.columns = 'auto'")
    expect(session.evaluate_script(rects)).to eq([[[0, 0, 400, 120]], [[0, 0, 400, 30]], [[0, 30, 400, 90]]])
  end

  it 'paints each piece in its column, and the rules between them' do
    session = laid_out('<div style="width:400px;columns:2;gap:20px;column-rule:4px solid rgb(255, 0, 0)"><div style="height:60px;background:rgb(0, 128, 0);border-top:10px solid rgb(0, 0, 255)"></div></div>')
    image   = Raster.new(session.driver.browser.screenshot_png(full: false))
    colours = [[100, 5], [100, 30], [300, 5], [200, 5], [200, 34], [193, 5], [200, 40]].map {|x, y| image[x, y].first(3) }

    expect(colours).to eq(
      [[0, 0, 255], [0, 128, 0], [0, 128, 0], [255, 0, 0], [255, 0, 0], [255, 255, 255], [255, 255, 255]]
    )
  end

  it 'paints the last border of a box where it ends, and none in the columns what overflows it goes on in' do
    session = laid_out('<div style="width:300px;columns:3;gap:0;column-fill:auto;height:60px"><div style="border:8px solid rgb(0, 0, 255);height:20px"><div style="height:120px;width:20px;background:rgb(0, 128, 0)"></div></div></div>')
    image   = Raster.new(session.driver.browser.screenshot_png(full: false))
    colours = [[60, 4], [60, 32], [110, 4], [160, 4], [260, 4], [260, 12]].map {|x, y| image[x, y].first(3) }

    expect(colours).to eq(
      [[0, 0, 255], [0, 0, 255], [0, 128, 0], [255, 255, 255], [255, 255, 255], [255, 255, 255]]
    )
  end

  it 'paints the collapsed borders of a table in pieces around each, but for the table\'s own at a break' do
    session = laid_out(<<~HTML)
      <style>table { border-collapse: collapse; border: 4px solid rgb(255, 0, 0); width: 100% } td { border: 2px solid rgb(0, 0, 255); padding: 0; height: 28px }</style>
      <div style="width:300px;columns:2;gap:40px">
        <table><tr><td></td></tr><tr><td></td></tr><tr><td></td></tr><tr><td></td></tr></table>
      </div>
    HTML
    image = Raster.new(session.driver.browser.screenshot_png(full: false))

    # The first column's left border, the gap and the second's (Chrome; Firefox keeps the table in one column)
    expect([[1, 20], [150, 20], [171, 20]].map {|x, y| image[x, y].first(3) }).to eq([[255, 0, 0], [255, 255, 255], [255, 0, 0]])
    # …and the table's top, the break at the end of one column and the start of the next, and its bottom
    expect([[65, 1], [65, 62], [235, 0], [235, 61]].map {|x, y| image[x, y].first(3) }).to eq([[255, 0, 0], [0, 0, 255], [0, 0, 255], [255, 0, 0]])
  end

  # A box of an automatic height grows with what the breaks in it leave empty, no further than its `max-height`: what is in it
  # past that overflows, and what follows it is after that end. (Firefox takes no forced break here, so the pushed boxes are of
  # one piece.)
  it 'ends a box at its max-height, whatever the breaks in it leave empty' do
    pushed  = within('', *[box(60, 'break-inside:avoid')] * 3)
    capped  = ->(max, style = '') { columns('columns:1;column-fill:auto;height:100px;gap:0', within("max-height:#{max};#{style}", pushed) + box(10)) }
    figures = ->(shape) {
      got = laid_out(shape).evaluate_script(<<~JS)
        [...document.querySelectorAll('.m .m')].map((m) => [...m.getClientRects()].map((r) => [r.x, r.y, r.height]))
      JS
      [got.first, got.last]
    }
    ['', 'display:flex;align-items:start', 'display:grid;align-content:start'].each do |style|
      expect(figures.(capped.('none', style))).to eq([[[0, 0, 100], [400, 0, 100], [800, 0, 60]], [[800, 60, 10]]])
      %w[1000px min-content max-content fit-content].each do |max|
        expect(figures.(capped.(max, style))).to eq([[[0, 0, 100], [400, 0, 100], [800, 0, 60]], [[800, 60, 10]]])
      end
      expect(figures.(capped.('200px', style))).to eq([[[0, 0, 100], [400, 0, 100], [800, 0, 0]], [[800, 0, 10]]])
      expect(figures.(capped.('150px', style))).to eq([[[0, 0, 100], [400, 0, 50], [800, 0, 0]], [[400, 50, 10]]])
      expect(figures.(capped.('70px', style))).to eq([[[0, 0, 70], [400, 0, 0], [800, 0, 0]], [[0, 70, 10]]])
    end
    # (…its last edges with the last of what is in it: Chrome's; Firefox leaves a box of its content's height unbroken)
    edged = within('max-height:120px;padding-bottom:20px;border-bottom:1px solid', *[box(45, 'break-inside:avoid')] * 2)
    shape = columns('columns:1;column-fill:auto;height:100px;gap:0', edged + box(10))
    expect(figures.(shape)).to eq([[[0, 0, 100], [400, 0, 41]], [[400, 41, 10]]])
    # (…and one the breaks don't take that far is as if it had none: no taller than what is in it, the margin a break took left
    # out, and moved whole where the last edges in it leave no better break; Firefox too)
    spaced = box(90, 'break-inside:avoid') + box(40, 'break-inside:avoid;margin-top:20px')
    nested = within('max-height:60px;border:3px solid', within('border-bottom:5px solid', box(40, 'break-inside:avoid')))
    filled = ->(html) { figures.(columns('columns:1;column-fill:auto;height:100px;gap:0', html + box(10))) }
    expect(filled.(within('max-height:200px', spaced))).to eq([[[0, 0, 100], [400, 0, 40]], [[400, 40, 10]]])
    expect(filled.(nested + nested)).to eq([[[0, 0, 51]], [[400, 51, 10]]])
    # (…however much shorter than that its content is unbroken: the edges of a cloned box are in each column again)
    cloned = '<div class=m style="padding:40px 0;box-decoration-break:clone"><div class=m style="font-size:10px;line-height:20px">a<br>b<br>c<br>d</div></div>'
    shape  = columns('columns:1;column-fill:auto;height:100px;gap:0', within('max-height:320px', cloned) + box(10))
    expect(figures.(shape)).to eq([[[0, 0, 100], [400, 0, 100], [800, 0, 100], [1200, 0, 20]], [[1200, 20, 10]]])
  end

  # Alike in both browsers, which have an empty piece of the box around it in the second column besides, and that context there.
  it 'breaks around a formatting context with nothing in it as around one with an empty box in it' do
    ended = ->(content) { columns(two, within('', box(20), within('display:flow-root;margin:48px 0', content))) }
    expect_fragments(['', '<div></div>'].to_h {|content| [ended.(content), [[[0, 0, 400, 58]], [[0, 0, 190, 58]], [[0, 0, 190, 20]], [[0, 58, 190, 0]]]] })
  end
end
