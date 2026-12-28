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
    clamp_boxes: ['<div class=clamp style="-webkit-line-clamp: 2; height: 60px">HHHH<br><i style="display: inline-block; width: 30px"></i><br>HHHH</div>', 30]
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
      clamp_boxes: [[], [33, 46]]
    )
    expect(session.find('section:first-of-type div').text).to eq('HHHHHHHHHH')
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
