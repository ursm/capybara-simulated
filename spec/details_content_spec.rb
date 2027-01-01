# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A `<details>`'s `::details-content` (HTML §15.5.5): the box of what it holds but its summary, which a page styles, sizes and
# animates as any other. The figures are Chrome 159's and Firefox 162's, which agree on each.
RSpec.describe '::details-content' do
  helpers = <<~JS
    const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    const box = (of) => {
      const [r, around] = [of, document.querySelector('details')].map((e) => e.getBoundingClientRect());
      return r.width === 0 ? 'none' : [r.x, r.y - around.y, r.width, r.height].map((n) => Math.round(n)).join(' ');
    };
    const content = () => getComputedStyle(document.querySelector('details'), '::details-content');
  JS

  define_method(:visited) do |body, css = ''|
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body { margin: 0; font: 10px/20px Ahem } summary { display: block } #{css}</style>
      <body>#{body}<script>#{helpers}</script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session
  end

  # What the async `script` returns.
  def run(session, script)
    session.evaluate_async_script("const done = arguments[0]; (async () => { #{script} })().then(done, (e) => done(String(e)));")
  end

  # What the box is declared, and where the `<div>` in it is, `x y width height` from the `<details>`, with its height.
  {
    'background: lime; padding: 5px; border: 1px solid'      => ['6 26 1012 20', 52],
    'transform: translateX(30px); width: 100px; margin: 7px' => ['37 27 100 20', 47],
    'height: 10px; overflow: clip'                           => ['0 20 1024 20', 30],
    'display: none'                                          => ['none', 20],
    'position: absolute; top: 3px; left: 200px; width: 50px' => ['200 3 50 20', 20],
    'display: contents; padding: 5px'                        => ['0 20 1024 20', 40]
  }.each do |declared, (inside, height)|
    it "is laid out with `#{declared}`" do
      s = visited('<details open><summary>s</summary><div>xx</div></details>', "details::details-content { #{declared} }")
      expect(s.evaluate_script('box(document.querySelector("div"))')).to eq(inside)
      expect(s.evaluate_script('document.querySelector("details").offsetHeight')).to eq(height)
    end
  end

  it 'is in the states of what is in it' do
    s = visited('<details open><summary>s</summary><div>xx</div></details>', '::details-content:hover { color: red }')
    expect(s.evaluate_script('content().color')).to eq('rgb(0, 0, 0)')
    s.find('div').hover
    expect(s.evaluate_script('content().color')).to eq('rgb(255, 0, 0)')
  end

  it 'hands its content what inherits, and takes a pseudo-element of its own' do
    css = '::details-content { color: red; font-size: 20px } ::details-content::before { content: "x"; display: block }'
    s = visited('<details open><summary>s</summary><div>xx</div></details>', css)
    expect(s.evaluate_script(<<~JS)).to eq(['rgb(255, 0, 0)', '20px', '0 40 1024 20', 'rgb(255, 0, 0)', 'BODY'])
      (() => {
        const div = document.querySelector('div'), style = getComputedStyle(div);
        return [style.color, style.fontSize, box(div), content().color, div.offsetParent.tagName];
      })()
    JS
  end

  it 'shows the content of a closed one its `content-visibility` does not hide' do
    s = visited('<details><summary>s</summary><div>xx</div></details>', '::details-content { content-visibility: visible !important }')
    expect(s.evaluate_script('[document.querySelector("details").offsetHeight, document.querySelector("div").checkVisibility()]')).to eq([40, true])
  end

  # (…of the page's tree no element at all: the pointer is on the `<details>`, and no path or list has the box)
  it 'is no node of the page' do
    s = visited('<details open id=d><summary>s</summary><i id=i>x</i></details>', '::details-content { padding: 9px }')
    expect(s.evaluate_script(<<~JS)).to eq(['d', 'I DETAILS BODY HTML #document', 'd', nil, 2])
      (() => {
        let path;
        i.addEventListener('ping', (e) => { path = e.composedPath().slice(0, -1).map((n) => n.nodeName).join(' '); });
        i.dispatchEvent(new Event('ping'));
        return [document.elementFromPoint(500, 25).id, path, i.parentNode.id, i.assignedSlot, d.childNodes.length];
      })()
    JS
  end

  # The box has the children the element has, whatever moves in and out, the first summary before it.
  it 'follows the children of its element' do
    s = visited('<details open><summary id=s>s</summary><div id=a>aa</div><div id=b>b</div></details>', '::details-content { padding: 5px }')
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.querySelector('details'), log = [];
        const [first, a, b] = d.children;
        const note = () => log.push([...d.children].map((c) => c.id + ' ' + box(c)).join(', ') + ' | ' + d.offsetHeight);
        note();
        const other = Object.assign(document.createElement('summary'), {id: 'n', textContent: 'n'});
        d.prepend(other); note();
        other.remove(); note();
        first.remove(); note();
        d.append(first); note();
        d.insertBefore(b, a); note();
        d.replaceChildren(); note();
        d.append(first, a); note();
        d.open = false; note();
        d.replaceWith(d.cloneNode(true));
        log.push(content().paddingLeft + ' ' + box(document.querySelector('div')));
        return log;
      })()
    JS
    expect(got).to eq(
      [
        's 0 0 1024 20, a 5 25 1014 20, b 5 45 1014 20 | 70',
        'n 0 0 1024 20, s 5 25 1014 20, a 5 45 1014 20, b 5 65 1014 20 | 90',
        's 0 0 1024 20, a 5 25 1014 20, b 5 45 1014 20 | 70',
        'a 5 25 1014 20, b 5 45 1014 20 | 70',
        'a 5 25 1014 20, b 5 45 1014 20, s 0 0 1024 20 | 70',
        'b 5 25 1014 20, a 5 45 1014 20, s 0 0 1024 20 | 70',
        ' | 30',
        's 0 0 1024 20, a 5 25 1014 20 | 50',
        's 0 0 1024 20, a 5 25 1014 20 | 30',
        '5px 5 25 1014 20'
      ]
    )
  end

  # (Chrome's; Firefox leaves the first of several alike as it was)
  it 'is styled by what its element `:has()`, of several alike' do
    details = '<details open><summary>s</summary><div>x</div></details>'
    s = visited(details * 3, '::details-content { height: 10px } details:has(b)::details-content { height: 40px }')
    expect(s.evaluate_script(<<~JS)).to eq([[30, 30, 30], [60, 30, 30], [60, 60, 30], [30, 60, 30]])
      (() => {
        const all = [...document.querySelectorAll('details')], log = [];
        const note = () => log.push(all.map((d) => d.offsetHeight));
        note();
        all[0].lastChild.append(document.createElement('b')); note();
        all[1].lastChild.innerHTML = '<i><b></b></i>'; note();
        all[0].querySelector('b').remove(); note();
        return log;
      })()
    JS
  end

  it 'opens and closes by a transition, its content shown until it is closed' do
    css = <<~CSS
      ::details-content { block-size: 0; overflow: clip; transition: block-size .4s linear, content-visibility .4s allow-discrete }
      [open]::details-content { block-size: 40px }
    CSS
    s = visited('<details><summary>s</summary><div>xx</div></details>', css)
    expect(run(s, <<~JS)).to eq([[20, false], [true, true], [60, true], [true, true], [20, false]])
      const d = document.querySelector('details'), log = [];
      const note = () => log.push([d.offsetHeight, document.querySelector('div').checkVisibility()]);
      const midway = () => log.push([d.offsetHeight > 22 && d.offsetHeight < 58, document.querySelector('div').checkVisibility()]);
      note();
      d.open = true;
      await wait(250); midway();
      await wait(300); note();
      d.open = false;
      await wait(250); midway();
      await wait(300); note();
      return log;
    JS
  end

  # A CSS animation or transition of it is the browser's own business: the page has no event of one, and finds none among its
  # animations (Chrome and Firefox; css-animations-2 and css-transitions-2 would have both).
  it 'tells the page nothing of its transitions and animations' do
    css = <<~CSS
      @keyframes fade { from { opacity: .2 } }
      ::details-content { transition: height .1s; height: 0 }
      [open]::details-content { height: 40px; animation: fade .1s }
      [open] div { animation: fade .1s }
    CSS
    s = visited('<details><summary>s</summary><div>xx</div></details>', css)
    expect(run(s, <<~JS)).to eq([['DIV'], [], ['animationstart DIV', 'animationend DIV'], true])
      const d = document.querySelector('details'), log = [];
      for (const type of ['transitionrun', 'transitionstart', 'transitionend', 'animationstart', 'animationend']) {
        document.addEventListener(type, (e) => log.push(type + ' ' + e.target.tagName));
      }
      content().height;
      d.open = true;
      await wait(40);
      const fades = Number(content().opacity) < 1;
      const running = document.getAnimations().map((a) => a.effect.target.tagName);
      const own = d.getAnimations().map((a) => a.effect.pseudoElement);
      await wait(200);
      return [running, own, log, fades];
    JS
  end

  # `content-visibility` is hidden only where its animation is all the way there (CSS Contain 3).
  it "shows an element's content until a transition of `content-visibility` has ended" do
    css = '#a { transition: content-visibility .4s allow-discrete } .h { content-visibility: hidden }'
    s = visited('<div id=a><p>x</p></div>', css)
    expect(run(s, <<~JS)).to eq([true, true, false, true])
      const shown = () => document.querySelector('p').checkVisibility(), log = [];
      shown();
      a.className = 'h';
      log.push(shown());
      await wait(300); log.push(shown());
      await wait(200); log.push(shown());
      a.className = '';
      shown();
      await wait(50); log.push(shown());
      return log;
    JS
  end

  # (…an `attr()` of a pseudo-element of it reads the `<details>`: Firefox and csswg-drafts#12721, Chrome not yet)
  # The line of the summary it has not, before what it holds, as in Chrome and Firefox: `height` that of the `<div>` round it.
  {
    '<details style="display: inline">x</details>'                                                        => 20,
    'aa<details open style="display: inline">x</details>bb'                                               => 80,
    'aa<details style="display: inline"><p>x</p></details>bb'                                             => 60,
    '<details open style="columns: 2; width: 240px"></details>'                                           => 20,
    '<details open class="around" style="columns: 2; width: 240px">x</details>'                           => 40,
    '<section contenteditable style="columns: 2"></section><section contenteditable>x</section>'          => 40
  }.each do |body, height|
    it "leaves #{body} #{height}px high" do
      css = '.around::before, .around::after { content: "b" }'
      expect(visited("<div>#{body}</div>", css).evaluate_script('document.querySelector("div").offsetHeight')).to eq(height)
    end
  end

  it 'paints nothing of what it hides, its own text neither' do
    s = visited('<details style="display: grid"><summary>s</summary>███</details>', '::details-content { min-height: 20px } summary { color: #fff }')
    image = Dir.mktmpdir {|dir| Raster.read(s.save_screenshot(File.join(dir, 'page.png'))) }
    expect(image[5, 30]).to eq([255] * 4)
  end

  # (…which is one of a flex or grid container, whatever it is declared: CSS Display 3 §2.7 blockifies it, and Chrome says so;
  # Firefox lays it out as one and tells what it is declared)
  it 'is an item of a `<details>` that is a flex or grid container' do
    session = visited(%(<details open><summary>s</summary><p style="margin: 0">qq</p></details><button>b</button>))
    items   = session.evaluate_script(<<~JS)
      ((sheet) => {
        document.head.append(sheet);
        const displays = ['inline', 'inline-block', 'table-cell', 'table-row', 'table-caption', 'table-column', 'ruby', 'ruby-text', 'contents'];
        const laid = (container, display) => {
          sheet.textContent = `details { display: ${container} } ::details-content { display: ${display} }`;
          return [display, box(document.querySelector('p')), content().display, document.querySelector('button').offsetHeight > 0].join(' ');
        };
        return Object.fromEntries(['flex', 'grid', '-webkit-box', 'block'].map((of) => [of, displays.map((display) => laid(of, display))]));
      })(document.createElement('style'))
    JS
    computed = {'ruby' => 'block ruby', 'contents' => 'contents'}
    of       = ->(at) { ->(display) { "#{display} #{at} #{computed.fetch(display, 'block')} true" } }
    displays = %w[inline inline-block table-cell table-row table-caption table-column ruby ruby-text contents]
    expect(items['flex']).to eq(displays.map(&of['4 0 10 20']))
    # (…a ruby's line is a base, as wide as its content: Chrome and Firefox)
    expect(items['grid']).to eq(displays.map {|display| of[display == 'ruby' ? '0 20 10 20' : '0 20 1024 20'][display] })
    # (…a legacy box's inline-level children are in an anonymous item, blockified by neither engine; and a table's column is
    # no box. A ruby's annotation in none is over an empty base: Firefox and css-ruby, Chrome laying it out as inline)
    boxed = displays.map {|display| "#{display} #{{'table-column' => 'none', 'ruby-text' => '4 -5 10 20'}.fetch(display, '4 0 10 20')} #{display} true" }
    expect(items['-webkit-box']).to eq(boxed)
    expect(items['block']).to all(end_with('true'))
  end

  it 'is an item through a `<details>` with no box, and no more once its container is none' do
    session = visited('<div><details open><summary>s</summary><p style="margin: 0">qq</p></details></div>', 'details { display: contents } ::details-content { display: table-cell }')
    turns   = %w[flex block grid].map {|display|
      session.evaluate_script(<<~JS)
        (document.querySelector('div').style.display = '#{display}',
          [content().display, Math.round(document.querySelector('p').getBoundingClientRect().x), document.querySelector('p').getBoundingClientRect().y])
      JS
    }
    expect(turns).to eq([['block', 4, 0], ['table-cell', 0, 20], ['block', 0, 20]])
  end

  it 'follows the line of the summary its `<details>` has not, of one with no box too' do
    tops = {'block' => 'block', 'contents' => 'grid', 'inline' => 'block', 'flow-root' => 'inline'}.map {|details, display|
      session = visited('<details open><p style="margin: 0">qq</p></details>', "details { display: #{details} } ::details-content { display: #{display} }")
      session.evaluate_script('document.querySelector("p").getBoundingClientRect().y')
    }
    expect(tops).to eq([20, 20, 20, 20])
  end

  # (…as all a ruby holds is inlinified, its summary too)
  it 'is on the line of the summary of a `<details>` that is a ruby' do
    details = {
      'closed'           => '<details style="display: ruby"><summary>s</summary>t</details>',
      'block'            => '<details style="display: block ruby"><summary>s</summary>t</details>',
      'of a summary'     => '<details open style="display: ruby"><summary>s</summary></details>',
      'open'             => '<details open style="display: ruby"><summary>s</summary>t</details>',
      'of none, closed'  => '<details style="display: ruby">t</details>',
      'of none'          => '<details open style="display: ruby">t</details>',
      'of a boxless one' => '<details open style="display: ruby"><summary style="display: contents">s</summary>t</details>'
    }
    heights = details.transform_values {|html|
      ['flex', 'grid', 'flow-root', 'block; float: left', 'block; position: absolute'].map {|display|
        session = visited(%(<main style="display: #{display}">#{html}</main>), 'summary { display: list-item; list-style: none inside }')
        session.evaluate_script('document.querySelector("main").offsetHeight')
      }
    }
    expect(heights).to eq(details.transform_values { [20] * 5 })
  end

  # Chrome 159's figure; Firefox 162's marker is 4px wider.
  it 'is as wide as the summary a browser makes, where it has none of its own' do
    css = 'body { font: 16px serif } details { float: left; clear: left }'
    s = visited('<details></details><details open>a</details><details style="display: inline-block"></details>', css)
    expect(s.evaluate_script('Array.from(document.querySelectorAll("details"), (d) => d.offsetWidth)')).to eq([62, 62, 62])
    # (…the spacing of its label's letters alone, the case they are put in, unkerned, and the indent of its line)
    styled = ['text-transform: uppercase', 'text-indent: 20px', 'word-spacing: 20px', 'letter-spacing: 3px'].map {|style| %(<details style="#{style}"></details>) }
    expect(visited(styled.join, css).evaluate_script('Array.from(document.querySelectorAll("details"), (d) => d.offsetWidth)')).to eq([83, 82, 62, 83])
  end

  it 'is painted, its opacity over all it holds, with its own `::after`' do
    css = <<~CSS
      ::details-content { background: #0f0; opacity: .5; height: 60px }
      ::details-content::after { color: #00f; content: attr(data-a) }
      div { background: #f00; height: 20px }
    CSS
    s = visited('<details open data-a="███"><summary>s</summary><div></div></details>', css)
    image = Dir.mktmpdir {|dir| Raster.read(s.save_screenshot(File.join(dir, 'page.png'))) }
    near  = ->(*rgb) { rgb.map {|c| be_within(1).of(c) } + [255] }
    expect([image[500, 30], image[500, 50], image[5, 50], image[500, 90]]).to match(
      [near.(255, 127, 127), near.(127, 255, 127), near.(127, 127, 255), near.(255, 255, 255)]
    )
  end
end
