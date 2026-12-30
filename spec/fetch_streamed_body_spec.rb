# frozen_string_literal: true

require 'capybara/simulated'
require 'digest'
require_relative 'support/session_teardown'
require_relative 'support/page_timers'

# A response whose app sleeps as it sends the body — a chat's answer written as it is thought of: `fetch()` settles as the
# head comes, and each part of the body is read as the app sent it. (Chrome 159 and Firefox 162, 2026-12-30)
RSpec.describe 'a fetch of a body its server takes its time over' do
  let(:headers) { {} }
  let(:session) {
    simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>page</p>']] if env['PATH_INFO'] == '/'

      sleep 0.1
      body = Enumerator.new {|parts|
        parts << 'one '
        parts << 'and '
        sleep 0.2
        parts << 'two '
        sleep 0.3
        parts << 'three'
        sleep 0.4
      }
      [200, {'content-type' => 'text/plain'}.merge(headers), body]
    }).tap {|s| s.visit '/' }
  }

  # What `steps` tells of with `tell(what)`, each with the time it came at by the page's timers after the fetch began, in
  # tenths of a second. (…its real wait more than the second the app sleeps)
  def told(steps)
    Capybara.using_wait_time(10) { session.evaluate_async_script(<<~JS) }
      #{PageTimers::TIMED}
      const done = arguments[0], now = timed(100), rows = [];
      const tell = (what) => rows.push([now() / 100, what]);
      const read = async (reader) => {
        for (;;) {
          const {value, done} = await reader.read();
          if (done) return tell('end');
          tell(new TextDecoder().decode(value));
        }
      };
      const text = (error) => `${error.name} ${error.message}`;
      (async () => { #{steps} })().catch((e) => tell(text(e))).then(() => done(rows));
    JS
  end

  it 'is read part by part' do
    expect(told("const r = await fetch('/slow'); tell(r.status); await read(r.body.getReader())")).to eq([
      [1, 200],
      [1, 'one and '],
      [3, 'two '],
      [6, 'three'],
      [10, 'end']
    ])
  end

  it 'is read whole once it is in, and is an entry of the timeline then' do
    expect(told(<<~JS)).to eq([[1, 0], [10, 'one and two three'], [10, 1]])
      const entries = () => performance.getEntriesByName(location.origin + '/slow').length;
      const r = await fetch('/slow'); tell(entries());
      tell(await r.text());
      tell(entries());
    JS
  end

  it 'ends with the reason of an abort in the middle of it' do
    expect(told(<<~JS)).to eq([[1, 200], [1, 'one and '], [2, 'Error enough']])
      const aborts = new AbortController(), r = await fetch('/slow', {signal: aborts.signal});
      tell(r.status);
      setTimeout(() => aborts.abort(new Error('enough')), 100);
      await read(r.body.getReader());
    JS
  end

  {
    'cancelled' => 'await reader.cancel()',
    'aborted'   => 'aborts.abort()'
  }.each do |how, step|
    it "is an entry of the timeline too where it is #{how} in the middle" do
      expect(told(<<~JS)).to eq([[1, 1]])
        const aborts = new AbortController(), reader = (await fetch('/slow', {signal: aborts.signal})).body.getReader();
        await reader.read();
        #{step};
        tell(performance.getEntriesByName(location.origin + '/slow').length);
      JS
    end
  end

  # (…Firefox's, as Fetch has it; Chrome's entry has no bytes at all)
  it 'is an entry of what had come where it is let go of in the middle' do
    expect(told(<<~JS)).to eq([[1, 'one and '], [1, [8, 8, 308]]])
      const reader = (await fetch('/slow')).body.getReader();
      tell(new TextDecoder().decode((await reader.read()).value));
      await reader.cancel();
      const [entry] = performance.getEntriesByName(location.origin + '/slow');
      tell([entry.encodedBodySize, entry.decodedBodySize, entry.transferSize]);
    JS
  end

  it 'ends as the loading of its document is stopped' do
    expect(told(<<~JS)).to eq([[1, 'one and '], [1, 'TypeError'], [1, 1]])
      const reader = (await fetch('/slow')).body.getReader();
      tell(new TextDecoder().decode((await reader.read()).value));
      stop();
      await reader.read().catch((error) => tell(error.name));
      tell(performance.getEntriesByName(location.origin + '/slow').length);
    JS
  end

  it 'is one entry of the timeline where it is let go of once it is over' do
    expect(told(<<~JS)).to eq([[10, 1], [10, 1]])
      const entries = () => performance.getEntriesByName(location.origin + '/slow').length;
      const aborts = new AbortController(), r = await fetch('/slow', {signal: aborts.signal}), copy = r.clone();
      await r.text();
      tell(entries());
      aborts.abort();
      await copy.body.cancel().catch(() => {});
      tell(entries());
    JS
  end

  it 'waits for the last of it where its integrity is to be checked' do
    digest = Digest::SHA256.base64digest('one and two three')
    expect(told("const r = await fetch('/slow', {integrity: 'sha256-#{digest}'}); tell(r.status); await read(r.body.getReader())")).to eq([
      [10, 200],
      [10, 'one and two three'],
      [10, 'end']
    ])
  end

  it 'is an entry of what had come where it is let go of before its integrity is checked' do
    expect(told(<<~JS)).to eq([[2, 'AbortError'], [3, [8, 8, 308, 200]]])
      const aborts = new AbortController();
      setTimeout(() => aborts.abort(), 200);
      await fetch('/slow', {integrity: 'sha256-#{Digest::SHA256.base64digest('one and two three')}', signal: aborts.signal}).catch((error) => tell(error.name));
      await new Promise((resolve) => setTimeout(resolve, 100));
      const [entry] = performance.getEntriesByName(location.origin + '/slow');
      tell([entry.encodedBodySize, entry.decodedBodySize, entry.transferSize, entry.responseStatus]);
    JS
  end

  # (…a read of what a frame fetched, once it is removed: Chrome's; of Firefox's one still waiting stays so, and the next is `done`)
  {
    'removed'   => 'frame.remove()',
    'navigated' => "frame.contentWindow.location = '/'"
  }.each do |how, step|
    it "ends as the frame that fetched it is #{how}" do
      expect(told(<<~JS)).to eq([[1, 'one and '], [1, 'TypeError'], [1, 'TypeError']])
        const frame = document.body.appendChild(document.createElement('iframe'));
        const reader = (await frame.contentWindow.fetch('/slow')).body.getReader();
        tell(new TextDecoder().decode((await reader.read()).value));
        const unanswered = frame.contentWindow.fetch('/slow?again');
        await new Promise((resolve) => setTimeout(resolve, 10));
        #{step};
        await reader.read().catch((error) => tell(error.name));
        await unanswered.catch((error) => tell(error.name));
      JS
    end
  end

  # (…Chrome's; Firefox has an AbortError)
  it 'is not read whole through a frame that is gone' do
    expect(told(<<~JS)).to eq([[0, 'InvalidStateError']])
      const frame = document.body.appendChild(document.createElement('iframe'));
      const response = await frame.contentWindow.fetch('/');
      frame.remove();
      await response.text().catch((error) => tell(error.name));
    JS
  end

  context 'of a Content-Length it does not reach' do
    let(:headers) { {'content-length' => '40'} }

    it 'is read part by part up to the error' do
      expect(told("await read((await fetch('/slow')).body.getReader())")).to eq([
        [1, 'one and '],
        [3, 'two '],
        [6, 'three'],
        [10, 'TypeError network error']
      ])
    end
  end

  it 'gives the parts it has to a cancelled reader and a clone alike' do
    expect(told(<<~JS)).to eq([[1, 'one and '], [10, 'one and two three']])
      const r = await fetch('/slow'), copy = r.clone(), reader = r.body.getReader();
      tell(new TextDecoder().decode((await reader.read()).value));
      reader.cancel();
      tell(await copy.text());
    JS
  end
end
