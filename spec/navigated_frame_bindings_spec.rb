# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The bindings of a document that is no longer fully active — a frame navigated away, its old window's objects and
# functions still held by the parent's script — whose host went with it: each answers as the spec says for such a
# document, never the engine's own "unknown host function" a call to a host that is gone throws.
RSpec.describe 'the bindings of a navigated frame' do
  # A session whose frame navigated from /f to /g, `setup` run on its old window `w` before it did; the paths asked.
  def navigated(setup)
    requests = []
    s = simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      body = case env['PATH_INFO']
             when '/f', '/g', '/h' then 'frame'
             when '/w.js' then 'onmessage = () => {};'
             else '<title>top</title><iframe src=/f></iframe>'
             end
      type = env['PATH_INFO'].end_with?('.js') ? 'text/javascript' : 'text/html'
      [200, {'content-type' => type}, [type == 'text/html' ? "<!DOCTYPE html><meta charset=utf-8>#{body}" : body]]
    })
    s.visit '/'
    s.execute_script(<<~JS)
      const f = document.querySelector('iframe'), w = f.contentWindow;
      #{setup}
      f.src = '/g';
    JS
    s.evaluate_script('1')
    [s, requests]
  end

  it "reads and writes its localStorage area through a Storage object held of it (HTML's Storage methods; Firefox's)" do
    s, = navigated('window.old = w.localStorage;')
    got = s.evaluate_script("(() => { old.setItem('k', 'v'); return [old.getItem('k'), old.length, localStorage.getItem('k')]; })()")
    expect(got).to eq(['v', 1, 'v'])
  end


  it "refuses to construct a Worker or a SharedWorker (Firefox's InvalidStateError)" do
    s, requests = navigated('window.W = w.Worker; window.SW = w.SharedWorker;')
    got = s.evaluate_script(<<~JS)
      [W, SW].map((C) => { try { new C('/w.js'); return 'made'; } catch (e) { return e.name; } })
    JS
    s.evaluate_script('1')
    expect([got, requests.include?('/w.js')]).to eq([%w[InvalidStateError InvalidStateError], false])
  end

  it 'posts to no one from a BroadcastChannel, which is not eligible for messaging (HTML postMessage step 1)' do
    s, = navigated("window.BC = w.BroadcastChannel; window.shut = new w.BroadcastChannel('c'); shut.close();")
    s.execute_script(<<~JS)
      window.got = [];
      new BroadcastChannel('c').onmessage = (e) => got.push(e.data);
      new BC('c').postMessage('from the old window');
      // (…step 1 before step 2: a closed channel of it throws no InvalidStateError either)
      shut.postMessage('closed');
    JS
    s.evaluate_script('1')
    expect(s.evaluate_script('got')).to eq([])
  end

  it 'returns open and delete requests that are never answered, and a listing that never settles' do
    s, = navigated('window.idb = w.indexedDB;')
    s.execute_script(<<~JS)
      window.fired = [];
      window.requests = [idb.open('db'), idb.deleteDatabase('db')];
      for (const r of requests) for (const t of ['success', 'error', 'upgradeneeded', 'blocked']) r.addEventListener(t, () => fired.push(t));
      idb.databases().then(() => fired.push('listed'), () => fired.push('refused'));
    JS
    s.evaluate_script('1')
    got = s.evaluate_script('[requests.map((r) => [r.constructor.name, r.readyState]), fired]')
    expect(got).to eq([[%w[IDBOpenDBRequest pending], %w[IDBOpenDBRequest pending]], []])
  end

  it "shows no simple dialog (HTML's \"optionally, return true\")" do
    s, = navigated("window.dialogs = w.Function('return [alert(1), confirm(2), prompt(3, \"d\")]');")
    expect(s.evaluate_script('dialogs()')).to eq([nil, false, nil])
  end

  it "carries out no command, nor has one enabled (Chrome's and Firefox's false)" do
    s, = navigated('window.doc = w.document;')
    got = s.evaluate_script("[doc.execCommand('copy'), doc.execCommand('selectAll'), doc.queryCommandEnabled('selectAll')]")
    expect(got).to eq([false, false, false])
  end

  it 'opens no WebSocket connection, the socket left connecting' do
    s, = navigated('window.WS = w.WebSocket;')
    expect(s.evaluate_script("new WS('ws://www.example.com/socket').readyState")).to eq(0)
  end

  it 'makes no child navigable for an iframe in a document with no browsing context either' do
    s, requests = navigated('')
    got = s.evaluate_script(<<~JS)
      [document.implementation.createHTMLDocument(''), new DOMParser().parseFromString('<body>', 'text/html')].map((doc) => {
        const i = doc.createElement('iframe');
        i.src = '/h';
        doc.body.append(i);
        return i.contentWindow;
      })
    JS
    s.evaluate_script('1')
    expect([got, requests.include?('/h')]).to eq([[nil, nil], false])
  end

  it 'makes no child navigable for an iframe inserted into its document (HTML iframe post-connection step 1)' do
    s, requests = navigated('window.doc = w.document;')
    got = s.evaluate_script(<<~JS)
      (() => {
        const i = doc.createElement('iframe');
        i.src = '/h';
        doc.body.append(i);
        return [i.contentWindow, i.contentDocument];
      })()
    JS
    s.evaluate_script('1')
    expect([got, requests.include?('/h')]).to eq([[nil, nil], false])
  end

  it 'calls back at once with POSITION_UNAVAILABLE (Geolocation getCurrentPosition step 1)' do
    s, = navigated('window.geo = w.navigator.geolocation;')
    got = s.evaluate_script(<<~JS)
      (() => {
        const out = [];
        geo.getCurrentPosition(() => out.push('position'), (e) => out.push(e.code));
        return out;
      })()
    JS
    expect(got).to eq([2])
  end
end
