source 'https://rubygems.org'

gemspec

gem 'nokogiri'

group :development, :test do
  gem 'flatware-rspec', '~> 2.4' # multi-process spec runs (`flatware rspec spec`); the WPT / capybara-shared gates are
                                 # sharded to feed it, and it self-balances from the RSpec example-status file (see
                                 # spec/support/example_persistence.rb — includes the fork discipline flatware requires).
                                 # Pinned: Gemfile.lock is gitignored, so an unconstrained major bump would hit CI unbisectably.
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
