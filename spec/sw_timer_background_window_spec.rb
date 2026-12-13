# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A service worker's timers fall due on the clock of the window that hosts the session's workers (`Browser#sw_host`),
# so a wait in ANY window has to run that window's event loop: a worker that posts to its clients from a timer never
# posted while the test waited only inside a second window, whose polls stepped the host for its own timers and work
# under way but not for a worker's timer.
RSpec.describe "a service worker's timer while another window is the one waited in" do
  let(:app) {
    lambda {|env|
      if env['PATH_INFO'] == '/sw.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
          self.addEventListener('message', (e) => e.waitUntil(new Promise((r) => setTimeout(r, 400)).then(async () => {
            for (const c of await self.clients.matchAll({includeUncontrolled: true})) c.postMessage('from the worker');
          })));
          self.addEventListener('fetch', (e) => { if (e.request.url.endsWith('/answer')) e.respondWith(fetch('/slow')); });
        JS
      elsif env['PATH_INFO'] == '/slow'
        sleep 2
        [200, {'content-type' => 'text/plain'}, ['a slow answer']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset=utf-8><div id=o>waiting</div>
          <script>
            navigator.serviceWorker.addEventListener('message', (e) => { document.getElementById('o').textContent = e.data; });
            navigator.serviceWorker.register('/sw.js');
          </script>
        HTML
      end
    }
  }
  let(:session) { simulated_session(app) }

  def controlled
    poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
  end

  before do
    session.visit '/'
    controlled
  end

  it 'reaches a second window the test waits in, asked from the first' do
    other = session.open_new_window
    session.within_window(other) do
      session.visit '/other'
      controlled
    end
    session.execute_script("navigator.serviceWorker.controller.postMessage('go')")
    session.within_window(other) { expect(session).to have_text('from the worker') }
    expect(session).to have_text('from the worker', wait: 0)
  end

  it 'reaches it asked from the second window itself' do
    session.within_window(session.open_new_window) do
      session.visit '/other'
      controlled
      session.execute_script("navigator.serviceWorker.controller.postMessage('go')")
      expect(session).to have_text('from the worker')
    end
  end

  # …and its answer to a request is work under way for the window that made it, however long it takes: a matcher there
  # gave up on it once its polls had seen the page idle for IDLE_SETTLE_POLLS of them, where one in the window hosting the
  # worker waited.
  it "keeps a matcher of the second window's waiting for an answer to its page's request" do
    stub_const 'Capybara::Simulated::Browser::IDLE_SETTLE_POLLS', 5
    stub_const 'Capybara::Simulated::Browser::POLLING_GRACE_POLLS', 2
    session.within_window(session.open_new_window) do
      session.visit '/other'
      controlled
      session.execute_script("fetch('/answer').then((r) => r.text()).then((t) => { document.getElementById('o').textContent = t; })")
      expect(session).to have_text('a slow answer', wait: 10)
    end
  end
end
