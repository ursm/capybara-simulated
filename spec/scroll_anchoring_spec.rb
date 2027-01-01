# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSS Scroll Anchoring: a page scrolled away from its top keeps what it shows in place as content above it grows
# (scroll_anchoring.rs). The algorithm itself is held to css/css-scroll-anchoring in the WPT gate; these are the shapes a
# test suite meets — content that arrives above what a test scrolled to.
RSpec.describe 'scroll anchoring' do
  def page_app(body)
    html = "<!doctype html><html><head><meta charset=utf-8><style>body { margin: 0; height: 4000px } .row { height: 100px }</style></head><body>#{body}</body></html>"
    ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
  end

  def top_of(session, selector)
    session.evaluate_script("document.querySelector('#{selector}').getBoundingClientRect().top")
  end

  # Avo's lazy turbo frame: a test scrolls to a frame below it, and the frame above loads and grows after. Chrome keeps
  # the one scrolled to where it was; without anchoring it was pushed down out of the viewport.
  it 'keeps what was scrolled to in place as content above it arrives' do
    s = simulated_session(page_app(<<~HTML))
      <div id="lazy" class="row"></div>
      <div class="row"></div>
      <div id="target" class="row">target</div>
      <script>
        setTimeout(() => { document.getElementById('lazy').style.height = '900px'; }, 200);
      </script>
    HTML
    s.visit '/'
    s.scroll_to(s.find('#target'))
    before = top_of(s, '#target')

    s.driver.browser.advance_virtual_clock_ms(300)

    expect(top_of(s, '#target')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(200 + 800)
  end

  # An adjustment is a scroll (§2.2): `scroll` fires at the viewport, and `scrollend` after it (Chrome 159, Firefox 162).
  # Made by the layout that moved the anchor, which a geometry read runs: the read sees the offset adjusted, and the next
  # rendering update fires the events.
  it 'fires scroll and scrollend for an adjustment' do
    s = simulated_session(page_app(<<~HTML))
      <div id="a" class="row"></div>
      <div class="row"></div>
      <script>
        window.seen = [];
        addEventListener('scroll', () => seen.push('scroll ' + scrollY));
        addEventListener('scrollend', () => seen.push('scrollend ' + scrollY));
      </script>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.driver.browser.advance_virtual_clock_ms(100)
    s.execute_script("seen.length = 0; document.getElementById('a').style.height = '200px'")
    expect(s.evaluate_script('window.scrollY')).to eq(250)

    s.driver.browser.advance_virtual_clock_ms(100)

    expect(s.evaluate_script('seen')).to eq(['scroll 250', 'scrollend 250'])
  end

  # …which makes the adjustment itself where nothing reads the page: told of in the next (Chrome 159, Firefox 162).
  it 'adjusts in the rendering update where no script reads the page' do
    s = simulated_session(page_app(<<~HTML))
      <div id="a" class="row"></div>
      <div class="row"></div>
      <script>
        window.seen = [];
        for (const type of ['scroll', 'scrollend']) addEventListener(type, () => seen.push(type));
        const frames = (left) => requestAnimationFrame(() => { seen.push('frame'); if (left > 1) frames(left - 1); });
      </script>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.driver.browser.advance_virtual_clock_ms(100)
    s.execute_script("seen.length = 0; document.getElementById('a').style.height = '200px'; frames(3)")
    s.driver.browser.advance_virtual_clock_ms(100)

    expect(s.evaluate_script('seen')).to eq(%w[frame scroll scrollend frame frame])
  end

  # …and one taken back before it was told of is none (Chrome 159; Firefox 162 fires both, and stops anchoring after a few in a
  # row): a listener that measures a box above the anchor is not called for it at every frame.
  it 'tells nothing of an adjustment undone in the same frame' do
    s = simulated_session(page_app(<<~HTML))
      <div class="row"></div>
      <div id="a" style="height:60px;display:none"></div>
      <div id="b" class="row"></div>
      <div class="row"></div>
      <script>
        window.told = 0;
        const measure = () => { a.style.display = 'block'; b.offsetTop; a.style.display = 'none'; };
        addEventListener('scroll', () => { if (++told < 20) measure(); });
      </script>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.driver.browser.advance_virtual_clock_ms(400)
    expect(s.evaluate_script('[told, scrollY]')).to eq([1, 150])

    s.execute_script('measure()')
    s.driver.browser.advance_virtual_clock_ms(100)
    expect(s.evaluate_script('[told, scrollY]')).to eq([1, 150])
  end

  # An anchor that stops generating a box — `display: none` — is out of the selection (§2.1): the next is selected, as
  # it was before the change, and kept in place. Chrome: the row after it stays at 100, `scrollY` 100.
  it 'selects the next anchor where the one kept goes display: none' do
    s = simulated_session(page_app(<<~HTML))
      <div class="row"></div><div class="row"></div><div id="r2" class="row"></div><div id="r3" class="row"></div>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 200)')
    before = top_of(s, '#r3')
    s.execute_script("document.getElementById('r2').style.display = 'none'")

    expect(top_of(s, '#r3')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(100)
  end

  # A focused editable element is a priority candidate, examined as any other (§2.1): content of it the page shows is the
  # anchor where the element is only partly in view, so a line inserted at the top of a tall editor keeps the one
  # scrolled to in place. Chrome: `scrollY` 400.
  it 'anchors to the content of a focused editor scrolled into' do
    paragraphs = ('a'..'m').map {|c| c == 'd' ? '<p id="p3">d</p>' : "<p>#{c}</p>" }.join
    s = simulated_session(page_app(<<~HTML))
      <style>p { height: 100px; margin: 0 }</style>
      <div id="ed" contenteditable>#{paragraphs}</div>
    HTML
    s.visit '/'
    s.execute_script("document.getElementById('ed').focus({preventScroll: true}); scrollTo(0, 300)")
    before = top_of(s, '#p3')
    s.execute_script("const p = document.createElement('p'); p.textContent = 'new'; document.getElementById('ed').prepend(p)")

    expect(top_of(s, '#p3')).to eq(before)
    expect(s.evaluate_script('window.scrollY')).to eq(400)
  end

  # `overflow-anchor: none` on the root opts the viewport out (§3): the content moves, the offset stays.
  it 'adjusts nothing where the page opts out' do
    s = simulated_session(page_app(<<~HTML))
      <style>html { overflow-anchor: none }</style>
      <div id="a" class="row"></div>
      <div id="b" class="row"></div>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 150)')
    s.execute_script("document.getElementById('a').style.height = '200px'")

    expect(s.evaluate_script('window.scrollY')).to eq(150)
  end

  # A transformed box is an anchor where it is drawn, not where it was laid out, and by as much as its transform moves too.
  # (Each the offset Chrome 158 and Firefox 146 scroll to from 100.)
  it 'takes a transformed box for where it is drawn' do
    rest = '<div style="height:500px"></div>'
    {
      # (…laid out above the scrollport, drawn in it)
      ['<div id="g" style="height:10px"></div><div style="height:40px;transform:translateY(60px)"></div><div id="h" style="height:20px"></div>', {g: 30, h: 50}] => 120,
      # (…laid out in it, drawn above)
      ['<div style="height:80px"></div><div id="g" style="height:40px;transform:translateY(-100%)"></div><div style="height:15px"></div>', {g: 80}] => 140,
      # (…moved by a percentage of what grew, and by half of what a halved box grew)
      ['<div style="height:80px"></div><div style="transform:translateY(50%)"><div style="height:30px"></div><div id="g" style="height:20px"></div></div>', {g: 80}] => 130,
      ["<div style=\"transform:scale(.5);transform-origin:0 0\"><div id=\"g\" style=\"height:40px\"></div><div style=\"height:140px\"></div><div style=\"height:50px\"></div>#{rest}</div>", {g: 80}] => 120
    }.each do |(content, heights), offset|
      s = simulated_session(page_app("<div id=\"s\" style=\"overflow:auto;width:200px;height:100px\">#{content}#{rest}</div>"))
      s.visit '/'
      s.execute_script('s.scrollTop = 100')
      s.execute_script(heights.map {|id, height| "#{id}.style.height = '#{height}px'" }.join(';'))
      expect(s.evaluate_script('s.scrollTop')).to eq(offset), content
    end
  end

  # A box that left the tree and came back is a new one, no anchor of what the page showed before (Chrome 159 and Firefox
  # 162, each figure): prepending the row the page is in the middle of scrolls it nowhere, and one put back where it was
  # leaves the next in view the anchor.
  it 'anchors to no box taken out and put back' do
    rows = (0..29).map {|i| "<div id=\"r#{i}\" class=\"row\"></div>" }.join
    {
      'document.body.prepend(r2)'                                                       => 250,
      "const row = r2; row.remove(); r1.after(row); r0.style.height = '130px'"          => 280,
      'const all = [...document.body.children]; document.body.replaceChildren(...all)' => 250,
      'document.body.append(r2)'                                                        => 150
    }.each do |change, offset|
      s = simulated_session(page_app(rows))
      s.visit '/'
      s.execute_script('scrollTo(0, 250)')
      s.execute_script(change)
      expect(s.evaluate_script('scrollY')).to eq(offset), change
    end
  end

  # An absolutely positioned or a fixed box is content of its containing block, not of the box around it, which is as tall
  # as its flow: out of view above, it is no anchor for one that hangs down from it, a header pinned to the viewport say
  # (Chrome 159, Firefox 162: 61, and 145).
  # (…30px of new content above while it is none: 250 in Chrome and Firefox)
  it 'anchors to nothing while the box is no scroll container' do
    s = simulated_session(page_app(%(<div id="s" style="overflow:auto;height:200px"><div class="row" id="first"></div>#{'<div class="row"></div>' * 9}</div>)))
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const box = document.getElementById('s');
        box.scrollTop = 250;
        box.style.overflow = 'visible';
        document.getElementById('first').style.height = '130px';
        box.scrollTop;
        box.style.overflow = 'auto';
        return box.scrollTop;
      })()
    JS
    expect(got).to eq(250)
  end

  it 'takes a box for no taller for what is positioned in it' do
    {
      '<header><div style="position:fixed;top:0;height:500px;width:50px"></div></header>'                                     => [60, 1, 61],
      '<div class="row"></div><div style="height:10px"><div style="position:absolute;height:900px;width:50px"></div></div>' => [120, 25, 145]
    }.each do |content, (from, grown, offset)|
      s = simulated_session(page_app("#{content}<div id=\"g\"></div><div style=\"height:3000px\"></div>"))
      s.visit '/'
      s.execute_script("scrollTo(0, #{from})")
      s.execute_script("g.style.height = '#{grown}px'")
      expect(s.evaluate_script('scrollY')).to eq(offset), content
    end
  end

  # …and an anchor all the same where nothing in the flow is one: examined as its containing block's content (Chrome 159,
  # Firefox 162: 130).
  it 'anchors to a positioned box in a box out of view' do
    s = simulated_session(page_app(<<~HTML))
      <style>body { height: 0 }</style>
      <div style="height:0"><div style="position:absolute;top:0;height:3000px;width:50px"><div id="g"></div><div class="row"></div><div class="row"></div></div></div>
    HTML
    s.visit '/'
    s.execute_script('scrollTo(0, 120)')
    s.execute_script("g.style.height = '10px'")

    expect(s.evaluate_script('scrollY')).to eq(130)
  end

  # A scroller in contents nobody sees is adjusted as they are shown, or as a script asks for the geometry of something in
  # them (Chrome 159; Firefox 162 moves nothing while they are closed either, but drops the adjustment).
  describe 'in a closed <details>' do
    let(:session) do
      simulated_session(page_app(<<~HTML)).tap {|s| s.visit '/' }
        <p id="beside">beside</p>
        <details id="d" open>
          <div id="s" style="height:100px;overflow:auto"><div id="a" class="row"></div><div class="row"></div><div class="row"></div></div>
        </details>
        <script>
          seen = [];
          for (const type of ['scroll', 'scrollend']) s.addEventListener(type, () => seen.push(type));
        </script>
      HTML
    end

    def step(script)
      session.execute_script(script)
      session.driver.browser.advance_virtual_clock_ms(100)
    end

    before do
      step 's.scrollTop = 150'
      step 'd.open = false'
      step "seen.length = 0; a.style.height = '130px'; beside.offsetTop"
      step "document.body.style.paddingTop = '10px'; beside.offsetTop"
      expect(session.evaluate_script('seen')).to eq([])
    end

    it 'waits until it is opened' do
      step 'd.open = true; beside.offsetTop'
      expect(session.evaluate_script('seen')).to eq(%w[scroll scrollend])
      expect(session.evaluate_script('s.scrollTop')).to eq(180)
    end

    it 'waits until something in it is read' do
      expect(session.evaluate_script('s.scrollTop')).to eq(180)
      step ''
      expect(session.evaluate_script('seen')).to eq(%w[scroll scrollend])
    end

    # Laid out once, as it opens, it has one change to its content: with a margin of the anchor's among it, none to adjust for.
    it 'leaves out an adjustment suppressed while it was closed' do
      step "s.children[1].style.marginTop = '5px'; beside.offsetTop"
      step "a.style.height = '150px'; beside.offsetTop"
      step 'd.open = true; beside.offsetTop'
      expect(session.evaluate_script('s.scrollTop')).to eq(150)
    end

    # …its anchor gone, by the next box of the layout last seen, by all that moved it since (Chrome 159).
    {
      'is gone'         => 's.children[1].remove()',
      'has no box'      => "s.children[1].style.display = 'none'",
      'goes to the end' => 's.append(s.children[1])'
    }.each do |what, change|
      it "goes by the next box where the anchor #{what}" do
        step change
        step 'd.open = true; beside.offsetTop'
        expect(session.evaluate_script('s.scrollTop')).to eq(80)
      end
    end

    # …whatever happened to that box and those after it since, one change at a time: the first box of what was last seen that is
    # there as it opens, by how far it is from where it was seen (Chrome 159).
    {
      'grew and is gone'                        => [["s.children[1].style.height = '150px'", 's.children[1].remove()'], 80],
      'is gone, and the box before it grew'     => [['s.children[1].remove()', "a.style.height = '150px'"], 100],
      'is there, the scroller gone for a while' => [["s.style.display = 'none'", "s.style.display = ''"], 180]
    }.each do |what, (changes, top)|
      it "goes by what was last seen where the anchor #{what}" do
        changes.each {|change| step "#{change}; beside.offsetTop" }
        step 'd.open = true; beside.offsetTop'
        expect(session.evaluate_script('s.scrollTop')).to eq(top)
      end
    end

    it 'is where it was after its content was gone and back' do
      step "s.style.overflowAnchor = 'none'; rows = [...s.children]; s.replaceChildren(); beside.offsetTop"
      step 's.append(...rows); beside.offsetTop'
      step 'd.open = true; beside.offsetTop'
      expect(session.evaluate_script('s.scrollTop')).to eq(150)
    end
  end

  # …several boxes gone one after the other, and others grown between (Chrome 159; Firefox 162 adjusts none of it, as above).
  it 'goes by the boxes last seen in contents skipped through several changes' do
    session = simulated_session(page_app(<<~HTML))
      <style>.row { height: 50px }</style>
      <div id="c"><div id="s" style="height:200px;overflow:auto">#{(1..12).map {|i| %(<div class="row" id="r#{i}"></div>) }.join}</div></div>
    HTML
    step = ->(script) {
      session.execute_script(script)
      session.driver.browser.advance_virtual_clock_ms(100)
    }
    {
      ["r5.style.height = '80px'", 'r5.remove()']                                              => 170,
      ['r5.remove()', 'r6.remove()']                                                           => 120,
      ["r1.style.height = '80px'", 'r5.remove()', "r2.style.height = '90px'", 'r6.remove()'] => 190
    }.each do |changes, top|
      session.visit '/'
      ['s.scrollTop = 220', "c.style.contentVisibility = 'hidden'", *changes, "c.style.contentVisibility = ''"].each(&step)
      expect(session.evaluate_script('s.scrollTop')).to eq(top), changes.join('; ')
    end
  end

  # …and one whose range its layout turned the other way has no offset left to adjust (Chrome 159, Firefox 162).
  it 'leaves a scroller of the other direction at its start' do
    session = simulated_session(page_app(<<~HTML))
      <div id="s" style="height:200px;overflow:auto;display:flex;flex-direction:column-reverse">
        #{'<div style="flex:none;height:50px"></div>' * 12}
      </div>
    HTML
    session.visit '/'
    ['s.scrollTop = -270', "s.style.display = 'block'"].each do |script|
      session.execute_script(script)
      session.driver.browser.advance_virtual_clock_ms(100)
    end
    expect(session.evaluate_script('s.scrollTop')).to eq(0)
  end

  # …nor does one moved back to where its content ends now keep the anchor it had: it selects another there (CSS Scroll
  # Anchoring 1 §2.1.1, "The scroll position of the scrolling box changes"; Firefox 162, where Chrome 159 keeps it: 290).
  it 'selects another anchor where its content ends' do
    session = simulated_session(page_app(<<~HTML))
      <style>.row { height: 50px }</style>
      <div id="s" style="height:200px;overflow:auto">#{(1..12).map {|i| %(<div class="row" id="r#{i}"></div>) }.join}</div>
    HTML
    session.visit '/'
    ['s.scrollTop = 350', 'r12.remove(); r11.remove(); r10.remove(); s.offsetTop', "r7.style.height = '90px'"].each do |script|
      session.execute_script(script)
      session.driver.browser.advance_virtual_clock_ms(100)
    end
    expect(session.evaluate_script('s.scrollTop')).to eq(250)
  end

  # …and in a `content-visibility: auto` box far away, by the rendering update that shows it: no script reads a thing.
  it 'adjusts a scroller as the page is scrolled to it' do
    session = simulated_session(page_app(<<~HTML))
      <p id="beside">beside</p>
      <div style="height:3000px"></div>
      <div style="content-visibility:auto;contain-intrinsic-size:auto 100px">
        <div id="s" style="height:100px;overflow:auto"><div id="a" class="row"></div><div class="row"></div><div class="row"></div></div>
      </div>
      <script>
        seen = [];
        for (const type of ['scroll', 'scrollend']) s.addEventListener(type, () => seen.push(type));
      </script>
    HTML
    session.visit '/'
    ['s.scrollTop = 150', "seen.length = 0; a.style.height = '130px'; beside.offsetTop", 'scrollTo(0, 3000)'].each do |script|
      expect(session.evaluate_script('seen')).to eq([])
      session.execute_script(script)
      session.driver.browser.advance_virtual_clock_ms(100)
      session.execute_script('seen.length = 0') if script.start_with?('s.')
    end
    expect(session.evaluate_script('seen')).to eq(%w[scroll scrollend])
    expect(session.evaluate_script('s.scrollTop')).to eq(180)
  end

  # (…Firefox 162 rests so after ten adjustments that come to nothing; Chrome 159 makes two in each frame, for ever: what it shows
  # is where the page was scrolled)
  it 'leaves a scroller to rest that a scroll-driven animation lays out by turns under it' do
    s = simulated_session(page_app(<<~HTML)).tap {|session| session.visit '/' }
      <style>
        @keyframes tall { 0%, 20% { height: 120px } 20.01%, 100% { height: 20px } }
        @keyframes low { 0%, 20% { height: 20px } 20.01%, 100% { height: 120px } }
        #s { width: 200px; height: 300px; overflow: auto }
        #above { animation: tall linear; animation-timeline: scroll() }
        #below { animation: low linear; animation-timeline: scroll() }
        #rows div { height: 20px }
      </style>
      <div id=s><div id=above></div><div id=rows></div><div id=below></div></div>
      <script>rows.innerHTML = '<div>row</div>'.repeat(150)</script>
    HTML
    browser = s.driver.browser
    frames  = ->(n) { n.times { browser.advance_virtual_clock_ms 16 } }
    state   = -> { s.evaluate_script('[s.scrollTop, above.offsetHeight]') }
    frames.(3)
    s.execute_script('s.scrollTop = 600')
    frames.(30)
    expect(browser.steps_pending?).to be(false)
    expect(state.call).to eq([600, 20])
    # (…until it is scrolled)
    s.execute_script('s.scrollTop = 1500')
    frames.(3)
    s.execute_script('rows.firstChild.style.height = "50px"')
    frames.(3)
    expect(state.call).to eq([1530, 20])
  end

  # (…Chrome's; Firefox counts them too, but for one more than half a second after the last)
  it 'anchors what a script lays out by turns for as long as it goes on' do
    s = simulated_session(page_app('<div id=row class=row></div><div class=row></div>')).tap {|session| session.visit '/' }
    s.execute_script('scrollTo(0, 150)')
    tops = Array.new(24) {|i|
      s.execute_script("row.style.height = '#{i.even? ? 50 : 100}px'")
      s.driver.browser.advance_virtual_clock_ms 16
      s.evaluate_script('scrollY')
    }
    expect(tops).to eq([100, 150] * 12)
  end

  # A text that starts above the scrollport is an anchor of its own, held by its first piece that is shown: §2.1 has an anchor be
  # "an element" or "an anonymous box", and Chrome 159 and Firefox 162 take the lines of a paragraph for one. Each `[page, what
  # grows, where it is scrolled to and then is]`.
  {
    'the line shown of a paragraph' => [
      '<div id=p>aaaaaaaaaa <span id=i>b</span> cccccccccc<br>dddddddddd<br><b>eeeeeeeeee</b> ffffffffff gggggggggg hhhhhhhhhh</div>',
      'i.textContent = "bbbbbb bbbbbb bbbb"', 90, 110
    ],

    'text beside a box that grows' => [
      '<div id=t></div><div style="display:contents">aaaa bbbbbbbbbb cccccccccc dddddddddd eeeeeeeeee ffffffffff</div>',
      't.style.height = "40px"', 30, 70
    ],

    'text in a box moved relatively' => [
      '<div><span>a</span><span id=r style="position:relative;top:0"> cccccccccc dddddddddd eeeeeeeeee ffffffffff</span></div>',
      'r.style.top = "40px"', 30, 30
    ]
  }.each do |what, (content, grows, from, to)|
    it "keeps in place #{what}" do
      s = simulated_session(page_app(%(<div id=s style="height:100px;overflow:auto;width:200px;font:20px/20px Ahem">#{content}<div style="height:500px"></div></div>)))
      s.visit '/'
      expect(s.evaluate_script("(() => { s.scrollTop = #{from}; s.scrollTop; #{grows}; return s.scrollTop; })()")).to eq(to)
    end
  end

  # …and a text emptied, or left with white space on no line, is an anchor no more: what comes after it is (Chrome 159, Firefox 162).
  ['', ' '].each do |left|
    it "goes on to the next anchor as a text is left #{left.inspect}" do
      s = simulated_session(page_app(<<~HTML))
        <div id=s style="height:60px;overflow:auto;width:200px;font:20px/20px Ahem"><p style="margin:0">aaaa</p>bb<p style="margin:0">cccc</p>dd<p style="margin:0">eeee</p>ff<p style="margin:0">gggg</p>hh<p style="margin:0">iiii</p>jj<p style="margin:0">kkkk</p></div>
      HTML
      s.visit '/'
      expect(s.evaluate_script("(() => { s.scrollTop = 65; s.scrollTop; s.childNodes[3].data = #{left.inspect}; return s.scrollTop; })()")).to eq(45)
    end
  end

  it 'keeps the line shown in place across a vertical scroller' do
    s = simulated_session(page_app(<<~HTML))
      <div id=s style="writing-mode:vertical-rl;overflow:auto;width:300px;height:300px">
        <div style="width:300px"></div>
        <div style="width:400px;font-size:16px;line-height:25px">
          <span id=more style="display:none">a<br>b<br>c<br>d<br></span>
          line<br>
        </div>
      </div>
    HTML
    s.visit '/'
    expect(s.evaluate_script('(() => { s.scrollLeft = -300; s.scrollLeft; more.style.display = "inline"; return s.scrollLeft; })()')).to eq(-400)
  end
end
