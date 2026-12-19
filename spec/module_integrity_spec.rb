# frozen_string_literal: true

require 'capybara/simulated'
require 'digest'
require 'erb'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A module script's response is checked against its integrity metadata — its element's `integrity`, an import's the
# import map's (HTML "resolve a module integrity metadata") — one that does not match no module, a network error: its
# `error`, its graph none (SRI; Chrome and Firefox, csim-bench r13 `rv_sri` `ime dcl ice iie load`).
RSpec.describe 'module script integrity' do
  SRI_MODULE_BODY = 'document.title += "m"'
  SRI_MODULE_GOOD = "sha256-#{Digest::SHA256.base64digest(SRI_MODULE_BODY)}"
  SRI_MODULE_BAD  = 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='

  def title_of(markup)
    app = ->(env) {
      next [200, {'content-type' => 'text/javascript'}, [SRI_MODULE_BODY]] if env['PATH_INFO'] == '/m.js'

      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><title>t</title>#{markup}"]]
    }
    s = simulated_session(app)
    s.visit '/'
    s.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(document.title), 100)')
  end

  it 'runs one whose integrity matches and fires error for one whose does not' do
    expect(title_of(%(<script type="module" integrity="#{SRI_MODULE_GOOD}" src="/m.js" onerror="document.title += 'e'"></script>))).to eq('tm')
    expect(title_of(%(<script type="module" integrity="#{SRI_MODULE_BAD}" src="/m.js" onerror="document.title += 'e'"></script>))).to eq('te')
  end

  # …its verdict worked out once of a body the session's cache answers every visit with (RuntimeShared.text_facts), and
  # again for other metadata: the same bytes refused by it
  it 'checks the body the cache keeps once per metadata, the next visit answered as the first' do
    app = ->(env) {
      next [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=600'}, [SRI_MODULE_BODY]] if env['PATH_INFO'] == '/m.js'

      integrity = env['PATH_INFO'] == '/bad' ? SRI_MODULE_BAD : SRI_MODULE_GOOD
      [200, {'content-type' => 'text/html'}, [%(<!DOCTYPE html><title>t</title><script type="module" integrity="#{integrity}" src="/m.js" onerror="document.title += 'e'"></script>)]]
    }
    s = simulated_session(app)
    allow(Capybara::Simulated::Native).to receive(:module_response).and_call_original
    titles = %w[/ / /bad /bad].map {|path|
      s.visit path
      s.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(document.title), 100)')
    }
    expect(titles).to eq(%w[tm tm te te])
    expect(Capybara::Simulated::Native).to have_received(:module_response).twice
  end

  # (…its graph none, the inline script's `error` fired: HTML "execute the script element" of a null result)
  it "checks an import against its import map's integrity" do
    map = %(<script type="importmap">{"imports": {"m": "/m.js"}, "integrity": {"/m.js": "#{SRI_MODULE_BAD}"}}</script>)
    expect(title_of(%(#{map}<script type="module" onerror="document.title += 'e'">import "m"; document.title += "i"</script>))).to eq('te')
  end

  # …a `data:` or a `blob:` URL's as the network's (Fetch "main fetch" checks a scheme fetch's response too: Chrome and
  # Firefox fire `error` for either, csim-bench net44 `sri.html`)
  it "checks a data: or a blob: URL's module against its integrity" do
    data = "data:text/javascript,#{ERB::Util.url_encode(SRI_MODULE_BODY)}"
    expect(title_of(%(<script type="module" integrity="#{SRI_MODULE_BAD}" src="#{data}" onerror="document.title += 'e'"></script>))).to eq('te')
    expect(title_of(%(<script type="module" integrity="#{SRI_MODULE_GOOD}" src="#{data}" onerror="document.title += 'e'"></script>))).to eq('tm')
    blob = <<~HTML
      <script>
        const s = document.createElement('script');
        s.type = 'module';
        s.integrity = '%s';
        s.src = URL.createObjectURL(new Blob([#{SRI_MODULE_BODY.to_json}], {type: 'text/javascript'}));
        s.onerror = () => { document.title += 'e'; };
        document.head.append(s);
      </script>
    HTML
    expect(title_of(format(blob, SRI_MODULE_BAD))).to eq('te')
    expect(title_of(format(blob, SRI_MODULE_GOOD))).to eq('tm')
  end

  # …and one a service worker answers as the network's (Fetch "main fetch" checks whatever response it came to, a
  # worker's too: Chrome and Firefox fire `error`)
  it 'checks a module a service worker answers against its integrity' do
    worker = <<~JS
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => {
        if (new URL(e.request.url).pathname === '/scope/m.js') {
          e.respondWith(new Response(#{SRI_MODULE_BODY.to_json}, {headers: {'content-type': 'text/javascript'}}));
        }
      });
    JS
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/scope/page.html' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><title>t</title>']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>main']]
      end
    })
    session.visit '/'
    session.execute_script(<<~JS)
      navigator.serviceWorker.register('/sw.js', {scope: '/scope/'}).then(async (reg) => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise((res) => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        const frame = document.body.appendChild(document.createElement('iframe'));
        frame.src = '/scope/page.html';
        frame.onload = async () => {
          const doc = frame.contentDocument;
          for (const integrity of ['#{SRI_MODULE_BAD}', '#{SRI_MODULE_GOOD}']) {
            await new Promise((res) => {
              const s = doc.createElement('script');
              s.type = 'module';
              s.integrity = integrity;
              s.src = '/scope/m.js?' + integrity.length + doc.title.length;
              s.onload = res;
              s.onerror = () => { doc.title += 'e'; res(); };
              doc.head.append(s);
            });
          }
          window.got = doc.title;
        };
      });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq('tem')
  end
end
