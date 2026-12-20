# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The parse nests its elements 512 deep at most, as Chrome's does (`kMaximumHTMLParserDOMTreeDepth`; HTML says nothing):
# one past that goes into its parent's parent, beside the parent the tree builder meant. So a page of thirty thousand
# nested `<div>`s is a tree everything that walks it can follow — its layout, its rendered text, a matcher's visibility —
# where it was the end of the process.
RSpec.describe 'the HTML parser' do
  it 'nests no deeper than Chrome does' do
    body    = "#{'<div>' * 30_000}x"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]] })
    session.visit '/'
    # (…Chrome, measured with 1000: 512 deep from the body, every div kept, the deepest one's parent holding the rest)
    got = session.evaluate_script(<<~'JS')
      (() => {
        let depth = 1, e = document.body;
        while (e.querySelector(':scope > div')) { e = e.querySelector(':scope > div'); depth++; }
        return [depth, document.querySelectorAll('div').length, e.parentNode.children.length];
      })()
    JS
    expect(got).to eq([512, 30_000, 30_000 - 510])
    expect(session).to have_text('x')
  end
end
