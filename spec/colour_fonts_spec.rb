# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A glyph that has colours of its own — an OpenType `COLR` painting's, of version 0 or 1, or a bitmap emoji's — is drawn in
# them, at the opacity of the text's colour, and in that colour only where the font asks for it. The font is
# spec/fixtures/fonts/make_colour.py's; the figures are Chrome's (159) and Firefox's (162) of the same page.
RSpec.describe 'colour fonts' do
  COLOUR_FONT_FILES = {
    '/colour.ttf'  => 'colour.ttf',
    '/schemes.ttf' => 'colour_schemes.ttf'
  }.transform_values {|name| File.binread(File.expand_path("fixtures/fonts/#{name}", __dir__)) }.freeze
  COLOUR_FONT_PAGE = <<~HTML
    <!doctype html><meta charset=utf-8>
    <style>
      @font-face { font-family: Colour; src: url(/colour.ttf); }
      body { margin: 0; background: #fff; }
      div { font: 100px/100px Colour; height: 100px; white-space: pre; color: #888; }
    </style>
  HTML

  def screenshot(body)
    session = simulated_session(->(env) {
      font = COLOUR_FONT_FILES[env['PATH_INFO']]
      font ? [200, {'content-type' => 'font/ttf'}, [font]] : [200, {'content-type' => 'text/html'}, [COLOUR_FONT_PAGE + body]]
    })
    session.visit '/'
    session.evaluate_async_script('Promise.all([...document.fonts].map(f => f.load())).then(() => arguments[0]())')
    path = File.join(Dir.tmpdir, "csim-colour-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot(path)
    Raster.read(path)
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # The colours at `points`, px from the left top of the glyph's cell of 100px by 100, whose ink is its upper 80, of a line of
  # `text`, each character's a list.
  def colours(text, *points, style: '')
    image = screenshot(%(<div style="#{style}">#{text}</div>))
    text.each_char.with_index.to_h {|c, i| [c, points.map {|x, y| image[(i * 100) + x, y].first(3) }] }
  end

  let(:red)   { [255, 0, 0] }
  let(:lime)  { [0, 255, 0] }
  let(:blue)  { [0, 0, 255] }
  let(:white) { [255, 255, 255] }
  let(:text)  { [136, 136, 136] }

  it 'draws the layers of a version 0 glyph' do
    expect(colours('LMX', [25, 20], [75, 20], [75, 60], [75, 90])).to eq({
      'L' => [text, red, red, white],
      'M' => [red, red, [127, 0, 0], white],
      'X' => [text, text, text, white]
    })
  end

  it 'draws the graph of a version 1 glyph' do
    expect(colours('DEFGH', [90, 10], [25, 20], [25, 60], [70, 60], [10, 60])).to eq({
      'D' => [lime, white, white, white, white],
      'E' => [white, white, blue, white, blue],
      'F' => [[195, 195, 195]] * 5,
      'G' => [lime, blue, blue, blue, lime],
      'H' => [white, blue, blue, blue, white]
    })
  end

  # (P's 20 clips in one another and the 41 paintings of Q, each pair of them of the pair after it, are 2²⁰ steps to skrifa:
  # neither is drawn, where Chrome and Firefox draw P, and Chrome leaves Q out)
  it 'draws no glyph whose graph takes too many steps' do
    image = screenshot('<div>NPQX</div>')
    expect([50, 150, 250, 350].map {|x| image[x, 20].first(3) }).to eq([blue, white, white, text])
  end

  it 'draws gradients along a line, out of a circle and about a point' do
    near   = ->(color) { match(color.map {|c| be_within(6).of(c) }) }
    drawn  = colours('ABC', [2, 40], [50, 40], [97, 40], [70, 20], [30, 20], [30, 60])
    a, b, c = drawn.values_at('A', 'B', 'C')

    expect(a.first(3)).to match([near.([249, 0, 6]), near.([127, 0, 128]), near.([6, 0, 249])])
    expect(b.first(3)).to match([near.(blue), near.([252, 0, 3]), near.(blue)])
    expect(c.last(3)).to eq([red, lime, blue])
  end

  it 'draws them at the opacity of the text\'s colour, turned as the text is, over a shadow of their shape' do
    expect(colours('L', [75, 20], style: 'color: rgb(136 136 136 / 0.5)')).to eq({'L' => [[255, 128, 128]]})
    expect(colours('L', [75, 20], [25, 20], style: 'color: transparent')).to eq({'L' => [white, white]})

    image = screenshot('<div style="width: 100px; transform: rotate(180deg)">L</div>')
    expect([[25, 80], [75, 80], [75, 10]].map {|x, y| image[x, y].first(3) }).to eq([red, text, white])

    image = screenshot('<div style="text-shadow: 200px 0 lime">L</div>')
    expect([75, 225, 275].map {|x| image[x, 20].first(3) }).to eq([red, lime, lime])
  end

  # (…whole: where its outline reaches the box of the emoji and what is not in it does not, too — compared, wherever the emoji
  # alone leaves the page white, with the same letter after an emoji that is hidden)
  it 'draws a letter after an emoji as it is after none' do
    picture = ->(line) {
      lines = %w[b d o p O 0 D R].map.with_index {|c, i| %(<p style="left: #{10 + (i * 60)}px">#{line.sub('?', c)}</p>) }
      screenshot(<<~HTML)
        <style>span { visibility: hidden } p { position: absolute; top: 20px; margin: 0; font: 24px Noto Sans; color: #000; white-space: nowrap; transform: rotate(8deg) }</style>
        #{lines.join}
      HTML
    }
    # (…the two in one run, as the one is drawn over the other only there: with no break between them, nor an element's edge)
    both, letters, emoji = ['😀?', '<span>😀</span>?', '😀<span>?</span>'].map(&picture)
    clear                = (0...500).to_a.product((0...80).to_a).select {|x, y| emoji[x, y].first(3) == white }

    expect(clear.count {|x, y| letters[x, y].first(3) != white }).to be > 1000
    expect(clear.reject {|x, y| both[x, y].first(3) == letters[x, y].first(3) }).to eq([])
  end

  it 'draws them on a canvas' do
    image = screenshot(<<~HTML)
      <canvas width=300 height=100 style="display: block"></canvas>
      <script>
        document.fonts.load('100px Colour').then(() => {
          const context = document.querySelector('canvas').getContext('2d');
          context.font = '100px Colour';
          context.fillStyle = '#888';
          context.fillText('LG', 0, 80);
          context.fillText('L', 200, 80, 50);
        });
      </script>
    HTML

    expect([[25, 20], [75, 20], [110, 20], [150, 20], [212, 20], [237, 20], [275, 20]].map {|x, y| image[x, y].first(3) }).to eq([text, red, lime, blue, text, red, white])
  end

  it 'draws what comes after one over it' do
    expect(colours('SXS', [25, 20], [75, 20])).to eq({'S' => [white, lime], 'X' => [text, text]})
    # (…a right-to-left line's from its left too, set a character at a time or not)
    ['', 'letter-spacing: .01px;'].each do |spacing|
      image = screenshot(%(<div style="direction: rtl; unicode-bidi: bidi-override; width: 200px; #{spacing}">XS</div>))
      expect([75, 125].map {|x| image[x, 20].first(3) }).to eq([lime, text])
    end

    # (…and what is seen through it is the one under it: Chrome's, of a colour; both engines', of a gradient)
    image = screenshot(<<~HTML)
      <canvas width=300 height=100 style="display: block"></canvas>
      <script>
        document.fonts.load('100px Colour').then(() => {
          const context = document.querySelector('canvas').getContext('2d');
          const clear   = context.createLinearGradient(0, 0, 300, 0);
          clear.addColorStop(0, 'rgb(255 0 0 / 0)');
          clear.addColorStop(1, 'rgb(255 0 0 / 0)');
          context.font = '50px Colour';
          context.fillStyle = clear;
          context.fillText('SX', 0, 40);
          context.fillStyle = 'rgb(0 0 255 / 0.5)';
          context.fillText('SX', 100, 40);
          // (…half a pixel of the X, on none of the page's white)
          context.fillStyle = '#000';
          context.fillText('SX', 200.5, 40);
        });
      </script>
    HTML
    expect(image[60, 20].first(3)).to eq(lime)
    expect(image[160, 20].first(3)).to match([be_within(2).of(63), be_within(2).of(127), be_within(2).of(191)])
    expect(image[250, 20].first(3)).to match([be_within(2).of(0), be_within(3).of(128), be_within(2).of(0)])
  end

  # What `font-palette` (CSS Fonts 4 §9.2) has the red, lime and blue of the font be, in each of `cases`, a style: Csim Colour Schemes
  # is Colour with its second palette for a dark background, and a third for a light one, of half as bright colours.
  def palettes(cases)
    rows  = cases.map {|style| %(<div style="font-size: 50px; line-height: 50px; height: 50px; #{style}">MG</div>) }
    image = screenshot(<<~HTML)
      <style>
        @font-face { font-family: Schemes; src: url(/schemes.ttf); }
        @font-palette-values --one { font-family: Colour, Schemes; base-palette: 1; }
        @font-palette-values --over { font-family: Colour; override-colors: 0 #f80, 9 red; }
        @font-palette-values --over-one { font-family: Colour; base-palette: 1; override-colors: 0 #f80, 0 #08f; }
        @font-palette-values --dark { font-family: Schemes; base-palette: dark; }
        @font-palette-values --reckoned { font-family: Colour; base-palette: calc(3 - 2); }
        @font-palette-values --far { font-family: Colour; base-palette: 7; }
        @font-palette-values --other { font-family: Schemes; base-palette: 1; }
        @media print { @font-palette-values --print { font-family: Colour; base-palette: 1; } }
      </style>
      #{rows.join}
    HTML
    cases.each_index.map {|i| [[20, 10], [55, 10], [75, 10]].map {|x, y| '#%02x%02x%02x' % image[x, (i * 50) + y].first(3) } }
  end

  it 'draws them in the palette font-palette names' do
    first, second, third = %w[#ff0000 #00ff00 #0000ff], %w[#ffff00 #00ffff #ff00ff], %w[#800000 #008000 #000080]
    expected = {
      ''                                                => first,
      'font-palette: dark'                              => first,
      'font-family: Schemes'                            => first,
      'font-family: Schemes; color-scheme: dark'        => first,
      'font-family: Schemes; font-palette: dark'        => second,
      'font-family: Schemes; font-palette: light'       => third,
      'font-family: Schemes; font-palette: --dark'      => second,
      'font-palette: --one'                             => second,
      'font-palette: --over'                            => %w[#ff8800 #00ff00 #0000ff],
      'font-palette: --over-one'                        => %w[#0088ff #00ffff #ff00ff],
      'font-palette: --reckoned'                        => second,
      'font-palette: --far'                             => first,
      'font-palette: --other'                           => first,
      'font-palette: --print'                           => first,
      'font-palette: --none'                            => first
    }

    expect(palettes(expected.keys)).to eq(expected.values)
  end

  it 'draws them in the palette of a rule a script adds' do
    image = screenshot(<<~HTML)
      <div style="font-palette: --late">M</div>
      <script>
        document.fonts.load('100px Colour').then(() => {
          document.body.getBoundingClientRect();
          document.styleSheets[0].insertRule('@font-palette-values --late { font-family: Colour; base-palette: 1; }', 0);
        });
      </script>
    HTML
    expect(image[50, 20].first(3)).to eq([255, 255, 0])
  end

  # (Chrome skips no painting's ink, Firefox does, as CSS Text Decoration 4 §2.9 has any glyph's; and neither an emoji's)
  it 'draws an underline round their ink, but not round an emoji' do
    image  = screenshot('<div style="font: 40px/100px Colour; text-decoration: underline 4px red; text-underline-offset: -4px"> L 😀 </div>')
    red_at = ->(x) { (0...100).map {|y| image[x, y].first(3) }.include?(red) }

    expect([10, 37, 83, 90].map(&red_at)).to eq([true, false, false, true])
    # (…the round face over the line's middle, its box from 120 to 170)
    expect([118, 122, 167, 172].map(&red_at)).to all(be(true))
  end

  # (Noto Color Emoji's, a bitmap: its yellow; and grey beside it, the text's)
  it 'draws an emoji in its colours' do
    image  = screenshot('<div>😀X</div>')
    pixels = (0...300).map {|x| image[x, 40].first(3) }

    expect(pixels.count {|r, g, b| r > 230 && g > 150 && b < 120 }).to be > 40
    expect(pixels.count(text)).to be_within(2).of(100)

    # (…leant by a synthesized slant: what is yellow near its top is further right than what is near its foot)
    yellow = ->(style, y) {
      image = screenshot(%(<div style="#{style}">😀</div>))
      (0...200).select {|x| image[x, y].then {|r, g, b| r > 230 && g > 150 && b < 120 } }.then {|xs| xs.minmax.sum / 2.0 }
    }
    lean = ->(style) { yellow.(style, 15) - yellow.(style, 75) }

    expect(lean.('')).to be_within(3).of(0)
    expect(lean.('font-style: italic')).to be > 10
  end
end
