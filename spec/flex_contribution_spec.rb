# frozen_string_literal: true

require 'json'
require 'capybara/simulated'
require_relative 'support/session_teardown'

# What an item of a flex row asks of a container as wide as its content (CSS Flexbox 1 §9.9.3), the "Web-compatible"
# algorithm: `width: min-content` and `width: max-content` containers. Over the text on purpose where Chrome and Firefox do
# the same other thing (layout.rs `main_contribution`, `flex_intrinsic_widths`):
#
# - "The main-size min-content contribution of a flex item is the larger of its outer min-content size and outer preferred
#   size if that is not an automatic size": both have the preferred size alone, whatever is in the item;
# - "capped by the item's flex base size if the item is not growable, floored by the item's flex base size if the item is
#   not shrinkable": both leave that out of the min-content width of a row that wraps.
#
# Each figure is Chrome 159's, measured 2026-12-24; where Firefox 162 has another, it is in the comment, and the text decides.
RSpec.describe 'the main-size contribution of a flex item' do
  # Lays each `[the container's own style, its items, [min-content width, max-content width]]` out and holds it to its
  # figures; `@` in an item is its content, two boxes of 50px a line may break between.
  def expect_widths(*shapes)
    containers = shapes.flat_map {|style, items, _|
      %w[min-content max-content].map {|width| %(<section><div style="width: #{width}; display: flex; #{style}">#{items}</div></section>) }
    }
    html = <<~HTML.gsub('@', '<i></i><i></i>').gsub('<img', %(<img src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='80' height='40'/>"))
      <!DOCTYPE html><meta charset=utf-8>
      <style>* { margin: 0 } i { display: inline-block; width: 50px; height: 10px } section { width: 1000px }</style>
      #{containers.join}
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    widths = session.evaluate_script("[...document.querySelectorAll('section > div')].map((e) => e.getBoundingClientRect().width)")
    expect(shapes.map {|shape| shape.first(2) }.zip(widths.each_slice(2))).to eq(shapes.map {|shape| [shape.first(2), shape.last] })
  end

  it 'is its preferred size where it has one, whatever is in it, its flex-basis no more than a cap or a floor to that' do
    expect_widths(
      ['', '<div style="width:30px">@</div>', [30, 30]],
      ['', '<div style="width:200px">@</div>', [200, 200]],
      ['', '<div style="flex:1 1 200px;width:30px">@</div>', [30, 30]],
      ['', '<div style="width:30px;padding:0 5px">@</div>', [40, 40]],
      ['', '<div style="box-sizing:border-box;width:30px;padding:0 5px">@</div>', [30, 30]]
    )
  end

  it 'is capped by its flex base size where it may not grow, and floored by it where it may not shrink' do
    expect_widths(
      ['', '<div style="flex:0 1 200px">@</div>', [50, 100]],
      ['', '<div style="flex:0 1 70px">@</div>', [50, 70]], # Firefox [50, 100]
      ['', '<div style="flex:0 1 0px">@</div>', [50, 50]], # Firefox [50, 100]
      ['', '<div style="flex:0 0 0px">@</div>', [50, 50]], # Firefox [50, 100]
      ['', '<div style="flex:0 0 70px">@</div>', [70, 70]], # Firefox [50, 100]
      ['', '<div style="flex:0 0 200px">@</div>', [200, 200]], # Firefox [50, 100]
      ['', '<div style="flex:1 0 200px">@</div>', [200, 200]], # Firefox [50, 100]
      ['', '<div style="flex:1 0 20px">@</div>', [50, 100]],
      ['', '<div style="flex:1 1 200px">@</div>', [50, 100]],
      ['', '<div style="flex:0 0 200px;width:30px">@</div>', [200, 200]], # Firefox [30, 30]
      ['', '<div style="flex:0 1 20px;width:200px">@</div>', [50, 50]], # Firefox [200, 200]
      ['', '<div style="flex:0 0 40px;padding:0 5px">@</div>', [60, 60]] # Firefox [60, 110]
    )
  end

  it 'is within its min-width and max-width' do
    expect_widths(
      ['', '<div style="flex:0 0 200px;max-width:120px">@</div>', [120, 120]], # Firefox [50, 100]
      ['', '<div style="flex:0 1 20px;min-width:60px">@</div>', [60, 60]], # Firefox [60, 100]
      ['', '<div style="flex:0 1 0px;min-width:0">@</div>', [0, 0]], # Firefox [50, 100]
      ['', '<div style="flex:1 1 0px;min-width:0">@</div>', [50, 100]],
      ['', '<div style="flex:1 0 200px;max-width:150px">@</div>', [150, 150]], # Firefox [50, 100]
      ['', '<div style="max-width:20px">@</div>', [20, 20]],
      ['', '<div style="flex:0 1 0px;overflow:hidden">@</div>', [0, 0]] # Firefox [50, 100]
    )
  end

  it 'takes a percentage, there being no width for it yet, for the content\'s size or no bound' do
    expect_widths(
      ['', '<div style="width:50%">@</div>', [50, 100]],
      ['', '<div style="flex-basis:50%">@</div>', [50, 100]],
      ['', '<div style="flex:0 0 50%;width:30px">@</div>', [30, 30]],
      ['', '<div style="flex:0 0 200px;max-width:50%">@</div>', [200, 200]] # Firefox [50, 100]
    )
  end

  it 'adds up with the others\', their margins and the gap' do
    expect_widths(
      ['gap:10px', '<div style="flex:0 0 70px">@</div><div style="margin:0 3px">@</div>', [136, 186]], # Firefox [116, 216]
      ['', '<div style="flex:0 0 200px">@</div><div style="flex:1 1 200px">@</div><div style="width:30px">@</div>', [280, 330]] # Firefox [130, 230]
    )
  end

  it 'is what it is without its flex-basis to the min-content width of a row that wraps' do
    expect_widths(
      ['flex-wrap:wrap', '<div style="flex:0 0 200px">@</div>', [50, 200]], # Firefox [50, 100]
      ['flex-wrap:wrap', '<div style="flex:1 1 200px;width:30px">@</div><div>@</div>', [50, 130]],
      ['flex-wrap:wrap', '<div style="flex:0 1 20px">@</div><div>@</div>', [50, 150]], # Firefox [50, 200]
      ['flex-wrap:wrap', '<div style="flex:0 0 200px;max-width:120px">@</div><div style="flex:0 0 70px">@</div>', [50, 190]], # Firefox [50, 200]
      ['flex-wrap:wrap;gap:10px', '<div style="flex:0 0 200px;width:30px">@</div><div style="width:40px">@</div>', [40, 250]] # Firefox [40, 80]
    )
  end

  it 'is its width in a column, whose flex-basis is a height' do
    expect_widths(
      ['flex-direction:column', '<div style="flex:0 0 200px">@</div><div style="width:30px">@</div>', [50, 100]],
      ['flex-direction:column', '<div style="flex:0 0 200px;width:130px">@</div><div>@</div>', [130, 130]]
    )
  end

  it 'is of a nested container\'s own items, whose base sizes cap and floor theirs' do
    expect_widths(
      ['', '<div style="display:flex"><div style="flex:0 0 70px">@</div><div style="flex:0 0 40px">@</div></div>', [120, 120]], # Firefox [100, 200]
      ['', '<div style="display:flex;flex:0 0 200px"><div style="flex:0 0 70px">@</div></div>', [200, 200]], # Firefox [50, 100]
      ['', '<div style="display:flex;flex-wrap:wrap"><div style="flex:0 0 70px">@</div><div style="flex:0 0 40px">@</div></div>', [50, 120]], # Firefox [50, 200]
      ['flex-direction:column', '<div style="display:flex"><div style="flex:0 0 200px">@</div></div><div>@</div>', [200, 200]] # Firefox [50, 100]
    )
  end

  it 'is a replaced item\'s natural width, or nothing of one a percentage compresses' do
    expect_widths(
      ['', '<img>', [80, 80]],
      ['', '<img style="flex:0 0 200px">', [200, 200]], # Firefox [80, 80]
      ['', '<img style="flex:0 1 30px">', [80, 80]],
      ['', '<img style="flex:0 0 30px;min-width:0">', [30, 30]], # Firefox [80, 80]
      ['', '<img style="width:30px;flex:1 1 200px">', [30, 30]],
      ['', '<img style="max-width:50%">', [0, 80]],
      ['', '<img style="width:50%">', [0, 80]],
      ['', '<img style="width:50%;flex:1 0 0px">', [0, 80]]
    )
  end

  it 'is no less than a table\'s columns' do
    expect_widths(
      ['', '<div style="flex:0 0 20px;display:table">@</div>', [50, 50]], # Firefox [50, 100]
      ['', '<div style="width:20px;display:table">@</div>', [50, 50]],
      ['', '<div style="max-width:20px;display:table">@</div>', [50, 50]]
    )
  end

  it 'has the automatic minimum its layout has, its content\'s: not a keyword width\'s, nor an orthogonal item\'s or a fixed table\'s own' do
    expect_widths(
      ['', '<div style="flex:0 0 70px;width:max-content">@</div>', [70, 70]], # Firefox [100, 100]
      ['', '<div style="flex:0 1 20px;width:max-content">@</div>', [50, 50]], # Firefox [100, 100]
      ['', '<button style="border:0;padding:0;flex:0 0 70px;width:max-content">@</button>', [70, 70]], # Firefox [100, 100]
      ['', '<div style="writing-mode:vertical-lr;flex:0 0 70px;width:150px">@</div>', [70, 70]], # Firefox [150, 150]
      ['', '<div style="writing-mode:vertical-lr;flex:0 1 20px;width:150px"><i style="width:100px;height:40px"></i></div>', [100, 100]], # Firefox [150, 150]
      ['', '<div style="display:table;table-layout:fixed;flex:0 0 70px;width:150px">@</div>', [70, 70]], # Firefox [150, 150]
      ['', '<div style="display:table;table-layout:fixed;flex:0 0 20px;width:70px">@</div>', [20, 20]], # Firefox [70, 70]
      ['', '<svg viewBox="0 0 2 1" style="height:30px;flex:0 0 20px"></svg>', [20, 20]], # Firefox [60, 60]
      ['', '<svg viewBox="0 0 2 1" style="height:30px;width:150px;flex:0 0 0px"></svg>', [0, 0]], # Firefox [150, 150]
      ['', '<div style="flex:0 0 20px;padding:0 10%">@</div>', [50, 50]], # Firefox [50, 100]
      ['', '<div style="aspect-ratio:2;height:40px;flex:0 0 20px"></div>', [80, 80]],
      ['', '<div style="flex:0 1 20px;min-height:40px;aspect-ratio:2"></div>', [80, 80]]
    )
  end
end
