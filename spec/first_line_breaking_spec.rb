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

  it 'asks its widest content in it, of the first line alone' do
    width = ->(html, block) { session_of(html, "width: auto; #{block}", 'font-size: 24px').evaluate_script("document.getElementById('b').getBoundingClientRect().width").round }
    expect(width.(text, 'width: max-content')).to eq(527)
    expect(width.('The quick', 'float: left')).to eq(97)
    # (…Firefox's; Chrome measures every line in it, 159 and 61)
    expect(width.('The<br>quick brown fox', 'float: left')).to eq(106)
    expect(width.(text, 'width: min-content')).to eq(41)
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
end
