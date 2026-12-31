# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# What a page may do with a window of another origin and its Location (HTML §7.2.1.3, §7.2.3, §7.2.4; Web IDL "perform a
# security check"): through the objects themselves, with its own window's members called on them, and through an object that
# inherits from one. Each case measured 2026-12-31 in Chrome 159 and Firefox 162 alike, but where a comment says who parts.
RSpec.describe "another origin's window and Location", :every_host_local do
  let(:session) {
    simulated_session(lambda {|env|
      body = {
        '/'      => '<iframe id=x src="http://b.test/other"></iframe><iframe id=s src="/same"></iframe>',
        '/same'  => '<script>window.foo = 1</script><iframe name=kid></iframe>',
        '/other' => <<~HTML
          <iframe name=plain></iframe>
          <iframe name=of_a src="http://a.test/empty"></iframe>
          <iframe name=then></iframe>
          <iframe name=twice src="http://a.test/empty"></iframe>
          <iframe name=twice></iframe>
          <iframe name=close></iframe>
          <iframe name=given></iframe>
          <iframe id=idonly></iframe>
          <div id=host></div>
          <script>
            frames.given.name = 'renamed';
            window.length = 99;
            host.attachShadow({mode: 'open'}).innerHTML = '<iframe name=shadowed></iframe>';
          </script>
        HTML
      }.fetch(env['PATH_INFO'], '')
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]]
    })
  }

  before do
    session.visit 'http://a.test/'
    session.execute_script(<<~JS)
      window.X = x.contentWindow;
      window.S = s.contentWindow;
      const errorsOfS = [S.TypeError, S.DOMException];
      window.descriptor = Object.getOwnPropertyDescriptor;
      const isWindow = (v) => { try { return v.window === v; } catch (e) { return false; } };
      const shown = (v) => {
        const known = [[X, 'X'], [S, 'S'], [window, 'page'], [X.location, 'Location of X'], [S.location, 'Location of S']].find((k) => k[0] === v);
        if (known) return known[1];
        return v !== null && typeof v === 'object' ? (isWindow(v) ? 'window' : 'object') : typeof v === 'function' ? 'function' : String(v);
      };
      // …what evaluating `source` comes to: its value, or what it throws and whose that is.
      window.told = (source) => {
        try {
          return shown((0, eval)(source));
        } catch (e) {
          const realm = e instanceof TypeError || e instanceof DOMException ? 'page' : e instanceof errorsOfS[0] || e instanceof errorsOfS[1] ? 'S' : 'neither';
          return `${e.name} of ${realm}`;
        }
      };
    JS
  end

  def told(*sources) = sources.to_h {|source| [source, session.evaluate_script("told(#{source.to_json})")] }

  def expect_told(expected)
    expect(told(*expected.keys)).to eq(expected)
  end

  security_error = 'SecurityError of page'
  type_error     = 'TypeError of page'

  describe 'the frames in it' do
    it 'are reached by name, but for the names of what is reached anyway' do
      expect_told(
        'X.plain'                   => 'window',
        'X.of_a'                    => 'window',
        'X.then'                    => 'window',
        'X.renamed'                 => 'window',
        'X.given'                   => security_error,
        'X.close'                   => 'function',
        'X.idonly'                  => security_error,
        'X.nope'                    => security_error,
        'X.twice === X[3]'          => 'true',
        'X.plain = 1'               => security_error,
        # (…HTML's: Firefox finds one in a shadow tree, Chrome not)
        'X.shadowed'                => security_error,
        # (…and Firefox's: `in` is a SecurityError in Chrome)
        '"plain" in X'              => 'true',
        '"then" in X'               => 'true',
        '"nope" in X'               => security_error
      )
    end

    it 'are own properties no enumeration of its keys tells' do
      expect(session.evaluate_script('{...descriptor(X, "plain"), value: descriptor(X, "plain").value === X.plain}')).to eq(
        'value' => true, 'writable' => false, 'enumerable' => false, 'configurable' => true
      )
      expect(session.evaluate_script('Object.getOwnPropertyNames(X).filter((key) => !/^\d/.test(key)).sort()')).to eq(
        %w[blur close closed focus frames length location opener parent postMessage self then top window]
      )
    end

    it "are counted as it has them, whatever its page put in its `length`'s place" do
      expect_told('X.length' => '8')
    end
  end

  describe 'its Location' do
    it 'answers to nothing but `href` set and `replace()`' do
      expect_told(
        'X.location.href'                                        => security_error,
        'X.location.replace'                                     => 'function',
        'X.location.then'                                        => 'undefined',
        'X.location[Symbol.toStringTag]'                         => 'undefined',
        'X.location[Symbol.toPrimitive]'                         => security_error,
        '({}).toString.call(X.location)'                         => '[object Object]',
        '"pathname" in X.location'                               => security_error,
        'delete X.location.foo'                                  => security_error,
        'delete X.location.href'                                 => security_error,
        'Object.defineProperty(X.location, "foo", {value: 1})'   => security_error,
        'Object.defineProperty(X.location, "href", {value: 1})'  => security_error
      )
    end

    it "refuses the page's own Location's members, but for those two" do
      expect_told(
        'descriptor(location, "href").get.call(X.location)'            => security_error,
        'descriptor(location, "hash").set.call(X.location, "a")'       => security_error,
        'location.assign.call(X.location)'                             => security_error,
        'location.reload.call(X.location)'                             => security_error,
        'location.toString.call(X.location)'                           => security_error,
        'descriptor(location, "ancestorOrigins").get.call(X.location)' => security_error,
        'descriptor(location, "pathname").get.call(X)'                 => security_error,
        'location.reload.call(X)'                                      => security_error,
        'location.replace.call(X)'                                     => type_error,
        'location.replace.call(X.location)'                            => type_error,
        'descriptor(location, "href").set.call(X.location, Symbol())'  => type_error
      )
    end

    it 'is navigated by them' do
      session.execute_script('descriptor(location, "href").set.call(X.location, "http://b.test/empty")')
      session.within_frame('x') { expect(session).to have_no_css('iframe') }
      session.execute_script('location.replace.call(X.location, "http://b.test/other")')
      session.within_frame('x') { expect(session).to have_css('iframe[name=plain]') }
    end
  end

  describe "the page's own window's members called on it" do
    it 'are refused, but for those it answers to' do
      expect_told(
        'descriptor(window, "document").get.call(X)'            => security_error,
        'descriptor(window, "name").set.call(X, "a")'           => security_error,
        'descriptor(window, "innerWidth").set.call(X, 1)'       => security_error,
        'descriptor(window, "self").set.call(X, 1)'             => security_error,
        'descriptor(window, "onclick").get.call(X)'             => security_error,
        'descriptor(window, "onclick").set.call(X, null)'       => security_error,
        'descriptor(window, "onmouseenter").get.call(X)'        => security_error,
        'descriptor(window, "onmouseenter").set.call(X, null)'  => security_error,
        'atob.call(X)'                                          => security_error,
        'getComputedStyle.call(X)'                              => security_error,
        'open.call(X)'                                          => security_error,
        'addEventListener.call(X)'                              => security_error,
        'addEventListener.call(X, "a", () => {})'               => security_error,
        'atob.call(X.location)'                                 => security_error,
        'descriptor(window, "document").get.call(X.location)'   => security_error,
        'addEventListener.call(X.location, "a", () => {})'      => security_error,
        'descriptor(window, "closed").get.call(X.location)'     => type_error,
        'postMessage.call(X)'                                   => type_error,
        'descriptor(window, "closed").get.call(X)'              => 'false',
        'descriptor(window, "length").get.call(X)'              => '8'
      )
    end

    # (…[LegacyLenientThis], for what is no window)
    it 'read and set a lenient handler of nothing' do
      expect_told(
        'descriptor(window, "onmouseenter").get.call({})'        => 'undefined',
        'descriptor(window, "onmouseenter").set.call({}, () => {})' => 'undefined'
      )
    end

    it "answer with the page's own windows and Locations, none of the other's" do
      expect_told(
        'descriptor(window, "self").get.call(X)'          => 'X',
        'descriptor(window, "frames").get.call(X)'        => 'X',
        'descriptor(window, "parent").get.call(X)'        => 'page',
        'descriptor(window, "location").get.call(X)'      => 'Location of X',
        'descriptor(window, "location").get.call(X).href' => security_error,
        'descriptor(window, "self").get.call(S)'          => 'S',
        'descriptor(window, "parent").get.call(S)'        => 'page',
        'descriptor(window, "location").get.call(S)'      => 'Location of S'
      )
    end

    it "fail as the page's, or as the window's own where the write reaches its Location" do
      expect_told(
        'X.location = Symbol()'                                 => type_error,
        'descriptor(window, "location").set.call(X, Symbol())'  => type_error,
        'descriptor(window, "location").set.call(S, Symbol())'  => 'TypeError of S'
      )
    end

    # (…Firefox's and Web IDL's rejection, where Chrome throws)
    it 'reject where they return a promise' do
      expect(session.evaluate_async_script('fetch.call(X, "/").catch((e) => arguments[0](e.name))')).to eq('SecurityError')
    end
  end

  describe 'its own members' do
    # (…both engines', where Web IDL rejects the promise CSSOM View has them return)
    it 'throw all the same where they scroll' do
      expect(session.evaluate_script(<<~JS)).to eq(%w[SecurityError] * 3)
        ['scroll', 'scrollTo', 'scrollBy'].map((name) => { try { window[name].call(X, 0, 0); return 'none'; } catch (e) { return e.name; } })
      JS
    end

    it 'ask what they are called on' do
      expect_told(
        'descriptor(X, "parent").get.call({})'              => type_error,
        'descriptor(X, "parent").get.call(S)'               => 'page',
        'descriptor(X, "location").set.call({}, "#a")'      => type_error,
        'descriptor(X.location, "href").set.call({}, "#a")' => type_error,
        'X.location.replace.call({}, "#a")'                 => type_error,
        'X.close.call({})'                                  => type_error,
        'X.focus.call(S)'                                   => 'undefined',
        'X.postMessage.call({}, 1, "*")'                    => type_error
      )
    end
  end

  # A post is refused in the realm of the function called, whatever window it is called on: never in another origin's, whose
  # objects lead to all it has.
  describe 'what `postMessage()` throws' do
    before do
      session.execute_script(<<~JS)
        window.detached = new ArrayBuffer(8);
        structuredClone(detached, {transfer: [detached]});
        window.buffer = new ArrayBuffer(8);
      JS
    end

    not_cloned = ['() => {}', 'Symbol()', 'document.body', 'X', 'X.location', 'window', '1, "*", [{}]', '1, "*", [buffer, buffer]', '1, "*", [detached]']

    it "is the page's of another origin's window" do
      expect_told(not_cloned.to_h {|args| ["X.postMessage(#{args}#{', "*"' unless args.include?('"*"')})", 'DataCloneError of page'] })
      expect_told(not_cloned.to_h {|args| ["postMessage.call(X, #{args}#{', "*"' unless args.include?('"*"')})", 'DataCloneError of page'] })
      expect_told(
        'X.postMessage(1, "bad origin")'                    => 'SyntaxError of page',
        'X.postMessage.call(S, 1, "bad origin")'            => 'SyntaxError of page',
        'X.postMessage.call(S, () => {}, "*")'              => 'DataCloneError of page',
        'postMessage.call(S, () => {}, "*")'                => 'DataCloneError of page',
        'postMessage.call(S, 1, "bad origin")'              => 'SyntaxError of page'
      )
    end

    it "is a window's of the page's origin for its own function" do
      expect_told(
        'S.postMessage(() => {}, "*")'                      => 'DataCloneError of S',
        'S.postMessage(1, "bad origin")'                    => 'SyntaxError of S',
        'S.postMessage.call(X, () => {}, "*")'              => 'DataCloneError of S',
        'S.postMessage.call(X, 1, "bad origin")'            => 'SyntaxError of S',
        'S.postMessage.call(window, () => {}, "*")'         => 'DataCloneError of S',
        'S.postMessage.call(window, 1, "bad origin")'       => 'SyntaxError of S'
      )
    end
  end

  # (…Firefox's, and HTML's [[Get]] and [[Set]], which hand on the receiver: Chrome reads and navigates the window it
  # inherits from where that is of another origin)
  describe 'an object that inherits from it' do
    it 'is no window to its getters and setters' do
      expect_told(
        'Object.create(X).location'                       => type_error,
        'Object.create(X).parent'                         => type_error,
        'Object.create(X).close'                          => 'function',
        'Object.create(X)[0]'                             => 'window',
        'Object.create(X).plain'                          => 'window',
        'Object.create(X).document'                       => security_error,
        'Object.create(X).foo = 1'                        => security_error,
        'Object.create(X).location = "#a"'                => type_error,
        'Object.create(X.location).href = "#a"'           => type_error,
        'Object.create(X.location).replace("#a")'         => type_error
      )
    end

    it "is none to a window's of the page's origin either, whose own errors they are" do
      expect_told(
        'Object.create(S).location'                       => 'TypeError of S',
        'Object.create(S).window'                         => 'TypeError of S',
        'Object.create(S).document'                       => 'TypeError of S',
        'Object.create(S).innerWidth'                     => 'TypeError of S',
        'Object.create(S).location = "#a"'                => 'TypeError of S',
        'Object.create(S).foo'                            => '1',
        'Object.create(S)[0]'                             => 'window',
        'Object.create(S).kid'                            => 'window',
        'Object.create(S).JSON === S.JSON'                => 'true'
      )
    end

    it 'keeps what is written to it' do
      expect(session.evaluate_script('(() => { const o = Object.create(S); o.foo = 2; o.bar = 3; return [o.foo, S.foo, S.bar ?? null, Object.keys(o)]; })()')).to eq([2, 1, nil, %w[foo bar]])
    end
  end

  describe 'what outlives its document' do
    it 'tells no ancestor origins of a Location whose window went on to another origin' do
      session.evaluate_async_script("window.kept = S.location; s.onload = () => arguments[0](); s.src = 'http://b.test/other'")
      expect(session.evaluate_script('Array.from(kept.ancestorOrigins)')).to eq([])
      expect(session.evaluate_script('(() => { try { return kept.pathname; } catch (e) { return e.name; } })()')).to eq('SecurityError')
    end

    it 'has no frames once its own is removed' do
      expect_told('X.length' => '8', 'X.plain' => 'window', 'S.length' => '1')
      session.execute_script('window.R = X; window.T = S; const frames = [x, s]; window.removed = () => frames.forEach((frame) => frame.remove())')
      # (…as they are removed, and once their realms are gone)
      expect(session.evaluate_script('(removed(), ["R.length", "R[0]", "R.plain", \'"plain" in R\', "T.length"].map(told))')).to eq(['0', security_error, security_error, security_error, '0'])
      2.times do
        expect_told(
          'R.length'                          => '0',
          'R[0]'                              => security_error,
          'R.plain'                           => security_error,
          '"plain" in R'                      => security_error,
          'descriptor(R, "plain")'            => security_error,
          'R.closed'                          => 'true',
          'R.parent'                          => 'null',
          'R.postMessage(1, "bad origin")'    => 'undefined',
          'R.postMessage(() => {}, "*")'      => 'DataCloneError of page',
          'T.length'                          => '0'
        )
        expect(session.evaluate_script('Reflect.ownKeys(R).filter((key) => /^\\d|plain/.test(String(key)))')).to eq([])
        session.evaluate_async_script('setTimeout(arguments[0], 50)')
      end
    end

    it 'is a window still, closed, whose methods do nothing' do
      session.evaluate_async_script(<<~JS)
        window.gone = open('http://b.test/empty');
        window.closer = null;
        const until = (test, then) => (test() ? then() : setTimeout(() => until(test, then), 10));
        const crossOrigin = () => { try { gone.document; return false; } catch (e) { return true; } };
        until(crossOrigin, () => { closer = gone.close; gone.close(); until(() => gone.closed, () => setTimeout(arguments[0], 100)); });
      JS
      expect_told(
        'gone.close()'                                                  => 'undefined',
        'gone.focus()'                                                  => 'undefined',
        'closer.call(gone)'                                             => 'undefined',
        'gone.closed'                                                   => 'true',
        'descriptor(gone, "closed").get.call(gone)'                     => 'true',
        'gone.opener'                                                   => 'null',
        'gone.length'                                                   => '0',
        'gone.window === gone'                                          => 'true',
        'gone.location === gone.location'                               => 'true',
        'gone.location = "http://a.test/"'                              => 'http://a.test/',
        'gone.location.href'                                            => security_error,
        'gone.document'                                                 => security_error
      )
    end
  end

  # A Location a script took while its window was of the page's origin, once a `document.domain` write has parted the two (HTML
  # IsPlatformObjectSameOrigin asks at each use).
  describe 'a Location the page had before `document.domain` parted it' do
    before { session.execute_script("window.L = S.location; L.expando = 1; window.proto = Object.getPrototypeOf(L); document.domain = 'a.test'") }

    it 'has no prototype to tell or to change, and keeps its other properties to itself' do
      expect_told(
        'Object.getPrototypeOf(L)'                         => 'null',
        'Object.setPrototypeOf(L, null) === L'             => 'true',
        'Reflect.setPrototypeOf(L, proto)'                 => 'false',
        'L.__proto__ = null'                               => security_error,
        'L.expando'                                        => security_error,
        'L.expando = 2'                                    => security_error,
        "'expando' in L"                                   => security_error,
        'delete L.expando'                                 => security_error,
        "Object.getOwnPropertyDescriptor(L, 'expando')"    => security_error,
        "Object.defineProperty(L, 'other', {value: 1})"    => security_error,
        'L.href'                                           => security_error,
        'typeof L.replace'                                 => 'function',
        'L.then'                                           => 'undefined',
        'Object.prototype.toString.call(L)'                => '[object Object]'
      )
    end

    it 'is the one its window still answers with, and navigates it' do
      expect(session.evaluate_script('S.location === L')).to be(true)
      session.execute_script("L.href = '/same#there'")
      session.within_frame(session.find('#s')) { expect(session.evaluate_script('location.hash')).to eq('#there') }
    end

    it "leaves the page's own as it was" do
      expect_told(
        'location.expando = 3; location.expando'                                 => '3',
        'Object.getPrototypeOf(location) === Location.prototype'                 => 'true',
        "'expando' in location && delete location.expando && !('expando' in location)" => 'true'
      )
      session.execute_script("location.href = '#mine'")
      expect(session.evaluate_script('location.hash')).to eq('#mine')
    end
  end

  it "guards the page's Location too where a frame's `document.domain` write parted the two" do
    session.within_frame(session.find('#s')) do
      session.execute_script("window.L = parent.location; L.expando = 1; document.domain = 'a.test'")
      expect(session.evaluate_script('Object.getPrototypeOf(L)')).to be_nil
      expect(session.evaluate_script('(() => { try { return L.expando } catch (e) { return e.name } })()')).to eq('SecurityError')
    end
    expect(session.evaluate_script('location.expando')).to eq(1)
  end
end
