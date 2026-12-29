# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML "navigate" runs a few steps at once and the rest in parallel with the event loop: its response fetched, its document
# unloaded and the next one made ("attempt to populate the history entry's document", "finalize a cross-document
# navigation"). So what is due before all that runs first, and the frame's document and window are the old ones until then:
# here, a task of the agent's event loop behind every other due at its instant (timers.rs `BEHIND`). Each page below as
# Chrome 157 and Firefox 159 ran it (fn_*.html, 2026-11-06, two runs each). They ask `beforeunload` inside `navigate`,
# before the setter returns, where HTML queues it: beforeunload_timing_spec.rb.
RSpec.describe 'a frame navigation as tasks' do
  def session(pages)
    simulated_session(->(env) {
      query = env['QUERY_STRING'].to_s
      key   = env['PATH_INFO'] + (query.empty? ? '' : "?#{query}")
      body  = pages[key] || pages[env['PATH_INFO']]
      next [204, {}, []] if body == :no_content

      [body ? 200 : 404, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
    })
  end

  def child_log = <<~HTML
    <title>child</title><script>
      const tag = location.search.slice(1) || 'sd';
      const log = (s) => top.L.push(tag + ':' + s);
      log('script');
      for (const type of ['load', 'beforeunload', 'pagehide', 'unload']) addEventListener(type, () => log(type));
      setTimeout(() => log('t0'), 0);
    </script><a id="a" href="/child?viaA">x</a>
  HTML

  # A page with a frame at `/child?old`, whose `run(f)`, the page quiet by then, logs what comes in `L`.
  def log_of(run, attrs: 'src="/child?old"', pages: {})
    s = session({
      '/child' => child_log,
      '/'      => <<~HTML
        <title>page</title><iframe id="f" name="fr" #{attrs}></iframe><pre id="out"></pre>
        <form id="fm" target="fr" action="/child"><input type="hidden" name="viaF" value="1"></form>
        <a id="ln" target="fr" href="/child?viaL">l</a>
        <script>
          const L = window.L = [];
          const U = (f) => { const d = f.contentDocument; return d ? String(d.URL).replace(/^.*\\//, '') : 'null'; };
          const timers = () => {
            queueMicrotask(() => L.push('M'));
            setTimeout(() => L.push('P0'), 0);
            setTimeout(() => L.push('P5'), 5);
            setTimeout(() => L.push('P40'), 40);
          };
          onload = () => setTimeout(() => {
            L.length = 0;
            const f = document.getElementById('f');
            #{run}
            setTimeout(() => { document.getElementById('out').textContent = L.join(' '); document.title = 'done'; }, 500);
          }, 50);
        </script>
      HTML
    }.merge(pages))
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    s.find('#out', visible: :all).text(:all).split(' ')
  end

  # A `srcdoc` set: zero timers queued after it run before the old document goes.
  # Chrome: set old:bu ret M P0 old:ph old:un new:script new:load P-load new:t0 P5 P40. Firefox: the same but for its new:t0
  # before new:load, and a P1 in or out by a run.
  it 'unloads the old document of a srcdoc set after the zero timers queued behind it' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load:' + U(f));
      L.push('set');
      f.srcdoc = "<script>top.L.push('new:script'); addEventListener('load', () => top.L.push('new:load')); setTimeout(() => top.L.push('new:t0'), 0)<\\/script>";
      L.push('ret:' + U(f));
      timers();
    JS
    expect(log).to eq(%w[
      set old:beforeunload ret:child?old M P0
      old:pagehide old:unload
      new:script new:load P-load:about:srcdoc new:t0 P5 P40
    ])
  end

  # …and a `src` set the same, its window and its document the old ones until then, and the same window after.
  # Chrome and Firefox: `ret:…old:sameW=true:sameD=true M P0 P0read:…old`, `P-load:…new:sameW=true`.
  it "keeps the frame's document and window until the navigation's task, and a same-origin frame's WindowProxy after" do
    log = log_of(<<~JS)
      const w = f.contentWindow, d = f.contentDocument;
      f.onload = () => L.push('load:' + U(f) + ':' + (f.contentWindow === w));
      f.src = '/child?new';
      L.push('ret:' + U(f) + ':' + (f.contentWindow === w) + ':' + (f.contentDocument === d));
      setTimeout(() => L.push('P0:' + U(f)), 0);
    JS
    expect(log).to eq(%w[
      old:beforeunload ret:child?old:true:true P0:child?old
      old:pagehide old:unload
      new:script new:load load:child?new:true new:t0
    ])
  end

  # Zero timers chained from one queued behind the `src` set run until their nesting clamp moves the clock on, which ends
  # the navigation's wait. Chrome `c0 … c4` then the old document's pagehide; Firefox `c0 c1 c2`.
  it 'waits for a chain of zero timers no further than their nesting clamp' do
    log = log_of(<<~JS)
      f.src = '/child?new';
      let n = 0;
      const tick = () => { L.push('c' + n++); if (n < 8) setTimeout(tick, 0); };
      setTimeout(tick, 0);
    JS
    expect(log.take(7)).to eq(%w[old:beforeunload c0 c1 c2 c3 c4 old:pagehide])
    expect(log.index('c5')).to be > log.index('new:load')
  end

  # …nor a loop polling for the next document with zero timers awaited, which nests in no timer: the clock stays, and the
  # navigation goes on all the same (WPT replace-before-load/iframe-src), each of its tasks past `BEHIND_WAITS` tasks run at
  # its instant — 128 for a `src`, its document aborted and then its commit.
  it 'waits for a loop of awaited zero timers no further than a bounded number of tasks' do
    log = log_of(<<~JS)
      f.src = '/child?new';
      (async () => {
        let polls = 0;
        while (U(f) !== 'child?new' && polls++ < 2000) await new Promise((r) => setTimeout(r, 0));
        L.push(polls < 2000 ? 'reached' : 'starved');
      })();
    JS
    expect(log).to include('reached')
  end

  # A document's `beforeunload` handlers' message to the page comes with that document still the frame's: the rest of the
  # navigation is a task of its own (WPT compile-event-handler-settings-objects). `event.source` the frame's window.
  it "delivers a beforeunload handler's message with the document still the frame's" do
    log = log_of(<<~JS, attrs: 'src="/uh"', pages: {'/uh' => %(<script>window.name = "n"; addEventListener("beforeunload", () => parent.postMessage("bye", "*"))</script>)})
      addEventListener('message', (e) => L.push(e.data + ':' + e.source.name + ':' + (e.source === f.contentWindow) + ':' + U(f)));
      f.src = '/child?new';
    JS
    expect(log.first).to eq('bye:n:true:uh')
  end

  # A frame's `load` comes before the message its document's `load` handler queues, whoever built it: the parent's own
  # load flushing the build ahead of the navigation's task (WPT redirect-keepalive, localstorage-about-blank-3P).
  it "fires the frame's load before the message its document posted as it loaded, its build flushed by the page's load" do
    s = session(
      '/'  => <<~HTML,
        <title>p</title><pre id="out"></pre><script>
          const L = [];
          addEventListener('message', () => L.push('message'));
          const f = document.createElement('iframe');
          f.src = '/k';
          f.addEventListener('load', () => L.push('load'));
          document.documentElement.appendChild(f);
          setTimeout(() => { document.getElementById('out').textContent = L.join(' '); document.title = 'done'; }, 100);
        </script>
      HTML
      '/k' => '<script>addEventListener("load", () => parent.postMessage("t", "*"))</script>'
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('load message')
  end

  # A second `src` before the first commits cancels it: its response fetched by nothing, its document never made, one
  # `load`. The document asked for each, as each navigation asks before it looks whether it is still the ongoing one.
  # Chrome and Firefox: set old:bu old:bu ret M P0 old:ph old:un b:script b:load P-load:…b.
  it 'cancels a navigation with a second src set before it commits' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load:' + U(f));
      L.push('set');
      f.src = '/child?a';
      f.src = '/child?b';
      L.push('ret:' + U(f));
      timers();
    JS
    expect(log).to eq(%w[
      set old:beforeunload old:beforeunload ret:child?old M P0
      old:pagehide old:unload
      b:script b:load P-load:child?b b:t0 P5 P40
    ])
  end

  # …one from a timer the same, queued ahead of the navigation's task. Chrome and Firefox: `M set2 old:bu ret2 P0 …`.
  it "cancels a navigation with a second src set from a task it let run first" do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load:' + U(f));
      f.src = '/child?a';
      setTimeout(() => { L.push('set2'); f.src = '/child?b'; L.push('ret2:' + U(f)); }, 0);
      setTimeout(() => L.push('P0'), 0);
    JS
    expect(log).not_to include('a:script')
    expect(log.first(5)).to eq(%w[old:beforeunload set2 old:beforeunload ret2:child?old P0])
    expect(log).to include('b:script', 'P-load:child?b')
  end

  # …and a `srcdoc` after a `src`, which wins whatever the attribute order.
  it 'cancels a src navigation with a srcdoc set' do
    log = log_of(<<~JS)
      f.src = '/child?a';
      f.srcdoc = "<script>top.L.push('sd:script')<\\/script>";
    JS
    expect(log).to include('sd:script')
    expect(log).not_to include('a:script')
  end

  # A frame removed with its navigation queued: nothing of it runs, no `load`. HTML destroys its documents with no
  # pagehide or unload, where Chrome and Firefox fire them inside `remove()` (dom-nodes.js `discardBrowsingContext`,
  # pinned by insertion-removing-steps-iframe).
  it 'drops a queued navigation with its frame removed' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load');
      f.src = '/child?a';
      L.push('ret');
      f.remove();
      L.push('removed');
      timers();
    JS
    expect(log).to eq(%w[old:beforeunload ret removed M P0 P5 P40])
  end

  # …and inserted again: a new navigable's navigation, on a task as any other. Chrome and Firefox:
  # `removed back:about:blank M P0 … a:script a:load P-load:…a`.
  it 'makes the new navigation of a frame removed and inserted again on a task' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load:' + U(f));
      f.src = '/child?a';
      const p = f.parentNode;
      f.remove();
      p.appendChild(f);
      L.push('back:' + U(f));
      timers();
    JS
    expect(log).to eq(%w[old:beforeunload back:about:blank M P0 a:script a:load P-load:child?a a:t0 P5 P40])
  end

  # …and a handler of the old document's `beforeunload` removing it stops there.
  it 'goes no further where a beforeunload handler removes the frame' do
    log = log_of(<<~JS, attrs: 'src="/uh"', pages: {'/uh' => '<script>addEventListener("beforeunload", () => { top.L.push("bu"); frameElement.remove() })</script>'})
      f.onload = () => L.push('P-load');
      f.src = '/child?a';
      L.push('ret');
      timers();
    JS
    expect(log).to eq(%w[bu ret M P0 P5 P40])
  end

  # A document's own handlers navigating it as it unloads: ignored, its unload counter above 0 (HTML "navigate"). Chrome
  # ignores them, Firefox honours them.
  %w[pagehide unload].each do |type|
    it "ignores a navigation of a frame from its document's #{type} handler" do
      log = log_of(<<~JS, attrs: 'src="/uh"', pages: {'/uh' => %(<script>addEventListener("#{type}", () => { location.href = "/child?via"; frameElement.src = "/child?via2" })</script>)})
        f.src = '/child?new';
      JS
      expect(log).to include('new:script')
      expect(log.join).not_to include('via')
    end
  end

  # A `src` set to a fragment of the document the frame is at navigates within it, at once: nothing unloaded, no `load`
  # (HTML "navigate"). Chrome and Firefox: set ret:…#x M P0 P5 P40.
  it 'navigates to a fragment of the document as the src is set' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load');
      L.push('set');
      f.src = '/child?old#x';
      L.push('ret:' + U(f));
      timers();
    JS
    expect(log).to eq(%w[set ret:child?old#x M P0 P5 P40])
  end

  # about:blank, as `src` or with it removed, is a document the navigation makes on its task like any other. Chrome and
  # Firefox: set ret:…old M P0 old:ph old:un P-load:about:blank … final:about:blank.
  it 'makes the about:blank document a removed src navigates to on the task' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load:' + U(f));
      L.push('set');
      f.removeAttribute('src');
      L.push('ret:' + U(f));
      timers();
      setTimeout(() => L.push('final:' + U(f)), 200);
    JS
    expect(log).to eq(%w[
      set old:beforeunload ret:child?old M P0
      old:pagehide old:unload
      P-load:about:blank P5 P40 final:about:blank
    ])
  end

  # A 204 stays at the document it is at, no `load`, the document asked all the same. Chrome and Firefox:
  # set old:bu ret:…old M P0 P5 P40 final:…old.
  it 'leaves the frame at its document for a response that makes none' do
    log = log_of(<<~JS, pages: {'/n204' => :no_content})
      f.onload = () => L.push('P-load:' + U(f));
      L.push('set');
      f.src = '/n204';
      L.push('ret:' + U(f));
      timers();
      setTimeout(() => L.push('final:' + U(f)), 200);
    JS
    expect(log).to eq(%w[set old:beforeunload ret:child?old M P0 P5 P40 final:child?old])
  end

  # A `javascript:` URL's task is queued at once, ahead of a timer set after it, and its string result's document is made
  # with no asking (HTML "navigate to a javascript: URL"; Chrome asks none, Firefox does).
  it "replaces the document with a javascript: URL's result unasked, on a task" do
    log = log_of(<<~JS)
      window.jsran = () => L.push('JS');
      f.src = "javascript:parent.jsran();'<script>top.L.push(1)<\\/script>'";
      setTimeout(() => L.push('P0'), 0);
    JS
    expect(log).to eq(%w[JS P0 old:pagehide old:unload 1])
  end

  # The session history: an entry as a navigation commits — one of a `srcdoc`'s too — where the frame has a document;
  # replaced where the URL is the document's own (HTML "navigate", `auto`). Chrome and Firefox: `h` up by one at the load,
  # flat across a second `srcdoc`, flat for the frame's first navigation, and the second of two `src` writes the one entry.
  it "adds a session history entry as a srcdoc's navigation commits, and replaces it with the next srcdoc" do
    log = log_of(<<~JS)
      L.push('h0=' + history.length);
      f.srcdoc = '<p>x';
      L.push('ret=' + history.length);
      setTimeout(() => { L.push('h1=' + history.length); f.srcdoc = '<p>y'; }, 100);
      setTimeout(() => L.push('h2=' + history.length), 200);
    JS
    expect(log.grep(/\Ah|ret/)).to eq(%w[h0=1 ret=1 h1=2 h2=2])
  end

  it 'adds no entry for a src set to the URL the frame is at' do
    log = log_of(<<~JS)
      L.push('h0=' + history.length);
      f.src = f.src;
      setTimeout(() => L.push('h1=' + history.length), 100);
    JS
    expect(log.grep(/\Ah/)).to eq(%w[h0=1 h1=1])
  end

  it 'adds one entry for two src sets before the first commits' do
    log = log_of(<<~JS)
      L.push('h0=' + history.length);
      f.src = '/child?a';
      f.src = '/child?b';
      setTimeout(() => L.push('h1=' + history.length), 100);
    JS
    expect(log.grep(/\Ah/)).to eq(%w[h0=1 h1=2])
  end

  it "adds no entry for a frame's first navigation" do
    log = log_of(<<~JS, attrs: '')
      L.push('h0=' + history.length);
      f.src = '/child?a';
      setTimeout(() => L.push('h1=' + history.length), 100);
    JS
    expect(log.grep(/\Ah/)).to eq(%w[h0=1 h1=1])
  end

  # A frame's own `location`, its reload, a link or a form targeting it: what the host takes, at the event loop's
  # navigation turn. Chrome and Firefox: `set [old:bu] ret:…old M P0 [P1] old:ph old:un new:script … P-load:…new new:t0 P5 P40`
  # — the commit well before P40, which ran ahead of it when the host took it only as a whole step ended. (…a link's document
  # asked later, and a form's: beforeunload_timing_spec.rb)
  {
    'its location set'  => ["f.contentWindow.location.href = '/child?new';", 'new', true],
    'a link to it'      => ["document.getElementById('ln').click();", 'viaL'],
    'a link in it'      => ["f.contentDocument.getElementById('a').click();", 'viaA'],
    'its reload'        => ['f.contentWindow.location.reload();', 'old', true],
    'a form to it'      => ["document.getElementById('fm').submit();", 'viaF=1']
  }.each do |what, (run, tag, asked_at_once)|
    it "commits #{what} behind the zero timers and before the later ones" do
      log = log_of(<<~JS)
        f.onload = () => L.push('P-load:' + U(f));
        L.push('set');
        #{run}
        L.push('ret:' + U(f));
        timers();
      JS
      asked = ['old:beforeunload']
      expect(log).to eq([
        'set', *(asked if asked_at_once), 'ret:child?old', 'M', 'P0',
        *(asked unless asked_at_once), 'old:pagehide', 'old:unload',
        "#{tag}:script", "#{tag}:load", "P-load:child?#{tag}", "#{tag}:t0", 'P5', 'P40'
      ])
    end
  end

  # …a form in it, the host's to route. Chrome and Firefox: `M old:bu P0 P1 old:ph old:un viaIF=1:script … P5 P40`.
  it 'commits a form in the frame behind the zero timers and before the later ones' do
    log = log_of(<<~JS)
      const d = f.contentDocument, form = d.createElement('form');
      form.action = '/child';
      form.innerHTML = '<input type="hidden" name="viaIF" value="1">';
      d.body.appendChild(form);
      form.submit();
      timers();
    JS
    expect(log).to eq(%w[M P0 old:beforeunload old:pagehide old:unload viaIF=1:script viaIF=1:load viaIF=1:t0 P5 P40])
  end

  # Two of them, or one and a `src`, in either order: one navigation, the later's. Chrome and Firefox: `… b:script …`.
  {
    'two locations'      => "w.location.href = '/child?a'; w.location.href = '/child?b';",
    'a location, a src'  => "w.location.href = '/child?a'; f.src = '/child?b';",
    'a src, a location'  => "f.src = '/child?a'; w.location.href = '/child?b';"
  }.each do |what, run|
    it "goes to the later of #{what}" do
      log = log_of(<<~JS)
        const w = f.contentWindow;
        #{run}
        setTimeout(() => L.push('P0'), 0);
      JS
      expect(log).not_to include('a:script')
      expect(log.first(3)).to eq(%w[old:beforeunload old:beforeunload P0])
      expect(log).to include('b:script')
    end
  end

  # The page going on to another document with a navigation of its frame begun in the same task: the frame's request is made all the
  # same, and nothing of its response (after a location Chrome 159 and Firefox 162; after a form Chrome and HTML; 2026-12-29).
  {
    'a link after a location'           => ["location.href = '/next'; ln.click()", %w[/next /child?viaL]],
    'its location after a location'     => ["location.href = '/next'; f.contentWindow.location.href = '/child?b'", %w[/next /child?b]],
    'its reload after a location'       => ["location.href = '/next'; f.contentWindow.location.reload()", %w[/next /child?old]],
    "a form's POST after a location"    => ["location.href = '/next'; fm.method = 'post'; fm.submit()", ['/next', 'POST /child']],
    'its location after a form'         => ["fm.target = ''; fm.action = '/next'; fm.submit(); f.contentWindow.location.href = '/child?b'", %w[/next?viaF=1 /child?b]]
  }.each do |what, (run, expected)|
    it "makes the request of a frame's navigation by #{what} of the page" do
      requests = []
      s = simulated_session(->(env) {
        path = env['PATH_INFO'] + (env['QUERY_STRING'].to_s.empty? ? '' : "?#{env['QUERY_STRING']}")
        requests << (env['REQUEST_METHOD'] == 'GET' ? path : "#{env['REQUEST_METHOD']} #{path}")
        body = path == '/' ? <<~HTML : 'x'
          <iframe id="f" name="fr" src="/child?old"></iframe><a id="ln" target="fr" href="/child?viaL">l</a>
          <form id="fm" target="fr" action="/child"><input type="hidden" name="viaF" value="1"></form>
        HTML
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
      })
      s.visit '/'
      s.assert_selector('iframe')
      requests.clear
      s.execute_script("setTimeout(() => { #{run} }, 10)")
      s.assert_current_path(%r{\A/next})
      expect(requests).to eq(expected)
    end
  end

  # …and a pop-up's frame, which the page doesn't take with it, goes on to its document (Chrome 159 and Firefox 162; 2026-12-29).
  it "shows what a navigation of a pop-up's frame goes to, begun as the page leaves" do
    s = simulated_session(->(env) {
      body = env['PATH_INFO'] == '/popup' ? '<iframe name="fr" src="/child"></iframe>' : 'x'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
    })
    s.visit '/'
    popup = s.window_opened_by { s.execute_script("window.w = open('/popup')") }
    s.within_window(popup) { s.assert_selector('iframe') }
    s.execute_script("setTimeout(() => { location.href = '/next'; w.fr.location.href = '/later'; }, 10)")
    s.assert_current_path('/next')
    s.within_window(popup) do
      s.assert_selector('iframe')
      expect(s.evaluate_script('frames[0].location.pathname')).to eq('/later')
    end
  end

  # A frame removed with its location set: nothing of it runs. Chrome and Firefox: `… ret … removed M P0 P5 P40`, its
  # pagehide and unload apart (above).
  it 'drops the navigation the host plans with its frame removed' do
    log = log_of(<<~JS)
      f.onload = () => L.push('P-load');
      f.contentWindow.location.href = '/child?a';
      L.push('ret');
      f.remove();
      L.push('removed');
      timers();
    JS
    expect(log).to eq(%w[old:beforeunload ret removed M P0 P5 P40])
  end

  # A document opened cancels the navigation of its frame: HTML document open steps, "stop loading". Chrome and Firefox:
  # `opened:… P0 … final:…` at the document written, none of the next, its `src`'s or its `location`'s.
  {
    'src'      => "f.src = '/child?new';",
    'location' => "f.contentWindow.location.href = '/child?new';"
  }.each do |what, run|
    it "cancels a queued navigation by its #{what} with the document opened" do
      log = log_of(<<~JS)
        const d = f.contentDocument;
        #{run}
        d.open();
        d.write('written');
        d.close();
        setTimeout(() => L.push('final:' + d.body.textContent + ':' + (f.contentDocument === d)), 200);
      JS
      expect(log).not_to include('new:script')
      expect(log.last).to eq('final:written:true')
    end
  end

  # The session history of a location: an entry as it commits, replaced by a `replace`. Chrome and Firefox: `h` up by one at
  # the end, flat for a `replace`.
  it "adds a session history entry as a location's navigation commits, none for a replace" do
    log = log_of(<<~JS)
      L.push('h0=' + history.length);
      f.contentWindow.location.href = '/child?a';
      L.push('ret=' + history.length);
      setTimeout(() => { L.push('h1=' + history.length); f.contentWindow.location.replace('/child?b'); }, 100);
      setTimeout(() => L.push('h2=' + history.length), 200);
    JS
    expect(log.grep(/\Ah|ret/)).to eq(%w[h0=1 ret=1 h1=2 h2=2])
  end

  # The driver waits for a chain of them, each `load` navigating on, however the steps fall: every one comes before a wait
  # gives up (it stopped at the first where the plan woke nothing).
  it 'keeps the driver waiting through a chain of location navigations' do
    s = session(
      '/'  => <<~HTML,
        <title>p</title><script>
          let n = 0;
          const frames_ = [];
          for (let i = 0; i < 4; i++) {
            const f = document.createElement('iframe');
            f.src = '/a?0';
            f.addEventListener('load', () => {
              if (f.dataset.go !== '1') return;
              if (++n === 16) document.title = 'done';
              if (f.contentWindow.location.search !== '?3') f.contentWindow.location.href = '/a?' + (+f.contentWindow.location.search.slice(1) + 1);
            });
            frames_.push(f);
            document.documentElement.appendChild(f);
          }
          window.go = () => { for (const f of frames_) { f.dataset.go = '1'; f.contentWindow.location.href = '/a?0'; } };
        </script>
      HTML
      '/a' => '<p>a</p>'
    )
    s.visit '/'
    s.evaluate_script('document.querySelectorAll("iframe")[3].contentDocument.URL')
    s.execute_script('go()')
    expect(s).to have_title('done', wait: 10)
  end

  # …and is not held by a frame that navigates itself on every load: its navigations paced as a network's response paces
  # them, the clock moves and the rest of the page goes on with them.
  it 'goes on past a frame navigating itself on every load' do
    s = session(
      '/'     => '<title>p</title><p id="x">x</p><iframe src="/self"></iframe><script>setTimeout(() => { document.title = "done" }, 100)</script>',
      '/self' => '<script>onload = () => location.reload()</script>'
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#x').text).to eq('x')
  end

  # The driver's own wait: a frame entered right after a navigation of it begins is at the next document, its `src` set
  # or a link followed, by a script or by the user.
  it 'enters the document a queued location navigation goes to' do
    s = session('/' => '<iframe id="f" src="/a"></iframe>', '/a' => '<p id="at">a</p>', '/b' => '<p id="at">b</p>')
    s.visit '/'
    s.within_frame('f') { expect(s.find('#at').text).to eq('a') }
    s.execute_script("frames[0].location.href = '/b'")
    s.within_frame('f') { expect(s.find('#at').text).to eq('b') }
  end

  it 'enters the document a clicked link targeting the frame goes to' do
    s = session(
      '/'  => '<a id="go" href="/b" target="fr">go</a><a id="sd" href="#" onclick="document.getElementById(\'f\').srcdoc = \'<p id=at>sd</p>\'; return false">sd</a><iframe id="f" name="fr" src="/a"></iframe>',
      '/a' => '<p id="at">a</p>',
      '/b' => '<p id="at">b</p>'
    )
    s.visit '/'
    s.click_link 'go'
    s.within_frame('f') { expect(s.find('#at').text).to eq('b') }
    s.click_link 'sd'
    s.within_frame('f') { expect(s.find('#at').text).to eq('sd') }
  end

  it 'navigates an entered frame through a link in it, the scope following it' do
    s = session('/' => '<iframe id="f" src="/a"></iframe>', '/a' => '<a href="/b">go</a>', '/b' => '<p id="at">b</p>')
    s.visit '/'
    s.within_frame('f') do
      s.click_link 'go'
      expect(s.find('#at').text).to eq('b')
    end
  end

  # Each navigation's wait its own: what ran before it was queued, and a navigation gone with its realm, count for nothing.
  # (Chrome 159 and Firefox 162 both, 2026-12-30: the timers set in a task that is no timer's, as those of one nested so deep
  # would come 4 ms later, after the navigation)
  it "counts a navigation's wait from when it is queued, past one gone with its realm" do
    log = log_of(<<~JS, pages: {'/outer' => '<iframe id="g" src="/child?g"></iframe>'})
      const o = document.createElement('iframe');
      o.src = '/outer';
      o.onload = async () => {
        const P = (ms) => new Promise((r) => setTimeout(r, ms));
        const g = o.contentDocument.getElementById('g');
        g.src = '/child?g2';
        o.remove();
        for (let i = 0; i < 60; i++) await P(1);
        await new Promise((r) => { const {port1, port2} = new MessageChannel(); port1.onmessage = r; port2.postMessage(0); });
        L.length = 0;
        L.push('set');
        f.src = '/child?new';
        for (let i = 0; i < 5; i++) setTimeout(() => L.push('Z' + i), 0);
      };
      document.body.appendChild(o);
    JS
    expect(log.first(8)).to eq(%w[set old:beforeunload Z0 Z1 Z2 Z3 Z4 old:pagehide])
  end

  # A document's opening stops the navigation under way, and one that has none to stop only: a form's planned navigation is
  # none yet, HTML "plan to navigate" queuing it with no ongoing navigation — the document open steps stop loading only "if
  # ongoing navigation is a navigation ID". Firefox goes on with the form's, Chrome cancels it.
  it "goes on with a form's planned navigation of a frame whose document is opened" do
    log = log_of(<<~JS)
      document.getElementById('fm').submit();
      const d = f.contentDocument;
      d.open();
      d.write('<title>opened</title>');
      d.close();
      setTimeout(() => L.push('final:' + U(f)), 200);
    JS
    expect(log).to include('viaF=1:script', 'final:child?viaF=1')
  end

  # …nor a reload (Firefox reloads, Chrome stays at the document opened; "reload pending" and a step on the traversal queue).
  it 'goes on with a reload of a frame whose document is opened' do
    uh = %(<title>u</title><script>top.L.push("uh"); window.go = () => { location.reload(); document.open(); document.write("<title>opened</title>"); document.close() }</script>)
    log = log_of(<<~JS, attrs: 'src="/uh"', pages: {'/uh' => uh})
      f.contentWindow.setTimeout('go()', 0);
      setTimeout(() => L.push('final:' + f.contentDocument.title), 200);
    JS
    expect(log).to eq(%w[uh final:u])
  end

  # A document a host navigation made, its `load` handler setting its container's `src`: that navigation the frame's next,
  # none of the commit's it ran in. Chrome and Firefox: `wl fromload:script fromload:load final:…fromload`.
  {'its location' => "f.contentWindow.location.href = '/wl';", 'a link' => "document.getElementById('ln').href = '/wl'; document.getElementById('ln').click();"}.each do |what, run|
    it "keeps the src a document set of its frame as it loaded, navigated to by #{what}" do
      log = log_of(<<~JS, pages: {'/wl' => "<script>onload = () => { top.L.push('wl'); frameElement.src = '/child?fromload' }</script>"})
        #{run}
        setTimeout(() => L.push('final:' + U(f)), 200);
      JS
      expect(log).to include('wl', 'fromload:script', 'fromload:load', 'final:child?fromload')
    end
  end

  # `stop()`: HTML "stop loading" its navigable, a navigation ID the ongoing one no more. Chrome and Firefox stay at `?old`.
  {
    'its src'       => "f.src = '/child?new';",
    'about:blank'   => "f.src = 'about:blank';",
    'its location'  => "f.contentWindow.location.href = '/child?new';"
  }.each do |what, run|
    it "stops the navigation by #{what} with the frame's window's stop()" do
      log = log_of(<<~JS)
        #{run}
        f.contentWindow.stop();
        setTimeout(() => L.push('final:' + U(f)), 200);
      JS
      expect(log).not_to include('new:script')
      expect(log.last).to eq('final:child?old')
    end
  end

  # …the frame's document's own, its navigation begun in it. Chrome and Firefox stay at `?old`.
  it "stops a frame's navigation of itself with its own stop()" do
    log = log_of(<<~JS)
      f.contentWindow.eval('location.href = "/child?new"; stop()');
      setTimeout(() => L.push('final:' + U(f)), 200);
    JS
    expect(log.last).to eq('final:child?old')
  end

  # …a form's, planned or begun, and a reload, as Chrome and Firefox do, where the text leaves it to inference: `old:bu` at
  # most, `final:…?old`. (A document's opening stops only a navigation ID, and there they part: above.)
  {
    "a form's, begun"   => ["document.getElementById('fm').submit(); setTimeout(() => f.contentWindow.stop(), 0);", %w[final:child?old]],
    "a form's, planned" => ["document.getElementById('fm').submit(); f.contentWindow.stop();", %w[final:child?old]],
    'a reload'          => ['f.contentWindow.location.reload(); f.contentWindow.stop();', %w[old:beforeunload final:child?old]]
  }.each do |what, (run, expected)|
    it "stops #{what} with the frame's window's stop()" do
      log = log_of(<<~JS)
        #{run}
        setTimeout(() => L.push('final:' + U(f)), 200);
      JS
      expect(log).to eq(expected)
    end
  end

  # …a form the frame's own document submitted: `final:…?old`.
  it "stops a form of the frame's document with its stop()" do
    log = log_of(<<~JS)
      const d = f.contentDocument;
      d.body.innerHTML = '<form action="/child"><input name="b" value="1"></form>';
      d.forms[0].submit();
      f.contentWindow.stop();
      setTimeout(() => L.push('final:' + U(f)), 200);
    JS
    expect(log).to eq(%w[final:child?old])
  end

  # …a frame's by its parent's: "any instances of the fetch algorithm in the context of document", a parent's `src` request's
  # client the parent — and Chrome and Firefox stop them all, its `location`'s, its own script's, a reload, a form, and a
  # frame not built yet, which stays at its initial about:blank.
  {
    'a src'              => "f.src = '/child?new';",
    'a location'         => "f.contentWindow.location.href = '/child?new';",
    "the frame's own"    => "f.contentWindow.eval('location.href = \"/child?new\"');",
    'a reload'           => 'f.contentWindow.location.reload();',
    'a form'             => "document.getElementById('fm').submit();"
  }.each do |what, run|
    it "stops #{what} of a frame with its parent's stop()" do
      log = log_of(<<~JS)
        #{run}
        window.stop();
        setTimeout(() => L.push('final:' + U(f)), 200);
      JS
      expect(log.last).to eq('final:child?old')
      expect(log).not_to include('new:script', 'old:script', 'viaF=1:script')
    end
  end

  it "leaves a frame just inserted at its initial about:blank with its parent's stop()" do
    log = log_of(<<~JS)
      const g = document.createElement('iframe');
      g.src = '/child?new';
      document.body.appendChild(g);
      window.stop();
      setTimeout(() => L.push('g:' + g.contentWindow.location.href), 100);
    JS
    expect(log).to eq(%w[g:about:blank])
  end

  it "stops a frame's frame's navigation with the page's stop()" do
    log = log_of(<<~'JS')
      f.srcdoc = '<iframe id="g" src="/child?g0"></iframe>';
      setTimeout(() => {
        L.length = 0;
        const g = f.contentDocument.getElementById('g');
        g.src = '/child?g1';
        window.stop();
        setTimeout(() => L.push('g:' + g.contentDocument.URL.replace(/^.*\//, '')), 100);
      }, 100);
    JS
    expect(log).not_to include('g1:script')
    expect(log.last).to eq('g:child?g0')
  end

  # A reload a document's opening does not stop goes to the URL `reload()` found: HTML appends its traversal steps then, and
  # the entry they apply to is still the old one, whatever the document's URL becomes. Firefox: `final:?old`; Chrome stays at the
  # document opened. It recursed into the page at the URL `open()` adopted.
  it 'reloads the URL reload() found, not one the opening adopted' do
    log = log_of(<<~JS)
      const w = f.contentWindow;
      w.location.reload();
      w.document.open();
      w.document.write('<title>opened</title>');
      w.document.close();
      setTimeout(() => L.push('final:' + w.location.search), 200);
    JS
    expect(log).to eq(%w[old:beforeunload old:script old:load old:t0 final:?old])
  end

  # …at the top level, Chrome and Firefox alike stop it.
  it "stays at the document the page's reload is followed by opening" do
    n = 0
    s = simulated_session(->(_env) {
      n += 1
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><title>p</title><script>onload = () => setTimeout(() => { location.reload(); document.open(); document.write("<title>opened</title>"); document.close() }, 0)</script>']]
    })
    s.visit '/'
    expect(s).to have_title('opened', wait: 5)
    expect(n).to eq(1)
  end

  # `stop()` of a page: its `reload()` (Chrome and Firefox: `n1 stayed`), a form.
  ['location.reload()', 'document.forms[0].submit()'].each do |run|
    it "stops the page's #{run}" do
      n = 0
      s = simulated_session(->(_env) {
        n += 1
        [200, {'content-type' => 'text/html'}, [%(<!DOCTYPE html><meta charset="utf-8"><title>p</title><form action="/f"></form><script>onload = () => setTimeout(() => { #{run}; stop(); setTimeout(() => { document.title = "stayed" }, 100) }, 0)</script>)]]
      })
      s.visit '/'
      expect(s).to have_title('stayed', wait: 5)
      expect(n).to eq(1)
    end
  end

  # …a top-level document's location navigation. Chrome and Firefox stay.
  it "stops the page's location navigation" do
    s = session('/' => '<title>p</title><script>onload = () => setTimeout(() => { location.href = "/other"; stop(); setTimeout(() => { document.title = "stayed" }, 100) }, 0)</script>', '/other' => '<title>other</title>')
    s.visit '/'
    expect(s).to have_title('stayed', wait: 5)
  end

  # HTML "abort a document": its fetches cancelled. An XHR's `abort` and `loadend` come on a task, DONE with a status of 0; a
  # `fetch()` rejects with a TypeError. Chrome and Firefox: `ret:1 x-abort:4:0 x-loadend:4:0`, `ret f-rej:TypeError`.
  xhr_log = "const x = new w.XMLHttpRequest(); x.open('GET', '/child?x'); for (const t of ['abort', 'load', 'loadend']) x.addEventListener(t, () => L.push('x-' + t + ':' + x.readyState + ':' + x.status)); x.send();"
  ['f.contentWindow.stop()', 'window.stop()'].each do |stop|
    it "aborts the frame's XHR and fetch() with #{stop}" do
      log = log_of(<<~JS)
        const w = f.contentWindow;
        #{xhr_log}
        w.fetch('/child?y').then(() => L.push('f-ok'), (e) => L.push('f-rej:' + e.name));
        #{stop};
        L.push('ret:' + x.readyState);
      JS
      expect(log).to include('ret:1', 'x-abort:4:0', 'x-loadend:4:0', 'f-rej:TypeError')
      expect(log.join(' ')).not_to include('x-load:')
    end
  end

  # …and by the document's opening where a navigation was under way, and only then: `abort.sub`. Chrome: `x-abort:4:0`.
  it 'aborts the XHR of a document opened with a navigation under way, and only then' do
    log = log_of(<<~JS)
      const w = f.contentWindow;
      #{xhr_log}
      w.location.href = '/child?new';
      w.document.open();
      w.document.close();
    JS
    expect(log).to include('x-abort:4:0')
    log = log_of(<<~JS)
      const w = f.contentWindow;
      #{xhr_log}
      w.document.open();
      w.document.close();
    JS
    expect(log).to include('x-load:4:200')
  end

  # …and its parser's: HTML "abort a parser": what is left of its input thrown away, its readiness `interactive` and `complete`,
  # no `load`, its own or its container's. Chrome and Firefox: `a b` (Chrome `a:loading rs:complete b:complete`, Firefox with
  # `rs:interactive` first, and a DOMContentLoaded: the text has none).
  it 'aborts the parser of a document whose script stops it' do
    log = log_of(<<~'JS')
      f.onload = () => L.push('P-load');
      f.srcdoc = '<script>document.addEventListener("readystatechange", () => top.L.push(document.readyState)); addEventListener("DOMContentLoaded", () => top.L.push("dcl")); top.L.push("a"); stop(); top.L.push("b:" + document.readyState);<\/script><p>a</p><script>top.L.push("c")<\/script>';
    JS
    expect(log.drop_while {|e| e != 'a' }).to eq(%w[a interactive complete b:complete])
  end

  def page_log(body)
    s = session('/' => <<~HTML, '/d.js' => "L.push('defer-ran')", '/a.js' => "L.push('async-ran')")
      <title>x</title><pre id="out"></pre><script>
        const L = window.L = [];
        function done() {
          let o = document.getElementById('out');
          if (!o) { o = document.createElement('pre'); o.id = 'out'; document.documentElement.append(o); }
          o.textContent = L.join(' ');
          document.title = 'done';
        }
        setTimeout(done, 300);
      </script>#{body}
    HTML
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    s.find('#out', visible: :all).text(:all).split(' ')
  end

  # …the page's, which a poll of its readiness sees `complete`: Chrome and Firefox `t:complete:false`.
  it "aborts the page's parser with its stop()" do
    log = page_log(<<~HTML)
      <script>
        stop();
        L.push('b:' + document.readyState);
        setTimeout(() => L.push('t:' + document.readyState + ':' + !!document.getElementById('after')), 100);
        addEventListener('load', () => L.push('load'));
      </script><h1 id="after">after</h1><script>L.push('script-after')</script>
    HTML
    expect(log).to eq(%w[b:complete t:complete:false])
  end

  # HTML's document open and write steps return where the active parser was aborted. Chrome and Firefox: `openret:true`, the
  # document kept; `write:false later:false:true`.
  it 'refuses a document whose parser was aborted to open() and write()' do
    log = page_log(<<~HTML)
      <script>
        stop();
        document.write('<h2 id="w">w</h2>');
        L.push('write:' + !!document.getElementById('w'));
        setTimeout(() => {
          const r = document.open();
          document.write('<h3 id="z">z</h3>');
          L.push('later:' + (r === document) + ':' + !!document.getElementById('z') + ':' + !!document.getElementById('out'));
        }, 50);
      </script>
    HTML
    expect(log).to eq(%w[write:false later:true:false:true])
  end

  # Its `defer` and `async` scripts cancelled: Chrome and Firefox run neither (Firefox fires DOMContentLoaded: the text has none).
  it "runs no defer or async script of a document stopped as it parses" do
    log = page_log(<<~HTML)
      <script defer src="/d.js"></script><script async src="/a.js"></script>
      <script>addEventListener('DOMContentLoaded', () => L.push('dcl')); addEventListener('load', () => L.push('load')); stop(); L.push('stopped')</script>
    HTML
    expect(log).to eq(%w[stopped])
  end

  # A `stop()` in a DOMContentLoaded handler aborts what "the end" has left: Chrome and Firefox `stopped:complete ierr`, no
  # `load`. The image's fetch, begun in that task, goes on (`imageFetchesStop`), to its `error`: its response is no image.
  it 'stops the load of a document from its DOMContentLoaded handler, an image of that task going on' do
    log = page_log(<<~HTML)
      <script>
        addEventListener('load', () => L.push('load'));
        addEventListener('DOMContentLoaded', () => {
          const i = new Image();
          i.src = '/d.js';
          i.onerror = () => L.push('ierr');
          i.onload = () => L.push('iload');
          document.body.append(i);
          stop();
          L.push('stopped:' + document.readyState);
        });
      </script>
    HTML
    expect(log).to eq(%w[stopped:complete ierr])
  end

  # An image of the task of the frame's `stop()` goes on, to its `error`: its response is no image. Chrome and Firefox: `c:false
  # ie c2:true`.
  it "leaves an image of the task of the frame's stop() to go on" do
    log = log_of(<<~JS)
      const d = f.contentDocument, i = d.createElement('img');
      i.onload = () => L.push('il');
      i.onerror = () => { L.push('ie'); L.push('c2:' + i.complete); };
      i.src = '/child?img';
      d.body.append(i);
      f.contentWindow.stop();
      L.push('c:' + i.complete);
    JS
    expect(log).to eq(%w[c:false ie c2:true])
  end

  # A navigation planned as a document parses aborts its parser, for good where it makes no document: Chrome and Firefox `c
  # Pload rs:complete:false`, the parse going no further.
  it "leaves a frame's document whose location is a 204 aborted at its script" do
    log = log_of(<<~'JS', attrs: '', pages: {'/a204' => '<script>top.L.push("c"); location.href = "/n204"</script><script>top.L.push("c-after")</script><p id="rest">rest</p>', '/n204' => :no_content})
      f.src = '/a204';
      setTimeout(() => L.push('rs:' + f.contentDocument.readyState + ':' + !!f.contentDocument.getElementById('rest')), 200);
    JS
    expect(log).to eq(%w[c rs:complete:false])
  end

  # A `javascript:` URL's navigation ends none under way: its script runs, and the navigation goes on — Chrome 159 and Firefox
  # 162 both, over HTML "navigate", which sets the ongoing navigation before it branches on the scheme (whatwg/html#2590).
  # A script that returns a string makes the document, and ends it.
  {
    'a src, a src'           => "f.src = '/child?b'; f.src = 'javascript:void(top.L.push(\"JS\"))';",
    'a src, a location'      => "f.src = '/child?b'; f.contentWindow.location.href = 'javascript:void(top.L.push(\"JS\"))';",
    'a location, a src'      => "f.contentWindow.location.href = '/child?b'; f.src = 'javascript:void(top.L.push(\"JS\"))';"
  }.each do |what, run|
    it "goes on with a navigation past a javascript: URL's: #{what}" do
      log = log_of(<<~JS)
        #{run}
        setTimeout(() => L.push('final:' + U(f)), 200);
      JS
      expect(log).to include('JS', 'b:script', 'final:child?b')
    end
  end

  it "ends a javascript: URL's not yet run with a navigation begun after it, and runs each of two" do
    log = log_of(<<~JS)
      f.src = 'javascript:void(top.L.push("JS1"))';
      f.src = 'javascript:void(top.L.push("JS2"))';
      setTimeout(() => {
        f.src = 'javascript:void(top.L.push("JS3"))';
        f.src = '/child?b';
      }, 50);
      setTimeout(() => L.push('final:' + U(f)), 300);
    JS
    expect(log).to include('JS1', 'JS2', 'final:child?b')
    expect(log).not_to include('JS3')
  end

  # A traversal cancels a navigation queued with it, in either order: HTML "apply the history step" sets the ongoing navigation
  # to "traversal". Chrome and Firefox: `h+4 s1:?a3:h+4 s2:?a2:h+4 s3:?a:h+4 s4:?old:h+4`.
  it 'goes back past a navigation queued with the traversal, in either order' do
    s = session(
      '/child' => child_log,
      '/'      => <<~HTML
        <title>page</title><iframe id="f" src="/child?old"></iframe><pre id="out"></pre><script>
          window.L = [];
          const f = document.getElementById('f');
          const P = (ms) => new Promise((r) => setTimeout(r, ms));
          const q = () => f.contentWindow.location.search;
          onload = async () => {
            await P(50);
            const h0 = history.length;
            const R = [];
            for (const a of ['a', 'a2', 'a3', 'a4']) { f.src = '/child?' + a; await P(80); }
            f.src = '/child?b'; history.back(); await P(200);
            R.push('s1:' + q() + ':h+' + (history.length - h0));
            f.contentWindow.location.href = '/child?c'; history.back(); await P(200);
            R.push('s2:' + q() + ':h+' + (history.length - h0));
            history.back(); f.src = '/child?d'; await P(200);
            R.push('s3:' + q() + ':h+' + (history.length - h0));
            history.back(); f.contentWindow.location.href = '/child?e'; await P(200);
            R.push('s4:' + q() + ':h+' + (history.length - h0));
            document.getElementById('out').textContent = R.join(' ');
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 20)
    expect(s.find('#out', visible: :all).text(:all)).to eq('s1:?a3:h+4 s2:?a2:h+4 s3:?a:h+4 s4:?old:h+4')
  end

  # A data: URL's and a srcdoc's entries are traversed to, both ways, as `history.length` says they are there: the first holds
  # its bytes, the second's markup the entry keeps. Chrome and Firefox land on each (Chrome's srcdoc document with the
  # attribute gone an empty one: HTML's document state keeps its resource).
  {
    "f.srcdoc = '<title>sd</title>'; await P(100); f.removeAttribute('srcdoc');" => 'about:srcdoc:sd,child?old,about:srcdoc:sd,child?c',
    "f.src = 'data:text/html,<title>d</title>'; await P(100);"                  => 'opaque,child?old,opaque,child?c'
  }.each do |first, trail|
    it "traverses to the entry of #{first[/srcdoc|data/]}, both ways" do
      s = session(
        '/child' => child_log,
        '/'      => <<~HTML
          <title>page</title><iframe id="f" src="/child?old"></iframe><pre id="out"></pre><script>
            window.L = [];
            const f = document.getElementById('f');
            const P = (ms) => new Promise((r) => setTimeout(r, ms));
            const at = () => { const d = f.contentDocument; return d ? String(d.URL).replace(/^.*\\//, '') + (d.URL.startsWith('about') ? ':' + d.title : '') : 'opaque'; };
            onload = async () => {
              await P(50);
              #{first}
              f.src = '/child?c'; await P(100);
              const R = [];
              history.back(); await P(100); R.push(at());
              history.back(); await P(100); R.push(at());
              history.forward(); await P(100); R.push(at());
              history.forward(); await P(100); R.push(at());
              document.getElementById('out').textContent = R.join(',');
              document.title = 'done';
            };
          </script>
        HTML
      )
      s.visit '/'
      expect(s).to have_title('done', wait: 20)
      expect(s.find('#out', visible: :all).text(:all)).to eq(trail)
    end
  end

  # A reload at a traversed srcdoc entry loads its markup again, not the `src` attribute. Chrome `reload:about:srcdoc`; its
  # document empty with the attribute gone, as above.
  it 'reloads a traversed srcdoc entry from its markup' do
    s = session(
      '/child' => child_log,
      '/'      => <<~HTML
        <title>page</title><iframe id="f" src="/child?a"></iframe><pre id="out"></pre><script>
          window.L = [];
          const f = document.getElementById('f');
          const P = (ms) => new Promise((r) => setTimeout(r, ms));
          const at = () => f.contentWindow.location.href.replace(/^.*\\//, '') + ':' + f.contentDocument.title;
          onload = async () => {
            await P(50);
            f.removeAttribute('src');
            f.srcdoc = '<title>SD</title>';
            await P(100);
            f.removeAttribute('srcdoc');
            f.src = '/child?b';
            await P(100);
            history.back();
            await P(100);
            const back = at();
            f.contentWindow.location.reload();
            await P(100);
            document.getElementById('out').textContent = back + ' ' + at();
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('about:srcdoc:SD about:srcdoc:SD')
  end

  # …and one at a fragment of about:srcdoc too — a URL that still matches about:srcdoc (HTML: its fragment ignored) —
  # its markup again, at that fragment, an iframe srcdoc document that no missing doctype puts in quirks mode (Chrome
  # 157: `about:srcdoc#z CSS1Compat SD`).
  it 'reloads a srcdoc document at a fragment from its markup, as an iframe srcdoc document' do
    s = session(
      '/' => <<~HTML
        <title>page</title><iframe id="f" srcdoc="<p>SD"></iframe><pre id="out"></pre><script>
          const f = document.getElementById('f');
          let loads = 0;
          f.onload = () => {
            const w = f.contentWindow;
            if (loads++ === 0) {
              w.location.hash = 'z';
              w.location.reload();
              return;
            }
            document.getElementById('out').textContent = [w.location.href, w.document.compatMode, w.document.body.textContent].join(' ');
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('about:srcdoc#z CSS1Compat SD')
  end

  # …an empty fragment kept as one: `about:srcdoc#` (Chrome 157: `about:srcdoc# about:srcdoc# CSS1Compat`)
  it 'reloads a srcdoc document at an empty fragment, keeping the #' do
    s = session(
      '/' => <<~HTML
        <title>page</title><iframe id="f" srcdoc="<p>SD"></iframe><pre id="out"></pre><script>
          const f = document.getElementById('f');
          let loads = 0, mid;
          f.onload = () => {
            const w = f.contentWindow;
            if (loads++ === 0) {
              w.location.hash = 'x';
              w.location.hash = '';
              mid = w.location.href;
              w.location.reload();
              return;
            }
            document.getElementById('out').textContent = [mid, w.location.href, w.document.compatMode].join(' ');
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('about:srcdoc# about:srcdoc# CSS1Compat')
  end

  # …and one the page's own `javascript:` URL, begun after it, lets go on: no navigation of the frame's (HTML "apply the
  # history step" sets the ongoing navigation of the navigables whose documents it changes alone).
  it "goes back in a frame past a javascript: URL the page began after the traversal" do
    s = session(
      '/child' => child_log,
      '/'      => <<~HTML
        <title>page</title><iframe id="f" src="/child?old"></iframe><pre id="out"></pre><script>
          window.L = [];
          const f = document.getElementById('f');
          const P = (ms) => new Promise((r) => setTimeout(r, ms));
          onload = async () => {
            await P(50);
            f.src = '/child?a'; await P(100);
            history.back(); setTimeout(() => { location.href = 'javascript:void 0'; }, 0); await P(200);
            document.getElementById('out').textContent = f.contentWindow.location.search;
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('?old')
  end

  # …and a fragment of a srcdoc entry its traversal keeps. Chrome: `b1:about:srcdoc#h`, `b2:about:srcdoc`.
  it "keeps the fragment of a srcdoc entry on a traversal to it" do
    s = session(
      '/child' => child_log,
      '/'      => <<~HTML
        <title>page</title><iframe id="f" src="/child?a"></iframe><pre id="out"></pre><script>
          window.L = [];
          const f = document.getElementById('f');
          const P = (ms) => new Promise((r) => setTimeout(r, ms));
          const at = () => f.contentWindow.location.href.replace(/^.*\\//, '');
          onload = async () => {
            await P(50);
            f.removeAttribute('src');
            f.srcdoc = '<title>SD</title>';
            await P(100);
            f.contentWindow.location.hash = '#h';
            await P(50);
            f.removeAttribute('srcdoc');
            f.src = '/child?z';
            await P(100);
            const R = [];
            history.back(); await P(100); R.push(at());
            history.back(); await P(100); R.push(at());
            document.getElementById('out').textContent = R.join(' ');
            document.title = 'done';
          };
        </script>
      HTML
    )
    s.visit '/'
    expect(s).to have_title('done', wait: 10)
    expect(s.find('#out', visible: :all).text(:all)).to eq('about:srcdoc#h about:srcdoc')
  end

  # An entered frame goes back to a data: entry, by the driver's `go_back` and by the page's `history.back()`, the scope
  # following it: it reached the network with a data: URL, which raised.
  ['go_back', 'execute_script'].each do |how|
    it "traverses an entered frame to a data: entry by #{how}" do
      s = session('/' => '<iframe id="f" src="/x?0"></iframe>', '/x' => '<h1>X</h1>')
      s.visit '/'
      s.evaluate_script('frames[0].document.title')
      s.execute_script(%(document.getElementById('f').src = 'data:text/html,<h1>DATA</h1>'))
      s.within_frame('f') { expect(s.find('h1').text).to eq('DATA') }
      s.execute_script("document.getElementById('f').src = '/x?2'")
      s.within_frame('f') do
        expect(s.find('h1').text).to eq('X')
        how == 'go_back' ? s.go_back : s.execute_script('history.back()')
        expect(s).to have_css('h1', text: 'DATA')
      end
    end
  end

  # What a frame's aborted requests would deliver is cancelled as `stop()` runs, its abort queued in turn: the tasks already
  # queued keep their order. Chrome `Ft0-before Pt0-before Fx:0 Ft0-after Pt0-after`.
  it "keeps the order of a frame's tasks across its parent's stop()" do
    log = log_of(<<~JS)
      const w = f.contentWindow;
      w.setTimeout(() => L.push('Ft0-before'), 0);
      setTimeout(() => L.push('Pt0-before'), 0);
      const x = new w.XMLHttpRequest();
      x.open('GET', '/child?1');
      x.onloadend = () => L.push('Fx:' + x.status);
      x.send();
      window.stop();
      w.setTimeout(() => L.push('Ft0-after'), 0);
      setTimeout(() => L.push('Pt0-after'), 0);
    JS
    expect(log).to eq(%w[Ft0-before Pt0-before Fx:0 Ft0-after Pt0-after])
  end

  it 'traverses an entered frame to a srcdoc entry, the scope following it' do
    s = session('/' => '<iframe id="f" srcdoc="<p id=at>first</p>"></iframe>', '/b' => '<p id="at">b</p>')
    s.visit '/'
    s.within_frame('f') { expect(s.find('#at').text).to eq('first') }
    s.execute_script("const f = document.getElementById('f'); f.removeAttribute('srcdoc'); f.src = '/b'")
    s.within_frame('f') do
      expect(s.find('#at').text).to eq('b')
      s.execute_script('history.back()')
      expect(s).to have_css('#at', text: 'first')
    end
  end

  # The driver's own wait: a frame entered right after its `src` is set is at the next document.
  it 'enters the document a queued src navigation goes to' do
    s = session('/' => '<iframe id="f" src="/a"></iframe>', '/a' => '<p id="at">a</p>', '/b' => '<p id="at">b</p>')
    s.visit '/'
    s.within_frame('f') { expect(s.find('#at').text).to eq('a') }
    s.execute_script("document.getElementById('f').src = '/b'")
    s.within_frame('f') { expect(s.find('#at').text).to eq('b') }
  end

  # The load a frame's load lets go: HTML queues it as a task once nothing delays it, and leaves the event loop the choice
  # among its task sources; Chrome 158 and Firefox 159 fire it in the task of the frame's load, so what a handler of that
  # load, or of its container's, queued comes after it (rvw `N01`, `N03`, `N05`, 2026-12-09). A task here, in the place
  # kept as the frame's load began to fire (timers.rs `Timers::load_place`).
  describe "the load a frame's load lets go" do
    def loaded_log(page, frame)
      s = session('/' => "<script>const L = window.L = [];</script>#{page}", '/f' => frame)
      s.visit '/'
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      s.evaluate_script('L.join(" ")')
    end

    it "fires before a zero timer the frame's own load handler set" do
      log = loaded_log(<<~HTML, %q(<script>onload = () => { setTimeout(() => top.L.push('f-t0'), 0); };</script>))
        <iframe id="f" src="/f"></iframe><script>onload = () => L.push('top-load');</script>
      HTML
      expect(log).to eq('top-load f-t0')
    end

    it "fires before the zero timers a handler of the container's load set, the page's and the frame's" do
      log = loaded_log(<<~HTML, 'f')
        <iframe id="f" src="/f"></iframe><script>
          const f = document.getElementById('f');
          f.onload = () => { setTimeout(() => L.push('top-t0'), 0); f.contentWindow.setTimeout(() => L.push('f-t0'), 0); };
          onload = () => L.push('top-load');
        </script>
      HTML
      expect(log).to eq('top-load top-t0 f-t0')
    end

    it "fires before a message the frame's load handler posted the page" do
      log = loaded_log(<<~HTML, %q(<script>onload = () => { top.postMessage('x', '*'); };</script>))
        <script>onmessage = () => L.push('pm'); onload = () => L.push('top-load');</script><iframe id="f" src="/f"></iframe>
      HTML
      expect(log).to eq('top-load pm')
    end

    # (…the whole chain's: each load in it keeps the first's place for the next — rvw `Q02`, both browsers)
    it "fires after a frame's frame's, each before the zero timers their handlers set" do
      s = session(
        '/'   => <<~HTML,
          <script>const L = window.L = [];</script><iframe id="f" src="/n1"></iframe><script>
            document.getElementById('f').onload = () => { L.push('top:f-load'); setTimeout(() => L.push('t0-top:f'), 0); };
            onload = () => L.push('top-load');
          </script>
        HTML
        '/n1' => <<~HTML,
          <iframe id="g" src="/n2"></iframe><script>
            document.getElementById('g').onload = () => { top.L.push('n1:g-load'); setTimeout(() => top.L.push('t0-n1:g'), 0); };
            onload = () => { top.L.push('n1-load'); setTimeout(() => top.L.push('t0-n1'), 0); };
          </script>
        HTML
        '/n2' => %q(<script>onload = () => { top.L.push('n2-load'); setTimeout(() => top.L.push('t0-n2'), 0); };</script>)
      )
      s.visit '/'
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(s.evaluate_script('L.join(" ")')).to eq('n2-load n1:g-load n1-load top:f-load top-load t0-n2 t0-n1:g t0-n1 t0-top:f')
    end

    # A frame's document opened, written and closed as its page parsed: "the end"'s tasks queued for it before the
    # page's own, its load before the page's whatever timer the page set meanwhile — the tasks ahead of their documents'
    # others run in the order they were queued (timers.rs `agent_first_by`). Chrome 158 `f-load top-load t0`, Firefox 159
    # `t0 f-load top-load` (rvw `T04`, `Q10`): never the page's load first.
    it "fires after the load of a frame's document opened and closed as the page parsed, a timer pending" do
      log = loaded_log(<<~HTML, 'f')
        <iframe id="f"></iframe><script>
          const f = document.getElementById('f'), d = f.contentDocument;
          f.onload = () => L.push('f-load');
          d.open(); d.write('x'); setTimeout(() => L.push('t0'), 0); d.close();
          onload = () => L.push('top-load');
        </script>
      HTML
      expect(log).to eq('f-load top-load t0')
    end

    it 'comes after a zero timer the page set before the frame loaded' do
      log = loaded_log(<<~HTML, 'f')
        <script>
          document.addEventListener('DOMContentLoaded', () => setTimeout(() => L.push('dcl-t0'), 0));
          onload = () => L.push('top-load');
        </script><iframe id="f" src="/f"></iframe>
      HTML
      expect(log).to eq('dcl-t0 top-load')
    end
  end

  # `stop()` against a server that takes its time: a `/slow/<ms>/<name>` answers after that long, the event loop going on
  # meanwhile as the virtual clock moves (the app's `sleep`). Each page as Chrome 157 and Firefox 159 ran it (rvfn `k*_`,
  # `h_*`, `m_*`, `z3_*`, 2026-11-06). They fire a parent's `load` inside the `stop()` that ended what delayed it, and read
  # `complete` there (Chrome 159 and Firefox 162 still), where HTML "the end" queues a task for it ("Queue a global task on the
  # DOM manipulation task source").
  describe 'stop() as a server takes its time' do
    SLOW_TYPES = {'js' => 'text/javascript', 'css' => 'text/css', 'png' => 'image/png', 'html' => 'text/html'}.freeze
    REAL_PNG   = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=='.unpack1('m').freeze

    def slow_session(pages)
      simulated_session(->(env) {
        path = env['PATH_INFO']
        if (m = path.match(%r{\A/slow/(\d+)/(.*)\z}))
          sleep(m[1].to_i / 1000.0)
          type = m[2].split('.').last
          body = {
            'js'   => "(window.L || top.L).push('#{m[2]}-ran')",
            'html' => "<!DOCTYPE html><title>sf</title><script>top.L.push('sf-script'); onload = () => top.L.push('sf-load')</script>",
            'css'  => 'p { color: red }',
            'png'  => m[2].start_with?('real') ? REAL_PNG : 'x'
          }.fetch(type, 'x')
          next [200, {'content-type' => SLOW_TYPES.fetch(type, 'text/plain')}, [body]]
        end
        next [204, {}, []] if path == '/nothing'

        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{pages.fetch(path)}"]]
      })
    end

    PAGE_LOG = <<~HTML
      <title>x</title><pre id="out"></pre><script>
        const L = window.L = [];
        const logged = () => { const o = document.getElementById('out') || document.documentElement.appendChild(document.createElement('pre')); o.id = 'out'; o.textContent = L.join(' '); document.title = 'done'; };
        addEventListener('DOMContentLoaded', () => L.push('dcl'));
        addEventListener('load', () => L.push('load'));
      </script>
    HTML

    # What a page logs by `at` ms, its readiness at the end.
    def page_log(body, at: 400, pages: {})
      s = slow_session(pages.merge('/' => <<~HTML))
        #{PAGE_LOG}<script>setTimeout(() => { L.push('rs:' + document.readyState); logged(); }, #{at});</script>#{body}
      HTML
      s.visit '/'
      expect(s).to have_title('done', wait: 15)
      s.find('#out', visible: :all).text(:all)
    end

    # A page of one frame `f` at `/c`, what comes of it by then.
    def frame_log(child, at: 700, parent: '')
      page_log(<<~HTML, at: at, pages: {'/c' => child})
        <iframe id="f" src="/c"></iframe><script>
          f = document.getElementById('f');
          f.onload = () => L.push('Fload');
          #{parent}
        </script>
      HTML
    end

    CHILD_LOAD = "<title>c</title><script>addEventListener('load', () => top.L.push('cload'))</script>"
    CHILD_STOP = "<script>setTimeout(() => { stop(); top.L.push('cstop:' + document.readyState); }, 0)</script>"

    # HTML "abort a document": an aborted document's load never fires, and so delays its parent's no more.
    it "fires its parent's load after a frame's stop() cancels its image" do
      log = frame_log("#{CHILD_LOAD}<img src=\"/slow/60/i.png\">#{CHILD_STOP}")
      expect(log).to eq('dcl load cstop:complete rs:complete')
    end

    it "fires its parent's load with another frame's in it fired before" do
      log = page_log(<<~HTML, at: 700, pages: {'/c' => "#{CHILD_LOAD}<img src=\"/slow/200/i.png\">#{CHILD_STOP}", '/g' => '<title>g</title>'})
        <iframe id="f" src="/c"></iframe><iframe id="g" src="/g"></iframe><script>
          document.getElementById('g').onload = () => L.push('Gload');
        </script>
      HTML
      expect(log).to eq('dcl Gload load cstop:complete rs:complete').or eq('dcl cstop:complete Gload load rs:complete')
    end

    it "fires the page's load after its own stop() ends what only its frame delayed" do
      log = frame_log(
        "#{CHILD_LOAD}<img src=\"/slow/300/i.png\"><script>setTimeout(() => { stop(); top.L.push('cstop:' + document.readyState); }, 50)</script>",
        parent: "setTimeout(() => { stop(); L.push('stopped'); }, 30);"
      )
      expect(log).to eq('dcl load stopped cstop:complete rs:complete')
    end

    # (…a frame's document whose own load went on fires it, and its container's, on the way)
    it "fires the loads a stop() of a frame's lets go, from the innermost out, before it returns" do
      log = page_log(<<~HTML, at: 700, pages: {'/c' => "#{CHILD_LOAD}<iframe src=\"/i\"></iframe>", '/i' => '<img src="/slow/500/i.png">'})
        <iframe id="f" src="/c" onload="L.push('Fload')"></iframe><script>
          setTimeout(() => { f.contentWindow.stop(); L.push('stopped:' + document.readyState); }, 100);
        </script>
      HTML
      expect(log).to eq('dcl cload Fload load stopped:complete rs:complete')
    end

    it "fires the loads a page's own stop() lets go, from the innermost out, before it returns" do
      log = page_log(<<~HTML, at: 700, pages: {'/c' => "#{CHILD_LOAD}<iframe src=\"/i\"></iframe>", '/i' => '<img src="/slow/500/i.png">'})
        <iframe id="f" src="/c" onload="L.push('Fload')"></iframe><script>
          setTimeout(() => { stop(); L.push('stopped:' + document.readyState); }, 100);
        </script>
      HTML
      expect(log).to eq('dcl cload Fload load stopped:complete rs:complete')
    end

    it "fires no load of a page with an image of its own after its stop(), a frame in it or not" do
      log = page_log(<<~HTML, pages: {'/g' => '<title>g</title>'})
        <iframe src="/g"></iframe><img src="/slow/300/i.png"><script>addEventListener('DOMContentLoaded', () => { stop(); L.push('stopped'); });</script>
      HTML
      expect(log).to eq('dcl stopped rs:complete')
    end

    it "fires no load of a page aborted with its load waiting on a frame's server" do
      log = page_log(<<~HTML)
        <iframe src="/slow/100/f.html"></iframe><img src="/slow/300/i.png"><script>setTimeout(() => { stop(); L.push('stopped'); }, 20)</script>
      HTML
      expect(log).to eq('dcl stopped rs:complete')
    end

    # HTML "abort a parser": "Throw away any pending content in the input stream, and discard any future content".
    {
      "a custom element's constructor" => [
        "<script>customElements.define('x-s', class extends HTMLElement { constructor() { super(); stop(); L.push('ce'); } })</script><x-s></x-s>",
        'ce'
      ],
      "a frame's load fired as it is inserted" => ["<iframe onload=\"stop(); L.push('ifrl')\"></iframe>", 'ifrl'],
      'a script a `document.write` wrote' => [
        %(<script>document.write('<script>stop(); document.write("<script>L.push(1)<\\\\/script>"); L.push("w2")<\\/script><script>L.push("dw-after")<\\/script>')</script>),
        'w2'
      ]
    }.each do |what, (markup, logged)|
      it "goes no further than #{what} that stopped the parser" do
        log = page_log("#{markup}<p id=\"after\">after</p><script>L.push('after-script')</script>")
        expect(log).to eq("#{logged} rs:complete")
      end
    end

    # HTML "abort a document": "Cancel any instances of the fetch algorithm… discarding any tasks queued for them".
    {
      'a deferred script' => ['<script defer src="/slow/120/s.js"></script>', 'after-script stopped rs:complete'],
      'an `async` script' => ['<script async src="/slow/120/s.js"></script>', 'after-script dcl stopped rs:complete'],
      'a module script'   => ['<script type="module" src="/slow/120/s.js"></script>', 'after-script stopped rs:complete']
    }.each do |what, (markup, logged)|
      it "runs no #{what.sub(/\Aa(n)? /, '')} whose fetch a stop() cancelled" do
        log = page_log("#{markup}<script>setTimeout(() => { stop(); L.push('stopped'); }, 0)</script><script>L.push('after-script')</script>")
        expect(log).to eq(logged)
      end
    end

    it 'runs no parser-blocking script whose fetch a stop() cancelled, and goes no further' do
      log = page_log("<script>setTimeout(() => { stop(); L.push('stopped'); }, 0)</script><script src=\"/slow/120/s.js\"></script><script>L.push('after-script')</script>")
      expect(log).to eq('stopped rs:complete')
    end

    # Its fetch begun as it was prepared, a stop() cancels it: a network error, its `error` — Chrome's; Firefox fires none
    # here, both do where the stop() comes a task later (rvfn `z3_dyn_sync`, `z3_dyn_t0`).
    it 'runs no script a script inserted, stop() in the same task, and fires its error' do
      log = page_log(<<~HTML)
        <script>
          const s = document.createElement('script');
          s.src = '/slow/20/s.js';
          s.onload = () => L.push('sl');
          s.onerror = () => L.push('se');
          document.head.append(s);
          stop();
        </script>
      HTML
      expect(log).to eq('se rs:complete')
    end

    # An inserted script's fetch lands in a task of its own, behind those due with it, the event loop going on as its server
    # takes its time — not inside the script that inserted it (Chrome and Firefox, csim-bench r13 `p_dyn_t0_0`, `q_dyn*`).
    INSERT = "{ const s = document.createElement('script'); s.src = '/slow/%d/%s.js'; %s document.head.append(s); }"
    {
      'a stop() a task later cancels'               => [
        format(INSERT, 120, 'x', "s.onerror = () => L.push('se');") + "setTimeout(() => { stop(); L.push('stopped'); }, 0);",
        'dcl stopped se rs:complete'
      ],
      'a zero timer set after it runs ahead of'     => [
        format(INSERT, 0, 'x', '') + "setTimeout(() => L.push('t0'));",
        'dcl t0 x.js-ran load rs:complete'
      ],
      'a timer runs inside, as its server sleeps,'  => [
        format(INSERT, 150, 'x', '') + "setTimeout(() => L.push('t100'), 100);",
        'dcl t100 x.js-ran load rs:complete'
      ],
      'a faster one inserted after it runs before'  => [
        format(INSERT, 150, 's1', '') + format(INSERT, 0, 's2', ''),
        'dcl s2.js-ran s1.js-ran load rs:complete'
      ],
      'of `async` false, a faster force-async one runs before' => [
        format(INSERT, 150, 'o1', 's.async = false;') + format(INSERT, 0, 'o2', 's.async = false;') + format(INSERT, 0, 'fa', ''),
        'dcl fa.js-ran o1.js-ran o2.js-ran load rs:complete'
      ]
    }.each do |what, (script, logged)|
      it "runs a script a script inserted as its fetch lands: #{what} it" do
        expect(page_log("<script>#{script}</script>")).to eq(logged)
      end
    end

    # DOMContentLoaded waits for the list of scripts to execute after parsing, which an `async` one is not on. Its fetch takes
    # no time here, so it has landed where its parser has had to wait on a fetch, and not otherwise (script.rs
    # `take_parser_async`): each as Chrome and Firefox agree where they do (rvfn `d_*`, `l_*`, `e_mix*`, r13 `p_*`, `q_*`), at
    # Firefox's place where they part. A deferred script's fetch lands those whose fetches began before its own, every one
    # where its server took its time.
    {
      'a deferred script before it'           => ['<script defer src="/slow/0/d.js"></script><script async src="/slow/0/a.js"></script>', 'd.js-ran dcl a.js-ran load rs:complete'],
      'a slow deferred script before it'      => ['<script defer src="/slow/150/d.js"></script><script async src="/slow/0/a.js"></script>', 'a.js-ran d.js-ran dcl load rs:complete'],
      'alone'                                 => ['<script async src="/slow/0/s.js"></script><p>x</p>', 'dcl s.js-ran load rs:complete'],
      'two of them'                           => ['<script async src="/slow/0/a.js"></script><script async src="/slow/0/b.js"></script>', 'dcl a.js-ran b.js-ran load rs:complete'],
      'an inline script after it'             => ["<script async src=\"/slow/0/s.js\"></script><script>L.push('inl')</script>", 'inl dcl s.js-ran load rs:complete'],
      'a parser-blocking script after it'     => ['<script async src="/slow/0/a.js"></script><script src="/slow/0/b.js"></script>', 'b.js-ran a.js-ran dcl load rs:complete'],
      # (…one whose server takes its time lands as it waits, Chrome's place — Firefox's `b.js a.js`: r13 `p_asyblk_0_50`)
      'a parser-blocking script, a slow one'  => ['<script async src="/slow/0/a.js"></script><script src="/slow/50/b.js"></script>', 'a.js-ran b.js-ran dcl load rs:complete'],
      'a deferred script after it'            => ['<script async src="/slow/0/a.js"></script><script defer src="/slow/50/d.js"></script>', 'a.js-ran d.js-ran dcl load rs:complete'],
      'a sheet that blocks a script'          => [
        "<script async src=\"/slow/0/a.js\"></script><link rel=\"stylesheet\" href=\"/slow/0/s.css\"><script>L.push('inl')</script><script async src=\"/slow/0/b.js\"></script>",
        'inl a.js-ran b.js-ran dcl load rs:complete'
      ],
      'a mix of everything'                   => [
        %(<script async src="/slow/0/a1.js"></script><script defer src="/slow/0/d1.js"></script><script src="/slow/0/b1.js"></script><script async src="/slow/0/a2.js"></script><script defer src="/slow/0/d2.js"></script>),
        'b1.js-ran a1.js-ran a2.js-ran d1.js-ran d2.js-ran dcl load rs:complete'
      ]
    }.each do |what, (markup, logged)|
      it "runs an `async` script as Chrome and Firefox do, #{what}" do
        expect(page_log(markup)).to eq(logged)
      end
    end

    # A script's fetch goes on in parallel with the event loop from the moment "prepare the script element" begins it — the
    # parser's `async` and `defer` ones' at their end tags, an inserted one's as it is inserted (script_fetch.rs) — and lands
    # as far after it began as its server took, the virtual time its sleeps came to: as the event loop puts it, whichever
    # host thread finishes first, behind the tasks due with it, and, the parser's, as of its parse's beginning, as a preload
    # scanner fetches them. Chrome 157 and Firefox 159, csim-bench r13 (page named), 2026-11-19.
    {
      # p_asyblk_50_0
      'an `async` one a server takes its time over, before a parser-blocking one'  => [
        %(<script async src="/slow/50/a.js"></script><script src="/slow/0/b.js"></script><script>L.push('inl')</script>),
        'b.js-ran inl dcl a.js-ran load rs:complete'
      ],
      # p_blkasy_0_50
      'an `async` one a server takes its time over, after a parser-blocking one'   => [
        %(<script src="/slow/0/b.js"></script><script async src="/slow/50/a.js"></script><script>L.push('inl')</script>),
        'b.js-ran inl dcl a.js-ran load rs:complete'
      ],
      # p_asydfr_50_0
      'a deferred one after an `async` one a server takes its time over'           => [
        %(<script async src="/slow/50/a.js"></script><script defer src="/slow/0/d.js"></script><script>L.push('inl')</script>),
        'inl d.js-ran dcl a.js-ran load rs:complete'
      ],
      # p_dfrasy_50_0
      'an `async` one after a deferred one a server takes its time over'           => [
        %(<script defer src="/slow/50/d.js"></script><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>),
        'inl a.js-ran d.js-ran dcl load rs:complete'
      ],
      # v_dfr_two_t: "the end" spins until the deferred one has landed, a timer queued as it spins running first too
      'deferred ones after a zero timer that sets a zero timer'                    => [
        %(<script defer src="/slow/0/d1.js"></script><script defer src="/slow/0/d2.js"></script><script>setTimeout(() => { L.push('t0'); setTimeout(() => L.push('t00')); })</script><script>L.push('inl')</script>),
        'inl t0 t00 d1.js-ran d2.js-ran dcl load rs:complete'
      ],
      # y_dynasync_false
      'an `async` one after an inline one that inserted one'                       => [
        %(<script>{ const s = document.createElement('script'); s.src = '/slow/0/dy.js'; s.async = false; document.head.append(s); }</script><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>),
        'inl dcl a.js-ran dy.js-ran load rs:complete'
      ],
      # p_dyn_inorder
      'inserted ones of `async` false, the first a server takes its time over'     => [
        "<script>#{format(INSERT, 60, 'o1', 's.async = false;')}#{format(INSERT, 0, 'o2', 's.async = false;')}#{format(INSERT, 0, 'fa', '')} L.push('ins')</script>",
        'ins dcl fa.js-ran o1.js-ran o2.js-ran load rs:complete'
      ],
      # s2_asy_t: the timers due before it run as its server takes its time
      'an `async` one, timers due as its server takes its time and after'          => [
        %(<script async src="/slow/60/a.js"></script><script>setTimeout(() => L.push('t30'), 30); setTimeout(() => L.push('t90'), 90)</script><script>L.push('inl')</script>),
        'inl dcl t30 a.js-ran load t90 rs:complete'
      ],
      # s2_ins_t
      'an inserted one, timers due as its server takes its time and after'         => [
        "<script>#{format(INSERT, 60, 'x', '')} setTimeout(() => L.push('t30'), 30); setTimeout(() => L.push('t90'), 90); L.push('ins')</script>",
        'ins dcl t30 x.js-ran load t90 rs:complete'
      ],
      # s2_dfr_dfr: "the end" spins as the first deferred one's server takes its time
      'deferred ones, a timer due as the first one\'s server takes its time'       => [
        %(<script defer src="/slow/60/d1.js"></script><script defer src="/slow/0/d2.js"></script><script>setTimeout(() => L.push('t30'), 30)</script><script>L.push('inl')</script>),
        'inl t30 d1.js-ran d2.js-ran dcl load rs:complete'
      ],
      # s2m_asyblk_50_0: a module script's graph's entry fetched as it is prepared, its answer kept for the graph
      'an `async` module one a server takes its time over, before a parser-blocking one' => [
        %(<script type="module" async src="/slow/50/m.js"></script><script src="/slow/0/b.js"></script><script>L.push('inl')</script>),
        'b.js-ran inl dcl m.js-ran load rs:complete'
      ],
      # s2m_dfr_50_asy0
      'an `async` one after a module one a server takes its time over'             => [
        %(<script type="module" src="/slow/50/m.js"></script><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>),
        'inl a.js-ran m.js-ran dcl load rs:complete'
      ],
      # s2m_t0chain
      'a module one before a zero timer that sets a zero timer'                    => [
        %(<script type="module" src="/slow/0/m.js"></script><script>setTimeout(() => { L.push('t0'); setTimeout(() => L.push('t00')); })</script><script>L.push('inl')</script>),
        'inl t0 t00 m.js-ran dcl load rs:complete'
      ],
      # s2m_ins
      'an inserted module one a server takes its time over, a classic one after'   => [
        "<script>#{format(INSERT, 60, 'm1', "s.type = 'module';")}#{format(INSERT, 0, 'c1', '')} L.push('ins')</script>",
        'ins dcl c1.js-ran m1.js-ran load rs:complete'
      ]
    }.each do |what, (markup, logged)|
      it "lands a script's fetch as far after it began as its server took: #{what}" do
        expect(page_log(markup)).to eq(logged)
      end
    end

    # A frame's navigation's response in as far after its fetch began as its server took, as a script's lands: a timer due
    # meanwhile, a script that lands meanwhile, run before the frame's document (Chrome and Firefox, csim-bench r13 `rv_tf`,
    # `rv_af`, `rv_abf`, `rv_insf60`); a parser-blocking script's response in ahead of an `async` one that lands with it.
    {
      'a timer'                                  => ['<script>setTimeout(() => L.push("t30"), 30)</script><iframe src="/slow/60/f.html"></iframe>', 'dcl t30 sf-script sf-load load rs:complete'],
      'an `async` script'                        => ['<script async src="/slow/30/a1.js"></script><iframe src="/slow/30/f.html"></iframe>', 'dcl a1.js-ran sf-script sf-load load rs:complete'],
      'an `async` and a parser-blocking script'  => ['<script async src="/slow/30/a1.js"></script><script src="/slow/30/b1.js"></script><iframe src="/slow/30/f.html"></iframe>', 'b1.js-ran a1.js-ran dcl sf-script sf-load load rs:complete'],
      'an inserted script'                       => ["<script>#{format(INSERT, 30, 'x', '')}</script><iframe src=\"/slow/60/f.html\"></iframe>", 'dcl x.js-ran sf-script sf-load load rs:complete']
    }.each do |what, (markup, logged)|
      it "runs #{what} due as a frame's server takes its time before the frame's document" do
        expect(page_log(markup, at: 600)).to eq(logged)
      end
    end

    # rv-r13-probe `r3_fhnav`, `r3_fhstop`: a frame whose response is held for its server's time, its navigation superseded or
    # stopped, delays its parent's load no more — the held build let go of (Chrome: `resrc c2 if-load load`).
    {
      'superseded' => ["setTimeout(() => { document.querySelector('iframe').src = '/c'; L.push('resrc'); }, 50)", 'dcl resrc sf? if-load load rs:complete'],
      'stopped'    => ["setTimeout(() => { stop(); L.push('stopped'); }, 50)", 'dcl load stopped rs:complete']
    }.each do |what, (script, logged)|
      it "fires the load of a page whose frame's held navigation was #{what}" do
        log = page_log(%(<iframe src="/slow/300/f.html" onload="L.push('if-load')"></iframe><script>#{script}</script>), at: 200, pages: {'/c' => '<title>c</title>'})
        expect(log).to eq(logged.sub('sf? ', ''))
      end
    end

    # rv-r13-probe `r3_pre2`, `r3_mpreload`: a preload's and a modulepreload's fetch delays no load — HTML "A user agent
    # must not delay the load event for this link type" (Chrome and Firefox: `load` before `pre:l`).
    {'preload' => '<link rel="preload" as="script" href="/slow/80/p.js" onload="L.push(\'pre:l\')">',
     'modulepreload' => '<link rel="modulepreload" href="/slow/80/m.js" onload="L.push(\'pre:l\')">'}.each do |what, markup|
      it "fires the load before a #{what} whose server takes its time" do
        expect(page_log(markup, at: 300)).to eq('dcl load pre:l rs:complete')
      end
    end

    # rv_css_dfr: "the end" waits for no style sheet to block scripts as it waits for a deferred one, the sheet's `load` first.
    it 'runs a deferred script after the load of a style sheet that blocks scripts' do
      log = page_log(%(<link rel="stylesheet" href="/slow/150/s.css" onload="L.push('css')"><script defer src="/slow/0/d.js"></script><script>setTimeout(() => L.push('t50'), 50)</script>), at: 600)
      expect(log).to eq('css d.js-ran dcl load t50 rs:complete')
    end

    # cb1: a script the parser runs waits for a style sheet that blocks scripts, the sheet's `load` first (Chrome and
    # Firefox `css inl dcl`).
    it 'runs an inline script after the load of a style sheet that blocks scripts' do
      log = page_log(%(<link rel="stylesheet" href="/slow/150/s.css" onload="L.push('css')"><script>L.push('inl')</script>), at: 600)
      expect(log).to eq('css inl dcl load rs:complete')
    end

    # rv_css_asy, ca2, ca3, ca8: an `async` script, an inserted one — classic or module, in order or not — waits for the
    # style sheets that blocked scripts as it was prepared, where the spec says nothing of them (Chrome and Firefox).
    {
      'a parser `async` classic script' => ['<script async src="/slow/0/a.js"></script>', 'css a.js-ran dcl'],
      'a parser `async` module script' => ['<script type="module" async src="/slow/0/m.js"></script>', 'css m.js-ran dcl'],
      'an inserted script' => [%(<script>{ const s = document.createElement('script'); s.src = '/slow/0/i.js'; document.head.append(s); }</script>), 'css dcl i.js-ran'],
      'an inserted in-order script' => [%(<script>{ const s = document.createElement('script'); s.async = false; s.src = '/slow/0/i.js'; document.head.append(s); }</script>), 'css dcl i.js-ran']
    }.each do |what, (markup, logged)|
      it "runs #{what} after the load of a style sheet that blocked scripts as it was prepared" do
        log = page_log(%(<link rel="stylesheet" href="/slow/150/s.css" onload="L.push('css')">#{markup}<script>setTimeout(() => L.push('t50'), 50)</script>), at: 600)
        expect(log).to eq("#{logged} load t50 rs:complete")
      end
    end

    # rv-r13-probe s4_*: …after the script the parser waited with it to run — the parser goes on from that wait before the
    # event loop runs the script's task — through a `<style>`'s `@import` as through a link, a link's foster-parented or
    # `document.write`-written as one in the head (Chrome and Firefox `css inl a.js-ran dcl`).
    {
      's4_base' => '<link rel="stylesheet" href="/slow/150/x.css" onload="L.push(\'css\')">',
      's4_foster' => '<table><link rel="stylesheet" href="/slow/150/x.css" onload="L.push(\'css\')"><tr><td>x</td></tr></table>',
      's4_dw' => %(<script>document.write('<link rel=stylesheet href=/slow/150/x.css onload="L.push(\\'css\\')">')</script>),
      's4_style_import' => '<style>@import url(/slow/150/x.css);</style>'
    }.each do |probe, sheet|
      it "runs the parser's script ahead of an `async` one both waited on a style sheet for (#{probe})" do
        log = page_log(%(#{sheet}<script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), at: 600)
        expect(log).to eq(probe == 's4_style_import' ? 'inl a.js-ran dcl load rs:complete' : 'css inl a.js-ran dcl load rs:complete')
      end
    end

    # s5_impcomment, s5_impstring: a `<style>` whose `@import` is in a comment or a string imports nothing, and holds back
    # no script, the parser's included (Chrome and Firefox `inl dcl a.js-ran`).
    {
      'a comment' => '/* @import url(/slow/150/x.css); */ p { color: red }',
      'a string' => 'p::before { content: "@import url(/slow/150/x.css)" }',
      'a place after a rule, where none imports' => 'p { color: red } @import url(/slow/150/x.css);'
    }.each do |where, css|
      it "holds back no script for a `<style>` with `@import` in #{where}" do
        log = page_log(%(<style>#{css}</style><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), at: 600)
        expect(log).to eq('inl dcl a.js-ran load rs:complete')
      end
    end

    # s8_escaped: …and one whose `@import` is written with an escape, which the style engine's parse reads as one, does
    # (Chrome and Firefox `st inl a.js-ran dcl`).
    it 'holds back a script for a `<style>` whose `@import` is written with an escape' do
      log = page_log(%(<style>@\\69mport url(/slow/150/x.css);</style><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), at: 600)
      expect(log).to eq('inl a.js-ran dcl load rs:complete')
    end

    # …and one whose `@import` follows a `@charset` and a `@layer` statement, which may come before it, does.
    it 'holds back a script for a `<style>` that imports after `@charset` and `@layer` statements' do
      log = page_log(%(<style>@charset "utf-8"; /* x */ @layer a, b; @import url(/slow/150/x.css);</style><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), at: 600)
      expect(log).to eq('inl a.js-ran dcl load rs:complete')
    end

    # s4_alt, s4_badtype, s4_disabled: a link that contributes no script-blocking style sheet — an alternative one, one of a
    # `type` no styling language is (which fetches nothing and fires no event), a disabled one — holds back no script
    # (Chrome and Firefox `inl dcl a.js-ran`).
    {
      'an alternative style sheet' => ['<link rel="alternate stylesheet" title="alt" href="/slow/150/x.css" onload="L.push(\'css\')">', 'inl dcl a.js-ran css load'],
      'a style sheet of another type' => ['<link rel="stylesheet" type="text/plain" href="/slow/150/x.css" onload="L.push(\'css\')" onerror="L.push(\'csserr\')">', 'inl dcl a.js-ran load'],
      'a disabled style sheet' => ['<link rel="stylesheet" disabled href="/slow/150/x.css" onload="L.push(\'css\')">', 'inl dcl a.js-ran load']
    }.each do |what, (sheet, logged)|
      it "holds back no script for #{what}" do
        log = page_log(%(#{sheet}<script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), at: 600)
        expect(log).to eq("#{logged} rs:complete")
      end
    end

    # s4_stopwait: a timer the event loop ran as a style sheet's server took its time during the parse — a task of its own,
    # whatever parse it ran beneath — stops the page and inserts a script, which runs (Chrome and Firefox `stopped …
    # i.js-ran i:l`).
    it 'runs a script a task inserted as a style sheet held up the parse' do
      log = page_log(<<~HTML, at: 600)
        <script>setTimeout(() => { stop(); L.push('stopped'); const s = document.createElement('script'); s.src = '/slow/0/i.js'; s.onload = () => L.push('i:l'); document.head.append(s); }, 50)</script>
        <link rel="stylesheet" href="/slow/300/x.css">
      HTML
      expect(log).to include('stopped i.js-ran i:l')
    end

    # s5_graft: a `define` in a task that ran as a style sheet held up the parse upgrades an element the parser inserted —
    # connected, its connectedCallback the upgrade's — which the parser's connection steps call no second time (Chrome and
    # Firefox: one `ce:b`).
    it 'calls the connectedCallback of an element a define upgraded before the parser connected it once' do
      log = page_log(<<~HTML, at: 600)
        <script>setTimeout(() => customElements.define('x-e', class extends HTMLElement { connectedCallback() { L.push('ce:' + this.id); } }), 50)</script>
        <link rel="stylesheet" href="/slow/200/x.css"><x-e id="b"></x-e><script>L.push('inl')</script>
      HTML
      expect(log.scan('ce:b').size).to eq(1)
    end

    # s6_ce_reins: …a removal and an insertion of it meanwhile calling theirs all the same, the parser's connection none
    # (Firefox `c:b d:b c:b reins`).
    it 'calls the callbacks of an element a define upgraded and a task reinserted before the parser connected it' do
      log = page_log(<<~HTML, at: 600)
        <script>setTimeout(() => { customElements.define('x-e', class extends HTMLElement { connectedCallback() { L.push('c:' + this.id); } disconnectedCallback() { L.push('d:' + this.id); } }); const b = document.getElementById('b'); b.remove(); document.body.append(b); L.push('reins'); }, 50)</script>
        <link rel="stylesheet" href="/slow/200/x.css"><x-e id="b"></x-e><script>L.push('inl')</script>
      HTML
      expect(log).to start_with('c:b d:b c:b reins inl')
    end

    # s5_open: a timer that runs as the parser waits on a parser-blocking script's server — its script nesting level zero
    # — opens the document anew (HTML document open steps; Chrome and Firefox), where it used to run in "prepare the script
    # element" and find a script running.
    it 'opens the document anew from a timer the parser ran as it waited on a parser-blocking script' do
      s = slow_session('/' => <<~HTML)
        <title>x</title><p id="old">old</p><script>setTimeout(() => { document.open(); document.write('<title>done</title><p id="new">new</p>'); document.close(); }, 50)</script><script src="/slow/300/b.js"></script><p id="after">after</p>
      HTML
      s.visit '/'
      expect(s).to have_title('done', wait: 10)
      expect(s.evaluate_script("['old', 'new', 'after'].map((id) => !!document.getElementById(id)).join(' ')")).to eq('false true false')
    end

    # s6_dating, s6_rt_blk: a parser-blocking script's fetch, made as the parser waits on it, is dated as the parse began
    # where a preload scanner saw it — two of them fetched alongside, the second waiting on nothing once the first ran, its
    # Resource Timing entry begun before the first's response ended, where the parser alone would start it only after
    # (Chrome and Firefox `b b2 inl a.js-ran dcl`, each entry's start the same). The order of the two times is what tells
    # them apart, not how close the starts are: the script time between them is the machine's.
    it 'dates the fetch of a parser-blocking script a preload scanner saw from the parse' do
      log = page_log(<<~HTML, at: 600)
        <script src="/slow/100/b.js"></script><script async src="/slow/50/a.js"></script><script>setTimeout(() => L.push('t20'), 20)</script><script src="/slow/100/b2.js"></script><script>L.push('inl')</script>
        <script>onload = () => { const [b, b2] = ['b.js', 'b2.js'].map((n) => performance.getEntries().find((e) => e.name.endsWith('/' + n))); L.push('alongside:' + (b2.startTime < b.responseEnd)); }</script>
      HTML
      expect(log).to eq('b.js-ran b2.js-ran inl a.js-ran dcl load alongside:true t20 rs:complete')
    end

    # ca4: …but not for one that came to block after it was prepared — Chrome runs the script first, Firefox after the sheet;
    # the spec's text holds it back for none.
    it 'runs an `async` script ahead of a style sheet that came to block scripts after it was prepared' do
      log = page_log(%(<script async src="/slow/50/a.js"></script><link rel="stylesheet" href="/slow/300/s.css" onload="L.push('css')"><script>setTimeout(() => L.push('t50'), 50)</script>), at: 800)
      expect(log).to eq('a.js-ran css dcl load t50 rs:complete')
    end

    # rv_rt_mod: a module script's Resource Timing entry reports its entry's fetch, made as it was prepared, whatever its graph
    # took of it as it ran.
    it "times a module script's fetch made as it was prepared" do
      log = page_log(<<~HTML, at: 600)
        <script type="module" async src="/slow/100/ma.js"></script><script type="module" src="/slow/100/md.js"></script>
        <script>{ const s = document.createElement('script'); s.type = 'module'; s.src = '/slow/100/mx.js'; document.head.append(s); }</script>
        <script>onload = () => { for (const n of ['ma.js', 'md.js', 'mx.js']) { const e = performance.getEntries().find((e) => e.name.endsWith('/' + n)); L.push(n + ':' + (e && e.duration >= 90)); } }</script>
      HTML
      expect(log).to end_with('ma.js:true md.js:true mx.js:true rs:complete')
    end

    # rv-r13-probe `r3_rtmod`: …on the page's clock, as a classic script's is — begun as it was prepared (a scanned one as
    # its parse began, ahead of a parser-blocking script's after it), ended as it landed, past what its server took — never
    # before the page's time origin, whatever real time the host spent meanwhile.
    it "times a module script's fetch on the page's clock" do
      log = page_log(<<~HTML, at: 600)
        <script type="module" src="/slow/40/m.js"></script><script src="/slow/0/c.js"></script>
        <script>onload = () => { const [m, c] = ['m.js', 'c.js'].map((n) => performance.getEntries().find((e) => e.name.endsWith('/' + n))); L.push('start:' + (m.startTime >= 0 && m.startTime <= c.startTime), 'duration:' + (m.duration >= 40 && m.duration < 100)); }</script>
      HTML
      expect(log).to end_with('start:true duration:true rs:complete')
    end

    # rv-r13-probe `r3_rt7`: a parser-blocking script's fetch whose server's sleep runs the event loop, which lands an
    # `async` one whose server took longer — the virtual clock and the blocking script's Resource Timing entry show the
    # servers' time, none of the real time that `async` one's request took (agent_clock.rs `agentWait`'s `excused`).
    it "counts none of a nested script fetch's real time as script time" do
      log = page_log(<<~HTML, at: 600)
        <script async src="/slow/150/a.js"></script><script src="/slow/20/b.js"></script>
        <script>onload = () => { const e = performance.getEntriesByName(new URL('/slow/20/b.js', location).href)[0]; L.push('b:' + (e.duration < 100)); }</script>
      HTML
      expect(log).to include('b:true')
    end

    # rv-r13-probe `r3_dw5`: a script `document.write` wrote is no markup a preload scanner saw: its fetch begins as it is
    # written, after a parser-blocking script's wait (Chrome and Firefox).
    it "dates the fetch of an `async` script document.write wrote as it is written" do
      log = page_log(%(<script src="/slow/200/b.js"></script><script>setTimeout(() => L.push('t50'), 50); document.write('<script async src="/slow/100/wa.js"><\\/script>'); L.push('w')</script><script>L.push('inl')</script>), at: 600)
      expect(log).to eq('b.js-ran w inl dcl t50 wa.js-ran load rs:complete')
    end

    # rv-r13-probe `r3_stopasy`: a parser `async` script's fetch a stop() cancels — its document aborted after
    # DOMContentLoaded — a network error: its `error` (Chrome and Firefox).
    it "fires the error of an `async` script whose fetch a stop() cancels" do
      log = page_log(<<~HTML, at: 600)
        <script async src="/slow/300/a.js" onload="L.push('a:l')" onerror="L.push('a:e')"></script>
        <script>addEventListener('DOMContentLoaded', () => setTimeout(() => { stop(); L.push('stopped'); }, 20))</script>
      HTML
      expect(log).to eq('dcl stopped a:e rs:complete')
    end

    # y_frame_flag2: …ahead of a frame's document, which the parse inserted before it.
    it "lands an `async` script's fetch ahead of a frame's document inserted before it" do
      child = "<script>document.addEventListener('DOMContentLoaded', () => top.L.push('cdcl')); addEventListener('load', () => top.L.push('cload'))</script>" \
              '<script async src="/slow/0/ca.js"></script><script src="/slow/0/cb.js"></script>'
      log = page_log(%(<iframe src="/c"></iframe><script async src="/slow/0/a.js"></script><script>L.push('inl')</script>), pages: {'/c' => child})
      expect(log).to eq('inl dcl a.js-ran cb.js-ran ca.js-ran cdcl cload load rs:complete')
    end

    # rv2_stopins: …its `error` a task queued as the document aborts — HTML "abort a document" cancels its fetch, a network
    # error at once — not as late as its server would have answered (Chrome; Firefox fires it later).
    it "fires an inserted script's error as a stop() cancels its fetch" do
      log = page_log(<<~HTML, at: 600)
        <script>onload = () => {
          #{format(INSERT, 300, 'x', "s.onload = () => L.push('sl'); s.onerror = () => L.push('se');")}
          setTimeout(() => { stop(); L.push('stopped'); }, 20);
          setTimeout(() => L.push('t50'), 50);
        }</script>
      HTML
      expect(log).to eq('dcl load stopped se t50 rs:complete')
    end

    # z3_dyn_after: …inserted by a timer the load's task set — a `stop()` as its server takes its time cancels it, its `error`
    # after.
    it "cancels an inserted script's fetch a timer began as its server takes its time" do
      log = page_log(<<~HTML, at: 700)
        <script>onload = () => setTimeout(() => {
          #{format(INSERT, 120, 'x', "s.onload = () => L.push('sl'); s.onerror = () => L.push('se');")}
          setTimeout(() => { stop(); L.push('stopped'); }, 20);
        }, 10)</script>
      HTML
      expect(log).to eq('dcl load stopped se rs:complete')
    end

    # HTML "spin the event loop" as the parser waits on a fetch — a pending parsing-blocking script's, a style sheet's that
    # blocks a script, a deferred script's in "the end": the tasks queued before the wait run first, the response landing
    # behind them (Chrome and Firefox, csim-bench r13 `p_t0blk_0`, `q_t0css`, `q_dfrt0_0`, `p_t0dfr_0`, `r_t0write*`).
    {
      'a parser-blocking script'                => ["<script src=\"/slow/0/b.js\"></script><script>L.push('inl')</script>", 't0 b.js-ran inl dcl load rs:complete'],
      'a style sheet that blocks a script'      => ["<link rel=\"stylesheet\" href=\"/slow/0/s.css\"><script>L.push('inl')</script>", 't0 inl dcl load rs:complete'],
      'a deferred script'                       => ["<script defer src=\"/slow/0/d.js\"></script><script>L.push('inl')</script>", 'inl t0 d.js-ran dcl load rs:complete'],
      'a deferred script, the timer set after'  => ["<script defer src=\"/slow/0/d.js\"></script><script>setTimeout(() => L.push('t1')); L.push('inl')</script>", 'inl t0 t1 d.js-ran dcl load rs:complete']
    }.each do |what, (markup, logged)|
      it "runs a zero timer set before the parser waits on #{what} first" do
        expect(page_log("<script>setTimeout(() => L.push('t0'))</script>#{markup}")).to eq(logged)
      end
    end

    # …and a deferred module script, its graph fetched as it runs (HTML "the end" step 3 spins for every entry: Chrome and
    # Firefox `inl t0 m.js`, rv-sf-probe `v_mod_t0`).
    it 'runs a zero timer set before "the end" waits on a deferred module script first' do
      log = page_log("<script>setTimeout(() => L.push('t0'))</script><script type=\"module\" src=\"/slow/0/m.js\"></script><script>L.push('inl')</script>")
      expect(log).to eq('inl t0 m.js-ran dcl load rs:complete')
    end

    # HTML "execute the script element" step 2: one a task moved to another document as the parser waited runs nothing and
    # fires nothing (Chrome and Firefox, rv-sf-probe `v_adopt`, `w_dfr_adopt`; an inline one a style sheet held, Firefox's —
    # Chrome runs it: `w_inl_sheet_adopt`).
    MOVE = "<script>setTimeout(() => { const d = document.implementation.createHTMLDocument(''); d.body.append(document.getElementById('s')); L.push('mv'); })</script>"
    {
      'a parser-blocking script'               => ['<script id="s" src="/slow/0/b.js" onload="L.push(\'sl\')"></script>', 'mv inl dcl load rs:complete'],
      'a deferred script'                      => ['<script id="s" defer src="/slow/0/d.js"></script><script defer src="/slow/0/d2.js"></script>', 'inl mv d2.js-ran dcl load rs:complete'],
      'an inline script a style sheet blocks'  => ["<link rel=\"stylesheet\" href=\"/slow/0/s.css\"><script id=\"s\">L.push('moved')</script>", 'mv inl dcl load rs:complete']
    }.each do |what, (markup, logged)|
      it "runs no #{what} moved to another document as the parser waited on it" do
        expect(page_log("#{MOVE}#{markup}<script>L.push('inl')</script>")).to eq(logged)
      end
    end

    # HTML "navigate": once its document is asked whether it may be unloaded, "abort a document and its descendants" — any
    # not yet completely loaded: a frame whose parse, or whose "the end", waits on a slow script, its parent setting its
    # `src`, runs none of the rest — its parent's load held for the next document all the same, which the navigation delays
    # it for (Chrome; Firefox fires the parent's first: rv-sf-probe `y_frame_resrc150`, `z_frame_module_abort`).
    RESRC = "<script>parent.setTimeout(() => { parent.L.push('resrc'); parent.document.querySelector('iframe').src = '/slow/0/x.html'; }, 20)</script>"
    {
      'parse'     => ["<script src=\"/slow/150/fb.js\"></script><script>top.L.push('finl')</script>", 'dcl resrc sf-script sf-load load rs:complete'],
      '"the end"' => ["<script defer src=\"/slow/150/fd.js\"></script><script>top.L.push('finl')</script>", 'dcl finl resrc sf-script sf-load load rs:complete']
    }.each do |what, (rest, logged)|
      it "aborts a frame's #{what} as its parent navigates it, its parent's load held for the next document" do
        expect(page_log('<iframe src="/c"></iframe>', at: 700, pages: {'/c' => RESRC + rest})).to eq(logged)
      end
    end

    # …and a frame of the frame, waiting on a slow script, its container in the document replaced: no load at that
    # container, whose document unloads (Chrome, rv-sf-probe `u_nested`).
    it "fires no load at a container in a frame's document a navigation aborted" do
      outer = "<iframe src=\"/c2\" onload=\"top.L.push('gl')\"></iframe><script>top.L.push('outer')</script>"
      inner = "<script src=\"/slow/150/fb.js\"></script><script>top.L.push('finl')</script>"
      page = "<iframe src=\"/c\"></iframe><script>setTimeout(() => { document.querySelector('iframe').src = '/slow/0/x.html'; L.push('resrc'); }, 80)</script>"
      expect(page_log(page, at: 700, pages: {'/c' => outer, '/c2' => inner})).to eq('dcl outer resrc sf-script sf-load load rs:complete')
    end

    # …but one the navigation aborted that makes no document — a 204 — stays the frame's: a frame it inserts later fires its
    # load (Chrome, rv-sf-probe `t_204_late`).
    it 'fires the load of a frame inserted later by a frame document a 204 navigation aborted' do
      child = "<script>setTimeout(() => { const f = document.createElement('iframe'); f.src = '/c2'; f.onload = () => top.L.push('late-fl'); document.documentElement.append(f); top.L.push('late-ins'); }, 300)</script>" \
              "<script src=\"/slow/150/fb.js\"></script><script>top.L.push('finl')</script>"
      page = "<iframe src=\"/c\"></iframe><script>setTimeout(() => { document.querySelector('iframe').src = '/nothing'; L.push('resrc'); }, 60)</script>"
      expect(page_log(page, at: 700, pages: {'/c' => child, '/c2' => '<title>c2</title>'})).to eq('dcl resrc load late-ins late-fl rs:complete')
    end

    # …and a `javascript:` URL whose result is a string, its document replacing the one still parsing (Chrome and
    # Firefox, rv-sf-probe `u_js_str`).
    it "aborts a frame's parse as a javascript: URL's string replaces its document" do
      child = "<script src=\"/slow/150/fb.js\"></script><script>top.L.push('finl')</script>"
      page = "<iframe src=\"/c\" onload=\"L.push('fl')\"></iframe><script>setTimeout(() => { document.querySelector('iframe').src = 'javascript:\"<p>js-doc\"'; L.push('js'); }, 60)</script>"
      expect(page_log(page, at: 700, pages: {'/c' => child})).to eq('dcl js fl load rs:complete')
    end

    # …a frame's parser too, its document committed by a task of the event loop's (Chrome and Firefox: r13 `s_frame_src`).
    it "runs a frame's zero timer before its parser-blocking script" do
      child = "<script>setTimeout(() => top.L.push('ft0'))</script><script src=\"/slow/0/fb.js\"></script>"
      expect(page_log('<iframe src="/c"></iframe>', pages: {'/c' => child})).to eq('dcl ft0 fb.js-ran load rs:complete')
    end

    # …at script nesting level zero, the insertion point undefined: a `document.write` of a task that runs meanwhile opens the
    # document, which aborts the parser — and "the end" runs no deferred script after it.
    {
      'a parser-blocking script'           => '<script src="/slow/0/b.js"></script>',
      'a style sheet that blocks a script' => '<link rel="stylesheet" href="/slow/0/s.css">',
      'a deferred script'                  => '<script defer src="/slow/0/d.js"></script>'
    }.each do |what, markup|
      it "opens the document with a timer's write as the parser waits on #{what}" do
        log = page_log(<<~HTML)
          <script>setTimeout(() => { L.push('t0'); document.write('<p>w</p>'); document.close(); })</script>#{markup}<script>L.push('inl')</script>
        HTML
        expect(log).to eq(what.include?('deferred') ? 'inl t0 rs:complete' : 't0 rs:complete')
      end
    end

    it 'hears DOMContentLoaded from a listener an `async` script adds, a parser-blocking script after it' do
      log = page_log(<<~HTML)
        <script async src="data:text/javascript,document.addEventListener('DOMContentLoaded',()=>L.push('late'));L.push('reg')"></script><script src="/slow/0/b.js"></script>
      HTML
      expect(log).to eq('b.js-ran reg late dcl load rs:complete')
    end

    # HTML "the end": "Spin the event loop until the set of scripts that will execute as soon as possible and the list of
    # scripts that will execute in order as soon as possible are empty", then the load's task. Its server's `sleep` runs the
    # event loop inside the fetch.
    it 'fires no load before an `async` script a server takes its time over' do
      log = page_log(%(<script async src="/slow/100/s.js"></script><script>L.push('inl')</script>))
      expect(log).to eq('inl dcl s.js-ran load rs:complete')
    end

    it 'fires no load before the slower of two `async` scripts' do
      log = page_log('<script async src="/slow/100/a.js"></script><script async src="/slow/10/b.js"></script>', at: 600)
      expect(log).to eq('dcl b.js-ran a.js-ran load rs:complete')
    end

    it 'fires no load of a page with a frame before an `async` script stopped as its server took its time' do
      log = page_log('<script async src="/slow/200/s.js"></script><iframe src="/g"></iframe><script>setTimeout(() => { stop(); L.push("stopped"); }, 60)</script>', pages: {'/g' => '<title>g</title>'})
      expect(log).to eq('dcl stopped rs:complete')
    end

    it 'runs a script against the sheets before it, whatever connected them' do
      log = page_log(<<~HTML, pages: {'/g' => '<title>g</title>'})
        <link rel="stylesheet" href="/slow/100/s.css"><iframe src="/g"></iframe><script>setTimeout(() => { stop(); L.push('stopped'); }, 30)</script>
      HTML
      expect(log).to eq('dcl load stopped rs:complete')
    end

    it "cancels an `async` script's fetch with a stop() in a DOMContentLoaded handler" do
      log = page_log('<script async src="/slow/0/s.js"></script><script>addEventListener("DOMContentLoaded", () => stop())</script>')
      expect(log).to eq('dcl rs:complete')
    end

    it 'leaves a srcdoc frame not built yet at its initial about:blank with the parser stopped' do
      log = page_log(<<~HTML, at: 300, pages: {'/g' => '<title>g</title>'})
        <iframe id="f" srcdoc="<title>sd</title><img src=/slow/100/i.png>"></iframe><script>
          f = document.getElementById('f');
          stop();
          L.push(f.contentWindow.location.href);
          setTimeout(() => L.push(f.contentWindow.location.href + ':' + f.contentDocument.readyState), 200);
        </script>
      HTML
      expect(log).to eq('about:blank about:blank:complete rs:complete')
    end

    it "drops a frame's response a stop() cancelled as it was fetched" do
      log = page_log(<<~HTML, at: 300)
        <iframe id="g" src="/slow/100/f.html"></iframe><script>
          g = document.getElementById('g');
          g.onload = () => L.push('Gload');
          setTimeout(() => { stop(); L.push('stopped'); }, 20);
          setTimeout(() => L.push(g.contentWindow.location.href), 200);
        </script>
      HTML
      expect(log).to eq('dcl load stopped about:blank rs:complete')
    end

    it 'navigates a frame again as the response of its last navigation is fetched' do
      log = page_log(<<~HTML, at: 500)
        <iframe id="f" src="/slow/100/a.html"></iframe><script>
          f = document.getElementById('f');
          f.onload = () => L.push('fl:' + f.contentWindow.location.href.split('/').pop());
          setTimeout(() => { f.src = '/slow/10/b.html'; }, 20);
        </script>
      HTML
      expect(log).to eq('dcl sf-script sf-load fl:b.html load rs:complete')
    end

    # The container's load: none for a document aborted, whatever else it has waiting; after its document's for one not.
    {
      'a style sheet'     => '<link rel="stylesheet" href="/slow/60/s.css">',
      'a deferred script' => '<script defer src="/slow/60/s.js"></script>'
    }.each do |what, markup|
      it "fires no container load for a frame stopped as it parsed with #{what} pending" do
        expect(frame_log("#{CHILD_LOAD}#{markup}<script>stop()</script>")).to eq('dcl load rs:complete')
      end
      it "fires no container load for a frame stopped in its DOMContentLoaded with #{what} on it" do
        log = frame_log("#{CHILD_LOAD}#{markup}<script>addEventListener('DOMContentLoaded', () => stop())</script>")
        expect(log).not_to include('Fload')
      end
    end

    it "fires a frame's container load after its document's, its build waiting on its server" do
      log = frame_log("#{CHILD_LOAD}<link rel=\"stylesheet\" href=\"/slow/100/s.css\">")
      expect(log).to eq('dcl cload Fload load rs:complete')
    end

    # HTML "navigate": a page's own, as a frame's, aborts the parser that planned it.
    it "aborts the page's parser with a location set as it parses, which makes no document" do
      log = page_log(<<~HTML)
        <script>location.href = '/nothing'; L.push('set');</script><p id="z">z</p><script>L.push('after')</script>
      HTML
      # Chrome and Firefox: set rs:complete
      expect(log).to eq('set rs:complete')
    end

    # HTML cancels the fetch "discarding any tasks queued for them": no event, as Firefox has it, where Chrome fires `error`.
    # But an image whose stable state had not come as the `stop()` ran has no fetch yet to cancel ("update the image data"
    # awaits it): it goes on, its `load` or, an image that is none, its `error`, which Chrome and Firefox agree on (rvfn
    # `x_real_*`, `m_*_sync`).
    IMAGE_ENDS = "i.onerror = () => { L.push('E'); logged(); }; i.onload = () => { L.push('I:' + i.naturalWidth); logged(); };"
    {
      'its `src` set in that task'      => "const i = new Image(); i.src = '/slow/50/%s'; #{IMAGE_ENDS} stop();",
      'it inserted in that task'        => "document.body.insertAdjacentHTML('beforeend', '<img id=i src=/slow/50/%s>'); const i = document.getElementById('i'); #{IMAGE_ENDS} stop();"
    }.each do |what, script|
      {'real.png' => 'I:1', 'x.png' => 'E'}.each do |image, logged|
        it "leaves #{image}'s fetch to go on with `stop()`, #{what}" do
          log = page_log("<body><script>onload = () => setTimeout(() => { #{format(script, image)} }, 10)</script>", at: 60_000)
          expect(log).to eq("dcl load #{logged}")
        end
      end
    end

    it "leaves the fetch of an image a parser-run script's `document.write` wrote to go on, with its `stop()`" do
      log = page_log(<<~HTML, at: 60_000)
        <script>document.write('<img id="i" src="/slow/50/real.png">'); const i = document.getElementById('i'); #{IMAGE_ENDS} stop();</script>
      HTML
      expect(log).to eq('I:1')
    end

    {
      'its `src` set a task before'                 => "const i = new Image(); i.src = '/slow/200/real.png'; #{IMAGE_ENDS} setTimeout(() => stop(), 0);",
      'its `src` set before a microtask checkpoint' => "(async () => { const i = new Image(); i.src = '/slow/200/real.png'; #{IMAGE_ENDS} await 0; stop(); })();"
    }.each do |what, script|
      it "cancels an image's fetch with `stop()`, no event, #{what}" do
        log = page_log(<<~HTML)
          <body><script>onload = () => setTimeout(() => { #{script} }, 10)</script>
        HTML
        expect(log).to eq('dcl load rs:complete')
      end
    end

    it 'makes an image complete whose fetch `stop()` cancelled, with no event' do
      log = page_log(<<~HTML)
        <body><script>onload = () => setTimeout(() => {
          const i = new Image();
          i.src = '/slow/200/real.png';
          #{IMAGE_ENDS}
          setTimeout(() => stop(), 0);
          setTimeout(() => L.push('c' + i.complete), 100);
        }, 10)</script>
      HTML
      expect(log).to eq('dcl load ctrue rs:complete')
    end

    it "fires no `error` at a parsed image for the stop() of a later script" do
      log = page_log(<<~HTML)
        <img id="i" src="/slow/200/real.png"><script>const i = document.getElementById('i'); #{IMAGE_ENDS} setTimeout(() => L.push('c' + i.complete), 100); stop();</script>
      HTML
      expect(log).to eq('ctrue rs:complete')
    end

    it 'rejects the decodes waiting on an image a stop() cancelled, with no `error`' do
      log = page_log(<<~HTML)
        <script>onload = () => setTimeout(() => {
          const i = new Image();
          i.onerror = () => L.push('E');
          i.src = '/slow/200/i.png';
          i.decode().then(() => L.push('decoded'), () => L.push('rejected'));
          setTimeout(() => stop(), 10);
        }, 10)</script>
      HTML
      expect(log).to eq('dcl load rejected rs:complete')
    end
  end
end
