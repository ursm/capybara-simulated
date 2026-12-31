# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# XMLHttpRequest's events as the engine sequences them (xhr_state.rs `Plan`): the request error steps fire each of their
# events whatever a handler of one does — a network error's as an abort's (XHR "handle errors") — an open() unsets the
# upload listener flag, so the send before it fires its upload nothing more, and the upload's load and loadend carry its
# own body's size though a handler sends another.
RSpec.describe 'XHR event phases' do
  include PollUntil

  let(:app) {
    lambda do |env|
      # (…a network error: Content-Length values that differ. RFC 9112 §6.3; an app's exception would be a 500, as Puma's)
      next [200, {'content-length' => '1, 2'}, ['x']] if env['PATH_INFO'] == '/boom'
      next [200, {'content-type' => 'text/plain'}, ["#{env['CONTENT_TYPE']} #{env['rack.input'].read}"]] if env['PATH_INFO'] == '/echo-type'
      sleep 0.2 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/plain'}, [env['PATH_INFO'] == '/' ? '<!doctype html><body>' : 'ok']]
    end
  }
  let(:session) { simulated_session(app) }

  before { session.visit '/' }

  def run(js)
    session.execute_script("window.__log = []; window.__done = false; #{js}")
    poll_until { session.evaluate_script('__done') }
    session.evaluate_script('__log')
  end

  it 'fires every request error event of a network error, a readystatechange handler opening it again' do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/boom');
      let opened = false;
      x.onreadystatechange = () => { if (x.readyState === 4 && !opened) { opened = true; x.open('GET', '/ok'); } };
      for (const t of ['error', 'loadend']) x.addEventListener(t, () => { __log.push(t); if (t === 'loadend') __done = true; });
      x.upload.onerror = () => __log.push('upload error');
      x.send('abc');
    JS
    expect(got).to eq(%w[error loadend])
  end

  it 'fires the upload of an aborted send nothing once a handler opens the request again' do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/ok');
      x.upload.onabort = () => __log.push('upload abort');
      x.upload.onloadend = () => __log.push('upload loadend');
      x.onreadystatechange = () => { if (x.readyState === 4) x.open('POST', '/ok'); };
      x.onloadend = () => { __log.push('loadend'); __done = true; };
      x.send('abc');
      x.abort();
    JS
    expect(got).to eq(%w[loadend])
  end

  it "reports an upload's own size at its load though a handler sends another body" do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/ok');
      let again = false;
      x.upload.onprogress = () => { if (!again) { again = true; x.open('POST', '/ok'); x.send('abcdefghijklmnop'); } };
      x.upload.onload = (e) => __log.push('load ' + e.loaded + '/' + e.total);
      x.onloadend = () => { __done = true; };
      x.send('abcdef');
    JS
    expect(got.first).to eq('load 6/6')
  end

  # The upload listener flag and the upload complete flag are two: a request sent again from an abort's DONE handler has
  # its own upload's load, though the abort's steps marked an upload complete.
  it 'fires the upload of a request sent again from an abort handler' do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/ok');
      let again = false;
      x.onreadystatechange = () => { if (x.readyState === 4 && !again) { again = true; x.open('POST', '/ok'); x.send('wxyz'); } };
      x.upload.addEventListener('load', (e) => __log.push('upload load ' + e.loaded));
      x.onload = () => { __done = true; };
      x.send('abc');
      x.abort();
    JS
    expect(got).to eq(['upload load 4'])
  end

  # Every way a request ends unsets its send flag, so an abort() after it leaves it UNSENT with `withCredentials`
  # settable again (Chrome: each case `ok`).
  it 'unsets the send flag as a request ends — a response, a network error, a synchronous one' do
    got = run(<<~JS)
      const settable = (x) => { x.abort(); try { x.withCredentials = true; return 'ok'; } catch (e) { return e.name; } };
      const sync = new XMLHttpRequest();
      sync.open('GET', '/ok', false);
      sync.send();
      __log.push(settable(sync));
      let pending = 2;
      for (const path of ['/ok', '/boom']) {
        const x = new XMLHttpRequest();
        x.open('GET', path);
        x.onloadend = () => setTimeout(() => { __log.push(settable(x)); if (--pending === 0) __done = true; });
        x.send();
      }
    JS
    expect(got).to eq(%w[ok ok ok])
  end

  # An upload's size is its body's bytes on the wire: a text body's in UTF-8, so `é` is two and an emoji four.
  it "reports a text body's upload size in UTF-8 bytes" do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/echo');
      x.upload.onloadstart = () => {};
      x.upload.onload = (e) => __log.push(e.total);
      x.onloadend = () => { __done = true; };
      x.send('é😀');
    JS
    expect(got).to eq([6])
  end

  # XHR's body union has no ReadableStream member: a stream is stringified, and sent as text/plain as any other value.
  it 'sends a ReadableStream body as its string, typed text/plain' do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/echo-type');
      x.onloadend = () => { __log.push(x.responseText); __done = true; };
      x.send(new ReadableStream());
    JS
    expect(got).to eq(['text/plain;charset=UTF-8 [object ReadableStream]'])
  end

  # XHR's upload listener flag is set by send(), by the listeners there are: Chrome 159 and Firefox 162 go, for a request to
  # its own origin, by whether the page has got its `upload` by the end of the `loadstart`, whatever listens to it then.
  it 'fires the events of an upload the page had got by the loadstart' do
    got = run(<<~JS)
      const post = (when) => new Promise((resolve) => {
        const x = new XMLHttpRequest();
        const listen = () => { for (const t of ['loadstart', 'progress', 'load', 'loadend']) x.upload.addEventListener(t, () => __log.push(when + ' ' + t)); };
        x.open('POST', '/ok');
        x.onloadend = resolve;
        if (when === 'loadstart') x.onloadstart = listen;
        if (when === 'nulled') { x.upload.onload = () => {}; x.upload.onload = null; }
        x.send('abc');
        if (when === 'late' || when === 'nulled') listen();
      });
      post('late').then(() => post('loadstart')).then(() => post('nulled')).then(() => { __done = true; });
    JS
    # (…a `loadstart` is fired as `send()` is called, before what listens after it)
    expect(got).to eq(['loadstart loadstart', 'loadstart progress', 'loadstart load', 'loadstart loadend', 'nulled progress', 'nulled load', 'nulled loadend'])
  end

  # (…its `abort` Chrome fires alone, and its `error` Firefox)
  it 'fires the timeout of an upload the page had got by then' do
    got = run(<<~JS)
      const x = new XMLHttpRequest();
      x.open('POST', '/slow');
      x.timeout = 50;
      x.onloadend = () => { __done = true; };
      x.send('abc');
      for (const t of ['timeout', 'loadend']) x.upload.addEventListener(t, () => __log.push(t));
    JS
    expect(got).to eq(['timeout', 'loadend'])
  end

  it 'has an upload of its own realm, whichever realm asks for it' do
    got = run(<<~JS)
      const frame = document.body.appendChild(document.createElement('iframe'));
      const { get } = Object.getOwnPropertyDescriptor(frame.contentWindow.XMLHttpRequest.prototype, 'upload');
      __log.push(get.call(new XMLHttpRequest()) instanceof XMLHttpRequestUpload);
      __done = true;
    JS
    expect(got).to eq([true])
  end
end
