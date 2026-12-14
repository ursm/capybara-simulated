# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A nested worker is made on its maker's thread, while the window's may be ending its maker — a navigation, a
# `terminate()` — which takes the workers that one has made with it: one made as it goes is not left running with no one
# to terminate it, asking the server on behalf of a page that is gone.
RSpec.describe 'a worker made as its maker is ended' do
  let(:asked) { [] }
  let(:app) {
    scripts = {
      '/maker.js'  => "onmessage = () => { new Worker('/nested.js'); }; postMessage('up');",
      '/nested.js' => "setInterval(() => fetch('/asked'), 20);"
    }
    lambda {|env|
      asked << true if env['PATH_INFO'] == '/asked'
      next [200, {'content-type' => 'text/javascript'}, [scripts[env['PATH_INFO']]]] if scripts.key?(env['PATH_INFO'])

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
    }
  }

  {
    'a navigation'  => ->(session) { session.visit '/next' },
    'a terminate()' => ->(session) { session.execute_script('worker.terminate()') }
  }.each do |how, ending|
    it "goes with it: #{how}" do
      session = simulated_session(app)
      session.visit '/'
      session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        window.worker = new Worker('/maker.js');
        worker.onmessage = () => done();
      JS
      # (…the nested worker's record put off until its maker's is dropped)
      host  = session.driver.browser.instance_variable_get(:@worker_host)
      began = Queue.new
      ended = Queue.new
      allow(host).to receive(:worker_new).and_wrap_original {|original, *args|
        began << true
        ended.pop(timeout: 5)
        original.call(*args)
      }
      allow(host).to receive(:worker_drop).and_wrap_original {|original, *args|
        original.call(*args).tap { ended << true }
      }
      session.execute_script('worker.postMessage(1)')
      expect(began.pop(timeout: 5)).to be true
      ending.call(session)
      session.evaluate_async_script('setTimeout(arguments[0], 300)')
      expect(asked).to be_empty
      expect(session.driver.browser.instance_variable_get(:@workers)).to be_empty
    end
  end
end
