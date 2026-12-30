# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# Which side of an element's edge an edit takes: what is typed, inserted or split at the edge of a link or a styled element,
# and where a deletion leaves the caret. Every expectation is Chrome 159's and Firefox 162's, 2026-12-25.
RSpec.describe 'an edit at an element\'s edge' do
  include EditingNotation

  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [EditingNotation.page(style: 'img{width:40px;height:40px}')]] }).tap {|s| s.visit '/' }
  }

  it 'puts an image outside the inline elements it is at the edge of' do
    expect_edits(session, [
      ['<p>a <b>[]c</b></p>', {insertImage: 'data:,'}, '<p>a&nbsp;<img src="data:,">|<b>c</b></p>'],
      ['<p><a href="u">ab[]</a></p>', {insertImage: 'data:,'}, '<p><a href="u">ab</a><img src="data:,">|</p>'],
      ['<p><a href="u">[]ab</a></p>', {insertImage: 'data:,'}, '<p><img src="data:,">|<a href="u">ab</a></p>'],
      ['<p><a href="u"><i>ab[]</i></a>c</p>', {insertImage: 'data:,'}, '<p><a href="u"><i>ab</i></a><img src="data:,">|c</p>'],
      ['<p><mark>ab[]</mark></p>', {insertImage: 'data:,'}, '<p><mark>ab</mark><img src="data:,">|</p>']
    ])
  end

  it 'puts a fragment outside a `<mark>` it is at the edge of, and in a link\'s text' do
    expect_edits(session, [
      ['<p><mark>ab[]</mark></p>', {insertHTML: '<b>k</b>'}, '<p><mark>ab</mark><b>k^</b></p>'],
      ['<p><a href="u">[]ab</a></p>', {insertHTML: 'k'}, '<p><a href="u">k^ab</a></p>'],
      ['<p><a href="u">ab[]</a></p>', {insertHTML: 'k'}, '<p><a href="u">abk^</a></p>'],
      ['<p>x<a href="u">ab[]</a>y</p>', {insertHTML: 'k'}, '<p>x<a href="u">abk^</a>y</p>'],
      ['<p><a href="u">a[]b</a></p>', {insertHTML: 'k'}, '<p><a href="u">ak^b</a></p>'],
      ['<p><mark>ab[]</mark></p>', {insertHTML: '<img>'}, '<p><mark>ab</mark><img>|</p>']
    ])
  end

  it 'leaves the lines after a fragment\'s block bare' do
    expect_edits(session, [
      ['<p><a href="u">ab[]</a></p>', {insertHTML: '<h2>k</h2>t'}, '<p><a href="u">ab</a></p><h2>k</h2>t^'],
      ['<p><i>ab[]</i></p>', {insertHTML: 't<h2>k</h2>u<h3>w</h3>v'}, '<p><i>ab</i>t</p><h2>k</h2>u<h3>w</h3>v^'],
      ['<p dir="rtl"><i>ab[]</i></p>', {insertHTML: 't<h2>k</h2>u<h3>w</h3>v'}, '<p dir="rtl"><i>ab</i>t</p><h2>k</h2>u<h3>w</h3>v^'],
      ['<p>ab<i>cd[]</i></p>', {insertHTML: 't<h2>k</h2>u<h3>w</h3>v'}, '<p>ab<i>cd</i>t</p><h2>k</h2>u<h3>w</h3>v^'],
      ['<p><i>ab</i>[]</p>', {insertHTML: 't<h2>k</h2>u<h3>w</h3>v'}, '<p><i>ab</i>t</p><h2>k</h2>u<h3>w</h3>v^'],
      ['<p><a href="u">ab[]</a></p>', {insertHTML: '<h2>k</h2><b>t</b>u'}, '<p><a href="u">ab</a></p><h2>k</h2><b>t</b>u^']
    ])
  end

  it 'goes on in the link Enter splits' do
    expect_edits(session, [
      ['<p><a href="u">a[]b</a></p>', :enter, '<p><a href="u">a</a></p><p><a href="u">^b</a></p>'],
      ['<p><a href="u">[]ab</a></p>', :enter, '<p><br></p><p><a href="u">^ab</a></p>'],
      ['<p>x<a href="u">[]ab</a></p>', :enter, '<p>x</p><p><a href="u">^ab</a></p>'],
      ['<p><a href="u"><b>a[]b</b></a></p>', :enter, '<p><a href="u"><b>a</b></a></p><p><a href="u"><b>^b</b></a></p>'],
      ['<p><b><a href="u">a[]b</a></b></p>', :enter, '<p><b><a href="u">a</a></b></p><p><b><a href="u">^b</a></b></p>'],
      ['<p><a href="u">[]<img></a></p>', :enter, 'x', '<p><br></p><p>x^<a href="u"><img></a></p>'],
      ['<p><a href="u">a[]<img></a></p>', :enter, '<p><a href="u">a</a></p><p><a href="u">|<img></a></p>'],
      ['<p><a href="u">a<br>[]b</a></p>', :enter, '<p><a href="u">a<br><br></a></p><p><a href="u">^b</a></p>']
    ])
  end

  it 'holds a line of an image laid out as a block open as Enter splits after it, and none after a text area' do
    expect_edits(session, [
      ['<p><textarea></textarea>[]a</p>', :enter, '<p><textarea></textarea></p><p>^a</p>'],
      ['<p><textarea></textarea>[]a</p>', :enter, 'x', '<p><textarea></textarea></p><p>x^a</p>'],
      ['<p><img style="display:block">[]a</p>', :enter, '<p><img style="display:block"><br></p><p>^a</p>'],
      ['<p><img style="display:block">[]a</p>', :enter, 'x', '<p><img style="display:block"><br></p><p>x^a</p>']
    ])
  end

  # The execCommand draft: "If the effective command value of command is loosely equivalent to new value on node, abort this
  # algorithm". Chrome 159 and Firefox 162 both go on for a size a style gives, the page's too (measured 2026-12-30;
  # command_state_spec.rb has the text no style gives one).
  it 'sizes text by a `<font>` where its element has that size already' do
    expect_edits(session, [
      ['<h2>x[ab]y</h2>', {fontSize: '5'}, '<h2>x<font size="5">[ab]</font>y</h2>'],
      ['<small>x[ab]y</small>', {fontSize: '2'}, '<small>x<font size="2">[ab]</font>y</small>'],
      ['<p>[ab]</p>', {fontSize: '3'}, '<p><font size="3">[ab]</font></p>'],
      ['<p><span style="font-size: 24px">x[ab]y</span></p>', {fontSize: '3'}, '<p><span style="font-size: 24px">x</span><font size="3">[ab]</font><span style="font-size: 24px">y</span></p>'],
      ['<p><font size="3">[ab]</font></p>', {fontSize: '3'}, '<p><font size="3">[ab]</font></p>']
    ])
  end

  it 'goes to the text beside what it deletes' do
    expect_edits(session, [
      ['<p><b>k[]</b><i>1 l2</i></p>', :backspace, '<p><i>^1 l2</i></p>'],
      ['<p><b>k</b>[]1 l2</p>', :backspace, '<p>^1 l2</p>'],
      ['<p><a href="u"><b>li</b></a>y[]</p>', {delete: nil}, '<p><a href="u"><b>li^</b></a></p>'],
      ['<p><b>li</b>y[]</p>', {delete: nil}, '<p><b>li^</b></p>'],
      ['<p><b>li</b>y[]</p>', {delete: nil}, {insertText: 'q'}, '<p><b>liq^</b></p>'],
      ['<p>y[]<b>li</b></p>', {delete: nil}, '<p><b>^li</b></p>'],
      ['<p>y[]<a href="u">li</a></p>', {delete: nil}, '<p><a href="u">^li</a></p>']
    ])
  end

  it 'goes to the end of the text before an empty line it deletes' do
    expect_edits(session, [
      ['<p>x</p><p>[]<br></p><p>y</p>', {delete: nil}, '<p>x^</p><p>y</p>'],
      ['<p>x</p><p>[]<br></p><p>y</p>', {delete: nil}, {insertText: 'q'}, '<p>xq^</p><p>y</p>'],
      ['<p>x</p><p>[]<br></p><p>y</p>', :backspace, 'x', '<p>xx^</p><p>y</p>'],
      ['<p><i>x</i></p><p>[]<br></p>', {delete: nil}, '<p><i>x^</i></p>'],
      ['<p><i>x</i></p><p>[]<br></p>', {delete: nil}, {insertText: 'q'}, '<p><i>xq^</i></p>'],
      ['<p><i>x</i></p><p>[]<br></p>', :backspace, 'x', '<p><i>xx^</i></p>'],
      ['<h1>a<br></h1><p><br>[]</p>', :backspace, 'x', '<h1>ax^</h1>'],
      ['<p>a</p><p><br>[]</p>', :backspace, 'x', '<p>ax^</p>'],
      ['<p>a</p><p>b<br>[]</p>', :backspace, 'x', '<p>a</p><p>x^</p>'],
      ['<p>a</p><ul><li><br>[]</li></ul>', :backspace, 'x', '<p>ax^</p>']
    ])
  end

  it 'deletes from between blocks, and images alone, as from where the caret is drawn' do
    expect_edits(session, [
      ['<ul>{}<li>ab</li></ul>', :delete, '<ul><li>^b</li></ul>'],
      ['<ul><li>ab</li>{}<li>cd</li></ul>', :delete, '<ul><li>ab</li><li>^d</li></ul>'],
      ['{}<p><br></p><p>x</p>', :delete, '<p>^x</p>'],
      ['<p>a[]<img><img style="display:block"></p>', :delete, 'x', '<p>ax^<img style="display:block"></p>'],
      ['<p>a[]<img><img style="display:block">c</p>', :delete, 'x', '<p>ax^<img style="display:block">c</p>'],
      ["<p>a\n[]<img>b</p>", :delete, 'x', '<p>a x^b</p>']
    ])
  end

  it 'types what replaces deleted text before the element after it' do
    expect_edits(session, [
      ['<p>[ab]<b>d</b></p>', :backspace, 'z', '<p>z^<b>d</b></p>'],
      ['<p>[ab]<b>d</b></p>', :delete, 'z', '<p>z^<b>d</b></p>'],
      ['<p>[]a<b>d</b></p>', :delete, 'z', '<p>z^<b>d</b></p>'],
      ['<p>x<br>[ab]<b>d</b></p>', :backspace, 'z', '<p>x<br>z^<b>d</b></p>'],
      ['<p>[ab<b>c]d</b></p>', [:control, :backspace], 'z', '<p>z^<b>d</b></p>'],
      ['<p>[ab]<b>d</b></p>', {cut: nil}, 'z', '<p>z^<b>d</b></p>'],
      ['<p><img>{}<em>xy</em></p>', :delete, '<p><img>|<em>y</em></p>'],
      ['<p>{ab}<b>d</b></p>', :backspace, 'z', '<p>z^<b>d</b></p>'],
      ['<p>{<b>ab]d</b></p>', :backspace, 'z', '<p><b>z^d</b></p>'],
      ['<p>{}<em>xy</em></p>', :delete, 'z', '<p><em>z^y</em></p>'],
      ['<p>ab<b>[]</b> c</p>', :backspace, '<p>a^&nbsp;c</p>'],
      ['<p>ab<b>[]</b></p>', :backspace, '<p>a^<b></b></p>']
    ])
  end

  it 'types what replaces a line\'s last word after the space before that, and out of the link before it' do
    expect_edits(session, [
      ['<p><b>foo </b>[bar]</p>', 'q', '<p><b>foo </b>q^</p>'],
      ['<ul><li><b>Name: </b>[bar]</li><li>k</li></ul>', 'q', '<ul><li><b>Name: </b>q^</li><li>k</li></ul>'],
      ['<p><a href="u"><i>cd</i></a>[y]</p>', :backspace, 'q', '<p><a href="u"><i>cd</i></a>q^</p>'],
      ['<p><a href="u"><i>cd</i></a>[y]</p>', :backspace, {insertHTML: 'k'}, '<p><a href="u"><i>cd</i></a>k^</p>'],
      ['<p><i><span contenteditable="false">I</span></i>[y]</p>', :backspace, '<p><i><span contenteditable="false">I</span></i>|</p>'],
      ['<p>k<br>x[]<span style="color:red">ab</span></p>', :backspace, 'q', '<p>k<br>q^<span style="color:red">ab</span></p>'],
      ['<p>x<b>[]</b><br>z</p>', :backspace, '<p>|<br>z</p>'],
      ['<p><i>k </i>[a]<br>z</p>', :backspace, :backspace, '<p><i>k^</i><br>z</p>']
    ])
  end

  # (…and, where Firefox types on in the link, before it: Chrome)
  it 'goes on at the start of the part of a link Enter began a block with' do
    expect_edits(session, [
      ['<p><a href="u"><b>a[]b</b></a></p>', :enter, '<p><a href="u"><b>a</b></a></p><p><a href="u"><b>^b</b></a></p>'],
      ['<p><a href="u"><b>a[]b</b></a></p>', :enter, 'q', '<p><a href="u"><b>a</b></a></p><p>q^<a href="u"><b>b</b></a></p>'],
      ['<p><b><a href="u">a[]b</a></b></p>', :enter, 'q', '<p><b><a href="u">a</a></b></p><p><b>q^<a href="u">b</a></b></p>'],
      ['<p><a href="u"><i>a</i>[]<b>b</b></a></p>', :enter, :enter, '<p><a href="u"><i>a</i></a></p><p><br></p><p><a href="u"><b>^b</b></a></p>']
    ])
  end

  it 'draws the selection in to a `<font>` of the size already' do
    expect_edits(session, [['<p>x[<font size="5">ab</font>]y</p>', {fontSize: '5'}, '<p>x<font size="5">[ab]</font>y</p>']])
  end

  # (Chrome's figures for `insertHTML`: Firefox has them `&nbsp;`, and what follows the `<p>` bare)
  it 'keeps the spaces on both sides of what goes in between them' do
    expect_edits(session, [
      ['<p>a [x] b</p>', {insertHorizontalRule: nil}, '<p>a&nbsp;</p><hr>|<p>&nbsp;b</p>'],
      ['<p>a [] b</p>', {insertHTML: 'k'}, '<p>a k^ b</p>'],
      ['<p>a [] b</p>', {insertHTML: 'k<p>l</p>m'}, '<p>a k</p><p>l</p><p>m^ b</p>'],
      ['<p><img> [] y</p>', {insertHTML: '<b>k</b>'}, '<p><img>&nbsp;<b>k^</b>y</p>'],
      ['<p>[ab]</p>', {insertHTML: 'x<p>y</p>z'}, '<p>x</p><p>y</p><p>z^</p>']
    ])
  end

  it 'inserts a fragment after the link a step on came to from outside it' do
    fragment = {insertHTML: 'q<p>r</p>s'}
    expect_edits(session, [
      ['<p><a href="u">x</a>[]y</p>', :delete, {insertHTML: '<b>q</b>'}, '<p><a href="u">x</a><b>q^</b></p>'],
      ['<p><a href="u">x</a>[]y</p>', :delete, fragment, '<p><a href="u">x</a>q</p><p>r</p>s^'],
      ['<p><a href="u">x</a>{}<a href="u">&nbsp;</a></p>', :delete, fragment, '<p><a href="u">x</a>q</p><p>r</p>s^'],
      ['<p><a href="u">x</a>[]y</p>', :delete, 'q', '<p><a href="u">x</a>q^</p>']
    ])
  end

  it 'holds the line Enter breaks after a `<br>` open outside the elements that end there' do
    expect_edits(session, [
      ['<p><a href="u">fo<br></a>[]foo</p>', :enter, '<p><a href="u">fo<br></a><br></p><p>^foo</p>'],
      ['<p><b>fo<br></b>[]foo</p>', :enter, '<p><b>fo<br></b><br></p><p>^foo</p>'],
      ['<p><a href="u">fo<br>[]</a>foo</p>', :enter, '<p><a href="u">fo<br></a><br></p><p>^foo</p>'],
      ['<p><a href="u">fo[]o</a>foo</p>', %i[shift enter], :delete, :enter, '<p><a href="u">fo<br></a><br></p><p>^foo</p>'],
      ['<p><b>fo<br>[]foo</b></p>', :enter, '<p><b>fo<br><br></b></p><p><b>^foo</b></p>'],
      ['<p>fo<br><a href="u">[]foo</a></p>', :enter, '<p>fo<br><br></p><p><a href="u">^foo</a></p>'],
      ['<p>fo<br><b>[]foo</b></p>', :enter, '<p>fo<br><b><br></b></p><p><b>^foo</b></p>'],
      ['<p><b><img style="display:block"></b>[]foo</p>', :enter, '<p><b><img style="display:block"></b><br></p><p>^foo</p>']
    ])
  end

  it 'holds a line a deletion leaves with a float alone open' do
    expect_edits(session, [
      ["<p>x[]<img style=\"float:left\">\n</p>", :backspace, "<p>|<br><img style=\"float:left\">\n</p>"],
      ["<p>x[]<img style=\"float:left\">\n</p>", 'x', "<p>xx^<img style=\"float:left\">\n</p>"]
    ])
  end

  it 'leaves the caret where it is as `outdent` finds nothing to take out' do
    expect_edits(session, [['{}<hr>', {outdent: nil}, '|<hr>']])
  end

  it 'takes an empty text a script left the caret in for no line or part of its own' do
    expect_edits(session, [
      ['<p><b>a<br><br>[]</b></p>', 'x', '<p><b>a<br>x^</b></p>'],
      ['<p><b>a<br><br>[]</b></p>', 'x', :backspace, :enter, '<p><b>a<br><br></b></p><p><b>|<br></b></p>'],
      ['<p><b><br>[]</b></p>', 'x', :backspace, 'x', '<p><b>x^</b></p>'],
      ['<p><a href="u">xy</a>[]</p><p>y</p>', :backspace, {insertHorizontalRule: nil}, '<p><a href="u">x</a></p><hr>|<p>y</p>']
    ])
  end
end
