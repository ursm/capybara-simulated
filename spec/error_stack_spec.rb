# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# The `stack` of an error has the page's frames alone: a browser's bindings are no script, and the driver's are none of the
# page's. Each stack is Chrome 159's, but for the name of an inline script; Firefox 162's, of its own format, has the same
# frames.
RSpec.describe "an error's stack" do
  def page_with(script)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body><script>#{script}</script>"]] })
    s.visit '/'
    s
  end

  it "has none of the driver's frames in a worker" do
    s = page_with(<<~'JS')
      window.seen = {};
      const blob = (source) => URL.createObjectURL(new Blob([source], { type: 'text/javascript' }));
      const told = (name) => (e) => { seen[name] = e.data.replace(/blob:[^:]*:\/\/[^:]*?[0-9a-f-]{36}/g, 'worker').split('\n'); };
      const run = (name, source, options) => { const w = new Worker(blob(source), options); w.onmessage = told(name); return w; };
      run('top', 'postMessage(new Error("m").stack)');
      run('module', 'function f() { return new Error("m").stack; }\npostMessage(f())', { type: 'module' });
      run('message', 'onmessage = () => postMessage(new Error("m").stack)').postMessage(1);
      run('timer', 'setTimeout(() => postMessage(new Error("m").stack))');
      run('imported', `importScripts("${blob('self.S = new Error("m").stack')}"); postMessage(S)`);
    JS
    expect(poll_until { s.evaluate_script('Object.keys(seen).length') == 5 }).to be(true)
    expect(s.evaluate_script('seen')).to eq(
      'top'      => ['Error: m', '    at worker:1:13'],
      'module'   => ['Error: m', '    at f (worker:1:23)', '    at worker:2:13'],
      'message'  => ['Error: m', '    at onmessage (worker:1:31)'],
      'timer'    => ['Error: m', '    at worker:1:30'],
      'imported' => ['Error: m', '    at worker:1:10', '    at worker:1:1']
    )
  end

  it "has the page's own, through whatever called them" do
    s = page_with(<<~'JS')
      window.seen = [];
      const note = function note() { seen.push(new Error().stack.replace(/inline:\/\/[^:]*(:\d+){2}/g, 'page')); };
      addEventListener('ping', function listener() { [1].forEach(note); });
      dispatchEvent(new Event('ping'));
    JS
    expect(s.evaluate_script('seen')).to eq(["Error\n    at note (page)\n    at Array.forEach (<anonymous>)\n    at listener (page)\n    at page"])
  end

  it 'is made as V8 makes it' do
    s = page_with(<<~'JS')
      const first = (e) => e.stack.split('\n')[0];
      const thrown = (f) => { try { return f(); } catch (e) { return 'threw ' + e; } };
      class Named extends Error { get name() { return 'Named'; } }
      const held = {};
      Error.captureStackTrace(held);
      window.seen = [
        first(new Error()), first(new TypeError('t')), first(new Named('n')), first(Object.assign(new Error('x'), { name: '' })),
        first(Object.assign(new Error('was'), { message: 'now' })),
        first(Object.assign(new Error(), { name: { toString() { throw 1; } } })), first(held)
      ];
      Error.prepareStackTrace = (e, sites) => [e.message, sites.length, sites[0].getLineNumber() > 0];
      const prepared = [new Error('p').stack];
      Error.prepareStackTrace = () => { throw 'mine'; };
      const failing = new Error('q');
      prepared.push(thrown(() => failing.stack));
      Error.prepareStackTrace = undefined;
      window.prepared = prepared;
    JS
    expect(s.evaluate_script('seen')).to eq(['Error', 'TypeError: t', 'Named: n', 'x', 'Error: was', '<error>', 'Error'])
    expect(s.evaluate_script('prepared')).to eq([['p', 1, true], 'threw mine'])
  end

  # `Error.stackTraceLimit` counts the page's frames alone, however many of the driver's stand between them.
  it 'has as many frames as the page asked for' do
    s = page_with(<<~'JS')
      const names = (e) => e.stack.split('\n').slice(1).map((l) => l.replace(/^ +at /, '').replace(/ ?\(?inline:.*/, ''));
      window.seen = {};
      const target = new EventTarget();
      let depth = 0;
      target.addEventListener('deep', function listener() {
        if (++depth < 6) target.dispatchEvent(new Event('deep'));
        else seen.deep = names(new Error());
      });
      target.dispatchEvent(new Event('deep'));
      (async function outer() {
        await null;
        await (async function inner() { await null; seen.awaited = names(new Error()); })();
      })();
      Error.stackTraceLimit = 3;
      document.body.addEventListener('few', function listener() { seen.few = names(new Error()); });
      (function a() { (function b() { (function c() { document.body.dispatchEvent(new Event('few')); })(); })(); })();
      Error.stackTraceLimit = 1;
      document.body.addEventListener('one', function listener() { seen.one = names(new Error()); });
      document.body.dispatchEvent(new Event('one'));
      Error.stackTraceLimit = 0;
      seen.none = [names(new Error()), Error.stackTraceLimit, Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit')];
      Error.stackTraceLimit = 10;
    JS
    body = 'HTMLBodyElement.listener'
    expect(poll_until { s.evaluate_script('!!seen.awaited') }).to be(true)
    expect(s.evaluate_script('seen')).to eq(
      'deep'    => ['EventTarget.listener'] * 6 + [''],
      'few'     => [body, 'c', 'b'],
      'one'     => [body],
      'none'    => [[], 0, {'value' => 0, 'writable' => true, 'enumerable' => true, 'configurable' => true}],
      'awaited' => ['inner', 'async outer']
    )
  end

  # …of an error made within a page's own `Error.prepareStackTrace` too, whose `stack` V8 formats itself: Chrome's goes on
  # to the frames beneath the first call through the bindings (`listener`, the script's), which are left out here with them.
  it "has none of the driver's frames in a page's prepareStackTrace" do
    s = page_with(<<~'JS')
      Error.prepareStackTrace = function prepare(e) { return e.message === 'outer' ? new Error('inner').stack : 'prepared'; };
      document.body.addEventListener('ping', function listener() { window.seen = new Error('outer').stack; });
      document.body.dispatchEvent(new Event('ping'));
    JS
    expect(s.evaluate_script('seen').lines.map {|line| line[/^ +at ([\w.]+)|^.*/] && ($1 || line.chomp) }).to eq(
      ['Error: inner', 'Error.prepare', 'HTMLBodyElement.listener']
    )
  end

  # (…a script with no name, the page's `eval` or a test's own, is the page's too)
  it 'counts the frames of a script with no name' do
    s = page_with(<<~'JS')
      Error.stackTraceLimit = 50;
      new Error();
      Error.stackTraceLimit = 2;
      const target = new EventTarget();
      eval(`target.addEventListener('ping', function listener() { window.seen = new Error().stack.split('\\n').length - 1; })`);
      eval(`(function a() { (function b() { target.dispatchEvent(new Event('ping')); })(); })()`);
      document.body.addEventListener('ping', () => { window.asked = new Error().stack.split('\n')[1].includes('HTMLBodyElement'); });
    JS
    s.execute_script "document.body.dispatchEvent(new Event('ping'))"
    expect(s.evaluate_script('[seen, asked]')).to eq([2, true])
    expect(page_with("Error.prepareStackTrace = () => { eval('new Error()'); return 'prepared' }; window.seen = new Error().stack").evaluate_script('seen')).to eq('prepared')
  end

  # (…V8's own text of it, that is)
  it 'has as many frames where prepareStackTrace reads it itself' do
    s = page_with(<<~'JS')
      Error.stackTraceLimit = 2;
      document.body.addEventListener('ping', function listener() {
        const e = new Error('m');
        Error.prepareStackTrace = (e, sites) => { window.read = e.stack; return sites.length; };
        window.seen = [e.stack, e.stack];
      });
      (function a() { document.body.dispatchEvent(new Event('ping')); })();
    JS
    expect(s.evaluate_script('seen')).to eq([2, 2])
    expect(s.evaluate_script('read').lines.map {|line| line[/^ +at ([\w.]+)|^.*/] && ($1 || line.chomp) }).to eq(['Error: m', 'HTMLBodyElement.listener', 'a'])
  end

  it 'has all of them under a limit near the highest there is, after a higher one' do
    s = page_with(<<~'JS')
      Error.stackTraceLimit = Infinity;
      new Error();
      Error.stackTraceLimit = 2 ** 31 - 2;
      document.body.addEventListener('ping', function listener() { window.seen = new Error().stack.split('\n').length - 1; });
      (function a() { document.body.dispatchEvent(new Event('ping')); })();
    JS
    expect(s.evaluate_script('seen')).to eq(3)
  end

  it "is what the realm's own Error.prepareStackTrace makes of it, whatever `Error.prototype.constructor` is" do
    s = page_with(<<~'JS')
      Error.prepareStackTrace = (e, sites) => sites.length;
      Error.prototype.constructor = class {};
      window.seen = [new Error().stack];
      delete Error.prototype.constructor;
      seen.push(new Error().stack);
    JS
    expect(s.evaluate_script('seen')).to eq([1, 1])
  end
end
