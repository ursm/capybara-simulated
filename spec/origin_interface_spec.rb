# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The Origin interface (HTML §7.1.1.1): the origin of a string that parses as a URL or of a platform object that has
# one, compared by `isSameOrigin()` and `isSameSite()`.
RSpec.describe 'the Origin interface' do
  let(:app) {
    sandboxed = '<!DOCTYPE html><script>parent.postMessage("one", "*"); parent.postMessage("two", "*");</script>'
    page      = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <script>
        window.sent = [];
        addEventListener('message', (e) => { sent.push(e); });
      </script>
      <a id="link" href="https://www.example.com/p"></a><a id="none"></a>
      <svg><a id="svg" href="https://www.example.com/p"></a></svg>
      <iframe sandbox="allow-scripts" srcdoc='#{sandboxed}'></iframe>
    HTML
    ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] }
  }
  let(:session) { Capybara::Session.new(:simulated, app) }
  before { session.visit '/' }

  it 'is of a URL, a hyperlink, the global or another Origin' do
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, true, true, true, true])
      (() => {
        const origin = Origin.from('https://www.example.com:443/a?b');
        return [new URL('https://www.example.com/'), link, svg, origin].map((o) => origin.isSameOrigin(Origin.from(o)))
          .concat(Origin.from(window).isSameOrigin(Origin.from(location.href)), !Origin.from(window).opaque,
                  Origin.from(window) !== Origin.from(window));
      })()
    JS
  end

  it 'refuses what has none' do
    expect(session.evaluate_script(<<~JS)).to eq(['TypeError'] * 8)
      ['not a URL', none, location, null, 1, {}, new MessageEvent('message', {origin: 'https://a.test'}), document].map((value) => {
        try { Origin.from(value); return 'none'; } catch (e) { return e.name; }
      })
    JS
  end

  it 'compares an opaque one with itself alone' do
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, false, false, false])
      (() => {
        const opaque = new Origin(), data = new URL('data:text/plain,a');
        return [opaque.opaque, opaque.isSameOrigin(Origin.from(opaque)), opaque.isSameSite(opaque), opaque.isSameSite(new Origin()),
                opaque.isSameOrigin(Origin.from(location.href)), Origin.from(data).isSameOrigin(Origin.from(data))];
      })()
    JS
  end

  it 'compares the sites of two' do
    expect(session.evaluate_script(<<~JS)).to eq([true, false, false, true, false])
      [['https://a.example.com', 'https://b.example.com:8443'], ['https://a.example.com', 'http://a.example.com'],
       ['https://a.github.io', 'https://b.github.io'], ['http://127.0.0.1:1', 'http://127.0.0.1:2'],
       ['https://a.com', 'https://b.com']].map(([a, b]) => Origin.from(a).isSameSite(Origin.from(b)))
    JS
  end

  it 'is the sender\'s of a message, an opaque one\'s too' do
    expect(session.evaluate_script(<<~JS)).to eq([2, 'null', true, true, false])
      (() => {
        const [one, two] = sent.map((e) => Origin.from(e));
        return [sent.length, sent[0].origin, one.opaque, one.isSameOrigin(two), one.isSameOrigin(Origin.from(window))];
      })()
    JS
  end

  it 'is the sender\'s of a message of a channel, an opaque one\'s too' do
    frame = <<~HTML
      <!DOCTYPE html><script>
        const [from, to] = [new BroadcastChannel('c'), new BroadcastChannel('c')], sent = [];
        to.onmessage = (e) => {
          if (sent.push(Origin.from(e)) < 2) return;
          const [one, two] = sent;
          parent.postMessage([e.origin, one.opaque, one.isSameOrigin(two), one.isSameOrigin(Origin.from(window))], '*');
        };
        from.postMessage(1); from.postMessage(2);
      </script>
    HTML
    session.execute_script(<<~JS, frame)
      sent.length = 0;
      const frame = document.createElement('iframe');
      frame.sandbox = 'allow-scripts';
      frame.srcdoc = arguments[0];
      document.body.append(frame);
    JS
    expect(session).to have_css('iframe', count: 2)
    expect(session.evaluate_async_script('const done = arguments[0]; (function look() { sent.length ? done(sent[0].data) : setTimeout(look, 10); })()'))
      .to eq(['null', true, true, true])
  end
end
