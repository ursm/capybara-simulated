# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The scrollable overflow region (css-overflow-3 §3.1-3.2), which is what `scrollWidth` /
# `scrollHeight` report. Two rules decide it, and the driver had neither:
#
#   1. the content a box lays out ITSELF is extended by that box's END padding — a `padding: 10px`
#      scroller holding a 110px child scrolls 130, not 120;
#   2. what overflows the SCROLL ORIGIN is unreachable and reports nothing, and which physical edge
#      the origin is on follows `writing-mode` / `direction` — so the same leftwards overflow is
#      130 in an LTR block and 220 in an RTL one.
#
# Every figure is Chrome 151-measured on this machine. Chrome reserves a 15px classic scrollbar
# where we reserve none, so the cases here all OVERFLOW: the region is then wider than the box and
# the gutter cancels out of the answer (it moves the content and the client edge by the same 15).
RSpec.describe 'the scrollable overflow region' do
  # A `100x100` scroller with `padding: 10px` around `body`, and the pair it reports.
  def scroller(inner, style: '', probe: 's')
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               body { margin: 0; font: 16px Arial }
               #s { overflow: scroll; width: 100px; height: 100px; padding: 10px; #{style} }
               .i { width: 110px; height: 110px }
             </style></head><body><div id="s">#{inner}</div></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session.evaluate_script("(function () { var s = document.getElementById('#{probe}');
                              return [s.scrollWidth, s.scrollHeight]; })()")
  end

  # What each shape's `.m`s report, or the page where it has none: `[scrollWidth, scrollHeight]` — Chrome's and Firefox's.
  def expect_regions(shapes)
    got = shapes.keys.to_h {|body|
      html = %(<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0; font: 16px/22px monospace }</style>#{body})
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
      session.visit '/'
      [body, session.evaluate_script(<<~JS)]
        (() => {
          const marked = [...document.querySelectorAll('.m')];
          return (marked.length ? marked : [document.documentElement]).map((m) => [m.scrollWidth, m.scrollHeight]);
        })()
      JS
    }
    expect(got).to eq(shapes)
  end

  # …and a descendant that starts or stops CLIPPING changes it with no box moving at all: what the clip is is kept
  # under the box's stamp across passes (`clipsContent`), so a class that changes nothing but `overflow` has to reach it.
  # Chrome: 310 (the grandchild's overflow, not extended by the end padding), 170, 310.
  it 'follows a descendant that starts and stops clipping' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               body { margin: 0; font: 16px Arial }
               #s { overflow: scroll; width: 100px; height: 100px; padding: 10px }
               #w { height: 150px } .clip { overflow: hidden }
             </style></head><body><div id="s"><div id="w"><div style="height:300px"></div></div></div></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const s = document.getElementById('s'), w = document.getElementById('w'), r = [s.scrollHeight];
        w.classList.add('clip'); r.push(s.scrollHeight); w.classList.remove('clip'); r.push(s.scrollHeight);
        return r;
      })()
    JS
    expect(got).to eq([310, 170, 310])
  end

  # §3.2: the region is the union of the box's padding box and its content, and the content half
  # reaches one END padding further — the padding is part of what scrolls past.
  it 'extends the content by the end padding' do
    expect(scroller('<div class="i"></div>')).to eq([130, 130])
  end

  # …the padding on the side the content actually runs out of, which need not be the same figure.
  it 'uses each end padding on its own axis' do
    expect(scroller('<div class="i"></div>', style: 'padding: 5px 10px 20px 40px')).to eq([160, 135])
  end

  # A descendant's MARGIN box is what the region unions, so the margin lands inside the padding.
  it 'counts the child margins inside it' do
    expect(scroller('<div class="i" style="margin:7px"></div>')).to eq([144, 144])
  end

  # Borders are not part of it: the region starts at the padding edge, so a bordered scroller whose
  # content fits reports the client box and every "is there more?" affordance stays off.
  it 'measures from the padding edge, not the border edge' do
    expect(scroller('<div class="i"></div>', style: 'border: 3px solid')).to eq([130, 130])
  end

  # Only the content the box lays out itself takes the padding. Overflow that PROPAGATED from
  # deeper down arrives at its own edge — a 10px-wide child holding a 160px grandchild is 170.
  it 'does not re-pad overflow propagated from a descendant' do
    expect(scroller('<div style="width:10px"><div style="width:160px;height:10px"></div></div>'))
      .to eq([170, 120])
  end

  # …nor an out-of-flow box, which the container never placed in flow at all.
  it 'does not pad an absolutely positioned descendant' do
    expect(scroller('<div style="position:absolute;left:10px;top:10px;width:110px;height:110px"></div>',
                    style: 'position: relative')).to eq([120, 120])
  end

  # A relatively-positioned child is BOTH: it extends the region from where it sits, while the
  # padding follows the flow position it moved from. `left: 5px` is still the unshifted edge plus
  # the padding; `left: 40px` has outrun it.
  it 'pads a relative child from its flow position and unions it from its shifted one' do
    expect(scroller('<div class="i" style="position:relative;left:5px"></div>')).to  eq([130, 130])
    expect(scroller('<div class="i" style="position:relative;left:40px"></div>')).to eq([160, 130])
    expect(scroller('<div class="i" style="position:relative;left:-30px"></div>')).to eq([130, 130])
  end

  # §3.1: content behind the SCROLL ORIGIN is unreachable, so overflow towards the start edge adds
  # nothing — a negative margin scrolls no further left in an LTR block.
  it 'reports nothing for overflow behind the scroll origin' do
    expect(scroller('<div class="i" style="margin-left:-30px"></div>')).to eq([120, 130])
  end

  # …and the origin is the edge the box lays content out FROM, so in an RTL block the same
  # leftwards overflow is reachable and the end padding is the left one.
  it 'scrolls the other way in an RTL block' do
    expect(scroller('<div style="width:200px;height:20px"></div>', style: 'direction: rtl'))
      .to eq([220, 120])
  end

  # A flex container's origin is its MAIN-START edge, so what a `row-reverse` row pushes off the
  # left is as reachable as what a plain row pushes off the right: Chrome reports 370 for both.
  it 'scrolls from the flex main-start edge in either direction' do
    items = '<div class="i" style="min-width:110px;min-height:110px"></div>' * 3
    expect(scroller(items, style: 'display:flex; gap:10px; align-items:start')).to eq([370, 130])
    expect(scroller(items, style: 'display:flex; gap:10px; align-items:start; flex-direction:row-reverse'))
      .to eq([370, 130])
  end

  # A clipping child scrolls its own content: what overflows IT is not scrollable content of
  # anything above it, so the ancestor reports only the child's own box.
  it 'stops at a clipping descendant' do
    expect(scroller('<div style="width:10px;overflow:hidden"><div style="width:160px;height:10px"></div></div>'))
      .to eq([120, 120])
  end

  # The floor is the client box, whatever the region does — a box whose content fits reports its
  # own padding box and never its border box.
  it 'floors at the client box' do
    expect(scroller('<div style="width:10px;height:10px"></div>')).to eq([120, 120])
  end

  # A box that CANNOT scroll reports the plain union of what is inside it: no child margins, no end
  # padding. Every rule above belongs to the scroll container, and `overflow: visible` is the far
  # more common case — Chrome measured on each pair.
  describe 'a box that cannot scroll' do
    def plain(inner, style: '')
      html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
                 body { margin: 0; font: 16px Arial }
                 #s { width: 100px; height: 20px; #{style} }
               </style></head><body><div id="s">#{inner}</div></body></html>)
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
      session.visit '/'
      session.evaluate_script("(function () { var s = document.getElementById('s');
                                return [s.scrollWidth, s.scrollHeight]; })()")
    end

    it 'takes no end padding' do
      expect(plain('<div style="height:40px"></div>', style: 'padding-bottom: 10px')).to eq([100, 40])
      expect(plain('<div style="height:40px"></div>', style: 'padding-bottom: 10px; overflow: hidden'))
        .to eq([100, 50])
    end

    it 'takes no child margins' do
      expect(plain('<div style="height:20px;margin-bottom:50px"></div>')).to eq([100, 20])
      expect(plain('<div style="height:20px;margin-bottom:50px"></div>', style: 'overflow: hidden'))
        .to eq([100, 70])
    end

    # `overflow: clip` clips but forbids scrolling, so it is not a scroll container and reports the
    # `visible` figures — while ONE non-visible axis makes the other `auto`, so an `overflow-x`
    # scroller pads both.
    it 'tells clip from hidden, and pads both axes of a one-axis scroller' do
      expect(plain('<div style="height:40px"></div>', style: 'padding-bottom: 10px; overflow: clip'))
        .to eq([100, 40])
      expect(plain('<div style="height:40px"></div>', style: 'padding-bottom: 10px; overflow-x: hidden'))
        .to eq([100, 50])
    end

    # …and `flex-direction` only moves the origin on a scroll container: the same row that overflows
    # 200px to the left reports 100 while it cannot scroll, and 300 once it can.
    it 'ignores flex-direction until it can scroll' do
      item = '<div style="width:300px;flex:none;height:10px"></div>'
      expect(plain(item, style: 'display:flex; flex-direction:row-reverse')).to eq([100, 20])
      expect(plain(item, style: 'display:flex; flex-direction:row-reverse; overflow:scroll')).to eq([300, 20])
    end

    # An RTL block flips the origin either way — `direction` is not the scroll container's business.
    it 'flips an RTL block whether or not it scrolls' do
      wide = '<div style="width:300px;height:10px"></div>'
      expect(plain(wide, style: 'direction: rtl')).to eq([300, 20])
      expect(plain(wide, style: 'direction: rtl; overflow: scroll')).to eq([300, 20])
    end
  end

  # Margins are unioned only where a box HAS a margin box: not on a table's internal boxes
  # (CSS 2.1 §17.5) and not on a `<br>`. Padding on a cell still counts, through the cell's own box.
  it 'ignores margins where margins do not apply' do
    table = '<table><tbody id="tb"><tr id="tr"><td id="td">x</td><td>y</td></tr></tbody></table>'
    expect(scroller(%(<style>#tr { margin-right: 400px }</style>#{table}), probe: 'tb')).to eq([22, 20])
    expect(scroller(%(<style>#td { margin-right: 400px }</style>#{table}), probe: 'tr')).to eq([22, 20])
    expect(scroller(%(<style>#td { padding-right: 400px }</style>#{table}), probe: 'tr')).to eq([421, 20])
    expect(scroller('<style>#b { margin-right: 400px }</style><div id="d" style="width:200px">a<br id="b">b</div>',
                    probe: 'd')).to eq([200, 36])
  end

  # `relativeOffset` is also the CSSOM side of `top` / `left`, and it is asked for STICKY boxes,
  # whose shift is never folded into the box at all. Only the caller that APPLIES a shift records
  # it — reading `getComputedStyle(...).top` must not change what the next pass measures.
  it 'is not disturbed by a computed-style read on a sticky child' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px Arial }</style>
             </head><body><div style="display:flex">
               <div id="z" style="width:100px"></div>
               <div id="c" style="flex:1;overflow:scroll;height:100px;padding:10px">
                 <div id="k" style="position:sticky;top:40px;width:110px;height:110px"></div>
               </div></div></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([130, 130])
      (function () {
        var c = document.getElementById('c'), before = c.scrollHeight;
        getComputedStyle(document.getElementById('k')).top;
        document.getElementById('z').style.width = '200px';
        return [before, c.scrollHeight];
      })()
    JS
  end

  # A table CAPTION sits at the table's BORDER box, OUTSIDE the border+padding (§17.4 wrapper box), so a caption
  # wider or taller than the grid OVERFLOWS the table's padding box (the scrollport) even though its edge only
  # reaches the border box. scrollWidth / scrollHeight count it — the border-box-seeded union alone could not,
  # since the caption's edge coincides with the seed. (Caption heights are comfortably above the text line so the
  # figures don't depend on the face; each is Chrome-measured on this machine.)
  def table_scroll(table_style, caption_style)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px Arial }</style>
             </head><body><table id="t" style="#{table_style}"><caption style="#{caption_style}">W</caption>
             <tr><td style="width:40px;height:20px;padding:0">a</td></tr></table></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session.evaluate_script("(function () { var t = document.getElementById('t'); return [t.scrollWidth, t.scrollHeight]; })()")
  end

  # The caption (width 300) reaches the border-box right at x=300; the padding box starts at clientLeft=10, so the
  # region is 300-10=290 wide — past the 80px grid padding box. scrollHeight is the grid, the caption sits above it.
  it 'counts a wide top caption overflowing the table padding box' do
    expect(table_scroll('width:100px;border:10px solid;border-spacing:0', 'width:300px;height:30px')).to eq([290, 50])
  end

  # A caption NARROWER than the table does not extend the region past the grid's own padding box (80 wide).
  it 'leaves scrollWidth at the padding box for a narrow caption' do
    expect(table_scroll('width:100px;border:10px solid;border-spacing:0', 'width:40px;height:30px')).to eq([80, 50])
  end

  # A bottom caption sits below the table's bottom border, overflowing the padding box downward: the region runs
  # from clientTop=10 to the caption bottom (70), i.e. 60 tall — and 290 wide for the same reason as above.
  it 'counts a bottom caption overflowing the table padding box downward' do
    expect(table_scroll('width:100px;border:10px solid;border-spacing:0;caption-side:bottom', 'width:300px;height:30px')).to eq([290, 60])
  end

  # A border-collapse table's scroll region runs to its BORDER-box far corner, not the padding box: Chrome reports
  # scrollWidth == clientWidth - clientLeft and scrollHeight == clientHeight - clientTop, i.e. only the TOP-LEFT
  # outer-half border is the scrollport origin — the FAR outer-half border stays inside the region (a separate
  # table, by contrast, reports the padding box on both axes). Each figure is Chrome-measured on this machine.
  def plain_table_scroll(table_style, inner)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px Arial }</style>
             </head><body><table id="t" style="#{table_style}">#{inner}</table></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session.evaluate_script("(function () { var t = document.getElementById('t'); return [t.scrollWidth, t.scrollHeight]; })()")
  end

  # border:10 collapse over a 100x40 border box: clientLeft/Top = the 5px outer half, so 100-5 / 40-5.
  # …and an ANONYMOUS box overflows like any other, which is a question about the ENUMERATION and not about
  # the region: CSS Grid §4 wraps a grid's contiguous run of bare text in an anonymous block container item,
  # and the raw child list yields the TEXT NODE, which has no box. Skipped here, the scroller reports itself
  # UNSCROLLABLE — no mismatch, no decline and no crash, the third of the four invisible failures that the
  # `display: contents` phantom box taught. Measured with the raw list: `scrollWidth` 60 against Chrome's 200.
  it 'sees an anonymous grid item that overflows the scroller' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head><body style="margin:0">
               <div id="s" style="overflow:auto;width:60px;height:40px">
                 <div style="display:grid;grid-template-columns:200px">wide bare text here</div>
               </div></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('s').scrollWidth")).to eq(200)
  end

  it 'runs a collapse table scroll region to its border-box far corner' do
    expect(plain_table_scroll('width:100px;border:10px solid;border-collapse:collapse',
                              '<tr><td style="width:40px;height:20px;padding:0">a</td></tr>')).to eq([95, 35])
  end

  # A separate table with the same nominal border stops at the padding box (100-20 / 40-20) — the contrast.
  it 'stops a separate table scroll region at the padding box' do
    expect(plain_table_scroll('width:100px;border:10px solid;border-spacing:0',
                              '<tr><td style="width:40px;height:20px;padding:0">a</td></tr>')).to eq([80, 20])
  end

  # Asymmetric collapse borders (top 6 / right 20 / bottom 2 / left 4): the outer halves are 3/10/1/2, so the
  # near-edge origin is left 2 / top 3 and the far edge is the border box — 100-2 wide, 28-3 tall.
  it 'uses each outer-half border on its own edge for an asymmetric collapse table' do
    expect(plain_table_scroll('width:100px;border-style:solid;border-width:6px 20px 2px 4px;border-collapse:collapse',
                              '<tr><td style="width:40px;height:20px;padding:0">a</td></tr>')).to eq([98, 25])
  end

  # The region is stamped when something READS it, not after every pass — so a box one pass MOVED and the next left
  # alone still reaches its scroller from where it went: the first pass grows `#a` and pushes `#b` down (`#b` itself
  # unchanged), the second touches only a box outside, and only then is the region asked. (Chrome: 100, 140.)
  it 'follows a box two passes back when nothing read the region between them' do
    html = %(<!DOCTYPE html><html><head><style>body { margin: 0 } #s { overflow: auto; width: 100px; height: 100px }
               #a { height: 10px } #b { height: 80px } #o { height: 10px }</style></head>
             <body><div id="s"><div id="a"></div><div id="b"></div></div><div id="o"></div></body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const sc = document.getElementById('s'), out = [sc.scrollHeight];
        document.getElementById('a').style.height = '60px';
        document.body.offsetHeight;
        document.getElementById('o').style.height = '20px';
        document.body.offsetHeight;
        out.push(sc.scrollHeight);
        return out;
      })()
    JS
    expect(got).to eq([100, 140])
  end

  # …and an element with NO box has no region at all, whatever a pass left it: not rendered, detached, or
  # `display: contents`. (Chrome: 100, then 0 every time.)
  it 'reports no region for an element without a box' do
    html = '<!DOCTYPE html><body><div id="d" style="width:100px;height:10px"></div>' \
           '<div id="c" style="display:contents"><i>x</i></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.getElementById('d'), out = [d.scrollWidth];
        d.style.width = '300px'; document.body.offsetHeight;
        d.style.display = 'none'; document.body.offsetHeight;
        out.push(d.scrollWidth, d.scrollHeight);
        d.style.display = ''; d.remove();
        out.push(d.scrollWidth, document.getElementById('c').scrollWidth);
        return out;
      })()
    JS
    expect(got).to eq([100, 0, 0, 0, 0])
  end
  # The LINE BOXES are scrollable overflow too (§2.2: the content a box lays out includes its text), each line to the
  # far end of what it holds — a `nowrap` line past its scroller, a long word past an `overflow: hidden` box, wherever
  # `text-align` put the line — and nothing behind the scroll origin, which `direction: rtl` moves to the right.
  # (Chrome / Firefox: 275 / 275 / 188 wide; `f` 227x36 in Chrome; an `overflow: visible` box reports the plain
  # union, 306x30. The heights here are the client box: neither browser's horizontal scrollbar is drawn here.)
  it 'reaches as far as the lines of text in it' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               body { margin: 0; font: 16px Arial } .s { overflow: auto; width: 100px; height: 50px; white-space: nowrap }
             </style></head><body>
             <div id="b" class="s">lorem ipsum dolor sit amet consectetur</div>
             <div id="c" class="s" style="direction:rtl">lorem ipsum dolor sit amet consectetur</div>
             <div id="e" class="s" style="text-align:center">lorem ipsum dolor sit amet</div>
             <div id="f" style="overflow:hidden;width:100px;height:30px">supercalifragilisticexpialidocious word</div>
             <div id="g" style="width:100px;height:30px;white-space:nowrap">visible overflow is not scrollable for this box</div>
             </body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['b', 'c', 'e', 'f', 'g'].map((id) => { const e = document.getElementById(id); return [e.scrollWidth, e.scrollHeight]; })
    JS
    expect(got).to eq([[275, 50], [275, 50], [188, 50], [227, 36], [306, 30]])
  end

  # …and an element's scroll offsets are clamped to the region, as the document's are: `scrollLeft = 99999` lands at
  # `scrollWidth - clientWidth`, and an rtl scroller, scrolling from its right, takes offsets from `-max` to 0 (CSSOM
  # View §6). (Firefox: 175, -175, 0. Chrome: 175, -174, 1 — fractional advances under its rounding.)
  it 'clamps an element scroller to its region, from whichever edge it scrolls from' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               body { margin: 0; font: 16px Arial } .s { overflow: auto; width: 100px; height: 50px; white-space: nowrap }
             </style></head><body>
             <div id="b" class="s">lorem ipsum dolor sit amet consectetur</div>
             <div id="c" class="s" style="direction:rtl">lorem ipsum dolor sit amet consectetur</div>
             </body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const b = document.getElementById('b'), c = document.getElementById('c'), out = [];
        b.scrollLeft = 99999; out.push(b.scrollLeft);
        c.scrollLeft = -99999; out.push(c.scrollLeft);
        c.scrollLeft = 50; out.push(c.scrollLeft);
        return out;
      })()
    JS
    expect(got).to eq([175, -175, 0])
  end
  # A form control's SHOWN text is laid out in its box (walk.rs `control_text`), so it is the control's overflow as any
  # line is: a textarea's lines past its height, a field's value past its width — and the offsets clamp to it. A FIELD's
  # placeholder is the exception: the field clips it and scrolls to none of it, where a textarea's scrolls like its
  # value. (Chrome: 100x80 / 40, 123 / 73, 50 / 0, 100x80 / 40. Heights are left out for the fields: their box does not
  # follow their font yet, 15 where Chrome's 16px Arial is 18.)
  it 'reaches as far as the text a control shows' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               .c { font: 16px Arial; padding: 0; border: 0; overflow: hidden }
               textarea.c { width: 100px; height: 40px; line-height: 20px }
               input.c { width: 50px }
             </style></head><body style="margin:0">
             <textarea id="t" class="c">a\nb\nc\nd</textarea>
             <input id="i" class="c" value="a long value here"><input id="p" class="c" placeholder="a long placeholder here">
             <textarea id="tp" class="c" placeholder="a\nb\rc\r\nd"></textarea>
             </body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['t', 'i', 'p', 'tp'].map((id) => {
        const e = document.getElementById(id);
        e.scrollTop = 999; e.scrollLeft = 999;
        return id[0] === 't' ? [e.scrollWidth, e.scrollHeight, e.scrollTop] : [e.scrollWidth, e.scrollLeft];
      })
    JS
    expect(got).to eq([[100, 80, 40], [123, 73], [50, 0], [100, 80, 40]])
  end
  # A layout re-clamps every offset to the range its box has now, as a browser's does: a scroller whose content shrank
  # reads at its new end at once, a textarea whose value got shorter at its top. A box that is only HIDDEN reads 0, as
  # anything with no box does, and keeps its offset for when it is shown again; one taken out of the tree loses it.
  # (Chrome: 50, 0, 0, 300, 0.)
  it 'clamps the offsets again to what a layout leaves' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head><body style="margin:0">
             <div id="s" style="overflow:auto;width:100px;height:100px"><div id="c" style="height:500px"></div></div>
             <textarea id="t" style="font:16px Arial;line-height:20px;height:40px;padding:0;border:0;overflow:hidden">a\nb\nc\nd\ne</textarea>
             <div id="h" style="overflow:auto;width:100px;height:100px"><div style="height:500px"></div></div>
             <div id="r" style="overflow:auto;width:100px;height:100px"><div style="height:500px"></div></div>
             </body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const s = document.getElementById('s'), t = document.getElementById('t'), h = document.getElementById('h'), r = document.getElementById('r');
        s.scrollTop = 300; t.scrollTop = 60; h.scrollTop = 300; r.scrollTop = 300;
        document.getElementById('c').style.height = '150px';
        t.value = 'a';
        h.style.display = 'none'; const hidden = h.scrollTop; h.style.display = '';
        r.remove(); document.body.appendChild(r);
        return [s.scrollTop, t.scrollTop, hidden, h.scrollTop, r.scrollTop];
      })()
    JS
    expect(got).to eq([50, 0, 0, 300, 0])
  end
  # What a `transform` draws a scroller as is no part of its client box or of the range it scrolls: a 100px scroller
  # under `scale(0.5)` still scrolls 300 - 100. (Chrome: 200, 300, 100; the range was 250 against the drawn 50.)
  it 'leaves a transformed scroller its client box and range as laid out' do
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head><body style="margin:0">
             <div id="s" style="overflow:auto;width:100px;height:100px;transform:scale(0.5);transform-origin:0 0">
             <div style="height:300px"></div></div></body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => { const s = document.getElementById('s'); s.scrollTop = 9999; return [s.scrollTop, s.scrollHeight, s.clientHeight]; })()
    JS
    expect(got).to eq([200, 300, 100])
  end

  # What overflows a box with paint containment is clipped to it (CSS Contain 2 §3.5), and no scrollable overflow of a box
  # around it — which an inline box cannot have.
  it 'counts nothing that overflows a box with paint containment' do
    expect_regions(
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="contain:paint;width:50px;height:50px"><div style="width:300px;height:300px"></div></div></div>' =>
        [[100, 100]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="content-visibility:auto;width:50px;height:50px"><div style="width:300px;height:300px"></div></div></div>' =>
        [[100, 100]],
      '<div style="contain:content;width:50px;height:50px"><div style="width:3000px;height:3000px"></div></div>' =>
        [[1024, 768]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><span style="contain:paint"><i style="display:inline-block;width:300px;height:300px"></i></span></div>' =>
        [[300, 305]]
    )
  end

  # …nor is it there to be hit (Chrome and Firefox).
  it 'hits nothing that overflows a box with paint containment' do
    html = %(<!DOCTYPE html><meta charset="utf-8"><body style="margin:0"><div id="p" style="contain:paint;width:50px;height:50px"><div id="c" style="width:300px;height:300px"></div></div></body>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    expect(session.evaluate_script('[[20, 20], [100, 20]].map(([x, y]) => document.elementFromPoint(x, y).id)')).to eq(['c', ''])
  end

  # A transformed box is scrollable overflow where its transform puts it, with what it holds — the box it was laid out as stays
  # in the flow, and what is transformed inside a clip stays in the clip (CSS Overflow 3 §2.2).
  it 'counts a transformed box where its transform puts it' do
    expect_regions(
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="width:50px;height:50px;transform:translate(100px,80px)"></div></div>' =>
        [[150, 130]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="width:50px;height:50px;transform:scale(4)"></div></div>' =>
        [[125, 125]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="width:150px;height:150px;transform:scale(.5)"></div></div>' =>
        [[150, 150]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="transform:translate(50px,20px)"><div style="width:90px;height:150px"></div></div></div>' =>
        [[150, 170]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="overflow:hidden;width:90px;height:50px"><div style="width:400px;height:300px;transform:translate(60px,70px)"></div></div></div>' =>
        [[100, 100]],
      '<div style="width:50px;height:50px;transform:translate(2000px,3000px)"></div>' =>
        [[2050, 3050]],
      '<div style="position:absolute;left:100%;width:50px;height:50px;transform:translate(-100%,0)"></div>' =>
        [[1024, 768]]
    )
  end

  # …wherever the page or the box is scrolled to: what a box holds is as large (Chrome and Firefox).
  it 'counts a transformed box alike however far it is scrolled' do
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <body style="margin:0;height:3000px"><div id="m" style="overflow:auto;width:100px;height:100px;perspective:400px">
      <div style="height:200px;transform:scale(1.5)"></div></div></body>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    sizes = session.evaluate_script(<<~JS)
      [[0, 0], [70, 0], [70, 90], [0, 20]].map(([page, box]) => {
        scrollTo(0, page);
        m.scrollTop = box;
        m.firstElementChild.style.paddingTop = `${page % 7}px`; // (…laid out again where it is scrolled to)
        return [m.scrollWidth, m.scrollHeight];
      })
    JS
    expect(sizes).to eq([[125, 250]] * 4)
  end

  # An absolutely positioned box is scrollable overflow of its containing block, and of no box in between.
  it 'counts an out-of-flow box in its containing block alone' do
    expect_regions(
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="position:absolute;left:200px;width:50px;height:50px"></div></div>' =>
        [[100, 100]],
      '<div class="m" style="overflow:auto;width:100px;height:100px;position:relative"><div class="m" style="overflow:auto;width:50px;height:50px"><div style="position:absolute;left:200px;width:50px;height:50px"></div></div></div>' =>
        [[250, 100], [50, 50]],
      '<div style="overflow:auto;width:100px;height:100px"><div style="position:absolute;left:2000px;width:50px;height:50px"></div></div>' =>
        [[2050, 768]]
    )
  end

  # …and the lines a block wraps in a box of no element, beside its block children, are its content as any others.
  it 'counts the lines beside block children' do
    expect_regions(
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="height:20px"></div><div style="width:50px"><b>aaaaaaaaaaaaaaa</b><p></p></div></div>' =>
        [[144, 100]],
      '<div class="m" style="overflow:auto;width:100px;height:100px;display:flex"><div style="flex:none;width:80px"></div>aaaaaaaaaa</div>' =>
        [[176, 100]],
      '<div class="m" style="overflow:auto;height:30px"><div style="height:5px">a<p style="margin:0">b</p>c</div></div>' =>
        [[1024, 66]]
    )
  end

  # A margin that collapsed through the end of the last child is still in the flow the scroller holds, which its end padding
  # follows — once, where an empty child is what it collapsed through.
  it 'counts a margin that collapsed out of the last child, or of an empty float' do
    expect_regions(
      '<div class="m" style="overflow:auto;height:60px"><div><p>a</p><p>b</p></div></div>' =>
        [[1024, 92]],
      '<div class="m" style="overflow:auto;height:60px;padding:10px"><div><div><p>a</p><p>b</p></div></div></div>' =>
        [[1024, 112]],
      '<div class="m" style="overflow:auto;height:60px"><p>a</p><p>b</p><p></p></div>' =>
        [[1024, 92]],
      '<div class="m" style="overflow:auto;height:60px"><div style="height:50px"></div><div style="float:left;height:0;width:50px;margin-bottom:30px"></div></div>' =>
        [[1024, 80]]
    )
  end

  # …past each box of the flow by the margin it has come to there, whatever one after it takes back.
  it 'counts the margins open after each box in the flow' do
    s = 'class="m" style="overflow:auto;height:20px;width:100px'
    expect_regions(
      %(<div #{s}"><div style="height:50px"></div><div style="margin-bottom:20px"></div><div style="margin-top:-10px"></div></div>) =>
        [[100, 70]],
      %(<div #{s};padding:7px"><div style="height:50px"></div><div style="margin-bottom:20px"></div><div style="margin-top:-10px;height:5px"></div></div>) =>
        [[114, 84]],
      %(<div #{s}"><div style="margin-bottom:20px"><div style="height:50px;margin-bottom:-10px"></div></div></div>) =>
        [[100, 60]],
      %(<div #{s};padding:7px"><div style="height:50px;margin-bottom:-5px"></div></div>) =>
        [[114, 59]],
      %(<div #{s}"><div style="height:20px;margin-bottom:20px"></div><div style="margin:-20px 0 10px"><div style="margin:30px 0 5px"></div></div></div>) =>
        [[100, 40]],
      %(<div #{s};writing-mode:vertical-rl"><div style="width:150px"></div><div style="margin-left:20px"></div><div style="margin-right:-10px"></div></div>) =>
        [[170, 20]]
    )
  end

  # A box of no area is no overflow, wherever it is — but an empty line is a line.
  it 'counts no box of no area' do
    expect_regions(
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="position:relative;left:200px;width:0;height:0"></div></div>' =>
        [[100, 100]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="width:0;height:0;transform:translate(200px,200px)"></div></div>' =>
        [[100, 100]],
      '<div class="m" style="overflow:auto;width:100px;height:100px;position:relative"><div style="position:absolute;top:300px;left:0;right:0"></div></div>' =>
        [[100, 100]],
      '<div class="m" style="height:10px;overflow:auto"><br></div>' =>
        [[1024, 22]],
      '<div class="m" style="overflow:auto;width:100px;height:100px"><div style="position:relative;left:-200px;height:300px;width:50px"></div></div>' =>
        [[100, 300]]
    )
  end

  # …and one wholly past the edge a box scrolls FROM is none in either axis (CSS Overflow 3 §2.2, the unreachable region;
  # Chrome — Firefox makes this page 3022 tall).
  it 'counts no box wholly in the unreachable region' do
    expect_regions('<div style="position:absolute;left:-9999px;top:3000px">a</div>' => [[1024, 768]])
  end

  # …nor one clipped or scaled to no area: a collapsed menu, a `scale(0)` popup.
  it 'counts no box clipped or scaled to no area' do
    expect_regions(
      '<div style="position:absolute;top:900px;width:50px;height:50px;transform:scale(0)"></div>'                                                                     => [[1024, 768]],
      '<div class="m" style="overflow:auto;height:100px;position:relative"><div style="position:absolute;top:900px;width:50px;height:0;overflow:hidden">a</div></div>' => [[1024, 100]],
      '<div class="m" style="overflow:auto;height:100px;position:relative"><div style="position:absolute;top:900px;width:0;height:50px;overflow:hidden">a</div></div>' => [[1024, 100]],
      '<div class="m" style="overflow:auto;height:100px"><div style="height:0;overflow:hidden;margin-top:300px">a</div></div>'                                        => [[1024, 300]]
    )
  end

  # Glyphs taller than their line-height reach past the line, and are scrollable — with no end padding after them.
  it 'counts glyphs taller than their line' do
    expect_regions(
      '<div class="m" style="overflow:auto;line-height:12px;font-size:16px">a</div>' =>
        [[1024, 17]],
      '<div class="m" style="overflow:auto"><p style="margin:0;line-height:10px">a</p></div>' =>
        [[1024, 16]],
      '<div class="m" style="overflow:auto;padding:5px;line-height:10px">a</div>' =>
        [[1024, 21]]
    )
  end

  # An `<svg>`'s graphics are no scrollable overflow, a `<foreignObject>` among them, though they are drawn outside it.
  it 'counts nothing an svg draws' do
    svg = '<svg style="display:block;overflow:visible" width="70" height="100"><rect width="50" height="300"/><foreignObject x="5" y="5" width="50" height="300"><p>x</p></foreignObject></svg>'
    expect_regions(%(<div class="m" style="overflow:auto;width:150px;height:100px">#{svg}</div>) => [[150, 100]])
  end

  # The white space that hangs at a line's end is no overflow: the preserved spaces of a line none wraps too, those the box has no
  # room for (CSS Text 3 §4.1.2), and an ideographic space before a wrap. (Chrome 159 and Firefox 162.)
  it 'leaves the white space that hangs out' do
    box = 'overflow:auto;width:32px;font:16px/24px monospace'
    expect_regions(
      %(<div class="m" style="#{box};white-space:pre-wrap">aaa  </div>)               => [[32, 24]],
      %(<div class="m" style="#{box};white-space:pre-wrap;direction:rtl">aaa  </div>) => [[32, 24]],
      %(<div class="m" style="#{box};white-space:pre-wrap">aaaaa  </div>)             => [[48, 24]],
      %(<div class="m" style="#{box};white-space:pre">aaa  </div>)                    => [[48, 24]],
      %(<div class="m" style="#{box}">ああ　い</div>)                                 => [[32, 48]]
    )
  end

  # …in an inline element too, whatever its line runs along: only the text of `aaaaa` is wider than its box. (Chrome 159 and
  # Firefox 162.)
  it 'leaves the white space that hangs out of an inline element' do
    box = 'overflow:auto;inline-size:32px;block-size:48px;font:16px/24px monospace;white-space:pre-wrap'
    expect_regions(
      %(<div class="m" style="#{box}"><i>aaa      </i></div>)                                        => [[32, 48]],
      %(<div class="m" style="#{box}"><u>aa<i>   </i>   </u></div>)                                   => [[32, 48]],
      %(<div class="m" style="#{box}"><i>aaa      </i>b</div>)                                       => [[32, 48]],
      %(<div class="m" style="#{box}"><i>aaaaa    </i></div>)                                        => [[48, 48]],
      %(<div class="m" style="#{box}"><i style="padding-right:5px">aa      </i></div>)               => [[32, 48]],
      %(<div class="m" style="#{box}"><i style="margin-right:-20px">aaa      </i></div>)             => [[32, 48]],
      %(<div class="m" style="#{box};direction:rtl"><i>aaa      </i></div>)                          => [[32, 48]],
      %(<div class="m" style="#{box};text-align:center"><i>aaa      </i></div>)                      => [[32, 48]],
      %(<div class="m" style="#{box};writing-mode:vertical-rl"><i>aaa      </i></div>)               => [[48, 32]],
      %(<div class="m" style="#{box};writing-mode:sideways-lr"><i>aaa      </i></div>)               => [[48, 32]],
      %(<div class="m" style="#{box};writing-mode:sideways-lr;direction:rtl"><i>aaa      </i></div>) => [[48, 32]]
    )
  end

  # …and with a collapsible space after it, or before it: all of it where it does not fit, and none where it does, which the line is
  # then aligned with. (Chrome 159 and Firefox 162.)
  it 'leaves out the white space that hangs beside a collapsible space' do
    box  = ->(css) { "overflow:auto;width:60px;height:48px;font:16px/24px 'Liberation Mono';#{css}" }
    kept = ->(text) { %(<i style="white-space:pre-wrap">#{text}</i>) }
    expect_regions(
      %(<div class="m" style="#{box.('')}">#{kept.('ab           ')} cd</div>)            => [[60, 48]],
      %(<div class="m" style="#{box.('')}">ab #{kept.('            ')} cd</div>)          => [[60, 48]],
      %(<div class="m" style="#{box.('')}">a <b>　　　</b> cd</div>)                       => [[67, 48]],
      %(<div class="m" style="#{box.('')}">a　　　 cd</div>)                              => [[60, 48]],
      %(<div class="m" style="#{box.('width:20px;direction:rtl')}">　　 y</div>)          => [[32, 48]],
      %(<div class="m" style="#{box.('width:20px;direction:rtl')}">a　　 y</div>)         => [[20, 48]],
      %(<div class="m" style="#{box.('')}">#{kept.('ab  ')} #{kept.('           ')} cd</div>) => [[60, 48]]
    )
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><div style=\"#{box.('width:44px;text-align:center')}\">#{kept.('ab ')} <b>cd</b></div>"]] })
    session.visit '/'
    left = session.evaluate_script("document.querySelector('i').getBoundingClientRect().left - document.querySelector('div').getBoundingClientRect().left")
    expect(left).to be_within(0.1).of((44 - (3 * 9.6)) / 2)
  end

  # What a `<foreignObject>` holds is measured where its `<svg>` was laid out: in a sticky box, whose sticking is of how far its
  # scroller scrolls, the two asked for each other without end.
  it 'measures a foreignObject in a sticky box' do
    svg = '<svg width="100" height="100" style="display:block"><foreignObject width="50" height="50"><p>x</p></foreignObject></svg>'
    expect_regions(%(<div class="m" style="overflow:auto;width:200px;height:200px"><div style="position:sticky;top:0">#{svg}</div><div style="height:400px"></div></div>) => [[200, 500]])
  end

  # The columns of a multi-column box are 50px wide, 4px apart, however little of the last text fills.
  it 'takes the columns of a multi-column box in whole' do
    style = 'overflow:auto;width:104px;height:44px;columns:2;column-gap:4px;column-fill:auto'
    tall  = '<div style="height:220px;width:10px"></div>'
    expect_regions(
      %(<div class="m" style="#{style}">#{tall}</div>)                                                            => [[266, 44]],
      %(<div class="m" style="#{style};padding:0 10px">#{tall}</div>)                                             => [[286, 44]],
      %(<div class="m" style="#{style};direction:rtl">#{tall}</div>)                                              => [[266, 44]],
      %(<div class="m" style="#{style};width:44px;height:104px;writing-mode:vertical-rl"><div style="width:220px;height:10px"></div></div>) => [[44, 266]]
    )
  end

  # A sticky box holds for as long as its scroller has content to scroll, whatever that content is — bare text, a transformed
  # box, an absolute one in a child — its own transform among it. (Chrome and Firefox: where `#s` is with the scroller at its
  # end.)
  it 'holds a sticky box for all its scroller scrolls' do
    sticky = '<div id="s" style="position:sticky;top:0;height:20px"></div>'
    {
      "#{sticky}a<br>b<br>c<br>d"                                                                                           => 0,
      "#{sticky}<div style='transform:translateY(100px);height:30px'></div>"                                                => 0,
      "#{sticky}<div style='position:relative'><div style='position:absolute;top:50px;height:100px;width:9px'></div></div>" => 0,
      '<div id="s" style="position:sticky;top:0;height:50px"></div>a'                                                       => -10,
      '<div id="s" style="position:sticky;top:130px;height:20px;transform:scale(1.3)"></div>'                               => 17
    }.each do |body, y|
      html = %(<!DOCTYPE html><meta charset="utf-8"><body style="margin:0"><div id="o" style="overflow:auto;height:40px;font:16px/20px monospace">#{body}</div></body>)
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
      session.visit '/'
      expect(session.evaluate_script('(o.scrollTop = 1000, s.getBoundingClientRect().y)')).to be_within(0.05).of(y), body
    end
  end

  # What reaches out of a box with layout containment is ink overflow (css-contain-2 §3.3: "must be treated as ink overflow"),
  # which nothing round it scrolls to, though the box itself does — and the box counts whole where it is, as wide as it is
  # (Chrome 159, Firefox 162).
  it 'counts nothing that reaches out of a box with layout containment' do
    around = ->(style, inner) { %(<div class="m" style="overflow:auto;width:100px;height:100px"><div class="m" style="width:50px;height:50px;#{style}">#{inner}</div></div>) }
    big    = '<div style="width:300px;height:300px"></div>'
    expect_regions(
      around.('', big)                                             => [[300, 300], [300, 300]],
      around.('contain:layout', big)                               => [[100, 100], [300, 300]],
      around.('contain:content', big)                              => [[100, 100], [300, 300]],
      around.('contain:size', big)                                 => [[300, 300], [300, 300]],
      around.('contain:layout;height:300px', big)                  => [[100, 300], [300, 300]],
      around.('contain:layout;position:relative;top:180px', big)   => [[100, 230], [300, 300]]
    )
  end

  it 'counts nothing that reaches out of a cell, or of the root, with layout containment' do
    regions = ->(html, script) {
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html>#{html}"]] })
      session.visit '/'
      session.evaluate_script(script)
    }
    cell = '<body style="margin:0"><div id=o style="overflow:auto;width:200px;height:100px"><table style="border-spacing:0"><td style="contain:layout;padding:0;width:50px;height:50px"><div style="height:20px"><div style="width:400px;height:400px"></div></div></table></div>'
    expect(regions.(cell, '[o.scrollWidth, o.scrollHeight]')).to eq([400, 100])
    row = '<table style="border-spacing:0;font:16px/20px sans-serif"><tr style="vertical-align:baseline"><td style="padding:30px 0 0;%s">a<br>b<td style="padding:0"><div id=o>x</div>'
    expect(%w[contain:none contain:layout content-visibility:auto].map {|style| regions.(format(row, style), 'o.getBoundingClientRect().top - o.closest("table").getBoundingClientRect().top').round }).to eq([30, 55, 30])
    root = '<html style="contain:layout;height:50px"><body style="margin:0"><div style="height:3000px">'
    expect(regions.(root, '[document.documentElement.scrollHeight === innerHeight, (scrollTo(0, 100), scrollY)]')).to eq([true, 0])
  end
end
