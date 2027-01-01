# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The colours of links (HTML §15.3.2 and §15.3.4): the system colours CSS Color names them by, and a body's `link` and
# `alink` in their place, below any rule of the page's. (Chrome 159 and Firefox 162, 2027-01-01: the pressed link's
# ActiveText `rgb(238, 0, 0)`, the body's `link` on a link in its document and in a shadow tree of it.)
RSpec.describe 'Link colours' do
  let(:session) do
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><style>#red { color: rgb(200, 0, 0) }</style><body>
        <a id=a href=#x>a</a> <a id=red href=#x>red</a> <a id=none>none</a>
        <div id=host><template shadowrootmode=open><a id=inner href=#x>inner</a></template></div>
      HTML
    })
  end

  before { session.visit '/' }

  def color_of(expression) = session.evaluate_script("getComputedStyle(#{expression}).color")

  def color_pressed
    session.execute_script("a.addEventListener('mousedown', () => { a.title = getComputedStyle(a).color; }, {once: true})")
    session.find('#a').click
    session.find('#a')[:title]
  end

  it 'are the system colours' do
    expect(color_of('a')).to eq('rgb(0, 0, 238)')
    expect(color_pressed).to eq('rgb(238, 0, 0)')
  end

  it "are the body's" do
    session.execute_script("document.body.setAttribute('link', '#010203'); document.body.setAttribute('alink', 'chucknorris')")
    expect(%w[a red none host.shadowRoot.firstChild].map {|e| color_of(e) }).to eq(
      ['rgb(1, 2, 3)', 'rgb(200, 0, 0)', 'rgb(0, 0, 0)', 'rgb(1, 2, 3)']
    )
    expect(color_pressed).to eq('rgb(192, 0, 0)')
    session.execute_script("document.body.link = 'lime'")
    expect(color_of('a')).to eq('rgb(0, 255, 0)')
  end
end
