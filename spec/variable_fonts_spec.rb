# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A variable font is measured, laid out and drawn at the instance its text's style asks for (CSS Fonts 4 §7.2): its axes
# set by `font-weight`, `font-stretch`, `font-style` and optical sizing, each within what the `@font-face`'s descriptors
# declare, then by the rule's `font-variation-settings`, then by the property. The fonts are spec/fixtures/fonts/
# make_variable.py's, each glyph as wide as one axis has it, so that a width in px at 100px tells where the font is set.
# The figures are Chrome's (159) and Firefox's (162) of the same page, and both engines' but where it is said.
RSpec.describe 'variable fonts' do
  VARIABLE_FONT_FILES = {
    '/all.ttf'     => 'variable.ttf',
    '/no-hvar.ttf' => 'variable_no_hvar.ttf',
    '/limited.ttf' => 'variable_limited.ttf',
    '/slanted.ttf' => 'variable_slanted.ttf'
  }.transform_values {|name| File.binread(File.expand_path("fixtures/fonts/#{name}", __dir__)) }.freeze

  VARIABLE_FONT_FACES = <<~CSS
    @font-face { font-family: All; src: url(/all.ttf); font-weight: 100 900; font-stretch: 50% 200%; font-style: oblique -10deg 20deg; }
    @font-face { font-family: Auto; src: url(/all.ttf); }
    @font-face { font-family: Italic; src: url(/all.ttf); font-style: italic; }
    @font-face { font-family: Narrow; src: url(/all.ttf); font-weight: 300 500; font-stretch: 75% 125%; font-style: oblique 0deg 10deg; }
    @font-face { font-family: Bold; src: url(/all.ttf); font-weight: 700; }
    @font-face { font-family: Set; src: url(/all.ttf); font-weight: 100 900; font-variation-settings: "TEST" 50, "wght" 250, "opsz" 40; }
    @font-face { font-family: Half; src: url(/all.ttf); font-weight: 100 900; size-adjust: 50%; }
    @font-face { font-family: Lines; src: url(/all.ttf); font-weight: 100 900; ascent-override: 60%; }
    @font-face { font-family: NoHvar; src: url(/no-hvar.ttf); font-weight: 100 900; }
    @font-face { font-family: Limited; src: url(/limited.ttf); }
    @font-face { font-family: LimitedRange; src: url(/limited.ttf); font-weight: 300 500; }
    @font-face { font-family: Slanted; src: url(/slanted.ttf); }
    @font-face { font-family: Upright; src: url(/slanted.ttf); font-style: normal; }
    @font-face { font-family: Local; src: local("Csim Installed Bold"); font-weight: 100 900; }
    @font-face { font-family: NotANumber; src: url(/all.ttf); font-style: oblique calc(NaN * 1deg); }
    @font-face { font-family: Digits; src: url(/all.ttf); font-weight: 100 900; unicode-range: U+30-39; }
    body { margin: 0; font: 100px/1 All; }
    span { white-space: pre; }
  CSS

  def page(body)
    html = "<!doctype html><meta charset=utf-8><style>#{VARIABLE_FONT_FACES}</style><body>#{body}"
    simulated_session(->(env) {
      font = VARIABLE_FONT_FILES[env['PATH_INFO']]
      font ? [200, {'content-type' => 'font/ttf'}, [font]] : [200, {'content-type' => 'text/html'}, [html]]
    }).tap {|session|
      session.visit '/'
      session.evaluate_async_script('Promise.all([...document.fonts].map(f => f.load())).then(() => arguments[0]())')
    }
  end

  # The width of each `[style, text]` in px, to 0.1.
  def widths(cases)
    page('').evaluate_script(<<~JS).zip(cases).to_h {|width, (style, text)| [[style, text], width] }
      (cases => cases.map(([style, text]) => {
        const span = document.createElement('span');
        span.style.cssText = style;
        span.textContent = text;
        document.body.append(span);
        const width = span.getBoundingClientRect().width;
        span.remove();
        return Math.round(width * 10) / 10;
      }))(#{JSON.generate(cases)})
    JS
  end

  def expect_widths(expected)
    expect(widths(expected.keys)).to eq(expected)
  end

  it 'sets the axes of the weight, the width and the slant, as far as the descriptors and the font go' do
    expect_widths({
      ['', 'W']                          => 40,
      ['font-weight: 1', 'W']            => 10,
      ['font-weight: 250', 'W']          => 25,
      ['font-weight: 700', 'W']          => 70,
      ['font-weight: 1000', 'W']         => 90,
      ['font-weight: 900', ' ']          => 32.5,
      ['font-stretch: 75%', 'D']         => 37.5,
      ['font-stretch: 300%', 'D']        => 100,
      ['font-style: oblique 5deg', 'S']  => 55,
      ['font-style: oblique 40deg', 'S'] => 70,
      ['font-style: oblique -5deg', 'S'] => 45,
      ['font-weight: 700; font-variant-caps: small-caps', 'W'] => 70,

      ['font-family: Narrow; font-weight: 100', 'W']   => 30,
      ['font-family: Narrow; font-stretch: 50%', 'D']  => 37.5,
      ['font-family: Narrow; font-stretch: 200%', 'D'] => 62.5,
      ['font-family: Narrow; font-style: oblique 20deg', 'S'] => 60,

      ['font-family: Bold; font-weight: 100', 'W'] => 70,

      ['font-family: Auto; font-weight: 550', 'W'] => 55,
      ['font-family: Auto; font-stretch: 75%', 'D'] => 37.5,

      # (…from the outlines, of a font with no HVAR)
      ['font-family: NoHvar; font-weight: 650', 'W'] => 65,

      ['font-family: Limited; font-weight: 900', 'W'] => 50,

      # (…a glyph GSUB's FeatureVariations have another for from 600 on)
      ['font-weight: 550', 'Q']                      => 50,
      ['font-weight: 650', 'Q']                      => 80,
      ['font-weight: 650; letter-spacing: 1px', 'Q'] => 81,

      # (…a NaN is 0; Chrome's: Firefox sets it at the least of the axis, 40)
      ['font-family: NotANumber; font-style: oblique 5deg', 'S'] => 50
    })
  end

  # `ital` for an italic style of an italic face, `slnt` for every other slant: Firefox's, and §7.2's text; where the two
  # part, Chrome sets `ital` for `oblique` too, and `slnt` for `italic` in a face that has it alone.
  it 'sets ital for an italic style and slnt for an oblique one' do
    expect_widths({
      ['font-style: italic', 'S'] => 64,
      ['font-style: italic', 'I'] => 50,

      ['font-family: Auto; font-style: italic', 'S']       => 50,
      ['font-family: Auto; font-style: italic', 'I']       => 70,
      ['font-family: Auto; font-style: oblique 5deg', 'S'] => 55,
      ['font-family: Auto; font-style: oblique 5deg', 'I'] => 50,

      ['font-family: Italic', 'S']                     => 64,
      ['font-family: Italic; font-style: italic', 'S'] => 50,
      ['font-family: Italic; font-style: italic', 'I'] => 70,

      ['font-family: Slanted; font-style: italic', 'S'] => 64,
      ['font-family: Upright; font-style: italic', 'S'] => 50
    })
  end

  # (§7.1: "close to the used value for font-size", its `zoom` on it: Firefox's, where Chrome has it off, and takes whichever
  # of the two it set a text of that size by before)
  it 'sets opsz to the used font size' do
    expect_widths({
      ['', 'O']                                      => 50,
      ['font-size: 50px', 'O']                       => 12.5,
      ['font-size: 50px; zoom: 2', 'O']              => 50,
      ['font-size: 200px', 'O']                      => 144,
      ['font-optical-sizing: none', 'O']             => 10,
      ['font-family: Half', 'O']                     => 12.5,
      ['font-variation-settings: "opsz" 50', 'O']    => 25,
      ['font-optical-sizing: none; font-variation-settings: "opsz" 50', 'O'] => 25
    })
  end

  # (…whatever scale it is drawn at: Chrome's, Firefox having the size it comes to there, 12.5, 25, 25 and 25)
  it 'sets an SVG text\'s opsz to its font size' do
    session = page(<<~HTML)
      <svg width=200 height=200><text font-size=50>O</text><text font-size=50 transform="scale(2)">O</text></svg>
      <svg width=200 height=200 viewBox="0 0 400 400"><text font-size=100>O</text></svg>
      <svg width=200 height=200 style="zoom: 2"><text font-size=50>O</text></svg>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('text')].map(text => Math.round(text.getComputedTextLength() * 10) / 10)")).to eq([12.5, 12.5, 50, 25])
  end

  it 'sets the axes font-variation-settings names, over the rule\'s and over every other property' do
    expect_widths({
      ['font-variation-settings: "TEST" 100', 'C']                       => 80,
      ['font-variation-settings: "test" 100', 'C']                       => 50,
      ['font-variation-settings: "TEST" 10, "TEST" 100', 'C']            => 80,
      ['font-weight: 700; font-variation-settings: "wght" 200', 'W']     => 20,
      ['font-weight: 700; font-variation-settings: "wdth" 60', 'WD']     => 100,
      ['font-family: Narrow; font-variation-settings: "wght" 5000', 'W'] => 90,

      ['font-family: Set', 'C']                                          => 65,
      ['font-family: Set; font-weight: 700', 'W']                        => 25,
      # (§7.2 has optical sizing over the rule's settings; both engines keep the rule's)
      ['font-family: Set', 'O']                                          => 20,
      ['font-family: Set; font-variation-settings: "wght" 600', 'W']     => 60,
      ['font-family: Set; font-variation-settings: "wght" 600', 'C']     => 65
    })
  end

  # An installed variable font is set at the nearest of the named instances fontconfig lists, and by nothing else, in both
  # engines — where §7.2 sets it as it does an `@font-face`'s. (Of 550 and 800 Chrome takes the lighter: Firefox's, and the
  # matching algorithm's.) One a `local()` finds is a rule's font, varied as any (Chrome; Firefox keeps to the instance).
  it 'sets an installed font at its named instances' do
    installed = 'font-family: Csim Installed'
    expect_widths({
      ["#{installed}; font-weight: 100", 'W'] => 40,
      ["#{installed}; font-weight: 500", 'W'] => 40,
      ["#{installed}; font-weight: 550", 'W'] => 80,
      ["#{installed}; font-weight: 700", 'W'] => 80,
      ["#{installed}; font-weight: 800", 'W'] => 90,
      ["#{installed}; font-weight: 700; font-variation-settings: \"wght\" 200, \"TEST\" 100", 'WC'] => 130,
      ["#{installed}; font-stretch: 75%", 'D'] => 50,
      ["#{installed}; font-style: italic", 'SI'] => 100,
      [installed, 'O'] => 10,

      ['font-family: Local; font-weight: 100', 'W'] => 10,
      ['font-family: Local; font-weight: 700', 'W'] => 80,
      ['font-family: Local', 'O']                   => 50
    })
  end

  # (…a character a face of the stack is asked for by `unicode-range`, or for want of it in the first)
  it 'varies each face of a stack' do
    expect_widths({
      ['font-family: Digits, Limited; font-weight: 500; font-variation-settings: "wght" 450', '0W']                 => 90,
      ['font-family: Digits, All; font-weight: 900', '0W']                                                          => 180,
      ['font-family: Digits, Csim Installed; font-weight: 900; font-variation-settings: "wght" 100', '0W']          => 100
    })
  end

  it 'lays its lines out by the metrics it has at the instance' do
    session = page('<div id="outer"><div id="box">X</div></div>')
    figures = session.evaluate_script(<<~JS)
      ['font-weight: 700', 'font-weight: 900', 'font-variation-settings: "wght" 900', 'font-weight: 900; font-family: Lines'].map(style => {
        outer.style.cssText = `line-height: normal; ${style}`;
        const read = (property, value) => {
          box.style.cssText = `${property}: ${value}`;
          const rect = box.getBoundingClientRect();
          return Math.round((property === 'width' ? rect.width : rect.height) * 10) / 10;
        };
        return [read('color', 'red'), read('width', '1ch'), read('width', '1ex'), read('width', '1cap')];
      })
    JS

    expect(figures).to eq([[118, 70, 56, 76], [130, 90, 60, 80], [130, 90, 60, 80], [90, 90, 60, 80]])
  end

  # (Chrome's: Firefox's, with the settings after the length, are 40, 50, 70 and 40, the font's without them)
  it 'takes a length in its units from the settings of the element itself, whichever is declared first' do
    figures = page('<div id="box"></div>').evaluate_script(<<~JS)
      ['width: 1ch', 'width: 1ex', 'width: 1cap', 'width: 10px; line-height: 1ch'].map(length =>
        [`${length}; font-variation-settings: "wght" 900`, `font-variation-settings: "wght" 900; ${length}`].map(style => {
          box.style.cssText = style;
          const {width, lineHeight} = getComputedStyle(box);
          return Math.round(parseFloat(length.includes('line') ? lineHeight : width));
        }))
    JS

    expect(figures).to eq([[90, 90], [60, 60], [80, 80], [90, 90]])
  end

  it 'follows a change of the style' do
    session = page('<span id="text">WC</span>')
    widths  = session.evaluate_script(<<~JS)
      [['fontWeight', '900'], ['fontVariationSettings', '"TEST" 100'], ['fontWeight', ''], ['fontVariationSettings', '']].map(([name, value]) => {
        document.getElementById('text').style[name] = value;
        return Math.round(document.getElementById('text').getBoundingClientRect().width);
      })
    JS

    expect(widths).to eq([140, 170, 120, 90])
  end

  it 'measures a canvas\'s text at the instance its font asks for' do
    session = page('')
    figures = session.evaluate_script(<<~JS)
      (() => {
        const context = document.createElement('canvas').getContext('2d');
        const width = (font, text) => {
          context.font = font;
          return Math.round(context.measureText(text).width * 10) / 10;
        };
        const widths = [width('700 100px All', 'W'), width('oblique 5deg 100px All', 'S'), width('100px All', 'O'), width('50px All', 'O'), width('100px Set', 'C')];
        context.font = '900 100px All';
        const { fontBoundingBoxAscent, fontBoundingBoxDescent } = context.measureText('X');
        context.font = '100px All';
        context.fontStretch = 'condensed';
        return [...widths, fontBoundingBoxAscent, fontBoundingBoxDescent, context.measureText('D').width];
      })()
    JS

    expect(figures).to eq([70, 55, 50, 12.5, 65, 100, 30, 37.5])
  end

  # The ink of each style's row, 40px tall text on rows of 60px: its first and its last column on the row through the
  # middle of the glyph, and on the one two under its top.
  def ink(rows)
    session = page(rows.map {|style, text| %(<div style="font-size: 40px; line-height: 60px; height: 60px; padding-left: 20px; #{style}">#{text}</div>) }.join)
    path    = File.join(Dir.tmpdir, "csim-variable-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot(path)
    image = Raster.read(path)

    rows.each_index.map {|row|
      inked = ->(y) { (0...200).select {|x| image[x, y][0] < 128 } }
      lines = (row * 60...(row + 1) * 60).select {|y| inked.(y).any? }
      [lines.first + 2, (lines.first + lines.last) / 2].map {|y| inked.(y).minmax }
    }
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  it 'draws the glyphs of the instance' do
    expect(ink([['', 'W'], ['font-weight: 100', 'W'], ['font-weight: 900', 'W'], ['font-family: Csim Installed; font-weight: 700', 'W']])).to eq([
      [[20, 35], [20, 35]],
      [[20, 23], [20, 23]],
      [[20, 55], [20, 55]],
      [[20, 51], [20, 51]]
    ])
  end

  # What is synthesized is what the descriptors say the face lacks, §4.4: nothing for an axis they leave to the font (Chrome;
  # Firefox emboldens the first, whose axis ends at 500).
  it 'synthesizes no bold or slant the font has an axis for, unless the descriptors stop short of it' do
    plain, bold, ranged, slanted, sheared = ink([
      ['font-family: Limited', 'X'],
      ['font-family: Limited; font-weight: 900', 'X'],
      ['font-family: LimitedRange; font-weight: 900', 'X'],
      ['font-family: Slanted; font-style: italic', 'X'],
      ['font-family: Upright; font-style: italic', 'X']
    ])

    expect([plain, bold, slanted]).to all(eq([[20, 39], [20, 39]]))
    expect(ranged).to eq([[19, 40], [19, 40]])
    expect(sheared[0][0]).to be > sheared[1][0]
  end
end
