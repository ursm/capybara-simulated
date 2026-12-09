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
end
