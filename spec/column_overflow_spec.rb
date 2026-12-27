# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What reaches out of a box broken over columns: drawn and hit column by column, each after the one before, and clipped by the
# piece in its own column (css-break-3 §5; ext/csim_native/src/paint/edges.rs `ClipPieces`, hit_test.rs `by_column`).
#
# Two columns of 90px, 20px apart and 60px tall, a cell of a map 10px of the page: which of the boxes `#c`, `#n` in it and
# `#r` in those a point hits, and whose colour it is painted. Chrome 159's and Firefox's alike, but where noted (measured
# 2026-12-27).
RSpec.describe 'what overflows a box in columns' do
  let(:blank) { '<b></b>' }

  # The map of `body` by its hits and by its pixels, blank cells past the last box in a row left out.
  def maps(body)
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>
        body { margin: 0 }
        #m { columns: 2; column-gap: 20px; width: 200px; height: 60px; column-fill: auto }
        #c { background: #ddd } #n { background: lime } #r { height: 20px; background: red }
        b { display: block; height: 20px; width: 40px; pointer-events: none }
      </style>
      <div id=m>#{body}</div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    image = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    hits    = session.evaluate_script(<<~JS)
      Array.from({length: 6}, (_, y) => Array.from({length: 33}, (_, x) => {
        const id = document.elementFromPoint(x * 10 + 5, y * 10 + 5)?.id;
        return 'cnr'.includes(id || '-') ? id : '.';
      }).join(''))
    JS
    colours = {[221, 221, 221] => 'c', [0, 255, 0] => 'n', [255, 0, 0] => 'r', [255, 255, 255] => '.'}
    painted = Array.new(6) {|y| Array.new(33) {|x| colours.fetch(image[x * 10 + 5, y * 10 + 5].first(3), '?') }.join }
    [hits, painted].map {|rows| rows.map {|row| row.sub(/\.+\z/, '') } }
  end

  def expect_map(body, *rows)
    expect(maps(body)).to eq([rows, rows])
  end

  it 'is under what is in the next column' do
    expect_map(
      %(<div id=c>#{blank}<div id=r style='width:300px'></div>#{blank * 4}</div>),
      *['ccccccccc..ccccccccc'] * 2, *['rrrrrrrrrrrcccccccccrrrrrrrrrr'] * 2, *['ccccccccc..ccccccccc'] * 2
    )

    expect_map(
      %(<div id=c><div id=n style='margin:0 10px'>#{blank}<div id=r style='width:300px'></div>#{blank * 4}</div></div>),
      *['cnnnnnnnc..cnnnnnnnc'] * 2, *['crrrrrrrrrrcnnnnnnncrrrrrrrrrrr'] * 2, *['cnnnnnnnc..cnnnnnnnc'] * 2
    )

    expect_map(
      %(<div id=c style='float:left;width:90px'><div id=r style='width:300px'></div>#{blank * 5}</div>),
      *['rrrrrrrrrrrcccccccccrrrrrrrrrr'] * 2, *['ccccccccc..ccccccccc'] * 4
    )

    expect_map(
      %(<div id=c>#{blank * 4}<div id=r style='width:150px;margin-left:-110px'></div>#{blank}</div>),
      *['ccccccccc..ccccccccc'] * 2, *['rrrrrrrrrrrrrrrccccc'] * 2, *['ccccccccc..ccccccccc'] * 2
    )
  end

  it 'is clipped by the piece in its own column' do
    expect_map(
      %(<div id=c style='overflow:clip'>#{blank}<div id=r style='position:relative;left:80px'></div>#{blank * 3}</div>),
      *['ccccccccc..ccccccccc'] * 2, *['ccccccccr..ccccccccc'] * 2, *['ccccccccc'] * 2
    )

    expect_map(
      %(<div id=c style='overflow:clip'>#{blank * 4}<div id=r style='width:300px;margin-left:-150px'></div></div>),
      *['ccccccccc..ccccccccc'] * 2, *['ccccccccc..rrrrrrrrr'] * 2, *['ccccccccc'] * 2
    )

    expect_map(
      %(<div id=c style='overflow-x:clip;position:relative'>#{blank}<div id=r style='position:absolute;left:0;width:300px'></div>#{blank * 4}</div>),
      *['ccccccccc..ccccccccc'] * 2, *['rrrrrrrrr..ccccccccc'] * 2, *['ccccccccc'] * 2
    )

    expect_map(
      %(<div id=c style='direction:rtl;overflow:clip'>#{blank * 4}<div id=r style='width:300px;margin-right:-150px'></div></div>),
      *['ccccccccc..ccccccccc'] * 2, *['ccccccccc..rrrrrrrrr'] * 2, *['ccccccccc'] * 2
    )

    expect_map(
      %(<div id=c style='overflow-y:clip'>#{blank}<div id=r style='width:300px'></div>#{blank * 4}</div>),
      *['ccccccccc..ccccccccc'] * 2, *['rrrrrrrrrrrcccccccccrrrrrrrrrr'] * 2, *['ccccccccc..ccccccccc'] * 2
    )
  end

  # (…though it ends nearer the end of the next one)
  it 'is clipped by the piece it starts in, amid a line too' do
    line = ->(content) { "<div style='height:20px;padding-left:40px;line-height:20px;white-space:nowrap;pointer-events:none'>#{content}</div>" }
    expect_map(
      %(<div id=c style='overflow:clip'>#{line.('') * 3}#{line.('<span id=r style="padding-left:130px;font-size:20px;pointer-events:auto"></span>')}#{line.('') * 5}</div>),
      *['ccccccccc..ccccrrrrr..ccccccccc'] * 2, *['ccccccccc..ccccccccc..ccccccccc'] * 4
    )
  end

  it 'goes on in the columns past the end of a box that clips it in one axis alone, clipped there where the next piece would be' do
    expect_map(
      %(<div id=c style='overflow-x:clip;position:relative;height:90px'><div id=r style='position:absolute;top:70px;width:30px;height:100px'></div></div>),
      'ccccccccc..ccccccccc..rrr', *['ccccccccc..rrrcccccc..rrr'] * 2, *['ccccccccc..rrr........rrr'] * 2, 'ccccccccc..rrr'
    )

    # (…Firefox; Chrome, which clips it so in a box broken over columns, does not in one in a single piece)
    expect_map(
      %(<div id=c style='overflow-x:clip;position:relative;height:40px'><div id=r style='position:absolute;top:10px;left:-10px;width:30px;height:170px'></div></div>),
      'ccccccccc..rr.........rr', *['rrccccccc..rr.........rr'] * 3, *['rr.........rr.........rr'] * 2
    )
  end
end
