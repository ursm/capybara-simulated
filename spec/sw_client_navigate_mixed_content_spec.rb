# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/https_app_host'
require_relative 'support/poll_until'

# `WindowClient.navigate()` to an http URL, of a client that is https: blocked as mixed content where the client is a
# frame of a secure page (Mixed Content §4.4; WPT client-navigate's "mixed-content iframe"), and never where it is a
# top-level one — a navigation request whose target browsing context has no parent is not mixed content — which is
# navigated there, another origin's, the promise resolving with null.
RSpec.describe 'WindowClient.navigate() and mixed content', :https do
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
          self.addEventListener('message', e => e.waitUntil(self.clients.matchAll().then(async cs => {
            const target = cs.find(c => c.url.endsWith(e.data.on));
            const report = await target.navigate(e.data.to).then(c => c === null ? 'null' : c.url, err => err.constructor.name);
            for (const c of await self.clients.matchAll()) c.postMessage(report);
          })));
        JS
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><title>frame</title>']]
      when '/landed' then [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><title>landed</title>']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset=utf-8><title>page</title><iframe src="/frame"></iframe>
          <script>
            navigator.serviceWorker.addEventListener('message', e => { document.title = 'report:' + e.data; });
            navigator.serviceWorker.register('/sw.js');
          </script>
        HTML
      end
    }
  }
  let(:session) { simulated_session(app) }

  def ask(on:, to:)
    session.visit '/page'
    poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
    session.visit '/page'
    session.execute_script("navigator.serviceWorker.controller.postMessage(#{{on: on, to: to}.to_json})")
  end

  it "rejects a frame's, whose page is secure" do
    ask(on: '/frame', to: 'http://www.example.com/landed')
    expect(session).to have_title('report:TypeError')
  end

  # (…to a host that is not the app's here, where only its https origin is: the navigation is made, and fails there)
  it "navigates a top-level client's" do
    ask(on: '/page', to: 'http://www.example.com/landed')
    poll_until { session.current_url != 'https://www.example.com/page' }
    expect(session.current_url).to eq('http://www.example.com/landed')
  end
end
