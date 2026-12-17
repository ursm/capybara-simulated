# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A change to a node of no tree the engine styles reaches no `:has()` of the document's (style.rs `styles_tree_of`),
# nor does an attribute written to the value it holds (dom.rs `before_one_attribute_write`). Each row: the markup put
# in `#host`, the script run after a first read, and what is read after — `#a`'s colour, or the row's own read — as
# Chrome reads it. `css` is the page's own sheet.
RSpec.describe 'tree-scope invalidation' do
  def self.cases
    [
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
      :lang(fr) #a { color: rgb(255, 0, 0) }
      .hl:has(:lang(de)), .hd:has(:dir(rtl)) { color: rgb(255, 0, 0) }
    CSS
  end

  # A row's steps, as the spec runs them and as the Chrome probe that measured the rows did.
  def self.steps(markup, act, read)
    <<~JS
      (() => {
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
