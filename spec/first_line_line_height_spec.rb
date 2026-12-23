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
end
