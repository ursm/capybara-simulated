# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A user's drag of what is selected — a press on the selection, and a move (pointer.rs `dragged_selection`) — and the default
# action of a `drop` in a text control or an editing host: Chrome 159 and Firefox 162, real input in a window, 2026-12-29. What
# is dragged is deleted from the editor it was selected in, and then inserted where it is dropped, both between the `drop` and
# the `dragend`, where HTML has the deletion after the `dragend`; and copied out of the page's text, out of or into a frame's
# document, or with Control held. Where the two part: the caret is left at the end of what was inserted (Firefox; Chrome selects
# it), and in `drop` a page's `dropEffect` is taken (HTML, Firefox).
RSpec.describe 'a drag of what is selected' do
  html = <<~HTML
    <!DOCTYPE html><meta charset="utf-8">
    <style>
      body { margin: 0; font: 20px/30px sans-serif; text-align: center }
      input, textarea { display: block; width: 300px; font: inherit; text-align: inherit; padding: 0; margin: 0 }
      #page, #ed, #ed2, #none { width: 600px; min-height: 30px } iframe { width: 400px; height: 100px; border: 0; display: block }
    </style>
    <p id="page">alpha <b id="b">bravo</b> charlie</p>
    <input id="t" value="abcd"><textarea id="ta" rows="1">wxyz</textarea>
    <div id="ed" contenteditable>one <i id="i">two</i> three</div><div id="ed2" contenteditable>pqrs</div><div id="none">none</div>
    <script>
      const log = top.log ??= [];
      window.hooks = {};
      const name = (n) => n && (n.nodeType === 3 ? JSON.stringify(n.data) : n.id || n.localName);
      const point = (n, o) => name(n) + ':' + o;
      window.selected = () => {
        const a = document.activeElement, s = getSelection();
        return a.value === undefined ? [name(a), s.toString(), point(s.focusNode, s.focusOffset)] : [a.id, a.selectionStart, a.selectionEnd];
      };
      for (const type of ['dragstart', 'drop', 'dragend', 'beforeinput', 'input', 'change', 'focus', 'click'])
        document.addEventListener(type, (e) => {
          let line = type + '@' + name(e.target);
          if (e instanceof DragEvent) line += ' ' + e.dataTransfer.dropEffect;
          if (e instanceof InputEvent) {
            line += ' ' + e.inputType + ' ' + (e.data ?? (e.dataTransfer && [...e.dataTransfer.types].join()));
            line += e.getTargetRanges().map((r) => ' ' + point(r.startContainer, r.startOffset) + '-' + point(r.endContainer, r.endOffset)).join('');
          }
          log.push(line);
          hooks[type]?.(e);
        }, true);
    </script>
  HTML
  let(:session) {
    simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/framed' ? html.sub('<div id="none">', '<iframe id="f" src="/"></iframe><div id="none">') : html]] })
  }

  text_of = ->(id) { "getSelection().selectAllChildren(#{id})" }
  before { session.visit '/' }

  # The log of a drag from the centre of `from` to that of `to`, `select` run first.
  def drag(select, from, to, script = '', **opts)
    session.execute_script("#{select}; #{script}; log.length = 0")
    session.find(from).drag_to(session.find(to), **opts)
    session.evaluate_script('log')
  end

  def selected = session.evaluate_script('selected()')
  def html(id) = session.evaluate_script("#{id}.innerHTML")

  it 'moves it from an editing host into a field' do
    expect(drag("ed.focus(); #{text_of.('i')}", '#i', '#t')).to eq(
      [
        'dragstart@"two" none', 'drop@t move', 'beforeinput@ed deleteByDrag null "two":0-"two":3', 'input@ed deleteByDrag null',
        'focus@t', 'beforeinput@t insertFromDrop two', 'input@t insertFromDrop two', 'dragend@ed move'
      ]
    )
    expect(session.find('#t').value).to eq('abtwocd')
    expect(html('ed')).not_to include('two')
    expect(selected).to eq(['t', 5, 5])
  end

  it 'moves it from a field into another, and each takes its own part back' do
    expect(drag('t.select()', '#t', '#ta')).to eq(
      [
        'dragstart@t none', 'drop@ta move', 'beforeinput@t deleteByDrag null', 'input@t deleteByDrag null', 'change@t', 'focus@ta',
        'beforeinput@ta insertFromDrop abcd', 'input@ta insertFromDrop abcd', 'dragend@t move'
      ]
    )
    expect(session.evaluate_script('[t.value, ta.value]')).to eq(['', 'wxabcdyz'])
    session.find('#ta').send_keys([:control, 'z'])
    expect(session.evaluate_script('[t.value, ta.value]')).to eq(['', 'wxyz'])
  end

  it 'moves markup between editing hosts, one step to undo' do
    before = [html('ed'), html('ed2')]
    log    = drag("ed.focus(); #{text_of.('i')}", '#i', '#ed2')
    expect(log.grep(/insert/)).to eq(
      ['beforeinput@ed2 insertFromDrop text/html,text/plain "pqrs":2-"pqrs":2', 'input@ed2 insertFromDrop text/html,text/plain']
    )
    expect(html('ed2')).to eq('pq<i id="i">two</i>rs')
    expect(selected).to eq(['ed2', '', '"two":3'])
    session.execute_script("document.execCommand('undo')")
    expect([html('ed'), html('ed2')]).to eq(before)
  end

  it 'moves it within a field to where it is dropped, one step to undo', engine_global: true do
    session.execute_script(<<~JS)
      t.style.cssText = 'font: 20px monospace; text-align: left';
      b.innerHTML = '<span id="m" style="font: 20px monospace">m</span>';
      window.char = m.getBoundingClientRect().width;
      t.value = 'one two six'; t.focus(); t.setSelectionRange(0, 4); log.length = 0;
      const at = (n) => [t.getBoundingClientRect().left + n * char, t.getBoundingClientRect().top + 10];
      const act = (phase, n) => RustyRacer.steps.pointerAction(phase, t, ...at(n), 0, {});
      act(1, 2); act(2, 2); act(1, 4); act(1, 8); act(4, 8);
    JS
    expect(session.evaluate_script('log').grep(/input|drag|drop/)).to eq(
      [
        'dragstart@t none', 'drop@t move', 'beforeinput@t deleteByDrag null', 'input@t deleteByDrag null', 'beforeinput@t insertFromDrop one ',
        'input@t insertFromDrop one ', 'dragend@t move'
      ]
    )
    expect(session.evaluate_script('[t.value, ...selected()]')).to eq(['two one six', 't', 8, 8])
    session.find('#t').send_keys([:control, 'z'])
    expect(session.evaluate_script('[t.value, ...selected()]')).to eq(['one two six', 't', 0, 4])
  end

  it 'copies the text of the page, or with Control held' do
    log = drag(text_of.('b'), '#b', '#t')
    expect(log).to eq(['dragstart@"bravo" none', 'drop@t copy', 'focus@t', 'beforeinput@t insertFromDrop bravo', 'input@t insertFromDrop bravo', 'dragend@"bravo" copy'])
    expect(html('b')).to eq('bravo')
    log = drag("ed.focus(); #{text_of.('i')}", '#i', '#ta', drop_modifiers: [:control])
    expect(log.grep(/drop|delete|dragend/i)).to eq(['drop@ta copy', 'beforeinput@ta insertFromDrop two', 'input@ta insertFromDrop two', 'dragend@"two" copy'])
    expect(html('i')).to eq('two')
  end

  it 'drops nothing where nothing is edited, nor in what is dragged itself' do
    %w[#none #i #t].each do |to|
      log = drag("ed.focus(); #{text_of.('i')}", '#i', to, 't.readOnly = true')
      expect(log).to eq(['dragstart@"two" none', 'dragend@"two" none']), to
      expect(session.evaluate_script('getSelection().toString()')).to eq('two')
    end
  end

  it 'leaves out what a listener cancels' do
    cancels = lambda {|hook|
      session.visit '/'
      log = drag("ed.focus(); #{text_of.('i')}", '#i', '#t', hook)
      [log.grep(/^input/).map { |l| l[/\w+By\w+|\w+From\w+/] }, session.find('#t').value, html('ed').include?('two')]
    }
    expect(cancels.("hooks.beforeinput = (e) => { if (e.inputType === 'deleteByDrag') e.preventDefault(); }")).to eq([%w[insertFromDrop], 'abtwocd', true])
    expect(cancels.("hooks.beforeinput = (e) => { if (e.inputType === 'insertFromDrop') e.preventDefault(); }")).to eq([%w[deleteByDrag], 'abcd', false])
    expect(cancels.('hooks.drop = (e) => e.preventDefault()')).to eq([[], 'abcd', true])
    expect(cancels.('hooks.drop = () => getSelection().removeAllRanges()')).to eq([%w[insertFromDrop], 'abtwocd', true])
    expect(cancels.("hooks.drop = (e) => { e.dataTransfer.dropEffect = 'copy'; }")).to eq([%w[insertFromDrop], 'abtwocd', true])
  end

  # (…text/plain, HTML; a host's markup alone enough: Chrome, Firefox)
  it 'inserts what a listener of dragstart put in it, where the editor takes that' do
    sets = ->(type, to) { drag(text_of.('b'), '#b', to, "hooks.dragstart = (e) => { e.dataTransfer.clearData(); e.dataTransfer.setData('#{type}', '<u>x</u>'); }").grep(/^input/).size }
    expect([sets.('text/plain', '#t'), sets.('text/html', '#t'), sets.('text/x', '#ed2'), sets.('text/html', '#ed2')]).to eq([1, 0, 0, 1])
    expect(html('ed2')).to include('<u>x</u>')
  end

  it 'is what a press on a selected link drags, and a draggable element' do
    session.execute_script(%q(b.innerHTML = '<a id="a" href="/x">bravo</a>'))
    expect(drag(text_of.('b'), '#a', '#t').grep(/^dragstart/)).to eq(['dragstart@"bravo" none'])
    expect(session.find('#t').value).to eq('abbravocd')
    session.execute_script("page.draggable = true; b.textContent = 'bravo'")
    expect(drag(text_of.('b'), '#b', '#t').grep(/^dragstart/)).to eq(['dragstart@"bravo" none'])
  end

  it 'moves an image of an editing host' do
    session.execute_script(%q(ed.innerHTML = '<img id="img" width="40" height="20" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">'))
    log = drag('', '#img', '#ed2')
    expect(log.grep(/^input|drop/)).to eq(['drop@ed2 move', 'input@ed deleteByDrag null', 'input@ed2 insertFromDrop text/uri-list,text/plain,text/html'])
    expect([html('ed').include?('<img'), html('ed2').include?('<img')]).to eq([false, true])
  end

  # …the caret set at the release (Chrome, Firefox), but where `mouseup` was canceled.
  it 'stays selected through a press on it, and a click sets the caret there' do
    session.execute_script("ed.focus(); #{text_of.('i')}; document.onmouseup = () => { window.held = getSelection().toString(); }")
    session.find('#i').click
    expect(session.evaluate_script('held')).to eq('two')
    expect(session.evaluate_script('getSelection().isCollapsed')).to be(true)
    session.execute_script("#{text_of.('i')}; document.onmouseup = (e) => e.preventDefault()")
    session.find('#i').click
    expect(session.evaluate_script('getSelection().toString()')).to eq('two')
  end

  it 'is no drag where dragstart is canceled' do
    log = drag("ed.focus(); #{text_of.('i')}", '#i', '#t', 'hooks.dragstart = (e) => e.preventDefault()')
    expect(log.grep(/drag|drop|input/)).to eq(['dragstart@"two" none'])
    expect(session.find('#t').value).to eq('abcd')
  end

  # …copied, whatever it was selected in (Chrome, Firefox), each document's events in its own realm, at its viewport's point.
  it 'is dropped in a frame, and out of one' do
    session.visit '/framed'
    session.execute_script("ed.focus(); #{text_of.('i')}; log.length = 0; f.contentWindow.hooks.drop = (e) => { window.at = [e instanceof f.contentWindow.DragEvent, e.dataTransfer instanceof f.contentWindow.DataTransfer, e.clientX, e.clientY]; }")
    session.execute_script("f.contentWindow.scrollTo(0, f.contentDocument.getElementById('t').getBoundingClientRect().top - 35)")
    session.find('#i').drag_to(session.find('#f'))
    expect(session.evaluate_script('log')).to eq(
      ['dragstart@"two" none', 'drop@t copy', 'focus@t', 'beforeinput@t insertFromDrop two', 'input@t insertFromDrop two', 'dragend@"two" copy']
    )
    expect(session.evaluate_script('at')).to eq([true, true, 200, 50])
    expect(html('i')).to eq('two')
    expect(session.evaluate_script('document.activeElement.id')).to eq('f')
    # (…the frame's centre over the middle of its first line, 600px wide)
    session.execute_script("f.style.height = '30px'; f.contentWindow.scrollTo(100, 20); f.contentWindow.getSelection().selectAllChildren(f.contentDocument.getElementById('b')); log.length = 0")
    session.find('#f').drag_to(session.find('#t'))
    expect(session.evaluate_script('log')).to eq(
      ['change@t', 'dragstart@"bravo" none', 'drop@t copy', 'focus@t', 'beforeinput@t insertFromDrop bravo', 'input@t insertFromDrop bravo', 'dragend@"bravo" copy']
    )
    expect(session.find('#t').value).to eq('abbravocd')
  end

  # (…Chrome 159, 2026-12-29: `dragend` though the document dropped in is gone, and the pointer the page's again)
  it 'ends the drag of a listener that removes the frame it is dropped in' do
    session.visit '/framed'
    session.execute_script(<<~JS)
      none.draggable = true;
      const inside = f.contentDocument;
      inside.addEventListener('dragover', (e) => e.preventDefault());
      inside.addEventListener('drop', (e) => { e.preventDefault(); f.remove(); });
    JS
    expect(drag('', '#none', '#f')).to eq(['dragstart@none none', 'drop@body move', 'dragend@none move'])
    session.find('#ed').hover
    expect(session).to have_css('#ed:hover')
  end
end
