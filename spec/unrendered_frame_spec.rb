require 'capybara/simulated'
require_relative 'support/session_teardown'

# A frame that is not rendered — `display: none`, or in what is — has a document that is not laid out: no box in it, nothing
# drawn or hit, no CSS animation running, while its styles compute and its scripts run. Chrome 159's figures, and
# Firefox 162's but for two: `getComputedStyle` there answers nothing at all, and a frame hidden again has a window of no
# size, where Chrome's keeps the size it had (the text says neither: CSSOM View has a viewport's size, and no more).
RSpec.describe 'a frame not rendered' do
  let(:child) {
    <<~HTML
      <!DOCTYPE html><style>
        @media (min-width: 1px) { b { color: rgb(1, 2, 3) } }
        @keyframes k { from { width: 10px } to { width: 20px } }
        #moves { animation: k 100s }
      </style><body style="margin: 0">
      <div id="d" style="width: 50px; height: 20px; overflow: auto"><p style="height: 90px">hi</p></div><b id="b">text</b><div id="moves"></div>
      <svg id="s" width="50" height="20"><rect id="r" width="10" height="5"/></svg><iframe id="deep" srcdoc="<div id=e style=width:30px>deep</div>"></iframe>
      <div style="height: 3000px"></div>
    HTML
  }
  let(:session) {
    simulated_session(->(env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [env['PATH_INFO'] == '/child' ? child : <<~HTML]] })
      <!DOCTYPE html><style>.off { display: none }</style><body style="margin: 0"><div id="around"><iframe id="f" src="/child" #{hidden}></iframe></div>
      <script>
        const f = document.getElementById('f'), D = () => f.contentDocument, W = () => f.contentWindow, q = (id) => D().getElementById(id);
        const facts = () => {
          const d = q('d'), r = d.getBoundingClientRect(), e = q('deep').contentDocument.getElementById('e');
          return {
            box: [r.width, r.height, d.getClientRects().length, d.offsetWidth, d.clientWidth, d.scrollHeight, d.offsetParent?.tagName ?? null],
            root: [D().documentElement.offsetWidth, D().body.offsetHeight],
            hit: D().elementFromPoint(5, 5)?.tagName ?? null, visible: [d.checkVisibility(), q('b').checkVisibility(), e.checkVisibility()],
            svg: q('r').getBBox().width, deep: e.offsetWidth, text: d.innerText, moving: q('moves').getAnimations().length,
            style: [W().getComputedStyle(d).width, W().getComputedStyle(d).display]
          };
        };
      </script>
    HTML
  }
  let(:hidden) { '' }
  let(:laid_out) {
    {
      'box' => [50, 20, 1, 50, 50, 122, 'BODY'], 'hit' => 'DIV', 'visible' => [true] * 3, 'svg' => 10, 'deep' => 30, 'text' => 'hi', 'moving' => 1, 'style' => %w[50px block]
    }
  }
  let(:unrendered) {
    {
      'box' => [0, 0, 0, 0, 0, 0, nil], 'root' => [0, 0], 'hit' => nil, 'visible' => [false] * 3, 'svg' => 0, 'deep' => 0, 'text' => 'hi', 'moving' => 0, 'style' => %w[50px block]
    }
  }

  before do
    session.visit '/'
  end

  context 'from the start' do
    let(:hidden) { 'class="off"' }

    it 'lays nothing out, its window of no size, and all of it once it is shown' do
      expect(session.evaluate_script('facts()')).to eq(unrendered)
      expect(session.evaluate_script("[W().innerWidth, W().innerHeight, W().matchMedia('(min-width: 1px)').matches, W().getComputedStyle(q('b')).color, D().documentElement.clientWidth]")).to eq([0, 0, false, 'rgb(0, 0, 0)', 0])
      session.execute_script("f.className = ''")
      expect(session.evaluate_script('facts()')).to include(laid_out)
      expect(session.evaluate_script("[W().innerWidth, W().matchMedia('(min-width: 1px)').matches, W().getComputedStyle(q('b')).color]")).to eq([300, true, 'rgb(1, 2, 3)'])
    end
  end

  it 'is laid out no more once hidden, by its own style or that of what it is in, and again as it is shown' do
    expect(session.evaluate_script('facts()')).to include(laid_out)
    [["f.className = 'off'", "f.className = ''"], ["around.className = 'off'", "around.className = ''"], ["f.style.display = 'contents'", "f.style.display = ''"]].each do |hide, show|
      session.execute_script(hide)
      expect(session.evaluate_script('facts()')).to eq(unrendered)
      session.execute_script(show)
      expect(session.evaluate_script('facts()')).to include(laid_out)
    end
  end

  it 'keeps its scroll offsets for the next time it is shown' do
    expect(session.evaluate_script(<<~JS)).to eq([[30, 10], [0, 0], [30, 10]])
      (() => {
        const offsets = () => [q('d').scrollTop, W().scrollY];
        q('d').scrollTop = 30;
        W().scrollTo(0, 10);
        const out = [offsets()];
        f.className = 'off';
        out.push(offsets());
        f.className = '';
        return [...out, offsets()];
      })()
    JS
  end

  it 'cancels the animations of its styles, not those of its scripts, and begins them again' do
    expect(session.evaluate_script(<<~JS)).to eq([%w[running running], %w[idle running], [false, 1]])
      (() => {
        const [css] = q('moves').getAnimations(), own = q('b').animate({opacity: [0, 1]}, 100000), states = () => [css.playState, own.playState];
        const out = [states()];
        f.className = 'off';
        q('moves').getAnimations();
        out.push(states());
        f.className = '';
        const again = q('moves').getAnimations();
        return [...out, [again[0] === css, again.length]];
      })()
    JS
  end

  it 'tells the observers of it' do
    session.execute_script(<<~JS)
      window.seen = [], window.sizes = [], window.resized = 0;
      new (W().IntersectionObserver)((entries) => seen.push(...entries.map((e) => e.isIntersecting))).observe(q('d'));
      new (W().ResizeObserver)((entries) => sizes.push(...entries.map((e) => e.contentRect.width))).observe(q('d'));
      W().addEventListener('resize', () => resized++);
    JS
    wait = -> { session.evaluate_async_script('setTimeout(arguments[0], 80)') }
    wait.call
    session.execute_script("f.className = 'off'")
    wait.call
    session.execute_script("f.className = ''")
    wait.call
    expect(session.evaluate_script('[seen, sizes, resized]')).to eq([[true, false, true], [50, 0, 50], 0])
  end

  # (…Selenium's answers in Chrome and Firefox alike, of a frame hidden before it was ever shown, or of no size)
  ['display: none', 'width: 0; height: 0'].each do |style|
    it "shows a driver nothing in one of `#{style}` from the start" do
      session.execute_script("around.innerHTML = `<iframe id='f' src='/child' style='#{style}'></iframe>`")
      session.within_frame(session.find('#f', visible: :all)) do
        expect(session.all(:css, 'p, b, div, svg, rect', visible: :all).map(&:visible?)).to all(be(false))
        expect([session.find('p', visible: :all).text, session.has_css?('p')]).to eq(['', false])
      end
    end
  end

  # (…Selenium's answers in Chrome, whose atoms know no hidden frame; Firefox's find nothing displayed)
  it 'leaves a driver switched to it what it read there' do
    session.within_frame('f') do
      expect(session.find(:css, '#b').text).to eq('text')
      session.execute_script("parent.document.getElementById('around').className = 'off'")
      expect([session.find(:css, '#b').visible?, session.find(:css, '#b').text]).to eq([true, 'text'])
    end
  end

  it 'starts its CSS animations again, whatever was read of it while it was hidden' do
    reads = {
      'offsetWidth' => 'D().body.offsetWidth', 'rect' => "q('d').getBoundingClientRect()", 'visible' => "q('d').checkVisibility()", 'innerText' => "q('d').innerText", 'none' => '0'
    }
    again = reads.transform_values {|read|
      session.evaluate_script(<<~JS)
        (() => {
          const around = document.getElementById('around'), first = q('moves').getAnimations()[0];
          around.className = 'off';
          #{read};
          around.className = '';
          return q('moves').getAnimations()[0] !== first;
        })()
      JS
    }
    expect(again).to eq('offsetWidth' => true, 'rect' => true, 'visible' => true, 'innerText' => true, 'none' => false)
  end
end
