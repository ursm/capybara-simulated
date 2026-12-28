# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `supports()` condition — `@supports` and an `@import`'s — evaluated as a browser does: a FUNCTION (`selector(…)`)
# is one test, its parentheses and all (split at its `(`, `selector()` was never asked and `@supports selector(:has(a))`
# applied nothing), and a condition the end of the text leaves unclosed is closed there. Chrome applies every rule
# below.
RSpec.describe 'supports() conditions' do
  def colors(css, sheets = {})
    app = lambda {|env|
      body = sheets[env['PATH_INFO']]
      next [200, {'content-type' => 'text/css'}, [body]] if body
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><style>#{css}</style><p id=\"a\">a</p><p id=\"b\">b</p>"]]
    }
    s = simulated_session(app)
    s.visit '/'
    s.evaluate_script("['a', 'b'].map((id) => getComputedStyle(document.getElementById(id)).color)")
  end

  it 'asks selector() of an @supports block and of an @import' do
    got = colors('@import url(/i.css) supports(selector(:has(a))); @supports selector(:has(a)) { #a { color: rgb(0, 128, 0) } }',
                 '/i.css' => '#b { color: rgb(0, 128, 0) }')
    expect(got).to eq(['rgb(0, 128, 0)', 'rgb(0, 128, 0)'])
  end

  it 'closes an @import supports() the end of the sheet leaves open' do
    expect(colors('@import url(/i.css) supports(display: grid', '/i.css' => '#a { color: rgb(0, 128, 0) }').first).to eq('rgb(0, 128, 0)')
  end

  # css-conditional-5 §2.1.2: Chrome 159 and Firefox 162 (2026-12-28) both answer as below.
  it 'asks at-rule()' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p id="a">a</p>']] })
    s.visit '/'
    supported = ->(conditions) { conditions.select {|condition| s.evaluate_script("CSS.supports(#{condition.to_json})") } }
    known     = %w[
      media supports container layer keyframes -webkit-keyframes font-face import namespace page property counter-style starting-style scope
      view-transition position-try font-feature-values swash font-palette-values
    ].map {|name| "at-rule(@#{name})" }
    odd       = ['at-rule( @media )', 'at-rule(/**/@media/**/)', 'at-rule(@MEDIA)', 'not at-rule(@charset)', 'at-rule(@media) and (display: grid)']
    unknown   = [
      'at-rule(@charset)', 'at-rule(@color-profile)', 'at-rule(@nothing)', 'at-rule(media)', 'at-rule()', 'at-rule(@media;)',
      'at-rule(@media screen)', 'at-rule(@media {})', 'at-rule("@media")', 'at-rule(@media, @supports)', 'not at-rule(@media)'
    ]
    expect(supported.call(known + odd)).to eq(known + odd)
    expect(supported.call(unknown)).to eq([])

    expect(colors('@supports at-rule(@layer) { #a { color: rgb(0, 128, 0) } } @supports at-rule(@nothing) { #b { color: rgb(0, 128, 0) } }')).to eq(['rgb(0, 128, 0)', 'rgb(0, 0, 0)'])
  end

  # css-fonts-4 §11.1: both have these six (2026-12-28); Chrome color-sbix and color-cbdt too, Firefox color-svg and features-graphite.
  it 'asks font-tech()' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p id="a">a</p>']] })
    s.visit '/'
    known = %w[features-opentype features-aat color-colrv0 color-colrv1 variations palettes]
    techs = known + %w[incremental nothing] + ['', 'variations, palettes', '"variations"']
    expect(techs.select {|tech| s.evaluate_script("CSS.supports(#{"font-tech(#{tech})".to_json})") }).to eq(known)
  end

  it 'asks font-format()' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p id="a">a</p>']] })
    s.visit '/'
    formats = %w[woff woff2 opentype truetype embedded-opentype svg nothing]
    expect(formats.select {|format| s.evaluate_script("CSS.supports('font-format(#{format})')") }).to eq(%w[woff woff2 opentype truetype])
  end
end
