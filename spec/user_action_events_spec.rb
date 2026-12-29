require 'tempfile'
require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# The UI events of the user's actions the driver plays, as a browser fires them: trusted, their view the window and
# composed (but the enter / leave ones), a click a PointerEvent counting its clicks, a pressed button in `buttons`, a
# move with no button pressed a pointer move with no button changed (-1) whose coalesced events are itself, a key's
# keypress between its keydown and its typing (UI Events' order) and canceling it canceling the typing — Enter typing
# a line break only where there are lines, Tab nothing, each key's typing done before the next key's — a keyboard's
# activation a click of no pointer (Enter's on the press, Space's on the release), a chord's default action unless its
# keydown was canceled — a paste a composed ClipboardEvent of a read-only DataTransfer — a right click's contextmenu and
# auxclick, a double click's two clicks and dblclick — and a drop's files the user's, unreadable while dragged over
# the page (HTML's protected drag data store) and gone once dropped.
RSpec.describe 'User action events', engine_global: true do
  let(:app) {
    lambda do |env|
      next [404, {}, ['']] unless env['PATH_INFO'] == '/'
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><html><body>
          <div id=host></div>
          <input id=t><textarea id=ta></textarea><button id=btn>btn</button><input id=cb type=checkbox><input id=sub type=submit><details id=d><summary id=sm>s</summary>x</details><div id=z style="width: 100px; height: 40px">z</div>
          <div style="height: 3000px"></div>
          <div id=far>far</div>
          <script>
            window.__log = [];
            const host = document.getElementById('host');
            host.attachShadow({mode: 'open'}).innerHTML = '<button id=inner>inner</button><textarea id=sta></textarea>';
            const describe = (e) => {
              const parts = [e.type, e.constructor.name, e.isTrusted, e.view === window, e.composed, e.detail];
              if (e instanceof MouseEvent) parts.push(e.button, e.buttons);
              if (e instanceof PointerEvent && e.type === 'pointermove') parts.push(e.getCoalescedEvents().length);
              if (e instanceof KeyboardEvent && e.type === 'keypress') parts.push(e.charCode);
              if (e.type === 'click') parts.push(e.pointerId, JSON.stringify(e.pointerType));
              if (e.type === 'focus') return e.type + ' ' + e.target.id + ' ' + (e.view === window);
              return parts.join(' ');
            };
            for (const type of ['focus', 'pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'contextmenu', 'auxclick', 'dblclick', 'pointermove', 'keydown', 'keypress', 'beforeinput', 'input', 'keyup']) {
              document.addEventListener(type, (e) => __log.push(describe(e)), true);
            }
            document.getElementById('t').addEventListener('keypress', (e) => { if (e.key === 'b') e.preventDefault(); });
          </script>
        </body></html>
      HTML
    end
  }
  let(:session) { simulated_session(app) }

  def log = session.evaluate_script('__log.splice(0)')

  it "fires a click's as a browser does, a document's listener seeing one inside a shadow tree" do
    session.visit '/'
    session.find('#host').shadow_root.find('#inner').click
    # (…a pointerdown's and a pointerup's `detail` 0 — Pointer Events, Chrome, Firefox — the mouse events' the count)
    expect(log).to eq([
      'pointermove PointerEvent true true true 0 -1 0 1',
      'pointerdown PointerEvent true true true 0 0 1',
      'mousedown MouseEvent true true true 1 0 1',
      'focus host true',
      'pointerup PointerEvent true true true 0 0 0',
      'mouseup MouseEvent true true true 1 0 0',
      'click PointerEvent true true true 1 0 0 1 "mouse"'
    ])
  end

  # (…a click lands where the pointer is, on what is inside the clicked element: a closed details' summary; and its
  # activation reaches the nearest activatable element on its composed path, through a shadow tree. The details has
  # nothing but its summary: a closed one's content still takes height here — no size containment is laid out — so
  # its centre would miss the summary, which Chrome's does not)
  it "lands a click where the pointer is, and activates up its composed path" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.body.insertAdjacentHTML('beforeend', '<details id=dc><summary>sum</summary></details><details id=ds><summary><span id=sh></span></summary>x</details>');
      document.getElementById('sh').attachShadow({ mode: 'open' }).innerHTML = '<b id=in>in</b>';
    JS
    session.find('#dc').click
    session.evaluate_script("document.getElementById('sh').shadowRoot.getElementById('in').click()")
    expect(session.evaluate_script("[document.getElementById('dc').open, document.getElementById('ds').open]")).to eq([true, true])
    # (…a delayed click's release at what its press was at)
    session.find('#dc').click(delay: 0.01)
    expect(session.evaluate_script("document.getElementById('dc').open")).to be(false)
    # (…and a press on nothing focusable takes the focus off the focused element)
    session.find('#t').click
    session.find('#z').click
    expect(session.evaluate_script('document.activeElement.localName')).to eq('body')
  end

  it "fires a right click's and a double click's" do
    session.visit '/'
    session.find('#z').hover
    log
    session.find('#z').right_click
    # (…the pointer moved onto it first, as WebDriver's action does — over and enter none, it being hovered already)
    expect(log).to eq([
      'pointermove PointerEvent true true true 0 -1 0 1',
      'pointerdown PointerEvent true true true 0 2 2',
      'mousedown MouseEvent true true true 1 2 2',
      'contextmenu PointerEvent true true true 1 2 2',
      'pointerup PointerEvent true true true 0 2 0',
      'mouseup MouseEvent true true true 1 2 0',
      'auxclick PointerEvent true true true 1 2 0'
    ])
    session.find('#z').double_click
    expect(log.grep(/click/)).to eq([
      'click PointerEvent true true true 1 0 0 1 "mouse"',
      'click PointerEvent true true true 2 0 0 1 "mouse"',
      'dblclick MouseEvent true true true 2 0 0'
    ])
  end

  it "fires a key's keypress before its typing, canceling it canceling the typing" do
    session.visit '/'
    session.find('#t').send_keys('ab', :enter)
    expect(session.find('#t').value).to eq('a')
    expect(log.grep_v(/pointer|mouse|click/)).to eq([
      'focus t true',
      'keydown KeyboardEvent true true true 0',
      'keypress KeyboardEvent true true true 0 97',
      'beforeinput InputEvent true true true 0',
      'input InputEvent true true true 0',
      'keyup KeyboardEvent true true true 0',
      'keydown KeyboardEvent true true true 0',
      'keypress KeyboardEvent true true true 0 98',
      'keyup KeyboardEvent true true true 0',
      'keydown KeyboardEvent true true true 0',
      'keypress KeyboardEvent true true true 0 13',
      # (…Enter's beforeinput in a single-line field too, an `insertLineBreak` that inserts nothing: Chrome and Firefox)
      'beforeinput InputEvent true true true 0',
      'keyup KeyboardEvent true true true 0'
    ])
    # (…Enter a line break only where there are lines, Tab no character at all, and Enter's typing done before the
    # next key's)
    session.find('#ta').send_keys('a', :enter, :tab)
    expect(session.find('#ta').value).to eq("a\n")
    session.find('#ta').send_keys('b', :enter, [:control, 'a'], 'c')
    expect(session.find('#ta').value).to eq('c')
  end

  it "fires a keyboard's activation as a click of no pointer, Space's on its release" do
    session.visit '/'
    session.find('#btn').send_keys(:enter)
    expect(log.grep(/click|pointer|mouse/)).to eq(['click PointerEvent true true true 0 0 0 -1 ""'])
    session.find('#cb').send_keys(:space)
    expect(log.grep_v(/focus/)).to eq([
      'keydown KeyboardEvent true true true 0',
      'keypress KeyboardEvent true true true 0 32',
      'keyup KeyboardEvent true true true 0',
      'click PointerEvent true true true 0 0 0 -1 ""',
      # (…its activation's `input` a plain Event, no view or detail: HTML, Chrome and Firefox)
      'input Event true false true '
    ])
    expect(session.find('#cb')).to be_checked
    # (…an input button's Enter too; and Space's activation the keyup's default action)
    session.find('#sub').send_keys(:enter)
    expect(log.grep(/click/)).to eq(['click PointerEvent true true true 0 0 0 -1 ""'])
    session.execute_script("document.getElementById('cb').addEventListener('keyup', (e) => e.preventDefault())")
    session.find('#cb').send_keys(:space)
    expect(log.grep(/click/)).to eq([])
    expect(session.find('#cb')).to be_checked
    # (…a summary's toggling its details, either key)
    session.find('#sm').send_keys(:enter)
    expect(session.evaluate_script("document.getElementById('d').open")).to be(true)
    session.find('#sm').send_keys(:space)
    expect(session.evaluate_script("document.getElementById('d').open")).to be(false)
  end

  it "runs a chord's default unless its keydown was canceled, a paste a ClipboardEvent the document sees" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.getElementById('ta').addEventListener('keydown', (e) => { if (e.ctrlKey && e.key === 'a') e.preventDefault(); });
      window.__paste = [];
      document.addEventListener('paste', (e) => {
        const dt = e.clipboardData;
        __paste.push([e.constructor.name, e.isTrusted, dt instanceof DataTransfer, dt.getData('text/plain')].join(' '));
        setTimeout(() => __paste.push('later ' + JSON.stringify(dt.getData('text/plain'))));
      });
      document.addEventListener('beforeinput', (e) => { if (e.inputType === 'insertFromPaste') __paste.push(e.inputType + ' ' + e.data); });
    JS
    session.find('#ta').send_keys('abc', [:control, 'a'], 'Z')
    expect(session.find('#ta').value).to eq('abcZ')
    session.driver.grant_permissions('clipboard-write')
    session.evaluate_script("navigator.clipboard.writeText('P')")
    session.find('#host').shadow_root.find('#inner').send_keys([:control, 'v'])
    session.find('#ta').send_keys([:control, 'v'])
    expect(session.find('#ta').value).to eq('abcZP')
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 10))')
    expect(session.evaluate_script('__paste')).to eq([
      'ClipboardEvent true true P',
      'later ""',
      'ClipboardEvent true true P',
      'insertFromPaste P',
      'later ""'
    ])
    # (…into the focused element itself, inside a shadow tree too)
    session.find('#host').shadow_root.find('#sta').send_keys([:control, 'v'])
    expect(session.evaluate_script("document.getElementById('host').shadowRoot.getElementById('sta').value")).to eq('P')
  end

  it "keeps a pressed button's page position after its dispatch, on a scrolled page" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__kept = null;
      document.getElementById('far').addEventListener('mousedown', (e) => { __kept = e; __kept.during = e.pageY; });
    JS
    session.execute_script(<<~JS)
      document.getElementById('far').addEventListener('pointermove', (e) => { window.__moved = e.getCoalescedEvents()[0].pageY === e.pageY; });
    JS
    session.find('#far').click
    expect(session.evaluate_script('[window.scrollY > 0, __kept.pageY === __kept.during, __kept.pageY === __kept.clientY + window.scrollY, __moved]')).to eq([true, true, true, true])
  end

  it "makes a drop's files the user's, unreadable while dragged over the page" do
    session.visit '/'
    file = File.expand_path(__FILE__)
    session.execute_script(<<~JS)
      window.__drop = [];
      const z = document.getElementById('z');
      for (const type of ['dragenter', 'dragover', 'drop']) {
        z.addEventListener(type, (e) => {
          const dt = e.dataTransfer, f = dt.files[0];
          __drop.push([type, dt.types.join(','), dt.files.length, dt.items[0].getAsFile() !== null, f ? f.name + ' ' + (f instanceof File) + ' ' + f.size : ''].join(' '));
          if (type === 'dragover') e.preventDefault();
          if (type === 'drop') setTimeout(() => __drop.push('after ' + dt.types.length + ' ' + dt.files.length));
        });
      }
    JS
    session.find('#z').drop(file)
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 10))')
    expect(session.evaluate_script('__drop')).to eq([
      'dragenter Files 0 false ',
      'dragover Files 0 false ',
      "drop Files 1 true #{File.basename(file)} true #{File.size(file)}",
      'after 0 0'
    ])
  end

  # A drop from outside the page: its effects "uninitialized" (HTML's start for any drag) and its dropEffect set per
  # event — "copy" over the page, the drag operation at the drop; getAsFile() a new File over the pick's data, read
  # only when read (one whose file is gone by then cannot be); a format given twice the last one, as setData has it.
  it "runs a drop's drag operation, and gives its files unread" do
    session.visit '/'
    file = Tempfile.new('dropped')
    file.write('dropped')
    file.flush
    session.execute_script(<<~JS)
      window.__drop = [];
      const z = document.getElementById('z');
      for (const type of ['dragenter', 'dragover', 'drop']) {
        z.addEventListener(type, (e) => {
          const dt = e.dataTransfer;
          __drop.push([type, dt.effectAllowed, dt.dropEffect].join(' '));
          if (type === 'dragover') e.preventDefault();
          if (type === 'drop') {
            const copy = window.__copy = dt.items[0].getAsFile();
            __drop.push([copy === dt.files[0], copy.name === dt.files[0].name, copy.size === dt.files[0].size].join(' '));
          }
        });
      }
    JS
    session.find('#z').drop(file.path)
    expect(session.evaluate_script('__drop')).to eq([
      'dragenter uninitialized copy',
      'dragover uninitialized copy',
      'drop uninitialized copy',
      'false true true'
    ])
    file.close!
    expect(session.evaluate_async_script('const done = arguments[0]; __copy.text().then(() => done("read"), (e) => done(e.name))')).to eq('NotFoundError')
  end

  it 'drops a format given twice as its last value' do
    session.visit '/'
    session.execute_script("document.getElementById('z').addEventListener('drop', (e) => { window.__got = [e.dataTransfer.types, e.dataTransfer.getData('text/plain')]; }); document.getElementById('z').addEventListener('dragover', (e) => e.preventDefault())")
    session.find('#z').drop({'text/plain' => 'a'}, {'TEXT/PLAIN' => 'b'})
    expect(session.evaluate_script('__got')).to eq([['text/plain'], 'b'])
  end

  # The drop-to-upload pattern: an input given a drop's FileList keeps its selection whatever is read of the
  # DataTransfer later.
  it 'keeps a dropped selection, and reports the drop\'s operation' do
    session.visit '/'
    session.execute_script(<<~JS)
      const input = document.createElement('input');
      input.type = 'file';
      document.body.append(input);
      const z = document.getElementById('z');
      z.addEventListener('dragover', (e) => e.preventDefault());
      z.addEventListener('drop', (e) => {
        e.preventDefault();
        input.files = e.dataTransfer.files;
        setTimeout(() => { window.__later = [e.dataTransfer.files.length, input.files.length]; });
      });
    JS
    session.find('#z').drop(File.expand_path(__FILE__))
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 10))')
    expect(session.evaluate_script('__later')).to eq([0, 1])
  end

  # (…a path there is no file at refused before anything is dragged, as `attach_file` refuses it)
  it 'refuses to drop a file that does not exist, before any event' do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__seen = [];
      for (const type of ['pointermove', 'dragenter', 'dragover', 'drop', 'dragleave']) document.addEventListener(type, () => __seen.push(type));
    JS
    expect { session.find('#z').drop('/nonexistent/csim-drop.txt') }.to raise_error(Capybara::FileNotFound, %r{/nonexistent/csim-drop\.txt})
    expect { session.find('#z').drop(Pathname.new('/nonexistent/csim-drop.txt'), File.expand_path(__FILE__)) }.to raise_error(Capybara::FileNotFound)
    expect(session.evaluate_script('__seen')).to eq([])
  end

  # An in-page drag's dropEffect per event: "none" at dragstart, "move" over the target (Chrome 159, Firefox 162), and at
  # dragend the operation the drop left — its own dropEffect where it was canceled.
  it "reports an in-page drag's dropEffect, the drop's at dragend" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__fx = [];
      const src = document.createElement('div');
      src.id = 'src';
      src.draggable = true;
      src.textContent = 'drag me';
      document.body.prepend(src);
      const z = document.getElementById('z');
      const log = (e) => __fx.push(e.type + ' ' + e.dataTransfer.dropEffect);
      src.addEventListener('dragstart', log);
      src.addEventListener('dragend', log);
      z.addEventListener('dragover', (e) => { log(e); e.preventDefault(); });
      z.addEventListener('drop', (e) => { log(e); e.dataTransfer.dropEffect = 'copy'; e.preventDefault(); });
    JS
    session.find('#src').drag_to(session.find('#z'), html5: true)
    expect(session.evaluate_script('__fx')).to eq(['dragstart none', 'dragover move', 'dragover move', 'drop move', 'dragend copy'])
  end

  # HTML "clean up after running script" after each callback, inside DOM "inner invoke" — before the current event is
  # restored: a microtask the first of a button's listeners queued runs before its second, and sees `window.event`.
  it "runs a listener's microtasks before the next listener, while window.event is still the event" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__order = [];
      const b = document.getElementById('btn');
      b.addEventListener('click', () => {
        __order.push('l1');
        Promise.resolve().then(() => __order.push('m1:' + (window.event ? window.event.type : 'none')));
      });
      b.addEventListener('click', () => __order.push('l2'));
      document.body.addEventListener('click', () => __order.push('body'));
    JS
    session.find('#btn').click
    expect(session.evaluate_script('__order')).to eq(%w[l1 m1:click l2 body])
  end

  # …and of the events the UA fires as it handles the click — the checkbox's input and change, a form's submit — which
  # run with no script on the stack as the click's own listeners do.
  it "runs the microtasks of a click's change and submit listeners before the next listener" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__order = [];
      const later = (name, e) => Promise.resolve().then(() => __order.push(name + ':' + (window.event === e ? e.type : 'none')));
      const cb = document.getElementById('cb');
      cb.addEventListener('change', (e) => { __order.push('c1'); later('mc1', e); });
      cb.addEventListener('change', () => __order.push('c2'));
      const form = document.createElement('form');
      form.action = 'javascript:void 0';
      form.addEventListener('submit', (e) => { e.preventDefault(); __order.push('s1'); later('ms1', e); });
      form.addEventListener('submit', () => __order.push('s2'));
      form.appendChild(document.createElement('button')).id = 'go';
      document.body.appendChild(form);
    JS
    session.find('#cb').click
    session.find('#go').click
    expect(session.evaluate_script('__order')).to eq(%w[c1 mc1:change c2 s1 ms1:submit s2])
  end

  # The checkpoint runs inside the call, a passive listener's still passive: a microtask it queued cancels nothing.
  it "leaves a passive listener's microtasks passive" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.getElementById('cb').addEventListener('click', (e) => Promise.resolve().then(() => e.preventDefault()), {passive: true});
    JS
    session.find('#cb').click
    expect(session.evaluate_script("document.getElementById('cb').checked")).to be(true)
  end

  # A label's click forwarded to its control is a step of the click: the user's drains between the control's listeners,
  # the testdriver shim's — a page's script on the stack — drains nothing.
  it "drains a label's forwarded click as it drains the label's" do
    session.visit '/'
    session.execute_script(<<~JS)
      window.__order = [];
      const cb = document.getElementById('cb');
      const lb = document.body.appendChild(document.createElement('label'));
      lb.id = 'lb';
      lb.htmlFor = 'cb';
      lb.textContent = 'label';
      const first = (name) => () => { __order.push(name); Promise.resolve().then(() => __order.push('m' + name)); };
      cb.addEventListener('click', first('k1'));
      cb.addEventListener('click', () => __order.push('k2'));
      cb.addEventListener('change', first('c1'));
      cb.addEventListener('change', () => __order.push('c2'));
    JS
    session.find('#lb').click
    user = session.evaluate_script('__order.splice(0)')
    scripted = session.evaluate_script(<<~JS)
      (() => {
        RustyRacer.steps.dispatchTrusted(document.getElementById('lb'), new MouseEvent('click', {bubbles: true, cancelable: true}));
        __order.push('after');
        return __order.slice();
      })()
    JS
    expect([user, scripted]).to eq([%w[k1 mk1 k2 c1 mc1 c2], %w[k1 k2 c1 c2 after]])
  end
end
