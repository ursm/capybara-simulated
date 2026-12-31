# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `moveBefore()` of a `<link>` whose sheet has loaded keeps the sheet, in its new place in the cascade: the same object, asked
# for no more, with no second `load` (WPT dom/nodes/moveBefore/stylesheet-cascade-order.html; Chrome 159. Firefox 162 makes
# another at once and fires `load` again; HTML names no moving step for one). An insertion obtains it again, and a `<style>`
# moved has another sheet, in both.
RSpec.describe 'a style sheet whose owner is moved' do
  let(:hits) { [] }
  let(:session) {
    html = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>window.loads = 0</script>
      <link id=blue rel=stylesheet href="/blue.css" onload="loads++"><link id=purple rel=stylesheet href="/purple.css">
      <style id=s>p { top: 1px }</style><style id=s2>p { top: 2px }</style><p id=p>x</p>
      <script>window.colour = () => getComputedStyle(p).color;</script>
    HTML
    simulated_session(lambda {|env|
      hits << env['PATH_INFO']
      next [200, {'content-type' => 'text/html'}, [html]] if env['PATH_INFO'] == '/'

      [200, {'content-type' => 'text/css', 'cache-control' => 'no-store'}, ["p { color: #{env['PATH_INFO'][/\w+/]} }"]]
    }).tap {|s| s.visit '/' }
  }

  it "is a link's own still, in its new place" do
    got = session.evaluate_script(<<~JS)
      (() => {
        const sheet = blue.sheet, before = [colour(), loads];
        document.head.moveBefore(blue, purple.nextSibling);
        return [...before, colour(), blue.sheet === sheet, [...document.styleSheets].map((s) => s.ownerNode.id)];
      })()
    JS
    expect(got).to eq(['rgb(128, 0, 128)', 1, 'rgb(0, 0, 255)', true, %w[purple blue s s2]])
    expect(session.evaluate_async_script('setTimeout(() => arguments[0]([colour(), loads]), 100)')).to eq(['rgb(0, 0, 255)', 1])
    expect(hits.count('/blue.css')).to eq(1)
  end

  it 'is another where the owner is a style element' do
    got = session.evaluate_script(<<~JS)
      (() => { const sheet = s.sheet; document.head.moveBefore(s, null); return [getComputedStyle(p).top, s.sheet === sheet]; })()
    JS
    expect(got).to eq(['1px', false])
  end
end
