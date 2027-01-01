# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The HTML streaming methods (HTML "HTML streaming"): `streamHTML()` and its like, whose WritableStream parses what it is
# written where the method puts it, as it comes. Chrome 159 has every figure here but where a comment says so; Firefox 162 has
# none of the methods.
RSpec.describe 'the HTML streaming methods' do
  def visit(body = '<div id=d></div>', files: {})
    page = "<!doctype html><meta charset=utf-8><body>#{body}"
    session = simulated_session(->(env) {
      file = files[env['PATH_INFO']]
      file ? [200, {'content-type' => 'text/javascript'}, [file]] : [200, {'content-type' => 'text/html; charset=utf-8'}, [page]]
    })
    session.visit '/'
    session
  end

  # What the async function body `steps` returns, or the name of what it throws; `open` the writer of a stream into an element.
  def run(session, steps)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const open = (el, options, method = 'streamHTMLUnsafe') => el[method](options).getWriter();
      const fails = (promise) => promise.then(() => 'nothing', (e) => e.name ?? e);
      const later = (ms = 50) => new Promise((resolve) => setTimeout(resolve, ms));
      (async () => { #{steps} })().then(done, (e) => done(String(e)));
    JS
  end

  {
    'streamHTML' => ['p', '<p id="p"><i>1</i></p>'],
    'streamAppendHTML' => ['p', '<p id="p">a<b id="c">c</b>z<i>1</i></p>'],
    'streamPrependHTML' => ['p', '<p id="p"><i>1</i>a<b id="c">c</b>z</p>'],
    'streamBeforeHTML' => ['c', '<p id="p">a<i>1</i><b id="c">c</b>z</p>'],
    'streamAfterHTML' => ['c', '<p id="p">a<b id="c">c</b><i>1</i>z</p>'],
    'streamReplaceWithHTML' => ['c', '<p id="p">a<i>1</i>z</p>']
  }.each do |method, (at, left)|
    it "streams markup where #{method} says" do
      session = visit('<p id=p>')
      stream  = ->(name) {
        run(session, <<~JS)
          p.innerHTML = 'a<b id=c>c</b>z';
          const w = open(window.#{at}, {}, '#{name}');
          await w.write('<i onc');
          await w.write('lick=1>1');
          await w.close();
          return p.outerHTML;
        JS
      }

      expect(stream.call(method)).to              eq(left)
      expect(stream.call("#{method}Unsafe")).to eq(left.sub('<i>', '<i onclick="1">'))
    end
  end

  it 'has what was written in the page before it is closed, whatever its chunks cut in two' do
    session = visit

    expect(run(session, <<~JS)).to eq(['<p>a</p>', '<p>a&amp;</p>', '<p>a&amp;<b class="x">b</b></p>', '<p>a&amp;<b class="x">b</b>c</p>'])
      const w = open(d), seen = [];
      for (const chunk of ['<p>a&am', 'p;<b cl', 'ass=x>b</', 'b>c']) {
        await w.write(chunk);
        seen.push(d.innerHTML);
      }
      await w.close();
      return seen;
    JS
  end

  it 'takes a response body piped through a TextDecoderStream' do
    expect(run(visit, "await new Response('<p>é<b>x').body.pipeThrough(new TextDecoderStream()).pipeTo(d.streamHTML()); return d.innerHTML")).to eq('<p>é<b>x</b></p>')
  end

  it 'changes the text it goes on with by one mutation a write' do
    expect(run(visit, <<~JS)).to eq([['childList', nil], ['characterData', 'a & b'], ['characterData', 'a & b c '], 'a & b c &am'])
      const seen = [], observer = new MutationObserver((records) => seen.push(...records.map((r) => [r.type, r.oldValue])));
      observer.observe(d, {childList: true, characterData: true, subtree: true, characterDataOldValue: true});
      const w = open(d);
      await w.write('a &amp; b');
      await w.write(' c &am');
      await w.close();
      await later();
      return [...seen, d.textContent];
    JS
  end

  # (…a script element in the page's own markup meanwhile an ordinary one)
  it 'runs its scripts at their end tags with runScripts, an external one holding the parser, and none without' do
    session = visit(files: {'/a.js' => 'ran.push("a")'})
    stream  = ->(options) {
      run(session, <<~JS)
        window.ran = [];
        const w = open(d, #{options});
        await w.write('<script>ran.push(!!document.querySelector("#after"))</script><script src=a.js></script><p id=after></p><script>ran.push("b")</script>');
        const held = !document.querySelector('#after');
        await w.close();
        return [held, ...ran];
      JS
    }

    expect(stream.call('{runScripts: true}')).to eq([true, false, 'a', 'b'])
    expect(stream.call('{}')).to                 eq([false])
  end

  it 'runs its deferred scripts once it is closed, in their order, and none once it is aborted' do
    session = visit(files: {'/a.js' => 'ran.push("a")', '/b.js' => 'ran.push("b")'})
    stream  = ->(ending) {
      run(session, <<~JS)
        window.ran = [];
        const w = open(d, {runScripts: true});
        await w.write('<script defer src=a.js></script><script defer src=b.js></script>');
        await later();
        ran.push('open');
        await w.#{ending}();
        await later();
        return ran;
      JS
    }

    expect(stream.call('close')).to eq(%w[open a b])
    expect(stream.call('abort')).to eq(%w[open])
  end

  it 'parses what a script it runs writes to it once that script is over' do
    expect(run(visit, <<~JS)).to eq('<i>after</i><b>in</b>')
      const w = window.writer = open(d, {runScripts: true});
      await w.write('<script>writer.write("<b>in</b>"); document.currentScript.remove()</script><i>after</i>');
      await w.close();
      return d.innerHTML;
    JS
  end

  it 'upgrades a custom element once it is inserted, one in no document too' do
    expect(run(visit, <<~JS)).to eq(%w[made made in made])
      const log = [];
      customElements.define('x-a', class extends HTMLElement {
        constructor() { super(); log.push('made'); }
        connectedCallback() { log.push(this.firstChild ? 'full' : 'in'); }
      });
      const lone = document.createElement('div'), w = open(lone);
      await w.write('<x-a>1</x-a>');
      await open(d).write('<x-a>2</x-a>');
      await open(document.createElement('template')).write('<x-a></x-a>');
      await open(lone).write('<x-a></x-a>');
      return log;
    JS
  end

  # (…as a page's parser does: HTML's adoption agency algorithm moves what is misnested)
  it 'tells the custom elements that misnested markup moves of each move' do
    moves   = %w[made in out in out in]
    define  = <<~JS
      window.log = [];
      customElements.define('x-m', class extends HTMLElement {
        constructor() { super(); log.push('made'); }
        connectedCallback() { log.push('in'); }
        disconnectedCallback() { log.push('out'); }
      });
    JS
    session = visit("<script>#{define}</script><div id=d></div><b><div><x-m></x-m></b></div>")

    expect(session.evaluate_script('log')).to                                                                                          eq(moves)
    expect(run(session, "log.length = 0; const w = open(d); await w.write('<b><div><x-m></x-m></b></div>'); await w.close(); return log")).to eq(moves)
  end

  # HTML "create an element for the token" enqueues the upgrade before "insert an element at the adjusted insertion location"
  # pushes an element queue: on the backup element queue, which the insertion into no document runs nothing of.
  it 'upgrades a custom element it puts in no document after the script that follows' do
    expect(run(visit, <<~JS)).to eq(%w[script made])
      window.log = [];
      customElements.define('x-u', class extends HTMLElement { constructor() { super(); log.push('made'); } });
      const w = open(d, {runScripts: true});
      await w.write('<div><script>document.currentScript.parentNode.remove()</script><x-u></x-u></div><script>log.push("script")</script>');
      await later();
      return log;
    JS
  end

  it 'gives an open style element a sheet, and a textarea its value, as it closes them' do
    expect(run(visit, <<~JS)).to eq([[true, 'rgb(0, 0, 0)'], [false, 'rgb(255, 0, 0)'], 'a', 'ab'])
      const shown = () => [d.querySelector('style').sheet === null, getComputedStyle(d).color];
      const w = open(d), seen = [];
      await w.write('<style>#d { color: red }');
      seen.push(shown());
      await w.write('</style><textarea>a');
      seen.push(shown(), d.querySelector('textarea').value);
      await w.write('b');
      await w.close();
      return [...seen, d.querySelector('textarea').value];
    JS
  end

  it 'styles the page by what is streamed into a style element' do
    expect(run(visit('<style id=s></style><div id=d>'), <<~JS)).to eq(['rgb(255, 0, 0)', 'rgb(0, 0, 255)'])
      const w = open(s), seen = [];
      for (const chunk of ['#d { color: red }', '#d { color: blue }']) {
        await w.write(chunk);
        seen.push(getComputedStyle(d).color);
      }
      return seen;
    JS
  end

  it 'parses nothing more once aborted, its open elements closed' do
    expect(run(visit, <<~JS)).to eq(['<style>#d { color: red }</style>', 'rgb(255, 0, 0)', 'why'])
      const w = open(d);
      await w.write('<style>#d { color: red }');
      await w.abort('why');
      return [d.innerHTML, getComputedStyle(d).color, await fails(w.write('x'))];
    JS
  end

  it 'aborts at a chunk that makes no string' do
    expect(run(visit, "const w = open(d); await w.write('a'); return [await fails(w.write(Symbol())), await fails(w.write('b')), d.innerHTML]")).to eq(['TypeError', 'TypeError', 'a'])
  end

  # Chrome 159 fails the second and the third of these, which a script displaces amid a chunk, HTML's adjusted insertion location:
  # "If redirectedReferenceChild is non-null, redirectedReferenceChild's parent is not redirectedParent, and the parser's invalid
  # reference child steps are non-null, then run the parser's invalid reference child steps"; "insert an element at the adjusted
  # insertion location" returns where "referenceChild's parent is not targetParent".
  it 'errors where the node it inserts before has left its parent, what it put there before left' do
    session = visit('<div id=d><hr></div>')
    stream  = ->(chunks) {
      run(session, <<~JS)
        d.innerHTML = '<hr>';
        window.hr = d.firstChild;
        const w = open(hr, {runScripts: true}, 'streamBeforeHTMLUnsafe');
        const ends = [];
        for (const chunk of #{chunks}) ends.push(await fails(w.write(chunk)));
        d.querySelector('script')?.remove();
        return [...ends, await fails(w.closed), d.innerHTML];
      JS
    }

    expect(run(session, "const w = open(d.firstChild, {}, 'streamBeforeHTMLUnsafe'); await w.write('<p>'); d.lastChild.remove(); return [await fails(w.write('a')), d.innerHTML]")).to eq(['HierarchyRequestError', '<p></p>'])
    expect(stream.call(%(['<p>1</p><script>hr.remove()</script><p>2</p>']))).to                                                                                                    eq(['HierarchyRequestError', 'HierarchyRequestError', '<p>1</p>'])
    expect(stream.call(%(['<b><p>x', '<script>hr.remove()</script></b>']))).to                                                                                                    eq(['nothing', 'HierarchyRequestError', 'HierarchyRequestError', '<b><p>x</p></b>'])
  end

  # HTML: "Set parser's document destroyed steps"; Chrome 159 times out here. (…the close of an errored stream a TypeError:
  # Streams' WritableStreamClose, 'If state is "closed" or "errored", return a promise rejected with a TypeError exception'.)
  it 'errors as its document goes' do
    expect(run(visit('<iframe srcdoc="<p id=p>"></iframe>'), <<~JS)).to eq(%w[InvalidStateError InvalidStateError TypeError InvalidStateError])
      const frame = document.querySelector('iframe'), target = frame.contentDocument.getElementById('p');
      const w = open(target);
      await w.write('a');
      frame.remove();
      const again = () => { try { target.streamHTML(); } catch (e) { return e.name; } };
      return [await fails(w.closed), await fails(w.write('b')), await fails(w.close()), again()];
    JS
  end

  it 'makes its nodes in the document its target has come to be in' do
    expect(run(visit('<div id=d></div><iframe></iframe>'), <<~JS)).to eq([true, '<script>frames[0].document.body.append(d)</script><p>2</p>'])
      const w = open(d, {runScripts: true});
      await w.write('<script>frames[0].document.body.append(d)</script><p>2</p>');
      const target = frames[0].document.body.firstChild;
      return [target.lastChild.ownerDocument === frames[0].document, target.innerHTML];
    JS
  end

  it 'refuses a script, a document element and a node with no parent' do
    expect(run(visit, <<~JS)).to eq(%w[NotSupportedError HierarchyRequestError HierarchyRequestError])
      const threw = (run) => { try { run(); return 'nothing'; } catch (e) { return e.name; } };
      return [() => document.createElement('script').streamHTML(), () => document.documentElement.streamAppendHTML(), () => document.createElement('p').streamAfterHTML()].map(threw);
    JS
  end
end
