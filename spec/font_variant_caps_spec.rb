# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# `font-variant-caps` (CSS Fonts 4 §6.6) as text is measured and painted: a face's own capitals where its feature list
# has them (`smcp`, `c2sc`, … each one glyph for one, a single substitution), and where it has not, petite capitals as
# small ones and small ones SYNTHESIZED — a letter set as its capital at 0.7 of the size — a `unicase` as small capitals
# of the capitals, titling capitals as the plain glyphs. Ahem has no features and its every glyph is 1em, so what it
# synthesizes is counted in ems.
RSpec.describe 'font-variant-caps' do
  AHEM_FACE = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))

  let(:session) {
    simulated_session(->(env) {
      case env['PATH_INFO']
      when '/ahem.ttf' then [200, {'content-type' => 'font/ttf'}, [AHEM_FACE]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><style>@font-face { font-family: A; src: url(/ahem.ttf); }</style><body>']]
      end
    })
  }

  def widths(text, *styles)
    session.visit '/'
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const spans = #{styles.to_json}.map((css) => {
        const span = document.createElement('span');
        span.style.cssText = `white-space: pre; ${css}`;
        span.textContent = #{text.to_json};
        document.body.append(span, document.createElement('br'));
        return span;
      });
      document.fonts.ready.then(() => done(spans.map((span) => span.getBoundingClientRect().width)));
    JS
  end

  it 'synthesizes the capitals a face has no glyphs for, at 0.7 of the size, never a caseless character' do
    caps = %w[normal small-caps all-small-caps petite-caps all-petite-caps unicase titling-caps]
    got = widths('aB 1é', *caps.map {|c| "font: 20px A; font-variant-caps: #{c}" }, 'font: small-caps 20px A')
    # Chrome: 100 88 70 88 70 82 100 88 — it scales the space and the digit under `all-small-caps` and `unicase` too,
    # where §6.6 says a user agent "must not attempt to simulate alternates for codepoints which are considered caseless".
    # Firefox scales none of them, but by 0.8 (92 88 92 88 for the first four, a `unicase` it does not synthesize: 100).
    expect(caps.zip(got).to_h.merge('font' => got.last)).to eq(
      'normal'          => 100,
      'small-caps'      => 88,
      'all-small-caps'  => 82,
      'petite-caps'     => 88,
      'all-petite-caps' => 82,
      'unicase'         => 94,
      'titling-caps'    => 100,
      'font'            => 88
    )
  end

  it "sets a face's own small capitals where it has them, one glyph for each letter" do
    skip 'needs Noto Sans' unless `fc-list ':family=Noto Sans:style=Regular' file 2>/dev/null`.include?('NotoSans-Regular')

    # (Chrome and Firefox: 135.92 plain, 135.38 small, 118.97 all small, and 119.53 for the `unicase`
    # its lowercased capitals take the `smcp` of)
    got = widths('PMnhB', *%w[normal small-caps all-small-caps unicase].map {|c| %(font: 40px "Noto Sans"; font-variant-caps: #{c}) })
    expect(got.map {|w| w.round(1) }).to eq([135.9, 135.4, 119.0, 119.5])
  end
end
