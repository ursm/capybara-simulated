# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Small members of SVG's DOM, and what an SVG element makes of HTML's `inert`: measured in Chrome 159 and Firefox 162.
RSpec.describe "SVG's small members" do
  def session(body)
    @session = simulated_session(->(env) {
      env['PATH_INFO'] == '/' ? [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body style=\"margin: 0\">#{body}"]] : [200, {'content-type' => 'text/html'}, ["<p>at #{env['PATH_INFO']} from [#{env['HTTP_REFERER']}]</p>"]]
    })
    @session.visit '/'
    @session
  end

  def js(source) = @session.evaluate_script("(() => { #{source} })()")

  # Both, but where the two part: an inner `<svg>` is on its fragment's timeline, which it neither pauses nor seeks, as
  # SVG Animations §5.8 and Firefox have it (Chrome gives it its own); a time set before a timeline has begun is where
  # it begins, as the text and Chrome have it (Firefox forgets it). No time passes in a script, so a paused one's is
  # exact.
  it 'pauses and seeks the timeline of an SVG document fragment by its outermost svg' do
    session '<svg id=o><svg id=i></svg></svg><script>early = o.getCurrentTime()</script>'
    expect(js('return [early, typeof o.getCurrentTime(), o.animationsPaused()]')).to eq([0, 'number', false])
    expect(js('i.pauseAnimations(); return [i.animationsPaused(), o.animationsPaused()]')).to eq([false, false])
    expect(js('o.pauseAnimations(); return [i.animationsPaused(), o.animationsPaused()]')).to eq([true, true])
    expect(js('o.setCurrentTime(7.5); i.setCurrentTime(3); return [o.getCurrentTime(), i.getCurrentTime()]')).to eq([7.5, 7.5])
    expect(js('o.setCurrentTime(-2); return o.getCurrentTime()')).to eq(0)
    # (…a `float`)
    expect(js('o.setCurrentTime(1.23456); return o.getCurrentTime()')).to eq(1.2345600128173828)
    expect(js('try { o.setCurrentTime(NaN) } catch (e) { return e.name }')).to eq('TypeError')
  end

  it 'runs a timeline with the clock, from the load or the insertion, and holds it while it is paused' do
    s = session('<svg id=o></svg><svg id=p></svg><p id=out></p>')
    s.execute_script(<<~JS)
      o.setCurrentTime(10);
      p.pauseAnimations();
      p.setCurrentTime(4);
      setTimeout(() => {
        const late = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        document.body.append(late);
        const begun = late.getCurrentTime();
        p.unpauseAnimations();
        const held = p.getCurrentTime();
        setTimeout(() => {
          out.textContent = [o.getCurrentTime(), begun, late.getCurrentTime(), held, p.getCurrentTime()].map((t) => t.toFixed(1)).join(' ');
        }, 1000);
      }, 2000);
    JS
    expect(s).to have_css('#out', text: '13.0 0.0 1.0 4.0 5.0', wait: 10)
  end

  it 'begins the timeline of an svg made by a script as it is inserted, where it was seeked' do
    session ''
    expect(js(<<~JS)).to eq([0, false, 0, true, 5, true, 5, true])
      const n = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
      const read = () => [n.getCurrentTime(), n.animationsPaused()];
      const out = read();
      n.setCurrentTime(5);
      n.pauseAnimations();
      out.push(...read());
      document.body.append(n);
      out.push(...read());
      n.remove();
      return [...out, ...read()];
    JS
  end

  it "answers a document's rootElement where its document element is an svg" do
    session '<svg></svg>'
    expect(js(<<~JS)).to eq([true, nil, nil, nil, 'r', nil, nil])
      const parsed = (text) => new DOMParser().parseFromString(text, 'application/xml').rootElement;
      const svg = 'xmlns="http://www.w3.org/2000/svg"';
      const d = Object.getOwnPropertyDescriptor(Document.prototype, 'rootElement');
      return ['get' in d && d.set === undefined, document.rootElement, new Document().rootElement, parsed('<svg/>'),
        parsed(`<svg ${svg} id="r"/>`).id, parsed(`<g ${svg}/>`), parsed('<x/>')];
    JS
  end

  # (…HyperlinkElementUtils, which SVG 2 includes: Firefox 162; Chrome 159 has none of them)
  it "has the parts of a link's URL" do
    session('<svg><a id=a href="/there?q=1#top"></a><a id=b></a></svg>')
    expect(js("return [a.pathname, a.search, a.hash, a.port === location.port, a.origin === location.origin, b.protocol, b.pathname, b.host]")).to eq(['/there', '?q=1', '#top', true, true, ':', '', ''])
    expect(js("a.hash = 'end'; a.pathname = '/here'; b.hash = 'x'; return [a.getAttribute('href') === location.origin + '/here?q=1#end', a.href.baseVal === a.getAttribute('href'), b.hasAttribute('href')]")).to eq([true, true, false])
  end

  it "reflects a link's attributes, and follows it by them" do
    s = session('<svg><a id=a href="/there" download="x.txt" ping="/p1 /p2" referrerpolicy="No-Referrer" hreflang=en type=t><rect id=r width=20 height=20 /></a></svg>')
    expect(js('return [a.download, a.ping, a.referrerPolicy, a.hreflang, a.type]')).to eq(['x.txt', '/p1 /p2', 'no-referrer', 'en', 't'])
    expect(js(<<~JS)).to eq(['q', '  /z ', 'bogus', '', 'origin', '', 'fr', 'u'])
      Object.assign(a, { download: 'q', ping: '  /z ', referrerPolicy: 'bogus', hreflang: 'fr', type: 'u' });
      const out = [a.getAttribute('download'), a.getAttribute('ping'), a.getAttribute('referrerpolicy'), a.referrerPolicy];
      a.referrerPolicy = 'origin';
      out.push(a.referrerPolicy);
      a.removeAttribute('download');
      return [...out, a.download, a.getAttribute('hreflang'), a.getAttribute('type')];
    JS
    js("a.referrerPolicy = 'no-referrer'")
    s.find('#r').click
    expect(s).to have_text('at /there from []')
  end

  # …HTML's `inert` is no attribute of an SVG element's, but an SVG element in an inert HTML one is inert.
  it 'hits and focuses an SVG element with an inert attribute' do
    session <<~HTML
      <svg width=100 height=60 style="display: block">
        <rect id=r inert tabindex=0 width=20 height=20 />
        <g inert><rect id=g tabindex=0 x=30 width=20 height=20 /></g>
        <foreignObject inert x=60 width=40 height=20><button id=b style="width: 40px; height: 20px">b</button></foreignObject>
      </svg>
      <div inert><svg width=100 height=20><rect id=h tabindex=0 width=20 height=20 /></svg></div>
    HTML
    expect(js('return [[10, 10], [40, 10], [70, 10], [10, 70]].map(([x, y]) => { const e = document.elementFromPoint(x, y); return e.id || e.localName; })')).to eq(%w[r g b body])
    expect(js("return ['r', 'g', 'b', 'h'].map((id) => { document.activeElement.blur(); document.getElementById(id).focus(); return document.activeElement.id; })")).to eq(['r', 'g', 'b', ''])
    expect(js("return 'inert' in SVGElement.prototype")).to be(false)
  end

  # SVG 2 §5.5: a `<use>` whose target is a shadow-including ancestor of it is in error, and draws nothing. (Boxes:
  # Chrome; Firefox's, and the hits, the same but for `out`, 70 wide, whose one level more is of the clones'.)
  it 'draws nothing for a use in a reference cycle' do
    session <<~HTML
      <svg width=100 height=100 id=u style="display: block">
        <g id=g1><rect id=ur width=10 height=10 /><use id=u1 href="#g1" x=20 /></g>
        <g id=ga><rect id=gar y=50 width=10 height=10 /><use id=ub href="#gb" x=20 /></g>
        <g id=gb><rect id=gbr y=70 width=10 height=10 /><use id=ua href="#ga" x=40 /></g>
        <use id=self href="#self" /><use id=out href="#ga" x=60 />
      </svg>
    HTML
    boxes = js('return [ub, ua, out, g1, ga, gb].map((e) => { const b = e.getBBox(); return [b.x, b.y, b.width, b.height]; })')
    expect(boxes).to eq([[20, 70, 10, 10], [40, 50, 10, 10], [60, 50, 30, 30], [0, 0, 10, 10], [0, 50, 30, 30], [0, 50, 50, 30]])
    expect(js('return [u1, document.getElementById("self")].map((e) => { const b = e.getBBox(); return [b.width, b.height]; })')).to eq([[0, 0], [0, 0]])
    hits = js('return [[5, 5], [25, 5], [5, 55], [25, 75], [5, 75], [45, 55], [65, 55], [85, 75], [65, 75]].map(([x, y]) => document.elementFromPoint(x, y).id)')
    expect(hits).to eq(%w[ur u gar ub gbr ua out out u])
  end

  # (…the boxes that pass a `<use>` by are kept between hits: they go with whatever moves one)
  it "hits a use's instance where it is now" do
    session <<~HTML
      <style id=css>.wide rect { width: 60px }</style>
      <svg width=200 height=100 id=v style="display: block">
        <defs><g id=s><rect id=r width=10 height=10 /></g><g id=k><rect width=10 height=10 fill=none stroke-width=8 pointer-events=stroke /></g></defs>
        <use id=a href="#s" /><use id=b href="#s" y=50 /><use id=c href="#k" x=150 y=50 />
      </svg>
    HTML
    js('window.at = (...points) => points.map(([x, y]) => document.elementFromPoint(x, y).id)')
    expect(js('return at([5, 5], [50, 5], [5, 55], [50, 55])')).to eq(%w[a v b v])
    # (…a stroke that is not painted, too)
    expect(js('return at([150, 55], [147, 55], [155, 55], [162, 55], [165, 55])')).to eq(%w[c c v c v])
    expect(js('r.setAttribute("x", 45); return at([5, 5], [50, 5], [50, 55])')).to eq(%w[v a b])
    expect(js('r.removeAttribute("x"); b.setAttribute("x", 45); return at([5, 5], [50, 5], [50, 55])')).to eq(%w[a v b])
    expect(js('b.removeAttribute("x"); s.setAttribute("class", "wide"); return at([50, 5], [50, 55])')).to eq(%w[a b])
    expect(js('s.removeAttribute("class"); return at([50, 5], [50, 55])')).to eq(%w[v v])
    expect(js('css.sheet.insertRule("rect { width: 60px }"); return at([50, 5], [50, 55])')).to eq(%w[a b])
    expect(js('css.disabled = true; return at([50, 5], [50, 55])')).to eq(%w[v v])
    expect(js('a.style.transform = "translate(39px, 0)"; return at([5, 5], [50, 5])')).to eq(%w[v v])
    expect(js('a.style.transform = "translate(45px, 0)"; return at([5, 5], [50, 5])')).to eq(%w[v a])
    expect(js('a.setAttribute("href", "#k"); a.removeAttribute("style"); return at([5, 5], [12, 5])')).to eq(%w[v a])
  end

  # (…Chrome and Firefox: a rect of no width, a circle of no radius, is not rendered, its stroke neither)
  # …in each character's cell, by the style of the element it is in.
  it "hits a text's characters, and a use for those of its instance" do
    session '<div id="around"></div>'
    hits = ->(text) {
      ['<g>%s</g>', '<defs>%s</defs><use id="u" href="#t"/>'].map {|around|
        svg = %(<svg id="v" width="300" height="100" style="display: block">#{format(around, %(<text id="t" y="40" font-size="40">#{text}</text>))}</svg>)
        js("around.innerHTML = #{svg.to_json}; return [[10, 30], [50, 30], [200, 30]].map(([x, y]) => document.elementFromPoint(x, y).id)")
      }
    }
    expect(hits.('MMM')).to eq([%w[t t v], %w[u u v]])
    expect(hits.('M<tspan id="s">M</tspan>M')).to eq([%w[t s v], %w[u u v]])
    ['fill="none"', 'visibility="hidden"', 'pointer-events="none"'].each do |unhit|
      expect(hits.("<tspan id=\"s\" #{unhit}>MMM</tspan>")).to eq([%w[v v v]] * 2)
    end
    ['fill="none" stroke="red"', 'fill="none" pointer-events="visibleFill"'].each do |hit|
      expect(hits.("<tspan id=\"s\" #{hit}>MMM</tspan>")).to eq([%w[s s v], %w[u u v]])
    end
  end

  it 'hits nothing of a shape its geometry disables' do
    session '<svg id=v width=200 height=50><rect x=10 width=0 height=40 stroke=red stroke-width=10 /><circle cx=60 cy=20 r=0 stroke=red stroke-width=10 /></svg>'
    expect(js('return [[10, 20], [13, 20], [60, 20], [62, 20]].map(([x, y]) => document.elementFromPoint(x, y).id)')).to eq(%w[v v v v])
  end
end
