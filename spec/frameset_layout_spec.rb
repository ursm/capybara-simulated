# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `<frameset>`'s grid (HTML §15.6; ext/csim_native/src/framesets.rs). The figures are the ones Chrome 159 and Firefox
# 161 both have in a viewport of 500x300, where the example does not say otherwise.
RSpec.describe '<frameset> layout' do
  let(:pages) { {} }
  let(:session) {
    Capybara.register_driver(:sim_frameset) {|a| Capybara::Simulated::Driver.new(a, viewport: [500, 300]) }
    simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{pages.fetch(env['PATH_INFO'], '<p>kid')}"]]
    }, mode: :sim_frameset)
  }

  # The border boxes of the page's frames, and of the framesets in its own, in tree order.
  def boxes(html)
    pages['/'] = html
    session.visit '/'
    session.evaluate_script(<<~JS)
      [...document.querySelectorAll('frame, frameset frameset')].map((e) => {
        const r = e.getBoundingClientRect();
        return [r.x, r.y, r.width, r.height].map(Math.round);
      })
    JS
  end
  # …of one of `cols` alone, borderless: where each of its columns starts, and its width.
  def columns(cols, attributes = 'border=0')
    count = cols.chomp(',').count(',') + 1
    boxes(%(<frameset cols="#{cols}" #{attributes}>#{'<frame>' * count}</frameset>)).map {|x, _, w, _| [x, w] }
  end

  it 'splits the viewport up into its columns and rows, row by row, a border between them' do
    expect(boxes('<frameset cols="50%,50%" rows="100,*"><frame><frame><frame><frame></frameset>')).to eq([
      [0, 0, 247, 100], [253, 0, 247, 100],
      [0, 106, 247, 194], [253, 106, 247, 194]
    ])
    expect(session.evaluate_script('[document.body.localName, document.body.offsetWidth, document.body.offsetHeight]')).to eq(['frameset', 500, 300])
  end

  it 'sizes its columns: absolute ones, percentages, and the relative ones out of what they leave' do
    expect(columns('100,*')).to eq([[0, 100], [100, 400]])
    expect(columns(' 100 , 50 % , * ')).to eq([[0, 100], [100, 250], [350, 150]])
    expect(columns('25%,*,2*', '')).to eq([[0, 122], [128, 122], [256, 244]])
    expect(columns('0*,*')).to eq([[0, 250], [250, 250]]) # (…Firefox so in quirks mode alone)
    expect(columns('*,2*,4*')).to eq([[0, 71], [71, 143], [214, 286]]) # (…Chrome in whole px: 71, 142, 287)
    expect(columns('100,*,')).to eq([[0, 100], [100, 400]])
    expect(columns('x,*')).to eq([[0, 0], [0, 500]])
  end

  it 'scales absolute ones and percentages that ask for more room than there is' do
    expect(columns('300,600')).to eq([[0, 167], [167, 333]])
    expect(columns('400,50%,*')).to eq([[0, 400], [400, 100], [500, 0]])
    expect(columns('30%,90%,*')).to eq([[0, 125], [125, 375], [500, 0]])
  end

  # …where HTML's algorithm leaves the rest of the surface to nothing.
  it 'fills the surface with them where they ask for less and none is relative' do
    expect(columns('10%,30%')).to eq([[0, 125], [125, 375]])
    expect(columns('100,200')).to eq([[0, 167], [167, 333]])
    expect(columns('100,20%,20%', '')).to eq([[0, 100], [106, 194], [306, 194]])
  end

  it 'takes its border from `border` and `frameborder`, its own or the frameset\'s it is in' do
    second = ->(attributes) { columns('100,*', attributes).last.first }
    expect(second.('')).to eq(106)
    expect(second.('border=12')).to eq(112)
    expect(second.('border=x')).to eq(100)
    expect(second.('frameborder=0 border=9')).to eq(100)
    expect(second.('frameborder=no')).to eq(100)
    expect(second.('frameborder=""')).to eq(106)
    expect(second.('frameborder=1 border=9')).to eq(109)

    nested = lambda {|outer, inner|
      boxes(%(<frameset rows="80,*" #{outer}><frame><frameset cols="150,*" #{inner}><frame><frame></frameset></frameset>))
    }
    expect(nested.('', '')).to eq([[0, 0, 500, 80], [0, 86, 500, 214], [0, 86, 150, 214], [156, 86, 344, 214]])
    expect(nested.('border=2', '').last).to eq([152, 82, 348, 218])
    expect(nested.('frameborder=0', '').last).to eq([150, 80, 350, 220])
    expect(nested.('frameborder=0', 'frameborder=1').last).to eq([150, 80, 350, 220])
    expect(nested.('border=0', 'border=10').last).to eq([160, 80, 340, 220])
  end

  # (…Chrome; Firefox zooms neither)
  it 'zooms its absolute columns and its border' do
    expect(columns('100,*', 'style="zoom: 2"')).to eq([[0, 200], [212, 288]])
  end

  it 'has no rectangle for a frame past its last, and leaves one with no frame empty' do
    expect(boxes('<frameset cols="100,*"><noframes>x</noframes><frame><frame><frame></frameset>')).to eq([[0, 0, 100, 300], [106, 0, 394, 300], [0, 0, 0, 0]])
    expect(boxes('<frameset cols="100,*,100"><frame></frameset>')).to eq([[0, 0, 100, 300]])
    expect(boxes('<frameset><frame><frame></frameset>')).to eq([[0, 0, 500, 300], [0, 0, 0, 0]])
  end

  # …but a frameset's margins, around it, and a frame's own borders, inside its rectangle.
  it 'lays them out whatever CSS declares' do
    expect(boxes(<<~HTML)).to eq([[9, 9, 100, 300], [115, 9, 394, 300]])
      <style>
        frameset { margin: 9px; border: 5px solid; padding: 7px; width: 200px; height: 100px; display: none; position: absolute; left: 40px }
        frame { width: 10px; margin: 4px; display: inline; position: relative; left: 3px; float: right }
        frame:first-child { border: 3px solid; display: none }
      </style>
      <frameset cols="100,*"><frame><frame hidden></frameset>
    HTML
    expect(session.evaluate_script('[frames[0].innerWidth, frames[0].innerHeight, frames[1].innerWidth]')).to eq([94, 294, 394])
    expect(boxes('<html style="writing-mode: vertical-rl"><frameset cols="100,*" style="writing-mode: vertical-rl"><frame style="writing-mode: vertical-lr"><frame></frameset>')).to eq([[0, 0, 100, 300], [106, 0, 394, 300]])
  end

  it 'lays them out again as its attributes, its frames or the viewport change' do
    boxes('<frameset cols="100,*" border=0><frame><frame></frameset>')
    after = ->(script) { session.evaluate_script("(() => { #{script}; return [...document.querySelectorAll('frame')].map((f) => [f.offsetLeft, f.offsetWidth]) })()") }
    expect(after.("document.body.cols = '*,100'")).to eq([[0, 400], [400, 100]])
    expect(after.("document.body.setAttribute('border', '10')")).to eq([[0, 390], [400, 100]])
    expect(after.("document.body.firstElementChild.remove()")).to eq([[0, 390]])
    session.current_window.resize_to 700, 300
    expect(after.('')).to eq([[0, 590]])
  end

  it 'shows no frame outside a frameset' do
    expect(boxes('<div id=d></div><script>d.append(document.createElement("frame"))</script>')).to eq([[8, 8, 0, 0]])
  end

  it 'has its frames navigated by the links in one another' do
    pages['/menu'] = '<a href="/page" target=main>go</a>'
    pages['/page'] = '<h1>page</h1>'
    boxes('<frameset cols="100,*"><frame name=menu src="/menu"><frame name=main src="/start"></frameset>')
    session.within_frame('menu') { session.click_link 'go' }
    session.within_frame('main') { expect(session).to have_css('h1', text: 'page') }
  end
end
