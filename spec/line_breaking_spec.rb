# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# WHERE a line may break, beyond the collapsible space between two words (CSS Text 3 §5, UAX #14
# as Chrome applies it). The rules the flow lacked, Chrome-measured at 16px monospace (19 + 46 +
# 44 + 24 cases over two review rounds, every geometry matched):
#   - a break opportunity belongs to the character BEFORE it: after a `nowrap` / `pre` context's
#     space nothing may start a line — the next word stays and overflows, an atomic inline too —
#     and the line breaks at the next opportunity of a wrapping context (which still counts when
#     its space collapses against the run's own); after a letter the next TEXT continues the word,
#     across inline boxes (`foo<b>barbaz</b>` is one word), but an atomic inline may start a line
#   - a hyphen, en dash or figure dash between letters or digits is an opportunity after it, an em
#     dash on both sides, a non-breaking hyphen (U+2011) none; `-5` and `foo-,bar` hold, `--no`
#     breaks after each hyphen
#   - a soft hyphen (U+00AD) is one too — a `<wbr>` as well — and shows a hyphen (its own fragment,
#     inside the box the piece was in, with no letter-spacing after it) only where the line breaks
#     at it: the LAST soft hyphen whose piece fits with its hyphen, or the piece that overflows even
#     alone; a soft hyphen opening a text node counts; `hyphens: none` takes them out
#   - `overflow-wrap` / `word-wrap` / `word-break` INHERIT, and a hyphenated word's pieces each
#     start a fresh line under `overflow-wrap: break-word` (not under `word-break: break-all`)
#   - a `display: contents` box is no box: its inline content sits on the line in place
#   - a `<slot>` inherits its font from the host chain, so slotted bare text measures in it
#
# Every figure is a formula over runs measured on the same page.
RSpec.describe 'line breaking' do
  def page(body, css = '')
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]]
        <!DOCTYPE html><html><head><meta charset="utf-8"><style>
          body { margin: 0; font: 16px monospace }
          #{css}
        </style></head><body>#{body}<span id="__w" style="white-space:pre"></span></body></html>
      HTML
    })
    session.visit '/'
    session
  end

  # The rects of every `[id]`, a measurer for runs in the page's font, and the session.
  def lay(body, css = '')
    s = page(body, css)
    r = s.evaluate_script(<<~JS)
      (function () {
        var out = {};
        document.querySelectorAll('[id]').forEach(function (el) { var q = el.getBoundingClientRect(); out[el.id] = [q.x, q.y, q.width, q.height]; });
        return out;
      })()
    JS
    w = ->(text) { s.evaluate_script("(function () { var p = document.getElementById('__w'); p.textContent = #{text.to_json}; return p.getBoundingClientRect().width; })()") }
    [r, w, s]
  end

  # A block just wide enough for `text` plus a little.
  def fits(text)
    (lay("<span id=t>#{text}</span>")[0]['t'][2] + 1).ceil
  end

  # The height of one line of the page's font.
  def line_height
    lay('<div id=t>a</div>')[0]['t'][3]
  end

  # ── after a run placed whole ──
  it 'does not break between a nowrap run\'s trailing space and the next word' do
    width = fits('aaaa bbbb cccc')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span style=\"white-space:nowrap\">aaaa bbbb </span><span id=g>cccc</span> <span id=h>dddd</span></div>")
    expect(r['g'][0]).to be_within(0.01).of(w.call('aaaa bbbb '))   # on the first line, past the edge or not
    expect(r['g'][1]).to eq(r['b'][1])
    expect(r['h'][1]).to be > r['b'][1]                             # the break came at the block's space
  end

  it 'does not break after a pre run either' do
    width = fits('aaaa bbbb cccc')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span style=\"white-space:pre\">aaaa bbbb </span><span id=g>cccc</span> <span id=h>dddd</span></div>")
    expect(r['g'][0]).to be_within(0.01).of(w.call('aaaa bbbb '))
    expect(r['g'][1]).to eq(r['b'][1])
    expect(r['h'][1]).to be > r['b'][1]
  end

  it 'breaks at the wrapping space that collapses against the run\'s own' do
    width = fits('aaaa bbbb')
    r, = lay("<div id=b style=\"width:#{width}px\"><span style=\"white-space:nowrap\">aaaa bbbb </span> <span id=g>cccc</span></div>")
    expect(r['g'][0]).to eq(0)
    expect(r['g'][1]).to be > r['b'][1]
  end

  it 'lets an atomic inline start a line after nowrap letters, not after a nowrap space' do
    width = fits('aaaa bbbb cccc')
    r, = lay("<div id=b style=\"width:#{width}px\"><span style=\"white-space:nowrap\">aaaa bbbb cccc</span><span id=g style=\"display:inline-block\">dddd</span></div>")
    expect(r['g'][0]).to eq(0)
    expect(r['g'][1]).to be > r['b'][1]
    r, w = lay("<div id=b style=\"width:#{width}px\"><span style=\"white-space:nowrap\">aaaa bbbb cccc </span><span id=g style=\"display:inline-block\">dddd</span></div>")
    expect(r['g'][0]).to be_within(0.01).of(w.call('aaaa bbbb cccc '))
    expect(r['g'][1]).to eq(r['b'][1])
  end

  it 'keeps the words around a nowrap white-space node together' do
    width = fits('aaaa')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span id=a>aaaa</span><span style=\"white-space:nowrap\"> </span><span id=g>bbbb</span></div>")
    expect(r['g'][0]).to be_within(0.01).of(w.call('aaaa '))
    expect(r['g'][1]).to eq(r['a'][1])
  end

  it 'breaks at a <wbr>, after a nowrap run too' do
    width = fits('aaaa')
    r, = lay("<div style=\"width:#{width}px\"><span id=t>aaaa<wbr><span id=k>bbbb</span></span></div>")
    expect(r['k'][0]).to eq(0)
    expect(r['k'][1]).to be > r['t'][1]
    r, = lay("<div style=\"width:#{width}px\"><span id=t style=\"white-space:nowrap\">aaaa </span><wbr><span id=k>bbbb</span></div>")
    expect(r['k'][1]).to be > r['t'][1]
  end

  # ── an inline box boundary is no opportunity ──
  it 'does not break inside the word an inline box cuts' do
    width = fits('foo')
    r, w = lay("<div style=\"width:#{width}px\"><span id=t>foo<b id=k>barbaz</b></span></div>")
    expect(r['k'][0]).to be_within(0.01).of(w.call('foo'))
    expect(r['k'][1]).to eq(r['t'][1])
    expect(r['t'][3]).to be_within(0.01).of(line_height)
  end

  it 'still breaks after a hyphen an inline box opens with' do
    width = fits('foo-')
    r, = lay("<div style=\"width:#{width}px\"><span id=t>foo<b>-<span id=k>bar</span></b></span></div>")
    expect(r['k'][0]).to eq(0)
    expect(r['k'][1]).to be > r['t'][1]
  end

  # ── hyphens and dashes ──
  it 'breaks after a hyphen between letters' do
    width = fits('aaaa-bbbb-cccc-')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span id=t>aaaa-bbbb-cccc-dddd</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa-bbbb-cccc-'))   # the first line's piece
    expect(r['b'][3]).to be_within(0.01).of(2 * line_height)
  end

  it 'breaks after a hyphen between digits' do
    width = fits('12-34-56-')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span id=t>12-34-56-78-90</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('12-34-56-'))
  end

  it 'keeps a hyphenated word together where it fits' do
    r, w = lay('<div style="width:300px"><span id=t>aaaa-bb</span></div>')
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa-bb'))
    expect(r['t'][3]).to be_within(0.01).of(line_height)
  end

  it 'does not break at a slash' do
    width = fits('aaaa/bbbb')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span id=t>aaaa/bbbb/cccc</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa/bbbb/cccc'))
    expect(r['t'][3]).to be_within(0.01).of(line_height)
  end

  it 'breaks after an en dash, on both sides of an em dash, and never at a non-breaking hyphen' do
    width = fits('foo')
    lines = ->(word) { lay("<div style=\"width:#{width}px\"><span id=t>#{word}</span></div>")[0]['t'][3] / line_height }
    expect(lines.call("foo–bar")).to be_within(0.01).of(2)     # "foo–" / "bar"
    expect(lines.call("foo—bar")).to be_within(0.01).of(3)     # "foo" / "—" / "bar"
    expect(lines.call("foo‑bar")).to be_within(0.01).of(1)
  end

  it 'does not break before the digit a hyphen signs' do
    width = fits('xx')
    lines = ->(text) { lay("<div style=\"width:#{width}px\"><span id=t>#{text}</span></div>")[0]['t'][3] / line_height }
    expect(lines.call('xx -55')).to be_within(0.01).of(2)             # "xx" / "-55"
    expect(lines.call('xx -aa')).to be_within(0.01).of(3)             # "xx" / "-" / "aa"
  end

  it 'breaks after each hyphen of a double one' do
    width = fits('xxxx -')
    r, w, s = lay("<div style=\"width:#{width}px\"><span id=t>xxxx --no-cache</span></div>")
    expect(r['t'][3]).to be_within(0.01).of(3 * line_height)          # "xxxx -" / "-no-" / "cache"
    last = s.evaluate_script("(function () { var rs = document.getElementById('t').getClientRects(); return rs[rs.length - 1].width; })()")
    expect(last).to be_within(0.01).of(w.call('cache'))
  end

  # ── soft hyphens ──
  it 'breaks at a soft hyphen and shows a hyphen there' do
    width = fits('aaaabbbb-')
    r, w = lay("<div id=b style=\"width:#{width}px\"><span id=t>aaaabbbb&shy;ccccdddd</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaabbbb-'))            # the hyphen is on the line
    expect(r['b'][3]).to be_within(0.01).of(2 * line_height)
  end

  it 'hides a soft hyphen where the word does not break' do
    r, w = lay('<div style="width:300px"><span id=t>aaaa&shy;bbbb</span></div>')
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaabbbb'))
  end

  it 'breaks at the last soft hyphen whose piece fits with its hyphen' do
    width = fits('aabb')                                                    # "bb-" does not fit after "aa"
    r, w, s = lay("<div style=\"width:#{width}px;text-align:right\"><span id=t>aa&shy;bb&shy;cc</span></div>")
    first = s.evaluate_script("document.getElementById('t').getClientRects()[0].x")
    expect(first).to be_within(0.01).of(width - w.call('aa-'))               # "aa-" right-aligned on line 1
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)                # then "bbcc"
  end

  it 'shows the hyphen of a piece that overflows on its own' do
    width = fits('aaaa')
    r, w = lay("<div style=\"width:#{width}px\"><span id=t>aaaabbb&shy;cc</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaabbb-'))              # the first line, past the edge
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
  end

  it 'shows the hyphen when the next inline box\'s text breaks after it' do
    width = fits('aaaa-')
    r, w, s = lay("<div style=\"width:#{width}px;text-align:right\"><span id=t>aaaa&shy;<b id=k>bbbb</b></span></div>")
    expect(r['k'][1]).to be > r['t'][1]
    first = s.evaluate_script("document.getElementById('t').getClientRects()[0].x")
    expect(first).to be_within(0.01).of(width - w.call('aaaa-'))
  end

  it 'shows the hyphen inside the box the piece was in, not the box that follows' do
    width = fits('aaaa-')
    r, w, s = lay("<div style=\"width:#{width}px\"><span id=t><b id=j>aaaa&shy;</b><i id=k>bbbb</i></span></div>")
    expect(r['j'][2]).to be_within(0.01).of(w.call('aaaa-'))
    expect(r['k'][1]).to be > r['j'][1]
    expect(s.evaluate_script("document.getElementById('k').getClientRects().length")).to eq(1)
  end

  it 'carries a soft hyphen that opens the next text node' do
    width = fits('aaaa-')
    r, w, s = lay("<div style=\"width:#{width}px\"><span id=t>aaaa<b id=k>&shy;bbbb</b></span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa-'))
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
    rects = s.evaluate_script("Array.from(document.getElementById('k').getClientRects()).map(function (q) { return [q.y, q.width]; })")
    expect(rects.first[0]).to eq(0)
    expect(rects.first[1]).to be_within(0.01).of(w.call('-'))                    # the hyphen is the <b>'s own
    expect(rects.last[0]).to be > 0
  end

  it 'shows no hyphen for a soft hyphen nothing follows' do
    width = fits('aa')
    r, w = lay("<div style=\"width:#{width}px\"><span id=t>aaaa&shy;</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa'))
  end

  it 'shows the hyphen when an atomic inline wraps after the piece' do
    width = fits('aaaa-')
    r, w = lay("<div style=\"width:#{width}px\"><span id=t>aaaa&shy;<span id=k style=\"display:inline-block;width:30px\"></span></span></div>")
    expect(r['k'][1]).to be > r['t'][1]
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa-'))
  end

  it 'adds no letter-spacing after the shown hyphen' do
    width = fits('aaaa') + 8 + 5                                              # room for the spaced piece and the bare hyphen
    r, w = lay("<div style=\"width:#{width}px;letter-spacing:2px\"><span id=t>aaaa&shy;bbbb</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaa') + 8 + w.call('-'))
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
  end

  it 'takes the soft hyphens out under hyphens: none' do
    width = fits('aaaa-')
    r, w = lay("<div style=\"width:#{width}px;hyphens:none\"><span id=t>aaaa&shy;bbbb</span></div>")
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaabbbb'))
    expect(r['t'][3]).to be_within(0.01).of(line_height)
  end

  it 'counts the shown hyphen in a min-content width' do
    r, w = lay('<div id=t style="width:min-content">aaaa&shy;bbbbbb</div>')
    expect(r['t'][2]).to be_within(0.01).of(w.call('bbbbbb'))              # the widest piece, hyphen included where shown
    r2, w2 = lay('<div id=t style="width:min-content">aaaaaaa&shy;bb</div>')
    expect(r2['t'][2]).to eq(76.8125)                                      # its 76.8 in 1/64ths, rounded up
  end

  # ── breaking inside a word ──
  it 'inherits overflow-wrap and word-break from an ancestor' do
    width = fits('bbbbbb')
    r, = lay("<div style=\"width:#{width}px;word-wrap:break-word\"><p id=t style=\"margin:0\"><a href=\"#\">bbbbbbbbbbbb</a></p></div>")
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
    r, = lay("<div style=\"width:#{width}px;word-break:break-all\"><p id=t style=\"margin:0\">bbbbbbbbbbbb</p></div>")
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
  end

  it 'starts each piece of a hyphenated word fresh under overflow-wrap: break-word' do
    width = fits('aaaaaaaaaa')
    r, = lay("<div style=\"width:#{width}px;overflow-wrap:break-word\"><span id=t>aaaaaaaaaaaa-bbbbbbbbbbbbbb</span></div>")
    expect(r['t'][3]).to be_within(0.01).of(4 * line_height)                # "aaaaaaaaaa" / "aa-" / "bbbbbbbbbb" / "bbbb"
    r, = lay("<div style=\"width:#{width}px;word-break:break-all\"><span id=t>aaaaaaaaaaaa-bbbbbbbbbbbbbb</span></div>")
    expect(r['t'][3]).to be_within(0.01).of(3 * line_height)                # …where `break-all` fills every line
  end

  # ── punctuation ──
  # What each breaks into where no two pieces fit on a line, and how wide its widest piece is (Chrome 159 and Firefox 162 alike,
  # but for the width of `「あ」、`, whose marks Chrome draws closer together: 56).
  it 'breaks between punctuation, and beside a wide character but where its punctuation holds on to it' do
    shapes = {
      'f(a)(b)'             => ['f(a)|(b)', 38],
      'a,[b]'               => ['a,|[b]', 29],
      'a!(b)'               => ['a!|(b)', 29],
      'what?!'              => ['what?!', 58],
      'a-%b'                => ['a-|%b', 19],
      'a?<b>b</b>'          => ['a?|b', 19],
      'f(a)<b>(b)</b>'      => ['f(a)|(b)', 38],
      '日本（にほん）語'    => ['日|本|（に|ほ|ん）|語', 32],
      '「あ」、い。う'      => ['「あ」、|い。|う', 64],
      '日本々・あ'          => ['日|本々・|あ', 48],
      'あ……い'              => ['あ……|い', 35],
      '日-0'                => ['日-0', 35],
      '日<b>（に</b>）語'   => ['日|（に）|語', 48],
      '「<b>あ</b>」い'     => ['「あ」|い', 48],
      '「ab<b>cd</b>」'     => ['「abcd」', 70],
      '日<img>、'           => ['日|、', 16],
      '100-<b>%x</b>'       => ['100-|%x', 38],
      '月–3月'              => ['月–|3|月', 19],
      '日/€5'               => ['日/|€5', 26],
      'a…b'                 => ['a…|b', 19],
      'a‥b'                 => ['a‥|b', 19],
      'a…=b'                => ['a…|=b', 19],
      'a!é'                 => ['a!|é', 19],
      'a|é'                 => ['a||é', 19],
      '{a}é'                => ['{a}|é', 29],
      'a-|b'                => ['a-||b', 19],
      '日——日'              => ['日|——|日', 19],
      'a—<b>—</b>b'         => ['a|——|b', 19],
      '10%–20%'             => ['10%–|20%', 38],
      '12<b>–34</b>'        => ['12–|34', 29],
      'a -<b>€5</b>'        => ['a |-|€5', 19],
      'a -<b>5</b>'         => ['a |-5', 19],
      'x-☆'                 => ['x-|☆', 19],
      'x-€5'                => ['x-|€5', 19],
      'x–$'                 => ['x–|$', 19],
      'ab<nobr>日日</nobr>' => ['ab|日日', 32]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  # A percent or a cent sign goes with the letter or the digit after it, wide as it is, and a combining mark is no character of
  # its own, in an element of its own neither (Chrome 159 and Firefox 162 alike; both break between a hyphen and another, but not
  # where a mark is on the first).
  it 'breaks after a full-width sign and a combining mark as after what they go with' do
    shapes = {
      'x％5'              => ['x％5', 35],
      'x％a'              => ['x％a', 35],
      '％<b>5</b>'        => ['％5', 26],
      'x％あ'             => ['x％|あ', 26],
      ")\u0301("          => [")\u0301|(", 10],
      "a,\u0301(b)"       => ["a,\u0301|(b)", 29],
      "x–\u03015"         => ["x–\u0301|5", 19],
      "-<b>\u0301</b>-"   => ["-\u0301-", 19],
      "日<b>\u0301</b>（" => ["日\u0301|（", 16]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  # …nor is a soft hyphen an opportunity before what no line starts with (UAX #14 LB13), in an element of its own too: Chrome's,
  # Firefox breaking there.
  it 'does not break at a soft hyphen before a closing mark' do
    shapes = {
      'abっ&shy;!cd'        => ["ab|っ\u00ad!cd", 45],
      'abー<b>&shy;!</b>cd' => ["ab|ー\u00ad!cd", 45]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  # Between two elements, by one rule for the lines and the min-content width: the text after a space of a `nowrap` one goes on in
  # its line, a wide character too, and one whose words break anywhere may end a line whatever follows and whatever wraps around it
  # (Chrome 159 and Firefox 162 alike; the space `nowrap` ends in is an opportunity to Firefox's measure alone).
  it 'measures the breaks between two elements that the lines take' do
    shapes = {
      '<span style="white-space:nowrap">aa </span>日'                                                             => ['aa 日', 45],
      '日本<i style="white-space:nowrap"> bb</i>'                                                                 => ['日|本 bb', 45],
      'aaa<img><i style="white-space:nowrap"> bb</i>'                                                             => ['aaa| bb', 29],
      '<span style="white-space:nowrap">aa-</span>日'                                                             => ['aa-|日', 29],
      '<p style="white-space:nowrap"><b style="white-space:normal;word-break:break-all">aa</b>bb</p>'             => ['a|a|bb', 19],
      '<p style="word-break:break-all"><b style="white-space:nowrap">aa</b>bb</p>'                                => ['aa|b|b', 19]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  it 'has the emergency breaks of overflow-wrap: anywhere in its min-content width, before a mark no line starts with too' do
    widths  = {'<b>aaa</b>.b' => 19, '<b>日（</b>日b' => 16}
    session = page(widths.keys.map {|body| "<div>#{body}</div>" }.join, 'div { width: min-content } b { overflow-wrap: anywhere; font-weight: normal }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => Math.round(div.getBoundingClientRect().width))")
    expect(widths.keys.zip(got).to_h).to eq(widths)
  end

  # `word-break: keep-all` (CSS Text 3 §5.2): none between two letters or numbers, across elements too, and the rest as they are.
  # (Chrome 159 and Firefox 162 alike.)
  it 'keeps the letters of a word together under word-break: keep-all' do
    kept = ->(text) { %(<p style="word-break:keep-all">#{text}</p>) }
    shapes = {
      kept['日本 語']             => ['日本 |語', 32],
      kept['日本、語文']          => ['日本、|語文', 48],
      kept['（日本）語']          => ['（日本）|語', 64],
      kept['日本x語1']            => ['日本x語1', 67],
      kept['日ー本ッカ']          => ['日ー本ッカ', 80],
      kept['日<b>本</b>語']       => ['日本語', 48],
      kept['日本<wbr>語']         => ['日本|語', 32],
      kept['日本…語']             => ['日本…|語', 42],
      kept['日本ไทย日本']         => ['日本|ไทย|日本', 32],
      '日本<b>語文</b>章'         => ['日|本|語|文|章', 16]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  # (…CSS Text 3 has an emoji and a `／` among the letters, as Firefox, and a `々`, as Chrome — both break between the two)
  it 'keeps what is of an ideograph\'s class with the letters under word-break: keep-all' do
    bodies = %w[日😀本 日／本 日々本 々☆].map {|text| %(<p style="word-break:keep-all">#{text}</p>) }
    expect(broken(bodies).values.map(&:first)).to eq(%w[日😀本 日／本 日々本 々|☆])
  end

  # …but where `overflow-wrap` breaks one no line has room for. (Chrome 159 and Firefox 162 alike.)
  it 'breaks a word of keep-all that no line has room for under overflow-wrap' do
    texts   = {'日本語の文章です' => 3, '日本語<b>の文</b>章です' => 3, 'あ 日本語、' => 3, '日本。語' => 2}
    session = page(texts.keys.map {|text| "<div>#{text}</div>" }.join, 'div { line-height: 24px; width: 50px; word-break: keep-all; overflow-wrap: break-word }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => div.getBoundingClientRect().height / 24)")
    expect(texts.keys.zip(got).to_h).to eq(texts)
  end

  # An emoji is a character a line breaks on either side of, as a wide one is (UAX #14's ID and EB) — a whole cluster of them, a
  # flag's two letters, and none after a joiner whatever follows (Chrome 159 and Firefox 162 alike).
  it 'breaks on either side of an emoji, and never inside one' do
    shapes = {
      'a😀b'               => ['a|😀|b', 20],
      '(😀)'               => ['(😀)', 39],
      '😀👨‍👩‍👧😀'      => ['😀|👨‍👩‍👧|😀', 20],
      '👍🏽<b>b</b>'       => ['👍🏽|b', 20],
      '👨‍<b>👩</b>'      => ['👨‍👩', 40],
      '🇯🇵🇫🇷'            => ['🇯🇵|🇫🇷', 20],
      '日‍本'              => ['日‍本', 32],
      '😀‍&nbsp;😀'        => ["😀‍\u00A0😀", 49]
    }
    expect(broken(shapes.keys)).to eq(shapes)
  end

  # The space of `break-spaces` goes with the wide character before it, an indent with the one that starts the line, and a
  # joiner after no pictograph joins nothing (Chrome 159 and Firefox 162 alike).
  it 'measures what goes with a wide character' do
    widths = {
      '<div style="white-space:break-spaces">日 </div>'         => 26,
      '<div style="white-space:break-spaces">日<b> </b>x</div>' => 26,
      '<div style="text-indent:10px">日本</div>'                => 26,
      '<div style="word-break:break-all">&zwj;😀/a</div>'       => 30
    }
    session = page(widths.keys.join, 'div { width: min-content }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => Math.round(div.getBoundingClientRect().width))")
    expect(widths.keys.zip(got).to_h).to eq(widths)
  end

  # An `overflow-wrap` breaks what `word-break: break-all` holds together where no line has room for it, an inline element's edge
  # in it or not; a soft hyphen before punctuation no line starts with is none (Chrome; Firefox has one there), and one before
  # another element shows its hyphen where that fits; an ideographic space hangs with the preserved ones before it.
  it 'takes the break a line has room for' do
    lines = {
      ['25px;word-break:break-all;overflow-wrap:break-word', '日本<b>、</b>'] => 3,
      ['25px;word-break:break-all;overflow-wrap:break-word', 'abc<b>..</b>d'] => 3,
      ['25px;word-break:break-all', '日本<b>、</b>']                          => 2,
      ['60px', '日本語&shy;<b>。</b>']                                        => 2,
      ['60px', 'foo ab&shy;<b>, x</b>']                                       => 2,
      ['30px;white-space:pre-wrap', 'abc 　def']                               => 2
    }
    session = page(lines.keys.map {|style, body| "<div style=\"width:#{style}\">#{body}</div>" }.join, 'div { line-height: 24px }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => [Math.round(div.getBoundingClientRect().height / 24), div.scrollWidth - div.clientWidth])")
    expect(got.map(&:first)).to eq(lines.values)
    expect(got.map(&:last)).to eq([0, 0, 7, 0, 0, 0])
  end

  # (Chrome 159 and Firefox 162 alike, but for `字）` in Chrome, whose marks are drawn closer together.)
  it 'asks for room for what is beside a word, and none for the ideographic space it ends in' do
    lines = {
      ['48px', 'aa <b>bb</b>　cc']                                                    => 2,
      ['48px', 'aa bb<b>　cc</b>']                                                    => 2,
      ['33px;overflow-wrap:break-word', '<b style="padding:0 4px">字）</b>']          => 2,
      ['33px;overflow-wrap:break-word', '<b style="padding:0 4px">aaa</b>']           => 2,
      ['38px;overflow-wrap:anywhere', '<b style="padding-right:8px">本。</b>次']      => 2,
      ['1px', 'ﾃｽﾄ<b>。</b>']                                                         => 3
    }
    session = page(lines.keys.map {|style, body| "<div style=\"width:#{style}\">#{body}</div>" }.join, 'div { line-height: 24px } b { font-weight: normal }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => Math.round(div.getBoundingClientRect().height / 24))")
    expect(lines.keys.zip(got).to_h).to eq(lines)
  end

  # A `break-spaces` line may break after every ideographic space, which takes its room (CSS Text 3 §3). (Chrome 159 and Firefox
  # 162; the last two Chrome's, Firefox keeping the spaces beside each other in one line there.)
  it 'breaks after each ideographic space of break-spaces' do
    # (…each `[lines, scrollWidth]`)
    boxes = {
      ['46px', '　　　　']                          => [2, 46],
      ['46px', '日　　本']                          => [2, 46],
      ['46px', 'aa<b>　　　</b>']                   => [2, 46],
      ['46px;word-break:break-all', 'aa　　　']     => [2, 46],
      ['46px;word-break:keep-all', 'aa　　　']      => [2, 46],
      ['46px;overflow-wrap:anywhere', '日　　　']   => [2, 46],
      ['46px', '日　　.']                           => [2, 46],
      ['min-content', '日　　本']                   => [2, 32],
      ['min-content', 'ab　&shy;cd']               => [2, 35],
      ['min-content', '<i>　</i><b>　</b><u>　</u>'] => [3, 16]
    }
    session = page(boxes.keys.map {|width, body| "<div style=\"width:#{width}\">#{body}</div>" }.join, 'div { line-height: 24px; white-space: break-spaces } b { font-weight: normal }')
    got     = session.evaluate_script("[...document.querySelectorAll('div')].map((div) => [Math.round(div.getBoundingClientRect().height / 24), div.scrollWidth])")
    expect(boxes.keys.zip(got).to_h).to eq(boxes)
  end

  # CSS Text 3 §5.2: "the same effect as word-break: normal and overflow-wrap: anywhere, regardless of the actual value of the
  # overflow-wrap property" (Chrome 159 and Firefox 162: three lines each, and a min-content width of one letter's).
  it 'breaks a word anywhere under word-break: break-word' do
    letter = fits('a') - 1
    ['', 'overflow-wrap:normal'].each do |wrap|
      width = fits('abc')
      r, = lay("<div id=b style=\"width:#{width}px;word-break:break-word;#{wrap}\"><span id=t>abcdefgh</span></div>" \
               "<div style=\"width:min-content;word-break:break-word;#{wrap}\" id=m>abcdefgh</div>")
      expect(r['t'][3]).to be_within(0.01).of(3 * line_height)
      expect(r['m'][2]).to be_within(1).of(letter)
    end
  end

  # `word-break: break-all` breaks between any two characters, a soft hyphen's own opportunity among them (Chrome 159 and Firefox
  # 162: each line filled, the hyphen shown at its break alone).
  it 'fills the lines of a break-all text that has soft hyphens' do
    width = fits('aaaaa')
    r, w = lay("<div id=b style=\"width:#{width}px;word-break:break-all\"><span id=t>aaa-bb&shy;cccc</span></div>")
    expect(r['t'][3]).to be_within(0.01).of(2 * line_height)
    expect(r['t'][2]).to be_within(0.01).of(w.call('aaaaa'))
  end

  # The lines each of `bodies` breaks into where no two pieces fit on one, and how wide its widest piece is.
  def broken(bodies)
    session = page(bodies.map {|body| "<div>#{body}</div>" }.join, 'div { width: 1px } p { margin: 0 } img { width: 5px; height: 5px }')
    got = session.evaluate_script(<<~'JS')
      [...document.querySelectorAll('div')].map((div) => {
        const texts = document.createTreeWalker(div, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        let [lines, top] = ['', null];
        while (texts.nextNode()) {
          let end = 0;
          [...texts.currentNode.data].forEach((c) => {
            range.setStart(texts.currentNode, end);
            range.setEnd(texts.currentNode, end += c.length);
            const { y } = range.getBoundingClientRect();
            if (top !== null && y > top + 5) lines += '|';
            [lines, top] = [lines + c, y];
          });
        }
        div.style.width = 'min-content';
        return [lines, Math.round(div.getBoundingClientRect().width)];
      })
    JS
    bodies.zip(got).to_h
  end

  # ── display: contents ──
  it 'keeps a display: contents box\'s inline content on the line' do
    r, w = lay('<div style="width:300px"><span id=x>x</span><span style="display:contents"><span id=m>aaaa bbbb</span></span><span id=y>y</span></div>')
    expect(r['m'][0]).to be_within(0.01).of(w.call('x'))
    expect(r['y'][0]).to be_within(0.01).of(w.call('xaaaa bbbb'))
    expect(r['y'][1]).to eq(r['x'][1])
  end

  it 'still lays a display: contents box holding a block out as blocks' do
    r, = lay('<div style="width:300px"><span id=x>x</span><span style="display:contents"><div id=m>block</div></span><span id=y>y</span></div>')
    expect(r['m'][1]).to be > r['x'][1]
    expect(r['y'][1]).to be > r['m'][1]
  end

  # ── slotted text ──
  it 'measures slotted bare text in the font the slot inherits from its host' do
    _, w, s = lay('<div style="width:300px"><span id=h style="font-size:32px">aaaa</span></div>')
    s.execute_script("document.getElementById('h').attachShadow({ mode: 'open' }).innerHTML = '<slot></slot>'")
    expect(s.evaluate_script("document.getElementById('h').getBoundingClientRect().width")).to be_within(0.01).of(2 * w.call('aaaa'))
    slot = s.evaluate_script("(function () { var c = getComputedStyle(document.getElementById('h').shadowRoot.firstChild); return [c.fontFamily, c.fontSize]; })()")
    expect(slot).to eq(['monospace', '32px'])
  end
end
