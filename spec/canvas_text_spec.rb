# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A canvas's text shaped and measured natively (csim_native's text.rs): HarfBuzz's shaping in the face the family
# resolves to, kerned unless `fontKerning` says none, put in visual order by the bidirectional algorithm on the
# canvas's direction. Each figure is Chrome's in the specs' fonts, Arial resolving to Liberation Sans.
RSpec.describe 'canvas text' do
  let(:app) { ->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] } }

  it 'measures a line as Chrome does' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const c = document.createElement('canvas').getContext('2d');
        c.font = '16px Arial';
        const m = c.measureText('Hello, Wgjy');
        const kerned = c.measureText('AVAVAV').width;
        c.fontKerning = 'none';
        const plain = c.measureText('AVAVAV').width;
        return [m.width, m.actualBoundingBoxLeft, m.actualBoundingBoxRight, m.actualBoundingBoxAscent, m.actualBoundingBoxDescent,
                m.fontBoundingBoxAscent, m.fontBoundingBoxDescent, m.hangingBaseline, m.ideographicBaseline, kerned, plain,
                c.measureText('\\0').width];
      })()
    JS
    expect(got[0..8]).to eq([80.90625, -1, 80.90625, 12, 3, 14, 3, 11.200000000000001, -3])
    expect(got[9..]).to eq([58.09375, 64.03125, 0])
  end

  # The bidirectional algorithm on the canvas's direction: a right-to-left line of Latin text keeps its letters in
  # order and moves its trailing `!` to the left — `Hi!` drawn right-to-left is `!Hi` drawn left-to-right, pixel for
  # pixel, as Chrome draws it.
  it 'puts a line in visual order on its direction' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const draw = (text, dir) => {
          const c = document.createElement('canvas');
          c.width = 120; c.height = 30;
          const g = c.getContext('2d');
          g.font = '16px Arial'; g.direction = dir; g.textAlign = 'left';
          g.fillText(text, 10, 20);
          return Array.from(g.getImageData(0, 0, 120, 30).data).join(',');
        };
        return [draw('Hi!', 'rtl') === draw('!Hi', 'ltr'), draw('Hi!', 'rtl') === draw('Hi!', 'ltr')];
      })()
    JS
    expect(got).to eq([true, false])
  end

  # A glyph drawn at the fraction of a pixel across its pen puts it, not snapped to a whole one: the alpha across a
  # 20px Liberation Mono `l` at x 10, 10.25, 10.5 and 10.75 (row 12, columns 15-17), Chrome's
  # `141,255,48 / 79,255,110 / 16,255,171 / 0,202,235`. So a line drawn in pieces — a bidi line's level runs, the
  # painter's — rasterizes as the line drawn whole.
  it 'draws a glyph at the fraction of a pixel its pen is at' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), { width: 60, height: 30 }).getContext('2d');
        g.font = '20px Liberation Mono';
        return [10, 10.25, 10.5, 10.75].map((x) => {
          g.clearRect(0, 0, 60, 30);
          g.fillText('l', x, 20);
          const d = g.getImageData(15, 12, 3, 1).data;
          return [d[3], d[7], d[11]];
        });
      })()
    JS
    expect(got).to eq([[143, 255, 48], [80, 255, 112], [16, 255, 175], [0, 207, 239]])
  end

  # …and, where the state's `direction` inherits (its default), the canvas element's as it is at each text op: a class,
  # a `dir` attribute, a style sheet added and removed. Chrome: `0 26 0 26 0 26 0`.
  it "takes an inherited direction as the canvas element's is at each text op" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><style>.r { direction: rtl }</style><div id="p"><canvas id="c"></canvas></div>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const c = document.getElementById('c').getContext('2d'), p = document.getElementById('p');
        c.font = '16px Arial';
        const m = () => Math.round(c.measureText('abc').actualBoundingBoxLeft);
        const r = [m()];
        p.className = 'r'; r.push(m());
        p.className = ''; r.push(m());
        p.setAttribute('dir', 'rtl'); r.push(m());
        p.removeAttribute('dir'); r.push(m());
        const sheet = document.createElement('style');
        sheet.textContent = '#p { direction: rtl }';
        document.head.append(sheet); r.push(m());
        sheet.remove(); r.push(m());
        return r;
      })()
    JS
    expect(got).to eq([0, 26, 0, 26, 0, 26, 0])
  end

  # …and as a viewport resize flips an `@media` rule that sets it, which moves nothing in the tree or the sheets.
  it 'takes an inherited direction an `@media` rule flips as the window is resized' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><style>@media (max-width: 500px) { #p { direction: rtl } }</style>
      <div id="p"><canvas id="c"></canvas></div>
      <script>
        const c = document.getElementById('c').getContext('2d');
        c.font = '16px Arial';
        window.measure = () => Math.round(c.measureText('abc').actualBoundingBoxLeft);
      </script>
    HTML
    s.visit '/'
    wide = s.evaluate_script('measure()')
    s.current_window.resize_to(400, 600)
    narrow = s.evaluate_script('measure()')
    s.current_window.resize_to(1024, 768)
    expect([wide, narrow, s.evaluate_script('measure()')]).to eq([0, 26, 0])
  end

  # A face in a collection (`.ttc`, as the Noto CJK faces ship): read at the index fontconfig names, so each family is
  # its own member — 直 differs between the Japanese and the Simplified Chinese one — and a character the line's face
  # lacks falls back to one, not to a `.notdef` box. Chrome: 71.99977 wide, a 28 / 7 font box (22 / 5 for
  # sans-serif, whose primary face is Liberation Sans), 46951 and 50558 of ink.
  it 'sets text in a face of a font collection' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const c = document.createElement('canvas').getContext('2d');
        const metrics = ['24px "Noto Sans CJK JP"', '24px sans-serif'].map((f) => {
          c.font = f;
          const m = c.measureText('日本直');
          return [m.width, m.fontBoundingBoxAscent, m.fontBoundingBoxDescent];
        });
        const ink = (f) => {
          const x = Object.assign(document.createElement('canvas'), {width: 40, height: 40}).getContext('2d');
          x.font = f;
          x.fillText('直', 4, 30);
          return x.getImageData(0, 0, 40, 40).data.filter((_, i) => i % 4 === 3).reduce((a, b) => a + b, 0);
        };
        return [metrics, ink('24px "Noto Sans CJK JP"'), ink('24px "Noto Sans CJK SC"')];
      })()
    JS
    expect(got[0]).to eq([[72, 28, 7], [72, 22, 5]])
    # (…the outlines unhinted, the ink a little off Chrome's; the two members' glyphs apart all the same)
    expect(got[1]).to be_within(2000).of(46_951)
    expect(got[2]).to be_within(2000).of(50_558)
    expect(got[2] - got[1]).to be > 2000
  end

  # Only what can reach the canvas is rasterized: a line half off it draws the pixels the same line draws on a canvas
  # wide enough to hold it — condensed by maxWidth, aligned, and through a shadow that brings off-canvas ink on — and a
  # glyph at 100000px costs the canvas it covers, not the gigabytes its whole mask would.
  it 'draws only the part of a line that reaches the canvas' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const draw = (width, dx) => {
          const c = Object.assign(document.createElement('canvas'), {width, height: 60}).getContext('2d');
          c.font = '30px serif';
          c.fillText('Condensed text', dx - 40, 25, 90);
          c.textAlign = 'center';
          c.shadowColor = 'red';
          c.shadowOffsetX = 120;
          c.fillText('Hg', dx - 100, 55);
          return Array.from(c.getImageData(width - 100, 0, 100, 60).data);
        };
        const big = Object.assign(document.createElement('canvas'), {width: 50, height: 50}).getContext('2d');
        big.font = '100000px serif';
        big.fillText('I', -20000, 50000);
        const ink = big.getImageData(0, 0, 50, 50).data.filter((_, i) => i % 4 === 3).reduce((a, b) => a + b, 0);
        return [draw(100, 0).join() === draw(300, 200).join(), draw(100, 0).some((v) => v > 0), ink];
      })()
    JS
    expect(got[0..1]).to eq([true, true])
    expect(got[2]).to eq(50 * 50 * 255)                                   # inside the stem of the I
  end

  # A blurred shadow reaches past the ink by the blur: a glyph whose ink ends 3px left of the canvas still blurs its
  # shadow onto it. Chrome: 6275 of alpha in the first ten columns (the blur here three box passes, a little off it).
  it 'blurs the shadow of ink just off the canvas onto it' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), {width: 100, height: 60}).getContext('2d');
        g.font = '40px sans-serif';
        g.shadowColor = 'red';
        g.shadowBlur = 20;
        g.fillText('I', -g.measureText('I').actualBoundingBoxRight - 3, 45);
        return g.getImageData(0, 0, 10, 60).data.filter((_, i) => i % 4 === 3).reduce((a, b) => a + b, 0);
      })()
    JS
    expect(got).to be_within(600).of(6275)
  end

  # A line is drawn under the whole of the context's matrix — turned, mirrored, stretched along one axis, flattened to
  # nothing — its alignment, its `maxWidth`, its spacing and its shadow with it: an "L"'s stem and foot where Chrome 159 and
  # Firefox 161 have them.
  it 'draws a line under the matrix of its context' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = Object.assign(document.createElement('canvas'), {width: 400, height: 300}).getContext('2d');
        g.font = '60px "Liberation Sans"';
        g.textBaseline = 'top';
        const at = (m, draw) => { g.setTransform(...m); draw(); };
        at([0, 1, -1, 0, 140, 10], () => g.fillText('L', 0, 0));
        at([-1, 0, 0, 1, 210, 10], () => g.fillText('L', 0, 0));
        at([1, 0, 0, -1, 230, 70], () => g.fillText('L', 0, 0));
        at([2, 0, 0, 1, 300, 10], () => g.fillText('L', 0, 0));
        at([0, 1, -1, 0, 80, 100], () => { g.textAlign = 'center'; g.fillText('L', 30, 0, 20); g.textAlign = 'start'; });
        at([0, 1, -1, 0, 180, 100], () => { g.shadowColor = '#f00'; g.shadowOffsetX = 40; g.fillText('L', 0, 0); g.shadowColor = 'transparent'; });
        at([0, 1, -1, 0, 300, 100], () => { g.fillStyle = '#00f'; g.letterSpacing = '10px'; g.fillText('LL', 0, 0); });
        at([1, 1, 2, 2, 300, 200], () => g.fillText('L', 0, 0));
        const px = (x, y) => Array.from(g.getImageData(x, y, 1, 1).data).join();
        return [[110, 17], [202, 40], [237, 40], [315, 40], [350, 55], [55, 124], [150, 107], [190, 107], [280, 107], [280, 151], [125, 30], [60, 60], [320, 220]].map((at) => px(...at));
      })()
    JS
    black, red, blue, blank = '0,0,0,255', '255,0,0,255', '0,0,255,255', '0,0,0,0'
    expect(got).to eq([black, black, black, black, black, black, black, red, blue, blue, blank, blank, blank])
  end
end
