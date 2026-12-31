# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The Selection API, generated from its IDL: a document's selection, made by the platform alone — one per document with
# a browsing context, none for a DOMParser's — its state in slots, its arguments converted. A change to it, a script's
# change to its range included, schedules one selectionchange at the document, a task later; a text control's own
# selection schedules one at the control, which bubbles.
RSpec.describe 'Selection bindings' do
  let(:app) {
    lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body><p id="p">Hello <b>world</b></p><input id="i" value="abcdef">']]
    }
  }

  def run(session, script)
    session.execute_script(<<~JS)
      globalThis.__out = null;
      (async () => { #{script} })().then((v) => { globalThis.__out = v; }, (e) => { globalThis.__out = 'threw ' + e.name + ': ' + e.message; });
    JS
    session.evaluate_script('globalThis.__out')
  end

  it 'is what its IDL says' do
    session = simulated_session(app)
    session.visit '/'
    out = run(session, <<~JS)
      const err = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
      const sel = getSelection(), text = p.firstChild;
      const parsed = new DOMParser().parseFromString('<p>x</p>', 'text/html');
      const out = [
        err(() => new Selection()), sel === document.getSelection(), parsed.getSelection(),
        Object.getOwnPropertyDescriptor(globalThis, 'Selection').enumerable,
        err(() => sel.getRangeAt(0)), err(() => sel.collapseToStart()), err(() => sel.extend(text, 0)),
        err(() => sel.collapse(document.doctype, 0)), err(() => sel.collapse(text, 99)), err(() => sel.addRange(null))
      ];
      sel.setBaseAndExtent(text, 4, text, 1);
      out.push(sel.anchorOffset, sel.focusOffset, sel.direction, sel.type, String(sel), sel.getRangeAt(0) === sel.getRangeAt(0));
      const range = sel.getRangeAt(0);
      out.push(err(() => sel.removeRange(document.createRange())));
      sel.removeRange(range);
      out.push(sel.rangeCount, sel.direction);
      const detached = document.createRange();
      detached.selectNodeContents(document.createElement('div'));
      sel.addRange(detached);
      out.push(sel.rangeCount);
      sel.selectAllChildren(p);
      out.push(sel.containsNode(p.lastChild), sel.containsNode(p.lastChild.firstChild, true), sel.containsNode(i));
      return out;
    JS
    expect(out).to eq([
      'TypeError', true, nil, false, 'IndexSizeError', 'InvalidStateError', 'InvalidStateError',
      'InvalidNodeTypeError', 'IndexSizeError', 'TypeError',
      4, 1, 'backward', 'Range', 'ell', true, 'NotFoundError', 0, 'none', 0, true, true, false
    ])
  end

  it 'schedules selectionchange, once a task' do
    session = simulated_session(app)
    session.visit '/'
    out = run(session, <<~JS)
      const seen = [];
      document.addEventListener('selectionchange', (e) => seen.push(['document', e.bubbles, e.target === document]));
      document.body.addEventListener('selectionchange', (e) => seen.push(['body', e.target.id]));
      const spin = () => new Promise((resolve) => setTimeout(resolve));
      const sel = getSelection(), text = p.firstChild;
      sel.collapse(text, 1);
      sel.extend(text, 3);
      const sync = seen.length;
      await spin();
      const afterApi = seen.length;
      sel.getRangeAt(0).setStart(text, 0);
      await spin();
      const afterRange = seen.length;
      i.setSelectionRange(1, 2);
      await spin();
      return [sync, afterApi, afterRange, seen];
    JS
    expect(out).to eq([
      0, 1, 2,
      [['document', false, true], ['document', false, true], ['body', 'i'], ['document', true, false]]
    ])
  end

  # A script's selection in a shadow tree, a closed one's too, is one the Selection shows (Chrome 159, Firefox 162; the
  # Selection API has no range, anchor or focus there), and holds nodes of that tree alone.
  it 'shows a selection a script makes in a shadow tree' do
    session = simulated_session(app)
    session.visit '/'
    out = session.evaluate_script(<<~JS)
      (() => ['open', 'closed'].map((mode) => {
        const host = document.body.appendChild(document.createElement('div')), sel = getSelection();
        const root = host.attachShadow({mode});
        root.innerHTML = '<p>shadow</p>';
        const text = root.firstChild.firstChild;
        const shown = () => [sel.rangeCount, sel.anchorNode === text, sel.focusOffset, sel.toString()];
        sel.setBaseAndExtent(text, 1, text, 3);
        const based = shown();
        const holds = [sel.containsNode(text, true), sel.containsNode(host, true)];
        sel.removeAllRanges();
        const range = document.createRange();
        range.setStart(text, 2);
        range.setEnd(text, 4);
        sel.addRange(range);
        const added = [...shown(), sel.getRangeAt(0) === range];
        sel.selectAllChildren(root.firstChild);
        return [based, holds, added, [sel.rangeCount, sel.anchorNode === root.firstChild, sel.focusOffset]];
      }))()
    JS
    expect(out).to eq([[[1, true, 3, 'ha'], [true, false], [1, true, 4, 'ad', true], [1, true, 1]]] * 2)
  end

  # What the user does: select all in a contenteditable in a shadow tree. And modify() by a word, setBaseAndExtent's order of checks, a trusted selectionchange — one at a text control
  # its keys move the caret of — and another realm's document's selection.
  it 'selects as the user, and moves by words' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      const host = document.body.appendChild(document.createElement('div'));
      host.id = 'host';
      host.attachShadow({mode: 'open'}).innerHTML = '<div contenteditable>old text</div>';
    JS
    editor = session.find(:css, '#host').shadow_root.find(:css, '[contenteditable]')
    editor.send_keys [:control, 'a'], 'Z'
    expect(session.evaluate_script("host.shadowRoot.firstChild.textContent")).to eq('Z')
    out = run(session, <<~JS)
      const err = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
      const sel = getSelection(), text = p.firstChild;
      const out = [err(() => sel.setBaseAndExtent(document.doctype, 1, text, 0))];
      const other = document.implementation.createHTMLDocument('');
      out.push(err(() => sel.setBaseAndExtent(text, 0, other.doctype, 0)));
      p.firstChild.data = 'abc def ghi';
      sel.collapse(text, 5);
      sel.modify('move', 'forward', 'word');
      out.push(sel.focusOffset);
      sel.modify('extend', 'backward', 'word');
      sel.modify('extend', 'backward', 'word');
      out.push(sel.focusOffset, sel.anchorOffset);
      sel.modify('move', 'bac\u212Award', 'character');
      out.push(sel.anchorOffset);
      const trusted = await new Promise((resolve) => {
        document.addEventListener('selectionchange', (e) => resolve(e.isTrusted), {once: true});
        sel.collapse(text, 1);
      });
      const frame = document.body.appendChild(document.createElement('iframe'));
      out.push(trusted, Document.prototype.getSelection.call(frame.contentDocument) === frame.contentWindow.getSelection());
      return out;
    JS
    expect(out).to eq(['IndexSizeError', 'none', 7, 0, 7, 7, true, true])
    session.execute_script(<<~JS)
      globalThis.__seen = 0;
      i.addEventListener('selectionchange', () => { globalThis.__seen++; });
    JS
    session.find(:css, '#i').send_keys(:home)
    expect(session.evaluate_script('globalThis.__seen')).to eq(1)
  end

  # (…what the members make of the range it has already: Chrome and Firefox)
  it 'fires no selectionchange as it is set to where it is' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p id=p>a<b>b</b></p>']] })
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], s = getSelection();
      let count = 0;
      document.addEventListener('selectionchange', () => { count++; });
      const told = async (change) => { const before = count; change(); await new Promise((r) => setTimeout(r, 0)); return count - before; };
      (async () => {
        const all = [];
        for (const change of [
          () => s.setBaseAndExtent(p, 0, p, 1), () => s.setBaseAndExtent(p, 0, p, 1), () => s.setBaseAndExtent(p, 1, p, 0),
          () => s.selectAllChildren(p), () => s.selectAllChildren(p), () => s.collapseToEnd(), () => s.collapseToEnd()
        ]) all.push(await told(change));
        done(all);
      })();
    JS
    expect(got).to eq([1, 0, 1, 1, 0, 1, 0])
  end

  it "contains no child of a host's that no slot takes" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id=w><div id=h><i id=a slot=s>a</i><i id=b>b</i></div></div>']] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        h.attachShadow({mode: 'open'}).innerHTML = '<slot name=s></slot>';
        getSelection().selectAllChildren(w);
        return [h, a, a.firstChild, b, b.firstChild].map((n) => getSelection().containsNode(n));
      })()
    JS
    expect(got).to eq([true, true, true, false, false])
  end

  # A range a script takes out of the document is the selection's no more, though it comes back (Chrome 159, Firefox 162),
  # where a node taken out leaves the range in the document.
  it 'lets go of a range that leaves the document' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p id=p>one <b>two</b></p><p id=q>three</p>']] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const s = getSelection(), away = document.createElement('div'), other = document.implementation.createHTMLDocument('').body;
        away.append('x');
        const after = (change) => {
          const range = document.createRange();
          range.selectNodeContents(p);
          s.removeAllRanges();
          s.addRange(range);
          let threw = '';
          try { change(range); } catch (e) { threw = e.name; }
          return [s.rangeCount, s.type, s.isCollapsed, String(s), threw];
        };
        return [
          after((range) => range.selectNodeContents(away)),
          after((range) => { range.selectNodeContents(away); range.selectNodeContents(p); }),
          after((range) => { range.setStart(other, 0); range.selectNodeContents(p); }),
          after((range) => { range.selectNodeContents(away); s.extend(p, 1); }),
          after((range) => { range.selectNodeContents(away); s.removeRange(range); }),
          after((range) => { range.selectNodeContents(away); range.selectNodeContents(p); s.addRange(range); }),
          after((range) => { range.selectNodeContents(q); q.remove(); })
        ];
      })()
    JS
    none = [0, 'None', true, '']
    expect(got).to eq([
      [*none, ''],
      [*none, ''],
      [*none, ''],
      [*none, 'InvalidStateError'],
      [*none, 'NotFoundError'],
      [1, 'Range', false, 'one two', ''],
      [1, 'Caret', true, '', '']
    ])
  end
end
