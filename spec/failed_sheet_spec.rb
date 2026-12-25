# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A style sheet whose fetch fails is an empty one — a status not ok, a type not text/css outside quirks mode, a network
# error, an abort — a `<link>`'s `.sheet`, its `error` fired, an `<?xml-stylesheet?>`'s, an `@import`'s `styleSheet`, in the
# style sheet list and the page's to add rules to where it is of its origin: Chrome 159 and Firefox 162, where HTML's
# "process the linked resource" creates a CSS style sheet only of a success. It is fetched no more until its owner obtains
# another.
RSpec.describe 'a style sheet whose fetch fails' do
  let(:hits) { Hash.new(0) }
  let(:session) do
    hits = self.hits
    simulated_session(lambda {|env|
      hits[env['PATH_INFO']] += 1
      case env['PATH_INFO']
      when '/plain.css' then [200, {'content-type' => 'text/plain'}, ['p { color: red }']]
      when '/slow.css' then sleep(0.3) && [200, {'content-type' => 'text/css'}, ['p { color: blue }']]
      when '/ok.css' then [200, {'content-type' => 'text/css'}, ['p { color: green }']]
      when '/x.xhtml'
        body = '<?xml version="1.0"?><?xml-stylesheet href="/404.css"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>x</p></body></html>'
        [200, {'content-type' => 'application/xhtml+xml'}, [body]]
      when '/' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>x</p>']]
      else [404, {'content-type' => 'text/css'}, ['']]
      end
    })
  end

  it "is empty for a link of a type not text/css, whose error fires, and an @import's" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      const l = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/plain.css'});
      l.onload = l.onerror = (e) => events.push(e.type);
      document.head.append(l);
      const s = document.head.appendChild(document.createElement('style'));
      s.textContent = '@import url(/plain.css); @import url(/ok.css);';
      window.imports = () => [...s.sheet.cssRules].map((r) => (r.styleSheet ? r.styleSheet.cssRules.length : null));
    JS
    expect(session.evaluate_script('events')).to eq(['error'])
    expect(session.evaluate_script('[document.querySelector("link").sheet.cssRules.length, document.styleSheets.length]')).to eq([0, 2])
    expect(session.evaluate_script('imports()')).to eq([0, 1])
    session.execute_script(<<~JS)
      document.querySelector('link').sheet.insertRule('p { margin-top: 7px }');
      document.querySelector('style').sheet.cssRules[0].styleSheet.insertRule('p { margin-bottom: 9px }');
    JS
    expect(session.evaluate_script('[getComputedStyle(document.querySelector("p")).margin, document.querySelector("link").sheet.href]'))
      .to eq(['7px 0px 9px', 'http://www.example.com/plain.css'])
  end

  # (…and that of an `@import` whose URL does not parse, its media kept, its rules unreadable in Chrome, none in Firefox;
  # an empty URL's too, CSS Values' "invalid resource", which has none in Chrome; its `href` Firefox's, where Chrome has
  # the URL as written)
  it "is an @import's whose URL does not parse" do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const s = document.head.appendChild(document.createElement('style'));
        s.textContent = '@import url(http://[bad/) print; @import "";';
        return [...s.sheet.cssRules].map((r) => r.styleSheet && [r.styleSheet.media.mediaText, r.styleSheet.ownerRule === r, r.cssText, r.styleSheet.href]);
      })()
    JS
    expect(got).to eq([['print', true, '@import url("http://[bad/") print;', 'about:invalid'], ['', true, '@import url("");', 'about:invalid']])
    expect(hits.keys).to eq(['/'])
  end

  # (…the rules of a network error's no page's to read: no response of its origin made it. Chrome and Firefox part over
  # the rest: an `href` of no URL or of an unknown scheme and one the policy refuses are a sheet in Chrome alone, one its
  # integrity metadata refuses in Firefox alone — none, as the text has it)
  it 'hides the rules of one no response made, and is none where the browsers part' do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const links = [['/404.css'], ['data:text/plain,p{}'], ['blob:none'], ['http://a b/'], ['x:y'], ['/ok.css', 'sha256-AAAA'], ['/404.css', 'sha256-AAAA'], ['']];
      Promise.all(links.map(([href, integrity = '']) => new Promise((resolve) => {
        const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', integrity});
        link.setAttribute('href', href);
        link.onload = link.onerror = () => resolve(link);
        if (href === '' || href === 'http://a b/') setTimeout(resolve, 0, link);
        document.head.append(link);
      }))).then((made) => done(made.map(({sheet}) => { try { return sheet && sheet.cssRules.length; } catch (e) { return e.name; } })));
    JS
    expect(got).to eq([0, 0, 'SecurityError', nil, nil, nil, 0, nil])
  end

  it 'is one of a fetch an abort cancelled' do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const link = document.head.appendChild(Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/slow.css'}));
      const style = document.head.appendChild(document.createElement('style'));
      style.textContent = '@import url(/slow.css);';
      const sheets = () => [link.sheet, style.sheet.cssRules[0].styleSheet].map((sheet) => sheet && sheet.href);
      const before = sheets();
      window.stop();
      setTimeout(() => done([before, sheets()]), 50);
    JS
    expect(got).to eq([[nil, nil], ['http://www.example.com/slow.css'] * 2])
  end

  it 'fetches a failed <?xml-stylesheet?> once however often it is read' do
    session.visit '/x.xhtml'
    5.times do |i|
      session.execute_script("document.body.append(document.createElement('p')); window.r#{i} = [document.firstChild.sheet.cssRules.length, document.styleSheets.length]")
      session.evaluate_script('getComputedStyle(document.body.lastChild).color')
    end
    expect(session.evaluate_script('[r0, r4]')).to eq([[0, 1], [0, 1]])
    expect(hits['/404.css']).to eq(1)
  end
end
