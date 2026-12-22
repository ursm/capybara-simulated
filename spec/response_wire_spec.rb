# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A response as the host hands it to the realm that asked for it (response_wire.rs).
RSpec.describe 'Native.response_wire' do
  let(:native) { Capybara::Simulated::Native }

  def wire(status, headers, body = '', **options) = native.response_wire(status, headers, body, 'http://app/x', options)

  it "gives a response its status code's reason phrase, as an HTTP/1.1 server in front of the app would" do
    expect(wire(200, {})['statusText']).to eq('OK')
    expect(wire(404, {})['statusText']).to eq('Not Found')
    expect(wire(299, {})['statusText']).to eq('')
  end

  it "gives one that came with a status line that line's reason — none where it had none, HTTP/2's" do
    custom = wire(200, {'x-a' => '1'}, status_text: 'HELLO')
    expect(custom.values_at('statusText', 'headers')).to eq(['HELLO', {'x-a' => '1'}])
    expect(wire(200, {}, status_text: '')['statusText']).to eq('')
    expect(wire(200, {}, status_text: "a\0b")).to be_nil
  end

  # (…its bytes isomorphic-decoded, as a header value's: the UTF-8 of `café` its four bytes' five code points, a Latin-1
  # byte its own — the string's encoding none of its business)
  it 'reads a reason phrase as its bytes, each the code point it is' do
    expect(wire(200, {}, status_text: "caf\xC3\xA9".b)['statusText']).to eq('cafÃ©')
    expect(wire(200, {}, status_text: 'café')['statusText']).to eq('cafÃ©')
    expect(wire(200, {}, status_text: "\xE9".b)['statusText']).to eq('é')
  end

  it 'reads a header value as its fields combined, each byte the code point it is' do
    headers = wire(200, {'X-A' => [' 1 ', '2'], 'x-b' => "caf\xC3\xA9".b, 'x-c' => "\xE9".b})['headers']
    expect(headers).to eq('X-A' => '1, 2', 'x-b' => 'cafÃ©', 'x-c' => 'é')
  end

  it 'is a network error where a header value holds a NUL' do
    expect(wire(200, {'x-a' => "a\0b"})).to be_nil
  end

  it "leaves an ASCII text body's bytes off beside its text, and carries any other's" do
    ascii = wire(200, {'Content-Type' => 'text/plain'}, 'abc')
    expect(ascii.values_at('body', 'body_bytes', 'bytes', 'encoded')).to eq(['abc', nil, 3, 3])
    expect(wire(200, {'content-type' => 'text/plain'}, 'é')['body_bytes']).to eq('é'.b)
    binary = wire(200, {'content-type' => 'image/png'}, "\x89PNG".b)
    expect(binary.values_at('body', 'body_bytes')).to eq(["\uFFFDPNG", "\x89PNG".b])
    # (…the text a UTF-8 string, the bytes a binary one, whichever the body came as — which stays as it came)
    body = "caf\xC3\xA9 #{'x' * 100}".b
    utf8 = wire(200, {'content-type' => 'application/json'}, body)
    expect([utf8['body'], utf8['body'].encoding, utf8['body_bytes'].encoding]).to eq(["café #{'x' * 100}", Encoding::UTF_8, Encoding::BINARY])
    expect([body.encoding, body.frozen?]).to eq([Encoding::BINARY, false])
  end

  it "follows a text body's byte-order mark" do
    expect(wire(200, {'content-type' => 'text/plain'}, "\xEF\xBB\xBFa".b)['body']).to eq('a')
    expect(wire(200, {'content-type' => 'text/plain'}, "\xFF\xFEa\x00".b)['body']).to eq('a')
    expect(wire(200, {'content-type' => 'image/png'}, "\xEF\xBB\xBFa".b)['body']).to eq("\uFEFFa")
  end

  it 'hands a host-side consumer the bytes alone, and reports the figures a Resource Timing entry reads' do
    raw = wire(200, {'content-type' => 'font/woff2'}, 'abc', body_raw: true, encoded: 2, cached: 'validated', raw_headers: {'Timing-Allow-Origin' => '*'})
    expect(raw.values_at('body', 'body_raw', 'bytes', 'encoded', 'cached', 'tao')).to eq(['', 'abc'.b, 3, 2, 'validated', '*'])
    expect(native.resource_timing_meta(raw)).to include(
      'status'  => 200,
      'bytes'   => 3,
      'encoded' => 2,
      'cached'  => 'validated',
      'tao'     => '*',
      'headers' => {'content-type' => 'font/woff2', 'x-content-type-options' => nil, 'referrer-policy' => nil}
    )
  end

  it 'shows script nothing of an opaque response, its bytes and what they are kept for the load that renders them' do
    opaque = native.opaque_response_wire(200, {'Content-Type' => 'image/png'}, 'abc', 'http://other/x', 3, false)
    expect(opaque.values_at('status', 'statusText', 'headers', 'body', 'url', 'type', 'body_null')).to eq([0, '', {}, '', '', 'opaque', true])
    expect(opaque.values_at('opaque_render', 'render_status', 'render_ct', 'render_url')).to eq(['abc'.b, 200, 'image/png', 'http://other/x'])
  end

  it "keeps an opaque redirect's real redirect for the navigation that follows it" do
    one = native.opaque_redirect_wire(302, {'Location' => "/b\xFF".b}, '', 'http://app/a')
    expect(one.values_at('status', 'type', 'url', 'redirect_status', 'redirect_loc')).to eq([0, 'opaqueredirect', 'http://app/a', 302, 'http://app/b%FF'])
    none = native.opaque_redirect_wire(302, {'content-type' => 'text/html'}, 'doc', 'http://app/a')
    expect(none.values_at('redirect_loc', 'redirect_ct', 'opaque_render')).to eq([nil, 'text/html', 'doc'.b])
  end
