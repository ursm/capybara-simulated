require 'capybara/simulated'
require_relative 'support/session_teardown'

# Content Security Policy (CSP Level 3): a document's policies — a header's, a report-only header's, a
# `<meta http-equiv>`'s from its insertion — govern the scripts it runs, the handlers it compiles, the strings it
# compiles and the `javascript:` URLs it navigates to, and every violation is a `securitypolicyviolation` event.
RSpec.describe 'Content Security Policy' do
  # A page served with the headers `headers`, its scripts under `/js/<name>.js` each logging its name — one under
  # `/js/import/<name>.js` importing `/js/<name>.js` first — and the document at `/frame` an empty one under
  # `frame_headers`; `log` is what the page logged by the time its timers ran, its violations as
  # `violation:<blockedURI>:<directive>:<disposition>`.
  def page_log(body, headers = {}, frame_headers = {})
    app = lambda {|env|
      path = env['PATH_INFO']
      name = File.basename(path, '.js')
      next [200, {'content-type' => 'text/javascript'}, ["import '/js/#{name}.js'; log.push('importer');"]] if path.start_with?('/js/import/')
      next [200, {'content-type' => 'text/javascript'}, ["log.push('#{name}');"]] if path.start_with?('/js/')
      next [200, {'content-type' => 'text/html'}.merge(frame_headers), ['<!doctype html><meta charset="utf-8">']] if path == '/frame'

      html = <<~HTML
        <!doctype html><meta charset="utf-8">
        <script nonce="n0">
          window.log = [];
          document.addEventListener('securitypolicyviolation', (e) => log.push(['violation', e.blockedURI, e.effectiveDirective, e.disposition].join(':')));
        </script>
        #{body}
      HTML
      [200, {'content-type' => 'text/html'}.merge(headers), [html]]
    }
    session = simulated_session(app)
    session.visit '/'
    session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 50)')
  end

  it "blocks an external script its script-src doesn't match, reporting it" do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0' http://www.example.com/js/ok.js")
      <script src="/js/ok.js"></script>
      <script src="/js/bad.js"></script>
    HTML
    expect(log).to eq(['ok', 'violation:http://www.example.com/js/bad.js:script-src-elem:enforce'])
  end

  it 'blocks a module script by its URL too' do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
      <script type="module" src="/js/mod.js"></script>
      <script type="module" nonce="n0" src="/js/nonced.js"></script>
    HTML
    expect(log).to eq(['violation:http://www.example.com/js/mod.js:script-src-elem:enforce', 'nonced'])
  end

  it 'runs an inline script only with its nonce, its violation at the element' do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
      <script>log.push('no nonce');</script>
      <script nonce="n0">log.push('nonced'); document.addEventListener('securitypolicyviolation', (e) => log.push(e.target.id + ':' + e.lineNumber), true);</script>
      <script id="second">log.push('no nonce either');</script>
    HTML
    # (…each violation's event a task of its own, which the parse runs ahead of: CSP §5.5)
    expect(log).to eq(['nonced', ':6', 'violation:inline:script-src-elem:enforce', 'second:8', 'violation:inline:script-src-elem:enforce'])
  end

  it 'reports a report-only policy without blocking' do
    log = page_log('<script>log.push("ran");</script>', 'content-security-policy-report-only' => "script-src 'nonce-n0'")
    expect(log).to eq(['ran', 'violation:inline:script-src-elem:report'])
  end

  it "reports a report-only policy's module script once" do
    log = page_log('<script type="module" src="/js/mod.js"></script>', 'content-security-policy-report-only' => "script-src 'nonce-n0'")
    expect(log).to eq(['violation:http://www.example.com/js/mod.js:script-src-elem:report', 'mod'])
  end

  it 'refuses eval and a string timer without unsafe-eval, but not the test script' do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
      <script nonce="n0">
        try { eval('log.push("eval ran")'); } catch (e) { log.push(e.name); }
        try { new Function('return 1'); } catch (e) { log.push(e.name); }
        log.push('timer id ' + setTimeout('log.push("timer ran")', 0));
      </script>
    HTML
    expect(log).to eq([
      'EvalError',
      'EvalError',
      'timer id 0',
      'violation:eval:script-src:enforce',
      'violation:eval:script-src:enforce',
      'violation:eval:script-src:enforce'
    ])
  end

  it "lets the test's own scripts compile under a page's policy, but not what they compile" do
    app = ->(_env) { [200, {'content-type' => 'text/html', 'content-security-policy' => "script-src 'none'"}, ['<p onclick="1">x</p>']] }
    session = simulated_session(app)
    session.visit '/'
    2.times { expect(session.evaluate_script('1 + 1')).to eq(2) }
    expect(session.evaluate_async_script('arguments[0](3)')).to eq(3)
    expect(session.evaluate_script("(() => { try { return eval('1'); } catch (e) { return e.name; } })()")).to eq('EvalError')
  end

  it "checks a module graph's imports by their URLs" do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'unsafe-inline' http://www.example.com/js/import/")
      <script type="module" src="/js/import/child.js"></script>
    HTML
    expect(log).to eq(['violation:http://www.example.com/js/child.js:script-src-elem:enforce'])
  end

  it "checks an element against its node document's policy, not the calling script's" do
    log = page_log(<<~HTML, {}, 'content-security-policy' => "script-src 'none'")
      <iframe src="/frame"></iframe>
      <script>
        onload = () => {
          const doc = frames[0].document;
          doc.addEventListener('securitypolicyviolation', (e) => log.push('frame violation:' + e.effectiveDirective));
          const s = doc.createElement('script');
          s.textContent = 'parent.log.push("ran in the frame")';
          doc.body.append(s);
          const here = document.createElement('script');
          here.textContent = 'log.push("ran here")';
          document.body.append(here);
        };
      </script>
    HTML
    expect(log).to eq(['ran here', 'frame violation:script-src-elem'])
  end

  it "sets an event handler of a frame's element by the frame's policy" do
    log = page_log(<<~HTML, {'content-security-policy' => "script-src 'nonce-n0'"}, {})
      <iframe src="/frame"></iframe>
      <script nonce="n0">
        onload = () => {
          const doc = frames[0].document;
          const b = doc.createElement('button');
          b.setAttribute('onclick', 'parent.log.push("frame handler")');
          doc.body.append(b);
          b.click();
          const here = document.createElement('button');
          here.setAttribute('onclick', 'log.push("handler here")');
          here.click();
        };
      </script>
    HTML
    expect(log).to eq(['frame handler', 'violation:inline:script-src-attr:enforce'])
  end

  it "adds no policy of a document with no browsing context's meta" do
    log = page_log(<<~HTML)
      <script>
        const doc = document.implementation.createHTMLDocument();
        doc.head.innerHTML = `<meta http-equiv="content-security-policy" content="script-src 'none'">`;
        const s = document.createElement('script');
        s.textContent = 'log.push("still runs")';
        document.head.append(s);
      </script>
    HTML
    expect(log).to eq(['still runs'])
  end

  it 'takes each line of a multi-line header for a policy of its own' do
    policies = ["img-src 'none'", "script-src 'nonce-n0'"]
    log = page_log('<script>log.push("inline");</script>', 'content-security-policy' => policies.join("\n"))
    expect(log).to eq(['violation:inline:script-src-elem:enforce'])
  end

  it 'compiles no event handler content attribute its policy blocks' do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
      <button onclick="log.push('handler ran')">b</button>
      <script nonce="n0">document.querySelector('button').click(); log.push('handler ' + document.querySelector('button').onclick);</script>
    HTML
    expect(log).to eq(['handler null', 'violation:inline:script-src-attr:enforce'])
  end

  it 'enforces a meta policy from its insertion on, without its header-only directives' do
    log = page_log(<<~HTML)
      <script>log.push('before');</script>
      <meta http-equiv="content-security-policy" content="script-src 'nonce-n0'; sandbox">
      <script>log.push('after');</script>
      <script nonce="n0">log.push('sandboxed ' + (self.origin === 'null'));</script>
    HTML
    expect(log).to eq(['before', 'sandboxed false', 'violation:inline:script-src-elem:enforce'])
  end

  it "hides a nonce only under a header's policy" do
    probe = '<script nonce="n0">log.push("nonce attr " + JSON.stringify(document.currentScript.getAttribute("nonce")));</script>'
    meta  = %(<meta http-equiv="content-security-policy" content="script-src 'nonce-n0'">)
    expect(page_log(probe, 'content-security-policy' => "script-src 'nonce-n0'")).to eq(['nonce attr ""'])
    expect(page_log(meta + probe)).to eq(['nonce attr "n0"'])
  end

  it "navigates to no javascript: URL its policy's script-src-elem blocks" do
    log = page_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
      <a href="javascript:log.push('link ran')">a</a>
      <iframe src="javascript:parent.log.push('frame ran')"></iframe>
      <script nonce="n0">document.querySelector('a').click();</script>
    HTML
    expect(log.sort).to eq(['violation:inline:script-src-elem:enforce'] * 2)
  end
end
