source 'https://rubygems.org'

gemspec

gem 'nokogiri'

group :development, :test do
  # Multi-process spec runs (`flatware rspec spec`); the WPT / capybara-shared gates are sharded to feed it, and it
  # self-balances from the RSpec example-status file (see spec/support/example_persistence.rb — includes the fork
  # discipline flatware requires). 2.4.0 and the commit that lets Ruby 4.1 in, until a release has it; pinned, as
  # Gemfile.lock is gitignored and a moving version would hit CI unbisectably.
  git 'https://github.com/briandunn/flatware', ref: '5fbccda334ca44ee34f1f9800b037067ad0afc4d' do
    gem 'flatware'
    gem 'flatware-rspec'
  end
  gem 'launchy'            # required by Capybara's shared save_and_open_page spec
  gem 'puma'               # for Capybara's :server tests (also used by spec helper)
  gem 'rack-test'
  gem 'rake',              require: false
  gem 'rake-compiler',     require: false # builds the native ext (ext/csim_native: V8 engine + native DOM) for dev/CI
  gem 'rspec',             '~> 3.13'
  gem 'selenium-webdriver' # bench/run.rb under :selenium
  gem 'stackprof',         require: false # sampling profiler for perf investigations
  gem 'sinatra',           '>= 4.0'
  gem 'websocket-driver'   # server side of the WebSocket spec's in-process echo app (Action Cable's own framing lib)
  gem 'actioncable'        # self-contained Action Cable end-to-end spec (standalone async-adapter server + the gem's own JS client)
end
