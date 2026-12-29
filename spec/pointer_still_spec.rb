# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A pointer that stays while what is under it changes — an element hidden, moved, covered or taken out of the document — by a
# listener of its own gesture, whose next event is at what is there now, or by a script or a scroll, whose change the pointer's
# boundary events and `:hover` follow as the next frame begins (UI Events, Pointer Events; pointer.rs `still_op`). Chrome 159's and
# Firefox 162's figures (real input, 2026-12-29; Firefox's a native move's, `sendNativeMouseEvent`), but where they part, as noted.
RSpec.describe 'a pointer that stays' do
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <style>body { margin: 0 } div { position: absolute; width: 100px; height: 100px; left: 50px; top: 50px }
    #under { width: 300px; height: 300px; left: 0; top: 0 } #c { left: 400px; top: 0 }
    [popover] { inset: 50px auto auto 50px; margin: 0; border: 0; padding: 0 }</style>
    <div id=under><div id=s></div><div id=a></div></div><div id=c></div>
    <script>
      window.log = [];
      const name = (t) => t && (t.id || t.nodeName);
      window.record = () => {
        for (const type of ['over', 'out', 'enter', 'leave', 'down', 'up'].flatMap((t) => ['pointer' + t, 'mouse' + t]).concat('click', 'pointermove', 'mousemove'))
          addEventListener(type, (e) => { if (e.target.nodeType === 1) log.push(type + ' ' + name(e.target) + (e.relatedTarget ? '<' + name(e.relatedTarget) : '')); }, true);
      };
      window.hovered = () => [...document.querySelectorAll(':hover')].map(name).filter((n) => !/^(HTML|BODY)$/.test(n)).join('/');
      window.frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      if (parent !== window) { log = parent.log; record(); }
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  before do
    session.visit '/'
    session.find('#c').hover
  end

  def log(*without) = session.evaluate_script('log.splice(0)').grep_v(Regexp.union(/move/, *without))
  def style(css) = session.execute_script("document.head.insertAdjacentHTML('beforeend', `<style>${arguments[0]}</style>`)", css)
  def after_frame(js) = session.evaluate_async_script("const done = arguments[0]; record(); #{js}; const at = hovered(); frame().then(() => done([at, hovered()]))")

  # What the pointer is on some time after a task of the page's ran `js`, with nothing else asking for a frame.
  def at_rest(js)
    session.execute_script("setTimeout(() => { #{js}; }, 20)")
    sleep 0.3
    session.evaluate_script('hovered()')
  end

  gone    = 'a.remove()'
  changes = {'hidden' => "a.style.display = 'none'", 'moved' => "a.style.left = '180px'", 'covered' => 'a.after(s)'}

  describe 'as a listener of its press changes what is there' do
    changes.each do |how, change|
      it "releases at what is there now: #{how}" do
        session.execute_script("record(); a.addEventListener('pointerdown', () => { #{change}; }, {once: true})")
        session.find('#a').click
        expect(log(/enter|leave/).drop(4)).to eq([
          'pointerdown a', 'mousedown a', 'pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a', 'pointerup s', 'mouseup s', 'click under'
        ])
      end
    end

    # (…the element's parent the one left, with no `out`; the click where UI Events has it, at what the press and the release
    # share — the press told of its `mousedown` at that parent — and Firefox: Chrome fires none)
    it 'presses its parent and releases at what is there now where its pointerdown took it out' do
      session.execute_script("record(); a.addEventListener('pointerdown', () => { #{gone}; })")
      session.find('#a').click
      expect(log(/enter|leave/).drop(4)).to eq([
        'pointerdown a', 'mousedown under', 'pointerover s<under', 'mouseover s<under', 'pointerup s', 'mouseup s', 'click under'
      ])
    end

    # (…canceled too: its press is told of no `mousedown`, and is at that parent all the same)
    it 'clicks what its press and its release share where its canceled pointerdown took it out' do
      session.execute_script("record(); a.addEventListener('pointerdown', (e) => { e.preventDefault(); #{gone}; })")
      session.find('#a').click
      expect(log(/enter|leave/).grep(/down|up|click/)).to eq(['pointerdown a', 'pointerup s', 'click under'])
    end

    # (…its `mouseup` at the parent, and the pointer come to what is there by the frame after)
    {
      'mousedown' => ['mousedown a', 'pointerover s<under', 'mouseover s<under', 'pointerup s', 'mouseup s'],
      'pointerup' => ['mousedown a', 'pointerup a', 'mouseup under', 'pointerover s<under', 'mouseover s<under']
    }.each do |type, rest|
      it "clicks nothing where its #{type} took it out" do
        session.execute_script("record(); a.addEventListener('#{type}', () => { #{gone}; })")
        session.find('#a').click
        expect(log(/enter|leave/).drop(4)).to eq(['pointerdown a', *rest])
      end
    end
  end

  describe 'as a listener of its move changes what is there' do
    changes.each do |how, change|
      it "presses what is there now: #{how}" do
        session.execute_script("record(); a.addEventListener('mousemove', () => { #{change}; }, {once: true})")
        session.find('#a').click
        expect(log(/enter|leave/).drop(4)).to eq([
          'pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a', 'pointerdown s', 'mousedown s', 'pointerup s', 'mouseup s', 'click s'
        ])
      end
    end

    it 'presses what is there now where it took it out' do
      session.execute_script("record(); a.addEventListener('mousemove', () => { #{gone}; })")
      session.find('#a').click
      expect(log(/enter|leave/).drop(4)).to eq(['pointerover s<under', 'mouseover s<under', 'pointerdown s', 'mousedown s', 'pointerup s', 'mouseup s', 'click s'])
    end
  end

  describe 'as a script changes what is there' do
    before { session.find('#a').hover }

    changes.each do |how, change|
      it "comes to what is there now by the next frame: #{how}" do
        expect(after_frame(change)).to eq(['under/a', 'under/s'])
        expect(session.evaluate_script('log.splice(0)')).to eq([
          'pointerout a<s', 'pointerleave a<s', 'pointerover s<a', 'pointerenter s<a', 'mouseout a<s', 'mouseleave a<s', 'mouseover s<a', 'mouseenter s<a'
        ])
      end
    end

    it 'comes to what is there now by the next frame: taken out' do
      expect(after_frame(gone)).to eq(['under', 'under/s'])
      expect(session.evaluate_script('log.splice(0)')).to eq(['pointerover s<under', 'pointerenter s<under', 'mouseover s<under', 'mouseenter s<under'])
      expect(after_frame('s.remove()')).to eq(%w[under under])
      expect(session.evaluate_script('log.splice(0)').uniq).to eq(['pointerover under<under', 'mouseover under<under'])
    end

    # (…no box moved, and `:hover` going no further up than the top layer: Chrome)
    it 'comes to what an element of the top layer put over another is' do
      session.execute_script("a.popover = s.popover = 'manual'; s.showPopover(); a.showPopover()")
      session.find('#a').hover
      expect(after_frame('s.hidePopover(); s.showPopover()')).to eq(%w[a s])
    end

    it 'stays where a script changes something else' do
      expect(after_frame("c.textContent = 'x'")).to eq(%w[under/a under/a])
      expect(session.evaluate_script('log')).to eq([])
    end

    # (…Firefox 100 ms after)
    it 'comes to what a scroll brings there' do
      session.execute_script("under.style.overflow = 'auto'; under.insertAdjacentHTML('beforeend', '<p style=\"height: 5000px\">')")
      expect(after_frame('under.scrollTop = 120')).to eq(%w[under/a under/P])
      expect(log(/enter|leave/)).to eq(['pointerout a<P', 'pointerover P<a', 'mouseout a<P', 'mouseover P<a'])
      session.execute_script("document.body.style.height = '5000px'")
      expect(after_frame('scrollTo(0, 280)')).to eq(['under/P', ''])
    end

    # Chrome's: a look as a frame begins, on the layout the last one left, and no frame asked for but by the loss of what was there, a
    # move of the focus, a fragment navigation or a frame's load — Turbo's page, rendered in an animation frame, comes under the
    # pointer at the next something asks for, as does what a class brings there. Firefox looks in the frame itself, or some 100 ms
    # later; Pointer Events lets a browser put it off "because of performance reasons".
    it 'asks for a frame where a script took out what was there' do
      session.execute_script("record(); setTimeout(() => { #{gone}; }, 20)")
      sleep 0.2
      expect(session.evaluate_script('hovered()')).to eq('under/s')
      expect(log(/enter|leave/)).to eq(['pointerover s<under', 'mouseover s<under'])
    end

    # (…nor does an observation the change is owed)
    it 'asks for none where it is there yet' do
      session.execute_script("record(); new IntersectionObserver(() => {}).observe(c); setTimeout(() => { a.style.display = 'none'; }, 20)")
      sleep 0.2
      expect(session.evaluate_script('[hovered(), log.length]')).to eq(['under/a', 0])
      expect(after_frame('')).to eq(['under/a', 'under/s'])
    end

    it 'comes to what an animation frame callback put there as the next frame begins, whatever asks for it' do
      seen = session.evaluate_async_script(<<~JS)
        const done = arguments[0], seen = [];
        record();
        requestAnimationFrame(() => {
          a.after(s);
          setTimeout(() => {
            seen.push(hovered());
            requestAnimationFrame(() => { seen.push(hovered()); done(seen); });
          }, 200);
        });
      JS
      expect(seen).to eq(%w[under/a under/s])
      expect(log(/enter|leave/)).to eq(['pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a'])
    end
  end

  # A state of an element's, which writes nothing to the tree.
  describe "as an element's state changes what is there" do
    {
      'a popover shown'       => ["s.popover = 'manual'", 's.showPopover()'],
      'a popover hidden'      => ["a.popover = 'manual'; a.showPopover()", 'a.hidePopover()'],
      'a custom state'        => ["customElements.define('x-state', class extends HTMLElement { internals = this.attachInternals() }); a.before(document.createElement('x-state'))", "under.querySelector('x-state').internals.states.add('on')"],
      'a value emptied'       => ["a.insertAdjacentHTML('beforebegin', '<input placeholder=x value=1>')", "under.querySelector('input').value = ''"],
      'a control focused'     => ["a.insertAdjacentHTML('beforebegin', '<input>')", "under.querySelector('input').focus()"],
      'a fragment targeted'   => ['', "location.hash = 's'"]
    }.each do |how, (setup, change)|
      it "comes to what is there now by the next frame: #{how}" do
        style 'x-state:state(on) ~ #a, input:placeholder-shown ~ #a, input:focus ~ #a, #s:target ~ #a { display: none }'
        session.execute_script(setup)
        session.find('#a').hover
        expect(after_frame(change).map {|at| at.split('/').last }).to eq(%w[a s])
        expect(log(/enter|leave/)).to eq(['pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a'])
      end
    end

    it 'comes to an element made fullscreen' do
      session.find('#a').click
      hovered = session.evaluate_async_script('const done = arguments[0]; c.requestFullscreen().then(frame).then(() => done([hovered(), document.fullscreenElement.id]))')
      expect(hovered).to eq(%w[c c])
    end

    # (…Chrome's for a text control's and a dialog's; Firefox tells of every change, and of a popover's that takes no focus)
    {
      'a control focused'                => ["a.insertAdjacentHTML('beforebegin', '<input>')", "under.querySelector('input').focus()", 'under/s'],
      'a control blurred'                => ["c.innerHTML = '<input>'; c.firstChild.focus()", "a.style.display = 'none'; c.firstChild.blur()", 'under/s'],
      'a dialog shown modally'           => ["document.body.insertAdjacentHTML('beforeend', '<dialog id=d style=\"width: 400px; height: 400px; margin: 0\"></dialog>')", 'd.showModal()', 'd'],
      'a dialog shown'                   => ["document.body.insertAdjacentHTML('beforeend', '<dialog id=d style=\"width: 400px; height: 400px; margin: 0\"></dialog>')", 'd.show()', 'd'],
      'a popover shown and focused in'   => ["s.popover = 'manual'; s.innerHTML = '<input autofocus>'", 's.showPopover()', 's'],
      # (…a text control, a drop-down or an editing host taken out while it has the focus: Chrome's, which looks for no other
      # element taken out elsewhere, where Firefox looks for any)
      'a focused control taken out'      => ["c.innerHTML = '<input>'; c.firstChild.focus()", "a.style.display = 'none'; c.firstChild.remove()", 'under/s'],
      'a focused drop-down taken out'    => ["c.innerHTML = '<p><select><option>1</select></p>'; c.querySelector('select').focus()", "a.style.display = 'none'; c.firstChild.remove()", 'under/s'],
      'a focused editing host taken out' => ["c.innerHTML = '<p contenteditable>1</p>'; c.firstChild.focus()", "a.style.display = 'none'; c.firstChild.remove()", 'under/s'],
      'a focused button taken out'       => ["c.innerHTML = '<button>1</button>'; c.firstChild.focus()", "a.style.display = 'none'; c.firstChild.remove()", 'under/a'],
      'a control taken out'              => ["c.innerHTML = '<input>'", "a.style.display = 'none'; c.firstChild.remove()", 'under/a'],
      'a fragment targeted'              => ['', "location.hash = 's'", 'under/s'],
      'a popover shown with no focus'    => ["s.popover = 'manual'", 's.showPopover()', 'under/a']
    }.each do |how, (setup, change, there)|
      it "is on #{there} at rest: #{how}" do
        style 'input:focus ~ #a, #s:target ~ #a { display: none }'
        session.execute_script(setup)
        session.find('#a').hover
        expect(at_rest(change)).to eq(there)
      end
    end
  end

  # What a layout reads, animated away from under the pointer: a rendering update of the animation's own looks. (…a `visibility` too, by
  # Pointer Events — Chrome; Firefox tells nothing of it)
  describe 'as an animation moves what is there away' do
    before { style '#a { transition: 100ms } @keyframes away { to { left: 180px } }' }

    {
      'a transition'    => "a.style.left = '180px'",
      'a CSS animation' => "a.style.animation = 'away 100ms forwards'",
      'an animation'    => "a.animate({height: ['100px', '0px']}, {duration: 100, fill: 'forwards'})",
      'its visibility'  => "a.style.visibility = 'hidden'"
    }.each do |how, change|
      it "comes to what is there then: #{how}" do
        session.find('#a').hover
        session.execute_script('record()')
        expect(at_rest(change)).to eq('under/s')
        expect(log(/enter|leave/)).to eq(['pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a'])
      end
    end

    # (…and moves no box: both engines tell nothing, until something else changes the page)
    {
      'a transform'                          => "a.style.transform = 'translateX(200px)'",
      'a transform, from an animation frame' => "requestAnimationFrame(() => { a.style.transform = 'translateX(200px)' })",
      'a transform, by WAAPI'                => "a.animate({translate: ['0px', '200px']}, {duration: 100, fill: 'forwards'})",
      'the opacity'                          => "a.style.opacity = '0'"
    }.each do |what, change|
      it "stays as an animation changes #{what}" do
        session.find('#a').hover
        expect(at_rest(change)).to eq('under/a')
        expect(session.evaluate_async_script('frame().then(() => arguments[0](hovered()))')).to eq('under/a')
      end
    end

    # (…a write that lays nothing out no more than the frame it is in: a tooltip, a class or a state no rule reads)
    it 'stays as an attribute nothing reads is written' do
      session.find('#a').hover
      expect(at_rest("a.animate({translate: ['0px', '200px']}, {duration: 100, fill: 'forwards'})")).to eq('under/a')
      expect(after_frame("s.title = 'x'; s.className = 'x'; s.dataset.x = 'x'; s.ariaBusy = 'true'")).to eq(%w[under/a under/a])
    end

    # (…nor one that changes no box: Firefox; Chrome looks as it lays out)
    {
      'a colour'         => "s.style.color = 'red'",
      'a comment put in' => "s.append(new Comment('x'))"
    }.each do |what, change|
      it "stays as a script writes #{what}" do
        session.find('#a').hover
        expect(at_rest("a.animate({translate: ['0px', '200px']}, {duration: 100, fill: 'forwards'})")).to eq('under/a')
        expect(after_frame(change)).to eq(%w[under/a under/a])
      end
    end

    # (…what moves a box with no restyle)
    {
      'a value that sizes its control' => ['field.value = "long".repeat(20)', '<input id=field style="field-sizing: content; width: auto; min-width: 0; font: 20px monospace; padding: 0; border: 0; vertical-align: top" value="x">'],
      'a counter style'                => ["document.head.insertAdjacentHTML('beforeend', '<style>@counter-style far { system: cyclic; symbols: \"wwwwwwwwwwwwwwwwwwww\"; suffix: \"\" }</style>')", '<span id=field></span>'],
      'a shown script taken out'       => ['field.previousSibling.remove()', '<script type=x style="display: inline-block; width: 60px; height: 40px"></script><b id=field style="display: inline-block; width: 1px"></b>']
    }.each do |what, (change, before)|
      it "comes to what #{what} moves there" do
        style '#line { white-space: nowrap; width: 600px; top: 0; left: 0; height: 40px } #field::before { content: counter(n, far); font: 20px monospace } #hit { display: inline-block; width: 60px; height: 40px }'
        session.execute_script("document.body.insertAdjacentHTML('beforeend', arguments[0])", "<div id=line>#{before}<b id=hit></b></div>")
        session.find('#hit').hover
        expect(after_frame(change)).to eq(%w[line/hit line/field]).or eq(%w[line/hit line])
      end
    end

    it 'comes to what is there as a script writes a text' do
      session.find('#a').hover
      expect(at_rest("a.animate({translate: ['0px', '200px']}, {duration: 100, fill: 'forwards'})")).to eq('under/a')
      expect(after_frame("c.textContent = 'x'")).to eq(%w[under/a under/s])
    end

    # (…though a pointer that moves finds what it brings there)
    it 'stays as an animation changes the z-index' do
      style '#s { z-index: -1 }'
      session.find('#a').hover
      expect(at_rest("s.animate({zIndex: [-1, 9]}, {duration: 100, fill: 'forwards'})")).to eq('under/a')
      expect(session.evaluate_async_script('frame().then(() => arguments[0]([hovered(), document.elementFromPoint(100, 100).id]))')).to eq(%w[under/a s])
    end

    it 'comes to what a transform set at once moved from there' do
      style '#a { transition: none }'
      session.find('#a').hover
      expect(after_frame("a.style.transform = 'translateX(200px)'")).to eq(['under/a', 'under/s'])
    end
  end

  # (…both engines: 10 events in Chrome's 20 frames, 17 in Firefox's, and nothing told at rest)
  it 'comes and goes over what its own hover moves away, for as long as there are frames' do
    style '#a:hover { left: 180px }'
    session.find('#a').hover
    expect(at_rest('record()')).to eq('under/a')
    expect(log).to eq([])
    session.evaluate_async_script('let n = 20; const done = arguments[0], step = () => n-- > 0 ? requestAnimationFrame(step) : done(); step()')
    expect(log.count('mouseover s<a')).to be_between(3, 10)
    expect(log.count('mouseover a<s')).to eq(0)
  end

  it 'comes to what is there now while a button is held' do
    session.execute_script("record(); a.addEventListener('mousedown', () => setTimeout(() => { a.style.display = 'none' }))")
    session.find('#a').click(delay: 0.1)
    expect(log(/enter|leave/).drop(4)).to eq([
      'pointerdown a', 'mousedown a', 'pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a', 'pointerup s', 'mouseup s', 'click under'
    ])
  end

  # (…UI Events, whose `shiftKey` is of the keys held as the event is made, and Firefox; Chrome tells none)
  it 'tells the modifier keys held as it stays' do
    session.execute_script(<<~JS)
      addEventListener('mouseover', (e) => log.push(name(e.target) + ' ' + e.shiftKey));
      a.addEventListener('mousedown', () => setTimeout(() => { log.length = 0; a.remove(); }));
    JS
    session.find('#a').click(:shift, delay: 0.1)
    expect(session.evaluate_script('log.splice(0)')).to eq(['s true'])
    expect(after_frame('s.remove()').last).to eq('under')
    expect(session.evaluate_script("log.filter((l) => l.startsWith('under '))")).to eq(['under false'])
  end

  it 'comes to nothing before it has come anywhere' do
    session.visit '/'
    expect(after_frame('a.remove()')).to eq(['', ''])
    expect(session.evaluate_script('log')).to eq([])
  end

  it "comes to what is there now in a frame, and out of one that is taken out" do
    session.execute_script("s.innerHTML = '<iframe id=f src=/f style=\"width: 100px; height: 100px; border: 0\"></iframe>'; a.remove()")
    session.within_frame(0) do
      session.find('#a').hover
      expect(session.evaluate_script('hovered()')).to eq('under/a')
    end
    session.execute_script('log.splice(0)')
    expect(session.evaluate_async_script('frames[0].a.remove(); frame().then(() => arguments[0]([hovered(), frames[0].hovered()]))')).to eq(%w[under/s/f under/s])
    expect(session.evaluate_script('log.splice(0)')).to eq(['pointerover s<under', 'pointerenter s<under', 'mouseover s<under', 'mouseenter s<under'])
    expect(after_frame('f.remove()')).to eq(%w[under/s under/s])
    expect(session.evaluate_script('log.splice(0)')).to eq(['pointerover s<s', 'mouseover s<s'])
  end

  describe 'in a frame, come to with nothing hovered in the page' do
    before do
      session.visit '/'
      session.execute_script("a.insertAdjacentHTML('beforeend', '<iframe id=f src=/f style=\"display: block; width: 100px; height: 100px; border: 0\"></iframe>')")
      session.within_frame(0) { session.find('#a').hover }
      session.execute_script('log.splice(0)')
    end

    # (…Firefox tells nothing in a frame hidden)
    changes.each do |how, change|
      it "comes to what is there now in the page: #{how}" do
        expect(after_frame(change)).to eq(['under/a/f', 'under/s'])
        expect(session.evaluate_script('frames[0].hovered?.() ?? ""')).to eq('')
        expect(log(/enter|leave/)).to eq(['pointerout a', 'mouseout a', 'pointerout f<s', 'pointerover s<f', 'mouseout f<s', 'mouseover s<f'])
      end
    end

    it 'comes to what is there now in the page: taken out' do
      expect(after_frame('f.remove()')).to eq(['under/a', 'under/a'])
      expect(log(/enter|leave/)).to eq(['pointerover a<a', 'mouseover a<a'])
    end

    # (…where a page's own next document is told nothing before a move)
    it "comes to what is there in the frame's next document, once it has loaded" do
      expect(at_rest('frames[0].location.reload()')).to eq('under/a/f')
      expect(session.evaluate_script('frames[0].hovered()')).to eq('under/a')
      expect(log(/enter|leave/)).to eq(['pointerover a', 'mouseover a'])
    end
  end

  # (…the frame's load, or the focus gone into it, asking for the frame of whichever document has the pointer)
  describe 'at rest, with a frame of the page' do
    it 'comes to one that loads over it' do
      session.find('#a').hover
      session.execute_script('record()')
      insert = "a.insertAdjacentHTML('afterend', '<iframe id=f src=/f style=\"position: absolute; left: 50px; top: 50px; width: 100px; height: 100px; border: 0\"></iframe>')"
      expect(at_rest(insert)).to eq('under/f')
      expect(session.evaluate_script('frames[0].hovered()')).to eq('under/a')
      expect(log(/enter|leave/)).to eq(['pointerout a<f', 'pointerover f<a', 'mouseout a<f', 'mouseover f<a', 'pointerover a', 'mouseover a'])
    end

    it 'comes to what is there now as one loads elsewhere' do
      session.find('#a').hover
      session.execute_script('record()')
      expect(at_rest("a.style.display = 'none'; c.innerHTML = '<iframe src=/f></iframe>'")).to eq('under/s')
      expect(log(/enter|leave/)).to eq(['pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a'])
    end

    {
      'a control of it focused' => 'field.focus()',
      'its window focused'      => 'frames[0].focus()',
      'a control of it blurred' => ['field.focus()', 'field.blur()'],
      'the page taking it back' => ['field.focus()', 'focus()']
    }.each do |how, (*before, focus)|
      it "comes to what is there now, the focus moved in one elsewhere: #{how}" do
        session.execute_script("c.innerHTML = '<iframe srcdoc=\"<input>\"></iframe>'")
        session.execute_script("window.field = frames[0].document.querySelector('input'); #{before.join}")
        session.find('#a').hover
        session.execute_script('record()')
        expect(at_rest("a.style.display = 'none'; #{focus}")).to eq('under/s')
        expect(log(/enter|leave/)).to eq(['pointerout a<s', 'pointerover s<a', 'mouseout a<s', 'mouseover s<a'])
      end
    end
  end

  it 'is on an element of a shadow root put back where it was' do
    session.execute_script(<<~JS)
      const host = document.createElement('div');
      host.id = 'host';
      document.body.append(host);
      host.attachShadow({mode: 'open'}).innerHTML = '<p style="margin: 0; height: 50px">x</p>';
      window.inner = host.shadowRoot.firstChild;
    JS
    session.find('#host').hover
    session.execute_script("inner.style.height = '100px'")
    session.find('#host').hover
    hovered = session.evaluate_async_script("host.shadowRoot.append(inner); frame().then(() => arguments[0]([inner.matches(':hover'), hovered()]))")
    expect(hovered).to eq([true, 'host'])
  end
end
