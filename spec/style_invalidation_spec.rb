# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A sheet added to the document or removed from it restyles what its selectors can reach — the elements of the
# classes, ids and local names they name, or everything (style.rs `invalidate_for_sheets`, Firefox's
# StylesheetInvalidationSet) — and a change to a node of no tree the engine styles reaches no `:has()` of the
# document's (`styles_tree_of`), nor does an attribute written to the value it holds (dom.rs
# `before_one_attribute_write`); and a child put in or taken out restyles, where a selector reads only the earlier
# siblings (`+`, `~`), the siblings from it on (`children_changed`). Each row: the markup put in `#host`, the script
# run after a first read, and what is read after — `#a`'s colour, or the row's own read — as Chrome reads it.
# `sheet(css)` adds a `<style>` at the end of the head, `first(css)` puts one first in it; `css` is the page's own
# sheet.
RSpec.describe 'sheet, tree-scope and sibling invalidation' do
  def self.cases
    [
      ['a sheet added after the others reaches the class it names',
       '<div id=a class=k>x</div><div class=j></div>',
       "sheet('.k { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a sheet put first in the head loses to the page sheet',
       '<div id=a class=m>x</div>',
       "first('.m { color: rgb(255, 0, 0) }');", 'rgb(0, 0, 255)'],
      ['a sheet put between two decides against the later one',
       '<div id=a class=z>x</div>',
       "const s = sheet('.z { color: rgb(0, 128, 0) }'); getComputedStyle(a).color; " \
       "document.head.insertBefore(style('.z { color: rgb(255, 0, 0) }'), s);", 'rgb(0, 128, 0)'],
      ['a sheet removed',
       '<div id=a class=r>x</div>',
       "const s = sheet('.r { color: rgb(255, 0, 0) }'); getComputedStyle(a).color; s.remove();", 'rgb(0, 0, 0)'],
      ["a sheet's text replaced",
       '<div id=a class=t>x</div>',
       "const s = sheet('.u { color: rgb(255, 0, 0) }'); getComputedStyle(a).color; " \
       "s.textContent = '.t { color: rgb(255, 0, 0) }';", 'rgb(255, 0, 0)'],
      ['a descendant rule reaches the subtree of the class it names first',
       '<div class=outer><p><span id=a class=inner>x</span></p></div>',
       "sheet('.outer .inner { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['an id rule',
       '<div><span id=a>x</span></div>',
       "sheet('#a { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a class given up as the sheet that names it arrives',
       '<div id=a class=c1>x</div>',
       "a.classList.replace('c1', 'c2'); sheet('.c1 { color: rgb(255, 0, 0) }');", 'rgb(0, 0, 0)'],
      ['a class taken up as the sheet that names it arrives',
       '<div id=a class=c1>x</div>',
       "a.classList.replace('c1', 'c2'); sheet('.c2 { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a state moved as the sheet that reads it arrives',
       '<input id=a type=checkbox class=cb>',
       "a.checked = true; sheet('.cb:checked { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a ::before rule arrives',
       '<div id=a class=b>x</div>',
       "sheet(\".b::before { content: 'y'; color: rgb(255, 0, 0) }\");", 'rgb(255, 0, 0)',
       "getComputedStyle(a, '::before').color"],
      ['a ::placeholder rule arrives',
       '<input id=a class=ph placeholder=y>',
       "sheet('.ph::placeholder { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)',
       "getComputedStyle(a, '::placeholder').color"],
      ['the @keyframes an animation names arrives',
       '<div id=a class=an>x</div>',
       "sheet('@keyframes kf { from, to { color: rgb(255, 0, 0) } }');", 'rgb(255, 0, 0)'],
      ['a :has() rule arrives',
       '<div id=a class=hh><i class=x></i></div>',
       "sheet('.hh:has(.x) { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a rule of an @media that holds',
       '<div id=a class=mq>x</div>',
       "sheet('@media screen { .mq { color: rgb(255, 0, 0) } }');", 'rgb(255, 0, 0)'],
      ['a custom property on the root reaches what reads it',
       '<div id=a class=v>x</div>',
       "sheet(':root { --c: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)'],
      ['a ::part() rule arrives',
       '<div id=a><template shadowrootmode=open><b part=p>x</b></template></div>',
       "sheet('#a::part(p) { color: rgb(255, 0, 0) }');", 'rgb(255, 0, 0)', 'getComputedStyle(a.shadowRoot.firstChild).color'],
      ['a part given another part name a ::part() rule names',
       '<div id=a><template shadowrootmode=open><b part=p>x</b></template></div>',
       "sheet('#a::part(q) { color: rgb(255, 0, 0) }'); getComputedStyle(a.shadowRoot.firstChild).color; " \
       "a.shadowRoot.firstChild.setAttribute('part', 'p q');", 'rgb(255, 0, 0)', 'getComputedStyle(a.shadowRoot.firstChild).color'],
      ['a sheet put first in the head that names a layer moves its order',
       '<div id=a class=ly>x</div>',
       "first('@layer la { .j { color: rgb(0, 0, 255) } }');", 'rgb(0, 128, 0)'],
      ['a sheet put first in the head that imports into a named layer',
       '<div id=a class=ly>x</div>',
       "first('@import url(\"data:text/css,.j{color:blue}\") layer(la);');", 'rgb(0, 128, 0)'],
      ['a sheet that names a layer first taken out again',
       '<div id=a class=ly>x</div>',
       "const s = first('@layer la { }'); getComputedStyle(a).color; s.remove();", 'rgb(255, 0, 0)'],
      ['an element put before one a + rule reads',
       '<div class=ls><i></i><b id=a class=q>x</b></div>',
       "const p = document.createElement('i'); p.className = 'p'; a.before(p);", 'rgb(255, 0, 0)'],
      ['the element a + rule reads taken out',
       '<div class=ls><i id=x class=p></i><b id=a class=q>x</b></div>',
       "document.getElementById('x').remove();", 'rgb(0, 0, 0)'],
      ['an element appended after one a + rule matches',
       '<div class=ls><i class=p></i><b id=a class=q>x</b></div>',
       "a.parentNode.append(document.createElement('s'));", 'rgb(255, 0, 0)'],
      ['an element a ~ rule reads moved before one in the same parent',
       '<div class=ls><b id=a class=r>x</b><i id=x class=p></i></div>',
       "a.before(document.getElementById('x'));", 'rgb(255, 0, 0)'],
      ['the element a + rule reads moved to the end of its parent',
       '<div class=ls><i id=x class=p></i><b id=a class=q>x</b><s></s></div>',
       "document.getElementById('x').parentNode.append(document.getElementById('x'));", 'rgb(0, 0, 0)'],
      ['two nodes put before one a + rule reads',
       '<div class=ls><b id=a class=q>x</b></div>',
       "const p = document.createElement('i'); p.className = 'p'; a.before(document.createElement('s'), p);", 'rgb(255, 0, 0)'],
      ['two elements a ~ rule reads moved out of their parent together',
       '<div class=ls><i id=x class=p></i><i id=y></i><b id=a class=r>x</b></div>',
       "document.getElementById('host').append(document.getElementById('x'), document.getElementById('y'));", 'rgb(0, 0, 0)'],
      ["a parent's children replaced by the one a + rule matched",
       '<div class=ls id=l><i class=p></i><b id=a class=q>x</b></div>',
       "document.getElementById('l').replaceChildren(a);", 'rgb(0, 0, 0)'],
      ['a text node put between the two a + rule reads',
       '<div class=ls><i id=x class=p></i><b id=a class=q>x</b></div>',
       "document.getElementById('x').after('t');", 'rgb(255, 0, 0)'],
      ['the root given its lang again, then another',
       '<div id=a>x</div>',
       "const l = document.documentElement.lang; document.documentElement.lang = l; getComputedStyle(a).color; " \
       "document.documentElement.lang = 'fr';", 'rgb(255, 0, 0)'],
      ['an element given a lang before it is inserted under a :has(:lang())',
       '<div id=a class=hl></div>',
       "const e = document.createElement('span'); e.lang = 'de'; a.append(e);", 'rgb(255, 0, 0)'],
      ['an element given a dir before it is inserted under a :has(:dir())',
       '<div id=a class=hd></div>',
       "const e = document.createElement('span'); e.dir = 'rtl'; a.append(e);", 'rgb(255, 0, 0)'],
      ['a :has(:lang()) anchor whose child takes the lang of an ancestor given one',
       '<div id=w><div id=a class=hl><span>x</span></div></div>',
       "document.getElementById('w').lang = 'de';", 'rgb(255, 0, 0)'],
      ['a lang given to an element of a parsed document',
       '<div id=a class=hl><span>x</span></div>',
       "const d = new DOMParser().parseFromString('<p>y</p>', 'text/html'); d.documentElement.lang = 'de'; " \
       "a.append(document.adoptNode(d.body.firstChild));", 'rgb(0, 0, 0)']
    ]
  end

  def self.css
    <<~CSS
      .m { color: rgb(0, 0, 255) }
      .an { animation: kf 1000s step-end infinite }
      .v { color: var(--c, rgb(0, 0, 0)) }
      :lang(fr) #a { color: rgb(255, 0, 0) }
      .hl:has(:lang(de)), .hd:has(:dir(rtl)) { color: rgb(255, 0, 0) }
      .ls > .p + .q, .ls > .p ~ .r { color: rgb(255, 0, 0) }
      @layer lb { .ly { color: rgb(0, 128, 0) } } @layer la { .ly { color: rgb(255, 0, 0) } }
    CSS
  end

  # A row's steps, as the spec runs them and as the Chrome probe that measured the rows did.
  def self.steps(markup, act, read)
    <<~JS
      (() => {
        const style = (css) => { const s = document.createElement('style'); s.textContent = css; return s; };
        const sheet = (css) => document.head.appendChild(style(css));
        const first = (css) => document.head.insertBefore(style(css), document.head.firstChild);
        document.getElementById('host').setHTMLUnsafe(#{markup.to_json});
        const a = document.getElementById('a');
        #{read};
        #{act}
        return #{read};
      })()
    JS
  end

  html = <<~HTML
    <!DOCTYPE html>
    <meta charset=utf-8>
    <style>#{css}</style>
    <div id=host></div>
  HTML

  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  cases.each do |name, markup, act, expected, read = 'getComputedStyle(a).color'|
    it name do
      session.visit '/'
      expect(session.evaluate_script(self.class.steps(markup, act, read))).to eq(expected)
    end
  end
end
