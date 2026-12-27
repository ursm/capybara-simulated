# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSS Flexbox §4.1: an absolutely-positioned child of a flex container takes no part in the flex
# layout, but its STATIC POSITION — where it lands when its insets are `auto` — is where it would
# sit if it were the SOLE flex item of the line: the container's `justify-content` along the main
# axis, its own `align-self` (else the container's `align-items`) across it. A dropdown anchored
# inside a centred toolbar opens under the centre, not at the toolbar's left edge.
#
# Every figure here is a Chrome 151 measurement of the same markup, read the way WPT's own layout
# oracle reads it — `offsetLeft` / `offsetTop`, which are measured from the offsetParent's PADDING
# edge (a container with a 1px border reports 2, not 3, for a box at its content origin).
RSpec.describe 'the static position of an abspos flex child' do
  # The WPT shape: a 16x10 content box wearing `padding: 1px 2px; border: 1px`, holding one 8x6
  # absolutely positioned child — so the free space is 8 across and 4 down.
  def offsets(container, child = '')
    body = <<~HTML
      <div id="c" style="display:flex;position:relative;padding:1px 2px;border:1px solid;
                         height:10px;width:16px;#{container}">
        <div id="a" style="position:absolute;height:6px;width:8px;#{child}"></div>
      </div>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{body}</body>)]] })
    s.visit '/'
    s.evaluate_script("(e => [e.offsetLeft, e.offsetTop])(document.getElementById('a'))")
  end

  it 'places it by justify-content along the main axis' do
    expect(offsets('')).to                              eq([2, 1])   # the content origin
    expect(offsets('justify-content:center')).to        eq([6, 1])
    expect(offsets('justify-content:flex-end')).to      eq([10, 1])
    expect(offsets('justify-content:end')).to           eq([10, 1])
    expect(offsets('justify-content:right')).to         eq([10, 1])
    # A distribution keyword with ONE item is its fallback alignment: `space-between` packs at the
    # start, `space-around` and `space-evenly` centre.
    expect(offsets('justify-content:space-between')).to eq([2, 1])
    expect(offsets('justify-content:space-around')).to  eq([6, 1])
    expect(offsets('justify-content:space-evenly')).to  eq([6, 1])
    # …and `normal` / `stretch` are the start edge.
    expect(offsets('justify-content:normal')).to        eq([2, 1])
    expect(offsets('justify-content:stretch')).to       eq([2, 1])
  end

  it 'places it by align-self across the cross axis' do
    expect(offsets('align-items:center')).to        eq([2, 3])
    expect(offsets('align-items:flex-end')).to      eq([2, 5])
    expect(offsets('', 'align-self:center')).to     eq([2, 3])
    expect(offsets('align-items:center', 'align-self:flex-start')).to eq([2, 1])
    # `baseline` is the start edge for a single-line box; `last baseline` is the far one.
    expect(offsets('', 'align-self:baseline')).to      eq([2, 1])
    expect(offsets('', 'align-self:last baseline')).to eq([2, 5])
  end

  it 'lets it hang off the edges when the container is smaller than it' do
    # A 4x2 content box holding the same 8x6 child: the free space is negative, and Chrome places
    # it anyway — `center` at 0, `end` at -2. A DISTRIBUTION keyword still falls back to its
    # alignment here, which an in-flow line does not do (that packs at the start).
    small = 'height:2px;width:4px;'
    expect(offsets("#{small}justify-content:center")).to        eq([0, 1])
    expect(offsets("#{small}justify-content:end")).to           eq([-2, 1])
    expect(offsets("#{small}justify-content:space-around")).to  eq([0, 1])
    expect(offsets("#{small}justify-content:space-evenly")).to  eq([0, 1])
    expect(offsets("#{small}justify-content:space-between")).to eq([2, 1])
    # …and the cross axis hangs off too when it is asked to centre.
    expect(offsets("#{small}align-items:center")).to            eq([2, -1])
  end

  it 'reads the main axis of a COLUMN down the page' do
    col = 'flex-flow:column;'
    expect(offsets("#{col}justify-content:center")).to   eq([2, 3])
    expect(offsets("#{col}justify-content:flex-end")).to eq([2, 5])
    expect(offsets("#{col}align-items:center")).to       eq([6, 1])
    # `left` / `right` name the INLINE axis, which a column's main axis is not — so there they are
    # the start edge, not the end one.
    expect(offsets("#{col}justify-content:right")).to    eq([2, 1])
    expect(offsets("#{col}justify-content:left")).to     eq([2, 1])
  end

  it 'runs the other way for a reversed container' do
    expect(offsets('flex-flow:row-reverse')).to                        eq([10, 1])
    expect(offsets('flex-flow:row-reverse;justify-content:flex-end')).to eq([2, 1])
    # …but `right` is PHYSICAL: it stays the physical right edge whichever way the line runs.
    expect(offsets('flex-flow:row-reverse;justify-content:right')).to  eq([10, 1])
  end
