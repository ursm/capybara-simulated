# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# What a job's or a lifecycle's step has the host do is the registry's committed already (browser.rb `sw_run`), so a raise
# of the host's in the middle of it — a bug, a fetch's error — must not pass the rest by: a job left unsettled holds its
# scope's queue for good, and every later job there (a register() equivalent to it joins it) waits on it with it.
RSpec.describe 'Service Worker jobs after a host raise' do
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>main</body>']]
      when '/scope/sw.js' then [200, {'content-type' => 'text/javascript'}, ['']]
      else [404, {'content-type' => 'text/plain'}, ['nope']]
      end
    }
  }

  # The browser's `name` raises the first time it is called.
  def raise_once(browser, name)
    raised = false
    browser.singleton_class.send(:define_method, name) do |*args, **kw, &blk|
      unless raised
        raised = true
        raise 'host broke'
      end
      super(*args, **kw, &blk)
    end
  end

  def register(session, label)
    session.execute_script(<<~JS)
      navigator.serviceWorker.register('/scope/sw.js', {scope: '/scope/'}).then(
        (r) => log.push('#{label} ' + (r.installing || r.waiting || r.active).state),
        (e) => log.push('#{label} ' + e.name)
      );
    JS
  rescue RuntimeError => e
    raise unless e.message == 'host broke'
  end

  def settled(session, label)
    poll_until { session.evaluate_script('log').find { |l| l.start_with?("#{label} ") } }
  rescue RuntimeError => e
    raise unless e.message == 'host broke'

    retry
  end

  {
    # A script fetch that raised fails its job, as one the network failed does.
    sw_update_fetch: 'TypeError',
    # …a step's raise lets the rest of the step's commands run: the job's promises settled, the next job's run queued.
    sw_tell_realms:  'installing',
    # …and a worker state's: the worker asked for its install event all the same.
    sw_tell_workers: 'installing'
  }.each do |name, first|
    it "settles the job and the next one at its scope after #{name} raised" do
      session = simulated_session(app)
      session.visit '/'
      session.execute_script('window.log = []')
      raise_once(session.driver.browser, name)
      register(session, 'first')
      expect(settled(session, 'first')).to eq("first #{first}")
      register(session, 'second')
      expect(settled(session, 'second')).to start_with('second ')
      session.execute_script('navigator.serviceWorker.getRegistration("/scope/").then((r) => { window.active = r.active; })')
      expect(poll_until { session.evaluate_script('window.active?.state') == 'activated' }).to be(true)
    end
  end
end
