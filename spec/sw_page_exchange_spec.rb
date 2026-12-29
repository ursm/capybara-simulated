# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What passes between a page and its service worker where Chrome 159 and Firefox 162 alike do other than the driver did, or
# than the text says.
RSpec.describe 'a page and its service worker' do
  let(:requests) { [] }
  let(:worker) {
    <<~JS
      self.addEventListener('message', (e) => {
        if (e.data === 'late') {
          const extend = () => { try { e.waitUntil(Promise.resolve()); return 'extended'; } catch (error) { return error.name; } };
          const held = new Promise((resolve) => setTimeout(resolve, 0));
          e.waitUntil(held);
          held.then(() => {}).then(() => e.source.postMessage(extend()));
          return;
        }
        fetch(e.data).then((r) => r.text()).then((text) => e.source.postMessage(text), (error) => e.source.postMessage(error.name));
      });
    JS
  }
  let(:session) {
    simulated_session(->(env) {
      requests << env.values_at('PATH_INFO', 'HTTP_REFERER')
      case env['PATH_INFO']
      when '/sw.js'         then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/moved.js'      then [302, {'location' => '/sw.js'}, []]
      when '/preload.js'    then [200, {'content-type' => 'text/javascript'}, [<<~JS]]
        self.addEventListener('activate', (e) => e.waitUntil(self.registration.navigationPreload.enable()));
        self.addEventListener('fetch', (e) => { if (e.request.mode === 'navigate') e.respondWith(e.preloadResponse.then((r) => { types.push(r.type); return r; })); });
        const types = [];
        self.addEventListener('message', (e) => e.source.postMessage(types));
      JS
      when '/preload/moved' then [302, {'location' => '/landing', 'referrer-policy' => 'origin'}, []]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>page</p>']]
      end
    }).tap {|s| s.visit '/page' }
  }

  # `steps`' answer, the service worker of the scope /preload/ active as `worker`.
  def answer(steps, script: '/sw.js')
    session.evaluate_async_script(<<~JS, script)
      const done = arguments[1];
      const reply = () => new Promise((resolve) => { navigator.serviceWorker.onmessage = (e) => resolve(e.data); });
      const url = URL.createObjectURL(new Blob(['made before']));
      (async () => {
        const registration = await navigator.serviceWorker.register(arguments[0], {scope: '/preload/'});
        const worker = registration.installing;
        await new Promise((resolve) => worker.addEventListener('statechange', () => worker.state === 'activated' && resolve()));
        #{steps}
      })().then(done, (error) => done(error.name));
    JS
  end

  it 'share the blob URLs the page makes, before the worker and after' do
    expect(answer(<<~JS)).to eq(['made before', 'made after'])
      const read = (url) => { worker.postMessage(url); return reply(); };
      return [await read(url), await read(URL.createObjectURL(new Blob(['made after'])))];
    JS
  end

  it 'exchange nothing once the page is gone' do
    expect(answer(<<~JS)).to eq('InvalidStateError')
      const frame = document.createElement('iframe');
      frame.src = '/preload/frame';
      await new Promise((resolve) => { frame.onload = resolve; document.body.append(frame); });
      const held = frame.contentWindow.navigator.serviceWorker.controller;
      frame.remove();
      held.postMessage('x');
    JS
  end

  it 'let an event be extended for as long as the promise given is unsettled, and no microtask longer' do
    expect(answer("worker.postMessage('late'); return reply();")).to eq('InvalidStateError')
  end

  # (…an update's a TypeError: Service Workers' and Chrome's, where Firefox has a SecurityError)
  it 'refuse to register a script behind a redirect with a SecurityError' do
    expect(answer('', script: '/moved.js')).to eq('SecurityError')
  end

  it "follow a preload's redirect, under the referrer policy it came with" do
    expect(answer(<<~JS, script: '/preload.js')).to eq(['/landing', ['opaqueredirect']])
      const frame = document.createElement('iframe');
      frame.src = '/preload/moved';
      await new Promise((resolve) => { frame.onload = resolve; document.body.append(frame); });
      worker.postMessage('types');
      return [frame.contentWindow.location.pathname, await reply()];
    JS
    expect(requests.assoc('/landing').last).to eq('http://www.example.com/')
  end
end
