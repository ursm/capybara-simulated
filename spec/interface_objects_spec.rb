# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The interface objects a realm makes ahead of their classes (interface-objects.js) — an SVG element's, a Typed OM
# value's, CSSStyleProperties — are to a page what any other interface's is (Web IDL §3.7.1), whichever of the two it
# comes to first.
RSpec.describe 'interface objects made ahead of their classes' do
  let(:session) { Capybara::Session.new(:simulated, app) }

  let(:app) {
    ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body><iframe srcdoc="<p>x"></iframe>']] }
  }

  before do session.visit '/' end

  def js(source) = session.evaluate_script(source)

  it 'have the properties of one, their constants and static members their own' do
    expect(js(<<~'JS')).to eq([%w[length name prototype], %w[length name prototype parse parseAll], [2, false, false, true], [false, false, false], [1, false, true, false], %w[parse parseAll], true])
      (() => {
        const of = (iface, key) => { const d = Object.getOwnPropertyDescriptor(iface, key); return [d.value, d.writable, d.enumerable, d.configurable]; };
        return [
          Reflect.ownKeys(SVGRectElement), Reflect.ownKeys(CSSStyleValue), of(CSSUnitValue, 'length'), of(SVGRectElement, 'prototype').slice(1),
          of(SVGLength, 'SVG_LENGTHTYPE_NUMBER'), Object.keys(CSSStyleValue), CSSUnitValue.parse === CSSNumericValue.parse
        ];
      })()
    JS
  end

  it 'are the `constructor` of an object of theirs, and what `instanceof` tells it by' do
    expect(js(<<~'JS')).to eq([true, true, true, true, false, true, true, true])
      (() => {
        const rect = document.createElementNS('http://www.w3.org/2000/svg', 'rect'), Rect = SVGRectElement, width = CSS.px(3);
        return [
          rect.constructor === Rect, rect instanceof Rect, rect instanceof SVGGeometryElement, rect instanceof SVGElement, rect instanceof SVGPathElement,
          Object.getPrototypeOf(Rect) === SVGGeometryElement, width instanceof CSSNumericValue,
          document.body.style instanceof CSSStyleProperties && document.body.style.constructor === CSSStyleProperties
        ];
      })()
    JS
  end

  it 'construct as their class does, a subclass of a page\'s and by another\'s prototype too' do
    expect(js(<<~'JS')).to eq(['3px', true, true, '4px', true, 'function', 'TypeError', 'TypeError', 'Illegal constructor'])
      (() => {
        class Width extends CSSUnitValue { get twice() { return this.value * 2; } }
        const width = new Width(4, 'px');
        const thrown = (f) => { try { f(); return 'none'; } catch (e) { return e; } };
        return [
          String(new CSSUnitValue(3, 'px')), width instanceof Width && width.twice === 8, width instanceof CSSUnitValue, String(width),
          Object.getPrototypeOf(Reflect.construct(CSSUnitValue, [1, 'px'], SVGRect)) === SVGRect.prototype, typeof Width.parse,
          thrown(() => CSSUnitValue(3, 'px')).name, thrown(() => new CSSUnitValue()).name, thrown(() => new SVGRectElement()).message.match(/Illegal constructor/)[0]
        ];
      })()
    JS
  end

  it "read `new.target`'s `prototype` once, of another realm's interface too" do
    expect(js(<<~'JS')).to eq([['prototype'], true, true])
      (() => {
        const reads = [], target = new Proxy(function () {}, {get(f, key, receiver) { reads.push(String(key)); return Reflect.get(f, key, receiver); }});
        Reflect.construct(CSSUnitValue, [1, 'px'], target);
        const other = frames[0].CSSUnitValue;
        return [reads, Object.getPrototypeOf(Reflect.construct(CSSUnitValue, [1, 'px'], other)) === other.prototype, !(new other(1, 'px') instanceof CSSUnitValue)];
      })()
    JS
  end

  it 'construct as ever once a page has frozen, copied or deleted them' do
    expect(js(<<~'JS')).to eq([true, '1px', '2px', true])
      (() => {
        const Unit = Object.freeze(CSSUnitValue), copy = {};
        Object.defineProperties(copy, Object.getOwnPropertyDescriptors(globalThis));
        delete globalThis.CSSUnitValue;
        delete globalThis.CSSNumericValue;
        return [Object.isFrozen(Unit), String(new Unit(1, 'px')), String(new copy.CSSUnitValue(2, 'px')), CSS.px(1) instanceof copy.CSSNumericValue];
      })()
    JS
  end

  it 'have no static member in a worker that is a window\'s alone' do
    session.execute_script(<<~'JS')
      const source = `postMessage([Reflect.ownKeys(CSSStyleValue).join(), Reflect.ownKeys(CSSNumericValue).join(), String(new CSSUnitValue(1, 'px').value), 'parse' in CSSStyleValue].join(' '))`;
      new Worker(URL.createObjectURL(new Blob([source]))).onmessage = (e) => { document.title = e.data; };
    JS
    expect(session).to have_title('length,name,prototype length,name,prototype 1 false')
  end

  # (…a page's own function bound to a platform one is no platform function's: a bound function's source, V8's)
  it "read as a platform's functions, a frame's too" do
    expect(js(<<~'JS')).to eq(['function SVGRectElement() { [native code] }', 'function CSSUnitValue() { [native code] }', 'function () { [native code] }'])
      [String(SVGRectElement), Function.prototype.toString.call(frames[0].CSSUnitValue), String(document.createElement.bind(document))]
    JS
  end

  it 'leave an event interface with no constructor a `length` of 0' do
    expect(js('[TextEvent.length, BeforeUnloadEvent.length, TrackEvent.length, PageSwapEvent.length, MouseEvent.length]')).to eq([0, 0, 1, 1, 1])
  end
end
