# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The parser pause (HTML "An end tag whose tag name is 'script'", the pending parsing-blocking script): a script
# `document.write` wrote that is not ready at its end tag — an external one, an inline one a style sheet blocks — does
# not run inside `write`. The parser stays paused, `write` returns to the script that called it, and the pending script
# runs from the event loop once it is ready, the parse going on behind it. It used to be fetched and run synchronously
# inside `write`. Every expectation is Chrome's and Firefox's (csim-bench pp15, the probe each names), but where the two
# part and the spec says which.
RSpec.describe 'a script document.write wrote that is not ready' do
  PARSER_PAUSE_HEAD = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><title>t</title><body><script>
    window.L = [];
    const S = '<scr' + 'ipt', E = '</scr' + 'ipt>';
    const ext = (n, a = '') => S + ' ' + a + ' src="/log/' + n + '.js">' + E;
    const slow = (ms, n, a = '') => S + ' ' + a + ' src="/slow/' + ms + '/log/' + n + '.js">' + E;
    const inl = (n) => S + '>parent.L.push("' + n + '")' + E;
    function frame() { const f = document.createElement('iframe'); document.body.append(f); return f; }
    </script>
  HTML
  PARSER_PAUSE_FILES = {
    '/wr.js'  => %q{parent.L.push('wr'); document.write('<scr' + 'ipt src="/log/e2.js"></scr' + 'ipt><scr' + 'ipt>parent.L.push("inl-w")</scr' + 'ipt>X'); parent.L.push('wr-after');},
    '/cur.js' => %q{parent.L.push('ext:' + document.currentScript.id);},
    '/lv2.js' => %q{parent.L.push('A'); document.write('<link rel=stylesheet href="/slow/200/css/l.css"><scr' + 'ipt>parent.L.push("i")</scr' + 'ipt>x'); parent.L.push('A-after:' + document.body.lastChild.nodeName);}
  }.freeze

  PARSER_PAUSE_SELF_OPEN = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><body>orig<script>
    window.onload = () => {
      parent.L.push('fw-load'); document.open();
      document.write('opened<scr' + 'ipt src="/slow/50/log/so.js"></scr' + 'ipt>'); document.close();
    };
    </script>
  HTML

  PARSER_PAUSE_SELF_OPEN_TWICE = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><body>orig<script>
    window.onload = () => {
      parent.L.push('fw-load1'); document.open(); document.write('opened'); document.close();
      setTimeout(() => {
        document.open(); window.onload = () => parent.L.push('fw-load3');
        document.write('again'); document.close(); parent.L.push('reclosed');
      }, 200);
    };
    </script>
  HTML

  # The page `body` (a script's source, or markup where it begins with one) run, and the log it left once `done` is set.
  def log_of(body)
    markup = body.start_with?('<') ? body : "<script>#{body}</script>"
    app = lambda {|env|
      path = env['PATH_INFO']
      if (m = path.match(%r{\A/slow/(\d+)(/.*)\z}))
        sleep(m[1].to_i / 1000.0)
        path = m[2]
      end
      case path
      when %r{\A/log/([\w-]+)\.js\z} then [200, {'content-type' => 'text/javascript'}, ["(window.L || parent.L).push(#{Regexp.last_match(1).dump});"]]
      when %r{\A/css/} then [200, {'content-type' => 'text/css'}, ['']]
      when '/imp.css' then [200, {'content-type' => 'text/css'}, ['@import "/slow/300/css/i.css";']]
      when '/' then [200, {'content-type' => 'text/html'}, [PARSER_PAUSE_HEAD + markup]]
      when '/selfopen.html' then [200, {'content-type' => 'text/html'}, [PARSER_PAUSE_SELF_OPEN]]
      when '/selfopen2.html' then [200, {'content-type' => 'text/html'}, [PARSER_PAUSE_SELF_OPEN_TWICE]]
      else PARSER_PAUSE_FILES.key?(path) ? [200, {'content-type' => 'text/javascript'}, [PARSER_PAUSE_FILES[path]]] : [404, {}, ['']]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s).to have_no_css('html:not([data-done])', visible: :all, wait: 10)
    s.evaluate_script('L.join(" ")')
  end
  PARSER_PAUSE_DONE = 'document.documentElement.dataset.done = 1'

  # pp15 `p01_basic`, `p24_timer_order`, `p31_parent_load`: a zero timer set before or after the write runs first, and the
  # parent's load waits for the written frame's.
  it 'runs after write and close have returned, from the event loop' do
    expect(log_of(<<~JS)).to eq('w c micro t0-before t0-after ext inl fload load')
      window.onload = () => { L.push('load'); #{PARSER_PAUSE_DONE} };
      const f = frame(), d = f.contentDocument;
      f.onload = () => L.push('fload');
      setTimeout(() => L.push('t0-before'));
      d.write(ext('ext') + inl('inl')); L.push('w'); d.close(); L.push('c');
      Promise.resolve().then(() => L.push('micro')); setTimeout(() => L.push('t0-after'));
    JS
  end

  # pp15 `p09_partial`, `p05_close_events`: nothing past the pending script is tokenized, and the document closed
  # meanwhile is loading until the script has run and the parse reached its end.
  it 'leaves what follows it unparsed, and the document loading, until it has run' do
    expect(log_of(<<~JS)).to eq('w:a:false:loading c:loading t50:loading ext inl frame-load:complete end:ab')
      const f = frame(), d = f.contentDocument;
      f.onload = () => L.push('frame-load:' + d.readyState);
      d.write('a' + slow(150, 'ext') + 'b<p id=p></p>' + inl('inl'));
      L.push('w:' + d.body.textContent + ':' + !!d.getElementById('p') + ':' + d.readyState);
      d.close(); L.push('c:' + d.readyState);
      setTimeout(() => L.push('t50:' + d.readyState), 50);
      setTimeout(() => { L.push('end:' + d.body.firstChild.data + d.getElementById('p').previousSibling.data); #{PARSER_PAUSE_DONE} }, 500);
    JS
  end

  # pp15 `p03_nested`: a further write only inserts while a script is pending.
  it 'only inserts what further writes write while it is pending' do
    expect(log_of(<<~JS)).to eq('w1 w2:nobody c e1 i2 e2 body:AB')
      const f = frame(), d = f.contentDocument;
      d.write(ext('e1') + 'A'); L.push('w1');
      d.write(inl('i2') + ext('e2') + 'B'); L.push('w2:' + (d.body ? 'body' : 'nobody'));
      d.close(); L.push('c');
      setTimeout(() => { L.push('body:' + [...d.body.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join('')); #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # pp15 `p04_selfwrite`: the paused script's own write is at its insertion point, and what it wrote that is not ready
  # runs as it returns — before the rest of what the first write wrote.
  it 'lets the script it paused for write at its own insertion point' do
    expect(log_of(<<~JS)).to eq('w c wr wr-after e2 inl-w after')
      const f = frame(), d = f.contentDocument;
      d.write(S + ' src="/wr.js">' + E + inl('after') + 'T'); L.push('w'); d.close(); L.push('c');
      setTimeout(() => { #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # pp15 `p06_inline`: an inline script is ready as its end tag comes, and runs inside `write`.
  it 'runs an inline script inside write still' do
    expect(log_of(<<~JS)).to eq('i1 i2 w c')
      const f = frame(), d = f.contentDocument;
      d.write(inl('i1') + 'x' + inl('i2')); L.push('w'); d.close(); L.push('c'); #{PARSER_PAUSE_DONE};
    JS
  end

  # pp15 `p08_sheet_inline`: Chrome, and HTML's "has a style sheet that is blocking scripts" (Firefox runs it at once).
  it 'pauses for an inline script a style sheet blocks' do
    expect(log_of(<<~JS)).to eq('w:nobody c t50 inl body:tail')
      const f = frame(), d = f.contentDocument;
      d.write('<link rel=stylesheet href="/slow/200/css/a.css">' + inl('inl') + 'tail');
      L.push('w:' + (d.body ? d.body.textContent : 'nobody')); d.close(); L.push('c');
      setTimeout(() => L.push('t50'), 50); setTimeout(() => { L.push('body:' + d.body.textContent); #{PARSER_PAUSE_DONE} }, 500);
    JS
  end

  # pp15 `p16_at_script_sheet`: …but not one a script the parser runs wrote, prepared at script nesting level two: HTML
  # "prepare the script element" makes the pending parsing-blocking script of it only where "the script nesting level is
  # not greater than one", and has it run otherwise, "even if other scripts are already executing". Firefox; Chrome holds
  # it until the writer has returned (`w:LINK i next`).
  it 'runs a sheet-blocked inline script a parser-run script wrote inside that write' do
    expect(log_of(<<~HTML)).to eq('i w:#text next')
      <script>document.write('<link rel=stylesheet href="/slow/200/css/b.css">' + S + '>L.push("i")' + E + 'x'); L.push('w:' + document.body.lastChild.nodeName);</script>
      <script>L.push('next'); #{PARSER_PAUSE_DONE};</script>
    HTML
  end

  # pp15 `p10_timer_self`: a task's write into its own, loaded document — its script nesting level zero.
  it "pauses a timer's write into its own document" do
    expect(log_of(<<~JS)).to eq('w c:loading ext inl')
      setTimeout(() => {
        document.write(S + ' src="/log/ext.js">' + E + S + '>L.push("inl")' + E); L.push('w');
        document.close(); L.push('c:' + document.readyState);
        setTimeout(() => { #{PARSER_PAUSE_DONE} }, 300);
      }, 0);
    JS
  end

  # pp15 `p07_async_defer`, `p18_module`: "the end" `close()` reaches waits for its deferred scripts from a task.
  it 'runs the deferred scripts of a written document after close has returned' do
    expect(log_of(<<~JS)).to eq('inl w c t0 d m a')
      const f = frame(), d = f.contentDocument;
      d.write(slow(100, 'a', 'async') + ext('d', 'defer') + S + ' type=module src="/log/m.js">' + E + inl('inl')); L.push('w');
      d.close(); L.push('c'); setTimeout(() => L.push('t0')); setTimeout(() => { #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # pp15 `p17_two_frames`: each paused parser goes on as its own script lands, whichever was written first.
  it 'resumes two paused parsers each as its script lands' do
    expect(log_of(<<~JS)).to eq('w B bi t200 A ai')
      const a = frame(), b = frame();
      a.contentDocument.write(slow(300, 'A') + inl('ai')); b.contentDocument.write(slow(100, 'B') + inl('bi')); L.push('w');
      a.contentDocument.close(); b.contentDocument.close();
      setTimeout(() => L.push('t200'), 200); setTimeout(() => { #{PARSER_PAUSE_DONE} }, 600);
    JS
  end

  # pp15 `p14_open_paused`, `p28_stop`, `p20_remove`: a document opened anew, stopped, or gone runs it no more.
  it 'never runs it once the document is opened anew, stopped or removed' do
    expect(log_of(<<~JS)).to eq('w o new c stop:complete removed body:fresh')
      const f = frame(), d = f.contentDocument;
      d.write(slow(100, 'ext1') + inl('inl1') + 'old'); L.push('w');
      d.open(); L.push('o'); d.write(inl('new') + 'fresh'); d.close(); L.push('c');
      const g = frame(); g.contentDocument.write(slow(100, 'ext2') + inl('inl2')); g.contentWindow.stop(); L.push('stop:' + g.contentDocument.readyState);
      const h = frame(); h.contentDocument.write(slow(100, 'ext3') + inl('inl3')); h.remove(); L.push('removed');
      setTimeout(() => { L.push('body:' + d.body.textContent); #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # pp15 `p22_write_after_close`: the insertion point is defined until the parse reaches its end, so a write after
  # `close()` goes in before the end of the input (Firefox, HTML's document write steps; Chrome opens the document anew).
  it 'takes a write after close at the insertion point while it is pending' do
    expect(log_of(<<~JS)).to eq('c:loading w2:nobody ext i2 end:AB:complete')
      const f = frame(), d = f.contentDocument;
      d.write(slow(100, 'ext') + 'A'); d.close(); L.push('c:' + d.readyState);
      d.write('B' + inl('i2')); L.push('w2:' + (d.body ? 'body' : 'nobody'));
      setTimeout(() => { L.push('end:' + d.body.firstChild.data + ':' + d.readyState); #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # pp15 `p21_current`, `p23_error`: it runs as the parser's script — `currentScript` it — and one that fails fires `error`.
  it 'runs it as the current script, and fires error for one that fails' do
    expect(log_of(<<~JS)).to eq('w:null ext:x err inl:y')
      const f = frame(), d = f.contentDocument;
      d.write(S + ' id=x src="/cur.js">' + E + S + ' src="/nope.js" onerror="parent.L.push(\\'err\\')">' + E + S + ' id=y>parent.L.push("inl:" + document.currentScript.id)' + E);
      L.push('w:' + (d.currentScript && d.currentScript.id)); d.close(); setTimeout(() => { #{PARSER_PAUSE_DONE} }, 400);
    JS
  end

  # rvpp `y02_level2_in_created`: …an inline script the paused script's own write wrote, a sheet blocking scripts or
  # none, runs inside that write (script nesting level two) — Chrome and Firefox.
  it 'runs an inline script the script it paused for wrote inside that write' do
    expect(log_of(<<~JS)).to eq('w A i A-after:#text after')
      const f = frame(), d = f.contentDocument;
      d.write(S + ' src="/lv2.js">' + E + inl('after')); L.push('w'); d.close(); setTimeout(() => { #{PARSER_PAUSE_DONE} }, 500);
    JS
  end

  # rvpp `r04_import_sheet`, `r07_import_stale2`: a sheet's `@import` is learnt only as the sheet's own load task runs, so
  # the task a paused parser goes on from can come before its script is ready: it queues the next and stays paused — the
  # writes of the tasks that run meanwhile only insert, their scripts run in document order, and the document still loads
  # (the parser spun in that task instead: a later write's script ran first, and its stale task left the parser paused for
  # ever). Chrome and Firefox `w1 w2:nobody A … B w3:ab C`.
  it 'stays paused, later writes only inserting, where its task comes before the script is ready' do
    expect(log_of(<<~JS)).to eq('w1 w2:nobody A t450 B w3:ab C c:interactive fload end:abc:complete')
      const f = frame(), d = f.contentDocument, text = () => (d.body ? d.body.textContent : 'nobody');
      f.onload = () => L.push('fload');
      d.write('<link rel=stylesheet href="/imp.css">' + ext('A') + 'a'); L.push('w1');
      setTimeout(() => { d.write(slow(300, 'B') + 'b'); L.push('w2:' + text()) }, 100);
      setTimeout(() => L.push('t450'), 450);
      setTimeout(() => { d.write(slow(50, 'C') + 'c'); L.push('w3:' + text()) }, 800);
      setTimeout(() => { d.close(); L.push('c:' + d.readyState) }, 1000);
      setTimeout(() => { L.push('end:' + text() + ':' + d.readyState); #{PARSER_PAUSE_DONE} }, 1300);
    JS
  end

  # rvpp `q04_open_noclose_parent`: a frame's document opened holds its parent's load until it is closed or its frame
  # removed — Chrome 159 and Firefox 162, where HTML has "The document open steps do not affect whether a Document is ready
  # for post-load tasks or completely loaded" — but one opened as its container's load is fired (Chrome; Firefox holds it).
  {
    'it is closed'         => ['d.close()', 'w t200:interactive:loading fload load t400:complete:complete'],
    'its frame is removed' => ['f.remove()', 'w t200:interactive:loading load t400:complete:loading']
  }.each do |how, (done, log)|
    it "holds the parent's load until #{how}" do
      expect(log_of(<<~JS)).to eq(log)
        window.onload = () => L.push('load');
        const f = frame(), d = f.contentDocument;
        f.onload = () => L.push('fload');
        d.open(); d.write('x'); L.push('w');
        setTimeout(() => { L.push('t200:' + document.readyState + ':' + d.readyState); #{done}; }, 200);
        setTimeout(() => { L.push('t400:' + document.readyState + ':' + d.readyState); #{PARSER_PAUSE_DONE} }, 400);
      JS
    end
  end

  # (…by a microtask of its listener too, the event not over till those have run; and written and closed there, the
  # container has no second load: Chrome, Firefox)
  it "holds no load, and fires no second one, for one opened by a microtask of its container's load" do
    expect(log_of(<<~HTML)).to eq('fload load end:complete:loading:1')
      <iframe id=fr src="/selfopen.html"></iframe><iframe id=closed src="/selfopen.html"></iframe><script>
      window.onload = () => L.push('load');
      const f = document.getElementById('fr'), c = document.getElementById('closed');
      let n = 0;
      f.onload = async () => { f.onload = null; for (let i = 0; i < 3; i++) await 0; f.contentDocument.open(); f.contentDocument.write('zz'); };
      c.onload = async () => { n++; if (n > 1) return; await 0; const d = c.contentDocument; d.open(); d.write('zz'); d.close(); L.length = 0; L.push('fload'); };
      setTimeout(() => { L.push(['end', document.readyState, f.contentDocument.readyState, n].join(':')); #{PARSER_PAUSE_DONE} }, 400);
      </script>
    HTML
  end

  it "holds no load for one opened as its container's load is fired" do
    expect(log_of(<<~HTML)).to eq('opened load end:complete:loading')
      <iframe id=fr src="/selfopen.html"></iframe><script>
      window.onload = () => L.push('load');
      const f = document.getElementById('fr');
      f.onload = () => { f.onload = null; f.contentDocument.open(); f.contentDocument.write('zz'); L.length = 0; L.push('opened'); };
      setTimeout(() => { L.push('end:' + document.readyState + ':' + f.contentDocument.readyState); #{PARSER_PAUSE_DONE} }, 400);
      </script>
    HTML
  end

  # rvpp `q22_onload_write`: a document opened and closed inside its window's `load` handler fires no second `load`
  # (Chrome and Firefox; HTML's "the end" states no condition, and asserts a page not showing).
  it 'fires no second load for a document opened in its own load handler' do
    expect(log_of(<<~JS)).to eq('w c:loading ext inl:loading end:complete')
      window.onload = () => {
        document.write(S + ' src="/log/ext.js">' + E + S + '>L.push("inl:" + document.readyState)' + E); L.push('w');
        document.close(); L.push('c:' + document.readyState);
        window.onload = () => L.push('load2');
        setTimeout(() => { L.push('end:' + document.readyState); #{PARSER_PAUSE_DONE} }, 300);
      };
    JS
  end

  # rvpp `z01_paused_noclose_parent`: …and past the script the parser paused for (Chrome and Firefox).
  it "holds the parent's load past the script it paused for, the document not closed" do
    expect(log_of(<<~JS)).to eq('w ext t300:interactive:loading')
      window.onload = () => L.push('load');
      const f = frame(), d = f.contentDocument;
      d.write(slow(100, 'ext') + 'x'); L.push('w');
      setTimeout(() => { L.push('t300:' + document.readyState + ':' + d.readyState); #{PARSER_PAUSE_DONE} }, 300);
    JS
  end

  # rvpp `z10_rsc_open`: …but one opened in a `readystatechange` handler, before the `load` is fired, has a load of its own
  # (Firefox, and HTML's steps as they stand; Chrome fires neither).
  it 'fires the load of a document opened as its readiness became complete' do
    expect(log_of(<<~JS)).to eq('rsc load2 rs2:complete load2 end:complete')
      document.addEventListener('readystatechange', () => {
        if (document.readyState !== 'complete' || window.X) return;
        window.X = 1; L.push('rsc');
        document.open(); document.write('x'); document.close();
        window.onload = () => L.push('load2');
        document.addEventListener('readystatechange', () => L.push('rs2:' + document.readyState));
        setTimeout(() => { L.push('end:' + document.readyState); #{PARSER_PAUSE_DONE} }, 300);
      });
    JS
  end

  # rvpp `z13_frame_onload_opens_frame_doc_from_frame`: a frame whose own load handler opens it and writes a script has
  # its element's `load` fired for the document that loaded — before that script runs, and once (Chrome and Firefox).
  it "fires a frame's load once, before the script its own load handler wrote runs" do
    expect(log_of(<<~HTML)).to eq('fw-load fload so end:complete:opened')
      <iframe id=fr src="/selfopen.html"></iframe><script>
      const f = document.getElementById('fr'); f.onload = () => L.push('fload');
      setTimeout(() => { L.push('end:' + f.contentDocument.readyState + ':' + f.contentDocument.body.textContent); #{PARSER_PAUSE_DONE} }, 400);
      </script>
    HTML
  end

  # rvpp `k01_self_open_then_later`, `k02_parent_reopens_after_self`: …the load of what THAT open wrote alone — a later
  # open of the document, its own timer's or its parent's, has its load at the window and at the frame again (Chrome and
  # Firefox, which differ in where `reclosed` comes).
  it "fires a frame's load again for a later open than the one in its load handler" do
    expect(log_of(<<~HTML)).to eq('fw-load1 fload1 reclosed fw-load3 fload2 end:complete:again')
      <iframe id=fr src="/selfopen2.html"></iframe><script>
      const f = document.getElementById('fr'); let n = 0; f.onload = () => L.push('fload' + (++n));
      setTimeout(() => { L.push('end:' + f.contentDocument.readyState + ':' + f.contentDocument.body.textContent); #{PARSER_PAUSE_DONE} }, 500);
      </script>
    HTML
    expect(log_of(<<~HTML)).to eq('fw-load fload1 so pc fload2 end:complete:p')
      <iframe id=fr src="/selfopen.html"></iframe><script>
      const f = document.getElementById('fr'); let n = 0; f.onload = () => L.push('fload' + (++n));
      setTimeout(() => { const d = f.contentDocument; d.open(); d.write('p'); d.close(); L.push('pc') }, 300);
      setTimeout(() => { L.push('end:' + f.contentDocument.readyState + ':' + f.contentDocument.body.textContent); #{PARSER_PAUSE_DONE} }, 600);
      </script>
    HTML
  end

  # …and what a MutationObserver writes as the parser pops a `<script>` takes the document's place before that is run: the microtask
  # checkpoint at a script's end tag, before "prepare the script element" (HTML §13.2.6.4.8; Chrome 159, Firefox 162).
  it "writes from a MutationObserver's callback as a script ends, which is not run" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><script>
      new MutationObserver((records, observer) => {
        if (!document.getElementById('ended')) return;
        observer.disconnect();
        document.write('<p>written</p>');
        document.close();
      }).observe(document.documentElement, {childList: true, subtree: true});
      </script>
      <p>first</p><script id=ended>window.ran = true;</script>
    HTML
    session.visit '/'
    expect(session.evaluate_script('[document.body.innerHTML, window.ran]')).to eq(['<p>written</p>', nil])
  end

  # …"if […] the JavaScript execution context stack is empty": not within a script's own `write`.
  it "calls no MutationObserver at a script's end a script writes" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><script>
      window.seen = [];
      new MutationObserver(() => {
        if (document.getElementById('a') && !seen.includes('observed')) seen.push('observed');
      }).observe(document, {childList: true, subtree: true});
      document.write('<p id=a></p><script type="text/template"><\\/script>');
      seen.push('data block written');
      document.write('<script>seen.push("run")<\\/script>');
      seen.push('script written');
      </script>
    HTML
    session.visit '/'
    expect(session.evaluate_script('seen')).to eq(['data block written', 'run', 'script written', 'observed'])
  end

  # (…which is not in the document yet: HTML cleans up after the callback with the checkpoint)
  it 'runs the microtasks of a connectedCallback before the script after it' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><script>
      window.seen = [];
      customElements.define('x-a', class extends HTMLElement {
        connectedCallback() {
          Promise.resolve().then(() => {
            const script = document.getElementById('s');
            seen.push(`microtask ${script}`);
            script?.remove();
          });
        }
      });
      </script><x-a></x-a><script id="s">seen.push('script')</script>
    HTML
    session.visit '/'
    expect(session.evaluate_script('seen')).to eq(['microtask null', 'script'])
  end
end
