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

  it 'keeps the items of a wrapping flex container in it, and its floats' do
    expect(grown('display: flex; flex-wrap: wrap', 'box.style.width = `${box.getBoundingClientRect().width}px`;')).to eq(0)
    expect(grown('overflow: hidden', <<~JS)).to eq(0)
      for (const word of box.children) word.style.float = 'left';
      box.style.width = `${[...box.children].reduce((sum, word) => sum + word.getBoundingClientRect().width, 0)}px`;
    JS
  end
end