end

# CSS 2.1 §10.3.7 / §10.6.4: the static position is the one the box would have had in flow, by the `display` it had
# before its position made a block of it. A BLOCK-level one ends the line before it, so it is at the content's start edge
# under whatever the flow has put on that line — an inline box's edge counts — and an INLINE-level one is at the pen. Its
# margins are its own, on either. The figures are Chrome 159's and Firefox 162's, which agree but where a comment says.
RSpec.describe 'the static position of an abspos box in inline content' do
  # `#m`'s left and top within a 300px block of 16px/22px monospace, a character 9.6 wide.
  def static_position(body)
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [%(<!doctype html><body style="margin:0"><div style="position:relative;width:300px;font:16px/22px monospace">#{body}</div>)]] })
    s.visit '/'
    s.evaluate_script("(r => [r.x, r.y])(document.getElementById('m').getBoundingClientRect())").map { _1.round(1) }
  end

  block  = '<div id="m" style="position:absolute">X</div>'
  inline = '<span id="m" style="position:absolute">X</span>'

  {
    'block-level: under the line it is written on' => {
      "lead#{block}tail"                                                                                => [0, 22],
      "lead #{block}tail"                                                                               => [0, 22],
      "lead<span>#{block}tail</span>"                                                                   => [0, 22],
      %(lead<span style="font-size:30px">big#{block}</span>)                                            => [0, 27],
      %(<div style="width:60px">aaaa bbbb #{block}cccc</div>)                                           => [0, 44],
      %(<div style="line-height:40px">lead#{block}</div>)                                               => [0, 40],
      %(<b style="display:inline-block;width:20px;height:30px"></b>#{block})                            => [0, 35],
      %(lead<span style="display:contents">#{block}</span>)                                             => [0, 22],
      %(<div style="text-align:center">lead#{block}tail</div>)                                          => [0, 22],
      %(<div style="text-indent:30px">lead#{block}tail</div>)                                           => [0, 22],
      %(<b style="float:left;width:40px;height:50px"></b>lead#{block})                                  => [0, 22],
      %(<b style="float:left;width:290px;height:50px"></b>tail#{block})                                 => [0, 72],
      %(<div dir="rtl">lead#{block}</div>)                                                              => [290.4, 22],
      %(<div style="white-space:pre">  #{block}</div>)                                                  => [0, 22],
      # (…moved by a relative inline around it, §9.4.2: Chrome; Firefox leaves it at 0, 22)
      %(<span style="position:relative;left:3px;top:5px">a#{block}tail</span>)                          => [3, 27]
    },
    'block-level: under an inline box\'s start edge, placed or not' => {
      %(<span style="padding-left:9px">#{block}</span>)                                                 => [0, 22],
      %(<span style="margin-left:9px">#{block}tail</span>)                                              => [0, 22],
      %(<span style="border-left:9px solid">#{block}tail</span>)                                        => [0, 22],
      %(<span style="padding-left:9px"><span>#{block}</span></span>)                                    => [0, 22],
      %(<span style="padding-left:9px"><span style="margin-left:-9px">#{block}</span></span>)           => [0, 22],
      %(<div>b</div><span style="padding-left:9px">#{block}tail</span>)                                 => [0, 44],
      %(<div style="width:40px">aaaa <span style="padding-left:9px">#{block}cccc</span></div>)          => [0, 44]
    },
    'block-level: at the content edge where nothing is on the line' => {
      "#{block}tail"                                                                                    => [0, 0],
      "<span>#{block}tail</span>"                                                                       => [0, 0],
      "lead<br>#{block}tail"                                                                            => [0, 22],
      # (…an inline box's END edge is after it: Chrome; Firefox counts it, 0, 22)
      %(<span style="padding-right:9px">#{block}</span>)                                                => [0, 0],
      %(<div style="text-align:center">#{block}tail</div>)                                              => [0, 0],
      %(<div style="text-indent:30px">#{block}</div>)                                                   => [0, 0],
      %(<b style="float:left;width:40px;height:50px"></b>#{block})                                      => [0, 0],
      %(<b style="float:left;width:40px;height:50px"></b><div>b</div>#{block})                          => [0, 22]
    },
    'by the display it declares' => {
      %(lead<span id="m" style="position:absolute;display:block">X</span>)                              => [0, 22],
      %(lead<span id="m" style="position:absolute;display:flex">X</span>)                               => [0, 22],
      %(lead<span id="m" style="position:absolute;display:table-cell">X</span>)                         => [0, 22],
      %(lead<div id="m" style="position:absolute;display:inline-block">X</div>)                         => [38.4, 0],
      %(lead<div id="m" style="position:absolute;display:inline;float:left">X</div>)                    => [38.4, 0],
      'lead<img id="m" style="position:absolute" width="10" height="10">'                               => [38.4, 0]
    },
    'inline-level: at the pen' => {
      "lead#{inline}tail"                                                                               => [38.4, 0],
      %(<span style="padding-left:9px"><span>#{inline}tail</span></span>)                               => [9, 0],
      # (…and down with the relative inline too: Chrome; Firefox leaves it at 12, 0)
      %(<span style="position:relative;left:3px;top:5px;padding-left:9px">#{inline}tail</span>)         => [12, 5],
      %(<div dir="rtl">lead#{inline}</div>)                                                             => [252, 0],
      %(<div dir="rtl" style="text-align:left">lead#{inline}</div>)                                     => [-9.6, 0],
      %(<div dir="rtl" style="text-align:center">#{inline}tail</div>)                                   => [159.6, 0]
    },
    'inline-level: where the alignment puts an empty line' => {
      %(<div style="text-align:center">#{inline}</div>)                                                 => [150, 0],
      %(<div style="text-align:center"><span>#{inline}</span></div>)                                    => [150, 0],
      %(<div style="text-align:center">#{inline}<br>text</div>)                                         => [150, 0],
      %(<div style="text-align:center"><div>b</div>#{inline}</div>)                                     => [150, 22],
      %(<div style="text-align:right">#{inline}</div>)                                                  => [300, 0],
      %(<div dir="rtl" style="text-align:center">#{inline}</div>)                                       => [140.4, 0],
      # (…past the indent: Firefox; Chrome centres it in the whole block past it, 180)
      %(<div style="text-align:center;text-indent:30px">#{inline.sub('absolute', 'absolute;text-indent:0')}</div>) => [165, 0]
    },
    'with its own margins' => {
      %(<div id="m" style="position:absolute;margin:7px 0 0 3px">X</div>tail)                           => [3, 7],
      %(lead<div id="m" style="position:absolute;margin:7px 0 0 3px">X</div>)                           => [3, 29],
      %(<p style="margin:16px 0">b</p><div id="m" style="position:absolute;margin:7px 0 0 3px">X</div>) => [3, 61],
      %(lead<div id="m" style="position:absolute;margin:10% 0 0 10%">X</div>)                           => [30, 52],
      %(lead<div id="m" style="position:absolute;margin:auto">X</div>)                                  => [0, 22],
      %(<div dir="rtl"><div id="m" style="position:absolute;margin:7px 4px 0 3px">X</div></div>)        => [286.4, 7],
      %(<div style="display:grid"><div id="m" style="position:absolute;margin:7px 0 0 3px">X</div></div>) => [3, 7]
    }
  }.each do |name, shapes|
    it "places it #{name}" do
      aggregate_failures do
        shapes.each {|body, at| expect(static_position(body)).to eq(at), "#{body}: #{static_position(body)}, Chrome #{at}" }
      end
    end
  end
end

# CSS Positioned Layout 3 §3.5.3: between blocks, the static position is a rectangle as wide as the container's lines and of
# no height, which the box's own alignment places it in. The figures are Chrome 159's: Firefox 162 aligns nothing there, so
# where the box starts at the start is both's.
RSpec.describe 'the self-alignment of an abspos box at its static position in a block container' do
  # The box 30x16, 20px down a container 150px wide, 10px into its 200px containing block: its left, top, width and height.
  def box(style, container: '', before: '<div style="height:20px"></div>', content: '', after: '<div style="height:20px"></div>', size: 'width:30px;height:16px', tag: 'div')
    body = %(<div style="position:relative;width:200px;height:120px;font:10px/10px monospace"><div style="margin-left:10px;width:150px;#{container}">#{before}<#{tag} id="m" style="position:absolute;#{size};#{style}">#{content}</#{tag}>#{after}</div></div>)
    s    = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [%(<!doctype html><meta charset="utf-8"><body style="margin:0">#{body}</body>)]] })
    s.visit '/'
    s.evaluate_script('(r => [r.x, r.y, r.width, r.height])(m.getBoundingClientRect())')
  end
  def at(style, **) = box(style, **).first(2)

  it 'goes along the lines by justify-self' do
    expect(at('justify-self:center')).to eq([70, 20])
    expect(at('justify-self:end')).to    eq([130, 20])
    expect(at('justify-self:right')).to  eq([130, 20])
    %w[start left normal stretch baseline].each {|value| expect(at("justify-self:#{value}")).to eq([10, 20]), value }

    expect(at('justify-self:end;margin:1px 2px 3px 4px')).to                    eq([128, 21])
    expect(at('justify-self:self-end;direction:rtl')).to                        eq([10, 20])
    expect(at('justify-self:end', container: 'direction:rtl')).to               eq([10, 20])
    expect(at('justify-self:center', container: 'columns:2;column-gap:10px')).to eq([30, 20])
  end

  it 'goes across them by align-self, about its own place in the flow' do
    expect(at('align-self:center')).to eq([10, 12])
    expect(at('align-self:end')).to    eq([10, 4])
    expect(at('align-self:start')).to  eq([10, 20])

    expect(at('align-self:end;margin:1px 2px 3px 4px')).to eq([14, 1])
    expect(at('place-self:end', before: '<div style="width:20px"></div>', container: 'writing-mode:vertical-rl;height:100px')).to eq([140, 84])
  end

  # (…`align-items` in neither browser)
  it 'follows the justify-items of its container between blocks, and not in a line' do
    expect(at('', container: 'justify-items:center;align-items:end')).to eq([70, 20])
    expect(at('', container: 'justify-items:legacy right')).to           eq([130, 20])
    expect(at('', container: 'justify-items:center', before: 'text')).to eq([10, 10])
  end

  # (…an inline-level one's rectangle is as tall as its line and of no width, where the line has come to: Firefox has it at
  # [64, 0] whatever it says.)
  it 'aligns an inline-level box in the height of its line, about its place along it' do
    word = ->(style) { at(style, before: 'some text ', tag: 'span') }

    expect(word.('align-self:center')).to   eq([64, -3])
    expect(word.('align-self:end')).to      eq([64, -6])
    expect(word.('justify-self:center')).to eq([49, 0])
    expect(word.('justify-self:end')).to    eq([34, 0])
    expect(word.('')).to                    eq([64, 0])
  end

  # (…Chrome's, and Firefox's where it is at 112.)
  it 'aligns an inline-level box among text that runs against its block, by a self-end of its own direction' do
    word = ->(style, after = '') { at(style, before: 'abc ', after:, tag: 'span', container: 'direction:rtl') }

    expect(word.('justify-self:end')).to                     eq([142, 0])
    expect(word.('justify-self:end', 'def')).to              eq([112, 0])
    expect(word.('justify-self:center', 'def')).to           eq([127, 0])
    expect(word.('justify-self:self-end')).to                eq([112, 0])
    expect(word.('justify-self:self-start;direction:ltr')).to eq([112, 0])
  end

  # (…Chrome's and Firefox's.)
  it 'goes by the direction of the block, whatever the one its text gives the line is' do
    expect(at('justify-self:end', before: 'abc ', after: 'def', tag: 'span', container: 'direction:rtl;unicode-bidi:plaintext')).to eq([4, 0])
  end

  it 'aligns no inline-level box before anything has opened a line' do
    ['', '<div style="height:20px"></div>'].each do |before|
      expect(at('place-self:center', before:, tag: 'span')).to eq([10, before.empty? ? 0 : 20]), before
    end
  end

  # (…Chrome's, whose columns have all but the last of them between blocks; at 0 in Firefox too, but for that one.)
  it 'aligns of the boxes before the first line of a multi-column container the last alone' do
    two = '<i style="position:absolute;width:4px;height:4px;align-self:center"></i>' * 2
    ys  = lambda {|style, content|
      session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [%(<!doctype html><meta charset="utf-8"><body style="margin:0;font:10px/25px monospace"><div style="width:100px;#{style}">#{content}</div>)]] })
      session.visit '/'
      session.evaluate_script("[...document.querySelectorAll('i')].map((i) => i.getBoundingClientRect().y)")
    }

    expect(ys.('columns:2', "#{two}ab")).to            eq([0, 10.5])
    expect(ys.('columns:2', "<div>#{two}ab</div>")).to eq([10.5, 10.5])
    expect(ys.('columns:2', "ab#{two}")).to            eq([10.5, 10.5])
    expect(ys.('', "#{two}ab")).to                     eq([10.5, 10.5])
  end

  # (…and a block-level one's is where a line after that would start, as tall as the one it ends — or as the one that opens
  # there: Firefox has it at [10, 10], and at [10, 0] before the text.)
  it 'aligns a block-level box after text under its line, about the start of that' do
    small = ->(style) { at(style, before: 'some text ', size: 'width:30px;height:6px') }

    expect(small.('align-self:center')).to              eq([10, 12])
    expect(small.('align-self:end')).to                 eq([10, 14])
    expect(small.('justify-self:center')).to            eq([-5, 10])
    expect(small.('justify-self:end')).to               eq([-20, 10])
    expect(at('place-self:end', before: 'some text ')).to eq([-20, 4])
  end

  it 'aligns a block-level box before text in the line that opens there' do
    line = ->(style) { box(style, before: '', size: 'width:30px;height:6px', after: 'some text').first(2) }

    expect(line.('align-self:end')).to    eq([10, 4])
    expect(line.('place-self:center')).to eq([-5, 2])
  end

  it 'has the room between where it is aligned and the edge of its containing block' do
    expect(box('justify-self:end', size: 'width:stretch;height:9px')).to    eq([0, 20, 160, 9])
    expect(box('justify-self:center', size: 'width:stretch;height:9px')).to eq([0, 20, 170, 9])
  end

  it 'overflows its containing block as its alignment has it, but where that is safe' do
    wide = 'width:300px;height:16px'

    expect(at('justify-self:center', size: wide)).to   eq([-65, 20])
    expect(at('justify-self:end', size: wide)).to      eq([-140, 20])
    expect(at('justify-self:safe end', size: wide)).to eq([0, 20])

    # (…`safe` from the side the lines of the containing block start at)
    expect(at('justify-self:safe end', container: 'direction:rtl', size: wide)).to                                   eq([10, 20])
    expect(at('justify-self:safe end', container: 'position:relative;margin:0;width:200px;direction:rtl', size: wide)).to eq([-100, 20])
  end

  # (…its insets are what place it in the other axis)
  it 'aligns it only in an axis neither of whose insets is given' do
    expect(at('justify-self:end;align-self:end;top:5px')).to  eq([130, 5])
    expect(at('justify-self:end;align-self:end;left:5px')).to eq([5, 4])
  end

  # §4.4 of CSS Box Alignment 3: Chrome puts it at 10, Firefox where the text does.
  it 'takes right for the side of the page it is' do
    expect(at('justify-self:right', container: 'direction:rtl')).to eq([130, 20])
  end
end
