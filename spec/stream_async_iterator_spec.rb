# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A ReadableStream's asynchronous iterator prototype object (Web IDL §3.7.10.2): its [[Prototype]]
# %AsyncIteratorPrototype%, whose @@asyncIterator it inherits, its own keys `next`, `return` and a @@toStringTag
# "ReadableStream AsyncIterator" (not writable, configurable). Chrome 159 and Firefox 162, measured 2026-12-22: exactly
# that. (WPT streams/readable-streams/async-iterator.any.js holds the [[Prototype]] and the string keys.)
RSpec.describe "a ReadableStream's async iterator prototype" do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><p>x</p>']] })
  }

  before { session.visit '/' }

  it 'extends %AsyncIteratorPrototype% and names its class' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const it = new ReadableStream().values(), proto = Object.getPrototypeOf(it);
        const tag = Object.getOwnPropertyDescriptor(proto, Symbol.toStringTag);
        return [
          Object.getPrototypeOf(proto) === Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype),
          Reflect.ownKeys(proto).map(String), Object.prototype.toString.call(it), tag.writable, tag.configurable,
          it[Symbol.asyncIterator]() === it
        ];
      })()
    JS
    expect(got).to eq([true, ['next', 'return', 'Symbol(Symbol.toStringTag)'], '[object ReadableStream AsyncIterator]', false, true, true])
  end
end
