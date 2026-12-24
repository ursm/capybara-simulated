# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A key's caret move reads the laid-out text only where it moves by the text's lines — an editing host's or a
# textarea's Home / End, Up / Down (caret_moves.rs `TEXT_WANTED`): Home / End in an input is an edit of its value, and
# Control+Home / End's edge is no line's, so neither lays the page out. Laying it out for every move was ~13 ms a key on
# a 3000-paragraph page.
RSpec.describe 'a caret move that reads no line', engine_global: true do
  it 'lays nothing out' do
    paragraphs = Array.new(300) {|i| "<p>paragraph #{i}</p>" }.join
    html = %(<!DOCTYPE html><meta charset="utf-8"><input id=i value="abc"><textarea id=t>one\ntwo</textarea><div id=e contenteditable>edit me</div>#{paragraphs})
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    # (…the page dirtied as the key goes down: what the driver lays out to scroll the element into view first is laid out)
    s.execute_script("addEventListener('keydown', () => document.body.append(document.createElement('p')), true)")
    passes = ->(element, *keys) {
      s.evaluate_script('document.body.offsetHeight')
      before = s.evaluate_script('RustyRacer.steps.layoutPasses()')
      element.send_keys(*keys)
      s.evaluate_script('RustyRacer.steps.layoutPasses()') - before
    }
    input = s.find('#i')
    input.send_keys(:end)
    moves = [:home, :end, :up, :down].map {|key| passes.call(input, key) }
    textarea = s.find('#t')
    textarea.send_keys(:end)
    edges = [:home, :end].map {|key| passes.call(textarea, [:control, key]) }
    by_line = passes.call(textarea, :home)
    textarea.send_keys(:end)
    host = s.find('#e')
    host.click
    host_edges = [:home, :end].map {|key| passes.call(host, [:control, key]) }
    expect(by_line).to eq(1)
    expect([moves, edges, host_edges]).to eq([[0, 0, 0, 0], [0, 0], [0, 0]])
    expect(s.evaluate_script("[document.getElementById('i').selectionStart, document.getElementById('t').selectionStart]")).to eq([3, 7])
  end
end
