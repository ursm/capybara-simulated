require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `matrix()` under `zoom` (CSS Viewport 1 §4): its translation is a length in all but its spelling, which the zoom scales as it does a
# `translate()`'s, and what a script reads back is as it was written. Chrome 159's and Firefox 162's alike (2026-12-28) but for those that
# name one.
RSpec.describe 'a transform under zoom' do
  before do
    @session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0 } #t * { transform-origin: 0 0; margin: 0 }</style><div id="t"></div>']] })
    @session.visit '/'
  end

  # The computed `transform` of the last element of the markup, and its rect.
  def lay(markup)
    @session.evaluate_script(<<~JS)
      (() => {
        t.innerHTML = #{markup.to_json};
        const element = [...t.querySelectorAll('*')].pop(), {x, y, width} = element.getBoundingClientRect();
        return [getComputedStyle(element).transform, x, y, width];
      })()
    JS
  end

  it 'scales the translation of a matrix, whole or in a list' do
    {
      'matrix(1, 0, 0, 1, 20, 30)'                                   => ['matrix(1, 0, 0, 1, 20, 30)', 40, 60, 20],
      'matrix(2, 0, 0, 2, 20, 30)'                                   => ['matrix(2, 0, 0, 2, 20, 30)', 40, 60, 40],
      'matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 20, 30, 0, 1)' => ['matrix(1, 0, 0, 1, 20, 30)', 40, 60, 20],
      'matrix(1, 0, 0, 1, 20, 30) scale(2)'                          => ['matrix(2, 0, 0, 2, 20, 30)', 40, 60, 40],
      'translate(20px, 30px)'                                        => ['matrix(1, 0, 0, 1, 20, 30)', 40, 60, 20]
    }.each do |transform, laid|
      expect(lay(%(<p style="zoom: 2; width: 10px; height: 10px; transform: #{transform}"></p>))).to eq(laid), transform
    end
  end

  # (Chrome's; Firefox leaves the perspective of a matrix unscaled)
  it 'scales the perspective of a matrix with the space it is in' do
    one = lay('<p style="width: 100px; height: 10px; transform: matrix3d(1, 0, 0, 0.002, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1)"></p>')
    two = lay('<p style="zoom: 2; width: 100px; height: 10px; transform: matrix3d(1, 0, 0, 0.002, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1)"></p>')
    expect(two.first).to eq(one.first)
    expect(two.last).to be_within(0.01).of(2 * one.last)
  end

  # (…a `translate()` as Chrome alone has it)
  it 'inherits into a zoomed element as it was written' do
    ['matrix(1, 0, 0, 1, 20, 30)', 'translate(20px, 30px)'].each do |transform|
      expect(lay(%(<div style="transform: #{transform}"><p style="zoom: 2; width: 10px; height: 10px; transform: inherit"></p></div>)))
        .to eq(['matrix(1, 0, 0, 1, 20, 30)', 60, 90, 20]), transform
    end
  end

  # (…and so any other length: Chrome alone)
  it 'inherits every length into a zoomed element as it was written' do
    {
      'outline-offset'     => '3px',
      'column-width'       => '30px',
      'clip-path'          => 'inset(5px)',
      'shape-outside'      => 'inset(5px)',
      'border-image-width' => '3px',
      'background-image'   => 'linear-gradient(rgb(255, 0, 0) 10px, rgb(0, 0, 255) 20px)'
    }.each do |property, value|
      lay(%(<div style="#{property}: #{value}"><p style="zoom: 2; #{property}: inherit"></p></div>))
      expect(@session.evaluate_script("getComputedStyle(t.querySelector('p')).getPropertyValue('#{property}')")).to eq(value)
    end
  end

  it 'commits an animation between a percentage and a matrix as it is' do
    lay('<p style="zoom: 2; width: 10px; height: 10px"></p>')
    expect(@session.evaluate_script(<<~JS)).to eq(['matrix(1, 0, 0, 1, 12.5, 0)', 25])
      (() => {
        const element = t.firstChild, animation = element.animate({transform: ['translate(50%)', 'matrix(1, 0, 0, 1, 20, 0)']}, 1000);
        animation.pause();
        animation.currentTime = 500;
        animation.commitStyles();
        animation.cancel();
        return [getComputedStyle(element).transform, element.getBoundingClientRect().x];
      })()
    JS
  end

  it 'animates a matrix so' do
    lay('<p style="zoom: 2; width: 10px; height: 10px"></p>')
    expect(@session.evaluate_script(<<~JS)).to eq([['matrix(1, 0, 0, 1, 20, 30)', 40, 60]] * 3)
      [['matrix(1, 0, 0, 1, 0, 0)', 'matrix(1, 0, 0, 1, 40, 60)'], ['none', 'matrix(1, 0, 0, 1, 40, 60)'], ['matrix(1, 0, 0, 1, 0, 0)', 'translate(40px, 60px)']].map(transform => {
        const element = t.firstChild, animation = element.animate({transform}, 1000);
        animation.pause();
        animation.currentTime = 500;
        const {x, y} = element.getBoundingClientRect(), result = [getComputedStyle(element).transform, x, y];
        animation.cancel();
        return result;
      })
    JS
  end

  it 'scales an SVG element\'s once' do
    ['style="transform: matrix(1, 0, 0, 1, 20, 30)"', 'transform="matrix(1 0 0 1 20 30)"', 'transform="translate(20 30)"'].each do |transform|
      expect(lay(%(<svg style="zoom: 2" width="100" height="100"><rect width="10" height="10" #{transform} /></svg>))).to eq(['matrix(1, 0, 0, 1, 20, 30)', 40, 60, 20]), transform
    end
  end

  # (…the other lengths Chrome's, as `getComputedStyle` has them; Firefox tells the scaled ones)
  it 'is told unscaled by the Typed OM' do
    lay('<p style="zoom: 2; width: 10px; transform: matrix(1, 0, 0, 1, 20, 30); translate: 20px 30px; clip-path: inset(5px)"></p>')
    expect(@session.evaluate_script(<<~JS)).to eq(['matrix(1, 0, 0, 1, 20, 30)', '10px', '20px 30px', 'inset(5px)'])
      ['transform', 'width', 'translate', 'clip-path'].map(name => String(t.firstChild.computedStyleMap().get(name)))
    JS
  end
end
