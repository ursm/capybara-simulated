require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# The UA stylesheet's form-control box. A control's border, padding, background and font come from
# the UA sheet, and they are part of its BOX — a `<button>` that measures its label but not its
# chrome is 42px too narrow, and every one of those errors lands in hit-testing, `obscured?` and
# how much room a row of controls takes.
#
# Every number here is real Chrome 151's, read off the same markup with
# `--headless --dump-dom` over a `file://` page at the default font. Where a control's intrinsic
# size still comes from a constant rather than from its attributes (a text `<input>`'s `size`, a
# `<textarea>`'s `cols`/`rows`, the widest `<option>` in a `<select>`), the DEFAULT case is what
# matches and the attribute case is named as the known gap.
RSpec.describe 'UA stylesheet: the form-control box' do
  def page_with(markup)
    html = <<~HTML
      <!DOCTYPE html>
      <html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px sans-serif }</style></head>
      <body>#{markup}</body></html>
    HTML
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, [html]] }
    s = simulated_session(app)
    s.visit '/'
    s
  end

  def size(s, id)
    s.evaluate_script(<<~JS)
      (r => [Math.round(r.width * 100) / 100, Math.round(r.height * 100) / 100])(
        document.getElementById('#{id}').getBoundingClientRect())
    JS
  end

  def style(s, id, *props)
    s.evaluate_script(<<~JS)
      (cs => [#{props.map {|p| "cs[#{p.inspect}]" }.join(', ')}])(
        getComputedStyle(document.getElementById('#{id}')))
    JS
  end

  it 'gives a button its label plus its chrome' do
    s = page_with('<button id="b">Pay now</button><button id="e"></button>')
    # 51.13 of label + 12 of padding + 4 of border. An EMPTY button is the chrome alone — Chrome
    # keeps the 6px of vertical edges rather than collapsing the box to nothing.
    expect(size(s, 'b')).to eq([67.14, 21])       # Chrome: 67.13 x 21
    expect(size(s, 'e')).to eq([16, 6])
  end

  it 'sizes a button input from its value, and the UA label when it has none' do
    s = page_with('<input id="go" type="submit" value="Go"><input id="sub" type="submit">' \
                  '<input id="res" type="reset"><input id="empty" type="button" value="">')
    expect(size(s, 'go')).to    eq([33.79, 21])   # Chrome: 33.78 x 21
    expect(size(s, 'sub')).to   eq([57.5,  21])   # Chrome: 57.48 x 21 ("Submit")
    expect(size(s, 'res')).to   eq([50.83, 21])
    expect(size(s, 'empty')).to eq([16, 21])
  end

  # …and again when either changes: its label (a `value` set through the property) and the font it is measured in (a
  # size it inherits). A label is measured once per layout stamp — measured afresh for every relayout, it was an
  # eighth of one on Redmine's login page — so both have to reach what it keeps: each read here is the one a page
  # loaded with the markup it ends with reads.
  it 'sizes a button input again when its label or its font changes' do
    s = page_with('<div id="w"><input id="go" type="submit" value="Go" style="font-size: inherit"></div>')
    got = [size(s, 'go')]
    s.execute_script("document.getElementById('go').value = 'Submit'")
    got << size(s, 'go')
    s.execute_script("document.getElementById('w').style.fontSize = '32px'")
    got << size(s, 'go')
    fresh = page_with('<div id="w" style="font-size: 32px"><input id="go" type="submit" value="Submit" style="font-size: inherit"></div>')
    expect(got[0]).to eq(size(page_with('<div id="w"><input id="go" type="submit" value="Go" style="font-size: inherit"></div>'), 'go'))
    expect(got[1]).to eq(size(page_with('<div id="w"><input id="go" type="submit" value="Submit" style="font-size: inherit"></div>'), 'go'))
    expect(got[2]).to eq(size(fresh, 'go'))
    expect(got.uniq.size).to eq(3)
  end

  it 'gives every control family the box Chrome gives it' do
    s = page_with('<input id="t"><textarea id="a"></textarea><select id="s"><option>one</option></select>' \
                  '<input id="c" type="checkbox"><input id="f" type="file">' \
                  '<input id="r" type="range"><input id="col" type="color">')
    expect(size(s, 't')).to   eq([185, 21])
    expect(size(s, 'a')).to   eq([201, 42])
    expect(size(s, 's')).to   eq([45, 19])
    expect(size(s, 'c')).to   eq([13, 13])
    expect(size(s, 'f')).to   eq([253, 21])
    expect(size(s, 'r')).to   eq([129, 16])
    expect(size(s, 'col')).to eq([50, 27])
  end

  # HTML §15.5.6: `(size - 1) * average + maximum` character width of the field's font, and a line tall, whatever it holds.
  # Chrome's figures; Firefox's maximum is a few px narrower — 52 for the first — and its lines are its own.
  it 'makes a text field as wide as its `size` in characters of its font' do
    {
      'size=4'                                        => [57, 21],
      'size=1'                                        => [33, 21],
      'size=10'                                       => [105, 21],
      'size="4px"'                                    => [57, 21],
      'size=0'                                        => [185, 21],
      'size=abc'                                      => [185, 21],
      'size=2147483648'                               => [185, 21],
      'type=search size=4'                            => [57, 21],
      'type=password size=4'                          => [57, 21],
      'type=email size=4'                             => [57, 21],
      'size=4 placeholder="a long placeholder"'       => [57, 21],
      'size=4 style="letter-spacing:5px"'             => [57, 21],
      'size=4 style="font:16px/22px monospace"'       => [78, 28],
      'size=20 style="font:16px/22px monospace"'      => [243, 28],
      'size=4 style="font:24px serif"'                => [92, 33],
      'size=30 style="font:16px sans-serif"'          => [307, 24],
      # (…the line no shorter than `normal`, which both engines floor it at)
      'size=4 style="line-height:1px"'                => [57, 21],
      'size=4 style="line-height:16px"'               => [57, 22],
      'size=4 style="font:16px/4px monospace"'        => [78, 28]
    }.each do |attributes, box|
      expect([attributes, size(page_with("<input id=t #{attributes}>"), 't')]).to eq([attributes, box])
    end
  end

  # HTML §15.5.17: `cols` of the average character width and a scroll bar, by `rows` lines. (Chrome's 15px, which it leaves out
  # where `overflow` is `hidden` and puts under the lines as well where it is `scroll`: 42 wide and 57 tall there. Firefox's
  # overlay the text: 180, then 52 of 4 columns.)
  it 'makes a textarea as large as its `cols` and `rows` in its font' do
    {
      ''                                          => [201, 42],
      'cols=4'                                    => [57, 42],
      'cols=10 rows=5'                            => [111, 96],
      'cols=0 rows=0'                             => [201, 42],
      'cols=2147483648 rows=2147483648'           => [201, 42],
      'rows=1'                                    => [201, 24],
      'cols=4 wrap=off'                           => [57, 42],
      'cols=4 style="overflow:hidden"'            => [57, 42],
      'cols=4 style="overflow:scroll"'            => [57, 42],
      'cols=4 style="line-height:30px"'           => [57, 66],
      'cols=10 style="font:16px/22px monospace"'  => [125, 50],
      'style="font:16px sans-serif"'              => [207, 42]
    }.each do |attributes, box|
      expect([attributes, size(page_with("<textarea id=t #{attributes}></textarea>"), 't')]).to eq([attributes, box])
    end
  end

  # A number field has no `size` (HTML §4.10.5): it is as wide as what its bounds and its step are written in, and its
  # spinner, or as a text field without a `size` where one is missing. (Chrome; Firefox is 2px narrower, 5 without
  # bounds, and takes the `size`: 70.)
  it 'makes a number field as wide as its bounds' do
    {
      'min=0 max=10'                => 56,
      'min=-5 max=5'                => 56,
      'min=0 max=100 step=0.01'     => 88,
      'min=-0 max=5'                => 48,
      'min=0 max=1e21'              => 48,
      'min=0 max=3.4028235e38'      => 104,
      'min=0 max=10 style="zoom:2"' => 111,
      'size=4'                      => 185,
      'max=1000000'                 => 185,
      'min=0 max=10 step=any'       => 185
    }.each do |attributes, width|
      expect([attributes, size(page_with("<input id=n type=number #{attributes}>"), 'n').first]).to eq([attributes, width])
    end
  end

  # …and what holds one is as wide as it asks. (Chrome; Firefox's field is 52.)
  it 'gives a container the width of its field' do
    s = page_with('<div style="display:grid;grid-template-columns:auto 1fr;width:300px"><input id="g" size="4"><div>b</div></div>' \
                  '<div style="display:flex;width:40px"><input id="x" size="4"></div>' \
                  '<div id="m" style="width:min-content"><input size="4"></div>' \
                  '<div id="f" style="float:left"><input size="4"></div>')
    expect(%w[g x m f].map {|id| size(s, id)[0] }).to eq([57, 57, 57, 57])
  end

  # A range whose `list` names a `<datalist>` — empty or not, named then or later — is 22 tall to make room for its tick
  # marks, 16 where it names nothing or no datalist: Chrome. (Firefox's range is 20 either way.)
  it 'makes a range of a datalist taller by its tick marks' do
    s   = page_with('<input id="a" type="range" list="l"><input id="b" type="range" list="d"><input id="c" type="range">' \
                    '<datalist id="l"></datalist><div id="d"></div>')
    got = [size(s, 'a'), size(s, 'b'), size(s, 'c')]
    s.execute_script("document.getElementById('c').setAttribute('list', 'l')")
    expect(got << size(s, 'c')).to eq([[129, 22], [129, 16], [129, 16], [129, 22]])
  end

  it 'sizes a field again as its attributes change' do
    s   = page_with('<input id="t">')
    got = ['t.size = 4', 't.removeAttribute("size")', 't.type = "number"; t.min = 0; t.max = 10', 't.step = "any"'].map {|js|
      s.execute_script("const t = document.getElementById('t'); #{js}")
      size(s, 't')[0]
    }
    expect(got).to eq([57, 185, 56, 185])
  end

  it 'takes an option\'s label the way HTML defines it' do
    s = page_with('<select id="e"><option label="">a wide option text here</option></select>' \
                  '<select id="g1"><optgroup label="a very long group label indeed"><option>x</option></optgroup></select>' \
                  '<select id="g2"><optgroup><option>x</option></optgroup></select>')
    # `label=""` is not a label — the option's TEXT is (Chrome: 157, not the 22 an empty one gives).
    expect(size(s, 'e')).to eq([157, 19])
    # An optgroup's own label does not widen the control; only the 15px indent it puts on its
    # options does (Chrome: both of these are 44).
    expect(size(s, 'g1')).to eq(size(s, 'g2'))
    expect(size(s, 'g1')).to eq([44, 19])
  end

  it 'sizes a select from its widest option' do
    s = page_with('<select id="e"></select><select id="a"><option>a</option></select>' \
                  '<select id="b"><option>bbbb</option></select>' \
                  '<select id="g"><optgroup><option>a</option><option label="a much longer option label">x</option></optgroup></select>' \
                  '<select id="l" size="4"><option>one</option></select>')
    # Chrome: the widest option plus room for the arrow — 22 empty, then 30 / 52 / 179 — and a
    # listbox, which has no arrow, is that width plus its 2px of padding and 1px of border a side.
    expect(size(s, 'e')).to eq([22, 19])
    expect(size(s, 'a')).to eq([30, 19])
    expect(size(s, 'b')).to eq([52, 19])
    # …counting an `<optgroup>`'s options — indented by four spaces under it, as Chrome draws them — and
    # taking an option's `label` attribute over its text.
    expect(size(s, 'g')).to eq([194, 19])
    expect(size(s, 'l')).to eq([28.25, 70])
  end

  it 'resets the whole font, not just the size and the family' do
    # The UA rule is the `font` SHORTHAND — `font: 400 13.3333px Arial` — so a control inside bold,
    # italic, coloured, letter-spaced text still reports 400 / normal / black / normal, and a page
    # with a root `line-height` does not make its buttons taller. All Chrome-measured.
    s = page_with('<style>body { line-height: 1.5; color: rgb(200, 0, 0); letter-spacing: 2px }' \
                  '#h { font-weight: bold; font-style: italic }</style>' \
                  '<div id="h"><button id="b">Pay now</button><input id="t"></div>')
    expect(style(s, 'b', 'fontWeight', 'fontStyle', 'lineHeight', 'color', 'letterSpacing'))
      .to eq(['400', 'normal', 'normal', 'rgb(0, 0, 0)', 'normal'])
    expect(size(s, 'b')).to eq([67.14, 21])   # Chrome: 67.13 x 21 — not the 27 a 1.5 line box gives
    expect(size(s, 't')).to eq([185, 21])
  end

  it 'takes an image input for the image or the label it is, and an unknown type for a text field' do
    s = page_with('<input id="im" type="image" alt=""><input id="im2" type="image" width="100" height="40">' \
                  '<input id="u" type="wibble"><input id="k" type="constructor">')
    # Chrome: an `image` has no chrome, and no box where its label is empty until something decodes, and takes the
    # `width`/`height` content attributes as presentation hints the way an `<img>` does.
    expect(size(s, 'im')).to  eq([0, 0])
    expect(size(s, 'im2')).to eq([100, 40])
    expect(style(s, 'im', 'borderTopStyle', 'backgroundColor')).to eq(['none', 'rgba(0, 0, 0, 0)'])
    # …its label — its `alt`, its `title` where it has none, else `Submit` — as wide as the text, whatever display it has
    # (Chrome, which puts a 16px icon before it; Firefox fills a block, and says `Submit Query` whatever the title).
    s2 = page_with('<input id="alt" type="image" alt="hello"><input id="title" type="image" title="hello"><input id="none" type="image">' \
                   '<input id="submit" type="image" alt="Submit"><input id="block" type="image" alt="hello" style="display:block">' \
                   '<input id="sized" type="image" alt="hello" width="100" height="40"><span id="text" style="font-size:13.3333px">hello</span>')
    alt = size(s2, 'alt')
    expect(alt).to eq([size(s2, 'text')[0], 15])
    expect(size(s2, 'title')).to eq(alt)
    s2.execute_script("document.head.append(Object.assign(document.createElement('style'), {textContent: '#alt::before, #alt::after { content: \"zzzzzz\" }'}))")
    expect(size(s2, 'alt')).to eq(alt)
    expect(size(s2, 'block')).to eq(alt)
    expect(size(s2, 'none')).to eq(size(s2, 'submit'))
    expect(size(s2, 'sized')).to eq([100, 40])
    # An unknown type is a text field — including one that names an `Object.prototype` member,
    # which reached the prototype of the type table and measured a FUNCTION as its label.
    expect(size(s, 'u')).to eq([185, 21])
    expect(size(s, 'k')).to eq([185, 21])
  end

  it 'floors a border box at the border and padding inside it' do
    # Chrome: `width: 5px` on a `<button>` is 16 — its own chrome — not 5. A control is
    # `border-box`, so this is newly reachable on every sized button and select.
    s = page_with('<button id="b" style="width: 5px">x</button>' \
                  '<input id="s" type="submit" value="Go" style="max-width: 10px">')
    expect(size(s, 'b')).to eq([16, 21])
    expect(size(s, 's')).to eq([16, 21])
  end

  it 'resolves a CSS-wide keyword on a control the way the computed value does' do
    # `revert` means the UA sheet's value and `inherit` the parent's — and the BOX has to agree
    # with `getComputedStyle` about it. The layout side read the cascade directly, where a keyword
    # parses as no length at all, so the edge silently became 0. All three Chrome-measured.
    s = page_with('<div style="border: 10px solid red; padding: 7px">' \
                  '<button id="r" style="padding: revert">x</button>' \
                  '<button id="h" style="border-width: inherit; border-style: inherit">x</button>' \
                  '<button id="i" style="padding: initial">x</button></div>')
    expect(size(s, 'r')).to eq([22.67, 21])
    expect(size(s, 'h')).to eq([38.67, 37])
    expect(size(s, 'i')).to eq([10.67, 19])
  end

  it 'reports the chrome through getComputedStyle, where the author cascade can override it' do
    s = page_with('<button id="b">x</button><input id="t"><textarea id="a"></textarea>' \
                  '<select id="s"></select><select id="l" size="4"></select>')
    expect(style(s, 'b', 'borderTopWidth', 'borderTopStyle', 'paddingLeft', 'backgroundColor'))
      .to eq(['2px', 'outset', '6px', 'rgb(239, 239, 239)'])
    expect(style(s, 't', 'borderTopStyle', 'borderTopColor', 'boxSizing'))
      .to eq(['inset', 'rgb(118, 118, 118)', 'content-box'])
    expect(style(s, 'a', 'fontFamily', 'fontSize', 'paddingTop')).to eq(['monospace', '13.3333px', '2px'])
    # A dropdown is a grey button face; a LISTBOX is a white scrolling pane.
    expect(style(s, 's', 'backgroundColor', 'boxSizing')).to eq(['rgb(239, 239, 239)', 'border-box'])
    expect(style(s, 'l', 'backgroundColor')).to eq(['rgb(255, 255, 255)'])
  end

  it 'lets an author declaration outrank the UA value' do
    s = page_with('<style>#b { border: 0; padding: 0; font: 16px sans-serif; background: red }</style>' \
                  '<button id="b">Pay now</button>')
    expect(style(s, 'b', 'borderTopWidth', 'paddingLeft', 'fontSize', 'backgroundColor'))
      .to eq(['0px', '0px', '16px', 'rgb(255, 0, 0)'])
    # …and the box follows the cascade, not the UA sheet: the label alone, in the author's font.
    expect(size(s, 'b')).to eq([61.37, 18])   # Chrome: 61.38 x 18
  end

  it 'keeps a control out of its parent font, as a browser does' do
    s = page_with('<div style="font-size: 30px"><button id="b">x</button><span id="p">x</span></div>')
    expect(style(s, 'b', 'fontSize')).to eq(['13.3333px'])
    expect(style(s, 'p', 'fontSize')).to eq(['30px'])
  end

  it 'measures a sized control the way its own box-sizing says' do
    # Chrome: a `<button>` / `<select>` is `border-box` — its declared height is the WHOLE box —
    # while a text `<input>` is `content-box`, so its border and padding sit outside the 100px.
    s = page_with('<style>#b, #s { height: 20px } #t { width: 100px }</style>' \
                  '<button id="b">x</button><select id="s"></select><input id="t">')
    expect(size(s, 'b')[1]).to eq(20)
    expect(size(s, 's')[1]).to eq(20)
    expect(size(s, 't')[0]).to eq(108)
  end

  it 'gives a checkbox and a radio the margins the UA gives them' do
    s = page_with('<label><input id="c" type="checkbox"><input id="r" type="radio"><span id="l">Yes</span></label>')
    # Chrome's `margin: 3px 3px 3px 4px` is the only thing between the box and the word beside it.
    expect(style(s, 'c', 'marginTop', 'marginRight', 'marginBottom', 'marginLeft'))
      .to eq(['3px', '3px', '3px', '4px'])
    # …and a radio's are not a checkbox's: 5px on the left, and nothing at the bottom.
    expect(style(s, 'r', 'marginTop', 'marginRight', 'marginBottom', 'marginLeft'))
      .to eq(['3px', '3px', '0px', '5px'])
    # KNOWN GAP, not this sheet's: the inline flow ignores an ATOMIC inline's margins — an
    # `<img style="margin: 0 10px">` and an `inline-block` span lose them too — so the checkbox
    # sits at x=0 where Chrome puts it at 4, and the word beside it at 13 rather than 20.
    expect(size(s, 'c')).to eq([13, 13])
  end

  it 'sizes the date and time family to the segments it shows' do
    s = page_with('<input id="d" type="date"><input id="t" type="time">' \
                  '<input id="dt" type="datetime-local"><input id="m" type="month"><input id="w" type="week">')
    expect(size(s, 'd')).to  eq([124.33, 24])
    expect(size(s, 't')).to  eq([103, 24])
    expect(size(s, 'dt')).to eq([210.33, 24])
    expect(size(s, 'm')).to  eq([154.33, 24])
    expect(size(s, 'w')).to  eq([146.33, 24])
    # …in a MONOSPACE font, so the segments line up as they are typed over.
    expect(style(s, 'd', 'fontFamily', 'paddingTop', 'paddingLeft')).to eq(['monospace', '0px', '1px'])
  end

  # …in the font they are in, and with the fields its attributes and its value call for: a year as long as the last the
  # control takes, seconds and their fraction where its step, its least time or its value has any. (Chrome's figures; HTML
  # leaves the fields to the engine, and Firefox, which draws others, shows the seconds and the fraction in the same cases.)
  it 'sizes a date and time field by its font, its step, its bounds and its value' do
    {
      'type="date" style="font: 20px sans-serif"'             => [169, 29],
      'type="time" style="font: 20px sans-serif"'             => [131, 31],
      'type="datetime-local" style="font: 20px sans-serif"'   => [270, 29],
      'type="month" style="font: 20px sans-serif"'            => [204, 29],
      'type="week" style="font: 20px sans-serif"'             => [190, 29],
      'type="date" style="font: 20px/30px monospace"'         => [179, 36],
      'type="date" style="letter-spacing: 2px"'               => [148.33, 24],
      'type="time" step="1"'                                  => [129, 24],
      'type="time" step="90"'                                 => [129, 24],
      'type="time" step="3600"'                               => [103, 24],
      'type="time" step="any"'                                => [103, 24],
      'type="time" step="0.1"'                                => [163, 24],
      'type="time" min="00:00:30"'                            => [129, 24],
      'type="time" value="13:05:00"'                          => [103, 24],
      'type="time" value="13:05:07"'                          => [129, 24],
      'type="time" value="13:05:07.5"'                        => [163, 24],
      'type="datetime-local" value="2020-01-01T10:00:05"'     => [236.33, 24],
      'type="date" max="2030-01-01"'                          => [108.33, 24],
      'type="date" max="12030-01-01"'                         => [116.33, 24],
      'type="month" max="2030-01"'                            => [138.33, 24],
      'type="week" max="2030-W01"'                            => [130.33, 24]
    }.each do |attributes, expected|
      expect(size(page_with(%(<input id="c" #{attributes}>)), 'c')).to eq(expected), attributes
    end
  end

  # Letter spacing widens every text a date or time field shows but the narrow no-break space before AM / PM, which Chrome
  # draws as a flex item of its own, unspaced: `letter-spacing: 10px` makes a time field 70 wider, 100 with seconds, a
  # datetime-local 210, a date 120. (Firefox spaces it too, its fields other than Chrome's.)
  it 'spaces the letters of a date and time field but the space before AM and PM' do
    types = %w[time time date datetime-local]
    s     = page_with(types.each_with_index.map {|t, i| %(<input id="u#{i}" type="#{t}"#{' step="1"' if i == 1}>) }.join +
                      types.each_with_index.map {|t, i| %(<input id="s#{i}" type="#{t}"#{' step="1"' if i == 1} style="letter-spacing:10px">) }.join)
    got   = types.each_index.map {|i| (size(s, "s#{i}")[0] - size(s, "u#{i}")[0]).round }
    expect(got).to eq([70, 100, 120, 210])
  end

  it 'sizes a time field again as its value or its step changes' do
    s = page_with('<input id="c" type="time">')
    expect(size(s, 'c')).to eq([103, 24])
    s.execute_script("document.getElementById('c').value = '13:05:07'")
    expect(size(s, 'c')).to eq([129, 24])
    s.execute_script("document.getElementById('c').value = ''")
    expect(size(s, 'c')).to eq([103, 24])
    s.execute_script("document.getElementById('c').step = '0.5'")
    expect(size(s, 'c')).to eq([163, 24])
  end

  # A file field is 34 zeros of its font wide in Chrome, and its line holds its button. A `line-height` of the button's is
  # the exception Chrome makes of it, where Firefox, as CSS Pseudo-Elements 4 §5.1 says, restricts no property.
  it 'sizes a file field by its font and its button' do
    {
      'input { font: 16px sans-serif }'                                                                   => [303, 24],
      'input { font: 20px/30px monospace }'                                                               => [408, 30],
      'input { zoom: 2 }'                                                                                 => [505, 43],
      '::file-selector-button { padding: 10px 20px }'                                                     => [253, 39],
      '::file-selector-button { border: 0; padding: 0 }'                                                  => [253, 15],
      '::file-selector-button { display: none }'                                                          => [253, 15],
      '::file-selector-button { width: 400px }'                                                           => [253, 21],
      '::file-selector-button { height: 60px }'                                                           => [253, 60],
      '::file-selector-button { min-height: 50px }'                                                       => [253, 50],
      '::file-selector-button { line-height: 40px }'                                                      => [253, 46],
      '::file-selector-button { margin: 5px; padding: 8px 16px; border: 0; font-size: 20px }'             => [253, 49]
    }.each do |css, expected|
      expect(size(page_with(%(<style>#{css}</style><input id="c" type="file">)), 'c')).to eq(expected), css
    end
  end

  # (Chrome; Firefox's the same but for the width of the margin and the padding, and its colours)
  it 'gives a file field\'s button a button\'s box' do
    s = page_with('<div style="color: red; font: 20px/30px serif"><input id="c" type="file"></div>')
    expect(s.evaluate_script(<<~JS)).to eq(['1px 6px', '0px 4px 0px 0px', '2px outset rgb(0, 0, 0)', 'border-box', 'nowrap', 'normal', 'rgb(0, 0, 0)'])
      (cs => [cs.padding, cs.margin, cs.border, cs.boxSizing, cs.whiteSpace, cs.lineHeight, cs.color])(
        getComputedStyle(document.getElementById('c'), '::file-selector-button'))
    JS
  end

  it 'stands a control of a vertical writing mode on its end' do
    s = page_with('<style>input, select, textarea, progress, meter { writing-mode: vertical-lr }</style>' \
                  '<input id="t"><input id="n" type="number"><input id="r" type="range"><input id="c" type="color">' \
                  '<input id="f" type="file"><textarea id="a"></textarea><select id="s"><option>abcdef</select>' \
                  '<progress id="p"></progress><meter id="m"></meter><input id="b" type="submit">')
    # Chrome: each the width and height of the horizontal one, the other way round.
    expect(%w[t n r c f a s p m b].to_h {|id| [id, size(s, id)] }).to eq(
      't' => [21, 185],
      'n' => [21, 185],
      'r' => [16, 129],
      'c' => [27, 50],
      'f' => [21, 253],
      'a' => [42, 201],
      's' => [19, 63],
      'p' => [16, 160],
      'm' => [16, 80],
      'b' => [21, 57.5]   # Chrome: 57.48
    )
  end

  it 'lets a control take a flex line\'s cross size over its own' do
    # Chrome, in a 100px row and a 200px column: a control whose height (or width) comes from the
    # element rather than its content still stretches to the line. `align-items: center` does not.
    s = page_with('<style>.row { display: flex; height: 100px; width: 600px }' \
                  '.col { display: flex; flex-direction: column; width: 200px }</style>' \
                  '<div class="row"><input id="ri"><select id="rs"><option>one</option></select>' \
                  '<textarea id="rt"></textarea><input id="rc" type="checkbox"></div>' \
                  '<div class="row" style="align-items: center"><input id="ci"></div>' \
                  '<div class="col"><select id="cs"><option>one</option></select><input id="cx"></div>')
    expect(size(s, 'ri')).to eq([185, 100])
    expect(size(s, 'rs')).to eq([45, 100])
    expect(size(s, 'rt')).to eq([201, 100])
    expect(size(s, 'rc')).to eq([13, 94])        # 100 less its own 3px margins
    expect(size(s, 'ci')).to eq([185, 21])
    expect(size(s, 'cs')).to eq([200, 19])
    expect(size(s, 'cx')).to eq([200, 21])
  end

  it 'scrolls a textarea, and nothing else that does not' do
    s = page_with('<textarea id="a" style="width: 80px; height: 30px">one two three four five six seven</textarea>' \
                  '<input id="t" value="a value far too long for the box">')
    expect(style(s, 'a', 'overflowY')).to eq(['auto'])
    expect(style(s, 't', 'overflowY')).to eq(['clip'])
    expect(s.evaluate_script(<<~JS)).to eq(20)
      (() => { const a = document.getElementById('a'); a.scrollTop = 20; return a.scrollTop })()
    JS
  end

  it 'makes a listbox as tall as the rows it shows' do
    s = page_with('<select id="s4" size="4"><option>one</option></select>' \
                  '<select id="m" multiple><option>one</option></select>' \
                  '<select id="one" multiple size="1"><option>one</option></select>' \
                  '<select id="over" multiple size="2147483648"><option>one</option></select>')
    expect(size(s, 's4')[1]).to eq(70)   # Chrome: 70 (4 rows of 17, plus the 1px border)
    expect(size(s, 'm')[1]).to  eq(70)   # a bare `multiple` shows 4 rows
    expect(size(s, 'over')[1]).to eq(70) # …as one whose `size` is past a `long`'s (Firefox)
    # An explicit `size="1"` is one row — but with `multiple` still a list box (HTML rendering §15.5.15: "multiple
    # attribute present, or … display size greater than 1"), white as Firefox draws it; Chrome draws a drop-down there.
    expect(size(s, 'one')[1]).to eq(19)
    expect(style(s, 'one', 'backgroundColor')).to eq(['rgb(255, 255, 255)'])
  end

  it 'does not render a hidden input at all' do
    # …whatever the page declares: Chrome's UA rule is `display: none !important`, the one rule in
    # this sheet an author cannot override.
    s = page_with('<style>#h { display: block; width: 50px; height: 20px }</style>' \
                  '<input id="h" type="hidden" value="x"><div id="d">after</div>')
    expect(style(s, 'h', 'display')).to eq(['none'])
    expect(size(s, 'h')).to eq([0, 0])
    expect(s.evaluate_script("document.getElementById('d').getBoundingClientRect().top")).to eq(0)
  end
  # A `<button>` is as wide as its content wants, whatever display the page gives it and however
  # much room it is offered — HTML's button layout IS the shrink-to-fit algorithm. A block-level
  # one filled its container here, which is a container-wide click target where Chrome draws a
  # button around the label. (`html/rendering/widgets/button-layout/shrink-wrap`, Chrome-measured:
  # a button whose content wants 250 and cannot go below 100 is 100 / 200 / 250 wide in a 50 /
  # 200 / 300px block.)
  it 'shrink-wraps a button whatever its display' do
    s = page_with(<<~HTML)
      <style>
        button { border: none; margin: 0; padding: 0 }
        button > span { width: 50px; display: inline-block }
        button > span.wide { width: 100px }
      </style>
      #{[50, 200, 300].each_with_index.map {|w, i|
        %(<div style="width:#{w}px"><button id="b#{i}" style="display:block">) +
        '<span class="wide">x</span><span>x</span><span>x</span><span>x</span></button></div>'
      }.join}
    HTML
    expect(size(s, 'b0')[0]).to eq(100)
    expect(size(s, 'b1')[0]).to eq(200)
    expect(size(s, 'b2')[0]).to eq(250)
  end

  # …and its box is the UA's, not the page's: every block-level `display` spelling gives the same
  # flow-root button, which is what keeps `display: table` from turning one into a table.
  it 'keeps a button a flow-root box whatever display it is given' do
    s = page_with(<<~HTML)
      <div style="width:300px">
        <div style="float:left;width:100px;height:100px;margin:10px"></div>
        <button id="b" style="display:table"><div style="float:left;width:100px;height:100px;margin:10px"></div></button>
      </div>
    HTML
    # Beside the float, containing its own, and as wide as what it holds.
    expect(s.evaluate_script("document.getElementById('b').offsetLeft")).to eq(120)
    expect(size(s, 'b')).to eq([136, 126])   # the float's 120px margin box, plus the button's chrome
  end


  # A control's percentage height is resolved against zero for its least height in a column, as its percentage width is for
  # its least width (CSS Sizing 3 §5.2.2, "in the corresponding axis"): the column squeezes it to the room its sibling leaves.
  # A button keeps its label (Chrome 122.69 here, Firefox 105.8).
  it 'lets a column squeeze a control of a percentage length, vertical or not' do
    expect_boxes(
      '<div class="m" style="display:inline-flex;flex-direction:column;width:40px;height:300px"><div class="m" style="flex:0 0 200px"></div><input class="m" type="text" style="writing-mode:vertical-lr;height:100%;appearance:none;border:0;padding:0;margin:0"></div>' =>
        [[0, 0, 40, 300], [0, 0, 40, 200], [0, 200, 40, 100]],
      '<div class="m" style="display:inline-flex;flex-direction:column;width:40px;height:300px"><div class="m" style="flex:0 0 200px"></div><input class="m" type="range" style="writing-mode:vertical-lr;height:100%;appearance:none;border:0;padding:0;margin:0"></div>' =>
        [[0, 0, 40, 300], [0, 0, 40, 200], [0, 200, 40, 100]],
      '<div class="m" style="display:inline-flex;flex-direction:column;width:40px;height:300px"><div class="m" style="flex:0 0 200px"></div><input class="m" type="text" style="writing-mode:vertical-lr;height:calc(10px + 50%);appearance:none;border:0;padding:0;margin:0"></div>' =>
        [[0, 0, 40, 300], [0, 0, 40, 200], [0, 200, 40, 100]],
      '<div class="m" style="display:inline-flex;flex-direction:column;width:40px;height:300px"><div class="m" style="flex:0 0 200px"></div><input class="m" type="text" style="writing-mode:vertical-lr;height:100%;box-sizing:border-box;padding:5px"></div>' =>
        [[0, 0, 40, 300], [0, 0, 40, 200], [0, 200, 40, 100]],
      '<div class="m" style="display:flex;flex-direction:column;width:40px;height:300px"><div class="m" style="flex:0 0 200px"></div><input class="m" type="text" style="height:100%"></div>' =>
        [[0, 0, 40, 300], [0, 0, 40, 200], [0, 200, 40, 100]]
    )
  end

  # The client box and the scrolling area of a text input are its text's: its inline padding is around the inner editor
  # that scrolls, in Chrome 159 and Firefox 162 (a CSSWG resolution, csswg-drafts#13502), where CSSOM View's text, the
  # padding box of any element, has 140 of each. Its block padding stays within, and every other control's and a textarea's
  # both.
  it 'gives a text input the client box of its text' do
    s = page_with(<<~HTML)
      <style>input, textarea { border: 5px solid; width: 100px; height: 100px; padding: 10px 20px; box-sizing: content-box }</style>
      <input id="text"><input id="search" type="search"><input id="password" type="password"><input id="email" type="email">
      <input id="vertical" style="writing-mode: vertical-rl"><input id="button" type="button"><textarea id="area"></textarea>
      <input id="long" value="#{'long ' * 60}">
    HTML
    client = ->(id) { s.evaluate_script("(e => [e.clientLeft, e.clientTop, e.clientWidth, e.clientHeight])(document.getElementById('#{id}'))") }
    expect(%w[text search password email].map(&client)).to eq([[25, 5, 100, 120]] * 4)
    expect(client.call('vertical')).to eq([5, 15, 140, 100])
    expect(%w[button area].map(&client)).to eq([[5, 5, 140, 120]] * 2)
    expect(s.evaluate_script('[text.scrollWidth, text.scrollHeight, text.offsetWidth]')).to eq([100, 120, 150])
    expect(s.evaluate_script('(long.scrollLeft = 1e6, Math.abs(long.scrollLeft - (long.scrollWidth - long.clientWidth)) <= 1)')).to be(true)
  end

  # What HTML's rendering section leaves out of a control's style and Chrome 159 and Firefox 162 agree on.
  it 'gives a control the cursor, the wrapping and the selection it has in both engines' do
    s = page_with(<<~HTML)
      <input id="submit" type="submit" value="a  b"><input id="date" type="date"><input id="color" type="color"><input id="hidden" type="hidden"><input id="file" type="file">
      <select id="select"><optgroup id="group" label="g"><option id="option">o</optgroup></select><label id="label">l</label>
    HTML
    expect(style(s, 'submit', 'white-space', 'user-select')).to eq(%w[pre none])
    expect(%w[date color label].map {|id| style(s, id, 'cursor') }).to eq([['default']] * 3)
    expect(%w[select file option].map {|id| style(s, id, 'text-wrap-mode') }).to eq([['nowrap']] * 3)
    expect(%w[group option].map {|id| style(s, id, 'font-weight') }).to eq([['700'], ['400']])
    expect(style(s, 'hidden', 'padding-left', 'border-top-width', 'border-top-style')).to eq(%w[0px 0px none])
  end
end
