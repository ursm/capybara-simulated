# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# What Delete joins and Enter splits where a line is no plain paragraph's: past non-editable blocks, in a flex item, after a
# line feed the text keeps. Every expectation is Chrome 159's and Firefox 162's, 2026-12-25, but where it says.
RSpec.describe 'the lines Delete and Enter work on' do
  include EditingNotation

  TABLE_ISLAND  = '<table contenteditable="false"><tbody><tr><td>t</td></tr></tbody></table>'
  BLOCK_ISLAND  = '<div contenteditable="false">d</div>'
  INLINE_ISLAND = '<span contenteditable="false">i</span>'

  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [EditingNotation.page]] }).tap {|s| s.visit '/' }
  }

  # (…Firefox; Chrome selects the table)
  it 'joins no line of inline islands alone past a non-editable table' do
    islands = "#{TABLE_ISLAND}#{BLOCK_ISLAND}<p>#{INLINE_ISLAND}</p>"
    expect(after_keys(session, "<p>a[]</p>#{islands}", :delete)).to eq("<p>a^</p>#{islands}")
  end

  # (…over the execCommand draft, whose `forwardDelete` joins the next line in it)
  it 'removes an empty flex item or float, with what holds it alone, and goes on to the next line' do
    empty = '<span>{}<br></span>'
    expect(after_keys(session, "<div style=\"display:flex\">#{empty}</div><div>abc</div>", :delete)).to eq('<div>^abc</div>')
    expect(after_keys(session, "<div style=\"display:flex\">#{empty}</div><ul><li>abc</li></ul>", :delete)).to eq('<ul><li>^abc</li></ul>')
    expect(after_keys(session, '<div><span style="float:left">{}<br></span></div><div>abc</div>', :delete)).to eq('<div>^abc</div>')
  end

  # (…over the draft, which leaves the first part ending in the line feed, one line shorter than it was)
  it 'holds the line after a kept line feed open with a `<br>` as Enter splits there' do
    pre = 'style="white-space:pre-wrap"'
    expect(after_keys(session, "<p #{pre}>\n[]<br></p>", :enter)).to eq("<p #{pre}>\n<br></p><p #{pre}>|<br></p>")
    expect(after_keys(session, "<ul><li #{pre}>foo\n[]<br></li></ul>", :enter)).to eq("<ul><li #{pre}>foo\n<br></li><li #{pre}>|<br></li></ul>")
  end

  it 'takes the last character shown from after a block that ends in white space' do
    [
      '<p>ab </p>{}',
      "<p>ab\n</p>\n{}",
      '<p>ab<b> </b></p>{}'
    ].each do |markup|
      expect(after_keys(session, markup, :backspace)).to start_with('<p>a^</p>'), markup
    end
    # (…Chrome: Firefox takes the `a`, and leaves the island)
    expect(after_keys(session, "<p>a#{INLINE_ISLAND} </p>{}", :backspace)).to eq('<p>a^</p>')
  end

  # Input Events' target range of a deletion: the end of a selection between nodes is in the text before it, not in one after it.
  it 'tells a deletion the end of a selection in no text after it' do
    session.execute_script(<<~JS)
      window.ranges = [];
      e.addEventListener('beforeinput', (event) => ranges.push(...event.getTargetRanges().map((r) => [r.startContainer.nodeName, r.startOffset, r.endContainer.nodeName, r.endOffset])));
    JS
    after_keys(session, '<ul><li>ab[</li></ul><dl><dd>}cd</dd></dl>', :backspace)
    after_keys(session, '<ul><li>ab[</li><li>}cd</li></ul>', :delete)
    after_keys(session, '<p>{abc}</p>', :backspace)
    expect(session.evaluate_script('ranges')).to eq([['#text', 2, 'DD', 0], ['#text', 2, 'LI', 0], ['#text', 0, '#text', 3]])
  end
end
