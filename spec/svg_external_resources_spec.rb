# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/every_host_local'
require_relative 'support/https_app_host'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# A filter, a clip, a mask, a marker, a paint server and an `offset-path` that `url(file.svg#id)` names in another document (SVG 2
# §3.1.2 "external file references"; ext/csim_native/src/sprites.rs). Every figure is Chrome 159's and Firefox 162's (2026-12-29),
# but where one is told apart.
RSpec.describe 'an SVG resource of another document', :https, :every_host_local do
  resources = <<~SVG
    <svg xmlns="http://www.w3.org/2000/svg" width="300" height="300">
      <filter id="f" x="0" y="0" width="1" height="1" color-interpolation-filters="sRGB"><feFlood flood-color="blue"/></filter>
      <clipPath id="c"><rect width="20" height="40"/></clipPath>
      <clipPath id="cb" clipPathUnits="objectBoundingBox"><rect width=".5" height="1"/></clipPath>
      <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><rect width="20" height="40" fill="white"/></mask>
      <linearGradient id="g"><stop stop-color="blue"/></linearGradient>
      <linearGradient id="g2" href="#g"/>
      <pattern id="p" width="1" height="1"><rect width="40" height="40" fill="blue"/></pattern>
      <marker id="k" markerWidth="40" markerHeight="40" markerUnits="userSpaceOnUse"><rect width="40" height="40" fill="blue"/></marker>
      <path id="o" d="M20 0L20 40"/>
      <style>.wide { width: 5px } @media (min-width: 1px) { .wide { width: 40px } }</style>
      <clipPath id="media"><rect class="wide" height="40"/></clipPath>
      <clipPath id="tenth"><rect width="10%" height="40"/></clipPath>
      <clipPath id="units"><rect style="width:50vw;height:40px"/></clipPath>
      <symbol id="viewed"><rect style="width:50vw;height:40px" fill="blue"/></symbol>
      <symbol id="queried"><rect class="wide" height="40" fill="blue"/></symbol>
      <g id="worded"><rect width="40" height="40" fill="url(#g)" mask="url(#m)"/><text y="90">word</text></g>
      <mask id="most" maskUnits="userSpaceOnUse" width="40" height="40"><rect width="70%" height="40" fill="white"/></mask>
    </svg>
  SVG

  let(:requests) { [] }

  define_method :visit_page do |body, script = ''|
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body{margin:0;background:#fff}body>div{width:40px;height:40px;background:lime}svg{display:block;width:40px;height:40px}</style>
      #{body}<script>#{script}</script>
    HTML
    session = simulated_session(->(env) {
      path = env['PATH_INFO']
      next [200, {'content-type' => 'text/html'}, [page]] if path == '/'

      next [302, {'location' => 'https://other.test/cors.svg'}, []] if path == '/moved.svg'

      requests << [path, *env.values_at('HTTP_SEC_FETCH_MODE', 'HTTP_SEC_FETCH_DEST', 'HTTP_ORIGIN')]
      headers = {'content-type' => path == '/text.svg' ? 'text/plain' : 'image/svg+xml'}
      headers['access-control-allow-origin'] = '*' if path == '/cors.svg'
      [path == '/none.svg' ? 404 : 200, headers, [resources]]
    })
    session.visit '/'
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    session
  end

  # The left and the right half of each square down the page.
  define_method :shown do |session, count|
    raster = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    named = {[255, 255, 255] => '-', [0, 0, 255] => 'B', [0, 255, 0] => 'G'}
    Array.new(count) {|i| [10, 30].map {|x| named.fetch(raster[x, i * 40 + 20].first(3), '?') }.join }
  end

  define_method :draws do |cases|
    session = visit_page(cases.keys.join)
    expect(cases.keys.zip(shown(session, cases.size)).to_h).to eq(cases)
  end

  it 'filters, clips and masks a box' do
    draws(
      '<div style="filter:url(/s.svg#f)"></div>'              => 'BB',
      '<div style="filter:url(/s.svg#f) opacity(0)"></div>'   => '--',
      '<div style="clip-path:url(/s.svg#c)"></div>'           => 'G-',
      '<div style="clip-path:url(/s.svg#cb)"></div>'          => 'G-',
      '<div style="mask:url(/s.svg#m)"></div>'                => 'G-'
    )
    # (…one for the filters, one for the clips, and one for the mask's image: Chrome)
    expect(requests.map(&:first)).to eq(['/s.svg'] * 3)
  end

  # (…a paint server and a marker: Chrome; Firefox has the fallback, and no marker)
  it 'filters, clips, masks, marks and paints an SVG element' do
    rect = ->(attributes) { %(<svg><rect width="40" height="40" fill="lime" #{attributes}/></svg>) }
    draws(
      rect.('filter="url(/s.svg#f)"')                                               => 'BB',
      rect.('clip-path="url(/s.svg#c)"')                                            => 'G-',
      rect.('mask="url(/s.svg#m)"')                                                 => 'G-',
      rect.('style="fill:url(/s.svg#g) lime"')                                      => 'BB',
      rect.('style="fill:url(/s.svg#g2) lime"')                                     => 'BB',
      rect.('style="fill:url(/s.svg#p) lime"')                                      => 'BB',
      rect.('style="fill:none;stroke-width:80px;stroke:url(/s.svg#g) lime"')        => 'BB',
      '<svg><path d="M0 0L0 1" marker-start="url(/s.svg#k)"/></svg>'                => 'BB'
    )
  end

  # (…a filter that is none leaves the box as it is: Filter Effects 1 §5 and Chrome; Firefox draws nothing)
  it 'does nothing where there is none' do
    draws(
      '<div style="filter:url(/s.svg#nope)"></div>'                                             => 'GG',
      '<div style="filter:url(/s.svg)"></div>'                                                  => 'GG',
      '<div style="filter:url(/none.svg#f)"></div>'                                             => 'GG',
      '<div style="filter:url(/text.svg#f)"></div>'                                             => 'GG',
      '<div style="filter:url(/s.svg#c)"></div>'                                                => 'GG',
      '<div style="clip-path:url(/s.svg#nope)"></div>'                                          => 'GG',
      '<div style="clip-path:url(/none.svg#c)"></div>'                                          => 'GG',
      '<svg><rect width="40" height="40" style="fill:url(/s.svg#nope) lime"/></svg>'            => 'GG'
    )
  end

  # (…of 300px, and in a viewport of no size)
  it 'is of its own document, in its viewport' do
    clipped = ->(name) { %(<svg><rect width="40" height="40" fill="lime" clip-path="url(/s.svg##{name})"/></svg>) }
    draws(
      clipped.('media')                                                               => '--',
      clipped.('tenth')                                                               => 'G-',
      clipped.('units')                                                               => '--',
      '<svg><rect width="40" height="40" fill="lime" mask="url(/s.svg#most)"/></svg>' => 'GG'
    )
  end

  # (…what a `<use>` shows of one: of the page's viewport, but for its media queries)
  it 'has the viewport units of the page where a <use> shows it' do
    draws(
      '<svg><use href="/s.svg#viewed"/></svg>'  => 'BB',
      '<svg><use href="/s.svg#queried"/></svg>' => '--'
    )
  end

  # (…written again, once the face of its text has come)
  it 'has its own resources beside a text' do
    draws('<svg><use href="/s.svg#worded"/></svg>' => 'B-', '<svg><use href="/s.svg#worded" x="20"/></svg>' => '-B')
  end

  it 'filters, clips and masks what holds a <use>' do
    used = ->(attributes) { %(<svg><defs><rect id="r" width="40" height="40" fill="lime"/></defs><g #{attributes}><use href="#r"/></g></svg>) }
    draws(
      used.('filter="url(/s.svg#f)"')    => 'BB',
      used.('clip-path="url(/s.svg#c)"') => 'G-',
      used.('mask="url(/s.svg#m)"')      => 'G-'
    )
  end

  it 'is what is hit, once clipped' do
    session = visit_page('<div style="clip-path:url(/s.svg#c)"></div>')
    expect(session.evaluate_script('[5, 30].map(x => document.elementFromPoint(x, 20).localName)')).to eq(%w[div body])
  end

  # (…Firefox and the text, css-shapes-1's `<url>` "references an SVG shape element"; Chrome follows none of another document)
  it 'is the path a box is on' do
    session = visit_page('<div style="offset-path:url(/s.svg#o);offset-distance:0;offset-rotate:0deg;offset-anchor:0 0"></div>')
    expect(session.evaluate_script("document.querySelector('div').getBoundingClientRect().left")).to eq(20)
  end

  it 'holds the load of the page, and is one request and one timing entry a mode' do
    session = visit_page(<<~HTML, "onload = () => { window.hit = document.elementFromPoint(30, 20).localName }")
      <div style="clip-path:url(/s.svg#c)"></div><div style="clip-path:url(/s.svg#cb)"></div><svg><rect width="40" height="40" style="fill:url(/s.svg#g)"/></svg>
    HTML
    expect(session.evaluate_script('window.hit')).to eq('body')
    expect(requests).to eq([['/s.svg', 'cors', 'image', nil]])
    expect(session.evaluate_script("performance.getEntriesByType('resource').map(entry => entry.name.split('#')[0])")).to eq(['https://www.example.com/s.svg'])
  end

  # (…a clip of another origin that allows it: SVG 2's CORS request, and Chrome; Firefox has none of another origin)
  it 'is of another origin with CORS, but a filter' do
    session = visit_page(<<~HTML)
      <div style="clip-path:url(https://other.test/cors.svg#c)"></div>
      <div style="clip-path:url(https://other.test/nocors.svg#c)"></div>
      <div style="mask:url(https://other.test/cors.svg#m)"></div>
      <div style="filter:url(https://other.test/cors.svg#f)"></div>
      <div style="filter:url(https://other.test/nocors.svg#f)"></div>
    HTML
    expect(shown(session, 5)).to eq(%w[G- GG G- GG GG])
  end

  # (…whichever is asked for first: what a filter asks for goes to no other origin)
  it 'is what its own request obtained' do
    filtered = '<div style="filter:url(/moved.svg#f)"></div>'
    clipped  = '<div style="clip-path:url(/moved.svg#c)"></div>'
    [[filtered, clipped], [clipped, filtered]].each do |divs|
      session = visit_page(divs.join)
      expect(shown(session, 2)).to eq(divs.map {|div| div == clipped ? 'G-' : 'GG' })
    end
    session = visit_page("#{clipped}<div style='background:none'></div>")
    session.execute_script("document.querySelectorAll('div')[1].style.cssText = 'filter:url(/moved.svg#f)'")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(shown(session, 2)).to eq(%w[G- GG])
  end

  it 'is not fetched for an element with no box' do
    visit_page('<div style="display:none;filter:url(/a.svg#f);clip-path:url(/b.svg#c)"></div><div style="visibility:hidden;filter:url(/s.svg#f)"></div>')
    expect(requests.map(&:first)).to eq(['/s.svg'])
  end

  it 'follows the style a script sets' do
    session = visit_page('<div></div>')
    expect(shown(session, 1)).to eq(['GG'])
    session.execute_script("document.querySelector('div').style.clipPath = 'url(/s.svg#c)'")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(shown(session, 1)).to eq(['G-'])
    session.execute_script("document.querySelector('div').style.clipPath = 'url(#c)'")
    expect(shown(session, 1)).to eq(['GG'])
  end
end
