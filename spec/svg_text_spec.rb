require 'capybara/simulated'
require_relative 'support/session_teardown'

# The characters of an SVG text (svg_text.rs, SVG 2 §11.10.3): each where it starts and ends, its cell, its angle, the one at a
# point, and the selection of a run of them. What Chrome 159 and Firefox 162 both answer, to the tenth that their shaping
# adds; an element that renders none answers an IndexSizeError for any (Chrome's and SVG 2's, where Firefox has an
# InvalidStateError) and a length of 0.
RSpec.describe 'SVG text characters' do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><style>text { font: 20px 'Liberation Sans' }</style><body style="margin: 0"><svg width="600" height="600">
      <text id="b" x="10" y="60">ab<tspan id="b2" dx="5 3" dy="2" rotate="30">cde</tspan>f</text>
      <text id="c" x="10 50 90" y="100" text-anchor="middle">abcd</text>
      <text id="d" x="100" y="140" direction="rtl">אבג ab</text>
      <text id="e" x="10" y="180">a😀b&#x301;c</text>
      <text id="l" x="10" y="380">
        a<a id="l2">bc</a>  d</text>
      <text id="m" x="10 100 200" y="420" rotate="0 45 90">e&#x301;ab</text>
      <text id="o" x="10" y="450">🇯🇵🇫🇷 กำx</text>
      <text id="n" x="10" y="480" dominant-baseline="hanging">a<tspan baseline-shift="super">b</tspan></text>
      <text id="p" y="510" dx="0 20 0" dy="0 5 0">e&#x301;x<tspan>y</tspan></text>
      <text id="q" x="10 40 70 100" y="540">👍🏽xyz</text>
      <text id="r" x="0 0 100" dx="0 20 0" y="570">e&#x301;xy</text>
      <text id="s" y="590">a&#xe33;</text><rect><text id="t" y="590">abc</text></rect>
      <text id="h" x="10" y="290" style="display: none">abcd</text>
      <defs><text id="i" x="10" y="290">abcd</text></defs>
      </svg><script>
        const find = (id) => document.getElementById(id);
        const name = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
        const round = (n) => +n.toFixed(1);
        const all = (id, of) => Array.from({length: find(id).getNumberOfChars()}, (_, i) => of(find(id), i));
        const starts = (id) => all(id, (t, i) => round(t.getStartPositionOfChar(i).x));
        const ends = (id) => all(id, (t, i) => round(t.getEndPositionOfChar(i).x));
        const cells = (id) => all(id, (t, i) => (({x, y, width, height}) => [x, y, width, height].map(round))(t.getExtentOfChar(i)));
        const point = (x, y) => Object.assign(document.querySelector('svg').createSVGPoint(), {x, y});
      </script>
    HTML
  }

  before do
    session.visit '/'
  end

  def js(body)
    session.evaluate_script("(() => { #{body} })()")
  end

  it 'places each character, moved, turned and anchored' do
    expect(js("return [starts('b'), ends('b'), cells('b')[2], all('b', (t, i) => t.getRotationOfChar(i)), starts('c')]")).to eq([
      [10, 21.1, 37.2, 50.2, 61.4, 72.5], [21.1, 32.2, 45.9, 59.9, 71, 78], [35.2, 46.4, 19.7, 24.1], [0, 0, 30, 30, 30, 0], [4.4, 44.4, 79.4, 89.4]
    ])
    expect(js("return [starts('b2'), find('b2').getEndPositionOfChar(0).y, find('b2').getExtentOfChar(0) instanceof SVGRect, find('b2').getStartPositionOfChar(0) instanceof SVGPoint].flat().map((v) => typeof v === 'number' ? round(v) : v)")).to eq([37.2, 50.2, 61.4, 67, true, true])
  end

  it 'reads a right-to-left character from the right, and a cluster as one' do
    expect(js("return [starts('d'), ends('d'), starts('e'), ends('e')]")).to eq([
      [100, 87.4, 75.5, 67, 39.2, 50.3], [87.4, 75.5, 67, 61.5, 50.3, 61.5], [10, 21.1, 21.1, 46, 46, 57.1], [21.1, 46, 46, 57.1, 57.1, 67.1]
    ])
  end

  # (…a mark where its base is, whatever is said of it; a flag's two letters, and a Thai letter with its vowel)
  it 'draws the characters of a cluster in one place' do
    expect(js("return [starts('m'), all('m', (t, i) => t.getRotationOfChar(i)), find('m').getCharNumAtPosition(point(15, 415))]")).to eq([[10, 10, 200, 211.1], [0, 0, 90, 90], 0])
    expect(js("return ((x) => [new Set(x.slice(0, 4)).size, new Set(x.slice(4, 8)).size, x[9] === x[10], x[10] < x[11]])(starts('o'))")).to eq([1, 1, true, true])
  end

  # (…a list's places are characters', as the text and Chrome have it, where Firefox numbers UTF-16 units; of a mark's own `x`
  # and `y` nothing, but its `dx` and `dy` move what follows, up to an `x` or a `y` — the text's and Firefox's)
  it 'moves what follows a cluster by what its characters are moved by' do
    expect(js("return all('p', (t, i) => { const {x, y} = t.getStartPositionOfChar(i); return [x, y].map(round); })")).to eq([[0, 510], [0, 510], [31.1, 515], [41.1, 515]])
    expect(js("return [starts('q'), find('q').getStartPositionOfChar(6).y, starts('r'), starts('s'), find('t').getNumberOfChars()]")).to eq([[10, 10, 10, 10, 70, 100, 110], 540, [0, 0, 100, 110], [0, 11.1], 0])
  end

  it 'has a character start on the baseline it is aligned by, and its cell where it is drawn' do
    expect(js("return all('n', (t, i) => [t.getStartPositionOfChar(i).y, t.getEndPositionOfChar(i).y, t.getExtentOfChar(i).y].map(round))")).to eq([[480, 480, 476.4], [469, 469, 465.4]])
  end

  it 'measures a run of characters, those there are' do
    expect(js("return [[0, 1], [1, 2], [0, 100], [1, 0], [5, 1]].map(([at, count]) => round(find('b').getSubStringLength(at, count)))")).to eq([11.1, 21.1, 60, 0, 5.6])
    expect(js("return [[1, 1], [2, 1], [3, 1], [1, 2]].map(([at, count]) => round(find('e').getSubStringLength(at, count)))")).to eq([24.9, 0, 11.1, 24.9])
  end

  it 'finds the character at a point' do
    expect(js(<<~JS)).to eq([0, 1, 2, 5, -1, -1, 0, 0, 3, 0, 1])
      const at = (id, x, y) => find(id).getCharNumAtPosition(point(x, y));
      return [at('b', 12, 55), at('b', 25, 45), at('b', 41, 56), at('b', 74, 55), at('b', 34, 55), at('b', 12, 90),
              at('b2', 41, 56), at('d', 95, 135), at('d', 64, 135), find('b').getCharNumAtPosition({x: 12, y: 55}), at('e', 40, 175)];
    JS
  end

  it 'selects a run of characters by where they are written' do
    expect(js(<<~JS)).to eq([['bc', 1, 1, 1], ['abc d', 3, 3, 1], ['', 1, 1, 1], ['a', 3, 4, 1]])
      return [['b', 1, 2], ['l', 0, 99], ['l', 2, 0], ['l', 0, 1]].map(([id, at, count]) => {
        find(id).selectSubString(at, count);
        const s = getSelection();
        return [s.toString().replace(/\s+/g, ' '), s.anchorOffset, s.focusOffset, s.rangeCount];
      });
    JS
  end

  it 'has none of a number past the last, nor any of a text not rendered' do
    members = %w[getStartPositionOfChar getEndPositionOfChar getExtentOfChar getRotationOfChar getSubStringLength selectSubString]
    expect(js("return #{members.to_json}.map((m) => [name(() => find('b')[m](6, 1)), name(() => find('b')[m](-1, 1)), name(() => find('h')[m](0, 1)), name(() => find('b')[m]())])")).to all(eq(%w[IndexSizeError IndexSizeError IndexSizeError TypeError]))
    expect(js("return ['h', 'i'].map((id) => [find(id).getNumberOfChars(), round(find(id).getComputedTextLength()), find(id).getCharNumAtPosition(point(12, 285))])")).to eq([[0, 0, -1], [4, 43.4, 0]])
  end
end
