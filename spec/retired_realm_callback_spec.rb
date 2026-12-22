require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'
require_relative 'support/every_host_local'

# A function of a document that is no longer fully active — its frame navigated away from or removed, its pop-up
# navigated, its page navigated away from — handed as a CALLBACK to a document that is: Chrome and Firefox run none of
# them (a listener, a callback interface's `handleEvent`, an event handler, a timer's handler, a microtask, a mutation
# observer's and an animation frame's callback), as HTML says of an event handler ("If callback's associated realm's
# global object is a Window object whose associated Document is not fully active, then return"). Called DIRECTLY it
# runs, in all three, reading its own document — and, as its Location's relevant Document is its browsing context's
# active one, the URL of the document its frame or pop-up went on to (a page's realm reads an empty document there, a
# gap CLAUDE.md lists), and a SecurityError where that is another origin's; a removed frame's about:blank, its browsing
# context null (HTML: "about:blank otherwise", whatwg/html#3959 — Chrome reads the old URL, Firefox ''). A promise
# reaction of a removed frame's runs, of a navigated one's not, as in both browsers. So is a PLATFORM operation of such
# a document's handed over — one of its interfaces' (a `dispatchEvent`) or of its JavaScript built-ins' (an
# `Array.prototype.push`), bound — skipped as a callback in both.
#
# Chrome 159 and Firefox 162, measured 2026-12-21 (`label:document title:location.pathname`):
#   frame   — C, F: direct:old:/f2, forEach:old:/f2
#   popup   — C, F: direct:old:/f2, forEach:old:/f2
#   removed — C: direct:old:/f1, forEach:old:/f1, then:old:/f1; F the same, its location '' and its title ''
#   page    — C, F: direct:old:/f2, forEach:old:/f2
#   none of the platform operations in any of the four (a live frame's: all of them, `dispatchEvent`, `push`,
#   `pushMicrotask`, `pushObserver`)
#   a Location held of a frame gone on to another origin — F: SecurityError; C reads the old URL (but a function of the
#   old document reading `location` throws SecurityError in C too)
RSpec.describe 'a callback of a document no longer fully active' do
  let(:old_document_helpers) {
    <<~JS
    var mk = (name, log) => function () { log.push(name + ':' + document.title + ':' + location.pathname); return true; };
    var obj = (name, log) => ({ handleEvent: mk(name, log) });
    var ops = { dispatch: EventTarget.prototype.dispatchEvent, push: Array.prototype.push };
    JS
  }

  # `w` the old document's helpers, run as callbacks of the document this runs in: the log they keep.
  let(:exercise) {
    <<~JS
    function exercise(w) {
      const log = [], m = (n) => w.mk(n, log);
      const el = document.body.appendChild(document.createElement('div'));
      m('direct')();
      el.addEventListener('x', m('listener'));
      el.addEventListener('x', w.obj('handleEvent', log));
      el.addEventListener('x', m('once'), { once: true });
      el.onclick = m('onclick');
      el.dispatchEvent(new Event('x'));
      el.click();
      setTimeout(m('setTimeout'), 0);
      queueMicrotask(m('queueMicrotask'));
      requestAnimationFrame(m('requestAnimationFrame'));
      new MutationObserver(m('MutationObserver')).observe(el, { attributes: true });
      el.setAttribute('a', '1');
      Promise.resolve().then(m('then'));
      setTimeout(m('bound').bind(null), 0);
      setTimeout(new Proxy(m('proxy'), {}), 0);
      requestIdleCallback(m('requestIdleCallback'));
      el.addEventListener('y', () => log.push('dispatchEvent'));
      setTimeout(w.ops.dispatch.bind(el, new Event('y')), 0);
      setTimeout(w.ops.push.bind(log, 'push'), 0);
      queueMicrotask(w.ops.push.bind(log, 'pushMicrotask'));
      new MutationObserver(w.ops.push.bind(log, 'pushObserver')).observe(el, { childList: true });
      el.append('');
      [1].forEach(m('forEach'));
      return log;
    }
    JS
  }

  let(:pages) {
    {
      '/f1'  => "<title>old</title><script>#{old_document_helpers}</script>",
      '/f2'  => '<title>new</title>',
      '/top' => "<title>old</title><script>#{old_document_helpers}</script>",
      '/nest' => "<title>nest</title><iframe src='/f1'></iframe>",
      '/'    => "<title>main</title><script>#{exercise}</script>"
    }
  }
  let(:session) {
    pages = self.pages
    simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{pages.fetch(env['PATH_INFO'], '')}"]]
    })
  }

  def run(script) = session.execute_script(script)
  def read(expr) = session.evaluate_script(expr)
  # The log `exercise` kept, once its timers and its animation frame are past — its labels: a bound `push` an observer
  # calls pushes the records and the observer after its own.
  def log_after
    read('new Promise((resolve) => setTimeout(() => requestAnimationFrame(() => setTimeout(resolve, 20)), 20))')
    read("window.log.filter((entry) => typeof entry === 'string')")
  end

  def frame_at_f1
    session.visit '/'
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/f1' }))")
    expect(read('f.contentDocument.title')).to eq('old')
    run('window.w0 = { mk: f.contentWindow.mk, obj: f.contentWindow.obj, ops: f.contentWindow.ops }')
  end

  it "runs none of a navigated frame's as a callback, and reads the URL its frame went on to" do
    frame_at_f1
    run("f.src = '/f2'")
    expect(read('f.contentDocument.title')).to eq('new')
    run('window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:/f2', 'forEach:old:/f2'])
  end

  it "runs a removed frame's promise reaction alone" do
    frame_at_f1
    run('f.remove(); window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:blank', 'forEach:old:blank', 'then:old:blank'])
  end

  # A Location whose browsing context is gone reads about:blank, its origin opaque, its navigations doing nothing (HTML:
  # its relevant Document null, its url "about:blank otherwise"; WPT the-location-interface/no-browsing-context.window.js)
  # — a removed frame's, a frame's inside it, a closed pop-up's. Not a frame's inside a document its parent's navigation
  # left, whose own URL WPT opening-the-input-stream/url.window.js reads. Chrome 159 and Firefox 162, measured 2026-12-22:
  #   removed, inside a removed one, closed — C: the old URL; F: ''
  #   inside a document its parent's navigation left — C, F: its own URL
  it 'reads about:blank through a Location whose browsing context is gone' do
    gone = "[loc.href, loc.origin, loc.pathname, (loc.assign('/f2'), loc.href)]"
    frame_at_f1
    run('window.loc = f.contentWindow.location; f.remove()')
    expect(read(gone)).to eq(%w[about:blank null blank about:blank])
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/nest' }))")
    expect(read('f.contentWindow.frames[0]?.document.title')).to eq('old')
    run('window.loc = f.contentWindow.frames[0].location; f.remove()')
    expect(read(gone)).to eq(%w[about:blank null blank about:blank])
    run("window.p = open('/f1', 'pw')")
    expect(read('p.document.title')).to eq('old')
    run('window.loc = p.location; p.close()')
    read('new Promise((resolve) => setTimeout(resolve, 50))')
    expect(read(gone)).to eq(%w[about:blank null blank about:blank])
  end

  # (…until that navigable goes too: its frame removed, the browsing context is null)
  it 'reads its own URL through the Location of a frame inside a document its parent navigated away from' do
    session.visit '/'
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/nest' }))")
    expect(read('f.contentWindow.frames[0]?.document.title')).to eq('old')
    run("window.loc = f.contentWindow.frames[0].location; f.src = '/f2'")
    expect(read('f.contentDocument.title')).to eq('new')
    expect(read('loc.pathname')).to eq('/f1')
    run('f.remove()')
    expect(read('loc.pathname')).to eq('blank')
  end

  it "throws a SecurityError for a Location held of a frame gone on to another origin", :every_host_local do
    session.visit 'http://a.test/'
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/f1' }))")
    expect(read('f.contentDocument.title')).to eq('old')
    run("window.loc = f.contentWindow.location; f.src = 'http://b.test/f2'")
    read('new Promise((resolve) => setTimeout(resolve, 50))')
    expect(read('f.contentDocument')).to be_nil
    expect(read("(() => { try { return loc.href; } catch (e) { return e.name; } })()")).to eq('SecurityError')
  end

  # (…and the gate the bindings ask before a callback's realm goes back to none at a page of no frame: no word stays set)
  it 'asks nothing of a later page once the realms retired are gone', :engine_global do
    frame_at_f1
    run('f.remove()')
    expect(read('__dom.retiredRealms[0]')).to be > 0
    session.visit '/f2'
    expect(read('__dom.retiredRealms[0]')).to eq(0)
  end

  it "runs none of a navigated pop-up's as a callback, and reads the URL it went on to" do
    session.visit '/'
    run("window.p = open('/f1', 'pw')")
    expect(read('p.document.title')).to eq('old')
    run("window.w0 = { mk: p.mk, obj: p.obj, ops: p.ops }; p.location = '/f2'")
    expect(read('p.document.title')).to eq('new')
    run('window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:/f2', 'forEach:old:/f2'])
  end

  # (…the page's realm number its next document's too: its old function reads an empty document, CLAUDE.md's gap)
  it "runs none of a page's it navigated away from as a callback of a pop-up's" do
    session.visit '/top'
    run("window.p = open('/', 'holder'); p.addEventListener('load', () => { p.w0 = { mk, obj, ops }; })")
    holder = session.windows.last
    expect(session.within_window(holder) { read('typeof w0.mk') }).to eq('function')
    session.visit '/f2'
    session.within_window(holder) do
      run('window.log = exercise(w0)')
      expect(log_after).to eq(['direct::/f2', 'forEach::/f2'])
    end
  end

  it "runs a live frame's as a callback, reading its own URL" do
    frame_at_f1
    run('window.log = exercise(w0)')
    expect(log_after).to contain_exactly(
      'direct:old:/f1', 'listener:old:/f1', 'handleEvent:old:/f1', 'once:old:/f1', 'onclick:old:/f1', 'setTimeout:old:/f1',
      'queueMicrotask:old:/f1', 'requestAnimationFrame:old:/f1', 'MutationObserver:old:/f1', 'then:old:/f1', 'forEach:old:/f1',
      'bound:old:/f1', 'proxy:old:/f1', 'requestIdleCallback:old:/f1', 'dispatchEvent', 'push', 'pushMicrotask', 'pushObserver'
    )
  end

  # A NodeFilter of such a document is not called but thrown at — the traverser of its own realm too, which a removed
  # frame's iterator is, read by the page (Chrome 159 an `Error`, Firefox 162 a NotSupportedError; Web IDL says nothing
  # yet, whatwg/webidl#993: a NotSupportedError here, as Firefox's). Measured 2026-12-22: removed / navigated / the frame's own iterator — C:
  # Error, F: NotSupportedError, the filter called in neither.
  it "throws at a NodeFilter of a removed or navigated frame's, the frame's own iterator too" do
    frame_at_f1
    run(<<~JS)
      window.traverse = (it) => { try { it.nextNode(); return 'none'; } catch (e) { return e.name; } };
      window.fw = f.contentWindow;
      fw.eval('window.filter = () => { window.called = true; return 1; }');
      window.own = fw.document.createNodeIterator(fw.document, NodeFilter.SHOW_ALL, fw.filter);
      window.held = fw.filter;
      f.remove();
      window.got = [traverse(own), traverse(document.createNodeIterator(document.body, NodeFilter.SHOW_ALL, held)), !!fw.called];
    JS
    expect(read('got')).to eq(['NotSupportedError', 'NotSupportedError', false])
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/f1' }))")
    expect(read('f.contentDocument.title')).to eq('old')
    run("window.held = f.contentWindow.mk('x', []); f.src = '/f2'")
    expect(read('f.contentDocument.title')).to eq('new')
    expect(read('traverse(document.createNodeIterator(document.body, NodeFilter.SHOW_ALL, held))')).to eq('NotSupportedError')
  end

  # (…its active flag asked first, DOM "filter" step 1: a filter that removes its own frame and traverses again)
  it 'refuses a filter that traverses again before asking whether its realm is retired' do
    frame_at_f1
    run(<<~JS)
      const fw = f.contentWindow;
      fw.eval(`window.filter = (() => {
        const top = parent;
        return () => { top.f.remove(); try { top.own.nextNode(); } catch (e) { top.again = e.name; } return 1; };
      })()`);
      window.own = document.createNodeIterator(document.body, NodeFilter.SHOW_ALL, fw.filter);
      own.nextNode();
    JS
    expect(read('again')).to eq('InvalidStateError')
  end

  # A lock's callback of such a document is not called: the request rejected and its lock let go (Chrome 159 an `Error`,
  # Firefox 162 a NotSupportedError — measured 2026-12-22, the lock granted at once and after a wait, of a removed frame's
  # and of a navigated one's; a NotSupportedError here, as a NodeFilter's).
  it "calls no lock callback of a removed frame's, and lets its lock go" do
    frame_at_f1
    run(<<~JS)
      window.locked = [];
      window.cb = f.contentWindow.mk('lock', locked);
      navigator.locks.request('held', () => new Promise((resolve) => { window.release = resolve; }));
    JS
    expect(read('typeof release')).to eq('function')
    run(<<~JS)
      window.answers = [];
      const note = (p) => p.then(() => answers.push('ok'), (e) => answers.push(e.name));
      note(navigator.locks.request('held', cb));
      f.remove();
      note(navigator.locks.request('free', cb));
      note(navigator.locks.request('held', { ifAvailable: true }, cb));
      release();
    JS
    read('new Promise((resolve) => setTimeout(resolve, 20))')
    expect(read('[locked, answers]')).to eq([[], %w[NotSupportedError NotSupportedError NotSupportedError]])
    run('navigator.locks.query().then((q) => { window.left = q.held.length + q.pending.length; })')
    expect(read('left')).to eq(0)
  end

  # A stream's underlying source, sink and transformer, and a queuing strategy's `size`, of such a document are not called
  # but refused as they are invoked, each refusal what a throw of the callback's would be: `start` the constructor's
  # exception, `size` the enqueue's, the rest a rejection that errors the stream. Chrome 159 and Firefox 162, measured
  # 2026-12-22, the callbacks a removed frame's, the streams the page's (made before the removal, used after; `start` after):
  #   pull, cancel, write, close, abort, transform, flush — C: rejected, an `Error`; F: rejected, a NotSupportedError (its
  #     write's rejection errors no stream: the writer's `closed` and the readable's read stay pending)
  #   size — C, F: thrown by `enqueue`; a constructor handed it, calling it not, constructs
  #   start — C: called, the stream constructed; F: the constructor throws a NotSupportedError
  #   a transformer's cancel — C, F: never called, a live frame's either (`readable.cancel()` fulfils)
  # A NotSupportedError here, as a NodeFilter's and a lock's (dom-exception.js `retiredCallbackError`).
  it "calls no underlying source, sink, transformer or size callback of a removed frame's" do
    frame_at_f1
    run(<<~JS)
      window.called = [];
      const fw = f.contentWindow;
      fw.eval(`window.object = (log, names) => {
        const o = {};
        for (const n of names) o[n] = function () { log.push(n); if (n === 'size') return 1; };
        return o;
      }`);
      const make = (names) => fw.object(called, names);
      window.made = {
        source: new ReadableStream(make(['pull', 'cancel']), { highWaterMark: 0 }),
        cancelled: new ReadableStream(make(['cancel'])),
        sink: new WritableStream(make(['write'])),
        closed: new WritableStream(make(['close'])),
        aborted: new WritableStream(make(['abort'])),
        transform: new TransformStream(make(['transform'])),
        flushed: new TransformStream(make(['flush'])),
        transformCancelled: new TransformStream(make(['cancel'])),
        sized: new ReadableStream({ start(c) { window.sizedController = c; } }, { highWaterMark: 5, size: make(['size']).size })
      };
      window.start = make(['start']);
    JS
    run(<<~JS)
      f.remove();
      window.answers = [];
      const note = (label, p) => p.then(() => answers.push(label + ' ok'), (e) => answers.push(label + ' ' + e.name));
      const tw = made.transform.writable.getWriter();
      note('pull', made.source.getReader().read());
      note('cancel', made.cancelled.cancel());
      note('write', made.sink.getWriter().write('a'));
      note('close', made.closed.close());
      note('abort', made.aborted.abort());
      note('transform', tw.write('b'));
      made.transform.readable.getReader().read().catch(() => {});
      note('flush', made.flushed.writable.close());
      note('transformer cancel', made.transformCancelled.readable.cancel());
      try { sizedController.enqueue('c'); answers.push('size ok'); } catch (e) { answers.push('size ' + e.name); }
      try { new ReadableStream(start); answers.push('start ok'); } catch (e) { answers.push('start ' + e.name); }
    JS
    read('new Promise((resolve) => setTimeout(resolve, 20))')
    expect(read('called')).to eq([])
    expect(read('answers.sort()')).to eq([
      'abort NotSupportedError',
      'cancel NotSupportedError',
      'close NotSupportedError',
      'flush NotSupportedError',
      'pull NotSupportedError',
      'size NotSupportedError',
      'start NotSupportedError',
      'transform NotSupportedError',
      'transformer cancel NotSupportedError',
      'write NotSupportedError'
    ])
  end

  # A pipe of a removed frame's realm is aborted as its signal is, the signal followed by an abort algorithm as Streams'
  # pipe follows it, not by a listener of the frame's skipped as a callback (Firefox 162 aborts it too, its promise
  # rejected; Chrome 159 settles nothing of a detached context's, measured 2026-12-22). Neither the sink's `abort` nor the
  # source's `cancel` is called — refused as callbacks of the frame's, the pipe rejected with the refusal (Firefox's a
  # NotSupportedError, as here: dom-exception.js `retiredCallbackError`).
  it "aborts a removed frame's pipe as its signal aborts" do
    frame_at_f1
    run(<<~JS)
      window.piped = [];
      const fw = f.contentWindow;
      fw.eval(`window.pipe = (signal, log) => {
        const source = new ReadableStream({ pull() {}, cancel() { log.push('cancel'); } });
        const sink = new WritableStream({ abort() { log.push('abort'); } });
        source.pipeTo(sink, { signal }).catch((e) => log.push(e.name));
      }`);
      window.controller = new AbortController();
      fw.pipe(controller.signal, piped);
    JS
    read('new Promise((resolve) => setTimeout(resolve, 20))')
    run('f.remove(); controller.abort()')
    read('new Promise((resolve) => setTimeout(resolve, 20))')
    expect(read('piped')).to eq(['NotSupportedError'])
  end
end
