# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# A `<canvas>` that gave the control of its bitmap to an OffscreenCanvas (HTML §4.12.5 `transferControlToOffscreen()`), which
# shows what that one draws — on the page, in another window or in a worker — from the rendering update after it. The figures
# are Chrome 159's and Firefox 162's, but where a note says otherwise.
RSpec.describe 'HTMLCanvasElement.transferControlToOffscreen()' do
  helpers = <<~JS
    const made = (attributes = {}) => {
      const canvas = Object.assign(document.createElement('canvas'), {width: 20, height: 10}, attributes);
      document.body.append(canvas);
      return canvas;
    };
    const pixel = (canvas) => {
      const context = Object.assign(document.createElement('canvas'), {width: 50, height: 50}).getContext('2d');
      context.drawImage(canvas, 0, 0);
      return [...context.getImageData(5, 5, 1, 1).data].join(' ');
    };
    const paint = (offscreen, colour) => {
      const context = offscreen.getContext('2d');
      context.fillStyle = colour;
      context.fillRect(0, 0, 99, 99);
    };
    const thrown = (run) => { try { return run(); } catch (e) { return e.name; } };
    const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    // A worker of `source`, and a message to it answered.
    const worker = (source) => new Worker(URL.createObjectURL(new Blob([source])));
    const ask = (to, message, transfer = []) => new Promise((resolve) => {
      to.onmessage = (e) => resolve(e.data);
      to.postMessage(message, transfer);
    });
    const painter = `
      let canvas;
      onmessage = (e) => {
        if (e.data.canvas) canvas = e.data.canvas;
        if (e.data.width) canvas.width = e.data.width;
        if (e.data.colour) {
          const context = canvas.getContext('2d');
          context.fillStyle = e.data.colour;
          context.fillRect(0, 0, 99, 99);
        }
        postMessage([canvas.width, canvas.height]);
      };
    `;
  JS

  page = ->(body) { %(<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0 } canvas { display: block }</style><body>#{body}<script>#{helpers}</script>) }

  define_method(:visited) do |body = ''|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page.(body)]] })
    session.visit '/'
    session
  end

  # What the async `script` returns.
  def run(session, script)
    session.evaluate_async_script("const done = arguments[0]; (async () => { #{script} })().then(done, (e) => done(String(e)));")
  end

  it 'takes a canvas with no context, once' do
    got = run(visited, <<~JS)
      const canvas = made(), offscreen = canvas.transferControlToOffscreen();
      const drawn = made();
      drawn.getContext('2d');
      const refused = [
        () => canvas.transferControlToOffscreen(),
        () => canvas.getContext('2d'),
        () => canvas.getContext('webgl'),
        () => canvas.getContext('experimental-webgl'),
        () => { canvas.width = 20; },
        () => { canvas.height = 99; },
        () => drawn.transferControlToOffscreen(),
        () => structuredClone(offscreen)
      ].map(thrown);
      return [offscreen instanceof OffscreenCanvas, offscreen.width, offscreen.height, canvas.width, canvas.height, pixel(canvas), refused,
        canvas.cloneNode().getContext('2d') !== null];
    JS
    expect(got).to eq([true, 20, 10, 20, 10, '0 0 0 0', ['InvalidStateError'] * 7 + ['DataCloneError'], true])
  end

  # (…Firefox shows it as it is drawn, HTML and Chrome as the rendering is updated)
  it 'shows what is drawn from the next rendering update on' do
    got = run(visited, <<~JS)
      const canvas = made(), offscreen = canvas.transferControlToOffscreen(), seen = [];
      paint(offscreen, 'red');
      seen.push(pixel(canvas));
      await wait(50);
      seen.push(pixel(canvas));
      requestAnimationFrame(() => paint(offscreen, 'blue'));
      await wait(50);
      seen.push(pixel(canvas));
      offscreen.getContext('2d').clearRect(0, 0, 20, 10);
      await wait(50);
      seen.push(pixel(canvas));
      paint(offscreen, 'lime');
      await wait(50);
      const image = new Image();
      image.src = canvas.toDataURL();
      await image.decode();
      seen.push(pixel(image));
      offscreen.transferToImageBitmap();
      await wait(50);
      seen.push(pixel(canvas));
      return seen;
    JS
    expect(got).to eq(['0 0 0 0', '255 0 0 255', '0 0 255 255', '0 0 0 0', '0 255 0 255', '0 0 0 0'])
  end

  # (…its `width` and `height` with it: both engines, where the text has the natural size alone go by the bitmap's)
  it 'takes the size of what it shows' do
    got = run(visited, <<~JS)
      const canvas = made(), offscreen = canvas.transferControlToOffscreen();
      const size = () => [canvas.width, canvas.getAttribute('width'), canvas.offsetWidth];
      offscreen.width = 30;
      await wait(50);
      const sizes = [size()];
      paint(offscreen, 'red');
      sizes.push(size());
      await wait(50);
      sizes.push(size());
      const other = made(), renderer = other.transferControlToOffscreen().getContext('bitmaprenderer'), source = new OffscreenCanvas(35, 12);
      paint(source, 'red');
      renderer.transferFromImageBitmap(source.transferToImageBitmap());
      await wait(50);
      return [sizes, other.width, other.offsetWidth, other.offsetHeight, pixel(other)];
    JS
    expect(got).to eq([[[20, '20', 20], [20, '20', 20], [30, '30', 30]], 35, 35, 12, '255 0 0 255'])
  end

  # (…Firefox gives neither: HTML's "inherited direction", Chrome's too)
  it 'gives the OffscreenCanvas the directionality it had' do
    got = run(visited, <<~JS)
      const canvas = made({dir: 'rtl'}), context = canvas.transferControlToOffscreen().getContext('2d');
      canvas.dir = 'ltr';
      return [context.direction, context.measureText('abc').actualBoundingBoxLeft > 3];
    JS
    expect(got).to eq(['inherit', true])
  end

  it 'is tainted by what is drawn', :app_answers_every_host do
    dot     = File.binread(File.expand_path('wpt/images/green-1x1.png', __dir__))
    session = simulated_session(->(env) { env['PATH_INFO'] == '/dot.png' ? [200, {'content-type' => 'image/png'}, [dot]] : [200, {'content-type' => 'text/html'}, [page.('')]] })
    session.visit '/'
    got = run(session, <<~JS)
      const canvas = made(), context = canvas.transferControlToOffscreen().getContext('2d'), image = new Image();
      image.src = 'http://other.test/dot.png';
      await image.decode();
      context.drawImage(image, 0, 0);
      await wait(50);
      return [() => canvas.toDataURL(), () => pixel(canvas)].map(thrown);
    JS
    expect(got).to eq(%w[SecurityError SecurityError])
  end

  it 'shows what a worker draws, its size with it' do
    got = run(visited, <<~JS)
      const canvas = made({dir: 'rtl'}), offscreen = canvas.transferControlToOffscreen(), to = worker(painter);
      const first = await ask(to, {canvas: offscreen, colour: 'red'}, [offscreen]);
      const seen = [first, offscreen.width, thrown(() => offscreen.getContext('2d'))];
      await wait(100);
      seen.push(pixel(canvas));
      await ask(to, {width: 30, colour: 'lime'});
      await wait(100);
      seen.push(pixel(canvas), canvas.width, canvas.offsetWidth);
      to.terminate();
      await wait(50);
      seen.push(pixel(canvas));
      return seen;
    JS
    expect(got).to eq([[20, 10], 0, 'InvalidStateError', '255 0 0 255', '0 255 0 255', 30, 30, '0 255 0 255'])
  end

  it 'shows each frame a worker animates' do
    got = run(visited, <<~JS)
      const canvas = made(), offscreen = canvas.transferControlToOffscreen();
      const to = worker(`onmessage = ({data}) => {
        const context = data.getContext('2d'), colours = ['red', 'lime', 'blue'];
        const frame = () => {
          context.fillStyle = colours.shift();
          context.fillRect(0, 0, 20, 10);
          if (colours.length) setTimeout(() => requestAnimationFrame(frame), 200);
        };
        requestAnimationFrame(frame);
      }`);
      to.postMessage(offscreen, [offscreen]);
      const seen = [];
      for (let i = 0; i < 40; i++) {
        await wait(25);
        const now = pixel(canvas);
        if (now !== seen.at(-1)) seen.push(now);
      }
      return seen.filter((pixel) => pixel !== '0 0 0 0');
    JS
    expect(got).to eq(['255 0 0 255', '0 255 0 255', '0 0 255 255'])
  end

  # (…Firefox shows nothing of one moved again: HTML and Chrome keep the canvas it is for)
  it 'keeps the canvas through each transfer' do
    got = run(visited('<iframe></iframe>'), <<~JS)
      const seen = [];
      const cloned = made(), first = cloned.transferControlToOffscreen();
      paint(structuredClone(first, {transfer: [first]}), 'red');
      const back = made(), second = back.transferControlToOffscreen();
      paint(await ask(worker('onmessage = (e) => postMessage(e.data, [e.data])'), second, [second]), 'red');
      const framed = made(), third = framed.transferControlToOffscreen(), frame = document.querySelector('iframe').contentWindow;
      paint(await new Promise((resolve) => {
        frame.onmessage = (e) => resolve(e.data);
        frame.postMessage(third, '*', [third]);
      }), 'red');
      await wait(100);
      return [cloned, back, framed].map(pixel);
    JS
    expect(got).to eq(['255 0 0 255'] * 3)
  end

  it 'is painted' do
    session = visited
    run(session, <<~JS)
      paint(made().transferControlToOffscreen(), 'red');
      const offscreen = made().transferControlToOffscreen();
      await ask(worker(painter), {canvas: offscreen, colour: 'blue'}, [offscreen]);
    JS
    raster = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    expect([raster[5, 5].first(3), raster[5, 15].first(3)]).to eq([[255, 0, 0], [0, 0, 255]])
  end
end
