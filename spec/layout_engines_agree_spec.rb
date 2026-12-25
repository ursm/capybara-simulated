# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

# Shapes Chrome and Firefox lay out alike, each held to its golden, which has a note of either browser's figure wherever
# that is another one (`script/golden_vs_browsers.rb`): what is left of those is where the two part.
RSpec.describe 'layout as Chrome and Firefox have it' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layouts(*bodies) = bodies.each {|body| expect_layout_golden(body) }

  # A block of 16px monospace, whose characters are 9.6px wide.
  def lines(css, content) = %(<div style="font:16px monospace;#{css}">#{content}</div>)

  describe 'tables' do
    def row(*cells, table: 'border-spacing:0')
      %(<table style="#{table}"><tr>#{cells.map {|css, content| %(<td style="#{css}">#{content}</td>) }.join}</tr></table>)
    end

    def block(height) = %(<div style="width:5px;height:#{height}px"></div>)

    # CSS 2.1 §17.5.3: "If a cell has no such line box or table-row, the baseline is the bottom of content edge of the cell
    # box" — of its content, its declared height aside.
    it 'aligns a cell without a line by where its content ends' do
      text = ['vertical-align:baseline;font-size:30px', 'Y']
      expect_layouts(
        row(['vertical-align:baseline', block(5)], text),
        row(['vertical-align:baseline', block(50)], text),
        row(['vertical-align:baseline;height:50px;padding:7px', block(5)], text),
        row(['vertical-align:baseline', block(50)], ['vertical-align:baseline', block(20)], ['', 'm']),
        row(['vertical-align:baseline', '<b style="float:left;width:5px;height:50px"></b>'], text),
        row(['vertical-align:baseline', '<div style="display:table"><div style="display:table-caption;height:16px">cap</div></div>'], text),
        # …none for one with nothing in it
        row(['vertical-align:baseline;padding:20px', ''], ['vertical-align:baseline;font-size:15px', 'Y']),
        row(['vertical-align:baseline;padding:20px', '<span></span>'], ['vertical-align:baseline;font-size:15px', 'Y']),
        # …and the table's own of its row's
        %(<div style="display:flex;align-items:baseline;font-size:30px">Y#{row(['vertical-align:baseline', block(5)], ['vertical-align:middle', block(50)], table: 'font-size:16px;border-spacing:0')}</div>)
      )
    end

    it 'sizes a column by a vertical cell\'s width, and aligns its content across it' do
      vertical = 'padding:0;font:16px monospace;writing-mode:vertical-lr;'
      expect_layouts(
        row([vertical + 'width:200px;max-width:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:20px;min-width:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'max-width:20px', 'aa bb'], ['', 'x']),
        row([vertical + 'height:200px;max-height:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px;vertical-align:bottom', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px;vertical-align:baseline', 'aa bb'], ['', 'x']),
        row([vertical + 'width:50%;height:70px', 'aa bb'], ['', 'x']),
        row(['padding:0;writing-mode:vertical-rl;width:60px;height:70px', 'aa bb'], ['', 'x'])
      )
    end

    it 'gives a vertical cell the width of its column and the height of its row' do
      vertical = 'padding:0;font:16px monospace;writing-mode:vertical-rl;'
      table = ->(css, *rows) { %(<table style="border-spacing:0;#{css}">#{rows.map {|cells| "<tr>#{cells}</tr>" }.join}</table>) }
      cell = ->(css, content) { %(<td style="#{vertical}#{css}">#{content}</td>) }
      expect_layouts(
        # …whatever its `max-width`
        table['width:200px', cell['max-width:60px', 'aa']],
        table['', cell['max-width:60px', 'aa'], '<td style="padding:0;width:120px">x</td>'],
        table['', cell['max-width:20px', '<div style="width:40px">n</div>']],
        table['table-layout:fixed;width:200px', cell['max-width:60px', 'aa'] + '<td>x</td>'],
        table['table-layout:fixed;width:200px', cell['height:120px', 'n'] + '<td>x</td>'],
        table['table-layout:fixed;width:200px', cell['height:20px;width:30px', 'n'] + '<td>x</td>'],
        # …which its content fills
        table['font:16px monospace', cell['', '<div>a</div>'] + '<td>x<br>y</td>'],
        table['font:16px monospace', cell['height:24px', '<div style="height:100%">a</div>'] + '<td>x<br>y</td>']
      )
    end

    it 'has no margin of a percentage for a row, a group, a column or a cell' do
      expect_layouts(
        '<table><tr style="margin:5%"><td>a</td></tr></table>',
        '<table><tr style="margin:calc(5% + 1px)"><td>a</td></tr></table>',
        '<table><col style="margin:5%"><tr><td>a</td></tr></table>',
        '<table><tr><td style="padding:5px;margin:5%">a</td></tr></table>',
        '<table><tr style="margin:5px"><td>a</td></tr></table>',
        '<div style="display:table-row-group;padding:5%;margin:5%"></div>'
      )
    end
  end

  describe 'flex containers' do
    def column(css, *items) = %(<div style="display:flex;flex-flow:column;#{css}">#{items.join}</div>)

    # CSS Flexbox 1 §9.7: the scaled shrink factor is of the INNER flex base size.
    it 'shrinks a border-box item by its content size' do
      expect_layouts(
        '<div style="display:flex;width:100px"><div style="box-sizing:border-box;padding:0 10px;flex:0 1 80px"></div><div style="flex:0 1 80px"></div></div>',
        column('height:100px', '<div style="box-sizing:border-box;padding:10px 0;min-height:0;flex:0 1 80px"></div>', '<div style="flex:0 1 80px"></div>')
      )
    end

    it 'takes a percentage flex-basis of a vertical item of the room it has' do
      expect_layouts(
        column('width:200px;font:16px monospace', '<div style="flex:1;writing-mode:vertical-rl">aa bb cc</div>', '<div style="height:20px">x</div>'),
        column('width:200px;font:16px monospace', '<div style="flex:1 1 50%;writing-mode:vertical-rl;min-height:0">aa bb cc</div>')
      )
    end

    it 'holds an item of a ratio to the height its width makes' do
      expect_layouts(
        column('flex-wrap:wrap;width:300px;height:100px', '<div style="aspect-ratio:1;height:stretch;flex-basis:60px"></div>'),
        column('flex-wrap:wrap;width:300px;height:80px', '<div style="aspect-ratio:2;height:100px;flex-basis:60px"></div>'),
        # (…Chrome's: Firefox caps that minimum by a height that is a length)
        column('width:300px;height:80px', '<div style="aspect-ratio:1;height:stretch;min-height:min-content"></div>')
      )
    end

    # CSS Sizing 4 §4.3, the automatic minimum of a ratio's height.
    it 'makes a wrapping column of a ratio no shorter than its tallest item' do
      item = ->(css) { %(<div style="width:20px;#{css}"></div>) }
      expect_layouts(
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['height:60px'], item['height:60px']),
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['height:60px;flex-shrink:0'], item['height:40px']),
        column('flex-wrap:wrap;aspect-ratio:1;width:20px;min-height:0', item['height:60px'], item['height:60px']),
        # …though its lines break at the height of the ratio
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['flex:0 0 60px'], '<div style="width:5px"></div>', '<div style="height:20px;width:7px"></div>')
      )
    end
  end
end
