# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/engine_global'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# The customizable select, `appearance: base-select` (HTML §4.10.7 and §15.5.16; css-forms-1's `::picker()`,
# `::picker-icon` and `::checkmark`; pickers.rs). Chrome 159 ships it and Firefox 162 has it behind a pref, unfinished, so
# the text decides, and Chrome where that says nothing: every figure and every order of events here is Chrome's, measured
# with real input (CDP, 2026-12-26), but where a comment says otherwise. The ▾ of the `::picker-icon` is a glyph here, 12px
# wide, where Chrome draws a symbol 0.66em wide, 10.55px (as a list's marker: list_marker_symbol): widths a select's own
# is part of are held within 1.5px.
RSpec.describe 'a customizable select', :engine_global do
  options = '<option id=a>Apple<option id=b>Banana<option id=c disabled>Cherry<optgroup id=g label=G><option id=d>Date<option id=e>Elder</optgroup>'
  styles  = 'select, ::picker(select) { appearance: base-select }'
  types   = %w[pointerdown mousedown pointerup mouseup click focus blur input change keydown keypress keyup beforetoggle toggle submit]

  page = lambda {|body, css = ''|
    <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body { margin: 20px; font: 16px sans-serif } #{css}</style>
      <script>
        window.L = [];
        for (const type of #{types.to_json}) addEventListener(type, (e) => L.push(type + ':' + (e.target.id || e.target.localName || 'win')), true);
      </script>
      #{body}
    HTML
  }
  let(:css) { styles }
  let(:body) { "<button id=x>x</button><select id=s>#{options}</select><button id=y>y</button>" }
  let(:session) {
    html = page.call(body, css)
    simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/go' ? "went #{env['QUERY_STRING']}" : html]] }).tap {|s| s.visit '/' }
  }

  def js(script) = session.evaluate_script(script)
  def events = js('L.splice(0)').join(' ')
  # The page as shown, as it is between the commands of a WebDriver client.
  def shown = session.evaluate_async_script('requestAnimationFrame(() => setTimeout(arguments[0]))')
  def open?(id = 's') = js("#{id}.matches(':open')")
  def active = js('document.activeElement.id')
  def click(id) = session.find("##{id}").click
  def keys(*keys) = session.driver.send_keys(*keys)
  def rect(id) = js("(() => { const r = #{id}.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()")

  def expect_rect(id, *expected, within: 0.1)
    rect(id).zip(expected) {|got, want| expect(got).to be_within(within).of(want), "#{id}: #{rect(id)}, not #{expected}" }
  end

  # The mouse pressed, moved or released at an element's centre (`phase` 1 a move, 2 a press, 4 a release), or at a point.
  def mouse(phase, at)
    point = at.is_a?(Array) ? at.to_json : "(() => { const r = #{at}.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()"
    x, y = js(point)
    js("RustyRacer.steps.pointerAction(#{phase}, RustyRacer.steps.pointerTargetAt(null, #{x}, #{y}), #{x}, #{y}, 0, {}, 1)")
  end

  def press(at) = [1, 2, 4].each {|phase| mouse(phase, at) }

  describe 'its boxes' do
    let(:body) { "<select id=s>#{options}</select>" }

    it 'is a flex container of its option, with an icon, and has no box for its options while it is closed' do
      expect_rect 's', 20, 20, 77.47, 28, within: 1.5
      expect(js('getComputedStyle(s).display')).to eq('inline-flex')
      expect(js("getComputedStyle(s, '::picker(select)').display")).to eq('none')
      expect(js('a.getClientRects().length')).to eq(0)
      expect(js('a.checkVisibility()')).to be(false)
    end

    it 'shows its picker below it, its options boxes in that' do
      click 's'
      {a: 49, b: 73, c: 97, d: 139}.each {|id, y| expect_rect id, 21, y, 91.17, 24 }
      expect_rect 'g', 21, 121, 91.17, 66
      expect(js("getComputedStyle(s, '::picker(select)').width").to_f).to be_within(0.1).of(93.17)
      expect(js('[a, b].map((e) => getComputedStyle(e, "::checkmark").visibility)')).to eq(%w[visible hidden])
      expect(js('a.checkVisibility()')).to be(true)
      expect(js('[[60, 60], [60, 145], [60, 125], [300, 60]].map(([x, y]) => { const e = document.elementFromPoint(x, y); return e.id || e.localName; })')).to eq(%w[a d g html])
    end

    # (HTML: `:open` matches "select elements that are a drop-down box and whose drop-down boxes are open")
    it 'is open no more as it becomes a list box' do
      click 's'
      expect(js("s.matches(':open')")).to be(true)
      expect(js("(() => { s.size = 3; return s.matches(':open'); })()")).to be(false)
    end

    it 'has a legend in the place of a group\'s label' do
      js("g.insertAdjacentHTML('afterbegin', '<legend id=lg>Leg</legend>')")
      click 's'
      expect_rect 'lg', 21, 121, 91.17, 18
      expect_rect 'd', 21, 139, 91.17, 24
    end

    it 'keeps the page\'s own content before a group with a legend' do
      js("document.head.insertAdjacentHTML('beforeend', '<style>optgroup::before { content: \"mine\"; display: block; height: 40px }</style>')")
      js("g.insertAdjacentHTML('afterbegin', '<legend id=lg>Leg</legend>')")
      click 's'
      expect_rect 'lg', 21, 161, 91.17, 18
    end

    it 'keeps an empty option\'s place beside the icon' do
      js("s.innerHTML = '<option value=\"\">'")
      expect_rect 's', 20, 20, 36.55, 28, within: 1.5
    end

    it 'holds what a page puts in its button and its options' do
      js("s.innerHTML = '<button id=bt><span id=sp>pick</span></button><option id=a><svg id=im width=20 height=20></svg><span id=t>Text</span>'")
      expect(js('getComputedStyle(bt).display')).to eq('contents')
      expect_rect 'sp', 29, 25, 28.45, 18
      press 'sp'
      expect(open?).to be(true)
      expect_rect 'im', 49, 51, 20, 20
      press 't'
      expect(open?).to be(false)
      expect(events).to end_with('click:t')
    end

    it 'reads as a line of text of each option, whatever boxes are in one' do
      js("(a.innerHTML = '<span>*</span><span>Apple</span>', b.innerHTML = '<b>B</b> tail', [c, g].map((e) => e.remove()))")
      expect(js('s.innerText')).to eq("*Apple\nB tail")
      click 's'
      expect(js('[s.innerText, a.innerText, b.innerText]')).to eq(["*Apple\nB tail", '*Apple', 'B tail'])
    end

    it 'is not there with `display: contents`' do
      js("s.style.display = 'contents'")
      expect(js('getComputedStyle(s).display')).to eq('none')
    end

    it 'mirrors the option picked in its selectedcontent' do
      js("s.innerHTML = '<button><selectedcontent id=sc></selectedcontent></button><option id=a><b>Apple</b> x<option id=b><i>Banana</i>'")
      expect(js('sc.innerHTML')).to eq('<b>Apple</b> x')
      click 's'
      click 'b'
      expect(js('sc.innerHTML')).to eq('<i>Banana</i>')
      expect_rect 's', 20, 20, 91.72, 28, within: 1.5
    end

    it 'is no smaller than its content as a flex item, nor than 24px' do
      js("document.body.innerHTML = '<div style=\"display: flex; width: 60px\"><select id=s><option>Some option</select><p>longlonglong</p></div>'")
      expect_rect 's', 20, 20, 80.14, 50, within: 1.5
      js("s.style.minWidth = '24px'")
      expect(rect('s')[2]).to eq(24)
      js("document.body.innerHTML = '<style>#s::picker-icon { display: none }</style><select id=s></select>'")
      expect_rect 's', 20, 20, 24, 24
    end
  end

  describe 'the place of its picker' do
    let(:body) { '<button id=x>x</button><select id=s><option id=a>Apple<option id=b>Banana<option id=c disabled>Cherry</select>' }
    let(:css) { "#{styles} #s { position: absolute; left: var(--x); top: var(--y) } #x { display: none }" }

    def place(x, y, more = '')
      keys :escape
      js("s.style.cssText = '--x: #{x}px; --y: #{y}px; #{more}'")
      press 's'
    end

    before { session.current_window.resize_to 800, 600 }

    it 'is on the side of the select with more room, from its start edge or else its end' do
      place 300, 260
      expect_rect 'a', 301, 289, 91.17, 24
      place 300, 290
      expect_rect 'a', 301, 217, 91.17, 24
      place 20, 560
      expect_rect 'a', 21, 487, 91.17, 24
      place 720, 20, 'width: 80px'
      expect_rect 'a', 707.83, 49, 91.17, 24
    end

    it 'follows the writing mode' do
      place 300, 40, 'width: 80px; direction: rtl'
      expect_rect 'a', 287.83, 69, 91.17, 24
      place 300, 40, 'writing-mode: vertical-rl; height: 80px'
      expect(rect('a').first(2)).to eq([275, 41])
      place 300, 40, 'writing-mode: vertical-lr; height: 80px'
      expect(rect('a').first(2)).to eq([329, 41])
    end

    it 'is no taller than the room there is, and scrolls to the option focused' do
      js("s.innerHTML = Array.from({length: 60}, (_, i) => '<option id=o' + i + '>Option number ' + i).join('')")
      place 20, 20
      expect(js("getComputedStyle(s, '::picker(select)').height")).to eq('552px')
      keys :end
      expect(active).to eq('o59')
      expect(rect('o59')[1]).to eq(575)
      keys :home
      expect(rect('o0')[1]).to eq(49)
      keys :page_down
      expect([active, rect('o0')[1]]).to eq(['o21', 49])
      keys :page_down
      expect(active).to eq('o42')
    end

    it 'is at least as wide as the select, and has the insets and margins the page gives it' do
      place 20, 20, 'width: 200px'
      expect_rect 'a', 21, 49, 198, 24
      js("document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { min-width: 0; margin: 10px; top: 5px; left: 7px }</style>')")
      expect_rect 'a', 38, 64, 91.17, 24
    end

    it 'stays in the viewport where it fits on no side' do
      js("s.innerHTML = Array.from({length: 25}, (_, i) => '<option id=o' + i + '>Option number ' + i).join('')")
      js("document.head.insertAdjacentHTML('beforeend', '<style id=st>::picker(select) { max-block-size: none }</style>')")
      place 20, 300
      expect(rect('o0')[1]).to eq(1)
      js("st.textContent = '::picker(select) { height: 400px; max-block-size: none }'")
      place 20, 300
      expect(rect('o0')[1]).to eq(201)
    end

    it 'keeps the side it is on as the select moves, for as long as it fits there' do
      place 20, 20
      shown
      js("s.style.setProperty('--y', '320px')")
      expect(rect('a')[1]).to eq(349)
      shown
      js("s.style.setProperty('--y', '560px')")
      expect(rect('a')[1]).to eq(487)
    end

    it 'is there whatever the page has its display and position be' do
      place 300, 20
      js("document.head.insertAdjacentHTML('beforeend', '<style id=st>::picker(select) { position: static }</style>')")
      expect_rect 'a', 301, 49, 91.17, 24
      expect_rect 's', 300, 20, 77.47, 28, within: 1.5
      keys :escape
      js("(st.textContent = '::picker(select) { display: grid }', s.focus())")
      keys :enter
      expect_rect 'a', 301, 49, 91.17, 24
    end

    it 'goes with the select as the page scrolls' do
      js("document.body.style.height = '3000px'")
      place 20, 250
      expect(rect('a')[1]).to eq(279)
      js('scrollTo(0, 200)')
      expect(rect('a')[1]).to eq(79)
    end
  end

  describe 'the pointer' do
    it 'opens and closes the picker at the press, the focus going to the option picked and back' do
      press 's'
      expect(events).to eq('pointerdown:s mousedown:s focus:a pointerup:s mouseup:s click:s')
      expect(open?).to be(true)
      press 's'
      expect(events).to eq('pointerdown:s mousedown:s blur:a focus:s pointerup:s mouseup:s click:s')
      expect(open?).to be(false)
    end

    it 'picks an option at the release, and closes the picker, before the click' do
      press 's'
      events
      press 'b'
      expect(events).to eq('pointerdown:b mousedown:b blur:a focus:b pointerup:b mouseup:b input:s change:s blur:b focus:s click:b')
      expect([js('s.value'), open?, active]).to eq(['Banana', false, 's'])
      press 's'
      events
      press 'b'
      expect(events).to eq('pointerdown:b mousedown:b pointerup:b mouseup:b blur:b focus:s click:b')
    end

    it 'picks the option it is released on, wherever it was pressed' do
      mouse 1, 's'
      mouse 2, 's'
      mouse 1, 'b'
      mouse 4, 'b'
      expect(events).to eq('pointerdown:s mousedown:s focus:a pointerup:b mouseup:b input:s change:s blur:a focus:s click:s')
      expect(js('s.value')).to eq('Banana')
    end

    it 'leaves the picker open at a disabled option, a group\'s label and its own padding' do
      press 's'
      events
      press 'c'
      expect(events).to eq('pointerdown:c blur:a focus:s pointerup:c')
      press [70, 133]
      js("document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { padding: 20px }</style>')")
      press [js('s.getBoundingClientRect().x') + 10, 55]
      expect([open?, js('s.value')]).to eq([true, 'Apple'])
    end

    it 'picks nothing by the click that opened a picker over the select' do
      js("document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { margin-top: -30px }</style>')")
      press 's'
      expect([open?, active, js('s.value')]).to eq([true, 'a', 'Apple'])
      press 'b'
      expect([open?, js('s.value')]).to eq([false, 'Banana'])
    end

    it 'focuses the select it is pressed on, open with the focus elsewhere or a native one by then' do
      press 's'
      js('x.focus()')
      press 's'
      expect([open?, active]).to eq([false, 's'])
      js("(s.blur(), s.addEventListener('mousedown', () => { s.style.appearance = 'none'; }))")
      press 's'
      expect(active).to eq('s')
    end

    it 'does as a listener lets it' do
      js("s.addEventListener('mousedown', (e) => { if (e.target === s) e.preventDefault(); })")
      press 's'
      expect(open?).to be(false)
      js("(s.outerHTML = s.outerHTML, b.addEventListener('mouseup', (e) => e.preventDefault(), {once: true}))")
      press 's'
      press 'b'
      expect([open?, js('s.value')]).to eq([true, 'Apple'])
      press 'b'
      expect([open?, js('s.value')]).to eq([false, 'Banana'])
    end

    it 'closes the picker outside it, and leaves the focus there' do
      press 's'
      events
      press 'y'
      expect(events).to eq('pointerdown:y mousedown:y blur:a focus:y pointerup:y mouseup:y click:y')
      expect([open?, active]).to eq([false, 'y'])
    end

    it 'does nothing by a script\'s click, nor at a disabled select' do
      js('s.click()')
      expect(open?).to be(false)
      js('s.disabled = true')
      press 's'
      expect(open?).to be(false)
    end

    # (…HTML opens the picker at a mousedown or a keydown on the select alone, and the WPT holds a label to it:
    # select-mouse-behavior.html — Chrome opens it)
    it 'focuses the select at its label, and opens nothing' do
      js("s.insertAdjacentHTML('beforebegin', '<label id=l for=s>lab</label>')")
      press 'l'
      expect(events).to eq('pointerdown:l mousedown:l pointerup:l mouseup:l click:l focus:s click:s')
      expect(open?).to be(false)
    end

    it 'shows no ring at the option it focuses, but where the select had one' do
      ring = "document.querySelector(':focus-visible')?.id"
      press 's'
      expect(js(ring)).to be_nil
      keys :escape
      press 's'
      expect(js(ring)).to eq('a')
    end
  end

  describe 'the keyboard' do
    before do
      js('s.focus()')
      events
    end

    it 'opens the picker by Space, Enter and an arrow' do
      {space: 'keydown:s keypress:s', enter: 'keydown:s keypress:s', down: 'keydown:s', up: 'keydown:s', left: 'keydown:s', right: 'keydown:s'}.each do |key, first|
        keys key
        expect(events).to eq("#{first} blur:s focus:a keyup:a"), "#{key}"
        keys :escape
        expect(events).to eq('keydown:a blur:a focus:s keyup:s')
      end
      js("s.addEventListener('keydown', (e) => e.preventDefault(), {once: true})")
      keys :space
      expect(open?).to be(false)
    end

    it 'moves the focus among the options, and picks one' do
      keys :down
      events
      moves = {down: 'b', end: 'e', home: 'a', page_down: 'e', page_up: 'a', right: 'a', left: 'a', up: 'a'}
      seen  = moves.keys.map {|key|
        keys key
        active
      }
      expect(seen).to eq(moves.values)
      2.times { keys :down }
      expect([active, js('s.value')]).to eq(%w[d Apple])
      events
      keys :enter
      expect(events).to eq('keydown:d input:s change:s blur:d focus:s keyup:s')
      expect([js('s.value'), open?]).to eq(['Date', false])
    end

    it 'begins at the first option shown, the one selected being hidden' do
      ['hidden', 'style="visibility: hidden"'].each do |hidden|
        js("(s.innerHTML = '<option selected #{hidden}>Choose<option id=b>Banana<option id=d>Date', s.focus())")
        keys :enter
        expect(active).to eq('b')
        keys :down
        keys :enter
        expect(js('s.value')).to eq('Date')
      end
    end

    it 'finds an option by what is typed: focused in an open picker, picked by a closed one' do
      keys 'b'
      expect([js('s.value'), open?]).to eq(['Banana', false])
      keys :down
      keys 'd'
      expect([active, js('s.value')]).to eq(%w[d Banana])
      keys :space
      expect([js('s.value'), open?]).to eq(['Date', false])
    end

    it 'closes the picker by Tab, and goes no further' do
      keys :down
      events
      keys :tab
      expect(events).to eq('keydown:a blur:a focus:s keyup:s')
      expect(open?).to be(false)
      keys :tab
      expect(active).to eq('y')
    end

    it 'scrolls no page with a key at the last option' do
      js("document.body.style.height = '5000px'")
      keys :down
      keys :end
      2.times { keys :down }
      expect([active, js('scrollY')]).to eq(['e', 0])
    end

    it 'submits no form with Enter' do
      js("(s.outerHTML = '<form action=/go>' + s.outerHTML + '<button>go</button></form>', s.focus())")
      keys :enter
      expect([open?, session.current_path]).to eq([true, '/'])
    end
  end

  describe 'its state' do
    it 'opens by showPicker(), which takes a user\'s activation' do
      expect(js('(() => { try { s.showPicker(); } catch (e) { return e.name; } })()')).to eq('NotAllowedError')
      press 'y'
      js('s.showPicker()')
      expect([open?, active]).to eq([true, 'a'])
    end

    it 'closes as it is moved in the document' do
      ['document.body.append(s)', 'y.after(s)', "const p = document.createElement('p'), e = s; e.replaceWith(p); p.append(e)"].each do |move|
        session.visit '/'
        press 's'
        js("void (() => { #{move} })()")
        expect(open?).to be(false), move
        press 's'
        expect(open?).to be(true), move
      end
    end

    it 'closes as it is rendered another way' do
      ["s.style.appearance = 'none'", 's.multiple = true', "document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { appearance: none !important }</style>')"].each do |change|
        session.visit '/'
        press 's'
        js("void (#{change})")
        rect 's'
        expect(open?).to be(false), change
      end
    end

    it 'closes the popovers it is not in, and is closed before the dialog it is in' do
      js("(document.body.insertAdjacentHTML('beforeend', '<div popover id=p>p</div><dialog id=dg></dialog>'), p.showPopover())")
      press 's'
      expect(js("p.matches(':popover-open')")).to be(false)
      keys :escape
      js('(dg.append(s), dg.showModal())')
      press 's'
      keys :escape
      expect([open?, js('dg.open')]).to eq([false, true])
      keys :escape
      expect(js('dg.open')).to be(false)
    end

    it 'is styled by the picker\'s selectors' do
      js("document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { color: red } #s:open::picker(select) { color: green } ::picker(select):popover-open { opacity: 0.5 } #s:open::picker-icon { rotate: 180deg } option:checked::checkmark { color: blue }</style>')")
      style = "((s) => [s.color, s.opacity])(getComputedStyle(s, '::picker(select)'))"
      expect(js(style)).to eq(['rgb(255, 0, 0)', '1'])
      press 's'
      expect(js(style)).to eq(['rgb(0, 128, 0)', '0.5'])
      expect(js("[getComputedStyle(s, '::picker-icon').rotate, getComputedStyle(a, '::checkmark').color, getComputedStyle(b, '::checkmark').color]")).to eq(['180deg', 'rgb(0, 0, 255)', 'rgb(0, 128, 0)'])
      supported = ['::picker(select)', '::PICKER( select )', '::picker(select)::before', '::picker(select):hover', '::picker-icon', 'option::checkmark',
                   '::picker', '::picker(foo)', '::picker(select) option', '::picker(select).x', '::checkmark::before'].map {|s| js("CSS.supports('selector(#{s})')") }
      expect(supported).to eq([true] * 6 + [false] * 5)
    end

    # (…of css-forms-1's text: Chrome has `base-select` alone)
    it 'takes `appearance: base` too' do
      js("document.head.insertAdjacentHTML('beforeend', '<style>select, ::picker(select) { appearance: base }</style>')")
      expect(js('getComputedStyle(s).display')).to eq('inline-flex')
    end

    it 'shows no box of its own making to the page' do
      press 's'
      press 'd'
      js("addEventListener('click', (e) => { path = e.composedPath().map((n) => n.id || n.localName || n.nodeName || 'win').join(); })")
      press 's'
      press 'd'
      expect(js('path')).to eq('d,g,s,body,html,#document,win')
      expect(js('[a.assignedSlot, a.parentNode === s, s.shadowRoot, s.childNodes.length, a.getRootNode() === document, s.getAnimations().length]')).to eq([nil, true, nil, 4, true, 0])
    end

    it 'gives its base appearance to no select in it' do
      js("document.querySelector('style').textContent = '#s, #s::picker(select) { appearance: base-select }'")
      js("s.append(Object.assign(document.createElement('select'), {id: 'in', innerHTML: '<option id=io>x'}))")
      expect(js("[s, a, document.getElementById('in'), io].map((e) => getComputedStyle(e).display)")).to eq(%w[inline-flex flex inline-block block])
    end

    it 'is a native one where the select or its picker is not customizable' do
      js("document.head.insertAdjacentHTML('beforeend', '<style>::picker(select) { appearance: auto !important }</style>')")
      press 's'
      expect(js('a.getClientRects().length')).to eq(0)
      keys :down
      expect([js('s.value'), js('getComputedStyle(s).display')]).to eq(%w[Apple inline-flex])
    end
  end

  it 'is painted while its picker is open, as it is closed' do
    session.execute_script("s.style.background = 'rgb(0, 128, 0)'; s.style.outline = 'none'")
    x, y, width, height = rect('s')
    point   = [(x + width / 2).round, (y + height - 4).round]
    painted = -> { Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'page.png')))[*point].first(3) } }
    closed  = painted.call
    click 's'
    expect([open?, closed, painted.call]).to eq([true, [0, 128, 0], [0, 128, 0]])
  end

  describe 'to Capybara' do
    let(:body) { "<form action=/go><label for=s>Fruit</label><select id=s name=f>#{options}</select><button>Go</button></form>" }

    it 'is a select as any other' do
      expect(session).to have_select('Fruit', selected: 'Apple', options: %w[Apple Banana Cherry Date Elder])
      expect(session.find(:option, 'Banana')).to be_visible
      expect(session.find('#s').text).to eq("Apple\nBanana\nCherry\nDate\nElder")
      session.select 'Banana', from: 'Fruit'
      expect(events).to eq('pointerdown:s mousedown:s focus:s input:s change:s pointerup:s mouseup:s click:s')
      expect(session).to have_select('Fruit', selected: 'Banana')
      session.click_button 'Go'
      expect(session).to have_text('went f=Banana')
    end

    it 'has its options clicked in its open picker' do
      session.find('#s').click
      session.find(:option, 'Date').click
      expect([js('s.value'), open?]).to eq(['Date', false])
      session.find('#s').click
      session.select 'Elder', from: 'Fruit'
      expect([js('s.value'), open?]).to eq(['Elder', false])
      expect(session.find('#s').text).to eq(js('s.innerText'))
    end
  end

  # A `::picker(select)` is a drop-down's alone: of a list box, or of another element, it has no rule's style (Chrome;
  # Firefox, whose `getComputedStyle()` knows none, answers nothing).
  context 'with rules for every picker' do
    let(:css)  { '*::picker(select) { background-color: rgb(1, 2, 3) }' }
    let(:body) { '<select id=s></select><select id=l size=4></select><select id=m multiple></select><p id=p>' }

    it "has a picker's style of a drop-down alone" do
      expect(js("[s, l, m, p].map((e) => getComputedStyle(e, '::picker(select)').backgroundColor)")).to eq(['rgb(1, 2, 3)', *['rgba(0, 0, 0, 0)'] * 3])
    end
  end
end
