# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a script the test runs answers with: WebDriver §13.2's "JSON clone" of its value, as Capybara's Selenium driver
# hands it back in Chrome 159 and Firefox 162, whose answers the figures here are (2026-12-28) unless said otherwise.
RSpec.describe 'the answer of a script' do
  let(:app) {
    lambda {|env|
      body = env['PATH_INFO'] == '/' ? '<p id="p" class="a b">x</p><input type="file" id="i"><iframe id="f" src="/f"></iframe>' : '<p id="q">in</p>'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
    }
  }
  let(:session) { simulated_session(app).tap {|s| s.visit '/' } }

  def answers(*scripts)
    scripts.map {|script| session.evaluate_script(script) }
  end

  it 'is nil for a number JSON has none of, and an Integer for a whole one' do
    expect(answers('NaN', 'Infinity', '-Infinity', 'undefined')).to eq([nil, nil, nil, nil])
    expect(answers('[NaN, 1, undefined]', '({n: NaN})')).to eq([[nil, 1, nil], {'n' => nil}])
    expect(answers('-0', '2.0', '1.5', '2 ** 53', '1e21')).to eql([0, 2, 1.5, 9007199254740992, 1e21])
  end

  # (…a Symbol's and a BigInt's too, of which WebDriver says nothing)
  it 'is an empty hash for what has no properties of its own to show' do
    scripts = ['function () {}', '() => 1', 'class A {}', 'Symbol("x")', '10n', 'new Map([[1, 2]])', 'new Set([1])', '/x/', 'new Error("no")', 'new ArrayBuffer(3)']
    expect(answers(*scripts)).to all(eq({}))
    expect(session.evaluate_script('({f() {}, s: Symbol("q"), b: [1n]})')).to eq('f' => {}, 's' => {}, 'b' => [{}])
  end

  it 'has the enumerable properties of an object, those it inherits too, or what its own toJSON returns' do
    expect(session.evaluate_script('Object.create({a: 1}, {b: {value: 2}, c: {value: 3, enumerable: true}})')).to eq('a' => 1, 'c' => 3)
    expect(answers('({toJSON() { return NaN; }, a: 1})', 'Object.assign([1, 2], {toJSON() { return 7; }})', '({toJSON: 3})')).to eq([nil, 7, {'toJSON' => 3}])
  end

  it 'is an array for a collection' do
    expect(answers('p.classList', '(function () { return arguments; })(1, "a")', 'i.files')).to eq([%w[a b], [1, 'a'], []])
    expect(session.evaluate_script('document.querySelectorAll("p")').map {|e| e[:id] }).to eq(%w[p])
  end

  # Where the two part, the text's: a `toJSON` that is not the object's own is not called (Chrome's; Firefox has the Date's
  # ISO string and the URL's href), an array is one of WebDriver's collections alone and any other object its keys
  # (Firefox's; Chrome has these arrays), a function's own properties included.
  it 'goes by WebDriver where Chrome and Firefox part' do
    expect(session.evaluate_script('new Date(0)')).to eq({})
    expect(session.evaluate_script('new URL("http://a.test/b")')).to include('href' => 'http://a.test/b', 'toJSON' => {})
    expect(session.evaluate_script('new Uint8Array([5, 6])')).to eq('0' => 5, '1' => 6)
    expect(session.evaluate_script('Object.assign(() => 1, {a: 1})')).to eq('a' => 1)
  end

  it 'raises for an object that holds itself, and has one held twice both times' do
    expect { session.evaluate_script('(() => { const o = {}; o.o = [o]; return o; })()') }.to raise_error(RustyRacer::RuntimeError, /cyclic/)
    expect(session.evaluate_script('(() => { const o = {a: 1}; return [o, o]; })()')).to eq([{'a' => 1}, {'a' => 1}])
  end

  # …whole or not at all: Selenium's raises from 100 levels, its Ruby client's limit, in Chrome and in Firefox — here from
  # 251, what the engine hands over, which cut the rest off untold. The arguments of a script likewise.
  it 'raises for a value nested too deep, as a script given one does' do
    nested = ->(levels) { "(() => { let a = 1; for (let i = 0; i < #{levels}; i++) a = i % 2 ? [a] : {a}; return a; })()" }
    given  = ->(levels) { levels.times.inject(1) {|a, i| i.odd? ? [a] : {'a' => a} } }
    expect(session.evaluate_script(nested.(250))).to eq(given.(250))
    [251, 5000].each do |levels|
      expect { session.evaluate_script(nested.(levels)) }.to raise_error(RustyRacer::RuntimeError, /nested more than 250 levels/)
      expect { session.evaluate_async_script("arguments[0](#{nested.(levels)})") }.to raise_error(RustyRacer::RuntimeError, /nested more than 250 levels/)
    end
    count = '((a, n = 0) => { for (; typeof a === "object"; n++) a = a[0] ?? a.a; return n; })(arguments[0])'
    expect(session.evaluate_script(count, given.(250))).to eq(250)
    expect { session.evaluate_script('1', given.(251)) }.to raise_error(ArgumentError, /nested more than 250 levels/)
  end

  it 'is a reference to a window, by its handle' do
    window, frame = 'window-fcc6-11e5-b4f8-330a88ab9d7f', 'frame-075b-4da1-b6ba-e579c2d3230a'
    expect(session.evaluate_script('window')).to eq(window => session.current_window.handle)
    popup = session.evaluate_script('open("/f")')
    expect(popup.keys).to eq([window])
    expect(session.windows.map(&:handle)).to include(popup[window]).and(include(session.current_window.handle))
    expect(session.evaluate_script('(() => { const popup = open("/f"); popup.close(); return [popup, popup]; })()')).to match([{window => a_kind_of(String)}] * 2)
    expect(session.evaluate_script('[frames[0]]')).to match([{frame => a_kind_of(String)}])
    session.within_frame('f') { expect(session.evaluate_script('top')).to eq(window => session.current_window.handle) }
    expect(session.evaluate_script('[{__window: 0}, {__frame: 1}]')).to eq([{'__window' => 0}, {'__frame' => 1}])
  end

  it 'is the same of an asynchronous script' do
    expect(session.evaluate_async_script('arguments[0]([NaN, 1n, () => 1, p.classList])')).to eq([nil, {}, {}, %w[a b]])
  end

  # `evaluate_script` runs `return <text>`, as Capybara's Selenium driver, Cuprite and capybara-playwright-driver all do:
  # the text is an expression, whose value is the answer.
  it 'is that of the expression evaluate_script is given, a statement a syntax error' do
    expect(answers('1; 2', '{a: 1}', '(1, 2)', "'use strict'")).to eq([1, {'a' => 1}, 2, 'use strict'])
    ['var a = 1; a + 1', 'const b = 1; b', 'if (true) 1', 'throw new Error("no")', 'try { 1 } catch {}'].each do |statements|
      expect { session.evaluate_script(statements) }.to raise_error(RustyRacer::RuntimeError, /SyntaxError/), statements
    end
    # (…a line break after `return` ends the statement: a comment on a line of its own before the expression)
    expect(session.evaluate_script("// one\n1")).to be_nil
    expect(session.evaluate_script('arguments[0] + arguments[1]', 1, 2)).to eq(3)
  end
end
