# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Capybara's `node[name]`: the IDL attribute where one reflects it as a number, as Selenium's `getProperty` and Cuprite
# answer — its reflection's parse (HTML: a `colspan` of 0 is 1, one past 1000 is 1000; a `maxlength` that is no
# non-negative integer -1) — where its content attribute is there; any other name the content attribute.
RSpec.describe 'node[name]' do
  let(:app) {
    lambda do |_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset="utf-8">
        <ol id="ol" start="5"><li id="li" value=" 7x">a</li></ol>
        <table><tr><td id="zero" colspan="0" rowspan="70000">a</td><td id="plain">b</td></tr></table>
        <input id="input" maxlength="-3" size="20" data-n="4">
        <constructor id="ctor" name="x" length="7"></constructor>
      HTML
    end
  }

  it "reads an integer IDL attribute's reflection, and the content attribute otherwise" do
    session = simulated_session(app)
    session.visit '/'
    got = [
      session.find('#ol')[:start], session.find('#li')[:value],
      session.find('#zero')[:colspan], session.find('#zero')['rowSpan'], session.find('#plain')[:colspan],
      session.find('#input')[:maxlength], session.find('#input')[:size], session.find('#input')['data-n'],
      session.find('#ctor')[:name], session.find('#ctor')[:length]
    ]
    expect(got).to eq([5, 7, 1, 65_534, nil, -1, 20, '4', 'x', '7'])
  end

  # …off the element itself, the engine's: a page that redefines the members of an interface prototype — a polyfill, a
  # test double — changes what its own scripts read, not what the test sees (Capybara's `node[name]` and `node.value`).
  let(:overriding_app) {
    lambda do |_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset="utf-8"><base href="/dir/">
        <a id="a" href="x?y" aria-expanded="true">a</a><img id="img" src="i.png">
        <input id="c" type="checkbox" checked><input id="t" value="  v  " type="email" maxlength="3" required disabled>
        <select id="s"><option>one</option><option value="2" selected>two</option></select>
        <select id="m" multiple><option selected>p</option><option value="q" selected>r</option></select>
        <textarea id="ta">text</textarea><output id="o">out</output><li id="li" value="4">x</li>
        <meter id="meter" value="0.5">m</meter><progress id="progress" value="3" max="4">p</progress>
        <button id="b" value="bv">b</button><div id="d" value="dv">d</div><style id="st">p {}</style>
      HTML
    end
  }

  it 'reads the IDL attributes off the element, whatever a page made of their prototypes' do
    session = simulated_session(overriding_app)
    session.visit '/'
    session.execute_script(<<~JS)
      const boom = { get() { throw new Error('page member'); }, configurable: true };
      for (const proto of [HTMLAnchorElement, HTMLImageElement, HTMLInputElement, HTMLSelectElement, HTMLOptionElement,
                           HTMLTextAreaElement, HTMLOutputElement, HTMLLIElement, HTMLMeterElement, HTMLProgressElement,
                           HTMLButtonElement, HTMLStyleElement, Element, Node].map((c) => c.prototype)) {
        for (const name of ['href', 'src', 'checked', 'disabled', 'value', 'validationMessage', 'textContent', 'ariaExpanded']) {
          if (Object.getOwnPropertyDescriptor(proto, name)) Object.defineProperty(proto, name, boom);
        }
      }
      document.getElementById('st').sheet.disabled = true;
      Object.defineProperty(CSSStyleSheet.prototype, 'disabled', boom);
      Object.defineProperty(StyleSheet.prototype, 'disabled', boom);
    JS
    got = [
      session.find('#a')[:href], session.find('#a')[:ariaExpanded], session.find('#img')[:src],
      session.find('#c')[:checked], session.find('#t')[:disabled], session.find('#t')[:value], session.find('#t')[:maxlength],
      session.find('#s')[:value], session.find('#ta')[:value], session.find('#o')[:value], session.find('#li')[:value],
      session.find('#meter')[:value], session.find('#progress')[:value], session.find('#b')[:value],
      session.find('#d')[:value], session.find('#a')[:textContent], session.find('#st', visible: false)[:disabled],
      session.find('#d')[:disabled], session.find('#d')[:validity]
    ]
    expect(got).to eq([
      'http://www.example.com/dir/x?y', 'true', 'http://www.example.com/dir/i.png', true, true, 'v', 3, '2', 'text',
      'out', 4, 0.5, 3, 'bv', '', 'a', true, false, nil
    ])
    values = %w[#t #s #m #ta #o #d].map {|id| session.find(id).value }
    expect(values).to eq(['v', '2', %w[p q], 'text', 'out', 'dv'])
  end

  # A custom element's own `value`, its class's — its interface its author's, which any driver of a browser reads.
  it "reads a custom element's own value" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><x-field id="x"></x-field>']] })
    session.visit '/'
    session.execute_script("customElements.define('x-field', class extends HTMLElement { get value() { return 'own'; } get checked() { return true; } })")
    expect([session.find('#x')[:value], session.find('#x')[:checked]]).to eq(['own', true])
  end
end
