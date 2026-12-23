require 'capybara/simulated'
require_relative 'support/session_teardown'

# `visibility: collapse` on a table's rows, row groups, columns and column groups (CSS 2 §17.5.5, CSS Tables 3 §3.10.1): the
# table is sized with them, and then they and the spacing beside them are taken out of it. Firefox 146's figures, and Chrome
# 158's but where one is said.
RSpec.describe '`visibility: collapse` in a table' do
  def page_of(table)
    html = '<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } table { border-spacing: 4px } td { padding: 0 }' \
           " i { display: block; width: 20px; height: 20px }</style>#{table}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # `[left, top, width, height]` of each box of `selector`.
  def rects(session, selector)
    session.evaluate_script(<<~JS)
      [...document.querySelectorAll('#{selector}')].map(e => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height] })
    JS
  end

  collapsed = 'style="visibility:collapse"'
  cell      = '<td><i></i></td>'

  it 'takes a row out with its spacing' do
    session = page_of("<table><tr>#{cell}</tr><tr #{collapsed}>#{cell}</tr><tr>#{cell}</tr></table>")
    expect(rects(session, 'table')).to eq([[0, 0, 28, 52]])
    expect(rects(session, 'td').values_at(0, 2)).to eq([[4, 4, 20, 20], [4, 28, 20, 20]])
    expect(rects(session, 'td')[1][3]).to eq(0)
  end

  # Chrome leaves the group's one spacing in: 56.
  it 'takes a row group out, whatever its rows say' do
    session = page_of("<table><tr>#{cell}</tr><tbody #{collapsed}><tr style=\"visibility:visible\">#{cell}</tr></tbody><tr>#{cell}</tr></table>")
    expect(rects(session, 'table')).to eq([[0, 0, 28, 52]])
  end

  it 'takes a column out with its spacing' do
    session = page_of("<table><col><col #{collapsed}><col><tr>#{cell * 2}<td><i style=\"width:30px\"></i></td></tr></table>")
    expect(rects(session, 'table')).to eq([[0, 0, 62, 28]])
    expect(rects(session, 'td').values_at(0, 2)).to eq([[4, 4, 20, 20], [28, 4, 30, 20]])
    expect(rects(session, 'td')[1][2]).to eq(0)
    session = page_of("<table><col><colgroup span=2 #{collapsed}></colgroup><tr>#{cell * 3}</tr></table>")
    expect(rects(session, 'table')).to eq([[0, 0, 28, 28]])
  end

  it 'sizes the rest by what is in what is taken out' do
    session = page_of("<table><tr #{collapsed}><td><i style=\"width:150px\"></i></td></tr><tr>#{cell}</tr></table>")
    expect(rects(session, 'table')).to eq([[0, 0, 158, 28]])
  end

  # Chrome shows all of the cell's content.
  it 'cuts a cell that spans it to what is left' do
    rows    = "<tr><td rowspan=2><i style=\"height:40px\"></i></td>#{cell}</tr><tr #{collapsed}>#{cell}</tr>"
    session = page_of("<table style=\"border-spacing:0\">#{rows}</table>")
    expect(rects(session, 'table')).to eq([[0, 0, 40, 20]])
    expect(rects(session, 'td')[0]).to eq([0, 0, 20, 20])
    expect(session.evaluate_script('[18, 22].map(y => document.elementFromPoint(5, y).localName)')).to eq(%w[i html])
  end

  it 'leaves nothing of a cell that starts in it' do
    session = page_of("<table><tr #{collapsed}><td rowspan=3><i></i></td>#{cell}</tr><tr>#{cell}</tr><tr>#{cell}</tr></table>")
    expect(rects(session, 'td').map(&:last)).to eq([0, 0, 20, 20])
  end

  # …though what is around the table goes by the size it had with them: the next item of a flex container (in a row Chrome's
  # table is as wide as that, 52 and 200; in a column, 90 tall), and the inset of a box out of flow (Chrome: 52 wide).
  it 'leaves the place of the table in a flex container as large as it was' do
    columns = "<col><col #{collapsed}><tr>#{cell * 2}</tr></table>"
    rows    = "<tr>#{cell}</tr><tr #{collapsed}>#{cell}</tr></table>"
    boxes   = ->(style, table) { rects(page_of("<div style=\"display:flex;#{style}\">#{table}<p style=\"margin:0;height:60px\"></p></div>"), 'table, p') }
    expect(boxes.('', "<table>#{columns}")).to eq([[0, 0, 28, 60], [52, 0, 0, 60]])
    expect(boxes.('align-items:start', "<table style=\"width:200px\">#{columns}")).to eq([[0, 0, 102, 28], [200, 0, 0, 60]])
    # (…which is the columns' where they are wider than the table asks to be)
    expect(boxes.('align-items:start', "<table style=\"width:40px\">#{columns}")).to eq([[0, 0, 28, 28], [52, 0, 0, 60]])
    expect(boxes.('justify-content:center;width:252px', "<table>#{columns}")).to eq([[100, 0, 28, 60], [152, 0, 0, 60]])
    expect(boxes.('flex-direction:column;width:28px', "<table style=\"height:90px\">#{rows}")).to eq([[0, 0, 28, 47], [0, 90, 28, 60]])
  end

  it 'puts a table out of flow where it would be with them' do
    ['', 'width:40px'].each do |width|
      session = page_of("<table style=\"position:absolute;right:10px;#{width}\"><col><col #{collapsed}><tr>#{cell * 2}</tr></table>")
      room    = session.evaluate_script('document.documentElement.clientWidth')
      expect(rects(session, 'table')).to eq([[room - 62, 0, 28, 28]])
    end
  end

  # (Chrome's table out of flow is 52 tall; a row taken out is no part of the place, in either.)
  it 'leaves the place of a vertical table as tall as its columns were' do
    columns = "<col><col #{collapsed}><tr>#{cell * 2}</tr></table>"
    session = page_of("<div style=\"position:relative;height:200px\"><table style=\"position:absolute;bottom:0;writing-mode:vertical-lr\">#{columns}</div>")
    expect(rects(session, 'table')).to eq([[0, 148, 28, 28]])
    session = page_of("<div style=\"display:grid\"><table style=\"writing-mode:vertical-lr;height:90px\">#{columns}</div>")
    expect(rects(session, 'div, table').map {|r| r[3] }).to eq([90, 47])
    session = page_of("<div style=\"position:relative;width:300px\"><table style=\"position:absolute;right:0;width:150px;writing-mode:vertical-lr\"><tr>#{cell}</tr><tr #{collapsed}>#{cell}</tr></table></div>")
    expect(rects(session, 'table')).to eq([[223, 0, 77, 28]])
  end
  # …down a flex row too (where Chrome goes by what is left of it: 46).
  it 'leaves the place of a vertical table in a flex row' do
    placed = %w[margin:auto align-self:center].map {|style|
      table = "<table style=\"writing-mode:vertical-lr;#{style}\"><col><col #{collapsed}><tr>#{cell * 2}</tr></table>"
      rects(page_of("<div style=\"display:flex;height:120px\">#{table}</div>"), 'table')[0].values_at(1, 3)
    }
    expect(placed).to eq([[34, 28]] * 2)
  end

  # (Chrome in a flex container and out of flow; in a block it is as wide as what is left.)
  it 'leaves its caption across the columns taken out' do
    table = ->(dir) { "<table dir=#{dir}><caption>c</caption><col><col #{collapsed}><tr>#{cell * 2}</tr></table>" }
    ltr   = page_of("<div style=\"display:flex\">#{table.('ltr')}</div>")
    expect(rects(ltr, 'table, caption').map {|r| r[2] }).to eq([52, 52])
    rtl = page_of("<div style=\"display:flex\">#{table.('rtl')}</div>")
    expect(rects(rtl, 'td')[0][0]).to eq(28)
  end

  # A row taken out is no room a break in columns is put in: Firefox's table is in one column whatever its rows, and Chrome's
  # shows such a row there; without it both of Chrome's columns are as tall as this one.
  it 'breaks a table in columns as one without the row' do
    heights = ["<tr #{collapsed}>#{cell}</tr>", ''].map {|row|
      page_of("<div style=\"columns:2\"><table><tr>#{cell}</tr><tr>#{cell}</tr>#{row}</table><p style=\"margin:0\">n</p></div>").evaluate_script("document.querySelector('div').offsetHeight")
    }
    expect(heights.uniq.size).to eq(1)
  end

  it 'lets a row back in' do
    session = page_of("<table><tr id=\"r\">#{cell}</tr><tr>#{cell}</tr></table>")
    heights = %w[visible collapse visible].map {|v|
      session.evaluate_script("(r.style.visibility = '#{v}', document.querySelector('table').offsetHeight)")
    }
    expect(heights).to eq([52, 28, 52])
  end
end
