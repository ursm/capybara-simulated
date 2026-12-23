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

  def laid_out(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0; font: 16px/20px monospace } section { display: flow-root }</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  def columns(style, content) = %(<div class="m" style="width:400px;#{style}">#{content}</div>)
  def box(height, style = '') = %(<div class="m" style="height:#{height}px;#{style}"></div>)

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

  # A container in another's column is of one piece there: a first stage's. The browsers break it as anything else.
  it 'keeps a nested container together (Chrome and Firefox: 35 tall, the inner one in both columns)' do
    expect_fragments(
      columns('columns:2;gap:20px', %(<div class="m" style="columns:2;gap:10px">#{box(40) * 2}</div>#{box(30)})) =>
        [[[0, 0, 400, 40]], [[0, 0, 190, 40]], [[0, 0, 90, 40]], [[100, 0, 90, 40]], [[210, 0, 190, 30]]]
    )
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
end
