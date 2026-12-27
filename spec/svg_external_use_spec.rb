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

  describe 'leading on' do
    square = ->(color) { %(<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#{color}"/></svg>) }
    files  = {
      '/icons/a.svg' => <<~SVG,
        <svg xmlns="http://www.w3.org/2000/svg">
          <defs><image id="unused" href="unused.svg"/><use href="unused-too.svg#x"/></defs>
          <g id="image"><image href="red.svg" width="20" height="20"/></g>
          <image id="sized" href="/red.svg" x="20"/>
          <g id="data"><image href="data:image/svg+xml,#{ERB::Util.url_encode(square.('blue'))}" width="20" height="20"/></g>
          <g id="elsewhere"><image href="http://other.test/red.svg" width="20" height="20"/></g>
          <g id="hidden" display="none"><image href="hidden.svg" width="20" height="20"/></g>
          <g id="nested"><use href="b.svg#second"/></g>
          <g id="itself"><use href="a.svg#rect"/></g>
          <g id="theirs"><use href="http://other.test/icons/b.svg#rect"/></g>
          <g id="round"><rect id="rect" width="20" height="20" fill="lime"/><use href="b.svg#round" x="20"/></g>
        </svg>
      SVG

      '/icons/b.svg' => <<~SVG
        <svg xmlns="http://www.w3.org/2000/svg">
          <g id="second" fill="blue"><rect id="rect" width="20" height="20"/><use href="a.svg#image" x="20"/></g>
          <g id="round"><rect width="20" height="20" fill="red"/><use href="a.svg#round" y="20"/></g>
        </svg>
      SVG
    }

    define_method :visit_uses do |names, headers = {}|
      requests = []
      uses     = names.map {|name| %(<svg><use href="/icons/a.svg##{name}"/></svg>) }.join
      session  = simulated_session(->(env) {
        path = env['PATH_INFO']
        next [200, {'content-type' => 'text/html'}.merge(headers), ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}svg{display:block;width:40px;height:40px;background:#eee}</style>#{uses}"]] if path == '/'

        requests << path
        [200, {'content-type' => 'image/svg+xml'}, [files.fetch(path) { square.('red') }]]
      })
      session.visit '/'
      [session, requests]
    end

    # (…the images and the documents of what is instanced, hidden or not, by their document's URL — Chrome; Firefox fetches the
    # documents of all the `<use>`s of one it has. A reference round to where it began ends there: Firefox goes round once more, Chrome never returns.)
    it 'draws the images in it, and what its own <use>s reference', :every_host_local do
      cases = {
        'image'     => 'RR--/RR--/----/----',
        'sized'     => '--RR/--RR/----/----',
        'data'      => 'BB--/BB--/----/----',
        'elsewhere' => 'RR--/RR--/----/----',
        'hidden'    => '----/----/----/----',
        'nested'    => 'BBRR/BBRR/----/----',
        'itself'    => 'GG--/GG--/----/----',
        'theirs'    => '----/----/----/----',
        'round'     => 'GGRR/GGRR/----/----'
      }
      session, requests = visit_uses(cases.keys)
      expect(cases.keys.zip(shown(session, cases.size)).to_h).to eq(cases)
      expect(requests).to contain_exactly('/icons/a.svg', '/icons/red.svg', '/red.svg', '/red.svg', '/icons/hidden.svg', '/icons/b.svg')
      boxes = session.evaluate_script("[...document.querySelectorAll('use')].map(use => { const box = use.getBBox(); return [box.x, box.y, box.width, box.height] })")
      expect(boxes.values_at(0, 1, 5)).to eq([[0, 0, 20, 20], [20, 0, 20, 20], [0, 0, 40, 20]])
      expect(session.evaluate_script("performance.getEntriesByType('resource').map(entry => entry.initiatorType + ' ' + new URL(entry.name).pathname)")).to include('image /icons/red.svg', 'other /icons/b.svg')
    end

    it "is held to the page's Content Security Policy" do
      expect(visit_uses(%w[nested], 'content-security-policy' => "img-src 'none'").last).to eq([])
      session, requests = visit_uses(%w[nested], 'content-security-policy' => "default-src 'none'; img-src http://www.example.com/icons/a.svg http://www.example.com/icons/b.svg; style-src 'unsafe-inline'")
      expect(requests).to eq(['/icons/a.svg', '/icons/b.svg'])
      expect(shown(session, 1)).to eq(['BB--/BB--/----/----'])
    end

    it 'follows an href a script sets once its document is there' do
      session, requests = visit_uses(%w[itself])
      session.execute_script("document.querySelector('use').setAttribute('href', '/icons/a.svg#nested')")
      expect(shown(session, 1)).to eq(['BBRR/BBRR/----/----'])
      expect(requests).to eq(['/icons/a.svg', '/icons/b.svg', '/icons/red.svg'])
    end
  end
end
