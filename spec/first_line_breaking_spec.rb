# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What fits a block's first line is measured in its `::first-line`'s font and spacing, and the lines after it in the block's own
# (CSS Pseudo-Elements 4 §2.1: "the contents of the first formatted line" are what the pseudo-element holds). Chrome 159's and
# Firefox 162's figures alike, but where one is named.
RSpec.describe 'a line broken in its ::first-line font' do
  let(:text) { 'The quick brown fox jumps over the lazy dog and runs' }

  def session_of(html, block, first_line)
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <style>body { margin: 0 } #b { font: 16px 'Liberation Serif'; width: 200px; #{block} } #b::first-line { #{first_line} }</style>
      <div id="b">#{html}</div>
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|session| session.visit '/' }
  end

  # Each line as a script finds it, by a range over each character: its text and where that ends.
  def lines_of(html, block: '', first_line: 'font-size: 24px')
    session_of(html, block, first_line).evaluate_script(<<~JS)
      (() => {
        const walker = document.createTreeWalker(document.getElementById('b'), NodeFilter.SHOW_TEXT), range = document.createRange(), lines = [];
        for (let node; (node = walker.nextNode());) {
          for (let i = 0; i < node.length; i++) {
            range.setStart(node, i);
            range.setEnd(node, i + 1);
            const box = [...range.getClientRects()].pop();
            if (!box?.width) continue;
            if (!lines.length || box.top > lines.at(-1).bottom - 2) lines.push({text: '', bottom: 0});
            const line = lines.at(-1);
            line.text += node.data[i];
            line.bottom = Math.max(line.bottom, box.bottom);
            line.right = Math.round(box.right);
          }
        }
        return lines.map((line) => [line.text.trim(), line.right]);
      })()
    JS
  end

  it 'takes as many words as fit in the larger or the smaller font' do
    expect(lines_of(text)).to eq([['The quick brown', 164], ['fox jumps over the lazy dog', 179], ['and runs', 55]])
    expect(lines_of(text, first_line: 'font-size: 10px')).to eq([['The quick brown fox jumps over the lazy dog and', 200], ['runs', 28]])
  end

  it 'measures it in the family and the spacing too' do
    after = [['jumps over the lazy dog and', 181], ['runs', 28]]
    expect(lines_of(text, first_line: 'letter-spacing: 3px')).to eq([['The quick brown fox', 192], *after])
    expect(lines_of(text, first_line: 'word-spacing: 8px')).to eq([['The quick brown fox', 159], *after])
    expect(lines_of(text, first_line: 'font-family: "Liberation Mono"')).to eq([['The quick brown fox', 182], *after])
  end

  it 'gives it to what inherits it, and leaves an inline box its own' do
    expect(lines_of('The <span>quick brown fox jumps</span> over the lazy dog')).to eq([['The quick brown', 164], ['fox jumps over the lazy dog', 179]])
    expect(lines_of('The <span style="font-size: 12px">quick brown fox jumps over the lazy</span> dog and more')).to eq([['The quick brown fox jumps over the', 197], ['lazy dog and more', 112]])
  end

  it 'goes back to the block\'s own in the middle of a word cut at the line\'s end' do
    expect(lines_of('Thequickbrownfoxjumpsoverthelazydog', block: 'width: 100px; overflow-wrap: anywhere')).to eq([['Thequick', 91], ['brownfoxjump', 95], ['soverthelazydo', 97], ['g', 8]])
    expect(lines_of('The quickbrownfoxjumpsover', block: 'width: 100px; word-break: break-all')).to eq([['The quick', 97], ['brownfoxjump', 95], ['sover', 35]])
  end

  it 'ends the first line at a forced break' do
    expect(lines_of('The quick<br>brown fox jumps over the lazy dog')).to eq([['The quick', 97], ['brown fox jumps over the lazy', 196], ['dog', 24]])
    expect(lines_of("The quick\nbrown fox jumps", block: 'white-space: pre')).to eq([['The quick', 97], ['brown fox jumps', 109]])
  end

  it 'aligns and justifies each line by its own widths' do
    expect(lines_of(text, block: 'text-align: center')).to eq([['The quick brown', 182], ['fox jumps over the lazy dog', 190], ['and runs', 127]])
    expect(lines_of(text, block: 'text-align: justify')).to eq([['The quick brown', 200], ['fox jumps over the lazy dog', 200], ['and runs', 55]])
  end

  it 'asks its widest and its least content in it, of every line' do
    width = ->(html, block) { session_of(html, "width: auto; #{block}", 'font-size: 24px').evaluate_script("document.getElementById('b').getBoundingClientRect().width").round }
    expect(width.(text, 'width: max-content')).to eq(527)
    expect(width.('The quick', 'float: left')).to eq(97)
    expect(width.('The<br>quick brown fox', 'float: left')).to eq(159)
    expect(width.(text, 'width: min-content')).to eq(61)
  end

  it 'measures it in the case it has there' do
    expect(lines_of(text, first_line: 'font-size: 24px; text-transform: uppercase')).to eq([['The quick', 129], ['brown fox jumps over the lazy', 196], ['dog and runs', 83]])
    expect(lines_of(text, first_line: 'text-transform: uppercase')).to eq([['The quick brown fox', 185], ['jumps over the lazy dog and', 181], ['runs', 28]])
    expect(lines_of('thequickbrownfoxjumpsoverthelazydog and', block: 'width: 120px; overflow-wrap: anywhere', first_line: 'text-transform: capitalize')).to eq([['thequickbrownfo', 115], ['xjumpsoverthelaz', 114], ['ydog and', 59]])
    expect(lines_of("quick  brown\tfox jumps over the lazy dog", block: 'white-space: pre-wrap', first_line: 'text-transform: uppercase')).to eq([["quick  brown\tfox", 164], ['jumps over the lazy dog', 154]])
    expect(lines_of('quick brown fox', block: 'width: max-content', first_line: 'text-transform: uppercase')).to eq([['quick brown fox', 150]])
    # (…Firefox's, CSS Pseudo-Elements 4 §2.1.2: Chrome has the text the block's own case made, "THE QUICK BROWN")
    expect(lines_of('the quick brown fox jumps over the lazy dog', block: 'text-transform: uppercase', first_line: 'text-transform: none')).to eq([['the quick brown fox jumps', 172], ['over the lazy dog', 164]])
  end

  it 'has the lines a rule for its case makes as that comes and goes' do
    session = session_of('the <b>quick</b> brown fox jumps over the lazy dog', '', '')
    width   = -> { session.evaluate_script("document.querySelector('#b b').getBoundingClientRect().width").round }
    expect(width.()).to eq(38)
    session.execute_script "document.styleSheets[0].insertRule('#b::first-line { text-transform: uppercase }', 0)"
    expect(width.()).to eq(54)
    session.execute_script 'document.styleSheets[0].deleteRule(0)'
    expect(width.()).to eq(38)
  end

  # (…the spec's, and Chrome's of a page loaded so, which it leaves as it was here; Firefox gives a nested block none)
  it 'has the first line of a nested block as what is before that goes' do
    {removed: 'a.remove()', hidden: "a.style.display = 'none'", floated: "a.style.float = 'left'"}.each do |how, script|
      session = session_of('<p id="a" style="margin: 0">x</p><p style="margin: 0"><b>quick</b> brown</p>', '', 'font-size: 24px')
      width   = -> { session.evaluate_script("document.querySelector('#b b').getBoundingClientRect().width").round }
      before  = width.()
      session.execute_script "const a = document.getElementById('a'); #{script}"
      expect([how, before, width.()]).to eq([how, 38, 57])
    end
  end

  it 'has an inline-block that wraps off it in the block\'s own' do
    box     = ->(align) { %(The quick b <i style="display: inline-block; width: 100px; height: 20px; vertical-align: #{align}"></i> dog runs) }
    figures = %w[super sub 50%].to_h {|align|
      session = session_of(box.(align), "font-family: 'Liberation Sans'", 'font-size: 28px')
      [align, session.evaluate_script("[document.querySelector('#b i').getBoundingClientRect().y, document.getElementById('b').getBoundingClientRect().height]").map {|figure| figure.round(2) }]
    }
    # (…Chrome's heights: Firefox's lines are up to 1 apart from them)
    expect(figures).to eq('super' => [32, 62.33], 'sub' => [32, 52], '50%' => [32, 65])
  end

  it 'paints it in the case it has there' do
    shot = ->(html, first_line) {
      path = File.join(Dir.mktmpdir, 'case.png')
      session_of(html, '', first_line).save_screenshot path
      Raster.read(path).rgba
    }
    expect(shot.('the quick <u>brown fox jumps</u> over the lazy dog', 'text-transform: uppercase')).to eq(shot.('THE QUICK <u>BROWN FOX<br>jumps</u> over the lazy dog', ''))
  end

  # (…the ink of each line, by its colour: the first's as wide as the text on it is in its own font)
  it 'paints each line where it is laid out, in its own font and colour' do
    session = session_of(text, 'color: rgb(0, 0, 255)', 'font-size: 24px; color: rgb(255, 0, 0)')
    path    = File.join(Dir.mktmpdir, 'line.png')
    session.save_screenshot path
    image = Raster.read(path)
    reach = ->(rows, channel) {
      inked = (0...300).select {|x| rows.any? {|y| (pixel = image[x, y])[channel] - pixel[2 - channel] > 100 } }
      inked.empty? ? nil : inked.max
    }
    expect(reach.(0...26, 0)).to be_between(161, 165)
    expect(reach.(0...26, 2)).to be_nil
    expect(reach.(28...63, 2)).to be_between(176, 180)
    expect(reach.(28...63, 0)).to be_nil
  end

  # (…Firefox's; Chrome leaves out what of a text is on the lines after, `fox` here. WebDriver's text goes by the styles of
  # elements.)
  it "is its case in `innerText`, and none of it in a driver's text" do
    html = 'The quick <i>brown fox</i> <u style="text-transform: none">jumps</u> over the lazy dog'
    session = session_of(html, "width: 25%; font-family: 'Liberation Mono'", 'text-transform: uppercase')
    inner = -> { session.evaluate_script("document.getElementById('b').innerText") }
    session.current_window.resize_to(640, 600)
    expect(inner.()).to eq('THE QUICK BROWN fox jumps over the lazy dog')
    expect(session.evaluate_script("document.querySelector('i').innerText")).to eq('BROWN fox')
    session.current_window.resize_to(1000, 600)
    expect(inner.()).to eq('THE QUICK BROWN FOX jumps over the lazy dog')
    expect(session.find('#b').text).to eq('The quick brown fox jumps over the lazy dog')
    session.execute_script("document.getElementById('b').style.width = '380px'; document.querySelector('style').append('#b { text-transform: capitalize }')")
    expect(inner.()).to eq('THE QUICK BROWN FOX jumps OVER THE LAZY Dog')
  end

  # (Chrome 159 and Firefox 162. What the selection stringifies to has a first line as it is written.)
  it 'is not its case in what the selection is as a string, nor once its rule is gone' do
    session = session_of('one two', '', 'text-transform: uppercase')
    read    = ->(js) { session.evaluate_script("(() => { const b = document.getElementById('b'); #{js} })()") }
    expect(read.('getSelection().selectAllChildren(b); return [b.innerText, getSelection().toString()]')).to eq(['ONE TWO', 'one two'])
    session.execute_script("document.querySelector('style').textContent = '#b::first-letter { text-transform: uppercase }'")
    expect(read.('return b.innerText')).to eq('One two')
    session.execute_script("document.querySelector('style').textContent = ''")
    expect(read.('return b.innerText')).to eq('one two')
  end

  # (…Chrome's; Firefox styles no first line of a block in the one with the rule.)
  it 'is its case in `innerText` where it is on the first line of a block in it' do
    text = ->(html) { session_of(html, '', 'text-transform: uppercase').evaluate_script("document.getElementById('b').innerText") }
    expect(text.call('<p>one</p>two')).to                                                      eq("ONE\n\ntwo")
    expect(text.call('<ul style="list-style-position: inside"><li>one<li>two</ul>')).to        eq("ONE\ntwo")
    expect(text.call('<ul style="list-style: none"><li>one<li>two</ul>')).to                   eq("ONE\ntwo")
    # (…but of a list item with its marker outside, which Chrome paints in capitals all the same: Chrome and Firefox)
    expect(text.call('<ul><li>one<li>two</ul>')).to                                            eq("one\ntwo")
    expect(text.call('<div style="display: list-item">one</div>')).to                          eq('one')
  end

  # (…each read of many elements had looked for the first lines of them all; the layout alone moves what is on one.)
  it 'is read again where the width of the page moves its lines' do
    session = session_of('one two three', 'width: 50vw', 'text-transform: uppercase')
    read = -> { session.evaluate_script("document.getElementById('b').innerText") }
    wide = read.call
    expect(read.call).to eq(wide)
    session.current_window.resize_to 120, 600
    expect(read.call).not_to eq(wide)
    expect(read.call.casecmp?('one two three')).to be(true)
  end

  # (…Chrome 159, which draws it in the line's, and Firefox 162.)
  it 'is not its case in `innerText` where the text is directly in a `display: contents` element' do
    session = session_of('one <i style="display:contents">two</i>', '', 'text-transform: uppercase')
    expect(session.evaluate_script("document.getElementById('b').innerText")).to eq('ONE two')
  end
end
