# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# The system face a family stack is set in (system_fonts.rs), by what a line of text measures: the generics that name
# nothing on Linux are passed over, as Chrome and Firefox pass them over; `system-ui` is the system's sans-serif by
# keyword or by name; and a family is a font fontconfig answers its NAME with, or it is no font here. Each stack is held
# against one of the specs' own faces (spec/fonts/fonts.conf) named as itself, every two of them of different widths.
RSpec.describe 'system font families' do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>']] }) }

  def widths(*stacks)
    session.visit '/'
    session.evaluate_script(<<~JS)
      #{stacks.to_json}.map((stack) => {
        const span = document.createElement('span');
        span.style.cssText = 'font-size: 16px; white-space: nowrap';
        span.style.fontFamily = stack;
        span.textContent = 'The quick brown fox jumps 0123 iiii WWWW';
        document.body.append(span, document.createElement('br'));
        return span.getBoundingClientRect().width;
      })
    JS
  end

  it 'passes over a generic that names no font here, for the next family' do
    mono, *stacks = widths('"Noto Sans Mono"', 'monospace', 'ui-monospace, monospace', 'ui-sans-serif, ui-serif, ui-rounded, math, fangsong, monospace')
    expect(stacks).to all(eq(mono))
  end

  it 'sets a stack of nothing but such generics in the standard font' do
    standard, *stacks = widths('"Liberation Serif"', '"Times New Roman"', 'serif', 'ui-rounded, math', 'No Such Family Anywhere')
    expect(stacks).to all(eq(standard))
  end

  it "sets system-ui in the system's sans-serif, a keyword or a string" do
    system, *stacks = widths('"Noto Sans"', '"sans-serif"', 'system-ui', '"system-ui"', 'ui-sans-serif, system-ui, sans-serif')
    expect(stacks).to all(eq(system))
  end

  it 'passes over cursive and fantasy where the family Chrome asks for is not installed' do
    mono, *stacks = widths('"Noto Sans Mono"', 'cursive, monospace', '"Comic Sans MS", monospace', 'fantasy, monospace', 'Impact, monospace')
    expect(stacks).to all(eq(mono))
  end

  it 'takes a metric-compatible family for the one named' do
    liberation, *stacks = widths('"Liberation Sans"', 'Arial, monospace', 'Arimo, monospace', 'Helvetica, monospace', 'sans-serif')
    expect(stacks).to all(eq(liberation))
    courier, *stacks = widths('"Liberation Mono"', '"Courier New", serif', 'Courier, serif', 'Cousine, serif')
    expect(stacks).to all(eq(courier))
  end

  it 'sets the faces the stacks above are held against in widths of their own' do
    faces = widths('"Noto Sans"', '"Noto Sans Mono"', '"Noto Serif"', '"Liberation Sans"', '"Liberation Serif"', '"Liberation Mono"')
    expect(faces.uniq).to eq(faces)
  end
end
