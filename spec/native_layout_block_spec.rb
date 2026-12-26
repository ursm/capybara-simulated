# frozen_string_literal: true
# Native layout, block flow — each shape held to its recorded golden. It started as L1's invariant, "a pure
# block-flow page — explicit heights, no inline text, no float, no abspos", and that is no longer what the
# file says: floats, abspos, inline runs, atomics and mixed blocks all have examples below, because each was
# ported in turn and belongs beside the block one.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'
require_relative 'support/engine_global'

# Two shapes the JS walk once refused, kept as shapes the layout has to place: an inline-block holding a box of a VENDOR
# `position` (`-webkit-sticky`, which declaration validation keeps), and an `inline-table` whose only column has no row
# under it.
STICKY_ATOMIC = '<span style="display:inline-block"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</span>'
COLUMN_ONLY_INLINE_TABLE = '<div>a<table style="display:inline-table"><colgroup><col style="width:30px"></colgroup></table></div>'

RSpec.describe 'native layout L1 block-flow', engine_global: true do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  # `app` is a whole document of the caller's own, where the shape is the body element itself.
  def expect_layout(body, app: page(body)) = expect_layout_golden(body, app:)

  def session_for(body)
    session = simulated_session(page(body))
    session.visit '/'
    session
  end

  # The BODY with its own margin and padding. Every other example here — and every sweep and corpus page — says
  # `margin: 0` on the body, which is exactly how the native pass taking the body's margins off TWICE went
  # unseen while being wrong on nearly every real page: the body's OWN width went in as the root's containing
  # block, and native subtracted the margins from it again — 992 where Chrome says 1008 under the UA's 8px. The
  # same missing basis resolved the body's percentage padding against the body's width: `padding: 0 10%` in an
  # 800px viewport put the content at 96 where Chrome puts it at 100. And the body kept a sizing path of its
  # own — declared width, and a margin read that fell back to 8px for whatever it could not resolve — so
  # `margin: 0 auto` was 1008 wide where native and Chrome say 1024, and `max-width` / `min-width` were
  # ignored. It is sized like any block in flow now.
  # A `<link>` or `<meta>` written in the BODY is `display: none` from the UA stylesheet — no box, and nothing
  # in the flow. It was neither an author rule (the hide cascade resolves those) nor one of the tags the
  # visibility walk knows by name, so the layout flowed it: it separated two margins that should have
  # collapsed through it, and ended a line the text should have carried on. The UA's own display is part of the
  # hide cascade. Chrome's figures.
  it 'flows nothing for a child the UA stylesheet hides' do
    [
      ['<div style="height:10px;margin-bottom:20px">a</div><link rel="stylesheet"><div id="g" style="height:10px;margin-top:30px">b</div>', [40, 10]],
      ['<div style="height:10px;margin-bottom:20px">a</div><meta name="x"><div id="g" style="height:10px;margin-top:30px">b</div>',        [40, 10]],
      # …and the same shape with nothing between the two blocks, which is what the margins collapse to
      ['<div style="height:10px;margin-bottom:20px">a</div><div id="g" style="height:10px;margin-top:30px">b</div>',                       [40, 10]]
    ].each do |body, chrome_box|
      session = session_for(%(<div style="width:300px">#{body}</div>))
      box = session.evaluate_script("(b => [b.y, b.height])(document.getElementById('g').getBoundingClientRect())")
      expect(box).to eq(chrome_box), "#{body}: #{box.inspect}, Chrome #{chrome_box.inspect}"
    end
    # …and it is no line breaker either: `aaa<meta>bbb` is ONE line of 18, not two of it.
    session = session_for(%(<div style="width:300px" id="g">aaa<meta name="x">bbb</div>))
    expect(session.evaluate_script("document.getElementById('g').getBoundingClientRect().height")).to eq(18)
  end

  it 'lays out the body against the root, under the UA margin and its own' do
    ['', ' style="margin:20px"', ' style="margin:20px;padding:0 10%"', ' style="margin:0 5%"',
     ' style="margin:0 auto"', ' style="max-width:600px;margin:0 auto"', ' style="margin:0 5%;max-width:500px"',
     ' style="min-width:1200px"', ' style="margin-left:auto"'].each do |attr|
      html = %(<!doctype html><html><head><meta charset="utf-8"></head><body#{attr}><div id="d" style="margin:0 7px">x</div><p>p</p></body></html>)
      expect_layout(html, app: Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app)
    end
    # …and the percentage padding resolves against the viewport-wide root, as Chrome's does
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:20px;padding:0 10%"><div id="d">x</div></body></html>)
    session = simulated_session(Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app)
    session.current_window.resize_to(800, 600)
    session.visit '/'
    expect(session.evaluate_script("(() => { const r = document.getElementById('d').getBoundingClientRect(); return [r.x, r.width]; })()"))
      .to eq([100, 600])
  end

  # The ROOT element's auto height is its content's: the body's box and the margins it does not collapse away, since the
  # root's own do not collapse (§8.3.1) — native lays the page out FROM the root element, so it is just that block's
  # height. Chrome's figures, shape by shape, over what reaches the body's bottom margin: a last child's and grandchild's,
  # the body's own padding, height and border stopping it, negative margins, an empty child collapsing through (one
  # collapsed 60, where the JS layout counted the run twice, 120), an out-of-flow, floated or box-less last child.
  it 'gives the root the height its content takes' do
    [
      ['p{margin:0 0 40px}', '<p>a</p><div style="margin-bottom:70px"><div style="margin-bottom:90px">x</div></div>', 174],
      ['body{padding-bottom:3px}', '<div style="margin-bottom:50px">x</div>', 87],
      ['body{height:100px;margin-bottom:20px}', '<div style="margin-bottom:50px">x</div>', 128],
      ['html{height:400px} body{height:50%;margin-bottom:20px}', '<div style="margin-bottom:50px">x</div>', 400],
      ['body{min-height:10px;margin-bottom:20px}', '<div style="margin-bottom:50px">x</div>', 76],
      ['body{border-bottom:1px solid}', '<div style="margin-bottom:50px">x</div>', 85],
      ['body{margin-bottom:-5px}', '<div style="margin-bottom:-30px">x</div><div style="margin-bottom:12px"></div>', 8],
      ['', '<div style="margin:30px 0 60px"></div>', 60],
      ['', '<div style="margin-bottom:50px">x</div><div style="position:absolute">y</div>', 76],
      ['', '<div style="margin-bottom:50px">x</div><div style="float:left;height:300px;margin-bottom:9px">y</div>', 385],
      ['', '<div style="margin-bottom:50px">x</div><div style="display:contents"><div style="margin-bottom:77px">z</div></div>', 171]
    ].each do |css, body, chrome|
      html = %(<!doctype html><html><head><meta charset="utf-8"><style>#{css}</style></head><body>#{body}</body></html>)
      session = simulated_session(Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app)
      session.visit '/'
      height, passes = session.evaluate_script(<<~JS)
        (() => {
          const count = () => RustyRacer.steps.nativeLayoutStats().rust;
          const passes = count();
          document.body.appendChild(document.createComment(''));
          return [document.documentElement.getBoundingClientRect().height, count() - passes];
        })()
      JS
      expect(passes).to eq(1), "#{css} #{body}: native did not lay the page out"
      expect(height).to eq(chrome), "#{css} #{body}: root #{height}, Chrome #{chrome}"
    end
  end

  # …and a body of ANY box the root element can hold, laid out by native as it is: the pass starts at the root element,
  # so the body is one more child, where a body-rooted pass declined every one of these as a root it could not place
  # ("root unsupported"). Chrome's widths for a `<p>` beside a 50px block in it.
  it 'lays out a body of any display or position' do
    {
      'display:inline-block' => 50, 'position:absolute' => 50, 'position:fixed' => 50, 'float:left' => 50,
      'display:contents' => 1024
    }.each do |css, chrome|
      html = %(<!doctype html><style>body{#{css}}</style><body><p id="p">x</p><div style="width:50px">y</div></body>)
      session = simulated_session(Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html'}, [html]] } }.to_app)
      session.visit '/'
      width, fell_back = session.evaluate_script(<<~JS)
        [document.getElementById('p').getBoundingClientRect().width, Object.keys(RustyRacer.steps.nativeLayoutStats().rustFellBack)]
      JS
      expect(fell_back).to eq([]), css
      expect(width).to eq(chrome), css
    end
  end

  it 'matches on stacked blocks with explicit heights' do
    expect_layout(<<~HTML)
      <div style="height:50px"></div>
      <div style="height:30px"></div>
      <div style="height:auto"><div style="height:20px"></div><div style="height:25px"></div></div>
    HTML
  end

  it 'matches with margins, padding, borders, and box-sizing (margin collapsing)' do
    expect_layout(<<~HTML)
      <div style="height:40px;margin:10px 0;padding:5px;border:2px solid #000"></div>
      <div style="box-sizing:border-box;width:200px;height:60px;padding:8px;border:3px solid #000">
        <div style="height:20px;margin-left:15px"></div>
      </div>
    HTML
  end

  it 'matches complex collapsing: adjacent margins, closed edges, empty block, nesting' do
    expect_layout(<<~HTML)
      <div style="margin-bottom:30px;height:20px"></div>
      <div style="margin-top:10px;height:20px"></div>
      <div style="margin:15px 0"></div>
      <div style="padding-top:1px;margin-top:25px">
        <div style="margin-top:40px;height:20px"></div>
      </div>
      <div style="margin-top:12px">
        <div style="margin-top:8px;height:20px"></div>
      </div>
    HTML
  end

  it 'matches declared-zero-height and wrapped collapse-through' do
    expect_layout(<<~HTML)
      <div style="height:40px;margin-bottom:12px"></div>
      <div style="height:0;margin:18px 0"></div>
      <div style="height:25px;margin-top:6px"></div>
      <div style="margin:22px 0"><div style="margin:0"></div></div>
      <div style="height:15px;margin-top:9px"></div>
    HTML
  end

  it 'matches a BFC wrapper keeping its child margin inside (no collapse-through the BFC)' do
    # overflow:hidden establishes a block formatting context, so the inner div's margin-top does NOT
    # collapse out of the wrapper (§8.3.1) — the child sits 30px down inside a 40px-tall wrapper.
    expect_layout(<<~HTML)
      <div style="overflow:hidden;margin-top:20px">
        <div style="margin-top:30px;height:10px"></div>
      </div>
      <div style="height:15px"></div>
    HTML
  end

  it 'matches percentage and clamped widths' do
    expect_layout(<<~HTML)
      <div style="width:60%;height:30px"></div>
      <div style="width:50%;max-width:120px;height:20px"></div>
      <div style="width:100px;min-width:300px;height:20px"></div>
    HTML
  end

  it 'matches box-sizing:border-box whose border+padding exceed the declared size (border box floored at its edges)' do
    expect_layout(<<~HTML)
      <div style="box-sizing:border-box;width:100px;height:20px;border:10px solid;padding:5px">x</div>
      <div style="box-sizing:border-box;width:15px;height:60px;border:10px solid;padding:5px"></div>
    HTML
  end

  # A display with no arm of its own — `ruby`, `math`, `flow`, an orphan `table-column` — is laid out as a plain block.
  # (The WebKit pair are no such displays: spec/webkit_box_spec.rb, spec/line_clamp_spec.rb.)
  it 'lays out a display with no arm of its own as a plain block' do
    %w[ruby math flow table-column].each do |display|
      expect_layout(%(<div style="width:200px;font:16px monospace">lead <div style="display:#{display};padding:0 5%">aa bb</div> tail</div>))
    end
  end

  # A PERCENTAGE relative inset goes over as its `px + frac` pair and native resolves it against the containing
  # block it lays the box out in. Native and Chrome: 30/20
  # in a 300x200 block; a `top: 10%` of an INDEFINITE height resolves to nothing and `bottom: 4px` is used (-4) —
  # and so does a `top: 0%` or a `calc(0% + 5px)`, whose fraction is zero but which is a percentage all the same
  # (-10, -3; native read a zero fraction as "no percentage" and said 0 and 5); an over-constrained pair keeps the
  # rtl flow's `right` (-15); a linear `calc()` on an atomic, 60.99 / -5 (Chrome 61: the text before it is 28 wide
  # there, 27.99 here). …and a COMPARISON function travels as its program and resolves against the same block:
  # `max(5%, 30px)` 30, an rtl `right: min(5%, 30px)` -15, a `top: clamp(5px, 10%, 12px)` 12
  # of 200, `bottom: max(10px, 20%)` -40, a `top: max(10px, 20%)` of an INDEFINITE height nothing, and a `right`
  # whose bounds CROSS negated after its clamp (-40: `clamp()`'s minimum wins, then the sign) — Chrome's figures.
  it 'resolves a percentage relative inset natively, against the box native lays the parent out as' do
    {
      '<div style="width:300px;height:200px"><div id="m" style="position:relative;left:10%;top:10%;height:20px">b</div></div>'                                   => [30, 20],
      '<div style="width:300px"><div id="m" style="position:relative;top:10%;bottom:4px;height:20px">b</div></div>'                                              => [0, -4],
      '<div style="width:300px"><div id="m" style="position:relative;top:0%;bottom:10px;height:20px">b</div></div>'                                              => [0, -10],
      '<div style="width:300px"><div id="m" style="position:relative;top:calc(0% + 5px);bottom:3px;height:20px">b</div></div>'                                   => [0, -3],
      '<div style="width:300px;direction:rtl"><div id="m" style="position:relative;left:10%;right:5%;height:20px">b</div></div>'                                 => [-15, 0],
      '<div style="width:300px;height:100px">text <span id="m" style="display:inline-block;position:relative;left:calc(10% + 3px);top:-5%">ib</span> more</div>' => [60.99, -5],
      '<div style="width:300px"><div id="m" style="position:relative;left:max(5%, 30px);height:20px">b</div></div>'                                              => [30, 0],
      '<div style="width:300px;direction:rtl"><div id="m" style="position:relative;right:min(5%, 30px);height:20px">b</div></div>'                               => [-15, 0],
      '<div style="width:300px;height:200px"><div id="m" style="position:relative;top:clamp(5px, 10%, 12px);height:20px">b</div></div>'                         => [0, 12],
      '<div style="width:300px;height:200px"><div id="m" style="position:relative;bottom:max(10px, 20%);height:20px">b</div></div>'                              => [0, -40],
      '<div style="width:300px"><div id="m" style="position:relative;top:max(10px, 20%);height:20px">b</div></div>'                                             => [0, 0],
      '<div style="width:300px"><div id="m" style="position:relative;right:clamp(40px, 10%, 20px);height:20px">b</div></div>'                                    => [-40, 0]
    }.each do |body, (x, y)|
      got = laid_out_rect(body)
      expect(got[0]).to be_within(0.01).of(x), body
      expect(got[1]).to be_within(0.01).of(y), body
    end
  end

  # …and a CAPTION's, whose offset resolves against its TABLE's height as the table stands when the caption is
  # placed — declared (10 of 100), stretched by a flex line (15 of 150) or its grid row (8 of 80) — while its own
  # percentage height resolves against nothing. Chrome's figures.
  it 'resolves a relative caption\'s percentage inset against its table\'s height' do
    row = '<div style="display:table-row"><div style="display:table-cell">d</div></div>'
    caption = '<div id="m" style="display:table-caption;position:relative;top:10%">cap</div>'
    {
      %(<div style="width:300px"><div style="display:table;width:100%;height:100px">#{caption}#{row}</div></div>)                                                                 => 10,
      %(<div style="width:300px;height:150px;display:flex"><div style="display:table;width:100%">#{caption}#{row}</div><div>x</div></div>)                                        => 15,
      %(<div style="width:300px;display:grid;grid-template-columns:100px 1fr;grid-auto-rows:80px"><div style="display:table;width:100%">#{caption}#{row}</div><div>x</div></div>) => 8
    }.each do |body, y|
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(y)
    end
    # …the table's BORDER box (11.6 of the 116 a content-box `height: 100px` table with
    # 5px padding and a 3px border comes to); Chrome's is its CONTENT box after its min/max (8.39 of that
    # table, 12 of `height: 40px; min-height: 120px`, where native says 4). Shared.
    {
      'height:100px;padding:5px;border:3px solid' => [11.6, 8.39],
      'height:40px;min-height:120px'              => [4, 12]
    }.each do |table, (shared, chrome)|
      wrap = ->(cap) { %(<div style="width:300px"><div style="display:table;width:100%;#{table}">#{cap}#{row}</div></div>) }
      body = wrap.(caption)
      expect_layout(body)
      offset = laid_out_rect(body)[1] - laid_out_rect(wrap.(caption.sub('top:10%', 'top:0')))[1]
      expect_shared_gap(offset, shared: shared, chrome: chrome, what: "#{body}: #m's offset")
    end
  end

  # …and in a table that is a FLEX ITEM, whose height is the one the flex line gives it — declared (10) or the
  # stretch (15) — beside a percentage height of the caption's own (10). Chrome's boxes.
  it 'resolves a flex-item table\'s caption offset against the table\'s height' do
    {
      '<div style="display:flex;width:300px;height:150px;align-items:start"><table style="width:200px;height:100px"><caption id="m" style="position:relative;top:10%">cap</caption><tr><td style="height:40px">d</td></tr></table><div>y</div></div>'             => 10,
      '<div style="display:flex;width:300px;height:150px"><table style="width:200px;min-height:120px"><caption id="m" style="position:relative;top:10%">cap</caption><tr><td style="height:40px">d</td></tr></table><div>y</div></div>'                               => 15,
      '<div style="display:flex;width:300px;height:150px;align-items:start"><table style="width:200px;height:100px"><caption id="m" style="position:relative;top:10%;height:50%">cap</caption><tr><td style="height:40px">d</td></tr></table><div>y</div></div>' => 10
    }.each do |body, y|
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(y), body
    end
  end

  # …but only a caption a TABLE lays out: an ORPHAN one was once a plain block, whose offset resolved against its
  # parent like any block's — the 20 / 12 / 20 beside each shape below. The walk wraps it in the anonymous table
  # CSS 2.1 §17.2.1 makes, of auto height, and says Chrome's 0.
  it 'resolves an orphan caption\'s fallback offset as its anonymous table does' do
    {
      '<div style="display:flex;width:300px;height:200px"><div style="width:100px"><div id="m" style="display:table-caption;position:relative;top:10%">cap</div></div></div>' => 20,
      '<div style="display:grid;width:300px;grid-auto-rows:120px"><div><div id="m" style="display:table-caption;position:relative;top:10%">cap</div></div></div>'          => 12,
      '<div style="width:300px;height:200px"><div id="m" style="display:table-caption;position:relative;top:max(10%, 4px)">cap</div></div>'                            => 20
    }.each do |body, y|
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to be_within(0.05).of(0), "#{body}: #m y"
    end
  end

  # A size is never negative, and only a math function can make one: `width: calc(10% - 100px)` in a 300px block is
  # a zero content box (its padding still around it, 10 wide), a negative `max-width` caps the box at nothing
  # rather than being ignored, and a negative height is 0. Chrome's figures.
  it 'floors a negative calc() size at zero' do
    {
      'width:calc(10% - 100px);height:10px'                => [0, 10],
      'width:calc(10% - 100px);padding:0 5px;height:10px'  => [10, 10],
      'max-width:calc(10% - 100px);height:10px'            => [0, 10],
      'min-width:calc(10% - 100px);width:50px;height:10px' => [50, 10]
    }.each do |style, size|
      body = %(<div style="width:300px"><div id="m" style="#{style}"></div></div>)
      expect_layout(body)
      expect(laid_out_rect(body)[2, 2]).to eq(size)
    end
    body = '<div style="width:300px;height:100px"><div id="m" style="height:calc(10% - 100px)">x</div></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[3]).to eq(0)
  end

  it 'matches an over-constrained (left AND right) position:relative child under rtl (§9.4.3: right wins)' do
    expect_layout(<<~HTML)
      <div style="width:300px;direction:rtl">
        <div style="position:relative;left:10px;right:40px;width:100px;height:20px">a</div>
      </div>
    HTML
  end

  it 'matches an rtl block: children start at the inline-start = right edge (r1)' do
    # A narrow fixed-width child sits at content_right - width - margin_right; an auto-width child fills and
    # lands back at content-left; an overflowing child hangs off the LEFT; a nested rtl block reverses too.
    expect_layout(<<~HTML)
      <div style="width:300px;direction:rtl">
        <div style="width:100px;height:20px;margin-right:20px"></div>
        <div style="height:20px"></div>
        <div style="width:200px;height:30px"><div style="width:80px;height:10px"></div></div>
      </div>
      <div style="width:100px;direction:rtl"><div style="width:300px;height:20px"></div></div>
    HTML
  end

  # An out-of-flow (absolute / fixed) child is removed from flow (§4.1): native lays out its subtree and
  # positions it by its displacement from the block's border box, neither sizing nor shifting the in-flow
  # siblings.
  it 'matches an absolute child positioned by insets in a relative parent' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="height:20px">flow</div><div style="position:absolute;top:10px;left:20px;width:50px;height:30px">a</div></div>')
  end
  it 'matches an absolute child whose width comes from left+right insets' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;left:10px;right:40px;top:5px;height:25px">a</div></div>')
  end
  it 'keeps an absolute child whose insets cross to the side its containing block\'s flow starts from' do
    crossed = '<div style="position:absolute;left:200px;right:150px;top:150px;bottom:100px;%s">a</div>'
    ['', 'direction:rtl;', 'writing-mode:vertical-rl;', 'writing-mode:vertical-lr;direction:rtl;'].each do |flow|
      expect_layout(%(<div style="position:relative;width:300px;height:200px;#{flow}">#{format(crossed, '')}#{format(crossed, 'direction:ltr;writing-mode:horizontal-tb')}</div>))
    end
  end
  it 'sizes an absolute child of a crossing flow by its content where its `width` asks that, whatever its insets' do
    %w[max-content min-content fit-content].each do |width|
      expect_layout(%(<div style="position:relative;width:300px;height:200px"><div style="position:absolute;left:20px;right:30px;top:5px;writing-mode:vertical-lr;width:#{width}">ab cd</div></div>))
    end
  end
  it 'has the percentage margins of an absolute child by its containing block\'s inline size, whatever its parent\'s flow' do
    child = '<div style="position:absolute;left:5px;top:5px;width:20px;height:20px;margin:10%;padding:5%"></div>'
    expect_layout(%(<div style="position:relative;width:300px;height:200px"><div style="writing-mode:vertical-rl">#{child}</div></div>))
    expect_layout(%(<div style="position:relative;width:300px;height:200px;writing-mode:vertical-rl"><div style="writing-mode:horizontal-tb">#{child}</div></div>))
  end
  it 'matches an auto-positioned absolute child at its static position' do
    expect_layout('<div style="position:relative;width:300px"><div style="height:20px">x</div><div style="position:absolute;width:60px;height:20px">a</div></div>')
  end
  it 'matches a fixed child, and two absolute children around in-flow content' do
    expect_layout('<div style="width:300px;height:100px"><div style="position:fixed;top:5px;left:5px;width:40px;height:40px">f</div><div style="height:20px">flow</div></div>')
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="height:30px">a</div><div style="position:absolute;top:0;right:0;width:40px;height:40px">b</div><div style="position:absolute;bottom:0;left:0;width:30px;height:30px">c</div><div style="height:20px">d</div></div>')
  end
  it 'matches an absolute child that carries its own block subtree and margins' do
    expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;top:10px;left:10px;width:100px;height:60px"><div style="height:20px;margin:5px">c</div></div></div>')
  end

  # ANONYMOUS BLOCKS (§9.2.1.1): a block with BOTH inline and block children wraps each maximal run of
  # consecutive inline content in an anonymous block box. Native emits an anonymous text-block record (nid = -1,
  # not compared) per group, interleaved with the real block children in document order, and Rust block flow
  # stacks them — so the block children land where the anonymous blocks' heights push them.
  it 'matches inline text then a block then inline text (two anonymous blocks around a block)' do
    expect_layout('<div style="width:300px">some inline text<div style="height:30px">block</div>more inline text after</div>')
  end
  it 'matches a block, inline text, a block (an anonymous block between two blocks)' do
    expect_layout('<div style="width:300px"><div style="height:20px">A</div>middle inline<div style="height:20px">B</div></div>')
  end
  it 'matches leading and trailing inline runs around blocks' do
    expect_layout('<div style="width:300px">lead<div style="height:20px">x</div>trail</div>')
  end
  it 'matches inline ELEMENTS mixed with blocks (bold/italic in the anonymous runs)' do
    expect_layout('<div style="width:300px">text <b>bold</b> here<div style="height:20px">block</div>after <i>it</i></div>')
  end
  it 'matches a WRAPPING inline run stacked with a block' do
    expect_layout('<div style="width:120px">this inline text wraps across multiple lines here<div style="height:20px">block</div>and more text wrapping too</div>')
  end
  it 'matches a block child with margins between anonymous inline blocks' do
    expect_layout('<div style="width:300px">text before<div style="height:20px;margin:10px 0">block</div>text after</div>')
  end
  it 'matches adjacent block children with collapsing margins amid inline runs' do
    expect_layout('<div style="width:300px">t<div style="height:20px;margin-bottom:8px">B1</div><div style="height:20px;margin-top:12px">B2</div>t2</div>')
  end
  it 'matches a NESTED mixed block (a mixed block inside an anonymous-block sibling chain)' do
    expect_layout('<div style="width:300px">outer<div style="width:200px">inner text<div style="height:15px">deep</div>inner tail</div>outer tail</div>')
  end
  # …and so does an EMPTY inline box with no horizontal edges: a line of nothing else is zero-height (§9.4.2) and
  # separates no margins, so the `<p>`'s margin still leaves its parent (Chrome: div at 15, 18 tall; after a padded
  # span it makes an 18px line and stays inside), where reading any inline element as a line kept it inside.
  it 'hoists a margin past an empty inline box, not past a padded one' do
    [
      ['<div id="t" style="width:300px"><span></span><p style="margin:15px 0">b</p></div>', [15, 18]],
      ['<div id="t" style="width:300px"><span><span></span></span><p style="margin:15px 0">b</p></div>', [15, 18]],
      ['<div id="t" style="width:300px"><span></span></div><p>after</p>', [16, 0]],
      ['<div id="t" style="width:300px"><span style="padding-left:5px"></span><p style="margin:15px 0">b</p></div>', [0, 51]],
      # …a PERCENTAGE edge is an edge too, and PRESERVED white space is a line
      ['<div id="t" style="width:300px"><span style="padding-left:10%"></span><p style="margin:15px 0">b</p></div>', [0, 51]],
      ['<div id="t" style="width:300px;white-space:pre-wrap">  <p style="margin:15px 0">b</p></div>', [0, 51]],
      # …and a block whose inline content is only such a box around an out-of-flow child: native's text block holds
      # no line, so it collapses through like an empty block (Chrome: 0 tall, its margins joined), beside a float too
      ['<div id="t" style="position:relative;width:200px;margin:20px 0 15px"><span><div style="position:absolute;width:10px;height:10px"></div></span></div><div style="height:12px">after</div>', [20, 0]],
      ['<div style="overflow:hidden"><div style="float:left;width:30px;height:30px"></div><div id="t" style="position:relative;margin:20px 0"><span><div style="position:absolute;width:10px;height:10px"></div></span></div><p style="margin:15px 0"><i style="display:inline-block;width:4px;height:4px"></i>b</p></div>', [20, 0]]
    ].each do |body, (y, h)|
      session = session_for(body)
      expect(session.evaluate_script("(b => [b.y, b.height])(document.getElementById('t').getBoundingClientRect())")).to eq([y, h]), body
    end
  end
  it 'collapses whitespace-only inline content between blocks (no anonymous block)' do
    expect_layout('<div style="width:300px"><div style="height:20px">a</div>   <div style="height:20px">b</div></div>')
  end

  # A FLOAT in the mix joins the anonymous group it is written in, as a marker on that group's lines — on the line
  # it interrupts, or where the group's first line starts — and one in a group that collapses to nothing (white
  # space and floats between two blocks) goes where that line would have started, as a float child of the block.
  # (A float native never placed has no record to compare, so those shapes put an atomic on the line after it.)
  it 'matches a float in a mixed block' do
    expect_layout('<div style="width:300px;overflow:hidden">text<div style="float:left;width:50px;height:20px"></div><div style="height:20px">block</div>more</div>')
    expect_layout('<div style="width:300px">text <span style="float:right;width:50px;height:30px"></span>more<p>b</p>after</div>')
    expect_layout('<div style="width:300px"><p>a</p><span>x <span style="float:left;width:40%;height:15px"></span>y</span><p>b</p></div>')
    expect_layout('<div style="width:300px"><p style="margin:10px 0">a</p> <div style="float:left;width:50px;height:30px"></div> <p style="margin:10px 0"><i style="display:inline-block;width:5px;height:5px"></i>b</p>tail</div>')
    expect_layout('<div style="width:300px"><p>a</p> <span style="position:relative;left:6px"><span style="float:left;width:20px;height:20px"></span></span> <p><i style="display:inline-block;width:5px;height:5px"></i>b</p></div>')
    # …its percentages against the MIXED block, not the anonymous group it sits in (Chrome: 100 tall, 100 wide)
    expect_layout('<div style="width:300px;height:200px"><p style="margin:0">a</p>x<span style="float:left;width:20px;height:50%"></span>y</div>')
    expect_layout('<div style="writing-mode:vertical-lr;height:300px;width:200px"><p style="margin:0">a</p>x<span style="float:left;width:50%;height:20px;margin-left:10%"></span>y</div>')
  end

  # A CSS-WIDE `position` computes as `getComputedStyle` has it — `unset` / `initial` the initial `static`, `revert` the
  # UA's, `inherit` the parent's — where layout handed the keyword on as an unknown position that every route of the
  # walk refused: Discourse's user card on every page (215 of 365 page states probed). Chrome's figures.
  it 'computes a CSS-wide position keyword' do
    {
      '<div style="width:300px"><div id="m" style="position:unset;height:10px">a</div><p>b</p></div>' => [0, 0, 300],
      '<div style="width:300px;position:relative;left:5px"><div id="m" style="position:inherit;top:3px;height:10px">a</div><p>b</p></div>' => [5, 3, 300],
      '<div style="width:300px"><div id="m" style="position:initial;top:3px;height:10px">a</div></div>' => [0, 0, 300],
      '<div style="width:300px"><div id="m" style="position:revert;top:3px;height:10px">a</div></div>' => [0, 0, 300],
      '<div style="width:300px;position:absolute"><div id="m" style="position:inherit;top:3px;height:10px;width:20px">a</div><p>b</p></div>' => [0, 3, 20]
    }.each do |body, (x, y, w)|
      expect_layout(body)
      expect(laid_out_rect(body).first(3)).to eq([x, y, w]), body
    end
    # …and `float` / `clear` likewise, `inherit` from the INHERITANCE parent (review rv54): a `float: inherit` span in a
    # right float floats right (Chrome 1014.39 of 1024), where read as an unknown side it stayed in flow.
    body = '<div style="float:right;font:16px monospace"><span id="m" style="float:inherit">f</span><span style="display:inline-block;width:4px;height:4px"></span></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[0]).to be_within(0.05).of(1014.39)
  end

  # A float EXACTLY as wide as the room its neighbours leave fits, to the tolerance a line is given: the same widths
  # added from the page origin and from the content edge differ by one ULP of the page coordinate, and that ULP must
  # not decide it. A shrink-to-fit box around two floats is exactly that, and it is Redmine's account menu on every
  # page. Chrome fits it (977.48).
  it 'fits a float exactly as wide as the room its neighbour leaves' do
    [
      '<div style="font:12px Noto Sans"><div style="float:right"><div style="float:left">Sign in</div><div id="m" style="float:left">Register</div></div></div>',
      '<div style="font:12px Noto Sans"><div style="float:right"><ul style="margin:0;padding:0"><li style="float:left;list-style:none;margin:0 12px 0 0;white-space:nowrap"><a>Sign in</a></li>' \
      '<li id="m" style="float:left;list-style:none;margin:0;white-space:nowrap"><a>Register</a></li></ul></div></div>'
    ].each do |body|
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(0), body
    end
  end

  # An OUT-OF-FLOW child of a mixed block is inline-level content of the anonymous group it sits in, so it
  # takes the same hook a text block's does: its record is emitted where the runs reach it and the marker
  # carries the index. It used to decline the whole pass (`abspos-in-mixed-block`, 1,393 shapes).
  it 'places an absolutely-positioned child of a mixed block' do
    expect_layout('<div style="position:relative;width:300px">text<div style="position:absolute;top:5px;width:20px;height:20px"></div><div style="height:20px">block</div>more</div>')
    expect_layout('<div style="position:relative;width:300px">text<div style="position:absolute;width:20px;height:20px"></div><div style="height:20px">block</div>more</div>')
    expect_layout('<div style="position:relative;width:400px"><p>a</p>text<div style="position:absolute;width:5px;height:5px"></div><p>b</p></div>')
    # …one BEFORE any inline content in its group, where the static position is the group's own top — and the
    # preceding block's collapsed margin decides it. CHROME's figure, because the layout had this wrong (34
    # where Chrome says 50) and a figure recorded from it would have held the error: an out-of-flow box does
    # not end the block-margin adjacency, but its static position is where it WOULD have sat in flow, and a
    # box in flow there sits past the margin. Held for a PLAIN block too — the same rule, the other path.
    [
      '<div style="width:200px;position:relative"><p>block</p><div id="g" style="position:absolute;width:10px;height:10px"></div> aaa bbb<p>tail</p></div>',
      '<div style="width:200px;position:relative"><p>block</p><div id="g" style="position:absolute;width:10px;height:10px"></div><p>tail</p></div>'
    ].each do |body|
      y = session_for(body).evaluate_script("document.getElementById('g').getBoundingClientRect().y")
      expect(y).to eq(50), "#{body}: #{y}, Chrome 50"
    end
    # …and one placed by its insets in a containing block with PERCENTAGE edges, which is the MIXED BLOCK and not
    # the anonymous group, or the group's origin is added on top of it.
    expect_layout('<div style="position:relative;padding:10%;width:300px"><p>a</p>text<div style="position:absolute;top:5px;left:5px;width:20px;height:20px"></div><p>b</p></div>')
  end

  # …and where the group it sits in holds nothing a line is made of. The box's static position is the line that
  # group never opened, and that line has things a block record cannot carry: the group's `text-indent` where
  # the box opens one (11) and a float band (80, as in Chrome). Emitting it against the block gets the
  # container's cursor and neither.
  #
  # So such a group is KEPT — a text block of no line, as a block of its own with only an out-of-flow child is —
  # whatever the block's alignment. A block-level box is at its start edge, and an INLINE-level one where the
  # alignment puts an empty line (Chrome and Firefox: 150 in a centred 300px block).
  #
  # THE REFUSAL WAS LIFTED ON 2026-09-23 AND PUT BACK THE SAME DAY. An audit re-measured it, read "342 shapes lay
  # out, 0 mismatch" and called the gate stale — but the rollback that preceded it had already spliced those records
  # off the stream, so lifting it placed no box: it DROPPED 372 of them and reported `ok: true, mismatches: 0`. Three
  # sweeps and the comparison spec of the day all read clean, because a record that is not there compares as nothing
  # — which is why these shapes are held to figures, not to an agreement.
  #
  # A group has content for five reasons, not one — text, content whitespace, a `<br>`, an atomic or an edged
  # inline's close — so BOTH the everyday routes to having none are here: whitespace around the box, and the box
  # ALONE after the last block, which is where a positioned dropdown or tooltip is written.
  it 'keeps the group an out-of-flow child of a mixed block sits in, whatever its alignment' do
    {
      '<div style="position:relative;width:300px;ALIGN"><p>a</p> <TAG id="m" style="position:absolute;width:20px;height:20px"></TAG> <p>b</p>text<p>c</p></div>' => 50,
      '<div style="position:relative;width:300px;ALIGN"><p>a</p>text<p>b</p><TAG id="m" style="position:absolute;width:20px;height:20px"></TAG></div>'          => 118
    }.each do |shape, y|
      {'' => 0, 'text-align:center' => 150, 'text-align:right' => 300, 'text-align:justify' => 0}.each do |align, x|
        {'div' => 0, 'span' => x}.each do |tag, left|
          body = shape.gsub('TAG', tag).sub('ALIGN', align)
          expect_layout(body)
          expect(laid_out_rect(body).first(2)).to eq([left, y]), body
        end
      end
      expect_layout(shape.gsub('TAG', 'div').sub('ALIGN', 'direction:rtl'))
    end
    # …the containing block with a PERCENTAGE edge, and the group kept all the same.
    expect_layout('<div style="width:300px"><div style="position:relative;padding:10%;text-align:center"><p>a</p> ' \
                  '<div style="position:absolute;width:2px;height:2px"></div> <p>b</p>text</div></div>')
  end
  # …where Chrome agrees on the plain line (x 0, below the block before it) and a float band (20), and native
  # has two gaps from it: a `hanging` indent re-arms past a block child (12, Chrome 0), and a plain one
  # does not (0, Chrome 50 — it indents the first line of every anonymous block). Each block holds TEXT, or it is
  # no mixed block and its out-of-flow child goes down the plain block path, which never needed the kept group.
  it 'places the box where the group never opened a line' do
    pos = lambda {|body|
      session = session_for(%(<div style="position:relative;width:200px;font:16px monospace">#{body}</div>))
      session.evaluate_script("(() => { const r = document.getElementById('m').getBoundingClientRect(); return [r.x, r.y]; })()")
    }
    oof = '<i id="m" style="position:absolute;width:5px;height:5px"></i>'
    expect(pos.(%(<div><div style="height:6px"></div> #{oof} <div style="height:6px"></div>t</div>))).to eq([0, 6])
    expect(pos.(%(<div><div style="float:left;width:20px;height:7px"></div>#{oof}<div style="height:6px"></div>t</div>))).to eq([20, 0])
    x, = pos.(%(<div style="text-indent:12px hanging"><div style="height:6px"></div>#{oof}<div style="height:6px"></div>t</div>))
    expect_shared_gap(x, shared: 12, chrome: 0, what: 'hanging indent past a block child')
    x, = pos.(%(<div style="text-indent:50px">a<div style="width:5px;height:5px"></div>#{oof}</div>))
    expect_shared_gap(x, shared: 0, chrome: 50, what: 'plain indent past a block child')
  end

  # A PRESERVING white-space in a mixed block declined until 2026-09-23 too, on the scope the gate stated for
  # itself — and its note said opening it wanted "a mixed block of REAL text beside the preserved spaces to
  # measure, which no sweep holds today". That was the whole of it: the shapes were never built, so the
  # refusal was never re-asked. `sweeps/genmixws.rb` builds them (2,160 cases), and with the refusal
  # lifted all 900 laid out with nothing diverging.
  it 'matches a preserve white-space mixed block' do
    ['pre', 'pre-wrap', 'break-spaces', 'pre-line'].each do |mode|
      expect_layout(%(<div style="width:300px;font:16px monospace;white-space:#{mode}">text<div style="height:20px">block</div>more   here</div>))
      expect_layout(%(<div style="width:300px;font:16px monospace;white-space:#{mode};text-indent:11px"><div>a</div>aa\tbb<div style="height:6px">b</div></div>))
    end
    # …and NOTHING declines here: the mode is read off the `white-space-collapse` / `text-wrap-mode` longhands,
    # and every pair of them maps to one (`ws_mode_of`), whatever a vendor `-moz-pre-wrap` computes to. The
    # LAYOUT is what is asserted here; this engine's `getComputedStyle` reports `-moz-pre-wrap` where Chrome
    # reports `normal`, and that is a cascade divergence with no business being pinned by a layout spec.
    expect_layout('<div style="width:300px;white-space:-moz-pre-wrap">text<div style="height:20px">block</div>more</div>')
  end
  # Whitespace-only direct text between a preserve block's block children is line content (it makes a line box), which a plain block-container record would drop — so it is a MIXED block's anonymous
  # group, as the same white space beside a word always was. It declined as `white-space-only-block` until
  # 2026-09-24 (review finding, Phase 2b). Chrome: 54 and 27 tall.
  it 'lays out a preserve block container holding whitespace-only text beside its block children' do
    {
      %(<div id="m" style="width:300px;font:16px monospace;white-space:pre-wrap"><div style="height:5px"></div>\n    <div style="height:5px"></div></div>) => 54,
      %(<div id="m" style="width:300px;font:16px monospace;white-space:pre">    <div style="height:5px"></div></div>)                             => 27
    }.each do |body, chrome_h|
      expect_layout(body)
      session = session_for(body)
      expect(session.evaluate_script("document.getElementById('m').getBoundingClientRect().height")).to eq(chrome_h)
    end
  end

  # A text node holding only a no-break space (or another non-CSS space) is CONTENT: it makes a line box, so the walk must not drop it as white space (`String#trim` strips U+00A0).
  it 'matches a block whose only text is a no-break space' do
    expect_layout('<div style="width:300px"><div>&nbsp;</div><div style="height:10px"></div></div>')
  end

  # An intrinsic-size KEYWORD (`min-content` / `max-content` / `fit-content`) sizes a box from its OWN CONTENT,
  # which native measures itself (`block_child_width` asks `intrinsic_widths` for the figures, each carrying the
  # percentage part of the box's own edges back — a
  # `width: max-content; padding: 0 10%` box around "hello there" is 147.97 in Chrome, not the 67.97 the
  # contribution alone gives). `fit-content` is the room, clamped between the two.
  describe 'an intrinsic-size keyword width sizes a block from its content' do
    it 'lays out min-content, max-content and fit-content' do
      expect_layout('<div style="width:400px"><div style="width:max-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="width:min-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="width:fit-content">aa bb</div></div>')
      expect_layout('<div style="width:40px"><div style="width:fit-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="width:max-content;padding:0 10%">hello there</div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;width:max-content;padding:0 10px;border-left:3px solid">aa bb</div></div>')
      # …and the min/max clamp, the auto-margin centring and rtl all still act on the width it produces
      expect_layout('<div style="width:400px"><div style="width:min-content;min-width:120px">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="width:max-content;max-width:30px">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="width:max-content;margin:0 auto">aa bb</div></div>')
      expect_layout('<div style="width:400px;direction:rtl"><div style="width:max-content">aa bb</div></div>')
    end
    # A KEYWORD box pins its own contribution to one figure (CSS Sizing 3 §5): a `min-content` box asks for the
    # same width whatever room it is offered, so both of an ancestor's figures see that one number. Native
    # ignored the keyword when MEASURING (only when sizing), so a keyword box inside anything measured — a
    # nested keyword, a cell, a flex or grid item, an atomic — was measured unpinned.
    it 'pins its own contribution to the figure the keyword names' do
      %w[max-content min-content fit-content].each do |outer|
        expect_layout(%(<div style="width:400px"><div style="width:#{outer}"><div style="width:min-content">aa bb cc</div></div></div>))
        expect_layout(%(<div style="width:400px"><div style="width:#{outer}"><div style="width:max-content">aa bb cc</div></div></div>))
      end
      expect_layout('<table style="border-spacing:0"><tr><td style="padding:0"><div style="width:min-content">aa bb</div></td></tr></table>')
      expect_layout('<div style="display:flex;width:400px"><div><div style="width:min-content">aa bb</div></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:min-content;width:400px"><div><div style="width:max-content">aa bb</div></div></div>')
      expect_layout('<div style="width:400px"><span style="display:inline-block"><div style="width:min-content">aa bb</div></span></div>')
    end
    # …and native MEASURES such a box, like the other route whose width comes from its own content (a vertical
    # writing mode), so what only a measure reads has to reach it too: a `text-indent`.
    it 'measures a keyword-width box with its text indent' do
      expect_layout('<div style="width:400px"><div style="width:max-content;text-indent:30px">aa bb</div></div>')
    end
    # …and a keyword `min-width` or `max-width` bounds a width by the content, and a keyword `min-height` or `max-height` a
    # height by the content height, which the keywords are in the block axis (CSS Sizing 3 §3.1): the last of these is as
    # tall as its line, Chrome's 18, where Firefox takes the keyword for `none` and leaves it 50. A keyword `height`
    # resolves to `auto`.
    it 'lays out a keyword bound across, and one down by the content height' do
      expect_layout('<div style="width:400px"><div style="height:max-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="min-width:max-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="max-width:min-content">aa bb</div></div>')
      expect_layout('<div style="width:400px"><div style="max-height:min-content;height:50px">aa bb</div></div>')
    end
    # An OUT-OF-FLOW box with a keyword width is measured against the room its insets leave (`place_out_of_flow`),
    # as a GRID item is against its area (`measure_grid`, native_layout_grid_spec) — and not stretched between
    # them, a keyword width being no `auto` (Chrome: 105.61 between `left:10px; right:20px`, and a `min-content`
    # one centred by auto margins at 140.39).
    it 'measures an out-of-flow box with a keyword width against the room its insets leave' do
      {
        '<div id="m" style="position:absolute;left:10px;right:20px;width:max-content">aa bb cc dd</div>'                => [10, 105.609375],
        '<div id="m" style="position:absolute;left:0;right:0;margin:0 auto;width:min-content">aa bb cc dd</div>'         => [140.390625, 19.203125],
        # …and the room between two insets is what they leave LESS the box's margins, as it is for an auto width
        '<div id="m" style="position:absolute;left:10px;right:20px;margin:0 30px;width:fit-content">aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp</div>' => [40, 210]
      }.each do |box, (x, w)|
        body = %(<div style="width:300px;position:relative;font:16px monospace">#{box}</div>)
        expect_layout(body)
        got = session_for(body).evaluate_script("(r => [r.x, r.width])(document.getElementById('m').getBoundingClientRect())")
        expect(got[0]).to be_within(0.05).of(x)
        expect(got[1]).to be_within(0.05).of(w)
      end
    end
    # …and the box is a MEASURED subtree between two insets too — a keyword is no `auto` to fill them — whatever
    # content it measures.
    it 'measures a keyword-width out-of-flow box around a half-empty inline table' do
      %w[left:0;right:0 left:0].each do |insets|
        expect_layout(%(<div style="width:300px;position:relative"><div style="position:absolute;#{insets};width:fit-content">#{COLUMN_ONLY_INLINE_TABLE}</div></div>))
      end
    end
    # A FLEX ITEM and a TABLE CELL carry one natively: their sizing paths ask for the box's intrinsic
    # figures, which the pin has already answered. (A `<td style="width:min-content">` is 16 wide here
    # where Chrome's auto-table algorithm gives the column its max-content, 52.41 — a gap of its own, untouched
    # by this.)
    # A CSS-WIDE keyword resolves to whatever it stands for BEFORE the intrinsic-keyword test, so `width:
    # inherit` under a keyword parent IS a keyword width — and the cheap pre-test that keeps the question off
    # the hot path has to let it through, or the walk marks a box measured that native then measures without
    # the obligations measuring carries (it laid out a `text-indent`ed one at the wrong width, and threw a
    # whole pass away on a subtree it cannot measure).
    it 'sees a keyword width arriving through inherit' do
      expect_layout('<div style="display:flex;width:400px"><div style="width:min-content"><div style="width:inherit;text-indent:30px">aa bb cc</div></div></div>')
      expect_layout('<table style="border-spacing:0"><tr><td style="padding:0;width:min-content"><div style="width:inherit;text-indent:30px">aa bb cc</div></td></tr></table>')
      # …the inherited keyword measured like any other
      expect_layout('<div style="width:400px"><div style="width:min-content"><div style="width:inherit">aa bb cc</div></div></div>')
      expect_layout('<div style="width:400px"><span style="width:min-content"><span style="display:inline-block;width:inherit">bb cc</span></span></div>')
    end
    it 'carries a keyword width on a flex item and a table cell' do
      %w[min-content max-content fit-content].each do |kw|
        expect_layout(%(<div style="display:flex;width:400px"><div style="width:#{kw}">aa bb cc</div><div>x</div></div>))
        expect_layout(%(<div style="display:flex;width:60px"><div style="width:#{kw};flex-shrink:1">aa bb cc</div><div>x</div></div>))
        expect_layout(%(<div style="display:flex;flex-direction:column;width:400px;height:200px"><div style="width:#{kw}">aa bb cc</div></div>))
        expect_layout(%(<table style="border-spacing:0"><tr><td style="padding:0;width:#{kw}">aa bb cc</td><td style="padding:0">xx</td></tr></table>))
        expect_layout(%(<table style="border-spacing:0;table-layout:fixed;width:300px"><tr><td style="padding:0;width:#{kw}">aa bb cc</td><td style="padding:0">xx</td></tr></table>))
      end
    end
  end

  # ── Out-of-flow boxes positioned natively ─────────────────────────────────────────────────────────────
  # An absolute / fixed box whose containing block is a record of the pass is sized and placed by native
  # (`place_out_of_flow`): insets against the CB's padding box, both insets on an
  # axis stretching an auto size (less margins, an auto margin taking the slack), one or none leaving an auto
  # width to shrink to fit and an auto height to its content, the static position where an axis has no inset —
  # the flow cursor in block flow (the content's right edge in rtl), a flex container's alignment, a grid's
  # content origin. A CB that is no record — the viewport — hands over its RECTANGLE instead (`cb_rect`), and an
  # inline box is named by its entry in the inline table.
  describe 'native out-of-flow positioning' do
    let(:cb) { 'position:relative;width:400px;height:200px' }

    it 'places by insets, stretches between two, and shares the slack out to auto margins' do
      expect_layout(%(<div style="#{cb}"><div style="height:30px">a</div><div style="position:absolute;top:0;right:0;width:40px;height:40px">b</div><div style="position:absolute;bottom:0;left:0;width:30px;height:30px">c</div><div style="height:20px">d</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;inset:0;margin:10px">stretched m</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;left:0;right:0;width:100px;margin:0 auto;height:20px">centred</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:0;bottom:0;height:50px;margin:auto 0;width:20px">v centred</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;left:20px;margin-left:30px;width:20px;height:20px">m</div><div style="position:absolute;right:10px;margin-right:7px;width:20px;height:20px">r</div></div>))
    end
    it 'shrinks an auto width to fit the room, lays an auto height out from the content, anchors a bottom' do
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px">shrink to fit text</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;left:300px">a long piece of text that must wrap in the room left</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;bottom:10px">bottom anchored auto height<br>two lines</div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:0;bottom:0"><div style="height:50%">half</div></div></div>))
    end
    it 'measures the containing block as its padding box, and nests containing blocks' do
      expect_layout(%(<div style="#{cb};padding:15px;border:3px solid"><div style="position:absolute;top:0;left:0;width:10px;height:10px"></div><div style="position:absolute;bottom:0;right:0;width:10px;height:10px"></div><div style="position:absolute;inset:0"></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:relative;padding:10px;margin-top:20px"><div style="position:absolute;top:0;right:0;width:10px;height:10px"></div><div style="height:30px">inner cb</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;inset:0"><div style="position:absolute;bottom:5px;right:5px;width:10px;height:10px"></div></div></div>))
    end
    it 'takes the static position from the flow cursor (before an open margin), the content edge in rtl' do
      expect_layout(%(<div style="#{cb}"><div style="height:20px">x</div><div style="position:absolute;width:60px;height:20px">a</div></div>))
      expect_layout(%(<div style="#{cb}"><div><div style="height:20px">nested</div><div style="position:absolute;top:5px;width:10px;height:10px"></div><div style="height:20px">after</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="margin-top:20px;height:20px">m</div><div style="position:absolute;width:10px;height:10px"></div><div style="margin-top:30px;height:20px">n</div></div>))
      expect_layout(%(<div style="#{cb};direction:rtl"><div style="position:absolute;width:60px;height:20px">rtl static</div></div>))
    end
    it 'aligns a flex container\'s out-of-flow child as the line\'s sole item, and a grid\'s at the content origin' do
      expect_layout(%(<div style="#{cb}"><div style="display:flex;justify-content:center;align-items:center;height:100px"><div style="position:absolute;width:30px;height:20px">fs</div><div style="width:50px;height:20px"></div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="display:flex;justify-content:space-around;align-items:flex-end;height:100px;padding:5px"><div style="position:absolute;width:30px;height:20px;margin:4px">fs</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="display:flex;flex-direction:column;justify-content:flex-end;height:100px"><div style="position:absolute;width:30px;height:20px;align-self:center">fs</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="display:flex;flex-direction:row-reverse;height:100px"><div style="position:absolute;width:30px;height:20px">fs</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="display:grid;grid-template-columns:100px 100px;padding:8px"><div style="height:20px">a</div><div style="position:absolute;width:30px;height:30px">p</div></div></div>))
    end
    it 'sizes a replaced or flex out-of-flow box, and one with min/max and box-sizing' do
      expect_layout(%(<div style="#{cb}"><img style="position:absolute;bottom:0;right:0"><input style="position:absolute;left:0;bottom:0"></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;width:120px"><div style="display:flex"><div style="flex:1">a</div><div>b</div></div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;left:10px;min-width:100px;max-height:15px"><div style="height:50px"></div></div><div style="position:absolute;top:50px;box-sizing:border-box;width:50px;padding:10px;height:30px"></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:50%;left:50%;width:50%;height:25%"></div></div>))
    end
    # A COMPARISON function in an inset is native's too: its program rides beside the pair (`inset_math`) and
    # native evaluates it against the containing block it places the box in. Chrome's boxes.
    it 'places an out-of-flow box by insets written as comparison functions' do
      {
        '<div style="position:relative;width:300px;height:200px"><div id="m" style="position:absolute;left:max(10%, 50px);top:min(20%, calc(10% + 5px), 30px);width:10px;height:10px"></div></div>' => [50, 25],
        '<div style="position:relative;width:300px;height:200px"><div id="m" style="position:absolute;right:clamp(5px, 10%, 20px);bottom:max(5%, min(40px, 30%));width:10px;height:10px"></div></div>' => [270, 150]
      }.each do |body, (x, y)|
        expect_layout(body)
        expect(laid_out_rect(body)[0, 2]).to eq([x, y])
      end
    end
    # Review findings: a flex container's auto-height out-of-flow
    # child is aligned once it HAS its height, not as a 0-tall box; an rtl column mirrors the cross axis natively;
    # a table cell's vertical-align shift moves its content, not a box anchored to the cell's padding box; a %
    # margin of a flex container's out-of-flow child resolves against the containing block.
    # An ALIGNED static position computed from the CONTAINER's box — a flex container's, which knows nothing
    # about the relative inlines the container sits in — takes their §9.4.3 offset; one that hands an axis back
    # off the static position (an rtl corner's block axis) must not, or it lands twice. (Measured in Chrome:
    # y = 25, which is the answer this pins.)
    it 'shifts a flex container\'s aligned static position by the relative inlines around it' do
      body = '<div style="width:200px;font:16px monospace"><span style="position:relative;top:10px">a<span style="display:inline-block"><div style="display:flex;width:50px;height:20px;align-items:flex-end"><i id="m" style="position:absolute;width:5px;height:5px"></i></div></span></span></div>'
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(25)
    end
    it 'aligns an auto-height out-of-flow flex child by its laid-out height' do
      expect_layout('<div style="display:flex;position:relative;width:400px;height:100px;align-items:center"><div style="position:absolute;left:10px">row auto height</div></div>')
      expect_layout('<div style="display:flex;position:relative;width:400px;height:100px;align-items:flex-end"><div style="position:absolute;left:10px">row auto height</div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;position:relative;width:400px;height:100px;justify-content:flex-end"><div style="position:absolute;left:10px"><div style="height:30px"></div></div></div>')
    end
    it 'mirrors the cross axis of an rtl column for its out-of-flow child' do
      expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;position:relative;width:400px;height:100px"><div style="position:absolute;width:30px;height:20px">fs</div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;direction:rtl;position:relative;width:400px;height:100px;align-items:flex-end"><div style="position:absolute;width:30px;height:20px;margin:0 5px 0 9px">fs</div></div>')
    end
    it 'keeps a box anchored to a table cell where the cell\'s vertical-align moves only the content' do
      expect_layout('<table style="border-spacing:0"><tr><td style="height:100px;width:100px;vertical-align:bottom;position:relative"><div style="height:10px">a</div><div style="position:absolute;top:0;left:0;width:10px;height:10px"></div></td></tr></table>')
      expect_layout('<table style="border-spacing:0"><tr><td style="height:50px;width:100px;position:relative;border:3px solid"><div style="height:10px">a</div><div style="position:absolute;top:0;left:0;width:10px;height:10px"></div><div style="position:absolute;width:10px;height:10px"></div></td></tr></table>')
    end
    it 'resolves a % margin of a flex container\'s out-of-flow child against the containing block' do
      expect_layout('<div style="display:flex;position:relative;width:400px;padding:50px;height:100px"><div style="position:absolute;margin-left:10%;width:20px;height:20px"></div></div>')
      expect_layout('<div style="display:flex;position:relative;width:400px;padding:50px;height:100px;justify-content:center"><div style="position:absolute;margin-left:10%;width:20px;height:20px"></div></div>')
    end
    it 'places both an in-pass and a viewport containing block, and an abspos grid' do
      # …the `fixed` box included: its containing block is the viewport, whose rectangle rides its record
      expect_layout('<div style="width:400px"><div style="position:relative;height:100px"><div style="position:absolute;top:10px;left:10px;width:20px;height:20px"></div></div><div style="position:fixed;top:5px;left:5px;width:40px;height:40px"></div></div>')
      # …and an abspos GRID: its shrink-to-fit width is an intrinsic measure, which native answers with the
      # grid algorithm — one holding a contiguous run of TEXT included, since the walk wraps the run in the
      # anonymous ITEM box §4 asks for.
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;left:20px;display:grid;grid-template-columns:100px 1fr"><div style="height:10px">a</div><div style="height:20px">b</div></div></div>))
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;left:20px;display:grid;grid-template-columns:100px 1fr">a<div>b</div></div></div>))
      # …and one shrink-to-fitting around a half-empty `inline-table`
      expect_layout(%(<div style="#{cb}"><div style="position:absolute;top:10px;left:20px">#{COLUMN_ONLY_INLINE_TABLE}</div></div>))
    end

    # ── The static position ON A LINE ───────────────────────────────────────────────────────────────────
    # An out-of-flow child of a TEXT block is not content the flow skips: where the flow had REACHED it is a
    # position on a line — the inline offset, the line's alignment applied, and that line's top. It rides the
    # run stream as a marker (RUN_OOF) that neither sizes nor shifts the line, and the line layout settles it
    # at the same close that settles the line's atomic inlines. (An INLINE-level box's: a block-level one's is under
    # the line, `layout_abspos_static_position_spec.rb`.)
    describe 'a static position taken off a line' do
      let(:tb) { 'position:relative;width:200px;font:16px monospace' }
      let(:mark) { '<span style="position:absolute;width:10px;height:10px"></span>' }

      it 'reads the inline offset, the line it fell on, and the line\'s alignment' do
        expect_layout(%(<div style="#{tb}">hello #{mark}</div>))
        expect_layout(%(<div style="#{tb}">a long stretch of words that must wrap onto a second line #{mark} tail</div>))
        expect_layout(%(<div style="#{tb}">one<br>#{mark}two</div>))
        expect_layout(%(<div style="#{tb};text-align:right">hello #{mark}</div>))
        expect_layout(%(<div style="#{tb};text-align:center">hello #{mark} tail</div>))
        expect_layout(%(<div style="#{tb}">#{mark}hello</div>))
      end
      # The collapsed space before it is part of where the flow has reached — it is only PEEKED, so the word
      # after may still wrap away from it — and an rtl line's cursor runs from its right end, the box's right edge on it.
      it 'counts the collapsed space it interrupts, and runs from the right end of an rtl line' do
        expect_layout(%(<div style="#{tb}">hello #{mark}world</div>))
        expect_layout(%(<div style="#{tb}">hello#{mark}world</div>))
        expect_layout(%(<div style="#{tb};direction:rtl">hello #{mark}</div>))
        expect_layout(%(<div style="#{tb};direction:rtl;text-align:center">a long stretch of words that must wrap onto a second line #{mark}</div>))
      end
      # An inline box around it moves the reading: its `position: relative` offset moves the content the
      # position is read off (§9.4.3), and its OPENING EDGE is not placed until the box's first content is, so
      # a marker written before that content waits for the edge — on whatever line the edge turns out to land.
      it 'moves with a relative inline and waits for an unplaced opening edge' do
        expect_layout(%(<div style="#{tb}"><span style="position:relative;left:6px">x #{mark} y</span></div>))
        expect_layout(%(<div style="#{tb}"><span style="position:relative;left:6px;top:3px"><span style="position:relative;left:4px">x #{mark}</span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="padding-left:9px">#{mark}x</span></div>))
        expect_layout(%(<div style="#{tb}">lead <span style="margin-left:9px;border-left:4px solid">#{mark}x</span></div>))
        expect_layout(%(<div style="#{tb}">a long stretch of words that must wrap onto a second line <span style="padding-left:9px"><span style="padding-left:5px">#{mark}x</span></span></div>))
      end
      # A block whose only line content is out of flow holds nothing to open a line WITH — but the line the flow
      # never opened is still where those boxes sit: it starts at the indent and in the band a float leaves, and the
      # alignment moves it as it does any line. (The block is still an empty one.)
      it 'gives a block whose only line content is out of flow the line that never opened' do
        expect_layout(%(<div style="#{tb};text-indent:12px"><span>   #{mark}   </span></div>))
        expect_layout(%(<div style="#{tb};text-align:right"><span>   #{mark}   </span></div>))
        expect_layout(%(<div style="#{tb};text-indent:12px"><span>#{mark}</span>x</div>))
        expect_layout(%(<div style="#{tb};direction:rtl"><span>   #{mark}   </span></div>))
      end
      # …and a static position is applied ONCE, to a shrink-to-fit box in an indented block (a box placed off its
      # container's origin and then settled again put it at 22 instead of 11, 0x0 instead of its box —
      # found by a 4000-case fuzz).
      it 'places a shrink-to-fit box in an indented block once' do
        expect_layout(%(<div style="#{tb};text-indent:11px"><div style="position:absolute">#{STICKY_ATOMIC}</div>mar</div>))
        expect_layout(%(<div style="#{tb};text-indent:11px">lead <div style="position:absolute">#{STICKY_ATOMIC}</div> tail</div>))
        expect_layout(%(<div style="#{tb};text-indent:11px"><div style="position:absolute">shrink to fit</div>mar</div>))
      end
      # `justify` widens the spaces between the words, and native spreads them itself (`line_gaps`): a box whose
      # static position comes off a justified line takes the offset that line's own gaps give it, however deep
      # the box sits: a `<span>`'s content is that line's. (The rtl one's right edge at the static position, its
      # containing block being rtl (CSS 2.1 §10.3.7): 190 as Firefox has it, where Chrome puts its left edge there, 200.)
      it 'takes a static position off a justified line' do
        expect_layout(%(<div style="#{tb};text-align:justify">a long stretch of words that must wrap onto a second line #{mark} tail</div>))
        expect_layout(%(<div style="#{tb};text-align:justify">a long stretch of words that must wrap onto a second line <span>#{mark}</span> tail here</div>))
        expect_layout(%(<div style="#{tb};text-align:justify">a long stretch of <span>words that #{mark} must</span> wrap onto a second line tail here</div>))
        expect_layout(%(<div style="#{tb};text-align:justify;direction:rtl">a long stretch of words that must wrap onto a second line #{mark} tail</div>))
      end
      # ── Review findings (adversarial round, 2026-09-15): each was a SILENT WRONG ANSWER ────────────────
      # A line that holds nothing but a marker is aligned as any other: a `<br>` closing it leaves the marker where
      # the alignment puts an empty line (Chrome and Firefox).
      it 'aligns a line that holds nothing but a marker' do
        expect_layout(%(<div style="#{tb};text-align:right">#{mark}<br>x</div>))
        expect_layout(%(<div style="#{tb};text-align:center">a<br>#{mark}<br>b</div>))
        expect_layout(%(<div style="#{tb};white-space:pre;text-align:right">#{mark}
x</div>))
        # …inside a natively laid-out atomic too, whose own line is aligned in its own width
        expect_layout(%(<div style="position:relative;width:300px">x <span style="display:inline-block;width:100px;text-align:right">#{mark}<br>y</span> z</div>))
      end
      # The edge a marker waits for is any around it that is still unplaced, however plain the inline it sits
      # directly in — and an inline whose only edge is on the END side has no opening edge to wait for.
      it 'waits on the opening edge of any inline around it' do
        expect_layout(%(<div style="position:relative;width:400px"><span style="padding-left:12px"><span>#{mark} Menu</span></span></div>))
        expect_layout(%(<div style="#{tb}">lead <span style="padding-left:9px"><span style="padding-right:5px">#{mark} x</span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="padding-left:12px"><span>Menu #{mark}</span></span></div>))
      end
      # A marker's y is frozen where it was recorded: a line whose first word does not fit the band DROPS
      # below the float afterwards, and the box the flow had already passed does not go down with it.
      it 'keeps the line it was on when that line drops below a float' do
        expect_layout(%(<div style="position:relative;width:100px"><div style="float:left;width:80px;height:20px"></div><div style="font:16px monospace">#{mark} aaaaaaaaaa</div></div>))
      end
      # Round 2. What a WAITING marker settles to is the cursor it STOOD at plus its own inline's opening edge
      # — not the cursor at settle time: an inline that opens AFTER it puts its edge past the marker, and a
      # collapsed space after it is the next placement, not this one. (A collapsed space BEFORE it counts: such
      # a space is placed where the flow meets it.)
      it 'settles a waiting marker at its own inline\'s content edge, not at whatever the cursor reached' do
        expect_layout(%(<div style="#{tb}">A<span style="padding-left:6px">#{mark}<span style="padding-left:4px">x</span></span></div>))
        expect_layout(%(<div style="#{tb}">A<span style="padding-left:6px">#{mark}<b style="margin-left:9px">x</b></span></div>))
        expect_layout(%(<div style="#{tb}">AA<span style="padding-left:6px">#{mark} x</span></div>))
        expect_layout(%(<div style="#{tb}">AA <span style="padding-left:6px">#{mark}<span style="padding-left:4px">x</span></span></div>))
      end
      # A forced break and a preserved space both PLACE the open edges first, which both settles a marker
      # waiting on one and makes the line
      # a PLACED one — so the line's alignment moves it. Under `pre-line` only a run with real content reaches
      # that path: a newline alone in its text node takes the collapsed branch, and the walk keeps such a node
      # in a run of its own so the two stay distinguishable.
      it 'settles a waiting marker at a preserved space and at a forced newline' do
        pre = 'position:relative;width:200px;font:16px monospace;white-space:pre'
        expect_layout(%(<div style="#{pre}">A<span style="padding-left:6px">#{mark}\nx</span></div>))
        expect_layout(%(<div style="#{pre};text-align:right">A<span style="padding-left:6px">#{mark}\nx</span></div>))
        expect_layout(%(<div style="#{pre}">A<span style="padding-left:6px">#{mark}  x</span></div>))
        expect_layout(%(<div style="#{pre}-wrap">AA<span style="padding-left:6px">#{mark} x</span></div>))
        expect_layout(%(<div style="#{pre}-line">A<span style="padding-left:6px">#{mark}\nx</span></div>))
        expect_layout(%(<div style="#{pre}-line">a much longer stretch of ordinary words that will wrap <span style="padding-left:6px">#{mark}\n<span>y</span></span> tail</div>))
      end
      # Round 3. A waiting marker's cursor is measured from the BAND, which a float drop moves under it: a
      # line too narrow for its first word goes down, WITHOUT closing, into the wider band it lands in.
      it 'follows the band when its line drops below a float while it waits' do
        expect_layout(%(<div style="position:relative;width:100px"><div style="float:left;width:80px;height:20px"></div><div style="font:16px monospace"><span style="padding-left:9px">#{mark}aaaaaaaaaa</span></div></div>))
        expect_layout(%(<div style="position:relative;width:100px;text-align:right"><div style="float:left;width:80px;height:20px"></div><div style="font:16px monospace"><span style="padding-left:9px">#{mark}aa</span></div></div>))
      end
      # A COLLAPSED space inside the marker's own inline puts that inline's edge down where the space is
      # placed — so a marker written after it is waiting on nothing. And edges that CANCEL (a negative margin outside
      # a padding) are never placed at all, because the flush is asked of their sum: the fragment then starts where its
      # content does. (The rtl one's marker, whose containing block is the relative span, has its right edge at the
      # static position, 190.4 (CSS 2.1 §10.3.7): 180.4; Chrome puts its left edge there, 190.39, and Firefox has it at
      # 208.6, 0.)
      it 'is not waiting once a collapsed space has put the edge down, and not fooled by cancelling edges' do
        expect_layout(%(<div style="#{tb}">zz<span style="padding-left:9px;position:relative;left:2px"> #{mark}a</span></div>))
        expect_layout(%(<div style="#{tb}">zz<span style="padding-left:9px;position:relative;top:3px"> #{mark}a</span></div>))
        expect_layout(%(<div style="#{tb};direction:rtl">zz<span style="padding-left:9px;position:relative;top:3px"> #{mark}a</span></div>))
        expect_layout(%(<div style="#{tb}"><span style="margin-left:-6px"><span style="padding-left:6px">#{mark}aa</span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="margin-left:-6px"><span style="padding-left:7px">#{mark}aa</span></span></div>))
        # …and a marker written AFTER content reads the cursor (38.41 in Chrome).
        expect_layout(%(<div style="#{tb}"><span style="margin-left:-6px"><span style="padding-left:6px">word#{mark}more</span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="margin-left:-6px"><span style="padding-left:6px">word #{mark}more</span></span></div>))
      end
      # What a held-back marker reads is where its fragment OPENED, which is not the fragment's leftmost
      # extent: content further along the line can reach further left than the box's own start: 6.
      it 'reads where its fragment opened, not how far left the fragment reaches' do
        expect_layout(%(<div style="#{tb}"><span style="padding-left:6px">#{mark}alpha<span style="margin-left:-90px">beta</span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="margin-left:6px"><span style="padding-left:6px">#{mark}alpha<span style="margin-left:-5px">beta</span></span></span></div>))
        expect_layout(%(<div style="#{tb}"><span style="padding-left:6px">#{mark}alpha<span style="margin-left:-9px">beta</span></span></div>))
      end
      # …and relative inlines around an rtl marker move it on both axes.
      it 'moves an rtl marker with the relative inlines around it' do
        expect_layout(%(<div style="#{tb};direction:rtl"><span style="position:relative;top:3px;left:4px">#{mark} x</span></div>))
        expect_layout(%(<div style="#{tb};direction:rtl"><span style="position:relative;top:3px;padding-left:9px">#{mark} x</span></div>))
        expect_layout(%(<div style="#{tb};direction:rtl"><span style="position:relative;top:5px"><span style="position:relative;top:2px">x #{mark}</span></span></div>))
      end
    end

    # …and in BLOCK flow the same cursor is a LINE cursor: it starts in the band a float leaves at that y, and
    # it carries the block's first-line indent until an in-flow child spends it.
    describe 'a static position taken off the block-flow cursor' do
      let(:mark) { '<span style="position:absolute;width:10px;height:10px"></span>' }

      it 'starts at the unspent indent and in the float\'s band' do
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px">#{mark}<div style="height:10px">b</div></div>))
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px;padding-left:9px">#{mark}<div style="height:10px">b</div></div>))
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px"><div style="height:10px">b</div>#{mark}</div>))
        expect_layout(%(<div style="position:relative;width:200px"><div style="float:left;width:30px;height:60px"></div>#{mark}<div style="height:10px">b</div></div>))
        expect_layout(%(<div style="position:relative;width:200px"><div style="float:left;width:30px;height:60px"></div><div style="height:10px">b</div>#{mark}</div>))
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px"><div style="float:left;width:30px;height:60px"></div>#{mark}<div style="height:10px">b</div></div>))
        expect_layout(%(<div style="position:relative;width:200px"><div style="float:left;width:30px;height:10px"></div><div style="height:30px">b</div>#{mark}</div>))
      end
      # …a block holding NOTHING but out-of-flow children included: it lays out no lines, so it reads the same
      # cursor, at the same indent and in the same band.
      # The band is the one a LINE BOX meets, not a hairline at the cursor: a float that starts a few px below
      # it (after a collapsed margin, or a second float that dropped past the first) still shortens that line.
      it 'asks the band over a line box, not at the cursor' do
        expect_layout(%(<div style="position:relative;width:100px;line-height:40px"><div style="height:10px;margin-bottom:15px">b</div><div style="float:left;width:30px;height:5px"></div>#{mark}</div>))
        expect_layout(%(<div style="position:relative;width:100px"><div style="float:right;width:60px;height:5px"></div><div style="float:left;width:60px;height:30px"></div>#{mark}</div>))
      end
      it 'reads it in a block whose only children are out of flow' do
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px">#{mark}</div>))
        expect_layout(%(<div style="position:relative;width:200px;text-indent:12px;padding-left:7px;border-left:3px solid">#{mark}#{mark}</div>))
        expect_layout(%(<div style="position:relative;width:200px"><div style="float:left;width:30px;height:20px"></div>#{mark}</div>))
      end
      it 'leaves an rtl flow reading the content edge, whatever the band' do
        expect_layout(%(<div style="position:relative;width:200px;direction:rtl;text-indent:12px"><div style="float:left;width:30px;height:60px"></div>#{mark}<div style="height:10px">b</div></div>))
      end
    end
  end

  # A block whose own BLOCK axis is the horizontal one (a vertical `writing-mode`) does not fill its containing
  # block: its auto width is a BLOCK size, so it is taken from the box's own content. Native used to
  # fill it — a silent 400 where Chrome takes the content's own width. The model of it is an INLINE-axis
  # shrink-to-fit (max-content clamped to the room), which coincides with Chrome for a single block child;
  # Chrome sums a vertical block's children along the block axis, and rotates the flow, neither of which
  # native does. These specs pin that model.
  describe 'a vertical writing mode shrink-to-fits its width' do
    # …but an ANONYMOUS block box does not. A mixed block's group is created by the flow, inherits the parent's
    # `writing-mode` like any anonymous box, and so lays its lines out in the parent's frame: they run down its full
    # inline size, and a `text-align: center` centres the atomic down a 120px line — `y` 28.81, the lines stacking right
    # to left from `x` 300. 400 of the 4,032 shapes in `sweeps/genvwmmix.rb`, the cross of a writing mode with a MIXED
    # BLOCK, which no generator here had.
    #
    # All THREE figures are pinned, Chrome's beside each: `x` is Chrome's — the atomic sits on the CENTRAL baseline of a
    # vertical line (CSS Inline 3 §4.1), halfway between its margin edges (§A.3) — and `y` is Chrome's but for its 1/64 px.
    it "gives a mixed block's anonymous group the parent's inline size (Chrome: 262.5 / 28.81)" do
      atomic = '<span id="m" style="display:inline-block;width:9px;height:4px"></span>'
      mixed  = %(<div style="height:120px"><div style="font:16px monospace;width:300px;writing-mode:vertical-rl;text-align:center"><div style="height:6px">B</div>aa #{atomic} bb</div></div>)
      # …the same shape WITHOUT the block child, so the group is not anonymous: it was never wrong there,
      # which is what said the anonymity was the axis and not the writing mode.
      plain  = %(<div style="height:120px"><div style="font:16px monospace;width:300px;writing-mode:vertical-rl;text-align:center">aa #{atomic} bb</div></div>)
      # …and the horizontal twin, where native and Chrome agree.
      horiz  = %(<div style="height:120px"><div style="font:16px monospace;width:300px;text-align:center"><div style="height:6px">B</div>aa #{atomic} bb</div></div>)
      # …both axes pinned, and a tripwire on BOTH.
      {
        mixed => [[262.5, 28.8], [262.5, 28.81]],
        plain => [[284.5, 28.8], [284.5, 28.81]],
        horiz => [[145.5, 19], [145.5, 19]]
      }.each do |body, (shared, chrome)|
        expect_layout(body)
        session = simulated_session(page(body))
        session.visit '/'
        got = session.evaluate_script("(() => { const b = document.getElementById('m').getBoundingClientRect(); return [+b.x.toFixed(2), +b.y.toFixed(2)]; })()")
        %w[x y].each_with_index do |axis, i|
          expect_shared_gap(got[i], shared: shared[i], chrome: chrome[i], what: "#{body}: #{axis}")
        end
      end
    end

    it 'sizes an auto-width vertical block from its content' do
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-rl"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;padding:0 10%"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;margin:0 30px"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr"><div style="width:500px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;min-width:200px"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;max-width:20px"><div style="width:40px;height:20px"></div></div></div>')
    end
    it 'leaves a declared width alone, and a horizontal block filling' do
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;width:50px;height:100px"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="writing-mode:vertical-lr;width:400px;height:200px"><div style="width:40px;height:20px"></div></div>')
    end
    # The shrink-to-fit is a real min/max-content pair, so what fits in the room decides the width — and the
    # mode INHERITS, so a plain child of a vertical block shrink-to-fits as well.
    it 'lets the available room decide, through an inherited writing mode and around its own float' do
      expect_layout('<div style="width:60px"><div style="writing-mode:vertical-lr">hello there everyone</div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr"><div><div style="width:40px;height:20px"></div></div></div></div>')
      expect_layout('<div style="width:400px"><div style="writing-mode:vertical-lr;overflow:hidden"><div style="float:left;width:40px;height:20px"></div></div></div>')
    end
    # `direction` runs the INLINE axis, which in a vertical mode is the vertical one: an rtl vertical block's
    # children still start at the LEFT content edge, where an rtl HORIZONTAL block's start at the right. Its
    # lines and their atomics, and an out-of-flow child's static corner, stay at the left with them.
    it 'keeps an rtl vertical block placing its children from the left' do
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:vertical-lr"><div style="width:40px;height:20px"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:vertical-lr"><div style="width:40px;height:20px"></div><div style="width:60px;height:10px"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:sideways-lr"><div style="width:40px;height:20px"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl"><div style="writing-mode:vertical-lr"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px;direction:rtl"><div style="width:40px;height:20px"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:vertical-lr">a <span style="display:inline-block;width:20px;height:10px"></span></div>')
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:vertical-lr;position:relative"><div style="position:absolute;width:20px;height:10px"></div></div>')
    end
    # …while what `direction` does key on its own is the MIRROR of a table's columns: native mirrors them
    # along the PHYSICAL horizontal axis on the table's `direction` alone, because it lays no table out
    # sideways (Chrome reverses the columns down its vertical inline axis instead), so the mirror must not be
    # paired with the axis here.
    it 'still mirrors the columns of an rtl table in a vertical writing mode' do
      expect_layout('<div style="width:400px;direction:rtl;writing-mode:vertical-lr"><table><tr><td>a</td><td>bb</td></tr></table></div>')
      expect_layout('<div style="width:400px;direction:rtl"><table><tr><td>a</td><td>bb</td></tr></table></div>')
    end
  end

  # A containing block is a RECTANGLE wherever it lives. One that is a record hands native its own box; the
  # viewport, which is none, rides the record as its rectangle (`cb_rect`), and a relatively-positioned inline
  # is named by its entry in the inline table — and native sizes and places the box against each exactly as it
  # does against a block.
  describe 'an out-of-flow box against a containing block of any kind' do
    it 'places a fixed box against the viewport itself' do
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;top:10px;left:20px;width:50px;height:30px">f</div><div style="height:20px">flow</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;top:0;right:0;width:40px;height:40px">f</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;bottom:5px;right:5px;width:30px;height:30px">br</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;inset:0">stretched</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;left:0;right:0;height:20px;margin:0 auto;width:100px">centred</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:fixed;top:10%;left:25%;width:10%;height:5%">pct</div></div>')
    end
    it 'places an absolute box against the initial containing block' do
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;top:10px;left:10px;width:50px;height:20px">a</div><div style="height:30px">flow</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;left:0;right:0;top:0;height:25px">stretch</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;width:60px;height:20px">staticpos</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;top:50%;left:50%;width:50px;height:20px">half</div></div>')
      # …its auto width shrink-to-fitting against that rectangle, measured natively
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;left:30px">shrink to fit me</div></div>')
      expect_layout('<div style="width:400px;height:200px"><div style="position:absolute;left:30px"><div style="width:80px;height:10px"></div></div></div>')
    end
    # A containing block AWAY from the origin: the rectangle has to carry its position and its padding box, not
    # just its size — every viewport-rooted shape above would pass on a (0,0) rect.
    it 'places against a containing block away from the origin' do
      outer = 'position:relative;margin:30px 0 0 40px;border:5px solid;padding:10px;width:300px;height:200px'
      expect_layout(%{<div style="#{outer}"><div id="sub" style="height:50px"><div style="position:absolute;bottom:0;right:0;width:20px;height:10px"></div></div></div>})
      expect_layout(%{<div style="#{outer}"><div id="sub" style="height:50px"><div style="position:absolute;top:50%;left:50%;width:20px;height:10px"></div></div></div>})
      # …and one that is not the viewport for a FIXED box: a transformed ancestor contains it
      expect_layout(%{<div style="transform:translate(10px,20px);border:3px solid;width:300px;height:200px"><div id="sub" style="height:50px"><div style="position:fixed;top:10px;left:30px;width:20px;height:10px"></div></div></div>})
    end
    # …the one containing block that is laid out and still has no record of its own: a relatively positioned
    # inline, whose rectangle is the line layout's.
    it 'places against a relatively positioned inline' do
      expect_layout('<div style="width:400px">t <span style="position:relative">a<span style="display:inline-block;width:30px;height:10px"><span style="position:absolute;top:1px;left:2px;width:20px;height:10px"></span></span></span></div>')
    end
    # …and one at its STATIC position inside an inline-block inside an inline box, which is the shape that
    # showed a stale static position being held: the atomic is laid out at the line's provisional y and
    # the baseline settle moves it afterwards, so the held position has to move with it (Chrome puts the box at
    # the atomic's own content origin, y = 30 on a 48px line, not at the block's top).
    it 'places one at its static position inside an atomic inline' do
      expect_layout('<div style="width:400px;font-size:48px">Big <span>x<span style="display:inline-block;font-size:12px;width:60px;height:14px"><div style="position:absolute;width:10px;height:10px"></div></span></span></div>')
      expect_layout('<div style="width:300px">t <span>a<span style="display:inline-block;width:30px;height:10px"><div style="position:fixed;width:5px;height:5px"></div></span></span></div>')
      expect_layout('<div style="width:300px">t <span style="position:relative">a<span style="display:inline-block;width:30px;height:10px"><div style="position:absolute;width:5px;height:5px"></div></span></span></div>')
    end
    # …and one shrink-to-fitting around an atomic that holds a `-webkit-sticky` box.
    it 'places one shrink-to-fitting around a positioned atomic' do
      expect_layout(%{<div style="width:400px;height:200px"><div style="position:absolute;left:30px">a #{STICKY_ATOMIC}</div></div>})
    end
    # A positioned, transformed or contained ROOT element is an out-of-flow box's containing block like any other box —
    # a filtered one is not (Filter Effects 1 §5) — and it is the same one on every pass: the root's box, once assigned
    # only at the end of a pass, was unseen by a first layout and last pass's to every later one, so each shape is laid
    # out TWICE, a mutation between.
    it 'places against a positioned root on every pass' do
      [
        '<style>html{position:relative}</style><div id="p" style="height:200px"><div style="position:absolute;bottom:0;left:0;width:40px;height:20px"></div></div>',
        '<style>html{position:relative;padding:20px;height:400px}</style><div id="p" style="height:200px"><div style="position:absolute;top:50%;left:0;width:40px;height:20px"></div></div>',
        '<style>html{transform:translateZ(0)}</style><div id="p" style="height:2000px"><div style="position:fixed;bottom:0;width:40px;height:20px"></div></div>',
        '<style>html{filter:invert(1)}</style><div id="p" style="height:2000px"><div style="position:fixed;bottom:0;width:40px;height:20px"></div></div>'
      ].each do |body|
        expect_layout(body)
        session = session_for(body)
        rect = "(r => [r.x, r.y, r.width, r.height])(document.getElementById('p').firstElementChild.getBoundingClientRect())"
        first = session.evaluate_script(rect)
        session.execute_script("document.getElementById('p').appendChild(document.createElement('span'))")
        expect(session.evaluate_script(rect)).to eq(first), "#{body}: moved on the second pass"
      end
    end
  end

  # An out-of-flow box is in NO ancestor's intrinsic contribution: a contribution skips an out-of-flow child
  # outright, and the box is in no run stream. So what is inside one is measured for the box itself, never for the
  # flow around it. (The JS walk once declined the whole pass for a `STICKY_ATOMIC` inside an absolute box.)
  describe 'an out-of-flow box leaves the measured region' do
    sticky_line = %(a #{STICKY_ATOMIC})
    it 'lays out an absolute box holding a sticky atomic, inside a subtree that is measured' do
      # …its containing block outside the vertical block, and a `fixed` box the same
      expect_layout(%{<div style="width:400px"><div style="writing-mode:vertical-lr"><div style="position:absolute">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      expect_layout(%{<div style="width:400px"><div style="writing-mode:vertical-lr"><div style="position:fixed;top:0;left:0">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      # …and sized and placed by NATIVE itself, from both insets, from a declared width, or from a percentage
      # one (whose figure `used_width` takes from the record, so no intrinsic measure is asked at all)
      expect_layout(%{<div style="width:400px"><div style="writing-mode:vertical-lr;position:relative"><div style="position:absolute;left:0;right:0">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      expect_layout(%{<div style="width:400px"><div style="writing-mode:vertical-lr;position:relative"><div style="position:absolute;width:60px">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      expect_layout(%{<div style="width:400px"><div style="writing-mode:vertical-lr;position:relative"><div style="position:absolute;width:50%">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      expect_layout(%{<div style="width:400px;position:relative"><div style="position:absolute;width:calc(50% + 10px)">#{sticky_line}</div><div style="width:9px;height:4px"></div></div>})
    end
    # …and the other routes walked measured reach it too: an atomic inline, a flex item, a table cell, a grid
    # item. (Through a pure BLOCK child, because a text block holding an out-of-flow child declined outright.)
    it 'lays one out inside every other measured route' do
      oof = %{<div style="width:30px"><div style="position:absolute;width:60px">#{sticky_line}</div></div>}
      expect_layout(%{<div style="width:400px">x <span style="display:inline-block;position:relative">#{oof}</span></div>})
      expect_layout(%{<div style="width:400px;display:flex"><div style="position:relative">#{oof}</div></div>})
      expect_layout(%{<table style="border-spacing:0"><tr><td style="padding:0;position:relative">#{oof}</td></tr></table>})
      expect_layout(%{<div style="display:grid;grid-template-columns:auto;width:400px"><div style="position:relative">#{oof}</div></div>})
    end
    # An out-of-flow box whose OWN width IS a shrink-to-fit needs an intrinsic measure of its content, the sticky
    # atomic's included.
    it 'shrink-to-fits a box around its own content' do
      expect_layout(%{<div style="width:400px;position:relative"><div style="writing-mode:vertical-lr"><div style="position:absolute;left:0">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      expect_layout(%{<div style="width:400px;position:relative"><div style="writing-mode:vertical-lr"><div style="position:absolute">#{sticky_line}</div><div style="width:9px;height:4px"></div></div></div>})
      [
        %(<span style="display:inline-block">#{STICKY_ATOMIC}</span>),
        STICKY_ATOMIC
      ].each do |inner|
        expect_layout(%{<div style="width:400px;position:relative"><div style="position:absolute;left:0">a #{inner}</div><p>x</p></div>})
      end
      # …and around a plain inline-block
      expect_layout(%{<div style="width:400px;position:relative"><div style="position:absolute;left:0">a <span style="display:inline-block">ok</span></div><p>x</p></div>})
    end
  end

  # A `<td>` holding an atomic around a `-webkit-sticky` box contributes its width and the table is laid out
  # around it. Such an inline-block in a cell was once walked measured, and the atomic inside then declined the
  # whole table.
  describe 'a cell holding a positioned atomic' do
    it 'lays out a table around it' do
      expect_layout(%{<table style="border-spacing:0"><tr><td style="padding:0">a #{STICKY_ATOMIC}</td><td style="padding:0">cc</td></tr></table>})
      expect_layout(%{<table style="border-spacing:0"><tr><td style="padding:0">a #{STICKY_ATOMIC}</td></tr></table>})
      expect_layout(%{<table style="border-spacing:0"><tr><td style="padding:0;width:50px">a #{STICKY_ATOMIC}</td></tr></table>})
      expect_layout(%{<div style="display:table;border-spacing:0"><div style="display:table-row"><div style="display:table-cell">a #{STICKY_ATOMIC}</div></div></div>})
    end
  end

  # A box that establishes an INDEPENDENT FORMATTING CONTEXT does all three things at once: it owns its floats,
  # it avoids its parent's, and its children's margins stay inside it. `contain: layout|paint|content|strict`
  # and a multi-column box are such contexts (css-contain-2 §2.1, css-multicol-1 §2) — this engine once read them
  # as margin-only, which made the walk decline them AND let a float escape one, where it ate a later sibling's
  # clearance margin (Chrome puts that sibling at 80; the escape put it at 50).
  describe 'a box that establishes its own formatting context' do
    it 'keeps a child margin inside contain and multicol' do
      %w[layout paint content].each do |kind|
        expect_layout(%(<div style="width:400px"><div style="contain:#{kind}"><div style="margin-top:30px;height:10px"></div></div><div style="height:5px"></div></div>))
      end
      expect_layout('<div style="width:400px"><div style="contain:strict;height:40px"><div style="margin-top:30px;height:10px"></div></div><div style="height:5px"></div></div>')
      expect_layout('<div style="width:400px"><div style="column-count:2"><div style="margin-top:30px;height:10px"></div></div><div style="height:5px"></div></div>')
      expect_layout('<div style="width:400px"><div style="column-width:100px"><div style="margin-top:30px;height:10px"></div></div><div style="height:5px"></div></div>')
      # …its own margins collapse with its neighbours' as any block's do, and an EMPTY one does not collapse
      # through (a BFC root never does)
      expect_layout('<div style="width:400px"><div style="contain:layout;margin-top:20px"><div style="margin-top:30px;height:10px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="contain:layout;margin:20px 0"></div><div style="margin-top:30px;height:10px"></div></div>')
      expect_layout('<div style="width:400px"><div style="contain:paint;margin-bottom:20px"><div style="margin-bottom:30px;height:10px"></div></div><div style="height:5px"></div></div>')
    end
    # …and it OWNS the floats inside it, which is the half this engine used to get wrong: the box is as tall as
    # its float, and a later `clear` sibling clears past the float's bottom rather than past nothing.
    it 'owns a float inside it, and its height' do
      expect_layout('<div style="width:400px"><div style="contain:layout"><div style="float:left;width:50px;height:50px"></div></div><div style="height:5px"></div></div>')
      expect_layout('<div style="width:400px"><div style="contain:layout"><div style="float:left;width:50px;height:50px"></div></div><div style="clear:left;margin-top:30px;height:5px"></div></div>')
      expect_layout('<div style="width:400px"><div style="column-count:2"><div style="float:left;width:50px;height:50px"></div></div><div style="height:5px"></div></div>')
    end
  end

  # A first child that COLLAPSES THROUGH an open top edge leaves its run in the PARENT's top margin — and only
  # there. Native also left it pushing the next sibling, counting it twice: `<div style="margin:20px 0">` then
  # `<div style="margin:15px 0">` put the second box at 40 where Chrome says 20, and the block's own height grew
  # with it. The next sibling is still the FIRST whose top margin joins the parent's.
  it 'hoists a collapse-through first child once, not twice' do
    expect_layout('<div style="width:400px"><div style="margin:20px 0"></div><div style="margin:15px 0"></div><div style="height:5px"></div></div>')
    expect_layout('<div style="width:400px"><div style="margin:20px 0"></div><div style="margin-top:15px;height:5px"></div></div>')
    expect_layout('<div style="width:400px"><div style="margin:20px 0"></div><div style="margin:10px 0"></div><div style="margin:30px 0"></div><div style="height:5px"></div></div>')
    # …a closed top edge keeps the run inside, where it pushes the next sibling as any margin does
    expect_layout('<div style="width:400px;padding-top:1px"><div style="margin:20px 0"></div><div style="margin:15px 0"></div><div style="height:5px"></div></div>')
    expect_layout('<div style="width:400px"><div style="margin:20px 0;height:5px"></div><div style="margin:15px 0"></div><div style="height:5px"></div></div>')
  end

  # …and where such a run comes to a NEGATIVE number the flow ends ABOVE the content top, which floors the
  # CONTENT height at zero and leaves the box's own padding taking its room: a `padding-top: 1px` wrapper is
  # 1 tall (Chrome-measured), where flooring the BORDER box instead made native answer 0.
  it 'floors the content height, not the border box, under a negative collapse-through run' do
    expect_layout('<div style="width:400px;padding-top:1px"><div style="margin-top:-30px;margin-bottom:10px"></div><div style="height:5px"></div></div>')
    expect_layout('<div style="width:400px;padding-top:1px;padding-bottom:2px"><div style="margin-top:-30px;margin-bottom:10px"></div><div style="height:5px"></div></div>')
    expect_layout('<div style="width:400px;border-top:3px solid"><div style="margin-top:-30px;margin-bottom:10px"></div><div style="height:5px"></div></div>')
    expect_layout('<div style="width:400px;padding-top:1px"><div style="margin-top:-40px"></div></div>')
    # …and with an OPEN top edge the run leaves the box entirely, which is zero tall either way
    expect_layout('<div style="width:400px"><div style="margin-top:-30px;margin-bottom:10px"></div><div style="height:5px"></div></div>')
  end

  # Whether a height separates two margins is decided by the DECLARATION, and a CSS-wide keyword is not one:
  # `height: inherit` is the parent's height (80, and no collapse-through), `initial` / `unset` / `revert`
  # stand for `auto`. Native reads that decision off rec[25]/rec[26] (Chrome: 80 for `inherit`, where taking it
  # for auto gives 0).
  it 'reads a CSS-wide height keyword as the value it stands for' do
    expect_layout('<div style="width:400px;height:80px"><div style="height:inherit"></div></div>')
    expect_layout('<div style="width:400px;height:80px"><div style="min-height:inherit"></div></div>')
    expect_layout('<div style="width:400px"><div style="height:inherit"><div style="margin:20px 0"></div></div><div style="height:5px"></div></div>')
    %w[initial unset revert].each do |kw|
      expect_layout(%(<div style="width:400px;height:80px"><div style="height:#{kw}"><div style="margin:20px 0"></div></div></div>))
    end
  end

  # §8.3.1's BOTTOM rule wants an AUTO height where the collapse-THROUGH rule wants "auto or zero": a
  # `height: 0` box collapses through and still keeps its last child's bottom margin in. Native has that from
  # its own structure (it only propagates a bottom margin out of an auto-height box), and rec[65] bit 14
  # carries the bottom rule's own answer.
  it 'keeps a last child bottom margin inside a box with a declared height' do
    %w[0 0px 1px auto min-content max-content fit-content].each do |h|
      expect_layout(%(<div style="width:400px;overflow:hidden"><div style="height:#{h}">) +
                    '<div style="margin-bottom:12px;height:5px"></div></div></div>')
    end
    # …the same box still hands its child's TOP margin up, and still collapses through when it is empty
    expect_layout('<div style="width:400px;overflow:hidden"><div style="height:0">' \
                  '<div style="margin-top:12px;height:5px"></div></div></div>')
    expect_layout('<div style="width:400px"><div style="margin:20px 0"><div style="height:0"></div></div>' \
                  '<div style="height:5px"></div></div>')
    # …and the USED height is what answers: a percentage against an INDEFINITE block is auto and lets the
    # margin out, against a definite one it is a height and keeps it in.
    %w[0% 50% 100% calc(50%)].each do |h|
      expect_layout(%(<div style="width:400px;overflow:hidden"><div style="height:#{h}">) +
                    '<div style="margin-bottom:12px;height:5px"></div></div></div>')
      expect_layout(%(<div style="width:400px;overflow:hidden;height:40px"><div style="height:#{h}">) +
                    '<div style="margin-bottom:12px;height:5px"></div></div></div>')
      # …and where it shows: the SIBLING after the box, which the kept-in margin must not move
      expect_layout(%(<div style="width:400px;height:60px"><div style="height:#{h}">) +
                    '<div style="margin-bottom:12px;height:5px"></div></div><div style="height:5px"></div></div>')
    end
  end

  # CSS 2.1 §10.3.3: the width a block does not take goes to whichever horizontal margins are `auto` — both,
  # and the box is centred; one, and it is pushed to the other side. `margin: 0 auto` is how half the pages on
  # the web centre their shell, so until native did it, none of them laid out natively at all.
  describe 'auto horizontal margins place a block in its containing block' do
    it 'centres a block with both margins auto, and pushes one with a single auto' do
      expect_layout('<div style="width:400px"><div style="width:100px;height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px"><div style="width:100px;height:10px;margin-left:auto"></div></div>')
      expect_layout('<div style="width:400px"><div style="width:100px;height:10px;margin-right:auto"></div></div>')
      expect_layout('<div style="width:400px"><div style="width:100px;height:10px;margin:0 auto 0 20px"></div></div>')
      # …and a text block, whose lines are laid out around the placement
      expect_layout('<div style="width:400px"><div style="width:100px;margin:0 auto">text that wraps here</div></div>')
    end
    # An AUTO width leaves nothing over (§10.3.3 resolves the margins to 0 first), and an over-constrained box
    # balances on its TRAILING margin — Chrome puts `width:600px; margin:0 auto` in 400px flush at x=0.
    it 'leaves an auto-width box alone and hangs an over-constrained one off the leading edge' do
      expect_layout('<div style="width:400px"><div style="height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px"><div style="width:600px;height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px"><div style="width:600px;height:10px;margin-left:auto"></div></div>')
    end
    # …on the FLOW's own axis: an `rtl` containing block balances on `margin-left`, so the same over-constrained
    # box hangs 200px off the LEFT (Chrome: x = -200).
    it 'balances on the leading margin of the flow, which rtl reverses' do
      expect_layout('<div style="width:400px;direction:rtl"><div style="width:100px;height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl"><div style="width:600px;height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px;direction:rtl"><div style="width:100px;height:10px;margin-left:auto"></div></div>')
    end
    # A FLOAT computes its auto margins to ZERO instead (§10.3.5), and an atomic inline is placed on its line
    # by the line box, not by its margins — both must keep laying out the way they did.
    it 'gives a float and an atomic inline no slack' do
      expect_layout('<div style="overflow:hidden;width:400px"><div style="float:left;width:100px;height:10px;margin:0 auto"></div></div>')
      expect_layout('<div style="width:400px">t <span style="display:inline-block;width:50px;height:10px;margin:0 auto"></span> u</div>')
      expect_layout('<div style="width:400px"><span style="display:inline-block;width:200px"><div style="width:50px;height:10px;margin:0 auto"></div></span></div>')
    end
    # The block flow places a child in FOUR places — the ordinary one, a text block, a box that establishes a
    # BFC beside a float, and one CLEARED past the floats — and §10.3.3 belongs to all of them. Native shared
    # the rule between three and left the cleared one placing by hand (Chrome centres it at 150, native had it
    # at 0): a review found it, because no spec here had ever put an auto margin in a float context.
    it 'places a cleared, a BFC and a text-block child by the same rule' do
      float = '<div style="float:left;width:50px;height:20px"></div>'
      expect_layout(%{<div style="overflow:hidden;width:400px">#{float}<div style="clear:left;width:100px;height:10px;margin:0 auto"></div></div>})
      expect_layout(%{<div style="overflow:hidden;width:400px">#{float}<div style="clear:left;width:100px;height:10px;margin-left:auto"></div></div>})
      expect_layout(%{<div align="center" style="overflow:hidden;width:400px">#{float}<div style="clear:left;width:100px;height:10px"></div></div>})
      expect_layout(%{<div style="overflow:hidden;width:400px">#{float}<div style="overflow:hidden;width:100px;height:10px;margin:0 auto"></div></div>})
      expect_layout(%{<div style="overflow:hidden;width:400px">#{float}<div style="width:100px;margin:0 auto">text</div></div>})
    end
    # HTML's legacy alignment moves a narrower block-level DESCENDANT the same way `margin: auto` would —
    # `<center>` and the `align` attribute, still all over old app markup. Native once laid these out at the
    # start edge.
    it 'moves a block the way <center> and an align attribute do' do
      expect_layout('<center><div style="width:100px;height:10px"></div></center>')
      expect_layout('<div align="center" style="width:400px"><div style="width:100px;height:10px"></div></div>')
      expect_layout('<div align="right" style="width:400px"><div style="width:100px;height:10px"></div></div>')
      expect_layout('<div align="left" style="width:400px;direction:rtl"><div style="width:100px;height:10px"></div></div>')
      expect_layout('<div align="center" style="width:400px;direction:rtl"><div style="width:100px;height:10px"></div></div>')
      # …and the two combinations that move NOTHING, because the box already starts at that end
      expect_layout('<div align="right" style="width:400px;direction:rtl"><div style="width:100px;height:10px"></div></div>')
      expect_layout('<div align="left" style="width:400px"><div style="width:100px;height:10px"></div></div>')
      # …a VERTICAL-only auto margin distributes nothing across, so the legacy shift still applies through it
      # (Chrome: 150, where reading any auto margin as "this box distributes" leaves it at 0.)
      expect_layout('<div align="center" style="width:400px"><div style="width:100px;height:10px;margin-top:auto"></div></div>')
      expect_layout('<div align="center" style="width:400px"><div style="width:100px;height:10px;margin-bottom:auto"></div></div>')
      # …and an auto margin wins over it: the box distributes, and the legacy shift is not applied on top.
      expect_layout('<div align="center" style="width:400px"><div style="width:100px;height:10px;margin-left:auto"></div></div>')
      # …it reaches a DESCENDANT, not just a child (the attribute is inherited down the flow).
      expect_layout('<div align="center" style="width:400px"><div><div style="width:100px;height:10px"></div></div></div>')
      # …a row's and a cell's too, and not past a table, nor past a `text-align` of the page's
      expect_layout('<table style="width:200px"><tr align="right"><td><div style="width:50px;height:10px"></div></td><td align="center"><div style="width:50px;height:10px"></div>x</td></tr></table>')
      expect_layout('<div align="right"><table style="width:200px"><caption style="width:50px">c</caption><tr><td><div style="width:50px;height:10px"></div>x</td></tr></table></div>')
      expect_layout('<center><div style="width:300px;text-align:left"><div style="width:50px;height:10px"></div>x</div></center>')
      # …and a heading aligns its text alone (Chrome; Firefox its descendants)
      expect_layout('<h1 align="center" style="width:300px"><b style="display:block;width:50px;height:10px"></b>x</h1>')
    end
  end

  # A BORDER box is never smaller than the border and padding inside it, and that floor comes AFTER the
  # min/max clamp: a `max-width` below the box's own edges clamps the width under them and the
  # floor lifts it back (Chrome gives `box-sizing: border-box; padding: 0 10px; max-width: 5px` a width of 20).
  describe "a border box's edges floor its width after the min/max clamp" do
    it 'floors a width a max-width clamped below the box edges' do
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:0 10px;max-width:5px">x</div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:40px;max-width:30px">x</div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;border:3px solid;padding:0 10px;max-width:8px;min-width:4px">x</div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:0 10px;width:100px;max-width:5px">x</div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:0 10px;max-width:5px;writing-mode:vertical-lr"><div style="width:40px;height:20px"></div></div></div>')
    end
    # …and its height after the min/max-height clamp, alike (Chrome and Firefox: 20 tall, not 5).
    it 'floors a height a max-height clamped below the box edges' do
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:10px 0;max-height:5px"><div style="width:40px;height:20px"></div></div></div>')
      expect_layout('<div style="width:400px"><div style="box-sizing:border-box;padding:10px 0;max-height:5px">x</div></div>')
    end
  end

  # `position: sticky` is IN FLOW, and its box is where a STATIC one's would be — not a relative one's. The
  # scroll-driven shift is never in the laid-out box: `stickyDelta` is read by `scroll_shift` and the `offsetTop`
  # reader, so the shift lives entirely in the READ path and the layout knows nothing of it. NINE separate gates
  # once refused sticky as "a scroll-driven shift native doesn't model", which mistook where that shift is
  # applied; native needed no new rule at all, only to stop refusing — a sticky float included.
  describe 'a sticky box lays out where a static one would' do
    it 'takes a sticky box in every context that refused one' do
      expect_layout('<div style="width:400px;height:200px;overflow:auto"><div style="height:50px"></div><div style="position:sticky;top:0;width:60px;height:20px"></div><div style="height:300px"></div></div>')
      expect_layout('<div style="display:flex;width:400px"><div style="position:sticky;top:0;width:60px;height:20px"></div><div style="width:40px;height:30px"></div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px auto;width:400px"><div style="position:sticky;top:0;height:20px"></div><div>x</div></div>')
      expect_layout('<table style="border-spacing:0"><tr><td style="padding:0"><div style="position:sticky;top:0">s</div></td><td style="padding:0">b</td></tr></table>')
      expect_layout('<div style="width:400px">aaa <span style="position:sticky;top:0;display:inline-block;width:20px;height:10px"></span> bbb</div>')
    end
    # …a FLOAT too: a sticky float is a float, and its box needs nothing a static one's does not.
    it 'takes a sticky float' do
      expect_layout('<div style="width:400px"><div style="position:sticky;top:0;float:left;width:40px;height:10px"></div><div>text beside it</div></div>')
      expect_layout('<div style="width:400px;height:200px;overflow:auto"><div style="height:50px"></div><div style="position:sticky;top:0;float:left;width:40px;height:10px"></div></div>')
    end
  end

  # …and a RELATIVELY SHIFTED float, which declined in all three of the walk's float positions until
  # 2026-09-20 on the argument that it "carries an offset native would have to apply". Native applies one to
  # every other box the same way — `rec[39..40]`, added in `place` after the flow — and what makes it right
  # for a float is that §9.4.3 is a PAINT-time shift: the box moves and the RECTANGLE the formatting context
  # excludes at does not. That separation already existed for an ancestor's shift (the `relfloat` sweep is
  # about exactly that); the float's OWN offset went through the same field and nothing had to change.
  #
  # So every example pins BOTH halves: the float's box carries the offset, and a following box that routes
  # around the band or CLEARS it stands where the unshifted rectangle puts it.
  describe 'a relatively shifted float' do
    # …and every shape here has to make the BAND observable, which is not automatic and is where a first
    # version of this example went wrong: the comparison looked at element BOXES, so a band that moved with
    # the box shows up only where some compared box reads it. A `clear` below a flow cursor that has already
    # passed the float reads nothing, and a purely HORIZONTAL shift moves only line content, which is not a
    # box at all. What works is a VERTICAL component on the float's own offset plus either an `overflow:hidden`
    # owner (whose height is `floats_bottom`) or a `clear` the flow has not already passed. Measured against an
    # engine deliberately broken to move the band with the box: 8 of the first 10 shapes caught nothing.
    it 'moves the box and not the band, in each position a float is written in' do
      # a block-level float, an auto-width one, and a percentage offset
      expect_layout('<div style="width:400px;overflow:hidden"><div style="position:relative;left:12px;top:-7px;float:left;width:40px;height:50px"></div><div>text beside it</div><div style="clear:left;height:5px"></div></div>')
      expect_layout('<div style="width:400px;overflow:hidden"><div style="position:relative;left:-18px;top:6px;float:left">a b c</div><div>one two three four five six</div></div>')
      expect_layout('<div style="width:400px;height:120px;overflow:hidden"><div style="position:relative;top:25%;float:right;width:40px;height:10px"></div><div>text</div><div style="clear:both;height:5px"></div></div>')
      # …written in INLINE content, which is a second position (the run gather's float hook)
      expect_layout('<div style="width:200px;overflow:hidden">aaa <div style="position:relative;left:9px;top:6px;float:left;width:50px;height:20px"></div>bbb ccc ddd eee fff ggg</div>')
      expect_layout('<div style="width:200px">aaa <div style="position:relative;left:9px;top:6px;float:left;width:50px;height:20px"></div>bbb ccc<div style="clear:left;height:5px"></div></div>')
      # …and in a MIXED block, which is a third (the anonymous group's own hook)
      expect_layout('<div style="width:200px;overflow:hidden"><p>a</p>text <span style="position:relative;top:8px;left:-6px;float:left;width:50px;height:30px"></span>more text<p style="clear:left">b</p></div>')
    end
    # …while an ancestor's shift and the float's own compose, each through its own record.
    it 'composes with an ancestor shift' do
      expect_layout('<div style="width:400px;overflow:hidden"><div style="position:relative;top:10px;left:20px"><div style="position:relative;left:12px;top:9px;float:left;width:40px;height:50px"></div></div><div style="clear:left;height:5px"></div></div>')
    end
    # …and the insets it is given change nothing about the box, whichever way they point.
    it 'ignores the insets, which are the read path' do
      ['top:0', 'top:10px', 'bottom:0', 'left:0;top:0', 'top:-5px', 'bottom:20px;right:10px'].each do |inset|
        expect_layout(%(<div style="width:400px;height:200px;overflow:auto"><div style="height:50px"></div><div style="position:sticky;#{inset};width:60px;height:20px"></div><div style="height:300px"></div></div>))
      end
    end
  end

  # PERCENTAGE SIZES on an in-flow child of a block or flex container resolve natively, against the box the
  # parent lays the child out in (`Input::with_percent_sizes` at the parent's measure): its content width, and its
  # content height where that is definite (a flex column's main size).
  describe 'percentage sizes' do
    it 'resolves them against the parent native lays the box out in' do
      [
        '<div style="width:300px;height:200px"><div style="width:50%;height:50%">c</div></div>',
        '<div style="width:300px;height:180px;padding:10px 20px;box-sizing:border-box;border:3px solid"><div style="width:30%;height:40%;padding:5px">c</div></div>',
        '<div style="width:300px"><div style="height:50%;max-width:20%">auto parent: the height is auto</div></div>',
        '<div style="display:flex;width:300px;height:150px"><div style="width:30%;height:40%"></div><div style="width:20px;height:20px"></div></div>',
        '<div style="display:flex;flex-direction:column;width:300px;height:150px"><div style="height:50%;min-width:70%"></div></div>',
        '<div style="width:300px;height:200px"><div style="float:left;width:25%;height:10%">f</div><div style="height:20px"></div></div>',
        '<div style="width:300px;height:200px">t <span style="display:inline-block;width:40%;min-height:30%">ib</span></div>',
        '<div style="width:300px;height:200px"><div style="width:50%;height:50%"><div style="height:50%;width:50%">nested</div></div></div>'
      ].each {|body| expect_layout(body) }
    end

    # …and the MARGINS and PADDING, against the containing block's width on every side: the walk sends each edge's
    # length and percentage parts apart and the parent adds them up.
    it 'resolves percentage margins and padding against the parent native lays the box out in' do
      [
        '<div style="width:400px"><div style="margin:5%;padding:10% 2%">block</div></div>',
        '<div style="width:137px;padding:0 9px"><div style="margin-left:20%;margin-right:auto;width:40%">auto beside</div></div>',
        '<div style="width:400px"><div style="padding:calc(5% + 3px);padding-inline-start:15%;margin-inline-end:10%">logical, calc</div></div>',
        # …a math function that bends, and a padding that goes negative and is clamped, above the probe bases
        '<div style="width:2400px"><div style="padding:min(5%, 100px)">min</div><div style="padding:calc(10px - 0.5%)">clamped</div></div>',
        # …an atomic on its text block's lines, and vertical margins collapsing through a parent
        '<div style="width:400px">text <span style="display:inline-block;padding:5% 10%">ib</span> after</div>',
        '<div style="width:300px"><div style="margin-top:10%"><div style="margin-top:5%">collapse</div></div></div>',
        '<div style="display:flex;width:420px"><div style="box-sizing:border-box;width:60%;padding:0 10%">item</div><div style="width:30px;height:10px"></div></div>',
        '<div style="width:260px"><div style="float:left;margin:-5% 0 0 -3%">f</div></div>'
      ].each {|body| expect_layout(body) }
    end
    # A text indent's percentage is of the block's CONTENT width — the padding it subtracts is the resolved one, not
    # the length part a percentage padding leaves on the record (80 where 64 is right, with `padding: 0 10%` and
    # `text-indent: 20%` in a 400px block).
    it 'measures a text indent against the padded content width' do
      # (the words fill the first line to within the 16px the wrong basis would take off it)
      expect_layout(%(<div style="width:400px"><div style="padding:0 10%;text-indent:20%">#{(['ab'] * 27).join(' ')} cccccc</div></div>))
    end
    # A definite 0 is a basis, not none, and an IMPOSED height (a grid row, both insets) is clamped by the box's own
    # max-height before it is one. Chrome and native: a definite 0 is 0 (the embed
    # wrapper's child is its content's height, not 0 — its percentage height resolves to 0), and the clamp comes
    # first (`height: 50%` under a 100px row capped at 50 is 25).
    it 'resolves against a definite zero, and against an imposed height clamped' do
      expect_layout('<div style="width:300px;height:0"><div style="height:50%">x</div></div>')
      expect_layout('<div style="display:grid;grid-auto-rows:100px;width:300px"><div style="max-height:50px"><div style="height:50%">x</div></div></div>')
      expect_layout('<div style="position:relative;width:300px;height:200px"><div style="position:absolute;top:0;bottom:0;max-height:100px;width:200px"><div style="height:50%">x</div></div></div>')
      session = simulated_session(page('<div style="display:grid;grid-auto-rows:100px;width:300px"><div style="max-height:50px"><div id="t" style="height:50%">x</div></div></div>'))
      session.visit '/'
      expect(session.evaluate_script("document.getElementById('t').getBoundingClientRect().height")).to eq(25)
    end
    # A flex item keeps its min/max-height — the floor a flex container item clamps its auto height (and line) by —
    # with an atomic inside it too: a percentage one once went over as a fraction that was then cleared, and the
    # item took its height from content with no floor (40 instead of 128).
    it 'keeps a flex item\'s percentage min-height around a positioned atomic' do
      expect_layout(%(<div style="display:flex;height:180px;align-items:flex-start"><div style="display:flex;align-items:center;min-height:60%;padding:10px 0"><div>t #{STICKY_ATOMIC}</div><div style="height:20px;width:10px"></div></div></div>))
    end
    # A box laid out twice under two different HEIGHT bases — a flex item measured with an auto height, then
    # stretched to its line — resolves a percentage min-height against the second. Reusing the first layout
    # (checking the width basis only) keeps the unfloored 18 where Chrome and native give 96.
    it 'lays a percentage min-height out again once its height basis changes' do
      expect_layout('<div style="display:flex;height:160px;width:400px"><div style="flex:1"><div style="min-height:60%">c</div></div></div>')
      session = simulated_session(page('<div style="display:flex;height:160px;width:400px"><div style="flex:1"><div id="t" style="min-height:60%">c</div></div></div>'))
      session.visit '/'
      expect(session.evaluate_script("document.getElementById('t').getBoundingClientRect().height")).to eq(96)
    end
  end

  # A margin or padding written as a comparison function over affine operands — `max(10%, 12px)`, `clamp(4px, 5%,
  # 30px)`, a bare calc-sum argument (`clamp(0px, 10% - 20px, 40px)`) — travels as its program (`edge_math`) and
  # native resolves it against the box's own basis. Chrome's box.
  it 'resolves a margin and a padding written as comparison functions natively' do
    body = '<div style="width:300px"><div id="m" style="margin-top:max(10%, 12px);padding:clamp(4px, 5%, 30px) clamp(0px, 10% - 20px, 40px);' \
           'border:2px solid">x</div></div>'
    expect_layout(body)
    expect(laid_out_rect(body)).to eq([0, 30, 300, 52])
  end
  # …and a comparison inside a `calc()` SUM — subtracted, scaled by a number, divided — travels as a program too
  # (terms at a top-level `+` / `-`, factors at `*` / `/`), in every carrier: a width, an edge, a gap, a
  # text-indent, a relative inset. Chrome's boxes.
  it 'resolves a comparison inside a calc() sum natively' do
    {
      '<div style="width:300px"><div id="m" style="width:calc(100% - min(50%, 80px));height:10px"></div></div>'   => [0, 0, 220, 10],
      '<div style="width:300px"><div id="m" style="width:calc(2 * min(10%, 30px) + 5px);height:10px"></div></div>' => [0, 0, 65, 10],
      '<div style="width:300px"><div id="m" style="margin-left:calc(max(5%, 10px) / 2);height:10px"></div></div>'  => [7.5, 0, 292.5, 10],
      '<div style="width:400px;font:16px monospace;text-indent:calc(100px - min(10%, 50px))">hi<i id="m" style="display:inline-block;width:4px;height:4px"></i></div>' => [79.2, 13, 4, 4],
      '<div style="display:flex;width:300px;column-gap:calc(min(10%, 20px) + 2px)"><div style="width:10px;height:10px"></div><div id="m" style="width:10px;height:10px"></div></div>' => [32, 0, 10, 10],
      '<div style="width:300px"><div id="m" style="position:relative;left:calc(50% - max(10%, 20px));height:10px"></div></div>' => [120, 0, 300, 10]
    }.each do |body, rect|
      expect_layout(body)
      laid_out_rect(body).zip(rect).each {|g, w| expect(g).to be_within(0.01).of(w), body }
    end
  end

  # Shapes a walk once refused, which the layout places like any other: a `-webkit-sticky` box in a block, an atomic, a
  # float and a max-content box; an orphan `display: table-row` beside them; `break-all` over a ZERO WIDTH JOINER; and
  # a column-only `inline-table` in a cell's max-content box.
  it 'places the shapes a walk once refused' do
    orphan_row = '<div style="display:table-row"><span>aa bb</span></div>'
    [
      %(<div style="width:400px"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</div>),
      %(<div style="width:400px">text #{STICKY_ATOMIC} after</div>),
      %(<div style="width:400px"><div>a #{STICKY_ATOMIC}</div></div>),
      %(<div style="width:400px;overflow:hidden"><div style="float:left">t #{STICKY_ATOMIC} a</div></div>),
      %(<div style="width:400px;overflow:hidden"><div style="float:left"><p>a</p>text #{STICKY_ATOMIC} more<p>b</p></div></div>),
      %(<div style="width:400px"><div style="width:max-content"><span style="display:inline-block">#{STICKY_ATOMIC}</span></div></div>),
      %(<div style="display:flex;width:400px"><div style="width:min-content"><div style="width:inherit"><span style="display:inline-block">#{STICKY_ATOMIC}</span></div></div></div>),
      %(<div style="width:400px">#{orphan_row}</div>),
      %(<div style="width:400px;overflow:hidden"><div style="float:left">t <span style="display:inline-block">#{orphan_row}</span> a</div></div>),
      %(<div style="width:400px"><div>text #{STICKY_ATOMIC} after</div><div>#{orphan_row}</div></div>),
      %(<div style="width:400px"><p>a</p>text <div style="float:left;width:30px">#{orphan_row}</div> more<p>b</p></div>),
      %(<div id="flex" style="width:400px">#{orphan_row}</div><div id="atomic" style="width:400px;overflow:hidden"><div style="float:left">t #{STICKY_ATOMIC} a</div></div>) +
        '<div id="fine" style="width:400px"><div style="height:10px">x</div></div>',
      '<div style="width:400px;overflow:hidden"><div style="float:left">t <span style="display:inline-block;word-break:break-all">a&zwj;b</span> a</div></div>',
      '<div style="width:400px;word-break:break-all">a&#x200D;b</div>',
      '<div style="width:400px;word-break:break-all"><p>a</p>x&#x200D;y<p>b</p></div>',
      %(<div style="width:400px"><table><tr><td><div style="width:max-content"><div>#{COLUMN_ONLY_INLINE_TABLE}</div></div></td></tr></table></div>),
      '<div style="width:200px;font:16px monospace"><span style="position:relative;top:10px">a<span style="display:inline-block">' \
        '<div style="display:flex;width:50px;height:20px;align-items:flex-end"><i style="position:absolute;width:5px;height:5px"></i></div></span></span></div>',
      '<div id="r" style="width:max-content">aa bb cc</div>'
    ].each {|body| expect_layout(body) }
  end
  # A multi-column container's columns share its width: two in 400px are 192 each, the room less one 1em gap, halved.
  it 'lays a multi-column container out in columns' do
    body = '<div style="width:400px"><div style="column-count:2"><div id="m" style="height:10px"></div><div style="height:10px"></div></div></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[2]).to eq(192)
  end
  # …and in a VERTICAL-LR block, which lays its text out in columns: a 100px-tall block of `aa bb cc` is one column 18
  # wide, as in Chrome.
  it 'lays the text of a vertical-lr block out in columns' do
    vertical = '<div id="m" style="writing-mode:vertical-lr;height:100px">aa bb cc</div>'
    expect_layout(vertical)
    expect(laid_out_rect(vertical)[2]).to eq(18)
    [
      %(<div style="width:400px"><div style="writing-mode:vertical-lr"><div>#{COLUMN_ONLY_INLINE_TABLE}</div></div></div>),
      %(<div style="width:400px"><div style="writing-mode:vertical-lr">#{STICKY_ATOMIC}</div></div>),
      %(<div style="width:400px"><div style="writing-mode:vertical-lr">a #{STICKY_ATOMIC}</div></div>),
      %(<div style="width:400px"><div style="writing-mode:vertical-lr">a <span style="display:inline-block">#{STICKY_ATOMIC}</span></div></div>),
      %(<div style="width:400px"><div style="writing-mode:vertical-lr">a<br>b #{STICKY_ATOMIC}</div></div>),
      %(<div style="display:grid;grid-template-columns:200px;width:400px"><div><div style="writing-mode:vertical-lr">a #{STICKY_ATOMIC}</div></div></div>)
    ].each {|body| expect_layout(body) }
  end

  # An empty list item is a line tall for its marker: its `::marker`'s `content`, else its `list-style`'s — an outside one
  # whatever it is, an inside one where it is not an empty string (Chrome and Firefox).
  it 'keeps a line for the marker an empty list item has' do
    items = {
      '<li></li>'                                    => 22,
      '<li style="list-style: none"></li>'           => 0,
      %(<li style="list-style-type: ''"></li>)       => 22,
      %(<li style="list-style: inside ''"></li>)     => 0,
      '<li style="list-style: inside"></li>'         => 22,
      '<li class="no"></li>'                         => 0,
      '<li class="empty"></li>'                      => 22,
      '<li class="z" style="list-style: none"></li>' => 22
    }
    style   = '<style>.no::marker { content: none } .empty::marker { content: "" } .z::marker { content: "z" }</style>'
    session = session_for(%(#{style}<ul style="margin:0;font:16px/22px monospace">#{items.keys.join}</ul>))
    heights = session.evaluate_script("[...document.querySelectorAll('li')].map((li) => li.getBoundingClientRect().height)")
    expect(items.keys.zip(heights).to_h).to eq(items)
  end

  # What a box gives its container to fit its content is the width its ratio makes of the height it declares, be it a scroll
  # container or a table (CSS Sizing 4 §4.2) — a table no narrower than its columns. Chrome's and Firefox's figures.
  it 'gives a container the width a ratio makes of a declared height' do
    expect_boxes(
      '<div class="m" style="width:min-content"><div class="m" style="height:100px;aspect-ratio:2;overflow:auto"></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 100]],
      '<div style="display:grid"><div class="m"><div class="m" style="aspect-ratio:4;height:120px;overflow:auto">a</div></div></div>' =>
        [[0, 0, 480, 120], [0, 0, 480, 120]],
      '<div class="m" style="display:grid;width:min-content"><div class="m" style="height:100px;aspect-ratio:2;overflow:auto">aaaa bb</div></div>' =>
        [[0, 0, 0, 100], [0, 0, 200, 100]],
      '<div class="m" style="width:min-content"><div class="m" style="display:table;height:80px;aspect-ratio:1">aaaa bb</div></div>' =>
        [[0, 0, 80, 80], [0, 0, 80, 80]],
      '<div class="m" style="display:inline-flex"><div class="m" style="display:table;height:120px;aspect-ratio:2">b<br>c</div></div>' =>
        [[0, 0, 240, 120], [0, 0, 240, 120]],
      '<div class="m" style="float:left"><div class="m" style="display:table;height:20px;aspect-ratio:1">aaaa</div></div>' =>
        [[0, 0, 38, 22], [0, 0, 38, 22]]
    )
  end

  # The width a preferred aspect ratio makes of a height, the `min-height` too, is no more than the `max-width` — a percentage
  # one included — which holds the automatic minimum too (CSS Sizing 4 §4.3), a table's as another box's; and a table its
  # content makes wider is as tall as its ratio makes of that.
  it 'bounds the width a ratio makes of a height' do
    expect_boxes(
      '<div style="display:grid;justify-items:start"><table class="m" style="border-spacing:0;height:80px;max-width:50px;aspect-ratio:1"><tr><td style="padding:0">b</td></tr></table></div>' =>
        [[0, 0, 50, 80]],
      '<div style="display:grid;justify-items:start"><table class="m" style="border-spacing:0;height:80px;max-width:20%;aspect-ratio:1"><tr><td style="padding:0">b</td></tr></table></div>' =>
        [[0, 0, 60, 80]],
      '<div style="display:grid;justify-items:start"><div class="m" style="height:80px;max-width:20%;aspect-ratio:1">b</div></div>' =>
        [[0, 0, 60, 80]],
      '<div class="m" style="height:80px;max-width:20%;aspect-ratio:1">b</div>' =>
        [[0, 0, 60, 80]],
      '<div class="m" style="height:80px;max-width:20%;aspect-ratio:1"><div style="width:70px;height:3px"></div></div>' =>
        [[0, 0, 60, 80]],
      '<div style="position:relative;height:100px"><table class="m" style="position:absolute;top:0;bottom:0;border-spacing:0;min-height:100px;aspect-ratio:1"><tr><td style="padding:0">b</td></tr></table></div>' =>
        [[0, 0, 100, 100]],
      '<div style="position:relative;height:100px"><table class="m" style="position:absolute;border-spacing:0;min-height:100px;aspect-ratio:1"><tr><td style="padding:0">b</td></tr></table></div>' =>
        [[0, 0, 100, 100]],
      '<div style="position:relative;height:100px"><table class="m" style="position:absolute;border-spacing:0;height:80px;max-width:50px;aspect-ratio:1"><tr><td style="padding:0">b</td></tr></table></div>' =>
        [[0, 0, 50, 80]],
      '<div style="width:0"><table class="m" style="border-spacing:0;aspect-ratio:1/2"><tr><td style="padding:0"><div style="width:70px;height:30px"></div></td></tr></table></div>' =>
        [[0, 0, 70, 140]]
    )
  end

  # An `auto` margin between two insets takes the room the box leaves, less than none too (CSS 2.1 §10.3.7, §10.6.4): the one
  # all of it, both down the block axis half each; across, the end one.
  it 'takes what a box runs past its insets by off its `auto` margins' do
    expect_boxes(
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin-top:auto;height:137px"></div></div>' =>
        [[0, -37, 300, 137]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin:auto 0;height:137px"></div></div>' =>
        [[0, -18, 300, 137]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;margin-left:auto;width:350px"></div></div>' =>
        [[-50, 0, 350, 100]]
    )
  end

  # A box stretched between its block insets has a definite height (CSS Position 3 §4.1), which a percentage height or a ratio in
  # it makes its width of, and so the box's own.
  it 'asks an absolutely positioned box its width at the height its insets give it' do
    expect_boxes(
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;display:flex;flex-direction:column"><div class="m" style="height:50%;aspect-ratio:2">a</div></div></div>' =>
        [[0, 0, 100, 100], [0, 0, 100, 50]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0"><div class="m" style="height:50%;aspect-ratio:2">a</div></div></div>' =>
        [[0, 0, 100, 100], [0, 0, 100, 50]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;inset:0;justify-self:center;margin:auto;max-width:50px;display:flex"><div class="m" style="height:50%;width:min-content;aspect-ratio:2;overflow:clip">a</div></div></div>' =>
        [[125, 0, 50, 100], [125, 0, 100, 50]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;display:grid"><div class="m" style="aspect-ratio:1">a</div></div></div>' =>
        [[0, 0, 100, 100], [0, 0, 100, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;display:flex"><div class="m" style="aspect-ratio:1">a</div></div></div>' =>
        [[0, 0, 100, 100], [0, 0, 100, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;display:flex"><canvas class="m" width="20" height="10"></canvas></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0"><canvas class="m" width="20" height="10" style="height:100%"></canvas></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 100]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;overflow:auto"><canvas class="m" width="20" height="10" style="height:100%"></canvas></div></div>' =>
        [[0, 0, 200, 100], [0, 0, 200, 100]]
    )
  end

  # …the containing block's inline axis, which runs down in a vertical writing mode (CSS Position 3 §4.2).
  it 'gives the inline axis its own rule for `auto` margins that are less than none' do
    expect_boxes(
      '<div class="m" style="position:relative;height:100px;writing-mode:vertical-lr"><div class="m" style="position:absolute;inset:0;margin:auto 0;width:20px;height:130px"></div></div>' =>
        [[0, 0, 0, 100], [0, 0, 20, 130]],
      '<div class="m" style="position:relative;height:100px;width:200px;writing-mode:vertical-rl"><div class="m" style="position:absolute;inset:0;margin:0 auto;width:250px;height:20px"></div></div>' =>
        [[0, 0, 200, 100], [-25, 0, 250, 20]]
    )
  end

  # The `max-height` of a box of a preferred aspect ratio bounds its intrinsic widths, as its `min-height` does (CSS Sizing 4
  # §4.4), whatever is in it.
  it 'bounds a width its content makes by the `max-height`, through the ratio' do
    expect_boxes(
      '<div class="m" style="display:grid"><div class="m" style="aspect-ratio:2;max-height:50px;width:max-content">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 100, 50]],
      '<div class="m" style="display:grid"><div class="m" style="aspect-ratio:2;max-height:50px;width:fit-content">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 100, 50]],
      '<div class="m" style="position:relative;height:100px"><table class="m" style="border-spacing:0;position:absolute;top:0;bottom:0;aspect-ratio:1;min-height:60px;max-width:60px;padding:15px"><tr><td style="padding:0"><canvas width="40" height="20"></canvas></table></div>' =>
        [[0, 0, 300, 100], [0, 0, 70, 60]],
      '<div class="m" style="position:relative;height:100px"><table class="m" style="border-spacing:0;position:absolute;top:0;bottom:0;aspect-ratio:2;max-height:50px"><tr><td style="padding:0">aaaa bbbb cccc dddd</table></div>' =>
        [[0, 0, 300, 100], [0, 0, 100, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;width:max-content">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;width:max-content"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;width:fit-content"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;float:left"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 0], [0, 0, 50, 50]],
      '<div class="m" style="overflow:hidden"><div class="m" style="aspect-ratio:1;max-height:50px;float:left">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;display:inline-block">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 66], [0, 0, 50, 50]],
      '<div class="m" style="display:flex"><div class="m" style="aspect-ratio:1;max-height:50px">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m" style="display:flex;align-items:start"><div class="m" style="aspect-ratio:1;max-height:50px">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m" style="position:relative"><div class="m" style="position:absolute;aspect-ratio:1;max-height:50px">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 50, 50]],
      '<div class="m" style="display:inline-block"><div class="m" style="aspect-ratio:1;max-height:50px">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 50, 50], [0, 0, 50, 50]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;min-height:70px;width:max-content">aaaa bbbb cccc</div></div>' =>
        [[0, 0, 300, 70], [0, 0, 70, 70]],
      '<div class="m"><div class="m" style="aspect-ratio:1;max-height:50px;width:max-content;overflow:hidden"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 50], [0, 0, 50, 50]],
      '<div class="m"><table class="m" style="border-spacing:0;aspect-ratio:1;max-width:50px;min-width:80px"><tr><td style="padding:0">a</table></div>' =>
        [[0, 0, 300, 80], [0, 0, 80, 80]]
    )
  end

  # The min- and max-content widths of a box of a preferred aspect ratio and a definite height are the one its ratio makes (CSS
  # Sizing 4 §4.2), and that is what a `min-width` or `max-width` of such a keyword bounds it by.
  it 'holds a width its ratio makes against an intrinsic `min-width` or `max-width`' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;align-items:start"><div class="m" style="aspect-ratio:1/2;max-width:min-content;height:80px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 40, 80]],
      '<div class="m" style="position:relative;height:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1/2;max-width:min-content"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 100], [0, 0, 50, 100]],
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:1;height:40px;min-width:min-content;align-self:start"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 40], [0, 0, 40, 40]],
      '<div class="m"><div class="m" style="aspect-ratio:1/2;max-width:min-content;height:80px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 40, 80]],
      '<div class="m" style="display:flex"><div class="m" style="aspect-ratio:1/2;max-width:min-content;height:80px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 40, 80]],
      '<div class="m" style="display:grid"><div class="m" style="aspect-ratio:1/2;max-width:min-content;height:80px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 40, 80]],
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:4;height:40px;max-width:min-content">a</div></div>' =>
        [[0, 0, 300, 40], [0, 0, 160, 40]],
      '<div class="m"><div class="m" style="aspect-ratio:1/2;max-width:min-content;min-width:80px;height:80px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 80, 80]],
      '<div class="m"><div class="m" style="aspect-ratio:1;float:left;max-width:min-content;min-width:50%;height:40px">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 150, 40]],
      '<div class="m" style="display:flex;flex-direction:column"><div class="m" style="aspect-ratio:1;max-width:min-content;min-width:80px;height:40px"><div style="width:90px;height:3px"></div></div></div>' =>
        [[0, 0, 300, 40], [0, 0, 80, 40]],
      '<div class="m" style="display:grid"><div class="m" style="aspect-ratio:4;width:50%;min-width:50%;max-width:min-content;height:22px">aaaa bbbb</div></div>' =>
        [[0, 0, 300, 22], [0, 0, 150, 22]],
      '<div class="m"><canvas class="m" width=40 height=20 style="display:block;aspect-ratio:auto 1;max-width:min-content;height:90px"></canvas></div>' =>
        [[0, 0, 300, 90], [0, 0, 180, 90]],
      '<div class="m" style="display:flex;flex-direction:column;height:90px"><canvas class="m" width=40 height=20 style="aspect-ratio:auto 1;max-width:min-content;flex:1;align-self:start"></canvas></div>' =>
        [[0, 0, 300, 90], [0, 0, 180, 90]],
      '<div class="m"><table class="m" style="border-spacing:0;aspect-ratio:1;max-width:50px;min-width:min-content"><tr><td style="padding:0"><div style="width:90px;height:3px"></div></table></div>' =>
        [[0, 0, 300, 90], [0, 0, 90, 90]],
      '<div class="m"><table class="m" style="border-spacing:0;aspect-ratio:1;max-width:20%;min-width:min-content"><tr><td style="padding:0"><div style="width:90px;height:3px"></div></table></div>' =>
        [[0, 0, 300, 90], [0, 0, 90, 90]]
    )
  end

  # `overflow: clip` "does not cause the element to establish a new formatting context" (CSS Overflow 3 §3.1), nor a
  # scroll container: margins collapse through its edges, a float reaches out of it, and its automatic minimum size is its
  # content's — where `hidden` does each the other way.
  it 'establishes no formatting context for overflow: clip' do
    expect_boxes(
      '<div class="m" style="margin:10px 0;overflow:clip"><div class="m" style="margin:20px 0;height:10px"></div></div><p class="m">x</p>' =>
        [[0, 20, 300, 10], [0, 20, 300, 10], [0, 50, 300, 22]],
      '<div class="m" style="margin:10px 0;overflow-y:clip"><div class="m" style="margin:20px 0;height:10px"></div></div><p class="m">x</p>' =>
        [[0, 20, 300, 10], [0, 20, 300, 10], [0, 50, 300, 22]],
      '<div class="m" style="overflow:clip"><div class="m" style="float:left;height:50px;width:50px"></div>a</div><p class="m">x</p>' =>
        [[0, 0, 300, 22], [0, 0, 50, 50], [0, 38, 300, 22]],
      '<div class="m" style="overflow:hidden"><div class="m" style="margin:20px 0;height:10px"></div></div><p class="m">x</p>' =>
        [[0, 0, 300, 50], [0, 20, 300, 10], [0, 66, 300, 22]],
      '<div class="m" style="overflow:clip;aspect-ratio:2;width:40px"><div class="m" style="height:60px"></div></div>' =>
        [[0, 0, 40, 60], [0, 0, 40, 60]],
      '<div class="m" style="overflow:hidden;aspect-ratio:2;width:40px"><div class="m" style="height:60px"></div></div>' =>
        [[0, 0, 40, 20], [0, 0, 40, 60]]
    )
  end

  # A percentage in a padding or a margin is of zero as its box is measured (CSS Sizing 3 §5.2.1), and the length beside it
  # is not.
  it 'measures a calc() edge by its length' do
    expect_boxes(
      '<div class="m" style="float:left"><div class="m" style="padding-left:calc(5% + 10px)">abc def</div></div>' =>
        [[0, 0, 77, 44], [0, 0, 77, 44]],
      '<div class="m" style="float:left"><div class="m" style="padding:0 max(5%, 30px)">abc def</div></div>' =>
        [[0, 0, 127, 22], [0, 0, 127, 22]],
      '<div class="m" style="float:left"><div class="m" style="margin-left:calc(5% + 10px)">abc def</div></div>' =>
        [[0, 0, 77, 44], [14, 0, 63, 44]],
      '<div class="m" style="float:left"><span class="m" style="padding:0 calc(5% + 10px)">abc</span></div>' =>
        [[0, 0, 49, 22], [0, 0, 54, 22]],
      '<table class="m" style="border-spacing:0"><tr><td class="m" style="padding:0 calc(5% + 10px)">abc</td><td class="m" style="padding:0">b</td></tr></table>' =>
        [[0, 0, 58, 22], [0, 0, 49, 22], [49, 0, 10, 22]]
    )
  end

  # …and in a min size (Chrome; Firefox takes none of it: 29).
  it 'measures a calc() min size by its length' do
    expect(laid_out_rect('<div id="m" style="float:left"><div style="min-width:calc(5% + 100px)">abc</div></div>')[2]).to eq(100)
  end
end
