# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The empty lines preserved newlines make in a page's own text, the first and the last included, take a caret
# (text_geometry.rs `block_blanks`), and a line-wise move goes on from where text of the other direction ends
# (`turned_edge`). Chrome 159 and Firefox 162, 2026-12-25, but where an example says otherwise.
RSpec.describe 'a caret by the lines of preserved text' do
  def session(body)
    page = "<!DOCTYPE html><meta charset=utf-8><style>* { margin: 0 } #q { font: 16px/20px monospace; padding: 4px; border: 1px solid; width: 300px }</style>#{body}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end
  # The caret's place, in characters from the start.
  def place(session)
    session.evaluate_script(<<~JS)
      (() => {
        const range = document.createRange(), selection = getSelection();
        range.selectNodeContents(q);
        range.setEnd(selection.focusNode, selection.focusOffset);
        return range.toString().length;
      })()
    JS
  end
  def pressed(session, lines)
    before, Capybara.w3c_click_offset = Capybara.w3c_click_offset, false
    Array.new(lines) {|line|
      session.find('#q').click(x: 60, y: 14 + 20 * line, offset: true)
      place(session)
    }
  ensure
    Capybara.w3c_click_offset = before
  end
  def moved(session, key, times)
    Array.new(times) {
      session.send_keys(key)
      place(session)
    }
  end

  # The places the presses of each line and an ArrowUp from the end come to.
  {
    'in a `<pre>`'                           => ["<pre id=q contenteditable>\n\nabc\ndef\n\n</pre>", [0, 4, 8, 9], [5, 1, 0]],
    "in an element in one"                   => ["<pre id=q contenteditable><code>\n\nabc\n\ndef\n\n</code></pre>", [0, 1, 5, 6, 10, 11], [7, 6, 2, 1, 0]],
    'between elements'                       => ["<pre id=q contenteditable><b>abc</b>\n\n<b>def</b>\n<b>\n</b>ghi</pre>", [3, 4, 8, 9, 13], [9, 8, 4, 3]],
    'before an element'                      => ["<pre id=q contenteditable>abc\n\n<b>x</b></pre>", [3, 4, 6], [4, 1]],
    'alone'                                  => ["<div id=q contenteditable style='white-space: pre-wrap'>\n\n\n</div>", [0, 1, 2], [1, 0]],
    'of white space'                         => ["<div id=q contenteditable style='white-space: pre-wrap'>abc\n   </div>", [3, 7], [3, 0]],
    'whose newlines alone are preserved'     => ["<div id=q contenteditable style='white-space: pre-line'>\nabc\n\ndef\n\n</div>", [0, 4, 5, 9, 10], [6, 5, 1, 0]],
    'beside wrapped ones'                    => ["<div id=q contenteditable style='white-space: pre-wrap; width: 100px'>\naaaa bbbb cccc\n\ndd</div>", nil, [16, 13, 3, 0]]
  }.each do |name, (body, by_press, by_key)|
    it "places it on the empty lines #{name}" do
      s = session(body)
      expect(pressed(s, by_press.size)).to eq(by_press) if by_press
      s.execute_script('q.focus(); getSelection().selectAllChildren(q); getSelection().collapseToEnd()')
      expect(moved(s, :up, by_key.size)).to eq(by_key)
    end
  end

  # (…as tall as its own text's line, whatever the lines beside it are)
  it 'places it on none but the empty lines beside a tall one' do
    s = session("<div id=q contenteditable style='white-space: pre-wrap'><span style='font-size: 32px; line-height: 40px'>Big title</span>\n\nbody text\nmore</div>")
    before, Capybara.w3c_click_offset = Capybara.w3c_click_offset, false
    expect([55, 75, 95].map {|y|
      s.find('#q').click(x: 200, y: y, offset: true)
      place(s)
    }).to eq([10, 20, 25])
  ensure
    Capybara.w3c_click_offset = before
  end

  # (…the indentation a template ends a paragraph with)
  it 'has none after the last newline where the spaces past it collapse' do
    s = session("<div id=q contenteditable><p style='white-space: pre-line'>\n    Hello there\n    </p><p>second</p></div>")
    s.execute_script("q.focus(); getSelection().collapse(q.querySelector('p').firstChild, 8)")
    s.send_keys :down
    expect(s.evaluate_script('getSelection().focusNode.data')).to eq('second')
  end

  it 'places it past the spaces of an element ending the last line' do
    s = session("<div id=q contenteditable style='white-space: pre-wrap'>abc\n<b>  </b></div>")
    expect(pressed(s, 2)).to eq([3, 6])
  end

  # (…the first key's: the caret moves on from a line's end it is drawn at — text alone on a line of the other direction at
  # the edge that line ends at, not beside its last character)
  it 'moves on from the end of text of the other direction at its line\'s end' do
    s = session("<textarea id=q dir=rtl rows=6>abc\n  \ndef\n   </textarea>")
    from = ->(offset, key) {
      s.execute_script("q.focus(); q.setSelectionRange(#{offset}, #{offset})")
      s.send_keys key
      s.evaluate_script('q.selectionStart')
    }
    expect([from.call(3, :down), from.call(10, :up), from.call(10, :down)]).to eq([6, 6, 14])
    s = session("<textarea id=q dir=rtl rows=6>abc \u05d0\u05d1\u05d2\n#{' ' * 14}</textarea>")
    expect(from.call(3, :down) - 8).to eq(3)
  end

  # (…whose boxes, taller than their lines, overlap those)
  it 'places it before the `<br>` of the empty line it is pressed on' do
    s = session("<div id=q contenteditable style='padding: 0; border: 0; line-height: 15px'>a<br><br><br><br>b</div>")
    offsets = s.evaluate_script('Array.from({length: 31}, (_, i) => document.caretPositionFromPoint(40, 1 + 2 * i).offset)')
    expect(offsets).to eq((0..30).map {|i| [1, 2, 3, 4, 1][(1 + 2 * i) / 15] })
  end

  # (…a text's glyphs, whose box is 22px tall, on a line shorter than that reach into the lines beside it)
  it 'places it on an empty line, but in the text beside it whose glyphs the press is on' do
    at = ->(style, body, x, y) {
      s = session("<div id=q contenteditable style='padding: 0; border: 0; white-space: pre-wrap; #{style}'>#{body}</div>")
      s.evaluate_script("(({ offsetNode, offset }) => [offsetNode.nodeName, offset])(document.caretPositionFromPoint(#{x}, #{y}))")
    }
    {
      '<br><br>' => ['DIV', 2],
      "\n\n"     => ['#text', 6]
    }.each do |breaks, line|
      text = "aa bb#{breaks}"
      expect([at.('', text, 22, 20), at.('', text, 120, 20)]).to eq([['#text', 2], line])
      expect(at.('line-height: 40px', text, 22, 40)).to eq(line)
      expect([at.('text-align: right', text, 150, 20), at.('padding-left: 120px', text, 100, 20)]).to eq([line, line])
    end
    expect(at.('text-align: center', "<p style='margin: 10px 0'>aa bb</p><p style='margin: 10px 0'><br></p>", 150, 35)).to eq(['P', 0])
    expect(at.('', "aa<br><small style='font-size: 12px; line-height: 1'><br><br></small>", 100, 22)).to eq(['SMALL', 0])
    expect(at.('', "aa<br><span style='line-height: 40px'>x<br><br></span>cc", 100, 45)).to eq(['#text', 1])
    expect(at.('', "aa<br><span style='position: relative; top: 4px'><br><br></span>cc", 100, 22)).to eq(['SPAN', 0])
  end

  it 'places it on an empty line beside the text of another cell, or a marker' do
    s = session('<div id=q contenteditable><table cellspacing=0><tr><td width=60>aa<br><br>bb<td>xx<br>yy<br>zz</table><ul><li>aa<li><br></ul></div>')
    seen = s.evaluate_script(<<~JS)
      [[document.querySelector('td'), 50, 30], [document.querySelectorAll('li')[1], 60, 10]].map(([el, x, y]) => {
        const { left, top } = el.getBoundingClientRect(), { offsetNode, offset } = document.caretPositionFromPoint(left + x, top + y);
        return [offsetNode.nodeName, offset];
      })
    JS
    expect(seen).to eq([['TD', 2], ['LI', 0]])
  end

  it 'places it in the text of its own box, not on an empty line of another level with that' do
    at = ->(body, *points) {
      s = session("<div id=q contenteditable style='padding: 0; border: 0'>#{body}</div>")
      points.map {|x, y| s.evaluate_script("(({ offsetNode, offset }) => [offsetNode.data, offset])(document.caretPositionFromPoint(#{x}, #{y}))") }
    }
    expect(at.("<div style='height: 0; overflow: hidden'><br><br><br></div>cc<br>dd", [110, 10], [110, 30])).to eq([['cc', 2], ['dd', 2]])
    expect(at.("<div style='float: right; width: 60px'><br><br></div>aa<br>bb", [230, 10], [230, 30])).to eq([['aa', 2], ['bb', 2]])
  end

  it 'places it by the line height of lines beside a block, and of a shadow tree\'s' do
    s = session("<div id=q contenteditable style='padding: 0; border: 0; line-height: 40px'>aa<br><br>bb<p>x</p></div>")
    offsets = ->(js) { s.evaluate_script("#{js}.map(({ offsetNode, offset }) => [offsetNode.nodeName, offset])") }
    expect(offsets.('[38, 42, 78, 82].map((y) => document.caretPositionFromPoint(110, y))')).to eq([['#text', 2], ['DIV', 2], ['DIV', 2], ['#text', 2]])
    s.execute_script("q.style.lineHeight = ''; q.removeAttribute('contenteditable'); q.attachShadow({mode: 'open'}).innerHTML = 'aa<br>bb<br><br>cc<br>'")
    expect(offsets.('[10, 30, 50].map((y) => document.caretPositionFromPoint(110, y, {shadowRoots: [q.shadowRoot]}))')).to eq([['#text', 2], ['#text', 2], ['#document-fragment', 4]])
  end

  # (…whose `<br>`s' boxes, a large font's on lines shorter than that, reach over the line before)
  it 'moves to the next line of a large font' do
    s = session("<div id=q contenteditable>aa<br><b style='font-size: 30px'><br><br></b>cc</div>")
    s.execute_script('q.focus(); getSelection().collapse(q.firstChild, 1)')
    places = Array.new(2) {
      s.send_keys(:down)
      s.evaluate_script('[getSelection().focusNode.nodeName, getSelection().focusOffset]')
    }
    expect(places).to eq([['B', 0], ['B', 1]])
  end

  # (…generated text ending the line: no place of it)
  it 'places it at the nearest character where generated text ends the line, or before its newline' do
    page = ->(line) { session("<style>i::after { content: 'Z' }</style><div id=q contenteditable dir=rtl style='white-space: pre-line'>#{line}</div>") }
    place = '(({ offsetNode, offset }) => [offsetNode.data, offset])(document.caretPositionFromPoint(8, 14))'
    expect(page.call("\u05d0\u05d1<i>abc</i>").evaluate_script(place)).to eq(['abc', 0])
    expect(page.call("abc<i></i>\ndef").evaluate_script(place)).to eq(["\ndef", 0])
  end

  it 'places it on the empty line of the float it is pressed in, or of the lines beside it' do
    s = session("<div id=q contenteditable style='white-space: pre-wrap'><span style='float: left; width: 50px'>ab\n\ncd</span>x\n\ny\n</div>")
    at = ->(x) { s.evaluate_script("(({ offsetNode, offset }) => [offsetNode.data, offset])(document.caretPositionFromPoint(#{x}, 34))") }
    expect([at.call(15), at.call(205)]).to eq([["ab\n\ncd", 3], ["x\n\ny\n", 2]])
  end

  it 'places it on the empty lines of the column it is pressed in' do
    s = session("<div id=q contenteditable style='white-space: pre-wrap; columns: 2; width: 400px'>a\n\nb\n\nc\n\nd\n</div>")
    at = ->(x, y) { s.evaluate_script("document.caretPositionFromPoint(#{x}, #{y}).offset") }
    expect([at.call(60, 34), at.call(300, 34), at.call(60, 74)]).to eq([2, 8, 5])
  end

  it "moves on from the end of right-to-left text on a left-to-right line at its right" do
    s = session("<textarea id=q rows=6>\u05d0\u05d1\u05d2 abc\n#{' ' * 14}</textarea>")
    s.execute_script('q.focus(); q.setSelectionRange(3, 3)')
    s.send_keys :down
    # (…Chrome's; Firefox a place to the right of it, 3: its Hebrew is wider)
    expect(s.evaluate_script('q.selectionStart') - 8).to eq(2)
  end
end
