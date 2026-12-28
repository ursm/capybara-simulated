# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A `javascript:` URL frame's script runs in the frame's initial about:blank document (HTML "evaluate a javascript:
# URL"): its URL is about:blank, and its base URL its creator's, so a relative URL there resolves against the parent.
RSpec.describe 'a javascript: URL' do
  include PollUntil

  it 'runs in an about:blank document of its creator’s base URL' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        window.got = null;
        document.body.appendChild(document.createElement('iframe')).src =
          "javascript:parent.got = [document.URL, location.href, document.baseURI]";
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/dir/p.html'
    expect(poll_until { s.evaluate_script('window.got') }).to eq(['about:blank', 'about:blank', 'http://www.example.com/dir/p.html'])
  end

  # …and one navigated to a javascript: URL from a document it has runs it in THAT document (Chrome: a non-string result
  # leaves it, `A`; a string one replaces it at that document's URL, `JS2`), as no new document begins.
  it 'runs in the document a frame has, a string result replacing it at its URL' do
    app = lambda {|env|
      body = env['PATH_INFO'] == '/dir/a.html' ? '<!DOCTYPE html><meta charset="utf-8"><body>A' : <<~HTML
        <!DOCTYPE html><meta charset="utf-8"><body><iframe src="a.html"></iframe><script>
          window.got = [];
          const f = document.querySelector('iframe');
          f.onload = () => {
            f.onload = () => got.push([f.contentWindow.location.href, f.contentDocument.baseURI, f.contentDocument.body.textContent]);
            f.src = "javascript:parent.got.push([location.href, document.body.textContent]); void 0";
            setTimeout(() => { f.src = "javascript:'<p>JS2</p>'"; }, 50);
          };
        </script>
      HTML
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s = simulated_session(app)
    s.visit '/dir/p.html'
    a = 'http://www.example.com/dir/a.html'
    expect(poll_until { (g = s.evaluate_script('window.got')).size == 2 && g }).to eq([[a, 'A'], [a, a, 'JS2']])
  end

  # …and its container's document's `load` waits for it to run, and for the document its string makes: Chrome 159, Firefox
  # 162 (2026-12-25) — whether the frame's window was read before, as where nothing had made it.
  it "holds the container's document's load" do
    page = ->(script) { <<~HTML }
      <!DOCTYPE html><meta charset="utf-8">
      <script>
        window.L = [];
        document.addEventListener('DOMContentLoaded', () => L.push('dcl'));
        addEventListener('load', () => L.push(`load:${f.contentDocument.body.textContent}`));
      </script>
      <iframe id=f onload="L.push('frame')"></iframe><script>#{script}</script>
    HTML
    pages = {
      '/string' => %q{f.src = "javascript:'one'"},
      '/void'   => %q{f.src = "javascript:parent.L.push('run'); void 0"},
      '/throw'  => %q{f.src = "javascript:parent.L.push('run'); throw 1"},
      '/write'  => %q{f.src = "javascript:document.write('three'); document.close()"},
      '/again'  => %q{f.src = "javascript:document.write('three'); setTimeout(() => document.write(' four'), 20); setTimeout(() => document.close(), 40)"},
      '/read'   => %q{f.contentWindow.x = 1; f.src = "javascript:parent.L.push('run'); 'two'"}
    }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [page.(pages[env['PATH_INFO']])]] })
    log = pages.keys.to_h {|path|
      s.visit path
      poll_until { s.evaluate_script('L.some((entry) => entry.startsWith("load"))') }
      [path, s.evaluate_script('L')]
    }
    expect(log).to eq(
      '/string' => %w[frame dcl frame load:one],
      '/void'   => %w[frame dcl run load:],
      '/throw'  => %w[frame dcl run load:],
      '/write'  => %w[frame dcl frame load:three],
      '/again'  => ['frame', 'dcl', 'frame', 'load:three four'],
      '/read'   => %w[frame dcl run frame load:two]
    )
  end

  # …and the frame's own document's, where one navigates it as it loads: its `load`, and its container's, follow the script —
  # or never come where its string makes another document, whose `load` is the container's one. Chrome 159, Firefox 162
  # (2026-12-28).
  it "holds the load of the frame's document, which a string result never fires" do
    pages = {
      '/' => <<~HTML,
        <!DOCTYPE html><meta charset="utf-8">
        <script>window.L = []; addEventListener('load', () => L.push('top load'))</script>
        <iframe src="FRAME" onload="L.push('container load')"></iframe>
      HTML
      '/frame' => <<~HTML
        <!DOCTYPE html><meta charset="utf-8"><script>
          const L = parent.L;
          addEventListener('load', () => L.push('load'));
          const go = () => { location.href = URL_TO_RUN; L.push('set'); };
          PLACE
        </script>
      HTML
    }
    app = lambda {|env|
      place, url = env['QUERY_STRING'].split('&').map(&:to_sym)
      place      = {
        parse: 'go();',
        dcl:   "addEventListener('DOMContentLoaded', go);",
        timer: "setTimeout(() => L.push('timer'), 0); addEventListener('DOMContentLoaded', go);"
      }[place]
      url        = {void: %q{"javascript:L.push('run'); void 0"}, string: %q{"javascript:L.push('run'); 'made'"}}[url]
      body       = pages.fetch(env['PATH_INFO']).sub('FRAME', "/frame?#{env['QUERY_STRING']}").sub('URL_TO_RUN', url.to_s).sub('PLACE', place.to_s)
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s   = simulated_session(app)
    log = %w[parse dcl timer].product(%w[void string]).to_h {|asked|
      s.visit "/?#{asked.join('&')}"
      poll_until { s.evaluate_script(%q{L.includes('top load')}) }
      [asked.join(' '), s.evaluate_script('L')]
    }
    loads = ['container load', 'top load']
    expect(log).to eq(
      'parse void'   => ['set', 'run', 'load', *loads],
      'parse string' => ['set', 'run', *loads],
      'dcl void'     => ['set', 'run', 'load', *loads],
      'dcl string'   => ['set', 'run', *loads],
      'timer void'   => ['set', 'timer', 'run', 'load', *loads],
      'timer string' => ['set', 'timer', 'run', *loads]
    )
  end

  # Of frames inserted in one task, whatever their order: those made at a `javascript:` URL run it first, on a task queued as
  # they were inserted, then those of a `srcdoc` load, then those a network gives — and a zero timer set after them comes after
  # the scripts and ahead of the documents. Chrome 159, Firefox 162 (2026-12-28).
  it 'runs ahead of the documents of the frames inserted with it, a srcdoc’s ahead of a fetched one’s' do
    s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><script>parent.L?.push("src")</script>']] })
    make = <<~JS
      window.L = [];
      const make = (name, value) => {
        const frame = document.createElement('iframe');
        frame[name] = value;
        document.body.append(frame);
      };
      const src        = () => make('src', '/frame');
      const srcdoc     = () => make('srcdoc', '<script>parent.L.push("srcdoc")<\/script>');
      const javascript = () => make('src', 'javascript:parent.L.push("javascript"), void 0');
      const timer      = () => setTimeout(() => L.push('timer'), 0);
    JS
    ran = ->(*order) {
      s.visit '/'
      s.execute_script("#{make}; #{order.map {|name| "#{name}();" }.join}")
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      s.evaluate_script('L')
    }
    expect(ran.call('src', 'srcdoc', 'javascript')).to eq(%w[javascript srcdoc src])
    expect(ran.call('src', 'javascript')).to eq(%w[javascript src])
    expect(ran.call('javascript', 'srcdoc', 'src')).to eq(%w[javascript srcdoc src])
    expect(ran.call('src', 'srcdoc', 'javascript', 'timer')).to eq(%w[javascript timer srcdoc src])
    expect(ran.call('timer', 'javascript')).to eq(%w[timer javascript])
    # (…and as the page's `load` waits for them)
    frames = '<iframe src="/frame"></iframe><iframe srcdoc="<script>parent.L.push(`srcdoc`)</script>"></iframe>' \
             '<iframe src="javascript:parent.L.push(`javascript`), void 0"></iframe>'
    page   = '<!DOCTYPE html><meta charset="utf-8"><script>window.L = []; onload = () => L.push("load")</script>'
    s      = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page + frames : '<script>parent.L.push("src")</script>']] })
    s.visit '/'
    expect(s.evaluate_script('L')).to eq(%w[javascript srcdoc src load])
  end

  # …and a new frame given several in one task goes to the first whose result is a string, which is its document as the
  # next would run: Chrome 159, Firefox 162 (2026-12-25).
  it "keeps a new frame's first string result of several" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    a, b, none = %w[A B].map {|c| "javascript:parent.got.push('#{c}'), '<p>#{c}'" }.push("javascript:parent.got.push('none'), void 0")
    seen = ->(*steps) {
      s.visit '/'
      s.execute_script("window.got = []; const f = document.createElement('iframe'); #{steps.join(';')}")
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      s.evaluate_script("[got, document.querySelector('iframe').contentDocument.body.textContent]")
    }
    src = ->(url) { "f.src = #{url.to_json}" }
    expect(seen.call('document.body.append(f)', src[a], src[b])).to eq([['A'], 'A'])
    expect(seen.call(src[a], 'document.body.append(f)', src[b])).to eq([['A'], 'A'])
    expect(seen.call('document.body.append(f)', src[none], src[b])).to eq([%w[none B], 'B'])
    # (…one made of markup alike, its next by its `src` or its location; and one taken out and put back runs the last alone)
    s.visit '/'
    markup = "window.got = []; document.body.innerHTML = '<iframe id=f></iframe>'.replace('id', 'src=\"' + #{a.to_json}.replaceAll('\"', '') + '\" id')"
    [src[b], "f.contentWindow.location = #{b.to_json}"].each do |then_to|
      s.execute_script("#{markup}; #{then_to}")
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(s.evaluate_script('[got, f.contentDocument.body.textContent]')).to eq([['A'], 'A'])
    end
    expect(seen.call(src[a], 'document.body.append(f)', src[b], 'f.remove()', 'document.body.append(f)')).to eq([['B'], 'B'])
  end

  # …its source a classic script, as a `<script>`'s: a top-level `let` the global's wherever it sits, a `var` too, and a
  # lexical source's string result replacing the frame's document all the same (Chrome: `number` for each, from a link
  # of the top-level page; `LEX`).
  it 'runs its source as a classic script, its declarations global' do
    app = lambda {|env|
      body = case env['PATH_INFO']
             when '/a.html' then '<!DOCTYPE html><meta charset="utf-8"><body>A'
             else '<!DOCTYPE html><meta charset="utf-8"><a id=a href="javascript:document.title = \'t\'; let mx = 1; var vx = 2; void 0">a</a><iframe src="/a.html"></iframe>'
             end
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s = simulated_session(app)
    s.visit '/'
    s.find('#a').click
    expect(poll_until { (t = s.evaluate_script('[typeof mx, typeof vx]')) == %w[number number] && t }).to eq(%w[number number])
    s.execute_script(%q{document.querySelector('iframe').src = "javascript:let lx = 1; '<p>LEX</p>'"})
    expect(poll_until { (t = s.evaluate_script("document.querySelector('iframe').contentDocument.body.textContent")) == 'LEX' && t }).to eq('LEX')
  end

  # …and a window the page opened, its `location` set to one by the opener, evaluates it in ITS document — of the
  # opener's origin — rather than navigating to a URL of that text resolved as a relative one.
  it 'runs in the document of a window the page opened' do
    app = ->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/a.html' ? '<!DOCTYPE html><meta charset="utf-8"><body>A' : '<!DOCTYPE html><meta charset="utf-8"><body>main']] }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(%q{window.pop = open('/a.html'); setTimeout(() => { pop.location.href = "javascript:var popv = 7; void 0"; }, 50);})
    s.has_css?('#none', wait: 0.5)
    s.switch_to_window(s.windows.last)
    expect(poll_until { (t = s.evaluate_script('typeof popv')) == 'number' && t }).to eq('number')
    expect(s.current_url).to eq('http://www.example.com/a.html')
  end

  # …in the navigable a window open or a hyperlink's target chooses — a new window's about:blank, a named window's
  # document — not as a URL of its text, nor in the document that chose it (Chrome: `[wopen][named:…/a.html]`, and
  # `[link:…/a.html]` for the link).
  it 'runs in the window the window open steps or a link target choose' do
    app = ->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/a.html' ? '<!DOCTYPE html><meta charset="utf-8"><body>A' : '<!DOCTYPE html><meta charset="utf-8"><a id=l target=nm href="javascript:document.title += \'[link]\'; void 0">l</a>']] }
    s = simulated_session(app)
    s.visit '/'
    s.execute_script(%q{window.w1 = open("javascript:document.title = '[wopen]'; void 0"); window.nm = open('/a.html', 'nm');})
    s.has_css?('#none', wait: 0.3)
    expect(s.evaluate_script('[w1.location.href, w1.document.title]')).to eq(['about:blank', '[wopen]'])
    # (…`open('', 'nm')`'s window the one named so, which a javascript: URL's open does not replace)
    expect(s.evaluate_script(%q{open("javascript:document.title += '[named]'; void 0", 'nm') === nm})).to be(true)
    s.find('#l').click
    s.has_css?('#none', wait: 0.3)
    title = s.within_window(s.windows.last) { poll_until { (t = s.evaluate_script('document.title')) == '[named][link]' && t } }
    # (…the page's, `w1`'s and `nm`'s: the windows it opened, each a window of the session)
    expect([s.windows.size, title]).to eq([3, '[named][link]'])
  end

  # …and a throw in it reported as the document's, at line 1, column 1 where it carries no location of its own (Chrome:
  # a SyntaxError and a thrown 5 alike).
  it 'reports a throw in it as its document’s' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    s.visit '/e.html'
    s.execute_script(%q{window.errs = []; onerror = (m, f, l, c) => { errs.push([f, l, c]); }; location.href = 'javascript:)'; setTimeout(() => { location.href = 'javascript:throw 5'; }, 10);})
    expect(poll_until { (e = s.evaluate_script('errs')).size == 2 && e }).to eq([['http://www.example.com/e.html', 1, 1]] * 2)
  end

  # …and a link to a new window runs it only where it keeps its opener: a new window with none has an opaque origin
  # (Chrome: `target=_blank`, `rel=noopener` and `rel=noreferrer` request nothing; `rel=opener` does).
  it 'runs from a link in a new window only where the link keeps its opener' do
    hits = []
    links = %w[plain noopener noreferrer opener].map {|rel| %(<a id=#{rel} target=_blank rel=#{rel} href="javascript:fetch('/mark-#{rel}'); void 0">#{rel}</a>) }
    app = lambda {|env|
      hits << env['PATH_INFO'] if env['PATH_INFO'].start_with?('/mark-')
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{links.join}"]]
    }
    s = simulated_session(app)
    s.visit '/'
    %w[plain noopener noreferrer opener].each {|rel| s.find("##{rel}").click }
    poll_until { hits.include?('/mark-opener') }
    s.has_css?('#none', wait: 0.3)
    expect(hits).to eq(['/mark-opener'])
  end

  # A window's name chooses it again, one of this isolate's too (Chrome: `open('', 'br')` twice is one window, named).
  it 'reuses the window a name names' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    s.visit '/'
    expect(s.evaluate_script("(() => { const n0 = open('', 'br'); return [open('', 'br') === n0, n0.name]; })()")).to eq([true, 'br'])
  end

  # …and not where it is closed, nor one a document sandboxed against navigation may not navigate — but the one it opened
  # itself (Chrome: a closed `cw` gives a new window; a sandboxed frame's `open('', 'br')` a new one, not `br`, and its
  # own `mine` twice the same).
  it 'finds no closed window by name, and from a sandboxed document only the one it opened' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><iframe sandbox="allow-scripts allow-popups allow-same-origin" srcdoc="<p>f"></iframe>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.has_css?('iframe')
    got = s.evaluate_script(<<~JS)
      (() => {
        const p = open('', 'cw'); p.close(); const q = open('', 'cw');
        const br = open('', 'br'), w = document.querySelector('iframe').contentWindow;
        const r = w.open('', 'br'), a = w.open('', 'mine'), b = w.open('', 'mine');
        return [q === p, q.closed, r === null, r === br, a === b];
      })()
    JS
    expect(got).to eq([false, false, false, false, true])
  end
end
