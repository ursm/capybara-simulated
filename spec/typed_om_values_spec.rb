# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/typed_om'

# The values of the CSS Typed OM (css-typed-om-1 §4, §5, §6): CSSStyleValue and what inherits it, made by a page's scripts
# or parsed from text. What Chrome 159 and Firefox 162 both answer, but where an example says which of the two parts from
# the draft (measured 2026-12-26).
RSpec.describe 'CSS Typed OM values' do
  include TypedOMPage

  let(:session) { typed_om_session }

  def expect_answers(expected)
    expect(answers_of(session, expected.keys)).to eq(expected)
  end

  describe 'a numeric value' do
    it 'is made by a factory of its unit, or by the constructor' do
      expect_answers(
        'CSS.px(1)'                         => 'UnitValue 1px',
        'CSS.percent(5)'                    => 'UnitValue 5%',
        'CSS.number(0.1 + 0.2)'             => 'UnitValue 0.3',
        'CSS.Hz(1).unit'                    => 'hz',
        'CSS.Q(3).unit'                     => 'q',
        'new CSSUnitValue(1, "x")'          => 'UnitValue 1x',
        'new CSSUnitValue(1, "lemon")'      => '! TypeError',
        'CSS.px(NaN)'                       => '! TypeError',
        'CSS.px.name + CSS.px.length'       => 'px1',
        'CSS.px(1e16)'                      => 'UnitValue 1e+16px',
        'CSS.px(1.5e300)'                   => 'UnitValue 1.5e+300px'
      )
    end

    # (…Chrome's: Firefox keeps the unit as it was written, and takes no `x` for `dppx`)
    it 'has its unit in lower case' do
      expect_answers(
        'new CSSUnitValue(1, "PX").unit' => 'px',
        'CSS.dppx(1).to("x")'            => 'UnitValue 1x'
      )
    end

    it 'adds, multiplies and compares, in one unit or as a math value' do
      expect_answers(
        'CSS.px(1).add(2)'                             => '! TypeError',
        'CSS.px(1).add(CSS.px(2))'                     => 'UnitValue 3px',
        'CSS.px(1).add(CSS.em(2))'                     => 'MathSum calc(1px + 2em)',
        'CSS.px(5).sub(CSS.em(2), CSS.px(3))'          => 'MathSum calc(5px + -2em + -3px)',
        'CSS.px(5).mul(2)'                             => 'UnitValue 10px',
        'CSS.px(5).mul(2, CSS.em(3))'                  => 'MathProduct calc(5px * 2 * 3em)',
        'CSS.px(5).div(2)'                             => 'UnitValue 2.5px',
        'CSS.px(5).div(0)'                             => '! RangeError',
        'CSS.px(5).min(CSS.px(2), CSS.px(9))'          => 'UnitValue 2px',
        'CSS.px(5).max(CSS.em(2))'                     => 'MathMax max(5px, 2em)',
        'CSS.px(1).equals(CSS.px(1), CSS.px(1))'       => true,
        'CSS.px(1).equals(CSS.px(1), CSS.em(1))'       => false,
        'JSON.stringify(CSS.px(1).div(CSS.s(1)).type())' => '{"length":1,"time":-1}'
      )
    end

    it 'converts to a unit of its kind, and a sum to the units asked for' do
      expect_answers(
        'CSS.px(96).to("in").value'                               => 1,
        'CSS.px(1).to("em")'                                      => '! TypeError',
        'CSS.px(1).to("lemon")'                                   => '! SyntaxError',
        'new CSSMathSum(CSS.px(1), CSS.em(2), CSS.in(1)).toSum()' => 'MathSum calc(2em + 97px)',
        'new CSSMathSum(CSS.px(1), CSS.em(2)).toSum("px")'        => '! TypeError'
      )
    end

    it 'is written with the parentheses its nesting needs' do
      expect_answers(
        'new CSSMathNegate(CSS.px(1))'                                         => 'MathNegate calc(-1px)',
        'new CSSMathInvert(CSS.px(2))'                                         => 'MathInvert calc(1 / 2px)',
        'new CSSMathClamp(CSS.px(1), CSS.em(2), CSS.px(3))'                    => 'MathClamp clamp(1px, 2em, 3px)',
        'new CSSMathProduct(2, CSS.px(1), new CSSMathInvert(3))'               => 'MathProduct calc(2 * 1px / 3)',
        'new CSSMathSum(CSS.px(1), new CSSMathNegate(CSS.em(2)))'              => 'MathSum calc(1px - 2em)',
        'new CSSMathSum(CSS.px(1), new CSSMathSum(CSS.em(1), CSS.px(2)))'      => 'MathSum calc(1px + (1em + 2px))',
        'new CSSMathMin(CSS.px(1), new CSSMathSum(CSS.em(1), CSS.px(2)))'      => 'MathMin min(1px, 1em + 2px)',
        'new CSSMathSum()'                                                     => '! SyntaxError'
      )
    end

    it 'is parsed from text' do
      expect_answers(
        'CSSNumericValue.parse("10PX")'                    => 'UnitValue 10px',
        'CSSNumericValue.parse("calc(1px + 1in)")'         => 'MathSum calc(97px)',
        'CSSNumericValue.parse("calc(1px / 2em)")'         => 'MathProduct calc(1px / 2em)',
        'CSSNumericValue.parse("min(1px, 2em)")'           => 'MathMin min(1px, 2em)',
        'CSSNumericValue.parse("calc(NaN)")'               => 'MathSum calc(NaN)',
        'CSSNumericValue.parse("calc(1em + (1em + 1px))")' => 'MathSum calc(2em + 1px)',
        'CSSNumericValue.parse("calc(1px + 1)")'           => '! SyntaxError',
        'CSSNumericValue.parse("1px 2px")'                 => '! SyntaxError',
        'CSSNumericValue.parse("")'                        => '! SyntaxError'
      )
    end
  end

  describe 'a value parsed for a property' do
    it 'is of the interface its kind has' do
      expect_answers(
        'CSSStyleValue.parse("width", "AUTO")'                  => 'KeywordValue auto',
        'CSSStyleValue.parse("WIDTH", "1px")'                   => 'UnitValue 1px',
        'CSSStyleValue.parse("color", "currentColor")'          => 'KeywordValue currentcolor',
        'CSSStyleValue.parse("color", "rgb(1, 2, 3)")'          => 'Style rgb(1, 2, 3)',
        'CSSStyleValue.parse("margin", "1px")'                  => 'Style 1px',
        'CSSStyleValue.parse("transform", "translate(1px)")'    => 'TransformValue translate(1px, 0px)',
        'CSSStyleValue.parse("width", "var(--x)")'              => 'UnparsedValue var(--x)',
        'CSSStyleValue.parse("--x", " a ")'                     => 'UnparsedValue a',
        'CSSStyleValue.parse("z-index", "1.5")'                 => '! TypeError',
        'CSSStyleValue.parse("width", "1px !important")'        => '! TypeError',
        'CSSStyleValue.parse("lemon", "x")'                     => '! TypeError'
      )
    end

    # (…and where one of its items has no object of its own, the list is one value: both browsers', the draft having an
    # object for each)
    it 'is a list where the property is a list' do
      expect_answers(
        'CSSStyleValue.parseAll("transition-duration", "1s, 2s")'                        => ['UnitValue 1s', 'UnitValue 2s'],
        'CSSStyleValue.parse("transition-duration", "1s, 2s")'                           => 'UnitValue 1s',
        'CSSStyleValue.parseAll("background-image", "url(a.png), none")'                 => ['ImageValue url("a.png")', 'KeywordValue none'],
        'CSSStyleValue.parseAll("background-image", "none, linear-gradient(red, blue)")' => ['Style none, linear-gradient(red, blue)'],
        'CSSStyleValue.parseAll("transition-timing-function", "steps(2), ease")'         => ['Style steps(2), ease'],
        'CSSStyleValue.parseAll("transition-property", "width, height")'                 => ['Style width, height']
      )
    end

    # (…a logical corner's radius and a `border-image-repeat`: Chrome 159's and WPT logical.html's, where Firefox 162 has a plain
    # one and the draft nothing yet)
    it 'is of its interface for a logical corner too' do
      expect_answers(
        'CSSStyleValue.parse("border-start-end-radius", "1px")' => 'UnitValue 1px',
        'CSSStyleValue.parse("border-image-repeat", "round")'   => 'KeywordValue round',
        '(document.body.attributeStyleMap.set("border-start-end-radius", CSS.px(3)), document.body.computedStyleMap().get("border-start-end-radius"))' => 'UnitValue 3px'
      )
    end

    it 'is plain where the property takes more than a value and a keyword' do
      expect_answers(
        'CSSStyleValue.parse("background-position-x", "10%")' => 'Style 10%',
        'CSSStyleValue.parse("text-emphasis-style", "dot")'   => 'Style dot',
        'CSSStyleValue.parse("zoom", "2")'                    => 'Style 2',

        'CSSStyleValue.parse("background-clip", "border-area text")' => 'Style border-area text',
        'CSSStyleValue.parse("contain-intrinsic-width", "auto 10px")' => 'Style auto 10px',
        'CSSStyleValue.parse("contain-intrinsic-width", "auto none")' => 'Style auto none'
      )
    end

    # (…a legacy alias the property it stands for: CSS Cascade's and Chrome's, where Firefox makes a shorthand of it)
    it 'is what the property an alias names has' do
      expect_answers('CSSStyleValue.parse("-webkit-transform", "scale(2)")' => 'TransformValue scale(2, 2)')
    end

    # (…an empty custom property Firefox's, and css-variables' `<declaration-value>?`: a TypeError in Chrome, and WPT)
    it 'can be an empty custom property' do
      expect_answers('CSSStyleValue.parse("--x", "")' => 'UnparsedValue ', 'CSSStyleValue.parse("width", "")' => '! TypeError')
    end
  end

  describe 'an unparsed value' do
    it 'is a list of its text and its references, by index' do
      expect_answers(
        'new CSSUnparsedValue([new CSSVariableReferenceValue("--x", new CSSUnparsedValue([" a"]))])' => 'UnparsedValue var(--x, a)',
        'new CSSVariableReferenceValue("x")'                                                         => '! TypeError',
        'var u = new CSSUnparsedValue(["a"]); u[1] = "z"; u.length'                                  => 2,
        'u[5] = "x"'                                                                                 => '! RangeError',
        '[...u.entries()].join(";")'                                                                 => '0,a;1,z'
      )
    end

    # (…Chrome's, where Firefox runs them together)
    it 'keeps two strings apart that would run together into one token' do
      expect_answers(
        'new CSSUnparsedValue(["a", "b"])'                                     => 'UnparsedValue a/**/b',
        'new CSSUnparsedValue(["1", "px"])'                                    => 'UnparsedValue 1/**/px',
        'new CSSUnparsedValue(["a", new CSSVariableReferenceValue("--x")])'    => 'UnparsedValue a/**/var(--x)'
      )
    end

    it 'joins the others as they are' do
      expect_answers(
        'new CSSUnparsedValue(["a", " b"])'      => 'UnparsedValue a b',
        'new CSSUnparsedValue(["a", ""])'        => 'UnparsedValue a',
        'new CSSUnparsedValue(["(a)", "b"])'     => 'UnparsedValue (a)b',
        'new CSSUnparsedValue(["|", "|"])'       => 'UnparsedValue ||'
      )
    end
  end

  describe 'a transform value' do
    it 'is written as its components, and a scale of the plane as its two factors' do
      expect_answers(
        'new CSSTranslate(CSS.px(1), CSS.percent(2))'                                       => 'Translate translate(1px, 2%)',
        'new CSSTranslate(CSS.px(1), CSS.px(2), CSS.px(0))'                                 => 'Translate translate3d(1px, 2px, 0px)',
        'new CSSRotate(1, 0, 0, CSS.deg(90))'                                               => 'Rotate rotate3d(1, 0, 0, 90deg)',
        'new CSSScale(2, 2)'                                                                => 'Scale scale(2, 2)',
        'new CSSMatrixComponent(new DOMMatrix([1, 2, 3, 4, 5, 6]))'                         => 'MatrixComponent matrix(1, 2, 3, 4, 5, 6)',
        'new CSSTransformValue([])'                                                         => '! TypeError',
        'var t = new CSSTransformValue([new CSSScale(1, 2), new CSSRotate(CSS.deg(5))]); t' => 'TransformValue scale(1, 2) rotate(5deg)',
        't[0].x = 5; String(t[0])'                                                          => 'scale(5, 2)',
        't[0].x = CSS.px(1)'                                                                => '! TypeError',
        't[3] = t[0]'                                                                       => '! RangeError',
        'String(new CSSTransformValue([new CSSScale(2, 2)]).toMatrix())'                    => 'matrix(2, 0, 0, 2, 0, 0)',
        'name(() => new CSSTranslate(CSS.em(1), CSS.px(1)).toMatrix())'                     => 'TypeError'
      )
    end

    # (…both browsers', where the draft has a 3D component's matrix 3D whatever it is)
    it 'comes to a 2D matrix where its matrix is one' do
      expect_answers(
        'String(new CSSTranslate(CSS.px(1), CSS.px(1), CSS.px(0)).toMatrix())'                                    => 'matrix(1, 0, 0, 1, 1, 1)',
        'new CSSTranslate(CSS.px(1), CSS.px(1), CSS.px(0)).is2D'                                                  => false,
        'new CSSTransformValue([new CSSRotate(0, 0, 1, CSS.deg(90))]).toMatrix().is2D'                            => true,
        'var by = (z) => new CSSTranslate(CSS.px(1), CSS.px(1), CSS.px(z)); new CSSTransformValue([by(3), by(-3)]).toMatrix().is2D' => false
      )
    end

    it 'writes a matrix as the component has it, flat or not' do
      expect_answers(
        'var solid = new DOMMatrix([1, 2, 3, 4, 5, 6]).translate(0, 0, 5); new CSSMatrixComponent(solid, {is2D: true})' => 'MatrixComponent matrix(1, 2, 3, 4, 5, 6)',
        'new CSSMatrixComponent(new DOMMatrix([1, 2, 3, 4, 5, 6]), {is2D: false})'                                    => 'MatrixComponent matrix3d(1, 2, 0, 0, 3, 4, 0, 0, 0, 0, 1, 0, 5, 6, 0, 1)'
      )
    end

    # (…a negative perspective in a `calc()` and a skew's second angle of 0 left out: the draft's and Chrome's)
    it 'follows the draft in a perspective and a skew' do
      expect_answers(
        'new CSSPerspective(CSS.px(-1))'          => 'Perspective perspective(calc(-1px))',
        'new CSSSkew(CSS.deg(1), CSS.deg(0))'     => 'Skew skew(1deg)'
      )
    end
  end

  it 'reads nothing a page put on the prototypes of its lists and records' do
    session.execute_script <<~JS
      Object.defineProperty(Object.prototype, 'length', {get() { return 7; }, configurable: true});
      Array.prototype[2] = 'z';
    JS
    expect_answers(
      'JSON.stringify(CSS.px(1).type())'              => '{"length":1}',
      'new CSSUnparsedValue(["a", "b"])[2]'           => nil,
      'new CSSMathSum(1, 2).values[2]'                => nil
    )
  end

  it 'sets the times of an animation' do
    expect_answers(
      'var a = E().animate([], {duration: 1000}); a.currentTime = CSS.ms(5); a.currentTime' => 5,
      'a.startTime = CSS.s(1); a.startTime'                                                 => 1000,
      'a.currentTime = CSS.percent(5)'                                                      => '! TypeError',
      'a.effect.updateTiming({duration: CSS.ms(9)})'                                        => '! TypeError'
    )
  end

  # The interfaces are the draft's `[Exposed=(Window, Worker, …)]`: Firefox's list; Chrome's worker has the numeric values
  # and a few others alone.
  it 'has the values in a worker, with nothing of them that parses CSS' do
    session.execute_script(<<~JS)
      const source = `postMessage([typeof CSSUnitValue, typeof CSSTransformValue, typeof CSS,
        String(new CSSUnitValue(1, 'px').add(new CSSUnitValue(1, 'em'))), Object.getOwnPropertyNames(CSSStyleValue).join()])`;
      new Worker(URL.createObjectURL(new Blob([source]))).onmessage = (e) => { document.body.dataset.got = JSON.stringify(e.data); };
    JS
    session.assert_selector 'body[data-got]'
    expect(JSON.parse(session.find('body')['data-got'])).to eq(['function', 'function', 'undefined', 'calc(1px + 1em)', 'length,name,prototype'])
  end
end
