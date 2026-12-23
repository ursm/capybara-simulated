# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `::first-line { line-height }`: the pseudo-element's line height is its first line's own (CSS Pseudo-Elements 4 §2.1.2),
# taller or shorter than the block's, for the text that inherits the block's. It is the innermost block's first line that
# takes it — the first in-flow block's in the one the rule is for — and an inner block's `::first-line` over an outer's.
# Every figure is Chrome's; Firefox differs where it says so, holding the block's own strut to the first line and leaving a
# block inside alone, neither of which the text does.
RSpec.describe '::first-line line-height' do
  def page_of(body)
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <style>
        section { line-height: 20px } ul { margin: 0 }
        .tall::first-line { line-height: 50px } .taller::first-line { line-height: 70px }
        .short::first-line { line-height: 10px } .number::first-line { line-height: 3 }
        .red::first-line { color: red } .big::first-line { font-size: 24px; line-height: 30px }
      </style>
      #{body}
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
  end

  # `shapes` by its height: each in a section of its own, of 20px lines.
  def expect_heights(shapes)
    session = page_of(shapes.keys.map {|html| "<section>#{html}</section>" }.join)
    heights = session.evaluate_script("[...document.querySelectorAll('section')].map((s) => s.offsetHeight)")
    expect(shapes.keys.zip(heights).to_h).to eq(shapes)
  end

  it 'is the height of the first line, and of no other' do
    expect_heights(
      '<div class="tall">a</div>'                                          => 50,
      '<div class="tall">a<br>b</div>'                                     => 70,
      '<div class="tall" style="width:1px">a b c</div>'                    => 90,
      '<div class="short">a<br>b</div>'                                    => 30, # Firefox: 40
      '<div class="number" style="font-size:10px">a<br>b</div>'            => 50,
      '<div class="tall">a<b style="line-height:30px">b</b><br>c</div>'    => 70,
      '<div class="tall">a<b style="vertical-align:10px">b</b><br>c</div>' => 80,
      '<ul><li class="tall">a<br>b</li></ul>'                              => 70,
      '<div class="tall" style="display:flex">a</div>'                     => 20,
      '<div class="tall"><b style="display:inline-block">b</b>a</div>'     => 50,
      '<div class="tall"><b style="float:left">b</b>a</div>'               => 50,
      '<div class="tall"><b style="position:absolute">b</b>a</div>'        => 50
    )
  end

  it 'is that of the first block in it, where its first line is' do
    expect_heights(
      '<div class="tall">a<div>b</div>c</div>'                             => 90,
      '<div class="tall"><div>a</div>b</div>'                              => 70, # Firefox: 40
      '<div class="tall"><div>a</div><div>b</div></div>'                   => 70, # Firefox: 40
      '<div class="tall"><div style="line-height:30px">a<br>b</div></div>' => 80, # Firefox: 60
      '<div class="tall"><div style="overflow:hidden">a</div></div>'       => 50, # Firefox: 20
      '<div class="tall"><div class="taller">a</div></div>'                => 70,
      '<div class="big" style="font-family:Arial">a<i style="display:inline-block;height:30px"></i></div>' => 37,
      '<div class="red"><div style="line-height:30px">a<br>b</div></div>'  => 60,
      '<div class="tall"><div class="red">a<br>b</div></div>'              => 40,
      '<div class="tall"><div style="display:flex">a</div>b</div>'         => 40,
      '<div class="tall"><b style="float:left">f</b><div>a</div></div>'    => 50, # Firefox: 20
      '<div class="tall"><div><div>a</div>b</div><div>c</div></div>'       => 90  # Firefox: 60
    )
  end

  # Firefox: 66, 66 and 55, by the font box it has.
  it 'aligns the box its line height makes against the font it is in' do
    aligned = ->(value) { %(<div class="tall" style="font-family:Arial">a<span style="vertical-align:#{value}">b</span></div>) }
    expect_heights(aligned.('text-top') => 66, aligned.('text-bottom') => 67, aligned.('super') => 56)
  end

  # The subtree a pass laid out is not walked again where nothing in it changed: its first line may have.
  it 'follows a rule that comes and goes, in a block inside too' do
    session = page_of('<section id="o"><div id="i">a<br>b</div><div id="z">c</div></section>')
    read    = ->(step) { session.evaluate_script("(() => { #{step}; return i.offsetHeight })()") }

    expect(read.('')).to eq(40)
    expect(read.("o.className = 'tall'")).to eq(70)
    expect(read.("z.textContent = 'cc'")).to eq(70)
    expect(read.("i.className = 'taller'")).to eq(90)
    expect(read.("o.insertAdjacentHTML('afterbegin', '<div>n</div>')")).to eq(90)
    expect(read.("i.className = ''")).to eq(40)
    expect(read.('o.firstChild.remove()')).to eq(70)
    expect(read.("o.className = ''")).to eq(40)
  end
  # (Chrome and Firefox both, outside a `::first-line`: what the marker is by its own line height.)
  it 'leaves a marker on the line the height it has' do
    list = ->(style) { "<ul class=\"#{style}\" style=\"line-height:normal;font:16px/normal Arial;list-style:decimal inside\"><li>a</li></ul>" }
    expect_heights(list.('short') => 18, list.('tall') => 50)
  end

  # …and an inline box on it, of the font size the line has, is as tall as that font: 30px and then 16.
  it 'gives an inline box on the line the font size of the line' do
    boxes = lambda {|style|
      session = page_of("<style>body { margin: 0 } .large::first-line { font-size: 30px }</style><div class=\"large\" style=\"font:16px/1.5 monospace\"><span style=\"#{style}\">a</span> b<br><span>c</span></div>")
      session.evaluate_script("[...document.querySelectorAll('span')].map((s) => { const r = s.getBoundingClientRect(); return [r.y, r.height] })")
             .map {|box| box.map {|v| v.round(1) } }
    }
    expect(boxes.('')).to eq([[2, 41], [46, 22]])
    expect(boxes.('vertical-align:5px')).to eq([[2, 41], [51, 22]])
    expect(boxes.('vertical-align:middle')).to eq([[5.5, 41], [49.5, 22]])
    expect(boxes.('vertical-align:text-top')).to eq([[4, 41], [48, 22]])
    # …but one of a font size of its own, the block's or another, has that — and one of a share of the line's, that of it
    expect(boxes.('font-size:16px')).to eq([[17, 22], [46, 22]])
    expect(boxes.('font-size:.5em')).to eq([[18, 20], [46, 22]])
    # …and an atomic is aligned by the font of the line as well (Chrome's; Firefox raises a `super` 0.8px less)
    tops = %w[baseline middle text-top text-bottom super].to_h {|align|
      [align, boxes.("display:inline-block;width:9px;height:9px;overflow:hidden;font-size:0;vertical-align:#{align}")[0]]
    }
    expect(tops).to eq('baseline' => [25, 9], 'middle' => [21.5, 9], 'text-top' => [2, 9], 'text-bottom' => [34, 9], 'super' => [14, 9])
    # …though raised by a length of its own font wherever it is: 8px
    expect(boxes.('display:inline-block;width:9px;height:9px;overflow:hidden;vertical-align:.5em')[0]).to eq([17, 9])
  end

  # (Chrome; Firefox lays the line out as it was.)
  it 'follows a box on the line that comes to declare the size it had' do
    session = page_of('<style>.f::first-line { font-size: 30px } .s { font-size: 16px }</style><div class="f" style="font:16px monospace">a <span id="t">b</span></div>')
    heights = ['', "t.classList.add('s')", "t.classList.remove('s')"].map {|step| session.evaluate_script("(() => { #{step}; return t.getBoundingClientRect().height })()") }
    expect(heights).to eq([41, 22, 41])
  end
end
