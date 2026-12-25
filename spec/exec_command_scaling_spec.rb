# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A command over many paragraphs asks for a style after each one it changes: linear in the paragraphs, whatever structural
# selectors the page has, where each question restyled every sibling the change had reached. (600 paragraphs under
# `p:nth-child(odd)` took 900 ms, 50 now.) A RATIO of the process's CPU time, the best of three of each size by turns: four
# times the paragraphs take four to six times as long, and took 14 to 17.
RSpec.describe 'execCommand scaling' do
  it 'formats a selection in time linear in its paragraphs, under a structural selector', :aggregate_failures do
    ['p:nth-child(odd)', '#e > * + *'].each do |selector|
      time = ->(n) {
        html = "<!DOCTYPE html><meta charset=utf-8><style>#{selector} { color: #111 }</style><div id=e contenteditable>#{'<p>ab cd ef</p>' * n}</div>"
        s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
        s.visit '/'
        s.evaluate_script('(e.focus(), getSelection().selectAllChildren(e), e.offsetHeight)')
        began = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
        s.execute_script("document.execCommand('formatBlock', false, 'h2')")
        Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - began
      }
      small, large = Array.new(3) { [time.(200), time.(800)] }.transpose.map(&:min)
      expect(large / small).to be < 9, "#{selector}: #{large / small}"
    end
  end
end
