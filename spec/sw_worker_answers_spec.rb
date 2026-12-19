# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'
require_relative 'support/every_host_local'

# A controlled worker's own requests — its `importScripts()`, its module graph's — go through its service worker hop by
# hop, as a document's subresources do (sw_request.rs `SwChain`): a redirect the worker answers with is followed, its
# next hop the worker's again, and an opaque answer to a no-cors import runs, its status and MIME type the ones it hides
# (HTML "fetch a classic worker-imported script" judges the unsafe response). Chrome 158: `classic=target,away`,
# `module=module-target`.
RSpec.describe "a controlled worker's requests through its service worker", :app_answers_every_host do
  include PollUntil

  let(:app) {
    worker = <<~JS
      self.addEventListener('install', e => self.skipWaiting());
      self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', e => {
        const u = new URL(e.request.url);
        const js = (text) => new Response(text, {headers: {'content-type': 'text/javascript'}});
        if (u.pathname === '/scope/imp-redir.js') e.respondWith(Response.redirect('/scope/imp-target.js'));
        else if (u.pathname === '/scope/imp-target.js') e.respondWith(js('self.got.push("target")'));
        else if (u.pathname === '/scope/mod-redir.js') e.respondWith(Response.redirect('/scope/mod-target.js'));
        else if (u.pathname === '/scope/mod-target.js') e.respondWith(js('export const v = "module-target";'));
        else if (u.pathname === '/scope/away.js') e.respondWith(fetch('http://other.test/away.js', {mode: 'no-cors'}));
      });
    JS
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>
        parent.__out = [];
        const w = new Worker('/scope/worker.js');
        w.onmessage = e => parent.__out.push('classic=' + e.data);
        w.onerror = () => parent.__out.push('classic-error');
        const m = new Worker('/scope/modworker.js', {type: 'module'});
        m.onmessage = e => parent.__out.push('module=' + e.data);
        m.onerror = () => parent.__out.push('module-error');
      </script>
    HTML
    classic = <<~JS
      self.got = [];
      try { importScripts('/scope/imp-redir.js'); } catch (e) { self.got.push('redir:' + e.name); }
      try { importScripts('/scope/away.js'); } catch (e) { self.got.push('away:' + e.name); }
      postMessage(self.got.join(','));
    JS
    js = {'content-type' => 'text/javascript'}
    lambda {|env|
      req = Rack::Request.new(env)
      case [req.host, req.path_info]
      when ['other.test', '/away.js']        then [200, js, ['self.got.push("away")']]
      when [req.host, '/sw.js']              then [200, js, [worker]]
      when [req.host, '/scope/page.html']    then [200, {'content-type' => 'text/html'}, [page]]
      when [req.host, '/scope/worker.js']    then [200, js, [classic]]
      when [req.host, '/scope/modworker.js'] then [200, js, ["import {v} from '/scope/mod-redir.js';\npostMessage(v);"]]
      when [req.host, '/']                   then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']]
      else [404, {'content-type' => 'text/plain'}, ['nope']]
      end
    }
  }

  it 'follows a redirect it answers an import with, runs an opaque import, and follows a module import redirected' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      navigator.serviceWorker.register('/sw.js', {scope: '/scope/'}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        const f = document.createElement('iframe');
        f.src = '/scope/page.html';
        document.body.appendChild(f);
      });
    JS
    got = poll_until { session.evaluate_script('globalThis.__out && __out.length == 2 && __out.slice().sort()') }
    expect(got).to eq(['classic=target,away', 'module=module-target'])
  end
end

