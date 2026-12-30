# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'

# A request a service worker answers is answered at the time its `fetch` event's work takes on the window's clock — one
# virtual time for the window's event loop and its workers' (Browser#worker_due_within) — and a timeout the client set
# on it (an AbortSignal's, an XHR's `timeout`) is judged on that clock too. The event is dispatched at the time the
# request was made, and a message a page posts to a worker is taken at the time it was posted: the window's step ends at
# the task that asked (timers.js `askedWorker`) and the worker runs to that time before the window goes on. Its answer,
# posted at a timer of the worker's, is delivered before the window goes past that time. A fetch() whose signal aborts
# while the worker works on it rejects as it aborts (Fetch's fetch() abort steps), not at the worker's next answer.
# Before, the worker's thread took the request whenever it got to it, the window's clock run on meanwhile — a
# fast-forward to the request's own timeout among it — and an answer due in 50 ms of a timeout of 100 came at 100, the
# request aborted, or by however much a loaded machine's scheduler made it: 141, 100, 1016.
RSpec.describe 'a request a service worker answers, on the clock', engine_global: true do
  include PollUntil

  let(:app) {
    sw = <<~JS
      const due = {};
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => {
        const u = new URL(e.request.url);
        if (u.searchParams.has('spin')) {
          const a = Date.now();
          while (Date.now() - a < Number(u.searchParams.get('spin')));
          return;
        }
        if (u.searchParams.has('date')) return e.respondWith(new Response(String(Date.now())));
        if (u.searchParams.has('keepalive')) return e.respondWith(fetch('/slow.txt', { keepalive: true }));
        if (!u.searchParams.has('ms')) return;
        const ms = Number(u.searchParams.get('ms')), hops = Number(u.searchParams.get('hops') || 0);
        const answer = () => hops > 0 ? Response.redirect(`/d.txt?ms=${ms}&hops=${hops - 1}`, 302) : new Response('sw');
        // (…the requests of one query answered at one timer, set as the first of them came: a page's fetch() and XHR made in
        // one task are two `fetch` events, one after the other, and a timer of the second's own was set later by the time
        // the worker's thread spent on the first — a loaded CI runner stopping it there for 60 ms timed the XHR out, the
        // fetch answered at 1000. The 0 ms row times each event's own dispatch as a rule: its timer has run as the second
        // comes. A request behind another the worker is busy with is another example's. Made one after the other instead,
        // the XHR's answer came a frame late under load, by a known gap: a worker timer due less than a frame ahead runs at
        // the window's next frame, up to 16 ms late — Browser#worker_due_within's FRAME_STEP_MS floor.)
        e.respondWith((due[u.search] ??= new Promise((res) => setTimeout(() => { delete due[u.search]; res(); }, ms))).then(answer));
      });
    JS
    worker = <<~JS
      onmessage = (e) => {
        const [query, timeout] = e.data;
        const x = new XMLHttpRequest();
        x.open('GET', '/d.txt?' + query);
        x.timeout = timeout;
        const t0 = performance.now(), v0 = RustyRacer.steps.virtualNow();
        x.onload = () => postMessage(['load', performance.now() - t0, RustyRacer.steps.virtualNow() - v0]);
        x.ontimeout = () => postMessage(['timeout', performance.now() - t0, RustyRacer.steps.virtualNow() - v0]);
        x.send();
      };
    JS
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/w.js'  then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/d.txt' then [200, {'content-type' => 'text/plain'}, ['network']]
      # (…an answer the app takes real time over without sleeping — waiting on I/O, which no counted sleep excuses)
      when '/slow.txt'
        IO.select(nil, nil, nil, 0.3)
        [200, {'content-type' => 'text/plain'}, ['slow']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    }
  }

  # (…controlled by an ACTIVATED worker: it claims the page as it activates, and a request made before its `activate` event
  # is over waits that out first, as Handle Fetch says — 100 ms of the clock where the event ran long)
  def controlled_session
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(<<~JS)
      window.controlled = false;
      (async () => {
        const sw = navigator.serviceWorker, changed = new Promise((res) => { sw.oncontrollerchange = res; });
        await sw.register('/sw.js');
        if (!sw.controller) await changed;
        while (sw.controller.state !== 'activated') await new Promise((res) => { sw.controller.onstatechange = res; });
        controlled = true;
      })();
    JS
    poll_until { s.evaluate_script('controlled') }
    s
  end

  # (…the outcome, and the time it took on the page's clock and on the virtual clock alone, of a fetch() and an XHR made
  # in the same task)
  def page_requests(s, query, timeout)
    s.execute_script(<<~JS)
      window.got = {};
      const t0 = performance.now(), v0 = RustyRacer.steps.virtualNow();
      fetch('/d.txt?#{query}', { signal: AbortSignal.timeout(#{timeout}) }).then((r) => r.text()).then(
        (t) => { got.fetch = [t, performance.now() - t0, RustyRacer.steps.virtualNow() - v0]; },
        (e) => { got.fetch = [e.name, performance.now() - t0, RustyRacer.steps.virtualNow() - v0]; });
      const x = new XMLHttpRequest();
      x.open('GET', '/d.txt?#{query}');
      x.timeout = #{timeout};
      x.onload = () => { got.xhr = [x.responseText, performance.now() - t0, RustyRacer.steps.virtualNow() - v0]; };
      x.ontimeout = () => { got.xhr = ['timeout', performance.now() - t0, RustyRacer.steps.virtualNow() - v0]; };
      x.send();
    JS
    poll_until(timeout: 20) { s.evaluate_script('got.fetch && got.xhr ? got : null') }
  end

  # (…`got` came `at` ms of the virtual clock after the request — exactly, unless the worker's thread was stopped longer
  # than the page's in the turn the request's event ran in: the answer carries its scripts' time, and a stop
  # there, or of the page's own scripts, of the 500 ms a row has to spare times it out, in a browser too — and as long or
  # longer on `performance.now()`, which shows the time the scripts ran for beside it — the page's and the worker's that
  # answered, which its answer carries — hundreds of milliseconds of it on a machine under 64 CPU burners — at the
  # 0.1 ms `performance.now()` resolves to, the difference of two of its readings a double's: 99.99999999999997)
  def expect_at(got, at, what)
    expect(got[2]).to be_between(at, at + 1), "#{what}: #{got.inspect}"
    expect(got[1].round(1)).to be_between(at, at + 300), "#{what}: #{got.inspect}"
  end

  # (…timed out at `at`: never before on its own clock, which its scripts' time may have ahead of the virtual clock — by as
  # much sooner there, as the answer comes to a timeout that is overdue)
  def expect_timed_out(got, at, what)
    expect(got[1].round(1)).to be_between(at, at + 300), "#{what}: #{got.inspect}"
    expect(got[2]).to be_between(0, at + 1), "#{what}: #{got.inspect}"
  end

  it "resolves a page's fetch and XHR when the worker answers, before their timeout" do
    s = controlled_session
    {'ms=0' => 0, 'ms=50' => 50, 'ms=300' => 300, 'ms=1000' => 1000}.each do |query, ms|
      got = page_requests(s, query, ms + 500)
      expect(got['fetch'][0]).to eq('sw'), "#{query}: #{got.inspect}"
      expect_at(got['fetch'], ms, query)
      expect(got['xhr'][0]).to eq('sw'), "#{query}: #{got.inspect}"
      expect_at(got['xhr'], ms, query)
    end
  end

  it 'times a request out when the worker answers after its timeout' do
    s = controlled_session
    got = page_requests(s, 'ms=80&hops=2', 100)
    expect(got['fetch'][0]).to eq('TimeoutError')
    expect(got['xhr'][0]).to eq('timeout')
    expect_timed_out(got['fetch'], 100, 'fetch')
    expect_timed_out(got['xhr'], 100, 'xhr')
  end

  # A step that ends at a task that asked a worker something ends there for the window's frames too, and renders no frame
  # of its own: a frame's interval runs at the page's times, its clock with the page's, and animation frames come at
  # their 60 a second, however often the page posts.
  it "keeps a frame's timers and the animation frames to their times while the page posts to a worker" do
    s = simulated_session(->(env) {
      case env['PATH_INFO']
      when '/w.js' then [200, {'content-type' => 'text/javascript'}, ['onmessage = () => {};']]
      when '/f'    then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>f']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><iframe src="/f"></iframe>']]
      end
    })
    s.visit '/'
    poll_until { s.evaluate_script("document.querySelector('iframe').contentDocument.body?.textContent == 'f'") }
    s.execute_script(<<~JS)
      const w = new Worker('/w.js'), fw = frames[0];
      const p0 = RustyRacer.steps.virtualNow(), f0 = fw.RustyRacer.steps.virtualNow();
      fw.eval('window.ticks = 0; setInterval(() => ticks++, 100)');
      let rendered = 0;
      const frame = () => { rendered++; requestAnimationFrame(frame); };
      requestAnimationFrame(frame);
      window.r = null;
      const iv = setInterval(() => w.postMessage(1), 4);
      setTimeout(() => { clearInterval(iv); r = [RustyRacer.steps.virtualNow() - p0, fw.RustyRacer.steps.virtualNow() - f0, fw.ticks, rendered]; }, 1000);
    JS
    r = poll_until(timeout: 30) {
      sleep 0.05
      s.evaluate_script('r')
    }
    expect(r[0]).to eq(1000)
    expect(r[1]).to be_between(980, 1000)
    expect(r[2]).to be_between(9, 10)
    expect(r[3]).to be_between(58, 62)
  end

  # An answer comes at the time the worker gave it — its clock's, its scripts' time among it: a fetch event that spins
  # 2 s on `Date.now()` before it falls through is 2 s on the page's clock as the answer lands, however long the page
  # waited for it in real time — its lockstep wait bounded at 1 s, after which the worker ran on alone. (The page read
  # 1100.)
  it "lands an answer at the worker's time, its scripts' time among it" do
    s = controlled_session
    s.execute_script(<<~JS)
      window.got = null;
      const t0 = performance.now();
      fetch('/d.txt?spin=2000').then((r) => r.text()).then((t) => { got = [t, performance.now() - t0]; });
    JS
    got = poll_until(timeout: 20) { s.evaluate_script('got') }
    expect(got[0]).to eq('network')
    expect(got[1].round(1)).to be_between(2000, 2500)
  end

  # …an element's as a fetch()'s: a script's and a style sheet's loaded at once, the page's thread waiting for them (Chrome
  # 159 and Firefox 162: each after the 300 ms, 2026-12-28).
  {
    'an image'      => "Object.assign(new Image(), {src: '/d.txt?spin=300'})",
    'a script'      => "document.head.appendChild(Object.assign(document.createElement('script'), {src: '/d.txt?spin=300'}))",
    'a style sheet' => "document.head.appendChild(Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/d.txt?spin=300'}))"
  }.each do |name, js|
    it "lands #{name} at the worker's time" do
      s = controlled_session
      s.execute_script("window.got = null; const t0 = performance.now(); const el = #{js}; el.onload = el.onerror = () => { got = performance.now() - t0 }")
      expect(poll_until(timeout: 20) { s.evaluate_script('got') }).to be_between(299, 700)
    end
  end

  # …once: the time the page waited for it with its clock held is that same time, which it does not add again — a 0 ms
  # timer set after the answer read 1001 in some runs and 0 in others (Chrome: 1).
  it 'lands a spinning answer once, the same every run' do
    s = controlled_session
    s.execute_script(<<~JS)
      window.got = null;
      const t0 = performance.now();
      fetch('/d.txt?spin=1000').then((r) => r.text()).then(() => {
        const t1 = performance.now();
        setTimeout(() => { got = [t1 - t0, performance.now() - t1]; }, 0);
      });
    JS
    got = poll_until(timeout: 20) { s.evaluate_script('got') }
    # (…2000 and 1001 where it is added again)
    expect(got[0].round(1)).to be_between(1000, 1500)
    expect(got[1].round(1)).to be_between(0, 500)
  end

  # …and one it takes after another it was busy with, at the time it gave it: after that one's time too, not the time
  # the page asked it plus its own. Each `fetch` event is a task of the worker's one event loop (Handle Fetch), so the
  # second's 300 ms timer starts as the first's 500 ms spin ends — it landed ahead of a 600 ms timer, before.
  it 'lands an answer behind the request the worker was busy with' do
    s = controlled_session
    s.execute_script(<<~JS)
      window.log = [];
      const t0 = performance.now();
      const at = (what) => log.push([what, performance.now() - t0]);
      fetch('/d.txt?spin=500').then(() => at('spin'));
      fetch('/d.txt?ms=300').then(() => at('ms300'));
      for (const t of [750, 1500]) setTimeout(() => at('T' + t), t);
    JS
    log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 4 && l }
    expect(log.map(&:first)).to eq(%w[spin T750 ms300 T1500])
    # (…from the end of the spin, however long the machine made that: a little past it, but for what stopped the page as
    # it heard of the spin)
    expect((log[2][1] - log[0][1]).round(1)).to be_between(200, 400)
  end

  # …and the worker's clock on with the page's after it: a quick answer at once, the worker's `Date` the page's, however
  # long the page's clock stood held at the busy answer's time — the worker's ran on beneath it by every step of the
  # page's virtual clock, and a step further where its own scripts ran past the window's: its `Date` 32 ms ahead, before,
  # at every answer — the least of several, as the scripts' own time is more on a loaded machine.
  # (…busy for less than the second a step of the window's waits for a worker in all, `ROUND_TRIP_BUDGET`: an answer that
  # came just as that ran out left the quick one's request to a step that waits no more, its virtual time 100)
  it "keeps the worker's clock on the page's after a busy answer" do
    s = controlled_session
    s.execute_script(<<~JS)
      window.got = null;
      const quick = async () => {
        const d = Date.now(), v = RustyRacer.steps.virtualNow();
        const sw = Number(await (await fetch('/d.txt?date')).text());
        return [sw - d, Date.now() - d, RustyRacer.steps.virtualNow() - v];
      };
      (async () => {
        await fetch('/d.txt?spin=500');
        const several = async () => { const all = []; while (all.length < 5) all.push(await quick()); return all; };
        const a = await several();
        await new Promise((r) => setTimeout(r, 1500));
        got = [a, await several()];
      })();
    JS
    got = poll_until(timeout: 20) { s.evaluate_script('got') }
    got.each do |several|
      sw, page, virtual = several.transpose
      expect(sw.map(&:abs).min).to be <= 20, got.inspect
      expect(page.min).to be_between(0, 20), got.inspect
      expect(virtual).to all(eq(0)), got.inspect
    end
  end

  # …and the page's clock on with its frame's as the frame takes the busy answer, one event loop's: the worker stands there
  # for the page's requests too. The page stood 700 ms behind, where a request of its own timed out at 350 ms and one
  # answered in 150 came after its 500 ms timer. Chrome 159 and Firefox 162: `sw`, then `f150 T500`.
  it "lands an answer in the page at its time after one its frame's request kept the worker busy for" do
    s = controlled_session
    s.execute_script(<<~JS)
      window.log = [];
      const f = document.createElement('iframe');
      f.src = '/f';
      f.onload = async () => {
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        await wait(50);
        await f.contentWindow.fetch('/d.txt?spin=700');
        await wait(0);
        log.push(await new Promise((r) => {
          const x = new XMLHttpRequest();
          x.open('GET', '/d.txt?ms=20');
          x.timeout = 350;
          x.onload = () => r(x.responseText);
          x.ontimeout = () => r('timeout');
          x.send();
        }));
        fetch('/d.txt?ms=150').then(() => log.push('f150'));
        setTimeout(() => log.push('T500'), 500);
      };
      document.body.append(f);
    JS
    log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 3 && l }
    expect(log).to eq(%w[sw f150 T500])
  end

  # A request made while the worker activates waits that out (Handle Fetch), and is the worker's at that time: one it answers
  # 50 ms after its 200 ms `activate` event comes at 250, inside a timeout of 290 (Firefox 162: 270; Chrome 159 sends
  # it to the worker activating still, at 50). It was sent as the page's clock next came round to the worker, at 300.
  it 'sends a request that waited for the activation as the worker is activated' do
    sw = <<~JS
      oninstall = () => skipWaiting();
      onactivate = (e) => e.waitUntil((async () => { await clients.claim(); await new Promise((r) => setTimeout(r, 200)); })());
      onfetch = (e) => e.respondWith(new Promise((r) => setTimeout(() => r(new Response('sw')), 50)));
    JS
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    })
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = [];
      navigator.serviceWorker.oncontrollerchange = () => {
        log.push(navigator.serviceWorker.controller.state);
        const x = new XMLHttpRequest();
        x.open('GET', '/d.txt');
        x.timeout = 290;
        x.onload = () => log.push(x.responseText);
        x.ontimeout = () => log.push('timeout');
        x.send();
        for (const t of [190, 240, 280]) setTimeout(() => log.push('T' + t), t);
      };
      navigator.serviceWorker.register('/sw.js');
    JS
    log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 5 && l }
    expect(log).to eq(%w[activating T190 T240 sw T280])
  end

  # …and a page hears that a claim of the worker's `activate` handler made it its controller before it hears that the worker
  # is activated, which waits for that claim: the end of the activation is a step as any is, a task behind the one the
  # claim queued. It was told as the worker posted it, ahead of that task. Chrome 159 and Firefox 162: the same.
  {'at once' => 0, 'after a timer' => 50}.each do |how, ms|
    it "tells a page its controller changed before its worker is activated: claimed #{how}" do
      sw = <<~JS
        oninstall = () => skipWaiting();
        onactivate = (e) => e.waitUntil((#{ms} ? new Promise((r) => setTimeout(r, #{ms})) : Promise.resolve()).then(() => clients.claim()));
      JS
      s = simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      })
      s.visit '/'
      s.execute_script(<<~JS)
        window.log = [];
        const frame = document.createElement('iframe');
        frame.src = '/frame';
        frame.onload = async () => {
          navigator.serviceWorker.oncontrollerchange = () => log.push('page');
          frame.contentWindow.navigator.serviceWorker.oncontrollerchange = () => log.push('frame');
          const worker = (await navigator.serviceWorker.register('/sw.js')).installing;
          worker.onstatechange = () => log.push(worker.state);
        };
        document.body.append(frame);
      JS
      log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 5 && l }
      expect(log.values_at(0, 1, 4)).to eq(%w[installed activating activated])
      expect(log[2, 2]).to contain_exactly('page', 'frame')
    end
  end

  # …in another window than the one that hosts the service workers too, on an event loop of its own.
  it 'tells a second window its controller changed before its worker is activated' do
    sw = <<~JS
      oninstall = () => skipWaiting();
      onactivate = (e) => e.waitUntil(clients.claim().then(() => new Promise((r) => setTimeout(r, 40))));
    JS
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
    })
    s.visit '/'
    s.within_window(s.open_new_window) do
      s.visit '/second'
      s.execute_script(<<~JS)
        window.log = [];
        setInterval(() => {}, 3);
        navigator.serviceWorker.oncontrollerchange = () => log.push('controller');
        navigator.serviceWorker.register('/sw.js').then(({installing}) => { installing.onstatechange = () => log.push(installing.state); });
      JS
      log = s.evaluate_async_script('setTimeout(() => arguments[0](log), 1000)')
      expect(log).to eq(%w[installed activating controller activated])
    end
  end

  # …and each step of a worker's lifecycle reaches it as it is taken: its `install` and `activate` events fire then, what
  # they wait for falling due among the page's timers. Each came at the next step of the window's, up to 100 ms on, by the
  # race of the worker's thread. Chrome 159 and Firefox 162: the same, `activated` at 101 and 120.
  it 'fires a worker its install and activate events at the time of its lifecycle' do
    sw = <<~JS
      const seen = [], wait = (ms) => new Promise((r) => setTimeout(r, ms));
      oninstall = (e) => { seen.push(['install', Date.now()]); skipWaiting(); e.waitUntil(wait(50)); };
      onactivate = (e) => { seen.push(['activate', Date.now()]); e.waitUntil(wait(50)); };
      onmessage = (e) => e.source.postMessage(seen);
    JS
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
    })
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = null;
      (async () => {
        const seen = [], at = (what) => seen.push([what, Date.now()]);
        const worker = (await navigator.serviceWorker.register('/sw.js')).installing;
        for (const t of [30, 80, 150]) setTimeout(() => at('T' + t), t);
        worker.onstatechange = () => {
          if (worker.state !== 'activated') return;
          at('activated');
          setTimeout(() => worker.postMessage(0), 100);
        };
        navigator.serviceWorker.onmessage = (e) => { log = [...seen, ...e.data].sort((a, b) => a[1] - b[1]).map(([what]) => what); };
      })();
    JS
    log = poll_until(timeout: 20) { s.evaluate_script('log') }
    expect(log).to eq(%w[install T30 activate T80 activated T150])
  end

  # …and a worker client its controller's change and the messages of its service worker: a 50 ms timer either handler sets
  # falls due between the page's of 30 and 80. (Neither Chrome nor Firefox has a `navigator.serviceWorker` in a worker.)
  it 'tells a worker client of its controller and its messages at the time they come' do
    sw = <<~JS
      oninstall = () => skipWaiting();
      onactivate = (e) => e.waitUntil(clients.claim());
      onmessage = (e) => e.waitUntil(clients.matchAll({type: 'worker'}).then((all) => all.forEach((c) => c.postMessage(0))));
    JS
    client = <<~JS
      const after = (what) => () => setTimeout(() => postMessage(what), 50);
      navigator.serviceWorker.oncontrollerchange = after('controller');
      navigator.serviceWorker.onmessage = after('message');
      postMessage('up');
    JS
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/w.js'  then [200, {'content-type' => 'text/javascript'}, [client]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    })
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = [];
      const container = navigator.serviceWorker, client = new Worker('/w.js');
      const timers = () => { for (const t of [30, 80]) setTimeout(() => log.push('T' + t), t); };
      container.oncontrollerchange = timers;
      client.onmessage = (e) => {
        if (e.data === 'up') return container.register('/sw.js');
        log.push(e.data);
        if (e.data === 'controller') setTimeout(() => { timers(); container.controller.postMessage(0); }, 100);
      };
    JS
    log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 6 && l }
    expect(log).to eq(%w[T30 controller T80 T30 message T80])
  end

  # A stream's chunks are of no time of their own, each in its turn after the head: one that waits behind a later message
  # of its frame's holds up none of the page's own worker's, which come at their times among the page's timers. Chrome 159
  # and Firefox 162: `m20 m60 m120`, then the page's timer (at 200, the spin 300), the chunks between them.
  it "holds no message of the page's up for a stream its frame reads" do
    sw = <<~JS
      oninstall = () => skipWaiting();
      onactivate = (e) => e.waitUntil(clients.claim());
      onfetch = (e) => {
        if (new URL(e.request.url).pathname !== '/stream') return;
        e.respondWith(new Response(new ReadableStream({
          start(c) { for (const t of [0, 50, 110, 130]) setTimeout(() => c.enqueue(new Uint8Array([97])), t); }
        })));
      };
    JS
    posts = <<~JS
      onmessage = (e) => {
        const s = Date.now();
        while (Date.now() - s < e.data.spin) {}
        for (const t of e.data.at) setTimeout(() => postMessage('m' + t), t);
      };
    JS
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/w.js'  then [200, {'content-type' => 'text/javascript'}, [posts]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    })
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = [];
      (async () => {
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        const sw = navigator.serviceWorker, claimed = new Promise((r) => { sw.oncontrollerchange = r; });
        await sw.register('/sw.js');
        if (!sw.controller) await claimed;
        const f = document.createElement('iframe');
        f.src = '/f';
        await new Promise((r) => { f.onload = r; document.body.append(f); });
        const w = new Worker('/w.js'), wf = new f.contentWindow.Worker('/w.js');
        await wait(100);
        const reader = (await f.contentWindow.fetch('/stream')).body.getReader();
        await reader.read();
        (async () => { for (;;) await reader.read(); })();
        wf.onmessage = () => {};
        wf.postMessage({spin: 500, at: [0]});
        w.onmessage = (e) => log.push(e.data);
        w.postMessage({spin: 0, at: [20, 60, 120]});
        setTimeout(() => log.push('T400'), 400);
      })();
    JS
    log = poll_until(timeout: 20) { l = s.evaluate_script('log'); l.size == 4 && l }
    expect(log).to eq(%w[m20 m60 m120 T400])
  end

  # …and a next page's begins held nowhere: its 100 ms timer is due 100 ms of the virtual clock on, not behind what the
  # last page's worker had held that one's clock ahead by.
  it "leaves the next page's timers where they fall due after a busy answer" do
    s = controlled_session
    s.execute_script("window.got = false; fetch('/d.txt?spin=700').then(() => { got = true; });")
    poll_until(timeout: 20) { s.evaluate_script('got') }
    s.visit '/'
    s.execute_script(<<~JS)
      window.got = null;
      const v = RustyRacer.steps.virtualNow();
      setTimeout(() => { got = RustyRacer.steps.virtualNow() - v; }, 100);
    JS
    expect(poll_until(timeout: 20) { s.evaluate_script('got') }).to eq(100)
  end

  # …and on the asking window's clock, whichever window's clock the worker runs on: each window's `Date` is its own
  # virtual clock's, one that ran a 10 s timer chain 10 s from another's, and an answer carries the time it took, from
  # the asking window's own ask (timers.rs `swAnswered`). The time it was given at, carried as it was, read 9.1 s for
  # a second window's quick answer after the first window's 10 s chain, its timers after it pushed out as far. And at
  # once: the asking window's step stops at the ask and the host's worker answers before it goes on (Browser#run_workers_due)
  # — the answer read 101, a step of the asking window's clock late, the host's own deliveries bringing it.
  it "lands an answer on the asking window's clock, not the worker's window's" do
    s = controlled_session
    s.execute_script('window.chained = false; let n = 0; const f = () => (++n < 20 ? setTimeout(f, 500) : (chained = true)); f();')
    poll_until(timeout: 20) { s.evaluate_script('chained') }
    expect(s.evaluate_script('Date.now()') - (Time.now.to_f * 1000)).to be > 5000
    s.switch_to_window(s.open_new_window)
    s.visit '/'
    poll_until { s.evaluate_script('!!navigator.serviceWorker.controller') }
    s.execute_script(<<~JS)
      window.got = [];
      const t0 = performance.now(), v0 = RustyRacer.steps.virtualNow();
      const at = () => got.push([performance.now() - t0, RustyRacer.steps.virtualNow() - v0]);
      fetch('/d.txt?date').then(() => { at(); setTimeout(at, 100); });
    JS
    got = poll_until(timeout: 20) { g = s.evaluate_script('got'); g.size == 2 && g }
    # (…at once and 100 ms on by the virtual clock, from where its scripts' time had its `Date`; that the scripts' time beside
    # it, no seconds of another window's)
    expect(got[0].last).to eq(0), got.inspect
    expect(got[1].last).to be_between(100, 400), got.inspect
    expect(got.map(&:first)).to all(be_between(0, 1000)), got.inspect
  end

  # Stepped a frame at a time, as the WPT runner steps a page (Browser#run_event_loop_frame), a step holds the clock for
  # the service worker's answer only while the worker is at work on it: one parked on its inbox until a timer of its own
  # answers only as the clock moves, which a held clock never did until the hold's second of real time ran out
  # (`hold_for_sw_fetch`).
  # (…the outcome of a fetch of `query` stepped a frame at a time, its virtual time, and the real seconds it took)
  def frame_stepped_request(s, query)
    s.execute_script(<<~JS)
      window.got = null;
      const v0 = RustyRacer.steps.virtualNow();
      fetch('/d.txt?#{query}').then((r) => r.text()).then((t) => { got = [t, RustyRacer.steps.virtualNow() - v0]; });
    JS
    began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    got = nil
    100.times do
      s.driver.run_event_loop_frame(16)
      break if (got = s.driver.peek_script('got'))
    end
    [got, Process.clock_gettime(Process::CLOCK_MONOTONIC) - began]
  end

  it 'steps the clock frame by frame to an answer due at a timer of the worker' do
    s = controlled_session
    at, took = Array.new(3) {
      got, seconds = frame_stepped_request(s, 'ms=200')
      expect(got&.first).to eq('sw')
      [got[1], seconds]
    }.transpose
    # (…later by as much as the machine stopped the worker for: the least of the three)
    expect(at).to all(be >= 200)
    expect(at.min).to be <= 200 + 16
    # (…the hold's second in none of them that the machine stopped nothing in)
    expect(took.min).to be < 0.8
  end

  # …but a worker parked on its inbox while the app answers its keepalive fetch, on a thread of its own, is still at work
  # on the answer: the clock held for it, the answer lands at the time it was asked.
  it "holds the clock for a worker's keepalive fetch the app answers off its thread" do
    got, = frame_stepped_request(controlled_session, 'keepalive')
    expect(got&.first).to eq('slow')
    expect(got[1]).to be_between(0, 16), got.inspect
  end

  it "resolves a dedicated worker's XHR when the service worker answers, before its timeout" do
    s = controlled_session
    s.execute_script("window.log = []; window.w = new Worker('/w.js'); w.onmessage = (e) => log.push(e.data)")
    # (…a request's outcome, the `i`th's)
    request = lambda do |query, timeout, i|
      s.execute_script("w.postMessage(#{[query, timeout].to_json})")
      poll_until(timeout: 20) { s.evaluate_script("log[#{i}]") }
    end
    # (…the two workers' code run before a case is timed: their script time counts against a timeout, and the first run of
    # it alone takes a loaded machine more than the 50 ms the first case has to spare. The second, sent with the workers'
    # `Date` still ahead of the virtual clock by the first's script time, takes up the lead — of 150 ms, not of 400)
    warm_ups = Array.new(2) {|i| request.call('ms=0', 10_000, i) }
    expect(warm_ups.map(&:first)).to eq(%w[load load]), warm_ups.inspect
    cases = [
      ['ms=50', 100, 'load', 50],
      ['ms=2000', 100, 'timeout', 100],
      ['ms=80&hops=2', 100, 'timeout', 100],
      ['ms=80&hops=2', 500, 'load', 240]
    ]
    cases.each_with_index do |(query, timeout, outcome, at), i|
      got = request.call(query, timeout, warm_ups.size + i)
      expect(got[0]).to eq(outcome), "#{query} / #{timeout}: #{got.inspect}"
      outcome == 'load' ? expect_at(got, at, "#{query} / #{timeout}") : expect_timed_out(got, at, "#{query} / #{timeout}")
    end
  end
end
