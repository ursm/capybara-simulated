# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A character is set in the first family of its `font-family` list that has a glyph for it (CSS Fonts 4 §5: "If no
# matching face exists or the matched face does not contain a glyph for the character to be rendered, the next family
# name is selected"; only past the list "the user agent performs an installed font fallback procedure"), and an
# `@font-face` covers a character only where its `unicode-range` and its own character map both do (§4.5: "the effective
# character map is the intersection"). Its width, the line it raises (font_fallback_line_box_spec.rb) and its paint are
# that face's. A web font of a family after the first available font's is downloaded only once a character falls back
# to it (§4.8.1: fonts "only downloaded when used"). In the specs' fonts: Liberation Sans (Arial) sets no Thai and no ⚓,
# Noto Sans Symbols sets ⚓ on a 33px line, Noto Color Emoji on a 19px one. The figures are Chrome 159's and Firefox 162's
# but for Firefox's rounding of Arial's own line (19, csim-bench hv12 `p1` – `p5`).
RSpec.describe 'font family fallback' do
  FAMILY_THAI_FACE = File.binread(File.expand_path('fonts/NotoSansThai-Regular.ttf', __dir__))
  FAMILY_LATIN_FACE = File.binread(File.expand_path('fonts/LiberationSans-Regular.ttf', __dir__))
  FAMILY_NOTO_FACE = File.binread(File.expand_path('fonts/NotoSans-Regular.ttf', __dir__))
  FAMILY_EMOJI_FACE = File.binread(File.expand_path('fonts/NotoColorEmoji.ttf', __dir__))

  FAMILY_FACES = <<~CSS
    @font-face { font-family: W; src: url(/thai.ttf); size-adjust: 200% }
    @font-face { font-family: W2; src: url(/latin.ttf) }
    @font-face { font-family: R; src: url(/latin.ttf); unicode-range: U+0000-FFFF }
    @font-face { font-family: N; src: url(/noto.ttf); size-adjust: 50% }
    @font-face { font-family: E; src: url(/emoji.ttf); size-adjust: 200% }
  CSS

  def family_session(body, mode: :simulated, css: '')
    html = <<~HTML
      <!doctype html><meta charset="utf-8">
      <style>body { margin: 0; background: #fff; color: #000 } div { width: 600px; font: 16px Arial } #{FAMILY_FACES} #{css}</style>
      #{body}
    HTML
    fonts = {'/thai.ttf' => FAMILY_THAI_FACE, '/latin.ttf' => FAMILY_LATIN_FACE, '/noto.ttf' => FAMILY_NOTO_FACE, '/emoji.ttf' => FAMILY_EMOJI_FACE}
    s = simulated_session(->(env) {
      fonts.key?(env['PATH_INFO']) ? [200, {'content-type' => 'font/ttf'}, [fonts[env['PATH_INFO']]]] : [200, {'content-type' => 'text/html'}, [html]]
    }, mode:)
    s.visit '/'
    s.evaluate_async_script('document.fonts.ready.then(() => arguments[0]())')
    s
  end

  # Each div's height, and its span's width.
  def boxes(body, css: '')
    family_session(body, css:).evaluate_script(<<~JS)
      [...document.body.children].map((d) => [d.getBoundingClientRect().height, +d.firstElementChild.getBoundingClientRect().width.toFixed(2)])
    JS
  end

  # Each face's status, by family.
  def statuses(session)
    session.evaluate_script('Object.fromEntries([...document.fonts].map((f) => [f.family, f.status]))')
  end

  it 'sets a character the first family lacks in the next family that has it' do
    got = boxes(<<~HTML)
      <div style="font-family: Arial, W"><span>ก ข ค</span></div>
      <div style="font-family: Arial, W"><span>abc กขค def</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols'"><span>⚓</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols'"><span>a⚓b</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols', W"><span>a⚓กb</span></div>
      <div style="font-family: Arial, W, 'Noto Sans Symbols'"><span>a⚓กb</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols'; line-height: 20px"><span>a⚓b</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols'"><span>a⚓&#x301;b</span></div>
      <div style="font-family: Arial, 'Noto Sans CJK JP'"><span>日本</span></div>
      <div style="font-family: N, Arial"><span>abc ⚓ é</span></div>
      <div style="font-family: N, 'Noto Sans Symbols'"><span>abc⚓</span></div>
      <div style="font-family: Arial, N"><span>abc ǅ</span></div>
    HTML
    expect(got).to eq([
      [48, 65.24],  # Chrome and Firefox 65.25: Noto Sans Thai at twice the size
      [48, 113.28], # 113.30
      [33, 12.13],  # Chrome 12.14, Firefox 12.13
      [33, 29.92],  # Chrome 29.94, Firefox 29.93
      [48, 49.12],  # 49.13
      [48, 49.12],
      [20, 29.92],
      [33, 29.92],
      [24, 32.0],   # Chrome 32.02, Firefox 32.00
      [19, 41.84],  # Chrome 41.89, Firefox 41.92: Noto Sans at half the size, ⚓ past Arial in the emoji face
      [33, 25.38],  # Chrome 25.39, Firefox 25.37
      [18, 49.8]    # ǅ, which Arial lacks, in Noto Sans at half the size
    ])
  end

  # Past the list, a character is asked of the standard font (Times New Roman, in the text's own weight and slant) before
  # the system's fonts: the letters of a script no family of the list has, and the symbols it does have.
  it 'sets a character the list lacks in the standard font before any other installed one' do
    got = boxes(<<~HTML, css: "div { font: 20px/30px 'Noto Sans CJK JP' }")
      <div><span>שלום</span></div>
      <div><span>αβγδ</span></div>
      <div><span>ẠƏǼ</span></div>
      <div style="font-weight: bold"><span>αβγ</span></div>
      <div style="font-weight: bold; font-style: italic"><span>αβγ</span></div>
      <div style="font-family: 'Noto Sans Symbols'"><span>жук</span></div>
      <div style="font-family: 'Noto Sans Thai'"><span>→⇒∀</span></div>
    HTML
    # (…the last 46 in Firefox)
    expect(got.map {|_, width| width.round(1) }).to eq([41.1, 38.9, 46.7, 31.1, 29.6, 33.5, 44.0])
  end

  # Past more members than a byte counts: 130 faces scoped to code points no text uses, before the family that sets Thai.
  it 'finds the family that has a character past any number of faces before it' do
    many = (0...130).map {|i| "@font-face { font-family: Many; src: url(/latin.ttf); unicode-range: U+#{format('%X', 0xE000 + i)} }" }.join("\n")
    expect(boxes(<<~HTML, css: many)).to eq([[48, 37.0], [48, 37.0]])
      <div style="font-family: Arial, Many, W"><span>aกb</span></div>
      <div style="font-family: Arial, W"><span>aกb</span></div>
    HTML
  end

  # A first available font that sets no letters — a colour emoji one — falls back to the rest of the list, a family of
  # it that sets no letters either included (Chrome and Firefox: 48, 37; `emoji, W` 34.31 in Chrome, where Firefox sets
  # the letters in its own serif, 38.02).
  it 'falls back from a face that sets no letters to the rest of the list' do
    expect(boxes(<<~HTML)).to eq([[48, 37.0], [48, 34.3]])
      <div style="font-family: emoji, W, Arial"><span>aกb</span></div>
      <div style="font-family: emoji, W"><span>aกb</span></div>
    HTML
  end

  # A face whose `unicode-range` covers a character it has no glyph for passes the character on to the next family, as
  # a face of no range does — not to the installed font fallback, which sets ⚓ in the colour emoji face (19).
  it "passes a character a face's range covers but its file lacks to the next family" do
    expect(boxes(<<~HTML)).to eq([[33, 29.92], [33, 29.92]])
      <div style="font-family: R, 'Noto Sans Symbols'"><span>a⚓b</span></div>
      <div style="font-family: W2, 'Noto Sans Symbols'"><span>a⚓b</span></div>
    HTML
  end

  # A pictograph in its emoji presentation is a colour glyph's: of the list's first family that has one — E, the colour
  # emoji face at twice the size — else the colour emoji face fontconfig finds, whatever the families map in black;
  # in its text presentation, the first family's that has it. (Chrome; Firefox the same for the symbols face, and reads
  # no colour bitmap font of a page's: E is an error there.)
  it 'keeps a pictograph in its emoji presentation in a colour face' do
    got = boxes(<<~HTML)
      <div style="font-family: Arial, 'Noto Sans Symbols'"><span>a&#x2693;&#xFE0F;b</span></div>
      <div style="font-family: Arial, 'Noto Sans Symbols'"><span>a&#x2693;&#xFE0E;b</span></div>
      <div style="font-family: Arial, E"><span>a&#x2693;&#xFE0F;b</span></div>
      <div style="font-family: Arial, E"><span>a😀b</span></div>
    HTML
    expect(got).to eq([[19, 37.72], [33, 29.92], [38, 57.64], [38, 57.64]]) # Chrome 37.77, 29.94, 57.73, 57.73
  end

  it 'downloads a later family only once a character falls back to it' do
    s = family_session(<<~HTML)
      <div style="font-family: Arial, W"><span>abc def</span></div>
      <div style="font-family: Arial, W2"><span>abc ⚓ def</span></div>
    HTML
    expect(statuses(s)).to eq('W' => 'unloaded', 'W2' => 'loaded', 'R' => 'unloaded', 'N' => 'unloaded', 'E' => 'unloaded')
    s.execute_script("document.querySelector('span').textContent = 'abc ก def'")
    s.evaluate_async_script('requestAnimationFrame(() => document.fonts.ready.then(() => arguments[0]()))')
    expect(statuses(s)['W']).to eq('loaded')
    expect(s.evaluate_script("document.querySelector('div').getBoundingClientRect().height")).to eq(48)
  end

  # Painted in the face it was measured in: the anchor of `Arial, 'Noto Sans Symbols'` is the anchor of `'Noto Sans
  # Symbols'` alone, pixel for pixel — on a baseline of its own, its line's first available font being another.
  it 'paints a character in the family it fell back to' do
    Capybara.register_driver(:sim_family_fallback) {|app| Capybara::Simulated::Driver.new(app, viewport: [100, 160]) }
    s = family_session(<<~HTML, mode: :sim_family_fallback)
      <div style="font: 40px/80px Arial, 'Noto Sans Symbols'; height: 80px"><span>⚓</span></div>
      <div style="font: 40px/80px 'Noto Sans Symbols'; height: 80px"><span>⚓</span></div>
    HTML
    path = File.join(Dir.tmpdir, "csim-family-fallback-#{Process.pid}-#{rand(1 << 32)}.png")
    s.driver.save_screenshot(path)
    img = Raster.read(path)
    # (…each row's inked part: its rows of ink, cut to the columns of any)
    inked = [0, 80].map {|top|
      rows = (top...top + 80).map {|y| (0...img.width).map {|x| img[x, y] } }.reject {|row| row.all? {|px| px == [255, 255, 255, 255] } }
      columns = (0...img.width).reject {|x| rows.all? {|row| row[x] == [255, 255, 255, 255] } }
      rows.map {|row| row[columns.first..columns.last] }
    }
    expect(inked[0]).not_to be_empty
    expect(inked[0]).to eq(inked[1])
  ensure
    File.delete(path) if path && File.exist?(path)
  end
end
