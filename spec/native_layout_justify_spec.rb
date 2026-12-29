# frozen_string_literal: true
# Native layout — `text-align-last` and `text-justify` (CSS Text 3 §7), held to recorded goldens, with Chrome 159's and Firefox
# 162's figures where they differ:
#
# - A line no soft wrap ends is aligned by `text-align-last`: the last one, one before a forced break, and one before a block an
#   inline is broken by. Not the last of a column, which goes on in the next (Chrome; Firefox aligns that too).
# - A justified line has room at its spaces and beside each ideograph, kana and symbol (Chrome; Firefox in Chinese and Japanese
#   alone), all of them characters under `inter-character`, and each character's room is after it (Chrome; Firefox has half of it
#   before each). The spaces a preserved line ends in have none (Chrome).
# - `text-justify` is the text's own: a `none` in a justified line has none in it.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

RSpec.describe 'native layout justification' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 20px/24px "Noto Sans CJK JP" } body > div { width: 120px; font-family: Arial } i { display: inline-block; width: 10px; height: 10px }</style></head><body>#{body}</body></html>)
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

  last      = ->(align, body, css = '') { %(<div style="text-align-last: #{align}; #{css}">#{body}</div>) }
  justified = ->(body, css = '') { last.('justify', body, css) }

  it_lays_out(
    'the last line',
    'centred'                       => last.('center', 'aaa bbb ccc ddd'),
    'at the end'                    => last.('end', 'aaa bbb ccc ddd'),
    'at the start, the others not'  => last.('start', 'aaa bbb ccc ddd', 'text-align: right'),
    'justified, the others not'     => justified.('aaa bbb ccc ddd', 'text-align: right'),
    'of a justified block'          => '<div style="text-align: justify">aaa bbb ccc ddd</div>',
    'centred, of a justified block' => last.('center', 'aaa bbb ccc ddd', 'text-align: justify'),
    'one word, justified'           => justified.('aaa'),
    'too long'                      => justified.('aaa bbb ccc', 'width: 40px; white-space: nowrap'),
    'of a right-to-left block'      => '<div dir="rtl" style="text-align-last: start">אב גד הו זח טי</div>',
    'left, of one'                  => '<div dir="rtl" style="text-align-last: left">אב גד הו זח טי</div>',
    'justified, of one'             => '<div dir="rtl" style="text-align-last: justify">אב גד <b>הו</b></div>',
    'of two directions'             => justified.('aa אב גד b'),
    'inherited'                     => last.('right', '<p style="margin: 0">aaa bbb ccc</p>'),
    'with an indent'                => last.('center', 'aaa bb', 'text-indent: 20px'),
    'beside a float'                => last.('right', '<i style="float: right; width: 30px"></i>aaa'),
    'of a vertical block'           => last.('right', 'aaa bbb ccc', 'writing-mode: vertical-rl; height: 90px'),
    'justified, of a vertical one'  => justified.('aaa <b>bbb</b>', 'writing-mode: vertical-rl; height: 90px'),
    'of columns'                    => last.('right', 'aaa bbb ccc ddd eee fff', 'width: 200px; columns: 2; column-gap: 10px'),
    'of a button'                   => '<button style="width: 120px; padding: 0; border: 0; font: inherit; text-align-last: right">abc</button>',
    'of a cell'                     => '<table style="width: 200px; text-align-last: right" cellspacing="0" cellpadding="0"><tr><td>aaa<td>bb</table>',
    'with an out-of-flow box'       => last.('right', '<i style="position: absolute"></i>', 'position: relative; height: 24px')
  )

  it_lays_out(
    'a line before a break',
    '`<br>`'            => last.('right', 'aaa bbb ccc ddd<br>ee ff<br><br>g', 'text-align: justify'),
    'justified'         => justified.('aa bb<br>ee ff gg<br>g'),
    'a preserved one'   => justified.("aa bb\nee ff gg\ng", 'white-space: pre'),
    'after spaces'      => justified.("aa  bb\nee ff gg  \ng", 'white-space: pre-wrap'),
    'a block in inline' => last.('right', '<span>aaa bbb ccc<p style="margin: 0">x</p>ddd</span>')
  )

  it_lays_out(
    'the room of a justified line',
    'at spaces'                   => justified.('aa <b>bb </b> cc'),
    'at no-break ones'            => justified.('aa&nbsp;bb <b>cc</b>'),
    'beside boxes'                => justified.('aa<i></i>b <i></i><i></i> <b>c</b>'),
    'beside ideographs'           => justified.('<b>漢</b><b>字</b><b>か</b>'),
    'in Japanese'                 => '<div lang="ja" style="text-align: justify; width: 130px">漢字<b>か</b>な漢字かな漢字</div>',
    'beside other letters'        => justified.('<b>ab</b><b>漢</b><b>cd</b>'),
    'beside a space'              => justified.('<b>漢</b> <b>字</b> ab'),
    'none beside hangul'          => justified.('<b>한</b><b>국</b> 어'),
    'at an ideographic space'     => justified.('<b>a</b>　<b>b</b>'),
    'at a no-break space at the end' => justified.('<b>漢</b><b>字</b>&nbsp;'),
    'before a ruby'               => justified.('漢<b>def</b><ruby>漢<rt>か</rt></ruby>', 'width: 300px'),
    'before one, right to left'   => justified.('漢<b>אב</b><ruby>漢<rt>か</rt></ruby>', 'width: 300px; direction: rtl'),
    'beside symbols'              => justified.('<b>a</b><b>⚓</b><b>b</b>')
  )

  it_lays_out(
    'by text-justify',
    'none'                        => '<div style="text-align: justify; text-justify: none">aaa bbb cc ddd eee</div>',
    'inter-word'                  => justified.('<b>漢</b><b>字</b> <b>ab</b>', 'text-justify: inter-word'),
    'inter-character'             => justified.('<b>a</b><b>b</b> <b>cd</b>', 'text-justify: inter-character'),
    'distribute'                  => justified.('<b>a</b><b>b</b> <b>cd</b>', 'text-justify: distribute'),
    'inter-character, of boxes'   => justified.('<b>a</b><i></i><b>b</b> <i></i> <b>c</b>', 'text-justify: inter-character'),
    'inter-character, of Arabic'  => justified.('<b>a</b> <b>ﻡ</b> <b>b</b>', 'text-justify: inter-character'),
    'inter-character, of accents' => justified.('<b>e&#x301;</b><b>x</b><b>a</b>', 'text-justify: inter-character'),
    'inter-character, reversed'   => '<div dir="rtl" style="text-align-last: justify; text-justify: inter-character"><b>של</b> <b>אב</b> <b>cd</b></div>',
    'inter-character, of jamo'    => justified.('<b>&#x1112;&#x1161;&#x11AB;</b><b>a</b>', 'text-justify: inter-character'),
    'none in a part'              => justified.('<b>a</b><span style="text-justify: none">b c</span><b>d</b>', 'text-justify: inter-character'),
    'characters in a part'        => justified.('a b<span style="text-justify: inter-character">c<b>d</b></span>e', 'text-justify: inter-word')
  )

  # Each character's place and width, of the text nodes of `line`.
  def places(line)
    session = simulated_session(page(line))
    session.visit '/'
    session.evaluate_script(<<~JS)
      (() => {
        const texts = document.createTreeWalker(document.querySelector('div'), NodeFilter.SHOW_TEXT);
        const places = [];
        while (texts.nextNode()) {
          for (let at = 0; at < texts.currentNode.length; at++) {
            const range = document.createRange();
            range.setStart(texts.currentNode, at);
            range.setEnd(texts.currentNode, at + 1);
            const { x, width } = range.getBoundingClientRect();
            places.push([x, width].map(Math.round));
          }
        }
        return places;
      })()
    JS
  end

  # (Chrome's; the last letters where Firefox has them too.)
  it 'has a gap in the text it is in, wherever a margin takes what is after it' do
    line = '<div style="width: 300px; text-align-last: justify; text-justify: %s">%s</div>'
    expect(places(format(line, 'auto', 'aa <b style="font-weight: normal; margin-left: -30px">漢字</b> bb')).first(2)).to eq([[0, 11], [11, 11]])
    expect(places(format(line, 'inter-character', 'ab&nbsp;'))).to match([[0, 147], [147, 147], [294, 6]])
  end

  # (Chrome and Firefox)
  it 'has none on a line of preserved white space alone' do
    expect(places('<div style="width: 200px; text-align-last: justify; white-space: break-spaces"> </div>')).to eq([[0, 6]])
  end

  # (Chrome and Firefox: `語` ends flush with the line's edge.)
  it 'has none before a ZERO WIDTH SPACE its line ends in' do
    line = '<div style="width: 60px; font: 16px/24px Noto Sans CJK JP; text-align: justify">日本 語&#8203;漢字かなカナ</div>'
    expect(places(line)[3]).to eq([44, 16])
  end

  # (Each character's place and width; Chrome's, within a pixel, whose spaces go on after the room of the character before them.)
  it "has each character's room after it" do
    line = '<div style="width: 200px; font-family: Noto Sans CJK JP; text-align-last: justify; text-justify: inter-character">aaa bbb cc</div>'
    expect(places(line)).to eq([[0, 22], [22, 22], [45, 22], [67, 16], [83, 23], [106, 23], [130, 23], [153, 16], [169, 21], [190, 10]])
  end
end
