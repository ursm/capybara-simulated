# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSSStyleProperties' attribute for every supported CSS property (CSSOM §6.7.2): an accessor pair on the prototype per
# spelling, made as a page first reaches the prototype (style-proxy.js `reservePropertyAttributes`) — so every way
# there has to find them all, in the order they were reserved in, and the accessors are Web IDL's: built-in functions
# named after the attribute, a `[CEReactions] attribute [LegacyNullToEmptyString] CSSOMString`'s setter.
RSpec.describe 'CSSStyleProperties property attributes' do
  let(:app) {
    lambda {|_env|
      [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><body><div id="d" style="color: red">x</div>']]
    }
  }

  # (…the prototype's own properties, as `[accessors, data properties, the names joined]`)
  let(:shape_of_prototype) { <<~JS }
    (proto) => {
      const names = Object.getOwnPropertyNames(proto);
      const accessors = names.filter((n) => typeof Object.getOwnPropertyDescriptor(proto, n).get === 'function');
      return [accessors.length, names.length - accessors.length, names.join()];
    }
  JS

  it 'finds them all by every way to the prototype, in one order' do
    shapes = {
      instance:    'Object.getPrototypeOf(document.getElementById("d").style)',
      computed:    'getComputedStyle(document.getElementById("d")).__proto__',
      global:      'CSSStyleProperties.prototype',
      descriptors: 'Object.getOwnPropertyDescriptor(window, "CSSStyleProperties").value.prototype'
    }.transform_values {|path|
      session = simulated_session(app)
      session.visit '/'
      session.evaluate_script("(#{shape_of_prototype})(#{path})")
    }
    expect(shapes.values.uniq.size).to eq(1)
    accessors, data, names = shapes[:instance]
    expect(data).to eq(1)
    expect(accessors).to be > 1000
    expect(names).to start_with('constructor,cssFloat,')
  end

  it 'is a built-in function of the attribute' do
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq(['get backgroundColor', 'set backgroundColor', 0, 1, 'length,name', 'TypeError', 'function get backgroundColor() { [native code] }', 'get background-color', 'TypeError'])
      (() => {
        const { get, set } = Object.getOwnPropertyDescriptor(CSSStyleProperties.prototype, 'backgroundColor');
        let made;
        try { new get(); made = 'made'; } catch (e) { made = e.name; }
        let unbound;
        try { get.call({}); unbound = 'answered'; } catch (e) { unbound = e.name; }
        const dashed = Object.getOwnPropertyDescriptor(CSSStyleProperties.prototype, 'background-color').get;
        return [get.name, set.name, get.length, set.length, Object.getOwnPropertyNames(get).sort().join(), made, String(get), dashed.name, unbound];
      })()
    JS
  end

  it "reads and writes the receiver's declaration, as its realm's" do
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq(['red', 'rgb(255, 0, 0)', 'color: blue;', '', true])
      (() => {
        const el = document.getElementById('d');
        const { get, set } = Object.getOwnPropertyDescriptor(CSSStyleProperties.prototype, 'color');
        const frame = document.body.appendChild(document.createElement('iframe'));
        const theirs = Object.getOwnPropertyDescriptor(frame.contentWindow.CSSStyleProperties.prototype, 'color').get;
        const out = [get.call(el.style), theirs.call(getComputedStyle(el))];
        set.call(el.style, 'blue');
        out.push(el.style.cssText);
        set.call(el.style, null);
        out.push(el.style.cssText);
        out.push(theirs !== get);
        return out;
      })()
    JS
  end

  # The setter's IDL steps: its value converted to a string — a Symbol a TypeError — and the attribute change it makes of
  # an element's `style` delivered to a custom element before it returns, as through the named property.
  it 'converts the value and runs custom element reactions' do
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([1, 1, 'TypeError', 'TypeError'])
      (() => {
        let changes = 0;
        customElements.define('x-observed', class extends HTMLElement {
          static observedAttributes = ['style'];
          attributeChangedCallback() { changes++; }
        });
        const el = document.body.appendChild(document.createElement('x-observed'));
        const { set } = Object.getOwnPropertyDescriptor(CSSStyleProperties.prototype, 'color');
        const out = [];
        el.style.color = 'red';
        out.push(changes);
        set.call(el.style, 'blue');
        out.push(changes - 1);
        for (const write of [() => set.call(el.style, Symbol()), () => { el.style.color = Symbol(); }]) {
          try { write(); out.push('written'); } catch (e) { out.push(e.name); }
        }
        return out;
      })()
    JS
  end
end
