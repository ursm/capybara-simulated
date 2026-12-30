# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The TOP LAYER (CSS Position 4 §3): a modal dialog and a showing popover are laid out as the root's siblings, not where
# they sit in the document. Each one's containing block is the viewport (a fixed one) or the initial containing block (an
# absolute one), whatever transformed, filtered or contained ancestor it is inside. No ancestor clips it, transforms it,
# fades it or stacks it. Its static position is the containing block's corner. It and its `::backdrop` paint over the
# whole root stacking context in the order they went into the top layer, and the hit test agrees (§4). Until this was
# modelled, a modal dialog was just `position: fixed`: a 100 x 50 `transform: scale(1); overflow: hidden` parent made it
# its containing block and clipped it, so the dialog reported a 62px-wide rect at 29, 29.
#
# Each figure is Chrome's, measured headless (`--headless=new --window-size=1024,855`, so a 1024 x 768 viewport, as this
# driver's) with the specs' own fonts. Firefox agrees on every figure except the ones noted.
RSpec.describe 'the top layer' do
  def session(body, script)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>body{margin:0;font:16px monospace}</style></head>
             <body>#{body}<script>#{script}</script></body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    s.visit '/'
    s
  end

  # `#t`'s border box, its offsets (and offsetParent's id or tag), its computed `position` and `display`, and what the
  # hit test finds at a point 5px into it (or its middle, if it is smaller) — the topmost, then all of them.
  def read(s, at: nil)
    s.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), r = t.getBoundingClientRect(), cs = getComputedStyle(t);
        const name = (e) => e && (e.id || e.localName);
        const [x, y] = #{at ? at.to_json : 'null'} || [r.x + Math.min(r.width / 2, 5), r.y + Math.min(r.height / 2, 5)];
        return {
          rect:   [r.x, r.y, r.width, r.height].map((v) => Math.round(v * 100) / 100),
          offset: [t.offsetLeft, t.offsetTop, t.offsetWidth, t.offsetHeight, name(t.offsetParent)],
          style:  [cs.position, cs.display, cs.top, cs.left],
          hit:    name(document.elementFromPoint(x, y)),
          hits:   document.elementsFromPoint(x, y).map(name)
        };
      })()
    JS
  end

  it 'lays a modal dialog out against the viewport, whatever transformed, clipping parent it is in' do
    s = session('<div style="transform:scale(1);overflow:hidden;width:100px;height:50px;margin:10px">' \
                '<dialog id="t" style="padding:0;border:0">hello world</dialog></div>', 't.showModal()')
    got = read(s)
    expect(got['rect'][0]).to be_within(0.05).of(459.19)
    expect(got['rect'][1]).to eq(373)
    expect(got['rect'][2]).to be_within(0.05).of(105.61)
    expect(got['rect'][3]).to eq(22)
    expect(got['offset']).to eq([459, 373, 106, 22, nil])
    expect(got['style']).to eq(%w[fixed block 0px 0px])
    expect(got['hits']).to eq(%w[t html])
  end

  it 'lays a popover out against the viewport, unmoved by a translated, translucent parent' do
    s = session('<div style="transform:translate(30px,40px);overflow:hidden;width:100px;height:50px;opacity:.5">' \
                '<div id="t" popover style="width:120px;height:60px;padding:0;border:0">p</div></div>', 't.showPopover()')
    got = read(s)
    expect(got['rect']).to eq([452, 354, 120, 60])
    expect(got['offset']).to eq([452, 354, 120, 60, nil])
    expect(got['hits']).to eq(%w[t html])
  end

  it "sizes a modal dialog's percentages against the viewport" do
    s = session('<div style="position:fixed;inset:0;z-index:2147483647;background:red" id="cover"></div>' \
                '<div style="transform:scale(1);overflow:hidden;width:100px;height:50px">' \
                '<dialog id="t" style="width:200px;height:100px;padding:0;border:0">x</dialog></div>', 't.showModal()')
    got = read(s)
    expect(got['rect']).to eq([412, 334, 200, 100])
    # …and paints it over a `z-index: 2147483647` box, which the modal dialog makes inert anyway
    expect(got['hit']).to eq('t')
  end

  # A specified position other than absolute or fixed computes to absolute, and its static position is zero (§3.1):
  # Firefox takes the static position where the flow puts it — 0, 100 here, and 305, 206 for the popover below — and
  # Chrome follows the spec.
  it 'computes a static or relative position to absolute, at the initial containing block' do
    static = read(session('<div style="position:relative;left:50px;top:20px;width:300px"><dialog id="t" ' \
                          'style="position:static;width:100px;height:40px;padding:0;border:0;margin:0">s</dialog></div>', 't.showModal()'))
    expect(static['rect']).to eq([0, 0, 100, 40])
    expect(static['style']).to eq(%w[absolute block 0px 0px])

    relative = read(session('<div style="height:100px"></div><div style="position:relative;width:300px"><dialog id="t" ' \
                            'style="position:relative;inset:auto;width:100px;height:40px;padding:0;border:0;margin:0">s</dialog></div>', 't.showModal()'))
    expect(relative['rect']).to eq([0, 0, 100, 40])
    expect(relative['style']).to eq(%w[absolute block 0px 0px])
  end

  # The body is an absolute top layer element's offsetParent: none of its ancestors is its containing block, and CSSOM
  # View's walk ends at the body (Firefox). Chrome answers none, as it does for a fixed box.
  it "gives an absolute one the body as its offsetParent, a fixed one none" do
    absolute = read(session('<div style="position:relative;left:50px"><dialog id="t" style="position:absolute;inset:auto;' \
                            'left:10px;top:20px;width:10px;height:10px;padding:0;border:0;margin:0"></dialog></div>', 't.showModal()'))
    expect(absolute['offset']).to eq([10, 20, 10, 10, 'body'])
    fixed = read(session('<div style="transform:scale(1)"><dialog id="t" style="padding:0;border:0"></dialog></div>', 't.showModal()'))
    expect(fixed['offset'][4]).to be_nil
  end

  it 'gives a `display: contents` one a box' do
    got = read(session('<div style="width:300px"><dialog id="t" style="display:contents">c</dialog></div>', 't.showModal()'))
    expect(got['rect'][2]).to be_within(0.05).of(47.61)
    expect(got['rect'][3]).to eq(60)
    expect(got['style'][0..1]).to eq(%w[fixed block])
  end

  # …at the corner the initial containing block's inline axis starts from: its right in an rtl document.
  it 'takes the static position at the right of an rtl initial containing block' do
    html = '<div style="position:relative;width:300px"><dialog id="t" ' \
           'style="position:static;width:100px;height:40px;padding:0;border:0;margin:0 7px">s</dialog></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [%(<!DOCTYPE html><html dir="rtl"><body style="margin:0">#{html}</body></html>)]] })
    s.visit '/'
    s.execute_script 'document.getElementById("t").showModal()'
    expect(read(s)['rect']).to eq([917, 0, 100, 40])
  end

  # An absolute one is the root's scrollable overflow, not that of the scroller it sits in, and scrolling into view
  # moves no ancestor of it: no scroll of one would move it.
  it "counts in the root's scrollable overflow and scrolls no ancestor into view" do
    s = session('<div id="s" style="overflow:auto;height:100px;width:200px"><div style="height:1000px"></div>' \
                '<div id="t" popover="manual" style="position:absolute;inset:auto;top:2000px;left:0;width:10px;height:34px;margin:0;padding:0;border:0"></div></div>',
                't.showPopover()')
    expect(s.evaluate_script('[s.scrollHeight, document.documentElement.scrollHeight]')).to eq([1000, 2034])
    # …as far as it lets its own content show: a popover clips what overflows it (Chrome: the page stays 768 tall)
    s = session('<div id="t" popover="manual" style="position:absolute;inset:auto;top:100px;left:0;width:50px;height:50px;margin:0;padding:0;border:0">' \
                '<div style="height:3000px"></div></div>', 't.showPopover()')
    expect(s.evaluate_script('document.documentElement.scrollHeight')).to eq(768)

    s = session('<div style="height:300px"></div><div id="s" style="overflow:auto;height:100px;width:200px"><div style="height:1000px"></div>' \
                '<dialog id="d" style="padding:0;border:0;width:50px;height:20px"><button id="b">x</button></dialog>' \
                '<div id="p" popover="manual" style="position:absolute;inset:auto;top:1200px;left:0;width:10px;height:10px;margin:0;padding:0;border:0"></div></div>' \
                '<div style="height:3000px"></div>', '')
    expect(s.evaluate_script('(d.showModal(), b.scrollIntoView(), [s.scrollTop, scrollY])')).to eq([0, 0])
    expect(s.evaluate_script('(d.close(), p.showPopover(), p.scrollIntoView(), [s.scrollTop, scrollY])')).to eq([0, 1200])
  end

  it 'leaves an absolute one where the page scroll puts it, whatever scroller it is in' do
    got = read(session('<div id="s" style="overflow:auto;height:100px;width:200px"><div style="height:1000px"><dialog id="t" ' \
                       'style="position:absolute;inset:auto;left:10px;top:100px;width:50px;height:20px;padding:0;border:0;margin:0">z</dialog></div></div>',
                       's.scrollTop = 300; t.showModal()'))
    expect(got['rect']).to eq([10, 100, 50, 20])
  end

  it 'is laid out in place again once it leaves the top layer' do
    got = read(session('<div style="transform:scale(1);overflow:hidden;width:100px;height:50px;margin:10px">' \
                       '<dialog id="t" style="padding:0;border:0">hello</dialog></div>', 't.showModal(); t.close(); t.show()'))
    expect(got['rect'][0]).to be_within(0.05).of(35.98)
    expect(got['rect'][1]).to eq(10)
    expect(got['rect'][2]).to be_within(0.05).of(48.02)
    expect(got['rect'][3]).to eq(22)
    expect(got['offset']).to eq([26, 0, 48, 22, 'div'])
    expect(got['hits']).to eq(%w[t div body html])
  end

  # The root in the top layer is no content of its own: its scrolling area once counted itself, and the screenshot — which
  # measures it — ran the process out of stack.
  it 'measures and paints a page whose root is a showing popover' do
    s = session('<p>hi</p>', 'document.documentElement.popover = "manual"; document.documentElement.showPopover()')
    expect(s.evaluate_script('[document.documentElement.matches(":popover-open"), document.documentElement.scrollWidth, document.documentElement.scrollHeight]'))
      .to eq([true, 1024, 768])
    expect(s.driver.browser.screenshot_png).to start_with("\x89PNG".b)
  end

  # …which is as large as its content and centred, as any popover (Chrome and Firefox: 64 by 64, its padding and borders
  # around the content, in the middle of the viewport).
  it 'shrinks a root that is a showing popover to its content' do
    s = session('<div id="t" style="width:50px;height:50px"></div>', 'document.documentElement.popover = "manual"; document.documentElement.showPopover()')
    rects = '[document.documentElement, t].map((el) => { const r = el.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })'
    expect(s.evaluate_script(rects)).to eq([[480, 352, 64, 64], [487, 359, 50, 50]])
    s.execute_script('document.documentElement.style.width = "min-content"; document.documentElement.style.height = "auto"')
    expect(s.evaluate_script(rects)).to eq([[480, 0, 64, 768], [487, 7, 50, 50]])
  end

  # …placed as any box of `position: fixed` is, in the principal writing mode's frame, and over-constrained on the side its
  # direction ends at; a body orthogonal to it is as long as its content, and not the viewport (Chrome and Firefox, each).
  it 'places a root that is a showing popover by its writing mode and direction' do
    s = session('<div style="width:50px;height:30px"></div>', 'document.body.style.margin = 0; document.documentElement.popover = "manual"; document.documentElement.showPopover()')
    placed = ->(html, body = '') {
      s.evaluate_script("(() => { document.documentElement.style.cssText = '#{html}'; document.body.style.cssText = 'margin:0;#{body}'; const r = document.documentElement.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()")
    }
    centred = [480, 362, 64, 44]
    expect(['writing-mode:vertical-rl', 'writing-mode:vertical-lr', 'direction:rtl'].map(&placed)).to eq([centred] * 3)
    expect(placed.call('writing-mode:vertical-lr;left:10px;right:auto')).to eq([10, 362, 64, 44])
    expect(placed.call('direction:rtl;margin:0')).to eq([960, 0, 64, 44])
    expect(placed.call('writing-mode:vertical-rl;direction:rtl;margin:0')).to eq([960, 724, 64, 44])
    expect(placed.call('writing-mode:vertical-rl', 'writing-mode:horizontal-tb')).to eq(centred)
    expect(placed.call('', 'writing-mode:vertical-rl')).to eq(centred)
  end

  # A fixed box inside one is contained by none of the top layer element's own ancestors (the transformed, clipping
  # parent), and an absolute one by the top layer element itself.
  it 'contains what is inside it as the root does' do
    fixed = read(session('<div style="transform:translateX(100px);overflow:hidden;width:20px;height:20px"><dialog id="d" ' \
                         'style="padding:0;border:0;width:50px;height:50px"><div id="t" style="position:fixed;left:5px;top:6px;' \
                         'width:10px;height:10px"></div></dialog></div>', 'd.showModal()'))
    expect(fixed['rect']).to eq([5, 6, 10, 10])
    expect(fixed['hits']).to eq(%w[t d html])

    absolute = read(session('<div style="position:relative;left:300px;top:200px;transform:scale(2)"><div id="d" popover="manual" ' \
                            'style="position:absolute;inset:auto;margin:0;padding:0;border:0;width:50px;height:50px"><div id="t" ' \
                            'style="position:absolute;left:5px;top:6px;width:10px;height:10px"></div></div></div>', 'd.showPopover()'))
    expect(absolute['rect']).to eq([5, 6, 10, 10])
    expect(absolute['offset']).to eq([5, 6, 10, 10, 'd'])
    expect(absolute['hits']).to eq(%w[t d html])
  end

  describe 'paint order' do
    it 'paints a popover over a `z-index: 99999` box' do
      got = read(session('<div style="position:relative;z-index:99999;width:1024px;height:768px" id="cover"></div>' \
                         '<div id="t" popover="manual" style="width:100px;height:100px;padding:0;border:0">p</div>', 't.showPopover()'))
      expect(got['hits']).to eq(%w[t cover body html])
    end

    # …in the order they went in, not the tree's: a popover inside a dialog is under it when shown first.
    it 'stacks its elements in the order they went in' do
      shapes = '<dialog id="d" style="width:300px;height:300px;padding:0;border:0"><div id="t" popover="manual" ' \
               'style="width:100px;height:100px;padding:0;border:0">p</div></dialog>'
      expect(read(session(shapes, 't.showPopover(); d.showModal()'))['hits']).to eq(%w[d t html])
      expect(read(session(shapes, 'd.showModal(); t.showPopover()'))['hits']).to eq(%w[t d html])
    end

    it "takes a hit on a modal dialog's backdrop, and lets one through that is `pointer-events: none`" do
      body = '<div id="cover" style="width:1024px;height:768px"></div><dialog id="t" style="padding:0;border:0;width:50px;height:50px">x</dialog>'
      expect(read(session(body, 't.showModal()'), at: [1000, 700])['hit']).to eq('t')
      expect(read(session("<style>dialog::backdrop{pointer-events:none}</style>#{body}", 't.showModal()'), at: [1000, 700])['hit']).to eq('html')
    end

    # …which is where its own insets, size, margins, padding and borders put it, the viewport scrolled or not: Chrome 159 and
    # Firefox 162.
    it "takes a hit on a `::backdrop` smaller than the viewport, and none beside it" do
      css = '<style>dialog::backdrop{inset:50px auto auto 50px;width:100px;height:20%;padding:3px;border:2px solid;margin:5px}</style>'
      s = session("#{css}<div style='height:3000px'></div><dialog id=t style='top:400px'>x</dialog>", 't.showModal()')
      hits = -> { [54, 56, 164, 166].map {|x| read(s, at: [x, 60])['hit'] } }
      expect(hits.()).to eq(%w[html t t html])
      s.execute_script('scrollTo(0, 40)')
      expect(hits.()).to eq(%w[html t t html])
    end

    # …turned, scaled and rounded as any box, and as tall as its `aspect-ratio` makes it: Chrome 159, Firefox 162.
    it "takes a hit on a `::backdrop` where its transforms, its corners and its ratio leave it" do
      hits = lambda {|css, *points|
        s = session("<style>dialog::backdrop{inset:0 auto auto 0;width:200px;height:100px;#{css}}</style><dialog id=t style='top:400px'>x</dialog>", 't.showModal()')
        points.map {|at| read(s, at:)['hit'] == 't' }
      }
      expect(hits.('transform:translate(300px)', [250, 50], [350, 50])).to eq([false, true])
      expect(hits.('transform:rotate(90deg)', [20, 50], [100, 120])).to eq([false, true])
      expect(hits.('translate:300px;scale:.5', [310, 50], [400, 50], [460, 50])).to eq([false, true, false])
      expect(hits.('scale:0', [100, 50])).to eq([false])
      expect(hits.('border-radius:50%', [5, 5], [100, 50])).to eq([false, true])
      expect(hits.('height:auto;aspect-ratio:1/2', [100, 350], [100, 410])).to eq([true, false])
      expect(hits.('inset:0;width:auto;aspect-ratio:3/1', [250, 50], [350, 50])).to eq([true, false])
      expect(hits.('inset:anchor(--none top, 100px) auto auto 0', [100, 50], [100, 150])).to eq([false, true])
    end

    # A modal dialog blocks the popover shown before it: inert, it is hit nowhere.
    it 'hits nothing a modal dialog makes inert under it' do
      got = read(session('<div id="p" popover="manual" style="width:200px;height:200px;padding:0;border:0">p</div>' \
                         '<dialog id="t" style="width:100px;height:100px;padding:0;border:0">d</dialog>', 'p.showPopover(); t.showModal()'),
                 at: [420, 300])
      expect(got['hits']).to eq(%w[t html])
    end
  end
end
