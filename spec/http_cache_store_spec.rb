# frozen_string_literal: true

require 'capybara/simulated'
require 'digest'
require 'rack'
require_relative 'support/session_teardown'

# A session's HTTP cache behind `rack_fetch` (RFC 9111): what it stores, what it answers from, and what it keeps of what
# was made of a response.
RSpec.describe Capybara::Simulated::Native::HttpCache do
  def store(cache, url, cache_control)
    cache.store(url, 200, nil, {'content-type' => 'application/javascript', 'cache-control' => cache_control}, 'body', nil, {}, false, 0)
  end

  # A navigation is answered by nothing of before the session's last reset, whatever came of it after.
  it 'has no page for a navigation that was asked for before a reset' do
    cache  = described_class.new
    fields = {'cache-control' => 'max-age=60'}
    put    = ->(resets) { cache.store('http://app/p', 200, nil, fields, 'body', nil, {}, false, resets) }
    before = cache.resets
    put.(before)
    expect(cache.lookup_page('http://app/p')).not_to be_nil
    cache.session_reset
    expect(cache.lookup_page('http://app/p')).to be_nil
    put.(before)
    cache.refresh('http://app/p', cache.lookup('http://app/p'), {}, {}, before)
    expect([cache.lookup_page('http://app/p'), cache.lookup('http://app/p').body]).to eq([nil, 'body'])
    cache.refresh('http://app/p', cache.lookup('http://app/p'), {}, {}, cache.resets)
    expect(cache.lookup_page('http://app/p')).not_to be_nil
  end

  # What is made of a response is kept WITH it (http_cache.rs `Derived`): answered while each response its fetch went
  # through is the one the store has, fresh, and never after — a later fetch that replaces it and a `clear` both take it
  # along.
  it "keeps a response's decoded source for as long as it keeps the response" do
    cache = described_class.new
    key   = 'script http://app/a.js http://app'
    store(cache, 'http://app/a.js', 'max-age=60')
    expect(cache.keep_source(key, 'text', {'status' => 200}, nil, ['http://app/a.js'])).to be(true)
    expect(cache.source(key)).to eq(['text', {'status' => 200}, nil])
    expect(cache.source('script http://app/a.js http://other')).to be_nil
    # (…the same URL stored again is another response)
    store(cache, 'http://app/a.js', 'max-age=60')
    expect(cache.source(key)).to be_nil
    cache.keep_source(key, 'kept', nil, nil, ['http://app/a.js'])
    expect(cache.source(key)).to eq(['kept', nil, nil])
    cache.clear
    expect(cache.source(key)).to be_nil
  end

  it 'keeps no source of a fetch one of whose responses it does not have fresh' do
    cache = described_class.new
    store(cache, 'http://app/a.js', 'max-age=60')
    store(cache, 'http://app/stale.js', 'max-age=0')
    expect(cache.keep_source('k', 'text', nil, nil, ['http://app/redirect', 'http://app/a.js'])).to be(false)
    expect(cache.keep_source('k', 'text', nil, nil, ['http://app/stale.js'])).to be(false)
    expect(cache.keep_source('k', 'text', nil, nil, [])).to be(false)
    expect(cache.source('k')).to be_nil
    # (…and one kept through a redirect goes with the redirect's response as with its own)
    store(cache, 'http://app/redirect', 'max-age=60')
    expect(cache.keep_source('k', 'text', nil, nil, ['http://app/redirect', 'http://app/a.js'])).to be(true)
    store(cache, 'http://app/redirect', 'max-age=60')
    expect(cache.source('k')).to be_nil
  end

  it "keeps a font's file with its response, its facts those of one served from the cache" do
    cache = described_class.new
    key   = 'http://app http://app/f.ttf'
    expect(cache.keep_font(key, '/tmp/font.ttf', {'status' => 200, 'cached' => nil}, ['http://app/f.ttf'])).to be(false)
    store(cache, 'http://app/f.ttf', 'max-age=60')
    expect(cache.keep_font(key, '/tmp/font.ttf', {'status' => 200, 'cached' => nil}, ['http://app/f.ttf'])).to be(true)
    expect(cache.font(key)).to eq(['/tmp/font.ttf', {'status' => 200, 'cached' => 'cache'}])
    expect(cache.font('http://other http://app/f.ttf')).to be_nil
    cache.clear
    expect(cache.font(key)).to be_nil
  end

  # (…so many bytes of them, as a browser's disk cache keeps a size: 256 MB, the least recently used going first, down to
  # three quarters of it, and what was made of each with it — and none of more than an eighth of it stored at all)
  it 'keeps 256 MB of responses, the least recently used going first' do
    cache = described_class.new
    body  = 'x' * (4 << 20)
    put   = ->(n) { cache.store("http://app/#{n}", 200, nil, {'cache-control' => 'max-age=60'}, body, nil, {}, false, 0) }
    put.call(0)
    put.call(1)
    expect(cache.keep_source('k1', 'text', nil, nil, ['http://app/1'])).to be(true)
    (2..59).each {|n| put.call(n) }
    cache.lookup('http://app/0')
    (60..64).each {|n| put.call(n) }
    kept = (0..64).select {|n| cache.lookup("http://app/#{n}") }
    expect(kept.size).to be_between(40, 48)
    expect(kept).to include(0, 64)
    expect(kept).not_to include(1)
    expect(cache.source('k1')).to be_nil
    expect(cache.store('http://app/bundle', 200, nil, {'cache-control' => 'max-age=60'}, 'x' * (20 << 20), nil, {}, false, 0)).to be(true)
    expect(cache.store('http://app/huge', 200, nil, {'cache-control' => 'max-age=60'}, 'x' * (33 << 20), nil, {}, false, 0)).to be(false)
  end

  # (…the bytes it keeps counted as they stand: a 304's fields with the response they refresh, a source with the response
  # it was made of — so either takes the store past its 256 MB as the bodies do)
  it 'counts the fields a 304 adds and the sources it keeps against its 256 MB' do
    body   = 'x' * (4 << 20)
    filled = lambda {|count|
      cache = described_class.new
      count.times {|n| cache.store("http://app/#{n}", 200, nil, {'cache-control' => 'max-age=60'}, body, nil, {}, false, 0) }
      cache
    }
    kept = ->(cache, count) { (0...count).count {|n| cache.lookup("http://app/#{n}") } }

    refreshed = filled.call(60)
    refreshed.refresh('http://app/0', refreshed.lookup('http://app/0'), {'x-big' => 'y' * (20 << 20)}, {}, 0)
    refreshed.store('http://app/tiny', 200, nil, {'cache-control' => 'max-age=60'}, 'x', nil, {}, false, 0)
    expect(kept.call(refreshed, 60)).to be < 60

    sourced = filled.call(40)
    40.times {|n| sourced.keep_source("k#{n}", body, nil, nil, ["http://app/#{n}"]) }
    expect(kept.call(sourced, 40)).to be < 40
    expect(sourced.source('k39')).not_to be_nil
  end

  # (…of the pages and JSON an app renders per request, which every use asks it for again, 16 MB past a reset, the least
  # recently used going first: what is fresh stays, and so does what no app renders)
  it 'keeps 16 MB of the pages that are asked for again at each use past a reset' do
    cache = described_class.new
    put   = lambda {|name, type, cache_control|
      cache.store("http://app/#{name}", 200, nil, {'content-type' => type, 'cache-control' => cache_control, 'etag' => '"1"'}, 'x' * (1 << 20), nil, {}, false, 0)
    }
    kept = ->(name) { (0...30).select {|n| cache.lookup("http://app/#{name}/#{n}") } }
    30.times do |n|
      put.call("page/#{n}", 'text/html; charset=utf-8', 'max-age=0, private, must-revalidate')
      put.call("json/#{n}", 'application/json', 'no-cache')
      put.call("fresh/#{n}", 'text/html', 'max-age=600')
      put.call("script/#{n}", 'text/javascript', 'no-cache')
    end
    expect(kept.call('page').size).to eq(30)
    cache.session_reset
    expect(kept.call('page').size + kept.call('json').size).to be_between(8, 16)
    expect(kept.call('page')).to include(29)
    expect(kept.call('page')).not_to include(0)
    expect([kept.call('fresh').size, kept.call('script').size]).to eq([30, 30])
  end

  # (…the file itself by the bytes it was made of, for the process: no cache's, nor a response's)
  it 'keeps one file for a font, by the digest of its bytes' do
    files = Capybara::Simulated::Native::FontFiles.new
    file  = Struct.new(:path)
    expect(files['digest']).to be_nil
    expect(files.keep('digest', file.new('/tmp/font.ttf'))).to eq('/tmp/font.ttf')
    expect(files.keep('digest', file.new('/tmp/again.ttf'))).to eq('/tmp/font.ttf')
    expect(files['digest']).to eq('/tmp/font.ttf')
  end

  # (…a browser's cache, a private one: `private` keeps a response from a shared cache alone, §5.2.2.7)
  it 'stores a private response' do
    cache = described_class.new
    cache.store('http://app/me.json', 200, nil, {'cache-control' => 'max-age=0, private, must-revalidate', 'etag' => 'W/"1"'}, 'body', nil, {}, false, 0)
    entry = cache.lookup('http://app/me.json')
    expect([entry.fresh?, entry.revalidation_headers]).to eq([false, {'If-None-Match' => 'W/"1"'}])
  end

  # (…a 206 never: the store keeps whole responses and combines no ranges — RFC 9111 §3.3, "a cache MUST NOT store
  # incomplete or partial-content responses if it does not support the Range and Content-Range header fields")
  it 'stores no partial response' do
    cache = described_class.new
    fields = {'cache-control' => 'max-age=60', 'content-range' => 'bytes 0-3/10'}
    expect(cache.store('http://app/a.bin', 206, nil, fields, '0123', nil, {}, false, 0)).to be(false)
    expect(cache.lookup('http://app/a.bin')).to be_nil
  end

  # (…a response's `Pragma: no-cache` its Cache-Control's `no-cache`, as Chrome and Firefox both read it — a member of
  # its list, in any case, whatever freshness the response claims beside it)
  it 'revalidates at every use a response that came with Pragma: no-cache' do
    cache = described_class.new
    put   = lambda {|url, pragma|
      cache.store(url, 200, nil, {'cache-control' => 'max-age=60', 'pragma' => pragma, 'etag' => '"1"'}, 'body', nil, {}, false, 0)
      entry = cache.lookup(url)
      [entry.fresh?, entry.no_cache?]
    }
    expect(put.call('http://app/a', 'no-cache')).to eq([false, true])
    expect(put.call('http://app/b', 'x, No-Cache')).to eq([false, true])
    expect(put.call('http://app/c', 'x')).to eq([true, false])
    # (…and what a 304 that brings one makes of a stored response)
    entry = cache.lookup('http://app/c')
    cache.refresh('http://app/c', entry, {'pragma' => 'no-cache'}, {}, 0)
    expect([entry.fresh?, entry.no_cache?]).to eq([false, true])
  end

  # RFC 9111 §4.4: "a cache MUST invalidate the target URI when it receives a non-error status code in response to an
  # unsafe request method" — a 2xx or a 3xx (Fetch "HTTP-network-or-cache fetch"), and what was made of the response
  # goes with it.
  it 'lets go of the response stored for a URL that an unsafe request was answered for without error' do
    cache = described_class.new
    keep  = lambda {
      store(cache, 'http://app/a.js', 'max-age=60')
      cache.keep_source('k', 'text', nil, nil, ['http://app/a.js'])
    }
    [['GET', 200], ['HEAD', 200], ['OPTIONS', 204], ['TRACE', 200], ['POST', 404], ['DELETE', 500], ['PUT', 199]].each do |method, status|
      keep.call
      cache.invalidate('http://app/a.js', method, status, {})
      expect([method, status, cache.lookup('http://app/a.js').nil?, cache.source('k').nil?]).to eq([method, status, false, false])
    end
    [['POST', 200], ['PUT', 204], ['PATCH', 200], ['DELETE', 200], ['POST', 303], ['MKCOL', 201]].each do |method, status|
      keep.call
      cache.invalidate('http://app/a.js', method, status, {})
      expect([method, status, cache.lookup('http://app/a.js'), cache.source('k')]).to eq([method, status, nil, nil])
    end
    # (…of that URL alone, and nothing where none is stored)
    store(cache, 'http://app/b.js', 'max-age=60')
    cache.invalidate('http://app/a.js', 'POST', 200, {})
    expect(cache.lookup('http://app/b.js')).not_to be_nil
  end

  # (…and what its Location and Content-Location name of its origin: a cache MAY — Firefox 162 does, Chrome 159 doesn't)
  it 'lets go of the responses the answer to an unsafe request names' do
    cache = described_class.new
    paths = %w[http://app/posts/1 http://app/posts/2 http://app/posts/3 http://other/posts/1]
    paths.each {|url| store(cache, url, 'max-age=60') }
    cache.invalidate('http://app/posts/new', 'POST', 422, {'location' => '/posts/1'})
    cache.invalidate('http://app/posts/new', 'GET', 200, {'location' => '/posts/1'})
    expect(paths.map {|url| cache.lookup(url) }).to all(be_fresh)
    cache.invalidate('http://app/posts/new', 'POST', 303, {'Location' => 'http://app/posts/1#new', 'content-location' => '2'})
    cache.invalidate('http://app/posts/new', 'POST', 303, {'location' => 'http://other/posts/1'})
    expect(paths.reject {|url| cache.lookup(url) }).to eq(%w[http://app/posts/1 http://app/posts/2])
  end

  # (…by its target URI: a URL's fragment is no part of the request, RFC 9110 §7.1 — Chrome and Firefox answer
  # `/a.svg#two` from what `/a.svg#one` stored)
  it 'stores a response by its URL without the fragment' do
    cache = described_class.new
    store(cache, 'http://app/a.svg#one', 'max-age=60')
    expect([cache.lookup('http://app/a.svg'), cache.lookup('http://app/a.svg#two')]).to all(be_fresh)
    expect(cache.keep_source('k', 'text', nil, nil, ['http://app/a.svg#two'])).to be(true)
    entry = cache.lookup('http://app/a.svg#two')
    cache.refresh('http://app/a.svg#three', entry, {'cache-control' => 'max-age=0'}, {}, 0)
    expect(cache.lookup('http://app/a.svg')).not_to be_fresh
    cache.invalidate('http://app/a.svg#four', 'POST', 200, {})
    expect(cache.lookup('http://app/a.svg#one')).to be_nil
  end

  it 'drops everything on a full clear' do
    cache = described_class.new
    store(cache, 'http://app/a.js', 'max-age=31556952, public, immutable')
    cache.clear
    expect(cache.lookup('http://app/a.js')).to be_nil
  end

  # (…a header a Rack 3 app gives as an Array of its fields read as one: `no-store` given as `['no-store']` stored not
  # at all, an ETag revalidated as it was given)
  it 'reads Array fields as one' do
    cache = described_class.new
    cache.store('http://app/n', 200, nil, {'cache-control' => ['no-store'], 'etag' => '"x"'}, 'body', nil, {}, false, 0)
    expect(cache.lookup('http://app/n')).to be_nil
    cache.store('http://app/e', 200, nil, {'cache-control' => 'no-cache', 'etag' => ['"v1"'], 'content-length' => '4'}, 'body', nil, {}, false, 0)
    entry = cache.lookup('http://app/e')
    expect(entry.revalidation_headers).to eq('If-None-Match' => '"v1"')
  end

  # (…and a 304 updating the stored fields with the ones it carries — a rotated ETag what the next revalidation sends —
  # but for those describing a content it carries none of, and the driver's own: RFC 9111 §3.2, §4.3.4)
  it 'updates what is stored from a 304' do
    cache = described_class.new
    cache.store('http://app/e', 200, nil, {'cache-control' => 'no-cache', 'etag' => '"v1"', 'content-length' => '4', 'set-cookie' => 'a=1'}, 'body', nil, {}, false, 0)
    entry = cache.lookup('http://app/e')
    before = entry.headers
    cache.refresh('http://app/e', entry, {'etag' => '"v2"', 'content-length' => '0', 'set-cookie' => 'b=2'}, {}, 0)
    expect(entry.revalidation_headers).to eq('If-None-Match' => '"v2"')
    expect(entry.headers.slice('content-length', 'set-cookie')).to eq('content-length' => '4')
    expect([entry.no_cache?, before['etag']]).to eq([true, '"v1"'])
    # (…a new Date shortening an Expires; and a 304 that forbids storing it dropping the entry)
    now = Time.now
    cache.store('http://app/x', 200, nil, {'date' => (now - 50).httpdate, 'expires' => (now + 10).httpdate}, 'body', nil, {}, false, 0)
    expiring = cache.lookup('http://app/x')
    cache.refresh('http://app/x', expiring, {'date' => now.httpdate}, {}, 0)
    expect(expiring.fresh?(now + 30)).to be(false)
    cache.refresh('http://app/e', entry, {'cache-control' => 'no-store'}, {}, 0)
    expect(cache.lookup('http://app/e')).to be_nil
  end

  # (…a response that varies answering the requests that present what it varies on as the one it answered did — none of
  # a field matching none — kept with the request that revalidated it, a 304's Vary what it varies on from then; one that
  # varies on `*` matching no request, and not stored: RFC 9111 §4.1)
  it 'answers a varying response to the requests that present what it varies on alike' do
    cache   = described_class.new
    headers = {'cache-control' => 'max-age=60', 'vary' => 'Origin, accept-language'}
    cache.store('http://app/v', 200, nil, headers, 'body', nil, {'HTTP_ACCEPT_LANGUAGE' => 'en', 'HTTP_COOKIE' => 'a=1'}, false, 0)
    entry = cache.lookup('http://app/v')
    expect(entry.varies?).to be(true)
    expect(entry.answers?({'HTTP_ACCEPT_LANGUAGE' => ' en ', 'HTTP_COOKIE' => 'b=2'})).to be(true)
    expect(entry.answers?({'HTTP_ACCEPT_LANGUAGE' => 'en', 'HTTP_ORIGIN' => 'http://other'})).to be(false)
    expect(entry.answers?({'HTTP_ACCEPT_LANGUAGE' => 'ja'})).to be(false)
    expect(entry.answers?({})).to be(false)
    cache.refresh('http://app/v', entry, {'vary' => 'Content-Type'}, {'CONTENT_TYPE' => 'text/plain', 'HTTP_ACCEPT_LANGUAGE' => 'en'}, 0)
    expect(entry.answers?({'CONTENT_TYPE' => 'text/plain'})).to be(true)
    expect(entry.answers?({'HTTP_ACCEPT_LANGUAGE' => 'en'})).to be(false)
    expect(cache.store('http://app/any', 200, nil, {'cache-control' => 'max-age=60', 'vary' => 'Origin, *'}, 'body', nil, {}, false, 0)).to be(false)
    # (…one that varies on nothing, or on nothing the host sends — Accept-Encoding — answering any; a Vary given in two
    # cases — a Rack 2 app's — read as one)
    cache.store('http://app/plain', 200, nil, {'cache-control' => 'max-age=60', 'vary' => ''}, 'body', nil, {'HTTP_ORIGIN' => 'x'}, false, 0)
    expect(cache.lookup('http://app/plain').varies?).to be(false)
    cache.store('http://app/gz', 200, nil, {'cache-control' => 'max-age=60', 'vary' => 'Accept-Encoding'}, 'body', nil, {'HTTP_ACCEPT_ENCODING' => 'gzip'}, false, 0)
    expect(cache.lookup('http://app/gz').varies?).to be(false)
    cache.store('http://app/two', 200, nil, {'cache-control' => 'max-age=60', 'Vary' => 'Origin', 'vary' => 'Cookie'}, 'body', nil, {'HTTP_COOKIE' => 'a=1', 'HTTP_ORIGIN' => 'o'}, false, 0)
    expect(cache.lookup('http://app/two').answers?({'HTTP_COOKIE' => 'a=1'})).to be(false)
    expect(cache.lookup('http://app/two').answers?({'HTTP_COOKIE' => 'a=1', 'HTTP_ORIGIN' => 'o'})).to be(true)
  end

  # (…and what is made of it kept by its URL alone where it varies on no field the host sends: Accept-Encoding)
  it 'keeps no source of a response that varies on a field the host sends' do
    cache = described_class.new
    cache.store('http://app/o.js', 200, nil, {'cache-control' => 'max-age=60', 'vary' => 'Origin'}, 'body', nil, {}, false, 0)
    cache.store('http://app/e.js', 200, nil, {'cache-control' => 'max-age=60', 'vary' => 'Accept-Encoding'}, 'body', nil, {}, false, 0)
    expect(cache.keep_source('o', 'text', nil, nil, ['http://app/o.js'])).to be(false)
    expect(cache.keep_source('e', 'text', nil, nil, ['http://app/e.js'])).to be(true)
  end

  # (…its freshness RFC 9111's: the age it came with taken off its lifetime, the first of two max-ages read, an invalid
  # Expires — "0" the common one — already in the past)
  it 'counts the age a response came with, the first max-age, and an invalid Expires as stale' do
    cache = described_class.new
    now   = Time.now
    cache.store('http://app/aged', 200, nil, {'cache-control' => 'max-age=60', 'age' => '50'}, 'body', nil, {}, false, 0)
    cache.store('http://app/twice', 200, nil, {'cache-control' => 'max-age=60, max-age=1'}, 'body', nil, {}, false, 0)
    cache.store('http://app/expired', 200, nil, {'expires' => '0', 'etag' => '"e"'}, 'body', nil, {}, false, 0)
    expect(cache.lookup('http://app/aged').fresh?(now + 20)).to be(false)
    expect(cache.lookup('http://app/aged').fresh?(now + 5)).to be(true)
    expect(cache.lookup('http://app/twice').fresh?(now + 30)).to be(true)
    expect(cache.lookup('http://app/expired').fresh?(now)).to be(false)
  end
end

# …and the same contract seen from a session, across `reset!`, which keeps the cache as Chrome's and Firefox's profiles keep
# theirs across Capybara's: a response is reused for as long as its own fields allow — by `fetch()`, and by a
# `<script src>` or a `<link>`, whose decoded source the cache keeps with the response and no longer — and what the app
# serves with no freshness (Rails' default `max-age=0, private, must-revalidate`, a `no-cache` JSON) is asked of it again,
# so a test's own database rows reach the page.
RSpec.describe 'asset cache across reset!' do
  let(:hits) { Hash.new(0) }
  let(:served) { {version: 'v1', status: 200} }
  let(:app) {
    lambda {|env|
      path = env['PATH_INFO']
      hits[path] += 1 if env['REQUEST_METHOD'] == 'GET'
      js = {'content-type' => 'application/javascript'}
      case path
      when '/imm-reset.js'   then [200, js.merge('cache-control' => 'max-age=31536000, public, immutable'), ["window.imm = '#{served[:version]}';"]]
      when '/plain-reset.js' then [served[:status], js.merge('cache-control' => 'max-age=3600, public'), ["window.plain = '#{served[:version]}';"]]
      when '/plain-reset.css' then [200, {'content-type' => 'text/css', 'cache-control' => 'max-age=3600'}, ["body { --v: #{served[:version]} }"]]
      when '/scripted'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset=utf-8><link rel=stylesheet href=/plain-reset.css>
          <script src=/imm-reset.js></script><script src=/plain-reset.js></script><body>ok
        HTML
      else [200, {'content-type' => 'text/html'}, ['<html><body>ok<script></script></body></html>']]
      end
    }
  }
  let(:session) { simulated_session(app) }

  def scripted
    session.visit '/scripted'
    session.evaluate_script("[window.imm, window.plain, getComputedStyle(document.body).getPropertyValue('--v').trim()]")
  end

  it 'reuses a fresh response after the reset, as it would before it' do
    expect(scripted).to eq(%w[v1 v1 v1])
    served[:version] = 'v2'
    session.reset!
    expect(scripted).to eq(%w[v1 v1 v1])
    session.evaluate_async_script("const done = arguments[0]; fetch('/plain-reset.js').then(r => r.text()).then(done)")
    expect(hits.values_at('/imm-reset.js', '/plain-reset.js', '/plain-reset.css')).to eq([1, 1, 1])
    # (…and a cold cache asked for runs what the app serves now)
    session.driver.clear_http_cache
    expect(scripted).to eq(%w[v2 v2 v2])
  end

  it 'runs no script of a URL that answers 404 once the cache is cold' do
    expect(scripted[1]).to eq('v1')
    served[:status] = 404
    session.driver.clear_http_cache
    expect(scripted[1]).to be_nil
  end

  # What Rails serves a page and a JSON action by default: `max-age=0, private, must-revalidate`, with the ETag of the
  # body (Rack::ETag) and a 304 for a request whose If-None-Match is it (Rack::ConditionalGet). Stored, never fresh:
  # every use — across a reset too — asks the app, which answers what its database holds now.
  it 'asks the app again for a page and a JSON served with no freshness' do
    name  = 'Alice'
    asked = []
    rails = lambda {|env|
      body = env['PATH_INFO'] == '/me.json' ? %({"name":"#{name}"}) : %(<!DOCTYPE html><meta charset=utf-8><p id="name">#{name}</p>)
      etag = %(W/"#{Digest::MD5.hexdigest(body)}")
      asked << [env['PATH_INFO'], env['HTTP_IF_NONE_MATCH']]
      type = env['PATH_INFO'] == '/me.json' ? 'application/json' : 'text/html'
      headers = {'content-type' => type, 'cache-control' => 'max-age=0, private, must-revalidate', 'etag' => etag}
      env['HTTP_IF_NONE_MATCH'] == etag ? [304, headers, []] : [200, headers, [body]]
    }
    s = simulated_session(rails)
    read = lambda {
      s.visit '/'
      [s.find('#name').text, s.evaluate_async_script("const done = arguments[0]; fetch('/me.json').then(r => r.json()).then(j => done(j.name))")]
    }
    expect(read.call).to eq(%w[Alice Alice])
    s.reset!
    # (…unchanged: the JSON revalidated, the stored body answering the 304 — the page's navigation fetched afresh, as
    # the host's navigations consult no cache)
    expect(read.call).to eq(%w[Alice Alice])
    expect(asked.last(2)).to match([['/', nil], ['/me.json', start_with('W/"')]])
    name = 'Bob'
    s.reset!
    expect(read.call).to eq(%w[Bob Bob])
  end

  # What a Rails app with rack-cors serves its API: `Vary: Origin` on every response — a same-origin fetch, which sends no
  # Origin, answered from the response its last one stored (Chrome and Firefox alike); and one that varies on Cookie
  # asked again once the cookies it was answered with changed.
  it 'answers a fetch from a stored response that varies, where the fetch presents what it varies on alike' do
    count = Hash.new(0)
    s = simulated_session(lambda {|env|
      path = env['PATH_INFO']
      return [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>ok']] unless path.end_with?('.json')

      count[path] += 1
      vary = path == '/origin.json' ? 'Origin' : 'Cookie'
      [200, {'content-type' => 'application/json', 'cache-control' => 'max-age=300, public', 'vary' => vary}, [count[path].to_s]]
    })
    read = lambda {
      s.evaluate_async_script("const done = arguments[0]; Promise.all(['/origin.json', '/cookie.json'].map(u => fetch(u).then(r => r.json()))).then(done)")
    }
    s.visit '/'
    expect(read.call).to eq([1, 1])
    expect(read.call).to eq([1, 1])
    s.execute_script("document.cookie = 'a=1'")
    expect(read.call).to eq([1, 2])
    expect(read.call).to eq([1, 2])
  end

  # (…revalidated where the request matches — its validator sent, the 304 answered from the stored body — and asked
  # afresh where it does not; and a request that may be answered from the cache alone none at all then)
  it 'revalidates a stored response that varies only for a request that presents what it varies on alike' do
    asked = []
    s = simulated_session(lambda {|env|
      return [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>ok']] unless env['PATH_INFO'] == '/me.json'

      asked << env['HTTP_IF_NONE_MATCH']
      headers = {'content-type' => 'application/json', 'cache-control' => 'no-cache', 'etag' => '"v1"', 'vary' => 'Cookie'}
      env['HTTP_IF_NONE_MATCH'] == '"v1"' ? [304, headers, []] : [200, headers, ['1']]
    })
    read = ->(cache = 'default') { s.evaluate_async_script("const done = arguments[0]; fetch('/me.json', {cache: '#{cache}', mode: 'same-origin'}).then(r => r.json(), () => 'error').then(done)") }
    s.visit '/'
    expect([read.call, read.call]).to eq([1, 1])
    expect(asked).to eq([nil, '"v1"'])
    expect(read.call('only-if-cached')).to eq(1)
    s.execute_script("document.cookie = 'a=1'")
    expect(read.call('only-if-cached')).to eq('error')
    expect(read.call).to eq(1)
    expect(asked).to eq([nil, '"v1"', nil])
  end

  # (…and one `no-cache` with no validator, or none of the headers at all, fetched afresh)
  it 'fetches afresh a JSON it cannot revalidate' do
    count = 0
    s = simulated_session(lambda {|env|
      return [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>ok']] unless env['PATH_INFO'].end_with?('.json')

      count += 1
      headers = {'content-type' => 'application/json'}
      headers['cache-control'] = 'no-cache' if env['PATH_INFO'] == '/no-cache.json'
      [200, headers, [count.to_s]]
    })
    read = lambda {
      s.visit '/'
      s.evaluate_async_script("const done = arguments[0]; Promise.all(['/no-cache.json', '/bare.json'].map(u => fetch(u).then(r => r.json()))).then(done)")
    }
    first = read.call
    s.reset!
    expect(read.call).to eq(first.map {|n| n + 2 })
  end
end

# A session's cache is its own — a browser profile's: another session, of the same app or of another one at the same
# URLs (two Rack apps in one process), starts cold and never answers from it.
RSpec.describe 'one HTTP cache per session' do
  it "never answers one session's request from another's response" do
    page = lambda {|label|
      lambda {|env|
        if env['PATH_INFO'] == '/a.js'
          [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=31536000, immutable'}, ["window.app = '#{label}'"]]
        else
          [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/a.js"></script>']]
        end
      }
    }
    one = simulated_session(page.call('one'))
    two = simulated_session(page.call('two'))
    one.visit '/'
    two.visit '/'
    expect([one.evaluate_script('window.app'), two.evaluate_script('window.app')]).to eq(%w[one two])
  end
end

# One fetch per URL per DOCUMENT, as a browser's memory cache gives: the cascade fetches a `<link>`'s sheet and its load
# task asks for it again, a module graph fetches what a `modulepreload` link fetched — and a response with no cache
# headers (every asset of a Rails app in test) crossed Rack twice per page, a failed one three times. A `no-store` one is
# fetched every time it is fetched, and a new document fetches afresh — a `<link>`'s sheet once as it is connected, the
# cascade and its load reading that fetch (sheet_fetch.rs `fetch_begin`).
RSpec.describe 'one fetch per asset per document' do
  def app(hits, extra_headers = {})
    ->(env) {
      path = env['PATH_INFO']
      hits[path] += 1
      case path
      when '/s.css' then [200, {'content-type' => 'text/css'}.merge(extra_headers), ['p { color: rgb(0, 128, 0) }']]
      when '/m.js'  then [200, {'content-type' => 'text/javascript'}.merge(extra_headers), ['document.title = "m";']]
      when '/404.css' then [404, {'content-type' => 'text/css'}, ['']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head>
            <link rel="stylesheet" href="/s.css"><link rel="stylesheet" href="/404.css"><link rel="modulepreload" href="/m.js">
            <script type="module" src="/m.js"></script>
          </head><body><p id="p">p</p></body></html>
        HTML
      end
    }
  end

  def visit_twice(hits, headers = {})
    s = simulated_session(app(hits, headers))
    2.times do
      s.visit '/'
      expect(s.evaluate_script("[getComputedStyle(document.getElementById('p')).color, document.title]")).to eq(['rgb(0, 128, 0)', 'm'])
    end
  end

  # (…a sheet that failed to load as well: the cascade, its `.sheet` and its `error` event asked for it again)
  it 'fetches a stylesheet and a module once per document' do
    hits = Hash.new(0)
    visit_twice(hits)
    expect(hits.values_at('/s.css', '/404.css', '/m.js')).to eq([2, 2, 2])
  end

  # …and a preload of a sheet or a classic script is the fetch its consumer of the same mode takes (HTML's map of
  # preloaded resources) — one of another mode none it matches.
  it 'takes a preloaded sheet and script' do
    hits = Hash.new(0)
    preload_app = ->(env) {
      hits[env['PATH_INFO']] += 1
      case env['PATH_INFO']
      when '/p.css' then [200, {'content-type' => 'text/css'}, ['p { color: rgb(0, 128, 0) }']]
      when '/p.js', '/q.js' then [200, {'content-type' => 'text/javascript'}, ['window.ran = (window.ran || 0) + 1']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html>
          <link rel="preload" as="style" href="/p.css"><link rel="preload" as="script" href="/p.js">
          <link rel="preload" as="script" href="/q.js" crossorigin>
          <link rel="stylesheet" href="/p.css"><script src="/p.js"></script><script src="/q.js"></script><p id="p">p</p>
        HTML
      end
    }
    s = simulated_session(preload_app)
    s.visit '/'
    expect(s.evaluate_script("[getComputedStyle(document.getElementById('p')).color, window.ran]")).to eq(['rgb(0, 128, 0)', 2])
    expect(hits.values_at('/p.css', '/p.js', '/q.js')).to eq([1, 1, 2])
  end

  # …and a failed fetch the element's alone: a link inserted again after its sheet failed fetches it again (Chrome:
  # its memory cache keeps no error), and a preload of another destination is none a sheet takes (HTML's map of
  # preloaded resources keys by it).
  it 'fetches again what failed, and what was preloaded as another destination' do
    hits = Hash.new(0)
    retry_app = ->(env) {
      path = env['PATH_INFO']
      hits[path] += 1
      case path
      when '/flip.css' then hits[path].odd? ? [404, {'content-type' => 'text/css'}, ['']] : [200, {'content-type' => 'text/css'}, ['p { color: rgb(0, 128, 0) }']]
      when '/s.css' then [200, {'content-type' => 'text/css'}, ['p { width: 10px }']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="preload" as="script" href="/s.css"><link rel="stylesheet" href="/flip.css" id="l"><p id="p">p</p>']]
      end
    }
    s = simulated_session(retry_app)
    s.visit '/'
    s.execute_script(<<~JS)
      window.events = [];
      const l = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/flip.css', onload: () => events.push('load'), onerror: () => events.push('error')});
      document.head.append(l, Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/s.css'}));
    JS
    expect(s.evaluate_script("[events, getComputedStyle(document.getElementById('p')).color]")).to eq([['load'], 'rgb(0, 128, 0)'])
    expect(hits.values_at('/flip.css', '/s.css')).to eq([2, 2])
    # (…the same link too, once it obtains another sheet: connected again)
    s.execute_script(<<~JS)
      window.again = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/flip.css?again', onload: () => events.push('again')});
      document.head.append(again);
    JS
    s.execute_script('again.remove(); document.head.append(again)')
    expect(s.evaluate_script('events')).to eq(%w[load again])
    expect(hits['/flip.css']).to eq(4)
  end

  # …and a frame's document is a document of its own: navigated again, it fetches its sheet again (Chrome: a reloaded
  # frame's no-cache sheet and script are fetched anew).
  it 'fetches a frame\'s asset again when the frame loads again' do
    hits = Hash.new(0)
    frame_app = ->(env) {
      path = env['PATH_INFO']
      hits[path] += 1
      case path
      when '/f.css' then [200, {'content-type' => 'text/css'}, ["p { width: #{hits[path] * 10}px }"]]
      when '/f'     then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="stylesheet" href="/f.css"><p id="p">p</p>']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe id="f" src="/f"></iframe>']]
      end
    }
    s = simulated_session(frame_app)
    s.visit '/'
    width = -> { s.within_frame('f') { s.evaluate_script("getComputedStyle(document.getElementById('p')).width") } }
    first = width.call
    s.execute_script("document.getElementById('f').src = '/f?again'")
    expect([first, width.call]).to eq(['10px', '20px'])
  end

  # …and only its OWN memo starts afresh: a frame built while the page loads leaves the page's alone, so a sheet the
  # page links after the frame is still fetched once.
  it 'keeps the page\'s memo while a frame of its own loads' do
    hits = Hash.new(0)
    page_app = ->(env) {
      path = env['PATH_INFO']
      hits[path] += 1
      case path
      when '/s.css', '/t.css' then [200, {'content-type' => 'text/css'}, ['p { color: rgb(0, 128, 0) }']]
      when '/f' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="stylesheet" href="/s.css">']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="stylesheet" href="/s.css"><iframe src="/f"></iframe><link rel="stylesheet" href="/t.css"><p id="p">p</p>']]
      end
    }
    s = simulated_session(page_app)
    s.visit '/'
    expect(s.evaluate_script("getComputedStyle(document.getElementById('p')).color")).to eq('rgb(0, 128, 0)')
    expect(hits.values_at('/s.css', '/t.css')).to eq([2, 1])
  end

  # …a `no-store` sheet once a document as well: the one fetch its link makes as it is connected (HTML "fetch and process
  # the linked resource"), which the cascade and its load read — and a module's: its modulepreload and its script take the
  # one fetch of it, whichever comes first, as its document's module map's entry is one whatever its response's freshness
  # (HTML "fetch a single module script").
  it 'fetches a no-store sheet and a module once a document' do
    hits = Hash.new(0)
    visit_twice(hits, 'cache-control' => 'no-store')
    expect(hits['/s.css']).to eq(2)
    expect(hits['/m.js']).to eq(2)
  end

  it 'fetches a module and its modulepreload once a document, a script between them' do
    hits = Hash.new(0)
    app = ->(env) {
      hits[env['PATH_INFO']] += 1
      case env['PATH_INFO']
      when '/m.js' then [200, {'content-type' => 'text/javascript', 'cache-control' => 'no-store'}, ['document.title += "m"']]
      when '/b.js' then [200, {'content-type' => 'text/javascript'}, ['1']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><title>t</title><link rel="modulepreload" href="/m.js"><script src="/b.js"></script><script type="module" src="/m.js"></script><script type="module">import "/m.js"; document.title += "i"</script>']]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s).to have_title('tmi')
    expect(hits['/m.js']).to eq(1)
  end
end

# What a browser's cache hands to the network however fresh the response it has stored. Each as Chrome 159 and Firefox
# answer the same requests (measured 2026-12-18, ~/.local/share/csim-bench/misc81/reuse_probe.rb), but where noted.
RSpec.describe 'what the HTTP cache lets go of' do
  let(:hits) { Hash.new(0) }
  let(:app) {
    lambda {|env|
      path   = env['PATH_INFO']
      method = env['REQUEST_METHOD']
      n      = (hits["#{method} #{path}"] += 1)
      fresh  = {'content-type' => 'text/plain', 'cache-control' => 'public, max-age=31536000'}
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><form method=post action=/form#sent><button>send</button></form><p>ok</p>']] if path == '/'
      next [200, fresh, ["#{path} #{n}"]] if method == 'GET' && !path.start_with?('/part', '/pragma')
      next [path == '/temporary' ? 307 : 303, {'location' => '/landing'}, []] if %w[/temporary /other].include?(path)

      case path
      when '/gone', '/failed' then [path == '/gone' ? 404 : 500, {'content-type' => 'text/plain'}, ['no']]
      when '/moved'           then [302, {'location' => '/'}, []]
      when '/form'            then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>sent</p>']]
      when '/part'
        if env['HTTP_RANGE']
          [206, fresh.merge('content-range' => 'bytes 0-3/10'), ['0123']]
        else
          [200, fresh, ['0123456789']]
        end
      when '/pragma'          then [200, fresh.merge('pragma' => 'no-cache'), ["pragma #{n}"]]
      when '/pragma-etag'
        fields = fresh.merge('pragma' => 'no-cache', 'etag' => '"1"')
        env['HTTP_IF_NONE_MATCH'] == '"1"' ? [304, fields, []] : [200, fields, ["pragma #{n}"]]
      else [200, {'content-type' => 'text/plain'}, ['done']]
      end
    }
  }
  let(:session) { simulated_session(app).tap { _1.visit '/' } }

  def get(path, options = '{}')
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch(#{path.inspect}, #{options}).then(r => r.text().then(text => `${r.status} ${text}`), () => 'error').then(done);
    JS
  end

  # RFC 9111 §4.4 "Invalidating Stored Responses", which Fetch's "HTTP-network-or-cache fetch" applies to an unsafe
  # request answered with a status of 200 to 399. (Chrome keeps the response a PUT was answered for, and Firefox lets go
  # of one whatever the status — a 404's and a 500's too: the specifications' rule is neither's alone.)
  it 'asks the network again for a URL an unsafe request of it was answered for without error' do
    %w[POST PUT PATCH DELETE].each do |method|
      path = "/#{method.downcase}"
      expect([get(path), get(path)]).to eq(["200 #{path} 1", "200 #{path} 1"])
      expect(get(path, "{method: '#{method}'}")).to eq('200 done')
      expect([get(path), get(path)]).to eq(["200 #{path} 2", "200 #{path} 2"])
    end
    # (…a redirect a non-error status too, whether or not it is followed)
    expect(get('/moved')).to eq('200 /moved 1')
    get('/moved', "{method: 'POST', redirect: 'manual'}")
    expect(get('/moved')).to eq('200 /moved 2')
    # (…and each URL the unsafe request is sent to: a 307's next hop, a POST still — and the one its answer names, a 303's)
    expect([get('/temporary'), get('/other'), get('/landing')]).to eq(['200 /temporary 1', '200 /other 1', '200 /landing 1'])
    expect(get('/other', "{method: 'POST'}")).to eq('200 /landing 2')
    expect(get('/other')).to eq('200 /other 2')
    expect(get('/temporary', "{method: 'POST'}")).to eq('200 done')
    expect([get('/temporary'), get('/landing')]).to eq(['200 /temporary 2', '200 /landing 3'])
  end

  # (…by its target URI, whatever fragment the request's URL carries)
  it 'asks the network again for a URL an unsafe request of it with a fragment was answered for' do
    expect([get('/frag'), get('/frag#a')]).to eq(['200 /frag 1', '200 /frag 1'])
    expect(get('/frag#b', "{method: 'POST'}")).to eq('200 done')
    expect(get('/frag')).to eq('200 /frag 2')
  end

  it 'keeps what it stored for a URL whose unsafe request failed, and one a safe request was made of' do
    %w[/gone /failed].each do |path|
      expect(get(path)).to eq("200 #{path} 1")
      expect(get(path, "{method: 'POST'}")).to match(/\A(404|500) no\z/)
      expect(get(path)).to eq("200 #{path} 1")
    end
    expect(get('/safe')).to eq('200 /safe 1')
    get('/safe', "{method: 'HEAD'}")
    expect(get('/safe')).to eq('200 /safe 1')
  end

  # (…a form's POST, a navigation's request, as a script's — to its action's URL, less the fragment)
  it 'asks the network again for a URL a form was posted to' do
    expect([get('/form'), get('/form')]).to eq(['200 /form 1', '200 /form 1'])
    session.click_button 'send'
    expect(session).to have_text('sent')
    expect(get('/form')).to eq('200 /form 2')
  end

  # A request of a range is the network's, whatever the cache has of the resource, and what answers it is not stored:
  # the next request of the whole resource is answered with all of it (RFC 9111 §3.3 — "a cache MUST NOT use an
  # incomplete response to answer requests unless the response has been made complete, or the request is partial and
  # specifies a range wholly within the incomplete response", §3.4). Firefox sends every such
  # request to the network too; Chrome answers the later ones a 206 it cuts from the whole response it stored.
  it 'sends a request of a range to the network, and answers no request of the whole with what came of it' do
    ranged = "{headers: {Range: 'bytes=0-3'}}"
    expect(get('/part', ranged)).to eq('206 0123')
    expect([get('/part'), get('/part')]).to eq(['200 0123456789', '200 0123456789'])
    expect(get('/part', ranged)).to eq('206 0123')
    expect(hits['GET /part']).to eq(3)
  end

  # A response's `Pragma: no-cache`: RFC 9111 §5.4 leaves it unspecified ("the meaning of 'Pragma: no-cache' in
  # responses was never specified"), and Chrome and Firefox both revalidate such a response at every use, its
  # `max-age` notwithstanding.
  it 'revalidates a response that came with Pragma: no-cache' do
    expect([get('/pragma'), get('/pragma')]).to eq(['200 pragma 1', '200 pragma 2'])
    expect([get('/pragma-etag'), get('/pragma-etag')]).to eq(['200 pragma 1', '200 pragma 1'])
    expect(hits['GET /pragma-etag']).to eq(2)
  end
end
