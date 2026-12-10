require_relative 'spec_helper'
require 'zlib'
require_relative 'support/session_teardown'

# A response's content codings are undone before any consumer reads its body (Fetch "handle content codings",
# content_coding.rs): Brotli as gzip and deflate are, codings stacked in a header undone last first, one not decoded here
# left as it came — and a body that is no stream of its coding is a network error (Chrome: br → "hello", "deflate,
# gzip" → the text, a bad gzip body → fetch() rejects with a TypeError, an unknown coding → the raw bytes).
RSpec.describe 'content codings' do
  let(:app) {
    # (…"hello" as the reference Brotli encoder writes it)
    brotli_hello = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03].pack('C*')
    lambda {|env|
      text = {'content-type' => 'text/plain'}
      case env['PATH_INFO']
      when '/br'    then [200, text.merge('content-encoding' => 'br'), [brotli_hello]]
      when '/stack' then [200, text.merge('content-encoding' => 'deflate, gzip'), [Zlib.gzip(Zlib.deflate('stacked'))]]
      when '/bad'   then [200, text.merge('content-encoding' => 'gzip'), ['not gzip']]
      when '/other' then [200, text.merge('content-encoding' => 'zstd-x'), ['raw']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']]
      end
    }
  }

  it 'decodes every coding a browser takes, leaves another as it came, and fails a body that does not decode' do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[arguments.length - 1];
      (async () => {
        const out = {};
        for (const path of ['/br', '/stack', '/bad', '/other']) {
          try { out[path] = await (await fetch(path)).text(); } catch (e) { out[path] = e.name; }
        }
        return out;
      })().then(done);
    JS

    expect(got).to eq('/br' => 'hello', '/stack' => 'stacked', '/bad' => 'TypeError', '/other' => 'raw')
  end
end
