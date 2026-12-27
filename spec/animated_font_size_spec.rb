# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Keyframes in units of the element's own font, which an animation sets too (ext/csim_native/src/style.rs
# `compute_keyframes`): of the font as it is animated, as Web Animations 1 §5.3.2 says ("in order to compute a property value
# for 10em, we need to know the computed value of font-size on the target element, which in turn is determined by the effect
# value for font-size"). Every figure is Chrome 159's; Firefox 162 goes by the font the element has without its animations,
# but where one is told apart.
RSpec.describe 'keyframes of an animated font' do
  def results(body, script)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8>
      <style>
        body{margin:0;font-size:10px}
        @keyframes font{0%,100%{font-size:20px}}
        @keyframes grow{from{font-size:10px}to{font-size:30px}}
        @keyframes width{0%,100%{width:2em}}
        div{height:5px;animation:1000s linear -500s both paused}
      </style>
      #{body}
      <script>const width = id => getComputedStyle(document.getElementById(id)).width;</script>
    HTML
    session.visit '/'
    session.evaluate_script(script)
  end

  it 'resolves em, lh and var() by it' do
    got = results(<<~HTML, "[...document.querySelectorAll('div')].map(div => { const style = getComputedStyle(div); return [style.width, style.height] })")
      <style>
        @keyframes one{0%,100%{font-size:20px;width:2em}}
        @keyframes calc{0%,100%{width:calc(1em + 5px);font-size:20px}}
        @keyframes line{0%,100%{font-size:20px;line-height:3;height:1lh;width:1em}}
        @keyframes variable{0%,100%{font-size:20px;--l:2em;width:var(--l)}}
        @keyframes to{to{width:100px}}
      </style>
      <div style="animation-name:one"></div>
      <div style="animation-name:calc"></div>
      <div style="animation-name:line"></div>
      <div style="animation-name:variable"></div>
      <div style="animation-name:font,width"></div>
      <div style="animation-name:width,font"></div>
      <div style="animation-name:font,to;width:2em"></div>
    HTML
    # (…but not the element's own value a keyframe is missing, 20px: halfway to 100px in both)
    expect(got).to eq([%w[40px 5px], %w[25px 5px], %w[20px 60px], %w[40px 5px], %w[40px 5px], %w[40px 5px], %w[60px 5px]])
  end

  it 'follows it as it moves' do
    got = results('<div id=a style="animation-name:grow,width"></div>', <<~JS)
      (() => {
        const found = [width('a')], animations = document.getElementById('a').getAnimations();
        animations.forEach(animation => { animation.currentTime = 750e3 });
        found.push(width('a'));
        animations[0].cancel();
        found.push(width('a'));
        return found;
      })()
    JS
    expect(got).to eq(%w[40px 60px 20px])
  end

  # (…a parent's, which the child inherits: Firefox too, but for the `width` of the second, 80px there)
  it "follows a parent's as it moves" do
    got = results(<<~HTML, <<~JS)
      <style>@keyframes twice{0%,100%{font-size:200%;width:2em}}</style>
      <div id=p style="animation-name:grow"><div id=a style="animation-name:width"></div><div id=b style="animation-name:twice"></div></div>
    HTML
      (() => {
        const found = [width('a'), width('b')];
        document.getElementById('p').getAnimations()[0].currentTime = 750e3;
        return [...found, width('a'), width('b'), getComputedStyle(document.getElementById('b')).fontSize];
      })()
    JS
    expect(got).to eq(%w[40px 80px 60px 120px 60px])
  end

  it "resolves the root's rem by its own" do
    got = results('<style>@keyframes root{0%,100%{font-size:30px;padding-left:2rem}}html{font-size:10px;animation:root 1000s -500s both paused}</style>', 'getComputedStyle(document.documentElement).paddingLeft')
    expect(got).to eq('60px')
  end
end
