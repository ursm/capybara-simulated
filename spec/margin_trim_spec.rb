require 'capybara/simulated'
require_relative 'support/session_teardown'

# `margin-trim` on a block container (css-box-4 §3.3): the margins next to the edges it names are none, those collapsed with
# them too. Chrome 159's figures but where it is said; Firefox 162 has no such property.
RSpec.describe 'margin-trim' do
  let(:style) do
    <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0;font:10px/20px sans-serif} #c{margin:7px 0} .m{margin:10px 0 20px} .n{margin:5px 0 30px} .f{float:left;width:9px;height:9px}</style>
    HTML
  end

  def session_of(body)
    simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["#{style}#{body}"]] }).tap {|s| s.visit '/' }
  end

  # Where each element of an id in a container of `trim` ends up: `[y, height]`, `z` the box after it.
  def places(trim, content, css = '', before: '')
    session_of(%(<div style="display:flow-root">#{before}<div id=c style="margin-trim:#{trim};#{css}">#{content}</div><div id=z>z</div></div>)).evaluate_script(<<~JS)
      Object.fromEntries([...document.querySelectorAll('[id]')].map((e) => { const r = e.getBoundingClientRect(); return [e.id, [r.y, r.height]]; }))
    JS
  end

  let(:text) { '<div id=b class=m>b</div>' }
  let(:empty) { '<div id=x class=m></div>' }

  it 'trims the first margin, the last, or both' do
    expect(places('none', text)).to eq('c' => [10, 20], 'b' => [10, 20], 'z' => [50, 20])
    expect(places('block', text)).to eq('c' => [7, 20], 'b' => [7, 20], 'z' => [34, 20])
    expect(places('block-start', text)).to eq('c' => [7, 20], 'b' => [7, 20], 'z' => [47, 20])
    expect(places('block-end', text)).to eq('c' => [10, 20], 'b' => [10, 20], 'z' => [37, 20])
    expect(places('block', text, 'border:1px solid')).to eq('c' => [7, 22], 'b' => [8, 20], 'z' => [36, 20])
    expect(places('block-end', text, 'display:flow-root')).to eq('c' => [7, 30], 'b' => [17, 20], 'z' => [44, 20])
  end

  it 'trims every margin collapsed with those, the empty boxes in the run at the edge' do
    tail = '<div id=y class=n></div>'
    expect(places('block', empty + text + tail)).to eq('c' => [7, 20], 'x' => [7, 0], 'b' => [7, 20], 'y' => [27, 0], 'z' => [34, 20])
    chain = %(<div id=p><div id=q>#{text}#{empty}</div>#{tail}</div>)
    expect(places('block-end', chain)).to eq('c' => [10, 20], 'p' => [10, 20], 'q' => [10, 20], 'b' => [10, 20], 'x' => [30, 0], 'y' => [30, 0], 'z' => [37, 20])
    expect(places('block-end', empty)).to eq('c' => [7, 0], 'x' => [7, 0], 'z' => [7, 20])
    expect(places('block-end', %(#{text}<span id=s><div id=q class=n>q</div></span>)).slice('q', 'z')).to eq('q' => [50, 20], 'z' => [77, 20])
  end

  it 'leaves the margins in a box with an edge of its own, and those beside text' do
    expect(places('block', %(<div id=p style="border:1px solid">#{text}#{empty}</div>))).to eq('c' => [7, 52], 'p' => [7, 52], 'b' => [18, 20], 'x' => [58, 0], 'z' => [66, 20])
    expect(places('block', "x#{text}x")).to eq('c' => [7, 90], 'b' => [37, 20], 'z' => [104, 20])
  end

  it 'places the floats of the trimmed run where it is, their own margins kept' do
    float = '<b id=f class=f style="margin:4px"></b>'
    expect(places('block-end', text + float)).to eq('c' => [10, 20], 'b' => [10, 20], 'f' => [34, 9], 'z' => [37, 20])
    expect(places('block', text + empty + float, 'display:flow-root')).to eq('c' => [7, 37], 'b' => [7, 20], 'x' => [27, 0], 'f' => [31, 9], 'z' => [51, 20])
  end

  def float(height, id = 'f') = %(<b id=#{id} style="float:left;width:20px;height:#{height}px"></b>)
  def line(margin) = %(<div id=t style="margin-bottom:#{margin}px">t</div>)

  let(:clearfix) { '<div id=k style="clear:both"></div>' }

  it 'places the floats in the boxes of the trimmed run where it is' do
    inside = line(20) + "<div id=p>#{float(30)}</div>"
    expect(places('block-end', inside)).to eq('c' => [7, 20], 't' => [7, 20], 'p' => [27, 0], 'f' => [27, 30], 'z' => [34, 20])
    expect(places('block-end', inside, 'display:flow-root')).to eq('c' => [7, 50], 't' => [7, 20], 'p' => [27, 0], 'f' => [27, 30], 'z' => [64, 20])
    expect(places('block-end', "<div id=p>#{line(20)}#{float(30)}</div>", 'display:flow-root')).to eq('c' => [7, 50], 'p' => [7, 20], 't' => [7, 20], 'f' => [27, 30], 'z' => [64, 20])
    expect(places('block-end', "#{line(20)}#{float(30)}<div id=p><div id=q></div></div>", 'display:flow-root')).to eq('c' => [7, 50], 't' => [7, 20], 'f' => [27, 30], 'p' => [27, 0], 'q' => [27, 0], 'z' => [64, 20])
    expect(places('block-end', "<div id=p>#{line(20)}#{empty}</div>#{float(12)}<div id=y class=m></div>")).to eq('c' => [7, 20], 'p' => [7, 20], 't' => [7, 20], 'x' => [27, 0], 'f' => [27, 12], 'y' => [27, 0], 'z' => [34, 20])
  end

  it 'clears the floats at the end, the margins above a clearance no part of the trimmed run' do
    expect(places('block-end', line(0) + float(12) + clearfix)).to eq('c' => [7, 32], 't' => [7, 20], 'f' => [27, 12], 'k' => [39, 0], 'z' => [46, 20])
    expect(places('block-end', line(20) + float(12) + clearfix)).to eq('c' => [7, 52], 't' => [7, 20], 'f' => [47, 12], 'k' => [59, 0], 'z' => [66, 20])
    expect(places('block-end', line(20) + "<div id=p>#{float(12)}#{clearfix}</div>")).to eq('c' => [7, 52], 't' => [7, 20], 'p' => [47, 12], 'f' => [47, 12], 'k' => [59, 0], 'z' => [66, 20])
    expect(places('block-end', "#{clearfix}<i id=o style='position:absolute'>o</i>", 'margin:0', before: float(50))).to eq('f' => [0, 50], 'c' => [0, 50], 'k' => [50, 0], 'o' => [50, 20], 'z' => [50, 20])
  end

  # (…where the draft decides: "margins adjacent to the box's specified edges are truncated to zero", and a clearance is of
  # what they leave. Chrome asks for it with the margins as declared, then takes them off the height: `c` is 35 tall for the
  # line's 15px one, and 0 for the clearfix's own 40px one, the clearfix at 42 and at 37)
  it 'asks for a clearance at the end without the trimmed margins' do
    expect(places('block-end', float(30) + line(5) + clearfix)).to eq('c' => [7, 30], 'f' => [7, 30], 't' => [7, 20], 'k' => [37, 0], 'z' => [44, 20])
    expect(places('block-end', float(30) + line(15) + clearfix)).to eq('c' => [7, 30], 'f' => [7, 30], 't' => [7, 20], 'k' => [37, 0], 'z' => [44, 20])
    expect(places('block-end', %(<style>#c::after{content:"";display:block;clear:both}</style>#{float(30)}#{line(15)}))).to eq('c' => [7, 30], 'f' => [7, 30], 't' => [7, 20], 'z' => [44, 20])
    expect(places('block-end', float(30) + '<div id=k style="clear:both;margin-top:40px"></div>')).to eq('c' => [7, 30], 'f' => [7, 30], 'k' => [37, 0], 'z' => [44, 20])
  end

  # (…the draft's: the clamped block's margin is the one next to the edge, `line_clamp_spec.rb`, whatever the clamp suppresses
  # after it. Chrome has a container that trims 0 tall where anything is suppressed)
  it 'trims the margin at a clamp point, the boxes after it suppressed' do
    clamp   = 'display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden'
    clamped = '<div id=b style="margin-bottom:20px">x<br>y</div>'
    expect(places('none', "#{clamped}<div id=q>q</div>", clamp).slice('c', 'z')).to eq('c' => [7, 60], 'z' => [74, 20])
    expect(places('block-end', clamped, clamp).slice('c', 'z')).to eq('c' => [7, 40], 'z' => [54, 20])
    expect(places('block-end', "#{clamped}<div id=q>q</div>", clamp).slice('c', 'z')).to eq('c' => [7, 40], 'z' => [54, 20])
    expect(places('none', %(<div id=p style="margin-trim:block-end">#{clamped}<div id=q></div></div><div id=u>u</div>), clamp).slice('c', 'p', 'z')).to eq('c' => [7, 40], 'p' => [7, 40], 'z' => [54, 20])
  end

  it 'trims the columns of a multi-column container as one flow' do
    heights = %w[none block block-start block-end].map {|trim| places(trim, text * 4, 'columns:2')['c'][1] }
    expect(heights).to eq([85, 70, 80, 75])
  end

  # (…as the CSSWG resolved, csswg-drafts#11506)
  it 'reports the margins as declared, and its value in the shortest form' do
    s = session_of(%(<div id=c style="margin-trim:block-end block-start">#{text}</div>))
    expect(s.evaluate_script('[getComputedStyle(b).marginTop, getComputedStyle(b).marginBottom, getComputedStyle(c).marginTrim, c.style.marginTrim, getComputedStyle(b).marginTrim]')).to eq(%w[10px 20px block block none])
    expect(s.evaluate_script("['inline', 'block inline-start', 'none block', 'block block-end'].map((v) => CSS.supports('margin-trim', v))")).to eq([false] * 4)
  end

  it 'trims again as the property comes and goes' do
    s = session_of(%(<div id=c>#{text}<div id=p>#{text.sub('id=b', 'id=q')}#{empty}</div></div><div id=z>z</div>))
    y = -> { s.evaluate_script("['x', 'z'].map((id) => document.getElementById(id).getBoundingClientRect().y)") }
    before = y.call
    s.execute_script("c.style.marginTrim = 'block'")
    expect(y.call).not_to eq(before)
    s.execute_script("c.style.marginTrim = ''")
    expect(y.call).to eq(before)
  end
end
