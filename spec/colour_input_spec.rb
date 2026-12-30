# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The value of a colour input (HTML "update a color well control color", "serialize a color well control color"): any CSS
# colour, opaque, as `#rrggbb` — or as a `color()`, where its `colorspace` says Display P3: Firefox 162's, Chrome 159 having no
# `colorspace`. Neither has HTML's `alpha` (2026-12-30).
RSpec.describe 'a colour input' do
  let(:session) do
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] }).tap do |session|
      session.visit '/'
      session.execute_script(<<~JS)
        window.make = (value, attributes = {}) => {
          const input = document.createElement('input');
          input.type = 'color';
          for (const [name, v] of Object.entries({value, ...attributes})) input.setAttribute(name, v);
          return input;
        };
      JS
    end
  end

  it 'has the value its colorspace makes of its colour' do
    values = session.evaluate_script(<<~JS)
      [{}, {colorspace: 'display-p3'}, {colorspace: 'Display-P3'}, {colorspace: 'nope'}]
        .map((attributes) => ['rgb(255 0 0 / .5)', 'color(srgb 2 0 0)', 'nope'].map((value) => make(value, attributes).value))
    JS
    expect(values).to eq([
      ['#ff0000', '#ff0000', '#000000'],
      ['color(display-p3 0.917488 0.200287 0.138561)', 'color(display-p3 1.83928 0.442265 0.32203)', 'color(display-p3 0 0 0)'],
      ['color(display-p3 0.917488 0.200287 0.138561)', 'color(display-p3 1.83928 0.442265 0.32203)', 'color(display-p3 0 0 0)'],
      ['#ff0000', '#ff0000', '#000000']
    ])
  end

  # …as it is now: a value its attribute gave it is read from there again, one a script wrote is what is left of it.
  it 'takes its value again as its colorspace changes' do
    values = session.evaluate_script(<<~JS)
      (() => {
        const clean = make('color(display-p3 1 0 0)'), dirty = make('red');
        dirty.value = 'color(display-p3 1 0 0)';
        return [clean, dirty].map((input) => ['display-p3', 'limited-srgb', 'display-p3'].map((space) => { input.colorSpace = space; return input.value; }));
      })()
    JS
    expect(values).to eq([
      ['color(display-p3 1 0 0)', '#ff0000', 'color(display-p3 1 0 0)'],
      ['color(display-p3 0.917488 0.200287 0.138561)', '#ff0000', 'color(display-p3 0.917488 0.200287 0.138561)']
    ])
  end

  it 'keeps no alpha, whatever its `alpha` attribute' do
    expect(session.evaluate_script(<<~JS)).to eq([false, '#ff0000', '#00ff00', '#00ff00'])
      (() => {
        const input = make('rgb(255 0 0 / .5)', {alpha: '', name: 'c'}), form = document.createElement('form');
        form.append(input);
        const values = ['alpha' in input, input.value];
        input.value = '#00ff0080';
        return [...values, input.value, new FormData(form).get('c')];
      })()
    JS
  end
end
