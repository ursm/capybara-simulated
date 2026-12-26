# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/typed_om'

# Custom properties registered from script: `CSS.registerProperty()` (css-properties-values-api-1 §4), and what a
# registration, a script's or an `@property` rule's, gives a property — a computed value, inheritance or none, an
# interpolation. What Chrome 159 and Firefox 162 both answer, but where an example says which (measured 2026-12-26).
RSpec.describe 'Registered custom properties' do
  include TypedOMPage

  let(:session) { typed_om_session }

  before do
    session.execute_script <<~JS
      window.register = (name, syntax, initialValue, inherits = false, w = window) => w.CSS.registerProperty({name, syntax, initialValue, inherits});
      window.sheet = (css) => { document.querySelector('style').textContent += css; };
      window.at = (el, p) => getComputedStyle(el).getPropertyValue(p);
      window.paused = (el, keyframes, time) => {
        const a = el.animate(keyframes, 100);
        a.pause();
        a.currentTime = time;
        return a;
      };
      window.o = E(); window.t = o.appendChild(E());
    JS
  end

  def expect_answers(expected)
    expect(answers_of(session, expected.keys)).to eq(expected)
  end

  describe 'CSS.registerProperty()' do
    # (…`inherits` required, where the draft has it default to true, and a syntax but `*` in need of an initial value,
    # which the draft has optional)
    it 'refuses what makes no registration, a second one of the name before anything else of it' do
      session.execute_script "register('--taken', '*')"
      expect_answers(
        'name(() => CSS.registerProperty())'                                                => 'TypeError',
        'name(() => CSS.registerProperty({name: "--a"}))'                                   => 'TypeError',
        'name(() => register("a", "*"))'                                                    => 'SyntaxError',
        'name(() => register("--", "*"))'                                                   => 'SyntaxError',
        'name(() => register("--taken", "<nope>"))'                                         => 'InvalidModificationError',
        'name(() => register("--a", "<nope>", "1px"))'                                      => 'SyntaxError',
        'name(() => register("--a", "<length>"))'                                           => 'SyntaxError',
        'name(() => register("--a", "<length>", "red"))'                                    => 'SyntaxError',
        'name(() => register("--a", "<length>", "1em"))'                                    => 'SyntaxError',
        'name(() => register("--a", "<length>", "var(--b)"))'                               => 'SyntaxError',
        'name(() => register("--a", "<number>", "sibling-index()"))'                        => 'SyntaxError',
        'name(() => CSS.registerProperty({name: "--a", inherits: true}))'                   => 'none',
        'CSS.registerProperty.length'                                                       => 1
      )
    end

    it 'gives the property its computed value, its initial one, and its inheritance, as of the call' do
      session.execute_script "o.style.cssText = 'font-size: 10px; --l: 2em; --bad: red'"
      expect_answers(
        'at(o, "--l")'                                            => '2em',
        'at(t, "--l")'                                            => '2em',
        'register("--l", "<length>", "3px"); at(o, "--l")'        => '20px',
        'getComputedStyle(t).getPropertyValue("--l")'              => '3px',
        'register("--in", "<length>", "4px", true)'               => nil,
        'o.style.setProperty("--in", "1em"); at(t, "--in")'       => '10px',
        'register("--bad", "<length>", "5px"); at(o, "--bad")'    => '5px',
        't.style.width = "var(--in)"; t.offsetWidth'              => 10,
        'register("--w", "<length>", "33px"); t.style.width = "var(--w, 9px)"; t.offsetWidth' => 33,
        'register("--none", "*"); t.style.width = "var(--none, 9px)"; t.offsetWidth'          => 9,
        'o.style.cssText = "--l: 1em"; o.style.cssText'           => '--l: 1em;'
      )
    end

    it 'wins over an @property rule of the name, whichever comes first' do
      session.execute_script <<~JS
        sheet('@property --x { syntax: "<length>"; inherits: false; initial-value: 1px }');
      JS
      expect_answers(
        'at(t, "--x")'                                            => '1px',
        'register("--x", "<length>", "2px"); at(t, "--x")'        => '2px',
        'register("--y", "<length>", "3px"); sheet("@property --y { syntax: \"<length>\"; inherits: false; initial-value: 4px }"); at(t, "--y")' => '3px'
      )
    end

    it "is one of its document's alone, whose viewport its initial value goes by" do
      session.execute_script <<~JS
        window.f = document.body.appendChild(document.createElement('iframe'));
        f.style.width = '200px';
        register('--v', '<length>', '10vw');
        window.inFrame = () => f.contentWindow.getComputedStyle(f.contentDocument.body).getPropertyValue('--v');
      JS
      expect_answers(
        'inFrame()'                                                                                          => '',
        'register("--v", "<length>", "10vw", false, f.contentWindow); inFrame()'                             => '20px',
        'f.style.width = "300px"; inFrame()'                                                                 => '30px',
        'f.contentDocument.open(); f.contentDocument.write("<body>y"); f.contentDocument.close(); inFrame()' => '30px'
      )
    end

    it 'starts afresh in the next page' do
      session.execute_script "register('--v', '<length>', '1px')"
      session.visit '/'
      expect(session.evaluate_script("getComputedStyle(document.body).getPropertyValue('--v')")).to eq('')
      expect(session.evaluate_script("CSS.registerProperty({name: '--v', syntax: '*', inherits: true}) === undefined")).to be(true)
    end

    it 'has a style query and `supports()` see it' do
      session.execute_script <<~JS
        sheet('@container style(--q: 16px) { #q { color: rgb(1, 2, 3) } }');
        t.id = 'q';
        o.style.setProperty('--q', '1em');
      JS
      expect_answers(
        'at(t, "color")'                                              => 'rgb(0, 0, 0)',
        'register("--q", "<length>", "1px"); at(t, "color")'          => 'rgb(1, 2, 3)',
        'CSS.supports("--q", "red")'                                  => true
      )
    end
  end

  describe '@property' do
    # (…a rule with no `inherits`, no `syntax`, or no initial value its syntax needs registers nothing: both browsers',
    # where the draft gives each a default)
    it 'registers nothing of an incomplete rule, and nothing in a shadow tree' do
      session.execute_script <<~JS
        sheet(`@property --no-inherits { syntax: "<length>"; initial-value: 1px }
               @property --no-syntax { inherits: false; initial-value: 1px }
               @property --no-initial { syntax: "<length>"; inherits: false }
               @property --sibling { syntax: "<number>"; inherits: false; initial-value: sibling-index() }
               @property --whole { syntax: "<length>"; inherits: false; initial-value: 1px }`);
        const root = E().attachShadow({mode: 'open'});
        root.innerHTML = '<style>@property --shadow { syntax: "<length>"; inherits: false; initial-value: 1px }</style>';
      JS
      expect_answers(
        'at(t, "--no-inherits")' => '',
        'at(t, "--no-syntax")'   => '',
        'at(t, "--no-initial")'  => '',
        'at(t, "--sibling")'     => '',
        'at(t, "--shadow")'      => '',
        'at(t, "--whole")'       => '1px'
      )
    end

    it 'has its syntax as the string it is' do
      session.execute_script %q(sheet('@property --x { syntax: "<length> | a"; inherits: false; initial-value: 1px }'))
      expect(session.evaluate_script('document.styleSheets[0].cssRules[0].syntax')).to eq('<length> | a')
    end
  end

  describe 'in the Typed OM' do
    # (css-typed-om-1 §6.2, by its syntax: Chrome's; Firefox answers every one a CSSStyleValue of the whole text)
    it "reads a computed value as its syntax's, a list's items apart, and a declared one as it is written" do
      session.execute_script <<~JS
        window.c = t.computedStyleMap();
        const registrations = {
          '--length': ['<length>', '1px'], '--sum': ['<length-percentage>', 'calc(1px + 10%)'], '--ident': ['<custom-ident>', 'foo'],
          '--color': ['<color>', 'red'], '--image': ['<image>', 'url(http://a.test/b.png)'], '--transform': ['<transform-list>', 'scale(2) rotate(1deg)'],
          '--lengths': ['<length>+', '1px 2px'], '--any': ['*', 'a b']
        };
        for (const name in registrations) register(name, ...registrations[name]);
        t.style.setProperty('--length', '2em');
      JS
      expect_answers(
        'c.get("--length")'                   => 'UnitValue 32px',
        't.attributeStyleMap.get("--length")' => 'UnparsedValue 2em',
        'c.get("--sum")'                      => 'MathSum calc(10% + 1px)',
        'c.get("--ident")'                    => 'KeywordValue foo',
        'c.get("--color")'                    => 'Style rgb(255, 0, 0)',
        'c.get("--image")'                    => 'ImageValue url("http://a.test/b.png")',
        'c.get("--transform")'                => 'Style scale(2) rotate(1deg)',
        'c.getAll("--lengths")'               => ['UnitValue 1px', 'UnitValue 2px'],
        'c.get("--any")'                      => 'UnparsedValue a b',
        'c.has("--length")'                   => true
      )
    end

    # (Both browsers' for an item no object says but a colour)
    it 'reads a list of what no object says as one value' do
      session.execute_script <<~JS
        register('--urls', '<url>#', 'url(http://a.test/a), url(http://a.test/b)');
        register('--strings', '<string>+', '"a" "b"');
        register('--images', '<image>#', 'url(http://a.test/a), linear-gradient(red, blue)');
        register('--pictures', '<image>#', 'url(http://a.test/a), url(http://a.test/b)');
        register('--colors', '<color>#', 'red, blue');
        window.c = t.computedStyleMap();
      JS
      expect_answers(
        'c.getAll("--urls").length'     => 1,
        'c.getAll("--strings")'         => ['Style "a" "b"'],
        'c.getAll("--images").length'   => 1,
        'c.getAll("--pictures").length' => 2,
        'c.getAll("--colors").length'   => 2
      )
    end

    # (…Chrome's, where Firefox takes any: a custom property's grammar is `<declaration-value>`, which none but an
    # unparsed value matches — while a CSS-wide keyword is every property's, Firefox's)
    it 'writes no typed value but an unparsed one or a CSS-wide keyword' do
      session.execute_script "window.m = t.attributeStyleMap; register('--l', '<length>', '1px')"
      expect_answers(
        'm.set("--l", CSS.px(5))'                                                       => '! TypeError',
        'm.set("--unregistered", CSS.px(5))'                                            => '! TypeError',
        'm.set("--l", new CSSKeywordValue("foo"))'                                      => '! TypeError',
        'm.set("--l", new CSSUnparsedValue(["5px"])); at(t, "--l")'                     => '5px',
        'm.set("--l", "6px"); at(t, "--l")'                                             => '6px',
        'm.set("--l", new CSSKeywordValue("initial")); at(t, "--l")'                    => '1px'
      )
    end
  end

  describe 'animated' do
    before { session.execute_script "for (const n of ['--n', '--m', '--k']) register(n, '<number>', '0')" }

    it 'interpolates by the syntax, and a transition too, where one names it' do
      session.execute_script <<~JS
        register('--l', '<length>', '10px');
        sheet('#named { transition: --l 100s linear -50s } #all { transition: all 100s linear -50s }');
        window.named = E('--l: 10px'); named.id = 'named';
        window.all = E('--l: 10px'); all.id = 'all';
      JS
      expect_answers(
        'at(named, "--l") + at(all, "--l")'                       => '10px10px',
        'named.style.setProperty("--l", "20px"); at(named, "--l")' => '15px',
        'all.style.setProperty("--l", "20px"); at(all, "--l")'     => '20px',
        'all.getAnimations().length'                              => 0,
        'paused(t, {"--l": ["1em", "20px"]}, 50); at(t, "--l")'   => '18px'
      )
    end

    it 'applies as of the registration to keyframes there already' do
      session.execute_script "window.a = paused(t, {'--late': ['10px', '20px']}, 50)"
      expect_answers(
        'at(t, "--late")'                                             => '20px',
        'register("--late", "<length>", "1px"); at(t, "--late")'      => '15px'
      )
    end

    # (…the property as the other animations leave it: Chrome's, as Web Animations §5.3.3 "compute a property value" has
    # it of the underlying style; Firefox has a registered property's of the style before them, 100)
    it "follows another animation's property a keyframe refers to" do
      session.execute_script "t.style.setProperty('--s', '100'); paused(t, {'--n': ['var(--s)', 'var(--m)']}, 25); window.b = paused(t, {'--m': ['200', '300']}, 25)"
      expect_answers(
        'at(t, "--n")'                      => '131.25',
        'b.currentTime = 75; at(t, "--n")'  => '143.75',
        'b.cancel(); at(t, "--n")'          => '75'
      )
    end

    it 'follows one that is not registered, and one through others' do
      expect_answers(
        'paused(t, {width: ["var(--u)", "100px"]}, 50); paused(t, {"--u": ["10px", "20px"]}, 75); at(t, "width")' => '60px',
        'paused(t, {"--n": ["var(--m)", "var(--m)"]}, 25); paused(t, {"--m": ["var(--k)", "var(--k)"]}, 25); paused(t, {"--k": ["0", "100"]}, 50); at(t, "--n")' => '50'
      )
    end

    it 'has no value of keyframes that refer to each other' do
      expect_answers(
        'paused(t, {"--n": ["calc(var(--m) + 1)", "calc(var(--m) + 1)"]}, 25); paused(t, {"--m": ["calc(var(--n) + 1)", "calc(var(--n) + 1)"]}, 25); at(t, "--n")' => '0',
        'at(t, "--m")' => '0'
      )
    end

    it 'has none of one that comes back to its property through what the element declares' do
      session.execute_script "t.style.cssText = '--m: calc(var(--n) * 10); --u: var(--k)'"
      expect_answers(
        'paused(t, {"--n": ["calc(var(--m) + 1)", "calc(var(--m) + 1)"]}, 25); at(t, "--n")' => '0',
        'at(t, "--n") + at(t, "--m")'                                                        => '00',
        'paused(t, {"--k": ["calc(var(--u) + 1)", "calc(var(--u) + 1)"]}, 25); at(t, "--k")' => '0',
        'at(t, "--k")'                                                                       => '0'
      )
    end

    it 'takes for a reference back none that does not show: a fallback unused, an animation that has not begun, one replaced' do
      expect_answers(
        't.style.setProperty("--u", "7"); paused(t, {"--n": ["var(--u, var(--n))", "var(--u, var(--n))"]}, 50); at(t, "--n")' => '7',
        't.style.setProperty("--m", "3"); paused(t, {"--m": ["var(--k)", "var(--k)"]}, 0).effect.updateTiming({delay: 50}); paused(t, {"--k": ["var(--m)", "var(--m)"]}, 25); at(t, "--k")' => '3',
        'register("--i", "<number>", "0"); register("--j", "<number>", "0"); paused(t, {"--i": ["var(--j)", "var(--j)"]}, 25); paused(t, {"--i": ["5", "5"]}, 25); paused(t, {"--j": ["var(--i)", "var(--i)"]}, 25); at(t, "--j")' => '5'
      )
    end

    it 'follows a chain of them however long' do
      session.execute_script <<~JS
        for (let i = 0; i <= 20; i++) register('--c' + i, '<number>', '0');
        for (let i = 0; i < 20; i++) paused(t, {['--c' + i]: [`var(--c${i + 1})`, `var(--c${i + 1})`]}, 25);
        window.last = paused(t, {'--c20': ['0', '100']}, 50);
      JS
      expect_answers(
        'at(t, "--c0")'                          => '50',
        'last.currentTime = 75; at(t, "--c0")'   => '75'
      )
    end

    it 'follows one in a shorthand' do
      session.execute_script "register('--l', '<length>', '0px'); paused(t, {margin: ['var(--l)', '8px']}, 50); window.l = paused(t, {'--l': ['6px', '10px']}, 0)"
      expect_answers(
        'at(t, "margin-left")'                          => '7px',
        'l.currentTime = 50; at(t, "margin-left")'      => '8px'
      )
    end

    # (…Chrome's, as it is; Firefox has the attribute's as of the animation's start)
    it 'takes an attribute as it is' do
      session.execute_script "t.setAttribute('data-n', '6'); paused(t, {'--n': ['attr(data-n type(<number>), 1)', '8']}, 50)"
      expect_answers(
        'at(t, "--n")'                                        => '7',
        't.setAttribute("data-n", "2"); at(t, "--n")'         => '5'
      )
    end

    # (…a parent's style that changes under a paused animation: Chrome's, Firefox keeping what it was)
    it "inherits the parent's value, an animated one too" do
      session.execute_script "o.style.setProperty('--n', '10'); paused(t, {'--n': ['inherit', '30']}, 50)"
      expect_answers(
        'at(t, "--n")'                                          => '20',
        'o.style.setProperty("--n", "20"); at(t, "--n")'        => '25',
        'paused(o, {"--n": ["10", "20"]}, 50); at(t, "--n")'    => '22.5'
      )
    end
  end

  # (…what they are computed from, its element's style, is made anew each time the pseudo-element is styled)
  it "computes the keyframes of a pseudo-element that refer beyond its style no more often than others" do
    session.execute_script <<~JS
      sheet('@keyframes px { to { translate: 9px } } @keyframes rem { to { translate: 1rem } } .px::before, .rem::before { content: "" }');
      sheet('.px::before { animation: px 9s infinite } .rem::before { animation: rem 9s infinite }');
      window.styled = (name) => {
        o.innerHTML = `<p class="${name}">x</p>`.repeat(80);
        at(o, 'width');
      };
      window.flushes = () => { for (let i = 0; i < 10; i++) { o.style.width = `${i}px`; at(o, 'width'); } };
    JS
    cost = lambda {|name|
      session.execute_script 'styled(arguments[0])', name
      Array.new(3) {
        began = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
        session.execute_script 'flushes()'
        Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - began
      }.min
    }
    expect(cost.('rem')).to be < cost.('px') * 10
  end

  # css-images-4 §2.6: both browsers take images in `light-dark()`.
  it 'takes light-dark() of images' do
    expect(session.evaluate_script("CSS.supports('background-image', 'light-dark(url(a.png), none)')")).to be(true)
    expect(session.evaluate_script("at(E('background-image: light-dark(url(http://a.test/a.png), url(b.png))'), 'background-image')")).to eq('url("http://a.test/a.png")')
  end
end
