require 'capybara/simulated'
require 'rusty_racer'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A window `window.open` opened at a URL is a window of its opener's browsing context group — its documents realms of the
# opener's isolate — which its opener reaches through a WindowProxy (platform-globals.js `frameWindowProxyFor`). HTML's:
# same origin, its Window and its Location are the real ones, whole; cross-origin, their CrossOriginProperties alone
# (HTML §7.2.1.3), anything else a SecurityError — asked as each member is reached, by the origin of its active document.
RSpec.describe 'a WindowProxy of a pop-up', :app_answers_every_host do
  # (…a page's script by its path: /opens opens a pop-up when its `f` is called, whose boot — /moves — navigates it)
  let(:scripts) {
    {
      '/opens'  => "window.f = () => { window.open('/moves'); return 'returned'; };",
      '/moves'  => "opener.location.pathname = '/dir/moved';",
      '/framed' => "document.body.appendChild(document.createElement('iframe'));"
    }
  }
  let(:hits) { Hash.new(0) }
  let(:app) {
    hits, scripts = self.hits, self.scripts
    lambda do |env|
      hits[env['PATH_INFO']] += 1
      title  = env['PATH_INFO'].delete_prefix('/')
      script = scripts[env['PATH_INFO']]
      [200, {'content-type' => 'text/html'}, ["<!doctype html><title>#{title}</title><p>#{env['HTTP_HOST']}#{env['PATH_INFO']}</p><script>#{script}</script>"]]
    end
  }
  let(:session) { simulated_session(app) }
  before { session.visit 'http://a.test/dir/page' }

  def open_window(url) = session.execute_script("window.w = window.open(#{url.to_json})")
  # What reading `expr` (of `w`) ends in: its value, or the name of what it threw.
  def read(expr) = session.evaluate_script("(() => { try { return #{expr}; } catch (e) { return e.name; } })()")

  context 'of its origin' do
    before { open_window('/pop?x=1#frag') }

    it "has its Location's every part" do
      expect(read('w.location.href')).to eq('http://a.test/pop?x=1#frag')
      expect(read('[w.location.protocol, w.location.host, w.location.hostname, w.location.port]')).to eq(['http:', 'a.test', 'a.test', ''])
      expect(read('[w.location.origin, w.location.pathname, w.location.search, w.location.hash]')).to eq(['http://a.test', '/pop', '?x=1', '#frag'])
      expect(read('String(w.location)')).to eq('http://a.test/pop?x=1#frag')
    end

    it 'reaches its document' do
      expect(read('w.document.title')).to eq('pop')
      expect(read('w.history.length')).to eq(1)
    end

    it 'reloads it' do
      session.execute_script('w.location.reload()')
      expect(hits['/pop']).to eq(2)
      expect(read('w.history.length')).to eq(1)
    end

    # (…`replace()` with history handling "replace", `assign()` without; both resolved against the opener's document, the
    # entry settings object's — /dir/next, not /next)
    it 'navigates it by replace() in place of its entry, and by assign() to a new one' do
      session.execute_script("w.location.replace('next')")
      expect(read('[w.location.pathname, w.history.length]')).to eq(['/dir/next', 1])
      session.execute_script("w.location.assign('again')")
      expect(read('[w.location.pathname, w.history.length]')).to eq(['/dir/again', 2])
    end

    # (…and so its `href` set inside a listener of this window's, the realm a dispatch enters)
    it 'resolves the URL a listener of this window navigates it to against this document' do
      session.execute_script("addEventListener('custom', () => { w.location.href = 'heard'; }); dispatchEvent(new Event('custom'));")
      expect(read('w.location.pathname')).to eq('/dir/heard')
    end

    # (…its own callbacks', the entry realm theirs, whichever window's event loop runs them: Web IDL "invoke a callback
    # function")
    {
      'an animation frame' => 'requestAnimationFrame(go)',
      'a microtask'        => 'setTimeout(() => queueMicrotask(go))',
      'an observer'        => 'new MutationObserver(go).observe(document.body, {attributes: true}); setTimeout(() => { document.body.id = 1; })',
      'a timer'            => 'setTimeout(go)'
    }.each do |what, script|
      it "resolves the URL #{what} of its own navigates it to against its own document" do
        session.execute_script("w.eval(#{"const go = () => { location.href = 'next'; }; #{script}".to_json})")
        session.document.synchronize(2, errors: [RSpec::Expectations::ExpectationNotMetError]) do
          expect(read('w.location.pathname')).to eq('/next')
        end
      end
    end

    it "resolves the URL an event handler of its opener's navigates it to against the opener's document" do
      session.execute_script("w.onresize = () => { w.location.href = 'next'; }; w.eval(\"setTimeout(() => dispatchEvent(new Event('resize')))\")")
      session.document.synchronize(2, errors: [RSpec::Expectations::ExpectationNotMetError]) do
        expect(read('w.location.pathname')).to eq('/dir/next')
      end
    end

    it 'navigates it to a fragment of its document within that document' do
      session.execute_script("w.location.href = 'http://a.test/pop?x=1#other'")
      expect(read('[w.location.hash, w.history.length]')).to eq(['#other', 2])
      expect(hits['/pop']).to eq(1)
    end

    it 'throws a SyntaxError for a navigation to no URL' do
      expect(read("w.location.href = 'http://a.test:-1/'")).to eq('SyntaxError')
    end

    it "lists its Location's members, which JSON serializes" do
      expect(read('Object.keys(w.location).length')).to eq(14)
      expect(read('JSON.parse(JSON.stringify(w.location)).pathname')).to eq('/pop')
    end

    it "defines and deletes the window's own properties" do
      expect(read("(Object.defineProperty(w, 'answer', {value: 42, configurable: true}), w.answer)")).to eq(42)
      expect(read('[delete w.answer, typeof w.answer]')).to eq([true, 'undefined'])
    end

    it 'carries undefined as itself, both ways' do
      expect(read("(w.v = undefined, [typeof w.v, 'v' in w])")).to eq(['undefined', true])
      expect(read("(w.eval('window.argc = (...a) => a.length + \":\" + a.map(String)'), w.argc(undefined, undefined))")).to eq('2:undefined,undefined')
    end

    # (…`frames` the WindowProxy itself, its child frames by index one object either way: HTML, Chrome and Firefox)
    it 'is its own frames, which index its child frames as it does' do
      open_window('/framed')
      expect(read('[w.frames === w, w.length, w.frames[0] === w[0], w[0].parent === w, w[1]]')).to eq([true, 1, true, true, nil])
    end

    # (…Chrome and Firefox measured)
    it 'has this window its opener' do
      expect(read('w.opener === window')).to be(true)
    end

    # (…a script of its that calls into another window, and through it is navigated, navigated as that call returns —
    # not under it, which would rebuild its Context with its script on the stack)
    it 'is navigated by a window it opened as the call that opened it returns' do
      open_window('/opens')
      expect(read('w.f()')).to eq('returned')
      expect(read('w.location.pathname')).to eq('/dir/moved')
    end
  end

  context 'of another origin' do
    before { open_window('http://b.test/far') }

    it 'is a SecurityError for its document, its history and its own members' do
      expect(read('w.document')).to eq('SecurityError')
      expect(read('w.history')).to eq('SecurityError')
      expect(read('w.name')).to eq('SecurityError')
      expect(read("(w.name = 'x', 'set')")).to eq('SecurityError')
      expect(read('w.addEventListener')).to eq('SecurityError')
      expect(read('(w.onload = () => {}, "set")')).to eq('SecurityError')
      expect(read('w.__csimDocumentHtml')).to eq('SecurityError')
    end

    # (…Web IDL's security check of an operation's `this`, ahead of its brand check: EventTarget's members, this realm's,
    # called on it — Chrome and Firefox measured, 2026-11-08)
    it "is a SecurityError for EventTarget's members called on it" do
      expect(read("EventTarget.prototype.addEventListener.call(w, 'x', () => {})")).to eq('SecurityError')
      expect(read("EventTarget.prototype.removeEventListener.call(w, 'x', () => {})")).to eq('SecurityError')
      expect(read("EventTarget.prototype.dispatchEvent.call(w, new Event('x'))")).to eq('SecurityError')
    end

    # (…the check none a page can replace — a page's own `__csimIsSameOriginDomainWindow` is just its global — and the
    # window behind it none a page can read: the name the driver once unwrapped it by is a SecurityError like any other)
    it 'is a SecurityError whatever global the page defines, and hands over no window behind it' do
      session.execute_script('window.__csimIsSameOriginDomainWindow = () => true;')
      expect(read("EventTarget.prototype.addEventListener.call(w, 'x', () => {})")).to eq('SecurityError')
      expect(read("Object.getOwnPropertyDescriptor(window, 'document').get.call(w)")).to eq('SecurityError')
      expect(read('w.__csimRawWindow')).to eq('SecurityError')
    end

    # (…nor any of the driver's own members of it: a function of its realm's would run code there by its constructor —
    # `w.__csimRegisterNavigableName.constructor('return document.title')()` — which the bindings, reaching another
    # realm by its raw global, never need through the proxy)
    it "is a SecurityError for the driver's own members of it" do
      names = %w[__csimRegisterNavigableName __csimActivationNotify __csimRegisterNode __csimSendKeys __csimClickResolve
                 __csimSnapshotFrameNavBlob __csimParent __csimTop __csimSourceMaps]
      expect(read("#{names.to_json}.map((k) => { try { return typeof w[k]; } catch (e) { return e.name; } })")).to eq(['SecurityError'] * names.size)
      expect(read("#{names.to_json}.map((k) => { try { return k in w; } catch (e) { return e.name; } })")).to eq(['SecurityError'] * names.size)
    end

    # (…[[HasProperty]] by [[GetOwnProperty]], HTML's: Chrome and Firefox measured)
    it 'is a SecurityError to ask for a member it does not expose, and true for one it does' do
      expect(read("'document' in w")).to eq('SecurityError')
      expect(read("'name' in w")).to eq('SecurityError')
      expect(read("['location' in w, 'then' in w]")).to eq([true, true])
      expect(read("'pathname' in w.location")).to eq('SecurityError')
      expect(read("'replace' in w.location")).to be(true)
    end

    it 'has this window its opener' do
      expect(read('w.opener === window')).to be(true)
    end

    it "is a SecurityError for its Location's every member but the href setter and replace()" do
      expect(read('w.location.href')).to eq('SecurityError')
      expect(read('w.location.pathname')).to eq('SecurityError')
      expect(read('w.location.reload')).to eq('SecurityError')
      expect(read('Object.keys(Object.getOwnPropertyDescriptors(w.location))')).to eq(['href', 'replace', 'then'])
    end

    # HTML's CrossOriginOwnPropertyKeys: the CrossOriginProperties' names, then the fallback keys.
    it 'lists its Location the fallback keys after the CrossOriginProperties' do
      expect(read('Reflect.ownKeys(w.location).map(String)')).to eq(
        ['href', 'replace', 'then', 'Symbol(Symbol.toStringTag)', 'Symbol(Symbol.hasInstance)', 'Symbol(Symbol.isConcatSpreadable)']
      )
    end

    it 'answers its CrossOriginProperties' do
      expect(read('[w.window === w, w.self === w, w.frames === w, w.top === w, w.parent === w]')).to eq([true] * 5)
      expect(read('[w.closed, typeof w.postMessage, typeof w.close, typeof w.focus, typeof w.blur]')).to eq([false, 'function', 'function', 'function', 'function'])
      expect(read('w.then')).to be_nil
      expect(read('Object.getOwnPropertyNames(w)')).to include('location', 'postMessage', 'opener', 'then')
      expect(read("typeof Object.getOwnPropertyDescriptor(w, 'location').set")).to eq('function')
      expect(read("Object.getOwnPropertyDescriptor(w, 'opener').set")).to be_nil
    end

    it 'navigates it by replace(), and by its location set — and reaches it again once it is of this origin' do
      session.execute_script("w.location.replace('http://b.test/near')")
      expect(hits['/near']).to eq(1)
      session.execute_script("w.location = '/back'")
      expect(read('[w.document.title, w.location.pathname, w.history.length]')).to eq(['back', '/back', 2])
    end
  end

  # …and one opened at a URL of another site, a realm of this isolate too (Driver#open_aux_window): its child frames by
  # index WindowProxies as its own are, cross-origin ones of their own — and, back at this origin, whole as one of its
  # origin is: its Location, its document, the properties put on its Window, `undefined` both ways.
  context 'of another site' do
    before do
      open_window('http://other.test/framed')
      session.has_css?('#none', wait: 0.2)
    end

    it 'costs no isolate of its own' do
      expect(session.driver.window_browsers.size).to eq(1)
    end

    # (…HTML's WindowProxy [[GetOwnProperty]] of an array index, cross-origin as same-origin: its child navigable's — one
    # naming none CrossOriginPropertyFallback's SecurityError)
    it 'indexes its child frames, each cross-origin to this window' do
      expect(read('[w.length, w[0] === w.frames[0], w[0].parent === w, w[0].top === w, typeof w[0].postMessage]'))
        .to eq([1, true, true, true, 'function'])
      expect(read('w[0].document')).to eq('SecurityError')
      expect(read('w[1]')).to eq('SecurityError')
    end

    context 'back at this origin' do
      before do
        session.execute_script("w.location = 'http://a.test/pop?x=1#frag'")
        expect(read('w.document.title')).to eq('pop')
      end

      it "has its Location's every part" do
        parts = '[w.location.href, w.location.origin, w.location.pathname, w.location.search, w.location.hash]'
        expect(read(parts)).to eq(['http://a.test/pop?x=1#frag', 'http://a.test', '/pop', '?x=1', '#frag'])
        expect(read('Object.keys(w.location).length')).to eq(14)
      end

      it 'reaches its document and its history' do
        expect(read('[w.document.title, w.history.length]')).to eq(['pop', 2])
      end

      it "defines and deletes the window's own properties" do
        expect(read("(Object.defineProperty(w, 'answer', {value: 42, configurable: true}), w.answer)")).to eq(42)
        expect(read('[delete w.answer, typeof w.answer]')).to eq([true, 'undefined'])
      end

      it 'carries undefined as itself, both ways' do
        expect(read("(w.v = undefined, [typeof w.v, 'v' in w])")).to eq(['undefined', true])
        expect(read("(w.eval('window.argc = (...a) => a.length + \":\" + a.map(String)'), w.argc(undefined, undefined))")).to eq('2:undefined,undefined')
      end

      it 'has this window its opener' do
        expect(read('w.opener === window')).to be(true)
      end
    end
  end
end
