# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# A navigation is a fetch as any other, which the HTTP cache answers where it has a fresh response (Fetch
# "HTTP-network-or-cache fetch"; RFC 9111). What each example expects is what Chrome 159 and Firefox 162 both do, a
# `visit`'s navigation as a link's, unless it says otherwise. What a POST's page is shown of again is
# form_submission_request_spec.rb's.
RSpec.describe 'a navigation the HTTP cache answers', :app_answers_every_host do
  FRESH = '/doc?max-age=600'

  let(:requests) { [] }
  let(:refreshing) { '' }
  let(:self_refresh) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      requests << "#{env['REQUEST_METHOD']} #{env['PATH_INFO']}"
      fields = {'content-type' => 'text/html', 'access-control-allow-origin' => '*'}
      fields['cache-control'] = env['QUERY_STRING'] unless env['QUERY_STRING'].empty?
      next [200, {'content-type' => 'text/html', 'cache-control' => 'max-age=600', **self_refresh}, ["<!doctype html>#{refreshing} #{requests.size}"]] if env['PATH_INFO'] == '/refreshing' && requests.count('GET /refreshing') < 3
      next [303, {'location' => FRESH}, []] if env['REQUEST_METHOD'] == 'POST' && env['PATH_INFO'] == '/update'
      next [301, {'location' => '/landed', 'cache-control' => 'max-age=600'}, []] if env['PATH_INFO'] == '/moved'

      [200, fields, ["<!doctype html><meta charset=\"utf-8\"><body>#{env['PATH_INFO']} #{requests.size}"]]
    })
  }

  def navigation = session.evaluate_script("(({type, transferSize, encodedBodySize, deliveryType}) => [type, transferSize, encodedBodySize > 0, deliveryType])(performance.getEntriesByType('navigation')[0])")
  def docs = requests.count {|r| r.end_with?(' /doc') }

  before { session.visit FRESH }

  it 'makes no request of a page it has fresh, whatever navigates to it' do
    text = session.text
    expect(navigation).to eq(['navigate', 300 + session.evaluate_script('performance.getEntriesByType("navigation")[0].encodedBodySize'), true, ''])
    session.visit '/other'
    session.visit FRESH
    expect([session.text, navigation]).to eq([text, ['navigate', 0, true, 'cache']])
    session.visit '/other'
    session.go_back
    expect(navigation).to eq(['back_forward', 0, true, 'cache'])
    session.visit '/other'
    session.execute_script("location = '#{FRESH}'")
    expect(session).to have_text(text)
    expect(docs).to eq(1)
  end

  it 'makes none for a frame' do
    session.visit '/other'
    session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {src: '#{FRESH}'}))")
    session.within_frame(0) { expect(session).to have_text('/doc') }
    expect(docs).to eq(1)
    expect(session.evaluate_script("performance.getEntriesByType('resource').map((e) => [e.initiatorType, e.transferSize, e.deliveryType])")).to eq([['iframe', 0, 'cache']])
  end

  it 'asks again for one reloaded, stale, never to be stored, or posted to since' do
    session.refresh
    expect(docs).to eq(2)
    %w[/doc?no-cache /doc?max-age=0 /doc?no-store /doc].each do |url|
      expect { 2.times { session.visit url } }.to change { docs }.by(2)
    end
    session.visit '/other'
    session.execute_script("document.body.innerHTML = '<form method=post action=\"#{FRESH}\"></form>'; document.forms[0].submit()")
    expect(session).to have_text('/doc')
    session.visit '/other'
    expect { session.visit FRESH }.to change { docs }.by(1)
  end

  it 'asks again for the page a POST redirects to' do
    session.visit '/other'
    session.execute_script("document.body.innerHTML = '<form method=post action=/update></form>'; document.forms[0].submit()")
    expect(session).to have_text('/doc')
    expect(docs).to eq(2)
  end

  {
    'a <meta http-equiv=refresh>' => ['<meta http-equiv="refresh" content="0">', {}],
    'a Refresh header'            => ['', {'refresh' => '0'}]
  }.each do |what, (markup, fields)|
    context "with #{what}" do
      let(:refreshing) { markup }
      let(:self_refresh) { fields }

      it 'asks again for the page that refreshes itself' do
        session.visit '/refreshing'
        expect(session).to have_text('/refreshing')
        expect(requests.count('GET /refreshing')).to eq(3)
      end
    end
  end

  it "keeps the page and another site's frame of it apart" do
    frame = "document.body.append(Object.assign(document.createElement('iframe'), {src: 'http://www.example.com#{FRESH}'}))"
    session.visit 'http://other.test/'
    framed = -> {
      session.execute_script(frame)
      session.within_frame(session.all('iframe').last) { expect(session).to have_text('/doc') }
      docs
    }
    expect([framed.(), framed.()]).to eq([2, 2])
    session.visit "http://www.example.com#{FRESH}"
    expect(docs).to eq(3)
  end

  it 'follows a redirect it has fresh' do
    2.times { session.visit '/moved' }
    expect(session).to have_current_path('/landed')
    expect(requests.tally.values_at('GET /moved', 'GET /landed')).to eq([1, 2])
  end

  it 'answers a script with what a navigation stored, and a navigation with what a script did' do
    fetched = ->(url) { session.evaluate_async_script("const done = arguments[1]; fetch(arguments[0]).then((r) => r.text()).then(done)", url) }
    session.visit '/other'
    expect(fetched.(FRESH)).to include('/doc')
    expect(docs).to eq(1)
    fetched.('/doc?max-age=700')
    session.visit '/doc?max-age=700'
    expect([docs, navigation[1]]).to eq([2, 0])
  end

  # (…a cache is partitioned by the page's site, and what a document of another origin was given opaquely is not its:
  # WPT preload/prefetch-document)
  it "asks for a page another origin's document had fetched" do
    session.visit 'http://other.test/'
    session.evaluate_async_script("const done = arguments[0]; fetch('http://www.example.com/doc?max-age=800').then((r) => r.text()).then(done)")
    expect { session.visit 'http://www.example.com/doc?max-age=800' }.to change { docs }.by(1)
  end
end

# RFC 9111 §5.2.1: what a request's own Cache-Control asks of the cache.
RSpec.describe "a request's Cache-Control" do
  # (…no-cache: Firefox 162's validation, Chrome 159's a fetch of the whole; max-age as both. `only-if-cached` and
  # `max-age` it is within take the stored one in both)
  it 'has a fresh response validated where it says so' do
    seen    = []
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] unless env['PATH_INFO'] == '/data'

      seen << env['HTTP_IF_NONE_MATCH']
      next [304, {'etag' => '"1"'}, []] if env['HTTP_IF_NONE_MATCH']

      [200, {'content-type' => 'text/plain', 'cache-control' => 'max-age=600', 'etag' => '"1"'}, ['data']]
    })
    session.visit '/'
    fetched = ->(fields) {
      seen.clear
      text = session.evaluate_async_script("const done = arguments[1]; fetch('/data', {headers: arguments[0]}).then((r) => r.text()).then(done)", fields)
      [text, seen.dup]
    }
    expect(fetched.({})).to eq(['data', [nil]])
    expect(fetched.({})).to eq(['data', []])
    expect(fetched.({'Cache-Control' => 'max-age=0'})).to eq(['data', ['"1"']])
    expect(fetched.({'Cache-Control' => 'no-cache'})).to eq(['data', ['"1"']])
    expect(fetched.({'Cache-Control' => 'max-age=300'})).to eq(['data', []])
    expect(fetched.({'Cache-Control' => 'only-if-cached'})).to eq(['data', []])
  end
end
