# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# `document.startViewTransition()` (CSS View Transitions 1, and what Chrome and Firefox both ship of level 2): the
# ViewTransition's promises and their order, the tree of pseudo-elements and its styles, and what a click hits meanwhile.
# The figures are both engines', but where a comment tells them apart.
RSpec.describe 'View transitions' do
  let(:page) do
    <<~HTML
      <style>#a { view-transition-name: foo; view-transition-class: c1 c2; width: 100px; height: 50px; position: absolute; left: 20px; top: 30px }</style>
      <div id="a">a</div><button id="b" onclick="window.clicks = (window.clicks || 0) + 1">b</button><p id="p">text
    HTML
  end
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset='utf-8'>#{page}"]] }) }

  before { session.visit '/' }

  # The answer of the steps `body`, with what the promises of `watch(transition)` came to in `state(transition)`.
  def run(body)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], root = document.documentElement, a = document.querySelector('#a');
      const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
      const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
      const styleOf = (pseudo) => getComputedStyle(root, pseudo);
      const PROMISES = ['ready', 'updateCallbackDone', 'finished'], states = new Map();
      const watch = (t) => {
        const own = PROMISES.map(() => 'pending');
        PROMISES.forEach((name, i) => t[name].then(() => { own[i] = 'fulfilled'; }, (e) => { own[i] = e.name; }));
        states.set(t, own);
        return t;
      };
      const state = (t) => states.get(t).join(' ');
      (async () => { #{body} })().then(done, (e) => done(`${e.name}: ${e.message}`));
    JS
  end

  describe 'the ViewTransition' do
    it 'calls the update back after the frame that captured the old state, and is finished as its animations are' do
      expect(run(<<~JS)).to eq(['sync', 'micro', 'timer', 'frame', 'callback', 'callback micro', 'done', 'ready', 'next frame', 'finished', true])
        const log = [], start = performance.now();
        const t = document.startViewTransition(() => { log.push('callback'); queueMicrotask(() => log.push('callback micro')); });
        log.push('sync');
        queueMicrotask(() => log.push('micro'));
        setTimeout(() => log.push('timer'));
        requestAnimationFrame(() => { log.push('frame'); requestAnimationFrame(() => log.push('next frame')); });
        t.updateCallbackDone.then(() => log.push('done'));
        t.ready.then(() => log.push('ready'));
        await t.finished;
        const took = performance.now() - start;
        return [...log, 'finished', took >= 250 && took < 400];
      JS
    end

    it 'takes a callback, options, or neither' do
      expect(run(<<~JS)).to eq([[], [], [], %w[a b], [], 'TypeError', 'TypeError'])
        return [undefined, null, {}, {update: null, types: ['a', 'a', 'b']}, {update() {}, types: null}, 'x', 5].map((argument) => {
          try {
            const t = document.startViewTransition(argument);
            t.ready.catch(() => {});
            t.skipTransition();
            return [...t.types];
          } catch (e) { return e.name; }
        });
      JS
    end

    it 'is skipped with its callback called all the same' do
      expect(run(<<~JS)).to eq([['skipped', 'callback'], 'AbortError fulfilled fulfilled', nil])
        const log = [], t = watch(document.startViewTransition(() => { log.push('callback'); }));
        t.skipTransition();
        log.push('skipped');
        await t.finished;
        await 0;
        return [log, state(t), document.activeViewTransition];
      JS
    end

    it 'is skipped with its animations gone at once, and once' do
      expect(run(<<~JS)).to eq([true, 0, nil, 'fulfilled fulfilled fulfilled'])
        const t = watch(document.startViewTransition());
        await t.ready;
        const running = document.getAnimations().length > 0;
        t.skipTransition();
        const left = document.getAnimations().length;
        const again = t.skipTransition();
        await sleep(0);
        return [running, left, again, state(t)];
      JS
    end

    # (…the rejections of `updateCallbackDone` and `finished` unhandled, as Firefox reports; Chrome reports the one of `ready` too,
    # which the text marks as handled, as it does the one of `finished`, against both engines)
    it 'fails with what its callback throws or rejects with' do
      expect(run(<<~JS)).to eq(['RangeError RangeError RangeError', ['updateCallbackDone', 'finished'], 'SyntaxError SyntaxError SyntaxError'])
        const unhandled = [];
        addEventListener('unhandledrejection', (e) => {
          unhandled.push(['updateCallbackDone', 'ready', 'finished'].find((name) => t[name] === e.promise));
          e.preventDefault();
        });
        const t = document.startViewTransition(() => { throw new RangeError('x'); });
        await sleep(100);
        const reported = [...unhandled], u = watch(document.startViewTransition(async () => { await sleep(20); throw new SyntaxError('y'); }));
        watch(t);
        await sleep(200);
        return [state(t), reported, state(u)];
      JS
    end

    it 'skips the one before it, both callbacks called in order' do
      expect(run(<<~JS)).to eq([%w[first second], 'AbortError fulfilled fulfilled', 'fulfilled fulfilled pending'])
        const log = [];
        const first = watch(document.startViewTransition(() => { log.push('first'); }));
        const second = watch(document.startViewTransition(() => { log.push('second'); }));
        await second.ready;
        await 0;
        return [log, state(first), state(second)];
      JS
    end

    it 'is skipped where two elements have one name, in the old state or the new' do
      expect(run(<<~JS)).to eq(['InvalidStateError fulfilled fulfilled'] * 2)
        const other = document.querySelector('#p');
        const inNew = watch(document.startViewTransition(() => { other.style.viewTransitionName = 'foo'; }));
        await sleep(100);
        const inOld = watch(document.startViewTransition());
        await sleep(100);
        return [state(inNew), state(inOld)];
      JS
    end

    # (…Chrome's 4 s; Firefox waits longer)
    it 'waits 4 seconds for its callback to be done' do
      session.execute_script(<<~JS)
        window.t = document.startViewTransition(() => new Promise((resolve) => { window.settle = resolve; }));
        t.ready.catch((e) => { window.failed = e.name; });
      JS
      expect(session.evaluate_script('window.failed')).to be_nil
      session.driver.browser.advance_virtual_clock_ms(3_000)
      expect(session.evaluate_script('window.failed')).to be_nil
      session.driver.browser.advance_virtual_clock_ms(1_500)
      expect(session.evaluate_script('window.failed')).to eq('TimeoutError')
    end

    it 'is skipped where the old state has no document element' do
      expect(run(<<~JS)).to eq(['InvalidStateError fulfilled fulfilled', 'html'])
        const t = watch(document.startViewTransition(() => { document.append(root); }));
        root.remove();
        await t.finished;
        return [state(t), document.elementFromPoint(300, 300).localName];
      JS
    end

    it 'is refused to a document no window shows' do
      expect(run(<<~JS)).to eq('InvalidStateError fulfilled fulfilled')
        const t = watch(document.implementation.createHTMLDocument().startViewTransition());
        await sleep(50);
        return state(t);
      JS
    end

    # (…Chrome's, and the WPT's: Firefox has an InvalidStateError for the first, and answers nothing of the second)
    it 'is skipped for a document no longer active, as with a callback of one' do
      expect(run(<<~JS)).to eq(['a', 'AbortError fulfilled fulfilled', 'AbortError AbortError AbortError'])
        const frame = document.body.appendChild(document.createElement('iframe')), left = frame.contentDocument;
        const callback = new frame.contentWindow.Function('');
        frame.remove();
        const t = watch(left.startViewTransition({update() {}, types: ['a']}));
        const u = watch(document.startViewTransition(callback));
        await sleep(100);
        return [[...t.types].join(), state(t), state(u)];
      JS
    end

    it 'is skipped as the window is resized' do
      session.execute_script "document.startViewTransition().finished.then(() => { window.finished = innerWidth; });"
      session.current_window.resize_to 500, 400
      session.evaluate_async_script('setTimeout(arguments[0], 40)')

      expect(session.evaluate_script('[window.finished, document.activeViewTransition]')).to eq([500, nil])
    end

    it 'holds the page\'s animation frames while its callback is waited for' do
      expect(run(<<~JS)).to eq([true, 0])
        let frames = 0, on = true, meanwhile;
        const count = () => { frames++; if (on) requestAnimationFrame(count); };
        requestAnimationFrame(count);
        await sleep(60);
        const before = frames;
        const t = document.startViewTransition(async () => { const from = frames; await sleep(150); meanwhile = frames - from; });
        await t.ready;
        on = false;
        return [before > 0, meanwhile];
      JS
    end
  end

  describe 'its types' do
    it 'are a live set that `:active-view-transition-type()` goes by, on the root from the call until it is finished' do
      expect(run(<<~JS)).to eq([[false, false, false], [true, true, false], [true, false, true], [false, false, false], ['x'], true])
        const seen = () => [':active-view-transition', ':active-view-transition-type(fwd)', ':active-view-transition-type(back, x)'].map((s) => root.matches(s));
        const log = [seen()];
        const t = document.startViewTransition({types: ['fwd']});
        log.push(seen());
        await t.ready;
        t.types.delete('fwd');
        t.types.add('x');
        log.push(seen());
        await t.finished;
        log.push(seen());
        return [...log, [...t.types], t.types === t.types];
      JS
    end

    it 'restyle the page' do
      expect(run(<<~JS)).to eq(['rgb(1, 2, 3) 77px', 'rgb(1, 2, 3) 50px', 'rgb(0, 0, 0) 50px'])
        document.head.insertAdjacentHTML('beforeend', `<style>#p { width: 50px }
          :root:active-view-transition #p { color: rgb(1, 2, 3) } :root:active-view-transition-type(fwd) #p { width: 77px }</style>`);
        const seen = () => { const s = getComputedStyle(document.querySelector('#p')); return `${s.color} ${s.width}`; };
        const t = document.startViewTransition({types: ['fwd']});
        const log = [seen()];
        t.types.clear();
        log.push(seen());
        await t.finished;
        return [...log, seen()];
      JS
    end
  end

  describe 'its tree' do
    it 'has the figures of the old state and the new' do
      expect(run(<<~JS)).to eq([
        const t = document.startViewTransition(() => { a.style.left = '200px'; a.style.height = '80px'; });
        await t.ready;
        document.getAnimations().forEach((animation) => animation.pause());
        const seen = (pseudo, ...names) => names.map((name) => styleOf(pseudo)[name]);
        return [
          seen('::view-transition', 'position', 'width', 'height').join() === `absolute,${innerWidth}px,${innerHeight}px`,
          seen('::view-transition-group(foo)', 'position', 'width', 'height', 'transform', 'animationName', 'animationDuration'),
          seen('::view-transition-image-pair(foo)', 'position', 'isolation'),
          seen('::view-transition-old(foo)', 'width', 'height', 'animationName', 'mixBlendMode'),
          seen('::view-transition-new(foo)', 'width', 'height', 'animationName', 'opacity'),
          styleOf('::view-transition-group(*)').length, styleOf('::view-transition-group(foo.c1)').length
        ];
      JS
        true,
        ['absolute', '100px', '50px', 'matrix(1, 0, 0, 1, 20, 30)', '-ua-view-transition-group-anim-foo', '0.25s'],
        %w[absolute isolate],
        ['100px', '50px', '-ua-view-transition-fade-out, -ua-mix-blend-mode-plus-lighter', 'plus-lighter'],
        ['100px', '80px', '-ua-view-transition-fade-in, -ua-mix-blend-mode-plus-lighter', '0'],
        0, 0
      ])
    end

    it 'has its animations in getAnimations(), of the root, by depth' do
      expect(run(<<~JS)).to eq([true, 0, 10, %w[group(root) group(foo) old(root) old(root) new(root) new(root) old(foo) old(foo) new(foo) new(foo)]])
        const t = document.startViewTransition();
        await t.ready;
        const all = document.getAnimations();
        return [
          all.every((animation) => animation instanceof CSSAnimation && animation.effect.target === root),
          root.getAnimations().length, root.getAnimations({subtree: true}).length,
          all.map((animation) => animation.effect.pseudoElement.replace('::view-transition-', ''))
        ];
      JS
    end

    it 'is styled by name, by class and by what is in a pair, and tells the root of its animations' do
      expect(run(<<~JS)).to eq(['rgb(2, 2, 2)', 'rgb(1, 1, 1)', 'none', 'rgb(0, 0, 0)', [['animationstart', 'html', '::view-transition-new(late)']]])
        document.head.insertAdjacentHTML('beforeend', `<style>
          ::view-transition-group(.c1) { color: rgb(2, 2, 2) }
          ::view-transition-new(*):only-child { color: rgb(1, 1, 1) }
          ::view-transition-old(foo), ::view-transition-group(root) { animation: none }</style>`);
        const events = [];
        document.addEventListener('animationstart', (e) => { if (e.pseudoElement.includes('late')) events.push([e.type, e.target.localName, e.pseudoElement]); });
        const t = document.startViewTransition(() => {
          document.body.insertAdjacentHTML('beforeend', '<div style="view-transition-name: late">late</div>');
        });
        await t.ready;
        const seen = [styleOf('::view-transition-group(foo)').color, styleOf('::view-transition-new(late)').color, styleOf('::view-transition-old(foo)').animationName, styleOf('::view-transition-group(root)').color];
        await t.finished;
        return [...seen, events];
      JS
    end

    it 'follows the new element, and is over as that one is gone' do
      expect(run(<<~JS)).to eq(['matrix(1, 0, 0, 1, 20, 30)', 'matrix(1, 0, 0, 1, 300, 30)', 'fulfilled fulfilled fulfilled'])
        document.head.insertAdjacentHTML('beforeend', '<style>::view-transition-group(*) { animation-name: none !important }</style>');
        const t = watch(document.startViewTransition());
        await t.ready;
        const log = [styleOf('::view-transition-group(foo)').transform];
        a.style.left = '300px';
        await frame();
        await frame();
        log.push(styleOf('::view-transition-group(foo)').transform);
        a.remove();
        await frame();
        await frame();
        await sleep(0);
        return [...log, state(t)];
      JS
    end
  end

  describe 'an animation in its tree' do
    it 'names its pseudo-element with no escapes' do
      expect(run(<<~JS)).to eq([['::view-transition-group(1 a)', '::view-transition-new(1 a)', '::view-transition-old(1 a)'], ['::view-transition-group(1 a)']])
        a.style.viewTransitionName = CSS.escape('1 a');
        const events = [];
        document.addEventListener('animationend', (e) => { if (e.pseudoElement.startsWith('::view-transition-group(1')) events.push(e.pseudoElement); });
        const t = document.startViewTransition();
        await t.ready;
        const names = new Set(document.getAnimations().map((animation) => animation.effect.pseudoElement).filter((name) => name.includes('1')));
        await t.finished;
        return [[...names].sort(), events];
      JS
    end

    # (…css-view-transitions-1's tree, Chrome's; Firefox goes by the document element)
    it 'has its `inherit` and `em` of the pseudo-element around it' do
      expect(run(<<~JS)).to eq(['rgb(1, 2, 3)', '60px'])
        document.head.insertAdjacentHTML('beforeend', `<style>
          @keyframes k { from, to { color: inherit; font-size: 2em } }
          ::view-transition-group(foo) { color: rgb(1, 2, 3); font-size: 30px }
          ::view-transition-old(foo) { animation: k 1s }</style>`);
        const t = document.startViewTransition();
        await t.ready;
        const { color, fontSize } = styleOf('::view-transition-old(foo)');
        t.skipTransition();
        return [color, fontSize];
      JS
    end

    it 'is in no getAnimations() once the tree is gone' do
      expect(run(<<~JS)).to eq([1, 0, 0])
        const t = document.startViewTransition();
        await t.ready;
        document.getAnimations().forEach((animation) => animation.cancel());
        root.animate({opacity: [0, 1]}, {duration: 900, iterations: Infinity, pseudoElement: '::view-transition-new(foo)'});
        const count = () => root.getAnimations({subtree: true}).length;
        const log = [count()];
        t.skipTransition();
        return [...log, count(), document.getAnimations().length];
      JS
    end

    # (…the engines differ in the order of a tree's own: by target here, as both have it, in the order of their composition)
    it 'has the finished promises of all rejected target by target' do
      expect(run(<<~JS)).to eq(%w[group(root) group(foo) old(root) old(root) new(root) new(root) old(foo) old(foo) new(foo) new(foo)])
        const t = document.startViewTransition(), log = [];
        await t.ready;
        for (const animation of document.getAnimations()) animation.finished.catch(() => log.push(animation.effect.pseudoElement.replace('::view-transition-', '')));
        t.skipTransition();
        await sleep(50);
        return log;
      JS
    end

    # (…timed against an eighth of the names: a scan of them all for each takes some forty times as long)
    it 'costs no more of each name for there being thousands' do
      time = lambda {|count|
        session.execute_script(<<~JS)
          document.body.innerHTML = Array.from({length: #{count}}, (_, i) => `<i style="display: block; view-transition-name: n${i}"></i>`).join('');
        JS
        started = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
        # (…its CPU time is what is held here: a busy machine may take its time)
        Capybara.using_wait_time(30) { run('await document.startViewTransition().finished;') }
        Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - started
      }
      time.(100)

      expect(time.(2000) / time.(250)).to be < 20
    end
  end

  it 'has its named pseudo-elements inherit from one another with none under way' do
    session.execute_script <<~JS
      const style = document.head.appendChild(document.createElement('style'));
      style.textContent = '::view-transition-group(foo) { animation-duration: 3s; color: rgb(1, 2, 3) }';
    JS

    expect(run(<<~JS)).to eq([['3s', 'rgb(1, 2, 3)'], ['3s', 'rgb(1, 2, 3)'], ['0.25s', 'rgb(0, 0, 0)']])
      return ['image-pair(foo)', 'old(foo)', 'new(root)'].map((name) => {
        const style = styleOf(`::view-transition-${name}`);
        return [style.animationDuration, style.color];
      });
    JS
  end

  # Its tree is the old root's, and what the page matches the one's there now.
  describe 'whose document element is replaced' do
    it 'leaves nothing matched as it is over' do
      expect(run(<<~JS)).to eq(['rgb(1, 2, 3)', 'rgb(4, 5, 6)', 'rgb(0, 0, 0)', 'rgb(0, 0, 0)', 0])
        const t = document.startViewTransition({types: ['x']});
        await t.ready;
        const other = document.createElement('html');
        other.innerHTML = `<style>
          :active-view-transition #q { color: rgb(1, 2, 3) }
          :active-view-transition-type(x) #r { color: rgb(4, 5, 6) }</style><p id="q">q</p><p id="r">r</p>`;
        root.replaceWith(other);
        const colors = () => ['#q', '#r'].map((id) => getComputedStyle(document.querySelector(id)).color);
        const log = colors();
        t.skipTransition();
        return [...log, ...colors(), document.getAnimations().length];
      JS
    end

    it 'keeps the types of one begun with none' do
      expect(run(<<~JS)).to eq([true, true, false])
        root.remove();
        const t = document.startViewTransition({types: ['x']});
        document.append(root);
        const matches = (type) => root.matches(`:active-view-transition-type(${type})`);
        const log = [root.matches(':active-view-transition'), matches('x'), matches('y')];
        t.skipTransition();
        return log;
      JS
    end
  end

  describe 'a page in one' do
    it 'is hit nowhere but at its root, and as ever once it is over' do
      expect(run(<<~JS)).to eq(%w[a a html html a])
        const at = () => { const hit = document.elementFromPoint(30, 40); return hit.id || hit.localName; };
        const log = [at()];
        let inside;
        const t = document.startViewTransition(() => { inside = at(); });
        log.push(at());
        await t.ready;
        log.push(inside, at());
        await t.finished;
        return [...log, at()];
      JS
    end

    it 'has what is captured under no point, and the rest where its tree lets it be' do
      session.execute_script("document.documentElement.style.viewTransitionName = 'none'; document.querySelector('#p').style.cssText = 'position: absolute; left: 300px; top: 0; margin: 0'")
      expect(run(<<~JS)).to eq([%w[html body html], %w[html p body html], %w[p body html], %w[a body html]])
        const at = (x, y) => document.elementsFromPoint(x, y).map((hit) => hit.id || hit.localName);
        document.body.style.height = '400px';
        const t = document.startViewTransition();
        await t.ready;
        const log = [at(30, 40), at(301, 12)];
        document.head.insertAdjacentHTML('beforeend', '<style>::view-transition { pointer-events: none }</style>');
        log.push(at(301, 12));
        await t.finished;
        return [...log, at(30, 40)];
      JS
    end

    it 'is found and clicked, once its transition is over' do
      session.execute_script("document.startViewTransition(() => { document.querySelector('#p').textContent = 'new'; })")
      expect(session).to have_text('new')
      session.find('#b').click
      expect(session.evaluate_script('window.clicks')).to eq(1)
      expect(session.evaluate_script('document.activeViewTransition')).to be_nil
    end

    # (…the click a script makes no matter)
    it 'has nothing clicked by the user while it is under way' do
      run(<<~JS)
        document.head.insertAdjacentHTML('beforeend', '<style>::view-transition-group(*) { animation-play-state: paused }</style>');
        await document.startViewTransition().ready;
      JS
      expect { session.find('#b').click(wait: 0) }.to raise_error(Capybara::Simulated::ClickIntercepted)
      session.execute_script('document.activeViewTransition.skipTransition()')
      session.find('#b').click
      expect(session.evaluate_script('window.clicks')).to eq(1)
    end

    it 'has nothing clicked while its callback is waited for' do
      run('document.startViewTransition(() => new Promise((resolve) => { window.go = resolve; })); await frame(); await sleep(50);')
      expect { session.find('#b').click(wait: 0) }.to raise_error(Capybara::Simulated::ClickIntercepted)
      session.execute_script('go(); document.activeViewTransition.skipTransition()')
      session.find('#b').click
      expect(session.evaluate_script('window.clicks')).to eq(1)
    end

    # (…a modal dialog, under which the root is inert: hit while the rendering is suppressed, as both engines have it, and not
    # through the tree that shows it: Chrome's, Firefox hitting the dialog)
    it 'has a modal dialog hit until its tree is there' do
      expect(run(<<~JS)).to eq([%w[x d html], %w[x d html], %w[html], %w[html], %w[x d html]])
        document.body.insertAdjacentHTML('beforeend', '<dialog id="d"><button id="x">x</button></dialog>');
        document.querySelector('#d').showModal();
        const box = document.querySelector('#x').getBoundingClientRect();
        const at = (x, y) => document.elementsFromPoint(x, y).map((hit) => hit.id || hit.localName);
        const over = () => at(box.x + 5, box.y + 5);
        const log = [over()];
        const t = document.startViewTransition(() => { log.push(over()); });
        await t.ready;
        log.push(over(), at(2, 2));
        await t.finished;
        return [...log, over()];
      JS
    end

    it 'keeps its geometry and its text' do
      expect(run(<<~JS)).to eq([99, 99, 1, 'anew'])
        let inside;
        const t = document.startViewTransition(() => {
          a.style.left = '99px';
          document.querySelector('#p').textContent = 'new';
          inside = a.getBoundingClientRect().left;
        });
        await t.ready;
        document.querySelector('#b').click();
        return [inside, a.getBoundingClientRect().left, window.clicks, a.innerText + document.querySelector('#p').innerText];
      JS
    end
  end

  describe 'from a page to the next' do
    # Each page's `pageswap` and `pagereveal`, and what their transitions' promises came to, in `sessionStorage`.
    let(:logged) do
      <<~HTML
        <script>
          var log = (...words) => { sessionStorage.log = (sessionStorage.log || '') + words.join(' ') + ';'; };
          var here = location.pathname.slice(1);
          for (const type of ['pageswap', 'pagereveal']) {
            addEventListener(type, (e) => {
              const t = e.viewTransition;
              log(here, type, t ? `[${[...t.types]}]` : 'none', document.activeViewTransition === t);
              if (t) for (const name of ['updateCallbackDone', 'ready', 'finished']) t[name].then(() => log(here, name), (e) => log(here, name, e.name));
              if (window.also) also(e);
            });
          }
          addEventListener('pagehide', () => log(here, 'pagehide'));
        </script>
      HTML
    end
    let(:rule)    { '@view-transition { navigation: auto }' }
    let(:in_one)  { '' }
    let(:in_two)  { '' }
    let(:css)     { {'/one' => rule, '/two' => rule} }
    let(:session) do
      simulated_session(lambda {|env|
        path = env['PATH_INFO']
        next [302, {'location' => '/two'}, []] if path == '/hop'
        next [302, {'location' => 'http://other.example/back'}, []] if path == '/away'
        next [302, {'location' => 'http://www.example.com/two'}, []] if path == '/back'

        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <style>
            #{css[path]}
            #a { view-transition-name: foo; width: 100px; height: 50px; position: absolute; top: 300px; left: #{path == '/two' ? 200 : 10}px }
          </style>
          #{logged}#{path == '/two' ? in_two : in_one}
          <div id="a">a</div><a href="/two">two</a> <a href="/hop">hop</a> <a href="/away">away</a>
          <form action="/two" method="post"><button>post</button></form>
          <button id="b" onclick="document.title = 'clicked'">b</button>
        HTML
      })
    end
    let(:left)     { ['one pageswap [] true', 'one pagehide', 'one ready InvalidStateError', 'one updateCallbackDone', 'one finished'] }
    let(:revealed) { ['two pagereveal [] true', 'two updateCallbackDone', 'two ready', 'two finished'] }

    # What was logged of the steps given, from page one.
    def log
      session.visit '/one'
      session.execute_script 'sessionStorage.log = ""'
      yield
      session.evaluate_async_script("setTimeout(() => arguments[0](sessionStorage.log), 600)").split(';')
    end

    it 'runs where both have the rule, however a page is left for the next' do
      expect(log { session.click_link 'two' }).to eq(left + revealed)
      expect(log { session.click_button 'post' }).to eq(left + revealed)
      expect(log { session.click_link 'hop' }).to eq(left + revealed)
      expect(log { session.execute_script "location.replace('/two')" }).to eq(left + revealed)
    end

    # (Chrome, Firefox: a frame's `src` is no user's navigation, whoever's its first one was)
    it 'runs in a frame its container takes on' do
      session.visit '/'
      transition = session.evaluate_async_script(<<~JS)
        const frame = document.body.appendChild(document.createElement('iframe')), done = arguments[0];
        frame.onload = () => {
          frame.onload = null;
          const left = frame.contentWindow;
          left.onpageswap = (e) => done(String(e.viewTransition));
          left.requestAnimationFrame(() => left.requestAnimationFrame(() => { frame.src = '/two' }));
        };
        frame.src = '/one';
      JS
      expect(transition).to eq('[object ViewTransition]')
    end

    it 'runs as the history is traversed' do
      steps = log {
        session.click_link 'two'
        session.evaluate_async_script('setTimeout(arguments[0], 600)')
        session.execute_script 'sessionStorage.log = ""'
        session.go_back
      }

      expect(steps).to eq((left + revealed).map {|line| line.start_with?('one') ? line.sub('one', 'two') : line.sub('two', 'one') })
    end

    # (…the user's own `visit` Chrome's; Firefox begins one there, a WebDriver's no user's)
    it 'runs neither for a visit nor for a reload, nor by way of another origin', :every_host_local do
      expect(log { session.visit '/two' }).to eq(['one pageswap none true', 'one pagehide', 'two pagereveal none true'])
      expect(log { session.refresh }).to eq(['one pageswap none true', 'one pagehide', 'one pagereveal none true'])
      expect(log { session.click_link 'away' }).to eq(['one pageswap none true', 'one pagehide', 'two pagereveal none true'])
    end

    it 'shows the new page as the old one\'s, over which nothing is clicked until it is through' do
      log do
        session.click_link 'two'
        session.find('#b').click
      end

      expect(session.title).to eq('clicked')
    end

    context 'with the rule in the old page alone' do
      let(:css) { {'/one' => rule} }

      it('reveals the new one with none') { expect(log { session.click_link 'two' }).to eq(left + ['two pagereveal none true']) }
    end

    context 'with the rule in the new page alone' do
      let(:css) { {'/two' => rule} }

      it 'begins none' do
        expect(log { session.click_link 'two' }).to eq(['one pageswap none true', 'one pagehide', 'two pagereveal none true'])
      end
    end

    context 'with types' do
      let(:css) { {'/one' => "#{rule} @view-transition { navigation: auto; types: a b }", '/two' => '@view-transition { navigation: auto; types: c }'} }

      it 'has each page\'s own, of its last rule' do
        expect(log { session.click_link 'two' }.grep(/pageswap|pagereveal/)).to eq(['one pageswap [a,b] true', 'two pagereveal [c] true'])
      end
    end

    context 'skipped by the old page' do
      let(:in_one) { '<script>var also = (e) => { e.viewTransition.skipTransition(); }</script>' }

      it 'has the new page revealed with none' do
        expect(log { session.click_link 'two' }).to eq([
          'one pageswap [] true', 'one ready AbortError', 'one updateCallbackDone', 'one finished', 'one pagehide', 'two pagereveal none true'
        ])
      end
    end

    # css-view-transitions-2 §12.5.1, "update the rendering" in HTML: the capture after the callbacks.
    context "with an animation frame callback of the old page's `pageswap`" do
      let(:in_one) { '<script>var also = (e) => { if (e.type === "pageswap") requestAnimationFrame(() => { a.style.width = "300px"; }); }</script>' }
      let(:in_two) do
        <<~HTML
          <style>::view-transition-group(foo) { animation-play-state: paused }</style>
          <script>
            var also = async (e) => {
              await e.viewTransition.ready;
              log('from', getComputedStyle(document.documentElement, '::view-transition-group(foo)').width);
              e.viewTransition.skipTransition();
            }
          </script>
        HTML
      end

      it 'captures what it left' do
        expect(log { session.click_link 'two' }).to include('from 300px')
      end
    end

    context 'with a name twice in the old page' do
      let(:in_one) { '<p style="view-transition-name: foo">' }

      # (…its promises told of before the `pagehide` in both engines)
      it 'has the new page revealed with none' do
        expect(log { session.click_link 'two' }).to eq(left + ['two pagereveal none true'])
      end
    end

    context 'animated as it is revealed' do
      let(:in_two) do
        <<~HTML
          <script>
            var also = async (e) => {
              await e.viewTransition.ready;
              const group = document.getAnimations().find((a) => a.effect.pseudoElement === '::view-transition-group(foo)');
              document.title = group.effect.getKeyframes().map((frame) => frame.transform).join(' to ');
            };
          </script>
        HTML
      end

      it 'goes from the old page\'s figures to the new one\'s' do
        log { session.click_link 'two' }

        expect(session.title).to eq('matrix(1, 0, 0, 1, 10, 300) to matrix(1, 0, 0, 1, 200, 300)')
      end
    end
  end

  it 'has no white space in the argument of a named pseudo-element' do
    valid = session.evaluate_script(<<~JS)
      ['*', ' a ', 'a.b', '.a.b', ' .a ', '* .b', 'a .b', '.a .b', 'a. b'].filter((argument) => {
        const selector = `::view-transition-group(${argument})`, supported = CSS.supports(`selector(${selector})`);
        try { document.querySelector(selector); } catch { return supported; }
        return true;
      })
    JS
    expect(valid).to eq(['*', ' a ', 'a.b', '.a.b', ' .a '])
  end

  # (…level 2 has `*` stand for any type)
  it 'has no `*` for a type' do
    expect(session.evaluate_script(<<~JS)).to eq([true, false, 'SyntaxError'])
      (() => {
        const supported = ['a, b', '*'].map((types) => CSS.supports(`selector(:active-view-transition-type(${types}))`));
        try { document.querySelector(':active-view-transition-type(*)'); } catch (e) { return [...supported, e.name]; }
        return supported;
      })()
    JS
  end

  it 'has `@view-transition` in the CSSOM' do
    expect(session.evaluate_script(<<~JS)).to eq([['@view-transition { navigation: auto; types: a b; }', 'auto', %w[a b]], ['@view-transition { }', '', []]])
      (() => {
        const style = document.createElement('style');
        style.textContent = '@view-transition { navigation: auto; types: a b } @view-transition {}';
        document.head.append(style);
        return [...style.sheet.cssRules].map((rule) => [rule.cssText, rule.navigation, rule.types]);
      })()
    JS
  end
end
