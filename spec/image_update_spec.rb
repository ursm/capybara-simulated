# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML "update the image data" (image_requests.rs): an image's `load` and `error` are element tasks — never a microtask
# — its new request pending while the current one still shows, the list of available images taking a source it holds
# at once, and the server's time a response took counted on the event loop's clock. Chrome and Firefox (csim-bench img13
# `i1`–`i7`, 2026-11-27) where noted.
RSpec.describe 'update the image data' do
  include PollUntil

  png    = File.binread(File.join(__dir__, 'wpt/images/anim-gr.png'))
  small  = File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))

  def image_session(png, small, requests = [])
    app = lambda {|env|
      path = env['PATH_INFO']
      requests << path unless path == '/'
      case path
      when '/'       then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']]
      when '/a.png'  then [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [png]]
      when '/b.png'  then [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
      when '/slow.png'
        sleep 0.1
        [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
      else [404, {'content-type' => 'text/plain'}, ['']]
      end
    }
    simulated_session(app).tap {|s| s.visit '/' }
  end

  # …until `js` holds, the page's clock stepped: a lazy image is looked at as the page is rendered, which no read of a script's is.
  def poll_page(session, js)
    poll_until {
      session.evaluate_async_script('setTimeout(arguments[0], 20)')
      session.evaluate_script(js)
    }
  end

  # Chrome and Firefox both: `A:t0` before `A load` — a `data:` image's `load`, and a missing one's `error`, are tasks
  # queued behind a timer set before the source was.
  it 'fires load and error from element tasks, after a timer queued before them' do
    s = image_session(png, small)
    s.execute_script(<<~JS)
      window.log = [];
      const a = new Image(), b = new Image();
      a.onload = () => log.push('a load');
      b.onerror = () => log.push('b error');
      setTimeout(() => log.push('t0'), 0);
      a.src = 'data:image/png;base64,#{[small].pack('m0')}';
      b.src = '/missing.png';
      Promise.resolve().then(() => log.push('micro'));
    JS
    poll_until { s.evaluate_script('log.length') >= 4 }
    expect(s.evaluate_script('log')).to eq(['micro', 't0', 'a load', 'b error'])
  end

  # Chrome 159 and Firefox 162, 2026-12-29: one the page has loaded, which a policy refuses since, is broken at once; one it never
  # asked for fires its `error` behind the timer.
  it 'fires the error of a loaded image a policy has come to refuse ahead of a timer set next' do
    s = image_session(png, small)
    s.execute_script(<<~JS)
      window.log = [];
      window.image = (name, src) => {
        const img = new Image();
        img.onload  = () => log.push(`${name} load`);
        img.onerror = () => log.push(`${name} error`);
        img.src = src;
        setTimeout(() => log.push(`${name} t0`), 0);
        return img;
      };
      image('first', '/a.png');
    JS
    poll_until { s.evaluate_script('log.length') >= 2 }
    s.execute_script(<<~JS)
      log.length = 0;
      const meta = document.createElement('meta');
      meta.httpEquiv = 'Content-Security-Policy';
      meta.content   = "img-src 'none'";
      document.head.append(meta);
      log.push(image('loaded', '/a.png').complete);
    JS
    poll_until { s.evaluate_script('log.length') >= 3 }
    expect(s.evaluate_script('log')).to eq([true, 'loaded error', 'loaded t0'])
    s.execute_script "log.length = 0; image('new', '/b.png')"
    poll_until { s.evaluate_script('log.length') >= 2 }
    expect(s.evaluate_script('log')).to eq(['new t0', 'new error'])
  end

  # A fragment parse's image elements are updated as their adoption into the context's document has them: an innerHTML
  # `<img>`, one in a declarative shadow root setHTMLUnsafe attaches, and in an XHTML document an XML fragment's prefixed
  # `<h:img>` — not one in template contents, nor an `<input>` of no image type.
  it "updates a fragment parse's image elements" do
    requests = []
    app = lambda {|env|
      requests << env['QUERY_STRING'] if env['PATH_INFO'] == '/a.png'
      case env['PATH_INFO']
      when '/' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']]
      when '/x' then [200, {'content-type' => 'application/xhtml+xml'}, ['<html xmlns="http://www.w3.org/1999/xhtml"><body/></html>']]
      else [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(<<~JS)
      document.body.innerHTML = '<p><img src="/a.png?1"></p><input src="/a.png?2"><template><img src="/a.png?3"></template><div></div>';
      document.body.lastChild.setHTMLUnsafe('<div><template shadowrootmode=open><img src="/a.png?4"></template></div>');
    JS
    s.evaluate_script('1')
    s.visit '/x'
    s.execute_script(%q(document.body.innerHTML = '<h:img xmlns:h="http://www.w3.org/1999/xhtml" src="/a.png?5"/><input src="/a.png?6"/>'))
    s.evaluate_script('1')
    expect(requests.sort).to eq(%w[1 4 5])
  end

  # A new request is pending while the current one is completely available: `complete` false at once, the current
  # image's natural size and URL read until the new one's `load` (Firefox, HTML; Chrome drops them at once), and an
  # empty `src` makes it complete with an `error` (both).
  it 'keeps the current image while a new request is pending, and errs on an empty src' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.log = [];
      const i = window.i = new Image();
      const read = () => [i.complete, i.naturalWidth, i.currentSrc.split('/').pop()].join();
      i.onload = () => {
        if (log.length) { log.push('load ' + read()); i.onload = null; i.src = ''; log.push('empty ' + read()); return; }
        log.push('first ' + read());
        i.src = '/b.png';
        log.push('sync ' + read());
        Promise.resolve().then(() => log.push('micro ' + read()));
      };
      i.onerror = () => log.push('error ' + read());
      i.src = '/a.png';
    JS
    poll_until { s.evaluate_script('log.length') >= 6 }
    expect(s.evaluate_script('log')).to eq([
      'first true,100,a.png', 'sync false,100,a.png', 'micro false,100,a.png', 'load true,1,b.png',
      'empty true,0,', 'error true,0,'
    ])
  end

  # The list of available images: a second image of a URL the first loaded is complete with its size at once — its
  # response's `no-store` notwithstanding ("ignore higher-layer caching", Chrome) — and fires `load` as a task, nothing
  # fetched again; an `src` set to the value it had fires `load` again (Chrome and Firefox).
  it 'takes a source the list of available images holds at once' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.log = [];
      const a = window.a = new Image();
      a.onload = () => {
        a.onload = () => log.push('again');
        const b = new Image();
        b.onload = () => log.push('b load');
        b.src = '/a.png';
        log.push('b ' + b.complete + ' ' + b.naturalWidth);
        a.src = '/a.png';
      };
      a.src = '/a.png';
    JS
    poll_until { s.evaluate_script('log.length') >= 3 }
    expect(s.evaluate_script('log')).to eq(['b true 100', 'b load', 'again'])
    expect(requests).to eq(['/a.png'])
  end

  # A `decode()` of an image whose request turns out broken is rejected ahead of its `error` (Chrome and Firefox).
  it 'rejects a decode of a broken image ahead of its error' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.log = [];
      const j = new Image();
      j.onerror = () => log.push('error');
      j.src = '/missing.png';
      j.decode().catch((e) => log.push('rejected ' + e.name));
    JS
    poll_until { s.evaluate_script('log.length') >= 2 }
    expect(s.evaluate_script('log')).to eq(['rejected EncodingError', 'error'])
  end

  # …and one of the image an update selects again waits on where the image is at hand, not where it is still to be fetched:
  # Chrome 159 and Firefox 162 both (2026-12-28).
  it 'keeps a decode of an image selected again from the list of available images alone' do
    {
      "i.src = '/b.png'; decode(); i.src = '/b.png'"              => %w[EncodingError decoded],
      "i.src = '/b.png'; decode(); p.append(i)"                   => %w[EncodingError decoded],
      "i.src = '/b.png'; decode(); i.srcset = '/b.png'"           => %w[EncodingError decoded],
      "i.srcset = '/missing.png'; decode(); i.srcset = '/b.png'"  => %w[EncodingError EncodingError],
      "i.src = '/b.png'; decode()"                                => %w[decoded decoded]
    }.each do |change, outcomes|
      outcomes.zip([false, true]).each do |outcome, available|
        s = image_session(png, small)
        if available
          s.execute_script "document.body.innerHTML = '<img src=/b.png onload=\"window.loaded = true\">'"
          poll_page s, 'window.loaded'
        end
        s.execute_script(<<~JS)
          window.log = [];
          const p = document.createElement('picture'), i = new Image();
          const decode = () => i.decode().then(() => log.push('decoded'), (e) => log.push(e.name));
          #{change};
        JS
        poll_page s, 'log.length === 1'
        expect(s.evaluate_script('log')).to eq([outcome]), "#{change}, available: #{available}"
      end
    end
  end

  it 'keeps a decode of a loaded image moved into a <picture> that selects it' do
    s = image_session(png, small)
    s.execute_script "document.body.innerHTML = '<picture id=p></picture><img src=/b.png onload=\"window.loaded = true\">'"
    poll_page s, 'window.loaded'
    s.execute_script(<<~'JS')
      window.log = [];
      const i = document.querySelector('img');
      i.decode().then(() => log.push('decoded'), (e) => log.push(e.name));
      p.append(i);
    JS
    poll_page s, 'log.length === 1'
    expect(s.evaluate_script('log')).to eq(%w[decoded])
  end

  # A request dropped delays the page's `load` no more, whatever its image is left with — and fires no `error` for it.
  it 'fires the load of the page as an image being fetched loses its source' do
    slow = '/slow.png'
    {
      %(<img id=i srcset="#{slow}">)                                          => 'i.srcset = ""',
      %(<img id=i srcset="#{slow}" class=bad>)                                => 'i.srcset = "/b.png 1q"',
      %(<img id=i srcset="#{slow}" class=none>)                               => 'i.removeAttribute("srcset")',
      %(<img id=i src="#{slow}">)                                             => 'i.removeAttribute("src")',
      %(<picture><source id=o srcset="#{slow}"><img id=i></picture>)          => 'o.remove()',
      %(<picture><source id=o srcset="#{slow}"><img id=i alt=""></picture>)   => 'o.media = "print"',
      %(<picture id=p><source srcset="#{slow}"><img id=i></picture>)          => 'p.before(i)',
      %(<picture id=p><source srcset="#{slow}"><img id=i alt=""></picture>)   => 'i.remove()'
    }.each do |html, change|
      app = lambda {|env|
        if env['PATH_INFO'] == slow
          sleep 0.6
          next [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
        end
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset=utf-8><script>window.log = []; onload = () => log.push('load');</script>
          <body>#{html}<script>
            i.onerror = () => log.push('error');
            setTimeout(() => { #{change}; }, 50);
          </script>
        HTML
      }
      s = simulated_session(app)
      s.visit '/'
      poll_page s, 'log.length > 0'
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(s.evaluate_script('log')).to eq(%w[load]), "#{html} #{change}"
    end
  end

  it "lands an image's response in a frame whose parser waits for a script" do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/a.png' then [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [png]]
      when '/slow.js'
        sleep 0.15
        [200, {'content-type' => 'text/javascript'}, ['parent.log.push("script")']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset=utf-8><script>window.log = []; onload = () => log.push('load');</script>
          <iframe srcdoc="<img src=/a.png onload=&quot;parent.log.push('image')&quot;><script src=/slow.js></script>" onload="log.push('frame')"></iframe>
        HTML
      end
    }
    s = simulated_session(app)
    s.visit '/'
    poll_page s, 'log.includes("load")'
    expect(s.evaluate_script('log')).to match_array(%w[script image frame load])
    expect(s.evaluate_script('log.slice(-2)')).to eq(%w[frame load])
  end

  it 'loads an image again as its crossorigin changes state, not as it is spelled another way' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.loads = 0;
      window.i = new Image();
      i.onload = () => { loads += 1; };
      i.crossOrigin = 'anonymous';
      i.src = '/b.png';
    JS
    poll_page s, 'loads === 1'
    s.execute_script "i.setAttribute('crossorigin', '')"
    s.evaluate_async_script('setTimeout(arguments[0], 100)')
    expect(s.evaluate_script('loads')).to eq(1)
    s.execute_script "i.removeAttribute('crossorigin')"
    poll_page s, 'loads === 2'
  end

  # The time its server took (an app's `sleep`) lands a response that far after its fetch began, on the event loop's
  # clock: before a later timer, its `load` holding the document's.
  it 'lands a response as far after its fetch began as its server took' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.log = [];
      const i = new Image(), t = performance.now();
      i.onload = () => log.push('load ' + (performance.now() - t >= 100));
      i.src = '/slow.png';
      setTimeout(() => log.push('t700'), 700);
    JS
    poll_until { s.evaluate_script('log.length') >= 2 }
    expect(s.evaluate_script('log')).to eq(['load true', 't700'])
  end

  # HTML lazy loading: an `<img loading=lazy>` below the fold is fetched once it nears the viewport, the page's `load`
  # never waiting for it (Chrome and Firefox; Chrome fetches nothing before, csim-bench img13 `i9`).
  it 'puts a lazy image off until it nears the viewport, the load waiting for none' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.log = [];
      document.body.innerHTML = '<div style="height: 5000px"></div><img id=lazy loading=lazy src="/b.png">';
      lazy.onload = () => log.push('lazy load');
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 200)')
    expect([s.evaluate_script('[log.join(), lazy.complete]'), requests]).to eq([['', false], []])
    s.execute_script('lazy.scrollIntoView()')
    poll_page s, 'log.length >= 1'
    expect(requests).to eq(['/b.png'])
  end

  # HTML "will lazy load element steps": not where scripting is disabled for the image.
  it 'loads a lazy image far from the viewport once it is in a document whose scripts do not run' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      document.body.innerHTML = '<div style="height: 5000px"></div><img id=lazy loading=lazy src="/b.png"><iframe id=inert sandbox="allow-same-origin"></iframe>';
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 100)')
    expect(requests).to eq([])
    s.execute_script('window.landed = 0; lazy.onload = () => { landed += 1; }; inert.contentDocument.body.append(lazy)')
    poll_page s, 'landed === 1'
    expect(requests).to eq(['/b.png'])
  end

  it 'fetches the source a lazy image has as its loading turns eager, not the one it had' do
    ["lazy.src = '/b.png'; lazy.loading = 'eager'", "lazy.src = '/b.png'; setTimeout(() => { lazy.loading = 'eager'; }, 50)"].each do |change|
      requests = []
      s = image_session(png, small, requests)
      s.execute_script(<<~'JS')
        window.landed = 0;
        document.body.innerHTML = '<div style="height: 5000px"></div><img id=lazy loading=lazy src="/a.png" onload="landed += 1">';
      JS
      s.evaluate_async_script('setTimeout(arguments[0], 100)')
      s.execute_script(change)
      poll_page s, 'landed === 1'
      expect(requests).to eq(%w[/b.png]), change
    end
  end

  # (…a viewport resized since is Chrome 159's and Firefox 162's reaction: HTML keeps the source of an image put off)
  it 'fetches the source a put-off image selects as it is loaded' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.landed = 0;
      document.body.innerHTML = `<div style="height: 9000px"></div>
        <picture><source media="(min-width: 700px)" srcset="/a.png"><img id=lazy loading=lazy src="/b.png" onload="landed += 1"></picture>`;
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 100)')
    s.current_window.resize_to(500, 600)
    s.execute_script('lazy.scrollIntoView()')
    poll_page s, 'landed === 1'
    expect(requests).to eq(%w[/b.png])
  end

  it 'gives a put-off image the density its source has since' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.landed = 0;
      document.body.innerHTML = '<div style="height: 5000px"></div><img id=lazy loading=lazy src="/a.png" onload="landed += 1">';
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 100)')
    s.execute_script("lazy.srcset = '/a.png 2x'; lazy.removeAttribute('src'); setTimeout(() => { lazy.loading = 'eager'; }, 50)")
    poll_page s, 'landed === 1'
    expect(s.evaluate_script('lazy.naturalWidth')).to eq(50)
  end

  # HTML's relevant mutations: an `<img>`'s insertion and removing steps where its parent is, or was, a `<picture>`.
  it 'selects the source of an image again as it goes into or out of a <picture>' do
    {
      'p.before(i)'                           => '/b.png',
      'i.remove()'                            => '/b.png',
      'p.replaceChildren()'                   => '/b.png',
      'p.replaceWith(i)'                      => '/b.png',
      'document.body.append(i); p.prepend(i)' => '/b.png',
      'document.body.append(i); p.append(i)'  => '/a.png'
    }.each do |change, source|
      s = image_session(png, small)
      s.execute_script(<<~'JS')
        window.log = [];
        document.body.innerHTML = '<picture id=p><source srcset="/a.png"><img id=i src="/b.png"></picture>';
        window.i = document.getElementById('i');
        window.p = document.getElementById('p');
        i.onload = () => log.push(new URL(i.currentSrc).pathname);
      JS
      poll_page s, 'log.length === 1'
      expect(s.evaluate_script('log')).to eq(['/a.png'])
      s.execute_script(change)
      poll_page s, 'log.length === 2'
      expect(s.evaluate_script('log[1]')).to eq(source), change
    end
  end

  # HTML fires an `error` where nothing is selected and "element has a src attribute or it uses srcset or picture"; Chrome 159 and
  # Firefox 162 ask for the `src` alone (2026-12-28), which a library that loads images later relies on.
  it 'fires no error at an image with no src, in a <picture> or with a srcset that names nothing' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.log = [];
      document.body.innerHTML = `
        <picture><source data-srcset="/a.png"><img data-src="/b.png"></picture>
        <picture><source media="print" srcset="/a.png"><img></picture>
        <picture id=p></picture><img srcset=""><img srcset=" , ">`;
      p.append(new Image());
      document.body.append(p.parentNode.querySelector('picture').cloneNode(true));
      for (const i of document.images) i.onload = i.onerror = (e) => log.push(e.type);
      const empty = new Image();
      empty.onerror = () => log.push('empty');
      empty.src = '';
      p.append(empty);
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 100)')
    expect(s.evaluate_script('log')).to eq(%w[empty])
    s.execute_script('document.body.append(p.lastChild)')
    poll_page s, 'log.length === 2'
    expect(s.evaluate_script('log')).to eq(%w[empty empty])
  end

  # …the list of available images asked for the source selected, whichever names it: one load, and no request.
  it 'takes a source its <picture> or srcset selects from the list of available images' do
    {
      "i.src = '/b.png'; p.append(source, i)"                          => '/a.png',
      "i.src = '/b.png'; p.append(i)"                                  => '/b.png',
      "i.src = '/b.png'; i.srcset = '/a.png'"                          => '/a.png',
      "p.append(source, i); i.src = '/b.png'"                          => '/a.png',
      "p.innerHTML = '<source srcset=/a.png><img src=/b.png>'; take()" => '/a.png'
    }.each do |change, source|
      requests = []
      s = image_session(png, small, requests)
      s.execute_script(<<~'JS')
        window.loaded = 0;
        document.body.innerHTML = '<img src=/a.png onload="loaded += 1"><img src=/b.png onload="loaded += 1"><picture id=p></picture>';
      JS
      poll_page s, 'loaded === 2'
      s.execute_script(<<~JS)
        window.log = [];
        const p = document.getElementById('p'), source = Object.assign(document.createElement('source'), {srcset: '/a.png'});
        let i = new Image();
        const take = () => { i = p.querySelector('img'); };
        #{change};
        i.onload = () => log.push(new URL(i.currentSrc).pathname);
      JS
      s.evaluate_async_script('setTimeout(arguments[0], 100)')
      expect(s.evaluate_script('log')).to eq([source]), change
      expect(requests.sort).to eq(%w[/a.png /b.png]), change
    end
  end

  # …each as Chrome 159 and Firefox 162 have it, but the natural size of a `0x` image, which is Firefox's (Chrome: 33554431).
  it 'selects a srcset candidate by its descriptors' do
    {
      '/b.png 1X'              => nil,
      '/b.png 1x 2x'           => nil,
      '/b.png 100h'            => nil,
      '/b.png 2147483648w'     => nil,
      '/b.png (1x, /a.png 1x'  => nil,
      '/b.png 0x'              => ['/b.png', 1],
      '/a.png .5x, /b.png .5x' => ['/a.png', 200],
      '/a.png 100w, /b.png 1x' => ['/b.png', 1]
    }.each do |srcset, selected|
      s = image_session(png, small)
      s.execute_script(<<~JS)
        window.log = [];
        const i = new Image();
        i.onload = () => log.push(new URL(i.currentSrc).pathname, i.naturalWidth);
        i.srcset = '#{srcset}';
      JS
      s.evaluate_async_script('setTimeout(arguments[0], 100)')
      expect(s.evaluate_script('log')).to eq(selected || []), srcset
    end
  end

  # …and a density next to none leaves an image no larger than a box can be (Chrome 159; its `0x` one is as large).
  it 'bounds the size a tiny density gives an image' do
    s = image_session(png, small)
    s.execute_script "document.body.innerHTML = '<img srcset=\"/b.png 1e-9x\" onload=\"window.loaded = true\">'"
    poll_page s, 'window.loaded'
    expect(s.evaluate_script('document.images[0].naturalWidth')).to eq(33_554_431)
    expect(s.evaluate_script('document.images[0].getBoundingClientRect().width')).to be_within(1).of(33_554_432)
  end

  # HTML's `complete` asks whether the current request is completely available, not about an update to come; Chrome 159 has it so,
  # Firefox 162 for innerHTML alone — and both false where another source is selected.
  it 'is complete as it is moved into a <picture> that selects the image it shows' do
    s = image_session(png, small)
    s.execute_script "document.body.innerHTML = '<picture id=p></picture><img src=/b.png onload=\"window.loaded = true\">'"
    poll_page s, 'window.loaded'
    s.execute_script(<<~'JS')
      const i = document.querySelector('img'), other = document.createElement('source');
      p.innerHTML = '<img src=/b.png>';
      window.log = [p.firstChild.complete];
      p.append(i);
      log.push(i.complete);
      other.srcset = '/c.png';
      p.prepend(other);
      log.push(i.complete);
    JS
    expect(s.evaluate_script('log')).to eq([true, true, false])
  end

  # Chrome 159 and Firefox 162, where HTML's moving steps are those of an `<img>` or a `<source>` moved out alone (2026-12-28).
  it 'selects the source of an image again as moveBefore() moves it, or a <source> of its <picture>' do
    {
      'document.body.moveBefore(i, null)'      => %w[/a.png /b.png],
      'document.body.moveBefore(source, null)' => %w[/a.png /b.png],
      'p.moveBefore(i, source)'                => %w[/a.png /b.png],
      'p.moveBefore(source, null)'             => %w[/a.png /b.png],
      'o.moveBefore(i, null)'                  => %w[/a.png /slow.png],
      'document.body.moveBefore(p, null)'      => %w[/a.png]
    }.each do |move, sources|
      s = image_session(png, small)
      s.execute_script(<<~'JS')
        window.log = [];
        document.body.innerHTML = `<picture id=p><source srcset="/a.png"><img src="/b.png"></picture>
          <picture id=o><source srcset="/slow.png"></picture>`;
        window.i = document.querySelector('img');
        window.source = document.querySelector('source');
        i.onload = () => log.push(new URL(i.currentSrc).pathname);
      JS
      poll_page s, 'log.length === 1'
      s.execute_script(move)
      s.evaluate_async_script('setTimeout(arguments[0], 300)')
      poll_page s, "log.length === #{sources.size}"
      expect(s.evaluate_script('log')).to eq(sources), move
    end
  end

  # (…where HTML puts off each load of a lazy image: Chrome 159 and Firefox 162)
  it 'puts off no load of an image whose load put off was resumed' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.landed = 0;
      document.body.innerHTML = '<img id=lazy loading=lazy src="/a.png" onload="landed += 1"><div style="height: 5000px"></div>';
    JS
    poll_page s, 'landed === 1'
    s.execute_script('scrollTo(0, 5000)')
    s.evaluate_async_script('setTimeout(arguments[0], 50)')
    s.execute_script("lazy.src = '/b.png'")
    poll_page s, 'landed === 2'
    expect(s.evaluate_script('lazy.currentSrc')).to end_with('/b.png')
    s.execute_script("window.copy = lazy.cloneNode(); copy.id = 'copy'; lazy.after(copy); setTimeout(() => { copy.src = '/slow.png'; }, 50)")
    poll_page s, 'copy.complete && copy.currentSrc.endsWith("/slow.png")'
    # (…but HTML's for one that had no source since, where Chrome puts it off and Firefox does not)
    s.execute_script("lazy.removeAttribute('src'); lazy.src = '/slow.png?again'")
    s.evaluate_async_script('setTimeout(arguments[0], 300)')
    expect(s.evaluate_script('lazy.complete')).to be(false)
  end

  # `loading` is none of HTML's relevant mutations of an <img>.
  it 'does not load a lazy image again as its loading changes' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.log = [];
      document.body.innerHTML = '<img id=lazy loading=lazy srcset="/a.png 100w" sizes="auto" style="width: 20px" onload="log.push(1)">';
    JS
    poll_page s, 'log.length === 1'
    ["lazy.setAttribute('loading', 'LAZY')", "lazy.loading = 'eager'", "document.body.append(Object.assign(new Image(), {src: '/b.png', onload: () => log.push(2)}))"].each do |change|
      s.execute_script(change)
      s.evaluate_async_script('setTimeout(arguments[0], 100)')
    end
    poll_page s, 'log.at(-1) === 2'
    expect(requests).to eq(%w[/a.png /b.png])
  end

  # …nor once it is fetched, near the viewport from the start or its `loading` turned eager (Chrome 159 and Firefox 162).
  it 'fires the load of the page without a lazy image that is being fetched' do
    ['', "<script>lazy.loading = 'eager'</script>"].each do |script|
      s = simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/html'}, [<<~HTML]] if env['PATH_INFO'] == '/'
          <!DOCTYPE html><meta charset=utf-8><script>window.log = []; onload = () => log.push('page');</script>
          <img src="/100.png"><img id=lazy loading=lazy src="/300.png" onload="log.push('lazy')">#{script}
        HTML

        sleep env['PATH_INFO'][/\d+/].to_i / 1000.0
        [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
      })
      s.visit '/'
      poll_until { s.evaluate_script('log.length') == 2 }
      expect(s.evaluate_script('log')).to eq(%w[page lazy]), script
    end
  end

  # …but it loads at its time, before that of a page a slower frame holds (Chrome 159 and Firefox 162).
  it 'loads a lazy image before the page whose load something slower delays' do
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, [<<~HTML]] if env['PATH_INFO'] == '/'
        <!DOCTYPE html><meta charset=utf-8><script>window.log = []; onload = () => log.push('page');</script>
        <img loading=lazy src="/100.png" onload="log.push('lazy')"><iframe src="/300" onload="log.push('frame')"></iframe>
      HTML

      sleep env['PATH_INFO'][/\d+/].to_i / 1000.0
      next [200, {'content-type' => 'text/html'}, ['framed']] if env['PATH_INFO'] == '/300'

      [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
    })
    s.visit '/'
    expect(s.evaluate_script('log')).to eq(%w[lazy frame page])
  end

  # …and one that takes longer than that holds up no visit: its server answers once the visit is over.
  it 'does not wait for a lazy image that lands after the load' do
    asked, over, answered = Queue.new, Queue.new, Queue.new
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/image'
        asked << true
        over.pop(timeout: 20)
        answered << true
        [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
      when '/frame'
        sleep 0.1
        [200, {'content-type' => 'text/html'}, ['framed']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img loading=lazy src="/image"><iframe src="/frame"></iframe>']]
      end
    })
    s.visit '/'
    expect(asked.pop(timeout: 20)).to be true
    expect(answered).to be_empty
  ensure
    over << true
  end

  # HTML's lazy load margin is a SCROLL margin: an image just below a scroller's scrollport is near enough, one below an
  # `overflow: clip` box is clipped away, one far below the scrollport waits (Chrome and Firefox).
  it 'loads a lazy image near the scrollport of a scroller it is in' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      const boxed = (id, overflow, top) => `<div style="width: 100px; height: 100px; overflow: ${overflow}"><div style="height: ${top}px"></div><img loading=lazy src="/${id}.png"></div>`;
      document.body.innerHTML = boxed('a', 'auto', 600) + boxed('b', 'clip', 600) + boxed('c', 'auto', 3500);
    JS
    s.execute_script("setTimeout(() => { document.body.id = 'later'; }, 500)")
    poll_until { s.evaluate_script("document.body.id === 'later'") }
    expect(requests).to eq(['/a.png'])
  end

  # `sizes` gives the width-described candidates their density: at an 800px viewport, `sizes="(min-width: 600px) 25vw"`
  # is 200px, so a `400w` is 2x and a `200w` 1x — the 1x taken (HTML "parse a sizes attribute").
  it 'selects among width descriptors by the source size sizes gives' do
    s = image_session(png, small)
    s.current_window.resize_to(800, 600)
    s.execute_script(<<~'JS')
      window.log = [];
      const i = new Image();
      i.sizes = '(min-width: 600px) 25vw, 100vw';
      i.srcset = '/a.png 400w, /b.png 200w';
      i.onload = () => log.push(i.currentSrc.split('/').pop());
    JS
    poll_until { s.evaluate_script('log.length') >= 1 }
    expect(s.evaluate_script('log')).to eq(['b.png'])
  end

  # An image the list of available images takes decodes, its `currentSrc` its URL at once (Chrome and Firefox, rv `dec`).
  it 'decodes an image the list of available images takes' do
    s = image_session(png, small)
    s.execute_script(<<~'JS')
      window.log = [];
      const a = new Image();
      a.onload = () => {
        const b = new Image();
        b.src = '/a.png';
        log.push(b.currentSrc.split('/').pop());
        b.decode().then(() => log.push('decoded'), (e) => log.push(e.name));
      };
      a.src = '/a.png';
    JS
    poll_until { s.evaluate_script('log.length') >= 2 }
    expect(s.evaluate_script('log')).to eq(['a.png', 'decoded'])
  end

  # A page's images are fetched at once, beside each other, as a browser fetches them: ten whose server takes 200 ms each
  # load in about 200 ms of real time, not two seconds — each landing 200 ms after it began on the clock all the same.
  it "fetches a page's images at once, each landing at its server's time" do
    slow = File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))
    app = lambda {|env|
      next [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{(0...10).map {|i| "<img src=/s#{i}.png>" }.join}"]] if env['PATH_INFO'] == '/'

      sleep 0.2
      [200, {'content-type' => 'image/png'}, [slow]]
    }
    s = simulated_session(app)
    t = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    s.visit '/'
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t).to be < 1.2
    expect(s.evaluate_script('[...document.images].every((i) => i.complete && i.naturalWidth === 1)')).to be true
    expect(s.evaluate_script('performance.now()')).to be >= 200
  end

  # A lazy image in a frame the top-level viewport is far from waits for the frame to near it (Chrome and Firefox, rv
  # `lazy2`); `sizes=auto` sizes an image 300x150 by the UA sheet's size containment (both).
  it "takes a frame's place in the page for its lazy images, and sizes an auto-sized image 300 wide" do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.log = [];
      document.body.style.margin = '0';
      document.body.innerHTML = '<img id=auto sizes="auto, 50px" srcset="/a.png 100w"><div style="height: 6000px"></div><iframe id=far></iframe>';
      far.srcdoc = '<img loading=lazy src="/b.png" onload="parent.log.push(1)">';
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 300)')
    expect([s.evaluate_script('[log.length, auto.width]'), requests.include?('/b.png')]).to eq([[0, 300], false])
    s.execute_script('far.scrollIntoView()')
    poll_until { s.evaluate_script('log.length') >= 1 }
    expect(requests).to include('/b.png')
  end

  # A lazy image is as near as its ancestors' `clip-path` leaves it, the content of a `<clipPath>` styled as it is
  # measured — a text a face nothing measured before sets, a size the style sheet gives — and one that leaves nothing keeps
  # it from loading (Chrome; Firefox loads all three).
  it 'loads a lazy image a clip-path shows some of' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      document.body.innerHTML = `<style>.sized { width: 30px; height: 15px; font-size: 30px }</style>
        <svg width=0 height=0><clipPath id=text><text class=sized y=20>hey</text></clipPath><clipPath id=rect><rect class=sized /></clipPath></svg>` +
        ['inset(100%)', 'url(#text)', 'url(#rect)'].map((path, i) => `<div style="clip-path: ${path}"><img loading=lazy width=10 height=10 src="/${i}.png"></div>`).join('');
    JS
    s.evaluate_async_script('setTimeout(arguments[0], 300)')
    expect(requests.grep(/[012]/)).to contain_exactly('/1.png', '/2.png')
  end

  # A test's `sleep` while an image is in flight costs its own time once: the clock it moves already waited that long in
  # real time for the image (rv `hang`; f218cf265 paced it again, twice the time).
  it "pays a test's sleep once while an image is in flight" do
    app = lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] if env['PATH_INFO'] == '/'

      sleep 2
      [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))]]
    }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script("window.i = new Image(); i.src = '/slow.png'; setTimeout(() => {}, 5000)")
    t = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    sleep 1
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - t).to be < 1.5
  end

  # A `sleep` that runs past an image's landing lands it in turn: before a timer due after it (rv `sleeppast`).
  it "lands an image a test's sleep ran past ahead of the timers due after it" do
    app = lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] if env['PATH_INFO'] == '/'

      sleep 1
      [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))]]
    }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(<<~'JS')
      window.log = [];
      const i = new Image();
      i.onload = () => log.push('img');
      i.src = '/slow.png';
      setTimeout(() => log.push('t2000'), 2000);
    JS
    sleep 3
    poll_until { s.evaluate_script('log.length') >= 2 }
    expect(s.evaluate_script('log')).to eq(%w[img t2000])
  end

  # A frame whose image holds its load keeps a wait for its container's `load` polling until the image lands (rv
  # `frameimg`).
  it "keeps a wait polling while a frame's image holds its load" do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']]
      when '/f' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><img src=/slow.png>']]
      else
        sleep 0.6
        [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))]]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(<<~'JS')
      const f = document.createElement('iframe');
      f.onload = () => { const p = document.createElement('p'); p.id = p.textContent = 'loaded'; document.body.append(p); };
      f.src = '/f';
      document.body.append(f);
    JS
    expect(s).to have_css('#loaded', wait: 3)
  end

  # …and any other of the page's, whose `load` may bring what the wait is for: it gave up after 0.1 s.
  it 'keeps a wait polling while an image a script asked for is fetched' do
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] if env['PATH_INFO'] == '/'

      sleep 0.5
      [200, {'content-type' => 'image/png'}, [small]]
    })
    s.visit '/'
    s.execute_script("window.i = new Image(); i.onload = () => { document.body.append('shown') }; i.src = '/slow.png'")
    expect(s).to have_text('shown', wait: 3)
  end

  # What a request under way, and one many images wait for, come to: Chrome 159 and Firefox 162 both, 2026-12-28, where the
  # figures are not said to be one's.
  describe 'of requests under way' do
    def coming_session(small, requests, page: '')
      app = lambda {|env|
        path = env['PATH_INFO']
        requests << path if path.end_with?('.png')
        case path
        when '/sw.js'
          js = 'self.asked = 0; onactivate = (e) => e.waitUntil(clients.claim()); oninstall = () => skipWaiting();' \
               "onfetch = (e) => { if (e.request.url.endsWith('/asked')) e.respondWith(new Response(String(asked)));" \
               "else if (e.request.url.endsWith('.png')) { asked++; if (!e.request.url.includes('let')) e.respondWith((async () => { if (e.request.url.includes('slow')) await new Promise((r) => setTimeout(r, 200)); return fetch(e.request); })()); } };"
          [200, {'content-type' => 'text/javascript'}, [js]]
        when '/gone.png' then sleep 0.1; [404, {'content-type' => 'text/plain', 'cache-control' => 'no-store'}, ['']]
        when '/kept.png' then [200, {'content-type' => 'image/png', 'cache-control' => 'max-age=60'}, [small]]
        when /png/
          sleep 0.15
          [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [small]]
        else [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body><script>window.log = []; const read = (i) => [i.complete, i.naturalWidth, i.currentSrc.split('/').pop()].join();</script>#{page}"]]
        end
      }
      simulated_session(app).tap {|s| s.visit '/' }
    end

    # HTML's step 9 leaves a request of the same URL alone; where the URL is the current request's, and that one is still
    # coming, it has it restart too.
    it 'asks again where the CORS mode changes meanwhile, and not where it is spelled otherwise' do
      ask = lambda {|from, to|
        requests = []
        s = coming_session(small, requests)
        s.execute_script(<<~JS, from, to)
          const i = new Image(), [from, to] = arguments;
          i.crossOrigin = from;
          i.onload = () => log.push(read(i));
          i.src = '/c.png';
          setTimeout(() => { i.crossOrigin = to; log.push(read(i)); }, 20);
        JS
        poll_page(s, 'log.length >= 2')
        [requests.length, s.evaluate_script('log')]
      }
      expect(ask.(nil, 'anonymous')).to eq([2, ['false,0,c.png', 'true,1,c.png']])
      expect(ask.('anonymous', nil)).to eq([2, ['false,0,c.png', 'true,1,c.png']])
      expect(ask.('anonymous', 'use-credentials')).to eq([2, ['false,0,c.png', 'true,1,c.png']])
      expect(ask.('', 'anonymous')).to eq([1, ['false,0,c.png', 'true,1,c.png']])
    end

    # …one pending behind an image that shows, too, where HTML makes no other request for the URL it is for.
    it 'asks again for a request pending behind an image that shows' do
      requests = []
      s = coming_session(small, requests)
      s.execute_script(<<~'JS')
        const i = new Image();
        i.src = '/kept.png';
        i.onload = () => {
          i.onload = () => log.push(read(i));
          i.src = '/c.png';
          setTimeout(() => { i.crossOrigin = 'anonymous'; }, 20);
        };
      JS
      poll_page(s, 'log.length > 0')
      expect([requests.count('/c.png'), s.evaluate_script('log')]).to eq([2, ['true,1,c.png']])
    end

    it 'makes one request, and one timing entry, for the images of one URL and CORS mode, whatever its response says of caching' do
      requests = []
      s = coming_session(small, requests)
      s.execute_script(<<~'JS')
        const image = (name, set) => { const i = set(new Image()); i.onload = () => log.push(name); i.onerror = () => log.push(name + ' error'); };
        const of = (src, more = {}) => (i) => Object.assign(i, more, { src });
        image('first', of('/c.png'));
        image('second', of('/c.png', { referrerPolicy: 'no-referrer' }));
        image('broken', of('/gone.png'));
        image('broken too', of('/gone.png'));
        image('cors', of('/gone.png', { crossOrigin: 'anonymous' }));
        setTimeout(() => image('later', of('/c.png')), 50);
      JS
      poll_page(s, 'log.length >= 6')
      expect(s.evaluate_script('log')).to contain_exactly('first', 'second', 'broken error', 'broken too error', 'cors error', 'later')
      expect(requests).to contain_exactly('/c.png', '/gone.png', '/gone.png')
      expect(s.evaluate_script("performance.getEntriesByType('resource').map((e) => e.name.split('/').pop())")).to contain_exactly('c.png', 'gone.png', 'gone.png')
      # (…a broken one's asked for again by a later image)
      s.execute_script("window.log = []; const i = new Image(); i.onerror = () => log.push('anew'); i.src = '/gone.png'")
      poll_page(s, 'log.length > 0')
      expect(requests.count('/gone.png')).to eq(3)
    end

    it 'goes on with a request for the image that joined it, where the one that made it asks no more' do
      requests = []
      s = coming_session(small, requests)
      s.execute_script(<<~'JS')
        const [a, b] = [new Image(), new Image()];
        for (const [name, i] of Object.entries({ a, b })) { i.onload = () => log.push(name); i.onerror = () => log.push(name + ' error'); i.src = '/c.png'; }
        setTimeout(() => { a.src = ''; }, 20);
      JS
      poll_page(s, 'log.length >= 2')
      expect([s.evaluate_script('log'), requests.length]).to eq([['a error', 'b'], 1])
    end

    it "holds the page's load for an image that joins a lazy one's request" do
      requests = []
      s = coming_session(small, requests, page: <<~'HTML')
        <img id="lazy" loading="lazy">
        <script>
          onload = () => log.push('page');
          lazy.onload = () => log.push('lazy');
          lazy.src = '/c.png';
          const eager = new Image();
          eager.onload = () => log.push('eager');
          eager.src = '/c.png';
        </script>
      HTML
      poll_page(s, 'log.length >= 3')
      expect([s.evaluate_script('log').last, requests.length]).to eq(['page', 1])
    end

    # …its Resource Timing entry too, given up once its response is here and its task still to run (Chrome 159 and Firefox 162,
    # 2026-12-28).
    it 'files the entry of a request though the image that made it asks no more' do
      requests = []
      s = coming_session(small, requests)
      s.execute_script(<<~JS)
        const [a, b] = [new Image(), new Image()];
        for (const i of [a, b]) i.src = '/c.png';
        b.onload = () => log.push(read(b));
        setTimeout(() => { a.src = ''; }, 75);
      JS
      poll_page(s, 'log.length > 0')
      expect([requests, s.evaluate_script("[log, performance.getEntriesByType('resource').map((e) => e.name.split('/').pop())]")]).to eq(
        [['/c.png'], [['true,1,c.png'], ['c.png']]]
      )
    end

    # `stop()` cancels one a service worker is asked for as one the host fetches: broken, its decodes rejected (Chrome 159 and
    # Firefox 162, 2026-12-28, but for the `error` Chrome alone fires), and asked for again as the same `src` is set.
    it 'gives up the images a service worker is asked for as the document stops loading' do
      requests = []
      s = coming_session(small, requests)
      s.evaluate_async_script(<<~JS)
        const done = arguments[0];
        navigator.serviceWorker.oncontrollerchange = () => done();
        navigator.serviceWorker.register('/sw.js');
      JS
      s.execute_script(<<~JS)
        window.images = [new Image(), new Image()];
        for (const i of images) i.src = '/slow.png';
        images[1].decode().catch((e) => log.push(e.name));
        setTimeout(() => {
          stop();
          setTimeout(() => {
            log.push(images.map((i) => i.complete).join());
            images[0].onload = () => log.push(read(images[0]));
            images[0].src = '/slow.png';
          }, 50);
        }, 20);
      JS
      poll_page(s, 'log.length > 2')
      expect(s.evaluate_script('log')).to eq(['EncodingError', 'true,true', 'true,1,slow.png'])
      # (…each asked of the worker in vain filed as a network error's: both, 2026-12-29)
      statuses = s.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.endsWith('slow.png')).map((e) => e.responseStatus)")
      expect(statuses).to eq([0, 200])
    end

    it 'asks a service worker once for the images of one URL' do
      %w[/c.png /let.png].each do |path|
        requests = []
        s = coming_session(small, requests)
        s.execute_script(<<~JS, path)
          const [path] = arguments;
          navigator.serviceWorker.oncontrollerchange = () => {
            const [a, b, c] = [new Image(), new Image(), new Image()];
            const landed = () => { if (log.push('load') === 2) fetch('/asked').then((r) => r.text()).then((asked) => { window.asked = asked; }); };
            for (const i of [a, b, c]) { i.onload = landed; i.src = path; }
            Promise.resolve().then(() => { a.src = ''; });
          };
          navigator.serviceWorker.register('/sw.js');
        JS
        poll_page(s, 'window.asked')
        expect([path, s.evaluate_script('asked'), requests.length]).to eq([path, '1', 1])
      end
    end

    it 'loads an image taken into another document from there, whatever becomes of its frame' do
      requests = []
      s = coming_session(small, requests, page: '<iframe id="f"></iframe>')
      s.execute_script(<<~'JS')
        const i = f.contentDocument.createElement('img');
        i.onload = () => log.push(read(i));
        i.src = '/c.png';
        setTimeout(() => { document.body.append(i); f.remove(); }, 20);
      JS
      poll_page(s, 'log.length > 0')
      expect([s.evaluate_script('log'), requests.length]).to eq([['true,1,c.png'], 2])
    end
  end

  # An image put off has no `currentSrc`, and one its document has loaded since is there as it is no longer lazy, with no
  # request (Chrome 159 and Firefox 162, 2026-12-28).
  it 'has a lazy image put off show no source, and take one loaded since' do
    requests = []
    s = image_session(png, small, requests)
    s.execute_script(<<~'JS')
      window.log = [];
      window.read = (i) => [i.complete, i.naturalWidth, i.currentSrc.split('/').pop()].join();
      document.body.innerHTML = '<div style="height: 9000px"></div><img id="i" loading="lazy" src="/b.png">';
      window.other = new Image();
    JS
    poll_page(s, 'true')
    expect(s.evaluate_script('[read(i), requestAnimationFrame.length]')).to eq(['false,0,', 1])
    s.execute_script("other.onload = () => { i.onload = () => log.push('load'); i.loading = 'eager'; log.push(read(i)); }; other.src = '/b.png'")
    poll_page(s, 'log.length >= 2')
    expect([s.evaluate_script('log'), requests]).to eq([['true,1,b.png', 'load'], ['/b.png']])
  end

  # `complete` as an image is made: one in a `<picture>` or with a `srcset`, whose selected source is its own `src`, and its
  # document has it; and one that never asked, in a document with no browsing context (Chrome 159 and Firefox 162, 2026-12-28).
  # Of a source of the `<picture>`'s or the `srcset`'s own the two part — complete in Chrome — and HTML awaits a microtask.
  it 'is complete at once with an image its document has, and where it loads nothing' do
    s = image_session(png, small)
    s.execute_script("window.log = []; const i = new Image(); i.onload = () => log.push('load'); i.src = '/b.png'")
    poll_until { s.evaluate_script('log.length') == 1 }
    expect(s.evaluate_script(<<~'JS')).to eq(['true 1', 'true 1', 'true 1', 'false 0', 'false 0'])
      ['<img src="/b.png">', '<picture><source media="(max-width: 1px)" srcset="/a.png"><img src="/b.png"></picture>', '<img src="/b.png" srcset="/b.png 1x">',
       '<picture><source srcset="/b.png"><img src="/a.png"></picture>', '<img srcset="/b.png 1x">'].map((html) => {
        const div = document.createElement('div');
        div.innerHTML = html;
        const img = div.querySelector('img');
        return img.complete + ' ' + img.naturalWidth;
      })
    JS
    expect(s.evaluate_script(<<~'JS')).to eq([true, true, true])
      (() => {
        const template = document.createElement('template');
        template.innerHTML = '<img src="/a.png">';
        const inert = document.implementation.createHTMLDocument('').createElement('img');
        inert.src = '/a.png';
        return [template.content.firstChild, new DOMParser().parseFromString('<img srcset="/a.png 1x">', 'text/html').images[0], inert].map((i) => i.complete);
      })()
    JS
  end

  # An image whose request is refused with nothing asked of the network — by a policy, or as its URL has no scheme an image is
  # fetched by, or no image in it — is broken by the end of the task that set it, ahead of its `error` (Chrome 159 and Firefox
  # 162, 2026-12-28). One the network is asked for is not.
  it 'is complete, and broken, as soon as its request is refused' do
    s = image_session(png, small)
    s.execute_script("document.head.append(Object.assign(document.createElement('meta'), {httpEquiv: 'Content-Security-Policy', content: 'img-src data: blob: foo: http://127.0.0.1:1'}))")
    ['/a.png', 'data:image/png,zzz', 'foo:x', 'blob:gone'].each do |src|
      got = s.evaluate_async_script(<<~JS, src)
        const [src, done] = arguments, i = new Image(), log = [];
        const read = (at) => log.push(`${at} ${i.complete} ${i.naturalWidth}`);
        i.onerror = () => { log.push('error'); done(log); };
        i.src = src;
        read('sync');
        queueMicrotask(() => read('microtask'));
      JS
      expect([src, got]).to eq([src, ['sync false 0', 'microtask true 0', 'error']])
    end
    expect(s.evaluate_async_script(<<~JS)).to be(false)
      const i = new Image();
      i.src = 'http://127.0.0.1:1/x.png';
      queueMicrotask(() => arguments[0](i.complete));
    JS
  end
end
