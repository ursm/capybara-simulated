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
end
