# frozen_string_literal: true
# Native layout — INLINE ATOMICS. An atomic inline is a single box on a line. Native lays out an
# `inline-block`, an `inline-flex` / `inline-grid` / `inline-table` (its own container, at that container's own
# shrink-to-fit) and every INLINE REPLACED element — an `<img>` / `<svg>` / `<canvas>`, a form control, a list
# box whose rows it stacks inside the control's box — and drops it onto its line at its baseline or a baseline
# SHIFT: the margin-box width is its advance, its ascent (+ descent) grow the line box. Each shape is held to
# its golden, and where a rule is shared with no instrument but Chrome, to Chrome's figure beside it.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'

RSpec.describe 'native layout inline-atomic' do
  def page(body)
    # The charset is declared: served without one, a fixture's UTF-8 bytes decode as windows-1252 and the
    # example tests mojibake instead of what it reads as (this file's `\u65E5\u672C\u8A9E` fixture was really
    # testing an em dash, and passed for the wrong reason).
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layout(body) = expect_layout_golden(body)

  # …and the page-visible x of one element, for the cases where the golden is not the whole question: it holds a
  # shape to the answer it was recorded with, right or wrong, so the Chrome-measured number is pinned beside it.
  def rendered_x(body, selector)
    rendered_rect(body, selector)['x']
  end

  def rendered_width(body, selector)
    rendered_rect(body, selector)['width']
  end

  def rendered_rect(body, selector)
    session = simulated_session(page(body))
    session.visit '/'
    session.evaluate_script(%(JSON.parse(JSON.stringify(document.querySelector('#{selector}').getBoundingClientRect()))))
  end

  it 'matches an inline svg between words on one line' do
    expect_layout('<div style="width:300px">ab <svg width="20" height="16"></svg> cd</div>')
  end
  it 'matches an inline svg TALLER than the text (grows the line box)' do
    expect_layout('<div style="width:300px;font-size:12px">x <svg width="30" height="40"></svg> y</div>')
  end
  it 'matches an inline svg SHORTER than the text (line box unchanged)' do
    expect_layout('<div style="width:300px;font-size:20px">x <svg width="8" height="6"></svg> y</div>')
  end
  it 'matches an img that forces a line wrap' do
    expect_layout('<div style="width:70px">aa <img width="40" height="10"> bb cc</div>')
  end
  it 'matches an inline svg with horizontal margins (advance includes them)' do
    expect_layout('<div style="width:300px">a <svg width="20" height="20" style="margin:0 8px"></svg> b</div>')
  end
  it 'matches two icons and text on a line' do
    expect_layout('<div style="width:300px">go <svg width="16" height="16"></svg> <img width="16" height="16"> now</div>')
  end
  it 'matches an icon at the very start of the block' do
    expect_layout('<div style="width:300px"><svg width="24" height="24"></svg> label</div>')
  end
  it 'matches an explicitly display:inline svg control-shaped box among words' do
    expect_layout('<div style="width:400px">name <svg width="90" height="22"></svg> ok</div>')
  end
  it 'matches an icon glued to a word (no space between)' do
    expect_layout('<div style="width:300px">price<svg width="12" height="12"></svg></div>')
  end

  # An atomic is a break opportunity on BOTH sides even with NO whitespace: a glued atomic/word that overflows
  # must still wrap (regression guards for review Finding 1).
  it 'matches a glued atomic AFTER a word that overflows (breaks before the atomic)' do
    expect_layout('<div style="width:60px">aaaaaaaa<svg width="40" height="10"></svg></div>')
  end
  it 'matches a glued word AFTER an atomic that overflows (breaks before the word)' do
    expect_layout('<div style="width:60px"><svg width="40" height="10"></svg>aaaaaaaa</div>')
  end
  it 'matches an atomic between two glued words that overflow' do
    expect_layout('<div style="width:90px">aaaa<img width="40" height="10">bbbbbbbb</div>')
  end
  # An atomic's margin-top rides its ASCENT, not its descent (regression guard for review Finding 2).
  it 'matches an atomic with a large margin-top on a tall-line block' do
    expect_layout('<div style="width:300px;font:16px/40px monospace">x<svg width="6" height="6" style="margin-top:20px"></svg> y</div>')
  end
  it 'matches an atomic with a small margin-top among normal text' do
    expect_layout('<div style="width:300px;font-size:16px">x<img width="1" height="1" style="margin-top:5px"> y</div>')
  end
  it 'matches an atomic with an asymmetric top/bottom margin' do
    expect_layout('<div style="width:300px;font-size:14px">a <svg width="10" height="10" style="margin:9px 0 3px"></svg> b</div>')
  end

  # INLINE-BLOCK / INLINE-FLEX atomics: a box on the line whose content is a formatting context of its own —
  # only its advance and baseline reach the line, exactly like an inline replaced atomic's.
  it 'matches an empty inline-block box among words' do
    expect_layout('<div style="width:300px">x <span style="display:inline-block;width:20px;height:20px"></span> y</div>')
  end
  it 'matches an inline-block with TEXT content (its own baseline)' do
    expect_layout('<div style="width:300px;font-size:16px">go <span style="display:inline-block">tag</span> now</div>')
  end
  it 'matches an inline-block TALLER than the text (grows the line)' do
    expect_layout('<div style="width:300px;font-size:12px">a <span style="display:inline-block;width:20px;height:40px"></span> b</div>')
  end
  it 'matches an inline-block with margins and padding' do
    expect_layout('<div style="width:300px">a <span style="display:inline-block;width:20px;height:16px;margin:0 6px;padding:2px"></span> b</div>')
  end
  it 'matches an inline-block form control in text (default inline-block)' do
    expect_layout('<div style="width:400px">name <input type="text" style="width:90px;height:22px"> ok</div>')
  end
  it 'matches an inline-flex box among words' do
    expect_layout('<div style="width:300px">x <span style="display:inline-flex;width:24px;height:18px"></span> y</div>')
  end
  it 'matches an inline-block that forces a wrap' do
    expect_layout('<div style="width:80px">aaaa <span style="display:inline-block;width:50px;height:10px"></span> bbbb</div>')
  end
  it 'matches an inline-block glued to a word that overflows' do
    expect_layout('<div style="width:70px">aaaaaaaa<span style="display:inline-block;width:40px;height:10px"></span></div>')
  end

  # A `vertical-align` that only shifts the atomic's ASCENT within the line (baseline shift — super / sub /
  # length / %, or middle / text-top / text-bottom against the parent's font box) is carried on the atomic's
  # run, and the Rust line layout grows the line box around it. `top` / `bottom` are
  # the other family — they align to the LINE box itself, whose height is not known until it closes — and are
  # resolved at the close instead; see the examples below them.
  it 'matches a super-aligned atomic (baseline shift raises it and grows the line)' do
    expect_layout('<div style="width:300px">x <svg width="10" height="10" style="vertical-align:super"></svg> y</div>')
  end
  it 'matches a super-aligned inline-block atomic' do
    expect_layout('<div style="width:300px">x <span style="display:inline-block;width:10px;height:10px;vertical-align:super"></span> y</div>')
  end
  it 'matches a sub-aligned inline-block atomic (baseline shift down)' do
    expect_layout('<div style="width:300px">x <span style="display:inline-block;width:10px;height:14px;vertical-align:sub"></span> y</div>')
  end
  it 'matches a middle-aligned atomic (centred half an x-height above the baseline)' do
    expect_layout('<div style="width:300px;font-size:16px">text <span style="display:inline-block;width:12px;height:24px;vertical-align:middle"></span> more</div>')
  end
  it 'matches a text-top-aligned atomic (top on the parent ascent)' do
    expect_layout('<div style="width:300px">text <span style="display:inline-block;width:12px;height:12px;vertical-align:text-top"></span> more</div>')
  end
  it 'matches a text-bottom-aligned atomic (bottom on the parent descent)' do
    expect_layout('<div style="width:300px">text <span style="display:inline-block;width:12px;height:12px;vertical-align:text-bottom"></span> more</div>')
  end
  it 'matches a length-shifted atomic' do
    expect_layout('<div style="width:300px">text <span style="display:inline-block;width:12px;height:12px;vertical-align:5px"></span> more</div>')
  end
  it 'matches a middle-aligned svg icon in a text line' do
    expect_layout('<div style="width:300px">label <svg viewBox="0 0 16 16" style="height:16px;vertical-align:middle"><path d="M0 0h16v16z"/></svg> here</div>')
  end
  # `top` / `bottom` are the other family: they hang from the LINE BOX, which does not know its own height
  # until every run on it is placed, so such a box gives the line no ascent and no descent — only a height it
  # has to reach — and is placed at the close. The rule is not "how
  # tall" but WHICH EDGE MOVES: the line grows away from whichever family asked for the most room.
  #
  # Every example here carries baseline-aligned boxes beside the subject, and that is not decoration: a `top`
  # box sits at the line's top whatever the line's ascent is, so its own geometry is right even when the
  # ascent is wrong. Only something baseline-aligned on the same line can see the difference, and a text run
  # is not a compared box. Measured on the `valine` sweep with an ascent-only bug injected into the grow rule:
  # 536 mismatches with the marker boxes, 80 without.
  #
  # …but NOT this file's 60px `MARKER`, and that distinction is the whole reason these markers are declared
  # here. A marker taller than the subject makes the line taller than anything the subject could ask for, so
  # `line_outer_min` never exceeds the line and the grow rule is never ENTERED — the examples then pin only
  # the placement, and the family rule below has no test at all. (Measured: with the 60px marker, an
  # ascent-only bug in the grow rule leaves every native-layout example green.)
  # These are sized to LOSE to the subject, which is what puts the line's height in its hands.
  VA_MARKS = '<span style="display:inline-block;width:3px;height:6px"></span>' \
             '<span style="display:inline-block;width:4px;height:14px"></span>'
  VA_TOP = ->(h) { %(<span style="display:inline-block;width:10px;height:#{h}px;vertical-align:top"></span>) }
  VA_BOT = ->(h) { %(<span style="display:inline-block;width:10px;height:#{h}px;vertical-align:bottom"></span>) }

  it 'places a top-aligned atomic against the line box' do
    expect_layout(%(<div style="width:300px">x #{VA_MARKS}#{VA_TOP.call(30)} y</div>))
  end
  it 'places a bottom-aligned atomic against the line box' do
    expect_layout(%(<div style="width:300px">x #{VA_MARKS}#{VA_BOT.call(30)} y</div>))
  end
  it 'grows the line away from whichever of the two families asks for the most room' do
    # A 40px `top` beside a 30px `bottom` keeps the baseline where it was and takes the line to 40; the same
    # pair the other way round moves the ASCENT instead, and the 6px marker drops from 8 to 30. Both arms of
    # that `if`, and the tie between them.
    [[40, 30], [30, 40], [40, 40]].each do |a, b|
      expect_layout(%(<div style="width:300px">x #{VA_MARKS}#{VA_TOP.call(a)}#{VA_BOT.call(b)} y</div>))
    end
    # …and a line-relative box SHORTER than the line asks for nothing at all: the grow is not entered, which
    # is the case the 60px marker turns every other example into.
    expect_layout(%(<div style="width:300px;line-height:50px">x #{VA_MARKS}#{VA_TOP.call(8)}#{VA_BOT.call(6)} y</div>))
  end
  # An atomic that is OUT OF FLOW is no atomic at all: it takes no room on the line, and what the line gives it
  # is its STATIC POSITION — the marker the run stream carries, settled where the flow had reached (see the
  # block spec's `a static position taken off a line`). Nested inlines included.
  it 'lays out an absolutely-positioned atomic nested in a span as an out-of-flow box' do
    expect_layout('<div style="position:relative;width:300px">x <b>hi <span style="display:inline-block;position:absolute;width:10px;height:10px"></span></b> y</div>')
  end

  # ── Atomic inlines laid out natively ──────────────────────────────────────────────────────────────────
  # An atomic native lays out itself: its subtree is a child record of the text block, sized shrink-to-fit (its
  # intrinsic widths clamped to the block's content width; a declared width wins) or — a REPLACED one — from the
  # intrinsic size on its record, laid out at that width, and dropped onto its line from its own last baseline
  # (its bottom margin edge when it has no line, or scrolls; a text-drawing control's font baseline).
  describe 'native atomic inlines' do
    it 'sizes an inline-block shrink-to-fit and hangs it from its last baseline' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block">inline block text</span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;font-size:32px">big</span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div>line one</div><div>line two</div></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;width:40px">a b c d e f</span> after</div>')
      expect_layout('<div style="width:400px"><span style="display:inline-block"><span style="display:inline-block;width:10px;height:10px"></span> nested</span> x</div>')
    end
    it 'uses the bottom margin edge for an inline-block with no line, or one that scrolls, and for an image' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block;width:80px;height:10px"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;overflow:hidden;height:8px">clipped</span> after</div>')
      expect_layout('<div style="width:400px">text <img> after</div>')
      expect_layout('<div style="width:400px">text <img style="width:30px;margin:4px"> after <img style="height:40px"></div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"></span> empty</div>')
    end
    it 'counts edges and margins on the line, wraps around atomics, and places them on their lines' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block;padding:5px;border:2px solid;margin:3px 7px">padded</span> after</div>')
      expect_layout('<div style="width:100px">aaaa aaaa <span style="display:inline-block;width:50px;height:10px"></span> bbbb <span style="display:inline-block;width:50px;height:10px"></span></div>')
      expect_layout('<div style="width:400px;line-height:30px">tall <span style="display:inline-block;height:50px;width:10px"></span> line</div>')
      expect_layout('<div style="width:400px">text <b><span style="display:inline-block;width:10px;height:10px"></span> in bold</b> x</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;position:relative;top:3px;left:4px;width:10px;height:10px"></span> x</div>')
      expect_layout('<div style="width:400px;white-space:nowrap">no wrap <span style="display:inline-block;width:80px;height:10px"></span> here at all in this long line of text that keeps going</div>')
      expect_layout(%(<div style="width:400px;white-space:pre">pre <span style="display:inline-block;width:80px;height:10px"></span>\nnext</div>))
    end
    # A `position: relative` INLINE offsets its whole fragment at paint time (§9.4.3), the atomic inlines on its
    # lines included — and the inline boxes themselves have no records, so the atomic's own box is where that
    # shift lands. Nested relative inlines add per axis, and so does the atomic's own offset.
    it 'offsets an atomic by the position:relative of the inlines above it' do
      ib = 'display:inline-block;width:20px;height:20px'
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px;top:7px"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;top:7px"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px;top:7px">t <span style="#{ib}"></span> u</span> v</div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px"><b style="position:relative;top:4px"><span style="#{ib}"></span></b></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px;top:7px"><img style="width:20px;height:20px"></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:-10px;top:-4px"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;right:10px;bottom:4px"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;left:10%;top:10%"><span style="#{ib};position:relative;top:5px"></span></span></div>))
      # A fragment that WRAPS carries its offset onto both lines.
      expect_layout(%(<div style="width:120px">aaa bbb ccc <span style="position:relative;left:8px;top:3px"><span style="#{ib}"></span> ddd eee <span style="#{ib}"></span></span> fff</div>))
      # An atomic's OWN inline formatting context is a different fragment: the outer offset reaches it once,
      # through the atomic it sits in, never twice.
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;top:10%"><span style="display:inline-block;width:60px">x <span style="position:relative;top:10%"><span style="#{ib}"></span></span></span></span></div>))
      # …one aligned against the parent's font box takes the offset the same way
      expect_layout(%(<div style="width:200px">a <span style="position:relative;left:30px;top:7px"><span style="#{ib};vertical-align:middle"></span></span></div>))
    end
    # A PERCENTAGE inset resolves against the containing block of the fragment — both axes, which needs the pair
    # `placeInlineBox` stamps on a fragmented inline (it has no box of its own to read one off). An auto-height
    # block gives no vertical basis, so a `%` there is 0 (Chrome).
    it 'resolves a percentage offset on the inline above it, on both axes' do
      ib = 'display:inline-block;width:20px;height:20px'
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;top:10%"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;bottom:10%"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;left:10%"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;height:200px"><div style="height:50%">a <span style="position:relative;top:10%"><span style="#{ib}"></span></span></div></div>))
      expect_layout(%(<table style="width:200px"><tr><td style="height:60px">a <span style="position:relative;top:10%;left:10%"><span style="#{ib}"></span></span></td></tr></table>))
      expect_layout(%(<div style="width:200px">a <span style="position:relative;top:50%"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;min-height:80px">a <span style="position:relative;top:50%"><span style="#{ib}"></span></span></div>))
      expect_layout(%(<div style="width:200px;height:100px">a <span style="position:relative;top:10%"><span style="position:relative;top:10%"><span style="#{ib}"></span></span></span></div>))
    end
    it 'keeps the box at its min/max and box-sizing; overflowing content grows neither the box nor the line' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block;box-sizing:border-box;width:50px;padding:10px">bb</span> x</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;min-width:150px;max-height:5px"><div style="height:30px"></div></span> x</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div style="height:30px;margin-bottom:-10px"></div></span> x</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;width:40px"><div style="width:100px;height:10px"></div></span> x</div>')
    end
    it 'measures a text block holding atomics for a grid track / flex item, and hangs a baseline through one' do
      expect_layout('<div style="display:grid;grid-template-columns:max-content auto;width:400px"><div>a <span style="display:inline-block">ib text</span> b</div><div>x</div></div>')
      expect_layout('<div style="display:flex;width:400px"><div style="flex:1">text <span style="display:inline-block;width:80px;height:10px"></span> after</div><div>b</div></div>')
      expect_layout('<div style="display:flex;align-items:baseline;width:400px"><div>text <span style="display:inline-block;width:10px;height:30px"></span></div><div style="font-size:32px">BIG</div></div>')
    end
    it 'aligns its lines: center / right / end / rtl move the atomics, an overflowing line hangs off the start edge' do
      ib = 'display:inline-block;width:30px;height:10px'
      %w[center right end].each do |align|
        expect_layout(%(<div style="width:400px;text-align:#{align}">text <span style="#{ib}"></span> after</div>))
        expect_layout(%(<div style="width:100px;text-align:#{align}">aaaa bbbb <span style="#{ib}"></span> cccc dddd <span style="#{ib}"></span><br>x <span style="#{ib}"></span></div>))
        expect_layout(%(<div style="width:60px;text-align:#{align}">a <span style="display:inline-block;width:80px;height:10px"></span> b</div>))
      end
      ['', 'text-align:left', 'text-align:center', 'text-align:end'].each do |align|
        expect_layout(%(<div style="width:400px;direction:rtl;#{align}">text <span style="#{ib}"></span> after</div>))
        expect_layout(%(<div style="width:60px;direction:rtl;#{align}">a <span style="display:inline-block;width:80px;height:10px"></span> b</div>))
      end
      expect_layout(%(<div style="width:100px;text-align:center;white-space:pre-wrap">aaaa <span style="#{ib}"></span>   cccc dddd\n<span style="#{ib}"></span>   </div>))
    end
    # On a `justify` line native holds the GAPS — each space's origin on the line — and spreads a wrapped line's
    # free space over the ones before its content ends, so an atomic on such a line is laid out like any other.
    it 'lays out an atomic on a justified line' do
      expect_layout('<div style="width:100px;text-align:justify">aaa bbb ccc <span style="display:inline-block;width:30px;height:10px"></span> ddd eee fff ggg hhh iii jjj kkk lll</div>')
      expect_layout('<div style="width:200px;text-align:justify;direction:rtl">aaa bbb ccc <span style="display:inline-block;width:30px;height:10px"></span> ddd eee fff ggg hhh</div>')
      expect_layout('<div style="width:120px;text-align:justify;white-space:pre-wrap;font:16px monospace">aa bb <span style="display:inline-block;width:20px;height:8px"></span> cc dd ee</div>')
      expect_layout('<div style="width:160px;text-align:justify;text-indent:20px">aaa bbb ccc <span style="display:inline-block;width:30px;height:10px"></span> ddd eee fff ggg</div>')
      # …the LAST line and one a `<br>` ends keep their natural spacing (§7.1), which is the same arithmetic
      expect_layout('<div style="width:200px;text-align:justify">aaa <span style="display:inline-block;width:30px;height:10px"></span> bbb<br>ccc</div>')
      # …and the gap SOURCES that are not an ordinary space, each crossed with the box that measures them: a
      # NO-BREAK SPACE is a gap (§8.1, Chrome widens it) though it breaks nothing, and the separators a
      # non-wrapping run ENDS in are held back until something follows them on the line.
      ib = '<span style="display:inline-block;width:20px;height:8px"></span>'
      [%(xx aa&nbsp;bb #{ib} yy cc dd ee ff gg hh ii jj kk ll mm nn oo pp),
       %(xx aa&nbsp;&nbsp;bb #{ib} yy cc dd ee ff gg hh ii jj kk ll mm nn),
       %(xx aa <span style="white-space:nowrap">bb&nbsp;cc</span> #{ib} yy dd ee ff gg hh ii),
       %(xx #{ib} yy <span style="white-space:pre">aa bb </span> cccccccccccccccc zz ff gg hh ii jj kk ll),
       %(xx #{ib} yy <span style="white-space:pre">aa	bb	</span> cccccccccccccccc zz ff gg hh ii jj)].each do |content|
        expect_layout(%(<div style="width:180px;text-align:justify">#{content}</div>))
      end
    end
    # …and WHICH SPACES are gaps at all is a question about what the space IS, not about what it measures.
    # Native asked the WIDTH at every one of them — eight readers across five sites — and a zero-advance
    # pending space is normally the break OPPORTUNITY a
    # `pre` (or `nowrap`) run leaves behind, and no separator — so a real space whose advance cancelled to
    # zero fell through the same door: it took every gap on the line with it, broke one line in two, and kept a
    # preserved run alive past the space that ends it. What decides it now is "a collapsible space was PLACED",
    # whatever it measured.
    # (The first fix converted four of the eight. A diff cannot show "applied everywhere" — the count is here
    # so the next reader can check it against the code rather than against the change that last touched it.)
    #
    # Asserted as a RELATION to the text's own advance rather than against a pixel figure, because the shape
    # is 16px monospace and a bare number is a font metric in disguise — the face CI resolves is not the one
    # measured here. What the rule says is: a separator takes a share of the free space and an opportunity
    # does not. (Chrome at a 9.6px advance: 25.266 and 19.203.)
    it 'gives a share to a separator whose advance cancels to zero, and none to a zero-width opportunity' do
      atom = '<span id="t" style="display:inline-block;width:10px;height:8px"></span>'
      line = ->(lead, style) { %(<div style="width:200px;text-align:justify;font:16px monospace;#{style}">aa#{lead}#{atom} bb cc dd eeee ffff gggg hhhh iiii jjjj</div>) }
      # `aa` is the whole of the line before the atomic in every shape below, so its width is where the atomic
      # would sit with no share at all — and for the `&#8203;` shape that also asserts the resolved face gives
      # U+200B no advance, which is a font-table fact riding along rather than a layout one.
      unshifted = rendered_width('<span id="t" style="font:16px monospace">aa</span>', '#t')

      cancelled = line.call(' ', 'word-spacing:-9.6px')
      expect_layout(cancelled)
      expect(rendered_x(cancelled, '#t')).to be > unshifted + 1
      # …a knife edge on the advance, not a range: either side of it is an ordinary separator.
      ['word-spacing:-9.59px', 'word-spacing:-9.61px'].each {|style| expect_layout(line.call(' ', style)) }

      # …while a zero-width OPPORTUNITY is no separator however the line is justified: the atomic sits exactly
      # where the text leaves it. (These two reach neither `sep` producer — U+200B queues no pending space and
      # `<wbr>` only rewrites one — so they pin the boundary rather than the bit.)
      ['&#8203;', '<wbr>'].each do |opp|
        body = line.call(opp, '')
        expect_layout(body)
        expect(rendered_x(body, '#t')).to be_within(0.01).of(unshifted)
      end
    end
    # …and a gap that sits EXACTLY at the line's END is either cut as hanging or kept and widened, which is a
    # whole gap's share of the free space — which must not be decided on the last bit of two sums accumulated
    # in different orders. That is the coincidence `LINE_FIT_EPS` is for, applied to this comparison too. The
    # first shape lands on it: a `white-space: pre` run's SINGLE trailing space, then a collapsible one, then
    # the atomic, at a width where native's following gap came out 125.59999999999998 against an end of 125.6 —
    # its atomic at 133.12 where Chrome says 140.
    #
    # **A golden cannot police the tolerance itself**: it holds whatever the tolerance answered when it was
    # recorded. So each shape carries CHROME's number too, which is the only instrument
    # that would catch one wide enough to swallow a real gap. (A gap's origin is its space's START, so the
    # least separation between a non-hanging gap and the line's end is that space's own advance — 9.6px here.
    # There is ten orders of magnitude between that and the tolerance, and no layout can close it.)
    it 'gives a gap that ends the line no share of the free space' do
      line = ->(pre) { %(<div style="width:160px;text-align:justify;font:16px monospace">aaa <span style="white-space:pre">#{pre}</span> <span id="t" style="display:inline-block;width:20px;height:8px"></span> ddd eee fff ggg hhh iii jjj</div>) }
      # 140 is not a font figure but a structural one — 160 − 20, the atomic flush at the content edge,
      # because it ENDS the line. That holds for any monospace advance in (9.33, 12.72]; outside it " ddd"
      # joins the line and the answer is something else, so `be_within` rather than an exact float and this
      # note rather than a bare number.
      {'bb cc ' => 140, 'bb cc  ' => 140, 'bb cc' => 100.203125}.each do |pre, chrome|
        expect_layout(line.call(pre))
        expect(rendered_x(line.call(pre), '#t')).to be_within(0.05).of(chrome)
      end
    end
    # …and how far a box on such a line moves is a question about ORDER — how many widened gaps PRECEDE it —
    # and not about COORDINATES. Two declarations carry a box across a gap boundary without changing which gaps
    # come before it, and a coordinate comparison bought each a whole extra increment: its own negative
    # horizontal margin and its §9.4.3 `position: relative` offset. At the other end, an atomic that OPENS the
    # line with a negative margin counted the gap AFTER it. Gaps are counted at placement instead.
    #
    # Asserted as the DELTA from the no-offset twin, which is what Chrome pins — our text advances put the
    # unshifted box at 88.160 against Chrome's 88.453.
    it 'moves an atomic on a justified line by the gaps before it, not by where its box sits' do
      at = ->(decl, align = 'justify') {
        body = %(<div style="width:181px;text-align:#{align}">aaa bbb ccc ) +
               %(<span id="t" style="display:inline-block;width:10px;height:6px;#{decl}"></span> ddd eee fff ggg hhh iii</div>)
        expect_layout(body)
        session = simulated_session(page(body))
        session.visit '/'
        session.evaluate_script(%(document.getElementById('t').getBoundingClientRect().x))
      }
      base = at.call('')
      # …and the line really IS justified: the `text-align: left` twin puts the same box 9.55px to the left
      # (Chrome 78.609 against 88.453). Without this the example passes having tested nothing the day the text
      # stops wrapping.
      expect(at.call('', 'left')).to be < base - 5
      # A `position: relative` offset moves the box and nothing else, so its delta IS the offset (Chrome
      # 88.453 -> 93.453 for `left: 5px`). A MARGIN also changes the line's free space, so its delta is the
      # margin plus what the redistribution gives back — those three figures are Chrome's too (92.453 /
      # 85.453 / 76.453), and ours match them exactly. The 0.1px row is OURS: Chrome quantises a sub-pixel
      # offset to 1/64px and reports +0.09375, so what it pins is only that a sub-gap offset buys no gap.
      {'position:relative;left:0.1px'        =>   0.1,
       'position:relative;left:5px'          =>   5,
       'position:relative;left:40px'         =>  40,
       'position:relative;left:-5px'         =>  -5,
       'margin-left:8px'                     =>   4,
       'margin-left:-6px'                    =>  -3,
       'padding-left:12px;margin-left:-12px' => -12}.each do |decl, delta|
        expect(at.call(decl)).to be_within(0.001).of(base + delta), decl
      end
      # …and one that OPENS the line, where native counted the gap that follows it instead (Chrome -12).
      opener = %(<div style="width:181px;text-align:justify"><span id="t" style="display:inline-block;) +
               %(margin-left:-12px;width:10px;height:6px"></span> aaa bbb ccc ddd eee fff ggg hhh iii</div>)
      expect_layout(opener)
      session = simulated_session(page(opener))
      session.visit '/'
      expect(session.evaluate_script(%(document.getElementById('t').getBoundingClientRect().x))).to be_within(0.001).of(-12)
    end

    it 'places an atomic on a line shortened by a float' do
      expect_layout('<div style="overflow:hidden;width:400px"><div style="float:left;width:120px;height:60px"></div><div>text <span style="display:inline-block;width:30px;height:10px"></span> after</div></div>')
      expect_layout('<div style="overflow:hidden;width:400px"><div style="float:left;width:120px;height:60px"></div><div style="text-align:center">text <img style="width:30px;height:10px"> after</div></div>')
      expect_layout('<div style="overflow:hidden;width:400px"><div style="float:right;width:120px;height:60px"></div><div style="text-align:right">text <span style="display:inline-block;width:30px;height:10px"></span> after</div></div>')
      expect_layout('<div style="overflow:hidden;width:200px"><div style="float:left;width:120px;height:30px"></div><div>aaaa bbbb cccc <span style="display:inline-block;width:30px;height:10px"></span> dddd eeee ffff gggg hhhh iiii <span style="display:inline-block;width:30px;height:10px"></span></div></div>')
    end
    # A block holding block children AND inline content wraps each run of the inline content in an anonymous
    # block, whose lines are laid out like any text block's — atomics included, each with its subtree hanging under
    # the anonymous record.
    it 'lays out an atomic on the lines of an anonymous block beside block siblings' do
      ib = 'display:inline-block;width:30px;height:10px'
      expect_layout(%(<div style="width:400px">text <span style="#{ib}"></span> after<div>block</div></div>))
      expect_layout(%(<div style="width:400px"><div>block</div>a <span style="#{ib}"></span><p>para</p><span style="display:inline-block">b c</span> d</div>))
      expect_layout(%(<div style="width:400px;text-align:center;direction:rtl"><div>block</div>a <b style="position:relative;top:3px">b <span style="#{ib};vertical-align:4px"></span></b></div>))
      expect_layout(%(<div style="width:90px"><div>block</div>aaa bbb <img style="width:40px;height:20px"> ccc <span style="#{ib}"></span> ddd</div>))
      # …inside a subtree native MEASURES, too: the anonymous block is part of the inline-block's shrink-to-fit
      expect_layout(%(<div style="width:400px">x <span style="display:inline-block"><div>block</div>text <span style="#{ib}"></span></span> y</div>))
      # …and a group of white space and an empty inline box, which is kept as a text block of no line (the box takes
      # an indent where there is one) and lays nothing out
      expect_layout(%(<div style="width:400px"><div>one</div> <span></span> <div>two</div></div>))
      # …and a JUSTIFIED group's atomics are native too, its lines spread the way a text block's are
      expect_layout(%(<div style="width:100px;text-align:justify"><div>block</div>aaa bbb ccc <span style="#{ib}"></span> ddd eee fff ggg</div>))
    end
    # …and the PERCENTAGE edges and width of a box in that group: its record hangs under the group, its containing
    # block is the mixed block, and the group is exactly as wide as that block's content box, so native has the basis
    # across (a percentage HEIGHT it has not — the group's height is auto). Chrome: the inline-block at 20/20 and
    # 28.45 wide, the float 140 wide.
    it 'resolves the percentage edges and width of a box in an anonymous group natively' do
      {
        '<div style="width:400px"><span id="m" style="display:inline-block;margin:5%;padding:0 2%">ib</span><div style="height:5px"></div></div>' => [20, 20, 28.45],
        '<div style="width:400px"><div id="m" style="float:left;width:25%;padding-left:10%">f</div><div style="height:5px"></div>tail</div>'        => [0, 0, 140]
      }.each do |body, (x, y, w)|
        expect_layout(body)
        got = laid_out_rect(body)
        [x, y, w].zip(got).each {|want, g| expect(g).to be_within(0.01).of(want) }
      end
    end
    # An INLINE replaced element — `<svg>` / `<canvas>` by their own UA display, every form control forced to
    # `display: inline`. Each is an atomic native lays out itself, its box and ascent included, whatever its
    # `vertical-align`, its own edges and the line around it.
    it 'lays out an inline replaced element as an atomic, control chrome and all' do
      ['<svg width="20" height="25"></svg>',
       '<canvas width="20" height="25"></canvas>',
       '<input style="display:inline">',
       '<input type="checkbox" style="display:inline">',
       '<textarea style="display:inline">hi</textarea>',
       '<select style="display:inline"><option>aa</option></select>',
       '<progress style="display:inline"></progress>'].each do |el|
        expect_layout(%(<div style="width:400px">text #{el} after</div>))
      end
      # …a LIST BOX too, whose box is the control's and whose rows native stacks inside it — the one replaced
      # element that is not a leaf.
      expect_layout(%(<div style="width:400px">text <select multiple size="3" style="display:inline">) +
                    %(<option>a</option><option>bb</option></select> after</div>))
      # …shifted, and on a line it wraps
      expect_layout('<div style="width:400px">before <input style="display:inline;vertical-align:super"> after</div>')
      expect_layout('<div style="width:60px">text <select style="display:inline"><option>aa</option></select> wraps here</div>')
    end
    # …and a LINE-relative `vertical-align` is native's too, on an inline replaced element as on every other
    # atomic: the run carries the mode and the line close resolves it.
    it 'places a line-relative inline replaced element against the line box' do
      expect_layout(%(<div style="width:400px">text #{VA_MARKS}<input style="display:inline;vertical-align:top"> after</div>))
      expect_layout(%(<div style="width:400px">text #{VA_MARKS}<svg width="20" height="25" style="vertical-align:bottom"></svg> after</div>))
      # …and one nested in an inline, which is where the WIDTH gate that used to refuse it lives: the whole
      # pass declined for it under any shrink-to-fit asker, long after the alignment itself went native.
      expect_layout(%(<div style="width:fit-content">ab #{VA_MARKS}<span style="padding:0 3px">x <img width="20" height="40" style="vertical-align:top"> y</span> cd</div>))
      expect_layout(%(<div style="width:400px"><div style="float:left">ab #{VA_MARKS}<span>x <img width="20" height="40" style="vertical-align:bottom"> y</span></div><div style="height:9px"></div></div>))
    end
    it 'raises an atomic by its baseline shift, its own or an inline ancestor\'s' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block;vertical-align:super">sup</span> y</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;vertical-align:sub"><div>a</div><div>b</div></span> y</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block;vertical-align:0px;width:10px;height:10px"></span> y</div>')
      expect_layout('<div style="width:400px">text <span style="vertical-align:5px">x <span style="display:inline-block;width:10px;height:10px"></span></span> y</div>')
      expect_layout('<div style="width:400px">text <sup>x <span style="display:inline-block;width:10px;height:10px"></span></sup> y</div>')
      expect_layout('<div style="width:400px">text <span style="vertical-align:-8px">x <img style="width:10px;height:10px"></span> y</div>')
      expect_layout('<div style="width:400px">text <span style="vertical-align:4px"><span style="display:inline-block;vertical-align:3px;width:10px;height:10px"></span></span> y</div>')
    end
    it 'hangs an inline-block from a scroll-container child by its margin edge' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div>t</div><div style="overflow:hidden">oh</div></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div>t</div><div style="overflow:hidden;margin-bottom:10px">oh</div></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div>t</div><div style="overflow:hidden">oh</div><div style="height:5px"></div></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div style="overflow:hidden">oh</div><div>t</div></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div><div style="overflow:auto;height:30px">deep</div></div></span> after</div>')
    end
    it 'hangs an inline-block from a block-level control child by its font baseline' do
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><input style="display:block"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><input style="display:block;margin-bottom:10px"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><input style="display:block;padding:10px 2px"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><input style="display:block;height:40px"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><div>t</div><input style="display:block"></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><textarea style="display:block;margin-bottom:6px"></textarea></span> after</div>')
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><img style="display:block;width:30px;height:30px"></span> after</div>')
      # A LIST BOX showing rows is NOT a leaf: its BOX is the control's (the intrinsic data, `lays_out_children`)
      # and native stacks its options inside it, so the inline-block around one is a native atomic like any other.
      expect_layout('<div style="width:400px">text <span style="display:inline-block"><select multiple style="display:block"><option>a</option></select></span> after</div>')
    end
    # An atomic inside a route that MEASURES its content — a grid intrinsic track, a flex item, a shrink-to-fit
    # out-of-flow box, an outer atomic — is laid out at the width that measure gives it, as it is in one that only
    # lays it out (a float, a stretched out-of-flow box).
    it 'lays out an atomic inside the routes that measure it' do
      [
        '<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a <span style="display:inline-block">in</span> b</div><div>x</div></div>',
        '<div style="display:flex;width:100px"><div>a <span style="display:inline-block">in</span> b</div><div style="flex:1">x</div></div>',
        '<div style="width:400px;position:relative"><div style="position:absolute;left:0">a <span style="display:inline-block">in</span> b</div><p>x</p></div>',
        '<div style="width:400px">a <span style="display:inline-block"><div style="position:relative">t <span style="display:inline-block">ok</span></div></span> c</div>',
        '<div style="overflow:hidden;width:400px"><div style="float:left;width:200px">f <span style="display:inline-block">ok</span> g</div></div>',
        '<div style="width:400px;position:relative"><div style="position:absolute;left:0;right:100px">a <span style="display:inline-block">in</span> b</div><p>x</p></div>'
      ].each do |body|
        expect_layout(body)
      end
      # A MIXED block wraps its inline content in ANONYMOUS blocks, whose atomics are laid out like a text block's
      # — in each of those routes too, a JUSTIFIED one included.
      mixed = '<div><div>blk</div>p <span style="display:inline-block">ok</span> q</div>'
      justified = '<div style="text-align:justify"><div>blk</div>p <span style="display:inline-block">ok</span> q</div>'
      [
        %(<div style="width:400px;position:relative"><div style="position:absolute;left:0;top:0">#{mixed}</div><p>x</p></div>),
        %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>#{mixed}</div><div>x</div></div>),
        %(<div style="display:flex;width:300px"><div>#{mixed}</div><div style="flex:1">x</div></div>),
        %(<div style="width:400px">a <span style="display:inline-block">#{mixed}</span> b</div>),
        %(<div style="width:400px">#{mixed}</div>),
        %(<div style="display:flex;width:300px"><div>#{justified}</div><div style="flex:1">x</div></div>)
      ].each do |body|
        expect_layout(body)
      end
    end
    # An intrinsic-size KEYWORD width on a replaced element is the width its height gives it, in a cell as on a line:
    # the cell is as wide as the line holding it, where it wrapped under the `a`. Chrome's y, as a declared 20px's.
    it 'lays out an inline image with an intrinsic-size keyword width' do
      img = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'
      %w[width:fit-content width:max-content width:20px].each do |width|
        body = %(<table style="border-spacing:0"><tr><td style="padding:0">a <img id="m" style="#{width};height:10px" src="#{img}"></td></tr></table>)
        expect_layout(body)
        expect(laid_out_rect(body)[1]).to eq(4), body
      end
      expect_layout(%(<div style="width:400px">a <img style="width:20px;height:10px" src="#{img}"> b</div>))
    end
    # …and content inside one that is a question of its own: a box under a VENDOR `position` ident (`-webkit-sticky`,
    # which declaration validation keeps), a ZWJ under a per-character wrap, whose advance is carried from the
    # character before it, a preserved tab and a form feed.
    it 'lays out an atomic holding a vendor position, a ZWJ under break-all, a tab or a form feed' do
      [
        '<div style="width:400px">text <span style="display:inline-block"><div style="position:-webkit-sticky;width:10px;height:10px"></div>beside</span> after</div>',
        '<div style="width:400px"><span style="display:inline-block">ok</span> and <span style="display:inline-block"><div style="position:-webkit-sticky;width:10px;height:10px"></div>beside</span> after</div>',
        "<div style=\"width:400px\">text <span style=\"display:inline-block;word-break:break-all\">a\u200Db</span> after</div>",
        "<div style=\"width:400px\">text <span style=\"display:inline-block;white-space:pre\">a\tb</span> after</div>",
        "<div style=\"width:400px\">text <span style=\"display:inline-block;white-space:pre\">a\fb</span> after</div>"
      ].each do |body|
        expect_layout(body)
      end
    end
    # An atomic aligned against its PARENT's font box hangs from where that alignment puts its margin box, which
    # is only known once native has laid it out — so the run carries the alignment and the one figure of the
    # parent's font it reads, and native applies the rule itself. Each alignment beside a TALL baseline box, so
    # a wrong ascent moves the line; under a parent in another font size and a raised one, so the figure is the
    # parent's and not the block's; and inside an inline-block, which then measures it.
    it 'lays out an atomic aligned against its parent font box itself' do
      %w[middle text-top text-bottom -webkit-baseline-middle].each do |va|
        box = %(<span style="display:inline-block;width:10px;height:37px;margin:3px 0 5px;vertical-align:#{va}"></span>)
        expect_layout(%(<div style="width:400px">text #{MARKER}#{box} x</div>))
        # …a box with a baseline of its own, which the alignment ignores
        expect_layout(%(<div style="width:400px">text #{MARKER}<span style="display:inline-block;font-size:24px;vertical-align:#{va}">ab<br>cd</span> x</div>))
        expect_layout(%(<div style="width:400px">t #{MARKER}<span style="font-size:30px">big #{box}</span></div>))
        expect_layout(%(<div style="width:400px">t #{MARKER}<span style="vertical-align:6px">up #{box}</span></div>))
        expect_layout(%(<div style="width:400px">a <span style="display:inline-block">t <img style="width:9px;height:20px;vertical-align:#{va}"> x</span></div>))
      end
      # …while `top` / `bottom` hang from the LINE rather than from the parent's font box, so they take none of
      # the rule above: the box goes over with the line mode instead of an alignment code, and `growAtomic`
      # never reaches `alignedAscent` for one. A baseline SHIFT on such a box is IGNORED —
      # that is what the `super` case here pins, and it is the one place the two families meet.
      %w[top bottom].each do |va|
        expect_layout(%(<div style="width:400px">text #{VA_MARKS}<span style="display:inline-block;vertical-align:#{va};width:10px;height:30px"></span> x</div>))
        expect_layout(%(<div style="width:400px">text #{VA_MARKS}<span style="vertical-align:super">up <span style="display:inline-block;vertical-align:#{va};width:10px;height:30px"></span></span> x</div>))
      end
    end

    # An intrinsic-size KEYWORD width on an atomic takes the figure it names — `fit-content` clamped to the line's
    # shrink-to-fit width — and not the shrink-to-fit width an auto one takes. Each keyword where the three figures
    # differ (a wrapping run in a narrow line), with edges, and inside the routes that then MEASURE it.
    it 'lays out an atomic with an intrinsic-size keyword width itself' do
      %w[min-content max-content fit-content].each do |kw|
        box = %(<span style="display:inline-block;width:#{kw};padding:0 3px;border:1px solid">aa bbb cccc dd eeeeeee</span>)
        expect_layout(%(<div style="width:70px">text #{box} after</div>))
        expect_layout(%(<div style="width:400px">text <span style="display:inline-flex;width:#{kw};padding:0 5%"><span>f one</span><span>two</span></span></div>))
        expect_layout(%(<div style="display:flex;width:300px"><div>x #{box}</div><div style="flex:1">y</div></div>))
        expect_layout(%(<div style="width:400px">q <span style="display:inline-block">#{box}</span> r</div>))
      end
      # …`fit-content` where min-content exceeds max-content (a negative margin takes the line's max under its
      # widest piece): min-content wins, in a block and on a line alike
      crossed = '<span style="display:inline-block;width:50px;height:5px"></span><span style="display:inline-block;margin-left:-100px"></span>'
      expect_layout(%(<div style="width:400px">a <span style="display:inline-block;width:fit-content">#{crossed}</span></div>))
      expect_layout(%(<div style="width:400px"><div style="width:fit-content">#{crossed}</div></div>))
      # …and a WRAPPING inline-flex with a keyword width
      item = '<div style="width:80px;height:10px;flex-shrink:0"></div><div style="width:30px;height:10px"></div>'
      expect_layout(%(<div style="width:400px">t <span style="display:inline-flex;flex-wrap:wrap;width:max-content">#{item}</span> u</div>))
      expect_layout(%(<div style="width:400px">t <span style="display:inline-flex;flex-wrap:wrap;width:fit-content;max-width:60px">#{item}</span> u</div>))
      # …and on a REPLACED atomic, whose keyword width is its intrinsic size
      expect_layout('<div style="width:400px">a <img style="width:max-content;height:10px"> b</div>')
    end

    # An INLINE-TABLE is native's own too. Its width is the table algorithm's shrink-to-fit (§17.5.2 —
    # `measure_table`'s `self_sizes`, not the line's) and its baseline the one `measure_table` now stamps on
    # the table's box, which is THREE figures because three callers ask different questions: a flex line and a
    # baseline cell read the first row's FIRST cell's first line; a `last baseline` flex line the last row's
    # LAST cell's last line; and an ATOMIC the last row's last cell answered UNDER THE ATOMIC RULES (a scroll
    # container inside it gives its bottom margin edge, a table inside it gives nothing). Three wrong rules got
    # here first, each caught only by the shapes below: `row_baseline` (the figure the baseline GROUP aligns on,
    # empty for a table whose cells are not baseline-aligned — every default `<td>`, which computes
    # `vertical-align: inherit`) 4px out, no baseline at all 4px out, and the cell's FIRST line for the last
    # figure, which is 18px out on a two-line cell. A fourth read the cell's own answer where the CELL itself
    # scrolls, which is a different question again (`atomic_baseline_of`).
    #
    # EVERY SHAPE HERE PUTS A MARKER BOX ON THE LINE, and that is the point: a text run is not a box, so a line
    # whose ascent is wrong moves nothing a box comparison looks at. Measured on the rule this replaced (it read
    # the cell's FIRST line): the `inlinetable` sweep reported 240 mismatches with the markers in and 0 with every
    # one of them stripped — strip them and the next wrong rule moves no box.
    it 'lays out an inline-table on a line, from the figure an atomic asks for' do
      marker = '<span style="display:inline-block;width:4px;height:4px"></span>'
      ['<table style="display:inline-table"><tr><td>cell</td></tr></table>',
       '<span style="display:inline-table"><span style="display:table-row"><span style="display:table-cell">cell</span></span></span>',
       '<span style="display:inline-table"><span style="display:table-cell">bb</span></span>',
       '<table style="display:inline-table;padding:0 10%"><tr><td>hello</td></tr></table>',
       # …cells whose baselines DIFFER, which is the only way first-vs-last cell shows at all
       '<table style="display:inline-table"><tr><td style="font-size:40px">A</td><td>b</td></tr></table>',
       '<table style="display:inline-table"><tr><td>a</td><td style="font-size:40px">B</td></tr></table>',
       '<div style="display:inline-table"><div style="display:table-row"><div style="display:table-cell;vertical-align:middle;height:40px">t</div><div style="display:table-cell">c</div></div></div>',
       '<table style="display:inline-table"><tr><td>a</td></tr><tr><td style="font-size:30px">B</td></tr></table>',
       # …a MULTI-LINE last cell, which is the only way first-vs-last LINE inside that cell shows
       '<div style="display:inline-table"><div style="display:table-row"><div style="display:table-cell">a</div><div style="display:table-cell">x<br>y</div></div></div>',
       '<div style="display:inline-table"><div style="display:table-row"><div style="display:table-cell"><div>p</div><div>q</div></div></div></div>',
       # …a SCROLLER in the last cell, which the atomic figure answers differently from the flex one
       '<div style="display:inline-table"><div style="display:table-row"><div style="display:table-cell">c</div><div style="display:table-cell"><div style="overflow:hidden;height:12px">s</div></div></div></div>',
       # …and a nested table in a cell, which gives the atomic no baseline at all
       '<div style="display:inline-table"><div style="display:table-row"><div style="display:table-cell"><div style="display:table"><div style="display:table-row"><div style="display:table-cell">n</div></div></div></div></div></div>'].each do |table|
        expect_layout(%(<div style="width:400px">x #{table}#{marker} y</div>))
      end
      # …and a table generates no LINE BOX (CSS 2.1 §10.8.1), so an atomic holding one hangs from its bottom
      # margin edge — the table's own baseline is for a flex line and a table cell to read.
      expect_layout(%(<div style="width:400px">x <span style="display:inline-flex"><table style="display:inline-table"><tr><td>c</td></tr></table></span>#{marker} y</div>))
    end
    # …and it is laid out natively however its rows are ordered and whatever they declare:
    #   * a `<tfoot>` renders after the body whatever its position in the markup (§17.2.1), so its "last" row is
    #     not the last DOM child;
    #   * a CAPTION is not one of a table's baseline candidates, whether written before the rows or after them;
    #   * a table-internal box's own bottom MARGIN adds nothing, as the table algorithm and Chrome give it none.
    #     SHARED: an inline-table's baseline sits lower than Chrome's (14 where Chrome says 10 here, the general gap).
    it 'lays out an inline-table natively whatever order and margins its rows have' do
      marker = '<span id="m" style="display:inline-block;width:4px;height:4px"></span>'
      margin = '<div style="display:inline-table"><div style="display:table-row;overflow:hidden;height:12px;margin-bottom:10px"><div style="display:table-cell">s</div></div></div>'
      body = %(<div style="width:400px">x #{margin}#{marker} y</div>)
      expect_layout(body)
      expect_shared_gap(laid_out_rect(body)[1], shared: 14, chrome: 10, what: body)
      ['<div style="display:inline-table"><div style="display:table-row;overflow:hidden;height:12px;margin-bottom:10%"><div style="display:table-cell">s</div></div></div>',
       '<table style="display:inline-table"><tfoot><tr><td>f</td></tr></tfoot><tbody><tr><td>b</td></tr></tbody></table>',
       '<table style="display:inline-table"><tr><td>a</td></tr><caption style="font-size:30px">C</caption></table>',
       '<table style="display:inline-table"><thead><tr><td>h</td></tr></thead><tbody><tr><td>b</td></tr></tbody></table>',
       '<table style="display:inline-table"><caption style="font-size:30px">C</caption><tr><td>a</td></tr></table>'].each do |table|
        expect_layout(%(<div style="width:400px">x #{table}#{marker} y</div>))
      end
    end

    # A CONTROL is an atomic native lays out itself. Its box is the replaced one and its baseline the chrome's —
    # which is TWO answers that do not agree, and native keeps both:
    # `boxBaselineOffset` (what a container's scan takes from the box) gives nothing for a control that draws
    # no text, while `atomicBaselineOffset` (what it hands the line) gives its border-box bottom. Reading the
    # first where the second was wanted hung a checkbox from its MARGIN box, 3px of UA sheet lower.
    #
    # EVERY example here puts a TALL baseline-aligned box on the line beside the control. Without one the
    # line's ascent is just the control's own, so a wrong ascent moves nothing and the example passes — which
    # is how a percentage-padding bug survived a 1000-case sweep and shipped (see the `%` example below).
    MARKER = '<span style="display:inline-block;width:5px;height:60px"></span>'
    CONTROLS = [
      '<input>',
      '<input type="checkbox">',
      '<input type="radio">',
      '<input type="range">',
      '<input type="file">',
      '<input type="submit" value="Go">',
      '<select><option>a</option></select>',
      '<textarea></textarea>',
      '<canvas width="20" height="20"></canvas>',
      '<img style="width:20px;height:20px">'
    ].freeze

    it 'lays out a control atomic itself, from its own chrome baseline' do
      CONTROLS.each do |control|
        expect_layout(%(<div style="width:400px">text #{MARKER}#{control} after</div>))
        expect_layout(%(<div style="width:400px;font-size:32px">BIG #{MARKER}#{control} after</div>))
        expect_layout(%(<div style="width:400px">t #{MARKER}#{control.sub('>', ' style="margin-bottom:6px">')} u</div>))
      end
    end

    # A PERCENTAGE vertical padding resolves against the containing block, and `controlBaseline` was reading
    # the box's edges with no basis at all — so half of it went missing from the ascent. A symmetric padding
    # cancelled, which is why only the one-sided spellings show it.
    it 'resolves a percentage padding before taking a control\'s baseline' do
      ['padding-top:10%', 'padding-bottom:10%', 'padding:10%', 'padding:10% 0 4px',
       'padding-top:calc(10% + 2px)'].each do |pad|
        expect_layout(%(<div style="width:400px">t #{MARKER}<input style="#{pad}"> u</div>))
        expect_layout(%(<div style="width:200px">t #{MARKER}<input style="#{pad}"> u</div>))
      end
    end

    # …and the THIRD bug the same increment fixed: the two baseline answers are kept apart. A block-level
    # checkbox inside an inline-block is read by the container's SCAN, which gets nothing from it — reuniting
    # the fields would give it the atomic answer and move the box by its bottom margin.
    it 'gives a container\'s baseline scan nothing from a control that draws no text' do
      ['margin-bottom:6px', 'margin-bottom:0', 'margin:4px 0'].each do |m|
        expect_layout(%(<div style="width:400px">t <span style="display:inline-block"><input type="checkbox" style="display:block;#{m}"></span> #{MARKER} u</div>))
      end
    end
  end
  # An `inline-flex` / `inline-grid` is an atomic whose OWN container native lays out: an atomic's width is its
  # line's SHRINK-TO-FIT, and the walk has an intrinsic measure for both.
  # A `display: inline` box holding a BLOCK child is SPLIT around it (CSS 2.1 §9.2.1.1, the walk's `mixed_block`): the
  # block alone at full width, the inline content before and after it pieces of the inline box on the lines around it.
  # It was an ATOMIC until 2026-09-30, one shrink-to-fit rectangle on the line (the block 9.6 wide at x 48, where Chrome
  # has it 200 wide at x 0), and every custom element that wraps blocks became one once an element the UA sheet does not
  # name was the inline box it is; then a BLOCK of its own until 2026-12-21, its pieces on lines of their own
  # (spec/block_in_inline_spec.rb holds the split's figures).
  describe 'an inline holding a block child' do
    it 'is split around it, its block child at full width' do
      body = '<div style="width:200px;font:16px monospace">text <span><div id="b" style="height:5px">b</div></span> after</div>'
      expect_layout(body)
      rect = rendered_rect(body, '#b')
      expect([rect['x'], rect['width']]).to eq([0, 200])
      expect_layout('<div style="width:200px;font:16px monospace"><a href="#"><div style="height:30px">card</div></a></div>')
      expect_layout('<div style="width:200px;font:16px monospace">aa <span style="padding:0 4px;position:relative;left:3px">bb<div style="margin:7px 0">x</div>cc</span> dd</div>')
      # …and MEASURED so, as a float's or a `max-content` box's content
      expect_layout('<div style="font:16px monospace;width:10px"><div style="float:left">aa <span>bb<p>para</p></span></div></div>')
      # …whichever door its `display` came in by: one given `display: inline` in its own style attribute had no box at
      # all (0 x 0, and nothing to hit)
      body = '<div style="width:200px"><div id="i" style="display:inline"><div id="b" style="height:5px">b</div></div></div>'
      expect_layout(body)
      expect(rendered_rect(body, '#b')['width']).to eq(200)
    end
    # …and an INLINE box to the CSSOM and the properties that apply to one: Chrome gives it no client box and no
    # scrolling area, reports a percentage inset as specified, and applies no transform (a fixed box inside is the
    # viewport's) and no overflow clip to it — each of which the block it was laid out as leaked into until the review of
    # fef80d36.
    it 'is an inline box to the CSSOM, and to the properties that apply to one' do
      s = simulated_session(page(<<~HTML))
        <p>a <span id="s" style="position:relative;top:10%;border:3px solid">x<div>blk</div></span></p>
        <p>b <span style="transform:translateX(30px)"><div>b</div><i id="f" style="position:fixed;top:0;left:0">f</i></span></p>
      HTML
      s.visit '/'
      got = s.evaluate_script(<<~JS)
        (() => { const e = document.getElementById('s'), f = document.getElementById('f').getBoundingClientRect();
          return [e.clientWidth, e.clientHeight, e.clientLeft, e.clientTop, e.scrollWidth, e.scrollHeight,
                  getComputedStyle(e).top, Math.round(f.x), Math.round(f.y)]; })()
      JS
      expect(got).to eq([0, 0, 0, 0, 0, 0, '10%', 0, 0])
    end
    # …and still an INLINE box to a float's flow-relative keywords, which read the direction of the block around it:
    # §9.2.1.1's split leaves the float to that block.
    it 'leaves a float inside it to the direction of the block around it' do
      body = '<div dir="rtl" style="width:300px;overflow:hidden"><div style="display:inline;direction:ltr">' \
             '<div id="f" style="float:inline-start;width:100px;height:3px"></div><div style="height:3px"></div></div></div>'
      expect_layout(body)
      expect(rendered_rect(body, '#f')['x']).to eq(200)
    end
    # …and so no formatting context of its own, as the split leaves none: a float in it is the block's, a `clear` in
    # it clears the floats outside, an outer float shortens its lines. Chrome: 66 and 124 tall.
    it 'is no formatting context of its own' do
      {
        '<div style="width:200px;font:16px monospace">aaaa <span><div><div style="float:right;width:60px">bb</div>z</div></span> t uu</div>'                               => 66,
        '<div style="width:200px;font:16px monospace"><div style="float:left;width:30px;height:80px"></div>aa <span><div style="clear:left">bb</div></span> t</div>' => 124
      }.each do |body, chrome|
        expect_layout(body)
        expect(rendered_rect(body, 'div')['height']).to eq(chrome), "#{body}: the block's height"
      end
      expect_layout('<div style="width:200px;font:16px monospace"><div style="float:right;width:40px;height:60px"></div>aa <span>t<div style="width:50%">half</div>u</span> cc</div>')
    end
  end

  describe 'an inline-flex / inline-grid is an atomic native lays out' do
    it 'lays out an atomic flex or grid container itself' do
      [
        '<span style="display:inline-flex"><div style="width:50px;height:30px"></div><div style="width:80px;height:40px"></div></span>',
        '<span style="display:inline-flex;flex-direction:column"><div style="width:50px;height:30px"></div><div style="width:80px;height:40px"></div></span>',
        '<span style="display:inline-flex;justify-content:space-between;align-items:baseline"><div style="font-size:24px">a</div><div>b</div></span>',
        '<span style="display:inline-grid;grid-template-columns:30px 20px"><div style="height:10px"></div><div style="height:10px"></div></span>',
        '<span style="display:inline-grid;grid-template-columns:min-content auto"><div>aa bb</div><div>x</div></span>'
      ].each do |atom|
        expect_layout(%(<div style="width:400px">text #{atom} after</div>))
        expect_layout(%(<div style="width:400px;text-align:right">text #{atom} after</div>))
        expect_layout(%(<div style="width:90px">text #{atom} after</div>))
      end
    end
    # …and what the atomic itself declares still sizes it: a width PINS the shrink-to-fit, the clamps bind it,
    # the edges are inside it, and a `vertical-align` moves it on the line rather than off the native path.
    it 'respects the atomic own declarations' do
      atom = '<span style="display:inline-flex;%s"><div style="width:50px;height:30px"></div><div style="width:80px;height:40px"></div></span>'
      ['width:120px', 'min-width:150px', 'max-width:40px', 'padding:4px', 'border:2px solid',
       'margin:0 6px', 'box-sizing:border-box;width:120px;padding:4px', 'vertical-align:super',
       'vertical-align:-4px', 'font-size:24px'].each do |decl|
        expect_layout(%(<div style="width:400px">text #{format(atom, decl)} after</div>))
      end
    end
    # An auto-width WRAPPING flex container is GROWN past its intrinsic figure once laid out — to what its own
    # layout reached (`flow_right`) — which takes an item that
    # cannot SHRINK to see, and is a question of neither axis nor line count: a column's lines add up, and a
    # row's unshrinkable item overflows the line just the same. The growth moves the pen but not the break: the
    # line decided where it breaks on the width it reserved. Each wrap mode against a text run that follows it
    # on a line narrow enough to care, so both halves show; and a DECLARED width, which is never grown.
    it 'grows an auto-width wrapping flex container to what its layout reached' do
      item = '<div style="width:80px;height:10px;flex-shrink:0"></div>'
      ['flex-wrap:wrap', 'flex-wrap:wrap;flex-direction:row-reverse',
       'flex-wrap:wrap;flex-direction:column;height:60px', 'flex-wrap:wrap;flex-direction:column-reverse;height:60px',
       'flex-wrap:wrap;writing-mode:vertical-rl;flex-direction:column'].each do |wrap|
        expect_layout(%(<div style="width:400px">text <span style="display:inline-flex;#{wrap};max-width:40px">#{item}</span> after</div>))
        expect_layout(%(<div style="width:130px">text <span style="display:inline-flex;#{wrap};max-width:40px">#{item}</span> after words</div>))
        expect_layout(%(<div style="width:400px;text-align:center">t <span style="display:inline-flex;#{wrap};max-width:40px">#{item}</span></div>))
        expect_layout(%(<div style="width:400px">text <span style="display:inline-flex;#{wrap};width:60px">#{item}</span> after</div>))
      end
      # …columns that add up, and a grandchild wider than its item
      expect_layout('<div style="width:400px">a <span style="display:inline-flex;flex-flow:column wrap;height:40px"><div style="width:50px;height:30px"></div><div style="width:80px;height:30px"></div></span> b</div>')
      expect_layout('<div style="width:400px">a <span style="display:inline-flex;flex-wrap:wrap"><div style="width:50px;height:30px"><div style="width:120px;height:6px"></div></div></span> b</div>')
      # …and only BOXES reach: an overflowing word, a `<br>` after one or a relatively shifted inline is a piece
      # of its item's lines, which grows nothing (Chrome: 30, 30, 50; a union of those fragments would make
      # 85 / 85 / 108). An atomic inside such an inline is a box.
      ['<div style="width:30px"><span>aaaaaaaaaaaa</span></div>', '<div style="width:30px">aaaaaaaaaaaa<br>b</div>',
       '<div style="width:50px"><span style="position:relative;left:100px">x</span></div>',
       '<div style="width:30px">x <span style="position:relative;left:40px"><img style="width:20px;height:5px"></span></div>'].each do |content|
        expect_layout(%(<div style="width:400px">a <span style="display:inline-flex;flex-wrap:wrap">#{content}</span> b</div>))
      end
      # …and nothing out of flow reaches into the growth
      expect_layout('<div style="width:400px">a <span style="display:inline-flex;flex-wrap:wrap;position:relative"><div style="width:20px;height:5px"></div><div style="position:absolute;left:0;width:300px;height:5px"></div></span> b</div>')
    end
  end

  # Atomics a walk once refused or pushed whole: one holding a `-webkit-sticky` box (relatively shifted, a flex item's
  # content, on a plain line), an inline-flex, an inline `<svg>`, and an inline-block holding a column-only
  # `inline-table` in every context that sizes it — a flex item, a grid item, an abspos box, a float, another atomic.
  it 'places the atomics a walk once refused' do
    sticky = '<span style="display:inline-block"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</span>'
    columns = '<span style="display:inline-block"><div>a<table style="display:inline-table"><colgroup><col style="width:30px"></colgroup></table></div></span>'
    [
      %(<div style="width:200px">a <span style="position:relative;left:30px;top:7px">#{sticky}</span></div>),
      %(<div style="display:flex;width:300px"><div>x <span style="display:inline-block"><div>b</div>t #{sticky}</span></div><div style="flex:1">y</div></div>),
      %(<div style="width:400px">text #{sticky} x</div>),
      '<div style="width:400px">text <span style="display:inline-flex"><div>f</div></span> x</div>',
      '<div style="width:400px">before <svg width="30" height="20"></svg> after</div>',
      %(<div style="width:400px"><div style="writing-mode:vertical-lr">a #{columns} b</div></div>),
      %(<div style="display:flex;width:100px"><div>a #{columns} b</div><div style="flex:1">x</div></div>),
      %(<div style="width:400px;position:relative"><div style="position:absolute;left:0">a #{columns} b</div><p>x</p></div>),
      %(<div style="width:400px;position:relative"><div style="position:absolute;left:0;right:100px">a #{columns} b</div><p>x</p></div>),
      %(<div style="width:400px">x <span style="display:inline-block">a #{columns} b</span></div>),
      %(<div style="width:400px">a <span style="display:inline-block">a #{columns} b</span> c</div>),
      %(<div style="overflow:hidden;width:400px"><div style="float:left;width:200px">f <span style="display:inline-block">a #{columns} b</span> g</div></div>),
      %(<div style="display:grid;grid-template-columns:100px 200px;width:400px"><div>a #{columns} b</div><div>x</div></div>),
      %(<div style="display:grid;grid-template-columns:min-content auto;width:400px"><div>a #{columns} b</div><div>x</div></div>)
    ].each {|body| expect_layout(body) }
  end

  # An `<img>` that represents nothing (no `src`, no `alt`) is an atomic of no size on its line, at its baseline —
  # Chrome's 0 by 0, which the golden holds (it was a 16x16 box).
  it 'places an image that represents nothing as an atomic of no size' do
    expect_layout('<div style="width:400px">text <img id="m"> after</div>')
  end

  # Where an atomic's own box or its place on the line differs from Chrome's, one shape a family, Chrome's figure
  # beside the layout's:
  #   * the marker after an inline-table with a `<thead>` sits at 35, on the second row's baseline, where Chrome's sits
  #     at 17, on the header's;
  #   * a wrapping inline-flex capped at `max-width: 40px` is as wide as its 80px item, Chrome's is 40;
  #   * an inline list box is 35.83 wide, Chrome's 20.83 (its options' rows 15 tall where Chrome's are 17).
  it 'places an atomic where Chrome does not, one family at a time' do
    [
      [1, 35, 17, '<div style="width:400px">x <table style="display:inline-table"><thead><tr><td>h</td></tr></thead><tbody><tr><td>b</td></tr></tbody></table><span id="m" style="display:inline-block;width:4px;height:4px"></span> y</div>'],
      [2, 80, 40, '<div style="width:400px">text <span id="m" style="display:inline-flex;flex-wrap:wrap;max-width:40px"><div style="width:80px;height:10px;flex-shrink:0"></div></span> after</div>'],
      [2, 35.83, 20.83, '<div style="width:400px">text <select id="m" multiple size="3" style="display:inline"><option>a</option><option>bb</option></select> after</div>']
    ].each do |index, shared, chrome, body|
      expect_layout(body)
      expect_shared_gap(laid_out_rect(body)[index], shared: shared, chrome: chrome, what: "#{body}: #m rect[#{index}]")
    end
  end

  # A flex container hangs from its line by its first item (CSS Flexbox 1 §8.5), where an inline-block hangs by its last
  # line. Every figure is Chrome's and Firefox's.
  it 'hangs a flex container from its first item' do
    p = ->(css, text = 'aa bb cc') { %(<p style="margin:0;#{css}">#{text}</p>) }
    expect_boxes(
      %(<div class=m style="display:inline-flex;width:30px;height:20px">#{p['']}</div><i class=m>z</i>)                                              => [[0, 0, 30, 20], [30, 0, 10, 22]],
      %(<div class=m style="display:inline-block;width:30px;height:20px">#{p['']}</div><i class=m>z</i>)                                             => [[0, 0, 30, 20], [30, 44, 10, 22]],
      %(<div class=m style="display:inline-block;width:30px;height:20px"><div style="display:flex">#{p['']}</div></div><i class=m>z</i>)             => [[0, 0, 30, 20], [30, 0, 10, 22]],
      %(<div class=m style="display:inline-flex;width:30px;height:20px;overflow:hidden">#{p['']}</div><i class=m>z</i>)                              => [[0, 0, 30, 20], [30, 0, 10, 22]],
      %(<div class=m style="display:inline-flex;width:30px;height:20px;overflow:hidden;align-items:center">#{p['height:90px', '']}</div><i class=m>z</i>) => [[0, 0, 30, 20], [30, 3, 10, 22]],
      %(<div class=m style="display:inline-flex;width:30px;height:20px;align-items:flex-end">#{p['']}</div><i class=m>z</i>)                         => [[0, 46, 30, 20], [30, 0, 10, 22]],
      %(<div class=m style="display:inline-flex;width:30px;height:30px;flex-direction:column-reverse">#{p['', 'a']}#{p['', 'b']}</div><i class=m>z</i>) => [[0, 14, 30, 30], [30, 0, 10, 22]],
      %(<div class=m style="display:inline-flex;width:60px;height:20px">#{p['width:9px;height:5px', '']}#{p['']}</div><i class=m>z</i>)              => [[0, 12, 60, 20], [60, 0, 10, 22]]
    )
  end

  # …or by the items aligned by their baseline on its first line — its topmost, whichever way its lines go — where there
  # are any. Every figure is Chrome's and Firefox's, here and to the end of the file.
  it 'gives a flex container the baseline its first line shares' do
    expect_boxes(
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div>a</div><div style="align-self:baseline;padding-top:15px">b</div></div>' =>
        [[0, 15, 10, 22], [10, 0, 19, 37]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="width:9px;height:40px"></div><div style="align-self:baseline">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 40]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;height:60px;align-items:center"><div>a</div><div style="align-self:baseline">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;height:60px;align-items:center"><div>a</div><div style="align-self:last baseline">b</div></div>' =>
        [[0, 38, 10, 22], [10, 0, 19, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;align-items:last baseline"><div>a<br>c</div><div>b</div></div>' =>
        [[0, 22, 10, 22], [10, 0, 19, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;flex-direction:column;height:60px"><div>a</div><div style="align-self:baseline;padding-top:9px">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 10, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;width:30px;flex-wrap:wrap"><div style="width:20px">a</div><div style="width:20px;align-self:baseline">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 30, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;width:30px;flex-wrap:wrap-reverse"><div style="width:20px">a</div><div style="width:20px">b</div><div style="width:20px">c</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 30, 66]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;width:30px;flex-flow:row-reverse wrap"><div style="width:20px">a</div><div style="width:20px">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 30, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;flex-flow:row-reverse"><div>a</div><div style="margin-top:20px">b</div></div>' =>
        [[0, 20, 10, 22], [10, 0, 19, 42]],
      '<i class="m">k</i><div style="display:inline-flex;height:30px;flex-flow:column wrap-reverse"><div style="height:20px;padding-top:5px">a</div><div style="height:20px">b</div></div>' =>
        [[0, 0, 10, 22]],
      '<div style="display:flex;align-items:last baseline"><i class="m">k</i><div class="m" style="display:flex;width:30px;flex-wrap:wrap"><div style="width:20px">a</div><div style="width:20px;height:40px">b</div></div></div>' =>
        [[0, 22, 10, 22], [10, 0, 30, 62]],
      '<i class="m">k</i><div class="m" style="display:inline-block"><div style="display:flex"><div style="width:9px;height:40px"></div><div style="align-self:baseline">b</div></div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 40]]
    )
  end

  # CSS Flexbox 1 §8.3: "If either of the flex item's cross-axis margins are auto, align-self has no effect."
  it 'leaves out of the baseline alignment an item its `auto` margins place' do
    expect_boxes(
      '<i class="m">k</i><div class="m" style="display:inline-flex;height:60px;align-items:baseline"><div style="margin:auto 0">a</div><div>b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;height:60px"><div>a</div><div style="align-self:baseline;margin-top:auto">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;height:60px"><div>a</div><div style="align-self:last baseline;margin:auto 0">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 60]],
      '<div class="m" style="display:flex;align-items:baseline"><div style="padding-top:20px">a</div><div class="m" style="margin:auto 0;height:40px">b</div></div>' =>
        [[0, 0, 300, 42], [10, 1, 10, 40]],
      '<div class="m" style="display:flex;align-items:last baseline"><div style="padding-bottom:20px">a</div><div class="m" style="margin:auto 0;height:40px">b</div></div>' =>
        [[0, 0, 300, 42], [10, 1, 10, 40]]
    )
  end

  it 'holds a line to what is above the baseline of an item that lies past its own box' do
    expect_boxes(
      '<div class="m" style="display:flex;align-items:baseline"><div style="height:5px"><svg width=8 height=25></svg></div></div>' =>
        [[0, 0, 300, 5]],
      '<div class="m" style="display:flex;align-items:baseline"><div class="m" style="height:5px"><svg width=8 height=25></svg></div><div class="m" style="width:5px;height:9px"></div></div>' =>
        [[0, 0, 300, 25], [0, 0, 8, 5], [8, 16, 5, 9]]
    )
  end

  it 'places by its baseline an item whose margin takes it above its line' do
    expect_boxes(
      '<div class="m" style="display:flex;align-items:baseline"><div class="m" style="margin-top:-30px">a</div></div>' =>
        [[0, 0, 300, 0], [0, -30, 10, 22]],
      '<div class="m" style="display:flex;align-items:last baseline"><div class="m" style="margin-top:-30px">a</div><div class="m" style="margin-top:-35px">b</div></div>' =>
        [[0, 0, 300, 0], [0, -22, 10, 22], [10, -22, 10, 22]]
    )
  end

  # …and a grid's by those on its first row (CSS Grid 2 §10.6).
  it 'gives a grid container the baseline its first row shares' do
    expect_boxes(
      '<i class="m">k</i><div class="m" style="display:inline-grid;grid-template-columns:auto auto"><div style="width:9px;height:40px"></div><div style="align-self:baseline">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 40]],
      '<i class="m">k</i><div class="m" style="display:inline-grid;grid-template-columns:auto auto;height:60px;align-items:center"><div>a</div><div style="align-self:baseline">b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 19, 60]],
      '<i class="m">k</i><div class="m" style="display:inline-grid;grid-template-rows:auto auto"><div style="grid-row:2;align-self:baseline">a</div><div style="grid-row:1/3;grid-column:2;align-self:baseline;padding-top:9px">b</div></div>' =>
        [[0, 9, 10, 22], [10, 0, 19, 31]],
      '<i class="m">k</i><div class="m" style="display:inline-grid;height:60px;align-items:last baseline"><div>a<br>c</div></div>' =>
        [[0, 38, 10, 22], [10, 0, 10, 60]],
      '<div style="display:flex;align-items:last baseline"><i class="m">k</i><div class="m" style="display:grid;grid-template-columns:auto auto"><div>a<br>c</div><div style="align-self:last baseline">b</div></div></div>' =>
        [[0, 22, 10, 22], [10, 0, 19, 44]]
    )
  end

  # …one across several rows in its first row by its first baseline, and in its last by its last.
  it 'gives a grid container the last baseline of its last row' do
    expect_boxes(
      '<div style="display:flex;align-items:last baseline"><i class="m">k</i><div class="m" style="display:grid;grid-template:30px 30px / 30px 30px"><div>b</div><div style="grid-row:1/3;align-self:baseline">a</div><div>c</div></div></div>' =>
        [[0, 30, 10, 22], [10, 0, 60, 60]],
      '<div style="display:flex;align-items:last baseline"><i class="m">k</i><div class="m" style="display:grid;grid-template-columns:auto auto"><div style="grid-row:1/3;width:20px;height:35px"></div><div>a</div></div></div>' =>
        [[0, 18, 10, 22], [10, 0, 30, 35]]
    )
  end

  # A scroll container's baseline is never past its edges (CSS Align 3 §9.1) — and none a block's, where a flex or a grid
  # container still has its items'. A textarea's is its first line's.
  it 'keeps the baseline of what scrolls within its border box' do
    expect_boxes(
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="overflow:hidden;height:5px"><svg width=8 height=25></svg></div></div>' =>
        [[0, 0, 10, 22], [10, 12, 8, 5]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="overflow:hidden;height:5px">a</div></div>' =>
        [[0, 0, 10, 22], [10, 12, 10, 5]],
      '<i class="m">k</i><div class="m" style="display:inline-grid;"><div style="overflow:hidden;height:5px">a</div></div>' =>
        [[0, 0, 10, 22], [10, 12, 10, 5]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="display:flex;overflow:hidden;height:5px">a</div></div>' =>
        [[0, 0, 10, 22], [10, 12, 10, 5]],
      '<i class="m">k</i><div class="m" style="display:inline-block"><div style="display:grid;overflow:hidden">a<br>b</div></div>' =>
        [[0, 0, 10, 22], [10, 0, 10, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-block"><div>z</div><div style="display:flex;overflow:auto;height:60px">a</div></div>' =>
        [[0, 22, 10, 22], [10, 0, 10, 82]],
      '<i class="m">k</i><div style="display:inline-flex"><textarea style="height:40px">x</textarea><div>b</div></div>' =>
        [[0, 0, 10, 22]],
      '<div style="display:flex;align-items:baseline"><i class="m">k</i><textarea style="height:40px;padding-top:20px">x</textarea></div>' =>
        [[0, 18, 10, 22]]
    )
  end

  # An item with no baseline is taken to have one at the bottom of its border box, not of its margin.
  it 'takes an item with no baseline by its border box' do
    expect_boxes(
      '<div style="display:flex;align-items:baseline"><i class="m">k</i><div class="m" style="width:5px;height:32px;margin-bottom:9px"></div></div>' =>
        [[0, 15, 10, 22], [10, 0, 5, 32]],
      '<div style="display:flex;align-items:last baseline;height:80px"><i class="m">k</i><div class="m" style="width:5px;height:32px;margin-bottom:9px"></div></div>' =>
        [[0, 54, 10, 22], [10, 39, 5, 32]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="width:5px;height:32px;margin-bottom:9px"></div></div>' =>
        [[0, 15, 10, 22], [10, 0, 5, 41]]
    )
  end

  # CSS Contain 2 §3.3 — of a box the containment applies to, and a control keeps its own.
  it 'takes no baseline from a box under layout containment' do
    expect_boxes(
      '<i class="m">k</i><div class="m" style="display:inline-block;contain:layout">a</div>' =>
        [[0, 5, 10, 22], [10, 0, 10, 22]],
      '<i class="m">k</i><div class="m" style="display:inline-block;contain:paint">a</div>' =>
        [[0, 0, 10, 22], [10, 0, 10, 22]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;contain:layout">a</div>' =>
        [[0, 5, 10, 22], [10, 0, 10, 22]],
      '<i class="m">k</i><table class="m" style="display:inline-table;font:inherit;contain:layout;border-spacing:0"><tr><td style="padding:0">a<tr><td style="padding:0">b</table>' =>
        [[0, 27, 10, 22], [10, 0, 10, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-block"><div style="contain:layout">a</div>b</div>' =>
        [[0, 22, 10, 22], [10, 0, 10, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-block"><div style="contain:layout;margin-bottom:5px">a</div></div>' =>
        [[0, 10, 10, 22], [10, 0, 10, 27]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div><div style="contain:layout">a</div>b</div></div>' =>
        [[0, 22, 10, 22], [10, 0, 10, 44]],
      '<i class="m">k</i><div class="m" style="display:inline-flex;"><div style="contain:layout">a<br>b</div></div>' =>
        [[0, 27, 10, 22], [10, 0, 10, 44]],
      '<div style="display:flex;align-items:baseline"><i class="m">k</i><div class="m" style="contain:layout;padding:5px;margin-bottom:9px">a</div></div>' =>
        [[0, 15, 10, 22], [10, 0, 20, 32]],
      '<i class="m">k</i><input type="checkbox" style="contain:layout;margin:0 0 6px">' =>
        [[0, 0, 10, 22]]
    )
  end

  it 'sits a replaced element that is no control on its bottom margin edge' do
    expect_boxes(
      '<i class="m">k</i><canvas class="m" width="10" height="30" style="margin-bottom:6px"></canvas>' =>
        [[0, 19, 10, 22], [10, 0, 10, 30]],
      '<i class="m">k</i><iframe class="m" style="width:20px;height:40px;margin-bottom:6px"></iframe>' =>
        [[0, 33, 10, 22], [10, 0, 24, 44]],
      '<i class="m">k</i><video class="m" style="width:20px;height:40px;margin-bottom:6px"></video>' =>
        [[0, 29, 10, 22], [10, 0, 20, 40]],
      '<i class="m">k</i><svg class="m" width="10" height="30" style="margin-bottom:6px"></svg>' =>
        [[0, 19, 10, 22], [10, 0, 10, 30]],
      %(<i class="m">k</i><input type="image" class="m" style="width:20px;height:40px;margin-bottom:6px" src="data:image/svg+xml,&lt;svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/&gt;">) =>
        [[0, 29, 10, 22], [10, 0, 20, 40]]
    )
  end

  # A button is an inline-block whatever inline-level `display` it has (HTML's button layout), an `aspect-ratio` its as any's.
  it 'gives a button an inline display leaves atomic its aspect ratio' do
    expect_boxes(
      '<button class="m" style="display:inline;padding:0;box-sizing:border-box;vertical-align:top;contain:size;aspect-ratio:2;width:40px">abc</button>' =>
        [[0, 0, 40, 20]],
      '<button class="m" style="display:inline;padding:0;box-sizing:border-box;vertical-align:top;aspect-ratio:1;width:40px">abc</button>' =>
        [[0, 0, 40, 40]]
    )
  end

  # A button holding no line sits on the bottom of its content box, where another inline-block would on its margin edge.
  it 'sits a button with no text on its content box' do
    expect_boxes(
      '<button class=m style="width:50px;height:40px"></button><i class=m>after</i>' => [[0, 0, 50, 40], [50, 20, 48, 22]],
      '<button class=m style="width:50px;height:40px;content-visibility:hidden">abc</button><i class=m>after</i>' => [[0, 0, 50, 40], [50, 20, 48, 22]],
      '<button class=m style="width:50px;height:40px;padding-bottom:10px"></button><i class=m>after</i>' => [[0, 0, 50, 40], [50, 11, 48, 22]]
    )
  end
end
