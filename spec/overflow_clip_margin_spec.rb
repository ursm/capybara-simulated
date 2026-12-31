require 'capybara/simulated'
require_relative 'support/session_teardown'

# `overflow-clip-margin` (CSS Overflow 3 §3.2): how far outside a box of `overflow: clip` — or of paint containment — its
# content shows, takes the pointer and is scrolled to. Chrome 158's and Firefox 146's figures alike, unless said.
RSpec.describe 'overflow-clip-margin' do
  def page_of(style, content = '<div id="k" style="width:300px;height:200px"></div>', around: '')
    html = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 }</style>" \
           "<div id=\"o\" style=\"#{around}\"><div id=\"s\" style=\"width:100px;height:60px;#{style}\">#{content}</div></div>"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # Whether `#k` is what each of `points` hits.
  def hits(session, *points)
    points.map {|x, y| session.evaluate_script("document.elementFromPoint(#{x}, #{y}) === k") }
  end

  it 'shows the content as far past the box it names' do
    across = [104, 112, 118, 124, 128].map {|x| [x, 12] }
    edged  = 'overflow:clip;padding:5px;border:3px solid;'
    expect(hits(page_of('overflow:clip;overflow-clip-margin:10px'), [105, 5], [115, 5])).to eq([true, false])
    expect(hits(page_of("#{edged}overflow-clip-margin:content-box 10px"), *across)).to eq([true, true, false, false, false])
    expect(hits(page_of("#{edged}overflow-clip-margin:border-box 10px"), *across)).to eq([true, true, true, true, false])
    expect(hits(page_of('contain:paint;overflow-clip-margin:10px'), [105, 5], [115, 5])).to eq([true, false])
  end

  it 'leaves a scroll container clipping at its padding box' do
    expect(hits(page_of('overflow:hidden;overflow-clip-margin:10px'), [95, 5], [105, 5])).to eq([true, false])
  end

  # (…Firefox's: Chrome heeds no margin of a box that clips in one axis, nor of a rounded one)
  it 'moves the edge of the one axis a box clips in, and the curve of a rounded one' do
    expect(hits(page_of('overflow-x:clip;overflow-clip-margin:10px'), [105, 5], [115, 5], [105, 75])).to eq([true, false, true])
    rounded = page_of('overflow:clip;overflow-clip-margin:10px;border-radius:20px', '<div id="k" style="width:300px;height:200px"></div>', around: 'padding:20px')
    expect(hits(rounded, [125, 50], [126, 72], [128, 88])).to eq([true, true, false])
  end

  it 'scrolls what is around the box to the content that shows' do
    scroller = 'overflow:auto;width:105px;height:80px'
    reach    = ->(content) { page_of('overflow:clip;overflow-clip-margin:10px', content, around: scroller).evaluate_script('[o.scrollWidth, o.scrollHeight]') }
    expect(reach['<div style="width:300px;height:20px"></div>']).to eq([110, 80])
    expect(reach['<div style="width:108px;height:20px"></div>']).to eq([108, 80])
  end

  # CSS Overflow 4 §3.1: `overflow` and `overflow-clip-margin` apply to replaced elements, which a host language's sheet
  # clips to their content box — Chrome's all of these, and an `<object>`; Firefox's an `img`, a `video` and a `canvas`.
  it 'is the content box of a replaced element, which the UA style sheet clips' do
    tags    = %w[img video canvas iframe embed]
    session = page_of('', tags.map {|tag| "<#{tag} class=r></#{tag}>" }.join + '<audio controls class=r></audio><object class=r></object>')
    styles  = session.evaluate_script('[...document.querySelectorAll(".r")].map((el) => [getComputedStyle(el).overflow, getComputedStyle(el).overflowClipMargin])')
    expect(styles).to eq([*[['clip', 'content-box']] * tags.size, *[['visible', '0px']] * 2])
  end

  # …and of an `<svg>`, whose `overflow: hidden` makes no scroll container — Chrome's, Firefox drawing a shape in its
  # padding — where it declares none: one it does declare is heeded as another box's.
  it "is an <svg>'s content box, unless it says another" do
    hits = ->(style) {
      session = page_of('', "<svg width=100 height=60 style=\"display:block;padding:10px;border:5px solid;#{style}\"><rect width=300 height=300 x=-50 y=-50 /></svg>")
      session.evaluate_script('[2, 7, 12, 17].map((x) => document.elementFromPoint(x, 30).localName)')
    }
    expect(hits['']).to eq(%w[svg svg svg rect])
    expect(hits['overflow-clip-margin:content-box 5px']).to eq(%w[svg svg rect rect])
    ['padding-box', '0px', 'initial'].each do |margin|
      expect(hits["overflow-clip-margin:#{margin}"]).to eq(%w[svg rect rect rect]), margin
    end
    expect(hits['overflow-clip-margin:border-box']).to eq(%w[rect rect rect rect])
  end
end
