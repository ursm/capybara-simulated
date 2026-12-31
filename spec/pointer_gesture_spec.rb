# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# The mouse pointer's gestures as the engine sequences them (pointer.rs `MousePointer`): `:active` while a button is held,
# pointer capture, a press dragged off its element clicking what the press and the release share, a double click's word.
# Every expectation is Chrome's and Firefox's (a real pointer — CDP Input.dispatchMouseEvent, WebDriver BiDi
# input.performActions — over the same boxes, 2026-11-08), but where they differ, as noted.
RSpec.describe 'pointer gestures' do
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <style>body{margin:0} div{position:absolute;box-sizing:border-box}
    #out{left:0;top:0;width:400px;height:150px} #a{left:20px;top:20px;width:100px;height:60px}
    #a1{left:10px;top:10px;width:40px;height:30px} #b{left:200px;top:20px;width:100px;height:60px}
    #c{left:20px;top:200px;width:100px;height:60px}
    label{position:absolute;top:300px;width:80px;height:30px} #lab{left:400px} #lab2{left:500px}
    #ed{left:20px;top:400px}</style>
    <div id=out><div id=a><div id=a1></div></div><div id=b></div></div><div id=c></div>
    <label id=lab>L<input id=li></label><input id=li2><label id=lab2 for=li2>L2</label>
    <div id=ed contenteditable>hello</div>
    <script>
      window.log = [];
      window.hooks = {};
      const name = (t) => t ? (t.id || t.nodeName) : null;
      const states = (sel) => [...document.querySelectorAll(sel)].map(name).filter((n) => n !== 'HTML' && n !== 'BODY').join('/');
      for (const type of ['pointerover', 'pointerout', 'pointermove', 'pointerdown', 'pointerup', 'gotpointercapture',
                          'lostpointercapture', 'mouseover', 'mouseout', 'mousemove', 'mousedown', 'mouseup', 'click',
                          'auxclick', 'dblclick', 'contextmenu'])
        window.addEventListener(type, (e) => {
          if (!window.rec) return;
          log.push([type, name(e.target), 'b' + e.button, 'bs' + e.buttons, 'd' + e.detail, 'act:' + states(':active')].join(' '));
          const hook = hooks[type + ':' + name(e.target)];
          if (hook) hook(e);
        }, true);
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  def gesture
    session.visit '/'
    session.find('#c').hover
    session.execute_script(yield.to_s + ';window.rec = true')
    nil
  end
  def log = session.evaluate_script('log.splice(0)')
  def capture_in(event, element)
    "hooks['#{event}'] = (e) => document.getElementById('#{element}').setPointerCapture(e.pointerId)"
  end

  it 'holds the pressed element and its ancestors :active from its pointerdown to its pointerup, any button' do
    gesture { '' }
    session.find('#a1').click
    expect(log.grep(/^(pointerdown|mousedown|pointerup|click)/)).to eq([
      'pointerdown a1 b0 bs1 d0 act:out/a/a1',
      'mousedown a1 b0 bs1 d1 act:out/a/a1',
      'pointerup a1 b0 bs0 d0 act:',
      'click a1 b0 bs0 d1 act:'
    ])
    session.find('#a').right_click
    expect(log.grep(/^(pointerdown|contextmenu|pointerup|auxclick)/)).to eq([
      'pointerdown a b2 bs2 d0 act:out/a',
      'contextmenu a b2 bs2 d1 act:out/a',
      'pointerup a b2 bs0 d0 act:',
      'auxclick a b2 bs0 d1 act:'
    ])
    # (…a canceled pointerdown activates it all the same, its mouse events held back)
    session.execute_script("hooks['pointerdown:a1'] = (e) => e.preventDefault()")
    session.find('#a1').click
    expect(log.grep(/^(pointer|mouse)(down|up)|^click/)).to eq([
      'pointerdown a1 b0 bs1 d0 act:out/a/a1',
      'pointerup a1 b0 bs0 d0 act:',
      'click a1 b0 bs0 d1 act:'
    ])
    # (…a disabled button pressed is being activated, as Chrome and Firefox activate it, and what holds it with it — HTML
    # §4.16.3 now reads "being activated if it is in a formal activation state", its "and it is not disabled" gone; and a
    # label's labeled control matches, but "does not count as being activated": nothing above it matches through it)
    session.execute_script(<<~JS)
      document.getElementById('b').innerHTML = '<button id=db disabled style="width:50px;height:20px">d</button><button id=dd disabled style="width:50px;height:20px"><span id=ds style="display:inline-block;width:40px;height:16px">s</span></button>';
      document.getElementById('c').innerHTML = '<span id=wrap><input id=li3></span>';
      document.body.insertAdjacentHTML('beforeend', '<label id=lab3 for=li3 style="position:absolute;left:600px;top:300px;width:80px;height:30px">L3</label>');
      for (const id of ['db', 'ds', 'lab3']) hooks['pointerdown:' + id] = () => log.push(id + ' pressed ' + states(':active'));
    JS
    session.find('#db').click
    session.find('#ds').click
    session.find('#lab3').click
    expect(log.grep(/pressed/)).to eq(['db pressed out/b/db', 'ds pressed out/b/dd/ds', 'lab3 pressed li3/lab3'])
  end

  # (…Pointer Events §10.5: a capturing element taken out of the document loses the capture at the document; and a press
  # whose element a listener re-rendered away releases over what is there, as a real pointer does)
  # Chrome and Firefox, real input (2026-12-09): a disabled form control — and what a disabled button holds, and a control
  # of a disabled fieldset — gets the pointer's press and release, no `mousedown` or `mouseup`, no `click` or `dblclick`;
  # its moves and its boundary events, the mouse's too, as any element's. (A right press's `contextmenu` and an
  # `auxclick` are Chrome's alone, and taken.)
  it 'fires no mousedown or mouseup at a disabled form control, nor at what a disabled button holds' do
    gesture {
      <<~JS
        document.body.insertAdjacentHTML('beforeend', `<button id=off disabled style="position:absolute;left:300px;top:200px;width:80px;height:30px"><span id=in>x</span></button>
          <fieldset disabled style="position:absolute;left:300px;top:300px;margin:0"><input id=set></fieldset>`)
      JS
    }
    events = %w[off in set].to_h {|id|
      session.find("##{id}").hover
      session.find("##{id}").double_click
      [id, log.map { _1.split(' ').first }.uniq]
    }
    expect(events.values).to all(include('pointermove', 'mousemove', 'pointerdown', 'pointerup'))
    expect(events.values).to all(satisfy { (_1 & %w[mousedown mouseup click dblclick]).empty? })
    expect(events.values_at('off', 'set')).to all(include('pointerover', 'mouseover'))
  end

  it 'loses a capture at the document when its element leaves, and releases where the pointer is' do
    gesture do
      capture_in('pointerdown:a1', 'a1') +
        ";hooks['mousedown:a1'] = (e) => e.preventDefault(); hooks['gotpointercapture:a1'] = (e) => e.target.remove()" \
        ";document.addEventListener('lostpointercapture', (e) => log.push('lost at ' + name(e.target)))"
    end
    session.find('#a1').drag_to(session.find('#b'))
    expect(log).to include('lost at #document')
    gesture { "hooks['mousedown:a1'] = (e) => e.target.remove()" }
    session.find('#a1').click
    # (…over what held it, `:hover` all along: an over there, no out — Chrome 159 and Firefox 162, 2026-12-28)
    expect(log.drop_while {|l| !l.start_with?('mousedown') }.drop(1)).to eq([
      'pointerover a b-1 bs1 d0 act:', 'mouseover a b0 bs1 d0 act:', 'pointerup a b0 bs0 d0 act:', 'mouseup a b0 bs0 d1 act:'
    ])
    expect(session.evaluate_script("states(':hover')")).to eq('out/a')
  end

  # …at once, though it is put back in the same task (Chrome 159, Firefox 162) — but for a `moveBefore()`, which leaves it (WPT
  # dom/nodes/moveBefore/pointer-events.html) — so that the pointer's next move is at what is there.
  it 'has no capture for an element removed and inserted again, but for one moved' do
    ['b.append(a1)', 'out.replaceChildren(a, b)', 'b.moveBefore(a1, null)', 'out.moveBefore(a, null)'].each do |by|
      moved = by.include?('moveBefore')
      gesture { "const {a, a1, b, out} = window; hooks['pointerdown:a1'] = (e) => { a1.setPointerCapture(e.pointerId); #{by}; window.captured = a1.hasPointerCapture(e.pointerId); }" }
      session.find('#a1').drag_to(session.find('#c'))
      expect([by, session.evaluate_script('captured'), log.any?('pointerup a1 b0 bs0 d0 act:')]).to eq([by, moved, moved])
    end
  end

  # (…HTML §4.16.3: ":hover also matches flat tree ancestors of elements that are designated", :active likewise — a slot
  # and what holds it in its shadow tree, its assigned content hovered or pressed: Chrome and Firefox, r19/p page5)
  it 'matches :hover and :active up the flat tree, through the slot a node is assigned to' do
    gesture { <<~JS }
      document.getElementById('c').innerHTML = '<div id=host><span id=lc style="display:inline-block;width:80px;height:40px">light</span></div>';
      const sr = document.getElementById('host').attachShadow({mode: 'open'});
      sr.innerHTML = '<style>#wrap:hover { color: rgb(9, 0, 0) } #wrap:active { background-color: rgb(0, 9, 0) }</style><div id=wrap><slot id=sl></slot></div>';
      window.flat = (sel) => ['c', 'host', 'lc'].map((i) => document.getElementById(i)).concat(['wrap', 'sl'].map((i) => sr.getElementById(i)))
        .filter((e) => e.matches(sel)).map((e) => e.id).join('/');
      hooks['mousedown:lc'] = () => log.push('pressed ' + flat(':active') + ' ' + getComputedStyle(sr.getElementById('wrap')).backgroundColor);
    JS
    session.find('#lc').hover
    expect(session.evaluate_script("[flat(':hover'), getComputedStyle(document.getElementById('host').shadowRoot.getElementById('wrap')).color]")).to eq(['c/host/lc/wrap/sl', 'rgb(9, 0, 0)'])
    session.find('#lc').click
    expect(log).to include('pressed c/host/lc/wrap/sl rgb(0, 9, 0)')
  end

  # (…Selectors 4: :focus-within matches "an element … whose descendant in the flat tree … matches :focus" — the slot a
  # focused control is assigned to, and what holds it in its shadow tree: Chrome, r19/p page6. Headless Firefox's window
  # never has the system focus, so no `:focus` matches there to compare.)
  it 'matches :focus-within up the flat tree, through the slot a focused control is assigned to' do
    gesture { <<~JS }
      document.getElementById('c').innerHTML = '<div id=host><input id=fi style="width:80px;height:30px"></div>';
      const sr = document.getElementById('host').attachShadow({mode: 'open'});
      sr.innerHTML = '<style>#wrap:focus-within { color: rgb(7, 0, 0) }</style><div id=wrap><slot id=sl></slot></div>';
      window.flat = (sel) => ['c', 'host', 'fi'].map((i) => document.getElementById(i)).concat(['wrap', 'sl'].map((i) => sr.getElementById(i)))
        .filter((e) => e.matches(sel)).map((e) => e.id).join('/');
    JS
    session.find('#fi').click
    expect(session.evaluate_script("[flat(':focus-within'), flat(':focus'), getComputedStyle(document.getElementById('host').shadowRoot.getElementById('wrap')).color]"))
      .to eq(['c/host/fi/wrap/sl', 'fi', 'rgb(7, 0, 0)'])
    session.execute_script("document.getElementById('fi').blur()")
    expect(session.evaluate_script("[flat(':focus-within'), getComputedStyle(document.getElementById('host').shadowRoot.getElementById('wrap')).color]")).to eq(['', 'rgb(0, 0, 0)'])
  end

  it "matches a label's labeled control as the label is :hover and :active (HTML §4.16.3)" do
    gesture { "hooks['mousedown:lab2'] = () => log.push('pressed ' + states(':active') + ' over ' + states(':hover'))" }
    session.find('#lab2').click
    expect(log).to include('pressed li2/lab2 over li2/lab2')
    expect(session.evaluate_script("[document.getElementById('li2').matches(':hover'), document.getElementById('li2').matches(':active')]")).to eq([true, false])
  end

  it "clicks what a pointer-driven drag's press and release share, and moves the pointer over the target" do
    gesture { "hooks['mousedown:a1'] = (e) => e.preventDefault()" }
    session.find('#a1').drag_to(session.find('#b'))
    lines = log
    expect(lines).to include('pointerover b b-1 bs1 d0 act:out/a/a1', 'mouseover b b0 bs1 d0 act:out/a/a1')
    expect(lines.last(3)).to eq(['pointerup b b0 bs0 d0 act:', 'mouseup b b0 bs0 d1 act:', 'click out b0 bs0 d1 act:'])
  end

  # (…Pointer Events §10: the capture's target gets it before the next pointer event, which — and its compatibility mouse
  # event — goes to it; it loses it right after the `pointerup` (§10.5, Firefox: Chrome after the `mouseup`), the pointer's
  # boundary events going back to what it is over, and the click is at it)
  it 'targets the pointer events at the element that captured the pointer, until its release' do
    gesture { capture_in('pointerdown:a1', 'a1') + ";hooks['mousedown:a1'] = (e) => e.preventDefault()" }
    session.find('#a1').drag_to(session.find('#b'))
    expect(log.grep_v(/^pointerover|^pointerout|^mouseover|^mouseout/).drop_while {|l| !l.start_with?('pointerdown') }).to eq([
      'pointerdown a1 b0 bs1 d0 act:out/a/a1',
      'mousedown a1 b0 bs1 d1 act:out/a/a1',
      'gotpointercapture a1 b-1 bs1 d0 act:out/a/a1',
      'pointermove a1 b-1 bs1 d0 act:out/a/a1',
      'mousemove a1 b0 bs1 d0 act:out/a/a1',
      'pointermove a1 b-1 bs1 d0 act:out/a/a1',
      'mousemove a1 b0 bs1 d0 act:out/a/a1',
      'pointermove a1 b-1 bs1 d0 act:out/a/a1',
      'mousemove a1 b0 bs1 d0 act:out/a/a1',
      'pointerup a1 b0 bs0 d0 act:',
      'lostpointercapture a1 b0 bs0 d0 act:',
      'mouseup a1 b0 bs0 d1 act:',
      'click a1 b0 bs0 d1 act:'
    ])
    expect(session.evaluate_script("document.querySelector(':hover:not(html, body, #out)').id")).to eq('b')
  end

  it 'moves the pointer over another element that captures it before the release' do
    gesture { capture_in('pointerdown:a1', 'b') }
    session.find('#a1').click
    expect(log.drop_while {|l| !l.start_with?('mousedown') }).to eq([
      'mousedown a1 b0 bs1 d1 act:out/a/a1',
      'pointerout a1 b-1 bs0 d0 act:',
      'pointerover b b-1 bs0 d0 act:',
      'gotpointercapture b b-1 bs0 d0 act:',
      'mouseout a1 b0 bs0 d0 act:',
      'mouseover b b0 bs0 d0 act:',
      'pointerup b b0 bs0 d0 act:',
      'lostpointercapture b b0 bs0 d0 act:',
      'pointerout b b-1 bs0 d0 act:',
      'pointerover a1 b-1 bs0 d0 act:',
      'mouseup b b0 bs0 d1 act:',
      'click b b0 bs0 d1 act:',
      'mouseout b b0 bs0 d0 act:',
      'mouseover a1 b0 bs0 d0 act:'
    ])
  end

  it "refuses another pointer's capture and an unconnected element's, and takes none with no button held" do
    gesture { '' }
    expect(session.evaluate_script(<<~JS)).to eq(['NotFoundError', 'InvalidStateError', false, 'NotFoundError'])
      (() => {
        const a = document.getElementById('a'), out = [];
        for (const f of [() => a.setPointerCapture(7), () => document.createElement('i').setPointerCapture(1),
                         () => { a.setPointerCapture(1); return a.hasPointerCapture(1); }, () => a.releasePointerCapture(2)]) {
          try { out.push(f()); } catch (e) { out.push(e.name); }
        }
        return out;
      })()
    JS
  end

  # (…the style engine looks at the elements a pointer move reaches, not at every element: style.rs
  # `snapshot_moved_states`, dom.rs `PointerMarks` — the ancestors and a label's control restyled as their state moves)
  it 'restyles what the press, the hover and the focus reach' do
    gesture { <<~JS }
      document.head.insertAdjacentHTML('beforeend', '<style>#out:active{color:rgb(1,0,0)} #out:hover{outline-color:rgb(2,0,0)} #li2:hover{color:rgb(3,0,0)} #out:focus-within{background-color:rgb(4,0,0)}</style>');
      window.style = (id, p) => getComputedStyle(document.getElementById(id))[p];
      hooks['mousedown:a1'] = () => log.push('down ' + style('out', 'color') + ' ' + style('out', 'outlineColor'));
      document.getElementById('a1').tabIndex = 0;
    JS
    expect(session.evaluate_script("[style('out', 'color'), style('out', 'outlineColor')]")).to eq(['rgb(0, 0, 0)', 'rgb(0, 0, 0)'])
    session.find('#a1').click
    expect(log).to include('down rgb(1, 0, 0) rgb(2, 0, 0)')
    expect(session.evaluate_script("[style('out', 'color'), style('out', 'outlineColor'), style('out', 'backgroundColor')]")).to eq(['rgb(0, 0, 0)', 'rgb(2, 0, 0)', 'rgb(4, 0, 0)'])
    session.find('#lab2').hover
    expect(session.evaluate_script("[style('out', 'outlineColor'), style('li2', 'color')]")).to eq(['rgb(0, 0, 0)', 'rgb(3, 0, 0)'])
  end

  # (…Chrome's: Firefox counts the clicks of a WebDriver BiDi action itself, and the probe's two made no double click)
  # (…at the press, whose click may be canceled; an option has no activation behavior, so a script's click picks nothing:
  # Chrome and Firefox)
  it 'picks an option a click lands on, the click canceled or not; a script click picks none' do
    gesture {
      <<~JS
        document.body.insertAdjacentHTML('beforeend', `<select id=lb multiple size=3 style="position:absolute;left:300px;top:200px"><option id=o1>one<option id=o2>two<option id=o3>three</select>`);
        for (const type of ['input', 'change']) document.getElementById('lb').addEventListener(type, () => log.push(type));
        hooks['click:o3'] = (e) => e.preventDefault();
      JS
    }
    picked = -> { session.evaluate_script("[...document.getElementById('lb').selectedOptions].map((o) => o.id).join()") }
    session.find('#o2').click
    expect([picked.call, log.grep(/^(input|change)/)]).to eq(['o2', %w[input change]])
    session.find('#o3').click
    session.execute_script("document.getElementById('o1').click()")
    expect([picked.call, log.grep(/^(input|change)/)]).to eq(['o2,o3', %w[input change]])
  end

  # (…mousedown's default action: the caret where the press is, as ProseMirror / Tiptap take a click — none on an atom a
  # caret is placed beside, whose click selects it, nor where the press's default action was prevented)
  it 'places the caret where a press in an editing host is, none on an image or after a canceled mousedown' do
    gesture {
      <<~JS
        const ed = document.getElementById('ed');
        ed.innerHTML = 'hello <img id=pic width=20 height=20> world';
        document.addEventListener('selectionchange', () => log.push('sc'));
      JS
    }
    caret = -> { session.evaluate_script("(() => { const s = getSelection(); return [document.activeElement.id, s.anchorNode?.nodeName, s.anchorOffset, s.isCollapsed, log.splice(0).filter((e) => e === 'sc').length]; })()") }
    session.find('#ed').click(x: 30, y: 5)
    expect(caret.call).to eq(['ed', '#text', 3, true, 1])
    session.find('#pic').click
    expect(caret.call).to eq(['ed', '#text', 3, true, 0])
    session.execute_script("hooks['mousedown:ed'] = (e) => e.preventDefault()")
    session.find('#ed').click(x: 2, y: 5)
    expect(caret.call).to eq(['ed', '#text', 3, true, 0])
  end

  # (…Chrome's: what a `mouseup` listener does and the `click`'s undoes is never styled)
  it 'styles nothing between a mouseup and its click' do
    gesture {
      <<~JS
        const c = document.getElementById('c');
        c.style.transition = 'opacity 50ms';
        for (const type of ['transitionrun', 'transitioncancel']) c.addEventListener(type, () => log.push(type));
        addEventListener('mouseup', () => { c.style.opacity = 0.5; });
        addEventListener('click', () => { c.style.opacity = ''; });
      JS
    }
    session.find('#b').click
    expect(session.evaluate_script('getComputedStyle(c).opacity')).to eq('1')
    expect(log.grep(/^transition/)).to eq([])
  end

  it "selects the word at a double click's second press, before its mouseup and dblclick" do
    gesture { "for (const t of ['mousedown', 'mouseup', 'dblclick']) document.getElementById('ed').addEventListener(t, (e) => log.push(t + e.detail + ':' + getSelection())); ''" }
    session.find('#ed').double_click
    expect(log.grep(/^(mousedown|mouseup|dblclick)\d/)).to eq(['mousedown1:', 'mouseup1:', 'mousedown2:', 'mouseup2:hello', 'dblclick2:hello'])
  end

  # Where an event is, in an element's own space. Chrome 159 and Firefox 162, 2026-12-30.
  describe 'coordinates' do
    def session_of(body)
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body style=\"margin:0;height:3000px\">#{body}"]] })
      session.visit '/'
      session
    end

    # A mouse event's offset is a whole number wherever its target lies, a click's too, where CSSOM View says the distance
    # from the padding edge; a pointer event's keeps its fraction.
    it "are whole pixels in a mouse event's offset, and as they are in a pointer event's" do
      session = session_of(<<~HTML)
        <div id=a style="position:absolute;left:10.4px;top:7.7px;width:51px;height:33px">a</div>
        <script>
          window.log = {};
          for (const type of ['pointerdown', 'mousedown', 'click']) a.addEventListener(type, (e) => { log[type] = [e.offsetX, e.offsetY]; });
        </script>
      HTML
      session.find('#a').click
      log = session.evaluate_script('log')
      expect(log['pointerdown']).to match([be_within(0.02).of(24.6), be_within(0.02).of(16.3)])
      expect(log.slice('mousedown', 'click')).to eq('mousedown' => [25, 16], 'click' => [25, 16])
    end

    # …and so are its `pageX` and `pageY` of a page scrolled by a fraction (Firefox's: Chrome's page is scrolled by whole pixels).
    it "are whole pixels in a mouse event's page position, and as they are in a pointer event's" do
      at = session_of('<div id=a>a</div>').evaluate_script(<<~JS)
        (() => {
          scrollTo(0, 10.6);
          const at = [];
          for (const type of ['pointermove', 'click', 'mousemove']) a.addEventListener(type, (e) => at.push([e.type, e.pageX, +e.pageY.toFixed(3)]));
          a.dispatchEvent(new PointerEvent('pointermove', {clientX: 5, clientY: 120}));
          a.dispatchEvent(new PointerEvent('click', {clientX: 5, clientY: 120}));
          a.dispatchEvent(new MouseEvent('mousemove', {clientX: 5, clientY: 120}));
          return at;
        })()
      JS
      expect(at).to eq([['pointermove', 5, 130.6], ['click', 5, 131], ['mousemove', 5, 131]])
    end

    # The offset is told "ignoring the transforms that apply to the element and its ancestors" (CSSOM View), and goes on
    # being told once the event has been dispatched, where the text gives the page's; an inline box in a scroller counts
    # from the scroller's start, as far as it is scrolled.
    it 'are those of the element before its transforms and its scrolling, after the event too' do
      at = session_of(<<~HTML).evaluate_script(<<~JS)
        <div id=t style="position:absolute;left:300px;top:100px;width:200px;height:100px;transform:scale(.5);border:4px solid;overflow:auto"><span id=sp>span</span><div style="height:300px"></div></div>
        <div id=r style="position:absolute;left:0;top:0;width:100px;height:100px;transform:rotate(90deg)"></div>
      HTML
        (() => {
          t.scrollTop = 20;
          const at = (el, clientX, clientY) => {
            const e = new MouseEvent('click', {clientX, clientY});
            el.addEventListener('click', () => { at.during = [e.offsetX, e.offsetY]; }, {once: true});
            el.dispatchEvent(e);
            return [at.during, [e.offsetX, e.offsetY]];
          };
          return {scaled: at(t, 358, 139), inline: at(sp, 358, 139), text: at(sp.firstChild, 358, 139), turned: at(r, 90, 20)};
        })()
      JS
      expect(at).to eq('scaled' => [[8, 20]] * 2, 'inline' => [[8, 40]] * 2, 'text' => [[8, 40]] * 2, 'turned' => [[20, 10]] * 2)
    end

    # The movement is a move's alone: "zero for all mouse events except `mousemove` and `pointermove`" (Pointer Lock); and a
    # mouse event a script makes has a whole number of what it is given, where the text's is a double.
    it "tell a move's movement, and no other event's" do
      session = session_of(<<~HTML)
        <div id=a style="position:absolute;left:10px;top:100px;width:50px;height:50px">a</div>
        <div id=b style="position:absolute;left:210px;top:180px;width:50px;height:50px">b</div>
        <script>
          window.log = [];
          for (const type of ['pointermove', 'mousemove', 'mouseover', 'mousedown', 'click'])
            addEventListener(type, (e) => log.push([type, e.movementX, e.movementY]));
        </script>
      HTML
      session.find('#a').hover
      session.execute_script('log.length = 0')
      session.find('#b').click
      expect(session.evaluate_script('log')).to contain_exactly(
        ['pointermove', 200, 80],
        ['mouseover', 0, 0],
        ['mousemove', 200, 80],
        ['mousedown', 0, 0],
        ['click', 0, 0]
      )
      expect(session.evaluate_script("(({movementX, movementY}) => [movementX, movementY])(new MouseEvent('mousemove', {movementX: 1.7, movementY: -2.7}))")).to eq([1, -2])
    end

    # A `pointerrawupdate` comes before each `pointermove`, its movement the same, in a secure context alone; it bubbles, and
    # is not cancelable (Pointer Events' table, Chrome 159; Firefox 162's is).
    it 'come in a pointerrawupdate first, in a secure context' do
      html = '<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}div{height:50px}</style><div id=a></div><div id=b></div>'
      moved = %w[http https].map {|scheme|
        session = every_host_local { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }
        session.visit "#{scheme}://app.test/"
        session.find('#a').hover
        session.execute_script(<<~JS)
          window.log = [];
          for (const type of ['pointerover', 'pointerrawupdate', 'pointermove', 'mousemove'])
            addEventListener(type, (e) => log.push([type, e.target.id, e.movementY, e.bubbles, e.cancelable, e.getCoalescedEvents?.().map((c) => c.type).join()]));
        JS
        session.find('#b').hover
        session.evaluate_script('log')
      }
      raw = ['pointerrawupdate', 'b', 50, true, false, 'pointerrawupdate']
      expect(moved[0].map(&:first)).to eq(%w[pointerover pointermove mousemove])
      expect(moved[1].map(&:first)).to eq(%w[pointerover pointerrawupdate pointermove mousemove])
      expect(moved[1][1]).to eq(raw)
    end

    it 'come in a pointerrawupdate a handler alone hears' do
      html    = '<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}div{height:50px}</style><div id=a></div><div id=b onpointerrawupdate="window.heard = event.type"></div>'
      session = every_host_local { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }
      session.visit 'https://app.test/'
      session.find('#b').hover
      expect(session.evaluate_script('window.heard')).to eq('pointerrawupdate')
    end

    # An image button's entries are its click's offset, whole numbers.
    it "are an image button's entries" do
      session = session_of(<<~HTML)
        <form><input type=image name=i id=i alt=i style="position:absolute;left:10.4px;top:20.7px;width:51px;height:33px"></form>
        <script>document.forms[0].onsubmit = (e) => { e.preventDefault(); window.sent = [...new FormData(e.target, e.submitter)]; };</script>
      HTML
      session.find('#i').click
      expect(session.evaluate_script('sent')).to eq([%w[i.x 25], %w[i.y 16]])
    end
  end
end
