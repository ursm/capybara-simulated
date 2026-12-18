# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# Font matching (CSS Fonts 4 §5.2): of a family's faces, the nearest `font-stretch` is taken FIRST — at or below 100%
# the nearest narrower one, else the nearest wider — then the nearest slant, and the weight only among the faces of that
# width and slant, each as the step orders them; the document's `@font-face`s by their descriptors' ranges and the
# system's by the widths, slants and weights fontconfig lists for the family. A face is downloaded where text is set in
# it, and no other. Each figure is held against a face's own, so the spec reads no font's advances but Ahem's, whose
# every glyph is 1em.
RSpec.describe 'font matching' do
  FONT_MATCHING_FILES = {
    '/ahem.ttf'   => File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__)),
    '/lato.ttf'   => File.binread(File.expand_path('wpt/fonts/Lato-Medium.ttf', __dir__)),
    '/lato-b.ttf' => File.binread(File.expand_path('wpt/fonts/Lato-Bold.ttf', __dir__))
  }.freeze
  FONT_MATCHING_FACES = <<~CSS
    @font-face { font-family: Narrow; src: url(/ahem.ttf); font-stretch: 60% 80%; }
    @font-face { font-family: Narrow; src: url(/lato.ttf); font-stretch: 100%; }
    @font-face { font-family: Wide; src: url(/lato.ttf); font-stretch: 75%; }
    @font-face { font-family: Wide; src: url(/ahem.ttf); font-stretch: 125%; }
    @font-face { font-family: Lato; src: url(/lato.ttf); }
    @font-face { font-family: LatoBold; src: url(/lato-b.ttf); }
  CSS

  # (…the faces a page declares, and the font files asked of its server — each face's by a query of its own)
  let(:faces)     { FONT_MATCHING_FACES }
  let(:requested) { [] }

  let(:session) {
    simulated_session(->(env) {
      if (font = FONT_MATCHING_FILES[env['PATH_INFO']])
        requested << env['QUERY_STRING']
        [200, {'content-type' => 'font/ttf'}, [font]]
      else
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><style>#{faces}</style><body>"]]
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

  # (…which of the three files each style's text is set in: Ahem's 100, or the width of the Lato face alone)
  def files(*styles)
    lato, bold, *measured = widths('font-family: Lato', 'font-family: LatoBold', *styles)
    measured.map {|width| {100 => :ahem, lato => :lato, bold => :bold}.fetch(width) }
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

  context 'by weight' do
    let(:faces) {
      <<~CSS
        #{FONT_MATCHING_FACES}
        @font-face { font-family: Three; src: url(/lato.ttf?three-400); font-weight: 400; }
        @font-face { font-family: Three; src: url(/ahem.ttf?three-500); font-weight: 500; }
        @font-face { font-family: Three; src: url(/lato-b.ttf?three-700); font-weight: 700; }
        @font-face { font-family: Apart; src: url(/lato.ttf?apart-300); font-weight: 300; }
        @font-face { font-family: Apart; src: url(/lato-b.ttf?apart-700); font-weight: 700; }
        @font-face { font-family: Apart; src: url(/ahem.ttf?apart-900); font-weight: 900; }
        @font-face { font-family: Ranged; src: url(/ahem.ttf?ranged-100-900); font-weight: 100 900; }
        @font-face { font-family: Ranged; src: url(/lato.ttf?ranged-400); font-weight: 400; }
        @font-face { font-family: Heavy; src: url(/ahem.ttf?heavy-600); font-weight: 600; }
        @font-face { font-family: Heavy; src: url(/lato-b.ttf?heavy-700); font-weight: 700; }
      CSS
    }

    def at(family, *weights)
      files(*weights.map {|weight| "font-family: #{family}; font-weight: #{weight}" })
    end

    # (Chrome 159 and Firefox 162 agree on every one)
    it 'takes the face of the weight asked for, or the nearest as the weight orders them' do
      # (…a 400 or a 500 the heavier ones up to 500 first, then the lighter, then the heavier still; a lighter weight
      # the lighter ones first, a heavier one the heavier)
      expect(at('Three', 300, 400, 450, 500, 501, 600, 700, 900)).to eq(%i[lato lato ahem ahem bold bold bold bold])
      expect(at('Apart', 100, 400, 500, 600, 700, 800, 900)).to eq(%i[lato lato lato bold bold ahem ahem])
      expect(at('Heavy', 400, 500, 650, 900)).to eq(%i[ahem ahem bold bold])
    end

    it 'takes a face whose weight range holds the weight, the later of two that do' do
      expect(at('Ranged', 400, 500, 700)).to eq(%i[lato ahem ahem])
    end

    it 'downloads the faces text is set in and no other' do
      at('Three', 500, 600)
      expect(requested.grep(/three/)).to contain_exactly('three-500', 'three-700')
      expect(requested.grep(/apart|ranged|heavy/)).to be_empty
    end

    it "downloads each face of a family whose weights a page's text is set in" do
      at('Three', 400, 500, 'bold')
      expect(requested.grep(/three/)).to contain_exactly('three-400', 'three-500', 'three-700')
    end
  end

  context 'by slant' do
    let(:faces) {
      <<~CSS
        #{FONT_MATCHING_FACES}
        @font-face { font-family: Each; src: url(/lato.ttf); }
        @font-face { font-family: Each; src: url(/ahem.ttf); font-style: italic; }
        @font-face { font-family: Each; src: url(/lato-b.ttf); font-style: oblique 20deg; }
        @font-face { font-family: NoOblique; src: url(/lato.ttf); }
        @font-face { font-family: NoOblique; src: url(/ahem.ttf); font-style: italic; }
        @font-face { font-family: NoUpright; src: url(/ahem.ttf); font-style: italic; }
        @font-face { font-family: NoUpright; src: url(/lato-b.ttf); font-style: oblique 20deg; }
        @font-face { font-family: Backward; src: url(/lato-b.ttf); font-style: oblique -10deg; }
        @font-face { font-family: Backward; src: url(/ahem.ttf); }
        @font-face { font-family: Angles; src: url(/ahem.ttf); font-style: oblique 5deg; }
        @font-face { font-family: Angles; src: url(/lato-b.ttf); font-style: oblique 30deg; }
      CSS
    }

    def at(family, *slants)
      files(*slants.map {|slant| "font-family: #{family}; font-style: #{slant}" })
    end

    # (Chrome 159 and Firefox 162 agree on every one)
    it 'takes the italic face for italic, then the oblique nearest 11deg from above, then the ones under it' do
      expect(at('Each', 'normal', 'italic', 'oblique 30deg', 'oblique -10deg')).to eq(%i[lato ahem bold lato])
      expect(at('Angles', 'normal', 'italic', 'oblique 10deg', 'oblique 14deg', 'oblique 4deg')).to eq(%i[ahem bold ahem bold ahem])
      expect(at('Backward', 'normal', 'oblique 10deg', 'italic')).to eq(%i[ahem ahem ahem])
    end

    # (The CSSWG's resolution of w3c/csswg-drafts#9389, which WPT's at-font-face-font-matching.html and Firefox 162
    # hold to: `ahem bold bold`, `lato lato`, `bold bold`, `bold`. Chrome 159 keeps the draft's steps, an italic face
    # before a backward or an upright one, and a shallow angle the upright face: `ahem ahem lato`, `ahem lato`,
    # `ahem ahem`, `ahem`.)
    it 'takes no italic face for an oblique or an upright style while the family has an oblique or an upright one' do
      expect(at('Each', 'italic', 'oblique', 'oblique 10deg')).to eq(%i[ahem bold bold])
      expect(at('NoOblique', 'oblique', 'oblique 10deg')).to eq(%i[lato lato])
      expect(at('NoUpright', 'normal', 'oblique')).to eq(%i[bold bold])
      expect(at('Backward', 'oblique -5deg')).to eq(%i[bold])
    end
  end

  it "takes the system face of the weight the family's weights are ordered to, among those of its width and slant" do
    # (Firefox 162: 69.07 / 69.97 / 69.97 / 69.97 / 72.27 / 72.27 and 59.42. Chrome 159 hands the weight to fontconfig,
    # which takes the nearest whichever side it is on and ranks it above the width: 420 the regular face's 69.06, 550
    # the medium one's 69.97, and a condensed 500 the medium face of normal width, 69.97.)
    weights = widths(*[400, 420, 450, 500, 550, 600].map {|weight| "font-family: 'Noto Serif'; font-weight: #{weight}" })
    expect(weights.map {|w| w.round(2) }).to eq([69.06, 69.96, 69.96, 69.96, 72.28, 72.28])
    condensed, = widths("font-family: 'Noto Serif'; font-stretch: condensed; font-weight: 500")
    expect(condensed.round(2)).to eq(59.42)
  end

  # A family of a regular face and its bold, italic and bold italic alone sets an oblique style in its ITALIC face, as it
  # does an italic one (system_fonts.rs `plain`) — Chrome 159 and Firefox 162: 55.56 / 54.45 / 54.45 / 54.45 / 57.81 —
  # where the matching alone would slant the upright face, as it does a family of more faces. (A backward angle is the
  # italic face's in Firefox, 54.45, and the upright's in Chrome, 55.56.)
  it 'sets an oblique style of a system family of four faces in its italic face' do
    styles = ['', 'font-style: italic', 'font-style: oblique', 'font-style: oblique 10deg', 'font-style: oblique; font-weight: 700']
    expect(widths(*styles.map {|style| "font-family: 'Liberation Serif'; #{style}" }).map {|w| w.round(2) }).to eq([55.56, 54.44, 54.44, 54.44, 57.8])
  end

  # (Chrome 159 and Firefox 162: 55.56 / 55.56 / 61.16 / 61.16 — a weight over 500 is the bold face's, there being none
  # between)
  it "takes a system family's bold face for a weight its regular one is not the nearest of" do
    weights = widths(*[400, 500, 550, 600].map {|weight| "font-family: 'Liberation Serif'; font-weight: #{weight}" })
    expect(weights.map {|w| w.round(2) }).to eq([55.56, 55.56, 61.15, 61.15])
  end
end
