require 'capybara/simulated'
require_relative 'support/poll_until'
require_relative 'support/session_teardown'

# IntersectionObserver's geometry (intersection.rs): a target's box clipped by every box between it and the root that
# clips its overflow, then by the root rectangle — a root element's PADDING box where it clips (its border box was used),
# grown by the margin, percentages of its size. Every figure Chrome's (2026-10-10); the viewport size aside (Chrome's
# window here was 800x457). Not compared: an ancestor with `overflow-x: hidden` alone, whose computed `overflow-y: auto`
# gives Chrome a classic scrollbar this engine does not model.
RSpec.describe 'Intersection geometry' do
  let(:html) {
    <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0}
      #s{position:absolute;left:20px;top:20px;width:100px;height:100px;overflow:hidden;border:10px solid;padding:5px}
      #t{width:50px;height:50px;margin-left:80px;margin-top:20px}
      .c{position:absolute;width:40px;height:40px} .c div{width:20px;height:80px;margin-left:30px}</style>
      <div id=s><div id=t></div></div>
      <div class=c style="left:300px;top:10px;overflow:hidden"><div id=h></div></div>
      <div class=c style="left:500px;top:10px;overflow:clip"><div id=k></div></div>
      <script>
        const r = (b) => [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 100) / 100).join(',');
        window.res = {};
        const mk = (name, el, opts) => new IntersectionObserver((es) => {
          const e = es[0]; res[name] = [r(e.intersectionRect), e.rootBounds && r(e.rootBounds), Math.round(e.intersectionRatio * 1000) / 1000];
        }, opts).observe(el);
        mk('implicit', t, {}); mk('root', t, {root: s}); mk('margin', t, {root: s, rootMargin: '10% 0px'});
        mk('hidden', h, {}); mk('clip', k, {});
      </script>
    HTML
  }
  let(:session) { simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }) }

  it 'clips a target by the boxes up to its root, against the root padding box' do
    session.visit '/'
    expect(session.evaluate_script('Object.keys(res).length')).to eq(5)
    got = session.evaluate_script('res')
    expect(got['implicit'][0]).to eq('115,55,25,50')
    expect(got['root']).to eq(['115,55,25,50', '30,30,110,110', 0.5])
    expect(got['margin']).to eq(['115,55,25,50', '30,19,110,132', 0.5])
    expect([got['hidden'][0], got['clip'][0]]).to eq(['330,10,10,40', '530,10,10,40'])
  end

  # (…an infinite-scroll sentinel just below a scroller's scrollport, watched with a margin: intersecting — the root is
  # no clip of its own target's; and a target in a frame under its root there, or under the frame's document)
  it 'intersects a target below the scrollport within the margin, and one in a frame against a root there' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0}</style>
      <div id=sc style="height:100px;width:100px;overflow:hidden"><div style="height:150px"></div><div id=s style="height:20px"></div></div>
      <iframe id=f style="border:0;width:300px;height:200px" srcdoc="<style>body{margin:0}</style><div id=r style='margin-left:100px;width:100px;height:100px;overflow:hidden'><div id=x style='margin-left:80px;width:50px;height:50px'></div></div>"></iframe>
      <script>
        window.res = {};
        const mk = (name, el, opts) => new IntersectionObserver((es) => { res[name] = [es[0].isIntersecting, es[0].intersectionRatio]; }, opts).observe(el);
        mk('margin', s, {root: sc, rootMargin: '100px 0px'}); mk('nomargin', s, {root: sc});
        f.onload = () => { const d = f.contentDocument; mk('frameRoot', d.getElementById('x'), {root: d.getElementById('r')}); mk('frameDoc', d.getElementById('x'), {root: d}); };
      </script>
    HTML
    s2 = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s2.visit '/'
    expect(s2.evaluate_script('Object.keys(res).length')).to eq(4)
    expect(s2.evaluate_script('res')).to eq('margin' => [true, 1], 'nomargin' => [false, 0], 'frameRoot' => [true, 0.4], 'frameDoc' => [true, 0.4])
  end

  # A frame's target against the implicit root, which is the top-level viewport: clipped by each document's viewport on the
  # way up to it, under the transforms of their frames, whichever realm observes it, and told of a scroll of any (§3.2.8
  # "compute the intersection"). A margin grows that root; a scroll margin, a frame's viewport as any scrollport — neither for
  # a target whose origin is another than the page's, whose entry has no root bounds either (§2.2). (Chrome's figures;
  # Firefox's too but for `rootBounds`, grown there by the scroll margin.)
  it "clips a frame's target by every viewport up to the page's" do
    doc  = '<body style="margin:0"><div style="height:20px"></div><div id=t style="width:50px;height:50px"></div>'
    page = <<~HTML
      <!doctype html><meta charset=utf-8><style>body{margin:0;height:4000px} iframe{position:absolute;left:0;border:5px solid}</style>
      <iframe id=near style="top:100px;left:-30px;transform:scale(2);transform-origin:0 0" width=100 height=60 srcdoc='#{doc}'></iframe>
      <iframe id=below style="top:3000px" width=100 height=100 srcdoc='#{doc}'></iframe>
      <iframe style="top:3000px" width=100 height=100 sandbox=allow-scripts srcdoc='#{doc}<script>new IntersectionObserver((es) => { const e = es.at(-1); parent.postMessage([e.isIntersecting, e.rootBounds], "*"); }, {scrollMargin: "5000px", rootMargin: "5000px"}).observe(t)</script>'></iframe>
      <script>
        window.res = {};
        const r = (b) => [b.x, b.y, b.width, b.height].join(',');
        onmessage = (e) => { res.foreign = e.data; };
        const mk = (name, w, el, opts) => new w.IntersectionObserver((es) => { const e = es.at(-1); res[name] = [r(e.intersectionRect), e.intersectionRatio, r(e.rootBounds)]; }, opts).observe(el);
        onload = () => {
          for (const f of [near, below]) {
            const w = f.contentWindow, target = w.document.getElementById('t');
            mk(f.id, window, target, {}); mk(f.id + '-own', w, target, {}); mk(f.id + '-margin', window, target, {rootMargin: '5000px'}); mk(f.id + '-scroll', window, target, {scrollMargin: '5000px'});
          }
        };
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    poll_until { s.evaluate_script('Object.keys(res).length') == 9 }
    top, grown = ['0,0,1024,768', '-5000,-5000,11024,10768']
    got = s.evaluate_script('res')
    expect(got).to eq(
      'near'         => ['10,20,40,40', 0.64, top],
      'near-own'     => ['10,20,40,40', 0.64, top],
      'near-margin'  => ['0,20,50,40', 0.8, grown],
      'near-scroll'  => ['0,20,50,50', 1, top],
      'below'        => ['0,0,0,0', 0, top],
      'below-own'    => ['0,0,0,0', 0, top],
      'below-margin' => ['0,20,50,50', 1, grown],
      'below-scroll' => ['0,20,50,50', 1, top],
      'foreign'      => [false, nil]
    )
    s.execute_script('scrollTo(0, 2600)')
    seen = '[res.near, res["near-own"], res.below, res["below-own"]].map((r) => r[1])'
    expect(poll_until { s.evaluate_script(seen).then {|ratios| ratios if ratios == [0, 0, 1, 1] } }).to eq([0, 0, 1, 1])
  end

  # A scroll margin grows each scroll container's scrollport between the target and the root, its `clip-path` with it —
  # not an `overflow: clip` box's, which is none — and the root's own; percentages are of the scrollport. (Chrome's
  # figures, and Firefox's but for the `clip-path`, which clips nothing there, and the scroll margin of a root element, which
  # it leaves out.)
  it 'grows the scrollports up to the root by the scroll margin' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>
        .s{position:absolute;top:0;width:100px;height:100px} .s::before{content:'';display:block;height:110px} .t{width:50px;height:50px}
      </style>
      <div class=s style="left:0;overflow:hidden"><div class=t id=hidden></div></div>
      <div class=s style="left:150px;overflow:clip"><div class=t id=clip></div></div>
      <div class=s style="left:300px;overflow:hidden;clip-path:inset(5px)"><div class=t id=path></div></div>
      <div class=s style="left:450px;overflow:hidden;transform:scale(2);transform-origin:0 0"><div class=t id=scaled></div></div>
      <div class=s style="left:750px;overflow:hidden" id=root><div class=t id=inRoot></div></div>
      <script>
        window.res = {};
        const mk = (name, el, opts) => new IntersectionObserver(([e]) => { res[name] = [e.isIntersecting, Math.round(e.intersectionRatio * 1000) / 1000]; }, opts).observe(el);
        for (const el of [hidden, clip, path, scaled]) mk(el.id, el, {scrollMargin: '20px'});
        mk('percent', hidden, {scrollMargin: '30% 0px'}); mk('none', hidden, {});
        mk('root', inRoot, {root: root, scrollMargin: '20px'}); mk('both', inRoot, {root: root, scrollMargin: '20px', rootMargin: '10px'});
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('Object.keys(res).length')).to eq(8)
    expect(s.evaluate_script('res')).to eq(
      'hidden'  => [true, 0.2],
      'clip'    => [false, 0],
      'path'    => [true, 0.1],
      'scaled'  => [true, 0.2],
      'percent' => [true, 0.4],
      'none'    => [false, 0],
      'root'    => [true, 0.2],
      'both'    => [true, 0.4]
    )
  end

  # An SVG graphics element is observed with its stroke, clipped by the `<svg>`s it is in — an outer one, inline or not,
  # at its content box — and its ancestors' `clip-path`, moved by a transform (Chrome's figures; Firefox clips at the
  # outer one's padding box, and by no `clip-path`).
  it 'clips an SVG target by its viewports and clip paths' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{position:absolute;top:0} div{height:200px}</style>
      <div><svg style="position:static" width=100 height=100><rect id=inline x=50 width=100 height=50 /></svg></div>
      <svg style="left:200px;padding:10px" width=100 height=100><rect id=padded x=-10 width=50 height=50 stroke=red stroke-width=10 /></svg>
      <svg style="left:400px" width=100 height=100><svg x=50 y=50 width=20 height=20><rect id=inner width=50 height=50 /></svg></svg>
      <svg style="left:600px" width=100 height=100><clipPath id=cp><rect x=10 y=10 width=10 height=10 /></clipPath><g clip-path="url(#cp)" transform="scale(2)"><rect id=clipped width=50 height=50 /></g></svg>
      <svg style="left:800px;overflow:visible" width=100 height=100><rect id=shown x=50 width=100 height=50 /></svg>
      <script>
        window.res = {};
        const r = (b) => [b.x, b.y, b.width, b.height].join(' ');
        for (const el of [inline, padded, inner, clipped, shown]) {
          new IntersectionObserver((es) => { (res[el.id] ??= []).push(...es.map((e) => r(e.boundingClientRect) + ' | ' + r(e.intersectionRect))); }).observe(el);
        }
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('Object.keys(res).length')).to eq(5)
    expect(s.evaluate_script('res')).to eq(
      'inline'  => ['50 0 100 50 | 50 0 50 50'],
      'padded'  => ['195 5 60 60 | 210 10 45 55'],
      'inner'   => ['450 50 50 50 | 450 50 20 20'],
      'clipped' => ['600 0 100 100 | 620 20 20 20'],
      'shown'   => ['850 0 100 50 | 850 0 100 50']
    )
    s.execute_script("inline.style.transform = 'translate(0, 150px)'")
    expect(poll_until { s.evaluate_script('res.inline[1]') }).to eq('50 150 100 50 | 0 0 0 0')
  end

  # What a `clip-path` leaves is measured with the content of its `<clipPath>` styled — its text in a face nothing measured
  # before, a size and a transform the style sheet gives it, a child it hides — and where that is nothing, no area at the
  # corner of the box clipped still intersects; a frame's own clips what is in the frame (Chrome's figures; Firefox clips
  # a target by no `clip-path`).
  it 'clips a target by what a clip-path leaves, its content styled' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0} iframe{border:0;width:200px;height:100px} .c{width:60px;height:40px} .t{width:40px;height:20px}
      .sized{width:30px;height:15px;font-size:30px} .moved{transform:translate(10px,0)} .hidden{display:none}</style>
      <svg width=0 height=0 style="position:absolute">
        <clipPath id=text><text class=sized y=20>hey</text></clipPath>
        <clipPath id=sized><rect class=sized /></clipPath>
        <clipPath id=moved><rect class=moved width=20 height=20 /></clipPath>
        <clipPath id=hidden><rect class=hidden width=20 height=20 /><rect width=10 height=10 /></clipPath>
        <clipPath id=empty></clipPath>
      </svg>
      <script>
        window.res = {};
        const r = (b) => [b.x, b.y, b.width, b.height].join(',');
        const observe = (name, el) => new IntersectionObserver((es) => { const e = es.at(-1); res[name] = [r(e.intersectionRect), e.isIntersecting, e.intersectionRatio]; }).observe(el);
        const paths = {text: 'url(#text)', sized: 'url(#sized)', moved: 'url(#moved)', hidden: 'url(#hidden)', empty: 'url(#empty)', inset: 'inset(100%)', circle: 'circle(0)'};
        for (const [name, path] of Object.entries(paths)) {
          document.body.insertAdjacentHTML('beforeend', `<div class=c style="clip-path:${path}"><div class=t></div></div>`);
          observe(name, document.body.lastElementChild.firstElementChild);
        }
        for (const [name, path] of [['frame', 'inset(0 0 80px)'], ['nothing', 'inset(100%)']]) {
          const frame = document.createElement('iframe');
          frame.style.clipPath = path;
          frame.srcdoc = '<body style="margin:0"><div id=t style="width:50px;height:50px"></div>';
          frame.onload = () => observe(name, frame.contentDocument.getElementById('t'));
          document.body.append(frame);
        }
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    poll_until { s.evaluate_script('Object.keys(res).length') == 9 }
    expect(s.evaluate_script('res')).to eq(
      'text'    => ['0,0,40,20', true, 1],
      'sized'   => ['0,40,30,15', true, 0.5625],
      'moved'   => ['10,80,20,20', true, 0.5],
      'hidden'  => ['0,120,10,10', true, 0.125],
      'empty'   => ['0,160,0,0', true, 0],
      'inset'   => ['0,200,0,0', true, 0],
      'circle'  => ['0,240,0,0', true, 0],
      'frame'   => ['0,0,50,20', true, 0.4],
      'nothing' => ['0,0,0,0', true, 0]
    )
  end

  # The rectangle around what a rotated frame shows of a target, back in the target's document, can be larger than the
  # target: its ratio is 1. A frame drawn on edge, or at no size, still shows a target there — "even if the intersection
  # has zero area" (§2.2.3 `isIntersecting`) — in a rectangle that can't be taken back into its document, and is left
  # where it is drawn (Chrome's and Firefox's figures).
  it 'intersects a target in a frame a transform turns or flattens' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0} iframe{display:block;border:0;width:200px;height:100px}</style>
      <body><script>
        window.res = {};
        const r = (b) => [b.x, b.y, b.width, b.height].map(Math.round).join(',');
        for (const transform of ['rotate(45deg)', 'scale(0)', 'scaleX(0)', 'rotateY(90deg)']) {
          const frame = document.createElement('iframe');
          frame.style.transform = transform;
          frame.srcdoc = '<body style="margin:0"><div id=t style="width:50px;height:50px"></div>';
          frame.onload = () => new IntersectionObserver((es) => {
            const e = es.at(-1);
            res[transform] = [r(e.intersectionRect), e.isIntersecting, e.intersectionRatio];
          }).observe(frame.contentDocument.getElementById('t'));
          document.body.append(frame);
        }
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    poll_until { s.evaluate_script('Object.keys(res).length') == 4 }
    expect(s.evaluate_script('res')).to eq(
      'rotate(45deg)'  => ['15,15,60,60', true, 1],
      'scale(0)'       => ['100,150,0,0', true, 0],
      'scaleX(0)'      => ['100,200,0,50', true, 0],
      'rotateY(90deg)' => ['100,300,0,50', true, 0]
    )
  end

  # A target with no box, or under no root of the observer's, has zeros for its root bounds too (Chrome, Firefox and WPT,
  # display-none.html; the text keeps the root's — w3c/IntersectionObserver#137, open). One only clipped away keeps them.
  it 'gives a target it skips zero root bounds' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0}</style>
      <div id=root style="width:100px;height:100px"><div style="width:50px;height:50px;overflow:hidden"><p style="margin:0;height:90px"></p><i id=away style="display:block;height:10px"></i></div></div>
      <div id=none style="display:none"></div><div id=outside>x</div>
      <script>
        window.res = {};
        const mk = (name, el, opts) => new IntersectionObserver(([e]) => { const b = e.rootBounds; res[name] = [e.isIntersecting, b.width, b.height, e.boundingClientRect.width]; }, opts).observe(el);
        mk('none', none, {}); mk('outside', outside, {root}); mk('away', away, {root});
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('Object.keys(res).length')).to eq(3)
    expect(s.evaluate_script('res')).to eq('none' => [false, 0, 0, 0], 'outside' => [false, 0, 0, 0], 'away' => [false, 100, 100, 50])
  end

  # A target in no place in the viewport is one skipped too: in a frame of no box (Chrome and Firefox), however deep, and
  # in a document of no browsing context now, its frame removed or gone on to another (Firefox; Chrome notifies nothing of
  # that one) — so one that did not intersect has nothing to tell, and none is held to the frame's own viewport.
  it 'gives a target zeros in a frame of no box, or one removed or navigated away' do
    page = <<~'HTML'
      <!doctype html><meta charset=utf-8><style>body{margin:0} iframe{border:0;display:block;width:200px;height:100px}</style>
      <body><script>
        window.log = {};
        const r = (b) => [b.x, b.y, b.width, b.height].join(',');
        window.observe = (name, el) => new IntersectionObserver((es) => { for (const e of es) (log[name] ??= []).push([e.isIntersecting, r(e.boundingClientRect), r(e.rootBounds)].join(' ')); }).observe(el);
        const content = (top) => `<body style="margin:0"><div id=t style="margin-top:${top}px;width:50px;height:50px"></div>`;
        window.targets = {};
        const add = (name, srcdoc, ask = (d) => d) => {
          const f = document.createElement('iframe');
          f.id = name;
          f.srcdoc = srcdoc;
          f.addEventListener('load', () => observe(name, targets[name] = ask(f.contentDocument).getElementById('t')), {once: true});
          document.body.append(f);
        };
        for (const name of ['removed', 'navigated', 'emptied']) add(name, content(300));
        add('seen', content(0));
        add('hidden', content(0));
        add('nested', `<iframe id=inner srcdoc='${content(0)}'></iframe>`, (d) => d.getElementById('inner').contentDocument);
      </script>
    HTML
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    poll_until { s.evaluate_script('Object.keys(log).length') == 6 }
    away, seen = ['false 0,300,50,50 0,0,1024,768', 'true 0,0,50,50 0,0,1024,768']
    expect(s.evaluate_script('log')).to eq('removed' => [away], 'navigated' => [away], 'emptied' => [away], 'seen' => [seen], 'hidden' => [seen], 'nested' => [seen])

    s.execute_script(<<~JS)
      log = {};
      const box = document.createElement('div');
      emptied.replaceWith(box);
      box.innerHTML = '';
      removed.remove();
      seen.remove();
      hidden.style.display = nested.style.display = 'none';
      navigated.onload = () => { window.gone = true; observe('late', targets.navigated); };
      navigated.srcdoc = '<p>new';
    JS
    poll_until { s.evaluate_script('window.gone && log.late') }
    zeros = ['false 0,0,0,0 0,0,0,0']
    expect(s.evaluate_script('log')).to eq('seen' => zeros, 'hidden' => zeros, 'nested' => zeros, 'late' => zeros)
  end

  # …nor in a window closed, or gone on to its next document.
  it 'gives a target observed in the document of a window navigated away or closed zeros' do
    app = ->(env) {
      frame = env['PATH_INFO'] == '/next' ? '' : '<iframe srcdoc="<p id=q>q"></iframe>'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><title>#{env['PATH_INFO']}</title><p id=t>t</p>#{frame}"]]
    }
    %w[navigated closed].each do |way|
      s = simulated_session(app)
      s.visit '/'
      s.execute_script("window.log = []; window.w = window.open('/pop')")
      poll_until { s.evaluate_script("w.document.readyState == 'complete' && !!w.frames[0].document.getElementById('q')") }
      s.execute_script("window.kept = [w.document.getElementById('t'), w.frames[0].document.getElementById('q')]")
      if way == 'closed'
        s.execute_script('w.close()')
        poll_until { s.evaluate_script('w.closed') }
      else
        s.execute_script("w.location = '/next'")
        poll_until { s.evaluate_script("w.document.title == '/next'") }
      end
      s.execute_script(<<~JS)
        for (const el of kept) new IntersectionObserver((es) => {
          for (const e of es) log.push([e.isIntersecting, ...[e.boundingClientRect, e.rootBounds].map((b) => [b.x, b.y, b.width, b.height].join(','))].join(' '));
        }).observe(el);
      JS
      poll_until { s.evaluate_script('log.length') == 2 }
      expect(s.evaluate_script('log')).to eq(['false 0,0,0,0 0,0,0,0'] * 2), way
    end
  end

  # css-contain-2 §4: what skipped contents hold is "as if it was not rendered" to it (Chrome 159 and Firefox 162).
  it 'has nothing in skipped contents intersect till they are shown' do
    {
      '<details id=w><summary>s</summary><p id=t>t</p></details>'                    => 'w.open = true',
      '<div id=w style="content-visibility: hidden"><div><p id=t>t</p></div></div>' => "w.style.contentVisibility = 'visible'"
    }.each do |html, show|
      s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{html}"]] })
      s.visit '/'
      s.execute_script(<<~JS)
        window.log = [];
        new IntersectionObserver((es) => es.forEach((e) => log.push([e.isIntersecting, e.boundingClientRect.width > 0]))).observe(t);
      JS
      poll_until { s.evaluate_script('log.length') == 1 }
      s.execute_script(show)
      poll_until { s.evaluate_script('log.length') == 2 }
      expect(s.evaluate_script('log')).to eq([[false, false], [true, true]]), html
    end
  end

  # What a container clips its content to is asked once an update, however many targets are in it: its reference box and
  # its region are all of its content's geometry, which each of 1500 circles took anew — a hundred times an unclipped
  # container's update.
  it 'measures many targets in one clipped container as it does in one that clips nothing' do
    cost = ->(clip) {
      s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
        <!doctype html><meta charset=utf-8><style>body{margin:0;height:9000px}</style>
        <svg width=500 height=400><clipPath id=c><rect width=500 height=400 /></clipPath><g id=g #{clip}></g></svg>
        <script>
          window.seen = 0;
          g.innerHTML = Array.from({length: 1500}, (_, i) => `<circle cx=${i % 500} cy=${i % 400} r=3 />`).join('');
          const io = new IntersectionObserver((es) => { seen += es.length; });
          for (const circle of g.children) io.observe(circle);
        </script>
      HTML
      s.visit '/'
      poll_until { s.evaluate_script('seen') == 1500 }
      (1..5).map {|y|
        s.execute_script("scrollTo(0, #{y})")
        from = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        s.driver.run_event_loop_frame 16
        Process.clock_gettime(Process::CLOCK_MONOTONIC) - from
      }.min
    }
    plain = cost.call('')
    ['clip-path="url(#c)"', 'style="clip-path:inset(0)"'].each do |clip|
      expect(cost.call(clip)).to be < plain * 15
    end
  end
end
