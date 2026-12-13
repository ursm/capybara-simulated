# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `innerHTML` is LINEAR in the nodes it parses. It was quadratic twice over: the parser's fragment step moved the
# parsed nodes into a fragment one `detachNode` at a time (an `indexOf` + `splice` off the front of the list, and a
# child-list effect over every remaining sibling), and the insertion asked whether the target's `:empty` could have
# flipped with an `indexOf` into the batch per child. 60,000 nodes took 4 s; 200 ms now. A RATIO of the process's CPU
# time, which a busy machine does not move, the best of three of each size taken by turns. A fragment 12x larger takes
# 14x to 17x as long, on an idle machine as on one of three busy processes a core; with one `indexOf` into the batch
# per child put back — in Rust, the least a quadratic step costs — 37x to 44x. (Flat and this large for that step to
# show: at 10,000 nodes of three elements it was lost in the parse.)
RSpec.describe 'innerHTML scaling' do
  it 'parses and inserts a fragment in time linear in its size' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id="h"></div>']] })
    s.visit '/'
    cpu  = -> { Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) }
    time = ->(n) {
      began = cpu.()
      s.execute_script("document.getElementById('h').innerHTML = '<p></p>'.repeat(#{n})")
      cpu.() - began
    }
    small, large = Array.new(3) { [time.(10_000), time.(120_000)] }.transpose.map(&:min)
    expect(large / small).to be < 24
  end
end
