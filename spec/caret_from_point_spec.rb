# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `document.caretPositionFromPoint()` where a point is on no line of the page's text, or on one that starts with what is no
# text of it, and `document.caretRangeFromPoint()`. Chrome 159's and Firefox 162's figures, 2026-12-27. The two part within a
# character: Chrome has the place before the first one whose middle the point is not past, Firefox before the one the point is
# in, so the points here are in a character's first half but where an example says otherwise.
RSpec.describe 'the caret position from a point' do
  svg = '<svg id=v width=200 height=100 style="display:block">'

  def session(body)
    page = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0;font:20px/20px 'Liberation Mono'}input,textarea{font:inherit;border:0;padding:0;margin:0;display:block}</style>#{body}
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  # The places at `points`, a text node by its data and an element by its name.
  def places(body, points)
    session(body).evaluate_script(<<~JS)
      #{points.to_json}.map((point) => {
        const { offsetNode, offset } = document.caretPositionFromPoint(...point);
        return [offsetNode.data ?? offsetNode.localName, offset];
      })
    JS
  end

  it 'is in the text of an SVG the point is on, or in the one nearest it' do
    {
      '<text x=10 y=20>abc</text>'                                           => {[12, 15] => ['abc', 0], [24, 15] => ['abc', 1], [100, 15] => ['abc', 3], [24, 60] => ['abc', 1]},
      '<text x=10 y=20 pointer-events=none>abc</text>'                       => {[12, 15] => ['abc', 0], [190, 90] => ['abc', 3]},
      '<text x=10 y=20>abc<tspan>de</tspan></text><text x=100 y=60>fgh</text>' => {[2, 40] => ['abc', 0], [180, 90] => ['fgh', 3], [114, 95] => ['fgh', 1]},
      '<text transform="translate(20,10) rotate(90)">abcd</text>'            => {[24, 12] => ['abcd', 0], [24, 95] => ['abcd', 4]},
      '<text x=10 y=20 textLength=100>abcd</text>'                           => {[12, 15] => ['abcd', 0], [36, 15] => ['abcd', 1], [100, 15] => ['abcd', 3]},
      '<svg x=50 y=20 width=100 height=50><text x=10 y=20>abc</text></svg>'  => {[5, 5] => ['abc', 0], [180, 90] => ['abc', 3]},
      '<foreignObject width=100 height=30><div>abc</div></foreignObject><text x=110 y=20>de</text>' => {[3, 10] => ['abc', 0], [180, 80] => ['de', 2]}
    }.each do |content, at|
      expect(at.keys.zip(places("#{svg}#{content}</svg>", at.keys)).to_h).to eq(at), content
    end

    expect(places("<div style='transform:translate(50px,20px) scale(2);transform-origin:0 0'>#{svg}<text x=10 y=20>abc</text></svg></div>", [[74, 50], [98, 50], [300, 60]])).to eq([['abc', 0], ['abc', 1], ['abc', 3]])
    expect(places("<div style='zoom:2'>#{svg}<text x=10 y=20>abc</text></svg></div>", [[24, 30], [50, 30], [300, 30]])).to eq([['abc', 0], ['abc', 1], ['abc', 3]])
  end

  it 'is at the start of a shape or an `<svg>` with no text, and before a `<use>`' do
    # (…at the end of an `<svg>` with a shape in Firefox)
    expect(places("#{svg}<rect width=20 height=20 /></svg>", [[12, 12], [100, 50]])).to eq([['rect', 0], ['svg', 0]])
    expect(places("#{svg}</svg>", [[5, 5]])).to eq([['svg', 0]])
    expect(places("#{svg}<text x=10 y=20>abc</text><circle cx=22 cy=15 r=10 /></svg>", [[22, 15]])).to eq([['circle', 0]])
    expect(places("#{svg}<defs><g id=q><rect width=50 height=50 /></g></defs><g><rect y=60 width=5 height=5 /><use href='#q'/></g></svg>", [[10, 10]])).to eq([['g', 1]])
  end

  it 'is at the start of a field that shows no value, whatever it shows' do
    fields = '<input placeholder=holder style="width:200px;height:20px"><textarea placeholder="hol der" style="width:200px;height:40px"></textarea><input type=number style="width:200px;height:20px">'
    expect(places(fields, [[60, 10], [150, 10], [30, 30], [150, 50], [150, 70]])).to eq([['input', 0], ['input', 0], ['textarea', 0], ['textarea', 0], ['input', 0]])
    expect(places('<input placeholder=holder value=abc style="width:200px;height:20px">', [[26, 10], [150, 10]])).to eq([['input', 2], ['input', 3]])  # (…1 in Firefox)
  end

  it 'is after the white space a line leaves out at the start of a text' do
    generated = ->(content) { "<style>#d{width:300px}#d::before{content:'#{content}'}</style><div id=d> abc</div>" }
    expect(places(generated.('x '), [[3, 10], [15, 10], [27, 10]])).to eq([[' abc', 1]] * 3)
    expect(places(generated.(' '), [[3, 10]])).to eq([[' abc', 1]])
    expect(places(generated.(' x'), [[3, 10], [15, 10]])).to eq([[' abc', 0]] * 2)
  end

  describe 'as a range' do
    # Of no spec: CSSOM View made `caretPositionFromPoint()` of it, and both engines have the two.
    it 'is collapsed there, and live' do
      s = session('<div id=d>abc</div>')
      expect(s.evaluate_script(<<~JS)).to eq([['Range', 'abc', 1, 'abc', 1], 0, 1, nil, nil, nil, 3])
        (() => {
          const range = document.caretRangeFromPoint(14, 5);
          const own = [range.constructor.name, range.startContainer.data, range.startOffset, range.endContainer.data, range.endOffset];
          // (…its coordinates `long`s, 0 where not given)
          const rest = [
            document.caretRangeFromPoint().startOffset,
            document.caretRangeFromPoint(2 ** 32 + 14, '5').startOffset,
            document.caretRangeFromPoint(-5, 5),
            document.caretRangeFromPoint(5, 99999),
            document.implementation.createHTMLDocument('').caretRangeFromPoint(0, 0)
          ];
          d.firstChild.insertData(0, 'zz');
          return [own, ...rest, range.startOffset];
        })()
      JS
    end

    it 'is out of a shadow tree, and at the start of a field' do
      body = <<~HTML
        <div><template shadowrootmode=open><p style="margin:0">def</p></template></div>
        <input value=abc style="width:200px;height:20px"><textarea style="width:200px;height:20px">abc</textarea>
        <canvas style="display:block;width:50px;height:20px">x</canvas>
        #{svg}<text x=10 y=20>abc</text></svg>
      HTML
      # (…Firefox's; Chrome has the place before the field in its parent)
      expect(session(body).evaluate_script(<<~JS)).to eq([['body', 0], ['input', 0], ['textarea', 0], ['canvas', 0], ['abc', 1]])
        [[14, 5], [26, 30], [26, 50], [5, 70], [24, 95]].map((point) => {
          const { startContainer, startOffset } = document.caretRangeFromPoint(...point);
          return [startContainer.data ?? startContainer.localName, startOffset];
        })
      JS
    end
  end
end
