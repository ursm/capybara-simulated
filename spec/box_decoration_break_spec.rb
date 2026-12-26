require 'capybara/simulated'
require_relative 'support/session_teardown'

# `box-decoration-break: clone` on an inline box (CSS Break 3 §5.4.1): each line it is on has all its edges, which the line
# breaking makes room for. Chrome 159's and Firefox 162's figures alike but where one is named, in a font whose characters are
# 12px wide; `slice`, the initial value, beside it.
RSpec.describe 'box-decoration-break' do
  let(:text) { 'aa bbb ccc dddd ee ff' }

  def session_of(body)
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0} #host{font:20px/20px "Liberation Mono";width:120px} i{font-style:normal} .c{box-decoration-break:clone} .p{padding:0 6px 0 12px}</style>
      #{body}
    HTML
    simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # The `[x, width]` of each piece of `#id`, line by line.
  def pieces(session, id = 's')
    session.evaluate_script("[...document.getElementById('#{id}').getClientRects()].map((r) => [Math.round(r.x), Math.round(r.width)])")
  end

  def pieces_of(html, css = '') = pieces(session_of(%(<div id=host style="#{css}">#{html}</div>)))

  it 'has the edges of a cloned box on every line, and room for them' do
    expect(pieces_of(%(<span id=s class=p>#{text}</span>))).to eq([[0, 84], [0, 96], [0, 66]])
    expect(pieces_of(%(<span id=s class="c p">#{text}</span>))).to eq([[0, 90], [0, 114], [0, 78]])
    expect(pieces_of(%(<span id=s class=c style="margin:0 6px 0 12px">#{text}</span>))).to eq([[12, 72], [12, 96], [12, 60]])
    expect(pieces_of(%(<span id=s class=c style="border:solid;border-width:0 6px 0 12px">#{text}</span>))).to eq([[0, 90], [0, 114], [0, 78]])
    expect(pieces_of(%(<span id=s class=c style="padding:0 10%">#{text}</span>), 'width:122px')).to eq([[0, 96], [0, 120], [0, 84]])
    expect(pieces_of(%(aaaa bb<span id=s class="c p">b cc dddd</span>eee))).to eq([[84, 30], [0, 42], [0, 66]])
  end

  # (…a closing margin is on every line too, but the line keeps no room for it, but where the box closes: Firefox, and Chrome
  # but that it keeps none for a closing padding there either, where its first line is 126 wide)
  it 'keeps no room for a closing margin on the lines the box goes on after' do
    words = 'aa fffffff cc'
    expect(pieces_of(%(<span id=s class=c style="margin-right:20px">#{words}</span>), 'width:122px')).to eq([[0, 120], [0, 24]])
    expect(pieces_of(%(<span id=s class=c style="margin-left:20px">#{words}</span>), 'width:122px;direction:rtl')).to eq([[2, 120], [98, 24]])
    expect(pieces_of(%(<span id=s class=c style="margin-right:-12px">#{words}</span>), 'width:146px')).to eq([[0, 120], [0, 24]])
    expect(pieces_of(%(<span id=s class=c style="padding-right:6px;margin-right:30px">#{words}</span>), 'width:122px')).to eq([[0, 30], [0, 90], [0, 30]])
    expect(pieces_of(%(<span id=s class=c style="margin-right:20px">aa fffffff </span>ccc), 'width:122px')).to eq([[0, 120]])
  end

  it 'has them on the lines a forced break ends, and in the aligned width' do
    expect(pieces_of('<span id=s class="c p">aa<br>bb<br>cc</span>')).to eq([[0, 42], [0, 42], [0, 42]])
    expect(pieces_of("<span id=s class='c p'>aa\nbbb\nc</span>", 'white-space:pre')).to eq([[0, 42], [0, 54], [0, 30]])
    expect(pieces_of("<span id=s class='c p'>aa\n\nbb</span>", 'white-space:pre-line')).to eq([[0, 42], [0, 18], [0, 42]])
    expect(pieces_of(%(<span id=s class="c p">#{text}</span>), 'text-align:center')).to eq([[15, 90], [3, 114], [21, 78]])
    expect(pieces_of(%(<span id=s class="c p">#{text}</span>), 'direction:rtl')).to eq([[30, 90], [6, 114], [42, 78]])
  end

  it 'cuts a word in what the edges leave of the line' do
    expect(pieces_of('<span id=s class="c p">aaaaaaaaaaaaaaaa</span>', 'word-break:break-all')).to eq([[0, 114], [0, 114]])
    expect(pieces_of('<span id=s class="c p">aaaaaaaaaaaaaaaa</span>', 'overflow-wrap:anywhere')).to eq([[0, 114], [0, 114]])
    expect(pieces_of('<span id=s class="c p">aaaaaaa&shy;bbbbbbb</span>')).to eq([[0, 114], [0, 102]])
  end

  # (…Firefox's; Chrome makes no room for the outer box's edges, and its lines are 132 wide)
  it 'has the edges of each cloned box around the content' do
    s = session_of(%(<div id=host style="width:124px"><span id=s class="c p">a <i id=t class="c p">#{text}</i> zz</span></div>))
    expect(pieces(s)).to eq([[0, 84], [0, 120], [0, 120], [0, 96]])
    expect(pieces(s, 't')).to eq([[36, 42], [12, 102], [12, 102], [12, 42]])
  end

  it 'has them around a block in the box, and beside a float' do
    expect(pieces_of('<span id=s class="c p">aa<div>b</div>cc</span>')).to eq([[0, 42], [0, 120], [0, 42]])
    expect(pieces_of(%(<b style="float:left;width:30px;height:10px"></b><span id=s class="c p">#{text}</span>), 'width:124px')).to eq([[30, 90], [0, 114], [0, 78]])
  end

  # (…Chrome's of the cloned ones: Firefox measures a sliced box's edges, 42 and 60 at the least, and its lines overflow)
  it 'has them in the intrinsic widths' do
    widths = ->(html) {
      s = session_of(%(<div id=host style="width:min-content">#{html}</div>))
      s.evaluate_script(%w[min-content max-content].map {|w| "(host.style.width = '#{w}', Math.round(host.getBoundingClientRect().width))" }.join(',').prepend('[').concat(']'))
    }
    expect(widths['<span class="c p">aa bbb ccc</span>']).to eq([54, 138])
    expect(widths['<span class="c p">aaa<br>bbbbb<br>c</span>']).to eq([78, 78])
    # (…a closing edge after a space on the line of what is before it, an opening one with the wide character after it)
    expect(widths['<span class="p">aaa </span>bbbbbb']).to eq([72, 138])
    expect(widths['<span class="c p">aaa bbbb </span>cccccccc']).to eq([96, 222])
    expect(widths['日本<span class="p">語日本</span>語日本語']).to eq([32, 198])
    # (…and none on the line after a forced break the box closes at: Firefox's too)
    expect(widths['<span class=c style="padding:0 20px 0 3px">bbbb<br></span>acccc']).to eq([71, 71])
    expect(widths['<span class=c style="padding:0 20px 0 3px"><br></span>acccc']).to eq([60, 60])
  end

  # (…css-break-3 §5.4: "UAs should also apply box-decoration-break to control rendering at bidi-imposed breaks — i.e. when bidi
  # reordering causes an inline to split into non-contiguous fragments". Firefox's figures: Chrome slices the box there, 48 and
  # 42 of the first, whatever its value)
  it 'has them on each part the bidi reordering splits the box into' do
    parted = ->(box) { "aa <span id=s #{box}>bb אבג</span> דהו cc" }
    expect(pieces_of(parted['class=p'], 'width:360px')).to eq([[36, 48], [132, 42]])
    expect(pieces_of(parted['class="c p"'], 'width:360px')).to eq([[36, 54], [138, 54]])
    expect(pieces_of(parted['class=c style="margin:0 6px 0 12px"'], 'width:360px')).to eq([[48, 36], [150, 36]])
    expect(pieces_of(parted['class="c p"'], 'width:360px;text-align:right')).to eq([[168, 54], [270, 54]])
    expect(pieces_of('אבג <span id=s class="c p">דהו bb</span> cc אבג', 'width:360px;direction:rtl')).to eq([[246, 66], [168, 42]])
    # (…where its parts stand side by side it is not split: Firefox gives each run of one direction its edges all the same)
    expect(pieces_of('aa <span id=s class="c p">bb אבג</span> cc', 'width:360px').then {|all| [all.first[0], all.last.sum] }).to eq([36, 126])
  end

  it 'moves what is beside the parts by them, and has them of a box in the box too' do
    s = session_of(%(<div id=host style="width:360px">aa <span id=s class="c p"><i id=t class="c p">bb אבג</i></span> דהו <b id=u>cc</b></div>))
    expect(pieces(s)).to eq([[36, 72], [156, 72]])
    expect(pieces(s, 't')).to eq([[48, 54], [168, 54]])
    expect(pieces(s, 'u')).to eq([[240, 24]])
  end

  it 'lays its lines out again as the value changes' do
    s = session_of(%(<div id=host><span id=s class=p>#{text}</span></div>))
    expect(pieces(s).first).to eq([0, 84])
    s.execute_script("s.classList.add('c')")
    expect(pieces(s).first).to eq([0, 90])
  end

  # (…and of a closing edge that comes to less than nothing: what is before it has no more room for it; one that cancels its
  # own opening edge is there all the same)
  it 'places an edge of a negative margin' do
    expect(pieces_of('<span id=s style="margin-right:-6px">aaaa bbbbb</span>', 'width:118px')).to eq([[0, 48], [0, 60]])
    expect(pieces_of('aa <span id=s style="margin-left:-8px;border-left:8px solid">bb cc</span>')).to eq([[28, 68]])
    expect(pieces_of('aa <span id=s style="margin-left:-8px;border-left:8px solid"></span> cc')).to eq([[28, 8]])
  end
end
