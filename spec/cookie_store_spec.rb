# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# A session's cookies are its cookie store's, the engine's (cookie_jar.rs), as RFC 6265bis has a user agent keep them: a
# cookie set with a Domain goes to every host that domain-matches it — a public suffix none — one set with a Path only to
# the paths under it, an HttpOnly one to no `document.cookie`, an expired one nowhere, and a `__Host-` one only where it
# is Secure, host-only and at `/`. (They had been a name → value table per host, which read none of these.)
RSpec.describe 'the cookie store', :app_answers_every_host do
  include PollUntil

  let(:seen) { [] }
  let(:app) {
    seen = self.seen
    lambda {|env|
      req = Rack::Request.new(env)
      seen << [req.host, req.path, env['HTTP_COOKIE'].to_s]
      case req.path
      when '/sandboxed-worker'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe sandbox="allow-scripts" srcdoc="<script>const w = new Worker(\'http://www.example.com/w.js\'); w.onerror = () => parent.postMessage(\'error\', \'*\');</script>"></iframe><script>window.onmessage = (e) => { window.got = e.data; };</script>']]
      when '/w.js'
        [200, {'content-type' => 'text/javascript'}, [req.query_string == 'classic' ? '' : "import '/imp.js?#{req.query_string}';"]]
      when '/imp.js'
        [200, {'content-type' => 'text/javascript'}, ['']]
      when '/sandboxed'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe sandbox="allow-scripts" srcdoc="<script>try { document.cookie; parent.postMessage(\'read\', \'*\'); } catch (e) { parent.postMessage(e.name, \'*\'); }</script>"></iframe><script>window.onmessage = (e) => { window.got = e.data; };</script>']]
      when '/set'
        [200, {'content-type' => 'text/html', 'set-cookie' => [
          'shared=1; Domain=example.com; Path=/',
          'here=2; Path=/',
          'deep=3; Path=/app',
          'secret=4; HttpOnly; Path=/',
          'gone=5; Path=/; Expires=Thu, 01 Jan 1970 00:00:01 GMT',
          'suffix=6; Domain=com; Path=/',
          '__Host-bad=7; Path=/'
        ]}, ['<!DOCTYPE html><body>set']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>page']]
      end
    }
  }

  it 'sends each cookie where its attributes scope it' do
    s = simulated_session(app)
    s.visit 'http://www.example.com/set'
    s.visit 'http://www.example.com/app/page'
    s.visit 'http://www.example.com/other'
    s.visit 'http://api.example.com/'
    expect(seen.drop(1)).to eq([
      ['www.example.com', '/app/page', 'deep=3; shared=1; here=2; secret=4'],
      ['www.example.com', '/other', 'shared=1; here=2; secret=4'],
      ['api.example.com', '/', 'shared=1']
    ])
  end

  it 'hides an HttpOnly cookie from document.cookie, which may not overwrite it' do
    s = simulated_session(app)
    s.visit 'http://www.example.com/set'
    expect(s.evaluate_script('document.cookie')).to eq('shared=1; here=2')
    s.execute_script("document.cookie = 'secret=x'; document.cookie = 'js=8'")
    s.visit 'http://www.example.com/other'
    expect(seen.last).to eq(['www.example.com', '/other', 'shared=1; here=2; secret=4; js=8'])
  end

  # A worker's script is requested as its credentials mode says: a classic worker's `same-origin` whatever its options say,
  # a module worker's its options' `credentials` (HTML "fetch a module worker script graph"), its imports' too, `omit`
  # sending none.
  it "sends a module worker's scripts the cookies its credentials mode lets go" do
    s = simulated_session(app)
    s.visit 'http://www.example.com/set'
    s.execute_script(<<~JS)
      new Worker('/w.js?classic', {credentials: 'omit'});
      new Worker('/w.js?module', {type: 'module'});
      new Worker('/w.js?omit', {type: 'module', credentials: 'omit'});
    JS
    sent = poll_until { (got = seen.select {|_, path| %w[/w.js /imp.js].include?(path) }).size == 5 && got }
    expect(sent.map {|_, path, cookies| [path, cookies] }).to contain_exactly(
      ['/w.js', 'shared=1; here=2; secret=4'],
      ['/w.js', 'shared=1; here=2; secret=4'],
      ['/w.js', ''],
      ['/imp.js', 'shared=1; here=2; secret=4'],
      ['/imp.js', '']
    )
  end

  # A document of an opaque origin has no cookies: a SecurityError (HTML, Chrome).
  it 'refuses a sandboxed document its cookies' do
    s = simulated_session(app)
    s.visit 'http://www.example.com/sandboxed'
    expect(s.evaluate_script('window.got')).to eq('SecurityError')
  end

  # A load the host makes for a document — an image's, and a fetch() — is cross-site for cookies where its document is,
  # or the top-level one, or a `data:` one it is in, and stays so across its redirects to that site, one the HTTP cache
  # answers too: no Strict or Lax cookie goes (Chrome measured) — a cross-site frame's fetch() back to its own site
  # included, a keepalive one's and a dedicated worker's it made too, the worker's keepalive one included.
  it "sends a cross-site document's image loads no SameSite cookie" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      seen << [req.path, env['HTTP_COOKIE'].to_s] if req.path.start_with?('/echo')
      case req.path
      when '/set'   then [200, {'content-type' => 'text/plain', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/fetcher' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><script>fetch("http://b.test/echo-fetch"); fetch("http://b.test/echo-keepalive", {keepalive: true}); new Worker("/w.js")</script>']]
      when '/w.js'    then [200, {'content-type' => 'text/javascript'}, ['fetch("http://b.test/echo-worker"); fetch("http://b.test/echo-wkeep", {keepalive: true})']]
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img src="http://a.test/echo-frame"><img src="http://a.test/r301">']]
      when '/r301'  then [301, {'location' => 'http://a.test/echo-redirect', 'cache-control' => 'max-age=3600'}, ['']]
      when '/top'   then [200, {'content-type' => 'text/html'}, [
        '<!DOCTYPE html><iframe src="http://b.test/frame"></iframe>' \
        '<iframe src="data:text/html,<img src=http://a.test/echo-data>"></iframe>' \
        '<iframe src="http://b.test/fetcher"></iframe>'
      ]]
      else [200, {'content-type' => 'image/gif'}, ['GIF89a']]
      end
    }
    # (…every host the app's, so the cross-site frame is built as the page loads)
    s = every_host_local { simulated_session(app) }
    s.visit 'http://a.test/set'
    s.visit 'http://b.test/set'
    2.times { s.visit 'http://a.test/top' }
    # (…the worker's fetches on its own thread, in real time: waited for, a bounded while, rather than raced)
    50.times do
      break if (%w[/echo-worker /echo-wkeep] - seen.map(&:first)).empty?

      sleep 0.1
    end
    expect(seen.map(&:first).uniq.sort).to eq(%w[/echo-data /echo-fetch /echo-frame /echo-keepalive /echo-redirect /echo-wkeep /echo-worker])
    expect(seen.reject {|_, c| c.empty? }).to eq([])
  end

  # A cookie set with no SameSite attribute is no Lax one: its same-site is "unset", which a cross-site request's
  # "unset-or-less" retrieves (draft-ietf-httpbis-layered-cookies "Retrieve Cookies": "cookie's same-site is 'unset' and
  # sameSite is one of 'strict-or-less', 'lax-or-less', or 'unset-or-less'") — so b's page sends it with its image of
  # a's and its form's POST to a, where a Lax one goes with neither. Firefox 159 sends it with both; Chrome 156 is Lax by
  # default, with the POST alone where the cookie is younger than two minutes (measured 2026-10-31).
  it 'sends a cookie of no SameSite attribute cross-site' do
    seen = {}
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'  then [200, {'content-type' => 'text/html', 'set-cookie' => ['u=1; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/page' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img src="https://a.test/echo-img"><form method="post" action="https://a.test/echo-post"><button>go</button></form>']]
      else
        seen[req.path] = env['HTTP_COOKIE'].to_s
        [200, {'content-type' => 'image/gif'}, ['GIF89a']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://b.test/page'
    s.click_button 'go'
    expect(seen).to eq('/echo-img' => 'u=1', '/echo-post' => 'u=1')
  end

  # …and a SameSite attribute of a value the draft does not know sets nothing, an earlier one's kept ("Parse a Cookie"
  # sets cookie's same-site for "None", "Strict" and "Lax" alone): `SameSite=None; SameSite=bogus` is a SameSite=None
  # cookie, sent with b's image of a's, and `SameSite=Lax; SameSite=bogus` a Lax one, not sent with it.
  it 'keeps an earlier SameSite attribute where a later one is of no known value' do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'  then [200, {'content-type' => 'text/html', 'set-cookie' => ['n=1; SameSite=None; SameSite=bogus; Secure; Path=/', 'l=1; SameSite=Lax; SameSite=bogus; Path=/']}, ['set']]
      when '/page' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img src="https://a.test/echo">']]
      else
        seen << env['HTTP_COOKIE'].to_s
        [200, {'content-type' => 'image/gif'}, ['GIF89a']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://b.test/page'
    expect(seen).to eq(['n=1'])
  end

  # Fetch's "determine the same-site mode": "If request's redirect-taint is 'cross-site', then return 'unset-or-less'",
  # and a request's redirect-taint is "cross-site" once a URL of its URL list "is not same site with lastURL's origin and
  # request's origin is not same site with lastURL's origin". So a request a page makes through another site and back
  # to its own is cross-site at home — no SameSite cookie for its image (one the HTTP cache's redirect answers too) or
  # its fetch(), the Lax one alone for its top-level navigation (a GET of a document) — as one another site's page makes
  # there is. A user's navigation, of no client, is tainted alike, its request's origin a new opaque one (HTML "create
  # navigation params by fetching": "If request's client is null … Set request's origin to a new opaque origin"): b→a
  # typed sends a the Lax cookie alone, though its Sec-Fetch-Site is `none`. A traversal back to that entry is walked by
  # the origin of the document it leaves — HTML "apply the history step" makes the navigable's active document its
  # client, "as if navigable navigated itself" — so from b's page b→a is untainted. Sec-Fetch-Site, which Fetch Metadata
  # judges over the whole URL list, is `cross-site` alike. Firefox 159 sends these cookies as this does (measured
  # 2026-10-31, over http: an image, a no-cors fetch() and a script's navigation, a→b→a and b→b→a, and b→a typed); Chrome
  # 156 sends a→b→a's every one, Strict included, as RFC 6265bis-14 (A.14, httpwg/http-extensions#2750) dropped its own
  # redirect-chain rule, and b→a typed's Strict cookie too.
  it 'taints a request redirected through another site cross-site' do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'    then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/bounce' then [302, {'location' => req.params['to'], 'cache-control' => 'max-age=3600'}, ['']]
      when '/page'
        home   = "https://a.test/echo-#{req.host[0]}"
        bounce = lambda {|kind| "https://b.test/bounce?to=#{Rack::Utils.escape("#{home}-#{kind}")}" }
        [200, {'content-type' => 'text/html'}, [
          "<!DOCTYPE html><img src=\"#{bounce.('img')}\"><a href=\"#{bounce.('nav')}\">go</a>" \
          "<script>fetch(#{bounce.('fetch').to_json}, {mode: 'no-cors', credentials: 'include'})</script>"
        ]]
      else
        seen << [req.path, env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']] if req.path.start_with?('/echo')
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    %w[a b].each do |host|
      2.times do
        s.visit "https://#{host}.test/page"
        poll_until { seen.map(&:first).include?("/echo-#{host}-fetch") }
      end
      s.click_link 'go'
    end
    s.visit 'https://b.test/bounce?to=https://a.test/echo-user'
    s.visit 'https://b.test/set'
    s.go_back
    expect(seen.uniq.sort).to eq([
      ['/echo-a-fetch', '', 'cross-site'],
      ['/echo-a-img', '', 'cross-site'],
      ['/echo-a-nav', 'l=1', 'cross-site'],
      ['/echo-b-fetch', '', 'cross-site'],
      ['/echo-b-img', '', 'cross-site'],
      ['/echo-b-nav', 'l=1', 'cross-site'],
      ['/echo-user', 'l=1', 'none'],
      ['/echo-user', 's=1; l=1', 'none']
    ])
  end

  # A top-level navigation is judged by its initiator's ORIGIN, not by the documents above it: Fetch's "determine the
  # same-site mode" — "If request's top-level navigation initiator origin is non-null and is not same site with
  # request's URL's origin, then return 'unset-or-less'" — and Chrome 156 and Firefox 159 alike (measured 2026-10-31: a
  # popup a's frame under b's page opens to a gets the Strict cookie in both). So a frame of a's navigating the top to a
  # sends the Strict cookie whether a's page or b's is above it — though RFC 6265bis §5.2.1 would give it, under b's,
  # an opaque "site for cookies".
  it "judges a navigation by its initiator's origin" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'   then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/top'   then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe src="https://a.test/frame"></iframe>']]
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><a href="https://a.test/echo" target="_top">go</a>']]
      else
        seen << [req.referer.to_s[%r{//([^/]+)}, 1], env['HTTP_COOKIE'].to_s]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    %w[a b].each do |host|
      s.visit "https://#{host}.test/top"
      s.within_frame(0) { s.click_link 'go' }
      poll_until { seen.size == %w[a b].index(host) + 1 }
    end
    expect(seen).to eq([['a.test', 's=1; l=1'], ['a.test', 's=1; l=1']])
  end

  # …and a navigation another window's script planned (session_history.rs `Planned`) by its initiator alike: a
  # sandboxed page's — of an opaque origin, of no site — cross-site to its own host, its Strict cookie not sent and its
  # Sec-Fetch-Site `cross-site`, a GET's as a POST's.
  it 'judges a navigation a sandboxed page planned of another window as of no site' do
    seen = {}
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'   then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/boxed' then [200, {'content-type' => 'text/html', 'content-security-policy' => 'sandbox allow-scripts allow-popups allow-forms'}, ['<!DOCTYPE html>boxed']]
      else
        seen[req.path] = [env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://a.test/mine'
    s.visit 'https://a.test/boxed'
    popup = s.window_opened_by { s.execute_script("open('https://a.test/planned', 'w')") }
    s.within_window(popup) { poll_until { seen.key?('/planned') } }
    # (…a POST, a form's into the window by its name: of no SameSite cookie at all, no Lax exception for it)
    s.execute_script(<<~JS)
      const form = Object.assign(document.createElement('form'), {method: 'post', action: 'https://a.test/planned-post', target: 'w'})
      document.body.append(form)
      form.submit()
    JS
    s.within_window(popup) { poll_until { seen.key?('/planned-post') } }
    expect(seen).to eq('/mine' => ['s=1; l=1', 'none'], '/planned' => ['l=1', 'cross-site'], '/planned-post' => ['', 'cross-site'])
  end

  # …and by the document that planned it, the frame whose script ran `window.open` or set `w.location` — not its window's
  # page: a frame of a's under b's page navigating another window to a is same-origin to it, its Strict cookie sent (the
  # initiator's origin, as above: Chrome 156 and Firefox 159 measured), and a frame of b's under a's page cross-site to
  # a for Fetch Metadata and cookies alike.
  it 'judges a navigation a frame planned of another window by that frame' do
    seen = {}
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'    then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/top'    then [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><iframe src=\"#{req.params['frame']}\"></iframe>"]]
      when '/opens'  then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><script>open("https://a.test/echo-open", "w1")</script>']]
      when '/sets'   then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><script>open("", "w1").location = "https://a.test/echo-set"</script>']]
      else
        seen[req.path] = [env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']] if req.path.start_with?('/echo')
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    first = s.window_opened_by { s.visit 'https://b.test/top?frame=https://a.test/opens' }
    s.within_window(first) { poll_until { seen.key?('/echo-open') } }
    s.visit 'https://a.test/top?frame=https://b.test/sets'
    s.within_window(first) { poll_until { seen.key?('/echo-set') } }
    expect(seen).to eq('/echo-open' => ['s=1; l=1', 'same-origin'], '/echo-set' => ['l=1', 'cross-site'])
  end

  # Fetch's "determine the same-site mode" step 4, "If request's client's has cross-site ancestor is true, then return
  # 'unset-or-less'", reads a navigation's INITIATOR (its client the initiating document's environment): a form's POST
  # to the top from a frame of a's under b's page sends no SameSite cookie, where the same frame under a's page sends
  # them all. (A top-level GET never reaches step 4 — step 3 returns first.) Chrome 156 and Firefox 159 both send the
  # Strict and the Lax cookie there (measured 2026-10-31: a form's POST into a new window from a's frame under b's page);
  # Fetch's text is explicit, and the spec wins.
  it "judges a navigation's POST by whether its initiator has a cross-site ancestor" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'    then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/top'    then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe src="https://a.test/poster"></iframe>']]
      when '/poster' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><form method="post" action="https://a.test/echo" target="_top"><button>go</button></form>']]
      else
        seen << [req.request_method, env['HTTP_COOKIE'].to_s]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    %w[a b].each do |host|
      s.visit "https://#{host}.test/top"
      s.within_frame(0) { s.click_button 'go' }
      poll_until { seen.size == %w[a b].index(host) + 1 }
    end
    expect(seen).to eq([['POST', 's=1; l=1'], ['POST', '']])
  end

  # A chain a service worker redirects keeps its redirect-taint into the network leg after it: a page of a's fetch() of
  # b's URL, which its worker answers with a redirect back to a, reaches a cross-site — no SameSite cookie, Sec-Fetch-Site
  # `cross-site` — as the same chain the network made would (Fetch's redirect-taint walks the whole URL list) — and an
  # XHR's chain the same way.
  it 'keeps the redirect-taint of a chain a service worker redirected' do
    seen   = {}
    worker = <<~JS
      self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', e => {
        const path = new URL(e.request.url).pathname;
        if (path === '/bounce') e.respondWith(Response.redirect('https://a.test/echo-sw', 302));
        if (path === '/bounce-home') e.respondWith(Response.redirect('https://a.test/echo-xhr', 302));
      });
    JS
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'   then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/page'  then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>page']]
      else
        seen[req.path] = [env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE'], env['HTTP_ORIGIN']] if req.path.start_with?('/echo')
        [200, {'content-type' => 'text/plain'}, ['ok']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://a.test/page'
    s.execute_script(<<~JS)
      navigator.serviceWorker.register('/sw.js').then(async reg => {
        await navigator.serviceWorker.ready;
        while (!navigator.serviceWorker.controller) await new Promise(res => setTimeout(res, 10));
        await fetch('https://a.test/echo-direct', {credentials: 'include'});
        await fetch('https://b.test/bounce', {mode: 'no-cors', credentials: 'include'});
        // (…an XHR's chain alike: a same-origin one the worker redirects home untainted, its Origin none, loaded)
        const x = new XMLHttpRequest();
        x.open('GET', '/bounce-home');
        x.onload = () => { window.xhr = ['load', x.status]; };
        x.onerror = () => { window.xhr = ['error']; };
        x.send();
      });
    JS
    poll_until { s.evaluate_script('window.xhr') }
    expect([seen, s.evaluate_script('window.xhr')]).to eq([
      {
        '/echo-direct' => ['s=1; l=1', 'same-origin', nil],
        '/echo-sw'     => ['', 'cross-site', nil],
        '/echo-xhr'    => ['s=1; l=1', 'same-origin', nil]
      },
      ['load', 200]
    ])
  end

  # …and a form's submission into a frame the worker of its URL's scope may intercept is judged as the one it may not
  # is: a frame of a's under b's page posting into its own named frame sends no SameSite cookie — its frame is under b's
  # page, and its initiator has a cross-site ancestor (Fetch's step 4) — whether the worker sees it first or not.
  it "judges a frame's form submission a service worker may intercept as one it may not" do
    seen   = {}
    worker = "self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));"
    app    = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'    then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/sw.js'  then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/top'    then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe src="https://a.test/poster"></iframe>']]
      when '/poster' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe name="f"></iframe><form method="post" target="f"></form>']]
      else
        seen[req.path] = [env['HTTP_COOKIE'].to_s, env['HTTP_REFERER']]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>echo']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://b.test/top'
    s.within_frame(0) do
      s.execute_script("document.forms[0].action = 'https://a.test/scope/echo-before'; document.forms[0].submit()")
      poll_until { s.evaluate_script('1') && seen.key?('/scope/echo-before') }
      s.execute_script(<<~JS)
        navigator.serviceWorker.register('/sw.js', {scope: '/scope/'}).then(async (reg) => {
          const w = reg.installing || reg.waiting || reg.active;
          await new Promise((res) => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
          window.ready = true;
        });
      JS
      poll_until { s.evaluate_script('window.ready') }
      s.execute_script("document.forms[0].action = 'https://a.test/scope/echo-after'; document.forms[0].submit()")
      poll_until { s.evaluate_script('1') && seen.key?('/scope/echo-after') }
    end
    expect(seen).to eq(
      '/scope/echo-before' => ['', 'https://a.test/poster'],
      '/scope/echo-after'  => ['', 'https://a.test/poster']
    )
  end

  # A hyperlink's download is HTML's "download the hyperlink" request: "a new request whose URL is urlString, client is
  # entry settings object, initiator is 'download', destination is the empty string" — no navigation request, its mode
  # the default "no-cors" and its credentials mode the default "same-origin". So it is the document's whose link it is,
  # its redirects followed, its Fetch Metadata Sec-Fetch-Mode `no-cors` and Sec-Fetch-Dest `empty`, no Sec-Fetch-User;
  # its Referer that document's under the link's own policy (`rel=noreferrer` none); and its cookies a subresource's:
  # a frame of b's download of a's file sends none (another origin's, with credentials "same-origin"), the page of a's
  # own its Strict and Lax ones. Chrome 156 and Firefox 159 both make it a navigation instead (measured 2026-10-31:
  # Sec-Fetch-Mode `navigate`, Sec-Fetch-Dest `empty` / `document`, a cross-site one's Lax cookie sent, Chrome's
  # Referer through `rel=noreferrer`); HTML's text is explicit, and the spec wins.
  it 'downloads as the frame whose link it is, through its redirects' do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'   then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/top'   then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe src="https://b.test/links"></iframe><a href="/file?home" download="h.txt">h</a>']]
      when '/links' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><a href="https://a.test/moved" download>d</a><a href="https://a.test/file?n" rel="noreferrer" download="n.txt">n</a>']]
      when '/moved' then [302, {'location' => 'https://a.test/file'}, ['']]
      else
        fetched = %w[SITE MODE DEST USER].map {|h| env["HTTP_SEC_FETCH_#{h}"] }
        seen << [req.fullpath, env['HTTP_COOKIE'].to_s, env['HTTP_REFERER'], *fetched]
        [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="got.txt"'}, ['file']]
      end
    }
    Dir.mktmpdir do |dir|
      prev = ENV['CSIM_DOWNLOADS_DIR']
      ENV['CSIM_DOWNLOADS_DIR'] = dir
      s = every_host_local { simulated_session(app) }
      s.visit 'https://a.test/set'
      s.visit 'https://a.test/top'
      s.within_frame(0) { s.click_link 'd' }
      poll_until { File.exist?(File.join(dir, 'got.txt')) }
      s.within_frame(0) { s.click_link 'n' }
      poll_until { seen.size == 2 }
      s.click_link 'h'
      poll_until { seen.size == 3 }
      expect([seen, File.read(File.join(dir, 'got.txt'))]).to eq([
        [
          ['/file', '', 'https://b.test/', 'cross-site', 'no-cors', 'empty', nil],
          ['/file?n', '', nil, 'cross-site', 'no-cors', 'empty', nil],
          ['/file?home', 's=1; l=1', 'https://a.test/top', 'same-origin', 'no-cors', 'empty', nil]
        ],
        'file'
      ])
    ensure
      ENV['CSIM_DOWNLOADS_DIR'] = prev
    end
  end

  # …and a window `window.open` made in its opener's isolate (a realm window) is navigated by the document that asked
  # alike: a link of a frame of b's under a's page that targets it by its name is cross-site to a — the Lax cookie alone,
  # Sec-Fetch-Site `cross-site` — and a form of that frame's posted into it sends no SameSite cookie; neither is the
  # window's own document's (a's), same-origin.
  it "judges a realm window's navigation by the document that asked for it" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'   then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/top'   then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe src="https://b.test/asker"></iframe>']]
      when '/asker'
        [200, {'content-type' => 'text/html'}, [
          '<!DOCTYPE html><a href="https://a.test/echo-get" target="w">go</a>' \
          '<form method="post" action="https://a.test/echo-post" target="w"><button>post</button></form>'
        ]]
      else
        seen << [req.request_method, req.path, env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><title>echo</title>']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://a.test/top'
    popup = s.window_opened_by { s.execute_script("open('', 'w')") }
    s.within_frame(0) { s.click_link 'go' }
    s.within_window(popup) { poll_until { seen.size == 1 } }
    s.within_frame(0) { s.click_button 'post' }
    s.within_window(popup) { poll_until { seen.size == 2 } }
    expect(seen).to eq([['GET', '/echo-get', 'l=1', 'cross-site'], ['POST', '/echo-post', '', 'cross-site']])
  end

  # A user's traversal is begun by no document (Sec-Fetch-Site `none`), but its request's top-level navigation initiator
  # origin is the one the entry's document state keeps — HTML "create navigation params by fetching": "set request's
  # top-level navigation initiator origin to entry's document state's initiator origin" — which Fetch's "determine the
  # same-site mode" reads at step 2. So back to a page another site's link led to, its Strict cookie stays withheld (its
  # Lax one sent, a top-level GET's); back to one its own site's link led to, or one the user typed, it is sent.
  # Chrome 156 (its back/forward cache off) and Firefox 159 both send the Lax cookie alone back to the page b's link led
  # to (measured 2026-10-31, over http: CDP Page.navigateToHistoryEntry, WebDriver BiDi browsingContext.traverseHistory).
  it 'judges a traversal by the initiator origin its entry keeps' do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'  then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/']}, ['set']]
      when '/link' then [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><a href=\"https://a.test/home?#{req.host[0]}\">go</a>"]]
      else
        seen << [req.fullpath, env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    %w[b a].each do |host|
      s.visit "https://#{host}.test/link"
      s.click_link 'go'
      s.visit 'https://a.test/other'
      s.go_back
    end
    s.visit 'https://a.test/home?typed'
    s.visit 'https://a.test/other'
    s.go_back
    expect(seen.reject {|path, _, _| path == '/other' }).to eq([
      ['/home?b', 'l=1', 'cross-site'],
      ['/home?b', 'l=1', 'none'],
      ['/home?a', 's=1; l=1', 'same-origin'],
      ['/home?a', 's=1; l=1', 'none'],
      ['/home?typed', 's=1; l=1', 'none'],
      ['/home?typed', 's=1; l=1', 'none']
    ])
  end

  # RFC 6265bis §5.2: a reload through a user interface element (the driver's `refresh`) is same-site where the
  # document it reloads was reached by a same-site request — a page a cross-site link led to sends its Strict cookies
  # on no reload of the user's — where the page's own `location.reload()` is judged by its document's site, as any of
  # its navigations.
  it "judges a reload of the user's as the request its document was reached by" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'  then [200, {'content-type' => 'text/html', 'set-cookie' => 's=1; SameSite=Strict; Path=/'}, ['set']]
      when '/link' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><a href="http://a.test/home">go</a>']]
      else
        seen << [req.path, env['HTTP_COOKIE'].to_s]
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'http://a.test/set'
    s.visit 'http://b.test/link'
    s.click_link 'go'
    s.refresh
    s.execute_script('location.reload()')
    s.evaluate_script('1')
    s.visit 'http://a.test/mine'
    s.refresh
    expect(seen).to eq([['/home', ''], ['/home', ''], ['/home', 's=1'], ['/mine', 's=1'], ['/mine', 's=1']])
  end

  # …an entry of the same document — a pushState's, a fragment navigation's — as that document was reached (HTML: the
  # two share its document state), and an error document's as the request that failed was.
  it "judges a user's reload of a pushed entry and of an error document as their document was reached" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set'  then [200, {'content-type' => 'text/html', 'set-cookie' => 's=1; SameSite=Strict; Path=/'}, ['set']]
      when '/link' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><a href="http://a.test/home">go</a> <a href="http://a.test/fail">fail</a>']]
      else
        seen << [req.path, env['HTTP_COOKIE'].to_s]
        # (…a redirect to a `data:` URL a network error, its error document at the URL)
        next [302, {'location' => 'data:text/html,x'}, ['']] if req.path == '/fail'

        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>home']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'http://a.test/set'
    s.visit 'http://b.test/link'
    s.click_link 'go'
    s.execute_script("history.pushState({}, '', '/pushed')")
    s.refresh
    s.execute_script("location.hash = 'x'")
    s.refresh
    s.visit 'http://b.test/link'
    s.click_link 'fail'
    s.refresh
    expect(seen).to eq([['/home', ''], ['/pushed', ''], ['/pushed', ''], ['/fail', ''], ['/fail', '']])
  end

  # A user's traversal of a frame is begun by no document — Fetch Metadata reads it as the user's, Sec-Fetch-Site `none` —
  # but its request's client is the document the frame is at: HTML "apply the history step" takes the navigable's active
  # document's source snapshot params where none is given ("We treat this situation as if navigable navigated itself").
  # Back from a sandboxed frame's /f2, that client is the sandboxed document, whose opaque origin is not same site with
  # its parent's, so it "has cross-site ancestor" (HTML), and Fetch's "determine the same-site mode" gives the frame's
  # GET "unset-or-less": step 2 reads a top-level navigation's initiator origin alone, step 3 a destination "document"
  # alone (a frame's is "iframe"), and step 4 — "If request's client's has cross-site ancestor is true, then return
  # 'unset-or-less'" — returns. So /f1 is sent its SameSite=None cookie and the one of no SameSite attribute, no Strict
  # or Lax one. Chrome 156 and Firefox 159 both send every cookie, Sec-Fetch-Site `same-origin` (measured 2026-10-31: the
  # same frames, the traversal the browser's own — CDP Page.navigateToHistoryEntry, WebDriver BiDi
  # browsingContext.traverseHistory); the spec's text is explicit, and the spec wins.
  it "judges a user's traversal of a frame by the document the frame is at" do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/set' then [200, {'content-type' => 'text/html', 'set-cookie' => ['s=1; SameSite=Strict; Path=/', 'l=1; SameSite=Lax; Path=/', 'n=1; SameSite=None; Secure; Path=/', 'u=1; Path=/']}, ['set']]
      when '/top' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe sandbox="allow-scripts" src="/f1"></iframe>']]
      else
        seen << [req.path, env['HTTP_COOKIE'].to_s, env['HTTP_SEC_FETCH_SITE']]
        [200, {'content-type' => 'text/html', 'cache-control' => 'no-store'}, ['<!DOCTYPE html><a href="/f2">go</a>']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/set'
    s.visit 'https://a.test/top'
    s.within_frame(0) { s.click_link 'go' }
    poll_until { seen.size == 2 }
    s.go_back
    poll_until { seen.size == 3 }
    expect(seen.last).to eq(['/f1', 'n=1; u=1', 'none'])
  end

  # Fetch "HTTP-network fetch": a response's cookies are stored only where its request included credentials — so a
  # same-site, cross-origin fetch() of the default credentials mode (`same-origin`) leaves the jar as it was, where one
  # of `include` (that the response allows) stores them.
  it 'stores no cookie a fetch() that included no credentials was answered with' do
    seen = []
    app = lambda {|env|
      req = Rack::Request.new(env)
      seen << env['HTTP_COOKIE'].to_s if req.path == '/echo'
      case req.path
      when '/give'
        allow = {'access-control-allow-origin' => 'http://www.example.com', 'access-control-allow-credentials' => 'true'}
        [200, allow.merge('content-type' => 'text/plain', 'set-cookie' => "#{req.params['name']}=1; Path=/"), ['ok']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>page']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'http://www.example.com/'
    s.evaluate_async_script(<<~JS)
      const done = arguments[arguments.length - 1];
      fetch('http://api.example.com/give?name=kept')
        .then(() => fetch('http://api.example.com/give?name=sent', {credentials: 'include'}))
        .then(() => done(), () => done());
    JS
    s.visit 'http://api.example.com/echo'
    expect(seen).to eq(['sent=1'])
  end

  # An image is fetched under its own `referrerpolicy` attribute where it has one, else its document's (HTML).
  it "refers an image's request under its referrerpolicy attribute" do
    seen = {}
    app = lambda {|env|
      req = Rack::Request.new(env)
      seen[req.params['id']] = env['HTTP_REFERER'] if req.path == '/i'
      next [200, {'content-type' => 'image/gif'}, ['GIF89a']] if req.path == '/i'

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img src="/i?id=plain"><img referrerpolicy="no-referrer" src="/i?id=none"><img referrerpolicy="bogus" src="/i?id=bogus">']]
    }
    s = simulated_session(app)
    s.visit 'http://www.example.com/page'
    expect(seen).to eq('plain' => 'http://www.example.com/page', 'none' => nil, 'bogus' => 'http://www.example.com/page')
  end

  # …nor may it run a worker from an http(s) script: no script is same-origin with an opaque origin, so its fetch is a
  # network error and the worker's `error` fires (HTML "fetch a classic worker script", mode same-origin).
  it 'fails a sandboxed document a worker' do
    s = simulated_session(app)
    s.visit 'http://www.example.com/sandboxed-worker'
    expect(poll_until { s.evaluate_script('window.got') }).to eq('error')
    expect(seen.map {|_, path, _| path }).not_to include('/w.js')
  end

  # (…an about:blank document's its creator's — a pop-up's its opener's, a frame of that pop-up's too, disowned or not —
  # and one of no creator none, cookie-averse as HTML makes every document of no HTTP(S) URL: an about:blank the page
  # navigated itself to; referrer.rs `documentCookieURL`. Chrome 157, measured 2026-12-09: `popup:a=1 frame:a=1
  # page:a=1; b=2`, and the pop-up's `a=1; b=2` after `w.opener = null`; Chrome 158, 2026-12-10: "" for the page's own
  # about:blank, where Firefox 159 reads its origin's.)
  it "reads a pop-up's about:blank's opener's cookies, and none of the page's own about:blank" do
    s = simulated_session(app)
    s.visit('http://a.test/set')
    read = s.evaluate_script(<<~JS)
      (() => {
        const w = open(''), f = w.document.body.appendChild(w.document.createElement('iframe'));
        const read = [w.document.cookie, f.contentDocument.cookie];
        f.contentDocument.cookie = 'framed=1';
        w.opener = null;
        return [...read, document.cookie, w.document.cookie];
      })()
    JS
    expect(read).to eq(['here=2', 'here=2', 'here=2; framed=1', 'here=2; framed=1'])
    s.execute_script("location = 'about:blank'")
    expect(poll_until { s.evaluate_script('location.href').then {|h| h if h == 'about:blank' } }).to eq('about:blank')
    expect(s.evaluate_script('[document.cookie, (document.cookie = "blank=1", document.cookie)]')).to eq(['', ''])
  end

  # …and none of a document of an opaque origin no creator gave it — the session's page before its first visit, an
  # about:blank or a `data:` URL visited — cookie-averse, its URL no HTTP(S) one, "" rather than a SecurityError (HTML
  # `document.cookie`, which asks that before the origin; Firefox 159: "", Chrome 158 throws): but a srcdoc frame of a
  # sandboxed document, of an opaque origin and its container's cookie URL, refused them (Chrome and Firefox).
  it "reads none of an opaque about:blank's or data: URL's, and refuses a sandboxed srcdoc frame its container's" do
    s = simulated_session(app)
    expect(s.evaluate_script('document.cookie')).to eq('')
    s.visit('http://a.test/set')
    %w[about:blank data:text/html,x].each do |url|
      s.visit(url)
      expect(s.evaluate_script('[origin, document.cookie, (document.cookie = "x=1", document.cookie)]')).to eq(['null', '', ''])
    end
    s.visit('http://a.test/set')
    s.execute_script(<<~JS)
      addEventListener('message', (e) => { window.got = e.data; });
      const f = document.createElement('iframe');
      f.sandbox = 'allow-scripts';
      f.srcdoc = '<script>try { parent.postMessage(document.cookie, "*") } catch (e) { parent.postMessage(e.name, "*") }<\/script>';
      document.documentElement.appendChild(f);
    JS
    expect(poll_until { s.evaluate_script('window.got') }).to eq('SecurityError')
  end
end
