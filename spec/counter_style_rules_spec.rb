# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `@counter-style` (CSS Counter Styles 3 §3): what a marker and a `counter()` write in a style the page defines. Every width is
# of 20px Liberation Sans, where a digit is 11.1 wide, a capital W 18.9 and a marker's `. ` as wide as a digit, and each figure is
# Chrome 159's and Firefox 162's alike (measured 2026-12-26), but where the example names them.
RSpec.describe '@counter-style rules' do
  # …each list's markers, as how far they move the item's text, and each counter's width.
  def written(css, value, session: nil)
    s = session || simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] }).tap {|page| page.visit '/' }
      <!DOCTYPE html><meta charset="utf-8">
      <style>body { margin: 0; font: 20px "Liberation Sans" } ol { margin: 0; padding: 0; list-style-position: inside }</style>
      <style>#{css} li { list-style-type: N } span::before { content: counter(k, N) }</style>
      <ol><li value="#{value}">k</li></ol><p style="margin: 0; counter-reset: k #{value}"><span></span></p>
    HTML
    s.evaluate_script(<<~JS)
      (() => {
        const range = document.createRange(), item = document.querySelector('li');
        range.selectNodeContents(item.firstChild);
        return [range.getBoundingClientRect().x, document.querySelector('span').getBoundingClientRect().width].map((x) => Math.round(x * 10) / 10);
      })()
    JS
  end

  def expect_written(cases)
    got = cases.map {|css, value, _| written(css, value) }
    got.zip(cases).each do |figures, (css, value, expected)|
      expect(figures).to match([be_within(0.11).of(expected[0]), be_within(0.11).of(expected[1])]), "#{css} of #{value}: #{figures}, not #{expected}"
    end
  end

  # The symbol is a character of the font, not the triangle either browser draws (Chrome 21.2 for the marker, Firefox 17.6): what
  # counts is that it is the one of the style extended, and not a digit.
  it 'extends a disclosure style' do
    base = written('@counter-style M { system: extends decimal } li { list-style-type: disclosure-open !important }', 1).first
    expect(written('@counter-style N { system: extends disclosure-open }', 1).first).to eq(base)
    expect(base).not_to be_within(1).of(22.2)
  end

  it 'writes a value by the system of its style' do
    expect_written(
      [
        ['@counter-style N { system: cyclic; symbols: A BB CCC }', 2, [37.8, 26.7]],
        ['@counter-style N { system: cyclic; symbols: A BB CCC }', 0, [54.5, 43.3]],
        ['@counter-style N { system: fixed -2; symbols: A B C }', 0, [25.6, 14.5]],
        ['@counter-style N { system: fixed -2; symbols: A B C }', 1, [22.2, 11.1]],
        ['@counter-style N { system: symbolic; symbols: A BB }', 4, [64.5, 53.4]],
        ['@counter-style N { system: additive; additive-symbols: 5 V, 1 I, 0 Z }', 7, [35.6, 24.5]],
        ['@counter-style N { system: numeric; symbols: "0" "1" "2"; negative: "(" ")" }', -5, [46.7, 35.6]],
        ['@counter-style N { symbols: "*" }', 3, [34.5, 23.4]]
      ]
    )
  end

  it 'pads, wraps and bounds what it writes, and falls back outside its range' do
    expect_written(
      [
        ['@counter-style N { system: extends decimal; pad: 5 "0"; negative: "--" "++" }', -5, [58.9, 47.8]],
        ['@counter-style N { system: extends decimal; range: 1 2, 4 5; fallback: upper-roman }', 3, [27.8, 16.7]],
        ['@counter-style N { system: extends M; suffix: "!" } @counter-style M { system: fixed; symbols: A; prefix: "<<"; suffix: ">>" }', 1, [42.3, 13.3]],
        ['@counter-style N { system: fixed; symbols: A; fallback: M } @counter-style M { system: fixed; symbols: B; fallback: N }', 2, [22.2, 11.1]]
      ]
    )
  end

  it 'has a style that extends itself, or none there is, extend decimal' do
    expect_written(
      [
        ['@counter-style N { system: extends N; prefix: "p" }', 3, [33.4, 11.1]],
        ['@counter-style N { system: extends nosuch; prefix: "p" }', 3, [33.4, 11.1]]
      ]
    )
  end

  it 'takes the last valid rule of a name, by its layer, and one of a predefined name' do
    expect_written(
      [
        ['@layer a { @counter-style N { system: cyclic; symbols: WWWW } } @counter-style N { system: cyclic; symbols: Q } @layer a { @counter-style N { system: cyclic; symbols: RRR } }', 1, [26.7, 15.6]],
        ['@counter-style N { system: cyclic; symbols: Q } @counter-style N { system: numeric; symbols: WWWW }', 1, [26.7, 15.6]],
        ['@counter-style lower-alpha { system: cyclic; symbols: Q } @counter-style N { system: extends lower-alpha }', 1, [26.7, 15.6]],
        ['@counter-style n { system: cyclic; symbols: WWWW }', 1, [22.2, 11.1]],
        ['@media print { @counter-style N { system: cyclic; symbols: WWWW } }', 1, [22.2, 11.1]]
      ]
    )
  end

  # Chrome's limit; Firefox writes longer ones. (§2: a UA may stop at 60 characters or more)
  it 'falls back for a representation too long to write' do
    expect_written(
      [
        ['@counter-style N { system: extends decimal; pad: 130 "0" }', 1, [22.2, 11.1]],
        ['@counter-style N { system: additive; additive-symbols: 10 X, 1 I }', 1205, [55.6, 44.5]]
      ]
    )
  end

  it 'writes the markers and the counters again as a script changes a rule' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>body { margin: 0; font: 20px "Liberation Sans" } ol { margin: 0; padding: 0; list-style: N inside } span::before { content: counter(k, N) }</style>
      <style id="rules">@counter-style N { system: cyclic; symbols: Q } @counter-style O { system: cyclic; symbols: CC }</style>
      <ol><li>k</li></ol><p style="margin: 0; counter-reset: k 1"><span></span></p>
    HTML
    s.visit '/'
    steps = [
      ['',                                                                         26.7, 15.6],
      ['rules.sheet.cssRules[0].symbols = "BBB"',                                  51.1, 40.0],
      ['rules.sheet.cssRules[0].name = "P"',                                       22.2, 11.1],
      ['rules.sheet.cssRules[1].name = "N"',                                       40.0, 28.9],
      ['rules.sheet.deleteRule(1)',                                                22.2, 11.1],
      ['rules.sheet.insertRule("@counter-style N { system: cyclic; symbols: Q }")', 26.7, 15.6],
      ['rules.disabled = true',                                                    22.2, 11.1]
    ]
    steps.each do |script, marker, counter|
      s.execute_script script
      expect(written('', 1, session: s)).to match([be_within(0.11).of(marker), be_within(0.11).of(counter)]), script
    end
  end

  # §3: the names are tree-scoped — Chrome's figures (26.7 for the page's Q, 51.1 for the tree's BBB); Firefox has a shadow tree
  # define none.
  it 'looks a name up in the tree of the element, then in the trees round it' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        body { margin: 0; font: 20px "Liberation Sans" }
        @counter-style N { system: cyclic; symbols: Q }
        ol { margin: 0; padding: 0; list-style: N inside }
      </style>
      <div id="own"></div><div id="outer"></div><div id="slotting"><ol><li>k</li></ol></div>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const list = '<style>ol { margin: 0; padding: 0; list-style: N inside }</style><ol><li>k</li></ol>';
        const rule = '<style>@counter-style N { system: cyclic; symbols: BBB }</style>';
        const fill = (id, html) => { const root = document.getElementById(id).attachShadow({mode: 'open'}); root.innerHTML = html; return root; };
        const items = [fill('own', rule + list), fill('outer', list)].map((root) => root.querySelector('li'));
        fill('slotting', rule + '<slot></slot>');
        return [...items, document.querySelector('#slotting li')].map((item) => {
          const range = document.createRange();
          range.selectNodeContents(item.firstChild);
          return range.getBoundingClientRect().x;
        });
      })()
    JS
    expect(got).to match([be_within(0.11).of(51.1), be_within(0.11).of(26.7), be_within(0.11).of(26.7)])
  end

  # …and one a rule of another tree writes, in that rule's: a `::slotted()` one's and a `:host` one's are the shadow tree's, what
  # they give a box inherits among them. (Chrome's figures, Q 15.6 and BBBB 53.4 wide.)
  it 'looks a name up in the tree of the rule that writes it' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        body { margin: 0; font: 20px "Liberation Sans" }
        @counter-style N { system: cyclic; symbols: Q; suffix: '' }
        b, #host { display: block; width: max-content; font-weight: normal }
        #page { list-style: N inside }
      </style>
      <div id="slotting"><b></b></div><div id="host"></div><div id="within"><li><i>k</i></li></div><div id="page"></div>
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const fill = (id, css, html) => {
          const root = document.getElementById(id).attachShadow({mode: 'open'});
          root.innerHTML = `<style>@counter-style N { system: cyclic; symbols: BBBB; suffix: '' } ${css}</style>${html}`;
          return root;
        };
        fill('slotting', '::slotted(b)::before { content: counter(c, N) }', '<slot></slot>');
        fill('host', ':host::after { content: counter(c, N) }', '');
        fill('within', ':host { list-style: N inside }', '<slot></slot>');
        const page = fill('page', '', '<li><i>k</i></li>');
        return [
          document.querySelector('#slotting b').getBoundingClientRect().width,
          document.getElementById('host').getBoundingClientRect().width,
          document.querySelector('#within i').getBoundingClientRect().x,
          page.querySelector('i').getBoundingClientRect().x
        ];
      })()
    JS
    expect(got).to match([be_within(0.11).of(53.4), be_within(0.11).of(53.4), be_within(0.11).of(53.4), be_within(0.11).of(15.6)])
  end

  # …an inherited one's stays the tree it was declared in (CSS Shadow 1 §3.5), whatever keyword has it inherited. (Q 15.6 and BBBB
  # 53.4 wide: Chrome; Firefox has the page's Q for them all.)
  it 'looks an inherited name up in the tree of the rule it comes from' do
    rules = {
      'li { list-style: inherit }'                                                            => 15.6,
      'li { list-style: unset }'                                                              => 15.6,
      'li { list-style: revert }'                                                             => 15.6,
      'li { list-style: N inside }'                                                           => 53.4,
      '@layer a { li { list-style: N inside } } @layer b { li { list-style: revert-layer } }' => 53.4,
      'li { color: red !important; list-style: inherit } li { list-style: N inside }'         => 53.4,
      'li { list-style: inherit } @starting-style { li { list-style: N inside } }'            => 15.6
    }
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        body { margin: 0; font: 20px "Liberation Sans"; list-style: N inside }
        @counter-style N { system: cyclic; symbols: Q; suffix: '' }
      </style>
      #{rules.keys.map {|rule| "<div title=\"#{rule}\"></div>" }.join}
    HTML
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [...document.querySelectorAll('div')].map((host) => {
        const root = host.attachShadow({mode: 'open'});
        root.innerHTML = `<style>@counter-style N { system: cyclic; symbols: BBBB; suffix: '' } ${host.title}</style><li><i>k</i></li>`;
        return root.querySelector('i').getBoundingClientRect().x;
      })
    JS
    expect(got).to match(rules.values.map {|x| be_within(0.11).of(x) })
  end

  # §3.1.4's bound on what a style writes is of its symbols, not their characters (Chrome 159 and Firefox 162 write the 16).
  it 'writes a representation of many characters' do
    expect(written('@counter-style N { system: symbolic; symbols: abcdefgh; suffix: "" }', 16).last).to be > 1000
  end
end
