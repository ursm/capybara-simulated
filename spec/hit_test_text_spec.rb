# frozen_string_literal: true

require 'spec_helper'
require_relative 'support/session_teardown'

# What a point on a text, or on a shape of an `<svg>`, lands on: `elementFromPoint`, and so a click, has the element the text is
# right in, wherever that is drawn — over the blocks that come after its own, out of its own box, in an element of no box —
# while `elementsFromPoint` lists boxes alone, a text being none (CSSOM View §5: "For each box in the viewport, in paint
# order"). Each figure is both Chrome 159's and Firefox 162's, measured in the fonts of spec/fonts.
RSpec.describe 'hit testing texts and shapes' do
  # Each point's topmost element, and the list of all, `<html>` and `<body>` left out of that.
  def hits(body, *points)
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><style>* { margin: 0; padding: 0; box-sizing: border-box } body { font: 20px/20px monospace } fieldset { border: 0 }</style>
      <body>#{body}</body>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session.evaluate_script(<<~JS, points)
      arguments[0].map(([x, y]) => {
        const name = (e) => e.id || e.localName;
        const all = document.elementsFromPoint(x, y).map(name).filter((n) => n !== 'html' && n !== 'body');
        return `${name(document.elementFromPoint(x, y))}: ${all.join(' ')}`;
      })
    JS
  end

  text  = 't' * 10
  after = '<div id="after" style="margin-top:-20px;height:40px;width:300px"></div>'

  {
    'a block'             => ["<div id='t'>#{text}</div>", 't: after t', 'after: after t'],
    'a fieldset'          => ["<fieldset id='t'>#{text}</fieldset>", 't: after t', 'after: after t'],
    'a table'             => ["<div id='t' style='display:table'>#{text}</div>", 't: after t', 'after: after'],
    'columns'             => ["<div id='t' style='columns:1;height:20px'>#{text}</div>", 't: after t', 'after: after t'],
    'a button'            => ["<button id='t' style='border:0;display:block;font:inherit'>#{text}</button>", 't: after t', 'after: after'],
    'an element of no box' => ["<div id='w'><b id='t' style='display:contents'>#{text}</b></div>", 't: after w', 'after: after w'],
    'one in a span'       => ["<div id='w'><span id='v'><b id='t' style='display:contents'>#{text}</b></span></div>", 't: v after w', 'after: after w'],
    'an opacity'          => ["<div id='t' style='opacity:.9'>#{text}</div>", 't: t after', 't: t after'],
    'no pointer events'   => ["<div id='t' style='pointer-events:none'>#{text}</div>", 'after: after', 'after: after'],
    'hidden visibility'   => ["<div id='t' style='visibility:hidden'>#{text}</div>", 'after: after', 'after: after'],
    'an inert block'      => ["<div id='t' inert>#{text}</div>", 'after: after', 'after: after']
  }.each do |name, (html, on_text, beside)|
    it "takes a hit on the text of #{name} for it, over the block after it, and lists it by its box" do
      expect(hits(html + after, [5, 10], [200, 10])).to eq([on_text, beside])
    end
  end

  # (…the box a flex or grid container puts round its text, all of which is over the block after it)
  it 'takes a hit in an anonymous item for its container' do
    over = '<div id="after" style="margin-top:-40px;height:40px;width:300px"></div>'
    flex = "<div id='t' style='display:flex;width:300px;height:40px'>ttt</div>#{over}"
    grid = "<div id='t' style='display:grid;width:300px;grid-template-columns:100px 100px;height:40px'>ttt</div>#{over}"
    tops = ->(html) { hits(html, [5, 10], [5, 30], [80, 30], [150, 10]).map {|hit| hit[/\A\w+/] } }
    expect(tops.(flex)).to eq(%w[t t after after])
    expect(tops.(grid)).to eq(%w[t t t after])
  end

  it 'takes a hit on a generated text and on a value for their element' do
    generated = "<style>#t::before { display: block; height: 0; content: '#{text}' }</style><div id='t'></div><div id='z' style='height:40px'></div>"
    expect(hits(generated, [5, 10])).to eq(['t: t z'])
    expect(hits("<input id='t' style='border:0;display:block;font:inherit;height:20px' value='#{text}'>#{after}", [5, 10])).to eq(['t: t after t'])
  end

  {
    'no height'             => ["<div id='t' style='height:0'>#{text}</div><div id='z' style='height:40px'></div>", [5, 10], 't: z', [200, 10], 'z: z'],
    'no height, in a span'  => ["<div id='t' style='height:0'><span id='s'>#{text}</span></div>", [5, 10], 's: s', [200, 10], 'html: '],
    'a narrow block'        => ["<div id='t' style='width:40px;white-space:nowrap'>#{text}</div>", [5, 10], 't: t', [100, 10], 't: '],
    'a narrow button'       => ["<button id='t' style='border:0;display:block;font:inherit;width:20px;height:20px;white-space:nowrap'>#{text}</button>", [10, 10], 't: t', [60, 10], 't: '],
    'an outdent'            => ["<div id='t' style='margin-left:100px;text-indent:-60px'>#{text}</div>", [50, 10], 't: ', [5, 10], 'body: '],
    'spaces it keeps'       => ["<div id='t' style='width:30px;white-space:pre'>tt      tt</div>", [50, 10], 't: ', [140, 10], 'body: '],
    'a box that clips'      => ["<div id='t' style='height:0;overflow:hidden'>#{text}</div><div id='z' style='height:40px'></div>", [5, 10], 'z: z', [200, 10], 'z: z'],
    'a clip around it'      => ["<div id='t' style='height:10px;overflow:hidden'><p id='q' style='height:0'>#{text}</p></div><div id='z' style='height:40px'></div>", [5, 5], 'q: t', [5, 15], 'z: z'],
    'a transform'           => ["<div style='padding-left:50px'><div id='t' style='width:0;height:0;transform-origin:0 0;transform:rotate(90deg);white-space:nowrap'>tttttttt</div></div>", [40, 30], 't: ', [60, 5], 'html: '],
    'a box over it'         => ["<div id='t' style='height:0'>#{text}</div><div id='z' style='position:absolute;top:0;height:40px;width:300px'></div>", [5, 10], 'z: z', [200, 10], 'z: z'],
    'columns'               => ["<div id='t' style='columns:2;width:300px;column-gap:0;height:10px;column-fill:auto'>aaaa<br>bbbb</div><div id='z' style='height:60px'></div>", [10, 15], 't: z', [160, 15], 't: z'],
    'a rounded corner'      => ["<div id='t' style='width:120px;height:20px;border-radius:10px'>#{text}</div>", [1, 1], 't: ', [10, 10], 't: t'],
    'two children of a body' => ["cccccc<div id='z' style='margin-top:-20px;height:60px'></div>", [30, 10], 'body: z', [100, 10], 'z: z']
  }.each do |name, (html, one, hit, other, beside)|
    it "takes a hit on a text out of its box for the element it is in: #{name}" do
      expect(hits(html, one, other)).to eq([hit, beside])
    end
  end

  # (…a text is as tall as its font, whatever the height of its line)
  it 'takes a hit on a text in the content box of its font' do
    tall  = "<div id='t' style='line-height:60px;height:0'>#{text}</div><div id='z' style='height:60px'></div>"
    short = "<div id='t' style='line-height:4px;height:0'>#{text}</div><div id='z' style='height:60px'></div>"
    tops  = ->(html, ys) { hits(html, *ys.map {|y| [5, y] }).map {|hit| hit[/\A\w+/] } }
    expect(tops.(tall, [5, 18, 22, 40, 55])).to eq(%w[z t t t z])
    expect(tops.(short, [1, 6, 12, 16])).to eq(%w[t t t z])
  end

  it 'has a text over the inline boxes before it and under those after it' do
    expect(hits("<div id='w'><span id='s' style='margin-right:-60px'>ssssssss</span>cccccccccccc</div>", [60, 10], [5, 10])).to eq(['w: s w', 's: s w'])
    expect(hits("<div id='w'><i id='s' style='display:inline-block;margin-right:-60px'><i id='i'>ssssssss</i></i>cccccccccccc</div>", [60, 10], [5, 10])).to eq(['w: i s w', 'i: i s w'])
    expect(hits("<div id='w'>cccccccccccc<span id='s' style='margin-left:-60px'>ssssssss</span></div>", [100, 10], [5, 10])).to eq(['s: s w', 'w: w'])
    expect(hits("<div id='w'><span id='s' style='margin-right:-60px'>ssssssss</span><b id='k' style='display:contents'>cccccccccccc</b></div>", [60, 10], [150, 10])).to eq(['k: s w', 'k: w'])
  end

  it 'has a text of no box take a hit by its own element, whatever the box around it does' do
    expect(hits("<div id='w' style='pointer-events:none'><b id='k' style='display:contents;pointer-events:auto'>ccccc</b></div>", [5, 10])).to eq(['k: '])
    expect(hits("<div id='w' style='visibility:hidden'><b id='k' style='display:contents;visibility:visible'>ccccc</b></div>", [5, 10])).to eq(['k: '])
    expect(hits("<div id='w'><b id='k' style='display:contents;pointer-events:none'>ccccc</b></div>", [5, 10])).to eq(['w: w'])
    slot = "<div id='h'>ccccc<i id='i'>iii</i></div><script>h.attachShadow({mode: 'open'}).innerHTML = '<p id=p style=margin:0><slot id=sl></slot></p>'</script>"
    expect(hits(slot, [5, 10], [80, 10])).to eq(['h: h', 'i: i h'])
    bare = "<div id='h'>ccccc</div><script>const root = h.attachShadow({mode: 'open'}); root.innerHTML = '<slot></slot>'; h.title = root.elementFromPoint(5, 10)?.id</script>"
    expect(hits(bare + '<script>h.id = h.title</script>', [5, 10])).to eq(['h: h'])
  end

  it 'clicks the link a text is out of the box of' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><style>* { margin: 0 }</style><div id='w' style='width:60px;height:40px'><a id='a' href='#' style='display:block;height:0;font:20px/40px monospace'>#{text}</a><div style='height:40px'></div></div>"]] })
    session.visit '/'
    session.execute_script("window.got = []; addEventListener('click', (e) => got.push(e.target.id))")
    session.find('#w').click
    expect(session.evaluate_script('got')).to eq(['a'])
  end

  it 'lists an element again where a box of another is between two of its own' do
    shadow = "<div id='h'><i id='i' style='display:block;height:20px'></i></div><script>h.attachShadow({mode: 'open'}).innerHTML = '<div style=height:20px></div><slot style=display:block;margin-top:-20px></slot><div style=margin-top:-20px;height:20px></div>'</script>"
    expect(hits(shadow, [5, 10])).to eq(['h: h i h'])
    pseudo = "<style>#t::before { content: ''; display: block; height: 20px }</style><div id='t'></div>"
    expect(hits(pseudo, [5, 10])).to eq(['t: t'])
  end

  # …a table's rows, its row groups and its columns take none: the cells do, and between them the table.
  it 'hits no row of a table' do
    table = <<~HTML
      <table id="tb" cellspacing="10" cellpadding="0"><tbody id="bd"><tr id="r" style="height:20px;background:red">
        <td id="t" style="width:50px"></td><td id="u" style="width:50px;%s"></td></tr></tbody></table>
    HTML
    expect(hits(format(table, ''), [20, 15], [65, 15], [80, 15])).to eq(['t: t tb', 'tb: tb', 'u: u tb'])
    expect(hits(format(table, 'visibility:hidden'), [80, 15])).to eq(['tb: tb'])
  end

  # …but the anonymous cell round what is no cell in a row is hit for the row, one round what is no row in a group for the
  # group. (Chrome and Firefox; which Firefox lists too.)
  it 'hits a row, or a row group, for an anonymous cell right in it' do
    table = lambda {|part, inner|
      "<div id='t' style='display:table;width:100px;border-spacing:10px'><div id='p' style='display:#{part}'>#{inner}</div></div>"
    }
    block = "<div id='b' style='width:20px;height:20px'></div>"
    cells = "<div id='c' style='display:table-cell;width:20px;height:40px'></div><div id='d' style='display:table-cell'></div>"

    expect(hits(table.('table-row', block), [21, 15], [70, 15], [5, 15])).to eq(['b: b t', 'p: t', 't: t'])
    expect(hits(table.('table-row-group', block), [21, 15], [70, 15], [5, 15])).to eq(['b: b t', 'p: t', 't: t'])
    expect(hits(table.('table-row', 'x'), [70, 15])).to eq(['p: t'])
    expect(hits(table.('table-row-group', cells), [5, 15], [15, 15])).to eq(['t: t', 'c: c t'])
    expect(hits(table.('table-row;pointer-events:none', block), [70, 15])).to eq(['t: t'])
  end

  describe 'of an <svg>' do
    def svg(style, content = '<rect id="r" width="200" height="20"/>')
      "<div id='b' style='height:30px'></div><svg id='s' width='50' height='20' style='display:block;#{style}'>#{content}</svg><div id='z' style='height:60px'></div>"
    end

    {
      'its overflow visible'     => ['overflow:visible', 'r: r s', 'r: r', 'z: z'],
      'its overflow hidden'      => ['', 'r: r s', 'body: ', 'z: z'],
      'its overflow visible, and padding' => ['overflow:visible;padding:10px;box-sizing:content-box', 's: s', 'r: r', 's: s'],
      'its overflow and pointer events' => ['overflow:visible;pointer-events:none', 'body: ', 'body: ', 'z: z'],
      'a clip path'              => ['overflow:visible;clip-path:inset(0)', 'r: r s', 'body: ', 'z: z']
    }.each do |name, (style, inside, beside, under)|
      it "hits a shape where it is drawn, in its box or out of it: #{name}" do
        expect(hits(svg(style), [5, 40], [100, 40], [5, 60])).to eq([inside, beside, under])
      end
    end

    it 'has a shape over the block after the <svg>, whose box is under that' do
      down = '<rect id="r" width="200" height="20" y="25"/>'
      expect(hits(svg('overflow:visible', down), [5, 40], [100, 60])).to eq(['s: s', 'r: r z'])
      expect(hits(svg('overflow:visible', '<rect id="r" width="50" height="20"/>') + "<div id='after' style='margin-top:-80px;height:40px'></div>", [5, 40])).to eq(['r: r after s'])
      expect(hits("<div style='overflow:hidden;width:80px'>#{svg('overflow:visible')}</div>", [70, 40], [100, 40])).to eq(['r: r div', 'body: '])
    end

    it 'has a shape take the hit an <svg> does not' do
      expect(hits(svg('pointer-events:none', '<rect id="r" width="50" height="20" style="pointer-events:auto"/>'), [5, 40])).to eq(['r: r'])
      expect(hits(svg('visibility:hidden', '<rect id="r" width="50" height="20" style="visibility:visible"/>'), [5, 40])).to eq(['r: r'])
      expect(hits("<div id='z' style='height:40px'></div><svg style='position:absolute;top:0;left:100px;width:0;height:0;overflow:visible'><circle id='c' r='30'/></svg>", [110, 10])).to eq(['c: c z'])
    end
  end
end
