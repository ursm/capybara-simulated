# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The style data the traversal keeps an element holds its EAGER pseudo-elements' styles alone (`::before`, `::after`,
# `::first-line`, `::first-letter`): a lazy one's — `::marker`, `::placeholder`, `::selection`, `::backdrop` — is
# cascaded when asked for (style.rs `eager_style`). Asked of the data, one of an element that has an eager one too was
# an index past its list, a panic that took the process down.
RSpec.describe 'a lazy pseudo-element of an element with an eager one' do
  it 'is cascaded when asked for, and leaves the engine styling the page' do
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        #i::before, #l::before { content: 'x' }
        #i::placeholder { color: rgb(1, 2, 3) }
        #l::marker { color: rgb(4, 5, 6) }
        #i::selection { color: rgb(7, 8, 9) }
        #after { color: rgb(10, 11, 12) }
      </style>
      <input id=i placeholder=p><ul><li id=l>l</li></ul><p id=after>after</p>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    read = ->(id, pseudo) { s.evaluate_script("getComputedStyle(document.getElementById('#{id}'), #{pseudo ? "'#{pseudo}'" : 'null'}).color") }
    # (…each lazy one asked of the data first: `::marker`'s and `::selection`'s own rules are another gap, not read here)
    [%w[l ::marker], %w[i ::selection], %w[i ::backdrop]].each {|id, pseudo| read.(id, pseudo) }
    expect([read.('i', '::before'), read.('i', '::placeholder'), read.('i', '::backdrop'), read.('after', nil)]).to eq(
      ['rgb(0, 0, 0)', 'rgb(1, 2, 3)', 'rgb(0, 0, 0)', 'rgb(10, 11, 12)']
    )
  end
end

# A `::before` no rule gives a `content` generates no box, and the traversal does not cascade it (the stylo fork's
# `eager_pseudo_has_no_content_declaration`): its style is cascaded when asked for, like a lazy one's.
RSpec.describe 'a ::before without a content' do
  def before_styles(body, property)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!DOCTYPE html>#{body}"]] })
    s.visit '/'
    s.evaluate_script("[...document.querySelectorAll('p, img')].map((e) => getComputedStyle(e, '::before').#{property}).concat(document.getAnimations().length)")
  end

  # Blockified as one that generates a box is: by the nearest box around it, past a `display: contents` originating
  # element. Chrome's figures; Firefox's are the same but for the last, which no rule names (`inline`).
  it 'is blockified by the flex container around a display: contents element' do
    expect(before_styles(<<~HTML, 'display')).to eq(['inline', 'block', 'block', 'block', 0])
      <style>
        div { display: flex }
        div p { display: contents }
        .var::before { display: var(--none, inline) }
        .inline::before { display: inline }
      </style>
      <p class=inline>a</p><div><p class=var>b</p><p class=inline>c</p><p>d</p></div>
    HTML
  end

  # …which is no matter for one whose `display: contents` computes to `none`, and is the box a hidden subtree would have.
  # Chrome's and Firefox's figures.
  it 'is blockified by no box around a replaced element, and by one that is not displayed' do
    expect(before_styles(<<~HTML, 'display')).to eq(['inline', 'block', 0])
      <style>
        .flex { display: flex }
        .flex > * { display: contents }
        .flex > ::before { color: red }
      </style>
      <div class=flex><img></div>
      <div hidden><div class=flex><p>a</p></div></div>
    HTML
  end

  # Whatever its `display` is: one inherited kept the style, and ran the animation. Chrome's and Firefox's figures.
  it 'runs no animation' do
    expect(before_styles(<<~HTML, 'paddingLeft')).to eq(['0px', '0px', '15px', 1])
      <style>
        @keyframes k { from { padding-left: 10px } to { padding-left: 20px } }
        p::before { animation: k 10s linear -5s paused }
        .inherit::before { display: inherit }
        .shown::before { content: 'x' }
      </style>
      <p>a</p><p class=inherit>b</p><p class=shown>c</p>
    HTML
  end
end
