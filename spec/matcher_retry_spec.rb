# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A matcher that failed sleeps before it tries again, and a browser's page lives through that sleep. Capybara asks the
# driver whether to try again as it is about to sleep (`Driver#wait?`), so that is where the page's time passes for a try
# that moved none of it (`Browser#retry_wait?`) — and a modal is waited for the same way.
RSpec.describe 'a failed matcher sleeping before its next try' do
  def page_app(body)
    html = "<!doctype html><html><head><meta charset=utf-8></head><body>#{body}</body></html>"
    ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
  end

  def counting_tries(session)
    tries = 0
    allow(session.driver).to receive(:wait?).and_wrap_original {|original|
      tries += 1
      original.call
    }
    yield
    tries
  end

  # The match is there but filtered out — hidden until the page's timer shows it — so the find that fails moves no
  # time, and every later try read the same hidden element until the wall clock let a find step the page
  # (`timer_wait_elapsed?`): about five tries for a 50 ms timer set just before.
  it 'lets the page live through the sleep after a try that moved no time' do
    s = simulated_session(page_app('<div id="menu" style="display: none">menu</div>'))
    s.visit '/'
    s.execute_script("setTimeout(() => { document.getElementById('menu').style.display = 'block'; }, 50)")

    tries = counting_tries(s) { s.find('#menu') }
    expect(tries).to eq(1)
  end

  # The step is the sleep's: Capybara asks before a matcher's first find too (an XPath query with `text:`, building its
  # expression) and as the wait runs out, and neither sleeps — the page a matcher only looks at stays as it was.
  context 'with no sleep to follow' do
    def saving_app = page_app(<<~HTML)
      <p id="st">Saving</p>
      <script>setTimeout(() => { document.getElementById('st').textContent = 'Saved'; }, 80);</script>
    HTML

    it 'reads the page as it is on the first try of an XPath text query' do
      s = simulated_session(saving_app)
      s.visit '/'
      expect(s.has_css?('#st')).to be(true)

      expect(s.has_selector?(:xpath, '//p', text: 'Saving')).to be(true)
    end

    it 'leaves the page as it was after a matcher with no wait fails' do
      s = simulated_session(saving_app)
      s.visit '/'

      expect(s.has_no_css?('#st', wait: 0)).to be(false)
      expect(s.driver.browser.peek_script("document.getElementById('st').textContent")).to eq('Saving') # clock-free
    end

    # …nor later, by a sleep of someone else's: the page asked anything first, the debt is gone.
    it 'leaves the page as it was for a later sleep once it was asked something else' do
      s = simulated_session(saving_app)
      s.visit '/'

      expect(s.has_no_css?('#st', wait: 0)).to be(false)
      expect(s.driver.browser.peek_script("document.getElementById('st').textContent")).to eq('Saving')
      sleep 0.02
      expect(s.driver.browser.peek_script("document.getElementById('st').textContent")).to eq('Saving')
    end
  end

  context 'a modal' do
    it 'is still taken when the page raises it later in the wait' do
      s = simulated_session(page_app('<p>idle</p>'))
      s.visit '/'

      message = s.accept_alert(wait: 2) { s.execute_script("setTimeout(() => alert('late'), 300)") }
      expect(message).to eq('late')
    end

    # A page with nothing left to run raises nothing however long it is watched (Avo's `expect { accept_alert }
    # .to raise_error(Capybara::ModalNotFound)`, which sat out its whole wait).
    it 'is given up on at once by a page with nothing left to run' do
      s = simulated_session(page_app('<p>idle</p>'))
      s.visit '/'

      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      expect { s.accept_alert(wait: 3) }.to raise_error(Capybara::ModalNotFound)
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 1
    end

    # …after a click too, whose page changed and then had nothing left to run (Avo's `accept_alert { click_on 'Go back'
    # }`, a Turbo visit that raised none): the grace a matcher's re-read is given then runs no script.
    it 'is given up on at once after a click whose page raises none' do
      s = simulated_session(page_app(<<~HTML))
        <button id="quiet">quiet</button>
        <button id="later" onclick="setTimeout(() => { this.textContent = 'done'; }, 50)">later</button>
      HTML
      s.visit '/'

      %w[quiet later].each do |id|
        started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        expect { s.accept_alert(wait: 3) { s.click_button id } }.to raise_error(Capybara::ModalNotFound)
        expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 1
      end
    end

    # …nor one the response of a fetch the click made raises: the page waits on it as on a timer of its own.
    it 'is still taken when a fetch the click made raises it' do
      html = page_app(%(<button id="b" onclick="fetch('/late').then((r) => r.text()).then((t) => alert(t))">b</button>))
      s = simulated_session(lambda {|env|
        next html.call(env) unless env['PATH_INFO'] == '/late'

        sleep 0.3
        [200, {'content-type' => 'text/plain'}, ['late']]
      })
      s.visit '/'

      expect(s.accept_alert(wait: 3) { s.click_button 'b' }).to eq('late')
    end

    # …nor one something the page's work under way does not show still brings: an image's `error` once its slow response
    # lands, a shared worker's reply over its port after a timer of its own, a service worker's to its client after a
    # fetch of its own.
    context 'raised by what the page does not show under way' do
      def routed(body, routes)
        html = page_app(body)
        ->(env) { (routes[env['PATH_INFO']] || html).call(env) }
      end

      def script(src) = ->(_) { [200, {'content-type' => 'text/javascript'}, [src]] }

      def slow(status = 200)
        lambda {|_|
          sleep 0.3
          [status, {'content-type' => 'text/plain'}, ['x']]
        }
      end

      it 'takes one an image raises' do
        s = simulated_session(routed(<<~HTML, '/missing.png' => slow(404)))
          <button id="b" onclick="const i = new Image(); i.onerror = () => alert('img'); i.src = '/missing.png'">b</button>
        HTML
        s.visit '/'

        expect(s.accept_alert(wait: 3) { s.click_button 'b' }).to eq('img')
      end

      it 'takes one a shared worker raises' do
        shared = "onconnect = (e) => { const p = e.ports[0]; p.postMessage('ready'); p.onmessage = () => setTimeout(() => p.postMessage('shared'), 300); };"
        s = simulated_session(routed(<<~HTML, '/shared.js' => script(shared)))
          <button id="b" onclick="w.port.postMessage(1)">b</button>
          <script>
            var w = new SharedWorker('/shared.js');
            w.port.onmessage = (e) => e.data === 'ready' ? document.body.classList.add('ready') : alert(e.data);
          </script>
        HTML
        s.visit '/'
        expect(s).to have_css('body.ready') # (…connected: a worker still booting is work under way, waited on anyway)

        expect(s.accept_alert(wait: 3) { s.click_button 'b' }).to eq('shared')
      end

      it 'takes one a service worker raises' do
        sw = "onmessage = (e) => e.waitUntil(fetch('/late').then((r) => r.text()).then(() => e.source.postMessage('sw')));"
        s = simulated_session(routed(<<~HTML, '/sw.js' => script(sw), '/late' => slow))
          <button id="b" onclick="navigator.serviceWorker.ready.then((r) => r.active.postMessage(1))">b</button>
          <script>
            navigator.serviceWorker.register('/sw.js');
            navigator.serviceWorker.ready.then(() => document.body.classList.add('ready'));
            navigator.serviceWorker.onmessage = (e) => alert(e.data);
          </script>
        HTML
        s.visit '/'
        expect(s).to have_css('body.ready')

        expect(s.accept_alert(wait: 3) { s.click_button 'b' }).to eq('sw')
      end
    end

    # …nor, the grace the click armed still running, where a channel the server pushes through is open, whose message may.
    it 'is still taken when a stream open on the page brings it after the click' do
      release = Queue.new
      html = page_app(<<~HTML)
        <button id="b">b</button>
        <script>new EventSource('/stream').onmessage = (e) => { if (e.data !== 'open') alert(e.data); };</script>
      HTML
      s = simulated_session(lambda {|env|
        next html.call(env) unless env['PATH_INFO'] == '/stream'

        [200, {'content-type' => 'text/event-stream'}, Enumerator.new {|y| y << "data: open\n\n" << "data: #{release.pop}\n\n" }]
      })
      s.visit '/'

      Thread.new { sleep 0.3; release << 'pushed' }
      expect(s.accept_alert(wait: 3) { s.click_button 'b' }).to eq('pushed')
    end
  end
end
