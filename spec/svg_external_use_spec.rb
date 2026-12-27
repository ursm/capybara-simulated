# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/every_host_local'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A `<use>` of an element of another document, an icon of a sprite file (ext/csim_native/src/sprites.rs): drawn, measured
# and hit. Every figure is Chrome 159's and Firefox 162's, but where one is told apart.
RSpec.describe 'an SVG <use> of another document' do
  sprite = <<~SVG
    <svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">
      <style>.own { fill: lime }</style>
      <defs>
        <linearGradient id="g"><stop offset=".5" stop-color="red"/><stop offset=".5" stop-color="blue"/></linearGradient>
        <rect id="base" width="20" height="20"/>
      </defs>
      <symbol id="icon" viewBox="0 0 10 10"><rect width="10" height="5"/></symbol>
      <symbol id="nested" viewBox="0 0 20 20"><use href="#base" fill="blue"/></symbol>
      <symbol id="own" viewBox="0 0 10 10"><rect class="own" width="10" height="10"/></symbol>
      <symbol id="page" viewBox="0 0 10 10"><rect class="page" width="10" height="10"/></symbol>
      <symbol id="gradient" viewBox="0 0 10 10"><rect fill="url(#g)" width="10" height="10"/></symbol>
      <symbol id="outer" viewBox="0 0 10 10"><use href="other.svg#icon"/></symbol>
      <g id="group"><rect x="10" y="10" width="20" height="10" style="fill: red"/></g>
    </svg>
  SVG

  define_method :visit_page do |body, script = ''|
    requests = []
    page     = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body{margin:0;color:red}svg{display:block;width:40px;height:40px;background:#eee}.page{fill:gold}</style>
      #{body}<script>#{script}</script>
    HTML
    session = simulated_session(->(env) {
      path = env['PATH_INFO']
      requests << path unless path == '/'
      case path
      when '/'            then [200, {'content-type' => 'text/html'}, [page]]
      when '/frame'       then [200, {'content-type' => 'text/html'}, ['<svg width=40 height=40><use href="/s.svg#icon"/></svg>']]
      when '/gone.svg'    then [404, {'content-type' => 'image/svg+xml'}, [sprite]]
      when '/text.svg'    then [200, {'content-type' => 'text/plain'}, [sprite]]
      when '/xml.svg'     then [200, {'content-type' => 'application/xml; charset=utf-8'}, [sprite]]
      when '/broken.svg'  then [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg"><g id="icon"><rect width="20" height="20"/>']]
      else                     [200, {'content-type' => 'image/svg+xml'}, [sprite]]
      end
    })
    session.visit '/'
    [session, requests]
  end

  named = {
    [238, 238, 238] => '-',
    [255, 0, 0]     => 'R',
    [0, 0, 255]     => 'B',
    [0, 255, 0]     => 'G',
    [0, 0, 0]       => 'K',
    [255, 215, 0]   => 'Y'
  }
  # Every tenth pixel of each `<svg>` down the page, from the fifth.
  define_method :shown do |session, count|
    raster = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    Array.new(count) {|i|
      [5, 15, 25, 35].map {|y| [5, 15, 25, 35].map {|x| named.fetch(raster[x, i * 40 + y].first(3), '?') }.join }.join('/')
    }
  end

  it 'draws it in the style of the <use>, and of its own document' do
    cases = {
      '<use href="/s.svg#icon"/>'                                     => 'KKKK/KKKK/----/----',
      '<use href="/s.svg#icon" fill="blue"/>'                         => 'BBBB/BBBB/----/----',
      '<use href="/s.svg#icon" fill="currentColor"/>'                 => 'RRRR/RRRR/----/----',
      '<use xlink:href="/s.svg#icon" y="20" width="20" height="20"/>' => '----/----/KK--/----',
      '<use href="/s.svg#nested"/>'                                   => 'BBBB/BBBB/BBBB/BBBB',
      '<use href="/s.svg#gradient"/>'                                 => 'RRBB/RRBB/RRBB/RRBB',
      '<use href="/s.svg#group" x="10"/>'                             => '----/--RR/----/----',
      # (…its sheets' rules, and not the page's: SVG 2 §5.6.1 and Chrome, Firefox the page's alone)
      '<use href="/s.svg#own"/>'                                      => 'GGGG/GGGG/GGGG/GGGG',
      '<use href="/s.svg#page"/>'                                     => 'KKKK/KKKK/KKKK/KKKK',
      # (…nothing of an element it has not)
      '<use href="/s.svg#none"/>'                                     => '----/----/----/----',
      # (…a paint and an id of the page's after it its own)
      '<use href="/s.svg#gradient" width="20"/><defs><linearGradient id="g"><stop stop-color="lime"/></linearGradient></defs><rect y="20" width="40" height="20" fill="url(#g)"/>' => '----/RB--/GGGG/GGGG'
    }
    session, requests = visit_page(cases.keys.map {|svg| "<svg>#{svg}</svg>" }.join)
    expect(cases.keys.zip(shown(session, cases.size)).to_h).to eq(cases)
    expect(requests).to eq(['/s.svg'])
  end

  # (…a well-formed one: Firefox, and XML, where Chrome draws what it parsed before the error)
  it 'takes a document of an ok status and an XML type' do
    session, = visit_page(%w[xml gone text broken].map {|name| %(<svg><use href="/#{name}.svg#icon"/></svg>) }.join)
    blank    = '----/----/----/----'
    expect(shown(session, 4)).to eq(['KKKK/KKKK/----/----', blank, blank, blank])
  end

  it 'has the box of what it draws, and is what is hit there' do
    session, = visit_page('<svg><use href="/s.svg#icon"/></svg><svg><use href="/s.svg#group" x="5"/></svg><svg><use href="/s.svg#none"/></svg>')
    boxes    = session.evaluate_script("[...document.querySelectorAll('use')].map(use => { const box = use.getBBox(); return [box.x, box.y, box.width, box.height] })")
    expect(boxes).to eq([[0, 0, 40, 20], [15, 10, 20, 10], [0, 0, 0, 0]])
    hit      = session.evaluate_script('[[5, 5], [5, 25], [20, 55], [5, 45]].map(([x, y]) => document.elementFromPoint(x, y).localName)')
    expect(hit).to eq(%w[use svg use svg])
  end

  it 'follows an href a script sets' do
    session, requests = visit_page('<svg><use/></svg><svg><use href="#none"/></svg>', <<~JS)
      const [first, second] = document.querySelectorAll('use');
      first.setAttribute('href', '/s.svg#icon');
      second.setAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href', '/other.svg#icon');
    JS
    # (…an XLink one under an `href` names nothing)
    expect(shown(session, 2)).to eq(['KKKK/KKKK/----/----', '----/----/----/----'])
    session.execute_script("second.removeAttribute('href')")
    expect(shown(session, 2)).to eq(['KKKK/KKKK/----/----'] * 2)
    session.execute_script("first.setAttribute('href', '/s.svg#group')")
    expect(shown(session, 1)).to eq(['----/-RR-/----/----'])
    expect(requests).to eq(['/s.svg', '/other.svg'])
  end

  it 'is its page\'s own, whatever document a frame loads' do
    session, = visit_page('<svg><use href="/s.svg#icon"/></svg><iframe srcdoc="x"></iframe>')
    session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {srcdoc: 'y'}))")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(shown(session, 1)).to eq(['KKKK/KKKK/----/----'])
  end

  it 'draws nothing of another origin, though a frame of that one has fetched it', :every_host_local do
    session, = visit_page('<svg><use href="http://other.test/s.svg#icon"/></svg><iframe src="http://other.test/frame"></iframe>')
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    session.within_frame(0) { expect(session.evaluate_script("document.querySelector('use').getBBox().width")).to eq(40) }
    expect(session.evaluate_script("document.querySelector('use').getBBox().width")).to eq(0)
  end

  it 'is named by a percent-encoded fragment, and of a blob: URL' do
    session, = visit_page('<svg><use href="/s.svg#ic%6fn"/></svg><svg><use/></svg><svg><rect id="own" width="20" height="20"/><use href="#%6fwn" y="20"/></svg>')
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch('/s.svg').then(response => response.blob()).then(blob => {
        document.querySelectorAll('use')[1].setAttribute('href', URL.createObjectURL(blob) + '#icon');
        setTimeout(done, 50);
      });
    JS
    expect(session.evaluate_script("[...document.querySelectorAll('use')].map(use => use.getBBox().width)")).to eq([40, 40, 20])
  end

  it 'clips by one in a <clipPath>' do
    session, = visit_page('<svg><clipPath id="c"><use href="/s.svg#base"/></clipPath><rect width="40" height="40" clip-path="url(#c)"/></svg>')
    expect(shown(session, 1)).to eq(['KK--/KK--/----/----'])
    expect(session.evaluate_script('[[5, 5], [25, 5]].map(at => document.elementFromPoint(...at).localName)')).to eq(%w[rect svg])
  end
end
