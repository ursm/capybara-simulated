# frozen_string_literal: true

require 'capybara/simulated/runtime_shared'
require 'capybara/simulated/host_fns'

# The host functions the bindings call (`hostObject.<name>`, and testdriver's `RustyRacer.host.<name>`) are the ones the
# host attaches — HostFns' table, a worker's own (Browser#run_worker `worker_fns`), and those a runtime attaches itself
# (`attach('@…')`) — and the table holds none no one calls: a name renamed on one side, or dropped, turns this red.
RSpec.describe 'host functions' do
  lib  = File.expand_path('../lib/capybara/simulated', __dir__)
  read = ->(glob) { Dir[File.join(lib, glob)].sort.map {|path| File.read(path) }.join("\n") }

  called = lambda {
    bindings = read.call('js/src/**/*.js').scan(/\bhostObject\.([A-Za-z]\w*)/).flatten
    harness  = File.read(File.expand_path('wpt/resources/testdriver.js', __dir__)).scan(/\bRustyRacer\.host\.([A-Za-z]\w*)/).flatten
    (bindings + harness - ['RustyRacer']).to_set
  }
  attached = lambda {
    ruby   = read.call('*.rb')
    worker = ruby[/^ +worker_fns = \{\n(.*?)^ +\}\n/m, 1].scan(/^ +'(\w+)' +=>/).flatten
    (Capybara::Simulated::HostFns::BROWSER.keys + worker + ruby.scan(/\battach\('@(\w+)'/).flatten).to_set
  }

  it 'answers every name the bindings call' do
    expect(called.call - attached.call).to be_empty
  end

  it 'has no entry no one calls' do
    expect(Capybara::Simulated::HostFns::BROWSER.keys.to_set - called.call).to be_empty
  end
end
