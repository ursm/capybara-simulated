# frozen_string_literal: true
# Native layout — boxes placed by an anchor (CSS Anchor Positioning 1; anchors.rs), held to recorded goldens: the area a
# `position-area` selects and the alignment it gives by default, `anchor()` in insets, `anchor-size()` in sizes and margins,
# `anchor-center`, which anchor a name is of, and the position options. What moves — scrolling, options kept, visibility —
# is in anchor_positioning_spec.rb.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

RSpec.describe 'native layout anchor positioning' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:10px/1 monospace">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  # A containing block of 300 x 200 at (20, 10), an anchor `--a` of 60 x 30 at (100, 70) in it, and a box of 40 x 20 placed by
  # that for each of `styles`.
  def anchored(*styles, block: '', anchor: '')
    boxes = styles.map {|style| %(<div style="position:absolute;position-anchor:--a;width:40px;height:20px;#{style}"></div>) }
    <<~HTML
      <div style="position:relative;margin:10px 20px;width:300px;height:200px;#{block}">
        <div style="position:absolute;left:100px;top:70px;width:60px;height:30px;anchor-name:--a;#{anchor}"></div>
        #{boxes.join("\n  ")}
      </div>
    HTML
  end

  def expect_anchored(*styles, **options)
    expect_layout_golden anchored(*styles, **options)
  end

  describe 'position-area' do
    it 'aligns a box towards its anchor in the tracks beside it, and centres it on it in the others' do
      expect_anchored(*%w[top bottom left right center].map {|area| "position-area:#{area}" })
    end

    it 'takes a pair of tracks, a span of them, and all' do
      expect_anchored(*['top left', 'bottom right', 'top span-right', 'span-left bottom', 'left span-bottom', 'span-all bottom', 'span-all'].map {|area| "position-area:#{area}" })
    end

    it 'goes by the flow of the containing block, or by the box\'s own' do
      areas = ['start', 'block-end', 'inline-end', 'x-start', 'span-y-end x-end', 'self-inline-end', 'self-start self-end']
      ['direction:rtl', 'writing-mode:vertical-rl'].each do |flow|
        expect_anchored(*areas.map {|area| "position-area:#{area}" }, block: flow)
        expect_anchored(*areas.map {|area| "position-area:#{area};#{flow}" })
      end
    end

    it 'is what the insets, the margins and the percentages of the box are of' do
      expect_anchored(
        'position-area:bottom right;left:10px;top:5px',
        'position-area:bottom right;width:50%;height:50%',
        'position-area:bottom right;inset:10%;width:auto;height:auto',
        'position-area:top left;margin:auto 10px 6px auto',
        'position-area:left;right:-7px',
        'position-area:bottom;width:stretch;height:stretch'
      )
    end

    it 'takes an alignment the box says for itself' do
      expect_anchored(
        'position-area:bottom right;align-self:end;justify-self:end',
        'position-area:bottom;justify-self:start',
        'position-area:right;align-self:center',
        'position-area:bottom right;justify-self:stretch;width:auto'
      )
    end

    it 'keeps a box too large for its tracks in the containing block, and its start in it where it is larger than that' do
      expect_anchored(
        'position-area:left;width:130px',
        'position-area:bottom;height:110px',
        'position-area:top left;width:320px;height:90px',
        'position-area:center;width:200px;height:60px',
        'position-area:bottom;height:110px;align-self:unsafe start',
        'position-area:bottom;height:110px;align-self:stretch'
      )
    end

    it 'shrinks a box to fit what it selects' do
      text = '<div style="position:absolute;position-anchor:--a;position-area:%s">words to break here</div>'
      expect_layout_golden anchored.sub('</div>', "</div>#{%w[right top].map {|area| format(text, area) }.join}")
    end

    it 'reaches past the containing block to an anchor outside it' do
      expect_anchored('position-area:left', 'position-area:right', 'position-area:top left', anchor: 'left:-30px;top:190px')
      expect_anchored('position-area:right', 'position-area:span-all top', anchor: 'left:290px')
    end
  end

  describe 'anchor()' do
    it 'is each side of its anchor, or as far between' do
      expect_anchored(
        'left:anchor(left);top:anchor(bottom)',
        'right:anchor(left);bottom:anchor(top)',
        'left:anchor(end);top:anchor(self-start)',
        'left:anchor(inside);top:anchor(outside)',
        'left:anchor(center);top:anchor(25%)',
        'right:anchor(-50%);bottom:anchor(150%)'
      )
    end

    it 'goes into calculations, and falls back where there is no such anchor or side' do
      expect_anchored(
        'left:calc(anchor(right) + 7px);top:calc(anchor(top) - 10%)',
        'left:min(anchor(right), 50px);top:max(anchor(top), 90px)',
        'left:anchor(--nope left, 12px);top:anchor(--nope top, anchor(--a bottom))',
        'left:anchor(top, 33px);top:anchor(left, 44px)',
        'left:anchor(--nope left);top:anchor(bottom)'
      )
    end

    it 'sizes a box between two' do
      expect_anchored('left:anchor(left);right:anchor(right);top:anchor(bottom);width:auto', 'left:0;right:anchor(left);top:0;bottom:anchor(top);width:auto;height:auto')
    end

    it 'keeps to the side a flow starts from where two of them cross' do
      crossed = 'left:anchor(right);right:anchor(left);top:anchor(bottom);bottom:anchor(top)'
      expect_anchored(crossed)
      expect_anchored(crossed, block: 'direction:rtl')
      expect_anchored(crossed, block: 'writing-mode:vertical-rl')
    end

    it 'is of an anchor in a scroll container, a flex or a grid container, or an inline box over lines' do
      box = '<div style="position:absolute;width:30px;height:10px;left:anchor(--a right);top:anchor(--a bottom)"></div>'
      expect_layout_golden(%(<div style="position:relative;display:flex;width:200px;height:90px;justify-content:space-around;align-items:center"><i></i><b style="width:20px;height:20px;anchor-name:--a"></b>#{box}</div>))
      expect_layout_golden(%(<div style="position:relative;display:grid;grid:40px 50px / 60px 70px;width:200px"><b style="grid-area:2 / 2;anchor-name:--a"></b>#{box}</div>))
      expect_layout_golden(%(<div style="position:relative;width:80px">some <span style="anchor-name:--a">words over lines</span> more#{box}</div>))
      expect_layout_golden(%(<div style="position:relative;width:200px"><div style="overflow:auto;width:90px;height:50px"><div style="width:120px;height:70px;anchor-name:--a"></div></div>#{box}</div>))
    end

    it 'is of the box round a transformed anchor' do
      expect_anchored('position-area:right', 'left:anchor(left);top:anchor(bottom)', anchor: 'transform:rotate(90deg)')
      expect_anchored('position-area:right', 'left:anchor(left);top:anchor(bottom)', anchor: 'transform:scale(0.5)')
    end

    it 'has the columns one after the other for an anchor broken over them' do
      expect_layout_golden(<<~HTML)
        <div style="columns:3;gap:10px;width:320px;height:100px;column-fill:auto">
          <div style="position:relative">
            <div style="height:60px"></div>
            <div style="height:70px;width:40px;anchor-name:--a"></div>
            <div style="position:absolute;position-anchor:--a;position-area:right;width:10px;height:80%"></div>
            <div style="position:absolute;left:0;top:anchor(--a bottom);width:20px;height:20px"></div>
          </div>
        </div>
      HTML
    end
  end

  describe 'anchor-size()' do
    it 'is a side of the anchor, along the property\'s own axis where it names none' do
      expect_anchored(
        'position-area:bottom;width:anchor-size(width);height:anchor-size(height)',
        'position-area:top;width:anchor-size();height:calc(anchor-size() * 2)',
        'position-area:right;width:anchor-size(block);height:anchor-size(self-inline)',
        'position-area:left;max-width:anchor-size(height);min-height:anchor-size(width)',
        'left:anchor-size(width);top:0;margin-top:anchor-size(height)',
        'width:anchor-size(--nope width, 17px);height:anchor-size(--nope height)'
      )
    end
  end

  describe 'anchor-center' do
    it 'centres a box on its anchor as far as its insets leave room' do
      expect_anchored(
        'justify-self:anchor-center;top:anchor(bottom)',
        'align-self:anchor-center;left:anchor(right)',
        'justify-self:anchor-center;top:0;width:280px',
        'justify-self:anchor-center;top:20px;left:120px',
        'justify-self:anchor-center;align-self:anchor-center;margin:auto'
      )
    end

    it 'has one too large for that room over its anchor all the same, and in the containing block' do
      expect_anchored(
        'justify-self:anchor-center;top:0;left:110px;right:120px;width:100px',
        'justify-self:anchor-center;top:30px;left:10px;right:200px;width:150px',
        'align-self:anchor-center;left:0;top:80px;bottom:90px;height:60px'
      )
    end
  end

  describe 'its anchor' do
    it 'is the last of a name laid out before it' do
      expect_layout_golden(<<~HTML)
        <div style="position:relative;width:300px;height:100px">
          <div style="width:20px;height:20px;anchor-name:--a, --b"></div>
          <div style="width:40px;height:20px;anchor-name:--a"></div>
          <div style="position:absolute;width:9px;height:9px;left:anchor(--a right);top:anchor(--a top)"></div>
          <div style="position:absolute;width:9px;height:9px;left:anchor(--b right);top:anchor(--b top)"></div>
          <div style="position:absolute;width:9px;height:9px;left:anchor(--c right, 200px);top:anchor(--c top, 50px)"></div>
          <div style="position:absolute;width:60px;height:20px;top:70px;anchor-name:--a"></div>
          <div style="position:absolute;width:20px;height:20px;top:70px;left:100px;anchor-name:--c"></div>
        </div>
      HTML
    end

    it 'is one of its own subtree where that is a name\'s scope' do
      item = '<li style="position:relative;height:30px;anchor-scope:--a"><b style="display:block;width:%dpx;height:10px;anchor-name:--a"></b><i style="position:absolute;position-anchor:--a;position-area:right;width:9px;height:9px"></i></li>'
      expect_layout_golden("<ul style=\"position:relative;margin:0;padding:0;width:200px\">#{[20, 50, 80].map {|w| format(item, w) }.join}</ul>")
    end

    it 'is a box the one of another box is of, and a generated one' do
      expect_layout_golden(<<~HTML)
        <style>#p::before { content: ''; display: block; width: 30px; height: 12px; anchor-name: --p }</style>
        <div style="position:relative;width:300px;height:100px">
          <div id="p"></div>
          <div style="position:absolute;position-anchor:--p;position-area:right;width:20px;height:20px;anchor-name:--q"></div>
          <div style="position:absolute;position-anchor:--q;position-area:bottom;width:10px;height:10px"></div>
        </div>
      HTML
    end
  end

  describe 'position options' do
    it 'are taken in turn until the box fits in one' do
      expect_anchored(
        'position-area:top;height:80px;position-try-fallbacks:flip-block',
        'position-area:left;width:120px;position-try-fallbacks:flip-inline',
        'position-area:top left;width:110px;height:80px;position-try-fallbacks:flip-block, flip-inline, flip-block flip-inline',
        'left:anchor(left);bottom:anchor(top);width:130px;height:30px;margin-bottom:45px;position-try-fallbacks:bottom, right, flip-block',
        'position-area:left;width:290px;position-try-fallbacks:top, right'
      )
    end

    it 'swap the axes by flip-start' do
      expect_anchored('position-area:left span-bottom;width:110px;height:30px;margin-right:4px;position-try-fallbacks:flip-start', 'right:anchor(left);top:anchor(bottom);width:110px;position-try-fallbacks:flip-start')
    end

    it 'turn the anchor functions of what they flip, and no other percentage' do
      expect_anchored(
        'left:0;bottom:calc(anchor(80%) + 5%);height:90px;position-try-fallbacks:flip-block',
        'top:0;right:calc(anchor(left) + 2%);width:110px;margin-right:5px;position-try-fallbacks:flip-x'
      )
    end

    it 'turn the one keyword that has an axis' do
      expect_anchored('position-area:inline-start;width:110px;position-try-fallbacks:flip-block, flip-inline', 'position-area:start span-end;height:80px;position-try-fallbacks:flip-start')
    end

    it 'are those of a @position-try rule' do
      style = '<style>@position-try --below { position-area: bottom; width: 50px; margin-top: 3px } @position-try --side { inset: auto; left: anchor(right); top: 1px }</style>'
      expect_layout_golden(style + anchored(
        'position-area:top;height:75px;position-try-fallbacks:--below',
        'position-area:top;height:105px;position-try-fallbacks:--nope, --below, --side',
        'position-area:top;height:75px;position-try-fallbacks:--below flip-block'
      ))
    end

    it 'are taken from the one with the most room by position-try-order' do
      expect_anchored(
        'position-area:left;position-try-order:most-width;position-try-fallbacks:right',
        'position-area:top;position-try-order:most-height;position-try-fallbacks:bottom',
        'position-area:left;position-try-order:most-block-size;position-try-fallbacks:right, bottom',
        'position-area:top;position-try-order:most-inline-size;position-try-fallbacks:left'
      )
    end
  end
end
