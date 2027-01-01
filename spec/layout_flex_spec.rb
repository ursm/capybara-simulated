# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/layout_measure'
require_relative 'support/chrome_figures'

# Flex MAIN-AXIS sizing, both ways round. A row already resolved its widths together; a column
# fell through to block flow, which stacks items correctly and sizes them not at all — a `flex: 1`
# pane was as tall as the words in it. Avo's sidebar is the shape that made it matter: its scroll
# area should be 887 (960 less the 73px profile row) and came out 960, which pushed the profile
# past the bottom of the sidebar, and `stimulus-use`'s `useClickOutside` — `onlyVisible: true` —
# then never closed the dropdown.
#
# Every figure below is a Chrome 151 measurement of the same markup (headless, 1024x768), taken in
# a 600px-wide container so the arithmetic in each expectation is visible.
RSpec.describe 'flex sizing' do
  include LayoutMeasure

  # Lay out one flex container and report `[x, y, width, height]` per item, with the container's
  # own box last — auto heights are half of what these examples are about.
  def flex(container, items, probes: [])
    body = <<~HTML
      <div id="c" style="width:600px;display:flex;#{container}">
        #{items.each_with_index.map {|item, i| %(<div id="i#{i}" style="#{item}">item#{i}</div>) }.join}
      </div>
    HTML
    ids = (0...items.length).map {|i| "#i#{i}" } + ['#c']
    boxes, text, line = measure(body, ids, probes: probes)
    [boxes.map {|b| b.map {|n| n.round(2) } }, text, line]
  end

  def heights(container, items) = flex(container, items).first.map {|b| b[3] }
  def tops(container, items)    = flex(container, items).first.map {|b| b[1] }

  describe 'a column' do
    it 'gives a grower what the fixed items leave' do
      # Chrome: 73 + 327 in a 400px column — the Avo sidebar.
      expect(heights('flex-direction:column;height:400px', ['height:73px', 'flex:1'])).to eq([73, 327, 400])
      # `flex: <n>` bases at 0%, so the WHOLE column is shared by the grow factors, not just what
      # is left over: 1 and 2 in 300px are 100 and 200.
      expect(heights('flex-direction:column;height:300px', ['flex:1', 'flex:2'])).to eq([100, 200, 300])
    end

    it 'takes space back from items that overflow it' do
      # Two 300px items in a 200px column shrink together (Chrome: 100 each), never past the
      # content each of them needs — a line of text is 18 tall, and a 20px column leaves both at
      # 18 rather than 10.
      expect(heights('flex-direction:column;height:200px', ['height:300px', 'height:300px'])).to eq([100, 100, 200])
      expect(heights('flex-direction:column;height:20px', ['', ''])).to eq([18, 18, 20])
      # `min-height: 0` is the page saying it means it, and then they do shrink.
      expect(heights('flex-direction:column;height:20px', ['min-height:0', 'min-height:0'])).to eq([10, 10, 20])
      # An item that cannot shrink keeps its size and its sibling gives up the whole deficit.
      expect(heights('flex-direction:column;height:100px', ['height:80px;flex-shrink:0', 'height:80px']))
        .to eq([80, 20, 100])
    end

    it 'reads flex-basis as a height, and a clamp frees the space it did not take' do
      # A basis is a CONTENT size unless `box-sizing` says otherwise, and a percentage one resolves
      # against the column's own main size: 120 and 30% of 300.
      expect(heights('flex-direction:column;height:300px', ['flex:0 0 120px', 'flex:0 0 30%'])).to eq([120, 90, 300])
      expect(heights('flex-direction:column;height:300px', ['flex:0 0 120px;padding:10px'])).to eq([140, 300])
      # §9.7: an item frozen at its `max-height` hands what it did not take back to the line, so
      # the other grower gets 220 — not the 150 an even split gives.
      expect(heights('flex-direction:column;height:300px', ['flex:1;max-height:80px', 'flex:1'])).to eq([80, 220, 300])
    end

    it 'floors an item at its content, capped by a height the page declared' do
      # `min-height: auto` on a flex item is its content — a `flex-basis: 0` item is still as tall
      # as the line it holds, even in a column with no height to hand out.
      expect(heights('flex-direction:column', ['flex:1 1 0px'])).to eq([18, 18])
      # …but a declared height caps that minimum (CSS Flexbox §4.5), so three lines in a 20px item
      # overflow it exactly as they do in block flow.
      expect(heights('flex-direction:column;height:300px', ['height:20px', 'flex:1'])).to eq([20, 280, 300])
    end

    it 'decides which way it flexes from the sizes the clamps leave, not from the bases' do
      # A `flex: 1` pane bases at 0 and is still floored at its content, so a 900px pane beside a
      # 50px header in a 300px column makes that line SHRINK: Chrome takes the header down to the
      # 18 its own text needs and leaves the pane at 900, overflowing the column.
      body = <<~HTML
        <div id="c" style="width:600px;display:flex;flex-direction:column;height:300px">
          <div id="head" style="height:50px">head</div>
          <div id="pane" style="flex:1"><div style="height:900px">tall</div></div>
        </div>
      HTML
      boxes, = measure(body, ['#head', '#pane', '#c'])
      expect(boxes.map {|b| b[3] }).to eq([18, 900, 300])
      # …and the column reports the overflow as what it scrolls.
      expect(boxes[2][3]).to eq(300)
    end

    it 'gives a SCROLLING item no automatic minimum at all' do
      # §4.5: a scroll container's automatic minimum is zero, which is what lets an
      # `overflow-y: auto` pane take the height its column hands it rather than the height of
      # everything inside it — Chrome makes it 227 of a 300px column beside a 73px row, where the
      # same pane with visible overflow holds all 900 and pushes its sibling out.
      pane = '<div style="height:900px">tall</div>'
      body = <<~HTML
        <div id="c" style="width:600px;display:flex;flex-direction:column;height:300px">
          <div id="scrolls" style="flex:1;overflow-y:auto">#{pane}</div>
          <div id="profile" style="height:73px">profile</div>
        </div>
      HTML
      boxes, = measure(body, ['#scrolls', '#profile'])
      expect(boxes.map {|b| [b[1], b[3]] }).to eq([[0, 227], [227, 73]])
      boxes, = measure(body.sub('overflow-y:auto', ''), ['#scrolls', '#profile'])
      expect(boxes.map {|b| [b[1], b[3]] }).to eq([[0, 900], [900, 18]])
    end

    it 'sizes itself from its items, and from the floor a min-height puts under them' do
      # An auto-height column is what its items consume — including a last item's bottom margin.
      expect(heights('flex-direction:column', ['height:40px', ''])).to eq([40, 18, 58])
      expect(heights('flex-direction:column', ['height:30px;margin-bottom:25px'])).to eq([30, 55])
      # A `min-height` makes the main size definite, so the grower divides THAT rather than
      # collapsing to its content (`min-h-screen` on a page shell is the idiom).
      expect(heights('flex-direction:column;min-height:200px', ['height:40px', 'flex:1'])).to eq([40, 160, 200])
      # With no definite height there is no free space either way — nothing grows into it and
      # nothing is squeezed out of it, whatever the items' factors say.
      expect(heights('flex-direction:column', ['flex:1 1 0', 'height:40px;min-height:0'])).to eq([18, 40, 58])
    end

    it 'never collapses the margins between its items' do
      # 30 and 20 adjoining make 50 in a flex column, where block flow collapses them to 30 — and
      # both come out of what the grower is left.
      expect(tops('flex-direction:column;height:400px',
                  ['height:50px;margin-bottom:30px', 'height:50px;margin-top:20px', 'flex:1']))
        .to eq([0, 100, 150, 0])
      expect(heights('flex-direction:column;height:400px',
                     ['height:50px;margin-bottom:30px', 'height:50px;margin-top:20px', 'flex:1']))
        .to eq([50, 50, 250, 400])
    end

    it 'spaces its items by the ROW gap' do
      # `gap: 20px` between three items takes 40 off what the grower gets.
      boxes, = flex('flex-direction:column;height:300px;gap:20px', ['height:50px', 'flex:1', 'height:30px'])
      expect(boxes.map {|b| [b[1], b[3]] }).to eq([[0, 50], [70, 180], [270, 30], [0, 300]])
    end

    it 'runs backwards for column-reverse' do
      # The main-START is the BOTTOM edge: the first item sits against it and the free space is
      # left at the top (Chrome: 250 and 190 in a 300px column).
      expect(tops('flex-direction:column-reverse;height:300px', ['height:50px', 'height:60px']))
        .to eq([250, 190, 0])
    end
  end

  describe 'the free space a column does not hand to its items' do
    it 'goes to auto margins before justify-content sees it' do
      expect(tops('flex-direction:column;height:200px', ['height:40px', 'height:40px;margin-top:auto']))
        .to eq([0, 160, 0])
    end

    it 'reports what an auto margin resolved to, not `auto`' do
      # One geometry: the box sits 160 down because its `margin-top: auto` took the 160 of free
      # space, so that is what `getComputedStyle` has to say it is (Chrome: `120px` for the same
      # shape with a 40px sibling above it).
      body = <<~HTML
        <div id="c" style="width:600px;display:flex;flex-direction:column;height:200px">
          <div style="height:40px">a</div>
          <div id="pushed" style="height:40px;margin-top:auto">b</div>
        </div>
      HTML
      _, _, _, session = measure(body, ['#pushed'])
      expect(session.evaluate_script("getComputedStyle(document.getElementById('pushed')).marginTop"))
        .to eq('120px')
    end

    it 'is placed by justify-content' do
      expect(tops('flex-direction:column;height:200px;justify-content:center', ['height:40px'])).to eq([80, 0])
      expect(tops('flex-direction:column;height:200px;justify-content:space-between', ['height:40px', 'height:40px']))
        .to eq([0, 160, 0])
    end
  end

  describe "a column's cross axis" do
    it 'stretches an auto width and shrink-wraps an aligned item' do
      boxes, text = flex('flex-direction:column;height:100px', ['', 'width:100px', 'align-self:flex-start'],
                         probes: ['item2'])
      expect(boxes.map {|b| b[2] }).to eq([600, 100, text['item2'].round(2), 600])
    end

    it 'aligns rather than stretches when align-items says so' do
      boxes, text = flex('flex-direction:column;height:80px;align-items:center', ['', 'align-self:flex-end'],
                         probes: ['item0', 'item1'])
      expect(boxes[0][0]).to be_within(0.02).of(((600 - text['item0']) / 2).round(2))
      expect(boxes[1][0]).to be_within(0.02).of((600 - text['item1']).round(2))
    end

    it 'centres an item whose cross margins are auto' do
      boxes, = flex('flex-direction:column;height:60px', ['width:100px;margin-left:auto;margin-right:auto'])
      expect(boxes[0][0]).to eq(250)
    end

    it 'resolves a percentage height inside a flexed item against what the item was given' do
      body = <<~HTML
        <div id="c" style="width:600px;display:flex;flex-direction:column;height:300px">
          <div id="i0" style="flex:1"><div id="half" style="height:50%">half</div></div>
        </div>
      HTML
      boxes, = measure(body, ['#i0', '#half'])
      expect(boxes.map {|b| b[3] }).to eq([300, 150])
    end
  end

  describe 'the flexible-length resolution itself' do
    it 'hands out only that fraction when the factors add up to less than one' do
      # §9.7.4: `flex: 0.5` takes HALF the room it is offered, not all of it (Chrome: 200 of a
      # 400px row), and two items sharing 0.5 get 80 and 120 rather than 160 and 240.
      expect(flex('width:400px', ['flex:0.5 1 0']).first.map {|b| b[2] }).to eq([200, 400])
      expect(flex('width:400px', ['flex:0.2 1 0', 'flex:0.3 1 0']).first.map {|b| b[2] }).to eq([80, 120, 400])
      expect(flex('width:400px', ['flex:0.5 1 100px']).first.map {|b| b[2] }).to eq([250, 400])
      # …and the same on the way back: a 200px basis in a 100px row with `flex-shrink: 0.25`
      # gives up a quarter of the deficit, landing at 175.
      expect(flex('width:100px', ['flex:0 0.25 200px']).first.map {|b| b[2] }).to eq([175, 100])
    end

    it 'weights the shrink by the item CONTENT box, not by its padding too' do
      # §9.7.4's scaled shrink factor is `flex-shrink x inner base size`: a 100px basis wearing
      # 100px of padding gives up the same as a bare one, so Chrome lands them at 150 and 50.
      boxes, = flex('width:200px', ['flex:0 1 100px;padding:0 50px;min-width:0', 'flex:0 1 100px;min-width:0'])
      expect(boxes.map {|b| b[2] }).to eq([150, 50, 200])
    end

    it 'treats a negative factor as the invalid declaration it is' do
      # `flex-shrink: -1` is not a shrink factor of zero — the declaration is dropped and the
      # initial 1 applies, so a 200px item still shrinks into a 100px row.
      expect(flex('width:100px', ['flex-shrink:-1;width:200px']).first.map {|b| b[2] }).to eq([100, 100])
    end

    it 'reads flex-basis: content past a declared size' do
      boxes, text = flex('', ['flex-basis:content;width:400px'], probes: ['item0'])
      expect(boxes[0][2]).to be_within(0.01).of(text['item0'])
    end

    it 'places the items by order, not by document order' do
      boxes, = flex('', ['order:2;width:50px', 'order:1;width:60px'])
      expect(boxes.map {|b| b[0] }).to eq([60, 0, 0])
      boxes, = flex('flex-direction:column;height:100px', ['order:2;height:20px', 'order:1;height:30px'])
      expect(boxes.map {|b| b[1] }).to eq([30, 0, 0])
    end
  end

  describe 'a line that overflows' do
    it 'is still placed by justify-content, off both edges' do
      # The default overflow alignment is UNSAFE: two 150px items in a 200px centred row start at
      # -50 in Chrome, not at 0.
      expect(flex('width:200px;justify-content:center', ['flex:0 0 150px', 'flex:0 0 150px']).first.map {|b| b[0] })
        .to eq([-50, 100, 0])
      expect(flex('width:200px;justify-content:flex-end', ['flex:0 0 150px', 'flex:0 0 150px']).first.map {|b| b[0] })
        .to eq([-100, 50, 0])
    end

    it 'aligns an item taller than its line off both edges too' do
      boxes, = flex('height:20px;align-items:center', ['height:100px;width:10px'])
      expect(boxes[0][1]).to eq(-40)
      boxes, = flex('height:20px;align-items:flex-end', ['height:100px;width:10px'])
      expect(boxes[0][1]).to eq(-80)
    end

    it 'keeps a definite cross size as the LINE, so a stretched item is squeezed to it' do
      # Chrome gives the item the row's 40 and lets its five lines overflow — where taking the
      # tallest item as the line said 90 and put every aligned sibling low with it.
      body = '<div id="c" style="width:400px;display:flex;height:40px">' \
             '<div id="i0">one<br>two<br>three<br>four<br>five</div></div>'
      boxes, = measure(body, ['#i0'])
      expect(boxes[0][3]).to eq(40)
      # …and its max-content is the WIDEST of those lines, not their sum: a `<br>` ends the line
      # even when nothing is wrapping (Chrome: the width of "three", not of all five words).
      boxes, text = measure(body.sub('height:40px', ''), ['#i0'], probes: %w[three])
      expect(boxes[0][2]).to be_within(0.01).of(text['three'])
    end
  end

  describe 'a row' do
    it 'counts each item as a whole box, padding included' do
      # Two padded growers fill the row rather than overflowing it by their padding (Chrome: 300
      # each in 600, not 340), and a content-sized item counts its padding ONCE.
      expect(flex('', ['flex:1;padding:20px', 'flex:1;padding:20px']).first.map {|b| b[2] })
        .to eq([300, 300, 600])
      boxes, text = flex('', ['padding:20px', 'flex:1'], probes: ['item0'])
      expect(boxes[0][2]).to be_within(0.02).of((text['item0'] + 40).round(2))
    end

    it 'takes gaps and margins out of the main axis' do
      expect(flex('gap:40px', ['flex:1', 'flex:1']).first.map {|b| b[2] }).to eq([280, 280, 600])
      boxes, = flex('', ['width:100px;margin-right:30px', 'flex:1'])
      expect(boxes.map {|b| [b[0], b[2]] }).to eq([[0, 100], [130, 470], [0, 600]])
    end

    it 'lets its items overflow rather than squeeze below their content' do
      # Two `flex: 1` items holding one long word each: their automatic minimums (min-content) sum
      # to more than the row, so Chrome sizes each to its own word — 128.94 + 102.28 in a 200px row
      # — instead of 100 and 100.
      body = <<~HTML
        <div id="c" style="width:200px;display:flex">
          <div id="i0" style="flex:1">Supercalifragilistic</div>
          <div id="i1" style="flex:1">Expialidocious</div>
        </div>
      HTML
      boxes, text = measure(body, ['#i0', '#i1'], probes: %w[Supercalifragilistic Expialidocious])
      expect(boxes[0][2]).to be_within(0.01).of(text['Supercalifragilistic'])
      expect(boxes[1][2]).to be_within(0.01).of(text['Expialidocious'])
      # `min-width: 0` is the page waiving that minimum, and then they do share the row.
      body = body.gsub('flex:1', 'flex:1;min-width:0')
      boxes, = measure(body, ['#i0', '#i1'])
      expect(boxes.map {|b| b[2] }).to eq([100, 100])
    end

    it 'squeezes a SCROLLING item past its content, and only that one' do
      # The row half of the same rule: the `overflow: hidden` item gives up its content minimum
      # (Chrome: 97.72) while its `visible` sibling holds on to 102.28.
      body = <<~HTML
        <div id="c" style="width:200px;display:flex">
          <div id="i0" style="flex:1;overflow:hidden">Supercalifragilistic</div>
          <div id="i1" style="flex:1">Expialidocious</div>
        </div>
      HTML
      boxes, text = measure(body, ['#i0', '#i1'], probes: %w[Expialidocious])
      expect(boxes[1][2]).to be_within(0.01).of(text['Expialidocious'])
      expect(boxes[0][2]).to be_within(0.01).of(200 - text['Expialidocious'])
    end

    it 'frees the space a max-width capped item did not take' do
      expect(flex('', ['flex:1;max-width:100px', 'flex:1']).first.map {|b| b[2] }).to eq([100, 500, 600])
    end

    it 'places what is left by justify-content, or by an auto margin' do
      expect(flex('justify-content:space-between', ['width:100px', 'width:100px']).first.map {|b| b[0] })
        .to eq([0, 500, 0])
      expect(flex('justify-content:center', ['width:100px']).first.map {|b| b[0] }).to eq([250, 0])
      expect(flex('', ['width:80px', 'width:80px;margin-left:auto']).first.map {|b| b[0] }).to eq([0, 520, 0])
    end

    it 'lets an auto cross margin take the line, as the column does across' do
      # Chrome, in a 100px row: `margin-top: auto` on a 20px item puts it at 80, both margins auto
      # centre it at 40 — and each reports the length it resolved to.
      boxes, = flex('height:100px', ['width:50px;height:20px;margin-top:auto',
                                     'width:50px;height:20px;margin-top:auto;margin-bottom:auto'])
      expect(boxes.map {|b| b[1] }).to eq([80, 40, 0])
    end

    it 'aligns its items on the cross axis' do
      # A row is as tall as its tallest item, and `align-items` decides where the shorter ones sit
      # in it: centred is 21 down a 60px row, `flex-end` 42.
      boxes, = flex('height:60px;align-items:center', ['', 'align-self:flex-end'])
      expect(boxes.map {|b| b[1] }).to eq([21, 42, 0])
    end
  end

  # (CSS Flexbox 1 §9.4: the line of a row no taller than its ratio makes it stretches its items to that height, and only another
  # item's makes it grow. Chrome and Firefox.)
  it 'leaves a row its ratio height where the items are stretched to it' do
    expect_boxes(
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex"><div class="m">a</div></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex"><div class="m" style="align-self:start">a</div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:flex"><div class="m" style="align-self:start">a</div></div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:flex"><div class="m" style="height:30px;width:5px"></div></div></div>' =>
        [[0, 0, 10, 30], [0, 0, 5, 30]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:flex;flex-wrap:wrap"><div class="m">a</div></div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;left:0;width:10px;aspect-ratio:1;display:flex"><div class="m">a</div></div></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;height:10px;aspect-ratio:1;display:flex"><div class="m">a</div></div></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex"><div class="m" style="min-height:15px">a</div></div>' =>
        [[0, 0, 10, 15], [0, 0, 10, 15]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex"><div class="m" style="padding:8px 0">a</div></div>' =>
        [[0, 0, 10, 16], [0, 0, 10, 16]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex"><div class="m" style="margin:8px 0">a</div></div>' =>
        [[0, 0, 10, 16], [0, 8, 10, 0]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:inline-flex;align-items:center"><div class="m">a</div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex;align-items:baseline"><div class="m">a</div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex;flex-direction:row-reverse"><div class="m">a</div><canvas class="m" width=5 height=30></canvas></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10], [-1, 0, 2, 10]],
      '<div style="width:10px"><div class="m" style="aspect-ratio:1;display:flex"><div class="m"><div class="m" style="height:50%">b</div></div></div></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10], [0, 0, 10, 5]],
      '<div class="m" style="width:10px;aspect-ratio:1;display:flex;writing-mode:vertical-lr"><div class="m" style="width:15px"></div></div>' =>
        [[0, 0, 10, 10], [0, 0, 15, 0]]
    )
  end

  # (CSS Flexbox 1 §9.8: a percentage in an item is of the size it flexed to. Chrome and Firefox.)
  it 'takes the height a ratio gives a column of no width for a definite one' do
    expect_boxes(
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0"><div class="m" style="flex:1 1 30%;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 0, 22], [0, 0, 20, 22], [0, 0, 20, 11]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0;min-height:0"><div class="m" style="flex:1 1 30%;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 0, 0], [0, 0, 20, 22], [0, 0, 20, 11]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0"><div class="m" style="width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 0, 22], [0, 0, 20, 22], [0, 0, 20, 11]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0"><div class="m" style="flex:1;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 0, 22], [0, 0, 20, 22], [0, 0, 20, 11]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0"><div class="m" style="height:50%;width:20px">z</div><div class="m" style="min-height:50%;width:20px">z</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 20, 0], [0, 0, 20, 22]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0;row-gap:50%"><div class="m" style="width:20px">z</div><div class="m" style="width:20px">z</div></div>' =>
        [[0, 0, 0, 44], [0, 0, 20, 22], [0, 22, 20, 22]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:0;max-height:10px"><div class="m" style="flex:1 1 30%;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 0, 10], [0, 0, 20, 22], [0, 0, 20, 11]],
      '<div class="m" style="display:inline-flex;flex-direction:column;min-height:0;width:20px"><div class="m" style="flex:1 1 30%;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 20, 22], [0, 0, 20, 22], [0, 0, 20, 22]],
      '<div class="m" style="display:inline-flex;flex-direction:column;aspect-ratio:2;width:10px"><div class="m" style="flex:1 1 30%;width:20px"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 10, 22], [0, 0, 20, 22], [0, 0, 20, 11]]
    )
  end

  # (CSS Flexbox 1 §9.8: the cross size of an item stretched to a single line of a definite cross size is definite, for whatever is
  # in it. Chrome and Firefox.)
  it 'asks the width of what is stretched to a row at the height of the row' do
    expect_boxes(
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex"><div class="m"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:grid"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 54], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:grid"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 54], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:inline-flex;flex-wrap:wrap"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 54], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;height:54px;align-items:start"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 60], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex;max-height:30px"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 10, 30], [0, 0, 10, 30]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex;padding:5px"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 25, 54], [5, 5, 15, 44]],
      '<div class="m" style="display:flex;height:54px;flex-wrap:wrap"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 60], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;min-height:54px"><div class="m" style="display:flex"><canvas class="m" width=20 height=40></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 54], [0, 0, 27, 54]],
      '<div class="m" style="display:inline-flex;height:54px"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 18, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:inline-flex;height:54px"><div class="m"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div>' =>
        [[0, 0, 18, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex;flex-direction:column"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex"><div class="m" style="aspect-ratio:1/3"></div></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex;min-width:0"><canvas class="m" width=20 height=60></canvas></div><div class="m" style="flex:0 0 290px"></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 10, 54], [0, 0, 18, 54], [10, 0, 290, 54]],
      '<div class="m" style="display:grid;height:54px;justify-content:start"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 60], [0, 0, 20, 60]],
      '<div class="m" style="display:grid;height:54px;grid-template-columns:auto auto;justify-content:start"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div><div class="m">a</div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 60], [0, 0, 20, 60], [20, 0, 10, 60]],
      '<div class="m" style="display:flex;width:200px"><div class="m" style="display:flex;height:54px"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div></div></div>' =>
        [[0, 0, 200, 54], [0, 0, 18, 54], [0, 0, 18, 54], [0, 0, 18, 54]],
      '<div class="m" style="display:flex"><div class="m" style="display:flex"><canvas class="m" width=20 height=60></canvas></div><div class="m" style="height:90px;width:9px"></div></div>' =>
        [[0, 0, 300, 90], [0, 0, 20, 90], [0, 0, 30, 90], [20, 0, 9, 90]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:flex;min-height:80px"><canvas class="m" width=20 height=60></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 27, 80], [0, 0, 27, 80]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="overflow:auto"><div class="m" style="height:100%;aspect-ratio:1/2"></div></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 27, 54], [0, 0, 27, 54]],
      '<div class="m" style="display:flex;height:54px"><table class="m" style="border-spacing:0"><td class="m" style="padding:0"><canvas class="m" width=20 height=60 style="height:100%"></canvas></table></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 65], [0, 0, 20, 65], [0, 0, 20, 60]],
      '<div class="m" style="display:flex;height:54px"><div class="m" style="display:grid;grid-auto-flow:column;grid-template-rows:1fr"><canvas class="m" width=20 height=60 style="height:100%"></canvas></div></div>' =>
        [[0, 0, 300, 54], [0, 0, 20, 54], [0, 0, 20, 60]]
    )
  end

  # (CSS Flexbox 1 §4.5, the content size suggestion. Chrome and Firefox.)
  it 'holds the content minimum of an item of a ratio to what its width bounds make of its height' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:29px">abc de</div></div>' =>
        [[0, 0, 29, 15]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:29px;align-self:start">abc de</div></div>' =>
        [[0, 0, 29, 15]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;width:29px">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;min-width:100px;align-self:start">abc de</div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;width:200px;height:10px"><div class="m" style="aspect-ratio:2;min-width:100px;align-self:start">abc de</div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;width:200px;height:10px"><div class="m" style="aspect-ratio:2;max-width:29px;align-self:start">abc de</div></div>' =>
        [[0, 0, 29, 15]],
      '<div style="display:flex;flex-direction:column;width:29px"><div class="m" style="aspect-ratio:2">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex;flex-direction:column;width:29px"><div class="m" style="aspect-ratio:2;max-width:100px">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:50%">abc de<br>f<br>g</div></div>' =>
        [[0, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:29px;padding:3px">abc de</div></div>' =>
        [[0, 0, 35, 21]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="aspect-ratio:2;max-width:29px;flex:1">abc de</div></div>' =>
        [[0, 0, 29, 15]],
      '<div style="display:flex;flex-direction:column;width:200px"><div class="m" style="max-width:29px">abc de</div></div>' =>
        [[0, 0, 29, 44]],
      '<div style="display:flex;flex-direction:column;width:200px;height:10px"><div class="m" style="aspect-ratio:2;max-width:29px;height:30px">abc de</div></div>' =>
        [[0, 0, 29, 15]],
      '<div style="display:flex;flex-direction:column;width:200px;height:10px"><canvas width=20 height=40 class="m" style="max-width:10px"></canvas></div>' =>
        [[0, 0, 10, 20]],
      '<div style="display:flex;flex-direction:column;width:200px;height:10px"><canvas width=20 height=40 class="m" style="min-width:30px;align-self:start"></canvas></div>' =>
        [[0, 0, 30, 60]]
    )
  end

  # A keyword `min-height` is the content's height (CSS Sizing 3 §3.2), so the item it is on is taller than the line its row's
  # ratio makes, and the row grows to it: Chrome's figures. Firefox takes the keyword for `auto` and keeps the row 50 tall; with
  # no `min-height` all three say 50.
  it 'grows a row of a ratio to the keyword least height of an item it stretches' do
    expect_boxes(
      '<div class="m" style="display:flex;width:100px;aspect-ratio:2"><div class="m" style="min-height:min-content"><div class="m" style="height:80px"></div></div></div>' =>
        [[0, 0, 100, 80], [0, 0, 0, 80], [0, 0, 0, 80]],
      '<div class="m" style="display:flex;width:100px;aspect-ratio:2"><div class="m" style="min-height:max-content"><div class="m" style="height:80px"></div></div></div>' =>
        [[0, 0, 100, 80], [0, 0, 0, 80], [0, 0, 0, 80]],
      '<div class="m" style="display:flex;width:100px;aspect-ratio:2"><div class="m"><div class="m" style="height:80px"></div></div></div>' =>
        [[0, 0, 100, 50], [0, 0, 0, 50], [0, 0, 0, 80]]
    )
  end

  # A percentage `max-height` makes a picture compressible across only, not along a column (CSS Sizing 3 §5.2.2 names the
  # width's): it is 40 tall at `max-height: 40%` however its siblings crowd it, and a field of `height: 100%` shrinks to its
  # share. Chrome and Firefox.
  it 'keeps a picture of a percentage max-height at it in a column its siblings crowd' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;height:100px"><canvas class="m" width=30 height=20 style="height:40px;max-height:40%"></canvas><div class="m" style="height:80px">z</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 40], [0, 40, 300, 60]],
      '<div class="m" style="display:flex;flex-direction:column;height:100px"><canvas class="m" width=30 height=20 style="max-height:40%"></canvas><div class="m" style="height:80px">z</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 40], [0, 40, 300, 60]],
      '<div class="m" style="display:flex;flex-direction:column;height:100px"><canvas class="m" width=30 height=20 style="height:120px;max-height:40%"></canvas><div class="m" style="height:80px">z</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 40], [0, 40, 300, 60]],
      '<div class="m" style="display:flex;flex-direction:column;height:100px"><input class="m" style="height:100%"><div class="m" style="height:80px">z</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 58], [0, 58, 300, 42]]
    )
  end

  # CSS Sizing 3 §4.2: a `stretch` height fills an item its line made taller, and the line of a row that wraps where that is
  # taller than the row; in an item no taller than its own content it finds no height, where a percentage does (§9.8).
  # Chrome's figures; Firefox, which has no `stretch` height, agrees wherever that is `auto`.
  it 'stretches a height in an item its line made taller, and in none as tall as its content' do
    expect_boxes(
      '<div style="display:flex"><div><i>x</i><div class="m" style="height:stretch"></div></div></div>' => [[0, 22, 10, 0]],
      '<div style="display:flex"><div><i>x</i><div class="m" style="min-height:-webkit-fill-available"></div></div></div>' => [[0, 22, 10, 0]],
      '<div style="display:flex"><div><i>x</i><div class="m" style="height:100%"></div></div></div>' => [[0, 22, 10, 22]],
      '<div style="display:flex"><div style="height:60px;width:10px"></div><div><i>x</i><div class="m" style="height:stretch"></div></div></div>' => [[10, 22, 10, 60]],
      '<div style="display:flex;flex-wrap:wrap;height:120px"><div class="m" style="height:stretch;width:10px"></div><div style="height:300px;width:10px"></div></div>' => [[0, 0, 10, 300]],
      '<div style="display:flex;flex-wrap:wrap;height:120px"><div class="m" style="height:300px;max-height:stretch;width:10px"></div><div style="height:300px;width:10px"></div></div>' => [[0, 0, 10, 300]],
      '<div style="display:flex;flex-wrap:wrap;height:120px"><div class="m" style="height:stretch;width:10px;writing-mode:vertical-lr"></div><div style="height:300px;width:10px"></div></div>' => [[0, 0, 10, 300]],
      '<div style="display:flex;flex-wrap:wrap;height:120px"><div class="m" style="height:stretch;width:10px"></div><div style="height:60px;width:10px"></div></div>' => [[0, 0, 10, 120]]
    )
  end

  # …whatever makes it no taller: its column's free space, a `max-height`, a box of its own that is as tall, or a height it
  # declares in a column that has none. Chrome's and Firefox's figures.
  it 'stretches no height in an item that is as tall as its content' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;height:100px"><div><b style="display:block;height:20px;width:20px"></b><div class="m" style="height:stretch">x</div></div></div>' => [[0, 20, 300, 22]],
      '<div style="display:flex;flex-direction:column"><div style="height:50px"><b style="display:block;height:20px;width:20px"></b><div class="m" style="height:stretch">x</div></div></div>' => [[0, 20, 300, 22]],
      '<div style="display:flex"><div style="max-height:25px;width:30px"><b style="display:block;height:20px;width:20px"></b><div class="m" style="height:stretch">x</div></div><div style="height:90px;width:5px"></div></div>' => [[0, 20, 30, 22]],
      '<div style="display:flex"><div><div style="height:100%"><b style="display:block;height:20px;width:20px"></b><div class="m" style="height:stretch">x</div></div></div></div>' => [[0, 20, 20, 22]],
      '<div style="display:flex"><div><div class="m" style="height:stretch"><div style="height:40px"></div><div style="height:stretch;margin:10px 0">x</div></div></div></div>' => [[0, 0, 10, 72]],
      '<div style="display:flex"><div style="display:flex"><div><b style="display:block;height:20px;width:20px"></b><div class="m" style="height:stretch">x</div></div></div></div>' => [[0, 20, 20, 22]]
    )
  end

  # …and none makes a box it is in wider: a canvas as tall as its row has its natural width in the row's. Chrome's figures, and
  # Firefox's.
  it 'counts a stretch height for nothing in an intrinsic width' do
    expect_boxes(
      '<div style="display:flex;height:100px"><div class="m" style="display:grid"><b style="display:block;height:20px;width:20px"></b><canvas width="20" height="10" style="height:stretch;display:block"></canvas></div></div>' => [[0, 0, 20, 100]]
    )
  end

  # §9.7: an item shrinks by its flex base size, which its `max-height` does not clamp. Chrome's and Firefox's figures.
  it 'shrinks an item of a column by the height it declares, not by its max-height' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;height:100px"><div class="m" style="height:20px"></div><div class="m" style="height:200px;max-height:100px;min-height:0"></div></div>' => [[0, 0, 300, 9], [0, 9, 300, 91]],
      '<div style="display:flex;flex-direction:column;height:100px"><div class="m" style="height:20px"></div><div class="m" style="height:200px;max-height:100%;min-height:0"></div></div>' => [[0, 0, 300, 9], [0, 9, 300, 91]],
      '<div style="display:flex;flex-direction:column;height:100px"><div class="m" style="height:20px"></div><div class="m" style="height:200px;max-height:stretch;min-height:0"></div></div>' => [[0, 0, 300, 9], [0, 9, 300, 91]],
      '<div style="display:flex;flex-direction:column;height:100px;align-items:flex-start"><div class="m" style="height:20px"></div><canvas class="m" width="20" height="10" style="height:200px;max-height:100px;min-height:0"></canvas></div>' => [[0, 0, 0, 9], [0, 9, 182, 91]]
    )
  end

  # §9.2 step 3 B: a `flex-basis: content` item of a definite height starts at the width its ratio makes of that, and §4.5: that
  # width is what its content suggests its automatic minimum be. Chrome's and Firefox's figures.
  it 'sizes a content basis and an automatic minimum by the ratio of a definite height' do
    expect_boxes(
      '<div style="display:flex"><div class="m" style="flex-basis:content;height:50px;aspect-ratio:1;min-width:0"></div><div class="m" style="flex-basis:content;height:50px;aspect-ratio:1;width:20px;min-width:0"></div><div class="m" style="flex-basis:content;height:20px;aspect-ratio:1"><div style="width:50px"></div></div></div>' =>
        [[0, 0, 50, 50], [50, 0, 50, 50], [100, 0, 50, 20]],
      '<div style="display:flex;width:0"><div class="m" style="aspect-ratio:1;width:100px;height:100px"></div></div>' =>
        [[0, 0, 100, 100]],
      '<div style="display:flex;width:0"><div class="m" style="aspect-ratio:1;width:50px;height:100px"></div></div>' =>
        [[0, 0, 50, 100]]
    )
  end

  # A table's `flex-basis: content` is its max-content width. Chrome's and Firefox's figures.
  it 'sizes a table of a content basis by its columns' do
    expect_boxes(
      '<div style="display:flex"><table class="m" cellspacing="0" cellpadding="0" style="flex:0 1 content;width:200px"><tr><td>aaa bb</td></tr></table><i class="m">x</i></div>' =>
        [[0, 0, 58, 22], [58, 0, 10, 22]]
    )
  end

  # A row's item asks its content's widths twice over, for its contribution and for a keyword bound of it: once each however
  # deep it is, where every level doubling them took minutes at this depth.
  it 'sizes rows nested deep in one pass' do
    level = '<div style="display: flex; flex: 1 1 100px; width: 90px; max-width: max-content">'
    s     = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!DOCTYPE html>#{level * 40}a#{'</div>' * 40}"]] })
    s.visit '/'
    expect(s.evaluate_script('document.querySelector("div").offsetHeight')).to be > 0
  end

  it "sizes a flex-basis keyword by a table's columns, and `fit-content` by the room its edges leave" do
    table = ->(style) { %(<table class=m style="border-spacing: 0; border: 3px solid; #{style}"><tr><td style="padding: 0"><i></i><i></i></table>) }
    row   = ->(width, item) { %(<style>.r { display: flex } .r i { display: inline-block; width: 50px; height: 10px }</style><div class=r style="width: #{width}">#{item}</div>) }
    expect_boxes(
      row.('max-content', table.('flex: 1 1 max-content'))                                               => [[0, 0, 106, 28]],
      row.('200px', table.('flex: 0 0 max-content; width: 20px'))                                        => [[0, 0, 106, 28]],
      row.('200px', table.('flex: 0 0 min-content'))                                                     => [[0, 0, 56, 50]],
      row.('80px', table.('flex: 0 0 fit-content'))                                                      => [[0, 0, 80, 50]],
      row.('80px', '<div class=m style="flex: 0 0 fit-content; border: 3px solid"><i></i><i></i></div>') => [[0, 0, 80, 50]]
    )
  end

  it "sizes a flex-basis keyword by a replaced box's own size, a ratio's and a vertical item's block size" do
    row = ->(item) { %(<style>.r { display: flex } .r i { display: inline-block; width: 50px; height: 10px }</style><div class=r style="width: 250px">#{item}</div>) }
    expect_boxes(
      row.('<canvas class=m width=80 height=40 style="flex: 0 0 max-content"></canvas>')                              => [[0, 0, 80, 40]],
      row.('<canvas class=m width=80 height=40 style="flex: 0 0 min-content"></canvas>')                              => [[0, 0, 80, 40]],
      row.('<input class=m style="flex: 0 0 max-content; box-sizing: border-box; width: 177px; height: 20px">')       => [[0, 0, 185, 20]], # Firefox 180, its text field
      row.('<svg class=m width=80 height=20 style="flex: 0 0 fit-content"></svg>')                                    => [[0, 0, 80, 20]],
      row.('<div class=m style="flex: 0 0 max-content; aspect-ratio: 2; height: 30px"></div>')                        => [[0, 0, 60, 30]],
      row.('<div class=m style="flex: 0 0 max-content; writing-mode: vertical-lr; height: 20px"><i></i><i></i></div>') => [[0, 0, 50, 20]],
      row.('<div class=m style="flex: 0 1 20px; writing-mode: vertical-lr; height: 20px"><i></i><i></i></div>')       => [[0, 0, 50, 20]]
    )
  end

  # (…whether a table's columns are fixed being of its `width`, not of the keyword, and a `min-width` no part of the size)
  it 'sizes a flex-basis keyword past the width and the min-width the item declares' do
    fixed    = ->(style) { %(<table class=m style="border-spacing: 0; table-layout: fixed; #{style}"><tr><td style="padding: 0"><i></i><i></i><td style="padding: 0"><i></i></table>) }
    vertical = ->(style) { %(<div class=m style="writing-mode: vertical-lr; height: 20px; #{style}"><i></i><i></i></div>) }
    empty    = '<div style="flex: 1 1 0px; min-width: 0"></div>'
    beside   = '<div style="flex: 1 1 100px"></div>'
    row      = ->(items) { %(<style>.r { display: flex } .r i { display: inline-block; width: 50px; height: 10px }</style><div class=r style="width: 250px">#{items}</div>) }
    expect_boxes(
      row.(fixed.('flex: 0 0 min-content') + empty)                                       => [[0, 0, 100, 44]],
      row.(fixed.('flex: 1 0 min-content') + empty)                                       => [[0, 0, 175, 22]],
      row.(fixed.('flex: 1 0 min-content; width: max-content') + empty)                   => [[0, 0, 175, 22]],
      row.(fixed.('flex: 0 1 max-content; width: 50%') + empty)                           => [[0, 0, 250, 22]],
      row.(fixed.('flex: 0 0 fit-content; width: 50%'))                                   => [[0, 0, 250, 22]],
      row.(vertical.('flex: 1 1 max-content; min-width: 90px') + beside)                  => [[0, 0, 100, 20]],
      row.(vertical.('flex: 1 1 content; min-width: 90px') + beside)                      => [[0, 0, 100, 20]],
      row.(vertical.('flex: 1 1 max-content; min-width: 90px; padding: 0 12px') + beside) => [[0, 0, 114, 20]]
    )
  end

  # css-flexbox §9.2 step 3: "The hypothetical main size is the item's flex base size clamped according to its used min and
  # max main sizes" — the base size what the content asks for, its own `max-width` left out; and no size is less than the
  # item's edges, whatever `box-sizing` counts in it. Chrome's and Firefox's figures.
  it 'clamps no flex base size by the maximum, and lets none under the edges' do
    boxes, = measure(<<~HTML, %w[#a #b #c])
      <style>.r { display: flex; width: 100px } .r div { height: 10px } i { display: block; height: 10px }</style>
      <div class=r><div id=a style="flex: 0 1 auto; max-width: 80px; min-width: 0"><i style="width: 150px"></i></div>
        <div id=b style="flex: 0 1 auto; min-width: 0"><i style="width: 60px"></i></div></div>
      <div class=r><div id=c style="flex: 0 0 10px; box-sizing: border-box; padding: 0 20px; max-width: 5px"></div></div>
    HTML
    expect(boxes.map {|b| b[2].round(1) }).to eq([71.4, 28.6, 40])
  end

  # …down a column as across a row, and a table no shorter than its rows for a `max-height`. Chrome's and Firefox's figures.
  it "clamps no column item's flex base size by its maximum, and lets none under the edges" do
    sizes = lambda {|item|
      boxes, = measure(<<~HTML, %w[#a #b])
        <style>.c { display: flex; flex-direction: column; width: 100px; height: 100px } i { display: block; height: 250px }</style>
        <div class=c><div id=a style="min-height: 0; #{item}"><i></i></div><div id=b style="min-height: 0"><i></i></div></div>
      HTML
      boxes.map {|b| b[3].round(1) }
    }
    expect(sizes.('max-height: 80px')).to eq([50, 50])
    expect(sizes.('max-height: 80px; flex: 0 1 content')).to eq([50, 50])
    expect(sizes.('max-height: 40%')).to eq([40, 60])
    expect(sizes.('max-height: 80px; padding: 10px 0')).to eq([60, 40])
    expect(sizes.('flex: 1 1 0; padding: 30px 0; box-sizing: border-box')).to eq([60, 40])
    expect(sizes.('max-height: 80px; writing-mode: vertical-lr')).to eq([50, 50])

    boxes, = measure(<<~HTML, %w[#t])
      <div style="display: flex; flex-direction: column; width: 100px; height: 300px">
        <table id=t cellspacing=0 cellpadding=0 style="max-height: 50px"><tr><td style="height: 60px"></table></div>
    HTML
    expect(boxes[0][3]).to eq(60)
  end

  # The bounds set aside for the base size are the item's still: what its `max-height` leaves the lines of a vertical box in
  # it, the height its content comes to for a keyword, a table's captions beside its `min-height`. Chrome's and Firefox's
  # figures, but for the keyword (Chrome's, and css-sizing-3's: Firefox lets the maximum win) and the caption (Firefox's:
  # Chrome has the captions in the `min-height`).
  it "goes by a column item's bounds in all but its flex base size" do
    boxes, = measure(<<~HTML, %w[#a #b #t #s #k])
      <style>.c { display: flex; flex-direction: column; width: 200px } i { display: block }</style>
      <div class=c style="height: 600px"><div id=a style="max-height: 80px">
        <div style="writing-mode: vertical-rl; max-height: 50%"><i style="height: 200px"></i></div></div></div>
      <div class=c><div id=b style="min-height: min-content; max-height: 25px"><i style="height: 60px"></i></div></div>
      <div class=c style="min-height: 350px"><table id=t cellspacing=0 cellpadding=0 style="min-height: 150px">
        <caption><i style="height: 18px"></i></caption><tr><td><i style="height: 20px"></i></table><div id=s style="flex: 1 1 0"></div></div>
      <div class=c><table id=k cellspacing=0 cellpadding=0 style="min-height: min-content">
        <caption><i style="height: 18px"></i></caption><tr><td><i style="height: 20px"></i></table></div>
    HTML
    expect(boxes.map {|b| b[3] }).to eq([40, 60, 168, 182, 38])

    # (…a height it comes to being no `max-height` of its own; and a table's declared height, past its `max-height`, its
    # captions with it)
    boxes, = measure(<<~HTML, %w[#a #b #t])
      <style>.c { display: flex; flex-direction: column; width: 120px } .o { writing-mode: vertical-rl; max-height: 50% } i { display: block }</style>
      <div class=c style="flex-wrap: wrap"><div style="max-height: max-content"><div id=a class=o><i style="height: 200px"></i></div></div></div>
      <div class=c style="max-height: 110px"><div style="max-height: min-content; min-height: 0"><div id=b class=o><i style="height: 200px"></i></div></div></div>
      <div class=c style="height: 100px"><table id=t cellspacing=0 cellpadding=0 style="height: 90px; max-height: 75px">
        <caption style="height: 30px"></caption><tr><td><i style="height: 60px"></i></table></div>
    HTML
    expect(boxes.map {|b| b[3] }).to eq([200, 200, 90])
  end

  # §9.2 step 3 B: the flex base size of an item with a preferred aspect ratio and a definite height is its ratio's, whatever
  # keyword its width is, and with bounds as without them. Chrome's and Firefox's figures.
  it "makes a row item's flex base size of its ratio under a keyword width and a bound" do
    widths = lambda {|bound|
      boxes, = measure(<<~HTML, %w[#a])
        <div style="display: flex; width: 200px"><div id=a style="height: 30px; aspect-ratio: 1/2; width: min-content; min-width: 0; #{bound}">
          <b style="display: inline-block; width: 60px; height: 5px"></b><b style="display: inline-block; width: 50px; height: 5px"></b></div></div>
      HTML
      boxes[0][2]
    }
    expect(['max-width: 300px', 'min-width: 40px', 'max-width: 20px'].map(&widths)).to eq([15, 40, 15])
    # (…a vertical one's `min-width: min-content` too, of its block size; but a table is as wide as its columns)
    expect(widths.('writing-mode: vertical-rl; min-width: min-content')).to eq(15)
    boxes, = measure(<<~HTML, %w[#t #s])
      <div style="display: flex; width: 100px">
        <table id=t cellspacing=0 cellpadding=0 style="flex: none; height: 30px; aspect-ratio: 1/2; min-width: 5px"><tr><td>
          <i style="display: block; width: 60px; height: 5px"></i></table><div id=s style="flex: 1"></div></div>
    HTML
    expect(boxes.map {|b| b[2] }).to eq([60, 40])
  end

  # CSS Sizing 3 §5.2.2: the percentage height of a range input counts for nothing in what it asks for least, so a column
  # shrinks it. Chrome's and Firefox's figures, as they are of a `height` in pixels, which does no more than bound it.
  it 'shrinks a range input of a percentage height in a column' do
    expect_boxes(
      ['height:100%', 'height:50px'].to_h {|height|
        [
          %(<div class="m" style="display:flex;flex-direction:column;height:60px;width:100px"><div class="m" style="height:40px;flex:none"></div><input class="m" type="range" style="#{height};margin:0"></div>),
          [[0, 0, 100, 60], [0, 0, 100, 40], [0, 40, 100, 20]]
        ]
      }
    )
  end
end
