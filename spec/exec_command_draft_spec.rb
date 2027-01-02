# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `document.execCommand` as the execCommand draft writes its algorithms (editing_draft.rs, editing_style.rs,
# editing_blocks.rs), and typing where the draft and Firefox agree over Chrome. Each case is the host's markup, `[` and `]`
# the selection's ends in its text and `{` and `}` between its nodes; the commands carried out; the markup they leave, and
# the browsers that leave it (C Chrome 159, F Firefox 162, measured 2026-12-24; none where the draft and its tests in
# web-platform-tests are alone).
RSpec.describe "execCommand's draft algorithms" do
  let(:session) {
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable></div>']]
    }).tap {|s| s.visit '/' }
  }
  CARRY_OUT = <<~JS
    (cases) => cases.map(([html, commands]) => {
      const e = document.getElementById('e');
      e.innerHTML = html;
      const points = {};
      const walk = (n) => {
        if (n.nodeType === 3) {
          for (let k; (k = n.data.search(/[\\[\\]{}]/)) >= 0;) {
            const c = n.data[k];
            n.deleteData(k, 1);
            const place = '{}'.includes(c) ? [n.parentNode, [...n.parentNode.childNodes].indexOf(n) + (k > 0 ? 1 : 0)] : [n, k];
            points['[{'.includes(c) ? 'from' : 'to'] = place;
          }
          if (!n.data) {
            n.remove();
          }
        } else {
          [...n.childNodes].forEach(walk);
        }
      };
      walk(e);
      e.focus();
      getSelection().setBaseAndExtent(...points.from, ...points.to);
      document.execCommand('styleWithCSS', false, 'false');
      document.execCommand('defaultParagraphSeparator', false, 'div');
      for (const [name, value] of commands) {
        document.execCommand(name, false, value ?? '');
      }
      return e.innerHTML;
    })
  JS

  def self.shapes(description, *cases)
    it description do
      got = session.evaluate_script("(#{CARRY_OUT})(#{cases.map {|html, commands, *| [html, commands] }.to_json})")
      expect(cases.zip(got).map {|(html, commands, *), now| [html, commands, now] }).to eq(cases.map {|html, commands, left, _| [html, commands, left] })
    end
  end

  shapes(
    'takes a style or a link off as it puts it on, and splits an element round what loses it',
    ['foo[bar]baz', [['bold']], 'foo<b>bar</b>baz', 'CF'],
    ['foo<b>[bar]</b>baz', [['bold']], 'foobarbaz', 'CF'],
    ['<b>foo[bar]baz</b>', [['bold']], '<b>foo</b>bar<b>baz</b>', 'CF'],
    ['<p>f[oo</p><p>ba]r</p>', [['italic']], '<p>f<i>oo</i></p><p><i>ba</i>r</p>', 'CF'],
    ['foo[bar]baz', [['styleWithCSS', 'true'], ['bold']], 'foo<span style="font-weight: bold;">bar</span>baz', 'CF'],
    ['foo[bar]baz', [['createLink', 'http://x/']], 'foo<a href="http://x/">bar</a>baz', 'CF'],
    ['<a href="http://a/">fo[o]</a>', [['unlink']], '<a href="http://a/">fo</a>o', 'CF']
  )
  # (…over the draft, which leaves the element, and its `vertical-align` round the new one)
  shapes(
    "splits an element of a `vertical-align` of its own round a subscript or a superscript, which goes without it",
    ['<span style="vertical-align:top">f[oo</span>b]ar', [['subscript']], '<span style="vertical-align:top">f</span><sub>oob</sub>ar', 'CF'],
    ['<span style="vertical-align:top;color:red">f[oo]b</span>', [['superscript']], '<span style="vertical-align:top;color:red">f</span><span style="color: red;"><sup>oo</sup></span><span style="vertical-align:top;color:red">b</span>', 'CF'],
    ['<sup style="vertical-align:top">f[oo]b</sup>', [['subscript']], '<sup style="vertical-align:top">f</sup><sub>oo</sub><sup style="vertical-align:top">b</sup>', 'CF']
  )
  shapes(
    'makes, joins and takes apart lists',
    ['<p>f[oo</p><p>ba]r</p>', [['insertUnorderedList']], '<ul><li>foo</li><li>bar</li></ul>', 'F'],
    ['<ul><li>foo</li><li>[bar]</li><li>baz</li></ul>', [['insertUnorderedList']], '<ul><li>foo</li></ul>bar<ul><li>baz</li></ul>', 'F'],
    ['<ol><li>f[oo</li><li>ba]r</li></ol>', [['insertUnorderedList']], '<ul><li>foo</li><li>bar</li></ul>', 'F']
  )
  shapes(
    'renames the blocks the selection is in',
    ['<p>f[o]o</p>', [['formatBlock', '<h1>']], '<h1>foo</h1>', 'CF'],
    ['f[o]o', [['formatBlock', 'p']], '<p>foo</p>', 'CF']
  )
  shapes(
    "breaks the host's own line into two paragraphs, by the page's separator",
    ['foo[]bar', [['insertParagraph']], '<div>foo</div><div>bar</div>', 'F'],
    ['foo[]bar', [['defaultParagraphSeparator', 'p'], ['insertParagraph']], '<p>foo</p><p>bar</p>', 'F'],
    ['foo[]<div style="display:inline">bar</div>', [['defaultParagraphSeparator', 'p'], ['insertParagraph']], '<div>foo</div><div><div style="display:inline">bar</div></div>', ''],
    ['<h1>foo[]</h1>', [['defaultParagraphSeparator', 'p'], ['insertParagraph']], '<h1>foo</h1><p><br></p>', 'CF'],
    ['<p id="x">foo[]bar</p>', [['insertParagraph']], '<p id="x">foo</p><p>bar</p>', 'F'],
    ['<dl><dt>foo[]</dt></dl>', [['insertParagraph']], '<dl><dt>foo</dt><dd><br></dd></dl>', 'F']
  )
  shapes(
    'styles what is typed next where nothing is selected, and over a selection as it was',
    ['foo[]', [['bold'], ['insertText', 'x']], 'foo<b>x</b>', 'CF'],
    ['<b>f[o]o</b>', [['insertText', 'x']], '<b>fxo</b>', 'CF']
  )
  shapes(
    'deletes a run of white space that shows as one space, and empties table cells without taking them',
    ['foo  []bar', [['delete']], 'foobar', 'CF'],
    ['foo[]o&#x308;bar', [['forwardDelete']], 'foobar', 'CF'],
    ['<table><tbody><tr><td>fo[o</td><td>bar</td><td>b]az</td></tr></tbody></table>', [['delete']], '<table><tbody><tr><td>fo</td><td><br></td><td>az</td></tr></tbody></table>', 'F'],
    ['<ol><li>foo</li></ol>{}<br>', [['delete']], '<ol><li>foo</li></ol>', 'CF']
  )
  shapes(
    'joins a block to one of its kind whole, and to another by its first line, the rest left a block',
    ['<p>foo</p><p>[]bar<br>baz</p>', [['delete']], '<p>foobar<br>baz</p>', 'F'],
    ['<p style="color:red">foo</p><p>[]bar</p>', [['delete']], '<p style="color:red">foobar</p>', 'CF'],
    ['<p>f[oo</p><p>b]ar<br>baz</p>', [['delete']], '<p>far<br>baz</p>', 'F'],
    ['<h1>foo</h1><p>[]bar<br>baz</p>', [['delete']], '<h1>foobar</h1><p>baz</p>', 'CF'],
    ['foo<div>[]bar<div>baz</div></div>', [['delete']], 'foobar<div><div>baz</div></div>', 'CF'],
    ['<p>foo</p>[]bar<br>baz', [['delete']], '<p>foobar</p>baz', 'CF'],
    ['foo<br><br><p>[]bar<br>baz</p>', [['delete']], 'foo<br><p>bar<br>baz</p>', 'CF'],
    ['<p>foo</p>b[ar]<p>baz</p>', [['delete']], '<p>foo</p>b<p>baz</p>', 'CF'],
    ['<p>foo</p>[bar]<p>baz</p>', [['delete']], '<p>foo</p><br><p>baz</p>', 'CF']
  )
  shapes(
    "keeps the page's white space of what a join brings in, a <pre>'s aside",
    ['<div style="white-space:pre">foo</div><div>[]bar</div>', [['delete']], '<div style="white-space:pre">foo<span style="white-space: normal;">bar</span></div>', 'CF'],
    [%(<div>foo</div><div style="white-space:pre"><b>[]bar\nbaz</b></div>), [['delete']], '<div>foo<b style="white-space: pre;">bar</b></div><div style="white-space:pre"><b>baz</b></div>', 'CF'],
    [%(<div>foo</div><pre>[]bar\nbaz</pre>), [['delete']], '<div>foobar</div><pre>baz</pre>', 'CF']
  )
  shapes(
    'puts no element in a <style> or a <script> it joins a line to',
    *%w[style script].map {|name|
      open = %(<#{name} type="text/x" style="display:block;white-space:pre">/*a*/)
      ["#{open}</#{name}><p>[]bcd</p>", [['delete']], "#{open}bcd</#{name}>", 'CF']
    }
  )
  shapes(
    'takes a media element or a canvas whole, but not forward where nothing follows it in the host',
    ['abc<video>def</video>[]ghi', [['delete']], 'abcghi', 'CF'],
    ['abc[]<video>def</video>ghi', [['forwardDelete']], 'abcghi', 'CF'],
    ['abc[]<video>def</video>', [['forwardDelete']], 'abc<video>def</video>', 'CF'],
    ['<p>abc[]<canvas></canvas></p><p>x</p>', [['forwardDelete']], '<p>abcx</p>', 'CF']
  )
  shapes(
    'breaks a line with a line feed where the page keeps them, and before what no break splits',
    [
      '<p style="white-space:pre-wrap">foo[]bar</p>',
      [['insertLineBreak']],
      %(<p style="white-space:pre-wrap">foo\nbar</p>),
      'C'
    ],
    [
      '<p style="white-space:pre-wrap">foo[]</p>',
      [['insertLineBreak'], ['insertText', 'x']],
      %(<p style="white-space:pre-wrap">foo\nx</p>),
      'C'
    ],
    ['<pre>foo[]bar</pre>', [['insertLineBreak']], '<pre>foo<br>bar</pre>', 'CF'],
    ['<div>x<table><tbody>{}<tr><td>foo</td></tr></tbody></table></div>', [['insertParagraph']], '<div>x</div><div><table><tbody><tr><td>foo</td></tr></tbody></table></div>', 'F']
  )
  shapes(
    'inserts markup outside the inline styles it is in',
    ['<b>foo[]bar</b>', [['insertHTML', '<i>x</i>']], '<b>foo</b><i>x</i><b>bar</b>', 'CF'],
    ['<i><b>[]foo</b></i>', [['insertHTML', '<u>x</u>']], '<u>x</u><i><b>foo</b></i>', 'CF']
  )
  shapes(
    'takes a line feed of the source for the space it shows as',
    [%(<p>foo[]\nbar</p>), [['insertText', ' '], ['insertText', 'x']], '<p>foo x bar</p>', 'CF'],
    [%(<p>foo\n[bar] baz</p>), [['insertText', 'x']], '<p>foo x baz</p>', 'F'],
    [%(<p>foo b[]\nar</p>), [['delete'], ['insertText', 'x']], '<p>foo x ar</p>', 'CF'],
    [%(<p>f\n[x</p><p>yz]</p>), [['insertText', 'x']], '<p>f x</p>', 'CF'],
    [%(<p>foo\n[]bar</p>), [['insertText', 'x']], '<p>foo xbar</p>', 'CF']
  )
  shapes(
    'keeps a line with inline elements in it one line, and a table whole',
    ['<blockquote>a<b>[b]</b>c</blockquote>', [['outdent']], 'a<b>b</b>c', 'CF'],
    ['<blockquote><p>a<b>[b]</b>c</p></blockquote>', [['outdent']], '<p>a<b>b</b>c</p>', 'CF'],
    ['<p>a<b>b[]</b>c</p>', [['indent'], ['indent'], ['outdent']], '<blockquote><p>a<b>b</b>c</p></blockquote>', 'F'],
    ['<p>a<b>b[]</b>c</p>', [['formatBlock', 'blockquote'], ['formatBlock', 'p']], '<p>a<b>b</b>c</p>', 'CF'],
    ['<p>a<br>b[] <i>c</i> d</p>', [['formatBlock', 'h1']], '<p>a</p><h1>b <i>c</i> d</h1>', ''],
    ['<p><b>a<br>b[]</b>c</p>', [['insertUnorderedList']], '<p><b>a</b></p><ul><li><b>b</b>c</li></ul>', ''],
    ['<blockquote><table><tbody><tr><td>[a</td><td>b]</td></tr></tbody></table></blockquote>', [['outdent']], '<table><tbody><tr><td>a</td><td>b</td></tr></tbody></table>', 'F']
  )
  shapes(
    'keeps the caret in a block whose last line break it takes',
    ['<p>a[]b<br></p>', [['formatBlock', 'h1'], ['insertText', 'x']], '<h1>axb</h1>', 'C']
  )
  shapes(
    'takes nothing of the line a selection ends at the start of',
    ['<p>[a</p><p>]b</p>', [['formatBlock', 'h1']], '<h1>a</h1><p>b</p>', 'CF'],
    ['<p>[a</p><p>]b</p>', [['insertUnorderedList']], '<ul><li>a</li></ul><p>b</p>', 'F'],
    ['<p>[a</p><p>]b</p>', [['indent']], '<blockquote><p>a</p></blockquote><p>b</p>', 'F']
  )
  shapes(
    'leaves a block round others where it is, each of them an item',
    ['<div class="w"><p>a[]</p></div>', [['insertUnorderedList']], '<div class="w"><ul><li>a</li></ul></div>', 'F'],
    ['<div class="w"><p>[a</p><p>b]</p></div>', [['insertUnorderedList']], '<div class="w"><ul><li>a</li><li>b</li></ul></div>', 'F'],
    ['<div class="w"><p>a[]</p></div>', [['insertUnorderedList'], ['insertUnorderedList']], '<div class="w">a</div>', 'F']
  )
  shapes(
    'makes the block of an empty host, for what is typed next',
    ['{}', [['justifyCenter'], ['insertText', 'x']], '<div style="text-align: center;">x</div>', 'C'],
    ['{}', [['indent'], ['insertText', 'x']], '<blockquote>x</blockquote>', 'F'],
    ['{}', [['formatBlock', 'h2'], ['insertText', 'x']], '<h2>x</h2>', 'CF'],
    ['{}', [['insertOrderedList'], ['insertText', 'x']], '<ol><li>x</li></ol>', 'CF'],
    ['{}', [['justifyLeft'], ['insertText', 'x']], 'x', 'C']
  )
  shapes(
    'types over a part of a link in it, and over a link and more in none',
    ['<p>a<a href="u">b[c]</a>d</p>', [['insertText', 'x']], '<p>a<a href="u">bx</a>d</p>', 'CF'],
    ['<p>a<a href="u">[b]c</a>d</p>', [['insertText', 'x']], '<p>a<a href="u">xc</a>d</p>', 'CF'],
    ['<p>a<a href="u"><b>b[c]</b></a>d</p>', [['insertText', 'x']], '<p>a<a href="u"><b>bx</b></a>d</p>', 'CF'],
    ['<p>a<a href="u">[bc</a>d]e</p>', [['insertText', 'x']], '<p>axe</p>', 'CF'],
    ['<p>a<b><a href="u">[bc</a>d]e</b></p>', [['insertText', 'x']], '<p>a<b>xe</b></p>', 'F'],
    ['<p>a<a href="u">b[c</a>d]e</p>', [['insertText', 'x']], '<p>a<a href="u">b</a>xe</p>', 'CF'],
    ['<p>a[bc]d</p>', [['createLink', 'u'], ['insertText', 'x']], '<p>a<a href="u">x</a>d</p>', 'CF'],
    ['<p>a<a href="u">b[c]</a>d</p>', [['delete'], ['insertText', 'x']], '<p>a<a href="u">b</a>xd</p>', 'CF']
  )
  shapes(
    'types over a selection from the end of a block in its style',
    ['<p>f [</p><p><b>y]</b> z</p>', [['insertText', 'x']], '<p>fx z</p>', 'CF'],
    ['<p>f{</p><p><b>y]</b> z</p>', [['insertText', 'x']], '<p>fx z</p>', 'CF'],
    ['<p>a[<b>b]</b>c</p>', [['insertText', 'x']], '<p>a<b>x</b>c</p>', 'CF']
  )
  shapes(
    'keeps the white space a deletion across blocks leaves between words, and drops what showed nothing',
    ['<p>foo [bar</p><p>ba]z</p>', [['delete']], '<p>foo z</p>', 'C'],
    ['<p>foo [bar</p><p>ba]z</p>', [['insertText', 'x']], '<p>foo xz</p>', 'CF'],
    ['<p>foo[ bar</p><p>ba] z</p>', [['insertText', 'x']], '<p>foox z</p>', 'CF'],
    ['<p>foo [</p><p>]bar</p>', [['delete'], ['insertText', 'x']], '<p>fooxbar</p>', 'CF'],
    ['<p>foo </p><p>[]bar</p>', [['delete'], ['insertText', 'x']], '<p>fooxbar</p>', 'CF'],
    ['<p>a  [b]</p>', [['delete']], '<p>a&nbsp;</p>', 'CF'],
    ['<p>a  [b]  c</p>', [['delete'], ['insertText', 'x']], '<p>a x c</p>', 'CF']
  )
  shapes(
    'keeps an empty line a block of its own, and an unselected neighbour apart',
    ['<p>a</p><p>{}<br></p>', [['formatBlock', 'h1']], '<p>a</p><h1><br></h1>', 'CF'],
    ['<h1>a</h1><p>{}<br></p>', [['formatBlock', 'h1']], '<h1>a</h1><h1><br></h1>', 'CF'],
    ['<h1>a</h1><p>b[]</p><h1>c</h1>', [['formatBlock', 'h1']], '<h1>a</h1><h1>b</h1><h1>c</h1>', 'CF'],
    ['<p>[a</p><p>b]</p>', [['formatBlock', 'h1']], '<h1>a<br>b</h1>', 'C'],
    ['<div>[a</div><br><div>b]</div>', [['formatBlock', 'p']], '<p>a</p><p><br></p><p>b</p>', 'F'],
    ['<p>a</p>{}<br>', [['insertHTML', 'q']], '<p>a</p>q', 'CF']
  )
  shapes(
    'takes what is not editable on a line with the line',
    ['h[]i <span contenteditable="false">@bob</span> there', [['insertUnorderedList']], '<ul><li>hi <span contenteditable="false">@bob</span> there</li></ul>', 'CF'],
    ['h[]i <span contenteditable="false">@bob</span> there', [['formatBlock', 'h1']], '<h1>hi <span contenteditable="false">@bob</span> there</h1>', 'F'],
    ['h[]i <span contenteditable="false">@bob</span> there', [['indent']], '<blockquote>hi <span contenteditable="false">@bob</span> there</blockquote>', '']
  )
  shapes(
    "takes the block beside a caret at the host's own edge",
    ['{}<p>a</p><p>b</p>', [['formatBlock', 'h1'], ['insertText', 'x']], '<h1>xa</h1><p>b</p>', 'C'],
    ['<p>a</p><p>b</p>{}', [['formatBlock', 'h1'], ['insertText', 'x']], '<p>a</p><h1>bx</h1>', 'C'],
    ['{}<ul><li>a</li></ul>', [['insertOrderedList']], '<ol><li>a</li></ol>', 'C']
  )
  shapes(
    'keeps the empty line a paragraph breaks after a `<br>`',
    ['<p>a<br>[]b</p>', [['insertParagraph']], '<p>a<br><br></p><p>b</p>', 'CF'],
    ['<p>a<br><b>[]b</b></p>', [['insertParagraph']], '<p>a<br><b><br></b></p><p><b>b</b></p>', 'CF'],
    ['<p><br><b>[c]d</b></p>', [['insertParagraph']], '<p><br><b><br></b></p><p><b>d</b></p>', 'CF'],
    ['<p>a{}<br>b</p>', [['insertParagraph']], '<p>a</p><p><br>b</p>', 'CF']
  )
  shapes(
    'sizes monospace text by its keywords',
    ['<code>a[b]c</code>', [['fontSize', '4']], '<code>a<font size="4">b</font>c</code>', 'CF'],
    ['<code>a[b]c</code>', [['fontSize', '4'], ['fontSize', '4']], '<code>a<font size="4">b</font>c</code>', 'CF']
  )
  shapes(
    "leaves a cell's lines bare where its list is toggled off, and a list's items in the block they are in",
    ['<table><tbody><tr><td><ol><li>[a</li><li>b]</li></ol></td><td>z</td></tr></tbody></table>', [['insertOrderedList']], '<table><tbody><tr><td>a<br>b</td><td>z</td></tr></tbody></table>', 'CF'],
    ['<div><ol><li>[a]</li></ol></div>', [['formatBlock', 'div']], '<div><ol><li>a</li></ol></div>', 'CF'],
    ['<p>{}</p>', [['insertOrderedList'], ['insertText', 'x']], '<ol><li>x</li></ol>', 'F'],
    ['<p>{}</p>', [['formatBlock', 'h1'], ['insertText', 'x']], '<h1>x</h1>', 'F']
  )
  shapes(
    'joins a space its element keeps to the block before it',
    ['<div style="white-space:pre"><p>a[]</p> <p><br></p></div>', [['forwardDelete']], '<div style="white-space:pre"><p>a </p><p><br></p></div>', 'CF']
  )
  shapes(
    'leaves an item of a list selected whole',
    ['{<ul><li>a</li><li>b</li></ul>}', [['insertText', 'x']], '<ul><li>x</li></ul>', 'CF'],
    ['{<ul><li>a</li><li>b</li></ul>}', [['delete'], ['insertText', 'x']], '<ul><li>x</li></ul>', 'CF'],
    ['{<ul><li>a</li><li>b</li></ul>}', [['insertParagraph']], '<div><br></div>', 'CF'],
    ['<ul>{<li>a</li><li>b</li>}</ul>', [['insertText', 'x']], '<ul><li>x</li></ul>', 'CF']
  )
  shapes(
    'keeps the spaces at the ends of the lines an inserted block parts',
    ['<p>a []b</p>', [['insertHTML', '<h2>q</h2>']], '<p>a&nbsp;</p><h2>q</h2><p>b</p>', 'CF'],
    ['<p>a[] b</p>', [['insertHTML', '<h2>q</h2>']], '<p>a</p><h2>q</h2><p>&nbsp;b</p>', 'CF']
  )
  shapes(
    'takes a link off the part of it that is selected, and of none a caret is in',
    ['<a href="u">a[b]c</a>', [['unlink']], '<a href="u">a</a>b<a href="u">c</a>', 'CF'],
    ['<a href="u">a<b>[b]</b>c</a>', [['unlink']], '<a href="u">a</a><b>b</b><a href="u">c</a>', 'CF'],
    ['<p><a href="u">a[b</a></p><p><a href="v">c]d</a></p>', [['unlink']], '<p><a href="u">a</a>b</p><p>c<a href="v">d</a></p>', 'CF'],
    ['<a href="u">a[]bc</a>', [['unlink']], '<a href="u">abc</a>', 'CF']
  )
  shapes(
    'links what is typed where a link was made, but nothing past a break or an image, nor on an empty line',
    ['a[]b', [['createLink', 'u'], ['insertText', 'x']], 'a<a href="u">x</a>b', 'C'],
    ['<p>a[]b</p>', [['createLink', 'u'], ['insertLineBreak'], ['insertText', 'x']], '<p>a<br>xb</p>', 'CF'],
    ['<p>a[]b</p>', [['createLink', 'u'], ['insertParagraph'], ['insertText', 'x']], '<p>a</p><p>xb</p>', 'CF'],
    ['<p>a[]b</p>', [['createLink', 'u'], ['insertImage', 'i.png'], ['insertText', 'x']], '<p>a<img src="i.png">xb</p>', 'CF'],
    ['<p>{}<br></p>', [['createLink', 'u'], ['insertText', 'x']], '<p>x</p>', 'CF']
  )
  shapes(
    'sets a value on the font that holds the text, or that it is',
    ['a[b]c', [['foreColor', 'red'], ['fontSize', '5'], ['foreColor', 'blue']], 'a<font size="5" color="#0000ff">b</font>c', 'CF'],
    ['x<font color="red"><b>[b]</b></font>y', [['fontSize', '5']], 'x<font color="red" size="5"><b>b</b></font>y', 'CF'],
    ['x[<font size="5">b</font>]y', [['foreColor', 'red']], 'x<font size="5" color="#ff0000">b</font>y', 'CF'],
    ['<font color="blue">[a<b>b]</b></font>', [['fontSize', '5']], '<font color="blue" size="5">a<b>b</b></font>', 'CF'],
    ['<font color="red">a[b]c</font>', [['fontSize', '5']], '<font color="red">a<font size="5">b</font>c</font>', 'CF']
  )
  shapes(
    'sets a style on the span that holds the text, and on any element that is all its block holds',
    ['a[b]c', [['styleWithCSS', 'true'], ['foreColor', 'red'], ['bold']], 'a<span style="color: red; font-weight: bold;">b</span>c', 'CF'],
    ['a[b]c', [['fontSize', '5'], ['backColor', 'red']], 'a<font size="5" style="background-color: red;">b</font>c', 'CF'],
    ['<p><b>[b<i>c]</i></b></p>', [['styleWithCSS', 'true'], ['foreColor', 'red']], '<p><b style="color: red;">b<i>c</i></b></p>', 'CF'],
    ['<p>[a</p><p><b>b</b></p><p>c]</p>', [['styleWithCSS', 'true'], ['foreColor', 'red']], '<p><span style="color: red;">a</span></p><p><b style="color: red;">b</b></p><p><span style="color: red;">c</span></p>', 'CF'],
    ['<p><b>[b</b><i>c]</i></p>', [['styleWithCSS', 'true'], ['foreColor', 'red']], '<p><span style="color: red;"><b>b</b><i>c</i></span></p>', 'CF'],
    ['x<b>[b]</b>y', [['styleWithCSS', 'true'], ['foreColor', 'red']], 'x<b><span style="color: red;">b</span></b>y', 'F'],
    ['<p>[foo</p><p><br></p><p>bar]</p>', [['styleWithCSS', 'true'], ['bold']], '<p><span style="font-weight: bold;">foo</span></p><p><span style="font-weight: bold;"><br></span></p><p><span style="font-weight: bold;">bar</span></p>', 'CF']
  )
  shapes(
    'styles the text a deletion left a caret for alone',
    ['foo<sup>[bar]</sup>baz', [['delete'], ['insertText', 'x']], 'foo<sup>x</sup>baz', 'CF'],
    ['<p>aa<b>b[]</b>c</p>', [['delete'], ['insertText', 'x']], '<p>aa<b>x</b>c</p>', 'C'],
    ['<p>aa<b>b[]</b>c</p>', [['delete'], ['delete'], ['insertText', 'x']], '<p>axc</p>', 'CF'],
    ['<p><b>b[]</b></p>', [['delete'], ['insertText', 'x']], '<p><b>x</b></p>', 'CF']
  )
  shapes(
    'takes a run of white space back through the elements it is in, and shows the line a last line feed leaves',
    ['<b>foo </b> []bar', [['delete']], '<b>foo</b>bar', 'CF'],
    ['foo <b> </b> []bar', [['delete']], 'foobar', 'CF'],
    [
      %(<pre>foo\nb[]</pre>),
      [['delete']],
      %(<pre>foo\n<br></pre>),
      'CF'
    ]
  )
  shapes(
    'puts an image outside the inline styles it is in',
    ['<p><b><i>A[]B</i></b></p>', [['insertImage', 'i.png']], '<p><b><i>A</i></b><img src="i.png"><b><i>B</i></b></p>', 'CF'],
    ['<p><b>A[]</b></p>', [['insertImage', 'i.png']], '<p><b>A</b><img src="i.png"></p>', 'CF']
  )
  shapes(
    'leaves bare lines of the items a list is taken off, and changes the kind of no list but theirs',
    ['<ol><li>[a</li><li>b]</li></ol>', [['insertOrderedList']], 'a<br>b', 'CF'],
    ['<ol><li>a</li><li>b[]</li></ol>', [['outdent']], '<ol><li>a</li></ol>b', 'CF'],
    ['<ul><li>a<ul><li>b[]</li><li>c</li></ul></li></ul>', [['insertOrderedList']], '<ul><li>a<ol><li>b</li></ol><ul><li>c</li></ul></li></ul>', 'CF'],
    ['<ol><ol><li>[a]</li></ol></ol>', [['insertUnorderedList']], '<ol><ul><li>a</li></ul></ol>', 'CF']
  )
  # (…over the draft, which moves every sublist out of its item first)
  shapes(
    'leaves a sublist in its item as that is made one of another list, and changes its kind where the selection reaches into it',
    ['<ul><li>[a]<ul><li>b</li></ul></li><li>c</li></ul>', [['insertOrderedList']], '<ol><li>a<ul><li>b</li></ul></li></ol><ul><li>c</li></ul>', 'C'],
    ['<ul><li>a<ul><li>b</li></ul>[x]</li><li>c</li></ul>', [['insertOrderedList']], '<ol><li>a<ul><li>b</li></ul>x</li></ol><ul><li>c</li></ul>', 'C'],
    ['<ol><li>[a<ul><li>b]</li></ul></li><li>c</li></ol>', [['insertUnorderedList']], '<ul><li>a<ul><li>b</li></ul></li></ul><ol><li>c</li></ol>', 'CF'],
    ['<ul><li>[a<ul><li>b]</li><li>c</li></ul></li><li>d</li></ul>', [['insertOrderedList']], '<ol><li>a<ol><li>b</li></ol><ul><li>c</li></ul></li></ol><ul><li>d</li></ul>', 'C'],
    ['<ul><li>a<ul><li>[b</li></ul>c]</li><li>d</li></ul>', [['insertOrderedList']], '<ol><li>a<ol><li>b</li></ol>c</li></ol><ul><li>d</li></ul>', 'C'],
    ['<ol><li>[a<ul><li>b</li></ul></li><li>c]</li></ol>', [['insertUnorderedList']], '<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>', 'CF'],
    ['<ul><li>{<ul><li>b</li></ul>}x</li><li>c</li></ul>', [['insertOrderedList']], '<ul><li><ol><li>b</li></ol>x</li><li>c</li></ul>', 'CF']
  )
  shapes(
    'outdents an item within the sublist it is in, which stays in its item',
    ['<ul><li>x<ul><li>p</li><ul><li>[]a</li></ul></ul></li><li>c</li></ul>', [['outdent']], '<ul><li>x<ul><li>p</li><li>a</li></ul></li><li>c</li></ul>', 'CF'],
    ['<ul><li>x<ul><li>p</li><ul><li>[]a</li><li>b</li></ul></ul>y</li></ul>', [['outdent']], '<ul><li>x<ul><li>p</li><li>a</li><ul><li>b</li></ul></ul>y</li></ul>', 'CF']
  )
  shapes(
    'indents the item of a list whose lines are not all selected, or whose sublist it holds, in a list, and not the list in a quotation',
    ['<ul><li>f<br>[]g</li></ul>', [['indent']], '<ul><ul><li>f<br>g</li></ul></ul>', 'CF'],
    ['<ul><li>q<br>fo[o</li><li>g]h</li></ul>', [['indent']], '<ul><ul><li>q<br>foo</li><li>gh</li></ul></ul>', 'CF'],
    ['<ul><li>[f</li><li>h]<ul><li>g</li></ul></li></ul>', [['indent']], '<ul><ul><li>f</li><li>h<ul><li>g</li></ul></li></ul></ul>', 'CF'],
    ['<ul><li>k</li><li>[f<br>]g</li></ul>', [['indent']], '<ul><li>k</li><ul><li>f<br>g</li></ul></ul>', 'CF'],
    ['<ul><li>[f<br>g]</li></ul>', [['indent']], '<blockquote><ul><li>f<br>g</li></ul></blockquote>', 'F']
  )
  shapes(
    'keeps the `<br>` that ends the line of an item taken out of its list before the rest of it',
    ['<ol><li>[]a<br></li><li>b</li></ol>', [['insertOrderedList']], 'a<br><ol><li>b</li></ol>', 'CF'],
    ['<ol><li>b[c</li><li>e]<br></li><li>d</li></ol>', [['outdent']], 'bc<br>e<br><ol><li>d</li></ol>', 'CF']
  )
  shapes(
    'makes a list of its own, and none of the one before it, of a list of one item the caret is in',
    ['<ol><li>x</li></ol><ul><li>[]a</li></ul>', [['insertOrderedList']], '<ol><li>x</li></ol><ol><li>a</li></ol>', 'CF'],
    ['<ol><li>x</li></ol><ul><li>[]a</li></ul><ol><li>y</li></ol>', [['insertOrderedList']], '<ol><li>x</li></ol><ol><li>a</li><li>y</li></ol>', 'C'],
    ['<ol><li>x</li></ol><ul><li>[a]</li></ul>', [['insertOrderedList']], '<ol><li>x</li><li>a</li></ol>', 'C'],
    ['<ul> <li>b[]</li> <li>c</li> </ul>', [['insertOrderedList'], ['insertUnorderedList']], '<ul> <li>b</li> <li>c</li> </ul>', '']
  )
  shapes(
    'takes a caret after a `<br>` alone on its line to be on that line',
    ['<br>{}', [['insertOrderedList']], '<ol><li><br></li></ol>', 'CF'],
    ['<div><br>{}</div>', [['insertOrderedList']], '<div><ol><li><br></li></ol></div>', 'CF'],
    ['<br>{}<p>x</p>', [['formatBlock', 'p']], '<p><br></p><p>x</p>', 'F']
  )
  shapes(
    'indents an item without taking the one before it apart, and outdents it back',
    ['<ul><li>a<ul><li>b</li></ul></li><li>c[]</li></ul>', [['indent']], '<ul><li>a<ul><li>b</li></ul></li><ul><li>c</li></ul></ul>', 'CF'],
    ['<ul><li>a</li><li>b[]</li></ul>', [['indent'], ['outdent']], '<ul><li>a</li><li>b</li></ul>', 'CF']
  )
  shapes(
    'makes a list in the `div` whose line it is, and beside the `<br>` before it',
    ['<div class="k">a[]</div>', [['insertUnorderedList']], '<div class="k"><ul><li>a</li></ul></div>', 'CF'],
    ['<div>a[]</div><div>b</div>', [['insertUnorderedList']], '<div><ul><li>a</li></ul></div><div>b</div>', 'CF'],
    ['<div>[a</div><div>b]</div>', [['insertUnorderedList']], '<ul><li>a</li><li>b</li></ul>', 'F'],
    ['a<br>b[]<br>c', [['insertUnorderedList']], 'a<br><ul><li>b</li></ul>c', 'CF']
  )
  shapes(
    'makes the items of a list inserted in an item its siblings',
    ['<ul><li>a[]b</li></ul>', [['insertHTML', '<ul><li>q</li></ul>']], '<ul><li>a</li><li>q</li><li>b</li></ul>', 'CF'],
    ['<ul><li>{}<br></li></ul>', [['insertHTML', '<ul><li>q</li></ul>']], '<ul><li>q</li></ul>', 'CF']
  )
  shapes(
    'takes a quotation off whole, and leaves a margin that is no indentation',
    ['<blockquote class="k"><p>a[]</p></blockquote>', [['outdent']], '<p>a</p>', 'CF'],
    ['<div style="margin-left:40px">a[]</div>', [['outdent']], '<div style="margin-left:40px">a</div>', 'CF'],
    ['<blockquote>a</blockquote><p>b[]</p>', [['indent']], '<blockquote>a</blockquote><blockquote><p>b</p></blockquote>', 'F']
  )
  shapes(
    'aligns the blocks there are, by their style',
    ['<p>a[]</p>', [['justifyCenter']], '<p style="text-align: center;">a</p>', 'C'],
    ['<h1>[a</h1><p>b]</p>', [['justifyRight']], '<h1 style="text-align: right;">a</h1><p style="text-align: right;">b</p>', 'C'],
    ['<p>a[]</p>', [['justifyCenter'], ['justifyLeft']], '<p style="text-align: left;">a</p>', 'C'],
    ['a[]', [['justifyCenter']], '<div style="text-align: center;">a</div>', 'C']
  )
  shapes(
    'leaves no empty block where the deletion takes a nested one whole',
    ['<ul><li>[a<ul><li>b]</li></ul></li></ul>', [['delete']], '<ul><li><br></li></ul>', 'CF'],
    ['<ul><li>[a<ul><li>b]</li></ul></li></ul>', [['insertText', 'x']], '<ul><li>x</li></ul>', 'CF'],
    ['<ul><li>[a<ul><li>b]</li></ul></li></ul>', [['insertParagraph']], '<div><br></div>', 'CF'],
    ['<ul><li>[a<ul><li>b]</li></ul></li></ul>', [['insertLineBreak']], '<ul><li><br><br></li></ul>', 'CF'],
    ['<ul><li>[a<ul><li>b]c</li></ul></li></ul>', [['delete']], '<ul><li><ul><li>c</li></ul></li></ul>', 'CF'],
    ['<ul><li>[a<ul><li>b]c</li></ul></li></ul>', [['insertText', 'x']], '<ul><li><ul><li>xc</li></ul></li></ul>', 'CF'],
    ['<blockquote>[a<p>b]</p></blockquote>', [['delete']], '<blockquote><br></blockquote>', 'CF'],
    ['[a<p>b]</p>', [['insertText', 'x']], 'x', 'CF'],
    ['[a<p>b]c</p>', [['delete']], '<p>c</p>', 'CF'],
    ['x<br><br><p>[]d</p>', [['delete']], 'x<br><p>d</p>', 'CF'],
    ['<ul>{<li>b]</li></ul>', [['insertText', 'x']], '<ul><li>x</li></ul>', 'CF'],
    ['<ul><li>x</li>{<li>b]</li><li>c</li></ul>', [['insertText', 'q']], '<ul><li>x</li><li>q</li><li>c</li></ul>', 'C'],
    ['<dl>{<dt>b]</dt></dl>', [['insertText', 'q']], '<dl><dt>q</dt></dl>', 'CF'],
    ['<ul>{<li>b]</li></ul>', [['insertParagraph'], ['insertText', 'q']], '<div>q</div>', 'CF'],
    ['[a<p>b]<br><br></p>', [['delete']], '<p><br><br></p>', 'CF'],
    ['<ul><li>[a<ul><li>b]<br><br></li></ul></li></ul>', [['delete'], ['insertText', 'q']], '<ul><li><ul><li>q<br><br></li></ul></li></ul>', 'CF']
  )
  shapes(
    'takes a paragraph Enter left empty back whole, its styles too',
    ['<p><b>x[]</b></p>', [['insertParagraph'], ['delete']], '<p><b>x</b></p>', 'CF'],
    ['<p><b><i>x[]</i></b></p>', [['insertParagraph'], ['delete'], ['insertText', 'q']], '<p><b><i>xq</i></b></p>', 'CF'],
    ['<h1><i>x[]</i></h1>', [['insertParagraph'], ['delete']], '<h1><i>x</i></h1>', 'CF'],
    ['<p><b>[]x</b></p>', [['insertParagraph'], ['delete'], ['insertText', 'q']], '<p><b>qx</b></p>', 'CF'],
    ['<p>x[]</p><p><b><br></b></p>', [['forwardDelete']], '<p>x</p>', 'CF'],
    ['<p><br></p><p>{}<select><option>v</option></select>y</p>', [['delete']], '<p><select><option>v</option></select>y</p>', 'CF']
  )
  shapes(
    'keeps a heading beside those made of its name',
    ['<h1>[a</h1><h1>b]</h1>', [['formatBlock', 'h1']], '<h1>a</h1><h1>b</h1>', 'CF'],
    ['<h1>[a</h1><p>b]</p>', [['formatBlock', 'h1']], '<h1>a</h1><h1>b</h1>', 'CF'],
    ['<p>[a</p><h1>b]</h1>', [['formatBlock', 'h1']], '<h1>a</h1><h1>b</h1>', 'CF'],
    ['<p>[a</p><p>b]</p>', [['formatBlock', 'h1']], '<h1>a<br>b</h1>', 'C'],
    ['<h1>[a<br>b]</h1>', [['formatBlock', 'h1']], '<h1>a<br>b</h1>', 'F']
  )
  shapes(
    'types in the styles of what a deletion took whole, and in none of what an empty insertion took',
    ['<p>a<b>[c]</b>b</p>', [['insertText', ''], ['insertText', 'q']], '<p>aqb</p>', 'CF'],
    ['<p>a<b>[c]</b>b</p>', [['insertHTML', ''], ['insertText', 'q']], '<p>aqb</p>', 'CF'],
    ['<p>a<b>[c]</b>b</p>', [['delete'], ['insertText', 'q']], '<p>a<b>q</b>b</p>', 'CF'],
    ['<p>a[<b>c</b>]b</p>', [['delete'], ['insertText', 'q']], '<p>a<b>q</b>b</p>', 'CF'],
    ['<p>a[<b>c]d</b>b</p>', [['delete'], ['insertText', 'q']], '<p>aq<b>d</b>b</p>', 'C'],
    ['<p>a[<b>c]d</b>b</p>', [['insertText', 'q']], '<p>a<b>qd</b>b</p>', 'CF'],
    ['<p>{<b>c]d</b>b</p>', [['delete'], ['insertText', 'q']], '<p><b>qd</b>b</p>', 'CF']
  )
  shapes(
    'leaves the rest of a link where it went',
    ['<p><a href=u>li[]nk</a></p>', [['createLink', 'n'], ['insertText', 'x']], '<p><a href="u">lixnk</a></p>', 'F'],
    ['<p>[a <a href=u>li]nk</a></p>', [['createLink', 'n']], '<p><a href="n">a li</a><a href="u">nk</a></p>', 'C'],
    ['<p><a href=u>li[nk</a> b]</p>', [['createLink', 'n']], '<p><a href="u">li</a><a href="n">nk b</a></p>', 'C'],
    ['<p><a href=u>l[in]k</a></p>', [['createLink', 'n']], '<p><a href="u">l</a><a href="n">in</a><a href="u">k</a></p>', 'C'],
    ['<p><a href=u>li[]nk</a></p>', [['unlink']], '<p><a href="u">link</a></p>', 'CF'],
    ['<p><a href=u>a{<img>}b</a></p>', [['createLink', 'n']], '<p><a href="u">a</a><a href="n"><img></a><a href="u">b</a></p>', 'C'],
    ['<p>a{<img><a href=u>b]c</a></p>', [['createLink', 'n']], '<p>a<a href="n"><img>b</a><a href="u">c</a></p>', 'C'],
    ['<p><font color=red>a<a href=u>b[c]d</a></font></p>', [['createLink', 'n'], ['delete'], ['insertText', 'q']], '<p><font color="red">a<a href="u">b</a>q<a href="u">d</a></font></p>', 'C']
  )
  shapes(
    'types a space beside an element as one that shows',
    ['<p><a href=u>link[]</a></p>', [['insertText', ' '], ['insertText', 'q']], '<p><a href="u">link</a>&nbsp;q</p>', 'CF'],
    ['<p>a[]<b>x</b></p>', [['insertText', ' ']], '<p>a&nbsp;<b>x</b></p>', 'CF'],
    ['<p>a<b>x</b>[]b</p>', [['insertHTML', '<span contenteditable="false">@m</span>&nbsp;'], ['insertText', 'q']], '<p>a<b>x</b><span contenteditable="false">@m</span>&nbsp;qb</p>', 'CF'],
    ['<p>a[]b</p>', [['insertText', ' ']], '<p>a b</p>', 'CF'],
    ['<p>a[x]b</p>', [['bold'], ['bold'], ['insertText', ' '], ['insertText', 'q']], '<p>a qb</p>', 'CF'],
    ['<p>a[x]b</p>', [['bold'], ['bold'], ['insertText', ' '], ['insertHTML', '<i>z</i>']], '<p>a&nbsp;<i>z</i>b</p>', 'CF'],
    ['<p>a [x] b</p>', [['insertHTML', '<i>z</i>']], '<p>a&nbsp;<i>z</i>&nbsp;b</p>', 'CF'],
    ['<p>a []b</p>', [['formatBlock', 'pre'], ['insertHTML', '<i>z</i>']], '<pre>a <i>z</i>b</pre>', 'CF']
  )
  shapes(
    'takes the block a selection from before a block ends in with it, but keeps the item one starts at',
    ['{<hr><p>a]</p>', [['insertText', 'q']], 'q', 'CF'],
    ['{<hr><p>a]</p>', [['delete']], '<br>', 'CF'],
    ['{<hr><p>a]b</p>', [['insertText', 'q']], '<p>qb</p>', 'CF'],
    ['<p>x</p>{<hr><p>a]</p>', [['insertText', 'q']], '<p>x</p>q', 'CF'],
    ['{<table><tr><td>z</td></tr></table><p>a]</p>', [['insertText', 'q']], 'q', 'CF'],
    ['{<p>z</p><ul><li>a]</li></ul>', [['insertText', 'q']], 'q', 'F'],
    ['{<p>a}</p><p>b</p>', [['delete']], '<br><p>b</p>', 'F'],
    ['{<p>a]</p>b', [['insertText', 'q']], 'qb', 'F'],
    ['x{<p>a]</p>b', [['insertText', 'q']], 'xq<br>b', 'C'],
    ['<ul>{<li>b</li><li>c]</li></ul>', [['insertText', 'q']], '<ul><li>q</li></ul>', 'CF'],
    ['<ul>{<li>b</li><li>c] </li></ul>', [['insertText', 'q']], '<ul><li>q</li></ul>', 'CF'],
    ['<ol>{<li>a</li><li><p>b]</p></li></ol>', [['insertText', 'q']], '<ol><li>q</li></ol>', 'CF'],
    ['<ul>{<li><img><br>}</li></ul>', [['delete'], ['insertText', 'q']], '<ul><li>q</li></ul>', 'CF'],
    ['<dl>{<dt>a</dt><dd>b]</dd></dl>', [['insertText', 'q']], '<dl><dt>q</dt></dl>', 'CF'],
    ['<dl>{<dt>a</dt><dd>b]c</dd></dl>', [['insertText', 'q']], '<dl><dd>qc</dd></dl>', 'CF'],
    ['<ul>{<li>a</li></ul><p>b]c</p>', [['insertText', 'q']], '<ul><li>qc</li></ul>', 'CF'],
    ['<ul><li>{<h1>z</h1><p>a]</p></li></ul>', [['insertText', 'q']], '<ul><li><h1>q</h1></li></ul>', 'CF'],
    ['{<p>a}</p>', [['bold'], ['insertText', 'q']], '<p><b>q</b></p>', 'CF'],
    ['{<p><img>}</p>', [['bold'], ['insertLineBreak']], '<p><br><br></p>', 'CF'],
    ['{<p><b>a}</b></p>', [['removeFormat'], ['insertText', 'q']], 'q', 'F']
  )
  shapes(
    'types over what it linked in the link, but out of one that took part of another',
    ['<p>x[b]c</p>', [['createLink', 'n'], ['insertText', 'q']], '<p>x<a href="n">q</a>c</p>', 'C'],
    ['<p><a href=u>a[b<br>}</a></p>', [['createLink', 'n'], ['insertText', 'q']], '<p><a href="u">a</a><a href="n">q</a><a href="u"><br></a></p>', 'C'],
    ['<p>[x<a href=u>b]c</a></p>', [['createLink', 'n'], ['insertText', 'q']], '<p>q<a href="u">c</a></p>', 'CF'],
    ['<p>z<a href=u>a[b</a>c]</p>', [['createLink', 'n'], ['insertText', 'q']], '<p>z<a href="u">a</a>q</p>', 'CF']
  )
  shapes(
    'types over the end of a line, and from the end of a styled text',
    ['<p>[xb]<br></p>', [['insertText', 'q']], '<p>q<br></p>', 'CF'],
    ['<p>[xb]<br></p>', [['delete'], ['insertText', 'q']], '<p>q</p>', 'CF'],
    ['[a<p>b] </p>', [['insertText', 'q']], 'q', 'CF'],
    ['<b>x{</b><p>a]</p>', [['insertText', 'q']], '<b>xq</b>', 'CF']
  )

  shapes(
    'takes a block selected whole before an item with it, and leaves the item in its list',
    ['<p>[a</p><ul><li>]b</li></ul>', [['delete']], '<ul><li>b</li></ul>', 'CF'],
    ['<ol><li>a</li></ol><p>[b</p><ol><li>]c</li></ol>', [['delete']], '<ol><li>a</li></ol><ol><li>c</li></ol>', 'CF'],
    ['<dl><dt>x</dt><dt>[a</dt></dl><ul><li>]b</li></ul>', [['delete']], '<dl><dt>x</dt></dl><ul><li>b</li></ul>', 'C'],
    ['<dl><dd>[a</dd></dl><ul><li>]b</li></ul>', [['delete']], '<dl><dd>b</dd></dl>', 'C'],
    ['<ul><li>[a</li></ul><div>b]</div>', [['delete']], '<ul><li><br></li></ul>', 'CF']
  )
  shapes(
    'takes back an empty block that nothing is before, its line left',
    ['<h1>{}<br></h1>', [['delete']], '<br>', 'F'],
    ['<ul><li>{}<br></li><li>b</li></ul>', [['delete']], '<br><ul><li>b</li></ul>', 'F'],
    ['{a}<p>b</p>', [['delete']], '<br><p>b</p>', 'CF'],
    ['<ul><li>a</li><li contenteditable="false">x</li></ul><p>[]b</p>', [['delete']], '<ul><li>ab</li></ul>', 'C']
  )
  shapes(
    'takes no island in a block beside a place between blocks',
    ['<p>a</p><blockquote><div contenteditable="false">x</div></blockquote>{}', [['delete']],
     '<p>a</p><blockquote><div contenteditable="false">x</div></blockquote>', 'CF'],
    ['<ul><li>a</li></ul><ul><li contenteditable="false">x</li></ul>{}', [['delete']],
     '<ul><li>a</li></ul><ul><li contenteditable="false">x</li></ul>', 'CF'],
    ['<p>a</p><div><div contenteditable="false">x</div></div>{}<p>b</p>', [['delete']],
     '<p>a</p><div><div contenteditable="false">x</div></div><p>b</p>', 'F'],
    ['<blockquote>{}<div contenteditable="false">x</div></blockquote><p>b</p>', [['forwardDelete']],
     '<blockquote><div contenteditable="false">x</div></blockquote><p>b</p>', 'C'],
    ['<p>a</p><blockquote><div contenteditable="false">x</div></blockquote><p>[]b</p>', [['delete']], '<p>ab</p>', 'C']
  )
  shapes(
    'puts what comes after the `<br>` that ends a block before it',
    ['<p>a<br>{}</p>', [['insertText', 'q']], '<p>aq<br></p>', 'C'],
    ['<p>a<br>{}</p>', [['insertHTML', '<i>q</i>']], '<p>a<i>q</i><br></p>', 'C'],
    ['<p>a<br>{}</p>', [['insertImage', 'i']], '<p>a<img src="i"><br></p>', 'C'],
    ['<p>a<br>{}</p>', [['insertHTML', '<ul><li>q</li></ul>']], '<p>a<br></p><ul><li>q</li></ul>', 'CF'],
    ['<p>a<br>{}</p>', [['insertHTML', '<hr>']], '<p>a<br></p><hr>', 'CF'],
    ['<p>a[]<br></p>', [['insertHTML', '<h2>q</h2>']], '<p>a<br></p><h2>q</h2>', 'CF'],
    ['<p>a[]<br></p>', [['insertHorizontalRule']], '<p>a<br></p><hr>', 'CF'],
    ['<div>a<br>{}</div>', [['insertHTML', '<p>q</p>']], '<div>a<br><p>q</p></div>', 'F']
  )
  shapes(
    'leaves the caret in the text after a line break',
    ['<p>a[]<b>c</b></p>', [['insertLineBreak'], ['insertText', 'q']], '<p>a<br><b>qc</b></p>', 'CF'],
    ['<p>a<br>{}<b>c</b></p>', [['insertText', 'q']], '<p>a<br>q<b>c</b></p>', 'F']
  )
  shapes(
    'drops the hidden spaces of a line a line feed ends',
    ["<div style=\"white-space: pre-line\">[a] \nb</div>", [%w[delete]], "<div style=\"white-space: pre-line\">\nb</div>", 'CF'],
    ["<div style=\"white-space: pre-line\">c[a] \nb</div>", [["insertText", " "]], "<div style=\"white-space: pre-line\">c&nbsp;\nb</div>", 'CF'],
    ["<div style=\"white-space: pre-line\">c\n [a]\nb</div>", [%w[delete]], "<div style=\"white-space: pre-line\">c\n\nb</div>", 'CF'],
    ["<div style=\"white-space: pre-line\">c [a]\nb</div>", [%w[delete]], "<div style=\"white-space: pre-line\">c&nbsp;\nb</div>", 'CF']
  )
  shapes(
    'leaves the `<br>` that ends a line out of the style beside it',
    ['<p><b>a</b>[b]<br>c</p>', [['bold']], '<p><b>ab</b><br>c</p>', 'CF'],
    ['<p><b>a</b>[b]<br></p>', [['bold']], '<p><b>ab</b><br></p>', 'CF'],
    ['<p>[b]<br><b>c</b></p>', [['bold']], '<p><b>b</b><br><b>c</b></p>', 'CF'],
    ['<p><b>a</b>[b<br>c]</p>', [['bold']], '<p><b>ab<br>c</b></p>', 'CF'],
    ['<p><b>a</b>{}<br>c</p>', [['bold'], ['insertText', 'q']], '<p><b>aq</b><br>c</p>', 'F']
  )
  shapes(
    "types beside a link in the styles it holds the caret's text in",
    ['<p><a href="u"><b>a[]</b></a></p>', [['insertText', 'q']], '<p><a href="u"><b>a</b></a><b>q</b></p>', 'F'],
    ['<p><a href="u"><b id="i">a[b</b></a>c]d</p>', [['delete'], ['insertText', 'q']], '<p><a href="u"><b id="i">a</b></a><b>q</b>d</p>', 'CF']
  )
  shapes(
    'splits a span round what loses one of its lines',
    ['<span style="text-decoration: underline line-through">a[b]c</span>', [['underline']],
     '<span style="text-decoration: underline line-through">a</span><span style="text-decoration: line-through;">b</span><span style="text-decoration: underline line-through">c</span>', 'F'],
    ['<span style="font-weight: bold">[abc]</span>', [['bold']], 'abc', 'CF']
  )
  shapes(
    'sets the size a value starts with',
    ['a[b]c', [%w[fontSize 15px]], 'a<font size="7">b</font>c', 'CF'],
    ['a[b]c', [%w[fontSize 2em]], 'a<font size="2">b</font>c', 'CF'],
    ['a[b]c', [%w[fontSize x]], 'abc', 'CF']
  )
  shapes(
    'puts a paragraph round an <xmp>, and in the place of an <hgroup>',
    ['<xmp>[a]</xmp>', [%w[formatBlock p]], '<p><xmp>a</xmp></p>', 'CF'],
    ['<hgroup>[a]</hgroup>', [%w[formatBlock p]], '<p>a</p>', 'CF']
  )
  shapes(
    'leaves the white space round the items of a list, and gives a list the direction of its blocks',
    ['<ol><li>a</li><li>[b]</li> <li>c</li></ol>', [['indent']], '<ol><li>a</li><ol><li>b</li></ol> <li>c</li></ol>', 'CF'],
    ['<ol> <li>a</li> <li>[b]</li></ol>', [['outdent']], '<ol> <li>a</li> </ol>b', 'CF'],
    ['<p dir="rtl">[a</p><p dir="rtl">b]</p>', [['insertOrderedList']], '<ol dir="rtl"><li>a</li><li>b</li></ol>', 'F']
  )

  shapes(
    'says the margins of a quotation an indentation makes, where styles are asked for',
    ['<p>[abc]</p>', [%w[styleWithCSS true], ['indent']], '<blockquote style="margin: 0 0 0 40px; border: none; padding: 0px"><p>abc</p></blockquote>', 'C'],
    ['<p>[abc]</p>', [%w[styleWithCSS true], ['indent'], ['outdent']], '<p>abc</p>', 'CF'],
    ['<blockquote><p>a[b]</p><p>c</p></blockquote>', [%w[styleWithCSS true], ['outdent']], '<p>ab</p><blockquote><p>c</p></blockquote>', 'F']
  )
  shapes(
    'leaves the white space beside what it indents out of the quotation',
    ['<blockquote><p>a</p></blockquote> <p>[b]</p> <p>c</p>', [['indent']], '<blockquote><p>a</p></blockquote> <blockquote><p>b</p></blockquote> <p>c</p>', 'F']
  )
  shapes(
    'leaves the white space between blocks and round list items as it is written',
    ["<ul>\n<li>x</li>\n<li>[a]</li>\n</ul>", [%w[indent]], "<ul>\n<li>x</li>\n<ul><li>a</li></ul>\n</ul>", 'CF'],
    ["<ul>\n<li>[x</li>\n<li>a]</li>\n</ul>", [%w[indent]], "<ul>\n<ul><li>x</li>\n<li>a</li></ul>\n</ul>", 'F'],
    ["<p>x</p>\n<p>[a]</p>\n<p>y</p>", [%w[indent]], "<p>x</p>\n<blockquote><p>a</p></blockquote>\n<p>y</p>", 'F'],
    ["<p>x</p>\n<p>[a]</p>\n<p>y</p>", [%w[formatBlock p]], "<p>x</p>\n<p>a</p>\n<p>y</p>", 'CF'],
    ["<p>x</p>\n<p>[a]</p>\n<p>y</p>", [%w[formatBlock h1]], "<p>x</p>\n<h1>a</h1>\n<p>y</p>", 'CF'],
    ["<div>\n<p>[a]</p>\n</div>", [%w[formatBlock p]], "<div>\n<p>a</p>\n</div>", 'CF'],
    ["<p>x</p>\n<p>[a]</p>\n<p>y</p>", [%w[insertOrderedList]], "<p>x</p>\n<ol><li>a</li></ol>\n<p>y</p>", 'F'],
    ["<p>[a</p>\n<p>b]</p>\n<p>y</p>", [%w[formatBlock pre]], "<pre>a<br>b</pre>\n\n<p>y</p>", 'C']
  )
  # (…where Firefox leaves the blank rest of the list on either side, and Chrome makes a list of each item of part of one)
  shapes(
    'makes one list of the other kind of the items it takes, whatever white space is between them',
    ["<ul>\n<li>[x</li>\n<li>a</li>\n<li>b]</li>\n</ul>", [%w[insertOrderedList]], "<ol>\n<li>x</li>\n<li>a</li>\n<li>b</li>\n</ol>"],
    ["<ul>\n<li>[x</li>\n<li>a]</li>\n<li>b</li>\n</ul>", [%w[insertOrderedList]], "<ul>\n</ul><ol><li>x</li>\n<li>a</li></ol><ul>\n<li>b</li>\n</ul>"],
    ["<ul>\n<li>x</li>\n<li>[a]</li>\n<li>b</li>\n</ul>", [%w[insertOrderedList]], "<ul>\n<li>x</li>\n</ul><ol><li>a</li></ol><ul>\n<li>b</li>\n</ul>", 'CF'],
    ['<ul><!--c--><li>[x</li><!--d--><li>a]</li><!--e--></ul>', [%w[insertOrderedList]], '<ol><!--c--><li>x</li><!--d--><li>a</li><!--e--></ol>', 'F']
  )
  shapes(
    'keeps the comments beside the items it takes out in a list that stands, and drops them where none does',
    ['<ul><!--a--><li>[x]</li></ul>', [%w[insertUnorderedList]], 'x', 'CF'],
    ['<ul><li>[x]</li><!--b--></ul>', [%w[outdent]], 'x', 'CF'],
    ['<ul><li>[x]</li><!--b--></ul>q', [%w[insertUnorderedList]], 'x<br>q', 'CF'],
    ["<ul>\n<li>[x]</li>\n</ul>", [%w[insertUnorderedList]], "<ul>\n</ul>x<ul>\n</ul>", 'F'],
    ['<ul><li>a</li><!--c--><li>[x]</li><!--d--><li>b</li></ul>', [%w[insertUnorderedList]], '<ul><li>a</li><!--c--></ul>x<ul><!--d--><li>b</li></ul>', 'F'],
    ['<ul><!--a--><li>x</li><li>[y]</li><!--b--></ul>', [%w[insertUnorderedList]], '<ul><!--a--><li>x</li><!--b--></ul>y', 'F'],
    ['<ul><li>a</li><!--c--><!--d--><li>[x]</li><!--e--><!--f--></ul>q', [%w[outdent]], '<ul><li>a</li><!--c--><!--d--><!--e--><!--f--></ul>x<br>q', 'F'],
    ['<ul><!--a--><!--b--><li>[x]</li><!--c--><li>y</li></ul>', [%w[insertUnorderedList]], 'x<ul><!--a--><!--b--><!--c--><li>y</li></ul>', 'F']
  )
  shapes(
    'leaves a comment beside what it makes a list of outside that, and one amid the lines in it',
    ['<!--a--><p>[x]</p><!--b-->', [%w[insertUnorderedList]], '<!--a--><ul><li>x</li></ul><!--b-->', 'F'],
    ['<!--a--><p>[x]</p><!--b--><p>y</p>', [%w[insertUnorderedList], %w[insertUnorderedList]], '<!--a-->x<!--b--><p>y</p>', 'F'],
    ['<ol><li>y</li><li>[x]</li></ol><!--a-->', [%w[insertUnorderedList]], '<ol><li>y</li></ol><ul><li>x</li></ul><!--a-->', 'CF'],
    ['<p>[x</p><!--a--><p>y]</p><!--b-->', [%w[insertOrderedList]], '<ol><li>x</li><!--a--><li>y</li></ol><!--b-->'],
    ['<ol><li>p</li></ol><p>[x</p><!--a--><p>y]</p>', [%w[insertOrderedList]], '<ol><li>p</li><li>x</li><!--a--><li>y</li></ol>'],
    ['<p>[a</p><!--a--><p>c]<br>d</p>', [%w[insertUnorderedList], %w[insertOrderedList]], '<ol><li>a</li><!--a--><li>c</li></ol><p>d</p>'],
    ['<ol><li>c</li><li>[e</li><!--a--></ol><!--b--><div>f]</div>', [%w[insertUnorderedList], %w[insertOrderedList]], '<ol><li>c</li><li>e</li><!--a--><!--b--><li>f</li></ol>'],
    ['<ol><li>a</li></ol><!--a--><p>[x]</p>', [%w[insertUnorderedList], %w[insertOrderedList]], '<ol><li>a</li></ol><!--a--><ol><li>x</li></ol>', 'F'],
    ['[b<!--a--><br>c<!--b-->d]', [%w[insertOrderedList]], '<ol><li>b<!--a--></li><li>c<!--b-->d</li></ol>', 'F'],
    ['<p>a<br>[b<br><!--a-->c]</p>', [%w[insertOrderedList], %w[insertOrderedList]], '<p>a</p>b<!--a--><br>c'],
    ['<b>a</b>[b<!--a-->c]', [%w[bold]], '<b>ab<!--a-->c</b>', 'C']
  )
  shapes(
    'leaves the comments round the items it takes in the list that stands, and a list none of whose items it is given as it is',
    ['<ul><li>x</li>{<!--a--><li>y]</li><li>z</li></ul>', [%w[insertUnorderedList]], '<ul><li>x</li><!--a--></ul>y<ul><li>z</li></ul>', 'F'],
    ['<ul><li>[x</li><!--a-->}<li>y</li></ul>', [%w[insertUnorderedList]], 'x<ul><!--a--><li>y</li></ul>', 'F'],
    ['<ul><li>x</li>{<!--a-->}<li>y</li></ul>', [%w[insertUnorderedList]], '<ul><li>x</li><!--a--><li>y</li></ul>', 'F'],
    ['<ul>{<!--a-->}<li>y</li></ul>', [%w[outdent]], '<ul><!--a--><li>y</li></ul>', 'F'],
    ['<ol><!--a-->{<li>b</li>}<li>c</li></ol>', [%w[outdent], %w[bold]], '<b>b</b><ol><!--a--><li>c</li></ol>', 'F'],
    ['<ol><!--a-->{<li>b</li>}<li>c</li></ol>', [%w[outdent], %w[insertText Q]], 'Q<ol><!--a--><li>c</li></ol>', 'F'],
    ['<ol><li>b</li>{<li>c</li>}<!--a--></ol><p>z</p>', [%w[outdent], %w[insertText Q]], '<ol><li>b</li><!--a--></ol>Q<p>z</p>', 'F'],
    ['<ol><li>[a<ul><li><p>c</p></li></ul></li><li>d]</li><!--a--></ol>', [%w[outdent], %w[outdent]], 'a<p>c</p><!--a-->d'],
    ['<ol><li>x<ol><li>[g]</li></ol><!--a--></li></ol>', [%w[outdent]], '<ol><li>x</li><li>g</li><!--a--></ol>']
  )
  shapes(
    'keeps the selection on what it is round as a list beside one of its ends, or the items before one, go out of theirs',
    ['<ul><li>a{<ul><li>b</li></ul>}<!--a--></li><li>d</li></ul>', [%w[insertOrderedList]], '<ul><li>a<ol><li>b</li></ol><!--a--></li><li>d</li></ul>'],
    ['<ul><li>c<ul><li>d</li></ul>{<!--a--></li><li>e]</li></ul>', [%w[outdent], %w[insertText Q]], '<ul><li>c</li><ul><li>d</li></ul>Q</ul>'],
    ["<ul><li>c<ul><li>d</li></ul>{}\n</li><li>e</li></ul>", [%w[outdent], %w[insertText Q]], '<ul><li>c</li><ul><li>d</li></ul>Q<li>e</li></ul>'],
    ["<ol><li>d<ol><li>e</li></ol>\n{</li><li>f]</li></ol>", [%w[insertUnorderedList], %w[insertUnorderedList]], "<ul><li>d<ol><li>e</li></ol>\n</li><li>f</li></ul>"],
    ["<ul><li>a<ul><li>b</li><li>[d</li></ul>\n}</li><li>c</li></ul>", [%w[insertUnorderedList], %w[insertText Q]], "<ul><li>a</li><ul><li>b</li></ul><li>Q</li>\n<li>c</li></ul>"],
    ['<ol><li>c[<ul><li>d</li></ul><!--a-->}</li><li>e</li></ol>', [%w[outdent], %w[insertText Q]], 'cQ<ol><!--a--><li>e</li></ol>'],
    ["<ol><li>[c<ul><li>d</li></ul>\n}</li><li>e</li></ol>", [%w[outdent], %w[delete]], "<br><ol>\n<li>e</li></ol>"],
    ["<ul><li>{a<ul><li>b<ul><li>c</li></ul>\n</li></ul>}</li><li>d</li></ul>", [%w[outdent]], "a<ul><li>b<ul><li>c</li></ul>\n</li><li>d</li></ul>"],
    ['<ul><li>c<ol><li>d</li></ol><!--a-->{</li><li>]e</li></ul>', [%w[insertUnorderedList], %w[insertText Q]], '<ul><li>c<ol><li>d</li></ol><!--a-->Qe</li></ul>', 'F'],
    ['<ul><li>b</li>{<li>c</li>}</ul>', [%w[insertOrderedList], %w[insertText Q]], '<ul><li>b</li></ul><ol><li>Q</li></ol>', 'CF'],
    ['<ul><li>b</li>{<li>c</li></ul>}', [%w[insertOrderedList], %w[insertText Q]], '<ul><li>b</li></ul><ol><li>Q</li></ol>', 'CF'],
    ['<ul><li>b</li>{<li>c</li><!--a--></ul>}', [%w[outdent], %w[insertText Q]], '<ul><li>b</li><!--a--></ul>Q']
  )
  shapes(
    'makes a list with no item in it one of the other kind, and leaves what it holds as it is',
    ['<ul><p>[p]</p></ul>', [%w[insertOrderedList]], '<ol><p>p</p></ol>', 'CF'],
    ["<ul>\n<p>[p]</p>\n</ul>", [%w[insertOrderedList]], "<ol>\n<p>p</p>\n</ol>"],
    ["<ul>\n<h2>[p]</h2>\n</ul>", [%w[insertOrderedList]], "<ol>\n<h2>p</h2>\n</ol>"]
  )
  shapes(
    'keeps the `<br>` that ends the last line it outdents',
    ['<blockquote>[a]<br></blockquote>', [['outdent']], 'a<br>', 'CF'],
    ['<blockquote><div>[a]<br></div></blockquote>', [['outdent']], '<div>a<br></div>', 'CF']
  )
  island = '<span contenteditable="false">A</span>'
  shapes(
    'joins two lines beside the non-editable element between them, which stays',
    ["#{island}<br>[]b", [['delete']], "#{island}b", 'CF'],
    ["<b>#{island}</b><br>[]b", [['delete']], "<b>#{island}</b>b", 'CF'],
    ["<p>#{island}<br></p><p>[]b</p>", [['delete']], "<p>#{island}b</p>", 'F'],
    ["<div>x#{island}</div><div>[]b</div>", [['delete']], "<div>x#{island}b</div>", 'C'],
    ["<ul><li>#{island}</li><li>[]b</li></ul>", [['delete']], "<ul><li>#{island}b</li></ul>", 'C'],
    ["x#{island}<div>[]b</div>", [['delete']], 'xb', 'C'],
    ["<div>b[]</div><div>#{island}x</div>", [['forwardDelete']], "<div>b#{island}x</div>", 'C'],
    ["<p>b[]<br></p><p>#{island}</p>", [['forwardDelete']], "<p>b#{island}</p>", 'C'],
    ["b[]<br>#{island}x", [['forwardDelete']], 'bx', 'CF']
  )
  shapes(
    'takes the non-editable element at the near edge of the block beside a caret between blocks',
    ["<p>a#{island}</p>{}", [['delete']], '<p>a</p>', 'C'],
    ["<ul><li>a#{island}</li></ul>{}", [['delete']], '<ul><li>a</li></ul>', 'C'],
    ["{}<p>#{island}a</p>", [['forwardDelete']], '<p>a</p>', 'C'],
    ["<p>b</p>{}<p>#{island}a</p>", [['forwardDelete']], '<p>b</p><p>a</p>', 'C'],
    ["<p>a#{island}</p><!--c-->{}", [['delete']], '<p>a</p>']
  )
  shapes(
    'leaves a quotation outdented in part its attributes',
    ['<blockquote id="q"><p>a[b]</p><p>c</p></blockquote>', [['outdent']], '<p>ab</p><blockquote id="q"><p>c</p></blockquote>', 'F'],
    ['<blockquote class="q" data-x="1"><p>a</p><p>[b]</p></blockquote>', [['outdent']], '<blockquote class="q" data-x="1"><p>a</p></blockquote><p>b</p>', 'F'],
    ['<blockquote><span>a<br>[b]</span></blockquote>', [['outdent']], '<blockquote><span>a</span></blockquote><span>b</span>', ''],
    ['<blockquote><div id="d"><p>a</p><p>[b]</p></div><p>c</p></blockquote>', [['outdent']], '<blockquote><div id="d"><p>a</p></div></blockquote><div><p>b</p></div><blockquote><p>c</p></blockquote>', ''],
    ['<blockquote> <p>[a]</p></blockquote>', [['outdent']], ' <p>a</p>', 'C']
  )
  shapes(
    'takes the line break that ends a line outdented out with it',
    ['<blockquote><div><b>[a]</b><br>c</div></blockquote>', [['outdent']], '<div><b>a</b><br></div><blockquote><div>c</div></blockquote>', 'F'],
    ['<blockquote>[b]<br>c</blockquote>', [['outdent']], 'b<br><blockquote>c</blockquote>', 'CF']
  )
  shapes(
    'keeps an element whose lines it outdents together one',
    ['<blockquote><div id="k">[a<br>b]</div></blockquote>', [['outdent']], '<div id="k">a<br>b</div>', 'F'],
    ['<blockquote><div><p>[a</p><p>b]</p></div></blockquote>', [['outdent']], '<div><p>a</p><p>b</p></div>', 'F'],
    ['<blockquote><div>x<br>[a<br>b]<br>y</div></blockquote>', [['outdent']], '<blockquote><div>x<br></div></blockquote><div>a<br>b<br></div><blockquote><div>y</div></blockquote>', 'F']
  )
  shapes(
    'aligns what is in a <center>, which stays',
    ['<center><p>[a</p><p>b]</p></center>', [['justifyCenter']], '<center><p>a</p><p>b</p></center>', 'C'],
    ['<center><p>[a</p><p>b]</p></center>', [['justifyRight']], '<center style="text-align: right;"><p>a</p><p>b</p></center>', ''],
    ['<center>[a]</center>', [['justifyRight']], '<center style="text-align: right;">a</center>', 'C']
  )
  shapes(
    'puts a colour in a style of its own where a <font> says it, and styles are asked for',
    ['<font color="blue">foo[bar]baz</font>', [%w[styleWithCSS true], ['foreColor', '#0000FF']],
     '<font color="blue">foo</font><span style="color: rgb(0, 0, 255);">bar</span><font color="blue">baz</font>', 'CF'],
    ['<b><font color="blue">foo[bar]baz</font></b>', [%w[styleWithCSS true], ['foreColor', '#0000FF']],
     '<b><font color="blue">foo</font><span style="color: rgb(0, 0, 255);">bar</span><font color="blue">baz</font></b>', 'CF'],
    ['<font color="blue">foo[bar]baz</font>', [['foreColor', '#0000FF']], '<font color="blue">foobarbaz</font>', 'F']
  )
  shapes(
    'leaves a block whose `align` says the alignment asked for',
    ['<p align="center">[foo]</p>', [['justifyCenter']], '<p align="center">foo</p>', 'CF'],
    ['<div align="left"><p>[foo</p><p>bar]</p></div>', [['justifyLeft']], '<div align="left"><p>foo</p><p>bar</p></div>', 'CF'],
    ['<p align="center">[foo]</p>', [%w[styleWithCSS true], ['justifyCenter']], '<p style="text-align: center;">foo</p>', 'F']
  )
  shapes(
    'breaks the last line of a <pre> before the line feed that ends it',
    ["<pre>foo\n[]</pre>", [%w[insertParagraph]], "<pre>foo<br>\n</pre>", 'CF'],
    ["<pre>foo\n[]</pre>", [['insertParagraph'], ['insertText', 'q']], '<pre>foo<br>q</pre>', 'CF']
  )
  shapes(
    'puts what comes after a non-editable island and a `<br>` in the place of that',
    ['<span contenteditable="false">x</span><br>{}', [['insertText', 'q']], '<span contenteditable="false">x</span>q', 'CF'],
    ['<b><span contenteditable="false">x</span></b><br>{}', [['insertText', 'q']], '<b><span contenteditable="false">x</span></b>q', 'CF'],
    ['<span contenteditable="false">x</span><br>{}', [['insertHTML', '<b>n</b>']], '<span contenteditable="false">x</span><b>n</b>', 'CF'],
    ['<span contenteditable="false">x</span>{}<br>', [['insertText', 'q']], '<span contenteditable="false">x</span>q<br>', 'F']
  )

  island = '<div contenteditable="false">x</div>'
  shapes(
    'steps past every non-editable block there is before a line, and takes none where no line is',
    ["<p>a[]</p>#{island}<div>#{island}</div><p>b</p>", [['forwardDelete']], '<p>ab</p>', 'CF'],
    ["<p>a[]</p><div>#{island}</div><ul><li contenteditable=\"false\">x</li><li>y</li></ul>", [['forwardDelete']], '<p>ay</p>', 'CF'],
    ["<p>a[]</p><div>#{island}</div><div>#{island}</div>", [['forwardDelete']], "<p>a</p><div>#{island}</div><div>#{island}</div>", 'CF'],
    ["<div>#{island}</div><div>#{island}</div>[]a", [['delete']], "<div>#{island}</div><div>#{island}</div>a", 'CF'],
    ["<p>b</p><div>#{island}</div>#{island}<p>[]a</p>", [['delete']], '<p>ba</p>', 'C'],
    ["<p>a[]</p>#{island}<span contenteditable=\"false\">s</span>c", [['forwardDelete']], '<p>ac</p>', 'CF'],
    ["{}#{island}#{island}<p><input></p>", [['forwardDelete']], "#{island}#{island}<p><input></p>", 'CF'],
    ["{}#{island}<p></p>", [['forwardDelete']], "#{island}<p></p>", 'CF'],
    ["<p>b</p>#{island}#{island}{}", [['delete']], "<p>b</p>#{island}#{island}", 'C'],
    ["<p>b</p><div>#{island}</div>{}<span contenteditable=\"false\">s</span>c", [['delete']],
     "<p>b</p><div>#{island}</div><span contenteditable=\"false\">s</span>c", 'CF']
  )
  shapes(
    'drops the `<br>` before a block inserted where blocks were joined',
    ['<p>a<br>[b</p><p>c]<br></p>', [['insertHTML', '<hr>']], '<p>a</p><hr>', 'CF'],
    ['<p>a<br>[b]<br></p>', [['insertHTML', '<hr>']], '<p>a<br></p><hr>', 'C'],
    ['<p>a[b</p><p>c]<br></p>', [['insertHTML', '<ul><li>n</li></ul>']], '<p>a</p><ul><li>n</li></ul>', 'CF']
  )
  shapes(
    'puts a rule where the selection began, and takes away the blocks it emptied',
    ['<p>a<br>[b</p><p>c]<br></p>', [['insertHorizontalRule']], '<p>a</p><hr>', 'CF'],
    ['<p>a[b</p><p>c]</p><p>d</p>', [['insertHorizontalRule']], '<p>a</p><hr><p>d</p>', 'CF'],
    ['<p>a<b>[b</b></p><p><i>c]</i></p>', [['insertHorizontalRule']], '<p>a</p><hr>', 'CF'],
    ['<p>a[b</p><ul><li>c]</li><li>d</li></ul>', [['insertHorizontalRule']], '<p>a</p><hr><ul><li>d</li></ul>', 'CF'],
    ['<div><p>a[b</p></div><div><p>c]</p><p>d</p></div>', [['insertHorizontalRule']], '<div><p>a</p><hr></div><div><p>d</p></div>', 'CF'],
    ['<p>a<br>[b</p><p>c]d</p>', [['insertHorizontalRule']], '<p>a<br></p><hr><p>d</p>', 'CF'],
    ['<p>a<br>[b</p><p>c]<b>d</b></p>', [['insertHorizontalRule']], '<p>a<br></p><hr><p><b>d</b></p>', 'CF'],
    ['<ul><li>a<br>[b</li><li>c]</li></ul>', [['insertHorizontalRule']], '<ul><li>a<br><hr></li></ul>', 'CF'],
    ['<ul><li>[b</li><li>c]</li></ul>', [['insertHorizontalRule']], '<ul><li><hr></li></ul>', 'CF'],
    ['<ul><li>[b</li><li>c]d</li></ul>', [['insertHorizontalRule']], '<ul><li><hr>d</li></ul>', 'CF'],
    ['<table><tbody><tr><td>[a</td><td>b]<br></td></tr></tbody></table>', [['insertHorizontalRule']], '<table><tbody><tr><td><hr></td><td><br></td></tr></tbody></table>', 'CF'],
    ['<div>[a</div><div>b]</div>', [['insertHorizontalRule']], '<hr>', 'CF'],
    ['<div>a[b</div><div>c]d</div>', [['insertHorizontalRule']], '<div>a</div><hr><div>d</div>', 'C'],
    ['<p>a[b</p><p>c]<br>d</p>', [['insertHorizontalRule']], '<p>a</p><hr><p>d</p>', 'C'],
    ['<p>a<br>[b</p><p>c]<br>d</p>', [['insertHorizontalRule']], '<p>a</p><hr><p>d</p>', 'C']
  )
  shapes(
    'keeps what still shows round the place of a rule: a control, white space a <pre> keeps, a line',
    ['<p>a[b</p><p>c]<textarea></textarea></p>', [['insertHorizontalRule']], '<p>a</p><hr><p><textarea></textarea></p>', 'CF'],
    ['<p>a<b><textarea></textarea>[b</b></p><p>c]d</p>', [['insertHorizontalRule']], '<p>a<b><textarea></textarea></b></p><hr><p>d</p>', 'CF'],
    ['<pre>a[b</pre><pre>c]  </pre>', [['insertHorizontalRule']], '<pre>a</pre><hr><pre>  </pre>', 'CF'],
    ['<pre><b>[a] </b>c</pre>', [['insertHorizontalRule']], '<hr><pre><b> </b>c</pre>', 'CF'],
    ['<p>a<b><br>[b</b></p><p>c]d</p>', [['insertHorizontalRule']], '<p>a<b><br></b></p><hr><p>d</p>', 'CF']
  )
  shapes(
    'leaves the caret before the style after a line broken over a selection',
    ['<pre>x[a]<b>c</b></pre>', [['insertParagraph'], ['insertText', 'q']], '<pre>x<br>q<b>c</b></pre>', 'CF'],
    ['<pre>x[]<b>c</b></pre>', [['insertParagraph'], ['insertText', 'q']], '<pre>x<br><b>qc</b></pre>', 'CF'],
    ['<pre>foo[ ]<b>bar</b></pre>', [['insertParagraph'], ['insertLineBreak']], '<pre>foo<br><br><b>bar</b></pre>', 'CF']
  )
  shapes(
    'types in no style of a link a line is joined to',
    ['<p><a href="u"><b>li</b></a><br>[]x</p>', [['delete'], ['insertText', 'q']], '<p><a href="u"><b>li</b></a>qx</p>', 'CF'],
    ['<p><a href="u"><b>li</b></a></p><p>[]x</p>', [['delete'], ['insertText', 'q']], '<p><a href="u"><b>li</b></a><b>q</b>x</p>', 'CF']
  )
  shapes(
    'types over an empty selection at the start of a line in what the line starts with',
    ['<p>ab<br>{<b>]c</b></p>', [['insertText', 'q']], '<p>ab<br><b>qc</b></p>', 'CF'],
    ['<p>{<b>]c</b></p>', [['insertText', 'q']], '<p><b>qc</b></p>', 'CF'],
    ['<p>ab<br>{<a href="u">]c</a></p>', [['insertText', 'q']], '<p>ab<br>q<a href="u">c</a></p>', 'CF']
  )

  # An editing host that is a phrase's element holds no paragraph, whatever its `display`; one of the others laid out as a
  # block does (Chrome 159 and Firefox 162, but for the first line of a `<section>`, which Chrome leaves bare).
  it 'breaks the lines of a host that holds a phrase' do
    got = session.evaluate_script(<<~JS)
      ['span', 'a', 'label', 'section'].map((name) => {
        const host = document.body.appendChild(document.createElement(name));
        host.contentEditable = 'true';
        host.style.display = 'block';
        host.textContent = 'abcd';
        host.focus();
        getSelection().collapse(host.firstChild, 2);
        document.execCommand('insertParagraph');
        return host.innerHTML;
      })
    JS
    expect(got).to eq(['ab<br>cd', 'ab<br>cd', 'ab<br>cd', '<div>ab</div><div>cd</div>'])
  end

  # A word in many elements of the style it loses leaves them all at once: what moves doesn't grow with the nest.
  it 'takes a word out of nested elements of one style in one move' do
    records = session.evaluate_script(<<~JS)
      [20, 80].map((depth) => {
        const e = document.getElementById('e');
        e.innerHTML = '<b>'.repeat(depth) + 'abc' + '</b>'.repeat(depth);
        const text = document.createTreeWalker(e, NodeFilter.SHOW_TEXT).nextNode();
        e.focus();
        getSelection().setBaseAndExtent(text, 1, text, 2);
        const seen = new MutationObserver(() => {});
        seen.observe(e, {childList: true, subtree: true});
        document.execCommand('bold');
        return [seen.takeRecords().length, e.innerHTML];
      })
    JS
    expect(records.map(&:last)).to eq(['<b>a</b>b<b>c</b>'] * 2)
    expect(records.map(&:first).uniq.size).to eq(1)
  end

  # (…over the draft, which has the end of the fragment in a copy of the paragraph it was inserted in)
  shapes(
    'leaves what ends a fragment inserted at the end of a block in no copy of that',
    ['<h1>a[]</h1>', [['insertHTML', 'x<p>y</p>z']], '<h1>ax</h1><p>y</p>z', 'CF'],
    ['<blockquote><p>a[]</p></blockquote>', [['insertHTML', '<h2>k</h2>text']], '<blockquote><p>a</p><h2>k</h2>text</blockquote>', 'CF'],
    # (…the `<br>` that ended the line with the text before: Chrome, where Firefox leaves it in a line of its own)
    ['<h1>a[]<br></h1>', [['insertHTML', 'x<p>y</p>z']], '<h1>ax<br></h1><p>y</p>z', 'C'],
    ['<p>a[]b</p>', [['insertHTML', '<h2>k</h2>text']], '<p>a</p><h2>k</h2><p>textb</p>', 'C'],
    # (…a control with nothing in it, or an empty line, more of the block: Chrome, where Firefox has `z` right before it)
    ['<p>a[]<textarea></textarea></p>', [['insertHTML', 'x<p>y</p>z']], '<p>ax</p><p>y</p><p>z<textarea></textarea></p>', 'C'],
    ['<p>a[]<br><br></p>', [['insertHTML', 'x<p>y</p>z']], '<p>ax</p><p>y</p><p>z<br><br></p>', 'C']
  )
  # (…over the draft, which colours what is in the link)
  shapes(
    'leaves the colour of a link amid what is coloured to it, but not that of a part of one',
    ['<p>[a <a href="u">link</a> b]</p>', [['foreColor', 'red']], '<p><font color="#ff0000">a <a href="u">link</a> b</font></p>', 'CF'],
    ['<p>[a <mark>m</mark> b]</p>', [['foreColor', 'red']], '<p><font color="#ff0000">a <mark>m</mark> b</font></p>', 'CF'],
    ['<p>[a <a href="u">li]nk</a> b</p>', [['foreColor', 'red']], '<p><font color="#ff0000">a </font><a href="u"><font color="#ff0000">li</font>nk</a> b</p>', 'CF'],
    ['<p>{<a href="u">link</a>}</p>', [['foreColor', 'red']], '<p><a href="u"><font color="#ff0000">link</font></a></p>', 'C']
  )
  shapes(
    'goes on past a line break out of the style it ends',
    ['<p><b><i>x[]</i></b>c</p>', [['insertLineBreak'], ['insertText', 'q']], '<p><b><i>x<br></i></b>qc</p>', 'CF'],
    ['<p><b>x[]</b><i>c</i></p>', [['insertLineBreak'], ['insertText', 'q']], '<p><b>x<br></b><i>qc</i></p>', 'CF'],
    ['<p><b>x[]</b></p>', [['insertLineBreak'], ['insertText', 'q']], '<p><b>x<br>q</b></p>', 'CF']
  )
  shapes(
    'deletes from the end of the last block, where a caret after that shows',
    ['<p>a</p>{}', [['delete']], '<p><br></p>', 'CF'],
    ['<ul><li>a</li></ul>{}', [['delete']], '<ul><li><br></li></ul>', 'CF'],
    ['<p>a</p>{}', [['forwardDelete']], '<p>a</p>', 'CF']
  )

  shapes(
    'keeps the `<br>` that ends a paragraph a style is put on whole',
    ['<p>{ab<br>}</p>', [['bold']], '<p><b>ab<br></b></p>', 'F'],
    ['<p>{ab<br>}</p>', [['foreColor', '#ff0000']], '<p><font color="#ff0000">ab<br></font></p>', 'F']
  )

  # …and the selection drawn in to the text the style is put on: Chrome 159, Firefox 162, 2026-12-26; the draft leaves it.
  # (…where it was for a link taken off: Firefox)
  it 'selects what it styled' do
    got = session.evaluate_script(<<~JS)
      ['bold', 'fontSize', 'unlink'].map((command) => {
        const e = document.getElementById('e');
        e.innerHTML = '<p>a<a href="u">b</a></p>';
        const s = getSelection(), p = e.firstChild;
        s.setBaseAndExtent(p, 0, p, 2);
        document.execCommand(command, false, '5');
        return [e.innerHTML, s.anchorNode.data, s.anchorOffset, s.focusNode.data, s.focusOffset];
      })
    JS
    expect(got).to eq([
      ['<p><b>a<a href="u">b</a></b></p>', 'a', 0, 'b', 1],
      ['<p><font size="5">a<a href="u">b</a></font></p>', 'a', 0, 'b', 1],
      ['<p>ab</p>', nil, 0, nil, 2]
    ])
  end

  shapes(
    'types over what it took a style off in none of the links it began before',
    ['<p>{<a href="u"><b>ab</b></a>}cd</p>', [['bold'], ['insertText', 'q']], '<p>qcd</p>', 'CF'],
    ['<p>{<br><a href="u">x]</a></p>', [['underline'], ['insertText', 'q']], '<p>q</p>', 'CF'],
    ['<p>a<code>{</code><b>x]x</b></p>', [['bold'], ['insertText', 'q']], '<p>a<code></code>q<b>x</b></p>', 'CF'],
    ['<p>x[<a href="u"><b>ab</b></a>]y</p>', [['bold'], ['insertText', 'q']], '<p>x<a href="u">q</a>y</p>', 'CF'],
    ['<p>{<br></p><p><br>}</p>', [['bold'], ['insertText', 'q']], '<p>q</p>', 'C'],
    ['<p><b>{<br>ab</b></p><p><b>]x</b></p>', [['insertText', 'q']], '<p><b>qx</b></p>', 'CF']
  )

  # …measured 2027-01-01, those from here to the next date.
  # (…the draft, where Chrome joins it to the line before)
  shapes(
    'takes a block that starts with the caret out of the quotations and lists it is alone in',
    ['foo<blockquote><p>[]bar</p></blockquote>', [['delete']], 'foo<p>bar</p>', 'F'],
    ['foo<blockquote><blockquote>[]bar</blockquote></blockquote>x', [['delete']], 'foo<blockquote>bar</blockquote>x', 'F'],
    ['<div>foo<blockquote><p>[]bar</p></blockquote></div>', [['delete']], '<div>foo<p>bar</p></div>', 'F'],
    ['<ul><li>a</li><ul><li><b>[]b</b></li></ul></ul>', [['delete']], '<ul><li>a</li><li><b>b</b></li></ul>', 'F'],
    ['<ul><li>a</li><ol><li>[]b</li></ol></ul>', [['delete']], '<ul><li>a</li><li>b</li></ul>', 'F'],
    ['<ul><li>foo<ul><ul><li>[]bar</li></ul></ul></li></ul>', [['delete']], '<ul><li>foo<ul><li>bar</li></ul></li></ul>', 'F'],
    ['<ul><li>a</li><ul><li>[]b<ul><li>c</li></ul></li></ul></ul>', [['delete']], '<ul><li>a</li><li>b<ul><li>c</li></ul></li></ul>', 'F']
  )
  # (…the draft, where Chrome breaks it beside the link; the text typed out of the link as both have it at its edge)
  shapes(
    "breaks a line at a link's edge in the link, and types after it out of it",
    ['<a href=x>foo[]</a>bar', [['insertLineBreak'], ['insertText', 'Q']], '<a href="x">foo<br></a>Qbar', 'F'],
    ['<a href=x><b>foo[]</b></a>bar', [['insertLineBreak'], ['insertText', 'Q']], '<a href="x"><b>foo<br></b></a>Qbar', 'F'],
    ['foo<a href=x>[]bar</a>', [['insertLineBreak'], ['insertText', 'Q']], 'foo<a href="x"><br></a>Q<a href="x">bar</a>', 'F'],
    ['<p><a href=x>foo[]</a></p>', [['insertLineBreak'], ['insertText', 'Q']], '<p><a href="x">foo<br></a>Q</p>', 'F'],
    ['<p><a href=x>foo[]</a></p>', [['insertLineBreak'], ['delete'], ['insertText', 'Q']], '<p><a href="x">foo</a>Q</p>', 'F'],
    ['<pre><a href=x>foo[]</a>bar</pre>', [['insertLineBreak'], ['insertText', 'Q']], '<pre><a href="x">foo<br></a>Qbar</pre>', 'F'],
    ['<p><a href=x>[foo]</a>bar</p>', [['insertLineBreak'], ['insertText', 'Q']], '<p><br>Qbar</p>', 'CF']
  )
  # (…the draft, where Firefox breaks it out of the element)
  shapes(
    'breaks a line over a whole element in it',
    ['<p>foo{<b>bar</b>}baz</p>', [['insertLineBreak'], ['insertText', 'Q']], '<p>foo<b><br>Q</b>baz</p>', 'C'],
    ['<p>foo{<b><u>bar</u></b>}baz</p>', [['insertLineBreak'], ['insertText', 'Q']], '<p>foo<b><u><br>Q</u></b>baz</p>', 'C'],
    ['<p>{<b>foo</b></p><p>b]c</p>', [['insertLineBreak'], ['insertText', 'Q']], '<p><b><br>Q</b>c</p>', 'C']
  )
  # (…the draft too, where Firefox keeps them)
  shapes(
    'leaves the elements round a link in the paragraph it ends',
    ['<p><b><a href=foo>foo[]</a></b></p>', [['insertParagraph'], ['insertText', 'x']], '<p><b><a href="foo">foo</a></b></p><p>x</p>', 'C'],
    ['<p><b>k<a href=foo>foo[]</a></b></p>', [['insertParagraph'], ['insertText', 'x']], '<p><b>k<a href="foo">foo</a></b></p><p>x</p>', 'C']
  )
  # (…as a deletion does: the draft and Chrome, which writes a `<span>`)
  shapes(
    'keeps the styles its own block gave the text a typed one joins to it',
    ['<p>fo[o</p><p style="color:red">b]ar</p>', [['styleWithCSS', 'true'], ['insertText', 'x']], '<p>fox<span style="color: red;">ar</span></p>', 'C'],
    ['<p>fo[o</p><p style="font-weight:bold">b]ar</p>', [['insertText', 'x']], '<p>fox<b>ar</b></p>', ''],
    ['<p>fo[o</p><p style="color:red">b]ar</p>', [['insertLineBreak']], '<p>fo<br><font color="#ff0000">ar</font></p>', '']
  )
  shapes(
    'keeps no style of what is joined to the line of a list item, nor the colour of a link in it',
    ['<ul><li>a[b</li><li style="color:red">c]d</li></ul>', [['insertText', 'x']], '<ul><li>axd</li></ul>', 'CF'],
    ['<ul><li>a</li></ul><p style="color:red">[]d</p>', [['delete']], '<ul><li>ad</li></ul>', 'CF'],
    ['<p>a</p><p style="color:red">{}<a href="/u">l</a></p>', [['delete']], '<p>a<a href="/u">l</a></p>', 'CF'],
    ['<p>a</p><p style="color:red">[]d<a href="/u">l</a></p>', [['delete']], '<p>a<font color="#ff0000">d</font><a href="/u">l</a></p>', '']
  )
  # (…the draft, where Chrome goes up to it)
  shapes(
    'does nothing where the selection ends in a non-editable part of the host',
    ['fo[o<span contenteditable=false>b]ar</span>baz', [['bold']], 'foo<span contenteditable="false">bar</span>baz', 'F'],
    ['fo[o<span contenteditable=false>b]ar</span>baz', [['delete']], 'foo<span contenteditable="false">bar</span>baz', 'F'],
    ['fo[o<span contenteditable=false>b]ar</span>baz', [['insertText', 'Q']], 'foo<span contenteditable="false">bar</span>baz', 'F'],
    ['fo[o<span contenteditable=false>b]ar</span>baz', [['insertOrderedList']], 'foo<span contenteditable="false">bar</span>baz', 'F']
  )
  # (…the draft has an end in an editing host there editable: Chrome)
  shapes(
    'takes its selection up to a non-editable part whose own editing host it ends in',
    ['ab[c<span contenteditable=false>d<b contenteditable>e]f</b></span>gh', [['insertText', 'x']], 'abx<span contenteditable="false">d<b contenteditable="">ef</b></span>gh', 'C']
  )
  shapes(
    'keeps the selection past a mention it ends after',
    ['<p>[b<span contenteditable=false>@m</span>]x</p>', [['bold'], ['insertText', 'q']], '<p><b>q</b>x</p>', 'CF']
  )
  # (…the draft)
  shapes(
    'joins a style as CSS to the `<span>` beside it that says it, and puts a line round what says another',
    ['fo[o]<span style=font-weight:bold>bar</span>baz', [['bold']], 'fo<span style="font-weight:bold">obar</span>baz', 'F'],
    ['fo[o<span style=font-style:italic>b]ar</span>baz', [['italic']], 'fo<span style="font-style:italic">obar</span>baz', 'F'],
    ['foo<span style="text-decoration: line-through">[bar]</span>baz', [['underline']], 'foo<u><span style="text-decoration: line-through">bar</span></u>baz', 'F'],
    ['foo<s style="text-decoration: overline">[bar]</s>baz', [['underline']], 'foo<u><s style="text-decoration: overline">bar</s></u>baz', 'F']
  )
  # (…the draft, where Firefox leaves the `<br>` in it)
  shapes(
    'takes a style off with the `<br>` at its end',
    ['foo<sup>[bar]<br></sup>', [['superscript']], 'foobar<br>', 'C'],
    ['<p><b>[foo]<br></b></p>', [['bold']], '<p>foo<br></p>', 'C']
  )
  # (…over the draft, which makes one of them all; Chrome leaves the list in the paragraph)
  shapes(
    'makes an item of each line of a paragraph',
    ['<p>[b<br>c]</p>', [['insertOrderedList']], '<ol><li>b</li><li>c</li></ol>', 'F'],
    ['<p class=k id=i dir=rtl>[b<br>c<br>d]</p>', [['insertUnorderedList']], '<ul dir="rtl"><li class="k" id="i">b</li><li class="k">c</li><li class="k">d</li></ul>', 'F'],
    ['<p>b[]<br>c</p>', [['insertOrderedList']], '<ol><li>b</li></ol><p>c</p>', 'F'],
    ['<p>[b</p><p>c<br>d]</p>', [['insertOrderedList']], '<ol><li>b</li><li>c</li><li>d</li></ol>', 'F'],
    ['<p>a</p><p>[b<br><br>c]<br></p>', [['insertOrderedList']], '<p>a</p><ol><li>b</li><li><br></li><li>c</li></ol>', ''],
    ['<p><b>[b<br>c]</b></p>', [['insertOrderedList']], '<ol><li><b>b<br>c</b></li></ol>', 'F']
  )
  # (…over the draft)
  shapes(
    'leaves the comments before a line out of its block',
    ['<!--c-->[a<br>b]', [['formatBlock', 'h1']], '<!--c--><h1>a<br>b</h1>', 'CF'],
    ['x<br><!--c-->[a]<br>y', [['formatBlock', 'h1']], 'x<br><!--c--><h1>a</h1>y', 'CF'],
    ['<p>x</p><!--c-->[a]', [['formatBlock', 'h1']], '<p>x</p><!--c--><h1>a</h1>', 'CF'],
    ['<p><!--c-->[a]</p>', [['formatBlock', 'h1']], '<h1><!--c-->a</h1>', 'F']
  )
  # (…the draft, where Chrome breaks the block in two and Firefox puts a `<br>` in it — in a `<div>` too: the draft breaks that in two,
  # which both engines leave whole; and both put a `<br>` in a `<form>`)
  shapes(
    'breaks a line right in a block that holds paragraphs into paragraphs in it',
    ['<blockquote>a[]b</blockquote>', [['insertParagraph'], ['insertText', 'Q'], ['insertParagraph']], '<blockquote><div>a</div><div>Q</div><div>b</div></blockquote>', ''],
    ['<blockquote>a[]<ol><li>b</li></ol></blockquote>', [['insertParagraph'], ['insertParagraph']], '<blockquote><div>a</div><div><br></div><div><br></div><ol><li>b</li></ol></blockquote>', ''],
    ['<blockquote>a<p>b</p>c[]d</blockquote>', [['insertParagraph']], '<blockquote>a<p>b</p><div>c</div><div>d</div></blockquote>', ''],
    ['<blockquote>a[b</blockquote><p>c]d</p>', [['insertParagraph']], '<blockquote><div>a</div><div>d</div></blockquote>', ''],
    ['<blockquote><b>a[]b</b></blockquote>', [['insertParagraph']], '<blockquote><div><b>a</b></div><div><b>b</b></div></blockquote>', ''],
    ['<figure><img src=x><figcaption>a[]</figcaption></figure>', [['insertParagraph']], '<figure><img src="x"><figcaption><div>a</div><div><br></div></figcaption></figure>', ''],
    ['<blockquote><p>a[]b</p></blockquote>', [['insertParagraph']], '<blockquote><p>a</p><p>b</p></blockquote>', 'CF'],
    ['<div>x<section>a[]b</section></div>', [['insertParagraph']], '<div>x<section><div>a</div><div>b</div></section></div>', ''],
    ['<table><tr><td><blockquote>a[]b</blockquote></td></tr></table>', [['insertParagraph']], '<table><tbody><tr><td><blockquote><div>a</div><div>b</div></blockquote></td></tr></tbody></table>', ''],
    ['x<form>a[]b</form>', [['insertParagraph']], 'x<form>a<br>b</form>', 'CF']
  )
  # (…the draft, where Chrome types in the element)
  shapes(
    "is at an empty line's place after a `<br>` before an element of borders alone",
    ['<p>a<br>{}<span style="padding:1px"></span></p>', [['insertText', 'b']], '<p>a<br>b<span style="padding:1px"></span></p>', 'F'],
    ['<p>a<br>{}<span style="border:1px solid"></span></p>', [['insertText', 'b']], '<p>a<br>b<span style="border:1px solid"></span></p>', 'F']
  )
  # (…the draft; a link of more than an address made anew, as both make it)
  shapes(
    'gives a link whose text is all taken another URL, and one typed into the colour asked for',
    ['<p>k<a href=otherurl><b>[foobar]</b></a>k</p>', [['createLink', 'x']], '<p>k<a href="x"><b>foobar</b></a>k</p>', 'F'],
    ['<a href=otherurl class=k>[foo]</a>', [['createLink', 'x']], '<a href="x">foo</a>', 'C'],
    ['<p><b><a href=otherurl>[ab</a></b> c]</p>', [['createLink', 'x']], '<p><a href="x"><b>ab</b> c</a></p>', 'CF'],
    ['<p><i><a href=x>[ab</a></i><b><a href=v>cd]</a></b></p>', [['createLink', 'x']], '<p><a href="x"><i>ab</i><b>cd</b></a></p>', 'CF'],
    ['foo[]bar', [['foreColor', '#0000ff'], ['createLink', 'x'], ['insertText', 'a']], 'foo<a href="x"><font color="#0000ff">a</font></a>bar', '']
  )

  it 'says no list of a selection that ends at the start of the block after one' do
    got = session.evaluate_script(<<~JS)
      [['<ol><li>f</li></ol><p>x</p>', 0], ['<ol><li>f</li></ol><p>x</p>', 1], ['<ol><li>f</li><li>x</li></ol>', 0]].map(([html, to]) => {
        const e = document.getElementById('e');
        e.innerHTML = html;
        const texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT), from = texts.nextNode();
        getSelection().setBaseAndExtent(from, 0, texts.nextNode(), to);
        return document.queryCommandState('insertOrderedList');
      })
    JS
    expect(got).to eq([false, false, true])
  end

  # A list that is an editing host in a non-editable element of another, whose empty item Enter takes out of it.
  it 'takes the empty item of a list that is its own host out of it' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const e = document.getElementById('e');
        e.innerHTML = '<ul contenteditable><li>a</li><li><br></li></ul>';
        e.firstChild.focus();
        getSelection().collapse(e.firstChild.lastChild, 0);
        document.execCommand('insertParagraph');
        return e.innerHTML;
      })()
    JS
    expect(got).to eq('<ul contenteditable=""><li>a</li></ul><div><br></div>')
  end

  # …a text with no characters, which a script leaves, no more than its place: Chrome 159, Firefox 162, 2026-12-25.
  it 'takes the place of an empty text the caret is in' do
    got = session.evaluate_script(<<~JS)
      [['', 'insertUnorderedList'], ['', 'formatBlock', 'h1'], ['<p><br></p>', 'insertHTML', '<b>z</b>']].map(([html, command, value]) => {
        const e = document.getElementById('e'), text = document.createTextNode('');
        e.innerHTML = html;
        (e.firstChild ?? e).prepend(text);
        e.focus();
        getSelection().collapse(text, 0);
        document.execCommand(command, false, value);
        return e.innerHTML;
      })
    JS
    expect(got).to eq(['<ul><li><br></li></ul>', '<h1><br></h1>', '<p><b>z</b></p>'])
  end

  # …and the list: an item and the sublist of the other kind in it are in neither, and make neither mixed, where the draft
  # has them mixed (Chrome 159, Firefox 162).
  it 'is in no one list of an item and its sublist of the other kind' do
    got = session.evaluate_script(<<~JS)
      [[0, 1], [0, 3], [1, 2]].map(([from, to]) => {
        const e = document.getElementById('e');
        e.innerHTML = '<ol><li>a<ul><li>b</li></ul></li><li>c</li><li>d</li></ol>';
        const texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT), all = [];
        while (texts.nextNode()) all.push(texts.currentNode);
        getSelection().setBaseAndExtent(all[from], 0, all[to - 1], 1);
        return ['insertOrderedList', 'insertUnorderedList'].map((list) => [document.queryCommandState(list), document.queryCommandIndeterm(list)]);
      })
    JS
    expect(got).to eq([[[false, false], [false, false]], [[false, false], [false, false]], [[false, false], [true, false]]])
  end

  # …and the block `queryCommandValue` says a selection is in: terms and descriptions of one list in that list, an item in
  # the block that holds its list (Chrome 159, Firefox 162, web-platform-tests).
  it 'names the block a selection is in' do
    got = session.evaluate_script(<<~JS)
      [['<dl><dt>a</dt><dd>b</dd></dl>', 'formatBlock'], ['<div><ol><li>a</li></ol></div>', 'formatBlock'], ['<dl><dt>a</dt></dl>', 'formatBlock']].map(([html, command]) => {
        const e = document.getElementById('e');
        e.innerHTML = html;
        const texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT), first = texts.nextNode(), last = texts.nextNode() ?? first;
        getSelection().setBaseAndExtent(first, 0, last, 1);
        return [document.queryCommandValue(command), document.queryCommandIndeterm(command)];
      })
    JS
    expect(got).to eq([['dl', false], ['div', false], ['dt', false]])
  end
end
