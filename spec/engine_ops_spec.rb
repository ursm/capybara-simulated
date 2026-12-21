# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A realm's engine ops (`__dom`, dom.rs `register`) are functions of the realm's own, each made as the realm's bindings
# first read it: until then a lazy data property holds its place, which its function replaces — in the realm whose
# `__dom` it is, whichever realm's code reads it first (another realm's bindings reach a window's through `engineOf`).
RSpec.describe 'engine ops', engine_global: true do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><iframe id=fr srcdoc="<p>x"></iframe>']] }) }

  before { session.visit '/' }

  it "makes an op's function in its own realm, whichever realm reads it first" do
    expect(session.evaluate_script(<<~JS)).to eq([true, false, true, true])
      (() => {
        const w = document.getElementById('fr').contentWindow;
        const op = w.__dom.nowNanos;
        return [
          Object.getPrototypeOf(op) === w.Function.prototype,
          op === __dom.nowNanos,
          Object.getPrototypeOf(__dom.nowNanos) === Function.prototype,
          typeof op() === 'number'
        ];
      })()
    JS
  end

  it 'keeps each op a data property, the one function from its first read on' do
    expect(session.evaluate_script(<<~JS)).to eq(['function', true, true, true, true, false])
      (() => {
        const d = Object.getOwnPropertyDescriptor(__dom, 'xpathPrefixes');
        return [typeof d.value, d.writable, d.enumerable, d.configurable, __dom.xpathPrefixes === d.value, 'prototype' in d.value];
      })()
    JS
  end
end
