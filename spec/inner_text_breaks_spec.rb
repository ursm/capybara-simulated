# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The line breaks `innerText` puts between blocks — the "required line break count" half of the
# rendered-text collection steps. The walk appended a `\n` the moment it met a block and skipped a
# child whose collected text was empty, which got three things wrong at once: an empty block
# contributed nothing where it should contribute a break, two of them contributed two breaks where
# the requirements MERGE into one, and a nested one contributed a break per level.
#
# Modelling the requirement as a PENDING count — written only when something follows it, never at
# the end of a walk, because a trailing break is the PARENT's to ask for — answers all three, and
# `<p>`'s count of 2 falls out of the same place.
#
# Every figure is Chrome 151-measured on this machine.
RSpec.describe 'innerText line breaks' do
  def inner_text(html)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><body></body></html>']] })
    session.visit '/'
    session.evaluate_script(<<~JS)
      (function () {
        var d = document.createElement('div');
        d.innerHTML = #{html.to_json};
        document.body.appendChild(d);
        return d.innerText;
      })()
    JS
  end

  def evaluate(script)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] })
    session.visit '/'
    session.evaluate_script(script)
  end

  # An empty block still generates a box, and a box on its own line is a line break.
  it 'breaks around an empty block' do
    expect(inner_text('abc<div></div>def')).to eq("abc\ndef")
    expect(inner_text('abc<hr>def')).to        eq("abc\ndef")
  end

  # …and two of them ask for the same break, not one each: the requirements merge, and the
  # collapsible white-space between them renders nothing at all.
  it 'merges the breaks two blocks ask for' do
    expect(inner_text('abc <hr> <hr>def')).to             eq("abc\ndef")
    expect(inner_text('abc<div></div><div></div>def')).to eq("abc\ndef")
  end

  # A block that does not RENDER contributes neither text nor break — the question the walk asks is
  # whether the box exists, not whether the string does.
  it 'ignores a block that generates no box' do
    expect(inner_text('abc<div style="display:none"></div>def')).to eq('abcdef')
    expect(inner_text('abc<span></span>def')).to                    eq('abcdef')
  end

  # Nesting asks once per boundary, not once per level: the walk never writes the break its own
  # block-ness earns, because that is the parent's to ask for.
  it 'asks once per boundary however deep the blocks nest' do
    expect(inner_text('abc<table><td>def</table>ghi')).to eq("abc\ndef\nghi")
    expect(inner_text('a<div>b</div>c')).to               eq("a\nb\nc")
    expect(inner_text('<table><tr><td>abc<caption>def</caption></table>')).to eq("abc\ndef")
  end

  # An element asks for its breaks by its used `display` — block-level or `table-caption` — not by its tag: a span shown
  # as a block, a caption or a flex container asks, a div shown inline does not (Chrome).
  it 'asks for the breaks its display, not its tag, earns' do
    expect(inner_text('abc<span style="display:block">def</span>ghi')).to        eq("abc\ndef\nghi")
    expect(inner_text('abc<div style="display:inline">def</div>ghi')).to         eq('abcdefghi')
    expect(inner_text('abc<span style="display:table-caption">def</span>ghi')).to eq("abc\ndef\nghi")
    expect(inner_text('abc<span style="display:flex">def</span>ghi')).to          eq("abc\ndef\nghi")
    expect(inner_text('abc<span style="display:list-item">def</span>ghi')).to     eq("abc\ndef\nghi")
  end

  # A block's breaks get out of the inlines around it — a link, a label, a button, an inline-block or a box-less element
  # holding a card — to be put between it and what the inlines' parent has either side (HTML's required line break
  # counts merge into the parent's; Chrome = Firefox).
  it 'puts the breaks a block inside an inline owes either side of the inline' do
    expect(inner_text('<div style="display:inline"><div>b</div></div>c')).to                eq("b\nc")
    expect(inner_text('a<div style="display:inline"><div>b</div></div>c')).to               eq("a\nb\nc")
    expect(inner_text('<ul style="display:inline"><li>a</li><li>b</li></ul>z')).to          eq("a\nb\nz")
    expect(inner_text('x<a href="#"><div>card</div></a>y')).to                               eq("x\ncard\ny")
    expect(inner_text('x<span><p>para</p></span>y')).to                                      eq("x\n\npara\n\ny")
    expect(inner_text('x<label><div>l</div>tail</label>y')).to                               eq("x\nl\ntaily")
    expect(inner_text('x<span style="display:inline-block"><div>i</div></span>y')).to        eq("x\ni\ny")
    expect(inner_text('x<span style="display:contents"><div>c</div></span>y')).to           eq("x\nc\ny")
  end

  # …but a table shown inline is no line of its own: its rows' separators stay inside it, and the breaks a block in a cell
  # or its caption owes go either side of that block, as through any inline (Chrome = Firefox).
  it 'keeps the breaks of a table shown inline inside it' do
    expect(inner_text('abc<table style="display:inline-table"><tr><td>x</td><td>y</td></tr></table>def')).to eq("abcx\tydef")
    expect(inner_text('abc<table style="display:inline-table"><tr><td>x</td></tr><tr><td>z</td></tr></table>def')).to eq("abcx\nzdef")
    expect(inner_text('<table style="display:inline"><tr><td>a</td></tr></table>b')).to eq('ab')
    expect(inner_text('abc<table style="display:inline-table"><tr><td><div>x</div></td></tr></table>def')).to eq("abc\nx\ndef")
    expect(inner_text('abc<table style="display:inline-table"><caption>cap</caption><tr><td>x</td></tr></table>def')).to eq("abc\ncap\nxdef")
  end

  # HTML's innerText puts a line feed after a `table-row` and a tab after a `table-cell` — each but the last of its table
  # or row — by its used display, whatever its tag: a div shown as a row is one, a `<tr>` shown inline is not, one shown
  # as a block is a block, and the rows of every row group are the table's (Chrome = Firefox, measured 2026-12-21).
  it 'separates rows and cells by their display' do
    expect(inner_text('<div style="display:table-row">a</div><div style="display:table-row">b</div>')).to eq("a\nb")
    expect(inner_text(%(<div style="display:table"><span style="display:table-row"><span style="display:table-cell">abc</span></span>\n<span style="display:table-row"><span style="display:table-cell">def</span></span></div>))).to eq("abc\ndef")
    expect(inner_text('a<div style="display:table-cell">b</div><div style="display:table-cell">c</div>d')).to eq("ab\tcd")
    expect(inner_text('<table><tr style="display:inline"><td>a</td></tr><tr><td>b</td></tr></table>')).to eq('ab')
    expect(inner_text('<table><tr style="display:block"><td>a</td></tr><tr><td>b</td></tr></table>')).to eq("a\nb")
    expect(inner_text('<table><tr><td style="display:block">a</td><td>b</td></tr></table>')).to eq("a\nb")
    expect(inner_text('<table><tbody><tr><td>a</td></tr></tbody><tbody><tr><td>b</td></tr></tbody></table>')).to eq("a\nb")
    expect(inner_text('<table><tr><td>a</td></tr><tr style="display:none"><td>b</td></tr></table>')).to eq('a')
    expect(inner_text('<span style="display:table-row">a</span>b')).to eq('ab')
  end

  # …a row written straight in its table, a row group after it, is followed by that group's rows too (Chrome = Firefox).
  it 'separates a row from the rows of a row group after it' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><table><tr><td>b</td></tr></table>']] })
    session.visit '/'
    text = session.evaluate_script(<<~JS)
      (() => {
        const table = document.querySelector('table');
        const row = document.createElement('tr');
        row.innerHTML = '<td>a</td>';
        table.insertBefore(row, table.tBodies[0]);
        return table.innerText;
      })()
    JS
    expect(text).to eq("a\nb")
  end

  # A cell lays its content out as a block of its own does: the collapsible white space at either end of it renders
  # nothing — before its tab, before its row's line feed — and text beside it is an anonymous cell's (Chrome = Firefox).
  it 'collapses the white space at the edges of a cell' do
    expect(inner_text('<table><tr><td> a </td><td> b </td></tr></table>')).to eq("a\tb")
    expect(inner_text("<table><tr><td>a </td></tr><tr><td>\n  b\n</td></tr></table>")).to eq("a\nb")
    expect(inner_text('<div style="display:table"><span style="display:table-cell">a</span> x <span style="display:table-cell">b</span></div>')).to eq("a\txb")
  end

  # …but a PRESERVED space at the end of one stays, before its tab and its row's line feed alike (Chrome).
  it 'keeps a preserved space at the end of a cell' do
    expect(inner_text('<table><tr><td style="white-space:pre-wrap">a </td><td>b</td></tr></table>')).to eq("a \tb")
    expect(inner_text('<table><tr><td style="white-space:pre-wrap">a </td></tr><tr><td>b</td></tr></table>')).to eq("a \nb")
    expect(inner_text('<table><tr><td><pre>code  </pre></td><td>b</td></tr></table>')).to eq("code  \n\tb")
    expect(inner_text('<table><tr><td>x</td><td style="white-space:pre-wrap">a </td></tr></table>z')).to eq("x\ta \nz")
  end

  # …and the line feed and the tab are TEXT, which the required breaks of a block in a cell are written in front of, not
  # merged with: a block ending a row's last cell is a line, its row's line feed another (Chrome = Firefox).
  it 'writes the breaks a block in a cell owes besides its row\'s line feed' do
    expect(inner_text('<table><tr><td><div>x</div></td></tr><tr><td>y</td></tr></table>')).to eq("x\n\ny")
    expect(inner_text('<table><tr><td>a</td></tr><tr><td><div>b</div></td></tr></table>')).to eq("a\n\nb")
    expect(inner_text('<table><tr><td><p>a</p></td></tr><tr><td>b</td></tr></table>')).to eq("a\n\n\nb")
    expect(inner_text('<table><tr><td>a</td><td><div>b</div></td></tr></table>')).to eq("a\t\nb")
    expect(inner_text('<table><tr><td><div>a</div></td><td>b</td></tr></table>')).to eq("a\n\tb")
    expect(inner_text('<table><tr><td><table><tr><td>a</td></tr><tr><td>b</td></tr></table></td></tr><tr><td>c</td></tr></table>')).to eq("a\nb\n\nc")
  end

  # A `<p>` asks for TWO — a blank line either side — and keeps asking however it is displayed.
  it 'gives a paragraph a blank line either side' do
    expect(inner_text('123<p style="display:block">abc')).to        eq("123\n\nabc")
    expect(inner_text('123<p style="display:inline-block">abc')).to eq("123\n\nabc")
    expect(inner_text('abc<p></p>def')).to                          eq("abc\n\ndef")
  end

  # A cell contributes its TAB whether or not it holds anything, and the trailing ones survive:
  # trimming every kind of whitespace off a line took the separators with it.
  it 'keeps the tab an empty cell contributes' do
    expect(inner_text('<table><tr><td>abc<td><td>def</table>')).to eq("abc\t\tdef")
    expect(inner_text('<table><tr><td>abc<td><td></table>')).to    eq("abc\t\t")
  end

  # `white-space` is an INHERITED property, so a descendant can leave the mode its ancestor set.
  # It could not before: the walk read the author cascade — where `<pre>`'s `white-space: pre` is
  # invisible, being a UA rule — so `<pre>` was special-cased by TAG and the preserve flag was made
  # sticky to fake the inheritance. It goes through the same resolution layout uses now, which
  # reads `declaredValue ?? uaDefault` up the ancestors.
  it 'lets a descendant leave the white-space mode its ancestor set' do
    expect(inner_text('<pre>a  <span style="white-space:normal">b   c</span>  d</pre>'))
      .to eq("a  b c  d")
    expect(inner_text('<div style="white-space:pre-line">x  <span style="white-space:pre">a  b</span>  y</div>'))
      .to eq("x a  b y")
  end

  # A `<textarea>`'s content is its VALUE, not rendered text, so it contributes nothing to an
  # ancestor — while the element asked about itself still answers with the value, which is what
  # Capybara reads.
  it 'keeps a textarea value out of its ancestor' do
    expect(inner_text('<textarea>a  b</textarea>')).to eq('')
  end

  # An ATOMIC INLINE renders as a box of its own, so it does not join the collapsible white space
  # on either side of it into one run — where an empty inline does.
  it 'separates the white space around an atomic inline' do
    expect(inner_text('abc <img> def')).to  eq('abc  def')
    expect(inner_text('abc <span></span> def')).to eq('abc def')
    expect(inner_text("abc <span style='display:inline-block'></span> def")).to eq('abc  def')
  end

  # …at the start of its line too, after a break or a block, whatever kind it is; one laid out as a block ends the line before
  # it, and its own line's white space goes. (Chrome 159 and Firefox 162.)
  it 'keeps the white space beside an image on a line of its own' do
    expect(inner_text('a<br><img> b')).to                          eq("a\n b")
    expect(inner_text('<b>a<br><img></b> b')).to                   eq("a\n b")
    expect(inner_text('<p>q</p><img> b')).to                       eq("q\n\n b")
    expect(inner_text('<p>q</p><img> <b>b</b>')).to                eq("q\n\n b")
    expect(inner_text('<div>q</div><img> <div>b</div>')).to        eq("q\nb")
    expect(inner_text('a <canvas></canvas> b')).to                 eq('a  b')
    expect(inner_text('a <video></video> b')).to                   eq('a  b')
    expect(inner_text('a <iframe></iframe> b')).to                 eq('a  b')
    expect(inner_text('a <img style="display:block"> b')).to       eq("a\nb")
    expect(inner_text('a <img><p> b</p>')).to                      eq("a \n\nb")
  end

  # White space with a line feed in it beside a ZERO WIDTH SPACE renders nothing (CSS Text 3 §4.1.3).
  it 'drops the line feed beside a zero width space, and the spaces around it' do
    expect(inner_text("a \n\u200Bb")).to  eq("a\u200Bb")
    expect(inner_text("a\u200B\n b")).to  eq("a\u200Bb")
    expect(inner_text("a \u200B b")).to   eq("a \u200B b")
  end

  # …and an inline-block, -flex or -table lays its content out as a block does: its own leading and trailing collapsible
  # white space renders nothing (Chrome = Firefox).
  it 'drops the white space at either end of an atomic inline\'s content' do
    expect(inner_text("123<span style='display:inline-block'> abc </span>def")).to eq('123abcdef')
    expect(inner_text("a <span style='display:inline-block'> b </span> c")).to eq('a b c')
    expect(inner_text("a<span style='display:inline-block'>&nbsp;b </span>c")).to eq("a\u00a0bc")
    expect(inner_text("<span style='display:inline-block'>a </span><span style='display:inline-block'> b</span>")).to eq('ab')
    expect(inner_text("x <span style='display:inline-flex'> abc </span> y")).to eq('x abc y')
  end

  # The white space at the end of a block goes with its line, the one before a line break too, whatever is beside it. (Chrome 159
  # and Firefox 162.)
  it 'drops the white space a line ends in beside an image' do
    expect(inner_text('<div>a</div><img> <br>b')).to        eq("a\n\nb")
    expect(inner_text('<div>a </div><img> b')).to           eq("a\n b")
    expect(inner_text('<div><img> </div><img>x')).to        eq('x')
    expect(inner_text('<div>a<img> </div><img>')).to        eq('a')
    expect(inner_text('<ul><li><img> </li></ul>')).to       eq('')
    expect(inner_text('<div>L <img> </div>x')).to           eq("L \nx")
    expect(inner_text('<label>L <input> </label><p>x')).to  eq("L \n\nx")
    expect(inner_text('<table><td>a <img> <td>b')).to       eq("a \tb")
    expect(inner_text('<button> </button> <div><img></div>')).to eq('')
  end

  # A box out of the flow is on no line: the white space round it is one stretch of the line it is written in, which goes on past
  # it, and renders nothing only where that line ends. (Chrome 159 and Firefox 162; 2026-12-27.)
  it 'keeps the white space of the line a float or a positioned box is written in' do
    ['float:left', 'position:absolute'].each do |style|
      box = "<b style='#{style}'>b</b>"
      expect(inner_text("a #{box} c")).to                 eq("a \nb\nc")
      expect(inner_text("a#{box} c")).to                  eq("a\nb\n c")
      expect(inner_text("a#{box} #{box} c")).to           eq("a\nb\n \nb\nc")
      expect(inner_text("a <i>#{box}</i> c")).to          eq("a \nb\nc")
      expect(inner_text("<i>a#{box} </i>c")).to           eq("a\nb\n c")
      expect(inner_text("a #{box} <p>c</p>")).to          eq("a\nb\n\nc")
      expect(inner_text("a #{box} <br>c")).to             eq("a\nb\n\nc")
      expect(inner_text("a <div>#{box} c</div>")).to      eq("a\nb\nc")
      expect(inner_text("a <b style='#{style}'></b> c")).to eq("a \nc")
      expect(inner_text("a <div><b style='#{style}'></b> c</div>")).to eq("a\nc")
    end
  end

  # …but the box's own white space, which it shows before a control or where it is preserved.
  it 'keeps the space a float or a positioned box ends in' do
    expect(inner_text('b<br><b style="float:left">a <input></b>')).to                                 eq("b\n\na ")
    expect(inner_text('<div>b<br><b style="float:left">a <button></button></b></div>c')).to           eq("b\n\na \nc")
    expect(inner_text('b <b style="position:absolute;white-space:pre">a </b> c')).to                  eq("b \na \nc")
  end

  # …and so in a selection: Firefox, where Chrome has two line feeds.
  it 'puts one break before a block with a control alone in it, in a selection too' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>b<div><div><input></div>two</div>']] })
    session.visit '/'
    expect(session.evaluate_script('(getSelection().selectAllChildren(document.body), getSelection().toString())')).to eq("b\ntwo")
    expect(inner_text('b<div><div><input></div>two</div>')).to eq("b\ntwo")
  end

  # …and a `<select>` is a box on its line, whatever lines its options are. (Chrome 159; Firefox reads no option.)
  it 'keeps the white space beside a select' do
    select = '<select><option>one</option></select>'
    expect(inner_text("a #{select} c")).to           eq("a \none\n c")
    expect(inner_text("#{select} #{select}")).to     eq("one\n \none")
    expect(inner_text("a #{select}<p>c</p>")).to     eq("a \none\n\nc")
    expect(inner_text("<label>N #{select}</label> <label>M #{select}</label>")).to eq("N \none\n M \none")
  end

  # What a closed drop-down has in it is not rendered: its text as written, as of any element that is not. (Chrome 159 and
  # Firefox 162.)
  it 'is the text of an option as written where its drop-down is closed' do
    options = '<optgroup label="G"><option style="text-transform:uppercase"> one  two </option></optgroup>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><select>#{options}</select><select size=3>#{options}</select>"]] })
    session.visit '/'
    expect(session.evaluate_script("[...document.querySelectorAll('option, optgroup')].map((o) => o.innerText)")).to eq([' one  two ', ' one  two ', 'ONE TWO', 'ONE TWO'])
  end

  # …and a required break SEPARATES: with nothing left before it — the input renders but
  # contributes no text, and the space it kept apart is stripped — there is nothing to separate.
  it 'writes no break when nothing precedes it' do
    expect(inner_text('<input> <div>abc</div>')).to eq('abc')
  end

  # A shadow HOST only looks empty from here — its rendered content is in its shadow tree, which
  # this walk does not descend into — so it is not the empty block the rule above is about.
  # Capybara's own suite pins the shape: an empty-looking host between two inlines reads as a
  # space, not a line break.
  it 'does not treat a shadow host as an empty block' do
    html = <<~HTML
      <!DOCTYPE html><html><body><div id="host"></div><script>
        var root = document.getElementById('host').attachShadow({ mode: 'open' });
        root.innerHTML = '<span>some text</span>\\n<div id="h"></div>\\n<a href="scroll.html">scroll.html</a>';
        root.getElementById('h').attachShadow({ mode: 'open' }).innerHTML = '<div>nested text</div>';
      </script></body></html>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    expect(session.find(:css, '#host').shadow_root.text).to eq('some text scroll.html')
  end

  # An inline element's own text is what its line shows of it. (Chrome 159 and Firefox 162, as the next one's.)
  it 'keeps the space at the ends of an inline element that its line shows' do
    texts = lambda {|*lines|
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html>#{lines.map {|line| "<div>#{line}</div>" }.join}"]] })
      session.visit '/'
      session.evaluate_script("[...document.querySelectorAll('b')].map((b) => b.innerText)")
    }
    expect(texts.('a<b> c </b>d', 'a <b> c </b> d', 'a<b> </b>c', 'a <b> </b>c', 'a<i><b> c </b></i>d')).to eq([' c ', 'c ', ' ', '', ' c '])
    expect(texts.('<b> c </b>', '<p>a</p><b> c </b><p>d</p>', 'a<br><b> c </b><br>d', 'a<i style="display:inline-block"><b> c </b></i>d')).to eq(%w[c c c c])
    expect(texts.('a<b style="display:inline-block"> c </b>d', 'a<b style="display:contents"> c </b>d')).to eq(['c', ' c '])
    expect(texts.('a<i style="display:none">x </i><b> c </b><i style="position:absolute">x</i>', '<img><b> c </b><img>')).to eq([' c', ' c '])
  end

  it 'has the spaces beside what `visibility` hides as its line has them' do
    unseen = 'style="visibility:hidden"'
    expect(inner_text("a <i #{unseen}>b</i> c")).to eq('a  c')
    expect(inner_text("a <i #{unseen}>b </i> c")).to eq('a c')
    expect(inner_text("a <i #{unseen}>b</i>")).to eq('a ')
    expect(inner_text("a <i #{unseen}><br></i> c")).to eq('ac')
    expect(inner_text("a <p #{unseen}>b</p> c")).to eq('ac')
    expect(inner_text(%(a <p #{unseen}><i style="visibility:visible">b </i></p> c))).to eq('abc')
    expect(inner_text("a <div #{unseen}></div> c")).to eq('ac')
    expect(inner_text("a <hr #{unseen}> c")).to eq('ac')
    expect(inner_text("a <table #{unseen}><td></table> c")).to eq('ac')
    expect(inner_text("a <select #{unseen}><option>b</select> c")).to eq('a  c')
    expect(inner_text(%(a <b style="display:inline-block;visibility:hidden"><div>b</div></b> c))).to eq('a  c')
    expect(inner_text("a <i #{unseen}>b </i>")).to eq('a ')
    expect(inner_text("<div>a <i #{unseen}>b<img> </i></div>")).to eq('a ')
    expect(inner_text("a <i #{unseen}><b style='float: left'>b</b></i>")).to eq('a')
    expect(inner_text("a <i #{unseen}>b <br>c</i>d")).to eq('a d')
    expect(inner_text("<b style='white-space: pre'>a </b><div><i #{unseen}>b</i> </div>")).to eq('a ')
    # (…and a box out of the flow as its own lines have them)
    expect(inner_text("<i #{unseen}>x</i><b style='float: left'>b </b>c")).to eq("b\nc")
    expect(inner_text("<div #{unseen}>x</div><b style='position: absolute'> b </b> c")).to eq("b\nc")
    expect(inner_text("<div style='position: absolute'>a <i #{unseen}>b<img> </i></div>")).to eq('a ')
  end

  # What a slot takes is on the line of what is round the slot: a host's children, each read by itself or in the host's text.
  # (Chrome 159 and Firefox 162; 2026-12-27.)
  it 'shows the space of a slotted element that the line of its slot shows' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id=h></div>']] })
    session.visit '/'
    read = lambda {|shadow, light|
      session.evaluate_script(<<~JS)
        (() => {
          h.innerHTML = '<div></div>';
          const host = h.firstChild;
          host.innerHTML = #{light.to_json};
          host.attachShadow({mode: 'open'}).innerHTML = #{shadow.to_json};
          return [...host.children, host].map((e) => e.innerText);
        })()
      JS
    }
    expect(read.call('x<slot></slot>y', '<b> c </b>')).to                                          eq([' c ', ' c '])
    expect(read.call('x <slot></slot> y', '<b> c </b>')).to                                        eq(['c ', 'c '])
    expect(read.call('<slot name=s></slot>', 'a<b slot=s> c </b>d')).to                            eq(%w[c c])
    expect(read.call('x<div><slot></slot></div>', '<b> c </b>')).to                                eq(%w[c c])
    expect(read.call('x<slot name=s></slot>y<slot></slot>z', 'a <b slot=s> c </b> d')).to          eq([' c ', 'a  c d'])
    expect(read.call('<slot name=a></slot><slot name=b></slot>', '<b slot=b>b </b><b slot=a>a </b>')).to eq(['b', 'a ', 'ba '])
  end

  it 'leaves out what a slot holds where something is assigned to it, but for its place on the line' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><section>light</section><section></section>']] })
    session.visit '/'
    texts = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('section')].map((host) => {
        const root = host.attachShadow({mode: 'open'});
        root.innerHTML = '<div>in <slot>own</slot></div><div>in <slot></slot> on</div>';
        return [...root.children].map((div) => div.innerText);
      })
    JS
    expect(texts).to eq([['in ', 'in on'], ['in own', 'in on']])
  end

  it 'breaks no line at a `display: contents` child of a flex container' do
    expect(inner_text('<div style="display:flex">a<b style="display:contents"> c <i> e </i> f </b>d</div>')).to eq("a c\ne\nf d")
  end

  # A replaced element shown as a block is one: a line of its own (HTML's step "If node's used value of 'display' is
  # block-level"; a meter and a progress too: Chrome 159 and Firefox 162, 2026-12-31).
  it 'breaks the lines round a replaced element shown as a block' do
    %w[canvas img video iframe progress meter button].each do |tag|
      expect(inner_text("<div>abc <#{tag} style='display:block'></#{tag}> def</div>")).to eq("abc\ndef"), tag
    end
  end

  # What is rendered is its computed display's to say, a script's and a style sheet's too, which the page's own rules can
  # show; what a control or an image holds is not (Chrome, Firefox).
  it 'writes a script that is shown, and nothing written in a control or an image' do
    expect(inner_text('x<script style="display:block">abc</script>y')).to eq("x\nabc\ny")
    expect(inner_text('x<style style="display:inline">b{}</style>y')).to  eq('xb{}y')
    expect(inner_text('x<script>abc</script>y')).to                       eq('xy')
    expect(inner_text('x<textarea>abc</textarea>y')).to                   eq('xy')
    texts = evaluate(<<~JS)
      ['textarea', 'img', 'input', 'select', 'wbr'].map((name) => {
        const el = document.body.appendChild(document.createElement(name));
        el.append('abc');
        const shown = el.innerText;
        el.style.display = 'none';
        return [name, shown, el.innerText];
      })
    JS
    expect(texts).to eq(%w[textarea img input select wbr].map {|name| [name, '', 'abc'] })
  end
end
