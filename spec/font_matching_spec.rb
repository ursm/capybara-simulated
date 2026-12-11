# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# Font matching (CSS Fonts 4 §5.2): of a family's faces, the nearest `font-stretch` is taken FIRST — at or below 100%
# the nearest narrower one, else the nearest wider — and the style and weight only among the faces of that width; the
# document's `@font-face`s by their stretch ranges and the system's by the widths fontconfig lists for the family.
# Each figure is held against a face's own, so the spec reads no font's advances but Ahem's, whose every glyph is 1em.
RSpec.describe 'font matching' do
  AHEM_TTF = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))
  LATO_TTF = File.binread(File.expand_path('wpt/fonts/Lato-Medium.ttf', __dir__))

  let(:session) {
    simulated_session(->(env) {
      case env['PATH_INFO']
      when '/ahem.ttf' then [200, {'content-type' => 'font/ttf'}, [AHEM_TTF]]
      when '/lato.ttf' then [200, {'content-type' => 'font/ttf'}, [LATO_TTF]]
      else [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><meta charset=utf-8>
        <style>
          @font-face { font-family: Narrow; src: url(/ahem.ttf); font-stretch: 60% 80%; }
          @font-face { font-family: Narrow; src: url(/lato.ttf); font-stretch: 100%; }
          @font-face { font-family: Wide; src: url(/lato.ttf); font-stretch: 75%; }
          @font-face { font-family: Wide; src: url(/ahem.ttf); font-stretch: 125%; }
        </style><body>
      HTML
      end
    })
  }

  def widths(*styles)
    session.visit '/'
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const spans = #{styles.to_json}.map((css) => {
        const span = document.createElement('span');
        span.style.cssText = `font-size: 20px; white-space: nowrap; ${css}`;
        span.textContent = 'pmnhb';
        document.body.append(span, document.createElement('br'));
        return span;
      });
      document.fonts.ready.then(() => done(spans.map((span) => span.getBoundingClientRect().width)));
    JS
  end

  it 'takes the @font-face whose stretch range is nearest, narrower first at or below 100% and wider above it' do
    # (Chrome and Firefox agree: Ahem's 100 wherever its face is the nearest, Lato's own advances elsewhere)
    ahem = widths(
      'font-family: Narrow; font-stretch: condensed',
      'font-family: Narrow; font-stretch: 50%',
      'font-family: Narrow; font-stretch: 95%',
      'font-family: Wide; font-stretch: expanded',
      'font-family: Wide; font-stretch: 110%'
    )
    expect(ahem).to all(eq(100))
    canvas, *others = widths(
      'font-family: Narrow',
      'font-family: Narrow; font-stretch: expanded',
      'font-family: Wide',
      'font-family: Wide; font-stretch: 90%'
    )
    expect(canvas).not_to eq(100)
    expect(others).to all(eq(canvas))
  end

  it "takes the system face of the nearest width the family has, its weight and slant matched among that width's" do
    faces = `fc-list ':family=Noto Serif:weight=80:slant=0' width 2>/dev/null`.scan(/width=(\d+)/).flatten.map(&:to_i)
    skip 'needs Noto Serif in its condensed widths' unless ([63, 75, 87, 100] - faces).empty?

    # (Firefox; Chrome hands the width to fontconfig and sets every condensed stretch in the semi-condensed face —
    # 64.03 for all three of the first row at 20px, where Firefox gives 59.44 / 64.03 / 55.30)
    condensed, semi, extra, ultra = widths(
      'font-family: "Noto Serif"; font-stretch: condensed',
      'font-family: "Noto Serif"; font-stretch: semi-condensed',
      'font-family: "Noto Serif"; font-stretch: extra-condensed',
      'font-family: "Noto Serif"; font-stretch: ultra-condensed'
    )
    expect([condensed, semi, extra, ultra].map {|w| w.round(2) }).to eq([59.42, 64.02, 55.3, 55.3])
    normal, expanded = widths('font-family: "Noto Serif"', 'font-family: "Noto Serif"; font-stretch: expanded')
    expect(expanded).to eq(normal)
  end
end
