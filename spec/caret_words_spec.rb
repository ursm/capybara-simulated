# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# Where Control with an arrow, Backspace or Delete goes, and what one character is to an arrow (caret.rs `caret_word_step`,
# `cluster_step`). Every expectation is Chrome 159's and Firefox 162's, 2026-12-25.
RSpec.describe 'the words and characters of an editing host' do
  include EditingNotation

  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [EditingNotation.page(style: 'img{width:40px;height:40px}')]] }).tap {|s| s.visit '/' }
  }

  it 'takes images side by side for a word of their own' do
    expect_edits(session, [
      ['<p><img><img><img>{}</p>', [:control, :left], '<p>|<img><img><img></p>'],
      ['<p><img><img><img>{}</p>', [:control, :backspace], '<p>|<br></p>'],
      ['<p>ab<img><img>{}</p>', [:control, :left], '<p>ab^<img><img></p>'],
      ['<p>ab <img><img>{}</p>', [:control, :left], '<p>ab ^<img><img></p>'],
      ['<p><img> <img><img>{}</p>', [:control, :left], '<p><img> ^<img><img></p>'],
      ['<p><img><img>[]ab</p>', [:control, :left], '<p>|<img><img>ab</p>'],
      ['<p>ab<img>[]cd</p>', [:control, :left], '<p>ab^<img>cd</p>'],
      ['<p><img> <img> <img>{}</p>', [:control, :left], '<p><img> <img> ^<img></p>'],
      ['<p>ab <img> <img>{}</p>', [:control, :left], '<p>ab <img> ^<img></p>'],
      ['<p><b><img></b><i><img></i>{}</p>', [:control, :left], '<p><b>|<img></b><i><img></i></p>'],
      ['<p><b><img></b><i><img></i>{}</p>', [:control, :backspace], '<p>|<br></p>'],
      ['<p>{}<img><img><img></p>', [:control, :right], '<p><img><img><img>|</p>'],
      ['<p>{}<img><img><img></p>', [:control, :delete], '<p>|<br></p>'],
      ['<p>ab[]<img><img></p>', [:control, :right], '<p>ab<img><img>|</p>'],
      ['<p>ab[] <img><img></p>', [:control, :right], '<p>ab <img><img>|</p>'],
      ['<p>ab[] <img><img></p>', [:control, :delete], '<p>ab^</p>']
    ])
  end

  it 'takes a mark for part of the letter before it' do
    expect_edits(session, [
      ["<p>xe\u0301f[]</p>", [:control, :left], "<p>^xe\u0301f</p>"],
      ["<p>xe\u0301f[]</p>", [:control, :backspace], '<p>|<br></p>'],
      ["<p>e\u0301f e\u0301[]</p>", [:control, :left], "<p>e\u0301f ^e\u0301</p>"],
      ["<p>e\u0301f e\u0301[]</p>", [:control, :backspace], "<p>e\u0301f&nbsp;^</p>"],
      ["<p>a e\u0301[]</p>", [:control, :left], "<p>a ^e\u0301</p>"],
      ["<p>a e\u0301[]</p>", [:control, :backspace], '<p>a&nbsp;^</p>'],
      ["<p>[]xe\u0301f</p>", [:control, :right], "<p>xe\u0301f^</p>"],
      ["<p>[]xe\u0301f</p>", [:control, :delete], '<p>|<br></p>'],
      ["<p>[]e\u0301f e\u0301</p>", [:control, :right], "<p>e\u0301f^ e\u0301</p>"],
      ["<p>[]e\u0301f e\u0301</p>", [:control, :delete], "<p>^&nbsp;e\u0301</p>"],
      ["<p>[]ab<b>\u0301cd</b></p>", [:control, :right], "<p>ab<b>\u0301cd^</b></p>"],
      ["<p>[]ab<b>\u0301cd</b></p>", [:control, :delete], '<p>|<br></p>']
    ])
  end

  it 'goes on from after a line\'s last `<br>` and from between blocks as from where the caret is drawn' do
    expect_edits(session, [
      ['<p>ab<br>{}</p>', [:control, :left], '<p>^ab<br></p>'],
      ['<p>ab<br>{}</p>', [:control, :backspace], '<p>|<br></p>'],
      ['<p><br>{}</p>', [:control, :left], '<p>|<br></p>'],
      ['<p><br><br>{}</p>', [:control, :left], '<p>|<br><br></p>'],
      ['<p><br><br>{}</p>', [:control, :backspace], '<p>|<br></p>'],
      ['{}<p>ab</p>', [:control, :left], '<p>^ab</p>'],
      ['{}<p><img></p>', [:control, :left], '<p>|<img></p>'],
      ['{}<p><br></p>', [:control, :left], '<p>|<br></p>'],
      ['<p>ab</p>{}', [:control, :right], '<p>ab^</p>'],
      ['<p><img></p>{}', [:control, :right], '<p><img>|</p>'],
      ['<ul>{}<li> </li><li><p>ab</p></li></ul>', :right, '<ul><li> </li><li><p>^ab</p></li></ul>']
    ])
  end

  it 'steps over a cluster of characters whole' do
    expect_edits(session, [
      ["<p>[]👨\u200d👩\u200d👧x</p>", :right, "<p>👨\u200d👩\u200d👧^x</p>"],
      ['<p>[]🇯🇵🇫🇷</p>', :right, '<p>🇯🇵^🇫🇷</p>']
    ])
  end

  it 'steps back over empty lines one at a time' do
    expect_edits(session, [
      ['<p><br></p><p><br></p><p>{}<br></p>', [:control, :backspace], '<p><br></p><p>|<br></p>'],
      ['<p><br></p><p><br></p><p><br></p><p>{}<br></p>', [:control, :backspace], '<p><br></p><p><br></p><p>|<br></p>']
    ])
  end
end
