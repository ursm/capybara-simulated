# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# Where a scroll-into-view leaves the page — the driver's own click included.
#
# The driver stands in for Cuprite / Ferrum and Playwright, and both of those scroll for a click
# through CDP's `DOM.scrollIntoViewIfNeeded`, which is Blink's `CenterIfNeeded`: a box already
# fully shown is left alone, and any other box is CENTRED. Scrolling the minimum instead — the
# `nearest` alignment Selenium's element-click uses — left an Avo tab's lazy `<turbo-frame>` 24px
# below the fold, so Turbo declined to load it and the pagination the spec waited for never
# rendered.
#
# Every figure below is Chrome 151's, measured on this page at a 937-tall viewport.
RSpec.describe 'scroll into view' do
  VIEWPORT = [1400, 937].freeze

  # A 34px target 2000px down, with 2000px after it.
  def target_session
    html = <<~HTML
      <!doctype html><html><body style="margin:0">
        <div style="height:2000px"></div>
        <div id="t" style="height:34px">target</div>
        <div style="height:2000px"></div>
      </body></html>
    HTML
    session_with(html)
  end

  def session_with(html)
    Capybara.register_driver(:sim_scroll) {|app| Capybara::Simulated::Driver.new(app, viewport: VIEWPORT) }
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }, mode: :sim_scroll)
    s.visit '/'
    s
  end

  def scroll_after(session, script)
    session.evaluate_script("(() => { #{script}; return window.scrollY; })()")
  end

  # Out of view in either direction lands at the same place: the centre.
  # 2000 - (937 - 34) / 2 = 1548.5, which Blink rounds to a whole pixel.
  it 'centres a target that is out of view' do
    s = target_session
    from_above = scroll_after(s, "window.scrollTo(0, 0); document.getElementById('t').scrollIntoViewIfNeeded()")
    from_below = scroll_after(s, "window.scrollTo(0, 3500); document.getElementById('t').scrollIntoViewIfNeeded()")
    expect([from_above, from_below]).to eq([1549, 1549])
  end

  # Contents a page skips — of a `hidden=until-found`, a `content-visibility: hidden` or a closed `<details>` — are measured
  # but not shown, and nothing scrolls for them (Chrome 159, Firefox 162); the box that skips them is scrolled to as any.
  it 'does not scroll to a target in skipped contents' do
    s = session_with(<<~HTML)
      <!doctype html><html><body style="margin:0">
        <div style="height:2000px"></div>
        <div hidden="until-found"><p id="found">x</p></div>
        <div style="content-visibility:hidden"><p id="skipped">x</p></div>
        <details><summary id="summary">s</summary><p id="closed">x</p></details>
        <div id="box" style="content-visibility:hidden;height:50px"></div>
        <div style="height:2000px"></div>
      </body></html>
    HTML
    ys = %w[found skipped closed summary box].map {|id|
      scroll_after(s, "window.scrollTo(0, 0); document.getElementById('#{id}').scrollIntoView()")
    }
    expect(ys.first(3)).to eq([0, 0, 0])
    expect(ys.last(2)).to all(be >= 2000)
  end

  # …but a target only CLIPPED by an edge moves the MINIMUM to its nearest edge, not to the centre.
  # This is Blink's third branch (`kClosestEdge` for a partially visible rect), and the one that
  # keeps a click from jumping the page when what it aims at is nearly on screen already: the
  # target's top 10px are cut off at 2010, and Chrome lands at 2000 rather than the centre's 1549.
  it 'moves a partly visible target the minimum' do
    s = target_session
    expect(scroll_after(s, "window.scrollTo(0, 2010); document.getElementById('t').scrollIntoViewIfNeeded()"))
      .to eq(2000)
  end

  # The same branch for a box TALLER than the viewport that is partly showing: a 1000px panel
  # starting 100px down lands at 100 (its top edge), where centring would say 267.
  it 'moves a partly visible panel to its nearest edge, not its centre' do
    s = session_with(<<~HTML)
      <!doctype html><html><body style="margin:0">
        <div style="height:100px"></div><div id="t" style="height:1000px">panel</div><div style="height:2000px"></div>
      </body></html>
    HTML
    expect(scroll_after(s, "window.scrollTo(0, 0); document.getElementById('t').scrollIntoViewIfNeeded()"))
      .to eq(100)
    # …and from below at its bottom one, 1100 less the viewport's 937.
    expect(scroll_after(s, "window.scrollTo(0, 700); document.getElementById('t').scrollIntoViewIfNeeded()"))
      .to eq(163)
  end

  # The one no-op case: already fully shown.
  it 'leaves a target that is already fully shown' do
    s = target_session
    expect(scroll_after(s, "window.scrollTo(0, 1900); document.getElementById('t').scrollIntoViewIfNeeded()"))
      .to eq(1900)
  end

  # A box TALLER than the viewport and entirely out of view is centred — which puts the viewport in
  # its middle — and one the viewport already sits inside moves nothing.
  it 'handles a target taller than the viewport' do
    s = session_with(<<~HTML)
      <!doctype html><html><body style="margin:0">
        <div style="height:2000px"></div>
        <div id="t" style="height:1500px">tall</div>
        <div style="height:2000px"></div>
      </body></html>
    HTML
    outside = scroll_after(s, "window.scrollTo(0, 0); document.getElementById('t').scrollIntoViewIfNeeded()")
    inside  = scroll_after(s, "window.scrollTo(0, 2200); document.getElementById('t').scrollIntoViewIfNeeded()")
    expect([outside, inside]).to eq([2282, 2200])   # 2000 - (937 - 1500) / 2, then no-op
  end

  # `scrollIntoView` is the OTHER algorithm and keeps its own alignment: `start` aligns the top,
  # whether or not the box was already showing. The two used to be aliases.
  it 'keeps scrollIntoView aligning to the top' do
    s = target_session
    expect(scroll_after(s, "window.scrollTo(0, 0); document.getElementById('t').scrollIntoView()")).to eq(2000)
  end

  # The driver's own click rides on the same rule — this is what puts a below-the-fold target's
  # surroundings on screen for whatever the test looks at next.
  it 'centres the target of a click that has to scroll' do
    s = target_session
    s.find('#t').click
    expect(s.evaluate_script('window.scrollY')).to eq(1549)
  end

  # A scroll OFFSET lives only where a browser keeps one: on the document scroller, and on a
  # rendered scroll container. Everything else refuses the write and goes on reporting 0 — before
  # this the driver remembered whatever it was handed, on any element at all, so an
  # `overflow: clip` box reported an offset while its content (correctly) never moved.
  # Every figure is Chrome 137-measured on the same page.
  # Each scroll box aligns the target in its OWN frame: one under `scale(0.5)` scrolls to the target's offset in its
  # content, not to where the halved box is drawn — and its alignments follow its writing mode, so an rtl box's
  # inline `start` is its right edge. (Chrome: 400, and -400 / -350.)
  it "aligns in each scroll box's own frame and writing mode" do
    s = session_with(<<~HTML)
      <!doctype html><html><body style="margin:0">
        <div id="tr" style="overflow:auto;width:150px;height:100px;border:3px solid;transform:scale(0.5);transform-origin:0 0">
          <div style="height:400px"></div><div id="t" style="width:40px;height:20px"></div><div style="height:400px"></div>
        </div>
        <div id="rt" dir="rtl" style="overflow:auto;width:100px;height:60px">
          <div style="width:600px;height:20px;position:relative"><i id="r" style="position:absolute;right:400px;width:50px;height:10px"></i></div>
        </div>
      </body></html>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const tr = document.getElementById('tr'), rt = document.getElementById('rt'), r = document.getElementById('r');
        document.getElementById('t').scrollIntoView();
        const out = [tr.scrollTop];
        r.scrollIntoView({inline: 'start', block: 'nearest'}); out.push(rt.scrollLeft);
        rt.scrollLeft = 0; r.scrollIntoView({inline: 'end', block: 'nearest'}); out.push(rt.scrollLeft);
        return out;
      })()
    JS
    expect(got).to eq([400, -400, -350])
  end

  describe 'where a scroll offset can live' do
    def body_page(head, body)
      session_with("<!DOCTYPE html><html><head><style>body{margin:0}#{head}</style></head><body>#{body}</body></html>")
    end

    it 'keeps one only on a rendered scroll container, and on the document scroller' do
      body = <<~HTML
        <div id="vis"    style="width: 100px; height: 100px; overflow: visible"><div style="height: 400px"></div></div>
        <div id="clip"   style="width: 100px; height: 100px; overflow: clip"><div style="height: 400px"></div></div>
        <div id="hid"    style="width: 100px; height: 100px; overflow: hidden"><div style="height: 400px"></div></div>
        <div id="auto"   style="width: 100px; height: 100px; overflow: auto"><div style="height: 400px"></div></div>
        <div id="none"   style="display: none; overflow: auto"><div style="height: 400px"></div></div>
        <span id="inline" style="display: inline; overflow: auto"><div style="height: 400px"></div></span>
        <div style="height: 3000px"></div>
      HTML
      got = body_page('', body).evaluate_script(<<~JS)
        (() => {
          const out = ['vis', 'clip', 'hid', 'auto', 'none', 'inline'].map(id => {
            const e = document.getElementById(id);
            e.scrollTop = 100;
            return e.scrollTop;
          });
          document.body.scrollTop = 100;
          document.documentElement.scrollTop = 100;
          return out.concat([document.body.scrollTop, document.documentElement.scrollTop]);
        })()
      JS
      #      visible clip hidden auto  none  inline  body  root
      expect(got).to eq([0, 0, 100, 100, 0, 0, 0, 100])
    end

    it 'refuses scrollTo / scrollBy on the same elements' do
      body = '<div id="vis" style="width: 100px; height: 100px; overflow: visible"><div style="height: 400px"></div></div>' \
             '<div id="auto" style="width: 100px; height: 100px; overflow: auto"><div style="height: 400px"></div></div>'
      got = body_page('', body).evaluate_script(<<~JS)
        (() => {
          const vis = document.getElementById('vis'), auto = document.getElementById('auto');
          vis.scrollTo(0, 50); auto.scrollTo(0, 50);
          vis.scrollBy(0, 10); auto.scrollBy(0, 10);
          return [vis.scrollTop, auto.scrollTop];
        })()
      JS
      expect(got).to eq([0, 60])
    end

    it 'refuses the BODY when its overflow propagates, and accepts it when it does not' do
      # `body { overflow: auto }` propagates to the viewport (CSS Overflow 3.3), so the body is not
      # a scroller — but under `html { overflow: hidden }` the root took an overflow of its own and
      # the body becomes one in its own right. Chrome: 0, then 100.
      propagating = body_page('body{overflow:auto}', '<div style="height: 3000px"></div>')
      own         = body_page('html{overflow:hidden} body{overflow:auto;height:200px}', '<div style="height: 3000px"></div>')
      read = '(() => { document.body.scrollTop = 100; return document.body.scrollTop })()'
      expect([propagating.evaluate_script(read), own.evaluate_script(read)]).to eq([0, 100])
    end

    it 'keeps one on a LISTBOX select, not on a dropdown' do
      # Chrome computes `overflow-x: hidden; overflow-y: scroll` on a `size`d / `multiple` select
      # and honours `select.scrollTop = 40` as far as its rows reach: 17 of four 17px rows in a
      # three-row box, and 0 of two in four. A DROPDOWN scrolls nowhere — its options are not
      # rendered in the control at all — and Chrome computes `clip` on it, which is not a scroll
      # container: the offset stays 0.
      body = '<select id="list" size="3"><option>1</option><option>2</option><option>3</option><option>4</option></select>' \
             '<select id="multi" multiple><option>1</option><option>2</option></select>' \
             '<select id="drop"><option>1</option></select>'
      got = body_page('', body).evaluate_script(<<~JS)
        (() => ['list', 'multi', 'drop'].map(id => {
          const e = document.getElementById(id);
          e.scrollTop = 40;
          return [e.scrollTop, getComputedStyle(e).overflowY];
        }))()
      JS
      expect(got).to eq([[17, 'scroll'], [0, 'scroll'], [0, 'clip']])
    end

    it 'takes a write to a box made scrollable in the same tick' do
      # The gate asks the CASCADE, not the layout pass's memo: that memo only advances when a pass
      # runs, so a panel that gains `overflow: auto` and restores its saved offset before anything
      # reads geometry would have been answered from before the change — and dropped.
      s = body_page('', '<div id="a" style="width: 100px; height: 100px"><div style="height: 400px"></div></div>')
      got = s.evaluate_script(<<~JS)
        (() => {
          const a = document.getElementById('a');
          a.getBoundingClientRect();               // stamp the pass memo while it is NOT scrollable
          a.style.overflow = 'auto';
          a.scrollTop = 40;
          return a.scrollTop;
        })()
      JS
      expect(got).to eq(40)
    end

    it 'puts the document offset on the BODY in quirks mode' do
      # `scrollingElement` is the body there, and Chrome measures the exact inverse of standards
      # mode: the body takes the write and the root ignores it.
      s = session_with('<html><body><div style="height: 3000px"></div></body></html>')
      got = s.evaluate_script(<<~JS)
        (() => {
          document.body.scrollTop = 100;
          document.documentElement.scrollTop = 100;
          return [document.compatMode,
                  document.scrollingElement === document.body,
                  document.body.scrollTop,
                  document.documentElement.scrollTop];
        })()
      JS
      expect(got).to eq(['BackCompat', true, 100, 0])
    end

    # …and that offset IS the viewport's: the body holds none of its own there. Kept on the body, it
    # scrolled nothing — `scrollY` and every rect stayed put, and a `scrollIntoView` (or the scroll
    # WebDriver's click runs first) wrote the root's setter, which quirks mode ignores, so a click on a
    # link below the fold landed outside the viewport. Chrome: 1350 on `scrollY` and `body.scrollTop`
    # alike after the `scrollIntoView`, 0 on the root.
    it 'scrolls the VIEWPORT through the body in quirks mode' do
      s = session_with('<html><body style="margin:0"><div style="height: 2000px"></div><a id="a" href="#">link</a></body></html>')
      got = s.evaluate_script(<<~JS)
        (() => {
          const a = document.getElementById('a');
          a.scrollIntoView();
          return [scrollY, document.body.scrollTop, document.documentElement.scrollTop, a.getBoundingClientRect().y, innerHeight];
        })()
      JS
      expect(got[0]).to be_positive
      expect(got[1]).to eq(got[0])
      expect(got[2]).to eq(0)
      expect(got[3]).to be_between(0, got[4])  # the link is in the viewport it scrolled
    end

    # …through every door: the body's own `scrollTo` / `scrollBy` and the window's, which forward to the scrolling
    # element (Chrome: 400 then 650 on `scrollY` and `body.scrollTop` alike, the root 0; `window.scrollTo(0, 500)`
    # lands at 500).
    it 'scrolls the viewport through body.scrollTo / scrollBy and window.scrollTo in quirks mode' do
      s = session_with('<html><body style="margin:0"><div style="height: 3000px"></div></body></html>')
      got = s.evaluate_script(<<~JS)
        (() => {
          const read = () => [scrollY, document.body.scrollTop, document.documentElement.scrollTop];
          document.body.scrollTo(0, 400);
          const a = read();
          document.body.scrollBy(0, 250);
          const b = read();
          window.scrollTo(0, 500);
          return [a, b, read()];
        })()
      JS
      expect(got).to eq([[400, 400, 0], [650, 650, 0], [500, 500, 0]])
    end

    # …and the body answers the viewport's SIZES there too, so a bottom check `scrollHeight - clientHeight - scrollTop`
    # is one question (Chrome: `body { margin: 50px }` over 3000px of content reports 3100, the viewport's height for
    # `clientHeight`); a body with no box leaves nothing to scroll (Chrome: `window.scrollTo(0, 70)` stays at 0).
    it 'reports the viewport sizes on the body in quirks mode' do
      s = session_with('<html><body style="margin:50px"><div style="height: 3000px"></div></body></html>')
      expect(s.evaluate_script('[document.body.scrollHeight, document.body.clientHeight === innerHeight]')).to eq([3100, true])
      s = session_with('<html><body style="display:none"><div style="height: 3000px"></div></body></html>')
      expect(s.evaluate_script('(() => { window.scrollTo(0, 70); return scrollY; })()')).to eq(0)
    end

    # A body that scrolls ITSELF — its own overflow, under a root whose overflow is not `visible` — is no document
    # scroller: `scrollingElement` is null and the body keeps its own offset (Chrome: null, then 100).
    it 'has no scrolling element in quirks mode when the body scrolls itself' do
      s = session_with('<html style="overflow:hidden"><body style="margin:0;overflow:auto;height:300px"><div style="height: 3000px"></div></body></html>')
      got = s.evaluate_script(<<~JS)
        (() => {
          const none = document.scrollingElement === null;
          document.body.scrollTop = 100;
          return [none, document.body.scrollTop, scrollY];
        })()
      JS
      expect(got).to eq([true, 100, 0])
    end
  end

  # A click in a frame scrolled out of view brings the frame to the user too, box by box out to the page, whatever the frame's
  # origin: ChromeDriver's, and geckodriver's for an element its frame doesn't show — for one it does, that clicks where the
  # frame would be, and nothing hears it. (Chrome 159, Firefox 162, 2026-12-30.)
  it 'scrolls to the frame an element clicked in is in', :every_host_local do
    pages = {
      '/'  => <<~HTML,
        <!doctype html><meta charset=utf-8><body style="margin:0"><div style="height:1500px"></div>
        <div id=s style="height:200px;overflow:auto"><div style="height:700px"></div><iframe id=f src="/f" style="border:0;height:150px"></iframe><div style="height:700px"></div></div>
        <div style="height:2000px"></div>
      HTML
      '/x' => '<!doctype html><meta charset=utf-8><body style="margin:0"><div style="height:1500px"></div><iframe id=f src="http://other.test/f" style="border:0;height:150px"></iframe><div style="height:2000px"></div>',
      '/f' => '<!doctype html><meta charset=utf-8><body style="margin:0"><button id=a>a</button><div style="height:600px"></div><button id=b>b</button><div style="height:600px"></div>'
    }
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [pages.fetch(env['PATH_INFO'])]] })
    shown   = ->(id) {
      at = session.within_frame('f') {
        session.find(id).click
        session.evaluate_script("(() => { const r = document.querySelector('#{id}').getBoundingClientRect(); return [r.top, r.bottom]; })()")
      }
      session.evaluate_script(<<~JS, *at)
        (() => {
          const f = document.getElementById('f').getBoundingClientRect(), s = document.getElementById('s')?.getBoundingClientRect() ?? {top: 0, bottom: innerHeight};
          const [top, bottom] = [f.top + arguments[0], f.top + arguments[1]];
          return scrollY > 0 && top >= Math.max(s.top, 0) && bottom <= Math.min(s.bottom, innerHeight);
        })()
      JS
    }
    got = %w[/ /x].product(%w[#a #b]).to_h {|path, id|
      session.visit path
      [[path, id], shown.call(id)]
    }
    expect(got.values).to all(be(true)), got.inspect
  end
end
