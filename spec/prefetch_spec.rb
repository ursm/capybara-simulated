# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML "link type prefetch": a request that says its purpose (Fetch "HTTP-network-or-cache fetch": `Sec-Purpose`), whose
# response the HTTP cache may have for the navigation to come.
RSpec.describe 'a <link rel=prefetch>' do
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      requests << [env['PATH_INFO'], env['HTTP_SEC_PURPOSE'], env['HTTP_ACCEPT'].start_with?('text/html')] if env['PATH_INFO'].start_with?('/p')
      [200, {'content-type' => 'text/html', 'cache-control' => 'max-age=300'}, ['<!doctype html><meta charset="utf-8"><body>page']]
    }).tap {|session| session.visit '/' }
  }

  def insert(rel, href)
    session.execute_script(<<~JS, rel, href)
      const link = window.link = Object.assign(document.createElement('link'), {rel: arguments[0]});
      if (arguments[0] === 'preload') link.as = 'image';
      link.setAttribute('href', arguments[1]);
      for (const type of ['load', 'error']) link.addEventListener(type, () => (window.events ??= []).push(type));
      document.head.append(link);
    JS
  end

  # (…Chrome 159 and Firefox 162 both)
  it 'says its purpose, and the navigation to what it fetched makes no request' do
    insert('prefetch', '/page')
    expect(poll_until { session.evaluate_script('window.events') }).to eq(['load'])
    session.visit '/page'
    expect(session).to have_text('page')
    expect(requests).to eq([['/page', 'prefetch', true]])
    expect(session.evaluate_script("performance.getEntriesByType('navigation')[0].transferSize")).to eq(0)
  end

  # (…Chrome 159 and Firefox 162 both)
  it 'is fetched once more by a change of its href, not of its crossorigin' do
    insert('prefetch', '/p1')
    poll_until { session.evaluate_script('window.events?.length') == 1 }
    session.execute_script("link.crossOrigin = 'anonymous'")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(requests.size).to eq(1)
    session.execute_script("link.href = '/p2'")
    poll_until { session.evaluate_script('window.events.length') == 2 }
    expect(requests.size).to eq(2)
  end

  # HTML "create a link request" makes none of an `href` that does not parse, and nothing is processed of it (Firefox
  # 162; Chrome 159 fires `error`).
  %w[prefetch stylesheet preload modulepreload].each do |rel|
    it "fires nothing where its href names no URL, as #{rel}" do
      insert(rel, 'https://exa mple.com/')
      session.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(session.evaluate_script('window.events')).to be_nil
      insert(rel, 'nothing:here')
      expect(poll_until { session.evaluate_script('window.events') }).to eq(['error'])
    end
  end
end
