require 'capybara/simulated'
require_relative 'support/poll_until'
require_relative 'support/session_teardown'

# A ResizeObserver's gather and its entries read ONE answer (resize_observation.rs): content `content-visibility: hidden`
# skips has none to tell of until it is shown (Chrome and Firefox) — when the gather measured its box and the entry did not,
# the observation never settled and reported a loop every frame. A page-set `devicePixelRatio` is no ratio of the display's at
# all: its device pixels are the engine's (viewport.rs `DEVICE_PIXEL_RATIO`), whatever the page writes.
RSpec.describe 'Resize observations' do
  let(:html) {
    <<~'HTML'
      <!doctype html><meta charset=utf-8><body>
      <div style="content-visibility:hidden"><div id=cv style="width:10px;height:10px"></div></div>
      <div id=a style="width:10px;height:7px"></div>
      <script>
        window.calls = 0; window.errors = 0;
        addEventListener('error', () => errors++);
        new ResizeObserver(() => calls++).observe(cv);
        window.devicePixelRatio = -2;
        new ResizeObserver(() => calls++).observe(a, {box: 'device-pixel-content-box'});
        let frames = 0; const f = () => { if (++frames < 10) requestAnimationFrame(f); else document.body.append(Object.assign(document.createElement('p'), {id: 'done', textContent: 'done'})); }; requestAnimationFrame(f);
      </script>
    HTML
  }
  let(:session) { simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }) }

  it 'settles an observation of skipped content, and of a device-pixel box at a ratio that is none' do
    session.visit '/'
    expect(session).to have_css('#done')
    expect(session.evaluate_script('[calls, errors]')).to eq([1, 0])
  end

  # The device-pixel-content-box is in the display's device pixels, whatever `devicePixelRatio` a page writes over the
  # Window's (Replaceable) getter: one a CSS pixel here.
  it 'measures a device-pixel box in the display\'s pixels, not a page-written ratio' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><div id=a style="width:10px;height:7px"></div>']] })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      window.devicePixelRatio = 2;
      new ResizeObserver(([e]) => done([e.devicePixelContentBoxSize[0].inlineSize, e.devicePixelContentBoxSize[0].blockSize, devicePixelRatio]))
        .observe(a, {box: 'device-pixel-content-box'});
    JS
    expect(got).to eq([10, 7, 2])
  end

  # …those its box is painted on, its edges each on a whole one: of three as wide as a third of 100, 33, 34 and 33
  # (Chrome's figures).
  it 'counts the device pixels between the edges a box is painted with' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><style>body{margin:0}div{display:flex;width:100px;height:9px}i{flex:1}</style><div><i></i><i></i><i></i></div>']] })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], ro = new ResizeObserver((es) => done(es.map((e) => e.devicePixelContentBoxSize[0].inlineSize)));
      document.querySelectorAll('i').forEach((i) => ro.observe(i, {box: 'device-pixel-content-box'}));
    JS
    expect(got).to eq([33, 34, 33])
  end

  # An SVG graphics element's boxes are its bounding box (Resize Observer §3.3.1), in its user space — no transform, no
  # stroke, no zoom of it — whichever it is given by: a geometry attribute, a path's data, its children (Chrome and
  # Firefox, each figure; Chrome alone swaps `vertical`'s inline and block sizes back).
  it "observes an SVG element's bounding box" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8>
      <svg width=300 height=200 viewBox="0 0 150 100">
        <rect id=rect x=10 y=10 width=20 height=10 stroke=red stroke-width=4 transform="rotate(45)" /><circle id=circle r=7.5 /><path id=path d="M0 0L10 10" />
        <g id=g><rect width=10 height=5 /><rect x=20 y=20 width=10 height=5 /></g><rect id=vertical width=20 height=10 style="writing-mode:vertical-rl" />
      </svg>
      <div style="zoom:2"><svg width=100 height=50><rect id=zoomed width=10.2 height=5 /></svg></div>
      <script>
        window.log = [];
        const ro = new ResizeObserver((es) => log.push(es.map((e) => [e.target.id, e.contentRect.x, e.contentRect.y, e.contentRect.width, e.contentRect.height, e.borderBoxSize[0].inlineSize].map((v) => +v.toFixed?.(2) || v).join(' '))));
        for (const el of [rect, circle, path, g, vertical, zoomed]) ro.observe(el);
      </script>
    HTML
    s.visit '/'
    expect(poll_until { s.evaluate_script('log.length === 1 && log[0]') }).to eq(
      ['rect 0 0 20 10 20', 'circle 0 0 15 15 15', 'path 0 0 10 10 10', 'g 0 0 30 25 30', 'vertical 0 0 20 10 10', 'zoomed 0 0 10.2 5 10.2']
    )
    s.execute_script("rect.setAttribute('width', 30); circle.setAttribute('r', 9); path.setAttribute('d', 'M0 0L5 5'); g.lastElementChild.remove()")
    expect(poll_until { s.evaluate_script('log[1]') }).to eq(['rect 0 0 30 10 30', 'circle 0 0 18 18 18', 'path 0 0 5 5 5', 'g 0 0 10 5 10'])
  end

  # A `<foreignObject>`'s content is laid out in it, an `<svg>` in there among it: each has a box of its own to observe
  # (Chrome and Firefox).
  it 'observes the boxes inside a foreignObject' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8>
      <svg width=300 height=200><foreignObject id=object width=50% height=60><div id=div style="height:50%"></div><svg id=svg width=50% height=10></svg></foreignObject></svg>
      <script>
        window.log = [];
        const ro = new ResizeObserver((es) => log.push(es.map((e) => [e.target.id, e.contentRect.width, e.contentRect.height].join(' '))));
        for (const el of [object, div, svg]) ro.observe(el);
      </script>
    HTML
    s.visit '/'
    expect(poll_until { s.evaluate_script('log.length === 1 && log[0]') }).to eq(['object 150 60', 'div 150 30', 'svg 75 10'])
    s.execute_script("object.setAttribute('width', 80)")
    expect(poll_until { s.evaluate_script('log[1]') }).to eq(['object 80 60', 'div 80 30', 'svg 40 10'])
  end

  # A target observed again with the same box keeps its observation, its last reported size with it — so one re-observed by
  # its own callback settles, and reports no loop (Chrome, Firefox and WPT notify.html; the text unobserves it first —
  # w3c/csswg-drafts#12902, open). With another box it is observed anew.
  it 'keeps the observation of a target observed again with the same box' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><div id=a style="width:10px;height:7px"></div>
      <script>
        window.log = [];
        addEventListener('error', (e) => log.push(e.message));
        const again = new ResizeObserver(() => { log.push('again'); again.observe(a); });
        again.observe(a);
        const other = new ResizeObserver(() => { if (log.push('other') < 6) other.observe(a, {box: 'border-box'}); });
        other.observe(a);
        let frames = 0; const f = () => { if (++frames < 10) requestAnimationFrame(f); else window.done = true; }; requestAnimationFrame(f);
      </script>
    HTML
    s.visit '/'
    poll_until { s.evaluate_script('window.done') }
    expect(s.evaluate_script('log')).to eq(['again', 'other', 'ResizeObserver loop completed with undelivered notifications.', 'other'])
  end

  # An SVG document is laid out as any other: its root as large as the viewport where nothing sizes it, whatever its view
  # box, and a `<foreignObject>`'s content in boxes, which are observed and hit (Chrome's and Firefox's figures).
  it 'observes the content of a foreignObject in an SVG document' do
    page = lambda {|attrs|
      <<~SVG
        <svg xmlns="http://www.w3.org/2000/svg" xmlns:h="http://www.w3.org/1999/xhtml" #{attrs}>
          <foreignObject id="f" x="10" width="50%" height="50">
            <h:div id="d" style="height:20px"/>
            <svg id="s" width="50" height="60"><circle id="c" cx="10" cy="10" r="5"/></svg>
          </foreignObject>
        </svg>
      SVG
    }
    bodies = {'/plain' => page.(''), '/sized' => page.('width="200" viewBox="0 0 100 50"')}
    s = simulated_session(->(env) { [200, {'content-type' => 'image/svg+xml'}, [bodies.fetch(env['PATH_INFO'], '')]] })
    read = <<~'JS'
      (() => {
        const r = (e) => { const b = e.getBoundingClientRect(); return [b.x, b.y, b.width, b.height]; };
        return [document.documentElement, f, d].map(r);
      })()
    JS
    s.visit '/sized'
    expect(s.evaluate_script(read)).to eq([[0, 0, 200, 768], [20, 334, 100, 100], [20, 334, 100, 40]])
    s.visit '/plain'
    expect(s.evaluate_script(read)).to eq([[0, 0, 1024, 768], [10, 0, 512, 50], [10, 0, 512, 20]])
    expect(s.evaluate_script('[document.elementFromPoint(15, 5), document.elementFromPoint(20, 30)].map((e) => e.id)')).to eq(%w[d c])
    s.execute_script('window.seen = []; new ResizeObserver((es) => seen.push(es[0].contentRect.width)).observe(s)')
    poll_until { s.evaluate_script('seen.length') == 1 }
    s.execute_script('s.setAttribute("width", 40)')
    poll_until { s.evaluate_script('seen.length') == 2 }
    expect(s.evaluate_script('seen')).to eq([50, 40])
  end
end
