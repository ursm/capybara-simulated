# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A subresource a service worker answers with a response its own fetch was redirected to: the request's redirect mode is
# `follow`, under which Fetch's "HTTP fetch" takes one, as Chrome 159 and Firefox 162 do (2026-12-31).
RSpec.describe 'a redirected response a service worker answers a subresource with' do
  include PollUntil

  let(:app) {
    lambda {|env|
      script = ->(body) { [200, {'content-type' => 'text/javascript', 'cache-control' => 'no-store'}, [body]] }
      case env['PATH_INFO']
      when %r{\A/from/(.*)} then [302, {'location' => "/to/#{$1}"}, []]
      when '/to/a.js'       then script.('told.push("ran")')
      when '/to/m.js'       then script.('told.push("ran a module")')
      when '/to/w.js'       then script.('export default "ran in a worker"')
      when '/to/a.css'      then [200, {'content-type' => 'text/css'}, ['p { color: rgb(255, 0, 0) }']]
      when '/worker.js'     then script.('import told from "/asked/w.js"; postMessage(told)')
      when '/sw.js'
        script.(<<~JS)
          addEventListener('install', () => skipWaiting());
          addEventListener('activate', (e) => e.waitUntil(clients.claim()));
          addEventListener('fetch', (e) => {
            const { pathname } = new URL(e.request.url);
            if (pathname.startsWith('/asked/')) e.respondWith(fetch(pathname.replace('asked', 'from')));
          });
        JS
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><title>page</title><p>text</p>']]
      end
    }
  }

  it 'is what the page loads' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      window.told = [];
      const add = (name, members) => new Promise((settled) => {
        const el = Object.assign(document.createElement(name), members);
        el.onload = settled;
        el.onerror = () => settled(told.push('error of ' + (members.src ?? members.href)));
        document.head.append(el);
      });
      navigator.serviceWorker.oncontrollerchange = async () => {
        await add('script', {src: '/asked/a.js'});
        await add('script', {src: '/asked/m.js', type: 'module'});
        await add('link', {rel: 'stylesheet', href: '/asked/a.css'});
        told.push(getComputedStyle(document.querySelector('p')).color);
        const worker = new Worker('/worker.js', {type: 'module'});
        worker.onmessage = (e) => told.push(e.data);
        worker.onerror = () => told.push('error of the worker');
      };
      navigator.serviceWorker.register('/sw.js');
    JS
    poll_until { session.evaluate_script('told.length') == 4 }
    expect(session.evaluate_script('told')).to eq(['ran', 'ran a module', 'rgb(255, 0, 0)', 'ran in a worker'])
  end
end
