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
end
