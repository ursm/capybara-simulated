# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/layout_golden'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# `::first-letter` (CSS Pseudo-Elements 4 §2.2): the characters it takes, the text it takes them of, its box, and what the page
# and its user see of it. Chrome 159's and Firefox 162's answers alike, but where one is named (2026-12-27).
RSpec.describe '::first-letter' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:10px/12px 'Liberation Mono';width:200px">#{body}</body></html>)
    ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] }
  end

  def session_of(body)
    simulated_session(page(body)).tap {|session| session.visit '/' }
  end

  # Each of `cases` as its text with the characters its first letter holds in brackets — those as tall as its font — and its
  # elements' in angle ones.
  def letters(*cases)
    sections = cases.map {|html| "<section>#{html}</section>" }.join
    session_of("<style>p, div { margin: 0 } .f::first-letter { font-size: 40px }</style>#{sections}").evaluate_script(<<~JS)
      [...document.querySelectorAll('section')].map((section) => {
        const range = document.createRange();
        let out = '';
        (function walk(node) {
          for (const child of node.childNodes) {
            if (child.nodeType === Node.TEXT_NODE) {
              for (let i = 0; i < child.length;) {
                const character = String.fromCodePoint(child.data.codePointAt(i));
                range.setStart(child, i);
                range.setEnd(child, i += character.length);
                out += [...range.getClientRects()].some((rect) => rect.height > 30) ? `[${character}]` : character;
              }
            } else {
              out += '<';
              walk(child);
              out += '>';
            }
          }
        })(section);
        return out.replaceAll('][', '').slice(1, -1);
      })
    JS
  end

  def letters_of(*texts, style: '', lang: 'en')
    letters(*texts.map {|text| %(<p class="f" lang="#{lang}" style="#{style}">#{text}</p>) })
  end

  # The width and the height of each character's rect, and where it is.
  def rects_of(session, selector)
    session.evaluate_script(<<~JS, selector)
      (() => {
        const walker = document.createTreeWalker(document.querySelector(arguments[0]), NodeFilter.SHOW_TEXT), range = document.createRange(), rects = [];
        for (let node; (node = walker.nextNode());) {
          for (let i = 0; i < node.length; i++) {
            range.setStart(node, i);
            range.setEnd(node, i + 1);
            const {x, y, width, height} = range.getBoundingClientRect();
            rects.push([x, y, width, height].map(Math.round));
          }
        }
        return rects;
      })()
    JS
  end

  describe 'the characters it takes' do
    it 'is the first letter, digit or symbol, with the punctuation round it' do
      expect(letters_of('ab', '12', '$5', '(a) b', '“a”b', '...a', 'a.,;b', '¿Qué')).to eq(['[a]b', '[1]2', '[$]5', '[(a)] b', '[“a”]b', '[...a]', '[a.,;]b', '[¿Q]ué'])
    end

    it 'takes no opening bracket and no dash after the letter' do
      expect(letters_of('a(b', 'a-b', 'a [b', '-ab', '(-a')).to eq(['[a](b', '[a]-b', '[a] [b', '[-a]b', '[(-a]'])
    end

    it 'takes the spaces among the punctuation, but for one between the letter and what is after it' do
      expect(letters_of('( a', "«\u00A0Q", 'a )b', "a\u00A0)b", "a\u2009)b", "(\u3000a")).to eq(['[( a]', "[«\u00A0Q]", '[a] )b', "[a]\u00A0)b", "[a\u2009)]b", "(\u3000a"])
      # (…a tab or a line feed no space of it, though it collapses to one)
      expect(letters_of("(\tb", "(\nb")).to eq(["(\tb", "(\nb"])
    end

    it 'takes a grapheme cluster whole' do
      expect(letters_of("e\u0301b", 'क्षि', "\u{1F468}\u200D\u{1F469}\u200D\u{1F467}x", '🇯🇵x', '👍🏽x')).to eq(["[e\u0301]b", '[क्षि]', "[\u{1F468}\u200D\u{1F469}\u200D\u{1F467}]x", '[🇯🇵]x', '[👍🏽]x'])
    end

    # (…Firefox and the text; Chrome has only the `i`)
    it 'takes the Dutch `ij` for one letter' do
      expect(letters_of('ijs', 'IJs', 'Ijs', lang: 'nl')).to eq(['[ij]s', '[IJ]s', '[I]js'])
      expect(letters_of('ijs', lang: 'nl-BE')).to eq(['[ij]s'])
      expect(letters_of('ijs')).to eq(['[i]js'])
    end

    it 'takes preserved white space before the letter, and none of a line that is empty' do
      expect(letters_of('  ab', "\t(b", style: 'white-space: pre')).to eq(['[  a]b', "[\t(b]"])
      # (…a collapsed one is where the letter is, of no width)
      expect(letters_of('  ab', "\nab")).to eq(['[  a]b', "[\na]b"])
      # (…a line feed right after the tag the parser drops in a `<pre>` alone)
      expect(letters_of("\nab", style: 'white-space: pre-line')).to eq(["\nab"])
    end

    # (…Chrome has the character for the letter, and Firefox none: neither shows one)
    it 'is none after an invisible character or a mark on nothing' do
      ["\u200E", "\u200B", "\u2060", "\u00AD", "\u0301"].each do |character|
        session = session_of("<style>p::first-letter { color: red; text-transform: uppercase }</style><p>#{character}abc</p>")
        expect(session.evaluate_script(%q(document.querySelector('p').innerText))).to end_with('abc'), character.dump
      end
    end

    # (…the text; Firefox has the punctuation)
    it 'is none in punctuation alone, and past punctuation starts after what is no letter, punctuation or space' do
      expect(letters_of('...', "(\u2060b")).to eq(['...', "(\u2060[b]"])
    end
  end

  describe 'the text it takes them of' do
    it 'is the first on the line, in whatever inline box' do
      expect(letters('<div class="f"><b>ab</b>cd</div>', '<div class="f"><b></b><i> </i>ab</div>', '<div class="f"><b><i>ab</i></b></div>', '<div class="f"><span style="display:contents">ab</span></div>', '<div class="f"><ruby>ab<rt>x</rt></ruby></div>')).to eq(['<[a]b>cd', '<>< >[a]b', '<<[a]b>>', '<[a]b>', '<[a]b<x>>'])
    end

    it 'takes nothing of the next text, punctuation in one of its own the first letter by itself' do
      expect(letters('<div class="f">a<b>)</b>c</div>', '<div class="f"><b>(</b>ac</div>', '<div class="f">( <b>ac</b></div>')).to eq(['[a]<)>c', '<[(]>ac', '[( ]<ac>'])
      # (…Chrome and the text; Firefox has the punctuation all the same)
      expect(letters('<div class="f">(<br>ab</div>', '<div class="f">(<img width="5" height="5">ab</div>', '<div class="f">(<div>ab</div></div>')).to eq(['(<>ab', '(<>ab', '(<ab>'])
    end

    it 'is past what is no part of the line, and none past what is' do
      past = ['<b style="float:left">ab</b>', '<b style="position:absolute">ab</b>', '<b style="display:none">ab</b>', '<script></script>', '<!-- x -->'].map {|before| %(<div class="f">#{before}cd</div>) }
      expect(letters(*past)).to eq(['<ab>[c]d', '<ab>[c]d', '<ab>[c]d', '<>[c]d', '<>[c]d'])
      none = ['<br>', '<wbr>', '<img width="5" height="5">', '<b style="display:inline-block">ab</b>', '<input>', '<svg width="5" height="5"></svg>'].map {|before| %(<div class="f">#{before}cd</div>) }
      expect(letters(*none)).to eq(['<>cd', '<>cd', '<>cd', '<ab>cd', '<>cd', '<>cd'])
    end

    it 'is that of a ::before, and of no marker' do
      session = session_of(<<~HTML)
        <style>div { margin: 0 } .f::first-letter { font-size: 40px } .q::before { content: "Q" } .e::before { content: "" } .i::before { content: url(x) }</style>
        <div class="f q">ab</div><div class="f e">ab</div><div class="f i">ab</div><ul style="list-style-position:inside"><li class="f">ab</li></ul>
      HTML
      heights = ['.q', '.e', '.i', 'li'].map {|selector| rects_of(session, selector).first.last }
      expect(heights).to match([11, be > 40, 11, be > 40])
      expect(session.evaluate_script(%q(document.querySelector('.q').offsetHeight))).to be > 12
    end
  end

  describe 'the boxes that have one' do
    it 'are the block containers' do
      having = %w[block inline-block table-cell table-caption list-item flow-root].to_h {|display| [display, '[a]b'] }
      none = %w[inline flex inline-flex grid table table-row table-row-group contents].to_h {|display| [display, 'ab'] }
      cases = having.merge(none)
      expect(cases.keys.zip(letters(*cases.keys.map {|display| %(<div class="f" style="display:#{display}">ab</div>) })).to_h).to eq(cases)
    end

    # (…Chrome and the text; Firefox leaves a block's to its own lines)
    it 'have that of the first block in them, but of one of another kind' do
      expect(letters('<div class="f"><div>ab</div>cd</div>', '<div class="f"><p><i>ab</i></p></div>', '<div class="f"><div style="overflow:hidden">ab</div></div>')).to eq(['<[a]b>cd', '<<[a]b>>', '<[a]b>'])
      expect(letters('<div class="f"><div style="float:left">ab</div>cd</div>', '<div class="f"><div style="position:absolute">ab</div>cd</div>')).to eq(['<ab>[c]d', '<ab>[c]d'])
      others = ['<div style="display:flex">ab</div>', '<div style="display:table">ab</div>', '<div style="writing-mode:vertical-rl">ab</div>', '<div></div>', '<hr>', '<math><mi>x</mi></math>'].map {|first| %(<div class="f">#{first}cd</div>) }
      expect(letters(*others)).to eq(['<ab>cd', '<ab>cd', '<ab>cd', '<>cd', '<>cd', '<<x>>cd'])
      expect(letters('<div class="f"><button style="display:block">ab</button></div>', '<button class="f">ab</button>')).to eq(['<ab>', '[a]b'])
    end

    it 'have the innermost block\'s own where both have one' do
      session = session_of('<style>#o::first-letter { font-size: 30px } #i::first-letter { font-size: 20px }</style><div id="o"><div id="i">abc</div></div>')
      expect(rects_of(session, '#i').map {|rect| rect[2] }).to eq([12, 6, 6])
    end
  end

  describe 'its box' do
    # `styles`: the pseudo-element's, each over the block and the text the example is of.
    def expect_letter(*styles, html: 'abc def', block: '')
      styles.each {|style| expect_layout_golden %(<style>p { margin: 0 } p::first-letter { #{style} }</style><p style="#{block}">#{html}</p>) }
    end

    it 'is an inline one, of its own font and edges' do
      expect_letter('font-size:30px', 'font-size:30px;line-height:1', 'letter-spacing:5px', 'margin:0 5px 0 10px;padding:3px;border:2px solid', 'vertical-align:top;font-size:30px', 'padding:10%;margin:5%')
    end

    it 'has no size, position or display of its own' do
      expect_letter('width:50px;height:50px;position:absolute;display:block;overflow:hidden;transform:scale(2)')
    end

    it 'is a drop cap where it floats' do
      expect_letter('float:left;font-size:30px;line-height:1', 'float:right;font-size:30px', 'float:left;font-size:24px;padding:2px;margin:1px 4px;border:1px solid', html: 'abc def ghi jkl mno pqr stu vwx yz')
      expect_letter('float:left;font-size:30px;margin-right:10px', block: 'width:min-content')
      expect_letter('float:left;font-size:30px', html: 'a bc')
    end

    it 'inherits from the element the text is in, and from the ::first-line' do
      expect_letter('font-size:2em', html: '<b style="font-size:15px">abc</b> def')
      expect_layout_golden('<style>p { margin: 0 } p::first-letter { font-size: 2em } p::first-line { font-size: 20px; letter-spacing: 3px }</style><p>abc def</p>')
    end

    it 'is part of what its block is wide' do
      expect_letter('font-size:30px;padding:0 5px', block: 'width:min-content')
      expect_letter('font-size:30px;margin-right:10px', block: 'width:max-content')
    end

    it 'is laid out anew with what it is of' do
      session = session_of('<style>p { margin: 0 } .f::first-letter { font-size: 20px } .g::first-letter { float: left; font-size: 40px }</style><p class="f">abc</p><div>x</div>')
      widths = -> { rects_of(session, 'p').map {|rect| rect[2] } }
      expect(widths.call).to eq([12, 6, 6])
      steps = {
        %q[p.firstChild.data = '(de']                                       => [12, 12, 6],
        %q[p.prepend('f')]                                                  => [12, 6, 6, 6],
        %q[p.prepend(document.createElement('br'))]                         => [6, 6, 6, 6],
        %q[(p.firstChild.remove(), p.className = 'g')]                      => [24, 6, 6, 6],
        %q[p.className = '']                                                => [6, 6, 6, 6]
      }
      steps.each do |step, expected|
        session.execute_script("const p = document.querySelector('p'); #{step}")
        expect(widths.call).to eq(expected), step
      end
    end

    # (…in Dutch `ij` is one letter, and the rules' own style of it is what it was)
    it 'is laid out anew with the language of its text' do
      session = session_of('<style>p { margin: 0 } p::first-letter { font-size: 20px }</style><section lang="en"><p>ijs</p></section>')
      widths  = -> { rects_of(session, 'p').map {|rect| rect[2] } }
      expect(widths.call).to eq([12, 6, 6])
      session.execute_script("document.querySelector('section').lang = 'nl'")
      expect(widths.call).to eq([12, 12, 6])
      session.execute_script("document.querySelector('p').lang = 'en'")
      expect(widths.call).to eq([12, 6, 6])
    end
  end

  describe 'what the page sees of it' do
    it 'is its computed style' do
      session = session_of('<style>p { margin: 0 } p::first-letter { font-size: 2em; color: red; float: left; width: 50px }</style><p>abc</p>')
      style = session.evaluate_script(%q((({fontSize, color, float, display}) => [fontSize, color, float, display])(getComputedStyle(document.querySelector('p'), '::first-letter'))))
      expect(style).to eq(['20px', 'rgb(255, 0, 0)', 'left', 'block'])
      # (…Chrome's, the width it was laid out with; `auto` in Firefox)
      expect(session.evaluate_script(%q(parseFloat(getComputedStyle(document.querySelector('p'), '::first-letter').width)))).to be_within(0.1).of(12)
    end

    # (…WebDriver's text goes by the styles of elements)
    it 'is its case in `innerText`, and none of it in a driver\'s text' do
      session = session_of('<style>p::first-letter { text-transform: uppercase } #c { text-transform: capitalize } #c::first-letter { text-transform: none }</style><p id="a">“ab” cd</p><p id="b"><i>ab</i> cd</p><p id="c">ab cd</p>')
      expect(%w[a b c].map {|id| session.evaluate_script("document.getElementById('#{id}').innerText") }).to eq(['“Ab” cd', 'Ab cd', 'ab Cd'])
      expect(session.find('#a').text).to eq('“ab” cd')
      session.execute_script(%q(document.getElementById('a').firstChild.data = 'xy'))
      expect(session.evaluate_script(%q(document.getElementById('a').innerText))).to eq('Xy')
    end

    it 'is a rect of its own among those of its text' do
      session = session_of('<style>p { margin: 0 } p::first-letter { color: red } .f::first-letter { float: left }</style><p>abc def</p><p class="f">abc def</p>')
      rects = session.evaluate_script(<<~JS)
        [...document.querySelectorAll('p')].map((p) => {
          const range = document.createRange();
          range.selectNodeContents(p.firstChild);
          return [...range.getClientRects()].map(({x, width}) => [x, width].map(Math.round));
        })
      JS
      expect(rects).to eq([[[0, 6], [6, 36]], [[0, 6], [6, 36]]])
    end

    # (…a floated one is on no line: the space after it starts one)
    it 'leaves the white space after it out of `innerText` where it floats' do
      session = session_of('<style>p::first-letter { float: left }</style><p>I am</p><p>“A” man</p><p style="white-space:pre-wrap">I am</p>')
      expect(session.evaluate_script(%q([...document.querySelectorAll('p')].map((p) => p.innerText)))).to eq(['Iam', '“A”man', 'I am'])
      expect(session.all('p').map(&:text)).to eq(['I am', '“A” man', 'I am'])
    end

    it 'leaves a point beside a floated one to the line it is on' do
      session = session_of('<style>p { margin: 0 } p::first-letter { float: left; font-size: 30px }</style><p dir="rtl">אבג דהו</p>')
      expect([5, 60].map {|x| session.evaluate_script("document.caretPositionFromPoint(#{x}, 5).offset") }).to eq([1, 7])
    end

    it 'is the element its text is in under the pointer, and the offsets of that text' do
      session = session_of('<style>p { margin: 0 } p::first-letter { font-size: 40px; line-height: 40px; margin-left: 10px }</style><p><i>abc</i> def</p>')
      at = ->(x) { session.evaluate_script(<<~JS) }
        (() => {
          const {offsetNode, offset} = document.caretPositionFromPoint(#{x}, 27);
          return [document.elementFromPoint(#{x}, 27).localName, offsetNode.data, offset];
        })()
      JS
      expect([12, 30, 36, 39].map(&at)).to eq([['i', 'abc', 0], ['i', 'abc', 1], ['i', 'abc', 1], ['i', 'abc', 2]])
    end
  end

  it 'is painted in its own colour, on its own background' do
    session = session_of('<style>p { margin: 0 } p::first-letter { font-size: 40px; line-height: 40px; color: transparent; background: rgb(0, 128, 0) }</style><p>abc</p>')
    Dir.mktmpdir do |dir|
      raster = Raster.read(session.save_screenshot(File.join(dir, 'letter.png')))
      expect(raster[10, 20]).to eq([0, 128, 0, 255])
      expect(raster[30, 5]).to eq([255, 255, 255, 255])
    end
  end

  # (…one whose style comes out as it was is laid out no more: any other is, were it to differ in its colour alone)
  it 'is painted as its block, or a rule, makes it since' do
    session = session_of(<<~HTML)
      <style>
        body { margin: 0; color: red } p { margin: 0 } p::first-letter { font-size: 40px; line-height: 40px; background: currentcolor }
        .b p { color: blue } .g p::first-letter { background: rgb(0, 128, 0) } .g { width: 100px }
      </style><p><i>abc</i></p>
    HTML
    letter = lambda {
      Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'letter.png')))[2, 3] }
    }
    expect(letter.()).to eq([255, 0, 0, 255])
    session.execute_script("document.body.className = 'b'")
    expect(letter.()).to eq([0, 0, 255, 255])
    session.execute_script("document.body.className = 'g'")
    expect(letter.()).to eq([0, 128, 0, 255])
    session.execute_script("document.body.className = ''")
    expect(letter.()).to eq([255, 0, 0, 255])
  end
end
