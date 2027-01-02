# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# `flex-wrap: balance` and `flex-line-count` (css-flexbox-2 §5.2, §9.3; ext/csim_native/src/layout/flex_lines.rs): as many
# lines as `wrap` breaks the items into, or as many as the count asks where that is more, each as near as can be to the
# others' length. Every figure is Chrome 159's (Firefox 162 has neither).
RSpec.describe 'balanced flex lines' do
  items = ->(*sizes) { sizes.map {|size| %(<div class="m" style="flex:0 0 #{size}px;height:10px"></div>) }.join }
  flex  = ->(style, content) { %(<div class="m" style="display:flex;#{style}">#{content}</div>) }

  it 'evens out the lines a row wraps into, and no more of them' do
    expect_boxes(
      flex['width:100px;flex-wrap:balance', items[30, 30, 30, 30]] =>
        [[0, 0, 100, 20], [0, 0, 30, 10], [30, 0, 30, 10], [0, 10, 30, 10], [30, 10, 30, 10]],
      flex['width:100px;flex-wrap:balance', items[90, 20, 20, 20]] =>
        [[0, 0, 100, 20], [0, 0, 90, 10], [0, 10, 20, 10], [20, 10, 20, 10], [40, 10, 20, 10]],
      flex['width:100px;flex-wrap:balance', items[30, 30, 30]] =>
        [[0, 0, 100, 10], [0, 0, 30, 10], [30, 0, 30, 10], [60, 0, 30, 10]],
      flex['width:100px;flex-wrap:balance;gap:10px', items[45, 45, 0, 45]] =>
        [[0, 0, 100, 30], [0, 0, 45, 10], [55, 0, 45, 10], [0, 20, 0, 10], [10, 20, 45, 10]],
      # (…each line then flexed as any, and stacked back to front)
      flex['width:100px;flex-wrap:balance', '<div class="m" style="flex:1 0 30px;height:10px"></div>' * 5] =>
        [[0, 0, 100, 20], [0, 0, 33, 10], [33, 0, 33, 10], [67, 0, 33, 10], [0, 10, 50, 10], [50, 10, 50, 10]],
      flex['width:100px;flex-wrap:wrap-reverse balance', items[30, 30, 30, 30]] =>
        [[0, 0, 100, 20], [0, 10, 30, 10], [30, 10, 30, 10], [0, 0, 30, 10], [30, 0, 30, 10]]
    )
  end

  it 'breaks into at least as many lines as are asked for, and is as wide as the longest of them' do
    expect_boxes(
      flex['width:100px;flex-wrap:wrap balance;flex-line-count:3', items[30, 30, 30, 30]] =>
        [[0, 0, 100, 30], [0, 0, 30, 10], [30, 0, 30, 10], [0, 10, 30, 10], [0, 20, 30, 10]],
      flex['width:max-content;flex-wrap:balance;flex-line-count:2', items[50, 50, 50]] =>
        [[0, 0, 100, 20], [0, 0, 50, 10], [50, 0, 50, 10], [0, 10, 50, 10]]
    )
  end

  it 'evens out the columns of a column' do
    expect_boxes(
      flex['flex-direction:column;width:200px;flex-wrap:balance;flex-line-count:2', '<div class="m" style="height:10px"></div>' * 3] =>
        [[0, 0, 200, 20], [0, 0, 100, 10], [0, 10, 100, 10], [100, 0, 100, 10]],
      flex['flex-direction:column;width:200px;height:30px;flex-wrap:balance', '<div class="m" style="height:10px;flex:none"></div>' * 4] =>
        [[0, 0, 200, 30], [0, 0, 100, 10], [0, 10, 100, 10], [100, 0, 100, 10], [100, 10, 100, 10]]
    )
  end

  it 'is written in `flex-flow`, and computed without the `wrap` it means' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><div id=f style="flex-flow: balance wrap column; flex-line-count: 2"></div>']] })
    session.visit '/'
    expect(session.evaluate_script('[f.style.flexFlow, f.style.flexWrap, getComputedStyle(f).flexWrap, getComputedStyle(f).flexLineCount]')).to eq(['column balance', 'balance', 'balance', '2'])
  end

  # css-flexbox-2 §6.1: the count "changes the available space in the cross axis for flex items", "the only effect
  # flex-line-count has on non-balance flexboxes", and "has no effect" on a single line. (…Chrome has it on a balanced one alone)
  it 'shares a wrapping column out among as many lines as asked for, and no single line' do
    column = 'flex-direction:column;align-items:start;font-size:0;line-height:0;width:180px;height:100px;flex-line-count:3;flex-wrap:'
    text   = %(<div class="m">#{['<i style="display:inline-block;width:40px;height:10px;vertical-align:top"></i>'] * 2 * ' '}</div>)
    expect_boxes(
      flex["#{column}wrap", text]   => [[0, 0, 180, 100], [0, 0, 60, 20]],
      flex["#{column}nowrap", text] => [[0, 0, 180, 100], [0, 0, 80, 10]]
    )
  end
end
