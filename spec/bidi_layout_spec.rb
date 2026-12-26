# frozen_string_literal: true

# The Unicode Bidirectional Algorithm (UAX #9) in inline layout (bidi.rs, layout.rs `line_layout`): a block's paragraph
# level from its `direction` (or, `unicode-bidi: plaintext`, its first strong character), the embeddings and isolates
# its inline boxes open (CSS Writing Modes 3 §2.2-2.4, `dir` / `<bdi>` / `<bdo>` through the UA sheet), each line
# reordered after it is broken (UAX #9 L1-L2), and an inline box's fragments where its content went (§2.4.3).
#
# The figures are Chrome's, measured headless in the specs' fonts (FONTCONFIG_FILE=spec/fonts/fonts.conf), the text
# in Liberation Mono — `monospace` itself falls back differently for Hebrew there (Chrome to a proportional face, the
# layout to Liberation Mono). Where Chrome and Firefox part, the figure is Firefox's and both are in the comment:
# Chrome splits an embedding's fragment at every child box and lists the fragments of a box in visual order, Firefox
# keeps one fragment per run of one level and lists them in content order, as CSSOM View's `getClientRects` says
# ("in content order").
require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

RSpec.describe 'bidi layout', engine_global: true do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:16px Liberation Mono">#{body}</body></html>)
    ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] }
  end

  def visit(body)
    session = simulated_session(page(body))
    session.visit '/'
    session
  end

  # [x, width] per client rect of each element with an id.
  def rects(session)
    session.evaluate_script(<<~JS)
      (() => {
        const o = {};
        for (const e of document.querySelectorAll('[id]')) o[e.id] = [...e.getClientRects()].map((r) => [r.x, r.width]);
        return o;
      })()
    JS
  end

  def expect_rects(got, want)
    want.each do |id, rects|
      expect(got[id].size).to eq(rects.size), "##{id}: #{got[id].inspect}"
      got[id].zip(rects).each do |(x, w), (wx, ww)|
        expect(x).to be_within(0.05).of(wx), "##{id} x: #{got[id].inspect}"
        expect(w).to be_within(0.05).of(ww), "##{id} width: #{got[id].inspect}"
      end
    end
  end

  # Each shape in a 300px block; [x, width] per client rect of each marked element.
  {
    'reverses the words of a right-to-left line, its Latin one too' => [
      '<div dir=rtl><span id=a>שלום</span> <span id=b>abc</span> <span id=c>עולם</span></div>',
      {'a' => [[261.594, 38.406]], 'b' => [[223.172, 28.813]], 'c' => [[175.156, 38.406]]}
    ],
    'reverses two Hebrew words of a left-to-right line, and only them' => [
      '<div><span id=a>abc</span> <span id=b>שלום</span> <span id=c>עולם</span> <span id=d>def</span></div>',
      {'a' => [[0, 28.813]], 'b' => [[86.438, 38.406]], 'c' => [[38.422, 38.406]], 'd' => [[134.453, 28.813]]}
    ],
    'splits a box whose content is in two level runs' => [
      '<div>abc <span id=s>de אב</span>גד</div>',
      {'s' => [[38.406, 28.813], [86.422, 19.203]]}
    ],
    'puts a right-to-left isolate’s padding on its left' => [
      '<div>x <span dir=rtl id=p style="padding-left:10px">שלום <span id=q>עולם</span></span> y</div>',
      {'p' => [[19.203, 96.422]], 'q' => [[29.203, 38.406]]}
    ],
    'keeps the digits of a number in order on a right-to-left line' => [
      '<div dir=rtl><span id=a>שלום</span> <span id=n>123</span> <span id=c>עולם</span></div>',
      {'a' => [[261.594, 38.406]], 'n' => [[223.172, 28.813]], 'c' => [[175.156, 38.406]]}
    ],
    'reorders an inline-block as a neutral' => [
      '<div dir=rtl><span id=a>שלום</span> <span id=ib style="display:inline-block;width:20px;height:10px"></span> <span id=c>עולם</span></div>',
      {'a' => [[261.594, 38.406]], 'ib' => [[231.984, 20]], 'c' => [[183.969, 38.406]]}
    ],
    # Chrome: #b [[184.766, 38.406], [223.172, 28.813]], split at #c.
    'keeps a left-to-right embedding in one piece on a right-to-left line' => [
      '<div dir=rtl><span id=a>שלום</span> <span dir=ltr id=b>abc <span id=c>def</span></span> <span id=d>עולם</span></div>',
      {'a' => [[261.594, 38.406]], 'b' => [[184.8, 67.2]], 'c' => [[223.172, 28.813]], 'd' => [[136.75, 38.406]]}
    ],
    'puts a normal box’s edges with the content beside them' => [
      '<div dir=rtl><span id=p style="padding-left:10px;padding-right:3px">abc</span> <span id=q>אב</span></div>',
      {'p' => [[258.188, 41.813]], 'q' => [[229.375, 19.203]]}
    ],
    # Chrome: #o [[9.609, 19.203], [0, 9.609]], split at #b.
    'reverses an override whole, its child box too' => [
      '<div><span style="unicode-bidi:bidi-override;direction:rtl" id=o>ab<span id=b>c</span></span></div>',
      {'o' => [[0, 28.8]], 'b' => [[0, 9.609]]}
    ],
    'takes a plaintext paragraph’s direction from its first strong character' => [
      '<div style="unicode-bidi:plaintext"><span id=a>שלום</span> <span id=b>abc</span></div>',
      {'a' => [[261.594, 38.406]], 'b' => [[223.172, 28.813]]}
    ],
    'breaks lines in logical order and reorders each' => [
      '<div dir=rtl style="width:120px"><span id=a>abc def</span> <span id=b>אבג דהו</span> <span id=c>ghi</span></div>',
      {'a' => [[52.781, 67.219]], 'b' => [[14.359, 28.813], [91.188, 28.813]], 'c' => [[52.766, 28.813]]}
    ],
    'justifies a reordered line' => [
      '<div dir=rtl style="width:100px;text-align:justify"><span id=a>אבג</span> <span id=b>abc</span> <span id=c>דהו</span> <span id=d>זחט</span></div>',
      {'a' => [[71.188, 28.813]], 'b' => [[0, 28.813]], 'c' => [[71.188, 28.813]], 'd' => [[32.766, 28.813]]}
    ],
    # The isolate keeps `a` out of the `b...` run, so the dots stay with `b` (dir-isolation-003's line 3). Chrome lists
    # #b's two fragments the other way round: [[251.969, 28.813], [280.781, 9.609]].
    'isolates a box from the text after it' => [
      '<div dir=rtl><span dir=ltr id=a>a</span><span id=b>b...</span></div>',
      {'a' => [[290.391, 9.609]], 'b' => [[280.8, 9.6], [252, 28.8]]}
    ],
    # An inline box's edges go beside its content as the line reordered it, its left edge on its leftmost piece and its
    # right on its rightmost — wherever its padding is in the logical order. A normal box whose content is two level runs
    # is two fragments, its `padding-right` on the Latin one at the right (Firefox; Chrome keeps #s one fragment,
    # [[19.203, 86.828]]).
    'puts a normal box’s edge on the side of its content it is on' => [
      '<div>x <span id=s style="padding-right:10px">שלום <i id=a>abc</i></span> y</div>',
      {'s' => [[19.2, 38.4], [57.6, 48.4]], 'a' => [[67.2, 28.8]]}
    ],
    # …and on a right-to-left line, its left edge left of the Hebrew run (Firefox; Chrome #s [[193.969, 86.828]]).
    'puts a normal box’s edges beside its content on a right-to-left line' => [
      '<div dir=rtl>א <span id=s style="padding-left:10px">abc <i id=h>שלום</i></span> ב</div>',
      {'s' => [[252, 28.8], [194, 58]], 'h' => [[204, 38.4]]}
    ],
    # A collapsible space at an isolate's start is the isolate's, and stays inside it (Chrome #s
    # [[67.219, 9.609], [28.813, 38.406]], a fragment for the space).
    'keeps a space at an isolate’s start inside it' => [
      '<div>abc<span id=s dir=rtl> <i id=h>שלום</i></span>x</div>',
      {'s' => [[28.8, 48]], 'h' => [[28.8, 38.4]]}
    ],
    # …and one at its end (Chrome #s [[38.422, 38.406], [28.813, 9.609]]).
    'keeps a space at an isolate’s end inside it' => [
      '<div>abc<span id=s dir=rtl><i id=h>שלום</i> </span>x</div>',
      {'s' => [[28.8, 48]], 'h' => [[38.4, 38.4]]}
    ],
    # A tab is a segment separator, at the paragraph's level (UAX #9 L1), so it keeps the two Hebrew words on either side
    # of it in their logical order (Firefox: #a 76.8, #b 0).
    'puts a tab at its paragraph’s level' => [
      "<div style=\"white-space:pre\"><span id=a>אב</span>\t<span id=b>גד</span></div>",
      {'a' => [[0, 19.2]], 'b' => [[76.813, 19.2]]}
    ],
    # A block's own `bidi-override` overrides its inline content to its direction (CSS Writing Modes 3 §2.4.1).
    'overrides a block’s inline content' => [
      '<div style="unicode-bidi:bidi-override;direction:rtl"><span id=a>ab</span><span id=b>cd</span></div>',
      {'a' => [[280.8, 19.2]], 'b' => [[261.594, 19.2]]}
    ],
    # A line that drops below a float takes what it noted for its reordering with it: the isolate stays one piece.
    'reorders a line that dropped below a float in the band it dropped to' => [
      '<div style="width:100px"><div style="float:left;width:70px;height:20px"></div><bdi id=b>abcdefgh</bdi> <span id=h>אב</span></div>',
      {'b' => [[0, 76.813]], 'h' => [[0, 19.2]]}
    ],
    # An empty box goes beside the text after it, on the side that text reads from (Firefox: #e 264.2).
    'puts an empty box beside the text after it' => [
      '<div dir=rtl>אב <span id=e style="padding-left:7px"></span> <span id=x>abc</span></div>',
      {'e' => [[235.375, 7]], 'x' => [[242.375, 28.813]]}
    ],
    # …and a tab that white space collapses is a space, not a segment separator: between two Hebrew words, at their level.
    'reorders a collapsed tab as the space it is' => [
      "<div><span id=a>אב</span>\t<span id=b>גד</span></div>",
      {'a' => [[28.813, 19.2]], 'b' => [[0, 19.2]]}
    ],
    # An rtl box's start edge is its right one, its margin outside its border and padding.
    'puts an rtl box’s start margin outside its padding' => [
      '<div dir=rtl>אב <span id=s style="margin-right:6px;padding-right:3px;border-right:1px solid">גד</span> הו</div>',
      {'s' => [[241.984, 23.2]]}
    ],
    # A box's edge that went beside its last word, not its first, is part of the box's one fragment (Chrome and Firefox).
    'keeps a box one fragment where its edge went beside its last word' => [
      '<div>Name: <span id=s style="padding:0 5px 0 2px;margin:0 3px">דוד כהן</span>, 42</div>',
      {'s' => [[99.016, 74.219]]}
    ],
    'keeps an rtl box with Latin text one fragment' => [
      '<div dir=rtl><span id=s style="padding:0 4px;border:1px solid">Sign in now</span></div>',
      {'s' => [[184.375, 115.625]]}
    ],
    # A `dir=auto` isolate resolves its initiator to R by W2 when its first strong character is Hebrew…, and to L here:
    # the number after it follows the Hebrew before it.
    'resolves a number after an auto isolate by the strong character before it' => [
      '<div><span id=h>א</span> <span dir=auto id=a>a!</span> <span id=n>1</span></div>',
      {'h' => [[48.031, 9.609]], 'a' => [[19.219, 19.203]], 'n' => [[0, 9.609]]}
    ],
    # A negative margin pulls what follows it back, over the space before it — the box one fragment from there, though
    # the space and its content share a stretch of the line (Chrome and Firefox).
    'pulls a box back over the space before it by a negative start margin' => [
      'abc <span id=s style="margin-left:-5px;padding-right:3px">שלום</span> def',
      {'s' => [[33.406, 41.406]]}
    ],
    'pulls the box after one back by a negative end margin' => [
      'abc <span id=s style="margin-right:-12px">שלום</span><b id=b>xyz</b> def',
      {'s' => [[38.406, 38.406]], 'b' => [[64.813, 28.813]]}
    ],
    'pulls a box back past the word before it' => [
      'abc <span id=s style="margin-left:-30px">ש</span><span id=t> def</span> <b id=b>xyz</b>',
      {'s' => [[8.406, 9.609]], 't' => [[18.016, 38.406]], 'b' => [[66.031, 28.813]]}
    ],
    # …on a line that wraps, its Hebrew on the next one, which reorders.
    'pulls a box back on a line whose paragraph reorders' => [
      '<div style="width:200px">abc <span id=s style="margin-left:-12px">xyz</span> def ghi jkl mno pqr stu <span id=h>שלום</span></div>',
      {'s' => [[26.406, 28.813]], 'h' => [[115.219, 38.406]]}
    ],
    # …and in an rtl paragraph, the box's end margin on its right (Firefox, and Chrome in visual order).
    'pulls what follows an rtl paragraph’s box back by its negative margin' => [
      '<div dir=rtl>אב abc <span id=s style="margin-right:-5px;padding-left:3px">שלום</span><span id=t> def גד</span></div>',
      {'s' => [[196.359, 41.406]], 't' => [[186.75, 9.609], [157.938, 28.813], [129.125, 28.813]]}
    ],
    # …and an isolating box's, whose end edge lies inside the isolate it closes: the space after it is not the box's.
    'pulls what follows an isolating box back by its negative end margin' => [
      'abc <span id=s dir=rtl style="margin-left:-12px">שלום</span> def',
      {'s' => [[26.406, 38.406]]}
    ],
    # A static position the line notes before a box's opening edge goes down is still after the edge: after the outer
    # box's padding and before the inner one's, whose own content it does not stand in (Chrome and Firefox)…
    'puts a static position after the opening edge it waited on' => [
      '<div style="position:relative">abc <span style="padding-left:5px"><i id=m style="position:absolute;width:3px;height:3px"></i>' \
      '<span style="padding-left:3px">שלום</span></span></div>',
      {'m' => [[43.406, 3]]}
    ],
    # …but one written before a box opens stays before it, though the box's negative margin pulls its edges back past it.
    'keeps a static position before a box whose negative margin pulls back past it' => [
      '<div style="position:relative">abc <i id=m style="position:absolute;width:3px;height:3px"></i>' \
      '<span style="margin-left:-10px;padding-left:5px">שלום</span></div>',
      {'m' => [[38.406, 3]]}
    ],
    # …and in an rtl paragraph, after an rtl box's opening edge on its right.
    'puts a static position after the opening edge it waited on in an rtl paragraph' => [
      '<div style="position:relative" dir=rtl>אב <span style="padding-right:5px"><i id=m style="position:absolute;width:3px;height:3px"></i>abc</span></div>',
      {'m' => [[263.188, 3]]}
    ],
    # The space a box's content ends with hangs at the line's end; its end edge, after the space, goes beside its content.
    'puts an end edge after a hanging space beside its box’s content' => [
      '<div dir=rtl><span id=a>אב</span> <span id=s style="padding-left:4px;border-left:2px solid">גד </span></div>',
      {'a' => [[280.797, 19.203]], 's' => [[245.984, 25.203]]}
    ],
    # …and an out-of-flow box's static position after it, past the end edge of the box it is in.
    'puts a static position after an end edge after a hanging space' => [
      '<div style="position:relative;width:100px;direction:rtl">bb <span style="padding-left:4px"><i id=m style="position:absolute;width:3px;height:3px"></i></span></div>',
      {'m' => [[77.797, 3]]}
    ]
  }.each do |title, (body, want)|
    it title do
      session = visit(%(<div style="width:300px">#{body}</div>))
      expect_rects(rects(session), want)
    end
  end

  # An rtl inline box as a containing block runs from its first fragment's right edge to its last one's left (CSS 2.1
  # §10.1): here its content, `ipsum dolor` and the space the isolate ends with, is two fragments, the space's on the
  # left. Chrome (one fragment, [57.609, 115.234]) and Firefox (these two) put the boxes alike —
  # css/cssom/getComputedStyle-insets-relpos-inline.html's mixed-directions shape.
  it 'takes an rtl inline box\'s containing block from its first fragment\'s right to its last one\'s left' do
    session = visit(
      '<div style="position:relative;width:max-content">Lorem <span id=s style="position:relative" dir=rtl>ipsum dolor ' \
      '<div id=a dir=ltr style="position:absolute;width:5em;height:1em;inset-inline-start:0"></div>' \
      '<div id=b dir=ltr style="position:absolute;width:5em;height:1em;inset-inline-end:0"></div></span> sit amet</div>'
    )
    expect_rects(rects(session), 's' => [[67.219, 105.625], [57.609, 9.609]], 'a' => [[57.609, 80]], 'b' => [[92.844, 80]])
    # …and so do their resolved insets (Chrome: `right` 35.2344px, `left` 35.2344px).
    insets = session.evaluate_script("['a', 'b'].map((id) => { const c = getComputedStyle(document.getElementById(id)); return [c.left, c.right].map(parseFloat); })")
    expect(insets.flatten).to match([0, be_within(0.05).of(35.234), be_within(0.05).of(35.234), 0])
  end

  # A point below a line all left to right goes to the end of its rightmost text, not to the end of an inline-block's,
  # whose pieces come after its block's (Chrome: `def` 4).
  it 'puts a point below a line at the end of its rightmost text' do
    session = visit('<div style="padding:20px 0;width:300px">abc <span style="display:inline-block">xyz</span> def</div>')
    got = session.evaluate_script(<<~JS)
      (() => { const c = document.caretPositionFromPoint(100, 50); return [c.offsetNode.textContent, c.offset]; })()
    JS
    expect(got).to eq([' def', 4])
  end

  # A range's rects across a level boundary: one per level run, in content order, and the space between `אבגד` and
  # `abc` on the right-to-left line is the Hebrew run's, beside its letters (Firefox: `252+38.4, 223.2+19.2` and
  # `9.6+28.8, 48+28.8`; Chrome the first two the other way round). Its carets go where Chrome and Firefox both put
  # them; a point at a level boundary goes to Firefox's place (Chrome: 10,9 → 8 and 40,27 → 4).
  it 'places range rects, carets and caret points across level runs' do
    session = visit('<div style="width:300px"><div id=r dir=rtl>אבגד abc</div><div id=l>abc אבגד xyz</div></div>')
    got = session.evaluate_script(<<~JS)
      (() => {
        const rects = (id, a, b) => {
          const q = document.createRange();
          q.setStart(document.getElementById(id).firstChild, a);
          q.setEnd(document.getElementById(id).firstChild, b);
          return [...q.getClientRects()].map((x) => [x.x, x.width]);
        };
        const t = document.getElementById('r').firstChild;
        const carets = [0, 2, 4, 6, 8].map((i) => {
          const q = document.createRange();
          q.setStart(t, i);
          return q.getBoundingClientRect().x;
        });
        const points = [[296, 9], [285, 9], [266, 9], [230, 9], [10, 9], [40, 27], [50, 27], [70, 27]].map(([x, y]) => {
          const p = document.caretPositionFromPoint(x, y);
          return p.offsetNode.parentNode.id + p.offset;
        });
        return [rects('r', 1, 7), rects('l', 1, 7), carets, points];
      })()
    JS
    expect_rects({'r' => got[0], 'l' => got[1]}, {'r' => [[252, 38.4], [223.2, 19.2]], 'l' => [[9.6, 28.8], [48, 28.8]]})
    got[2].zip([300, 280.8, 261.6, 232.8, 252]).each {|x, want| expect(x).to be_within(0.05).of(want) }
    expect(got[3]).to eq(%w[r0 r2 r4 r6 r5 l8 l7 l5])
  end

  # Two numbers with a space between them read right to left there (UAX #9 N1: a European number is as a right-to-left letter to
  # the neutrals beside it), the space a run of its own (Firefox's order; Chrome's is left to right).
  it 'places numbers beside each other' do
    session = visit("<div style='width:300px' dir=rtl><div id=n>אב 12 34</div><div id=m>אב 12 <b id=b>cd</b> 34</div></div>")
    got     = session.evaluate_script(<<~JS)
      Object.fromEntries(['n', 'm', 'b'].map((id) => {
        const range = document.createRange();
        range.selectNodeContents(document.getElementById(id).firstChild);
        return [id, [...range.getClientRects()].map((rect) => [rect.x, rect.width])];
      }))
    JS
    expect_rects(got.slice('n', 'b'), {'n' => [[271.2, 28.8], [252, 19.2], [242.4, 9.6], [223.2, 19.2]], 'b' => [[194.4, 19.2]]})
  end

  # …and the space beside a number an inline box's edge is in, or at, where the line put it: Firefox's rects of the last text of
  # each (Chrome's the same but for the order), and none without a figure where no space is between two pieces.
  it 'places the space beside a number that boxes part' do
    session = visit(<<~HTML)
      <div style="width:300px"><div dir=rtl>שלום <b>1</b>2 34</div><div dir=rtl>שלום <b>111</b>2 3</div><div dir=rtl>שלום<b> 12</b></div>
      <div>אב 12<b style="padding:0 5px"> 3</b></div></div><div style="width:max-content">(שלום12)</div>
    HTML
    got = session.evaluate_script(<<~JS)
      Object.fromEntries([...document.querySelectorAll('div:not(:has(div))')].map((div, i) => {
        const range = document.createRange();
        range.selectNodeContents(div.lastChild);
        return [i, [...range.getClientRects()].map((rect) => [rect.x, rect.width])];
      }))
    JS
    expect_rects(got.transform_keys(&:to_i), {
      0 => [[242.4, 9.6], [223.2, 9.6], [204, 19.2]],
      1 => [[242.4, 9.6], [204, 9.6], [194.4, 9.6]],
      2 => [[252, 9.6], [232.8, 19.2]],
      3 => [[14.6, 9.6], [5, 9.6]],
      4 => [[0, 9.6], [28.8, 38.4], [9.6, 19.2], [67.2, 9.6]]
    })
  end

  # `Selection.modify` to a line's boundary goes to its logical start or end, wherever the reordering put that: Chrome
  # and Firefox both `7 0 0 7 7 0` here (selection/bidi/modify.tentative.html's contract).
  it 'extends a selection to the logical boundary of a mixed line' do
    session = visit('<div id=r dir=rtl>אבג abc</div><div id=l>abc אבג</div><div id=r2 dir=rtl>abc אבג</div>')
    got = session.evaluate_script(<<~JS)
      (() => {
        const sel = getSelection();
        return ['r', 'l', 'r2'].flatMap((id) => ['left', 'right'].map((d) => {
          sel.collapse(document.getElementById(id), 0);
          sel.modify('extend', d, 'lineboundary');
          return sel.focusOffset;
        }));
      })()
    JS
    expect(got).to eq([7, 0, 0, 7, 7, 0])
  end

  # The painter draws each piece in its level's direction, where the line put it: an outside marker of a right-to-left
  # list item reads `1.` from the right — Firefox shows `ff .1`, the period left of the digit.
  # [x, width, y, height] of each element with an id — for the shapes where the line's height is the question too.
  def boxes(session)
    session.evaluate_script(<<~JS)
      (() => {
        const o = {};
        for (const e of document.querySelectorAll('[id]')) o[e.id] = [...e.getClientRects()].map((r) => [r.x, r.width, r.y, r.height]);
        return o;
      })()
    JS
  end

  def expect_boxes(got, want)
    want.each do |id, rects|
      expect(got[id].size).to eq(rects.size), "##{id}: #{got[id].inspect}"
      got[id].flatten.zip(rects.flatten).each do |v, w|
        expect(v).to be_within(0.05).of(w), "##{id}: #{got[id].inspect}"
      end
    end
  end

  # A line-clamp container of an rtl paragraph: its lines reorder, and it clamps after the second (the third laid out
  # where it would be, its boxes still answering) — Chrome's figures.
  it 'clamps a right-to-left paragraph at its Nth line' do
    session = visit(
      '<div style="width:300px"><div id=m dir=rtl style="display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden">' \
      'אבג דהו זחט abc יכל מנס עפצ קרש תאב גדה וזח <span id=a>טיכ</span> למנ <span id=b>xyz</span> סעפ צקר שתא</div><div id=after>z</div></div>'
    )
    expect_boxes(boxes(session), 'm' => [[0, 300, 0, 36]], 'a' => [[155.969, 28.813, 18, 18]], 'b' => [[79.141, 28.813, 18, 18]], 'after' => [[0, 300, 36, 18]])
  end

  # A reordered line holding a character set in a fallback face is raised to that face's ascent and descent, as any line
  # is (Noto Sans CJK: 24 where Arial's is 18) — Chrome's figures.
  it 'raises a reordered line to the face a character falls back to' do
    session = visit(
      '<div style="width:300px;font:16px Arial"><div id=d>abc <span id=h>שלום</span> <span id=j>日本</span> def</div><div id=after>z</div></div>'
    )
    expect_boxes(boxes(session), 'd' => [[0, 300, 0, 24]], 'h' => [[30.25, 35.172, 5, 17]], 'j' => [[69.875, 32.016, 5, 17]], 'after' => [[0, 300, 24, 18]])
  end

  it 'paints a right-to-left marker in visual order' do
    session = visit('<ol dir=rtl style="margin:0;padding:0 40px;width:200px"><li>ff</li></ol>')
    runs = session.evaluate_script('RustyRacer.steps.paintRuns()')
    expect(runs.map {|r| [r['text'], r['rtl']] }).to eq([['ff', false], ['1', false], ['.', true]])
    runs.map {|r| r['x'] }.zip([220.8, 259.2, 249.6]).each {|x, want| expect(x).to be_within(0.05).of(want) }
  end
end
