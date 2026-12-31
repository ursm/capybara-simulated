require 'capybara/simulated'
require_relative 'support/session_teardown'

# The percentage height calculation quirk (Quirks Mode §3.5): in quirks mode a `height` of a percentage looks past the block
# containers of an automatic height round it, to the viewport where none has a height. Chrome 159's and Firefox 162's figures.
RSpec.describe 'percentage heights in quirks mode' do
  child = '<div id="t" style="height: 50%; width: 20px"></div>'

  define_method(:heights) {|bodies, doctype: '', css: 'body { margin: 0 }'|
    pages = bodies.map {|body| "#{doctype}<style>#{css}</style><body>#{body}" }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [pages[env['PATH_INFO'][1..].to_i]]] })
    pages.each_index.map {|i|
      s.visit "/#{i}"
      s.evaluate_script("document.getElementById('t').getBoundingClientRect().height / innerHeight")
    }
  }

  it 'looks past the blocks of an automatic height' do
    expect(
      heights(
        [
          child,
          "<div><div>#{child}</div></div>",
          "<div style='position: relative; min-height: 10px'>#{child}</div>",
          "<div style='float: left'>#{child}</div>",
          "<div style='overflow: auto'>#{child}</div>",
          "<span style='display: inline-block'>#{child}</span>",
          "<button style='border: 0; padding: 0'>#{child}</button>",
          "<ul><li>#{child}</ul>",
          "a#{child}b",
          '<div><table id="t" style="height: 50%"><td>x</table></div>',
          %(<div style="float: left"><img id="t" style="height: 50%" src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>"></div>),
          '<div><textarea id="t" style="box-sizing: border-box; height: 50%"></textarea></div>'
        ]
      )
    ).to all(eq(0.5))
  end

  it 'has them of the nearest height there is' do
    expect(heights(["<div style='height: 25%'><div>#{child}</div></div>"])).to eq([0.125])
    expect(heights([child], css: 'body { margin: 0 } html { height: 50% }')).to eq([0.25])
  end

  it 'stops at a cell, a caption, a flex item, an out-of-flow box and a multi-column container' do
    expect(
      heights(
        [
          "<table><td>#{child}</table>",
          "<table><td style='height: 80px'><div>#{child}</div></table>",
          "<table><caption>#{child}</caption><td>x</table>",
          "<div style='display: flex'><div>#{child}</div></div>",
          "<div style='display: grid'><div>#{child}</div></div>",
          "<div style='position: absolute'>#{child}</div>",
          "<div style='columns: 2'>#{child}</div>"
        ]
      )
    ).to all(eq(0))
  end

  # (…the text has the quirk of a `height` whose value "is a <percentage>", as Firefox does; Chrome of `calc()` too)
  it 'leaves a calc() and the bounds automatic' do
    expect(
      heights(
        [
          '<div><div id="t" style="height: calc(50% + 10px)"></div></div>',
          '<div><div id="t" style="min-height: 50%"></div></div>'
        ]
      )
    ).to all(eq(0))
  end

  # (…while those beside a percentage height are of what that is: both)
  it 'has the bounds beside a percentage height of the same height' do
    sizes = ['height: 50%; max-height: 20%', 'height: 50%; min-height: 80%', 'height: 50%; max-height: calc(10% + 10%)', 'height: 50%; min-height: 10%']
    got = heights(sizes.map {|size| "<div><div id='t' style='#{size}'><div style='height: 5000px'></div></div></div>" })
    expect(got.map {|height| height.round(6) }).to eq([0.2, 0.8, 0.2, 0.5])
  end

  # (…a physical height alone: none of a width across vertical lines, and one along them of their length)
  it 'looks past no box of vertical lines' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<style>body { margin: 0 }</style><div style='width: 200px'><div style='writing-mode: vertical-rl'><div id=t style='width: 50%; height: 20px'></div></div></div>"]] })
    s.visit '/'
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().width")).to eq(0)
    expect(heights(["<div style='writing-mode: horizontal-tb'>#{child}</div>"], css: 'html { writing-mode: vertical-rl } body { margin: 0 }')).to eq([0.5])
  end

  it 'takes the margins of the root and the body from the viewport they would fill' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<style>html { margin: 10px } body { margin: 8px; padding: 3px }</style><body>#{child}"]] })
    s.visit '/'
    expect(s.evaluate_script("document.getElementById('t').getBoundingClientRect().height * 2 - innerHeight")).to eq(-42)
  end

  # (…whatever height it declares: Chrome and Firefox)
  it 'gives a table with no row no height' do
    table = ->(style, inside = '') { "<table id='t' style='#{style}'>#{inside}</table>" }
    empty = [
      table.('height: 50%'),
      table.('height: 50px; min-height: 20px'),
      table.('height: 50px', '<colgroup><col></colgroup>'),
      "<div style='display: flex; height: 80px'>#{table.('')}</div>"
    ]
    expect(heights(empty)).to all(eq(0))
    expect(heights([table.('height: 50%', '<tbody></tbody>'), table.('height: 50%', '<tr></tr>')])).to all(eq(0.5))
  end

  it 'has none of it in no-quirks mode' do
    expect(heights([child, "<div>#{child}</div>"], doctype: '<!doctype html>')).to eq([0, 0])
  end
end
