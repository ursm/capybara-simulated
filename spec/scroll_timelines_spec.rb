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
        const text = (v) => (v !== null && typeof v === 'object' ? String(v) : v);
        const thrown = (f) => { try { f(); return null; } catch (e) { return e.name; } };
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
    it 'needs nothing to scroll' do
      fits = '<div id="s" style="width:200px;height:200px;overflow:auto"><div id="a" style="margin-top:50px;height:50px;animation-timeline:%s"></div></div>'
      expect(answer(format(fits, 'view()'), 'await frames(); return width()')).to eq(60)
      expect(answer(format(fits, 'scroll()'), 'await frames(); return width()')).to eq(200)
    end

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

    # (…and at both ends of the timeline, the text's "maximum timeline time … matches the timeline duration" and Firefox;
    # Chrome has it over by 100%)
    it 'is in effect at the start and the end of a view with no fill, and no farther' do
      expect(answer(passing('animation-fill-mode:none'), 'return sweep(99, 100, 350, 351)')).to eq([200, 0, 100, 200])
    end

    it 'comes to the end of its last iteration, however many they are' do
      script = 'const seen = await sweep(400), timing = a.getAnimations()[0].effect.getComputedTiming(); return [...seen, timing.currentIteration, timing.progress]'
      expect(answer(scroller(animated('animation-timeline:scroll();animation-iteration-count:29')), script)).to eq([100, 28, 1])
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

    it 'is once more after the layout its own animation has changed' do
      resizing = '<div id="s" style="width:200px;height:100px;overflow:auto"><div id="b" style="height:1000px"></div></div>'
      script = <<~JS
        const timeline = new ScrollTimeline({source: s}), seen = [];
        await b.animate([{height: '1000px', easing: 'steps(2, jump-none)'}, {height: '2000px'}], {timeline}).ready;
        const now = () => { seen.push(Math.round(timeline.currentTime.value * 100) / 100); };
        await new Promise(setTimeout); s.scrollTop = 540;
        await new Promise(requestAnimationFrame); now();
        await new Promise(setTimeout); now();
        return seen;
      JS
      expect(answer(resizing, script)).to eq([60, 28.42])
    end

    it 'follows a scroll the driver makes' do
      session = open_page("#{animated('animation-timeline:scroll()')}<div style=\"height:2600px\"></div><button id=\"b\">b</button>")
      session.scroll_to(0, 1000)
      expect(session.evaluate_script('width()')).to be_within(2).of(50)
      session.click_button('b')
      expect(session.evaluate_script('width()')).to be > 90
    end

    it 'shows in contents the page skips as those are shown' do
      skipped = '<div id="s" style="width:200px;height:200px;overflow:auto"><div id="c" style="height:600px">%s</div></div>'
      script = <<~JS
        const seen = await sweep(100), [anim] = a.getAnimations();
        c.style.contentVisibility = 'hidden'; await frames(); s.scrollTop = 300; await frames(); seen.push(width(), text(anim.currentTime));
        c.style.contentVisibility = ''; await frames();
        return [...seen, width()];
      JS
      expect(answer(format(skipped, animated('animation-timeline:scroll()')), script)).to eq([25, 25, '75%', 75])
      hidden = format(skipped, animated('animation-timeline:scroll()')).sub('id="c" style="', 'id="c" style="content-visibility:hidden;')
      script = "const seen = await sweep(200), [anim] = a.getAnimations(); seen.push(anim.currentTime, anim.pending); c.style.contentVisibility = ''; await frames(); return [...seen, width()]"
      expect(answer(hidden, script)).to eq([200, nil, true, 50])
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

    it 'stops owing frames where its animations lay the page out by turns in two ways' do
      page = <<~HTML
        <style>@keyframes h { %s }</style>
        <div id="s" style="height:200px;overflow:auto"><div style="height:150px"></div>
          <div id="a" style="animation:h linear both;animation-timeline:view()"></div><div style="height:400px"></div></div>
      HTML
      ['from{height:10px}to{height:300px}', '0%,30%{height:10px}31%,100%{height:400px}'].each do |frames|
        session = open_page(format(page, frames))
        still   = [0, 70, 80, 110, 140, 170, 200].select {|top|
          session.execute_script("s.scrollTop = #{top}")
          100.times { session.driver.browser.advance_virtual_clock_ms 16 }
          !session.driver.browser.steps_pending?
        }
        expect(still).to eq([0, 70, 80, 110, 140, 170, 200])
      end
    end

    # Chrome 159 and Firefox 162 (2026-12-31).
    it 'is over at the end of the page where its range ended before' do
      page = scroller(animated('animation-timeline:scroll();animation-fill-mode:none;animation-range:0% 50%'))
      expect(answer(page, 'return sweep(0, 100, 300, 400)')).to eq([0, 50, 200, 200])
    end

    # Chrome 159 and Firefox 162 (2026-12-31).
    it 'keeps its time until the next update where its range changes' do
      script = <<~JS
        const seen = await sweep(200), [anim] = a.getAnimations();
        a.style.animationRange = '50% 100%';
        seen.push(width(), text(anim.currentTime));
        await frames();
        return [...seen, width(), text(anim.currentTime)];
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq([50, 100, '50%', 0, '0%'])
    end

    # Chrome 159 and Firefox 162 (2026-12-31).
    it 'loses the timeline of a frame that is removed' do
      script = <<~JS
        await new Promise((done) => { f.onload = done; f.srcdoc = '<body style="margin:0"><div style="height:1000px"></div>'; });
        const view = f.contentWindow, timeline = new ScrollTimeline({source: f.contentDocument.documentElement});
        const anim = a.animate({width: ['0px', '100px']}, {fill: 'both', timeline});
        view.scrollTo(0, 400); await frames();
        const seen = [anim.currentTime !== null];
        f.remove(); await frames();
        return [...seen, timeline.currentTime, anim.currentTime, width()];
      JS
      expect(answer('<iframe id="f"></iframe><div id="a" style="animation:none;width:7px">a</div>', script)).to eq([true, nil, nil, 7])
    end

    # Chrome 159 and Firefox 162 (2027-01-01): what the last update had, but of a scroller of the document that is gone.
    it 'keeps the time of the timelines a document had as it goes, and the effect of an animation on one' do
      script = <<~JS
        const load = (html) => new Promise((done) => { f.onload = done; f.srcdoc = html; });
        const seen = [], tens = (v) => (v === null ? null : Math.round(v.value));
        for (const go of [() => load('<p>'), () => f.remove()]) {
          await load('<body style="margin:0"><style>@keyframes w { to { width: 9px } } p { animation: w linear; animation-timeline: scroll() }</style><p>p</p><div style="height:3000px;margin:0">');
          const view = f.contentWindow, doc = view.document, styled = doc.querySelector('p').getAnimations()[0];
          const its = new view.ScrollTimeline(), ours = new ScrollTimeline({source: doc.documentElement});
          const anim = a.animate({width: ['0px', '100px']}, {fill: 'both', timeline: its});
          view.scrollTo(0, (doc.documentElement.scrollHeight - view.innerHeight) / 2); await frames();
          await go(); await frames();
          seen.push([tens(its.currentTime), tens(ours.currentTime), Math.round(width() / 10), styled.timeline.constructor.name, tens(styled.timeline.currentTime), styled.timeline.source]);
          anim.cancel();
        }
        return seen;
      JS
      left = [50, nil, 5, 'ScrollTimeline', 50, nil]
      expect(answer('<iframe id="f"></iframe><div id="a" style="animation:none;width:7px">a</div>', script)).to eq([left, left])
    end

    # Chrome 159 and Firefox 162 (2027-01-01).
    it 'has no time for scroll() of an element that is not rendered' do
      script = <<~JS
        await sweep(100);
        const seen = [], {timeline} = a.getAnimations()[0];
        for (const display of ['none', '', 'contents']) { a.style.display = display; await frames(); seen.push(text(timeline.currentTime)); }
        a.style.display = ''; await frames(); a.remove(); await frames();
        return [...seen, timeline.currentTime, timeline.source];
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq([nil, '25%', nil, nil, nil])
    end

    # Chrome 159 and Firefox 162 (2027-01-01): 819.75px and 819.73px.
    it 'comes to rest where two scrollers lay out each other\'s content' do
      one  = ->(own, other) { "<div id=\"#{own}\" style=\"height:200px;overflow:auto;scroll-timeline:--#{own}\"><div style=\"animation:h linear both;animation-timeline:--#{other}\"></div><div style=\"height:600px\"></div></div>" }
      page = "<style>@keyframes h { from { height: 10px } to { height: 900px } }</style><div style=\"timeline-scope:--l,--r\">#{one.('l', 'r')}#{one.('r', 'l')}</div>"
      session = open_page(page)
      session.execute_script('l.scrollTop = r.scrollTop = 300')
      100.times { session.driver.browser.advance_virtual_clock_ms 16 }
      expect(session.driver.browser.steps_pending?).to be_falsy
      expect(session.evaluate_script('l.firstChild.getBoundingClientRect().height')).to be_within(0.05).of(819.74)
    end

    it 'owes no frame for an animation that stands still, whatever put it there' do
      page = scroller(<<~HTML)
        <div id="a" style="height:50px;animation-fill-mode:none;animation-timeline:--x"></div>
      HTML
      {
        'a shorter range, finished'       => ['s.scrollTop = 400', 'anim.finish()', "a.style.animationRange = '0% 80%'", 's.scrollTop = 380'],
        'a shorter rangeEnd, finished'    => ['s.scrollTop = 400', 'anim.finish()', "anim.rangeEnd = '80%'", 's.scrollTop = 380'],
        'a time past the end'             => ['s.scrollTop = 390', 'anim.currentTime = CSS.percent(120)', 's.scrollTop = 330'],
        'a start time before the start'   => ['s.scrollTop = 400', 'anim.startTime = CSS.percent(-50)', 's.scrollTop = 300'],
        'a time before the start'         => ['s.scrollTop = 200', 'anim.playbackRate = -1', 'anim.currentTime = CSS.percent(-20)', 's.scrollTop = 180'],
        'a range on a timeline that went' => ['anim.pause()', "s.style.scrollTimeline = 'none'", "a.style.animationRange = '10% 90%'"],
        'a range on no timeline there is' => ["a.style.animationTimeline = '--none'", 'anim.startTime = CSS.percent(0)', "anim.rangeStart = '10%'"]
      }.each do |name, steps|
        session = open_page(page)
        frames  = -> { 10.times { session.driver.browser.advance_virtual_clock_ms 16 } }
        session.execute_script("s.style.scrollTimeline = '--x'; window.anim = a.getAnimations()[0]")
        frames.()
        steps.each do |step|
          session.execute_script(step)
          frames.()
        end
        expect(session.driver.browser.steps_pending?).to be_falsy, name
      end
    end

    it 'takes an inset of any size for a sticky box' do
      page = '<div style="height:100px"></div><div id="a" style="position:sticky;top:0;animation-timeline:view(-2000000000px)">a</div><div style="height:3000px"></div>'
      expect(answer(page, 'await frames(); return a.getAnimations().length')).to eq(1)
    end
  end

  describe 'ScrollTimeline' do
    it 'is of the page, or of the source it is given' do
      script = <<~JS
        await frames();
        const page = new ScrollTimeline(), none = new ScrollTimeline({source: null});
        const seen = [page.source === document.documentElement, page.axis, page.currentTime, text(page.duration), String(page), none.source, none.currentTime];
        s.scrollTop = 200;
        const of = new ScrollTimeline({source: s, axis: 'y'});
        return [...seen, of.source === s, of.axis, text(of.currentTime), of instanceof AnimationTimeline, new ScrollTimeline({source: undefined}).source === document.documentElement];
      JS
      expect(answer(scroller(''), script)).to eq([true, 'block', nil, '100%', '[object ScrollTimeline]', nil, nil, true, 'y', '50%', true, true])
    end

    it 'has the time of the last rendering update' do
      script = <<~JS
        await frames();
        const t = new ScrollTimeline({source: s}), seen = [text(t.currentTime)];
        s.scrollTop = 200; seen.push(text(t.currentTime));
        await frames(); seen.push(text(t.currentTime));
        return seen;
      JS
      expect(answer(scroller(''), script)).to eq(%w[0% 0% 50%])
    end

    it 'may be of a scroller in another document' do
      script = <<~JS
        await new Promise((done) => { f.onload = done; f.srcdoc = '<body style="margin:0"><div style="height:1000px"></div>'; });
        const inner = f.contentDocument.scrollingElement, t = new ScrollTimeline({source: inner});
        const m = a.animate({width: ['0px', '100px']}, {timeline: t, fill: 'both'});
        await frames();
        inner.scrollTop = 425;
        await frames();
        return [t.source === inner, text(t.currentTime), width()];
      JS
      expect(answer('<iframe id="f" style="height:150px"></iframe><div id="a" style="animation:none"></div>', script)).to eq([true, '50%', 50])
    end
  end

  describe 'ViewTimeline' do
    it 'has its subject, the scroller around that, and the offsets it goes from and to' do
      script = <<~JS
        await frames();
        s.scrollTop = 200;
        const t = new ViewTimeline({subject: a});
        return [t.subject === a, t.source === s, t.axis, text(t.currentTime), text(t.startOffset), text(t.endOffset), t instanceof ScrollTimeline];
      JS
      expect(answer(passing, script)).to eq([true, true, 'block', '40%', '100px', '350px', true])
    end

    it 'takes its insets as text or as values, none of which asks an element' do
      script = <<~JS
        await frames();
        const offsets = (inset) => { const t = new ViewTimeline({subject: a, inset}); return [text(t.startOffset), text(t.endOffset)]; };
        const taken = ['10px', '5% auto', [CSS.px(10)], [CSS.percent(5), new CSSKeywordValue('auto')], ['auto', CSS.px(10)], new Set([CSS.pt(15)])].map(offsets);
        const refused = ['junk', '', '1em', '1vw', [], [CSS.px(1), CSS.px(2), CSS.px(3)], [CSS.ms(1)], [CSS.em(1)], [new CSSKeywordValue('none')]].map((inset) => thrown(() => offsets(inset)));
        return [taken, [...new Set(refused)]];
      JS
      taken = [%w[110px 340px], %w[100px 340px], %w[110px 340px], %w[100px 340px], %w[110px 350px], %w[120px 330px]]
      expect(answer(passing, script)).to eq([taken, ['TypeError']])
    end

    it 'is inactive for a subject with no box, and needs one' do
      script = <<~JS
        await frames();
        a.style.display = 'none';
        const t = new ViewTimeline({subject: a});
        return [t.source, t.currentTime, t.startOffset, t.endOffset, thrown(() => new ViewTimeline()), thrown(() => new ViewTimeline({subject: null})), thrown(() => new ViewTimeline({subject: a, axis: 'z'}))];
      JS
      expect(answer(passing, script)).to eq([nil, nil, nil, nil, 'TypeError', 'TypeError', 'TypeError'])
    end
  end

  describe 'an animation on one' do
    # `#a`, not animated by its style, in `#s`; `m` an animation of it on a ScrollTimeline of that.
    def played(options, script)
      setup = "await frames(); const t = new ScrollTimeline({source: s}); const m = a.animate({width: ['0px', '100px']}, {timeline: t, fill: 'both', #{options}});"
      answer(scroller(animated('animation:none;width:100px')), "#{setup}\n#{script}")
    end

    it 'has its times in percent, once it is ready' do
      script = <<~JS
        const now = () => [m.playState, m.pending, text(m.currentTime), text(m.startTime), width()], seen = [now()];
        await m.ready; seen.push(now());
        s.scrollTop = 100; await frames(); seen.push(now());
        return seen;
      JS
      expect(played('', script)).to eq([['running', true, nil, nil, 100], ['running', false, '0%', '0%', 0], ['running', false, '25%', '0%', 25]])
    end

    it 'shares the timeline out as its timing shares its time' do
      script = <<~JS
        await m.ready; s.scrollTop = 300; await frames();
        const c = m.effect.getComputedTiming();
        return [width(), text(c.duration), c.delay, text(c.endTime), text(c.activeDuration), text(c.localTime), m.effect.getTiming().duration];
      JS
      expect(played('duration: 1000, delay: 1000', script)).to eq([50, '50%', 1000, '100%', '50%', '75%', 1000])
    end

    it 'finishes, goes back and is canceled as any does' do
      script = <<~JS
        await m.ready;
        const now = () => [m.playState, text(m.currentTime), text(m.startTime), m.playbackRate], seen = [];
        m.finish(); seen.push(now());
        m.reverse(); await m.ready; seen.push(now());
        m.cancel(); seen.push(now());
        return seen;
      JS
      expect(played('', script)).to eq([['finished', '100%', '-100%', 1], ['running', '100%', '100%', -1], ['idle', nil, nil, -1]])
    end

    it 'finishes as often as the scroller comes to its end' do
      script = <<~JS
        await m.ready;
        const seen = [];
        m.onfinish = (e) => seen.push(text(e.currentTime), text(e.timelineTime));
        m.oncancel = (e) => seen.push(e.currentTime, text(e.timelineTime));
        for (const y of [400, 200, 400]) { s.scrollTop = y; await frames(); }
        m.cancel(); await frames();
        return seen;
      JS
      expect(played('', script)).to eq(['100%', '100%', '100%', '100%', nil, '100%'])
    end

    it 'takes percentages for its times, and no other' do
      script = <<~JS
        await m.ready;
        const set = (member, value) => { m[member] = value; return [text(m.currentTime), text(m.startTime)]; };
        const seen = [set('currentTime', CSS.percent(50)), set('currentTime', new CSSMathSum(CSS.percent(1), CSS.percent(2))), set('startTime', CSS.percent(50))];
        const refused = [50, CSS.ms(5), CSS.px(3), CSS.number(3)].flatMap((v) => [thrown(() => set('currentTime', v)), thrown(() => set('startTime', v))]);
        m.timeline = document.timeline;
        return [seen, [...new Set(refused)], thrown(() => { m.currentTime = CSS.percent(5); })];
      JS
      expect(played('', script)).to eq([[%w[50% -50%], %w[3% -3%], %w[-50% 50%]], ['TypeError'], 'TypeError'])
    end

    it 'turns round where it is as its playback rate does' do
      script = <<~JS
        s.scrollTop = 100; await frames(); await m.ready;
        const seen = [], look = () => { seen.push([text(m.startTime), text(m.currentTime)]); };
        look(); m.playbackRate = -1; look(); m.playbackRate = 2; look(); m.playbackRate = 0; look();
        m.playbackRate = 1; s.scrollTop = 400; await frames(); m.playbackRate = 0.5; await frames(); look();
        return [...seen, width()];
      JS
      expect(played('', script)).to eq([%w[0% 25%], %w[100% 75%], %w[0% 50%], %w[0% 0%], %w[0% 50%], 50])
    end

    it 'takes no endless iterations, and all of the timeline for an endless duration' do
      script = <<~JS
        await sweep(100);
        const seen = [thrown(() => { m.effect.updateTiming({iterations: Infinity}); })];
        m.effect.updateTiming({duration: Infinity, delay: 100}); await frames();
        return [...seen, width(), String(m.effect.getComputedTiming().duration)];
      JS
      expect(played('', script)).to eq(['TypeError', 25, '100%'])
    end

    it 'keeps as far as it had come from a timeline to another' do
      script = <<~JS
        m.cancel();
        const n = a.animate({width: ['0px', '100px']}, {duration: 1000, fill: 'both'}), now = () => [n.playState, text(n.currentTime), text(n.startTime)];
        n.pause(); n.currentTime = 250; await n.ready;
        n.timeline = t; const seen = [now()];
        await frames(); seen.push(now());
        n.timeline = document.timeline; seen.push(now());
        return seen;
      JS
      expect(played('', script)).to eq([['paused', '25%', nil], ['paused', '25%', nil], ['paused', 250, nil]])
    end
  end

  describe "a CSS animation's timeline" do
    it 'is the one its style has it on, the same object each time' do
      script = <<~JS
        await frames();
        const m = a.getAnimations()[0], t = m.timeline;
        const seen = [t.constructor.name, t.source === s, t.axis, m.timeline === t];
        a.style.animationTimeline = 'view(inline)'; seen.push(m.timeline === t); getComputedStyle(a).width;
        seen.push(m.timeline.constructor.name, m.timeline.axis, m.timeline.subject === a);
        a.style.animationTimeline = '--none'; getComputedStyle(a).width; seen.push(m.timeline);
        a.style.animationTimeline = 'none'; getComputedStyle(a).width; seen.push(m.timeline);
        a.style.animationTimeline = 'auto'; getComputedStyle(a).width; seen.push(m.timeline === document.timeline);
        return seen;
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq(['ScrollTimeline', true, 'block', true, true, 'ViewTimeline', 'inline', true, nil, nil, true])
    end

    it "is a script's once one has set it" do
      script = <<~JS
        await frames();
        const m = a.getAnimations()[0];
        m.timeline = document.timeline;
        const seen = [m.playState, m.currentTime];
        a.style.animationTimeline = 'view()'; getComputedStyle(a).width; await frames();
        seen.push(m.timeline === document.timeline);
        m.timeline = null;
        return [...seen, m.playState, m.currentTime];
      JS
      expect(answer(scroller(animated('animation-timeline:scroll()')), script)).to eq(['finished', 0, true, 'running', nil])
    end
  end

  describe 'animation-range' do
    offsets = 'return sweep(0, 100, 120, 200, 300, 350, 400)'

    it 'has the animation run along the part of the timeline it names' do
      {
        'entry'                    => [0, 0, 40, 100, 100, 100, 100],
        'exit'                     => [0, 0, 0, 0, 0, 100, 100],
        'contain'                  => [0, 0, 0, 33.33, 100, 100, 100],
        'entry-crossing'           => [0, 0, 40, 100, 100, 100, 100],
        'exit-crossing'            => [0, 0, 0, 0, 0, 100, 100],
        'scroll'                   => [0, 25, 30, 50, 75, 87.5, 100],
        'entry 25% exit 75%'       => [0, 0, 3.33, 38.89, 83.33, 100, 100],
        '20% 80%'                  => [0, 0, 0, 33.33, 100, 100, 100],
        '30px 200px'               => [0, 0, 0, 41.18, 100, 100, 100],
        'contain calc(50% + 10px)' => [0, 0, 0, 0, 100, 100, 100],
        'entry 50% normal'         => [0, 0, 0, 33.33, 77.78, 100, 100]
      }.each do |range, widths|
        seen = answer(passing("animation-range:#{range}"), offsets)
        expect(seen.zip(widths)).to all(satisfy {|is, was| (is - was).abs < 0.02 }), "#{range}: #{seen}"
      end
    end

    it 'is over at once where it ends before it starts' do
      expect(answer(passing('animation-range:entry 100% entry 0%'), offsets)).to eq([0, 0, 0, 100, 100, 100, 100])
    end

    it 'has the delay and the duration share it' do
      expect(answer(passing('animation-range:contain;animation-duration:1s;animation-delay:1s'), offsets)).to eq([0, 0, 0, 0, 100, 100, 100])
    end

    it 'is all of a box taller than the scrollport as it covers that' do
      tall = scroller("<div style=\"height:100px\"></div>#{animated('height:350px;animation-timeline:view();animation-range:contain')}")
      expect(answer(tall, offsets)).to eq([0, 0, 13.33, 66.67, 100, 100, 100])
    end

    it 'has the offset alone on a scroll progress timeline, which has no ranges to name' do
      named = scroller(animated('animation-timeline:scroll();animation-range:entry 20% exit 80%'))
      expect(answer(named, 'return sweep(0, 100, 200, 400)')).to eq([0, 8.33, 50, 100])
    end

    it 'follows a change of the style' do
      expect(answer(passing('animation-range:entry'), "const seen = await sweep(200); a.style.animationRange = 'contain'; await frames(); return [...seen, width()]")).to eq([100, 33.33])
    end
  end

  describe 'a keyframe in a timeline range' do
    # (…`#a` with `@keyframes grow` of `keyframes`)
    def between(keyframes, style = '')
      "#{passing(style)}<style>@keyframes grow { #{keyframes} }</style>"
    end

    offsets   = 'return sweep(0, 100, 120, 200, 300, 350, 400)'
    keyframes = 'entry 0% { width: 0px } entry 100% { width: 40px } exit 0% { width: 60px } exit 100% { width: 100px }'

    it 'is where the timeline has it' do
      expect(answer(between(keyframes), offsets)).to eq([0, 0, 16, 46.67, 60, 100, 100])
    end

    # (…Chrome, with the animation run out, goes by the last keyframe there is, outside of the range)
    it 'stays there in an animation along another part' do
      expect(answer(between(keyframes, 'animation-range:contain'), offsets)).to eq([40, 40, 40, 46.67, 60, 60, 60])
    end

    it 'comes between those of the animation' do
      mixed = between('from { width: 10px } cover 50% { width: 80px } to { width: 20px }')
      expect(answer(mixed, offsets)).to eq([10, 10, 21.2, 66, 44, 20, 20])
      expect(answer(between('entry 100% { width: 40px }', 'width:7px'), offsets)).to eq([7, 7, 20.2, 31.75, 15.25, 7, 7])
    end

    # (Firefox and the text, "then any keyframes attached to points on that named timeline range are ignored"; Chrome has a
    # part of them apply)
    it 'is ignored on a timeline without the range' do
      ignored = "#{scroller(animated('width:70px;animation-timeline:scroll()'))}<style>@keyframes grow { #{keyframes} }</style>"
      expect(answer(ignored, 'return sweep(0, 200, 400)')).to eq([70, 70, 70])
    end

    it 'has its range in getKeyframes()' do
      script = <<~JS
        await frames();
        return a.getAnimations()[0].effect.getKeyframes().map(({offset, computedOffset, width}) => [offset.rangeName, String(offset.offset), computedOffset, width]);
      JS
      expect(answer(between(keyframes), script)).to eq([['entry', '0%', 0, '0px'], ['entry', '100%', 0.2, '40px'], ['exit', '0%', 0.8, '60px'], ['exit', '100%', 1, '100px']])
    end

    it 'may be a script\'s' do
      script = <<~JS
        a.style.animation = 'none';
        const timeline = new ViewTimeline({subject: a});
        const keyframes = [{offset: 'cover 0%', width: '0px'}, {offset: {rangeName: 'contain', offset: CSS.percent(0)}, width: '40px'}, {offset: '1', width: '100px'}];
        const anim = a.animate(keyframes, {timeline, fill: 'both'});
        await anim.ready;
        const seen = await sweep(150, 250);
        const refused = ['junk 1%', 'contain', CSS.px(1), CSS.number(0.5), '120%', 'cover calc(10% + 5%)', {rangeName: null, offset: CSS.percent(20)}].map((offset) => thrown(() => new KeyframeEffect(a, [{offset, width: '1px'}])));
        return [seen, anim.effect.getKeyframes().map((k) => [k.offset.rangeName ?? k.offset, k.computedOffset]), refused];
      JS
      expect(answer(passing, script)).to eq([[40, 70], [['cover', 0], ['contain', 0.2], [1, 1]], ['TypeError'] * 7])
    end
  end

  describe 'rangeStart and rangeEnd' do
    it 'has the animation of a script run along a part of its timeline' do
      script = <<~JS
        a.style.animation = 'none';
        const timeline = new ViewTimeline({subject: a});
        const anim = a.animate({width: ['0px', '100px']}, {timeline, fill: 'both', rangeStart: 'entry', rangeEnd: {rangeName: 'contain', offset: CSS.percent(100)}});
        const seen = [await sweep(120, 200)];
        anim.rangeStart = 'contain 0%'; await frames(); seen.push(width());
        return seen;
      JS
      expect(answer(passing, script)).to eq([[10, 50], 33.33])
    end

    it 'has the start time at the start of it' do
      script = <<~JS
        a.style.animation = 'none';
        const anim = a.animate({width: ['0px', '100px']}, {timeline: new ViewTimeline({subject: a}), rangeStart: 'cover 20%'});
        s.scrollTop = 200; await anim.ready;
        const seen = [text(anim.startTime), text(anim.currentTime)];
        anim.rangeStart = CSS.px(10); await frames();
        return [...seen, text(anim.startTime)];
      JS
      expect(answer(passing, script)).to eq(['20%', '20%', '4%'])
    end

    it 'reads back as the range and the offset in it' do
      script = <<~JS
        await frames();
        const anim = a.getAnimations()[0], read = (edge) => (typeof edge === 'string' ? edge : [edge.rangeName, String(edge.offset)]);
        const seen = [read(anim.rangeStart), read(anim.rangeEnd)];
        anim.rangeStart = 'normal'; anim.rangeEnd = 'cover'; seen.push(read(anim.rangeStart), read(anim.rangeEnd));
        anim.rangeEnd = CSS.percent(25); seen.push(read(anim.rangeEnd));
        a.style.animationRange = 'exit'; seen.push(read(anim.rangeStart));
        anim.rangeStart = {}; seen.push(read(anim.rangeStart));
        return seen;
      JS
      expect(answer(passing('animation-range:entry 20% contain'), script)).to eq([%w[entry 20%], %w[contain 100%], 'normal', %w[cover 100%], [nil, '25%'], 'normal', 'normal'])
    end

    # (Firefox; Chrome takes the keyword value, and an `em`, the working group's resolution of csswg-drafts#13852 against it)
    it 'takes no other value' do
      script = "const anim = a.getAnimations()[0]; return ['junk', CSS.ms(5), CSS.em(1), '1em', new CSSKeywordValue('contain'), 'cover 1em'].map((edge) => thrown(() => { anim.rangeStart = edge; }))"
      expect(answer(passing, script)).to eq(['TypeError'] * 6)
    end
  end

  describe 'a named timeline' do
    # `#a` in `#s`, each of the style given, and what comes after them.
    def naming(scroller_style, style, after = '')
      "#{scroller(animated(style), style: scroller_style)}#{after}"
    end
    user    = '<div id="b" style="animation:grow linear both;animation-timeline:--t">x</div>'
    scrolls = 'await frames(); s.scrollTop = 100; await frames();'

    it 'is that of the scroller around the animation' do
      expect(answer(naming('scroll-timeline:--t', 'animation-timeline:--t'), 'return sweep(100)')).to eq([25])
    end

    it 'has the insets and the axis beside its name' do
      own = 'view-timeline:--v;view-timeline-inset:20px;height:50px;margin-top:300px;animation-timeline:--v'
      expect(answer(naming('', own), 'return sweep(100, 200, 300, 350)')).to eq([0, 38.1, 85.71, 100])
    end

    # (Firefox and the text, "Timeline names are global by default"; Chrome finds an ancestor's alone)
    it 'is found anywhere in the document, the last of a name' do
      expect(answer(naming('scroll-timeline:--t', '', user), "#{scrolls} return width(b)")).to eq(25)
      two = "#{user}<div id=\"u\" style=\"height:50px;overflow:auto;scroll-timeline:--t\"><div style=\"height:100px\"></div></div>"
      expect(answer(naming('scroll-timeline:--t', '', two), "#{scrolls} u.scrollTop = 25; await frames(); return width(b)")).to eq(50)
    end

    it 'is kept to the element with its timeline-scope' do
      inside = "<div style=\"timeline-scope:--t\">#{naming('scroll-timeline:--t', '', user)}</div>"
      expect(answer(inside, "#{scrolls} return width(b)")).to eq(25)
      outside = "<div style=\"timeline-scope:--t\">#{naming('scroll-timeline:--t', '')}</div>#{user}"
      expect(answer(outside, "#{scrolls} return width(b)")).to eq(800)
      all = "<div style=\"timeline-scope:all\">#{naming('scroll-timeline:--t', '')}</div>#{user}"
      expect(answer(all, "#{scrolls} return width(b)")).to eq(800)
    end

    it 'may be given, renamed and taken away with the animation there' do
      script = <<~JS
        #{scrolls}
        const anim = a.getAnimations()[0], seen = [width(), anim.timeline, anim.playState];
        s.style.scrollTimeline = '--t'; await frames(); seen.push(width());
        s.style.scrollTimeline = '--u'; await frames(); seen.push(width());
        return seen;
      JS
      expect(answer(naming('', 'animation-timeline:--t'), script)).to eq([200, nil, 'running', 25, 200])
    end

    # (Firefox; Chrome leaves it running on the timeline before)
    it 'starts from the beginning on the timeline after an unknown one' do
      script = <<~JS
        b.style.animation = 'grow 1000s -100s linear both'; await frames(); await b.getAnimations()[0].ready;
        const seen = [];
        for (const name of ['--none', '', '--t']) { b.style.animationTimeline = name; await frames(); seen.push(Math.round(width(b))); }
        return [...seen, b.getAnimations()[0].playState];
      JS
      expect(answer(naming('scroll-timeline:--t', '', user), "#{scrolls} #{script}")).to eq([800, 10, 33, 'running'])
    end

    it 'may be of a pseudo-element, whose element is its source' do
      scrolling = '<style>#q::before { content: ""; display: block; padding-top: 60px; height: 50px; overflow: auto; box-sizing: border-box; scroll-timeline: --t }</style><div id="q"></div>'
      expect(answer("#{scrolling}#{user}", 'await frames(); const {timeline} = b.getAnimations()[0]; return [timeline.source === q, text(timeline.currentTime)]')).to eq([true, nil])
    end

    it 'stays the timeline it is as its axis changes' do
      script = "await frames(); const anim = a.getAnimations()[0], {timeline} = anim; s.style.scrollTimelineAxis = 'x'; await frames(); return [anim.timeline === timeline, timeline.axis]"
      expect(answer(naming('scroll-timeline:--t', 'animation-timeline:--t'), script)).to eq([true, 'x'])
    end

    it 'is paused where the animation starts paused' do
      paused = naming('scroll-timeline:--t', 'animation-timeline:--t;animation-play-state:paused')
      expect(answer(paused, "#{scrolls} const seen = [width()]; a.style.animationPlayState = 'running'; await frames(); return [...seen, width()]")).to eq([0, 25])
    end

    it 'is the scroll progress one where an element gives both the name' do
      both = "#{naming('', 'scroll-timeline:--v;view-timeline:--v;height:50px;overflow:auto;animation-timeline:--v')}<style>#a::after { content: ''; display: block; height: 100px }</style>"
      expect(answer(both, "#{scrolls} a.scrollTop = 30; await frames(); return [a.getAnimations()[0].timeline.constructor.name, width()]")).to eq(['ScrollTimeline', 60])
    end

    it 'is inactive of an element that scrolls nothing' do
      nothing = "<div id=\"s\" style=\"scroll-timeline:--t\">#{animated('animation-timeline:--t')}</div>"
      expect(answer(nothing, 'await frames(); const {timeline} = a.getAnimations()[0]; return [width(), timeline.source === s, timeline.currentTime]')).to eq([800, true, nil])
    end

    it 'is of the tree its name is written in, which the shadow trees in that see' do
      inner = '<style>@keyframes grow { from { width: 0px } to { width: 100px } } #a { animation: grow linear both; animation-timeline: --t; height: 200px }</style><div id="a"></div>'
      host  = '<div id="h" style="overflow:auto;height:100px;scroll-timeline:--t"></div>'
      seen  = "h.attachShadow({mode: 'open'}).innerHTML = '#{inner}'; await frames(); h.scrollTop = 50; await frames(); return width(h.shadowRoot.getElementById('a'))"
      expect(answer(host, seen)).to eq(50)
      slotted = "<div id=\"h\" style=\"overflow:auto;height:100px\">#{animated('height:200px;animation-timeline:--t')}</div>"
      unseen  = "h.attachShadow({mode: 'open'}).innerHTML = '<style>:host { scroll-timeline: --t }</style><slot></slot>'; await frames(); h.scrollTop = 50; await frames(); return width()"
      expect(answer(slotted, unseen)).to eq(800)
    end
  end
end
