# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CompressionStream and DecompressionStream (the Compression Standard), over native contexts (compression_streams.rs, whose
# own tests hold the formats byte by byte). The figures are Chrome 159's and Firefox 162's alike, but where one says
# otherwise.
RSpec.describe 'Compression streams' do
  let(:session) {
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>']] })
    s.visit('/')
    s
  }

  # `body` run with: `through(stream, chunks)`, what comes out of `stream` as `chunks` are written and it is closed — its
  # bytes, or, where it fails, those before the failure and the error's name — and what each write and the close came to;
  # `compress(text, format)`.
  def run(body)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const through = async (stream, chunks) => {
        const writer = stream.writable.getWriter(), reader = stream.readable.getReader(), out = [];
        const outcomes = chunks.map((c) => writer.write(c)).concat(writer.close()).map((p) => p.then(() => 'ok', (e) => e.name));
        try {
          for (let r = await reader.read(); !r.done; r = await reader.read()) out.push(...r.value);
        } catch (e) { out.push(e.name); }
        return [out, await Promise.all(outcomes)];
      };
      const compress = async (text, format) =>
        new Uint8Array((await through(new CompressionStream(format), [new TextEncoder().encode(text)]))[0]);
      (async () => { #{body} })().then(done, (e) => done(`${e.name}: ${e.message}`));
    JS
  end

  # (…brotli's bytes Firefox's, Chrome having none)
  it 'compresses as the browsers do, byte for byte, and decompresses it' do
    got = run(<<~JS)
      const hex = (bytes) => [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
      const out = {};
      for (const format of ['deflate', 'deflate-raw', 'gzip', 'brotli']) {
        const bytes = await compress('hello hello hello', format);
        const back = new Blob([bytes]).stream().pipeThrough(new DecompressionStream(format));
        out[format] = [hex(bytes), await new Response(back).text()];
      }
      return out;
    JS
    expect(got).to eq(
      'deflate'     => ['789ccb48cdc9c957c84090003a2e067d', 'hello hello hello'],
      'deflate-raw' => ['cb48cdc9c957c8409000', 'hello hello hello'],
      'gzip'        => ['1f8b0800000000000003cb48cdc9c957c84090008088f9e511000000', 'hello hello hello'],
      'brotli'      => ['1b1000f88d946ede445586966c206f014f1c601c', 'hello hello hello']
    )
  end

  it 'refuses a format it has not, and is constructed with one' do
    got = run(<<~JS)
      const error = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
      return [
        ...['GZIP', 'zstd', 'br', 'Brotli'].map((format) => error(() => new DecompressionStream(format))),
        error(() => new CompressionStream()),
        error(() => CompressionStream('gzip')),
        String(new CompressionStream('gzip')),
        Object.keys(CompressionStream.prototype)
      ];
    JS
    expect(got).to eq([*(['TypeError'] * 6), '[object CompressionStream]', %w[readable writable]])
  end

  it 'gives what came before the end of the stream, then a TypeError for what comes after' do
    got = run(<<~JS)
      const bytes = await compress('ab', 'gzip'), decompress = (...chunks) => through(new DecompressionStream('gzip'), chunks);
      const twice = new Uint8Array([...bytes, ...bytes]);
      return [await decompress(bytes, new Uint8Array(0)), await decompress(twice), await decompress(bytes, new Uint8Array(1))];
    JS
    expect(got).to eq([
      [[97, 98], %w[ok ok ok]],
      [[97, 98, 'TypeError'], %w[TypeError TypeError]],
      [[97, 98, 'TypeError'], %w[ok TypeError TypeError]]
    ])
  end

  # (…a header judged two bytes at a time, as zlib reads it: one wrong byte is not one yet)
  it 'errors as a stream cut short closes, and at a chunk that is corrupt' do
    got = run(<<~JS)
      const bytes = await compress('ab', 'gzip'), decompress = (...chunks) => through(new DecompressionStream('gzip'), chunks);
      const wrong = Uint8Array.from(bytes);
      wrong[wrong.length - 6] ^= 1;
      return [
        await decompress(bytes.slice(0, -1)), await decompress(), await decompress(wrong),
        await decompress(new Uint8Array([1])), await decompress(new Uint8Array([1, 0]))
      ];
    JS
    expect(got).to eq([
      [[97, 98, 'TypeError'], %w[ok TypeError]],
      [['TypeError'], %w[TypeError]],
      [['TypeError'], %w[TypeError TypeError]],
      [['TypeError'], %w[ok TypeError]],
      [['TypeError'], %w[TypeError TypeError]]
    ])
  end

  # (…a copy of what came before the output's start, which is nothing)
  it 'errors at a reference to bytes there are none of' do
    got = run(<<~JS)
      return through(new DecompressionStream('deflate-raw'), [new Uint8Array([0x4b, 0x04, 0xa2, 0, 0])]);
    JS
    expect(got).to eq([['TypeError'], %w[TypeError TypeError]])
  end

  it 'takes any BufferSource, and no other chunk' do
    got = run(<<~JS)
      const shared = new WebAssembly.Memory({initial: 1, maximum: 1, shared: true}).buffer;
      const length = async (chunk) => {
        const bytes = new Uint8Array((await through(new CompressionStream('deflate'), [chunk]))[0]);
        const [out] = await through(new DecompressionStream('deflate'), [bytes]);
        return out.at(-1) === 'TypeError' ? 'TypeError' : out.length;
      };
      const out = [];
      for (const chunk of [new ArrayBuffer(3), new DataView(new ArrayBuffer(4), 1), new Float64Array(2), shared, new Uint8Array(shared), 'abc', [1], null, undefined]) {
        out.push(await length(chunk).catch((e) => e.name));
      }
      return out;
    JS
    expect(got).to eq([3, 3, 16, *(['TypeError'] * 6)])
  end

  it 'takes a write only as its output is read' do
    got = run(<<~JS)
      const stream = new CompressionStream('gzip'), writer = stream.writable.getWriter();
      let written = false;
      writer.write(new Uint8Array(4)).then(() => { written = true; });
      await new Promise((resolve) => setTimeout(resolve, 20));
      const before = written;
      await stream.readable.getReader().read();
      await new Promise((resolve) => setTimeout(resolve));
      return [before, written, writer.desiredSize];
    JS
    expect(got).to eq([false, true, 1])
  end

  # (…a zlib stream's and a gzip member's as the first chunk is written, an empty one too; raw DEFLATE has none)
  it 'gives a header as soon as it is written to' do
    got = run(<<~JS)
      const out = [];
      for (const format of ['deflate', 'gzip', 'deflate-raw']) {
        const stream = new CompressionStream(format), reader = stream.readable.getReader(), writer = stream.writable.getWriter();
        writer.write(new Uint8Array(0));
        out.push(await Promise.race([
          reader.read().then((r) => [...r.value]),
          new Promise((resolve) => setTimeout(() => resolve('none yet'), 50))
        ]));
      }
      return out;
    JS
    expect(got).to eq([[0x78, 0x9c], [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3], 'none yet'])
  end

  # (…Chrome's of a decompressed one are of 64 KiB)
  it 'gives a large chunk in pieces of 16 KiB' do
    got = run(<<~JS)
      const sizes = async (stream, chunk) => {
        const writer = stream.writable.getWriter(), reader = stream.readable.getReader(), out = [];
        writer.write(chunk);
        writer.close();
        for (let r = await reader.read(); !r.done; r = await reader.read()) out.push(r.value.length);
        return out;
      };
      const noise = crypto.getRandomValues(new Uint8Array(40000));
      return [
        (await sizes(new CompressionStream('deflate-raw'), noise)).slice(0, 2),
        await sizes(new DecompressionStream('gzip'), new Uint8Array(await new Response(new Blob([noise]).stream().pipeThrough(new CompressionStream('gzip'))).arrayBuffer()))
      ];
    JS
    expect(got).to eq([[16_384, 16_384], [16_384, 16_384, 7232]])
  end

  it 'calls nothing a page replaced' do
    got = run(<<~JS)
      const called = [];
      const {prototype} = FinalizationRegistry;
      for (const name of ['register', 'unregister']) prototype[name] = () => { called.push(name); };
      const {readable} = new TransformStream({start: (controller) => { Object.getPrototypeOf(controller).enqueue = () => { called.push('enqueue'); }; }});
      const text = new Blob(['hello']).stream()
        .pipeThrough(new CompressionStream('gzip')).pipeThrough(new DecompressionStream('gzip'))
        .pipeThrough(new TextDecoderStream()).pipeThrough(new TextEncoderStream());
      return [await new Response(text).text(), called];
    JS
    expect(got).to eq(['hello', []])
  end

  it 'is there in a worker' do
    got = run(<<~JS)
      const worker = new Worker(URL.createObjectURL(new Blob([`
        new Response(new Blob(['in a worker']).stream().pipeThrough(new CompressionStream('gzip')).pipeThrough(new DecompressionStream('gzip')))
          .text().then(postMessage);
      `])));
      return new Promise((resolve) => { worker.onmessage = (e) => resolve(e.data); });
    JS
    expect(got).to eq('in a worker')
  end
end
