# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# `::before` / `::after` with a `content` are boxes in the flow (CSS Pseudo-Elements 4 §4): an inline
# by default holding the text the `content` names, sized, placed and painted like any other. They
# are no DOM nodes — nothing that walks the DOM sees them, `innerText` and `textContent` leave them
# out, and a hit over one answers its originating element. The driver laid out none of them, so
# every icon-font glyph, list bullet, clearfix and badge written as generated content took no
# space at all.
#
# The rules, Chrome-measured (16 + 18 cases at 16px monospace, all matched but `counter()`):
#   - `getComputedStyle(el, '::before')` resolves on the pseudo: `content` as written, an `attr()`
#     resolved and adjacent strings joined (`"a" "b"` reads `"ab"`), `none` when it generates
#     nothing; `width` is `auto` for an inline pseudo and the used px otherwise
#   - `display`, `float`, `position`, `white-space`, the font — every property — comes from the
#     pseudo-element rules, the inherited ones from the element
#   - a replaced element (`<img>`, `<input>`, `<select>`, `<textarea>`) generates none; a
#     `<button>` or an `<hr>` does
#
# Every x is a formula over runs measured on the same page.
RSpec.describe 'generated content', engine_global: true do
  def page(body, css = '')
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]]
        <!DOCTYPE html><html><head><meta charset="utf-8"><style>
          body { margin: 0; font: 16px monospace }
          .w { width: 300px }
          #{css}
        </style></head><body>#{body}<span id="__w" style="white-space:pre"></span></body></html>
      HTML
    })
    session.visit '/'
    session
  end

  # `[x, y, width, height]` of `#t`'s rect, and a measurer for runs in the page's font.
  def measure(body, css = '')
    s = page(body, css)
    r = s.evaluate_script("(function () { var r = document.getElementById('t').getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()")
    w = ->(text) { s.evaluate_script("(function () { var p = document.getElementById('__w'); p.textContent = #{text.to_json}; return p.getBoundingClientRect().width; })()") }
    [r, w, s]
  end

  it 'puts a ::before in front of the content' do
    (x, _), w = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "x" }')
    expect(x).to be_within(0.01).of(w.call('x'))
  end

  it 'puts an ::after behind it' do
    _, w, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::after { content: "yz" }')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to eq(0)
    expect(s.evaluate_script("document.getElementById('h').innerText")).to eq('T')
    expect(s.evaluate_script("document.getElementById('h').textContent")).to eq('T')
  end

  it 'joins the strings of a content and resolves attr()' do
    (x, _), w, s = measure('<div class=w id=h data-x="dd"><span id=t>T</span></div>', '#h::before { content: attr(data-x) "-" "e" }')
    expect(x).to be_within(0.01).of(w.call('dd-e'))
    # (…the computed value keeps the items apart, each `attr()` its string: Firefox; Chrome joins them into `"dd-e"`)
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').content")).to eq('"dd" "-" "e"')
  end

  # …which names an HTML element's attribute in any case, as a selector does, and an SVG one's in its own (Chrome and Firefox).
  it 'resolves an attr() in any case on an HTML element' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><style>.a::before { content: attr(myAttr) } .b::before { content: attr(viewBox) } .c::before { content: attr(viewbox) }</style>
      <div class=a myAttr=yes></div><svg class=b viewBox="0 0 1 1"></svg><svg class=c viewBox="0 0 1 1"></svg>
    HTML
    session.visit '/'
    got = session.evaluate_script("['.a', '.b', '.c'].map((s) => getComputedStyle(document.querySelector(s), '::before').content)")
    expect(got).to eq(['"yes"', '"0 0 1 1"', '""'])
  end

  # The text past a `/` is the ALTERNATIVE text (CSS Content 3 §2), for assistive technology: it renders nothing, and
  # the computed value keeps it apart (Chrome: `"shown" / "alt"`, the box as wide as `shown`).
  it 'renders none of the alternative text' do
    (x, _), w, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "shown" / "alt" }')
    expect(x).to be_within(0.01).of(w.call('shown'))
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').content")).to eq('"shown" / "alt"')
  end

  # HTML's sheet quotes a `<q>` (`q::before { content: open-quote }`), and an `attr()` falls back to the string it names
  # where the element has no such attribute (Chrome: `yfb` 28.81 wide, `yv` 19.22).
  it 'quotes a q and falls back from an attr()' do
    (x, _), w, s = measure('<div class=w><q id=t>T</q></div>')
    expect(x).to eq(0)
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().width")).to be_within(0.01).of(w.call("\u201CT\u201D"))
    _, w, s = measure('<div class=w><span id=t class=x>y</span><span id=u class=x data-m=v>y</span></div>', '.x::after { content: attr(data-m, "fb") }')
    widths = %w[t u].map {|id| s.evaluate_script("document.getElementById('#{id}').getBoundingClientRect().width") }
    expect(widths[0]).to be_within(0.01).of(w.call('yfb'))
    expect(widths[1]).to be_within(0.01).of(w.call('yv'))
  end

  it 'generates nothing for none, normal, or no content at all' do
    %w[none normal].each do |v|
      (x, _), _, s = measure('<div class=w id=h><span id=t>T</span></div>', "#h::before { content: #{v} }")
      expect(x).to eq(0)
      expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').content")).to eq('none')
    end
    _, _, s = measure('<div class=w id=h><span id=t>T</span></div>')
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').content")).to eq('none')
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').width")).to eq('auto')
  end

  it 'decodes CSS escapes, a newline included' do
    (x, y, _, _), w = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "a\A b"; white-space: pre }')
    expect(x).to be_within(0.01).of(w.call('b'))
    expect(y).to be_within(0.01).of(measure('<div id=t>a</div>')[0][3])          # the second line
    (x2, _), w2 = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "\41\42" }')
    expect(x2).to be_within(0.01).of(w2.call('AB'))
  end

  it 'sizes an empty inline-block pseudo from its own width' do
    (x, _), = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: ""; display: inline-block; width: 16px; height: 10px }')
    expect(x).to eq(16)
  end

  it 'lays a block pseudo out as a block' do
    (x, y, _, _), = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "blk"; display: block }')
    expect(x).to eq(0)
    expect(y).to be_within(0.01).of(measure('<div id=t>a</div>')[0][3])
  end

  it 'floats a pseudo' do
    (x, _), _, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "fl"; float: left; width: 50px }')
    expect(x).to eq(50)
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').width")).to eq('50px')
  end

  it 'takes a positioned pseudo out of the flow' do
    (x, _), = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "abs"; position: absolute; left: 100px }')
    expect(x).to eq(0)
  end

  it 'renders the quote keywords from the default quotes' do
    (x, _), w = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: open-quote } #h::after { content: close-quote }')
    expect(x).to be_within(0.01).of(w.call("“"))
  end

  it 'takes its own font from the pseudo rules and inherits the rest' do
    (x, _), w, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "big"; font-size: 32px }')
    expect(x).to be_within(0.01).of(2 * w.call('big'))
    expect(s.evaluate_script("getComputedStyle(document.getElementById('h'), '::before').fontFamily")).to eq('monospace')
  end

  it 'counts the pseudo\'s margins and padding' do
    (x, _), w = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "i"; margin-right: 10px; padding: 0 3px }')
    expect(x).to be_within(0.01).of(w.call('i') + 16)
  end

  it 'keeps a pseudo inside its inline originating element' do
    (x, _), w = measure('<div class=w><span id=t>T</span><span id=h>U</span></div>', '#h::before { content: "p" }')
    expect(x).to eq(0)
    x2 = measure('<div class=w><span id=h>U</span><span id=t>T</span></div>', '#h::before { content: "p" }')[0][0]
    expect(x2).to be_within(0.01).of(w.call('pU'))
  end

  it 'generates nothing on a replaced element' do
    _, _, s = measure('<div class=w><img id=t width=20 height=10><input id=i></div>', 'img::before, input::before { content: "x" }')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().width")).to eq(20)
    expect(s.evaluate_script("document.getElementById('i').getBoundingClientRect().width")).to eq(measure('<input id=t>')[0][2])
  end

  it 'clears the floats a clearfix ::after is written for' do
    _, _, s = measure('<div id=t><div style="float:left;width:50px;height:30px"></div></div>', '#t::after { content: ""; display: table; clear: both }')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().height")).to eq(30)
  end

  it 'makes a pseudo a flex item of a flex container' do
    (x, _), w = measure('<div id=h style="display:flex"><div id=t style="width:40px">i</div></div>', '#h::before { content: "fb" }')
    expect(x).to be_within(0.01).of(w.call('fb'))
  end

  it 'hides a display: none pseudo and keeps a visibility: hidden one in the flow' do
    (x, _), = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "gone"; display: none }')
    expect(x).to eq(0)
    (x2, _), w = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "hid"; visibility: hidden }')
    expect(x2).to be_within(0.01).of(w.call('hid'))
  end

  it 'answers the originating element for a hit over the pseudo' do
    _, w, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "xx" }')
    expect(s.evaluate_script("document.elementFromPoint(#{w.call('x')}, 5).id")).to eq('h')
  end

  it 'follows a change of the rule that generates it' do
    _, w, s = measure('<div class=w id=h><span id=t>T</span></div>', '.on::before { content: "x" }')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to eq(0)
    s.execute_script("document.getElementById('h').classList.add('on')")
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to be_within(0.01).of(w.call('x'))
    s.execute_script("document.getElementById('h').classList.remove('on')")
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to eq(0)
  end

  # CSS Values 5 "substitute an arbitrary substitution function": its arguments are substituted before they are parsed.
  # (Firefox's figures; Chrome refuses a function there)
  it 'takes the name and the type of an attr() from a var()' do
    _, _, s = measure(%q(<div id=t n=10px data-w=5 style="--n: n; --t: type(<length>); --all: n type(<length>), 7px; --w: data-w; --v: v; --s: s; --m: m"
      v="var(--px)" m=n r="attr(n type(<length>))" s="attr(var(--s) type(*))"></div><style>#t { --px: 12px }</style>), '')
    width = ->(value) { s.evaluate_script("(() => { t.style.width = '1px'; t.style.width = #{value.to_json}; return getComputedStyle(t).width; })()") }
    {
      'attr(var(--n) type(<length>))'           => '10px',
      'attr(n var(--t))'                        => '10px',
      'attr(var(--none, n) type(<length>))'     => '10px',
      'attr({n type(<length>)})'                => '10px',
      'attr(var(--all), 3px)'                   => '3px',
      'attr(var(--none) type(<length>), 3px)'   => '3px',
      'calc(attr(var(--n) type(<length>)) * 2)' => '20px',
      'attr({n} type(<length>))'                => '1px',
      # (…what is in the attribute it names then substituted too, but for itself)
      'attr(var(--v) type(<length>))'           => '12px',
      'attr(var(--v) type(*))'                  => '12px',
      'attr(var(--r, r) type(*))'               => '10px',
      'attr(var(--s) type(*), 7px)'             => '7px',
      'attr(attr(m type(<custom-ident>)) type(<length>), 3px)' => '10px',
      'attr({}, 4px)'                           => '1px',
      'attr(var(--w) px)'                       => '5px'
    }.each do |value, used|
      expect([value, width.call(value)]).to eq([value, used])
    end
    s.execute_script "t.setAttribute('data-w', '8')"
    expect(s.evaluate_script('getComputedStyle(t).width')).to eq('8px')
    s.execute_script "t.style.setProperty('--w', 'data-z'); t.setAttribute('data-z', '11')"
    expect(s.evaluate_script('getComputedStyle(t).width')).to eq('11px')
  end

  # css-values-5 §7.7 has all that is in a cycle invalid, whatever fallbacks are in it: Firefox, Chrome replacing nothing in
  # such an attribute.
  it 'takes the fallback outside a cycle that the substituted name of an attr() makes, and none in it' do
    {
      %q(a="attr(b type(*),3px)" b="attr(a type(*),4px)" style="--a:a")     => 'attr(var(--a) type(*),7px)',
      %q(a="attr(var(--a) type(*),5px)" style="--a:a")                       => 'attr(a type(*),7px)',
      %q(a="var(--y)" style="--a:a;--y:attr(var(--a) type(*),4px)")          => 'var(--y,7px)',
      %q(a="attr(b type(*),2px)" b="var(--y,6px)" style="--a:a;--y:attr(var(--a) type(*),4px)") => 'attr(b type(*),7px)'
    }.each do |attributes, value|
      _, _, s = measure("<div id=t #{attributes}></div>", "#t { width: #{value} }")
      expect([attributes, s.evaluate_script('getComputedStyle(t).width')]).to eq([attributes, '7px'])
    end
    # (…each of it, in whatever order one value names them: Firefox has no value there)
    _, _, s = measure('<div id=t a="attr(var(--b) type(*),2px)" b="attr(var(--a) type(*),3px)" c="attr(a type(*),4px)" style="--a:a;--b:b;--c:c"></div>',
                      '#t { margin: attr(var(--a) type(*),10px) attr(var(--b) type(*),20px) attr(var(--c) type(*),30px) }')
    expect(s.evaluate_script('getComputedStyle(t).margin')).to eq('10px 20px 4px')
  end

  # …whatever order they name one another in, and however the first of them is come to: Firefox, and Chrome but where the name
  # is substituted.
  it 'takes the fallback outside two cycles that share an attribute' do
    [
      %q(a="attr(b type(*),1px)" b="attr(c type(*),attr(a type(*),2px))" c="attr(b type(*),3px)"),
      %q(a="attr(b type(*),1px)" b="attr(a type(*),attr(c type(*),2px))" c="attr(b type(*),3px)")
    ].each do |attributes|
      ['attr(a type(*),7px)', 'attr(z type(*),attr(a type(*),7px))', 'var(--none,attr(a type(*),7px))', 'attr(var(--a) type(*),7px)'].each do |value|
        _, _, s = measure("<div id=t #{attributes} style='--a:a'></div>", "#t { width: #{value} }")
        expect([attributes, value, s.evaluate_script('getComputedStyle(t).width')]).to eq([attributes, value, '7px'])
      end
    end
  end

  # …but not for an attribute a cycle goes through only by the fallback of a reference that closes one, a property in it: Chrome 159 and
  # Firefox 162 have that attribute's own fallback, where the text has all of it invalid (2027-01-02). One of attributes alone, the
  # second of these, is the text's, as Firefox has it.
  it 'keeps the value of an attribute led into a cycle by a fallback that names a property' do
    {
      %q(a="attr(b type(*),1px)" b="attr(b type(*),var(--v))" style="--v:attr(a type(*),3px)")     => '1px',
      %q(a="attr(b type(*),1px)" b="attr(b type(*),attr(a type(*)))")                              => '7px',
      %q(a="attr(b type(*),1px)" b="attr(b type(*),var(--v,4px))" style="--v:attr(a type(*),3px)") => '1px',
      %q(a="var(--v,1px)" style="--v:var(--v,attr(a type(*)))")                                    => '1px',
      %q(a="var(--v,1px)" style="--v:var(--u);--u:var(--u,attr(a type(*)))")                       => '1px'
    }.each do |attributes, width|
      ['attr(a type(*),7px)', 'attr(z type(*),attr(a type(*),7px))'].each do |value|
        _, _, s = measure("<div id=t #{attributes}></div>", "#t { width: #{value} }")
        expect([attributes, value, s.evaluate_script('getComputedStyle(t).width')]).to eq([attributes, value, width])
      end
    end
  end

  # …to whatever reads it: a custom property too, as in Chrome, where Firefox has it 1px or 7px by the order of the declarations.
  it 'keeps that value for a custom property that reads it' do
    _, _, s = measure('<div id=t a="var(--v,1px)"></div>', '#t { --v: var(--v,attr(a type(*))); --w: attr(a type(*),7px); width: var(--w) }')
    expect(s.evaluate_script('getComputedStyle(t).width')).to eq('1px')
  end

  # css-properties-values-api-1 §2.7.1: a registered property in `em` has "an edge between the property and the font-size of the
  # current element", "and font-size will behave as if the value unset was specified" (Firefox; Chrome takes a fallback there).
  it 'has no font-size or line-height of an attribute that comes to a registered length in its own em or lh' do
    ['attr(c type(*),30px)', 'attr(z type(*),attr(c type(*)))', 'attr(z type(*),attr(c type(*),30px))', 'attr(var(--c) type(*),30px)'].each do |value|
      {'font-size' => '2em', 'line-height' => '2lh'}.each do |property, length|
        _, _, s = measure('<div id=t c="var(--reg)"></div>', <<~CSS)
          @property --reg { syntax: "<length>"; inherits: true; initial-value: 0px }
          body { line-height: 20px }
          #t { --c: c; --reg: #{length}; #{property}: #{value} }
        CSS
        expected = property == 'font-size' ? '16px' : '20px'
        expect([property, value, s.evaluate_script("getComputedStyle(t).getPropertyValue('#{property}')")]).to eq([property, value, expected])
      end
    end
  end

  # Chrome and Firefox alike.
  it 'replaces what is in an attribute that a fallback alone names' do
    _, _, s = measure('<div id=t c="var(--px)" d="5px" style="--px: 7px"></div>', '#t { width: attr(z type(*), attr(c type(*))); height: var(--none, attr(d type(*), 9px)) }')
    expect(s.evaluate_script('[getComputedStyle(t).width, getComputedStyle(t).height]')).to eq(%w[7px 5px])
  end

  it 'replaces what is in an attribute once, however often others name it' do
    _, _, s = measure('<div id=t style="--a: a0"></div>', '#t { width: attr(var(--a) type(*), 7px) }')
    s.execute_script(<<~JS)
      for (let i = 0; i < 60; i++) t.setAttribute(`a${i}`, `attr(a${i + 1} type(*), attr(a${i + 1} type(*)))`);
      t.setAttribute('a60', 'var(--none)');
    JS
    expect(s.evaluate_script('getComputedStyle(t).width')).to eq('7px')
    s.execute_script("t.setAttribute('a60', '5px')")
    expect(s.evaluate_script('getComputedStyle(t).width')).to eq('5px')
  end

  # …which says of one in `lh` alone that it has an edge with the line-height (Chrome).
  it 'takes a line-height of an attribute that comes to a registered length in its own em' do
    _, _, s = measure('<div id=t c="var(--reg)"></div><div id=u></div>', <<~CSS)
      @property --reg { syntax: "<length>"; inherits: false; initial-value: 3px }
      div { --reg: 3em; font-size: 10px }
      #t { line-height: attr(c type(*)) }
      #u { line-height: var(--reg) }
    CSS
    expect(s.evaluate_script('[t, u].map((e) => getComputedStyle(e).lineHeight)')).to eq(%w[30px 30px])
  end

  # Chrome and Firefox alike.
  it "follows the element's class, id and `style` where an attr() reads them" do
    _, _, s = measure('<div id=t class=a style="--x: 1"></div>', <<~CSS)
      div { float: left; --c: attr(class type(*)) }
      div::before { content: attr(class) }
      div::after { content: attr(id) attr(style) }
    CSS
    expect(s.evaluate_script(<<~JS)).to eq([['a', '"a"', '"t" "--x: 1"'], ['b', '"b"', '"t" "--x: 1"'], ['b cc', '"b cc"', '"u" "--x: 2;"'], true])
      (() => {
        const e = t, width = e.offsetWidth;
        const read = () => [getComputedStyle(e).getPropertyValue('--c'), ...['::before', '::after'].map((pseudo) => getComputedStyle(e, pseudo).content)];
        const out = [read()];
        e.className = 'b';
        out.push(read());
        e.classList.add('cc');
        e.id = 'u';
        e.style.setProperty('--x', '2');
        out.push(read(), e.offsetWidth > width);
        return out;
      })()
    JS
  end

  it 'follows an attr() it reads, and a custom property it substitutes' do
    _, w, s = measure('<div class=w><span id=h data-x="d" style="--c: \'ab\'"><span id=t>T</span></span></div>',
                      '#h::before { content: attr(data-x) } #h::after { content: var(--c) }')
    width = -> { s.evaluate_script("document.getElementById('h').getBoundingClientRect().width") }
    expect(width.call).to be_within(0.01).of(w.call('dTab'))
    s.execute_script("document.getElementById('h').setAttribute('data-x', 'dddd')")
    expect(width.call).to be_within(0.01).of(w.call('ddddTab'))
    s.execute_script("document.getElementById('h').style.setProperty('--c', '\"abcdef\"')")
    expect(width.call).to be_within(0.01).of(w.call('ddddTabcdef'))
  end

  it 'follows a state flip — a checked box shows the label\'s ::before' do
    _, w, s = measure('<div class=w><input type=checkbox id=c><label id=h for=c><span id=t>L</span></label></div>', '#c:checked + label::before { content: "ck" }')
    x0 = s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")
    s.check('c')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to be_within(0.01).of(x0 + w.call('ck'))
    s.uncheck('c')
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().x")).to be_within(0.01).of(x0)
  end

  it 'renders a shadow tree\'s own pseudo rules and keeps the document\'s out' do
    _, _, s = measure('<div id=host></div><span id=t></span>', 'span.lk::before { content: "leak" }')
    s.execute_script(<<~JS)
      var root = document.getElementById('host').attachShadow({ mode: 'open' });
      root.innerHTML = '<style>.s::before { content: "sh" }</style><span class="s" id="in">T</span><span class="lk" id="in2">T</span>';
    JS
    content = ->(id) { s.evaluate_script("getComputedStyle(document.getElementById('host').shadowRoot.getElementById(#{id.to_json}), '::before').content") }
    expect(content.call('in')).to eq('"sh"')
    expect(content.call('in2')).to eq('none')
    inner = ->(id) { s.evaluate_script("document.getElementById('host').shadowRoot.getElementById(#{id.to_json}).getBoundingClientRect().width") }
    expect(inner.call('in')).to be > inner.call('in2')                  # the in-tree pseudo renders, the leak does not
  end

  it 'answers the element for a hit over a pseudo positioned outside its box' do
    _, _, s = measure('<div class=w style="position:relative"><span id=h style="position:relative"><span id=t>T</span></span></div>',
                      '#h::after { content: "badge"; position: absolute; left: 100px; top: 0 }')
    expect(s.evaluate_script('document.elementFromPoint(110, 5).id')).to eq('h')
  end

  it 'is not in the text Capybara reads' do
    _, _, s = measure('<div class=w id=h><span id=t>T</span></div>', '#h::before { content: "hidden-" }')
    expect(s).to have_text('T')
    expect(s).not_to have_text('hidden-')
  end

  # `getComputedStyle(el, pseudo)` is the pseudo-element's own style, whichever it is — not its element's.
  it 'answers the rules of a pseudo-element that generates no box of its own' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        #m::marker { color: rgb(1, 2, 3) }
        #p::first-letter { color: rgb(1, 2, 4); float: left }
        #p::first-line { color: rgb(1, 2, 5); text-decoration: underline }
        #p::selection { color: rgb(1, 2, 6) }
      </style>
      <ul><li id="m">m</li></ul><p id="p">p</p><dialog id="d">d</dialog><details id="t"><summary>s</summary>x</details>
    HTML
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq(['rgb(1, 2, 3)', 'isolate', 'rgb(1, 2, 4)', 'left', 'rgb(1, 2, 5)', 'underline', 'rgb(1, 2, 6)', 'fixed', 'block', 'hidden'])
      (function () {
        const style = (id, pseudo) => getComputedStyle(document.getElementById(id), pseudo);
        document.getElementById('d').showModal();
        return [
          style('m', '::marker').color, style('m', '::marker').unicodeBidi,
          style('p', '::first-letter').color, style('p', '::first-letter').float,
          style('p', '::first-line').color, style('p', '::first-line').textDecorationLine,
          style('p', '::selection').color,
          style('d', '::backdrop').position,
          style('t', '::details-content').display, style('t', '::details-content').contentVisibility
        ];
      })()
    JS
  end

  # (…each figure Chrome's)
  it 'is laid out again where only its own box changes' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        body { font: 10px/20px monospace }
        #a::before { content: "x"; display: block; height: 10px }
        #a.x::before { height: 50px }
        #b::after { content: "x"; display: table; height: 3px }
        #b.x::after { height: 30px }
        #c::before { content: attr(data-x); display: block; white-space: pre }
        @keyframes grow { to { height: 50px } }
        #d::before { content: "x"; display: block; height: 10px }
        #d.x::before { animation: grow 1s linear -500ms paused }
      </style>
      <div id="a">t</div><div id="b">t</div><div id="c" data-x="p">t</div><div id="d">t</div>
    HTML
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq([[30, 70], [40, 50], [40, 60], [30, 50]])
      (function () {
        return ['a', 'b', 'c', 'd'].map(id => {
          const el     = document.getElementById(id);
          const before = el.offsetHeight;
          if (id === 'c') el.dataset.x = 'p\\nq';
          else el.classList.add('x');
          return [before, el.offsetHeight];
        });
      })()
    JS
  end
end
