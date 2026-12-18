# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'

# A worker's timers run on the window's virtual time (Browser#worker_due_within, `worker_now`): its clock starts where
# the window's stands as `new Worker()` runs, a window step stops at a worker's timer, the worker runs it at that time,
# the window goes on to the step's end (V8Runtime#run_loop_step) — so a page timer fires at its own virtual time however
# busy a worker's interval is, and what a worker posts on its interval reaches the page between the page's timers in the
# same order every run, however loaded the machine. (Virtual time read as the driver keeps it, `virtualNow`: a page's
# `performance.now()` adds the real time the driver spent too — timers.js `platformDateNow`.)
RSpec.describe 'a worker beside a page timer, on one virtual time', engine_global: true do
  def fire_time(interval, delay)
    sw = "self.addEventListener('install', () => self.skipWaiting()); self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));" +
         (interval ? "setInterval(() => { self.n = (self.n || 0) + 1; }, #{interval});" : '')
    page = '<!doctype html><meta charset=utf-8><body>' \
           "<button onclick=\"const v0 = RustyRacer.steps.virtualNow(); setTimeout(() => { const i = document.createElement('i'); i.id = 'done'; i.textContent = Math.round(RustyRacer.steps.virtualNow() - v0); document.body.append(i); }, #{delay})\">b</button>"
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, [page]]
    })
    session.visit '/a'
    session.execute_script("navigator.serviceWorker.register('/sw.js')")
    poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
    session.visit '/a'
    session.click_button 'b'
    session.find('#done', wait: 10).text.to_i
  end

  [nil, 0, 4, 16].each do |interval|
    [300, 3000].each do |delay|
      it "fires a #{delay} ms page timer at its time beside #{interval ? "a #{interval} ms service worker interval" : 'a service worker'}" do
        expect(fire_time(interval, delay)).to eq(delay)
      end
    end
  end

  # (…a dedicated and a shared worker's 100 ms intervals, each from the time it was made, read by the page's timers)
  it "hears a dedicated and a shared worker's interval at their times" do
    session = simulated_session(lambda {|env|
      interval = 'setInterval(() => (globalThis.out || self).postMessage(i++), 100);'
      next [200, {'content-type' => 'text/javascript'}, ["let i = 0; #{interval}"]] if env['PATH_INFO'] == '/w.js'
      next [200, {'content-type' => 'text/javascript'}, ["let i = 0; onconnect = (e) => { globalThis.out = e.ports[0]; #{interval} };"]] if env['PATH_INFO'] == '/s.js'

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset=utf-8><script>
        globalThis.log = []; let last = null, shared = null;
        new Worker('/w.js').onmessage = (e) => { last = e.data; };
        new SharedWorker('/s.js').port.onmessage = (e) => { shared = e.data; };
        [250, 550, 1050, 2050].forEach((t) => setTimeout(() => log.push(`${t}:${last}/${shared}`), t));
        </script>
      HTML
    })
    session.visit '/a'
    expect(poll_until { l = session.evaluate_script('log'); l.size == 4 && l }).to eq(%w[250:1/1 550:4/4 1050:9/9 2050:19/19])
  end

  # (…and a worker inside a long call — ~300 ms of CPU a message — waited for, its own `Date.now()` moving on: only one
  # that leaves a tick unanswered a round-trip budget (an endless loop) runs on its own, out of the lockstep. What it
  # posts after a long call carries its time, 300 ms on, and lands on the page then, after the page's timers due before
  # it (timers.js `atItsTime`): its interval's ticks heard as late as its calls held them up, its echoes 300 ms after
  # each post — no longer as if its calls took no time.)
  it "hears a worker busy in a long call at its times" do
    session = simulated_session(lambda {|env|
      worker = "let i = 0; setInterval(() => postMessage('t' + i++), 100);" \
               'onmessage = (e) => { const end = Date.now() + 300; while (Date.now() < end) {} postMessage(`e${e.data}`); };'
      next [200, {'content-type' => 'text/javascript'}, [worker]] if env['PATH_INFO'] == '/w.js'

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset=utf-8><script>
        globalThis.log = []; let last = null, echoes = 0;
        const w = new Worker('/w.js');
        w.onmessage = (e) => { if (String(e.data)[0] === 'e') echoes++; else last = e.data; };
        [100, 400, 700].forEach((t) => setTimeout(() => w.postMessage(t), t));
        [250, 550, 1050, 2050, 4050].forEach((t) => setTimeout(() => log.push(`${t}:${last}:${echoes}`), t));
        </script>
      HTML
    })
    session.visit '/a'
    expect(poll_until(timeout: 20) { l = session.evaluate_script('log'); l.size == 5 && l }).to eq(%w[250:t0:0 550:t2:1 1050:t5:2 2050:t13:3 4050:t33:3])
  end

  # (…and what a service worker posts while the window waits on its answer in place — a frame's navigation it answers off
  # a 300 ms timer — heard after the page's timers due before it and before those due after, an unrelated worker's clock
  # no part of it)
  [false, true].each do |extra|
    it "orders a service worker's message posted while the window waited on it#{' beside another worker' if extra}" do
      sw = "self.addEventListener('install', () => self.skipWaiting()); self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));" \
           "self.addEventListener('fetch', e => { if (!e.request.url.includes('/slow')) return;" \
           "setTimeout(() => self.clients.matchAll().then(cs => cs.forEach(c => c.postMessage('m200'))), 200);" \
           "e.respondWith(new Promise(r => setTimeout(() => r(new Response('<p>ok', {headers: {'content-type': 'text/html'}})), 300))); });"
      page = <<~HTML
        <!doctype html><meta charset=utf-8><script>globalThis.log = []; navigator.serviceWorker.onmessage = (e) => log.push(e.data);</script>
        <button onclick="if (#{extra}) new Worker('/dw.js'); [50, 100, 400].forEach((t) => setTimeout(() => log.push('t' + t), t));
          setTimeout(() => { const f = document.createElement('iframe'); f.src = '/slow'; f.onload = () => log.push('frame'); document.body.append(f); }, 10)">b</button>
      HTML
      session = simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'
        next [200, {'content-type' => 'text/javascript'}, ['let i = 0; setInterval(() => postMessage(i++), 1000);']] if env['PATH_INFO'] == '/dw.js'

        [200, {'content-type' => 'text/html'}, [page]]
      })
      session.visit '/a'
      session.execute_script("navigator.serviceWorker.register('/sw.js')")
      poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
      session.visit '/a'
      session.click_button 'b'
      expect(poll_until { l = session.evaluate_script('log'); l.size == 5 && l }).to eq(%w[t50 t100 m200 frame t400])
    end
  end

  # (…and a dedicated worker's main script a service worker answers off a 300 ms timer, which the worker's own thread
  # waits on in place (Browser#await_worker_reply off the window's thread): the service worker's timers run at the
  # window's times all the same, what it posts meanwhile reaches the page at its time, nothing of the page's touched from
  # the worker's thread, and the worker, waiting, holds up no step of the window's)
  it "hears a worker whose main script a service worker answers late at its times" do
    sw = "self.addEventListener('install', () => self.skipWaiting()); self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));" \
         "self.addEventListener('fetch', e => { if (!e.request.url.endsWith('/w.js')) return;" \
         "setTimeout(() => self.clients.matchAll().then(cs => cs.forEach(c => c.postMessage('m100'))), 100);" \
         "e.respondWith(new Promise(r => setTimeout(() => r(new Response(\"postMessage('w')\", {headers: {'content-type': 'text/javascript'}})), 300))); });"
    page = <<~HTML
      <!doctype html><meta charset=utf-8><script>globalThis.log = []; navigator.serviceWorker.onmessage = (e) => log.push(e.data);</script>
      <button onclick="[50, 200, 500].forEach((t) => setTimeout(() => log.push('t' + t), t)); new Worker('/w.js').onmessage = (e) => log.push(e.data)">b</button>
    HTML
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, [page]]
    })
    session.visit '/a'
    session.execute_script("navigator.serviceWorker.register('/sw.js')")
    poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
    session.visit '/a'
    session.click_button 'b'
    expect(poll_until { l = session.evaluate_script('log'); l.size == 5 && l }).to eq(%w[t50 m100 t200 w t500])
  end

  # (…and its sync XHR, which the service worker answers off a 300 ms timer of its own: a request one worker waits on in
  # place is taken by the other at the time it was made, the window going no further meanwhile — so the timer starts
  # then, however late the service worker's thread gets to it on a loaded machine (worker_records.rs `due_at`, `asked`))
  it "hears a worker whose sync XHR a service worker answers late at its time" do
    sw = "self.addEventListener('install', () => self.skipWaiting()); self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));" \
         "self.addEventListener('fetch', e => { const path = new URL(e.request.url).pathname;" \
         "if (path === '/w.js') { setTimeout(() => self.clients.matchAll().then(cs => cs.forEach(c => c.postMessage('m100'))), 100);" \
         "e.respondWith(new Response(\"const x = new XMLHttpRequest(); x.open('GET', '/x', false); x.send(); postMessage('w:' + x.responseText)\", {headers: {'content-type': 'text/javascript'}})); }" \
         "if (path === '/x') e.respondWith(new Promise(r => setTimeout(() => r(new Response('sw')), 300))); });"
    page = <<~HTML
      <!doctype html><meta charset=utf-8>
      <script>globalThis.log = []; const at = (l) => log.push(`${l}@${Math.round(RustyRacer.steps.virtualNow() - t0)}`); navigator.serviceWorker.onmessage = (e) => at(e.data);</script>
      <button onclick="globalThis.t0 = RustyRacer.steps.virtualNow(); [50, 200, 500, 900].forEach((t) => setTimeout(() => at('t' + t), t)); new Worker('/w.js').onmessage = (e) => at(e.data)">b</button>
    HTML
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, [page]]
    })
    session.visit '/a'
    session.execute_script("navigator.serviceWorker.register('/sw.js')")
    poll_until { session.evaluate_script('navigator.serviceWorker.controller !== null') }
    session.visit '/a'
    session.click_button 'b'
    expect(poll_until { l = session.evaluate_script('log'); l.size == 6 && l }).to eq(%w[t50@50 m100@112 t200@200 w:sw@304 t500@500 t900@900])
  end

  # (…a matcher's wait moves the window's clock on to a timer of a worker's own as to one of the page's: it moved on to the
  # page's alone, and a page with none sat at the time its `install` began however long the wait)
  it "finds what a page does once an install's 800 ms timer has run" do
    sw = 'oninstall = (e) => e.waitUntil(new Promise((r) => setTimeout(r, 800)));'
    page = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
      navigator.serviceWorker.register('/sw.js').then((reg) => {
        const w = reg.installing;
        w.onstatechange = () => { if (w.state === 'activated') document.body.append(Object.assign(document.createElement('p'), {id: 'done', textContent: 'activated'})); };
      });
      </script>
    HTML
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, [page]]
    })
    session.visit '/'
    expect(session).to have_css('#done', wait: 5)
  end

  # (…a reply a worker owes that it gives only as the window's time moves — a `respondWith` waiting on its timer — is
  # none a settle can wait for: the worker parked on its inbox, a frame's navigation meanwhile held a second of real time,
  # its window's clock stopped)
  # A page whose frame has navigated beside a fetch its service worker answers at a 3 s timer of its own…
  def beside_a_late_fetch
    sw = <<~JS
      onactivate = (e) => e.waitUntil(clients.claim());
      onfetch = (e) => { if (e.request.url.endsWith('/late')) e.respondWith(new Promise((r) => setTimeout(r, 3000, new Response('late')))); };
    JS
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>']]
      end
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.register('/sw.js')")
    poll_until { session.evaluate_script('navigator.serviceWorker.controller?.state') == 'activated' }
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = document.createElement('iframe');
      f.onload = () => { f.onload = () => done(); fetch('/late'); f.contentWindow.location = '/framed?2'; };
      f.src = '/framed';
      document.body.append(f);
    JS
    session
  end

  # …and the real seconds its frame's next navigation takes.
  def frame_navigation_seconds(session)
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = document.querySelector('iframe');
      f.onload = () => done();
      f.contentWindow.location = '/framed?3';
    JS
    Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
  end

  it 'waits no real time on a fetch a service worker answers at a timer of its own' do
    expect(frame_navigation_seconds(beside_a_late_fetch)).to be < 0.5
  end

  # …nor once the worker gets back to its inbox a little after answering the window's tick, as its thread does on a loaded
  # machine: the settle found it on its way there and waited the whole second for the answer.
  it 'waits no real time on it for a worker still on its way back to its inbox' do
    session = beside_a_late_fetch
    host    = session.driver.browser.instance_variable_get(:@worker_host)
    allow(host).to receive(:worker_at_inbox).and_wrap_original {|original, handle|
      sleep 0.03
      original.call(handle)
    }
    expect(frame_navigation_seconds(session)).to be < 0.5
  end

  # A window's wait for its workers' ticks (worker_records.rs `lockstep_await`) runs with the GVL released; an interrupt of
  # its thread — Thread#raise, Timeout, a signal — ends it at once rather than after a booting worker's 10 s guard.
  it 'lets an interrupt end a wait for a tick' do
    host = Capybara::Simulated::Native::WorkerHost.new('')
    host.worker_new(1, 'dedicated', nil, 0, 'https://a.test/w.js', 0.0, 0.0, 0.0, 0.0, 0.0)
    expect(host.lockstep_due(0.0)).to eq([1])
    began  = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    waiter = Thread.new do
      host.lockstep_await([1], 0.0)
      :answered
    rescue Interrupt
      :interrupted
    end
    sleep 0.05
    waiter.raise(Interrupt)
    expect(waiter.value).to eq(:interrupted)
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 1
  end

  # …and the timer's flag on that thread is no interrupt: Ruby sets it every 10 ms on the thread that holds the GVL while
  # another waits for it, to count its time slice, and `rb_thread_call_without_gvl2` runs nothing while any flag is set
  # (gvl.rs). The thread that waits for the GVL is the worker's, just woken by what it was asked — so the wait for its
  # answer was skipped, the GVL never released, and the window went on to its later timers before the worker had fired
  # the `install` or `activate` event its step asked it for (sw_clock_spec's lifecycle order, once in ten thousand runs on
  # a loaded machine). Here the call's own arguments take longer to read than the timer's period, with a thread waiting.
  it "waits for a tick though the timer flagged its thread's time slice as the wait began" do
    host = Capybara::Simulated::Native::WorkerHost.new('')
    host.worker_new(1, 'dedicated', nil, 0, 'https://a.test/w.js', 0.0, 0.0, 0.0, 0.0, 0.0)
    expect(host.lockstep_due(0.0)).to eq([1])
    handles  = [1, *Array.new(4_000_000, 0)]
    answered = false
    # (…a time slice of its own from here: one spent would hand the GVL over at the first flag, before the wait)
    sleep 0.001
    answerer = Thread.new do
      answered = true
      host.worker_timers_left(1, -1.0, 1)
    end
    host.lockstep_await(handles, 0.0)
    expect(answered).to be(true)
    answerer.join
  end
  # A worker is made at once or not at all: a spawn that raises at any of its steps — an interrupt landing there, a
  # raising helper — leaves no host record, agent record, identity or boot owed (a record with no thread made a window's
  # step wait a booting worker's 10 s guard). Each step raised at in turn.
  describe 'a spawn that raises half way' do
    let(:app) {
      lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, ['onmessage = () => {};']] if env['PATH_INFO'].end_with?('.js')

        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>p']]
      }
    }
    let(:host_class) { Capybara::Simulated::Native::WorkerHost }

    # …the step raising once, the first time the spawn reaches it.
    def raise_once_at(step, browser, host)
      fired = false
      once  = ->(original, *args, &blk) {
        next original.call(*args, &blk) if fired

        fired = true
        raise 'stubbed spawn failure'
      }
      case step
      when :owe
        allow(host).to receive(:owe).and_wrap_original {|m, kind, n| kind == host_class::BOOTING ? once.(m, kind, n) : m.call(kind, n) }
      when :worker_new, :worker_identity
        allow(host).to receive(step).and_wrap_original(&once)
      when :workers_store
        allow(browser).to receive(:workers_store).and_wrap_original(&once)
      when :thread
        allow(Thread).to receive(:new).and_wrap_original {|m, *a, &b|
          caller_locations.any? {|l| l.label.to_s.include?('worker_spawn') } ? once.(m, *a, &b) : m.call(*a, &b)
        }
      end
    end

    %i[owe worker_new worker_identity workers_store thread].each do |step|
      it "leaves nothing of it where #{step} raises" do
        session = simulated_session(app)
        session.visit '/'
        browser = session.driver.browser
        host    = browser.instance_variable_get(:@worker_host)
        raise_once_at(step, browser, host)
        begin
          session.execute_script("new Worker('/w.js');")
        rescue StandardError
          nil
        end
        expect(browser.instance_variable_get(:@workers)).to be_empty
        expect(host.worker_kind(1)).to be_nil
        expect(host.worker_partition(1)).to be_nil
        expect(host.owed(host_class::BOOTING)).to eq(0)
        began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        session.evaluate_script('1')
        expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 1
        # (…and the next one made whole)
        session.execute_script("window.w = new Worker('/w.js'); w.onmessage = () => {};")
        expect(browser.instance_variable_get(:@workers).size).to eq(1)
      end
    end

    # …a service worker's: its registry entry gone too, and the job it was made for failed as Run Service Worker's
    # failure fails it (its promise a TypeError) — not left waiting for an evaluation no thread will post.
    it "fails a service worker's job where its registry entry raises" do
      session = simulated_session(app)
      session.visit '/'
      fired = false
      allow(Capybara::Simulated::Native).to receive(:sw_worker_new).and_wrap_original {|m, *args|
        next m.call(*args) if fired

        fired = true
        raise 'stubbed spawn failure'
      }
      session.execute_script(<<~JS)
        window.got = null;
        navigator.serviceWorker.register('/sw.js').then(() => { window.got = 'resolved'; }, (e) => { window.got = e.name; });
      JS
      Capybara.using_wait_time(5) do
        expect(poll_until { session.evaluate_script('window.got') }).to eq('TypeError')
      end
    end
  end
end
