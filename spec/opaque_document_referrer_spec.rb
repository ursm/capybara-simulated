# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A document of an opaque origin — a sandboxed frame's — refers as none, whatever the policy the element that navigates
# sets: Referrer Policy "determine request's referrer", "If document's origin is an opaque origin, return no referrer".
# Chrome 158 sends no Referer for any of these; Firefox 159 refers by the frame's URL (measured 2026-12-10). The spec wins.
RSpec.describe 'a navigation by a document of an opaque origin' do
  include PollUntil

  let(:log) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      log << [path, env['QUERY_STRING'], env['HTTP_REFERER']]
      body = case path
             when '/' then '<iframe sandbox="allow-scripts allow-popups" src="/frame"></iframe>'
             when '/frame'
               <<~HTML
                 <a id=blank referrerpolicy=unsafe-url target=_blank href="/dest?blank">b</a>
                 <iframe referrerpolicy=unsafe-url src="/dest?nested"></iframe>
               HTML
             else 'dest'
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
  }

  it "sends no Referer for its nested frame's load under the container's referrerpolicy=unsafe-url" do
    session.visit '/'
    nested = poll_until { session.evaluate_script('1') && log.find {|path, query, _| path == '/dest' && query == 'nested' } }
    expect(nested[2]).to be_nil
  end

  it 'sends no Referer for its link into a new window under referrerpolicy=unsafe-url' do
    session.visit '/'
    poll_until { session.evaluate_script('1') && log.any? {|path, _| path == '/frame' } }
    session.within_frame(0) { session.find('#blank').click }
    blank = poll_until { session.evaluate_script('1') && log.find {|path, query, _| path == '/dest' && query == 'blank' } }
    expect(blank[2]).to be_nil
  end
end
