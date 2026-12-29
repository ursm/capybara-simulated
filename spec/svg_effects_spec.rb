# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What the filters, the masks and the clips of an SVG element draw (ext/csim_native/src/svg_paint.rs). Every figure is Chrome 159's
# and Firefox 162's (2026-12-30), but where one is told apart.
RSpec.describe 'the effects of an SVG element' do
  define_method :raster_of do |cases, head = ''|
    page    = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><style>body{margin:0;background:#fff}svg,section{display:block;width:40px;height:40px}</style>#{head}
      #{cases.map {|body| body.start_with?('<section') ? body : "<svg>#{body}</svg>" }.join}
    HTML
    session = simulated_session(->(env) {
      env['PATH_INFO'] == '/' ? [200, {'content-type' => 'text/html'}, [page]] : [404, {'content-type' => 'text/plain'}, ['']]
    })
    session.visit '/'
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
  end

  named = {[255, 255, 255] => '-', [0, 0, 255] => 'B', [0, 255, 0] => 'G', [255, 0, 0] => 'R'}
  # The left and the right part of each square down the page.
  define_method :draws do |cases, head = ''|
    raster = raster_of(cases.keys, head)
    shown  = Array.new(cases.size) {|i| [8, 32].map {|x| named.fetch(raster[x, i * 40 + 20].first(3)) { raster[x, i * 40 + 20].first(3).inspect } }.join }
    expect(cases.keys.zip(shown).to_h).to eq(cases)
  end

  count  = 0
  # A square drawn through a `<filter>` of `primitives`.
  filter = ->(primitives, region: 'x="0" y="0" width="1" height="1"', square: 'fill="lime"', css: '') {
    id = "f#{count += 1}"
    %(<filter id="#{id}" #{region} color-interpolation-filters="sRGB">#{primitives}</filter><rect width="40" height="40" #{square} style="filter:#{css}url(##{id})"/>)
  }
  square = ->(attributes) { %(<rect width="40" height="40" fill="lime" #{attributes}/>) }

  describe 'a displacement map' do
    # (…a lime left half moved to the right by a map of one colour, where it may be read)
    half     = '<feFlood flood-color="lime" width="20" height="40" result="half"/>'
    displace = ->(map, more = '') { %(#{half}#{more}<feDisplacementMap in="half" in2="#{map}" scale="80" xChannelSelector="G" yChannelSelector="B"/>) }
    colour   = 'rgb(0%,25%,50%)'
    picture  = "data:image/svg+xml,#{ERB::Util.url_encode(%(<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="rgb(0,64,128)"/></svg>))}"

    # (…as the text and Firefox have the source graphic, where Chrome lets it be read but after a filter in the current colour; and an
    # image the page may read may be a map in both, which the text has no image be)
    it 'is none of what may tell what is on the page' do
      page = '<style>svg{color:rgb(0%,25%,50%)}</style>'
      draws({
        filter.(displace.('m', %(<feFlood flood-color="#{colour}" result="m"/>)))                                                    => '-G',
        filter.(displace.('m', %(<feImage href="#{picture}" result="m"/>)))                                                          => '-G',
        filter.(displace.('SourceGraphic'), square: %(fill="#{colour}"))                                                             => 'G-',
        filter.(displace.('SourceGraphic'), square: 'fill="currentcolor"')                                                           => 'G-',
        filter.(displace.('m', '<feFlood flood-color="currentcolor" result="m"/>'))                                                  => 'G-',
        filter.(displace.('m', '<feOffset in="SourceGraphic" result="m"/>'), square: %(fill="#{colour}"))                            => 'G-',
        filter.(displace.('SourceGraphic'), square: %(fill="#{colour}"), css: 'drop-shadow(0 0 0 currentcolor) ')                    => 'G-'
      }, page)
    end

    it 'goes the other way by a negative scale' do
      moved = ->(scale, x = 'R') {
        %(#{half}<feFlood flood-color="rgb(255,128,0)" result="m"/><feDisplacementMap in="half" in2="m" scale="#{scale}" xChannelSelector="#{x}" yChannelSelector="G"/>)
      }
      draws(filter.(moved.(-40)) => '-G', filter.(moved.(-40, 'A')) => '-G', filter.(moved.(40)) => '--')
    end

    it 'is by a scale in units of the bounding box' do
      moved = ->(scale) {
        filter.(%(<feFlood flood-color="lime" width=".5" height="1" result="half"/><feFlood flood-color="rgb(0%,100%,50%)" result="m"/><feDisplacementMap in="half" in2="m" scale="#{scale}" xChannelSelector="G" yChannelSelector="B"/>), region: 'x="0" y="0" width="1" height="1" primitiveUnits="objectBoundingBox"')
      }
      draws(moved.(0.5) => 'G-', moved.(1) => '--', moved.(-1) => '-G')
    end
  end

  # (…a `<foreignObject>` of no size, hidden: Firefox, where Chrome draws it; a hidden `<image>`: Firefox, where Chrome doesn't)
  it 'filters what draws nothing itself' do
    head   = '<svg style="position:absolute"><filter id="u" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><feFlood flood-color="blue"/></filter><filter id="b" x="0" y="0" width="1" height="1"><feFlood flood-color="blue"/></filter></svg>'
    hidden = 'fill="red" width="40" height="40" visibility="hidden"'
    draws({
      "<rect #{hidden} filter='url(#u)'/>"                                           => 'BB',
      "<rect #{hidden} filter='url(#b)'/>"                                           => 'BB',
      "<g filter='url(#b)'><rect #{hidden}/></g>"                                    => 'BB',
      "<g filter='url(#u)'/>"                                                        => 'BB',
      "<g filter='url(#b)'/>"                                                        => '--',
      "<text y='30' font-size='30' visibility='hidden' filter='url(#u)'>AAA</text>"  => 'BB',
      "<rect filter='url(#u)'/>"                                                     => '--',
      "<image width='40' height='0' filter='url(#u)'/>"                              => '--',
      "<use visibility='hidden' filter='url(#u)'/>"                                  => 'BB'
    }, head)
  end

  it 'clips and masks what a filter alone draws' do
    head = '<svg style="position:absolute"><filter id="u" filterUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><feFlood flood-color="blue"/></filter><clipPath id="half"><rect width="20" height="40"/></clipPath><clipPath id="two"><rect width="30" height="40" clip-path="url(#half)"/><rect width="20" height="40"/></clipPath></svg>'
    draws({
      '<g clip-path="url(#two)" filter="url(#u)"/>'                                                            => 'B-',
      '<rect visibility="hidden" width="40" height="40" clip-path="url(#two)" filter="url(#u)"/>'              => 'B-',
      '<g style="mask-image:linear-gradient(black,black)" filter="url(#u)"/>'                                  => '--'
    }, head)
  end

  it 'keeps an offset, and a morphology, in its subregion' do
    strip = ->(width) { %(<feOffset x="20" width="#{width}"/>) }
    draws(
      filter.('<feOffset width="20" height="40"/>')                                                                    => 'G-',
      filter.(%(#{strip.(2)}<feMorphology operator="dilate" radius="12" x="0" width="40"/>))                             => 'GG',
      filter.(%(#{strip.(2)}<feMorphology operator="dilate" radius="11" x="0" width="40"/>))                             => '-G',
      filter.(%(<feOffset width="20"/><feMorphology operator="erode" radius="9" x="0" width="40"/>))                    => '--',
      filter.('<feMorphology radius="7"/>')                                                                            => 'GG',
      filter.('<feMorphology radius="9"/>')                                                                            => '--',
      filter.('<feMorphology radius="9 0"/>')                                                                          => '--',
      filter.('<feMorphology radius="7 0"/>')                                                                          => 'GG',
      filter.('<feMorphology radius="0 21"/>')                                                                         => '--',
      filter.('<feMorphology radius="-1 21"/>')                                                                        => '--'
    )
  end

  it 'takes a subregion in units of the bounding box, markers and all left out of that' do
    marker = '<marker id="k" overflow="visible" markerUnits="userSpaceOnUse"><rect x="-20" width="20" height="40" fill="lime"/></marker>'
    path   = ->(attributes) { %(<path d="M20 0H40V40H20z" fill="lime" marker-start="url(#k)" #{attributes}/>) }
    draws(
      filter.('<feFlood flood-color="blue" x=".5" y="0" width=".5" height="1"/>', region: 'x="0" y="0" width="1" height="1" primitiveUnits="objectBoundingBox"') => '-B',
      %(#{marker}#{path.('')})                                                                                         => 'GG',
      %(<clipPath id="c" clipPathUnits="objectBoundingBox"><rect width="1" height="1"/></clipPath>#{path.('clip-path="url(#c)"')}) => '-G',
      %(<g clip-path="url(#c)">#{path.('')}</g>)                                                                       => '-G',
      %(<mask id="m" x="0" y="0" width="1" height="1" maskContentUnits="objectBoundingBox"><rect width="1" height="1" fill="white"/></mask>#{path.('mask="url(#m)"')}) => '-G',
      %(<filter id="f" x="0" y="0" width="1" height="1"><feFlood flood-color="blue"/></filter>#{path.('filter="url(#f)"')}) => '-B'
    )
  end

  # The pixels of each square's middle, a step of a colour from what is given.
  define_method :colours do |cases|
    raster = raster_of(cases.keys)
    cases.each_with_index do |(body, colour), i|
      expect(raster[20, i * 40 + 20].first(3)).to match(colour.map {|c| be_within(1).of(c) }), body
    end
  end

  it 'convolves by a divisor of none, and adds a bias' do
    colours(
      filter.('<feConvolveMatrix order="1" kernelMatrix="1" divisor="0"/>')                                                     => [0, 255, 0],
      filter.('<feConvolveMatrix order="3" kernelMatrix="0 0 0 0 4 0 0 0 0" divisor="8"/>')                                    => [127, 255, 127],
      filter.('<feConvolveMatrix order="1" kernelMatrix=".5" divisor="1" bias=".25" preserveAlpha="true"/>')                   => [64, 191, 64],
      # (…to each premultiplied component)
      filter.('<feConvolveMatrix order="1" kernelMatrix=".5" divisor="1" bias=".25"/>', square: 'fill="green"')                => [128, 192, 128]
    )
  end

  # (…Firefox; Chrome a step less of a transfer function's)
  it 'rounds the colours a filter makes' do
    raster = raster_of([
      filter.('<feColorMatrix values=".5 0 0 0 0 0 .5 0 0 0 0 0 .5 0 0 0 0 0 1 0"/>', square: 'fill="#fff"'),
      filter.('<feComponentTransfer><feFuncR type="linear" slope=".5"/><feFuncG type="linear" slope=".5"/><feFuncB type="linear" slope=".5"/></feComponentTransfer>', square: 'fill="#fff"')
    ])
    expect([20, 60].map {|y| raster[20, y].first(3) }).to eq([[128, 128, 128]] * 2)
  end

  describe 'a mask of an image' do
    half    = 'linear-gradient(90deg,black 50%,transparent 50%)'
    picture = "url(&quot;data:image/svg+xml,#{ERB::Util.url_encode('<svg xmlns="http://www.w3.org/2000/svg" width="20" height="40"><rect width="20" height="40"/></svg>')}&quot;)"
    masked  = ->(style) { square.(%(style="#{style}")) }

    it 'masks it as it does a box' do
      draws(
        masked.("mask-image:#{half}")                                                                                         => 'G-',
        square.(%(mask="#{half}"))                                                                                            => 'G-',
        masked.("mask:#{picture} no-repeat")                                                                                  => 'G-',
        masked.("mask:#{picture}")                                                                                            => 'GG',
        %(<g style="mask-image:#{half}">#{square.('')}</g>)                                                                   => 'G-',
        masked.('mask:linear-gradient(90deg,white 50%,black 50%) luminance')                                                  => 'G-',
        %(<mask id="w" maskContentUnits="objectBoundingBox"><rect width="1" height="1" fill="white"/></mask>#{masked.("mask:url(#w),#{half};mask-composite:intersect")}) => 'G-',
        %(<rect x="20" width="20" height="40" fill="lime" style="mask:#{half} view-box"/>)                                    => '--',
        %(<rect x="10" width="20" height="40" fill="lime" stroke="lime" stroke-width="20" style="mask-image:linear-gradient(black,black);mask-clip:fill-box"/>) => '--',
        %(<rect x="10" width="20" height="40" fill="lime" stroke="lime" stroke-width="20" style="mask-image:linear-gradient(black,black);mask-clip:no-clip"/>) => 'GG',
        %(<g transform="scale(2)"><rect width="20" height="20" fill="lime" style="mask:linear-gradient(black,black) 0 0/10px 20px no-repeat"/></g>) => 'G-',
        '<text y="30" font-size="60" fill="lime" style="mask-image:linear-gradient(transparent,transparent)">XXX</text>'     => '--'
      )
    end

    # (…where css-masking-1 §7.1 has "an image layer of transparent black", as it is to a CSS box. Of several with none to show, and
    # beside one that has: the text and Chrome, where Firefox leaves the element unmasked)
    it 'is none, of one alone that has none to show' do
      draws(
        masked.('mask-image:url(/none.png)')                       => 'GG',
        masked.('mask-image:url(#none)')                           => 'GG',
        masked.('mask-image:url(invalid://nonexistent)')           => 'GG',
        masked.('mask-image:url(/none.png),url(/no.png)')          => '--',
        masked.("mask-image:url(#none),#{half}")                   => 'G-',
        masked.("mask-image:none,#{half}")                         => 'G-',
        '<section style="background:lime;mask-image:url(/none.png)"></section>' => '--'
      )
    end

    # (…a line's fill box has no height)
    it 'shows nothing of an image in an empty box, and all of a <mask> there' do
      line = ->(style) { %(<path d="M0 20H40" stroke="lime" stroke-width="40" style="#{style}"/>) }
      draws(
        line.("mask-image:#{half}")                          => '--',
        line.("mask-image:#{half};mask-origin:stroke-box")   => 'G-',
        line.("mask-image:#{half};mask-origin:view-box")     => 'G-',
        line.("mask-image:#{half};mask-size:40px 40px")      => 'G-',
        %(<mask id="a" maskUnits="userSpaceOnUse" width="40" height="40"><rect width="20" height="40" fill="white"/></mask>#{line.('mask-image:url(#a),url(#a)')}) => 'G-'
      )
    end

    it 'is by the mask-mode of each that refers to it' do
      mask = '<mask id="black"><rect width="40" height="40"/></mask>'
      draws(%(#{mask}#{masked.('mask:url(#black) alpha')}) => 'GG', masked.('mask:url(#black) luminance') => '--', masked.('mask:url(#black)') => '--')
    end
  end

  describe 'a clip' do
    it 'is all its children leave, one that is clipped itself among them' do
      clips = '<clipPath id="half"><rect width="20" height="40"/></clipPath><clipPath id="two"><rect width="30" height="40" clip-path="url(#half)"/><rect width="20" height="40"/></clipPath>'
      draws(
        clips + square.('clip-path="url(#two)"')                                                                              => 'G-',
        %(<mask id="all"><rect width="40" height="40" fill="white"/></mask>#{square.('clip-path="url(#two)" mask="url(#all)"')}) => 'G-'
      )
    end

    it 'is a basic shape of the stroke box where it names none' do
      stroked = ->(clip) { %(<rect x="10" width="20" height="40" fill="lime" stroke="lime" stroke-width="20" style="clip-path:#{clip}"/>) }
      left    = 'polygon(0 0,50% 0,50% 100%,0 100%)'
      draws(stroked.('inset(0)') => 'GG', stroked.(left) => 'G-', stroked.("#{left} stroke-box") => 'G-', stroked.("#{left} fill-box") => '--')
    end

    it 'is in the user space of a <foreignObject>' do
      foreign = ->(clip) { %(<foreignObject x="5" width="35" height="40" style="clip-path:#{clip}"><div style="background:lime;height:40px"></div></foreignObject>) }
      draws(
        %(<clipPath id="left"><rect width="20" height="40"/></clipPath>#{foreign.('url(#left)')})                             => 'G-',
        foreign.('inset(0 20px 0 0) view-box')                                                                                => 'G-',
        foreign.('inset(0 0 0 20px) view-box')                                                                                => '-G'
      )
    end
  end

  # (…of a `<filter>` in an `<svg>` that is `display: none`: SVG 2 and Chrome, where Firefox applies none)
  it 'filters a box by a filter that is not displayed' do
    head = '<svg style="display:none"><filter id="blue" color-interpolation-filters="sRGB"><feColorMatrix values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 1 0"/></filter></svg>'
    draws({
      '<section style="background:lime;filter:url(#blue)"></section>'                                                          => 'BB',
      '<section style="background:lime"><div style="height:40px;backdrop-filter:url(#blue)"></div></section>'                  => 'BB'
    }, head)
  end

  # (…which filter-effects-2 §2 applies to graphics elements too)
  it 'leaves what is behind a shape as it is, whatever its backdrop-filter' do
    draws('<rect width="40" height="40" fill="red"/><rect width="40" height="40" fill="none" style="backdrop-filter:invert(1)"/>' => 'RR')
  end

  it 'loads the font a text is clipped or masked by' do
    font     = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))
    requests = []
    session  = simulated_session(->(env) {
      requests << env['PATH_INFO']
      next [200, {'content-type' => 'font/ttf'}, [font]] unless env['PATH_INFO'] == '/'

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><style>@font-face{font-family:A;src:url(/a.ttf)}@font-face{font-family:B;src:url(/b.ttf)}@font-face{font-family:C;src:url(/c.ttf)}</style>
        <svg><clipPath id="c"><text font-family="A">X</text></clipPath><defs><mask id="m"><text font-family="B">X</text></mask><text font-family="C">X</text></defs>
        <rect width="40" height="40" clip-path="url(#c)" mask="url(#m)"/></svg>
      HTML
    })
    session.visit '/'
    session.evaluate_async_script('document.fonts.ready.then(() => setTimeout(arguments[0], 20))')
    expect(requests).to contain_exactly('/', '/a.ttf', '/b.ttf')
  end

  # (…Chrome and Firefox draw one of 12000px square as any, wherever it starts; the larger ones with fewer pixels, so that what is
  # small in them is a blur or nothing: not followed)
  it 'fills with what is shown of a tile too large to draw' do
    tile = ->(id, attributes, side = 40) { %(<pattern id="#{id}" #{attributes}><rect width="#{side}" height="#{side}" fill="blue"/></pattern><rect width="20" height="40" fill="lime"/><rect x="20" width="20" height="40" fill="url(##{id})"/>) }
    user = ->(id, attributes, side = 40) { tile.(id, %(patternUnits="userSpaceOnUse" #{attributes}), side) }
    draws(
      user.('p1', 'width="40" height="40"')                                                         => 'GB',
      user.('p2', 'width="12000" height="12000"')                                                   => 'GB',
      user.('p3', 'width="40" height="4e6"')                                                        => 'GB',
      user.('p4', 'width="1e6" height="1e6"')                                                       => 'GB',
      user.('p5', 'width="4000" height="400" patternTransform="scale(100)"')                        => 'GB',
      tile.('p6', 'width="1e5" height="1e5"')                                                       => 'GB',
      tile.('pb', 'width="600" height="600" patternContentUnits="objectBoundingBox"')               => 'GB',
      user.('p7', 'x="-5e5" y="-5e5" width="1e6" height="1e6"', '1e6')                              => 'GB',
      user.('p8', 'viewBox="0 0 40 40" width="1e6" height="1e6"')                                   => 'GB',
      # (…where one tile ends and the next begins)
      user.('p9', 'x="-19975" width="20000" height="20000"')                                        => 'GB',
      %(<image width="40" height="40" href="data:image/svg+xml,#{ERB::Util.url_encode(%(<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">#{user.('pa', 'width="1e6" height="1e6"')}</svg>))}"/>) => 'GB'
    )
  end

  # (…its box one that a move which draws nothing is no part of, and a flat one none: Chrome and Firefox)
  it 'takes the units of a pattern of the box that is drawn' do
    pattern = ->(id, attributes, width) { %(<pattern id="#{id}" #{attributes}><rect width="#{width}" height="40" fill="blue"/></pattern>) }
    boxed   = 'patternUnits="userSpaceOnUse" width="20" height="20" patternContentUnits="objectBoundingBox"'
    draws(
      %(#{pattern.('b1', 'width=".5" height="1"', 5)}<path d="M0 0M20 0H40V40H20Z" fill="url(#b1)"/>) => '-B',
      %(#{pattern.('b2', boxed, 20)}<path d="M0 20H40" stroke="url(#b2)" stroke-width="40"/>)         => '--'
    )
  end

  it 'clips a document of its own to its size, whatever its overflow' do
    svg     = '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" overflow="visible"><rect x="50" y="50" width="90" height="72" fill="lime"/></svg>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'image/svg+xml'}, [svg]] })
    session.visit '/'
    Dir.mktmpdir do |dir|
      path   = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      raster = Raster.read(path)
      expect([[60, 60], [120, 60], [60, 110]].map {|at| raster[*at].first(3) }).to eq([[0, 255, 0], [255, 255, 255], [255, 255, 255]])
    end
  end
end
