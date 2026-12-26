# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# CSS Anchor Positioning 1 as a page lives with it (anchors.rs): scrolling, the position option kept, popovers, visibility,
# computed values and the CSSOM. Where the boxes stand still is in native_layout_anchor_spec.rb. What Chrome 159 and Firefox
# 162 both answer, but where an example says otherwise (measured 2026-12-26).
RSpec.describe 'anchor positioning' do
  # The containing block `o`, 200 x 200 at the page's corner; the anchor `a`, 60 x 20 at (100, 100); and `m`, 30 x 40.
  css = <<~CSS
    body { margin: 0; font: 10px/1 monospace }
    #o { position: relative; width: 200px; height: 200px }
    #a { position: absolute; left: 100px; top: 100px; width: 60px; height: 20px; anchor-name: --a; margin: 0; border: 0; padding: 0 }
    #m { position: absolute; position-anchor: --a; width: 30px; height: 40px; margin: 0; border: 0; padding: 0 }
  CSS
  helpers = <<~JS
    const R = (e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].map((v) => Math.round(v * 10) / 10) };
    const at = (e) => R(e).slice(0, 2);
    const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r))));
    const later = (ms) => new Promise((r) => setTimeout(r, ms));
  JS
  boxes = '<div id=o><div id=a></div><div id=m></div></div>'

  def session_of(body, css)
    html = "<!doctype html><meta charset=utf-8><style>#{css}</style>#{body}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] }).tap {|s| s.visit '/' }
  end

  # What `script`, run once the page has been shown, returns.
  define_method(:answers) do |script, styles = '', body: boxes|
    session_of(body, css + styles).evaluate_async_script(<<~JS)
      const done = arguments[0];
      #{helpers}
      (async () => { await frame(); return await (async () => { #{script} })(); })().then(done, (e) => done(String(e)));
    JS
  end

  define_method(:page) {|body, styles = ''| session_of(body, css + styles) }

  describe 'scrolling' do
    scroller = '<div id=o><div id=s style="overflow: auto; height: 150px"><div style="height: 80px"></div><div id=a style="position: static"></div><div style="height: 400px"></div></div><div id=m></div></div>'

    it 'takes a box along with its anchor' do
      expect(answers('const o = [at(m)]; s.scrollTop = 30; await frame(); return [...o, at(m)]', '#m { position-area: bottom }', body: scroller)).to eq([[15, 100], [15, 70]])
      expect(answers('const o = [at(m)]; s.scrollTop = 30; await frame(); return [...o, at(m)]', '#m { top: anchor(bottom); left: anchor(right) }', body: scroller)).to eq([[60, 100], [60, 70]])
    end

    it 'does so as the page is shown, not as it is scrolled' do
      script = 'const o = []; s.onscroll = () => o.push(at(m)); s.scrollTop = 30; o.push(at(m)); requestAnimationFrame(() => o.push(at(m))); await frame(); return [...o, at(m)]'
      expect(answers(script, '#m { position-area: bottom }', body: scroller)).to eq([[15, 100], [15, 100], [15, 100], [15, 70]])
    end

    it 'leaves a box where it is that is placed by another anchor than its default one' do
      expect(answers('s.scrollTop = 30; await frame(); return at(m)', '#m { position-anchor: none; top: anchor(--a bottom); left: 0 }', body: scroller)).to eq([0, 100])
    end

    it 'is in the computed value of the one inset of an axis' do
      expect(answers('s.scrollTop = 30; await frame(); const c = getComputedStyle(m); return [c.top, c.bottom]', '#m { top: anchor(bottom); left: 0 }', body: scroller)).to eq(['70px', '90px'])
    end

    it 'has taken it along by the time a user who scrolled reaches for it' do
      session = page(scroller.sub('id=m', 'id=m onclick="this.textContent = \'hit\'"'), '#m { position-area: bottom }')
      session.scroll_to(session.find('#a'), align: :top)
      expect(session.evaluate_script('[a, m].map((e) => e.getBoundingClientRect().y)')).to eq([0, 20])
      session.find('#m').click
      expect(session.find('#m').text).to eq('hit')
    end

    it 'takes a fixed box along with an anchor the page scrolls' do
      body = '<div style="height: 1500px"><div id=a></div><div id=m style="position: fixed"></div></div>'
      expect(answers('scrollTo(0, 50); await frame(); return [at(a), at(m)]', '#m { position-area: bottom }', body: body)).to eq([[100, 50], [115, 70]])
    end

    it 'takes the area along too, the next time the page is laid out' do
      # (…the text has the box carried on as it was, and so has Firefox until then; Chrome has it so at once)
      body   = '<div style="height: 1500px"><div id=a></div><div id=m style="position: fixed"></div></div>'
      script = 'const o = [innerHeight - at(m)[1]]; scrollTo(0, 50); await frame(); o.push(innerHeight - at(m)[1]); document.body.append("x"); return [...o, innerHeight - at(m)[1]]'
      expect(answers(script, '#m { position-area: right; align-self: end }', body: body)).to eq([40, 90, 40])
    end

    it 'stays where it was in a scroller a box is placed anew in' do
      scrolled = '<div id=o style="overflow: auto; height: 100px"><div id=a style="top: 60px"></div><div id=m></div></div>'
      ['m.style.width = "35px"', 'm.style.marginLeft = "3px"', 'm.style.height = "90px"'].each do |change|
        expect(answers("o.scrollTop = 60; await frame(); #{change}; return o.scrollTop".gsub('o.', 'm.parentNode.'), '#m { top: anchor(bottom); left: anchor(left); height: 80px }', body: scrolled)).to eq(60)
      end
      list = "<div id=o><div id=a></div><div id=m>#{'word ' * 40}</div></div>"
      expect(answers('m.scrollTop = 1000; await frame(); const was = m.scrollTop; m.style.marginTop = "3px"; return [was > 100, m.scrollTop - was]', '#m { width: anchor-size(width); overflow: auto; position-area: bottom }', body: list)).to eq([true, 0])
    end
  end

  describe 'the position option' do
    below = '#m { position-area: bottom; position-try-fallbacks: top }'
    moves = "const o = [at(m)[1]]; const show = async (y) => { a.style.top = y; o.push(at(m)[1]); await frame(); o.push(at(m)[1]) }; await show('170px'); await show('100px');"

    it 'is chosen as the page is shown, and kept while the box fits in it' do
      expect(answers("#{moves} return o", below)).to eq([120, 130, 130, 60, 60])
    end

    it 'is chosen from the first again for a box put back in the tree, or that is a box again' do
      expect(answers("#{moves} document.getElementById('o').append(m); return at(m)[1]", below)).to eq(120)
      # (…Chrome 60: it keeps the option where a style was read in between)
      expect(answers("#{moves} m.style.display = 'none'; a.offsetTop; m.style.display = ''; return at(m)[1]", below)).to eq(120)
      # (…Firefox 120: a box moved is still the box it was)
      expect(answers("#{moves} document.getElementById('o').moveBefore(m, null); return at(m)[1]", below)).to eq(60)
    end

    it 'is chosen again where another of the style\'s declarations moves' do
      # (…Chrome 60, for as long as the option fits: the text and Firefox forget it, §6.5.1)
      expect(answers("#{moves} m.style.width = '31px'; return at(m)[1]", below)).to eq(120)
      expect(answers("#{moves} m.style.color = 'red'; return at(m)[1]", below)).to eq(60)
    end

    it 'goes by the room there is once the scroller of the anchor has scrolled' do
      body = '<div id=o><div id=s style="overflow: auto; height: 200px"><div style="height: 170px"></div><div id=a style="position: static"></div><div style="height: 400px"></div></div><div id=m></div></div>'
      expect(answers('const o = [at(m)]; s.scrollTop = 150; await frame(); return [...o, at(m)]', below, body: body)).to eq([[15, 130], [15, 40]])
    end

    it 'follows its rule' do
      rules = '@position-try --t { position-area: right }'
      script = 'const o = [at(m)]; document.styleSheets[0].cssRules[5].style.positionArea = "left"; o.push(at(m)); document.styleSheets[0].deleteRule(5); o.push(at(m)); return o'
      expect(answers(script, "#m { position-area: top; height: 110px; position-try-fallbacks: --t } #{rules}")).to eq([[160, 55], [70, 55], [115, 0]])
    end

    crossed   = '#o { overflow: auto } #a { top: 90px } #m { position-area: top; height: auto; width: 100%; position-try-fallbacks: right, bottom } #q { container-type: inline-size } #q div { height: 120px } @container (width < 100px) { #q div { height: 50px } }'
    contained = '<div id=o><div id=a></div><div id=m><div id=q><div></div></div></div></div>'

    it 'is judged with what the box holds styled for the size it has in it' do
      # A container as wide as the box, whose height is by that. (Firefox first puts it where its content fitted before that
      # was styled again: `[0, 40, 200, 50]`.)
      expect(answers('const o = [R(m)]; await frame(); o.push(R(m)); a.style.top = "20px"; o.push(R(m)); await frame(); return [...o, R(m)]', crossed, body: contained)).to eq([[160, 75, 40, 50], [160, 75, 40, 50], [160, 5, 40, 50], [160, 5, 40, 50]])
    end

    it 'is judged so in a few passes', :engine_global do
      # (…where the container's size and the option each had the other settled anew)
      session = page(contained, crossed)
      passes  = session.evaluate_script('(() => { const passes = RustyRacer.steps.layoutPasses; const o = [passes()]; a.style.top = "20px"; m.offsetTop; return [...o, passes()] })()')
      expect(passes.max).to be <= 10
    end

    it 'is not kept for having been shown where it did not fit' do
      styles = '#m { position-area: top; height: 110px; position-try: most-height bottom }'
      script = 'const o = [at(m)[1]]; a.style.top = "120px"; a.parentNode.style.height = "400px"; return [...o, at(m)[1]]'
      expect(answers(script, styles)).to eq([0, 140])
    end

    it 'is the first of those with as much room' do
      # (…117.5px in either, which single precision has not quite the same)
      styles = '#c { height: 200px; position: relative } #a { left: 60px; top: 50px; width: 80px; height: 25px } #m { bottom: anchor(30%); height: 10px; width: 12px; position-try: most-height --t } @position-try --t { position-area: top; margin: 1px }'
      body   = '<div id=o style="overflow: auto; height: 140px"><div style="overflow: hidden; position: relative; height: 80px"><div id=m></div><div style="height: 60px"></div><div id=c><div id=a></div></div></div></div>'
      expect(answers('return at(m)', styles, body: body)).to eq([0, 107.5])
    end
  end

  describe 'two boxes' do
    it 'placed by one another are, one after the other in the tree' do
      body = '<div id=o><div id=p style="position: absolute; width: 10px; height: 10px; anchor-name: --p; left: anchor(--q right, 5px)"></div><div id=q style="position: absolute; width: 10px; height: 10px; anchor-name: --q; left: anchor(--p right, 50px)"></div></div>'
      expect(answers('return [at(p)[0], at(q)[0]]', body: body)).to eq([5, 15])
    end

    it 'of a chain follow the first anchor in one pass of the page' do
      body = "<div id=o><div id=a></div>#{(1..12).map {|i| "<div id=c#{i} style=\"position: absolute; width: 5px; height: 5px; anchor-name: --c#{i}; top: 0; left: anchor(--#{i == 1 ? 'a' : "c#{i - 1}"} right)\"></div>" }.join}</div>"
      expect(answers("const o = [at(c12)[0]]; a.style.left = '0'; return [...o, at(c12)[0]]", body: body)).to eq([215, 115])
    end
  end

  describe 'an anchor' do
    it 'that goes, comes back or is renamed is followed' do
      script = "const p = document.getElementById('o'), a = document.getElementById('a'), o = []; a.remove(); o.push(at(m)[0]); p.prepend(a); o.push(at(m)[0]); a.style.anchorName = 'none'; o.push(at(m)[0]); a.style.anchorName = '--z, --a'; o.push(at(m)[0]); a.style.display = 'none'; o.push(at(m)[0]); return o"
      expect(answers(script, '#m { left: anchor(right, 7px) }')).to eq([7, 160, 7, 160, 7])
    end

    it 'that sticks scrolls the page no further as the box beside it, first on the page, is laid out again' do
      body   = '<div id=m></div><div id=h><div id=a></div></div><div id=z></div><div style="height: 1500px"></div>'
      styles = '#h { position: sticky; top: 0; height: 20px } #a { position: static } #m { height: 15px; position-area: bottom }'
      script = <<~JS
        const told = [];
        for (let i = 1; i <= 3; i++) {
          scrollTo(0, 60 * i);
          await frame();
          z.style.height = i + 'px';
          told.push([...at(m), scrollY]);
        }
        return told;
      JS
      expect(answers(script, styles, body:)).to eq([[15, 20, 60], [15, 20, 120], [15, 20, 180]])
    end

    it 'an <svg> draws takes the box along as it is drawn elsewhere' do
      # (…Firefox and the text: Chrome takes no such anchor)
      body   = '<div id=o><svg width=100 height=100 style="position: absolute; left: 0; top: 0"><circle cx=20 cy=20 r=10 style="anchor-name: --c"></circle></svg><div id=m></div></div>'
      script = 'const o = [at(m)], c = document.querySelector("circle"); c.setAttribute("cx", 70); o.push(at(m)); c.style.r = "5px"; o.push(at(m)); return o'
      expect(answers(script, '#m { position-anchor: --c; position-area: right }', body: body)).to eq([[30, 0], [80, 0], [75, 0]])
    end

    it 'is found by a name of its own tree' do
      body = <<~HTML
        <div id=o><div id=h></div><div id=m></div></div>
        <script>
          h.attachShadow({mode: 'open'}).innerHTML = '<style>div { position: absolute; width: 10px; height: 10px } #i { anchor-name: --a; left: 50px } #n { left: anchor(--a right, 1px) }</style><div id=i></div><div id=n></div>';
        </script>
      HTML
      expect(answers('return [at(m)[0], at(h.shadowRoot.getElementById("n"))[0]]', '#m { left: anchor(right, 7px) }', body: body)).to eq([7, 60])
    end

    it 'is none of another document\'s' do
      body = %(<div id=a></div><iframe id=f style="border: 0" srcdoc="<style>body { margin: 0 } #m { position: absolute; left: anchor(--a right, 3px); top: 0; width: 9px; height: 9px }</style><div id=m></div>"></iframe>)
      expect(answers('while (!f.contentDocument.getElementById("m")) await later(10); return R(f.contentDocument.getElementById("m"))', body: body)).to eq([3, 0, 9, 9])
    end
  end

  # (Chrome's, by the text: an `anchor()` computes to a length, and `inherit` takes the computed value. Firefox has the
  # children inherit what the cascade alone made of it, `auto`.)
  describe 'what a box placed by an anchor has in it' do
    define_method(:child) do |style, script = '', styles = '#m { top: anchor(bottom); left: anchor(left); height: anchor-size(height) }'|
      body = "<div id=o><div id=a></div><div id=m><div id=k style=\"#{style}\"></div></div></div>"
      answers("#{script}; const s = getComputedStyle(k); return [...R(k), s.top, s.height]", styles, body:)
    end

    it 'inherits the lengths its anchor functions come to' do
      expect(child('position: relative; top: inherit; height: inherit')).to eq([100, 240, 30, 20, '120px', '20px'])
      expect(child('position: absolute; top: inherit; left: inherit; height: inherit; width: 5px')).to eq([200, 240, 5, 20, '120px', '20px'])
    end

    it 'inherits them through a child that does' do
      body = '<div id=o><div id=a></div><div id=m><div style="height: inherit"><b id=k style="display: block; height: inherit"></b></div></div></div>'
      expect(answers('return R(k)', '#m { top: anchor(bottom); left: 0; height: anchor-size(height) }', body:)).to eq([0, 120, 30, 20])
    end

    it 'inherits what its position option has' do
      styles = '#m { top: anchor(bottom); left: 0; height: 150px; position-try-fallbacks: --f } @position-try --f { top: 0; height: 42px }'
      expect(child('height: inherit', '', styles)).to eq([0, 0, 30, 42, 'auto', '42px'])
    end

    it 'follows it, and stops where it inherits no more' do
      expect(child('height: inherit', 'a.style.height = "33px"')).to eq([100, 133, 30, 33, 'auto', '33px'])
      expect(child('height: inherit', 'R(k); m.style.height = "50px"')).to eq([100, 120, 30, 50, 'auto', '50px'])
      expect(child('height: inherit', 'R(k); k.style.height = "7px"')).to eq([100, 120, 30, 7, 'auto', '7px'])
      expect(child('height: inherit', 'R(k); m.style.position = "static"')).to eq([0, 0, 30, 0, 'auto', '0px'])
    end
  end

  describe 'a popover' do
    menu = '<button id=a popovertarget=m>Menu</button><div id=m popover><button id=i onclick="document.title = \'picked\'">Item</button></div>'

    it 'has the button that opened it for an anchor' do
      session = page(menu, '#a { anchor-name: none } #m { position-anchor: auto; position-area: bottom span-right; width: 80px }')
      session.click_button 'Menu'
      expect(session.evaluate_script('(({x, y}) => [x, y])(m.getBoundingClientRect())')).to eq([100, 120])
      expect(session.evaluate_script('document.elementFromPoint(105, 125).closest("[popover]")?.id')).to eq('m')
      session.click_button 'Item'
      expect(session.title).to eq('picked')
    end

    it 'has the element showPopover() is given, and none after that' do
      # (…Firefox the same one still: HTML's hide popover algorithm sets the invoker to null)
      styles = '#a { anchor-name: none } #m { position-anchor: auto; inset: auto; left: anchor(right, 5px); top: anchor(top, 6px) }'
      expect(answers('m.showPopover({source: a}); const o = [at(m)]; m.hidePopover(); m.showPopover(); return [...o, at(m)]', styles, body: menu)).to eq([[160, 100], [5, 6]])
    end

    it 'comes to its place where its insets or its size have a transition' do
      # The value a transition ends at: Chrome runs one from an anchored value to the next (`transitionend` of `top`), Firefox
      # and we go there at once.
      styles = '#m { position-area: none; inset: auto; top: anchor(bottom); left: anchor(left); width: anchor-size(width); opacity: 0; transition: all 0.1s } #m:popover-open { opacity: 1 } @starting-style { #m:popover-open { opacity: 0; top: calc(anchor(bottom) + 30px) } }'
      expect(answers("m.showPopover(); await later(200); const o = [R(m), getComputedStyle(m).opacity]; a.style.top = '50px'; a.style.width = '70px'; await frame(); await later(200); return [...o, R(m)]", styles, body: menu)).to eq([[100, 120, 60, 40], '1', [100, 70, 70, 40]])
    end
  end

  describe 'position-visibility' do
    scroller = '<div id=o><div id=s style="overflow: auto; height: 60px"><div id=a style="position: static"></div><div style="height: 400px"></div></div><div id=m></div></div>'
    seen     = 'const seen = () => document.elementFromPoint(at(m)[0] + 5, at(m)[1] + 35) === m;'

    it 'hides a box whose anchor is scrolled out of sight, but to who asks for its style' do
      script = "#{seen} const o = [seen()]; s.scrollTop = 22; await frame(); o.push(seen(), getComputedStyle(m).visibility, m.checkVisibility({visibilityProperty: true})); s.scrollTop = 5; await frame(); return [...o, seen()]"
      expect(answers(script, '#m { position-area: right }', body: scroller)).to eq([true, false, 'visible', true, true])
      expect(answers(script, '#m { position-area: right; position-visibility: always }', body: scroller)).to eq([true, true, 'visible', true, true])
    end

    it 'keeps a user from a box hidden so' do
      session = page(scroller.sub('id=m', 'id=m onclick="document.title = \'hit\'"'), '#m { position-area: right }')
      session.scroll_to 0, 0
      session.execute_script 's.scrollTop = 30'
      session.evaluate_async_script 'requestAnimationFrame(() => setTimeout(arguments[0]))'
      expect(session.evaluate_script('document.elementFromPoint(65, 5).id')).not_to eq('m')
      expect { session.find('#m').click }.to raise_error(Capybara::Simulated::ElementNotInteractable, /is hidden by its `position-visibility`/)
    end

    it 'hides one that fits in no option, or that has no anchor' do
      overflow = '#m { position-area: top; height: 110px; position-visibility: no-overflow; position-anchor: --a }'
      expect(answers("#{seen} const o = [seen()]; m.style.height = '90px'; await frame(); return [...o, seen()]", overflow)).to eq([false, true])
      # `anchor-valid`, which Chrome 159 reads as its older name alone and Firefox as both.
      expect(answers("#{seen} const o = [seen()]; a.style.anchorName = 'none'; await frame(); return [...o, seen()]", '#m { position-area: top; position-visibility: anchor-valid }')).to eq([true, false])
    end
  end

  describe 'getComputedStyle()' do
    it 'has the insets in the area selected, the used sizes and margins, and the values of the option taken' do
      styles = '#m { position-area: top; height: 110px; width: anchor-size(height); position-try-fallbacks: --t } @position-try --t { position-area: right; margin-left: anchor-size(height) }'
      script = 'const c = getComputedStyle(m); return ["left", "top", "right", "bottom", "width", "height", "marginLeft", "positionArea", "positionTryFallbacks"].map((p) => c[p])'
      expect(answers(script, styles)).to eq(['0px', '0px', '0px', '0px', '20px', '110px', '20px', 'right', '--t'])
    end

    it 'has the fallback of an anchor function no layout resolves, or its property\'s initial value' do
      script = "const c = getComputedStyle(m), of = (css) => { m.style.cssText = css; return [c.left, c.width] }; return [of('position: static; left: anchor(left, 5px); width: anchor-size(width, 7px)'), of('display: none; left: anchor(left); width: anchor-size(width)')]"
      expect(answers(script)).to eq([%w[5px 7px], %w[auto auto]])
      # …as it is laid out with
      body = '<div style="width: calc(anchor-size(--n width, 30px) + 5px); height: calc(anchor-size(--n height, 3px) * 2); margin-left: anchor-size(--n width, 4px)"></div>'
      expect(answers('const e = document.body.firstElementChild; return [R(e), getComputedStyle(e).width]', body: body)).to eq([[4, 0, 35, 6], '35px'])
    end

    it 'has the values as the grammar writes them' do
      values = {
        'position-area'          => {'top center' => 'center top', 'block-start inline-end' => 'block-start inline-end', 'span-all top' => 'top', 'top left' => 'left top', 'start start' => 'start', 'top bottom' => nil, 'top start' => nil},
        'anchor-name'            => {'--a, --b' => '--a, --b', 'a' => nil},
        'anchor-scope'           => {'all' => 'all', '--x' => '--x'},
        'position-anchor'        => {'auto' => 'auto', '--x' => '--x', 'none' => 'none', '--x, --y' => nil},
        'position-try-fallbacks' => {'flip-block --x' => '--x flip-block', 'top, --x' => 'top, --x', 'top flip-block' => nil},
        'position-try-order'     => {'most-width' => 'most-width', 'most' => nil},
        'left'                   => {'anchor(right --x)' => 'anchor(--x right)', 'anchor(--x 20%, 3px)' => 'anchor(--x 20%, 3px)', 'calc(anchor(--x top) * 2)' => 'calc(2 * anchor(--x top))', 'anchor()' => nil},
        'width'                  => {'anchor-size(width --x)' => 'anchor-size(--x width)', 'anchor-size()' => 'anchor-size()', 'anchor(left)' => nil, 'anchor-size(, 1px)' => nil},
        'padding-left'           => {'anchor-size(width)' => nil},
        'justify-self'           => {'anchor-center' => 'anchor-center'},
        'justify-items'          => {'anchor-center' => nil}
      }
      values.each do |property, cases|
        script = "const e = document.createElement('div'); return #{cases.keys.to_json}.map((v) => { e.style.cssText = ''; e.style.setProperty('#{property}', v); return e.style.getPropertyValue('#{property}') || null })"
        expect([property, answers(script)]).to eq([property, cases.values])
      end
    end

    it 'has the initial values' do
      script = "const c = getComputedStyle(document.body); return ['anchor-name', 'anchor-scope', 'position-anchor', 'position-area', 'position-try-fallbacks', 'position-try-order', 'position-visibility'].map((p) => c.getPropertyValue(p))"
      expect(answers(script)).to eq(%w[none none normal none none normal anchor-visible])
    end
  end

  describe '@position-try' do
    it 'is a CSSPositionTryRule, of the properties that place a box alone' do
      styles = '@position-try --t { left: 1px; color: red; width: anchor-size(width) !important; --x: 1; margin: 2px; position-area: top }'
      script = <<~JS
        const r = document.styleSheets[0].cssRules[4], o = [r.constructor.name, r.name, r.style.constructor.name, r.cssText];
        r.style.left = '5px';
        r.style.setProperty('color', 'blue');
        r.style.width = '9px';
        return [...o, r.style.cssText, 'color' in r.style, r.style.length];
      JS
      expect(answers(script, styles)).to eq([
        'CSSPositionTryRule',
        '--t',
        'CSSPositionTryDescriptors',
        '@position-try --t { left: 1px; margin: 2px; position-area: top; }',
        'left: 5px; margin: 2px; position-area: top; width: 9px;',
        false,
        7
      ])
    end
  end
end
