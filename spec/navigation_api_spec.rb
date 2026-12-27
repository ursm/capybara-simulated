# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML's Navigation API (`navigation`, `NavigateEvent`, `pageswap`), on the session history the driver's own navigations go
# through. What each example expects is what Chrome 159 and Firefox 162 both do (2026-12-27), unless it says otherwise.
RSpec.describe 'the Navigation API' do
  let(:pages) { {} }
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      requests << "#{env['REQUEST_METHOD']} #{env['PATH_INFO']}"
      body = pages.fetch(env['PATH_INFO'], '')
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><script>
        window.log = (...a) => sessionStorage.log = JSON.stringify([...JSON.parse(sessionStorage.log || '[]'), a.length > 1 ? a : a[0]]);
        window.path = (url) => url && url.replace(location.origin, '');
      </script><body><h1>#{env['PATH_INFO']}</h1>#{body}"]]
    })
  }

  def log = session.evaluate_script("JSON.parse(sessionStorage.log || '[]')")
  def run(script) = session.execute_script(script)
  # …what a script's promise comes to.
  def await(script) = session.evaluate_async_script("const done = arguments[arguments.length - 1]; (async () => { #{script} })().then(done, (e) => done(`${e.name}`))")

  # Its listeners log each `navigate` event of the page as [type, URL, within the document, by the user, its element's id].
  LOG_NAVIGATIONS = <<~JS
    navigation.addEventListener('navigate', (e) => log(e.navigationType, path(e.destination.url), e.destination.sameDocument, e.userInitiated, e.sourceElement && e.sourceElement.id));
  JS

  it 'tells a page of each navigation of it, whatever begins it' do
    pages['/'] = '<a id="link" href="/next">link</a> <a id="hash" href="#h">hash</a> <form id="form" method="post" action="/posted"><button id="button">send</button></form>'
    session.visit '/'
    run "#{LOG_NAVIGATIONS} navigation.addEventListener('navigate', (e) => { if (!e.destination.sameDocument) e.preventDefault() })"
    session.click_link 'hash'
    run "history.pushState(null, '', '/pushed')"
    run "history.replaceState(null, '', '/')"
    run "location.href = '/next'"
    run 'location.reload()'
    session.click_link 'link'
    session.click_button 'send'
    expect(log).to eq([
      ['push', '/#h', true, true, 'hash'],
      ['push', '/pushed', true, false, nil],
      ['replace', '/', true, false, nil],
      ['push', '/next', false, false, nil],
      ['reload', '/', false, false, nil],
      ['push', '/next', false, true, 'link'],
      ['push', '/posted', false, true, 'button']
    ])
    # (…each to another document canceled: none requested)
    expect([session.current_path, requests]).to eq(['/', ['GET /']])
  end

  it 'waits for the handlers of an intercepted navigation, as for any other work of the page' do
    pages['/'] = <<~HTML
      <a href="/next">next</a><main></main>
      <script>
        navigation.addEventListener('navigate', (e) => {
          e.intercept({ async handler() {
            const text = await (await fetch(e.destination.url)).text();
            await new Promise((r) => setTimeout(r, 300));
            document.querySelector('main').textContent = `client ${text.match(/h1>(.*?)</)[1]}`;
          } });
        });
        navigation.addEventListener('navigatesuccess', () => log('success'));
      </script>
    HTML
    session.visit '/'
    session.click_link 'next'
    expect(session).to have_css('main', text: 'client /next')
    expect([session.current_path, log, requests]).to eq(['/next', ['success'], ['GET /', 'GET /next']])
    # …and the user's own back and forward, which such a page answers itself.
    session.go_back
    expect(session).to have_css('main', text: 'client /')
    expect(session.current_path).to eq('/')
    session.go_forward
    expect(session).to have_css('main', text: 'client /next')
    expect(session.evaluate_script('navigation.currentEntry.index')).to eq(1)
  end

  it 'lists the entries of the page, across the documents of its origin' do
    session.visit '/a'
    session.visit '/b'
    run "history.pushState({ classic: 1 }, '', '/c')"
    run "navigation.updateCurrentEntry({ state: { kept: 1 } })"
    entries = 'navigation.entries().map((e) => [path(e.url), e.index, e.sameDocument])'
    expect(session.evaluate_script(entries)).to eq([['/a', 0, false], ['/b', 1, true], ['/c', 2, true]])
    session.go_back
    session.go_back
    expect(session.evaluate_script(entries)).to eq([['/a', 0, true], ['/b', 1, false], ['/c', 2, false]])
    expect(session.evaluate_script('[navigation.canGoBack, navigation.canGoForward, navigation.activation.navigationType, path(navigation.activation.from.url)]')).to eq([false, true, 'traverse', '/b'])
    run 'navigation.traverseTo(navigation.entries()[2].key)'
    expect(session.current_path).to eq('/c')
    expect(session.evaluate_script('[navigation.currentEntry.getState(), history.state]')).to eq([{'kept' => 1}, {'classic' => 1}])
    # (…a refresh keeping them)
    session.refresh
    expect(session.evaluate_script('[navigation.currentEntry.getState(), navigation.activation.navigationType]')).to eq([{'kept' => 1}, 'reload'])
  end

  it 'settles the promises of navigate(), back() and reload()' do
    session.visit '/'
    expect(await("const { committed, finished } = navigation.navigate('#one', { state: 7, info: 'i' }); return [(await committed) === navigation.currentEntry, (await finished).getState(), path(location.href)];")).to eq([true, 7, '/#one'])
    expect(await('await navigation.back().finished; return path(location.href);')).to eq('/')
    expect(await('await navigation.back().finished;')).to eq('InvalidStateError')
    expect(await("navigation.onnavigate = (e) => e.preventDefault(); await navigation.navigate('/x').committed;")).to eq('AbortError')
    expect(await("navigation.onnavigate = (e) => e.intercept({ handler: () => Promise.reject(new RangeError('no')) }); await navigation.reload().finished;")).to eq('RangeError')
    expect(requests).to eq(['GET /'])
  end

  it 'gives an intercepted navigation no classic history state' do
    # HTML keeps the current entry's: a reload's Firefox 162 does too, Chrome 159 none.
    session.visit '/'
    result = await(<<~JS)
      navigation.onnavigate = (e) => { if (e.info) e.intercept() };
      const states = [];
      for (const go of [() => navigation.navigate('#a', { info: 1 }), () => navigation.navigate('#b', { info: 1, history: 'replace' }), () => navigation.reload({ info: 1 })]) {
        history.replaceState('kept', '');
        await go().finished;
        states.push(history.state);
      }
      return states;
    JS
    expect(result).to eq([nil, nil, 'kept'])
  end

  it 'takes a precommit handler, which may redirect the navigation' do
    session.visit '/'
    result = await(<<~JS)
      navigation.onnavigate = (e) => e.intercept({
        precommitHandler: async (controller) => { log(path(location.href)); controller.redirect('/there') },
        handler: async () => log(path(location.href))
      });
      await navigation.navigate('/here').finished;
      return path(location.href);
    JS
    expect([result, log, requests]).to eq(['/there', ['/', '/there'], ['GET /']])
  end

  # (…what a script awaits goes on, though the form's submission is the host's to make)
  it 'tells the page of the forms its scripts submit' do
    pages['/'] = '<form id="form"><button id="button" name="b" value="1">send</button></form>'
    session.visit '/'
    result = await(<<~JS)
      for (const go of [() => form.requestSubmit(button), () => button.click(), () => { form.method = 'post'; form.submit() }]) {
        const done = new Promise((r) => navigation.onnavigatesuccess = r);
        navigation.onnavigate = (e) => { log(e.navigationType, path(e.destination.url), e.sourceElement.id, !!e.formData); e.intercept() };
        go();
        await done;
      }
    JS
    # (…the second to the URL the page is at, whose entry Firefox 162 then replaces, as HTML has it, and Chrome 159 does not)
    expect([result, log, requests]).to eq([
      nil,
      [['push', '/?b=1', 'button', false], ['push', '/?b=1', 'button', false], ['push', '/?b=1', 'form', true]],
      ['GET /']
    ])
  end

  it 'tells a frame of what navigates it, its attributes too' do
    pages['/'] = '<iframe id="frame" name="inner" src="/f"></iframe><a id="link" target="inner" href="/f?link">link</a>'
    session.visit '/'
    run <<~JS
      frame.contentWindow.navigation.onnavigate = (e) => {
        log(e.navigationType, path(e.destination.url), e.cancelable, e.canIntercept, e.sourceElement && e.sourceElement.id);
        if (!e.destination.sameDocument) e.preventDefault();
      };
      frame.src = '/f?src';
      log('after');
      frame.src = '/f#hash';
    JS
    session.click_link 'link'
    run "frame.srcdoc = 'doc'"
    expect(log).to eq([
      ['push', '/f?src', true, true, nil],
      'after',
      ['push', '/f#hash', true, true, nil],
      ['push', '/f?link', true, true, 'link'],
      ['push', 'about:srcdoc', true, false, nil]
    ])
    expect(session.evaluate_script('path(frame.contentWindow.location.href)')).to eq('/f#hash')
  end

  it 'refuses a traversal its top-level document cancels to the frame that asked for it' do
    pages['/'] = '<iframe id="frame" src="/f"></iframe>'
    session.visit '/'
    result = await(<<~JS)
      const inner = frame.contentWindow.navigation;
      await inner.navigate('#').finished;
      await navigation.navigate('#').finished;
      navigation.onnavigate = (e) => e.preventDefault();
      inner.onnavigate = () => log('told');
      const { committed, finished } = inner.traverseTo(inner.entries()[0].key);
      const reasons = await Promise.all([committed, finished].map((p) => p.catch((e) => e.name)));
      return [...reasons, navigation.currentEntry.index, inner.currentEntry.index];
    JS
    # (…the frame's entry two steps back and one: the nearest step it is at takes the page back too)
    expect([result, log]).to eq([['AbortError', 'AbortError', 1, 1], []])
  end

  it 'fires pageswap as a page goes on to another, before its pagehide' do
    pages['/'] = pages['/next'] = <<~HTML
      <script>
        addEventListener('pageswap', ({ activation: a, viewTransition }) => log('swap', a.navigationType, path(a.entry.url), a.entry.index, a.from === navigation.currentEntry, viewTransition));
        addEventListener('pagehide', () => log('hide'));
      </script>
    HTML
    session.visit '/'
    session.refresh
    run "location.href = '/next'"
    session.go_back
    expect(log).to eq([
      ['swap', 'reload', '/', 0, true, nil], 'hide',
      ['swap', 'push', '/next', -1, true, nil], 'hide',
      ['swap', 'traverse', '/', 0, true, nil], 'hide'
    ])
  end

  it 'goes on to a navigation planned before one a listener cancels' do
    # HTML's ongoing navigation is the later one by then.
    session.visit '/'
    run "navigation.onnavigate = (e) => { if (e.destination.url.endsWith('/c')) e.preventDefault() }; location.href = '/b'; location.href = '/c'"
    expect(session).to have_current_path('/b')
  end

  it 'moves the page within its document before it tells a frame of its own move' do
    pages['/'] = '<iframe id="frame" src="/f"></iframe>'
    session.visit '/'
    run "history.pushState(1, '', '/?1'); frame.contentWindow.history.pushState(2, '', '/f?1')"
    run <<~JS
      for (const [name, w] of [['page', window], ['frame', frame.contentWindow]]) {
        w.navigation.onnavigate = (e) => log(name, 'navigate', path(e.destination.url));
        w.onpopstate = () => log(name, 'popstate', w.location.pathname + w.location.search);
      }
      history.go(-2);
    JS
    expect(session).to have_current_path('/', url: false)
    expect(log).to eq([['page', 'navigate', '/'], ['page', 'popstate', '/'], ['frame', 'navigate', '/f'], ['frame', 'popstate', '/f']])
  end

  it 'scrolls to where the entry of an intercepted traversal was left, whatever its scroll restoration mode' do
    # …one nobody intercepts by the mode it had as the traversal began, whatever `popstate` makes of it.
    pages['/'] = '<div style="height: 5000px"></div>'
    session.visit '/'
    run "history.scrollRestoration = 'manual'; history.pushState(1, '', '#1'); scrollTo(0, 900); history.pushState(2, '', '#2'); scrollTo(0, 0)"
    run "onpopstate = () => { history.scrollRestoration = 'auto' }"
    session.go_back
    expect(session.evaluate_script('scrollY')).to eq(0)
    run "history.scrollRestoration = 'manual'; scrollTo(0, 900); onpopstate = null; navigation.onnavigate = (e) => e.intercept()"
    run "history.pushState(3, '', '#3'); scrollTo(0, 0)"
    await 'await navigation.back().finished'
    expect(session.evaluate_script('scrollY')).to eq(900)
    # …but where the handler has scrolled the page itself.
    run "history.pushState(4, '', '#4'); scrollTo(0, 0); navigation.onnavigate = (e) => e.intercept({ async handler() { await new Promise((r) => setTimeout(r, 30)); scrollTo(0, 33) } })"
    await 'await navigation.back().finished'
    expect(session.evaluate_script('scrollY')).to eq(33)
  end

  it "says a visit of a fragment is the user's, and keeps the state of an entry reloaded" do
    # Firefox says the visit is not.
    session.visit '/'
    run LOG_NAVIGATIONS
    session.visit '/#x'
    expect(log).to eq([['push', '/#x', true, true, nil]])
    run 'navigation.updateCurrentEntry({ state: 1 }); navigation.reload({ state: 8 })'
    expect(session.evaluate_script('navigation.currentEntry.getState()')).to eq(1)
  end

  it 'keeps to itself what a page sets on Object.prototype' do
    session.visit '/'
    run "for (const name of ['url', 'type', 'state', 'tracker', 'handlers', 'index', 'step']) Object.defineProperty(Object.prototype, name, { get() {}, set() { log(name) }, configurable: true })"
    expect(await("navigation.onnavigate = (e) => e.intercept({ __proto__: null, async handler() {} }); await navigation.navigate('/x').finished; return location.pathname")).to eq('/x')
    expect(log).to eq([])
  end

  it "says a page's refresh to its own URL reloads it" do
    # HTML's is a `replace`.
    pages['/'] = "<script>#{LOG_NAVIGATIONS} navigation.onnavigate = (e) => e.preventDefault();</script><meta http-equiv=\"refresh\" content=\"0\">"
    session.visit '/'
    expect(session).to have_css('h1')
    expect([log, requests]).to eq([[['reload', '/', false, false, nil]], ['GET /']])
  end

  it 'goes nowhere to a file of the machine' do
    # HTML makes a network error's document of it.
    session.visit '/'
    run "#{LOG_NAVIGATIONS} location.href = 'file:///etc/hosts'"
    expect(await("await navigation.navigate('file:///etc/hosts').committed")).to eq('AbortError')
    run "const form = document.createElement('form'); form.action = 'file:///etc/hosts'; document.body.append(form); form.submit()"
    expect([session.current_path, log]).to eq(['/', []])
  end

  # …nor a frame of it, nor a window made for it: no document but the one that is there, no `load`, no request (Chrome 159
  # and Firefox 162, 2026-12-27, but that `open()` throws in Firefox, where HTML has it return null).
  it 'shows none of one in a frame or in a new window' do
    pages['/'] = '<iframe src="file:///etc/hosts" onload="log(\'load\')"></iframe><iframe name="there" src="/f"></iframe>' \
                 '<a href="file:///etc/hosts" target="_blank">new</a>'
    session.visit '/'
    expect(session.evaluate_script("open('file:///etc/hosts')")).to be_nil
    run "for (const f of document.querySelectorAll('iframe')) f.src = 'file:///etc/hosts?2'"
    session.click_link 'new'
    expect(session.evaluate_script('[frames[0].location.href, frames[1].location.pathname]')).to eq(['about:blank', '/f'])
    expect([log, session.windows.size, requests]).to eq([[], 1, ['GET /', 'GET /f']])
  end

  it "goes to one from a file's own frame, whose document has no URL of its own" do
    pages['/d/x.html'] = '<iframe id="frame" srcdoc="<a href=y.html>next</a>"></iframe>'
    session.visit 'file:///d/x.html'
    session.within_frame 'frame' do
      session.click_link 'next'
      expect(session).to have_css('h1', text: '/d/y.html')
    end
  end

  it "fires a frame's pageshow once its container's load is over" do
    # HTML's is the other way round.
    pages['/'] = '<iframe src="/f" onload="log(\'container load\')"></iframe><script>onload = () => log("load"); onpageshow = () => log("pageshow")</script>'
    pages['/f'] = '<script>onload = () => parent.log("frame load"); onpageshow = () => parent.log("frame pageshow")</script>'
    session.visit '/'
    expect(log).to eq(['frame load', 'container load', 'frame pageshow', 'load', 'pageshow'])
    run "frames[0].location = '/f?2'"
    expect(session).to have_css('h1')
    expect(log.last(3)).to eq(['frame load', 'container load', 'frame pageshow'])
  end

  it "lists the entries of a frame's document whose Window its initial about:blank had" do
    pages['/'] = "<iframe id=\"frame\" src=\"/f\"></iframe><script>const n = frame.contentWindow.navigation; log(n.entries().length); n.navigate('/g'); frame.onload = () => log(n === frame.contentWindow.navigation, path(n.currentEntry?.url), n.entries().length)</script>"
    session.visit '/'
    expect(log).to eq([0, [true, '/g', 1]])
  end

  it "keeps a frame's pageshow to its own document" do
    # (…none of the initial about:blank for a listener the page adds, and one of a document whose `load` navigates its frame)
    pages['/f'] = '<script>onload = () => { parent.frame.src = "/g" }; onpageshow = () => parent.log("pageshow /f")</script>'
    session.visit '/'
    run <<~JS
      window.frame = document.createElement('iframe');
      frame.src = '/f';
      document.body.append(frame);
      frame.contentWindow.addEventListener('pageshow', () => log(`listener ${frame.contentWindow.location.pathname}`));
    JS
    expect(session.evaluate_async_script('setTimeout(() => arguments[0](frame.contentWindow.location.pathname), 300)')).to eq('/g')
    expect(log).to match_array(['pageshow /f', 'listener /f'])
  end

  # …the entries and events of a page's own, as before, where it never reads `navigation`.
  it 'keeps nothing for a page that never reads it' do
    session.visit '/'
    run "history.pushState({ n: 1 }, '', '/one'); addEventListener('popstate', (e) => log(e.state))"
    session.go_back
    expect([session.current_path, log]).to eq(['/', [nil]])
    expect(session.evaluate_script('[navigation.entries().length, navigation.currentEntry.index]')).to eq([2, 0])
  end
end
