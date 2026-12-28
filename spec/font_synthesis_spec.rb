# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# `font-synthesis` (CSS Fonts 4 §5.2, §3.8): a face that lacks the bold or the slant a style asks for is drawn with them
# synthesized — emboldened as Chrome's Skia does it (the outline stroked as well as filled, by 1/32 of the size at 36px
# and over, 1/24 at 9px and under), and sheared by the oblique angle about the baseline — and measured as it is: no
# glyph's advance moves (Chrome; Firefox widens each by 1/48 of the size). Ahem's glyphs are each a full em square, here
# 40px wide from x 20, 40px tall, every row of which is one span of ink; the figures are Chrome's coverage, read the
# same way off its screenshot of the same page.
RSpec.describe 'font synthesis' do
  AHEM_GLYPHS = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))

  # Each style's `X`: on a row of its own, 60px tall.
  SYNTHESIS_STYLES = [
    '',
    'font-weight: bold',
    'font-style: italic',
    'font-style: oblique 30deg',
    'font-weight: bold; font-style: italic; font-synthesis: none',
    'font-size: 12px; font-weight: bold'
  ].freeze

  def rows(styles, char: 'X')
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>@font-face { font-family: A; src: url(/ahem.ttf); } body { margin: 0; background: #fff; color: #000; } div { font: 40px/60px A; padding-left: 20px; height: 60px; }</style>
      #{styles.map {|css| %(<div style="#{css}">#{char}</div>) }.join}
    HTML
    Capybara.register_driver(:sim_synthesis) {|app| Capybara::Simulated::Driver.new(app, viewport: [120, 360]) }
    session = simulated_session(->(env) {
      env['PATH_INFO'] == '/ahem.ttf' ? [200, {'content-type' => 'font/ttf'}, [AHEM_GLYPHS]] : [200, {'content-type' => 'text/html'}, [html]]
    }, mode: :sim_synthesis)
    session.visit '/'
    session.evaluate_async_script('document.fonts.ready.then(() => arguments[0]())')
    path = File.join(Dir.tmpdir, "csim-synthesis-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot(path)
    img = Raster.read(path)
    # (…each row's ink: a pixel's coverage of black, and its inked rows top to bottom)
    coverage = ->(x, y) { ((255 - img[x, y][0]) / 255.0).round(2) }
    styles.each_index.map {|i|
      inked = (i * 60...(i + 1) * 60).select {|y| (0...img.width).any? {|x| img[x, y][0] < 128 } }
      [inked, coverage]
    }
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # The leftmost and rightmost columns a row has any ink in.
  def span(coverage, y)
    xs = (0...120).select {|x| coverage.(x, y) > 0 }
    [xs.first, xs.last]
  end

  it 'draws a face without a bold or a slant emboldened and sheared, as the style allows' do
    (plain, cov), (bold, _), (italic, _), (oblique, _), (none, _), (small, _) = rows(SYNTHESIS_STYLES)
    mid = ->(inked) { (inked.first + inked.last) / 2 }

    expect(span(cov, mid.(plain))).to eq([20, 59])
    # (Chrome: 0.61 past either edge, which is 40 / 32 / 2 of a pixel of stroke)
    expect(span(cov, mid.(bold))).to eq([19, 60])
    expect(cov.(19, mid.(bold))).to be_within(0.03).of(0.61)
    expect(cov.(19, mid.(small))).to be_within(0.03).of(0.24)
    # (Chrome: tan 14° — 27 at the top, 23 at the middle, 18 at the bottom)
    expect([italic.first + 1, mid.(italic), italic.last - 1].map {|y| span(cov, y).first }).to eq([27, 23, 18])
    # (Firefox and §3.8's "oblique <angle>": the angle's own slope, 37 / 27 / 16; Chrome slopes any oblique by its 14°)
    expect([oblique.first + 1, mid.(oblique), oblique.last - 1].map {|y| span(cov, y).first }).to eq([37, 27, 16])
    expect(span(cov, mid.(none))).to eq([20, 59])
    expect(none.size).to eq(plain.size)
  end

  # 日 in Arial, which a CJK face with neither a bold nor a slant sets: its ink, and where it starts at the top, the middle
  # and the bottom. (Chrome 159: 388, 535 and 380, Firefox 162: 382, 484 and 377; the starts alike.)
  it 'draws a face text falls back to with the bold and the slant it lacks' do
    got = rows(['font-family: Arial', 'font-family: Arial; font-weight: bold', 'font-family: Arial; font-style: italic'], char: '日').map {|inked, cov|
      ink = (inked.first - 2..inked.last + 2).sum {|y| (0...120).sum {|x| cov.(x, y) } }
      [ink.round(-1), [inked.first + 6, (inked.first + inked.last) / 2, inked.last - 6].map {|y| (0...120).find {|x| cov.(x, y) > 0.5 } }]
    }
    expect(got).to eq([[380, [27, 27, 27]], [520, [27, 27, 27]], [380, [33, 31, 28]]])
  end
end
