# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `console` and `CSS` are Web IDL namespaces, their bindings generated from their IDL (gen_bindings `namespace`): every
# member the IDL gives — the Console Standard's table / group / count / time / assert, which an app calls, and the Typed
# OM's factory for each unit (typed_om_values_spec.rb) — with its
# arguments converted and its `length`; the namespace object a non-enumerable global of its own class string, its
# [[Prototype]] %Object.prototype% (console's an empty object over it, as the Console Standard requires). Chrome and
# Firefox agree on all of it, and neither converts `console.table`'s `properties` nor `console.dir`'s `options`
# (`console.table([], 5)`, `console.dir({}, 5)` no error there, measured 2026-12-10), where the IDL's sequence<DOMString>
# and `object?` would throw: the engines are followed over the text, which whatwg/console#21 and #249 hold open — a
# logging call that throws breaks its page. A label is a DOMString in both, a Symbol one a TypeError.
RSpec.describe 'the console and CSS namespaces' do
  let(:session) {
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>']] })
    s.visit '/'
    s
  }

  it 'are namespace objects with the members their IDL gives' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const desc = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k); return [d.writable, d.enumerable, d.configurable]; };
        const threw = (f) => { try { f(); return 'ok'; } catch (e) { return e.constructor.name; } };
        const proto = Object.getPrototypeOf(console);
        return [
          desc(window, 'console'), desc(window, 'CSS'), desc(console, 'log'), desc(CSS, 'supports'),
          Object.prototype.toString.call(console), Object.prototype.toString.call(CSS),
          proto !== Object.prototype && Object.getPrototypeOf(proto) === Object.prototype && Object.getOwnPropertyNames(proto).length,
          Object.getPrototypeOf(CSS) === Object.prototype,
          Object.keys(console).length, Object.keys(CSS).slice(0, 2), Object.keys(CSS).length,
          [CSS.supports.length, CSS.escape.length, console.assert.length, console.timeLog.length],
          [threw(() => new console.log()), threw(() => CSS.supports()), threw(() => console.count(Symbol())), threw(() => console.table([], 5)), threw(() => console.dir({}, 5))],
          [CSS.supports('color', 'red'), CSS.supports('display: grid'), CSS.supports('color: nope'), CSS.escape('1a')]
        ];
      })()
    JS
    expect(got).to eq([
      [true, false, true], [true, false, true], [true, true, true], [true, true, true],
      '[object console]', '[object CSS]', 0, true, 19, %w[escape supports], 66, [1, 1, 0, 0],
      %w[TypeError TypeError TypeError ok ok], [true, true, false, '\\31 a']
    ])
  end

  # The Console Standard's Logger: an assertion's "Assertion failed" before its data, a count and a timer by label, a group
  # indenting the lines in it.
  it 'logs as the Console Standard says' do
    browser = session.driver.browser
    browser.start_trace
    lines = []
    allow(browser).to receive(:log_console) {|level, message| lines << [level.to_s, message] }
    session.execute_script(<<~JS)
      console.assert(true, 'never');
      console.assert(false, 'x is %d', 1);
      console.assert(false);
      console.count(); console.count('a'); console.count();
      console.countReset('b');
      console.group('g');
      console.table([1]);
      console.groupEnd();
      console.time('t');
      console.timeEnd('t');
      console.timeEnd('t');
    JS
    expect(lines.first(8)).to eq([
      ['assert', 'Assertion failed: x is %d 1'], ['assert', 'Assertion failed'],
      ['count', 'default: 1'], ['count', 'a: 1'], ['count', 'default: 2'],
      ['warn', "Count for 'b' does not exist"], ['group', 'g'], ['table', '  [1]']
    ])
    expect(lines[8]).to match(['timeEnd', /\At: \d+(\.\d+)? ms\z/])
    expect(lines[9]).to eq(['warn', "Timer 't' does not exist"])
  end
end
