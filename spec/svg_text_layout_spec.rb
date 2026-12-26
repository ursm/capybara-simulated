require 'capybara/simulated'
require_relative 'support/session_teardown'

# Where the characters of an SVG text are set (svg_text_layout.rs, SVG 2 §11.5): the white space it keeps, its `textLength`, a
# `<textPath>`, a vertical line. Each figure is what Chrome 159 and Firefox 162 both answer, to the tenth their rounding of an
# advance adds; where they part, the one named by the case, whose answer is SVG 2's.
RSpec.describe 'SVG text layout' do
  let(:defs) {
    <<~HTML
      <defs>
        <path id="line" d="M10 10H110"/><path id="corner" d="M10 10H40V60"/><path id="units" d="M10 10H110" pathLength="200"/>
        <path id="moved" d="M10 10H110" transform="translate(5 5)"/><path id="short" d="M10 10H50"/><circle id="circle" cx="50" cy="50" r="40"/>
      </defs>
    HTML
  }

  def page(markup)
    html = %(<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0 } text { font: 20px 'Liberation Sans' }</style><svg width="300" height="300">#{defs}#{markup}</svg>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session
  end

  # Where each of the characters of the text `t` starts, the angle they are turned by, and how far they advance.
  def laid_out(session)
    session.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), at = Array.from({length: t.getNumberOfChars()}, (_, i) => i);
        return [at.map((i) => (({x, y}) => [x, y])(t.getStartPositionOfChar(i))), at.map((i) => Math.round(t.getRotationOfChar(i))), t.getComputedTextLength()];
      })()
    JS
  end

  def near(figures)
    figures.is_a?(Array) ? figures.map {|figure| near(figure) } : a_value_within(0.06).of(figures)
  end

  # {what: [markup, starts, advance, angles]}
  {
    'keeps the white space of an `xml:space="preserve"`, each a space' =>
      [%(<text id="t" xml:space="preserve">  a\t\nb</text>), [[0, 0], [5.56, 0], [11.12, 0], [22.25, 0], [27.8, 0], [33.36, 0]], 44.48],
    # (…Firefox, SVG 2's sheet; Chrome reads the attribute of the text alone)
    'keeps it where what the text is in has the attribute' =>
      [%(<g xml:space="preserve"><text id="t"> a</text></g>), [[0, 0], [5.56, 0]], 16.68],
    'collapses it where its `white-space` says so' =>
      [%(<text id="t" xml:space="preserve" style="white-space: normal">  a</text>), [[0, 0]], 11.12],
    # (…Firefox, SVG 2 §11.6; Chrome has a space for the line feed. A line of Firefox's is 24 tall, one here 23, Chrome's)
    'breaks its lines where its `white-space` keeps them, each anchored' =>
      [%(<text id="t" x="50" text-anchor="middle" style="white-space: pre">ab\ncd e</text>), [[38.88, 0], [50, 0], [61.12, 0], [31.1, 23], [41.1, 23], [52.22, 23], [57.78, 23]], 60.05],
    # (…SVG 2's: Firefox has no `textLength` of a `<tspan>`, Chrome no lines)
    'starts a line where it does whatever `textLength` the one before has' =>
      [%(<text id="t" style="white-space: pre"><tspan textLength="60">ab</tspan>c\nd</text>), [[0, 0], [48.88, 0], [60, 0], [70, 0], [0, 23]], 43.37],
    'transforms its letters' =>
      [%(<text id="t" style="text-transform: uppercase">ab</text>), [[0, 0], [13.34, 0]], 26.68],
    'overrides its direction' =>
      [%(<text id="t" style="unicode-bidi: bidi-override; direction: rtl" text-anchor="end">abc</text>), [[32.25, 0], [21.12, 0], [10, 0]], 32.25],
    'isolates a part of it' =>
      [%(<text id="t">a<tspan style="unicode-bidi: isolate; direction: rtl">b!</tspan>c</text>), [[0, 0], [16.68, 0], [16.68, 0], [27.8, 0]], 37.8],
    # (…Firefox, SVG 2 §11.5: neither is addressable; Chrome numbers them)
    'numbers no soft hyphen and no bidi control' =>
      [%(<text id="t">a&#xad;b&#x200e;c</text>), [[0, 0], [11.12, 0], [22.25, 0]], 32.25],
    'has none of what is in an element that is no text\'s' =>
      [%(<text id="t">a<g><text>b</text></g><rect>c</rect><foo>d</foo>e</text>), [[0, 0], [11.12, 0]], 22.25],

    'spreads its characters over its `textLength`' =>
      [%(<text id="t" textLength="100">abcd</text>), [[0, 0], [30, 0], [60, 0], [88.88, 0]], 43.37],
    'draws them together to it' =>
      [%(<text id="t" textLength="30">abcd</text>), [[0, 0], [6.67, 0], [13.33, 0], [18.88, 0]], 43.37],
    'stretches their glyphs to it' =>
      [%(<text id="t" textLength="100" lengthAdjust="spacingAndGlyphs">abcd</text>), [[0, 0], [25.65, 0], [51.29, 0], [74.35, 0]], 100],
    'anchors them so spread' =>
      [%(<text id="t" textLength="100" text-anchor="middle" x="60">ab</text>), [[10, 0], [98.88, 0]], 22.25],
    'does nothing for one character' =>
      [%(<text id="t" textLength="100">a</text>), [[0, 0]], 11.12],
    'does nothing for a negative one' =>
      [%(<text id="t" textLength="-1">ab</text>), [[0, 0], [11.12, 0]], 22.25],
    'does nothing for a link\'s' =>
      [%(<text id="t">ab<a textLength="60">cd</a>e</text>), [[0, 0], [11.12, 0], [22.25, 0], [32.25, 0], [43.37, 0]], 54.49],
    # (…SVG 2 §11.5; Chrome moves what follows it twice as far, Firefox has none of it)
    'spreads a `<tspan>`\'s, and moves what follows it' =>
      [%(<text id="t">ab<tspan textLength="60">cd</tspan>e</text>), [[0, 0], [11.12, 0], [22.25, 0], [71.12, 0], [82.25, 0]], 54.49],
    # (…Chrome; Firefox spreads them in the order they are read, over each other)
    'spreads right-to-left ones' =>
      [%(<text id="t" textLength="100">אבג</text>), [[100, 0], [53.93, 0], [8.46, 0]], 32.98],

    'goes along a path, round its corner' =>
      [%(<text id="t"><textPath href="#corner">abc def</textPath></text>), [[10, 10], [21.12, 10], [32.25, 10], [40, 12.25], [40, 17.8], [40, 28.93], [40, 40.05]], 65.61, [0, 0, 0, 90, 90, 90, 90]],
    'starts a part of the path along' =>
      [%(<text id="t"><textPath href="#line" startOffset="25%">ab</textPath></text>), [[35, 10], [46.12, 10]], 22.25],
    'starts so many of the path\'s own units along' =>
      [%(<text id="t"><textPath href="#units" startOffset="50">ab</textPath></text>), [[35, 10], [46.12, 10]], 22.25],
    'goes along a path where its own transform moves it' =>
      [%(<text id="t"><textPath href="#moved">ab</textPath></text>), [[15, 15], [26.12, 15]], 22.25],
    'goes along its own path before another\'s' =>
      [%(<text id="t"><textPath path="M10 30H90" href="#corner">ab</textPath></text>), [[10, 30], [21.12, 30]], 22.25],
    'goes along its reference where its own path is empty' =>
      [%(<text id="t"><textPath path="" href="#line">ab</textPath></text>), [[10, 10], [21.12, 10]], 22.25],
    'is anchored on the path' =>
      [%(<text id="t" text-anchor="middle"><textPath href="#line" startOffset="50%">abc</textPath></text>), [[43.88, 10], [55, 10], [66.12, 10]], 32.25],
    'is moved along the path and off it' =>
      [%(<text id="t"><textPath href="#line">a<tspan dx="5" dy="4">b</tspan>c</textPath></text>), [[10, 10], [26.12, 14], [37.25, 14]], 32.25],
    # (…Chrome, SVG 2 §11.8.3; Firefox puts it 7 off the path)
    'takes an `x` for a place on the path, and no `y`' =>
      [%(<text id="t" y="30"><textPath href="#line">a<tspan x="40" y="7">b</tspan>c</textPath></text>), [[10, 10], [50, 10], [61.12, 10]], 32.25],
    # (…Firefox, whose characters turn about where they start; Chrome's about their middles)
    'is turned on the path' =>
      [%(<text id="t"><textPath href="#line"><tspan rotate="30">ab</tspan></textPath></text>), [[10, 10], [21.12, 10]], 22.25, [30, 30]],
    'goes back along the path\'s right side' =>
      [%(<text id="t"><textPath href="#line" side="right">abc</textPath></text>), [[110, 10], [98.88, 10], [87.75, 10]], 32.25, [180, 180, 180]],
    # (…Firefox, SVG 2 §11.8.1; Chrome takes no shape but a `<path>`)
    'goes round a circle' =>
      [%(<text id="t"><textPath href="#circle">abc</textPath></text>), [[90.38, 50.03], [88.81, 61.11], [84.23, 71.31]], 32.25, [98, 114, 129]],
    # (…Chrome, SVG 2 §11.8.3; Firefox goes on from where the path's text ends, on the line)
    'goes on from the end of the path, up to a place of its own' =>
      [%(<text id="t" y="30">x<textPath href="#line">ab</textPath>cd<tspan x="5">e</tspan></text>), [[0, 30], [10, 10], [21.12, 10], [110, 10], [120, 10], [5, 0]], 64.49],
    # (…Firefox, SVG 2 §11.8.3: what is off the path is not rendered, so it advances nothing)
    'renders none of what is past the end of the path' =>
      [%(<text id="t"><textPath href="#short">abcdef</textPath></text>), [[10, 10], [21.12, 10], [32.25, 10], [42.25, 10], [44.44, 10], [47.22, 10]], 43.37],
    'renders none on a path that is none' =>
      [%(<text id="t"><textPath href="#no">ab</textPath></text>), [[0, 0], [11.12, 0]], 0],
    'has no `<textPath>` in a `<tspan>`' =>
      [%(<text id="t">a<tspan><textPath href="#line">bc</textPath></tspan>d</text>), [[0, 0], [11.12, 0]], 22.25],

    'goes down a vertical line, its letters on their side' =>
      [%(<text id="t" x="30" y="20" style="writing-mode: vertical-rl" text-anchor="middle" dx="5">abc</text>), [[35, 3.88], [35, 15], [35, 26.12]], 32.25, [90, 90, 90]],
    'has an ideograph upright in a vertical line' =>
      [%(<text id="t" style="writing-mode: vertical-rl">あa</text>), [[0, 0], [0, 20]], 31.12, [0, 90]],
    # (…Firefox; an upright letter of Chrome's is as tall as its line, 22)
    'has every letter upright where its `text-orientation` says so' =>
      [%(<text id="t" style="writing-mode: vertical-rl; text-orientation: upright">ab</text>), [[0, 0], [0, 20]], 40, [0, 0]],
    # (…Chrome; Firefox starts it at the end)
    'goes up a sideways line' =>
      [%(<text id="t" y="100" style="writing-mode: sideways-lr">ab</text>), [[0, 100], [0, 88.88]], 22.25, [-90, -90]]
  }.each do |what, (markup, starts, advance, angles)|
    it what do
      expect(laid_out(page(markup))).to match([near(starts), angles || [0] * starts.size, near(advance)])
    end
  end

  def box(session, id)
    session.evaluate_script("(({x, y, width, height}) => [x, y, width, height])(document.getElementById('#{id}').getBBox())")
  end

  # (…a line's box of Firefox's a pixel higher and two taller; a part's client rect in both by where it is)
  it 'has its bounding box where its characters are, and is hit there' do
    session = page(<<~HTML)
      <text id="t"><textPath id="p" href="#corner">abc def</textPath></text>
      <text id="v" x="150" y="100" style="writing-mode: vertical-rl">abc</text>
      <text id="g" y="200" textLength="100" lengthAdjust="spacingAndGlyphs">ab<tspan id="s">cd</tspan></text>
      <text id="n"><textPath href="#no">ab</textPath></text>
    HTML
    expect(box(session, 't')).to match(near([10, -8, 48, 53.61]))
    expect(box(session, 'v')).to match(near([139, 100, 22, 32.25]))
    expect(box(session, 's')).to match(near([51.29, 182, 48.71, 22]))
    expect(box(session, 'n')).to eq([0, 0, 0, 0])
    hit = ->(x, y) { session.evaluate_script("document.elementFromPoint(#{x}, #{y}).id") }
    expect([hit.(45, 45), hit.(20, 45), hit.(150, 120), hit.(95, 195), hit.(170, 110)]).to eq(['p', '', 'v', 's', ''])
    expect(session.evaluate_script("(({x, y, width, height}) => [x, y, width, height])(document.getElementById('p').getBoundingClientRect())")).to match(near([10, -8, 48, 53.61]))
  end

  # (…Chrome's to the tenth, whose line's box is 17 tall; Firefox's a pixel out all round)
  it 'is laid out in a container that moves by a path or by its own box' do
    {
      %(offset-path: path('M0 0H50V20'))                                                                => [3, 5, 12.45, 17],
      %(offset-path: path('M10 5H50'); transform-box: fill-box)                                         => [10, 5, 12.45, 17],
      'transform: rotate(90deg); transform-box: fill-box; transform-origin: center; translate: 40px 20px' => [40.73, 27.27, 17, 12.45]
    }.each do |style, expected|
      session = page(%(<g id="g" style="#{style}"><text x="3" y="19" style="font-size: 16px">hi</text></g>))
      got     = session.evaluate_script("(({x, y, width, height}) => [x, y, width, height])(document.getElementById('g').getBoundingClientRect())")
      expect(got).to match(near(expected)), style
    end
  end

  it 'follows its path, its `textLength` and its `xml:space` as they change' do
    session = page(%(<text id="t"><textPath id="p" href="#line">a  b</textPath></text>))
    changed = ->(js) { session.execute_script(js); laid_out(session).first.last }
    expect(changed.('')).to match(near([26.68, 10]))
    expect(changed.("document.getElementById('line').setAttribute('d', 'M10 40H110')")).to match(near([26.68, 40]))
    expect(changed.("document.getElementById('p').setAttribute('startOffset', '5')")).to match(near([31.68, 40]))
    expect(changed.("document.getElementById('p').setAttribute('textLength', '50')")).to match(near([53.88, 40]))
    expect(changed.("document.getElementById('p').removeAttribute('textLength')")).to match(near([31.68, 40]))
    expect(changed.("document.getElementById('t').setAttributeNS('http://www.w3.org/XML/1998/namespace', 'xml:space', 'preserve')")).to match(near([37.24, 40]))
  end

  it 'computes `white-space-collapse: preserve-spaces` under an `xml:space="preserve"`' do
    session = page(%(<g xml:space="preserve"><text id="t">a</text></g>))
    expect(session.evaluate_script("getComputedStyle(document.getElementById('t')).whiteSpaceCollapse")).to eq('preserve-spaces')
  end
end
