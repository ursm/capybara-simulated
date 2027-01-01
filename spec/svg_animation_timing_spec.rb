# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# When SVG's animation elements are active, what they tell of it, and the methods and the events that move it (ext/csim_native/src/
# smil.rs, smil_timing.rs). Measured in Chrome 159 and Firefox 162 (2027-01-01): every figure is both's, but where one is told apart.
RSpec.describe 'the timing of SVG animation elements' do
  define_method :js do |body, script|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body style=\"margin: 0\">#{body}"]] })
    session.visit '/'
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const wait = (ms) => new Promise((go) => setTimeout(go, ms)), frame = () => new Promise(requestAnimationFrame);
      const x = () => r.x.animVal.value;
      const caught = (ask) => { try { return ask() } catch (e) { return e.name } };
      (async () => { #{script} })().then(done, (e) => done(String(e)));
    JS
  end

  # The seconds of 0 to 9 at which a `<set>` of `attributes` shows.
  define_method :active do |attributes, beside = ''|
    js("<svg id=s><rect id=r><set attributeName=x to=5 #{attributes} /></rect>#{beside}</svg>", <<~JS)
      s.pauseAnimations();
      return Array.from({length: 10}, (_, i) => (s.setCurrentTime(i), x() === 5 ? i : '')).join('');
    JS
  end

  {
    'dur=2s'                                 => '01',
    'dur=2s fill=freeze'                     => '0123456789',
    'dur=2s repeatCount=2'                   => '0123',
    'dur=2s repeatCount=indefinite end=7s'   => '0123456',
    'begin="2s;5s" dur=1s'                   => '25',
    'begin="1s;2s" dur=3s restart=never'     => '123',
    'begin="1s;2s" dur=3s'                   => '1234',
    'begin=indefinite dur=3s'                => '',
    'begin=-1s dur=3s'                       => '01',
    'dur=5s max=2s'                          => '01',
    'begin=2s end="indefinite;1s"'           => '23456789',
    'begin="0s;2s" end="1s;indefinite"'      => '023456789',
    'begin=2s end=1s'                        => '',
    # (…as what is no condition at all: SMIL 3 "treated as though "indefinite" were specified")
    'begin=2s end="foo;1s"'                  => '23456789',
    'begin=b.begin+1s dur=1s'                => '4',
    'begin=b.end dur=1s'                     => '5',
    'end=2s'                                 => '01',
    # (…Firefox's: Chrome shows the value until a `min` is over, and passes by a `repeatDur` of 0)
    'dur=2s min=4s'                          => '01',
    'dur=2s repeatDur=0s'                    => ''
  }.each do |attributes, seconds|
    it "is active with #{attributes} in [#{seconds}]" do
      expect(active(attributes, '<rect><set id=b attributeName=y to=1 begin=3s dur=1s repeatCount=2 /></rect>')).to eq(seconds)
    end
  end

  it 'has the interface of SVGAnimationElement' do
    interfaces = %w[SVGAnimateElement SVGSetElement SVGAnimateMotionElement SVGAnimateTransformElement SVGMPathElement]
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=9 begin=2s dur=3s /><set id=b attributeName=y to=1 begin=indefinite /></rect></svg>', <<~JS)).to eq([interfaces, 'r', 2, 3, 'InvalidStateError', 'NotSupportedError', 1.5])
      s.pauseAnimations();
      s.setCurrentTime(1.5);
      const make = (name) => document.createElementNS('http://www.w3.org/2000/svg', name).constructor.name;
      return [['animate', 'set', 'animateMotion', 'animateTransform', 'mpath'].map(make), a.targetElement.id, a.getStartTime(), a.getSimpleDuration(),
        caught(() => b.getStartTime()), caught(() => b.getSimpleDuration()), a.getCurrentTime()];
    JS
  end

  it 'animates the element its href names, or its parent, and none it cannot find' do
    expect(js('<svg><rect id=r /><g id=g><set id=a href="#r" attributeName=x to=5 /><set id=b href="#none" attributeName=x to=9 /></g></svg><p id=p></p>', <<~JS)).to eq([5, 'r', nil, 'g', nil])
      const answers = [x(), a.targetElement.id, b.targetElement];
      b.removeAttribute('href');
      answers.push(b.targetElement.id);
      b.setAttribute('href', '#p');
      return [...answers, b.targetElement];
    JS
  end

  # (…at once, as Firefox has it, where Chrome shows it at the next frame; the end that is due stands for the begin made since, as
  # Chrome has it, where Firefox drops it)
  it 'begins and ends an element as a script says' do
    expect(js('<svg id=s><rect id=r><set id=a attributeName=x to=5 begin=indefinite dur=4s /></rect></svg>', <<~JS)).to eq([0, 5, 1, 0, 0, 5, 5])
      s.pauseAnimations();
      s.setCurrentTime(1);
      const answers = [x()];
      a.beginElement();
      answers.push(x(), a.getStartTime());
      s.setCurrentTime(2);
      a.endElement();
      answers.push(x());
      a.beginElementAt(1);
      a.endElementAt(2);
      answers.push(x());
      s.setCurrentTime(3.5);
      answers.push(x());
      // (…an end told to one not begun yet is none)
      s.setCurrentTime(4.5);
      return [...answers, x()];
    JS
  end

  it 'starts over from what it was told, put back in the document or moved to another' do
    markup = '<svg id=s><rect id=r><set id=a attributeName=x to=5 begin="indefinite;r.click" /></rect></svg><svg id=t><rect id=q /></svg>'
    expect(js(markup, <<~JS)).to eq([[0, 5, 1], [0, 0, 5, 1], [0, 5, 3]])
      const set = a, rect = r, start = () => caught(() => set.getStartTime()), other = () => q.x.animVal.value;
      for (const svg of [s, t]) svg.pauseAnimations();
      s.setCurrentTime(1);
      t.setCurrentTime(2);
      set.beginElement();
      await frame(); await frame();
      set.remove();
      const answers = [[rect.x.animVal.value]];
      await frame(); await frame();
      rect.append(set);
      await frame(); await frame();
      answers[0].push(rect.x.animVal.value, start());
      t.setCurrentTime(0);
      q.append(set);
      await frame(); await frame();
      answers.push([rect.x.animVal.value, other()]);
      t.setCurrentTime(2);
      answers[1].push(other(), start());
      const next = set.cloneNode();
      set.remove();
      rect.append(next);
      s.setCurrentTime(3);
      rect.dispatchEvent(new Event('click'));
      await frame(); await frame();
      next.remove();
      answers.push([rect.x.animVal.value]);
      await frame(); await frame();
      rect.append(next);
      await frame(); await frame();
      answers[2].push(rect.x.animVal.value, next.getStartTime());
      return answers;
    JS
  end

  # (…Chrome's, where Firefox throws an NS_ERROR_FAILURE: the text has the call "create a begin instance time", and no exception)
  it 'begins at 0 by a method called while it is in no document' do
    expect(js('<svg id=s><rect id=r><set id=a attributeName=x to=5 begin=indefinite /></rect></svg>', <<~JS)).to eq([0, 5, 0, 0, 5, 3])
      const set = a, made = a.cloneNode();
      s.pauseAnimations();
      s.setCurrentTime(1);
      set.remove();
      set.beginElement();
      set.endElement();
      const answers = [x()];
      r.append(set);
      answers.push(x(), set.getStartTime());
      set.remove();
      made.beginElementAt(3);
      r.append(made);
      answers.push(x());
      s.setCurrentTime(4);
      return [...answers, x(), made.getStartTime()];
    JS
  end

  # (…the last Firefox's, where Chrome goes on with the interval: of a begin and an end in one turn the text has both)
  it 'ends nothing for a method of an element that is not active' do
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=100 begin="2s;indefinite" dur=10s /></rect></svg>', <<~JS)).to eq([8, ['b'], 20, 0, ['b', 'e']])
      const told = [];
      for (const type of ['begin', 'end']) a.addEventListener(type + 'Event', () => told.push(type[0]));
      const at = (time) => { s.setCurrentTime(time); return Math.round(x()); };
      s.pauseAnimations();
      at(1);
      a.endElementAt(1.5);
      const answers = [at(2.8)];
      await frame(); await frame();
      answers.push([...told], at(4));
      a.endElementAt(1);
      answers.push(at(5.5));
      await frame(); await frame();
      return [...answers, told];
    JS
    # …where by the text "each method call creates a single instance time (in the appropriate instance times list)": an end list with none
    # after the begin to come, which would then not be (SMIL 3)
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=100 begin=2s dur=10s /></rect></svg>', <<~JS)).to eq([0, 10, 50])
      s.pauseAnimations();
      s.setCurrentTime(1);
      a.endElement();
      return [1.5, 3, 7].map((time) => { s.setCurrentTime(time); return Math.round(x()); });
    JS
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=100 begin=indefinite dur=10s /></rect></svg>', <<~JS)).to eq([['b'], 1, 5, 'InvalidStateError'])
      const told = [];
      for (const type of ['begin', 'end']) a.addEventListener(type + 'Event', () => told.push(type[0]));
      s.pauseAnimations();
      s.setCurrentTime(1);
      a.endElement();
      a.beginElement();
      await frame(); await frame();
      const answers = [[...told], a.getStartTime()];
      a.endElementAt(1);
      s.setCurrentTime(1.5);
      answers.push(x());
      s.setCurrentTime(2.5);
      return [...answers, caught(() => a.getStartTime())];
    JS
  end

  # (…Chrome's, but for the start time, which is 0 there; Firefox's methods throw an error of no kind)
  it 'does nothing for a method of an element in no document' do
    expect(js('', <<~JS)).to eq([nil, 0, 'InvalidStateError', 'TypeError'])
      const a = document.createElementNS('http://www.w3.org/2000/svg', 'animate');
      a.beginElement();
      a.endElementAt(1);
      return [a.targetElement, a.getCurrentTime(), caught(() => a.getStartTime()), caught(() => a.beginElementAt(NaN))];
    JS
  end

  # …and its attribute's handler has it as `evt`, as any SVG element's. (A TimeEvent with a `detail`: the text's and Firefox's, where
  # Chrome fires a plain Event.)
  it 'fires beginEvent, repeatEvent and endEvent, which neither bubble nor cancel' do
    markup = '<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=9 begin=indefinite dur=.1s repeatCount=3 onrepeat="told.push(evt.type + evt.detail)" /></rect></svg><script>told = []</script>'
    expect(js(markup, <<~JS)).to eq([%w[beginEvent repeatEvent1 repeatEvent2 endEvent0], [false, false, true, 'TimeEvent', true]])
      let last;
      s.addEventListener('endEvent', () => told.push('bubbled'));
      a.addEventListener('beginEvent', (e) => told.push(e.type));
      a.onend = (e) => { told.push(e.type + e.detail); last = [e.bubbles, e.cancelable, e.isTrusted, e.constructor.name, e.view === window]; };
      a.beginElement();
      await wait(600);
      return [told, last];
    JS
  end

  # (…the ends first, Firefox's order)
  it 'tells of what a seek ends and begins, and of no iteration it goes past' do
    expect(js('<svg id=s><rect id=r><set id=a attributeName=x to=5 begin=1s dur=1s repeatCount=3 /><set id=b attributeName=y to=5 begin=a.end dur=1s /></rect></svg>', <<~JS)).to eq(%w[a.beginEvent a.endEvent b.beginEvent])
      const told = [];
      for (const type of ['beginEvent', 'endEvent', 'repeatEvent']) for (const el of [a, b]) el.addEventListener(type, () => told.push(el.id + '.' + type));
      s.pauseAnimations();
      s.setCurrentTime(1.5);
      await frame(); await frame();
      s.setCurrentTime(4.5);
      await frame(); await frame();
      return told;
    JS
  end

  # What came of scripts and events is let go of as the time is set back (SMIL 3 "Resetting element state": "any instance times
  # associated with past Event-values, Repeat-values, Accesskey-values or added via DOM method calls are removed"), but for the begin of an
  # interval the new time is in. (Chrome 159 and Firefox 162 keep them; both have mended that since, crbug.com/40957718 and
  # bugzil.la/2098601.)
  # (…Firefox's: Chrome plays it anew, 42.75 for the 2s)
  it 'stays frozen where it ended, whatever its dur is made' do
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x from=0 to=90 dur=.4s fill=freeze /></rect></svg>', <<~JS)).to eq([90, 90, 90, 50, 25])
      s.pauseAnimations(); s.setCurrentTime(1);
      const shown = [x(), ...['.9s', '2s'].map((dur) => (a.setAttribute('dur', dur), x()))];
      a.setAttribute('to', '50'); shown.push(x());
      s.setCurrentTime(0); s.setCurrentTime(1);
      return [...shown, x()];
    JS
  end

  it 'forgets what a script began as the time is set back before it' do
    expect(js('<svg id=s><rect id=r><animate id=a attributeName=x to=5 begin=indefinite dur=4s fill=freeze /></rect></svg>', <<~JS)).to eq([2, 5, 5, 'InvalidStateError', 0, 'InvalidStateError'])
      const start = () => { try { return a.getStartTime(); } catch (e) { return e.name; } }, answers = [];
      s.pauseAnimations();
      for (const [time, begins] of [[2, true], [5, true], [5.5, false], [1, false], [6, false]]) {
        s.setCurrentTime(time);
        if (begins) a.beginElement();
        answers.push(start());
        if (time === 1) answers.push(x());
      }
      return answers;
    JS
  end

  it 'begins with an event of its target or of another element, at the frame after it' do
    expect(js('<button id=k></button><svg id=s><g id=g><rect id=r><set attributeName=x to=5 begin=click /></rect></g><rect><set href="#r" attributeName=y to=6 begin="g.click+.2s" /></rect><set href="#r" attributeName=height to=7 begin=k.poke /></svg>', <<~JS)).to eq([0, 5, 0, 6, 0, 7])
      r.dispatchEvent(new Event('click', {bubbles: true}));
      const answers = [x()];
      await wait(60);
      answers.push(x(), r.y.animVal.value);
      await wait(300);
      answers.push(r.y.animVal.value, r.height.animVal.value);
      k.dispatchEvent(new Event('poke'));
      await wait(60);
      return [...answers, r.height.animVal.value];
    JS
  end

  # (…an event of before the load is one of time 0)
  it 'begins with an event by a condition a script gave it, or one that came before the load' do
    expect(js('<svg id=s><rect id=r><set id=a attributeName=x to=5 begin=indefinite /><set attributeName=y to=6 begin=early.poke dur=.05s /><set attributeName=height to=7 begin=early.poke /><g id=early></g></rect></svg><script>early.dispatchEvent(new Event("poke"))</script>', <<~JS)).to eq([[0, 7], [5, 0, 7]])
      const before = [x(), r.height.animVal.value];
      a.setAttribute('begin', 'click');
      r.dispatchEvent(new Event('click'));
      await wait(150);
      return [before, [x(), r.y.animVal.value, r.height.animVal.value]];
    JS
  end

  it "begins with the user's own click" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><svg><rect id=r width=50 height=50 fill=red><set attributeName=visibility to=hidden begin=click /></rect></svg>']] })
    session.visit '/'
    session.find('#r').click
    expect(session).to have_no_css('#r')
  end

  # (…a test of its own as it is now: Chrome's is as it was inserted, and shows as of the next frame)
  it 'animates an element from its insertion to its removal, and not one before the load' do
    expect(js('<svg id=s><rect id=r><set id=a attributeName=x to=5 /></rect></svg><script>early = r.x.animVal.value</script>', <<~JS)).to eq([0, 5, 0, 5, 0])
      const a = r.firstChild;
      const answers = [early, x()];
      a.remove();
      answers.push(x());
      r.append(a);
      answers.push(x());
      a.setAttribute('systemLanguage', 'xx');
      return [...answers, x()];
    JS
  end

  it 'tells of each iteration, however many of them go by in a frame' do
    markup = '<svg><rect><animate attributeName=x from=0 to=9 begin=.1s dur=.001s repeatCount=40 onrepeat="told.push(evt.detail)" onend="told.push(evt.type)" /></rect></svg><script>told = []</script>'
    expect(js(markup, 'await wait(400); return told')).to eq([*1..39, 'endEvent'])
  end

  # …a ring that never ends too, one 70 ms after another and not some at once as a step of the clock ends, as an endless CSS
  # animation tells of its own.
  it 'tells of what goes round for ever as it happens' do
    told = js(<<~HTML, <<~JS)
      <svg><rect><set id=a attributeName=x to=5 begin="0s;b.end" dur=.03s /><set id=b attributeName=x to=5 begin=a.end dur=.04s /></rect></svg>
    HTML
      const told = [];
      a.addEventListener('beginEvent', () => told.push(performance.now()));
      await wait(700);
      return told;
    JS
    expect(told.first(8).each_cons(2).map {|a, b| b - a }).to all(be > 15)
  end

  it 'tells of the begin of one that begins between two frames once' do
    markup = '<svg><rect><set attributeName=x to=5 begin=.105s dur=9s repeatCount=5 onbegin="told.push(evt.type)" onrepeat="told.push(evt.detail)" /></rect></svg><script>told = []</script>'
    expect(js(markup, 'await wait(400); return told')).to eq(['beginEvent'])
  end

  # (…Chrome's: Firefox tells of the iterations too)
  it 'tells of the begin alone of one inserted when iterations of it have gone by' do
    expect(js('<svg id=s><rect id=r></rect></svg>', <<~JS)).to eq(['beginEvent'])
      const a = document.createElementNS('http://www.w3.org/2000/svg', 'animate'), told = [];
      for (const [name, value] of Object.entries({attributeName: 'x', to: 5, dur: '1s', repeatCount: 5})) a.setAttribute(name, value);
      for (const type of ['beginEvent', 'repeatEvent']) a.addEventListener(type, (e) => told.push(type));
      s.setCurrentTime(2.5);
      r.append(a);
      await wait(100);
      return told;
    JS
  end

  # Chrome's, where Firefox converts the time from one timeline to the other: the text has no word on it.
  it 'takes the time of an element of another fragment as it is on its own timeline' do
    expect(js('<svg id=t><rect><set id=a attributeName=x to=1 begin=2s dur=1s /></rect></svg><svg id=s><rect id=r><set id=b attributeName=x to=5 begin=a.begin /></rect></svg>', <<~JS)).to eq(2)
      t.pauseAnimations();
      t.setCurrentTime(1);
      s.pauseAnimations();
      s.setCurrentTime(2);
      return b.getStartTime();
    JS
  end

  it 'begins each of a long chain of elements, whichever way the document has it' do
    chain = Array.new(30) {|i| %(<rect><set id=a#{i} attributeName=x to=5 begin="#{i == 29 ? '0s' : "a#{i + 1}.begin"}" /></rect>) }.join
    expect(js("<svg id=s>#{chain}</svg>", 'return [...s.children].filter((el) => el.x.animVal.value === 5).length')).to eq(30)
  end

  # Of elements that begin together the one timed by another is over it (SMIL Animation §3.5), any number of them so timed.
  it 'puts an element over the one it is timed by' do
    expect(js('<svg id=s><rect id=r><set attributeName=x to=5 begin=b.begin /><set id=b attributeName=x to=6 /></rect></svg>', 'return x()')).to eq(5)
    random = Random.new(3)
    timed  = Array.new(60) {|i| %(<set id=a#{i} attributeName=x to=5 begin="0s;a#{random.rand(60)}.begin" />) }.join
    expect(js("<svg id=s><rect id=r>#{timed}</rect></svg>", 'return x()')).to eq(5)
  end

  # A ring of elements that begin one another is waited for until each has been, and no longer.
  it 'comes to each of a ring of elements while a finder waits' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><svg><rect width=9 height=9><set id=a attributeName=x to=5 dur=.5s begin="0s;b.end" /></rect><rect id=q width=9 height=9 visibility=hidden><set id=b attributeName=visibility to=visible begin=a.end dur=.5s /></rect></svg>']] })
    session.visit '/'
    expect(session).to have_css('#q', wait: 3)
  end

  # …as one of CSS's does, which is waited for until it has begun and been once round.
  describe 'an animation that never ends, to a waiting finder' do
    # How far the page's clock goes as a finder waits for what never comes, in milliseconds.
    define_method :waited do |*animations, script: '', framed: false|
      shapes  = animations.map {|attributes| "<rect width=9 height=9><animate attributeName=x from=0 to=9 #{attributes} /></rect>" }.join
      html    = "<!DOCTYPE html><meta charset=utf-8><svg>#{shapes}</svg><script>#{script}</script>"
      session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [framed && env['PATH_INFO'] == '/' ? '<!DOCTYPE html><iframe src="/framed"></iframe>' : html]] })
      session.visit '/'
      expect(session).to have_no_css('.late', wait: 0.1)
      expect(session.has_css?('.late', wait: 1)).to be false
      session.evaluate_script('performance.now()')
    end

    {
      'one of itself'                            => [0..300, 'dur=.5s repeatCount=indefinite'],
      'a ring'                                   => [300..1000, 'id=a dur=.3s begin="0;b.end"', 'id=b dur=.3s begin=a.end'],
      'one begun by its own event'               => [300..1000, 'id=a dur=.3s begin="0;a.endEvent"'],
      'a ring of events that another begins by'  => [300..1000, 'id=a dur=.3s begin="0;b.endEvent"', 'id=b dur=.3s begin=a.end', 'dur=.1s begin=b.beginEvent'],
      'a ring of three by their events'          => [500..1500, 'id=a dur=.2s begin="0;c.endEvent"', 'id=b dur=.2s begin=a.endEvent', 'id=c dur=.2s begin=b.endEvent'],
      'a ring of events some time after them'    => [500..1500, 'id=a dur=.2s begin="0;b.endEvent+.2s"', 'id=b dur=.2s begin=a.beginEvent+.3s'],
      'a ring that others begin by'              => [600..1200, 'id=a dur=.6s begin="0;c.end+.25s"', 'dur=.6s begin="a.begin+.1s"', 'id=c dur=.6s begin="a.begin+.2s"'],
      'a ring that others begin by one another'  => [300..1000, 'id=a dur=.3s begin="0;b.end"', 'id=b dur=.3s begin=a.end', 'id=c dur=.1s begin=b.begin+.1s', 'dur=.1s begin=c.end'],
      'a ring that others end by'                => [300..1000, 'id=a dur=.3s begin="0;b.end"', 'id=b dur=.3s begin=a.end', 'dur=9s begin="0;a.end" end="b.begin;a.begin"'],
      'two rings'                                => [300..1200, 'id=a dur=.3s begin="0;b.end"', 'id=b dur=.3s begin=a.end', 'id=c dur=.2s begin="0;d.end"', 'id=d dur=.2s begin=c.end'],
      'one that another begins at the third of'  => [1500..2500, 'id=a dur=.5s repeatCount=indefinite', 'dur=.5s begin="a.repeat(3)"'],
      'one that another ends at the third of'    => [1500..2500, 'id=a dur=.5s repeatCount=indefinite', 'dur=indefinite begin=0 end="a.repeat(3)"'],
      'a ring that another begins long after'    => [2000..3000, 'id=a dur=.3s begin="0;b.end"', 'id=b dur=.3s begin=a.end', 'dur=.3s begin="a.begin+2s"']
    }.each do |what, (clock, *animations)|
      it "is waited for no longer than it is new, of #{what}" do
        expect(waited(*animations)).to be_between(clock.begin, clock.end)
      end
    end

    it 'is waited for no longer than it is new, of a ring of events in a frame' do
      expect(waited('id=a dur=.3s begin="0;b.endEvent"', 'id=b dur=.3s begin=a.endEvent', framed: true)).to be_between(300, 1200)
    end

    it 'is waited for no longer than it is new, of a ring an event began' do
      going = 'addEventListener("load", () => document.querySelector("rect").dispatchEvent(new Event("go")))'
      expect(waited('id=a dur=.3s begin="go;b.end"', 'id=b dur=.3s begin=a.end', script: going)).to be_between(300, 1000)
    end
  end

  it 'leaves a waiting finder and the clock alone where an animation never ends' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><svg><rect width=9 height=9><animate attributeName=x from=0 to=9 dur=1s repeatCount=indefinite /></rect></svg><script>frames = 0; (function f() { frames++; if (frames < 5) requestAnimationFrame(f) })()</script>']] })
    session.visit '/'
    began = session.evaluate_script('performance.now()')
    20.times { session.evaluate_script('1') }
    expect(session.evaluate_script('performance.now()') - began).to be < 1000
    expect(session).to have_no_css('.late', wait: 0.1)
  end
end
