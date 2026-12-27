# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What a screenshot shows of a line of text but its glyphs: a decoration's line across its white space, and a first line faded
# by its `::first-line`. The figures are Chrome 159's and Firefox 162's, where an example does not say otherwise.
RSpec.describe 'painted lines' do
  # The colour in the middle of each cell of 12px — a character's — by `rows` down each of the boxes `.c`, a letter each, `.` for any not among `names`.
  def cells(boxes, rows, names)
    body = boxes.values.each_with_index.map {|html, i| %(<div class=c style="left:#{(i % 4) * 130}px;top:#{(i / 4) * 50}px">#{html}</div>) }.join
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>
        body{margin:0;font:20px/20px 'Liberation Mono';color:#000} .c{position:absolute;width:120px;height:40px}
        .u{text-decoration:underline 4px #00f;text-underline-offset:2px;text-decoration-skip-ink:none}
        i{display:inline-block;width:12px;height:10px} ol,ul{margin:0;padding:0;list-style-position:inside} .p{white-space:pre-wrap}
      </style>#{body}
    HTML
    Capybara.register_driver(:sim_painted_lines) {|app| Capybara::Simulated::Driver.new(app, viewport: [530, 300]) }
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }, mode: :sim_painted_lines)
    session.visit '/'
    image = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    boxes.keys.each_with_index.to_h {|name, i|
      [name, rows.map {|down| (0...10).map {|k| names.fetch(image[(i % 4) * 130 + k * 12 + 6, (i / 4) * 50 + down].first(3), '.') }.join.sub(/\.+\z/, '') }]
    }
  end

  it 'draws an underline across all the white space a line renders' do
    lines = {
      'after an atomic box'         => ['<div class=u>ab<i></i> cd</div>', '==.==='],
      'before one'                  => ['<div class=u>ab <i></i>cd</div>', '===.=='],
      'between two'                 => ['<div class=u><i></i> <i></i> <i></i></div>', '.=.='],
      'both sides, in other boxes'  => ['<div class=u>ab <i></i> <b>cd</b> <i></i></div>', '===.===='],
      'after an inline-block'       => ['<div class=u>ab <span style="display:inline-block">c</span> d</div>', '===.=='],
      'preserved, at the start'     => ['<div class="u p">  ab</div>', '===='],
      'preserved, at the end'       => ['<div class="u p">ab  </div>', '===='],
      'preserved, across two texts' => ['<div class="u p">ab  <b>  cd</b></div>', '========'],
      'at a wrapped line\'s end'    => ['<div class="u p" style="width:60px">ab  cdef</div>', '===='],
      'collapsed, at the end'       => ['<div class=u>ab <i></i> <b> </b></div>', '==='],
      'right to left'               => ['<div class=u dir=rtl style="width:84px">ab<i></i> cd</div>', '.==.==='],
      'only its own element\'s'     => ['<div>ab <u class=u>cd </u><i></i></div>', '...===']
    }
    shown = cells(lines.transform_values(&:first), [19], {[0, 0, 255] => '='})
    expect(shown.transform_values(&:first)).to eq(lines.transform_values(&:last))
  end

  # (A symbol's: Firefox's, and CSS Text Decoration's, which has the line across every inline box of the block; Chrome draws none
  # under a disc.)
  it 'draws it under a marker inside its item, and under none outside' do
    lines = {
      'a number'          => ['<ol class=u><li>ab</li></ol>', '====='],
      'the item\'s own'   => ['<ol><li class=u>ab</li></ol>', '====='],
      'a string'          => [%(<ul class=u style="list-style-type:'- '"><li>ab</li></ul>), '===='],
      'a symbol'          => ['<ul class=u><li>ab</li></ul>', '===='],
      'one outside'       => ['<ol class=u style="padding-left:48px;list-style-position:outside"><li>ab</li></ol>', '....=='],
      # (…Chrome's too, but of a string or a number)
      'an inline item\'s' => ['<div class=u style="list-style-position:outside"><span style="display:inline list-item">ab</span></div>', '..=='],
      'one inside it'     => [%(<div class=u><span style="display:inline list-item;list-style:'- ' inside">ab</span></div>), '====']
    }
    shown = cells(lines.transform_values(&:first), [19], {[0, 0, 255] => '='})
    expect(shown.transform_values(&:first)).to eq(lines.transform_values(&:last))
  end

  # CSS Pseudo-Elements 4 §2.1.2 has `opacity` apply to a `::first-line`, a box round all that is on the line: Firefox's figures,
  # Chrome leaving it out.
  it 'fades all that is on a first line, as one picture' do
    names = {[0, 0, 255] => 'B', [128, 128, 255] => 'b', [255, 128, 128] => 'r', [191, 191, 255] => 'q'}
    css   = '<style>.f{width:60px;color:transparent}.f::first-line{opacity:.5}.r::first-line{background:#f00}.b{background:#00f}</style>'
    boxes = {
      'an inline box, over two lines'   => ["#{css}<div class=f>a <span class=b>bc de f</span></div>", %w[..bb BBBB]],
      'over the line\'s own background' => ['<div class="f r">a <span class=b>bc de f</span></div>', %w[rrbb BBBB]],
      'an atomic box, and one below'    => ['<div class=f>ab <i class=b style="height:20px;vertical-align:top"></i> cde <i class=b style="height:20px;vertical-align:top"></i></div>', %w[...b ....B]],
      'an image'                        => ['<div class=f><img class=b style="width:12px;height:20px;vertical-align:top" alt=""> ab</div>', ['b', '']],
      'what is in an atomic box'        => ['<div class=f><i class=b style="height:20px;vertical-align:top"><i style="background:#f00;height:20px;vertical-align:top"></i></i></div>', ['r', '']],
      'a box faded itself'              => ['<div class=f>a <span class=b style="opacity:.5">b</span></div>', ['..q', '']],
      'a first line in a faded one'     => ['<div class=f><i class=f style="width:24px;height:auto;vertical-align:top"><span class=b>ab cd</span></i></div>', %w[qq bb]],
      'a box moved off it'              => ['<div class=f>a <span class=b style="position:relative;top:20px">b</span></div>', ['', '..b']],
      'one moved onto it'               => ['<div class=f>a<br>a <span class=b style="position:relative;top:-20px">b</span></div>', ['..B', '']],
      'one beside it, in a next column' => ['<div class=f style="width:120px;height:20px;columns:2;column-gap:0">a<br><i class=b style="height:20px;vertical-align:top"></i></div>', ['.....B', '']],
      # (…all of what is written on it, wherever it is)
      'a float on it'                   => ['<div class=f><i class=b style="float:left;height:40px"></i>ab cd</div>', %w[b b]],
      'an absolutely positioned box'    => ['<div class=f style="position:relative">ab<i class=b style="position:absolute;left:48px;top:20px;height:20px"></i></div>', ['', '....b']],
      'one written where the line ends' => ['<div class=f style="position:relative">abcde <i class=b style="position:absolute;left:48px;top:20px;height:20px"></i>fg</div>', ['', '....B']],
      'one written on a later line'     => ['<div class=f style="position:relative">ab<br>cd<i class=b style="position:absolute;left:48px;top:0;height:20px"></i></div>', ['....B', '']],
      # (…Chrome's too: an `opacity` is not inherited)
      'nothing of a block in its block' => ['<div class=f><div>a <span class=b>b</span></div></div>', ['..B', '']],
      'nothing of a block without one'  => ['<div class=f style="width:auto"><div>a</div><div class=b style="width:12px">b</div></div>', ['', 'B']]
    }
    shown = cells(boxes.transform_values(&:first), [2, 22], names)
    expect(shown).to eq(boxes.transform_values(&:last))
  end
end
