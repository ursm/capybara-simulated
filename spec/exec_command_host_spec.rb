require 'capybara/simulated'
require_relative 'support/session_teardown'

# document.execCommand acts in the editing host the selection is in — as queryCommandEnabled answers it — whatever has
# focus: a contenteditable's text selected with nothing focused, and a design-mode document's. Chrome 155 on this page:
# `[true, "<b>world</b>", true, true, "<b>hello</b>"]`, the body the active element.
RSpec.describe 'execCommand in the selection’s editing host' do
  it 'formats where the selection is, focused or not' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p id=p>hello</p><div contenteditable><p id=q>world</p></div>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const out = [];
        const q = document.getElementById('q').firstChild;
        getSelection().setBaseAndExtent(q, 0, q, 5);
        out.push(document.execCommand('bold'), document.getElementById('q').innerHTML);
        document.designMode = 'on';
        const p = document.getElementById('p').firstChild;
        getSelection().setBaseAndExtent(p, 0, p, 5);
        out.push(document.queryCommandEnabled('bold'), document.execCommand('bold'), document.getElementById('p').innerHTML);
        return out;
      })()
    JS
    expect(got).to eq([true, '<b>world</b>', true, true, '<b>hello</b>'])
  end

  # The root editable element (Chrome's and Firefox's): a `contenteditable=true` nested in an editable element edits in
  # place, `input` at the outer root; one in a `contenteditable=false` island is a root of its own (a `plaintext-only`
  # outer one deciding nothing for it), and none a command changes, where Chrome and Firefox make a bold host a `<span>`;
  # a focused text control is the target, not a contenteditable the selection was
  # left in; a document with no browsing context edits nothing; in design mode `input` goes to the body. Chrome 155:
  # `<b>inner</b>` input at #a, island unbold input at #bi, the plaintext-only outer's island bold input at #ci, bold with
  # a textarea focused false and nothing changed, a createHTMLDocument's false, design mode's input at BODY.
  it 'acts in the root editable element, a focused text control, or nothing' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset="utf-8"><body>
        <div id=a contenteditable><p>x<span id=ai contenteditable=true>inner</span>y</p></div>
        <div id=b contenteditable><span contenteditable=false><b id=bi contenteditable=true>island</b></span></div>
        <div id=c contenteditable=plaintext-only><span contenteditable=false><i id=ci contenteditable=true>pio</i></span></div>
        <div id=e contenteditable>eeee</div><textarea id=t>tt</textarea><p id=p>plain</p>
      HTML
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const seen = [];
        document.addEventListener('input', (ev) => seen.push(ev.target.id || ev.target.nodeName));
        const bold = (id) => {
          const t = document.getElementById(id).firstChild;
          getSelection().setBaseAndExtent(t, 0, t, t.length);
          return [document.execCommand('bold'), document.getElementById(id).innerHTML];
        };
        const out = [bold('ai'), bold('bi'), bold('ci')];
        const e = document.getElementById('e').firstChild;
        getSelection().setBaseAndExtent(e, 0, e, 2);
        document.getElementById('t').focus();
        out.push([document.execCommand('bold'), document.getElementById('e').innerHTML]);
        document.getElementById('t').blur();
        out.push(document.implementation.createHTMLDocument('').execCommand('italic'));
        document.designMode = 'on';
        const p = document.getElementById('p').firstChild;
        getSelection().setBaseAndExtent(p, 0, p, 5);
        out.push(document.execCommand('bold'));
        return [out, seen];
      })()
    JS
    expect(got).to eq([
      [[true, '<b>inner</b>'], [true, '<span style="font-weight: normal;">island</span>'], [true, '<b>pio</b>'], [false, 'eeee'], false, true],
      ['a', 'bi', 'ci', 'BODY']
    ])
  end

  # The selection's ANCHOR decides the root, as the engine's edits go by it: a backward selection from one host into
  # another bolds in the anchor's, `input` there (Chrome 155: true, `<b>k2</b>text`, input at k2). A readonly text
  # control is no target: insertText into a focused `<textarea readonly>` is false and changes nothing (Chrome 155).
  it "takes the anchor's root, and refuses a readonly text control" do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><div id=k1 contenteditable>k1text</div><div id=k2 contenteditable>k2text</div><textarea id=ro readonly>ro</textarea>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const seen = [];
        document.addEventListener('input', (ev) => seen.push(ev.target.id));
        const k1 = document.getElementById('k1').firstChild, k2 = document.getElementById('k2').firstChild;
        getSelection().setBaseAndExtent(k2, 2, k1, 2);
        const bold = [document.execCommand('bold'), document.getElementById('k2').innerHTML];
        const ro = document.getElementById('ro');
        ro.focus();
        const readonly = [document.execCommand('insertText', false, 'Q'), ro.value];
        return [bold, readonly, seen];
      })()
    JS
    expect(got).to eq([[true, '<b>k2</b>text'], [false, 'ro'], ['k2']])
  end

  # A script's selection all in one editing host focuses it, whatever had the focus (Chrome 159, Firefox 162: the active element
  # after each; Firefox fires the events as the window has the focus); one that starts or ends outside it does not
  # (Firefox; Chrome focuses its anchor's host), nor a range's own change (Chrome; Firefox focuses it).
  it 'focuses the editing host a script selects in' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><input id=i><div id=h contenteditable>one</div><p id=p>plain</p><div contenteditable><div id=n contenteditable=false><div id=k contenteditable>two</div></div></div>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const at = (id) => document.getElementById(id).firstChild, s = getSelection();
        const events = [];
        for (const type of ['blur', 'focus']) document.addEventListener(type, (e) => events.push(type + ':' + e.target.id), true);
        const active = [
          () => s.collapse(at('h'), 1),
          () => s.setBaseAndExtent(at('h'), 0, at('h'), 2),
          () => s.selectAllChildren(document.getElementById('h')),
          () => s.collapse(at('k'), 1),
          () => s.collapse(at('p'), 1),
          () => s.setBaseAndExtent(at('p'), 0, at('h'), 2),
          () => { s.collapse(at('p'), 1); s.getRangeAt(0).selectNodeContents(document.getElementById('h')); }
        ].map((select) => {
          document.getElementById('i').focus();
          s.removeAllRanges();
          select();
          return document.activeElement.id;
        });
        return [active, events.slice(0, 3)];
      })()
    JS
    expect(got).to eq([%w[h h h k i i i], ['focus:i', 'blur:i', 'focus:h']])
  end

  # A selection the keys start fires a cancelable `selectstart` at its start (Selection API; Chrome — Firefox fires it, and
  # selects though it was canceled: WPT selection/onselectstart-on-key-in-contenteditable), one they go on with none.
  it 'fires selectstart as the keys start a selection' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><div id=h contenteditable>abcd</div>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      window.seen = 0; window.refuse = false;
      document.addEventListener('selectstart', (e) => { seen++; if (refuse) e.preventDefault(); });
      getSelection().collapse(document.getElementById('h').firstChild, 1);
    JS
    2.times { s.active_element.send_keys %i[shift right] }
    selected = s.evaluate_script('[String(getSelection()), seen]')
    s.execute_script("refuse = true; getSelection().collapse(document.getElementById('h').firstChild, 1)")
    s.active_element.send_keys %i[shift right]
    expect([selected, s.evaluate_script('[String(getSelection()), seen]')]).to eq([['bc', 1], ['', 2]])
  end

  # The editing APIs of an XML document throw (Chrome, Firefox; WPT editing/other/non-html-document).
  it 'refuses an XML document' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const xml = document.implementation.createDocument(null, 'r');
        return ['execCommand', 'queryCommandEnabled', 'queryCommandIndeterm', 'queryCommandState', 'queryCommandSupported', 'queryCommandValue'].map((name) => {
          try { return xml[name]('bold'); } catch (e) { return e.name; }
        });
      })()
    JS
    expect(got).to eq(['InvalidStateError'] * 6)
  end

  # Enter breaks a `plaintext-only` host's paragraph with a `<br>`, a `contenteditable` one's in two — by the outermost host
  # they are in (WPT editing/plaintext-only, Firefox; Chrome by the nearest).
  it 'breaks the line of a plaintext-only host at Enter' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><div id=a contenteditable=plaintext-only><p>ab</p></div><div contenteditable><div id=b contenteditable=plaintext-only><p>ab</p></div></div>']]
    })
    s.visit '/'
    got = %w[a b].map {|id|
      s.execute_script("getSelection().collapse(document.querySelector('##{id} p').firstChild, 1)")
      s.active_element.send_keys :enter
      s.evaluate_script("document.getElementById('#{id}').innerHTML")
    }
    expect(got).to eq(['<p>a<br>b</p>', '<p>a</p><p>b</p>'])
  end

  # Backspace's and Delete's deletion and a line break in a focused text control, as the keys make them. Chrome 155:
  # `acd`, `ad`, `a\nd`, `a\n\nd` in the textarea, an input unchanged by a paragraph and `wyz` by a deletion — true
  # each time, `input` for each change.
  it 'deletes and breaks lines in a focused text control' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><textarea id=t>abcd</textarea><input id=i value=wxyz>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), i = document.getElementById('i'), seen = [];
        document.addEventListener('input', (e) => seen.push(e.target.id + ':' + e.inputType));
        t.focus();
        t.setSelectionRange(2, 2);
        const out = [document.execCommand('delete'), t.value, document.execCommand('forwardDelete'), t.value,
                     document.execCommand('insertParagraph'), t.value, document.execCommand('insertLineBreak'), t.value];
        i.focus();
        i.setSelectionRange(2, 2);
        out.push(document.execCommand('insertParagraph'), i.value, document.execCommand('delete'), i.value);
        return [out, seen];
      })()
    JS
    expect(got).to eq([
      [true, 'acd', true, 'ad', true, "a\nd", true, "a\n\nd", true, 'wxyz', true, 'wyz'],
      ['t:deleteContentBackward', 't:deleteContentForward', 't:insertParagraph', 't:insertLineBreak', 'i:deleteContentBackward']
    ])
  end

  # A scripted edit goes where the selection a script reads is — the start where none was set, Chrome's caret after
  # focus() — and is a user edit: `change` on blur. insertText fires `input` where the value changed alone (a full
  # `maxlength`: none), and with empty text deletes a contenteditable's selection. Chrome 155: `wxyz` unchanged by a
  # delete at 0, `xyz` by a forward delete, a change on blur, no input for the full field, `hlo` with an insertText
  # input of "".
  it 'edits at the selection a script reads, as a user edit' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><input id=i value=wxyz><input id=m maxlength=3 value=abc><div id=d contenteditable>hello</div>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const seen = [];
        document.addEventListener('input', (e) => seen.push(e.target.id + ':' + e.inputType + ':' + JSON.stringify(e.data)));
        document.addEventListener('change', (e) => seen.push(e.target.id + ':change'));
        const i = document.getElementById('i'), m = document.getElementById('m');
        i.focus();
        const out = [document.execCommand('delete'), i.value, document.execCommand('forwardDelete'), i.value];
        m.focus();
        out.push(document.execCommand('insertText', false, 'Z'), m.value);
        m.blur();
        const t = document.getElementById('d').firstChild;
        getSelection().setBaseAndExtent(t, 1, t, 3);
        out.push(document.execCommand('insertText', false, ''), document.getElementById('d').textContent);
        return [out, seen];
      })()
    JS
    expect(got).to eq([
      [true, 'wxyz', true, 'xyz', true, 'abc', true, 'hlo'],
      ['i:deleteContentForward:null', 'i:change', 'd:insertText:""']
    ])
  end

  # A selection replaced by the same text is an edit all the same (Chrome 155: `input`, data "b", the value `abc`); a
  # cut with nothing selected cuts nothing (false, no input — Blink's cut needs a range selected; headless Chrome
  # refuses a scripted cut outright, so this is its rule, not a measurement); insertHTML into an input is an
  # insertText's `input`.
  it 'fires input for a replaced selection, none for an empty cut' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><input id=i value=abc>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const i = document.getElementById('i'), seen = [];
        document.addEventListener('input', (e) => seen.push(e.inputType + ':' + JSON.stringify(e.data)));
        i.focus();
        i.setSelectionRange(1, 2);
        const out = [document.execCommand('insertText', false, 'b'), i.value];
        i.setSelectionRange(1, 1);
        out.push(document.queryCommandEnabled('cut'), document.execCommand('cut'), i.value, document.execCommand('insertHTML', false, '<b>Q</b>'), i.value);
        return [out, seen];
      })()
    JS
    expect(got).to eq([[true, 'abc', false, false, 'abc', true, 'aQbc'], ['insertText:"b"', 'insertText:"Q"']])
  end

  # A design-mode document's editing root is its body (element_state.rs `design_mode_body`), for the edit as for what
  # queryCommandEnabled answers: a block command wraps the body's content, as a contenteditable host's — not the document
  # element's, which took the head into the block and left the document with no body.
  it 'wraps a design-mode document’s body content, not its head' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>x']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.designMode = 'on';
        const out = [];
        for (const command of ['justifyCenter', 'indent', 'insertOrderedList']) {
          document.body.innerHTML = 'abcd';
          getSelection().collapse(document.body.firstChild, 1);
          document.execCommand(command);
          out.push(document.head !== null && document.body !== null && document.body.firstElementChild?.localName);
        }
        return out;
      })()
    JS
    expect(got).to eq(%w[div blockquote ol])
  end

  # …and wherever in the document its selection is — a caret in the `<title>`, a range over the document element, which
  # Ctrl+A in a design-mode document made — an edit goes into the body, at the edge on the selection's side, and the head
  # is never edited (Chrome: `insertText` at a title caret types at the body's start; `selectAll` selects the body's
  # content).
  it 'edits a design-mode document’s body wherever its selection is' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><title>TT</title><body><p>abcd</p>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      document.designMode = 'on';
      getSelection().collapse(document.querySelector('title').firstChild, 1);
      document.execCommand('insertText', false, 'Z');
    JS
    s.find('body').send_keys([:control, 'a'])
    got = s.evaluate_script(<<~JS)
      (() => {
        const sel = getSelection(), range = [sel.anchorNode.localName, sel.anchorOffset, sel.focusNode.localName, sel.focusOffset];
        const typed = document.body.innerHTML;
        document.execCommand('indent');
        return [document.title, typed, range, document.head.innerHTML, document.body.firstElementChild.localName];
      })()
    JS
    expect(got).to eq(['TT', 'Z<p>abcd</p>', ['body', 0, 'body', 2], '<meta charset="utf-8"><title>TT</title>', 'blockquote'])
  end

  # …but an element a script put beside the body, under the document element, is edited where it is (Chrome: `afZter`).
  it 'edits an element beside a design-mode document’s body in place' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p>abcd</p>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.designMode = 'on';
        const after = document.documentElement.appendChild(document.createElement('div'));
        after.textContent = 'after';
        getSelection().collapse(after.firstChild, 2);
        document.execCommand('insertText', false, 'Z');
        return [after.textContent, document.body.innerHTML];
      })()
    JS
    expect(got).to eq(['afZter', '<p>abcd</p>'])
  end

  # …and a range from such an element into the head edits nothing — the head is never in an edit's range, nor the body
  # taken away (it typed into the `<title>` and dropped the body).
  it 'never edits the head from a range that starts beside the body' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><title>TT</title><body><p>abcd</p>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.designMode = 'on';
        const x = document.documentElement.appendChild(document.createElement('div'));
        x.textContent = 'xyzw';
        getSelection().setBaseAndExtent(x.firstChild, 2, document.querySelector('title').firstChild, 1);
        for (const command of ['insertText', 'delete', 'justifyCenter']) document.execCommand(command, false, 'Z');
        return [document.head.innerHTML, document.body?.innerHTML];
      })()
    JS
    expect(got).to eq(['<meta charset="utf-8"><title>TT</title>', '<p>abcd</p>'])
  end

  # A copy in a document with no browsing context — a created one, a removed frame's — has no selection a window holds:
  # false, as every other command there (it threw a TypeError).
  it 'answers false for a copy in a document with no browsing context' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe></iframe>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const created = document.implementation.createHTMLDocument('');
        const frame = document.querySelector('iframe'), removed = frame.contentDocument;
        frame.remove();
        return [created.execCommand('copy'), removed.execCommand('copy')];
      })()
    JS
    expect(got).to eq([false, false])
  end

  # `selectAll` (the Editing draft's): a focused text control's value, the editing host's content, the body's — true in
  # each (Chrome 155: `page true`, `host true`, `input true 0-4`). Chrome then moves the selection's ends to visible
  # positions (`#text,0`–`BODY,3`); the draft's `selectAllChildren` ends, which cover the same content, are kept.
  it 'selects all of a text control, an editing host or the page' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p id=p>page</p><div id=ce contenteditable><p>host</p></div><input id=i value=abcd>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const sel = getSelection(), out = [document.queryCommandSupported('selectAll')];
        sel.collapse(document.getElementById('p').firstChild, 1);
        out.push(document.execCommand('selectAll'), sel.containsNode(document.getElementById('p')) && sel.containsNode(document.getElementById('ce')));
        const ce = document.getElementById('ce');
        ce.focus();
        sel.collapse(ce.firstChild.firstChild, 1);
        out.push(document.execCommand('selectAll'), sel.containsNode(ce.firstChild) && !sel.containsNode(document.getElementById('p')));
        const i = document.getElementById('i');
        i.focus();
        i.setSelectionRange(1, 1);
        out.push(document.execCommand('selectAll'), i.selectionStart, i.selectionEnd);
        return out;
      })()
    JS
    expect(got).to eq([true, true, true, true, true, true, 0, 4])
  end

  # …with a cancelable `selectstart` first, at what it selects in — the body, a text control — which a page cancels to
  # keep the selection it had (Chrome and Firefox); and in a document with no document element at all, the selection
  # emptied and true (the Editing draft; Chrome).
  it 'fires selectstart before selecting all, and empties the selection where there is nothing to select' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p id=p>page</p><input id=i value=abcd><iframe></iframe>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const sel = getSelection(), seen = [];
        document.addEventListener('selectstart', (e) => seen.push(e.target.localName || e.target.nodeName));
        sel.collapse(document.getElementById('p').firstChild, 1);
        const out = [document.execCommand('selectAll'), sel.isCollapsed];
        sel.collapse(document.getElementById('p').firstChild, 1);
        document.addEventListener('selectstart', (e) => e.preventDefault(), {once: true});
        out.push(document.execCommand('selectAll'), sel.isCollapsed, sel.anchorOffset);
        const i = document.getElementById('i');
        i.focus();
        out.push(document.execCommand('selectAll'), i.selectionEnd);
        const frame = document.querySelector('iframe').contentDocument;
        frame.documentElement.remove();
        out.push(frame.queryCommandEnabled('selectAll'), frame.execCommand('selectAll'), frame.getSelection().rangeCount);
        return [out, seen];
      })()
    JS
    expect(got).to eq([[true, false, true, true, 1, true, 4, true, true, 0], %w[body body input]])
  end

  # …the `selectstart` of an editing host in a shadow tree at its shadow host, as the document sees one (Chrome: `sh`) —
  # a text control's at the control, its own listener hearing it and none outside the tree (Chrome: `si:si`);
  # and what its listener did is what selectAll then selects in: a control it moved the focus from is left as it was,
  # and a body it replaced is the new one (Chrome: `blur-to-j … i=1-1`, the new body's text selected).
  it 'fires selectstart at a shadow host, and selects what its listener left' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><div id=sh></div><input id=i value=abcd><input id=j value=wxyz>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const seen = [], sh = document.getElementById('sh');
        document.addEventListener('selectstart', (e) => seen.push(e.target.id || e.target.localName));
        const root = sh.attachShadow({mode: 'open'});
        const inner = root.appendChild(document.createElement('input'));
        inner.value = 'shadow';
        inner.addEventListener('selectstart', () => seen.push('inner'));
        inner.focus();
        document.execCommand('selectAll');
        inner.blur();
        const host = root.appendChild(document.createElement('div'));
        host.contentEditable = 'true';
        host.textContent = 'inner';
        host.focus();
        getSelection().collapse(host.firstChild, 1);
        document.execCommand('selectAll');
        const i = document.getElementById('i'), j = document.getElementById('j');
        i.focus();
        i.setSelectionRange(1, 1);
        document.addEventListener('selectstart', () => j.focus(), {once: true});
        document.execCommand('selectAll');
        const out = [document.activeElement.id, i.selectionStart, i.selectionEnd];
        j.blur();
        getSelection().collapse(document.body, 0);
        document.addEventListener('selectstart', () => {
          const body = document.createElement('body');
          body.textContent = 'renewed';
          document.documentElement.replaceChild(body, document.body);
        }, {once: true});
        document.execCommand('selectAll');
        out.push(getSelection().toString());
        return [seen, out];
      })()
    JS
    expect(got).to eq([%w[inner sh i body], ['j', 1, 1, 'renewed']])
  end

  # `insertHTML` in an editing host, the Editing draft's: the selection deleted, the fragment made by
  # `createContextualFragment` at the place that left and inserted there — its `input` of no inputType nor data where
  # anything changed (Chrome, Firefox) — the caret at the end of its last content (Chrome, Firefox); a block in a `<p>` the paragraph split around it,
  # "fix disallowed ancestors" (Firefox; Chrome merges the paragraphs); nothing with no fragment. A script in it stays
  # "already started" and does not run (Chrome, Firefox): the draft never says one does, and its own note on that step has
  # it that the consequences "might be undesirable"; an image's handler does (Chrome, Firefox).
  it 'inserts markup at the selection' do
    session = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable></div><div id=p contenteditable=plaintext-only>plain</div>']]
    }).tap {|s| s.visit '/' }
    got = session.evaluate_script(<<~JS)
      (() => {
        const e = document.getElementById('e');
        const run = (html, value, pick) => {
          e.innerHTML = html;
          e.focus();
          const [a, ao, b, bo] = pick();
          getSelection().setBaseAndExtent(a, ao, b, bo);
          const fired = [];
          const listen = (ev) => fired.push(`${ev.inputType}|${ev.data}`);
          e.addEventListener('input', listen);
          const returned = document.execCommand('insertHTML', false, value);
          e.removeEventListener('input', listen);
          const s = getSelection();
          return [returned, e.innerHTML, s.anchorNode.nodeName, s.anchorOffset, fired];
        };
        const text = (at) => () => { const t = e.querySelector('p').firstChild; return [t, at, t, at]; };
        const out = [
          run('<p>jkl</p>', '<b>x</b>y', text(1)),
          run('<p>abc</p>', '<i>x</i>', () => { const t = e.querySelector('p').firstChild; return [t, 0, t, 3]; }),
          run('<p>jkl</p>', '<p>x</p><p>y</p>', text(1)),
          run('', '<b>x</b>', () => [e, 0, e, 0]),
          run('<p><br></p>', '<b>x</b>', () => { const p = e.querySelector('p'); return [p, 0, p, 0]; }),
          run('<p>abc</p>', '', () => { const t = e.querySelector('p').firstChild; return [t, 0, t, 3]; }),
          run('<p>abc</p>', '', text(1)),
          run('', '<script>window.ran = (window.ran || 0) + 1<\/script><span onclick="1">s</span>', () => [e, 0, e, 0])
        ];
        out.push(window.ran);
        const p = document.getElementById('p');
        p.focus();
        getSelection().setBaseAndExtent(p.firstChild, 5, p.firstChild, 5);
        out.push(document.execCommand('insertHTML', false, '<b>x</b>'), p.innerHTML);
        return out;
      })()
    JS
    expect(got).to eq([
      [true, '<p>j<b>x</b>ykl</p>', '#text', 1, ['|null']],
      [true, '<p><i>x</i></p>', '#text', 1, ['|null']],
      [true, '<p>j</p><p>x</p><p>y</p><p>kl</p>', '#text', 1, ['|null']],
      [true, '<b>x</b>', '#text', 1, ['|null']],
      [true, '<p><b>x</b></p>', '#text', 1, ['|null']],
      [true, '<p><br></p>', 'P', 0, ['|null']],
      [true, '<p>abc</p>', '#text', 1, []],
      [true, '<script>window.ran = (window.ran || 0) + 1</script><span onclick="1">s</span>', '#text', 1, ['|null']],
      nil,
      true,
      'plainx'
    ])
  end

  # Turning designMode on resets the document's active range to its start and runs the focusing steps for its document
  # element (HTML's designMode setter steps 2.1-2.3); on again, or off, neither. The focused editing host takes the caret
  # at its first position, as Firefox's does ('#text:0', the input no longer focused); Chrome does neither step
  # (`[INPUT, #text:2]` throughout). Firefox reports the body active, where HTML's activeElement answers the focused
  # document element itself. A frame's, set from its parent where the focus is, takes no focus from it — a deliberate
  # divergence from the setter's steps (dom-nodes.js `set_designMode`), as both Chrome and Firefox decline to move any
  # there (Firefox: the parent's INPUT still active, the frame's BODY; Chrome likewise); a frame never selected in has
  # no range to reset (Firefox's has one from the first, which design mode puts in the frame's first text, `#text:0`).
  it 'resets the selection and focuses the document element as design mode turns on' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p id=p>hello <b>world</b></p><input id=i><iframe srcdoc="<p>x"></iframe>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const out = [];
        const sel = getSelection();
        const state = () => [sel.anchorNode.nodeName, sel.anchorOffset, sel.isCollapsed, document.activeElement.nodeName].join(' ');
        document.getElementById('i').focus();
        sel.setBaseAndExtent(document.getElementById('p').firstChild, 2, document.getElementById('p').firstChild, 4);
        out.push(state());
        document.designMode = 'on';
        out.push(state());
        document.getElementById('i').focus();
        sel.setBaseAndExtent(document.getElementById('p').firstChild, 2, document.getElementById('p').firstChild, 4);
        document.designMode = 'ON';
        out.push(state());
        document.designMode = 'off';
        out.push(state());
        document.getElementById('i').focus();
        const frame = frames[0].document;
        frame.designMode = 'on';
        out.push([document.activeElement.nodeName, frame.activeElement.nodeName, frames[0].getSelection().rangeCount]);
        return out;
      })()
    JS
    expect(got).to eq(['#text 2 false INPUT', '#text 0 true HTML', '#text 2 false INPUT', '#text 2 false INPUT', ['INPUT', 'BODY', 0]])
  end

  # A block command changes its own host's lines, whatever holds the host: not those of a host beside it, on its line or in
  # its list item, nor of one in an island of its own (Chrome 159, Firefox 162). An inline host takes no list (both), and no other block
  # `formatBlock` makes (Firefox and web-platform-tests; Chrome puts an `<h1>` in it).
  it 'leaves the editing hosts beside its own as they are' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset="utf-8"><ul><li id=li><div contenteditable>a</div><div contenteditable>b</div></li></ul>
        <p id=p><span contenteditable>c</span> - <span contenteditable>d</span></p>
      HTML
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      ['li', 'p'].flatMap((id) => [['insertUnorderedList'], ['indent'], ['justifyCenter'], ['formatBlock', 'h1']].map(([command, value]) => {
        const holder = document.getElementById(id), was = holder.innerHTML, [host, beside] = holder.querySelectorAll('[contenteditable]');
        host.focus();
        getSelection().selectAllChildren(host);
        document.execCommand(command, false, value ?? '');
        const left = [host.innerHTML !== (id === 'li' ? 'a' : 'c'), beside.innerHTML, holder.children.length];
        holder.innerHTML = was;
        return [left.join(' ')];
      }))
    JS
    expect(got).to eq([['true b 2']] * 4 + [['false d 2'], ['true d 2'], ['true d 2'], ['false d 2']])
  end

  # A custom element a command moves into an element it makes is disconnected and connected once each, in that order
  # (Firefox 162 `d c`; Chrome 159 wraps the text in it, moving nothing), and one it inserts is connected once.
  it 'reconnects a custom element once for each move' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><div id=e contenteditable><p><x-c>c</x-c></p></div>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const log = [];
        customElements.define('x-c', class extends HTMLElement {
          connectedCallback() { log.push('c'); }
          disconnectedCallback() { log.push('d'); }
        });
        const e = document.getElementById('e');
        const run = (command, value) => {
          log.length = 0;
          e.focus();
          getSelection().selectAllChildren(e);
          document.execCommand(command, false, value ?? '');
          return log.join(' ');
        };
        return [run('bold'), e.innerHTML, run('insertHTML', '<x-c>q</x-c>')];
      })()
    JS
    expect(got).to eq(['d c', '<p><b><x-c>c</x-c></b></p>', 'd c'])
  end
end
