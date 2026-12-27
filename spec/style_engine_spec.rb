# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# The style engine (stylo over the arena) restyles only what a change reached — the snapshots and hints its change
# hooks leave, the selector flags matching left on a parent, the elements whose state moved. Each example makes one
# kind of change and reads a value it moved; CSIM_STYLE_VERIFY holds every such restyle against styling the whole
# document again, and a read throws when the two differ.
RSpec.describe 'style engine invalidation', engine_global: true do
  around do |example|
    saved = ENV['CSIM_STYLE_VERIFY']
    ENV['CSIM_STYLE_VERIFY'] = '1'
    example.run
  ensure
    ENV['CSIM_STYLE_VERIFY'] = saved
  end

  CSS = <<~CSS
    div:has(> input:checked) { color: rgb(40, 41, 42); }
    li:nth-child(2 of .x) { color: rgb(43, 44, 45); }
    .on .kid { color: rgb(1, 2, 3); }
    #target { color: rgb(4, 5, 6); }
    li:nth-child(2) { color: rgb(7, 8, 9); }
    .a + .b { color: rgb(10, 11, 12); }
    p:empty { color: rgb(13, 14, 15); }
    input:checked + span { color: rgb(16, 17, 18); }
    x-el:state(big) { color: rgb(19, 20, 21); }
    x-el:state(big) + span { color: rgb(22, 23, 24); }
    .moved { color: rgb(25, 26, 27); }
    #box .moved { color: rgb(28, 29, 30); }
    li:first-child { font-style: italic; }
  CSS

  def visit(body, head: '', assets: {}, css: CSS)
    html = "<!DOCTYPE html><html><head>#{head}<style>#{css}</style></head><body>#{body}</body></html>"
    app = lambda {|env|
      css = assets[env['PATH_INFO']]
      css ? [200, {'content-type' => 'text/css'}, [css]] : [200, {'content-type' => 'text/html'}, [html]]
    }
    session = simulated_session(app)
    session.visit '/'
    session
  end

  def color(session, selector, script = nil)
    session.evaluate_script(<<~JS)
      (() => {
        getComputedStyle(document.body).color;
        #{script}
        return getComputedStyle(document.querySelector(#{selector.to_json})).color;
      })()
    JS
  end

  it 'restyles the descendants a class on an ancestor reaches' do
    s = visit('<div id="p"><span class="kid">k</span></div>')
    expect(color(s, '.kid', 'document.getElementById("p").className = "on";')).to eq('rgb(1, 2, 3)')
  end

  # What is SHOWN is the engine's to say (`__dom.styleShown`): a `display: none` anywhere up the flat tree, the element's
  # own `visibility`, and the UA's rules with them — a popover not showing is `display: none` (HTML §15.3.1), unless an
  # author rule displays it. An SVG `clipPath`, which SVG 2 Appendix A has `display: none !important`, is `inline` and
  # visible in Chrome and in Firefox. Both: false / false / true / false / true / true, then true / true.
  it 'answers what is shown off the engine' do
    s = visit('<div style="display:none"><p id="a">a</p></div><p id="b" style="visibility:hidden">b</p><p id="c">c</p>' \
              '<div id="pop" popover>p</div><div id="shown" popover style="display:block">s</div><svg><clipPath id="cp"/></svg>',
              css: '')
    got = s.evaluate_script("['a', 'b', 'c', 'pop', 'shown', 'cp'].map((id) => document.getElementById(id).checkVisibility({visibilityProperty: true}))")
    expect(got).to eq([false, false, true, false, true, true])
    s.execute_script("document.getElementById('pop').showPopover(); document.querySelector('div').style.display = 'block'")
    expect(s.evaluate_script("['a', 'pop'].map((id) => document.getElementById(id).checkVisibility({visibilityProperty: true}))")).to eq([true, true])
  end

  # …and whatever moves it: a state the element's OWN restyle does not reach — `:checked ~ .panel` restyles the sibling —
  # flipped there and BACK (the engine held the state against the one it had styled, and never updated it: the second
  # click read as no change), and a hover left; and an ancestor's `content-visibility: hidden` (`hidden=until-found`'s,
  # in the UA sheet) skips what is under it, though it is shown itself. Chrome and Firefox: true, false, true; false,
  # then true; true, false, true, false.
  it 'answers what is shown after a state flips back, and under skipped contents' do
    s = visit('<input type="checkbox" id="cb"><div class="panel" id="p">P</div>',
              css: '.panel { display: none } #cb:checked ~ .panel { display: block }')
    got = Array.new(3) do
      s.find('#cb').click
      s.evaluate_script("document.getElementById('p').checkVisibility()")
    end
    expect(got).to eq([true, false, true])

    s = visit('<div id="hov">h</div><div id="victim">v</div><div id="other">o</div>', css: '#hov:hover + #victim { display: none }')
    s.find('#hov').hover
    expect(s.evaluate_script("document.getElementById('victim').checkVisibility()")).to be(false)
    s.find('#other').hover
    expect(s.evaluate_script("document.getElementById('victim').checkVisibility()")).to be(true)

    s = visit('<div id="uf" hidden="until-found"><p id="ufp">x</p></div><div id="cv" style="content-visibility:hidden"><p id="cvp">y</p></div>',
              css: '')
    expect(s.evaluate_script("['uf', 'ufp', 'cv', 'cvp'].map((id) => document.getElementById(id).checkVisibility())")).to eq([true, false, true, false])

    # …only where the ancestor's box can take size containment, which is what `content-visibility` applies to (CSS
    # Contain 2 §3.1): a non-atomic inline, a table row, group or cell, a box-less `display: contents`, a `ruby` and its
    # internal boxes skip nothing; an inline-block does. Firefox: true × 4, false, true × 3 (Chrome skips under the cell).
    s = visit('<p><span class="h"><b id="spb">b</b></span></p><table><tbody class="h"><tr class="h"><td class="h"><i id="tdi">i</i></td></tr></tbody></table>' \
              '<div class="h" style="display:contents"><div id="dc">d</div></div><div class="h" style="display:table"><div id="tb">t</div></div>' \
              '<span class="h" style="display:inline-block"><b id="ibb">b</b></span>' \
              '<ruby class="h"><i id="rc">r</i><rt class="h"><i id="rti">t</i></rt></ruby><span class="h" style="display:ruby-base"><i id="rbi">b</i></span>',
              css: '.h { content-visibility: hidden }')
    got = s.evaluate_script("['spb', 'tdi', 'dc', 'tb', 'ibb', 'rc', 'rti', 'rbi'].map((id) => document.getElementById(id).checkVisibility())")
    expect(got).to eq([true, true, true, true, false, true, true, true])
  end

  # A page's text, its geometry and its generated content are the engine's to answer: a `display: none` / `visibility:
  # hidden` / `text-transform` / `white-space` / flex container read for the visible text, the `::before` / `::after` a box lays out, a table's anonymous cell, a `border` shorthand under a
  # border width, and a `<br>` a flex container holds, which still breaks its line. Chrome: the text below (as Capybara
  # normalises its `innerText`), 30.23 × 18, `"B"`, 3px, 36 and 31.
  it 'answers text, geometry and generated content' do
    s = visit(<<~HTML, css: <<~CSS)
      <div class="flex"><span>one</span><span>two</span></div>
      <p class="up">up <span class="hide">gone</span><span class="vis">vis</span></p>
      <p class="pre">a  b</p>
      <p><span id="g" class="gen" data-x="A" style="display:inline-block">g</span></p>
      <div id="fb" style="display:flex">a<br>b</div>
      <div id="t" style="display:table">stray</div>
      <div id="bd" class="bd">b</div>
    HTML
      .hide { display: none } .vis { visibility: hidden } .up { text-transform: uppercase } .pre { white-space: pre }
      .flex { display: flex } .gen::before { content: "B" } .gen::after { content: attr(data-x) } .bd { border: 3px solid }
    CSS
    expect(s.text).to eq("one\ntwo\nUP\na b\ng\na\nb\nstray\nb")
    got = s.evaluate_script(<<~JS)
      [
        (r => [r.width, r.height])(document.getElementById('g').getBoundingClientRect()),
        getComputedStyle(document.getElementById('g'), '::before').content,
        getComputedStyle(document.getElementById('bd')).borderTopWidth,
        document.getElementById('fb').offsetHeight,
        document.getElementById('t').offsetWidth
      ]
    JS
    (width, height), *rest = got
    expect(width).to be_within(0.02).of(30.23)
    expect([height, *rest]).to eq([18, '"B"', '3px', 36, 31])
  end

  # …and a box that skips its contents renders no text of them, nor the breaks around it — `hidden=until-found` and an
  # author `content-visibility: hidden` alike. Chrome: "A||", "C||".
  it 'reads no text from skipped contents' do
    s = visit('<div id="a">A|<div hidden="until-found">uf <b>bb</b></div>|</div><div id="c">C|<div style="content-visibility:hidden">cv</div>|</div>',
              css: '')
    expect(s.evaluate_script("['a', 'c'].map((id) => document.getElementById(id).innerText)")).to eq(['A||', 'C||'])
  end

  # …and the flow a box's sides follow: a `dir` attribute turns `margin-inline-start` to the right edge, and a scroll
  # extent asks which way its content overflows. Chrome: 0px / 10px, and 100.
  it 'answers the flow sides' do
    s = visit('<div dir="rtl" id="d" style="width:100px;height:50px;overflow:auto"><p id="p" style="margin:0;margin-inline-start:10px;height:100px">x</p></div>',
              css: '')
    got = s.evaluate_script(<<~JS)
      (() => { const p = getComputedStyle(document.getElementById('p')); return [p.marginLeft, p.marginRight, document.getElementById('d').scrollHeight]; })()
    JS
    expect(got).to eq(['0px', '10px', 100])
  end

  # …and an element not in the document, which the engine never styles: its client box, its styles, and an
  # IntersectionObserver still watching it once it left. Chrome: 0 and "".
  it 'answers an element out of the document' do
    s = visit('<div id="a">a</div>', css: 'div { color: red; margin-left: 5px }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div'), a = document.getElementById('a');
        new IntersectionObserver(() => {}).observe(a);
        a.remove();
        const g = getComputedStyle(d);
        return [d.clientWidth, g.display, g.color, g.marginLeft];
      })()
    JS
    expect(got).to eq([0, '', '', ''])
    s.evaluate_script('new Promise((resolve) => requestAnimationFrame(() => resolve(true)))')
  end

  # …and an element ADOPTED into a frame's document is the frame's engine's to style, its shadow tree with it: the
  # frame's realm counts the host it never saw attached, and feeds the tree's own sheet. Read once before the move, the
  # element was answered from then on by the proxy of the realm that read it first — whose engine no longer styles it.
  it 'styles an element adopted into a frame, and its shadow tree, from the frame' do
    s = visit('<div id="h">h</div><iframe id="f"></iframe>', css: '#h { color: rgb(1, 2, 3) }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const h = document.getElementById('h'), doc = document.getElementById('f').contentDocument;
        const style = doc.createElement('style');
        style.textContent = 'div { color: rgb(4, 5, 6) }';
        doc.head.append(style);
        const root = h.attachShadow({mode: 'open'});
        root.innerHTML = '<style>p { color: rgb(7, 8, 9) }</style><p id="p">p</p>';
        const p = root.getElementById('p');
        const before = [getComputedStyle(h).color, getComputedStyle(p).color];
        doc.adoptNode(h);
        doc.body.append(h);
        return [before, [getComputedStyle(h).color, getComputedStyle(p).color]];
      })()
    JS
    expect(got).to eq([['rgb(1, 2, 3)', 'rgb(7, 8, 9)'], ['rgb(4, 5, 6)', 'rgb(7, 8, 9)']])
  end

  # …and one the PARENT's script puts into the frame — whose every method is the parent realm's code — is the frame's
  # all the same: styled and shown by the frame's engine, and a shadow host it inserts counted where its tree's sheets
  # are fed.
  it 'styles what a parent script puts into a frame from the frame' do
    s = visit('<iframe id="f"></iframe>', css: '')
    got = s.evaluate_script(<<~JS)
      (() => {
        const doc = document.getElementById('f').contentDocument;
        const style = doc.createElement('style');
        style.textContent = 'div { color: rgb(4, 5, 6) }';
        doc.head.append(style);
        const el = document.createElement('div');
        el.textContent = 'x';
        doc.body.append(el);
        const box = document.createElement('section'), h = document.createElement('span');
        doc.body.append(box);
        h.attachShadow({mode: 'open'}).innerHTML = '<style>p { color: rgb(7, 8, 9) }</style><p id="p">p</p>';
        box.append(h);
        return [el.checkVisibility(), getComputedStyle(el).color, getComputedStyle(h.shadowRoot.getElementById('p')).color];
      })()
    JS
    expect(got).to eq([true, 'rgb(4, 5, 6)', 'rgb(7, 8, 9)'])
  end

  # A computed declaration a page holds on to reads as empty once its element leaves the document, as one asked for then
  # does (CSSOM): no value of the inline style behind it, and no properties.
  it 'empties a held computed declaration whose element left the document' do
    s = visit('<div id="d" style="width: 50%; color: red">d</div>', css: '')
    got = s.evaluate_script(<<~JS)
      (() => { const d = document.getElementById('d'), cs = getComputedStyle(d); d.remove(); return [cs.width, cs.color, cs.length]; })()
    JS
    expect(got).to eq(['', '', 0])
  end

  # A paint recording lays the page out in a pass of its own, after the one a read wrote — and a box's edges from THAT
  # pass are not this one's: a container's `margin-left` written in between left its text drawn where it had been
  # (the WPT reftest `offset-change-inline-backface-visibility-hidden`), its background where it went. The glyph's ink
  # starts at x 100, as its box does.
  it 'paints text where a margin written after the last pass put it' do
    require_relative 'support/raster'
    s = visit('<div id="c"><div style="width: 100px; font: 30px monospace"><span>X</span></div></div>', css: 'body { margin: 0 }')
    s.evaluate_script('document.body.offsetHeight')   # the Rust walk's pass, before the write
    s.execute_script("document.getElementById('c').style.marginLeft = '100px'")
    path = File.join(Dir.tmpdir, "csim-edges-#{Process.pid}.png")
    s.driver.save_screenshot(path)
    expect(Raster.read(path).ink_columns(0, 30).min).to be >= 100
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # A FILTERED option is `display: none` to every reader — its style, its visibility, its box and the text — as the
  # tentative UA rule `option:filtered { display: none }` makes it, whose `:filtered` the engine's selectors do not know
  # (a presentational hint instead, restyled as the state moves). The default mode's figures, and its own again once the
  # filter is cleared.
  it 'hides a filtered option everywhere, and shows it again' do
    s = visit('<input filter="s"><select id="s" size="4"><option>apple</option><option id="o2">banana</option></select>', css: '')
    got = s.evaluate_script(<<~JS)
      (() => {
        const i = document.querySelector('input'), o = document.getElementById('o2');
        i.value = 'ap';
        const r = [getComputedStyle(o).display, o.checkVisibility(), o.offsetHeight, document.getElementById('s').innerText];
        i.value = '';
        return r.concat([getComputedStyle(o).display, o.checkVisibility()]);
      })()
    JS
    expect(got).to eq(['none', false, 0, 'apple', 'block', true])
  end

  # A screenshot's recording pass is the Rust walk's too: each text piece comes back with its text and the element it
  # was written in (walk_ops.rs `paint_rows`). And a control's text is drawn by its computed alignment, indent and
  # spacing, where the document-wide gates asked them.
  it 'records a paint with the Rust walk' do
    s = visit('<p>Hello <b>bold</b> <span style="vertical-align: super">sup</span></p><div style="display: table-cell">orphan</div>' \
              '<input value="hello"><button>Go</button>', css: '')
    path = File.join(Dir.tmpdir, "csim-rustpaint-#{Process.pid}.png")
    s.driver.save_screenshot(path)
    stats = s.evaluate_script('RustyRacer.steps.nativeLayoutStats()')
    expect(stats['rustFellBack']).to eq({})
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # An element under a `display: none` — styled by no traversal — is resolved on its own, its unstyled ancestors with it
  # (Gecko's `ResolveStyleLazily`): its colour, its em-relative lengths and its percentages as Chrome reports them
  # (rgb(1, 2, 3), 0px, 30px, auto, 10px, block; then 50% and none).
  it 'resolves the style of an element no traversal styled' do
    s = visit('<div class="d" style="display:none"><p id="p">x</p></div><div id="x" style="display:none;width:50%"></div>',
              css: '.d { color: rgb(1, 2, 3); padding: 2em; font-size: 10px } .d p { margin-left: 3em }')
    got = s.evaluate_script(<<~JS)
      ['p', 'x'].map((id) => { const g = getComputedStyle(document.getElementById(id)); return [g.color, g.paddingLeft, g.marginLeft, g.width, g.fontSize, g.display]; })
    JS
    expect(got).to eq([['rgb(1, 2, 3)', '0px', '30px', 'auto', '10px', 'block'], ['rgb(0, 0, 0)', '0px', '0px', '50%', '16px', 'none']])
  end

  it 'restyles an element whose id changed' do
    s = visit('<div id="x">x</div>')
    expect(color(s, 'div', 'document.getElementById("x").id = "target";')).to eq('rgb(4, 5, 6)')
  end

  it 'restyles the siblings a structural pseudo-class reaches when a child is inserted' do
    s = visit('<ul><li id="one">1</li><li id="two">2</li></ul>')
    script = 'document.querySelector("ul").prepend(document.createElement("li"));'
    expect(color(s, '#one', script)).to eq('rgb(7, 8, 9)')
    expect(s.evaluate_script('getComputedStyle(document.getElementById("two")).color')).to eq('rgb(0, 0, 0)')
    expect(s.evaluate_script('getComputedStyle(document.getElementById("one")).fontStyle')).to eq('normal')
  end

  it 'restyles the element a sibling combinator reaches when its sibling changes' do
    s = visit('<i id="first">1</i><i id="second" class="b">2</i>')
    expect(color(s, '#second', 'document.getElementById("first").className = "a";')).to eq('rgb(10, 11, 12)')
  end

  # A text node with no data is no content (Selectors' `:empty`, and Chrome): emptying it empties the parent.
  it 'restyles a parent whose emptiness changed with its text' do
    s = visit('<p id="p">text</p>')
    expect(color(s, '#p', 'document.getElementById("p").firstChild.data = "";')).to eq('rgb(13, 14, 15)')
    expect(color(s, '#p', 'document.getElementById("p").append("more");')).to eq('rgb(0, 0, 0)')
  end

  # …and a `:has()` that asks it — the one way a text edit reaches beyond its parent. An edit that leaves some text
  # there changes nothing a selector sees, and restyles nothing (a `:has()` rule anywhere used to restyle the whole page
  # on every keystroke).
  it 'restyles through a :has() when a text edit empties an element, and not otherwise' do
    s = visit('<div id="d"><p id="p">text</p></div>', css: '#d:has(p:empty) { color: rgb(61, 62, 63); }')
    expect(color(s, '#d', 'document.getElementById("p").firstChild.data = "more text";')).to eq('rgb(0, 0, 0)')
    expect(color(s, '#d', 'document.getElementById("p").firstChild.data = "";')).to eq('rgb(61, 62, 63)')
    expect(color(s, '#d', 'document.getElementById("p").firstChild.appendData("x");')).to eq('rgb(0, 0, 0)')
  end

  # …and an attribute a `:has()` names, written on an element nothing styles (under a `display: none`): it still
  # decides the match above it, so it restyles — where an attribute no argument names does not have to.
  it 'restyles through a :has() when an unstyled element gains a class or an attribute it names' do
    s = visit('<div id="d"><div style="display: none"><i id="i"></i></div></div>',
              css: '#d:has(.flag) { color: rgb(64, 65, 66); } #d:has([data-x]) { background-color: rgb(1, 1, 1); }')
    expect(color(s, '#d', 'document.getElementById("i").className = "flag";')).to eq('rgb(64, 65, 66)')
    expect(color(s, '#d', 'document.getElementById("i").setAttribute("data-k", "1");')).to eq('rgb(64, 65, 66)')
    expect(color(s, '#d', 'document.getElementById("i").className = "";')).to eq('rgb(0, 0, 0)')
    got = s.evaluate_script(<<~JS)
      (() => {
        document.getElementById('i').setAttribute('data-x', '');
        return getComputedStyle(document.getElementById('d')).backgroundColor;
      })()
    JS
    expect(got).to eq('rgb(1, 1, 1)')
  end

  # …and an attribute that moves a STATE a `:has()` reads (`disabled` → `:disabled`), and a namespaced attribute by its
  # local name (`xlink:href` → `[xlink|href]`), on such an element.
  it 'restyles through a :has() when an unstyled element gains a state or a namespaced attribute it reads' do
    s = visit('<div id="d"><div style="display: none"><button id="b">b</button><svg><a id="a"></a></svg></div></div>',
              css: '@namespace xl url(http://www.w3.org/1999/xlink); #d:has(:disabled) { color: rgb(67, 68, 69); } ' \
                   '#d:has([xl|href]) { background-color: rgb(2, 2, 2); }')
    expect(color(s, '#d', 'document.getElementById("b").setAttribute("disabled", "");')).to eq('rgb(67, 68, 69)')
    got = s.evaluate_script(<<~JS)
      (() => {
        document.getElementById('a').setAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href', '#x');
        return getComputedStyle(document.getElementById('d')).backgroundColor;
      })()
    JS
    expect(got).to eq('rgb(2, 2, 2)')
  end

  # …and so is every sibling a combinator reads it from (Firefox's `RestyleForEmptyChange`). (On a page of its own: a
  # `:has()` anywhere styles everything again after any change.)
  it 'restyles the later siblings an emptiness reaches through a sibling combinator' do
    s = visit('<div><span class="e" id="e">text</span><i class="t" id="t">t</i></div>', css: '.e:empty + .t { color: rgb(49, 50, 51); }')
    expect(color(s, '#t', 'document.getElementById("e").firstChild.data = "";')).to eq('rgb(49, 50, 51)')
  end

  # …a shadow tree's top level included, whose parent is the shadow root.
  it "restyles the later siblings an emptiness reaches at a shadow tree's top level" do
    s = visit('<div id="h"></div>', css: '')
    read = s.evaluate_script(<<~JS)
      (() => {
        const sr = document.getElementById('h').attachShadow({mode: 'open'});
        sr.innerHTML = '<style>.e:empty + .t { color: rgb(49, 50, 51) }</style><span class="e">x</span><i class="t">t</i>';
        getComputedStyle(sr.querySelector('.t')).color;
        sr.querySelector('.e').firstChild.data = '';
        return getComputedStyle(sr.querySelector('.t')).color;
      })()
    JS
    expect(read).to eq('rgb(49, 50, 51)')
  end

  # A `<style>` rewritten after the page was styled: the engine is asked with the text it has now.
  it 'styles with the text a style element has now' do
    s = visit('<p id="p">p</p>', head: '<style id="st"></style>')
    expect(color(s, '#p', 'document.getElementById("st").textContent = "#p { color: rgb(3, 3, 3) }";')).to eq('rgb(3, 3, 3)')
  end

  it 'restyles what an element state reaches' do
    s = visit('<input type="checkbox" id="c"><span id="s">s</span>')
    expect(color(s, '#s', 'document.getElementById("c").checked = true;')).to eq('rgb(16, 17, 18)')
  end

  it 'restyles a style attribute' do
    s = visit('<div id="d">d</div>')
    expect(color(s, '#d', 'document.getElementById("d").style.color = "rgb(31, 32, 33)";')).to eq('rgb(31, 32, 33)')
  end

  it 'restyles a presentational hint' do
    s = visit('<font id="f">f</font>')
    expect(color(s, '#f', 'document.getElementById("f").setAttribute("color", "#ff0000");')).to eq('rgb(255, 0, 0)')
  end

  it 'restyles what a custom state reaches' do
    s = visit('<x-el id="x">x</x-el><span id="after">a</span>')
    script = <<~JS
      customElements.define('x-el', class extends HTMLElement {
        constructor() { super(); this.i = this.attachInternals(); }
      });
      getComputedStyle(document.getElementById('x')).color;
      document.getElementById('x').i.states.add('big');
    JS
    expect(color(s, '#x', script)).to eq('rgb(19, 20, 21)')
    expect(s.evaluate_script('getComputedStyle(document.getElementById("after")).color')).to eq('rgb(22, 23, 24)')
  end

  it 'restyles an element moved to where other rules match it' do
    s = visit('<div id="box"></div><span class="moved" id="m">m</span>')
    expect(color(s, '#m', 'document.getElementById("box").append(document.getElementById("m"));')).to eq('rgb(28, 29, 30)')
  end

  it 'restyles a node taken out and put back where other rules match it' do
    s = visit('<div id="box"></div><span class="moved" id="m">m</span>')
    script = 'const m = document.getElementById("m"); m.remove(); document.getElementById("box").append(m);'
    expect(color(s, '#m', script)).to eq('rgb(28, 29, 30)')
  end

  it 'restyles what a `:has()` reaches when a state inside it changes' do
    s = visit('<div id="d"><input type="checkbox" id="c"></div>')
    expect(color(s, '#d', 'document.getElementById("c").checked = true;')).to eq('rgb(40, 41, 42)')
  end

  it 'restyles the siblings an `:nth-child(… of S)` counts when one starts matching S' do
    s = visit('<ul><li id="a" class="x">a</li><li id="b">b</li><li id="c" class="x">c</li></ul>')
    expect(color(s, '#c', 'document.getElementById("b").className = "x";')).to eq('rgb(0, 0, 0)')
    expect(s.evaluate_script('getComputedStyle(document.getElementById("b")).color')).to eq('rgb(43, 44, 45)')
  end

  # (The padding itself is layout's to report; any read after the change runs the verify pass, which compares it.)
  # A `:has()` whose argument is a TYPE alone is noted in the engine's additional relative-selector map, which is what
  # says to restyle on an insertion anywhere under it.
  it 'restyles what a :has() of a type reaches when one is inserted under it' do
    s = visit('<div class="h"><p id="t">t</p><span id="o">o</span></div>', css: '.h:has(i) p { color: rgb(46, 47, 48) }')
    expect(color(s, '#t', 'document.getElementById("o").appendChild(document.createElement("i"));')).to eq('rgb(46, 47, 48)')
  end

  it "restyles a table's cells when its cellpadding changes" do
    s = visit('<table id="t" cellpadding="3"><tr><td id="c">c</td></tr></table>')
    expect(color(s, '#c', 'document.getElementById("t").setAttribute("cellpadding", "9");')).to eq('rgb(0, 0, 0)')
  end

  # A bordered table frames its cells only while its border is not zero (`:-servo-nonzero-border`): writing the border
  # restyles them, through the table's state.
  it "restyles a table's cells when its border changes" do
    s = visit('<table id="t" border="2"><tbody><tr><td id="c">c</td></tr></tbody></table>')
    %w[0 1].each do |border|
      expect(color(s, '#c', %(document.getElementById("t").setAttribute("border", "#{border}");))).to eq('rgb(0, 0, 0)')
    end
    expect(color(s, '#c', 'document.getElementById("t").removeAttribute("border");')).to eq('rgb(0, 0, 0)')
  end

  it "restyles a shadow tree's top-level children when one is inserted before them" do
    s = visit('<div id="h"></div>')
    first = s.evaluate_script(<<~JS)
      (() => {
        const sr = document.getElementById('h').attachShadow({mode: 'open'});
        sr.innerHTML = '<style>span:first-of-type { color: rgb(46, 47, 48) }</style><span id="s">s</span>';
        getComputedStyle(sr.getElementById('s')).color;
        sr.prepend(document.createElement('span'));
        return getComputedStyle(sr.getElementById('s')).color;
      })()
    JS
    expect(first).to eq('rgb(0, 0, 0)')
  end

  it 'keeps styling after the document URL changes (one lock for the realm)' do
    s = visit('<div id="d" style="color: rgb(1, 2, 3)">d</div>')
    script = <<~JS
      history.pushState({}, '', '/other/path/x');
      const st = document.createElement('style'); st.textContent = 'p {}'; document.head.append(st);
    JS
    expect(color(s, '#d', script)).to eq('rgb(1, 2, 3)')
  end

  it 'answers the media queries of the viewport it has now' do
    s = visit('<p id="p">p</p>', head: '<style>@media (max-width: 500px) { p { color: rgb(1, 1, 1) } }</style>')
    expect(color(s, '#p')).to eq('rgb(0, 0, 0)')
    s.current_window.resize_to(400, 600)
    expect(color(s, '#p')).to eq('rgb(1, 1, 1)')
  end

  # The target element is the one scrolling to the fragment found (HTML "scroll to the fragment"), not whichever has its
  # id now: an id written later neither takes `:target` from it nor gives it to another — until the next scroll to the
  # fragment, a navigation to it, finds the one that has it then. Chrome 159 and Firefox: a, a, null, d.
  it 'keeps the target element the fragment found through id changes' do
    s = visit('<div id="a">a</div><div id="d">d</div>', head: '<style>:target { color: rgb(2, 2, 2) }</style>')
    got = s.evaluate_script(<<~JS)
      (() => {
        const a = document.getElementById('a'), d = document.getElementById('d');
        const target = () => { const t = [a, d].find((e) => getComputedStyle(e).color === 'rgb(2, 2, 2)'); return t ? t.textContent : null; };
        location.hash = '#a';
        const seen = [target()];
        a.id = 'q';
        seen.push(target());
        d.id = 'a';
        seen.push(target(), document.querySelector(':target')?.textContent ?? null);
        location.hash = '#late';
        const late = document.body.appendChild(Object.assign(document.createElement('div'), {id: 'late'}));
        seen.push(late.matches(':target'));
        location.hash = '#q';
        location.hash = '#a';
        seen.push(target());
        return seen;
      })()
    JS
    expect(got).to eq(['a', 'a', 'a', 'a', false, 'd'])
  end

  # …and a load's fragment is tried again as the parser goes on, while it indicates nothing (HTML "try to scroll to the
  # fragment"): the element the parse reaches is the target, and stays it whatever id it is given after.
  it 'finds the target of a load fragment the parser reaches late, and keeps it' do
    html = '<!DOCTYPE html><html><head><style>:target { color: rgb(2, 2, 2) }</style></head><body>' \
           '<script>window.early = document.querySelector(":target");</script><p id="other">o</p><p id="late">l</p></body></html>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/#late'
    got = s.evaluate_script(<<~JS)
      (() => {
        const late = document.getElementById('late'), other = document.getElementById('other');
        const seen = [window.early, getComputedStyle(late).color];
        late.id = 'moved';
        other.id = 'late';
        return seen.concat(getComputedStyle(late).color, getComputedStyle(other).color);
      })()
    JS
    expect(got).to eq([nil, 'rgb(2, 2, 2)', 'rgb(2, 2, 2)', 'rgb(0, 0, 0)'])
  end

  # An id is a state input `<input form=…>` finds its form owner by.
  it 'restyles the forms whose controls an id change moves' do
    s = visit('<form id="f"></form><form id="g"></form><input form="f" required>',
              head: '<style>form:invalid { color: rgb(4, 5, 6) }</style>')
    script = 'const f = document.getElementById("f"), g = document.getElementById("g"); f.id = "z"; g.id = "f";'
    expect(color(s, '#f', script)).to eq('rgb(4, 5, 6)')
    expect(s.evaluate_script('getComputedStyle(document.getElementById("z")).color')).to eq('rgb(0, 0, 0)')
  end

  it 'restyles a textarea whose text is its value when the text changes' do
    s = visit('<textarea id="t" required placeholder="p">x</textarea>',
              head: '<style>textarea:invalid { color: rgb(4, 5, 6) }</style>')
    expect(color(s, '#t', 'document.getElementById("t").firstChild.data = "";')).to eq('rgb(4, 5, 6)')
  end

  # Every writer of a state input restyles what reads it — the ones no state setter is involved in too: an attribute a
  # clean control's state follows, a default value, a control inserted into or taken out of a form, one its `form`
  # attribute gives to a form it is not in, a dialog's `open` attribute written, a modal dialog taken out of the
  # document. Each case reads before it writes, so a style kept from before the write is what it would see.
  it 'restyles through a state input written behind its setter' do
    [
      ['<input type="checkbox" id="c"><div><p id="t">t</p></div>', 'input:checked ~ div p', "c.setAttribute('checked', '')"],
      ['<input id="c" placeholder="p"><p id="t">t</p>', 'input:not(:placeholder-shown) + p', "c.setAttribute('value', 'v')"],
      ['<input id="c" placeholder="p"><p id="t">t</p>', 'input:not(:placeholder-shown) + p', "c.defaultValue = 'v'"],
      ['<input id="c"><p id="t">t</p>', 'input:invalid + p', "c.setAttribute('required', '')"],
      ['<input id="c"><p id="t">t</p>', 'input:disabled + p', "c.setAttribute('disabled', '')"],
      ['<form id="c"></form><p id="t">t</p>', 'form:invalid + p', "c.append(Object.assign(document.createElement('input'), {required: true}))"],
      ['<form id="c"><input required></form><p id="t">t</p>', 'form:valid + p', 'c.firstChild.remove()'],
      ['<form id="f"></form><input id="c" form="f"><p id="t">t</p>', 'form:invalid + input + p', 'c.required = true'],
      ['<dialog id="c">d</dialog><p id="t">t</p>', 'dialog:open + p', "c.setAttribute('open', '')"],
      ['<dialog id="c">d</dialog><p id="t">t</p>', 'body:has(dialog:modal) p', 'c.remove()', 'c.showModal()']
    ].each do |body, selector, write, setup|
      s = visit(body, css: "#{selector} { color: rgb(1, 2, 3) }")
      got = s.evaluate_script(<<~JS)
        (() => {
          const c = document.getElementById('c'), read = () => getComputedStyle(document.getElementById('t')).color;
          #{setup};
          const before = read();
          #{write};
          return [before, read()];
        })()
      JS
      expect(got).to eq(setup ? ['rgb(1, 2, 3)', 'rgb(0, 0, 0)'] : ['rgb(0, 0, 0)', 'rgb(1, 2, 3)']), "#{selector} after #{write}"
    end
  end

  # A shadow host matches `:hover` and `:focus-within` by what its tree holds (Selectors 4: up the flat tree), and
  # `:focus` while the focus is in its tree (HTML §4.16.3) — and is styled by the match, read before the move as after.
  it 'restyles a shadow host by a state its tree holds' do
    s = visit('<div id="h"></div>', css: '#h:hover { color: rgb(1, 2, 3) } #h:focus { background-color: rgb(4, 5, 6) } ' \
                                        '#h:focus-within { border-top-color: rgb(7, 8, 9) }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const h = document.getElementById('h'), sr = h.attachShadow({mode: 'open'});
        sr.innerHTML = '<span id="s">s</span><input id="i">';
        const read = () => {
          const cs = getComputedStyle(h);
          return [h.matches(':hover'), h.matches(':focus'), cs.color, cs.backgroundColor, cs.borderTopColor];
        };
        const seen = [read()];
        RustyRacer.steps.hoverElement(sr.getElementById('s'));
        seen.push(read());
        sr.getElementById('i').focus();
        seen.push(read());
        sr.getElementById('i').blur();
        seen.push(read());
        return seen;
      })()
    JS
    expect(got).to eq([
      [false, false, 'rgb(0, 0, 0)', 'rgba(0, 0, 0, 0)', 'rgb(0, 0, 0)'],
      [true, false, 'rgb(1, 2, 3)', 'rgba(0, 0, 0, 0)', 'rgb(1, 2, 3)'],
      [true, true, 'rgb(1, 2, 3)', 'rgb(4, 5, 6)', 'rgb(7, 8, 9)'],
      [true, false, 'rgb(1, 2, 3)', 'rgba(0, 0, 0, 0)', 'rgb(1, 2, 3)']
    ])
  end

  # (…out of the flat tree, no slot taking them: no computed style, as Chrome and Firefox answer)
  it 'lets the light children of a host that gains a shadow root go' do
    s = visit('<div id="h" class="h"><span id="s">s</span></div>', head: '<style>.h span { color: rgb(1, 2, 3) }</style>')
    script = <<~JS
      getComputedStyle(document.getElementById('s')).color;
      const sr = document.getElementById('h').attachShadow({mode: 'open'});
      sr.innerHTML = '<b>x</b>';
      document.getElementById('h').className = '';
    JS
    expect(color(s, '#s', script)).to eq('')
  end

  it 'sets no declaration from a font face that is no family list' do
    s = visit('<font id="f" face="x; color: rgb(1, 2, 3)">f</font>')
    expect(color(s, '#f')).to eq('rgb(0, 0, 0)')
  end

  # `<iframe frameborder="0">` (or one no integer: `no`) takes the border's width away, not its inset style (HTML
  # §15.4.3).
  it 'takes the border width, not the style, of an iframe with no frame border' do
    s = visit('<iframe id="f" frameborder="no"></iframe>')
    read = s.evaluate_script('["borderTopWidth", "borderTopStyle"].map((p) => getComputedStyle(document.getElementById("f"))[p]).join(" ")')
    expect(read).to eq('0px inset')
  end

  # A `<select>` is a list box by its `multiple` and its `size` PARSED as a non-negative integer (HTML rendering
  # §15.5.15) — ` 1 ` and junk are drop-downs — which is a state the UA sheet asks, not an attribute string; and a
  # size set later moves it (CSIM_STYLE_VERIFY holds the restyle against a full one).
  it 'styles a list box by its parsed display size' do
    s = visit(%w[1 \ 1\  0 x 2 +3].map {|v| %(<select size="#{v}"></select>) }.join + '<select multiple></select><select multiple size="1"></select><select id="late"></select>')
    read = s.evaluate_script('[...document.querySelectorAll("select")].map((e) => getComputedStyle(e).overflowY).join(" ")')
    expect(read).to eq('clip clip clip clip scroll scroll scroll scroll clip')
    expect(s.evaluate_script('(() => { document.getElementById("late").size = 4; return getComputedStyle(document.getElementById("late")).overflowY })()')).to eq('scroll')
  end

  # What a page can write is not what the engine was built for: the keywords and properties a Firefox build of the
  # engine takes, a Servo build takes too — and a flow-relative `resize` computes as specified (css-ui-4, Chrome; a
  # Firefox build makes it physical).
  it 'takes the values a Firefox build of the engine takes' do
    s = visit('<div id="d">d</div>')
    values = {
      'background-attachment' => 'local',
      'background-clip'       => 'text',
      'font-variant-caps'     => 'all-small-caps',
      'pointer-events'        => 'visiblepainted',
      'image-rendering'       => 'smooth',
      'white-space-collapse'  => 'preserve-spaces',
      'column-height'         => '10px',
      'column-wrap'           => 'wrap',
      'resize'                => 'block',
      'text-indent'           => '10px hanging each-line'
    }
    read = s.evaluate_script(<<~JS)
      (() => {
        const d = document.getElementById('d');
        const values = #{values.to_json};
        for (const [p, v] of Object.entries(values)) d.style.setProperty(p, v);
        return Object.fromEntries(Object.keys(values).map((p) => [p, getComputedStyle(d).getPropertyValue(p)]));
      })()
    JS
    expect(read).to eq(values)
  end

  # Two absolute colours interpolate in Oklab unless both are legacy sRGB colours (CSS Color 4 §12.1), and the result
  # is in that space — the engine mixed every pair in sRGB, so `lab()` to `lab()` came out `color(srgb …)`. Chrome's
  # figures, to its six digits; the third pair is the legacy one, and the last two are `currentcolor` with itself and
  # with a colour.
  it 'interpolates two colours in their own space' do
    s = visit('<div id="d">d</div>')
    read = s.evaluate_script(<<~JS)
      [['lab(50 20 30)', 'lab(70 -20 10)'], ['red', 'color(display-p3 0 1 0)'], ['rgb(255, 0, 0)', 'rgb(0, 0, 255)'],
       ['currentcolor', 'currentcolor'], ['currentcolor', 'red']].map(([from, to]) => {
        const d = document.getElementById('d');
        const a = d.animate([{backgroundColor: from}, {backgroundColor: to}], {duration: 1000});
        a.pause();
        a.currentTime = 500;
        const got = getComputedStyle(d).backgroundColor;
        a.cancel();
        return got;
      })
    JS
    oklab = ->(text) { text[/\Aoklab\((.*)\)\z/, 1]&.split&.map(&:to_f) }
    expect(oklab.(read[0])).to match([be_within(1e-4).of(0.653316), be_within(1e-4).of(-0.00290368), be_within(1e-4).of(0.0485363)])
    expect(oklab.(read[1])).to match([be_within(1e-4).of(0.738398), be_within(1e-4).of(-0.0396802), be_within(1e-4).of(0.166913)])
    expect(read[2..]).to eq(['rgb(128, 0, 128)', 'rgb(0, 0, 0)', 'rgb(128, 0, 0)'])
  end

  # `commitStyles()` decides the phase ENDPOINT-INCLUSIVE (web-animations-1 §6.4), so a finished animation with no fill
  # commits its last frame, whichever way it played: the engine read the end as past it and committed nothing. A
  # transform interpolated as a MATRIX between mismatched lists resolves against the box — it was the identity, as
  # read and as committed — and a target that cannot have a style attribute is an error. Chrome: 0.5 (the read before
  # it 0.1, the boundary being the before phase), `matrix(2, 0, 0, 2, 100, 0)` three times, and the throw.
  it 'commits a finished animation, a matrix-interpolated transform, and nothing to a foreign element' do
    s = visit('<div id="a"></div><div id="b"></div>', css: '')
    got = s.evaluate_script(<<~JS)
      (() => {
        const a = document.getElementById('a'), b = document.getElementById('b'), out = [];
        a.style.opacity = '0.1';
        let an = a.animate({opacity: [0.5, 1]}, {duration: 1});
        an.playbackRate = -1;
        an.finish();
        out.push(getComputedStyle(a).opacity);
        an.commitStyles();
        out.push(a.style.opacity);
        b.style.width = '200px';
        b.style.height = '200px';
        an = b.animate({transform: ['translate(100%, 0%)', 'scale(3)']}, 1000);
        an.currentTime = 500;
        out.push(getComputedStyle(b).transform);
        an.commitStyles();
        an.cancel();
        out.push(b.style.transform, getComputedStyle(b).transform);
        const foreign = document.createElementNS('http://example.org/test', 'test');
        document.body.append(foreign);
        an = a.animate({opacity: 0}, 1);
        an.effect.target = foreign;
        try { an.commitStyles(); out.push('no throw'); } catch (e) { out.push(e.name); }
        return out;
      })()
    JS
    expect(got).to eq(['0.1', '0.5', 'matrix(2, 0, 0, 2, 100, 0)', 'matrix(2, 0, 0, 2, 100, 0)', 'matrix(2, 0, 0, 2, 100, 0)',
                       'NoModificationAllowedError'])
  end

  # …and in the units of the font the effect stack up to it gives, "partialEffectStack" (§6.4), not of the one the element shows:
  # Chrome's figures, and Firefox's for the last two (92px for the first, by the font of the animation above). An effect below
  # that is over adds nothing: the endpoint is inclusive for the animation that commits alone, which the text has "partialEffectStack" be
  # (40px in both, 60px by the text).
  it 'commits lengths in em by the font of the effect stack up to the animation' do
    s = visit('<div style="font-size:10px"></div>', css: '')
    got = s.evaluate_script(<<~JS)
      (() => {
        const div = document.querySelector('div');
        const commit = (index, ...effects) => {
          const animations = effects.map(([keyframes, options, state]) => {
            const animation = div.animate(keyframes, {duration: 1000, ...options});
            state === 'over' ? animation.finish() : animation.pause();
            return animation;
          });
          animations[index].commitStyles();
          const width = div.style.width;
          animations.forEach(animation => animation.cancel());
          div.style.width = '';
          return width;
        };
        const font = size => ({fontSize: [size, size]}), width = {width: ['2em', '2em']};
        return [
          commit(1, [font('11px'), {}], [width, {}], [font('46px'), {}]),
          commit(0, [width, {}, 'over'], [font('30px'), {}]),
          commit(2, [font('20px'), {}], [font('10px'), {composite: 'add'}, 'over'], [width, {}])
        ];
      })()
    JS
    expect(got).to eq(%w[22px 20px 40px])
  end

  # "Update animations and send events" (web-animations §4.2) takes ONE queue — the playback events and the CSS ones —
  # after its microtask checkpoint, so a `cancel()` in a `ready` reaction fires in the same update, before the frame's
  # animation frame callbacks, its `cancel` before its `transitioncancel`; a listener's promise reactions run after its
  # event; and what a listener queues is the next update's. The CSS events went out first, before the checkpoint, and
  # each listener's microtasks waited for the rAFs: `raf` came before both cancels.
  it 'dispatches playback and CSS events as one queue, after the checkpoint and before the animation frame callbacks' do
    # (Run from a timer on the loaded page: an idle page's clock does not move for an animation alone.)
    s = visit(<<~HTML, css: '')
      <div id="d"></div>
      <script>
        setTimeout(() => {
          const d = document.getElementById('d'), log = [];
          getComputedStyle(d).marginLeft;
          d.style.transition = 'margin-left 100s';
          d.style.marginLeft = '100px';
          const anim = d.getAnimations()[0];
          anim.oncancel = () => { log.push('cancel'); Promise.resolve().then(() => log.push('after cancel')); };
          d.ontransitioncancel = () => log.push('transitioncancel');
          anim.ready.then(() => {
            requestAnimationFrame(() => log.push('raf'));
            anim.cancel();
            setTimeout(() => { document.title = JSON.stringify(log); }, 50);
          });
        }, 10);
      </script>
    HTML
    expect(s).to have_title(/\[/, wait: 2)
    expect(JSON.parse(s.title)).to eq(['cancel', 'after cancel', 'transitioncancel', 'raf'])
  end

  # …and events due together go in their animations' COMPOSITE order, not one kind before the other (§4.2 step 5): a
  # transition, a CSS animation and a script animation made in one frame (the style read there starts the first two)
  # end in the same update, and the script animation's `finish` goes last. Chrome: transitionend, animationend, finish —
  # where this went finish first.
  it 'dispatches events due together in composite order' do
    s = visit(<<~HTML, css: '.t { width: 10px; transition: width 100ms linear } .t.on { width: 50px } @keyframes k { to { opacity: 0.5 } } .k { animation: k 100ms linear }')
      <div id="a" class="t"></div><div id="b"></div><div id="c"></div>
      <script>
        setTimeout(() => {
          const log = [], a = document.getElementById('a'), b = document.getElementById('b'), c = document.getElementById('c');
          a.ontransitionend = () => log.push('transitionend');
          c.onanimationend = () => log.push('animationend');
          requestAnimationFrame(() => {
            a.classList.add('on');
            c.classList.add('k');
            getComputedStyle(a).width;
            getComputedStyle(c).opacity;
            b.animate({opacity: [0, 1]}, 100).onfinish = () => log.push('finish');
            setTimeout(() => { document.title = JSON.stringify(log); }, 500);
          });
        }, 10);
      </script>
    HTML
    expect(s).to have_title(/\[/, wait: 3)
    expect(JSON.parse(s.title)).to eq(%w[transitionend animationend finish])
  end

  # …a CSS event by its own animation's composite order too, so each animation's `cancel` and its own `animationcancel`
  # go out together, in tree order of their owners — not every CSS event of a class ahead of that class's playback
  # events (`animationcancel:y` came before `cancel:y`). (Chrome sends no `animationcancel` for a script cancel at all.)
  it 'dispatches each animation\'s playback and CSS cancel together, by composite order' do
    s = visit(<<~HTML, css: '@keyframes k { to { opacity: 0.5 } } .k { animation: k 100s }')
      <div id="x" class="k"></div><div id="y" class="k"></div>
      <script>
        setTimeout(() => {
          const log = [];
          const [ax, ay] = ['x', 'y'].map((id) => {
            const el = document.getElementById(id), anim = el.getAnimations()[0];
            el.onanimationcancel = () => log.push('animationcancel:' + id);
            anim.oncancel = () => log.push('cancel:' + id);
            return anim;
          });
          Promise.all([ax.ready, ay.ready]).then(() => {
            ay.cancel();
            ax.cancel();
            setTimeout(() => { document.title = JSON.stringify(log); }, 50);
          });
        }, 10);
      </script>
    HTML
    expect(s).to have_title(/\[/, wait: 3)
    expect(JSON.parse(s.title)).to eq(%w[cancel:x animationcancel:x cancel:y animationcancel:y])

    # …and a STYLE change that cancels them queues the CSS events first (in the tick), yet each animation's `cancel`
    # still goes out ahead of its own: what composite order leaves open, the test suite's stated intention and Chrome
    # decide. Chrome: cancel:y, transitioncancel:y, cancel:x, animationcancel:x.
    s = visit(<<~HTML, css: '@keyframes k { to { opacity: 0.5 } } .k { animation: k 100s } .t { transition: margin-left 100s } .t.on { margin-left: 100px }')
      <div id="x" class="k"></div><div id="y" class="t"></div>
      <script>
        setTimeout(() => {
          const log = [], x = document.getElementById('x'), y = document.getElementById('y');
          x.onanimationcancel = () => log.push('animationcancel:x');
          y.ontransitioncancel = () => log.push('transitioncancel:y');
          getComputedStyle(y).marginLeft;
          y.classList.add('on');
          const ax = x.getAnimations()[0], ty = y.getAnimations()[0];
          ax.oncancel = () => log.push('cancel:x');
          ty.oncancel = () => log.push('cancel:y');
          Promise.all([ax.ready, ty.ready]).then(() => requestAnimationFrame(() => {
            x.classList.remove('k');
            y.style.transition = 'none';
            getComputedStyle(x).opacity;
            getComputedStyle(y).marginLeft;
            setTimeout(() => { document.title = JSON.stringify(log); }, 50);
          }));
        }, 10);
      </script>
    HTML
    expect(s).to have_title(/\[/, wait: 3)
    expect(JSON.parse(s.title)).to eq(%w[cancel:y transitioncancel:y cancel:x animationcancel:x])
  end

  # Time passes for an animation though nothing else on the page waits, as in a browser: a transition a click starts on
  # a page with no timer or animation frame pending starts, settles its `ready`, and ends — where the driver stopped
  # stepping the moment the page was idle, so it never started and a page waiting on `transitionend` waited forever.
  it 'runs an animation to its end on a page with nothing else pending' do
    s = visit(<<~HTML, css: '#d { width: 10px; transition: width 300ms linear } #d.on { width: 50px }')
      <div id="d"></div><button id="go" onclick="
        const d = document.getElementById('d');
        d.classList.add('on');
        d.getAnimations()[0].ready.then(() => document.body.dataset.ready = '1');
        d.ontransitionend = () => document.body.insertAdjacentHTML('beforeend', '<p id=done>done</p>');
      ">go</button>
    HTML
    s.click_button('go')
    expect(s).to have_css('#done', wait: 2)
    expect(s.evaluate_script('document.body.dataset.ready')).to eq('1')
    expect(s.evaluate_script("getComputedStyle(document.getElementById('d')).width")).to eq('50px')
  end

  # …and the same for a change only a style applies — a class a script adds, with nothing reading the element after —
  # and for one in a FRAME, whose listener reaches into its parent: the change is applied when the task ends, as a
  # browser's rendering update would, and what the frame's task did to the parent's document is a change the page reads.
  # `getComputedStyle` resolves an element's style in its OWN document (CSSOM), wherever it is called from: a frame's
  # element read through its parent's styled nothing in the frame, so the class change after it had no before-change
  # style there and started no transition (a frame written into from its parent — an editor's iframe — does exactly this).
  it 'reads a frame\'s element through its parent\'s getComputedStyle in the frame' do
    s = visit('<iframe id="b"></iframe><div id="out"></div>', css: '')
    s.execute_script(<<~JS)
      const d = document.getElementById('b').contentDocument;
      d.body.innerHTML = '<style>.t { opacity: 1; transition: opacity 300ms } .t.on { opacity: 0.1 }</style><p class="t" id="q">q</p>';
      const q = d.getElementById('q');
      getComputedStyle(q).opacity;
      q.classList.add('on');
      q.addEventListener('transitionend', () => document.getElementById('out').textContent = 'done');
    JS
    expect(s).to have_css('#out', text: 'done', wait: 2)
  end

  # An animation of a property no sheet declares is laid out at its animated value — where a layout that asked whether
  # an animation declares it through a hook registered as the bundle loaded never read `min-width`, and the box took the
  # whole viewport (Chrome: the animated 300px, `min-width` over `max-width`).
  it 'lays out an animation of a property no sheet declares' do
    s = visit('<div id="a" style="height: 10px"></div>', css: '')
    width = s.evaluate_script(<<~JS)
      (() => {
        const a = document.getElementById('a');
        a.animate({minWidth: ['300px', '300px'], maxWidth: ['50px', '50px']}, {duration: 100000, fill: 'forwards'});
        return a.getBoundingClientRect().width;
      })()
    JS
    expect(width).to eq(300)
  end

  # Interface objects are globals WebIDL makes writable, configurable and NOT enumerable — `for (p in window)` lists
  # none of them. The animation ones are installed with the engine, after the boot pass that fixes the others up.
  it 'exposes the animation interfaces as no enumerable globals, in the page and in a frame' do
    s = visit('<iframe srcdoc="x"></iframe>', css: '')
    enumerable = s.evaluate_script(<<~JS)
      (() => {
        const names = ['Animation', 'AnimationEffect', 'KeyframeEffect', 'AnimationTimeline', 'DocumentTimeline',
                       'CSSAnimation', 'CSSTransition'];
        const listed = (w) => names.filter((n) => {
          const d = Object.getOwnPropertyDescriptor(w, n);
          return !d || d.enumerable || !d.writable || !d.configurable;
        });
        return [listed(window), listed(document.querySelector('iframe').contentWindow)];
      })()
    JS
    expect(enumerable).to eq([[], []])
  end

  it 'starts an animation a script started only by a class, in the page and in a frame' do
    s = visit(<<~HTML, css: '#d { width: 10px; transition: width 300ms linear } #d.on { width: 50px }')
      <div id="d"></div><iframe id="f" srcdoc="<style>.b { opacity: 1; transition: opacity 300ms } .b.on { opacity: 0.2 }</style><div class=b id=x>x</div>"></iframe>
    HTML
    s.execute_script(<<~JS)
      const d = document.getElementById('d');
      d.ontransitionend = () => document.body.insertAdjacentHTML('beforeend', '<p id=done>done</p>');
      d.classList.add('on');
    JS
    expect(s).to have_css('#done', wait: 2)
    s.execute_script(<<~JS)
      const x = document.getElementById('f').contentDocument.getElementById('x');
      x.addEventListener('transitionend', () => document.body.insertAdjacentHTML('beforeend', '<p id=framedone>done</p>'));
      x.classList.add('on');
    JS
    expect(s).to have_css('#framedone', wait: 2)
    s.evaluate_script(<<~JS)
      (() => {
        const d = document.getElementById('d');
        d.ontransitionend = () => document.body.insertAdjacentHTML('beforeend', '<p id=evaldone>done</p>');
        d.classList.remove('on');
        return true;
      })()
    JS
    expect(s).to have_css('#evaldone', wait: 2)
  end

  # `:dir()` is the element's HTML DIRECTIONALITY, a state the engine matches like any other — a `dir=auto` scope's
  # from the first strong character of its text — and HTML's UA sheet sets `direction` from it (`[dir]:dir(rtl)`). So
  # a text edit that flips the scope restyles what matches, and what inherits from it (Chrome: ltr, then rtl).
  it 'matches :dir() by a dir=auto scope and restyles it when its text flips it' do
    s = visit('<div id="d" dir="auto"><p id="p">hello</p></div>', css: 'p:dir(rtl) { color: rgb(1, 2, 3) }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const p = document.getElementById('p');
        const read = () => [getComputedStyle(p).color, getComputedStyle(document.getElementById('d')).direction, getComputedStyle(p).direction];
        const before = read();
        p.firstChild.data = '\u05e9\u05dc\u05d5\u05dd';
        return before.concat(read());
      })()
    JS
    expect(got).to eq(['rgb(0, 0, 0)', 'ltr', 'ltr', 'rgb(1, 2, 3)', 'rtl', 'rtl'])
  end
end

# HTML's directionality steps an element takes by ITSELF: a telephone `<input>` with no valid `dir`
# is ltr in an rtl scope (a number reads left to right in any script), and a `<bdi>` whose `dir` is INVALID is auto —
# as one with none (Chrome and Firefox: `ltr` and `rtl`).
RSpec.describe 'directionality' do
  it "takes a telephone input's and an invalid-dir bdi's own direction" do
    html = '<!DOCTYPE html><div dir="rtl"><input id="t" type="tel"></div><div><bdi id="b" dir="foo">&#x5e9;&#x5dc;</bdi></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script("['t', 'b'].map((id) => { const e = document.getElementById(id); return [getComputedStyle(e).direction, e.matches(':dir(rtl)')]; })")
    expect(got).to eq([['ltr', false], ['rtl', true]])
  end

  # `dir=auto` by the first character of Bidi_Class L, R or AL — an Arabic-Indic digit (AN) and a Hebrew point (NSM)
  # are none, a leading LRM is L, Adlam R — skipping only an HTML element with a valid `dir` of its own (an SVG or MathML
  # `dir` is no such attribute, and sets no directionality); a shadow tree's `<slot>` ends the scan with its host's, a
  # `<slot>` in no shadow tree is scanned like any element, and an unassigned `<slot dir=auto>` reads its fallback.
  # Read through a `:dir()` RULE, so the style engine's own directionality answers in its mode (`matches()` is the JS
  # side's in both). Chrome and Firefox, every row: L L L R L L R R R R.
  it "resolves dir=auto by Bidi_Class and HTML's own steps" do
    html = '<!DOCTYPE html><meta charset="utf-8"><style>:dir(rtl) { color: rgb(255, 0, 0) } :dir(ltr) { color: rgb(0, 128, 0) }</style>' \
           '<div dir="auto"><span id="a">x</span>&#x5e9;&#x5dc;</div>' \
           '<div dir="auto">&#x663; abc<span id="b">x</span></div>' \
           '<div dir="auto">&#x200e;&#x5e9;&#x5dc;<span id="c">x</span></div>' \
           '<div dir="auto">&#x1e900;<span id="d">x</span></div>' \
           '<div dir="auto">&#x591;abc<span id="e">x</span></div>' \
           '<div dir="auto"><slot><span id="f">x</span>&#x5e9;&#x5dc;</slot></div>' \
           '<div dir="auto"><slot>&#x5e9;&#x5dc;</slot><span id="g">x</span></div>' \
           '<div dir="auto"><svg><text dir="ltr">&#x5e9;&#x5dc;</text></svg><span id="h">x</span></div>' \
           '<div dir="rtl"><svg><g id="i" dir="ltr"></g></svg></div>' \
           '<div id="host"></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const sr = document.getElementById('host').attachShadow({mode: 'open'});
        sr.innerHTML = '<style>:dir(rtl) { color: rgb(255, 0, 0) } :dir(ltr) { color: rgb(0, 128, 0) }</style><slot id="j" dir="auto">&#x5e9;&#x5dc;</slot>';
        const at = (e) => (getComputedStyle(e).color === 'rgb(255, 0, 0)' ? 'R' : 'L');
        return ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i'].map((id) => at(document.getElementById(id))).concat([at(sr.getElementById('j'))]).join(' ');
      })()
    JS
    expect(got).to eq('L L L R L L R R R R')
  end
end

# A style asked for between mutations is brought up to date for the element asked about alone — its ancestors' and its
# siblings' standing in the structural selectors read as it goes — and what else a mutation reached waits for the next
# flush. (CSIM_STYLE_VERIFY holds each answer against styling the whole document again.)
RSpec.describe 'style asked for between mutations', engine_global: true do
  around do |example|
    saved = ENV['CSIM_STYLE_VERIFY']
    ENV['CSIM_STYLE_VERIFY'] = '1'
    example.run
  ensure
    ENV['CSIM_STYLE_VERIFY'] = saved
  end

  def session_of(css, body = '')
    html = "<!DOCTYPE html><meta charset=utf-8><style>#{css}</style><section id=s>#{body}</section>"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # Children put in, taken out, renamed and moved one at a time, one of them asked about after each, and all at the end.
  it 'answers for one element as for all, under each structural selector', :aggregate_failures do
    selectors = [
      'p + p', 'p ~ .x', 'p:nth-child(odd)', 'p:nth-last-child(3n)', 'p:nth-of-type(2)', 'p:nth-child(2 of .x)', 'p:last-child', 'p:first-child > b',
      'p:only-child', 'p:has(b)', 'p:has(+ .x)', 'section:has(> .x) p', 'p:empty', '.x > b', 'section > * + * b'
    ]
    selectors.each do |selector|
      s = session_of("#{selector} { color: rgb(1, 2, 3); --w: 1 } p { --w: 0 }", '<p><b>b</b></p>' * 12)
      wrong = s.evaluate_script(<<~JS)
        (() => {
          const at = (e) => getComputedStyle(e).color + getComputedStyle(e).getPropertyValue('--w');
          const fresh = () => { const b = document.createElement('p'); b.innerHTML = '<b>c</b>'; return b };
          const steps = [
            (k) => k[4].remove(), (k) => k[2].before(fresh()), (k) => k[5].replaceWith(document.createElement('h2')),
            (k) => k[1].classList.add('x'), (k) => k[7].firstChild?.remove(), (k) => k[9].after(k[0]), (k) => k[3].classList.add('x'),
            (k) => k[1].classList.remove('x'), (k) => s.append(fresh(), fresh()), (k) => k[6].append(fresh())
          ];
          const wrong = [];
          for (let asked = 0; asked < 12; asked += 1) {
            for (const step of steps) {
              step(s.children);
              at(s.children[(asked * 5) % s.children.length]);
            }
            const now = [...s.querySelectorAll('*')].map(at);
            const copy = s.cloneNode(true);
            s.replaceWith(copy);
            const anew = [...copy.querySelectorAll('*')].map(at);
            copy.replaceWith(s);
            now.forEach((c, i) => { if (c !== anew[i]) wrong.push([asked, i, c, anew[i]]) });
          }
          return wrong;
        })()
      JS
      expect([selector, wrong]).to eq([selector, []])
    end
  end

  # …and an element never styled, beside others a flush was put off for.
  it 'styles an element put in after a flush was put off' do
    s = session_of('p + p { color: rgb(1, 2, 3) }', '<p>a</p><p>b</p><p>c</p><p>d</p>')
    expect(s.evaluate_script(<<~JS)).to eq(%w[1 1 1 1 0])
      (() => {
        const k = s.children, p = document.createElement('p');
        const at = (e) => getComputedStyle(e).color === 'rgb(1, 2, 3)' ? '1' : '0';
        at(k[3]);
        k[0].remove();
        at(k[2]);
        k[0].after(p);
        const first = at(p);
        return [first, at(k[2]), at(k[3]), at(p), at(k[0])];
      })()
    JS
  end

  # Several nodes put in at once, or taken out, between an element and the sibling its `:has()` asks for: each of the
  # new ones is beside others that are new.
  it 'follows :has(+ …) past several siblings put in or taken out at once', :aggregate_failures do
    {
      "b.after('x', document.createElement('i'), document.createElement('i'))"                                       => 'b',
      "b.insertAdjacentHTML('afterend', '<i></i><i></i><i></i>')"                                                     => 'b',
      "b.insertAdjacentHTML('afterend', '<i class=c></i><i></i>'); s.lastElementChild.remove()"                       => 'c',
      "b.after(document.createElement('i'), document.createElement('i')); s.replaceChildren(b, s.lastElementChild)"   => 'c'
    }.each do |change, now|
      s = session_of('b { color: rgb(0, 0, 1) } b:has(+ .c) { color: rgb(1, 2, 3) }', '<b id=b></b><div class=c></div>')
      before, after = s.evaluate_script("(() => { const at = () => getComputedStyle(b).color; const before = at(); #{change}; return [before, at()] })()")
      expect(before).to eq('rgb(1, 2, 3)')
      expect(after).to eq(now == 'c' ? 'rgb(1, 2, 3)' : 'rgb(0, 0, 1)'), change
    end
  end
end

# The cascade's own order of sheets: a `<style>` written after a `<link>` wins over it.
RSpec.describe 'style sheet order' do
  it 'cascades <style> and <link> in tree order' do
    html = '<!DOCTYPE html><link rel="stylesheet" href="/b.css"><style>.ord { color: rgb(0, 128, 0) }</style><p class="ord" id="p">p</p>'
    app = lambda {|env|
      env['PATH_INFO'] == '/b.css' ? [200, {'content-type' => 'text/css'}, ['.ord { color: rgb(255, 0, 0) }']] : [200, {'content-type' => 'text/html'}, [html]]
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script('getComputedStyle(document.getElementById("p")).color')).to eq('rgb(0, 128, 0)')
  end

  # An SVG `STYLE` is no style element (the local name is case-sensitive outside HTML), whatever its lowercase is.
  it 'applies no sheet from an element that is no style element' do
    html = '<!DOCTYPE html><svg id="s"></svg><p id="p">p</p>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    color = s.evaluate_script(<<~JS)
      (() => {
        const st = document.createElementNS('http://www.w3.org/2000/svg', 'STYLE');
        st.textContent = 'p { color: rgb(1, 2, 3) }';
        document.getElementById('s').append(st);
        return getComputedStyle(document.getElementById('p')).color;
      })()
    JS
    expect(color).to eq('rgb(0, 0, 0)')
  end
end
