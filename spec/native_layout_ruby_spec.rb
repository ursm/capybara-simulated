# frozen_string_literal: true
# Native layout — ruby (CSS Ruby 1), held to recorded goldens, with Chrome 159's and Firefox 162's figures where they
# differ. What the two do alike is followed, and where they part the draft decides:
#
# - Each `<rt>` is over one base, an element or the inline text before it (§2.3: Firefox). Chrome has no `display:
#   ruby-base` nor a container of annotations: an `<rb>` is an inline of its base, two `<rt>`s in a row are over two bases,
#   and an `<rtc>` is inline text.
# - An annotation is a line of its own over the base's em box, and the line makes room for it where its `line-height` leaves
#   none (§3.4: Firefox, within a pixel; Chrome's own room is a pixel or two more).
# - An annotation longer than its base goes over the text beside it by up to half its font size, not over larger text, nor
#   over an emphasis mark: Chrome's, §4.5 leaving it to the UA. Firefox's never does.
# - An annotation of the very text of its base, or of `visibility: collapse`, is hidden, and takes no room (§2.6: Firefox,
#   which keeps the room above the line for it; Chrome shows it).
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

RSpec.describe 'native layout ruby' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 20px/40px "Noto Sans CJK JP" }</style></head><body>#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  # One golden for each of `bodies`.
  def self.it_lays_out(what, bodies)
    bodies.each do |name, body|
      it "lays out #{what}: #{name}" do
        expect_layout_golden(body)
      end
    end
  end

  tight = ->(body) { %(<div style="line-height: 1">#{body}</div>) }

  it_lays_out(
    'a base and its annotation',
    'as long as each other'      => 'あ<ruby>漢字<rt>かんじ</rt></ruby>い',
    'a short annotation'         => 'あ<ruby>漢字漢字<rt>かん</rt></ruby>い',
    'a long annotation'          => 'あ<ruby>漢<rt>かんじかんじ</rt></ruby>い',
    'several'                    => 'あ<ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp>字<rp>(</rp><rt>じ</rt><rp>)</rp></ruby>い',
    'an element of each'         => 'あ<ruby><rb>漢</rb><rb>字</rb><rt>かん</rt><rt>じ</rt></ruby>い',
    'by display'                 => 'あ<ruby><span style="display: ruby-base">漢</span><span style="display: ruby-text">かん</span></ruby>い',
    'in containers'              => 'あ<ruby><span style="display: ruby-base-container"><rb>漢</rb><rb>字</rb></span><rtc><rt>かん</rt><rt>じ</rt></rtc></ruby>い',
    'one over all the bases'     => 'あ<ruby><rb>漢</rb><rb>字</rb><rt>かん</rt><rt>じ</rt><rtc>kanji</rtc></ruby>い',
    'more annotations than bases' => 'あ<ruby>漢<rt>か</rt><rt>ん</rt></ruby>い',
    'no base'                    => 'あ<ruby><rt>かんじ</rt></ruby>い',
    'an empty annotation'        => 'あ<ruby>漢字<rt></rt></ruby>い',
    'no annotation'              => 'あ<ruby>漢字</ruby>い',
    'no ruby around them'        => 'あ<rt>かんじ</rt>い <rb>漢</rb><rt>かん</rt>',
    'an annotation in a span'    => 'あ<ruby><span>漢<rt>かんじ</rt></span>字</ruby>い',
    'a ruby as a base'           => 'あ<ruby><ruby>漢<rt>かん</rt>字<rt>じ</rt></ruby><rt>kanji</rt></ruby>い',
    'a block ruby'               => '<ruby style="display: block ruby">漢字<rt>かんじ</rt></ruby>い',
    'merged annotations'         => 'あ<ruby style="ruby-merge: merge"><rb>漢</rb><rb>字</rb><rt>かんかん</rt><rt>じ</rt></ruby>い',
    'one out of flow'            => 'あ<ruby style="position: relative">漢<rt style="position: absolute; top: 0; left: 0">かんじ</rt></ruby>い',
    'moved ones'                 => 'あ<ruby style="position: relative; top: 5px">漢<rt style="position: relative; left: 7px">かん</rt></ruby>い',
    'padding'                    => 'あ<ruby style="padding: 0 5px; border: 1px solid">漢<rt style="padding: 2px; border: 1px solid">かん</rt></ruby>い'
  )

  it_lays_out(
    'the white space of a ruby',
    'written over lines'              => "<p>\n<ruby>\n  漢字\n  <rp>(</rp>\n  <rt>かんじ</rt>\n  <rp>)</rp>\n</ruby>\nは</p>",
    'between bases'                   => "あ<ruby>\n<rb>a</rb> <rb>b</rb>\n<rt>x</rt> <rt>y</rt>\n</ruby>い",
    'around the text of a base'       => 'あ <ruby> 漢 <rt> かん </rt> 字 <rt> じ </rt> </ruby> い',
    'a base of it alone'              => '<ruby><rb>a</rb><rb><span> </span></rb><rb>b</rb><rt>x</rt><rt></rt><rt>y</rt></ruby>',
    'after an element before an annotation' => 'あ<ruby><rb>W</rb> <span>Z</span> <rt>A</rt></ruby>い'
  )

  it_lays_out(
    'what a base and an annotation hold',
    'an inline-block' => 'あ<ruby><span style="display: inline-block; width: 50px; height: 60px"></span><rt>かんじ</rt></ruby>い',
    'an image'        => 'あ<ruby><img width="30" height="30"><rt>かんじかんじ</rt></ruby>い',
    'a block'         => 'あ<ruby><div>漢字</div><rt><div>かんじ</div></rt></ruby>い',
    'a flex box'      => 'あ<ruby><div style="display: flex">漢</div><rt>か</rt></ruby>い',
    'a line break'    => 'あ<ruby>漢<br>字<rt>か<br>ん</rt></ruby>い <ruby>a<br>b</ruby>',
    'a kept newline'  => %(あ<ruby>漢字漢字<rt style="white-space: pre">ab\ncd</rt></ruby>い),
    'cells'           => '<ruby>a<div style="display: table-cell">b1</div><div style="display: table-cell">b2</div>c<rt><div style="display: table-cell">か</div></rt></ruby>',
    'a float'         => '<div style="width: 200px">あ<ruby><span style="float: left">f</span>漢<rt>かん</rt></ruby>い</div>'
  )
  # (…and an inline box in no ruby, whose cells are an `inline-table` too)
  it_lays_out(
    'the cells an inline box holds',
    'on its line'      => '<span style="font-size: 30px">a<b style="display: table-row"><i style="display: table-cell; font-size: 12px">x</i> <i style="display: table-cell">y</i></b> <b style="display: table-row"><i style="display: table-cell">z</i></b>c</span><u>q<b style="display: table-caption">cap</b></u>',
    'apart'            => '<span>a <b style="display: table-cell">x</b> <em>m</em> <b style="display: table-cell">y</b> c</span> t',
    'with a block'     => '<span style="position: relative; left: 10px">a<b style="display: table-cell"><div>x</div></b></span>'
  )

  it_lays_out(
    'the room of a line',
    'line-height 1'                 => tight['<p style="margin: 0">あ<ruby>漢字<rt>かんじ</rt></ruby>い<br>う<ruby>漢字<rt>かんじ</rt></ruby>え<br>お'],
    'line-height normal'            => '<p style="margin: 0; line-height: normal">あ<ruby>漢字<rt>かんじ</rt></ruby>い<br>お',
    'under it'                      => tight['<p style="margin: 0; ruby-position: under">あ<ruby>漢字<rt>かんじ</rt></ruby>い<br>う'],
    'on both sides'                 => tight['あ<ruby style="ruby-position: alternate"><rb>漢</rb><rt>か</rt><rtc>x</rtc><rtc>y</rtc></ruby>い'],
    'of the annotation\'s own'      => tight['<ruby>base<rt style="line-height: 30px">an</rt></ruby><ruby>base<rt style="line-height: normal">an</rt></ruby>'],
    'by fonts of two sizes'         => tight['<ruby>base<rt style="font-size: 30px">an</rt></ruby><ruby>ba<span style="font-size: 40px">se</span><rt>an</rt></ruby>'],
    'with a base raised'            => tight['<ruby>ba<sup>se</sup><rt>an</rt></ruby><ruby style="vertical-align: super">base<rt>an</rt></ruby>'],
    '`ruby-position` on an annotation, which does nothing' => 'あ<ruby>漢<rt style="ruby-position: under">か</rt></ruby>い',
    'beside the base, one character an annotation' => 'あ<ruby style="ruby-position: inter-character">漢<rt>かん</rt>字<rt>じ</rt></ruby>い'
  )

  it_lays_out(
    'emphasis marks beside an annotation',
    'over both'           => tight['あ<ruby style="text-emphasis: dot">漢字<rt>かんじ</rt></ruby>い'],
    'on the other side'   => tight['あ<ruby style="text-emphasis: dot; text-emphasis-position: under right">漢字<rt>かんじ</rt></ruby>い'],
    'on the annotation'   => tight['あ<ruby>漢字<rt style="text-emphasis: dot">かんじ</rt></ruby>い'],
    'on the text beside, which no annotation goes over' => '<b style="text-emphasis: dot">あ</b><ruby>漢<rt>かんじかん</rt></ruby>い'
  )

  it_lays_out(
    'the text of a column',
    'by default, spread'         => 'あ<ruby>漢字漢字<rt>か<b>ん</b>じ</rt></ruby>い<ruby>漢 a字<rt>かんじかんじかんじ</rt></ruby>',
    'Latin, spread at its spaces' => 'あ<ruby>漢字漢字漢字<rt>ab cd e</rt></ruby>い<ruby>a b c<rt>かんじかんじかんじ</rt></ruby>',
    'hangul, spread nowhere'     => 'あ<ruby>漢字漢字<rt>가나</rt></ruby>い',
    'start'                      => 'あ<ruby style="ruby-align: start">漢字漢字<rt>かん</rt></ruby><ruby style="ruby-align: start">漢字<rt>かんじかんじか</rt></ruby>い',
    'center'                     => 'あ<ruby style="ruby-align: center">漢字漢字<rt>かん</rt></ruby><ruby style="ruby-align: center">漢字<rt>かんじかんじか</rt></ruby>い',
    'space-between'              => 'あ<ruby style="ruby-align: space-between">漢字漢字<rt>かん</rt></ruby><ruby style="ruby-align: space-between">漢字<rt>ab</rt></ruby>い',
    'clusters whole'             => '<ruby style="ruby-align: space-between">か&#x3099;👨‍👩‍👧漢<rt>かんじかんじかんじ</rt></ruby>い',
    'the annotation\'s own'      => 'あ<ruby>漢字漢字<rt style="ruby-align: start">かん</rt></ruby>い'
  )

  it_lays_out(
    'an annotation over the text beside it',
    'of its size'            => '<ruby>漢<rt>かんじか</rt></ruby>あ<ruby>字<rt>かんじか</rt></ruby>',
    'smaller and larger'     => '<span style="font-size: 30px">い</span><ruby>漢<rt>かんじか</rt></ruby><span style="font-size: 10px">いう</span>',
    'in a padded box'        => 'あ<span style="padding: 0 1px"><ruby>漢<rt>かんじか</rt></ruby></span>い',
    'a space'                => 'あ <ruby>漢<rt>かんじか</rt></ruby> い',
    'spaces alone'           => 'あ<ruby style="ruby-overhang: spaces">あ<rt>ああああああ</rt></ruby>　　あ <ruby style="ruby-overhang: spaces">あ<rt>ああああああ</rt></ruby>&nbsp;あ',
    'the blank of a bracket' => 'あ）<ruby style="ruby-overhang: none">あ<rt>ああああああ</rt></ruby>「あ'
  )

  it_lays_out(
    'lines that break',
    'between bases'             => '<div style="width: 70px">あ<ruby>漢<rt>かん</rt>字<rt>じ</rt>仮<rt>か</rt>名<rt>な</rt></ruby>い</div>',
    'in no base'                => '<div style="width: 70px">あい<ruby>漢字仮名<rt>かんじかな</rt></ruby>う</div>',
    'not before a full stop'    => '<div style="width: 60px">あい<ruby>漢<rt>かん</rt></ruby>。う</div>',
    'not after a bracket'       => '<div style="width: 60px">あ「<ruby>漢<rt>かん</rt></ruby>う</div>',
    'not in a word'             => '<div style="width: 60px">ab cd<ruby>ef<rt>x</rt></ruby>gh</div>',
    'at the space a base ends in' => '<div style="font: 20px/1 monospace; width: 145px">nihongo | <ruby>n <rt>n</rt></ruby><ruby>hon<rt>hon!</rt></ruby><ruby>go <rt>go</rt></ruby>|</div>',
    'nowhere'                   => '<div style="width: 60px; white-space: nowrap">あ<ruby>漢<rt>かん</rt>字<rt>じ</rt>仮<rt>か</rt></ruby>い</div>',
    'by a long annotation'      => '<div style="width: 60px">あい<ruby>漢<rt>かんじか</rt></ruby>え</div>',
    'intrinsic widths'          => '<div style="width: min-content">あ<ruby>漢<rt>かんじか</rt>字<rt>じ</rt></ruby>い</div><div style="width: max-content">あ<ruby>漢<rt>かんじか</rt>字<rt>じ</rt></ruby>い</div>'
  )

  it_lays_out(
    'a ruby in another direction',
    'vertical-rl'            => '<div style="writing-mode: vertical-rl; height: 200px">あ<ruby>漢字<rt>かんじ</rt></ruby>い</div>',
    'vertical-lr'            => '<div style="writing-mode: vertical-lr; height: 200px">あ<ruby>漢字<rt>かんじ</rt></ruby>い</div>',
    'vertical, tight, under' => '<div style="writing-mode: vertical-rl; line-height: 1; height: 200px; ruby-position: under">あ<ruby>漢字<rt>かんじ</rt></ruby>い</div>',
    'sideways-rl'            => '<div style="writing-mode: sideways-rl; height: 200px">あ<ruby>漢字<rt>かんじ</rt></ruby>い</div>',
    'right to left'          => '<div dir="rtl" style="width: 200px">あ<ruby>漢<rt>かん</rt>字<rt>じ</rt></ruby>い</div>'
  )

  it_lays_out(
    'an annotation that is hidden',
    'by its text'        => tight['あ<ruby>振<rt>ふ</rt>り<rt>り</rt></ruby>い<br>あ<ruby>か<rt>か</rt></ruby>い'],
    'collapsed'          => tight['あ<ruby>漢<rt style="visibility: collapse">かんじ</rt></ruby>い'],
    'invisible, in room' => tight['あ<ruby>漢<rt style="visibility: hidden">かんじ</rt></ruby>い']
  )

  # (…which is at the end of its line, or not)
  it_lays_out(
    'the space a base ends in',
    'at the end of a line'        => '<div style="display: inline-block">あ<ruby>漢字 <rt>かんじ</rt></ruby></div>い',
    'written over lines'          => "<div style='display: inline-block'><ruby>\n漢字\n<rt>かんじ</rt>\n</ruby></div>い",
    'before text'                 => '<div>あ<ruby>漢字 <rt>かんじ</rt></ruby>い</div>',
    'under a long annotation'     => '<div style="display: inline-block">あ<ruby>漢 <rt>かんじかん</rt></ruby></div>い',
    'where the line wraps'        => '<div style="width: 70px">ああ<ruby>漢 <rt>か</rt></ruby>い</div>',
    'at the end of the narrowest' => '<div style="width: min-content"><ruby>漢字 <rt>かんじ</rt></ruby>い</div>',
    'aligned to the right'        => '<div style="width: 200px; text-align: right">あ<ruby>漢字 <rt>かんじ</rt></ruby></div>',
    'right to left'               => '<div dir="rtl" style="width: 200px; font-family: Arial"><ruby>שלום <rt>x</rt></ruby>שלום</div>'
  )

  it_lays_out(
    'what is in a ruby or beside it',
    'a base with edges'                => '<div style="line-height: 1">あ<ruby><rb style="padding: 6px 0; border: 1px solid">漢</rb><rt>かん</rt></ruby>い</div>',
    'a base with edges of its own'     => '<div>あ<rb style="padding: 6px 0; border: 1px solid">漢</rb>い</div>',
    'text among merged annotations'    => '<div><ruby><rb>漢</rb><rb>字</rb><rtc style="ruby-merge: merge">x<rt>かん</rt></rtc></ruby>い</div>',
    'a long annotation before Hebrew'  => '<div><ruby>漢<rt>かんじかんじ</rt></ruby>שלום</div>',
    'a spread Hebrew base'             => '<div><ruby>של<rt>abcdefghijk</rt></ruby></div>',
    'a spread Hebrew annotation'       => '<div><ruby>abcdefghij<rt>של</rt></ruby></div>',
    'marks over an empty annotation'   => '<div style="line-height: 1"><ruby style="text-emphasis: dot">漢<rt></rt></ruby></div>x',
    'a box out of flow after its base' => '<div>あ<ruby>漢<i style="position: absolute">x</i><rt>かんじかんじ</rt></ruby>い</div>',
    'one between annotations'          => '<div>あ<ruby>漢<rt>か</rt><i style="position: absolute">x</i>字<rt>じ</rt></ruby>い</div>',
    'a word that breaks before it'     => '<div style="width: 70px">あいa-b<ruby>漢<rt>かんじかんじ</rt></ruby></div>',
    'the narrowest it goes'            => '<div style="width: min-content">あ<ruby>漢<rt>かんじかんじ</rt></ruby>い</div>',
    'the narrowest of a word'          => '<div style="width: min-content">ab<ruby>cd<rt>かんじかんじ</rt></ruby>ef</div>',
    'a parenthesis in a container'     => '<div><ruby><rb>漢</rb><rb>字</rb><rtc><rp>(</rp><rt>か</rt><rp>)</rp><!-- --><rt>じ</rt></rtc></ruby>い</div>',
    'a hidden box in a base container' => '<div><ruby><span style="display: ruby-base-container"><i style="display: none">x</i><rb>漢</rb><rb>字</rb></span><rt>か</rt><rt>じ</rt></ruby>い</div>',
    'hidden among merged annotations'  => '<div><ruby><rb>漢</rb><rb>字</rb><rtc style="ruby-merge: merge"><rp>(</rp><rt>か</rt><rp>)</rp><rt>じ</rt></rtc></ruby>い</div>',
    'one out of flow among those'      => '<div><ruby>漢<rtc style="ruby-merge: merge"><rt>か</rt><i style="position: absolute">x</i></rtc></ruby>い</div>',
    'a space of less than no width'    => '<div>あ<ruby style="letter-spacing: -30px">漢 <rt>か</rt></ruby>い</div>',
    'a fieldset'                       => '<fieldset style="display: ruby-base; margin: 0; padding: 0"><legend style="padding: 0">x</legend>y</fieldset>'
  )

  # (Chrome has a justified line's room in a base that is as wide as its annotation alone, Firefox in every one, half of each
  # gap on either side of its character.)
  justified = ->(body) { %(<div style="width: 200px; text-align-last: justify">#{body}</div>) }
  it_lays_out(
    'a ruby on a justified line',
    'ideographs, an annotation each' => justified.('あ<ruby>漢<rt>か</rt>字<rt>じ</rt></ruby>い'),
    'ideographs under one'           => justified.('あ<ruby>漢字<rt>か</rt></ruby>い'),
    'words'                          => justified.('aa <ruby>bb cc<rt>x</rt></ruby> dd'),
    'a longer annotation'            => justified.('あ<ruby>漢字<rt>かんじかんじ</rt></ruby>い'),
    'alone'                          => justified.('<ruby>漢字<rt>か</rt></ruby>'),
    'among words'                    => justified.('aa <ruby>漢<rt>か</rt></ruby> dd'),
    'right to left'                  => %(<div dir="rtl">#{justified.('あ<ruby>漢字<rt>か</rt></ruby>い')}</div>)
  )

  # (§2: a float in a ruby is its containing block's, as in Firefox; Chrome has it in the annotation, as an inline-block is.)
  it_lays_out(
    'a float in a ruby',
    'in an annotation'      => 'aa<ruby>bb<rt>x<i style="float: left; width: 10px; height: 10px"></i>y</rt></ruby>cc',
    'to the right'          => '<div style="width: 200px">aa<ruby>bb<rt>x<i style="float: right; width: 10px; height: 10px"></i>y</rt></ruby>cc</div>',
    'in a base'             => 'aa<ruby>b<i style="float: left; width: 10px; height: 10px"></i>b<rt>xy</rt></ruby>cc',
    'a ::first-letter that floats' => '<style>div::first-letter { float: left; font-size: 40px }</style><div><ruby>漢字<rt>かん</rt></ruby>い</div>'
  )

  it_lays_out(
    'a ruby on the lines of its block',
    'a ::first-line in a larger font'       => '<style>div::first-line { font-size: 30px }</style><div>あ<ruby>漢字<rt>かん</rt></ruby>い<br>次<ruby>漢<rt>か</rt></ruby></div>',
    'the same one after its first line'     => '<style>div::first-line { font-size: 30px }</style><div style="width: 200px"><ruby>漢字<rt>かん</rt></ruby>いうえおかきくけこ<ruby>漢字<rt>かん</rt></ruby></div>',
    'one in another after its first line'   => '<style>div::first-line { font-size: 40px }</style><div style="line-height: 1">あ<br><ruby>い<ruby>漢<rt>か</rt></ruby><rt>x</rt></ruby>う</div>',
    'units of one segment on several lines' => '<div style="line-height: 1; width: 50px"><ruby><rb style="font-size: 40px">漢</rb><rb>字</rb><rb>々</rb><rt>か</rt><rt>じ</rt><rt>く</rt></ruby></div>',
    'bases over an annotation container'    => '<div style="width: 30px"><ruby><rb>漢</rb><rb>字</rb><rtc><rt>か</rt><rt>じ</rt></rtc></ruby></div>',
    'a smaller base'                        => '<div style="line-height: 1"><ruby><rb style="font-size: 10px">漢</rb><rt>か</rt></ruby></div>',
    'a larger one over its annotation'      => '<div style="line-height: 1; ruby-position: under"><ruby><rb style="font-size: 40px">漢</rb><rt>か</rt></ruby></div>'
  )

  # (§2.4: Firefox. Chrome has the space between two annotations a base.)
  it_lays_out(
    'white space in a ruby',
    'between two annotations'       => 'a<ruby>漢字<rt>か</rt> <rt>じ</rt></ruby>b',
    'alone in a base'               => '<rb>a</rb><rb> </rb><rb>b</rb>',
    'a line feed with no annotation' => "<ruby style='white-space: pre'>a\nb</ruby>",
    'a tab before one, and after'   => '<div style="white-space: pre">あ&#9;<ruby>漢<rt>かんじか</rt></ruby>&#9;い</div>',
    'a tab the annotation goes over' => '<div style="white-space: pre; ruby-overhang: spaces">あ&#9;<ruby>漢<rt>かんじか</rt></ruby>い</div>'
  )

  it_lays_out(
    'a base and an annotation no transform moves',
    'their own' => '<style>ruby, rb, rt { transform: translateX(50px) }</style><ruby>a<rt>A</rt></ruby><ruby><rb>b</rb><rt>B</rt></ruby>'
  )
end
