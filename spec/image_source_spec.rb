# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# Which image an <img> fetches (image_source.rs): a <picture>'s selected <source>, a srcset's candidates over src —
# held to what Chrome fetched for the same images.
RSpec.describe 'image source selection' do
  it 'fetches the candidates Chrome does' do
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><body>
        <picture><source srcset=", /i.png?b1"><img src="/i.png?a1"></picture>
        <picture><source srcset="/i.png?b2 2x, /i.png?c2 1x"><img src="/i.png?a2"></picture>
        <img src="/i.png?a3" srcset="/i.png?b3 2x">
        <img src="/i.png?a4" srcset="/i.png?b4 100w, /i.png?c4 200w" sizes="50px">
        <picture><source type="" srcset="/i.png?b5"><img src="/i.png?a5"></picture>
      </body></html>
    HTML
    app = ->(env) { env['PATH_INFO'] == '/i.png' ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(app)
    s.visit 'http://www.example.com/'
    got = poll_until do
      names = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.split('?').pop(); })")
      names.length >= 5 ? names.sort : nil
    end
    # A source whose srcset's first comma-piece is empty still has a candidate (b1); a density list picks 1x (c2);
    # src joins a density-only srcset as its 1x (a3); a width list's first, for one at 50px (b4); a source with an empty
    # `type` names no format to refuse (b5).
    expect(got).to eq(%w[a3 b1 b4 b5 c2])
  end

  # HTML "parse a sizes attribute": the first `<source-size>` whose media condition matches, a math function's value among
  # them — read off a 1000-pixel picture described as `1000w`, which is as wide as its source size. Chrome and Firefox
  # agree on every one (on a viewport as wide as theirs).
  it 'takes the source size a sizes attribute gives' do
    sizes = {
      '50vw'                                              => 512,
      'calc(100vw - 20px)'                                => 1004,
      'calc(2 * (30px + 1em))'                            => 92,
      'min(100vw, 400px)'                                 => 400,
      'clamp(100px, 50vw, 300px)'                         => 300,
      '(max-width: 1px) 200px, 50px'                      => 50,
      '(min-width: 1px) and (width <= 9999px) 210px, 5px' => 210,
      'screen and (min-width: 1px) 200px, 70px'           => 70,
      '/* a comment */ 90px'                              => 90,
      '80px, auto'                                        => 80,
      '-5px, 50%, bogus, 5, 90px'                         => 90,
      '90px 80px'                                         => 1024,
      ''                                                  => 1024
    }
    svg  = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='1000'%20height='10'/%3E"
    imgs = sizes.keys.map {|size| %(<img sizes="#{size}" srcset="#{svg} 1000w">) }
    s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{imgs.join}"]] })
    s.visit 'http://www.example.com/'
    widths = poll_until {
      got = s.evaluate_script('[...document.images].map(img => Math.round(img.width))')
      got if got.all?(&:positive?)
    }
    expect(sizes.keys.zip(widths).to_h).to eq(sizes)
  end

  # …a length in the font's own measures, which nothing else on the page has asked for (Firefox 170 and 140, Chrome 180 and
  # 105, each in the font it starts with); and a source size of 0, whose candidates are all infinitely dense: the first is
  # fetched and shown at no width (both browsers), not the image given up.
  it 'takes a source size in line heights, and one of nothing' do
    png  = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <img sizes="10lh, 9000px" srcset="/i.png?small 400w, /i.png?large 9000w">
      <img sizes="10cap, 9000px" srcset="/i.png?small 400w, /i.png?large 9000w">
      <img sizes="calc((100vw - 9000px) / 2)" srcset="/i.png?small 400w, /i.png?large 9000w" onload="this.title = 'loaded'">
    HTML
    s = simulated_session(->(env) { env['PATH_INFO'] == '/i.png' ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [page]] })
    s.visit 'http://www.example.com/'
    got = poll_until {
      images = s.evaluate_script("[...document.images].map(img => [img.currentSrc.split('?').pop(), img.width > 0, img.title])")
      images if images.last.last == 'loaded'
    }
    expect(got).to eq([['small', true, ''], ['small', true, ''], ['small', false, 'loaded']])
  end

  # …it has no natural size, and its ratio still: what sizes the axis a page leaves `auto` (both browsers' figures).
  it "keeps an image's ratio at a source size of nothing" do
    svg    = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='1000'%20height='100'/%3E"
    styles = ['', 'width: 200px', 'height: 20px', 'width: 100%; height: auto', 'width: 200px; aspect-ratio: auto 2 / 1', 'max-width: 100%']
    page   = styles.map {|style| %(<div style="width: 400px"><img sizes="0px" srcset="#{svg} 1000w" style="#{style}"></div>) }.join
    s      = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{page}"]] })
    s.visit 'http://www.example.com/'
    boxes = poll_until {
      s.evaluate_script(<<~JS)
        [...document.images].every(img => img.complete && img.currentSrc) &&
          [...document.images].map(img => { const {width, height} = img.getBoundingClientRect(); return [width, height, img.naturalWidth] })
      JS
    }
    expect(boxes).to eq([[0, 0, 0], [200, 20, 0], [200, 20, 0], [400, 40, 0], [200, 20, 0], [0, 0, 0]])
  end

  # HTML "allows auto-sizes": a lazy image whose own `sizes` begins with `auto`. A `<source>`'s `auto` counts then wherever
  # it is in the list, but not behind a condition, and a `<source>` of no `sizes` is `auto` (Chrome takes the same rows for
  # `auto`).
  it "takes a lazy image's own width for the auto of its source" do
    png     = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    sources = ['sizes="(min-width: 1px) auto, 400px"', 'sizes="auto"', 'sizes=" auto , 400px"', 'sizes="(max-width: 600px) 100vw, auto"', 'sizes="/**/auto"', '', 'sizes="400px"']
    page    = sources.map.with_index {|sizes, i|
      %(<picture><source srcset="/i.png?#{i}a 200w, /i.png?#{i}b 400w, /i.png?#{i}c 1000w" #{sizes}><img loading=lazy width=200 height=10 sizes=auto></picture>)
    }
    app = ->(env) { env['PATH_INFO'] == '/i.png' ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{page.join}"]] }
    s   = simulated_session(app)
    s.visit 'http://www.example.com/'
    got = poll_until {
      taken = s.evaluate_script("[...document.images].map(img => img.naturalWidth ? img.currentSrc.slice(-1) : '')")
      taken if taken.none?(&:empty?)
    }
    expect(got).to eq(%w[b a a a a a b])
  end

  # A `<picture>`'s `<source>` whose `media` stops matching, or whose `srcset` goes, is no longer the one selected: its
  # image is selected again (HTML's relevant mutations of a source: set, changed or removed).
  it "selects a picture's image again as its source's media or srcset change" do
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = '<!DOCTYPE html><picture><source id=s srcset="/i.png?one" media="(min-width: 1px)"><img id=i src="/i.png?fallback"></picture>'
    app = ->(env) { env['PATH_INFO'] == '/i.png' ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(app)
    s.visit 'http://www.example.com/'
    src = -> { poll_until { (u = s.evaluate_script('i.currentSrc')).empty? ? nil : u.split('?').last } }
    expect(src.call).to eq('one')
    s.execute_script("s.media = '(max-width: 1px)'")
    expect(poll_until { (v = src.call) == 'fallback' ? v : nil }).to eq('fallback')
    s.execute_script("s.media = '(min-width: 1px)'; s.removeAttribute('srcset')")
    expect(poll_until { (v = src.call) == 'fallback' ? v : nil }).to eq('fallback')
    # (…and a source inserted before the image, or removed: a relevant mutation as its attributes' are)
    s.execute_script("s.setAttribute('srcset', '/i.png?one')")
    expect(poll_until { (v = src.call) == 'one' ? v : nil }).to eq('one')
    s.execute_script('s.remove()')
    expect(poll_until { (v = src.call) == 'fallback' ? v : nil }).to eq('fallback')
    s.execute_script("i.before(Object.assign(document.createElement('source'), {srcset: '/i.png?two'}))")
    expect(poll_until { (v = src.call) == 'two' ? v : nil }).to eq('two')
  end

  # …a relevant mutation of the images it is or was a previous sibling of, and of none before it (HTML "update the image
  # data"; Firefox, csim-bench misc52 `pic` — Chrome updates them all).
  it "updates only the images of a picture after the source that changed" do
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = '<!DOCTYPE html><picture><img id=i1 src="/i.png?a"><img id=i2 src="/i.png?c"></picture>'
    fetched = []
    app = lambda do |env|
      next [200, {'content-type' => 'text/html'}, [doc]] unless env['PATH_INFO'] == '/i.png'

      fetched << env['QUERY_STRING']
      [200, {'content-type' => 'image/png'}, [png]]
    end
    s = simulated_session(app)
    s.visit 'http://www.example.com/'
    src = -> { poll_until { (u = s.evaluate_script('i2.currentSrc')).empty? ? nil : u.split('?').last } }
    expect(src.call).to eq('c')
    s.execute_script("window.s = Object.assign(document.createElement('source'), {srcset: '/i.png?b'}); i2.before(s)")
    expect(poll_until { (v = src.call) == 'b' ? v : nil }).to eq('b')
    s.execute_script("s.media = '(max-width: 1px)'")
    expect(poll_until { (v = src.call) == 'c' ? v : nil }).to eq('c')
    s.execute_script('s.remove(); i1.after(s); s.removeAttribute("media"); s.srcset = "/i.png?d"')
    expect(poll_until { (v = src.call) == 'd' ? v : nil }).to eq('d')
    expect(fetched.count('a')).to eq(1)
  end
end
