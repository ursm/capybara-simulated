# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# The resolved value of `grid-template-columns` / `grid-template-rows` (CSS Grid 2 §7.2.6): for an element that
# generates a grid container box, the tracks its layout sized — every one, the implicit ones too, in px, its repeats
# written out, a collapsed `auto-fit` track 0px, the template's line names at their lines — and for any other element
# its computed value. A subgrid's axis is `subgrid` and a set of its own names for each of its lines.
#
# Chrome 159 and Firefox 162 (headless, with spec/fonts/fonts.conf) give every longhand figure here — but where a
# fraction of a px is concerned: Chrome's layout units are 1/64 px (`83.3281px`), Firefox's 1/60 (`83.3333px`), and the
# driver's are not rounded at all. Of the SHORTHANDS, `grid-template` has the tracks of an axis that lists some as they
# are listed (`repeat(2, 1fr)`), in both engines (2027-01-01); the rest is the serialization of the longhands' resolved
# values (CSSOM §9), an axis with no list its implicit tracks' sizes, as in Chrome (Firefox has `none`), and `grid`, of
# which Chrome gives the longhands' resolved values and Firefox the computed ones.
RSpec.describe 'the resolved value of a grid track listing', engine_global: true do
  def listings(body, ids, props = %w[grid-template-columns grid-template-rows])
    html = '<!DOCTYPE html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px/1 monospace } ' \
           ".g { display: grid; width: 300px }</style></head><body>#{body}</body></html>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    s.visit '/'
    s.evaluate_script(<<~JS)
      #{ids.inspect}.map((id) => {
        const style = getComputedStyle(document.getElementById(id));
        return #{props.inspect}.map((p) => style.getPropertyValue(p));
      })
    JS
  end

  def listing(body, props = %w[grid-template-columns grid-template-rows])
    listings(body, ['t'], props).first
  end

  it 'reports each track at its used size' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: 1fr 2fr"><div>a</div></div>'))
      .to eq(['100px 200px', '16px'])
  end

  it 'lists the implicit tracks after the explicit grid, an empty one 0px' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: 50px; grid-template-rows: 20px"><div style="grid-column: 4; grid-row: 3"></div></div>'))
      .to eq(['50px 83.3333px 83.3333px 83.3333px', '20px 0px 0px'])
  end

  it 'lists the implicit tracks an item placed before the explicit grid makes, ahead of it' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: 50px; grid-template-rows: 10px"><div style="grid-column: -3; grid-row: -3"></div></div>'))
      .to eq(['250px 50px', '0px 10px'])
  end

  it 'writes an auto-fill repeat out as many times as it fits' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: repeat(auto-fill, 10px); width: 55px"></div>'))
      .to eq(['10px 10px 10px 10px 10px', 'none'])
  end

  it 'gives every copy of a repeat its line names, and a collapsed auto-fit track 0px' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: [a] repeat(auto-fit, [b] 10px [c]) [d] 20px [e]; width: 55px"><div></div></div>'))
      .to eq(['[a b] 10px [c b] 0px [c b] 0px [c d] 20px [e]', '0px'])
  end

  it 'writes a fixed repeat out' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: repeat(2, [a] 10px [b])"></div>'))
      .to eq(['[a] 10px [b a] 10px [b]', 'none'])
  end

  # …and no `a-start` / `a-end`: the lines an area names are not the template's
  it 'lists the tracks grid-template-areas makes, without their lines\' names' do
    expect(listing(%(<div id="t" class="g" style="grid-template-columns: 10px [a] 20px; grid-template-areas: 'a b c'"></div>)))
      .to eq(['10px [a] 20px 270px', '0px'])
  end

  it 'reports none for an axis with no track at all' do
    expect(listing('<div id="t" class="g"></div>')).to eq(%w[none none])
  end

  it 'reports a track a content distribution spaces out at its own size' do
    expect(listing('<div id="t" class="g" style="grid-template-columns: 1fr 1fr; justify-content: space-between; gap: 5px 7px"><div>x</div></div>'))
      .to eq(['146.5px 146.5px', '16px'])
  end

  it 'reports the sizes in the element\'s own coordinate space under zoom' do
    expect(listing('<div id="t" class="g" style="zoom: 2; grid-template-columns: 1fr 2fr"></div>'))
      .to eq(['100px 200px', 'none'])
  end

  it 'reports an inline grid\'s tracks' do
    expect(listing('<span id="t" style="display: inline-grid; grid-template-columns: 10px auto">ab</span>'))
      .to eq(['10px 0px', '16px'])
  end

  it 'reports the computed value of an element that generates no grid container box' do
    body = <<~HTML
      <div id="none" class="g" style="display: none; grid-template-columns: 1fr repeat(2, 10px)"></div>
      <div style="display: none"><div id="under" class="g" style="grid-template-columns: 1fr"></div></div>
      <div id="contents" class="g" style="display: contents; grid-template-columns: 1fr"></div>
      <div id="block" style="grid-template-columns: 1fr 10px"></div>
    HTML
    expect(listings(body, %w[none under contents block])).to eq(
      [
        ['1fr repeat(2, 10px)', 'none'],
        %w[1fr none],
        %w[1fr none],
        ['1fr 10px', 'none']
      ]
    )
  end

  it 'reports a subgrid\'s columns as its own line names, one set for each line' do
    body = '<div class="g" style="grid-template-columns: 100px 100px"><div id="t" style="display: grid; grid-column: 1 / 3; grid-template-columns: subgrid [x] [y]"><div>s</div></div></div>'
    expect(listing(body)).to eq(['subgrid [x] [y] []', '16px'])
  end

  # …its span in the grid it is an item of, whatever tracks its own layout made: its rows are laid out as its own
  it 'counts a subgrid\'s lines by its span in its grid' do
    body = <<~HTML
      <div class="g" style="grid-template-rows: 10px 10px 10px">
        <div id="rows" style="display: grid; grid-row: 1 / 4; grid-template-rows: subgrid"><div>s</div></div>
      </div>
      <div class="g" style="grid-template-rows: 10px 10px 10px">
        <div id="named" style="display: grid; grid-row: 1 / 4; grid-template-rows: subgrid [a] [b]"></div>
      </div>
      <div class="g" style="grid-template-columns: repeat(auto-fill, 100px)">
        <div id="fill" style="display: grid; grid-column: span 2; grid-template-columns: subgrid"></div>
      </div>
    HTML
    expect(listings(body, %w[rows named fill], %w[grid-template-rows grid-template-columns]).map(&:first))
      .to eq(['subgrid [] [] [] []', 'subgrid [a] [b] [] []', 'none'])
    expect(listings(body, %w[fill], %w[grid-template-columns])).to eq([['subgrid [] [] []']])
  end

  # §9: layout or paint containment forces an independent formatting context, and the box is no subgrid — a grid of `none`
  # columns and rows, here with no item to make any.
  it 'reports a subgrid under layout or paint containment as the grid it is' do
    body = '<div class="g" style="grid-template-columns: 100px 100px"><div id="t" style="display: grid; contain: layout; grid-column: 1 / 3; grid-template-columns: subgrid; grid-template-rows: subgrid"></div></div>'
    expect(listing(body)).to eq(%w[none none])
    expect(listing(body.sub('contain: layout', 'contain: paint'))).to eq(%w[none none])
  end

  it 'serializes the shorthands from the longhands\' resolved values' do
    body = <<~HTML
      <div id="a" class="g" style="grid-template-columns: 1fr 2fr"><div>a</div></div>
      <div id="b" class="g" style="grid-template-areas: 'a b' 'c d'"><div></div></div>
    HTML
    expect(listings(body, %w[a b], %w[grid-template grid])).to eq(
      [
        ['16px / 1fr 2fr', '16px / 100px 200px'],
        ['"a b" 0px "c d" 0px / 150px 150px', '"a b" 0px "c d" 0px / 150px 150px']
      ]
    )
  end

  def reads(body, script)
    html = '<!DOCTYPE html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 16px/1 monospace } ' \
           ".g { display: grid; width: 300px }</style></head><body>#{body}</body></html>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    s.visit '/'
    s.evaluate_script(script)
  end

  # …in the same script that changes it: a read lays the page out first
  it 'follows the layout as it changes' do
    got = reads('<div id="t" class="g" style="grid-template-columns: 1fr 2fr"></div>', <<~JS)
      (() => {
        const t = document.getElementById('t'), read = () => getComputedStyle(t).gridTemplateColumns;
        const was = read();
        t.style.width = '150px';
        return [was, read()];
      })()
    JS
    expect(got).to eq(['100px 200px', '50px 100px'])
  end

  # Chrome and Firefox: the computed value as soon as `display` says so, laid out or not.
  it 'reports the computed value as soon as the element stops being a grid container' do
    got = reads('<div id="t" class="g" style="grid-template-columns: 1fr 2fr"></div>', <<~JS)
      ['block', 'contents', 'flex', 'inline'].map((display) => {
        const t = document.getElementById('t');
        t.style.display = '';
        getComputedStyle(t).gridTemplateColumns;
        t.style.display = display;
        return getComputedStyle(t).gridTemplateColumns;
      })
    JS
    expect(got).to eq(['1fr 2fr'] * 4)
  end

  # A grid in a chunk whose measure the incremental layout puts back has the tracks it was kept with (layout.rs
  # `Measured::tracks`), as its items have their boxes.
  it 'reports the tracks of a grid whose layout was put back' do
    rows = (1..30).map {|i| %(<div class="g" id="g#{i}" style="grid-template-columns: auto 1fr"><span id="s#{i}">row #{i}</span><b>x</b></div>) }.join
    html = "<!DOCTYPE html><html><head><style>body { margin: 0; font: 16px/1 monospace } .g { display: grid; width: 300px }</style></head><body><div id=\"top\">top</div>#{rows}</body></html>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        const fresh = getComputedStyle(g1).gridTemplateColumns;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        const [p0] = __dom.layoutMeasureCounts();
        edit('s5');
        const put = __dom.layoutMeasureCounts()[0] - p0;
        return [put, fresh, getComputedStyle(g1).gridTemplateColumns, getComputedStyle(g5).gridTemplateColumns];
      })()
    JS
    expect(got[0]).to be >= 25
    expect(got[1]).to match(/\A\d+(\.\d+)?px \d+(\.\d+)?px\z/)
    expect(got[2]).to eq(got[1])
    expect(got[3]).to match(/\A\d+(\.\d+)?px \d+(\.\d+)?px\z/)
    expect(got[3]).not_to eq(got[1])
  end
end
