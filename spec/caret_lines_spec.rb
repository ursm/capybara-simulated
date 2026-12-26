# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# Where a click and a key put the caret of an editing host on the lines the laid-out text has (text_geometry.rs `Lines`): an
# empty line of a column beside another's text, one in a taller line-height, a line of images alone. Every expectation is
# Chrome 159's and Firefox 162's, 2026-12-25, but where it says.
RSpec.describe "a caret on the lines of an editing host" do
  include EditingNotation

  def session_for(style)
    page = EditingNotation.page(style: "*{margin:0}#e{width:300px;#{style}}img{width:40px;height:40px}")
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  def clicked(session, markup, x, y)
    session.execute_script("setHost(#{"#{markup}[]".to_json})")
    session.find('#e').click(x: x, y: y, offset: :top_left)
    session.evaluate_script('readHost()')
  end

  it "is put on a column's empty line, with another column's text beside it" do
    s = session_for('columns:2;column-gap:20px;width:420px;height:80px;column-fill:auto')
    text = 'aaa<br><br>bbb<br>ccc<br>ddd<br>eee<br><br>fff'
    expect([[100, 28], [100, 48], [300, 28], [300, 48]].map {|x, y| clicked(s, text, x, y) }).to eq([
      'aaa<br>|<br>bbb<br>ccc<br>ddd<br>eee<br><br>fff',
      'aaa<br><br>bbb^<br>ccc<br>ddd<br>eee<br><br>fff',
      'aaa<br><br>bbb<br>ccc<br>ddd<br>eee^<br><br>fff',
      'aaa<br><br>bbb<br>ccc<br>ddd<br>eee<br>|<br>fff'
    ])
  end

  it 'is put on the empty line a taller line-height makes' do
    s = session_for('')
    text = 'aaa<br><span style="line-height:60px">bbb<br><br></span>'
    expect([[100, 52], [100, 84]].map {|x, y| clicked(s, text, x, y) }).to eq([
      'aaa<br><span style="line-height:60px">bbb^<br><br></span>',
      'aaa<br><span style="line-height:60px">bbb<br>|<br></span>'
    ])
  end

  it 'stops on a line of images alone as Up, Down, Home and End move it' do
    s = session_for('')
    paragraphs = '<p>a[]abbccdd</p><p><img></p><p>eeffgghh</p>'
    expect(after_keys(s, paragraphs, :down)).to eq('<p>aabbccdd</p><p>|<img></p><p>eeffgghh</p>')
    expect(after_keys(s, paragraphs, :down, :down)).to eq('<p>aabbccdd</p><p><img></p><p>e^effgghh</p>')
    expect(after_keys(s, paragraphs, :down, :down, :up, :up)).to eq('<p>a^abbccdd</p><p><img></p><p>eeffgghh</p>')
    expect(after_keys(s, '<p>{}<img></p>', :end, 'x')).to eq('<p><img>x^</p>')
    expect(after_keys(s, '<p><img>{}</p>', :home, 'x')).to eq('<p>x^<img></p>')
    expect(after_keys(s, 'aabbcc[]dd<br><img><img>', :down)).to eq('aabbccdd<br><img>|<img>')
  end

  it 'goes through the lines images wrap onto, and a line of images of uneven heights, one at a time' do
    s = session_for('')
    images = ->(before, after) { "<p>ab</p><p>#{'<img>' * before}|#{'<img>' * after}</p><p>cd</p>" }
    down, up = "<p>[]ab</p><p>#{'<img>' * 10}</p><p>cd</p>", "<p>ab</p><p>#{'<img>' * 10}</p><p>[]cd</p>"
    expect((1..3).map {|n| after_keys(s, down, *[:down] * n) }).to eq([images.(0, 10), images.(7, 3), "<p>ab</p><p>#{'<img>' * 10}</p><p>^cd</p>"])
    expect((1..3).map {|n| after_keys(s, up, *[:up] * n) }).to eq([images.(7, 3), images.(0, 10), "<p>^ab</p><p>#{'<img>' * 10}</p><p>cd</p>"])
    uneven = '<img><img style="vertical-align:top;height:16px"><img style="height:16px">'
    expect(after_keys(s, "<p>[]ab</p><p>#{uneven}</p><p>cd</p>", :down, :down)).to eq("<p>ab</p><p>#{uneven}</p><p>^cd</p>")
  end

  it 'stops before an image laid out as a block as it moves down and past it as it moves up, and is on the side of it a click is' do
    s = session_for('')
    image = '<img style="display:block">'
    expect(after_keys(s, "<p>ab[]</p>#{image}<p>cd</p>", :down)).to eq("<p>ab</p>|#{image}<p>cd</p>")
    expect(after_keys(s, "<p>[]ab</p>#{image}<p>cd</p>", :down, :down)).to eq("<p>ab</p>#{image}<p>^cd</p>")
    expect(after_keys(s, "<p>ab</p>#{image}<p>[]cd</p>", :up)).to eq("<p>ab</p>#{image}|<p>cd</p>")
    expect(clicked(s, "<p>ab</p>#{image}<p>cd</p>", 100, 40)).to eq("<p>ab</p>#{image}|<p>cd</p>")
    # (…each of two: Firefox, where Chrome passes both)
    expect(after_keys(s, "<p>ab</p>#{image}#{image}<p>[]cd</p>", :up, :up)).to eq("<p>ab</p>#{image}|#{image}<p>cd</p>")
    expect(after_keys(s, "<p>ab</p>#{image}#{image}<p>[]cd</p>", :up, :up, :up)).to eq("<p>^ab</p>#{image}#{image}<p>cd</p>")
  end

  it 'goes to the ends of its line past images and text by Home and End' do
    s = session_for('')
    expect(after_keys(s, '<p>x<img>{}</p>', :home)).to eq('<p>^x<img></p>')
    expect(after_keys(s, '<p><b>x</b><img>{}<img></p>', :home)).to eq('<p><b>^x</b><img><img></p>')
    expect(after_keys(s, '<p>x<br>a<img>b<img>{}</p>', :home)).to eq('<p>x<br>^a<img>b<img></p>')
    expect(after_keys(s, '<p>{}<img>ab<br>c</p>', :end)).to eq('<p><img>ab^<br>c</p>')
  end

  it 'is on the later line where a line of images wraps, for Home and End' do
    s = session_for('width:100px')
    expect(after_keys(s, '<p><img><img>{}abc</p>', :home)).to match(/\A<p><img><img>[|^]abc/)
    expect(after_keys(s, '<p><img><img>{}abc</p>', :end)).to eq('<p><img><img>abc^</p>')
    s = session_for('width:75px')
    expect(after_keys(s, '<p>ab<img>{}<img>cd ef</p>', :home)).to eq('<p>ab<img>|<img>cd ef</p>')
  end

  it 'is on the line of the image before it, where that ends the line' do
    s = session_for('')
    text = "<p style=\"white-space:pre\"><canvas width=\"20\" height=\"10\"></canvas>{}\nab cd</p>"
    [[:home, "|<canvas width=\"20\" height=\"10\"></canvas>\nab cd</p>"], [:end, "</canvas>|\nab cd</p>"], [:down, "</canvas>\nab| cd</p>"]].each do |key, line|
      expect(after_keys(s, text, key).tr('^', '|')).to end_with(line), key.to_s
    end
    expect(after_keys(s, '<p style="width:60px"><img>{} ab cd ef</p>', :home)).to end_with('>|<img> ab cd ef</p>')
    expect(after_keys(s, "<p style=\"white-space:pre\"><img>{}\n<b>cd</b></p>", :end).tr('^', '|')).to end_with("<img>|\n<b>cd</b></p>")
  end

  # (…Chrome and Firefox in a flex container; in a grid Chrome alone, Firefox going item by item)
  it 'goes out of a flex container that wraps by the second Up or Down' do
    s = session_for('')
    row = "<div style=\"display:flex;flex-wrap:wrap\">#{'<img>' * 15}</div>"
    expect(after_keys(s, "<p>ab</p>#{row}<p>[]c</p>", :up, :up)).to eq("<p>^ab</p>#{row}<p>c</p>")
    expect(after_keys(s, "<p>[]c</p>#{row}<p>ab</p>", :down, :down)).to eq("<p>c</p>#{row}<p>^ab</p>")
  end

  it 'goes to the end of a selection an arrow points at, by the direction at both' do
    s = session_for('')
    expect(after_keys(s, '<p>אב[ג cd]e</p>', :left)).to eq('<p>אב^ג cde</p>')
    expect(after_keys(s, '<p>אב[ג cd]e</p>', :right)).to eq('<p>אבג cd^e</p>')
    expect(after_keys(s, '<p>אב[ג</p><p>ab]c</p>', :left)).to eq('<p>אב^ג</p><p>abc</p>')
    expect(after_keys(s, '<p dir="rtl">ab[c אב]ג</p>', :left)).to eq('<p dir="rtl">abc אב^ג</p>')
    expect(after_keys(s, '<p>אב[ג</p><p>אב]ג</p>', :left)).to eq('<p>אבג</p><p>אב^ג</p>')
    expect(after_keys(s, '<p>}<br>אב[ג</p>', :left)).to eq('<p>|<br>אבג</p>')
    expect(after_keys(s, '<p>1]2 ג[ד</p>', :left)).to eq('<p>1^2 גד</p>')
    expect(after_keys(s, '<p dir="rtl">א]ב</p><p dir="ltr">c[d</p>', :left)).to eq('<p dir="rtl">אב</p><p dir="ltr">c^d</p>')
  end

  # (…by the levels the text has: brackets as what is in and round them, white space that collapses away or that a wrap
  # leaves hanging as the text before it, a button as one character)
  it 'goes to the end of a selection an arrow points at past brackets, spaces and a wrap' do
    s = session_for('')
    narrow = 'style="width:44px;font-family:Liberation Mono"'
    {
      '<p dir="rtl">ab]c de[ (אב)</p>'                 => '<p dir="rtl">ab^c de (אב)</p>',
      '<p>(אב)]   [גד</p>'                             => '<p>(אב)^   גד</p>',
      '<p dir="rtl">d]e [ cd אב</p>'                   => '<p dir="rtl">d^e  cd אב</p>',
      "<p dir=\"rtl\" #{narrow}>d]e [ !?  גד</p>"      => "<p dir=\"rtl\" #{narrow}>d^e  !?  גד</p>",
      '<p dir="rtl">a]b אב [12 cd</p>'                 => '<p dir="rtl">a^b אב 12 cd</p>',
      '<p dir="rtl">a]b  [<br>y</p>'                   => '<p dir="rtl">a^b  <br>y</p>',
      '{<p dir="rtl">אב גד] cd</p>'                    => '<p dir="rtl">אב גד^ cd</p>',
      '<p>א[ב <button>b</button> ]גד</p>'              => '<p>אב <button>b</button> ^גד</p>',
      '<p dir="rtl">a]b [c</p>'                        => '<p dir="rtl">a^b c</p>'
    }.each {|markup, left| expect(after_keys(s, markup, :left)).to eq(left), markup }
  end

  it 'collapses a selection with an end in the middle of a surrogate pair' do
    s        = session_for('')
    collapse = ->(markup, from, to, key) {
      s.execute_script('setHost(arguments[0])', markup)
      s.execute_script("const text = document.querySelector('#e p').firstChild; getSelection().setBaseAndExtent(text, arguments[0], text, arguments[1])", from, to)
      s.driver.send_keys(key)
      s.evaluate_script('[getSelection().anchorOffset, getSelection().focusOffset]')
    }
    expect(collapse.('<p dir="rtl">😀abc</p>[]', 1, 3, :right)).to eq([3, 3])
    expect(collapse.('<p>א😀</p>[]', 0, 2, :left)).to eq([0, 0])
  end

  # (…the text of the line all past the middle of the image is no next line)
  it 'stays on the last line, after an image taller than its text, for Down' do
    s = session_for('width:200px;font:16px/20px "Liberation Sans"')
    image = '<img style="width:90px;height:30px">'
    expect(after_keys(s, "<textarea></textarea>ab#{image}{}", :down)).to eq("<textarea></textarea>ab#{image}|")
    expect(after_keys(s, "<textarea></textarea>[]ab#{image}", :down, :down)).to eq("<textarea></textarea>ab#{image}|")
  end

  it "goes up from the end of a word's second line to the end of its first" do
    s = session_for('width:5.5ch;overflow-wrap:break-word;font:16px/20px monospace')
    expect(after_keys(s, 'line1line2[]', :up)).to eq('line1^line2')
    expect(after_keys(s, 'line0line1line2[]', :up, :up)).to eq('line0^line1line2')
  end

  it 'is on the line of the text after an image laid out as a block, right past that, for Home and End' do
    s = session_for('')
    image = '<img style="display:block">'
    expect(after_keys(s, "<p>x#{image}{}ab</p>", :home)).to eq("<p>x#{image}^ab</p>")
    expect(after_keys(s, "<p>#{image}{}<b>ab</b></p>", :home)).to eq("<p>#{image}<b>^ab</b></p>")
    expect(after_keys(s, "<p>x#{image}{}ab</p>", :end)).to eq("<p>x#{image}ab^</p>")
    expect(after_keys(s, '<p>x<img><img>{}ab</p>', :home)).to eq('<p>^x<img><img>ab</p>')
  end

  it 'takes a row of images that are flex items for one line' do
    s = session_for('')
    row = ->(images) { "<div style=\"display:flex\">#{images}</div>" }
    uneven = row.('<img><img style="height:10px">')
    expect(after_keys(s, "<p>[]ab</p>#{row.('<img><img><img>')}<p>cd</p>", :down)).to eq("<p>ab</p>#{row.('|<img><img><img>')}<p>cd</p>")
    expect(after_keys(s, "<p>ab</p>#{uneven}<p>[]cd</p>", :up, :up)).to eq("<p>^ab</p>#{uneven}<p>cd</p>")
  end

  it "goes to the focus of a selection where a word's step has none to go to" do
    s = session_for('')
    expect(after_keys(s, '<p>a [b c]</p>', [:control, :right])).to eq('<p>a b c^</p>')
    expect(after_keys(s, "<p dir=\"rtl\">[\u05d0\u05d1]</p>", [:control, :left])).to eq("<p dir=\"rtl\">\u05d0\u05d1^</p>")
  end

  # (…in a paragraph of either direction, its own whatever the text's: Chrome. Firefox goes by the text's)
  it 'goes on by Left and back by Right in a right-to-left paragraph' do
    s = session_for('')
    expect(after_keys(s, "<p dir=\"rtl\">\u05d0\u05d1[]\u05d2</p>", :left)).to eq("<p dir=\"rtl\">\u05d0\u05d1\u05d2^</p>")
    expect(after_keys(s, "<p dir=\"rtl\">\u05d0\u05d1[]\u05d2</p>", :right)).to eq("<p dir=\"rtl\">\u05d0^\u05d1\u05d2</p>")
    expect(after_keys(s, "<p dir=\"rtl\">\u05d0[\u05d1\u05d2]\u05d3</p>", :left)).to eq("<p dir=\"rtl\">\u05d0\u05d1\u05d2^\u05d3</p>")
    expect(after_keys(s, '<p dir="rtl">ab[]c</p>', :left)).to eq('<p dir="rtl">abc^</p>')
  end
  # (…where nothing is drawn at the caret's place — off any line, in white space a line leaves out — the line and the x of
  # the place it is drawn at)
  it 'moves from where it is drawn' do
    s     = session_for('font:16px/20px "Liberation Sans"')
    chip  = '<span contenteditable="false">I</span>'
    block = '<img style="display:block">'
    flex  = '<div style="display:flex"><textarea></textarea><img style="display:block;height:10px"></div>'
    {
      ['<p>abcdefgh[]</p><p dir="rtl"><b>אב</b> </p>', :down] => '<p>abcdefgh</p><p dir="rtl"><b>אב^</b> </p>',
      ['<p>abcdefgh[]</p><p style="white-space:pre-wrap;direction:rtl">אב גד </p>', :down] =>
        '<p>abcdefgh</p><p style="white-space:pre-wrap;direction:rtl">אב גד ^</p>',
      ['<p>ab[]cd</p><p style="white-space:pre">ab </p>', :down] => '<p>abcd</p><p style="white-space:pre">ab^ </p>',
      ["<p>ab</p><p><b>#{block}</b>{}</p>", :down]               => "<p>ab</p><p><b>#{block}|</b></p>",
      ['<p>ab</p>{}<p>cd</p><p>ef</p>', :down]                   => '<p>ab</p><p>cd</p><p>^ef</p>',
      ["<p>ab{}#{chip}</p><p>cdefgh</p>", :down]                 => "<p>ab#{chip}</p><p>cd^efgh</p>",
      ["{}#{flex}", :up]                                         => flex.sub('<textarea>', '|<textarea>'),
      ['<p>ab<br>cd</p>{}', :up]                                 => '<p>ab^<br>cd</p>',
      ["<p>ab</p><p>cd#{chip}{}</p>", :up]                       => "<p>ab^</p><p>cd#{chip}</p>",
      ['<p>ab</p>{}', :home]                                     => '<p>^ab</p>',
      ['<p>ab  []</p>', :home]                                   => '<p>^ab  </p>',
      ["<p>x#{block}{}<img><img></p>", :home]                    => "<p>x#{block}|<img><img></p>",
      ['{}<p>ab</p><p>cd</p>', :end]                             => '<p>ab^</p><p>cd</p>',
      ['<ul>{}<li>ab</li><li>cd</li></ul>', :end]                => '<ul><li>ab^</li><li>cd</li></ul>',
      ['<p>ab<img> {}</p>', :end]                                => '<p>ab<img>| </p>',
      ["<p>#{chip}<i>{}</i></p>", :end]                          => "<p>#{chip}<i>|</i></p>"
    }.each {|(markup, key), moved| expect(after_keys(s, markup, key)).to eq(moved), "#{markup} #{key}" }
  end

  # (…from the start of the line after it, or the end of the last)
  it 'goes a character or a word on from between blocks, as from where it is drawn' do
    s = session_for('')
    {
      ['<p>ab</p>{}<p>xy</p>', :right]                 => '<p>ab</p><p>x^y</p>',
      ['<p>ab</p>{}<p>xy</p>', :left]                  => '<p>ab^</p><p>xy</p>',
      ['<p>ab</p>{}', :left]                           => '<p>a^b</p>',
      ['<ul>{}<li>xy</li></ul>', :right]               => '<ul><li>x^y</li></ul>',
      ['<p>ab</p>{}<p>xy z</p>', [:control, :right]]   => '<p>ab</p><p>xy^ z</p>',
      ['<div style="float:left">xy</div>{}', :left]    => '<div style="float:left">x^y</div>',
      ['<hr>{}<p>ab</p>', :home]                       => '<hr><p>^ab</p>',
      ['<img style="display:block">{}<p>ab</p>', :end] => '<img style="display:block"><p>ab^</p>'
    }.each {|(markup, key), moved| expect(after_keys(s, markup, key)).to eq(moved), "#{markup} #{key}" }
  end

  # (…up into a flex container's of images and fields: Chrome. Firefox stops before the last)
  it 'comes into a row of flex or grid items by its first going down, and by its last going up' do
    s = session_for('')
    {
      ['grid', '<canvas></canvas><img>', :up]                                        => '<canvas></canvas><img>|',
      ['grid', '<canvas></canvas><button>b</button>', :up]                           => '<canvas></canvas><button>^b</button>',
      ['grid;grid-template-columns:1fr 1fr', '<input><canvas></canvas>', :down]      => '|<input><canvas></canvas>',
      ['grid;grid-template-columns:60px 60px 60px', '<b>x</b><img><b>z</b>', :down]  => '<b>^x</b><img><b>z</b>',
      ['grid;grid-template-columns:60px 60px 60px', '<b>x</b><b>y</b><b>z</b>', :up] => '<b>x</b><b>y</b><b>^z</b>',
      ['grid;grid-template-columns:auto auto', '<img><img>', :down]                  => '|<img><img>',
      ['flex', '<img><img>', :up]                                                    => '<img><img>|',
      ['flex', '<input><img>', :up]                                                  => '<input><img>|'
    }.each do |(display, items, key), moved|
      row    = ->(items) { "<div style=\"display:#{display}\">#{items}</div>" }
      markup = key == :up ? "<p>ab</p>#{row.(items)}<p>[]cd</p>" : "<p>[]ab</p>#{row.(items)}<p>cd</p>"
      expect(after_keys(s, markup, key)).to eq("<p>ab</p>#{row.(moved)}<p>cd</p>"), "#{display} #{items}"
    end
  end

  it 'takes a text area for an image, and the white space kept beside images for theirs' do
    s = session_for('')
    expect(after_keys(s, '<p>[]ab</p><p><textarea></textarea></p><p>cd</p>', :down)).to eq('<p>ab</p><p>|<textarea></textarea></p><p>cd</p>')
    kept = ->(inner) { "<p style=\"white-space:pre-wrap\">#{inner}</p>" }
    expect(after_keys(s, kept.('<img>  []'), :home)).to eq(kept.('|<img>  '))
    expect(after_keys(s, kept.('abcdefghijk[]<br><img>  '), :down)).to eq(kept.('abcdefghijk<br><img>  ^'))
  end

  it 'stays for a page key where it is at the edge of the text already' do
    s = session_for('')
    expect(after_keys(s, '<p>ab</p><p><b>cd []</b></p>', :page_down)).to eq('<p>ab</p><p><b>cd ^</b></p>')
    expect(after_keys(s, '{}<p></p>', :page_up)).to eq('|<p></p>')
    expect(after_keys(s, '<ul><li>a</li><li> {}</li></ul>', :page_down)).to eq('<ul><li>a</li><li> |</li></ul>')
    expect(after_keys(s, '<p>ab  []cd</p>', :page_up)).to eq('<p>^ab  cd</p>')
  end

  it 'returns to the flex or grid item it left, up or down' do
    expect_edits(session_for(''), [
      ['<p>efgh</p><div style="display:flex"><div>ab</div><div>c[]d</div></div>', :up, :down, '<p>efgh</p><div style="display:flex"><div>ab</div><div>c^d</div></div>'],
      ['<p>efgh</p><div style="display:grid;grid-template-columns:1fr 1fr"><div>ab</div><div>c[]d</div></div>', :up, :down, '<p>efgh</p><div style="display:grid;grid-template-columns:1fr 1fr"><div>ab</div><div>c^d</div></div>'],
      ['<p>efgh</p><div style="display:grid;grid-template-columns:1fr 1fr"><div>ab</div><div>c[]d</div></div>', :up, :up, '<p>efgh^</p><div style="display:grid;grid-template-columns:1fr 1fr"><div>ab</div><div>cd</div></div>']
    ])
  end

  it 'passes over a flex item that is a canvas, a video or an SVG image going up' do
    expect_edits(session_for(''), [
      ['<div style="display:flex"><input><canvas></canvas></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><input>x^<canvas></canvas></div><p>a</p>'],
      ['<div style="display:flex"><div>ab</div><canvas></canvas></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><div>ax^b</div><canvas></canvas></div><p>a</p>'],
      ['<div style="display:flex"><input><video controls></video></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><input>x^<video controls=""></video></div><p>a</p>'],
      ['<div style="display:flex"><div>ab</div><video controls></video></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><div>ax^b</div><video controls=""></video></div><p>a</p>'],
      ['<div style="display:flex"><input><audio controls></audio></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><input>x^<audio controls=""></audio></div><p>a</p>'],
      ['<div style="display:flex"><div>ab</div><audio controls></audio></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><div>ax^b</div><audio controls=""></audio></div><p>a</p>'],
      ['<div style="display:flex"><input><svg width=30 height=20></svg></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><input>x^<svg width="30" height="20"></svg></div><p>a</p>'],
      ['<div style="display:flex"><div>ab</div><svg width=30 height=20></svg></div><p>a[]</p>', :up, 'x', '<div style="display:flex"><div>ax^b</div><svg width="30" height="20"></svg></div><p>a</p>']
    ])
  end

  it 'goes before the image a line starts with, wherever across the line\'s text it comes from' do
    expect_edits(session_for(''), [
      ['<p><img><br>abcdefgh[]</p>', :up, '<p>|<img><br>abcdefgh</p>'],
      ['<p><img>x<br>[]abc</p>', :up, '<p>|<img>x<br>abc</p>'],
      ['<p><img>x<br>a[]bc</p>', :up, '<p>|<img>x<br>abc</p>'],
      ['<p>a[]bc<br><input type=checkbox>x</p>', :down, '<p>abc<br>|<input type="checkbox">x</p>'],
      ['<p>a[]bc<br><img>x</p>', :down, '<p>abc<br>|<img>x</p>']
    ])
  end

  it 'goes past a non-editable island alone on its line, before the `<br>`' do
    expect_edits(session_for(''), [
      ['<p><span contenteditable=false>Isl</span><br>def[]</p>', :up, '<p><span contenteditable="false">Isl</span>|<br>def</p>'],
      ['<p><span contenteditable=false>Isl</span><br>[]def</p>', :up, '<p><span contenteditable="false">Isl</span>|<br>def</p>'],
      ['<p><span contenteditable=false>Isl</span><br>d[]ef</p>', :up, '<p><span contenteditable="false">Isl</span>|<br>def</p>'],
      ['<p><span contenteditable=false>Isl</span><br>de[]f</p>', :up, '<p><span contenteditable="false">Isl</span>|<br>def</p>'],
      ['<p><span contenteditable=false>Isl</span><br>defghi[]</p>', :up, '<p><span contenteditable="false">Isl</span>|<br>defghi</p>']
    ])
  end

  it 'ends at an inline-block\'s own line\'s end, and past a wrap at that line\'s' do
    expect_edits(session_for(''), [
      ['<p><button>[]bcd</button><img></p>', :end, '<p><button>bcd^</button><img></p>'],
      ['<p><span style="display:inline-block">[]bcd</span><img></p>', :end, '<p><span style="display:inline-block">bcd^</span><img></p>'],
      ['<p style="width:60px">aaaa <i>bbbbbb </i>{}&nbsp;<span>cccc</span> dd</p>', :end, '<p style="width:60px">aaaa <i>bbbbbb </i>&nbsp;<span>cccc</span> dd^</p>'],
      ['<p style="width:60px">aaaa <i>bbbbbb </i>{}<span>cccc</span> dd</p>', :end, '<p style="width:60px">aaaa <i>bbbbbb </i><span>cccc</span> dd^</p>']
    ])
  end

  it 'passes over a flex or grid item that is a non-editable island, or shows one alone' do
    island = '<span contenteditable="false">Isl</span>'
    grid   = '<div style="display:grid;grid-template-columns:100px 100px"><div>ab</div><div contenteditable="false">D</div><div>cd</div></div>'
    row    = %(<div style="display:flex"><div>abc</div><div>#{island}</div></div>)
    expect_edits(session_for(''), [
      [row.sub('abc', 'ab[]c') + '<p>xyz</p>', :down, row + '<p>xy^z</p>'],
      [row.sub('abc', 'ab[]c') + '<p>xyz</p><p><img></p>', :down, :down, row + '<p>xyz</p><p>|<img></p>'],
      ['<p>xyzxyzxy[]z</p>' + grid, :down, '<p>xyzxyzxyz</p>' + grid.sub('ab', 'ab^')]
    ])
  end

  it 'leaves an empty list item by a page where there is a line on the way' do
    expect_edits(session_for(''), [
      ['<ul><li>{}</li><li>ab</li></ul>', :page_down, '<ul><li></li><li>ab^</li></ul>'],
      ['<p>ab</p><ul><li>{}</li></ul>', :page_up, '<p>^ab</p><ul><li></li></ul>'],
      ['<ul><li>{}</li><li>ab</li></ul>', :page_up, '<ul><li>|</li><li>ab</li></ul>'],
      ['<ul><li>{}</li></ul>', :page_down, '<ul><li>|</li></ul>'],
      ['<div style="display:flex"><p>x</p><ul><li>{}</li></ul></div>', :page_up, '<div style="display:flex"><p>^x</p><ul><li></li></ul></div>'],
      ['<ul><li>{}</li></ul><p>x</p>', :page_up, '<ul><li>|</li></ul><p>x</p>']
    ])
  end
end
