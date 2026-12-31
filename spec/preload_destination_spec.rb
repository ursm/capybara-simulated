# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A `<link rel=preload>` fetches by the preload destination its `as` names (HTML "translate a preload destination":
# `fetch`, `font`, `image`, `script`, `style`, `track`, ASCII case-insensitively) — and one whose `as` names none
# (missing, empty, no keyword, `audio`, `worker`) fetches nothing and fires no event, as Chrome and Firefox make no
# request for it, until a change of its `as` names one; nor does one whose `media` does not match, until it does. An
# `as` set to the value it had changes nothing (Chrome: one request). A `data:` URL that does not parse is a network
# error (Fetch "scheme fetch"), the preload's load an `error`.
RSpec.describe 'a preload’s destination' do
  it 'fetches by its `as`, and nothing for one naming no destination' do
    requested = []
    app = lambda {|env|
      requested << env['PATH_INFO'] unless env['PATH_INFO'] == '/'
      next [200, {'content-type' => 'text/plain'}, ['x']] unless env['PATH_INFO'] == '/'
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset="utf-8"><script>window.seen = [];</script>
        <link rel=preload href="/none" onload="seen.push('none load')" onerror="seen.push('none error')">
        <link rel=preload as="" href="/empty" onload="seen.push('empty load')" onerror="seen.push('empty error')">
        <link rel=preload as="bogus" href="/bogus" onload="seen.push('bogus load')" onerror="seen.push('bogus error')">
        <link rel=preload as="FETCH" href="/fetch" onload="seen.push('fetch load')" onerror="seen.push('fetch error')">
        <link rel=preload as="font" href="/font" onload="seen.push('font load')" onerror="seen.push('font error')">
        <link rel=preload as="audio" href="/audio" onload="seen.push('audio load')" onerror="seen.push('audio error')">
        <link rel=preload as="worker" href="/worker" onload="seen.push('worker load')" onerror="seen.push('worker error')">
        <link id=later rel=preload href="/later" onload="seen.push('later load')" onerror="seen.push('later error')">
        <link id=print rel=preload as="fetch" media="print" href="/print" onload="seen.push('print load')">
        <link id=same rel=preload as="script" href="/same" onload="seen.push('same load')">
        <link rel=preload as="image" href="data:nocomma" onload="seen.push('bad data load')" onerror="seen.push('bad data error')">
        <script>
          setTimeout(() => {
            document.getElementById('later').as = 'script';
            document.getElementById('print').media = 'all';
            document.getElementById('same').setAttribute('as', 'script');
            // (…a barrier: a preload connected after the change, whose load comes after any it made)
            const barrier = document.createElement('link');
            Object.assign(barrier, { rel: 'preload', as: 'fetch', href: '/barrier', onload: () => seen.push('barrier load') });
            document.head.append(barrier);
          }, 100);
        </script>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    # (…an `as` set to the value it had fetching nothing again: no second `same load` before the barrier's)
    got = poll_until { (seen = s.evaluate_script('window.seen')).include?('barrier load') && seen }
    loads = ['bad data error', *%w[barrier fetch font later print same].map {|n| "#{n} load" }]
    expect([got.sort, requested.sort]).to eq([loads, %w[/barrier /fetch /font /later /print /same]])
  end

  # …and so does one whose `type` names none of its destination's MIME types the browser reads ("matches"), until a change of
  # it does — which a change from one that matched asks for nothing (Chrome 159; Firefox 162 too).
  it 'fetches one of a `type` its destination has, and not again as that changes' do
    requested = []
    types     = {
      'image/png' => 'image', 'image/unknown' => 'image', 'font/ttf' => 'font', 'font/none' => 'font', 'text/javascript1.5' => 'script', 'text/foo' => 'script',
      'text/css' => 'style', 'text/plain' => 'style', 'text/vtt' => 'track', 'nonsense' => 'fetch'
    }
    page      = types.map {|type, as| "<link rel=preload as=#{as} type='#{type}' href='/#{type}'>" }.join
    s         = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{page}<body>"]] if env['PATH_INFO'] == '/'

      requested << env['PATH_INFO'].delete_prefix('/')
      [200, {'content-type' => 'text/plain'}, ['x']]
    })
    s.visit '/'
    fetched = %w[font/ttf image/png nonsense text/css text/javascript1.5 text/vtt]
    expect(poll_until { requested.size == fetched.size }).to be true
    expect(requested.sort).to eq(fetched)
    s.execute_script(<<~JS)
      const at = (type) => document.querySelector(`[type="${type}"]`);
      at('image/png').type = 'image/gif';
      at('text/css').removeAttribute('type');
      at('font/none').type = 'font/woff2';
      at('text/foo').removeAttribute('type');
    JS
    expect(poll_until { s.evaluate_script('0') && requested.size == fetched.size + 2 }).to be true
    expect(requested.last(2)).to eq(%w[font/none text/foo])
  end

  # A preload of an image with an `imagesrcset` fetches the source that selects, with an `href` or none.
  it 'fetches the image its `imagesrcset` selects' do
    requested = []
    s         = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, [<<~HTML]] if env['PATH_INFO'] == '/'
        <!doctype html><meta charset=utf-8>
        <link rel=preload as=image href="/default" imagesrcset="/200 200w, /400 400w, /800 800w" imagesizes=400px>
        <link rel=preload as=image imagesrcset="/x1 1x, /x2 2x">
        <link rel=preload as=image href="/x1b" imagesrcset="/x2b 2x">
        <link rel=preload as=fetch href="/fetch" imagesrcset="/not 1x">
        <link rel=preload as=fetch imagesrcset="/not 1x"><body>
      HTML

      requested << env['PATH_INFO']
      [200, {'content-type' => 'text/plain'}, ['x']]
    })
    s.visit '/'
    expect(poll_until { requested.size == 4 }).to be true
    expect(requested).to eq(%w[/400 /x1 /x1b /fetch])
  end

  # …and nothing where that has no candidate and there is no `href`: not the page itself.
  it 'fetches nothing for an `imagesrcset` of no candidate' do
    requested = []
    s         = simulated_session(lambda {|env|
      requested << env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset=utf-8>
        <link rel=preload as=image imagesrcset="/a 0w"><link rel=preload as=image href="/b" imagesrcset="/a 0w"><body>
      HTML
    })
    s.visit '/'
    expect(poll_until { requested.include?('/b') }).to be true
    expect(requested).to eq(%w[/ /b])
  end

  # A `modulepreload` of `text`, a module preload destination as HTML has it, fails with no request in Chrome 159 and Firefox 162,
  # though both import one `with {type: 'text'}` (2027-01-01).
  it 'is none of a module that is a text' do
    requested = []
    s = simulated_session(lambda {|env|
      requested << env['PATH_INFO']
      next [200, {'content-type' => 'text/plain'}, ['x']] unless env['PATH_INFO'] == '/'

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>']]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], link = Object.assign(document.createElement('link'), {rel: 'modulepreload', as: 'text', href: '/a'});
      link.onload = link.onerror = async (e) => done([e.type, (await import('/b', {with: {type: 'text'}})).default]);
      document.head.append(link);
    JS
    expect([got, requested]).to eq([%w[error x], %w[/ /b]])
  end

  # A request's blob URL entry is had as its URL is parsed (Fetch), so a link has the blob its URL named as it was inserted.
  it 'has the blob of a URL revoked once the link is in' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const hint = (rel, as, revoked) => new Promise((resolve) => {
        const link = Object.assign(document.createElement('link'), {rel, href: URL.createObjectURL(new Blob(['body { z-index: 7 }'], {type: 'text/css'}))});
        if (as) link.as = as;
        link.onload = link.onerror = (e) => resolve(e.type);
        if (revoked) URL.revokeObjectURL(link.href);
        document.head.append(link);
        URL.revokeObjectURL(link.href);
      });
      Promise.all([hint('preload', 'style'), hint('preload', 'fetch'), hint('prefetch'), hint('stylesheet'), hint('modulepreload', 'style'), hint('preload', 'style', true)]).then((events) => done([...events, getComputedStyle(document.body).zIndex]));
    JS
    expect(got).to eq(%w[load load load load load error 7])
  end
end
