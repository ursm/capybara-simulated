require 'capybara/simulated'
require_relative 'support/session_teardown'

# What the basic shapes take before their points (CSS Shapes 1 §3.1, CSS Shapes 2 §3): a fill rule and, a `polygon()`, the radius
# its corners are rounded by. The fill rule is Chrome 159's and Firefox 162's alike; `round` and a fill rule in an `offset-path` are the
# text's and Chrome's, Firefox having neither (2026-12-28).
RSpec.describe 'the arguments of a basic shape' do
  before do
    @session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0 } #t { width: 100px; height: 100px }</style><div id="t"></div>']] })
    @session.visit '/'
  end

  def specified(property, value)
    @session.evaluate_script("(t.style.cssText = '', t.style.setProperty('#{property}', '#{value}'), t.style.getPropertyValue('#{property}'))")
  end

  # Which of the points the pointer hits #t at.
  def hits(clip, points)
    points.select {|x, y| @session.evaluate_script("(t.style.cssText = 'clip-path: #{clip}', document.elementFromPoint(#{x}, #{y}) === t)") }
  end

  it 'parses a polygon\'s fill rule and radius' do
    {
      'polygon(round 5px, 0px 0px, 9px 0px, 9px 9px)'         => 'polygon(round 5px, 0px 0px, 9px 0px, 9px 9px)',
      'polygon(evenodd round 1em, 0px 0px, 9px 0px, 9px 9px)' => 'polygon(evenodd round 1em, 0px 0px, 9px 0px, 9px 9px)',
      'polygon(nonzero round 5px, 0px 0px, 9px 0px, 9px 9px)' => 'polygon(round 5px, 0px 0px, 9px 0px, 9px 9px)',
      'polygon(round 0px, 0px 0px, 9px 0px, 9px 9px)'         => 'polygon(0px 0px, 9px 0px, 9px 9px)',
      'polygon(round 5px evenodd, 0px 0px, 9px 0px)'          => '',
      'polygon(round 5px 0px 0px, 9px 0px)'                   => '',
      'polygon(round 5%, 0px 0px, 9px 0px)'                   => '',
      'polygon(round -5px, 0px 0px, 9px 0px)'                 => '',
      'polygon(round, 0px 0px, 9px 0px)'                      => '',
      'polygon(, 0px 0px, 9px 0px)'                           => ''
    }.each do |value, serialized|
      expect(specified('clip-path', value)).to eq(serialized), value
      expect(specified('offset-path', value)).to eq(serialized), value
    end
  end

  it 'takes a shape()\'s fill rule in an offset-path too, and no path()\'s' do
    shape = 'shape(evenodd from 0px 0px, line to 10px 10px)'
    expect(%w[clip-path offset-path].map {|property| specified(property, shape) }).to eq([shape, shape])
    expect(specified('offset-path', 'path(evenodd, "M0 0H9")')).to eq('')
  end

  it 'rounds the corners of a polygon' do
    square = '0 0, 100% 0, 100% 100%, 0 100%'
    points = [[2, 2], [8, 8], [50, 1], [97, 97], [50, 50]]
    expect(hits("polygon(#{square})", points)).to eq(points)
    # (…a quarter of a circle of 20px at each, which crosses the diagonal 5.86px in)
    expect(hits("polygon(round 20px, #{square})", points)).to eq([[8, 8], [50, 1], [50, 50]])
    # (…by no more than half of a side: a circle)
    expect(hits("polygon(round 900px, #{square})", points)).to eq([[50, 1], [50, 50]])
    # (…and of a side the author wrote twice nothing goes wrong)
    expect(hits("polygon(round 20px, 0 0, 0 0, 100% 0, 100% 100%, 0 100%)", [[50, 50]])).to eq([[50, 50]])
  end

  it 'computes and animates the radius' do
    expect(@session.evaluate_script(<<~JS)).to eq(['polygon(round 20px, 0px 0px, 9px 0px, 9px 9px)', 'polygon(round 15px, 0px 0px, 9px 0px, 9px 9px)'])
      (() => {
        t.style.cssText = 'font-size: 20px; clip-path: polygon(round 1em, 0px 0px, 9px 0px, 9px 9px)';
        const computed = getComputedStyle(t).clipPath;
        const animation = t.animate({clipPath: ['polygon(round 10px, 0px 0px, 9px 0px, 9px 9px)', 'polygon(round 20px, 0px 0px, 9px 0px, 9px 9px)']}, 1000);
        animation.pause();
        animation.currentTime = 500;
        const half = getComputedStyle(t).clipPath;
        animation.cancel();
        return [computed, half];
      })()
    JS
  end
end
