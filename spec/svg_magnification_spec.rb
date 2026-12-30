# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `currentScale` and `currentTranslate` magnify and pan an outermost `<svg>` (SVG 2 §5.13.2: "an additional transform applied to
# the SVG"): what is in it is drawn, measured and hit so, and its `getScreenCTM()` has it, its `getCTM()` not. The figures are
# Chrome's (159); Firefox (162) has the members, which move nothing.
RSpec.describe 'the magnification of an <svg>' do
  let(:session) {
    page = <<~HTML
      <!doctype html><meta charset=utf-8><body style="margin:0">
      <svg id=outer width=200 height=200 viewBox="0 0 100 100" style="display:block">
        <g transform="translate(5,5)"><rect id=rect x=10 y=10 width=20 height=20 /></g>
        <svg id=inner><circle id=circle r=5 cx=60 cy=60 /></svg>
      </svg>
      <script>
        const box = (el) => { const r = el.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; };
        const matrix = (m) => [m.a, m.b, m.c, m.d, m.e, m.f];
      </script>
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap { _1.visit '/' }
  }

  it 'scales its content from its corner, and moves it by px' do
    boxes = session.evaluate_script(<<~JS)
      (() => {
        const boxes = [box(rect)];
        outer.currentScale = 2;
        boxes.push(box(rect));
        outer.currentTranslate.x = 10;
        boxes.push(box(rect));
        outer.currentScale = 1;
        outer.currentTranslate.y = 5;
        boxes.push(box(rect));
        return boxes;
      })()
    JS
    expect(boxes).to eq([[30, 30, 40, 40], [60, 60, 80, 80], [70, 60, 80, 80], [40, 35, 40, 40]])
  end

  it "moves by the page's px whatever its zoom" do
    lefts = session.evaluate_script("(() => { outer.style.zoom = 2; const from = box(rect)[0]; outer.currentTranslate.x = 7; return [from, box(rect)[0]]; })()")
    expect(lefts).to eq([60, 67])
  end

  it 'is in the matrix to the screen, not in the one to the viewport' do
    matrices = session.evaluate_script('(() => { outer.currentScale = 2; return [matrix(rect.getScreenCTM()), matrix(rect.getCTM())]; })()')
    expect(matrices).to eq([[4, 0, 0, 4, 20, 20], [2, 0, 0, 2, 10, 10]])
  end

  it 'moves what a point hits' do
    hit = session.evaluate_script('(() => { outer.currentScale = 2; return [[35, 35], [130, 130]].map(([x, y]) => document.elementFromPoint(x, y).id); })()')
    expect(hit).to eq(%w[outer rect])
  end

  it 'does nothing to an inner <svg>' do
    inner = session.evaluate_script(<<~JS)
      (() => {
        const before = box(circle).join();
        inner.currentScale = 3;
        inner.currentTranslate.x = 9;
        return [inner.currentScale, box(circle).join() === before];
      })()
    JS
    expect(inner).to eq([1, true])
  end
end
