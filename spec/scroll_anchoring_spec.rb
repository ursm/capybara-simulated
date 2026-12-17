# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSS Scroll Anchoring: a page scrolled away from its top keeps what it shows in place as content above it grows
# (scroll_anchoring.rs). The algorithm itself is held to css/css-scroll-anchoring in the WPT gate; these are the shapes a
# test suite meets — content that arrives above what a test scrolled to.
RSpec.describe 'scroll anchoring' do
  def page_app(body)
    html = "<!doctype html><html><head><meta charset=utf-8><style>body { margin: 0; height: 4000px } .row { height: 100px }</style></head><body>#{body}</body></html>"
    ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
  end

  def top_of(session, selector)
    session.evaluate_script("document.querySelector('#{selector}').getBoundingClientRect().top")
  end

  # Avo's lazy turbo frame: a test scrolls to a frame below it, and the frame above loads and grows after. Chrome keeps
  # the one scrolled to where it was; without anchoring it was pushed down out of the viewport.
  it 'keeps what was scrolled to in place as content above it arrives' do
    s = simulated_session(page_app(<<~HTML))
      <div id="lazy" class="row"></div>
      <div class="row"></div>
      <div id="target" class="row">target</div>
      <script>
        setTimeout(() => { document.getElementById('lazy').style.height = '900px'; }, 200);
      </script>
    HTML
    s.visit '/'
    s.scroll_to(s.find('#target'))
    before = top_of(s, '#target')

    s.driver.browser.advance_virtual_clock_ms(300)

    expect(top_of(s, '#target')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(200 + 800)
  end

  # An adjustment is a scroll (§2.2): `scroll` fires at the viewport — no `scrollend`, which ends a scroll the page or the
  # user began. Made by the layout that moved the anchor, which a geometry read runs: the read sees the offset adjusted,
  # and the next rendering update fires the event.
  it 'fires scroll for an adjustment, and no scrollend' do
    s = simulated_session(page_app(<<~HTML))
      <div id="a" class="row"></div>
      <div class="row"></div>
      <script>
        window.seen = [];
        addEventListener('scroll', () => seen.push('scroll ' + scrollY));
        addEventListener('scrollend', () => seen.push('scrollend ' + scrollY));
      </script>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.driver.browser.advance_virtual_clock_ms(100)
    s.execute_script("seen.length = 0; document.getElementById('a').style.height = '200px'")
    expect(s.evaluate_script('window.scrollY')).to eq(250)

    s.driver.browser.advance_virtual_clock_ms(100)

    expect(s.evaluate_script('seen')).to eq(['scroll 250'])
  end

  # `overflow-anchor: none` on the root opts the viewport out (§3): the content moves, the offset stays.
  it 'adjusts nothing where the page opts out' do
    s = simulated_session(page_app(<<~HTML))
      <style>html { overflow-anchor: none }</style>
      <div id="a" class="row"></div>
      <div id="b" class="row"></div>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.execute_script("document.getElementById('a').style.height = '200px'")

    expect(s.evaluate_script('window.scrollY')).to eq(150)
  end
end
