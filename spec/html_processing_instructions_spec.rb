# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `<?target data?>` in an HTML page is a processing instruction (HTML §13.2.5.72-77), where it was a comment: of a name that
# starts with an ASCII letter or `_` and holds letters, digits, `-` and `_` alone, and not `xml` or `xml-stylesheet`. Chrome 159
# has every answer here; Firefox 162 makes none in HTML, and a comment of each (`?php echo 1; ?`).
RSpec.describe 'Processing instructions in HTML' do
  def page(body)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [body]] })
    session.visit '/'
    session
  end

  # Each child of `#t`: its type, its name and its data.
  def children(markup)
    page("<!DOCTYPE html><div id=t>#{markup}</div>").evaluate_script(<<~JS)
      [...document.getElementById('t').childNodes].map((n) => [n.nodeType, n.nodeName, n.data ?? null])
    JS
  end

  it 'makes one of a target and its data, ended by `?>` or `>`' do
    expect(children('<?php echo $x; ?><?marker name="a"><?_a-b_1?>')).to eq([
      [7, 'php', 'echo $x; '],
      [7, 'marker', 'name="a"'],
      [7, '_a-b_1', '']
    ])
    expect(children('<?php $a->b ?>')).to eq([[7, 'php', '$a-'], [3, '#text', 'b ?>']])
  end

  it 'leaves what has no such target a comment' do
    markup = '<?xml version="1.0"?><?xml-stylesheet href="a"?><?= 1 ?><? x ?><?1a?><?a:b?>'
    expect(children(markup).map(&:first)).to eq([8] * 6)
  end

  it 'puts one where a comment would go: ahead of the doctype, in a table, in an SVG' do
    session = page('<?a 1?><!DOCTYPE html><table id=t><?b 2?><tr><td></table><svg id=s><?c 3?></svg>')
    expect(session.evaluate_script(<<~JS)).to eq(['CSS1Compat', 7, 'a', 'b', 'c', '<?c 3?>'])
      [document.compatMode, document.firstChild.nodeType, document.firstChild.target, document.getElementById('t').firstChild.target,
       document.getElementById('s').firstChild.target, document.getElementById('s').innerHTML]
    JS
  end

  it 'is made by innerHTML and DOMParser, and written back as it was' do
    session = page('<!DOCTYPE html><div id=t></div>')
    expect(session.evaluate_script(<<~JS)).to eq(['<?x y="1"?>', '1', 'x', "a\ufffdb"])
      (() => {
        const t = document.getElementById('t');
        t.innerHTML = '<?x y="1">';
        const parsed = new DOMParser().parseFromString('<body><?x a\\0b>', 'text/html').body.firstChild;
        return [t.innerHTML, t.firstChild.getAttribute('y'), parsed.target, parsed.data];
      })()
    JS
  end

  it 'is no element or text to a selector or a reader of the page' do
    session = page('<!DOCTYPE html><p id=e><?x y?></p><p id=f><?x y?><b>b</b></p>')
    expect(session.evaluate_script(<<~JS)).to eq([true, true, 'b', 1])
      [document.getElementById('e').matches(':empty'), document.querySelector('b').matches(':only-child'),
       document.getElementById('f').textContent, document.getElementById('f').children.length]
    JS
    expect(session.find('#f').text).to eq('b')
  end

  it 'is what a sanitizer of setHTML takes out, or keeps where it is told to' do
    session = page('<!DOCTYPE html><div id=t></div>')
    expect(session.evaluate_script(<<~JS)).to eq(['a', '<?x y?>a', '<?x y?>a<?z ?>', 'a'])
      (() => {
        const t = document.getElementById('t'), markup = '<?x y?>a<?z?>', out = [];
        t.setHTML(markup); out.push(t.innerHTML);
        t.setHTML(markup, {sanitizer: {processingInstructions: ['x']}}); out.push(t.innerHTML);
        t.setHTMLUnsafe(markup); out.push(t.innerHTML);
        t.setHTMLUnsafe(markup, {sanitizer: {processingInstructions: []}}); out.push(t.innerHTML);
        return out;
      })()
    JS
  end
end
