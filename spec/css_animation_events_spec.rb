# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A CSS animation or transition as an object a page can hold — `CSSAnimation` / `CSSTransition` —
# and the events they fire. A page waits for a transition by listening for `transitionend`, not by
# reading a computed value: every "fade it out, then remove it" helper is written that way, and
# until these events existed each of them waited for something that never came.
#
# The events are fired from the RENDERING UPDATE, as a browser fires them, so they arrive in frame
# order rather than at the moment a style is written. Every figure here is measured against a real
# Chrome 151 (through Playwright — headless `--dump-dom` freezes the animation clock and reports no
# events at all).
RSpec.describe 'CSS animation and transition events' do
  def page(markup)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"><style>
               @keyframes grow { from { flex-grow: 0 } to { flex-grow: 4 } }
               .go   { animation: grow 300ms linear }
               .fade { transition: flex-grow 300ms linear }
               .to   { flex-grow: 7 }
             </style></head><body style="margin:0;font:16px Arial">#{markup}</body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  # Listen for everything, then make the change that starts them — which is the order a page does it
  # in, and the only order in which the first event can be observed.
  def watch(session)
    session.execute_script(<<~JS)
      window.log = [];
      setInterval(() => {}, 1000);          // the page has work, so the clock steps
      for (const t of ['animationstart', 'animationiteration', 'animationend', 'animationcancel',
                       'transitionrun', 'transitionstart', 'transitionend', 'transitioncancel']) {
        document.addEventListener(t, (e) => {
          window.log.push([t, e.animationName ?? e.propertyName, e.elapsedTime, e.target.id, e.bubbles].join(':'));
        });
      }
    JS
  end

  def drain(session, steps = 6)
    steps.times { session.evaluate_script('1') }
    session.evaluate_script('window.log')
  end

  # The whole sequence for one class change that starts an animation on one element and a transition
  # on another — including the ORDER, which is the transitions of the frame before its animations.
  it 'fires the animation and transition events of a frame in composite order' do
    s = page('<div id="a"></div><div id="b" class="fade"></div>')
    watch(s)
    s.execute_script(<<~JS)
      document.getElementById('a').className = 'go';
      document.getElementById('b').className = 'fade to';
    JS
    expect(drain(s)).to eq([
      'transitionrun:flex-grow:0:b:true',
      'transitionstart:flex-grow:0:b:true',
      'animationstart:grow:0:a:true',
      'transitionend:flex-grow:0.3:b:true',
      'animationend:grow:0.3:a:true'
    ])
  end

  # An animation a change DECLARES is found where the change can have moved a rule's match — under the written
  # element's parent — not by re-running every animation rule over the page (which a text edit anywhere used to cost).
  # So the reach has to cover what a selector can: an ancestor's class (`.on .t`), an earlier sibling's
  # (`.x ~ div .t`), and a text edit that empties an element (`.e:empty + .t`) — each starts exactly its animation.
  it 'starts an animation a class or text change declares through an ancestor, a sibling or :empty' do
    s = page('<style>.on .t1 { animation: grow 300ms linear } .x ~ div .t2 { animation: grow 300ms linear } ' \
             '.e:empty + .t3 { animation: grow 300ms linear }</style>' \
             '<div id="w1"><div><i id="t1" class="t1"></i></div></div>' \
             '<div id="w2"><span id="s2"></span><div><i id="t2" class="t2"></i></div></div>' \
             '<div><span id="e" class="e">x</span><i id="t3" class="t3"></i></div>')
    watch(s)
    s.execute_script(<<~JS)
      document.body.offsetHeight;
      document.getElementById('w1').className = 'on';
      document.getElementById('s2').className = 'x';
      document.getElementById('e').firstChild.data = '';
    JS
    expect(drain(s).select {|e| e.start_with?('animationstart') }.sort).to eq(%w[animationstart:grow:0:t1:true animationstart:grow:0:t2:true animationstart:grow:0:t3:true])
  end

  # …and the rules that declare an animation are looked up per rule SET: a sheet added after the page has been looked
  # at — a scoped rule, then one whose `:has()` no scope bounds — starts what it declares.
  it 'starts an animation a stylesheet added later declares' do
    s = page('<div id="w"><i id="t1"></i><i id="t2"></i></div>')
    watch(s)
    s.execute_script(<<~JS)
      document.body.offsetHeight;
      const style = document.createElement('style');
      style.textContent = '.late { animation: grow 300ms linear }';
      document.head.appendChild(style);
      document.body.offsetHeight;
      document.getElementById('t1').className = 'late';
    JS
    expect(drain(s).select {|e| e.start_with?('animationstart') }).to eq(%w[animationstart:grow:0:t1:true])
    s.execute_script(<<~JS)
      const style = document.createElement('style');
      style.textContent = '#w:has(.flag) #t2 { animation: grow 300ms linear }';
      document.head.appendChild(style);
      document.body.offsetHeight;
      document.getElementById('t1').appendChild(document.createElement('b')).className = 'flag';
    JS
    expect(drain(s).select {|e| e.start_with?('animationstart') }).to eq(%w[animationstart:grow:0:t1:true animationstart:grow:0:t2:true])
  end

  # `elapsedTime` is in SECONDS and counts the time the animation has been running, so an
  # `animationiteration` names the iteration it reached.
  it 'fires one animationiteration per boundary crossed' do
    s = page('<div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').style.animation = 'grow 200ms linear 3'")
    log = drain(s, 8)
    expect(log.grep(/animationiteration/)).to eq(['animationiteration:grow:0.2:a:true',
                                                  'animationiteration:grow:0.4:a:true'])
    expect(log.last).to eq('animationend:grow:0.6:a:true')
  end

  # …and going back, the end of the one it comes back to (Chrome 159, Firefox 162: `iteration 2`, `iteration 1`).
  it 'names the boundary an animation goes back across' do
    s = page('<div id="a" style="animation: grow 1s 3 linear paused"></div>')
    watch(s)
    [2500, 500].each do |time|
      drain s
      s.execute_script("document.getElementById('a').getAnimations()[0].currentTime = #{time}")
    end
    expect(drain(s).grep(/animationiteration/)).to eq(['animationiteration:grow:2:a:true', 'animationiteration:grow:1:a:true'])
  end

  # …and ONE per frame, not one per boundary: a frame that spans several iterations owes a single
  # event, naming the iteration it landed on (Chrome-measured — 19 boundaries over four frames fire
  # four events). Here 40ms iterations against the driver's 100ms step cross one or two at a time.
  # The update that starts the animation commits its start time after its animation frame callbacks and
  # queues its `animationstart` (idle to active: css-animations-2 §4.2's table owes that alone), which the
  # next update, a frame later, sends — with the `animationiteration` for the boundaries that frame
  # crossed since. (KNOWN GAP: csim takes no rendering opportunity while a CSS animation runs with no animation frame
  # callback queued — it renders once a step at the animation's next end, or an iteration's where anything listens for
  # one — where Chrome 156 and Firefox 159 render each frame and fire iteration 0.04 at 47 ms. An active animation owing
  # a frame as a queued rAF does — timers.rs `next_frame_delay` — would make every running spinner render 60 times a
  # virtual second: a perf question, on the backlog.)
  it 'fires one animationiteration per frame, not per boundary' do
    s = page('<div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').style.animation = 'grow 40ms linear 8'")
    log = drain(s, 6)
    expect(log.first).to eq('animationstart:grow:0:a:true')
    expect(log.grep(/animationiteration/)).to eq(['animationiteration:grow:0.08:a:true',
                                                  'animationiteration:grow:0.12:a:true',
                                                  'animationiteration:grow:0.2:a:true',
                                                  'animationiteration:grow:0.24:a:true',
                                                  'animationiteration:grow:0.28:a:true'])
  end

  # Replacing a running animation by another at the same position: the replaced one's cancel and the new one's start are
  # due at once, and sorted by composite order — the cancelled one sorted as owned by the element its cancel event is of,
  # before the animations it owns not cancelled (css-animations-2 §2.2, "for the purpose of sorting events"), where its
  # release had made it an animation of no class, sorted after them (WPT css-animations event-dispatch.tentative).
  it 'fires the cancel of a replaced animation before the start of the one replacing it' do
    s = page('<style>@keyframes other { from { flex-grow: 1 } to { flex-grow: 2 } }</style><div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').style.animation = 'grow 100s'")
    drain(s, 2)
    s.execute_script("window.log = []; document.getElementById('a').style.animation = 'other 100s'")
    expect(drain(s, 3).map {|e| e.split(':').first(2).join(':') }).to eq(%w[animationcancel:grow animationstart:other])
  end

  # An animation whose keyframes make its element `display: none` is no element made `display: none`: its animations are
  # terminated only where the style computes to none without the animations and transitions origins too (css-animations-2
  # §2.1; WPT display-none-dont-cancel.tentative, display-none-to-display-block-dont-cancel.tentative).
  it 'cancels none of the animations whose keyframe makes the element display: none' do
    s = page(<<~HTML)
      <style>@keyframes appear { 0% { display: none } 100% { display: block } } #a { display: none } #a.on { display: block; animation: appear 1s }</style>
      <div id="a">a</div>
    HTML
    watch(s)
    s.execute_script("document.getElementById('a').className = 'on'")
    log = drain(s, 3)
    expect(log).to eq(['animationstart:appear:0:a:true'])
    expect(s.evaluate_script("document.getElementById('a').getAnimations().length")).to eq(1)
  end

  # A NEGATIVE delay starts the animation part way through, and the first event says how far
  # (Chrome: `grow 300ms linear -100ms` reports `animationstart` at 0.1, not 0).
  it 'reports what a negative delay skipped' do
    s = page('<div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').style.animation = 'grow 300ms linear -100ms'")
    log = drain(s, 4)
    expect(log.first).to eq('animationstart:grow:0.1:a:true')
    expect(log.last).to eq('animationend:grow:0.3:a:true')
  end

  # Sending a property back where it came from is a NEW transition, and the page is told the first
  # one died: Chrome fires cancel, then a fresh run and start, then the end.
  it 'cancels and restarts a reversed transition' do
    s = page('<div id="b" style="transition: flex-grow 400ms linear"></div>')
    watch(s)
    s.execute_script("document.getElementById('b').style.flexGrow = '10'")
    2.times { s.evaluate_script('1') }
    s.execute_script("document.getElementById('b').style.flexGrow = '0'")
    expect(drain(s).map {|e| e.split(':').first }).to eq(
      %w[transitionrun transitionstart transitioncancel transitionrun transitionstart transitionend]
    )
  end

  # An animation the cascade stops naming part way through is CANCELLED, not ended — and its
  # `elapsedTime` is how long it had been running, not zero.
  # (The class goes on once the page is watched: an animation the page loads with runs from the load, as in a browser.)
  it 'cancels an animation the cascade stops naming' do
    s = page('<div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').className = 'go'")
    s.evaluate_script('1')
    s.execute_script("document.getElementById('a').className = ''")
    cancel = drain(s, 3).grep(/animationcancel/).first
    expect(cancel).to start_with('animationcancel:grow:')
    expect(cancel.split(':')[2].to_f).to be_between(0.05, 0.3).exclusive
  end

  # An element that stops being rendered runs nothing: its transitions are cancelled rather than
  # ended, and one that BECOMES rendered has no before-change style to transition from.
  it 'cancels a transition on an element that stops being rendered' do
    s = page('<div id="b" class="fade"></div>')
    watch(s)
    s.execute_script("document.getElementById('b').className = 'fade to'")
    s.evaluate_script('1')
    s.execute_script("document.getElementById('b').style.display = 'none'")
    cancel = drain(s, 3).grep(/transitioncancel/).first
    expect(cancel).to start_with('transitioncancel:flex-grow:')
    expect(cancel.split(':')[2].to_f).to be_between(0.05, 0.3).exclusive
  end

  # An element removed while its event waits is owed it still, at the element itself, now detached: one a `ready`
  # reaction removes in the rendering update's microtask checkpoint its `animationstart`, and one removed by a timer
  # its `animationcancel` (Chrome 156, measured).
  it 'fires an animation event at an element removed while it waits' do
    s = page('<div id="t"></div><div id="u"></div>')
    s.execute_script(<<~JS)
      window.log = [];
      setInterval(() => {}, 1000);
      const t = document.getElementById('t');
      t.addEventListener('animationstart', () => window.log.push('animationstart:' + t.isConnected));
      requestAnimationFrame(() => {
        t.className = 'go';
        const a = document.getElementById('u').animate([{ flexGrow: 0 }, { flexGrow: 1 }], 1000);
        a.ready.then(() => { window.log.push('ready'); t.remove(); });
      });
    JS
    expect(drain(s, 4)).to eq(['ready', 'animationstart:false'])
  end

  it 'fires animationcancel at an element removed while its animation runs' do
    s = page('<div id="t"></div>')
    s.execute_script(<<~JS)
      window.log = [];
      setInterval(() => {}, 1000);
      const t = document.getElementById('t');
      t.addEventListener('animationstart', () => { window.log.push('start'); setTimeout(() => t.remove(), 50); });
      t.addEventListener('animationcancel', () => window.log.push('cancel:' + t.isConnected));
      t.className = 'go';
    JS
    expect(drain(s, 6)).to eq(['start', 'cancel:false'])
  end

  it 'does not transition an element that has just become rendered' do
    s = page('<div id="b" class="fade" style="display:none"></div>')
    value = s.evaluate_script(<<~JS)
      (function () {
        const el = document.getElementById('b');
        getComputedStyle(el).flexGrow;             // resolve the before-change style — of nothing
        el.style.display = 'block';
        el.classList.add('to');
        return getComputedStyle(el).flexGrow;      // …so it lands on the new value at once
      })()
    JS
    expect(value).to eq('7')
  end

  describe 'the objects' do
    # `getAnimations()` reports CSS-driven animations too, as `CSSAnimation` / `CSSTransition`,
    # transitions first — and drops one that has finished and holds no value.
    it 'reports CSS animations and transitions' do
      s = page('<div id="a"></div>')
      s.execute_script(<<~JS)
        setInterval(() => {}, 1000);
        document.getElementById('a').className = 'go';
      JS
      s.evaluate_script('1')
      listed = s.evaluate_script(<<~JS)
        document.getAnimations().map((a) => a.constructor.name + ':' + (a.animationName ?? a.transitionProperty))
      JS
      expect(listed).to eq(['CSSAnimation:grow'])
      4.times { s.evaluate_script('1') }
      expect(s.evaluate_script('document.getAnimations().length')).to eq(0)
    end

    # A transition reports the PHYSICAL property name whichever spelling the page transitioned —
    # `padding-left`, never `padding-inline-start` — and a SHORTHAND transitions every longhand
    # under it.
    it 'names the physical property a shorthand transitioned' do
      s = page('<div id="c" style="transition: padding 300ms linear"></div>')
      watch(s)
      s.execute_script("document.getElementById('c').style.paddingLeft = '20px'")
      expect(drain(s).grep(/transitionend/)).to eq(['transitionend:padding-left:0.3:c:true'])
    end
  end

  # An animation the cascade REPLACES owes its cancel before the replacement's start — the order a
  # page relies on to tell "this one died" from "that one began".
  it 'cancels the animation it replaces before starting the new one' do
    s = page('<div id="a"></div>')
    watch(s)
    s.execute_script("document.getElementById('a').className = 'go'")
    s.evaluate_script('1')
    s.execute_script(<<~JS)
      const sheet = document.styleSheets[0];
      sheet.insertRule('@keyframes shrink { from { flex-grow: 4 } to { flex-grow: 0 } }', sheet.cssRules.length);
      document.getElementById('a').style.animation = 'shrink 300ms linear';
    JS
    log = drain(s, 2)
    # (…whenever the replaced one started: its start is the frame after the style that made it.)
    expect(log.index { _1.start_with?('animationcancel:grow') }).to be < log.index { _1.start_with?('animationstart:shrink') }
  end

  # Whichever realm's script listens: a frame's `addEventListener` on this document's element hears the event with its
  # animation, which is made only where something could hear it (the listener counted the frame's realm alone).
  it "gives the event its animation for a listener another realm added" do
    s = page('<div id="a"></div><iframe srcdoc="<!doctype html><body>"></iframe>')
    s.execute_script(<<~JS)
      window.log = [];
      setInterval(() => {}, 1000);
      const a = document.getElementById('a');
      document.querySelector('iframe').contentWindow.EventTarget.prototype.addEventListener.call(a, 'animationstart', (e) => {
        window.log.push(e.animation && e.animation.animationName);
      });
      a.className = 'go';
    JS
    expect(drain(s, 2)).to eq(['grow'])
  end

  # A transition made and cancelled before any rendering update looked at it owes nothing: css-transitions-2 §5 sends
  # events for where a transition's phase moved since the previous frame, and it was idle then and is idle now. Firefox
  # 159: none; Chrome 156: `transitionrun transitionstart transitioncancel`. (One a frame callback cancels has been
  # looked at, its `transitionrun` sent, and owes its `transitioncancel`: WPT css-transitions/transitioncancel-002.)
  it 'fires nothing for a transition made and cancelled before a rendering update' do
    s = page('<div id="a" style="transition: flex-grow 100ms linear"></div>')
    watch(s)
    s.execute_script(<<~JS)
      const a = document.getElementById('a');
      a.className = 'to'; getComputedStyle(a).flexGrow;
      a.style.transition = 'none'; getComputedStyle(a).flexGrow;
    JS
    expect(drain(s, 4).grep(/^transition/)).to eq([])
  end

  # A running transition a script finishes — `finish()`, or a start time or duration that puts it past its end — its style
  # changed in the same task, has not been seen to end by any rendering update: it is still running for that style
  # change, which cancels it — reversed, a new one starting, as long as the first ran; not rendered or gone from the
  # document, it is canceled outright. It used to end at once, `transitionend`, and its reversal to take no time at all. Chrome 159 and Firefox 162: `transitioncancel`, and the reversal 400 ms
  # (csim-bench wk65 `S6` heldfinish, finhide, finrm, `T9b`).
  {
    'reversed' => ["a.className = ''", %w[transitionrun transitionstart transitioncancel transitionrun transitionstart]],
    'its start time moved past its end, reversed' => [
      "a.getAnimations()[0].startTime = document.timeline.currentTime - 3000; a.className = ''",
      %w[transitionrun transitionstart transitioncancel transitionrun transitionstart]
    ],
    'its duration shortened past where it stands, reversed' => [
      "a.getAnimations()[0].effect.updateTiming({duration: 50}); a.className = ''",
      %w[transitionrun transitionstart transitioncancel transitionrun transitionstart]
    ],
    'no longer rendered' => ["a.style.display = 'none'", %w[transitionrun transitionstart transitioncancel]],
    # (…heard at the element itself: one out of the document bubbles to no document)
    'gone from the document' => [
      "a.remove(); for (const t of ['transitionend', 'transitioncancel']) a.addEventListener(t, () => log.push(t))",
      %w[transitionrun transitionstart transitioncancel]
    ]
  }.each do |what, (change, events)|
    it "cancels a transition a script finished as its style changes: #{what}" do
      s = page('<div id="a" style="transition: flex-grow 2s linear"></div>')
      watch(s)
      s.execute_script(<<~JS)
        const a = document.getElementById('a');
        getComputedStyle(a).flexGrow;
        a.className = 'to';
      JS
      drain(s, 2)
      finish = change.include?('getAnimations') ? '' : 'a.getAnimations()[0].finish();'
      s.execute_script(<<~JS)
        const a = document.getElementById('a');
        #{finish}
        #{change};
        getComputedStyle(a).flexGrow;
      JS
      expect(drain(s, 2).map {|e| e.split(':').first }).to eq(events)
    end
  end

  # The event interfaces themselves: readonly attributes, a required `type`, and the WebIDL
  # conversions (`null` is the string "null"; a non-finite `elapsedTime` is a TypeError).
  it 'constructs the event interfaces as WebIDL says' do
    s = page('<div id="a"></div>')
    expect(s.evaluate_script(<<~JS)).to eq([true, true, 'null', 0, true])
      (function () {
        const missingType = (() => { try { new AnimationEvent(); return false; } catch (e) { return e instanceof TypeError; } })();
        const nonFinite = (() => {
          try { new TransitionEvent('t', { elapsedTime: Infinity }); return false; } catch (e) { return e instanceof TypeError; }
        })();
        const e = new AnimationEvent('animationend', { animationName: null, elapsedTime: 0 });
        const readonly = (() => { try { e.elapsedTime = 5; } catch (_) {} return e.elapsedTime === 0; })();
        return [missingType, nonFinite, e.animationName, e.elapsedTime, readonly];
      })()
    JS
  end

  # DOM "invoke" steps 8-10: a trusted `animationend` that finds no listener of its own type at an object runs that
  # object's `webkitAnimationEnd` ones, its `type` the legacy one while they do — and only there: `#a`, with an
  # `animationend` listener of its own, hears that alone (and so does the document, whose `animationend` listener
  # `watch` added), and an event a script dispatches never falls back. Every legacy listener is added by a FRAME's
  # script, which is the case an "is there a legacy listener" flag kept per realm would miss.
  it "runs an object's legacy-type listeners where it has none of the event's own" do
    s = page('<div id="w"><div id="a"></div></div><iframe></iframe>')
    watch(s)
    s.execute_script(<<~JS)
      window.legacy = [];
      const a = document.getElementById('a');
      a.addEventListener('animationend', (e) => window.legacy.push(`a ${e.type} ${e.isTrusted}`));
      frames[0].eval(`
        const note = (who) => (e) => parent.legacy.push(who + ' ' + e.type + ' ' + e.isTrusted);
        for (const id of ['a', 'w']) parent.document.getElementById(id).addEventListener('webkitAnimationEnd', note(id));
        parent.document.addEventListener('webkitAnimationEnd', note('document'));
      `);
      a.dispatchEvent(new AnimationEvent('animationend', { bubbles: true }));
      a.className = 'go';
    JS
    drain(s)
    expect(s.evaluate_script('window.legacy')).to eq([
      'a animationend false',
      'a animationend true',
      'w webkitAnimationEnd true'
    ])
  end

  # (Chrome 159 and Firefox 162, 2026-12-28)
  it 'starts and ends a transition once, however often it is played again' do
    s = page('<style>.fade { transition: opacity 200ms linear }</style><div id="b" class="fade"></div>')
    told = ->(change) {
      s.evaluate_async_script(<<~JS)
        const done = arguments[0], log = [], listening = new AbortController();
        for (const t of ['transitionrun', 'transitionstart', 'transitionend', 'transitioncancel']) b.addEventListener(t, (e) => log.push(t), {signal: listening.signal});
        b.style.opacity = b.style.opacity === '0' ? 1 : 0;
        const [transition] = b.getAnimations();
        setTimeout(() => { #{change} }, 90);
        setTimeout(() => { listening.abort(); done(log); }, 700);
      JS
    }
    expect([
      'transition.pause(); setTimeout(() => transition.play(), 100);',
      'transition.updatePlaybackRate(2);',
      'transition.reverse();'
    ].map(&told)).to eq([%w[transitionrun transitionstart transitionend]] * 3)
  end

  # The rendering updates a browser makes while a timer of the page's is still to come (Chrome 159, Firefox 162, 2026-12-28): the
  # style a script changed starts its animation in the next one, and its events are sent as it comes to them.
  describe 'ahead of a timer due later' do
    # The events told by `ms` after `change` ran in a page with nothing else to do.
    def by(session, ms, change)
      session.evaluate_async_script(<<~JS)
        const done = arguments[0], log = [];
        for (const t of ['animationstart', 'animationiteration', 'animationend']) {
          document.addEventListener(t, (e) => log.push(t));
        }
        #{change}
        setTimeout(() => done(log), #{ms});
      JS
    end

    it 'starts the animation of an element a script inserted' do
      s = page('')
      expect(by(s, 100, %(document.body.insertAdjacentHTML('beforeend', '<div class="go"></div>');))).to eq(['animationstart'])
    end

    it 'comes to the end of its delay, and to its end' do
      s = page('')
      insert = %(document.body.insertAdjacentHTML('beforeend', '<div class="go" style="animation-delay: 60ms; animation-duration: 60ms"></div>');)
      expect(by(s, 40, insert)).to eq([])
      expect(by(s, 100, insert)).to eq(%w[animationstart])
      expect(by(s, 200, insert)).to eq(%w[animationstart animationend])
    end

    it 'comes to the end of each iteration' do
      s = page('')
      insert = ->(count) { %(document.body.insertAdjacentHTML('beforeend', '<div class="go" style="animation-duration: 60ms; animation-iteration-count: #{count}"></div>');) }
      expect(by(s, 400, insert.call(4))).to eq(['animationstart', *['animationiteration'] * 3, 'animationend'])
      expect(by(s, 400, insert.call('infinite')).count('animationiteration')).to be_between(5, 6)
    end

    it 'comes to the end of each iteration backwards' do
      s = page('')
      expect(by(s, 290, <<~JS)).to eq(['animationstart', *['animationiteration'] * 3])
        document.body.insertAdjacentHTML('beforeend', '<div class="go" style="animation-duration: 100ms; animation-iteration-count: 3"></div>');
        setTimeout(() => document.body.lastElementChild.getAnimations()[0].reverse(), 240);
      JS
    end
  end
end
