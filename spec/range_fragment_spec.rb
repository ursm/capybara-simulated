require 'capybara/simulated'
require_relative 'support/session_teardown'

# Range's tree-building members as DOM and DOM Parsing say. createContextualFragment parses in the context of its start
# node — a Text's parent element (a `<table>`'s text: `<tr>` makes a tbody, Chrome 155 and Firefox `TBODY`), an HTML
# document's `html` element as a body, an XML document's by the XML parser. surroundContents empties its new parent child
# by child, a mutation record each, as Chrome 159 (from the first) and Firefox 162 (from the last) do, where DOM's "replace
# all with null within newParent" queues one of them all.
RSpec.describe 'Range fragments' do
  it 'parses in the start node’s context and empties the new parent child by child' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const t = document.body.appendChild(document.createElement('table'));
        const r = document.createRange();
        r.setStart(t.appendChild(document.createTextNode('a')), 0);
        const inTable = r.createContextualFragment('<tr><td>x</td></tr>').firstChild.nodeName;
        const r2 = document.createRange();
        r2.setStart(document.documentElement, 0);
        const inRoot = r2.createContextualFragment('<p>y</p>').firstChild.nodeName;
        const p = document.body.appendChild(document.createElement('p'));
        p.append('a', 'b');
        const mo = new MutationObserver(() => {});
        mo.observe(p, {childList: true});
        const r3 = document.createRange();
        r3.selectNodeContents(document.body.appendChild(document.createElement('i')));
        r3.surroundContents(p);
        return [inTable, inRoot, mo.takeRecords().map((x) => x.removedNodes[0].data)];
      })()
    JS
    expect(got).to eq(['TBODY', 'P', %w[a b]])
  end

  # …and in an XML document by the XML fragment parsing algorithm (Chrome): a `<p>` of the root's default namespace, not
  # wrapped as an HTML `html`'s would be; markup that is not well-formed a SyntaxError.
  it 'parses an XML document’s by the XML parser' do
    xhtml = '<html xmlns="http://www.w3.org/1999/xhtml"><body><div id="d"/></body></html>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'application/xhtml+xml'}, [xhtml]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [[document.documentElement, '<p>x</p>'], [document.getElementById('d'), '<p>x'], [document.getElementById('d'), '<svg/>']].map(([node, markup]) => {
        const r = document.createRange();
        r.selectNodeContents(node);
        try { return [...r.createContextualFragment(markup).childNodes].map((n) => `${n.nodeName} ${n.namespaceURI}`); } catch (e) { return e.name; }
      })
    JS
    expect(got).to eq([['p http://www.w3.org/1999/xhtml'], 'SyntaxError', ['svg http://www.w3.org/1999/xhtml']])
  end

  # (…HTML: "If the parser was created as part of the XML fragment parsing algorithm, then the element's already started must be
  # set to true": Chrome; Firefox runs it)
  it 'runs no script of an XML fragment' do
    xhtml = '<html xmlns="http://www.w3.org/1999/xhtml"><body><div id="d"/></body></html>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'application/xhtml+xml'}, [xhtml]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const r = document.createRange(), d = document.getElementById('d');
        r.selectNodeContents(d);
        d.append(r.createContextualFragment('<script>window.ran = true</script>'));
        return [window.ran ?? 'not run', d.firstChild.async];
      })()
    JS
    expect(got).to eq(['not run', false])
  end

  it 'gives a contextual fragment scripts that are "force async"' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const made = (markup) => document.createRange().createContextualFragment(markup).firstChild.async;
        document.body.innerHTML = '<script><\\/script>';
        return [made('<script><\\/script>'), made('<script async><\\/script>'), document.body.firstChild.async];
      })()
    JS
    expect(got).to eq([true, true, false])
  end

  # …and those in its templates run too, as they do in Chrome and Firefox, though DOM Parsing asks the fragment's alone.
  it 'runs a script of a contextual fragment\'s template once that is in' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        window.ran = [];
        const markup = '<template><script>ran.push(1)<\\/script><template><script>ran.push(2)<\\/script></template></template>';
        const outer = document.createRange().createContextualFragment(markup).firstChild;
        const inner = outer.content.querySelector('template');
        document.body.append(outer.content, inner.content);
        return ran;
      })()
    JS
    expect(got).to eq([1, 2])
  end
end
