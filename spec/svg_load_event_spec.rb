# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The `load` of an `<svg>` in an HTML page (SVG 2 §15.2: "the load event on 'svg' elements is only dispatched when all resources in the
# document have been completely loaded"; ext/csim_native/src/document_lifecycle.rs `svgs_hearing_load`). Chrome 159 fires it at any
# `<svg>` that has a listener of its own, the inner ones first and ahead of the window's; Firefox 162 an `SVGLoad` at the `onload`
# attributes alone (2027-01-01).
RSpec.describe 'the load event of an svg' do
  define_method :told do |body, script = ''|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><script>told = []; tell = (what) => told.push(what); onload = () => tell('window')</script>#{body}<script>#{script}</script>"]] })
    session.visit '/'
    session.evaluate_script('told')
  end

  it 'is told to each with a listener, the inner first, ahead of the window' do
    expect(told('<svg onload="tell(evt.type + evt.bubbles + (evt.target === this))"><svg onload="tell(1)"></svg><g onload="tell(2)"></g></svg><svg id=l></svg>', "l.addEventListener('load', () => tell(3))")).to eq([1, 'loadfalsetrue', 3, 'window'])
  end

  it 'is told in a shadow tree, and not to one inserted later' do
    expect(told('<div id=d></div>', <<~JS)).to eq([1, 'window'])
      d.attachShadow({mode: 'open'}).innerHTML = '<svg onload="tell(1)"></svg>';
      addEventListener('load', () => document.body.insertAdjacentHTML('beforeend', '<svg onload="tell(2)"></svg>'));
    JS
  end
end
