# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An XMLHttpRequest for a response whose app sleeps as it sends the body: its head and each part of the body are told of as they
# come — a readystatechange, LOADING, and a progress, `responseText` what has come. (Chrome 159 and Firefox 162, 2026-12-30)
RSpec.describe 'an XMLHttpRequest for a body its server takes its time over' do
  let(:headers) { {} }
  let(:type) { 'text/plain' }
  let(:parts) { ['one ', 0.2, 'two ', 0.3, 'three', 0.3] }
  let(:session) {
    simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>page</p>']] if env['PATH_INFO'] == '/'

      body = Enumerator.new {|out| parts.each {|part| part.is_a?(String) ? out << part.b : sleep(part) } }
      [200, {'content-type' => type}.merge(headers), body]
    }).tap {|s| s.visit '/' }
  }

  # What the request tells of, each with the time of the page's clock it came at after it was sent, in tenths of a second:
  # `setup` run before it is sent, `after` 300 ms after.
  def told(setup: '', after: '')
    Capybara.using_wait_time(10) { session.evaluate_async_script(<<~JS) }
      const done = arguments[0], x = new XMLHttpRequest(), rows = [];
      const entry = () => performance.getEntriesByName(location.origin + '/slow').map((e) => [e.encodedBodySize, e.transferSize, e.responseStatus]);
      const body = () => (x.responseType === '' ? x.responseText : x.response && (x.response.byteLength ?? x.response));
      const tell = (...what) => rows.push([Math.floor((performance.now() - began) / 100 + 0.2), ...what]);
      x.onreadystatechange = () => { if (x.readyState > 1) tell(x.readyState, body()); };
      x.onprogress = (e) => tell('progress', e.loaded, e.total);
      for (const type of ['load', 'error', 'abort', 'timeout']) x.addEventListener(type, () => tell(type));
      x.onloadend = () => setTimeout(() => { rows.push(entry()); done(rows); }, 50);
      x.open('GET', '/slow');
      #{setup};
      const began = performance.now();
      x.send();
      setTimeout(() => { #{after} }, 300);
    JS
  end

  let(:begun) {
    [
      [0, 2, ''],
      [0, 3, 'one '],
      [0, 'progress', 4, 0],
      [2, 3, 'one two '],
      [2, 'progress', 8, 0]
    ]
  }

  it 'tells of each part as it comes, and of the end once the last is in' do
    expect(told).to eq(begun + [
      [5, 3, 'one two three'],
      [5, 'progress', 13, 0],
      [8, 4, 'one two three'],
      [8, 'load'],
      [[13, 313, 200]]
    ])
  end

  it 'has a response of no other type before it is done' do
    expect(told(setup: "x.responseType = 'arraybuffer'").reject {|row| row[1] == 'progress' }).to eq([
      [0, 2, nil],
      [0, 3, nil],
      [2, 3, nil],
      [5, 3, nil],
      [8, 4, 13],
      [8, 'load'],
      [[13, 313, 200]]
    ])
  end

  # (…its entry of what had come, Firefox's; Chrome's has no bytes)
  {
    'aborted'   => ['', 'x.abort()', 'abort'],
    'timed out' => ['x.timeout = 300', '', 'timeout'],
    'stopped'   => ['', 'stop()', 'abort']
  }.each do |how, (setup, after, event)|
    it "is told of no more once it is #{how}" do
      expect(told(setup:, after:)).to eq(begun + [[3, 4, ''], [3, event], [[8, 308, 200]]])
    end
  end

  # (…Firefox's, once it is navigated; Chrome keeps its `readyState`, with a status of 0)
  it 'is a network error, told of to no one, once its frame has gone' do
    expect(session.evaluate_async_script(<<~JS)).to eq([[200, 'one '], [4, 0, '']])
      const done = arguments[0], frame = document.createElement('iframe');
      document.body.append(frame);
      const x = new frame.contentWindow.XMLHttpRequest();
      x.open('GET', '/slow');
      x.send();
      setTimeout(() => {
        const before = [x.status, x.responseText];
        frame.remove();
        setTimeout(() => done([before, [x.readyState, x.status, x.responseText]]), 600);
      }, 100);
    JS
  end

  it 'takes neither a type nor a MIME type once part of the body has come' do
    expect(told(after: <<~JS)).to eq(begun + [[3, 'InvalidStateError'], [3, 'InvalidStateError'], [3, 4, ''], [3, 'abort'], [[8, 308, 200]]])
      try { x.responseType = 'json'; } catch (e) { tell(e.name); }
      try { x.overrideMimeType('text/xml'); } catch (e) { tell(e.name); }
      x.abort();
    JS
  end

  context 'of a Content-Length it does not reach' do
    let(:headers) { {'content-length' => '40'} }

    it 'ends in an error once the last part is in' do
      expect(told.last(5)).to eq([[5, 3, 'one two three'], [5, 'progress', 13, 40], [8, 4, ''], [8, 'error'], [[13, 313, 200]]])
    end
  end

  # XHR's "if not roughly 50ms have passed since these steps were last invoked, then return" — what came by then told of then.
  context 'in quick parts' do
    let(:parts) { ['a', 0.02, 'b', 0.02, 'c', 0.3, 'd'] }

    it 'tells of those that come within 50 ms together' do
      expect(told.filter_map {|row| row[3 - 1] if row[1] == 'progress' }).to eq([1, 3, 4])
    end
  end

  # XHR "handle response end-of-body": what came since the last was told of has a `progress`, and no `readystatechange`, of its own…
  context 'whose last part comes soon after the one before' do
    let(:parts) { ['a', 0.2, 'b', 0.02, 'c'] }

    it 'tells of it by a progress alone' do
      expect(told[..-2].map {|row| row[1, 2] }).to eq([[2, ''], [3, 'a'], ['progress', 1], [3, 'ab'], ['progress', 2], ['progress', 3], [4, 'abc'], ['load']])
    end

    # …and nothing where it was cut short.
    context 'ahead of its Content-Length' do
      let(:headers) { {'content-length' => '40'} }

      it 'tells of it by none' do
        expect(told[..-2].map {|row| row[1, 2] }).to eq([[2, ''], [3, 'a'], ['progress', 1], [3, 'ab'], ['progress', 2], [4, ''], ['error']])
      end
    end
  end

  # (…XHR's "text response" has what the bytes so far decode to, a cut character a U+FFFD: neither engine)
  context 'in parts that cut a character' do
    let(:parts) { ["a\xE3\x81", 0.2, "\x82", 0.2, "\xE3"] }

    it 'has the character once all of it has come' do
      expect(told.filter_map {|row| row[2] if [3, 4].include?(row[1]) }).to eq(['a', 'aあ', 'aあ', "aあ\u{FFFD}"])
    end
  end

  context 'in UTF-16' do
    let(:type) { 'text/plain;charset=utf-16le' }
    let(:parts) { ["a\0b", 0.2, "\0"] }

    it 'is read in it, whole or in parts' do
      expect(told.filter_map {|row| row[2] if [3, 4].include?(row[1]) }).to eq(['a', 'ab', 'ab'])
      parts.replace ["a\0b\0"]
      expect(told.filter_map {|row| row[2] if [3, 4].include?(row[1]) }).to eq(['ab', 'ab'])
    end
  end
end
