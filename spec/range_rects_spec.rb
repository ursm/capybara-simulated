# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# A range's client rects (CSSOM View §6.1, text_geometry.rs `text_rects`, ranges.rs `range_rects`): a text node's part
# per line fragment, its font's content box tall, with the white space its line renders — one space of a collapsible
# run between two things on the line, every one of a preserved run, none at a line's start or end — and a place inside
# preserved white space a caret's rect of its own; the box of each element it selects whose parent it does not; all of
# it where the box's transforms put it. Every figure is Chrome's, to within half a pixel (its advances are in 1/64 px).
RSpec.describe 'range rects' do
  let(:html) {
    <<~HTML
      <!DOCTYPE html><body style="margin:0;font:16px monospace">
      <div id=ws>
      <div id=a style="width:60px">aaaa bbbb</div><div id=b>a    b</div><div id=c>x<span> lead</span></div><div id=d>end <span>s</span></div><div id=e>tail </div><div id=g>a <b>bold</b></div>
      </div>
      <p id=pre style="white-space:pre;margin:0">a    b</p>
      <div id=t style="transform:translate(50px,20px) scale(2);transform-origin:0 0;width:300px">hello world</div>
      <p id=p1 style="margin:0">abc</p><p id=p2 style="margin:0"><b>x</b>y</p>
    HTML
  }

  def near(got, want)
    got.size == want.size && got.zip(want).all? {|g, w| g.zip(w).all? {|a, b| (a - b).abs <= 0.5 } }
  end

  # Where the lines of the `.m`s of shapes start and how wide they are, each laid out in 300px of 16px/22px monospace.
  def expect_line_text(shapes)
    sections = shapes.keys.map {|body| "<section>#{body}</section>" }.join
    page = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } section { width: 300px; font: 16px/22px monospace; overflow: hidden }</style>#{sections}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('section')].map((s) => [...s.querySelectorAll('.m')].map((m) => {
        const range = document.createRange();
        range.selectNodeContents(m);
        return [...range.getClientRects()].map((r) => [r.x, r.width].map(Math.round));
      }))
    JS
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  it 'reports a text node per line fragment, with the white space its line renders, under its transforms' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    got = s.evaluate_script(<<~JS)
      (() => {
        const f = (r) => [r.x, r.y, r.width, r.height];
        const out = {};
        for (const id of 'abcdeg') {
          const w = document.createTreeWalker(document.getElementById(id), NodeFilter.SHOW_TEXT), list = [];
          for (let n = w.nextNode(); n; n = w.nextNode()) {
            const range = document.createRange();
            range.selectNodeContents(n);
            list.push([...range.getClientRects()].map(f));
          }
          out[id] = list;
        }
        const pre = document.getElementById('pre').firstChild;
        let r = document.createRange();
        r.setStart(pre, 2);
        out.preCaret = [...r.getClientRects()].map(f);
        r = document.createRange();
        r.setStart(pre, 1);
        r.setEnd(pre, 4);
        out.preRange = [...r.getClientRects()].map(f);
        r = document.createRange();
        r.selectNodeContents(document.getElementById('t').firstChild);
        out.transform = [...r.getClientRects()].map(f);
        const tb = document.getElementById('t').getBoundingClientRect();
        out.transformCaret = document.caretPositionFromPoint(tb.x + 2 * 9.6 * 3 + 2, tb.y + 10).offset;
        r = document.createRange();
        r.setStart(document.getElementById('p1').firstChild, 1);
        r.setEnd(document.getElementById('p2'), 1);
        out.endChildren = [...r.getClientRects()].map(f);
        return out;
      })()
    JS
    chrome = {
      'a' => [[[0, 0, 38.41, 22], [0, 22, 38.41, 22]]],
      'b' => [[[0, 44, 28.81, 22]]],
      'c' => [[[0, 66, 9.61, 22]], [[9.61, 66, 48.02, 22]]],
      'd' => [[[0, 88, 38.41, 22]], [[38.41, 88, 9.61, 22]]],
      'e' => [[[0, 110, 38.41, 22]]],
      'g' => [[[0, 132, 19.2, 22]], [[19.2, 132, 38.41, 22]]],
      'preCaret' => [[19.19, 154, 0, 22]],
      'preRange' => [[9.59, 154, 28.81, 22]],
      'transform' => [[50, 196, 211.22, 44]],
      'endChildren' => [[9.59, 198, 19.22, 22], [0, 220, 9.61, 22], [0, 220, 9.61, 22]]
    }
    chrome.each do |key, want|
      ok = key.size == 1 ? got[key].size == want.size && got[key].zip(want).all? {|g, w| near(g, w) } : near(got[key], want)
      expect(ok).to be(true), "#{key}: got #{got[key].inspect}, Chrome #{want.inspect}"
    end
    expect(got['transformCaret']).to eq(3)
  end

  # (…which contains its end node's children, not the node: DOM §5's "contained" asks for its end to be before the range's)
  it "leaves out the box of the element it ends in, at that one's end too" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><body style="margin:0"><p id=a>a</p><p id=b><i>b</i></p>']] })
    session.visit '/'
    wide = session.evaluate_script(<<~JS)
      [[document.body, 0, b, 1], [document.body, 0, document.body, 2]].map(([start, from, end, to]) => {
        const range = new Range();
        range.setStart(start, from);
        range.setEnd(end, to);
        return [...range.getClientRects()].filter(({ width }) => width === innerWidth).length;
      })
    JS
    expect(wide).to eq([1, 2])
  end

  # A `<br>` that ends a line with text on it is no empty line, whatever its box: that box is its font's, hung from the
  # line's baseline, and under a `line-height` other than the font's it starts nowhere near the line's top. A caret past
  # the end of such a line is in its text; one on a line the `<br>` alone makes is before it (Chrome).
  it 'puts a caret past a line a <br> ends in its text, and one on an empty line before the <br>' do
    body = <<~HTML
      <!DOCTYPE html><body style="margin:0"><div style="font:16px monospace;line-height:20px;width:100px">line1<br>line2</div><div style="font:16px monospace;line-height:20px;width:100px">a<br><br>b</div>
    HTML
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [body]] }) do |session|
      session.visit '/'
      session.evaluate_script('[[80, 10], [80, 30], [80, 50], [5, 70]].map(([x, y]) => { const c = document.caretPositionFromPoint(x, y); return [c.offsetNode.nodeName, c.offset]; })')
    end
    expect(got).to eq([['#text', 5], ['#text', 5], ['#text', 1], ['DIV', 2]])
  end

  # (…on a line of preserved spaces alone too, whose places are each past a space: the points Chrome 159's and Firefox
  # 162's, `[3, 4, 5, 6]` for each)
  it 'puts a caret between the spaces of a line that is nothing but preserved ones' do
    body = '<!DOCTYPE html><textarea id=t style="position:absolute;left:0;top:0;border:0;padding:0;font:16px/20px monospace;width:200px;height:200px"></textarea>'
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [body]] }) do |session|
      session.visit '/'
      textarea = session.find('#t')
      ["ab\n   ", "ab\n   \ncd"].map {|text|
        session.execute_script('t.value = arguments[0]', text)
        points = session.evaluate_script('[0, 8, 17, 60].map((x) => document.caretPositionFromPoint(x, 30).offset)')
        moves = [:home, :end].map {|key|
          session.execute_script('t.setSelectionRange(5, 5)')
          textarea.send_keys(key)
          session.evaluate_script('t.selectionStart')
        }
        [points, moves]
      }
    end
    expect(got).to eq([[[3, 4, 5, 6], [3, 6]]] * 2)
  end

  # (…from the right in a right-to-left one, on the lines before any text, and where the value has none: Chrome 159 and
  # Firefox 162 alike)
  it 'puts a caret on the lines of a textarea that hold no text, wherever they are' do
    body = '<!DOCTYPE html><textarea id=t style="position:absolute;left:0;top:0;border:0;padding:0;font:16px/20px monospace;width:200px;height:200px"></textarea>'
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [body]] }) do |session|
      session.visit '/'
      [["ab\n   ", 'rtl', 30], ["\n   \nab", 'ltr', 10], ["\n   \nab", 'ltr', 30], ["   \n  ", 'ltr', 10], ["   \n  ", 'ltr', 30]].map {|text, dir, y|
        session.execute_script('t.value = arguments[0]; t.dir = arguments[1]', text, dir)
        session.evaluate_script('[2, 12, 60, 180, 190, 198].map((x) => document.caretPositionFromPoint(x, arguments[0]).offset)', y)
      }
    end
    expect(got).to eq([[6, 6, 6, 5, 4, 3], [0] * 6, [1, 2, 4, 4, 4, 4], [0, 1, 3, 3, 3, 3], [4, 5, 6, 6, 6, 6]])
  end

  # (…aligned as its other lines are, and in the frame of a vertical one: Chrome 159 and Firefox 162 alike)
  it "puts a caret on a textarea's lines of spaces as they are aligned, and in a vertical one along it" do
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body style="margin:0"><textarea id=t></textarea>']] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS')
        [['text-align:right', 'ab\n   \ncd', [[165, 30], [181, 30], [198, 30]]], ['text-align:center', 'ab\n   \ncd', [[80, 30], [95, 30], [120, 30]]],
         ['writing-mode:vertical-rl', '\nab', [[5, 5], [100, 5], [150, 100], [190, 5]]]].map(([style, value, points]) => {
          t.style.cssText = 'display:block;border:0;padding:0;font:16px/20px monospace;width:200px;height:200px;' + style;
          t.value = value;
          return points.map(([x, y]) => document.caretPositionFromPoint(x, y).offset);
        })
      JS
    end
    expect(got).to eq([[3, 4, 6], [3, 4, 6], [3, 3, 3, 0]])
  end

  # (…the spaces of a `pre-line` line collapse, its place past them, and a placeholder's lines hold no place of the value:
  # Chrome 159 and Firefox 162 alike)
  it "puts a caret past a line's collapsed spaces, and none in a placeholder" do
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body style="margin:0;font:16px/20px monospace"><div id=e contenteditable style="white-space:pre-line;width:200px;height:100px"></div><textarea id=t placeholder="&#10;&#10;" style="display:block;border:0;padding:0;font:16px/20px monospace"></textarea>']] }) do |session|
      session.visit '/'
      session.execute_script("e.append('ab\\n  \\n\\ncd')")
      offset = ->(y) { session.evaluate_script('document.caretPositionFromPoint(9, arguments[0]).offset', y) }
      moves = [:up, :down].map {|key|
        session.execute_script('getSelection().collapse(e.firstChild, 5)')
        session.find('#e').send_keys(key)
        session.evaluate_script('getSelection().focusOffset')
      }
      [offset.(30), moves, offset.(125)]
    end
    expect(got).to eq([5, [0, 6], 0])
  end

  it 'finds the places of such a line in each of the text nodes its spaces are of' do
    body = '<!DOCTYPE html><div id=e contenteditable style="position:absolute;left:0;top:0;font:16px/20px monospace;white-space:pre-wrap"></div>'
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [body]] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS')
        (() => {
          const nodes = ['ab\n ', '  \ncd'].map((text) => e.appendChild(document.createTextNode(text)));
          const points = [0, 8, 11, 21].map((x) => { const p = document.caretPositionFromPoint(x, 30); return [nodes.indexOf(p.offsetNode), p.offset]; });
          const lefts = [[0, 3], [0, 4], [1, 1], [1, 2]].map(([n, at]) => { const r = document.createRange(); r.setStart(nodes[n], at); return Math.round(r.getBoundingClientRect().left / 9.6); });
          return [points, lefts];
        })()
      JS
    end
    expect(got).to eq([[[0, 3], [0, 4], [1, 0], [1, 1]], [0, 1, 2, 3]])
  end

  # White space with no text of its own node beside it — alone in an inline box, between two images — is where the line has it,
  # inside its box's margins whichever way the text runs; what only goes on from a space before it is there with no width, and
  # what the line took out whole has no rect. (The rect of its first character and the carets either side, `[x, width]`:
  # Chrome 159 and Firefox 162 alike, but for the Hebrew, two pixels wider in Firefox's monospace, and the last: Firefox has a rect
  # of no width.)
  it 'has the white space alone in its text node where the line has it' do
    image  = '<img width=10 height=10>'
    shapes = {
      ['ltr', 'a<b> </b>b']                                         => [[[10, 10]], [[10, 0]], [[19, 0]]],
      ['rtl', 'a<b> </b>b']                                         => [[[281, 10]], [[281, 0]], [[290, 0]]],
      ['ltr', 'א<b> </b>ב']                                         => [[[8, 10]], [[17, 0]], [[8, 0]]],
      ['rtl', 'א<b> </b>ב']                                         => [[[281, 10]], [[290, 0]], [[281, 0]]],
      ['ltr', "#{image} #{image}"]                                  => [[[10, 10]], [[10, 0]], [[20, 0]]],
      ['ltr', 'א<b style="margin:0 9px 0 4px"> </b>ב']              => [[[12, 10]], [[21, 0]], [[12, 0]]],
      ['rtl', 'א<b style="margin:0 9px 0 4px"> </b>ב']              => [[[272, 10]], [[281, 0]], [[272, 0]]],
      ['rtl', 'a<b style="white-space:pre">  </b>b']                => [[[271, 10]], [[271, 0]], [[281, 0]]],
      ['ltr', 'a <b> b</b>']                                        => [[[19, 0]], [[19, 0]], [[19, 0]]],
      ['ltr', 'a <b> </b>b']                                        => [[], [], []]
    }
    sections = shapes.keys.map {|dir, body| "<section dir=#{dir}>#{body}</section>" }.join
    page = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } section { width: 300px; font: 16px/22px monospace }</style>#{sections}"
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS')
        [...document.querySelectorAll('section')].map((s) => {
          const node = [...s.querySelectorAll('b'), s].flatMap((e) => [...e.childNodes]).find((n) => n.nodeType === 3 && n.data[0] === ' ');
          return [[0, 1], [0, 0], [1, 1]].map(([from, to]) => {
            const range = document.createRange();
            range.setStart(node, from);
            range.setEnd(node, to);
            return [...range.getClientRects()].map((r) => [r.x, r.width].map(Math.round));
          });
        })
      JS
    end
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # A tab is as wide as from the pen to its stop, whatever is before it, and what a line removes or ends at — the white space at its
  # start or its end, a second collapsed space, a newline — is there with no width: at the end of what is before it, or at the
  # start of what comes after it. (Each character's `[x, y, width]`, Chrome 159 and Firefox 162 alike.)
  it 'has a tab from the pen to its stop, and what a line removes or ends at with no width' do
    shapes = {
      ['ltr', 'pre', "a\tb"]          => [[[0, 0, 10]], [[10, 0, 67]], [[77, 0, 10]]],
      ['ltr', 'pre', "ab\t\tc"]       => [[[0, 0, 10]], [[10, 0, 10]], [[19, 0, 58]], [[77, 0, 77]], [[154, 0, 10]]],
      ['ltr', 'normal', ' a  b ']     => [[[0, 0, 0]], [[0, 0, 10]], [[10, 0, 10]], [[19, 0, 0]], [[19, 0, 10]], [[29, 0, 0]]],
      ['ltr', 'pre-line', "a\n\nb"]   => [[[0, 0, 10]], [[10, 0, 0]], [[0, 22, 0]], [[0, 44, 10]]],
      ['ltr', 'pre-line', "a \n b"]   => [[[0, 0, 10]], [[10, 0, 0]], [[10, 0, 0]], [[0, 22, 0]], [[0, 22, 10]]],
      ['ltr', 'pre', "\n\na"]         => [[[0, 0, 0]], [[0, 22, 0]], [[0, 44, 10]]]
    }
    sections = shapes.keys.map {|dir, white_space, text| "<section dir=#{dir} style=\"white-space:#{white_space}\">#{text}</section>" }.join
    page = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } section { width: 300px; font: 16px/22px monospace }</style>#{sections}"
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS')
        [...document.querySelectorAll('section')].map((s) => {
          const [node, top] = [s.firstChild, s.getBoundingClientRect().y];
          return [...node.data].map((_, at) => {
            const range = document.createRange();
            range.setStart(node, at);
            range.setEnd(node, at + 1);
            return [...range.getClientRects()].map((r) => [r.x, r.y - top, r.width].map(Math.round));
          });
        })
      JS
    end
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # …a newline after white space alone in its text too, which the line removes: where that white space went. (The `[x, y, width]` of
  # the newline, Chrome 159 and Firefox 162 alike.)
  it 'has the newline a line ends at after an element' do
    shapes = {
      "<img> \nb"                                        => [7, 0, 0],
      "a<img> \n"                                        => [17, 0, 0],
      "<b>a</b> \n<i> \n </i>b"                          => [10, 0, 0],
      "<span style=\"white-space:pre\">a </span> \n b"   => [19, 0, 0]
    }
    sections = shapes.keys.map {|body| "<section>#{body}</section>" }.join
    page = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } section { font: 16px/22px monospace; white-space: pre-line } img { width: 7px; height: 7px }</style>#{sections}"
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS')
        [...document.querySelectorAll('section')].map((s) => {
          const node = [...s.childNodes].find((n) => n.nodeType === 3 && n.data.includes('\n'));
          const range = document.createRange();
          range.setStart(node, 1);
          range.setEnd(node, 2);
          const r = range.getBoundingClientRect();
          return [r.x, r.y - s.getBoundingClientRect().y, r.width].map(Math.round);
        })
      JS
    end
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # A point on white space finds the text node it is in, and of the places in one spot — either side of white space collapsed
  # away or a zero-width space, the end of a text node and the start of the next — the one on the point's side.
  # (Chrome 159 and Firefox 162 alike, `[node, offset]` at each `x`.)
  it 'finds the place on the side of it the point is' do
    shapes = {
      [['a', '<b> </b>', 'b'], [12, 17]]    => [[1, 0], [1, 1]],
      [['a ', '<b> b</b>'], [12, 17, 21]]   => [[0, 1], [0, 2], [1, 1]],
      [['a ', '  b'], [15, 21]]             => [[0, 2], [1, 2]],
      [["a\u200Bb"], [5, 11]]               => [[0, 1], [0, 2]],
      [['ab', 'cd'], [15, 21]]              => [[0, 2], [1, 0]]
    }
    got = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body style="margin:0;font:16px/22px monospace"><div id=t>']] }) do |session|
      session.visit '/'
      session.evaluate_script(<<~'JS', shapes.keys)
        arguments[0].map(([parts, xs]) => {
          const nodes = parts.map((part) => {
            const node = document.createRange().createContextualFragment(part).firstChild;
            t.append(node);
            return node.firstChild ?? node;
          });
          const places = xs.map((x) => { const p = document.caretPositionFromPoint(x, 11); return [nodes.indexOf(p.offsetNode), p.offset]; });
          t.replaceChildren();
          return places;
        })
      JS
    end
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # The space a line starts with is no part of it — beside a float, after an indent, or inside the opening edge of an inline
  # box — where one after a letter is, whatever edge comes between. (Chrome and Firefox, `[x, width]`.)
  it 'leaves out the space a line starts with, wherever the line starts' do
    expect_line_text(
      '<div style="float:left;width:40px;height:30px"></div><p class="m" style="margin:0"> hello world</p>' =>
        [[[40, 106]]],
      '<div style="float:left;width:40px;height:30px"></div> <span class="m"> hello</span>' =>
        [[[40, 48]]],
      '<span class="m" style="padding:0 3px"> hello</span>' =>
        [[[3, 48]]],
      'a<span class="m" style="padding:0 3px"> hello</span>' =>
        [[[13, 58]]],
      '<div style="text-indent:20px"><b class="m"> hello</b></div>' =>
        [[[20, 48]]]
    )
  end
end
