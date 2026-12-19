# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A canvas's text drawing state as the style engine reads it (cssom_decl.rs `canvas_font`, `canvas_spacing`): `font`
# computed at assignment, and `letterSpacing` / `wordSpacing` parsed as a CSS <length> and read back serialized (HTML
# §4.12.5.1.11, "the serialized form of the current letter spacing") — `1.50PX` reads `1.5px`, as Chrome has it. Two
# answers are the spec's over Chrome's: a unitless `0` and a `calc()` ARE <length>s (CSS Values 4 §6.2, §10), which
# Chrome ignores.
RSpec.describe 'canvas text state' do
  let(:app) { ->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>x</body>']] } }

  def run(js)
    s = simulated_session(app)
    s.visit '/'
    s.evaluate_script("(function () { var x = new OffscreenCanvas(10, 10).getContext('2d'); #{js} })()")
  end

  it 'reads a spacing back serialized, and ignores what is no length' do
    got = run(<<~JS)
      return ['1.50PX', '0', 'calc(1px + 2px)', '1E1px', '-2em', '10%', 'normal', 'calc(1em + 1px)'].map(function (v) {
        x.letterSpacing = '7px'; x.letterSpacing = v; return x.letterSpacing;
      });
    JS
    expect(got).to eq(%w[1.5px 0px calc(3px) 10px -2em 7px 7px 7px])               # (…a font-relative calc() refused)
  end

  it 'resolves a font-relative spacing against the current font' do
    got = run(<<~JS)
      x.font = '20px monospace';
      var w = x.measureText('abcd').width;
      x.letterSpacing = '0.5em';
      return x.measureText('abcd').width - w;
    JS
    expect(got).to eq(40)                                                       # 10px after each of 4 characters
  end

  it 'computes the font at assignment' do
    got = run(<<~JS)
      var out = [];
      ['600 12px "My Font", serif', 'italic small-caps bold 2em/3 a', 'caption', '12px inherit'].forEach(function (v) { x.font = v; out.push(x.font); });
      return out;
    JS
    expect(got).to eq(['600 12px "My Font", serif', 'italic small-caps bold 20px a', '16px sans-serif', '16px sans-serif'])
  end

  # A font size in a font-relative unit resolves against the canvas element's font — `ex`, `ch`, `cap`, `ic` by the
  # metrics of its face, a `normal` line height by its ascent, descent and gap — and the root element's for the `r…`
  # units, `larger` / `smaller` 1.2 of it. Each figure is Chrome 158's (Arial and Liberation Serif resolving to the
  # Liberation faces).
  it 'resolves a font-relative size against the canvas element and its root' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><html style="font: 20px 'Liberation Serif'">
      <div style="font: 30px Arial"><canvas id="c"></canvas></div>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const c = document.getElementById('c').getContext('2d');
        return ['2ex', '2ch', '2cap', '2ic', '1lh', '2rex', '2rch', '2rcap', '2ric', '2rlh', 'larger', 'smaller'].map((size) => {
          c.font = '10px serif';
          c.font = size + ' serif';
          return c.font.split(' ')[0];
        });
      })()
    JS
    expect(got).to eq(
      %w[
        31.699219px
        33.369141px
        41.279297px
        60px
        34px
        18.359375px
        20px
        26.191406px
        40px
        46px
        36px
        25px
      ]
    )
  end

  # …and, with no element to read — an OffscreenCanvas — every one of them against the default font, 10px sans-serif
  # (HTML §4.12.5.1.4), the root's units too. (Chrome gives most of them 0px there, Firefox refuses them all.)
  it 'resolves a font-relative size of an OffscreenCanvas against the default font' do
    got = run(<<~JS)
      return ['2em', '2rem', '150%', 'larger'].map(function (size) { x.font = '7px serif'; x.font = size + ' serif'; return x.font.split(' ')[0]; });
    JS
    expect(got).to eq(%w[20px 20px 15px 12px])
  end
end