end

# A Rack response has no status line, so its status message is its status's own — unless whoever serves it says what
# the line would read, in the request's env. It is a part of the response of its own, which the HTTP cache keeps with
# it; no header gives it — one of the name the host once carried the phrase under is a header like any other.
RSpec.describe "a response's reason phrase" do
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/header' then [200, {'content-type' => 'text/plain', 'X-Csim-Status-Text' => 'FORGED', 'x-kept' => '1'}, ['h']]
      when '/said'
        env[Capybara::Simulated::Browser::REASON_PHRASE_ENV] = env['QUERY_STRING'] == 'bad' ? "A\r\nB" : 'HELLO THERE'
        [200, {'content-type' => 'text/plain', 'cache-control' => 'max-age=60'}, ['s']]
      when '/cafe'
        env[Capybara::Simulated::Browser::REASON_PHRASE_ENV] = 'café'
        [200, {'content-type' => 'text/plain', 'cache-control' => 'max-age=60'}, ['c']]
      when '/none'
        env[Capybara::Simulated::Browser::REASON_PHRASE_ENV] = ''
        [404, {'content-type' => 'text/plain'}, ['n']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8>']]
      end
    }
  }
  let(:session) { simulated_session(app) }

  def answered(path)
    session.evaluate_async_script(<<~JS, path)
      const done = arguments[1];
      fetch(arguments[0]).then((r) => {
        const x = new XMLHttpRequest();
        x.open('GET', arguments[0], false);
        x.send();
        done([r.statusText, x.statusText, [...r.headers.keys()].sort().join(' ')]);
      });
    JS
  end

  before { session.visit '/' }

  it 'is none a header of the response gives' do
    expect(answered('/header')).to eq(['OK', 'OK', 'content-type x-csim-status-text x-kept'])
  end

  it 'is the one its server says its status line reads, the HTTP cache keeping it' do
    expect(answered('/said')).to eq(['HELLO THERE', 'HELLO THERE', 'cache-control content-type'])
    expect(answered('/none').first(2)).to eq(['', ''])
  end

  it 'is none that no status line could carry' do
    expect(answered('/said?bad').first(2)).to eq(%w[OK OK])
  end

  # (…the bytes a status line would carry, read as each the code point it is — Chrome and Firefox read `200 café` sent
  # as UTF-8 as `cafÃ©` — a stored one's too)
  it 'is read byte by byte, as a header value is' do
    2.times { expect(answered('/cafe').first(2)).to eq(%w[cafÃ© cafÃ©]) }
  end

  # (…and one an HTTP client read off the network)
  it "is the network's status line's, read byte by byte" do
    Capybara.register_driver(:simulated_reason_network) {|a| Capybara::Simulated::Driver.new(a, external_network: true) }
    allow_any_instance_of(Capybara::Simulated::Browser).to receive(:net_http_fetch).and_return(
      [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*'}, ['n'], "caf\xC3\xA9".b]
    )
    remote = simulated_session(app, mode: :simulated_reason_network)
    remote.visit '/'
    expect(remote.evaluate_async_script(<<~JS)).to eq(%w[cafÃ© cafÃ© n])
      const done = arguments[0];
      fetch('http://remote.test/r').then(async (r) => {
        const x = new XMLHttpRequest();
        x.open('GET', 'http://remote.test/x', false);
        x.send();
        done([r.statusText, x.statusText, await r.text()]);
      }, (e) => done([String(e)]));
    JS
  end
end
