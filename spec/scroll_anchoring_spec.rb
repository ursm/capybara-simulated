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

  # An anchor that stops generating a box — `display: none` — is out of the selection (§2.1): the next is selected, as
  # it was before the change, and kept in place. Chrome: the row after it stays at 100, `scrollY` 100.
  it 'selects the next anchor where the one kept goes display: none' do
    s = simulated_session(page_app(<<~HTML))
      <div class="row"></div><div class="row"></div><div id="r2" class="row"></div><div id="r3" class="row"></div>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 200)')
    before = top_of(s, '#r3')
    s.execute_script("document.getElementById('r2').style.display = 'none'")

    expect(top_of(s, '#r3')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(100)
  end

  # A focused editable element is a priority candidate, examined as any other (§2.1): content of it the page shows is the
  # anchor where the element is only partly in view, so a line inserted at the top of a tall editor keeps the one
  # scrolled to in place. Chrome: `scrollY` 400.
  it 'anchors to the content of a focused editor scrolled into' do
    paragraphs = ('a'..'m').map {|c| c == 'd' ? '<p id="p3">d</p>' : "<p>#{c}</p>" }.join
    s = simulated_session(page_app(<<~HTML))
      <style>p { height: 100px; margin: 0 }</style>
      <div id="ed" contenteditable>#{paragraphs}</div>
    HTML
    s.visit '/'
    s.execute_script("document.getElementById('ed').focus({preventScroll: true}); scrollTo(0, 300)")
    before = top_of(s, '#p3')
    s.execute_script("const p = document.createElement('p'); p.textContent = 'new'; document.getElementById('ed').prepend(p)")

    expect(top_of(s, '#p3')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(400)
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
