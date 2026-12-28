# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `font-size-adjust` (CSS Fonts 5 §3.5): a face is drawn at the size that brings a figure of it — the height of its `x` or its
# capitals, the width of its `0` or its `水` — to a share of the `font-size`. The fonts are spec/fixtures/fonts/'s, whose figures
# are in make_variable.py and make_unmeasured.py; the figures here are Chrome's (159) and Firefox's (162) of the same page, and
# both engines' but where it is said.
RSpec.describe 'font-size-adjust' do
  ADJUSTED_FONT_FILES = {
    '/all.ttf'        => 'variable.ttf',
    '/unmeasured.ttf' => 'unmeasured.ttf'
  }.transform_values {|name| File.binread(File.expand_path("fixtures/fonts/#{name}", __dir__)) }.freeze

  ADJUSTED_FONT_FACES = <<~CSS
    @font-face { font-family: All; src: url(/all.ttf); font-weight: 100 900; }
    @font-face { font-family: Half; src: url(/all.ttf); size-adjust: 50%; }
    @font-face { font-family: Digits; src: url(/all.ttf); unicode-range: U+30-39; }
    @font-face { font-family: Unmeasured; src: url(/unmeasured.ttf); }
    body { margin: 0; font: 100px/normal All; }
    span { white-space: pre; }
    i { display: inline-block; height: 1px; }
  CSS

  let(:session) {
    html = "<!doctype html><meta charset=utf-8><style>#{ADJUSTED_FONT_FACES}</style><body>"
    simulated_session(->(env) {
      font = ADJUSTED_FONT_FILES[env['PATH_INFO']]
      font ? [200, {'content-type' => 'font/ttf'}, [font]] : [200, {'content-type' => 'text/html'}, [html]]
    }).tap {|session|
      session.visit '/'
      session.evaluate_async_script('Promise.all([...document.fonts].map(f => f.load())).then(() => arguments[0]())')
    }
  }

  # The width of an `X` — or of `text` — and the height of its box in each of `styles`.
  def sizes(styles, text: 'X')
    session.evaluate_script(<<~JS).zip(styles).to_h {|size, style| [style, size] }
      (styles => styles.map(style => {
        const span = document.createElement('span');
        span.style.cssText = style;
        span.textContent = #{text.to_json};
        document.body.append(span);
        const {width, height} = span.getBoundingClientRect();
        span.remove();
        return [width, height].map(v => Math.round(v * 10) / 10);
      }))(#{JSON.generate(styles)})
    JS
  end

  it 'draws a face at the size that brings the figure it names to that share of the font size' do
    expected = {
      ''                                                           => [50, 100],
      'font-size-adjust: none'                                     => [50, 100],
      'font-size-adjust: 1'                                        => [100, 200],
      'font-size-adjust: 0.25'                                     => [25, 50],
      'font-size-adjust: 0'                                        => [0, 0],
      'font-size-adjust: cap-height 1.4'                           => [100, 200],
      'font-size-adjust: ch-width 0.8'                             => [100, 200],
      # (…of a font with no `水`, whose figure is 1em as `ic` is; the text has it left as it is)
      'font-size-adjust: ic-width 2'                               => [100, 200],
      'font-size-adjust: ic-height 2'                              => [100, 200],
      # (…the figure that of the instance the style asks for)
      'font-size-adjust: ch-width 0.8; font-weight: 900'           => [44.4, 116],
      # (…of the drawn glyphs, in a font that does not say)
      'font-family: Unmeasured; font-size-adjust: 1'               => [125, 250],
      'font-family: Unmeasured; font-size-adjust: ch-width 1'      => [125, 250],
      'font-family: Unmeasured; font-size-adjust: ic-width 1.6'    => [100, 200],
      # (…over a rule's `size-adjust`)
      'font-family: Half; font-size-adjust: 1'                     => [100, 200],
      'font-size-adjust: 1; letter-spacing: .1em'                  => [110, 200]
    }

    expect(sizes(expected.keys)).to eq(expected)
  end

  it 'takes from-font for the figure of the first font' do
    expect(sizes([
      'font-size-adjust: from-font',
      'font-size-adjust: cap-height from-font',
      'font-family: Digits, Liberation Sans; font-size-adjust: from-font'
    ])).to eq({
      'font-size-adjust: from-font'                                       => [50, 100],
      'font-size-adjust: cap-height from-font'                            => [50, 100],
      'font-family: Digits, Liberation Sans; font-size-adjust: from-font' => [66.7, 112]
    })
    # (…and brings the other faces to it: a digit is 40 wide of a font whose `x` is 0.5 high)
    expect(sizes(['font-family: Digits, Liberation Sans; font-size-adjust: from-font'], text: '0').values).to eq([[42.3, 112]])
  end

  # (Chrome's: Firefox's is of the font as an inherited font-size-adjust has it, and as what is declared before it does)
  it 'takes from-font for the figure the font has with no adjustment, whatever it inherits, and in the style it is in' do
    adjusted = session.evaluate_script(<<~JS)
      (() => {
        document.body.innerHTML = '<div style="font-size-adjust: 1"><b></b></div>';
        const child = document.querySelector('b');
        return ['', 'font-weight: 900', 'font-variation-settings: "wght" 900', 'font-family: Unmeasured'].map(style => {
          child.style.cssText = `font-size-adjust: from-font; font-weight: 400; ${style}`;
          return Math.round(getComputedStyle(child).fontSizeAdjust * 100) / 100;
        });
      })()
    JS

    expect(adjusted).to eq([0.5, 0.6, 0.6, 0.4])
  end

  it 'is reset by the font shorthand, and by the font of a control' do
    session.evaluate_script("document.body.innerHTML = '<div style=\"font-size-adjust: 1\"><b style=\"font: 10px All\"></b><button></button><input></div>'")

    expect(session.evaluate_script("[...document.querySelectorAll('div > *')].map(e => getComputedStyle(e).fontSizeAdjust)")).to eq(%w[none none none])
    expect(session.evaluate_script(<<~JS)).to eq(['none', ''])
      (() => {
        const {style} = document.createElement('b');
        style.cssText = 'font-size-adjust: 1; font: 10px All';
        const reset = style.fontSizeAdjust;
        style.fontSizeAdjust = '1';
        return [reset, style.font];
      })()
    JS
  end

  # (Firefox leaves the optical size at the `font-size`: 4)
  it 'sets the optical size of the size drawn' do
    expect(sizes(['font-size: 20px', 'font-size: 20px; font-size-adjust: 1', 'font-size: 20px; font-size-adjust: 1; font-optical-sizing: none'], text: 'O').values.map(&:first)).to eq([2, 8, 4])
  end

  it 'counts in the units of the font, and in the line, but not in em' do
    units = session.evaluate_script(<<~JS)
      (() => {
        document.body.innerHTML = '<div><span style="font-size-adjust: 1">X</span></div>';
        const span = document.querySelector('span');
        const of   = unit => {
          const box = document.createElement('i');
          box.style.width = `1${unit}`;
          span.append(box);
          const {width} = box.getBoundingClientRect();
          box.remove();
          return Math.round(width);
        };
        return [...['ex', 'ch', 'cap', 'em'].map(of), document.querySelector('div').getBoundingClientRect().height];
      })()
    JS

    expect(units).to eq([100, 80, 140, 100, 200])
  end
end
