# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A pointer on an `<iframe>` is on what its document has there, of whatever origin: a click of the element, as WebDriver
# aims one at its centre, clicks in the frame (Chrome 159 and Firefox 162, their WebDriver's element click, 2026-12-27).
RSpec.describe 'a click on an <iframe>', :every_host_local do
  let(:pages) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      log = <<~HTML
        <!doctype html><meta charset="utf-8"><style>body { margin: 0 }</style><script>
          const L = (s) => top.postMessage(s, '*');
          function logs(name) {
            for (const type of ['pointerover', 'pointermove', 'mouseover', 'mousemove', 'mousedown', 'mouseup', 'click']) {
              addEventListener(type, (e) => { L(name + ':' + type + ':' + (e.target.id || e.target.nodeName || 'window')); }, true);
            }
          }
          if (top === window) { window.log = []; addEventListener('message', (e) => log.push(e.data)); }
        </script>
      HTML
      [200, {'content-type' => 'text/html'}, [log + pages.fetch(env['PATH_INFO'], env['PATH_INFO'])]]
    })
  }

  def log = session.evaluate_script('log')

  def logs(name) = "<script>logs('#{name}')</script>"

  def click_frame(**options)
    session.visit '/'
    session.execute_script("document.getElementById('i')?.focus(); setTimeout(() => { log.length = 0; }, 0)")
    session.find('#frame').click(**options)
  end

  let(:link) { '<a id="a" href="#z" style="position: absolute; inset: 0">x</a>' }

  ['', 'http://other.example'].each do |origin|
    it "is one in its document#{', of another origin' unless origin.empty?}" do
      pages['/']  = "#{logs('p')}<input id=\"i\"><iframe id=\"frame\" src=\"#{origin}/f\" style=\"padding: 7px; border: 5px solid\"></iframe>"
      pages['/f'] = "#{logs('f')}#{link}"
      click_frame
      expect(log).to eq(
        %w[
          p:pointerover:frame p:mouseover:frame f:pointerover:a f:mouseover:a f:pointermove:a f:mousemove:a
          f:mousedown:a f:mouseup:a f:click:a
        ]
      )
      expect(session.evaluate_script('document.activeElement.id')).to eq('frame')
    end
  end

  it 'is at its point in the viewport of the frame, and of a frame in that' do
    pages['/']  = '<iframe id="frame" src="/f" style="padding: 7px; border: 5px solid"></iframe>'
    pages['/f'] = '<iframe src="/g" style="margin: 10px 0 0 20px; border: 0; width: 200px; height: 100px"></iframe>'
    pages['/g'] = '<script>onclick = (e) => L(e.clientX + "," + e.clientY)</script>'
    click_frame
    expect(log).to eq(['130,65'])
  end

  it 'is at the point its transform and its zoom put there' do
    pages['/f'] = '<script>onclick = (e) => L(e.clientX + "," + e.clientY)</script>'
    ['transform: rotate(90deg)', 'transform: scale(.5)', 'zoom: 2'].each do |style|
      pages['/'] = "<iframe id=\"frame\" src=\"/f\" style=\"margin: 100px; border: 0; width: 300px; height: 150px; #{style}\"></iframe>"
      click_frame
      expect(log).to eq(['150,75'])
    end
  end

  it "is in an <object>'s document" do
    pages['/']  = '<object id="frame" data="/f" type="text/html"></object>'
    pages['/f'] = "#{logs('f')}#{link}"
    click_frame
    expect(log).to include('f:click:a')
  end

  it 'is in none that takes no pointer events' do
    pages['/']  = "#{logs('p')}<iframe id=\"frame\" src=\"/f\" style=\"pointer-events: none\"></iframe>"
    pages['/f'] = "#{logs('f')}#{link}"
    click_frame
    expect(log.grep(/\Af/)).to eq([])
  end

  it 'is on what is there once a listener of the move takes the frame away' do
    pages['/']  = "#{logs('p')}<div id=\"under\"><iframe id=\"frame\" src=\"/f\"></iframe><p style=\"height: 200px\"></p></div>"
    pages['/f'] = '<script>addEventListener("mouseover", () => { frameElement.remove(); })</script>'
    click_frame
    expect(log.last).to match(/\Ap:click:/)
    expect(log).not_to include('p:click:frame')
  end

  it "is the element's own where the frame's document has no element" do
    pages['/']  = "#{logs('p')}<iframe id=\"frame\"></iframe><script>frame.contentDocument.documentElement.remove()</script>"
    click_frame
    expect(log.tally).to include('p:mouseover:frame' => 1, 'p:click:frame' => 1)
  end

  it "is the element's own on its border" do
    pages['/']  = "#{logs('p')}<iframe id=\"frame\" src=\"/f\" style=\"border: 20px solid\"></iframe>"
    pages['/f'] = "#{logs('f')}#{link}"
    click_frame(x: 5, y: 5, offset: :top_left)
    expect(log).to include('p:mousemove:frame', 'p:click:frame')
    expect(log.grep(/\Af/)).to eq([])
  end

  it "follows the frame's link, in the frame or in the page" do
    pages['/']  = '<iframe id="frame" name="frame" src="/f"></iframe>'
    pages['/f'] = '<a href="/next" style="position: absolute; inset: 0">x</a>'
    click_frame
    session.within_frame('frame') { expect(session).to have_text('/next') }
    pages['/f'] = '<a href="/next" target="_top" style="position: absolute; inset: 0">x</a>'
    click_frame(delay: 0.01)
    expect(session).to have_current_path('/next')
  end
end
