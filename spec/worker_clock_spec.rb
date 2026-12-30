# frozen_string_literal: true

require 'capybara/simulated'
require 'cgi'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'

# A worker's clock follows the window's (`Browser#run_worker`'s `worker_clock_step`): a timer it sets waits for the
# window's clock to reach it — not fired at once by the message's quiescence drive, not owed whatever the window moved
# before it was set (while the worker had no timer, or earlier in the step that posted the message), and not run ahead
# by a burst of messages that moved the window nowhere.
RSpec.describe 'Worker clock', engine_global: true do
  def page(worker_js, script = '')
    <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
      window.log = [];
      const w = new Worker(URL.createObjectURL(new Blob([#{worker_js.to_json}], {type: 'text/javascript'})));
      window.w = w;
      w.onmessage = (e) => window.log.push([e.data, performance.now()]);
      #{script}
      </script></body>
    HTML
  end

  def visit_page(worker_js, script = '')
    html    = page(worker_js, script)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit('/')
    poll_until { session.evaluate_script('window.log.length') >= 1 }
    session
  end

  # (…the window's clock from the post to the worker's message back)
  def waited(session)
    poll_until(timeout: 10) { session.evaluate_script('window.log.length') >= 2 }
    late, at = session.evaluate_script('window.log[1]')
    expect(late).to eq('late')
    at - session.evaluate_script('window.posted')
  end

  # The window moves on 30 s while the worker has no timer, and posts to it — each way a window posts to a worker — as
  # a timer of its 30 s step fires; the 2 s timer the worker then sets fires once the window's clock has moved about
  # that far, not at once.
  {
    'Worker#postMessage' => [
      'onmessage = () => late();',
      'const post = () => w.postMessage(1);'
    ],
    'a transferred MessagePort' => [
      'onmessage = (e) => { e.ports[0].onmessage = () => late(); };',
      'const ch = new MessageChannel(); w.postMessage(0, [ch.port2]); const post = () => ch.port1.postMessage(1);'
    ],
    'a BroadcastChannel' => [
      "new BroadcastChannel('c').onmessage = () => late();",
      "const bc = new BroadcastChannel('c'); const post = () => bc.postMessage(1);"
    ]
  }.each do |route, (worker_js, script)|
    it "waits a timer set from #{route} out on the window's clock" do
      session = visit_page(<<~JS, <<~SCRIPT)
        const late = () => setTimeout(() => postMessage('late'), 2000);
        setTimeout(() => postMessage('ready'), 100);
        #{worker_js}
      JS
        #{script}
        window.arm = () => setTimeout(() => { window.posted = performance.now(); post(); }, 30000);
      SCRIPT
      session.execute_script('window.arm()')
      session.driver.browser.advance_virtual_clock_ms(30_000)
      expect(waited(session)).to be >= 1500
    end
  end

  # …and a frame's: its tasks run after the window's in a step, and its post reads the step's end.
  it "waits a timer set from a frame's post out on the window's clock" do
    worker_js = <<~JS
      setTimeout(() => postMessage('ready'), 100);
      onmessage = () => setTimeout(() => postMessage('late'), 2000);
    JS
    frame = <<~HTML
      <!doctype html><meta charset="utf-8"><script>
      const w = new Worker(URL.createObjectURL(new Blob([#{worker_js.to_json}], {type: 'text/javascript'})));
      w.onmessage = (e) => parent.log.push([e.data, parent.performance.now()]);
      window.arm = () => setTimeout(() => { parent.posted = parent.performance.now(); w.postMessage(1); }, 30000);
      </script>
    HTML
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>window.log = [];</script>
      <iframe srcdoc="#{CGI.escapeHTML(frame)}"></iframe></body>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit('/')
    poll_until { session.evaluate_script('window.log.length') >= 1 }
    session.execute_script('frames[0].arm()')
    session.driver.browser.advance_virtual_clock_ms(30_000)
    expect(waited(session)).to be >= 1500
  end

  it 'runs a pending timer no faster for a burst of messages' do
    session = visit_page(<<~JS)
      setTimeout(() => postMessage('ready'), 100);
      onmessage = (e) => { if (e.data === 'arm') setTimeout(() => postMessage('late'), 3000); };
    JS
    session.execute_script("window.posted = performance.now(); w.postMessage('arm')")
    200.times { session.execute_script("w.postMessage('x')") }
    expect(waited(session)).to be >= 2500
  end

  # …and its `Date` and `performance.now()` read that clock, not the real time between the window's steps beside it as
  # well: a worker's `setTimeout(…, 3000)` on a page at rest read 6,000 ms of either.
  it "reads its timer's time on its clock" do
    session = visit_page(<<~JS)
      postMessage('ready');
      onmessage = () => {
        const t0 = performance.now(), d0 = Date.now();
        setTimeout(() => postMessage([performance.now() - t0, Date.now() - d0]), 3000);
      };
    JS
    session.execute_script("w.postMessage('go')")
    poll_until(timeout: 20) {
      sleep 0.25
      session.evaluate_script('window.log.length') >= 2
    }
    perf, date = session.evaluate_script('window.log[1][0]')
    # (…given what its two short turns can be stopped for, a small part of the 3 s)
    expect(perf).to be_between(3000, 4000)
    expect(date).to be_between(2999, 4000)
  end

  # Its time origin is the time it was made at, on the window's clock: its `timeOrigin + now()` reads what the window's
  # does, as its `Date` does (HR-Time §5: one shared monotonic clock) — no earlier than the window's turn that posted to it
  # began, and ahead by little more than the real time its start took, which its clock begins with. (It read a poll step
  # behind: an idle worker's clock moved only with a timer to run.)
  it "reads the window's time" do
    session = visit_page(<<~JS)
      postMessage('ready');
      onmessage = () => postMessage([performance.timeOrigin + performance.now(), Date.now()]);
    JS
    session.execute_script(<<~JS)
      const now = () => [performance.timeOrigin + performance.now(), Date.now()];
      window.turn = [now()];
      w.postMessage('go');
      turn.push(now());
    JS
    poll_until { session.evaluate_script('window.log.length') >= 2 }
    worker = session.evaluate_script('window.log[1][0]')
    from, to = session.evaluate_script('window.turn')
    worker.each_index do |i|
      expect(worker[i]).to be_between(from[i] - 1, to[i] + 500)
    end
  end

  # A message reaches the window no earlier than the worker's time as it posted it: model time the worker spent that the
  # window's clock did not follow — a synchronous request's modeled server delay — is on the window's clock as the
  # message lands, and there once. (Its page read the message before the worker's 300 ms wait was over.)
  it 'delivers a message no earlier than the time it was posted at' do
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
      window.log = [];
      const src = "onmessage = () => { const t = Date.now(), x = new XMLHttpRequest(); x.open('GET', '" + location.origin + "/slow', false); x.send(); postMessage([t, Date.now()]); };";
      window.w = new Worker(URL.createObjectURL(new Blob([src], {type: 'text/javascript'})));
      w.onmessage = (e) => log.push([...e.data, Date.now()]);
      </script></body>
    HTML
    session = simulated_session(lambda {|env|
      if env['PATH_INFO'] == '/slow'
        sleep 0.3
        [200, {'content-type' => 'text/plain'}, ['slow']]
      else
        [200, {'content-type' => 'text/html'}, [html]]
      end
    })
    session.visit('/')
    session.execute_script("w.postMessage('go')")
    asked, posted, landed = poll_until { session.evaluate_script('log[0]') }
    expect(posted - asked).to be >= 299
    expect(landed - posted).to be_between(-1, 200)
  end

  # A worker busy on its own — spinning, crunching — while the window rests is none of the window's time: the window's
  # clock moves as the host steps it, and counting the worker's run beside that ran it at twice its pace.
  it "leaves the window's clock to its own pace while it is busy" do
    session = visit_page(<<~JS)
      postMessage('ready');
      onmessage = () => { const a = Date.now(); while (Date.now() - a < 2000); postMessage('spun'); };
    JS
    session.execute_script(<<~JS)
      window.r = null;
      const t0 = performance.now();
      w.postMessage('go');
      setTimeout(() => { r = performance.now() - t0; }, 1000);
    JS
    r = poll_until(timeout: 20) {
      sleep 0.1
      session.evaluate_script('r')
    }
    # (…2000 at twice its pace)
    expect(r).to be_between(1000, 1500)
  end

  # Every message from another agent lands no earlier than its sender's time as it sent it, whatever carries it — a
  # transferred MessagePort, a BroadcastChannel, a SharedWorker's port, as a worker's own postMessage: a worker spinning
  # 500 ms before posting on a port read 0 ms on its page; a SharedWorker's 101 (Chrome: 504 each). (…a spin on the whole
  # milliseconds `Date.now()` reads ends as much as one short of 500 of `performance.now()`; and as long past them as the
  # machine stopped it at its end, so its length is the worker's own to tell)
  {
    'a transferred MessagePort' => [
      "onmessage = () => { const ch = new MessageChannel(); postMessage('port', [ch.port2]); ch.port1.postMessage(spin()); };",
      "w.onmessage = (e) => { e.ports[0].onmessage = landed; };"
    ],
    'a BroadcastChannel' => [
      "onmessage = () => { const bc = new BroadcastChannel('c'); bc.postMessage(spin()); };",
      "new BroadcastChannel('c').onmessage = landed;"
    ],
    "a dedicated worker's postMessage" => [
      "onmessage = () => { postMessage(spin()); };",
      'w.onmessage = landed;'
    ]
  }.each do |route, (worker_js, listen)|
    it "lands a message on #{route} at its sender's time" do
      src = "const spin = () => { const a = Date.now(); while (Date.now() - a < 500); return Date.now() - a; }; #{worker_js}"
      html = <<~HTML
        <!doctype html><meta charset="utf-8"><body><script>
        window.took = null;
        const w = new Worker(URL.createObjectURL(new Blob([#{src.to_json}], {type: 'text/javascript'})));
        let t0 = 0;
        const landed = (e) => { window.took = [performance.now() - t0, e.data]; };
        #{listen}
        setTimeout(() => { t0 = performance.now(); w.postMessage('go'); }, 10);
        </script></body>
      HTML
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
      session.visit('/')
      took, spun = poll_until(timeout: 20) { session.evaluate_script('window.took') }
      expect(took).to be_between(spun - 1, spun + 200)
    end
  end

  it "lands a SharedWorker's message at its time" do
    src = "onconnect = (e) => { const p = e.ports[0]; p.onmessage = () => { const a = Date.now(); while (Date.now() - a < 500); p.postMessage(Date.now() - a); }; };"
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
      window.took = null;
      const w = new SharedWorker(URL.createObjectURL(new Blob([#{src.to_json}], {type: 'text/javascript'})));
      let t0 = 0;
      w.port.onmessage = (e) => { window.took = [performance.now() - t0, e.data]; };
      setTimeout(() => { t0 = performance.now(); w.port.postMessage('go'); }, 10);
      </script></body>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit('/')
    took, spun = poll_until(timeout: 20) { session.evaluate_script('window.took') }
    expect(took).to be_between(spun - 1, spun + 200)
  end

  # A post on a BroadcastChannel a worker listens on is taken at the time it was posted at, the window's step waiting for
  # it — where the host knows the worker listens on the name (`Browser#broadcast_to_workers`). A second close() of a
  # channel is no close (HTML: it sets the closed flag again), and its host counted the name's listeners gone twice: the
  # worker's other channel of the name counted nowhere, its posts taken a step of the window's later, as the thread got
  # to them. (What the host counts is read here directly: which step a worker's thread wins is a race this spec cannot
  # pin.)
  it "counts a channel closed twice as closed once" do
    session = visit_page(<<~JS)
      const a = new BroadcastChannel('p'), b = new BroadcastChannel('p');
      a.close();
      a.close();
      postMessage('ready');
    JS
    browser = session.driver.browser
    host    = browser.instance_variable_get(:@worker_host)
    expect(browser.instance_variable_get(:@workers).keys.map {|h| host.bc_listening?(h, 'p') }).to eq([true])
  end

  # A worker's clock is its window's: one whose script set a timer reads the window's `Date` (it read 50 ms ahead for good:
  # the drain that ran its first timers moved its clock on by a step of its own). What it reads is held to the window's
  # turn that posted to it, from its first read of `Date` to its last: the window's clock goes on through that turn's real
  # time — the post's own work among it — and the worker's catches up with where the turn left it, so a turn a loaded
  # machine preempted for a few milliseconds is that much later on both clocks, none of it the worker's lead. (…one
  # preempted past its last read by as much ahead of that: a lead for good is there at each of three turns)
  it "reads its window's Date after setting a timer as it began" do
    session = visit_page(<<~JS)
      setTimeout(() => {}, 0);
      onmessage = () => postMessage(Date.now());
      postMessage('ready');
    JS
    session.execute_script(<<~JS)
      window.turns = [];
      for (const t of [500, 700, 900]) setTimeout(() => { const from = Date.now(); w.postMessage(null); turns.push([from, Date.now()]); }, t);
    JS
    poll_until { session.evaluate_script('window.log.length') >= 4 }
    reads = session.evaluate_script('window.log.slice(1).map((l) => l[0])')
    turns = session.evaluate_script('window.turns')
    expect(reads.zip(turns).map {|read, (from, _)| read - from }).to all(be >= -1)
    expect(reads.zip(turns).map {|read, (_, to)| read - to }.min).to be <= 5
  end

  # A worker's clock is its window's as it last caught up with it, and its own time since — not its scripts' time from
  # before then on top, which the window's clock went on through as well: a worker spinning 20 ms of every 50 read its
  # page's `Date` 187, 386, 586 and 1186 ms ahead at 0.5, 1.5, 3 and 6 s (Chrome: 0 each), and one of every 200, as
  # here, 212 at 4 s. It reads no further ahead
  # than the tick it is in: 20 ms, and what the machine stops one for — the least of several late reads, with 180 ms from
  # one tick to the next for the worker to come out of one it was stopped in.
  it "keeps a busy worker's Date on its window's" do
    session = visit_page(<<~JS)
      setInterval(() => { const e = performance.now() + 20; while (performance.now() < e); }, 200);
      onmessage = (e) => postMessage(Date.now() - e.data);
      postMessage('ready');
    JS
    session.execute_script('for (let t = 4000; t <= 5000; t += 125) setTimeout(() => w.postMessage(Date.now()), t);')
    poll_until(timeout: 30) {
      sleep 0.1
      session.evaluate_script('window.log.length') >= 10
    }
    gaps = session.evaluate_script('window.log.slice(1).map((l) => l[0])')
    expect(gaps).to all(be >= -1)
    expect(gaps.min).to be <= 60
  end

  # …from its first statement: its clock begins just past its time origin, not at the real time its start took (its
  # script fetched, its isolate made), and a timer it sets as it begins runs its timeout after on its clock, never before.
  it 'begins its clock at its first statement' do
    session = visit_page(<<~JS)
      const start = performance.now();
      setTimeout(() => postMessage([start, performance.now() - start]), 300);
    JS
    start, waited = session.evaluate_script('window.log[0][0]')
    expect(start).to be_between(0, 5)
    expect(waited).to be_between(300, 1000)
  end

  # …past what starting it took, the same every run (Browser::WORKER_START_MS): a worker made on its predecessor's
  # first message begins a start on from it. A step of `now()`'s resolution put each one tick on, a difference of two
  # time origins a double can read as 0.09985 (hr-time/clamped-time-origin.html).
  it 'begins its clock past its start' do
    session = visit_page('postMessage([performance.timeOrigin, performance.now()]);', <<~SCRIPT)
      const url = URL.createObjectURL(new Blob(['postMessage(performance.timeOrigin);'], {type: 'text/javascript'}));
      window.origins = [];
      const next = () => {
        const worker = new Worker(url);
        worker.onmessage = (e) => { window.origins.push(e.data); if (window.origins.length < 10) next(); };
      };
      next();
    SCRIPT
    _origin, start = session.evaluate_script('window.log[0][0]')
    expect(start).to eq(1)
    origins = poll_until { (o = session.evaluate_script('window.origins')).size == 10 && o }
    expect(origins.each_cons(2).map {|a, b| b - a }).to all(be >= 0.9)
  end

  # …nor is its making any of its maker's time: the real time its spawn takes — its thread started, its isolate begun,
  # 10 ms at rest and 70 under load — is the host's, which a browser's `new Worker()` returns before. Counted as the
  # page's script time, its clock read eight spawns' worth on (158 ms), and the timers it set before them ran that much
  # late, behind the clock its workers begin at: a worker's message posted past a 200 ms import ran ahead of the page's
  # 100 ms timer on a loaded machine.
  it "takes none of its maker's time to be made" do
    session = visit_page('postMessage(1);', <<~SCRIPT)
      const url = URL.createObjectURL(new Blob(['1'], {type: 'text/javascript'}));
      const reads = [performance.now()];
      for (let i = 0; i < 8; i++) {
        new Worker(url);
        reads.push(performance.now());
      }
      window.spent = reads.slice(1).map((at, i) => at - reads[i]).sort((a, b) => a - b);
    SCRIPT
    # (…the middle one's: the page's own script is stopped now and then on a loaded machine, too)
    expect(session.evaluate_script('window.spent[4]')).to be < 4
  end

  # …and nor is its terminating: the host joins its thread for a grace, then stops a busy one's script — a busy worker's
  # read 51 ms on its terminator's clock.
  it "takes none of its maker's time to be terminated" do
    busy    = 'postMessage(1); setTimeout(() => { for (;;) {} }, 0);'
    session = visit_page(busy, <<~SCRIPT)
      const others = [1, 2].map(() => new Worker(URL.createObjectURL(new Blob([#{busy.to_json}]))));
      for (const worker of [w, ...others]) {
        worker.onmessage = () => setTimeout(() => {
          const before = performance.now();
          worker.terminate();
          window.log.push(performance.now() - before);
        }, 50);
      }
    SCRIPT
    # (…the least of three: the page's own script may be stopped, on a loaded machine)
    spent = poll_until { l = session.evaluate_script('window.log'); l.size == 3 && l }
    expect(spent.min).to be < 30
  end

  # What the host tells a worker of its own accord — the network going off line here, as a keepalive request's answer, a
  # Soft Update to time or the registration's changes — is taken at the time it came: it was put in the inbox with the
  # worker not asked, and the window, going on at once, ran past it before the worker's thread got there. The window's
  # clock stands still between two commands, so the worker's 50 ms timer is set at the time the page's 30 and 80 ms ones
  # were, and runs between them; it ran after both.
  it 'takes the network going off line at the time it came' do
    logs = Array.new(3) {
      session = visit_page(
        "postMessage('ready'); addEventListener('offline', () => setTimeout(() => postMessage('w'), 50));",
        'setInterval(() => {}, 5);'
      )
      session.execute_script("for (const t of [30, 80]) setTimeout(() => log.push(['T' + t]), t);")
      session.driver.browser.online = false
      log = poll_until(timeout: 10) { l = session.evaluate_script('log'); l.size == 4 && l }
      log.map(&:first)
    }
    # (…in one of three, as a worker the machine stops for 30 ms is late by its own clock; it was after both in each)
    expect(logs).to include(%w[ready T30 w T80])
  end

  # A busy worker's answer is run at the time it was sent at, on the page's virtual clock: the page's own timers due
  # before then run first, and every later one at its time. It ran as it came, the page's `Date` lifted 1 s by it — ahead
  # of the page's `setTimeout(…, 300)` and `(…, 600)`, which then ran 1 s late, and its `(…, 1500)` read 2502 (Chrome:
  # 300, 600, the answer at 1101, 1500).
  it "runs a busy worker's answer at its time, among the page's timers" do
    session = visit_page(<<~JS)
      onmessage = () => { const a = Date.now(); while (Date.now() - a < 1000); postMessage('crunched'); };
      postMessage('ready');
    JS
    session.execute_script(<<~JS)
      window.order = [];
      const t0 = performance.now();
      const at = (what) => order.push([what, Math.round(performance.now() - t0)]);
      w.onmessage = () => at('crunched');
      setTimeout(() => w.postMessage('go'), 100);
      for (const ms of [300, 600, 1500]) setTimeout(() => at(ms), ms);
    JS
    order = poll_until(timeout: 30) {
      sleep 0.1
      session.evaluate_script('order.length == 4 && order')
    }
    expect(order.map(&:first)).to eq([300, 600, 'crunched', 1500])
    expect(order.last[1]).to be_between(1500, 2000)
  end

  # …and with several senders at once — three workers busy 300, 150 and 220 ms, one answering on a port, beside the page's
  # own post to itself — each answer runs in its turn among the page's timers, by its time, and the page's `Date` is its
  # virtual clock's again after them. With two waiting, each took the other's turn for a timer of the page's, or the
  # clock the other had lifted for the page's own, and ran ahead of the page's timers, its `Date` 100–220 ms ahead for
  # good (Chrome: self 11, T50 61, T100 111, B150 160, T200 211, Cport220 230, T250 261, A300 310, T350 361).
  it 'runs the answers of several busy workers in turn among the page’s timers' do
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
      const mk = (ms, tag) => new Worker(URL.createObjectURL(new Blob([`onmessage = () => { const d = Date.now(); while (Date.now() - d < ${ms}); postMessage(['${tag}', Date.now()]); };`])));
      const A = mk(300, 'A300'), B = mk(150, 'B150');
      const mc = new MessageChannel();
      const C = new Worker(URL.createObjectURL(new Blob([`onmessage = (e) => { const p = e.ports[0]; const d = Date.now(); while (Date.now() - d < 220); p.postMessage(['Cport220', Date.now()]); };`])));
      window.log = [];
      // (…each with the time it is of — the `Date` its worker posted it at, the one its timer is due at — and how far the
      // page's `Date` is ahead of its virtual clock)
      const at = ([x, time]) => log.push([x, time, Date.now() - RustyRacer.steps.virtualNow()]);
      A.onmessage = (e) => at(e.data); B.onmessage = (e) => at(e.data); mc.port1.onmessage = (e) => at(e.data);
      window.onmessage = (e) => at(e.data);
      setTimeout(() => {
        at(['start', Date.now()]);
        A.postMessage(0); B.postMessage(0); C.postMessage(0, [mc.port2]);
        postMessage(['self', Date.now()], '*');
        for (const t of [50, 100, 200, 250, 350, 600]) {
          const due = Date.now() + t;
          setTimeout(() => at(['T' + t, due]), t);
        }
      }, 10);
      </script></body>
    HTML
    runs = Array.new(3) {
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
      session.visit('/')
      log = poll_until(timeout: 30) {
        sleep 0.1
        l = session.evaluate_script('log')
        l.size == 11 && l
      }
      expect(log.map(&:first)).to contain_exactly(*%w[start self T50 T100 B150 T200 Cport220 T250 A300 T350 T600])
      log
    }
    # (…by its time as its worker told it, which a loaded machine makes later than the worker's spin; in the best of three
    # runs, as a step of the window's goes on without a worker it has waited a real second for, `ROUND_TRIP_BUDGET`)
    out_of_turn = runs.map {|log| log.each_cons(2).map {|(_, time), (_, later)| time - later }.max }
    expect(out_of_turn.min).to be <= 1, runs.inspect
    # (…the page's scripts' real time, the least of the three: next to none, but for what stops them)
    expect(runs.map {|log| log.last[2] - log.first[2] }.min).to be_between(0, 80)
  end

  # A worker busy on its own while the window waits on nothing of it is none of the window's time, however the host
  # waits for the worker's ticks: a page's `setTimeout(…, 3000)` beside a worker spinning 20 ms of every 50 read 3605.
  it "keeps a busy worker's ticks out of the window's time" do
    session = visit_page(<<~JS)
      postMessage('ready');
      setInterval(() => { const e = Date.now() + 20; while (Date.now() < e); }, 50);
    JS
    session.execute_script('window.r = null; const t0 = performance.now(); setTimeout(() => { r = performance.now() - t0; }, 3000);')
    r = poll_until(timeout: 30) {
      sleep 0.1
      session.evaluate_script('r')
    }
    expect(r).to be_between(3000, 3300)
  end

  # …and across a new isolate — a refused context reset's cold rebuild, its event loop's clock begun again at 0, the one
  # way the window's clock goes back: a worker of the next page reads the page's `Date` and the host's travelled clock,
  # and waits a timer out on the new clock.
  it "follows the window's clock across a new isolate" do
    later = Time.now + 86_400 * 400
    allow(Time).to receive(:now).and_return(later)
    session = visit_page("onmessage = () => setTimeout(() => postMessage(['late', Date.now()]), 1000); postMessage('ready');")
    session.execute_script('window.r = null; setTimeout(() => { r = 1; }, 5000)')
    poll_until(timeout: 20) { session.evaluate_script('r') }
    allow_any_instance_of(Capybara::Simulated::V8Runtime::Ctx).to receive(:reset).and_raise(RuntimeError, 'refused')
    expect { session.visit('/again') }.to output(/falling back to cold rebuild/).to_stderr
    poll_until { session.evaluate_script('window.log.length') >= 1 }
    session.execute_script("window.posted = [performance.now(), Date.now()]; w.postMessage('go')")
    poll_until(timeout: 20) { session.evaluate_script('window.log.length') >= 2 }
    (late, date), at = session.evaluate_script('window.log[1]')
    posted, page = session.evaluate_script('window.posted')
    expect(late).to eq('late')
    expect(at - posted).to be_between(1000, 1300)
    expect(date - page).to be_between(1000, 1500)
    expect(date / 1000.0 - later.to_f).to be_between(-5, 5)
  end

  # A worker's `Date` is its window's host clock's: a test's `travel_to` moves it as it moves the page's, and its time
  # origin with it.
  it "reads the host's travelled clock" do
    later = Time.now + 86_400 * 400
    allow(Time).to receive(:now).and_return(later)
    session = visit_page("postMessage([Date.now(), performance.timeOrigin, new Date().getFullYear()]);")
    worker = session.evaluate_script('window.log[0][0]')
    page = session.evaluate_script('[Date.now(), performance.timeOrigin]')
    expect(worker[2]).to eq(later.year)
    expect((worker[0] - page[0]).abs).to be < 1000
    expect((worker[1] - page[1]).abs).to be < 1000
  end

  # A clock a message brought on runs on from there with the script that takes it, as Chrome's and Firefox's does, rather
  # than stand still until real time has passed as long as it was brought on by: a worker spinning 100 ms for a page that
  # had spun 400 took 500 ms of real time for it. (Work that reads no clock, whose time it has to show: a read on either
  # side of it.)
  {
    "a worker's under the message of a page that ran on" => [
      'onmessage = () => postMessage(work());',
      'const go = () => { spin(400); w.postMessage(1); };'
    ],
    "a worker's that ran on in the message before" => [
      'let n = 0; onmessage = () => { if (n++) postMessage(work()); else spin(400); };',
      'const go = () => { w.postMessage(1); w.postMessage(1); };'
    ],
    "the page's under the message of a worker that ran on" => [
      'onmessage = () => { spin(400); postMessage(1); };',
      'const go = () => { w.onmessage = () => log.push([work()]); w.postMessage(1); };'
    ]
  }.each do |whose, (worker_js, script)|
    it "moves with the script, where it was brought on: #{whose}" do
      lib = <<~JS
        const spin = (ms) => { const t = performance.now(); while (performance.now() - t < ms); };
        const work = () => { const t = performance.now(); let x = 0; for (let i = 0; i < 2e6; i++) x += Math.sin(i); return x && performance.now() - t; };
      JS
      session = visit_page("#{lib} postMessage('ready'); #{worker_js}", "#{lib} #{script}")
      session.execute_script('go()')
      poll_until(timeout: 10) { session.evaluate_script('log.length') >= 2 }
      expect(session.evaluate_script('log[1][0]')).to be > 1
    end
  end

  # A synchronous request waits its server's 300 ms out inside send() under a clock a busy worker's message brought on:
  # the wait passes after the time the message brought the clock to, as the script's own time does. It read 0 ms — the
  # server's time spent beneath the hold, which the clock had not yet reached. Chrome 159 and Firefox 162: 300. (…once:
  # 600, twice)
  it "reads a synchronous request's time under a clock a worker's message brought on" do
    html    = page('onmessage = () => { const t = Date.now(); while (Date.now() - t < 500); postMessage(1); }; postMessage(0);')
    session = simulated_session(lambda {|env|
      Capybara::Simulated::SleepHook.slept(0.3) if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, [html]]
    })
    session.visit('/')
    poll_until { session.evaluate_script('window.log.length') >= 1 }
    session.execute_script(<<~JS)
      window.took = null;
      w.onmessage = () => {
        const t = performance.now(), x = new XMLHttpRequest();
        x.open('GET', '/slow', false);
        x.send();
        took = performance.now() - t;
      };
      w.postMessage(1);
    JS
    expect(poll_until(timeout: 10) { session.evaluate_script('took') }).to be_between(299, 450)
  end
end
