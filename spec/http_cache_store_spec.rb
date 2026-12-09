# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# The process-wide HTTP cache behind `rack_fetch`: what survives a per-test reset. A real
# browser keeps `Cache-Control: immutable` responses across navigations and tests alike (the
# URL is content-addressable, so a kept entry can't shadow a later test's response); anything
# else is dropped at reset so test-local server state reaches the app on the next visit.
RSpec.describe Capybara::Simulated::Native::HttpCache do
  def store(cache, url, cache_control)
    cache.store(url, 200, {'content-type' => 'application/javascript', 'cache-control' => cache_control}, 'body', nil)
  end

  # What is made of a response is kept WITH it (http_cache.rs `Derived`): answered while each response its fetch went
  # through is the one the store has, fresh, and never after — a reset that drops the response, a later fetch that
  # replaces it and a `clear` all take it along.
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
    cache.keep_source(key, 'text', nil, nil, ['http://app/a.js'])
    cache.clear_volatile
    expect(cache.source(key)).to be_nil

    store(cache, 'http://app/a.js', 'max-age=60, immutable')
    cache.keep_source(key, 'kept', nil, nil, ['http://app/a.js'])
    cache.clear_volatile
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
    cache.clear_volatile
    expect(cache.font(key)).to be_nil
  end

  it 'keeps one file for a font, by the digest of its bytes, past a clear' do
    cache = described_class.new
    file  = Struct.new(:path)
    expect(cache.font_file('digest')).to be_nil
    expect(cache.keep_font_file('digest', file.new('/tmp/font.ttf'))).to eq('/tmp/font.ttf')
    expect(cache.keep_font_file('digest', file.new('/tmp/again.ttf'))).to eq('/tmp/font.ttf')
    cache.clear
    expect(cache.font_file('digest')).to eq('/tmp/font.ttf')
  end

  it 'keeps immutable entries across a reset and drops the rest' do
    cache = described_class.new
    store(cache, 'http://app/extra-locales/8143123bbd46f191e83f6e17b6d99ea092ebebc8/en/main.js', 'max-age=31556952, public, immutable')
    store(cache, 'http://app/assets/vendor.js', 'max-age=3600, public')
    cache.clear_volatile
    expect(cache.lookup('http://app/extra-locales/8143123bbd46f191e83f6e17b6d99ea092ebebc8/en/main.js')).not_to be_nil
    expect(cache.lookup('http://app/assets/vendor.js')).to be_nil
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
    cache.store('http://app/n', 200, {'cache-control' => ['no-store'], 'etag' => '"x"'}, 'body', nil)
    expect(cache.lookup('http://app/n')).to be_nil
    cache.store('http://app/e', 200, {'cache-control' => 'no-cache', 'etag' => ['"v1"'], 'content-length' => '4'}, 'body', nil)
    entry = cache.lookup('http://app/e')
    expect(entry.revalidation_headers).to eq('If-None-Match' => '"v1"')
  end

  # (…and a 304 updating the stored fields with the ones it carries — a rotated ETag what the next revalidation sends —
  # but for those describing a content it carries none of, and the driver's own: RFC 9111 §3.2, §4.3.4)
  it 'updates what is stored from a 304' do
    cache = described_class.new
    cache.store('http://app/e', 200, {'cache-control' => 'no-cache', 'etag' => '"v1"', 'content-length' => '4', 'set-cookie' => 'a=1'}, 'body', nil)
    entry = cache.lookup('http://app/e')
    before = entry.headers
    cache.refresh('http://app/e', entry, {'etag' => '"v2"', 'content-length' => '0', 'x-csim-status-text' => 'Not Modified', 'set-cookie' => 'b=2'})
    expect(entry.revalidation_headers).to eq('If-None-Match' => '"v2"')
    expect(entry.headers.slice('content-length', 'x-csim-status-text', 'set-cookie')).to eq('content-length' => '4')
    expect([entry.no_cache?, before['etag']]).to eq([true, '"v1"'])
    # (…a new Date shortening an Expires; and a 304 that forbids storing it dropping the entry)
    now = Time.now
    cache.store('http://app/x', 200, {'date' => (now - 50).httpdate, 'expires' => (now + 10).httpdate}, 'body', nil)
    expiring = cache.lookup('http://app/x')
    cache.refresh('http://app/x', expiring, {'date' => now.httpdate})
    expect(expiring.fresh?(now + 30)).to be(false)
    cache.refresh('http://app/e', entry, {'cache-control' => 'no-store'})
    expect(cache.lookup('http://app/e')).to be_nil
  end

  # (…its freshness RFC 9111's: the age it came with taken off its lifetime, the first of two max-ages read, an invalid
  # Expires — "0" the common one — already in the past)
  it 'counts the age a response came with, the first max-age, and an invalid Expires as stale' do
    cache = described_class.new
    now   = Time.now
    cache.store('http://app/aged', 200, {'cache-control' => 'max-age=60', 'age' => '50'}, 'body', nil)
    cache.store('http://app/twice', 200, {'cache-control' => 'max-age=60, max-age=1'}, 'body', nil)
    cache.store('http://app/expired', 200, {'expires' => '0', 'etag' => '"e"'}, 'body', nil)
    expect(cache.lookup('http://app/aged').fresh?(now + 20)).to be(false)
    expect(cache.lookup('http://app/aged').fresh?(now + 5)).to be(true)
    expect(cache.lookup('http://app/twice').fresh?(now + 30)).to be(true)
    expect(cache.lookup('http://app/expired').fresh?(now)).to be(false)
  end
