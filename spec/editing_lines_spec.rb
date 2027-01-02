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

  # (…measured 2027-01-01)
  it 'hears no `input` of a key that deletes nothing, but of one over a selection' do
    session.execute_script("window.heard = []; ['beforeinput', 'input'].forEach((type) => e.addEventListener(type, () => heard.push(type)));")
    expected = {
      ['<p>[]abc</p>', :backspace]                                                  => %w[beforeinput],
      ['<p>abc[]</p>', :delete]                                                     => %w[beforeinput],
      ['<table><tbody><tr><td>a</td><td>[]b</td></tr></tbody></table>', :backspace] => %w[beforeinput],
      ['<ul><li contenteditable="false">b</li><li>[]a</li></ul>', :backspace]       => %w[beforeinput],
      ['<p>a[]bc</p>', :backspace]                                                  => %w[beforeinput input],
      ['<p>a[</p><p>]bc</p>', :backspace]                                           => %w[beforeinput input]
    }
    heard = expected.to_h {|(markup, key), _|
      session.execute_script('heard.length = 0;')
      after_keys(session, markup, key)
      [[markup, key], session.evaluate_script('heard')]
    }
    expect(heard).to eq(expected)
  end

  # (…Firefox and the draft, 2027-01-02, where Chrome removes the `<b>`, as both do in any other host)
  it 'leaves the style of a line it empties in a host of plain text, for what is typed there later' do
    session.execute_script("e.contentEditable = 'plaintext-only';")
    expect(after_keys(session, '<p><b>a[]</b></p><p>b</p>', :backspace, :down, :up, 'q')).to eq('<p><b>q^</b></p><p>b</p>')
    expect(after_keys(session, '<p>x<b>a[]</b></p>', :backspace)).to eq('<p>x^</p>')
    session.execute_script("e.contentEditable = 'true';")
    expect(after_keys(session, '<p><b>a[]</b></p><p>b</p>', :backspace, :down, :up, 'q')).to eq('<p>q^</p><p>b</p>')
  end

  # (…Firefox and the draft, 2027-01-01, where Chrome breaks the line beside the link)
  it 'breaks a line in the link it is at the end of, and types after it out of it' do
    expect(after_keys(session, '<p><a href="x">foo[]</a>bar</p>', %i[shift enter], 'q')).to eq('<p><a href="x">foo<br></a>q^bar</p>')
  end

  # (…the draft, 2027-01-01, where Chrome breaks the quotation in two and Firefox puts a `<br>` in it)
  it 'keeps the lines of a quotation in it, each in a block' do
    expect(after_keys(session, '<blockquote>ab[]</blockquote><ul><li>x</li></ul>', :enter, 'q', :enter, :enter, 'r')).to eq(
      '<blockquote><div>ab</div><div>q</div><div><br></div><div>r^</div></blockquote><ul><li>x</li></ul>'
    )
  end

  # (…Firefox and the draft, 2027-01-01, where Chrome joins the two lines)
  it 'takes a line out of its quotation, then joins it, as Backspace is pressed at its start' do
    expect(after_keys(session, 'foo<blockquote><p>[]bar</p></blockquote>', :backspace)).to eq('foo<p>^bar</p>')
    expect(after_keys(session, 'foo<blockquote><p>[]bar</p></blockquote>', :backspace, :backspace)).to eq('foo^bar')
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
