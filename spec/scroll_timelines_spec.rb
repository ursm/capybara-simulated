# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Scroll-driven animations (Scroll-driven Animations 1, Web Animations 2): scroll_timelines.rs. The figures are Chrome 159's
# and Firefox 162's, measured 2026-12-31, alike but where one is named.
RSpec.describe 'scroll-driven animations' do
  # A page of `body`, with `@keyframes grow`, 0px to 100px wide.
  def open_page(body)
    html = <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0">
      <style>
        @keyframes grow { from { width: 0px } to { width: 100px } }
        #a { animation: grow linear both; height: 10px }
        #p::before { content: ''; display: block; height: 10px; animation: grow linear both; animation-timeline: scroll() }
      </style>
      #{body}
      <script>
        const frames = async (n = 3) => { for (; n > 0; n--) await new Promise(requestAnimationFrame); await new Promise((done) => setTimeout(done)); };
        const width = (el = a, pseudo) => Math.round(parseFloat(getComputedStyle(el, pseudo).width) * 100) / 100;
        const sweep = async (...offsets) => { const seen = []; await frames(); for (const y of offsets) { s.scrollTop = y; await frames(); seen.push(width()); } return seen; };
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

  # `inner` in a 200px scroller, `#s`, of 600px of content.
  def scroller(inner, style: '', content: '')
    "<div id=\"s\" style=\"width:200px;height:200px;overflow:auto;#{style}\"><div style=\"height:600px;#{content}\">#{inner}</div></div>"
  end

  def animated(style)
    "<div id=\"a\" style=\"#{style}\"></div>"
  end

  # `#a`, 50px high and 300px down `#s`.
  def passing(style = '', **)
    scroller("<div style=\"height:300px\"></div>#{animated("height:50px;animation-timeline:view();#{style}")}", **)
  end

  describe 'scroll()' do
    it 'has the animation as far on as the scroller around it is scrolled' do
      expect(answer(scroller(animated('animation-timeline:scroll()')), 'return sweep(0, 100, 200, 400, 50)')).to eq([0, 25, 50, 100, 12.5])
    end

    it 'goes from where the writing mode starts, along the axis it names' do
      from_start = ->(axis, style) { answer(scroller(animated("animation-timeline:scroll(#{axis})"), style:, content: 'width:600px'), 'await frames(); const seen = [width()]; s.scrollLeft = -100; await frames(); return [...seen, width()]') }
      expect(from_start.('inline', 'direction:rtl')).to eq([0, 25])
      expect(from_start.('x', 'direction:rtl')).to eq([0, 25])
      expect(from_start.('block', 'writing-mode:vertical-rl')).to eq([0, 25])
    end

    it 'goes up from the bottom of a column-reverse flex container' do
      reversed = "<div id=\"s\" style=\"height:200px;overflow:auto;display:flex;flex-direction:column-reverse\"><div style=\"height:600px;flex:none\">#{animated('animation-timeline:scroll()')}</div></div>"
      expect(answer(reversed, 'return sweep(0, -100)')).to eq([0, 25])
    end

    it 'takes the scroller itself, the page, and the scroller a pseudo-element or a slotted element is in' do
      itself = '<div id="a" style="animation-timeline:scroll(self);height:200px;overflow:auto"><div style="height:600px"></div></div>'
      expect(answer(itself, 'await frames(); a.scrollTop = 100; await frames(); return width()')).to eq(25)
      page = "#{scroller(animated('animation-timeline:scroll(root)'))}<div style=\"height:1000px\"></div>"
      expect(answer(page, 'await frames(); scrollTo(0, 300); await frames(); return width()')).to eq(50)
      pseudo = '<div id="s" style="width:200px;height:200px;overflow:auto"><div id="p" style="height:600px"></div></div>'
      expect(answer(pseudo, 'await frames(); s.scrollTop = 100; await frames(); return width(p, "::before")')).to eq(25)
      slotted = <<~JS
        h.attachShadow({mode: 'open'}).innerHTML = '<div id="t" style="height:200px;overflow:auto"><div style="height:600px"><slot></slot></div></div>';
        await frames(); h.shadowRoot.getElementById('t').scrollTop = 100; await frames(); return width();
      JS
      expect(answer("<div id=\"h\">#{animated('animation-timeline:scroll()')}</div>", slotted)).to eq(25)
    end

    it 'takes a scroller the box is laid out in, past one an absolutely positioned box is not' do
      outside = "<div style=\"position:relative;height:3000px\">#{scroller(animated('position:absolute;animation-timeline:scroll()'))}</div>"
      expect(answer(outside, 'return sweep(100)')).to eq([0])
    end

    it 'has no effect where nothing scrolls, nor while the scroller has no box, and is there again with it' do
      expect(answer(scroller(animated('width:70px;animation-timeline:scroll()'), content: 'height:100px'), 'await frames(); return [width(), a.getAnimations().length, a.getAnimations()[0].playState]')).to eq([70, 1, 'running'])
      script = <<~JS
        await sweep(200);
        s.style.display = 'none'; await frames();
        const seen = [getComputedStyle(a).width];
        s.style.display = ''; await frames(); seen.push(width());
        s.firstElementChild.style.height = '100px'; await frames(); seen.push(width());
        return seen;
      JS
      expect(answer(scroller(animated('width:70px;animation-timeline:scroll()')), script)).to eq(['70px', 50, 70])
    end
  end

  describe 'view()' do
    it 'has it as far on as the box is through the scrollport' do
      expect(answer(passing, 'return sweep(0, 100, 200, 300, 350, 400)')).to eq([0, 0, 40, 80, 100, 100])
    end

    # (…in a flex container that starts at its bottom, which Chrome and Firefox each measure another way, Chrome's from the top)
    it 'measures from where the scroller starts' do
      reversed = "<div id=\"s\" style=\"height:200px;overflow:auto;display:flex;flex-direction:column-reverse\"><div style=\"height:600px;flex:none\"><div style=\"height:300px\"></div>#{animated('height:50px;animation-timeline:view()')}</div></div>"
      expect(answer(reversed, 'return sweep(0, -50, -100, -200, -300)')).to eq([0, 0, 20, 60, 100])
    end

    it 'leaves its insets out of the scrollport, or the scroller\'s scroll-padding' do
      expect(answer(passing('animation-timeline:view(20px 40px)'), 'return sweep(120, 200, 300)')).to match([0, be_within(0.02).of(31.58), be_within(0.03).of(84.21)])
      expect(answer(passing(style: 'scroll-padding:30px 0 10px'), 'return sweep(120, 200, 300)')).to match([be_within(0.02).of(4.76), be_within(0.02).of(42.85), be_within(0.02).of(90.48)])
    end

    it 'goes by where the box is laid out: relatively positioned, not transformed' do
      expect(answer(passing('transform:translateY(50px)'), 'return sweep(200)')).to eq([40])
      expect(answer(passing('position:relative;top:50px'), 'return sweep(200, 350)')).to eq([20, 80])
    end

    it 'counts what a sticky box is held for as being on its way' do
      expect(answer(passing('position:sticky;top:20px'), 'return sweep(100, 200, 300, 350, 400)')).to eq([0, 20, 40, 50, 60])
      expect(answer(passing('position:sticky;bottom:20px'), 'return sweep(0, 100, 200, 350)')).to match([be_within(0.02).of(36.37), be_within(0.03).of(54.55), be_within(0.02).of(72.73), 100])
    end
  end

  describe 'the time of an animation' do
    it 'shares the range between its delay and its iterations, whatever they last' do
      at_half = ->(style, y = 100) { answer(scroller(animated("animation-timeline:scroll();#{style}")), "return sweep(#{y})") }
      expect(at_half.('animation-duration:1s')).to eq([25])
      expect(at_half.('animation-duration:1s;animation-delay:1s', 300)).to eq([50])
      expect(at_half.('animation-delay:1s')).to eq([25])
      expect(at_half.('animation-iteration-count:2')).to eq([50])
      expect(at_half.('animation-direction:reverse')).to eq([75])
      expect(at_half.('animation-duration:0s')).to eq([100])
    end

    it 'is in effect at both ends of the scroll range with no fill' do
      expect(answer(scroller(animated('width:7px;animation-timeline:scroll();animation-fill-mode:none')), 'return sweep(0, 400)')).to eq([0, 100])
    end

    it 'is held where it is while the animation is paused' do
      script = "const seen = await sweep(100); a.style.animationPlayState = 'paused'; await frames(); s.scrollTop = 300; await frames(); return [...seen, width()]"
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq([25, 25])
    end

    it 'follows a change of animation-timeline' do
      script = <<~JS
        const seen = await sweep(100);
        for (const timeline of ['none', 'scroll()', 'auto']) { a.style.animationTimeline = timeline; await frames(); seen.push(width()); }
        return seen;
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq([25, 100, 0, 100])
    end

    it 'fires the events as the box comes and goes' do
      script = <<~JS
        const seen = [];
        for (const type of ['start', 'end', 'cancel']) a.addEventListener('animation' + type, () => seen.push([type, s.scrollTop]));
        await sweep(100, 250, 100);
        return seen;
      JS
      expect(answer(scroller(animated('animation-timeline:scroll();animation-duration:1s;animation-delay:1s')), script)).to eq([['start', 250], ['end', 100]])
    end

    # (…Firefox's figures, a percentage's number; Chrome's are 0.0032 where these are 50)
    it 'has the elapsedTime of an event in percent' do
      script = <<~JS
        const seen = [];
        a.addEventListener('animationiteration', (e) => seen.push(e.elapsedTime));
        await sweep(100, 250, 100);
        return seen;
      JS
      expect(answer(scroller(animated('animation-timeline:scroll();animation-iteration-count:2')), script)).to eq([50, 50])
    end
  end

  describe 'when a timeline is looked at' do
    it 'is each rendering update: between two it is where the last left it' do
      script = <<~JS
        await frames();
        s.scrollTop = 200;
        const seen = [width()];
        await new Promise(requestAnimationFrame); seen.push(width());
        s.firstElementChild.style.height = '1000px'; seen.push(width());
        await new Promise(requestAnimationFrame); seen.push(width());
        await new Promise(requestAnimationFrame); seen.push(width());
        return seen;
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq([0, 50, 50, 25, 25])
    end

    it 'is the update that made it too, once its page is laid out' do
      script = <<~JS
        await sweep(100);
        const seen = await new Promise((done) => requestAnimationFrame(() => {
          s.firstElementChild.innerHTML = '<div id="a" style="width:70px;animation-timeline:scroll()"></div>';
          const seen = [width(s.querySelector('#a'))];
          setTimeout(() => done([...seen, width(s.querySelector('#a'))]));
        }));
        return seen;
      JS
      expect(answer(scroller('') + animated('display:none'), script)).to eq([70, 25])
    end

    it 'follows a scroll the driver makes' do
      session = open_page("#{animated('animation-timeline:scroll()')}<div style=\"height:2600px\"></div><button id=\"b\">b</button>")
      session.scroll_to(0, 1000)
      expect(session.evaluate_script('width()')).to be_within(2).of(50)
      session.click_button('b')
      expect(session.evaluate_script('width()')).to be > 90
    end

    it 'keeps no waiting driver busy while nothing scrolls' do
      session = open_page(scroller(animated('animation-timeline:scroll()')))
      settle  = -> { 5.times { session.driver.browser.advance_virtual_clock_ms 16 } }
      settle.()
      expect(session.driver.browser.steps_pending?).to be_falsy
      session.execute_script('s.scrollTop = 200')
      expect(session.driver.browser.steps_pending?).to be_truthy
      settle.()
      expect(session.driver.browser.steps_pending?).to be_falsy
      expect(session.evaluate_script('width()')).to eq(50)
    end
  end
end
