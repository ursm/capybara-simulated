# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# A 2D context's `filter` (HTML §4.12.5.1.20: ext/csim_native/src/canvas_filter.rs), which the driver kept as text and drew
# without. Every figure is Chrome 159's and Firefox 162's, to within a unit a channel (they round apart), but where a comment
# gives them apart.
RSpec.describe 'the filter of a canvas context' do
  before do
    @session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8>
        <svg width=0 height=0>
          <filter id=invert><feColorMatrix values="-1 0 0 0 1 0 -1 0 0 1 0 0 -1 0 1 0 0 0 1 0" color-interpolation-filters=sRGB /></filter>
          <filter id=half x=0 y=0 width=.5 height=1><feFlood flood-color=blue /></filter>
          <filter id=right x=-1 y=-1 width=3 height=3><feOffset dx=30 /></filter>
          <filter id=near x=0 y=0 width=1 height=1><feOffset dx=30 /></filter>
          <filter id=soft x=-1 y=-1 width=3 height=3><feGaussianBlur stdDeviation=6 color-interpolation-filters=sRGB /></filter>
        </svg>
        <div id=hidden style="display: none"></div><div id=host></div>
      HTML
    })
    @session.visit '/'
  end

  # What `script` leaves of `context`, a 40x40 canvas's with a red fill, at each point.
  def drawn(script, *points, place: 'document.body.append(canvas)')
    @session.evaluate_script(<<~JS)
      (() => {
        const canvas = Object.assign(document.createElement('canvas'), {width: 40, height: 40});
        #{place};
        const context = canvas.getContext('2d'), square = () => context.fillRect(10, 10, 20, 20);
        context.fillStyle = 'red';
        #{script};
        return #{points.inspect}.map(([x, y]) => [...context.getImageData(x, y, 1, 1).data]);
      })()
    JS
  end

  def near(*pixels) = pixels.map {|pixel| pixel.map {|v| a_value_within(1).of(v) } }

  red    = [255, 0, 0, 255]
  blue   = [0, 0, 255, 255]
  cyan   = [0, 255, 255, 255]
  nought = [0, 0, 0, 0]

  {
    'invert(1)'                                         => [cyan, nought],
    'opacity(.5)'                                       => [[255, 0, 0, 127], nought],
    'grayscale(1)'                                      => [[54, 54, 54, 255], nought],
    'blur(3px)'                                         => [red, [255, 0, 0, 13]],
    'drop-shadow(5px 5px 0 blue)'                       => [red, blue],
    'invert(1) drop-shadow(5px 5px 0 blue) opacity(.5)' => [[0, 255, 255, 127], [0, 0, 255, 127]],
    'url(#invert)'                                      => [cyan, nought]
  }.each do |filter, pixels|
    it "draws a shape through #{filter}" do
      expect(drawn("context.filter = '#{filter}'; square()", [20, 20], [32, 32])).to match(near(*pixels))
    end
  end

  it 'draws strokes, images, gradients and text through it' do
    expect(drawn("context.filter = 'invert(1)'; context.strokeStyle = 'red'; context.lineWidth = 10; context.strokeRect(10, 10, 20, 20)", [10, 20], [20, 20])).to match(near(cyan, nought))
    expect(drawn(<<~JS, [20, 20], [5, 5])).to match(near(cyan, nought))
      const image = new OffscreenCanvas(10, 10), other = image.getContext('2d');
      other.fillStyle = 'red'; other.fillRect(0, 0, 10, 10);
      context.filter = 'invert(1)'; context.drawImage(image, 10, 10, 20, 20)
    JS
    expect(drawn(<<~JS, [12, 20], [28, 20])).to match(near([32, 255, 223, 255], [236, 255, 18, 255]))
      const gradient = context.createLinearGradient(10, 0, 30, 0);
      gradient.addColorStop(0, 'red'); gradient.addColorStop(1, 'blue');
      context.fillStyle = gradient; context.filter = 'invert(1)'; square()
    JS
    expect(drawn("context.font = '60px sans-serif'; context.filter = 'invert(1)'; context.fillText('█', 0, 40)", [20, 20])).to match(near(cyan))
  end

  it 'leaves clearRect and putImageData alone' do
    expect(drawn("square(); context.filter = 'blur(3px)'; context.clearRect(0, 0, 20, 40)", [19, 20], [21, 20])).to eq([nought, red])
    expect(drawn("square(); const data = context.getImageData(10, 10, 5, 5); context.filter = 'invert(1)'; context.putImageData(data, 0, 0)", [2, 2])).to eq([red])
  end

  it 'measures it in pixels of the canvas, whatever the transform' do
    expect(drawn("context.scale(2, 2); context.filter = 'drop-shadow(4px 4px 0 blue)'; context.fillRect(5, 5, 10, 10)", [20, 20], [32, 32], [36, 36])).to eq([red, blue, nought])
  end

  it 'takes an em of the font the context has as it is set' do
    set = "context.filter = 'drop-shadow(.5em .5em 0 blue)'"
    expect(drawn("context.font = '24px serif'; #{set}; square()", [32, 32], [38, 38])).to eq([blue, blue])
    expect(drawn("#{set}; context.font = '24px serif'; square()", [32, 32], [38, 38])).to eq([blue, nought])
  end

  it 'comes after globalAlpha, and before the shadow, the clip and the operator' do
    expect(drawn("context.globalAlpha = .5; context.filter = 'drop-shadow(5px 5px 0 blue)'; square()", [20, 20], [32, 32])).to match(near([170, 0, 85, 192], [0, 0, 255, 128]))
    expect(drawn("context.shadowColor = 'blue'; context.shadowOffsetX = context.shadowOffsetY = 15; context.filter = 'blur(3px)'; square()", [20, 20], [38, 38], [31, 31])).to match(near(red, [0, 0, 255, 247], [28, 0, 227, 247]))
    expect(drawn("context.rect(0, 0, 30, 40); context.clip(); context.filter = 'drop-shadow(5px 5px 0 blue)'; square()", [28, 32], [32, 32])).to eq([blue, nought])
    expect(drawn("context.fillRect(0, 0, 40, 40); context.globalCompositeOperation = 'copy'; context.filter = 'invert(1)'; square()", [20, 20], [5, 5])).to match(near(cyan, nought))
    expect(drawn("context.fillStyle = 'yellow'; context.fillRect(0, 0, 40, 40); context.fillStyle = 'red'; context.globalCompositeOperation = 'multiply'; context.filter = 'invert(1)'; square()", [20, 20], [5, 5])).to match(near([0, 255, 0, 255], [255, 255, 0, 255]))
  end

  # (Chrome and the text, of "an infinite transparent black bitmap"; Firefox draws nothing here.)
  it 'draws what a shape off the canvas has on it' do
    expect(drawn("context.filter = 'drop-shadow(300px 0 0 blue)'; context.fillRect(-290, 10, 10, 20)", [12, 20], [25, 20])).to eq([blue, nought])
  end

  # (…text too, whose glyphs are made as far as they show: Chrome and Firefox)
  it 'blurs the ink just off the canvas onto it' do
    expect(drawn("context.filter = 'blur(6px)'; context.fillRect(-12, 0, 10, 40)", [0, 20])).to match([[255, 0, 0, a_value_between(60, 110)]])
    expect(drawn(<<~JS, [0, 20])).to match([[255, 0, 0, a_value_between(60, 110)]])
      context.font = '40px sans-serif'; context.filter = 'blur(6px)';
      context.fillText('█', -2 - context.measureText('█').width, 30)
    JS
  end

  # (…as far off it as the region of the filter reaches: here a canvas each way)
  it 'brings the ink off the canvas onto it through a <filter>' do
    expect(drawn("context.filter = 'url(#right)'; context.fillRect(-30, 10, 20, 20)", [15, 20], [35, 20])).to eq([red, nought])
    expect(drawn("context.filter = 'url(#right) blur(6px)'; context.fillRect(-42, 0, 10, 40)", [0, 20])).to match([[255, 0, 0, a_value_between(60, 110)]])
    expect(drawn("context.filter = 'url(#soft)'; context.fillRect(-12, 0, 10, 40)", [0, 20])).to match([[255, 0, 0, a_value_between(60, 110)]])
    expect(drawn(<<~JS, [15, 20])).to eq([red])
      context.font = '40px sans-serif'; context.filter = 'url(#right)';
      context.fillText('█', -2 - context.measureText('█').width, 30)
    JS
    # (…and none from outside it, Filter Effects 1 §9.4: "a hard clip clipping rectangle on the filter primitive's input image(s)".
    # Firefox; Chrome brings that too)
    expect(drawn("context.filter = 'url(#near)'; context.fillRect(-30, 10, 20, 20)", [15, 20])).to eq([nought])
  end

  it 'takes the region of a <filter> of the whole canvas' do
    expect(drawn("context.filter = 'url(#half)'; square()", [5, 5], [15, 35], [25, 25])).to match(near(blue, blue, nought))
  end

  it 'finds a <filter> of the document from a canvas out of the tree or not shown, and not from a shadow tree' do
    draw = "context.filter = 'url(#invert)'; square()"
    expect(drawn(draw, [20, 20], place: '')).to match(near(cyan))
    expect(drawn(draw, [20, 20], place: 'hidden.append(canvas)')).to match(near(cyan))
    expect(drawn(draw, [20, 20], place: "host.attachShadow({mode: 'open'}).append(canvas)")).to eq([red])
  end

  it 'draws through a <filter> as it is when drawing' do
    expect(drawn(<<~JS, [20, 20])).to match(near([0, 255, 0, 255]))
      context.filter = 'url(#invert)';
      document.querySelector('#invert feColorMatrix').setAttribute('values', '0 0 0 0 0 0 0 0 0 1 0 0 0 0 0 0 0 0 1 0');
      square()
    JS
  end

  it 'is of an OffscreenCanvas too, and goes with the state' do
    expect(@session.evaluate_script(<<~JS)).to match(near(red, cyan))
      (() => {
        const context = new OffscreenCanvas(20, 20).getContext('2d');
        context.fillStyle = 'red';
        context.save(); context.filter = 'invert(1)'; context.fillRect(10, 0, 10, 20); context.restore();
        context.fillRect(0, 0, 10, 20);
        return [5, 15].map(x => [...context.getImageData(x, 5, 1, 1).data]);
      })()
    JS
  end

  # (…but `var(--x)`, which Firefox takes)
  it 'reads back as it was set, and ignores what is no list of filters' do
    values = ['invert(1)', '  blur( 2px )  ', 'BLUR(2px)', 'url("#a")', 'blur(-1px)', 'blur(2px) bogus', 'invert(1) none', 'inherit', '', 'var(--x)']
    expect(@session.evaluate_script(<<~JS)).to eq(values.first(4) + ['sepia(1)'] * 6)
      (() => {
        const context = document.createElement('canvas').getContext('2d');
        return #{values.inspect}.map(value => { context.filter = 'sepia(1)'; context.filter = value; return context.filter; });
      })()
    JS
  end

  it 'draws through a <filter> of no primitives as with none' do
    expect(drawn("document.querySelector('#half').replaceChildren(); context.filter = 'url(#half)'; square()", [20, 20], [5, 5])).to eq([red, nought])
    expect(drawn("document.querySelector('#half').innerHTML = '<feBogus/>'; context.filter = 'url(#half)'; square()", [20, 20], [5, 5])).to eq([red, nought])
  end

  # (Firefox draws nothing of an element a <feImage> names, and so has nothing to taint it with.)
  it 'taints the canvas with what a <feImage> draws of another origin', :app_answers_every_host do
    dot     = File.binread(File.expand_path('wpt/images/green-1x1.png', __dir__))
    session = simulated_session(->(env) {
      next [200, {'content-type' => 'image/png'}, [dot]] if env['PATH_INFO'] == '/dot.png'

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8>
        <svg width=20 height=20>
          <image id=other href="http://other.test/dot.png" width=10 height=10 />
          <filter id=theirs><feImage href="http://other.test/dot.png" /></filter>
          <filter id=element><feImage href="#other" /></filter>
          <filter id=ours><feImage href="/dot.png" /></filter>
          <filter id=unused><feImage href="http://other.test/dot.png" result=dot /><feFlood flood-color=red /></filter>
          <filter id=merged><feImage href="http://other.test/dot.png" result=dot /><feFlood /><feMerge><feMergeNode/><feMergeNode in=dot /></feMerge></filter>
        </svg>
      HTML
    })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq(%w[SecurityError SecurityError read read SecurityError])
      ['theirs', 'element', 'ours', 'unused', 'merged'].map(id => {
        const context = document.createElement('canvas').getContext('2d');
        context.filter = `url(#${id})`;
        context.fillRect(0, 0, 40, 40);
        try { context.getImageData(5, 5, 1, 1); return 'read'; } catch (error) { return error.name; }
      })
    JS
  end

  # …and with a colour of `currentcolor`, which a visited link has one of its own of (Chrome 159 and Firefox 162).
  it 'taints the canvas with what a filter draws in currentcolor' do
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8>
      <svg width=20 height=20>
        <filter id=flood><feFlood flood-color="color-mix(in srgb, currentColor 99%, transparent)" /></filter>
        <filter id=shadow><feDropShadow flood-color=currentColor /></filter>
        <filter id=light><feDiffuseLighting lighting-color=currentColor><feDistantLight /></feDiffuseLighting></filter>
        <filter id=red><feFlood flood-color=red /></filter>
        <filter id=unused><feFlood flood-color=currentColor result=it /><feFlood flood-color=red /></filter>
        <filter id=hidden><feFlood flood-color=red /><feFlood flood-color=currentColor style="display: none" /></filter>
      </svg>
    HTML
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq(%w[SecurityError SecurityError SecurityError read read read])
      ['flood', 'shadow', 'light', 'red', 'unused', 'hidden'].map(id => {
        const context = document.createElement('canvas').getContext('2d');
        context.filter = `url(#${id})`;
        context.fillRect(0, 0, 40, 40);
        try { context.getImageData(5, 5, 1, 1); return 'read'; } catch (error) { return error.name; }
      })
    JS
  end

  # Filter Effects 1 §15.1 taints with a <feImage> that "fetches a resource with the fetching mode No-CORS", whatever came of
  # the fetch: a failed one of another origin taints in both engines (a refused connection in Chrome alone), and so does one with
  # a `crossorigin`, which the text leaves out. One of the page's own origin doesn't.
  it 'taints the canvas with a <feImage> of another origin that failed, or was fetched with CORS', :app_answers_every_host do
    dot     = File.binread(File.expand_path('wpt/images/green-1x1.png', __dir__))
    session = simulated_session(->(env) {
      case env['PATH_INFO']
      when '/dot.png'  then next [200, {'content-type' => 'image/png', 'access-control-allow-origin' => '*'}, [dot]]
      when '/none.png' then next [404, {'content-type' => 'text/plain'}, ['']]
      end
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8>
        <svg width=20 height=20>
          <filter id=missing><feImage href="http://other.test/none.png" /></filter>
          <filter id=cors><feImage href="http://other.test/dot.png" crossorigin /></filter>
          <filter id=ours><feImage href="/none.png" /></filter>
          <filter id=corrupt><feImage href="data:image/png,x" /></filter>
        </svg>
      HTML
    })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq(%w[SecurityError SecurityError read read])
      ['missing', 'cors', 'ours', 'corrupt'].map(id => {
        const context = document.createElement('canvas').getContext('2d');
        context.filter = `url(#${id})`;
        context.fillRect(0, 0, 40, 40);
        try { context.getImageData(5, 5, 1, 1); return 'read'; } catch (error) { return error.name; }
      })
    JS
  end
end
