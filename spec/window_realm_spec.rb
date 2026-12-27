require 'capybara/simulated'
require 'rusty_racer'
require_relative 'support/session_teardown'

# Same-origin `window.open()` (and same-origin iframes) live as REALMS in the
# opener's V8 isolate (shared heap), not as separate Browsers/VMs. That makes
# `popup.document` a real same-isolate Document (cross-window adoptNode works)
# and lets BroadcastChannel span every same-origin browsing context in the
# isolate.
RSpec.describe 'same-isolate window realms' do
  def session(body)
    app = ->(_env) { [200, {'content-type' => 'text/html'}, [body]] }
    simulated_session(app).tap {|s| s.visit '/' }
  end

  describe 'window.open() popup' do
    let(:s) { session('<!doctype html><title>opener</title><body>') }

    # A window a script opened closes when asked, its opener kept; its page disowns the opener by setting it to null, a
    # frame's close is ignored, and the opener is the window that opened it from its first script on.
    it 'closes when asked, keeps its opener, and disowns it on null' do
      result = s.evaluate_script(<<~JS)
        (function () {
          var w = window.open();
          var f = document.body.appendChild(document.createElement('iframe'));
          f.contentWindow.close();
          var before = [w.opener === window, w.closed, f.contentWindow.closed];
          w.close();
          var closed = [w.closed, w.opener === window];
          var v = window.open();
          v.opener = null;
          var u = window.open();
          u.opener = 42;
          return before.concat(closed, [v.opener, u.opener]);
        })()
      JS
      expect(result).to eq([true, false, false, true, true, nil, 42])
    end

    # …closing at once, its close a task of its event loop (HTML "close a top-level traversable"): its document asked
    # whether it may be unloaded before `close()` returns, as Chrome and Firefox ask it (beforeunload_timing_spec.rb), and
    # unloaded after the closing script's task, its browsing context then discarded — no
    # `opener` — and no name finding it meanwhile. (Chrome: beforeunload with `closed` true, pagehide, unload — its initial
    # about:blank's too: window_load_lifecycle_spec.rb)
    it 'closes as a task of its own: prompted at once, unloaded after the closing task, then discarded' do
      s.execute_script(<<~JS)
        window.log = [];
        window.w = window.open('', 'nm');
        w.onbeforeunload = () => log.push('beforeunload:' + w.closed);
        w.onpagehide = () => log.push('pagehide:' + w.closed + ':' + (w.opener === window));
        w.onunload = () => log.push('unload');
        w.close();
        log.push('closed:' + w.closed);
        window.v = window.open('', 'nm');
      JS
      expect(s.evaluate_script('[log, w.opener, v === w, v.closed]')).to eq([['beforeunload:true', 'closed:true', 'pagehide:true:true', 'unload'], nil, false, false])
    end

    # The window is the same one across a navigation of its own, which replaces its realm: a reference held from before it
    # still closes it and reads its opener, a disowned opener stays disowned, and a removed frame's `opener = null`
    # disowns no other window's.
    it 'keeps its closed and opener state across a navigation of its own' do
      s.execute_script(<<~JS)
        window.w = window.open();
        window.v = window.open();
        v.opener = null;
        var f = document.body.appendChild(document.createElement('iframe'));
        var fw = f.contentWindow;
        f.remove();
        fw.opener = null;
        var page = '<script>window.seen = [opener === null ? null : opener === window.opener]<\/script>';
        var url = URL.createObjectURL(new Blob([page], {type: 'text/html'}));
        w.location.href = url;
        v.location.href = url;
      JS
      s.evaluate_script('1')
      result = s.evaluate_script('(function () { var before = [w.opener === window, w.closed, v.opener]; w.close(); return before.concat([w.closed]) })()')
      expect(result).to eq([true, false, nil, true])
    end

    it 'is a real same-isolate window whose document is reachable' do
      result = s.evaluate_script(<<~JS)
        (function () {
          var w = window.open();
          return [typeof w, !!w.document, w.document !== document];
        })()
      JS
      expect(result).to eq(['object', true, true])
    end

    it 'wires window.opener to a working proxy for the opener' do
      result = s.evaluate_script(<<~JS)
        (function () {
          window.__marker = 42;
          var w = window.open();
          // Functional opener: reads forward to the opener's globals + document, and
          // postMessage is callable. (Strict `opener === window` identity is a
          // separate, architecture-wide cross-realm WindowProxy limitation.)
          return [w.opener.__marker, w.opener.document === document, typeof w.opener.postMessage];
        })()
      JS
      expect(result).to eq([42, true, 'function'])
    end

    it 'reports closed=false until close(), then true' do
      result = s.evaluate_script(<<~JS)
        (function () {
          var w = window.open();
          var before = w.closed;
          w.close();
          return [before, w.closed];
        })()
      JS
      expect(result).to eq([false, true])
    end

    # `window.open()` with no URL opens about:blank — that is the popup's own document URL, not
    # the opener's (which a realm built from the snapshot would otherwise keep reporting, making
    # the popup a phantom duplicate of its opener anywhere a document URL is read). Its ORIGIN and
    # BASE URL are still INHERITED, exactly as an empty <iframe>'s are: the origin so the popup is
    # same-origin with the window that opened it, the base so relative URLs still resolve there.
    it 'is at about:blank, with the opener‘s origin and base URL inherited' do
      result = s.evaluate_script(<<~JS)
        (function () {
          var w = window.open();
          return [String(w.location.href), String(w.document.baseURI),
                  String(new URL('x/y', w.document.baseURI).href), w.document === document];
        })()
      JS
      expect(result).to eq(['about:blank', 'http://www.example.com/', 'http://www.example.com/x/y', false])
    end

    # …sandboxed as its opener's sandbox propagates to the windows it opens, and that alone: its initial about:blank is
    # made with a clone of its opener's policy container, whose CSP's `sandbox` its flags are not determined by (HTML
    # "create a new browsing context and document") — an opener escaping with `allow-popups-to-escape-sandbox` opens one
    # whose modals show, where its own are sandboxed; one that doesn't escape, a sandboxed one. (The spec's text kept:
    # for an opener sandboxed by its CSP, Chrome 158 sandboxes the pop-up in both cases and Firefox 159 in neither —
    # measured 2026-12-10, a form of `open()`'s document firing `submit` or not, the opener's own firing none.)
    it "is sandboxed by none of its opener's CSP where that lets it escape" do
      answers = ['', ' allow-popups-to-escape-sandbox'].map {|escape|
        csp = "sandbox allow-scripts allow-same-origin allow-popups#{escape}"
        app = ->(_env) { [200, {'content-type' => 'text/html', 'content-security-policy' => csp}, ['<!doctype html><body>']] }
        page = simulated_session(app).tap {|t| t.visit '/' }
        page.evaluate_script('[confirm("opener"), open().confirm("popup")]')
      }
      expect(answers).to eq([[false, false], [false, true]])
    end
  end

  describe 'BroadcastChannel across same-isolate realms' do
    # Two sibling iframe realms + the main realm, each subscribed to one channel.
    let(:s) {
      session(<<~HTML)
        <!doctype html><title>bc</title><body>
        <iframe id="a" srcdoc='<script>window.__rx=[];window.__post=function(m){new BroadcastChannel("c").postMessage(m)};new BroadcastChannel("c").onmessage=function(e){window.__rx.push(e.data)}</script>'></iframe>
        <iframe id="b" srcdoc='<script>window.__rx=[];new BroadcastChannel("c").onmessage=function(e){window.__rx.push(e.data)}</script>'></iframe>
        <script>
          window.__rx = [];
          window.__post = function (m) { new BroadcastChannel('c').postMessage(m); };
          new BroadcastChannel('c').onmessage = function (e) { window.__rx.push(e.data); };
        </script>
      HTML
    }

    def rx(handle)
      s.evaluate_script("(function(){var f=document.getElementById(#{handle.inspect});return f?Array.from(f.contentWindow.__rx):'NOFRAME'})()")
    end

    # Each realm has a listener channel distinct from the posting channel, so the
    # posting realm receives once too (in-VM, per spec), and every other realm
    # receives exactly once (cross-realm, via the inbox) — never twice.
    it 'delivers a main-realm post to every realm exactly once' do
      s.evaluate_script("window.__post('fromMain')")
      s.evaluate_script('1')   # a fresh entry ticks the event loop, draining delivery
      expect(s.evaluate_script('Array.from(window.__rx)')).to eq(['fromMain'])
      expect(rx('a')).to eq(['fromMain'])
      expect(rx('b')).to eq(['fromMain'])
    end

    it 'delivers a sibling-realm post to every realm exactly once' do
      s.evaluate_script("document.getElementById('a').contentWindow.__post('fromA')")
      s.evaluate_script('1')
      expect(s.evaluate_script('Array.from(window.__rx)')).to eq(['fromA'])
      expect(rx('a')).to eq(['fromA'])
      expect(rx('b')).to eq(['fromA'])
    end
  end

  describe 'layout across realms' do
    # A node is laid out by the realm whose document holds it, and a change to it is one that realm's layout has to
    # hear of whichever realm's setter made it: the frame's text node, adopted into the parent's document and written by
    # the frame's `data` setter, was still measured at its old length.
    it 'lays out again an adopted node another realm changes' do
      html = <<~HTML
        <!DOCTYPE html><body><div id=dst></div><iframe id=f srcdoc="<b id=b style='display:inline-block;font:10px/10px monospace'>a</b>"></iframe>
        <script>window.addEventListener('load', () => { setTimeout(() => {
          const b = document.getElementById('f').contentDocument.getElementById('b');
          document.getElementById('dst').append(b);
          const widths = [b.offsetWidth];
          b.firstChild.data = 'aaaaa';
          widths.push(b.offsetWidth);
          window.__widths = widths; }, 10); });</script>
      HTML
      s = session(html)
      sleep 0.2
      expect(s.evaluate_script('window.__widths')).to eq([6, 30])
    end
  end
end
