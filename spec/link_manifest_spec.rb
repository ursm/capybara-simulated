# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/https_app_host'

# A `<link rel=manifest>` fetches nothing as its page loads: HTML `rel=manifest` fetches the manifest of a web
# application not installed "when the user agent deems it necessary. For example, when the user chooses to install the
# web application", which a test never does — Firefox 162 makes no request for it on load (Chrome 159 does, measured
# 2026-12-17). It is still a link type the element supports (`relList.supports`), and a link that is a preload too still
# preloads, as both engines do.
RSpec.describe 'a manifest link', :https do
  it 'makes no request for its manifest, and fires no event' do
    requested = []
    app = lambda {|env|
      unless env['PATH_INFO'] == '/'
        # (…each request with the destination it was made for: a preload's `as=fetch` is `empty`, a manifest's `manifest`)
        requested << [env['PATH_INFO'], env['HTTP_SEC_FETCH_DEST']]
        next [200, {'content-type' => 'application/manifest+json'}, ['{}']]
      end
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset="utf-8"><script>window.seen = [];</script>
        <link rel=manifest href="/app.webmanifest" onload="seen.push('manifest load')" onerror="seen.push('manifest error')">
        <link rel="manifest preload" as="fetch" href="/preloaded.json" onload="seen.push('preload load')">
        <script>
          setTimeout(() => {
            document.querySelector('link[rel=manifest]').href = '/changed.webmanifest';
            // (…a barrier: a preload connected after the change, whose load comes after any request it made)
            const barrier = document.createElement('link');
            Object.assign(barrier, { rel: 'preload', as: 'fetch', href: '/barrier', onload: () => seen.push('barrier load') });
            document.head.append(barrier);
          }, 100);
        </script>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    got = poll_until { (seen = s.evaluate_script('window.seen')).include?('barrier load') && seen }
    supported = s.evaluate_script("document.createElement('link').relList.supports('manifest')")
    expect([got.sort, requested.sort, supported]).to eq([
      ['barrier load', 'preload load'],
      [['/barrier', 'empty'], ['/preloaded.json', 'empty']],
      true
    ])
  end

  # (…nor for an icon, which a browser shows in its tab: Chrome 159 and Firefox 162 both fetch one after `load`, and
  # `/favicon.ico` for a page that names none, which HTML leaves to the user agent)
  it 'is no more fetched than an icon, named or not' do
    requested = []
    app = lambda {|env|
      requested << env['PATH_INFO']
      next [200, {'content-type' => 'image/png'}, ['']] unless %w[/ /bare].include?(env['PATH_INFO'])

      icons = '<link rel=icon href="/icon.png"><link rel="shortcut icon" href="/shortcut.ico">' if env['PATH_INFO'] == '/'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{icons}<p>page"]]
    }
    s = simulated_session(app)
    %w[/ /bare].each do |path|
      s.visit path
      # (…a barrier: a request made well after `load`)
      s.evaluate_async_script("setTimeout(() => fetch('/barrier').then(() => arguments[0]()), 200)")
    end
    expect(requested).to eq(%w[/ /barrier /bare /barrier])
  end
end
