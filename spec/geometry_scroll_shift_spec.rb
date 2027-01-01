# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Where the page's scrolling carries a box (ext/csim_native/src/geometry.rs): the scroll offsets around it, and how far
# a `position: sticky` box among them has stuck — read off the boxes the layout left in the arena, with the clip and
# scroll-container facts the walk decided when it laid each box out.
#
# Every figure is Chrome 153-measured on this machine (`--window-size=1024,855`, a 1024x768 viewport), and Firefox
# agrees. A box's WIDTH inside a scroller is left out: that is the scrollbar's to decide (Chrome 285, Firefox 288 of
# 300), and this driver draws none.
RSpec.describe 'the scroll shift' do
  def page(markup)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head>
             <body style="margin:0;font:16px Arial">#{markup}<div style="height:3000px"></div></body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  # `[x, y, height]` of the element's client rect.
  def rect(session, id)
    session.evaluate_script(<<~JS)
      (b => [b.x, b.y, b.height].map(v => Math.round(v * 100) / 100))(document.getElementById(#{id.inspect}).getBoundingClientRect())
    JS
  end

  SCROLLER = '<div id="sc" style="overflow:auto;width:300px;height:200px;border:10px solid;padding:20px">' \
             '<div style="height:100px"></div><div id="st" style="position:sticky;top:5px;height:30px">sticky</div>' \
             '<div style="height:600px"></div></div>'

  # A sticky box sticks inside its scroller's scrollport — the padding box inset by the padding, 30px in — and its
  # `offsetTop` moves with it, as its client rect does.
  it 'sticks a sticky box inside the scrollport' do
    s = page(SCROLLER)
    s.execute_script("document.getElementById('sc').scrollTop = 250")
    expect(rect(s, 'st')).to eq([30, 35, 30])
    expect(s.evaluate_script("document.getElementById('st').offsetTop")).to eq(285)
    # …and the document's scroll carries the scroller and what sticks in it alike.
    s.execute_script('window.scrollTo(0, 40)')
    expect(rect(s, 'st')).to eq([30, -5, 30])
  end

  # A sticky table header holds for the whole TABLE, not just its own row.
  it 'sticks a header cell for its whole table' do
    s = page('<div id="sc" style="overflow:auto;width:300px;height:150px"><table style="border-collapse:collapse">' \
             '<thead><tr><th id="th" style="position:sticky;top:0;height:20px">h</th></tr></thead>' \
             '<tbody><tr><td style="height:400px">x</td></tr></tbody></table></div>')
    s.execute_script("document.getElementById('sc').scrollTop = 100")
    expect(rect(s, 'th')[1]).to eq(0)
  end

  # A `display: contents` parent generates no box: the sticky box's containing block is the box around it.
  it 'sticks a sticky box through a box-less parent' do
    s = page('<div id="sc" style="overflow:auto;width:300px;height:150px"><div style="height:50px"></div>' \
             '<div style="display:contents"><div id="dc" style="position:sticky;top:0;height:20px">dc</div></div>' \
             '<div style="height:400px"></div></div>')
    s.execute_script("document.getElementById('sc').scrollTop = 120")
    expect(rect(s, 'dc')).to eq([0, 0, 20])
  end

  # A scroller moves only what it CONTAINS, which an absolutely positioned box placed against a block outside it is not
  # — the scroll carries it up its containing-block chain, past the scroller, as the clip does. (Chrome: 4 and 4, the
  # positioned control's 4 - 150; the document's scroll moves them all.)
  it 'leaves an absolute box whose containing block is outside the scroller where it is' do
    s = page('<div id="sc" style="overflow:auto;height:100px"><div style="height:1000px">' \
             '<i id="abs" style="position:absolute;top:4px;width:40px;height:40px"></i></div></div>' \
             '<div id="sc2" style="overflow:auto;height:100px;position:relative"><div style="height:1000px">' \
             '<i id="abs2" style="position:absolute;top:4px;width:40px;height:40px"></i></div></div>')
    s.execute_script("document.getElementById('sc').scrollTop = 150; document.getElementById('sc2').scrollTop = 150")
    expect([rect(s, 'abs')[1], rect(s, 'abs2')[1]]).to eq([4, 100 + 4 - 150])
    s.execute_script('window.scrollTo(0, 40)')
    expect(rect(s, 'abs')[1]).to eq(-36)
  end

  # `overflow` applies to no inline box: a shifted child of an `overflow: hidden` span is still there to hit.
  it 'clips nothing at an inline box' do
    s = page('<span style="overflow:hidden">abc<b id="inner" style="position:relative;left:300px">far</b></span>')
    expect(s.evaluate_script(<<~JS)).to eq('inner')
      (b => document.elementFromPoint(b.x + 5, b.y + 5).id)(document.getElementById('inner').getBoundingClientRect())
    JS
  end

  # Where a box sticks in a 200x100 scroller scrolled `by`: its `y` from the scroller's.
  def sticks_at(markup, by)
    s = page(%(<div id="sc" style="overflow:auto;width:200px;height:100px">#{markup}<div style="height:500px"></div></div>))
    s.evaluate_script("(sc.scrollTop = #{by}, st.getBoundingClientRect().y - sc.getBoundingClientRect().y)")
  end

  # A sticky box carries what is in it, a sticky box among that: the inner one sticks from where the outer has.
  it 'sticks a sticky box from where the one around it has stuck' do
    expect(sticks_at('<div style="position:sticky;top:10px"><div id="st" style="position:sticky;top:40px;height:20px"></div><div style="height:80px"></div></div>', 60)).to eq(40)
  end

  # Held at both ends in less room than it takes, a box gives way at its end edge (CSS Position 3 §3.4, "the effective end-edge
  # inset in the affected axis is reduced").
  it 'holds a sticky box taller than its scroller by its start' do
    tall = '<div style="height:80px"></div><div id="st" style="position:sticky;top:10px;bottom:0;height:200px"></div>'
    expect(sticks_at(tall, 0)).to eq(10)
    expect(sticks_at(tall, 160)).to eq(10)
  end

  # …which in a right-to-left block is its left edge.
  it 'holds a sticky box wider than its scroller by its start, on either side' do
    {'ltr' => 0, 'rtl' => -200}.each do |dir, x|
      s = page(%(<div id="sc" style="overflow:auto;width:100px;height:50px;direction:#{dir}"><div style="width:900px"><div id="st" style="position:sticky;left:0;right:0;width:300px;height:20px;margin:0 100px"></div></div></div>))
      expect(s.evaluate_script("(sc.scrollLeft = #{dir == 'rtl' ? -160 : 160}, st.getBoundingClientRect().x)")).to eq(x), dir
    end
  end

  # …the ends being of the block's writing mode: the left edge of a vertical-rl one, the top of one whose lines run up.
  it 'holds an over-long sticky box by the start of the writing mode it is in' do
    {
      'vertical-rl;direction:ltr' => [-10, 10],
      'vertical-lr;direction:ltr' => [10, 10],
      'vertical-rl;direction:rtl' => [-10, -10],
      'vertical-lr;direction:rtl' => [10, -10]
    }.each do |mode, corner|
      s = page(%(<div id="sc" style="overflow:auto;width:100px;height:100px"><div style="writing-mode:#{mode};width:800px;height:800px"><div id="st" style="position:sticky;left:10px;right:20px;top:10px;bottom:20px;width:90px;height:90px;margin:250px"></div></div></div>))
      expect(s.evaluate_script('(sc.scrollLeft = sc.scrollTop = 300, (b => [b.x, b.y])(st.getBoundingClientRect()))')).to eq(corner), mode
    end
  end

  # The box's margins stay in its containing block with it.
  it 'keeps the margins of a sticky box in its containing block' do
    held = '<div style="height:200px"><div style="border-top:1px solid"></div><div id="st" style="position:sticky;top:0;height:20px;margin:10px 0 30px"></div></div>'
    expect(sticks_at(held, 190)).to eq(-40)
  end

  # A stuck box is its children's `offsetParent`, and carries them: their offsets in it are what they were.
  it 'leaves the offsets of what is in a stuck box as they were' do
    s = page('<div id="sc" style="overflow:auto;width:200px;height:100px"><div id="st" style="position:sticky;top:0;padding:5px"><p id="p" style="margin:0">x</p></div><div style="height:500px"></div></div>')
    expect(s.evaluate_script('(sc.scrollTop = 60, [st.offsetTop, p.offsetTop])')).to eq([60, 5])
  end

  # An INLINE box sticks as any other, all of its lines together, with what is in it — and a box sticky in it holds beside
  # what carries it, the inline boxes between them passed.
  it 'sticks an inline box' do
    across = '<div id="sc" style="overflow:auto;width:100px;height:60px"><div style="white-space:nowrap;width:400px;height:100px">' \
             'aaaa <span id="st" style="position:sticky;left:5px">bb</span> cccc</div></div>'
    expect(page(across).evaluate_script('(sc.scrollLeft = 100, st.getBoundingClientRect().x)')).to eq(5)
    down = '<div id="sc" style="overflow:auto;width:100px;height:60px"><div style="height:20px"></div><div style="height:130px">' \
           'aaa <span id="st" style="position:sticky;top:3px">bb bb bb bb <i id="in" style="display:inline-block;height:4px">b</i></span></div><div style="height:300px"></div></div>'
    s = page(down)
    lines, inside = s.evaluate_script('[[...st.getClientRects()].map(r => r.y), document.getElementById("in").getBoundingClientRect().y]')
    s.execute_script('sc.scrollTop = 60')
    by = 3 - lines.first
    expect(s.evaluate_script('[[...st.getClientRects()].map(r => r.y), document.getElementById("in").getBoundingClientRect().y]')).to eq([lines.map {|y| y + by }, inside + by])
    nested = '<div id="sc" style="overflow:auto;width:100px;height:60px"><div style="height:20px"></div><div style="height:130px"><div id="o" style="position:sticky;top:0;height:60px">' \
             '<span>x <b id="st" style="display:inline-block;position:sticky;top:10px;height:20px">bb</b></span></div></div><div style="height:300px"></div></div>'
    expect(page(nested).evaluate_script('(sc.scrollTop = 60, [o, st].map(e => e.getBoundingClientRect().y))')).to eq([0, 10])
    # …the text in it with it, and its margins held in the block it is in as well: 30 of them end it that much sooner.
    text = '<div id="sc" style="overflow:auto;width:200px;height:100px"><div style="height:200px"><p>aaaa</p>bb <span id="st" style="position:sticky;top:5px">cc</span></div>' \
           '<div style="height:600px"></div></div>'
    read = '(() => { const r = document.createRange(); r.selectNodeContents(st); return [st, r].map(e => e.getBoundingClientRect().y) })()'
    expect(page(text).evaluate_script("(sc.scrollTop = 90, #{read})")).to eq([5, 5])
    ends = [text, text.sub('top:5px', 'top:5px;margin:30px 0')].map {|html| page(html).evaluate_script('(sc.scrollTop = 199, st.getBoundingClientRect().bottom)') }
    expect(ends).to eq([17, -13])
  end

  # …within the scroller that scrolls it: none between a positioned box it is in and that one's containing block.
  it 'sticks a box to the scroller that scrolls it' do
    s = page('<div id="sc" style="overflow:auto;height:60px"><div style="position:absolute;top:30px;height:200px">' \
             '<u id="st" style="display:block;position:sticky;top:15px;height:9px"></u></div><div style="height:400px"></div></div>')
    at = 'st.getBoundingClientRect().y'
    expect(s.evaluate_script("(() => { const was = #{at}; sc.scrollTop = 40; return #{at} - was })()")).to eq(0)
  end

  # …each axis within the nearest that scrolls in it (CSS Positioned Layout 3 §3.4, "the nearest scroll container with a
  # matching scrollable axis"): Chrome 159's, where Firefox 162 takes the nearest for both.
  it 'sticks a box along each axis to the nearest scroller of that axis' do
    sticky = '<div style="width:600px;height:600px"><div id="st" style="position:sticky;left:0;top:0;width:20px;height:20px"></div></div>'
    at     = ->(inner, x, y) {
      s = page(%(<div id="sc" style="overflow:auto;width:100px;height:100px"><div style="#{inner}">#{sticky}</div><div style="width:600px;height:600px"></div></div>))
      s.evaluate_script("(sc.scrollTo(#{x}, #{y}), [st.getBoundingClientRect().x, st.getBoundingClientRect().y])")
    }
    expect(at.call('overflow:clip auto;width:400px;height:50px', 100, 20)).to eq([0, -20])
    expect(at.call('overflow:auto clip;width:80px;height:400px', 0, 100)).to eq([0, 0])
    expect(at.call('overflow:auto clip;width:80px;height:400px', 100, 100)).to eq([-100, 0])
  end

  # …beside what carries that one: the sticky box round a scroller across alone, or a fixed one, which the page's scrolling
  # leaves where it is. Chrome 159 and Firefox 162.
  it 'sticks a box in a scroller of one axis that is in a stuck or a fixed box' do
    across = '<div style="overflow:auto clip;width:200px;height:80px"><div style="width:600px;height:80px">' \
             '<div id="st" style="position:sticky;left:0;top:0;width:20px;height:20px"></div></div></div>'
    at     = ->(markup) { page(markup).evaluate_script('(scrollTo(0, 300), st.getBoundingClientRect().y)') }
    expect(at.call(%(<header style="position:sticky;top:0">#{across}</header>))).to eq(0)
    expect(at.call(%(<div style="position:fixed;top:10px">#{across}</div>))).to eq(10)
    expect(at.call('<div style="position:fixed;top:10px"><div id="st" style="position:sticky;top:0;height:20px"></div><p></p></div>')).to eq(10)
  end
end
