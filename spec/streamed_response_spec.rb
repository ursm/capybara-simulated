# frozen_string_literal: true

require 'capybara/simulated'
require 'zlib'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A response whose app writes its body for good: the body is cut at a bound no body with an end comes to (`read_rack_body`), its app
# told that its client is gone, as a server tells it — the next write raises, the body's `ensure` runs, the body is closed once. What
# came is the page's, paced as it was written, and its stream stays open until the page lets go of it. Any other body is read whole.
RSpec.describe 'a response body its app writes for good', :every_host_local do
  browser = Capybara::Simulated::Browser

  # A body that writes `text` each `every` seconds, `times` over or for good, and keeps what became of it.
  streaming = Class.new {
    attr_reader :log, :written

    def initialize(text: 'x', every: 0.1, times: nil, &at)
      @text, @every, @times, @at = text, every, times, at
      @log     = []
      @written = 0
    end

    def each
      (@times ? @times.times : 0.step).each do |i|
        Capybara::Simulated::SleepHook.slept(@every) if i.positive? && @every.positive?
        @at&.call(i)
        @written += 1
        yield @text
      end
      @log << 'over'
    rescue SystemCallError => e
      @log << e.class.name
      raise
    ensure
      @log << 'ensure'
    end

    def close = @log << 'close'
  }

  let(:bodies) { {} }
  let(:heads) { {} }
  let(:calls) { [] }
  let(:session) {
    served, told, asked = bodies, heads, calls
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      asked << path
      Capybara::Simulated::SleepHook.slept(0.3) if path == '/later'
      if (body = served[path])
        next [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*', **told.fetch(path, {})}, body]
      end
      next [200, {'content-type' => 'text/javascript'}, [served[:worker]]] if path == '/worker.js'

      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><title>#{path}</title><body>"]]
    }).tap {|s| s.visit '/' }
  }
  let(:closed) { %w[Errno::EPIPE ensure close] }
  let(:cut_at_sleeps) { output(%r{GET http://[^ ]+/endless: the body was cut at 1 s of its app's sleeps}).to_stderr }

  # (…a minute of the app's sleeps, a second here)
  before { stub_const "#{browser}::ENDLESS_SLEPT_MS", 1000 }

  def eventually(expression) = session.evaluate_script("(async () => { #{expression} })()")

  it 'answers with its head, each chunk as late as the app wrote it, and then with nothing more' do
    bodies['/endless'] = body = streaming.new(text: 'ab', every: 0.4)
    read = nil
    expect { read = eventually(<<~JS) }.to cut_at_sleeps
      const began = performance.now(), out = [];
      const response = await fetch('/endless');
      out.push(Math.round(performance.now() - began) < 50);
      const reader = response.body.getReader();
      const first = performance.now();
      for (let i = 0; i < 4; i++) {
        const { value } = await reader.read();
        out.push([new TextDecoder().decode(value), Math.round((performance.now() - first) / 50) * 50]);
      }
      let more = 'open';
      reader.read().then(() => { more = 'over'; }, () => { more = 'failed'; });
      await new Promise((done) => setTimeout(done, 3000));
      out.push(more);
      await reader.cancel();
      return out;
    JS
    expect(read).to eq([true, ['ab', 0], ['ab', 400], ['ab', 800], ['ab', 1200], 'open'])
    expect(body.log).to eq(closed)
  end

  {
    'its fetch aborted'                 => "const c = new AbortController(); const r = await fetch('/endless', {signal: c.signal}); c.abort(); return r.text().catch((e) => e.name);",
    'its fetch aborted as it is read'   => "const c = new AbortController(); const r = await fetch('/endless', {signal: c.signal}); const t = r.text(); setTimeout(() => c.abort(), 3000); return t.catch((e) => e.name);",
    'its fetch aborted before its head' => "const c = new AbortController(); const p = fetch('/later', {signal: c.signal}); setTimeout(() => c.abort(), 100); return p.catch((e) => e.name);",
    'an XMLHttpRequest aborted'         => "const x = new XMLHttpRequest(); x.open('GET', '/endless'); x.send(); await new Promise((done) => { x.onprogress = () => { if (x.responseText.length > 5) done(); }; }); x.abort(); return x.responseText === '' && x.readyState === 0 && 'AbortError';",
    'an XMLHttpRequest timed out'       => "const x = new XMLHttpRequest(); x.open('GET', '/endless'); x.timeout = 2000; x.send(); await new Promise((done) => { x.ontimeout = done; }); return 'AbortError';"
  }.each do |name, script|
    it "ends with #{name}" do
      bodies['/endless'] = bodies['/later'] = body = streaming.new
      expect { expect(eventually(script)).to eq('AbortError') }.to output(/the body was cut at/).to_stderr
      expect(body.log).to eq(closed)
    end
  end

  it 'is a worker’s as it is a document’s' do
    bodies['/endless'] = body = streaming.new(every: 0.3)
    bodies[:worker]    = "onmessage = async () => { const r = await fetch('/endless'); const k = r.body.getReader(); let n = 0; while (n < 5) n += (await k.read()).value.length; postMessage(n); }"
    expect { expect(eventually(<<~JS)).to eq(5) }.to cut_at_sleeps
      const worker = new Worker('/worker.js');
      return new Promise((done) => { worker.onmessage = (e) => done(e.data); worker.postMessage(1); });
    JS
    expect(body.log).to eq(closed)
  end

  it 'has an opaque response whose body is no more to be had than any other’s, until its fetch is aborted' do
    bodies['/endless'] = streaming.new
    session.visit 'http://localhost/'
    expect { expect(eventually(<<~JS)).to eq(['opaque', true, 'pending', 'TypeError']) }.to output(/the body was cut at/).to_stderr
      const c = new AbortController(), began = performance.now();
      const response = await fetch('http://other.test/endless', {mode: 'no-cors', signal: c.signal});
      const early = performance.now() - began < 50;
      let kept = 'pending';
      const put = (await caches.open('a')).put('/kept', response).then(() => { kept = 'kept'; }, (e) => { kept = e.name; });
      await new Promise((done) => setTimeout(done, 3000));
      const before = kept;
      c.abort();
      await put;
      return [response.type, early, before, kept];
    JS
  end

  it 'answers a HEAD request, which has no body' do
    bodies['/endless'] = body = streaming.new
    expect { expect(eventually(<<~JS)).to eq([200, '', true]) }.to output(%r{HEAD http://[^ ]+/endless: the body was cut}).to_stderr
      const began = performance.now(), response = await fetch('/endless', {method: 'HEAD'});
      return [response.status, await response.text(), performance.now() - began < 100];
    JS
    expect(body.log).to eq(closed)
  end

  it 'has what its bytes decode to, in a content coding' do
    wire = StringIO.new
    gzip = Zlib::GzipWriter.new(wire)
    bodies['/endless'] = Enumerator.new {|y|
      loop do
        gzip.write 'ab'
        gzip.flush
        y << wire.string
        wire.string = +''
        Capybara::Simulated::SleepHook.slept 0.3
      end
    }
    heads['/endless'] = {'content-encoding' => 'gzip'}
    expect { expect(eventually(<<~JS)).to eq(['ab' * 5, 'open']) }.to cut_at_sleeps
      const reader = (await fetch('/endless')).body.getReader();
      const { value } = await reader.read();
      const more = await Promise.race([reader.read().then(() => 'over', () => 'failed'), new Promise((done) => setTimeout(done, 3000, 'open'))]);
      return [new TextDecoder().decode(value), more];
    JS
  end

  it 'fails as it is read where its bytes are in no content coding its head says' do
    bodies['/endless'] = streaming.new(every: 0.3)
    heads['/endless']  = {'content-encoding' => 'gzip'}
    expect { expect(eventually("const r = await fetch('/endless'); return [r.status, await r.text().catch((e) => e.name)]")).to eq([200, 'TypeError']) }.to output(
      /the body was cut at 1 s .*nothing of what came decodes, and it fails as it is read$/
    ).to_stderr
  end

  it 'is kept by no cache, as one read whole is' do
    bodies['/endless'] = streaming.new(every: 0.3)
    bodies['/whole']   = streaming.new(every: 0.3, times: 3)
    heads['/endless']  = heads['/whole'] = {'cache-control' => 'max-age=600'}
    expect { eventually(<<~JS) }.to cut_at_sleeps
      for (const url of ['/endless', '/endless']) await (await fetch(url)).body.cancel();
      for (const url of ['/whole', '/whole']) await (await fetch(url)).text();
    JS
    expect(calls.tally).to include('/endless' => 2, '/whole' => 1)
  end

  # (…the sleeps' bound a body of none never comes to)
  {
    'writes' => [{ENDLESS_WRITES: 100}, '100 writes', 100],
    'bytes'  => [{ENDLESS_BYTES: 2 << 20}, '2 MiB', 32]
  }.each do |name, (bounds, told, written)|
    it "is cut at its #{name} where its app never sleeps" do
      bounds.each do |bound, value| stub_const "#{browser}::#{bound}", value end
      bodies['/flood'] = body = streaming.new(text: 'x' * 65_536, every: 0)
      expect { expect(eventually(<<~JS)).to eq(written * 65_536) }.to output(/the body was cut at #{told}/).to_stderr
        const reader = (await fetch('/flood')).body.getReader();
        const { value } = await reader.read();
        await reader.cancel();
        return value.length;
      JS
      expect([body.written, body.log]).to eq([written + 1, closed])
    end
  end

  it 'is cut soon after its bytes come to the bound where long writes follow a short one' do
    stub_const "#{browser}::ENDLESS_BYTES", 2 << 20
    written          = 0
    bodies['/flood'] = Enumerator.new {|y|
      loop do
        y << (written.zero? ? 'x' : 'x' * 65_536)
        written += 1
      end
    }
    expect { eventually("await (await fetch('/flood')).body.cancel()") }.to output(/the body was cut at 2 MiB/).to_stderr
    expect(written).to be_between(33, 36)
  end

  it 'answers with what came where its app raises as it is closed' do
    bodies['/endless'] = body = streaming.new(every: 0.4)
    body.define_singleton_method(:close) { raise 'closing' }
    expect { expect(eventually("return (await (await fetch('/endless')).body.getReader().read()).value.length")).to eq(1) }.to output(
      /failed as it was closed: RuntimeError: closing.*the body was cut at/m
    ).to_stderr
  end

  it 'is left where it is as it goes on writing to nobody' do
    writes = 0
    log    = []
    body   = Object.new
    body.define_singleton_method(:each) do |&write|
      loop do
        writes += 1
        write.call 'x'
        Capybara::Simulated::SleepHook.slept 0.3
      rescue Exception => e # rubocop:disable Lint/RescueException
        log << e.class.name
      end
    ensure
      log << 'ensure'
    end
    body.define_singleton_method(:close) { log << 'close' }
    bodies['/endless'] = body
    expect { expect(eventually("const k = (await fetch('/endless')).body.getReader(); return (await k.read()).value.length")).to eq(1) }.to cut_at_sleeps
    expect(log.tally).to eq('Errno::EPIPE' => browser::WRITES_TO_NOBODY, 'ensure' => 1, 'close' => 1)
    expect(writes).to eq(5 + browser::WRITES_TO_NOBODY + 1)
  end

  # What has an end is read as it always was, in its caller's fiber, whatever it takes.
  it 'is read whole where it ends as it comes to the bound' do
    bodies['/long'] = body = streaming.new(every: 0.4, times: 4)
    expect { expect(eventually("return (await fetch('/long')).text()")).to eq('xxxx') }.not_to output.to_stderr
    expect(body.log).to eq(%w[over ensure close])
  end

  it 'is read whole where its head tells its length' do
    bodies['/sized'] = body = streaming.new(every: 0.4, times: 8)
    heads['/sized']  = {'content-length' => '8'}
    expect { expect(eventually("return (await fetch('/sized')).text()")).to eq('x' * 8) }.not_to output.to_stderr
    expect([body.written, body.log.last]).to eq([8, 'close'])
  end

  it 'is written in the fiber its app was called in, a lock held there its own' do
    lock = Monitor.new
    seen = []
    page = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><title>a</title>']] unless env['PATH_INFO'] == '/stream'

      lock.enter
      called = Fiber.current
      body   = streaming.new(every: 0.3, times: 3) { seen << lock.synchronize { Fiber.current.equal?(called) } }
      body.define_singleton_method(:close) { lock.exit }
      [200, {'content-type' => 'text/plain'}, body]
    })
    page.visit '/'
    expect(page.evaluate_script("fetch('/stream').then((r) => r.text())")).to eq('xxx')
    expect([seen, lock.mon_locked?]).to eq([[true] * 3, false])
  end

  it 'fails its fetch where the app raises before the bound' do
    bodies['/broken'] = body = streaming.new(every: 0.3) {|i| raise 'broken' if i == 3 }
    expect { expect(eventually("return fetch('/broken').catch((e) => e.name)")).to eq('TypeError') }.to output(/rack_fetch failed: RuntimeError: broken/).to_stderr
    expect(body.log).to eq(%w[ensure close])
  end

  # (…which a BYOB reader has its own view back for: Streams, "ReadableByteStreamControllerRespondInClosedState")
  it 'ends for a BYOB reader' do
    bodies['/long'] = streaming.new(text: 'ab', every: 0.2, times: 6)
    expect(eventually(<<~JS)).to eq(['ab' * 6, 3])
      const reader = (await fetch('/long')).body.getReader({mode: 'byob'});
      let text = '';
      for (;;) {
        const { value, done } = await reader.read(new Uint8Array(3));
        if (done) return [text, value.buffer.byteLength];
        text += new TextDecoder().decode(value);
      }
    JS
  end
end
