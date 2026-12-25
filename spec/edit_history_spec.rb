# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/engine_global'
require_relative 'support/garbage'
require_relative 'support/session_teardown'

# What the user can undo (edit_history.rs): Control + Z, Control + Shift + Z, Control + Y, and execCommand's `undo` and
# `redo`. What a case holds is Chrome 159's and Firefox 162's (measured 2026-12-25) but where it says whose it is.
RSpec.describe 'Undo and redo', engine_global: true do
  UNDO = [:control, 'z'].freeze
  REDO = [:control, :shift, 'z'].freeze

  def page(html)
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><body>#{html}<script>
          const log = [];
          let cancel = '';
          for (const type of ['beforeinput', 'input']) {
            document.addEventListener(type, (e) => {
              log.push([type, e.inputType, e.data, e.cancelable, e.target.id, e.getTargetRanges().length].join());
              if (type === 'beforeinput' && cancel && e.inputType.startsWith(cancel)) e.preventDefault();
            });
          }
          const seen = () => {
            const [s, c] = [getSelection(), document.activeElement];
            if (/^(INPUT|TEXTAREA)$/.test(c.tagName)) return `${c.value} ${c.selectionStart}-${c.selectionEnd}`;
            const at = (node, offset) => `${node.nodeType === 3 ? node.data : '#' + (node.id || node.localName)}:${offset}`;
            const where = s.rangeCount === 0 ? 'none' : at(s.anchorNode, s.anchorOffset) + (s.isCollapsed ? '' : `..${at(s.focusNode, s.focusOffset)}`);
            return `${document.querySelector('[contenteditable]').innerHTML} | ${where}`;
          };
          const enabled = () => ['undo', 'redo'].map((c) => document.queryCommandEnabled(c));
        </script>
      HTML
    }).tap {|s| s.visit '/' }
  end

  # What the page shows after each of `keys`, sent to what has the focus.
  def after(session, *keys)
    keys.map {|chord|
      session.active_element.send_keys(chord)
      session.evaluate_script('seen()')
    }
  end
  def log(session) = session.evaluate_script('log.splice(0)')

  describe 'in an editing host' do
    let(:session) { page('<div id=h contenteditable></div><button id=b>b</button>') }
    let(:host)    { session.find('#h') }

    it 'undoes a run of typing at once, and does it again' do
      host.send_keys 'ab cd'
      log session
      expect(after(session, UNDO, UNDO, REDO, REDO, UNDO, [:control, 'y'])).to eq(
        [' | #h:0', ' | #h:0', 'ab cd | ab cd:5', 'ab cd | ab cd:5', ' | #h:0', 'ab cd | ab cd:5']
      )
      # (…its `beforeinput` cancelable, with no target ranges: Firefox, and Input Events — Chrome gives one — and no event
      # at all with nothing to undo)
      expect(log(session).first(4)).to eq(
        ['beforeinput,historyUndo,,true,h,0', 'input,historyUndo,,false,h,0', 'beforeinput,historyRedo,,true,h,0', 'input,historyRedo,,false,h,0']
      )
    end

    it 'is what execCommand does, with no beforeinput' do
      expect(session.evaluate_script("[enabled(), document.queryCommandSupported('undo'), document.queryCommandState('undo'), document.execCommand('undo')]")).to eq(
        [[false, false], true, false, false]
      )
      host.send_keys 'ab'
      log session
      expect(session.evaluate_script("[enabled(), document.execCommand('undo'), seen(), enabled(), document.execCommand('redo'), seen(), document.execCommand('redo')]")).to eq(
        [[true, false], true, ' | #h:0', [false, true], true, 'ab | ab:2', false]
      )
      expect(log(session)).to eq(['input,historyUndo,,false,h,0', 'input,historyRedo,,false,h,0'])
    end

    it 'puts the selection back as it was, backwards too' do
      session.execute_script "h.innerHTML = 'abcdef'; h.focus(); getSelection().setBaseAndExtent(h.firstChild, 4, h.firstChild, 1)"
      host.send_keys 'x', 'y'
      expect(after(session, UNDO, REDO)).to eq(['abcdef | abcdef:4..abcdef:1', 'axyef | axyef:3'])
    end

    it 'keeps typing, deletions and commands apart' do
      host.send_keys 'abc', :backspace, :backspace, 'd'
      session.execute_script "document.execCommand('insertText', false, 'X'); document.execCommand('insertText', false, 'Y')"
      host.send_keys 'e'
      expect(after(session, *[UNDO] * 6)).to eq(
        ['adXY | adXY:4', 'adX | adX:3', 'ad | ad:2', 'a | a:1', 'abc | abc:3', ' | #h:0']
      )
    end

    # (Firefox; Chrome begins a step at a line break, and where the caret came back)
    it 'goes on a run of typing past a line break, and past a caret that came back' do
      host.send_keys 'ab', :enter, 'c', :left, :right, 'd'
      expect(after(session, UNDO)).to eq([' | #h:0'])
      host.send_keys 'ab', :left, 'c'
      expect(after(session, UNDO)).to eq(['ab | ab:1'])
    end

    it 'undoes a command whole, whatever it made of the tree' do
      session.execute_script "h.innerHTML = '<p>one</p><p id=p2>two <i>three</i></p>'; h.focus(); getSelection().setBaseAndExtent(h.firstChild.firstChild, 1, h.querySelector('i').firstChild, 2)"
      steps = ["'insertUnorderedList'", "'bold'", "'insertHTML', false, '<b>x</b><p>y</p>'", "'insertHorizontalRule'"]
      marks = [session.evaluate_script('h.innerHTML')] + steps.map {|c| session.evaluate_script("(document.execCommand(#{c}), h.innerHTML)") }
      expect(marks.uniq.size).to eq(5)
      undone = steps.map { session.evaluate_script("(document.execCommand('undo'), h.innerHTML)") }
      expect(undone).to eq(marks[0..-2].reverse)
      expect(session.evaluate_script('enabled()')).to eq([false, true])
      expect(steps.map { session.evaluate_script("(document.execCommand('redo'), h.innerHTML)") }).to eq(marks.drop(1))
    end

    it 'undoes a cut and each paste by itself' do
      host.send_keys 'abcd'
      session.execute_script 'getSelection().setBaseAndExtent(h.firstChild, 1, h.firstChild, 3)'
      host.send_keys [:control, 'x'], :end, [:control, 'v'], [:control, 'v']
      expect(session.evaluate_script('seen()')).to eq('adbcbc | bc:2')   # (…a paste is a text of its own: Firefox)
      expect(after(session, UNDO, UNDO, UNDO, UNDO)).to eq(['adbc | bc:2', 'ad | ad:2', 'abcd | abcd:1..abcd:3', ' | #h:0'])
    end

    it 'forgets what was undone at the next edit, and nothing at one that does nothing' do
      host.send_keys 'ab'
      after session, UNDO
      host.send_keys :backspace
      expect(session.evaluate_script('enabled()')).to eq([false, true])
      host.send_keys 'c'
      expect(session.evaluate_script('enabled()')).to eq([true, false])
    end

    it 'keeps nothing of an edit its beforeinput canceled, and its step where the undo itself is' do
      session.execute_script "cancel = 'insert'"
      host.send_keys 'ab'
      expect(session.evaluate_script('enabled()')).to eq([false, false])
      session.execute_script "cancel = ''"
      host.send_keys 'cd'
      session.execute_script "cancel = 'history'"
      expect(after(session, UNDO)).to eq(['cd | cd:2'])
      session.execute_script "cancel = ''"
      expect(after(session, UNDO)).to eq([' | #h:0'])
    end

    it 'undoes what it can of a tree a script changed since' do
      host.send_keys 'ab'
      session.execute_script "h.append(document.createElement('hr'))"
      expect(session.evaluate_script("(document.execCommand('undo'), h.innerHTML)")).to eq('<hr>')
      expect(session.evaluate_script("(document.execCommand('redo'), h.innerHTML)")).to eq('<hr>ab')
      session.execute_script "h.innerHTML = '<p>new</p>'"
      log session
      expect(session.evaluate_script("[document.execCommand('undo'), h.innerHTML, enabled()]")).to eq([true, '<p>new</p>', [false, true]])
      expect(log(session)).to eq(['input,historyUndo,,false,h,0'])
    end

    it 'undoes with the focus on a button, or nothing selected' do
      host.send_keys 'ab'
      session.execute_script 'b.focus()'
      session.find('#b').send_keys UNDO
      expect(session.evaluate_script('h.innerHTML')).to eq('')
      session.execute_script 'getSelection().removeAllRanges(); b.blur()'
      expect(session.evaluate_script("[document.execCommand('redo'), h.innerHTML]")).to eq([true, 'ab'])
    end

    # (Firefox forgets it, Chrome undoes it all the same: neither says why)
    it 'undoes nothing of a host that takes no edits, until it does' do
      host.send_keys 'ab'
      session.execute_script "h.contentEditable = 'false'"
      expect(session.evaluate_script("[enabled(), document.execCommand('undo'), h.textContent]")).to eq([[false, false], false, 'ab'])
      session.execute_script "h.contentEditable = 'true'"
      expect(session.evaluate_script("[document.execCommand('undo'), h.textContent]")).to eq([true, ''])
    end

    it 'forgets a host taken out of the document, put back or not' do
      host.send_keys 'ab'
      session.execute_script 'const host = h; host.remove(); document.body.prepend(host); host.focus()'
      expect(session.evaluate_script('enabled()')).to eq([false, false])
    end

    it "keeps no more than a thousand steps, Chrome's many" do
      expect(session.evaluate_script(<<~JS)).to eq([1000, 5])
        (() => {
          h.focus();
          for (let k = 0; k < 1005; k++) document.execCommand('insertText', false, 'a');
          let steps = 0;
          while (document.execCommand('undo')) steps++;
          return [steps, h.textContent.length];
        })()
      JS
    end
  end

  it 'has one history for the hosts of a document, in the order they were edited' do
    session = page('<p id=h contenteditable></p><p id=g contenteditable></p>')
    session.find('#h').send_keys 'ab'
    session.find('#g').send_keys 'cd'
    session.execute_script 'h.focus()'
    log session
    session.find('#h').send_keys UNDO
    expect(session.evaluate_script('[h.textContent, g.textContent]')).to eq(['ab', ''])
    # (…its `input` where the step is, and its `beforeinput`, Chrome: Firefox has that at the focused host)
    expect(log(session)).to eq(['beforeinput,historyUndo,,true,g,0', 'input,historyUndo,,false,g,0'])
    session.execute_script "document.execCommand('undo')"
    expect(session.evaluate_script('[h.textContent, g.textContent]')).to eq(['', ''])
  end

  describe 'in a text control' do
    let(:session) { page('<input id=i><textarea id=t></textarea><div id=h contenteditable></div>') }
    let(:input)   { session.find('#i') }

    it 'undoes runs of typing and of deletions' do
      input.send_keys 'abc', :backspace, :backspace, 'd'
      log session
      expect(after(session, UNDO, UNDO, UNDO, UNDO, REDO, REDO, REDO)).to eq(['a 1-1', 'abc 3-3', ' 0-0', ' 0-0', 'abc 3-3', 'a 1-1', 'ad 2-2'])
      expect(log(session).first(2)).to eq(['beforeinput,historyUndo,,true,i,0', 'input,historyUndo,,false,i,0'])
      expect(log(session)).to be_empty
    end

    it 'undoes each command, a cut and a paste by itself' do
      input.send_keys 'abcd'
      session.execute_script "i.setSelectionRange(1, 3, 'backward')"
      input.send_keys [:control, 'x'], :end, [:control, 'v']
      session.execute_script "document.execCommand('insertText', false, 'Z')"
      expect(after(session, UNDO, UNDO, UNDO, UNDO)).to eq(['adbc 4-4', 'ad 2-2', 'abcd 1-3', ' 0-0'])
    end

    it "is the control's own: no other's, nor an editing host's" do
      session.find('#h').send_keys 'host'
      input.send_keys 'one'
      session.find('#t').send_keys 'two'
      expect(after(session, UNDO, UNDO)).to eq([' 0-0', ' 0-0'])
      expect(session.evaluate_script('[i.value, h.textContent]')).to eq(['one', 'host'])
      session.execute_script 'i.focus()'
      expect(after(session, UNDO)).to eq([' 0-0'])
      expect(session.evaluate_script('h.textContent')).to eq('host')
    end

    # (Firefox; Chrome steps through a value that is another by now, and garbles it: "abc" typed, "xyz" set, is "xyzabc" undone)
    it 'forgets a value a script changed, and keeps one it set to what it was' do
      input.send_keys 'abc'
      session.execute_script "i.value = 'abc'; i.setAttribute('value', 'q')"
      expect(session.evaluate_script('enabled()')).to eq([true, false])
      session.execute_script "i.value = 'xyz'"
      expect(session.evaluate_script('enabled()')).to eq([false, false])
      input.send_keys 'Q'
      expect(after(session, UNDO, UNDO)).to eq(['xyz 3-3', 'xyz 3-3'])
    end

    it 'forgets a control whose type changed, or taken out of the document' do
      ["i.type = 'search'", 'const input = i; input.remove(); document.body.append(input); input.focus()'].each do |script|
        input.send_keys 'abc'
        session.execute_script script
        expect(session.evaluate_script('enabled()')).to eq([false, false])
      end
    end

    it 'undoes nothing of a control that takes no edits, until it does' do
      input.send_keys 'abc'
      session.execute_script 'i.readOnly = true'
      expect(after(session, UNDO)).to eq(['abc 3-3'])
      session.execute_script 'i.readOnly = false'
      expect(after(session, UNDO)).to eq([' 0-0'])
    end

    it 'fires change for the value the undo left' do
      session.execute_script "i.addEventListener('change', () => log.push('change ' + i.value))"
      input.send_keys 'abc'
      session.execute_script 'i.blur(); i.focus(); log.splice(0)'
      input.send_keys UNDO
      session.execute_script 'i.blur()'
      expect(log(session).last).to eq('change ')
    end

    # What Selenium's `set` is to a browser: the control cleared, and typed into.
    it 'undoes what `set` typed, leaving the field empty' do
      input.set 'first'
      input.set 'second'
      input.send_keys '!'
      expect(after(session, UNDO, REDO)).to eq([' 0-0', 'second! 7-7'])
    end

    it "undoes an arrow key's step of a number" do
      session.execute_script "i.type = 'number'"
      input.send_keys '12', :up
      expect(input.value).to eq('13')
      input.send_keys UNDO
      expect(input.value).to eq('12')
      input.send_keys UNDO
      expect(input.value).to eq('')
    end
  end

  # A node taken out by an edit is held while it can be undone, and no longer.
  it 'lets go of the nodes of a host taken out of the document' do
    session = page('<div id=h contenteditable><p id=p>gone</p></div><div id=g contenteditable></div>')
    gone = lambda {
      session.evaluate_script('0')
      collect_garbage(session)
      session.evaluate_script("(document.createElement('i'), __dom.inspectNode(__nid) == null)")
    }
    session.execute_script <<~JS
      window.__nid = __dom.nidOf(p);
      h.focus();
      getSelection().selectAllChildren(h);
      document.execCommand('insertHTML', false, '<ul><li>x</li></ul>');
    JS
    expect(session.evaluate_script("h.querySelector('p')")).to be_nil
    expect(gone.call).to be(false)
    session.execute_script 'h.remove(); getSelection().removeAllRanges()'
    expect(gone.call).to be(true)
  end

  # …a frame's with its document, removed or gone on to another.
  it 'lets go of the documents of frames edited' do
    session  = page('')
    finishes = ['f.remove()', "f.srcdoc = 'x'"]
    session.execute_script 'window.refs = []'
    finishes.each do |finish|
      session.execute_script <<~JS
        for (let i = 0; i < 4; i++) {
          const f = document.body.appendChild(document.createElement('iframe'));
          const d = f.contentDocument;
          d.body.innerHTML = '<div contenteditable>a</div><input>';
          d.querySelector('div').focus();
          d.getSelection().selectAllChildren(d.querySelector('div'));
          d.execCommand('insertHTML', false, '<b>x</b>');
          d.querySelector('input').focus();
          d.execCommand('insertText', false, 'y');
          refs.push([new WeakRef(d.querySelector('b')), new WeakRef(d.querySelector('input'))]);
          #{finish};
        }
      JS
    end
    expect(session.evaluate_script('refs.length')).to eq(8)
    3.times do
      session.evaluate_script('1')
      collect_garbage session
    end
    expect(session.evaluate_script('refs.map((pair) => pair.filter((r) => r.deref()).length)')).to eq([0] * 8)
  end

  # What typing moved out of a style is back in it (Chrome, Firefox).
  it 'puts a `<br>` back in the element typing moved it out of' do
    session = page('<div id=h contenteditable><b><br></b>x</div>')
    session.execute_script <<~JS
      h.focus();
      getSelection().collapse(h.firstChild, 0);
      document.execCommand('bold');
      document.execCommand('insertText', false, 'q');
    JS
    expect(session.evaluate_script('h.innerHTML')).to eq('q<br>x')
    session.execute_script "document.execCommand('undo')"
    expect(session.evaluate_script('h.innerHTML')).to eq('<b><br></b>x')
  end

  # An edited host moved to another document begins with no history there, and leaves none behind (Chrome; Firefox keeps it
  # where the host comes back); what is typed in it from then on is the new document's to undo.
  it "leaves an adopted host's history behind" do
    session = page('<div id=h contenteditable>a</div><iframe id=f></iframe>')
    got     = session.evaluate_script(<<~JS)
      (() => {
        const { h } = window, d = f.contentDocument, out = [], state = (doc) => [doc.queryCommandEnabled('undo'), doc.execCommand('undo'), h.textContent];
        const type = (doc, text) => {
          h.focus();
          doc.getSelection().collapse(h.firstChild, h.firstChild.length);
          doc.execCommand('insertText', false, text);
        };
        type(document, 'b');
        d.body.append(h);
        out.push(state(document), state(d));
        type(d, 'c');
        out.push(state(document), state(d));
        type(d, 'd');
        document.body.append(h);
        out.push(state(d), state(document));
        return out;
      })()
    JS
    expect(got).to eq([
      [false, false, 'ab'],
      [false, false, 'ab'],
      [false, false, 'abc'],
      [true,  true,  'ab'],
      [false, false, 'abd'],
      [false, false, 'abd']
    ])
  end

  # A frame removed as it is edited: before the edit, which the document of the frame has all the same, and a step back of;
  # or after it, when it is no more to be edited than one removed before (Chrome, Firefox).
  it 'edits the document of a frame removed' do
    session = page('')
    got     = session.evaluate_script(<<~JS)
      [['kept', ''], ['beforeinput', 'undo'], ['beforeinput', 'redo'], ['input', 'undo'], ['input', 'redo']].map(([when, then]) => {
        const f = document.body.appendChild(document.createElement('iframe'));
        const d = f.contentDocument;
        d.body.innerHTML = '<div contenteditable>a</div>';
        const host = d.querySelector('div');
        host.focus();
        d.getSelection().collapse(host.firstChild, 1);
        const run = (command) => [d.execCommand(command, false, 'b'), host.textContent];
        const remove = () => host.addEventListener(when, () => f.remove(), {once: true});
        if (when === 'kept') {
          run('insertText');
          f.remove();
          return [run('undo'), run('insertText')];
        }
        if (then === 'redo') {
          run('insertText');
          remove();
          return [run('undo'), run('redo')];
        }
        remove();
        return [run('insertText'), run('undo')];
      })
    JS
    expect(got).to eq([
      [[false, 'ab'], [false, 'ab']],
      [[true,  'ab'], [true,  'a']],
      [[true,  'a'],  [true,  'ab']],
      [[true,  'ab'], [false, 'ab']],
      [[true,  'a'],  [false, 'a']]
    ])
  end

  # The selection stays where it is where the text the step would put it in is shorter now (Chrome, Firefox).
  it 'puts the selection in no place a script has taken away' do
    session = page('<div id=h contenteditable><p id=p>abcdef</p><p id=q>x</p></div>')
    session.execute_script <<~JS
      h.focus();
      getSelection().collapse(p.firstChild, 6);
      document.execCommand('insertText', false, 'g');
      p.firstChild.data = 'ab';
      getSelection().collapse(q.firstChild, 1);
      document.execCommand('undo');
    JS
    expect(session.evaluate_script('seen()')).to end_with('| x:1')
  end

  it 'lets go of the nodes of a page left' do
    session = page('<div id=h contenteditable><p id=p>gone</p></div>')
    nid = session.evaluate_script('__dom.nidOf(p)')
    session.execute_script "h.focus(); getSelection().selectAllChildren(h); document.execCommand('insertHTML', false, '<ul><li>x</li></ul>')"
    session.visit '/'
    session.evaluate_script('0')
    collect_garbage(session)
    expect(session.evaluate_script("(document.createElement('i'), __dom.inspectNode(#{nid}) == null)")).to be(true)
    expect(session.evaluate_script('enabled()')).to eq([false, false])
  end
end
