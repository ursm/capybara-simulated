# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/poll_until'
require_relative 'support/session_teardown'

# Which elements take focus (HTML "focusable area", focus.rs) and where Tab takes it. Each figure is Chrome's on this
# machine (measured), and Firefox agrees: a `<details>` is no focus stop and its summary is (only the first summary of
# a details); a control in a closed `<details>`, a `visibility: hidden` one and one in an inert host's shadow tree take
# no focus, nor content assigned to a slot inside an inert element; an `<input>` in the SVG namespace is no control; a
# `tabindex` past the IDL `long` is no tabindex at all.
RSpec.describe 'focus' do
  def session_with(html)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{html}"]] })
    s.visit '/'
    s
  end

  it 'takes focus only to a focusable area' do
    s = session_with(<<~HTML)
      <details id=d1><summary id=s1>S</summary><input id=inclosed></details>
      <details id=d2 open><summary id=s2>S2</summary><summary id=s3>S3</summary></details>
      <summary id=s4>loose</summary>
      <input id=vh style="visibility:hidden">
      <div id=big tabindex="99999999999">big</div>
      <div id=inerthost inert></div>
      <div id=slothost><input id=slotted></div>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const takes = (el) => { document.activeElement.blur(); el.focus(); return document.activeElement === el; };
        const svgInput = document.body.appendChild(document.createElementNS('http://www.w3.org/2000/svg', 'input'));
        const sr = document.getElementById('inerthost').attachShadow({mode: 'open'});
        sr.innerHTML = '<button>b</button>';
        document.getElementById('slothost').attachShadow({mode: 'open'}).innerHTML = '<div inert><slot></slot></div>';
        const ids = ['d1', 's1', 'inclosed', 'd2', 's2', 's3', 's4', 'vh', 'big', 'slotted'];
        return ids.map((id) => takes(document.getElementById(id))).concat([takes(svgInput), takes(sr.firstChild), big.tabIndex]);
      })()
    JS
    expect(got).to eq([false, true, false, false, true, false, false, false, false, false, false, false, -1])
  end

  # The focus ring is a pixel wide (`outline: 1px auto`, Chrome's UA style sheet and Firefox's; HTML's suggests a plain
  # `auto`, of the initial 3px), so focusing an element changes its `outline-width`: what a transition of it runs from.
  it 'outlines the focused element a pixel wide' do
    s = session_with('<input id=i style="transition: outline-width 50ms">')
    s.execute_script("i.offsetWidth; i.addEventListener('transitionend', (e) => { window.ended = e.propertyName; }); i.focus()")
    expect(poll_until { s.evaluate_script('window.ended') }).to eq('outline-width')
    expect(s.evaluate_script('(({outlineStyle, outlineWidth}) => [outlineStyle, outlineWidth])(getComputedStyle(i))')).to eq(%w[auto 1px])
  end

  # The fallback content of a canvas being rendered takes focus, but for what would have no box there, or one that can't
  # (Chrome and Firefox).
  it 'takes focus to the fallback content of a canvas, where its style lets it' do
    s = session_with(<<~HTML)
      <canvas>
        <div id=a tabindex=1>a</div>
        <div id=b tabindex=1 style="display:none">b</div>
        <div style="display:none"><div id=c tabindex=1>c</div></div>
        <div id=d tabindex=1 style="visibility:hidden">d</div>
        <div id=e tabindex=1 style="display:contents">e</div>
        <details><summary id=f>f</summary><div id=g tabindex=1>g</div></details>
        <div style="content-visibility:hidden"><div id=h tabindex=1>h</div></div>
        <div style="visibility:hidden"><div id=i tabindex=1 style="visibility:visible">i</div></div>
      </canvas>
    HTML
    focused = s.evaluate_script(<<~JS)
      [...'abcdefghi'].filter((id) => { const el = document.getElementById(id); el.focus(); return document.activeElement === el; })
    JS
    expect(focused).to eq(%w[a f i])
  end

  # HTML: "the element is either being rendered, delegating its rendering to its children, or being used as relevant canvas fallback
  # content", the second one of `display: contents`, which neither Chrome 159 nor Firefox 162 focuses yet (whatwg/html#9425,
  # crbug.com/1366037: Chrome has it behind a flag).
  it 'takes focus to an element of no box of its own, by Tab too' do
    s = session_with('<button id=a style="display: contents">a</button><div id=b tabindex=0 style="display: contents">b</div><button id=c>c</button>')
    expect(s.evaluate_script('[a, b].map((e) => { e.focus(); return document.activeElement === e; })')).to eq([true, true])
    s.execute_script('b.blur(); a.focus()')
    focused = 2.times.map { s.send_keys(:tab); s.evaluate_script('document.activeElement.id') }
    expect(focused).to eq(%w[b c])
  end

  # An element made in a frame's document and adopted into this one is focused in this one, and a host adopted so keeps
  # delegating focus: Tab goes on into its shadow tree.
  it 'focuses an element adopted from a frame where it is now' do
    s = session_with('<button id=before>before</button><iframe></iframe>')
    got = s.evaluate_script(<<~JS)
      (() => {
        const frameDoc = document.querySelector('iframe').contentDocument;
        const x = document.body.appendChild(frameDoc.createElement('input'));
        x.focus();
        const focusedHere = document.activeElement === x;
        const host = frameDoc.createElement('div');
        host.tabIndex = 0;
        host.attachShadow({mode: 'open', delegatesFocus: true}).innerHTML = '<input id=inner>';
        document.body.insertBefore(host, document.querySelector('iframe'));
        return focusedHere;
      })()
    JS
    expect(got).to be(true)
    s.find(:css, '#before').click
    s.send_keys(:tab)
    expect(s.evaluate_script("document.activeElement.shadowRoot && document.activeElement.shadowRoot.activeElement.id")).to eq('inner')
  end

  # `tabIndex` with no `tabindex`: 0 for the elements HTML lists — an SVG `<a>`, and a `<summary>` only as its details'
  # summary, included — and for an `<audio>` or a `<video>`, controls or none, which the list leaves out and Chrome 159 and
  # Firefox 162 both answer 0 for; -1 for the rest.
  it 'defaults tabIndex by the HTML list, and to 0 for a media element' do
    s = session_with(<<~HTML)
      <a id=a1 href="#">a</a><a id=a2>a</a><button id=b>b</button><iframe id=f></iframe><object id=o></object>
      <details id=d><summary id=s1>x</summary><summary id=s2>y</summary></details><summary id=s3>z</summary>
      <embed id=e src="x"><video id=v controls></video><div id=ce contenteditable>ce</div>
      <svg><a id=sa><text>t</text></a></svg>
    HTML
    got = s.evaluate_script(<<~JS)
      ['a1', 'a2', 'b', 'f', 'o', 'd', 's1', 's2', 's3', 'e', 'v', 'ce', 'sa'].map((id) => document.getElementById(id).tabIndex)
        .concat([document.createElementNS('http://www.w3.org/2000/svg', 'input').tabIndex,
                 document.createElementNS('http://www.w3.org/1999/xhtml', 'BUTTON').tabIndex,
                 new Audio().tabIndex, document.createElement('video').tabIndex])
    JS
    expect(got).to eq([0, 0, 0, 0, 0, -1, 0, -1, -1, -1, 0, -1, 0, -1, -1, 0, 0])
  end

  # HTML "get the focusable area" of a shadow host that delegates focus: the focused element where it is under the host
  # already (slotted, or in a nested shadow tree), else its focus delegate — the tree's first `autofocus` descendant
  # standing for a focusable area (a nested delegating host its own), not one of a nested tree's, else its first
  # descendant standing for one. Chrome 2026-10-10, each of these (Firefox agrees on T1, T2, T5, T6).
  it 'focuses what a host that delegates focus stands for' do
    s = session_with('')
    got = s.evaluate_script(<<~'JS')
      (() => {
        function deepActive() { let a = document.activeElement; while (a && a.shadowRoot && a.shadowRoot.activeElement) a = a.shadowRoot.activeElement; return a ? (a.id || a.tagName) : null; }
        function mk(html, df = true) { const h = document.createElement('div'); h.className = 'h'; document.body.append(h); h.attachShadow({ mode: 'open', delegatesFocus: df }).innerHTML = html; return h; }
        function nested(host, sel, html, df) { const n = host.shadowRoot.querySelector(sel); n.attachShadow({ mode: 'open', delegatesFocus: df }).innerHTML = html; return n; }
        function run() {
          const r = {};
          // T1 focused slotted light child
          let h = mk('<input id=a><slot></slot>'); h.innerHTML = '<input id=lb>'; h.querySelector('#lb').focus(); h.focus(); r.T1_slotted_focused = deepActive(); h.remove();
          // T2 focused elem inside nested non-delegating focusable host
          h = mk('<input id=a><div id=nh tabindex=-1></div>'); nested(h, '#nh', '<input id=ni>', false); h.shadowRoot.querySelector('#nh').shadowRoot.querySelector('#ni').focus(); r.T2_before = deepActive(); h.focus(); r.T2_nested_nondelegating = deepActive(); h.remove();
          // T3 autofocus inside nested NON-delegating host
          h = mk('<div id=nh></div><input id=y>'); nested(h, '#nh', '<input id=x autofocus>', false); document.body.focus(); document.activeElement.blur(); h.focus(); r.T3 = deepActive(); h.remove();
          // T4a slot fallback, no assigned
          h = mk('<slot><input id=fb></slot><input id=after>'); h.focus(); r.T4a_fallback = deepActive(); h.remove();
          // T4b slot fallback with assigned (fallback not rendered)
          h = mk('<slot><input id=fb></slot><input id=after>'); h.innerHTML = '<input id=lc>'; h.focus(); r.T4b_fallback_assigned = deepActive(); h.remove();
          // T5 autofocus on a delegating nested host
          h = mk('<input id=first><div id=xi autofocus></div>'); nested(h, '#xi', '<input id=inner1>', true); h.focus(); r.T5_autofocus_host = deepActive(); h.remove();
          // T6 autofocus deep in a nested delegating host (host no autofocus)
          h = mk('<input id=first><div id=xi></div>'); nested(h, '#xi', '<input id=i1><input id=i2 autofocus>', true); h.focus(); r.T6_nested_autofocus = deepActive(); h.remove();
          // T7 disabled / hidden / inert
          h = mk('<input id=dis disabled><input id=hid hidden><div inert><input id=inr></div><input id=vh style="visibility:hidden"><input id=ok>'); h.focus(); r.T7 = deepActive(); h.remove();
          // T8 nested delegating host whose shadow has a focused element, from outer focus
          h = mk('<input id=first><div id=xi></div>'); const xi = nested(h, '#xi', '<input id=i1><input id=i2>', true); xi.shadowRoot.querySelector('#i2').focus(); document.activeElement.blur(); h.focus(); r.T8_after_blur = deepActive(); h.remove();
          // T9 focused in nested delegating; host.focus again keeps
          h = mk('<input id=first><div id=xi></div>'); const xi2 = nested(h, '#xi', '<input id=i1><input id=i2>', true); xi2.shadowRoot.querySelector('#i2').focus(); h.focus(); r.T9_keep = deepActive(); h.remove();
          // T10 autofocus element that is not focusable followed by autofocus focusable
          h = mk('<input id=a1 autofocus disabled><input id=b><input id=a2 autofocus>'); h.focus(); r.T10 = deepActive(); h.remove();
          // T11 host itself focusable (tabindex) with delegatesFocus and no focusable in shadow
          h = mk('<span>t</span>'); h.tabIndex = 0; h.focus(); r.T11_host_tabindex_empty = deepActive(); h.remove();
          // T12 autofocus inside a slot fallback
          h = mk('<input id=first><slot><input id=fbaf autofocus></slot>'); h.focus(); r.T12 = deepActive(); h.remove();
          return r;
        }
        return run()
      })()
    JS
    expect(got).to eq(
      'T1_slotted_focused' => 'lb', 'T2_before' => 'ni', 'T2_nested_nondelegating' => 'ni', 'T3' => 'y',
      'T4a_fallback' => 'fb', 'T4b_fallback_assigned' => 'after', 'T5_autofocus_host' => 'inner1',
      'T6_nested_autofocus' => 'first', 'T7' => 'ok', 'T8_after_blur' => 'first', 'T9_keep' => 'i2', 'T10' => 'a2',
      'T11_host_tabindex_empty' => 'BODY', 'T12' => 'fbaf'
    )
  end
  # (…Chrome's and Firefox's, 2026-12-24)
  it 'stops at the controls in an editing host, whose links are text' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><input id=a>
        <div id=ed contenteditable>x <a id=l href="#x">link</a> <button id=b>b</button> <input id=i></div><input id=z>
        <script>window.L = []; addEventListener('focusin', (e) => L.push(e.target.id));</script>
      HTML
    })
    s.visit '/'
    s.execute_script('a.focus()')
    4.times { s.send_keys :tab }
    expect(s.evaluate_script('L')).to eq(%w[a ed b i z])
    s.execute_script('l.focus()')
    expect(s.evaluate_script('document.activeElement.id')).to eq('z')
    s.execute_script("ed.replaceWith(Object.assign(document.createElement('option'), {id: 'o', contentEditable: 'true'})); a.focus()")
    s.send_keys :tab
    expect(s.evaluate_script('document.activeElement.id')).to eq('o')
  end

  # The scrollable region of an element is a focusable area (HTML §6.6.2) though it has no `tabindex`: `focus()`, `autofocus`,
  # a dialog opening and the keyboard focus one its user scrolls that has something to scroll to, and no press does. Chrome
  # 159 and Firefox 162, 2026-12-30, but where it says.
  it 'takes focus to what scrolls, and by the keyboard' do
    s = session_with(<<~HTML)
      <style>.s { width: 100px; height: 60px; overflow: auto } .t { height: 200px }</style><button id=first>f</button>
      <div class=s id=plain><div class=t id=in>x</div></div>
      <div class=s id=holds><div class=t><button id=held>h</button></div></div>
      <div class=s id=passes><div class=t><button tabindex=-1>i</button><button disabled>j</button></div></div>
      <div class=s id=negative tabindex=-1><div class=t>x</div></div>
      <div class=s id=hidden style="overflow:hidden"><div class=t>x</div></div>
      <div class=s id=fits style="overflow:scroll"><div>x</div></div>
      <div class=s id=across style="overflow:auto hidden"><div style="width:300px">x</div></div>
      <div class=s id=other style="overflow:hidden auto"><div style="width:300px">x</div></div>
      <div class=s id=outer><div class=t><div class=s id=inner><div class=t>x</div></div></div></div>
      <div class=s id=inert inert><div class=t>x</div></div>
      <button id=last>l</button><dialog id=dialog><div class=s id=opened><div class=t>x</div></div><button>k</button></dialog>
    HTML
    got = s.evaluate_script(<<~JS)
      [...document.querySelectorAll('.s')].filter((e) => { document.activeElement.blur(); e.focus(); return document.activeElement === e && e.tabIndex === -1; }).map((e) => e.id)
    JS
    expect(got).to eq(%w[plain holds passes negative across outer inner])

    s.execute_script('document.getElementById("first").focus()')
    # (…Firefox stops at the scrollers that hold a stop too, `holds` and `outer`; HTML leaves the order to the platform)
    active = 'document.activeElement.id || document.activeElement.localName'
    order  = Array.new(7) {
      s.driver.send_keys(:tab)
      s.evaluate_script(active)
    }
    expect(order).to eq(%w[plain held passes across inner last body])

    s.execute_script('document.getElementById("last").focus()')
    s.find('#in').click
    expect(s.evaluate_script(active)).to eq('body')

    # (…a dialog's first focusable area, HTML's; Firefox goes to the button)
    s.execute_script('document.getElementById("dialog").showModal()')
    expect(s.evaluate_script(active)).to eq('opened')
  end

  # (…a disabled fieldset's as HTML and Firefox have it; Chrome focuses none of a disabled control)
  it 'takes the focus to no disabled text area or list box that scrolls, and to what scrolls by a fraction of a pixel' do
    lines = (['line'] * 9).join("\n")
    s = session_with(<<~HTML)
      <!doctype html><meta charset=utf-8>
      <textarea id=area disabled rows=2>#{lines}</textarea>
      <select id=list disabled multiple size=2>#{'<option>x' * 9}</select>
      <fieldset id=set disabled style="height:40px;overflow:auto"><div style="height:200px"></div></fieldset>
      <div id=near style="height:40px;overflow:auto"><div style="height:40.1px"></div></div>
      <div id=even style="height:40px;overflow:auto"><div style="height:40px"></div></div>
    HTML
    focused = s.evaluate_script("['area', 'list', 'set', 'near', 'even'].filter((id) => { document.activeElement.blur(); document.getElementById(id).focus(); return document.activeElement.id === id; })")
    expect(focused).to eq(%w[set near])
    expect { s.find('#area', visible: :all).native.send_keys('k') }.to raise_error(StandardError)
    expect(s.evaluate_script('area.value')).to eq(lines)
  end

  # …which its keys scroll, and which has the focus until the next rendering update finds nothing left to scroll to.
  it 'scrolls the region the keyboard focused, and leaves one that scrolls no more' do
    s = session_with('<div id=r style="height:60px;overflow:auto"><div id=in style="height:200px">x</div></div>')
    s.driver.send_keys(:tab)
    s.driver.send_keys(:down)
    expect(s.evaluate_script('[document.activeElement.id, document.activeElement.matches(":focus-visible"), document.getElementById("r").scrollTop]')).to eq(['r', true, 40])
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      document.getElementById('in').style.height = '10px';
      const now = document.activeElement.id;
      requestAnimationFrame(() => requestAnimationFrame(() => done([now, document.activeElement.localName])));
    JS
    expect(got).to eq(%w[r body])
  end
end
