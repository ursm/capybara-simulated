# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What a text is painted with beside its fill: the stroke of `-webkit-text-stroke` (Compat §5.2) and of a canvas's `strokeText`,
# emphasis marks (CSS Text Decoration 4 §3), and an SVG text's fill and stroke of a glyph that has colours of its own. The fonts are
# spec/fixtures/fonts/'s: `Boxes`, whose X is a box half an em wide and 0.7 high, and `Colour`. The figures are Chrome's (159)
# and Firefox's (162) of the same page, and both engines' but where it is said.
RSpec.describe "a text's ink" do
  INK_FONT_FILES = {
    '/boxes.ttf'  => 'variable.ttf',
    '/colour.ttf' => 'colour.ttf'
  }.transform_values {|name| File.binread(File.expand_path("fixtures/fonts/#{name}", __dir__)) }.freeze
  INK_CELL = 150
  INK_PAGE = <<~HTML
    <!doctype html><meta charset=utf-8>
    <style>
      @font-face { font-family: Boxes; src: url(/boxes.ttf); }
      @font-face { font-family: Colour; src: url(/colour.ttf); }
      body { margin: 0; background: #fff; }
      section { position: absolute; width: #{INK_CELL}px; height: #{INK_CELL}px; overflow: hidden; }
      p { position: absolute; left: 20px; top: 20px; margin: 0; font: 100px/100px Boxes; white-space: pre; color: #00f; }
      svg, canvas { display: block; }
    </style>
  HTML
  INK_COLOURS = {
    [255, 255, 255] => :white,
    [0, 0, 255]     => :blue,
    [255, 0, 0]     => :red,
    [0, 255, 0]     => :lime,
    [0, 0, 0]       => :black
  }.freeze

  # A session on the page of `body`, its fonts loaded and its canvases drawn.
  def page(body)
    simulated_session(->(env) {
      font = INK_FONT_FILES[env['PATH_INFO']]
      font ? [200, {'content-type' => 'font/ttf'}, [font]] : [200, {'content-type' => 'text/html'}, ["#{INK_PAGE}<body>#{body}"]]
    }).tap {|session|
      session.visit '/'
      session.evaluate_async_script('Promise.all([...document.fonts].map(f => f.load())).then(() => { window.draw?.forEach(f => f()); arguments[0](); })')
    }
  end

  def screenshot(session)
    path = File.join(Dir.tmpdir, "csim-ink-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot path
    Raster.read(path)
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # The colours each of `cells`, `[markup, points…]`, is drawn in at its points, px from its left top.
  def inks(cells)
    markup = cells.map.with_index {|(html, *), i| %(<section style="left: #{(i % 5) * INK_CELL}px; top: #{(i / 5) * INK_CELL}px">#{html}</section>) }
    image  = screenshot(page(markup.join))
    cells.map.with_index {|(_, *points), i|
      points.map {|x, y|
        pixel = image[((i % 5) * INK_CELL) + x, ((i / 5) * INK_CELL) + y].first(3)
        INK_COLOURS.fetch(pixel, pixel)
      }
    }
  end

  def text(style, text = 'X')
    %(<p style="#{style}">#{text}</p>)
  end

  # `color` half clear, over white.
  def half(color)
    color.map {|c| c == 0 ? be_within(2).of(127) : 255 }
  end

  # `commands` on a canvas's `context`, once its fonts have loaded.
  def canvas(commands)
    <<~HTML
      <canvas width=#{INK_CELL} height=#{INK_CELL}></canvas>
      <script>
        {
          const context = document.currentScript.previousElementSibling.getContext('2d');
          (window.draw ??= []).push(() => {
            context.font = '100px Boxes';
            context.fillStyle = '#00f';
            context.strokeStyle = 'red';
            context.lineWidth = 10;
            #{commands}
          });
        }
      </script>
    HTML
  end

  def svg(style, text = 'L')
    %(<svg width=#{INK_CELL} height=#{INK_CELL}><text x=20 y=100 style="font: 100px Colour; fill: #00f; #{style}">#{text}</text></svg>)
  end

  # (The X is at 20–70 across and 30–100 down.)
  it 'draws -webkit-text-stroke along the outline of each letter, over the fill or under it' do
    out, edge, inner, middle = [12, 60], [17, 60], [23, 60], [45, 60]
    expect(inks([
      [text('-webkit-text-stroke: 10px red'), out, edge, inner, middle],
      [text('-webkit-text-stroke: 10px red; paint-order: stroke'), out, edge, inner, middle],
      [text('-webkit-text-stroke: 10px red; color: transparent'), out, edge, inner, middle],
      [text('-webkit-text-stroke: 10px red; -webkit-text-fill-color: lime'), out, edge, inner, middle],
      # (…in the text's colour where it names none)
      [text('-webkit-text-stroke: 10px; -webkit-text-fill-color: lime'), out, edge, inner, middle],
      [text('-webkit-text-stroke: 0 red'), out, edge, inner, middle],
      [text('font-size: 50px; line-height: 100px; zoom: 2; left: 10px; top: 10px; line-height: 50px; -webkit-text-stroke: 5px red'), out, edge, inner, middle]
    ])).to eq([
      %i[white red red blue],
      %i[white red blue blue],
      %i[white red red white],
      %i[white red red lime],
      %i[white blue blue lime],
      %i[white white blue blue],
      %i[white red red blue]
    ])
  end

  # (…so that one shows through another: the two X's meet at 70. Its corners are mitered, as SVG's are by default: Chrome's,
  # Firefox rounding them, of which Compat says nothing)
  it 'draws the stroke of each letter apart, its corners mitered' do
    alone, both, corner = inks([[text('-webkit-text-stroke: 10px rgb(255 0 0 / 0.5); color: transparent', 'XX'), [17, 60], [70, 60], [16, 26]]]).first

    expect(alone).to match(half([255, 0, 0]))
    expect(both).to match([255, be_within(2).of(63), be_within(2).of(63)])
    expect(corner).to match(half([255, 0, 0]))
  end

  it 'casts no shadow of the stroke, and clips a background to it' do
    expect(inks([
      [text('-webkit-text-stroke: 10px red; text-shadow: 60px 0 lime'), [77, 60], [83, 60], [128, 60], [133, 60]],
      [text('-webkit-text-stroke: 10px transparent; color: transparent; background: lime; background-clip: text; width: 100px'), [23, 60], [45, 60], [73, 60], [80, 60]]
    ])).to eq([
      %i[white lime lime white],
      %i[lime lime lime white]
    ])
  end

  it 'strokes a canvas text with the pen of its state' do
    expect(inks([
      [canvas("context.strokeText('X', 20, 100);"), [12, 60], [17, 60], [23, 60], [45, 60], [16, 26]],
      [canvas("context.lineJoin = 'bevel'; context.strokeText('X', 20, 100);"), [17, 60], [16, 26]],
      [canvas("context.setLineDash([20, 200]); context.strokeText('X', 20, 100);"), [20, 90], [20, 40]],
      [canvas("context.scale(2, 1); context.strokeText('X', 10, 100);"), [12, 60], [28, 60], [32, 60]],
      # (…condensed with the text)
      [canvas("context.strokeText('X', 20, 100, 25);"), [16, 60], [18, 60], [21, 60], [24, 60]],
      # (…and an emoji, or a painting, as it is filled)
      [canvas("context.font = '100px Colour'; context.strokeText('M', 20, 100);"), [15, 60], [45, 40]]
    ])).to eq([
      %i[white red red white red],
      %i[red white],
      %i[red white],
      %i[red red white],
      %i[white red red white],
      %i[white red]
    ])
  end

  it 'draws each glyph of a canvas text over the one before, where that shows, and all of them over the shadows of all' do
    points = [[30, 60], [60, 60]]
    seen   = inks([
      [canvas("context.globalAlpha = 0.5; context.letterSpacing = '-25px'; context.fillText('XX', 20, 100);"), *points],
      [canvas("context.fillStyle = 'rgb(0 0 255 / 0.5)'; context.letterSpacing = '-25px'; context.fillText('XX', 20, 100);"), *points],
      [canvas("context.globalCompositeOperation = 'xor'; context.letterSpacing = '-25px'; context.fillText('XX', 20, 100);"), *points],
      [canvas("context.globalAlpha = 0.5; context.letterSpacing = '-25px'; context.shadowColor = '#0f0'; context.shadowOffsetX = 30; context.fillText('XX', 20, 100);"), [60, 60], [85, 60]]
    ])
    once  = half([0, 0, 255])
    twice = [be_within(2).of(63), be_within(2).of(63), 255]

    expect(seen[0]).to match([once, twice])
    expect(seen[1]).to match([once, twice])
    expect(seen[2]).to eq(%i[blue white])
    # (…two of the letters over one of the shadows, and one over the two)
    expect(seen[3]).to match([[be_within(2).of(31), be_within(2).of(63), be_within(2).of(223)], [be_within(2).of(31), be_within(2).of(127), be_within(2).of(159)]])
  end

  # (…each glyph over the one before in it, and that as deep as `globalAlpha` has it: Firefox's. Chrome has `globalAlpha` thin
  # each glyph, and `copy` keep one shape of them)
  it 'composites a canvas text as one with an operator that clears what is outside of a shape' do
    line  = "context.letterSpacing = '-25px'; context.fillText('XX', 20, 100);"
    blue  = "context.fillStyle = 'rgb(0 0 255 / 0.5)';"
    under = "context.fillStyle = 'red'; context.fillRect(0, 0, 150, 150); context.fillStyle = '#00f';"
    seen  = inks([
      [canvas("context.globalAlpha = 0.5; context.globalCompositeOperation = 'copy'; #{line}"), [30, 60], [60, 60], [120, 60]],
      [canvas("#{blue} context.globalCompositeOperation = 'copy'; #{line}"), [30, 60], [60, 60], [120, 60]],
      [canvas("#{under} #{blue} context.globalCompositeOperation = 'source-in'; #{line}"), [30, 60], [60, 60], [120, 60]],
      [canvas("#{under} context.globalAlpha = 0.5; context.globalCompositeOperation = 'source-in'; #{line}"), [30, 60], [60, 60], [120, 60]]
    ])
    once  = half([0, 0, 255])
    twice = [be_within(2).of(63), be_within(2).of(63), 255]

    expect(seen).to match([[once, once, :white], [once, twice, :white], [once, twice, :white], [once, once, :white]])
  end

  # (…of the letters off the canvas too: 50px each and 40 apart, two of them to the left of it, whose shadows are at 20–110)
  it 'casts the shadow of all of a canvas text it composites as one' do
    drawn = canvas(<<~JS)
      context.fillStyle = 'rgb(0 0 255 / 0.5)';
      context.letterSpacing = '-10px';
      context.shadowColor = 'lime';
      context.shadowOffsetX = 100;
      context.globalCompositeOperation = 'source-out';
      context.fillText('XXXX', -80, 100);
    JS

    expect(inks([[drawn, [10, 60], [30, 60]]])).to match([[half([0, 0, 255]), [be_within(2).of(191), be_within(2).of(191), 255]]])
  end

  # (…under any operator but `source-over`, each thinned by `globalAlpha` first: X at 10–60 and 40–90, their shadows 60 down)
  it 'composites a canvas text that casts a shadow as one, by an operator that is not source-over' do
    text = lambda {|op, style|
      canvas(<<~JS)
        context.fillStyle = '#fff'; context.fillRect(0, 0, 150, 80);
        context.shadowColor = 'red'; context.shadowOffsetY = 70; context.letterSpacing = '-20px'; context.font = '100px Boxes';
        context.globalCompositeOperation = '#{op}';
        #{style}; context.fillText('XX', 10, 70);
      JS
    }
    # (…and what shows of white under it)
    once   = [be_within(2).of(255), be_within(2).of(127), be_within(2).of(127)]
    twice  = [be_within(2).of(255), be_within(2).of(63), be_within(2).of(63)]
    points = [[20, 100], [50, 100], [80, 100]]
    thin   = "context.fillStyle = 'rgb(0 0 255 / 0.5)'"
    faded  = "context.fillStyle = '#00f'; context.globalAlpha = 0.5"

    expect(inks(%w[xor lighter multiply difference].flat_map {|op| [[text.(op, thin), *points], [text.(op, faded), *points]] })).to all(match([once, twice, once]))
  end

  # (…and so the shadow leaves of the canvas what the shape then goes by)
  it 'composites a canvas shape after its shadow with an operator that clears what is outside of a shape' do
    drawn = ->(operator) {
      canvas(<<~JS)
        context.fillStyle = 'red';
        context.fillRect(0, 0, 150, 150);
        context.fillStyle = '#00f';
        context.shadowColor = 'lime';
        context.shadowOffsetX = 40;
        context.globalCompositeOperation = '#{operator}';
        context.fillRect(20, 20, 80, 80);
      JS
    }

    expect(inks(%w[source-in source-out destination-in destination-atop copy].map {|operator| [drawn.(operator), [40, 50], [80, 50], [120, 50]] })).to eq([
      %i[white blue white],
      %i[blue blue white],
      %i[white red white],
      %i[blue red white],
      %i[blue blue white]
    ])
  end

  # (…at the opacity of its fill, and once more by its stroke, where a font asks for the text's colour in the stroke's: Chrome's
  # but that it thins that colour twice. Firefox leaves the font's own colours opaque, and a stroke's black)
  it 'draws the glyphs of an SVG text that have colours of their own in them' do
    left, right, outside = [45, 40], [95, 40], [16, 40]
    drawn = inks([
      [svg(''), left, right, outside],
      [svg('fill: none'), left, right, outside],
      [svg('fill: none; stroke: lime; stroke-width: 10px'), left, right, outside],
      [svg('font-size: 50px', 'SX'), [50, 80], [80, 80]],
      [svg('opacity: 0.5'), left, right],
      [svg('fill-opacity: 0.5'), left, right],
      [svg('font-palette: --other') + '<style>@font-palette-values --other { font-family: Colour; base-palette: 1; }</style>', left, right],
      [svg('', '<tspan font-family=Boxes>X</tspan>'), left, right]
    ])

    expect(drawn.values_at(0, 1, 2, 3, 6, 7)).to eq([
      %i[blue red white],
      %i[white white white],
      %i[lime red white],
      %i[lime blue],
      [:blue, [255, 255, 0]],
      %i[blue white]
    ])
    expect(drawn.values_at(4, 5)).to all(match([half([0, 0, 255]), half([255, 0, 0])]))
  end

  # (…as a page's text: of a line turned round by its characters, each the 50px of its glyph and 5 on)
  it 'spaces the letters of a canvas text in the order they are drawn in' do
    turned = "context.font = '50px Colour'; context.letterSpacing = '5px';"
    expect(inks([
      [canvas("#{turned} context.fillText('\\u202eXL', 20, 100);"), [22, 80], [60, 80], [72, 80], [78, 80], [123, 80], [128, 80]],
      [canvas("#{turned} context.direction = 'rtl'; context.fillText('\\u202dXL', 130, 100);"), [22, 80], [68, 80], [72, 80], [78, 80], [120, 80], [128, 80]]
    ])).to eq([
      %i[blue red white blue blue white],
      %i[blue blue white blue red white]
    ])
  end

  it 'takes a font of no size on a canvas, and draws nothing in it' do
    drawn, = inks([[canvas("context.font = '0px Boxes'; context.fillText(context.font, 20, 100); context.font = '100px Boxes'; context.fillText('X', 20, 100);"), [30, 60]]])
    expect(drawn).to eq([:blue])

    expect(page('<canvas style="font-size: 36px"></canvas>').evaluate_script(<<~JS)).to eq(['0px serif', 'bold 0px serif', '0px serif', '20px serif'])
      (() => {
        const context = document.querySelector('canvas').getContext('2d');
        return ['0px serif', 'bold 0em serif', 'calc(1px - 9px) serif', 'calc(100% - 0.5em + 2px) serif'].map(font => {
          context.font = '10px serif';
          context.font = font;
          return context.font;
        });
      })()
    JS
  end

  # (…their widths being those of the letters unjoined, as nothing shapes a line)
  it 'keeps joined letters, and an emoji of several characters, whole under letter-spacing' do
    picture = ->(style, text) { screenshot(page(%(<p style="font: 40px sans-serif; #{style}">#{text}</p>))).rgba }

    ['سلام', 'سَلَامٌ', '👨‍👩‍👧', "1\u{FE0F}\u{20E3}"].each do |text|
      expect(picture.('letter-spacing: 5px', text)).to eq(picture.('', text))
    end
    expect(picture.('letter-spacing: 5px', 'ab')).not_to eq(picture.('', 'ab'))
  end

  # (Chrome's and Firefox's the height of the line; Firefox's line of no mark is 48 high)
  it 'makes room for the marks in the line, as far as its line-height has none' do
    session = page(<<~HTML)
      <style>p { position: static; font: 40px Boxes; }</style>
      <p>X</p>
      <p style="text-emphasis: dot">X</p>
      <p style="text-emphasis: dot; text-emphasis-position: under right">X</p>
      <p style="text-emphasis: dot; line-height: 3">X</p>
      <p>X<span style="text-emphasis: dot">X</span></p>
      <p style="text-emphasis: ''">X</p>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('p')].map(p => p.getBoundingClientRect().height)")).to eq([40, 60, 60, 120, 60, 40])
  end

  # (…a font whose line is taller than its em box has part of that room: 50px of CJK, 72 high, is 75 with marks over it in Firefox,
  # and in Chrome but for a block's first line, 83 with nothing over it. Under it, 89 in Chrome; Firefox has as much as over it)
  it "makes no more room for the marks over a block's own text than the font's line leaves to make" do
    session = page(<<~HTML)
      <style>p { position: static; font: 50px "Noto Sans CJK JP"; text-emphasis: dot; }</style>
      <p>漢</p><p style="line-height: 1.448">漢</p><p style="line-height: 1">漢</p><p style="text-emphasis-position: under right">漢</p><p style="font: 50px Arial">a</p>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('p')].map(p => p.getBoundingClientRect().height)")).to eq([75, 75, 72, 89, 75])
  end

  # (Chrome's of a first line; Firefox's, 86 and 34.5, are of any.)
  it "makes room for the marks over an inline box's text past the font's line" do
    session = page(<<~HTML)
      <style>p { position: static; margin: 0; font: 50px "Noto Sans CJK JP"; } span { text-emphasis: dot; }</style>
      <p>a<span>漢</span></p><p style="font-size: 20px">a<span>漢</span></p><p style="line-height: 1.5"><span>漢</span></p>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('p')].map(p => p.getBoundingClientRect().height)")).to eq([83, 34, 85])
  end

  # (…though css-pseudo-4 has it apply there; Firefox's lines of no mark are 48 high, its others 60)
  it 'takes no text-emphasis from ::first-line and ::first-letter' do
    session = page(<<~HTML)
      <style>
        p { position: static; font: 40px Boxes; }
        .marked { text-emphasis: dot; }
        .line::first-line, .letter::first-letter { text-emphasis: dot; }
        .marked.line::first-line, .marked.letter::first-letter { text-emphasis: none; }
      </style>
      <p class="line">X</p>
      <p class="letter">X</p>
      <p class="marked line">X</p>
      <p class="marked letter">X</p>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('p')].map(p => p.getBoundingClientRect().height)")).to eq([40, 40, 60, 60])
  end

  # (…on the side of a vertical line its marks are on: its right, but where the property says its left)
  it 'makes room for the marks beside a vertical line' do
    session = page(<<~HTML)
      <style>p { position: static; float: left; font: 40px Boxes; writing-mode: vertical-rl; text-emphasis: dot; }</style>
      #{['', 'under', 'under right', 'over left', 'under left'].map {|position| %(<p style="text-emphasis-position: #{position}">X</p>) }.join}
    HTML

    expect(session.evaluate_script(<<~JS)).to eq([[60, 0], [60, 0], [60, 0], [60, 20], [60, 20]])
      [...document.querySelectorAll('p')].map(p => {
        const range = document.createRange();
        range.selectNodeContents(p);
        const box = p.getBoundingClientRect();
        return [box.width, range.getBoundingClientRect().left - box.left];
      })
    JS
  end

  # (…of a letter that `font-size-adjust` has at 100px)
  it 'draws the whole of the shadow of a text larger than its font-size' do
    expect(inks([
      [text('font-size: 16px; line-height: 16px; top: 90px; font-size-adjust: 3.125; text-shadow: 60px 0 lime'), [45, 65], [45, 120], [105, 65], [105, 120]]
    ])).to eq([%i[blue blue lime lime]])
  end

  # …and of an SVG text, as many CSS pixels from it and as soft whatever scales it, turned with it and with its glyphs, its lines
  # and its stroke cast as it is; a vertical one's across the page and down it (Firefox; Chrome turns that with the line).
  it 'draws the shadow of an SVG text' do
    shadow = ->(style, attributes = '', text = 'X') {
      %(<svg width=#{INK_CELL} height=#{INK_CELL}><g #{attributes}><text x=20 y=100 style="font: 100px Boxes; fill: #00f; text-shadow: 40px 20px lime; #{style}">#{text}</text></g></svg>)
    }
    expect(inks([
      [shadow.(''), [45, 60], [85, 60], [85, 115], [62, 115], [30, 115]],
      [shadow.('font-size: 50px', 'transform="translate(-20 -100) scale(2)"'), [45, 60], [85, 60], [85, 115], [62, 115], [30, 115]],
      [shadow.('', 'transform="rotate(90 45 65)"'), [45, 60], [25, 100], [55, 100], [70, 100]],
      [shadow.('text-shadow: 40px 20px'), [85, 60]],
      [shadow.('text-shadow: 40px 20px lime, 60px 0 red'), [85, 60], [110, 40]],
      [shadow.('fill: none'), [45, 60], [85, 60]],
      [shadow.('fill: none; stroke: #00f; stroke-width: 10px'), [45, 60], [70, 40], [85, 60], [110, 60]],
      [shadow.('', '', '<tspan style="text-shadow: none">X</tspan>'), [45, 60], [85, 60]],
      [shadow.('text-decoration: underline'), [45, 60], [85, 60], [85, 115]]
    ])).to eq([
      %i[blue lime lime lime white],
      %i[blue lime lime lime white],
      %i[blue lime lime white],
      %i[black],
      %i[lime red],
      %i[white white],
      %i[white blue white lime],
      %i[blue white],
      %i[blue lime lime]
    ])
  end

  # (…a glyph of colours of its own as its shape in the shadow's)
  it 'draws the shadow of a colour glyph of an SVG text in its one colour' do
    expect(inks([
      [svg('text-shadow: 0 -50px lime'), [45, 10], [95, 10], [45, 80], [95, 80]],
      [svg('text-shadow: 0 -50px lime; fill: none'), [45, 10], [45, 80]]
    ])).to eq([%i[lime lime blue red], %i[white white]])
  end

  # The offsets are across the page and down it: Firefox's. Chrome turns them with the line, but those of an upright character.
  it 'draws the shadow of a vertical text, and of its marks, as far from them as it says' do
    style = "font: 40px/60px Boxes; writing-mode: vertical-rl; text-emphasis: 'X' red; text-shadow: 10px 60px lime"
    expect(inks([
      [text(style), [50, 30], [83, 30], [60, 90], [93, 90], [14, 30]],
      [text("#{style}; text-orientation: upright"), [52, 35], [81, 35], [62, 95], [91, 95], [14, 35]]
    ])).to all(eq(%i[blue red lime lime white]))
  end

  # …the marks as far from an upright character as any (a `W` as wide as it is high and an `i` alike), and one of an SVG text's
  # with its shadow where a turned one's is. Both engines' figures, within 2px.
  it 'draws the marks and the shadow of an upright character' do
    style  = 'font: 30px/60px Arial; writing-mode: vertical-rl; text-orientation: upright'
    image  = screenshot(page(<<~HTML))
      <p style="#{style}; text-emphasis: dot red">EmW</p>
      <svg style="position: absolute; left: 100px; top: 0" width=110 height=150><text x=70 y=10 style="#{style}; text-shadow: 20px 5px red">EmW</text></svg>
    HTML
    red    = ->(across, down) { across.to_a.product(down.to_a).select {|x, y| image[x, y].then {|r, g, b| r > 200 && g < 90 && b < 90 } }.map(&:first).minmax }

    expect(red.(20...100, 0...150)).to match([be_within(2).of(73), be_within(2).of(75)])
    expect(red.(100...210, 0...150)).to match([be_within(2).of(177), be_within(2).of(204)])
  end

  # (…where the font has no such mark, but has the letter with it: Chrome and Firefox)
  it 'draws a letter and a mark as the one character they make' do
    decomposed = ['n&#x303;', 'e&#x302;', 'A&#x30A;']
    composed   = %w[ñ ê Å]
    cells      = (decomposed + composed).map.with_index {|c, i| %(<p style="left: #{(i % 3) * 100}px; top: #{(i / 3) * 100}px; font: 40px/100px monospace">#{c}</p>) }
    image      = screenshot(page(cells.join))
    ink        = ->(top) { (0...300).to_a.product((0...100).to_a).select {|x, y| image[x, top + y][0] < 128 } }

    expect(ink.(0)).to eq(ink.(100))
    expect(ink.(0)).not_to be_empty
  end

  # (…a stroke down the line, the corner of a bracket and the dot of a comma: Chrome and Firefox, within 2px)
  it 'draws an upright character in its vertical form' do
    chars  = %w[ー 「 、]
    boxes  = chars.map.with_index {|c, i| %(<p style="left: #{i * 100}px; top: 0; font: 60px 'Noto Sans CJK JP'; line-height: 60px; writing-mode: vertical-rl; text-orientation: upright">#{c}</p>) }
    image  = screenshot(page(boxes.join))
    extent = ->(i) { (0...60).to_a.product((0...60).to_a).select {|x, y| image[(i * 100) + x, y][2] > 200 && image[(i * 100) + x, y][0] < 100 }.transpose.map(&:minmax) }

    forms  = [[[27, 32], [6, 52]], [[17, 58], [39, 57]], [[41, 56], [4, 18]]]
    expect(chars.each_index.map(&extent)).to match(forms.map {|sides| sides.map {|side| side.map {|v| be_within(2).of(v) } } })
  end

  # …and on the line's middle, whatever the font: Firefox's. Chrome has it there in the CJK font alone, 7px off it in Arial.
  it 'draws an upright character on the central baseline of its line' do
    # (…one of an ascent of its own too, whose middle the line goes by)
    fonts  = ['Noto Sans CJK JP', 'Arial', 'Noto Serif', 'Raised']
    boxes  = fonts.map.with_index {|font, i| %(<p style="left: #{i * 100}px; top: 0; font: 60px '#{font}'; line-height: 60px; writing-mode: vertical-rl">漢</p>) }
    texts  = fonts.map.with_index {|font, i| %(<text x="#{(i * 100) + 30}" y="100" style="font: 60px '#{font}'; writing-mode: vertical-rl">漢</text>) }
    raised = '<style>@font-face { font-family: Raised; src: local("Noto Sans CJK JP"); ascent-override: 150%; descent-override: 20% }</style>'
    image  = screenshot(page("#{raised}#{boxes.join}<svg width='400' height='200' style='position: absolute; left: 0; top: 0; fill: #00f'>#{texts.join}</svg>"))
    middle = ->(i, top) { (0...99).select {|x| (top...top + 60).any? {|y| image[(i * 100) + x, y][0] < 100 } }.minmax.sum / 2.0 }

    expect([0, 100].product([0, 1, 2, 3]).map {|top, i| middle.(i, top) }).to all(be_within(1).of(29.5))
  end

  # (…as Chrome and Firefox do: css-writing-modes-4 §5.1)
  it 'draws upright Arabic letters each by itself' do
    upright = 'top: 0; font: 40px Arial; line-height: 60px; writing-mode: vertical-rl; text-orientation: upright'
    image   = screenshot(page(['بب', 'ب'].map.with_index {|text, i| %(<p style="left: #{i * 100}px; #{upright}">#{text}</p>) }.join))
    ink     = ->(left) { (0...60).to_a.product((0...150).to_a).sum {|x, y| 255 - image[left + x, y][0] } }

    expect(ink.(100)).to be > 10_000
    expect(ink.(0).fdiv(ink.(100))).to be_within(0.02).of(2)
  end

  # (…whose direction is left to right whatever it declares: Firefox, and css-writing-modes-4 §5.1)
  it "writes an upright item's marker in the one direction" do
    list   = 'position: absolute; left: 0; top: 0; margin: 0; padding: 50px 0; font: 30px Arial; writing-mode: vertical-rl; text-orientation: upright'
    images = %w[ltr rtl].map {|direction| screenshot(page(%(<ol style="#{list}; direction: #{direction}"><li>a</ol>))).rgba }

    expect(images[1]).to eq(images[0])
  end

  # …a keycap's mark in the emoji face that has it: Firefox's figures. Chrome draws a box of none, 20 wide.
  it "gives a keycap's mark the width it has after a character that is no emoji" do
    session = page(<<~HTML)
      <style>span { font: 20px "Noto Sans CJK JP"; }</style>
      <span>1</span><span>1&#x20E3;</span><span>1&#xFE0F;&#x20E3;</span><span>a&#x20E3;</span><span>a&#xFE0F;&#x20E3;</span>
    HTML

    expect(session.evaluate_script("[...document.querySelectorAll('span')].map(s => s.getBoundingClientRect().width)")).to match([11.1, 36.1, 25, 36.3, 36.3].map {|width| be_within(0.2).of(width) })
  end

  # The line of a control's value has the room its marks need, and is centred in the field with it: the text is lower, and the
  # marks show as far as the field goes. Chrome's figures, and Firefox's of the button, 36 high; Firefox leaves a
  # field's text where it is without marks. A field with nothing in it has none.
  it "makes room for emphasis marks in a control's line" do
    session = page(<<~HTML)
      <style>input { font: 20px Arial; margin: 0; text-emphasis: dot red; } i { display: inline-block; }</style>
      <div><input value=Hello><i></i></div><div><input value=Hello style="height: 60px"><i></i></div><div><input><i></i></div>
      <div><input type=button value=Hello><i></i></div>
    HTML
    figures = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('input')].map(input => {
        const box = input.getBoundingClientRect();
        return [box.height, input.nextSibling.getBoundingClientRect().bottom - box.top];
      })
    JS

    expect(figures).to eq([[29, 25], [66, 43.5], [29, 21], [36, 28]])
  end

  # The mark is an X of Boxes at 25px, 12.5 wide and 17.5 high, its middle over the middle of its letter, and its em box on
  # the letter's, which goes from 65 to 115 round a baseline at 105.
  it 'draws an emphasis mark over each character, or under it' do
    style = "font-size: 50px; top: 40px; text-emphasis: 'X' red"
    over, letter, under = [32, 52], [32, 90], [32, 127]
    expect(inks([
      [text(style), over, letter, under, [24, 52], [41, 52]],
      [text("#{style}; text-emphasis-position: under right"), over, letter, under],
      [text("#{style}; text-emphasis: 'Xx'"), over, letter],
      [text("#{style}; text-emphasis: none"), over, letter],
      [text("#{style}; color: transparent"), over, letter],
      [text(style, 'X X'), [32, 52], [50, 52], [67, 52]]
    ])).to eq([
      %i[red blue white white white],
      %i[white blue red],
      %i[blue blue],
      %i[white blue],
      %i[red white],
      %i[red white red]
    ])
  end
end
