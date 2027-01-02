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

  # (…Chrome, Firefox, 2027-01-02)
  it 'puts no style in a host of plain text as lines are joined there' do
    session.execute_script("e.contentEditable = 'plaintext-only';")
    expect(after_keys(session, '<p style="color:red">a[b</p><p style="color:blue">c]d</p>', 'x')).to eq('<p style="color:red">ax^d</p>')
    expect(after_keys(session, '<p>a</p><p style="color:red">[]d</p>', :backspace)).to eq('<p>a^d</p>')
  end

  # (…Chrome, Firefox, 2027-01-02, but for the word after the cell's, which Firefox goes to the end of)
  it "stops at a table cell's edges" do
    cells = ->(*texts) { "<table><tbody><tr>#{texts.map {|t| "<td>#{t}</td>" }.join}</tr></tbody></table>" }
    expect(after_keys(session, cells['x', '[]c'], :left, 'y')).to eq(cells['xy^', 'c'])
    expect(after_keys(session, cells['x[]', 'c'], :right, 'y')).to eq(cells['x', 'y^c'])
    expect(after_keys(session, cells['ab[] cd', 'ef gh'], %i[control right], 'y')).to eq(cells['ab cdy^', 'ef gh'])
    expect(after_keys(session, cells['x', '[]c'], :enter, :backspace)).to eq(cells['x', '^c'])
    expect(after_keys(session, cells['x', 'c[]'], %i[control backspace])).to eq(cells['x', '|<br>'])
  end

  # (…Chrome, 2027-01-02, where Firefox stays where it is)
  it 'goes over a non-editable cell or block with an arrow, to the line after it, and deletes nothing of a cell' do
    cells = ->(*texts) { "<table><tbody><tr>#{texts.map {|t| "<td>#{t}</td>" }.join}</tr></tbody></table>" }
    island = ->(text) { cells['a', 'n', 'c'].sub('<td>n', '<td contenteditable="false">n').sub(*text) }
    expect(after_keys(session, island[['>a<', '>a[]<']], :right, 'x')).to eq(island[['>c<', '>x^c<']])
    expect(after_keys(session, island[['>c<', '>[]c<']], :left, 'x')).to eq(island[['>a<', '>ax^<']])
    expect(after_keys(session, island[['>a<', '>a[b<']].sub('>c<', '>c]d<'), :backspace)).to eq(island[['>a<', '>a^<']].sub('>c<', '>d<'))
    expect(after_keys(session, '<p>a[]</p><div contenteditable="false">n</div><p>c</p>', :right, 'x')).to eq('<p>a</p><div contenteditable="false">n</div><p>x^c</p>')
  end

  # (…Chrome, 2027-01-02, where Firefox's arrow stays where it is; both by `Selection.modify`)
  it 'goes into an editing host in a non-editable block, past the text beside it, and out of it' do
    figure = ->(caption) { "<figure contenteditable=\"false\">n<figcaption contenteditable=\"true\">#{caption}</figcaption>m</figure>" }
    expect(after_keys(session, "<p>a[]</p>#{figure['b']}<p>c</p>", :right, 'x')).to eq("<p>a</p>#{figure['x^b']}<p>c</p>")
    expect(after_keys(session, "<p>a</p>#{figure['b']}<p>[]c</p>", :left, 'x')).to eq("<p>a</p>#{figure['bx^']}<p>c</p>")
    # (…and out of it again, but not as it extends a selection: Chrome, Firefox)
    expect(after_keys(session, "<p>a[]</p>#{figure['b']}<p>c</p>", :right, :right, :right, 'x')).to eq("<p>a</p>#{figure['b']}<p>x^c</p>")
    expect(after_keys(session, "<p>a</p>#{figure['[]b']}<p>c</p>", :left, 'x')).to eq("<p>ax^</p>#{figure['b']}<p>c</p>")
    expect(after_keys(session, "<p>a</p>#{figure['b[]']}<p>c</p>", %i[shift right], 'x')).to eq("<p>a</p>#{figure['bx^']}<p>c</p>")
    mention = ->(name) { "<span contenteditable=\"false\"><b contenteditable=\"true\">#{name}</b></span>" }
    expect(after_keys(session, "<p>a#{mention['b[]']}c</p>", :right, 'x')).to eq("<p>a#{mention['b']}x^c</p>")
  end

  # (…Chrome, Firefox, 2027-01-02, but for the arrow, by which Firefox goes past the space)
  it 'takes a space beside a box on the line that holds blocks for one that shows' do
    [
      '<span style="display:inline-block"><p>b</p></span>',
      '<table style="display:inline-table"><tbody><tr><td>b</td></tr></tbody></table>'
    ].each do |box|
      expect(after_keys(session, "<div>a[] #{box} c</div>", :delete)).to eq("<div>a^#{box} c</div>")
      expect(after_keys(session, "<div>a #{box} []c</div>", :backspace)).to eq("<div>a #{box}^c</div>")
      expect(after_keys(session, "<div>a[] #{box} c</div>", :right, 'x')).to eq("<div>a x^#{box} c</div>")
    end
    # (…and, out of the box, back past it: Chrome, where Firefox joins nothing)
    box = ->(text) { "<span style=\"display:inline-block\"><p>#{text}</p></span>" }
    expect(after_keys(session, "<div>a #{box['[]b']}</div>", :backspace)).to eq('<div>a^b</div>')
    gap = "\n  "
    expect(after_keys(session, "<div>#{box['a[]']}#{gap}#{box['b']}</div>", :delete)).to eq("<div>#{box['a^b']}</div>")
    expect(after_keys(session, "<div>#{box['a']}#{gap}#{box['[]b']}</div>", :backspace)).to eq("<div>#{box['a^b']}</div>")
    bare = '<span style="display:inline-block">a</span>'
    ['<button>a</button>', bare].each do |beside|
      expect(after_keys(session, "<div>#{beside} #{box['[]b']}</div>", :backspace).delete('^')).to eq("<div>#{beside}b</div>")
      expect(after_keys(session, "<div>#{box['b[]']} #{beside}</div>", :delete)).to eq("<div>#{box["b^ #{beside}"]}</div>")
    end
  end

  # (…Chrome, Firefox, 2027-01-02; that the block after the caret's goes to the new item, Firefox)
  it "goes on in a block of its own after an item's that ends in a link, and holds it open before another" do
    expect(after_keys(session, '<ul><li><p><a href="x">a[]</a></p></li></ul>', :enter, 'y')).to eq('<ul><li><p><a href="x">a</a></p></li><li><p>y^</p></li></ul>')
    expect(after_keys(session, '<ul><li><p>a[]</p><p>b</p></li></ul>', :enter)).to eq('<ul><li><p>a</p></li><li><p>|<br></p><p>b</p></li></ul>')
    expect(after_keys(session, '<ul><li><p>c</p><p>[]a</p></li></ul>', :enter)).to eq('<ul><li><p>c</p><p><br></p></li><li><p>^a</p></li></ul>')
    # (…nothing in a block that isn't the caret's: Chrome, Firefox)
    expect(after_keys(session, '<ul><li><div contenteditable="false"></div>[]a</li></ul>', :enter)).to eq('<ul><li><div contenteditable="false"></div><br></li><li>^a</li></ul>')
  end

  # (…Firefox and the draft, 2027-01-02, where Chrome removes the `<b>`, as both do in any other host)
  it 'leaves the style of a line it empties in a host of plain text, for what is typed there later' do
    session.execute_script("e.contentEditable = 'plaintext-only';")
    expect(after_keys(session, '<p><b>a[]</b></p><p>b</p>', :backspace, :down, :up, 'q')).to eq('<p><b>q^</b></p><p>b</p>')
    expect(after_keys(session, '<p>x<b>a[]</b></p>', :backspace)).to eq('<p>x^</p>')
    expect(after_keys(session, '<p>x<br><b>a[]</b></p>', :backspace)).to eq('<p>x<br>|<br></p>')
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
