# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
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
