# frozen_string_literal: true

# The style engine's rule tree keeps the node of a rule no element matches any more, for the next to match it, until it is
# told to let go of them: every frame of an animation makes a node of its own for each element, with the block of the
# values animated, and a page left to run grew by some 90 KB a frame of 200 elements, all of it kept over a navigation.
# How many nodes there are is what `__dom.ruleNodeCount()` says; an engine lets go of the unused ones by the 300.

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

RSpec.describe 'The rule tree', engine_global: true do
  let(:elements) { 20 }
  let(:frames)   { 100 }

  let(:session) {
    pages = {'/' => page, '/next' => '<!doctype html><p>next</p>'}

    simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]] })
  }

  def nodes = session.evaluate_script('__dom.ruleNodeCount()')

  def run_frames
    frames.times do
      session.driver.browser.advance_virtual_clock_ms(16)
    end
  end

  def moved(css: '', script: '') = "<!doctype html><style>#{css}</style>#{'<div class="moved">x</div>' * elements}<script>#{script}</script>"

  # (…some 2,000 of them where none is let go of: one for each element of each frame)
  shared_examples 'a tree that stays small' do
    it 'lets go of the nodes of the frames gone by' do
      session.visit '/'
      expect(nodes).to be_between(1, 500)

      run_frames
      expect(session.evaluate_script('getComputedStyle(document.querySelector(".moved")).opacity').to_f).to be_between(0, 1).exclusive
      expect(nodes).to be < 500
    end
  end

  context 'under CSS animations' do
    let(:page) { moved(css: '@keyframes fade { to { opacity: 0 } } .moved { animation: fade 10s linear infinite }') }

    it_behaves_like 'a tree that stays small'
  end

  context 'under script animations' do
    let(:page) { moved(script: 'for (const el of document.querySelectorAll(".moved")) el.animate({opacity: [1, 0]}, 10000)') }

    it_behaves_like 'a tree that stays small'
  end

  context 'under a script that writes the style attribute each frame' do
    let(:page) {
      moved(script: <<~JS)
        let n = 0;
        requestAnimationFrame(function step() {
          n++;
          document.querySelectorAll('.moved').forEach((el, i) => { el.style.opacity = 1 / (n * 100 + i + 2) });
          requestAnimationFrame(step);
        });
      JS
    }

    it_behaves_like 'a tree that stays small'
  end

  context 'on the page after one of many rules' do
    let(:page) { "<!doctype html><style>#{Array.new(1000) {|i| "#r#{i} { order: 1 }" }.join}</style>#{Array.new(1000) {|i| "<i id=r#{i}></i>" }.join}" }

    it 'lets go of the nodes of the last page' do
      session.visit '/'
      expect(nodes).to be > 1000

      session.visit '/next'
      expect(nodes).to be < 500
    end
  end
end
