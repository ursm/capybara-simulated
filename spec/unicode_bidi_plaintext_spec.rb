# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# `unicode-bidi: plaintext` on a block (CSS Writing Modes 3 §2.4.2): each bidi paragraph of its lines — up to a forced
# break — takes the direction of its first strong character (UAX #9 P2–P3), an isolate's skipped, left-to-right where
# it has none, whatever the block's `direction`; and its lines start, align and indent from that side. The figures are
# Firefox's, whose 16px monospace sets Hebrew at the Latin advance this one does (Chrome sets it in a narrower fallback
# face, every line but `match-parent`'s on the same side).
RSpec.describe 'unicode-bidi: plaintext' do
  PLAINTEXT_HEBREW = 'אבג'

  PLAINTEXT_CASES = {
    'rtl'     => ["<span>#{PLAINTEXT_HEBREW}</span>", nil],
    'ltr'     => ["<span>abc #{PLAINTEXT_HEBREW}</span>", nil],
    'neutral' => ['<span>123 ...</span>', 'direction: rtl'],
    'block'   => ['<span>abc</span>', 'direction: rtl'],
    'rlm'     => ["<span>\u200Fabc</span>", nil],
    'isolate' => ["<bdi>abc</bdi> #{PLAINTEXT_HEBREW}", nil],
    'left'    => ["<span>#{PLAINTEXT_HEBREW}</span>", 'text-align: left'],
    'end'     => ["<span>#{PLAINTEXT_HEBREW}</span>", 'text-align: end'],
    'justify' => ["<span>#{PLAINTEXT_HEBREW}</span>", 'text-align: justify'],
    'center'  => ["<span>#{PLAINTEXT_HEBREW * 11}</span>", 'text-align: center'],
    'indent'  => ["<span>#{PLAINTEXT_HEBREW}</span>", 'text-indent: 20px'],
    'br'      => ["<span>abc</span><br><span>#{PLAINTEXT_HEBREW}</span>", nil],
    'pre'     => ["<span>abc</span>\n<span>#{PLAINTEXT_HEBREW}</span>", %(white-space: pre)],
    'anon'    => [%(<span>#{PLAINTEXT_HEBREW}</span><div style="height: 1px"></div><span>abc</span>), nil],
    'parent'  => ["<span>#{PLAINTEXT_HEBREW}</span>", 'text-align: match-parent']
  }.freeze

  # Each case's spans — or, where it has none, its whole content — as their left and right edges.
  def lines
    html = PLAINTEXT_CASES.map {|id, (content, css)| %(<div id="#{id}" style="#{css}">#{content}</div>) }.join
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><style>body { margin: 0; font: 16px monospace } div { width: 200px; unicode-bidi: plaintext }</style>#{html}"]]
    })
    session.visit '/'
    session.evaluate_script(<<~JS)
      Object.fromEntries(#{PLAINTEXT_CASES.keys.to_json}.map((id) => {
        const div = document.getElementById(id);
        const range = document.createRange();
        range.selectNodeContents(div);
        const boxes = div.querySelector('span') ? [...div.querySelectorAll('span')].map((s) => s.getBoundingClientRect()) : [range.getBoundingClientRect()];
        return [id, boxes.map((r) => [+r.left.toFixed(1), +r.right.toFixed(1)])];
      }))
    JS
  end

  it "starts, aligns and indents each paragraph's lines from its own direction's side", :aggregate_failures do
    got = lines
    expect(got['rtl']).to eq([[171.2, 200]])
    expect(got['ltr']).to eq([[0, 67.2]])
    # (…a paragraph of no strong character is left-to-right in an rtl block, and one whose first is an RLM right-to-left)
    expect(got['neutral']).to eq([[0, 67.2]])
    expect(got['block']).to eq([[0, 28.8]])
    expect(got['rlm']).to eq([[171.2, 200]])
    # (…an isolate's characters are none of the paragraph's: `<bdi>abc</bdi> אבג` is right-to-left, its line flush right)
    expect(got['isolate']).to eq([[132.8, 200]])
    # (…`left` is physical, `end` the paragraph's left, an unjustified line goes to its start, and an overflowing
    # centred one hangs off the left)
    expect(got['left']).to eq([[0, 28.8]])
    expect(got['end']).to eq([[0, 28.8]])
    expect(got['justify']).to eq([[171.2, 200]])
    expect(got['center']).to match([[a_value_within(0.11).of(-116.8), 200]])
    expect(got['indent']).to eq([[151.2, 180]])
    # (…a `<br>`, a preserved newline and a block child each end a paragraph, the next taking its own direction)
    expect(got['br']).to eq([[0, 28.8], [171.2, 200]])
    expect(got['pre']).to eq([[0, 28.8], [171.2, 200]])
    expect(got['anon']).to eq([[171.2, 200], [0, 28.8]])
    # (…and `match-parent` is the parent's direction's, computed physical: left — Chrome resolves it against the
    # paragraph's, and puts it right)
    expect(got['parent']).to eq([[0, 28.8]])
  end

  # (Firefox's figures again: an rtl block's absolutely positioned box is laid out right-to-left from the pen, so it
  # ENDS where an ltr paragraph's text begins or ends — Chrome starts it there, at 0 and 28.81)
  it "places an out-of-flow box's static position on its paragraph's side" do
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset=utf-8>
        <style>body { margin: 0; font: 16px monospace } div { width: 200px; unicode-bidi: plaintext; direction: rtl; position: relative } span { position: absolute }</style>
        <div><span id="a">X</span>abc</div>
        <div>abc<span id="b">X</span></div>
        <div>abc<br><span id="c">X</span>#{PLAINTEXT_HEBREW}</div>
        <div>#{PLAINTEXT_HEBREW}<br><span id="d">X</span>abc</div>
      HTML
    })
    session.visit '/'
    got = session.evaluate_script(%(Object.fromEntries(['a', 'b', 'c', 'd'].map((id) => [id, +document.getElementById(id).getBoundingClientRect().left.toFixed(1)]))))
    expect(got).to eq('a' => -9.6, 'b' => 19.2, 'c' => 190.4, 'd' => -9.6)
  end
end
