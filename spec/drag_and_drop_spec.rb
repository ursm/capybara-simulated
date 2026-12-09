# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# HTML's drag-and-drop processing model as the engine runs it for the driver's drags (drag_and_drop.rs): `dragstart`,
# the pointer canceled as the drag begins, `drag` at the source node each iteration, `dragenter` / `dragover` at the
# current target element, `drop` or `dragleave` at the release, `dragend` — and the pointer's own moves where the page
# keeps the pointer. Orders measured in Chrome 2026-12-09 (CDP mouse events with intercepted drags) and, as far as a
# headless Firefox drags at all (`dragstart`, `pointercancel`, `dragenter`, `dragover`), in Firefox: both fire
# `pointercancel` right after `dragstart` and no `mouseup` or `click` for a press that became a drag; a canceled
# `dragstart` leaves the pointer's moves and its release, a click at what the press and the release share.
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
      'pointerdown@src', 'mousedown@src', 'dragstart@src none', 'pointercancel@src', 'pointerout@src', 'pointerleave@src',
      'pointerleave@body', 'pointerleave@html'
    ]
  end
  let(:back) { ['pointerover@dst', 'mouseout@src', 'mouseover@dst', 'pointermove@dst', 'mousemove@dst'] }

  it 'drops where the last dragover was canceled, whatever dragenter was' do
    expect(drag('hooks.dragover = (e) => e.preventDefault()')).to eq(
      begun + [
        'drag@src none', 'dragenter@dst copy', 'dragover@dst copy', 'drag@src none', 'dragover@dst copy',
        'drag@src none', 'drop@dst copy', 'dragend@src none'
      ] + back
    )
  end

  it 'leaves the target where no dragover was canceled' do
    expect(drag('hooks.dragenter = (e) => e.preventDefault()')).to eq(
      begun + [
        'drag@src none', 'dragenter@dst copy', 'dragover@dst copy', 'drag@src none', 'dragover@dst copy',
        'drag@src none', 'dragleave@dst none', 'dragend@src none'
      ] + back
    )
  end

  # HTML: "Fire a DND event named drag at the source node. If this event is canceled, the user agent must set the
  # current drag operation to "none"", and "if the drag event was canceled, then this will be the last iteration".
  # (Chrome drops all the same.)
  it 'ends the drag with no operation where a drag event is canceled' do
    script = 'hooks.dragover = (e) => e.preventDefault(); hooks.drag = (e) => { if (window.over) e.preventDefault(); }; hooks.dragenter = () => { window.over = true; }'
    expect(drag(script)).to eq(
      begun + ['drag@src none', 'dragenter@dst copy', 'dragover@dst copy', 'drag@src none', 'dragleave@dst none', 'dragend@src none'] + back
    )
  end

  it "reports the drop's dropEffect at dragend where the drop was canceled" do
    script = "hooks.dragover = (e) => { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; }; hooks.drop = (e) => e.preventDefault()"
    expect(drag(script).last(7)).to eq(['drop@dst move', 'dragend@src move'] + back)
  end

  it 'leaves the pointer to the page where dragstart is canceled' do
    expect(drag('hooks.dragstart = (e) => e.preventDefault()')).to eq(
      [
        'pointerdown@src', 'mousedown@src', 'dragstart@src none', 'pointerout@src', 'pointerleave@src', 'pointerover@dst', 'mouseout@src',
        'mouseover@dst', 'pointermove@dst', 'mousemove@dst', 'pointermove@dst', 'mousemove@dst', 'pointerup@dst', 'mouseup@dst',
        'click@body'
      ]
    )
  end

  it 'loses the pointer capture as the drag begins' do
    log = drag('hooks.pointerdown = (e) => e.target.setPointerCapture(e.pointerId); hooks.mousedown = () => src.dispatchEvent(new PointerEvent("pointermove"))')
    expect(log.first(3)).to eq(['pointerdown@src', 'mousedown@src', 'pointermove@src'])
    expect(log).to include('pointercancel@src')
    expect(session.evaluate_script('src.hasPointerCapture(1)')).to be(false)
  end

  it 'fires a pointercancel that bubbles, is not cancelable, and holds the button the press held' do
    session.visit('/')
    session.execute_script('hooks.pointercancel = (e) => { window.cancel = [e.bubbles, e.cancelable, e.composed, e.button, e.buttons, e.pressure, e.clientX, e.pointerId, e.pointerType]; }')
    session.find('#src').drag_to(session.find('#dst'))
    expect(session.evaluate_script('cancel')).to eq([true, false, true, -1, 1, 0.5, 70, 1, 'mouse'])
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
      'dragstart' => [true, true, true, 70, 100, 1, true, true],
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
    expect(session.evaluate_script('keys')).to eq(['dragstart:false', 'dragenter:true', 'drop:true', 'dragend:true'])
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
    expect(session.evaluate_script('got')).to eq(['over::text/plain', 'over::text/plain', 'drop:payload'])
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
    expect(drag('src.draggable = false')).to eq(['pointerdown@src', 'mousedown@src'] + moves)
    expect(drag('hooks.mousedown = (e) => e.preventDefault()')).to eq(['pointerdown@src', 'mousedown@src'] + moves)
  end

  it "runs the page's timers between the press, the approach and the release" do
    script = <<~JS
      hooks.dragover = (e) => e.preventDefault();
      for (const type of ['dragstart', 'dragenter', 'drop']) window.addEventListener(type, () => setTimeout(() => log.push('timer:' + type), 0));
    JS
    log = drag(script).grep(/timer|dragenter|drop|dragend|^drag@/)
    expect(log).to eq(
      ['timer:dragstart', 'drag@src none', 'dragenter@dst copy', 'drag@src none', 'timer:dragenter', 'drag@src none', 'drop@dst copy', 'dragend@src none', 'timer:drop']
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
