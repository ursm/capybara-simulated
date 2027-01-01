require 'capybara/simulated'
require 'cgi'
require 'digest'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# Content Security Policy (CSP Level 3): a document's policies — a header's, a report-only header's, a
# `<meta http-equiv>`'s from its insertion — govern the scripts it runs, the handlers it compiles, the strings it
# compiles, the `javascript:` URLs it navigates to, the styles it applies, the requests it makes, its frames, workers,
# forms and base URL, and which documents may frame it; and every violation is a `securitypolicyviolation` event.
RSpec.describe 'Content Security Policy' do
  # A page served with the headers `headers`, its scripts under `/js/<name>.js` each logging its name — one under
  # `/js/import/<name>.js` importing `/js/<name>.js` first — its style sheet at `/css/<name>.css` giving `.<name>` the
  # width 7px, one at `/css/import/<name>.css` importing that first and giving it the height 7px, and the document at
  # `/frame` an empty one under `frame_headers`; `log` is what the page logged by the time its timers ran, its violations as
  # `violation:<blockedURI>:<directive>:<disposition>`.
  def page_log(body, headers = {}, frame_headers = {})
    app = lambda {|env|
      path = env['PATH_INFO']
      name = File.basename(path, '.*')
      next [200, {'content-type' => 'text/javascript'}, ["import '/js/#{name}.js'; log.push('importer');"]] if path.start_with?('/js/import/')
      next [200, {'content-type' => 'text/javascript'}, ["log.push('#{name}');"]] if path.start_with?('/js/')
      next [200, {'content-type' => 'text/css'}, ["@import '/css/#{name}.css'; .#{name} { height: 7px }"]] if path.start_with?('/css/import/')
      next [200, {'content-type' => 'text/css'}, [".#{name} { width: 7px }"]] if path.start_with?('/css/')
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

  # (…as Chrome 159 lets the realm compile while the script runs, microtasks included; Firefox 162 lets the script's own
  # code compile whenever it runs, its timers' and its `fetch()`'s callbacks too, but no page function it calls)
  it "governs no string the test's own scripts compile as they run, and all others" do
    app = lambda {|_env|
      [200, {'content-type' => 'text/html', 'content-security-policy' => "script-src 'nonce-n0'"}, [<<~HTML]]
        <!doctype html><meta charset="utf-8"><button onclick="1">x</button>
        <script nonce="n0">
          window.log = [];
          document.addEventListener('securitypolicyviolation', (e) => log.push(e.effectiveDirective));
          function compile(name) { try { eval('1'); window[name] = new Function('return 2')(); } catch (e) { window[name] = e.name; } }
          document.querySelector('button').addEventListener('click', () => compile('clicked'));
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    session.execute_script('log.length = 0')
    2.times { expect(session.evaluate_script("eval('1') + new Function('return 1')() + window.eval('1')")).to eq(3) }
    expect(session.evaluate_script("(compile('called'), called)")).to eq(2)
    expect(session.evaluate_async_script("arguments[0](eval('3'))")).to eq(3)
    session.execute_script("Promise.resolve().then(() => compile('microtask'))")
    expect(session.evaluate_script('microtask')).to eq(2)
    expect(session.evaluate_script('log')).to eq([])

    session.execute_script("setTimeout(() => compile('timer')); setTimeout('window.string = 1')")
    expect { session.execute_script("setTimeout(() => compile('thrown')); throw new Error('x')") }.to raise_error(StandardError, /x/)
    session.find('button').click
    session.evaluate_async_script('setTimeout(arguments[0], 10)')
    expect(session.evaluate_script('[timer, window.string, thrown, clicked]')).to eq(['EvalError', nil, 'EvalError', 'EvalError'])
    expect(session.evaluate_script('log')).to eq(['script-src'] * 4)
    session.execute_script("const s = document.createElement('script'); s.textContent = 'window.inline = 1'; document.head.append(s)")
    expect(session.evaluate_script('window.inline')).to be_nil
    expect(session.evaluate_script("(() => { try { return String(new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]))); } catch (e) { return e.name; } })()")).to eq('CompileError')
  end

  # (…one the engine's watchdog terminates running no `finally` of its own; one a dialog's listener runs within another)
  it "ends the exemption with the script it was for, terminated or nested" do
    compile = '(() => { try { return eval("1"); } catch (e) { return e.name; } })'
    html    = %(<!doctype html><button>x</button><script nonce="n0">const compile = #{compile}; document.querySelector('button').onclick = () => { window.clicked = compile(); };</script>)
    app     = ->(_env) { [200, {'content-type' => 'text/html', 'content-security-policy' => "script-src 'nonce-n0'"}, [html]] }
    stub_const 'Capybara::Simulated::V8Runtime::CALL_TIMEOUT_MS', 500
    session = simulated_session(app)
    session.visit '/'
    ['while (true) {}', 'Promise.resolve().then(() => { while (true) {} })'].each do |script|
      expect { session.execute_script(script) }.to raise_error(RustyRacer::ScriptTerminatedError)
      session.find('button').click
      expect(session.evaluate_script('window.clicked')).to eq('EvalError'), script
    end

    nested = []
    session.driver.with_playwright_page do |page|
      page.on('dialog', lambda {|dialog|
        nested << session.evaluate_script('compile()')
        dialog.accept
      })
    end
    expect(session.evaluate_script("[compile(), alert('x'), compile()]")).to eq([1, nil, 1])
    expect(nested).to eq([1])
    session.find('button').click
    expect(session.evaluate_script('window.clicked')).to eq('EvalError')
  end

  it "governs another realm's compiling as a test's script calls it" do
    app = ->(env) { [200, {'content-type' => 'text/html', 'content-security-policy' => "script-src 'none'"}, [env['PATH_INFO'] == '/' ? '<iframe src="/frame"></iframe>' : '']] }
    session = simulated_session(app)
    session.visit '/'
    compile = ->(of) { session.evaluate_script("(() => { try { return #{of}.eval('1'); } catch (e) { return e.name; } })()") }
    expect(compile['frames[0]']).to eq('EvalError')
    session.within_frame(session.find('iframe')) { expect([compile['window'], compile['parent']]).to eq([1, 'EvalError']) }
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

  # (…`now` as its `<meta>` is in, `later` once the frames' navigations have made their documents: Chrome 159 and Firefox
  # 162 alike)
  it "refuses eval from a meta policy's insertion on, not in the documents of frames begun before it" do
    log = page_log(<<~HTML)
      <body><script>
        const ran = (win) => { try { return win.eval('1'); } catch (e) { return e.name; } };
        const frame = (set = () => {}) => { const f = document.createElement('iframe'); set(f); document.body.append(f); return f; };
        const made = () => [
          frame(), frame((f) => { f.src = 'about:blank'; }), frame((f) => { f.srcdoc = '<p>'; }),
          frame((f) => { f.src = URL.createObjectURL(new Blob(['<p>'], { type: 'text/html' })); }), frame((f) => { f.src = 'javascript:"<p>"'; })
        ];
        const before = made(), read = frame(), again = () => eval('1');
        read.contentWindow.document;
        again();
        const meta = document.createElement('meta');
        meta.httpEquiv = 'Content-Security-Policy';
        meta.content = "script-src 'unsafe-inline'; img-src 'none'";
        document.head.append(meta);
        read.src = 'javascript:"<p>"';
        const after = made();
        const all = () => [ran(window), (() => { try { return again(); } catch (e) { return e.name; } })(), before.map((f) => ran(f.contentWindow)), after.map((f) => ran(f.contentWindow))].flat().join(' ');
        const now = all();
        setTimeout(() => log.push(now, all(), read.contentDocument.body.innerHTML + ran(read.contentWindow)), 20);
      </script>
    HTML
    held = 'EvalError EvalError 1 1 1 1 1 EvalError EvalError EvalError EvalError EvalError'
    expect(log.grep_v(/\Aviolation:/)).to eq([held, held, '<p></p>1'])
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

  # The styles: Chrome 159's and Firefox 162's logs alike (measured 2026-12-22), but where an example says otherwise.
  describe 'of styles' do
    it "applies a style element with its nonce or its hash, no other's rules" do
      hash = Digest::SHA256.base64digest('#b { width: 5px }')
      log  = page_log(<<~HTML, 'content-security-policy' => "style-src 'nonce-n0' 'sha256-#{hash}'")
        <style nonce="n0">#a { width: 5px }</style>
        <style>#b { width: 5px }</style>
        <style id="refused">#c { width: 5px }</style>
        <p id="a"></p><p id="b"></p><p id="c" class="c"></p>
        <script>
          log.push(...['a', 'b', 'c'].map((id) => getComputedStyle(document.getElementById(id)).width === '5px'));
          log.push(document.getElementById('refused').sheet, document.styleSheets.length);
        </script>
      HTML
      expect(log).to eq([true, true, false, nil, 2, 'violation:inline:style-src-elem:enforce'])
    end

    # (…HTML "update a style block" returns where the block is blocked, saying nothing of an event: Chrome fires `error`,
    # as WPT asks (style-src-error-event-fires.html), Firefox none)
    it 'fires error, not load, at a style element it refuses' do
      log = page_log(<<~HTML, 'content-security-policy' => "style-src 'none'")
        <style onload="log.push('load')" onerror="log.push('error')">p { width: 5px }</style>
      HTML
      expect(log).to contain_exactly('error', 'violation:inline:style-src-elem:enforce')
    end

    it "applies no declarations of a style attribute it refuses, but a script's writes" do
      log = page_log(<<~HTML, 'content-security-policy' => "style-src 'self'")
        <p id="a" style="width: 5px"></p>
        <script>
          const a = document.getElementById('a'), width = (el) => getComputedStyle(el).width;
          log.push(width(a) === '5px', a.getAttribute('style'), a.style.cssText);
          a.style.height = '6px';
          log.push(a.getAttribute('style'));
          a.style.width = '7px';
          const clone = document.body.appendChild(a.cloneNode());
          log.push(width(a), width(clone));
          a.setAttribute('style', a.getAttribute('style'));
          log.push(width(a));
          a.setAttribute('style', 'width: 8px');
          log.push(width(a) === '8px', width(document.body.appendChild(a.cloneNode())) === '8px');
          document.body.insertAdjacentHTML('beforeend', '<p id="b" style="width: 9px"></p>');
          log.push(width(document.getElementById('b')) === '9px');
        </script>
      HTML
      # (…Firefox drops the attribute's text too, which HTML keeps: `getAttribute` '')
      expect(log).to eq([false, 'width: 5px', '', 'height: 6px;', '7px', '7px', '7px', false, false, false] + ['violation:inline:style-src-attr:enforce'] * 3)
    end

    # (…CSSOM has no step to skip it; both engines' answer)
    it 'judges no style attribute set to the text it has, but one refused before' do
      log = page_log(<<~HTML)
        <p id="a" style="color: red"></p><p id="b"></p>
        <script nonce="n0">
          const meta = document.createElement('meta'), color = (el) => getComputedStyle(el).color;
          meta.httpEquiv = 'Content-Security-Policy';
          meta.content = "style-src 'none'";
          document.head.append(meta);
          a.setAttribute('style', 'color: red');
          log.push(color(a));
          for (let i = 0; i < 2; i++) b.setAttribute('style', 'color: red');
          log.push(color(b));
          a.setAttribute('style', 'color:red');
          log.push(color(a));
        </script>
      HTML
      expect(log.first(3)).to eq(['rgb(255, 0, 0)', 'rgb(0, 0, 0)', 'rgb(0, 0, 0)'])
      expect(log.drop(3).uniq).to eq(['violation:inline:style-src-attr:enforce'])
    end

    it "takes a style attribute's hash with unsafe-hashes alone" do
      hash  = "'sha256-#{Digest::SHA256.base64digest('width: 5px')}'"
      probe = %(<p id="a" style="width: 5px"></p><script>log.push(getComputedStyle(document.getElementById('a')).width === '5px')</script>)
      expect(page_log(probe, 'content-security-policy' => "style-src 'unsafe-hashes' #{hash}")).to eq([true])
      expect(page_log(probe, 'content-security-policy' => "style-src #{hash}")).to eq([false, 'violation:inline:style-src-attr:enforce'])
    end

    it "fetches no style sheet its list doesn't match, an import's nonce not its importer's" do
      log = page_log(<<~HTML, 'content-security-policy' => "style-src http://www.example.com/css/a.css 'nonce-n0'")
        <link rel="stylesheet" href="/css/a.css">
        <link rel="stylesheet" href="/css/b.css" onload="log.push('b loaded')" onerror="log.push('b refused')">
        <link rel="stylesheet" href="/css/import/c.css" nonce="n0">
        <p id="a" class="a"></p><p id="b" class="b"></p><p id="c" class="c"></p>
        <script>
          const style = (id) => getComputedStyle(document.getElementById(id));
          log.push(style('a').width, style('b').width === '7px', style('c').width === '7px', style('c').height);
        </script>
      HTML
      expect(log).to contain_exactly(
        'violation:http://www.example.com/css/b.css:style-src-elem:enforce',
        'violation:http://www.example.com/css/c.css:style-src-elem:enforce',
        'b refused', '7px', false, false, '7px'
      )
    end

    it 'governs nothing inserted before a meta policy, and all after it' do
      log = page_log(<<~HTML)
        <head>
        <style>#a { width: 5px }</style>
        <meta http-equiv="content-security-policy" content="style-src 'none'">
        <style>#b { width: 5px }</style>
        </head>
        <p id="a"></p><p id="b"></p><p id="c" style="width: 5px"></p>
        <script>log.push(...['a', 'b', 'c'].map((id) => getComputedStyle(document.getElementById(id)).width === '5px'));</script>
      HTML
      expect(log).to contain_exactly(true, false, false, 'violation:inline:style-src-elem:enforce', 'violation:inline:style-src-attr:enforce')
    end

    it 'imports no CSS module its style-src refuses' do
      log = page_log(<<~HTML, 'content-security-policy' => "style-src 'none'")
        <script>import('/css/a.css', {with: {type: 'css'}}).then(() => log.push('imported'), (e) => log.push(e.name));</script>
      HTML
      expect(log).to contain_exactly('TypeError', 'violation:http://www.example.com/css/a.css:style-src-elem:enforce')
    end
  end

  # A script's nonce and its parser metadata are those of every script it imports, statically or by an `import()` (HTML
  # "descendant script fetch options", CSP §6.7.2.3) — an event handler's `import()` the default options', no nonce and
  # not parser-inserted. Chrome 159 and Firefox 162 alike, measured 2026-12-22, but for a string timer's, which HTML gives
  # the options of the script that set it: Firefox imports it, Chrome refuses it.
  describe "of a module script's imports" do
    dynamic = "import('/js/m.js').catch(() => log.push('refused'))"
    static  = "import '/js/m.js';"
    hash    = ->(text) { "'sha256-#{Digest::SHA256.base64digest(text)}'" }
    insert  = ->(text, type) { %(<script nonce="n0">const s = document.createElement('script'); s.type = '#{type}'; s.textContent = "#{text}"; document.head.append(s);</script>) }
    only    = "script-src 'nonce-n0'"
    {
      'one of a nonce, statically'                              => [only, %(<script nonce="n0" type="module">#{static}</script>), true],
      'one of a nonce'                                          => [only, %(<script nonce="n0">#{dynamic}</script>), true],
      'one of a nonce, from a callback'                         => [only, %(<script nonce="n0">setTimeout(() => { #{dynamic} }, 1)</script>), true],
      'one of a nonce, its element given another'               => [only, %(<script nonce="n0" id="s">s.nonce = 'other'; #{dynamic}</script>), true],
      "a nonce's evaluated string"                              => ["#{only} 'unsafe-eval'", %(<script nonce="n0">eval(`#{dynamic}`)</script>), true],
      "a nonce's function of a string"                          => ["#{only} 'unsafe-eval'", %(<script nonce="n0">new Function(`#{dynamic}`)()</script>), true],
      "a nonce's string put together"                           => ["#{only} 'unsafe-eval'", %(<script nonce="n0">eval('imp' + `#{dynamic.delete_prefix('imp')}`)</script>), true],
      "a nonce's string its frame evaluates"                    => ["#{only} 'unsafe-eval'", %(<iframe srcdoc='<script nonce="n0">parent.eval(`#{dynamic.tr("'", '"')}`)</script>'></iframe>), true],
      "a callback of a nonce's evaluated string"                => ["#{only} 'unsafe-eval'", %(<script nonce="n0">eval(`setTimeout(() => { #{dynamic} }, 1)`)</script>), true],
      "a string timer of a nonce's"                             => ["#{only} 'unsafe-eval'", %(<script nonce="n0">setTimeout("#{dynamic}", 1)</script>), true],
      "a string timer's string timer"                           => ["#{only} 'unsafe-eval'", %(<script nonce="n0">setTimeout("setTimeout(`#{dynamic}`, 1)", 1)</script>), true],
      'one of a hash, statically'                               => ["#{only} #{hash.(static)}", %(<script type="module">#{static}</script>), false],
      'one of a hash'                                           => ["#{only} #{hash.(dynamic)}", "<script>#{dynamic}</script>", false],
      'one of a hash, a nonced one importing before it'         => ["#{only} #{hash.(dynamic)}", %(<script nonce="n0">log.x = () => import('/x')</script><script>#{dynamic}</script>), false],
      "one of a hash under 'strict-dynamic', statically"        => ["#{only} 'strict-dynamic' #{hash.(static)}", %(<script type="module">#{static}</script>), false],
      "one of a hash under 'strict-dynamic'"                    => ["#{only} 'strict-dynamic' #{hash.(dynamic)}", "<script>#{dynamic}</script>", false],
      'one of its URL, statically'                              => ["#{only} http://www.example.com/js/import/", '<script type="module" src="/js/import/m.js"></script>', false],
      "one a script inserted under 'strict-dynamic'"            => ["#{only} 'strict-dynamic'", insert.(dynamic, ''), true],
      "one a script inserted under 'strict-dynamic', statically" => ["#{only} 'strict-dynamic'", insert.(static, 'module'), true],
      'an event handler'                                        => ["#{only} 'unsafe-hashes' #{hash.(dynamic)}", %(<img src="data:," onerror="#{dynamic}">), false],
      "an event handler under 'strict-dynamic'"                 => ["#{only} 'strict-dynamic' 'unsafe-hashes' #{hash.(dynamic)}", %(<img src="data:," onerror="#{dynamic}">), true]
    }.each do |name, (policy, body, imported)|
      it "#{imported ? 'allows' : 'refuses'} what #{name} imports" do
        log = page_log(body, 'content-security-policy' => policy)
        expect(log - ['importer', 'refused']).to eq([imported ? 'm' : 'violation:http://www.example.com/js/m.js:script-src-elem:enforce'])
      end
    end

    # (…each import asked of its own script, whichever has the URL first: Chrome 159 and Firefox 162 alike)
    it 'refuses the import of a hashed script a nonced one makes too, in the same task' do
      handler = "addEventListener('go', () => import('/js/m.js').then(() => log.push('hash imported'), () => log.push('hash refused')))"
      nonced  = "import('/js/m.js').then(() => log.push('nonce imported'), () => log.push('nonce refused'))"
      log     = page_log(
        %(<script>#{handler}</script><script nonce="n0">dispatchEvent(new Event('go')); #{nonced}</script>),
        'content-security-policy' => "#{only} #{hash.(handler)}"
      )
      expect(log).to include('hash refused', 'm', 'nonce imported')
      expect(log).not_to include('hash imported')
    end

    # (…a modulepreload's its link's nonce, and never parser-inserted: HTML "fetch and process the linked resource")
    it "allows a modulepreload by its link's nonce, or 'strict-dynamic'" do
      loads = ->(attributes, policy) {
        page_log(%(<link rel="modulepreload" href="/js/m.js" #{attributes}><script nonce="n0">document.querySelector('link').addEventListener('load', () => log.push('load'))</script>), 'content-security-policy' => policy)
      }
      expect(loads.('nonce="n0"', only)).to eq(['load'])
      expect(loads.('', "#{only} 'strict-dynamic'")).to eq(['load'])
      expect(loads.('', only)).to eq(['violation:http://www.example.com/js/m.js:script-src-elem:enforce'])
    end

    it "asks a CSS module's style-src of the script's nonce, a JSON one's connect-src of its URL alone" do
      import = ->(type, policy) {
        page_log(%(<script nonce="n0">import('/css/a.css', {with: {type: '#{type}'}}).then(() => log.push('imported'), () => log.push('refused'))</script>), 'content-security-policy' => "#{only}; #{policy}")
      }
      expect(import.('css', "style-src 'nonce-n0'")).to eq(['imported'])
      expect(import.('css', "style-src 'nonce-n1'")).to contain_exactly('violation:http://www.example.com/css/a.css:style-src-elem:enforce', 'refused')
      expect(import.('json', "connect-src 'nonce-n0'")).to contain_exactly('violation:http://www.example.com/css/a.css:connect-src:enforce', 'refused')
    end
  end

  # (…Chrome 159 and Firefox 162 measured 2026-12-22, alike but where a comment says)
  describe 'of requests' do
    # (…as the app's own host, whose siblings reach the app too)
    before { Capybara.app_host = 'http://www.example.com' }
    after { Capybara.app_host = nil }

    # A page of `body` under `headers`, its log as `page_log`'s, and the paths its server was asked for past the page:
    # an image at `*.png`, a redirect to `to` at `/redirect`, text elsewhere.
    def request_log(body, headers = {})
      asked = []
      png   = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='.unpack1('m')
      app   = lambda {|env|
        path  = env['PATH_INFO']
        cors  = {'access-control-allow-origin' => '*'}
        asked << "#{Rack::Request.new(env).host[/\A\w+/]}#{path}" unless path == '/'
        next [302, cors.merge('location' => Rack::Utils.parse_query(env['QUERY_STRING'])['to']), []] if path == '/redirect'
        next [200, cors.merge('content-type' => 'image/png'), [png]] if path.end_with?('.png')
        next [200, cors.merge('content-type' => 'text/javascript'), ["log.push('script')"]] if path.end_with?('.js')
        next [200, cors.merge('content-type' => 'text/plain'), ['ok']] unless path == '/'

        [200, {'content-type' => 'text/html'}.merge(headers), [<<~HTML]]
          <!doctype html><meta charset="utf-8"><link rel="icon" href="data:,">
          <script nonce="n0">
            window.log = [];
            document.addEventListener('securitypolicyviolation', (e) => {
              const favicon = e.blockedURI === 'data' && e.effectiveDirective === 'img-src';
              if (!favicon) log.push(['violation', e.blockedURI.replace('http://www.example.com', ''), e.effectiveDirective, e.disposition].join(':'));
            });
            const on = (el, name) => { for (const type of ['load', 'error']) el.addEventListener(type, () => log.push(name + ' ' + type)); return el; };
          </script>
          #{body}
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      [session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 100)'), asked]
    end

    it "sends none for an element's resource its directive doesn't match" do
      log, asked = request_log(<<~HTML, 'content-security-policy' => "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'")
        <style>p { background: url(/background.png) } @font-face { font-family: f; src: url(/f.woff) }</style>
        <p style="font-family: f">text</p>
        <img src="/image.png" onload="log.push('image load')" onerror="log.push('image ' + this.complete + this.naturalWidth)">
        <object data="/object.png" onerror="log.push('object error')"><b id="fallback">fallback</b></object>
        <embed src="/embed.png" onload="log.push('embed load')" onerror="log.push('embed error')">
        <script>
          on(document.createElement('video'), 'video').src = '/video.webm';
          document.fonts.load('10px f').catch((e) => log.push('font ' + e.name));
          setTimeout(() => log.push('fallback ' + (document.getElementById('fallback').getBoundingClientRect().width > 0)), 50);
        </script>
      HTML
      # (…Firefox asks for the font twice, reporting each. An `<embed>`'s `load`: HTML "If response is a network error, then
      # fire an event named load at element" — Chrome 159 fires `error`, Firefox 162 nothing)
      expect(log).to contain_exactly(
        'violation:/background.png:img-src:enforce', 'violation:/f.woff:font-src:enforce', 'violation:/image.png:img-src:enforce',
        'violation:/object.png:object-src:enforce', 'violation:/embed.png:object-src:enforce', 'violation:/video.webm:media-src:enforce',
        'image true0', 'object error', 'embed load', 'video error', 'font NetworkError', 'fallback true'
      )
      expect(asked).to be_empty
    end

    # (…of a navigation, which another origin's URL would tell of: as of a frame's, `frame-src`)
    it 'reports an object of another origin by that origin alone' do
      log, = request_log(<<~HTML, 'content-security-policy' => "object-src 'none'")
        <object data="http://other.example.com/a.png"></object><embed src="http://other.example.com/b.png"><img src="http://other.example.com/c.png">
      HTML
      expect(log).to eq(['violation:http://other.example.com:object-src:enforce'] * 2)
    end

    it 'reports a script on the first line of its document as there' do
      app     = ->(_env) { [200, {'content-type' => 'text/html', 'content-security-policy' => "script-src 'nonce-n'"}, ["<script nonce=\"n\">addEventListener('securitypolicyviolation', (e) => { window.line = e.lineNumber; });</script><script>1</script>"]] }
      session = simulated_session(app)
      session.visit '/'
      expect(session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(window.line), 50)')).to eq(1)
    end

    # (…the lines as Chrome 159 reports them; Firefox 162 the same but for the worker's, 0)
    it 'reports the line of the script that made what it refuses' do
      app = lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, ['']] unless env['PATH_INFO'] == '/'

        [200, {'content-type' => 'text/html', 'content-security-policy' => "base-uri 'none'; worker-src 'none'; style-src 'none'"}, [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <script>
            window.log = [];
            document.addEventListener('securitypolicyviolation', (e) => log.push([e.effectiveDirective, e.lineNumber].join(' ')));
            const base = document.createElement('base');
            base.href = '/base/';
            document.head.append(base);
            const style = document.createElement('style');
            style.textContent = 'p { color: red }';
            document.head.append(style);
            new Worker('/w.js');
          </script>
          <script>


            log.push('another');
          </script>
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      log = session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 100)')
      expect(log).to contain_exactly('base-uri 7', 'style-src-elem 10', 'worker-src 11', 'another')
    end

    # (…as Chrome 159 counts a line where Firefox 162 reports one of an image a script sets, and Chrome none: WPT's
    # reporting-api-sends-reports-on-violation-2 has it)
    it 'reports the script that asked for a request made after it' do
      app = lambda {|env|
        path = env['PATH_INFO']
        next [200, {'content-type' => 'text/javascript', 'content-security-policy' => "connect-src 'none'"}, [<<~JS]] if path == '/w.js'
          const log = [];
          addEventListener('securitypolicyviolation', (e) => log.push([e.sourceFile.split('/').pop(), e.lineNumber].join(' ')));
          onconnect = onmessage = (e) => setTimeout(() => (e.source ?? e.ports?.[0] ?? self).postMessage(log), 20);
          function ask() {
            const xhr = new XMLHttpRequest();
            xhr.open('GET', '/x');
            xhr.send();
          }
          if (self.XMLHttpRequest) ask();
          else fetch('/x').catch(() => {});
        JS

        [200, {'content-type' => 'text/html', 'content-security-policy' => "img-src 'none'; connect-src 'none'"}, [<<~HTML]]
          <!doctype html><meta charset="utf-8"><link rel="icon" href="data:,">
          <script>
            window.log = [];
            document.addEventListener('securitypolicyviolation', (e) => { if (e.blockedURI !== 'data') log.push([e.blockedURI.split('/').pop(), e.sourceFile.split('/').pop(), e.lineNumber].join(' ')); });
          </script>
          <img id="i">
          <script>
            i.src = '/set.png';
            new Image().srcset = '/srcset.png 1x';
            const twice = new Image();
            twice.src = '/first.png';
            twice.src = '/twice.png';
            const xhr = new XMLHttpRequest();
            xhr.open('GET', '/xhr');
            xhr.send();
          </script>
          <img src="/parsed.png">
          <script>
            navigator.serviceWorker.onmessage = (e) => { window.service = e.data; };
            navigator.serviceWorker.register('/w.js').then((r) => (r.installing ?? r.active).postMessage(1));
            const worker = new Worker('/w.js');
            worker.onmessage = (e) => { window.dedicated = e.data; };
            worker.postMessage(1);
          </script>
        HTML
      }
      # (…at the driver's own host, a loopback stand-in: a service worker's page is of a secure context)
      Capybara.app_host = nil
      session = simulated_session(app)
      session.visit '/page'
      session.evaluate_async_script('setTimeout(arguments[0], 300)')
      expect(session.evaluate_script('log')).to contain_exactly('set.png page 8', 'srcset.png page 9', 'twice.png page 12', 'xhr page 15', 'parsed.png  0')
      expect(session.evaluate_script('[dedicated, service]')).to eq([['w.js 7'], ['w.js 10']])
    end

    # (…the frame an error document, whose `load` is a task after the violation's: Chrome 159, where Firefox 162 fires none)
    it 'loads a frame it blocks after the event that says why' do
      log, asked = request_log(<<~HTML, 'content-security-policy' => "frame-src 'self'")
        <body>
        <script>
          const frame = document.createElement('iframe');
          frame.src = 'http://made.example.com/';
          document.body.append(on(frame, 'made'));
          Promise.resolve().then(() => log.push('microtask'));
          onload = () => log.push('page load');
        </script>
        <iframe src="http://parsed.example.com/" onload="log.push('parsed load')"></iframe>
        <iframe src="data:text/html,x" onload="log.push('data load')"></iframe>
      HTML
      expect(asked).to eq([])
      expect([log.first, log.last]).to eq(['microtask', 'page load'])
      expect(log.grep(/made/)).to eq(['violation:http://made.example.com:frame-src:enforce', 'made load'])
      expect(log.grep(/parsed/)).to eq(['violation:http://parsed.example.com:frame-src:enforce', 'parsed load'])
      expect(log.grep(/data/)).to eq(['violation:data:frame-src:enforce', 'data load'])
    end

    it 'fails an XMLHttpRequest after the event that says why' do
      log, = request_log(<<~HTML, 'content-security-policy' => "connect-src 'none'")
        <script>
          const xhr = new XMLHttpRequest();
          xhr.open('GET', '/xhr.txt');
          xhr.onerror = () => log.push('xhr error');
          xhr.send();
        </script>
      HTML
      expect(log).to eq(['violation:/xhr.txt:connect-src:enforce', 'xhr error'])
    end

    it "sends none of a script's its connect-src doesn't match, each API failing as it does" do
      log, asked = request_log(<<~HTML, 'content-security-policy' => "connect-src 'none'")
        <script>
          fetch('/fetch').catch((e) => log.push('fetch ' + e.name));
          const xhr = new XMLHttpRequest();
          xhr.onerror = () => log.push('xhr ' + xhr.readyState);
          xhr.open('GET', '/xhr');
          xhr.send();
          const sync = new XMLHttpRequest();
          sync.open('GET', '/sync', false);
          try { sync.send(); } catch (e) { log.push('sync ' + e.name); }
          log.push('beacon ' + navigator.sendBeacon('/beacon', 'x'));
          const source = new EventSource('/events');
          source.onerror = () => log.push('source ' + source.readyState);
          log.push('source ' + source.readyState);
          const socket = new WebSocket('ws://www.example.com/socket');
          socket.onerror = () => log.push('socket ' + socket.readyState);
          socket.onclose = (e) => log.push('socket ' + e.code + e.wasClean);
        </script>
      HTML
      # (…Firefox's `sendBeacon` answers false, and its `WebSocket` constructor throws; the socket's blockedURI is its
      # `ws:` URL in both, its request's `http:` one in Fetch — "establish a WebSocket connection" — and in WPT)
      expect(log).to contain_exactly(
        'sync NetworkError', 'beacon true', 'source 0', 'fetch TypeError', 'xhr 4', 'source 2', 'socket 3', 'socket 1006false',
        *%w[/fetch /xhr /sync /beacon /events /socket].map {|path| "violation:#{path}:connect-src:enforce" }
      )
      expect(asked).to be_empty
    end

    it "matches a data: and a blob: URL by scheme alone, 'self' neither" do
      log, = request_log(<<~HTML, 'content-security-policy' => "connect-src 'self' data:")
        <script>
          fetch('data:,x').then(() => log.push('data'));
          fetch(URL.createObjectURL(new Blob(['x']))).catch(() => log.push('blob refused'));
          fetch('/fetch').then(() => log.push('self'));
        </script>
      HTML
      expect(log).to contain_exactly('data', 'blob refused', 'self', 'violation:blob:connect-src:enforce')
    end

    it "checks each redirect by its URL without its path, reporting the request's own" do
      to_other = "/redirect?to=#{CGI.escape('http://other.example.com/image.png')}"
      violated = ->(directive) { "violation:#{to_other}:#{directive}:enforce" }
      log, asked = request_log(<<~HTML, 'content-security-policy' => 'img-src http://www.example.com/redirect; connect-src http://www.example.com')
        <img src="#{to_other}" onerror="log.push('image error')">
        <img src="/redirect?to=/image.png" onload="log.push('image load')">
        <script>fetch('#{to_other}').catch((e) => log.push('fetch ' + e.name));</script>
      HTML
      expect(log).to contain_exactly('image error', 'image load', 'fetch TypeError', violated.call('img-src'), violated.call('connect-src'))
      expect(asked).to contain_exactly('www/redirect', 'www/redirect', 'www/redirect', 'www/image.png')
    end

    it "follows a nonced script's redirect, its nonce the request's" do
      log, = request_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0' http://www.example.com/redirect")
        <script src="/redirect?to=http://www.example.com:80/script.js"></script>
        <script nonce="n0" src="/redirect?to=/script.js&nonced"></script>
      HTML
      expect(log).to eq(%w[script script])
      log, = request_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'")
        <script nonce="n0" src="/redirect?to=/script.js"></script>
      HTML
      expect(log).to eq(['script'])
    end

    # (…Chrome's cache answers the second page too)
    it 'asks of a redirect kept from a page of no policy' do
      app = lambda {|env|
        path = env['PATH_INFO']
        kept = {'cache-control' => 'max-age=1000'}
        next [302, kept.merge('location' => 'http://other.example.com/script.js'), []] if path == '/redirect'
        next [200, kept.merge('content-type' => 'text/javascript'), ['self.ran = true']] if path == '/script.js'

        policy = path == '/bound' ? {'content-security-policy' => "script-src 'unsafe-inline' http://www.example.com"} : {}
        [200, {'content-type' => 'text/html'}.merge(policy), ['<!doctype html><meta charset="utf-8"><script src="/redirect"></script>']]
      }
      session = simulated_session(app)
      ran = %w[free bound free].map {|page|
        session.visit "/#{page}"
        session.evaluate_script('self.ran === true')
      }
      expect(ran).to eq([true, false, true])
    end

    # (…Firefox reports no violation of a preload's)
    it 'preloads nothing its destination may not load, a consumer making its own request' do
      log, asked = request_log(<<~HTML, 'content-security-policy' => "script-src 'nonce-n0'; img-src 'none'")
        <link rel="preload" as="image" href="/image.png" id="image">
        <link rel="preload" as="script" href="/script.js">
        <script nonce="n0" src="/script.js"></script>
      HTML
      expect(log).to contain_exactly('violation:/image.png:img-src:enforce', 'violation:/script.js:script-src-elem:enforce', 'script')
      expect(asked).to eq(['www/script.js'])
    end

    # (…§6.7.2.2: Firefox asks `default-src` alone, and blocks the first)
    it 'prefetches what any of its fetch directives allows' do
      prefetch = '<link rel="prefetch" href="/image.png">'
      _, asked = request_log(prefetch, 'content-security-policy' => "default-src 'none'; img-src *; script-src 'unsafe-inline'")
      expect(asked).to eq(['www/image.png'])
      log, asked = request_log(prefetch, 'content-security-policy' => "default-src 'none'; script-src 'unsafe-inline'")
      expect([log, asked]).to eq([['violation:/image.png:default-src:enforce'], []])
    end

    # (…Firefox refuses it, 'self' matching nothing in a document of an opaque origin)
    it "reads 'self' as the creator's origin in a sandboxed srcdoc document" do
      log, = request_log(<<~HTML)
        <iframe sandbox="allow-scripts" srcdoc="<meta http-equiv='Content-Security-Policy' content=&quot;img-src 'self'&quot;>
          <img src='/image.png' onload='parent.postMessage(1, `*`)' onerror='parent.postMessage(0, `*`)'>"></iframe>
        <script>addEventListener('message', (e) => log.push(e.data));</script>
      HTML
      expect(log).to eq([1])
    end

    it 'ignores a directive of a character its grammar has none of' do
      log, = request_log('<img src="/image.png" onload="log.push(1)">', 'content-security-policy' => "img-src 'none'\u0001")
      expect(log).to eq([1])
    end
  end

  # (…Chrome 159 and Firefox 162 measured 2026-12-22, alike but where a comment says)
  describe 'of workers' do
    # (…as the app's own host, whose siblings reach the app too)
    before { Capybara.app_host = 'http://www.example.com' }
    after { Capybara.app_host = nil }

    # A page of `body` under `headers`, its log as `page_log`'s and, by a worker's name, what each it made by
    # `make(name, url, options)` posted — a violation in its global with its document URL and whether that global is its target —
    # or its `error`. A script at `/ping.js` posts `ping`; one at another path `scripts` gives as
    # `{path => [headers, source]}`, `VIOLATIONS` in it the listener that posts them. Taken 300 ms after it has the `entries`
    # it is to have, for any more: a window's step waits a second of real time for a worker at its script, which one of
    # several on a loaded machine takes longer than.
    def worker_log(body, headers = {}, scripts = {}, entries:)
      listener = <<~JS
        addEventListener('securitypolicyviolation', (e) => {
          postMessage(['violation', e.blockedURI, e.effectiveDirective, e.disposition, e.documentURI, e.target === self].join(':'));
        });
      JS
      app = lambda {|env|
        path = env['PATH_INFO']
        next [200, {'content-type' => 'text/javascript', 'access-control-allow-origin' => '*'}, ['postMessage("ping")']] if path == '/ping.js'

        if (own, source = scripts[path])
          next [200, {'content-type' => 'text/javascript'}.merge(own), [source.sub('VIOLATIONS', listener)]]
        end
        next [200, {'content-type' => 'text/plain'}, ['ok']] unless path == '/'

        [200, {'content-type' => 'text/html'}.merge(headers), [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <script nonce="n0">
            window.log = [];
            const violations = #{listener.to_json};
            document.addEventListener('securitypolicyviolation', (e) => {
              if (e.effectiveDirective !== 'img-src') log.push(['violation', e.blockedURI.replace('http://www.example.com', ''), e.effectiveDirective, e.disposition].join(':'));
            });
            const make = (name, url, options) => {
              const worker = new Worker(url, options);
              worker.onmessage = (e) => log.push(name + ' ' + e.data);
              worker.onerror = (e) => { e.preventDefault(); log.push(name + ' error'); };
            };
          </script>
          #{body}
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      poll_until { session.evaluate_script('log.length') >= entries }
      session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 300)')
    end

    it "starts none its creator's worker-src doesn't match, its violation before its error" do
      body = <<~HTML
        <script>
          make('own', '/ping.js');
          make('data', 'data:text/javascript,postMessage("ping")');
          make('blob', URL.createObjectURL(new Blob(['postMessage("ping")'])));
          new SharedWorker('/ping.js').onerror = () => log.push('shared error');
        </script>
      HTML
      log = worker_log(body, {'content-security-policy' => "worker-src 'none'"}, entries: 8)
      expect(log).to contain_exactly(
        'violation:/ping.js:worker-src:enforce', 'violation:data:worker-src:enforce', 'violation:blob:worker-src:enforce', 'violation:/ping.js:worker-src:enforce',
        'own error', 'data error', 'blob error', 'shared error'
      )
      expect(log.index('violation:/ping.js:worker-src:enforce')).to be < log.index('own error')

      # (…child-src stands for a worker-src it has none of)
      log = worker_log(%(<script>make('own', '/ping.js'); make('data', 'data:text/javascript,postMessage("ping")')</script>), {'content-security-policy' => "child-src 'self'"}, entries: 3)
      expect(log).to contain_exactly('own ping', 'violation:data:worker-src:enforce', 'data error')
    end

    it "asks script-src of a worker's script as of a script, where it stands for worker-src" do
      probe = %(<script nonce="n0">make('own', '/ping.js')</script>)
      expect(worker_log(probe, {'content-security-policy' => "script-src 'nonce-n0'"}, entries: 2)).to eq(['violation:/ping.js:worker-src:enforce', 'own error'])
      expect(worker_log(probe, {'content-security-policy' => "script-src 'nonce-n0' 'strict-dynamic'"}, entries: 1)).to eq(['own ping'])
    end

    # (…the draft reads 'strict-dynamic' of a script-src alone here, under an open issue, w3c/webappsec-csp#609)
    it "starts what 'strict-dynamic' allows, whichever directive governs a worker" do
      body = %(<script nonce="n0">make('worker', '/ping.js'); make('module', '/ping.js', {type: 'module'}); make('data', 'data:text/javascript,postMessage("ping")');</script>)
      ["script-src 'nonce-n0'; worker-src", "script-src 'nonce-n0'; child-src", "script-src 'nonce-n0'", "default-src 'nonce-n0'"].each do |directive|
        expect(worker_log(body, {'content-security-policy' => "#{directive} 'strict-dynamic'"}, entries: 3)).to contain_exactly('worker ping', 'module ping', 'data ping'), directive
      end
      ["script-src 'nonce-n0'; default-src 'strict-dynamic'", "script-src 'nonce-n0' 'strict-dynamic'; child-src 'none'"].each do |policy|
        log = worker_log(body, {'content-security-policy' => policy}, entries: 6)
        expect(log.grep(/\Aviolation/)).to contain_exactly(*['violation:/ping.js:worker-src:enforce'] * 2, 'violation:data:worker-src:enforce'), policy
        expect(log.grep(/ping\z/)).to eq([]), policy
      end
    end

    # (…Chrome reports a report-only policy's violation twice)
    it "governs its global by its script response's policies, not by its creator's" do
      source = <<~JS
        VIOLATIONS
        try { eval('1'); postMessage('eval'); } catch (e) { postMessage('eval ' + e.name); }
        try { importScripts('/imported.js'); } catch (e) { postMessage('import ' + e.name); }
        try { importScripts('http://other.example.com/ping.js'); } catch (e) { postMessage('import ' + e.name); }
        fetch('/fetch').then(() => postMessage('fetch'), (e) => postMessage('fetch ' + e.name));
      JS
      scripts = {
        '/bound.js'    => [{'content-security-policy' => "default-src 'none'; script-src 'self'"}, source],
        '/free.js'     => [{}, source],
        '/reported.js' => [{'content-security-policy-report-only' => "connect-src 'none'"}, source],
        '/imported.js' => [{}, 'postMessage("imported")']
      }
      log = worker_log(<<~HTML, {'content-security-policy' => "connect-src 'none'; script-src 'self' 'unsafe-inline'"}, scripts, entries: 16)
        <script>make('bound', '/bound.js'); make('free', '/free.js'); make('reported', '/reported.js');</script>
      HTML
      bound = ->(blocked, directive) { "bound violation:#{blocked}:#{directive}:enforce:http://www.example.com/bound.js:true" }
      expect(log).to contain_exactly(
        'bound eval EvalError', 'bound imported', 'bound import NetworkError', 'bound fetch TypeError',
        bound.call('eval', 'script-src'), bound.call('http://other.example.com/ping.js', 'script-src-elem'), bound.call('http://www.example.com/fetch', 'connect-src'),
        *%w[free reported].flat_map {|name| ["#{name} eval", "#{name} imported", "#{name} ping", "#{name} fetch"] },
        'reported violation:http://www.example.com/fetch:connect-src:report:http://www.example.com/reported.js:true'
      )
    end

    # (…its violations' document URL its creator's in Firefox)
    it "governs a blob: or a data: worker's global by its creator's policies" do
      log = worker_log(<<~HTML, {'content-security-policy' => "connect-src 'none'; worker-src blob: data:"}, entries: 4)
        <script>
          const source = violations + 'fetch("http://www.example.com/fetch").catch((e) => postMessage("fetch " + e.name));';
          make('blob', URL.createObjectURL(new Blob([source])));
          make('data', 'data:text/javascript,' + encodeURIComponent(source));
        </script>
      HTML
      expect(log).to contain_exactly(
        *%w[blob data].flat_map {|name| ["#{name} violation:http://www.example.com/fetch:connect-src:enforce:#{name}:true", "#{name} fetch TypeError"] }
      )
    end

    # (…Firefox asks a module worker's own policies of its static imports, not its creator's; Chrome reports the violation
    # in neither global)
    it "asks its creator's worker-src of a module worker's static imports, its own script-src of what it imports as it runs" do
      other   = 'http://other.example.com/ping.js'
      scripts = {
        # (…its own policy no matter: its graph is fetched for its creator, HTML "run a worker"'s outside settings)
        '/static.js'  => [{'content-security-policy' => "script-src 'self'"}, "import '#{other}';"],
        '/dynamic.js' => [{'content-security-policy' => "script-src 'self'"}, "VIOLATIONS import('#{other}').catch((e) => postMessage(e.name));"]
      }
      body = %(<script>make('static', '/static.js', {type: 'module'}); make('dynamic', '/dynamic.js', {type: 'module'});</script>)
      log  = worker_log(body, {'content-security-policy' => "worker-src 'self'"}, scripts, entries: 4)
      expect(log).to contain_exactly(
        "violation:#{other}:worker-src:enforce", 'static error',
        "dynamic violation:#{other}:script-src-elem:enforce:http://www.example.com/dynamic.js:true", 'dynamic TypeError'
      )
      expect(worker_log(body, {'content-security-policy' => "worker-src 'self' http://other.example.com"}, scripts, entries: 3)).to include('static ping')
    end

    it "registers no service worker its client's worker-src doesn't match" do
      Capybara.app_host = 'https://www.example.com'
      app = lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, ['']] if env['PATH_INFO'] == '/sw.js'

        [200, {'content-type' => 'text/html', 'content-security-policy' => "worker-src 'none'"}, ['<!doctype html><meta charset="utf-8">']]
      }
      session = simulated_session(app)
      session.visit '/'
      log = session.evaluate_async_script(<<~JS)
        const done = arguments[0], log = [];
        document.addEventListener('securitypolicyviolation', (e) => log.push(new URL(e.blockedURI).pathname, e.effectiveDirective));
        navigator.serviceWorker.register('/sw.js').catch((e) => log.push(e.name)).then(() => setTimeout(() => done(log), 50));
      JS
      expect(log).to contain_exactly('/sw.js', 'worker-src', 'SecurityError')
    end
  end

  # (…Chrome 159 and Firefox 162 measured 2026-12-22, alike but where a comment says)
  # A controlled page's requests, as its service worker answers them: a redirect followed is a request again (Fetch
  # "HTTP-redirect fetch"), and a response is checked by its URL (§4.1.3: "That is, that a Service Worker hasn't substituted a
  # file which would violate the page's CSP"). Chrome 159 the same for a script, a style sheet and a fetch(); a frame it shows whatever URL its response has,
  # Firefox 162 none.
  describe 'of what a service worker answers' do
    before { Capybara.app_host = 'https://www.example.com' }
    after { Capybara.app_host = nil }

    # The log of a page of `body` under `headers`, its worker answering what is under `/moved/` with a redirect to, and under
    # `/other/` with its own fetch of, the rest of its path at another origin; `/w.js` with a redirect to `/w2.js`.
    def controlled_log(body, headers)
      app = lambda {|env|
        path = env['PATH_INFO']
        type = {'.js' => 'text/javascript', '.css' => 'text/css'}.fetch(File.extname(path), 'text/html')
        text = {
          '/sw.js' => <<~JS,
            addEventListener('install', () => skipWaiting());
            addEventListener('activate', (e) => e.waitUntil(clients.claim()));
            addEventListener('fetch', (e) => {
              const [, how, name] = new URL(e.request.url).pathname.split('/');
              const url = 'https://other.example.com/' + name;
              if (how === 'moved') e.respondWith(Response.redirect(url));
              if (how === 'other') e.respondWith(fetch(url, {mode: e.request.mode === 'no-cors' ? 'no-cors' : 'cors'}));
              if (how === 'w.js') e.respondWith(Response.redirect('/w2.js'));
            });
          JS
          '/register' => '<!doctype html><script>navigator.serviceWorker.register("/sw.js")</script>',
          '/w2.js'    => 'postMessage("ran")',
          '/a.js'     => 'log.push("script ran")',
          '/a.css'    => 'p { color: red }',
          '/a.html'   => '<script>parent.postMessage("shown", "*")</script>'
        }
        next [200, {'content-type' => type, 'access-control-allow-origin' => '*'}, [text.fetch(path, 'ok')]] unless path == '/'

        [200, {'content-type' => 'text/html'}.merge(headers), [<<~HTML]]
          <!doctype html><meta charset="utf-8"><p>text</p>
          <script nonce="n0">
            window.log = [];
            onmessage = (e) => log.push(e.data);
            document.addEventListener('securitypolicyviolation', (e) => log.push(e.effectiveDirective + ' ' + e.blockedURI.replace('https://www.example.com', '')));
          </script>
          #{body}
        HTML
      }
      session = simulated_session(app)
      session.visit '/register'
      session.evaluate_async_script('const done = arguments[0]; navigator.serviceWorker.ready.then(() => done())')
      session.visit '/'
      session.evaluate_async_script("const done = arguments[0]; setTimeout(() => done([...log, getComputedStyle(document.querySelector('p')).color]), 300)")
    end

    it "takes no redirect, and no response, of a URL its policy doesn't match, reporting the request's own" do
      body = lambda {|how| <<~HTML }
        <link rel="stylesheet" href="/#{how}/a.css"><script src="/#{how}/a.js"></script><iframe src="/#{how}/a.html"></iframe>
        <script>
          fetch('/#{how}/api').catch((e) => log.push('fetch ' + e.name));
          import('/#{how}/a.js?import').catch((e) => log.push('import ' + e.name));
        </script>
      HTML
      %w[moved other].each do |how|
        expect(controlled_log(body.call(how), 'content-security-policy' => "default-src 'self' 'unsafe-inline'")).to contain_exactly(
          "style-src-elem /#{how}/a.css", "script-src-elem /#{how}/a.js", "frame-src /#{how}/a.html", "connect-src /#{how}/api",
          "script-src-elem /#{how}/a.js?import", 'fetch TypeError', 'import TypeError', 'rgb(0, 0, 0)'
        ), how
        expect(controlled_log(body.call(how), {})).to contain_exactly('script ran', 'script ran', 'shown', 'rgb(255, 0, 0)'), how
      end
    end

    it "lets a worker's script 'strict-dynamic' allows be redirected" do
      worker = %(<script nonce="n0">const w = new Worker('/w.js'); w.onmessage = (e) => log.push(e.data); w.onerror = () => log.push('error');</script>)
      expect(controlled_log(worker, 'content-security-policy' => "script-src 'nonce-n0' 'strict-dynamic'")).to eq(['ran', 'rgb(0, 0, 0)'])
    end
  end

  describe 'of frames' do
    before { Capybara.app_host = 'http://www.example.com' }
    after { Capybara.app_host = nil }

    # What a page under `headers` logs that runs `script`: a violation by its blocked URL, directive and disposition, a
    # frame `frame(name, url)` makes `<name> <what it shows>` 200 ms on — its document's text, 'refused' of an error
    # document — and `requests` the paths asked for. Every path of the app shows its name, under the headers `pages`
    # gives it; `/hop` redirects to `other.example.com`'s `/away`.
    def frame_log(script, headers = {}, pages = {})
      requests = []
      app      = lambda {|env|
        path = env['PATH_INFO']
        requests << "#{env['HTTP_HOST']}#{path}"
        next [302, {'location' => 'http://other.example.com/away'}, []] if path == '/hop'
        next [200, {'content-type' => 'text/html'}.merge(pages.fetch(path, {})), ["<!doctype html><p>#{path[1..]}</p><a href='http://other.example.com/away'>away</a>"]] unless path == '/'

        [200, {'content-type' => 'text/html'}.merge(headers), [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <body>
          <script>
            window.log = [];
            document.addEventListener('securitypolicyviolation', (e) => {
              log.push(['violation', e.blockedURI.replace('http://www.example.com', ''), e.effectiveDirective, e.disposition].join(':'));
            });
            const text = (frame) => {
              const doc = frame.contentDocument;
              return doc ? doc.body.textContent.replace('away', '').trim() || doc.URL : 'refused';
            };
            const frame = (name, url, attributes = {}) => {
              const frame = Object.assign(document.createElement('iframe'), {name, src: url, ...attributes});
              setTimeout(() => log.push(`${name} ${text(frame)}`), 200);
              return document.body.appendChild(frame);
            };
            #{script}
          </script>
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      log = session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 300)')
      [log, requests.drop(1).map {|r| r.delete_prefix('www.example.com') }]
    end

    # (…Firefox leaves the frame the document it had, an initial about:blank here, and fires `error` for the `load` Chrome
    # and WPT child-src-blocked have it fire: HTML makes its error document)
    it "loads none its document's frame-src doesn't match" do
      script = <<~JS
        frame('own', '/own');
        frame('other', 'http://other.example.com/away?q').addEventListener('load', () => log.push('load'));
        frame('data', 'data:text/html,shown');
        frame('blob', URL.createObjectURL(new Blob(['shown'], {type: 'text/html'})));
      JS
      log, requests = frame_log(script, 'content-security-policy' => "frame-src 'self'")
      # (…another origin's by its origin alone: WPT frame-src-blocked-path-matching — and a `data:` URL's by '' in Chrome)
      expect(log).to contain_exactly(
        'violation:http://other.example.com:frame-src:enforce', 'violation:data:frame-src:enforce', 'violation:blob:frame-src:enforce',
        'load', 'own own', 'other refused', 'data refused', 'blob refused'
      )
      expect(requests).to eq(['/own'])
    end

    it 'takes child-src and default-src for a frame-src it has none of, and reports what a report-only one blocks' do
      ["child-src 'none'", "default-src 'none'; script-src 'unsafe-inline'"].each do |policy|
        expect(frame_log("frame('own', '/own')", 'content-security-policy' => policy)).to eq([['violation:/own:frame-src:enforce', 'own refused'], []])
      end
      # (…reported twice by Chrome)
      expect(frame_log("frame('own', '/own')", 'content-security-policy-report-only' => "frame-src 'none'")).to eq([['violation:/own:frame-src:report', 'own own'], ['/own']])
    end

    it 'asks it of no about: or javascript: URL, and no srcdoc' do
      script = <<~JS
        frame('none', 'about:blank');
        frame('srcdoc', '', {srcdoc: 'shown'});
        frame('script', 'javascript:"shown"');
      JS
      log, = frame_log(script, 'content-security-policy' => "frame-src 'none'")
      expect(log).to eq(['none about:blank', 'srcdoc shown', 'script shown'])
    end

    # §2.4.2: "We use request's url, and not its current url, as the latter might contain information about redirect
    # targets to which the page MUST NOT be given access" — as Firefox reports it; Chrome, and WPT frame-src-redirect, the
    # target's origin.
    it 'asks it of each URL a navigation is redirected to' do
      log, requests = frame_log("frame('hop', '/hop')", 'content-security-policy' => "frame-src 'self'")
      expect(log).to eq(['violation:/hop:frame-src:enforce', 'hop refused'])
      expect(requests).to eq(['/hop'])
    end

    # (…CSP asks the policy of the document that navigates, which here has none: w3c/webappsec-csp#400 and #624, where
    # Chrome and Firefox ask the container's document. Firefox leaves the frame its document)
    it 'asks it of a navigation the frame, a link or a script begins' do
      {
        'the frame' => "f.contentDocument.querySelector('a').click()",
        'a link'    => "Object.assign(f.contentDocument.links[0], {target: 'own'}); document.body.append(f.contentDocument.links[0]); document.links[0].click()",
        'a script'  => "open('http://other.example.com/away', 'own')",
        'its src'   => "f.src = 'http://other.example.com/away'"
      }.each do |by, navigate|
        script        = "const f = frame('own', '/own'); f.addEventListener('load', () => { log.push('load'); if (log.length < 2) { #{navigate}; } });"
        log, requests = frame_log(script, 'content-security-policy' => "frame-src 'self'")
        expect(log).to contain_exactly('load', 'load', 'violation:http://other.example.com:frame-src:enforce', 'own refused'), by
        expect(requests).to eq(['/own']), by
      end
    end
  end

  # CSP §6.3.1: a base element's href blocked, its document's base URL falls back to its URL. (…its violation's URL the base's,
  # as WPT base-uri-deny and both engines have it, where the draft names no resource)
  describe 'of base elements' do
    # What a page under `headers` logs that `body` is of, `b(name)` its base URL now.
    def base_log(body, headers = {'content-security-policy' => "base-uri 'self'"})
      page_log(<<~HTML, headers)
        <script>const b = (name) => log.push(name + ' ' + document.baseURI);</script>
        #{body}
      HTML
    end
    let(:away) { "<base href='http://other.example.com/x?q#f'>" }
    let(:violation) { 'violation:http://other.example.com/x?q:base-uri:enforce' }

    # (…a blocked one reported again by Chrome as another is inserted)
    it "takes no base URL its document's base-uri doesn't match, the first base element still the one it asks" do
      expect(base_log("#{away}<base href='/ok/'><script>b('after')</script>")).to eq(['after http://www.example.com/', violation])
      expect(base_log("<base href='/ok/'>#{away}<script>b('after')</script>")).to eq(['after http://www.example.com/ok/'])
      expect(base_log("<base href='/ok/'><script>b('after')</script>", 'content-security-policy' => "base-uri 'none'")).to eq(
        ['after http://www.example.com/', 'violation:http://www.example.com/ok/:base-uri:enforce']
      )
    end

    it 'asks it as the first base element comes to be another, and as its href is written' do
      expect(base_log("<base id='x' href='/ok/'>#{away}<script>b('before'); x.remove(); b('removed');</script>")).to eq(
        ['before http://www.example.com/ok/', 'removed http://www.example.com/', violation]
      )
      # (…of one no script asks the base URL of, too)
      expect(base_log("<script>document.head.append(Object.assign(document.createElement('base'), {href: 'http://other.example.com/x?q'}));</script>")).to eq([violation])
      expect(base_log("<base id='x' href='/ok/'><script>x.href = 'http://other.example.com/x?q'; b('away'); x.href = '/ok2/'; b('own');</script>")).to eq(
        ['away http://www.example.com/', 'own http://www.example.com/ok2/', violation]
      )
    end

    it 'keeps the base URL of an element before its meta policy, and what a report-only policy only reports' do
      meta = %q(<meta http-equiv="content-security-policy" content="base-uri 'self'">)
      expect(base_log("#{away}#{meta}<script>b('after')</script>", {})).to eq(['after http://other.example.com/x?q#f'])
      expect(base_log("#{away}<script>b('after')</script>", 'content-security-policy-report-only' => "base-uri 'none'")).to eq(
        ['after http://other.example.com/x?q#f', 'violation:http://other.example.com/x?q:base-uri:report']
      )
    end
  end

  # CSP §6.4.1: where a document's forms may be submitted, asked as one is and of each redirect of the navigation it makes.
  describe 'of form submissions' do
    before { Capybara.app_host = 'http://www.example.com' }
    after { Capybara.app_host = nil }

    # What a page under `headers` logs as its form of the attributes `form`, with the entry `a=1`, is submitted by
    # `requestSubmit()` into the frame `target` — its `submit`, its violations — and the requests made after the page's.
    # `/hop?<url>` redirects to that URL.
    def submitted(form, headers = {'content-security-policy' => "form-action 'self'"})
      requests = []
      session  = simulated_session(form_app(form, headers, requests))
      session.visit '/'
      requests.clear
      session.execute_script('document.forms[0].requestSubmit()')
      log = session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 200)')
      [log, requests]
    end

    def form_app(form, headers, requests)
      lambda {|env|
        requests << "#{env['REQUEST_METHOD']} #{env['HTTP_HOST']}#{env['PATH_INFO']}".sub('www.example.com', '')
        next [302, {'location' => env['QUERY_STRING']}, []] if env['PATH_INFO'] == '/hop'
        next [200, {'content-type' => 'text/html'}, ['<!doctype html><p>arrived</p>']] unless env['PATH_INFO'] == '/'

        [200, {'content-type' => 'text/html'}.merge(headers), [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <iframe name="target"></iframe>
          <form #{form}><input name="a" value="1"></form>
          <script>
            window.log = [];
            document.addEventListener('submit', () => log.push('submit'));
            document.addEventListener('securitypolicyviolation', (e) => log.push([e.blockedURI, e.effectiveDirective, e.disposition].join(' ')));
          </script>
        HTML
      }
    end

    # (…the URL its request has, a GET's with its entries, as Chrome reports it; Firefox its action's)
    it "makes none its document's form-action doesn't match" do
      expect(submitted('action="http://other.example.com/x?q" target="target"')).to eq([['submit', 'http://other.example.com/x?a=1 form-action enforce'], []])
      expect(submitted('action="http://other.example.com/x?q" target="target" method="post"')).to eq([['submit', 'http://other.example.com/x?q form-action enforce'], []])
      expect(submitted('action="/own" target="target"')).to eq([['submit'], ['GET /own']])
      expect(submitted('action="http://other.example.com/x"')).to eq([['submit', 'http://other.example.com/x?a=1 form-action enforce'], []])
      expect(submitted('action="http://other.example.com/x" target="_blank"')).to eq([['submit', 'http://other.example.com/x?a=1 form-action enforce'], []])
    end

    it 'runs no javascript: action it blocks' do
      expect(submitted('action="javascript:parent.log.push(\'ran\')" target="target"')).to eq([['submit', 'javascript form-action enforce'], []])
      expect(submitted('action="javascript:parent.log.push(\'ran\')" target="target"', {})).to eq([%w[submit ran], []])
    end

    it 'takes no default-src for it, and only reports what a report-only policy blocks' do
      expect(submitted('action="/own" target="target"', 'content-security-policy' => "default-src 'none'; script-src 'unsafe-inline'; frame-src 'self'; img-src *")).to eq([['submit'], ['GET /own']])
      expect(submitted('action="/own" target="target"', 'content-security-policy-report-only' => "form-action 'none'")).to eq(
        [['submit', 'http://www.example.com/own?a=1 form-action report'], ['GET /own']]
      )
    end

    # (…Firefox 162 asks it of no redirect)
    it "follows no redirect it doesn't match, whatever the submission navigates" do
      form = 'action="/hop?http://other.example.com/x" method="post"'
      expect(submitted("#{form} target='target'")).to eq([['submit', 'http://www.example.com/hop?http://other.example.com/x form-action enforce'], ['POST /hop']])
      # (…a path no matter past a redirect)
      expect(submitted("#{form} target='target'", 'content-security-policy' => "form-action 'self' http://other.example.com/y")).to eq([['submit'], ['POST /hop', 'GET other.example.com/x']])
      ['', 'target="_blank"', 'target="_blank" rel="opener"'].each do |target|
        requests = []
        session  = simulated_session(form_app("#{form} #{target}", {'content-security-policy' => "form-action 'self'"}, requests))
        session.visit '/'
        session.execute_script('document.forms[0].submit()')
        session.has_css?('p', wait: 0)
        session.windows.each {|w| session.within_window(w) { expect(session).to have_no_css('p', text: 'arrived') } }
        expect(requests).to eq(['GET /', 'POST /hop']), target
      end
    end

    # (…a navigation's source policy container its own, whatever becomes of its document: Chrome 159 the same of the pop-up's)
    it 'asks it of the redirect of a submission whose document is gone' do
      form = 'action="/hop?http://other.example.com/x" method="post" target="_blank"'
      requests = []
      session  = simulated_session(form_app(form, {'content-security-policy' => "form-action 'self'"}, requests))
      session.visit '/'
      session.execute_script("document.forms[0].submit(); location = '/own'")
      expect(session).to have_css('p', text: 'arrived')
      session.windows.each {|w| session.within_window(w) { session.has_css?('p', wait: 0) } }
      expect(requests).to contain_exactly('GET /', 'POST /hop', 'GET /own')

      requests = []
      inner    = form_app(form.sub('_blank', '_top'), {'content-security-policy' => "form-action 'self'"}, requests)
      session  = simulated_session(
        lambda {|env|
          next inner.call(env.merge('PATH_INFO' => '/')) if env['PATH_INFO'] == '/inner'
          next inner.call(env) unless env['PATH_INFO'] == '/'

          [200, {'content-type' => 'text/html'}, ['<!doctype html><iframe id="frame" src="/inner"></iframe>']]
        }
      )
      session.visit '/'
      session.execute_script("const frame = document.getElementById('frame'); frame.contentDocument.forms[0].submit(); frame.remove()")
      session.has_css?('p', wait: 0)
      expect(requests).to eq(['GET /', 'POST /hop'])
    end

    it "submits no form for the driver that it blocks, a control's or the form's own" do
      %w[form input].each do |of|
        requests = []
        session  = simulated_session(form_app('action="/own"', {'content-security-policy' => "form-action 'none'"}, requests))
        session.visit '/'
        session.find(of).base.submit
        expect(session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 50)')).to eq(['http://www.example.com/own?a=1 form-action enforce']), of
        expect(requests).to eq(['GET /']), of
        session = simulated_session(form_app('action="/own"', {}, []))
        session.visit '/'
        session.find(of).base.submit
        expect(session).to have_css('p', text: 'arrived')
      end
    end
  end

  # frame-ancestors (CSP §6.4.2) and X-Frame-Options (HTML §7.7): the documents a response may be framed by, its own to say.
  # The refused frame's document is an error document, its `load` fired — Chrome 159 and Firefox 162 both, measured
  # 2026-12-22, for every case here but the one noted.
  describe 'of framed responses' do
    before { Capybara.app_host = 'http://www.example.com' }
    after { Capybara.app_host = nil }

    # The page that shows of a frame each of whose response headers are `cases`' — by name, `shown` those whose scripts
    # ran — in the page, or in a frame of it `within` makes of the markup of the frames. Every frame's `load` is awaited.
    def shown(cases, within = ->(frames) { frames })
      names = cases.keys
      app   = lambda {|env|
        path = env['PATH_INFO'][1..]
        next [200, {'content-type' => 'text/html'}, ["<!doctype html>#{CGI.unescape(env['QUERY_STRING'])}"]] if path == 'nest'
        next [200, {'content-type' => 'text/html'}.merge(cases.values[path.to_i]), ["<!doctype html><script>top.postMessage(#{path}, '*')</script>"]] unless path.empty?

        frames = names.each_index.map {|i| "<iframe src='http://www.example.com/#{i}' onload='top.postMessage(-1, \"*\")'></iframe>" }.join
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <script>window.log = []; addEventListener('message', (e) => log.push(e.data));</script>
          #{within.call(frames)}
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      log = session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 200)')
      expect(log.count(-1)).to eq(names.size)
      names.values_at(*log.grep(0..).sort)
    end

    def options(value) = {'x-frame-options' => value}
    def ancestors(value) = {'content-security-policy' => "frame-ancestors #{value}"}

    it 'shows what allows the page, and nothing else' do
      expect(shown(
        'none'           => ancestors("'none'"),
        'self'           => ancestors("'self'"),
        'another'        => ancestors('http://other.example.com'),
        'report-only'    => {'content-security-policy-report-only' => "frame-ancestors 'none'"},
        'DENY'           => options('DENY'),
        'SAMEORIGIN'     => options('SameOrigin'),
        'twice DENY'     => options('DENY, deny'),
        'both'           => options('SAMEORIGIN, DENY'),
        'one of invalid' => options('ALLOWALL, x'),
        'invalid'        => options('ALLOW-FROM http://other.example.com'),
        'two invalid'    => options('a, b'),
        'empty'          => options('')
      )).to eq(['self', 'report-only', 'SAMEORIGIN', 'invalid', 'two invalid', 'empty'])
    end

    it 'asks X-Frame-Options only where no policy it enforces has a frame-ancestors' do
      expect(shown(
        'allowed'     => options('DENY').merge(ancestors("'self'")),
        'blocked'     => options('SAMEORIGIN').merge(ancestors("'none'")),
        'report-only' => options('DENY').merge('content-security-policy-report-only' => "frame-ancestors 'self'"),
        'another'     => options('DENY').merge('content-security-policy' => "img-src 'self'")
      )).to eq(['allowed'])
    end

    it 'asks them of every document above, not its parent alone' do
      cases = {'self' => ancestors("'self'"), 'SAMEORIGIN' => options('SAMEORIGIN'), 'both' => ancestors('http://*.example.com'), 'none of either' => {}}
      nested = ->(host) { ->(frames) { "<iframe src='http://#{host}/nest?#{CGI.escape(frames)}'></iframe>" } }
      expect(shown(cases, nested['www.example.com'])).to eq(cases.keys)
      expect(shown(cases, nested['other.example.com'])).to eq(['both', 'none of either'])
    end

    # (…an opaque origin parses to no URL, which no source matches: `*` too, where Firefox shows it)
    it 'matches no opaque ancestor' do
      cases = {'self' => ancestors("'self'"), 'any' => ancestors('*'), 'SAMEORIGIN' => options('SAMEORIGIN'), 'none of either' => {}}
      expect(shown(cases, ->(frames) { "<iframe sandbox='allow-scripts' srcdoc='#{CGI.escapeHTML(frames)}'></iframe>" })).to eq(['none of either'])
    end

    # (…HTML asks it of the document's origin, opaque here: both engines of the response's URL's)
    it "asks SAMEORIGIN of the response's URL, sandboxed or not" do
      cases = {'SAMEORIGIN' => options('SAMEORIGIN'), 'self' => ancestors("'self'")}
      expect(shown(cases, ->(frames) { frames.gsub('<iframe', "<iframe sandbox='allow-scripts'") })).to eq(cases.keys)
    end

    # (…an iframe's attribute alone: HTML has none for a frame, which Chrome 159 and Firefox 162 show in its own origin)
    it "reads no sandbox attribute of a frame element" do
      app = lambda {|env|
        next [200, {'content-type' => 'text/html'}, ['<script>top.shown = origin</script>']] if env['PATH_INFO'] == '/framed'

        [200, {'content-type' => 'text/html'}, ['<!doctype html><frameset cols="*"><frame sandbox="allow-scripts" src="/framed"></frameset>']]
      }
      session = simulated_session(app)
      session.visit '/'
      expect(session.evaluate_script('window.shown')).to eq('http://www.example.com')
    end

    it 'asks a page neither' do
      app     = ->(_env) { [200, {'content-type' => 'text/html', 'x-frame-options' => 'DENY', 'content-security-policy' => "frame-ancestors 'none'"}, ['<p>shown</p>']] }
      session = simulated_session(app)
      session.visit '/'
      expect(session).to have_css('p', text: 'shown')
    end

    it 'saves no download it refuses' do
      app = lambda {|env|
        next [200, {'content-type' => 'text/html'}, ['<!doctype html><iframe src="/file"></iframe>']] if env['PATH_INFO'] == '/'

        [200, {'content-type' => 'application/octet-stream', 'content-disposition' => 'attachment', 'x-frame-options' => 'DENY'}, ['x']]
      }
      session = simulated_session(app)
      session.visit '/'
      session.evaluate_async_script('setTimeout(arguments[0], 100)')
      expect(session.driver.browser.saved_downloads).to eq([])
    end
  end
end
