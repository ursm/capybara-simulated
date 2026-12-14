# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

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

  # …as the moves a list of children makes are, counted, which no machine's speed or cache hides: the entries a child put
  # in or taken out shifts in its parent's list, and those numbered anew. 200 million for `innerHTML` at 20,000 children
  # where each left the fragment's list by moving the rest of it; the same for a page's own loop over `firstChild`.
  it 'moves children in and out of a parent a bounded number of times each, from either end or all at once', :aggregate_failures, :engine_global do
    n = 20_000
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id="a"></div><div id="b"></div>']] })
    s.visit '/'
    changes = {
      'innerHTML'                  => "a.innerHTML = '<p></p>'.repeat(n)",
      'insertAdjacentHTML'         => "a.firstChild.insertAdjacentHTML('afterend', '<p></p>'.repeat(n))",
      'a loop over firstChild'     => 'while (a.firstChild) b.append(a.firstChild)',
      'a loop over lastChild'      => 'while (a.lastChild) b.prepend(a.lastChild)',
      'removals from the front'    => 'while (a.firstChild) a.firstChild.remove()',
      'removals after the first'   => 'while (a.childNodes[1]) a.childNodes[1].remove()',
      'insertions at the front'    => "for (let i = 0; i < n; i++) a.prepend(document.createElement('p'))",
      'all the children but one'   => 'b.append(...[...a.childNodes].slice(1))',
      "a range's contents"         => 'range.setStart(a, 1); range.setEnd(a, n - 1); b.append(range.extractContents())',
      'normalize()'                => "a.textContent = ''; for (let i = 0; i < n; i++) a.append('x'); a.normalize()"
    }
    changes.each do |change, script|
      moved, left = s.evaluate_script(<<~JS)
        (() => {
          const n = #{n}, a = document.getElementById('a'), b = document.getElementById('b'), range = document.createRange();
          b.textContent = '';
          a.innerHTML = '<p></p>'.repeat(n);
          const before = __dom.childEntriesMoved();
          #{script};
          return [__dom.childEntriesMoved() - before, a.childNodes.length + b.childNodes.length];
        })()
      JS
      expect([change, moved < 8 * n]).to eq([change, true]), "#{change}: #{moved} entries moved, #{left} children"
    end
  end
end
