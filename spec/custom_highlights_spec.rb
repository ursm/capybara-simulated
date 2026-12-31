# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# The CSS Custom Highlight API: `CSS.highlights`, what `::highlight()` paints over a text (css-pseudo-4 §3) and its style. The font
# is spec/fixtures/fonts/'s `Boxes`, whose X is a box half an em wide and 0.7 high. The figures are Chrome's (159) and
# Firefox's (162) of the same page, but where a comment tells them apart.
RSpec.describe 'custom highlights' do
  HIGHLIGHT_FONT = File.binread(File.expand_path('fixtures/fonts/variable.ttf', __dir__)).freeze
  HIGHLIGHT_PAGE = <<~HTML
    <!doctype html><meta charset=utf-8>
    <style>
      @font-face { font-family: Boxes; src: url(/boxes.ttf); }
      body { margin: 0; background: #fff; }
      p { margin: 0; padding: 20px; font: 40px/60px Boxes; white-space: pre; color: #00f; }
    </style>
  HTML
  HIGHLIGHT_COLOURS = {
    [255, 255, 255] => :white,
    [0, 0, 255]     => :blue,
    [255, 0, 0]     => :red,
    [0, 255, 0]     => :lime,
    [255, 255, 0]   => :yellow,
    [0, 0, 0]       => :black
  }.freeze

  # A session on the page of `body` with `style`, on which `mark(name, element, from, to)` highlights the characters of an
  # element's first text.
  def page(style, body)
    simulated_session(->(env) {
      next [200, {'content-type' => 'font/ttf'}, [HIGHLIGHT_FONT]] if env['PATH_INFO'] == '/boxes.ttf'

      [200, {'content-type' => 'text/html'}, ["#{HIGHLIGHT_PAGE}<style>#{style}</style><body>#{body}"]]
    }).tap {|session|
      session.visit '/'
      session.execute_script <<~JS
        window.span = (el, from, to) => { const r = new Range(); r.setStart(el.firstChild, from); r.setEnd(el.firstChild, to); return r; };
        window.mark = (name, el, from, to, priority = 0) => {
          const highlight = new Highlight(span(el, from, to));
          highlight.priority = priority;
          CSS.highlights.set(name, highlight);
          return highlight;
        };
      JS
      session.evaluate_async_script('Promise.all([...document.fonts].map((f) => f.load())).then(() => arguments[0]())')
    }
  end

  # The colours a screenshot of the session has at `points`.
  def colours(session, *points)
    path = File.join(Dir.tmpdir, "csim-highlight-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot path
    raster = Raster.read(path)
    points.map {|x, y| HIGHLIGHT_COLOURS.fetch(raster[x, y][0, 3]) { raster[x, y][0, 3] } }
  ensure
    File.delete path if path && File.exist?(path)
  end

  # (…a letter is 20px wide, from y 34 to 62; 33 is above it, in its line's background)
  LETTERS = [30, 50, 70, 90].freeze

  it 'paints the text of its ranges in its colour, over its background' do
    session = page('::highlight(a) { color: red; background: yellow }', '<p id=p>XXXX</p>')
    session.execute_script 'mark("a", p, 1, 3)'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[blue red red blue])
    expect(colours(session, *LETTERS.map {|x| [x, 33] })).to eq(%i[white yellow yellow white])

    session.execute_script 'CSS.highlights.delete("a")'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[blue blue blue blue])
  end

  it 'follows its ranges, and a StaticRange not at all' do
    session = page('::highlight(a) { color: red } ::highlight(b) { color: lime }', '<p id=p>XXXX</p><p id=q>XXXX</p>')
    session.execute_script <<~JS
      mark('a', p, 2, 3);
      CSS.highlights.set('b', new Highlight(new StaticRange({startContainer: q.firstChild, startOffset: 2, endContainer: q.firstChild, endOffset: 3})));
      p.firstChild.deleteData(0, 1);
      q.firstChild.deleteData(0, 1);
    JS
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[blue red blue white])
    expect(colours(session, *LETTERS.map {|x| [x, 150] })).to eq(%i[blue blue lime white])
  end

  it 'has one of a higher priority over the others, and the later registered of two alike' do
    session = page('::highlight(a) { color: red } ::highlight(b) { color: lime; background: yellow }', '<p id=p>XXXX</p>')
    session.execute_script 'window.a = mark("a", p, 0, 3); mark("b", p, 1, 4);'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[red lime lime lime])

    # (…the background of the one under it still there)
    session.execute_script 'a.priority = 1'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[red red red lime])
    expect(colours(session, *LETTERS.map {|x| [x, 33] })).to eq(%i[white yellow yellow yellow])
  end

  it "draws none of the text's stroke, and its colour over -webkit-text-fill-color" do
    session = page('p { -webkit-text-fill-color: lime; -webkit-text-stroke: 4px black } ::highlight(a) { background: yellow }', '<p id=p>XX  XX</p>')
    session.execute_script 'mark("a", p, 4, 6)'
    expect(colours(session, [30, 50], [30, 33], [50, 50], [110, 50], [110, 33])).to eq(%i[lime black lime blue yellow])
  end

  it 'draws its own line, and the lines of the text in its colour' do
    # (Firefox leaves the lines of the text in the colour of the text, css-pseudo-4 §3.2 against it: "The color property
    # sets the color of both the text and all line decorations (underline, overline, line-through) and emphasis marks")
    session = page('p { text-decoration: underline 4px; text-underline-offset: 10px } ::highlight(a) { color: red } ::highlight(b) { text-decoration: overline 4px lime }', '<p id=p>XXXX</p>')
    session.execute_script 'mark("a", p, 0, 1); mark("b", p, 3, 4);'
    under = (66..84).map {|y| [30, y] }
    expect(colours(session, *under)).to include(:red)
    expect(colours(session, *under.map {|_, y| [50, y] })).to include(:blue)
    expect(colours(session, *(18..30).map {|y| [90, y] })).to include(:lime)
    expect(colours(session, *(18..30).map {|y| [70, y] }).uniq).to eq([:white])
  end

  it "takes what it has no value of from its parent's, as a highlight does" do
    session = page('p::highlight(a) { color: red; background: yellow } b::highlight(a) { color: lime } b { font-weight: 400 }', '<p id=p>X<b>X<i style="font-style: normal">X</i></b>X</p>')
    session.execute_script 'const r = new Range(); r.selectNodeContents(p); CSS.highlights.set("a", new Highlight(r));'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[red lime lime red])
    # (Firefox has no such inheritance, css-pseudo-4 §3.5 against it: "its specified value is determined by
    # inheritance from the corresponding highlight pseudo-element of its originating element’s parent element")
    expect(colours(session, *LETTERS.map {|x| [x, 33] })).to eq(%i[yellow yellow yellow yellow])
    expect(session.evaluate_script('[p, p.querySelector("i")].map((el) => getComputedStyle(el, "::highlight(a)").color)')).to eq(['rgb(255, 0, 0)', 'rgb(0, 255, 0)'])
  end

  it "washes an image with its background's colour, half as clear" do
    # (Chrome paints the whole background over it, css-pseudo-4 against it: "for replaced content, the UA should create a
    # semi-transparent wash to coat the content so that it can show through")
    image = %(data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='40'%3E%3Crect width='40' height='40'/%3E%3C/svg%3E)
    session = page('::highlight(a) { background: red } img { display: block }', %(<div id=d><img src="#{image}"></div>))
    session.execute_script 'const r = new Range(); r.selectNodeContents(d); CSS.highlights.set("a", new Highlight(r));'
    (red, green, blue), = colours(session, [20, 20])
    expect(red).to be_within(1).of(128)
    expect([green, blue]).to eq([0, 0])
  end

  it 'tells which are at a point, the topmost first' do
    session = page('', '<p id=p>XXXX</p><div id=host><template shadowrootmode=open><p style="margin: 0; font: 40px/60px monospace">XX</p></template></div>')
    session.execute_script <<~JS
      mark('a', p, 0, 3);
      mark('b', p, 1, 4);
      mark('c', host.shadowRoot.querySelector('p'), 0, 1);
      window.at = (x, y, options) => {
        const names = new Map([...CSS.highlights].map(([name, highlight]) => [highlight, name]));
        return CSS.highlights.highlightsFromPoint(x, y, options).map(({ highlight, ranges }) => `${names.get(highlight)}${ranges.length}`).join(' ');
      };
    JS
    expect(session.evaluate_script('[at(30, 50), at(50, 50), at(90, 50), at(110, 50), at(-1, 50)]')).to eq(['a1', 'b1 a1', 'b1', '', ''])
    expect(session.evaluate_script('[at(10, 130), at(10, 130, {shadowRoots: [host.shadowRoot]})]')).to eq(['', 'c1'])
    # (…none on what is in the shadow tree of an element it goes over)
    session.execute_script 'const r = new Range(); r.selectNodeContents(document.body); CSS.highlights.set("d", new Highlight(r));'
    expect(session.evaluate_script('[at(10, 130), at(10, 130, {shadowRoots: [host.shadowRoot]}), at(30, 50)]')).to eq(['', 'c1', 'd1 a1'])
  end

  it 'is there in each document, whose own ranges it paints' do
    session = page('::highlight(a) { color: red }', '<iframe id=f style="border: 0; width: 200px; height: 100px"></iframe>')
    session.execute_script <<~JS
      const doc = f.contentDocument;
      doc.body.innerHTML = '<style>body { margin: 0 } p { margin: 20px; width: 80px; height: 40px; font: 40px/40px monospace; color: #00f } ::highlight(a) { background: yellow }</style><p>ab</p>';
      const r = doc.createRange();
      r.selectNodeContents(doc.querySelector('p'));
      CSS.highlights.set('a', new Highlight(r));
      window.inner = f.contentWindow;
      window.range = r;
    JS
    expect(colours(session, [22, 24])).to eq([:white])
    session.execute_script 'inner.CSS.highlights.set("a", new inner.Highlight(range))'
    expect(colours(session, [22, 24])).to eq([:yellow])
  end

  # `::highlight(*)` is every highlight's, one of its own name over it whichever comes first — but not over a rule of a higher
  # specificity. (No style is its own to `getComputedStyle`: Firefox; Chrome gives it one.)
  it 'styles any highlight by ::highlight(*)' do
    session = page('::highlight(b) { color: red } ::highlight(*) { color: lime } p.c::highlight(*) { background: yellow }', '<p id=p class=c>XXXX</p>')
    session.execute_script 'mark("a", p, 0, 1); mark("b", p, 1, 2)'
    expect(colours(session, *LETTERS.map {|x| [x, 50] })).to eq(%i[lime red blue blue])
    expect(colours(session, *LETTERS.map {|x| [x, 33] })).to eq(%i[yellow yellow white white])
    got = session.evaluate_script(<<~'JS')
      [
        ...['b', '\\*', 'other', '*'].map((name) => getComputedStyle(p, `::highlight(${name})`).color),
        document.querySelector('::highlight(*)'), CSS.supports('selector(::highlight( * ))')
      ]
    JS
    expect(got).to eq(['rgb(255, 0, 0)', 'rgb(0, 255, 0)', 'rgb(0, 255, 0)', '', nil, true])
  end
end
