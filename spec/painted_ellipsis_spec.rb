# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# The ellipsis of a line cut at the end of its block (`text-overflow`, CSS Overflow 4 §4.1), and of the last line a clamped box
# shows (§5.3), as a screenshot has them: the layout, and every reader of it, has the text whole. Each block is 100px wide, 50px
# from the left, of 20px Arial, whose H is 14.44px and whose ellipsis is 20px: 5 of the letters have room beside it, and end at
# 72.2. Figures are Chrome's (159) and Firefox's (162) of the same page too, within a pixel.
RSpec.describe 'an ellipsis, painted' do
  ELLIPSIS_ROW  = 60
  ELLIPSIS_PAGE = <<~HTML
    <!doctype html><meta charset=utf-8>
    <style>
      body { margin: 0; background: #fff; }
      section { position: absolute; left: 50px; width: 300px; height: #{ELLIPSIS_ROW}px; overflow: hidden; }
      div, input { width: 100px; margin: 0; border: 0; padding: 0; font: 20px/30px Arial; height: 30px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #000; background: #fff; }
      p { margin: 0; }
      u { display: inline-block; width: 20px; height: 20px; background: #000; }
      select { width: 120px; height: 30px; margin: 0; border: 0; padding: 0 20px 0 0; appearance: none; font: 20px/30px Arial; text-overflow: ellipsis; color: #000; background: #fff; }
      .clamp { display: -webkit-box; -webkit-box-orient: vertical; white-space: normal; text-overflow: clip; }
    </style>
  HTML
  ELLIPSIS_LINES = {
    cut:         ['<div>HHHHHHHHHH</div>', 0],
    fits:        ['<div>HHHHH</div>', 0],
    clipped:     ['<div style="text-overflow: clip">HHHHHHHHHH</div>', 0],
    unclipped:   ['<div style="overflow: visible">HHHHHHHHHH</div>', 0],
    in_an_inner: ['<div>HH<b style="font-weight: normal">HHHH</b>HHH</div>', 0],
    scrolled:    ['<div data-scrolled=29>HHHHHHHHHH</div>', 0],
    scrolled_on: ['<div data-scrolled=1000>HHHHHHHHHH</div>', 0],
    after_space: ['<div>HHH HHHHHH</div>', 0],
    right_left:  ['<div dir=rtl>HHHHHHHHHH</div>', 0],
    first_alone: ['<div style="width: 18px">HHH</div>', 0],
    input:       ['<input value="HHHHHHHHHH">', 0],
    second_line: ['<div style="height: 60px">H<br>HHHHHHHHHH</div>', 30],
    clamped:     ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px">HHHH HHHH HHHH HHHH</div>', 30],
    clamped_not: ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px">HHHH HHHH</div>', 30],
    over_inline: ['<div>HH<b style="font-weight: normal; background: #fff">HHHHHHHH</b></div>', 0],
    over_later:  ['<div>HHHHH<b style="font-weight: normal; background: #fff">HHHHH</b></div>', 0],
    under_layer: ['<div>HH<b style="font-weight: normal; background: #fff; position: relative">HHHHHHHH</b></div>', 0],
    in_a_flex:   ['<div style="display: flex">HHHHHHHHHH</div>', 0],
    by_a_float:  ['<div><i style="float: right; width: 20px; height: 30px"></i>HHHHHHHHHH</div>', 0],
    after_a_box: ['<div><i style="display: inline-block; width: 90px"></i>HHHH</div>', 0],
    indented:    ['<div style="text-indent: 20px">HHHHHHHHHH</div>', 0],
    white_space: ["<div style='white-space: pre'>HHH#{' ' * 20}</div>", 0],
    a_select:    ['<select><option>HHHHHHHHHH</select>', 0],
    small_lines: ['<div style="line-height: 6px; padding-top: 12px; height: 18px; font-size: 20px">HHHHHHHHHH<br><span style="color: transparent">H</span></div>', 0],
    nothing:     [%(<div style='text-overflow: ""'>HHHHHHHHHH</div>), 0],
    clamp_block: ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px"><p>HHH</p><p>HHHH</p><p>HHH</p></div>', 30],
    clamp_blank: ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px">HHHH<br><br>HHHH</div>', 30],
    clamp_boxes: ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px">HHHH<br><i style="display: inline-block; width: 30px"></i><br>HHHH</div>', 30],
    box_kept:    ['<div>HHHH<u></u>HHH</div>', 0],
    box_hidden:  ['<div>HHHHHH<u></u>H</div>', 0],
    box_apart:   ['<div>HHHHHH<u style="position: relative"></u>H</div>', 0],
    box_of_text: ['<div>HHH<b style="display: inline-block; font-weight: normal">HHHHHHHH</b></div>', 0],
    box_first:   ['<div><u style="width: 95px"></u>HH</div>', 0],
    image:       ['<div>H<img src="data:image/svg+xml,<svg xmlns=\'http://www.w3.org/2000/svg\' width=\'90\' height=\'20\'><rect width=\'90\' height=\'20\'/></svg>">HH</div>', 0],
    boxes_rtl:   ['<div dir=rtl>HHHH<u></u>HHH</div>', 0],
    margin:      ['<div>HHHH<u style="margin-right: 10px"></u>HHH</div>', 0],
    padding:     ['<div>HH<b style="padding-right: 100px; background: #fff"></b></div>', 0],
    padding_on:  ['<div>HHH<b style="font-weight: normal; padding-right: 60px">HH</b></div>', 0],
    pushed:      ['<div>HH<b style="font-weight: normal; padding-left: 100px">H</b></div>', 0],
    padded:      ['<div><b style="padding-right: 150px"></b></div>', 0],
    in_a_ruby:   ['<div>HHH<ruby>HHHHHH<rt style="font-size: 1px">x</rt></ruby>H</div>', 0],
    hanging:     ['<div style="text-indent: -20px">HHHHHHHHHH</div>', 0]
  }.freeze

  def self.markup
    ELLIPSIS_PAGE + ELLIPSIS_LINES.values.map.with_index {|(html, _), i| %(<section style="top: #{i * ELLIPSIS_ROW}px">#{html}</section>) }.join +
      '<script>document.querySelectorAll("[data-scrolled]").forEach((block) => { block.scrollLeft = block.dataset.scrolled; })</script>'
  end

  # Where the letters of each line start and end, px from its block's left, and where its dots do: at half the letters' height,
  # and on the baseline outside of them.
  def self.extents(image)
    ELLIPSIS_LINES.each_with_index.to_h {|(name, (_, down)), i|
      top     = (i * ELLIPSIS_ROW) + down
      letters = image.ink_columns(top + 12, top + 18).minmax.compact
      dots    = image.ink_columns(top + 20, top + 22).reject {|x| letters.any? && x.between?(letters[0] - 1, letters[1] + 1) }
      [name, [letters, dots.minmax.compact].map {|ends| ends.map {|x| x - 50 } }]
    }
  end

  def self.shot(session)
    Dir.mktmpdir {|dir|
      session.driver.save_screenshot "#{dir}/page.png"
      Raster.read("#{dir}/page.png")
    }
  end

  def shown(html, height)
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.current_window.resize_to 400, height
    session.visit '/'
    session
  end

  it 'stands after the last letter that leaves it room' do
    session = shown(self.class.markup, ELLIPSIS_LINES.size * ELLIPSIS_ROW)
    cut     = [[2, 70], [75, 89]]

    expect(self.class.extents(self.class.shot(session))).to eq(
      cut:         cut,
      fits:        [[2, 70], []],
      clipped:     [[2, 99], []],
      unclipped:   [[2, 142], []],
      in_an_inner: cut,
      # (…what it is scrolled to, in Firefox: Chrome has the ellipsis where it was)
      scrolled:    [[2, 70], [75, 88]],
      scrolled_on: [[1, 98], []],
      after_space: [[2, 75], [80, 94]],
      right_left:  [[29, 97], [10, 24]],
      # (…clipped where even the first letter leaves it none, as the text and Chrome have it: Firefox shows the letters)
      first_alone: [[2, 12], [17, 17]],
      input:       cut,
      second_line: cut,
      clamped:     [[2, 55], [60, 74]],
      clamped_not: [[2, 55], []],
      # (…over the background of the inline box it cuts, and under one that is a layer of its own)
      over_inline: cut,
      over_later:  cut,
      under_layer: [[2, 70], []],
      # (…no line of the flex container's own)
      in_a_flex:   [[2, 99], []],
      by_a_float:  [[2, 55], [60, 74]],
      after_a_box: [[], [93, 99]],
      indented:    [[22, 75], [80, 94]],
      white_space: [[2, 41], [79, 93]],
      a_select:    cut,
      small_lines: cut,
      nothing:     [[2, 84], []],
      clamp_block: [[2, 55], [60, 74]],
      clamp_blank: [[], [3, 16]],
      clamp_boxes: [[], [33, 46]],
      # (…a box shows whole or not at all, and one that is a layer of its own no more than another)
      box_kept:    [[2, 77], [80, 94]],
      box_hidden:  cut,
      box_apart:   cut,
      box_of_text: [[2, 41], [46, 60]],
      box_first:   [[0, 94], [98, 99]],
      image:       [[2, 12], [17, 31]],
      boxes_rtl:   [[24, 97], [5, 19]],
      # (…Chrome's, by its margin box: Firefox shows it, whose border box has room)
      margin:      [[2, 55], [60, 74]],
      # (…after the last character, on the padding that goes past, and nothing for that alone, which Firefox has an ellipsis on)
      padding:     [[2, 26], [32, 45]],
      padding_on:  cut,
      pushed:      [[2, 26], [32, 45]],
      padded:      [[], []],
      in_a_ruby:   cut,
      # (…at the end alone, whatever is before the start)
      hanging:     [[0, 64], [69, 83]]
    )
    expect(session.find('section:first-of-type div').text).to eq('HHHHHHHHHH')
  end

  it 'is under an inline box that is a layer of its own, by whatever property' do
    styles = ['clip-path: inset(0)', 'mask: linear-gradient(#000, #000)', 'backdrop-filter: blur(0)', 'will-change: opacity', 'will-change: filter', 'color: #000']
    body   = styles.map.with_index {|style, i| %(<section style="top: #{i * ELLIPSIS_ROW}px"><div>HH<b style="font-weight: normal; background: #fff; #{style}">HHHHHHHH</b></div></section>) }.join
    image  = self.class.shot(shown(ELLIPSIS_PAGE + body, styles.size * ELLIPSIS_ROW))
    dots   = styles.each_index.map {|i| image.ink_columns((i * ELLIPSIS_ROW) + 20, (i * ELLIPSIS_ROW) + 22).select {|x| x > 122 }.minmax.compact.map {|x| x - 50 } }
    expect(dots).to eq([[], [], [], [], [], [75, 89]])
  end

  it 'takes the place of what a box it hides holds, but not of what a box around it places' do
    placed = '<b style="position: absolute; left: 0; top: 40px; width: 30px; height: 10px; background: #000"></b>'
    lines  = [
      "HHHHHH<i style='display: inline-block; width: 20px'>#{placed}</i>H",
      "HHHHHH<i style='display: inline-flex'>H#{placed}</i>H",
      "HHHHHH<i style='display: inline-block; width: 20px; position: relative'>#{placed}</i>H",
      "HHHHHH<i style='display: inline-block; width: 20px'>#{placed.sub('absolute', 'fixed').sub('left: 0; top: 40px', "left: 50px; top: #{(3 * ELLIPSIS_ROW) + 40}px")}</i>H"
    ]
    body   = lines.map.with_index {|line, i| %(<section style="top: #{i * ELLIPSIS_ROW}px"><div>#{line}</div></section>) }.join
    image  = self.class.shot(shown(ELLIPSIS_PAGE + body, lines.size * ELLIPSIS_ROW))
    expect(lines.each_index.map {|i| image.ink_columns((i * ELLIPSIS_ROW) + 42, (i * ELLIPSIS_ROW) + 48).minmax.compact }).to eq([[50, 79], [50, 79], [], [50, 79]])
  end

  # (Where a font has no U+2026: 5 letters of Noto Sans Thai's stack beside `...`, of 16.7px, and as wide as the full stops are.)
  it 'is three full stops in a font without the character' do
    font  = "'Noto Sans Thai', Arial"
    lines = ["<div style=\"font-family: #{font}\">HHHHHHHHHH</div>", "<div style=\"font-family: #{font}; text-overflow: '...'\">HHHHHHHHHH</div>", "<div style=\"font-family: #{font}; text-overflow: '…'\">HHHHHHHHHH</div>"]
    body  = lines.map.with_index {|line, i| %(<section style="top: #{i * ELLIPSIS_ROW}px">#{line}</section>) }.join
    image = self.class.shot(shown(ELLIPSIS_PAGE + body, lines.size * ELLIPSIS_ROW))
    drawn, dots, character = lines.each_index.map {|i| image.ink_columns(i * ELLIPSIS_ROW, (i * ELLIPSIS_ROW) + 30) }
    expect(drawn).to eq(dots)
    expect(drawn).not_to eq(character)
  end

  # A string is laid out as a paragraph of the line's direction: `>>` is mirrored on a right-to-left line, and the bracket of
  # `(a` is beside the text, the letter after it.
  it 'is a string in the order of its line' do
    shape = ->(string, dir) {
      image = self.class.shot(shown(%(#{ELLIPSIS_PAGE}<section><div dir=#{dir} style="text-overflow: '#{string}'">HHHHHHHHHH</div></section>), ELLIPSIS_ROW))
      image.ink_columns(0, 30).then {|xs| dir == 'rtl' ? xs.select {|x| x < 78 } : xs.select {|x| x > 122 } }.then {|xs| xs.map {|x| x - xs.min } }
    }
    # (…as the same string mirrored is on a left-to-right one)
    expect(shape.call('>>', 'rtl')).to eq(shape.call('<<', 'ltr'))
    # (…within a pixel, at another place on the grid)
    expect(shape.call('(a', 'rtl').first(12)).to eq(shape.call('a)', 'ltr').first(12))
    expect(shape.call('(a', 'rtl').first(12)).not_to eq(shape.call('(a', 'ltr').first(12))
  end

  # (Firefox's, and the text's: Chrome takes one value alone.)
  it 'stands at each side two values name, before the first letter that leaves it room' do
    lines = {
      'text-indent: -20px; text-overflow: ellipsis ellipsis'             => 'HHHHHHHHHH',
      'text-indent: -20px; text-overflow: ellipsis clip'                 => 'HHHHHHHHHH',
      'text-overflow: ellipsis clip'                                     => 'HHHHHHHHHH',
      'text-indent: -20px; text-overflow: ellipsis clip; width: 60px'    => '<u></u><u></u><u></u>',
      'text-indent: -20px; text-overflow: ellipsis ellipsis; width: 30px' => 'HHHHHHHHHH',
      'direction: rtl; text-indent: -20px; text-overflow: ellipsis clip' => 'HHHHHHHHHH'
    }
    body  = lines.map.with_index {|(style, text), i| %(<section style="top: #{i * ELLIPSIS_ROW}px"><div style="#{style}">#{text}</div></section>) }.join
    image = self.class.shot(shown(ELLIPSIS_PAGE + body, lines.size * ELLIPSIS_ROW))
    shown = lines.size.times.map {|i|
      [[12, 18], [20, 22]].map {|top, bottom| image.ink_columns((i * ELLIPSIS_ROW) + top, (i * ELLIPSIS_ROW) + bottom).minmax.compact.map {|x| x - 50 } }
    }
    expect(shown).to eq([
      [[25, 64], [6, 83]],
      [[25, 99], [6, 98]],
      [[2, 99], [2, 99]],
      [[20, 39], [3, 39]],
      # (…the one at the end alone, with no room for both)
      [[0, 6], [5, 25]],
      # (…the first on the left whichever way the text runs)
      [[35, 99], [16, 94]]
    ])
  end

  # (Down the page: Chrome's and Firefox's within a pixel or two, but for `sideways-lr`, whose lines Firefox cuts at the other end.)
  it 'stands along a vertical line' do
    modes = ['writing-mode: vertical-rl', 'writing-mode: vertical-lr; direction: rtl', 'writing-mode: vertical-rl; text-orientation: upright', 'writing-mode: sideways-lr']
    body  = modes.map.with_index {|mode, i| %(<section style="top: 0; left: #{i * 50}px; width: 50px; height: 100px"><div style="#{mode}; width: 30px; height: 100px">HHHHHHHHHH</div></section>) }.join
    image = self.class.shot(shown(ELLIPSIS_PAGE + body, 110))
    ends  = modes.each_index.map {|i|
      rows = (0...100).select {|y| image.ink_columns(y, y + 1).any? {|x| x.between?(i * 50, (i * 50) + 49) } }
      rows.slice_when {|a, b| b > a + 2 }.map(&:minmax)
    }
    letters = [[29, 40], [44, 54], [58, 69], [73, 83], [87, 97]]
    expect(ends).to eq([
      [[2, 12], [16, 26], [30, 41], [45, 55], [59, 70], [75, 76], [81, 82], [87, 89]],
      [[10, 12], [17, 18], [23, 24], *letters],
      [[5, 18], [27, 40], [49, 62], [84, 85]],
      [[10, 12], [17, 18], [23, 24], *letters]
    ])
  end

  # (Chrome's and Firefox's: four letters before it)
  it 'takes an emoji and its skin tone for one glyph along a vertical line' do
    body  = %w[👍 👍🏽].map.with_index {|mark, i| %(<section style="top: 0; left: #{i * 50}px; width: 50px; height: 80px"><div style="writing-mode: vertical-rl; width: 30px; height: 80px; font: 20px/24px Arial; text-overflow: '#{mark}'">aaaaaaaaaa</div></section>) }.join
    image = self.class.shot(shown(ELLIPSIS_PAGE + body, 90))
    # (…the last row of a letter, which is black, where the emoji is not)
    ends  = [0, 1].map {|i| (0...80).to_a.reverse.find {|y| (0...50).any? {|x| image[(i * 50) + x, y].first(3).max < 40 } } }

    expect(ends).to all(be_between(42, 45))
  end

  it 'is under no line of its text, and in no field being edited' do
    session = shown("#{ELLIPSIS_PAGE}<div style='text-decoration: underline'>HHHHHHHHHH</div><input value=HHHHHHHHHH>", 100)
    # (…the rows under the baseline, where the underline is, and those of the field's letters)
    under = -> { self.class.shot(session).then {|image| [image.ink_columns(23, 27).minmax, image.ink_columns(42, 48).max] } }

    expect(under.call).to match([[0, be_between(71, 72)], 70])
    session.find('input').click
    expect(under.call.last).to be >= 99
  end
end
