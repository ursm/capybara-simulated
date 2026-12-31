# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# The `error` a SharedWorker hears of its worker's script (Chrome 159 and Firefox 162, 2026-12-31): a plain Event where the
# script does not parse (HTML "run a worker"), an ErrorEvent of what it threw as it was run, unless its own `onerror` handled
# that — which HTML does not say — with the worker running on, and the page's `window.onerror` hearing nothing of either. What a
# `connect` listener throws, which the two part on, is the worker's alone, as HTML has it.
RSpec.describe "a SharedWorker's error" do
  include PollUntil

  SHARED_WORKER_ERROR_SCRIPTS = {
    'syntax'  => 'let x = ;',
    'throw'   => 'onconnect = (e) => e.ports[0].postMessage("connected"); throw new Error("boom");',
    'handled' => 'onconnect = (e) => e.ports[0].postMessage("connected"); onerror = () => true; throw new Error("boom");',
    'connect' => 'onconnect = (e) => { e.ports[0].postMessage("connected"); throw new Error("boom"); };'
  }.freeze

  let(:session) {
    simulated_session(lambda {|env|
      script = SHARED_WORKER_ERROR_SCRIPTS[env['PATH_INFO'].delete_prefix('/')]
      next [200, {'content-type' => 'text/javascript'}, [script]] if script

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><script>
          log = [];
          onerror = (m) => { log.push('window ' + m); };
          function connect(name, type) {
            const w = new SharedWorker('/' + name, {type, name: type + name});
            w.onerror = (e) => log.push(`${e.constructor.name} ${e.message} ${e.cancelable}`);
            w.port.onmessage = (e) => log.push(e.data);
          }
        </script>
      HTML
    })
  }

  # What the page heard of a worker of the script `name`, `count` things at least.
  def heard(name, type, count)
    session.visit '/page'
    session.execute_script 'connect(...arguments)', name, type
    poll_until { session.evaluate_script('log').size >= count }
    # (…and nothing after: another worker, whose own exception it handled, answers meanwhile)
    before = session.evaluate_script('log.splice(0)')
    session.execute_script 'connect("handled", arguments[0])', type
    poll_until { session.evaluate_script('log').include?('connected') }
    after = session.evaluate_script('log')
    after.delete_at(after.index('connected') || after.size)
    before + after
  end

  %w[classic module].each do |type|
    it "is a plain event where the script does not parse (#{type})" do
      expect(heard('syntax', type, 1)).to eq(['Event undefined false'])
    end

    it "is an ErrorEvent of what the script threw, the worker running on (#{type})" do
      expect(heard('throw', type, 2)).to contain_exactly('ErrorEvent Uncaught Error: boom true', 'connected')
    end

    it "is none of what a listener of the worker threw (#{type})" do
      expect(heard('connect', type, 1)).to eq(['connected'])
    end
  end

  it 'is heard again by the next SharedWorker of a script that does not parse' do
    session.visit '/page'
    2.times do |i|
      session.execute_script 'connect("syntax", "classic")'
      poll_until { session.evaluate_script('log').size > i }
    end
    expect(session.evaluate_script('log')).to eq(['Event undefined false'] * 2)
  end
end
