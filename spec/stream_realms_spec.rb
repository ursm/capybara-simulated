# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a stream or a reader makes is of its own realm, whichever realm's method a script calls on it (Web IDL: the relevant realm
# of `this`) — a reader, a writer, a tee's branches, a read's promise and its result — but what refuses it at once: a stream
# locked, a reader released, a TypeError of the method's realm, in a promise of that realm. Chrome 159 and Firefox 162
# (2027-01-01); WPT encoding/streams/realms.window.js, streams/readable-streams/global.html.
RSpec.describe 'the realm of what a stream makes' do
  let(:session) {
    html = <<~HTML
      <!doctype html><meta charset=utf-8><iframe id=f></iframe><script>
        const M = f.contentWindow, realm = (o, name) => (o instanceof window[name] ? 'own' : o instanceof M[name] ? 'method' : '?');
        const queued = (chunk) => new ReadableStream({start(c) { c.enqueue(chunk); }});
        const tried = (run) => { try { return realm(run(), 'Promise'); } catch (e) { return realm(e, 'TypeError'); } };
      </script>
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  }

  def answer(js) = session.evaluate_async_script("const done = arguments[0]; (async () => { #{js} })().then(done, (e) => done(String(e)))")

  it "is the reader's of a read" do
    expect(answer(<<~JS)).to eq([%w[own own], %w[own own], %w[own own]])
      const read = async (reader, after = () => {}) => {
        const p = M[reader.constructor.name].prototype.read.call(reader, new Uint8Array(4));
        after();
        return [realm(p, 'Promise'), realm(await p, 'Object')];
      };
      let c, b;
      const pending = new ReadableStream({start(x) { c = x; }}), bytes = new ReadableStream({type: 'bytes', start(x) { b = x; }});
      return [await read(queued(1).getReader()), await read(pending.getReader(), () => c.enqueue(1)),
              await read(bytes.getReader({mode: 'byob'}), () => b.enqueue(new Uint8Array(2)))];
    JS
  end

  it "is the stream's of a reader, a writer, a tee's branches and an iterator's promise" do
    expect(answer(<<~JS)).to eq(%w[own own own own own])
      const RS = M.ReadableStream.prototype, it = RS.values.call(queued(1)).next();
      return [realm(RS.getReader.call(queued(1)), 'ReadableStreamDefaultReader'), realm(RS.tee.call(queued(1))[1], 'ReadableStream'),
              realm(M.WritableStream.prototype.getWriter.call(new WritableStream()), 'WritableStreamDefaultWriter'),
              realm(it, 'Promise'), realm(await it, 'Object')];
    JS
  end

  it "is the stream's, whatever its prototype is" do
    expect(answer(<<~JS)).to eq('method')
      const s = new M.ReadableStream();
      Object.setPrototypeOf(s, ReadableStream.prototype);
      return realm(s.getReader(), 'ReadableStreamDefaultReader');
    JS
  end

  it "is the method's of what refuses it" do
    expect(answer(<<~JS)).to eq(%w[method method method])
      const s = queued(1), reader = s.getReader(), RS = M.ReadableStream.prototype;
      const locked = tried(() => RS.getReader.call(s));
      reader.releaseLock();
      const p = M.ReadableStreamDefaultReader.prototype.read.call(reader);
      return [locked, realm(p, 'Promise'), realm(await p.catch((e) => e), 'TypeError')];
    JS
  end
end
