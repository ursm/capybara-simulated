# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/engine_global'
require_relative 'support/session_teardown'

# What a box skips (CSS Contain 2 §4) is laid out as something asks where it is, not before (content_visibility.rs,
# `RealmArena::ask_for_contents`): what that spares, and what it leaves as it was. Where a figure is a browser's, Chrome 159's
# and Firefox 162's, measured 2027-01-01.
RSpec.describe 'the layout of skipped contents' do
  def open_page(body)
    html    = "<!doctype html><meta charset=\"utf-8\"><body style=\"margin:0\">#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session
  end
  def frames(session)
    session.evaluate_async_script('const done = arguments[0]; let n = 4; const next = () => { n-- ? requestAnimationFrame(next) : setTimeout(done) }; next()')
  end

  describe 'of a hundred cards', :engine_global do
    # How many boxes the layouts of the page have walked so far: some 1,000 for all the cards.
    def walked(session)
      session.evaluate_script('globalThis.__dom.layoutMeasureCounts()[4]')
    end

    let(:session) {
      open_page(<<~HTML)
        <style>section { content-visibility: auto; contain-intrinsic-size: auto 200px }</style>
        #{(1..100).map {|k| "<section id=c#{k}><h2>Card #{k}</h2><p>Text <b>#{k}</b> in <i>several</i> boxes</p><ul><li>one</li><li>two</li><li>three</li></ul></section>" }.join}
      HTML
    }

    before { frames session }

    it 'is of none where only what the page shows is asked for' do
      reads = '[document.elementFromPoint(5, 30).localName, c90.offsetHeight, c90.scrollHeight, c90.innerText, document.documentElement.scrollHeight > 15_000]'
      expect(session.evaluate_script(reads)).to eq(['h2', 200, 200, '', true])
      expect(walked(session)).to be < 400
    end

    it 'is of the card a find or a script reads, not of them all' do
      expect(session.find('#c70 li:last-child', text: 'three')).to be_visible
      expect(session.evaluate_script('document.querySelector("#c80 b").getBoundingClientRect().width')).to be > 0
      expect(walked(session)).to be < 400
    end

    it 'is one with that of a card made since' do
      passes = -> { session.evaluate_script('RustyRacer.steps.layoutPasses()') }
      before = passes.call
      session.execute_script(<<~JS)
        for (let k = 0; k < 20; k++) {
          const card = document.body.appendChild(document.createElement('section'));
          card.innerHTML = '<b>text</b>';
          card.firstChild.getBoundingClientRect();
        }
      JS
      expect(passes.call - before).to be < 25
    end

    it 'is of all of them once many were read' do
      expect(session.evaluate_script('[...document.querySelectorAll("b")].every((b) => b.getBoundingClientRect().width > 0)')).to be(true)
      all = walked(session)
      expect(session.evaluate_script('[...document.querySelectorAll("li")].every((li) => li.offsetTop > 0)')).to be(true)
      expect(walked(session)).to eq(all)
    end
  end

  # Both browsers.
  it 'puts nothing in the scrollable overflow of the box, text and inline boxes too' do
    session = open_page(<<~HTML)
      <style>div { content-visibility: hidden }</style>
      <div id="a">text</div><div id="b"><input type="checkbox"></div><div id="c"><p>block</p></div>
    HTML
    expect(session.evaluate_script('[a, b, c].map((e) => e.scrollHeight)')).to eq([0, 0, 0])
  end

  # Chrome's; Firefox 162 has the first as `0px`, `0px` and `0px 0px`, both before and after.
  it 'gives a pseudo-element or a grid no used value of a box in them until they are laid out' do
    session = open_page(<<~HTML)
      <style>.s { content-visibility: hidden; width: 200px } #a::before { content: "b"; display: block; width: 50%; margin-left: 10% }</style>
      <div id="a" class="s"><i>text</i></div><div id="g" class="s" style="display:grid;grid-auto-rows:9px"><b>1</b><b>2</b></div>
    HTML
    values = '(() => { const before = getComputedStyle(a, "::before"); return [before.width, before.marginLeft, getComputedStyle(g).gridTemplateRows] })()'
    expect(session.evaluate_script(values)).to eq(%w[50% 10% none])
    session.execute_script('for (const e of document.querySelectorAll("i, b")) e.getBoundingClientRect()')
    expect(session.evaluate_script(values)).to eq(['100px', '20px', '9px 9px'])
  end

  # Firefox's; Chrome counts nothing skipped until it is measured, in one document or two.
  it 'puts in the reach of a scroller what it holds, one moved into a frame too' do
    session = open_page(<<~HTML)
      <iframe id="f" srcdoc="<!doctype html><body>"></iframe>
      <div id="x" style="content-visibility:hidden;overflow:auto;width:100px;height:50px"><div style="width:700px;height:300px"></div></div>
    HTML
    reach = '(() => { const e = x; const here = [e.scrollWidth, e.scrollHeight]; f.contentDocument.body.append(e); return [here, [e.scrollWidth, e.scrollHeight]] })()'
    expect(session.evaluate_script(reach)).to eq([[700, 300]] * 2)
  end

  # Chrome's 10, 360 and 360; Firefox's 300 for the first, no snap area there either.
  it 'snaps nothing to an area in them, until a script has measured it' do
    scroller = lambda {|id, style|
      "<div id=#{id} style=\"height:100px;overflow:auto;scroll-snap-type:y mandatory\"><div style=\"height:300px\"></div>" \
        "<div style=\"#{style};height:400px\"><div style=\"height:60px\"></div><div id=#{id}s style=\"scroll-snap-align:start;height:50px\">x</div></div></div>"
    }
    session = open_page(scroller.('a', 'content-visibility:hidden') + scroller.('b', '') + scroller.('c', 'content-visibility:hidden'))
    got     = session.evaluate_script('(() => { cs.getBoundingClientRect(); return [a, b, c].map((e) => { e.scrollTop = 10; return e.scrollTop }) })()')
    expect(got).to eq([10, 360, 360])
  end

  # Chrome's; Firefox asks for both as the page loads.
  it 'asks for a font used in them alone as they are laid out' do
    asked = []
    font  = File.binread(Dir[File.expand_path('fonts/**/*.ttf', __dir__)].min)
    page  = <<~HTML
      <!doctype html>
      <style>
        @font-face { font-family: shown; src: url(shown.ttf) }
        @font-face { font-family: skipped; src: url(skipped.ttf) }
      </style>
      <p style="font-family:shown">text</p><div style="content-visibility:hidden"><p id="p" style="font-family:skipped">text</p></div>
    HTML
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'

      asked << env['PATH_INFO']
      [200, {'content-type' => 'font/ttf'}, [font]]
    })
    session.visit '/'
    frames session
    expect(session.evaluate_script('[...document.fonts].map((face) => face.status)')).to eq(%w[loaded unloaded])
    session.execute_script('p.getBoundingClientRect()')
    frames session
    expect(asked).to eq(%w[/shown.ttf /skipped.ttf])
  end

  it 'is one of all of them, however deep they are nested, as it is asked for whole', :engine_global do
    session = open_page('<select id="s" size="3"><option>one<option>two</select><div id="d"></div>')
    session.execute_script(<<~JS)
      let at = d;
      for (let k = 0; k < 50; k++) {
        at = at.appendChild(document.createElement('div'));
        at.style.contentVisibility = 'hidden';
      }
      at.append('text');
    JS
    frames session
    passes = -> { session.evaluate_script('RustyRacer.steps.layoutPasses()') }
    before = passes.call
    session.find('#s').send_keys :down
    expect(passes.call - before).to be < 10
  end

  describe 'leaves as it was' do
    it 'a box of no size clipped away, whatever a box in it skips' do
      session = open_page(<<~HTML)
        <div style="height:50px;overflow:hidden">
          <div id="a" style="position:relative;top:100px;height:0"><div style="content-visibility:hidden"><p>text</p></div></div>
        </div>
      HTML
      expect(session).to have_no_css('#a', wait: 0)
    end

    it 'the place in the viewport of what the scroll is anchored to, in a box that becomes `auto`' do
      session = open_page('<div style="height:600px"></div><div id="a"><div id="h" style="height:120px;margin:16px 0">text</div></div><p>after</p><div style="height:3000px"></div>')
      session.execute_script('scrollTo(0, 640)')
      frames session
      session.execute_script("a.style.contentVisibility = 'auto'")
      frames session
      expect(session.evaluate_script('h.getBoundingClientRect().y')).to eq(-24)
    end
  end
end
