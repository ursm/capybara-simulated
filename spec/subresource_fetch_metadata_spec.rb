# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# The destination and mode a subresource's request reports in its Fetch Metadata (Fetch Metadata Request Headers): a
# font's `font` (CSS Fonts 4 §4.9.1, a CORS request), a worker's script `worker` / `sharedworker` (HTML "fetch a classic
# worker script"), a script it imports `script` ("fetch a classic worker-imported script"), and a beacon's mode
# "no-cors" unless its body's Content-Type is no CORS-safelisted one (Beacon "sendBeacon"); a plugin's resource a
# navigation request of its element's destination (HTML `embed` / `object`), its element's `load` fired as it is in —
# an `object`'s `error` for a response that is no ok one — and a media element's poster an image's, its data its own.
RSpec.describe 'a subresource request', :https do
  include PollUntil

  let(:seen) { {} }
  let(:seen_site) { {} }
  let(:session) do
    simulated_session(lambda {|env|
      seen[env['PATH_INFO']] = [env['HTTP_SEC_FETCH_DEST'], env['HTTP_SEC_FETCH_MODE']]
      seen_site[env['PATH_INFO']] = [env['HTTP_SEC_FETCH_SITE'], env['HTTP_REFERER']]
      case env['PATH_INFO']
      when '/w.js', '/sw.js' then [200, {'content-type' => 'text/javascript'}, ["importScripts('/i.js'); postMessage(1);"]]
      when '/i.js', '/m2.js', '/d3.js' then [200, {'content-type' => 'text/javascript'}, ['']]
      when '/mw.js' then [200, {'content-type' => 'text/javascript'}, ["import './m2.js'; import('./d2.js');"]]
      when '/d2.js' then [200, {'content-type' => 'text/javascript'}, ["import './d3.js';"]]
      when '/f.woff', '/gone' then [404, {}, ['']]
      when '/e.svg', '/o.svg', '/i.svg', '/poster.png', '/a.mp3' then [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"/>']]
      else [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8>
        <style>@font-face { font-family: F; src: url(/f.woff); } p { font-family: F; }</style><p>x</p>
      HTML
      end
    })
  end

  it 'reports its destination and mode' do
    session.visit '/'
    session.execute_script(<<~JS)
      document.fonts.load('16px F');
      new Worker('/w.js');
      new SharedWorker('/sw.js');
      navigator.sendBeacon('/plain', 'x');
      navigator.sendBeacon('/json', new Blob(['{}'], {type: 'application/json'}));
    JS
    expect(poll_until { seen.size >= 7 && seen.except('/') }).to eq(
      '/f.woff' => %w[font cors],
      '/w.js'   => %w[worker same-origin],
      '/sw.js'  => %w[sharedworker same-origin],
      '/i.js'   => %w[script no-cors],
      '/plain'  => %w[empty no-cors],
      '/json'   => %w[empty cors]
    )
  end

  # (…and a worker's import of its own: the worker the client, an opaque one's site cross-site, its URL no referrer)
  it "sends a data: worker's import as its own" do
    session.visit '/'
    session.execute_script(%q{new Worker('data:text/javascript,importScripts("' + location.origin + '/i.js")')})
    expect(poll_until { seen['/i.js'] }).to eq(%w[script no-cors])
    expect(seen_site['/i.js']).to eq(['cross-site', nil])
  end

  # (…a module worker's graph of its destination, an `import()` and what that imports a script's)
  it "fetches a module worker's graph as the worker, its import() as a script" do
    session.visit '/'
    session.execute_script("new Worker('/mw.js', {type: 'module'})")
    expect(poll_until { seen['/d3.js'] && seen.slice('/mw.js', '/m2.js', '/d2.js', '/d3.js') }).to eq(
      '/mw.js' => %w[worker same-origin],
      '/m2.js' => %w[worker cors],
      '/d2.js' => %w[script cors],
      '/d3.js' => %w[script cors]
    )
  end

  # (…a worker's script referred by its creator's document as that document's referrer policy has it: HTML "fetch a
  # classic worker script" makes its request of the document's policy container)
  it "refers a worker's script by its creator's referrer policy" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.head.insertAdjacentHTML('beforeend', '<meta name=referrer content=no-referrer>');
      new Worker('/w.js');
      new SharedWorker('/sw.js');
    JS
    expect(poll_until { seen_site['/w.js'] && seen_site['/sw.js'] && seen_site.slice('/w.js', '/sw.js') }).to eq(
      '/w.js'  => ['same-origin', nil],
      '/sw.js' => ['same-origin', nil]
    )
  end

  it "fetches a plugin's resource as a navigation and a media element's as their destinations" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      for (const [tag, attr, url] of [['embed', 'src', '/e.svg'], ['object', 'data', '/o.svg'], ['object', 'data', '/gone']]) {
        const el = document.createElement(tag);
        el.addEventListener('load', () => events.push(`load ${url}`));
        el.addEventListener('error', () => events.push(`error ${url}`));
        el.setAttribute(attr, url);
        document.body.append(el);
      }
      document.body.insertAdjacentHTML('beforeend', '<video poster="/poster.png"></video><audio src="/a.mp3"></audio>');
    JS
    expect(poll_until { session.evaluate_script('events.length') == 3 && session.evaluate_script('events.sort()') }).to eq(['error /gone', 'load /e.svg', 'load /o.svg'])
    expect(seen.slice('/e.svg', '/o.svg', '/poster.png', '/a.mp3')).to eq(
      '/e.svg'      => %w[embed navigate],
      '/o.svg'      => %w[object navigate],
      '/poster.png' => %w[image no-cors],
      '/a.mp3'      => %w[audio no-cors]
    )
  end

  # (…each time its processing runs: a second element of the same resource, one inserted again, a resource set after
  # its insertion — and one no network answers loaded all the same)
  it "fires a plugin's load each time its processing runs" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      const make = (tag, label) => {
        const el = document.createElement(tag);
        el.addEventListener('load', () => events.push(`load ${label}`));
        el.addEventListener('error', () => events.push(`error ${label}`));
        return el;
      };
      for (const label of ['a', 'b']) { const e = make('embed', label); e.src = '/e.svg'; document.body.append(e); }
      window.again = make('object', 'again');
      again.data = '/o.svg';
      document.body.append(again);
      const late = make('object', 'late');
      document.body.append(late);
      late.data = '/o.svg';
      const local = make('object', 'data');
      local.data = 'data:image/svg+xml,<svg xmlns="http://www.w3.org/2000/svg"/>';
      document.body.append(local);
    JS
    expect(poll_until { session.evaluate_script('events.length') == 5 && session.evaluate_script('events.sort()') }).to eq(
      ['load a', 'load again', 'load b', 'load data', 'load late']
    )
    session.execute_script('again.remove(); document.body.append(again)')
    expect(poll_until { session.evaluate_script('events.length') == 6 && session.evaluate_script('events.at(-1)') }).to eq('load again')
  end

  # (…an `<object>` whose resource failed showing its fallback — whose plugins are processed then — sized by none it has
  # no more, and one in a media element's children no content of its)
  it "processes an object's fallback as it fails, and sizes a plugin by the resource it has" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      const on = (el, label) => ['load', 'error'].forEach((t) => el.addEventListener(t, () => events.push(`${t} ${label}`)));
      document.body.insertAdjacentHTML('beforeend', '<object id=outer data="/gone"><object id=inner data="/i.svg"></object></object>');
      window.sized = document.createElement('object');
      on(sized, 'sized');
      sized.data = '/o.svg';
      document.body.append(sized);
      const media = document.createElement('video');
      const muted = document.createElement('embed');
      on(muted, 'in-video');
      muted.src = '/e.svg';
      media.append(muted);
      document.body.append(media);
    JS
    expect(poll_until { session.evaluate_script('events.length') >= 1 && seen.key?('/i.svg') && session.evaluate_script('events.sort()') }).to eq(['load sized'])
    expect(session.evaluate_script('[sized.offsetWidth, sized.offsetHeight]')).to eq([100, 50])
    session.execute_script("sized.removeAttribute('data')")
    expect(session.evaluate_script('[sized.offsetWidth, sized.offsetHeight]')).to eq([300, 150])
    # (…a fallback's plugin processed once as the object it is in fails again, no more)
    session.execute_script(<<~JS)
      document.body.insertAdjacentHTML('beforeend', '<object id=o1 data="/gone"><object id=o2><embed id=leaf src="/e.svg"></object></object>');
      leaf.addEventListener('load', () => events.push('load leaf'));
    JS
    session.execute_script("o1.data = '/gone'")
    expect(poll_until { session.evaluate_script('events.length') == 2 && session.evaluate_script('events') }).to eq(['load sized', 'load leaf'])
    session.evaluate_script('1')
    expect(session.evaluate_script('events.length')).to eq(2)
    session.execute_script('events.pop()')
    # (…its resource set again to the value it had: processed again, once for both — Chrome and Firefox)
    session.execute_script("sized.data = '/o.svg'; sized.data = '/o.svg'")
    expect(poll_until { session.evaluate_script('events.length') == 2 && session.evaluate_script('events') }).to eq(['load sized', 'load sized'])
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(session.evaluate_script('events.length')).to eq(2)
  end

  it 'refuses a beacon over the keepalive quota' do
    session.visit '/'
    expect(session.evaluate_script("['x'.repeat(70000), 'x'.repeat(40000)].map((d, i) => navigator.sendBeacon('/q' + i, d))")).to eq([false, true])
  end
  # (…its fetch group's: each document's beacons in flight are counted against its own quota, a frame's not its page's)
  # A worker's its own as well, and the page's next document's anew, whatever the last one left in flight.
  it "counts a beacon against its own document's quota" do
    s = simulated_session(lambda {|env|
      sleep(env['PATH_INFO'].start_with?('/long') ? 3 : 0.3) if env['PATH_INFO'].start_with?('/held', '/long')   # (…in flight while the next is sent)
      if env['PATH_INFO'] == '/w.js'
        [200, {'content-type' => 'text/javascript'}, ["fetch('/held-w', {method: 'POST', keepalive: true, body: 'x'.repeat(40000)}).then(() => postMessage('sent'), (e) => postMessage(e.name));"]]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><iframe srcdoc="framed"></iframe>']]
      end
    })
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq([true, false, true])
      (() => {
        const big = 'x'.repeat(40000), framed = document.querySelector('iframe').contentWindow;
        return [navigator.sendBeacon('/held1', big), navigator.sendBeacon('/held2', big), framed.navigator.sendBeacon('/held3', big)];
      })()
    JS
    # (…the first beacons let go — a whole quota's beacon going through says so — then one held long while a worker's
    # keepalive goes out and the page navigates)
    poll_until { s.evaluate_script("navigator.sendBeacon('/drained', 'x'.repeat(65536))") }
    expect(s.evaluate_script("navigator.sendBeacon('/long1', 'x'.repeat(40000))")).to be(true)
    expect(s.evaluate_async_script("const done = arguments[0]; new Worker('/w.js').onmessage = (e) => done(e.data);")).to eq('sent')
    s.visit '/next'
    expect(s.evaluate_script("navigator.sendBeacon('/held4', 'x'.repeat(40000))")).to be(true)
  end
  # (…an about:blank document's request its creator's — its origin, which Sec-Fetch-Site compares, however deep — and not
  # the top-level one's: no referrer of its own to say otherwise; an image's and a style sheet's alike)
  # (…the other origin's frame served in-process)
  it "judges an about:blank document's image and sheet by its creator's origin", :every_host_local do
    load = lambda {|src|
      "const f = document.createElement('iframe'); document.body.append(f); new f.contentWindow.Image().src = '#{src}'; " \
        "const l = f.contentDocument.createElement('link'); l.rel = 'stylesheet'; l.href = '#{src.sub('.png', '.css')}'; f.contentDocument.head.append(l);"
    }
    sites = {}
    s = simulated_session(lambda {|env|
      sites[env['PATH_INFO']] = env['HTTP_SEC_FETCH_SITE']
      case env['PATH_INFO']
      when '/top.png', '/framed.png' then [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>']]
      when '/top.css', '/framed.css' then [200, {'content-type' => 'text/css'}, ['p {}']]
      when '/frame.html' then [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><body><script>#{load.call('https://www.example.com/framed.png')}</script>"]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><iframe src="https://other.test/frame.html"></iframe>']]
      end
    })
    s.visit '/'
    s.execute_script(load.call('/top.png'))
    expect(poll_until { s.evaluate_script('1') && sites.slice('/top.png', '/framed.png', '/top.css', '/framed.css').then {|got| got.size == 4 && got } }).to eq(
      '/top.png' => 'same-origin', '/framed.png' => 'cross-site', '/top.css' => 'same-origin', '/framed.css' => 'cross-site'
    )
  end
  # …and a blob: document's its blob URL's origin's — the frame of another origin that made it navigated to it — not its
  # parent's.
  # (…the other origin's frame served in-process)
  it "judges a blob: document's sheets by its own origin", :every_host_local do
    sites = {}
    blob = '<link rel=stylesheet href="https://other.test/own.css"><link rel=stylesheet href="https://www.example.com/page.css">'
    s = simulated_session(lambda {|env|
      sites[env['PATH_INFO']] = env['HTTP_SEC_FETCH_SITE']
      case env['PATH_INFO']
      when '/own.css', '/page.css' then [200, {'content-type' => 'text/css'}, ['p {}']]
      when '/frame.html' then [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><script>location = URL.createObjectURL(new Blob([#{blob.to_json}], {type: 'text/html'}));</script>"]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><iframe src="https://other.test/frame.html"></iframe>']]
      end
    })
    s.visit '/'
    expect(poll_until { s.evaluate_script('1') && sites.slice('/own.css', '/page.css').then {|got| got.size == 2 && got } }).to eq('/own.css' => 'same-origin', '/page.css' => 'cross-site')
  end
  # …the page's own a blob: document too, its subresources its blob URL's origin's requests.
  # (…the other origin served in-process)
  it "judges a top-level blob: document's sheets by its own origin", :every_host_local do
    sites = {}
    blob = '<link rel=stylesheet href="https://www.example.com/own.css"><link rel=stylesheet href="https://other.test/away.css">'
    s = simulated_session(lambda {|env|
      sites[env['PATH_INFO']] = env['HTTP_SEC_FETCH_SITE']
      case env['PATH_INFO']
      when '/own.css', '/away.css' then [200, {'content-type' => 'text/css'}, ['p {}']]
      else [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><script>location = URL.createObjectURL(new Blob([#{blob.to_json}], {type: 'text/html'}));</script>"]]
      end
    })
    s.visit '/'
    expect(poll_until { s.evaluate_script('1') && sites.slice('/own.css', '/away.css').then {|got| got.size == 2 && got } }).to eq('/own.css' => 'same-origin', '/away.css' => 'cross-site')
  end
  # …an about:blank document's, whose origin its creator's is, its creator's: a pop-up's that another origin's frame opened
  # not the page's — its cookies a top-level document's of that origin (Chrome and Firefox alike, measured 2026-12-14).
  # (…the other origin served in-process)
  it "judges an about:blank pop-up's subresources by its opener's origin", :every_host_local do
    sent = {}
    loads = {'img' => 'src', 'script' => 'src', 'link' => 'href'}
    s = simulated_session(lambda {|env|
      sent[env['PATH_INFO']] = [env['HTTP_SEC_FETCH_SITE'], env['HTTP_COOKIE']]
      case env['PATH_INFO']
      when '/set' then [200, {'content-type' => 'text/plain', 'set-cookie' => 'lax=1; SameSite=Lax; Path=/'}, ['']]
      when %r{\A/own/} then [200, {'content-type' => 'text/css'}, ['']]
      when '/frame'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><script>
            const w = open('about:blank');
            w.fetch('https://other.test/set').then(() => {
              for (const [name, attr] of Object.entries(#{loads.to_json})) {
                const el = w.document.createElement(name);
                el.rel = 'stylesheet';
                el[attr] = 'https://other.test/own/' + name;
                w.document.body.append(el);
              }
            });
          </script>
        HTML
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><iframe src="https://other.test/frame"></iframe>']]
      end
    })
    s.visit '/'
    paths = loads.keys.map {|name| "/own/#{name}" }
    expect(poll_until { s.evaluate_script('1') && sent.slice(*paths).then {|got| got.size == 3 && got } }).to eq(paths.to_h {|path| [path, ['same-origin', 'lax=1']] })
  end
  # …and the page's own, navigated to one, its origin's.
  it "judges the page's about:blank document's subresources by its own origin" do
    sites = {}
    s = simulated_session(lambda {|env|
      sites[env['PATH_INFO']] = env['HTTP_SEC_FETCH_SITE']
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']]
    })
    s.visit '/'
    s.execute_script("location = 'about:blank'")
    poll_until { s.evaluate_script('location.href') == 'about:blank' }
    s.execute_script("new Image().src = 'https://www.example.com/i.png'")
    expect(poll_until { s.evaluate_script('1') && sites['/i.png'] }).to eq('same-origin')
  end
end
