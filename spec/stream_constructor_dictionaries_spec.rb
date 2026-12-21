# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The dictionaries a stream is constructed of (Streams §4.2.4, §5.2.4, §6.2.4, as Web IDL converts them): the queuing
# strategies as the arguments are converted, then the underlying source's, sink's or transformer's members, each read
# once, in lexicographic order; each callback called with that object as its `this` and the arguments the algorithm
# passes; an omitted dictionary one of no members, nothing read off Object.prototype; an underlying object that is no
# object — null too — a TypeError. Chrome 159 and Firefox 162, measured 2026-12-22:
#   reads    — F: as below (a transformer's `cancel` it does not read); C: an order of its own (`size highWaterMark type
#              pull cancel start`, …)
#   calls    — C, F: start 1, write 2, close 0, pull 1, transform 2, flush 1 arguments, `this` the object
#   omitted  — F: nothing read; C: Object.prototype's `size`, `highWaterMark`, `pull`, `start`, …
#   null     — C, F: `new TransformStream(null)` a TypeError (and `new ReadableStream(null)`); a null strategy F: none
#              (Web IDL's empty dictionary), C: a TypeError
# The interface object is the page's to subclass, and a stream's `constructor`.
RSpec.describe "a stream constructor's dictionaries" do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><p>x</p>']] })
  }

  before { session.visit '/' }

  def run(script)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => { #{script} })().then(done, (e) => done('threw: ' + e.message));
    JS
  end

  it 'reads each member once, the strategies first, in lexicographic order' do
    got = run(<<~JS)
      const reads = [];
      const recorder = (names, value) => {
        const o = {};
        for (const n of names) Object.defineProperty(o, n, { get() { reads.push(n); return value(n); } });
        return o;
      };
      const fn = (n) => (['highWaterMark', 'autoAllocateChunkSize', 'type', 'readableType', 'writableType'].includes(n) ? undefined : function () {});
      const strategy = () => recorder(['highWaterMark', 'size'], fn);
      new ReadableStream(recorder(['autoAllocateChunkSize', 'cancel', 'pull', 'start', 'type'], fn), strategy());
      reads.push('|');
      new WritableStream(recorder(['abort', 'close', 'start', 'type', 'write'], fn), strategy());
      reads.push('|');
      new TransformStream(recorder(['cancel', 'flush', 'readableType', 'start', 'transform', 'writableType'], fn), strategy(), strategy());
      return reads.join(' ');
    JS
    expect(got).to eq(
      'highWaterMark size autoAllocateChunkSize cancel pull start type | ' \
      'highWaterMark size abort close start type write | ' \
      'highWaterMark size highWaterMark size cancel flush readableType start transform writableType'
    )
  end

  it "calls each callback with the object as its `this` and the algorithm's arguments" do
    got = run(<<~JS)
      const calls = [];
      const note = (name, self, args, object) => calls.push(`${name} ${args.length} ${self === object}`);
      const sink = { start(...a) { note('start', this, a, sink); }, write(...a) { note('write', this, a, sink); }, close(...a) { note('close', this, a, sink); } };
      const writer = new WritableStream(sink, { highWaterMark: 1, size(...a) { calls.push('size ' + a.length); return 1; } }).getWriter();
      await writer.write('x');
      await writer.close();
      const source = { pull(...a) { note('pull', this, a, source); a[0].close(); }, cancel(...a) { note('cancel', this, a, source); } };
      await new ReadableStream(source).getReader().read();
      await new ReadableStream(source).cancel('why');
      const t = { transform(...a) { note('transform', this, a, t); }, flush(...a) { note('flush', this, a, t); } };
      const ts = new TransformStream(t);
      const tw = ts.writable.getWriter();
      ts.readable.getReader().read();
      await tw.write('y');
      await tw.close();
      return calls;
    JS
    expect(got).to eq([
      'start 1 true', 'size 1', 'write 2 true', 'close 0 true', 'pull 1 true', 'cancel 1 true', 'transform 2 true', 'flush 1 true'
    ])
  end

  it 'reads nothing off Object.prototype for an omitted dictionary' do
    got = run(<<~JS)
      const names = ['pull', 'start', 'write', 'transform', 'highWaterMark', 'size'], read = [];
      for (const n of names) Object.defineProperty(Object.prototype, n, { get() { read.push(n); }, configurable: true });
      try {
        new ReadableStream();
        new WritableStream();
        new TransformStream();
        new ReadableStream(undefined, null);
      } finally {
        for (const n of names) delete Object.prototype[n];
      }
      return read;
    JS
    expect(got).to eq([])
  end

  it 'refuses an underlying object that is no object, before reading a strategy' do
    got = run(<<~JS)
      const read = [], strategy = { get highWaterMark() { read.push('highWaterMark'); return 1; } };
      return ['ReadableStream', 'WritableStream', 'TransformStream'].map((name) => {
        try { new globalThis[name](null, strategy); return 'constructed'; } catch (e) { return e.name; }
      }).concat(read);
    JS
    expect(got).to eq(%w[TypeError TypeError TypeError])
  end

  it 'is the interface object a page subclasses and a stream names as its constructor' do
    got = run(<<~JS)
      class Sub extends ReadableStream {}
      const sub = new Sub({ start(c) { c.close(); } });
      let called;
      try { ReadableStream(); called = 'called'; } catch (e) { called = e.name; }
      return [
        sub instanceof Sub, sub instanceof ReadableStream, (await sub.getReader().read()).done,
        new ReadableStream().constructor === ReadableStream, new WritableStream().constructor === WritableStream,
        new TransformStream().constructor === TransformStream, ReadableStream.name, ReadableStream.length, called,
        Function.prototype.toString.call(ReadableStream), typeof ReadableStream.from,
        Object.getPrototypeOf(ReadableStream) === Function.prototype
      ];
    JS
    expect(got).to eq([
      true, true, true, true, true, true, 'ReadableStream', 0, 'TypeError', 'function ReadableStream() { [native code] }',
      'function', true
    ])
  end
end
