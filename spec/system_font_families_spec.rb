# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# The system face a family stack is set in (system_fonts.rs), by what a line of text measures: the generics that name
# nothing on Linux are passed over, as Chrome and Firefox pass them over; `system-ui` is the system's sans-serif by
# keyword or by name; and a family is a font fontconfig answers its NAME with, or it is no font here. Each figure is
# held against another stack's on the same machine, so the spec reads no font's own advances.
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
    mono, *passed = widths('monospace', 'ui-monospace, monospace', 'ui-sans-serif, ui-serif, ui-rounded, math, fangsong, monospace')
    expect(passed).to all(eq(mono))
  end

  it 'sets a stack of nothing but such generics in the standard font' do
    standard, none, unknown = widths('"Times New Roman"', 'ui-rounded, math', 'No Such Family Anywhere')
    expect([none, unknown]).to all(eq(standard))
  end

  it "sets system-ui in the system's sans-serif, a keyword or a string" do
    system, keyword, string, stacked = widths('"sans-serif"', 'system-ui', '"system-ui"', 'ui-sans-serif, system-ui, sans-serif')
    expect([keyword, string, stacked]).to all(eq(system))
  end

  it 'sets cursive and fantasy in the family Chrome asks for, where it is installed, and passes them over where not' do
    cursive, comic, fantasy, impact = widths('cursive, monospace', '"Comic Sans MS", monospace', 'fantasy, monospace', 'Impact, monospace')
    expect([cursive, fantasy]).to eq([comic, impact])
  end

  it 'takes a metric-compatible family for the one named' do
    arial, arimo, liberation = widths('Arial, monospace', 'Arimo, monospace', '"Liberation Sans", monospace')
    expect(arimo).to eq(liberation).or eq(arial)
  end
end
