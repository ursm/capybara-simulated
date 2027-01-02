require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# The shorthands the CSSOM registry had no expander for. Each was invisible to the cascade: it saw
# `transition: opacity 1s` and no `transition-duration`, so a resolved-value read of the longhand
# had to answer '' ("unknowable") rather than the value the page plainly set. Every expectation
# here is real Chrome's, read off the same declarations with `--headless --dump-dom` at 1024x768.
RSpec.describe 'shorthand expansion' do
  def session(body)
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, [body]] }
    s = simulated_session(app)          # disposed when the example ends — each owns a V8 isolate
    s.visit '/'
    s
  end

  # The custom properties the substitution cases below reference. They live on `:root` so both
  # origins see the same definitions, and `--bogus` is deliberately never defined. A method, not a
  # constant: a constant assigned inside a `describe` block lands at TOP level, where a second spec
  # file using the same name collides with it.
  def vars
    '--m: 1px 2px; --x: 5px; --b: 3px dashed blue; --rule: 2px solid red; --m2: .5px 2.0px; --plus: +20px; --one: 1.0'
  end

  # Both origins run one expander, so each case is asserted from a RULE and from a `style=`
  # attribute at once — the asymmetry between them surfaced as a different bug in five rounds.
  def both(decls, props)
    s = session(<<~HTML)
      <!DOCTYPE html>
      <html><head><style>:root { #{vars} } #r { #{decls} }</style></head>
      <body><div id="r">r</div><div id="i" style="#{decls}">i</div></body></html>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const read = id => {
          const c = getComputedStyle(document.getElementById(id));
          return #{props.inspect}.map(p => c[p]);
        };
        return [read('r'), read('i')];
      })()
    JS
    expect(got[0]).to eq(got[1])
    got[0]
  end

  it 'expands transition, including a comma-separated layer list' do
    expect(both('transition: opacity 1s', %w[transitionProperty transitionDuration transitionTimingFunction transitionDelay]))
      .to eq(['opacity', '1s', 'ease', '0s'])
    expect(both('transition: opacity 1s ease-in 0.5s, transform 2s', %w[transitionProperty transitionDuration transitionDelay]))
      .to eq(['opacity, transform', '1s, 2s', '0.5s, 0s'])
  end

  # `mask` is `background`'s twin: a layer's size follows its position after a `/`, a lone size is the pair it stands
  # for, and an image computes as `background-image` does.
  it 'expands mask into its layer longhands' do
    expect(both('mask: linear-gradient(red, blue) center / 30px no-repeat',
                %w[maskImage maskPosition maskSize maskRepeat maskOrigin maskClip maskMode maskComposite]))
      .to eq(['linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))', '50% 50%', '30px auto', 'no-repeat',
              'border-box', 'border-box', 'match-source', 'add'])
  end

  # …and a fragment-only `url()` is a reference into the document, kept as written rather than resolved against the
  # base (Chrome and Firefox alike, for `mask-image` and `background-image` both).
  it 'keeps a fragment-only url in mask and background images' do
    expect(both('mask: url(#m); background-image: url(#b)', %w[maskImage backgroundImage]))
      .to eq(['url("#m")', 'url("#b")'])
  end

  # A fill written alone takes the shape of the writing mode, and `filled` is not written (CSS Text Decoration 3 §3.1;
  # Firefox — Chrome gives it a `dot`).
  it 'computes text-emphasis with the shape a lone fill takes' do
    expect(both('text-emphasis: filled red', %w[textEmphasisStyle textEmphasis]))
      .to eq(['circle', 'circle rgb(255, 0, 0)'])
    expect(both('text-emphasis-style: dot open', %w[textEmphasisStyle])).to eq(['open dot'])
    expect(both('text-emphasis-style: open; writing-mode: vertical-rl', %w[textEmphasisStyle])).to eq(['open sesame'])
  end

  # A delay is the SECOND time of a layer, so a written delay keeps the duration before it, whatever it is: `opacity
  # 0.2s` reads back as a 0.2s duration. Chrome serializes `opacity 0s 0.2s` so — its own serialization parsing as
  # something else — which rewrote the style attribute into a different transition on the next inline write.
  it 'keeps a transition duration a delay follows' do
    s = session('<!DOCTYPE html><div id="a" style="transition: opacity 0s 0.2s"></div>')
    read = s.evaluate_script(<<~JS)
      (() => {
        const a = document.getElementById('a');
        const text = a.style.transition;
        a.style.opacity = '1';
        const c = getComputedStyle(a);
        return [text, c.transitionDuration, c.transitionDelay];
      })()
    JS
    expect(read).to eq(['opacity 0s 0.2s', '0s', '0.2s'])
  end

  it 'expands transition-behavior, the component transition-property would otherwise swallow' do
    # `transition: display .3s allow-discrete` is the popover / dialog idiom. `transition-property`
    # is a catch-all matcher, so `allow-discrete` matched nothing and the whole declaration was
    # dropped — leaving a confident `transition-duration: 0s` where the page plainly set 0.3s.
    expect(both('transition: opacity 0.3s allow-discrete',
                %w[transition transitionProperty transitionDuration transitionBehavior]))
      .to eq(['opacity 0.3s allow-discrete', 'opacity', '0.3s', 'allow-discrete'])
    expect(both('transition: display 0.3s allow-discrete, opacity 1s',
                %w[transition transitionBehavior]))
      .to eq(['display 0.3s allow-discrete, opacity 1s', 'allow-discrete, normal'])
    # `normal` is the BEHAVIOR's initial, not a property named `normal`: everything is at its
    # initial, so the shorthand reports its own "nothing set" token.
    expect(both('transition: normal', %w[transition transitionProperty transitionBehavior]))
      .to eq(['all', 'all', 'normal'])
    # The behavior serializes LAST, whichever order it was written in.
    expect(both('transition: allow-discrete 1s opacity linear 2s', %w[transition]))
      .to eq(['opacity 1s linear 2s allow-discrete'])
  end

  it 'expands animation, whose name is whatever is left over' do
    expect(both('animation: spin 2s', %w[animationName animationDuration animationIterationCount]))
      .to eq(['spin', '2s', '1'])
    expect(both('animation: spin 2s linear 1s infinite alternate both paused',
                %w[animationName animationDirection animationFillMode animationPlayState animationDelay]))
      .to eq(['spin', 'alternate', 'both', 'paused', '1s'])
  end

  it 'expands font, resetting the longhands it does not mention' do
    # Chrome computes `line-height: 2` against the 12px size, so it reports `24px`.
    expect(both('font: italic 12px/2 Arial, sans-serif', %w[fontStyle fontSize lineHeight fontFamily fontWeight]))
      .to eq(['italic', '12px', '24px', 'Arial, sans-serif', '400'])
    expect(both('font: bold 16px serif', %w[fontWeight fontSize fontFamily fontStyle lineHeight]))
      .to eq(['700', '16px', 'serif', 'normal', 'normal'])
  end

  it 'expands the grid placement shorthands' do
    expect(both('grid-area: 1 / 2 / 3 / 4', %w[gridRowStart gridColumnStart gridRowEnd gridColumnEnd]))
      .to eq(['1', '2', '3', '4'])
    expect(both('grid-row: 1 / 3', %w[gridRowStart gridRowEnd])).to eq(['1', '3'])
  end

  it 'expands the positional pair and box shorthands' do
    expect(both('gap: 10px 20px', %w[rowGap columnGap])).to eq(['10px', '20px'])
    expect(both('flex-flow: column wrap', %w[flexDirection flexWrap])).to eq(['column', 'wrap'])
    expect(both('place-items: center start', %w[alignItems justifyItems])).to eq(['center', 'start'])
    expect(both('border-radius: 4px 8px',
                %w[borderTopLeftRadius borderTopRightRadius borderBottomRightRadius borderBottomLeftRadius]))
      .to eq(['4px', '8px', '4px', '8px'])
  end

  it 'expands the column shorthands' do
    expect(both('columns: 3 100px', %w[columnCount columnWidth])).to eq(['3', '100px'])
    expect(both('column-rule: 2px dashed red', %w[columnRuleWidth columnRuleStyle columnRuleColor]))
      .to eq(['2px', 'dashed', 'rgb(255, 0, 0)'])
  end

  it 'leaves an omitted grid end at auto unless the start names a line' do
    # Chrome measured. The omitted end mirrors the start ONLY for a custom ident (a line name);
    # for an integer or a `span` it is `auto`, and `grid-column: N` is everywhere.
    expect(both('grid-column: 2', %w[gridColumnStart gridColumnEnd])).to eq(['2', 'auto'])
    expect(both('grid-area: span 2 / 3', %w[gridRowStart gridRowEnd gridColumnStart gridColumnEnd]))
      .to eq(['span 2', 'auto', '3', 'auto'])
    expect(both('grid-column: myline', %w[gridColumnStart gridColumnEnd])).to eq(['myline', 'myline'])
  end

  it 'binds an alignment modifier to the keyword it qualifies' do
    # `safe center` is ONE value, not two — Chrome gives both longhands `safe center`. And
    # `first baseline` is just `baseline`, the modifier being the default.
    expect(both('place-content: safe center', %w[alignContent justifyContent]))
      .to eq(['safe center', 'safe center'])
    expect(both('place-items: first baseline', %w[alignItems justifyItems])).to eq(['baseline', 'baseline'])
  end

  it 'fills every grid slot from a single line name' do
    # Each end mirrors the RESOLVED start, not the (absent) input slot.
    expect(both('grid-area: myarea', %w[gridRowStart gridRowEnd gridColumnStart gridColumnEnd]))
      .to eq(%w[myarea myarea myarea myarea])
  end

  it 'groups alignment modifiers before splitting the pair' do
    expect(both('place-content: safe center safe start', %w[alignContent justifyContent]))
      .to eq(['safe center', 'safe start'])
  end

  it 'cycles a shorter layer list across the layers' do
    # CSS repeats a shorter longhand list cyclically: with two durations and four properties,
    # layer 3 takes duration[1].
    expect(both('transition-property: a, b, c, d; transition-duration: 1s, 2s', %w[transitionDuration]))
      .to eq(['1s, 2s'])
    expect(both('transition: a 1s, b 2s, c 3s', %w[transitionDuration])).to eq(['1s, 2s, 3s'])
  end

  it 'handles the elliptical border-radius form' do
    # `border-radius: 50% / 20%` gives every corner a horizontal AND a vertical radius, and each
    # corner longhand carries both. Chrome measured; the plain 4-value expander wrote a literal `/`
    # into a declaration.
    expect(both('border-radius: 50% / 20%', %w[borderTopLeftRadius borderRadius]))
      .to eq(['50% 20%', '50% / 20%'])
    expect(both('border-radius: 10px 20px / 5px 8px', %w[borderTopLeftRadius borderRadius]))
      .to eq(['10px 5px', '10px 20px / 5px 8px'])
    expect(both('border-radius: 4px', %w[borderTopLeftRadius borderRadius])).to eq(['4px', '4px'])
  end

  it 'round-trips a newly registered shorthand through the style attribute' do
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const mk = () => { const d = document.createElement('div'); document.body.appendChild(d); return d; };
        const a = mk(); a.style.transition = 'opacity 1s';
        const b = mk(); b.style.animation = 'spin 2s linear infinite';
        const c = mk(); c.style.borderRadius = '50% / 20%';
        const d = mk(); d.style.gap = '10px'; d.style.color = 'red';
        return [a, b, c, d].map(e => e.getAttribute('style'));
      })()
    JS
    # The block serializer re-serializes on EVERY write, so a shorthand missing from its list has
    # the attribute exploded into longhands the first time any property is set. The engine's
    # serialization — Firefox's — gives the shortest form CSSOM asks for, `animation`'s initials left
    # out (Chrome lists every component).
    expect(got).to eq([
      'transition: opacity 1s;',
      'animation: 2s linear infinite spin;',
      'border-radius: 50% / 20%;',
      'gap: 10px; color: red;'
    ])
  end

  it 'reports the shorthand a plain element has' do
    got = both('color: black', %w[animation transition flexFlow textEmphasis placeItems columns columnRule borderRadius gap])
    # Firefox's (Chrome lists `row nowrap`), but `column-rule`'s, which it writes `3px none rgb(0, 0, 0)`: Chrome's, the
    # shortest form CSSOM asks for (measured 2026-12-26, WPT's column-rule-computed.html). `animation` is `none` and
    # `transition` is `all` — the shorthand's own "nothing set" token, not whichever component happens to be listed first.
    expect(got).to eq(['none', 'all', 'row', 'none rgb(0, 0, 0)', 'normal', 'auto',
                       '3px rgb(0, 0, 0)', '0px', 'normal'])
  end

  it 'drops a transform a browser would reject' do
    expect(both('transform: matrix(1,2,3)', %w[transform])).to eq(['none'])
  end

  it 'keeps a shorthand carrying a substitution and resolves it per element' do
    # `transition: <prop> var(--dur) <easing>` is a standard themed-CSS idiom. The parser can't
    # decompose it — a substitution resolves per ELEMENT, later — and dropping the declaration whole
    # made the element look like it had no transition at all. Chrome resolves it; so do we, at the
    # read, where the custom property is in scope.
    expect(both('transition: all var(--d, 2s) ease', %w[transitionDuration transitionProperty transition]))
      .to eq(['2s', 'all', '2s'])
  end

  it 'serializes a block more tersely than the computed value' do
    pending('the engine serializes a specified `text-emphasis: red` as `none red` (Chrome: `red`)')
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const mk = (css) => { const d = document.createElement('div'); d.setAttribute('style', css);
                              document.body.appendChild(d); d.style.color = 'red'; return d; };
        const ff = mk('flex-flow: row nowrap'), te = mk('text-emphasis: red');
        return [ff.getAttribute('style'), te.getAttribute('style'),
                getComputedStyle(ff).flexFlow, getComputedStyle(te).textEmphasis];
      })()
    JS
    # The two surfaces serialize by their own rules — the style attribute keeps only what isn't at its initial, a
    # computed `text-emphasis` lists its style — and a computed `flex-flow` is the shortest form too (Firefox; Chrome
    # `row nowrap`). One `serialize` feeds both paths.
    expect(got).to eq(['flex-flow: row; color: red;', 'text-emphasis: red; color: red;',
                       'row', 'none rgb(255, 0, 0)'])
  end

  it 'keeps a shorthand whose whole value is a substitution' do
    # `animation: var(--spin)` is the themed-CSS idiom. Every one of these groups ends in a
    # catch-all component (`animation-name`, `column-rule-color`), which swallowed the reference
    # whole: the animation NAME came back as `spin 2s linear infinite` and the duration as `0s`.
    # Failing the structural expansion keeps the shorthand, which the read re-expands per element.
    app = lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <html><head><style>
          :root { --spin: spin 2s linear infinite; --t: opacity 1s }
          @keyframes spin { from {} to {} }
        </style></head>
        <body><div id="a" style="animation: var(--spin)"></div>
          <div id="t" style="transition: var(--t)"></div></body></html>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq(['spin', '2s', '2s linear infinite spin', 'opacity', '1s'])
      (() => {
        const a = getComputedStyle(document.getElementById('a'));
        const t = getComputedStyle(document.getElementById('t'));
        return [a.animationName, a.animationDuration, a.animation, t.transitionProperty, t.transitionDuration];
      })()
    JS
  end

  # A `<time>`'s COMPUTED value is in seconds, whatever the author wrote (CSS Values 4 §7.2) —
  # Chrome reports `250ms` as `0.25s`. The everyday reader is `parseFloat(style.animationDuration)
  # * 1000`, which takes the authored `250ms` for 250 SECONDS: Discourse's modals waited that long
  # to drop their `is-animating` class, which cost its system suite 114 failures.
  it 'reports a time in seconds however it was written' do
    got = both(<<~CSS, %w[animationDuration animationDelay transitionDuration transitionDelay])
      animation: k 250ms ease 1500ms;
      transition: opacity 250ms linear 0.5s;
    CSS
    expect(got).to eq(['0.25s', '1.5s', '0.25s', '0.5s'])
  end

  it 'keeps every layer of a time list in seconds' do
    got = both('transition: opacity 250ms, width 1s, color 40ms;', %w[transitionDuration])
    expect(got).to eq(['0.25s, 1s, 0.04s'])
  end

  it 'rejects a layer list with an empty layer' do
    # A trailing comma is a malformed list; a browser drops the whole declaration rather than
    # reading a second, all-initials layer out of it.
    expect(both('transition: opacity 1s,', %w[transition transitionProperty transitionDuration]))
      .to eq(['all', 'all', '0s'])
    expect(both('animation: spin 1s,', %w[animation animationName])).to eq(['none', 'none'])
  end

  it 'reconstructs the flow-relative scroll shorthands when the block is rewritten' do
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, [<<~HTML]] }
      <!DOCTYPE html>
      <html><body>
        <div id="a" style="scroll-margin-block: 1px 3px"></div>
        <div id="b" style="scroll-padding-inline: 4px"></div>
        <div id="c" style="scroll-margin-block-start:1px; scroll-margin-top:2px; scroll-margin-block-start:3px"></div>
      </body></html>
    HTML
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const w = id => { const e = document.getElementById(id); e.style.color = 'red';
                          return e.getAttribute('style'); };
        return ['a', 'b', 'c'].map(w);
      })()
    JS
    # A shorthand missing from the block serializer's list gets exploded into longhands the first
    # time anything is written; and `group` is what lets the third case perform the CSSOM
    # logical-property-group move (the re-set `-block-start` re-appends after the physical side).
    expect(got).to eq(['scroll-margin-block: 1px 3px; color: red;',
                       'scroll-padding-inline: 4px; color: red;',
                       'scroll-margin-top: 2px; scroll-margin-block-start: 3px; color: red;'])
  end

  # CSSOM §6.7.2 ("serialize a CSS declaration block"): a shorthand is not used for longhands that have a
  # declaration of the same LOGICAL PROPERTY GROUP but the other mapping between them — so `top ... left` with an
  # `inset-block-start` in the middle stays five longhands, as margin does. This is the one place in this file
  # that does not follow Chrome, deliberately: Chrome 153 skips the guard for every group and writes
  # `inset: 1px; inset-block-start: 5px;` (and `margin: 1px; margin-block-start: 5px;`). The spec is the bar here
  # (WPT pins the margin / padding half in `cssstyledeclaration-setter-logical.html`; nothing pins inset).
  it 'keeps the longhands of a logical group whose other mapping sits between them' do
    s = session('<!DOCTYPE html><html><body><div id="a"></div></body></html>')
    serialize = ->(css) { s.evaluate_script("(() => { const d = document.getElementById('a'); d.style.cssText = #{css.to_json}; return d.style.cssText; })()") }
    expect(serialize.('top:1px; inset-block-start:5px; right:1px; bottom:1px; left:1px'))
      .to eq('top: 1px; inset-block-start: 5px; right: 1px; bottom: 1px; left: 1px;')
    expect(serialize.('margin-top:1px; margin-block-start:5px; margin-right:1px; margin-bottom:1px; margin-left:1px'))
      .to eq('margin-top: 1px; margin-block-start: 5px; margin-right: 1px; margin-bottom: 1px; margin-left: 1px;')
    # …and a declaration of the other mapping AFTER them does not interleave: the shorthand stands.
    expect(serialize.('top:1px; right:1px; bottom:1px; left:1px; inset-block-start:5px')).to eq('inset: 1px; inset-block-start: 5px;')
  end

  it 'resets the longhands a shorthand does not mention to their initial' do
    # A shorthand sets EVERY longhand it names; the omitted ones take their initial rather than
    # nothing. `text-decoration` only emitted the components actually written, which left the
    # thickness unknowable and — the visible half — let an EARLIER `text-decoration-color` survive a
    # later `text-decoration`. Chrome measured: the colour falls back to the element's own.
    expect(both('color: green; text-decoration: underline',
                %w[textDecoration textDecorationStyle textDecorationColor textDecorationThickness]))
      .to eq(['underline', 'solid', 'rgb(0, 128, 0)', 'auto'])
    expect(both('text-decoration-color: red; text-decoration: underline', %w[textDecorationColor]))
      .to eq(['rgb(0, 0, 0)'])
    expect(both('text-decoration: underline dotted blue',
                %w[textDecoration textDecorationStyle textDecorationColor textDecorationThickness]))
      .to eq(['underline dotted rgb(0, 0, 255)', 'dotted', 'rgb(0, 0, 255)', 'auto'])
    # …and a colour made of the element's own is resolved there too (Chrome, Firefox).
    expect(both('color: red; text-decoration: underline color-mix(in srgb, currentcolor, blue)', %w[textDecoration]))
      .to eq(['underline color(srgb 0.5 0 0.5)'])
  end

  # ── pending substitution (css-variables-1 §3) ───────────────────────────────
  # A shorthand carrying a `var()` can't be decomposed until it resolves, which happens per element.
  # It still OCCUPIES its longhands' slots, and the two surfaces disagree about what those slots
  # say: the specified one reports nothing for them, the computed one the resolved component.
  # Every expectation below is Chrome's, measured on the same declarations.

  it 'lets a substitution shorthand win the slots it would have won with a literal value' do
    # The shorthand is written AFTER the longhand, so it must beat it — a model that kept the
    # declaration whole under its own name left the earlier `margin-top: 9px` standing.
    expect(both('margin-top: 9px; margin: var(--m)', %w[marginTop marginRight marginBottom marginLeft]))
      .to eq(['1px', '2px', '1px', '2px'])
    # …and the reverse order leaves the later longhand alone.
    expect(both('margin: var(--m); margin-top: 9px', %w[marginTop marginLeft]))
      .to eq(['9px', '2px'])
    # Importance separates them either way.
    expect(both('margin-top: 9px !important; margin: var(--m)', %w[marginTop marginLeft]))
      .to eq(['9px', '2px'])
    expect(both('margin-top: 9px; margin: var(--m) !important', %w[marginTop marginLeft]))
      .to eq(['1px', '2px'])
  end

  it 'treats an unresolvable substitution as unset, not as an unknowable value' do
    # `var(--undefined)` with no fallback is INVALID AT COMPUTED-VALUE TIME. The declaration still
    # wins its slots — wiping the earlier `margin-top: 9px` — and then computes to the property's
    # initial. Answering '' instead ("we can't know") is the confident wrong answer in reverse:
    # a real browser knows exactly what this is.
    expect(both('margin-top: 9px; margin: var(--bogus)', %w[marginTop marginLeft])).to eq(['0px', '0px'])
    expect(both('background: var(--bogus)', %w[backgroundImage backgroundColor]))
      .to eq(['none', 'rgba(0, 0, 0, 0)'])
    # A fallback the reference DOES have is not a failure — it substitutes normally, alongside a
    # literal component.
    expect(both('padding: var(--nope, 4px) 6px', %w[paddingTop paddingRight])).to eq(['4px', '6px'])
  end

  it 'resolves a substitution per component rather than handing each the whole reference' do
    # Every one of these was reported as the whole `var(--…)` text (or, for a width, as the
    # property initial) because the box / border shorthands decomposed the reference structurally.
    expect(both('column-rule: var(--rule)', %w[columnRuleWidth columnRuleStyle columnRuleColor]))
      .to eq(['2px', 'solid', 'rgb(255, 0, 0)'])
    expect(both('border: var(--b)', %w[borderTopWidth borderTopStyle borderTopColor]))
      .to eq(['3px', 'dashed', 'rgb(0, 0, 255)'])
    expect(both('margin: 1px var(--x)', %w[marginTop marginRight])).to eq(['1px', '5px'])
  end

  # The pending slots have to cover EVERY longhand each expander can emit, and the hand-written
  # expanders keep their slot list in a table beside them. Rather than assert the table, assert what
  # it is for: a shorthand's literal value and the same value behind a `var()` must compute
  # identically — every property, not just the ones this file happened to think of. A slot the table
  # forgets shows up here as a divergent longhand.
  def substitution_equivalents
    [
      ['margin',            '1px 2px 3px 4px'],
      # Deliberately NON-canonical: a substitution's result has to be canonicalised the same way a
      # literal is (`.5px` → `0.5px`, `+20px` → `20px`), and a table of already-canonical values
      # cannot catch that.
      ['margin',            '.5px 2.0px'],
      ['padding',           '+20px .40px'],
      ['flex',              '1.0 2.50 30.0px'],
      ['padding',           '1px 2px'],
      ['inset',             '1px 2px 3px 4px'],
      ['border',            '3px dashed blue'],
      ['border-inline-start', '2px dotted green'],
      ['flex',              '2 1 30px'],
      ['background',        'url(a.png) no-repeat center / cover'],
      ['overflow',          'hidden scroll'],
      ['text-decoration',   'underline dotted blue'],
      ['font',              'italic bold 13px/1.5 serif'],
      ['transition',        'opacity 1s ease-in 0.5s'],
      ['animation',         'spin 2s linear infinite'],
      ['outline',           '2px solid red'],
      ['list-style',        'square inside none'],
      ['grid-area',         '1 / 2 / 3 / 4'],
      ['columns',           '3 40px'],
      ['column-rule',       '2px solid red'],
      ['place-items',       'center start'],
      ['border-radius',     '1px 2px 3px 4px'],
      ['gap',               '1px 2px'],
      ['flex-flow',         'column wrap'],
      ['scroll-margin',     '1px 2px 3px 4px'],
      ['text-emphasis',     'filled dot red']
    ]
  end

  it 'computes a shorthand the same whether its value is literal or behind a substitution' do
    substitution_equivalents.each do |prop, value|
      s = session(<<~HTML)
        <!DOCTYPE html>
        <html><head><style>:root { --v: #{value} } @keyframes spin { from {} to {} }</style></head>
        <body><div id="lit" style="position: absolute; #{prop}: #{value}"></div>
          <div id="sub" style="position: absolute; #{prop}: var(--v)"></div></body></html>
      HTML
      diff = s.evaluate_script(<<~JS)
        (() => {
          const a = getComputedStyle(document.getElementById('lit'));
          const b = getComputedStyle(document.getElementById('sub'));
          const out = [];
          for (let i = 0; i < a.length; i++) {
            const p = a.item(i);
            if (a.getPropertyValue(p) !== b.getPropertyValue(p)) out.push([p, a.getPropertyValue(p), b.getPropertyValue(p)]);
          }
          return out;
        })()
      JS
      expect(diff).to eq([]), "#{prop}: #{value} diverges behind var(): #{diff.inspect}"
    end
  end

  it 'reports nothing for a pending slot on the specified surface' do
    app = lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <html><head><style>:root { --m: 1px 2px }</style></head>
        <body><div id="i" style="margin: var(--m)"></div></body></html>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const st = document.getElementById('i').style;
        return [st.margin, st.marginTop, st.getPropertyValue('margin-top'), st.cssText,
                st.length, st.item(0), document.getElementById('i').getAttribute('style')];
      })()
    JS
    # The slots ARE in the block — four of them, `margin-top` first — but a pending substitution has
    # no serialization of its own, so only the shorthand reads back.
    expect(got).to eq(['var(--m)', '', '', 'margin: var(--m);', 4, 'margin-top', 'margin: var(--m)'])
  end

  it 'leaves the surviving slots unserializable once one of them is overwritten' do
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div');
        document.body.appendChild(d);
        d.style.margin = 'var(--m)';
        const before = [d.style.margin, d.style.marginTop, d.style.cssText, d.style.length];
        d.style.marginTop = '7px';
        return before.concat([d.getAttribute('style'), d.style.cssText, d.style.margin, d.style.marginLeft]);
      })()
    JS
    # Overwriting one slot leaves the other three pending on a shorthand that can no longer be
    # reconstructed, and each serializes value-less — `margin-right: ;` — as Chrome writes them
    # (measured). The block a write made is the one the style comes from, not a parse of that text.
    pending_slots = 'margin-top: 7px; margin-right: ; margin-bottom: ; margin-left: ;'
    expect(got).to eq(['var(--m)', '', 'margin: var(--m);', 4, pending_slots, pending_slots, '', ''])
  end

  it 'never lets the pending marker escape to page script' do
    # A pending slot is an INTERNAL stand-in. `propValue` guarded the ordinary route but returned
    # `allGet`'s answer straight, so a block carrying `all` handed the raw marker out — and page
    # code that copies a value forward (`b.style.marginTop = a.style.marginTop`) would have written
    # a control character into a style attribute. Chrome measured: '' for the slot, the original
    # text for the shorthand, and the substitution still resolves.
    app = lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <html><head><style>:root { --m: 1px 2px }</style></head>
        <body><div id="a" style="all: initial; margin: var(--m)"></div></body></html>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq(['', '', 'var(--m)', '1px', '2px'])
      (() => {
        const st = document.getElementById('a').style;
        const c = getComputedStyle(document.getElementById('a'));
        return [st.marginTop, st.getPropertyValue('margin-left'), st.margin, c.marginTop, c.marginRight];
      })()
    JS
  end

  it 'treats an unresolvable substitution on a LONGHAND as unset too' do
    # The shorthand form was fixed above; the longhand route still answered with the author text,
    # because an undefined `var()` collapses to '' and '' read as "a declared value". Chrome
    # computes `0px` either way (measured, rule and inline alike).
    expect(both('margin-left: var(--bogus); padding-left: var(--bogus)', %w[marginLeft paddingLeft]))
      .to eq(['0px', '0px'])
  end

  it 'keeps an empty CUSTOM property, which is a legal value' do
    # `--x: ` is a valid declaration whose value is the empty token sequence (css-variables-1 §2);
    # Chrome keeps it in the block (measured `cssText === "--x: ; color: red;"`). Dropping every
    # value-less declaration — right for a regular property — took these with it.
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] }
    s = simulated_session(app)
    s.visit '/'
    # …while a value-less REGULAR declaration is still dropped, as Chrome's own re-parse does.
    expect(s.evaluate_script(<<~JS)).to eq([2, '', 'color: red;'])
      (() => {
        const d = document.createElement('div');
        d.setAttribute('style', '--x: ; color: red');
        const a = [d.style.length, d.style.getPropertyValue('--x')];
        const e = document.createElement('div');
        e.setAttribute('style', 'margin-right: ; color: red');
        return a.concat([e.style.cssText]);
      })()
    JS
  end

  it 'lays out a substitution shorthand from the same value getComputedStyle reports' do
    # The layout pass read the cascade store directly, so it saw the pending marker as opaque text:
    # `flex: var(--f)` measured 8px per item where getComputedStyle said grow 1 / 2. ONE geometry
    # has to mean one value resolution. Chrome measured 100 / 200 across a 300px row.
    app = lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <html><head><style>:root { --f1: 1; --f2: 2; --o: hidden }</style></head>
        <body>
          <div style="display:flex; width:300px">
            <div id="i1" style="flex: var(--f1)"></div><div id="i2" style="flex: var(--f2)"></div>
          </div>
          <div id="ov" style="overflow: var(--o); width:100px; height:50px">
            <div style="height:200px"></div>
          </div>
        </body></html>
      HTML
    }
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script(<<~JS)).to eq([100, 200, '1', '2', 'hidden'])
      (() => {
        const w = id => document.getElementById(id).getBoundingClientRect().width;
        return [w('i1'), w('i2'),
                getComputedStyle(document.getElementById('i1')).flexGrow,
                getComputedStyle(document.getElementById('i2')).flexGrow,
                getComputedStyle(document.getElementById('ov')).overflow];
      })()
    JS
  end

  it 'canonicalises what a substitution produces, exactly as a literal is canonicalised' do
    # The sweep below compares the two FORMS against each other, so it cannot catch this on its own:
    # these are Chrome's own values. What a `var()` resolves to has to go through the same
    # canonicalisation the cascade applies to a literal — `.5px` → `0.5px`, `+20px` → `20px`,
    # `1.0` → `1`. Skipping it also made `+20px` fail the px-reportable regex outright, which
    # dropped the read back to the raw author text (`"var(--a)"`) for page script to see.
    expect(both('margin: var(--m2)', %w[marginTop marginRight])).to eq(['0.5px', '2px'])
    expect(both('margin: .5px 2.0px', %w[marginTop marginRight])).to eq(['0.5px', '2px'])
    expect(both('margin-left: var(--plus)', %w[marginLeft])).to eq(['20px'])
    expect(both('flex-grow: var(--one)', %w[flexGrow])).to eq(['1'])
  end

  it 'sets the axis-level name a two-sided logical border shorthand covers' do
    # `border-block-width` is itself a shorthand over the two block sides, and Chrome reports `2px`
    # for it (measured). Emitting only the per-side longhands left the axis names undeclared, so the
    # resolved-value read answered with their initial — `medium` / `none`, a confidently wrong value
    # where the honest answer was already available.
    expect(both('border-block: 2px solid red',
                %w[borderBlockWidth borderBlockStyle borderBlockStartWidth borderBlockStartStyle]))
      .to eq(['2px', 'solid', '2px', 'solid'])
  end

  it 'lets a css-wide keyword fill every longhand of a hand-expanded shorthand' do
    # Only the REGISTRY expanders knew that a lone `inherit` fills every slot; each hand-written one
    # classified it as a COMPONENT instead — `border: inherit` made it a colour and left the width at
    # `medium`, `text-decoration: inherit` the same. Chrome measured: the child takes the parent's
    # computed value for every longhand, and a keyword MIXED with other tokens is invalid, so the
    # whole declaration is dropped (`margin: inherit 1px` computes `0px`).
    s = session(<<~HTML)
      <!DOCTYPE html>
      <html><head><style>
        #p { text-decoration: underline wavy blue 3px; flex: 3 4 30px; display: flex;
             border: 3px dashed blue; overflow: hidden scroll; margin: 5px 6px }
        #k { text-decoration: inherit; flex: inherit }
        #k2 { border: inherit; overflow: inherit; margin: inherit }
        #bad { border: 1px solid inherit; margin: inherit 1px }
      </style></head>
      <body><div id="p"><div id="k"></div><div id="k2"></div></div><div id="bad"></div></body></html>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq([
      (() => {
        const C = id => getComputedStyle(document.getElementById(id));
        return [[C('k').textDecorationLine, C('k').textDecorationStyle, C('k').textDecorationThickness],
                [C('k').flexGrow, C('k').flexShrink, C('k').flexBasis],
                [C('k2').borderTopWidth, C('k2').borderTopStyle, C('k2').overflowX,
                 C('k2').marginTop, C('k2').marginRight],
                [C('bad').borderTopWidth, C('bad').marginTop]];
      })()
    JS
      ['underline', 'wavy', '3px'],
      ['3', '4', '30px'],
      ['3px', 'dashed', 'hidden', '5px', '6px'],
      ['0px', '0px']
    ])
  end

  it 'hands a custom property back exactly as written, through an indirection too' do
    # A custom property's computed value is a TOKEN SEQUENCE, not a parsed value: Chrome reports
    # `.5px`, `url(a.png)` and `10PX` verbatim (measured). Canonicalising what a substitution
    # produces is right for a regular property and wrong here, so only the INDIRECTED form
    # (`--a: var(--b)`) regressed — a design token read differently depending on how it was written.
    s = session(<<~HTML)
      <!DOCTYPE html>
      <html><head><style>
        :root { --half: .5px; --u: url(a.png); --big: 10PX }
        #c { --derived: var(--half); --lit: .5px; --du: var(--u); --lu: url(a.png); --db: var(--big) }
      </style></head><body><div id="c"></div></body></html>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq(['.5px', '.5px', 'url(a.png)', 'url(a.png)', '10PX'])
      (() => {
        const c = getComputedStyle(document.getElementById('c'));
        return ['--derived', '--lit', '--du', '--lu', '--db'].map(p => c.getPropertyValue(p));
      })()
    JS
  end

  it 'serializes an animation tersely, specified and computed' do
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.createElement('div');
        d.setAttribute('style', 'animation: spin 2s linear infinite');
        document.body.appendChild(d);
        return [getComputedStyle(d).animation, d.style.animation];
      })()
    JS
    # Both surfaces give the shortest form, the initials left out — the engine's (Firefox's)
    # serialization, as CSSOM asks; Chrome lists every component on the specified one.
    expect(got).to eq(['2s linear infinite spin', '2s linear infinite spin'])
  end
end
