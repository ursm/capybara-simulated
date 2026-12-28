require_relative 'spec_helper'
require 'zlib'
require 'tmpdir'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A response's content codings are undone before any consumer reads its body (Fetch "handle content codings",
# content_coding.rs): Brotli and Zstandard as gzip and deflate are, codings stacked in a header undone last first, one
# not decoded here left as it came — and a body that is no stream of its coding is a network error (Chrome: br →
# "hello", zstd → "hello", "deflate, gzip" → the text, a bad gzip body → fetch() rejects with a TypeError, a zstd frame
# followed by bytes that begin none too — Firefox alike — an unknown coding → the raw bytes).
RSpec.describe 'content codings' do
  let(:app) {
    # (…"hello" as the reference Brotli encoder writes it)
    brotli_hello = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03].pack('C*')
    # (…and as Python's `compression.zstd` writes it, a frame with its checksum)
    zstd_hello = ['28b52ffd240529000068656c6c6fa36d9f88'].pack('H*')
    lambda {|env|
      text = {'content-type' => 'text/plain'}
      html = {'content-type' => 'text/html'}
      case env['PATH_INFO']
      when '/br'    then [200, text.merge('content-encoding' => 'br'), [brotli_hello]]
      when '/zstd'  then [200, text.merge('content-encoding' => 'zstd'), [zstd_hello]]
      when '/zstd-trailed' then [200, text.merge('content-encoding' => 'zstd'), [zstd_hello + 'garbage!']]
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

  # A body that is no whole stream, by how much of one it is: as Chrome 159 and Firefox 162 have it (2026-12-28).
  it 'fails a body by the bytes that are wrong in it, however few come' do
    raw    = Zlib::Deflate.new(Zlib::DEFAULT_COMPRESSION, -Zlib::MAX_WBITS).deflate('hello', Zlib::FINISH)
    bodies = {
      'gzip'    => {"\x1F" => '', "\x1F\x8B" => '', "\x1F\x8B\x08" => '', "\0" => nil, "\x1F\x8B\x07" => nil, "\x1F\x8B\x07\0" => nil, "\x1F\x8B\0\0" => nil},
      # (…raw DEFLATE, which both read as a zlib stream that lacks its header: four bytes after it are its checksum)
      'deflate' => {raw => 'hello', "#{raw}abc" => 'hello', "#{raw}abcd" => nil, "#{raw}garbage" => nil, "#{Zlib.deflate('hello')}garbage" => 'hello'}
    }.flat_map {|coding, cases| cases.map {|bytes, text| [coding, bytes.b, text] } }
    session = simulated_session(lambda {|env|
      coding, bytes, = bodies[env['PATH_INFO'].delete_prefix('/').to_i] if env['PATH_INFO'].match?(/\d/)
      coding ? [200, {'content-type' => 'text/plain', 'content-encoding' => coding}, [bytes]] : [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html>']]
    })
    session.visit '/'
    got = session.evaluate_script("Promise.all([...Array(#{bodies.size}).keys()].map((n) => fetch('/' + n).then((r) => r.text()).catch((e) => e.name)))")
    expect(got).to eq(bodies.map {|_, _, text| text || 'TypeError' })
  end

  it 'decodes every coding a browser takes, leaves another as it came, and fails a body that does not decode' do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[arguments.length - 1];
      (async () => {
        const out = {};
        for (const path of ['/br', '/zstd', '/zstd-trailed', '/stack', '/bad', '/other']) {
          try { out[path] = await (await fetch(path)).text(); } catch (e) { out[path] = e.name; }
        }
        return out;
      })().then(done);
    JS

    expect(got).to eq(
      '/br'           => 'hello',
      '/zstd'         => 'hello',
      '/zstd-trailed' => 'TypeError',
      '/stack'        => 'stacked',
      '/bad'          => 'TypeError',
      '/other'        => 'raw'
    )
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

  # An event stream's body is decoded as it comes, each event dispatched as its bytes arrive, not once the stream ends
  # (Chrome: a gzip `text/event-stream` flushed event by event delivers each at once); and a hijacked response's body is
  # decoded as any response's is.
  ContentCodingStreamBody = Struct.new(:release) {
    def each
      gz = Zlib::Deflate.new(Zlib::DEFAULT_COMPRESSION, 16 + Zlib::MAX_WBITS)
      yield gz.deflate("data: one\n\n", Zlib::SYNC_FLUSH)
      release.pop
      yield gz.deflate("data: two\n\n", Zlib::FINISH)
    end
  }

  it "decodes an event stream's body as it comes, and a hijacked response's" do
    release = Queue.new
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/stream'
        [200, {'content-type' => 'text/event-stream', 'content-encoding' => 'gzip'}, ContentCodingStreamBody.new(release)]
      when '/poll'
        next [200, {}, ['']] unless env['rack.hijack?']
        io   = env['rack.hijack'].call
        body = Zlib.gzip('held')
        Thread.new do
          io.write("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: #{body.bytesize}\r\n\r\n#{body}")
          io.close
        end
        [-1, {}, []]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']]
      end
    })
    session.visit '/'
    session.execute_script(<<~JS)
      window.__got = [];
      const source = new EventSource('/stream');
      source.onmessage = (e) => { __got.push(e.data); if (e.data === 'two') source.close(); };
      const x = new XMLHttpRequest();
      x.open('GET', '/poll');
      x.onload = () => __got.push('xhr:' + x.responseText);
      x.send();
    JS
    expect(poll_until { session.evaluate_script('__got.slice().sort()').then {|got| got if got.size == 2 } }).to eq(%w[one xhr:held])
    release << true
    expect(poll_until { session.evaluate_script('__got.length == 3') }).to be(true)
    expect(session.evaluate_script('__got[2]')).to eq('two')
  end

  # …and a zstd one's within its frame, each block's content out as the block arrives — not a window's worth held until
  # the frame ends (Chrome and Firefox: libzstd's streaming decoder). Raw blocks under a frame header that declares an
  # 8 MB window and no content size, the frame's last block held back.
  ContentCodingZstdStreamBody = Struct.new(:release) {
    def each
      yield ['28b52ffd0068'].pack('H*') + block("data: one\n\n", last: false)
      release.pop
      yield block("data: two\n\n", last: true)
    end

    # (…a Raw_Block: its three-byte header — Last_Block, Block_Type 0, Block_Size — and its bytes as they are, RFC 8878
    # §3.1.1.2)
    def block(bytes, last:)
      [bytes.bytesize << 3 | (last ? 1 : 0)].pack('V')[0, 3] + bytes
    end
  }

  it "decodes a zstd event stream's blocks as they come, within one frame" do
    release = Queue.new
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/stream'
        [200, {'content-type' => 'text/event-stream', 'content-encoding' => 'zstd'}, ContentCodingZstdStreamBody.new(release)]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']]
      end
    })
    session.visit '/'
    session.execute_script(<<~JS)
      window.__got = [];
      const source = new EventSource('/stream');
      source.onmessage = (e) => { __got.push(e.data); if (e.data === 'two') source.close(); };
    JS
    expect(poll_until { session.evaluate_script('__got.length == 1 && __got') }).to eq(%w[one])
    release << true
    expect(poll_until { session.evaluate_script('__got.length == 2 && __got') }).to eq(%w[one two])
  end

  # …and one whose bytes stop decoding ends there, a network error: the source reconnects (HTML "reestablish the
  # connection"), the events it decoded before dispatched.
  ContentCodingBrokenBody = Struct.new(:release) {
    def each
      yield Zlib::Deflate.new(Zlib::DEFAULT_COMPRESSION, 16 + Zlib::MAX_WBITS).deflate("data: one\n\n", Zlib::SYNC_FLUSH)
      release.pop
      # (…a DEFLATE block of the reserved type)
      yield "\xFF\xFF\xFF\xFF".b
    end
  }

  it 'reconnects an event stream whose body stops decoding' do
    release = Queue.new
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/stream'
        [200, {'content-type' => 'text/event-stream', 'content-encoding' => 'gzip'}, ContentCodingBrokenBody.new(release)]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']]
      end
    })
    session.visit '/'
    session.execute_script(<<~JS)
      window.__got = [];
      const source = new EventSource('/stream');
      source.onmessage = (e) => __got.push(e.data);
      source.onerror = () => { __got.push('error:' + source.readyState); source.close(); };
    JS
    expect(poll_until { session.evaluate_script('__got.length == 1 && __got') }).to eq(%w[one])
    release << true
    expect(poll_until { session.evaluate_script('__got.length == 2 && __got') }).to eq(%w[one error:0])
  end
end
