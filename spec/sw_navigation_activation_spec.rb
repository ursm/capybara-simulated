# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# Handle Fetch: "If activeWorker's state is "activating", wait for activeWorker's state to become "activated"" — every
# navigation into the scope of a worker still activating waits for it, whatever navigates: a visit (Chrome's address-bar
# navigation does, measured), a script's, a frame's, a window `window.open` made in the page's isolate, a `noopener`
# window's first (a Browser of its own) — and however long the worker's `activate` waitUntil runs, in the session's
# virtual time, at no wall time of its own, or real work it does (a task running, a fetch) takes (where the navigation
# waits in place: one a script makes, which can't block, deferred until the worker activates). A navigation deferred so
# is made only while it is its navigable's ongoing navigation: one begun since — a `javascript:` URL's too (HTML
# "navigate" sets the ongoing navigation before its `javascript:` branch) — a traversal or a reload, replaced it.
RSpec.describe 'a navigation into the scope of an activating service worker', :every_host_local, :https do
  include PollUntil

  let(:activation_ms) { 80_000 }
  let(:activate) { "new Promise((r) => setTimeout(r, #{activation_ms}))" }
  let(:session) do
    activate = self.activate
    simulated_session(lambda {|env|
      html = ->(body) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{body}"]] }
      case env['PATH_INFO']
      when '/sw.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', (e) => e.waitUntil(#{activate}));
          self.addEventListener('fetch', (e) => {
            if (new URL(e.request.url).pathname.startsWith('/sw/')) {
              e.respondWith(new Response('<!doctype html><title>FROM-SW</title>', {headers: {'content-type': 'text/html'}}));
            }
          });
        JS
      when '/reg'
        html.(<<~HTML)
          <title>reg</title><a id=blank href=/sw/blank target=_blank>blank</a>
          <script>
            navigator.serviceWorker.register('/sw.js', {scope: '/sw/'}).then((r) => {
              const worker = r.installing || r.waiting || r.active;
              const seen = () => { if (worker.state === 'activating') document.title = 'activating'; };
              seen();
              worker.addEventListener('statechange', seen);
            });
          </script>
        HTML
      when '/slow'
        sleep 0.2
        [200, {'content-type' => 'text/plain'}, ['ok']]
      when '/events' then [200, {'content-type' => 'text/event-stream'}, Enumerator.new {|y| sleep 0.2; y << "data: hi\n\n" }]
      else html.("<title>NET#{env['PATH_INFO']}</title>")
      end
    })
  end

  def read(expr) = session.evaluate_script(expr)

  before do
    session.visit 'https://a.test/reg'
    expect(poll_until { read('document.title') == 'activating' }).to be(true)
  end

  it 'waits on a visit' do
    session.visit 'https://a.test/sw/visit'
    expect([session.title, read('!!navigator.serviceWorker.controller')]).to eq(['FROM-SW', true])
  end

  it "waits on a script's" do
    session.execute_script("location.href = '/sw/location'")
    expect(session).to have_title('FROM-SW')
  end

  # (…a frame's built in a script, which no wait may block: deferred, made again as the worker activates — as the page's
  # clock moves on)
  context 'with a shorter activation' do
    let(:activation_ms) { 500 }

    it "waits on a frame's" do
      session.execute_script("const f = document.createElement('iframe'); f.src = '/sw/frame'; document.body.append(f)")
      expect(session).to have_css('iframe')
      expect(poll_until { read('frames[0]?.document.title') == 'FROM-SW' }).to be(true)
    end
  end

  it "waits on a window's `window.open` made in the page's isolate" do
    session.execute_script("window.w = open('/sw/pop')")
    expect(poll_until { read('w.document.title') == 'FROM-SW' }).to be(true)
  end

  context 'with an activation that works: a task running' do
    let(:activate) { '(async () => { let x = 0; for (let i = 0; i < 1e8; i++) x += i; return x; })()' }

    it 'waits on a visit, in place' do
      session.visit 'https://a.test/sw/visit'
      expect([session.title, session.current_url]).to eq(['FROM-SW', 'https://a.test/sw/visit'])
    end
  end

  context 'with an activation that works: a fetch' do
    let(:activate) { "fetch('/slow').then((r) => r.text())" }

    it 'waits on a visit, in place' do
      session.visit 'https://a.test/sw/visit'
      expect([session.title, session.current_url]).to eq(['FROM-SW', 'https://a.test/sw/visit'])
    end
  end

  context 'with an activation that works: an EventSource its reader reads for it' do
    let(:activate) { "new Promise((r) => { const es = new EventSource('/events'); es.onmessage = () => { es.close(); r(); }; })" }

    it 'waits on a visit, in place' do
      session.visit 'https://a.test/sw/visit'
      expect([session.title, session.current_url]).to eq(['FROM-SW', 'https://a.test/sw/visit'])
    end
  end

  context 'with an activation that waits on a page' do
    let(:activate) { "new Promise((r) => self.addEventListener('message', (m) => { if (m.data === 'go') r(); }))" }

    def activate!
      session.execute_script("navigator.serviceWorker.getRegistration('/sw/').then((r) => (r.active || r.waiting || r.installing).postMessage('go'))")
    end

    it 'makes a deferred visit once the worker activates' do
      session.visit 'https://a.test/sw/visit'
      expect(session.title).to eq('activating')
      activate!
      expect(session).to have_title('FROM-SW')
    end

    it 'makes none another navigation replaced' do
      session.visit 'https://a.test/sw/first'
      session.visit 'https://a.test/second'
      expect(session.title).to eq('NET/second')
      activate!
      expect(session.has_title?('FROM-SW', wait: 0.5)).to be(false)
      expect(session.current_url).to eq('https://a.test/second')
    end

    # (…which HTML "navigate" has it replace, and neither browser: session_history.rs `begin_javascript`)
    it "makes one a `javascript:` URL's navigation was begun after" do
      session.execute_script("location.href = '/sw/first'")
      session.execute_script("location.href = 'javascript:void(document.title = \"JS\")'")
      expect(session).to have_title('JS')
      activate!
      expect(session).to have_title('FROM-SW')
    end

    # HTML "navigate": the page asked whether it may be unloaded first ("check if unloading is canceled", in parallel
    # before the fetch whose Handle Fetch waits on the worker) — once, the parked navigation going on with no second ask.
    it 'asks the page whether it may be unloaded once, before it parks' do
      session.execute_script("localStorage.asked = 0; addEventListener('beforeunload', () => { localStorage.asked++; }); location.href = '/sw/first'")
      expect(session.title).to eq('activating')
      activate!
      expect(session).to have_title('FROM-SW')
      expect(read('localStorage.asked')).to eq('1')
    end

    # …and the page it would leave lives on while it waits, as a page whose navigation's response is awaited does: what
    # its tasks plan meanwhile — a timer's `location` — is a navigation of its own, which ends the parked one ("this will
    # abort other ongoing navigations").
    it "makes none a navigation the page's timer planned as it waited replaced" do
      session.execute_script("setTimeout(() => { location.href = '/later'; }, 1000); location.href = '/sw/first'")
      expect(session).to have_title('NET/later')
      activate!
      expect(session.has_title?('FROM-SW', wait: 0.5)).to be(false)
      expect(session.current_url).to eq('https://a.test/later')
    end

    it 'makes none a reload replaced' do
      session.execute_script("location.href = '/sw/first'")
      session.execute_script('location.reload()')
      expect(session).to have_title('activating')
      activate!
      expect(session.has_title?('FROM-SW', wait: 0.5)).to be(false)
      expect(session.current_url).to eq('https://a.test/reg')
    end
  end

  it "waits on a noopener window's first" do
    session.find('#blank').click
    session.within_window(session.windows.last) { expect(session).to have_title('FROM-SW') }
  end
end

# …a traversal's too, whose step is applied only as the entry's document is made (HTML "apply the history step"): one a
# navigation replaced while it waited left the history where it was, the replacing one's entry after the page's.
RSpec.describe 'a traversal into the scope of an activating service worker', :every_host_local, :https do
  include PollUntil

  let(:session) do
    simulated_session(lambda {|env|
      html = ->(body) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{body}"]] }
      case env['PATH_INFO']
      when '/sw.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', (e) => e.waitUntil(new Promise(() => {})));
          self.addEventListener('fetch', (e) => {
            if (new URL(e.request.url).pathname.startsWith('/sw/')) {
              e.respondWith(new Response('<!doctype html><title>FROM-SW</title>', {headers: {'content-type': 'text/html'}}));
            }
          });
        JS
      when '/reg'
        html.(<<~HTML)
          <title>reg</title>
          <script>
            navigator.serviceWorker.register('/sw.js', {scope: '/sw/'}).then((r) => {
              const worker = r.installing || r.waiting || r.active;
              const seen = () => { if (worker.state === 'activating') document.title = 'activating'; };
              seen();
              worker.addEventListener('statechange', seen);
            });
          </script>
        HTML
      else html.("<title>NET#{env['PATH_INFO']}</title>")
      end
    })
  end

  it 'leaves the history where it was when a navigation replaced it' do
    session.visit 'https://a.test/sw/x'
    session.visit 'https://a.test/reg'
    expect(poll_until { session.evaluate_script('document.title') == 'activating' }).to be(true)
    session.go_back
    expect(session.title).to eq('activating')
    session.visit 'https://a.test/second'
    expect(session.evaluate_script('history.length')).to eq(3)
    session.go_back
    expect(session.current_url).to eq('https://a.test/reg')
  end
end
