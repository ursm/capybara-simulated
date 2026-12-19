# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A dedicated worker's script is a subresource of the document that makes it, whoever answers its request: one its
# controlling service worker answers files a Resource Timing entry in the document's timeline as one from the network
# does — initiator type `other`, the answer's status. Chrome 156 alike (measured 2026-12-11).
RSpec.describe "a dedicated worker's script a service worker answers" do
  include PollUntil

  let(:app) {
    sw = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => {
        if (e.request.url.endsWith('/w.js')) e.respondWith(new Response('postMessage(1)', { headers: { 'content-type': 'text/javascript' } }));
      });
    JS
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/w.js'  then [200, {'content-type' => 'text/javascript'}, ['postMessage(2)']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    }
  }

  it "files its entry in its creator's timeline" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      window.got = null;
      (async () => {
        await navigator.serviceWorker.register('/sw.js');
        if (!navigator.serviceWorker.controller) await new Promise((r) => navigator.serviceWorker.addEventListener('controllerchange', r));
        const w = new Worker('/w.js');
        const data = await new Promise((r) => { w.onmessage = (e) => r(e.data); });
        const entries = performance.getEntriesByName(location.origin + '/w.js');
        window.got = [data, entries.map((x) => [x.initiatorType, x.responseStatus])];
      })();
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq([1, [['other', 200]]])
  end
end
