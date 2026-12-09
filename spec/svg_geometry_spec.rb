require 'capybara/simulated'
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
end
