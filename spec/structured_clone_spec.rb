require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# The structured clone (HTML §2.7), V8's own serializer (clone.rs) with the bindings saying what each platform object
# serializes to: the JavaScript values with their cycles and shared references; a DOMException — any realm's — made
# this realm's again with its name and message (a QuotaExceededError with its quota); a platform object that is not
# [Serializable], a DataCloneError; a transfer list's ArrayBuffers and ports moved; and a FileList — the one
# [Serializable] legacy platform object — made natively (legacy.rs), since V8's serializer takes no Proxy.
# (…a cross-origin isolated page needs a secure context — the default host's loopback stand-in — whose frames of other
# hosts the app serves only where requests may go to the network: `external_network:`, the app answering what it refuses)
Capybara.register_driver(:simulated_external_network) {|app| Capybara::Simulated::Driver.new(app, external_network: true) }

RSpec.describe 'Structured clone of platform objects' do
  let(:app) {
    lambda do |env|
      case env['PATH_INFO']
      when '/echo.js'
        [200, {'content-type' => 'text/javascript'}, ["onmessage = (e) => postMessage([e.data, new QuotaExceededError('wq', { quota: 3, requested: 4 })]);"]]
      when '/close.js'
        [200, {'content-type' => 'text/javascript'}, ["onmessage = (e) => { e.ports[0].close(); postMessage('closed'); };"]]
      when '/hold.js'
        [200, {'content-type' => 'text/javascript'}, ["onmessage = (e) => { self.kept = e.ports[0]; postMessage('held'); close(); };"]]
      when '/files.js'
        [200, {'content-type' => 'text/javascript'}, ['onmessage = (e) => postMessage([e.data[0][0] instanceof File, e.data[0][0] === e.data[1][0]]);']]
      when '/streams.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          onmessage = async (e) => {
            const writer = e.data.getWriter();
            await writer.write({ n: 1 });
            await writer.write('two');
            await writer.close();
            const back = new ReadableStream({ start(c) { c.enqueue('from the worker'); c.close(); } });
            postMessage(back, [back]);
          };
        JS
      when '/idle.js'
        [200, {'content-type' => 'text/javascript'}, ['']]
      when '/refuse.js'
        [200, {'content-type' => 'text/javascript'}, ['try { structuredClone(() => 1); } catch (e) { postMessage(e.message); }']]
      when '/popup'
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><script>window.got = []; onmessage = (e) => got.push(e.data.byteLength);</script>']]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><p>x<iframe srcdoc="y"></iframe>']]
      end
    end
  }
  let(:session) { simulated_session(app) }

  it 'serializes a DOMException and refuses what is not serializable' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const c = structuredClone(new DOMException('m', 'AbortError'));
        const f = structuredClone(new frames[0].DOMException('n', 'NotFoundError'));
        const q = structuredClone(new QuotaExceededError('q', { quota: 5 }));
        const refused = [location, document.body.classList, new AbortController()]
          .map((v) => { try { structuredClone(v); return 'cloned'; } catch (e) { return e.name; } });
        return [[c instanceof DOMException, c.name, c.message, c.code], [f instanceof DOMException, f.code],
                [q instanceof QuotaExceededError, q.quota], refused];
      })()
    JS
    expect(got).to eq([[true, 'AbortError', 'm', 20], [true, 8], [true, 5], %w[DataCloneError DataCloneError DataCloneError]])
  end

  it "carries a DOMException and an Error of any realm to a worker and back as the clone does" do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], w = new Worker('/echo.js');
      w.onmessage = (e) => {
        const [[f, t, q], back] = e.data;
        done([[f instanceof DOMException, f.name, f.message, f.code], [t instanceof TypeError, t.message],
              [q instanceof QuotaExceededError, q.quota, q.requested], [back instanceof QuotaExceededError, back.quota, back.requested]]);
      };
      w.postMessage([new frames[0].DOMException('fm', 'NotFoundError'), new frames[0].TypeError('t'),
                     new QuotaExceededError('qm', { quota: 5, requested: 6 })]);
    JS
    expect(got).to eq([[true, 'NotFoundError', 'fm', 8], [true, 't'], [true, 5, 6], [true, 3, 4]])
  end

  def probe(script)
    session.evaluate_script("(() => { 'use strict'; const err = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } }; #{script} })()")
  end

  it 'keeps cycles and shared references, and takes a platform object by what it is' do
    session.visit '/'
    out = probe(<<~JS)
      const shared = { n: 1 }, cyclic = { shared, again: shared };
      cyclic.self = cyclic;
      const copy = structuredClone(cyclic);
      class Point { constructor() { this.x = 1; } }
      const values = structuredClone([new DOMRect(1, 2, 3, 4), new Map([[1, 'a']]), new Point()]);
      return {
        cycle:  copy.self === copy,
        shared: copy.shared === copy.again && copy.shared !== shared,
        rect:   [values[0] instanceof DOMRect, values[0].width],
        map:    values[1].get(1),
        plain:  Object.getPrototypeOf(values[2]) === Object.prototype,
        event:  err(() => structuredClone(new Event('x'))),
        node:   err(() => structuredClone(document.body)),
        fn:     err(() => structuredClone(() => 1))
      };
    JS
    expect(out).to eq(
      'cycle'  => true,
      'shared' => true,
      'rect'   => [true, 3],
      'map'    => 'a',
      'plain'  => true,
      'event'  => 'DataCloneError',
      'node'   => 'DataCloneError',
      'fn'     => 'DataCloneError'
    )
  end

  it 'transfers an ArrayBuffer and a MessagePort' do
    session.visit '/'
    out = probe(<<~JS)
      const buffer = new Uint8Array([1, 2, 3]).buffer, { port1 } = new MessageChannel();
      const copy = structuredClone({ view: new Uint8Array(buffer, 1), port: port1 }, { transfer: [buffer, port1] });
      return {
        detached: buffer.detached,
        view:     Array.from(copy.view),
        port:     copy.port instanceof MessagePort && copy.port !== port1,
        twice:    err(() => structuredClone(1, { transfer: [copy.port, copy.port] }))
      };
    JS
    expect(out).to eq('detached' => true, 'view' => [2, 3], 'port' => true, 'twice' => 'DataCloneError')
  end

  it 'makes a FileList a legacy platform object, and clones its files' do
    session.visit '/'
    out = probe(<<~JS)
      const transfer = new DataTransfer();
      transfer.items.add(new File(['one'], 'a.txt', { type: 'text/plain' }));
      const files = transfer.files, copy = structuredClone(files), own = Object.getOwnPropertyDescriptor(files, '0');
      return {
        own:        [own.writable, own.enumerable, own.configurable],
        keys:       Object.keys(files),
        has:        [0 in files, 1 in files],
        past:       files[1],
        delete:     err(() => { delete files[0]; }),
        deletePast: delete files[1],
        set:        err(() => { files[0] = null; }),
        define:     err(() => Object.defineProperty(files, '1', { value: 1 })),
        list:       copy instanceof FileList && copy !== files,
        file:       [copy[0] instanceof File, copy[0].name, copy.length]
      };
    JS
    expect(out).to eq(
      'own'        => [false, true, true],
      'keys'       => ['0'],
      'has'        => [true, false],
      'past'       => nil,
      'delete'     => 'TypeError',
      'deletePast' => true,
      'set'        => 'TypeError',
      'define'     => 'TypeError',
      'list'       => true,
      'file'       => [true, 'a.txt', 1]
    )
  end

  # (…a WebAssembly.Memory's buffer, which cannot be detached, DetachArrayBuffer's TypeError as the transfer reaches it —
  # after the value is serialized, those before it in the list moved: HTML StructuredSerializeWithTransfer; Chrome 156
  # the same; WPT wasm/serialization/arraybuffer/transfer.window.js)
  it 'checks a transfer list before and after serializing, and moves nothing it refuses' do
    session.visit '/'
    out = probe(<<~JS)
      const memory = new WebAssembly.Memory({ initial: 1 }), kept = new ArrayBuffer(4), late = new ArrayBuffer(4);
      const before = new ArrayBuffer(8), after = new ArrayBuffer(8);
      const fake = { [Symbol.toStringTag]: 'ArrayBuffer' };
      let ran = false;
      return {
        wasm:     [err(() => structuredClone(memory.buffer, { transfer: [memory.buffer] })), memory.buffer.detached],
        order:    [err(() => structuredClone({ get x() { ran = true; return 1; } }, { transfer: [before, memory.buffer, after] })),
                   ran, before.detached, after.detached],
        first:    err(() => structuredClone(() => 1, { transfer: [memory.buffer] })),
        fake:     [err(() => structuredClone(1, { transfer: [kept, fake] })), kept.detached],
        detached: err(() => structuredClone({ get x() { structuredClone(late, { transfer: [late] }); return 1; } }, { transfer: [late] }))
      };
    JS
    expect(out).to eq(
      'wasm'     => ['TypeError', false],
      'order'    => ['TypeError', true, true, false],
      'first'    => 'DataCloneError',
      'fake'     => ['DataCloneError', false],
      'detached' => 'DataCloneError'
    )
  end

  # (…each moved as the transfer reaches it, in the list's order: HTML StructuredSerializeWithTransfer checks a
  # transferable again and moves it before it checks the next, so one a getter detached halts it with those before it
  # moved — Firefox 161 the same; Chrome 158 checks the whole list again first, and moves none)
  it 'moves the transfer list in order, those before a transferable detached since moved' do
    session.visit '/'
    out = probe(<<~JS)
      const detaching = (b) => ({ get x() { structuredClone(b, { transfer: [b] }); return 1; } });
      const a = new ArrayBuffer(4), b = new ArrayBuffer(4), d = new ArrayBuffer(4), c = new MessageChannel();
      return {
        buffers: [err(() => structuredClone(detaching(b), { transfer: [a, b] })), a.detached, b.detached],
        port:    [err(() => structuredClone(detaching(d), { transfer: [c.port1, d] })), err(() => structuredClone(null, { transfer: [c.port1] }))]
      };
    JS
    expect(out).to eq('buffers' => ['DataCloneError', true, true], 'port' => %w[DataCloneError DataCloneError])
  end

  # (…a listed transferable is moved whatever its prototype was set to, and an exception's stack is read as its own:
  # no getter of a page's runs in its serialization steps)
  it 'transfers what the list holds whatever its prototype, and reads no page getter of an exception' do
    session.visit '/'
    out = probe(<<~JS)
      const c = new MessageChannel();
      Object.setPrototypeOf(c.port1, null);
      const moved = structuredClone({ p: c.port1 }, { transfer: [c.port1] }).p;
      const e = new DOMException('m', 'DataError');
      let read = 0;
      Object.defineProperty(e, 'stack', { get() { read++; return e; } });
      const copy = structuredClone(e);
      return { port: Object.getPrototypeOf(moved) === MessagePort.prototype, exception: [copy.name, copy.message], read };
    JS
    expect(out).to eq('port' => true, 'exception' => %w[DataError m], 'read' => 0)
  end

  # (…a broadcast's serialization goes in its wire, which nothing need hold for the channels it reaches)
  it 'holds nothing for a broadcast once its channels have read it' do
    session.visit '/'
    held = Capybara::Simulated::Native.structured_exports_held(session.driver.browser.session_partition)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], a = new BroadcastChannel('c'), b = new BroadcastChannel('c');
      b.onmessage = (e) => done(e.data.n);
      a.postMessage({ n: 7 });
    JS
    expect([got, Capybara::Simulated::Native.structured_exports_held(session.driver.browser.session_partition)]).to eq([7, held])
  end

  # (…a transferred buffer is the one a platform object's data is read back over: HTML's sub-serialization of an
  # ImageData's `data` with the value's memory — Firefox 161 the same, Chrome 158 copies it — the source detached in both)
  it "reads a platform object's data back over a buffer the transfer moved" do
    session.visit '/'
    out = probe(<<~JS)
      const id = new ImageData(1, 1), b = id.data.buffer;
      id.data[0] = 7;
      const c = structuredClone({ id, b }, { transfer: [b] });
      return { same: c.id.data.buffer === c.b, first: c.id.data[0], detached: b.detached };
    JS
    expect(out).to eq('same' => true, 'first' => 7, 'detached' => true)
  end

  # (…the engine's DataCloneError made by the realm's own DOMException, whatever a page put at `globalThis.DOMException`)
  it "throws the realm's own DOMException whatever the page has put in its place" do
    session.visit '/'
    out = probe(<<~JS)
      const own = DOMException;
      let called = 0;
      globalThis.DOMException = function () { called++; return { name: 'fake' }; };
      let thrown;
      try { structuredClone(() => 1); } catch (e) { thrown = e; }
      globalThis.DOMException = own;
      return { own: thrown instanceof own, name: thrown.name, called };
    JS
    expect(out).to eq('own' => true, 'name' => 'DataCloneError', 'called' => 0)
  end

  # (…a broadcast of a WebAssembly.Module carries its wire bytes, compiled again where it is read: nothing held for it)
  it 'broadcasts a WebAssembly.Module holding nothing for it' do
    session.visit '/'
    held = Capybara::Simulated::Native.structured_exports_held(session.driver.browser.session_partition)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], a = new BroadcastChannel('m'), b = new BroadcastChannel('m');
      b.onmessage = (e) => done(e.data instanceof WebAssembly.Module);
      b.onmessageerror = () => done('messageerror');
      a.postMessage(new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])));
    JS
    expect([got, Capybara::Simulated::Native.structured_exports_held(session.driver.browser.session_partition)]).to eq([true, held])
  end

  # (…a message no isolate will read — in the inbox of a worker terminated before it ran, posted at a port whose other end
  # was closed — lets its serialization go with it, not at the session's end)
  it 'holds nothing for a message to a terminated worker or a closed port' do
    session.visit '/'
    partition = session.driver.browser.session_partition
    held = Capybara::Simulated::Native.structured_exports_held(partition)
    session.execute_script(<<~JS)
      const w = new Worker('/idle.js');
      for (let i = 0; i < 5; i++) w.postMessage(new Uint8Array(1 << 16));
      w.terminate();
    JS
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], c = new MessageChannel(), w = new Worker('/close.js');
      w.onmessage = () => { for (let i = 0; i < 5; i++) c.port1.postMessage(new Uint8Array(1 << 16)); setTimeout(done, 50); };
      w.postMessage(null, [c.port2]);
    JS
    expect(poll_until { Capybara::Simulated::Native.structured_exports_held(partition) == held }).to be(true)
  end

  # (…a Node whose prototype a page took is still a Node, told by its brand: no ordinary object to clone)
  it 'refuses a Node whatever its prototype' do
    session.visit '/'
    out = probe(<<~JS)
      const div = document.createElement('div');
      Object.setPrototypeOf(div, null);
      const bare = document.createElement('p');
      Object.setPrototypeOf(bare, Object.prototype);
      return [err(() => structuredClone(div)), err(() => structuredClone({ bare }))];
    JS
    expect(out).to eq(%w[DataCloneError DataCloneError])
  end

  # A stream's transfer no realm reads back closes the ports of its cross-realm transform, as a MessagePort's closes the
  # port — else the far one held the pipe, and the stream it reads, for good: a transfer list that fails after the stream
  # moved (a WebAssembly.Memory's buffer, which DetachArrayBuffer refuses), and a message its target origin turns away.
  # No page sees a port it closes: the engine's step that closes them is watched (`RustyRacer.steps`).
  it "closes the ports of a stream's transfer no realm reads back", engine_global: true do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], steps = RustyRacer.steps, abandon = steps.transferAbandon, closed = [];
      steps.transferAbandon = (moved) => {
        closed.push(moved.ports ? moved.ports.length : 'port');
        return abandon(moved);
      };
      const buffer = new WebAssembly.Memory({ initial: 1 }).buffer;
      const failed = new TransformStream(), port = new MessageChannel().port1;
      let thrown;
      try { structuredClone(failed, { transfer: [failed, port, buffer] }); } catch (e) { thrown = e.name; }
      const turned = new ReadableStream();
      postMessage(turned, 'https://elsewhere.example', [turned]);
      setTimeout(() => { steps.transferAbandon = abandon; done([thrown, failed.readable.locked, closed]); }, 0);
    JS
    expect(got).to eq(['TypeError', true, [2, 'port', 1]])
  end

  # A stream's readers, writers, controllers and queuing strategies are no [Serializable] interface's: each a DataCloneError
  # in Chrome 159's words (Firefox 162's without the prefix, measured 2026-12-22), never a plain object of its own
  # properties.
  it "refuses a stream's readers, writers, controllers and strategies" do
    session.visit '/'
    out = probe(<<~JS)
      let rc, bc, wc, tc;
      const rs = new ReadableStream({ start(c) { rc = c; } }), bs = new ReadableStream({ type: 'bytes', start(c) { bc = c; } });
      const ws = new WritableStream({ start(c) { wc = c; } });
      new TransformStream({ start(c) { tc = c; } });
      const objects = [
        rs.getReader(), bs.getReader({ mode: 'byob' }), ws.getWriter(), rc, bc, wc, tc,
        new CountQueuingStrategy({ highWaterMark: 1 }), new ByteLengthQueuingStrategy({ highWaterMark: 1 })
      ];
      return objects.map((o) => { try { structuredClone({ o }); return 'cloned'; } catch (e) { return `${e.name}: ${e.message}`; } });
    JS
    expect(out).to eq(%w[
      ReadableStreamDefaultReader ReadableStreamBYOBReader WritableStreamDefaultWriter ReadableStreamDefaultController
      ReadableByteStreamController WritableStreamDefaultController TransformStreamDefaultController CountQueuingStrategy
      ByteLengthQueuingStrategy
    ].map {|name| "DataCloneError: Failed to execute 'structuredClone' on 'Window': #{name} object could not be cloned." })
  end

  # (…a stream told by its brand, which only the polyfill's classes stamp: a page's object of a stream's slots, a
  # controller's back-reference to it too, is no stream, and so no transferable object at all — of a frame's realm or this)
  it "transfers no page's object of a stream's slots" do
    session.visit '/'
    out = probe(<<~JS)
      const fake = {}, writable = {}, transform = {};
      fake._readableStreamController = { _controlledReadableStream: fake };
      writable._writableStreamController = { _controlledWritableStream: writable };
      transform._transformStreamController = { _controlledTransformStream: transform };
      return [fake, writable, transform].map((o) => err(() => structuredClone(o, { transfer: [o] })));
    JS
    expect(out).to eq(%w[DataCloneError DataCloneError DataCloneError])
  end

  # (…a ReadableStream transferred within the agent is read through a pipe that releases its reader as it ends, as a
  # pipeTo does: the source no longer locked once drained — Chrome 158, Firefox 161)
  it 'unlocks a transferred stream once it is drained' do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const source = new ReadableStream({ start(c) { c.enqueue(1); c.close(); } });
      const moved = structuredClone(source, { transfer: [source] });
      const reader = moved.getReader();
      (async () => { const values = []; for (;;) { const r = await reader.read(); if (r.done) break; values.push(r.value); }
        await new Promise((r) => setTimeout(r, 0)); done([values, source.locked]); })();
    JS
    expect(got).to eq([[1], false])
  end

  # A WritableStream and a TransformStream are transferable as a ReadableStream is (Streams §8.2), a stream's chunks
  # crossing as structured-cloned messages over its cross-realm transform — to a worker and back, and within the realm,
  # a chunk read back a clone. Not transferred, or locked — a TransformStream's either side — each is a DataCloneError,
  # and a TransformStream transferred locks both its sides. Chrome 159 and Firefox 162, measured 2026-12-22: the same.
  it 'transfers a WritableStream and a TransformStream, refusing them untransferred or locked' do
    session.visit '/'
    out = probe(<<~JS)
      const locked = (s, lock) => { lock(s); return err(() => structuredClone(s, { transfer: [s] })); };
      const t = new TransformStream(), moved = structuredClone(t, { transfer: [t] });
      return [
        err(() => structuredClone(new WritableStream())), err(() => structuredClone(new TransformStream())),
        locked(new WritableStream(), (s) => s.getWriter()), locked(new TransformStream(), (s) => s.readable.getReader()),
        locked(new TransformStream(), (s) => s.writable.getWriter()),
        moved instanceof TransformStream, t.readable.locked, t.writable.locked
      ];
    JS
    expect(out).to eq(['DataCloneError', 'DataCloneError', 'DataCloneError', 'DataCloneError', 'DataCloneError', true, true, true])
  end

  # (…its pipe ReadableStreamPipeTo(…, false, false, false): no option read off Object.prototype, where a page's
  # `signal` would refuse the pipe and leave the stream read back empty; and a frame's stream, of another realm's
  # classes, transferred by its parent as its own is)
  it "pipes a transferred stream reading no option off Object.prototype, a frame's stream too" do
    session.visit '/'
    session.evaluate_script('new Promise((resolve) => (frames[0].document.readyState === "complete" ? resolve() : frames[0].onload = resolve))')
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], read = [], names = ['preventAbort', 'preventCancel', 'preventClose', 'signal'];
      for (const n of names) Object.defineProperty(Object.prototype, n, { get() { read.push(n); return n === 'signal' ? 'no signal' : undefined; }, configurable: true });
      const first = (stream) => stream.getReader().read().then((r) => r.value);
      const chunks = [];
      const F = frames[0];
      const source = new ReadableStream({ start(c) { c.enqueue('here'); c.close(); } });
      const framed = new F.ReadableStream({ start(c) { c.enqueue('framed'); c.close(); } });
      let closed;
      const sinkClosed = new Promise((resolve) => { closed = resolve; });
      const sink = new F.WritableStream({ write(chunk) { chunks.push(chunk); }, close() { closed(); } });
      const moved = structuredClone([source, framed, sink], { transfer: [source, framed, sink] });
      for (const n of names) delete Object.prototype[n];
      const writer = moved[2].getWriter();
      writer.write('to the frame');
      writer.close();
      Promise.all([first(moved[0]), first(moved[1]), sinkClosed]).then(([a, b]) => done([read, a, b, chunks]));
    JS
    expect(got).to eq([[], 'here', 'framed', ['to the frame']])
  end

  # (…and one of a frame since removed moved too, no error thrown, as Chrome 159 and Firefox 162 move it — the port listed
  # beside it moved with it — and its chunks piped on as Streams and Chrome pipe them, through this realm's cross-realm
  # transform: Firefox settles no read of it)
  it "transfers a removed frame's stream, its chunks read back" do
    session.visit '/'
    session.evaluate_script('new Promise((resolve) => (frames[0].document.readyState === "complete" ? resolve() : frames[0].onload = resolve))')
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const F = frames[0];
      const streams = [new F.ReadableStream({ start(c) { c.enqueue('kept'); c.close(); } }), new F.WritableStream(), new F.TransformStream()];
      document.querySelector('iframe').remove();
      const moved = streams.map((stream) => {
        const { port1 } = new MessageChannel();
        try {
          return structuredClone([stream, port1], { transfer: [stream, port1] });
        } catch (e) {
          return e.name;
        }
      });
      const reader = moved[0][0].getReader();
      reader.read().then((first) => reader.read().then((last) => {
        done([moved.map(([stream, port]) => [stream.constructor.name, port instanceof MessagePort]), first.value, last.done]);
      }));
    JS
    expect(got).to eq([[['ReadableStream', true], ['WritableStream', true], ['TransformStream', true]], 'kept', true])
  end

  it "carries a stream's chunks to a worker and back as clones" do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], chunks = [], w = new Worker('/streams.js'), sent = { n: 1 };
      const sink = new WritableStream({ write(chunk) { chunks.push(chunk); } });
      const source = new ReadableStream({ start(c) { c.enqueue(sent); c.close(); } });
      const read = (stream) => stream.getReader().read().then((r) => r.value);
      w.onmessage = async (e) => {
        const here = await read(structuredClone(source, { transfer: [source] }));
        done([chunks, await read(e.data), here !== sent && here.n]);
      };
      w.postMessage(sink, [sink]);
    JS
    expect(got).to eq([[{'n' => 1}, 'two'], 'from the worker', 1])
  end

  # (…a File two FileLists hold, and the value besides, is one object read back — HTML's one memory for the whole
  # value; Chrome 158 makes one per FileList, Firefox 161 one) — to a worker too
  it 'reads back one File for every FileList and the value that hold it' do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], f = new File(['shared'], 's.txt'), d1 = new DataTransfer(), d2 = new DataTransfer();
      d1.items.add(f);
      d2.items.add(f);
      d2.items.add(new File(['o'], 'o.txt'));
      const [a, b, c] = structuredClone([d1.files, d2.files, f]);
      const w = new Worker('/files.js');
      w.onmessage = (e) => done([a[0] === c, b[0] === c, b[0] instanceof File, b[1].name, e.data]);
      w.postMessage([d1.files, d2.files]);
    JS
    expect(got).to eq([true, true, true, 'o.txt', [true, true]])
  end

  # (…a transferred stream piped as the spec's pipe is: its source pulled once till the stream is read from, and nothing
  # of the source's reaching the stream once it is cancelled — no uncaught error in the reading realm)
  it "pulls a transferred stream's source as it is read, and stops at its cancel" do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], errors = [];
      addEventListener('error', (e) => errors.push(e.message));
      let pulls = 0;
      const lazy = new ReadableStream({ pull(c) { pulls++; c.enqueue(pulls); } }, { highWaterMark: 0 });
      structuredClone(lazy, { transfer: [lazy] });
      const source = new ReadableStream({ start(c) { c.enqueue(1); c.enqueue(2); } });
      const reader = structuredClone(source, { transfer: [source] }).getReader();
      reader.read().then(({ value }) => reader.cancel('bye').then(() => setTimeout(() => done([pulls, value, source.locked, errors]), 50)));
    JS
    expect(got).to eq([1, 1, false, []])
  end

  # (…a worker that closed itself holding a port's end lets what is posted to it go — what was posted before it took
  # the end, handed to it with the end and never read, too)
  it 'holds nothing for a port whose worker closed itself' do
    session.visit '/'
    partition = session.driver.browser.session_partition
    held = Capybara::Simulated::Native.structured_exports_held(partition)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], c = new MessageChannel(), w = new Worker('/hold.js');
      w.onmessage = () => setTimeout(() => { for (let i = 0; i < 5; i++) c.port1.postMessage(new Uint8Array(1 << 10)); setTimeout(done, 50); }, 50);
      w.postMessage(null, [c.port2]);
    JS
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], c = new MessageChannel(), w = new Worker('/hold.js');
      for (let i = 0; i < 5; i++) c.port1.postMessage(new Uint8Array(1 << 10));
      w.onmessage = () => setTimeout(done, 100);
      w.postMessage(null, [c.port2]);
    JS
    expect(poll_until { Capybara::Simulated::Native.structured_exports_held(partition) == held }).to be(true)
  end

  it "keeps a FileList's files the Files the value holds, and builds its descriptors as data" do
    session.visit '/'
    out = probe(<<~JS)
      const transfer = new DataTransfer();
      transfer.items.add(new File(['one'], 'a.txt'));
      const files = transfer.files, [list, file] = structuredClone([files, files[0]]);
      let called = 0;
      Object.defineProperty(Object.prototype, 'enumerable', { set() { called++; }, configurable: true });
      const own = Object.getOwnPropertyDescriptor(files, '0');
      delete Object.prototype.enumerable;
      return { same: list[0] === file, enumerable: own.enumerable, called };
    JS
    expect(out).to eq('same' => true, 'enumerable' => true, 'called' => 0)
  end

  it "clones a page's object whatever class string it claims, and reads a frame's message back in the frame" do
    session.visit '/'
    session.evaluate_script('new Promise((resolve) => (frames[0].document.readyState === "complete" ? resolve() : frames[0].onload = resolve))')
    out = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      class Spoof { get [Symbol.toStringTag]() { return 'Window'; } }
      const spoofed = structuredClone(new Spoof());
      createImageBitmap(new ImageData(1, 1)).then((bitmap) => {
        const stream = new ReadableStream({ start(c) { c.enqueue('chunk'); c.close(); } });
        frames[0].onmessage = (e) => e.data.stream.getReader().read().then(({ value }) => done({
          spoof:  Object.getPrototypeOf(spoofed) === Object.prototype,
          realm:  e.data instanceof frames[0].Object,
          bitmap: [e.data.bitmap instanceof frames[0].ImageBitmap, e.data.bitmap.width, bitmap.width],
          stream: [e.data.stream instanceof frames[0].ReadableStream, value, stream.locked]
        }));
        frames[0].postMessage({ n: 1, bitmap, stream }, '*', [bitmap, stream]);
      });
    JS
    # (…the stream's source drained by the pipe by the time its chunk is read, and so unlocked: Chrome 158, Firefox 161)
    expect(out).to eq('spoof' => true, 'realm' => true, 'bitmap' => [true, 1, 0], 'stream' => [true, 'chunk', false])
  end

  it "carries a value's Maps, Dates, cycles and shared references to a worker and back, its buffers moved" do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], w = new Worker('/echo.js');
      const shared = { n: 1 }, value = { map: new Map([['k', shared]]), at: new Date(5), shared, big: 2n ** 64n };
      value.self = value;
      const buffer = new Uint8Array([1, 2, 3]).buffer;
      w.onmessage = (e) => {
        const [back] = e.data;
        done({
          map:      back.map instanceof Map && back.map.get('k') === back.shared,
          date:     back.at instanceof Date && back.at.getTime(),
          cycle:    back.self === back,
          big:      String(back.big),
          buffer:   Array.from(new Uint8Array(back.buffer)),
          detached: buffer.detached
        });
      };
      value.buffer = buffer;
      w.postMessage(value, [buffer]);
    JS
    expect(got).to eq('map' => true, 'date' => 5, 'cycle' => true, 'big' => '18446744073709551616', 'buffer' => [1, 2, 3], 'detached' => true)
  end

  it "carries a large message to another window, and refuses in a worker in Chrome's words" do
    session.visit '/'
    refused = session.evaluate_async_script("new Worker('/refuse.js').onmessage = (e) => arguments[0](e.data);")
    session.execute_script("window.popup = window.open('/popup');")
    session.switch_to_window(session.windows.last)
    session.evaluate_script('window.got')
    session.switch_to_window(session.windows.first)
    session.execute_script("popup.postMessage(new Uint8Array(100000), '*'); popup.postMessage(new Uint8Array(10), '*');")
    session.switch_to_window(session.windows.last)
    got = session.evaluate_script('window.got')
    expect([got, refused]).to eq([[100_000, 10], "Failed to execute 'structuredClone' on 'WorkerGlobalScope': () => 1 could not be cloned."])
  end

  # A platform object no [Serializable] interface's that V8 refuses unasked — a legacy platform object, a window, a style
  # declaration: Proxies to V8 — refused in the words Chrome and Firefox have ("DOMRectList object could not be cloned."),
  # where V8's own named it by a class of the bindings' (`#<DOMRectList2>`); a page's own function or Proxy in V8's, as
  # Chrome has them.
  it 'refuses a legacy platform object by its interface' do
    session.visit '/'
    out = session.evaluate_script(<<~JS)
      (() => {
        const refusal = (f) => { try { f(); return 'cloned'; } catch (e) { return e.message; } };
        const values = {
          rects:   document.body.getClientRects(),
          nested:  {a: [1, new Map([[1, document.all]])]},
          window:  window,
          frame:   frames[0],
          style:   document.body.style,
          list:    document.querySelectorAll('p'),
          fn:      function f() {},
          proxy:   new Proxy({}, {}),
          // (…a page's Proxy refused by V8 without a trap run, a revoked one's too — "null", as Chrome 158 has it; an object V8
          // has no tag for named in its words, though a platform object comes after it)
          trap:    new Proxy({}, {getOwnPropertyDescriptor() { window.trapped = true; throw 1; }}),
          revoked: (() => { const r = Proxy.revocable({}, {}); r.revoke(); return r.proxy; })(),
          promise: {p: Promise.resolve(), w: window}
        };
        return Object.fromEntries(Object.entries(values).map(([k, v]) => [k, [refusal(() => postMessage(v, '*')), refusal(() => frames[0].postMessage(v, '*'))]]));
      })()
    JS
    expect(out.transform_values(&:uniq)).to eq(
      'rects'   => ['DOMRectList object could not be cloned.'],
      'nested'  => ['HTMLAllCollection object could not be cloned.'],
      'window'  => ['#<Window> could not be cloned.'],
      'frame'   => ['[object Window] could not be cloned.'],
      'style'   => ['CSSStyleProperties object could not be cloned.'],
      'list'    => ['NodeList object could not be cloned.'],
      'fn'      => ['function f() {} could not be cloned.'],
      'proxy'   => ['#<Object> could not be cloned.'],
      'trap'    => ['#<Object> could not be cloned.'],
      'revoked' => ['null could not be cloned.'],
      'promise' => ['#<Promise> could not be cloned.']
    )
    expect(session.evaluate_script('window.trapped')).to be_nil
  end

  # The WebAssembly JS API's serialization steps: a WebAssembly.Module shares its compiled module — the same module
  # read back, in any realm of the agent — but serialized for storage (an IndexedDB record) it is a DataCloneError.
  it 'shares a WebAssembly.Module, and refuses one for storage' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
        const m = new WebAssembly.Module(bytes);
        const c = structuredClone({m}).m;
        const f = new frames[0].Function('v', 'return structuredClone(v)')(m);
        return [c instanceof WebAssembly.Module, c !== m, WebAssembly.Module.exports(c).length,
                f instanceof frames[0].WebAssembly.Module];
      })()
    JS
    expect(got).to eq([true, true, 0, true])
    stored = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const open = indexedDB.open('wasm');
      open.onupgradeneeded = () => open.result.createObjectStore('s');
      open.onsuccess = () => {
        const store = open.result.transaction('s', 'readwrite').objectStore('s');
        try { store.put(new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])), 1); done('stored'); } catch (e) { done(e.name); }
      };
    JS
    expect(stored).to eq('DataCloneError')
  end

  # …and in Chrome's words, as each operation reports it.
  it 'refuses a WebAssembly.Module for storage in the words of the operation' do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      const words = [];
      try { history.pushState(m, '') } catch (e) { words.push(e.message) }
      const open = indexedDB.open('wasm-words');
      open.onupgradeneeded = () => open.result.createObjectStore('s');
      open.onsuccess = () => {
        const store = open.result.transaction('s', 'readwrite').objectStore('s');
        try { store.put(m, 1) } catch (e) { words.push(e.message) }
        done(words);
      };
    JS
    expect(got).to eq([
      "Failed to execute 'pushState' on 'History': A WebAssembly.Module can not be serialized for storage.",
      "Failed to execute 'put' on 'IDBObjectStore': A WebAssembly.Module can not be serialized for storage."
    ])
  end

  # The WebAssembly JS API's deserialization steps: a module is read back in the agent cluster it was serialized in
  # alone — a frame of another site's, or of an opaque origin, gets a `messageerror` (Chrome: 127.0.0.1 → localhost, and
  # a sandboxed frame), one of the same site the module, its origin another or not.
  it "posts a WebAssembly.Module to a frame of the agent cluster alone", :every_host_local do
    frames_app = lambda do |env|
      case env['PATH_INFO']
      when '/child'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><script>
            addEventListener('message', (e) => parent.postMessage('message ' + (e.data instanceof WebAssembly.Module), '*'));
            addEventListener('messageerror', (e) => parent.postMessage('messageerror ' + e.data, '*'));
          </script>
        HTML
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><script>window.got = []; addEventListener('message', (e) => got.push(e.data));</script>
          <iframe id="same" src="/child"></iframe><iframe id="sibling" src="http://other.example.com/child"></iframe>
          <iframe id="other" src="http://www.other.test/child"></iframe>
          <iframe id="opaque" sandbox="allow-scripts" src="/child"></iframe>
        HTML
      end
    end
    s = simulated_session(frames_app)
    s.visit '/'
    s.execute_script(<<~JS)
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      for (const id of ['same', 'sibling', 'other', 'opaque']) document.getElementById(id).contentWindow.postMessage(m, '*');
    JS
    poll_until { s.evaluate_script('got.length') == 4 }

    expect(s.evaluate_script('got').sort).to eq(['message true', 'message true', 'messageerror null', 'messageerror null'])
  end

  # …keyed by ORIGIN in a cross-origin isolated group (HTML "obtain a similar-origin window agent"): a same-site frame of
  # another origin is another agent cluster there.
  it 'keys the agent cluster by origin in a cross-origin isolated page' do
    isolated = {
      'cross-origin-opener-policy'   => 'same-origin',
      'cross-origin-embedder-policy' => 'require-corp',
      'cross-origin-resource-policy' => 'cross-origin'
    }
    coi_app = lambda do |env|
      case env['PATH_INFO']
      when '/child'
        [200, {'content-type' => 'text/html', **isolated}, [<<~HTML]]
          <!doctype html><script>
            addEventListener('message', (e) => parent.postMessage('message ' + (e.data instanceof WebAssembly.Module), '*'));
            addEventListener('messageerror', () => parent.postMessage('messageerror', '*'));
          </script>
        HTML
      else
        [200, {'content-type' => 'text/html', **isolated}, [<<~HTML]]
          <!doctype html><script>window.got = []; addEventListener('message', (e) => got.push(e.data));</script>
          <iframe id="same" src="/child"></iframe><iframe id="sibling" src="http://other.example.com/child"></iframe>
        HTML
      end
    end
    s = simulated_session(coi_app, mode: :simulated_external_network)
    s.visit '/'
    expect(s.evaluate_script('crossOriginIsolated')).to be(true)
    s.execute_script(<<~JS)
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      for (const id of ['same', 'sibling']) document.getElementById(id).contentWindow.postMessage(m, '*');
    JS
    poll_until { s.evaluate_script('got.length') == 2 }

    expect(s.evaluate_script('got').sort).to eq(['message true', 'messageerror'])
  end

  # …and so is a SharedArrayBuffer's memory, read back in the agent cluster it was serialized in alone (HTML
  # StructuredDeserialize: another's a DataCloneError, the message's `messageerror`).
  it 'shares a SharedArrayBuffer with the agent cluster it was serialized in alone' do
    isolated = {
      'cross-origin-opener-policy'   => 'same-origin',
      'cross-origin-embedder-policy' => 'require-corp',
      'cross-origin-resource-policy' => 'cross-origin'
    }
    coi_app = lambda do |env|
      case env['PATH_INFO']
      when '/child'
        [200, {'content-type' => 'text/html', **isolated}, [<<~HTML]]
          <!doctype html><script>
            addEventListener('message', (e) => { new Int32Array(e.data)[0] = 7; parent.postMessage('message', '*'); });
            addEventListener('messageerror', () => parent.postMessage('messageerror', '*'));
          </script>
        HTML
      else
        [200, {'content-type' => 'text/html', **isolated}, [<<~HTML]]
          <!doctype html><script>window.got = []; addEventListener('message', (e) => got.push(e.data));</script>
          <iframe id="same" src="/child"></iframe><iframe id="sibling" src="http://other.example.com/child"></iframe>
        HTML
      end
    end
    s = simulated_session(coi_app, mode: :simulated_external_network)
    s.visit '/'
    s.execute_script(<<~JS)
      window.sab = new SharedArrayBuffer(8);
      for (const id of ['same', 'sibling']) document.getElementById(id).contentWindow.postMessage(sab, '*');
    JS
    poll_until { s.evaluate_script('got.length') == 2 }

    expect(s.evaluate_script('[got.sort(), new Int32Array(sab)[0]]')).to eq([%w[message messageerror], 7])
  end

  # …in its browsing context group alone (HTML keeps an agent cluster map per group): a pop-up opened with an opener
  # shares the page's, one opened `noopener` is a group of its own — its BroadcastChannel gets a `messageerror`.
  it 'shares a WebAssembly.Module with a pop-up of its browsing context group alone' do
    popup_app = lambda do |env|
      case env['PATH_INFO']
      when '/popup'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><script>
            const report = new BroadcastChannel('report'), wasm = new BroadcastChannel('wasm');
            const who = location.search.slice(1);
            wasm.onmessage = (e) => report.postMessage(who + ' message ' + (e.data instanceof WebAssembly.Module));
            wasm.onmessageerror = () => report.postMessage(who + ' messageerror');
            report.postMessage(who + ' ready');
          </script>
        HTML
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><script>window.got = []; new BroadcastChannel("report").onmessage = (e) => got.push(e.data);</script>']]
      end
    end
    s = simulated_session(popup_app)
    s.visit '/'
    s.execute_script("window.open('/popup?opener'); window.open('/popup?noopener', '', 'noopener')")
    poll_until { s.evaluate_script('got.length') == 2 }
    s.execute_script("new BroadcastChannel('wasm').postMessage(new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])))")
    # (…each pop-up's event loop run as the page's is waited on, no command sent to it)
    poll_until { s.evaluate_script('got.length') == 4 }

    expect(s.evaluate_script('got').sort).to eq(['noopener messageerror', 'noopener ready', 'opener message true', 'opener ready'])
  end

  # …and over a MessagePort whose other end a frame of another site holds, read back in THAT frame's realm (Chrome:
  # "port messageerror").
  it 'posts a WebAssembly.Module over a port to the agent cluster of the realm holding its other end', :every_host_local do
    port_app = lambda do |env|
      case env['PATH_INFO']
      when '/child'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><script>
            onmessage = (e) => {
              const port = e.ports[0];
              port.onmessage = (m) => parent.postMessage('port message ' + (m.data instanceof WebAssembly.Module), '*');
              port.onmessageerror = (m) => parent.postMessage('port messageerror ' + m.data, '*');
              parent.postMessage('port ready', '*');
            };
          </script>
        HTML
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><script>window.got = []; addEventListener('message', (e) => got.push(e.data));</script>
          <iframe id="same" src="/child"></iframe><iframe id="other" src="http://www.other.test/child"></iframe>
        HTML
      end
    end
    s = simulated_session(port_app)
    s.visit '/'
    s.execute_script(<<~JS)
      window.channels = {};
      for (const id of ['same', 'other']) {
        channels[id] = new MessageChannel();
        document.getElementById(id).contentWindow.postMessage('take', '*', [channels[id].port2]);
      }
    JS
    poll_until { s.evaluate_script('got.length') == 2 }
    s.execute_script(<<~JS)
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      for (const id of ['same', 'other']) channels[id].port1.postMessage(m);
    JS
    poll_until { s.evaluate_script('got.length') == 4 }

    expect(s.evaluate_script('got').sort).to eq(['port message true', 'port messageerror null', 'port ready', 'port ready'])
    # (…one posted BEFORE the port went to the frame too: it is read as its task runs, by the realm holding the port then
    # — Chrome: "port messageerror")
    s.execute_script(<<~JS)
      got.length = 0;
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      for (const id of ['same', 'other']) {
        const channel = new MessageChannel();
        channel.port1.postMessage(m);
        document.getElementById(id).contentWindow.postMessage('take', '*', [channel.port2]);
      }
    JS
    poll_until { s.evaluate_script('got.length') == 4 }

    expect(s.evaluate_script('got').sort).to eq(['port message true', 'port messageerror null', 'port ready', 'port ready'])
  end

  # …and to another isolate with its compiled module (clone.rs `structuredExport`): a dedicated worker, of its owner's
  # agent cluster, reads it back and posts it home; a shared worker, an agent cluster of its own, gets a `messageerror`
  # (WPT wasm/serialization/module window-sharedworker-failure).
  it 'carries a WebAssembly.Module to a dedicated worker and back, and not to a shared one' do
    worker_app = lambda do |env|
      case env['PATH_INFO']
      when '/shared.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          onconnect = (e) => {
            const port = e.ports[0];
            port.onmessage = () => port.postMessage('message');
            port.onmessageerror = () => port.postMessage('messageerror');
          };
        JS
      else app.call(env)
      end
    end
    s = simulated_session(worker_app)
    s.visit '/'
    s.execute_script(<<~JS)
      window.got = [];
      const m = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
      const w = new Worker('/echo.js');
      w.onmessage = (e) => got.push('dedicated ' + (e.data[0].m instanceof WebAssembly.Module && e.data[0].m !== m));
      w.postMessage({m});
      const shared = new SharedWorker('/shared.js');
      shared.port.onmessage = (e) => got.push('shared ' + e.data);
      shared.port.postMessage({m});
    JS
    poll_until { s.evaluate_script('got.length') == 2 }

    expect(s.evaluate_script('got').sort).to eq(['dedicated true', 'shared messageerror'])
  end

  # A DataCloneError a page's getter throws as the value is read goes on as it was thrown — not put in the words of the
  # operation, as one the clone throws of its own is (HTML's StructuredSerializeInternal "?"; Chrome all four, Firefox but
  # `pushState`; csim-bench misc52 `dce`).
  it "lets a page's own DataCloneError through as it was thrown" do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const own = new DOMException('mine', 'DataCloneError'), v = {get a() { throw own; }}, frame = frames[0];
        const caught = (f) => { try { f(); return 'none'; } catch (e) { return e === own || e.message; } };
        return [
          caught(() => structuredClone(v)),
          caught(() => history.pushState(v, '')),
          caught(() => frame.postMessage(v, '*')),
          caught(() => new MessageChannel().port1.postMessage(v)),
          caught(() => structuredClone(() => 1))
        ];
      })()
    JS
    expect(got).to eq([true, true, true, true, "Failed to execute 'structuredClone' on 'Window': () => 1 could not be cloned."])
  end
end
