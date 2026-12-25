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
