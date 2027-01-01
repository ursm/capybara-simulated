# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The `d` property of a `<path>` (SVG 2 §9.3.1), which its attribute is the presentation attribute of (ext/csim_native/src/svg_geometry.rs
# `path_data`): measured in Chrome 159 and Firefox 162 (2027-01-01).
RSpec.describe "a path's d property" do
  # The computed `d` of `<path id=p>` with `attributes`, and how wide it is drawn.
  define_method :read do |attributes, round = '%s'|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><svg>#{format(round, "<path id=p #{attributes}></path>")}</svg>"]] })
    session.visit '/'
    session.evaluate_script('[getComputedStyle(p).d, p.getBBox().width, p.getTotalLength()]')
  end

  {
    %(d="M0 0L9 0")                                    => ['path("M 0 0 L 9 0")', 9, 9],
    # (…the data up to where it is in error)
    %(d="M0 0H9 foo")                                  => ['path("M 0 0 H 9")', 9, 9],
    %(d="foo")                                         => ['none', 0, 0],
    %(d="")                                            => ['none', 0, 0],
    ''                                                 => ['none', 0, 0],
    # (…over the attribute, where a style has any)
    %(d="M0 0H9" style="d: none")                      => ['none', 0, 0],
    %(d="M0 0H9" style="d: path('M0 0H5')")            => ['path("M 0 0 H 5")', 5, 5],
    # (…Firefox's, which is CSS Shapes': Chrome says `none`)
    %(d="M0 0H9" style="d: path('')")                  => ['path("")', 0, 0]
  }.each do |attributes, answers|
    it "is #{answers.first} with #{attributes.empty? ? 'no data' : attributes}" do
      expect(read(attributes)).to eq(answers)
    end
  end

  it 'is the same to computedStyleMap()' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><svg><path d="M0 0H9" /><path d="foo" /></svg>']] })
    session.visit '/'
    answers = session.evaluate_script("[...document.querySelectorAll('path')].map((p) => p.computedStyleMap().get('d')).map((d) => [d.constructor.name, String(d)])")
    expect(answers).to eq([['CSSStyleValue', 'path("M 0 0 H 9")'], %w[CSSKeywordValue none]])
  end

  it 'is the data a script gives it' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><svg id=s></svg>']] })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([0, 9, 7, 0])
      (() => {
        const p = document.createElementNS('http://www.w3.org/2000/svg', 'path'), answers = [];
        s.append(p);
        for (const data of [null, 'M0 0H9', 'M0 0H7', null]) {
          if (data === null) p.removeAttribute('d'); else p.setAttribute('d', data);
          answers.push(p.getBoundingClientRect().width);
        }
        return answers;
      })()
    JS
  end

  describe 'animated by CSS or a script from the path of the attribute' do
    # The length of `<path id=p d="M0 0L20 0">` half way through its first animation once `change` is made: none with no animation.
    define_method :halfway do |style, change = ''|
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>#{style}</style><svg><path id=p d='M0 0L20 0' /></svg>"]] })
      session.visit '/'
      session.evaluate_script(<<~JS)
        (() => {
          getComputedStyle(p).d;
          #{change};
          getComputedStyle(p).d;
          const [animation] = p.getAnimations();
          if (!animation) return null;
          animation.pause();
          animation.currentTime = 500;
          return p.getTotalLength();
        })()
      JS
    end

    {
      "@keyframes k { to { d: path('M0 0L100 0') } } path { animation: k 1s linear }"                              => 60,
      "@keyframes k { from { d: path('M0 0L100 0') } } path { animation: k 1s linear }"                            => 60,
      "@keyframes k { to { d: path('M0 0L100 0L9 9') } } path { animation: k 1s linear; animation-delay: -600ms }" => 20
    }.each do |style, length|
      it "goes from it in #{style}" do
        expect(halfway(style)).to eq(length)
      end
    end

    {
      "p.setAttribute('d', 'M0 0L100 0')"                                => 60,
      "p.classList.add('long')"                                          => 60,
      # (…nothing, where the path is the same one, or there is none)
      "p.setAttribute('d', 'M 0,0 L 20,0')"                              => nil,
      "p.removeAttribute('d')"                                           => nil,
      "p.setAttribute('d', 'M0 0L50 0'); p.setAttribute('d', 'M0 0L90 0')" => 55
    }.each do |change, length|
      it "has a transition go from it by #{change}" do
        expect(halfway("path { transition: d 1s linear } .long { d: path('M0 0L100 0') }", change)).to eq(length)
      end
    end

    it 'goes from the one it is given, and says so in its keyframes' do
      expect(halfway('', %(p.animate({d: 'path("M0 0L100 0")'}, 1000)))).to eq(60)
      expect(halfway('', %(const a = p.animate({d: 'path("M0 0L100 0")'}, 1000); a.pause(); a.currentTime = 500; p.getTotalLength(); p.setAttribute('d', 'M0 0L40 0')))).to eq(70)
      keyframes = <<~JS
        const d = p.getAnimations()[0].effect.getKeyframes().map((frame) => frame.d);
        p.setAttribute('d', d[0] === 'path("M 0 0 L 20 0")' ? 'M0 0L60 0' : '')
      JS
      expect(halfway("@keyframes k { to { d: path('M0 0L100 0') } } path { animation: k 1s linear }", keyframes)).to eq(80)
    end
  end
end
