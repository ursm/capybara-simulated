# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# An `<svg>`'s graphics in a screenshot (ext/csim_native/src/svg_paint.rs): a few pixels of each shape, well inside or
# outside its edges — antialiasing is the renderer's own. Every colour is the one Chrome 158 has at that pixel; Firefox's
# are the same where the example does not say otherwise.
RSpec.describe 'painted SVG' do
  def white = [255, 255, 255]
  def black = [0, 0, 0]

  def painted(body, css: '')
    html = %(<!doctype html><meta charset=utf-8><style>body{margin:0;font:16px "Liberation Sans"}svg{display:block}#{css}</style>#{body})
    Capybara.register_driver(:sim_svg) {|a| Capybara::Simulated::Driver.new(a, viewport: [240, 200]) }
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }, mode: :sim_svg)
    session.visit '/'
    Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'shot.png'))) }
  end

  # The colours at `points` are `colors`, each channel within `tolerance`.
  def expect_pixels(image, expected, tolerance: 3)
    off = expected.reject {|(x, y), color| image[x, y].first(3).zip(color).all? {|a, b| (a - b).abs <= tolerance } }
    expect(off.to_h {|(x, y), color| [[x, y], {is: image[x, y].first(3), chrome: color}] }).to eq({})
  end

  it 'paints the basic shapes and a path, filled and stroked' do
    image = painted(<<~HTML)
      <svg width=240 height=200>
        <rect x=10 y=10 width=40 height=30 rx=15 fill=green />
        <circle cx=80 cy=25 r=15 fill=none stroke=red stroke-width=6 />
        <ellipse cx=130 cy=25 rx=20 ry=8 fill="rgb(0 0 255 / .5)"/>
        <line x1=10 y1=60 x2=50 y2=60 stroke=purple stroke-width=8 />
        <polyline points="70,50 90,70 110,50" fill=orange />
        <polygon points="130,50 170,50 150,80" fill=teal />
        <path d="M10 90h50v50h-50z M20 100h30v30h-30z" fill-rule=evenodd />
        <path d="M80 90h50v50h-50z M90 100h30v30h-30z"/>
      </svg>
    HTML
    expect_pixels(image, {
      [30, 25]  => [0, 128, 0],
      [11, 11]  => white,
      [80, 25]  => white,
      [65, 25]  => [255, 0, 0],
      [130, 25] => [127, 127, 255],
      [30, 57]  => [128, 0, 128],
      [90, 55]  => [255, 165, 0],
      [150, 60] => [0, 128, 128],
      [15, 95]  => black,
      [35, 115] => white,
      [105, 115] => black
    })
  end

  # Presentation attributes are the cascade's lowest rules; `currentColor` and a custom property are the element's own.
  it 'paints each shape as the cascade styles it' do
    image = painted(<<~HTML, css: '.icon{color:#dc143c} .t{fill:#0a0} g{--c:#00f} .v{fill:var(--c)} .none{stroke:none}')
      <svg class=icon width=240 height=60 fill=none stroke=currentColor stroke-width=10>
        <path d="M0 20h40"/><rect class=t x=50 width=30 height=30 fill=red stroke=none />
        <g><rect class=v x=90 width=30 height=30 stroke=none /></g>
        <path class=none d="M130 20h40"/><path d="M180 20h40" stroke-width=2 style="stroke-width:16px;stroke:#088"/>
        <rect y=40 width=30 height=20 visibility=hidden fill=red /><rect x=50 y=40 width=30 height=20 display=none fill=red />
      </svg>
    HTML
    expect_pixels(image, {
      [20, 17]  => [220, 20, 60],
      [65, 15]  => [0, 170, 0],
      [105, 15] => [0, 0, 255],
      [150, 20] => white,
      [200, 14] => [0, 136, 136],
      [15, 50]  => white,
      [65, 50]  => white
    })
  end

  it 'draws a stroke with its dashes, caps, joins and the units they are in' do
    image = painted(<<~HTML)
      <svg width=240 height=200 stroke=black stroke-width=10 fill=none>
        <path d="M10 10h80" stroke-dasharray="20 10"/><path d="M110 10h80" stroke-dasharray="20 10" stroke-dashoffset=20 />
        <path d="M10 30h80" stroke-dasharray="1 1" pathLength=4 />
        <path d="M20 60h20" stroke-linecap=round /><path d="M70 60h20" stroke-linecap=square /><path d="M120 60h20"/>
        <path d="M10 130v-30h30"/><path d="M60 130v-30h30" stroke-linejoin=round /><path d="M110 130v-30h30" stroke-linejoin=bevel />
        <svg x=0 y=140 width=100 height=50 viewBox="0 0 10 50" preserveAspectRatio=none><path d="M5 0V50" vector-effect=non-scaling-stroke /></svg>
      </svg>
    HTML
    expect_pixels(image, {
      [20, 10]  => black,
      [35, 10]  => white,
      [115, 10] => white,
      [125, 10] => black,
      [20, 30]  => black,
      [40, 30]  => white,
      [60, 30]  => black,
      [17, 60]  => black,
      [15, 55]  => white,
      [66, 56]  => black,
      [117, 60] => white,
      [6, 96]   => black,
      [55, 95]  => white,
      [58, 98]  => black,
      [106, 96] => white,
      [50, 165] => black,
      [40, 165] => white,
      [60, 165] => white
    })
  end

  # (…its tiles from their own corner, and their edges as sharp as unmirrored)
  it 'fills a mirrored shape from a pattern' do
    image = painted(<<~HTML)
      <svg width=240 height=100><pattern id=p patternUnits=userSpaceOnUse x=10 y=20 width=50 height=50><rect width=20 height=20 fill=red /><rect x=20 y=20 width=30 height=30 fill=blue /></pattern>
        <rect width=100 height=100 fill="url(#p)"/><rect width=100 height=100 fill="url(#p)" transform="matrix(-1 0 0 1 220 0)"/></svg>
    HTML
    differing = (0...100).to_a.product((0...100).to_a).count {|x, y| image[x, y] != image[219 - x, y] }
    expect(differing).to eq(0)
    expect_pixels(image, {[209, 20] => [255, 0, 0], [190, 39] => [255, 0, 0], [189, 40] => [0, 0, 255], [189, 39] => white}, tolerance: 0)
  end

  it 'fills from gradients and patterns, and their fallback' do
    image = painted(<<~HTML)
      <svg width=240 height=200><defs>
        <linearGradient id=lg><stop stop-color=red /><stop offset=1 style="stop-color:blue"/></linearGradient>
        <linearGradient id=down href="#lg" x2=0 y2=1 /><linearGradient id=user href="#lg" gradientUnits=userSpaceOnUse x1=0 x2=200 />
        <radialGradient id=rg><stop stop-color=yellow /><stop offset=1 stop-color=green stop-opacity=.5 /></radialGradient>
        <pattern id=dots width=20 height=20 patternUnits=userSpaceOnUse><rect width=10 height=10 fill=teal /></pattern></defs>
        <rect width=100 height=40 fill="url(#lg)"/><rect x=120 width=40 height=40 fill="url(#down)"/>
        <rect x=0 y=50 width=100 height=40 fill="url(#user)"/><rect x=120 y=50 width=40 height=40 fill="url(#rg)"/>
        <rect y=100 width=100 height=40 fill="url(#dots)"/>
        <rect x=120 y=100 width=40 height=40 fill="url(#gone) lime"/><rect x=170 y=100 width=40 height=40 fill="url(#gone)"/>
      </svg>
    HTML
    expect_pixels(image, {
      [2, 20]   => [249, 0, 6],
      [50, 20]  => [126, 0, 129],
      [97, 20]  => [6, 0, 249],
      [140, 2]  => [239, 0, 16],
      [140, 37] => [16, 0, 239],
      [99, 70]  => [128, 0, 127],
      [140, 70] => [246, 250, 5],
      [121, 51] => [127, 191, 127],
      [5, 105]  => [0, 128, 128],
      [15, 105] => white,
      [25, 125] => [0, 128, 128],
      [140, 120] => [0, 255, 0],
      [190, 120] => white
    }, tolerance: 4)
  end

  # A group's opacity is of what it paints as one: no overlap shows through.
  it 'composes a group: its opacity, transform, clip, mask and filter' do
    image = painted(<<~HTML)
      <svg width=240 height=200>
        <g opacity=.5><rect width=30 height=30 fill=red /><rect x=15 y=15 width=30 height=30 fill=blue /></g>
        <g transform="translate(80 20) rotate(45)"><rect x=-10 y=-10 width=20 height=20 fill=olive /></g>
        <rect x=120 y=10 width=20 height=20 style="transform:translateX(30px) scale(2);transform-box:fill-box;transform-origin:0 0" fill=gray />
        <clipPath id=round><circle cx=30 cy=80 r=20 /></clipPath><rect x=0 y=50 width=60 height=60 fill=teal clip-path="url(#round)"/>
        <clipPath id=half clipPathUnits=objectBoundingBox><rect width=.5 height=1 /></clipPath><rect x=70 y=60 width=40 height=40 fill=navy clip-path="url(#half)"/>
        <rect x=120 y=60 width=40 height=40 fill=purple style="clip-path:inset(0 0 50% 0)"/>
        <mask id=hole><rect width=240 height=200 fill=white /><circle cx=30 cy=140 r=10 /></mask><rect y=120 width=60 height=40 fill=brown mask="url(#hole)"/>
        <mask id=soft style="mask-type:alpha"><rect x=70 y=120 width=60 height=40 opacity=.5 /></mask><rect x=70 y=120 width=60 height=40 mask="url(#soft)"/>
        <filter id=flood><feFlood flood-color=lime /></filter><rect x=140 y=120 width=40 height=40 filter="url(#flood)" fill=red />
      </svg>
    HTML
    expect_pixels(image, {
      [5, 5]    => [255, 127, 127],
      [22, 22]  => [127, 127, 255],
      [80, 9]   => [128, 128, 0],
      [70, 10]  => white,
      [125, 20] => white,
      [185, 45] => [128, 128, 128],
      [30, 65]  => [0, 128, 128],
      [5, 55]   => white,
      [80, 80]  => [0, 0, 128],
      [100, 80] => white,
      [140, 70] => [128, 0, 128],
      [140, 90] => white,
      [30, 140] => white,
      [10, 140] => [165, 42, 42],
      [100, 140] => [127, 127, 127],
      [160, 140] => [0, 255, 0]
    })
  end

  it 'maps a viewBox to its viewport, and clips to it' do
    image = painted(<<~HTML)
      <svg width=100 height=50 viewBox="0 0 10 10"><rect width=10 height=10 fill=red /></svg>
      <svg width=100 height=50 viewBox="0 0 10 10" preserveAspectRatio="xMinYMin slice"><rect y=4 width=10 height=6 fill=blue /></svg>
      <svg width=100 height=50 viewBox="0 0 10 10" preserveAspectRatio=none><rect width=5 height=10 fill=green /></svg>
      <svg width=50 height=30 style="overflow:visible"><rect x=40 width=40 height=20 fill=teal /><svg x=100 width=20 height=20><rect width=60 height=20 /></svg></svg>
    HTML
    expect_pixels(image, {
      [10, 25]  => white,
      [50, 25]  => [255, 0, 0],
      [85, 25]  => white,
      [50, 85]  => white,
      [50, 95]  => [0, 0, 255],
      [110, 95] => white,
      [40, 125] => [0, 128, 0],
      [60, 125] => white,
      [70, 160] => [0, 128, 128],
      [110, 160] => black,
      [130, 160] => white
    })
  end

  # What a `<use>` references inherits from the `<use>`, not from where it was written (SVG 2 §5.6.1).
  it 'paints a referenced symbol as its use styles it' do
    image = painted(<<~HTML)
      <svg style="display:none" fill=red><symbol id=icon viewBox="0 0 10 10"><rect width=10 height=5 /></symbol><g id=pair><rect width=20 height=20 /><rect x=30 width=20 height=20 fill=lime /></g></svg>
      <svg width=240 height=100 color=navy><use href="#icon" width=40 height=40 fill=currentColor />
        <use xlink:href="#icon" x=50 width=40 height=40 fill=orange opacity=.5 /><use href="#pair" x=100 y=10 fill=purple /><use id=self href="#self"/></svg>
    HTML
    expect_pixels(image, {
      [20, 10]  => [0, 0, 128],
      [20, 30]  => white,
      [70, 10]  => [255, 210, 127],
      [110, 20] => [128, 0, 128],
      [140, 20] => [0, 255, 0]
    })
  end

  it 'draws the markers of a path at its vertices' do
    image = painted(<<~HTML)
      <svg width=240 height=100><marker id=box markerWidth=10 markerHeight=10 refX=5 refY=5 markerUnits=userSpaceOnUse><rect width=10 height=10 fill=blue /></marker>
        <marker id=arrow viewBox="0 0 10 10" refX=0 refY=5 markerWidth=5 markerHeight=5 orient=auto><path d="M0 0L10 5L0 10z" fill=red /></marker>
        <polyline points="20,20 60,60 100,20" fill=none stroke=black marker-start="url(#box)" marker-mid="url(#box)"/>
        <path d="M150 20V50" stroke=black stroke-width=4 marker-end="url(#arrow)"/></svg>
    HTML
    expect_pixels(image, {
      [17, 23]  => [0, 0, 255],
      [57, 63]  => [0, 0, 255],
      [104, 17] => white,
      [150, 60] => [255, 0, 0],
      [143, 52] => [255, 0, 0],
      [143, 66] => white
    })
  end

  # (…a picture of two pixels, red and blue)
  it 'draws an image fitted to its rectangle' do
    png   = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAAD0lEQVQI12P4z8DAwPAfAAcAAf921adgAAAAAElFTkSuQmCC'
    image = painted(%(<svg width=240 height=100><image href="#{png}" width=80 height=80 preserveAspectRatio=none /><image href="#{png}" x=100 width=80 height=80 /></svg>))
    expect_pixels(image, {
      [5, 5]    => [255, 0, 0],
      [75, 75]  => [0, 0, 255],
      [105, 5]  => white,
      [105, 40] => [255, 0, 0],
      [175, 40] => [0, 0, 255]
    })
  end

  # …filled, stroked and anchored; a run of its own turned by its transform, as no HTML text is yet.
  it "paints a text's glyphs" do
    image = painted(<<~HTML)
      <svg width=240 height=200><text x=120 y=40 font-size=40 text-anchor=middle fill=red>HH</text>
        <text x=10 y=90 font-size=40><tspan fill=blue>I</tspan><tspan dx=20 fill=green>I</tspan></text>
        <text transform="translate(100 60) rotate(90)" font-size=40 font-weight=bold>I</text>
        <text x=10 y=150 font-size=60 font-weight=bold fill=none stroke=teal stroke-width=4>I</text></svg>
    HTML
    columns = ->(rows, hit) { (0...240).select {|x| rows.any? {|y| hit.(image[x, y].first(3)) } } }
    red     = columns.(20..30, ->((r, g, _)) { r > 200 && g < 100 })
    expect([red.first, red.last]).to match([be_within(2).of(95), be_within(2).of(144)])
    expect(columns.(75..80, ->((r, _, b)) { b > 200 && r < 100 }).first).to be_within(1).of(14)
    expect(columns.(75..80, ->((r, g, _)) { g.between?(100, 140) && r < 60 }).first).to be_within(1).of(45)
    # (…the bar of a bold `I`, 8 high and 28 long, lying down)
    expect_pixels(image, {[115, 65] => black, [125, 65] => black, [115, 80] => white})
    expect_pixels(image, {[18, 130] => white, [14, 130] => [0, 128, 128]}, tolerance: 60)
  end

  # …along a path, those off its end left out, stretched to a `textLength`, and upright in a vertical line. (Chrome's figures.)
  it "paints a text's glyphs where its layout sets them" do
    image = painted(<<~HTML, css: 'text{font-size:40px;font-weight:bold}')
      <svg width=240 height=200><path id=down d="M100 20V100" fill=none /><text><textPath href="#down" startOffset=60>I I</textPath></text>
        <text x=10 y=180 textLength=100 lengthAdjust=spacingAndGlyphs>I</text>
        <text x=200 y=100 style="writing-mode:vertical-rl;text-orientation:upright">I</text></svg>
    HTML
    expect_pixels(image, {
      [115, 85] => black, [115, 70] => white, [115, 107] => white,
      [60, 165] => black, [45, 165] => black, [15, 165] => white,
      [200, 115] => black, [200, 128] => black, [188, 120] => white, [212, 120] => white
    })
  end

  # The boxes in a `<foreignObject>` are of the picture its containers make: faded, masked and covered with the rest of it.
  it "composes a foreignObject's content with its containers" do
    image = painted(<<~HTML, css: '.a{height:40px;background:#00f}.b{position:relative;z-index:9;left:20px;top:-20px;width:40px;height:40px;background:#f00}')
      <svg width=240 height=200><g opacity=.5><rect width=30 height=30 fill=lime /><foreignObject x=10 y=10 width=80 height=80><div class=a></div><div class=b></div></foreignObject></g>
        <rect x=40 y=40 width=20 height=20 fill=black />
        <mask id=m><rect x=100 width=20 height=100 fill=white /></mask><g mask="url(#m)"><foreignObject x=100 width=60 height=40><div class=a></div></foreignObject></g></svg>
    HTML
    expect_pixels(image, {
      [5, 5]    => [127, 255, 127],
      [20, 20]  => [127, 127, 255],
      [35, 35]  => [255, 127, 127],
      [50, 50]  => black,
      [110, 20] => [0, 0, 255],
      [140, 20] => white
    })
  end

  # The `<svg>` is a box of the page's: turned, clipped, scrolled and stacked with the others.
  it 'paints its picture where its box paints' do
    image = painted(<<~HTML, css: '.w{position:absolute}')
      <div class=w style="left:50px;top:10px;transform:rotate(90deg);transform-origin:0 0"><svg width=60 height=30><rect width=30 height=30 fill=red /><rect x=30 width=60 height=30 fill=blue /></svg></div>
      <div class=w style="left:80px;top:10px;width:40px;height:40px;overflow:hidden;border-radius:20px"><svg width=100 height=100><rect width=100 height=100 fill=teal /></svg></div>
      <svg class=w style="left:140px;top:10px" width=40 height=40><rect width=40 height=40 /></svg><div class=w style="left:150px;top:20px;width:10px;height:10px;background:lime"></div>
      <svg class=w style="left:20px;top:100px;border:5px solid red;padding:10px;background:yellow" width=30 height=30><rect width=99 height=99 fill=green /></svg>
      <div class=w id=sc style="left:100px;top:100px;width:50px;height:50px;overflow:auto"><div style="height:40px"></div><svg width=50 height=100><rect width=50 height=20 fill=purple /></svg></div><script>sc.scrollTop = 40</script>
    HTML
    expect_pixels(image, {
      [35, 20]  => [255, 0, 0],
      [35, 55]  => [0, 0, 255],
      [35, 75]  => white,
      [55, 20]  => white,
      [100, 30] => [0, 128, 128],
      [82, 12]  => white,
      [145, 15] => black,
      [155, 25] => [0, 255, 0],
      [22, 120] => [255, 0, 0],
      [30, 120] => [255, 255, 0],
      [50, 130] => [0, 128, 0],
      [70, 130] => [255, 255, 0],
      [110, 110] => [128, 0, 128],
      [110, 130] => white
    })
  end

  # A clip's or a mask's text is laid out by nothing before the painter: its face is asked for then.
  it 'clips to the glyphs of a text no layout measured' do
    image = painted('<svg width=240 height=100><clipPath id=c><text y=60 font-size=60 font-weight=bold font-style=italic font-family=monospace>H</text></clipPath><rect width=240 height=100 fill=red clip-path="url(#c)"/></svg>')
    ink = (0...100).sum {|y| (0...240).count {|x| image[x, y].first(3) != white } }
    expect(ink).to be_between(300, 2000)
  end

  # A document of SVG alone has the root the page's box is.
  it "paints an SVG document's root" do
    app = ->(_) { [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 10 10"><rect width="5" height="10" fill="teal"/></svg>']] }
    session = simulated_session(app)
    session.visit '/'
    image = Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'shot.png'))) }
    expect_pixels(image, {[25, 50] => [0, 128, 128], [75, 50] => white})
  end

  # (…the `<a>`'s Firefox's: Chrome renders none of it, where CSS Display 3 Appendix B hoists the contents of every rendered
  # container)
  it 'paints the content of a boxless container in its place' do
    image = painted(<<~HTML)
      <svg width=240 height=100><g style="display:contents" transform="translate(100)" opacity=.2 clip-path="inset(50%)"><rect width=20 height=20 fill=red /></g>
        <svg style="display:contents" x=100 width=1 height=1><rect y=30 width=20 height=20 fill=blue /></svg><a style="display:contents"><rect y=60 width=20 height=20 fill=green /></a>
        <rect x=50 width=20 height=20 style="display:contents"/></svg><svg width=50 height=50 style="display:contents"><rect width=50 height=50 /></svg>
    HTML
    expect_pixels(image, {
      [10, 10]  => [255, 0, 0],
      [10, 40]  => [0, 0, 255],
      [10, 70]  => [0, 128, 0],
      [60, 10]  => white,
      [25, 125] => white
    })
  end

  # The clones of a `<use>` are matched in its shadow tree, whose top is the referenced element: no rule reaches them by
  # the `<svg>` that holds the sprite.
  it "matches selectors in a use's own tree" do
    image = painted(<<~HTML, css: 'svg path{fill:red} #sheet circle{fill:red} symbol rect{fill:green} defs + symbol rect{fill:red} .ic{fill:blue}')
      <svg id=sheet style="display:none"><defs></defs><symbol id=i viewBox="0 0 30 10"><path d="M0 0h10v10h-10z"/><circle cx=15 cy=5 r=5 /><rect x=20 width=10 height=10 /></symbol></svg>
      <svg class=ic width=120 height=40><use href="#i"/></svg>
    HTML
    expect_pixels(image, {[20, 20] => [0, 0, 255], [60, 20] => [0, 0, 255], [100, 20] => [0, 128, 0]})
  end

  # (…a gradient's and a pattern's transform the property's, which a rule sets as the attribute does: Chrome and Firefox)
  it 'transforms a gradient and a pattern by the transform property' do
    image = painted(<<~HTML, css: '#g{transform:rotate(90deg)} #p{transform:translate(10px)}')
      <svg width=100 height=100>
        <linearGradient id=g gradientTransform="rotate(0)"><stop offset=.5 stop-color="red"/><stop offset=.5 stop-color="blue"/></linearGradient>
        <pattern id=p width=20 height=20 patternUnits="userSpaceOnUse"><rect width=10 height=20 fill="lime"/></pattern>
        <rect width=40 height=40 fill="url(#g)"/><rect y=50 width=40 height=40 fill="url(#p)"/>
      </svg>
    HTML
    expect_pixels(image, {[35, 5] => [255, 0, 0], [5, 35] => [0, 0, 255], [5, 60] => white, [15, 60] => [0, 255, 0], [25, 60] => white})
  end

  # (…whose viewport is another at every level)
  it 'ends a resource that comes back to itself' do
    image = painted(<<~HTML)
      <svg width=200 height=100>
        <marker id=m markerWidth="99.99%" markerHeight="99.99%"><path d="M0 0L5 5" stroke=red marker-end="url(#m)"/></marker>
        <pattern id=p width=1 height=1><svg width="99.99%" height="99.99%"><rect width=50 height=50 fill="url(#p)"/><rect width=50 height=50 fill="url(#p)"/></svg></pattern>
        <path d="M10 10L50 50" stroke=red marker-end="url(#m)"/><rect x=100 width=50 height=50 fill="url(#p)"/><rect x=150 width=50 height=50 fill=green />
      </svg>
    HTML
    expect_pixels(image, {[175, 25] => [0, 128, 0]})
  end

  it "takes a reference by the document's own URL" do
    image = painted(<<~HTML)
      <svg width=200 height=50><linearGradient id=g><stop stop-color=green /></linearGradient><clipPath id=c><rect width=20 height=50 /></clipPath><g id=i><rect x=100 width=40 height=40 fill=blue /></g>
      <rect id=r width=50 height=50 /><use id=u x=50 /></svg>
      <script>const own = location.href.split('#')[0]; r.setAttribute('fill', `url(${own}#g)`); r.setAttribute('clip-path', `url(${own}#c)`); u.setAttribute('href', `${own}#i`)</script>
    HTML
    expect_pixels(image, {[10, 25] => [0, 128, 0], [40, 25] => white, [170, 20] => [0, 0, 255]})
  end

  # (…a form feed is white space; another control character an error, which a path is drawn up to)
  it 'draws what holds a character XML has none of' do
    image = painted(%(<svg width=200 height=50><path d="M0 0&#12;L50 50 L100 0" fill=green /><path d="M100 0&#1;L150 50 L200 0" fill=red /><rect x=150 y=40 width=10 height=10 fill=blue /></svg>))
    expect_pixels(image, {[50, 20] => [0, 128, 0], [150, 20] => white, [155, 45] => [0, 0, 255]})
  end

  it 'draws an svg between pixels on whole ones' do
    image = painted(%(<div style="position:absolute;left:.4px;top:10.4px"><svg width=24 height=24 stroke=black stroke-width=2><path d="M3 12h18"/></svg></div>))
    expect_pixels(image, {[12, 20] => white, [12, 21] => black, [12, 22] => black, [12, 23] => white})
  end

  # (…a shadow in the CSS pixels of the box, whatever the `viewBox`)
  it "draws an svg's own filter outside its box" do
    image = painted(%(<svg width=60 height=60 viewBox="0 0 20 20" style="filter:drop-shadow(10px 10px 0 red)"><rect width=40 height=20 fill=teal /></svg>))
    expect_pixels(image, {[30, 30] => [0, 128, 128], [65, 40] => [255, 0, 0], [30, 65] => [255, 0, 0], [75, 40] => white, [65, 5] => white})
  end

  # (…a percentage of the viewport in a primitive's region; none in an offset or a `pathLength`, a number each — a
  # `pathLength` Firefox's, and the text's, Chrome's dash 400 long; a region of no width filters nothing, by a `calc()`
  # too: Chrome's, Firefox's filters)
  it "resolves a filter primitive's percentages, and takes none for a number" do
    image = painted(<<~HTML, css: 'div{width:40px;height:40px;background:red}')
      <svg width=200 height=20><path d="M0 10H400" stroke=red stroke-width=10 pathLength="50%" stroke-dasharray="20 1000"/></svg>
      <svg width=80 height=40><filter id=p x=0 y=0 width=1 height=1><feFlood x="25%" width="25%" height="50%" flood-color=blue /></filter><rect width=80 height=40 filter="url(#p)"/></svg>
      <svg width=0 height=0 style="position:absolute"><filter id=o primitiveUnits=objectBoundingBox><feOffset dx="50%"/></filter><filter id=z width="calc(0px)"><feFlood flood-color=blue /></filter></svg>
      <div style="filter:url(#o)"></div><div style="filter:url(#z)"></div><div style="filter:url(#p)"></div>
    HTML
    expect_pixels(image, {[10, 10] => [255, 0, 0], [30, 10] => white, [10, 30] => white, [30, 30] => [0, 0, 255], [50, 30] => white, [30, 50] => white})
    expect_pixels(image, {[10, 80] => [255, 0, 0], [50, 80] => white, [10, 120] => [255, 0, 0], [5, 150] => white, [15, 150] => [0, 0, 255], [25, 150] => white, [15, 170] => white})
  end

  it 'filters a text over its em box, and fades a part of it' do
    image = painted(<<~HTML)
      <svg width=200 height=100><filter id=f x=0 y=0 width=1 height=1><feFlood flood-color=red /></filter><text x=10 y=40 font-size=40 filter="url(#f)">nnn</text>
      <text y=90 font-size=60 font-weight=bold>I<tspan x=50 opacity=.4>I</tspan></text></svg>
    HTML
    expect_pixels(image, {[30, 8] => [255, 0, 0], [30, 46] => [255, 0, 0], [30, 60] => white, [8, 70] => black, [58, 70] => [153, 153, 153]})
  end

  it 'keeps the letters of a spaced word in order under a right-to-left direction' do
    image = painted(%(<svg width=200 height=60><text x=150 y=40 font-size=50 font-weight=bold letter-spacing=20 direction=rtl>Ip</text></svg>))
    expect_pixels(image, {[72, 20] => black, [72, 47] => white, [106, 47] => black, [90, 20] => white})
  end

  # SVG 2 §13.4 (`context-stroke`), §8.12 (a stroke that does not scale, painted as its own user space is), §13.8.
  it 'paints a marker as its path, and a stroke that does not scale in its own space' do
    image = painted(<<~HTML)
      <svg width=200 height=100><marker id=m markerWidth=4 markerHeight=4 refX=2 refY=2><rect width=4 height=4 fill="context-stroke"/></marker><path d="M10 20H60" stroke=purple stroke-width=6 marker-end="url(#m)"/>
      <linearGradient id=g gradientUnits=userSpaceOnUse x1=0 x2=100 y1=0 y2=0><stop offset=.5 stop-color=red /><stop offset=.5 stop-color=blue /></linearGradient>
      <path d="M0 0H200" transform="translate(0,60) scale(.5)" stroke="url(#g)" stroke-width=20 vector-effect=non-scaling-stroke />
      <rect x=120 y=20 width=60 height=20 fill=teal stroke=red stroke-width=14 vector-effect=non-scaling-stroke style="paint-order:markers stroke"/></svg>
    HTML
    expect_pixels(image, {[60, 11] => [128, 0, 128], [15, 60] => [255, 0, 0], [35, 60] => [0, 0, 255], [80, 60] => [0, 0, 255], [150, 23] => [0, 128, 128], [150, 16] => [255, 0, 0]})
  end

  # (…`own.html#i` of another directory by the `<base>`, an element of another document)
  it 'draws nothing of a foreignObject in a use, of an empty viewBox, or of another document' do
    image = painted(<<~HTML)
      <base href="/sub/"><svg width=200 height=50><defs><foreignObject id=f width=30 height=30><p>x</p></foreignObject><rect id=i width=30 height=30 /></defs><use href="#f"/><use id=u x=50 /><rect x=150 width=30 height=30 fill=green /></svg>
      <svg width=50 height=50 viewBox="0 0 0 10"><rect width=5 height=5 fill=red /></svg>
      <script>u.setAttribute('href', `${location.href.split('#')[0].split('/').pop() || '.'}#i`)</script>
    HTML
    expect_pixels(image, {[5, 28] => white, [65, 15] => white, [165, 15] => [0, 128, 0], [2, 52] => white})
  end

  it 'draws an svg of a fractional size unscaled, to its last pixel' do
    image = painted(<<~HTML, css: 'svg{position:absolute}')
      <svg style="left:10px;top:10px;width:200.5px;height:20px"><path d="M50.5 0V20M180.5 0V20" stroke=black /></svg>
      <svg style="left:100.5px;top:50.5px" width=20 height=20><rect width=20 height=20 fill=blue /></svg>
    HTML
    expect_pixels(image, {[60, 20] => black, [190, 20] => black, [101, 51] => [0, 0, 255], [120, 70] => [0, 0, 255], [121, 60] => white})
  end

  it "turns a filter's offset with the element" do
    image = painted(<<~HTML)
      <svg width=200 height=100><filter id=f x=-1 y=-1 width=3 height=3><feDropShadow dx=10 dy=10 stdDeviation=0 flood-color=red /></filter>
      <g transform="rotate(90 40 40)" style="filter:drop-shadow(10px 10px 0 red)"><rect x=20 y=20 width=40 height=40 /></g>
      <g transform="translate(180) scale(-1 1)" filter="url(#f)"><rect x=20 y=20 width=40 height=40 /></g></svg>
    HTML
    expect_pixels(image, {[15, 50] => [255, 0, 0], [30, 65] => [255, 0, 0], [65, 50] => white, [115, 50] => [255, 0, 0], [140, 65] => [255, 0, 0], [165, 50] => white})
  end

  # (…at 20px, a `ch` 11.12 and an `lh` 23, and a `vw` of the 240px viewport 2.4)
  it 'draws a gradient, a pattern, a marker, a mask and a filter at lengths of a font and of the viewport' do
    image = painted(<<~HTML, css: 'svg{font:20px "Liberation Sans"}')
      <svg width=240 height=200>
        <linearGradient id=g gradientUnits=userSpaceOnUse x2="10ch"><stop offset=.5 stop-color=red /><stop offset=.5 stop-color=blue /></linearGradient><rect width=200 height=20 fill="url(#g)"/>
        <pattern id=p patternUnits=userSpaceOnUse width="2lh" height=20><rect width="1lh" height=20 fill=green /></pattern><rect y=20 width=200 height=20 fill="url(#p)"/>
        <marker id=m markerUnits=userSpaceOnUse markerWidth="20vw" markerHeight=20><rect width=99 height=99 fill=orange /></marker><path d="M0 40H1" marker-start="url(#m)"/>
        <mask id=k maskUnits=userSpaceOnUse x="1ch" y=60 width="50vw" height="1lh"><rect y=60 width=240 height=99 fill=white /></mask><rect y=60 width=240 height=40 mask="url(#k)"/>
        <filter id=f filterUnits=userSpaceOnUse x="1ch" y=100 width="50vw" height="1lh"><feFlood flood-color=teal /></filter><rect y=100 width=240 height=40 filter="url(#f)"/>
        <filter id=f2 filterUnits=userSpaceOnUse x=0 y=140 width=240 height=60><feFlood flood-color=teal x="1ch" y=140 width="50vw" height="1lh"/></filter><rect y=140 width=240 height=40 filter="url(#f2)"/>
      </svg>
    HTML
    teal = [0, 128, 128]
    masked = {[8, 5] => white, [14, 5] => black, [128, 5] => black, [135, 5] => white, [60, 20] => black, [60, 26] => white}
    expect_pixels(image, {
      [52, 10]                                                   => [255, 0, 0],
      [59, 10]                                                   => [0, 0, 255],
      [20, 30]                                                   => [0, 128, 0],
      [26, 30]                                                   => white,
      [49, 30]                                                   => [0, 128, 0],
      [45, 50]                                                   => [255, 165, 0],
      [51, 50]                                                   => white,
      **masked.transform_keys {|x, y| [x, y + 60] },
      **masked.to_h {|(x, y), color| [[x, y + 100], color == black ? teal : white] },
      **masked.to_h {|(x, y), color| [[x, y + 140], color == black ? teal : white] }
    })
  end

  # (…a `<marker>` of `display: none`, and a gradient in a `<g>` that is one, apply in Chrome alone, as SVG 2 §13.7.1 and
  # §14.1.1 say)
  it 'refers to no gradient, pattern, mask, filter or marker that has no box' do
    image = painted(<<~HTML)
      <svg width=240 height=80><defs>
        <linearGradient id=g1 style="display:none"><stop stop-color=red /></linearGradient>
        <g style="display:none"><linearGradient id=g2><stop stop-color=lime /></linearGradient></g>
        <defs style="display:none"><pattern id=p1 width=1 height=1><rect width=40 height=40 fill=red /></pattern></defs>
        <pattern id=p2 width=1 height=1><rect width=40 height=40 fill=lime /></pattern>
        <mask id=k1 style="display:none"/><mask id=k2 /><filter id=f1 style="display:none"/><marker id=m1 style="display:none" markerUnits=userSpaceOnUse markerWidth=20 markerHeight=20><rect width=20 height=20 fill=lime /></marker>
        <filter id=f2><feFlood flood-color=lime /><feFlood flood-color=red style="display:none"/></filter>
      </defs>
      <rect width=20 height=20 fill="url(#g1) blue"/><rect x=30 width=20 height=20 fill="url(#g2) blue"/><rect x=60 width=20 height=20 fill="url(#p1) blue"/>
      <rect x=90 width=20 height=20 fill="url(#p2) blue"/><rect x=120 width=20 height=20 fill=blue mask="url(#k1)"/><rect x=150 width=20 height=20 fill=blue mask="url(#k2)"/>
      <path d="M180 0H181" marker-start="url(#m1)"/><rect y=30 width=20 height=20 fill=red filter="url(#f2)"/>
      </svg>
    HTML
    blue, lime = [0, 0, 255], [0, 255, 0]
    expect_pixels(image, {[10, 10] => blue, [40, 10] => lime, [70, 10] => blue, [100, 10] => lime, [130, 10] => blue, [160, 10] => white, [190, 10] => lime, [10, 40] => lime})
  end

  # SVG 2 §14.3: "A negative value is an error […]. A value of zero disables rendering of the element (i.e., no paint is
  # applied)" — where both browsers paint the fallback, as they do for one with nothing in it.
  it 'paints the fallback for a pattern that draws nothing' do
    image = painted(<<~HTML)
      <svg width=240 height=80>
        <pattern id=zero width=0 height=1><rect width=40 height=40 fill=red /></pattern><pattern id=empty width=1 height=1 />
        <pattern id=box width=1 height=1 viewBox="0 0 0 5"><rect width=40 height=40 fill=red /></pattern><linearGradient id=stopless />
        <rect width=20 height=20 fill="url(#zero) blue"/><rect x=30 width=20 height=20 fill="url(#empty) blue"/><rect x=60 width=20 height=20 fill="url(#box) blue"/>
        <rect x=90 width=20 height=20 fill="url(#zero)"/><rect x=120 width=20 height=20 fill="url(#stopless) blue"/>
      </svg>
    HTML
    expect_pixels(image, {[10, 10] => [0, 0, 255], [40, 10] => [0, 0, 255], [70, 10] => [0, 0, 255], [100, 10] => white, [130, 10] => white})
  end

  # (Chrome's and Firefox's: a function has no region, and a turned element's `<filter>` region is turned with it)
  it 'takes each filter of a list on what the one before it made, in a region of its own' do
    image = painted(<<~HTML, css: 'svg{float:left}')
      <svg width=80 height=100>
        <filter id=a filterUnits=userSpaceOnUse x=10 y=10 width=50 height=40><feOffset dx=0 /></filter>
        <g transform="scale(.5)" style="filter:blur(1px) url(#a)"><rect x=-40 y=-50 width=200 height=200 fill=navy /></g>
      </svg><svg width=80 height=100>
        <g style="filter:drop-shadow(30px 0 0 red) brightness(1)"><rect x=10 y=20 width=30 height=30 fill=green /></g>
      </svg><svg width=80 height=100>
        <filter id=b filterUnits=userSpaceOnUse x=20 y=30 width=40 height=40><feFlood flood-color=blue /></filter>
        <g transform="rotate(45 40 50)" filter="url(#b)"><rect x=30 y=40 width=10 height=10 /></g>
      </svg><svg width=80 height=100>
        <filter id=c filterUnits=userSpaceOnUse x=-300 y=0 width=600 height=100><feMorphology operator=dilate radius=5 /></filter>
        <g style="filter:drop-shadow(150px 0 0 red)"><g filter="url(#c)"><rect x=-130 y=20 width=30 height=30 /></g></g>
      </svg><svg width=80 height=100>
        <g transform="translate(-300 0)" style="filter:drop-shadow(330px 0 0 red) blur(1px)"><rect x=0 y=20 width=30 height=30 /></g>
      </svg>
    HTML
    red, green, blue, navy = [255, 0, 0], [0, 128, 0], [0, 0, 255], [0, 0, 128]
    expect_pixels image, {
      [7, 7] => navy, [10, 10] => navy, [35, 10] => white, [7, 30] => white,
      [105, 35] => green, [135, 35] => red, [155, 35] => white,
      [200, 50] => blue, [200, 27] => blue, [182, 32] => white,
      [17, 135] => red, [35, 135] => red, [12, 135] => white, [57, 135] => white,
      [125, 135] => red, [150, 135] => white
    }
  end

  # (Chrome's and Firefox's)
  it 'filters by a function all that an element draws, its stroke, its markers and what is in it too, wherever it is drawn' do
    image = painted(<<~HTML, css: 'svg{float:left}')
      <svg width=100 height=100><path d="M20 50H80" stroke=red stroke-width=40 style="filter:brightness(.5)"/></svg>
      <svg width=100 height=100>
        <marker id=m markerUnits=userSpaceOnUse markerWidth=20 markerHeight=20><rect width=9 height=9 fill=red style="filter:drop-shadow(10px 10px 0 blue)"/></marker>
        <path d="M50 50H90" marker-start="url(#m)"/>
      </svg>
      <svg width=100 height=100>
        <mask id=k><rect x=10 y=10 width=30 height=80 fill=white style="filter:drop-shadow(50px 0 0 white)"/></mask>
        <rect width=100 height=100 fill=green mask="url(#k)"/>
      </svg>
      <svg width=100 height=100>
        <g transform="rotate(45 50 50)" style="filter:grayscale(1) invert(1)"><rect x=-40 y=45 width=180 height=10 fill=white stroke=white stroke-width=6 /></g>
      </svg>
    HTML
    dark, green, white = [128, 0, 0], [0, 128, 0], [255, 255, 255]
    expect_pixels image, {
      [25, 32] => dark, [75, 68] => dark, [50, 28] => white, [15, 50] => white,
      [154, 54] => [255, 0, 0], [164, 64] => [0, 0, 255], [164, 54] => white,
      [25, 150] => green, [75, 150] => green, [50, 150] => white,
      [103, 103] => [0, 0, 0], [150, 142] => [0, 0, 0], [197, 197] => [0, 0, 0], [150, 125] => white
    }
  end

  it "draws a turned element's filter of a region far out of the picture in a group of an `opacity`" do
    image = painted(<<~HTML, css: 'svg{float:left}')
      <svg width=100 height=100><filter id=f height=1500><feFlood/></filter>
        <g transform="rotate(90 50 50)" opacity=".6" filter="url(#f)"><rect width=60 height=40 /></g></svg>
    HTML
    expect_pixels image, {[2, 30] => [102, 102, 102], [50, 30] => [102, 102, 102], [97, 30] => [102, 102, 102], [50, 80] => [255, 255, 255]}
  end
end
