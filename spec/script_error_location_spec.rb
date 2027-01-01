# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# An exception an external script throws is reported at its script's URL, resolved — the file an `ErrorEvent` names
# (Chrome: `http://…/js/a.js`) — at the line and column of its own frame, whatever a page named the function it threw
# from, however large the script; and an asynchronous script that never calls back is a timeout, not a nil answer.
RSpec.describe 'script error locations' do
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/js/a.js'
        [200, {'content-type' => 'text/javascript'}, ["var f = { ['a(b']() { throw new Error('x'); } };\nf['a(b']();\n"]]
      when '/js/big.js', '/js/big-syntax.js'
        # Past the bytecode cache's 64 KB threshold, so it runs by the cached path rather than an eval.
        tail = env['PATH_INFO'] == '/js/big.js' ? "throw window.bigError = new Error('big');\n" : "var = ;\n"
        [200, {'content-type' => 'text/javascript'}, ["var pad = 0;\n#{'// pad' * 12_000}\n#{tail}"]]
      when '/big'
        page = <<~HTML
          <!DOCTYPE html><meta charset="utf-8">
          <script>
            window.seen = [];
            addEventListener('error', (e) => {
              seen.push([e.filename, e.lineno, e.error?.name, e.error === window.bigError || e.error === window.lexicalError]);
            });
          </script>
          <script src="js/big.js"></script>
          <script src="js/big-syntax.js"></script>
          <script>const lexical = 1; throw window.lexicalError = new TypeError('lexical');</script>
        HTML
        [200, {'content-type' => 'text/html'}, [page]]
      else
        page = <<~HTML
          <!DOCTYPE html><meta charset="utf-8">
          <script>window.seen = null; addEventListener('error', (e) => { seen = [e.filename, e.lineno, e.colno]; });</script>
          <script src="js/a.js"></script>
        HTML
        [200, {'content-type' => 'text/html'}, [page]]
      end
    }
  }

  it 'reports an external script’s exception at its resolved URL and its own frame' do
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script('seen')).to eq(['http://www.example.com/js/a.js', 1, 29])
  end

  # (Chrome, Firefox: the document's line, a syntax error's and an error's stack too)
  it 'reports an inline module’s exception at the line of its document' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <script>window.seen = []; addEventListener('error', (e) => seen.push([e.lineno, e.error.name, /:(\\d+):\\d+/.exec(e.error.stack)?.[1]]))</script>
      <script type="module">
        const here = 1;
        missing();
      </script>

      <script type="module">let twice;
        let twice;</script>
    HTML
    s.visit '/'
    expect(s.evaluate_script('seen').sort).to eq([[5, 'ReferenceError', '5'], [9, 'SyntaxError', nil]])
  end

  it 'reports a large external script’s exception and syntax error, and a lexical one’s, as a small one’s' do
    s = simulated_session(app)
    s.visit '/big'
    big, syntax, lexical = s.evaluate_script('seen')
    # (…the value the script threw, as the error a small one reports is: not a copy the driver made of its text)
    expect(big).to eq(['http://www.example.com/js/big.js', 3, 'Error', true])
    # (…a parse error at the place in its text that did not compile: the engine's message, not a stack frame)
    expect(syntax[0, 3]).to eq(['http://www.example.com/js/big-syntax.js', 3, 'SyntaxError'])
    # …and one that opens with a lexical declaration, run as every small script is: a classic Script of the realm
    expect(lexical).to eq(['http://www.example.com/big', 10, 'TypeError', true])
  end

  # …and an inline script's at the line of its document, counted from where the parser began its text (Chrome: 6 and 3
  # below) — one a script inserted, from its own first line. (The column on its first line is its own, not past its
  # start tag: the tokenizer counts no columns.)
  it 'reports an inline script’s exception at its document’s line' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; onerror = (m, f, l, c) => { seen.push([l, c]); };</script>
      <p>a</p>

      <script>
        null.x;
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script("const s = document.createElement('script'); s.text = '\\n\\nnull.z'; document.body.append(s)")
    expect(s.evaluate_script('seen')).to eq([[6, 8], [3, 6]])
  end

  # A value that is no Error has the place it was thrown at, whatever called the code that threw it (Chrome 159 and
  # Firefox 162: these lines, and these columns but where a string timer is, Firefox's counted from the line that set it).
  it 'reports where a primitive was thrown' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><button id="b">b</button>
      <script>
        window.seen = {};
        addEventListener('error', (e) => { seen[String(e.error)] = [e.filename, e.lineno, e.colno]; e.preventDefault(); });
        b.addEventListener('click', () => {
          throw 'listener';
        });
        b.click();
        b.addEventListener('focus', { handleEvent() { throw 5; } });
        b.focus();
        queueMicrotask(() => { throw 'microtask'; });
        const inner = () => { throw null; };
        setTimeout(() => { inner(); });
        setTimeout('throw "string"');
        setTimeout(() => { try { throw 'first'; } catch (e) { throw e; } });
        requestAnimationFrame(() => { throw undefined; });
        new MutationObserver(() => { throw 'observer'; }).observe(b, { attributes: true });
        b.title = 'x';
        customElements.define('x-y', class extends HTMLElement { connectedCallback() { throw 'reaction'; } });
        document.body.append(document.createElement('x-y'));
        const s = document.createElement('script');
        s.textContent = '\\nthrow "script"';
        document.body.append(s);
        b.addEventListener('blur', { get handleEvent() { throw 'getter'; } });
        b.blur();
        customElements.define('x-z', class extends HTMLElement { constructor() { super(); throw 'constructor'; } });
        document.createElement('x-z');
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(poll_until { s.evaluate_script('Object.keys(seen).length') == 12 }).to be(true)
    seen = s.evaluate_script('seen')
    expect(seen.values.map(&:first).uniq).to eq(['http://www.example.com/'])
    expect(seen.transform_values {|at| at.drop(1) }).to eq(
      'listener'    => [6, 5],
      '5'           => [9, 49],
      'microtask'   => [11, 26],
      'null'        => [12, 25],
      'string'      => [1, 1],
      'first'       => [15, 57],
      'undefined'   => [16, 33],
      'observer'    => [17, 32],
      'reaction'    => [19, 82],
      'script'      => [2, 1],
      'getter'      => [24, 52],
      'constructor' => [27, 12]
    )
  end

  # …what is no Error of a constructor the parser runs has none (Chrome and Firefox).
  it 'tells no place of a primitive a constructor the parser runs throws' do
    page = <<~HTML
      <!DOCTYPE html><script>
        seen = [];
        onerror = (message, file, line) => { seen.push([message, line]) };
        customElements.define('x-y', class extends HTMLElement { constructor() { super(); throw 'made'; } });
      </script><x-y></x-y>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('seen')).to eq([['Uncaught made', 0]])
  end

  # …the lines `document.write` put in none of the document's (Chrome, Firefox: 6 below), and a script of a fragment
  # counted from its own first line, whatever the markup before it (Chrome, Firefox: 3)
  it 'counts no written line, nor a fragment’s, as the document’s' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; onerror = (m, f, l) => { seen.push(l); };</script>
      <script>document.write('<p>\\n\\n\\n</p>')</script>
      <p>x</p>
      <p>y</p>
      <script>null.a</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script(<<~JS)
      const r = document.createRange();
      r.selectNodeContents(document.body);
      document.body.append(r.createContextualFragment('<p>\\n\\n</p><script>\\n\\nnull.b</script>'));
    JS
    expect(s.evaluate_script('seen')).to eq([6, 3])
  end

  # …and a small script's text that does not compile where it stopped, its document's line and its own column; one
  # inserted at its own line; a SyntaxError the script threw as it ran where it threw it (Chrome: 6:10, 2:7)
  it 'reports a small script’s syntax error where its text stopped' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; onerror = (m, f, l, c, e) => { seen.push([l, c, e.name]); };</script>

      <script>
        x = 1;
           var = ;
      </script>
      <script>window.thrown = new SyntaxError('ran'); throw thrown;</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script("const s = document.createElement('script'); s.text = '\\n  foo bar'; document.body.append(s)")
    expect(s.evaluate_script('seen')).to eq([[6, 10, 'SyntaxError'], [8, 17, 'SyntaxError'], [2, 7, 'SyntaxError']])
  end

  # …nor the parser's line to an empty script it made, its text given later: that text the parser's no more than an
  # inserted script's is, counted from its own first line (Chrome: 3)
  it 'counts a parser script’s later text from its own first line' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; onerror = (m, f, l) => { seen.push(l); };</script>
      <p>x</p>

      <script id="s"></script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script("document.getElementById('s').textContent = '\\n\\nnull.c'")
    expect(s.evaluate_script('seen')).to eq([3])
  end

  # …and so to one the parser made inert — a template's, inserted from its content — or of a type that runs nothing,
  # which then runs as its type is taken away and it is inserted again: neither ran by the parser, each counted from its
  # own first line (Chrome: 3, 3)
  it 'counts a parser script run by its insertion from its own first line' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; onerror = (m, f, l) => { seen.push(l); };</script>
      <p>x</p>

      <template id="t"><script>

