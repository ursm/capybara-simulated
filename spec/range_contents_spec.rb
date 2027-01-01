# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a range contains — its common ancestor, the partially contained children of that, the contained ones between —
# is the engine's (ranges.rs `contents`); cloning, extracting, deleting and surrounding it act on that. Each
# expectation below is Chrome's.
RSpec.describe 'range contents' do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><div id=r><p id=a>abc<b>def</b>ghi</p><p id=c>jkl<i>mno</i></p>pqr</div>']] }) }

  before { session.visit '/' }

  it 'extracts across partially contained children, and collapses after the first' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const r = document.getElementById('r'), g = document.createRange();
        g.setStart(r.querySelector('b').firstChild, 1);
        g.setEnd(r.querySelector('i').firstChild, 2);
        const f = g.extractContents(), div = document.createElement('div');
        div.appendChild(f);
        return [div.innerHTML, r.innerHTML, g.startContainer === r && g.startOffset];
      })()
    JS
    expect(got).to eq(['<p id="a"><b>ef</b>ghi</p><p id="c">jkl<i>mn</i></p>', '<p id="a">abc<b>d</b></p><p id="c"><i>o</i></p>pqr', 1])
  end

  # Chrome and Firefox alike.
  it 'writes the text before its end in the element that has the end, the start outside it' do
    got = session.evaluate_script(<<~JS)
      [1, 2, 0].map((offset) => {
        const g = document.createRange();
        g.setStart(document.querySelector('b').firstChild, 0);
        g.setEnd(document.getElementById('c'), offset);
        return [g.toString(), g.cloneContents().textContent];
      })
    JS
    expect(got).to eq(['defghijkl', 'defghijklmno', 'defghi'].map {|text| [text, text] })
  end

  it 'surrounds only what no element is partially contained in' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const a = document.getElementById('a'), g = document.createRange();
        const attempt = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };
        g.setStart(a.querySelector('b').firstChild, 1);
        g.setEnd(a.lastChild, 2);
        const across = attempt(() => g.surroundContents(document.createElement('u')));
        g.setStart(a.firstChild, 1);
        g.setEnd(a.lastChild, 2);
        const within = attempt(() => g.surroundContents(document.createElement('u')));
        return [across, within, a.innerHTML, attempt(() => g.surroundContents({}))];
      })()
    JS
    expect(got).to eq(['InvalidStateError', 'ok', 'a<u>bc<b>def</b>gh</u>i', 'TypeError'])
  end

  # (…where DOM's "split" replaces the text's data after it has inserted the new node)
  it "records a split text's shorter data before the node that has the rest" do
    got = session.evaluate_script(<<~JS)
      (() => {
        const c = document.getElementById('c'), text = c.firstChild, g = document.createRange();
        const observer = new MutationObserver(() => {});
        observer.observe(c, { childList: true, characterData: true });
        observer.observe(text, { characterData: true });
        const types = () => observer.takeRecords().map((r) => [r.type, r.addedNodes.length && r.addedNodes[0].nodeName]);
        g.setStart(text, 2);
        g.insertNode(document.createElement('u'));
        const inserted = types();
        text.splitText(1);
        return [inserted, types()];
      })()
    JS
    expect(got).to eq([[['characterData', 0], ['childList', '#text'], ['childList', 'U']], [['characterData', 0], ['childList', '#text']]])
  end

  it 'has no parent to select the new one in where a script it is takes itself out' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const c = document.getElementById('c'), g = document.createRange(), script = document.createElement('script');
        c.textContent = 'document.currentScript.remove()';
        g.selectNodeContents(c);
        try { g.surroundContents(script); return 'ok'; } catch (e) { return [e.name, c.childNodes.length, script.text]; }
      })()
    JS
    expect(got).to eq(['InvalidNodeTypeError', 0, 'document.currentScript.remove()'])
  end

  # (…the check comes before any change: the comment the range starts in is left whole)
  it 'refuses a doctype before it changes anything' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const d = new DOMParser().parseFromString('<!--abc--><!DOCTYPE html><html><body>x</body></html>', 'text/html');
        const g = d.createRange();
        g.setStart(d.firstChild, 1);
        g.setEnd(d, 2);
        let refused = null;
        try { g.extractContents(); } catch (e) { refused = e.name; }
        return [refused, d.firstChild.data];
      })()
    JS
    expect(got).to eq(['HierarchyRequestError', 'abc'])
  end

  # A deletion whose removals take out a child it was to remove too — a frame's unload — goes on past it, and every
  # removal it made is finished: a custom element among them gets its disconnectedCallback (Chrome).
  it 'finishes every removal of a deletion past a child a removal took out' do
    s = simulated_session(lambda {|env|
      body = if env['PATH_INFO'] == '/frame'
        "<!DOCTYPE html><script>addEventListener('unload', () => parent.document.getElementById('q').remove())</script>f"
      else
        '<!DOCTYPE html><script>window.log = []; customElements.define("x-dc", class extends HTMLElement { disconnectedCallback() { log.push(this.id) } })</script>' \
          '<div id=d><x-dc id=a>a</x-dc><iframe src=/frame></iframe><p id=q>q</p><p id=z>z</p></div>'
      end
      [200, {'content-type' => 'text/html'}, [body]]
    }).tap {|session| session.visit '/' }
    expect(s.evaluate_script(<<~JS)).to eq([['a'], 0, true])
      (() => {
        const r = document.createRange();
        r.selectNodeContents(document.getElementById('d'));
        r.deleteContents();
        return [window.log, document.getElementById('d').childNodes.length, r.collapsed];
      })()
    JS
  end

  # A copy of a range the document itself starts in upgrades the custom elements it holds, as any of the document's
  # (Chrome).
  it "upgrades a copy of a range that starts in the document" do
    session.execute_script('customElements.define("x-up", class extends HTMLElement { constructor() { super(); this.made = 1 } }); document.body.appendChild(document.createElement("x-up"))')
    got = session.evaluate_script(<<~JS)
      (() => {
        const g = document.createRange();
        g.setStart(document, 1);
        g.setEnd(document.body, document.body.childNodes.length);
        return g.cloneContents().querySelector('x-up').made;
      })()
    JS
    expect(got).to eq(1)
  end

  # surroundContents' reactions and records, in order: each moved custom element disconnected and connected ONCE, a
  # connected new parent's old child disconnected, the records the extraction, the emptying, the insertion and the
  # append make. Chrome's figures (2026-12-09) but one: Chrome records the end Text node's characterData before the
  # removal of the contained children; DOM's extract steps (and Firefox) after it, as here.
  it 'surrounds with each step finished in order' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const out = [], root = document.getElementById('r');
        customElements.define('x-s', class extends HTMLElement {
          connectedCallback() { out.push('connected ' + this.id); }
          disconnectedCallback() { out.push('disconnected ' + this.id); }
        });
        const name = (n) => n.id || n.nodeName.toLowerCase() + (n.data === undefined ? '' : ':' + n.data);
        const mo = new MutationObserver(() => {});
        mo.observe(document.body, {childList: true, subtree: true, characterData: true});
        const flush = () => {
          for (const r of mo.takeRecords()) {
            out.push(`${r.type} ${name(r.target)} +[${[...r.addedNodes].map(name)}] -[${[...r.removedNodes].map(name)}]`);
          }
        };
        const other = document.createElement('div');
        other.innerHTML = '<span id="np"><x-s id="old"></x-s></span>';
        document.body.append(other);
        root.innerHTML = 'ab<x-s id="c1"></x-s>cd';
        flush();
        out.length = 0;
        let g = document.createRange();
        g.setStart(root.firstChild, 1);
        g.setEnd(root.lastChild, 1);
        g.surroundContents(document.createElement('span'));
        flush();
        out.push([g.startContainer === root, g.startOffset, g.endOffset].join(), root.innerHTML);
        const first = out.splice(0);
        root.innerHTML = '<x-s id="c2"></x-s>';
        flush();
        out.length = 0;
        g = document.createRange();
        g.setStart(root, 0);
        g.setEnd(root, 1);
        g.surroundContents(document.getElementById('np'));
        flush();
        return [...first, ...out, root.innerHTML, other.innerHTML];
      })()
    JS
    expect(got).to eq([
      'disconnected c1', 'connected c1',
      'characterData #text:a +[] -[]', 'childList r +[] -[c1]', 'characterData #text:d +[] -[]',
      'childList r +[span] -[]', 'childList span +[#text:b,c1,#text:c] -[]',
      'true,1,2', 'a<span>b<x-s id="c1"></x-s>c</span>d',
      'disconnected c2', 'connected c2', 'disconnected old',
      'childList r +[] -[c2]', 'childList np +[] -[old]', 'childList div +[] -[np]', 'childList r +[np] -[]',
      'childList np +[c2] -[]',
      '<span id="np"><x-s id="c2"></x-s></span>', ''
    ])
  end

  # DOM's insert takes the offset after the node before it inserts it, and "set the end" is an IndexSizeError past the parent's length
  # (Chrome and Firefox).
  it 'puts the end of a collapsed range after what it inserted once the scripts in it have run' do
    session.visit '/'
    cases = {
      'i'            => [nil, 'script,#text,b', 0, 3],
      'b'            => [nil, 'i,script,#text', 1, 3],
      'script'       => [nil, 'i,#text,b', 1, 3],
      ':is(i, b)'    => ['IndexSizeError', 'script,#text', 0, 0],
      '*'            => ['IndexSizeError', '#text', 0, 0]
    }
    got = session.evaluate_script(<<~JS)
      #{cases.keys.to_json}.map((gone) => {
        const root = document.createElement('div');
        root.id = 'r';
        root.innerHTML = '<i></i><b></b>';
        document.body.append(root);
        const range = document.createRange(), fragment = document.createDocumentFragment(), script = document.createElement('script');
        script.textContent = `document.querySelectorAll('#r ${gone}').forEach((e) => e.remove())`;
        fragment.append(script, 'x');
        range.setStart(root, 1);
        let error = null;
        try { range.insertNode(fragment); } catch (e) { error = e.name; }
        const names = [...root.childNodes].map((n) => n.nodeName.toLowerCase()).join();
        const ends = [range.startOffset, range.endOffset];
        root.remove();
        return [error, names, ...ends];
      })
    JS
    expect(cases.keys.zip(got).to_h).to eq(cases)
  end

  it 'extracts from a point nested deeper than a stack goes' do
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([15_000, 'b', 'a'])
      (() => {
        const root = document.createElement('div');
        let inner = root;
        for (let i = 0; i < 15_000; i++) inner = inner.appendChild(document.createElement('div'));
        inner.append('ab');
        const range = document.createRange();
        range.setStart(inner.firstChild, 1);
        range.setEnd(root, 1);
        let depth = 0, node = range.extractContents();
        while (node.firstChild.nodeType === Node.ELEMENT_NODE) {
          node = node.firstChild;
          depth++;
        }
        return [depth, node.textContent, inner.textContent];
      })()
    JS
  end
end
