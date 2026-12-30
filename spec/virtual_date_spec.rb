# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'
require_relative 'support/page_clocks'

# A page of a host whose clock is moved (a test's `travel_to`) reads that clock through `Date` — a Date as ECMA-262 has
# it all the same: called as a function, the string of now; constructed with no argument, now; its `name`, `length` and
# `prototype.constructor` the constructor's own.
RSpec.describe 'the virtual clock’s Date', engine_global: true do
  def blank_session
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8">']] })
    s.visit '/'
    s
  end

  it 'is a Date as ECMA-262 has it' do
    later = Time.now + 86_400 * 400
    allow(Time).to receive(:now).and_return(later)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8">']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [typeof Date(), Date.name, Date.length, Date.prototype.constructor === Date, new Date() instanceof Date,
       new Date().getFullYear(), Object.keys(Date).length, Function.prototype.toString.call(Date).includes('[native code]'),
       Object.getPrototypeOf(Date) === Function.prototype, typeof Date.UTC, new (class extends Date {})(0).getTime()]
    JS
    expect(got).to eq(['string', 'Date', 7, true, true, later.year, 0, true, true, 'function', 0])
    # (…the host's clock read, never changed: a Time it hands out made UTC in place moved `later.year` back a year where
    # `later` fell on a New Year's Day's first hours east of UTC)
    expect(later).not_to be_utc
  end

  # `Date` and `performance.now()` read the virtual clock the timers run on, and beside it only the time the page's
  # scripts ran for (agent_clock.rs) — not the real time between the host's polls as well, which the virtual clock
  # already stands for: a page polled at rest ran both at twice its timers' pace, a `setTimeout(…, 3000)` reading 5,400
  # ms of `performance.now()`.
  it 'runs at the pace of the timers on a page at rest' do
    s = blank_session
    ran = time_in_scripts(s)
    s.execute_script(<<~JS)
      window.r = null;
      const t0 = performance.now(), d0 = Date.now();
      setTimeout(() => { r = [performance.now() - t0, Date.now() - d0]; }, 3000);
    JS
    r = poll_until(timeout: 20) {
      sleep 0.25
      s.evaluate_script('r')
    }
    # (…and none of the quarters of a second between the polls, more than two seconds of them)
    expect(r[0]).to be_between(3000, 3000 + ran.call)
    expect(r[1]).to be_between(2999, 3001 + ran.call)
  end

  # …and a test's `sleep` passes for a page with nothing to run as well: no wall clock beside the virtual one shows it.
  it 'shows the time a test sleeps on an idle page' do
    s = blank_session
    ran = time_in_scripts(s)
    s.execute_script('window.d0 = Date.now(); window.p0 = performance.now()')
    sleep 0.5
    got = s.evaluate_script('[Date.now() - d0, performance.now() - p0]')
    expect(got[0]).to be_between(499, 501 + ran.call)
    expect(got[1].round(1)).to be_between(500, 500 + ran.call)
  end

  # HR-Time §4 "coarsen time": a DOMHighResTimeStamp to 100 microseconds where the realm is not cross-origin isolated —
  # finer than the millisecond `Date` keeps, so a frame's delta or a benchmark's loop measures something — and a script
  # that spins on the clock sees it move, as no event loop step does inside one.
  it 'reads performance.now() to 100 microseconds, and moves it inside a script' do
    s = blank_session
    got = s.evaluate_script(<<~JS)
      (() => {
        const a = performance.now(), d = Date.now();
        const seen = new Set();
        while (seen.size < 50 && performance.now() - a < 1000) seen.add(performance.now());
        const grid = [...seen].every((t) => Math.abs(t * 10 - Math.round(t * 10)) < 1e-6);
        return [[...seen].some((t) => !Number.isInteger(t)), grid, Number.isInteger(Date.now()), Math.abs(performance.timeOrigin + performance.now() - Date.now()) < 1, Date.now() >= d];
      })()
    JS
    expect(got).to eq([true, true, true, true, true])
  end

  # The time origin is the document's, not the moment the driver's script bundle was built: a page that has just loaded
  # reads a small `performance.now()`, and a frame's is its own, its `Date` the page's. (…a frame's no more than a frame's
  # interval past the page's, its scripts' time beside it: its event loop's clock, which its own steps move after the
  # page's, may stand that far ahead of the page's)
  it 'begins performance.now() at the document, a frame at its own' do
    s = blank_session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = document.createElement('iframe');
      #{PageClocks::APART}
      f.onload = () => {
        const w = f.contentWindow;
        done([performance.now(), w.performance.now(), performance.now(), apart(w.Date.now, Date.now)]);
      };
      document.body.append(f);
    JS
    expect(got[0]).to be_between(0, 1000)
    expect(got[1]).to be_between(0, got[2] + 50)
    expect(got[3]).to be_between(-1, 50)
  end

  # Each document's `Date` begins at the wall clock, as its server's `Time.now` does — not where the last document's had
  # gone on to, however far its virtual clock ran ahead of real time: a page reading 30 s ahead of its server misreads
  # every "x minutes ago" and every expiry it is sent. (A document's `performance.now()` restarts at 0 anyway.)
  it "begins each document's Date at the wall clock" do
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']}"]] })
    s.visit '/a'
    s.execute_script('window.r = null; setTimeout(() => { r = 1; }, 30000)')
    poll_until(timeout: 20) { s.evaluate_script('r') }
    s.execute_script("location.href = '/b'")
    poll_until { s.has_text?('/b', wait: 0) }
    expect(s.evaluate_script('Date.now()') - (Time.now.to_f * 1000)).to be_between(-1000, 1000)
  end

  # A parser-blocking script whose fetch the server took a second over — a `sleep` the host's clock moves by — reads
  # that second once: the virtual clock shows it, and the real time its script waited for it is none of its own.
  it 'shows the time a parser-blocking fetch took once' do
    s = simulated_session(->(env) {
      if env['PATH_INFO'] == '/slow.js'
        sleep 1
        [200, {'content-type' => 'text/javascript'}, ['window.ran = performance.now();']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><script src="/slow.js"></script>']]
      end
    })
    s.visit '/'
    # (…2000 where it is read twice)
    expect(s.evaluate_script('window.ran')).to be_between(1000, 1500)
  end

  # A script turn runs to the end of its microtask checkpoint: work after an `await` in it is the turn's time, which a
  # read after it shows — not closed at the first microtask after the read (Chrome: 67.7 for 66 ms of work).
  it 'shows the work after an await in the same turn' do
    s = blank_session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const work = () => { const e = performance.now() + 30; let x = 0; while (performance.now() < e) x++; return x; };
      setTimeout(async () => {
        const t0 = performance.now();
        await null;
        const w0 = __dom.nowNanos(); let x = 0; for (let i = 0; i < 3e7; i++) x += Math.sqrt(i);
        const wall = (__dom.nowNanos() - w0) / 1e6;
        done([performance.now() - t0, wall, x > 0, typeof work]);
      }, 0);
    JS
    expect(got[0]).to be >= got[1] - 1
  end

  # The window realms of one agent read one clock: a frame's `Date` is its parent's, though its event loop's steps run
  # after the parent's tasks (it read 100 behind inside them, 400 after a navigation of it; Chrome: 0).
  it "reads a frame's Date as its parent's" do
    s = simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/f' ? 'f' : '<iframe src="/f"></iframe>'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{body}"]]
    })
    s.visit '/'
    poll_until { s.evaluate_script("document.querySelector('iframe').contentDocument?.body?.textContent == 'f'") }
    s.execute_script(<<~JS)
      #{PageClocks::APART}
      window.got = [];
      const fw = document.querySelector('iframe').contentWindow;
      const tick = () => { got.push(apart(fw.Date.now, Date.now)); if (got.length < 3) setTimeout(tick, 1000); };
      setTimeout(tick, 1000);
    JS
    # (…to the millisecond each `Date` is whole in)
    got = poll_until(timeout: 20) { s.evaluate_script('got.length == 3 && got') }
    expect(got.map(&:abs).max).to be <= 1
  end

  # …and the host's clock moved (`travel_to`, frozen as Rails' is) as its own, fixed with each realm's time origin: a
  # frame's, a pop-up's and a worker's `Date` read the page's — the first two read the real clock, a day behind the page,
  # and a worker made a second later the frozen offset taken again, a second behind — and the page's time origin stays
  # where it was as a pop-up loads (a pop-up's load that took the offset again moved it back by the real time since).
  it "reads the host's moved clock in a frame, a pop-up and a worker as the page does, its origin fixed" do
    frozen = Time.now + 86_400
    allow(Time).to receive(:now).and_return(frozen)
    s = simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/' ? '<iframe src="/f"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{body}"]]
    })
    s.visit '/'
    poll_until { s.evaluate_script("document.querySelector('iframe').contentDocument?.body?.textContent == '/f'") }
    s.execute_script('window.d0 = Date.now(); window.o0 = performance.timeOrigin')
    # (…a `Date.now()` whole milliseconds, floored, against a frozen time of microseconds)
    expect(s.evaluate_script('d0') / 1000.0 - frozen.to_f).to be_between(-0.001, 5)
    sleep 1
    s.execute_script(<<~JS)
      window.w = open('/p');
      window.wr = null;
      const worker = new Worker(URL.createObjectURL(new Blob(['onmessage = () => postMessage(Date.now())'], { type: 'text/javascript' })));
      worker.onmessage = (e) => { wr = [e.data, Date.now()]; };
      worker.postMessage(1);
    JS
    poll_until { s.evaluate_script("w.document.body?.textContent == '/p'") }
    worker, page = poll_until(timeout: 20) { s.evaluate_script('wr') }

    apart = s.evaluate_script(<<~JS)
      (() => {
        #{PageClocks::APART}
        return [() => performance.timeOrigin + performance.now(), frames[0].Date.now, w.Date.now].map((read) => apart(read, Date.now));
      })()
    JS
    expect(s.evaluate_script('performance.timeOrigin - o0')).to eq(0)
    expect(apart).to all(be_between(-1, 1))
    # (…a second behind, or a day; the page reads its own as the worker's answer comes)
    expect(worker - page).to be_between(-500, 50)
  end

  # …and a service worker's — one its registration's job makes, between the page's tasks — as its page's, made before the
  # page's first timer and after it has run its clock 5 s on: its `Date` the page's, its time origin the page's moved
  # clock's.
  it "reads the host's moved clock in a service worker as the page does" do
    frozen = Time.now + 86_400
    allow(Time).to receive(:now).and_return(frozen)
    sw = <<~JS
      self.addEventListener('message', (e) => e.source.postMessage([Date.now(), performance.timeOrigin]));
    JS
    s = simulated_session(lambda {|env|
      return [200, {'content-type' => 'text/javascript'}, [sw]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>p']]
    })
    s.visit '/'
    ask = lambda {|scope|
      s.execute_script(<<~JS)
        window.got = null;
        navigator.serviceWorker.onmessage = (e) => { got = [e.data, Date.now(), performance.timeOrigin]; };
        navigator.serviceWorker.register('/sw.js', { scope: '#{scope}' }).then((r) => {
          const w = r.installing || r.waiting || r.active;
          w.postMessage(1);
        });
      JS
      poll_until(timeout: 20) { s.evaluate_script('got') }
    }
    worker, page, origin = ask.call('/a/')
    expect(worker[0] - page).to be_between(-1000, 1000)
    expect(worker[1] / 1000.0 - frozen.to_f).to be_between(-5, 5)
    expect(origin / 1000.0 - frozen.to_f).to be_between(-5, 5)
    s.execute_script('window.r = null; setTimeout(() => { r = 1; }, 5000)')
    poll_until(timeout: 20) { s.evaluate_script('r') }
    worker, page, = ask.call('/b/')
    expect(worker[0] - page).to be_between(-1000, 1000)
    expect(worker[1] / 1000.0 - frozen.to_f).to be_between(4, 10)
  end

  # …the page's time origin and the host's offset taken from one read of the real clock: a slow rebuild of its realm (the
  # work between them, tens of ms under load) sets its `Date` behind the host's clock no more.
  it "reads the host's moved clock however long its realm took to rebuild" do
    frozen = Time.now + 86_400
    allow(Time).to receive(:now).and_return(frozen)
    allow_any_instance_of(Capybara::Simulated::V8Runtime).to receive(:rebuild_ctx).and_wrap_original do |original, *args, **kw|
      sleep 0.05
      original.call(*args, **kw)
    end
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>p']] })
    s.visit '/'
    expect(s.evaluate_script('Date.now()') / 1000.0 - frozen.to_f).to be_between(-0.001, 5)
  end

  # …and of a frozen time with a part of a millisecond, at every visit: the host's offset kept to the fraction, `Date`
  # flooring the time once — an offset truncated first read a millisecond below the frozen time's own.
  it 'reads a frozen time of a part of a millisecond to its millisecond, visit after visit' do
    frozen = Time.at((Time.now + 86_400).to_r.floor(3) + Rational(1, 1_000_000))
    allow(Time).to receive(:now).and_return(frozen)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>p']] })
    reads = Array.new(12) {
      s.visit '/'
      s.evaluate_script('Date.now()') / 1000.0 - frozen.to_f
    }
    expect(reads.min).to be >= -0.001
  end

  # …and a `travel_back` reaches the next document loaded, its `Date` what its server just rendered it with: a pop-up's, a
  # document that pop-up navigates to, and the next one the page's window boots — where the live opener's stays where it
  # was. And a `travel_to` a pop-up of a real page's (its opener's `Date` staying real). (A clock that has not moved leaves
  # a pop-up's on its opener's: the example above.)
  it "reads the host's moved clock in the next document loaded, the live ones as they were" do
    day = 86_400
    s = simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']}"]]
    })
    loaded = lambda {|win, path|
      poll_until { s.evaluate_script("#{win}.document.body?.textContent == '#{path}'") }
    }
    skew = ->(win) { s.evaluate_script("#{win}.Date.now()") / 1000.0 - Process.clock_gettime(Process::CLOCK_REALTIME) }
    frozen = Time.now + day
    allow(Time).to receive(:now).and_return(frozen)
    s.visit '/opener'
    allow(Time).to receive(:now).and_call_original

    s.execute_script("window.w = open('/after-back')")
    loaded.call('w', '/after-back')
    expect(skew.call('w')).to be_within(5).of(0)
    expect(skew.call('window')).to be_within(5).of(day)

    s.execute_script("w.location.href = '/navigated'")
    loaded.call('w', '/navigated')
    expect(skew.call('w')).to be_within(5).of(0)

    s.visit '/next'
    expect(skew.call('window')).to be_within(5).of(0)

    frozen = Time.now + day
    allow(Time).to receive(:now).and_return(frozen)
    s.execute_script("window.w2 = open('/under-travel')")
    loaded.call('w2', '/under-travel')
    expect(skew.call('w2')).to be_within(5).of(day)
    expect(skew.call('window')).to be_within(5).of(0)
  end

  # …and a frame reads the offset of the realm that made it, not the page's: after a `travel_back`, one added to a pop-up
  # that took the real clock reads real, and one added to the opener, still travelled, reads travelled.
  it "reads a frame's clock as the realm that made it does" do
    day = 86_400
    s = simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']}"]]
    })
    skew = ->(win) { s.evaluate_script("#{win}.Date.now()") / 1000.0 - Process.clock_gettime(Process::CLOCK_REALTIME) }
    frozen = Time.now + day
    allow(Time).to receive(:now).and_return(frozen)
    s.visit '/opener'
    allow(Time).to receive(:now).and_call_original
    s.execute_script("window.w = open('/popup')")
    poll_until { s.evaluate_script("w.document.body?.textContent == '/popup'") }
    s.execute_script(<<~JS)
      for (const win of [window, w]) {
        const f = win.document.createElement('iframe');
        f.srcdoc = '<p>f';
        win.document.body.append(f);
      }
    JS
    poll_until { s.evaluate_script("!!frames[0]?.document.querySelector('p') && !!w.frames[0]?.document.querySelector('p')") }

    expect(skew.call('w')).to be_within(5).of(0)
    expect(skew.call('w.frames[0]')).to be_within(5).of(0)
    expect(skew.call('window')).to be_within(5).of(day)
    expect(skew.call('frames[0]')).to be_within(5).of(day)
  end

  # …as a window's initial about:blank reads its opener's: one a real pop-up opens, of a travelled page, reads real. And a
  # clock frozen as soon as the page has loaded leaves each pop-up on the last's, however long after it comes.
  it "reads an about:blank pop-up's clock as its opener does" do
    day = 86_400
    s = simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']}"]]
    })
    skew = ->(win) { s.evaluate_script("#{win}.Date.now()") / 1000.0 - Process.clock_gettime(Process::CLOCK_REALTIME) }
    frozen = Time.now + day
    allow(Time).to receive(:now).and_return(frozen)
    s.visit '/opener'
    allow(Time).to receive(:now).and_call_original
    s.execute_script("window.w = open('/popup')")
    poll_until { s.evaluate_script("w.document.body?.textContent == '/popup'") }
    s.execute_script("window.blank = w.open('')")

    expect(skew.call('blank')).to be_within(5).of(0)
    expect(skew.call('w')).to be_within(5).of(0)
    expect(skew.call('window')).to be_within(5).of(day)
  end

  it 'keeps pop-ups on one offset under a clock frozen after the page loaded' do
    s = simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']}"]]
    })
    s.visit '/opener'
    s.execute_script("#{PageClocks::APART} window.apart = apart;")
    frozen = Time.now
    allow(Time).to receive(:now).and_return(frozen)
    %w[a b c].each do |name|
      s.execute_script("window.#{name} = open('/#{name}')")
      poll_until { s.evaluate_script("#{name}.document.body?.textContent == '/#{name}'") }
      sleep 0.3
    end

    expect(s.evaluate_script('[b, c].map((w) => apart(w.Date.now, a.Date.now))')).to all(be_between(-1, 1))
  end

  # …and on that one clock a frame's timer falls due: one its parent's task sets in it, at whatever offset in the
  # parent's step, runs its timeout after on the frame's `Date` and `performance.now()` alike, never before (HTML timer
  # initialization) — the frame scheduled on its own clock a step behind the parent's while reading the parent's, and a
  # `setTimeout(…, 50)` ran at once (Chrome: 50.2, 100.2, 250.4).
  it "runs a timer a parent's task sets in its frame after its timeout" do
    s = simulated_session(lambda {|env|
      if env['PATH_INFO'] == '/f'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><script>window.go = (ms, cb) => { const v = RustyRacer.steps.virtualNow, v0 = v(), p0 = performance.now(), d0 = Date.now(); setTimeout(() => cb([ms, performance.now() - p0, Date.now() - d0, v() - v0]), ms); };</script>']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><iframe src="/f"></iframe>']]
      end
    })
    s.visit '/'
    poll_until { s.evaluate_script("typeof document.querySelector('iframe').contentWindow.go == 'function'") }
    s.execute_script(<<~JS)
      window.got = [];
      const fw = document.querySelector('iframe').contentWindow;
      const cases = [1, 4, 10, 16, 50, 100, 250];
      let i = 0;
      const next = () => {
        if (i >= cases.length) return;
        const ms = cases[i++];
        setTimeout(() => fw.go(ms, (r) => { got.push(r); next(); }), (37 * i) % 90);
      };
      next();
    JS
    got = poll_until(timeout: 30) { s.evaluate_script('got.length == 7 && got') }
    got.each do |ms, perf, date, virtual|
      expect(perf).to be >= ms - 0.1
      expect(date).to be >= ms - 1
      # (…and no later, on the clock no script's real time moves)
      expect(virtual).to be_between(ms, ms + 1)
    end
  end
end
