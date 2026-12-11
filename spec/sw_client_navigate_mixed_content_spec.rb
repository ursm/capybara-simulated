# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require 'rack/utils'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'

# `WindowClient.navigate()` to an http URL, by Mixed Content §4.4 "Should fetching request be blocked as mixed
# content?": blocked — no request, the frame left at its document, the promise resolved with null (navigate(url) step
# 7.9.1; Firefox 162, w3c/ServiceWorker#1500) — where the client is a frame whose settings prohibit mixed security contexts (§4.3: its own origin
# potentially trustworthy, or an ancestor's — WPT client-navigate's "mixed-content iframe" is the first), never where
# it is a top-level one — a navigation request whose target has no parent is not mixed content — nor to a URL that is
# itself potentially trustworthy. Every host is the app's here, so that a navigation let through lands.
RSpec.describe 'WindowClient.navigate() and mixed content' do
  let(:reports) { [] }
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/report'
        reports << env['QUERY_STRING']
        [200, {'content-type' => 'text/plain'}, ['ok']]
      when '/sw.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
          self.addEventListener('message', e => e.waitUntil(self.clients.matchAll().then(async cs => {
            const target = cs.find(c => new URL(c.url).pathname === '/client');
            const report = await target.navigate(e.data).then(c => c === null ? 'null' : c.url, err => err.constructor.name);
            await fetch('/report?' + report);
          })));
        JS
      when '/client'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset=utf-8><title>client</title>
          <script>
            navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready).then(async () => {
              while (!navigator.serviceWorker.controller) await new Promise(r => setTimeout(r, 20));
              navigator.serviceWorker.controller.postMessage(new URLSearchParams(location.search).get('to'));
            });
          </script>
        HTML
      when '/landed'
        reports << "landed@#{env['rack.url_scheme']}://#{env['HTTP_HOST']}"
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><title>landed</title>']]
      else
        frame = Rack::Utils.parse_query(env['QUERY_STRING'])['frame']
        [200, {'content-type' => 'text/html'}, [%(<!doctype html><meta charset=utf-8><title>top</title><iframe src="#{Rack::Utils.escape_html(frame)}"></iframe>)]]
      end
    }
  }
  let(:session) { EveryHostLocal.within { simulated_session(app) } }

  def client(origin, to) = "#{origin}/client?to=#{Rack::Utils.escape(to)}"

  # The report of `navigate(to)` on the client at `frame`, a frame of a page at `top`.
  def framed(top:, frame:, to:)
    session.visit "#{top}/top?frame=#{Rack::Utils.escape(client(frame, to))}"
    poll_until { session.title && reports.find {|r| !r.start_with?('landed') } }
  end

  it "blocks a frame's whose own origin is potentially trustworthy, whatever its page's" do
    expect(framed(top: 'http://localhost', frame: 'https://www.example.com', to: 'http://www.example.com/landed')).to eq('null')
    expect(reports).not_to include(a_string_starting_with('landed'))
  end

  it "blocks a frame's of a loopback origin, as potentially trustworthy as an https one" do
    expect(framed(top: 'http://127.0.0.1', frame: 'http://127.0.0.1', to: 'http://www.example.com/landed')).to eq('null')
    expect(reports).not_to include(a_string_starting_with('landed'))
  end

  it "blocks a frame's whose page is secure" do
    expect(framed(top: 'https://www.example.com', frame: 'https://www.example.com', to: 'http://www.example.com/landed')).to eq('null')
    expect(reports).not_to include(a_string_starting_with('landed'))
  end

  it "navigates a secure frame to an http URL that is potentially trustworthy, a loopback host's" do
    expect(framed(top: 'https://www.example.com', frame: 'https://www.example.com', to: 'http://localhost/landed')).to eq('null')
    expect(reports).to include('landed@http://localhost')
  end

  # (…the origin a session visits at by default: a secure context, standing for the loopback origin a user's browser
  # would be at, and by its URL no potentially trustworthy one)
  context 'in a session of the default host alone' do
    let(:session) { simulated_session(app) }

    it "navigates a frame's with no potentially trustworthy origin above it" do
      expect(framed(top: 'http://www.example.com', frame: 'http://www.example.com', to: 'http://www.example.com/landed')).to eq('http://www.example.com/landed')
    end
  end

  it "navigates a top-level client's, another origin's then" do
    session.visit client('https://www.example.com', 'http://www.example.com/landed')
    expect(poll_until { session.title && reports.find {|r| !r.start_with?('landed') } }).to eq('null')
    expect(session.current_url).to eq('http://www.example.com/landed')
  end
end
