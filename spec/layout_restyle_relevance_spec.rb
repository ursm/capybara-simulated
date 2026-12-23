require 'capybara/simulated'
require_relative 'support/session_teardown'

# A pass is left standing where nothing a layout reads moved, which the style engine tells it of: each value a layout, or
# what it leaves for the geometry, reads of a style is seen to change by a CLASS alone, between two reads of the geometry.
# Chrome's and Firefox's figures.
RSpec.describe 'a class that changes what a layout reads' do
  # What `read` gives before `.on` is put on `#t`, with it, and with it taken off.
  def toggled(style, body, read)
    page    = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0; font: 16px/20px Arial } #{style}</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    session.evaluate_script("['remove', 'add', 'remove'].map(step => { t.classList[step]('on'); return #{read} })")
  end

  scroller = '.s { overflow: auto; width: 100px; height: 100px } .s > * { height: 100px }'
  slides   = '<div class=s id=s><div></div><div id=t></div><div style="height:300px"></div></div>'

  it 'is seen in where a scroll snaps to' do
    to = '(s.scrollTop = 0, s.scrollTop = 80, s.scrollTop)'
    snaps = "#{scroller} .s { scroll-snap-type: y mandatory }"
    expect(toggled("#{snaps} .on { scroll-snap-align: start }", slides, to)).to eq([80, 100, 80])
    snaps << ' .s > #t { scroll-snap-align: start }'
    expect(toggled("#{snaps} .on { scroll-margin: 15px }", slides, to)).to eq([100, 85, 100])
    padded = slides.sub('id=t', 'class=a').sub('id=s', 'id=t')
    snaps  = "#{scroller} .s { scroll-snap-type: y mandatory } .a { scroll-snap-align: start }"
    expect(toggled("#{snaps} .on { scroll-padding: 10px }", padded, to.gsub('s.scroll', 't.scroll'))).to eq([100, 90, 100])
  end

  it 'is seen in what sticks, shows and is taken out' do
    inline = '<div class=s id=s><div style="height:20px"></div><div>a <span id=t>b</span></div><div style="height:300px"></div></div>'
    expect(toggled("#{scroller} .on { position: sticky; top: 0 }", inline, '(s.scrollTop = 40, Math.sign(t.getBoundingClientRect().y))')).to eq([-1, 0, -1])
    clip = '<div id=t style="width:50px;height:50px;overflow:clip"><p style="margin:0;width:90px;height:20px">'
    expect(toggled('.on { overflow-clip-margin: 20px }', clip, 'document.elementFromPoint(60, 10).localName')).to eq(%w[body p body])
    rows = '<table style="border-spacing:0"><tr id=t><td>a<tr><td>b</table>'
    expect(toggled('td { padding: 0 } .on { visibility: collapse }', rows, 'document.querySelector("table").offsetHeight')).to eq([40, 20, 40])
  end
end