null.c</script></template>
      <script id="u" type="text/x-foo">

null.d</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script(<<~JS)
      document.body.append(document.getElementById('t').content);
      const u = document.getElementById('u');
      u.removeAttribute('type');
      u.remove();
      document.body.append(u);
    JS
    expect(s.evaluate_script('seen')).to eq([3, 3])
  end

  # …and what a script threw reported as thrown, asked for no more than its text — a revoked proxy, an Error whose
  # `name` throws, the page's own `SyntaxError` replaced, a `toString` called once (Chrome, but for the proxy: `Uncaught null`)
  it 'asks nothing of what a script threw but its text' do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; window.calls = 0; onerror = (m, f, l, c, e) => { seen.push([m, e]); };</script>
      <script>var r = Proxy.revocable({}, {}); r.revoke(); window.revoked = r.proxy; throw revoked;</script>
      <script>var e = new Error('x'); Object.defineProperty(e, 'name', {get() { throw 2; }}); throw e;</script>
      <script>SyntaxError = 1;</script>
      <script>throw 2;</script>
      <script>throw {toString() { calls++; return 'side'; }};</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    got = s.evaluate_script('[seen[0][1] === revoked, seen.map(([m]) => m), calls]')
    expect(got).to eq([true, ['Uncaught exception', 'Uncaught x', 'Uncaught 2', 'Uncaught side'], 1])
  end

  # …and an Error whose `stack` getter throws is reported all the same, at where it was thrown: a browser's report
  # consults no page getter.
  it 'reports an exception whose stack getter throws' do
    page = <<~HTML
      <!DOCTYPE html><script>window.seen = []; onerror = (m, f, l, c, e) => { seen.push([m, l, c, !!e]); };</script>
      <script>const e = new Error('x'); Object.defineProperty(e, 'stack', {get() { throw 1 }}); throw e;</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('seen')).to eq([['Uncaught Error: x', 2, 11, true]])
  end

  # …at its document's URL as it ran, not that of another whose inline script has the same text.
  it 'reports an inline script’s exception at the URL its own document had as it ran' do
    page = lambda {|env|
      body = env['PATH_INFO'] == '/' ? '<script>seen = []</script><iframe src="/f1"></iframe><iframe src="/f2"></iframe>' : <<~HTML
        <script>setTimeout(() => { throw new Error('late') }, 50); onerror = (m, file) => { top.seen.push(new URL(file).pathname) }; history.replaceState(null, '', '/after')</script>
      HTML
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html>#{body}"]]
    }
    s = simulated_session(page)
    s.visit '/'
    s.evaluate_async_script('setTimeout(arguments[0], 200)')
    expect(s.evaluate_script('seen')).to eq(['/f1', '/f2'])
  end

  it 'raises a script timeout where an asynchronous script never calls back' do
    s = simulated_session(app)
    s.visit '/'
    Capybara.using_wait_time(0.2) do
      expect { s.evaluate_async_script('/* no callback */') }.to raise_error(Capybara::Simulated::ScriptTimeoutError)
    end
  end

  # An event handler content attribute's error is where its text is in the document (HTML: "the location where the script
  # body originated"), its syntax error too. Chrome 159 counts the lines of the text from where the parser is as the
  # attribute is set, the end of its start tag or of the running script, 3, 3, 8, 12 and 12, and Firefox 162 from the
  # attribute's own first line, 1, 1, 3, 1 and 1, with the columns below.
  it 'reports an event handler attribute’s error at its line of the document' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <script>window.seen = []; onerror = (m, f, l, c, e) => { seen.push([new URL(f).pathname, l, c]); };</script>
      <p id="one" onclick="1; nope()">x</p><p id="syntax" onclick="1; 2 3">x</p>
      <p id="broken" onclick="

        nope()">x</p>
      <p id="set">x</p>
      <script>
        document.getElementById('set').setAttribute('onclick', 'nope()'); document.getElementById('set').insertAdjacentHTML('beforeend', '<b onclick="nope()"></b>');
        for (const id of ['one', 'syntax', 'broken', 'set']) document.getElementById(id).dispatchEvent(new Event('click'));
        document.querySelector('b').dispatchEvent(new Event('click'));
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s.evaluate_script('seen')).to eq([['/', 3, 4], ['/', 3, 6], ['/', 6, 3], ['/', 9, 1], ['/', 9, 1]])
  end
end
