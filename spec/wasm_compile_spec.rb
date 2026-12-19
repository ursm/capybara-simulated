require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# WebAssembly's asynchronous API settles in a queued task (the WebAssembly JS API's "asynchronously compile"): V8
# compiles on the calling thread (`--no-wasm-async-compilation`, v8_runtime.rb) — its asynchronous compilation
# finishes on platform tasks of its own that this driver's event loop never runs, so a page awaiting its module waited
# for good — and hands the promise's resolution to wasm.rs, which queues it as a task.
RSpec.describe 'WebAssembly compilation' do
  it 'settles compile and instantiate' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><p>x']] })
    s.visit '/'
    s.execute_script(<<~JS)
      window.got = [];
      const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
      WebAssembly.compile(bytes)
        .then((m) => { got.push('compile ' + (m instanceof WebAssembly.Module)); return WebAssembly.compile(bytes); })
        .then(() => got.push('again'))
        .then(() => WebAssembly.instantiate(bytes))
        .then(({ instance }) => got.push('instantiate ' + (instance instanceof WebAssembly.Instance)), (e) => got.push('error ' + e));
    JS
    poll_until { s.evaluate_script('got.length') == 3 }

    expect(s.evaluate_script('got')).to eq(['compile true', 'again', 'instantiate true'])
  end

  # (…after the task that asked: its microtasks first — Chrome: micro, then the compile)
  it 'settles a compile after the microtasks of the task that started it' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><p>x']] })
    s.visit '/'
    s.execute_script(<<~JS)
      window.order = [];
      const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
      WebAssembly.compile(bytes).then(() => order.push('compile'));
      WebAssembly.instantiate(bytes).then(() => order.push('instantiate'));
      Promise.resolve().then(() => order.push('micro'));
    JS
    poll_until { s.evaluate_script('order.length') == 3 }

    expect(s.evaluate_script('order')).to eq(%w[micro compile instantiate])
  end

  # A worker's are the engine's own too: the bytes taken as it is asked — a write to them after it changes nothing — and
  # settled in a task, after the microtasks.
  it "settles a worker's, of the bytes it was handed" do
    worker = <<~JS
      const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
      const order = [WebAssembly.instantiate.length];
      const compiled = WebAssembly.compile(bytes).then((m) => order.push('compile ' + (m instanceof WebAssembly.Module)), (e) => order.push(String(e)));
      bytes.fill(0);
      Promise.resolve().then(() => order.push('micro')).then(() => order.push('micro'));
      compiled.then(() => postMessage(order));
    JS
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [worker]] if env['PATH_INFO'] == '/w.js'
      [200, {'content-type' => 'text/html'}, ['<!doctype html><p>x<script>new Worker("/w.js").onmessage = (e) => { window.got = e.data; };</script>']]
    })
    s.visit '/'
    poll_until { s.evaluate_script('!!window.got') }

    expect(s.evaluate_script('got')).to eq([1, 'micro', 'micro', 'compile true'])
  end

  # The WebAssembly Web API's, in a window and in a worker: Chrome 159 and Firefox 162 agree on every outcome but the last,
  # a body whose stream errors, whose reason the specification gives (Chrome a TypeError, Firefox an AbortError).
  describe 'of a response' do
    # (…a module exporting `f`, which returns 42)
    module_bytes = [
      0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 127, 3, 2, 1, 0, 7, 5, 1, 1, 102, 0, 0, 10, 6, 1, 4, 0, 65, 42, 11
    ]
    script = <<~JS
      const type = (contentType) => ({ headers: { 'content-type': contentType } });
      const run = (source) => WebAssembly.instantiateStreaming(source).then(({ module, instance }) => [module instanceof WebAssembly.Module, instance.exports.f()].join(' '), (e) => e.name);
      const outcomes = async () => {
        const used = await fetch('/m.wasm');
        await used.arrayBuffer();
        const answers = [
          run(fetch('/m.wasm')), WebAssembly.compileStreaming(await fetch('/m.wasm')).then(String),
          run(fetch('/parameter')), run(fetch('/text')), run(fetch('/missing')), run(fetch('/cut')), run(used), run({}),
          run(Promise.reject(new RangeError('x'))),
          run(new Response(new ReadableStream({ start(c) { c.error(new RangeError('x')); } }), type('application/wasm')))
        ];
        return [WebAssembly.compileStreaming.length, ...await Promise.all(answers)];
      };
    JS
    app = lambda {|env|
      bytes = module_bytes.pack('C*')

      case env['PATH_INFO']
      when '/'
        [200, {'content-type' => 'text/html'}, ["<!doctype html><script>#{script} outcomes().then((got) => { window.got = got; });</script>"]]
      when '/host'
        [200, {'content-type' => 'text/html'}, ['<!doctype html><script>new Worker("/w.js").onmessage = (e) => { window.got = e.data; };</script>']]
      when '/w.js'
        [200, {'content-type' => 'text/javascript'}, ["#{script} outcomes().then((got) => postMessage(got));"]]
      when '/m.wasm'
        [200, {'content-type' => 'Application/WASM '}, [bytes]]
      when '/parameter'
        [200, {'content-type' => 'application/wasm;'}, [bytes]]
      when '/text'
        [200, {'content-type' => 'text/plain'}, [bytes]]
      when '/cut'
        [200, {'content-type' => 'application/wasm'}, [bytes[0, 14]]]
      else
        [404, {'content-type' => 'application/wasm'}, [bytes]]
      end
    }

    {'a window' => '/', 'a worker' => '/host'}.each do |where, path|
      it "compiles one of a module's bytes and type, and refuses any other, in #{where}" do
        s = simulated_session(app)
        s.visit path
        poll_until { s.evaluate_script('!!window.got') }

        expect(s.evaluate_script('got')).to eq([
          1,
          'true 42',
          '[object WebAssembly.Module]',
          'TypeError',
          'TypeError',
          'TypeError',
          'CompileError',
          'TypeError',
          'TypeError',
          'RangeError',
          'RangeError'
        ])
      end
    end

    it 'lets go of a stream that never ends with its realm' do
      s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><iframe></iframe>']] })
      pending = 'WebAssembly.compileStreaming(new Response(new ReadableStream(), {headers: {"content-type": "application/wasm"}}))'
      s.visit '/'
      s.execute_script("frames[0].#{pending}; document.querySelector('iframe').remove(); #{pending}")
      s.visit '/'
      s.execute_script("#{pending}; window.got = true")

      expect(s.evaluate_script('got')).to be(true)
    end
  end
end
