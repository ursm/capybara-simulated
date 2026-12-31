# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A page some box of which is scrolled is laid out in a rendering update for a change that may move the box (scroll_stirs.rs): one
# that moves none costs it nothing. A spinner or a toast is on many a page a test has scrolled, and waits on: laid out at every
# frame for it, one of 2000 rows took twenty times as long to wait a second. So it is of one with a box that skips its contents
# away from the viewport.
RSpec.describe 'the layouts of a scrolled page', engine_global: true do
  def page(body)
    html = %(<!DOCTYPE html><meta charset="utf-8"><title>page</title>#{body})
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # The layouts `script` costs in the second after it, frame by frame.
  def layouts(session, script)
    session.driver.browser.advance_virtual_clock_ms(100)
    session.execute_script(script)
    before = session.evaluate_script('RustyRacer.steps.layoutPasses()')
    60.times { session.driver.browser.advance_virtual_clock_ms(16) }
    session.evaluate_script('RustyRacer.steps.layoutPasses()') - before
  end

  def scrolled(at = 500)
    changing.tap {|session| session.execute_script("scrollTo(0, #{at})") }
  end

  # …or one with a box that skips its contents away from the viewport (content_visibility.rs), scrolled nowhere.
  def skipping = changing('<div style="content-visibility:auto">far</div>')

  def changing(rest = '')
    session = page(<<~HTML)
      <style>
        @keyframes spin { to { transform: rotate(360deg) } }
        @keyframes pulse { to { opacity: .2 } }
        @keyframes widen { to { width: 200px } }
        #toast { position: fixed; top: 0; right: 0; width: 100px }
      </style>
      <div id="spinner" style="width:20px;height:20px"></div>
      <div id="toast"></div>
      <i id="inline">x</i>
      <div id="contents" style="display:contents">x</div>
      <div id="rows">#{'<p>row</p>' * 100}</div>
      #{rest}
    HTML
    session.execute_script("window.tick = (step) => { let n = 0; setInterval(() => step(++n), 16) }")
    session
  end

  {
    'a spinner'                             => "spinner.style.animation = 'spin 1s linear infinite'",
    'one that is inline, and does not turn' => "inline.style.animation = 'spin 1s linear infinite'",
    'one that is no box'                    => "contents.style.animation = 'spin 1s linear infinite'",
    'an opacity pulse'                      => "spinner.style.animation = 'pulse 1s linear infinite'",
    'a tooltip'                             => 'tick((n) => { spinner.title = n })',
    'the title'                             => 'tick((n) => { document.title = `page ${n}` })',
    'the text of a toast'                   => 'tick((n) => { toast.textContent = `saved ${n}` })',
    'a toast that slides in'                => 'tick((n) => { toast.style.transform = `translateY(${n % 50}px)` })'
  }.each do |what, script|
    it "are none for #{what}" do
      expect([scrolled, skipping].map {|session| layouts(session, script) }).to eq([0, 0])
    end
  end

  it 'are made for what may move it' do
    ["spinner.style.animation = 'widen 1s linear infinite'", 'tick((n) => { rows.lastElementChild.textContent = n })'].each do |script|
      expect([scrolled, skipping].map {|session| layouts(session, script) }).to all(be > 5), script
    end
  end

  # (…a box translated is as far as the page scrolls: one back in it leaves the page past its end, and tells it so — Chrome 159,
  # Firefox 162)
  it 'are none for a box translated back into the page, which is scrolled back with it' do
    session = page('<div style="height:1000px"></div><div id="box" style="height:50px;width:50px;transform:translateY(2000px)"></div>')
    session.execute_script(<<~JS)
      window.seen = [];
      document.addEventListener('scroll', () => seen.push(document.documentElement.scrollHeight - innerHeight - scrollY));
      scrollTo(0, 1e6);
    JS
    ['translateY(1500px)', 'translateY(1000px)', 'none'].each do |transform|
      expect(layouts(session, "seen.length = 0; box.style.transform = '#{transform}'")).to eq(0)
      expect(session.evaluate_script('seen')).to eq([0]), transform
    end
  end

  # (…what is in the top layer is the page's to scroll to, unless it is fixed itself, and what is counted in a fixed box is read
  # after it: Chrome 159, Firefox 162 — which leaves the page as it was where a popover is hidden)
  describe 'in a fixed box' do
    def seen_of(session, script)
      session.execute_script('scrollTo(0, 1e6); document.querySelectorAll(\'.scroller\').forEach((s) => { s.scrollTop = 1e6 })')
      session.driver.browser.advance_virtual_clock_ms(100)
      session.execute_script("window.seen = []; document.addEventListener('scroll', (e) => seen.push(e.target.id ?? 'page'), true); #{script}")
      session.driver.browser.advance_virtual_clock_ms(100)
      session.evaluate_script('seen')
    end

    {
      'popover' => ['div popover', 'menu.showPopover()'],
      'dialog'  => ['dialog', 'menu.showModal()']
    }.each do |what, (tag, show)|
      {
        'shrinks'                      => "item.style.height = '1500px'",
        'is emptied'                   => 'menu.textContent = \'\'',
        'is hidden'                    => 'menu.popover ? menu.hidePopover() : menu.close()',
        'goes with the box it is in'   => 'header.style.display = \'none\'',
        'goes with what the box holds' => 'header.textContent = \'\''
      }.each do |how, script|
        it "a #{what} the page scrolls to tells the page, as it #{how}" do
          session = page(<<~HTML)
            <div style="height:1000px"></div>
            <div id="header" style="position:fixed;top:0">
              <#{tag} id="menu" style="position:absolute;inset:0 auto auto 0;max-height:none;margin:0"><div id="item" style="height:3000px"></div></#{tag.split.first}>
            </div>
          HTML
          session.execute_script(show)
          expect(seen_of(session, script)).to eq(['page'])
        end
      end
    end

    it 'a popover in a shadow tree does too' do
      session = page('<div style="height:1000px"></div><div id="host" style="position:fixed;top:0"></div>')
      session.execute_script(<<~JS)
        const root = host.attachShadow({mode: 'open'});
        root.innerHTML = '<div popover style="position:absolute;inset:0 auto auto 0"><p style="height:3000px"></p></div>';
        root.firstChild.showPopover();
        window.item = root.querySelector('p');
      JS
      expect(seen_of(session, "item.style.height = '1500px'")).to eq(['page'])
    end

    {
      'counter' => ['counter-reset: n', 'counter-increment: n 888', 'counter(n, lower-roman)'],
      'quote'   => ['quotes: "a" "b" "c c c c c c c c c c" "d"', '--quoted: yes', 'open-quote']
    }.each do |what, (body, item, content)|
      it "a #{what} is read by a scroller after it" do
        session = page(<<~HTML)
          <style>
            body { #{body} }
            .counts { #{item} }
            .counts::before, .reads::before { content: #{content} }
          </style>
          <div style="position:fixed;top:0"><b id="item" class="counts"></b></div>
          <div id="scroller" class="scroller" style="width:40px;height:100px;overflow:auto;overflow-wrap:anywhere">
            <span class="reads"></span><div style="height:100px"></div>
          </div>
        HTML
        expect(seen_of(session, "item.className = ''")).to eq(['scroller'])
      end
    end
  end

  # (…both engines clamp a scroller once those in it are; the adjustments are Chrome's order, Firefox's being none of the page's)
  it 'tells the scrollers it moves in the order of the page, whatever order they were scrolled in' do
    scroller = ->(id, inner = '') {
      %(<div id="#{id}" class="scroller" style="width:200px;height:200px;overflow:auto"><div class="top"></div>#{inner}<div class="end"></div></div>)
    }
    seen = ->(scroll, script) {
      session = page(<<~HTML)
        <style>.top { height: 10px } .end { height: 500px } .taller .top { height: 60px } .shorter .end { height: 300px }</style>
        #{scroller.('a', scroller.('inner'))}#{scroller.('b')}#{scroller.('c')}<div style="height:2000px"></div>
      HTML
      session.execute_script("for (const s of [c, inner, b, a]) s.scrollTop = #{scroll}")
      session.driver.browser.advance_virtual_clock_ms(100)
      session.execute_script("window.seen = []; document.addEventListener('scroll', (e) => seen.push(e.target.id), true); #{script}")
      session.driver.browser.advance_virtual_clock_ms(100)
      session.evaluate_script('seen')
    }
    expect(seen.('1e6', "document.body.className = 'shorter'")).to eq(%w[inner a b c])
    expect(seen.('100', "document.body.className = 'taller'")).to eq(%w[a inner b c])
  end

  it 'has a fixed box in one that has a transform from now on laid out in it' do
    session = page(<<~HTML)
      <div style="height:1000px"></div>
      <div id="around"><div style="position:fixed;top:3000px;width:10px;height:10px"></div></div>
    HTML
    session.execute_script('window.seen = []; document.addEventListener(\'scroll\', () => seen.push(scrollY)); scrollTo(0, 1e6)')
    session.driver.browser.advance_virtual_clock_ms(100)
    session.execute_script("around.style.transform = 'translateX(0)'")
    session.driver.browser.advance_virtual_clock_ms(100)
    session.execute_script('scrollTo(0, 1e6)')
    session.driver.browser.advance_virtual_clock_ms(100)
    session.execute_script("seen.length = 0; around.style.transform = ''")
    session.driver.browser.advance_virtual_clock_ms(100)
    expect(session.evaluate_script('seen.length')).to eq(1)
  end
end
