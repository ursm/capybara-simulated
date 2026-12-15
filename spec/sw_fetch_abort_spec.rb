# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A service worker is told that the fetch it has yet to answer was aborted: `event.request.signal` aborts with the
# client's reason as it was then, an "AbortError" where the abort gives none or one that cannot be cloned (Service
# Workers "Create Fetch Event and Dispatch"; Fetch "abort a fetch controller"; WPT fetch/api/abort/
# serviceworker-intercepted). Chrome 159 and Firefox 162 abort no such signal (measured 2026-12-15): the spec over both.
# Once it has answered, only its stream is told, by its `cancel()`.
RSpec.describe "a service worker's request whose client aborts it" do
  let(:app) {
    sw = <<~JS
      const log = {};
      const note = (k, what) => (log[k] ??= []).push(what);
      const said = (r) => (r instanceof Error || r instanceof DOMException ? r.name + ':' + r.message : JSON.stringify(r));
      onmessage = (e) => e.source.postMessage(log);
      onactivate = (e) => e.waitUntil(clients.claim().then(() => new Promise((r) => setTimeout(r, 300))));
      onfetch = (e) => {
        const at = new URL(e.request.url), k = at.searchParams.get('k');
        if (!k) return;
        const signal = e.request.signal;
        note(k, 'asked');
        signal.onabort = () => note(k, said(signal.reason));
        if (at.pathname === '/stream') {
          e.respondWith(new Response(new ReadableStream({
            start(c) { c.enqueue(new Uint8Array([97])); },
            cancel() { note(k, 'cancelled'); }
          })));
        } else if (at.pathname === '/answered') {
          e.respondWith(new Response('ok'));
        } else {
          e.respondWith(new Promise((r) => setTimeout(r, 3000, new Response('late'))));
        }
      };
    JS
    page = <<~HTML
      <!doctype html><meta charset="utf-8"><body><script>
        const wait = (ms) => new Promise((r) => setTimeout(r, ms));
        const sw = navigator.serviceWorker;
        const controlled = async (state = 'activated') => {
          const claimed = new Promise((r) => { sw.oncontrollerchange = r; });
          await sw.register('/sw.js');
          if (!sw.controller) await claimed;
          while (state === 'activated' && sw.controller.state !== state) await wait(20);
        };
        const worker = () => new Promise((r) => { sw.onmessage = (e) => r(e.data); sw.controller.postMessage('log'); });
        const frame = () => new Promise((r) => {
          const f = document.createElement('iframe');
          f.onload = () => r(f);
          f.src = '/framed';
          document.body.append(f);
        });
        const xhr = (url, async = true) => { const x = new XMLHttpRequest(); x.open('GET', url, async); return x; };
      </script>
    HTML
    dot = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=='.unpack1('m')
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js'  then [200, {'content-type' => 'text/javascript'}, [sw]]
      when '/framed' then [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>framed']]
      when '/dot.png' then [200, {'content-type' => 'image/png'}, [dot]]
      else [200, {'content-type' => 'text/html'}, [page]]
      end
    }
  }

  # What the worker's log says once `steps` ran in a page it controls.
  def told(steps, state: 'activated')
    session = simulated_session(app)
    session.visit '/'
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        await controlled(#{state.to_json});
        #{steps}
        await wait(200);
        return worker();
      })().then(done, (e) => done(String(e)));
    JS
  end

  it 'aborts the signal with the reason the client gave, as it was then' do
    log = told(<<~JS)
      const abort = async (k, reason) => {
        const c = new AbortController();
        fetch('/x?k=' + k, {signal: c.signal}).catch(() => {});
        await wait(50);
        c.abort(reason);
      };
      const changed = new TypeError('first');
      await abort('changed', changed);
      changed.message = 'second';
      await abort('plain', {a: 1});
      await abort('none');
      await abort('uncloneable', () => {});
    JS
    expect(log).to match(
      'changed'     => ['asked', 'TypeError:first'],
      'plain'       => ['asked', '{"a":1}'],
      'none'        => ['asked', a_string_starting_with('AbortError:')],
      'uncloneable' => ['asked', a_string_starting_with('AbortError:')]
    )
  end

  it 'aborts it for an XHR aborted or timed out, a synchronous one too, and an EventSource closed' do
    log = told(<<~JS)
      const aborted = xhr('/x?k=aborted'), late = xhr('/x?k=late');
      late.timeout = 100;
      aborted.send();
      late.send();
      const source = new EventSource('/x?k=source');
      await wait(50);
      aborted.abort();
      source.close();
      await wait(100);
      const sync = new Worker(URL.createObjectURL(new Blob([`
        const x = new XMLHttpRequest();
        x.open('GET', '${location.origin}/x?k=sync', false);
        x.timeout = 100;
        try { x.send(); } catch (e) { postMessage(e.name); }
      `])));
      await new Promise((r) => { sync.onmessage = r; });
    JS
    expect(log).to match(%w[aborted late source sync].to_h {|k| [k, ['asked', a_string_starting_with('AbortError:')]] })
  end

  it "aborts it as its client's document goes, but a keepalive request's" do
    log = told(<<~JS)
      const removed = await frame(), navigated = await frame();
      removed.contentWindow.fetch('/x?k=removed');
      removed.contentWindow.fetch('/x?k=kept', {keepalive: true});
      navigated.contentWindow.fetch('/x?k=navigated');
      await wait(50);
      removed.remove();
      navigated.contentWindow.location = '/framed?2';
    JS
    expect(log).to match(
      'removed'   => ['asked', a_string_starting_with('AbortError:')],
      'kept'      => ['asked'],
      'navigated' => ['asked', a_string_starting_with('AbortError:')]
    )
  end

  # (…HTML "update the image data" aborts an image's request where its element has no source left (step 11), where its
  # source is no URL (step 15), and where a later one replaces the one pending (step 18) — but not one that replaces a
  # current request with no image yet (step 20): that one's response comes to nothing, its fetch not aborted)
  it 'aborts the requests of an image that "update the image data" aborts' do
    log = told(<<~JS)
      const img = (src) => { const i = new Image(); i.src = src; return i; };
      const gone = img('/x?k=gone'), bad = img('/x?k=bad'), replaced = img('/x?k=replaced');
      const shown = img('/dot.png');
      await new Promise((r) => { shown.onload = r; });
      shown.src = '/x?k=pending';
      await wait(50);
      gone.removeAttribute('src');
      bad.src = 'http://[';
      replaced.src = '/x?k=later';
      shown.src = '/x?k=next';
    JS
    expect(log).to match(
      'gone'     => ['asked', a_string_starting_with('AbortError:')],
      'bad'      => ['asked', a_string_starting_with('AbortError:')],
      'replaced' => ['asked'],
      'later'    => ['asked'],
      'pending'  => ['asked', a_string_starting_with('AbortError:')],
      'next'     => ['asked']
    )
  end

  it 'aborts that of a request made while it was activating, as it takes it' do
    log = told(<<~JS, state: 'activating')
      const c = new AbortController();
      fetch('/x?k=early', {signal: c.signal}).catch(() => {});
      await wait(50);
      const before = sw.controller.state;
      c.abort(new Error(before));
      await wait(500);
    JS
    expect(log).to eq('early' => ['asked', 'Error:activating'])
  end

  it 'leaves the signal of a request it has answered: the stream it answers with is cancelled' do
    log = told(<<~JS)
      const answered = new AbortController(), streamed = new AbortController();
      await (await fetch('/answered?k=answered', {signal: answered.signal})).text();
      const reader = (await fetch('/stream?k=streamed', {signal: streamed.signal})).body.getReader();
      await reader.read();
      answered.abort();
      streamed.abort();
    JS
    expect(log).to eq('answered' => ['asked'], 'streamed' => ['asked', 'cancelled'])
  end

  # (…the wire of a parked request's abort reason let go of with the worker that died before it took the request)
  it 'keeps no reason of a request whose worker dies before it is activated' do
    session = simulated_session(app)
    session.visit '/'
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        await controlled('activating');
        const c = new AbortController();
        fetch('/x?k=parked', {signal: c.signal}).catch(() => {});
        await wait(20);
        c.abort({gone: true});
        await wait(20);
        done();
      })();
    JS
    browser = session.driver.browser
    held    = -> { Capybara::Simulated::Native.structured_exports_held(browser.session_partition) }
    expect { browser.worker_terminate(browser.instance_variable_get(:@workers).keys.first) }.to change(&held).from(1).to(0)
  end

  # (…each document's fetches numbered from 1: the two streams are of one number)
  it "cancels the stream of the document that asked, not another's" do
    log = told(<<~JS)
      const frames = [await frame(), await frame()];
      const readers = [];
      for (const [i, f] of frames.entries()) readers.push((await f.contentWindow.fetch('/stream?k=frame' + i)).body.getReader());
      await readers[0].cancel();
    JS
    expect(log).to eq('frame0' => %w[asked cancelled], 'frame1' => %w[asked])
  end
end
