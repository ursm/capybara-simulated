require 'capybara/simulated'
require_relative 'support/session_teardown'

# A character is as wide as the glyph that draws it: its face's own, or — where the face does not map it — that of the
# face fontconfig has for it. Every width is Chrome 159's under spec/fonts, and Firefox 162's to a tenth of a pixel where its
# fallback face is the same.
RSpec.describe 'glyph advances' do
  # The widths of `chars`, each in a box of its own, in `font`.
  def widths(font, chars, style: '')
    spans   = chars.map {|c| "<span>#{c}</span><br>" }.join
    html    = "<!doctype html><meta charset=utf-8><style>#{style} span { white-space: pre }</style><p style='font:#{font}'>#{spans}</p>"
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    chars.zip(session.evaluate_script('[...document.querySelectorAll("span")].map((e) => e.getBoundingClientRect().width)')).to_h
  end

  def be_as_wide_as(expected) = match(expected.transform_values { a_value_within(0.2).of(_1) })

  it "are the face's, through its character map" do
    expected = {
      'é' => 8.9, 'Ä' => 10.7, 'œ' => 15.1, 'ı' => 4.4, '€' => 8.9, '“' => 5.3, '…' => 16, '—' => 16, '•' => 5.6, '×' => 9.3, '™' => 16,
      '→' => 16, '↑' => 8, '½' => 13.3, 'Ω' => 12, 'ж' => 10.7, 'ב' => 9.6, 'ب' => 15.9, '١' => 9.2, " " => 16, " " => 3.2, " " => 4.4
    }
    expect(widths('16px Arial', expected.keys)).to be_as_wide_as(expected)
    expect(widths('16px monospace', %w[é … — α ☐])).to be_as_wide_as('é' => 9.6, '…' => 9.6, '—' => 9.6, 'α' => 9.6, '☐' => 9.6)
  end

  # (…a character no face has by the line's own face's `.notdef`; a NON-BREAKING HYPHEN by the HYPHEN)
  it "are a fallback face's, where the face has no glyph" do
    expected = {'ก' => 9.6, '漢' => 16, 'あ' => 16, '😀' => 20, '👍' => 20, '❤' => 20, '√' => 8.8, '𠮷' => 12, "‑" => 5.3}
    expect(widths('16px Arial', expected.keys)).to be_as_wide_as(expected)
  end

  it 'are one for what one glyph draws' do
    expected = {'🇯🇵' => 20, '🇯🇵🇯🇵' => 39.9, '👨‍👩‍👧' => 20, '❤️' => 20, 'é' => 8.9}
    expect(widths('16px Arial', expected.keys)).to be_as_wide_as(expected)
  end

  # (…an emoji sequence drawn in the colour emoji face even where the text's own face maps its first character, and the
  # canvas's text measured as the layout's is)
  it 'are the same for an emoji sequence in a canvas' do
    sequences = ['❤️', '❤︎', '👍🏽', '👩‍❤️‍👨', '👨‍👩‍👧', '1️⃣', '👍🏽a']
    session   = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><canvas id="canvas"></canvas>']] })
    session.visit '/'
    measured = session.evaluate_script(<<~JS, sequences)
      ((all) => { const x = canvas.getContext('2d'); x.font = '16px Arial'; return all.map((s) => x.measureText(s).width); })(arguments[0])
    JS
    expect(widths('16px Arial', sequences)).to be_as_wide_as(sequences.zip(measured).to_h)
  end

  # (…a synthesized capital at Chrome's 0.7 of the size, Firefox's 0.8; a fallback face is not adjusted)
  it "are scaled by the face's size-adjust and its synthesized capitals" do
    expect(widths('small-caps 16px Arial', %w[É é Ω])).to be_as_wide_as('É' => 10.7, 'é' => 7.3, 'Ω' => 12)
    style = '@font-face { font-family: adjusted; src: local("Liberation Sans"); size-adjust: 150% }'
    expect(widths('16px adjusted', %w[a é — 漢], style:)).to be_as_wide_as('a' => 13.4, 'é' => 13.4, '—' => 24, '漢' => 16)
  end
end
