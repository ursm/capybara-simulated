# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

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
      'pointerout@src', 'pointerleave@src', 'pointerleave@body', 'pointerleave@html', 'drag@src none', 'dragenter@src copy',
      'dragover@src copy'
    ]
  end
  let(:over) { ['drag@src none', 'dragenter@dst copy rel=src', 'dragleave@src none rel=dst', 'dragover@dst copy', 'drag@src none', 'dragover@dst copy'] }
  let(:back) { ['pointerover@dst', 'mouseout@src', 'mouseover@dst', 'pointermove@dst', 'mousemove@dst'] }

  it 'drops where the last dragover was canceled, whatever dragenter was' do
    expect(drag('hooks.dragover = (e) => e.preventDefault()')).to eq(
      begun + over + ['drop@dst copy', 'dragend@src none'] + back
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
      begun + ['drag@src none', 'dragenter@dst copy rel=src', 'dragleave@src none rel=dst', 'dragover@dst copy', 'drag@src none', 'dragleave@dst none', 'dragend@src none'] + back
    )
  end

  # (…the current target element is one a `dragenter` was fired at: none before the first, so a drag its first `drag`
  # event ends leaves nothing)
  it 'fires no dragleave where the first drag event is canceled' do
    expect(drag('hooks.drag = (e) => e.preventDefault()').grep(/^drag/)).to eq(['dragstart@src none', 'drag@src none', 'dragend@src none'])
  end

  # A NAMED DIVERGENCE (drag_and_drop.rs `UNCANCELED_DRAGENTER_KEEPS_TARGET`): HTML has a `dragenter` that is not canceled
  # fired again at the body element, which is then the current target element; Chrome and Firefox keep the element.
  it 'keeps an element the current target whether or not its dragenter was canceled, as Chrome and Firefox do' do
    log = drag('hooks.dragover = (e) => e.preventDefault()')
    expect(log.grep(/dragenter|drop/)).to eq(['dragenter@src copy', 'dragenter@dst copy rel=src', 'drop@dst copy'])
  end

  it 'enters the innermost element under the pointer, and leaves the one before' do
    session.visit('/')
    session.execute_script('hooks.dragover = (e) => e.preventDefault()')
    session.find('#src').drag_to(session.find('#in'))
    log = session.evaluate_script('log').grep(/dragenter|dragleave|drop/)
    expect(log).to eq(['dragenter@src copy', 'dragenter@in copy rel=src', 'dragleave@src none rel=in', 'drop@in copy'])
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

  it 'drags nothing from a press in a text field of a draggable element, and a button of one' do
    session.visit('/')
    session.execute_script('src.innerHTML = \'<input id="field" value="text"><button id="button">b</button>\'')
    session.find('#field').drag_to(session.find('#dst'))
    expect(session.evaluate_script('log')).not_to include('dragstart@src none')
    session.execute_script('log.length = 0')
    session.find('#button').drag_to(session.find('#dst'))
    expect(session.evaluate_script('log')).to include('dragstart@src none')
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
    expect(session.evaluate_script('cancel')).to eq([true, false, true, -1, 1, 0.5, 71, 1, 'mouse'])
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
      'dragstart' => [true, true, true, 71, 100, 1, true, true],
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

  it "seeds a link's drag with its URL, a link's dropEffect its default" do
    session.visit('/')
    session.execute_script(<<~JS)
      src.outerHTML = '<a id="src" href="/there?a=1" style="position:absolute;left:20px;top:50px;width:100px;height:100px">l</a>';
      hooks.dragstart = (e) => { window.seeded = [e.dataTransfer.getData('text/uri-list'), e.dataTransfer.getData('text'), [...e.dataTransfer.types]]; };
      hooks.dragover = (e) => { window.effect = e.dataTransfer.dropEffect; };
    JS
    session.find('#src').drag_to(session.find('#dst'))
    url = "http://www.example.com/there?a=1"
    expect(session.evaluate_script('seeded')).to eq([url, url, ['text/uri-list', 'text/plain']])
    expect(session.evaluate_script('effect')).to eq('link')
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
        'timer:dragstart', 'drag@src none', 'dragenter@src copy', 'drag@src none', 'dragenter@dst copy rel=src', 'drag@src none',
        'timer:dragenter', 'timer:dragenter', 'drop@dst copy', 'dragend@src none', 'timer:drop'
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
