# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The parse nests its elements 512 deep at most, as Chrome's does (`kMaximumHTMLParserDOMTreeDepth`; HTML says nothing):
# an element or comment past that goes into its parent's parent, beside the parent the tree builder meant (text stays
# put, so the deepest element keeps its own). So a page of thirty thousand
# nested `<div>`s is a tree everything that walks it can follow — its layout, its rendered text, a matcher's visibility —
# where it was the end of the process.
RSpec.describe 'the HTML parser' do
  it 'nests no deeper than Chrome does' do
    body    = "#{'<div>' * 30_000}x"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]] })
    session.visit '/'
    # (…Chrome, measured with 1000: 512 deep from the body, every div kept, the deepest one's parent holding the rest,
    # and the text in the last div, where the tree builder put it — the cap moves the nodes it attaches, not text)
    got = session.evaluate_script(<<~'JS')
      (() => {
        let depth = 1, e = document.body;
        while (e.querySelector(':scope > div')) { e = e.querySelector(':scope > div'); depth++; }
        const divs = document.querySelectorAll('div');
        return [depth, divs.length, e.parentNode.children.length, divs[divs.length - 1].textContent];
      })()
    JS
    expect(got).to eq([512, 30_000, 30_000 - 510, 'x'])
    expect(session).to have_text('x')
  end

  it 'counts the elements around a template in its contents' do
    body    = "<template id=t>#{'<div>' * 400}<template>#{'<div>' * 400}x</template></template>"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]] })
    session.visit '/'
    # (…Chrome's figures: the inner contents nest only as deep as the 512 that the elements around them leave)
    got = session.evaluate_script(<<~'JS')
      (() => {
        const deepest = (root) => { let depth = 0, e = root; while (e.firstElementChild) { e = e.firstElementChild; depth++; } return [depth, e]; };
        const [outer, inner] = deepest(document.getElementById('t').content);
        const [depth, last]  = deepest(inner.content);
        return [outer, depth, last.parentNode.children.length, inner.content.querySelectorAll('div').length];
      })()
    JS
    expect(got).to eq([401, 109, 292, 400])

    # (…and a declarative shadow root's, the template still open around them as they are parsed — Chrome's figures)
    body    = "#{'<div>' * 300}<div id=h><template shadowrootmode=open>#{'<span>' * 400}x</template></div>"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]] })
    session.visit '/'
    got = session.evaluate_script(<<~'JS')
      (() => {
        let depth = 0, e = document.getElementById('h').shadowRoot;
        while (e.firstElementChild) { e = e.firstElementChild; depth++; }
        return [depth, e.parentNode.children.length];
      })()
    JS
    expect(got).to eq([209, 192])
  end
end
