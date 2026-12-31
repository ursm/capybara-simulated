# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/layout_measure'

# `vertical-align` was ignored: an icon, a badge or a `<sup>` sat wherever the line's baseline
# happened to put it. Now that a line box HAS a baseline (`layout_inline_flow_spec` covers that),
# each value is an offset from it — and the two that are not, `top` and `bottom`, hang from the
# line's own edges once it knows how tall it is.
#
# The device here is a zero-height `inline-block`: it has no line of its own, so its synthesised
# baseline is its own top edge and it lands exactly ON the line's baseline. Every figure is derived
# from that ruler and from the font box a `<span>` reports, so the examples hold whatever face
# they are set in — except the `sub` / `super` offsets, which are fractions of the font SIZE and
# so are figures in their own right (Chrome: `font-size / 3 + 1` up, `font-size / 5 + 1` down,
# measured at 10, 15, 16, 20, 32 and 64px).
RSpec.describe 'vertical-align' do
  include LayoutMeasure

  # `[line height, the line's baseline, the box's top, the box's height]` for one aligned box.
  def aligned(value, box = 'width:20px;height:10px')
    body = %(<div id="c" style="width:400px">t#{ruler}<span id="b" style="display:inline-block;#{box};vertical-align:#{value}"></span>x</div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#b'])
    line, ruler, aligned_box = boxes
    [line[3], (ruler[1] - line[1]).round(2), (aligned_box[1] - line[1]).round(2), aligned_box[3]]
  end

  # The parent's font box, which `text-top` and `text-bottom` align against, and its ascent.
  def font_box
    body = %(<div id="c" style="width:400px">t#{ruler}<span id="f">x</span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#f'])
    {ascent: (boxes[1][1] - boxes[0][1]).round(2), box: boxes[2][3]}
  end

  # A COMPARISON function resolves its percentages against the line-height too: the walk hands it over as a program
  # whose pair is only its figure at no basis, and read as that pair `max(50%, 2px)` raised the box by 2 (Chrome raises
  # it by half the line-height, as plain `50%` does). Asserted against plain lengths / percentages, so it holds whatever
  # face it is set in.
  it 'resolves a comparison function against the line-height' do
    raise_of = ->(v) { _h, baseline, top, box = aligned(v); (baseline - (top + box)).round(2) }
    half = raise_of.('50%')
    expect(half).to be > 3
    expect(raise_of.('max(50%, 2px)')).to eq(half)
    expect(raise_of.('min(50%, 3px)')).to eq(raise_of.('3px'))
    expect(raise_of.('clamp(1px, 50%, 900px)')).to eq(half)
  end

  it 'sits a box on the baseline by default' do
    height, baseline, top, box = aligned('baseline')
    expect(top + box).to eq(baseline)
    expect(height).to eq(font_box[:ascent] + (height - baseline))
  end

  # `top` and `bottom` are the line's, not the baseline's: the box hangs from an edge, and the line
  # grows on the side AWAY from it when the box does not fit.
  it 'hangs a box from the line edges' do
    _h, _b, top, = aligned('top')
    expect(top).to eq(0)

    height, _b2, bottom_top, box = aligned('bottom')
    expect(bottom_top + box).to eq(height)

    tall_top = aligned('top', 'width:20px;height:40px')
    expect(tall_top[0]).to eq(40)             # the line grew DOWN: its baseline stayed put
    expect(tall_top[1]).to eq(font_box[:ascent])
    expect(tall_top[2]).to eq(0)

    tall_bottom = aligned('bottom', 'width:20px;height:40px')
    expect(tall_bottom[0]).to eq(40)          # …and here it grew UP, taking the baseline with it
    expect(tall_bottom[1]).to be > font_box[:ascent]
    expect(tall_bottom[2]).to eq(0)
  end

  # `middle` puts the box's own centre half an x-height above the baseline.
  it 'centres a box against the x-height' do
    body = %(<div id="c" style="width:400px">t#{ruler}<span id="b" style="display:inline-block;width:20px;height:10px;vertical-align:middle"></span><span id="ex" style="display:inline-block;width:1ex;height:0"></span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#b', '#ex'])
    line, ruler, box, ex = boxes
    baseline = ruler[1] - line[1]
    centre = (box[1] - line[1]) + box[3] / 2.0
    expect(centre).to be_within(0.01).of(baseline - ex[2] / 2.0)
  end

  # `text-top` and `text-bottom` align against the PARENT's font box, not the line.
  it 'aligns against the parent font box' do
    f = font_box
    _h, baseline, top, = aligned('text-top')
    expect(top).to eq(baseline - f[:ascent])

    _h2, baseline2, top2, box2 = aligned('text-bottom')
    expect(top2 + box2).to eq(baseline2 + (f[:box] - f[:ascent]))
  end

  # `sub` and `super` shift by a fraction of the PARENT's font size — the one CSS 2.1 calls "the
  # appropriate superscript position of the parent's font".
  it 'raises and lowers by the parent font size' do
    _h, baseline, top, box = aligned('super')
    expect(baseline - (top + box)).to be_within(0.01).of(16 / 3.0 + 1)

    _h2, baseline2, top2, box2 = aligned('sub')
    expect((top2 + box2) - baseline2).to be_within(0.01).of(16 / 5.0 + 1)
  end

  # A length raises the box by itself; a percentage by that much of its own `line-height`.
  it 'reads a length and a percentage' do
    _h, baseline, top, box = aligned('10px')
    expect(baseline - (top + box)).to eq(10)

    body = %(<div id="c" style="width:400px;line-height:20px">t#{ruler}<span id="b" style="display:inline-block;width:20px;height:10px;line-height:20px;vertical-align:50%"></span>x</div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#b'])
    line, ruler, pct = boxes
    expect((ruler[1] - line[1]) - ((pct[1] - line[1]) + pct[3])).to eq(10)
  end

  # `vertical-align` is about where a box sits on ITS parent's line. On the box that establishes a
  # formatting context — a block, a table cell, a flex item — it says nothing about the lines
  # INSIDE it, and applying it there inflated every `td { vertical-align: middle }` row.
  it 'says nothing about the lines inside the box' do
    %w[super middle text-top sub].each do |value|
      plain, = measure(%(<div id="c">text</div>), ['#c'])
      aligned_block, = measure(%(<div id="c" style="vertical-align:#{value}">text</div>), ['#c'])
      expect(aligned_block[0][3]).to eq(plain[0][3])
    end

    rows = %(<table id="t"><tr><td>a</td></tr><tr><td>b</td></tr></table>)
    plain, = measure(rows, ['#t'])
    middled, = measure(%(<style>td{vertical-align:middle}</style>#{rows}), ['#t'])
    expect(middled[0][3]).to eq(plain[0][3])
  end

  # `top` and `bottom` on one line: the line grows away from whichever edge asked for the most
  # room, so a taller `top` box leaves the baseline where the text put it.
  it 'grows the line away from the taller of top and bottom' do
    body = %(<div id="c" style="width:400px">t#{ruler}) +
           %(<span style="display:inline-block;width:10px;height:40px;vertical-align:top"></span>) +
           %(<span style="display:inline-block;width:10px;height:30px;vertical-align:bottom"></span>x</div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)'])
    line, ruler_box = boxes
    expect(line[3]).to eq(40)
    expect(ruler_box[1] - line[1]).to eq(font_box[:ascent])
  end

  # The `align` ATTRIBUTE feeds the same property — and it has to reach LAYOUT, not just
  # `getComputedStyle`: a presentational hint is in neither the stylesheet index nor the inline map,
  # so the gate in front of the cascade read has to know about it.
  it 'moves a box the align attribute aligned' do
    img = '<img align="top" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" style="width:20px;height:40px">'
    boxes, = measure(%(<div id="c" style="width:400px">t#{ruler}#{img}</div>), ['#c', '#c > span'])
    line, ruler_box = boxes
    expect(line[3]).to eq(40)
    expect(ruler_box[1] - line[1]).to eq(font_box[:ascent])
  end

  # A shift is relative to the PARENT's baseline, so nested ones compound.
  it 'compounds a shift with the one around it' do
    body = %(<div id="c" style="width:400px">t#{ruler}<span style="vertical-align:super">o<span id="i" style="vertical-align:super">i</span></span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#i'])
    line, ruler_box, inner = boxes
    one = 16 / 3.0 + 1
    expect((ruler_box[1] - line[1]) - (inner[1] - line[1] + font_box[:ascent])).to be_within(0.02).of(2 * one)
  end

  # A box that declares nothing of its own still rises with the inline around it (Chrome: the `<a>` in a
  # `<sup>`, and the `<b>` and the inline-block inside a `vertical-align: 5px` span, move by the parent's
  # shift, and the line grows for them).
  it 'carries a shift into a box that declares none' do
    body = %(<div id="c" style="width:400px">t#{ruler}<span style="vertical-align:5px">o<span id="n">n</span><span id="i" style="display:inline-block;width:10px;height:10px"></span></span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#n', '#i'])
    line, ruler_box, nested, ib = boxes
    baseline = ruler_box[1] - line[1]
    expect(nested[1] - line[1] + font_box[:ascent]).to be_within(0.02).of(baseline - 5)
    expect(ib[1] - line[1] + ib[3]).to be_within(0.02).of(baseline - 5)
  end

  # `middle` / `text-top` / `text-bottom` place the box against the PARENT's font box — which sits wherever the
  # parent's own shift put it (Chrome: a `text-top` box inside a `vertical-align: 5px` span tops out 5 higher
  # than beside it).
  it 'places a font-box-aligned box against a shifted parent' do
    %w[text-top text-bottom middle].each do |mode|
      body = %(<div id="c" style="width:400px">t#{ruler}<span id="p" style="vertical-align:5px">o<span id="i" style="display:inline-block;width:10px;height:10px;vertical-align:#{mode}"></span></span><span id="f" style="display:inline-block;width:10px;height:10px;vertical-align:#{mode}"></span></div>)
      boxes, = measure(body, ['#c', '#i', '#f'])
      shifted, flat = boxes[1], boxes[2]
      expect(flat[1] - shifted[1]).to be_within(0.02).of(5), mode
    end
  end

  # A text-drawing CONTROL's baseline is its font's, wherever it sits: a block-level `<input>` gives the
  # inline-block around it that baseline (Chrome: a 21px input's line is 21 tall, hanging from the input's text
  # rather than its bottom edge), and a flex item holding one aligns on it too (measured: the input lands at 14
  # beside a 32px word). A `<textarea>` scrolls, so it keeps its bottom edge.
  it 'reads a block-level control child as a font baseline' do
    body = %(<div id="c" style="width:400px">t#{ruler}<span id="i" style="display:inline-block"><input id="n" style="display:block"></span></span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#n'])
    line, ruler_box, input = boxes
    baseline = ruler_box[1] - line[1]
    expect(input[1] + input[3] - line[1]).to be > baseline          # its bottom edge is BELOW the baseline…
    expect(line[3]).to be_within(0.02).of(input[3])                 # …and the line is exactly the input tall

    body = %(<div style="display:flex;align-items:baseline;width:400px"><div><input id="n" style="display:block"></div><div id="b" style="font-size:32px">BIG#{ruler}</div></div>)
    boxes, = measure(body, ['#n', '#b span'])
    expect(boxes[0][1]).to be > 0                                   # the input drops to the big word's baseline

    # …but a BLOCK-LEVEL list box stacking real rows reads its baseline off those rows' lines (Chrome: the big
    # word stays at 0 and the 53px `size=3` box drops to 16, its first row's line on the word's baseline), while
    # a DROPDOWN keeps the control rule — its `<option>`s have no box at all in Chrome, so the ones the driver
    # lays out inside it must not answer for it (Chrome: the select drops to 15, not 16).
    body = %(<div style="display:flex;align-items:baseline;width:400px"><div><select id="n" style="display:block" size="3"><option>a</option><option>b</option></select></div><div id="b" style="font-size:32px">BIG</div></div>)
    boxes, = measure(body, ['#n', '#b'])
    expect(boxes[1][1]).to eq(0)
    expect(boxes[0][1]).to be > 10

    body = %(<div style="display:flex;align-items:baseline;width:400px"><div><select id="n" style="display:block"><option>a</option></select></div><div id="b" style="font-size:32px">BIG</div></div>)
    boxes, = measure(body, ['#n', '#b'])
    expect(boxes[1][1]).to eq(0)
    expect(boxes[0][1]).to be_within(0.02).of(15)
  end

  # An INLINE-LEVEL child sits on one of the block's own lines, which already carries its baseline — reading it
  # as a child too would let it win against its own line (Chrome: a `<select multiple>` hands its line the
  # list-box baseline at 67, while its option rows sit at 13).
  it 'reads an inline-level child through its line, not as a child box' do
    body = %(<div style="display:flex;align-items:baseline;width:400px"><div id="i"><select multiple><option>a</option><option>b</option></select></div><div id="b" style="font-size:32px">BIG</div></div>)
    boxes, = measure(body, ['#i', '#b'])
    expect(boxes[0][1]).to eq(0)
    expect(boxes[1][1]).to be > 30
  end

  # An inline-block hangs from its last line — except that a SCROLL CONTAINER inside it has no line to give and
  # hands its bottom MARGIN edge instead (CSS2 §10.8.1 as Blink applies it down the tree; Chrome: 36 for a text
  # line over an `overflow: hidden` one, 46 with `margin-bottom: 10px` on it, and a trailing empty block reads
  # past to it). A text line after it takes over, and a flex item's baseline still reads the scroll container's
  # line.
  it 'hangs an inline-block from a scroll-container child by its margin edge' do
    ib = ->(kids) { %(<div id="c" style="width:400px">t#{ruler}<span id="i" style="display:inline-block">#{kids}</span></div>) }
    boxes, = measure(ib.call('<div>t</div><div style="overflow:hidden;margin-bottom:10px">oh</div>'), ['#c', '#c > span:nth-of-type(1)', '#i'])
    line, ruler_box, box = boxes
    expect(box[1] + box[3] - line[1]).to be_within(0.02).of(ruler_box[1] - line[1])

    boxes, = measure(ib.call('<div>t</div><div id="s" style="overflow:hidden">oh</div><div style="height:5px"></div>'), ['#c', '#c > span:nth-of-type(1)', '#s'])
    line, ruler_box, scroller = boxes
    expect(scroller[1] + scroller[3] - line[1]).to be_within(0.02).of(ruler_box[1] - line[1])

    boxes, = measure(ib.call("<div style=\"overflow:hidden\">oh</div><div>t#{ruler}</div>"), ['#c > span:nth-of-type(1)', '#i span'])
    expect(boxes[1][1]).to be_within(0.02).of(boxes[0][1])

    body = %(<div style="display:flex;align-items:last baseline;width:400px"><div><div>t</div><div style="overflow:hidden;height:40px;margin-bottom:6px">oh#{ruler}</div></div><div style="font-size:32px">BIG#{ruler}</div></div>)
    boxes, = measure(body, ['div > div > div > span', 'div > div:nth-of-type(2) > span'])
    expect(boxes[1][1]).to be_within(0.02).of(boxes[0][1])
  end

  # An inline-block hangs from a LINE BOX (CSS2 §10.8.1), and a TABLE generates none: an inline-block whose
  # content is a table has no baseline of its own and hangs from its bottom margin edge (Chrome: the line is 28
  # tall around a 24px table, where the table's own first-row baseline would make it 24).
  it 'gives an inline-block wrapping a table no baseline of its own' do
    body = %(<div id="c" style="width:400px">t#{ruler}<span id="i" style="display:inline-block"><table id="t"><tr><td>a</td><td>b</td></tr></table></span></div>)
    boxes, = measure(body, ['#c', '#c > span:nth-of-type(1)', '#i', '#t'])
    line, ruler_box, ib, table = boxes
    expect(ib[1] + ib[3]).to be_within(0.02).of(ruler_box[1])   # its bottom margin edge is the baseline
    expect(line[3]).to be > table[3]                            # …so the line is taller than the table
  end

  # A `line-height` SMALLER than the font's own box is a real declaration, not a floor (§10.8: the line
  # box is the declared leading). The half-leading around the font goes NEGATIVE there and a browser
  # keeps it negative — the same LayoutUnit arithmetic the walk's half-leading floors — so the line is exactly
  # as tall as it was told and the text hangs out of both its edges.
  #
  # The RULER cannot be used here, and that is the example's other half: a zero-height `inline-block` is
  # still a box the line has to contain, so putting one on the line floors the descent at zero and takes
  # the 6px line to its own ascent. That is correct, and it is why a marker-based instrument reads this
  # rule as already passing whether or not the engine has it — measured in Chrome, both figures below.
  it 'keeps a line-height below the font box, and grows only for a real box' do
    boxes, = measure('<div id="c" style="width:400px;line-height:6px"><span id="t">text</span></div>', ['#c', '#t'])
    line, text = boxes
    expect(line[3]).to eq(6)                                            # Chrome: exactly the 6 it was given
    expect(text[1] - line[1]).to eq(((6 - text[3]) / 2.0).floor)        # …negative half-leading, floored

    # …and a box the line really HOLDS still floors the descent at its own: the ruler sits on the
    # baseline, so the block is exactly its own baseline tall — no font figure in the claim.
    marked, = measure(%(<div id="c" style="width:400px;line-height:6px">text#{ruler}</div>),
                      ['#c', '#c > span'])
    block, mark = marked
    expect(block[3]).to eq(mark[1] - block[1])
    expect(block[3]).to be > 6
  end

  # …and an ATOMIC reserves its place on the line before it is laid out, which asks nothing of the line's height:
  # its baseline is only readable afterwards. The reservation used to grow the line by a zero-tall box, which is
  # exactly the floor above — so a `text-top` box on a 30px font under `line-height: 8px` took the line to the
  # font's whole ascent (27) where Chrome gives 21. What the box really asks: the line's top rises to the font
  # box's top (where `text-top` hangs it), and its bottom stays the strut's.
  it 'grows a short line for an aligned atomic by the box alone' do
    plain, = measure('<div id="c" style="width:400px;line-height:8px;font-size:30px"><span id="t">x</span></div>', ['#c', '#t'])
    line, text = plain
    expect(line[3]).to eq(8)
    half_leading = text[1] - line[1]                                   # negative: the font box overhangs the line
    expect(half_leading).to be < 0
    aligned_box = '<span id="b" style="display:inline-block;width:10px;height:15px;vertical-align:text-top"></span>'
    boxes, = measure(%(<div id="c" style="width:400px;line-height:8px;font-size:30px"><span id="t">x</span>#{aligned_box}</div>), ['#c', '#t', '#b'])
    line, text, box = boxes
    expect(box[1]).to eq(text[1])                                      # text-top: the box tops out with the font box
    expect(box[1]).to eq(line[1])                                      # …which is now the line's top
    expect(line[3]).to be_within(0.01).of(8 - half_leading)            # …and the bottom is still the strut's

    # …and a box hung from the LINE asks only that the line hold it: a short `top` box leaves the 8px line as it
    # was told, a tall `bottom` one takes it to its own height exactly (Chrome: 8 and 40, where the floor gave
    # the first the font's ascent).
    top, = measure('<div id="c" style="width:400px;line-height:8px;font-size:30px">x<span style="display:inline-block;width:10px;height:5px;vertical-align:top"></span></div>', ['#c'])
    expect(top[0][3]).to eq(8)
    bottom, = measure('<div id="c" style="width:400px;line-height:8px;font-size:30px">x<span style="display:inline-block;width:10px;height:40px;vertical-align:bottom"></span></div>', ['#c'])
    expect(bottom[0][3]).to eq(40)
  end

  # A NON-REPLACED inline box hangs from the line's edges too, with everything aligned to it: its "aligned subtree"
  # (CSS 2 §10.8.1). The line is as tall as the tallest of them, and what is on the baseline keeps its place there.
  # `[line height, <b> top from the line's, <i> top from it]`, less the font's own offset in a 20px line (`base`).
  it 'hangs a text box of top or bottom from the edge of its line, its content with it' do
    figures = lambda {|height, b|
      body   = %(<div id="p" style="line-height:20px">x<i id="i">c</i></div><div id="c" style="line-height:#{height}px">x#{b}<i id="d">c</i></div>)
      (plain, one, line, box, text), = measure(body, ['#p', '#i', '#c', '#c > b', '#d'])
      base = one[1] - plain[1]
      [line[3], (box[1] - line[1] - base).round, (text[1] - line[1] - base).round]
    }
    b = ->(align, height, content = 'a') { %(<b style="vertical-align:#{align};line-height:#{height}px">#{content}</b>) }

    # Chrome and Firefox, every one.
    expect(figures.(60, b.('top', 20))).to eq([60, 0, 20])
    expect(figures.(60, b.('bottom', 20))).to eq([60, 40, 20])
    expect(figures.(20, b.('top', 60))).to eq([60, 20, 0])
    expect(figures.(20, b.('bottom', 60))).to eq([60, 20, 40])
    expect(figures.(20, %(#{b.('top', 40)}<u style="vertical-align:bottom;line-height:70px">s</u>))).to eq([70, 10, 50])
    tall = '<img style="width:10px;height:80px">'
    expect(figures.(20, b.('top', 20) + tall).then {|line, box, text| [box, text - (line - 20)] }).to eq([0, 0])
    expect(figures.(20, b.('bottom', 20) + tall).then {|line, box, text| [box - (line - 20), text - (line - 20)] }).to eq([0, 0])
    # (…a box of the other edge inside it hangs from the line itself: Firefox, and the text — Chrome has it move with `<b>`)
    expect(figures.(60, b.('bottom', 20, 'a<u style="vertical-align:top">s</u>'))).to eq([60, 40, 20])
  end

  # The ONE space between two inline elements — the classic inline-block gap — belongs to the inline it
  # is written inside, `vertical-align` and all. The flow places that space itself rather than through
  # the text-run path, and its copy of "where does this sit" was missing the alignment: a space ALONE in
  # a raised span put the line's deepest point at the BLOCK's baseline, so the line never grew for the
  # raise. A span with a glyph beside the space was always right, which is what hid it.
  it 'raises the line for a space alone in an aligned inline' do
    plain, = measure('<div id="c" style="width:400px">a<span> </span>b</div>', ['#c'])
    moved = %w[super sub text-top 20px].map {|value|
      one, = measure(%(<div id="c" style="width:400px">a<span style="vertical-align:#{value}"> </span>b</div>), ['#c'])
      glyph, = measure(%(<div id="c" style="width:400px">a<span style="vertical-align:#{value}">x</span>b</div>), ['#c'])
      # The claim: the space is placed exactly where a glyph in the same span would be.
      expect(one[0][3]).to eq(glyph[0][3]), value
      one[0][3] > plain[0][3]
    }
    # …and that is not the same line the plain markup gives, for every value that moves a box at all
    # (`text-top` on a span in the parent's own font aligns it where it already was — Chrome: 18 too).
    expect(moved).to eq([true, true, false, true])
  end

  # `middle`, `text-top` and `text-bottom` align the box its LINE HEIGHT makes, not its glyphs' (CSS 2 §10.8.1) — and what is
  # in it goes with it. Chrome's figures.
  it 'aligns an inline box by its line height' do
    figures = ->(value, line, own, inside = 'y') {
      body = %(<div id="c" style="width:400px;line-height:#{line}px">x<span id="b" style="vertical-align:#{value};line-height:#{own}px">#{inside}</span></div>)
      boxes, = measure(body, ['#c', '#b', *('#b u' if inside.include?('<u>'))])
      line_box, *insides = boxes
      [line_box[3], *insides.map {|box| box[1] - line_box[1] }].map {|px| px.round(1) }
    }
    expect(%w[middle text-top text-bottom].map {|value| figures.(value, 40, 60) }).to eq([[60, 21], [71, 32], [72, 21]])
    expect(%w[middle text-top text-bottom].map {|value| figures.(value, 60, 20) }).to eq([[60, 21.8], [60, 22], [60, 19]])
    expect(figures.('middle', 60, 20, 'y<u>z</u>')).to eq([60, 21.8, 21.8])
    expect(figures.('10px', 60, 20, 'y<i style="display:contents"><u>z</u></i>')).to eq([60, 11, 11])
    # …against the font of the box it is in, past one that makes none
    around = 'a<span style="display:contents;font-size:9px"><b id="b" style="vertical-align:text-bottom;font-size:30px">x</b></span>'
    boxes, = measure(%(<div id="c">#{around}</div>), ['#c', '#b'])
    plain, = measure(%(<div id="c">#{around.sub('display:contents;font-size:9px', '')}</div>), ['#c', '#b'])
    expect(boxes).to eq(plain)
  end

  # HTML's own sheet raises and shrinks `<sup>` and `<sub>`, and both halves show.
  it 'gives sup and sub their UA rules' do
    body = %(<div id="c" style="width:400px">x#{ruler}<sup id="s">2</sup></div>)
    boxes, = measure(body, ['#c', '#c > span', '#s'])
    line, ruler, sup = boxes
    plain, = measure('<div id="p">x<span id="f">x</span></div>', ['#p', '#f'])
    expect(sup[3]).to be < plain[1][3]                        # `font-size: smaller`
    expect((ruler[1] - line[1])).to be > plain[1][3] - 2      # …and the line grew for the raise
  end

  # What hangs from an edge of the line does so with all that is in it, however far that is raised or lowered from its own
  # baseline: a box of no line height takes part in its aligned subtree (CSS 2 §10.8.1). Chrome and Firefox.
  it 'hangs a box from the line by all of its aligned subtree' do
    atom = ->(value) { %(<b style="display:inline-block;width:10px;height:10px;vertical-align:#{value}"></b>) }
    figures = ->(inside) {
      boxes, = measure(%(<div id="c" style="font-size:0;line-height:0">#{inside}</div>), ['#c', '#c b'])
      [boxes[0][3], boxes[1][1] - boxes[0][1]]
    }
    expect(figures.(%(<span style="vertical-align:top">#{atom.('50px')}</span>))).to eq([60, 0])
    expect(figures.(%(<span style="vertical-align:top"><span style="vertical-align:20px">#{atom.('30px')}</span></span>))).to eq([60, 0])
    expect(figures.(%(<span style="vertical-align:bottom">#{atom.('-50px')}</span>))).to eq([50, 40])
    expect(figures.(%(<span style="vertical-align:top">#{atom.('baseline')}<span style="vertical-align:top">#{atom.('50px')}</span></span>))).to eq([60, 0])
  end
end
