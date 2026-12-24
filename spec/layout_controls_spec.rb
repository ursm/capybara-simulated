# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# Where a form control puts what is in it, and the box it has. Every figure is Chrome's of the same markup, to a pixel, and
# Firefox's but for the widths of its own text, where nothing else is said.
RSpec.describe 'the layout of form controls' do
  bare = 'padding:0;border:0;font:inherit;width:80px'

  # HTML §15.5.2: a button's content, as tall as it is, in the middle of a taller box — whatever its `display` is but a flex
  # or a grid container's, which place their items themselves.
  it "centres a button's content in its height" do
    expect_boxes(
      %(<button class="m" style="#{bare};height:60px"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]],
      %(<button class="m" style="#{bare};min-height:60px;display:block"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]],
      %(<button class="m" style="#{bare};height:60px;padding:9px 0 3px"><p class="m" style="margin:4px 0">a</p><i class="m" style="float:left">f</i></button>) =>
        [[0, 0, 80, 60], [0, 13, 80, 22], [0, 39, 10, 22]],
      %(<button class="m" style="#{bare};height:60px"><i class="m" style="position:absolute">o</i></button>) =>
        [[0, 0, 80, 60], [40, 30, 10, 22]],
      %(<button class="m" style="#{bare};height:60px"><p class="m" style="height:50%;margin:0">a</p></button>) =>
        [[0, 0, 80, 60], [0, 15, 80, 30]],
      %(<button class="m" style="all:unset;display:block;height:60px;width:80px"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [0, 19, 10, 22]],
      %(<button class="m" style="#{bare};height:60px;writing-mode:vertical-rl"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [29, 25, 22, 10]],
      # (…at its start where it is taller than the box)
      %(<button class="m" style="#{bare};height:10px"><b class="m">a</b></button>) =>
        [[0, 0, 80, 10], [35, 0, 10, 22]],
      %(<button class="m" style="#{bare};height:60px;display:flex"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [0, 0, 10, 60]],
      %(<button class="m" style="#{bare};height:60px;display:grid"><b class="m">a</b><b class="m">b</b></button>) =>
        [[0, 0, 80, 60], [0, 0, 80, 30], [0, 30, 80, 30]]
    )
  end

  it "centres a button's content in the height its container gives it" do
    expect_boxes(
      %(<div style="display:flex;height:60px"><button class="m" style="#{bare}"><b class="m">a</b></button></div>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]],
      %(<div style="display:grid;height:60px"><button class="m" style="#{bare}"><b class="m">a</b></button></div>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]],
      %(<div style="position:relative;height:60px"><button class="m" style="#{bare};position:absolute;height:100%"><b class="m">a</b></button></div>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]]
    )
  end

  # …its baseline its content's, wherever that is, within its border box where it scrolls (CSS Box Alignment 3 §9.1).
  it 'hangs a button from its line by its centred content' do
    expect_boxes(
      %(<i class="m">x</i><button class="m" style="#{bare};height:60px"><b class="m">a</b></button>) =>
        [[0, 19, 10, 22], [10, 0, 80, 60], [45, 19, 10, 22]],
      %(<i class="m">x</i><button class="m" style="#{bare};height:60px">a<br>b</button>) =>
        [[0, 30, 10, 22], [10, 0, 80, 60]],
      %(<i class="m">x</i><button class="m" style="#{bare};height:10px;overflow:hidden">a</button>) =>
        [[0, 0, 10, 22], [10, 7, 80, 10]],
      %(<div style="display:flex;align-items:baseline"><i class="m">x</i><button class="m" style="#{bare};height:60px"><b class="m">a</b></button></div>) =>
        [[0, 19, 10, 22], [10, 0, 80, 60], [45, 19, 10, 22]],
      # (…Firefox's: one whose lines run across the line has no baseline in it but its margin box's bottom. Chrome's is its
      # content box's, 3px up)
      %(<i class="m">x</i><button class="m" style="#{bare};height:60px;padding:3px;writing-mode:vertical-lr"></button>) =>
        [[0, 43, 10, 22], [10, 0, 80, 60]]
    )
  end

  # HTML §15.5.2 has a button's content centred by an `align-content` a page can set (csswg-drafts#14190). Neither browser
  # does so in a release: 19 in both.
  it "places a button's content by its `align-content`" do
    expect_boxes(
      %(<button class="m" style="#{bare};height:60px;align-content:start"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [35, 0, 10, 22]],
      %(<button class="m" style="#{bare};height:60px;align-content:end"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [35, 38, 10, 22]]
    )
  end

  # CSS Box Alignment 3 §5.1.1: any block container's contents, as one, in its content box.
  it "places a block's contents by its `align-content`" do
    expect_boxes(
      '<div class="m" style="height:60px;align-content:center"><p class="m" style="margin:5px 0">a</p></div>' =>
        [[0, 0, 300, 60], [0, 19, 300, 22]],
      '<div class="m" style="height:60px;align-content:end"><p class="m" style="margin:5px 0">a</p></div>' =>
        [[0, 0, 300, 60], [0, 33, 300, 22]],
      # (…a formatting context of its own, by any value but `normal`)
      '<div class="m" style="align-content:start"><p class="m" style="margin:5px 0">a</p></div>' =>
        [[0, 0, 300, 32], [0, 5, 300, 22]],
      '<div class="m" style="min-height:60px;align-content:center"><b class="m">a</b><i class="m" style="float:left;height:30px">f</i></div>' =>
        [[0, 0, 300, 60], [10, 15, 10, 22], [0, 15, 10, 30]],
      '<div class="m" style="height:10px;align-content:center"><b class="m">a</b></div>' =>
        [[0, 0, 300, 10], [0, 0, 10, 22]],
      '<div class="m" style="height:10px;align-content:unsafe center"><b class="m">a</b></div>' =>
        [[0, 0, 300, 10], [0, -6, 10, 22]],
      '<div class="m" style="height:60px;align-content:space-between"><b class="m">a</b></div>' =>
        [[0, 0, 300, 60], [0, 0, 10, 22]],
      '<div class="m" style="height:60px;align-content:space-evenly"><b class="m">a</b></div>' =>
        [[0, 0, 300, 60], [0, 19, 10, 22]],
      '<div style="display:flex;height:60px"><div class="m" style="align-content:center"><b class="m">a</b></div></div>' =>
        [[0, 0, 10, 60], [0, 19, 10, 22]],
      '<div style="display:grid;height:60px"><div class="m" style="align-content:end"><b class="m">a</b></div></div>' =>
        [[0, 0, 300, 60], [0, 38, 10, 22]],
      '<i class="m">x</i><div class="m" style="display:inline-block;height:60px;align-content:center"><b class="m">a</b></div>' =>
        [[0, 19, 10, 22], [10, 0, 10, 60], [10, 19, 10, 22]],
      '<div class="m" style="height:60px;align-content:center;position:relative"><i class="m" style="position:absolute">o</i><b class="m">a</b></div>' =>
        [[0, 0, 300, 60], [0, 19, 10, 22], [0, 19, 10, 22]],
      '<div class="m" style="height:60px;width:100px;align-content:center;writing-mode:vertical-rl"><b class="m">a</b></div>' =>
        [[0, 0, 100, 60], [39, 0, 22, 10]],
      '<fieldset class="m" style="height:60px;align-content:end;margin:0;padding:0;border:0"><legend class="m" style="padding:0">l</legend><b class="m">a</b></fieldset>' =>
        [[0, 0, 300, 60], [0, 0, 10, 22], [0, 38, 10, 22]],
      # (…a table cell's its `align-content`, and where that is `normal` its `vertical-align` — Firefox knows the latter alone)
      '<div style="display:table;height:60px"><div class="m" style="display:table-cell;width:20px;align-content:center"><b class="m">a</b></div><div class="m" style="display:table-cell;width:20px;vertical-align:bottom"><b class="m">a</b></div><div class="m" style="display:table-cell;width:20px;vertical-align:bottom;align-content:start"><b class="m">a</b></div></div>' =>
        [[0, 0, 20, 60], [0, 19, 10, 22], [20, 0, 20, 60], [20, 38, 10, 22], [40, 0, 20, 60], [40, 0, 10, 22]]
    )
  end

  # …the height its contents have, whatever size containment has the box take of them.
  it 'places the contents of a size-contained box by their own height' do
    expect_boxes(
      '<div class="m" style="contain:size;height:60px;align-content:center"><p class="m" style="margin:0">x</p></div>' =>
        [[0, 0, 300, 60], [0, 19, 300, 22]],
      '<div class="m" style="contain:size;height:60px;align-content:end"><b class="m">x</b></div>' =>
        [[0, 0, 300, 60], [0, 38, 10, 22]],
      %(<button class="m" style="#{bare};contain:size;height:60px"><b class="m">a</b></button>) =>
        [[0, 0, 80, 60], [35, 19, 10, 22]]
    )
  end

  # A list box is as wide as its widest row and as tall as so many of its tallest as it shows; an `<optgroup>`'s label is a
  # row, in bold, above its options, 20px in (HTML §15.5.16). The rows and the frame are Chrome's (Firefox's 2px borders and
  # options 19px tall with 4px of padding: 62x82 for the first).
  it 'sizes a list box by its rows' do
    expect_boxes(
      '<select class="m" multiple><option class="m" style="width:50px">a</option><option class="m">b</option></select>' =>
        [[0, 0, 56, 70], [1, 1, 54, 17], [1, 18, 54, 17]],
      '<select class="m" multiple size="3"><optgroup class="m" label="g"><option class="m" style="width:50px">a</option></optgroup><option class="m">b</option></select>' =>
        [[0, 0, 74, 53], [1, 1, 72, 34], [1, 18, 72, 17], [1, 35, 72, 17]],
      '<select class="m" size="2"><option class="m" style="width:50px;padding:5px 9px">a</option><option class="m">b</option></select>' =>
        [[0, 0, 70, 54], [1, 1, 68, 26], [1, 27, 68, 17]],
      '<select class="m" size="2" style="line-height:40px"><option class="m" style="width:50px">a</option></select>' =>
        [[0, 0, 56, 36], [1, 1, 54, 17]],
      # (…which no `line-height` of a row's own changes, in either browser)
      '<select class="m" multiple><option class="m" style="line-height:1.5;width:50px">a</option><option class="m" style="line-height:30px">b</option></select>' =>
        [[0, 0, 56, 70], [1, 1, 54, 17], [1, 18, 54, 17]],
      '<select class="m" size="3"><option class="m" style="height:30px;width:50px">a</option><option class="m">b</option></select>' =>
        [[0, 0, 56, 95], [1, 1, 54, 31], [1, 32, 54, 17]],
      # (…a row of another face as tall as that asks, and its text as wide as the case it is in)
      '<select class="m" multiple><option class="m" style="width:50px">日本語</option><option class="m">b</option></select>' =>
        [[0, 0, 56, 82], [1, 1, 54, 20], [1, 21, 54, 17]],
      '<select class="m" multiple><option class="m" style="text-transform:uppercase">xxxiii</option></select>' =>
        [[0, 0, 44, 70], [1, 1, 42, 17]],
      # (…a percentage of the width that is asked for none)
      '<style>.k * { max-width: 100% }</style><select class="m k" size="2"><option>a wide one</option></select>' =>
        [[0, 0, 70, 36]],
      '<select class="m" size="2"><option style="width:100%">a wide one</option></select>' =>
        [[0, 0, 70, 36]],
      '<select class="m" size="2"></select>' =>
        [[0, 0, 2, 34]],
      # (…on its line's text, by the UA style's `vertical-align: text-bottom`)
      '<i class="m">x</i><select class="m" size="2"><option class="m" style="width:50px">a</option></select>' =>
        [[0, 14, 10, 22], [10, 0, 56, 36], [11, 1, 54, 17]]
    )
  end

  it 'sizes a list box again as its labels change' do
    markup  = ->(group, option) { %(<select id="m" size="4"><optgroup label="#{group}"><option label="#{option}">a</option></optgroup></select>) }
    page    = ->(body) { ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!doctype html><meta charset=utf-8>#{body}"]] } }
    width   = 'document.getElementById("m").getBoundingClientRect().width'
    fresh   = ->(*labels) {
      s = simulated_session(page.(markup.(*labels)))
      s.visit '/'
      s.evaluate_script(width)
    }
    session = simulated_session(page.(markup.('g', 'o')))
    session.visit '/'
    got = [session.evaluate_script(width)]
    session.execute_script('document.querySelector("optgroup").label = "a much longer label"')
    got << session.evaluate_script(width)
    session.execute_script('document.querySelector("option").label = "a label that is longer than that one"')
    got << session.evaluate_script(width)

    expect(got).to eq([fresh.('g', 'o'), fresh.('a much longer label', 'o'), fresh.('a much longer label', 'a label that is longer than that one')])
    expect(got).to eq(got.sort.uniq)
  end

  # A checkbox or a radio button of `appearance: none` is a box like any other, its `::before` its content; a native one is
  # its widget, whatever padding and border it declares.
  it 'lays out a checkbox of no native appearance as an ordinary box' do
    mark = '<style>.k::before { content: ""; display: block; width: 10px; height: 6px }</style>'
    expect_boxes(
      '<i class="m">x</i><input type="checkbox" class="m" style="appearance:none;margin:0">' =>
        [[0, 0, 10, 22], [10, 17, 0, 0]],
      '<input type="radio" class="m" style="appearance:none;margin:0;padding:3px;border:2px solid;vertical-align:top">' =>
        [[0, 0, 10, 10]],
      %(#{mark}<i class="m">x</i><input type="checkbox" class="m k" style="appearance:none;margin:0;vertical-align:top">) =>
        [[0, 0, 10, 22], [10, 0, 10, 6]],
      '<div class="m" style="display:flex;height:40px"><input type="checkbox" class="m" style="appearance:none;margin:0;width:20px;border:1px solid"></div>' =>
        [[0, 0, 300, 40], [0, 0, 20, 40]],
      '<input type="checkbox" class="m" style="margin:0;padding:3px;border:2px solid;width:30px;height:20px">' =>
        [[0, 0, 30, 20]]
    )
  end

  # CSS Positioned Layout 3 §4.1: no control is a replaced box, so an auto size fills the room between two insets — but an
  # image button's image.
  it 'stretches an absolutely positioned control between its insets' do
    over  = ->(control) { %(<div style="position:relative;height:50px">#{control}</div>) }
    inset = 'position:absolute;inset:0;margin:0'
    expect_boxes(
      over.(%(<input type="checkbox" class="m" style="#{inset};appearance:none">)) =>
        [[0, 0, 300, 50]],
      over.(%(<input type="checkbox" class="m" style="#{inset};opacity:0">)) =>
        [[0, 0, 300, 50]],
      over.(%(<input class="m" style="#{inset};left:160px;right:160px">)) =>
        [[160, 0, 8, 50]],
      over.(%(<div class="m" style="#{inset};left:160px;right:160px;padding:4px"></div>)) =>
        [[160, 0, 8, 50]],
      over.(%(<input type="file" class="m" style="#{inset}">)) =>
        [[0, 0, 300, 50]],
      over.(%(<input class="m" style="#{inset};margin:4px;max-width:90px;min-height:70px">)) =>
        [[4, 4, 98, 76]],
      over.(%(<textarea class="m" style="#{inset}"></textarea>)) =>
        [[0, 0, 300, 50]],
      over.(%(<select class="m" style="#{inset}"><option>a</option></select>)) =>
        [[0, 0, 300, 50]],
      over.(%(<select multiple class="m" style="#{inset}"><option class="m">a</option></select>)) =>
        [[0, 0, 300, 50], [1, 1, 298, 17]],
      over.(%(<input type="submit" class="m" style="#{inset};top:auto;left:5px;right:5px">)) =>
        [[5, 29, 290, 21]],
      over.(%(<input type="radio" class="m" style="#{inset};margin:auto;width:10px;height:10px">)) =>
        [[145, 20, 10, 10]],
      over.(%(<input type="image" class="m" style="#{inset}" src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'/>">)) =>
        [[0, 0, 20, 10]]
    )
  end

  # …whose text is no scrollable overflow of it, of a native appearance or not.
  it 'does not scroll a drop-down to its text' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><meta charset=utf-8><select id="n" style="width:40px"><option>apple and a very long one</option></select><select id="b" style="width:40px;appearance:none"><option>apple and a very long one</option></select>']] })
    s.visit '/'
    expect(s.evaluate_script('["n", "b"].map(id => document.getElementById(id)).map(e => [e.scrollWidth, e.clientWidth])')).to eq([[38, 38], [38, 38]])
  end

  # HTML §15.5.13, §15.5.14: `10em` and `5em` by `1em`, `-0.2em` off the line — in a border box, as Chrome's; Firefox's
  # progress bar has its border outside, 162x18, and it stretches both.
  it 'sizes a progress bar and a meter by their font' do
    expect_boxes(
      '<progress class="m"></progress><meter class="m"></meter>' =>
        [[0, 4, 160, 16], [160, 4, 80, 16]],
      '<progress class="m" style="font-size:24px;vertical-align:top"></progress>' =>
        [[0, 0, 240, 24]],
      '<div style="display:flex;height:60px"><progress class="m"></progress><meter class="m"></meter></div>' =>
        [[0, 0, 160, 16], [160, 0, 80, 16]]
    )
  end

  # A colour's size is the UA style's, which nothing stretches (Chrome's figures; Firefox's 64x32), and it sits on its line
  # by its swatch; a file input's line is at the top of its box however tall that is; and a drop-down is as tall as its font
  # asks, whatever its `line-height`.
  it 'lays out a colour, a file and a drop-down as the browsers do' do
    expect_boxes(
      '<div style="display:flex;height:60px"><input type="color" class="m"></div>' =>
        [[0, 0, 50, 27]],
      '<i class="m">x</i><input type="color" class="m" style="height:60px">' =>
        [[0, 37, 10, 22], [10, 0, 50, 60]],
      '<i class="m">x</i><input type="color" class="m" style="width:auto;height:auto">' =>
        [[0, 0, 10, 22], [10, 9, 12, 14]],
      '<i class="m">x</i><input type="file" class="m" style="height:60px;width:200px">' =>
        [[0, 0, 10, 22], [10, 2, 200, 60]],
      '<select class="m" style="line-height:40px;width:60px;vertical-align:top"><option>a</option></select>' =>
        [[0, 0, 60, 19]]
    )
  end

  it "counts a list box's `text-indent` in its width" do
    expect_boxes(
      '<select class="m" style="font:inherit" size="2"><option class="m" style="text-indent:20px">abc</option></select>' =>
        [[0, 0, 55, 48], [1, 1, 53, 23]],
      '<select class="m" style="font:inherit;text-indent:20px" size="2"><option class="m">abc</option></select>' =>
        [[0, 0, 55, 48], [1, 1, 53, 23]]
    )
  end

  # CSS Sizing 4 §4: a control between its insets fills the room, its other axis through its ratio — within its bounds, which
  # its ratio carries to the other axis, as a plain box's.
  it 'takes the ratio of a control from the room it is stretched to' do
    expect_boxes(
      '<div style="position:relative;height:100px"><input class="m" style="position:absolute;inset:0;aspect-ratio:2;box-sizing:border-box"></div>' =>
        [[0, 0, 300, 150]],
      '<div style="position:relative;height:100px"><textarea class="m" style="position:absolute;left:0;right:0;aspect-ratio:4;box-sizing:border-box"></textarea></div>' =>
        [[0, 0, 300, 75]],
      '<div style="position:relative;height:100px"><select class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:2"><option>a</option></select></div>' =>
        [[0, 0, 200, 100]],
      '<div style="position:relative;height:100px"><select class="m" size="3" style="position:absolute;inset:0;aspect-ratio:2"><option>a</option></select></div>' =>
        [[0, 0, 300, 150]],
      '<div style="position:relative;height:100px"><input type="checkbox" class="m" style="position:absolute;inset:0;margin:0;aspect-ratio:4"></div>' =>
        [[0, 0, 300, 75]],
      '<div style="position:relative;height:100px"><input class="m" style="position:absolute;inset:0;aspect-ratio:2;box-sizing:border-box;max-height:40px"></div>' =>
        [[0, 0, 80, 40]],
      '<div style="position:relative;height:100px"><input class="m" style="position:absolute;inset:0;aspect-ratio:2;box-sizing:border-box;justify-self:center"></div>' =>
        [[50, 0, 200, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:2;max-width:140px"></div></div>' =>
        [[0, 0, 140, 70]],
      '<div style="display:flex;width:200px"><select class="m" size="3" style="flex:1;aspect-ratio:2"><option>a</option></select></div>' =>
        [[0, 0, 200, 100]],
      '<div style="display:grid;width:200px"><select class="m" size="3" style="aspect-ratio:2"><option>a</option></select></div>' =>
        [[0, 0, 200, 100]]
    )
  end

  # …its options boxes of the page's, where a drop-down's are in none.
  it 'hits an option of a list box' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><meta charset=utf-8><body style="margin:0"><select id="l" size="4"><option>a</option><optgroup label="g" id="g"><option id="o">b</option></optgroup></select><select id="d"><option>a</option></select>']] })
    s.visit '/'
    hits = s.evaluate_script(<<~JS)
      [[o, 5], [g, 5], [l, l.offsetHeight - 3], [d, 5]].map(([e, down]) => {
        const r = e.getBoundingClientRect();
        return document.elementFromPoint(r.x + 5, r.y + down).id;
      })
    JS
    expect(hits).to eq(%w[o g l d])
  end

  # …and as many of its tallest row high, a percentage padding of the rows that of its width there (Chrome 95.3 — and 212.4,
  # 292.4 and 148.4, its scroll bar's 15px out of the width; Firefox 125.6 in its larger font, 222.8, 302.8 and 158.8).
  it "sizes a list box by its rows' percentage padding" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} select{display:block} option{padding-block:10%}</style>
      <select size=4><option>alpha<option>b</select>
      <select size=4 style="width:200px"><option>alpha<option>b</select>
      <div style="display:flex;width:300px"><select size=4 style="flex:1"><option>alpha<option>b</select></div>
      <div style="width:120px"><select size=4 style="width:200px;max-width:100%"><option>alpha<option>b</select></div>
      <select size=4 style="width:300px;scrollbar-width:none"><option style="padding-block:calc(10% - 20px)">a</select>
      <select size=4 style="width:300px;scrollbar-width:none"><option style="padding-block:min(10%,5px)">a</select>
      <select size=4 style="width:300px;scrollbar-width:none"><option style="box-sizing:border-box;height:50px">a</select>
      <select size=4 style="width:300px;scrollbar-width:none;max-height:min-content"><option>alpha<option>b</select>
      <select size=4 style="width:300px;scrollbar-width:none;height:10px;min-height:min-content"><option>alpha<option>b</select>
      <div style="display:flex;flex-direction:column;width:300px"><select size=4 style="scrollbar-width:none;max-height:min-content"><option>a</select></div>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("select")].map((e) => Math.round(e.getBoundingClientRect().height * 10) / 10)')).to eq([95.3, 224.4, 304.4, 160.4, 144.4, 106, 240.4, 304.4, 304.4, 304.4])
    # (…a vertical one as wide, at its height: Chrome 95.3 and 304.4, 38.6 and 300 tall)
    expect(s.evaluate_script("[...document.querySelectorAll('select')].slice(0, 2).map((e, i) => { e.style.cssText = 'scrollbar-width:none;writing-mode:vertical-lr;' + (i ? 'height:300px' : ''); return Math.round(e.getBoundingClientRect().width * 10) / 10; })")).to eq([95.3, 304.4])
  end

  # (Chrome and Firefox: the control's own height for a list box, no bound at all for these others.)
  it 'bounds a control by the height of its content' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>* {height:10px;min-height:min-content} html, body, head {height:auto} option {height:auto}</style>
      <input type=range><meter></meter><progress></progress><iframe></iframe><input type=range style="height:300px;min-height:0;max-height:min-content">
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.body.children].map((e) => e.clientHeight)')).to eq([10, 10, 10, 150, 300])
  end

  # …so a click on a multiple select lands on the option at its centre, and picks that alone, as a press in the list does;
  # an element click of an option toggles it, as WebDriver's does, and so does one with the control key held (Chrome).
  it 'picks the option of a list box a click lands on' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><meta charset=utf-8><select id="l" multiple size="3"><option id="a">a</option><option id="b" selected>b</option><option>c</option></select><script>let changes = 0; l.addEventListener("change", () => changes++)</script>']] })
    s.visit '/'
    picked = -> { s.evaluate_script('[[...l.selectedOptions].map(o => o.text).join(""), changes]') }
    list   = s.find('#l')

    list.click
    expect(picked.call).to eq(['b', 0])
    s.find('#a').click
    expect(picked.call).to eq(['ab', 1])
    list.click
    expect(picked.call).to eq(['b', 2])
    list.click :control
    expect(picked.call).to eq(['', 3])
    list.double_click
    expect(picked.call).to eq(['b', 4])
    s.execute_script 'l.addEventListener("mousedown", (e) => e.preventDefault()); l.value = "a"'
    list.click
    expect(picked.call).to eq(['a', 4])
  end

  # Chrome and Firefox: `normal`, but in a drop-down of no native appearance.
  it "computes a native drop-down's `line-height` to `normal`" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><meta charset=utf-8><style>select { line-height: 40px }</style><select></select><select style="appearance:none"></select><select multiple></select>']] })
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("select")].map(e => getComputedStyle(e).lineHeight)')).to eq(%w[normal 40px 40px])
  end

  # `::placeholder` takes what `::first-line` does (css-pseudo-4 §4.3), `line-height` included, which a textarea's lines
  # are laid out by: Chrome's figures (Firefox leaves the textarea's own). A single-line field's is no matter of the
  # placeholder's (WPT input-placeholder-line-height.html).
  it "lays a textarea's placeholder out by a line-height of its own, and a field's by the field's" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><style>textarea, input { font: 16px/40px sans-serif } .p::placeholder { line-height: 80px }</style>
      <textarea id="own" rows="1" placeholder="x"></textarea><textarea id="set" class="p" rows="1" placeholder="x&#10;y"></textarea>
      <input id="plain" placeholder="x"><input id="field" class="p" placeholder="x">
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['own', 'set', 'plain', 'field'].map((id) => {
        const el = document.getElementById(id);
        return [getComputedStyle(el, '::placeholder').lineHeight === '80px', el.scrollHeight, el.offsetHeight];
      })
    JS
    expect(got).to eq([[false, 44, 46], [true, 164, 46], [false, 42, 46], [false, 42, 46]])
  end

  # A native drop-down's own `line-height` computes to `normal`, so that is what its options inherit; an `appearance: none`
  # one's is as declared. Chrome and Firefox.
  it "gives a drop-down's options no line-height the select declares" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><style>select { line-height: 40px } .l { line-height: 77px }</style>
      <select id="s"><option id="o">a<option id="l" class="l">b</select>
      <select id="n" style="appearance: none"><option id="p">a</select>
    HTML
    s.visit '/'
    got = s.evaluate_script("['s', 'o', 'l', 'n', 'p'].map((id) => getComputedStyle(document.getElementById(id)).lineHeight)")
    expect(got).to eq(%w[normal normal 77px 40px 40px])
  end

  # An empty textarea has a line for its caret, which it scrolls as tall as — what a script that fits it to its text reads
  # with its height at nothing. Chrome's figures; Firefox's font box is a pixel lower.
  it 'scrolls an empty textarea as tall as a line' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><style>textarea { height: 1px; font: 16px/20px monospace }</style>
      <textarea></textarea><textarea style="line-height: 40px"></textarea><textarea style="padding: 10px"></textarea>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("textarea")].map((t) => t.scrollHeight)')).to eq([24, 44, 40])
  end
end
