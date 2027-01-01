# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A page's parse is built by the engine batch by batch, between the scripts it stops for (html_parse.rs
# `htmlRunBuilt`), and replayed by the bindings where a batch needs them (a custom element, a `<details>`): what a
# script sees of the page so far, what it writes in, the page's own `<html>` / `<head>` / `<body>` kept, its mode, its
# handlers, its template contents' scripts and the records an observer has of it are the same either way (Chrome's).
RSpec.describe 'a page parse the engine builds' do
  page = <<~HTML
    <html lang=en class=p><head><title>t</title>
    <script>window.log = [document.body === null, document.querySelectorAll('*').length];</script>
    </head><body data-x=1 onload="window.loaded = 1">
    <p id=a>one</p>
    <script>log.push(document.getElementById('a').textContent); document.write('<p id=w>written</p>');</script>
    <template><script>window.ran = 1</script><p>in</p></template>
    <button onclick="window.hit = 1">b</button>
    <script>log.push(document.getElementById('w').previousElementSibling.nodeName);</script>
    <details name=n open></details><details name=n open></details>
    </body></html>
  HTML

  it 'gives the scripts the page so far, keeps its skeleton, and runs no template script' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    got = session.evaluate_script(<<~'JS')
      (() => {
        document.querySelector('button').click();
        const t = document.querySelector('template');
        return [
          window.log, document.compatMode, document.documentElement.lang, document.documentElement.className,
          document.body.dataset.x, window.loaded, window.hit, window.ran === undefined, t.content.children.length,
          t.content.firstChild.ownerDocument !== document, [...document.querySelectorAll('details')].map((d) => d.open)
        ];
      })()
    JS
    expect(got).to eq([
      [true, 4, 'one', 'SCRIPT'], 'BackCompat', 'en', 'p', '1', 1, 1, true, 2, true, [true, false]
    ])
  end

  observed = <<~HTML
    <!DOCTYPE html><html><head><script>
      window.seen = [];
      new MutationObserver((records) => {
        for (const r of records) seen.push(r.target.nodeName + '+' + [...r.addedNodes].map((n) => n.nodeName).join(',') +
          '<' + (r.previousSibling ? r.previousSibling.nodeName : '') + '>' + (r.nextSibling ? r.nextSibling.nodeName : ''));
      }).observe(document, {childList: true, subtree: true});
    </script></head><body><p>a<b>b</b></p><table><tr><td>x</td></tr>t</table><script>window.mid = seen.length</script>
    <ul><li>1<li>2</ul></body></html>
  HTML

  it 'queues the records of its insertions for an observer the page made, in order' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [observed]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('[window.mid, window.seen]')).to eq([
      13,
      [
        'HTML+BODY<HEAD>', 'BODY+P<>', 'P+#text<>', 'P+B<#text>', 'B+#text<>', 'BODY+TABLE<P>', 'TABLE+TBODY<>', 'TBODY+TR<>',
        'TR+TD<>', 'TD+#text<>', 'BODY+#text<P>TABLE', 'BODY+SCRIPT<TABLE>', 'SCRIPT+#text<>', 'BODY+#text<SCRIPT>',
        'BODY+UL<#text>', 'UL+LI<>', 'LI+#text<>', 'UL+LI<LI>', 'LI+#text<>', 'BODY+#text<UL>'
      ]
    ])
  end

  # A second `<body>` or `<html>` start tag adds the attributes its element has not got, each queuing an attribute record
  # in the token's order (DOM "append an attribute"); Chrome: `BODY.id BODY.class HTML.lang`.
  it 'records the attributes a second body or html tag adds' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><script>
      window.seen = [];
      new MutationObserver((rs) => { for (const r of rs) if (r.type === 'attributes') seen.push(r.target.nodeName + '.' + r.attributeName); })
        .observe(document, {attributes: true, subtree: true});
      </script><body><p>x</p><body id=b2 class=c><html lang=en>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('[window.seen, document.body.id, document.documentElement.lang]')).to eq([%w[BODY.id BODY.class HTML.lang], 'b2', 'en'])
  end

  # A custom element whose name holds a lone surrogate is constructed at its start tag, as any other — empty, its
  # attributes and children still to come (Firefox `ctor:0:0`; Chrome crashes on the page).
  it 'constructs a custom element named with a lone surrogate at its start tag' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
      window.log = [];
      customElements.define('x-\\uD800', class extends HTMLElement { constructor() { super(); log.push(this.childNodes.length + ':' + this.attributes.length); } });
      document.write('<x-\\uD800 id=q a=1>kid</x-\\uD800>');
      </script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script("[window.log, document.getElementById('q').constructor === customElements.get('x-\\uD800')]")).to eq([['0:0'], true])
  end

  # HTML "insert an element at the adjusted insertion location": not where "targetParent is a Document node that already has an
  # element child", nor text in a document (Chrome, Firefox).
  it 'foster parents nothing beside a table that a script made the document element' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><table id=t><script>const t = document.getElementById('t'); document.replaceChild(t, document.documentElement)</script>text<b>x</b><tr><td>in</table>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('[document.documentElement === t, document.childNodes.length, t.textContent.endsWith("in"), t.nextSibling]')).to eq([true, 2, true, nil])
  end

  # …and a `<style>` has its sheet as it is popped off the stack of open elements (Chrome, Firefox).
  it 'gives a style element written in part no sheet until it is closed' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
      window.seen = [];
      const look = () => seen.push([document.getElementById('s').sheet === null, document.styleSheets.length, getComputedStyle(document.body).color]);
      document.write('<style id=s>body { color: red }');
      look();
      document.write('</style>');
      look();
      </script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('window.seen')).to eq([[true, 0, 'rgb(0, 0, 0)'], [false, 1, 'rgb(255, 0, 0)']])
  end

  # A custom element that its own attributeChangedCallback puts elsewhere as its attributes are appended is moved from there to
  # where the parser inserts it: Chrome's and Firefox's, where HTML has the insertion return as "element's parent is non-null".
  it 'inserts a custom element that put itself elsewhere' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><div id=else></div><script>
      window.log = [];
      customElements.define('x-m', class extends HTMLElement {
        static observedAttributes = ['a'];
        attributeChangedCallback() { document.getElementById('else').append(this); }
        connectedCallback() { log.push(this.parentNode.id); }
        disconnectedCallback() { log.push('out'); }
      });
      </script><p id=here><x-m a=1></x-m></p>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('window.log')).to eq(%w[else out here])
  end

  # …and hears of each move as it is made, before what follows it is parsed — of one the adoption agency makes too (Chrome,
  # Firefox).
  it 'tells a custom element of its moves as they are made' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
      window.log = [];
      const path = (el) => [el.parentNode, el.parentNode.parentNode].map((n) => n.localName + n.childNodes.length).join();
      customElements.define('x-m', class extends HTMLElement {
        static observedAttributes = ['a'];
        attributeChangedCallback() { document.body.append(this); }
        connectedCallback() { log.push(`in ${path(this)} ${this.childNodes.length} ${document.querySelector('x-l') === null}`); }
        disconnectedCallback() { log.push(`out ${path(this)}`); }
      });
      </script><div><b><p><x-m></x-m>1</b>2</p><x-l></x-l></div><script>window.agency = log.splice(0)</script>
      <section><x-m a=1>text<i></i></x-m><x-l></x-l></section>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('agency')).to                                             eq(['in p1,b1 0 true', 'out p2,div2', 'in p2,div2 0 true', 'out b2,p1', 'in b2,p1 0 true'])
    expect(session.evaluate_script('log.map((l) => l.split(" ")[0] + l.split(" ")[2])')).to eq(%w[in0 outundefined in0])
  end

  # …nor left unconnected is anything else in there: a script runs, a frame loads (Chrome, Firefox).
  it 'connects all that the adoption agency puts in the page for the first time' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>window.log = [];</script>
      <div><b><script>document.currentScript.parentNode.remove()</script><button>
      <script>log.push(`ran ${document.querySelector('x-l') === null}`)</script><iframe onload="log.push('loaded')"></iframe>
      </b></button></div><x-l></x-l><script>log.push('next')</script>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('log')).to eq(['ran true', 'loaded', 'next'])
  end

  # A chunk holds back only what the next one may still change: not a character reference its `;` ends, nor a name there is
  # no reference of, nor the text of a CDATA section (Chrome).
  it 'shows what was written as far as nothing can change it' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe></iframe>']] }).tap {|s| s.visit '/' }
    written = session.evaluate_script(<<~'JS')
      ['a&amp;', 'a&notin;', 'a&nosuch', 'a&#65;', 'a&amp', 'a&', 'a\r', 'a<', '<svg><![CDATA[a]', '<svg><![CDATA[a]]b'].map((html) => {
        const d = document.querySelector('iframe').contentDocument;
        d.open();
        d.write(html);
        const text = d.body.textContent;
        d.close();
        return text;
      })
    JS
    expect(written).to eq(['a&', 'a∉', 'a&nosuch', 'aA', 'a', 'a', "a\n", 'a', 'a', 'a]]b'])
  end

  # Nor is one told twice that the adoption agency puts in the page from where a script had taken what it was parsed in.
  it 'tells a custom element once of its first connection' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
      window.log = [];
      customElements.define('x-m', class extends HTMLElement {
        connectedCallback() { log.push('in'); }
        disconnectedCallback() { log.push('out'); }
      });
      </script><div><b><script>document.currentScript.parentNode.remove()</script><button><x-m></x-m></b></button></div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('log')).to eq(%w[in out in])
  end

  # …nor is what the script itself took out, which the adoption agency puts back, left unconnected (Chrome, Firefox).
  it 'connects again what a script took out and the adoption agency puts back' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
      window.log = [];
      customElements.define('x-m', class extends HTMLElement {
        connectedCallback() { log.push('in'); }
        disconnectedCallback() { log.push('out'); }
      });
      </script><a><div id=d><x-m></x-m><script>d.remove()</script></a>t</div><script>window.parsed = log.splice(0)</script>
      <a><div id=e><script>e.remove()</script><x-m></x-m><script>log.push('ran')</script></a>t</div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    expect(session.evaluate_script('parsed')).to eq(%w[in out in out in])
    expect(session.evaluate_script('log')).to    eq(%w[ran in out in])
  end

  # …and adopted from where the script put it: DOM "insert" (Chrome, Firefox).
  it 'adopts what a script put in another document and the adoption agency puts back' do
    ['document.implementation.createHTMLDocument("").body', 'document.querySelector("template").content'].each do |elsewhere|
      page = <<~HTML
        <!DOCTYPE html><meta charset="utf-8"><body><template></template><script>
        window.log = [];
        customElements.define('x-m', class extends HTMLElement {
          constructor() { super(); log.push('made'); }
          adoptedCallback() { log.push('adopted'); }
        });
        </script><b><p id=a><x-m></x-m><script>#{elsewhere}.append(a)</script></b>1<x-m></x-m><script>log.push('ran')</script>
      HTML
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
      expect(session.evaluate_script('log')).to eq(%w[made adopted adopted made ran]), elsewhere
      expect(session.evaluate_script('[...a.querySelectorAll("*"), a].every((el) => el.ownerDocument === document)')).to be(true), elsewhere
    end
  end

  it 'puts back what a script took out of a document with no browsing context' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html>']] }).tap {|s| s.visit '/' }
    written = session.evaluate_script(<<~JS)
      (() => {
        const d = document.implementation.createHTMLDocument('');
        d.open();
        d.write('<b><p>x');
        d.querySelector('p').remove();
        d.write('</b>t');
        d.close();
        return d.body.innerHTML;
      })()
    JS
    expect(written).to eq('<b></b><p><b>x</b>t</p>')
  end
end
