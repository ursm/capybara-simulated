# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# A grid as the containing block of an out-of-flow box, its child or one further down: the area between the lines the box
# names, an `auto` one the edge of the grid's padding box (CSS Grid 2 §10.1). Every figure is Chrome's and Firefox's.
RSpec.describe 'an out-of-flow box in the area of a grid' do
  # A list of rows whose layout is kept, each with a box in an area of it, under what moves them.
  it 'keeps its place as what is around the grid changes, and takes another as its lines do' do
    row = '<div class="r"><p>a</p><div><i></i></div></div>'
    s = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <style>
          body { margin: 0; font: 16px/20px sans-serif }
          p { margin: 0 }
          .r { position: relative; display: grid; grid-template-columns: 30px [b] 1fr; width: 100px }
          i { position: absolute; grid-column: 2; inset: 0 }
        </style>
        <div id="n"></div><div id="l">#{row * 3}</div>
      HTML
    })
    s.visit '/'
    places = lambda {
      s.evaluate_script("[...document.querySelectorAll('i')].map(e => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })")
    }
    expect(places.call).to eq([[30, 0, 70, 20], [30, 20, 70, 20], [30, 40, 70, 20]])
    s.execute_script("document.getElementById('n').textContent = 'x'")
    expect(places.call).to eq([[30, 20, 70, 20], [30, 40, 70, 20], [30, 60, 70, 20]])
    s.execute_script("document.getElementById('n').innerHTML = '<div style=\"display:grid;grid-template-columns:1px 2px\">x</div>'")
    expect(places.call).to eq([[30, 20, 70, 20], [30, 40, 70, 20], [30, 60, 70, 20]])
    s.execute_script("document.querySelectorAll('i')[1].style.gridColumn = '1 / b'")
    expect(places.call).to eq([[30, 20, 70, 20], [0, 40, 30, 20], [30, 60, 70, 20]])
    s.execute_script("document.querySelectorAll('.r')[2].style.gridTemplateColumns = '[b] 40px 1fr'")
    expect(places.call).to eq([[30, 20, 70, 20], [0, 40, 30, 20], [40, 60, 60, 20]])
    s.execute_script("document.querySelectorAll('i')[0].style.gridColumn = 'auto'")
    expect(places.call).to eq([[0, 20, 100, 20], [0, 40, 30, 20], [40, 60, 60, 20]])
  end

  it 'lays it out between its lines' do
    expect_boxes(
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;left:0;top:0;width:50%;height:50%"></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 88, 23]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 175, 45]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;width:8px;height:8px"></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 30, 20], [35, 25, 175, 45]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2/auto;grid-row:auto/2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [35, 0, 175, 25]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:span 2/3;grid-row:1/span 2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 80, 60]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:5;grid-row:7;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [0, 0, 210, 70]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2/7;grid-row:-9/2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [35, 0, 175, 25]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:-1;grid-row:3;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [85, 65, 125, 5]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;gap:10px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:1/2;grid-row:1/3;inset:0"></div><div class="m" style="position:absolute;grid-column:2/auto;inset:0"></div><div class="m" style="position:absolute;grid-column:auto/2;inset:0"></div></div>' =>
        [[0, 0, 210, 80], [5, 5, 30, 70], [45, 0, 165, 80], [0, 0, 35, 80]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;justify-content:center;align-content:end;height:100px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div>' =>
        [[0, 0, 210, 110], [95, 65, 115, 45]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;gap:10px;padding:5px;width:200px;justify-content:space-between"><div class="m" style="position:absolute;grid-column:1/2;grid-row:1;inset:0"></div><div class="m" style="position:absolute;grid-column:2/auto;inset:0"></div><div class="m" style="position:absolute;grid-column:auto/2;inset:0"></div></div>' =>
        [[0, 0, 210, 80], [5, 5, 30, 75], [155, 0, 55, 80], [0, 0, 35, 80]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px" dir=rtl><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-column:2;grid-row:2;width:8px;height:8px"></div></div>' =>
        [[0, 0, 210, 70], [0, 25, 175, 45], [167, 25, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;width:8px;height:8px;place-self:end"></div><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0;width:8px;height:8px;place-self:center"></div></div>' =>
        [[0, 0, 210, 70], [202, 62, 8, 8], [119, 44, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:[a] 30px [b] 50px [c];grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:b/c;inset:0"></div><div class="m" style="position:absolute;grid-column:b;inset:0"></div><div class="m" style="position:absolute;grid-column:zz;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [35, 0, 50, 70], [35, 0, 50, 70], [0, 0, 210, 70]],
      '<div class="m" style="position:relative;display:grid;grid-template-areas:\'x y\' \'x z\';grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-area:z;inset:0"></div><div class="m" style="position:absolute;grid-area:x;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 50, 40], [5, 5, 30, 60]],
      '<div class="m" style="position:relative;display:grid;padding:5px;width:200px"><div class="m">a</div><div class="m">b</div><div class="m" style="position:absolute;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-row:1/2;inset:0"></div><div class="m" style="position:absolute;grid-row:1/3;inset:0"></div></div>' =>
        [[0, 0, 210, 54], [5, 5, 200, 22], [5, 27, 200, 22], [0, 27, 210, 27], [0, 5, 210, 22], [0, 5, 210, 44]],
      '<div class="m" style="display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;width:8px;height:8px"></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;border:3px solid"><div class="m" style="position:absolute;grid-column:2;grid-row:2;right:0;bottom:0;max-width:100%">a b c d e f</div></div>' =>
        [[0, 0, 216, 76], [107, 51, 106, 22]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:repeat(auto-fit,40px);grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m">a</div><div class="m" style="position:absolute;grid-column:2;inset:0"></div><div class="m" style="position:absolute;grid-column:3/4;inset:0"></div><div class="m" style="position:absolute;grid-column:1;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 40, 20], [45, 0, 165, 70], [45, 0, 0, 70], [5, 0, 205, 70]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;"><div class="m">a</div><div class="m" style="position:absolute;inset:0"></div></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 10, 22], [35, 25, 10, 22], [35, 25, 10, 22]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:3/1;grid-row:2/2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [5, 25, 80, 40]],
      '<div class="m" style="position:relative;display:inline-grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div>' =>
        [[0, 0, 90, 70], [35, 25, 55, 45]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:60px;height:30px;overflow:auto"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-column:2/auto;grid-row:2/auto;inset:0"></div></div>' =>
        [[0, 0, 70, 40], [35, 25, 35, 15], [35, 25, 35, 15]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div style="display:contents"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 175, 45]]
    )
  end

  # (…in the grid's content box where that is its parent alone: §10.2)
  it 'aligns it there, where the grid is its parent too' do
    expect_boxes(
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;grid-column:2;place-self:end"></div><div class="m" style="position:absolute;width:8px;height:8px;grid-column:2"></div></div>' =>
        [[0, 0, 210, 70], [202, 62, 8, 8], [35, 0, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;grid-row:2;place-self:end"></div><div class="m" style="position:absolute;width:8px;height:8px;grid-row:2"></div></div>' =>
        [[0, 0, 210, 70], [202, 62, 8, 8], [0, 25, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;grid-column:1/3;place-self:end"></div><div class="m" style="position:absolute;width:8px;height:8px;grid-row:1/2;place-self:end"></div></div>' =>
        [[0, 0, 210, 70], [77, 62, 8, 8], [202, 17, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;grid-column:auto/2;place-self:start"></div><div class="m" style="position:absolute;width:8px;height:8px;grid-column:auto/2;place-self:center"></div></div>' =>
        [[0, 0, 210, 70], [0, 0, 8, 8], [14, 31, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;place-self:center;grid-column:9"></div><div class="m" style="position:absolute;width:8px;height:8px;place-self:end;grid-column:9"></div><div class="m" style="position:absolute;width:8px;height:8px;place-self:end"></div></div>' =>
        [[0, 0, 210, 70], [101, 31, 8, 8], [202, 62, 8, 8], [202, 62, 8, 8]],
      '<div class="m" style="position:relative"><div class="m" style="position:static;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;width:8px;height:8px;place-self:center;grid-column:2"></div></div></div>' =>
        [[0, 0, 300, 70], [0, 0, 210, 70], [101, 31, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="display:grid;grid-column:2;grid-row:2;grid-template-columns:10px 10px"><div class="m" style="position:absolute;width:8px;height:8px;grid-column:2;place-self:end"></div></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 50, 40], [77, 57, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="display:flex;grid-column:2;grid-row:2;justify-content:end"><div class="m" style="position:absolute;width:8px;height:8px;grid-column:1/2;grid-row:1/2"></div></div></div>' =>
        [[0, 0, 210, 70], [35, 25, 50, 40], [77, 25, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:2;grid-row:1/2">a b c d e</div></div>' =>
        [[0, 0, 210, 70], [35, 5, 86, 22]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:1/2;grid-row:1/2">a b c d e</div></div>' =>
        [[0, 0, 210, 70], [5, 5, 30, 66]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:1/2;grid-row:1/2;right:0">a b c d e</div></div>' =>
        [[0, 0, 210, 70], [5, 5, 30, 66]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px" dir=rtl><div class="m" style="position:absolute;width:8px;height:8px;grid-column:2;place-self:end"></div><div class="m" style="position:absolute;width:8px;height:8px;grid-column:1/2;place-self:end"></div></div>' =>
        [[0, 0, 210, 70], [0, 62, 8, 8], [175, 62, 8, 8]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px" dir=rtl><div class="m" style="position:absolute;width:8px;height:8px;grid-column:auto/2;inset:0;width:auto"></div><div class="m" style="position:absolute;grid-column:1/2;inset:0;"></div></div>' =>
        [[0, 0, 210, 70], [175, 0, 35, 8], [175, 0, 30, 70]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;transform:translate(0)"><div class="m" style="position:fixed;grid-column:1/2;grid-row:1/2;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 30, 20]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-column:1/2;grid-row:1/2;width:100%;height:100%;box-sizing:border-box;padding:10%"></div></div>' =>
        [[0, 0, 210, 70], [5, 5, 30, 20]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;height:100px;display:flex"><div class="m" style="position:absolute;grid-column:1/2;inset:0"></div></div>' =>
        [[0, 0, 210, 110], [0, 0, 210, 110]],
      '<div class="m" style="display:flex;height:100px"><div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px"><div class="m" style="position:absolute;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-row:3;inset:0"></div></div></div>' =>
        [[0, 0, 300, 100], [0, 0, 210, 100], [0, 25, 210, 75], [0, 65, 210, 35]],
      '<div class="m" style="display:flex;height:100px"><div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;grid-template-rows:1fr 1fr"><div class="m" style="position:absolute;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-row:1/2;inset:0"></div></div></div>' =>
        [[0, 0, 300, 100], [0, 0, 210, 100], [0, 50, 210, 50], [0, 5, 210, 45]],
      '<div class="m" style="position:relative;display:grid;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;width:200px;grid-template-columns:subgrid"><div class="m" style="position:absolute;grid-column:1;inset:0"></div></div>' =>
        [[0, 0, 210, 70], [5, 0, 205, 70]],
      '<div class="m" style="position:relative;display:grid;width:100px;height:50px"><div class="m" style="position:absolute;grid-area:1/1/2/2;inset:0"></div><div class="m" style="position:absolute;grid-area:1/1;inset:0"></div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 50], [0, 0, 100, 50]],
      '<div class="m" style="position:relative;display:grid;width:100px;height:50px"><div class="m">a</div><div class="m" style="position:absolute;grid-area:1/1/2/2;inset:0"></div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 50], [0, 0, 100, 50]],
      '<div class="m" style="position:relative;display:grid;width:100px;height:50px;grid-template-columns:10px;justify-content:end"><div class="m" style="grid-column:-3">a</div><div class="m" style="position:absolute;grid-column:-3/-2;inset:0"></div><div class="m" style="position:absolute;grid-column:1/2;inset:0"></div></div>' =>
        [[0, 0, 100, 50], [80, 0, 10, 50], [80, 0, 10, 50], [90, 0, 10, 50]]
    )
  end

  # …and its insets, as `getComputedStyle` resolves them, are of that area: Chrome's figures, Firefox's to a tenth.
  it 'reports its insets in the area' do
    shapes = {
      'grid-column: 2; grid-row: 2'                         => '30px 40px',
      'grid-column: 2; grid-row: 2; right: 10%; bottom: 5px' => '30px 40px',
      'grid-column: 2 / auto; left: 10%'                    => 'none'
    }
    s = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html>
        <style>
          body { margin: 0; font: 16px/20px monospace }
          .g { position: relative; display: grid; grid-template-columns: 100px 100px; padding: 5px; width: 300px }
          .g > div { position: absolute }
        </style>
        #{shapes.map {|style, rows| %(<div class="g" style="grid-template-rows: #{rows}"><div style="#{style}">a</div></div>) }.join}
      HTML
    })
    s.visit '/'
    insets = s.evaluate_script(<<~JS)
      [...document.querySelectorAll('.g > div')].map((e) => {
        const c = getComputedStyle(e);
        return [c.top, c.right, c.bottom, c.left];
      })
    JS
    expect(insets).to eq([
      %w[0px 195.4px 25px 0px],       # Chrome: 0px 195.391px 25px 0px
      %w[20px 20.5px 5px 174.9px],    # Chrome: 20px 20.5px 5px 174.891px
      %w[0px 174.9px -10px 20.5px]    # Chrome: 0px 174.891px -10px 20.5px
    ])
  end

  # The columns of a vertical grid run down the page and its rows across it, from its right edge in `vertical-rl`: the area an
  # absolutely positioned box of it is placed in is theirs (CSS Grid 2 §10.1). Chrome's and Firefox's figures.
  it 'lays an absolutely positioned box in the area of a vertical grid' do
    expect_boxes(
      '<div style="display:grid;position:relative;writing-mode:vertical-rl;width:200px;height:150px;grid-template-columns:40px 60px;grid-template-rows:30px 50px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-column:1;grid-row:2/4;inset:5px"></div></div>' =>
        [[0, 40, 170, 110], [5, 5, 160, 140]],
      '<div style="display:grid;position:relative;writing-mode:vertical-lr;width:200px;height:150px;grid-template-columns:40px 60px;grid-template-rows:30px 50px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div><div class="m" style="position:absolute;grid-column:2;grid-row:1;width:10px;height:10px;align-self:end;justify-self:end"></div></div>' =>
        [[30, 40, 170, 110], [190, 140, 10, 10]],
      '<div style="display:grid;position:relative;direction:rtl;writing-mode:vertical-rl;width:200px;height:150px;grid-template-columns:40px 60px;grid-template-rows:30px 50px"><div class="m" style="position:absolute;grid-column:2;grid-row:2;inset:0"></div></div>' =>
        [[0, 0, 170, 110]]
    )
  end
end
