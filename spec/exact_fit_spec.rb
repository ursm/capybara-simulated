# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A box as wide as its content is wide enough for it, however that width was written down: a script that sets `style.width`
# to the width it measured keeps the line, as in Chrome 159 and Firefox 162 (of 2,000 random paragraphs, none grows in either).
RSpec.describe 'a line exactly as wide as its box' do
  let(:texts) do
    words = %w[the quick brown fox jumps over a lazy dog and runs into some other words]
    (2..15).flat_map {|n| [12, 13, 14.4, 16, 17.6].map {|size| [size, words.first(n).join(' ')] } }
  end

  def grown(css, set)
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <style>.o { width: 4000px } .b { width: max-content; #{css} }</style>
      #{texts.map {|size, text| %(<div class=o><div class=b style="font: #{size}px 'Liberation Sans'">#{text.gsub(/\S+/, '<span>\0</span>')}</div></div>) }.join}
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session.evaluate_script(<<~JS)
      [...document.querySelectorAll('.b')].filter((box) => {
        const height = box.offsetHeight;
        #{set}
        return box.offsetHeight > height;
      }).length
    JS
  end

  it 'keeps the line in the width a script measured' do
    expect(grown('', 'box.style.width = `${box.getBoundingClientRect().width}px`;')).to eq(0)
  end

  # (…and in the digits a page writes a width back in: two decimals, the six `getComputedStyle` keeps, whole pixels up)
  it 'keeps the line in that width as a style or a script rounds it' do
    expect(grown('', 'box.style.width = getComputedStyle(box).width;')).to eq(0)
    expect(grown('', 'box.style.width = `${box.getBoundingClientRect().width.toFixed(2)}px`;')).to eq(0)
    expect(grown('', 'box.style.width = `${Math.ceil(box.getBoundingClientRect().width)}px`;')).to eq(0)
    expect(grown('', 'box.style.width = `${box.getBoundingClientRect().width - 1 / 128}px`;')).to eq(0)
  end

  it 'breaks the line in a width a sixtieth of a pixel less' do
    expect(grown('', 'box.style.width = `${box.getBoundingClientRect().width - 1 / 60}px`;')).to eq(texts.size)
  end

  # A box as wide as its text is a whole number of 1/64 px, as in Chrome, and never less than the text (Firefox: of 1/60).
  it 'makes a box its text sizes a whole number of units' do
    html = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><style>body { font: 13.3px 'Liberation Sans' }</style>
      <div style="float:left"><i>word</i></div><b style="display:inline-block"><i>words of it</i></b>
      <div style="display:flex"><div><i>an item</i></div></div><div style="display:grid;grid-template-columns:auto 1fr"><div><i>of a grid</i></div></div>
      <table><tr><td style="padding:0"><i>a cell</i></td></tr></table><div style="width:min-content"><i>least</i></div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    sizes = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('i')].map((i) => [i.parentNode, i].map((e) => e.getBoundingClientRect().width))
    JS
    expect(sizes.size).to eq(6)
    sizes.each do |box, text|
      expect(box * 64 % 1).to eq(0)
      expect(box - text).to be_between(0, 1 / 64r)
    end
  end

  # `width: 33.34%` and `16.67%` come to a little over the whole; what each box takes of the line is in units, and both
  # browsers have one row.
  it 'keeps a row of boxes whose rounded percentages come to a hair more than the whole' do
    rows = {
      'display: flow-root'               => 'float: left',
      'display: flow-root; color: red'   => 'float: right',
      'display: flex; flex-wrap: wrap'   => 'flex: none',
      'font-size: 0; line-height: 0'     => 'display: inline-block'
    }.flat_map {|css, item|
      [[100, '33.34%', 3], [300, '16.67%', 6], [333, '33.335%', 3], [300, '16.6667%', 6], [617, '14.286%', 7]].map {|room, width, count|
        %(<section style="width: #{room}px; #{css}">#{%(<b style="height: 10px; width: #{width}; #{item}"></b>) * count}</section>)
      }
    }
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{rows.join}"]] })
    session.visit '/'
    expect(session.evaluate_script('[...document.querySelectorAll("section")].map((s) => s.offsetHeight)').uniq).to eq([10])
  end

  # …where a float, a box beside one or a flex item is no line of text, and has no more room than there is.
  it 'breaks a row of boxes a unit wider than its room' do
    left, block, flex = 'float: left; ', 'display: flow-root', 'flex: none; '
    rows = {
      "<section style='width: 300px; #{block}'>#{"<b style='#{left}width: 14.29%'></b>" * 7}</section>"                                      => 20,
      "<section style='width: 300px; display: flex; flex-wrap: wrap'>#{"<b style='#{flex}width: 14.29%'></b>" * 7}</section>"                => 20,
      "<section style='width: 100px; #{block}'><b style='#{left}width: 40px'></b><b style='#{block}; width: 60.02px'></b></section>"         => 20,
      "<section style='width: 100px; #{block}'><b style='#{left}width: 40px'></b><b style='float: right; width: 60.02px'></b></section>"     => 20,
      "<section style='width: 100px; #{block}'><b style='#{left}width: 40px'></b><b style='display: table; width: 60.02px'></b></section>"   => 20,
      "<section style='width: 100px; #{block}'><b style='#{left}width: 40px'></b><b style='#{block}; width: 60px'></b></section>"            => 10
    }
    column  = "<section style='height: 100px; display: inline-flex; flex-flow: column wrap'><b style='#{flex}height: 40px; width: 9px'></b><b style='#{flex}height: 60.02px; width: 9px'></b></section>"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>b { height: 10px }</style>#{rows.keys.join}#{column}"]] })
    session.visit '/'
    *heights, last = session.evaluate_script('[...document.querySelectorAll("section")].map((s) => [s.offsetHeight, s.lastChild.offsetLeft - s.offsetLeft])')
    expect(heights.map(&:first)).to eq(rows.values)
    expect(last).to eq([100, 9])
  end

  # Chrome's and Firefox's counts.
  it 'counts the tracks of an auto repeat in units' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div></div>']] })
    session.visit '/'
    counts = session.evaluate_script(<<~JS)
      [[100, 33.34], [100, 33.339], [300, 33.33], [300, 25.004], [99.99, 50.01], [333, 33.34], [1000, 33.34]].map(([room, track]) => {
        const grid = document.querySelector('div');
        return ['float: none; width', 'float: left; min-width'].map((size) => {
          grid.style.cssText = `display: grid; ${size}: ${room}px; grid-template-columns: repeat(auto-fill, ${track}px)`;
          return getComputedStyle(grid).gridTemplateColumns.split(' ').length;
        });
      })
    JS
    expect(counts).to eq([[3, 3], [3, 3], [9, 9], [12, 12], [1, 2], [9, 10], [30, 30]])
  end

  # (…Firefox's, as the text has it: Chrome has one fewer, dropping what of a track is less than a 64th of one.)
  it 'has as many tracks as reach a minimum size' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div></div>']] })
    session.visit '/'
    counts = session.evaluate_script(<<~JS)
      [[1010, 1000, 0], [201, 100, 0], [200, 100, 0], [321, 100, 10], [320, 100, 10]].map(([size, track, gap]) => {
        const grid = document.querySelector('div');
        grid.style.cssText = `display: grid; min-height: ${size}px; gap: ${gap}px; grid-template-rows: repeat(auto-fill, ${track}px)`;
        return getComputedStyle(grid).gridTemplateRows.split(' ').length;
      })
    JS
    expect(counts).to eq([2, 3, 2, 4, 3])
  end

  it 'keeps the items of a wrapping flex container in it, and its floats' do
    expect(grown('display: flex; flex-wrap: wrap', 'box.style.width = `${box.getBoundingClientRect().width}px`;')).to eq(0)
    expect(grown('overflow: hidden', <<~JS)).to eq(0)
      for (const word of box.children) word.style.float = 'left';
      box.style.width = `${[...box.children].reduce((sum, word) => sum + word.getBoundingClientRect().width, 0)}px`;
    JS
  end

  # (…what the sums a box came by left past its last digit is no part of its place: WPT css-flexbox `*-rounding.html`)
  it 'ends the last item of a line spread to its box where that ends' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><div id=f style='display: flex; flex-wrap: wrap; width: 10px; align-content: space-between'>#{'<div style="width: 10px; min-height: 5px"></div>' * 8}</div>"]] })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([])
      ['space-between', 'stretch'].flatMap((spread) => {
        f.style.alignContent = spread;
        return Array.from({length: 10}, (_, i) => `${40 + i / 10}px`).filter((height) => {
          f.style.height = height;
          return f.lastChild.getBoundingClientRect().bottom !== f.getBoundingClientRect().bottom;
        });
      })
    JS
  end

  it 'tells an intersection observer of the box a script reads' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id=b style="margin: 7.7px 0 0 33.33px; width: 77.7px; height: 10.1px"></div>']] })
    session.visit '/'
    expect(session.evaluate_async_script(<<~JS)).to eq([true, true])
      new IntersectionObserver(([entry]) => {
        const box = JSON.stringify(b.getBoundingClientRect());
        arguments[0]([entry.boundingClientRect, entry.intersectionRect].map((rect) => JSON.stringify(rect) === box));
      }).observe(b);
    JS
  end

  # (…wherever it is, and found from its corner on)
  it 'leaves a box of whole pixels as wide as it is declared' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><div id=b style="position: absolute; height: 9px"></div>']] })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([])
      Array.from({length: 399}, (_, i) => i + 1).filter((width) => {
        b.style.left = `${(width * 0.37).toFixed(2)}px`;
        b.style.width = `${width}px`;
        const box = b.getBoundingClientRect();
        return box.width !== width || b.getClientRects()[0].width !== width || document.elementFromPoint(box.x, box.y) !== b;
      })
    JS
  end
end
