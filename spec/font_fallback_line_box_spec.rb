# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A character the font does not map is set in the face fontconfig finds for it (text.rs `fallback_for`), and under a
# `line-height` of `normal` that face's ascent and descent raise the line it lands on (CSS Inline 3 §5.3: "When its
# computed line-height is normal, the layout bounds of an inline box encloses all its glyphs, going from the highest A to
# the deepest D … When its computed line-height is not normal, its layout bounds are derived solely from metrics of its
# first available font (ignoring glyphs from other fonts)"). In the specs' fonts: Liberation Sans (Arial) makes an 18px
# line at 16px, Noto Sans CJK 24 (19 up, 5 down), Noto Color Emoji 19, Noto Sans Symbols 33, Noto Sans Thai 24. The
# figures are Chrome 159's, and Firefox 162's but for its own rounding (it rounds a face's ascent and descent up: Arial's
# line is 19 there, a 32px CJK line 48) — csim-bench hv8 `p1`, `p2`, `p4`.
RSpec.describe 'font fallback line box' do
  FALLBACK_THAI_FACE = File.binread(File.expand_path('fonts/NotoSansThai-Regular.ttf', __dir__))
  FALLBACK_LATIN_FACE = File.binread(File.expand_path('fonts/LiberationSans-Regular.ttf', __dir__))

  def heights(body)
    html = <<~HTML
      <!doctype html><meta charset="utf-8">
      <style>
        body { margin: 0 }
        div { width: 400px; font: 16px Arial }
        @font-face { font-family: U; src: url(/latin.ttf) }
        @font-face { font-family: U; src: url(/thai.ttf); unicode-range: U+0E00-0E7F }
      </style>
      #{body}
    HTML
    fonts = {'/latin.ttf' => FALLBACK_LATIN_FACE, '/thai.ttf' => FALLBACK_THAI_FACE}
    s = simulated_session(->(env) {
      fonts.key?(env['PATH_INFO']) ? [200, {'content-type' => 'font/ttf'}, [fonts[env['PATH_INFO']]]] : [200, {'content-type' => 'text/html'}, [html]]
    })
    s.visit '/'
    s.evaluate_async_script("document.fonts.load('16px U', '\u0E01').then(() => document.fonts.ready).then(() => arguments[0]())")
    s.evaluate_script(<<~JS)
      [...document.body.children].map((d) => {
        const s = d.querySelector('span'), top = d.getBoundingClientRect().top;
        return s ? [d.getBoundingClientRect().height, s.getBoundingClientRect().top - top, s.getBoundingClientRect().height] : d.getBoundingClientRect().height;
      })
    JS
  end

  it "raises a line to the face a character falls back to, the text's own content box unmoved", :aggregate_failures do
    got = heights(<<~HTML)
      <div><span>日本語</span></div>
      <div><span>abc😀def</span></div>
      <div><span>①②</span></div>
      <div style="font-size: 32px"><span>日本語</span></div>
      <div style="font-family: monospace"><span>abc日本語</span></div>
      <div><span>é ü ñ “quotes” — –</span></div>
    HTML
    expect(got[0]).to eq([24, 5, 17])   # the baseline 19 down, Arial's 14 above it
    expect(got[1]).to eq([19, 1, 17])
    expect(got[2]).to eq([33, 10, 17])
    expect(got[3]).to eq([46, 8, 36])   # Firefox 48
    expect(got[4]).to eq([24, 2, 22])
    expect(got[5]).to eq([18, 0, 17])   # Arial sets them all
  end

  # A `unicode-range` member that sets no Latin letter — as Noto Sans Thai sets none — is no first available font, but
  # its characters are still set in it, and raise the line as any face's do.
  it "raises a line to a split's member that sets no letters" do
    expect(heights('<div style="font-family: U"><span>ก ข ค</span></div>')).to eq([[24, 3, 17]])
  end

  it 'takes the line from the first available font alone under a line-height that is not normal' do
    got = heights(<<~HTML)
      <div style="line-height: 20px"><span>日本語</span></div>
      <div style="line-height: 8px"><span>日本</span></div>
      <div style="line-height: 1"><span>日本語</span></div>
      <div style="line-height: 20px"><span>abc😀</span></div>
      <div style="font-family: U; line-height: 20px"><span>ก ข ค</span></div>
      <div style="font-family: U; line-height: 8px"><span>ก ข ค</span></div>
    HTML
    expect(got).to eq([[20, 1, 17], [8, -5, 17], [16, -1, 17], [20, 1, 17], [20, 1, 17], [8, -5, 17]])
  end

  # A text node under a fixed `line-height` that joins a run with one under `normal` — 18px, Arial's own normal line — is
  # still laid out by its first available font alone: 日本 on an 18px line, 中文 on a 24px one (Chrome 42, Firefox 43).
  it "keeps a fixed line-height's text off the faces of the normal text it runs into" do
    expect(heights('<div style="width: 40px"><span style="line-height: 18px">日本</span> <span>中文</span></div>')).to eq([[42, 0, 17]])
  end

  # A keycap's enclosing mark after the character it encloses is drawn with it, and a variation selector draws nothing of
  # its own: neither raises the line (nor do the accents, which Arial sets); alone, the keycap mark is the colour emoji
  # face's (Chrome; Firefox the same in its 19px lines).
  it "sets a character drawn with the one before it in that one's face" do
    got = heights(<<~HTML)
      <div>1&#x20E3; x</div>
      <div>1&#xFE0F;&#x20E3; x</div>
      <div>#&#xFE0F;</div>
      <div>e&#x0301; a&#x0308;</div>
      <div>&#x20E3;</div>
      <div>&#x2764;&#xFE0F;</div>
      <div>&#x2764;&#xFE0E;</div>
    HTML
    expect(got).to eq([18, 18, 18, 18, 19, 19, 19])
  end

  # Only the line a fallback character lands on: a paragraph of Latin words with one CJK word, or one emoji, wrapped
  # over four lines and three (Chrome: 18 + 24 + 24 + 18, 日本 broken over the second line and the third, and 18 + 19 +
  # 18; Firefox the same in its 19px lines), and three lines of CJK of 24 each.
  it 'raises only the line the character lands on' do
    got = heights(<<~HTML)
      <div style="width: 100px">aaa bbb ccc ddd eee fff 日本 ggg hhh iii jjj</div>
      <div style="width: 100px">aaa bbb ccc ddd eee fff😀 ggg hhh iii jjj</div>
      <div style="width: 100px; font-family: U">aaa bbb ccc ก ddd eee fff ggg hhh iii jjj</div>
      <div style="width: 50px">日本語日本語日本語</div>
    HTML
    expect(got).to eq([84, 55, 60, 72])
  end

  # …its glyphs shifted with the box they are in, and set in the face at the box's own size.
  it "raises the line by a fallback face's glyphs where they are shifted or smaller" do
    got = heights(<<~HTML)
      <div>abc <span style="vertical-align: 5px">日本</span> def</div>
      <div>abc <span style="vertical-align: -5px">日本</span> def</div>
      <div>abc <sub>日本</sub> def</div>
      <div>a<span style="font-size: 8px">日本</span>b</div>
      <div><span>x<span style="line-height: 10px">日本</span></span></div>
    HTML
    expect(got.map {|h| h.is_a?(Array) ? h[0] : h }).to eq([28, 24, 22.2, 18, 18]) # Chrome 22.1875 for the `sub`
  end

  it 'raises the lines of a preformatted text, a flex item and a control' do
    got = heights(<<~HTML)
      <div style="white-space: pre">abc
      日本
      def</div>
      <div style="display: flex"><span>日本</span><span>abc</span></div>
      <div><button style="font: 16px Arial">日本</button></div>
    HTML
    expect(got).to eq([60, [24, 0, 24], 30])
  end
end
