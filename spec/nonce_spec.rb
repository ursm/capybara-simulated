# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An element's nonce is the engine's (nonce.rs): the `nonce` IDL attribute reads and writes its [[CryptographicNonce]],
# which the content attribute's change steps set, connecting the element keeps as it empties the attribute — in a
# document a header gave a CSP, HTML §2.6.4 — and the cloning steps copy ("set copy's [[CryptographicNonce]] to
# node's" — Firefox reads "xyz" below; Chrome reads "", copying nothing).
RSpec.describe 'Element nonce' do
  let(:headers) { {'content-type' => 'text/html', 'content-security-policy' => "img-src 'none'"} }
  let(:app) {
    lambda {|_env|
      [200, headers, ['<!DOCTYPE html><meta charset=utf-8><body>']]
    }
  }
  let(:session) { simulated_session(app) }
  before { session.visit '/' }

  it 'writes the nonce, not the attribute' do
    expect(session.evaluate_script(<<~JS)).to eq(['b', 'a'])
      (() => {
        const el = document.createElement('div');
        el.setAttribute('nonce', 'a');
        el.nonce = 'b';
        return [el.nonce, el.getAttribute('nonce')];
      })()
    JS
  end

  it 'keeps the nonce of an element connected as its attribute empties' do
    expect(session.evaluate_script(<<~JS)).to eq(['a', 'a', ''])
      (() => {
        const el = document.createElement('div');
        el.setAttribute('nonce', 'a');
        const before = el.getAttribute('nonce');
        document.body.append(el);
        return [before, el.nonce, el.getAttribute('nonce')];
      })()
    JS
  end

  context 'in a document no header gave a CSP' do
    let(:headers) { {'content-type' => 'text/html'} }

    it 'keeps the attribute too' do
      expect(session.evaluate_script(<<~JS)).to eq(['a', 'a'])
        (() => {
          const el = document.createElement('div');
          el.setAttribute('nonce', 'a');
          document.body.append(el);
          return [el.nonce, el.getAttribute('nonce')];
        })()
      JS
    end
  end

  it 'copies the nonce to a clone, shallow or deep' do
    expect(session.evaluate_script(<<~JS)).to eq(%w[xyz xyz])
      (() => {
        const el = document.createElement('span');
        el.nonce = 'xyz';
        const wrapper = document.createElement('p');
        wrapper.append(el);
        return [el.cloneNode().nonce, wrapper.cloneNode(true).firstChild.nonce];
      })()
    JS
  end

  # "Insert an element" hides a nonce by "set an attribute value", which a mutation observer and a custom element hear of:
  # Chrome 159 and Firefox 162 both.
  it 'empties the attribute as any change of one' do
    expect(session.evaluate_async_script(<<~JS)).to eq([['p', nil], 'connected p', ['', 'p'], 'record p'])
      const log = [];
      customElements.define('x-n', class extends HTMLElement {
        static observedAttributes = ['nonce'];
        attributeChangedCallback(name, before, now) { log.push([now, before]); }
        connectedCallback() { log.push('connected ' + this.nonce); }
      });
      const el = document.createElement('x-n');
      el.setAttribute('nonce', 'p');
      new MutationObserver((records) => {
        log.push('record ' + records[0].oldValue);
        arguments[0](log);
      }).observe(el, {attributes: true, attributeOldValue: true});
      document.body.append(el);
    JS
  end

  # CSP §6.7.3.1 "Is element nonceable?": what an attribute that swallowed the tag after it leaves. A `<style>`'s nonce
  # counts all the same, over that text, which asks of any element: Chrome 159 and Firefox 162 both. And the nonce of a second
  # `<body>` tag merged into the first is no selector's to read: Chrome's attribute is empty, Firefox has none, where HTML
  # leaves it to be read.
  it 'gives a script of duplicate attributes no nonce' do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <body><script nonce=n>window.ran = ['one']</script><script nonce=n a=1 a=2>ran.push('two')</script>
      <script src=/script.js nonce=n a=1 a=2></script><script src=/script.js nonce=n></script>
      <style nonce=n a=1 a=2>body { width: 123px }</style>
      <body nonce=secret>
    HTML
    s = simulated_session(->(env) {
      next [200, {'content-type' => 'text/javascript'}, ["ran.push('external')"]] if env['PATH_INFO'] == '/script.js'

      [200, headers.merge('content-security-policy' => "script-src 'nonce-n'; style-src 'nonce-n'"), [page]]
    })
    s.visit '/'
    expect(s.evaluate_script("[ran, getComputedStyle(document.body).width, document.querySelector('[nonce=secret]')]")).to eq([%w[one external], '123px', nil])
  end
end
