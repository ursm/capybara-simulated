# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A CSS transition as the `CSSTransition` a script holds: what its effect says of itself, and what becomes of it as its
# element's style changes once it is over. Measured in Chrome 159 and Firefox 162 (2026-12-30).
RSpec.describe 'the CSSTransition of a transition' do
  def page
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><title>transitions</title>
      <style>.t { transition: opacity 200ms } .t.on { opacity: 0 }</style>
      <p id="box"><span id="a" class="t">a</span></p>
      <script>
        const a = document.getElementById('a'), box = document.getElementById('box');
        const start = (style = '') => {
          a.style.cssText = style;
          getComputedStyle(a).opacity;
          a.classList.add('on');
          return a.getAnimations()[0];
        };
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  # css-transitions-2 §4 gives the effect the transition's timing function; its keyframes ease linearly between the two values.
  {
    ''                                               => 'ease',
    'transition-timing-function: linear'             => 'linear',
    'transition-timing-function: ease-in-out'        => 'ease-in-out',
    'transition-timing-function: steps(3)'           => 'steps(3)',
    'transition-timing-function: linear(0, 0.3, 1)'  => 'linear(0 0%, 0.3 50%, 1 100%)'
  }.each do |style, easing|
    it "has the timing function in its effect's timing, not its keyframes: #{style.empty? ? 'the default' : style}" do
      s = page
      expect(s.evaluate_script(<<~JS)).to eq([easing, 200, 'backwards', [[0, 'linear', '1'], [1, 'linear', '0']]])
        (() => {
          const { effect } = start('#{style}'), t = effect.getTiming();
          return [t.easing, t.duration, t.fill, effect.getKeyframes().map((k) => [k.offset, k.easing, k.opacity])];
        })()
      JS
    end
  end

  # …so its progress is the eased one, `updateTiming()` changes how it eases, and `setKeyframes()` doesn't.
  it 'eases by its timing' do
    s = page
    expect(s.evaluate_script(<<~JS)).to eq([0.8024, '0.197597', '0.197597', '0.5'])
      (() => {
        const t = start();
        t.pause();
        t.currentTime = 100;
        const read = () => getComputedStyle(a).opacity;
        const was = [Number(t.effect.getComputedTiming().progress.toFixed(4)), read()];
        t.effect.setKeyframes([{opacity: 1}, {opacity: 0}]);
        was.push(read());
        t.effect.updateTiming({easing: 'linear'});
        return [...was, read()];
      })()
    JS
  end

  # css-transitions-1 §3 has a transition completed as it ends, and a completed one let go as its element's style changes.
  # Chrome and Firefox both cancel it still until the styles have been updated once since the frame it ended in: in what
  # its `finished` resolves, the listeners of its events, and that frame's animation frame callbacks. After that Firefox goes
  # on so for good and Chrome lets it go, as the text does.
  describe 'over, its element changed' do
    def outcome(session, moment, change)
      session.execute_script(<<~JS)
        const t = start(), first = t.finished, log = [];
        const act = () => { #{change}; };
        t.addEventListener('cancel', () => log.push('cancel'));
        a.addEventListener('transitioncancel', () => log.push('transitioncancel'));
        a.addEventListener('transitionend', () => setTimeout(() => { window.told = [log.join(), t.playState, t.finished === first]; }, 400), {once: true});
        #{moment};
      JS
      session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(window.told), 1200)')
    end

    changes = {
      'removed'             => 'a.remove()',
      'hidden'              => "a.style.display = 'none'",
      'in a box hidden'     => "box.style.display = 'none'",
      'given no transition' => "a.style.transition = 'none'",
      'changed back'        => "a.classList.remove('on')"
    }
    {
      'its `finished` reaction'                   => 't.finished.then(act)',
      'its `finish` listener'                     => "t.addEventListener('finish', act)",
      'a `transitionend` listener'                => "a.addEventListener('transitionend', act, {once: true})",
      'an animation frame callback of that frame' => "a.addEventListener('transitionend', () => requestAnimationFrame(act), {once: true})"
    }.each do |where, moment|
      changes.each do |how, change|
        it "is canceled in #{where}: #{how}" do
          expect(outcome(page, moment, change)).to eq(['cancel', 'idle', false])
        end
      end
    end

    # …of a page with a frame, which asks its viewport of the page's layout as the update comes to its animations.
    it 'is canceled in an animation frame callback of that frame, beside a frame' do
      session = page
      session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {srcdoc: '<p>framed'}))")
      session.within_frame(0) { session.find('p') }
      expect(outcome(session, "a.addEventListener('transitionend', () => requestAnimationFrame(act), {once: true})", 'a.remove()')).to eq(['cancel', 'idle', false])
    end

    # …ahead of the events of the one that takes its place.
    {
      'its `finished` reaction'                   => 't.finished.then(act)',
      'a `transitionend` listener'                => "a.addEventListener('transitionend', act, {once: true})",
      'an animation frame callback of that frame' => "a.addEventListener('transitionend', () => requestAnimationFrame(act), {once: true})"
    }.each do |where, moment|
      it "is canceled before the next one runs, changed back in #{where}" do
        session = page
        session.execute_script(<<~JS)
          const t = start(), act = () => { a.classList.remove('on'); };
          window.log = [];
          t.addEventListener('cancel', () => log.push('cancel'));
          for (const type of ['transitionrun', 'transitionstart', 'transitionend']) a.addEventListener(type, () => log.push(type));
          #{moment};
        JS
        log = session.evaluate_async_script('const done = arguments[0]; setTimeout(() => done(log), 1200)')
        expect(log.drop_while {|type| type != 'transitionend' }).to eq(%w[transitionend cancel transitionrun transitionstart transitionend])
      end
    end

    # …one turned back on its way, its successor over so soon that the engine has let it go as the events are sent.
    it 'is canceled before the shorter one back runs' do
      session = page
      log = session.evaluate_async_script(<<~JS)
        const done = arguments[0], log = [];
        start('transition: opacity 100ms linear').addEventListener('cancel', () => log.push('cancel'));
        for (const type of ['transitionrun', 'transitionstart', 'transitioncancel', 'transitionend']) a.addEventListener(type, () => log.push(type));
        setTimeout(() => requestAnimationFrame(() => a.classList.remove('on')), 50);
        setTimeout(() => done(log), 600);
      JS
      expect(log).to eq(%w[transitionrun transitionstart cancel transitioncancel transitionrun transitionstart transitionend])
    end

    {
      'the next frame'                                => 'requestAnimationFrame(() => requestAnimationFrame(act))',
      'a timer'                                       => 'setTimeout(act, 100)',
      'the listener itself, the styles updated there' => 'document.body.offsetWidth; act()'
    }.each do |where, moment|
      it "is let go in #{where}, finished" do
        expect(outcome(page, "a.addEventListener('transitionend', () => { #{moment}; }, {once: true})", 'a.remove()')).to eq(['', 'finished', true])
      end
    end
  end

  # A timing function past 0 or 1 takes a value out of its property's range, which nothing shows: retargeted there, a transition
  # starts from the value shown — and there is none to where that is already.
  {
    ['opacity', '.2', '.9', 'cubic-bezier(.5, 3, .5, 1)']                => {'.5' => %w[1 0.5], '1' => nil},
    ['width', '20px', '100px', 'cubic-bezier(.5, -2, .5, 1)']            => {'50px' => %w[0px 50px], '0px' => nil},
    ['border-left-width', '20px', '100px', 'cubic-bezier(.5, 3, .5, 1)'] => {'50px' => %w[134px 50px]}
  }.each do |(property, from, to, easing), outcomes|
    outcomes.each do |next_value, values|
      it "starts #{values ? "from #{values[0]}" : 'nowhere'} as an overshooting `#{property}` is changed to #{next_value}" do
        got = page.evaluate_script(<<~JS)
          (() => {
            const running = () => a.getAnimations().find((t) => t.transitionProperty === '#{property}');
            const change = (value) => { a.style.setProperty('#{property}', value); return running(); };
            a.style.cssText = 'display: block; border: 1px solid; transition: none';
            change('#{from}');
            a.style.transition = '#{property} 1s #{easing}';
            const transition = change('#{to}');
            transition.pause();
            transition.currentTime = 300;
            const next = change('#{next_value}');
            return next ? next.effect.getKeyframes().map((frame) => frame[#{property.gsub(/-(.)/) { $1.upcase }.inspect}]) : null;
          })()
        JS
        expect(got).to eq(values)
      end
    end
  end

  # One a script took the effect from is over: reversed, it runs all the way back, and it has its `transitionend`, of no time run
  # (css-transitions-2 §6.1; Firefox 162, and Chrome 159 but for the time) — with a current time before its start too, where
  # the text has it in the before phase.
  describe 'with its effect taken away' do
    it 'takes the whole duration back' do
      got = page.evaluate_script(<<~JS)
        (() => {
          const transition = start('transition: opacity 1s linear');
          transition.pause();
          transition.currentTime = 300;
          transition.effect = null;
          a.classList.remove('on');
          const [back] = a.getAnimations();
          return [back.effect.getTiming().duration, back.effect.getKeyframes().map((frame) => frame.opacity)];
        })()
      JS
      expect(got).to eq([1000, %w[0 1]])
    end

    [300, -50].each do |time|
      it "ends in the next rendering update, at #{time}ms" do
        got = page.evaluate_async_script(<<~JS)
          const done = arguments[0], log = [], transition = start('transition: opacity 1s linear');
          for (const type of ['transitionend', 'transitioncancel']) a.addEventListener(type, (event) => log.push(type, event.elapsedTime));
          transition.pause();
          setTimeout(() => { transition.effect = null; transition.currentTime = #{time}; }, 50);
          setTimeout(() => done(log), 200);
        JS
        expect(got).to eq(['transitionend', 0])
      end
    end
  end
end
