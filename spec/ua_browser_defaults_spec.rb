# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What `getComputedStyle` answers of an element no page has styled, where Chrome 159 and Firefox 162 give one figure: each
# one here is both's.
RSpec.describe 'UA stylesheet: the defaults Chrome and Firefox share' do
  def page(markup, doctype: '<!DOCTYPE html>')
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["#{doctype}<meta charset=utf-8>#{markup}"]] })
    s.visit '/'
    s
  end

  def computed(session, selector, property, pseudo = nil)
    session.evaluate_script("getComputedStyle(document.querySelector(#{selector.to_json}), #{pseudo.to_json})[#{property.to_json}]")
  end

  it 'gives an element its own' do
    s = page(<<~HTML)
      <marquee id=m>x</marquee><marquee id=mu direction=up>x</marquee><select multiple id=l><option>a</select><nobr>a<wbr>b</nobr>
      <table bordercolor=red border><tr><td id=c>x</table><table bordercolor=red><tr><td id=d>x</table>
      <ruby>a<rt id=rt>b</rt></ruby><div style="user-select:none"><dialog>x</dialog></div>
    HTML
    s.execute_script("document.querySelector('dialog').showModal()")
    got = {
      ['html', 'viewTransitionName']      => 'root',
      ['body', 'viewTransitionName']      => 'none',
      ['#m', 'textWrapMode']              => 'nowrap',
      ['#mu', 'textWrapMode']             => 'wrap',
      ['#l', 'overflowClipMargin']        => '0px',
      ['wbr', 'whiteSpace']               => 'nowrap',
      ['#c', 'borderTopColor']            => 'rgb(255, 0, 0)',
      ['#d', 'borderTopColor']            => 'rgb(0, 0, 0)',
      ['#rt', 'fontSize']                 => '8px',
      ['dialog', 'userSelect']            => 'text'
    }
    expect(got.to_h {|(selector, property), _| [[selector, property], computed(s, selector, property)] }).to eq(got)
  end

  it "colours a cell's border by its table's bordercolor, as the attributes change" do
    s = page('<table><tbody><tr><td>x</table><style>.own { border-color: green }</style>')
    colors = ['bordercolor=red', 'border=1', 'border=0', 'rules=all', 'bordercolor=blue'].map {|attribute|
      s.execute_script("document.querySelector('table').setAttribute(...#{attribute.split('=').to_json})")
      computed(s, 'td', 'borderTopColor')
    }
    expect(colors).to eq(['rgb(0, 0, 0)', 'rgb(255, 0, 0)', 'rgb(0, 0, 0)', 'rgb(255, 0, 0)', 'rgb(0, 0, 255)'])
    s.execute_script("document.querySelector('td').className = 'own'")
    expect(computed(s, 'td', 'borderTopColor')).to eq('rgb(0, 128, 0)')
  end

  it "gives a control's pseudo-elements theirs" do
    s = page('<input type=file><input id=i placeholder=x><textarea placeholder=x></textarea>')
    expect([
      computed(s, 'input', 'appearance', '::file-selector-button'),
      computed(s, 'input', 'userSelect', '::file-selector-button'),
      computed(s, '#i', 'pointerEvents', '::placeholder'),
      computed(s, '#i', 'whiteSpace', '::placeholder'),
      computed(s, 'textarea', 'pointerEvents', '::placeholder'),
      computed(s, 'textarea', 'whiteSpace', '::placeholder')
    ]).to eq(%w[auto none none pre none pre-wrap])
  end

  # (…HTML §15.5.4's quirk: an image button is as it is in no-quirks mode)
  it 'sizes a text field by its border box in quirks mode' do
    markup = '<input id=t><textarea id=a></textarea><input type=image id=i>'
    sizing = "[t, a, i].map((e) => getComputedStyle(e).boxSizing)"
    expect(page(markup, doctype: '').evaluate_script(sizing)).to eq(%w[border-box border-box content-box])
    expect(page(markup).evaluate_script(sizing)).to eq(%w[content-box content-box content-box])
  end

  # (…but its font size, which `font-size: math` scales by the depth: the style engine has no such value)
  it "gives MathML the math-* properties of MathML Core's sheet" do
    s = page(<<~HTML)
      <math><msup><mi>a</mi><mi>b</mi></msup><msub><mi>a</mi><mi>b</mi></msub><msubsup><mi>a</mi><mi>b</mi><mi>c</mi></msubsup>
      <mfrac><mi>a</mi><mi>b</mi></mfrac><mroot><mi>a</mi><mi>b</mi></mroot><mmultiscripts><mi>a</mi><mi>b</mi></mmultiscripts></math>
      <math display=block></math>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq(
      [...document.querySelectorAll('math > *')].map((e) => [e.localName, ...[...e.children].map((c) => {
        const s = getComputedStyle(c);
        return s.mathDepth + ' ' + s.mathStyle + ' ' + s.mathShift;
      })])
    JS
      [
        ['msup', '0 compact normal', '1 compact normal'],
        ['msub', '0 compact normal', '1 compact compact'],
        ['msubsup', '0 compact normal', '1 compact compact', '1 compact normal'],
        ['mfrac', '1 compact normal', '1 compact compact'],
        ['mroot', '0 compact compact', '2 compact compact'],
        ['mmultiscripts', '0 compact normal', '1 compact compact']
      ]
    )
    expect(s.evaluate_script("[...document.querySelectorAll('math')].map((e) => getComputedStyle(e).mathStyle + ' ' + getComputedStyle(e).fontFamily)")).to eq(['compact math', 'normal math'])
    expect(computed(s, 'mfrac', 'paddingLeft')).to eq('1px')
  end

  # …and MathML's presentational attributes are hints: over that sheet, under the page's.
  it "gives MathML what its presentational attributes say" do
    s = page(<<~HTML)
      <style>.own { color: green; math-depth: 7 }</style>
      <math display=block displaystyle=false scriptlevel=2></math>
      <math><mfrac displaystyle=true><mstyle scriptlevel="+1"><mi>a</mi></mstyle><mi displaystyle=TRUE scriptlevel="-1">b</mi></mfrac>
      <mover accent=true><mi mathcolor=red mathbackground=lime mathsize=30px>a</mi><mi class=own mathcolor=red scriptlevel=1>b</mi></mover>
      <mrow scriptlevel=" 2" displaystyle=x mathsize=big mathcolor=nope></mrow></math>
    HTML
    expect(s.evaluate_script(<<~JS)).to eq(
      [...document.querySelectorAll('math, math *')].map((e) => {
        const s = getComputedStyle(e);
        return [e.localName, s.mathDepth, s.mathStyle, s.mathShift, s.color, s.backgroundColor].join(' ').replaceAll('rgba(0, 0, 0, 0)', '-').replaceAll('rgb(0, 0, 0)', '-');
      })
    JS
      [
        'math 2 compact normal - -',
        'math 0 compact normal - -',
        'mfrac 0 normal normal - -',
        'mstyle 1 compact normal - -',
        'mi 1 compact normal - -',
        'mi -1 normal compact - -',
        'mover 0 compact normal - -',
        'mi 0 compact compact rgb(255, 0, 0) rgb(0, 255, 0)',
        'mi 7 compact normal rgb(0, 128, 0) -',
        'mrow 0 compact normal - -'
      ]
    )
    expect(computed(s, '[mathsize="30px"]', 'fontSize')).to eq('30px')
    expect(computed(s, '[mathsize=big]', 'fontSize')).to eq('16px')
    s.execute_script("document.querySelector('mrow').setAttribute('scriptlevel', '3')")
    expect(computed(s, 'mrow', 'mathDepth')).to eq('3')
  end

  # A length is written in six significant digits, whatever is before its point.
  it 'writes a length in six significant digits' do
    s = page('<div id=d></div>')
    written = %w[6.6666667px 33.3333333px 1234.5678px -1234.5678px 123456.7px 99999.99px].map {|length|
      s.evaluate_script("(d.style.marginLeft = #{length.to_json}, getComputedStyle(d).marginLeft)")
    }
    expect(written).to eq(%w[6.66667px 33.3333px 1234.57px -1234.57px 123457px 100000px])
  end

  # `fit-content(<length>)` is a grid track's alone: CSS Sizing 4 has it a size too, in no browser yet.
  it 'takes fit-content() as no size' do
    s = page('')
    expect(s.evaluate_script(<<~JS)).to eq([false, false, true, true])
      [CSS.supports('width', 'fit-content(100px)'), CSS.supports('min-height', 'fit-content(1em)'),
       CSS.supports('width', 'fit-content'), CSS.supports('grid-template-columns', 'fit-content(100px)')]
    JS
  end

  # An element in no flat tree has no style (CSSOM §7.2): a host's child no slot takes, what a slot holds beside what it is
  # assigned, and the children of a control or a media element, whose tree is the browser's own.
  it 'answers no style of an element in no flat tree' do
    s = page('<input id=i><textarea id=t></textarea><video id=v></video><audio id=a></audio><select id=s></select><div id=h><b id=un>x<u id=in>y</u></b><b slot=q id=sl>z</b></div>')
    expect(s.evaluate_script(<<~JS)).to eq(['', '', '', '', 'inline', '', '', 'inline', ''])
      (() => {
        const children = [i, t, v, a, s].map((e) => e.appendChild(document.createElement('span')));
        const root = h.attachShadow({mode: 'open'});
        root.innerHTML = '<slot name=q><i>f</i></slot>';
        return [...children, un, document.getElementById('in'), sl, root.querySelector('i')].map((e) => getComputedStyle(e).display);
      })()
    JS
  end

  # …and what is in a control, a void element or a column has no box, nor an option of a drop-down select — which is
  # displayed all the same to a test, as WebDriver has it.
  it 'answers checkVisibility() false of the content of a control or a void element' do
    s = page('<select id=d><optgroup label=g><option id=o>a</option></optgroup></select><select id=l multiple><option id=p>b</option></select>')
    hosts = %w[input textarea select img br wbr col progress canvas button div]
    expect(s.evaluate_script(<<~JS)).to eq(%w[button div])
      #{hosts.to_json}.filter((name) => {
        const host = document.body.appendChild(document.createElement(name)), child = host.appendChild(document.createElement('span'));
        return child.checkVisibility();
      })
    JS
    expect(s.evaluate_script('[o, o.parentNode, p].map((e) => e.checkVisibility())')).to eq([false, false, true])
    expect(s).to have_css('#o', visible: true)
  end
end
