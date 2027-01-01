# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# What the 2D canvas's drawing operations leave in the bitmap (canvas.rs, canvas_path.rs): an anti-aliased box edge,
# an even-odd path, linear / radial / conic gradients, a transformed pattern, drawImage smoothed and nearest, a shadow,
# the compositing operators, a clip, clearRect, a dashed stroke, Display P3; and the paths — SVG path data, arcTo,
# roundRect, a dashed transformed ellipse, addPath, isPointInPath / isPointInStroke. Each held to the figures the
# rasterizer gave when it was ported to Rust, which matched the JS one it replaced to the byte — but the shadow, since
# blurred by the σ the spec gives (half the blur, as Chrome's: each alpha within 6 of its) over a plane that does not
# clamp at the canvas's edge, drawImage's nearest, since a pixel its rectangle's edge partly covers takes the image's
# edge, its centre past it or not, `hue`, since blended (Chrome's within 1), the clip, since anti-aliased (Chrome's
# within 2), and a pixel of the dashed ellipse, since each side of a curve is joined on its own (by 1).
RSpec.describe 'canvas rasterizer' do
  let(:app) { ->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>x</body>']] } }
  let(:fixtures) { File.join(__dir__, 'fixtures/canvas_raster') }

  {'probe' => 'expected', 'paths' => 'paths'}.each do |probe, figures|
    it "paints every operation of #{probe}.js to the recorded figures" do
      s = simulated_session(app)
      s.visit '/'
      got = JSON.parse(s.evaluate_script(File.read(File.join(fixtures, "#{probe}.js"))))
      JSON.parse(File.read(File.join(fixtures, "#{figures}.json"))).each do |name, pixels|
        expect(got[name]).to eq(pixels), "#{name} differs"
      end
    end
  end

  it 'draws nothing of a smoothed source rectangle that lies wholly off the image' do
    s = simulated_session(app)
    s.visit '/'
    px = s.evaluate_script(<<~JS)
      (function () {
        var src = new OffscreenCanvas(2, 2); src.getContext('2d').fillRect(0, 0, 2, 2);
        var c = new OffscreenCanvas(4, 4), x = c.getContext('2d');
        x.fillStyle = 'gray'; x.fillRect(0, 0, 4, 4);
        x.drawImage(src, 5, 5, 2, 2, 0, 0, 4, 4);
        return Array.from(x.getImageData(1, 1, 1, 1).data);
      })()
    JS
    expect(px).to eq([128, 128, 128, 255])
  end

  it 'clears what fillText does not cover under a whole-canvas operator' do
    s = simulated_session(app)
    s.visit '/'
    corner = s.evaluate_script(<<~JS)
      (function () {
        var c = new OffscreenCanvas(40, 20), x = c.getContext('2d');
        x.fillStyle = 'gray'; x.fillRect(0, 0, 40, 20);
        x.globalCompositeOperation = 'copy'; x.fillStyle = 'black'; x.font = '16px sans-serif'; x.fillText('i', 2, 15);
        return Array.from(x.getImageData(39, 19, 1, 1).data);
      })()
    JS
    expect(corner).to eq([0, 0, 0, 0])                                          # `copy` leaves nothing it did not draw
  end

  # Chrome 159 and Firefox 162 — but a fill of neither width nor height, which Firefox clears by and Chrome, as HTML ("If either
  # w or h are zero, this method has no effect"), does nothing for.
  it 'clears the canvas by what covers nothing under a whole-canvas operator, but for a transform onto a line' do
    s = simulated_session(app)
    s.visit '/'
    left = s.evaluate_script(<<~JS)
      ((cone) => Object.entries({
        'a fill of no width':     (x) => x.fillRect(10, 10, 0, 20),
        'a fill of no height':    (x) => x.fillRect(10, 10, 20, 0),
        'a fill of neither':      (x) => x.fillRect(10, 10, 0, 0),
        'a clear of no width':    (x) => x.clearRect(10, 10, 0, 20),
        'a path of no width':     (x) => { x.rect(1, 1, 0, 5); x.fill(); },
        'a gradient of no stops': (x) => { x.fillStyle = x.createLinearGradient(0, 0, 9, 0); x.fillRect(0, 0, 40, 20); },
        'a gradient off a cone':  (x) => { x.fillStyle = cone(x, [5, 10, 1], [0, 10, 2]); x.fillRect(0, 0, 40, 20); },
        'a gradient of no cone':  (x) => { x.fillStyle = cone(x, [5, 10, 0], [5, 10, 0]); x.fillRect(0, 0, 40, 20); },
        'a fill on a line':       (x) => { x.scale(0, 1); x.fillRect(10, 10, 5, 5); },
        'a path on a line':       (x) => { x.rect(1, 1, 5, 5); x.scale(0, 1); x.fill(); },
        'a stroke on a line':     (x) => { x.rect(1, 1, 5, 5); x.scale(0, 1); x.stroke(); },
        'a text on a line':       (x) => { x.scale(0, 1); x.fillText('x', 10, 10); }
      }).filter(([, draw]) => {
        const x = new OffscreenCanvas(40, 20).getContext('2d');
        x.fillRect(0, 0, 40, 20);
        x.globalCompositeOperation = 'copy';
        draw(x);
        return x.getImageData(30, 10, 1, 1).data[3] === 255;
      }).map(([name]) => name))((x, from, to) => {
        const gradient = x.createRadialGradient(...from, ...to);
        gradient.addColorStop(0, 'red');
        gradient.addColorStop(1, 'red');
        return gradient;
      })
    JS
    expect(left).to eq(['a fill of neither', 'a clear of no width', 'a fill on a line', 'a path on a line', 'a stroke on a line', 'a text on a line'])
  end

  # A canvas whose bitmap cannot be allocated has none: a clip or a fill of it does nothing, rather than abort the
  # isolate or throw (Chrome: no throw for either).
  it 'clips and fills nothing on a canvas too large for a bitmap, rather than abort' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (function () {
        var c = document.createElement('canvas'); c.width = c.height = 2147483647;
        var x = c.getContext('2d'); x.rect(0, 0, 1, 1);
        try { x.clip(); x.fillRect(0, 0, 1, 1); return 'no throw'; } catch (e) { return e.name; }
      })()
    JS
    expect(got).to eq('no throw')
  end

  it 'draws nothing under a transform past what a double holds, and strokes a too-fine dash pattern whole' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (function () {
        var x = new OffscreenCanvas(10, 10).getContext('2d');
        x.scale(1e200, 1); x.scale(1e200, 1); x.fillRect(0, 0, 1, 1);
        var painted = Array.from(x.getImageData(0, 0, 10, 10).data).some(function (v) { return v !== 0; });
        var y = new OffscreenCanvas(100, 10).getContext('2d');
        y.setLineDash([1e-9, 1e-9]); y.beginPath(); y.moveTo(0, 5); y.lineTo(100, 5); y.stroke();
        return [painted, y.getImageData(50, 5, 1, 1).data[3] > 0];
      })()
    JS
    expect(got).to eq([false, true])
  end

  # Chrome's answers (measured): a path added to another is continued from its own last point, a copied one from the
  # point it had; a DOMPointInit radius missing a member takes it as 0; a non-finite radius before a negative one makes
  # roundRect nothing, as the spec reads them in order.
  it 'continues a path from where an added or copied one left off, and reads roundRect radii as the spec does' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (function () {
        var ctx = new OffscreenCanvas(100, 100).getContext('2d'), r = [];
        ctx.lineWidth = 2;
        var p = new Path2D(); p.moveTo(10, 10); p.lineTo(20, 10);
        var q = new Path2D(); q.moveTo(50, 50); q.lineTo(60, 50);
        p.addPath(q); p.lineTo(60, 70);
        r.push(ctx.isPointInStroke(p, 60, 60), ctx.isPointInStroke(p, 40, 40));
        var a = new Path2D(); a.moveTo(10, 10); a.lineTo(20, 10);
        var b = new Path2D(a); b.lineTo(20, 30);
        r.push(ctx.isPointInStroke(b, 20, 20));
        var rr = new Path2D(); rr.roundRect(0, 0, 10, 10, [{x: 5}]);
        r.push(ctx.isPointInPath(rr, 0.5, 0.5));
        try { new Path2D().roundRect(0, 0, 10, 10, [NaN, -1]); r.push('nothing'); } catch (e) { r.push(e.name); }
        try { new Path2D().roundRect(0, 0, 10, 10, [-1, NaN]); r.push('nothing'); } catch (e) { r.push(e.name); }
        return r;
      })()
    JS
    expect(got).to eq([true, false, true, true, 'nothing', 'RangeError'])
  end

  # Chrome's answers (measured): SVG path data in error — short of a number, a number out of range, not opening with a
  # moveto, an arc flag that is not one `0` or `1` — draws up to the segment in error and no further, and the current
  # point stays the last one drawn; a radii object whose `@@iterator` is not a method is a TypeError. A
  # Path2D's array is the page's to replace — a lying one is no current point, not a crash.
  it 'stops SVG path data at a segment short of a number, and trusts nothing in a path array the page hands over' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (function () {
        var ctx = new OffscreenCanvas(100, 100).getContext('2d'), r = [];
        var p = new Path2D('M0 0 L100 0 L100 100 L0');
        r.push(ctx.isPointInPath(p, 60, 20), ctx.isPointInPath(p, 20, 60), ctx.isPointInPath(p, 99, 98));
        var q = new Path2D('M0 0 L100 0 L50'); q.lineTo(100, 100);
        r.push(ctx.isPointInStroke(q, 100, 50));
        // (…a number out of range, a first command that is no moveto, a flag that is not one character; and flags
        // packed into one number, which is no error)
        r.push(ctx.isPointInPath(new Path2D('M0 0 L100 0 L1e400 100 L0 100 Z'), 50, 50));
        r.push(ctx.isPointInPath(new Path2D('L100 0 L100 100 L0 100 Z'), 50, 50));
        r.push(ctx.isPointInPath(new Path2D('M0 0 L100 0 A 10 10 0 2 1 100 100 L0 100 Z'), 50, 50));
        r.push(ctx.isPointInPath(new Path2D('M0 0 L100 0 A50 50 0 0150 100 Z'), 60, 40));
        try { new Path2D().roundRect(0, 0, 10, 10, {[Symbol.iterator]: 1, x: 1}); r.push('nothing'); } catch (e) { r.push(e.name); }
        var h = new Path2D(); h.moveTo(0, 0);
        h._buf = new Float64Array([8, 0, 0, 100, 0, 0, 0, 0]);
        h.lineTo(1, 1); h.closePath();
        r.push('alive');
        return r;
      })()
    JS
    expect(got).to eq([true, false, true, true, false, false, false, true, 'TypeError', 'alive'])
  end

  # A rectangle drawn with a negative width or height has its edges the other way round, and casts the same shadow as
  # the one drawn forwards.
  it 'casts the shadow of a rectangle drawn backwards' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const draw = (x, y, w, h) => {
          const g = Object.assign(document.createElement('canvas'), {width: 60, height: 60}).getContext('2d');
          g.shadowColor = 'rgba(0, 0, 0, 0.8)';
          g.shadowBlur = 6;
          g.shadowOffsetX = 4;
          g.fillRect(x, y, w, h);
          return Array.from(g.getImageData(0, 0, 60, 60).data).join();
        };
        const forwards = draw(10, 10, 30, 30);
        return [draw(40, 10, -30, 30) === forwards, draw(10, 40, 30, -30) === forwards];
      })()
    JS
    expect(got).to eq([true, true])
  end

  # The `clear` operator clears where the shape is, whatever its paint: a transparent one, `globalAlpha` at 0 and an image
  # with nothing in it too (Chrome 159 and Firefox 162, 2027-01-01).
  it 'clears under a transparent shape of the clear operator' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['transparent', 'red', null].map((fill) => {
        const canvas = () => Object.assign(document.createElement('canvas'), {width: 20, height: 10});
        const g = canvas().getContext('2d');
        g.fillStyle = 'lime';
        g.fillRect(0, 0, 20, 10);
        g.globalCompositeOperation = 'clear';
        if (fill === 'red') g.globalAlpha = 0;
        if (fill) { g.fillStyle = fill; g.fillRect(0, 0, 5, 10); } else g.drawImage(canvas(), -15, 0);
        return [2, 8].map((x) => g.getImageData(x, 2, 1, 1).data[3]);
      })
    JS
    expect(got).to eq([[0, 255]] * 3)
  end

  # …nor a gradient's with no stops; and one that casts a shadow clears all the clip leaves (both engines again) — but
  # for one of no size, by HTML's `fillRect()` and Firefox.
  it 'clears under a shape of no gradient stops, and the whole clip under one that casts a shadow' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [(g) => { g.fillStyle = g.createLinearGradient(0, 0, 9, 0) }, (g) => { g.shadowColor = 'black'; g.shadowOffsetX = 3 }].map((set) => {
        const g = Object.assign(document.createElement('canvas'), {width: 20, height: 10}).getContext('2d');
        g.fillStyle = 'lime';
        g.fillRect(0, 0, 20, 10);
        g.beginPath();
        g.rect(0, 0, 15, 10);
        g.clip();
        g.globalCompositeOperation = 'clear';
        set(g);
        g.fillRect(0, 0, 0, 10);
        const before = g.getImageData(9, 2, 1, 1).data[3];
        g.fillRect(0, 0, 5, 10);
        return [before, ...[2, 12, 17].map((x) => g.getImageData(x, 2, 1, 1).data[3])];
      })
    JS
    expect(got).to eq([[255, 0, 255, 255], [255, 0, 0, 255]])
  end

  # (…alpha at points of a 100x50 canvas: Chrome and Firefox)
  it 'strokes a curve with a line wider than it is round on both its sides' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [[200, 100, 50, 25, true], [200, 0, 0, 25, true], [100, 0, 50, 50, false]].map(([width, x, y, r, back]) => {
        const g = Object.assign(document.createElement('canvas'), {width: 100, height: 50}).getContext('2d');
        g.lineWidth = width;
        g.arc(x, y, r, 0, -Math.PI / 2, back);
        g.stroke();
        return [[1, 1], [50, 25], [98, 1], [1, 48], [98, 48]].map(([x, y]) => g.getImageData(x, y, 1, 1).data[3]);
      })
    JS
    expect(got[0].first(2) + got[1].first(2)).to eq([0] * 4)
    expect(got[2]).to eq([0] * 5)
  end

  # (…where Chrome and Firefox have 0, 140, 210, 255, 0)
  it 'strokes straight lines as such, however short they are and little they turn' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), {width: 100, height: 100}).getContext('2d');
        g.lineWidth = 40;
        for (let i = 0; i <= 12; i++) g.lineTo(50 + 4 * Math.cos(Math.PI * i / 12), 50 + 4 * Math.sin(Math.PI * i / 12));
        g.stroke();
        return [[50, 32], [38, 40], [62, 40], [50, 66], [50, 76]].map(([x, y]) => g.getImageData(x, y, 1, 1).data[3]);
      })()
    JS
    expect(got).to match([0, a_value_within(20).of(140), a_value_within(20).of(210), 255, 0])
  end

  # (…as Chrome and Firefox)
  it 'rounds a join on the outer side of its turn alone' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), {width: 100, height: 100}).getContext('2d');
        g.lineWidth = 60;
        g.lineJoin = 'round';
        for (let i = 0; i <= 8; i++) g.lineTo(50 + 6 * Math.cos(Math.PI * i / 16), 50 + 6 * Math.sin(Math.PI * i / 16));
        g.stroke();
        const turned = [[35, 35], [50, 30], [30, 60], [66, 66], [72, 58]].map(([x, y]) => g.getImageData(x, y, 1, 1).data[3]);
        g.clearRect(0, 0, 100, 100);
        g.strokeRect(50, 50, 20, 0);
        return [turned, [[30, 50], [90, 50]].map(([x, y]) => g.getImageData(x, y, 1, 1).data[3])];
      })()
    JS
    expect(got).to eq([[0, 0, 0, 255, 255], [255, 255]])
  end

  # A dash pattern goes by the length of the curve as it was flattened, which the points a wide pen adds to it change none of: a
  # progress ring at its start shows nothing of itself.
  it 'draws no dot of a ring its dash pattern has all of off' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [[18, 113], ...[10, 18, 20, 30, 40].map((r) => [r, 2 * Math.PI * r])].map(([r, length]) => {
        const g = Object.assign(document.createElement('canvas'), {width: 200, height: 200}).getContext('2d');
        g.lineWidth = 10;
        g.lineCap = 'round';
        g.setLineDash([length, length]);
        g.lineDashOffset = length;
        g.arc(100, 100, r, 0, 2 * Math.PI);
        g.stroke();
        return g.getImageData(0, 0, 200, 200).data.some((v) => v);
      })
    JS
    expect(got).to eq([false] * 6)
  end

  # How many pixels the strokes cover, as Chrome 159 and Firefox 162 have it: a curve's by a pen far wider than it is round, and the
  # dots a dash of no length leaves with caps.
  it 'strokes a curve to its whole width however few points it is flattened to, and a dash of no length as its caps' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const covered = (draw) => {
          const g = Object.assign(document.createElement('canvas'), {width: 400, height: 400}).getContext('2d');
          draw(g);
          const {data} = g.getImageData(0, 0, 400, 400);
          let sum = 0;
          for (let i = 3; i < data.length; i += 4) sum += data[i];
          return Math.round(sum / 255);
        };
        const dashed = (cap, dash) => covered((g) => {
          g.lineWidth = 10;
          g.lineCap = cap;
          g.setLineDash(dash);
          g.moveTo(10, 50);
          g.lineTo(90, 50);
          g.stroke();
        });
        return [
          ...[[1, 0, 0, 1, 0, 0], [1, .2, 0, .3, 0, 80]].flatMap((to) => [3, 150].map((width) => covered((g) => {
            g.transform(...to);
            g.lineWidth = width;
            g.arc(200, 200, 20, 0, 3);
            g.stroke();
          }))),
          covered((g) => {
            g.lineWidth = 150;
            g.moveTo(190, 200);
            g.quadraticCurveTo(200, 190, 210, 200);
            g.stroke();
          }),
          ...['butt', 'round', 'square'].map((cap) => dashed(cap, [0, 20])),
          dashed('round', [0, 0, 0, 20]),
          // (…a dot is as it is whatever the transform scales it by, and one at a corner no join)
          covered((g) => {
            g.scale(1e6, 1e6);
            g.lineWidth = 1e-5;
            g.lineCap = 'round';
            g.setLineDash([0, 2e-5]);
            g.moveTo(1e-5, 5e-5);
            g.lineTo(9e-5, 5e-5);
            g.stroke();
          }),
          covered((g) => {
            g.lineWidth = 6;
            g.setLineDash([0, 0, 5, 5]);
            g.lineDashOffset = 5;
            g.rect(100, 100, 50, 50);
            g.stroke();
          }),
          // (…a curve that turns by more than half a circle has a hole at its centre)
          covered((g) => {
            g.lineWidth = 60;
            g.arc(200, 200, 20, 0, 7);
            g.stroke();
          })
        ];
      })()
    JS
    figures = [183, 18_075, 54, 5405, 9169, 0, 307, 400, 307, 307, 600, 7552]
    expect(got).to match(figures.map {|n| a_value_within([4, n * 0.015].max).of(n) })
  end

  it 'strokes nothing of a line scaled past any number' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), {width: 100, height: 100}).getContext('2d');
        g.scale(1e300, 1);
        g.lineWidth = 5;
        g.moveTo(-1e100, 50);
        g.lineTo(1e100, 50);
        g.stroke();
        return g.getImageData(50, 50, 1, 1).data[3];
      })()
    JS
    expect(got).to eq(0)
  end

  it 'finds a point in a path scaled past any number, and none in one scaled to nothing' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [Number.MAX_VALUE, 1e-30, 0].map((scale) => {
        const g = document.createElement('canvas').getContext('2d');
        g.scale(scale, scale);
        g.rect(-10, -10, 20, 20);
        return [g.isPointInPath(0, 0), g.isPointInPath(0, 0, 'evenodd')];
      })
    JS
    expect(got).to eq([[true, true], [true, true], [false, false]])
  end
end
