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

  # What a custom element's author defines — on its class chain above the interface it is made with, or on the element
  # itself — read off the element, as any driver of a browser reads it, `node.value` too: an autonomous one's, a
  # form-associated one's and a customized built-in's; a method, and what the platform's interface defines, are not.
  it "reads what a custom element's author defines off the element" do
    page = <<~HTML
      <!doctype html><meta charset="utf-8">
      <x-field id="x" value="xv" href="/h"></x-field><x-face id="f" value="fv"></x-face><x-plain id="p" value="pv"></x-plain>
      <a is="x-a" id="a" href="/q">q</a><input is="x-in" id="i" value="iv">
      <script>
        customElements.define('x-field', class extends HTMLElement {
          get value() { return 'own:' + this.getAttribute('value'); }
          get checked() { return 1; }
          get href() { return 'own:' + this.getAttribute('href'); }
          method() {}
        });
        customElements.define('x-face', class extends HTMLElement {
          static formAssociated = true;
          get value() { return 'own:' + this.getAttribute('value'); }
        });
        customElements.define('x-plain', class extends HTMLElement { method() {} });
        customElements.define('x-a', class extends HTMLAnchorElement { get href() { return 'mine'; } }, {extends: 'a'});
        customElements.define('x-in', class extends HTMLInputElement {}, {extends: 'input'});
        document.getElementById('p').own = 'set';
      </script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    got = [
      session.find('#x')[:value], session.find('#x')[:checked], session.find('#x')[:href], session.find('#x')[:method],
      session.find('#x').value, session.find('#f').value, session.find('#f')[:value],
      session.find('#p')[:method], session.find('#p')[:own], session.find('#p').value,
      session.find('#a')[:href], session.find('#i')[:value], session.find('#i').value
    ]
    expect(got).to eq(['own:xv', true, 'own:/h', nil, 'own:xv', 'own:fv', 'own:fv', nil, 'set', 'pv', 'mine', 'iv', 'iv'])
  end

  # A reflection's content attribute is named as an attribute is — ASCII case-insensitively for an HTML element of an
  # HTML document, exactly in an XML one — and its IDL attribute by its own name: an `<img>`'s `WIDTH` its rendered
  # width, a textarea's `minlength` its number, an XHTML input's `MAXLENGTH` the attribute of that name.
  it "names a reflection as an attribute's name matches" do
    xhtml = <<~XML
      <?xml version="1.0"?>
      <html xmlns="http://www.w3.org/1999/xhtml"><body><input id="x" MAXLENGTH="4" maxlength="7"/></body></html>
    XML
    app = lambda do |env|
      if env['PATH_INFO'] == '/x'
        [200, {'content-type' => 'application/xhtml+xml'}, [xhtml]]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><img id="i" width="30"><textarea id="t" minlength="4"></textarea>']]
      end
    end
    session = simulated_session(app)
    session.visit '/'
    got = [session.find('#i')['WIDTH'], session.find('#t')[:minlength], session.find('#t')['minLength'], session.find('#t')['MINLENGTH']]
    expect(got).to eq([30, 4, 4, 4])
    session.visit '/x'
    expect([session.find('#x')['MAXLENGTH'], session.find('#x')[:maxlength], session.find('#x')['maxLength']]).to eq(['4', 7, 7])
  end
end
