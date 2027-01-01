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
end
