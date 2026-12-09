# frozen_string_literal: true

require 'digest'
require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a WebSocket client makes of its server's opening handshake (RFC 6455 §4.1, ws_handshake.rs): the connection is
# established on a 101 that upgrades to `websocket` under the accept of the key it sent, naming no extension — none is
# offered — and a subprotocol only of those it offered, and one of them where it offered any (WebSockets "establish a
# WebSocket connection"); anything else FAILS it — an `error`, then a `close` of 1006. Measured 2026-12-09 against a
# server writing these responses by hand: Chrome 158 fails every one that is failed here (an extension being one it did
# not offer: the browsers offer `permessage-deflate`, this client none); Firefox 162 fails them but two — it opens, with
# `protocol` the empty string, where the server acknowledged none of the subprotocols offered and where it named one
# though none was offered, which the standard and the RFC say to fail.
RSpec.describe 'WebSocket opening handshake' do
  # Each case's response head, given the accept the request's key asks for.
  def self.cases = @cases ||= {
    'plain'         => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\n" },
    'chosen'        => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\nSec-WebSocket-Protocol: b\r\n" },
    'unoffered'     => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\nSec-WebSocket-Protocol: z\r\n" },
    'wrong_accept'  => ->(_) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: AAAAAAAAAAAAAAAAAAAAAAAAAAA=\r\n" },
    'no_upgrade'    => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\n" },
    'no_connection' => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: #{accept}\r\n" },
    'extension'     => ->(accept) { "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\nSec-WebSocket-Extensions: permessage-deflate\r\n" },
    'not_101'       => ->(accept) { "HTTP/1.1 200 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: #{accept}\r\n" }
  }.freeze

  let(:app) {
    cases = self.class.cases
    lambda {|env|
      if env['HTTP_UPGRADE'].to_s.casecmp?('websocket')
        accept = Digest::SHA1.base64digest(env['HTTP_SEC_WEBSOCKET_KEY'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')
        io = env['rack.hijack'].call
        io.write("#{cases.fetch(env['QUERY_STRING']).call(accept)}\r\n")
        # (…and a Close, which a connection that was established answers and closes cleanly on)
        io.write([0x88, 2, 1000].pack('CCn'))
        Thread.new { io.read rescue nil; io.close rescue nil }
        [-1, {}, []]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><title>ws</title>']]
      end
    }
  }
  let(:session) { simulated_session(app) }

  # What the page sees of a connection to `name`, offering `protocols`: `open:<protocol>` and how it closed, or `error`.
  def outcome(name, protocols = [])
    session.evaluate_async_script(<<~JS, name, protocols)
      const [name, protocols, done] = arguments, seen = [];
      const ws = new WebSocket(location.origin.replace(/^http/, 'ws') + '/ws?' + name, protocols);
      ws.onopen  = () => seen.push('open:' + ws.protocol);
      ws.onerror = () => seen.push('error');
      ws.onclose = (e) => done(seen.concat(e.code + ':' + e.wasClean).join(' '));
    JS
  end

  before { session.visit '/' }

  it 'is established by a 101 that upgrades under the key it sent' do
    expect(outcome('plain')).to eq('open: 1000:true')
  end

  it 'takes the subprotocol the server chose of those it offered' do
    expect(outcome('chosen', %w[a b])).to eq('open:b 1000:true')
  end

  it 'fails where the server acknowledged none of the subprotocols it offered' do
    expect(outcome('plain', %w[a])).to eq('error 1006:false')
  end

  it 'fails on a subprotocol it did not offer' do
    expect(outcome('unoffered', %w[a])).to eq('error 1006:false')
    expect(outcome('unoffered')).to eq('error 1006:false')
  end

  %w[wrong_accept no_upgrade no_connection extension not_101].each do |name|
    it "fails on a response that is no handshake of its own: #{name}" do
      expect(outcome(name)).to eq('error 1006:false')
    end
  end
end