# …and a hop the worker lets through after one it redirected goes to the network as the WORKER's request — its referrer
# the worker's URL, not its page's — and a module graph's imports each of its own destination: a JSON module's `json`,
# the JavaScript one after it its worker's again.
RSpec.describe "a controlled worker's request through its service worker, let through at a later hop", :app_answers_every_host do
  include PollUntil

  let(:app) {
    worker = <<~JS
      self.addEventListener('install', e => self.skipWaiting());
      self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', e => {
        const u = new URL(e.request.url);
        const js = (text) => new Response(text, {headers: {'content-type': 'text/javascript'}});
        if (u.pathname === '/scope/imp-redir.js') e.respondWith(Response.redirect('/net/imp.js'));
        else if (u.pathname === '/scope/mod-redir.js') e.respondWith(Response.redirect('/net/mod.js'));
        else if (u.pathname === '/scope/dest.js') e.respondWith(js('export const d = ' + JSON.stringify(e.request.destination) + ';'));
      });
    JS
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>
        parent.__out = [];
        const w = new Worker('/scope/worker.js');
        w.onmessage = e => parent.__out.push('classic=' + e.data);
        w.onerror = () => parent.__out.push('classic-error');
        const m = new Worker('/scope/modworker.js', {type: 'module'});
        m.onmessage = e => parent.__out.push('module=' + e.data);
        m.onerror = () => parent.__out.push('module-error');
      </script>
    HTML
    graph = <<~JS
      import data from '/scope/data.json' with {type: 'json'};
      import {r} from '/scope/mod-redir.js';
      import {d} from '/scope/dest.js';
      postMessage([data.v, r, d].join(','));
    JS
    js = {'content-type' => 'text/javascript'}
    lambda {|env|
      req     = Rack::Request.new(env)
      referer = env['HTTP_REFERER'].to_s.sub(%r{\Ahttps?://[^/]+}, '')
      case req.path_info
      when '/net/imp.js'          then [200, js, ["postMessage(#{referer.to_json});"]]
      when '/net/mod.js'          then [200, js, ["export const r = #{referer.to_json};"]]
      when '/sw.js'               then [200, js, [worker]]
      when '/scope/page.html'     then [200, {'content-type' => 'text/html'}, [page]]
      when '/scope/worker.js'     then [200, js, ["importScripts('/scope/imp-redir.js');"]]
      when '/scope/modworker.js'  then [200, js, [graph]]
      when '/scope/data.json'     then [200, {'content-type' => 'application/json'}, ['{"v": "json"}']]
      when '/'                    then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']]
      else [404, {'content-type' => 'text/plain'}, ['nope']]
      end
    }
  }

  it 'refers by the worker, and gives each module import its own destination' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      navigator.serviceWorker.register('/sw.js', {scope: '/scope/'}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        const f = document.createElement('iframe');
        f.src = '/scope/page.html';
        document.body.appendChild(f);
      });
    JS
    got = poll_until { session.evaluate_script('globalThis.__out && __out.length == 2 && __out.slice().sort()') }
    expect(got).to eq(['classic=/scope/worker.js', 'module=json,/scope/modworker.js,worker'])
  end
end

