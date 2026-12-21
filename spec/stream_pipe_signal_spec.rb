# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A pipe's signal (Streams "ReadableStreamPipeTo": "add the following abort steps to signal"): the pipe follows it by an
# abort algorithm, which no listener of a page's sees — nothing is added to it through EventTarget.prototype — and what
# is no AbortSignal is refused, a TypeError, not followed as one. Chrome 159 and Firefox 162, measured 2026-12-22: no
# `addEventListener` / `removeEventListener` call; `{ aborted: false, addEventListener() {}, … }` rejected, a TypeError.
RSpec.describe "a pipe's signal" do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><p>x</p>']] })
  }

  before { session.visit '/' }

  def pipe(script)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => { #{script} })().then(done, (e) => done('threw: ' + e.message));
    JS
  end

  it 'is followed by no listener a page could see' do
    got = pipe(<<~JS)
      const calls = [];
      const add = EventTarget.prototype.addEventListener, remove = EventTarget.prototype.removeEventListener;
      EventTarget.prototype.addEventListener = function (type) { calls.push('add ' + type); return add.apply(this, arguments); };
      EventTarget.prototype.removeEventListener = function (type) { calls.push('remove ' + type); return remove.apply(this, arguments); };
      try {
        const closing = new ReadableStream({ start(c) { c.close(); } });
        await closing.pipeTo(new WritableStream(), { signal: new AbortController().signal });
        const controller = new AbortController();
        const aborted = new ReadableStream({ pull() {} }).pipeTo(new WritableStream(), { signal: controller.signal });
        controller.abort();
        await aborted.catch(() => {});
        await new ReadableStream({ start(c) { c.close(); } })
          .pipeThrough(new TransformStream(), { signal: new AbortController().signal }).pipeTo(new WritableStream());
        return calls;
      } finally {
        EventTarget.prototype.addEventListener = add;
        EventTarget.prototype.removeEventListener = remove;
      }
    JS
    expect(got).to eq([])
  end

  it 'aborts the pipe with its reason, its options read once each in their order' do
    got = pipe(<<~JS)
      const read = [], controller = new AbortController();
      const options = {};
      for (const name of ['preventAbort', 'preventCancel', 'preventClose', 'signal']) {
        Object.defineProperty(options, name, { get() { read.push(name); return name === 'signal' ? controller.signal : false; } });
      }
      const piped = new ReadableStream({ pull() {} }).pipeTo(new WritableStream(), options);
      controller.abort('why');
      return [read, await piped.catch((reason) => reason)];
    JS
    expect(got).to eq([%w[preventAbort preventCancel preventClose signal], 'why'])
  end

  it 'refuses what is no AbortSignal' do
    got = pipe(<<~JS)
      const fake = { aborted: false, reason: undefined, addEventListener() {}, removeEventListener() {} };
      const piped = new ReadableStream().pipeTo(new WritableStream(), { signal: fake }).then(() => 'piped', (e) => e.name);
      const to = await Promise.race([piped, new Promise((resolve) => setTimeout(() => resolve('followed'), 50))]);
      let through;
      try { new ReadableStream().pipeThrough(new TransformStream(), { signal: fake }); through = 'piped'; } catch (e) { through = e.name; }
      return [to, through];
    JS
    expect(got).to eq(%w[TypeError TypeError])
  end
end
