# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# An interim response — the 103 Early Hints an app sends by Rack's `rack.early_hints`, as Rails' `send_early_hints` does —
# in the entries of the timeline (Resource Timing §4.3 `firstInterimResponseStart`, `responseStart`): a navigation's, its
# frame's in the page's, a script's request's. Chrome 159's and Firefox 162's answers (2026-12-31), each as many
# milliseconds after its request as here.
RSpec.describe 'an interim response', :every_host_local do
  let(:session) {
    simulated_session(lambda {|env|
      path, hinted = env['PATH_INFO'], env['QUERY_STRING'].include?('hint')
      if hinted
        sleep 0.2
        env['rack.early_hints'].call('link' => '</x.css>; rel=preload; as=style')
        sleep 0.1
        env['rack.early_hints'].call({})
      end
      sleep 0.2
      headers = {'content-type' => 'text/html', 'access-control-allow-origin' => '*'}
      headers['timing-allow-origin'] = '*' if path == '/timed'
      [200, headers, [path == '/page' ? '<!DOCTYPE html><iframe id=f src="/frame?hint"></iframe>' : 'hello']]
    })
  }

  let(:told) { 'const told = (e) => [e.firstInterimResponseStart && e.firstInterimResponseStart - e.requestStart, e.finalResponseHeadersStart - e.requestStart, e.responseStart - e.requestStart].map((ms) => Math.round(ms));' }

  def fetched(url)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0]; #{told}
      fetch('#{url}').then((r) => r.text()).then(() => setTimeout(() => done(told(performance.getEntriesByName(new URL('#{url}', location).href)[0])), 10));
    JS
  end

  it "is when a script's response started, its headers after it" do
    session.visit 'http://a.test/'
    expect(fetched('/sub?hint')).to eq([200, 500, 200])
    expect(fetched('/plain')).to eq([0, 200, 200])
  end

  it 'is told of another origin where that lets it be' do
    session.visit 'http://a.test/'
    expect(fetched('http://b.test/timed?hint')).to eq([200, 500, 200])
    expect(fetched('http://b.test/untimed?hint')).to eq([0, 0, 0])
  end

  it "is a page's and a frame's too" do
    session.visit 'http://a.test/page?hint'
    expect(session.evaluate_script("(() => { #{told} return told(performance.getEntriesByType('navigation')[0]); })()")).to eq([200, 500, 200])
    expect(session.evaluate_script('performance.timing.responseStart - performance.timing.requestStart')).to be_between(200, 201)
    expect(session.evaluate_script("(() => { #{told} return told(performance.getEntriesByType('resource')[0]); })()")).to eq([200, 500, 200])
    expect(session.evaluate_script("(() => { #{told} return told(f.contentWindow.performance.getEntriesByType('navigation')[0]); })()")).to eq([200, 500, 200])
  end

  it "is none of a page's that has none" do
    session.visit 'http://a.test/'
    expect(session.evaluate_script("(() => { #{told} return told(performance.getEntriesByType('navigation')[0]); })()")).to eq([0, 200, 200])
  end
end
