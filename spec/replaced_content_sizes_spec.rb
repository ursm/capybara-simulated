# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The sizes of a replaced element that has nothing to show, and the least width a ratio makes of a height. Chrome 159 and
# Firefox 162 alike but where a comment gives them apart (2027-01-02).
RSpec.describe 'the size of an element with no content, and of one with a ratio' do
  before do
    page = '<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0; width: 500px; font: 10px/10px monospace }</style><div id="t"></div>'
    @session = simulated_session(->(env) { env['PATH_INFO'] == '/' ? [200, {'content-type' => 'text/html'}, [page]] : [404, {'content-type' => 'text/plain'}, ['']] })
    @session.visit '/'
  end

  # How large the element of the markup's float is laid out, and the float.
  def sizes(markup)
    @session.evaluate_async_script(<<~JS, %(<div style="float: left">#{markup}</div>))
      const [markup, done] = arguments;
      t.innerHTML = markup;
      setTimeout(() => done([t.firstChild.firstChild, t.firstChild].map((e) => {
        const {width, height} = e.getBoundingClientRect();
        return [width, height];
      })), 50);
    JS
  end

  it 'gives an <object> whose resource is none no box of its own, a declared size of 0 or not' do
    expect(sizes('<object data="/none" style="display: block"></object>')).to eq([[0, 0], [0, 0]])
    expect(sizes('<object width="0" style="display: block; min-width: min-content; aspect-ratio: 2"></object>')).to eq([[0, 0], [0, 0]])
  end

  # (…the `auto` of an `aspect-ratio` the canvas's own where it has one, which one of no width or no height hasn't)
  it 'sizes a canvas of one side 0 by the ratio it declares' do
    expect(sizes('<canvas width="0" height="10" style="display: block; aspect-ratio: auto 3; min-height: 30px"></canvas>').first).to eq([90, 30])
    expect(sizes('<canvas width="10" height="0" style="display: block; aspect-ratio: auto 3; min-width: 30px"></canvas>').first).to eq([30, 10])
  end

  it 'asks of a float the width a ratio makes of a height, where a bound is a keyword of it' do
    {
      'width: 0; min-width: min-content'     => [[20, 10], [20, 10]],
      'width: 5px; min-width: fit-content'   => [[20, 10], [20, 10]],
      'width: 100px; max-width: min-content' => [[20, 10], [20, 10]]
    }.each do |bound, laid|
      expect(sizes(%(<div style="height: 10px; aspect-ratio: 2; #{bound}">abcdef</div>))).to eq(laid), bound
    end
  end
end
