# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/engine_global'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What SVG's animation elements show of an element (ext/csim_native/src/smil.rs, smil_values.rs, smil_style.rs). Measured in Chrome 159
# and Firefox 162 (2027-01-01): every figure is both's, but where one is told apart.
RSpec.describe 'what SVG animation elements show' do
  define_method :page do |body|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body style=\"margin: 0\">#{body}"]] })
    session.visit '/'
    session
  end

  define_method :js do |body, script|
    page(body).evaluate_async_script(<<~JS)
      const done = arguments[0];
      const wait = (ms) => new Promise((go) => setTimeout(go, ms));
      const style = (el, name) => getComputedStyle(el).getPropertyValue(name);
      const at = (times, ask) => { s.pauseAnimations(); return times.map((t) => { s.setCurrentTime(t); return ask(); }); };
      (async () => { #{script} })().then(done, (e) => done(String(e)));
    JS
  end

  # What `ask` is at 0, 1, 2 and 3 seconds of `animation`, 4 seconds long, on `<rect id=r x=10 …>`.
  define_method :shown do |animation, ask = 'r.x.animVal.value', rect = 'x=10 width=20 height=20'|
    js("<svg id=s width=200 height=100><rect id=r #{rect}>#{animation.sub('>', ' dur=4s>')}</rect></svg>", "return at([0, 1, 2, 3], () => #{ask})")
  end

  describe 'the values gone through' do
    {
      '<animate attributeName=x from=0 to=80></animate>'                                                            => [0, 20, 40, 60],
      '<animate attributeName=x to=90></animate>'                                                                   => [10, 30, 50, 70],
      '<animate attributeName=x by=80></animate>'                                                                   => [10, 30, 50, 70],
      '<animate attributeName=x from=0 by=80></animate>'                                                            => [0, 20, 40, 60],
      '<animate attributeName=x values="0;80;20;"></animate>'                                                       => [0, 40, 80, 50],
      '<animate attributeName=x values="0;80;20" keyTimes="0;.25;1"></animate>'                                     => [0, 80, 60, 40],
      '<animate attributeName=x values="0;80;20" keyTimes="0;.25;.5"></animate>'                                    => [10, 10, 10, 10],
      '<animate attributeName=x values="0;30;120" calcMode=paced></animate>'                                        => [0, 30, 60, 90],
      '<animate attributeName=x values="0;80;20;40" calcMode=discrete></animate>'                                   => [0, 80, 20, 40],
      '<animate attributeName=x values="0;80" calcMode=spline keySplines="0 0 1 1"></animate>'                      => [0, 20, 40, 60],
      # (…Chrome's, where Firefox goes on with no splines: the text has a list that is wrong in error)
      '<animate attributeName=x values="0;80" calcMode=spline></animate>'                                           => [10, 10, 10, 10],
      '<animate attributeName=x from=0 to=80 additive=sum></animate>'                                               => [10, 30, 50, 70],
      '<animate attributeName=x from=0 to=foo></animate>'                                                           => [10, 10, 10, 10],
      '<animate attributeName=x from=0></animate>'                                                                  => [10, 10, 10, 10],
      '<set attributeName=x to=5></set>'                                                                            => [5, 5, 5, 5],
      '<animate attributeName=nothing from=0 to=80></animate>'                                                      => [10, 10, 10, 10]
    }.each do |animation, values|
      it "is #{values.inspect} of #{animation[1..].delete_suffix(animation[/<\/\w+>/])}" do
        expect(shown(animation)).to eq(values)
      end
    end

    it 'adds an animation to the one that began before it, and an iteration to those before' do
      expect(js(<<~HTML, 'return at([0, 1, 2, 3], () => [r.x.animVal.value, r.y.animVal.value, r.x.baseVal.value])')).to eq([[0, 0, 10], [40, 20, 10], [100, 40, 10], [100, 60, 10]])
        <svg id=s><rect id=r x=10>
          <animate attributeName=x by=20 begin=1s dur=1s fill=freeze />
          <animate attributeName=x from=0 to=80 dur=2s fill=freeze />
          <animate attributeName=y from=0 to=20 dur=1s repeatCount=4 accumulate=sum />
        </rect></svg>
      HTML
    end

    # (…at the half of it as Firefox has it, where Chrome is in the second unit there, still at the first value of two, and goes from a
    # colour to nothing but a colour.)
    it 'goes from one unit to another, and jumps where there is nothing between' do
      expect(shown('<animate attributeName=x from=10px to=50%></animate>', 'r.x.animVal.valueAsString')).to eq(%w[10px 32.5px 55px 38.75%])
      expect(shown('<animate attributeName=fill from=red to="url(#a)"></animate>', "style(r, 'fill')")).to eq(['rgb(255, 0, 0)', 'rgb(255, 0, 0)', 'url("#a")', 'url("#a")'])
      expect(shown('<animate attributeName=visibility to=hidden></animate>', "style(r, 'visibility')")).to eq(%w[visible visible hidden hidden])
    end
  end

  # …a sum in the unit of what is added, so a percentage is of the viewport as it is now: what Chrome and Firefox have in the turn of a
  # change, and Firefox after it, where Chrome adds to the base it first had.
  it 'adds lengths in the unit of the one that is added' do
    shape = '<svg id=s width=200 height=100><rect id=r %s height=9><animate attributeName=width %s dur=1s fill=freeze /></rect></svg>'
    ask   = <<~JS
      s.pauseAnimations();
      s.setCurrentTime(2);
      const wide = () => [r.width.animVal.valueAsString, Math.round(r.getBBox().width)], answers = [wide()];
      s.setAttribute('width', 400);
      answers.push(wide());
      await wait(50);
      return [...answers, wide()];
    JS
    expect(js(format(shape, 'width=20', 'by=50%'), ask)).to eq([['60%', 120], ['60%', 240], ['55%', 220]])
    expect(js(format(shape, 'width=20', 'by=50%'), ask.sub('answers.push(wide());', ''))).to eq([['60%', 120], ['55%', 220]])
    expect(js(format(shape, 'width=10%', 'by=10'), ask).first).to eq(['30', 30])
  end

  # …as of the last rendering update, whichever way it is asked, and whatever the size of the viewport hangs on
  it 'adds lengths by the viewport and the font as they are' do
    shape = '<div id=box style="width: 200px"><svg id=s width=100%% height=100><rect id=r width=20 height=9><animate attributeName=width by=%s dur=.01s fill=freeze /></rect></svg></div>'
    reads = {'r.getBBox().width' => [220, 60], 'r.getBoundingClientRect().width' => [220, 60], 'r.width.animVal.value' => [220, 60], 'style(r, "width")' => %w[55% 60px]}
    reads.each do |read, (of_viewport, of_font)|
      moved = ->(change) { "await wait(100); r.getBBox(); #{change}; await wait(50); return #{read}" }
      expect(js(format(shape, '50%'), moved["box.style.width = '400px'"])).to eq(of_viewport)
      expect(js(format(shape, '1em'), moved["s.style.fontSize = '40px'"])).to eq(of_font)
    end
  end

  # (…Firefox's: Chrome has the percentages of the box as it was)
  it "sizes an outermost svg's box by its containing block" do
    box = "<div style='width: 400px; %s'><svg id=s width=100 height=50 style='display: block'><animate attributeName=%s dur=1s fill=freeze %s /></svg></div>"
    ask = <<~JS
      s.pauseAnimations();
      const size = () => [s.getBoundingClientRect().width, s.getBoundingClientRect().height].map(Math.round).join('x');
      const sizes = [];
      for (const time of [0.5, 2]) { s.setCurrentTime(time); for (let i = 0; i < 3; i++) { await wait(20); sizes.push(size()); } }
      let calls = 0;
      new ResizeObserver(() => calls++).observe(s);
      await wait(200);
      return [...new Set(sizes), calls];
    JS
    {
      ['', 'width', 'by=-20%']                                    => ['60x50', '20x50', 1],
      ['', 'width', 'by=50%']                                     => ['200x50', '300x50', 1],
      ['', 'width', 'from=10% to=5em']                            => ['60x50', '80x50', 1],
      ['', 'width', 'values=10;50%;100 calcMode=paced']           => ['190x50', '100x50', 1],
      ['', 'width', 'by=10% repeatCount=3 accumulate=sum']        => ['120x50', '180x50', 1],
      ['height: 300px', 'height', 'by=10%']                       => ['100x65', '100x80', 1],
      # (…as if it had no height where that is of an `auto` one)
      ['', 'height', 'by=10%']                                    => ['100x50', 1],
      ['display: inline-block; width: auto', 'width', 'by=10%']   => ['105x50', '110x50', 1]
    }.each do |(style, name, animation), sizes|
      expect(js(format(box, style, name, animation), ask)).to eq(sizes), animation
    end
  end

  it 'lays nothing out for a sum of lengths as something else on the page moves', engine_global: true do
    passes = ->(animation) {
      session = page("<svg id=s width=200 height=100><rect width=20 height=9><animate attributeName=width #{animation} dur=.01s fill=freeze /></rect></svg><p id=p>text</p>")
      session.evaluate_async_script('setTimeout(arguments[0], 100)')
      before = session.evaluate_script('RustyRacer.steps.layoutPasses()')
      session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        let n = 0;
        (function frame() { p.style.paddingLeft = ++n + 'px'; n < 10 ? requestAnimationFrame(frame) : done(); })();
      JS
      session.evaluate_script('RustyRacer.steps.layoutPasses()') - before
    }
    expect(passes['to=50%']).to eq(passes['to=20'])
    expect(passes['by=1em']).to eq(passes['to=20'])
  end

  describe 'the place of an animated property in the cascade' do
    # (SVG Animations has the "SMIL override" sheet over the author's rules, and an `!important` one over that.)
    it 'is over the rules and the style attribute, and under an important one and a CSS animation' do
      expect(js(<<~HTML, <<~JS)).to eq(['rgb(0, 0, 1)', 'rgb(0, 0, 2)', 'rgb(0, 0, 9)', 'rgb(0, 0, 8)', 'red'])
        <style>rect { fill: lime } #c { fill: rgb(0 0 9) !important } @keyframes k { from, to { fill: rgb(0 0 8) } } #d { animation: k 9s }</style>
        <svg id=s>
          <rect id=a fill=red><set attributeName=fill to="rgb(0 0 1)" /></rect>
          <rect id=b style="fill: red"><set attributeName=fill to="rgb(0 0 2)" /></rect>
          <rect id=c><set attributeName=fill to="rgb(0 0 3)" /></rect>
          <rect id=d><set attributeName=fill to="rgb(0 0 4)" /></rect>
        </svg>
      HTML
        return [...[a, b, c, d].map((el) => style(el, 'fill')), a.getAttribute('fill')];
      JS
    end

    it 'has the style with no animation under it, and what inherits of it over it' do
      expect(js(<<~HTML, <<~JS)).to eq([['0.5', '40px', '20px'], ['0.75', '60px', '30px'], ['0.5', '40px', '20px']])
        <svg id=s><g id=g style="opacity: .5; font-size: 40px">
          <animate attributeName=opacity to=1 dur=2s /><animate attributeName=font-size by=40 dur=2s /><text id=t style="font-size: .5em">a</text>
        </g></svg>
      HTML
        return at([0, 1, 2], () => [style(g, 'opacity'), style(g, 'font-size'), style(t, 'font-size')]);
      JS
    end

    it 'takes a value as the attribute does: no declaration, no importance' do
      expect(shown('<set attributeName=fill to="red;"></set>', "style(r, 'fill')").uniq).to eq(['rgb(0, 0, 0)'])
      expect(shown('<set attributeName=fill to="red !important"></set>', "style(r, 'fill')").uniq).to eq(['rgb(0, 0, 0)'])
    end

    # …whatever `attributeType` says: neither engine reads it.
    it 'animates a property and a geometry attribute alike under any attributeType' do
      expect(shown('<animate attributeName=x attributeType=CSS to=90></animate>', "[r.x.animVal.value, style(r, 'x')]")).to eq([[10, '10px'], [30, '30px'], [50, '50px'], [70, '70px']])
      expect(shown('<animate attributeName=opacity attributeType=XML from=0 to=1></animate>', "style(r, 'opacity')")).to eq(%w[0 0.25 0.5 0.75])
    end
  end

  # (…half way Firefox's, where Chrome goes from black: the text has a colour add to a keyword)
  it 'adds a colour to a paint that is none' do
    animation = '<animate attributeName=stroke by=red fill=freeze></animate>'
    shape     = %(<path id=r d="M0 0H9" %s>#{animation.sub('>', ' dur=2s>')}</path>)
    ['', 'stroke=none', %(stroke="url('#nothing')")].each do |attributes|
      expect(js("<svg id=s>#{format(shape, attributes)}</svg>", "return at([1, 3], () => style(r, 'stroke'))")).to eq(['rgba(255, 0, 0, 0.5)', 'rgb(255, 0, 0)'])
    end
    expect(js('<svg id=s><path id=r d="M0 0H9"><animate attributeName=stroke from=none by=red dur=2s fill=freeze /></path></svg>', "return at([1, 3], () => style(r, 'stroke'))")).to eq(%w[none none])
  end

  it 'animates no property that neither engine does' do
    {'transform-origin' => '10px 10px', 'white-space' => 'nowrap', 'text-overflow' => 'ellipsis'}.each do |name, value|
      expect(js("<svg id=s><text id=r>x<set attributeName=#{name} to='#{value}' /></text></svg>", <<~JS)).to be(true), name
        await wait(50);
        const animated = style(r, '#{name}');
        r.lastChild.remove();
        return animated === style(r, '#{name}');
      JS
    end
  end

  describe 'the DOM' do
    it 'has the animated value in animVal alone' do
      expect(js(<<~HTML, <<~JS)).to eq([['b', 'a', 'a', true, false], ['#q', '#p'], [1, 2, 3, 4], [0, 0], [5, 5], ['0,0', '9,9'], 2])
        <svg id=s viewBox="0 0 9 9"><set attributeName=viewBox to="1 2 3 4" />
          <rect id=r class=a><set attributeName=class to=b /></rect>
          <use id=u href="#p"><set attributeName=href to="#q" /></use>
          <polygon id=p points="0,0 1,1"><set attributeName=points to="5,5 9,9" /></polygon>
          <marker id=m><set attributeName=markerUnits to=strokeWidth /></marker>
        </svg>
      HTML
        const b = s.viewBox.animVal, own = (p) => [p.x, p.y], svgPoints = p.animatedPoints;
        return [[r.className.animVal, r.className.baseVal, r.getAttribute('class'), r.matches('.b'), r.classList.contains('b')], [u.href.animVal, u.href.baseVal],
          [b.x, b.y, b.width, b.height], own(p.points[0]), own(svgPoints[0]), [own(p.points[0]).join(), own(svgPoints[1]).join()], m.markerUnits.animVal];
      JS
    end

    it 'makes an <a> a link for as long as it gives it an href, to the selectors and the style alike' do
      on, off = [true, 'rgb(7, 8, 9)', 'rgb(1, 2, 3)', 'rgb(4, 5, 6)', 1], [false, 'none', 'rgb(0, 0, 0)', 'rgb(0, 0, 0)', 0]
      expect(js(<<~HTML, <<~JS)).to eq([off, on, off, on, off])
        <style>a:link { stroke: rgb(7, 8, 9) } a:link text { fill: rgb(1, 2, 3) } a:link + text { fill: rgb(4, 5, 6) }</style>
        <svg id=s><a id=l><set attributeName=href to="/z" begin=1s dur=2s /><text id=t>t</text></a><text id=u>u</text></svg>
      HTML
        return at([0, 2, 4, 2, 4], () => [l.matches(':link'), style(l, 'stroke'), style(t, 'fill'), style(u, 'fill'), document.querySelectorAll('a:link').length]);
      JS
    end

    # (…a name asked for anew each time: a list a page holds, both engines renew only as the class that is written changes)
    it 'has getElementsByClassName go by the class shown, as the selectors do' do
      expect(js(<<~HTML, <<~JS)).to eq([[true, 1, 0], [false, 0, 1], [true, 1, 0]])
        <svg id=s><rect id=r class="a0 a2 a4"><set attributeName=class to="b0 b2 b4" begin=1s dur=2s /></rect></svg>
      HTML
        s.pauseAnimations();
        return [0, 2, 4].map((t) => { s.setCurrentTime(t); return [r.matches('.a' + t), ...['a', 'b'].map((name) => document.getElementsByClassName(name + t).length)]; });
      JS
      # (…its own, a lone surrogate in it too, where another attribute is animated; and one in a namespace is no class)
      expect(js(<<~HTML, <<~'JS')).to eq([1, 0, 1, true, 0, false])
        <svg id=s><rect id=r x=0><animate attributeName=x from=1 to=2 dur=100s /></rect></svg>
      HTML
        r.setAttribute('class', 'foo \ud800');
        s.setAttributeNS('urn:x', 'class', 'bar \ud800');
        return [...['\ud800', '\ufffd', 'foo'].map((name) => document.getElementsByClassName(name).length), r.matches('.foo'),
          document.getElementsByClassName('bar').length, s.matches('.bar')];
      JS
    end

    # (…Firefox's, where Chrome waits for the next frame: the text has an instance time "for the current time")
    it 'is of the new state as beginElement() and endElement() return, for a selector too' do
      expect(js('<svg id=s><a id=l><set id=a attributeName=href to="/z" begin=indefinite /></a></svg>', <<~JS)).to eq([false, true, false])
        s.pauseAnimations();
        const linked = () => l.matches(':link'), before = linked();
        a.beginElement();
        const begun = linked();
        s.setCurrentTime(2);
        a.endElement();
        return [before, begun, linked()];
      JS
    end

    it "animates XLink's href by a prefix that is declared, and nothing by one that is not" do
      {'xmlns:xlink="http://www.w3.org/1999/xlink"' => ['#p', '#q'], '' => ['#p', '#p']}.each do |declared, hrefs|
        expect(js(<<~HTML, 'return at([0, 2], () => u.href.animVal)')).to eq(hrefs)
          <svg id=s #{declared}><use id=u xlink:href="#p"><set attributeName="xlink:href" to="#q" begin=1s dur=2s /></use></svg>
        HTML
      end
    end

    # (…of an animated `xlink:href` Firefox's, and the text's, which has that one's value wherever there is no `href`: Chrome's is none)
    it 'has no base value of an XLink href while an animation gives the element the plain one' do
      {'href' => ['', '/z'], 'xlink:href' => ['/own', '/z']}.each do |name, during|
        expect(js(<<~HTML, 'return at([0, 2, 4], () => [l.href.baseVal, l.href.animVal])')).to eq([['/own', '/own'], during, ['/own', '/own']]), name
          <svg id=s xmlns:xlink="http://www.w3.org/1999/xlink"><a id=l xlink:href="/own"><set attributeName="#{name}" to="/z" begin=1s dur=2s /></a></svg>
        HTML
      end
    end

    it 'writes the base value of the plain href then, and leaves the XLink one' do
      expect(js(<<~HTML, <<~JS)).to eq([['/new', '#ap', '/new', '/x'], ['/new', '/new', '/new', '/x']])
        <svg id=s xmlns:xlink="http://www.w3.org/1999/xlink"><a id=l xlink:href="/x"><set attributeName=href to="#ap" begin=1s dur=2s /></a></svg>
      HTML
        const read = () => [l.href.baseVal, l.href.animVal, l.getAttribute('href'), l.getAttribute('xlink:href')];
        s.pauseAnimations();
        s.setCurrentTime(2);
        l.href.baseVal = '/new';
        const during = read();
        s.setCurrentTime(4);
        return [during, read()];
      JS
    end

    it 'takes the name of an attribute as it is written, white space too' do
      expect(js(<<~HTML, "s.pauseAnimations(); return [r.x.animVal.value, style(r, 'fill'), r.transform.animVal.length, r.matches('.b'), l.matches(':link')]")).to eq([1, 'rgb(0, 0, 0)', 0, false, false])
        <svg id=s><rect id=r x=1><set attributeName=" x " to=9 /><set attributeName=" fill " to=red /><animateTransform attributeName=" transform " from=9 to=9 dur=9s /><set attributeName=" class " to=b /></rect>
          <a id=l><set attributeName=" href " to="/z" /></a></svg>
      HTML
    end

    it "measures a font's unit in the style the element has as it is asked" do
      expect(js('<svg id=s width=200 height=100></svg>', <<~JS)).to eq([20, 20, 30, 30])
        s.pauseAnimations();
        s.innerHTML = '<g id=g style="font-size: 10px"><rect id=r x=0 width=5 height=5><animate attributeName=x from=0 to=2em dur=4s /></rect></g>';
        g.style.fontSize = '20px';
        s.setCurrentTime(2);
        const first = [r.x.animVal.value, r.getBBox().x];
        g.style.fontSize = '30px';
        return [...first, r.getBBox().x, r.x.animVal.value];
      JS
    end

    it 'has the transform list an animateTransform makes' do
      expect(shown('<animateTransform attributeName=transform type=scale from=1 to=3></animateTransform>', '[r.transform.animVal.length, r.transform.animVal[0].matrix.a, r.transform.baseVal[0].matrix.e]', 'transform="translate(5)"'))
        .to eq([[1, 1, 5], [1, 1.5, 5], [1, 2, 5], [1, 2.5, 5]])
      expect(shown('<animateTransform attributeName=transform type=rotate by=90 additive=sum></animateTransform>', '[r.transform.animVal.length, r.transform.animVal[1].angle, r.getCTM().e]', 'transform="translate(5)"'))
        .to eq([[2, 0, 5], [2, 22.5, 5], [2, 45, 5], [2, 67.5, 5]])
    end
  end

  describe 'what is drawn' do
    it 'moves the boxes, the hit test and what a finder sees' do
      session = page('<svg width=200 height=50><rect id=r width=20 height=20><set attributeName=x to=100 /></rect><rect id=h width=20 height=20><set attributeName=display to=none /></rect></svg>')
      expect(session.evaluate_script("[r.getBoundingClientRect().x, r.getBBox().x, document.elementFromPoint(110, 10).id, document.elementFromPoint(10, 10).localName]")).to eq([100, 100, 'r', 'svg'])
      expect(session).to have_css('#r')
      expect(session).to have_no_css('#h')
    end

    it 'goes along a path, turned with it, about its own transform' do
      box = '(() => { const m = r.getCTM(); return [m.a, m.b, m.e, m.f].map((v) => Math.round(v * 100) / 100); })()'
      expect(shown('<animateMotion path="M0,0 H40 V40" rotate=auto></animateMotion>', box, 'transform="translate(5 0)"')).to eq([[1, 0, 5, 0], [1, 0, 25, 0], [0, 1, 40, 5], [0, 1, 40, 25]])
      expect(shown('<animateMotion values="0,0; 40,0; 40,120"></animateMotion>', box, '')).to eq([[1, 0, 0, 0], [1, 0, 40, 0], [1, 0, 40, 40], [1, 0, 40, 80]])
      expect(shown('<animateMotion path="M0,0 H40" keyPoints="0;1;.5" keyTimes="0;.25;1" calcMode=linear></animateMotion>', box, '')).to eq([[1, 0, 0, 0], [1, 0, 40, 0], [1, 0, 33.33, 0], [1, 0, 26.67, 0]])
    end

    # (…the text's, which makes no exception of it, and Chrome's: Firefox moves it nowhere)
    it 'goes along the path of the very shape it moves' do
      expect(js('<svg id=s><path id=r d="M0,0 H40"><animateMotion dur=4s><mpath href="#r" /></animateMotion></path></svg>', 'return at([1, 2], () => r.getCTM().e)')).to eq([10, 20])
    end

    # (…a shape of any kind, as the text and Firefox have it: Chrome takes a `<path>` alone)
    it 'goes along the shape an mpath names' do
      expect(js('<svg id=s><circle id=c r=10 /><rect id=r><animateMotion dur=4s><mpath href="#c" /></animateMotion></rect></svg>', 'return at([0, 1, 2, 3], () => [r.getCTM().e, r.getCTM().f].map(Math.round))'))
        .to eq([[10, 0], [0, 10], [-10, 0], [0, -10]])
    end

    # (…an mpath that comes later too, Chrome's: Firefox doesn't look at it)
    it 'goes along the path of an mpath put in it later' do
      expect(js('<svg id=s><path id=p d="M0,0 H40" /><rect id=r><animateMotion dur=4s /></rect></svg>', <<~JS)).to eq([0, 20])
        s.pauseAnimations();
        s.setCurrentTime(2);
        const before = r.getCTM().e, mpath = document.createElementNS('http://www.w3.org/2000/svg', 'mpath');
        mpath.setAttribute('href', '#p');
        r.firstChild.append(mpath);
        return [before, r.getCTM().e];
      JS
    end

    it 'goes by what its values refer to as that is now' do
      markup = <<~HTML
        <svg id=s style="stroke-width: 3px; stop-opacity: .5">
          <rect id=r><set attributeName=stroke-width to=1rem /></rect>
          <rect id=q><set attributeName=stop-opacity to=inherit /></rect>
          <path id=p d="M0 0H5"><animate attributeName=d by="M0 0H10" dur=2s /></path>
        </svg>
      HTML
      expect(js(markup, <<~JS)).to eq([['16px', '0.5', 'path("M 0 0 H 10")'], ['20px', '0.25', 'path("M 0 0 H 12")']])
        s.pauseAnimations();
        s.setCurrentTime(1);
        const shown = () => [getComputedStyle(r).strokeWidth, getComputedStyle(q).stopOpacity, getComputedStyle(p).d];
        const before = shown();
        document.documentElement.style.fontSize = '20px';
        s.style.stopOpacity = '.25';
        p.setAttribute('d', 'M0 0H7');
        return [before, shown()];
      JS
    end

    # (…Chrome's: "the supplemental transformation is applied … on top of any transformations due to the target element's transform
    # property" is none of that property, whose computed value Firefox has it in)
    it 'leaves a motion out of the transform a style has' do
      expect(shown('<animateMotion to="40,0"></animateMotion>', "[style(r, 'transform'), r.transform.animVal.length]").uniq).to eq([['none', 0]])
    end

    it 'paints it, in an instance, and in an image as it is at 0' do
      image   = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'><rect width='40' height='40' fill='red'><animate attributeName='fill' values='lime;blue' dur='1s'/></rect></svg>"
      session = page(<<~HTML)
        <svg width=40 height=40 style="display: block"><rect width=40 height=40 fill=red><set attributeName=fill to=lime /></rect></svg>
        <svg width=40 height=40 style="display: block"><use href="#g" /></svg>
        <img src="#{image}" style="display: block">
        <svg style="display: none"><rect id=g width=40 height=40 fill=red><set attributeName=fill to=lime /></rect></svg>
      HTML
      session.evaluate_async_script('setTimeout(arguments[0], 300)')
      Dir.mktmpdir do |dir|
        path = File.join(dir, 'shot.png')
        session.driver.save_screenshot(path)
        raster = Raster.read(path)
        expect([20, 60, 100].map {|y| raster[20, y].first(3) }).to eq([[0, 255, 0]] * 3)
      end
    end
  end

  # (…as soon as it is asked: Chrome shows what came in at the next frame, and Firefox goes on with what was taken out until then)
  it 'follows its element into a clone, out of the document and to another place' do
    expect(js('<svg id=s><g id=g><rect id=r x=1><set attributeName=x to=5 /></rect></g></svg>', <<~JS)).to eq([5, 1, 5, 1, 5])
      const el = document.getElementById('r'), copy = el.cloneNode(true), animation = el.firstChild, answers = [el.x.animVal.value, copy.x.animVal.value];
      g.append(copy);
      answers.push(copy.x.animVal.value);
      copy.append(animation);
      el.remove();
      answers.push(el.x.animVal.value, copy.x.animVal.value);
      return answers;
    JS
  end

  it 'runs in a frame on its own' do
    session = page('<iframe id=f srcdoc="<svg id=s><rect id=r width=9 height=9><animate attributeName=x from=0 to=80 dur=4s></animate></rect></svg>"></iframe>')
    session.within_frame('f') do
      expect(session.evaluate_script('(s.pauseAnimations(), s.setCurrentTime(2), r.x.animVal.value)')).to eq(40)
    end
  end

  # Conditional processing (SVG 2 §5.6): of the element as it is now, of what it is in as it was inserted.
  # …what some of its animations are not in is copied without them (SVG 2 §5.6: the copy of an animation goes by its `href` in the tree
  # of the copies).
  describe "a <use>'s copy" do
    {
      'the animations in what it copies'           => ['<rect id=r width=20 height=9><set attributeName=width to=40 /></rect>', [40, 40]],
      'none that is elsewhere'                     => ['<rect id=r width=20 height=9></rect><set href=#r attributeName=width to=40 />', [40, 20]],
      'the one in it, under one that is elsewhere' => ['<rect id=r width=20 height=9><set attributeName=width to=40 /></rect><set href=#r attributeName=width to=80 />', [80, 40]],
      'none of its class that is elsewhere'        => ['<style>.a { width: 30px } .b { width: 50px }</style><rect id=r class=a height=9></rect><set href=#r attributeName=class to=b />', [50, 30]],
      'none of its points that is elsewhere'       => ['<polygon id=r points="0,0 10,0 10,9" /><set href=#r attributeName=points to="0,0 50,0 50,9" />', [50, 10]],
      'none of its display that is elsewhere'      => ['<rect id=r width=20 height=9></rect><set href=#r attributeName=display to=none />', [0, 20]]
    }.each do |what, (shapes, widths)|
      it "has #{what}" do
        expect(js("<svg id=s>#{shapes}<use id=u href=#r y=60 /></svg>", 'await wait(50); return [r, u].map((el) => el.getBoundingClientRect().width)')).to eq(widths)
      end
    end

    # …each length of a sum by the font and the viewport of the copy
    it 'adds up lengths of its own' do
      shape = '<rect id=r width=10 height=9><animate attributeName=width %s dur=1s fill=freeze /></rect>'
      ask   = 's.pauseAnimations(); s.setCurrentTime(2); await wait(50); return [r, u].map((el) => el.getBoundingClientRect().width)'
      expect(js("<svg id=s width=200 height=100 font-size=10>#{format(shape, 'by=1em')}<use id=u href=#r y=50 font-size=30 /></svg>", ask)).to eq([20, 40])
      expect(js("<svg id=s width=200 height=100><svg width=40 height=40>#{format(shape, 'by=50%')}</svg><use id=u href=#r y=50 /></svg>", ask)).to eq([30, 110])
    end

    it 'is where the original was, but for a transform or a motion in what it copies' do
      moves = ['<animateTransform href=#r attributeName=transform type=translate from=30 to=30 dur=9s />', '<animateMotion href=#r from="30,0" to="30,0" dur=9s />']
      moves.each do |move|
        expect(js("<svg id=s><g id=g><rect id=r width=20 height=9></rect>#{move}</g><use id=u href=#r y=60 /><use id=v href=#g y=60 /></svg>", <<~JS)).to eq([30, 0, 30])
          await wait(50);
          return [r, u, v].map((el) => el.getBoundingClientRect().x);
        JS
      end
    end
  end

  it 'does nothing in what is not processed' do
    expect(js(<<~HTML, <<~JS)).to eq([0, 2, 0, 0])
      <svg id=s><rect id=r /><g id=g systemLanguage=xx><set href="#r" attributeName=x to=1 /></g>
        <switch><g systemLanguage=xx></g><g><set href="#r" attributeName=y to=2 /></g></switch>
        <set systemLanguage=xx href="#r" attributeName=width to=3 /></svg>
    HTML
      const answers = [r.x.animVal.value, r.y.animVal.value, r.width.animVal.value];
      g.removeAttribute('systemLanguage');
      await wait(50);
      return [...answers, r.x.animVal.value];
    JS
  end
end
