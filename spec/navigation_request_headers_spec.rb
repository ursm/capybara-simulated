# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A navigation tells the server its client upgrades insecure requests (Upgrade Insecure Requests §3.2.1), a page's, a
# frame's and a form's alike, which no other request does. (Chrome 159 and Firefox 162)
RSpec.describe "a navigation's Upgrade-Insecure-Requests" do
  it 'is sent with each, and with nothing else' do
    asked   = {}
    session = simulated_session(->(env) {
      asked[env.values_at('REQUEST_METHOD', 'PATH_INFO')] = env['HTTP_UPGRADE_INSECURE_REQUESTS']
      page = '<!DOCTYPE html><meta charset=utf-8><iframe src=/frame></iframe><form method=post action=/form><button>Go</button></form>'
      [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page : 'other']]
    })
    session.visit '/'
    session.evaluate_async_script("const done = arguments[0]; fetch('/fetched').then(() => done())")
    session.click_button 'Go'
    expect(asked).to include(
      %w[GET /]        => '1',
      %w[GET /frame]   => '1',
      %w[POST /form]   => '1',
      %w[GET /fetched] => nil
    )
  end
end
