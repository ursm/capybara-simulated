# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# CONTAINER QUERIES (CSS Conditional 5 §4-§6): a `@container` rule holds by the size the layout gives the nearest ancestor
# that is a container of the axes it asks. Every figure is Chrome's and, but where one says so, Firefox's.
RSpec.describe 'container queries' do
  def visit(css, body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0 } #{css}</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  def color(session, id) = session.evaluate_script("getComputedStyle(document.getElementById('#{id}')).color")

  green = 'rgb(0, 128, 0)'
  black = 'rgb(0, 0, 0)'

  it 'holds a rule by the size of the content box of the container' do
    conditions = {
      '(width: 200px)'                            => true,
      '(width >= 200px)'                          => true,
      '(width > 200px)'                           => false,
      '(100px < width <= 200px)'                  => true,
      '(min-width: 201px)'                        => false,
      '(max-width: 200px)'                        => true,
      '(height: 100px)'                           => true,
      '(inline-size = 200px) and (block-size)'    => true,
      '(orientation: landscape)'                  => true,
      '(aspect-ratio: 2 / 1)'                     => true,
      'not (width > 500px)'                       => true,
      '(width > 500px) or (height < 500px)'       => true,
      'style(--theme: dark)'                      => true,
      'style(--theme: light)'                     => false,
      'style(--theme: dark) and (width > 100px)'  => true
    }
    css     = conditions.keys.each_with_index.map {|c, i| "@container #{c} { #c#{i} { color: green } }" }.join
    body    = conditions.keys.each_index.map {|i| "<p id=c#{i}></p>" }.join
    session = visit(
      "#box { container-type: size; --theme: dark; width: 200px; height: 100px; padding: 10px; border: 5px solid } #{css}",
      "<div id=box>#{body}</div>"
    )

    expect(conditions.keys.each_with_index.to_h {|c, i| [c, color(session, "c#{i}") == green] }).to eq(conditions)
  end

  it 'asks the nearest container of the name and of the axes' do
    session = visit(<<~CSS, <<~HTML)
      .outer { container: page / size; width: 400px; height: 300px }
      .inner { container: card / inline-size; width: 200px }
      @container page (width = 400px) { #named { color: green } }
      @container (width = 200px) { #nearest { color: green } }
      @container (height = 300px) { #height { color: green } }
      @container card (height > 0px) { #unanswered { color: green } }
      @container (width > 0px) { #orphan { color: green } }
    CSS
      <div class=outer><div class=inner><p id=named></p><p id=nearest></p><p id=height></p><p id=unanswered></p></div></div><p id=orphan></p>
    HTML

    expect(%w[named nearest height unanswered orphan].map {|id| color(session, id) }).to eq([green, green, green, black, black])
  end

  it 'is right at once after whatever moves the container' do
    session = visit(<<~CSS, '<div id=wrap style="width:100px"><div id=box><p id=t>text</p><p id=u>more</p></div></div>')
      #box { container-type: inline-size }
      #t { height: 20px }
      .wide { width: 500px !important }
      .not { container-type: normal !important }
      @container (width >= 300px) { #t { color: green; height: 50px } #u { display: none } }
    CSS
    expect(session).to have_css('#u', visible: true)

    read = <<~JS
      (change => {
        change(document.getElementById('wrap'), document.getElementById('box'));
        const t = document.getElementById('t');
        return [getComputedStyle(t).color, t.offsetHeight, document.getElementById('u').offsetParent !== null];
      })
    JS
    {
      'wrap => { wrap.style.width = "300px" }'            => [green, 50, false],
      'wrap => { wrap.style.width = "299px" }'            => [black, 20, true],
      'wrap => { wrap.className = "wide" }'               => [green, 50, false],
      '(wrap, box) => { box.className = "not" }'          => [black, 20, true],
      '(wrap, box) => { box.className = "" }'             => [green, 50, false],
      # (…Firefox leaves the rule on where only the padding moves the content box)
      '(wrap, box) => { box.style.padding = "0 101px" }'  => [black, 20, true],
      '(wrap, box) => { wrap.before(box) }'               => [green, 50, false]
    }.each do |change, figures|
      expect([change, session.evaluate_script("#{read}(#{change})")]).to eq([change, figures])
    end

    expect(session).to have_no_css('#u', visible: true)
    expect(session).to have_css('#t', style: {'color' => /0, 128, 0/})
  end

  it 'has no container for a condition with a feature that is unknown' do
    session = visit(<<~CSS, '<div id="box"><p id="a">a</p><p id="b">b</p><p id="c">c</p></div>')
      #box { container-type: size; width: 200px; height: 100px }
      @container (width > 0) { #a { color: green } }
      @container (width > 0) or (unknown: 1px) { #b { color: green } }
      @container not (unknown: 1px) { #c { color: green } }
    CSS
    # ("If the <container-query> contains unknown or unsupported container features, no query container will be selected for that
    # <container-condition>": css-conditional-5 §6.1)
    expect(%w[a b c].map {|id| color(session, id) }).to eq([green, black, black])
  end

  # An operand of a style range is any `<declaration-value>` (§6.2): one that compares with nothing is no unknown feature (Chrome and
  # Firefox), where an unknown term in a `style()` is one (Chrome).
  it 'knows a style range of a value that is no number, and no unknown term of a style query' do
    session = visit(<<~CSS, '<div id="box"><p id="a">a</p><p id="b">b</p><p id="c">c</p><p id="d">d</p></div>')
      #box { container-type: size; width: 200px; height: 100px; --a: one; --n: 5px }
      @container (width > 0) or style(--a = one two) { #a { color: green } }
      @container style(--a = one) { #b { color: green } }
      @container (width > 0) or style(not (unknown: 1)) { #c { color: green } }
      @container style(1px < --n <= 5px) { #d { color: green } }
      @container style(1px < foo(2) < --n) { #d { color: red } }
    CSS
    expect(%w[a b c d].map {|id| color(session, id) }).to eq([green, black, black, green])
    expect(session.evaluate_script('document.styleSheets[0].cssRules[document.styleSheets[0].cssRules.length - 1].conditionText')).to eq('style(1px < foo(2) < --n)')
  end

  # The white space a `var()`'s fallback ends in is no part of an unregistered value (Chrome; Firefox has the two differ).
  it 'compares the values of a custom property without the white space they end in' do
    session = visit("#box { --a: one; --b: var(--none, one ) }\n@container style(--b: one) { #a { color: green } } @container style(--a: var(--b)) { #b { color: green } }", '<div id="box"><p id="a">a</p><p id="b">b</p></div>')
    expect(%w[a b].map {|id| color(session, id) }).to eq([green, green])
  end

  # A container broken over columns is as wide as a piece of it, not as all of them side by side (Chrome and Firefox); one of
  # `container-type: size` is not broken.
  it 'holds a rule by the width of a piece of a container broken over columns' do
    session = visit(<<~CSS, '<div id="cols"><div style="height: 50px"></div><div id="box"><p id="a"></p></div></div>')
      #cols { columns: 2; column-gap: 0; column-fill: auto; width: 200px; height: 100px }
      #box { container-type: inline-size; height: 120px }
      p { margin: 0 }
      @container (width = 100px) { #a { color: green } }
    CSS
    expect(color(session, 'a')).to eq(green)
  end

  # A container length is no initial value of a registered property, not being "computationally independent" (css-properties-values-api
  # §2.1; Chrome, where Firefox takes one of `registerProperty()`).
  it 'refuses a container length as the initial value of a registered property' do
    session = visit("@property --x { syntax: '<length>'; inherits: false; initial-value: 1cqw } #a { --y: 1px }", '<p id="a">a</p>')
    expect(session.evaluate_script("getComputedStyle(a).getPropertyValue('--x')")).to eq('')
    expect(session.evaluate_script(<<~JS)).to eq('SyntaxError')
      (() => { try { CSS.registerProperty({name: '--z', syntax: '<length>', inherits: false, initialValue: 'calc(1px + 1cqi)'}) } catch (e) { return e.name } })()
    JS
  end

  it 'follows the window, and a rule a script adds' do
    session = visit('#box { container-type: inline-size }', '<div id=box><p id=t>text</p></div>')
    session.current_window.resize_to 800, 600
    expect(color(session, 't')).to eq(black)

    session.execute_script("document.styleSheets[0].insertRule('@container (width < 600px) { #t { color: green } }', 0)")
    expect(color(session, 't')).to eq(black)

    session.current_window.resize_to 500, 600
    expect(color(session, 't')).to eq(green)
  end

  it 'settles a container whose size another container query decides' do
    session = visit(<<~CSS, '<div id=a><div id=b><div id=c><p id=t>text</p></div></div></div>')
      #a, #b, #c { container-type: inline-size }
      #a { width: 400px }
      @container (width = 400px) { #b { width: 300px } }
      @container (width = 300px) { #c { width: 200px } }
      @container (width = 200px) { #t { color: green } }
    CSS
    expect(color(session, 't')).to eq(green)
    expect(session.evaluate_script("(a.style.width = '390px', [b.offsetWidth, c.offsetWidth, getComputedStyle(t).color])")).to eq([390, 390, black])
  end

  # (…the first layout included: the styles it settles are one style change event. Firefox starts a transition there.)
  it 'starts no transition from a style before the first layout, and one from a change of the container' do
    session = visit(<<~CSS, '<div id=box><p id=t>text</p></div>')
      #box { container-type: inline-size; width: 400px }
      #t { opacity: 0; transition: opacity 100s }
      @container (width >= 300px) { #t { opacity: 1 } }
    CSS
    expect(session.evaluate_script('[getComputedStyle(t).opacity, t.getAnimations().length]')).to eq(['1', 0])
    expect(session.evaluate_script("(box.style.width = '200px', [getComputedStyle(t).opacity, t.getAnimations().length])")).to eq(['1', 1])
  end

  # (…a lazy one as a `::before`; and one of an element a style hides, or an ancestor of it, only until the layout is settled
  # keeps what it runs)
  it 'starts a pseudo-element\'s transitions and animations from the settled styles' do
    session = visit(<<~CSS, '<div id=box><ul><li id=l>a</ul><p id=p>b</p><p id=q>c</p><p id=r>d</p><ol><li id=m>e</ol></div>')
      #box { container-type: inline-size; width: 400px }
      #p::before, #q::before, #r::before { content: 'x' }
      #l::marker, #m::marker, #p::before, #q::before { color: rgb(0, 0, 0); transition: color 100s }
      @container (width >= 300px) { #l::marker, #p::before { color: green } }
      .on #q::before, .on #m::marker { color: green }
      .off #q, .off ol { display: none }
      #r { display: none }
      #r::before { animation: k 100s }
      @keyframes k { from { color: red } }
      @container (width < 250px) { .off #q, .off ol, #r { display: block } }
    CSS
    running = '[l, p, q, r, m].map((e) => e.getAnimations({subtree: true}).map((a) => a.transitionProperty ?? a.animationName).join())'
    expect(session.evaluate_script("[getComputedStyle(l, '::marker').color, #{running}]")).to eq([green, ['', '', '', '', '']])
    expect(session.evaluate_script("(box.className = 'on', #{running})")).to eq(['', '', 'color', '', 'color'])
    expect(session.evaluate_script("(box.className = 'on off', box.style.width = '200px', #{running})")).to eq(%w[color color color k color])
  end

  it 'lays out a generated box a rule restyles' do
    session = visit(<<~CSS, '<div id=box><p id=p>text</p><div id=c><i></i></div></div>')
      body { font: 16px/20px monospace }
      p { margin: 0 }
      i { float: left; width: 10px; height: 10px }
      #box { container-type: inline-size; width: 250px }
      #p::before { content: 'zz'; display: block }
      #c::after { content: ''; display: block; clear: both; height: 20px }
      @container (max-width: 300px) { #p::before { height: 90px } #c::after { height: 60px } }
    CSS
    read = "[p.offsetHeight, getComputedStyle(p, '::before').height, c.offsetHeight]"
    expect(session.evaluate_script(read)).to eq([110, '90px', 70])
    expect(session.evaluate_script("(box.style.width = '400px', #{read})")).to eq([40, '20px', 30])
  end

  it 'asks a box an inline display leaves atomic' do
    session = visit(<<~CSS, <<~HTML)
      svg, button { container-type: inline-size; width: 100px; padding: 0; border: 0 }
      button { display: inline }
      @container (width = 100px) { rect, b { color: green } }
    CSS
      <svg><rect id=in_svg width=1 height=1></rect></svg><button><b id=in_button>text</b></button>
    HTML
    expect([color(session, 'in_svg'), color(session, 'in_button')]).to eq([green, green])
  end

  it 'asks the host\'s ancestors from a shadow tree, and the slot\'s from a slotted element' do
    session = visit(<<~CSS, <<~HTML)
      .host { container-type: inline-size; width: 400px }
      @container (width = 200px) { #slotted { color: green } }
    CSS
      <div class=host><div id=host><template shadowrootmode=open>
        <style>section { container-type: inline-size; width: 200px } @container (width = 400px) { i { color: green } }</style>
        <i></i><section><slot></slot></section>
      </template><p id=slotted>text</p></div></div>
    HTML
    expect(color(session, 'slotted')).to eq(green)
    expect(session.evaluate_script("getComputedStyle(host.shadowRoot.querySelector('i')).color")).to eq(green)
  end

  it 'resolves the container length units by the nearest container of the axis, or the small viewport' do
    session = visit(<<~CSS, <<~HTML)
      .outer { container-type: size; width: 400px; height: 300px }
      .inner { container-type: inline-size; width: 200px }
      p { margin: 0; position: absolute; width: 10cqw; height: 10cqh }
      #minmax { width: 10cqmin; height: 10cqmax }
      #none { width: 25cqw }
      #math { width: calc(5cqi + 1px); height: clamp(1px, 50cqb, 20px) }
      @container (width > 40cqw) { #queried { color: green } }
    CSS
      <div class=outer><div class=inner><p id=both></p><p id=minmax></p><p id=math></p><p id=queried></p></div></div><p id=none></p>
    HTML
    read = "['both', 'minmax', 'math', 'none'].map((id) => { const r = getComputedStyle(document.getElementById(id)); return [r.width, r.height]; })"
    none = session.evaluate_script("[innerWidth / 4 + 'px', innerHeight / 10 + 'px']")
    expect(session.evaluate_script(read)).to eq([%w[20px 30px], %w[20px 30px], %w[11px 20px], none])
    expect(color(session, 'queried')).to eq(green)

    session.execute_script("document.querySelector('.inner').style.width = '100px'")
    expect(session.evaluate_script(read)).to eq([%w[10px 30px], %w[10px 30px], %w[6px 20px], none])
  end

  it 'resolves them anew as a container around them moves, in a shadow tree and through a slot, or the viewport does' do
    session = visit(<<~CSS, <<~HTML)
      #box { container-type: inline-size; width: 200px }
      #host { display: block; width: 50cqw }
      #slotted { width: 10cqw }
      #none, #high { width: 10cqw; height: 10cqh }
    CSS
      <div id=box><section id=host><p id=slotted></p></section></div><p id=none></p>
    HTML
    session.execute_script(<<~JS)
      window.shadow = host.attachShadow({ mode: 'open' });
      shadow.innerHTML = '<style>#inner { container-type: inline-size; width: 50px } i { display: block; width: 10cqw }</style><i></i><div id=inner><slot></slot></div>';
      window.read = () => [host, shadow.querySelector('i'), slotted].map((e) => getComputedStyle(e).width);
    JS
    expect(session.evaluate_script('read()')).to eq(%w[100px 20px 5px])
    expect(session.evaluate_script("(box.style.width = '300px', read())")).to eq(%w[150px 30px 5px])
    expect(session.evaluate_script("(shadow.getElementById('inner').style.width = '80px', read())")).to eq(%w[150px 30px 8px])

    viewport = "(() => { const r = getComputedStyle(none); return [r.width, r.height]; })()"
    session.current_window.resize_to 800, 600
    expect(session.evaluate_script(viewport)).to eq(%w[80px 60px])
    session.current_window.resize_to 500, 400
    expect(session.evaluate_script(viewport)).to eq(%w[50px 40px])
  end

  it 'resolves them by the viewport of the frame, whose document no container outside it holds' do
    session = visit('#box { container-type: size; width: 200px; height: 100px } iframe { border: 0; width: 50cqw }', '<div id=box><iframe id=f></iframe></div>')
    session.execute_script(<<~JS)
      f.contentDocument.body.innerHTML = '<p id=t style="width: 10cqw"></p>';
      window.read = () => [getComputedStyle(f).width, f.contentWindow.getComputedStyle(f.contentDocument.getElementById('t')).width];
    JS
    expect(session.evaluate_script('read()')).to eq(%w[100px 10px])
    expect(session.evaluate_async_script(<<~JS)).to eq(%w[200px 20px])
      const done = arguments[0];
      box.style.width = '400px';
      requestAnimationFrame(() => setTimeout(() => done(read())));
    JS
  end

  it 'holds a rule whose condition is in container lengths by the containers of the container' do
    session = visit(<<~CSS, '<div id=outer><div id=inner><p id=t></p></div></div>')
      #outer { container-type: inline-size; width: 400px }
      #inner { container-type: inline-size; width: 200px }
      @container (width >= 50cqw) { #t { color: green } }
    CSS
    expect(color(session, 't')).to eq(green)
    session.execute_script("outer.style.width = '500px'")
    expect(color(session, 't')).to eq(black)
    session.execute_script("inner.style.width = '300px'")
    expect(color(session, 't')).to eq(green)
  end

  # (…a style the traversal makes none of, made as it is read: nothing else asked the container, nor was it laid out.
  # The `::first-line`'s 30px is Firefox's: Chrome leaves it the 20 it had)
  it 'answers a style computed as it is read' do
    styles = {
      "getComputedStyle(hidden).letterSpacing"                 => '20px',
      "getComputedStyle(input, '::placeholder').letterSpacing" => '20px',
      "getComputedStyle(line, '::first-line').letterSpacing"   => '20px'
    }
    styles.each do |read, value|
      session = visit(<<~CSS, '<div id=box><div style="display: none"><p id=hidden></p></div><input id=input placeholder=x><p id=line>x</p></div>')
        #box { container-type: inline-size; width: 200px }
        #hidden, #input::placeholder, #line::first-line { letter-spacing: 10cqw }
      CSS
      expect(session.evaluate_script(read)).to eq(value)
      expect(session.evaluate_script("(box.style.width = '300px', #{read})")).to eq('30px')
    end
  end

  # (…asked by the layout alone, no style read before it. Chrome: 56.375x40)
  it 'answers a placeholder the first layout lays out' do
    session = visit(<<~CSS, '<div id=box><input id=input placeholder=abc style="field-sizing: content; padding: 0; border: 0"><input id=sized placeholder=abc style="field-sizing: content; padding: 0; border: 0"></div>')
      #box { container-type: inline-size; width: 300px }
      #input::placeholder { font-size: 10cqw }
      #sized::placeholder { font-size: 30px }
    CSS
    width = ->(id) { "document.getElementById('#{id}').getBoundingClientRect().width" }
    expect(session.evaluate_script(width['input'])).to eq(session.evaluate_script(width['sized']))
  end

  it 'lays nothing out to read a style while nothing asks the container' do
    EngineGlobal.within do
      session = visit('#box { container-type: inline-size } @container (width > 1px) { .none { color: red } }', '<div id=box><p id=t>x</p></div>')
      expect(session.evaluate_script(<<~JS)).to eq([0, '10px'])
        (() => {
          const passes = () => RustyRacer.steps.nativeLayoutStats().rust, first = passes();
          for (const color of ['red', 'green', 'blue']) { t.style.color = color; getComputedStyle(t).color; }
          const without = passes() - first;
          t.style.letterSpacing = '1cqw';
          box.style.width = '1000px';
          return [without, getComputedStyle(t).letterSpacing];
        })()
      JS
    end
  end

  # (…of a page that had none)
  it 'finds them wherever a style is written' do
    writes = {
      "t.style.letterSpacing = '10cqw'"                                                                        => 't',
      "document.styleSheets[0].insertRule('#t { letter-spacing: 10cqw }')"                                     => 't',
      "document.styleSheets[0].insertRule(String.raw`#t { letter-spacing: 10c\\71w }`)"                        => 't',
      "text.setAttribute('letter-spacing', '10cqw')"                                                           => 'text',
      "box.insertAdjacentHTML('beforeend', '<svg><text id=parsed letter-spacing=10cqw>x</text></svg>')"         => 'parsed',
      "t.animate({ letterSpacing: ['10cqw', '10cqw'] }, 1000)"                                                 => 't',
      "t.animate({ opacity: [0, 1] }, 1000).effect.setKeyframes({ letterSpacing: ['10cqw', '10cqw'] })"        => 't'
    }
    writes.each do |write, id|
      session = visit('#box { container-type: inline-size; width: 200px }', '<div id=box><p id=t></p><svg><text id=text>x</text></svg></div>')
      read    = "getComputedStyle(document.getElementById('#{id}')).letterSpacing"
      session.evaluate_script('getComputedStyle(t).letterSpacing')
      session.execute_script(write)
      expect([write, session.evaluate_script(read)]).to eq([write, '20px'])
    end
  end

  it 'animates between container lengths as the container moves' do
    session = visit(<<~CSS, '<div id=box><p id=t></p></div>')
      #box { container-type: size; width: 200px; height: 100px }
      @keyframes grow { from { width: 10cqw } to { width: 30cqw } }
      #t { animation: grow 10s linear -5s paused }
    CSS
    expect(session.evaluate_script('getComputedStyle(t).width')).to eq('40px')
    expect(session.evaluate_script("(box.style.width = '300px', getComputedStyle(t).width)")).to eq('60px')
  end

  # (…the originating element a container of its pseudo-elements' too. Firefox takes no `::placeholder` for an effect's target)
  it 'animates a pseudo-element between container lengths, its keyframes and its transitions' do
    pseudos = {
      '#box::before'        => ["'::before'", 'width', 'content: ""; display: block'],
      '#item::before'       => ["'::before'", 'width', 'content: ""; display: block'],
      '#item::marker'       => ["'::marker'", 'font-size', ''],
      '#dialog::backdrop'   => ["'::backdrop'", 'width', ''],
      '#input::placeholder' => ["'::placeholder'", 'font-size', '']
    }
    pseudos.each do |selector, (pseudo, property, own)|
      id      = selector[/\w+/]
      session = visit(<<~CSS, '<div id=box><li id=item>x</li><dialog id=dialog></dialog><input id=input placeholder=x></div>')
        #box { container-type: size; width: 200px; height: 100px }
        #{selector} { #{own}; #{property}: 10cqw }
      CSS
      session.execute_script('dialog.showModal()')
      read = "getComputedStyle(#{id}, #{pseudo}).getPropertyValue('#{property}')"
      expect([selector, session.evaluate_script(read)]).to eq([selector, '20px'])
      session.execute_script(<<~JS)
        const animation = #{id}.animate({ '#{property.gsub(/-(\w)/) { $1.upcase }}': ['10cqw', '30cqw'] }, { duration: 1000, pseudoElement: #{pseudo} });
        animation.pause();
        animation.currentTime = 500;
      JS
      expect([selector, session.evaluate_script(read)]).to eq([selector, '40px'])
      expect([selector, session.evaluate_script("(box.style.width = '400px', #{read})")]).to eq([selector, '80px'])
    end
  end

  it 'starts a transition of a pseudo-element to a container length, and where its container moves' do
    session = visit(<<~CSS, '<div id=box><li id=item>x</li></div>')
      #box { container-type: inline-size; width: 200px }
      #item::before { content: ""; display: block; width: 10cqw; transition: width 1s linear }
      #item.wide::before { width: 30cqw }
      #item::marker { font-size: 10cqw; transition: font-size 1s linear }
    CSS
    session.execute_script(<<~JS)
      window.halfway = () => document.getAnimations().map((a) => { a.pause(); a.currentTime = 500; return a.effect.pseudoElement; });
      window.read = () => [getComputedStyle(item, '::before').width, getComputedStyle(item, '::marker').fontSize];
    JS
    expect(session.evaluate_script('read()')).to eq(%w[20px 20px])
    expect(session.evaluate_script("(item.className = 'wide', read(), halfway())")).to eq(%w[::before])
    expect(session.evaluate_script('read()')).to eq(%w[40px 20px])

    session.execute_script("document.getAnimations().forEach((a) => a.finish()); read(); box.style.width = '400px'; read()")
    expect(session.evaluate_script('halfway().sort()')).to eq(%w[::before ::marker])
    expect(session.evaluate_script('read()')).to eq(%w[90px 30px])
  end

  # A style query that only a pseudo-element's rule asks is the pseudo-element's alone: its element's style depends on
  # none, and was all that said who is to be matched again. Chrome's figures; Firefox computes the same `content` and
  # leaves the box it had.
  it 'matches a pseudo-element of an element no style query styles again' do
    session = visit(
      '@container style(--on: 1) { b::before { content: "xxxx" } } @container nm style(--n: 1) { u::before { content: "xxxx" } } ' \
      'b, u { display: inline-block; font: 16px monospace } u { --n: 1 }',
      '<div id=p><b id=b>t</b></div><u id=u>t</u>'
    )
    got = session.evaluate_script(<<~JS)
      (() => {
        const p = document.getElementById('p'), b = document.getElementById('b'), u = document.getElementById('u');
        const read = (el) => [getComputedStyle(el, '::before').content, Math.round(el.offsetWidth / 9.6)];
        const all = [read(b), read(u)];
        p.style.setProperty('--on', 1);
        u.style.containerName = 'nm';
        all.push(read(b), read(u));
        p.style.removeProperty('--on');
        u.style.containerName = '';
        all.push(read(b), read(u));
        b.style.setProperty('--on', 1);
        all.push(read(b));
        return all;
      })()
    JS
    shown = ['"xxxx"', 5]
    none  = ['none', 1]
    expect(got).to eq([none, none, shown, shown, none, none, shown])
  end

  # …and one an animated custom property holds, at the read that follows: the restyle of animated values alone matches no
  # rule. Chrome and Firefox.
  it 'holds a style query by an animated custom property as it starts and as it goes' do
    session = visit(
      '@keyframes on { from, to { --on: 1 } } @container style(--on: 1) { p { color: green } } ' \
      '#n { container-name: n } @container n style(--on: 1) { b { color: green } b::before { content: "x" } }',
      '<div id=d><p id=p>t</p></div><div id=n><div style="--on: 0"><b id=b>t</b></div></div>'
    )
    got = session.evaluate_script(<<~JS)
      (() => {
        const el = (id) => document.getElementById(id), color = (id) => getComputedStyle(el(id)).color;
        const read = () => [color('p'), color('b'), getComputedStyle(el('b'), '::before').content];
        const all = [read()];
        for (const animation of ['on 100s', '']) {
          el('d').style.animation = el('n').style.animation = animation;
          all.push(read());
        }
        return all;
      })()
    JS
    expect(got).to eq([[black, black, 'none'], [green, green, '"x"'], [black, black, 'none']])
  end

  # …and one in a length of the root's font, animated, of a pseudo-element not generated so far. Chrome (Firefox computes
  # the `content` and leaves the box it had).
  it "generates a pseudo-element by a query in rem as the root's font is animated" do
    session = visit(
      '#c { container-type: inline-size; width: 400px; font-size: 16px } b { display: inline-block; font: 16px monospace } ' \
      '@container (width <= 20rem) { b::before { content: "xxxx" } }',
      '<div id=c><div><b id=b>t</b></div></div>'
    )
    got = session.evaluate_script(<<~JS)
      (() => {
        const b = document.getElementById('b'), all = [b.offsetWidth];
        const animation = document.documentElement.animate({fontSize: ['30px', '30px']}, 1000);
        all.push(b.offsetWidth);
        animation.cancel();
        return [...all, b.offsetWidth].map((width) => Math.round(width / 9.6));
      })()
    JS
    expect(got).to eq([1, 5, 1])
  end

  # A value that substitutes what holds itself is invalid, and the query false, where the process ended: `attr()` reads an
  # attribute as it is written, with no cycle of properties to meet. Chrome (Firefox has no typed `attr()`).
  it 'answers a query whose attributes hold each other' do
    session = visit(
      '#c { container-type: size; width: 300px; height: 200px; --x: 1; --0: 1; ' \
      "#{(1..2000).map {|n| "--#{n}: var(--#{n - 1});" }.join} } " \
      '@container style(--x = attr(data-own type(*))) { #t { --own: 1 } } ' \
      '@container style(--x = attr(data-a type(*))) { #t { --two: 1 } } ' \
      '@container ((width > 0) and (attr(data-query type(*)))) { #t { --query: 1 } } ' \
      '@container style(--x = attr(data-c type(*))) { #t { --chain: 1 } } ' \
      '@container style(--2000 = 1) { #t { --long: 1 } }',
      '<div id=c data-own="attr(data-own type(*))" data-a="attr(data-b type(*))" data-b="attr(data-a type(*))" ' \
      'data-query="(attr(data-query type(*)))" data-c="attr(data-d type(*))" data-d=1><p id=t>t</p></div>'
    )
    got = session.evaluate_script(<<~JS)
      (() => {
        const style = getComputedStyle(document.getElementById('t'));
        return ['--own', '--two', '--query', '--chain', '--long'].map((name) => style.getPropertyValue(name));
      })()
    JS
    expect(got).to eq(['', '', '', '1', '1'])
  end

  # …and is asked again as the attribute changes, by a container of a name whose queries are of any descendant too, with the case
  # an HTML element's attributes are written in left aside.
  it 'asks a style query again as an attribute it reads changes' do
    session = visit(
      '#n { container-name: n } #c { --x: 1 } ' \
      '@container style(--x = attr(DATA-a type(*))) { #t { color: green } } ' \
      '@container n style(attr(data-b type(<number>)) > 2) { #t { background: green } }',
      '<div id=n><div id=c><p id=t>t</p></div></div>'
    )
    got = session.evaluate_script(<<~JS)
      (() => {
        const style = getComputedStyle(document.getElementById('t'));
        const read = () => [style.color, style.backgroundColor];
        const [n, c] = ['n', 'c'].map((id) => document.getElementById(id));
        return [read(), (c.setAttribute('data-a', '1'), read()), (n.dataset.b = '3', read()), (c.dataset.a = '2', delete n.dataset.b, read())];
      })()
    JS
    none = 'rgba(0, 0, 0, 0)'
    expect(got).to eq([[black, none], [green, none], [green, green], [black, none]])
  end

  # The relative units of a style query are of the container's font and writing mode.
  it 'asks a style query again as what its units are of changes' do
    session = visit(
      '@property --l { syntax: "<length>"; inherits: true; initial-value: 0px } #c { --l: 20px; font-size: 10px } ' \
      '@container style(--l: 2em) { #t { color: green } } @container style(--l: 2vi) { #t { background: green } }',
      '<div id=c><p id=t style="font-size:5px;writing-mode:horizontal-tb">t</p></div>'
    )
    session.current_window.resize_to 500, 1000
    got = session.evaluate_script(<<~JS)
      (() => {
        const style = getComputedStyle(document.getElementById('t'));
        const read = () => [style.color, style.backgroundColor];
        const c = document.getElementById('c').style;
        return [read(), (c.fontSize = '12px', read()), (c.writingMode = 'vertical-rl', read())];
      })()
    JS
    none = 'rgba(0, 0, 0, 0)'
    expect(got).to eq([[green, none], [black, none], [black, green]])
  end

  it 'resolves them in a length of an SVG element, which goes with its container' do
    session = visit(
      '#box { container-type: size; width: 200px; height: 100px } #view { container-type: inline-size }',
      '<div id=box><svg id=s width=10cqw height=300><rect id=r width=10cqw height=10cqh stroke-width=10cqmin /></svg></div><svg><rect id=n width=10cqw height=5 /></svg>'
    )
    session.current_window.resize_to 1000, 500
    got = session.evaluate_script(<<~JS)
      (() => {
        const read = () => [s, r, n].map((e) => e.width.baseVal.value).concat(r.getBBox().height, r.getBoundingClientRect().width);
        return [read(), (box.style.width = '400px', read()), (r.setAttribute('width', 'calc(1cqw + 1px)'), r.getBBox().width)];
      })()
    JS
    expect(got).to eq([[20, 20, 100, 10, 20], [40, 40, 100, 10, 40], 5])
  end

  # (css-color-4 §12 converts "any powerless components to missing components" before it compares)
  it 'compares the colours of a style query by a powerless component too' do
    session = visit(<<~CSS, '<div id=box><p id=same><p id=other></div>')
      @property --c { syntax: '<color>'; inherits: false; initial-value: transparent }
      #box { --c: oklch(50% 0 40) }
      @container style(--c: oklch(50% 0 40)) { #same { color: green } }
      @container style(--c: oklch(50% 0 200)) { #other { color: green } }
    CSS
    expect([color(session, 'same'), color(session, 'other')]).to eq([green, black])
  end
end