# …and a worker made while the service worker whose scope its script is in still activates waits for it to activate, its
# script's request that worker's fetch event (Service Workers "Handle Fetch": "If activeWorker's state is "activating",
# wait for activeWorker's state to become "activated""), whatever its `activate` handler waits on of the window's clock.
RSpec.describe 'a worker made while its service worker activates', engine_global: true do
  include PollUntil

  [100, 300].each do |delay|
    # (…and its timers as late as that, no later: before the page's timer 50 ms past the activation its script runs, before
    # the one 150 ms past it its timer of 100 ms fires)
    it "waits for the activation, #{delay} ms of its handler's, its script running at the time it came" do
      worker = <<~JS
        addEventListener('install', () => skipWaiting());
        addEventListener('activate', (e) => e.waitUntil(clients.claim().then(() => new Promise((r) => setTimeout(r, #{delay})))));
        addEventListener('fetch', (e) => { if (e.request.url.endsWith('/scope/w.js')) e.respondWith(new Response('postMessage(["worker", Date.now()]); setTimeout(() => postMessage(["t100", Date.now()]), 100)', {headers: {'content-type': 'text/javascript'}})); });
      JS
      js = {'content-type' => 'text/javascript'}
      session = simulated_session(lambda {|env|
        case env['PATH_INFO']
        when '/sw.js'      then [200, js, [worker]]
        when '/scope/w.js' then [200, js, ['postMessage("network")']]
        else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']]
        end
      })
      session.visit '/scope/page.html'
      session.execute_script(<<~JS)
        globalThis.__out = [];
        navigator.serviceWorker.oncontrollerchange = () => {
          __out.push(navigator.serviceWorker.controller.state);
          const made = Date.now(), v0 = RustyRacer.steps.virtualNow(), w = new Worker('/scope/w.js');
          w.onmessage = (e) => __out.push([e.data[0], e.data[1] - made, RustyRacer.steps.virtualNow() - v0]);
          w.onerror = () => __out.push('error');
          for (const at of [#{delay} + 50, #{delay} + 150]) setTimeout(() => __out.push(['page', at]), at);
        };
        navigator.serviceWorker.register('/sw.js', {scope: '/scope/'});
      JS
      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      state, *events = poll_until { session.evaluate_script('__out.length == 5 && __out') }
      expect(state).to eq('activating')
      expect(events.map(&:first)).to eq(%w[worker page t100 page])
      # (…the activation's time gone by as the script runs, no less — and no more on the virtual clock, none of the real
      # time the wait took: its `Date` reads the scripts' time too, which a loaded machine makes as long as it likes)
      {0 => delay, 2 => delay + 100}.each do |i, at|
        expect(events[i][1]).to be >= at, events.inspect
        expect(events[i][2]).to be_between(at, at + 20), events.inspect
      end
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 5
    end
  end
end

# A worker's script is requested in mode `same-origin`, as its creator: a script of another origin than its creator's —
# every one an opaque creator's — is a network error before any service worker sees it (Fetch "main fetch" step 12, ahead
# of HTTP fetch's Handle Fetch), whichever origin's worker would answer it, and the worker's `error` fires.
RSpec.describe "a worker of another origin's script, a service worker of that origin's scope its own", :app_answers_every_host do
  include PollUntil

  it 'fails, never answered by the service worker' do
    worker = <<~JS
      addEventListener('install', () => skipWaiting());
      addEventListener('activate', (e) => e.waitUntil(clients.claim()));
      addEventListener('fetch', (e) => { if (e.request.url.endsWith('/scope/w.js')) e.respondWith(new Response('postMessage("from-sw")', {headers: {'content-type': 'text/javascript'}})); });
    JS
    maker = <<~HTML
      <!DOCTYPE html><script>
        const w = new Worker('https://a.test/scope/w.js');
        w.onmessage = (e) => parent.postMessage(e.data, '*');
        w.onerror = () => parent.postMessage('error', '*');
      </script>
    HTML
    html = {'content-type' => 'text/html'}
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js'      then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/scope/w.js' then [200, {'content-type' => 'text/javascript'}, ['postMessage("network")']]
      when '/maker'      then [200, html, [maker]]
      else [200, html, ['<!DOCTYPE html><meta charset=utf-8><body>']]
      end
    })
    session.visit 'https://a.test/scope/page.html'
    session.execute_script(<<~JS)
      globalThis.__out = [];
      onmessage = (e) => __out.push(e.data);
      navigator.serviceWorker.oncontrollerchange = () => {
        for (const frame of ['<iframe src="https://b.test/maker"></iframe>', `<iframe sandbox="allow-scripts" srcdoc="${#{maker.to_json}.replaceAll('"', '&quot;')}"></iframe>`]) {
          document.body.insertAdjacentHTML('beforeend', frame);
        }
        const w = new Worker('/scope/w.js');
        w.onmessage = (e) => __out.push('same-origin ' + e.data);
      };
      navigator.serviceWorker.register('/sw.js', {scope: '/scope/'});
    JS
    expect(poll_until { session.evaluate_script('__out.length == 3 && __out') }).to contain_exactly('error', 'error', 'same-origin from-sw')
  end
end
