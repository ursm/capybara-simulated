# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `element.animate()` and the `Animation` it returns — the same value model CSS animations use,
# reached through script. The timing model's whole content is two numbers: a START TIME (the moment
# the animation's own time was zero) while it runs, and a HOLD TIME (its own time, held still) while
# it is paused, idle or finished; every method is a rule for moving a value between the two.
#
# Every figure is Chrome 151-measured on this machine.
RSpec.describe 'Web Animations' do
  def page(markup = '<div id="a"></div>')
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head>
             <body style="margin:0;font:16px Arial">#{markup}</body></html>)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  it 'reports the value the animation has reached' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['50px', 'running', 500])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ blockSize: ['0px', '100px'] }, 1000);
        anim.currentTime = 500;
        return [getComputedStyle(div).height, anim.playState, anim.currentTime];
      })()
    JS
  end

  # A keyframe may name a FLOW-RELATIVE property, which is the same value as its physical twin — so
  # the layout engine, which reads the physical name, sees it.
  it 'animates a logical property through its physical twin' do
    s = page('<div id="a" style="width:0;height:0"></div>')
    expect(s.evaluate_script(<<~JS)).to eq(['0px', '50px'])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ blockSize: ['0px', '100px'] }, 1000);
        anim.currentTime = 500;
        return [getComputedStyle(div).width, getComputedStyle(div).height];
      })()
    JS
  end

  # `pause()` holds the animation where it is; `finish()` sends it to its end AND resolves the start
  # time, which is what makes it finished rather than paused; and with no fill it then applies
  # nothing at all.
  it 'moves between paused, finished and idle' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['paused', '50px', 'finished', '0px', 'idle', '0px'])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ blockSize: ['0px', '100px'] }, 1000);
        anim.currentTime = 500;
        anim.pause();
        const out = [anim.playState, getComputedStyle(div).height];
        anim.finish();
        out.push(anim.playState, getComputedStyle(div).height);
        anim.cancel();
        out.push(anim.playState, getComputedStyle(div).height);
        return out;
      })()
    JS
  end

  # …and one that FILLS FORWARDS holds its last keyframe after it ends.
  it 'holds the last keyframe when it fills forwards' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['1', '4'])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate([{ flexGrow: 0 }, { flexGrow: 4 }], { duration: 100000, fill: 'forwards' });
        anim.pause();
        anim.currentTime = 25000;
        const at = getComputedStyle(div).flexGrow;
        anim.finish();
        return [at, getComputedStyle(div).flexGrow];
      })()
    JS
  end

  # `alternate` turns every odd iteration around, so 1500ms into 1000ms iterations is the second one
  # a quarter through — which reversed is three quarters.
  it 'runs iterations in the direction the timing asks for' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['50px', '75px'])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ blockSize: ['0px', '100px'] },
                                 { duration: 1000, iterations: 3, direction: 'alternate' });
        anim.pause();
        anim.currentTime = 1500;
        const half = getComputedStyle(div).height;
        anim.currentTime = 1250;
        return [half, getComputedStyle(div).height];
      })()
    JS
  end

  # Keyframes with no offsets are spaced evenly; a property given ONE value is a to-keyframe, which
  # animates from whatever the element already has.
  it 'computes the missing keyframe offsets' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([[0, 0.5, 1], [[1, '300px']]])
      (function () {
        const div = document.getElementById('a');
        const even = div.animate([{ opacity: 0 }, { opacity: 0.5 }, { opacity: 1 }], 100);
        const single = div.animate({ blockSize: '300px' }, 100);
        return [even.effect.getKeyframes().map((k) => k.computedOffset),
                single.effect.getKeyframes().map((k) => [k.computedOffset, k.blockSize])];
      })()
    JS
  end

  # A property that cannot be animated at all is dropped when the keyframes are processed — which is
  # a different thing from one whose values can't be interpolated: that one flips discretely.
  it 'drops a property that is not animatable' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['horizontal-tb', 0])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ writingMode: 'vertical-rl' }, { duration: 1, easing: 'step-start' });
        return [getComputedStyle(div).writingMode, anim.effect.getKeyframes().length];
      })()
    JS
  end

  # A keyframe's step easing is on the side of a jump the effect is (css-easing's before flag): run in reverse, an animation in its
  # after phase is before it (WPT effect-value-step-easing-reversed-direction.html; Chrome 159, Firefox 162).
  it 'eases a keyframe before its jump where a reversed effect has ended' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([['0px', '100px'], ['100px', '0px']])
      ['normal', 'reverse'].map((direction) => ['before', 'after'].map((phase) => {
        const div  = document.getElementById('a');
        const anim = div.animate({left: ['0px', '100px'], easing: 'steps(1, jump-start)'}, {duration: 100, delay: 100, fill: 'both', direction});
        anim.pause();
        anim.currentTime = phase === 'before' ? 0 : 200;
        const left = getComputedStyle(div).left;
        anim.cancel();
        return left;
      }))
    JS
  end

  it 'reports its computed timing' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([0.25, 1, 1000, 3000, 0])
      (function () {
        const anim = document.getElementById('a').animate({ opacity: [0, 1] },
                       { duration: 1000, iterations: 3, direction: 'alternate' });
        anim.pause();
        anim.currentTime = 1750;
        const t = anim.effect.getComputedTiming();
        return [t.progress, t.currentIteration, t.duration, t.activeDuration, t.startTime];
      })()
    JS
  end

  # `getAnimations()` reports the element's own, in the order they were created — which is also the
  # order they are applied in, so a later one wins a property they share.
  it 'lists the animations on an element in composite order' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([2, '3'])
      (function () {
        const div = document.getElementById('a');
        const first = div.animate([{ flexGrow: 0 }, { flexGrow: 4 }], { duration: 1000, fill: 'both' });
        const second = div.animate([{ flexGrow: 3 }, { flexGrow: 3 }], { duration: 1000, fill: 'both' });
        first.pause(); second.pause();
        first.currentTime = 500; second.currentTime = 500;
        return [div.getAnimations().length, getComputedStyle(div).flexGrow];
      })()
    JS
  end

  # The API surface itself: a page feature-probes these constructors before using `animate()`, and
  # `document.getAnimations()` used to answer for the document NODE as an animation target — always
  # an empty list, which is a probe-passing lie rather than an absence.
  it 'exposes the Web Animations interfaces' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([%w[function function function function function], true, true, true, [0, 1]])
      (function () {
        const div = document.getElementById('a');
        const types = [typeof Animation, typeof KeyframeEffect, typeof AnimationEffect,
                       typeof DocumentTimeline, typeof AnimationPlaybackEvent];
        const before = document.getAnimations().length;
        const anim = div.animate([{ opacity: 0 }, { opacity: 1 }], 1000);
        return [types, anim instanceof Animation, anim instanceof EventTarget,
                anim.effect instanceof KeyframeEffect, [before, document.getAnimations().length]];
      })()
    JS
  end

  # `cancel(); play()` is how a page restarts an animation — the cancelled one has to come back.
  it 'plays again after being cancelled' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq(['idle', false, 'paused', '5', true])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate([{ flexGrow: 0 }, { flexGrow: 10 }], { duration: 1000, fill: 'both' });
        anim.cancel();
        const out = [anim.playState, div.getAnimations().includes(anim)];
        anim.play();
        anim.pause();
        anim.currentTime = 500;
        out.push(anim.playState, getComputedStyle(div).flexGrow, div.getAnimations().includes(anim));
        return out;
      })()
    JS
  end

  # An effect that targets a PSEUDO-ELEMENT does not animate the element: a page fading its
  # `::before` must not fade the element itself, or nothing on the page can be seen any more.
  it 'keeps a pseudo-element animation off the element' do
    s = page('<style>#a::before { content: "x"; display: block }</style><div id="a"></div>')
    expect(s.evaluate_script(<<~JS)).to eq(['::before', '1', 0])
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate({ opacity: [1, 0] }, { duration: 1000, pseudoElement: '::before' });
        anim.pause();
        anim.currentTime = 1000;
        return [anim.effect.pseudoElement, getComputedStyle(div).opacity, div.getAnimations().length];
      })()
    JS
  end

  # `composite: 'add'` composes with the value underneath instead of replacing it.
  it 'adds to the underlying value under composite: add' do
    s = page('<div id="a" style="flex-grow:5"></div>')
    expect(s.evaluate_script(<<~JS)).to eq('7')
      (function () {
        const div = document.getElementById('a');
        const anim = div.animate([{ flexGrow: 1 }, { flexGrow: 3 }], { duration: 1000, composite: 'add' });
        anim.pause();
        anim.currentTime = 500;
        return getComputedStyle(div).flexGrow;
      })()
    JS
  end

  # In the object form each property's values are spread over the WHOLE animation on their own, so
  # three opacities and two flex-grows put the flex-grows at 0 and 1 — not at 0 and a half. And a
  # shorthand is reported as the shorthand it was written as, however many longhands it drives.
  it 'spaces each property over its own offsets' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([[[0, '0', '1'], [0.5, '0.5', nil], [1, '1', '2']], ['margin'], '5px'])
      (function () {
        const div = document.getElementById('a');
        const mixed = div.animate({ opacity: [0, 0.5, 1], flexGrow: ['1', '2'] }, 1000);
        const shorthand = div.animate({ margin: ['0px', '10px'] }, 1000);
        shorthand.pause();
        shorthand.currentTime = 500;
        const keys = Object.keys(shorthand.effect.getKeyframes()[0])
                           .filter((k) => !['offset', 'computedOffset', 'easing', 'composite'].includes(k));
        return [mixed.effect.getKeyframes().map((k) => [k.computedOffset, k.opacity ?? null, k.flexGrow ?? null]),
                keys, getComputedStyle(div).marginLeft];
      })()
    JS
  end

  # The `finished` promise is how a page waits for an animation, and the commonest way one finishes
  # is neither `finish()` nor a seek — the clock simply carries it past its end.
  it 'settles the finished promise when the clock runs out' do
    s = page
    s.execute_script(<<~JS)
      window.log = [];
      setInterval(() => {}, 1000);          // the page has work, so the clock steps
      const div = document.getElementById('a');
      const anim = div.animate([{ flexGrow: 0 }, { flexGrow: 10 }], 300);
      anim.onfinish = (e) => log.push('event:' + e.constructor.name + ':' + (e.timelineTime != null));
      anim.finished.then(() => log.push('promise:' + anim.playState));
      const other = div.animate([{ opacity: 0 }, { opacity: 1 }], 100000);
      other.finished.catch((err) => log.push('rejected:' + err.name));
      window.other = other;
    JS
    5.times { s.evaluate_script('1') }
    s.execute_script('other.cancel()')
    3.times { s.evaluate_script('1') }
    expect(s.evaluate_script('log')).to eq(['promise:finished', 'event:AnimationPlaybackEvent:true',
                                            'rejected:AbortError'])
  end

  # The timeline is the driver's own clock — the same one CSS animations advance on and
  # `requestAnimationFrame` is handed — so a script animation and an `@keyframes` stay in step, and
  # a running animation moves as the event loop steps.
  it 'advances on the driver clock' do
    s = page
    s.execute_script(<<~JS)
      setInterval(() => {}, 1000);          // the page has work, so the clock steps
      window.anim = document.getElementById('a').animate([{ flexGrow: 0 }, { flexGrow: 10 }],
                                                         { duration: 1000, fill: 'both' });
    JS
    seen = Array.new(4) { s.evaluate_script("getComputedStyle(document.getElementById('a')).flexGrow").to_f }
    expect(seen.uniq.size).to be > 1
    expect(seen).to eq(seen.sort)
    expect(seen.last).to be <= 10
  end

  # An animation started as another finishes goes on to its own end, on a page nothing else moves.
  it 'finishes an animation started in the reaction to another that finished' do
    s = page
    s.execute_script(<<~JS)
      const log  = window.log = [];
      const play = () => document.getElementById('a').animate({opacity: [0, 1]}, 5);
      play().finished.then(() => {
        log.push('first');
        const next = play();
        next.onfinish = () => log.push('event');
        next.finished.then(() => log.push('second'));
      });
    JS
    6.times { s.evaluate_script('1') }
    expect(s.evaluate_script('log')).to eq(%w[first second event])
  end

  # What an animation showed on a pseudo-element is the cascade's again once it ends, is canceled or goes to another
  # target, as on an element.
  it 'takes its values off a pseudo-element once it is over' do
    s = page(<<~HTML)
      <style>@keyframes faint { from, to { opacity: .3 } } i::before { content: 'x' } .faint::before { animation: faint 40ms }</style>
      <i id="css"></i><i id="over"></i><i id="canceled"></i><i id="moved"></i>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq(['0.3'] * 4)
      (function () {
        const el    = (id) => document.getElementById(id);
        const faint = (id, duration) => el(id).animate({opacity: [.3, .3]}, {duration, pseudoElement: '::before'});
        window.shown = () => ['css', 'over', 'canceled', 'moved'].map((id) => getComputedStyle(el(id), '::before').opacity);
        el('css').className = 'faint';
        faint('over', 40);
        window.canceled = faint('canceled', 1e5);
        window.moved    = faint('moved', 1e5);
        return shown();
      })()
    JS

    6.times { s.evaluate_script('1') }
    expect(s.evaluate_script('shown()')).to eq(%w[1 1 0.3 0.3])

    s.execute_script('canceled.cancel(); moved.effect.pseudoElement = null')
    expect(s.evaluate_script('shown()')).to eq(['1'] * 4)
  end

  # Chrome 159 and Firefox 162 agree on every figure of these.
  describe 'of a pseudo-element' do
    def stylesheet(css, markup)
      page("<style>@keyframes k { from { color: rgb(0, 0, 0) } to { color: rgb(100, 200, 0) } } .none { display: none } #{css}</style>#{markup}")
    end

    it 'shows nothing of one whose element generates no box, and starts its CSS animation again as it does' do
      s = stylesheet('#a::before { content: "x"; color: rgb(9, 9, 9); animation: k 100s linear -50s }', '<div id="a">a</div>')
      expect(s.evaluate_script(<<~JS)).to eq([['rgb(50, 100, 0)', 1], ['rgb(9, 9, 9)', 0], ['rgb(50, 100, 0)', 1]])
        (function () {
          const a = document.getElementById('a');
          const read = () => [getComputedStyle(a, '::before').color, a.getAnimations({ subtree: true }).length];
          const shown = read();
          a.className = 'none';
          const hidden = read();
          a.className = '';
          return [shown, hidden, read()];
        })()
      JS
    end

    it 'starts no transition of one from the style it had before its element was hidden' do
      s = stylesheet('#a::before { content: "x"; color: rgb(1, 1, 1); transition: color 100s linear -50s } #a.x::before { color: rgb(101, 1, 1) }', '<div id="a">a</div>')
      expect(s.evaluate_script(<<~JS)).to eq(['rgb(1, 1, 1)', 'rgb(101, 1, 1)', 0])
        (function () {
          const a = document.getElementById('a'), color = () => getComputedStyle(a, '::before').color;
          const before = color();
          a.className = 'none';
          color();
          a.className = 'x';
          return [before, color(), a.getAnimations({ subtree: true }).length];
        })()
      JS
    end

    it 'starts no transition of one from the style it had before its element was taken out of the document' do
      s = stylesheet('#a::before { content: "x" } #a::before, #a::marker { color: rgb(1, 1, 1); transition: color 100s } .x #a::before, .x #a::marker { color: rgb(101, 1, 1) }', '<ul id="u"><li id="a">a</ul>')
      expect(s.evaluate_script(<<~JS)).to eq(['rgb(1, 1, 1)', 'rgb(1, 1, 1)', 'rgb(101, 1, 1)', 'rgb(101, 1, 1)', 0])
        (function () {
          const a = document.getElementById('a'), u = document.getElementById('u');
          const colors = () => ['::before', '::marker'].map((pseudo) => getComputedStyle(a, pseudo).color);
          const before = colors();
          u.remove();
          u.className = 'x';
          document.body.append(u);
          return [...before, ...colors(), a.getAnimations({ subtree: true }).length];
        })()
      JS
    end

    it 'starts a transition of one while an ancestor animates' do
      s = stylesheet('#a::before { content: "x" } #a::before, #a::marker { color: rgb(1, 1, 1); transition: color 100s } .x #a::before, .x #a::marker { color: rgb(101, 1, 1) }', '<ul id="u"><li id="a">a</ul>')
      expect(s.evaluate_async_script(<<~JS)).to contain_exactly('::before', '::marker')
        const done = arguments[0], a = document.getElementById('a'), u = document.getElementById('u');
        u.animate({ opacity: [0, 1] }, 100000);
        a.getAnimations({ subtree: true });
        setTimeout(() => {
          u.className = 'x';
          done(a.getAnimations({ subtree: true }).map((animation) => animation.effect.pseudoElement));
        }, 50);
      JS
    end

    it 'animates a marker and a backdrop, by a script and by the style sheet' do
      s = stylesheet('#m::marker, #d::backdrop { color: rgb(9, 9, 9); animation: k 100s linear -50s }', '<ul><li id="m">m</li><li id="w">w</li></ul><dialog id="d">d</dialog>')
      expect(s.evaluate_script(<<~JS)).to eq(['rgb(50, 100, 0)', 'rgb(50, 100, 0)', 'rgb(50, 100, 0)', 'rgb(0, 0, 0)'])
        (function () {
          const $ = (id) => document.getElementById(id);
          $('d').showModal();
          $('w').animate([{ color: 'rgb(0, 0, 0)' }, { color: 'rgb(100, 200, 0)' }], { duration: 100000, delay: -50000, pseudoElement: '::marker' });
          return [getComputedStyle($('m'), '::marker').color, getComputedStyle($('d'), '::backdrop').color, getComputedStyle($('w'), '::marker').color, getComputedStyle($('w')).color];
        })()
      JS
    end

    # (…nothing its element hands it moves: the root's font and line height reach it past the element's own)
    it 'resolves the rem and rlh of a marker and a backdrop by the root an animation moves' do
      s = stylesheet(<<~CSS, '<ul><li id="m">m</li></ul><dialog id="d">d</dialog>')
        html { font-size: 10px; line-height: 12px }
        body { font: inherit !important }
        #m, #d { font-size: 10px; line-height: 12px }
        #m::marker { --w: 2rem; font-size: var(--w) }
        #d::backdrop { font-size: 2rlh; margin-left: 1rem }
      CSS
      expect(s.evaluate_async_script(<<~JS)).to eq([['20px', '24px', '10px'], ['60px', '80px', '30px']])
        const done = arguments[0], $ = (id) => document.getElementById(id);
        $('d').showModal();
        const read = () => {
          const backdrop = getComputedStyle($('d'), '::backdrop');
          return [getComputedStyle($('m'), '::marker').fontSize, backdrop.fontSize, backdrop.marginLeft];
        };
        const before = read();
        document.documentElement.animate({ fontSize: ['30px', '30px'], lineHeight: ['40px', '40px'] }, { duration: 100000, delay: 50 });
        setTimeout(() => done([before, read()]), 200);
      JS
    end

    # (Chrome's; Firefox refuses to animate these two)
    it 'shows an effect on a placeholder, and nothing on the element for one on a first letter' do
      s = page('<input id="i" placeholder="p"><p id="p">p</p>')
      expect(s.evaluate_script(<<~JS)).to eq(['rgb(50, 100, 0)', 'rgb(0, 0, 0)', 'rgb(0, 0, 0)'])
        (function () {
          const $ = (id) => document.getElementById(id);
          const animate = (el, pseudoElement) => el.animate([{ color: 'rgb(0, 0, 0)' }, { color: 'rgb(100, 200, 0)' }], { duration: 100000, delay: -50000, pseudoElement });
          animate($('i'), '::placeholder');
          animate($('p'), '::first-letter');
          return [getComputedStyle($('i'), '::placeholder').color, getComputedStyle($('p'), '::first-letter').color, getComputedStyle($('p')).color];
        })()
      JS
    end

    # Selectors 4 §3.6.4: a `::-webkit-` name is a valid pseudo-element at parse time, whatever the browser renders.
    it 'takes a ::-webkit- name, as the selector it is' do
      s = page
      expect(s.evaluate_script(<<~JS)).to eq(['::-webkit-slider-thumb', nil, 'SyntaxError'])
        (function () {
          const a = document.getElementById('a');
          const named = (pseudoElement) => { try { return a.animate({ opacity: [0, 1] }, { duration: 1, pseudoElement }).effect.pseudoElement; } catch (e) { return e.name; } };
          return [named('::-webkit-slider-thumb'), document.querySelector('::-webkit-slider-thumb'), named('::-moz-range-thumb')];
        })()
      JS
    end
  end

  # An element adopted as it animates is shown by the document it is in now: its window's getComputedStyle and its
  # getAnimations() — the animation the same one, which its pause, seek and cancel still reach (Firefox's; Chrome's the same
  # but for the seek and the cancel of one adopted out of a frame).
  it 'goes on showing an element adopted into another document, and back' do
    s = page('<div id="a">a</div><iframe id="f" srcdoc="<!DOCTYPE html><body>f"></iframe>')
    s.within_frame('f') { s.find('body', text: 'f') }
    expect(s.evaluate_script(<<~JS)).to eq(['50px', '50px', 'running', [true, false], '50px', [false, true], '75px', '0px'])
      (function () {
        const el = document.getElementById('a'), frame = document.getElementById('f').contentWindow;
        const margin = (w) => w.getComputedStyle(el).marginLeft;
        const a = el.animate([{ marginLeft: '0px' }, { marginLeft: '100px' }], { duration: 100000, delay: -50000 });
        const listed = () => [frame.document.getAnimations().includes(a), document.getAnimations().includes(a)];
        const out = [margin(window)];
        frame.document.body.append(el);
        out.push(margin(frame), a.playState, listed());
        document.body.append(el);
        out.push(margin(window), listed());
        a.pause();
        a.currentTime = 25000;
        out.push(margin(window));
        a.cancel();
        out.push(margin(window));
        return out;
      })()
    JS
  end

  # `getAnimations()` goes by the playback rate there is: one that `updatePlaybackRate()` gives counts once it is applied: as the
  # animation is next ready, or at once where it is finished (Web Animations). Chrome 159 and Firefox 162.
  it 'lists an animation by its playback rate, not by one that is pending' do
    s = page('<div id="a">x</div>')
    listed = s.evaluate_async_script(<<~JS)
      (async (done) => {
        const listed = [];
        for (const [at, rate] of [[0, 0], [0, -1], [200000, -1]]) {
          const animation = a.animate({opacity: [0, 1]}, {duration: 100000, delay: 1000});
          animation.currentTime = at;
          await animation.ready;
          const before = a.getAnimations().length;
          animation.updatePlaybackRate(rate);
          listed.push([before, a.getAnimations().length]);
          animation.cancel();
        }
        done(listed);
      })(arguments[0]);
    JS
    expect(listed).to eq([[1, 1], [1, 1], [0, 1]])
  end

  # What a script holds of a document that is gone, whose timeline is inactive (web-animations-1 §4.3.1).
  describe 'an animation of a document that is gone' do
    let(:reads) {
      <<~JS
        const calling = (step) => { try { return step() ?? null; } catch (e) { return e.name; } };
        const read = (a) => [a.playState, a.currentTime, a.playbackRate, a.pending, a.replaceState, a.overallProgress, a.timeline.currentTime];
        const timed = (e) => [e.getTiming().duration, e.getComputedTiming().localTime, e.getComputedTiming().progress, e.composite, e.iterationComposite, e.pseudoElement];
      JS
    }

    # …the page's, held by a window it opened: its engine went with it, so it is idle, and nothing moves it.
    it 'is idle where its page has navigated, and leaves the next page\'s alone' do
      style = '<style>@keyframes k { to { margin-left: 90px } } #c { animation: k 60s }</style><p id="p">p</p><p id="c">c</p>'
      made  = 'made = p.animate({opacity: [0, 1]}, 60000)'
      pages = {
        '/a' => "#{style}<script>#{made}; css = c.getAnimations()[0]; open('/pop')</script>",
        '/b' => "#{style}<script>#{made}</script>"
      }
      s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{pages[env['PATH_INFO']]}"]] })
      s.visit '/a'
      popup = s.windows.last
      s.within_window(popup) { s.execute_script('held = [opener.made, opener.css]') }
      s.visit '/b'
      idle  = ['idle', nil, 1, false, 'active', nil, nil]
      timed = ['auto', nil, nil, 'replace', 'replace', nil]
      steps = s.within_window(popup) {
        s.evaluate_script(<<~JS)
          (function () {
            #{reads}
            return held.map((a) => {
              const e = a.effect, before = [read(a), timed(e), e.getKeyframes().length];
              const steps = [
                () => a.play(), () => a.pause(), () => a.reverse(), () => a.finish(), () => a.updatePlaybackRate(2), () => a.persist(), () => a.commitStyles(),
                () => { a.currentTime = 5; }, () => { a.startTime = 5; }, () => e.updateTiming({duration: 5}), () => e.setKeyframes({color: ['red', 'blue']}),
                () => { e.target = e.target; }, () => new KeyframeEffect(e).getKeyframes().length, () => a.cancel()
              ].map(calling);
              return [before, steps, read(a)];
            });
          })()
        JS
      }
      expect(steps).to eq([[[idle, timed, 0], [nil] * 6 + ['InvalidStateError'] + [nil] * 5 + [0, nil], idle]] * 2)
      expect(s.evaluate_script('[made.playState, made.effect.getTiming().duration, document.getAnimations().length]')).to eq(['running', 60_000, 2])
    end

    # …and a frame's, held by its parent: what Chrome 159 and Firefox 162 both answer, and Chrome alone of the timeline,
    # inactive as the text has it, where Firefox's stands still at its last time — so of a script's animation, which runs
    # with no current time.
    %w[removed navigated].each do |gone|
      it "has no current time where its frame was #{gone}, and is canceled where style made it" do
        s = page(<<~HTML)
          <iframe id="f" srcdoc="<!DOCTYPE html><style>@keyframes k { to { margin-left: 90px } } #c { animation: k 60s } #t { transition: opacity 60s }</style><p id=p>p<p id=c>c<p id=t>t"></iframe>
        HTML
        s.within_frame('f') { s.find('#t') }
        s.execute_script(<<~JS)
          w = f.contentWindow;
          d = f.contentDocument;
          const t = d.getElementById('t');
          w.getComputedStyle(t).opacity;
          t.style.opacity = 0;
          held = [d.getElementById('p').animate({opacity: [0, 1]}, 60000), d.getElementById('c').getAnimations()[0], t.getAnimations()[0]];
          before = held.map((a) => a.playState);
        JS
        if gone == 'removed'
          s.execute_script('f.remove()')
        else
          s.execute_script('f.srcdoc = "<!DOCTYPE html><p id=n>n<script>made = n.animate({opacity: [0, 1]}, 60000)</" + "script>"')
          s.within_frame('f') { s.find('#n') }
        end
        expect(s.evaluate_script('before')).to eq(%w[running running running])
        listed = s.evaluate_script('held.map((a) => d.getAnimations().includes(a))')
        states = s.evaluate_script(<<~JS)
          (function () {
            #{reads}
            return held.map((a) => [read(a), a.effect.getTiming().duration, a.effect.getComputedTiming().progress, calling(() => a.commitStyles()), calling(() => a.reverse()), (a.play(), a.playState), (a.cancel(), a.playState)]);
          })()
        JS
        expect(listed).to eq([true, false, false])
        rest = [60_000, nil, 'InvalidStateError', 'InvalidStateError', 'running', 'idle']
        expect(states).to eq(%w[running idle idle].map {|state| [[state, nil, 1, false, 'active', nil, nil], *rest] })
        expect(s.evaluate_script('[f.contentWindow.made.playState, f.contentDocument.getAnimations().length]')).to eq(['running', 1]) if gone == 'navigated'
      end
    end

    # …whose playback rate waits for a timeline to be ready with: pending, and the old rate's till then — where
    # web-animations-1 §4.4.15.2 has it applied at once "if animation's current time is unresolved" — but at once of one that
    # was over, or that has no timeline at all: Chrome 159, Firefox 162 (of no timeline Firefox and the text; Chrome waits).
    it 'waits to change the rate of one that ran' do
      s = page('<iframe id="f" srcdoc="<!DOCTYPE html><p id=p>p"></iframe>')
      s.within_frame('f') { s.find('#p') }
      got = s.evaluate_async_script(<<~JS)
        (async (done) => {
          const p = f.contentDocument.getElementById('p'), [running, over, none] = [1, 2, 3].map(() => p.animate({opacity: [0, 1]}, 60000));
          await Promise.all([running.ready, over.ready, none.ready]);
          over.finish();
          none.timeline = null;
          f.remove();
          done([running, over, none].map((a) => (a.updatePlaybackRate(2), [a.playState, a.pending, a.playbackRate])));
        })(arguments[0])
      JS
      expect(got).to eq([['running', true, 1], ['finished', false, 2], ['running', false, 2]])
    end

    # …one of a playback rate of 0 listed while it is active, as before, and one of an element taken out before the frame was
    # over as it was: Chrome 159, Firefox 162.
    it 'is listed by the phase it stands still in, and is over where its element was taken out first' do
      s = page('<iframe id="f" srcdoc="<!DOCTYPE html><style>@keyframes k { to { margin-left: 90px } } #c { animation: k 60s }</style><p id=p>p<p id=c>c"></iframe>')
      s.within_frame('f') { s.find('#c') }
      got = s.evaluate_script(<<~JS)
        (() => {
          const d = f.contentDocument, p = d.getElementById('p'), c = d.getElementById('c'), css = c.getAnimations()[0];
          for (const [id, options] of Object.entries({active: 60000, before: {duration: 60000, delay: 1000}, after: 50, filling: {duration: 50, fill: 'both'}})) {
            const a = p.animate({opacity: [0, 1]}, options);
            a.id = id;
            a.currentTime = 50;
            a.playbackRate = 0;
          }
          const listed = () => p.getAnimations().map((a) => a.id);
          c.remove();
          const before = [listed(), css.playState];
          f.remove();
          d.body.append(c);
          return [before, [listed(), css.playState], c.getAnimations().length];
        })()
      JS
      expect(got).to eq([[%w[active filling], 'idle'], [%w[active filling], 'idle'], 0])
    end

    # …and that of the initial about:blank of a frame, or a pop-up, whose Window is kept for its page: Chrome 159's and
    # Firefox 162's answers.
    {
      'frame'  => '<iframe id="f" src="/child"></iframe><script>w = f.contentWindow',
      'pop-up' => '<script>w = open("/child")'
    }.each do |kind, opening|
      it "leaves the animations of the page of a kept #{kind} alone" do
        child = <<~HTML
          <style>@keyframes k { to { margin-left: 90px } } #c { animation: k 1s } #i { animation: k 1s infinite }</style><p id="c">c</p><p id="i">i</p>
          <script>
            told = [];
            for (const type of ['animationstart', 'animationend', 'animationcancel']) document.addEventListener(type, (e) => told.push(type + ' ' + e.target.id));
          </script>
        HTML
        held = <<~HTML
          #{opening};
            w.kept = 1;
            events = [];
            held = [1, 2, 3].map(() => w.document.body.animate({opacity: [0, 1]}, 60000));
            held[0].finished.catch((e) => events.push(e.name));
            held[0].oncancel = () => events.push('cancel');
          </script>
        HTML
        s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{env['PATH_INFO'] == '/child' ? child : held}"]] })
        s.visit '/'
        inside = ->(&block) { kind == 'frame' ? s.within_frame('f', &block) : s.within_window(s.windows.last, &block) }
        inside.() { s.find('#i') }
        listed = 'document.getAnimations().map((a) => [a.animationName, a.effect.target.id, a.playState])'
        expect(inside.() { s.evaluate_script("[window.kept, #{listed}]") }).to eq([1, [['k', 'c', 'running'], ['k', 'i', 'running']]])
        expect(s.evaluate_script('held.map((a) => [a.playState, a.currentTime, a.pending])')).to eq([['running', 0, true]] * 3)
        expect(s.evaluate_script('(() => { try { held[0].commitStyles(); } catch (e) { return e.name; } })()')).to eq('InvalidStateError')
        s.execute_script('held.forEach((a) => a.cancel())')
        expect(inside.() { s.evaluate_script(listed) }).to eq([['k', 'c', 'running'], ['k', 'i', 'running']])
        inside.() { s.evaluate_async_script('setTimeout(arguments[0], 1500)') }
        expect(inside.() { s.evaluate_script('told') }).to eq(['animationstart c', 'animationstart i', 'animationend c'])
        expect(s.evaluate_script('[held[0].playState, events]')).to eq(['idle', ['AbortError']])
      end
    end
  end
end
