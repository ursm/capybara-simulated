# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# What a worker's script requests carry. A module's refers by the base URL of the script that imports it (HTML "fetch the
# descendants of a module script", HostLoadImportedModule); a service worker's module graph is fetched in credentials mode
# "omit" (Service Workers "Update": "fetch a module worker script graph given …, "omit""), a classic script in the one of
# HTML's, "same-origin"; and a service worker's script — as its update's byte-check of what it imported — is referred by its
# job's client, the page. Chrome 159 alike throughout; Firefox 162 for the modules of a dedicated and a service worker, its
# service worker scripts referred by none, the main one of a module worker's sent with credentials (both measured
# 2026-12-14).
RSpec.describe "a worker's script request", :https do
  include PollUntil

  let(:seen) { [] }
  let(:session) do
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      seen << [path, env['HTTP_REFERER'].to_s[%r{\Ahttps?://[^/]+(.*)}, 1], env['HTTP_COOKIE']] if path.end_with?('.js')
      case path
      when '/m.js'       then [200, {'content-type' => 'text/javascript'}, ["import '/lib/im.js'; import('/lib/dyn.js').then(() => self.postMessage?.('ran'));"]]
      when '/sw.js'      then [200, {'content-type' => 'text/javascript'}, ["import '/lib/im.js';"]]
      when '/sw2.js'     then [200, {'content-type' => 'text/javascript'}, ["import '/moved2.js';"]]
      when '/moved2.js'  then [302, {'location' => '/other/m2.js'}, []]
      when '/other/m2.js' then [200, {'content-type' => 'text/javascript'}, ["import './beside.js';"]]
      when '/classic.js' then [200, {'content-type' => 'text/javascript'}, ["importScripts('/lib/i.js');"]]
      when '/lib/im.js', '/lib/dyn.js' then [200, {'content-type' => 'text/javascript'}, ["import './#{path[%r{/(\w+)\.js}, 1]}deep.js';"]]
      when '/import.js'  then [200, {'content-type' => 'text/javascript'}, ["importScripts('/moved.js'); imported.then(postMessage, (e) => postMessage(String(e)));"]]
      when '/import-other.js'
        [200, {'content-type' => 'text/javascript'}, ["importScripts('https://other.example/other/i.js'); imported.then(postMessage, (e) => postMessage(String(e)));"]]
      when '/moved.js'   then [302, {'location' => '/other/i.js'}, []]
      when '/other/i.js' then [200, {'content-type' => 'text/javascript'}, ["self.imported = import('./m.js').then(() => 'ran');"]]
      when '/relay.js'
        [200, {'content-type' => 'text/javascript'}, ["const seen = []; onfetch = (e) => { seen.push([new URL(e.request.url).pathname, new URL(e.request.referrer).pathname]); e.respondWith(fetch(e.request)); }; onmessage = (e) => e.source.postMessage(seen);"]]
      when /\.js\z/      then [200, {'content-type' => 'text/javascript'}, ['']]
      else [200, {'content-type' => 'text/html', 'set-cookie' => 'c=1; Path=/'}, ['<!doctype html><meta charset=utf-8><body>']]
      end
    })
  end
  before { session.visit '/page' }

  def worker(options, url = '/m.js') = session.evaluate_async_script("const d = arguments[0]; new Worker('#{url}', #{options}).onmessage = (e) => d(e.data);")
  def register(script, type)
    session.evaluate_async_script(<<~JS)
      const d = arguments[0];
      navigator.serviceWorker.register('#{script}', {scope: '/none', type: '#{type}'}).then((r) => {
        window.r = r;
        const w = r.installing || r.waiting || r.active, ready = () => w.state === 'activated' && d(true);
        w.onstatechange = ready;
        ready();
      }, (e) => d(String(e)));
    JS
  end
  def update = session.evaluate_async_script('const d = arguments[0]; r.update().then(() => d(true), (e) => d(String(e)));')

  it 'refers a module by the module that imports it' do
    expect(worker("{type: 'module'}")).to eq('ran')
    expect(seen).to contain_exactly(
      ['/m.js',           '/page',       'c=1'],
      ['/lib/im.js',      '/m.js',       'c=1'],
      ['/lib/imdeep.js',  '/lib/im.js',  'c=1'],
      ['/lib/dyn.js',     '/m.js',       'c=1'],
      ['/lib/dyndeep.js', '/lib/dyn.js', 'c=1']
    )
  end

  it 'refers it so to the service worker that controls the worker' do
    expect(session.evaluate_async_script(<<~JS)).to be(true)
      const d = arguments[0];
      navigator.serviceWorker.register('/relay.js').then(() => navigator.serviceWorker.ready).then((r) => r.active.state === 'activated' ? d(true) : (r.active.onstatechange = () => d(true)));
    JS
    session.visit '/page'
    expect(worker("{type: 'module'}")).to eq('ran')
    relayed = session.evaluate_async_script(<<~JS)
      const d = arguments[0];
      navigator.serviceWorker.onmessage = (e) => d(e.data);
      navigator.serviceWorker.controller.postMessage(0);
    JS
    expect(relayed).to include(%w[/lib/im.js /m.js], %w[/lib/imdeep.js /lib/im.js], %w[/lib/dyn.js /m.js], %w[/lib/dyndeep.js /lib/dyn.js])
  end

  it "fetches a service worker's module graph without credentials" do
    expect(register('/sw.js', 'module')).to be(true)
    graph = [
      ['/sw.js',         '/page',      nil],
      ['/lib/im.js',     '/sw.js',     nil],
      ['/lib/imdeep.js', '/lib/im.js', nil]
    ]
    expect(seen).to match_array(graph)

    seen.clear
    expect(update).to be(true)
    expect(seen.map {|path, _, cookie| [path, cookie] }).to match_array(graph.map {|path, _, cookie| [path, cookie] })
  end

  # (…a module of it whose URL redirects is the module of the URL it led to — its base URL, what it imports resolved
  # against and referred by it: HTML "fetch a single module script". Chrome 159 starts no service worker of such a graph.)
  it "resolves what a service worker's redirected module imports against where it came from" do
    expect(register('/sw2.js', 'module')).to be(true)
    expect(seen.map {|path, referrer, _| [path, referrer] }).to include(%w[/other/m2.js /sw2.js], %w[/other/beside.js /other/m2.js])
  end

  it "refers a classic service worker's script by the page, and its update's imports" do
    expect(register('/classic.js', 'classic')).to be(true)
    expect(seen).to eq(
      [
        ['/classic.js', '/page',       'c=1'],
        ['/lib/i.js',   '/classic.js', 'c=1']
      ]
    )

    seen.clear
    expect(update).to be(true)
    expect(seen).to eq(
      [
        ['/classic.js', '/page', 'c=1'],
        ['/lib/i.js',   '/page', 'c=1']
      ]
    )
  end

  # (HTML "fetch a classic worker-imported script": its base URL is its response's, as Chrome and Firefox have it)
  it 'resolves a module an imported script imports against that script, where its redirects led' do
    expect(worker('{}', '/import.js')).to eq('ran')
    expect(seen.map {|path, referrer| [path, referrer] }).to eq(
      [
        ['/import.js',  '/page'],
        ['/moved.js',   '/import.js'],
        ['/other/i.js', '/import.js'],
        ['/other/m.js', '/other/i.js']
      ]
    )
  end

  # (…and `about:blank` one of another origin's, whose URL is no page's to read: "creating a classic script")
  it 'resolves none an imported script of another origin imports', :every_host_local do
    expect(worker('{}', '/import-other.js')).to start_with('TypeError')
    expect(seen.map(&:first)).to eq(%w[/import-other.js /other/i.js])
  end
end
