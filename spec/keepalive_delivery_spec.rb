# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A keepalive fetch's request runs on a thread of its own, outliving the realm that made it; its answer reaches that
# realm as it comes, on a task of its own (Browser#deliver_keepalives, a worker's by its inbox) — a window's, a frame's,
# a worker's — and a wait for what the page does with it waits for it, as for any fetch under way.
RSpec.describe 'a keepalive fetch' do
  include PollUntil

  let(:app) {
    worker = "fetch('/slow?w', {keepalive: true}).then(r => r.text()).then(t => postMessage('worker:' + t));"
    lambda {|env|
      case env['PATH_INFO']
      when '/slow'
        sleep(env['QUERY_STRING'] == 'beacon' ? 0.5 : 0.2)
        [200, {'content-type' => 'text/plain'}, ["ok #{env['QUERY_STRING']}"]]
      when '/worker.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>frame']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><p id=out></p>']]
      end
    }
  }

  it "answers the window's, a frame's and a worker's as each comes, and a wait waits for it" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      const out = document.getElementById('out');
      fetch('/slow?page', {keepalive: true}).then(r => r.text()).then(t => { out.textContent = t; });
      window.__got = [];
      const f = document.createElement('iframe');
      f.src = '/frame';
      f.onload = () => f.contentWindow.fetch('/slow?frame', {keepalive: true}).then(r => r.text()).then(t => __got.push('frame:' + t));
      document.body.append(f);
      new Worker('/worker.js').onmessage = (e) => __got.push(e.data);
    JS
    expect(session).to have_css('#out', text: 'ok page')
    expect(poll_until { session.evaluate_script('__got.length == 2 && __got.slice().sort()') }).to eq(['frame:ok frame', 'worker:ok w'])
  end

  # …and one the page's document left behind answers no one: the next page waits for nothing of it.
  it 'is waited for by no document after the one that made it' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("fetch('/slow?beacon', {keepalive: true})")
    session.visit '/frame'
    expect(session.driver.browser.keepalive_pending?).to be(false)
  end
end
