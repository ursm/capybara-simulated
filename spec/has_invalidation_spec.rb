# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `:has()` is invalidated from what changed (style.rs, the relative selector invalidation) — over the orderings the
# vendored css/selectors/invalidation tests do not take: a change still waiting for the next restyle when the element
# changed, or an ancestor of it, leaves; a state moved by a property on an element nothing styles; an anchor an
# `:nth-child(… of :has())` counts. Each row: the markup, what is done, and the colour of `#a` (or `pick`) after, as
# Chrome reads it.
RSpec.describe ':has() invalidation' do
  def self.cases
    [
      ['class removed, then the element removed',
       '<div id=a class=p><span id=e class=x></span><i></i></div>',
       "const e = h.querySelector('#e'); e.classList.remove('x'); e.remove();", 'black'],
      ['class removed, then an ancestor removed',
       '<div id=a class=p><div id=m><span id=e class=x></span></div></div>',
       "h.querySelector('#e').classList.remove('x'); h.querySelector('#m').remove();", 'black'],
      ['class removed, then moved within its parent',
       '<div id=a class=q><span id=e class=x></span><i></i></div>',
       "const e = h.querySelector('#e'); e.classList.remove('x'); e.parentNode.appendChild(e);", 'black'],
      ['class removed, then moved out',
       '<div id=a class=p><span id=e class=x></span></div><div id=z></div>',
       "const e = h.querySelector('#e'); e.classList.remove('x'); h.querySelector('#z').appendChild(e);", 'black'],
      ['unchecked, then removed',
       '<div id=a class=c><input id=e type=checkbox checked><i></i></div>',
       "const e = h.querySelector('#e'); e.checked = false; e.remove();", 'black'],
      ['checked by its property under a display: none',
       '<div id=a class=c><div class=h><input id=e type=checkbox></div></div>',
       "h.querySelector('#e').checked = true;", 'red'],
      ['made invalid by its value under a display: none',
       '<form id=a class=ok><div class=h><input required id=e value=x></div></form>',
       "h.querySelector('#e').value = '';", 'red'],
      ['an :nth-child(of :has()) sibling gains the argument',
       '<ul><li><i class=x></i></li><li id=l2><i></i></li><li id=a><i class=x></i></li></ul>',
       "h.querySelector('#l2 i').classList.add('x');", 'red'],
      ['an element of a plain type inserted before one of a class',
       '<div id=a class=s><i></i><span class=x></span></div>',
       "h.querySelector('.x').before(document.createElement('b'));", 'red'],
      ['…and removed',
       '<div id=a class=s><b></b><span class=x></span></div>',
       "h.querySelector('b').remove();", 'black']
    ]
  end

  html = <<~HTML
    <!DOCTYPE html>
    <style>
      .p:has(.x), .q:has(> .x), .c:has(:checked), .ok:has(input:invalid), .s:has(b + .x), li:nth-child(odd of :has(.x)) { color: rgb(255, 0, 0) }
      .h { display: none }
    </style>
    <div id=host></div>
  HTML

  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  cases.each do |name, markup, act, colour|
    it name do
      session.visit '/'
      got = session.evaluate_script(<<~JS)
        (() => {
          const h = document.getElementById('host');
          h.innerHTML = #{markup.to_json};
          const a = h.querySelector('#a');
          getComputedStyle(a).color;
          #{act}
          return getComputedStyle(a).color;
        })()
      JS
      expect(got).to eq(colour == 'red' ? 'rgb(255, 0, 0)' : 'rgb(0, 0, 0)')
    end
  end
end
