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

  # (…Chrome 159 and Firefox 162, 2026-12-30: one request and one entry, where HTML has each link make its own)
  describe 'of the same URL as one under way' do
    let(:page) { '<!doctype html><meta charset="utf-8"><body>page' }
    let(:session) {
      simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'

        requests << env['PATH_INFO']
        sleep 0.1
        [200, {'content-type' => 'text/html', 'cache-control' => 'no-store'}, [page]]
      }).tap {|session| session.visit '/' }
    }

    # What `steps` comes to: the requests made, the entries filed and the events of `a` and `b`, two links of `/p`.
    def outcome(steps)
      requests.clear
      events = session.evaluate_async_script(<<~JS)
        const done = arguments[0], events = [];
        performance.clearResourceTimings();
        const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
        const link = (name, more = {}) => {
          const link = Object.assign(document.createElement('link'), {rel: 'prefetch', href: '/p', ...more});
          for (const type of ['load', 'error']) link.addEventListener(type, () => events.push(name + ' ' + type));
          return document.head.appendChild(link);
        };
        (async () => { #{steps}; await wait(300); done([performance.getEntriesByType('resource').length, events]); })();
      JS
      [requests.size, *events]
    end

    it 'shares its request, its entry and its load' do
      expect(outcome("link('a'); link('b')")).to eq([1, 1, ['a load', 'b load']])
      expect(outcome("link('a'); await wait(30); link('b', {as: 'style'})")).to eq([1, 1, ['a load', 'b load']])
      expect(outcome("link('a'); await wait(200); link('b')")).to eq([2, 2, ['a load', 'b load']])
      # (…each with the first's event: Firefox's; Chrome checks no `integrity` of a prefetch)
      expect(outcome("link('a', {integrity: 'sha256-abcd'}); link('b')")).to eq([1, 1, ['a error', 'b error']])
      # (…Chrome's; Firefox shares it)
      expect(outcome("link('a'); link('b', {crossOrigin: 'anonymous'})")).to eq([2, 2, ['a load', 'b load']])
    end

    it 'has the load of one the first link gives up' do
      expect(outcome("const a = link('a'); link('b'); a.remove()")).to eq([1, 1, ['b load']])
      expect(outcome("const a = link('a'); await wait(30); link('b'); a.remove()")).to eq([1, 1, ['b load']])
      expect(outcome("const a = link('a'); await wait(30); link('b'); a.href = '/q'")).to eq([2, 2, ['b load', 'a load']])
      expect(outcome("const a = link('a'); link('b'); await wait(30); stop()")).to eq([1, 1, ['a error', 'b error']])
    end

    # (…HTML's; Chrome 159 tells it of the later alone, Firefox 162 of none)
    it 'has a load of each of the requests a link moved into another document made' do
      expect(outcome("const f = document.body.appendChild(document.createElement('iframe')), a = link('a'); await wait(30); f.contentDocument.head.append(a)")).to eq([2, 1, ['a load', 'a load']])
    end

    it 'is one of its own where the link was removed, or is inserted again once it is over' do
      expect(outcome("const a = link('a'); await wait(30); a.remove(); link('b')")).to eq([2, 2, ['b load']])
      expect(outcome("const a = link('a'); await wait(200); a.remove(); document.head.append(a)")).to eq([2, 2, ['a load', 'a load']])
    end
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
