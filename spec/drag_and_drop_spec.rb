# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# HTML's drag-and-drop processing model as the mouse pointer runs it (pointer.rs, drag_and_drop.rs): a press on what can
# be dragged and a move begin a drag — `dragstart`, the pointer canceled — every later move is an iteration (`drag` at the
# source node, `dragenter` at the element the pointer is over with `dragleave` at the one before, `dragover` there), and
# the release drops or leaves, then `dragend`. `drag_to` is that pointer: a press, a small move, the target's edge, its
# centre, a release. Orders as Chrome and Firefox fire them for real input (Playwright, 2026-12-09): the pointer's move
# before `dragstart`, `pointercancel` right after it, the first iteration over the source itself, no `mouseup` or `click`
# for a press that became a drag; a canceled `dragstart` leaves the pointer's moves and its release, a click at what the
# press and the release share.
RSpec.describe 'drag and drop' do
  html = <<~HTML
    <!DOCTYPE html><meta charset="utf-8">
    <style>body{margin:0} #src,#dst,#in{position:absolute;width:100px;height:100px;top:50px} #src{left:20px} #dst{left:500px}
    #in{left:10px;top:10px;width:20px;height:20px}</style>
    <div id="src" draggable="true">src</div><div id="dst"><div id="in"></div></div>
    <script>
      window.log = [];
      window.hooks = {};
      const name = (n) => n && n.nodeType === 1 ? (n.id || n.localName) : null;
      for (const type of ['pointerdown', 'pointerup', 'pointercancel', 'pointerover', 'pointerout', 'pointerleave', 'pointermove',
                          'lostpointercapture', 'mousedown', 'mouseup', 'mousemove', 'mouseover', 'mouseout', 'click', 'dragstart',
                          'drag', 'dragenter', 'dragover', 'dragleave', 'drop', 'dragend'])
        window.addEventListener(type, (e) => {
          let line = type + '@' + name(e.target);
          if (e instanceof DragEvent) line += ' ' + e.dataTransfer.dropEffect + (e.relatedTarget ? ' rel=' + name(e.relatedTarget) : '');
          log.push(line);
          const hook = hooks[type];
          if (hook) hook(e);
        }, true);
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  def drag(script = '', to: '#dst', **opts)
    session.visit('/')
    session.execute_script(script)
    session.find('#src').drag_to(session.find(to), **opts)
    log = session.evaluate_script('log')
    log.drop(log.index('pointerdown@src'))
  end

  let(:begun) do
    [
      'pointerdown@src', 'mousedown@src', 'pointermove@src', 'mousemove@src', 'dragstart@src none', 'pointercancel@src',
      'pointerout@src', 'pointerleave@src', 'pointerleave@body', 'pointerleave@html', 'drag@src none', 'dragenter@src move',
      'dragover@src move'
    ]
  end
  let(:over) { ['drag@src none', 'dragenter@dst move rel=src', 'dragleave@src none rel=dst', 'dragover@dst move', 'drag@src none', 'dragover@dst move'] }
  let(:back) { ['pointerover@dst', 'mouseout@src', 'mouseover@dst', 'pointermove@dst', 'mousemove@dst'] }

  it 'drops where the last dragover was canceled, whatever dragenter was' do
    expect(drag('hooks.dragover = (e) => e.preventDefault()')).to eq(
      begun + over + ['drop@dst move', 'dragend@src none'] + back
    )
  end

  it 'leaves the target where no dragover was canceled' do
    expect(drag('hooks.dragenter = (e) => e.preventDefault()')).to eq(
      begun + over + ['dragleave@dst none', 'dragend@src none'] + back
    )
  end

  # HTML: "Fire a DND event named drag at the source node. If this event is canceled, the user agent must set the
  # current drag operation to "none"", and "if the drag event was canceled, then this will be the last iteration".
  # (Chrome drops all the same.)
  it 'ends the drag with no operation where a drag event is canceled' do
    script = 'hooks.dragover = (e) => e.preventDefault(); hooks.drag = (e) => { if (window.over) e.preventDefault(); }; hooks.dragenter = (e) => { window.over = e.target.id === "dst"; }'
    expect(drag(script)).to eq(
      begun + ['drag@src none', 'dragenter@dst move rel=src', 'dragleave@src none rel=dst', 'dragover@dst move', 'drag@src none', 'dragleave@dst none', 'dragend@src none'] + back
    )
  end

  # (…the current target element is one a `dragenter` was fired at: none before the first, so a drag its first `drag`
  # event ends leaves nothing)
  it 'fires no dragleave where the first drag event is canceled' do
    expect(drag('hooks.drag = (e) => e.preventDefault()').grep(/^drag/)).to eq(['dragstart@src none', 'drag@src none', 'dragend@src none'])
  end

  # The element a `dragenter` was fired at is the current target element whether or not it was canceled, as Chrome,
  # Firefox and Safari have it: a drop zone that cancels `dragover` alone is dropped on. HTML has one that is not
  # canceled hand the target to the body: "Otherwise: Fire a DND event named dragenter at the body element, if there is
  # one, or at the Document object, if not. Then, set the current target element to the body element, regardless of
  # whether that event was canceled or not." html/editing/dnd drop/001-006.xhtml, drop/029.html and
  # events/pointer-suppression.html expect the browsers' sequence, and whatwg/html#11608 (open) proposes aligning the
  # text; re-check when it resolves.
  it 'keeps an element the current target whether or not its dragenter was canceled' do
    expect(drag('hooks.dragover = (e) => { if (e.target.id === "dst") e.preventDefault(); }').grep(/^drag|^drop/)).to eq(
      [
        'dragstart@src none', 'drag@src none', 'dragenter@src move', 'dragover@src move', 'drag@src none',
        'dragenter@dst move rel=src', 'dragleave@src none rel=dst', 'dragover@dst move', 'drag@src none', 'dragover@dst move',
        'drop@dst move', 'dragend@src none'
      ]
    )
  end

  it 'enters the innermost element under the pointer, and leaves the one before' do
    session.visit('/')
    session.execute_script('hooks.dragover = (e) => e.preventDefault()')
    session.find('#src').drag_to(session.find('#in'))
    log = session.evaluate_script('log').grep(/dragenter|dragleave|drop/)
    expect(log).to eq(['dragenter@src move', 'dragenter@in move rel=src', 'dragleave@src none rel=in', 'drop@in move'])
  end

  # SortableJS makes its item draggable as it is pressed: what the press drags is asked at the move that begins the drag.
  it 'drags an element a listener of the press made draggable' do
    expect(drag('src.draggable = false; hooks.pointerdown = () => { src.draggable = true; }')).to include('dragstart@src none')
  end

  it 'passes the time of delay: after the press and before the release' do
    script = "hooks.dragover = (e) => e.preventDefault(); const t0 = performance.now(); for (const type of ['mousedown', 'dragstart', 'drop']) hooks[type] = () => log.push(type + ':' + Math.round((performance.now() - t0) / 100))"
    session.visit('/')
    session.execute_script(script)
    session.find('#src').drag_to(session.find('#dst'), delay: 0.3)
    expect(session.evaluate_script('log').grep(/:\d/)).to eq(['mousedown:0', 'dragstart:3', 'drop:6'])
  end

  # What a press in a draggable element might be taken for drags all the same — a text field, a textarea, a checkbox, an
  # editable element: Chrome (Firefox for the text field and the editable element; real input, 2026-12-09) — but a
  # `<select>`, which both leave alone.
  it 'drags a draggable element pressed in its text field or its button, and nothing pressed in its select' do
    session.visit('/')
    session.execute_script('src.innerHTML = \'<input id="field" value="text"><button id="button">b</button><select id="choice"><option>one</option></select>\'')
    drags = %w[field button choice].map {|id|
      session.execute_script('log.length = 0')
      session.find("##{id}").drag_to(session.find('#dst'))
      session.evaluate_script('log').include?('dragstart@src none')
    }
    expect(drags).to eq([true, true, false])
  end

  # Where html/editing/dnd/interactiveelements and one browser agree (real input, 2026-12-09): a press on the text of a
  # textarea or an editable element selects (Chrome; Firefox drags), one on a text control's border is no drag wherever
  # the pointer goes (Firefox; Chrome drags). A text field pressed on its text, an editable element on its border, and either
  # pressed off its text drag in both.
  it "keeps a press on an editor's text, or on a text control's border, from dragging", engine_global: true do
    session.visit('/')
    session.execute_script(<<~JS)
      const box = 'position:absolute;width:200px;border:1px solid;border-top-width:20px;padding:0;margin:0;font:16px monospace;';
      document.body.insertAdjacentHTML('beforeend', `
        <div id="wrap" draggable="true" style="position:absolute;left:0;top:200px;width:600px;height:200px">
          <textarea id="area" style="${box}left:10px;top:10px;height:80px">Dummy</textarea>
          <div id="editor" contenteditable style="${box}left:250px;top:10px;height:80px">Dummy</div>
          <input id="field" value="Dummy" style="${box}left:10px;top:120px;height:40px">
        </div>
        <div id="host" draggable="true" contenteditable style="${box}left:250px;top:320px;height:40px">Dummy</div>`);
    JS
    drags = lambda {|(x, y), (dx, dy)|
      session.evaluate_script(<<~JS)
        (() => {
          log.length = 0;
          const act = (phase, x, y) => RustyRacer.steps.pointerAction(phase, document.elementFromPoint(x, y), x, y, 0, {});
          act(1, #{x}, #{y}); act(2, #{x}, #{y}); act(1, #{x + dx}, #{y + dy}); act(4, #{x + dx}, #{y + dy});
          return log.some((l) => l.startsWith('dragstart'));
        })()
      JS
    }
    across, into, away = [12, 0], [0, 20], [0, -40]
    expect(
      {
        area_text:     drags.([14, 236], across),
        area_off_text: drags.([150, 280], across),
        area_border:   drags.([100, 220], into),
        border_away:   drags.([100, 220], away),
        editor_text:   drags.([254, 236], across),
        editor_off:    drags.([400, 280], across),
        editor_border: drags.([350, 220], into),
        field_text:    drags.([14, 349], across),
        field_border:  drags.([100, 330], into),
        host_border:   drags.([350, 330], into)
      }
    ).to eq(
      area_text:     false,
      area_off_text: true,
      area_border:   false,
      border_away:   false,
      editor_text:   false,
      editor_off:    true,
      editor_border: true,
      field_text:    true,
      field_border:  false,
      host_border:   false
    )
  end

  # HTML leaves when a drag starts to the platform; Chrome begins one 4 pixels from the press, Firefox 5, and less is a
  # click in both — measured from the press, so out and back is a click too.
  it "drags from an editor's text where html5: true says so, and only then" do
    started = lambda {|wrap, html5|
      session.visit('/')
      session.execute_script(<<~JS)
        document.body.insertAdjacentHTML('beforeend', `<div id="wrap" ${#{wrap} ? 'draggable="true"' : ''} style="position:absolute;left:0;top:300px">
          <textarea id="area" rows="1" style="width:300px;height:20px">xxxx xxxx xxxx xxxx xxxx xxxx</textarea></div>`);
      JS
      session.find('#area').drag_to(session.find('#dst'), html5: html5)
      session.evaluate_script('log').grep(/^dragstart/).map { _1[/\S+/] }
    }
    expect([started.(true, nil), started.(true, true), started.(false, true)]).to eq([[], ['dragstart@wrap'], ['dragstart@area']])
  end

  it 'begins a drag 4 pixels from the press, and clicks short of that', engine_global: true do
    session.visit('/')
    moved = lambda {|*offsets|
      session.evaluate_script(<<~JS)
        (() => {
          log.length = 0;
          const act = (phase, dx) => RustyRacer.steps.pointerAction(phase, src, 70 + dx, 100, 0, {});
          act(1, 0); act(2, 0); #{offsets.map {|dx| "act(1, #{dx});" }.join(' ')} act(4, #{offsets.last});
          return log.filter((l) => /^dragstart|^click/.test(l)).map((l) => l.split(' ')[0]);
        })()
      JS
    }
    expect([moved.(3), moved.(2, 0, -2), moved.(4)]).to eq([['click@src'], ['click@src'], ['dragstart@src']])
  end

  it 'goes on with a drag whose source a listener took out of the document' do
    script = "hooks.dragover = (e) => e.preventDefault(); hooks.dragstart = () => setTimeout(() => { src.outerHTML = '<div id=placeholder></div>'; })"
    expect(drag(script).grep(/^drag|^drop/)).to eq(['dragstart@src none', 'dragenter@dst move', 'dragover@dst move', 'dragover@dst move', 'drop@dst move'])
    script = "hooks.dragover = (e) => e.preventDefault(); hooks.dragstart = () => { src.outerHTML = '<div id=placeholder></div>'; }"
    expect(drag(script).grep(/^drag|^drop/)).to eq(['dragstart@src none', 'dragenter@dst move', 'dragover@dst move', 'dragover@dst move', 'drop@dst move'])
    # (…the current target element before, gone, is the related target all the same: HTML names it, connected or not)
    script = "hooks.dragover = (e) => { e.preventDefault(); if (e.target.id === 'src') src.remove(); }"
    expect(drag(script).grep(/^dragenter@dst/)).to eq(['dragenter@dst move rel=src'])
  end

  it 'ends a drag its command abandoned — its frame removed under it — and holds no button after' do
    inner = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><div id="src" draggable="true" style="width:100px;height:40px">s</div><div id="dst" style="width:100px;height:40px">d</div>
      <script>addEventListener('dragstart', () => setTimeout(() => parent.document.getElementById('frame').remove()));</script>
    HTML
    outer = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><iframe id="frame" src="/inner" width="300" height="150"></iframe><div id="c" style="width:100px;height:40px">c</div>
      <script>window.log = []; for (const type of ['pointermove', 'dragenter', 'dragover', 'click']) addEventListener(type, (e) => log.push(type + '@' + e.target.id), true);</script>
    HTML
    framed = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/inner' ? inner : outer]] })
    framed.visit('/')
    expect { framed.within_frame('frame') { framed.find('#src').drag_to(framed.find('#dst')) } }.to raise_error(Capybara::Simulated::StaleElement)
    framed.find('#c').hover
    framed.find('#c').click
    expect(framed.evaluate_script('log').uniq).to eq(['pointermove@c', 'click@c'])
  end

  # A listener that never returns, ended by the call watchdog: the command fails, and the drag ends from where its end had
  # come — once — and leaves the pointer to the next command.
  it 'ends a drag a listener stopped, from where its end had come, and holds no button after' do
    stub_const('Capybara::Simulated::V8Runtime::CALL_TIMEOUT_MS', 1000)
    ended = lambda {|script|
      expect { drag("hooks.dragover = (e) => e.preventDefault(); #{script}") }.to raise_error(RustyRacer::ScriptTerminatedError)
      ends = session.evaluate_script('log').grep(/^(drop|dragleave@dst|dragend)/).map { _1[/\S+/] }
      session.execute_script('log.length = 0; hooks = {}')
      session.find('#in').click
      [ends, session.evaluate_script('log').grep(/^(click|drag)/)]
    }
    expect(ended.("hooks.drop = () => { if (!window.o) { window.o = 1; for (;;) {} } }")).to eq([['drop@dst', 'dragend@src'], ['click@in']])
    expect(ended.("hooks.dragend = () => { if (!window.o) { window.o = 1; for (;;) {} } }")).to eq([['drop@dst', 'dragend@src'], ['click@in']])
    expect(ended.("hooks.dragend = () => { for (;;) {} }")).to eq([['drop@dst', 'dragend@src'], ['click@in']])
    script = "hooks.dragover = (e) => { e.preventDefault(); if (e.target.id === 'dst' && !window.o) { window.o = 1; for (;;) {} } }; hooks.dragleave = () => { for (;;) {} }"
    expect(ended.(script)).to eq([['dragleave@dst'], ['click@in']])
  end

  it 'ends a drop from outside the page a listener stopped' do
    stub_const('Capybara::Simulated::V8Runtime::CALL_TIMEOUT_MS', 1000)
    session.visit('/')
    session.execute_script('hooks.dragover = (e) => { for (;;) {} }')
    expect { session.find('#dst').drop('text/plain' => 'outside') }.to raise_error(RustyRacer::ScriptTerminatedError)
    session.execute_script('log.length = 0; hooks = {}')
    session.find('#in').click
    expect(session.evaluate_script('log').grep(/^(click|drag)/)).to eq(['click@in'])
  end

  it 'ends a drag with the document it began in: a navigation, a reset' do
    session.visit('/')
    session.execute_script("hooks.dragstart = () => { location.href = '/?next'; }")
    session.find('#src').drag_to(session.find('#dst'))
    expect(session).to have_current_path('/?next')
    session.find('#in').hover
    expect(session.evaluate_script('log')).to include('pointermove@in').and(satisfy {|log| log.grep(/^drag/).empty? })
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('log')).to include('dragstart@src none', 'dragend@src none')
  end

  it "seeds the drag of an image in a link with the link's URL" do
    session.visit('/')
    session.execute_script(<<~JS)
      src.outerHTML = '<a href="/there" style="position:absolute;left:20px;top:50px"><img id="src" width="100" height="100" src="data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw=="></a>';
      hooks.dragstart = (e) => { window.seeded = [e.target.localName, e.dataTransfer.getData('text/uri-list')]; };
    JS
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('seeded')).to eq(['img', 'http://www.example.com/there'])
  end

  it "reports the drop's dropEffect at dragend where the drop was canceled" do
    script = "hooks.dragover = (e) => { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; }; hooks.drop = (e) => e.preventDefault()"
    expect(drag(script).last(7)).to eq(['drop@dst move', 'dragend@src move'] + back)
  end

  it 'leaves the pointer to the page where dragstart is canceled' do
    expect(drag('hooks.dragstart = (e) => e.preventDefault()')).to eq(
      [
        'pointerdown@src', 'mousedown@src', 'pointermove@src', 'mousemove@src', 'dragstart@src none', 'pointerout@src', 'pointerleave@src',
        'pointerover@dst', 'mouseout@src', 'mouseover@dst', 'pointermove@dst', 'mousemove@dst', 'pointermove@dst', 'mousemove@dst',
        'pointerup@dst', 'mouseup@dst', 'click@body'
      ]
    )
  end

  # (…a capture the press asked for is the pointer's before its next event, Pointer Events §4.1.3.2, and lost with the
  # `pointercancel`)
  it 'takes a pending pointer capture before the move that begins the drag, and loses it as the drag begins' do
    session.visit('/')
    session.execute_script(<<~JS)
      hooks.pointerdown = (e) => e.target.setPointerCapture(e.pointerId);
      for (const type of ['gotpointercapture', 'lostpointercapture']) window.addEventListener(type, (e) => log.push(type + '@' + e.target.id), true);
    JS
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('log').drop_while {|l| l != 'pointerdown@src' }.first(8)).to eq(
      ['pointerdown@src', 'mousedown@src', 'gotpointercapture@src', 'pointermove@src', 'mousemove@src', 'dragstart@src none', 'pointercancel@src', 'lostpointercapture@src']
    )
    expect(session.evaluate_script('src.hasPointerCapture(1)')).to be(false)
  end

  it 'fires a pointercancel that bubbles, is not cancelable, and holds the button the press held' do
    session.visit('/')
    session.execute_script('hooks.pointercancel = (e) => { window.cancel = [e.bubbles, e.cancelable, e.composed, e.button, e.buttons, e.pressure, e.clientX, e.pointerId, e.pointerType]; }')
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('cancel')).to eq([true, false, true, -1, 1, 0.5, 75, 1, 'mouse'])
  end

  it 'fires drag events that are composed, dragleave and dragend not cancelable, at the point of the pointer' do
    session.visit('/')
    session.execute_script(<<~JS)
      window.seen = {};
      for (const type of ['dragstart', 'drag', 'dragenter', 'dragover', 'dragleave', 'dragend'])
        window.addEventListener(type, (e) => { seen[type] = [e.bubbles, e.cancelable, e.composed, e.clientX, e.clientY, e.buttons, e.view === window, e.isTrusted]; });
    JS
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('seen')).to eq(
      'dragstart' => [true, true, true, 75, 100, 1, true, true],
      'drag'      => [true, true, true, 550, 100, 0, true, true],
      'dragenter' => [true, true, true, 500, 100, 0, true, true],
      'dragover'  => [true, true, true, 550, 100, 0, true, true],
      'dragleave' => [true, false, true, 550, 100, 0, true, true],
      'dragend'   => [true, false, true, 550, 100, 0, true, true]
    )
  end

  it 'holds the drop modifiers from the approach on' do
    session.visit('/')
    session.execute_script('window.keys = []; for (const type of ["dragstart", "dragenter", "drop", "dragend"]) window.addEventListener(type, (e) => keys.push(type + ":" + e.altKey))')
    session.execute_script('hooks.dragover = (e) => e.preventDefault()')
    session.find('#src').drag_to(session.find('#dst'), drop_modifiers: :alt)
    expect(session.evaluate_script('keys')).to eq(['dragstart:false', 'dragenter:true', 'dragenter:true', 'drop:true', 'dragend:true'])
  end

  it 'makes the store read/write at dragstart, protected over the target, read-only at the drop, and gone after' do
    session.visit('/')
    session.execute_script(<<~JS)
      window.got = [];
      hooks.dragstart = (e) => { e.dataTransfer.setData('text/plain', 'payload'); window.dt = e.dataTransfer; };
      hooks.dragover = (e) => { e.preventDefault(); e.dataTransfer.setData('text/plain', 'x'); got.push('over:' + e.dataTransfer.getData('text/plain') + ':' + e.dataTransfer.types); };
      hooks.drop = (e) => { e.dataTransfer.setData('text/plain', 'x'); got.push('drop:' + e.dataTransfer.getData('text/plain')); };
    JS
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('got')).to eq(['over::text/plain', 'over::text/plain', 'over::text/plain', 'drop:payload'])
    expect(session.evaluate_script('[dt.types.length, dt.getData("text/plain"), dt.items.length]')).to eq([0, '', 0])
  end

  # (…a drag's default dropEffect "move" whatever is dragged, where HTML has "copy", and "link" for a link: Chrome 159, Firefox
  # 162, real input, 2026-12-29)
  it "seeds a link's drag with its URL and its markup" do
    session.visit('/')
    session.execute_script(<<~JS)
      src.outerHTML = '<a id="src" href="/there?a=1" style="position:absolute;left:20px;top:50px;width:100px;height:100px">l</a>';
      hooks.dragstart = (e) => { window.seeded = [e.dataTransfer.getData('text/uri-list'), e.dataTransfer.getData('text'), [...e.dataTransfer.types], e.dataTransfer.getData('text/html')]; };
      hooks.dragover = (e) => { window.effect = e.dataTransfer.dropEffect; };
    JS
    session.find('#src').drag_to(session.find('#dst'))
    url = 'http://www.example.com/there?a=1'
    *seeded, markup = session.evaluate_script('seeded')
    expect(seeded).to eq([url, url, %w[text/uri-list text/plain text/html]])
    expect(markup).to match(/\A<a [^>]*>l<\/a>\z/)
    expect(session.evaluate_script('effect')).to eq('move')
  end

  it "plays the pointer's moves alone where the press was prevented or nothing is draggable" do
    moves = [
      'pointerout@src', 'pointerleave@src', 'pointerover@dst', 'mouseout@src', 'mouseover@dst', 'pointermove@dst', 'mousemove@dst',
      'pointermove@dst', 'mousemove@dst', 'pointerup@dst', 'mouseup@dst', 'click@body'
    ]
    pressed = ['pointerdown@src', 'mousedown@src', 'pointermove@src', 'mousemove@src']
    expect(drag('src.draggable = false')).to eq(pressed + moves)
    expect(drag('hooks.mousedown = (e) => e.preventDefault()')).to eq(pressed + moves)
  end

  it "runs the page's timers between the press, the approach and the release" do
    script = <<~JS
      hooks.dragover = (e) => e.preventDefault();
      for (const type of ['dragstart', 'dragenter', 'drop']) window.addEventListener(type, () => setTimeout(() => log.push('timer:' + type), 0));
    JS
    log = drag(script).grep(/timer|dragenter|drop|dragend|^drag@/)
    expect(log).to eq(
      [
        'timer:dragstart', 'drag@src none', 'dragenter@src move', 'drag@src none', 'dragenter@dst move rel=src', 'drag@src none',
        'timer:dragenter', 'timer:dragenter', 'drop@dst move', 'dragend@src none', 'timer:drop'
      ]
    )
  end

  it 'drops a drag from outside the page at the centre of the element, with no source node' do
    session.visit('/')
    session.execute_script('hooks.dragover = (e) => e.preventDefault(); hooks.drop = (e) => { window.at = [e.clientX, e.clientY, e.dataTransfer.getData("text/plain")]; }')
    session.find('#dst').drop('text/plain' => 'outside')
    expect(session.evaluate_script('log')).to eq(['dragenter@dst copy', 'dragover@dst copy', 'drop@dst copy'])
    expect(session.evaluate_script('at')).to eq([550, 100, 'outside'])
    session.execute_script('log.length = 0; hooks.dragover = null')
    session.find('#dst').drop('text/plain' => 'outside')
    expect(session.evaluate_script('log')).to eq(['dragenter@dst copy', 'dragover@dst copy', 'dragleave@dst none'])
  end
end
