require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A service worker's streamed response is open from its head to its terminal frame — its chunks between keep it open
# (WorkerHost streams): a client's `reader.cancel()` after a chunk reaches the worker's source stream's `cancel()`.
RSpec.describe "a service worker's streamed response" do
  include PollUntil
  let(:app) {
    worker = <<~JS
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      let cancelled = 'no';
      self.addEventListener('message', (e) => e.source.postMessage('cancelled:' + cancelled));
      self.addEventListener('fetch', (e) => {
        const path = new URL(e.request.url).pathname;
        if (path === '/scope/stream') {
          const enc = new TextEncoder();
          let i = 0, t;
          const body = new ReadableStream({
            start(c) { c.enqueue(enc.encode('a')); t = setInterval(() => { try { c.enqueue(enc.encode('b')); } catch (_) {} }, 100); },
            cancel() { cancelled = 'yes'; clearInterval(t); }
          });
          e.respondWith(new Response(body));
        }
      });
    JS
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/scope/page.html' then [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>in scope']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>main']]
      end
    }
  }

  # …and a client that stops loading (`stop()`), or an XMLHttpRequest it gives up, does too, the body read part by part till then
  # (Chrome 159 and Firefox 162, 2026-12-30; Chrome holds an XMLHttpRequest's parts back to sniff their type).
  {
    "a client's cancel" => [<<~JS, ['read a', 'read b', 'cancelled']],
      const reader = await read(2);
      await reader.cancel();
      log.push('cancelled');
    JS

    "a client's stop()" => [<<~JS, ['read a', 'read b', 'TypeError']],
      const reader = await read(2);
      W.stop();
      await reader.read().catch((e) => log.push(e.name));
    JS

    "an XMLHttpRequest's abort()" => [<<~JS, ['progress a', 'progress ab', 'abort ']]
      const x = new W.XMLHttpRequest();
      x.open('GET', '/scope/stream');
      x.onprogress = () => { log.push('progress ' + x.responseText); if (x.responseText === 'ab') x.abort(); };
      x.send();
      await new Promise((resolve) => { x.onabort = () => { log.push('abort ' + x.responseText); resolve(); }; });
    JS
  }.each do |what, (steps, told)|
    it "routes #{what} after a chunk to the worker's source stream" do
      session = simulated_session(app)
      session.visit '/'
      session.execute_script(<<~JS)
        window.log = [];
        navigator.serviceWorker.register('/sw.js', { scope: '/scope/' }).then(async (reg) => {
          const w = reg.installing || reg.waiting || reg.active;
          await new Promise((res) => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
          const page = document.body.appendChild(document.createElement('iframe'));
          page.src = '/scope/page.html';
          page.onload = async () => {
            const W = page.contentWindow;
            const read = async (chunks) => {
              const reader = (await W.fetch('/scope/stream')).body.getReader();
              for (let i = 0; i < chunks; i++) log.push('read ' + new TextDecoder().decode((await reader.read()).value));
              return reader;
            };
            #{steps}
            setTimeout(() => {
              W.navigator.serviceWorker.onmessage = (e) => log.push(e.data);
              W.navigator.serviceWorker.controller.postMessage('q');
            }, 500);
          };
        });
      JS
      poll_until(timeout: 8) { session.evaluate_script('log').any? {|l| l.start_with?('cancelled:') } }
      expect(session.evaluate_script('log')).to eq(told + ['cancelled:yes'])
    end
  end
end
