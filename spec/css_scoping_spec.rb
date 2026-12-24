# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# css-scoping's pseudo-classes and pseudo-elements that reach across a shadow boundary.
RSpec.describe 'css-scoping selectors' do
  # `::slotted()` and `:host()` take a `<compound-selector>`: an argument with a combinator or a list makes the selector
  # invalid, and it matches nothing. Both were applied as written — the slotted `li` and the host moved 40px where
  # Chrome leaves them at 0.
  it 'ignores ::slotted() and :host() whose argument is not one compound selector' do
    html = '<!DOCTYPE html><body style="margin:0"><div id="h"><li class="x">x</li><li id="b">y</li></div>' \
           '<div id="h2" class="b"><p id="q" style="margin:0">q</p></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.getElementById('h').attachShadow({mode: 'open'}).innerHTML = '<style>::slotted(.x + li) { margin-left: 40px }</style><slot></slot>';
        document.getElementById('h2').attachShadow({mode: 'open'}).innerHTML = '<style>:host(div, .b) { margin-left: 40px }</style><slot></slot>';
        return ['b', 'q'].map((id) => document.getElementById(id).getBoundingClientRect().x);
      })()
    JS
    expect(got).to eq([0, 0])
  end

  # A `:host` or `::slotted()` rule is written in the tree one boundary IN from the element it styles, and the cascade
  # sorts on that CONTEXT before specificity or order (css-cascade-5 §6.1): the document's NORMAL declaration beats it,
  # its `!important` one beats the document's. Chrome and Firefox: 20px, 120px, red — where the shadow rule won all three.
  it "sorts a :host and a ::slotted() rule on context against the document's" do
    html = '<!DOCTYPE html><style>#a { display: block; height: 20px } #b { display: block; height: 20px !important } ' \
           '#c { color: rgb(255, 0, 0) }</style><div id="a"></div><div id="b"></div><div id="h"><span id="c">c</span></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.getElementById('a').attachShadow({mode: 'open'}).innerHTML = '<style>:host { height: 120px }</style>';
        document.getElementById('b').attachShadow({mode: 'open'}).innerHTML = '<style>:host { height: 120px !important }</style>';
        document.getElementById('h').attachShadow({mode: 'open'}).innerHTML = '<style>::slotted(#c) { color: rgb(0, 128, 0) }</style><slot></slot>';
        const cs = (id) => getComputedStyle(document.getElementById(id));
        return [cs('a').height, cs('b').height, cs('c').color, document.getElementById('a').getBoundingClientRect().height];
      })()
    JS
    expect(got).to eq(['20px', '120px', 'rgb(255, 0, 0)', 20])
  end

  # …CONTEXT before the style attribute, between a property's logical and physical spellings too: a `:host` rule's
  # `!important` beats the host's inline `!important`, whichever of the two writes `margin-left` and which
  # `margin-inline-start`, and a `::part()` rule's normal one beats the part's inline style. Chrome and Firefox: 50px,
  # 50px, 40px.
  it 'sorts a :host and a ::part() rule on context against inline style across spellings' do
    html = '<!DOCTYPE html><style>x-a::part(q) { margin-inline-start: 40px }</style>' \
           '<div id="a" style="margin-left: 5px !important"></div><div id="b" style="margin-inline-start: 5px !important"></div>' \
           '<x-a id="x"></x-a>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        document.getElementById('a').attachShadow({mode: 'open'}).innerHTML = '<style>:host { margin-inline-start: 50px !important }</style>';
        document.getElementById('b').attachShadow({mode: 'open'}).innerHTML = '<style>:host { margin-left: 50px !important }</style>';
        const sr = document.getElementById('x').attachShadow({mode: 'open'});
        sr.innerHTML = '<span id="q" part="q" style="margin-left: 3px">q</span>';
        return [getComputedStyle(document.getElementById('a')).marginLeft, getComputedStyle(document.getElementById('b')).marginLeft,
                getComputedStyle(sr.getElementById('q')).marginLeft];
      })()
    JS
    expect(got).to eq(%w[50px 50px 40px])
  end

  # A `:host` compound LEFT of a combinator matches the host as every in-tree element's shadow-including ancestor
  # (§3.2.1): `:host p` is the tree's `p`, `:host > p` its top-level one, `:host(.x) p` the tree's `p` while the host is
  # `.x`; the host has no sibling in its tree and no ancestor in it, so `:host + p` and `.a :host p` match nothing. None
  # of them matched at all. Chrome, the per-element figures below, and after the host's class becomes `y`.
  it 'matches a :host compound on the left of a combinator' do
    html = '<!DOCTYPE html><body style="margin:0"><div id="h" class="x"></div><div id="h2"></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const css = ':host p { margin-left: 10px } :host(.x) p { padding-left: 2px } :host > p { border-left: 1px solid } ' +
                    ':host(.x) > div p { margin-top: 3px } :host + p { margin-right: 7px } .a :host p { margin-bottom: 9px } ' +
                    ':host div p { padding-top: 4px } :host(.y) p { padding-right: 5px }';
        const html = '<style>' + css + '</style><p id="a">a</p><div><p id="b">b</p></div>';
        const r1 = document.getElementById('h').attachShadow({mode: 'open'}); r1.innerHTML = html;
        const r2 = document.getElementById('h2').attachShadow({mode: 'open'}); r2.innerHTML = html;
        const g = (r, id) => { const s = getComputedStyle(r.getElementById(id));
          return [s.marginLeft, s.paddingLeft, s.borderLeftWidth, s.marginTop, s.marginRight, s.marginBottom, s.paddingTop, s.paddingRight].join(' '); };
        const out = [g(r1, 'a'), g(r1, 'b'), g(r2, 'a'), g(r2, 'b')];
        document.getElementById('h').className = 'y';
        out.push(g(r1, 'a'));
        return out;
      })()
    JS
    expect(got).to eq(['10px 2px 1px 16px 0px 16px 0px 0px', '10px 2px 0px 3px 0px 16px 4px 0px',
                       '10px 0px 1px 16px 0px 16px 0px 0px', '10px 0px 0px 16px 0px 16px 4px 0px',
                       '10px 0px 1px 16px 0px 16px 0px 5px'])
  end

  # …and only `:host` itself: a featureless host matches no other pseudo-class beside it (`:host:not(.q) p`,
  # `:host(.x):not(.y) p`); `:where(:host)` / `:is(:host)` are `:host`. A `:has()` in `:host()` is one more pseudo-class
  # of its compound, which the host holding a `.f` matches (css-shadow-1). Firefox: 0, 0, 23, 11, 12; Chrome takes no
  # `:has()` there and says 0 for the third.
  it 'takes :host alone as the host, and nothing beside it' do
    html = '<!DOCTYPE html><body></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [':host:not(.q) p { margin-left: 5px }', ':host(.x):not(.y) p { margin-left: 3px }',
       ':host(:has(.f)) p { margin-left: 23px }', ':where(:host) p { margin-left: 11px }',
       ':is(:host) p { margin-left: 12px }'].map((css) => {
        const h = document.createElement('div'); h.className = 'x'; h.innerHTML = '<i class="f"></i>';
        document.body.appendChild(h);
        const r = h.attachShadow({mode: 'open'});
        r.innerHTML = '<style>' + css + '</style><p id="p">x</p>';
        return parseFloat(getComputedStyle(r.getElementById('p')).marginLeft);
      })
    JS
    expect(got).to eq([0, 0, 23, 11, 12])
  end

  # …and follows what decides it: a class written on a light child or a grandchild of the host, and one taken off, flip
  # the host's `:has()` and restyle and relay out its tree — the grandchild is no element anything styles, as no slot
  # takes the host's light children. (Chrome never matches the rule; Firefox matches it but re-matches on none of these.)
  it "restyles a host's tree when its :has() flips under it" do
    html = '<!DOCTYPE html><body style="margin: 0"><div id="h"><i><b></b></i></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const h = document.getElementById('h'), i = h.firstChild, b = i.firstChild;
        const r = h.attachShadow({mode: 'open'});
        r.innerHTML = '<style>:host(:has(> .f)) p { padding-left: 7px } :host(:has(.g)) p { margin-left: 23px }</style><p id="p">x</p>';
        const p = r.getElementById('p'), out = [];
        const read = () => out.push([getComputedStyle(p).paddingLeft, p.getBoundingClientRect().x].join(' '));
        read();
        i.className = 'f'; read();
        i.className = ''; read();
        b.className = 'g'; read();
        b.remove(); read();
        return out;
      })()
    JS
    expect(got).to eq(['0px 0', '7px 0', '0px 0', '0px 23', '0px 0'])
  end

  # A `:has()` beside `:host` is allowed to match the featureless host (Selectors 4 §3.2.1: a `:has()` may where its
  # compound holds another simple selector that may), and there the host's children are its shadow tree's contents,
  # with no sibling beside it (css-shadow-1 §3.2.2): `:host:has(section)` is a host whose shadow tree holds a section,
  # `:host:has(> p)` one with a top-level `p`, and neither `:has(…)` alone, `:host:has(+ p)` nor a `:has()` the
  # featureless host could only match through `:is()` / `:not()` reaches it. Chrome, but for `:not(:has(…))`, which it
  # matches (the `:not()`'s argument is no selector allowed to match the host); Firefox 162 matches none of them.
  it 'matches :host:has() against the shadow tree' do
    html = '<!DOCTYPE html><body></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [':host:has(section) p', ':host:has(section h1) p', ':has(section):host p', ':host:has(> p) p', ':host:has(> section) p',
       ':has(section) p', ':host:has(+ p) p, :host:has(~ p) p', ':host:has(:host) p', ':host:is(:has(section)) p',
       ':host:not(:has(article)) p', ':host(:has(section)) p'].map((sel) => {
        const h = document.createElement('div');
        document.body.appendChild(h);
        const r = h.attachShadow({mode: 'open'});
        r.innerHTML = '<style>' + sel + ' { margin-left: 5px }</style><p>x</p><div><section><h1></h1></section></div>';
        return getComputedStyle(r.querySelector('p')).marginLeft;
      })
    JS
    expect(got).to eq(%w[5px 5px 5px 5px 0px 0px 0px 0px 0px 0px 0px])
  end

  # …and follows what decides it, which no relative selector invalidation map records: a class, an attribute, an element
  # inserted, moved and removed anywhere in the shadow tree restyle and relay out the tree, and the host itself under a
  # `:host:has()` subject. Chrome, every figure.
  it 'restyles a shadow tree when its host\'s :host:has() flips under it' do
    html = <<~HTML
      <!DOCTYPE html><body style="margin: 0"><div id="h"><template shadowrootmode="open"><style>
        :host:has(.on) p { margin-left: 7px } :host:has(> i.top) p { padding-left: 3px } :host:has(b[data-x]) { margin-top: 5px }
      </style><p>x</p><div><span><b>b</b></span></div></template></div></body>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const h = document.getElementById('h'), r = h.shadowRoot, p = r.querySelector('p'), b = r.querySelector('b'), out = [];
        const read = () => out.push([getComputedStyle(p).marginLeft, getComputedStyle(p).paddingLeft, getComputedStyle(h).marginTop, p.getBoundingClientRect().x].join(' '));
        read();
        b.className = 'on'; read();
        b.className = ''; read();
        const i = document.createElement('i'); i.className = 'top'; r.append(i); read();
        r.querySelector('div').append(i); read();
        b.setAttribute('data-x', ''); read();
        b.remove(); read();
        r.querySelector('span').innerHTML = '<em class="on">e</em>'; read();
        return out;
      })()
    JS
    expect(got).to eq(['0px 0px 0px 0', '7px 0px 0px 7', '0px 0px 0px 0', '0px 3px 0px 0', '0px 0px 0px 0', '0px 0px 5px 0',
                       '0px 0px 0px 0', '7px 0px 0px 7'])
  end

  # Each host is matched against its own shadow tree, which nothing about it shared with another tells: four hosts of one
  # shadow sheet, a `<section>` in every other one's tree (style sharing, revalidated against the host as the tree's
  # rules are collected); one sheet the document and two shadow trees adopt, whose `:has()` anchored at a host is a
  # different match from the document (its light children) and from its own tree (the shadow tree's contents) — the
  # second figure Selectors 4's own (`:is(:host, …)` may match the featureless host), which Chrome and Firefox refuse
  # (0px); and a state moved in the tree (`:checked`), which no relative selector invalidation map records. Chrome, every
  # other figure; Firefox none of the first and last (it has no `:host:has()`).
  it 'matches :host:has() against each host\'s own shadow tree and follows its state' do
    hosts = Array.new(4) {|i|
      "<div class=h><template shadowrootmode=open><style>:host:has(section) { margin-left: 5px }</style>#{i.even? ? '<section></section>' : '<p></p>'}</template></div>"
    }.join
    html = "<!DOCTYPE html><body style=\"margin: 0\">#{hosts}<div id=z1 class=z><section></section></div><div id=z2 class=z><p></p></div>" \
           '<div id=c></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const out = [], ml = (el) => getComputedStyle(el).marginLeft;
        out.push([...document.querySelectorAll('.h')].map(ml).join(' '));
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(':is(:host, div.z):has(section) { margin-left: 5px }');
        document.adoptedStyleSheets = [sheet];
        for (const [id, inner] of [['z1', '<p></p>'], ['z2', '<section></section>']]) {
          const r = document.getElementById(id).attachShadow({mode: 'open'});
          r.adoptedStyleSheets = [sheet];
          r.innerHTML = inner + '<slot></slot>';
        }
        out.push(['z1', 'z2'].map((id) => ml(document.getElementById(id))).join(' '));
        const r = document.getElementById('c').attachShadow({mode: 'open'});
        r.innerHTML = '<style>:host:has(:checked) p { margin-left: 5px }</style><p></p><input type=checkbox>';
        const p = r.querySelector('p'), input = r.querySelector('input'), got = [ml(p)];
        input.checked = true; got.push(ml(p));
        input.checked = false; got.push(ml(p));
        out.push(got.join(' '));
        return out;
      })()
    JS
    expect(got).to eq(['5px 0px 5px 0px', '5px 5px', '0px 5px 0px'])
  end

  # A nested rule's `&` under a `:host` rule is `:is(:host)` (CSS Nesting), which may match the featureless host — so
  # `&:has()` there is a `:host:has()`, and is followed as one: its host's match moves with a class written deep in the
  # tree. Chrome and Firefox match none of it (0px throughout).
  it 'follows a nested :host rule\'s &:has() as a :host:has()' do
    html = '<!DOCTYPE html><body><div id=n><template shadowrootmode=open><style>' \
           ':host { color: red; &:has(.on) p { margin-left: 5px } }</style><p></p><div><b></b></div></template></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const r = document.getElementById('n').shadowRoot, p = r.querySelector('p'), b = r.querySelector('b');
        const got = [getComputedStyle(p).marginLeft];
        b.className = 'on'; got.push(getComputedStyle(p).marginLeft);
        b.className = ''; got.push(getComputedStyle(p).marginLeft);
        return got;
      })()
    JS
    expect(got).to eq(%w[0px 5px 0px])
  end

  # A `:host()` reading the host's POSITION or `:empty` flips on a child-list change beside or under the host, with no
  # write to the host itself: a sibling prepended (`:first-child`), appended (`:last-child`), the only light child
  # removed (`:empty`). Chrome: 40, 40, 0, then 0, 0, 40.
  it 'relays out the tree under a host whose position or emptiness changes' do
    html = '<!DOCTYPE html><body style="margin:0"><div id="w1"><div id="h1"></div></div><div id="w2"><div id="h2"></div></div>' \
           '<div id="h3"><b id="only">x</b></div></body>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const mk = (id, css) => {
          const r = document.getElementById(id).attachShadow({mode: 'open'});
          r.innerHTML = '<style>' + css + '</style><p id="p" style="margin-top:0">x</p><slot></slot>';
          return () => r.getElementById('p').getBoundingClientRect().x - document.getElementById(id).getBoundingClientRect().x;
        };
        const a = mk('h1', ':host(:first-child) p { margin-left: 40px }'), b = mk('h2', ':host(:last-child) p { margin-left: 40px }'),
              c = mk('h3', ':host(:empty) p { margin-left: 40px }');
        const out = [a(), b(), c()];
        document.getElementById('w1').prepend(document.createElement('i'));
        document.getElementById('w2').append(document.createElement('i'));
        document.getElementById('only').remove();
        return out.concat([a(), b(), c()]);
      })()
    JS
    expect(got).to eq([40, 40, 0, 0, 0, 40])
  end

  # …and the host's class written by a PARSE-TIME script after a layout read: a write kept for a rule set not collected
  # yet waited on a rebuild that was not coming, and the tree under the host kept its old padding.
  it 'relays out the tree under a host whose class a parse-time script changes' do
    script = "const h = document.getElementById('h'), r = h.attachShadow({mode: 'open'}); " \
             "r.innerHTML = '<style>:host(.x) p { padding-left: 2px } :host(.y) p { padding-right: 5px }</style><p id=a>a</p>'; " \
             "getComputedStyle(r.getElementById('a')).marginLeft; h.className = 'y'; " \
             "const s = getComputedStyle(r.getElementById('a')); window.R = [s.paddingLeft, s.paddingRight];"
    html = "<!DOCTYPE html><body><div id=\"h\" class=\"x\"></div><script>#{script}</script></body>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    expect(s.evaluate_script('window.R')).to eq(%w[0px 5px])
  end

  # `::slotted()` may be followed by a tree-abiding pseudo-element (css-scoping §3.3), as `::before` is, and by no other.
  # Chrome and Firefox.
  it 'takes a tree-abiding pseudo-element after ::slotted(), and no other' do
    html = '<!DOCTYPE html><meta charset="utf-8"><body style="font: 16px monospace"><div id="h"><b id="b" style="display: inline-block">t</b></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const root = document.getElementById('h').attachShadow({mode: 'open'}), b = document.getElementById('b');
        const after = ['before', 'after', 'marker', 'placeholder', 'file-selector-button', 'details-content', 'first-line', 'first-letter', 'selection'];
        root.innerHTML = '<style>' + after.map((name) => `::slotted(i)::${name} { color: red }`).join('') +
          '::slotted(b)::before { content: "xxx" } ::slotted(#b)::after { content: "yy" }</style><slot></slot>';
        const kept = [...root.querySelector('style').sheet.cssRules].map((r) => r.selectorText).filter((s) => s.includes('(i)'));
        return [kept, getComputedStyle(b, '::before').content, getComputedStyle(b, '::after').content, Math.round(b.offsetWidth / 9.6)];
      })()
    JS
    kept = %w[before after marker placeholder file-selector-button details-content].map {|name| "::slotted(i)::#{name}" }
    expect(got).to eq([kept, '"xxx"', '"yy"', 6])
  end
end
