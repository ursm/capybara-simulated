# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A response's headers are read by name ASCII case-insensitively — a Rack 2 app may spell one any way: a redirect's
# `Location` and its target's `Content-Type` alike.
RSpec.describe 'response header names in any case' do
  it 'follows a redirect and types a page whatever case their headers are in' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/'   then [302, {'LoCaTiOn' => '/to'}, ['']]
      when '/to' then [200, {'CONTENT-TYPE' => 'text/plain'}, ['<b>plain</b>']]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    expect([s.current_path, s.evaluate_script('document.contentType')]).to eq(['/to', 'text/plain'])
  end
end

# …and ASCII case-insensitively only (RFC 9110 §5.1): a name Unicode case folding would make one (`ſet-cookie`, its long
# s folding to `s`) is no such field.
RSpec.describe 'response header names compared ASCII case-insensitively' do
  it 'stores the cookie a fetch is set in any ASCII case, and none of a name only case folding matches' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/set' then [200, {'ſet-cookie' => 'folded=1', 'SET-COOKIE' => 'kept=1', 'content-type' => 'text/plain'}, ['']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script("fetch('/set').then(() => { window.done = true; })")
    expect(poll_until { s.evaluate_script('window.done && document.cookie') }).to eq('kept=1')
  end
end
