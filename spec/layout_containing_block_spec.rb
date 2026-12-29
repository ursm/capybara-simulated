# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# Which box an out-of-flow one is positioned against. Two rules were missing, and both are what a
# page's own JS reads back through `getComputedStyle`: a transformed (or filtered, or contained)
# ancestor is the containing block for the FIXED boxes inside it, not just the absolute ones — and
# a STICKY box's insets are measured against its scrollport rather than against the block that
# holds it. With neither, a fixed dropdown inside a transformed panel resolved its `10%` against
# the viewport.
#
# Every figure is Chrome 151-measured on this machine.
RSpec.describe 'containing blocks' do
  def page(markup)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head>
             <body style="margin:0;font:16px Arial">#{markup}</body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  def insets(session, id)
    session.evaluate_script(<<~JS)
      (cs => [cs.top, cs.left])(getComputedStyle(document.getElementById(#{id.inspect})))
    JS
  end

  # A transform takes a fixed box off the viewport: its percentages resolve against the transformed
  # element's PADDING box, exactly as an absolute box's do against its positioned ancestor.
  it 'gives a fixed box the transformed ancestor as its containing block' do
    s = page('<div style="transform:scale(1);position:absolute;width:600px;height:300px;padding:10px">' \
             '<div id="f" style="position:fixed;top:10%;left:10%;width:20px;height:10px"></div></div>')
    expect(insets(s, 'f')).to eq(['32px', '62px'])    # 10% of the 320x620 padding box
  end

  # …and so do the other things that contain: a filter, `contain`, a `will-change` naming one of
  # them — whatever the ancestor's own `position` is.
  it 'contains out-of-flow boxes for every containing property' do
    filtered = page('<div style="filter:blur(0);width:400px;height:200px;margin-top:400px">' \
                    '<div id="a" style="position:absolute;top:50%;left:25%;width:20px;height:10px"></div></div>')
    expect(insets(filtered, 'a')).to eq(['100px', '100px'])

    contained = page('<div style="contain:layout;width:400px;height:200px">' \
                     '<div id="a" style="position:absolute;top:50%;width:20px;height:10px"></div></div>')
    expect(insets(contained, 'a')).to eq(['100px', '0px'])

    willed = page('<div style="will-change:transform;width:400px;height:200px">' \
                  '<div id="a" style="position:fixed;top:25%;width:20px;height:10px"></div></div>')
    expect(insets(willed, 'a')).to eq(['50px', '0px'])

    # (…an inline box too where it is a filter, or the promise of one: Chrome and Firefox)
    %w[filter:blur(0) will-change:filter will-change:backdrop-filter].each do |style|
      inline = page(%(<div style="font:20px/30px Arial;margin-left:50px">HH<b style="#{style}">HH<i id="a" style="position:absolute;left:0;top:0;width:10px;height:5px"></i></b></div>))
      expect(inline.evaluate_script("document.getElementById('a').getBoundingClientRect().x").round).to eq(79), style
    end
  end

  # A sticky box's insets are the scrollport's, not its parent block's: `top: 10%` inside a 100px
  # block in a 200px scroll container is 20px.
  it 'measures a sticky inset against the scrollport' do
    s = page('<div style="overflow:hidden;width:400px;height:200px"><div style="height:100px">' \
             '<div id="s" style="position:sticky;top:10%">s</div></div></div>')
    expect(insets(s, 's')).to eq(['20px', 'auto'])
  end

  # …and the things that only LOOK like they contain do not: a property set to `none`, one
  # `will-change` doesn't name (`transform-origin` is not `transform`), a `contain` value that
  # contains something else, and a transform on a box that isn't transformable at all — a
  # non-replaced inline. Every one of these resolves against the positioned ancestor above it.
  it 'leaves out-of-flow boxes to the positioned ancestor otherwise' do
    inner = ->(style) {
      page(%(<div style="position:relative;width:400px;height:200px">
               <div style="#{style};width:100px;height:50px">
                 <div id="a" style="position:absolute;top:50%;left:25%;width:5px;height:5px"></div>
               </div></div>))
    }
    ['transform:none;filter:none', 'contain:size', 'will-change:opacity',
     'will-change:transform-origin', 'will-change:contain-intrinsic-size'].each do |style|
      expect(insets(inner.call(style), 'a')).to eq(['100px', '100px']), style
    end

    span = page('<div style="position:relative;width:400px;height:200px">' \
                '<span style="transform:scale(2)"><div id="a" style="position:absolute;top:50%;left:25%;' \
                'width:5px;height:5px"></div></span></div>')
    expect(insets(span, 'a')).to eq(['100px', '100px'])
  end

  # A fixed box with a containing block of its own is, for everything but its cascaded value, an
  # absolute one: it SCROLLS with that block, and the page can still hit-test it where it moved to.
  it 'scrolls a contained fixed box with its containing block' do
    s = page('<div style="height:3000px"><div style="height:100px"></div>' \
             '<div style="transform:translateX(0);width:300px;height:50px">' \
             '<div id="f" style="position:fixed;top:10px;left:10px;width:20px;height:20px"></div>' \
             '</div></div>')
    at = -> {
      s.evaluate_script(<<~JS)
        (r => Math.round(r.x) + ',' + Math.round(r.y))(document.getElementById('f').getBoundingClientRect())
      JS
    }
    expect(at.call).to eq('10,110')
    s.execute_script('scrollTo(0, 100)')
    expect(at.call).to eq('10,10')
    expect(s.evaluate_script("document.elementFromPoint(15, 15) === document.getElementById('f')")).to be true
  end

  # A sticky box with no SCROLLER over it measures against the viewport — the page is always one,
  # and `overflow: clip` is not (it clips and forbids scrolling, so the box sticks within whatever
  # scrolls around it). A scroller's own scrollport is its CONTENT box, padding and border excluded.
  it 'measures a sticky inset against the nearest scroller, else the viewport' do
    tenth = ->(s) { "#{(s.evaluate_script('innerHeight') * 0.1).round(4)}px" }

    clipped = page('<div style="overflow:clip;width:400px;height:100px">' \
                   '<div id="s" style="position:sticky;top:10%">s</div></div>')
    expect(insets(clipped, 's')).to eq([tenth.call(clipped), 'auto'])

    plain = page('<div style="height:2000px"><div id="s" style="position:sticky;top:10%">s</div></div>')
    expect(insets(plain, 's')).to eq([tenth.call(plain), 'auto'])

    padded = page('<div style="overflow:auto;width:400px;height:200px;padding:20px;border:5px solid">' \
                  '<div style="height:400px"><div id="s" style="position:sticky;top:10%">s</div>' \
                  '</div></div>')
    expect(insets(padded, 's')).to eq(['20px', 'auto'])
  end

  # An `rtl` block starts its children at the RIGHT edge — and an out-of-flow box's static position
  # follows the same flow on the INLINE axis only: it is still as far down the block as the flow had
  # reached, which overriding both axes lost.
  it 'starts an rtl block at the inline-start edge' do
    s = page('<div style="direction:rtl;width:400px"><div id="b" style="width:120px;height:10px"></div>' \
             '<div id="a" style="position:absolute;width:30px;height:10px"></div></div>')
    at = ->(id) {
      s.evaluate_script(<<~JS)
        (r => [Math.round(r.x), Math.round(r.y)])(document.getElementById(#{id.inspect}).getBoundingClientRect())
      JS
    }
    expect(at.call('b')).to eq([280, 0])
    expect(at.call('a')).to eq([370, 10])
  end

  # §10.3.3 balances an over-constrained block on the margin at its inline END — `margin-right` in
  # an `ltr` containing block, `margin-left` in an `rtl` one. So a block too wide for an `rtl`
  # container hangs off its LEFT edge, and one narrower than it still starts at the right.
  it 'balances an rtl block on its own inline axis' do
    x = ->(style) {
      s = page(%(<div style="direction:rtl;width:400px">
                   <div id="a" style="height:10px;#{style}"></div></div>))
      s.evaluate_script("Math.round(document.getElementById('a').getBoundingClientRect().x)")
    }
    expect(x.call('width:500px;margin:0 auto')).to eq(-100)
    expect(x.call('width:200px;margin:0 auto')).to eq(100)
    expect(x.call('width:200px;margin-left:auto;margin-right:20px')).to eq(180)
    expect(x.call('width:500px;margin-left:10px;margin-right:20px')).to eq(-120)
  end

  # A `display: contents` element generates NO box: it is nobody's containing block, it cannot
  # float, it establishes no formatting context — its children belong to the flow around it, and
  # margins collapse straight through it.
  it 'lays a display:contents wrapper out as no box at all' do
    s = page('<div style="width:400px"><div style="display:contents">' \
             '<div id="f" style="float:left;width:100px;height:40px"></div>' \
             '<div id="t" style="height:20px"></div></div></div>' \
             '<div style="width:400px"><div id="m1" style="height:10px;margin-bottom:40px"></div>' \
             '<div style="display:contents"><div id="m2" style="height:10px;margin-top:20px"></div>' \
             '</div></div>')
    box = ->(id) {
      s.evaluate_script(<<~JS)
        (r => [Math.round(r.y), Math.round(r.width)])(document.getElementById(#{id.inspect}).getBoundingClientRect())
      JS
    }
    expect(box.call('f')).to eq([0, 100])       # the float is the CHILD's, not the wrapper's
    expect(box.call('t')).to eq([0, 400])       # …and a sibling block runs under it, full width
    expect(box.call('m1')).to eq([20, 400])     # …so the block after it starts at the float's SIDE
    expect(box.call('m2')).to eq([70, 400])     # 20 + 10 + max(40, 20), collapsed through
  end

  # …and it reports no geometry of its own, which is what a page reads back. `<slot>` is
  # `display: contents`, so this is every web component's slot.
  it 'reports no box for a display:contents element' do
    s = page('<div style="width:400px"><div id="c" style="display:contents">' \
             '<div style="height:20px"></div></div></div>')
    expect(s.evaluate_script(<<~JS)).to eq([0, 0, 0, 0, nil])
      (e => [e.getClientRects().length, e.getBoundingClientRect().width,
             e.offsetWidth, e.offsetHeight, e.offsetParent])(document.getElementById('c'))
    JS
  end

  # The ROOT element is a box like any other here: positioned, it is its absolute descendants' containing block (CSS
  # Position 3 §2.1), and relative, it moves with everything in it. The driver used to take the viewport for the first
  # and ignore the second — and Bootstrap's sticky footer is exactly `html { position: relative; min-height: 100% }`
  # around a `bottom: 0` footer. Every figure is Chrome's at 1024 x 768, and Firefox's the same (at its own viewport).
  describe 'the root element' do
    def root_page(css, body)
      html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>#{css}</style></head><body>#{body}</body></html>)
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
      s.visit '/'
      s
    end

    def rects(session, *ids)
      session.evaluate_script(<<~JS)
        #{ids.to_json}.map(id => (r => [r.x, r.y, r.width, r.height].map(v => Math.round(v * 100) / 100))(
          id === 'html' ? document.documentElement.getBoundingClientRect() : document.getElementById(id).getBoundingClientRect()))
      JS
    end

    it 'places an absolute box against a positioned root' do
      foot = '<div style="height:50px">x</div><div id="t" style="position:absolute;bottom:0;left:0;width:10px;height:10px"></div>'
      expect(rects(root_page('html{position:relative}', foot), 't', 'html')).to eq([[0, 56, 10, 10], [0, 0, 1024, 66]])
      # …the sticky footer, at the foot of a root as tall as the viewport
      sticky = root_page('html{position:relative;min-height:100%} body{margin-bottom:60px}',
                         '<div style="height:50px">x</div><footer id="t" style="position:absolute;bottom:0;width:100%;height:60px"></footer>')
      expect(rects(sticky, 't')).to eq([[8, 708, 1024, 60]])
      # …against its PADDING box: margin 4, border 3, padding 7
      padded = root_page('html{position:relative;padding:7px;border:3px solid;margin:4px}',
                         '<div style="height:50px">x</div><div id="t" style="position:absolute;inset:0"></div>')
      expect(rects(padded, 't')).to eq([[7, 7, 1010, 80]])
      # …which its percentages resolve against too
      pct = root_page('html{position:relative;height:300px}', '<div id="t" style="position:absolute;top:50%;height:10%;width:10px"></div>')
      expect(rects(pct, 't')).to eq([[8, 150, 10, 30]])
      # …an absolutely positioned, a fixed and a sticky root alike
      abs = root_page('html{position:absolute;top:10px;left:20px;width:300px;height:200px;padding:3px;border:2px solid}',
                      '<div id="t" style="position:absolute;bottom:0;right:0;width:10px;height:10px"></div>')
      expect(rects(abs, 't')).to eq([[318, 208, 10, 10]])
      fixed = root_page('html{position:fixed;top:10px;left:20px;width:300px;height:200px}',
                        '<div id="t" style="position:absolute;bottom:0;right:0;width:10px;height:10px"></div>')
      expect(rects(fixed, 't')).to eq([[310, 200, 10, 10]])
      sticky_root = root_page('html{position:sticky;height:300px}', '<div id="t" style="position:absolute;bottom:0;width:10px;height:10px"></div>')
      expect(rects(sticky_root, 't')).to eq([[8, 290, 10, 10]])
      # …and below a root taller than the viewport, where the page scrolls
      tall = root_page('html{position:relative} body{height:2000px}', '<div id="t" style="position:absolute;bottom:0;height:10px;width:10px"></div>')
      expect(rects(tall, 't')).to eq([[8, 2006, 10, 10]])
      # …in the direction and writing mode the root USES, the body's (CSS Writing Modes 3 §8): `right` wins over `left`
      # under an `rtl` body, and under a `vertical-rl` one, whose block axis starts at the right
      over = '<div style="height:50px;width:50px">x</div><div id="t" style="position:absolute;left:10px;right:10px;width:100px;top:0;height:10px"></div>'
      expect(rects(root_page('html{position:relative}', over), 't')[0][0]).to eq(10)
      expect(rects(root_page('html{position:relative} body{direction:rtl}', over), 't')[0][0]).to eq(914)
      expect(rects(root_page('html{position:relative} body{writing-mode:vertical-rl}', over), 't')[0][0]).to eq(914)
    end

    # A transform or containment on the root contains even its FIXED boxes, as on any box; a filter does not — "unless the
    # element it applies to is document root element in the current browsing context" (Filter Effects 1 §5). Chrome
    # follows the text; Firefox (290) does not.
    it 'contains fixed boxes in a transformed root but not in a filtered one' do
      fixed = '<div id="t" style="position:fixed;bottom:0;width:10px;height:10px"></div>'
      transformed = root_page('html{transform:translateX(0);height:300px}', fixed)
      expect(rects(transformed, 't')).to eq([[8, 290, 10, 10]])
      expect(transformed.evaluate_script("document.getElementById('t').offsetParent.tagName")).to eq('HTML')
      filtered = root_page('html{filter:blur(0);height:300px}', fixed)
      expect(rects(filtered, 't')).to eq([[8, 758, 10, 10]])
      expect(filtered.evaluate_script("document.getElementById('t').offsetParent")).to be_nil
      # …nor does a `will-change` promising one (Chrome and Firefox both)
      promised = root_page('html{will-change:filter;height:300px}', fixed)
      expect(rects(promised, 't')).to eq([[8, 758, 10, 10]])
      expect(promised.evaluate_script("document.getElementById('t').offsetParent")).to be_nil
      contained = root_page('html{contain:layout;height:300px}', '<div id="t" style="position:absolute;bottom:0;width:10px;height:10px"></div>')
      expect(rects(contained, 't')).to eq([[8, 290, 10, 10]])
    end

    # A relative root moves, and everything in it, by its offsets — percentages of the initial containing block — but a
    # fixed box keeps to the viewport.
    it 'shifts a relative root and its content' do
      s = root_page('html{position:relative;top:10px;left:5px}', '<div id="t" style="height:50px">x</div>')
      expect(rects(s, 'html', 't')).to eq([[5, 10, 1024, 66], [13, 18, 1008, 50]])
      pct = root_page('html{position:relative;top:10%;left:10%}', '<div id="t" style="height:50px">x</div>')
      expect(rects(pct, 'html', 't')).to eq([[102.4, 76.8, 1024, 66], [110.4, 84.8, 1008, 50]])   # Chrome 102.39, 110.39
      # …which its resolved insets read back (Chrome: 76.7969px, -76.7969px)
      expect(pct.evaluate_script("(cs => [cs.top, cs.bottom])(getComputedStyle(document.documentElement))")).to eq(['76.8px', '-76.8px'])
      fixed = root_page('html{position:relative;top:10px}', '<div id="t" style="position:fixed;bottom:0;width:10px;height:10px"></div>')
      expect(rects(fixed, 'html', 't')).to eq([[0, 10, 1024, 8], [8, 758, 10, 10]])
    end

    # A body-level element's offsets are measured from the root's BORDER box — where CSSOM View would subtract the static
    # body's padding edge, and neither engine does (a `<p>` in the body is at 8, 8) — so a root moved by its margin and
    # a relative offset moves no offset. Chrome and Firefox: 11 and 8 for a `<p>` 41 down and 12 across, under a root 30
    # down and 4 across; 11 and 8 under a root only 20 down by its margin, with a 3px border; 0 and 0 for an absolute box
    # against the initial containing block under a root moved 20 down and 262 across.
    it 'measures a body-level offset from the root' do
      offsets = lambda {|css|
        s = root_page(css, '<p id="t" style="margin:0;height:5px"></p>')
        s.evaluate_script("(e => [e.offsetTop, e.offsetLeft])(document.getElementById('t'))")
      }
      expect(offsets.call('html{position:relative;top:10px;left:4px;margin-top:20px;border-top:3px solid}')).to eq([11, 8])
      expect(offsets.call('html{margin-top:20px;border-top:3px solid}')).to eq([11, 8])
      expect(offsets.call('')).to eq([8, 8])
      # …but an absolute box placed against the initial containing block is measured from that, which no root moves
      abs = root_page('html{margin:20px auto 0;width:500px}', '<div id="t" style="position:absolute;top:0;left:0;width:5px;height:5px"></div>')
      expect(abs.evaluate_script("(e => [e.offsetTop, e.offsetLeft])(document.getElementById('t'))")).to eq([0, 0])
    end

    # The Rust walk splices a subtree back from the last pass where nothing in it changed — but its out-of-flow boxes'
    # containing block can be outside it, the root's included, and the root's `position` is no change inside it. Each
    # step is checked against a walk with nothing kept (`verifyLayoutReuse` throws on a difference).
    it 'places a kept subtree against the root as it is now', engine_global: true do
      s = root_page('body{margin:0} html{position:relative}',
                    '<div id="g" style="height:50px"></div><div><p>x</p><div id="t" style="position:absolute;bottom:0;width:10px;height:10px"></div></div>')
      s.execute_script('RustyRacer.steps.verifyLayoutReuse(true)')
      y = -> { rects(s, 't')[0][1] }
      expect(y.call).to eq(90)                    # 50 + the paragraph's 16 + 18 + 16, less 10
      s.execute_script("document.documentElement.style.position = 'static'")
      expect(y.call).to eq(758)
      s.execute_script("document.documentElement.style.position = ''")
      expect(y.call).to eq(90)
      s.execute_script("document.getElementById('g').style.height = '100px'")
      expect(y.call).to eq(140)
      # (…and with a record more before it, so that every index in it moves but the root's)
      s.execute_script(%(document.getElementById('g').innerHTML = '<div style="height:10px"></div>'))
      expect(y.call).to eq(140)
      s.execute_script("document.getElementById('t').parentNode.style.position = 'relative'")
      expect(y.call).to eq(124)                   # its parent's foot, the paragraph's margin passed out of it
      s.execute_script("document.getElementById('t').parentNode.style.paddingBottom = '5px'")
      expect(y.call).to eq(145)                   # …and kept in by a padding: 100 + 16 + 18 + 16 + 5, less 10

      # …and one subtree holding a box placed against the root and one in the TOP LAYER, placed against the viewport
      # whatever contains it, which no one answer about its ancestors can keep
      mixed = root_page('body{margin:0} html{position:relative} [popover]{position:absolute;margin:0;padding:0;border:0;top:0;width:5px;height:5px}',
                        '<div id="g" style="height:50px"></div><div><div id="t" style="position:absolute;bottom:0;width:10px;height:10px"></div><div id="pop" popover></div></div>')
      mixed.execute_script("RustyRacer.steps.verifyLayoutReuse(true); document.getElementById('pop').showPopover()")
      at = -> { rects(mixed, 't')[0][1] }
      expect(at.call).to eq(40)
      mixed.execute_script("document.documentElement.style.position = 'static'")
      expect(at.call).to eq(758)
    end
  end
end
