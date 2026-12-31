# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# The message an uncaught exception is reported with, which HTML leaves to the user agent ("extract error information": "an
# implementation-defined … message"). Chrome and Firefox part on the words, and neither gives a primitive bare: Chrome has
# `Uncaught ` before the text of whatever was thrown, Firefox `uncaught exception: ` before that of what is no Error and
# nothing before an Error's. The driver has Chrome's, whose engine words the errors themselves too.
#
# Chrome 159's figures, Firefox 162's in the comments.
RSpec.describe 'the message of an uncaught exception' do
  def visited(html)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  # The message, and whether the event has the very value and a place.
  def reports(values, way)
    visited(<<~HTML).evaluate_script('got')
      <!doctype html><meta charset=utf-8><body><script>
        var got = [], value;
        onerror = (message, file, line, column, error) => { got.push([message, Object.is(error, value), line > 0 && column > 0]); return true; };
        for (const of of [#{values.join(', ')}]) {
          value = of;
          #{way}
        }
      </script>
    HTML
  end

  let(:thrown) { "document.body.append(Object.assign(document.createElement('script'), {text: 'throw value'}));" }
  let(:given)  { 'reportError(value);' }

  primitives = {
    "'boom'"      => 'Uncaught boom',      # uncaught exception: boom
    "''"          => 'Uncaught ',          # uncaught exception:
    '42'          => 'Uncaught 42',
    '10n'         => 'Uncaught 10',
    'null'        => 'Uncaught null',
    'undefined'   => 'Uncaught undefined',
    "Symbol('s')" => 'Uncaught Symbol(s)'
  }
  errors = {
    "new Error('x')"                                         => 'Uncaught Error: x', # Error: x
    "new TypeError('t')"                                     => 'Uncaught TypeError: t',
    'new Error()'                                            => 'Uncaught Error',    # Error: (with a space)
    "Object.assign(new Error('m'), {name: ''})"              => 'Uncaught m',        # : m
    "Object.assign(new Error('was'), {message: 'is'})"       => 'Uncaught Error: is',
    "Object.assign(new Error('o'), {toString: () => 'own'})" => 'Uncaught Error: o'
  }

  it 'is that of a primitive or an Error with `Uncaught ` before it, thrown or given to `reportError`' do
    expected = (primitives.values + errors.values).map {|message| [message, true, true] }

    expect(reports(primitives.keys + errors.keys, thrown)).to eq(expected)
    expect(reports(primitives.keys + errors.keys, given)).to eq(expected)
  end

  # (…Chrome has `Uncaught ` alone of one given to `reportError`, which tells a page nothing: Firefox's `AbortError: dm`)
  it "is a DOMException's name and message" do
    values   = ["new DOMException('dm', 'AbortError')", "new DOMException('', 'AbortError')"]
    expected = [['Uncaught AbortError: dm', true, true], ['Uncaught AbortError', true, true]]

    expect(reports(values, thrown)).to eq(expected)
    expect(reports(values, given)).to eq(expected)
  end

  # …and `Uncaught exception` where that throws, or there is none (Firefox: `uncaught exception: unknown (can't convert to
  # string)`)
  it 'is the string of any other object that was thrown' do
    values = ['{}', "{toString() { return 'ots'; }}", '[1, 2]', 'function f() {}', '{toString() { throw 1; }}', 'Object.create(null)']

    expect(reports(values, thrown).map(&:first)).to eq(
      ['Uncaught [object Object]', 'Uncaught ots', 'Uncaught 1,2', 'Uncaught function f() {}', 'Uncaught exception', 'Uncaught exception']
    )
  end

  # (Firefox: `uncaught exception: Object`, of each)
  it 'runs nothing of the page for an object given to `reportError`' do
    values = ['{}', "{toString() { document.title = 'ran'; return 'ots'; }}", 'new class Plain {}', '[1, 2]']

    expect(reports(values, "#{given} if (document.title) got.push(document.title);").map(&:first)).to eq(
      ['Uncaught #<Object>', 'Uncaught [object Object]', 'Uncaught #<Plain>', 'Uncaught [object Array]']
    )
  end

  it 'is that of what a listener, a handler or a timer threw' do
    session = visited(<<~HTML)
      <!doctype html><meta charset=utf-8><div onclick="throw 5"></div><script>
        var got = [];
        onerror = (message) => { got.push(message); return true; };
        const div = document.querySelector('div');
        div.addEventListener('click', () => { throw 'listener'; });
        div.click();
        setTimeout(() => { throw new RangeError('timer'); });
      </script>
    HTML

    expect(poll_until { (got = session.evaluate_script('got')).size == 3 && got }).to eq(['Uncaught 5', 'Uncaught listener', 'Uncaught RangeError: timer'])
  end

  # The console's lines, the page's own first: the message a page gave the error since (V8 has the one it was made with
  # in its stack), and what a muted script threw, which the page alone is not told.
  it 'is what the console has, with the stack', :app_answers_every_host do
    page = <<~HTML
      <!doctype html><meta charset=utf-8><body><script>
        const amended = (message) => { const e = new Error('as made'); e.message = message; return e; };
        Promise.reject(amended('rejected'));
        setTimeout(() => { throw amended('thrown'); });
        const frame = document.body.appendChild(document.createElement('iframe'));
        reportError(new frame.contentWindow.Error('of a frame'));
      </script><script src=http://other.test/muted.js></script>
    HTML
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, ["throw new Error('muted');"]] if env['PATH_INFO'] == '/muted.js'

      [200, {'content-type' => 'text/html; charset=utf-8'}, [page]]
    })
    session.driver.start_tracing
    session.visit '/'
    session.has_css?('body', wait: 0)

    lines = session.driver.browser.trace.steps.flat_map(&:console).map {|line| line[:message].to_s }
    expect(lines.map {|line| line.lines.first.chomp }).to contain_exactly(
      'Uncaught (in promise) Error: rejected',
      'Uncaught Error: thrown',
      'Uncaught Error: of a frame',
      '[csim] script threw in http://other.test/muted.js : Uncaught Error: muted'
    )
    expect(lines).to all(match(/\n    at /))
  end

  # …and at its Worker, whose event has no `error`: the value is of the worker's (null in both browsers)
  it "is a worker's as well" do
    session = visited(<<~HTML)
      <!doctype html><meta charset=utf-8><script>
        var got = [];
        for (const code of ["throw 'boom'", "throw new TypeError('t')", "reportError('rp')", 'var = ;']) {
          const source = `onerror = (message, file, line, column, error) => { postMessage([message, typeof error]); };`;
          const worker = new Worker(URL.createObjectURL(new Blob([source + code])));
          const at     = got.push([]) - 1;
          worker.onmessage = ({data}) => { got[at].push(data); };
          worker.onerror   = (e) => { got[at].push([e.message, e.error === null]); e.preventDefault(); };
        }
      </script>
    HTML

    expect(poll_until { (got = session.evaluate_script('got')).flatten(1).size == 7 && got }).to eq(
      [
        [['Uncaught boom', 'string'], ['Uncaught boom', true]],
        [['Uncaught TypeError: t', 'object'], ['Uncaught TypeError: t', true]],
        [['Uncaught rp', 'string'], ['Uncaught rp', true]],
        # (…a script that does not parse is not run: a plain event, HTML "run a worker" and Firefox, where Chrome has its message)
        [[nil, false]]
      ]
    )
  end
end
