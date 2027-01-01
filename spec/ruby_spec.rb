# frozen_string_literal: true
# What a page and a test see of a ruby: what is at a point of it, its text, its carets and its painting. Measured in Chrome 159
# and Firefox 162, which agree where nothing else is said.
require 'capybara/simulated'
require 'rack'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

RSpec.describe 'ruby' do
  def visit(body)
    html    = %(<!doctype html><html><head><meta charset="utf-8"><style>body { margin: 0; font: 20px/40px "Noto Sans CJK JP" }</style></head><body>#{body}</body></html>)
    app     = ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] }
    session = simulated_session(app)
    session.visit '/'
    session
  end

  let(:words) {
    visit(<<~HTML)
      <p id="p">あ<ruby id="r"><rb id="b">漢字</rb><rp>(</rp><rt id="t">かんじ</rt><rp>)</rp></ruby>い</p>
      <p id="q">あ<ruby>漢<rt id="t2">かん</rt>字<rt id="t3">じ</rt></ruby>い</p>
      <p style="ruby-position: under">あ<ruby>漢<rt id="t4">かんじかんじ</rt></ruby>い</p>
      <ruby id="h">か<rt id="ht">か</rt></ruby>
    HTML
  }

  it 'has its annotation at the points over the base' do
    at = words.evaluate_script(<<~JS)
      [['t', 0.5], ['t', 0.1], ['b', 0.6], ['t2', 0.5], ['t3', 0.9], ['t4', 0.95]].map(([id, along]) => {
        const box = document.getElementById(id).getBoundingClientRect(), point = [box.x + box.width * along, box.y + box.height / 2];
        const caret = document.caretPositionFromPoint(...point);
        return [document.elementFromPoint(...point).id, caret.offsetNode.data, caret.offset];
      })
    JS
    expect(at).to eq([['t', 'かんじ', 1], ['t', 'かんじ', 0], ['b', '漢字', 1], ['t2', 'かん', 1], ['t3', 'じ', 1], ['t4', 'かんじかんじ', 6]])
  end

  it 'takes a click on an annotation, and on its base' do
    words.execute_script('window.clicked = []; addEventListener("click", (e) => clicked.push(e.target.id))')
    %w[t t3 r].each {|id| words.find("##{id}").click }
    expect(words.evaluate_script('clicked')).to eq(%w[t t3 b])
  end

  it 'reads as its base and its annotation, without the parentheses' do
    expect(words.evaluate_script('[p, q, h].map((e) => e.innerText)')).to eq(%w[あ漢字かんじい あ漢かん字じい かか])
    expect(words.find('#p').text).to eq('あ漢字かんじい')
    expect(words.all('rt').map(&:text)).to eq(%w[かんじ かん じ かんじかんじ か])
    expect(words).to have_no_css('rp')
  end

  it 'has a caret at the end of a spread annotation past the room there' do
    x = words.evaluate_script(<<~JS)
      [0, 3].map((at) => {
        const range = document.createRange();
        range.setStart(t.firstChild, at);
        return Math.round(range.getClientRects()[0].x);
      })
    JS
    expect(x).to eq([20, 60])
  end

  # Where a screenshot of `body` has ink of each of `colours`: its first and last column, and row.
  def ink(body, *colours)
    image = Dir.mktmpdir {|dir| Raster.read(visit(body).save_screenshot(File.join(dir, 'page.png'))) }
    colours.map {|colour|
      points = (0...120).to_a.product((0...200).to_a).select {|y, x| image[x, y].first(3) == colour }.map(&:reverse)
      points.transpose.map(&:minmax)
    }
  end

  # (Chrome's ink; Firefox takes the blocks of another face.)
  it 'is drawn with its annotation over its base, spread as wide' do
    over, base = ink('<div style="margin-top: 20px">あ<ruby style="color: #00f">██<rt style="color: #f00">███</rt></ruby>', [255, 0, 0], [0, 0, 255])
    expect([over, base]).to eq([[[24, 43], [20, 31]], [[20, 47], [30, 53]]])
  end

  # (…the ruby on the second line in none of it, and the letter in none of the annotation: Chrome and Firefox)
  it "is drawn in its line's ::first-line and ::first-letter" do
    drawn = ->(style) {
      rows = '<ruby><rb>██</rb><rt>█</rt></ruby> <ruby>██<rt>█</rt></ruby>'
      ink(%(<style>div { width: 40px; margin-top: 20px; color: #0f0 } #{style}</style><div>#{rows}</div>), [255, 0, 0], [0, 255, 0])
    }
    line, second = drawn.('div::first-line { color: #f00 }')
    letter, rest = drawn.('div::first-letter { color: #f00 }')

    expect([line, second]).to eq([[[0, 27], [20, 53]], [[0, 27], [60, 93]]])
    expect([letter, rest]).to eq([[[0, 13], [30, 53]], [[0, 27], [20, 93]]])
  end

  it 'computes the size a base and an annotation declare, which size neither' do
    session = visit('<ruby><rb id=b style="width: 50px; height: 20%">x</rb><rt id=t style="width: 3em; font-size: 10px">y</rt></ruby>')
    got = session.evaluate_script('[getComputedStyle(t).width, getComputedStyle(t).height]')
    expect(got).to eq(%w[30px auto])
  end

  it "takes a percentage height in a base of its block's height, which the ruby's boxes have none of" do
    image   = ->(height) { "<i style='display: inline-block; width: 10px; height: #{height}'></i>" }
    session = visit("<div style='height: 100px'><ruby>#{image.('50%')}<rt>x</rt></ruby><ruby><rb>#{image.('20%')}</rb><rt>x</rt></ruby></div>")
    expect(session.evaluate_script('[...document.querySelectorAll("i")].map((i) => i.getBoundingClientRect().height)')).to eq([50, 20])
  end
end
