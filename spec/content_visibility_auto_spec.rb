# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# `content-visibility: auto` (CSS Containment 2 §4) and the last remembered size (CSS Sizing 4 §5.2): content_visibility.rs.
# The figures are Chrome 159's and Firefox 162's, measured 2026-12-31 in the vendored fonts, alike but where one is named. A
# box is near the viewport within one and a half viewports of it, as in Chrome; Firefox has half of one.
RSpec.describe 'content-visibility: auto' do
  # `#v` far down the page, or as `at` says, with a 100px `#g` in it.
  def auto(style: '', above: 9000, below: 9000, inner: '<div id="g" style="height:100px">text</div>')
    <<~HTML
      <div style="height:#{above}px"></div>
      <div id="v" style="content-visibility:auto;#{style}">#{inner}</div>
      <div style="height:#{below}px"></div>
    HTML
  end

  def open_page(body)
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0">
      #{body}
      <script>
        const seen = [];
        document.addEventListener('contentvisibilityautostatechange', (e) => seen.push(e.target.id + (e.skipped ? '-' : '+')), true);
        const frames = async (n = 3) => { for (; n > 0; n--) await new Promise(requestAnimationFrame); await new Promise((done) => setTimeout(done)); };
      </script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.current_window.resize_to 800, 600
    session.visit '/'
    session
  end

  # What the async function body `script` returns in a page of `body`.
  def answer(body, script)
    open_page(body).evaluate_async_script("const done = arguments[0]; (async () => { #{script} })().then(done, (e) => done(String(e)))")
  end

  describe 'the size of its box' do
    it 'is that of a box with nothing in it while it is far from the viewport' do
      expect(answer(auto, 'await frames(); return [v.offsetHeight, document.documentElement.scrollHeight]')).to eq([0, 18_000])
      expect(answer(auto(style: 'contain-intrinsic-size:auto 40px'), 'await frames(); return v.offsetHeight')).to eq(40)
      expect(answer(auto(style: 'height:30px'), 'await frames(); return v.offsetHeight')).to eq(30)
    end

    it 'is its contents\' within one and a half viewports of it' do
      heights = [1550, 1450, 850].map {|above| answer(auto(above:), 'await frames(); return v.offsetHeight') }
      expect(heights).to eq([0, 100, 100])
    end

    it 'is its contents\' in a scroller, or a frame, near what that shows' do
      in_scroller = ->(gap) { "<div style=\"height:200px;overflow:auto\">#{auto(above: 200 + gap)}</div>" }
      expect([850, 950].map {|gap| answer(in_scroller.(gap), 'await frames(); return v.offsetHeight') }).to eq([100, 0])
      in_frame = ->(gap) { "<iframe id=f style=\"height:200px\" srcdoc='#{auto(above: 200 + gap)}'></iframe>" }
      script   = 'const { document } = f.contentWindow; await frames(); return document.getElementById("v").offsetHeight'
      expect([850, 950].map {|gap| answer(in_frame.(gap), script) }).to eq([100, 0])
      far_frame = "<div style=\"height:5000px\"></div>#{in_frame.(0)}"
      expect(answer(far_frame, script)).to eq(0)
    end

    # Chrome's margin again, which a document of another origin has none of.
    it 'is none beside the viewport of a frame of another origin' do
      told  = '<script>setTimeout(() => parent.postMessage(v.offsetHeight, "*"), 200)</script>'
      frame = ->(gap) { "<iframe sandbox=allow-scripts style=\"height:200px\" srcdoc='#{auto(above: 200 + gap)}#{told}'></iframe>" }
      heard = [-50, 50].map {|gap|
        answer('<div id="host"></div>', "const heard = new Promise((done) => { onmessage = (e) => done(e.data) }); host.innerHTML = #{frame.(gap).to_json.gsub('</', '<\\/')}; return heard")
      }
      expect(heard).to eq([100, 0])
    end

    # Chrome's: of a box with no size, its edge there is enough.
    it 'is of a box that reaches the margin, not one at its edge' do
      got = answer("<div style=\"height:1500px\"></div>#{%w[a b].map {|id| "<div id=#{id} style=\"content-visibility:auto;contain-intrinsic-height:#{id == 'a' ? 0 : 50}px\"><div style=\"height:0\">text</div></div>" }.join}", <<~JS)
        await frames();
        return [a, b].map((e) => e.firstChild.checkVisibility({ contentVisibilityAuto: true }));
      JS
      expect(got).to eq([true, false])
    end

    it 'is as it was through a transition to `hidden`' do
      got = answer(auto(above: 0, style: 'transition:content-visibility 1s allow-discrete'), <<~JS)
        await frames();
        scrollTo(0, 8000);
        await frames();
        seen.length = 0;
        v.style.contentVisibility = 'hidden';
        await frames();
        return [v.offsetHeight, seen];
      JS
      expect(got).to eq([100, []])
    end

    # (…whose styles are settled over layouts of their own)
    it 'is that of nothing once it is `hidden`, on a page with container queries too' do
      queried = '<style>@container (min-width: 150px) { b { font-size: 30px } }</style><div style="container-type:inline-size"><b>text</b></div>'
      expect(answer(queried + auto(above: 0), 'await frames(); v.style.contentVisibility = "hidden"; return v.offsetHeight')).to eq(0)
    end

    it 'is asked about in every frame, and follows a scroll one frame later' do
      got = answer(auto, <<~JS)
        await frames();
        const at = [];
        scrollTo(0, 9000);
        at.push(v.offsetHeight);
        await new Promise(requestAnimationFrame);
        at.push(v.offsetHeight);
        await frames();
        at.push(v.offsetHeight);
        return at;
      JS
      expect(got).to eq([0, 0, 100])
    end

    # (…though nothing is laid out for the first two: scroll_stirs.rs)
    it 'follows a box around it: one turned, by a script or an animation, or fixed to the viewport' do
      heights = ->(style, *steps) { <<~JS }
        const at = [];
        around.style.cssText = '#{style}';
        await frames();
        for (const step of [#{steps.join(', ')}]) { await step(); await frames(4); at.push(v.offsetHeight); }
        return at;
      JS
      body   = "<div style=\"height:9000px\"></div><div id=around>#{auto(above: 0)}</div>"
      turned = ["() => { around.style.transform = 'translateY(-9000px)' }"]
      played = ["() => around.animate([{}, { transform: 'translateY(-9000px)' }], { duration: 100, fill: 'forwards' }).finished"]
      fixed  = ["() => { around.style.top = '0' }", "() => { v.firstChild.style.height = '70px' }"]
      expect(answer(body, heights.('', *turned))).to eq([100])
      expect(answer(body, heights.('', *played))).to eq([100])
      expect(answer(body, heights.('position:fixed;top:5000px', *fixed))).to eq([100, 70])
    end

    # Chrome, whose near boxes are those a clip leaves something of; Firefox looks at none.
    it 'follows a clip path as what it draws by changes' do
      page = '<svg width="0" height="0"><clipPath id="c"><rect id="r" height="500"></rect></clipPath></svg>'
      got  = answer("#{page}<div style=\"clip-path:url(#c)\">#{auto(above: 0)}</div>", <<~JS)
        await frames();
        const shown = () => g.checkVisibility({ contentVisibilityAuto: true }), was = shown();
        r.setAttribute('width', 500);
        await frames();
        return [was, shown()];
      JS
      expect(got).to eq([false, true])
    end

    # Chrome's, as in a page that holds them from the first: Firefox shows them all there.
    it 'is of one in another as that is laid out, shown' do
      got = answer('<style>.o, .i { content-visibility: auto }</style><div id="h"></div>', <<~JS)
        await frames();
        h.innerHTML = '<div class="o"><div style="height:900px"></div><div class="i"><div style="height:200px"></div></div></div>'.repeat(4);
        await frames(6);
        return [...h.children].map((o) => [o.offsetHeight, o.lastChild.offsetHeight]);
      JS
      expect(got).to eq([[1100, 200], [900, 0], [900, 0], [900, 0]])
    end

    it 'is none before the first frame, which has it before its resize observations' do
      got = answer('<div id="around"></div>', <<~JS)
        await frames();
        around.innerHTML = '<div id="v" style="content-visibility:auto"><div style="height:100px"></div></div>';
        const at = [v.offsetHeight];
        new ResizeObserver(([entry]) => at.push(entry.contentRect.height)).observe(v);
        await frames();
        return at;
      JS
      expect(got).to eq([0, 100])
    end

    it 'is as it was last seen, whatever becomes of its contents' do
      got = answer(auto(above: 0), <<~JS)
        await frames();
        scrollTo(0, 5000);
        await frames();
        g.style.height = '150px';
        await frames();
        const at = [v.offsetHeight, scrollY];
        scrollTo(0, 0);
        await frames();
        return [...at, v.offsetHeight];
      JS
      expect(got).to eq([100, 5000, 150])
    end

    it 'is forgotten as the property goes, or out of the document for a frame, and kept through display: none' do
      away = 'await frames(); scrollTo(0, 5000); await frames();'
      back = 'await frames(); return v.offsetHeight'
      expect(answer(auto(above: 0), "#{away} v.style.contentVisibility = 'visible'; v.offsetHeight; v.style.contentVisibility = 'auto'; g.style.height = '10px'; #{back}")).to eq(0)
      expect(answer(auto(above: 0), "#{away} v.style.display = 'none'; #{back.sub('return', "v.style.display = ''; await frames(); return")}")).to eq(100)
      moved = ->(wait) { "#{away} const box = v, next = v.nextSibling; box.remove(); #{wait} next.before(box); #{back}" }
      expect(['', 'await frames();'].map {|wait| answer(auto(above: 0), moved.(wait)) }).to eq([100, 0])
    end

    it 'is remembered by `contain-intrinsic-size: auto` for a hidden box too' do
      hidden = ->(size) { "<div id=v style=\"contain-intrinsic-size:#{size}\"><div style=\"height:100px\"></div></div>" }
      script = "await frames(); v.style.contentVisibility = 'hidden'; return v.offsetHeight"
      expect(['auto 30px', '30px'].map {|size| answer(hidden.(size), script) }).to eq([100, 30])
    end
  end

  describe 'what the user attends to in it' do
    it 'shows it at once: the focus' do
      got = answer(auto(inner: '<div style="height:100px"><button id="b">b</button></div>'), <<~JS)
        await frames();
        const at = [v.offsetHeight];
        b.focus({ preventScroll: true });
        at.push(v.offsetHeight);
        b.blur();
        at.push(v.offsetHeight);
        return at;
      JS
      expect(got).to eq([0, 100, 0])
    end

    it 'shows it at once: the selection, in it or across it' do
      got = answer("<p id=a>a</p>#{auto}<p id=z>z</p>", <<~JS)
        await frames();
        const at = [];
        const selection = getSelection();
        for (const [from, to] of [[g, g], [a, z], [a, a]]) {
          selection.setBaseAndExtent(from, 0, to, 1);
          at.push(v.offsetHeight);
        }
        return at;
      JS
      expect(got).to eq([100, 100, 0])
    end

    # (…all three of a selection of the first child alone, in Chrome)
    it 'shows it at once: the selection, of what is slotted into it or lies between, as the flat tree has them' do
      page = <<~HTML
        <p id="m">m</p><div style="height:9000px"></div>
        <div id="host"><b id="one">1</b><b id="two" slot="two">2</b></div><p id="n">n</p>
      HTML
      got = answer(page, <<~JS)
        const root = host.attachShadow({ mode: 'open' });
        root.innerHTML = '<div id="a"><slot></slot></div><div id="b">x</div><div id="c"><slot name="two"></slot></div><style>div { content-visibility: auto }</style>';
        await frames();
        const ends = [[host, 0, host, 2], [host, 1, host, 2], [host, 0, host, 1], [one, 0, two, 1], [m, 0, one, 1], [two, 0, n, 1], [n, 1, m, 0], [root, 1, root, 2]];
        return ends.map((range) => {
          getSelection().setBaseAndExtent(...range);
          return [...root.querySelectorAll('div')].filter((box) => box.offsetHeight > 0).map((box) => box.id).join('');
        });
      JS
      expect(got).to eq(%w[abc c a abc a c abc b])
    end

    it 'shows it at once: the selection, its range moved' do
      got = answer("<p id=a>a</p>#{auto}", <<~JS)
        await frames();
        getSelection().collapse(a, 0);
        const range = getSelection().getRangeAt(0), at = [];
        range.setEnd(g, 0);
        at.push(v.offsetHeight);
        range.setEnd(a, 0);
        at.push(v.offsetHeight);
        return at;
      JS
      expect(got).to eq([100, 0])
    end

    # Both; of the frame itself focused, Firefox's: Chrome shows it.
    it 'shows it not: the focus in a frame' do
      got = answer(auto(inner: '<iframe id="f" srcdoc="<input id=i>"></iframe>'), <<~JS)
        await frames();
        f.contentDocument.getElementById('i').focus({ preventScroll: true });
        return [document.activeElement.id, v.offsetHeight];
      JS
      expect(got).to eq(['f', 0])
    end

    it 'shows it at once, a dialog of it in the top layer, until a frame after that closes' do
      got = answer(auto(inner: '<div style="height:100px"></div><dialog id="d">d</dialog>'), <<~JS)
        await frames();
        d.showModal();
        d.blur();
        const at = [v.offsetHeight];
        d.close();
        at.push(v.offsetHeight);
        await frames();
        return [...at, v.offsetHeight];
      JS
      expect(got).to eq([100, 100, 0])
    end

    it 'shows it until a frame after a dialog of it is removed' do
      got = answer(auto(inner: '<div style="height:100px"></div><dialog id="d">d</dialog>'), <<~JS)
        await frames();
        d.showModal();
        d.remove();
        const at = [v.offsetHeight];
        await frames();
        return [...at, v.offsetHeight];
      JS
      expect(got).to eq([100, 0])
    end

    # Chrome's; Firefox shows it.
    it 'shows it no more as it is taken out of the page with the focus, and put back' do
      got = answer(auto(inner: '<div style="height:100px"><button id="b">b</button></div>'), <<~JS)
        await frames();
        b.focus({ preventScroll: true });
        const box = v, next = v.nextSibling, at = [v.offsetHeight];
        box.remove();
        next.before(box);
        return [...at, v.offsetHeight];
      JS
      expect(got).to eq([100, 0])
    end

    it 'shows it as what it has is moved into it, and out' do
      got = answer("<p id=out><button id=b>b</button></p>#{auto}", <<~JS)
        await frames();
        b.focus({ preventScroll: true });
        const at = [];
        for (const parent of [v, out, v]) {
          parent.moveBefore(b, null);
          at.push(g.checkVisibility({ contentVisibilityAuto: true }));
        }
        return at;
      JS
      expect(got).to eq([true, false, true])
    end

    # Chrome's, and css-anchor-position-1 §2.5's; Firefox skips it.
    it 'shows it while a box shown elsewhere is placed by something in it' do
      placed = '<div id="p" style="position:absolute;top:0;position-anchor:--a;left:anchor(right)">p</div>'
      anchor = '<div id="g" style="height:100px;width:80px;anchor-name:--a">text</div>'
      got    = answer("#{auto(above: 0, inner: anchor)}#{placed}", <<~JS)
        await frames();
        scrollTo(0, 8000);
        await frames();
        const at = [p.offsetLeft, g.checkVisibility({ contentVisibilityAuto: true })];
        p.style.display = 'none';
        await frames();
        return [...at, g.checkVisibility({ contentVisibilityAuto: true })];
      JS
      expect(got).to eq([80, true, false])
    end

    it 'is shown before the page scrolls to it' do
      inner = '<div style="height:400px">text</div><p id="t" style="margin:0;height:20px">target</p>'
      ['t.scrollIntoView()', "location.hash = 't'"].each do |script|
        got = answer(auto(inner:), "await frames(); #{script}; return [v.offsetHeight, scrollY, t.getBoundingClientRect().top]")
        expect(got).to eq([420, 9400, 0])
      end
    end
  end

  describe 'contentvisibilityautostatechange' do
    it 'tells of each change, and what it is first' do
      got = answer("#{auto(above: 0)}<div id=w style=\"content-visibility:auto\">w</div>", <<~JS)
        await frames();
        scrollTo(0, 9000);
        await frames();
        return seen;
      JS
      expect(got).to eq(%w[v+ w- v- w+])
    end

    # Firefox; Chrome tells nothing of the inner one as the selection goes.
    it 'tells of one in another that is shown and skipped with it' do
      got = answer(auto(inner: '<div id="i" style="content-visibility:auto"><p id="g">text</p></div>'), <<~JS)
        await frames();
        seen.length = 0;
        getSelection().collapse(g, 0);
        getSelection().removeAllRanges();
        await frames();
        return seen;
      JS
      expect(got).to eq(%w[v+ i+ v- i-])
    end

    it 'tells nothing of one out of the document for a while' do
      got = answer("<div id=h>#{auto(above: 0)}</div>", <<~JS)
        await frames();
        const box = v;
        box.remove();
        await frames();
        h.prepend(box);
        await frames();
        return seen;
      JS
      expect(got).to eq(%w[v+])
    end

    it 'tells once of what it was not told in the document it came from' do
      got = answer("#{auto(above: 0, below: 0)}<iframe id=f srcdoc=\"\"></iframe>", <<~JS)
        await frames();
        const box = v, told = [], inner = f.contentDocument;
        for (const [name, doc] of [['page', document], ['frame', inner]]) doc.addEventListener('contentvisibilityautostatechange', (e) => told.push([name, e.skipped]), true);
        inner.body.append(box);
        await frames(5);
        box.style.marginTop = '9000px';
        await frames(5);
        return told;
      JS
      expect(got).to eq([['frame', true]])
    end

    it 'has nothing left to do for a box that lost its box before what was determined took effect' do
      session = open_page("<div id=o>#{auto(above: 0)}</div>")
      session.execute_script('requestAnimationFrame(() => { scrollTo(0, 5000); requestAnimationFrame(() => { o.style.display = "none" }) })')
      60.times { session.driver.browser.advance_virtual_clock_ms 16 }
      expect(session.driver.browser.steps_pending?).to be_falsy
    end

    it 'tells nothing of a box in contents that are hidden, until they are shown' do
      session = open_page("<details id=o><summary>s</summary>#{auto(above: 0, below: 0)}</details>")
      30.times { session.driver.browser.advance_virtual_clock_ms 16 }
      expect(session.evaluate_script('seen')).to eq([])
      expect(session.driver.browser.steps_pending?).to be_falsy
      session.execute_script('o.open = true')
      5.times { session.driver.browser.advance_virtual_clock_ms 16 }
      expect(session.evaluate_script('seen')).to eq(['v+'])
    end

    it 'has a handler everywhere, and neither bubbles nor can be canceled' do
      got = answer(auto, <<~JS)
        const event = await new Promise((told) => { v.oncontentvisibilityautostatechange = told; scrollTo(0, 9000); });
        return [event.constructor.name, event.bubbles, event.cancelable, event.skipped, document.oncontentvisibilityautostatechange, window.oncontentvisibilityautostatechange];
      JS
      expect(got).to eq(['ContentVisibilityAutoStateChangeEvent', false, false, false, nil, nil])
    end
  end

  describe 'what a page reads of contents it skips' do
    it 'is measured as they would be shown, but has no text, no hit and no visibility' do
      got = answer("<p>before</p>#{auto(style: 'height:20px')}", <<~JS)
        await frames();
        const box = g.getBoundingClientRect();
        return {
          height:  box.height,
          text:    [v.innerText, g.innerText, document.body.innerText.trim()],
          content: g.textContent,
          visible: [v, g].map((e) => e.checkVisibility({ contentVisibilityAuto: true })),
          plain:   g.checkVisibility(),
          size:    getComputedStyle(v).containIntrinsicSize,
          typed:   String(v.computedStyleMap().get('contain-intrinsic-width'))
        };
      JS
      expect(got).to eq(
        'height'  => 100,
        'text'    => ['', '', 'before'],
        'content' => 'text',
        'visible' => [true, false],
        'plain'   => true,
        'size'    => 'auto none',
        'typed'   => 'auto none'
      )
    end

    # As they were when something in them was last measured: Chrome. Firefox has the first measure for as long as they are
    # skipped, and the two are alike in the rest.
    it 'is in the scrollable overflow of the box once something in them is measured' do
      %w[auto hidden].each do |value|
        page = ->(script) { answer(auto(style: "content-visibility:#{value}", inner: '<div id="g" style="width:900px;height:100px"><div id="p">text</div></div>'), "await frames(); #{script}") }
        size = '[v.scrollWidth, v.scrollHeight]'
        expect(page.("v.offsetHeight; getComputedStyle(g).color; return #{size}")).to eq([800, 0])
        ['g.offsetHeight', 'p.getBoundingClientRect()', 'getComputedStyle(g).height', 'const r = new Range(); r.selectNodeContents(p); r.getClientRects()'].each do |read|
          expect(page.("#{read}; const now = #{size}; await frames(); return [now, #{size}, document.documentElement.scrollWidth]")).to eq([[900, 100], [900, 100], 800]), "#{value}, #{read}"
        end
        expect(page.("g.offsetHeight; g.style.height = '200px'; const was = v.scrollHeight; g.offsetHeight; return [was, v.scrollHeight]")).to eq([100, 200])
        expect(page.("g.offsetHeight; v.style.display = 'none'; v.offsetHeight; v.style.display = ''; return v.scrollHeight")).to eq(0)
        expect(page.("g.offsetHeight; v.style.contentVisibility = 'visible'; v.offsetHeight; v.style.contentVisibility = '#{value}'; await frames(5); return v.scrollHeight")).to eq(0)
      end
    end

    # Both, but for the box's own size, which Firefox takes the measured contents with.
    it 'is no more as the box is laid out in another size or place, scrolls, or holds nothing' do
      {
        'v.replaceChildren()'                                                                     => [800, 0],
        'const box = v, parent = v.parentNode; box.remove(); parent.append(box)'                  => [800, 0],
        'v.style.display = "inline-block"'                                                        => [0, 0],
        'v.style.height = "300px"'                                                                => [800, 300],
        'v.style.width = "1200px"'                                                                => [1200, 0],
        'v.style.cssText += "overflow:auto;height:50px"; g.style.height = "2000px"; g.offsetTop' => [900, 2000]
      }.each do |change, size|
        got = answer(auto(inner: '<div id="g" style="width:900px;height:100px"></div>'), "await frames(); g.offsetHeight; #{change}; return [v.scrollWidth, v.scrollHeight]")
        expect(got).to eq(size), change
      end
    end

    it 'is, of a box in another, in that of the inner one alone' do
      got = answer(auto(inner: '<div id="u" style="content-visibility:auto"><div id="g" style="height:100px"></div></div>'), <<~JS)
        await frames();
        g.offsetHeight;
        return [v.scrollHeight, u.scrollHeight];
      JS
      expect(got).to eq([0, 100])
    end

    it 'is no resize, and no intersection, until they are shown' do
      %w[auto hidden].each do |value|
        got = answer(auto.sub('content-visibility:auto', "content-visibility:#{value}"), <<~JS)
          await frames();
          const at = [];
          new ResizeObserver(([entry]) => at.push(entry.contentRect.height)).observe(g);
          new IntersectionObserver(([entry]) => at.push(entry.isIntersecting), { rootMargin: '100000px' }).observe(g);
          await frames();
          g.style.height = '120px';
          await frames();
          v.style.contentVisibility = 'visible';
          await frames();
          return at;
        JS
        expect(got).to eq([false, 120, true])
      end
    end

    describe 'of their animations and transitions' do
      # `#g` moved 100px in a second by `kind`, `heard` of what that tells, and `now()`: the state and time of it, and where its style
      # has `#g`.
      def animated(kind, script, **page)
        start = {
          animation:  'g.className = "slides"; const it = g.getAnimations()[0];',
          transition: 'g.className = "eases"; getComputedStyle(g).marginLeft; g.style.marginLeft = "100px"; const it = g.getAnimations()[0];',
          script:     'const it = g.animate([{marginLeft: 0}, {marginLeft: "100px"}], {duration: 1000, fill: "forwards"}); it.onfinish = () => heard.push("finish");'
        }
        style = <<~HTML
          <style>
            @keyframes slide { from { margin-left: 0 } to { margin-left: 100px } }
            .slides { animation: slide 1s linear forwards }
            .eases { transition: margin-left 1s linear }
          </style>
        HTML
        answer(style + auto(**page), <<~JS)
          const heard = [];
          for (const type of ['animationstart', 'animationend', 'transitionstart', 'transitionend']) document.addEventListener(type, () => heard.push(type));
          const wait = (ms) => new Promise((done) => setTimeout(done, ms));
          const near = (n, step) => Math.round(n / step) * step;
          await frames();
          #{start.fetch(kind)}
          let finished = false;
          it.finished.then(() => { finished = true });
          const now = () => [it.playState, near(it.currentTime, 200), near(parseFloat(getComputedStyle(g).marginLeft), 20), finished, heard.splice(0)];
          #{script}
        JS
      end

      # Where css-contain-2 §4 has them "not advance in their timeline".
      it 'lets one that was running run on, and tells of it, and shows it, once they are shown again' do
        script = <<~JS
          await wait(400);
          scrollTo(0, 9000);
          await wait(1200);
          const away = [...now(), document.getAnimations().length];
          scrollTo(0, 0);
          await frames(5);
          return [away, now()];
        JS
        expect(animated(:animation, script, above: 0)).to eq([['finished', 1600, 40, false, ['animationstart'], 1], ['finished', 1000, 100, true, ['animationend']]])
        expect(animated(:transition, script, above: 0)).to eq([['finished', 1600, 40, false, ['transitionstart'], 1], ['finished', 1000, 100, true, ['transitionend']]])
        expect(animated(:script, script, above: 0)).to eq([['finished', 1000, 100, true, ['finish'], 1], ['finished', 1000, 100, true, []]])
      end

      it 'does as much where the contents of a box are hidden as one runs' do
        script = <<~JS
          await wait(400);
          v.style.contentVisibility = 'hidden';
          await wait(400);
          const away = now();
          v.style.contentVisibility = 'visible';
          await frames(5);
          return [away, now()];
        JS
        shown = {animation: 'animationstart', transition: 'transitionstart'}.map {|kind, started| [animated(kind, script, above: 0), started] }
        expect(shown).to all(satisfy {|(away, back), started| away == ['running', 800, 40, false, [started]] && back == ['running', 800, 80, false, []] })
        expect(animated(:script, script, above: 0).first).to eq(['running', 800, 80, false, []])
      end

      # Pending till then by the text, as in Firefox; Chrome has it run.
      it 'starts one made in them once they are shown, as of when a script read it' do
        script = <<~JS
          await wait(340);
          const away = [...now(), it.pending];
          scrollTo(0, 9000);
          await frames(5);
          const shown = now();
          await wait(800);
          return [away, shown, now()];
        JS
        expect(animated(:animation, script)).to eq([['running', 0, 0, false, [], true], ['running', 400, 40, false, ['animationstart']], ['finished', 1000, 100, true, ['animationend']]])
        expect(animated(:transition, script)).to eq([['running', 0, 0, false, [], true], ['running', 400, 40, false, ['transitionstart']], ['finished', 1000, 100, true, ['transitionend']]])
      end

      # …which neither engine makes before that: a section's entrance is seen as the user comes to it.
      it 'starts one nothing has read as they are shown' do
        style  = '<style>@keyframes slide { to { margin-left: 100px } } #g { animation: slide 1s linear forwards }</style>'
        script = <<~JS
          await new Promise((done) => setTimeout(done, 1500));
          %s
          await frames(5);
          const [it] = g.getAnimations();
          return [it.playState, it.currentTime < 200];
        JS
        shown = [
          [auto, 'scrollTo(0, 9000);'],
          ['<div id="v" style="content-visibility:hidden"><div id="g">text</div></div>', 'v.style.contentVisibility = "visible";'],
          ['<details id="v"><summary>more</summary><div id="g">text</div></details>', 'v.open = true;']
        ].map {|body, show| answer(style + body, format(script, show)) }
        expect(shown).to all(eq(['running', true]))
        read = 'getComputedStyle(g).marginLeft; await new Promise((done) => setTimeout(done, 1500)); scrollTo(0, 9000);'
        expect(answer(style + auto, format(script, read))).to eq(['finished', false])
      end

      # Firefox's, with the text; Chrome has it run on from there.
      it 'starts one a script has moved from where that left it' do
        script = 'await wait(300); it.currentTime = 200; await wait(600); scrollTo(0, 9000); await frames(5); return [it.playState, it.currentTime < 400]'
        expect(animated(:animation, script)).to eq(['running', true])
      end

      it 'cancels a transition that has ended in them, whose end nothing was told of' do
        cancel = 'heard.length = 0; document.addEventListener("transitioncancel", () => heard.push("cancel")); %s; await frames(5); return heard'
        script = "await wait(400); scrollTo(0, 9000); await wait(1200); #{cancel}"
        gone   = ['g.style.cssText = "transition:none;margin-left:7px"', 'g.style.display = "none"']
        expect(gone.map {|change| animated(:transition, format(script, change), above: 0) }).to all(eq(['cancel']))
      end

      it 'cancels one that loses its timeline' do
        script = <<~JS
          document.addEventListener('animationcancel', () => heard.push('cancel'));
          await wait(400);
          scrollTo(0, 9000);
          await wait(200);
          it.timeline = null;
          await frames();
          return [g.getAnimations().length, heard];
        JS
        expect(animated(:animation, script, above: 0)).to eq([0, %w[animationstart cancel]])
      end

      it 'tells at once of the whole of one that began and ended in them' do
        script = 'await wait(1200); const away = now(); scrollTo(0, 9000); await frames(5); return [away, now()]'
        expect(animated(:animation, script)).to eq([['running', 0, 0, false, []], ['finished', 1000, 100, true, %w[animationstart animationend]]])
      end
    end
  end

  describe 'contents that are hidden' do
    # Chrome's; Firefox lays the dialog out, and neither paints nor hits it.
    it 'have no box in the top layer' do
      got = answer('<div style="content-visibility:hidden"><dialog id="d">dialog</dialog></div>', <<~JS)
        d.showModal();
        return [d.offsetWidth, d.checkVisibility(), document.elementFromPoint(innerWidth / 2, innerHeight / 2) === d];
      JS
      expect(got).to eq([0, false, false])
    end

    it 'have no caret for a point on their box, which it is before' do
      got = answer('<div id="v" style="content-visibility:hidden;height:50px">text</div>', <<~JS)
        const { offsetNode, offset } = document.caretPositionFromPoint(5, 5);
        return [offsetNode.id, offset];
      JS
      expect(got).to eq(['v', 0])
    end

    it 'leave a fieldset and a multi-column box the size they have with nothing in them' do
      got = answer(<<~HTML, 'return [f.offsetHeight, e.offsetHeight, m.offsetWidth]')
        <fieldset id="f" style="content-visibility:hidden"><legend>legend</legend>text</fieldset><fieldset id="e"></fieldset>
        <div id="m" style="content-visibility:hidden;display:inline-block;columns:60px 2;column-gap:5px">text</div>
      HTML
      expect(got[0]).to eq(got[1])
      expect(got[2]).to eq(125)
    end
  end

  describe 'the paint of an SVG' do
    # Whether each 40px square down the page is blue, red being what it is drawn over.
    def blue?(squares)
      session = open_page(squares.map {|square| "<div style=\"height:40px;background:red\">#{square}</div>" }.join)
      Dir.mktmpdir {|dir|
        path = File.join(dir, 'shot.png')
        session.driver.save_screenshot path
        raster = Raster.read(path)
        squares.each_index.map {|i| raster[20, i * 40 + 20].first(3) == [0, 0, 255] }
      }
    end

    # Chrome's; Firefox draws by it.
    it 'draws nothing by a gradient in contents that are hidden' do
      gradient = ->(id) { "<svg width=0 height=0 style=display:block><linearGradient id=#{id}><stop stop-color=blue /></linearGradient></svg>" }
      square   = ->(id) { "<svg width=40 height=40 style=display:block><rect width=40 height=40 fill=\"url(##{id})\" /></svg>" }
      hidden   = ->(id) { "<div style=\"content-visibility:hidden;height:0\">#{gradient.(id)}</div>" }
      expect(blue?(["#{hidden.('a')}#{square.('a')}", "#{gradient.('b')}#{square.('b')}"])).to eq([false, true])
    end

    it 'has what an image of one says is `auto`, wherever it is' do
      div = '<div xmlns="http://www.w3.org/1999/xhtml" style="content-visibility:auto"><div style="height:40px;background:blue"></div></div>'
      svg = %(<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><foreignObject width="40" height="40">#{div}</foreignObject></svg>)
      expect(blue?(["<img style=display:block src=\"data:image/svg+xml,#{ERB::Util.url_encode(svg)}\">"])).to eq([true])
    end
  end

  # What Capybara sees through Selenium on Chrome 159 and Firefox 162: all of it.
  it 'hides nothing from a test, which finds, reads and uses what is in it' do
    session = open_page(auto(inner: <<~HTML))
      <p id="p">far text</p>
      <a href="#there" id="l">a link</a>
      <input id="i"><select id="s"><option>one</option><option>two</option></select>
      <button id="b" onclick="this.textContent = 'pressed'">press</button>
    HTML
    expect(session).to have_css('#p', text: 'far text')
    expect(session).to have_text('far text')
    expect(session.find('#v').text).to include('far text')
    session.click_button 'press'
    expect(session).to have_button('pressed')
    session.fill_in 'i', with: 'typed'
    session.select 'two', from: 's'
    expect(session.evaluate_script('[i.value, s.value]')).to eq(%w[typed two])
    session.click_link 'a link'
    expect(session.evaluate_script('location.hash')).to eq('#there')
  end

  # …and nothing of one that clips what is in it, which is 0 high until it is scrolled to: both.
  it 'has nothing to see where a skipped box of no height clips it' do
    session = open_page(auto(style: 'overflow:hidden'))
    session.driver.browser.advance_virtual_clock_ms(100)
    expect(session).to have_no_css('#g', wait: 0)
    session.execute_script('v.scrollIntoView()')
    expect(session).to have_css('#g')
  end
end
