require 'capybara/simulated'
require_relative 'support/session_teardown'

# The boxes that keep a scroll offset, the engine's (scroll_boxes.rs): a quirks-mode document's scrolling element is its
# body where the body is not potentially scrollable in either axis — the parent's `clip` taken for `hidden` (CSSOM View)
# — else none; and a body whose overflow went to the viewport keeps no offset of its own.
RSpec.describe 'Scroll boxes' do
  # Chrome 2026-10-10, and Firefox for `overflow: clip` and `display: contents`: null, body, null, body, null, body — a
  # `display: contents` body has no box, so it is no potentially scrollable one.
  {
    'html{overflow:hidden}body{overflow:auto}'               => nil,
    'html{overflow:hidden}body{overflow:auto;display:none}'  => 'body',
    'html{overflow:clip}body{overflow:auto}'                 => nil,
    'body{overflow:auto}'                                    => 'body',
    'html{overflow-x:hidden}body{overflow-y:auto}'           => nil,
    'html{overflow:hidden}body{overflow:auto;display:contents}' => 'body'
  }.each do |css, expected|
    it "takes #{expected || 'none'} for the scrolling element of a quirks-mode document with #{css}" do
      html    = "<html><head><style>#{css}</style></head><body>x</body></html>"
      session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
      session.visit '/'
      got = session.evaluate_script('[document.compatMode, document.scrollingElement && document.scrollingElement.localName]')
      expect(got).to eq(['BackCompat', expected])
    end
  end

  it 'keeps an offset on a scroll container and none on the body whose overflow the viewport took' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{overflow:auto}#s{overflow:auto;height:50px}#v{height:50px}span{overflow:auto}</style>
      <div id=s><div style="height:500px"></div></div><div id=v><div style="height:500px"></div></div><span id=i>x</span>
    HTML
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      [s, v, i, document.body].map((el) => { el.scrollTop = 30; return el.scrollTop; })
    JS
    expect(got).to eq([30, 0, 0, 0])
  end

  # The offset is the box's while it scrolls: 0 to read and nothing written while it does not, the kept one again once it
  # does — but one taken out of the tree starts over (Chrome 159 and Firefox 162, every figure).
  it 'shows no offset while the box is no scroll container, and the kept one again after' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>#s{overflow:auto;width:100px;height:50px}i{display:block;width:300px;height:300px}</style><div id=s><i></i></div>
    HTML
    {
      "overflow = 'visible'"                          => [0, 0, 40],
      "overflow = 'clip'"                             => [0, 0, 40],
      "overflow = 'hidden'"                           => [40, 20, 20],
      "display = 'none'"                              => [0, 0, 40],
      "display = 'inline'"                            => [0, 0, 40],
      "display = 'contents'"                          => [0, 0, 40],
      "display = 'table'"                             => [0, 0, 40],
      "position = 'fixed'"                            => [40, 20, 20],
      "cssText = 'contain: paint; overflow: visible'" => [0, 0, 40]
    }.each do |style, figures|
      session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
      session.visit '/'
      got = session.evaluate_script(<<~JS)
        (() => {
          s.scrollTop = 40;
          s.style.#{style};
          const seen = [s.scrollTop];
          s.scrollTop = 20;
          seen.push(s.scrollTop);
          s.style.cssText = '';
          return [...seen, s.scrollTop];
        })()
      JS
      expect(got).to eq(figures), style
    end
  end

  it 'starts the page over once its root has no box' do
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><div style="height:3000px"></div>']] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const {style} = document.documentElement;
        scrollTo(0, 100);
        style.display = 'none';
        const seen = [scrollY];
        style.display = '';
        return [...seen, scrollY];
      })()
    JS
    expect(got).to eq([0, 0])
  end

  # (…a textarea is one whatever its `overflow`: Chrome and Firefox.)
  it 'keeps the offset of a textarea whose overflow is visible' do
    html = '<!doctype html><meta charset=utf-8><textarea id=t style="width:100px;height:50px"></textarea>'
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        t.value = 'line\\n'.repeat(30);
        t.scrollTop = 40;
        t.style.overflow = 'visible';
        const seen = [t.scrollTop];
        t.scrollTop = 20;
        return [...seen, t.scrollTop];
      })()
    JS
    expect(got).to eq([40, 20])
  end

  it 'moves its content by no offset while it is no scroll container' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>html{overflow:hidden}body{margin:0;height:100px;overflow:auto}</style><div id=d style="height:3000px"></div>
    HTML
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const seen = [], see = () => seen.push([document.body.scrollTop, scrollY, d.getBoundingClientRect().top]);
        document.body.scrollTop = 50;
        see();
        document.documentElement.style.overflow = 'visible';
        see();
        document.documentElement.style.overflow = '';
        see();
        return seen;
      })()
    JS
    expect(got).to eq([[50, 0, -50], [0, 0, 0], [50, 0, -50]])
  end

  # A mouse event's offset is from the padding edge of the box an inline target is laid out in — past an element that
  # generates no box at all, a `display: contents` one or a `<slot>`, as the layout passes it.
  it "measures a mouse event's offset from a box, past the elements that generate none" do
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0}div.c{margin:20px;padding:5px}</style>
      <div class=c><span id=plain>x</span></div>
      <div class=c><div style="display:contents"><span id=contents>x</span></div></div>
      <div class=c id=host><span id=slotted>x</span></div>
      <div class=c><div id=boxless style="display:contents">y</div></div>
      <script>host.attachShadow({mode: 'open'}).innerHTML = '<slot></slot>';</script>
    HTML
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['plain', 'contents', 'slotted'].map((id) => {
        const el = document.getElementById(id), r = el.getBoundingClientRect();
        let seen = null;
        el.addEventListener('click', (e) => { seen = [e.offsetX, e.offsetY]; }, { once: true });
        el.dispatchEvent(new MouseEvent('click', { clientX: r.left + 2, clientY: r.top + 2 }));
        return seen;
      })
    JS
    expect(got.uniq.length).to eq(1)
    # (…and a target with no box is its own origin, the empty rect's: Chrome 2,2 for a point 2,2 into the viewport)
    boxless = session.evaluate_script(<<~JS)
      (() => {
        let seen = null;
        boxless.addEventListener('click', (e) => { seen = [e.offsetX, e.offsetY]; }, { once: true });
        boxless.dispatchEvent(new MouseEvent('click', { clientX: 2, clientY: 2 }));
        return seen;
      })()
    JS
    expect(boxless).to eq([2, 2])
  end

  # A box as wide as what is in it, to a fraction of a pixel, scrolls nowhere: `scrollWidth` rounds up what fits. Chrome and
  # Firefox.
  it 'scrolls nowhere a box its content fits exactly' do
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><div id=s style="overflow:auto;width:302.59375px;height:20.4px"><div style="width:302.59375px;height:20.4px"></div></div>']]
    })
    session.visit '/'
    got = session.evaluate_script('(() => { const s = document.getElementById("s"); s.scrollLeft = s.scrollTop = 5; return [s.scrollLeft, s.scrollTop]; })()')
    expect(got).to eq([0, 0])
  end

  # The rendering update clamps what a layout leaves past its end, whether or not a script asks where it is, and tells of it
  # (Chrome 159 and Firefox 162, each figure; with `overflow-anchor: none` the same).
  describe 'as what a box holds shrinks' do
    let(:session) do
      html = <<~HTML
        <!doctype html><meta charset=utf-8>
        <style>body { margin: 0 } #s { overflow: auto; height: 200px } #s div { height: 50px }</style>
        <div id=s>#{'<div></div>' * 12}</div><textarea id=t rows=2>#{"x\n" * 40}</textarea><div id=tail style="height:3000px"></div>
        <script>
          told = [];
          for (const type of ['scroll', 'scrollend']) for (const target of [document, s, t]) {
            target.addEventListener(type, () => told.push(type + ' ' + (target === document ? scrollY : target.scrollTop)));
          }
        </script>
      HTML
      simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    end

    def told(script)
      session.execute_script("told.length = 0; #{script}")
      session.driver.browser.advance_virtual_clock_ms(100)
      session.evaluate_script('told')
    end

    {
      's.lastElementChild.remove()'             => 350,
      's.lastElementChild.style.height = 0'     => 350,
      "s.style.height = '300px'"                => 300,
      's.lastElementChild.remove(); s.scrollTop' => 350,
      's.replaceChildren()'                     => 0
    }.each do |change, offset|
      it "clamps it and fires its scroll events after `#{change}`" do
        told 's.scrollTop = 400'
        expect(told(change)).to eq(["scroll #{offset}", "scrollend #{offset}"])
        expect(told('')).to eq([])
      end
    end

    it 'clamps the viewport and a textarea' do
      told 'scrollTo(0, 1000)'
      expect(told('tail.remove()')).to eq(['scroll 0', 'scrollend 0'])
      told 't.scrollTop = 200'
      expect(told("t.value = 'x'")).to eq(['scroll 0', 'scrollend 0'])
    end

    it 'starts it over once it has been empty for a frame, or as long as a script looks' do
      told 's.scrollTop = 400'
      told 'rows = [...s.children]; s.replaceChildren()'
      expect(told('s.append(...rows)')).to eq([])
      expect(session.evaluate_script('s.scrollTop')).to eq(0)

      told 's.scrollTop = 400'
      expect(told('s.replaceChildren(); s.offsetTop; s.append(...rows)')).to eq(['scroll 0', 'scrollend 0'])
    end

    it 'leaves it where it is, emptied and filled with nothing looking' do
      told 's.scrollTop = 400'
      expect(told('rows = [...s.children]; s.replaceChildren(); s.append(...rows)')).to eq([])
      expect(session.evaluate_script('s.scrollTop')).to eq(400)
    end
  end

  # CSS Overflow 3 §3.1: "overflow: clip forbids scrolling entirely", beside an axis that scrolls too (Chrome 159; Firefox 162
  # makes that `clip` a `hidden`).
  it 'scrolls no axis that clips beside one that scrolls' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8><style>div{width:100px;height:100px}p{margin:0;width:300px;height:300px}</style>
      <div id=a style="overflow: auto clip"><p></p></div><div id=b style="overflow: clip scroll"><p></p></div><div id=c style="overflow: clip"><p></p></div>
    HTML
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      [a, b, c].map((el) => { el.scrollTo(40, 40); return [getComputedStyle(el).overflow, el.scrollLeft, el.scrollTop]; })
    JS
    expect(got).to eq([['auto clip', 40, 0], ['clip scroll', 0, 40], ['clip', 0, 0]])
  end

  # (Chrome 159 and Firefox 162)
  it 'scrolls the text of a text field, which clips' do
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<!doctype html><input id=i value='#{'abcdefghij ' * 12}'>"]] })
    session.visit '/'
    expect(session.evaluate_script('(() => { i.scrollLeft = 50; return [getComputedStyle(i).overflow, i.scrollLeft]; })()')).to eq(['clip', 50])
  end

  # CSS Tables 3 §3.6.1: a table clips by `hidden`, beside a `clip` too, and ignores what would scroll it (Firefox 162; Chrome
  # 159 shows what is past one of `hidden clip`).
  it 'clips a table whose overflow is hidden and clip' do
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><table id=t style="width:50px;height:50px;border-spacing:0"><td style="padding:0">
      <div style="position:relative;height:20px"><div id=past style="position:absolute;left:100px;width:20px;height:20px"></div></div></table>
    HTML
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['hidden', 'hidden clip', 'clip hidden', 'auto hidden'].map((overflow) => {
        t.style.overflow = overflow;
        const { x, y } = past.getBoundingClientRect();
        return document.elementFromPoint(x + 5, y + 5) === past;
      })
    JS
    expect(got).to eq([false, false, false, true])
  end
end
