# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# The keepalive quota — 64 KiB of request bodies in flight, its client's fetch group's — is Fetch "HTTP-network-or-cache
# fetch"'s: a keepalive request that reaches the network is refused past it (a network error, fetch() rejecting with a
# TypeError), a service worker's fall-through hop to the network among them, while one a scheme's processor answers
# (data:) or its service worker answers never reaches it. Chrome: `data:` answers; Firefox refuses it.
RSpec.describe 'the keepalive quota' do
  include PollUntil

  let(:app) {
    worker = <<~JS
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => { if (e.request.url.endsWith('/answered')) e.respondWith(new Response('sw')); });
    JS
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/sink', '/scope/sink' then [200, {'content-type' => 'text/plain'}, ['network']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    }
  }

  it "refuses a request that reaches the network past it, a service worker's fall-through too, and no other" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      window.got = null;
      const big = 'x'.repeat(70000);
      const send = (W, url, body) => W.fetch(url, { method: 'POST', body, keepalive: true }).then((r) => r.text(), (e) => e.name);
      navigator.serviceWorker.register('/sw.js', { scope: '/scope/' }).then(async (reg) => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise((res) => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        const frame = document.body.appendChild(document.createElement('iframe'));
        frame.src = '/scope/page.html';
        frame.onload = async () => {
          const W = frame.contentWindow;
          window.got = [
            await send(window, '/sink', big),
            await send(window, '/sink', 'small'),
            await send(window, 'data:,d', big),
            await send(W, '/scope/answered', big),
            await send(W, '/scope/sink', big),
            await send(W, '/scope/sink', 'small')
          ];
        };
      });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq(%w[TypeError network d sw TypeError network])
  end

  # …whatever thread the app answers on: the first request's bytes are in flight until its client takes its answer, a task
  # of its own, though it came while the script that made it ran on.
  busy = <<~JS
    const send = (n) => fetch('/sink', {method: 'POST', body: 'x'.repeat(n), keepalive: true}).then((r) => r.text(), (e) => e.name);
    const first = send(60000), until = Date.now() + 400;
    while (Date.now() < until);
    const all = Promise.all([first, send(60000)]).then(async (got) => [...got, await send(60000)]);
  JS
  it "keeps an answered request's bytes until its answer is taken" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("window.got = null; #{busy} all.then((g) => { got = g })")
    expect(poll_until { session.evaluate_script('window.got') }).to eq(%w[network TypeError network])
  end

  it "keeps a worker's too" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("window.got = null; new Worker(URL.createObjectURL(new Blob([`const fetch = (u, o) => self.fetch(new URL(u, '${location.origin}'), o); ${#{busy.to_json}} all.then((g) => postMessage(g))`]))).onmessage = (e) => { got = e.data }")
    expect(poll_until { session.evaluate_script('window.got') }).to eq(%w[network TypeError network])
  end

  it "gives a frame of the next page a quota of its own, whatever the last page's frame still has in flight" do
    release = Queue.new
    app     = lambda {|env|
      case env['PATH_INFO']
      when '/slow' then release.pop(timeout: 10) and [200, {'content-type' => 'text/plain'}, ['slow']]
      when '/sink' then [200, {'content-type' => 'text/plain'}, ['network']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><iframe src="about:blank"></iframe>']]
      end
    }
    session = simulated_session(app)
    send    = <<~JS
      ((url) => {
        window.got = null;
        frames[0].fetch(url, {method: 'POST', body: 'x'.repeat(60000), keepalive: true}).then((r) => r.text(), (e) => e.name).then((got) => { window.got = got; });
      })(...arguments)
    JS
    session.visit '/a'
    session.execute_script send, '/slow'
    session.visit '/b'
    session.execute_script send, '/sink'
    expect(poll_until { session.evaluate_script('window.got') }).to eq('network')
  ensure
    release << true
  end
end
