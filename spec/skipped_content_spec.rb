# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/raster'
require 'tmpdir'

# SKIPPED content (CSS Contain 2 §4) — a `content-visibility: hidden` box's contents, a closed `<details>`'s but its
# summary — is laid out and measured as Chrome measures it, but neither painted nor hit.
RSpec.describe 'skipped content' do
  let(:page) {
    <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0">
      <div id=h style="content-visibility:hidden;width:200px;height:50px">
        <p id=p style="margin:0;width:120px;height:30px">x</p><img id=i width=100 height=50 style="width:30px">
      </div>
      <details><summary>sum</summary><p id=d style="width:70px;height:10px">y</p></details>
    HTML
  }

  # Chrome: [h 0 0 200 50], [p 0 0 120 30], [i 0 30 30 50] — and checkVisibility() false for both, though a driver's
  # displayedness asks nothing of it: Capybara finds `#p` through Selenium on Chrome 159 and Firefox 162.
  it "measures a content-visibility: hidden box's contents, which checkVisibility() denies" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['h', 'p', 'i'].map((id) => { const e = document.getElementById(id); const r = e.getBoundingClientRect(); return [id, r.x, r.y, r.width, r.height, e.checkVisibility()]; })
    JS
    expect(got).to eq([['h', 0, 0, 200, 50, true], ['p', 0, 0, 120, 30, false], ['i', 0, 30, 30, 50, false]])
    expect(session.evaluate_script("document.getElementById('i').width")).to eq(30)
    expect(session.has_css?('#p', wait: 0)).to be(true)
  end

  # What is skipped takes no room: size containment. [x, y, w, h] of each `.m`, Chrome's and Firefox's alike.
  it 'gives what it skips no room' do
    shapes = {
      '<details class=m><summary class=m>s</summary><p class=m>x</p></details>'                                    => [[0, 0, 300, 22], [0, 0, 300, 22], [0, 38, 300, 22]],
      '<details class=m open><summary class=m>s</summary><p class=m>x</p></details>'                               => [[0, 0, 300, 60], [0, 0, 300, 22], [0, 38, 300, 22]],
      '<details class=m><summary class=m>s</summary>text</details>'                                                => [[0, 0, 300, 22], [0, 0, 300, 22]],
      '<details class=m style="padding:3px"><summary class=m style="margin:4px">s</summary><p class=m>x</p></details>' => [[0, 0, 300, 36], [7, 7, 286, 22], [3, 49, 294, 22]],
      '<details class=m style="display:grid"><summary class=m>s</summary><p>x</p></details>'                       => [[0, 0, 300, 22], [0, 0, 300, 22]],
      # …its summary first wherever it is, and a line of the UA's own where it has none
      '<details class=m open><p class=m>x</p><summary class=m>s</summary></details>'                               => [[0, 0, 300, 60], [0, 38, 300, 22], [0, 0, 300, 22]],
      '<details class=m open><p class=m>x</p></details>'                                                           => [[0, 0, 300, 60], [0, 38, 300, 22]],
      '<details class=m>text</details>'                                                                            => [[0, 0, 300, 22]],
      '<div class=m style="content-visibility:hidden"><p class=m>x</p></div>'                                      => [[0, 0, 300, 0], [0, 16, 300, 22]],
      '<div class=m style="content-visibility:hidden;float:left;padding:2px">xxxx</div>'                           => [[0, 0, 4, 4]],
      '<div class=m style="content-visibility:hidden;display:inline-block"><p class=m>x</p></div>'                 => [[0, 17, 0, 0], [0, 33, 0, 22]],
      '<div class=m hidden=until-found>xxxx</div><div class=m>after</div>'                                         => [[0, 0, 300, 0], [0, 0, 300, 22]]
    }
    html    = '<!doctype html><meta charset="utf-8"><style>body { margin: 0 } section { width: 300px; font: 16px/22px monospace; overflow: hidden }</style>'
    html   += shapes.keys.map {|s| "<section>#{s}</section>" }.join
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'

    got = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('section')].map((s) => {
        const o = s.getBoundingClientRect();
        return [...s.querySelectorAll('.m')].map((m) => { const r = m.getBoundingClientRect(); return [r.x - o.x, r.y - o.y, r.width, r.height].map(Math.round); });
      })
    JS
    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  it 'scrolls to nothing it skips, and gives it its room as it opens' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset="utf-8"><body style="margin:0;font:16px/22px monospace">
      <div id="box" style="overflow:auto;width:80px;height:50px"><details id="d"><summary>s</summary><div style="width:300px;height:80px">x</div></details></div>
      <details id="menu"><summary>menu</summary><div style="height:300px">x</div></details>
    HTML
    session.visit '/'
    size = -> { session.evaluate_script('[box.scrollWidth, box.scrollHeight]') }
    expect(size.()).to eq([80, 50])
    session.execute_script('d.open = true')
    expect(size.()).to eq([300, 102])
    session.execute_script('d.open = false')
    expect(size.()).to eq([80, 50])
    # (…a click on its middle is on the summary, which opens it)
    session.find('#menu').click
    expect(session.evaluate_script('menu.open')).to be(true)
  end

  it 'neither hits nor paints skipped content' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    hits = session.evaluate_script(<<~JS)
      ['p', 'd'].map((id) => { const r = document.getElementById(id).getBoundingClientRect(); return document.elementFromPoint(r.x + 2, r.y + 2)?.id; })
    JS
    expect(hits).not_to include('p', 'd')
    # (…the skipped boxes painted nothing: their area, a black background each, stays white)
    session.execute_script("for (const id of ['p', 'd']) document.getElementById(id).style.background = 'black'")
    centres = session.evaluate_script(<<~JS)
      ['p', 'd'].map((id) => { const r = document.getElementById(id).getBoundingClientRect(); return [Math.round(r.x + r.width / 2), Math.round(r.y + r.height / 2)]; })
    JS
    Dir.mktmpdir do |dir|
      path = File.join(dir, 'shot.png')
      session.save_screenshot(path)
      raster = Raster.read(path)
      expect(centres.map {|x, y| raster[x, y].first(3) }).to eq([[255, 255, 255]] * 2)
    end
  end

  # A `<details>` lays its summary out apart from its contents, whatever is written first and whatever `display` either has;
  # and a box that skips its contents has no baseline of theirs.
  it 'lays the contents of a details out in a box of their own' do
    expect_boxes(
      '<details class=m open>xx <summary class=m>s</summary> yy</details>' => [[0, 0, 300, 44], [0, 0, 300, 22]],
      '<details class=m open><summary style="display:inline-block;width:20px;list-style:none" class=m></summary><b class=m>z</b></details>' => [[0, 0, 300, 44], [0, 17, 20, 0], [0, 22, 10, 22]],
      '<details class=m open><summary style="display:inline;list-style:none" class=m>s</summary>w <b class=m>z</b></details>' => [[0, 0, 300, 44], [0, 0, 10, 22], [19, 22, 10, 22]],
      '<style>.n::details-content{display:contents}</style><details class="m n" open><summary style="display:inline;list-style:none" class=m>s</summary>w <b class=m>z</b></details>' => [[0, 0, 300, 22], [0, 0, 10, 22], [29, 0, 10, 22]],
      '<details class=m open style="display:flex"><summary class=m style="list-style:none">s</summary><p class=m>x</p>y</details>' => [[0, 0, 300, 76], [0, 0, 10, 76], [10, 16, 10, 22]],
      '<details class=m style="display:flex"><summary class=m style="list-style:none">s</summary><p class=m>x</p>y</details>' => [[0, 0, 300, 22], [0, 0, 10, 22], [10, 16, 0, 22]],
      '<details class=m open style="display:grid;grid-template-columns:100px 100px"><summary class=m style="list-style:none">s</summary><p class=m>x</p><p class=m>y</p></details>' => [[0, 0, 300, 92], [0, 0, 100, 92], [100, 16, 100, 22], [100, 54, 100, 22]],
      '<details class=m style="float:left"><summary class=m style="list-style:none">s</summary><p class=m>xxxx</p></details>' => [[0, 0, 10, 22], [0, 0, 10, 22], [0, 38, 10, 22]],
      '<details style="display:contents"><summary class=m style="list-style:none">s</summary><b>z</b></details><i class=m>q</i>' => [[0, 0, 300, 22], [0, 22, 10, 22]],
      '<style>.b::before{content:"ab"}.b::after{content:"cd"}</style><details class="m b" open><summary class=m>s</summary><p class=m>x</p></details>' => [[0, 0, 300, 120], [0, 22, 300, 22], [0, 60, 300, 22]],
      'a<div class=m style="content-visibility:hidden;display:inline-block;width:20px;height:20px">x</div><i class=m>b</i>' => [[10, 0, 20, 20], [30, 3, 10, 22]],
      '<div style="display:flex;align-items:baseline"><div class=m style="content-visibility:hidden;width:20px;height:20px">x</div><i class=m>b</i></div>' => [[0, 0, 20, 20], [20, 3, 10, 22]],
      '<div style="display:flex;align-items:baseline"><div class=m style="width:20px"><div style="content-visibility:hidden">x</div>y</div><i class=m>b</i></div>' => [[0, 0, 20, 22], [20, 0, 10, 22]],
      '<img class=m width=30 height=20 style="content-visibility:hidden;vertical-align:top"><img class=m src=data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg== style="content-visibility:hidden">' => [[0, 0, 30, 20], [30, 17, 0, 0]],
      '<details class=m open style="display:grid">tt <p class=m></p></details>' => [[0, 0, 300, 60], [0, 60, 300, 0]],
      '<details class=m open style="display:grid"><p class=m></p><p class=m></p></details>' => [[0, 0, 300, 38], [0, 38, 300, 0], [0, 38, 300, 0]],
      '<div class=m style="display:grid;content-visibility:hidden"><div class=m>tt <p class=m></p><p class=m></p></div></div>' => [[0, 0, 300, 0], [0, 0, 300, 38], [0, 38, 300, 0], [0, 38, 300, 0]]
    )
  end

  # Chrome's, whatever has been measured in it; Firefox has the caret in the box.
  it 'has no line for a caret from a point beside it' do
    html    = '<!doctype html><meta charset="utf-8"><body style="margin:0"><section style="padding:40px"><div>line</div><div style="content-visibility:hidden;height:0"><textarea id="t">hidden</textarea></div></section>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    places = session.evaluate_script(<<~JS)
      (() => {
        const at     = () => { const p = document.caretPositionFromPoint(10, 90); return [p.offsetNode.nodeName, p.offset]; };
        const before = at();
        t.getBoundingClientRect();
        return [before, at()];
      })()
    JS
    expect(places).to eq([['#text', 4]] * 2)
  end
end
