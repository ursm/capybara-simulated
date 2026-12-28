# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# Where the text a control shows is painted: beside a number field's spinner, and with its emphasis marks (CSS Text
# Decoration 4 §3), a file input's and a date's too. The figures are Chrome 159's and Firefox 162's of the same page, within
# 2px, but where a comment gives them apart.
RSpec.describe "a control's text" do
  def page(body)
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>
        body { margin: 0; background: #fff; }
        input { position: absolute; left: 0; top: 0; box-sizing: border-box; font: 20px "Noto Sans CJK JP"; border: 1px solid #ddd; margin: 0; padding: 1px; color: #000; background: #fff; }
      </style>#{body}
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
  end

  def screenshot(session)
    path = File.join(Dir.tmpdir, "csim-control-#{Process.pid}-#{rand(1 << 32)}.png")
    session.driver.save_screenshot path
    Raster.read(path)
  ensure
    File.delete(path) if path && File.exist?(path)
  end

  # The first and the last column of an `<input>` of `attributes` there is ink in.
  def across(attributes, style = '', rows = 0...33)
    screenshot(page(%(<input #{attributes} style="width: 104px; #{style}">))).ink_columns(rows.begin, rows.end).minmax
  end

  # (…15px of it in Chrome, 18 in Firefox)
  it "keeps a number field's text off its spinner, at whichever end of the line that is" do
    aligned = 'text-align: right'
    expect(across('value=12', aligned)).to eq([82, 100])
    expect(across('type=number value=12', aligned)).to eq([67, 85])
    expect(across('type=number value=12 readonly', aligned)).to eq([67, 85])
    expect(across('type=number value=12', "#{aligned}; appearance: none")).to eq([67, 85])
    expect(across('type=number value=1234567890123').last).to be_between(83, 86)
    expect(across('type=number value=12 dir=rtl')).to eq([82, 100])
    expect(across('type=number value=12 dir=rtl', 'text-align: left')).to eq([19, 37])
    expect(across('type=number value=12', "#{aligned}; writing-mode: vertical-rl; width: 33px; height: 80px", 65...80)).to eq([nil, nil])
  end

  # (…so asked to have none: Firefox's. Chrome leaves the room empty)
  it 'leaves a number field of appearance: textfield no room for a spinner' do
    expect(across('type=number value=12', 'text-align: right; appearance: textfield')).to eq([82, 100])
  end

  # (…what pages say to have none in either, each engine reading its own half of it: Chrome's of its pseudo-element, which Firefox
  # doesn't know)
  it 'leaves a number field whose spin button is hidden no room for it' do
    field = 'type=number value=12 style="width: 104px; text-align: right"'
    ends  = ->(session) { screenshot(session).ink_columns(0, 33).minmax }

    [
      'input::-webkit-inner-spin-button, input::-webkit-outer-spin-button { -webkit-appearance: none; margin: 0 } input { -moz-appearance: textfield }',
      'input::-webkit-inner-spin-button { display: none }'
    ].each do |css|
      expect(ends.(page("<style>#{css}</style><input #{field}>"))).to eq([82, 100]), css
    end
    expect(ends.(page("<style>input::-webkit-inner-spin-button { width: 40px }</style><input #{field}>"))).to eq([67, 85])

    session = page("<style>.bare::-webkit-inner-spin-button { appearance: none }</style><input #{field}>")
    expect(ends.(session)).to eq([67, 85])
    session.execute_script("document.querySelector('input').className = 'bare'")
    expect(ends.(session)).to eq([82, 100])
  end

  # (Chrome's; Firefox's arrow has 4px more)
  it "keeps a drop-down's text off its arrow, at the end of its line" do
    select = ->(style) { screenshot(page(%(<select style="position: absolute; left: 0; top: 0; width: 100px; font: 20px Arial; #{style}"><option>ab</select>))).ink_columns(5, 18).select {|x| x.between?(2, 83) }.minmax }
    expect(select.('text-align: right')).to eq([62, 81])
    expect(select.('text-align-last: right')).to eq([62, 81])
    expect(select.('direction: rtl; text-align: right').last).to be > 70
  end

  # The heights without marks are Chrome's. With them, Firefox's of the file inputs are both 40, and 38.5 of the date; Chrome's 49, 43
  # and 49, which leave the marks over the line of a control their room twice.
  it "draws the emphasis marks of a file input's button and its text, and of a date" do
    controls = ['type=file', 'type=file style="text-emphasis: dot"', 'type=file style="text-emphasis: dot; text-emphasis-position: under"', 'type=date', 'type=date style="text-emphasis: dot"']
    session  = page(controls.map {|attributes| "<input #{attributes}>" }.join)
    expect(session.evaluate_script("[...document.querySelectorAll('input')].map(input => input.offsetHeight)")).to eq([35, 40, 44, 35, 37])

    red = ->(attributes) {
      image = screenshot(page(%(<input #{attributes} style="width: 300px; text-emphasis: dot red">)))
      (0...300).to_a.product((0...49).to_a).select {|x, y| image[x, y].then {|r, g, b| r > 200 && g < 120 && b < 120 } }.transpose.map(&:minmax)
    }
    # (…across as Chrome's, and down as Firefox's of the file input, within 2px: over a text whose letters begin at 13)
    expect(red.('type=file')).to match([[be_within(2).of(16), be_within(2).of(254)], [be_within(2).of(5), be_within(2).of(7)]])
    expect(red.('type=date value=2020-01-02')).to match([[be_within(2).of(8), be_within(2).of(106)], all(be < 10)])
  end
end
