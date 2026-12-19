# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A worker's global has a policy container of its own (HTML "run a worker"): made of its script's response — its
# `Referrer-Policy` header's referrer policy, none the default's — or, a blob: script's, a clone of its creator's. Its
# own requests are made under it where they name none: a fetch(), an importScripts(), a nested worker's script, a
# FontFace's font. A module worker's graph is fetched under its creator's where its script's response names none (HTML
# "fetch a module worker script graph": the outside settings its fetch client). Chrome 156 alike (measured 2026-12-11:
# the results below).
RSpec.describe "a worker's referrer policy" do
  include PollUntil

  let(:worker) {
    <<~JS
      (async () => {
        const out = [];
        out.push('fetch ' + await (await fetch('/echo')).text());
        importScripts('/import.js');
        out.push('import ' + self.importedReferer);
        const nested = await new Promise((res) => { new Worker('/nested.js').onmessage = (e) => res(e.data); });
        out.push('nested ' + nested);
        postMessage(out);
      })();
    JS
  }
  let(:fonts) { [] }
  let(:imports) { [] }
  let(:app) {
    worker_js = worker
    fonts     = self.fonts
    imports   = self.imports
    lambda {|env|
      referer = env['HTTP_REFERER'].to_s
      case env['PATH_INFO']
      when '/plain.js'  then [200, {'content-type' => 'text/javascript'}, [worker_js]]
      when '/origin.js' then [200, {'content-type' => 'text/javascript', 'referrer-policy' => 'origin'}, [worker_js]]
      when '/echo'      then [200, {'content-type' => 'text/plain'}, [referer]]
      when '/import.js' then [200, {'content-type' => 'text/javascript'}, ["self.importedReferer = #{referer.to_json};"]]
      when '/nested.js' then [200, {'content-type' => 'text/javascript'}, ["postMessage(#{referer.to_json})"]]
      when '/font.js'
        [200, {'content-type' => 'text/javascript', 'referrer-policy' => 'no-referrer'}, ["new FontFace('a', 'url(/f.woff2)').load().catch(() => {}).then(() => postMessage('loaded'))"]]
      when '/f.woff2'
        fonts << referer
        [404, {'content-type' => 'text/plain'}, ['']]
      when '/m.js'      then [200, {'content-type' => 'text/javascript'}, ["import { r } from '/x.js'; postMessage(r);"]]
      when '/mo.js'     then [200, {'content-type' => 'text/javascript', 'referrer-policy' => 'origin'}, ["import { r } from '/x.js'; postMessage(r);"]]
      when '/dyn.js'    then [200, {'content-type' => 'text/javascript'}, ["import('/x.js').then((m) => postMessage(m.r));"]]
      when '/x.js'
        imports << referer
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'no-store'}, ["export const r = #{referer.to_json};"]]
      when '/msw.js'
        [200, {'content-type' => 'text/javascript'}, ["import { r } from '/x.js'; self.addEventListener('message', (e) => e.source.postMessage(r));"]]
      when '/sw.js'
        sw = <<~SW
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
          self.addEventListener('fetch', (e) => {
            if (e.request.url.endsWith('/answered.js')) {
              e.respondWith(new Response(#{worker_js.to_json}, { headers: { 'content-type': 'text/javascript', 'referrer-policy': 'origin' } }));
            }
          });
        SW
        [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/hop.js'    then [302, {'location' => '/origin.js', 'referrer-policy' => 'no-referrer'}, ['']]
      when '/no-referrer'
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer"><body>page']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    }
  }

  def run_worker(session, create)
    session.execute_script("window.got = null; #{create}.onmessage = (e) => { window.got = e.data; };")
    poll_until { session.evaluate_script('window.got') }
  end

  it "makes its requests under the policy its script's response sets, else the default" do
    session = simulated_session(app)
    session.visit '/'
    expect(run_worker(session, "new Worker('/origin.js')")).to eq(
      [
        'fetch http://www.example.com/',
        'import http://www.example.com/',
        'nested http://www.example.com/'
      ]
    )
    expect(run_worker(session, "new Worker('/plain.js')")).to eq(
      [
        'fetch http://www.example.com/plain.js',
        'import http://www.example.com/plain.js',
        'nested http://www.example.com/plain.js'
      ]
    )
  end

  it "takes the policy of the response its script's redirects came to" do
    session = simulated_session(app)
    session.visit '/'
    expect(run_worker(session, "new Worker('/hop.js')")).to eq(
      [
        'fetch http://www.example.com/',
        'import http://www.example.com/',
        'nested http://www.example.com/'
      ]
    )
  end

  it "takes the policy of its service worker's answer" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      window.ready = false;
      navigator.serviceWorker.register('/sw.js').then(async () => {
        if (!navigator.serviceWorker.controller) await new Promise((r) => navigator.serviceWorker.addEventListener('controllerchange', r));
        window.ready = true;
      });
    JS
    poll_until { session.evaluate_script('window.ready') }
    expect(run_worker(session, "new Worker('/answered.js')")).to eq(
      [
        'fetch http://www.example.com/',
        'import http://www.example.com/',
        'nested http://www.example.com/'
      ]
    )
  end

  it "loads a FontFace's font under it" do
    session = simulated_session(app)
    session.visit '/'
    expect(run_worker(session, "new Worker('/font.js')")).to eq('loaded')
    expect(fonts).to eq([''])
  end

  it "fetches a module worker's graph under its creator's where its script's response names none" do
    session = simulated_session(app)
    session.visit '/no-referrer'
    expect(run_worker(session, "new Worker('/m.js', { type: 'module' })")).to eq('')
    expect(run_worker(session, "new Worker('/mo.js', { type: 'module' })")).to eq('http://www.example.com/')
  end

  # (…a service worker's creator its Register job's client: Service Workers' Update, "fetch a module worker script graph
  # given job's serialized script url, job's client, …" — the spec's, and Chrome 158's: no Referer for the import, where
  # Firefox 162 sends its script's URL, measured 2026-12-11; and an update()'s byte-check of its imports, of its job's
  # client too)
  it "fetches a module service worker's graph under its job's client's where its script's response names none" do
    session = simulated_session(app)
    session.visit '/no-referrer'
    session.execute_script(<<~JS)
      window.got = null;
      navigator.serviceWorker.addEventListener('message', (e) => { window.got = [e.data]; });
      navigator.serviceWorker.register('/msw.js', { type: 'module' }).then((reg) => {
        window.reg = reg;
        const w = reg.installing || reg.waiting || reg.active;
        w.postMessage('referer?');
      });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq([''])
    session.execute_script('window.updated = null; reg.update().then(() => { window.updated = true; })')
    poll_until { session.evaluate_script('window.updated') }
    expect(imports.size).to be > 1
    expect(imports.uniq).to eq([''])
  end

  it "makes an import() under its own, whatever its creator's" do
    session = simulated_session(app)
    session.visit '/no-referrer'
    expect(run_worker(session, "new Worker('/dyn.js')")).to eq('http://www.example.com/dyn.js')
  end

  it "keeps its creator's where its script is a blob's" do
    session = simulated_session(app)
    session.visit '/no-referrer'
    blob = "URL.createObjectURL(new Blob([#{worker.to_json}.replaceAll(\"'/\", \"'\" + location.origin + '/')], { type: 'text/javascript' }))"
    expect(run_worker(session, "new Worker(#{blob})")).to eq(['fetch ', 'import ', 'nested '])
  end
end
