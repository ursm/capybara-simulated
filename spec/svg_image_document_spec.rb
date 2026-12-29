# frozen_string_literal: true

require 'capybara/simulated'
require 'cgi'
require 'erb'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# An SVG image is a document, styled and drawn as an `<svg>` of the page is (ext/csim_native/src/svg_image.rs): its sheets,
# its CSS transforms, its units. And the image of a `<feImage>`, there and on the page. Every figure is Chrome 159's and
# Firefox 162's, but where one is told apart.
RSpec.describe 'an SVG image as a document' do
  def screenshot(session)
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
  end

  named = {
    [238, 238, 238] => '-',
    [255, 0, 0]     => 'R',
    [0, 0, 255]     => 'B',
    [0, 255, 0]     => 'G',
    [0, 0, 0]       => 'K',
    [255, 215, 0]   => 'Y'
  }
  # Every tenth pixel of the 40 × 40 at (`left`, `top`), from the fifth.
  define_method :shown do |raster, left, top|
    [5, 15, 25, 35].map {|y| [5, 15, 25, 35].map {|x| named.fetch(raster[left + x, top + y].first(3), '?') }.join }.join('/')
  end

  url = ->(svg, view_box) {
    ns = %w[xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"].join(' ')
    "data:image/svg+xml,#{ERB::Util.url_encode(svg.sub('<svg', %(<svg #{ns} viewBox="#{view_box}")))}"
  }
  halves   = url['<svg><rect width="5" height="10" fill="red"/><rect x="5" width="5" height="10" fill="blue"/></svg>', '0 0 10 10']
  gradient = ->(attributes, style = '') {
    stops = '<stop stop-color="red"/><stop offset=".5" stop-color="red"/><stop offset=".5" stop-color="blue"/>'
    %(<svg>#{style}<linearGradient id="g" gradientUnits="userSpaceOnUse" x2="20" #{attributes}>#{stops}</linearGradient><rect width="40" height="40" fill="url(#g)"/></svg>)
  }
  pattern = ->(attributes) {
    %(<svg><pattern id="p" patternUnits="userSpaceOnUse" width="20" height="20" #{attributes}><rect width="10" height="20" fill="red"/></pattern><rect width="40" height="40" fill="url(#p)"/></svg>)
  }

  # (…a `<feImage>` of an element is Chrome's, and the text's — "rendered according to the behavior of a use element", Filter
  # Effects 1 §9.13 —, Firefox drawing none)
  cases = {
    'a gradient' => [
      'RBBB/RBBB/RBBB/RBBB',
      gradient['']
    ],
    'a gradient transformed by CSS' => [
      'RRBB/RRBB/RRBB/RRBB',
      gradient['style="transform: translate(10px)"']
    ],
    '…over its attribute' => [
      'RRBB/RRBB/RRBB/RRBB',
      gradient['gradientTransform="scale(3)"', '<style>#g { transform: translate(10px) }</style>']
    ],
    '…by a turn about its centre' => [
      'RRRR/BBBB/BBBB/BBBB',
      gradient['style="transform: rotate(90deg); transform-origin: 50% 50%"']
    ],
    'a pattern' => [
      'R-R-/R-R-/R-R-/R-R-',
      pattern['']
    ],
    'a pattern transformed by CSS' => [
      'RRRR/----/RRRR/----',
      pattern['style="transform: rotate(90deg)"']
    ],
    'a shape transformed by CSS' => [
      '----/-K--/-K--/----',
      '<svg><rect width="20" height="10" style="transform: translate(50%, 10px) rotate(90deg)"/></svg>'
    ],
    '…by an individual property' => [
      '----/----/--KK/----',
      '<svg><rect width="20" height="10" style="translate: 20px 20px"/></svg>'
    ],
    'the root turned' => [
      '--KK/--KK/----/----',
      '<svg style="transform: rotate(90deg)"><rect width="20" height="20"/></svg>'
    ],
    '…by its attribute' => [
      '--KK/--KK/----/----',
      '<svg transform="rotate(90)"><rect width="20" height="20"/></svg>'
    ],
    'the root’s font size' => [
      'KK--/----/----/----',
      '<svg font-size="10"><rect width="2em" height="1em"/></svg>'
    ],
    '…by a sheet, in rem' => [
      'KKK-/KKK-/----/----',
      '<svg><style>svg { font-size: 10px }</style><rect style="width: 3rem; height: 2em"/></svg>'
    ],
    'a custom property and a calc()' => [
      'GGG-/GGG-/----/----',
      '<svg><style>:root { --c: lime } rect { fill: var(--c); width: calc(10px + 50%); height: 20px }</style><rect/></svg>'
    ],
    'geometry in CSS' => [
      'K---/KGG-/KGG-/K---',
      '<svg><style>circle { cx: 20px; cy: 20px; r: 10px } path { d: path("M0 0H10V40H0Z") }</style><circle fill="lime"/><path/></svg>'
    ],
    'selectors' => [
      'G-GK/G-GK/----/----',
      '<svg><style>rect:nth-child(2 of rect), g > rect:not(.x) { fill: lime }</style><g><rect width="10" height="20"/><rect class="x" x="20" width="10" height="20"/><rect class="x" x="30" width="10" height="20"/></g></svg>'
    ],
    'a media query of its size' => [
      'RRR-/RRR-/----/----',
      '<svg><style>@media (max-width: 50px) { rect { fill: red } }</style><rect width="30" height="20"/></svg>'
    ],
    'an animation at its start' => [
      'GGG-/GGG-/----/----',
      '<svg><style>@keyframes k { from { fill: lime } to { fill: red } } rect { animation: k 1000s steps(2) }</style><rect width="30" height="20"/></svg>'
    ],
    'the data of an <?xml-stylesheet?>' => [
      'GGG-/GGG-/----/----',
      '<?xml-stylesheet href="data:text/css,rect{fill:lime}"?><svg><rect width="30" height="20"/></svg>'
    ],
    'a background on the root' => [
      'KKYY/KKYY/YYYY/YYYY',
      '<svg style="background: gold"><rect width="20" height="20"/></svg>'
    ],
    '…of nothing else' => [
      'YYYY/YYYY/YYYY/YYYY',
      '<svg style="background: gold"/>'
    ],
    'a hidden root' => [
      '----/----/----/----',
      '<svg style="visibility: hidden"><rect width="20" height="20"/></svg>'
    ],
    'an image in it' => [
      '-RB-/-RB-/----/----',
      "<svg><image href=\"#{halves}\" x=\"10\" width=\"20\" height=\"20\"/></svg>"
    ],
    '…by an XLink href' => [
      'RB--/RB--/----/----',
      "<svg><image xlink:href=\"#{halves}\" width=\"20\" height=\"20\"/></svg>"
    ],
    '…of its own size' => [
      '-GG-/-GG-/----/----',
      "<svg><image href=\"#{url['<svg width="20" height="20"><rect width="20" height="20" fill="lime"/></svg>', '0 0 20 20']}\" x=\"10\"/></svg>"
    ],
    'a <feImage> in it' => [
      'RRBB/RRBB/RRBB/RRBB',
      "<svg><filter id=\"f\" x=\"0\" y=\"0\" width=\"1\" height=\"1\"><feImage href=\"#{halves}\"/></filter><rect width=\"40\" height=\"40\" filter=\"url(#f)\"/></svg>"
    ],
    '…of a subregion' => [
      '----/-RB-/----/----',
      "<svg><filter id=\"f\" x=\"0\" y=\"0\" width=\"1\" height=\"1\"><feImage href=\"#{halves}\" x=\"10\" y=\"10\" width=\"20\" height=\"10\" preserveAspectRatio=\"none\"/></filter><rect width=\"40\" height=\"40\" filter=\"url(#f)\"/></svg>"
    ],
    '…of an element' => [
      '-GG-/-GG-/----/----',
      '<svg><filter id="f" x="0" y="0" width="1" height="1"><feImage href="#e"/></filter><defs><rect id="e" x="10" width="20" height="20" fill="lime"/></defs><rect width="40" height="40" filter="url(#f)"/></svg>'
    ],
    'an XLink use' => [
      '-R--/----/B---/----',
      '<svg><defs><rect id="e" width="10" height="10"/></defs><use xlink:href="#e" x="10" fill="red"/><use href="#e" y="20" style="fill: blue"/></svg>'
    ],
    'a switch' => [
      'GGGG/GGGG/----/----',
      '<svg><switch><rect systemLanguage="xx" width="40" height="40" fill="red"/><rect width="40" height="20" fill="lime"/></switch></svg>'
    ],
    'an entity' => [
      'GGG-/GGG-/----/----',
      '<!DOCTYPE svg [<!ENTITY c "lime">]><svg><rect width="30" height="20" fill="&c;"/></svg>'
    ],
    'a sheet and an image of a URL' => [
      'K---/----/----/----',
      '<svg><style>@import url(x.css);</style><image href="/i.svg" width="40" height="40"/><rect width="10" height="10"/></svg>'
    ]
  }

  it 'draws what its sheets and its units say' do
    images  = cases.values.map {|_, svg| %(<img src="#{url[svg, '0 0 40 40']}">) }
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0;width:400px;font-size:0}img{width:40px;height:40px;background:#eee}</style>#{images.join}"]]
    })
    session.visit '/'
    raster = screenshot(session)
    found  = cases.keys.each_with_index.to_h {|name, i| [name, shown(raster, i % 10 * 40, i / 10 * 40)] }
    expect(found).to eq(cases.transform_values(&:first))
  end

  it 'has a natural size in units of its font' do
    sizes = [
      'width="2em" height="20" font-size="10"',
      'width="2rem" height="20" style="font-size:20px"',
      'width="2em" height="20"'
    ]
    images  = sizes.map {|attributes| %(<img src="data:image/svg+xml,#{ERB::Util.url_encode(%(<svg xmlns="http://www.w3.org/2000/svg" #{attributes}/>))}">) }
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{images.join}"]] })
    session.visit '/'
    expect(session.evaluate_script('[...document.images].map(image => image.naturalWidth)')).to eq([20, 40, 32])
  end

  # (…with no `load` or `error`, as Chrome: SVG 2 §15.4 has them of the "structurally external elements" alone, which a
  # `<feImage>` is none of; Firefox fires both at one, as both do at an `<image>`. Of the two Firefox
  # alone fetches the page for the element one names, and files that in the timeline)
  it "draws and loads a page's <feImage>" do
    region  = 'x=0 y=0 width=1 height=1'
    page    = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body{margin:0}svg,div{display:block;width:40px;height:40px;background:#eee}</style>
      <script>
        const heard = [];
        for (const type of ['load', 'error']) document.addEventListener(type, event => event.target.id && heard.push(`${type} ${event.target.id}`), true);
      </script>
      <svg><filter id=f1 #{region}><feImage id=a href="/halves.svg"/></filter><rect width=40 height=40 filter=url(#f1) /></svg>
      <svg><filter id=f2 #{region}><feImage id=b href="/none.svg"/></filter><rect width=40 height=40 filter=url(#f2) /></svg>
      <svg><filter id=f3 #{region}><feImage id=c href="#e"/></filter><defs><rect id=e x=10 width=20 height=20 fill=lime /></defs><rect width=40 height=40 filter=url(#f3) /></svg>
      <div style="filter:url(#f1)"></div>
      <svg><filter id=f4 #{region}><feImage id=d /></filter><rect width=40 height=40 filter=url(#f4) /></svg>
      <script>document.getElementById('d').setAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href', '/halves.svg?2')</script>
    HTML
    session = simulated_session(->(env) {
      case env['PATH_INFO']
      when '/'           then [200, {'content-type' => 'text/html'}, [page]]
      when '/halves.svg' then [200, {'content-type' => 'image/svg+xml'}, [CGI.unescapeURIComponent(halves.delete_prefix('data:image/svg+xml,'))]]
      else                    [404, {'content-type' => 'text/plain'}, ['']]
      end
    })
    session.visit '/'
    raster = screenshot(session)
    expect(Array.new(5) {|i| shown(raster, 0, i * 40) }).to eq([
      'RRBB/RRBB/RRBB/RRBB', '----/----/----/----', '-GG-/-GG-/----/----', 'RRBB/RRBB/RRBB/RRBB', 'RRBB/RRBB/RRBB/RRBB'
    ])
    expect(session.evaluate_script('heard')).to eq([])
  end

  it 'draws what a filter brings in from past its edges' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    session.visit '/'
    wide = '<filter id="f" filterUnits="userSpaceOnUse" x="-200" y="-20" width="400" height="120" color-interpolation-filters="sRGB">'
    seen = {
      "#{wide}<feGaussianBlur stdDeviation='10'/></filter><rect x='81' y='20' width='40' height='40' filter='url(#f)'/>"        => [75, 72],
      "#{wide}<feOffset dx='-60'/></filter><rect x='-41' y='20' width='181' height='40' filter='url(#f)'/>"                    => [75, 255],
      "<rect x='81' y='20' width='40' height='40' style='filter:blur(10px)'/>"                                                  => [75, 72],
      "<rect x='-41' y='20' width='162' height='40' style='filter:blur(5px)'/>"                                                 => [5, 255],
      "<rect x='90' y='20' width='40' height='40' style='filter:drop-shadow(-60px 0 0 black)'/>"                                => [50, 255]
    }
    read = session.evaluate_async_script(<<~JS, seen.map {|content, (x, _)| [content, x] })
      const [cases, done] = arguments;
      Promise.all(cases.map(async ([content, x]) => {
        const image = new Image();
        image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">${content}</svg>`);
        await image.decode();
        const context = Object.assign(document.createElement('canvas'), {width: 80, height: 80}).getContext('2d');
        context.drawImage(image, 0, 0);
        return context.getImageData(x, 40, 1, 1).data[3];
      })).then(done, error => done(String(error)));
    JS
    read.zip(seen) {|alpha, (content, (_, expected))| expect(alpha).to be_within(1).of(expected), content }
  end

  it "fills a filter's region to the picture's edges where the `viewBox` scales it from a corner of its own" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    session.visit '/'
    expect(session.evaluate_async_script(<<~JS)).to eq([255, 255, 255, 255])
      const done = arguments[0], image = new Image();
      image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60" viewBox="10 10 40 30">
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="50" height="50"><feFlood/></filter>
        <rect x="19" y="23" width="8" height="8" filter="url(#f)"/></svg>`);
      image.decode().then(() => {
        const context = Object.assign(document.createElement('canvas'), {width: 60, height: 60}).getContext('2d');
        context.drawImage(image, 0, 0);
        return [[1, 1], [58, 1], [1, 58], [58, 58]].map(([x, y]) => context.getImageData(x, y, 1, 1).data[3]);
      }).then(done, (error) => done(String(error)));
    JS
  end

  # (Figures of Firefox, and of Chrome where nothing round the filtered box reaches into the picture itself: it draws nothing of a
  # group whose content, unfiltered, is all out of it.)
  it 'draws what a filter brings in from past its edges in a group that is drawn apart' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    session.visit '/'
    wide     = '<filter id="f" filterUnits="userSpaceOnUse" x="-2000" y="-20" width="4000" height="120" color-interpolation-filters="sRGB">'
    filtered = {
      "#{wide}<feGaussianBlur stdDeviation='10'/></filter><rect x='81' y='20' width='40' height='40' filter='url(#f)'/>"    => [75, 72],
      "#{wide}<feOffset dx='-300'/></filter><rect x='310' y='20' width='60' height='40' filter='url(#f)'/>"                  => [40, 255],
      "#{wide}<feOffset dx='300'/></filter><rect x='-290' y='20' width='60' height='40' filter='url(#f)'/>"                  => [40, 255],
      "#{wide}<feFlood/></filter><rect x='1' y='20' width='60' height='40' filter='url(#f)'/>"                              => [75, 255],
      "<rect x='390' y='20' width='40' height='40' style='filter:drop-shadow(-360px 0 0 black)'/>"                           => [50, 255],
      "<rect x='1' y='20' width='60' height='40'/>"                                                                          => [30, 255]
    }
    apart    = ->(content) { "<g opacity='.999'><rect x='-400' width='1000' height='3'/>#{content}</g>" }
    groups   = {
      'none'     => ->(content) { content },
      'opacity'  => apart,
      'opacity³' => ->(content) { apart.(apart.(apart.(content))) },
      'clip'     => ->(content) { "<clipPath id='c'><rect x='-500' y='-500' width='1000' height='1000'/></clipPath><g clip-path='url(#c)'><rect x='-400' width='1000' height='3'/>#{content}</g>" }
    }
    cases = groups.flat_map {|name, group| filtered.map {|content, (x, alpha)| [name, group.(content), x, alpha] } }
    read  = session.evaluate_async_script(<<~JS, cases.map {|_, content, x, _| [content, x] })
      const [cases, done] = arguments;
      Promise.all(cases.map(async ([content, x]) => {
        const image = new Image();
        image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">${content}</svg>`);
        await image.decode();
        const context = Object.assign(document.createElement('canvas'), {width: 80, height: 80}).getContext('2d');
        context.drawImage(image, 0, 0);
        return context.getImageData(x, 40, 1, 1).data[3];
      })).then(done, error => done(String(error)));
    JS
    read.zip(cases) {|alpha, (name, content, _, expected)| expect(alpha).to be_within(1).of(expected), "#{name}: #{content}: #{alpha}" }
  end

  # (Both engines: a root of no namespace, or of another, is no SVG image.)
  it "is an image only with SVG's namespace" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    session.visit '/'
    read = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all([
        '<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"/>',
        '<s:svg xmlns:s="http://www.w3.org/2000/svg" width="30" height="20"/>',
        '<svg width="30" height="20"/>',
        '<svg xmlns="http://www.w3.org/1999/xhtml" width="30" height="20"/>'
      ].map(svg => new Promise(resolve => {
        const image = new Image();
        image.onload = () => resolve(image.naturalWidth);
        image.onerror = () => resolve('error');
        image.src = 'data:image/svg+xml,' + encodeURIComponent(svg);
      }))).then(done);
    JS
    expect(read).to eq([30, 30, 'error', 'error'])
  end

  # (…of 200 million pixels, which neither engine holds whole: both draw it as any other.)
  it 'is drawn on a canvas however large it is' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    session.visit '/'
    read = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const image = new Image();
      image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="10000">
        <rect width="10000" height="10000" fill="red"/><rect x="10000" width="10000" height="10000" fill="lime"/></svg>`);
      const drawn = draw => {
        const context = Object.assign(document.createElement('canvas'), {width: 40, height: 20}).getContext('2d');
        draw(context);
        return [10, 30].map(x => { const [r, g] = context.getImageData(x, 10, 1, 1).data; return r ? 'red' : g ? 'lime' : 'none'; }).join(' ');
      };
      image.decode().then(async () => {
        const small = await createImageBitmap(image, {resizeWidth: 40});
        const part = await createImageBitmap(image, 9980, 0, 40, 20);
        done([
          drawn(context => context.drawImage(image, 0, 0, 40, 20)),
          drawn(context => context.drawImage(image, 0, 0)),
          drawn(context => context.drawImage(image, 9980, 0, 40, 20, 0, 0, 40, 20)),
          drawn(context => {
            context.scale(40 / 20000, 20 / 10000);
            context.fillStyle = context.createPattern(image, 'repeat');
            context.fillRect(0, 0, 20000, 10000);
          }),
          `${small.width}x${small.height}`, drawn(context => context.drawImage(small, 0, 0)),
          `${part.width}x${part.height}`, drawn(context => context.drawImage(part, 0, 0))
        ]);
      }).catch(error => done(String(error)));
    JS
    expect(read).to eq(['red lime', 'red red', 'red lime', 'red lime', '40x20', 'red lime', '40x20', 'red lime'])
  end

  # Drawn in the viewport it is shown in, whatever its own size: one of no `viewBox` stretched from the size it has, on each axis
  # it has one — how far a 20 × 10 rectangle in it reaches, in a 60 × 40 `<img>`.
  it 'fills the viewport it is shown in' do
    reaches = {
      ''                                                              => [20, 10],
      'width="40"'                                                    => [30, 10],
      'width="40" height="20" preserveAspectRatio="xMinYMin"'         => [30, 20],
      'viewBox="0 0 40 20" preserveAspectRatio="xMinYMin" width="7"'  => [30, 15],
      'viewBox="0 0 40 20" preserveAspectRatio="none"'                => [30, 20]
    }
    images  = reaches.keys.map {|attributes|
      svg = %(<svg xmlns="http://www.w3.org/2000/svg" #{attributes}><rect width="20" height="10" fill="blue"/></svg>)
      %(<img width="60" height="40" src="data:image/svg+xml,#{ERB::Util.url_encode(svg)}">)
    }
    page    = %(<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0 } img { display: block }</style><body>#{images.join})
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    raster = screenshot(session)
    inked  = ->(x, y) { raster[x, y].first(3) == [0, 0, 255] }
    got    = reaches.keys.each_with_index.to_h {|attributes, i|
      top = i * 40
      [attributes, [(0...60).take_while {|x| inked.(x, top + 5) }.size, (0...40).take_while {|y| inked.(5, top + y) }.size]]
    }
    expect(got).to eq(reaches)
  end

  # (…a file it names is not read, whatever the URL)
  it 'draws no file' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']] })
    session.visit '/'
    file = File.join(__dir__, 'wpt/images/green.png')
    got  = session.evaluate_async_script(<<~JS, file)
      const [file, done] = arguments;
      const image = new Image();
      const images = [file, `file://${file}`].map((href) => `<image href="${href}" width="4" height="4"/>`);
      image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">${images.join('')}</svg>`);
      image.decode().then(() => {
        const context = document.createElement('canvas').getContext('2d');
        context.drawImage(image, 0, 0);
        done([...context.getImageData(1, 1, 1, 1).data]);
      });
    JS
    expect(got).to eq([0, 0, 0, 0])
  end

  it 'takes an image however deep it nests' do
    svg     = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'>#{'<g>' * 20_000}<rect width='40' height='40'/>#{'</g>' * 20_000}</svg>"
    session = simulated_session(lambda {|env|
      env['PATH_INFO'] == '/i.svg' ? [200, {'content-type' => 'image/svg+xml'}, [svg]] : [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img src="/i.svg">']]
    })
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([40, 255])
      (() => {
        const image = document.images[0], context = document.createElement('canvas').getContext('2d');
        context.drawImage(image, 0, 0);
        return [image.naturalWidth, context.getImageData(20, 20, 1, 1).data[3]];
      })()
    JS
  end
end