end

# …and the same contract seen from a session: a `reset!` between visits keeps an immutable
# response out of the Rack app's way and sends a merely max-age'd one back to it — by `fetch()`, and by a
# `<script src>` or a `<link>`, whose decoded source the cache keeps with the response and no longer: after the reset
# the page runs what the app serves NOW, as its `fetch()` reads it.
RSpec.describe 'asset cache across reset!' do
  # The cache is process-wide: don't leave the planted immutable entry for later spec files.
  after do
    Capybara::Simulated.clear_http_cache
  end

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

  it 'keeps an immutable response and drops a max-age one' do
    fetch_both = lambda {
      session.visit '/'
      session.evaluate_async_script("const done = arguments[0]; Promise.all([fetch('/imm-reset.js').then(r => r.text()), fetch('/plain-reset.js').then(r => r.text())]).then(() => done(true))")
    }
    fetch_both.call
    session.reset!
    fetch_both.call
    expect(hits['/imm-reset.js']).to eq(1)
    expect(hits['/plain-reset.js']).to eq(2)
  end

  def scripted
    session.visit '/scripted'
    session.evaluate_script("[window.imm, window.plain, getComputedStyle(document.body).getPropertyValue('--v').trim()]")
  end

  it 'runs a max-age script and applies a max-age sheet as the app serves them after the reset, an immutable one as kept' do
    expect(scripted).to eq(%w[v1 v1 v1])
    served[:version] = 'v2'
    # (…in the same session the stored responses answer, fresh)
    expect(scripted).to eq(%w[v1 v1 v1])
    session.reset!
    expect(scripted).to eq(%w[v1 v2 v2])
    expect(hits.values_at('/imm-reset.js', '/plain-reset.js', '/plain-reset.css')).to eq([1, 2, 2])
  end

  it 'runs no script of a URL that answers 404 after the reset' do
    expect(scripted[1]).to eq('v1')
    served[:status] = 404
    session.reset!
    expect(scripted[1]).to be_nil
  end
end

# One fetch per URL per DOCUMENT, as a browser's memory cache gives: the cascade fetches a `<link>`'s sheet and its load
# task asks for it again, a module graph fetches what a `modulepreload` link fetched — and a response with no cache
# headers (every asset of a Rails app in test) crossed Rack twice per page, a failed one three times. A `no-store` one is
# fetched every time it is fetched, and a new document fetches afresh — a `<link>`'s sheet once as it is connected, the
# cascade and its load reading that fetch (sheet_fetch.rs `sheetFetchBegin`).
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
