# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# A fieldset's rendered legend is laid over its block-start border (HTML §15.3.12): "the space allocated for the element's
# border on the block-start side is expected to be the element's 'border-block-start-width' or the rendered legend's
# margin box size in the fieldset's block-flow direction, whichever is greater", the legend's border box "centered over the
# border", the content — the anonymous fieldset content box, which has the fieldset's padding, its `overflow` and its
# flex or grid layout — after it. Before this the legend was a block of the content, below the border and the padding.
#
# Every figure is Chrome 159's and Firefox's alike, in 300px of 16px/22px monospace (fonts.conf), but where noted.
RSpec.describe 'a fieldset with a legend' do
  fieldset = 'margin:0;padding:4px;border:2px solid'
  legend   = 'padding:0;height:30px;width:60px'

  it 'gives its block-start border the room of the legend, or centres the legend on a wider one' do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 62], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};border-top-width:50px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 82], [6, 10, 60, 30], [6, 54, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};border:none;"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 60], [4, 0, 60, 30], [4, 34, 292, 22]],
      %(<fieldset class="m" style="#{fieldset}"><div class="m">x</div><legend class="m" style="#{legend}">l</legend></fieldset>) =>
        [[0, 0, 300, 62], [6, 34, 288, 22], [6, 0, 60, 30]],
      %(<fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend};margin-bottom:10px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 72], [6, 0, 60, 30], [6, 44, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};border-top-width:50px"><legend class="m" style="#{legend};margin-top:10px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 82], [6, 10, 60, 30], [6, 54, 288, 22]]
    )
  end

  # Firefox's figures, which are the text's: Chrome drops the margin before the legend, and leaves the first at 0 and the
  # next one's content 34 down.
  it "counts the legend's margins into that room" do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend};margin-top:10px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 72], [6, 10, 60, 30], [6, 44, 288, 22]],
      %(<fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend};margin-top:-10px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 52], [6, -10, 60, 30], [6, 24, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};border-top-width:50px"><legend class="m" style="#{legend};margin:15px 0">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 92], [6, 15, 60, 30], [6, 64, 288, 22]]
    )
  end

  # …and keeps it inside its margins on a border wide enough for the whole: centred where they leave it there, at the one
  # it would cross where not. (Firefox's figures again.)
  it 'holds a legend between its margins on a wide border' do
    wide = 'border:30px solid;margin:0'
    expect_boxes(
      %(<fieldset class="m" style="#{wide}"><legend class="m" style="margin:-15px 0;height:50px">L</legend>b</fieldset>) =>
        [[0, 0, 300, 98], [42, -10, 14, 50]],
      %(<fieldset class="m" style="#{wide}"><legend class="m" style="margin:-25px 0 -5px;height:50px">L</legend>b</fieldset>) =>
        [[0, 0, 300, 98], [42, -15, 14, 50]],
      %(<fieldset class="m" style="#{wide}"><legend class="m" style="margin:-30px 0 5px;height:50px">L</legend>b</fieldset>) =>
        [[0, 0, 300, 98], [42, -25, 14, 50]],
      '<fieldset class="m" style="border:2px solid;margin:0"><legend class="m" style="margin:-20px 0 -10px;height:22px">L</legend>b</fieldset>' =>
        [[0, 0, 300, 42], [14, -10, 14, 22]]
    )
  end

  it "takes what the legend rises past the border out of the fieldset's block size" do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset};height:100px"><legend class="m" style="#{legend}">l</legend><div class="m" style="height:100%">x</div></fieldset>) =>
        [[0, 0, 300, 112], [6, 0, 60, 30], [6, 34, 288, 72]],
      %(<fieldset class="m" style="#{fieldset};height:100px;box-sizing:border-box"><legend class="m" style="#{legend}">l</legend><div class="m" style="height:100%">x</div></fieldset>) =>
        [[0, 0, 300, 100], [6, 0, 60, 30], [6, 34, 288, 60]],
      %(<fieldset class="m" style="#{fieldset};height:10px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 40], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};min-height:100px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 112], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};max-height:20px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 40], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};contain:size"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 12], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<div class="m" style="display:flex;height:200px"><fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend}">l</legend><div class="m" style="height:50%">x</div></fieldset></div>) =>
        [[0, 0, 300, 200], [0, 0, 72, 200], [6, 0, 60, 30], [6, 34, 60, 80]]
    )
  end

  it 'is never shorter than its legend, as an item of a grid or a grid or flex container itself' do
    expect_boxes(
      %(<div class="m" style="display:grid"><fieldset class="m" style="#{fieldset};max-height:20px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset><div class="m">y</div></div>) =>
        [[0, 0, 300, 62], [0, 0, 300, 40], [6, 0, 60, 30], [6, 34, 288, 22], [0, 40, 300, 22]],
      %(<fieldset class="m" style="#{fieldset};display:grid;max-height:20px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 40], [6, 0, 60, 30], [6, 34, 288, 22]],
      %(<fieldset class="m" style="#{fieldset};display:flex;max-height:20px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 40], [6, 0, 60, 30], [6, 34, 10, 0]]
    )
  end

  # …but a flex column goes on from the main size it gave the fieldset, not from what the legend makes of it.
  it 'is followed in a flex column where its flexed size ends' do
    expect_boxes(
      '<div class="m" style="display:flex;flex-direction:column;height:300px"><fieldset class="m" style="flex:1;min-height:0"><legend class="m">Filters</legend><div>x</div></fieldset><div class="m" style="height:290px;flex:none">n</div></div>' =>
        [[0, 0, 300, 300], [2, 0, 296, 40], [16, 0, 71, 22], [0, 20, 300, 290]],
      '<div class="m" style="display:flex;flex-direction:column-reverse;height:300px"><fieldset class="m" style="flex:1;min-height:0"><legend class="m">Filters</legend><div>x</div></fieldset><div class="m" style="height:290px;flex:none">n</div></div>' =>
        [[0, 0, 300, 300], [2, 280, 296, 40], [16, 280, 71, 22], [0, -10, 300, 290]],
      '<div class="m" style="display:flex;flex-direction:column"><fieldset class="m" style="height:0"><legend class="m" style="height:50px">Filters</legend><div>x</div></fieldset><div class="m" style="height:290px;flex:none">n</div></div>' =>
        [[0, 0, 300, 310], [2, 0, 296, 68], [16, 0, 71, 50], [0, 20, 300, 290]],
      '<div class="m" style="display:flex;flex-direction:column;height:50px"><fieldset class="m" style="overflow:auto;margin:0"><legend>Name</legend>text here</fieldset><div class="m" style="flex:none;height:100px">next</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 40], [0, 20, 300, 100]],
      '<div class="m" style="display:flex;flex-direction:column;height:50px"><fieldset class="m" style="overflow:auto;margin:0;padding:20px;border:5px solid"><legend style="height:70px">Name</legend>text here</fieldset><div class="m" style="flex:none;height:100px">next</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 115], [0, 50, 300, 100]]
    )
  end

  it 'makes its intrinsic width that of the wider of the legend and the content, and sits the legend in its padding' do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset};width:fit-content"><legend class="m" style="#{legend};width:200px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 212, 62], [6, 0, 200, 30], [6, 34, 200, 22]],
      %(<fieldset class="m" style="#{fieldset};width:0"><legend class="m" style="#{legend};width:auto">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 22, 62], [6, 0, 10, 30], [6, 34, 10, 22]],
      %(<fieldset class="m" style="#{fieldset};padding:0 10%"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 54], [32, 0, 60, 30], [32, 30, 236, 22]],
      %(<fieldset class="m" style="#{fieldset};width:200px"><legend class="m" style="#{legend};margin-left:20px">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 212, 62], [26, 0, 60, 30], [6, 34, 200, 22]],
      %(<fieldset class="m" style="#{fieldset};direction:rtl"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 62], [234, 0, 60, 30], [6, 34, 288, 22]]
    )
  end

  it 'lays it over the border its writing mode starts at' do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset};writing-mode:vertical-rl;height:100px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 92, 112], [32, 6, 60, 30], [6, 6, 22, 100]],
      %(<fieldset class="m" style="#{fieldset};writing-mode:vertical-lr;height:100px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 92, 112], [0, 6, 60, 30], [64, 6, 22, 100]],
      %(<fieldset class="m" style="#{fieldset};writing-mode:vertical-rl;height:100px;width:100px"><legend class="m" style="#{legend}">l</legend><div class="m" style="width:50%">x</div></fieldset>) =>
        [[0, 0, 112, 112], [52, 6, 60, 30], [27, 6, 21, 100]]
    )
  end

  it 'breaks the lines of a vertical legend in the most the fieldset may be tall' do
    expect_boxes(
      '<fieldset class="m" style="max-height:60px;width:fit-content"><legend class="m" style="writing-mode:vertical-rl">bbb ccc ddd</legend>x</fieldset>' =>
        [[2, 0, 94, 80], [16, 0, 66, 60]]
    )
  end

  it 'lays its content out after the legend as a flex or grid container, and lines it up by its content' do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset};display:flex;height:100px"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset>) =>
        [[0, 0, 300, 112], [6, 0, 60, 30], [6, 34, 10, 72]],
      %(<fieldset class="m" style="#{fieldset};display:grid;height:100px;grid-template-rows:1fr 1fr"><legend class="m" style="#{legend}">l</legend><div class="m">x</div><div class="m">y</div></fieldset>) =>
        [[0, 0, 300, 112], [6, 0, 60, 30], [6, 34, 288, 36], [6, 70, 288, 36]],
      %(<div class="m" style="display:flex;align-items:baseline"><fieldset class="m" style="#{fieldset}"><legend class="m" style="#{legend}">l</legend><div class="m">x</div></fieldset><div class="m">y</div></div>) =>
        [[0, 0, 300, 62], [0, 0, 72, 62], [6, 0, 60, 30], [6, 34, 60, 22], [72, 34, 10, 22]]
    )
  end

  # (…the absolute box's Firefox's figures too: its containing block the padding box, inside the border's room)
  it 'places an out-of-flow box in the padding box inside that room' do
    expect_boxes(
      %(<fieldset class="m" style="#{fieldset};position:relative"><legend class="m" style="#{legend}">l</legend><div class="m" style="position:absolute;top:0;left:0">x</div></fieldset>) =>
        [[0, 0, 300, 40], [6, 0, 60, 30], [2, 30, 10, 22]]
    )
  end

  def visit(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0; font: 16px/22px monospace } fieldset { margin: 0 0 10px; padding: 4px; border: 2px solid; width: 200px; min-width: 0 } legend { padding: 0; height: 30px; width: 60px }</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  # `overflow` is the anonymous fieldset content box's: the legend is no part of what the fieldset scrolls or clips, nor
  # of how far it scrolls — a box inside it neither.
  it 'neither clips nor scrolls its legend' do
    s = visit(<<~HTML)
      <fieldset id="a" style="overflow:hidden;height:40px"><legend id="l"><i id="i" style="position:relative">leg</i></legend><div id="d" style="height:200px">x</div></fieldset>
      <fieldset id="b" style="overflow:auto"><legend style="width:400px">leg</legend><div>x</div></fieldset>
      <fieldset id="c" style="overflow:auto;height:80px;width:80px;writing-mode:vertical-rl"><legend id="m" style="width:30px;height:20px">leg</legend><div id="e" style="width:200px">x</div></fieldset>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const id   = (name) => document.getElementById(name);
        const from = (name, box) => { const r = id(name).getBoundingClientRect(), f = id(box).getBoundingClientRect(); return [r.x - f.x, r.y - f.y]; };
        const [a, b, c] = ['a', 'b', 'c'].map(id);
        const at = (x, y) => document.elementFromPoint(x, y).id;
        const hits = [at(10, 12), at(50, 20), at(10, 40)];
        a.scrollTop = 30; b.scrollLeft = 50; c.scrollLeft = -20;
        return {
          hits, scrolledHits: [at(10, 12), at(50, 20), at(10, 40)],
          a: [a.scrollTop, a.scrollHeight, from('l', 'a'), from('i', 'a')[0], from('d', 'a')],
          b: [b.scrollLeft, b.scrollWidth],
          c: [c.scrollLeft, from('m', 'c'), from('e', 'c')]
        };
      })()
    JS
    expect(got).to eq(
      'hits'         => ['i', 'l', 'd'],
      'scrolledHits' => ['i', 'l', 'd'],
      'a'            => [30, 208, [6, 0], 6, [6, 4]],
      'b'            => [0, 208],
      'c'            => [-20, [62, 6], [-122, 6]]
    )
  end

  # …and scrolling the legend into view scrolls what the fieldset is in, not the fieldset.
  it 'scrolls its legend into view by the boxes around it' do
    s = visit(<<~HTML)
      <div id="o" style="overflow:auto;height:100px;width:250px"><div style="height:300px"></div>
      <fieldset id="a" style="overflow:auto;height:60px"><legend id="l">leg</legend><div style="height:200px">x</div></fieldset><div style="height:300px"></div></div>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const [o, a, l] = ['o', 'a', 'l'].map((name) => document.getElementById(name));
        a.scrollTop = 50;
        l.scrollIntoView();
        return [o.scrollTop, a.scrollTop];
      })()
    JS
    expect(got).to eq([300, 50])
  end

  # What CSSOM reports is of the border it declares: `clientTop` is "the computed value of the 'border-top-width'
  # property" (CSSOM View §6), and an `offsetTop` is from inside that border. (Chrome's figures and Firefox's, but the
  # last fieldset's: one that scrolls has the client box of its content alone in Firefox, 30 / 60.)
  it 'reports its client box, its used height and the offsets in it from the border it declares' do
    s = visit(<<~HTML)
      <fieldset style="position:relative"><legend>leg</legend><div>x</div></fieldset>
      <fieldset style="position:relative;writing-mode:vertical-lr;height:100px;width:90px"><legend>leg</legend><div>x</div></fieldset>
      <fieldset style="position:relative;overflow:auto;height:80px"><legend>leg</legend><div>x</div></fieldset>
    HTML
    got = s.evaluate_script(<<~JS)
      [...document.querySelectorAll('fieldset')].map((f) => {
        const style = getComputedStyle(f), l = f.firstElementChild;
        return [f.clientLeft, f.clientTop, f.clientWidth, f.clientHeight, style.width, style.height, style.borderTopWidth, l.offsetLeft, l.offsetTop];
      })
    JS
    expect(got).to eq([
      [2, 2, 208, 58, '200px', '50px', '2px', 4, -2],
      [2, 2, 98, 108, '90px', '100px', '2px', -2, 4],
      [2, 2, 208, 88, '200px', '80px', '2px', 4, -2]
    ])
  end
  # Its scrolling area is at least the padding box inside the border it declares where it does not scroll, as Firefox has
  # it (Chrome: 30) — and where it does, the anonymous box of its content's (both).
  it 'reports the scrolling area of its content box, or its own' do
    s = visit(<<~HTML)
      <fieldset><legend>leg</legend><div>x</div></fieldset>
      <fieldset style="overflow:auto;height:80px"><legend>leg</legend><div>x</div></fieldset>
      <fieldset style="overflow:auto;height:80px"><legend>leg</legend><div style="height:200px">x</div></fieldset>
    HTML
    expect(s.evaluate_script('[...document.querySelectorAll("fieldset")].map((f) => [f.clientHeight, f.scrollHeight])')).to eq([[58, 58], [88, 60], [88, 208]])
  end

  # A sticky legend sticks to the scrollport around the fieldset, not to the fieldset it is no part of the content of, and
  # goes no further than the content box ends. Chrome's and Firefox's figures.
  it 'lets its legend stick to the scroller around it' do
    s = visit(<<~HTML)
      <fieldset id="f" style="overflow:auto;height:60px"><legend id="l" style="position:sticky;top:0">leg</legend><div style="height:200px">x</div></fieldset>
      <div style="height:2000px"></div>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const y = () => document.getElementById('l').getBoundingClientRect().y;
        document.getElementById('f').scrollTop = 20;
        return [0, 15, 60].map((to) => { scrollTo(0, to); return y(); });
      })()
    JS
    expect(got).to eq([0, 0, -24])
  end

  # …and a clip path's reference boxes are inside the border it declares. Chrome's and Firefox's figures.
  it 'clips to the padding box and the content box inside its declared border' do
    s = visit(<<~HTML)
      <fieldset id="a" style="height:40px;clip-path:inset(0) padding-box"><legend id="l">leg</legend></fieldset>
      <fieldset id="b" style="clip-path:inset(0) content-box"><legend id="m">leg</legend><div id="d">x</div></fieldset>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const hit = (box, y) => document.elementFromPoint(10, document.getElementById(box).getBoundingClientRect().y + y).id;
        return [1, 4, 20].map((y) => hit('a', y)).concat([4, 8, 20, 40].map((y) => hit('b', y)));
      })()
    JS
    expect(got).to eq(['', 'l', 'l', '', 'm', 'm', 'd'])
  end

  # The fieldset itself clips nothing, its content box does: as an intersection root it is its border box, what is in it
  # still clipped short of that. Chrome's and Firefox's figures.
  it 'is an intersection root of its border box' do
    s = visit('<fieldset id="f" style="overflow:auto;height:60px"><legend>leg</legend><div id="t" style="height:200px">x</div></fieldset>')
    s.execute_script(<<~JS)
      const rect = (r) => [r.x, r.y, r.width, r.height];
      new IntersectionObserver(([e]) => { window.seen = [rect(e.rootBounds), rect(e.intersectionRect)]; }, {root: document.getElementById('f')})
        .observe(document.getElementById('t'));
    JS
    s.find('#t')
    expect(s.evaluate_script('window.seen')).to eq([[0, 0, 212, 72], [6, 34, 200, 36]])
  end

  # …and its scroll is never anchored by the legend, which does not move with it. Chrome's and Firefox's figures.
  it 'anchors its scroll by its content alone' do
    s = visit(<<~HTML)
      <fieldset id="f" style="overflow:auto;height:100px"><legend style="position:relative;top:40px">leg</legend><div id="p" style="height:50px">x</div><div id="q" style="height:400px">y</div></fieldset>
    HTML
    s.execute_script(<<~JS)
      const f = document.getElementById('f');
      f.scrollTop = 60;
      requestAnimationFrame(() => requestAnimationFrame(() => { const p = document.getElementById('p'); p.style.height = '90px'; p.className = 'grown'; }));
    JS
    s.assert_selector('#p.grown')
    expect(s.evaluate_script("[document.getElementById('f').scrollTop, document.getElementById('q').getBoundingClientRect().y]")).to eq([100, 24])
  end
end
