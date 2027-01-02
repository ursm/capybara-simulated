require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/engine_global'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# SVG geometry (svg_geometry.rs): an SVG element's client rect through its viewports (`viewBox`, a nested `<svg>`) and
# `transform`s — a path's to its curves' extremes, a container's its children's union, a shape inside a shape none —
# and the hit test finding the graphics element under a point inside an `<svg>`, so a click on an icon reaches its
# shape. Every figure Chrome's (2026-10-10).
RSpec.describe 'SVG geometry' do
  let(:html) {
    <<~HTML
      <!doctype html><meta charset=utf-8><style>body{margin:0}</style>
      <svg id=sv width=100 height=100 viewBox="0 0 50 50" style="border:2px solid;padding:3px"><rect id=r x=5 y=5 width=20 height="10"/><circle id=c cx=30 cy=30 r="5"/><g id=g transform="translate(10,0)"><path id=pa d="M0 40 L10 40 L10 48 Z"/><path id=cu d="M20 40 C20 50 30 50 30 40"/></g><ellipse id=e cx=40 cy=10 rx=8 ry=3 transform="rotate(45 40 10)"/><svg id=in x=30 y=30 width=20 height=20 viewBox="0 0 10 10"><rect id=ir x=0 y=0 width=5 height="5"/></svg><polygon id=pg points="0,45 5,50 0,50"/></svg>
      <svg id=icon width=40 height=40><rect id=hit width=40 height=40 onclick="window.clicked = this.id"><path d="M0 0 L5 5"/></rect></svg>
    HTML
  }
  let(:session) { simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }) }

  it 'measures an SVG element through its viewports and transforms' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['r', 'c', 'g', 'pa', 'cu', 'e', 'in', 'ir', 'pg'].map((i) => {
        const b = document.getElementById(i).getBoundingClientRect();
        return [i, ...[b.x, b.y, b.width, b.height].map((v) => Math.round(v * 100) / 100)];
      })
    JS
    expect(got).to eq([
      ['r', 15, 15, 40, 20], ['c', 55, 55, 20, 20], ['g', 25, 85, 60, 16], ['pa', 25, 85, 20, 16],
      ['cu', 65, 85, 20, 15], ['e', 69.44, 9.44, 31.11, 31.11], ['in', 65, 65, 20, 20], ['ir', 65, 65, 20, 20],
      ['pg', 5, 95, 10, 10]
    ])
  end

  it 'hits the graphics element under a point, and a click on an icon reaches it' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      [[20, 20], [65, 65], [45, 90], [5, 5], [80, 25], [72, 72], [3, 95]].map(([x, y]) => document.elementFromPoint(x, y)?.id)
    JS
    expect(got).to eq(%w[r ir pa sv e ir sv])
    session.find('#icon').click
    expect(session.evaluate_script('window.clicked')).to eq('hit')
  end

  # A `<text>`'s box is its characters measured in its face, from its ascent above the baseline to its descent below,
  # anchored by `text-anchor`, and a link inside one the stretch of that line its characters take — Chrome 158's
  # figures, to the tenth its shaping adds — and a link around or inside one is clicked there rather than at the
  # origin.
  it 'gives SVG text a box, and clicks a link around it there' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body style="margin:8px">
      <svg width="300" height="120" style="font: 16px 'Liberation Sans'"><a id="sa" href="#" onclick="window.clicked = [event.clientX, event.clientY]; return false"><text x="120" y="50">svg</text></a>
      <text id="t2" x="150" y="90" text-anchor="middle" font-size="20" letter-spacing="2">  hi   there </text>
      <text x="10" y="30">Go to <a id="ia" href="#" onclick="window.inner = [event.clientX, event.clientY]; return false"><tspan>the page</tspan></a> now<title>tip</title></text></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['sa', 't2', 'ia'].map((i) => { const b = document.getElementById(i).getBoundingClientRect(); return [b.x, b.y, b.width, b.height].map((v) => Math.round(v)); })
    JS
    expect(got).to eq([[128, 44, 25, 17], [117, 80, 83, 22], [62, 24, 62, 17]])
    s.find('#sa').click
    expect(s.evaluate_script('window.clicked')).to eq([140, 52])
    s.find('#ia').click
    expect(s.evaluate_script('window.inner')).to eq([92, 32])
  end

  # Each stretch of a `<text>` is measured in the font of the element it is in — a `<tspan>` of a size or a family of
  # its own — the line anchored as a whole and as tall as its tallest stretch. Chrome 158 (2026-12-10), rounded to the
  # tenth its shaping adds; Firefox gives the same widths and stretches (`t` 94.85 from 152.57, `ts` 68.37 from 178.05).
  it 'measures a tspan of its own font in that font' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body style="margin:0">
      <svg width="400" height="200" style="font: 20px 'Liberation Sans'"><text id="t" x="200" y="115" text-anchor="middle">Hi <tspan id="ts" font-size="30">there</tspan></text>
      <text id="u" x="20" y="160"><tspan id="us" font-size="10">small</tspan> big<tspan id="ub" font-family="Liberation Serif" font-size="24">serif</tspan></text></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['t', 'ts', 'u', 'us', 'ub'].map((i) => { const b = document.getElementById(i).getBoundingClientRect(); return [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 10) / 10); })
    JS
    expect(got).to eq([[153.6, 88, 92.8, 33], [178, 88, 68.4, 33], [20, 139, 98.2, 26], [20, 151, 23.3, 11], [75.6, 139, 42.6, 26]])
  end

  # The SVG DOM's geometry (SVGGraphicsElement, SVGGeometryElement, SVGTextContentElement), read off the same engine:
  # a bounding box in the element's user space — a text's line, a container's rendered children under their transforms
  # (a circle of no radius, a rect of no width and one not displayed none of it), a `<use>`'s referenced box at its
  # `x` — its CTMs, its path's length and points, and its fill and stroke. Chrome 158 and Firefox (2026-12-10) give
  # every figure but these. `getBBox({stroke: true})` is the stroke's box as SVG 2 says and Firefox has it, where Chrome
  # gives the geometry's whatever its options; Chrome's circle is 124.9 long, Firefox's 125.7 (2πr 125.66); a
  # detached element's CTM is the identity in both; Firefox's text sits half a pixel apart (21.5, 23).
  it "answers the SVG DOM's geometry" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body style="margin:0">
      <svg id="s" width="400" height="200" viewBox="0 0 200 100" style="display:block; font: 20px 'Liberation Sans'"><text id="t" x="20" y="40">Hello</text>
      <rect id="r" x="10" y="20" width="30" height="40" stroke="black" stroke-width="10"/><circle id="c" cx="50" cy="50" r="20"/><path id="p" d="M10 10 C 20 80 60 80 70 10"/>
      <g id="g" transform="translate(5,5)"><rect width="10" height="10" transform="scale(2)"/><circle cx="50" cy="50" r="0"/><rect x="90" width="0" height="5"/><rect x="99" width="5" height="5" style="display:none"/></g>
      <use id="u" href="#r" x="100"/><line id="l" x1="0" y1="0" x2="10" y2="0" stroke="black" stroke-width="4" stroke-linecap="square"/><path id="e" d=""/></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const box = (b) => [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 10) / 10);
        const mat = (m) => [m.a, m.b, m.c, m.d, m.e, m.f];
        const svg = (id) => document.getElementById(id);
        const r = svg('r'), c = svg('c'), t = svg('t'), gr = document.querySelector('#g rect');
        let empty;
        try { svg('e').getPointAtLength(1); } catch (e) { empty = e.name; }
        return [
          ['t', 'r', 'c', 'p', 'g', 'u', 'l', 'e', 's'].map((i) => box(svg(i).getBBox())),
          [box(r.getBBox({ stroke: true })), box(r.getBBox({ fill: false })), box(svg('l').getBBox({ stroke: true, fill: false }))],
          [mat(gr.getCTM()), mat(gr.getScreenCTM()), mat(svg('s').getCTM()), mat(document.createElementNS('http://www.w3.org/2000/svg', 'rect').getCTM())],
          [t.getNumberOfChars(), Math.round(t.getComputedTextLength() * 10) / 10, Math.round(svg('p').getTotalLength() * 10) / 10, Math.round(c.getTotalLength() * 10) / 10],
          [(({ x, y }) => [x, y])(r.getPointAtLength(35)), c.isPointInFill({ x: 50, y: 50 }), c.isPointInFill({ x: 31, y: 31 }), r.isPointInStroke({ x: 10, y: 20 }), r.isPointInStroke({ x: 25, y: 40 }), empty]
        ];
      })()
    JS
    expect(got).to eq([
      [[20, 22, 45.6, 22], [10, 20, 30, 40], [30, 30, 40, 40], [10, 10, 60, 52.5], [0, 0, 20, 20], [110, 20, 30, 40], [0, 0, 10, 0], [0, 0, 0, 0], [0, 0, 140, 70]],
      [[5, 15, 40, 50], [0, 0, 0, 0], [-2, -2, 14, 4]],
      [[4, 0, 0, 4, 10, 10], [4, 0, 0, 4, 10, 10], [2, 0, 0, 2, 0, 0], [1, 0, 0, 1, 0, 0]],
      [5, 45.6, 129.2, 125.7],
      [[40, 25], true, false, true, false, 'InvalidStateError']
    ])
  end

  # A `<use>` is its referenced element's geometry wherever that is — a `<symbol>`'s in a viewport of the `<use>`'s size,
  # a `<g>` of a `<defs>` as its clone renders — and a circular reference none; a CTM ends at the nearest viewport
  # element; a rounded rect's path rounds its corners; an element moved into a frame's document is the frame's. Chrome's
  # and Firefox's figures, both (a rounded rect's length Firefox's, the exact one: Chrome's 282.43).
  it "answers a use's, a nested viewport's, a rounded rect's and a frame's geometry as the browsers do" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body style="margin:0">
      <svg id="s" width="400" height="200" style="display:block">
      <defs><g id="dg"><rect x="1" y="2" width="3" height="4"/></g><symbol id="sym" viewBox="0 0 10 10"><rect x="1" y="2" width="3" height="4"/></symbol></defs>
      <g id="pl"><polyline points="" stroke="black"/><polyline points="5" stroke="black"/></g>
      <g id="ca"><use href="#cb"/><use href="#cb"/></g><g id="cb"><use href="#ca"/><use href="#ca"/></g>
      <use id="us" href="#sym" x="5" y="5" width="20" height="20"/><g id="wg"><use href="#sym" width="10" height="10" transform="translate(1,0)"/></g>
      <use id="ud" href="#dg" x="5" y="5"/>
      <svg x="10" y="10" width="20" height="20" viewBox="0 0 10 10"><circle id="ic" cx="1" cy="1" r="1"/></svg>
      <rect id="rr" x="200" y="0" width="100" height="50" rx="10"/>
      </svg>
      <svg id="dd"><g id="dd"></g></svg>
      <iframe id="f" srcdoc="<!doctype html><body>"></iframe>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const $ = (i) => document.getElementById(i);
        const box = (b) => [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 100) / 100);
        const mat = (m) => [m.a, m.b, m.c, m.d, m.e, m.f];
        const svgNS = 'http://www.w3.org/2000/svg';
        const svg = document.createElementNS(svgNS, 'svg'), r = document.createElementNS(svgNS, 'rect');
        svg.setAttribute('width', '50');
        svg.setAttribute('height', '50');
        svg.style.display = 'block';
        for (const [k, v] of [['x', 3], ['y', 4], ['width', 5], ['height', 6]]) r.setAttribute(k, v);
        svg.append(r);
        $('f').contentDocument.body.append(svg);
        return [
          box($('pl').getBBox({ stroke: true })), box($('ca').getBBox()), box($('ca').getBoundingClientRect()),
          box($('us').getBBox()), box($('wg').getBBox()), box($('ud').getBBox()),
          mat($('ic').getCTM()), mat($('ic').getScreenCTM()),
          Math.round($('rr').getTotalLength() * 100) / 100, $('rr').isPointInFill({ x: 201, y: 1 }), $('rr').isPointInFill({ x: 205, y: 25 }),
          $('dd').getElementById('dd').localName,
          box(r.getBBox()), mat(r.getScreenCTM()), r.getTotalLength()
        ];
      })()
    JS
    expect(got).to eq([
      [0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0],
      [7, 9, 6, 8], [2, 2, 3, 4], [6, 7, 3, 4],
      [2, 0, 0, 2, 10, 10], [2, 0, 0, 2, 10, 10],
      282.83, false, true,
      'g',
      [3, 4, 5, 6], [1, 0, 0, 1, 8, 8], 22
    ])
  end

  # A `<use>`'s instance is styled as its clone is: a referenced element of `display: none`, or one inside a `<symbol>`,
  # renders none of it; a `<symbol>`'s or an `<svg>`'s content sits in a viewport of the `<use>`'s size (Chrome and
  # Firefox, each figure). Not held here, a bounded gap (svg_geometry.rs `instance_style`): an instance's inherited
  # properties are its element's own ancestors', not the `<use>`'s (a `<defs>` text used with `font-size: 40px` is
  # measured at 16px; Chrome [0, 14, 40, 45]).
  it "styles a use's instance as its clone, and sizes a symbol's and an svg's viewport by the use" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body>
      <svg width="200" height="100">
      <rect id="hr" x="1" y="2" width="3" height="4" style="display:none"/>
      <symbol id="sym" viewBox="0 0 10 10"><rect x="1" y="1" width="2" height="2"/><g style="display:none"><rect x="5" y="5" width="5" height="5"/></g></symbol>
      <symbol id="sym2"><rect x="1" y="1" width="2" height="2"/></symbol>
      <svg id="isvg" viewBox="0 0 10 10" width="50" height="50"><rect width="10" height="10"/></svg>
      <use id="u1" href="#hr"/><use id="u2" href="#sym" width="20" height="20"/><use id="u3" href="#sym2"/>
      <use id="u4" href="#isvg" width="20" height="20"/><use id="u5" href="#sym" width="50%" height="20"/>
      </svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['u1', 'u2', 'u3', 'u4', 'u5'].map((id) => { const b = document.getElementById(id).getBBox(); return [b.x, b.y, b.width, b.height]; })
    JS
    expect(got).to eq([[0, 0, 0, 0], [2, 2, 4, 4], [1, 1, 2, 2], [0, 0, 20, 20], [42, 2, 4, 4]])
  end

  # A viewBox's scale draws a text's font at the size it is scaled to, whose ascent and descent are whole pixels there:
  # a 20px text under a 2× scale is 22.5 tall in its user space (Chrome; 18 + 4.5 of the font's 17.82 + 4.32), 45 on the
  # page.
  it "rounds a text's metrics at the scale it is drawn at" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body style="margin:0">
      <svg width="400" height="200" viewBox="0 0 200 100" style="display:block; font: 20px 'Liberation Serif'"><text id="t" x="20" y="40">Hello</text></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), b = t.getBBox(), r = t.getBoundingClientRect();
        return [b.y, b.height, r.y, r.height];
      })()
    JS
    expect(got).to eq([22, 22.5, 44, 45])
  end

  # `zoom` scales what is drawn, not the user space: an element's lengths, bounding box and CTM are unscaled and its rect
  # zoomed, whichever ancestor or element of the `<svg>` has it (Firefox, each rect; Chrome's but for `inner` and `own`,
  # whose `zoom` it ignores — where CSS Viewport 1 §4 excludes no element). A CTM has no `zoom` of an element inside the
  # `<svg>` in it, nor a bounding box a child's (Chrome and Firefox, but for `own`'s translation, zoomed in Firefox); the
  # screen's has one around the `<svg>` (Chrome; Firefox none).
  it 'keeps the user space unzoomed' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{display:block}</style>
      <div style="zoom:2"><svg width=100 height=50><rect id=attr x=1 width=10 height=5 /><path id=path d="M0 0L10 10" /><rect id=percent width=10% height=10% /></svg>
      <svg width=100 height=50 viewBox="0 0 50 25"><rect id=boxed x=1 width=10 height=5 /></svg></div>
      <svg width=100 height=50><g id=group style="zoom:2"><rect id=inner x=1 width=10 height=5 /></g></svg>
      <svg width=100 height=50 viewBox="0 0 50 25"><g id=around><rect id=own style="zoom:3" transform="translate(5 6)" width=5 height=5 /></g></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['attr', 'path', 'percent', 'boxed', 'inner'].map((id) => {
        const el = document.getElementById(id), b = el.getBBox(), r = el.getBoundingClientRect();
        return [id, b.x, b.width, b.height, '/', r.x, r.y, r.width, r.height].join(' ');
      })
    JS
    expect(got).to eq(['attr 1 10 5 / 2 0 20 10', 'path 0 10 10 / 0 0 20 20', 'percent 0 10 5 / 0 0 20 10', 'boxed 1 10 5 / 4 100 40 20', 'inner 1 10 5 / 2 200 20 10'])
    maps = "['attr', 'boxed', 'group', 'inner', 'own'].map((id) => [id, ...['getCTM', 'getScreenCTM'].map((name) => { const m = document.getElementById(id)[name](); return [m.a, m.d, m.e, m.f].join(','); })].join(' '))"
    expect(s.evaluate_script(maps)).to eq(['attr 1,1,0,0 2,2,0,0', 'boxed 2,2,0,0 4,4,0,100', 'group 1,1,0,0 1,1,0,200', 'inner 1,1,0,0 1,1,0,200', 'own 2,2,10,12 2,2,10,262'])
    expect(s.evaluate_script('[around, group].map((el) => { const b = el.getBBox(); return [b.x, b.y, b.width, b.height]; })')).to eq([[5, 6, 5, 5], [1, 0, 10, 5]])
    expect(s.evaluate_script("[attr.currentCSSZoom, inner.currentCSSZoom, document.body.currentCSSZoom, document.createElement('p').currentCSSZoom]")).to eq([2, 2, 1, 1])
    # (…a percentage under an inner `zoom` too, of the unzoomed viewport, whichever way it is asked: Chrome's, where
    # Firefox's is of the zoomed one, 50)
    s.execute_script(%q(group.innerHTML = '<rect id=half width="50%" height=10 /><line id=line x2="100%" />'; group.ownerSVGElement.setAttribute('width', 200)))
    expect(s.evaluate_script('[half.getBBox().width, half.getTotalLength(), half.isPointInFill({x: 60, y: 3}), half.isPointInStroke({x: 100, y: 3}), line.getTotalLength(), line.getPointAtLength(1000).x]')).to eq([100, 220, true, true, 200, 200])
  end

  # A `<foreignObject>` is a block container of the page's in the `<svg>`'s user space: its content laid out at its
  # geometry, drawn through the viewBox and the transforms on the way, the containing block of what is out of flow in it,
  # and painted in its place among the shapes, clipped by the containers around it (Chrome, each figure; Firefox's too).
  it "lays out a foreignObject's content, draws it through the user space and hits it in its place" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{display:block}</style>
      <svg id=svg width=300 height=200><rect id=under width=300 height=30 /><g id=g transform="translate(10 5)"><foreignObject id=object x=20 y=10 width=100 height=60><div id=half style="height:50%"></div><div id=corner style="position:absolute;right:0;bottom:0;width:10px;height:10px"></div><div id=fixed style="position:fixed;left:3px;top:4px;width:10px;height:10px"></div></foreignObject></g><rect id=over x=30 y=15 width=5 height=5 /></svg>
      <svg width=200 height=100 viewBox="0 0 100 50"><foreignObject x=10% y=10% width=50% height=50%><div id=scaled style="height:10px"></div></foreignObject></svg>
      <svg width=50 height=50><g clip-path="circle(10px at 25px 25px)"><foreignObject width=50 height=50><div id=round style="height:50px"></div></foreignObject></g></svg>
    HTML
    s.visit '/'
    rects = "['object', 'half', 'corner', 'fixed', 'scaled'].map((id) => { const r = document.getElementById(id).getBoundingClientRect(); return [id, r.x, r.y, r.width, r.height].join(' '); })"
    expect(s.evaluate_script(rects)).to eq(['object 30 15 100 60', 'half 30 15 100 30', 'corner 120 65 10 10', 'fixed 33 19 10 10', 'scaled 20 210 100 20'])
    hits = "[[32, 17], [37, 17], [125, 70], [25, 325], [12, 312]].map(([x, y]) => document.elementsFromPoint(x, y).map((el) => el.id).filter(Boolean).join('>'))"
    expect(s.evaluate_script(hits)).to eq(['over>half>object>under>svg', 'half>object>under>svg', 'corner>object>svg', 'round', ''])
    s.execute_script("g.setAttribute('transform', 'scale(2)'); object.setAttribute('width', 50)")
    expect(s.evaluate_script(rects).first(2)).to eq(['object 40 20 100 120', 'half 40 20 100 60'])
  end

  # …the geometry a comparison function of percentages gives it at the size of the `<svg>`; no box for one of
  # `display: contents`, which computes to `none` there (CSS Display 3 Appendix B). (Chrome's figures, and Firefox's.)
  it 'sizes a foreignObject by a comparison function, and gives one of display: contents no box' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{display:block}</style>
      <svg width=300 height=200><foreignObject id=both style="x:min(10%,20px);y:max(5%,3px);width:min(50%,100px);height:clamp(10px,50%,40px)"></foreignObject>
      <g><foreignObject id=grouped style="x:max(10%,40px);width:calc(max(20%,10px) + 5px);height:min(50%,1000px)"></foreignObject></g>
      <foreignObject id=contents width=60 height=20 style="display:contents"><div id=inside>x</div></foreignObject></svg>
    HTML
    s.visit '/'
    rects = "['both', 'grouped', 'contents', 'inside'].map((id) => { const e = document.getElementById(id), r = e.getBoundingClientRect(); return [id, r.x, r.y, r.width, r.height, e.getClientRects().length].join(' '); })"
    expect(s.evaluate_script(rects)).to eq(['both 20 10 100 40 1', 'grouped 40 0 65 100 1', 'contents 0 0 0 0 0', 'inside 0 0 0 0 0'])
  end

  # …and a `viewBox` that is not four numbers is none.
  it 'lays out an svg whose viewBox is cut short' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><svg viewBox="0" width=70 height=20></svg><svg viewBox="0 0 10" width=30></svg>']] })
    s.visit '/'
    expect(s.evaluate_script("[...document.querySelectorAll('svg')].map((e) => (r => [r.width, r.height])(e.getBoundingClientRect()))")).to eq([[70, 20], [30, 150]])
  end

  # Conditional processing (SVG 2 §5.6): a `<switch>` renders the first of its children whose `requiredExtensions` and
  # `systemLanguage` test true — `display: none` or not — and an element whose own test false is not rendered anywhere, each
  # as if of `display: none`: no box, no hit, no part of its container's. (Chrome's figures; Firefox's too but for
  # `systemLanguage="en-GB"`, which "en" is a prefix of by the text and matches in Chrome.)
  it 'renders the first child of a switch whose tests are true' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{display:block}</style>
      <svg width=300 height=200>
      <switch id=shapes><rect id=unknown requiredExtensions="http://nope.example/" width=10 height=10 /><rect id=first width=20 height=20 /><rect id=second width=30 height=30 /></switch>
      <switch><rect display=none width=10 height=10 y=50 /><rect id=after width=20 height=20 y=50 /></switch>
      <switch><foreignObject id=html y=100 requiredExtensions="http://www.w3.org/1999/xhtml" width=60 height=20><div id=content style="height:20px"></div></foreignObject><text id=fallback y=115>fallback</text></switch>
      <switch><g requiredExtensions=""><rect id=deep y=140 width=10 height=10 /></g><foreignObject id=other y=140 width=20 height=20></foreignObject><foreignObject id=third y=140 width=30 height=30><div id=lost style="height:30px"></div></foreignObject></switch>
      <g id=languages><rect systemLanguage=xx x=100 width=10 height=10 /><rect id=en systemLanguage="fr, EN" x=120 width=10 height=10 /><rect id=gb systemLanguage=en-GB x=140 width=10 height=10 /><rect systemLanguage="" x=160 width=10 height=10 /></g>
      </svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      Array.from(document.querySelectorAll('svg [id]'), (e) => { const r = e.getBoundingClientRect(); return [e.id, r.x, r.y, r.width, r.height].join(' '); })
    JS
    expect(got).to eq([
      'shapes 0 0 20 20',
      'unknown 0 0 0 0',
      'first 0 0 20 20',
      'second 0 0 0 0',
      'after 0 0 0 0',
      'html 0 100 60 20',
      'content 0 100 60 20',
      'fallback 0 0 0 0',
      'deep 0 0 0 0',
      'other 0 140 20 20',
      'third 0 0 0 0',
      'lost 0 0 0 0',
      'languages 120 0 30 10',
      'en 120 0 10 10',
      'gb 140 0 10 10'
    ])
    hits = "[[5, 5], [25, 25], [5, 55], [5, 110], [5, 145], [105, 5]].map(([x, y]) => document.elementFromPoint(x, y).id)"
    expect(s.evaluate_script(hits)).to eq(['first', '', '', 'content', 'other', ''])
    expect(s.evaluate_script('[first, second, deep].map((e) => e.getBBox().width)')).to eq([20, 0, 0])
  end

  # What the containers a foreignObject is in clip away of it is not painted either: a `clip-path`'s, an inner `<svg>`'s.
  it "paints a foreignObject's content inside the clips of its containers" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0} svg{display:block} div{height:50px;background:#f00}</style>
      <svg width=100 height=100><g transform="translate(10 0)" clip-path="polygon(0 0, 20px 0, 20px 50px, 0 50px)"><foreignObject width=50 height=50><div></div></foreignObject></g>
      <svg x=10 y=50 width=20 height=20><foreignObject width=50 height=50><div></div></foreignObject></svg></svg>
    HTML
    s.visit '/'
    Dir.mktmpdir do |dir|
      img = Raster.read(s.save_screenshot(File.join(dir, 'shot.png')))
      red = [[5, 10], [15, 10], [35, 10], [15, 60], [35, 60], [15, 75]].map {|x, y| img[x, y].first(3) == [255, 0, 0] }
      expect(red).to eq([false, true, false, true, false, false])
    end
  end

  # What a shape draws past the content box of an `<svg>` that clips takes no point there (Chrome; Firefox clips the same).
  it 'hits no shape in the padding its svg clips it from' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><style>body{margin:0}</style><svg id=svg width=100 height=100 style="padding:10px"><rect id=rect x=-10 width=50 height=50 /></svg>']] })
    s.visit '/'
    expect(s.evaluate_script('[5, 15].map((x) => document.elementFromPoint(x, 30).id)')).to eq(%w[svg rect])
  end

  # `display: contents` (CSS Display 3 Appendix B): a rendered container, a `<use>` and a text content child are replaced by
  # their contents, none of their own geometry or transform theirs; any other element's, an outer `<svg>`'s among them,
  # computes to `none`, as an `<img>`'s does. Every line Chrome 158's.
  it 'has no box for a display: contents, and renders the content of a container alone' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0;font:20px "Liberation Sans"}svg{display:block} .c{display:contents}</style>
      <svg width=300 height=100><g id=g class=c transform="translate(50)"><rect id=gr x=5 width=30 height=30 /></g><svg id=in class=c x=100 width=10 height=10><rect id=ir x=60 width=20 height=20 /></svg>
      <use id=u class=c href="#gr" x=9 /><rect id=r class=c width=5 height=5 /><text y=80><tspan id=t class=c>ab</tspan></text></svg>
      <svg id=o class=c width=50 height=50><rect id=or width=20 height=20 /></svg><img id=i class=c><button id=b class=c>x</button>
      <svg width=100 height=20><foreignObject width=100 height=20><svg id=f class=c width=10 height=10 /></foreignObject></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['g', 'gr', 'in', 'ir', 'u', 'r', 't', 'o', 'or', 'i', 'b', 'f'].map((i) => {
        const e = document.getElementById(i), b = e.getBoundingClientRect();
        return [i, getComputedStyle(e).display, e.checkVisibility(), e.getClientRects().length, b.x, b.width].join(' ');
      })
    JS
    expect(got).to eq([
      'g contents false 0 0 0',
      'gr inline true 1 5 30',
      'in contents false 0 0 0',
      'ir inline true 1 60 20',
      'u contents false 0 0 0',
      'r none false 0 0 0',
      't contents false 0 0 0',
      'o none false 0 0 0',
      'or inline false 0 0 0',
      'i none false 0 0 0',
      'b contents false 0 0 0',
      'f none false 0 0 0'
    ])
    expect(s.evaluate_script('document.elementFromPoint(70, 10).id')).to eq('ir')
  end

  # …but an `<a>` in a text and a `<textPath>` are not drawn, nor what is in them, where the appendix hoists it (Chrome 159 and
  # Firefox 162 alike; a `<tspan>`'s is hoisted, by the appendix and Chrome).
  it 'renders nothing of a link or a textPath in a text that is display: contents' do
    body = ['a', 'textPath href="#p"', 'tspan'].map {|tag|
      "<svg width=200 height=40><path id=p d='M0 30H190' /><text y=30>x<#{tag} style='display:contents'>ab<tspan>c</tspan></#{tag[/\w+/]}>y</text></svg>"
    }.join
    got = with_simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body style='margin:0;font:30px \"Liberation Sans\"'>#{body}"]] }) do |s|
      s.visit '/'
      s.evaluate_script(<<~JS)
        [...document.querySelectorAll('text')].map((text) => {
          const range = document.createRange();
          range.selectNodeContents(text.children[0]);
          return [text.getNumberOfChars(), Math.round(text.getComputedTextLength()), range.getClientRects().length];
        })
      JS
    end
    expect(got.first(2)).to eq([[2, 30, 0]] * 2)
    expect(got[2].first(2)).to eq([5, 78])
  end

  # A Range's rects in an SVG text (CSSOM View §6.1): one round the characters of each stretch, and the caret's where the range is
  # one place. The x and the width are Chrome 159's, and Firefox 162's but for a caret, of which it has none, and a text in several
  # stretches, whose rects it draws together.
  it 'gives a Range its rects in a text' do
    body = [
      '<text x="10" y="30">ab<tspan dx="5">cd</tspan></text>',
      '<text x="10 50" y="30">abcd</text>',
      '<text x="100" y="30">אבג ab</text>',
      '<text x="10" y="30">  ab   cd  </text>'
    ].map {|text| "<svg width='300' height='40' style='display:block'>#{text}</svg>" }.join
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body style='margin:0;font:20px \"Liberation Sans\"'>#{body}"]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const texts = [...document.querySelectorAll('text')].map((text) => text.firstChild);
        const rects = (node, from, to) => {
          const range = document.createRange();
          range.setStart(node, from);
          range.setEnd(node, to);
          return [...range.getClientRects()].map((r) => [r.x, r.width].map((x) => Math.round(x * 10) / 10));
        };
        return [
          rects(texts[0], 0, 2), rects(texts[0].nextSibling.firstChild, 0, 2), rects(texts[1], 0, 4), rects(texts[2], 0, 6),
          rects(texts[2], 0, 1), rects(texts[3], 0, 11), rects(texts[3], 3, 4), rects(texts[0], 1, 1), rects(texts[3], 11, 11)
        ];
      })()
    JS
    expect(got).to eq(
      [
        [[10, 22.2]], [[37.2, 21.1]], [[10, 11.1], [50, 32.2]], [[100, 33], [133, 27.8]],
        [[120.4, 12.6]], [[10, 48.9]], [[21.1, 11.1]], [[21.1, 0]], [[58.9, 0]]
      ]
    )
  end

  # What conditional processing excludes (SVG 2 §5.6) is not visible, nor anything in it (Chrome and Firefox).
  it 'answers checkVisibility() of conditionally excluded content' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=200 height=100><switch><g id=a requiredExtensions="x:y"><rect id=ar width=9 height=9 /></g><g id=b><rect id=br width=9 height=9 /></g><g id=c><rect id=cr width=9 height=9 /></g></switch>
      <rect id=d systemLanguage=fr width=9 height=9 /><rect id=e systemLanguage=en width=9 height=9 />
      <foreignObject id=f requiredExtensions="http://www.w3.org/1999/xhtml" width=9 height=9><p id=fp>x</p></foreignObject><foreignObject id=g requiredExtensions=q width=9 height=9><p id=gp>x</p></foreignObject></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("[id]")].filter((e) => e.checkVisibility()).map((e) => e.id)')).to eq(%w[b br e f fp])
  end

  # An instance inherits from its `<use>` (SVG 2 §5.6.1: the 10px `<text>` is 40px in one, 20px in the other); a text's
  # characters stand off the baseline, apart and turned as its attributes say (§11.4, §11.10). Chrome 158's figures.
  it "measures a use's instance in the use's style, and a text by its characters' positions" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0;font:20px "Liberation Sans"}svg{display:block} .s{font-size:40px}</style>
      <svg style="display:none"><symbol id=ic viewBox="0 0 10 10"><rect width=5 height=5 /></symbol><g style="font-size:10px"><text id=tx y=0>HHHH</text></g></svg>
      <svg width=600 height=400 style="font-size:20px"><use id=u1 href="#ic" x=10 width=20 height=20 /><use id=u2 class=s href="#tx" y=60 /><use id=u3 href="#tx" y=60 />
      <text id=mid x=10 y=100 dominant-baseline=middle>HH</text><text id=hang x=10 y=100 dominant-baseline=hanging>HH</text><text id=sub x=10 y=100><tspan id=ts baseline-shift=sub>HH</tspan></text><text x=10 y=100><tspan id=tp baseline-shift=5>HH</tspan></text>
      <text id=dy x=10 y=100 dy=10>HH</text><text id=xs x="10 50 90" y=100>HHH</text><text id=rot x=50 y=100 rotate=90>H</text><text id=end x=100 y=100 text-anchor=end>H<tspan id=e2 x=200>HH</tspan></text></svg>
    HTML
    s.visit '/'
    expected = {
      'u1'   => [10, 0, 10, 10],
      'u2'   => [0, 24, 115.5, 44],
      'u3'   => [0, 42, 57.8, 22],
      'mid'  => [10, 87.3, 28.9, 22],
      'hang' => [10, 96.4, 28.9, 22],
      'ts'   => [10, 93, 28.9, 22],
      'tp'   => [10, 77, 28.9, 22],
      'dy'   => [10, 92, 28.9, 22],
      'xs'   => [10, 82, 94.5, 22],
      'rot'  => [46, 100, 22, 14.5],
      'end'  => [85.5, 82, 114.5, 22],
      'e2'   => [171.1, 82, 28.9, 22]
    }
    got = s.evaluate_script("#{expected.keys.to_json}.map((i) => { const b = document.getElementById(i).getBBox(); return [b.x, b.y, b.width, b.height]; })")
    expect(expected.keys.zip(got).to_h).to match(expected.transform_values {|box| box.map {|v| be_within(0.15).of(v) } })
    # (…and the symbol's instance where it is drawn, no empty rect)
    expect(s.evaluate_script('(({x, width, height}) => [x, width, height])(u1.getBoundingClientRect())')).to eq([10, 10, 10])
  end

  # A `transform` attribute is transformed as the property is (SVG 2 §8.5): about its `transform-origin` in its
  # `transform-box`, after the individual properties — one its grammar does not take no transform at all, an outer `<svg>`'s
  # a CSS box's. (WPT svgbox-stroke-box-003: the stroke box of a stroke that does not scale is the fill box.) Chrome's figures.
  it 'transforms by the attribute as by the property' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0}svg{display:block}rect{width:40px;height:20px;x:20px;y:10px}</style>
      <svg width=300 height=200>
        <rect id=origin transform="rotate(90)" style="transform-origin:20px 10px"/>
        <rect id=box transform="scale(2)" style="transform-box:fill-box;transform-origin:center"/>
        <rect id=both transform="translate(10,0)" style="translate:0 50px;scale:2"/>
        <rect id=units transform="translate(10px,5px)"/>
        <rect id=count transform="rotate(90,20)"/>
        <rect id=stroke transform="scale(.5)" stroke=black stroke-width=20 style="transform-box:stroke-box;transform-origin:0 0"/>
        <rect id=still transform="scale(.5)" stroke=black stroke-width=20 vector-effect=non-scaling-stroke style="transform-box:stroke-box;transform-origin:0 0"/>
      </svg>
      <svg id=outer width=100 height=50 transform="translate(20) rotate(90)"></svg>
    HTML
    s.visit '/'
    expected = {
      'origin' => [0, 10, 20, 40],
      'box'    => [0, 0, 80, 40],
      'both'   => [60, 70, 80, 40],
      'units'  => [20, 10, 40, 20],
      'count'  => [20, 10, 40, 20],
      'stroke' => [15, 5, 20, 10],
      'still'  => [20, 10, 20, 10],
      'outer'  => [45, 175, 50, 100]
    }
    rects = "#{expected.keys.to_json}.map((i) => { const b = document.getElementById(i).getBoundingClientRect(); return [b.x, b.y, b.width, b.height]; })"
    expect(expected.keys.zip(s.evaluate_script(rects)).to_h).to match(expected.transform_values {|box| box.map {|v| be_within(0.01).of(v) } })
    s.execute_script("outer.removeAttribute('transform')")
    expect(s.evaluate_script('outer.getBoundingClientRect().width')).to eq(100)
  end

  # …and is a presentation attribute of the `transform` property (SVG 2 §8.5: `gradientTransform` and `patternTransform` too),
  # which the computed style shows, a rule overrides and an animation starts from. Chrome's and Firefox's figures alike.
  it "has the transform attribute in the element's computed style" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0}svg{display:block}</style>
      <svg width=300 height=200>
        <g id=g transform="translate(10 20)"><rect id=turned width=10 height=10 transform="rotate(90 10 10)"/><rect id=inherits width=10 height=10 style="transform:inherit"/></g>
        <rect id=list width=10 height=10 transform="translate(1e2,-.5e1),scale(.5.5)"/>
        <rect id=over width=10 height=10 transform="translate(10)" style="transform:none"/>
        <rect id=css width=10 height=10 transform="translate(10px, 5px)"/>
        <text id=text transform="translate(1 2)">a</text>
        <defs id=defs transform="translate(1 1)"><linearGradient id=gradient gradientTransform="rotate(90)" transform="translate(7 7)"/><pattern id=pattern patternTransform="translate(3 3)"/><clipPath id=clip transform="translate(2 2)"/><mask id=mask transform="translate(2 2)"/><marker id=marker transform="translate(2 2)"/></defs>
        <foo id=foo transform="translate(4 5)"/>
      </svg>
      <div id=div transform="translate(2 3)"></div>
    HTML
    s.visit '/'
    expected = {
      'g'        => 'matrix(1, 0, 0, 1, 10, 20)',
      'turned'   => 'matrix(0, 1, -1, 0, 20, 0)',
      'inherits' => 'matrix(1, 0, 0, 1, 10, 20)',
      'list'     => 'matrix(0.5, 0, 0, 0.5, 100, -5)',
      'over'     => 'none',
      'css'      => 'none',
      'text'     => 'matrix(1, 0, 0, 1, 1, 2)',
      'defs'     => 'matrix(1, 0, 0, 1, 1, 1)',
      'gradient' => 'matrix(0, 1, -1, 0, 0, 0)',
      'pattern'  => 'matrix(1, 0, 0, 1, 3, 3)',
      'clip'     => 'matrix(1, 0, 0, 1, 2, 2)',
      'mask'     => 'none',
      'marker'   => 'none',
      'foo'      => 'none',
      'div'      => 'none'
    }
    transforms = "Object.fromEntries(#{expected.keys.to_json}.map((i) => [i, getComputedStyle(document.getElementById(i)).transform]))"
    expect(s.evaluate_script(transforms)).to eq(expected)

    animated = s.evaluate_script(<<~JS)
      (() => {
        list.setAttribute('transform', 'translate(10 0)');
        const a = list.animate({transform: 'translate(100px)'}, 1000);
        a.pause();
        a.currentTime = 500;
        const half = getComputedStyle(list).transform;
        a.cancel();
        css.style.transition = 'transform 1s linear';
        getComputedStyle(css).transform;
        css.setAttribute('transform', 'translate(50 0)');
        getComputedStyle(css).transform;
        // (…a `matrix()` one function of the list, which a list of two others is interpolated with as a whole)
        turned.setAttribute('transform', 'matrix(1.5 0 0 1.5 10 10)');
        const b = turned.animate([{}, {transform: 'scale(3) translate(10px)'}], 1000);
        b.pause();
        b.currentTime = 500;
        return [half, css.getAnimations().length, getComputedStyle(turned).transform];
      })()
    JS
    expect(animated).to eq(['matrix(1, 0, 0, 1, 55, 0)', 1, 'matrix(2.25, 0, 0, 2.25, 20, 5)'])
  end

  # The percentages of a `transform` and of the origins resolve against the `transform-box` (css-transforms-1 §7), of
  # nothing where the element has no geometry: Chrome's and Firefox's figures, `perspective-origin`'s Firefox's alone —
  # Chrome has it of a CSS box, which these have none of.
  it 'resolves the percentages of a transform and its origins against its reference box' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>svg *{transform-origin:50% 50%;perspective-origin:50% 25%;transform:translate(50%,50%)}</style>
      <svg width=300 height=150>
        <rect id=view x=10 y=20 width=100 height=60 />
        <rect id=fill style="transform-box:fill-box" x=10 y=20 width=100 height=60 />
        <rect id=stroke style="transform-box:stroke-box;stroke:red;stroke-width:10" x=10 y=20 width=100 height=60 />
        <g id=group style="transform-box:fill-box"><rect width=40 height=20 /></g><g id=empty style="transform-box:fill-box"></g>
        <svg width=80 height=40 viewBox="0 0 40 40"><rect id=inner width=10 height=10 /></svg>
        <foreignObject id=foreign width=50 height=30></foreignObject>
        <rect id=zoomed style="zoom:2;transform-box:fill-box" width=30 height=30 />
        <defs id=defs><rect id=undrawn style="transform-box:fill-box" width=20 height=10 /></defs>
        <rect id=none style="display:none" /><defs style="display:none"><rect id=held /></defs><title id=title></title>
      </svg>
    HTML
    s.visit '/'
    expected = {
      'view'    => ['150px 75px', '150px 37.5px', 'matrix(1, 0, 0, 1, 150, 75)'],
      'fill'    => ['50px 30px', '50px 15px', 'matrix(1, 0, 0, 1, 50, 30)'],
      'stroke'  => ['55px 35px', '55px 17.5px', 'matrix(1, 0, 0, 1, 55, 35)'],
      'group'   => ['20px 10px', '20px 5px', 'matrix(1, 0, 0, 1, 20, 10)'],
      'empty'   => ['0px 0px', '0px 0px', 'matrix(1, 0, 0, 1, 0, 0)'],
      'inner'   => ['20px 20px', '20px 10px', 'matrix(1, 0, 0, 1, 20, 20)'],
      'foreign' => ['150px 75px', '150px 37.5px', 'matrix(1, 0, 0, 1, 150, 75)'],
      'zoomed'  => ['15px 15px', '15px 7.5px', 'matrix(1, 0, 0, 1, 15, 15)'],
      'defs'    => ['150px 75px', '150px 37.5px', 'matrix(1, 0, 0, 1, 150, 75)'],
      'undrawn' => ['10px 5px', '10px 2.5px', 'matrix(1, 0, 0, 1, 10, 5)']
    }
    # (…none for what has no box even there; Chrome's `transform` is `none`, Firefox's an identity matrix)
    origins = s.evaluate_script("['none', 'held', 'title'].map((id) => getComputedStyle(document.getElementById(id)).transformOrigin)")
    expect(origins).to eq(['50% 50%'] * 3)
    got = s.evaluate_script("#{expected.keys.to_json}.map((id) => { const c = getComputedStyle(document.getElementById(id)); return [c.transformOrigin, c.perspectiveOrigin, c.transform]; })")
    expect(expected.keys.zip(got).to_h).to eq(expected)
  end

  # A text's stretches stand in visual order (UAX #9), on its `direction` (Chrome 158's figures, within its kerning).
  it 'lays the elements of a right-to-left text out in visual order' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0;font:20px "Liberation Sans"}svg{display:block}</style>
      <svg width=300 height=100><text x=290 y=20 direction=rtl>שלום <tspan id=r>עולם</tspan> טוב</text><text x=10 y=50>שלום <tspan id=l>עולם</tspan> טוב</text><text x=290 y=80 direction=rtl>abc <tspan id=e>def</tspan> שלום</text></svg>
    HTML
    s.visit '/'
    lefts = s.evaluate_script('[r, l, e].map((el) => el.getBoundingClientRect().x)')
    expect(lefts).to match([be_within(0.5).of(199.88), be_within(0.5).of(45.78), be_within(0.5).of(262.19)])
  end

  # A transform about the element's own box: a text's, whose metrics go by its scale; a `<use>`'s and an inner `<svg>`'s
  # without the `x` and `y` they are moved by after it (Chrome's figures; Firefox's matrices are the same).
  it 'transforms a text, a use and an inner svg about their own boxes' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0;font:20px "Liberation Sans"}svg{display:block} .b{transform-box:fill-box;transform-origin:center}</style>
      <svg width=400 height=300><defs><rect id=q width=30 height=30 /></defs>
        <text id=t class=b x=50 y=100 transform="rotate(90)">Hello</text><g id=g class=b transform="rotate(90)"><text x=150 y=100>Hello</text></g>
        <use id=u class=b href="#q" x=100 transform="rotate(90)"/><svg id=i class=b x=200 y=100 width=40 height=40 transform="rotate(90)"><rect width=20 height=20 /></svg>
      </svg>
    HTML
    s.visit '/'
    rects = s.evaluate_script('[t, g, u, i].map((el) => { const b = el.getBoundingClientRect(); return [b.x, b.y, b.width, b.height]; })')
    expect(rects).to match([
      [61.79, 70.21, 22, 45.58],
      [161.79, 70.21, 22, 45.58],
      [0, 100, 30, 30],
      [-100, 200, 20, 20]
    ].map {|box| box.map {|v| be_within(0.5).of(v) } })
  end

  # A `dx` moves what follows it in logical order, and the text is anchored where that leaves it (Chrome 158, Firefox).
  it 'moves a right-to-left text by its dx' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0;font:16px "Liberation Sans"}</style>
      <svg width=600 height=200><text id=a x=300 y=20>שלום <tspan dx=8>שלום</tspan></text><text id=b x=300 y=50>שלום<tspan dx=-8>שלום</tspan></text>
      <text id=c x=300 y=80 direction=rtl>שלום <tspan dx=8>שלום</tspan> שלום</text><text id=d x=300 y=110 direction=rtl text-anchor=end>שלום <tspan dx=20>abc</tspan></text></svg>
    HTML
    s.visit '/'
    boxes = s.evaluate_script('[a, b, c, d].map((el) => [el.getBBox().x, el.getBBox().width])')
    expect(boxes).to match([[300, 66.78], [300, 78.34], [193.61, 106.39], [300, 45.41]].map {|box| box.map {|v| be_within(0.5).of(v) } })
  end

  # What an `<svg>` keeps to draw by reference is `display: inline` to a computed style and takes an author's, in Chrome 159
  # and Firefox 162, where SVG 2's UA stylesheet has it `display: none !important` — and is drawn nowhere either way.
  it 'draws no element of an svg that is drawn by reference alone, whatever its display' do
    names = %w[clipPath mask marker pattern linearGradient radialGradient filter symbol defs title desc metadata]
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=100 height=100>#{names.map {|n| "<#{n} class=k><text>#{n}</text></#{n}>" }.join}<text>seen</text></svg>
      <svg width=100 height=100><symbol id=none style="display:none"><rect width=10 height=10 /></symbol><use id=u href="#none"/></svg>
    HTML
    s.visit '/'
    displays = "[...new Set([...document.querySelectorAll('.k')].map((e) => getComputedStyle(e).display))]"
    expect(s.evaluate_script(displays)).to eq(['inline'])
    expect(s.find('svg', match: :first).text).to eq('seen')
    s.execute_script("document.querySelectorAll('.k').forEach((e) => { e.style.display = 'block' })")
    expect(s.evaluate_script(displays)).to eq(['block'])
    expect(s.find('svg', match: :first).text).to eq('seen')
    expect(s.evaluate_script('(b => [b.width, b.height])(u.getBBox())')).to eq([0, 0])
  end

  # `checkVisibility()` answers for a box: such an element has one in an `<svg>` that is shown, none under contents that are
  # skipped or in no `<svg>`, where no SVG element has any — in Chrome 159 and Firefox 162.
  it 'gives an SVG element a box in a rendered svg alone' do
    names = %w[symbol defs clipPath g rect]
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><body style="margin:0;font:16px/22px monospace">
      <svg width=9 height=9><defs id=a><rect id=b width=9 height=9 /></defs></svg>
      <div style="content-visibility:hidden"><svg><defs id=c><rect id=d width=9 height=9 /></defs></svg></div>
      <details><summary>s</summary><svg><defs id=e></defs></svg></details><div id=out></div>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[a, b, c, d, e].map((el) => el.checkVisibility())')).to eq([true, true, false, false, false])
    expect(s.evaluate_script(<<~JS)).to eq([[false, 0]] * names.size)
      #{names.to_json}.map((name) => {
        const el = document.createElementNS('http://www.w3.org/2000/svg', name);
        el.append('text');
        out.replaceChildren(el);
        return [el.checkVisibility(), out.offsetHeight];
      })
    JS
  end

  # …and none where it is misplaced: what a `<text>`'s content is made of outside one, a shape or a group in one, a filter
  # primitive outside a filter, what animates, whatever is in a shape (both; a gradient's stops: Chrome).
  it 'gives a misplaced SVG element no box' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=100 height=100><g><tspan id=a>x</tspan><textPath id=b>x</textPath><animate id=c /><feBlend id=d /><stop id=e /></g>
      <text id=t y=20>ab<tspan id=u>c<a id=v>d</a></tspan><rect id=f width=5 height=5 /><g id=g></g></text><rect width=5 height=5><set id=h /><tspan id=i>x</tspan></rect>
      <filter id=w><feMerge id=x></feMerge><rect id=j width=5 height=5 /></filter><defs><text><tspan id=y>d</tspan></text></defs></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("[id]")].filter((e) => e.checkVisibility()).map((e) => e.id)')).to eq(%w[t u v w x y])
    expect(s.evaluate_script('(b => [b.width, b.height])(j.getBBox())')).to eq([0, 0])
  end

  # …nor what is in one, wherever it stands: no client rect, no `getBBox()`, and no intersection (Chrome and Firefox).
  it 'gives what is in a misplaced SVG element no box' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=100 height=100><text y=20><svg><rect id=a width=5 height=5 /></svg><g><tspan id=b>x</tspan></g><text><tspan id=c>x</tspan></text></text>
      <rect width=9 height=9><g><rect id=d width=5 height=5 /></g></rect><g><rect id=e width=5 height=5 /></g></svg>
    HTML
    s.visit '/'
    s.execute_script(<<~JS)
      window.crossed = [];
      const io = new IntersectionObserver((l) => l.forEach((e) => { if (e.isIntersecting) crossed.push(e.target.id); }));
      document.querySelectorAll('[id]').forEach((e) => io.observe(e));
    JS
    expect(s.evaluate_script('[...document.querySelectorAll("[id]")].map((e) => [e.getClientRects().length, e.getBBox().width])')).to eq([[0, 0], [0, 0], [0, 0], [0, 0], [1, 5]])
    expect(s.evaluate_script('crossed')).to eq(%w[e])
  end

  # …nor an element SVG draws nothing for, by itself or by what it holds (both).
  it 'gives an SVG element that is not drawn no client rect' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=100 height=100><view /><foo></foo><g transform="translate(9 9)"><bar>t</bar></g><font></font></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("view, foo, g, bar, font")].map((e) => e.getClientRects().length)')).to eq([0, 0, 1, 0, 0])
  end

  # A container with nothing in it, or a shape or a `<use>` of no geometry, has a client rect of no size where its user space
  # begins (Chrome; at the `<svg>`'s origin in Firefox), and intersects there. What is in a `<defs>` or the like has none —
  # and both observers see it: its size, and an intersection (at the `<svg>`'s origin: Firefox; Chrome's where it would be).
  it 'has a rect for an empty container, and shows the observers what is in a `<defs>`' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><body style="margin:0"><svg width=100 height=100 style="display:block;margin:40px 0 0 30px"><g id=g></g><a id=a></a>
      <g id=m transform="translate(10 20)"></g><path id=p /><use id=u href="#none" /><text id=t></text>
      <defs id=d><rect id=r x=3 y=4 width=30 height=20 /><g id=e></g><foreignObject id=fo width=5 height=6></foreignObject></defs><symbol id=y><rect id=yr width=9 height=8 /></symbol>
      <clipPath id=c><rect id=cr width=7 height=6 /></clipPath><g id=x style="display:contents"></g></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[...document.querySelectorAll("[id]")].map((e) => [e.id, ...[...e.getClientRects()].map((r) => [r.x, r.y, r.width, r.height])])')).to eq([
      ['g', [30, 40, 0, 0]], ['a', [30, 40, 0, 0]], ['m', [40, 60, 0, 0]], ['p', [30, 40, 0, 0]], ['u', [30, 40, 0, 0]], ['t', [30, 40, 0, 0]],
      ['d'], ['r'], ['e'], ['fo'], ['y'], ['yr'], ['c'], ['cr'], ['x']
    ])
    expect(s.evaluate_script('(b => [b.width, b.height])(fo.getBBox())')).to eq([0, 0])
    s.execute_script(<<~JS)
      window.resized = {}; window.crossed = [];
      const ro = new ResizeObserver((l) => l.forEach((e) => { if (e.contentRect.width) resized[e.target.id] = [e.contentRect.width, e.contentRect.height]; }));
      const io = new IntersectionObserver((l) => l.forEach((e) => { if (e.isIntersecting && e.intersectionRatio === 1) crossed.push(e.target.id); }));
      document.querySelectorAll('[id]').forEach((e) => { ro.observe(e); io.observe(e); });
    JS
    expect(s.evaluate_script('resized')).to eq('r' => [30, 20], 'y' => [9, 8], 'yr' => [9, 8], 'cr' => [7, 6])
    expect(s.evaluate_script('crossed')).to eq(%w[g a m p u t d r e fo y yr c cr])
  end

  # …nor has an SVG element in a `<foreignObject>`, whose content is CSS boxes, or anything else in an SVG one's content,
  # whose button no user can click.
  it 'gives no box to HTML in SVG content, nor to an SVG element in that of a `<foreignObject>`' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><svg width=99 height=99><desc><button id=b>AA</button></desc><g id=g></g>
        <foreignObject id=fo width=50 height=50><p id=p>P</p></foreignObject></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq([[false] * 5, true, [0, 0], 'P'])
      (() => {
        const text = document.createElementNS('http://www.w3.org/2000/svg', 'text');
        text.textContent = 'TX';
        fo.append(text);
        const div = document.createElement('div');
        div.innerHTML = 'HTM<svg><rect width=5 height=5 /></svg>';
        g.append(div);
        const els = [b, text, div, div.querySelector('svg'), div.querySelector('rect')];
        return [els.map((el) => el.checkVisibility()), p.checkVisibility(), [text, div].map((el) => el.getClientRects().length), document.body.innerText];
      })()
    JS
    expect(s.has_button?('AA')).to be(false)
  end

  # An attribute that is no CSS property is of the units one is: a line's, a text's, a `<use>`'s, beside a rect's `width` and
  # the SVG DOM's `value`. Chrome 159's figures; Firefox 162 takes no `vi`, `vb`, nor small, large or dynamic viewport's
  # unit in such an attribute, where the text (CSS Values 4 §6.1) has them, and its own metrics of a face are Chrome's.
  it 'resolves the lengths of attributes by the font, the root and the viewport' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><html style="font-size:20px"><meta charset=utf-8><body style="margin:0;font:18px/1.5 serif">
      <svg id=s width=400 height=300 style="font-size:30px;font-family:sans-serif"></svg><svg width=0 height=0><rect id=q width=10 height=10 /></svg>
      <script>
        const make = (tag, attrs, into = s) => {
          const e = into.appendChild(document.createElementNS('http://www.w3.org/2000/svg', tag));
          for (const k in attrs) e.setAttribute(k, attrs[k]);
          return e;
        };
        const round = (n) => +n.toFixed(2);
        const figures = (unit) => {
          const line = make('line', {x2: `2${unit}`, y2: `4${unit}`}), box = line.getBoundingClientRect();
          const text = make('text', {x: `1${unit}`, dx: `1${unit}`}), use = make('use', {x: `2${unit}`, href: '#q'}), inner = make('svg', {width: `2${unit}`, height: 9});
          text.textContent = 'A';
          make('rect', {width: '100%', height: 9}, inner);
          const all = [line.x2.baseVal.value, box.width, box.height / 2, text.getBBox().x, use.getBBox().x, inner.getBBox().width, make('rect', {width: `2${unit}`, height: 1}).getBBox().width];
          return [...new Set(all.map(round))];
        };
      </script>
    HTML
    s.visit '/'
    figures = {
      'em' => 60, 'ex' => 31.7, 'ch' => 33.37, 'cap' => 41.28, 'ic' => 60, 'lh' => 90, 'rem' => 40, 'rex' => 18.36, 'rch' => 20, 'rcap' => 26.19, 'ric' => 40, 'rlh' => 46,
      'vw' => 20.48, 'vh' => 15.36, 'vi' => 20.48, 'vb' => 15.36, 'vmin' => 15.36, 'vmax' => 20.48, 'svw' => 20.48, 'lvh' => 15.36, 'dvmin' => 15.36, 'cm' => 75.59, 'Q' => 1.89, 'pt' => 2.67
    }
    expect(figures.keys.to_h {|unit| [unit, s.evaluate_script("figures('#{unit}')")] }).to eq(figures.transform_values {|px| [px] })
    # (…and of a math function, by a face nothing on the page is in)
    expect(s.evaluate_script(<<~JS)).to eq([70, 26.4])
      (() => {
        const width = (x2, style = '') => round(make('line', {x2, style}).getBoundingClientRect().width);
        return [width('calc(2em + 10px)'), width('2ch', 'font-family: monospace; font-size: 22px')];
      })()
    JS
  end

  # A `<use>`'s `x` and `y` are CSS's to give, where its `width` and `height`, and an inner `<svg>`'s and a `<symbol>`'s all
  # four, are read off the attributes alone: Chrome 159 and Firefox 162, where SVG 2 §7 has the properties give each — and
  # a `<symbol>`'s own geometry is that of the viewport it makes.
  it 'places what is used by its style, and sizes it by its attributes' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><body style="margin:0">
      <svg width=400 height=300><symbol id=y viewBox="0 0 10 10"><rect width=10 height=10 /></symbol><svg id=v viewBox="0 0 10 10" width=30 height=30><rect width=10 height=10 /></svg>
      <symbol id=own transform="translate(5,5)" width=50 height=50 x=9 y="10%" viewBox="0 0 10 10"><rect width=10 height=10 /></symbol>
      <use id=a href="#y" style="x:50px;y:20px;width:40px;height:20px"/><use id=b href="#v" style="width:60px;height:60px"/>
      <use id=c href="#y" x=5 width=20 height=20 style="x:70px;width:auto;height:50%"/><use id=d href="#y" width=20 height=20 style="x:calc(10% + 1em)"/>
      <use id=e href="#own"/><use id=f href="#own" x=3 width=20 height="50%"/>
      <svg id=g x=5 y=6 width=20 height=30 style="x:0;y:0px;width:auto;height:50px"><rect id=h width="100%" height="100%"/></svg></svg>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      Object.fromEntries([...'abcdefh'].map((id) => {
        const b = document.getElementById(id).getBBox();
        return [id, [b.x, b.y, b.width, b.height]];
      }))
    JS
    expect(got).to eq(
      'a' => [100, 20, 300, 300], 'b' => [0, 0, 30, 30], 'c' => [70, 0, 20, 20], 'd' => [56, 0, 20, 20],
      'e' => [14, 35, 50, 50], 'f' => [17, 100, 20, 20], 'h' => [0, 0, 20, 30]
    )
    expect(s.evaluate_script("(({x, y}) => [x, y])(document.getElementById('h').getBoundingClientRect())")).to eq([5, 6])
  end

  # What an `<svg>` draws in its box is no layout walk's to read: moving it lays nothing out again — but where a
  # `<foreignObject>`'s content is laid out at what is written, or a `<text>`'s font is.
  it 'moves a shape with no layout, and a foreign object with one', engine_global: true do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><style>body{margin:0;font:16px sans-serif} .big{font-size:40px;font-family:serif} .far{x:90px}</style>
      <svg width=400 height=300><g id=g><rect id=r width="10%" height=10 /><text id=t y=20>abc</text></g><use id=u href="#r"/></svg>
      <script>
        const find = (id) => document.getElementById(id);
        const left = (id) => find(id).getBoundingClientRect().x;
        // The walks a change has, and where it leaves `id`.
        const after = (change, id = 'r') => {
          left(id);
          const before = RustyRacer.steps.layoutPasses();
          change();
          const at = left(id);
          return [at, RustyRacer.steps.layoutPasses() - before];
        };
      </script>
    HTML
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq([[30, 0], [50, 0], [35, 0], [110, 0], [7, 0], [27, 0]])
      [after(() => find('r').setAttribute('x', 30)), after(() => find('g').setAttribute('transform', 'translate(20)')),
       after(() => find('u').setAttribute('x', 5), 'u'), after(() => find('r').setAttribute('class', 'far')),
       after(() => { find('g').removeAttribute('transform'); find('t').setAttribute('x', 7); }, 't'),
       after(() => { find('g').style.transform = 'translate(20px)'; }, 't')]
    JS
    expect(s.evaluate_script(<<~JS)).to eq([[80, 90], [true, 20, 30], [true, 40, 30]])
      (() => {
        const width = () => find('t').getBoundingClientRect().width, was = width();
        find('t').setAttribute('class', 'big');
        const text = [Math.round(find('t').getBBox().height) > 40 && width() > 2 * was];
        const g = find('g'), object = document.createElementNS('http://www.w3.org/2000/svg', 'foreignObject');
        g.style.transform = '';
        object.setAttribute('width', 50);
        object.setAttribute('height', 50);
        object.innerHTML = '<div xmlns="http://www.w3.org/1999/xhtml" id="in">x</div>';
        g.appendChild(object);
        object.setAttribute('x', 20);
        const box = () => [find('in').getBoundingClientRect().x, find('in').offsetWidth - 20];
        const out = [[...text, ...box()]];
        g.setAttribute('transform', 'translate(20)');
        out.push([...text, ...box()]);
        object.setAttribute('x', 60);
        object.setAttribute('width', 110);
        return [box(), ...out];
      })()
    JS
  end

  def on_page(body, js)
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!doctype html><style>body{margin:0;font:20px 'Liberation Sans'}</style>#{body}"]] })
    session.visit '/'
    session.evaluate_script(js)
  end

  # (…an icon of a sprite, which is no element of the page there)
  # The instance is in a shadow tree of its own (SVG 2 §5.6.3), whose elements the rules match as the clones they are, with
  # no `svg` or `.on` around them that is around the `<use>` alone — for a client rect as for a painting.
  it "measures a use's instance by the rules that match in its own tree" do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><style>body{margin:0}svg{display:block} rect{width:10px;height:10px} .off rect{width:40px} .on rect{height:50px} rect:nth-child(2){x:20px}</style>
      <svg width=0 height=0 class=off><defs><path/><rect id=shape /></defs></svg>
      <svg width=100 height=100 class=on><use id=use href="#shape"/></svg>
    HTML
    s.visit '/'
    expect(s.evaluate_script('(({x, y, width, height}) => [x, y, width, height])(use.getBoundingClientRect())')).to eq([0, 0, 10, 10])
    expect(s.evaluate_script('[document.elementFromPoint(5, 5)?.id, document.elementFromPoint(5, 30)?.id, document.elementFromPoint(25, 5)?.id]')).to eq(['use', '', ''])
  end

  # (…a scroll to it too, and a range's rects, the referenced element in a tree that is not rendered: Chrome and Firefox)
  it "scrolls to a use by its instance's transforms" do
    page = <<~HTML
      <svg style="display:none"><g id=gg><rect width=10 height=10 transform="translate(20 30)"/></g></svg>
      <div style="height:3000px"></div><svg style="display:block" width=200 height=100><use id=u href=#gg y=60 /></svg><div style="height:3000px"></div>
    HTML
    got = on_page(page, <<~JS)
      (() => {
        u.scrollIntoView();
        const range = document.createRange();
        range.selectNode(u);
        const {x, y, width, height} = range.getBoundingClientRect();
        return [scrollY, [x, y, width, height]];
      })()
    JS
    expect(got).to eq([3090, [20, 0, 10, 10]])
  end

  it 'finds a use by what its instance draws' do
    hits = on_page(<<~HTML, '[[5, 5], [55, 5], [80, 5], [115, 15], [105, 5], [135, 15], [205, 45], [5, 65], [55, 65], [105, 65], [155, 65]].map(([x, y]) => document.elementFromPoint(x, y).id)')
      <svg id=sv width=300 height=100 style="display:block"><defs><rect id=dr width=30 height=30 /><g id=dg><rect width=20 height=20 /></g><rect id=dn width=30 height=30 pointer-events=none /><use id=du href=#dr /></defs>
      <symbol id=sy x=10 y=10 width=20 height=20><rect width=40 height=40 /></symbol><use id=a href=#dr /><use id=b href=#dg x=50 /><use id=c href=#sy x=100 /><rect id=vis x=200 width=30 height=30 /><use id=d href=#vis y=40 />
      <use id=e href=#dr y=60 fill=none /><use id=f href=#dn x=50 y=60 /><use id=g href=#du x=100 y=60 /><use id=h href=#dr x=150 y=60 style="pointer-events:none"/></svg>
    HTML
    expect(hits).to eq(%w[a b sv c sv sv d sv sv g sv])
  end

  # (…inert as the use is, and rendered as its conditional processing says)
  it 'finds a use of a sprite behind a modal, and none that draws nothing' do
    hits = on_page(<<~HTML, "(document.querySelector('dialog').showModal(), [[5, 5], [35, 5], [65, 5]].map(([x, y]) => document.elementFromPoint(x, y).id))")
      <svg width=0 height=0 style="position:absolute"><symbol id=sy><rect width=20 height=20 /></symbol><rect id=re width=20 height=20 /><symbol id=no systemLanguage="xx"><rect width=20 height=20 /></symbol></svg>
      <dialog style="position:fixed;inset:0;margin:0;padding:0;border:0"><svg id=icons width=100 height=20><use id=a href=#sy /><use id=b href=#re x=30 /><use id=c href=#no x=60 /></svg></dialog>
    HTML
    expect(hits).to eq(%w[a b icons])
  end

  # (…a comma too many, Firefox's and the text's; Chrome takes the items there are)
  it 'places a text by no list that has an item that is none' do
    places = on_page(<<~HTML, "[...document.querySelectorAll('text')].map((t) => [t.getBBox().x, t.getRotationOfChar(0)])")
      <svg><text x="10 1foo 40">abc</text><text x="5 -">abc</text><text rotate="30 x">abc</text><text x="10,,20">abc</text><text x="1em calc(2em + 5px),50%">abc</text><text x="10 , 20">abc</text></svg>
    HTML
    expect(places).to eq([[0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [10, 0]])
  end

  it 'measures a text of several faces at the first ask' do
    text = "<svg><defs><text id=t y=20><tspan font-family='Liberation Sans'>aa</tspan><tspan font-family='Liberation Serif'>bb</tspan><tspan font-family='Liberation Mono'>cc</tspan></text></defs><use id=u href=#t /></svg>"
    first, second = on_page(text, "[0, 1].map(() => document.getElementById('u').getBBox().width)")
    expect(first).to be > 40
    expect(first).to eq(second)
  end

  # (…the initial font's and a viewport's of no size)
  it 'has an image of the size its relative lengths come to' do
    sizes = on_page(<<~HTML, 'window.sizes')
      <script>
        window.sizes = {};
        for (const width of ['5ex', '5ch', '2rem', '1lh', '1cap', '1ic', '10vw', '50%']) {
          const img = new Image();
          img.onload = () => { sizes[width] = img.naturalWidth; };
          img.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="37"/>`);
          document.body?.append(img);
        }
      </script>
    HTML
    expect(sizes).to eq('5ex' => 37, '5ch' => 40, '2rem' => 32, '1lh' => 18, '1cap' => 10, '1ic' => 16, '10vw' => 0, '50%' => 300)
  end

  # SVG 2 §4.6.3 has getCTM() of an element that is not rendered multiply the `transform`s up to its viewport: both browsers
  # leave out that of one with no box, `display: none` or in another shape — but in a `<g>` of `display: none`, where Chrome
  # keeps its own and the `<g>`'s, as the text does.
  it 'leaves the transform of an element with no box out of its matrix' do
    matrices = on_page(<<~HTML, "[...document.querySelectorAll('[id]')].map((e) => { const m = e.getCTM(); return [e.id, m.a, m.e, m.f]; })")
      <svg width=200 height=200 viewBox="0 0 100 100" style="position:absolute">
        <rect id=none style="display:none" transform="translate(3 4)"/><rect id=in_g transform="scale(2)"/>
        <g style="display:none" transform="translate(5 6)"><rect id=in_none transform="scale(3)"/></g>
        <rect transform="translate(1 1)"><rect id=in_rect transform="scale(3)"/></rect>
      </svg>
      <svg width=200 height=200 viewBox="0 0 100 100" style="display:none"><rect id=in_svg transform="scale(3)"/></svg>
    HTML
    expect(matrices).to eq([['none', 2, 0, 0], ['in_g', 4, 0, 0], ['in_none', 6, 10, 12], ['in_rect', 2, 2, 2], ['in_svg', 1, 0, 0]])
  end

  # (…Chrome's figures, 2026-12-31; Firefox's own are the same at any scale too, though not their font size's whole pixels)
  it 'measures a text of `text-rendering: geometricPrecision` the same at any scale' do
    boxes = on_page(<<~HTML, "[...document.querySelectorAll('text')].map((t) => { const b = t.getBBox(); return [b.y, b.height]; })")
      #{[1, 1.5, 3].map {|zoom| %(<svg style="zoom: #{zoom}"><text font-size=20 y=50 font-family=monospace text-rendering=geometricPrecision>99</text></svg>) }.join}
      <svg style="zoom: 2"><text font-size=20 y=50 font-family=monospace>99</text></svg>
    HTML
    expect(boxes).to eq([[29, 27], [29, 27], [29, 27], [28.5, 27.5]])
  end

  # SVG 2 §5.8's `getIntersectionList()` and its like: the graphics elements whose rendered content meets a rectangle of the
  # `<svg>`'s coordinates, or is all in it. (…Chrome's figures, 2027-01-01, but for its enclosures, which have those that are
  # drawn nowhere too; Firefox has none of the four.)
  # SVG 2 §5.13.3, and Chrome 159 but for what is hidden or in a <defs>, which its getEnclosureList() has: an
  # element is there by "the shape in child's coordinate system that is sensitive to hit detection". (Firefox 162 has neither.)
  it 'lists the graphics elements that meet a rectangle, or are in it' do
    got = on_page(<<~HTML, <<~JS)
      <svg id=s width=200 height=200 viewBox="0 0 200 200"><rect id=a x=10 y=10 width=10 height=10 /><line id=l x1=0 y1=0 x2=100 y2=100 stroke=red />
      <circle id=c cx=50 cy=50 r=20 /><path id=h d="M60 0H100V40" fill=none stroke=blue /><g id=g transform="translate(70 70) rotate(45)"><rect id=r width=10 height=10 /></g>
      <rect id=n x=10 y=10 width=10 height=10 pointer-events=none /><defs><rect id=d width=50 height=50 /></defs><rect id=v x=10 y=10 width=10 height=10 visibility=hidden />
      <svg id=i x=80 width=20 height=20><rect id=j width=5 height=5 /></svg></svg>
    HTML
      (() => {
        const rect = (x, y, width, height) => Object.assign(s.createSVGRect(), { x, y, width, height });
        const ids = (list) => [...list].map((e) => e.id).join(' ');
        const all = rect(-9, -9, 400, 400);
        const list = s.getIntersectionList(rect(11, 11, 2, 2), null);
        const before = list.length;
        l.remove();
        return [
          [[11, 11, 2, 2], [32, 32, 1, 1], [75, 20, 2, 2], [65, 70, 12, 16], [62, 69, 1, 1], [80, 0, 6, 6], [0, 0, 200, 200]].map((r) => ids(s.getIntersectionList(rect(...r), null))),
          [[9, 9, 12, 12], [0, 0, 200, 200]].map((r) => ids(s.getEnclosureList(rect(...r), null))),
          ids(s.getIntersectionList(all, g)),
          [a, g, i, n].map((e) => s.checkIntersection(e, all)),
          [a, r].map((e) => s.checkEnclosure(e, rect(0, 0, 79, 79))),
          [String(list), before, list.length],
          (() => { try { s.getIntersectionList({x: 0, y: 0, width: 1, height: 1}, null) } catch (e) { return e.name } })()
        ];
      })()
    JS
    expect(got).to eq(
      [['a', '', '', 'r', '', 'h j', 'a c h r j'], ['a', 'a c r j'], 'r', [true, true, true, false], [true, false], ['[object NodeList]', 2, 2], 'TypeError']
    )
  end

  # The user space of a viewport of no size, or of a `viewBox` of none, is its own pixels': Chrome 159 and Firefox 162, where the
  # driver had no matrix (2027-01-02).
  it 'has a matrix in a viewport of no size' do
    got = ['width="0" height="0"', 'width="0" height="0" viewBox="0 0 20 10"', 'width="10" height="10" viewBox="0 0 0 10"'].map {|viewport|
      on_page(<<~HTML, "(() => { const r = document.getElementById('r'), m = r.getCTM(), b = r.getBBox(); return [m.a, m.d, m.e, m.f, b.width, b.height]; })()")
        <svg #{viewport}><g transform="translate(2, 3)"><rect id="r" width="5" height="4"/></g></svg>
      HTML
    }
    expect(got).to all(eq([1, 1, 2, 3, 5, 4]))
  end

  # The `width` and `height` of an inner `<svg>` and of a `<use>` are attributes alone, no presentation hints: Chrome 159 and Firefox
  # 162, where SVG 2 has them properties (2027-01-02) — the outermost `<svg>`'s are, whichever it is now.
  it 'computes the size of an inner svg and of a use as auto, whatever their attributes say' do
    got = on_page(<<~HTML, <<~JS)
      <svg id="o" width="100" height="100"><svg id="i" width="30" height="20"/><use id="u" width="30" height="20"/><svg id="c" width="30" style="width: 7px"/></svg>
    HTML
      (() => {
        const width = (id) => getComputedStyle(document.getElementById(id)).width, i = document.getElementById('i'), o = document.getElementById('o');
        const all = ['o', 'i', 'u', 'c'].map(width);
        document.body.moveBefore(i, null);
        all.push(width('i'));
        o.moveBefore(i, null);
        return [...all, width('i')];
      })()
    JS
    expect(got).to eq(%w[100px auto auto 7px 30px auto])
  end
end
