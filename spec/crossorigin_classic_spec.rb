# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# A classic script's or a style sheet's `crossorigin` makes its fetch a CORS request (HTML "potentially CORS-enabled
# request"): a response of another origin that does not allow it no script or sheet — its element's `error` — where one
# without the attribute, a no-cors request, loads whatever it says — a link whose `crossorigin` changes fetched again, and
# a shadow tree's link of the one mode answered by none of the other's — and a sheet origin-clean only where its response
# is CORS-same-origin (CSSOM): its rules another origin's no-cors one hides, a SecurityError — and a classic script's
# errors muted where its response is not (HTML): "Script error.", with no location and no error.
# (…the other origin served in-process)
RSpec.describe 'a crossorigin classic script or style sheet', :https, :every_host_local do
  include PollUntil

  let(:modes) { {} }
  let(:fetched) { Hash.new(0) }
  let(:session) do
    simulated_session(lambda {|env|
      modes[env['PATH_INFO']] = env['HTTP_SEC_FETCH_MODE']
      fetched["#{env['SERVER_NAME']}#{env['PATH_INFO']}"] += 1
      allow = env['QUERY_STRING'] == 'allow' ? {'access-control-allow-origin' => '*'} : {}
      case env['PATH_INFO']
      when '/s.js' then [200, {'content-type' => 'text/javascript'}.merge(allow), ['']]
      # (…by the small script's `(0, eval)`, whose SyntaxError is located by compiling it again, under its own URL)
      when '/bad.js' then [200, {'content-type' => 'text/javascript'}, ["x = 1;\n  var = ;"]]
      when '/u.js'
        body = <<~JS
          window.thrower = () => { throw new Error('thrower') };
          setTimeout(() => { throw 'string' });
          addEventListener('ping', () => { throw {secret: 42} });
          addEventListener('ping', {handleEvent() { throw 'object listener' }});
          setTimeout(function () { throw 'bound' }.bind(null));
          setTimeout(new Proxy(() => { throw 'proxied' }, {}));
          setTimeout(() => eval('null.secret'));
          Promise.reject(new Error('rejected'));
        JS
        [200, {'content-type' => 'text/javascript'}, [body]]
      when '/i.js' then [200, {'content-type' => 'text/javascript'}, ["setTimeout(() => { throw new Error('later') }); throw new Error('now')"]]
      when '/w.js'
        body = <<~JS
          self.onerror = (message) => { postMessage(['onerror', message]); return true; };
          for (const url of ['https://other.example.com/i.js', '/i.js']) {
            try { importScripts(url); } catch (e) { postMessage([url.split('/').pop(), e.name, e.message.includes('now')]); }
          }
        JS
        [200, {'content-type' => 'text/javascript'}, [body]]
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><script src="https://other.example.com/u.js"></script>']]
      when '/t.js' then [200, {'content-type' => 'text/javascript'}.merge(allow), ["window.later = () => { throw new Error('later') }; throw new Error('now')"]]
      when '/c.css' then [200, {'content-type' => 'text/css'}.merge(allow), ['p{color:rgb(1,2,3)}']]
      when '/away.css' then [302, {'location' => 'https://other.example.com/c.css'}, []]
      when '/missing.css' then [404, {'content-type' => 'text/css'}, ['']]
      when '/x.xhtml'
        pi = ->(href) { %(<?xml-stylesheet href="#{href}"?>) }
        [200, {'content-type' => 'application/xhtml+xml'}, [%(<?xml version="1.0"?>#{pi.('https://other.example.com/c.css')}#{pi.('/c.css')}<html xmlns="http://www.w3.org/1999/xhtml"/>)]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']]
      end
    })
  end

  it 'is fetched as a CORS request only where it says so' do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      const o = 'https://other.example.com';
      for (const [tag, attr, url, cors] of [['script', 'src', `${o}/s.js`, ''], ['script', 'src', `${o}/s.js?allow`, 'anonymous'],
                                             ['script', 'src', `${o}/s.js?deny`, 'anonymous'], ['link', 'href', `${o}/c.css?deny`, 'anonymous'],
                                             ['link', 'href', `${o}/c.css?allow`, 'anonymous']]) {
        const el = document.createElement(tag);
        if (tag === 'link') el.rel = 'stylesheet';
        if (cors) el.crossOrigin = cors;
        el.onload = () => events.push(`load ${url.split('/').pop()}`);
        el.onerror = () => events.push(`error ${url.split('/').pop()}`);
        el[attr] = url;
        document.head.append(el);
      }
    JS
    expect(poll_until { session.evaluate_script('events.length') == 5 && session.evaluate_script('events.sort()') }).to eq(
      ['error c.css?deny', 'error s.js?deny', 'load c.css?allow', 'load s.js', 'load s.js?allow']
    )
  end

  it "hides a no-cors sheet of another origin's rules" do
    session.visit '/'
    session.execute_script(<<~JS)
      for (const [id, href, cors] of [['plain', 'https://other.example.com/c.css', false], ['cors', 'https://other.example.com/c.css?allow', true],
                                       ['data', 'data:text/css,p{}', false], ['missing', '/missing.css', false]]) {
        const l = Object.assign(document.createElement('link'), {id, rel: 'stylesheet', href});
        if (cors) l.crossOrigin = 'anonymous';
        document.head.append(l);
      }
      // (…an `@import`ed one by its own response, whatever imports it)
      const style = document.head.appendChild(document.createElement('style'));
      style.textContent = '@import url(https://other.example.com/c.css); @import url(/c.css);';
      window.imported = (i) => style.sheet.cssRules[i].styleSheet;
    JS
    read = lambda {|sheet|
      session.evaluate_script("(() => { const s = #{sheet}; if (s === null) return 'null'; try { return String(s.cssRules.length); } catch (e) { return e.name; } })()")
    }
    links = %w[plain cors data missing].map { read.("document.getElementById('#{_1}').sheet") }
    # (…and a missing one empty: failed_sheet_spec.rb)
    expect(links).to eq(%w[SecurityError 1 1 0])
    expect([read.('imported(0)'), read.('imported(1)')]).to eq(%w[SecurityError 1])
  end

  # …and so does one a same-origin URL redirected to it: its response is another origin's, which no-cors loads and
  # applies (Chrome, Firefox) — once, where an error for it once fetched it again some 60 times in 100 ms.
  it "applies, and hides the rules of, another origin's sheet a same-origin URL redirected to" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.body.append(Object.assign(document.createElement('p'), {id: 'p'}));
      const l = Object.assign(document.createElement('link'), {id: 'l', rel: 'stylesheet', href: '/away.css'});
      l.onload = l.onerror = (e) => { window.ev = e.type; };
      document.head.append(l);
    JS
    expect(poll_until { session.evaluate_script('window.ev') }).to eq('load')
    session.evaluate_async_script('setTimeout(arguments[0], 100)')
    expect(session.evaluate_script(<<~JS)).to eq(['rgb(1, 2, 3)', 'SecurityError'])
      (() => {
        const rules = (() => { try { return document.getElementById('l').sheet.cssRules.length; } catch (e) { return e.name; } })();
        return [getComputedStyle(document.getElementById('p')).color, rules];
      })()
    JS
    expect(fetched.slice('www.example.com/away.css', 'other.example.com/c.css').values).to eq([1, 1])
  end

  it "mutes the errors of another origin's no-cors script" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.reports = [];
      window.onerror = (message, filename, lineno, colno, error) => { reports.push([message, filename, lineno, colno, error === null]); };
      for (const [src, cors] of [['https://other.example.com/t.js', false], ['https://other.example.com/t.js?allow', true], ['/t.js', false]]) {
        const s = Object.assign(document.createElement('script'), {src});
        if (cors) s.crossOrigin = 'anonymous';
        s.onload = () => setTimeout(later);
        document.head.append(s);
      }
      // (…one that does not compile as well)
      for (const src of ['https://other.example.com/bad.js', '/bad.js']) document.head.append(Object.assign(document.createElement('script'), {src}));
    JS
    expect(poll_until { session.evaluate_script('reports.length') == 8 }).to be(true)
    muted = ['Script error.', '', 0, 0, true]
    reports = session.evaluate_script('reports').map {|r| r[0] == 'Script error.' ? r : [r[0], r[1].sub(/\A.*\//, ''), r[4]] }
    expect(reports.tally).to eq(
      muted                                                           => 3,
      ['Uncaught Error: now', 't.js?allow', false]                    => 1,
      ['Uncaught Error: later', 't.js?allow', false]                  => 1,
      ['Uncaught Error: now', 't.js', false]                          => 1,
      ['Uncaught Error: later', 't.js', false]                        => 1,
      ["Uncaught SyntaxError: Unexpected token '='", 'bad.js', false] => 1
    )
  end

  # (…by where V8 says it was thrown, which a page's `Error.prepareStackTrace` does not rewrite; for a value thrown with
  # no location or an evaluation's, by the callback that threw it — a bound one's, a proxy's, an object listener's;
  # across realms; and a rejection it made reported nowhere)
  it 'mutes them however they leave it' do
    session.visit '/'
    session.execute_script(<<~JS)
      window.reports = [];
      Error.prepareStackTrace = (e) => `${e}\n    at ${location.origin}/page.js:1:1`;
      window.onerror = (message, filename, lineno, colno, error) => { reports.push([message, filename, lineno, colno, error === null]); };
      window.onunhandledrejection = (event) => reports.push(['rejection', String(event.reason)]);
      document.head.append(Object.assign(document.createElement('script'), {src: 'https://other.example.com/u.js', onload: () => setTimeout(() => thrower())}));
      document.body.append(Object.assign(document.createElement('iframe'), {src: '/frame'}));
    JS
    expect(poll_until { session.evaluate_script('typeof frames[0]?.thrower') == 'function' }).to be(true)
    session.execute_script("dispatchEvent(new Event('ping')); setTimeout(() => frames[0].thrower())")
    expect(poll_until { session.evaluate_script('reports.length') == 8 && session.evaluate_script('reports') }).to eq([['Script error.', '', 0, 0, true]] * 8)
  end

  # (…a worker's import as well: what it throws as it runs rethrown as a NetworkError, and its callbacks' reported muted)
  it "mutes the errors of another origin's no-cors import into a worker" do
    session.visit '/'
    session.execute_script("window.got = []; new Worker('/w.js').onmessage = (e) => got.push(e.data)")
    expect(poll_until { session.evaluate_script('got.length') == 4 && session.evaluate_script('got') }).to contain_exactly(
      ['i.js', 'NetworkError', false], ['i.js', 'Error', true], ['onerror', 'Script error.'], ['onerror', 'Uncaught Error: later']
    )
  end

  it "hides an `<?xml-stylesheet?>` sheet of another origin's rules" do
    session.visit '/x.xhtml'
    sheets = session.evaluate_script(<<~JS)
      [...document.childNodes].filter((n) => n.nodeType === Node.PROCESSING_INSTRUCTION_NODE).map((pi) => {
        try { return String(pi.sheet.cssRules.length); } catch (e) { return e.name; }
      })
    JS
    expect(sheets).to eq(%w[SecurityError 1])
  end

  it 'fetches a link again as its crossorigin changes, and keys a shadow tree link by its mode' do
    session.visit '/'
    session.execute_script(<<~JS)
      window.events = [];
      window.l = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: 'https://other.example.com/c.css?deny'});
      l.onload = () => events.push('load');
      l.onerror = () => events.push('error');
      document.head.append(l);
      document.body.innerHTML = '<p id=p>x</p>';
      for (const cors of [null, '']) {
        const host = document.body.appendChild(document.createElement('div'));
        const root = host.attachShadow({mode: 'open'});
        root.innerHTML = `<link rel=stylesheet ${cors == null ? '' : 'crossorigin'} href="https://other.example.com/c.css?shadow"><p>y</p>`;
      }
    JS
    expect(poll_until { session.evaluate_script('events.length') == 1 && session.evaluate_script('events') }).to eq(['load'])
    session.execute_script("l.setAttribute('crossorigin', '')")
    expect(poll_until { session.evaluate_script('events.length') == 2 && session.evaluate_script('events') }).to eq(%w[load error])
    expect(session.evaluate_script('getComputedStyle(p).color')).to eq('rgb(0, 0, 0)')
    colors = session.evaluate_script("[...document.querySelectorAll('div')].map((d) => getComputedStyle(d.shadowRoot.querySelector('p')).color)")
    expect(colors).to eq(['rgb(1, 2, 3)', 'rgb(0, 0, 0)'])
  end
end
