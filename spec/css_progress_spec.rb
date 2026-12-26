# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `progress()` (css-values-5 §2.5): how far a value is between two others of its type, clamped to them, as a number. Every
# figure is Chrome 159's and Firefox 162's alike.
RSpec.describe 'progress()' do
  it 'computes where it is a number, and is invalid between types' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><div id=box></div>']] })
    session.visit '/'
    widths = session.evaluate_script(<<~JS)
      ['50px, 0px, 200px', '3, 1, 5', '300px, 0px, 200px', '-50px, 0px, 200px', '1em, 0px, 32px', '5, 5, 5', '1px, 0px, 1s'].map((args) => {
        box.style.width = '7px';
        box.style.width = `calc(100px * progress(${args}))`;
        return getComputedStyle(box).width;
      })
    JS
    expect(widths).to eq(%w[25px 50px 100px 0px 50px 0px 7px])
  end
end
