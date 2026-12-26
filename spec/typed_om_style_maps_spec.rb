# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/typed_om'

# The property maps of the CSS Typed OM (css-typed-om-1 §3): `element.computedStyleMap()`, `element.attributeStyleMap` and a
# style rule's `styleMap`. What Chrome 159 and Firefox 162 both answer, but where an example says which of the two parts
# from the draft (measured 2026-12-26).
RSpec.describe 'CSS Typed OM property maps' do
  include TypedOMPage

  let(:session) { typed_om_session }

  def expect_answers(expected)
    expect(answers_of(session, expected.keys)).to eq(expected)
  end

  describe 'computedStyleMap()' do
    it 'has the computed values, not the used ones' do
      session.execute_script "window.c = E('width: 50%; height: 2em; color: var(--q, red); --z: 1; background-image: url(a.png)').computedStyleMap()"
      expect_answers(
        'c.get("width")'            => 'UnitValue 50%',
        'c.get("height")'           => 'UnitValue 32px',
        'c.get("inline-size")'      => 'UnitValue 50%',
        'c.get("min-width")'        => 'KeywordValue auto',
        'c.get("line-height")'      => 'KeywordValue normal',
        'c.get("font-weight")'      => 'UnitValue 400',
        'c.get("color")'            => 'Style rgb(255, 0, 0)',
        'c.get("margin")'           => 'Style 0px',
        'c.get("background-image")' => 'ImageValue url("http://www.example.com/a.png")',
        'c.get("--z")'              => 'UnparsedValue 1',
        'c.get("--nope")'           => nil,
        'c.get("nope")'             => '! TypeError',
        'c.has("width")'            => true,
        'c.set'                     => nil
      )
    end

    it 'is iterated by its longhands, the custom properties last, and follows the element' do
      session.execute_script "window.e = E('--b: 1; --a: 2'); window.c = e.computedStyleMap()"
      expect_answers(
        '[...c.keys()].slice(0, 2)'                                        => %w[accent-color align-content],
        '[...c.keys()].slice(-2)'                                          => %w[--a --b],
        '[...c.keys()].includes("margin")'                                 => false,
        'c.size === [...c].length'                                         => true,
        'e.style.width = "3px"; c.get("width")'                            => 'UnitValue 3px',
        'c === e.computedStyleMap()'                                       => true,
        'e.style.display = "none"; c.get("width")'                         => 'UnitValue 3px',
        'e.remove(); c.size'                                               => 0,
        'c.get("width")'                                                   => nil
      )
    end
  end

  describe 'attributeStyleMap' do
    it 'reads the declarations as they are written' do
      session.execute_script "window.m = E('margin: var(--x); width: 1px; transition-duration: 1s, 2s').attributeStyleMap"
      expect_answers(
        'm.get("width")'                                         => 'UnitValue 1px',
        'm.getAll("transition-duration")'                        => ['UnitValue 1s', 'UnitValue 2s'],
        # (…both browsers': the draft has a CSSUnparsedValue for any value with a `var()`)
        'm.get("margin")'                                        => 'Style var(--x)',
        'm.get("margin-top")'                                    => 'Style ',
        'm.get("height")'                                        => nil,
        'm.size'                                                 => 6,
        '[...m.keys()].join()'                                   => 'margin-top,margin-right,margin-bottom,margin-left,width,transition-duration',
        'E("margin-top: 1px").attributeStyleMap.get("margin")'   => nil
      )
    end

    it 'sets a property from a value or its text' do
      session.execute_script "window.e = E('height: 2px; width: 1px !important'); window.m = e.attributeStyleMap"
      expect_answers(
        'm.set("width", CSS.px(3)); e.getAttribute("style")'                                          => 'height: 2px; width: 3px;',
        'm.set("width", "4em"); e.style.width'                                                        => '4em',
        'm.set("width", new CSSUnparsedValue(["1px ", new CSSVariableReferenceValue("--y")])); m.get("width")' => 'UnparsedValue 1px var(--y)',
        # (…one out of the property's range in a `calc()`, which clamps it)
        'm.set("width", CSS.px(-1)); e.style.width'                                                   => 'calc(-1px)',
        'm.set("transform", new CSSTransformValue([new CSSRotate(CSS.deg(5))])); e.style.transform'   => 'rotate(5deg)',
        'm.set("width", 5)'                                                                           => '! TypeError',
        'm.set("width", CSS.px(1), CSS.px(2))'                                                        => '! TypeError',
        'm.set("width", CSS.px(1).mul(CSS.px(2)))'                                                    => '! TypeError',
        'm.set("color", CSSStyleValue.parse("background-color", "red"))'                              => '! TypeError',
        'm.set("--x", "")'                                                                            => '! TypeError',
        'm.set("list-style-image", CSSStyleValue.parse("background-image", "url(a.png)")); e.style.listStyleImage' => 'url("a.png")',
        'm.set("lemon", "1px")'                                                                       => '! TypeError'
      )
    end

    it 'appends to a list, and to nothing else' do
      session.execute_script "window.e = E('transition-duration: 1s'); window.m = e.attributeStyleMap"
      expect_answers(
        'm.append("transition-duration", CSS.s(3), "4s"); e.style.transitionDuration' => '1s, 3s, 4s',
        'm.append("transition-duration", "var(--x)")'                                 => '! TypeError',
        'm.append("transition-duration", "inherit")'                                  => '! TypeError',
        'm.append("width", CSS.px(3))'                                                => '! TypeError',
        'm.append("transition", "width 1s")'                                          => '! TypeError',
        'm.append("--x", "1")'                                                        => '! TypeError'
      )
    end

    it 'deletes and clears, an attribute left empty' do
      session.execute_script "window.e = E('height: 1px; width: 2px'); window.m = e.attributeStyleMap"
      expect_answers(
        'm.delete("height"); e.getAttribute("style")'                 => 'width: 2px;',
        'm.clear(); e.getAttribute("style")'                          => '',
        'var n = E(); n.removeAttribute("style"); n.attributeStyleMap.clear(); n.getAttribute("style")' => ''
      )
    end

    # (…a set of what is there already told nobody: Firefox's, as `el.style` has it; Chrome makes a record)
    it 'makes one mutation record for a change' do
      session.execute_script "window.e = E(); window.o = new MutationObserver(() => {}); o.observe(e, {attributes: true})"
      expect_answers(
        'e.attributeStyleMap.set("width", "1px"); o.takeRecords().length' => 1,
        'e.attributeStyleMap.set("width", CSS.px(1)); o.takeRecords().length' => 0,
        'e.attributeStyleMap.delete("height"); o.takeRecords().length' => 0
      )
    end

    # (…Web IDL's pair iterator, and Firefox's: Chrome walks the properties as they were)
    it 'is iterated as it is, not as it was' do
      expect_answers(
        "var e = E('height: 1px; width: 2px'), seen = []; e.attributeStyleMap.forEach((v, k) => { seen.push(k); e.style.removeProperty('width'); }); seen" => %w[height]
      )
    end

    it 'takes a value of another realm' do
      expect_answers(
        "var f = document.body.appendChild(document.createElement('iframe')).contentWindow, e = E(); e.attributeStyleMap.set('width', f.CSS.px(3)); e.style.width" => '3px',
        "f.document.createElement('p').attributeStyleMap instanceof f.StylePropertyMap" => true
      )
    end
  end

  it 'reads and writes a style rule by its styleMap' do
    session.execute_script "window.r = document.styleSheets[0].cssRules[document.styleSheets[0].insertRule('p { width: 10px; color: red !important }')]"
    expect_answers(
      'r.styleMap.get("width")'                       => 'UnitValue 10px',
      'r.styleMap.set("width", CSS.px(5)); r.cssText' => 'p { width: 5px; color: red !important; }',
      'r.styleMap.set("color", "blue"); r.cssText'    => 'p { width: 5px; color: blue; }',
      'r.styleMap === r.styleMap'                     => true
    )
  end

  it 'computes nothing in a document that has no window' do
    expect_answers(
      'var m = new DOMParser().parseFromString("<p style=width:1px>", "text/html").querySelector("p").computedStyleMap(); m.size' => 0,
      'm.get("width")'                                                                                                          => nil,
      '[...m].length'                                                                                                           => 0
    )
  end

  # (…the draft's [Exposed], and Firefox's; Chrome's worker has neither)
  it 'has the read-only map alone in a worker' do
    session.execute_script(<<~JS)
      const source = 'postMessage([typeof StylePropertyMapReadOnly, typeof StylePropertyMap].join())';
      new Worker(URL.createObjectURL(new Blob([source]))).onmessage = (e) => { document.body.dataset.got = e.data; };
    JS
    session.assert_selector 'body[data-got="function,undefined"]'
  end
end
