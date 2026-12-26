# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A transform moves the box a page can MEASURE. It does not move the element in flow — everything
# around it lays out as though it were where it started — but `getBoundingClientRect`,
# `getClientRects` and a hit test all see the transformed quad.
#
# The driver composed a correct matrix for the computed value and then never applied it: a
# `rotate(45deg)` 100×50 box measured 100×50 where Chrome measures 106.07 square, and a click just
# outside the rotated quad still landed on it. Every figure here is Chrome 151-measured.
RSpec.describe 'transform geometry' do
  def page_with(body)
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><html><head><style>
          body { margin: 0 }
          .b { position: absolute; left: 0; width: 100px; height: 50px; background: #ccc }
        </style></head><body>#{body}</body></html>
      HTML
    })
    session.visit '/'
    session
  end

  # `[x, y, width, height]`, rounded the way the battery reads them.
  def rect(session, id)
    session.evaluate_script(<<~JS)
      (function () {
        var r = document.getElementById(#{id.to_json}).getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map(function (n) { return Math.round(n * 100) / 100; });
      })()
    JS
  end

  it 'measures a translated box where it was moved to' do
    s = page_with('<div class=b id=t style="top:0;transform:translate(30px,40px)"></div>')
    expect(rect(s, 't')).to eq([30, 40, 100, 50])
  end

  # A percentage translation resolves against the element's OWN border box.
  it 'resolves a percentage translation against the box' do
    s = page_with('<div class=b id=t style="top:0;transform:translate(50%,100%)"></div>')
    expect(rect(s, 't')).to eq([50, 50, 100, 50])
  end

  # A scale and a rotation turn about the transform-origin — the centre by default.
  it 'measures a scaled box about its origin' do
    s = page_with('<div class=b id=a style="top:0;transform:scale(2)"></div>' \
                  '<div class=b id=b style="top:100px;transform:scale(2);transform-origin:0 0"></div>')
    expect(rect(s, 'a')).to eq([-50, -25, 200, 100])
    expect(rect(s, 'b')).to eq([0, 100, 200, 100])
  end

  # …and a rotated box measures the axis-aligned box its quad occupies.
  it 'measures the bounds a rotated quad occupies' do
    s = page_with('<div class=b id=a style="top:0;transform:rotate(45deg)"></div>' \
                  '<div class=b id=b style="top:100px;transform:rotate(90deg);transform-origin:0 0"></div>')
    expect(rect(s, 'a')).to eq([-3.03, -28.03, 106.07, 106.07])
    expect(rect(s, 'b')).to eq([-50, 100, 50, 100])
  end

  # An ancestor's transform applies to its descendants' boxes too, outermost last.
  it 'composes an ancestor transform' do
    s = page_with(<<~HTML)
      <div class=b id=p style="top:0;transform:scale(2);transform-origin:0 0">
        <div style="position:absolute;left:10px;top:5px;width:20px;height:10px" id=k></div>
      </div>
    HTML
    expect(rect(s, 'p')).to eq([0, 0, 200, 100])
    expect(rect(s, 'k')).to eq([20, 10, 40, 20])
  end

  # `transform-box` names the box a transform is about (css-transforms-1 §6): the content box, which `fill-box` is on a CSS
  # box, or the border box. The rects are Chrome 159's and Firefox 162's alike; the computed `transform-origin` and the
  # percentages of a `transform` Firefox's, "relative to the size of the reference box", where Chrome has the border box's.
  # (`perspective-origin` is from the border box's corner in both.)
  it 'transforms about the box transform-box names' do
    figures = lambda {|css|
      s = page_with(%(<div id=t style="width:100px;height:60px;padding:10px 20px 30px 40px;border:5px solid;border-left-width:15px;#{css}"></div>))
      [rect(s, 't'), s.evaluate_script('getComputedStyle(t).transformOrigin'), s.evaluate_script('getComputedStyle(t).transform')]
    }
    double = 'matrix(2, 0, 0, 2, 0, 0)'
    %w[content-box fill-box].each do |box|
      expect(figures["transform-box:#{box};transform:scale(2)"]).to eq([[-105, -45, 360, 220], '50px 30px', double])
      expect(figures["transform-box:#{box};transform:translate(50%,50%)"]).to eq([[50, 30, 180, 110], '50px 30px', 'matrix(1, 0, 0, 1, 50, 30)'])
      expect(figures["transform-box:#{box};translate:50% 50%"]).to eq([[50, 30, 180, 110], '50px 30px', 'none'])
      expect(figures["transform-box:#{box};transform:rotate(90deg);transform-origin:0 0"].first).to eq([-40, -40, 110, 180])
    end
    %w[border-box stroke-box view-box].each do |box|
      expect(figures["transform-box:#{box};transform:scale(2)"]).to eq([[-90, -55, 360, 220], '90px 55px', double])
      expect(figures["transform-box:#{box};transform:translate(50%,50%)"].first).to eq([90, 55, 180, 110])
    end
  end

  it 'hits a box where its transform-box has it' do
    s = page_with('<div id=t style="position:absolute;left:0;top:0;width:100px;height:60px;padding:10px 20px 30px 40px;border:5px solid;border-left-width:15px;transform:scale(.1);transform-box:content-box"></div>')
    hits = s.evaluate_script('[[104, 44], [111, 50], [93, 42], [105, 38], [85, 55]].map(([x, y]) => document.elementFromPoint(x, y) === t)')
    expect(hits).to eq([true, true, false, false, false])
  end

  # The INDIVIDUAL transform properties compose before `transform`, in the order css-transforms-2
  # gives them: translate, then rotate, then scale.
  it 'composes translate, rotate and scale before transform' do
    s = page_with('<div class=b id=a style="top:0;translate:10px;rotate:90deg;scale:2"></div>' \
                  '<div class=b id=b style="top:300px;translate:10px;transform:translateX(20px)"></div>')
    expect(rect(s, 'a')).to eq([10, -75, 100, 200])
    expect(rect(s, 'b')).to eq([30, 300, 100, 50])
  end

  # With no perspective in play a 3D rotation is a foreshortening of the other axis, which is what
  # the box on screen measures.
  it 'flattens a 3D rotation' do
    s = page_with('<div class=b id=a style="top:0;transform:rotateY(60deg)"></div>')
    expect(rect(s, 'a')).to eq([25, 0, 50, 50])
  end

  # A box turns about its origin WHERE THE SCROLLS CARRIED IT: the map is read off the box as the page shows it, so
  # it moves with every scroll above the box — not only with the next layout (Chrome 153).
  it 'measures a rotated box as it is scrolled' do
    s = page_with('<div id=sc style="overflow:auto;width:300px;height:150px"><div style="height:100px"></div>' \
                  '<div id=r style="width:100px;height:50px;transform:rotate(30deg)"></div>' \
                  '<div style="height:400px"></div></div><div style="height:3000px"></div>')
    expect(rect(s, 'r')).to eq([-5.8, 78.35, 111.6, 93.3])
    s.execute_script("document.getElementById('sc').scrollTop = 60")
    expect(rect(s, 'r')).to eq([-5.8, 18.35, 111.6, 93.3])
    s.execute_script('window.scrollTo(0, 25)')
    expect(rect(s, 'r')).to eq([-5.8, -6.65, 111.6, 93.3])
  end

  # A transform takes a transformed ancestor's map over its own, about its OWN origin — `rotate` included (Chrome 153).
  it 'composes an individual rotation under a scaled ancestor' do
    s = page_with('<div style="transform:scale(2);transform-origin:0 0;width:100px;height:30px;font:16px Arial">' \
                  '<span>inline</span><div id=k style="width:20px;height:5px;transform-origin:100% 0;rotate:90deg"></div></div>')
    expect(rect(s, 'k')).to eq([30, -4, 10, 40])
  end

  # …and what a turn and its undoing leave of a length is that length (in single precision: Chrome and Firefox).
  it 'measures a box turned there and back as it was laid out' do
    s = page_with('<div style="width:200px;height:100px;transform-style:preserve-3d;transform:rotateY(45deg)">' \
                  '<div id=k style="width:200px;height:100px;transform:rotateY(-45deg)"></div></div>')
    expect(s.evaluate_script('k.getBoundingClientRect().width')).to eq(200)
  end

  # A hit test asks whether the point is inside the transformed QUAD, not inside its bounds: a
  # point in the corner of a rotated square's bounding box is over whatever is behind it.
  it 'hit-tests through the transform' do
    s = page_with('<div class=b id=a style="top:100px;transform:rotate(45deg)"></div>')
    inside  = s.evaluate_script("(document.elementFromPoint(50, 125) || {}).id")
    corner  = s.evaluate_script("(document.elementFromPoint(6, 78) || {}).id")
    expect(inside).to eq('a')
    expect(corner).not_to eq('a')
  end

  # …and containment is half-open, as a browser hit-tests: the near edges belong to the box, the
  # far ones to whatever is behind it.
  it 'treats the far edges as outside' do
    s = page_with('<div class=b id=a style="top:0"></div>')
    expect(s.evaluate_script("(document.elementFromPoint(99.9, 25) || {}).id")).to eq('a')
    expect(s.evaluate_script("(document.elementFromPoint(100, 25) || {}).id")).not_to eq('a')
    expect(s.evaluate_script("(document.elementFromPoint(50, 50) || {}).id")).not_to eq('a')
    # (…of a box scaled by .2 too, which no binary number is: to where 10px / .2 ends, and no hair past it)
    s = page_with('<div id=k style="margin:50px;width:10px;height:10px;scale:.2"></div>')
    expect(s.evaluate_script('[[54, 54], [55, 55], [55, 56], [56, 55]].map(([x, y]) => document.elementFromPoint(x, y).id)')).to eq(['k', 'k', '', ''])
  end
  # …but the OFFSET box is the layout's, which no transform moves: a `rotate(45deg)` 100×50 box is still 100 wide and
  # 50 tall, at its flow position (Chrome: 0, 0, 100, 50 — where its client rect is 106.07 square).
  it 'leaves the offset box where layout put it' do
    s = page_with('<div class=b id=r style="top:0;transform:rotate(45deg)"></div>')
    expect(s.evaluate_script("(e => [e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight])(document.getElementById('r'))"))
      .to eq([0, 0, 100, 50])
  end
end
