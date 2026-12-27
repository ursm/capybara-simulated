# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# ImageBitmapRenderingContext (HTML §4.12.5.2.2, a canvas's `bitmaprenderer` context: js/src/canvas.js `BitmapRenderer`), whose
# canvas shows the ImageBitmap a script transfers to it. The driver had none, `getContext('bitmaprenderer')` null. Every
# answer is Chrome 159's and Firefox 162's, but where a comment gives them apart.
RSpec.describe 'ImageBitmapRenderingContext' do
  def run(script, body = '<canvas id=a width=60 height=40></canvas><canvas id=b width=60 height=40></canvas>')
    @session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}canvas{display:block;background:#fe0}</style>#{body}"]]
    })
    @session.visit '/'
    @session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      // (…red, and half of it `alpha` of that, over a blue right half's lower half)
      const made = (alpha = 1) => {
        const canvas = new OffscreenCanvas(20, 10), context = canvas.getContext('2d');
        context.fillStyle = `rgba(255, 0, 0, ${alpha})`;
        context.fillRect(0, 0, 10, 10);
        context.fillStyle = 'blue';
        context.fillRect(10, 5, 10, 5);
        return canvas.transferToImageBitmap();
      };
      const read = source => {
        const context = Object.assign(document.createElement('canvas'), {width: 60, height: 40}).getContext('2d');
        context.drawImage(source, 0, 0);
        return [[3, 3], [15, 7], [15, 2]].map(at => context.getImageData(...at, 1, 1).data.join()).join(' ');
      };
      const caught = task => { try { return String(task()); } catch (error) { return error.name; } };
      const size = async url => { const image = new Image(); image.src = url; await image.decode(); return [image.naturalWidth, image.naturalHeight]; };
      (async () => { #{script} })().then(done, error => done(String(error)));
    JS
  end

  drawn = '255,0,0,255 0,0,255,255 0,0,0,0'
  blank = '0,0,0,0 0,0,0,0 0,0,0,0'

  it 'is the one context of its canvas' do
    expect(run(<<~JS)).to eq(['[object ImageBitmapRenderingContext]', true, true, nil, nil, 'TypeError', '[object ImageBitmapRenderingContext]', nil])
      const context = a.getContext('bitmaprenderer'), offscreen = new OffscreenCanvas(5, 5);
      b.getContext('2d');
      return [
        String(context), context.canvas === a, a.getContext('bitmaprenderer', 5) === context, a.getContext('2d'), b.getContext('bitmaprenderer'),
        caught(() => new ImageBitmapRenderingContext()), String(offscreen.getContext('bitmaprenderer')), offscreen.getContext('2d')
      ];
    JS
  end

  # (…the canvas's `width` is not the bitmap's — HTML's and Chrome's, where Firefox sets it — and it is laid out as large as
  # the bitmap: "The natural dimensions of the canvas element … are equal to the dimensions of the element's bitmap", as Firefox
  # has it, where Chrome goes by its `width` and `height`)
  it 'shows the bitmap it takes, and transparent black again without one' do
    expect(run(<<~JS)).to eq([blank, [60, 40], [0, 0], drawn, [60, 40], [20, 10], [20, 10], drawn, [20, 10], blank, [50, 40], [50, 40]])
      const context = a.getContext('bitmaprenderer'), bitmap = made(), found = [read(a), await size(a.toDataURL())];
      context.transferFromImageBitmap(bitmap);
      found.push([bitmap.width, bitmap.height], read(a), [a.width, a.height], [a.offsetWidth, a.offsetHeight], await size(a.toDataURL()));
      a.width = 50;
      found.push(read(a), [a.offsetWidth, a.offsetHeight]);
      context.transferFromImageBitmap(null);
      found.push(read(a), [a.offsetWidth, a.offsetHeight], await size(a.toDataURL()));
      return found;
    JS
  end

  it 'refuses a bitmap that is detached, and what is none' do
    expect(run(<<~JS)).to eq(['undefined', 'InvalidStateError', 'TypeError', 'TypeError', 'undefined', drawn])
      const context = a.getContext('bitmaprenderer'), other = b.getContext('bitmaprenderer'), bitmap = made();
      return [
        caught(() => context.transferFromImageBitmap(bitmap)), caught(() => other.transferFromImageBitmap(bitmap)),
        caught(() => context.transferFromImageBitmap()), caught(() => context.transferFromImageBitmap({})),
        caught(() => other.transferFromImageBitmap(undefined)), read(a)
      ];
    JS
  end

  it "gives an OffscreenCanvas's bitmap away, for one as large" do
    expect(run(<<~JS)).to eq([[30, 20], [20, 10], drawn, [20, 10], blank])
      const canvas = new OffscreenCanvas(30, 20);
      canvas.getContext('bitmaprenderer').transferFromImageBitmap(made());
      const found = [[canvas.width, canvas.height]];
      for (let turn = 0; turn < 2; turn++) {
        const bitmap = canvas.transferToImageBitmap();
        found.push([bitmap.width, bitmap.height], read(bitmap));
      }
      return found;
    JS
  end

  # "When an ImageBitmapRenderingContext object has its alpha flag set to false, the contents of the canvas element … are obtained
  # by compositing the context's output bitmap onto an opaque black bitmap" — on the page: Chrome's, where Firefox ignores it.
  # Neither gives it to a script that reads the canvas.
  it 'is painted, over black without its alpha' do
    expect(run(<<~JS)).to eq(['255,0,0,128 0,0,255,255 0,0,0,0'])
      a.getContext('bitmaprenderer').transferFromImageBitmap(made());
      b.getContext('bitmaprenderer', {alpha: false}).transferFromImageBitmap(made(0.5));
      return [read(b)];
    JS
    image = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      @session.driver.save_screenshot(path)
      Raster.read(path)
    }
    expect([[3, 3], [15, 7], [15, 2], [3, 13], [15, 17], [15, 12]].map {|x, y| image[x, y].first(3) }).to eq(
      [[255, 0, 0], [0, 0, 255], [255, 238, 0], [128, 0, 0], [0, 0, 255], [0, 0, 0]]
    )
  end
end
