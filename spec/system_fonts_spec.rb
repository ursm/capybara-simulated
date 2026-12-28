require 'capybara/simulated'
require_relative 'support/session_teardown'

# The system fonts of the `font` shorthand (CSS Fonts 4 §2.7): one keyword that sets every longhand, none of which can say what it is
# set to. Chrome 159's and Firefox 162's alike (2026-12-28), but for the font itself, a machine's own: with no desktop to ask,
# Chrome's is `16px Arial`, as the driver's always is, Firefox's `16px sans-serif`.
RSpec.describe 'system fonts' do
  before do
    @session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><style id="sheet"></style><div id="t"></div><canvas id="c"></canvas>']] })
    @session.visit '/'
  end

  def run(js) = @session.evaluate_script("(() => { t.style.cssText = ''; #{js} })()")

  it 'sets the font by one keyword' do
    %w[caption icon menu message-box small-caption status-bar].each do |keyword|
      expect(run(<<~JS)).to eq(["font: #{keyword};", keyword, ['', '', '', ''], '16px Arial', '400', 'normal']), keyword
        t.style.cssText = 'font: 700 30px/2 serif';
        t.style.font = '#{keyword.upcase}';
        const {font, fontWeight, lineHeight} = getComputedStyle(t);
        return [t.style.cssText, t.style.font, ['fontSize', 'fontFamily', 'fontWeight', 'fontStyle'].map(name => t.style[name]), font, fontWeight, lineHeight];
      JS
    end
  end

  it 'takes nothing beside the keyword, and the keyword nowhere else' do
    expect(run(<<~JS)).to eq([true, false, false, false])
      return ['font: caption', 'font: caption 12px', 'font: bold caption', 'font-size: caption'].map(text => CSS.supports(text));
    JS
    expect(run("t.style.font = '12px caption'; return getComputedStyle(t).fontFamily")).to eq('caption')
  end

  it 'keeps what is set over it, and is none in its serialization' do
    expect(run(<<~JS)).to eq(['', '30px Arial', ''])
      t.style.font = 'caption';
      t.style.fontSize = '30px';
      return [t.style.font, getComputedStyle(t).font, t.style.fontFamily];
    JS
  end

  # (Chrome's text; Firefox has `font: menu` for it all the same, which loses what is not of a system font, though it draws it)
  it 'keeps a longhand it only resets' do
    expect(run(<<~JS)).to eq(['small-caps', 'small-caps', 'none', ''])
      t.style.cssText = 'font: menu; font-variant-caps: small-caps';
      const copy = t.cloneNode();
      copy.id = '';
      t.after(copy);
      const caps = [t, copy].map(element => getComputedStyle(element).fontVariantCaps);
      copy.remove();
      t.style.cssText = 'font: menu; font-kerning: none';
      return [...caps, getComputedStyle(t).fontKerning, t.style.font];
    JS
  end

  it 'is a rule\'s, a keyframe\'s, a variable\'s and the Typed OM\'s' do
    expect(run(<<~JS)).to eq(['p { font: icon !important; }', 'caption', 28, '16px Arial', 'menu'])
      sheet.textContent = 'p { font: ICON !important }';
      const animation = t.animate({font: ['caption', '40px serif']}, {duration: 1000});
      animation.pause();
      animation.currentTime = 500;
      const size = parseFloat(getComputedStyle(t).fontSize), keyframe = animation.effect.getKeyframes()[0].font;
      animation.cancel();
      t.style.cssText = '--f: caption; font: var(--f)';
      const substituted = getComputedStyle(t).font;
      t.style.font = 'menu';
      return [sheet.sheet.cssRules[0].cssText, keyframe, size, substituted, String(t.attributeStyleMap.get('font'))];
    JS
  end

  it 'is of its own size whatever it is in, zoomed with it' do
    expect(run(<<~JS)).to eq(['16px', 18, 37])
      t.style.cssText = 'font-size: 40px';
      t.innerHTML = '<p style="font: menu; margin: 0">a</p>';
      const p = t.firstChild, size = getComputedStyle(p).fontSize, height = Math.ceil(p.getBoundingClientRect().height);
      t.style.zoom = 2;
      return [size, height, Math.ceil(p.getBoundingClientRect().height)];
    JS
  end

  # (Chrome's; Firefox gives a canvas's keyword back, and has it a SyntaxError in the other, which the text says of a CSS-wide keyword alone)
  it 'is a canvas\'s and the font loading API\'s' do
    expect(run(<<~JS)).to eq(['16px Arial', true])
      const context = c.getContext('2d');
      context.font = 'Status-Bar';
      return [context.font, document.fonts.check('caption')];
    JS
  end
end
