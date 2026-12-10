require_relative 'spec_helper'
require 'zlib'
require 'tmpdir'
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
      html = {'content-type' => 'text/html'}
      case env['PATH_INFO']
      when '/br'    then [200, text.merge('content-encoding' => 'br'), [brotli_hello]]
      when '/stack' then [200, text.merge('content-encoding' => 'deflate, gzip'), [Zlib.gzip(Zlib.deflate('stacked'))]]
      when '/bad'   then [200, text.merge('content-encoding' => 'gzip'), ['not gzip']]
      when '/other' then [200, text.merge('content-encoding' => 'zstd-x'), ['raw']]
      when '/page'  then [200, html.merge('content-encoding' => 'gzip'), [Zlib.gzip('<!DOCTYPE html><p id="got">unzipped</p>')]]
      when '/sniff' then [200, {'content-encoding' => 'gzip'}, [Zlib.gzip('<!DOCTYPE html><p id="got">sniffed</p>')]]
      when '/broken' then [200, html.merge('content-encoding' => 'gzip'), ['<p id="got">not gzip</p>']]
      when '/declared' then [200, {'content-type' => 'application/octet-stream', 'content-encoding' => 'gzip', 'content-disposition' => 'attachment; filename="declared.bin"'}, [Zlib.gzip('payload')]]
      when '/sniffed' then [200, {'content-encoding' => 'gzip'}, [Zlib.gzip("\x00\x01binary".b)]]
      when '/framed' then [200, html, ['<!DOCTYPE html><iframe src="/page"></iframe><iframe src="/broken"></iframe>']]
      else [200, html, ['<!DOCTYPE html><html><body></body></html>']]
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

  # …but a download is saved as its bytes came, whether its response declared it one or the type its decoded bytes sniff
  # as made it one (binary data: MIME Sniffing).
  it 'saves a download as it came, sniffed or declared' do
    Dir.mktmpdir do |dir|
      prev = ENV['CSIM_DOWNLOADS_DIR']
      ENV['CSIM_DOWNLOADS_DIR'] = dir
      session = simulated_session(app)
      session.visit '/declared'
      session.visit '/sniffed'
      expect(%w[declared.bin sniffed].map {|f| Zlib.gunzip(File.binread(File.join(dir, f))).b }).to eq(['payload', "\x00\x01binary".b])
    ensure
      ENV['CSIM_DOWNLOADS_DIR'] = prev
    end
  end

  # …a navigation's document's too, before its type is sniffed from its first bytes — and one that does not decode a
  # network error, its error document at the URL (Chrome's ERR_CONTENT_DECODING_FAILED, Firefox's "Content Encoding
  # Error"), a page's and a frame's alike.
  it "decodes a navigation's document, and fails one that does not decode" do
    session = simulated_session(app)
    session.visit '/page'
    expect(session).to have_css('#got', text: 'unzipped')
    session.visit '/sniff'
    expect(session).to have_css('#got', text: 'sniffed')
    session.visit '/broken'
    expect(session.status_code).to eq(0)
    expect(session).to have_no_css('#got')
    session.visit '/framed'
    session.within_frame(0) { expect(session).to have_css('#got', text: 'unzipped') }
    session.within_frame(1) do
      expect(session).to have_no_css('#got')
      expect(session.evaluate_script('[location.pathname, origin]')).to eq(['/broken', 'null'])
    end
  end
end
