# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# What an edit does to the white space beside it: a line feed that shows as a space becomes one as its text changes, space
# that shows nothing goes, and a space an edit leaves where it would collapse is kept as `&nbsp;`. Every expectation is Chrome 159's and Firefox 162's, 2026-12-25.
RSpec.describe 'white space beside an edit' do
  include EditingNotation

  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [EditingNotation.page(style: 'img{width:40px;height:40px}')]] }).tap {|s| s.visit '/' }
  }

  it 'makes a line feed beside it the space it shows as' do
    expect_edits(session, [
      ["<p>l1[]\nl2</p>", :backspace, '<p>l^ l2</p>'],
      ["<p>l1[]\nl2</p>", 'x', '<p>l1x^ l2</p>'],
      ["<p>l1[]\nl2</p>", {insertHTML: '<b>k</b>'}, '<p>l1<b>k^</b>&nbsp;l2</p>'],
      ["<p>l1\n[]l2</p>", :delete, '<p>l1 ^2</p>'],
      ["<p>l1\n[]l2</p>", 'x', '<p>l1 x^l2</p>'],
      ["<p>l1\n[]l2</p>", {insertHTML: '<b>k</b>'}, '<p>l1&nbsp;<b>k^</b>l2</p>'],
      ["<p>l[]1\nl2</p>", :delete, '<p>l^ l2</p>'],
      ["<p>l[]1\nl2</p>", [:control, :delete], '<p>l^ l2</p>'],
      ["<p>l1\nl[]2</p>", :backspace, '<p>l1 ^2</p>'],
      ["<p>l1\nl[]2</p>", [:control, :backspace], '<p>l1 ^2</p>'],
      ["<p>a[]b\ncd</p>", :delete, '<p>a^ cd</p>'],
      ["<p>a[]b\ncd</p>", [:control, :delete], '<p>a^ cd</p>'],
      ["<p>ab\nc[]d</p>", :backspace, '<p>ab ^d</p>'],
      ["<p>ab\nc[]d</p>", [:control, :backspace], '<p>ab ^d</p>'],
      ["<p><b>k[]</b><i>1\nl2</i></p>", :delete, '<p><b>k^</b><i>&nbsp;l2</i></p>'],
      ["<p><b>k[]</b><i>1\nl2</i></p>", [:control, :delete], '<p><b>k^</b><i>&nbsp;l2</i></p>'],
      ["<p><b>ab\n</b>[]cd</p>", {insertHTML: '<b>k</b>'}, '<p><b>ab&nbsp;</b><b>k^</b>cd</p>'],
      ["<p>ab \n[]cd</p>", {insertHTML: '<b>k</b>'}, '<p>ab&nbsp;<b>k^</b>cd</p>'],
      ["<p><br>a[]\nb</p>", 'x', '<p><br>ax^ b</p>'],
      ["<p><br>a[]\nb</p>", {insertHTML: '<b>k</b>'}, '<p><br>a<b>k^</b>&nbsp;b</p>'],
      ["<p>a\n[]b<br></p>", 'x', '<p>a x^b<br></p>'],
      ["<p>a\n[]b<br></p>", {insertHTML: '<b>k</b>'}, '<p>a&nbsp;<b>k^</b>b<br></p>']
    ])
  end

  it 'drops the space hidden at a line\'s end' do
    expect_edits(session, [
      ['<p>ab<b> []</b></p>', :backspace, '<p>a^</p>'],
      ['<p>ab []</p>', :backspace, '<p>a^</p>'],
      ['<p>ab []</p>', {insertHTML: '<b>k</b>'}, '<p>ab<b>k^</b></p>'],
      ['<p>ab <b>[]</b></p>', :backspace, '<p>a^<b></b></p>'],
      ['<p>ab{} </p>', :backspace, '<p>a^</p>'],
      ['<p>ab{} </p>', 'x', '<p>abx^</p>'],
      ['<p>ab{} </p>', {insertHTML: '<b>k</b>'}, '<p>ab<b>k^</b></p>'],
      ['<p>ab[] </p>', {insertHTML: '<b>k</b>'}, '<p>ab<b>k^</b></p>'],
      ['<p>ab <br>{}</p>', [:control, :backspace], '<p>|<br></p>'],
      ['<p><b>ab </b>{}</p>', :backspace, '<p><b>a^</b></p>'],
      ['<p><b>ab </b>{}</p>', {insertHTML: '<b>k</b>'}, '<p><b>ab</b><b>k^</b></p>'],
      ['<p>ab[]<b> </b></p><p>cd</p>', :backspace, '<p>a^</p><p>cd</p>'],
      ['<p>ab[]<b> </b></p><p>cd</p>', [:control, :backspace], '<p>|<br></p><p>cd</p>'],
      ['<p>ab[]<b> </b></p><p>cd</p>', 'x', '<p>abx^<b></b></p><p>cd</p>'],
      ['<p>ab []</p><p>cd</p>', :backspace, '<p>a^</p><p>cd</p>'],
      ['<p>ab []</p><p>cd</p>', {insertHTML: '<b>k</b>'}, '<p>ab<b>k^</b></p><p>cd</p>'],
      ['<p>a <i>b </i>[] </p>', {insertHTML: '<b>k</b>'}, '<p>a <i>b</i><b>k^</b></p>'],
      ['<p><b>a</b> []</p>', :backspace, '<p>|<br></p>'],
      ['<p><b>a</b> []</p>', {insertHTML: '<b>k</b>'}, '<p><b>a</b><b>k^</b></p>'],
      ["<p>ab\n[]</p>", :backspace, '<p>a^</p>'],
      ["<p>ab\n[]</p>", {insertHTML: '<b>k</b>'}, '<p>ab<b>k^</b></p>'],
      ["<p><a href=\"u\">l1\nl2\n</a>{}</p>", [:control, :backspace], '<p><a href="u">l1&nbsp;^</a></p>']
    ])
  end

  it 'keeps a space it leaves at an edge' do
    expect_edits(session, [
      ['<p><b>k[]</b><i>1 l2</i></p>', :delete, '<p><b>k^</b><i>&nbsp;l2</i></p>'],
      ['<p>ab[]<img> cd</p>', :delete, '<p>ab^&nbsp;cd</p>'],
      ["<p>ab[]<img>\ncd</p>", :delete, '<p>ab^&nbsp;cd</p>'],
      ['<p>f[<img>] z</p>', :delete, '<p>f^&nbsp;z</p>'],
      ['<p>[<b>f</b>] z</p>', :backspace, '<p>^&nbsp;z</p>']
    ])
  end

  it 'settles the spaces beside an image or a rule it inserts' do
    expect_edits(session, [
      ['<p>x[] </p>', {insertImage: 'data:,'}, '<p>x<img src="data:,">|</p>'],
      ['<p>x []</p>', {insertImage: 'data:,'}, '<p>x<img src="data:,">|</p>'],
      ['<p>[] y</p>', {insertImage: 'data:,'}, '<p><img src="data:,">|y</p>'],
      ['<p> []y</p>', {insertImage: 'data:,'}, '<p><img src="data:,">|y</p>'],
      ['<p>ab []cd</p>', {insertImage: 'data:,'}, '<p>ab&nbsp;<img src="data:,">|cd</p>'],
      ['<p>ab[] cd</p>', {insertImage: 'data:,'}, '<p>ab<img src="data:,">|&nbsp;cd</p>'],
      ['<p>a<b> []c</b></p>', {insertImage: 'data:,'}, '<p>a<b>&nbsp;</b><img src="data:,">|<b>c</b></p>'],
      ['<p><i>ab []d</i></p>', {insertImage: 'data:,'}, '<p><i>ab&nbsp;</i><img src="data:,">|<i>d</i></p>'],
      ['<p><a href="u">ab[] </a></p>', {insertImage: 'data:,'}, '<p><a href="u">ab</a><img src="data:,">|</p>'],
      ["<p>a\n[]b</p>", {insertImage: 'data:,'}, '<p>a&nbsp;<img src="data:,">|b</p>'],
      ["<p>a[]\nb</p>", {insertImage: 'data:,'}, '<p>a<img src="data:,">|&nbsp;b</p>'],
      ['<p>x[] </p>', {insertHorizontalRule: nil}, '<p>x</p><hr>|'],
      ['<p>x []</p>', {insertHorizontalRule: nil}, '<p>x</p><hr>|'],
      ['<p>[] y</p>', {insertHorizontalRule: nil}, '<hr>|<p>y</p>'],
      ['<p>ab []cd</p>', {insertHorizontalRule: nil}, '<p>ab&nbsp;</p><hr>|<p>cd</p>'],
      ['<p>ab[] cd</p>', {insertHorizontalRule: nil}, '<p>ab</p><hr>|<p>&nbsp;cd</p>'],
      ['<p><a href="u">ab</a>[] </p>', {insertHorizontalRule: nil}, '<p><a href="u">ab</a></p><hr>|'],
      ['[]<b> y</b>c', {insertHorizontalRule: nil}, '<hr>|<b>y</b>c'],
      ['<ul><li>x []</li><li>y</li></ul>', {insertHorizontalRule: nil}, '<ul><li>x<hr>|</li><li>y</li></ul>'],
      ["<p>a\n[]b</p>", {insertHorizontalRule: nil}, '<p>a&nbsp;</p><hr>|<p>b</p>']
    ])
  end

  it 'drops the hidden space a selection starts after' do
    expect_edits(session, [
      ['<p>x [</p><p>y] z</p>', {insertImage: 'data:,'}, '<p>x<img src="data:,">|&nbsp;z</p>'],
      ['<p><b>x [</b></p><p>y]</p>', {insertHTML: '<b>k</b>'}, '<p><b>x</b><b>k^</b></p>'],
      ['<p><b>x [</b></p><p>y]</p>', {insertHTML: '<h2>k</h2>t'}, '<p><b>x</b></p><h2>k</h2>t^'],
      ['<p><b>x [</b></p><p>y]</p>', {insertImage: 'data:,'}, '<p><b>x</b><img src="data:,">|</p>'],
      ['<p><b>x [</b></p><p>y]</p>', :enter, '<p><b>x</b></p><p><b>|<br></b></p>']
    ])
  end

  it 'keeps the spaces either side of an item split round a list it inserts' do
    list = {insertHTML: '<ul><li>q</li></ul>'}
    expect_edits(session, [
      ['<ul><li>a []b</li></ul>', list, '<ul><li>a&nbsp;</li><li>q^</li><li>b</li></ul>'],
      ['<ul><li>a[] b</li></ul>', list, '<ul><li>a</li><li>q^</li><li>&nbsp;b</li></ul>'],
      ['<ul><li>a[x] b</li></ul>', list, '<ul><li>a</li><li>q^</li><li>&nbsp;b</li></ul>'],
      ['<ul><li>x </li><li>[]b</li></ul>', list, '<ul><li>x </li><li>q^</li><li>b</li></ul>']
    ])
  end

  it 'leaves a line feed or a no-break space that ends a text as it is where an element follows' do
    expect_edits(session, [
      ["<p>x\na[]<b>c</b></p>", :backspace, "<p>x\n^<b>c</b></p>"],
      ["<p><b>x\n[]</b>ab</p>", :delete, "<p><b>x\n^</b>b</p>"],
      ['<p>x a[]<b>c</b></p>', :backspace, '<p>x ^<b>c</b></p>'],
      ["<p>x\na[]b</p>", :backspace, '<p>x ^b</p>'],
      ['<p>x&nbsp;a[]<b>c</b></p>', :backspace, '<p>x&nbsp;^<b>c</b></p>'],
      ['<p>ab</p><p>[]&nbsp;<b>c</b></p>', :backspace, '<p>ab^&nbsp;<b>c</b></p>'],
      ['<p>ab []<b>c</b></p>', :enter, :backspace, '<p>ab&nbsp;^<b>c</b></p>']
    ])
  end

  it 'makes one text of what it joins, whatever follows that' do
    expect_edits(session, [
      ['<p>ax[]</p><p>a bfoo<i>x</i></p>', :delete, :delete, '<p>ax^ bfoo<i>x</i></p>'],
      ['<p>ax[]</p><p>a  bfoo<b>x</b> y</p>', :delete, :delete, '<p>ax^ bfoo<b>x</b> y</p>'],
      ['<ol><li>a[]b</li><li>a  bfoo<i>x</i></li></ol>', :delete, 'x', :delete, :delete, '<ol><li>ax^ bfoo<i>x</i></li></ol>']
    ])
  end

  # (…the caret where Chrome has it, Firefox's at the start of what follows)
  it 'takes the space hidden after the one a step back took with it' do
    expect_edits(session, [
      ['<p><b>ab []</b> cd</p>', :backspace, '<p><b>ab^</b>cd</p>'],
      ['<p>ab []<b> cd</b></p>', :backspace, '<p>ab^<b>cd</b></p>']
    ])
  end
end
