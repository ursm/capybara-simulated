# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What a screenshot shows of the graphical effects on a page's boxes (ext/csim_native/src/paint/effects.rs, masks.rs,
# background.rs): `filter`, `backdrop-filter`, blending, `<mask>` elements and the edge of a clip. Every colour is the one
# Chrome 159 and Firefox 161 both have at that pixel, where the example does not say otherwise.
RSpec.describe 'painted effects' do
  def visit(body)
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body{margin:0}i{position:absolute;display:block;width:40px;height:40px}</style>#{body}
    HTML
    Capybara.register_driver(:sim_effects) {|app| Capybara::Simulated::Driver.new(app, viewport: [500, 300]) }
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }, mode: :sim_effects)
    session.visit '/'
    session
  end

  def shot(session)
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
  end

  # The colour at each point of `expected`, each channel within what engines round a blend by.
  def expect_pixels(image, expected)
    off = expected.reject {|(x, y), color| image[x, y].first(3).zip(color).all? {|a, b| (a - b).abs <= 3 } }
    expect(off.to_h {|(x, y), color| [[x, y], {is: image[x, y].first(3), browsers: color}] }).to eq({})
  end

  def white  = [255, 255, 255]
  def red    = [255, 0, 0]
  def blue   = [0, 0, 255]
  def lime   = [0, 255, 0]
  def yellow = [255, 255, 0]

  # (`blur()` and `drop-shadow()` spread past the box; a filter within a filter; before the box's own transform.)
  it "draws a box and all in it through its filter's functions, one after another" do
    session = visit(<<~HTML)
      <i style="left:20px;top:10px;background:red;filter:blur(10px)"></i>
      <i style="left:110px;top:10px;background:red;filter:drop-shadow(10px 0 0 blue)"></i>
      <i style="left:170px;top:10px;width:20px;height:20px;background:#c84;filter:hue-rotate(90deg)"></i>
      <i style="left:210px;top:10px;width:20px;height:20px;background:#c84;filter:sepia(.7)"></i>
      <i style="left:250px;top:10px;width:20px;height:20px;background:#c84;filter:saturate(3)"></i>
      <i style="left:290px;top:10px;width:20px;height:20px;background:#c84;filter:contrast(1.5) brightness(.8)"></i>
      <i style="left:330px;top:10px;width:20px;height:20px;background:#c84;filter:invert(.3) opacity(.5)"></i>
      <i style="left:370px;top:10px;width:20px;height:20px;background:#c84;filter:grayscale(1)"></i>
      <i style="left:10px;top:70px;background:red;filter:grayscale(1)"><i style="left:40px;background:lime"></i><i style="left:60px;top:20px;width:20px;height:10px;background:blue;filter:invert(1)"></i></i>
      <i style="left:110px;top:70px;background:red;overflow:hidden"><i style="left:-20px;background:blue;filter:drop-shadow(30px 0 0 lime)"></i></i>
      <i style="left:170px;top:70px;background:red;filter:drop-shadow(0 20px 0 blue);clip-path:inset(0 20px 0 0)"></i>
      <i style="left:210px;top:70px;background:red;transform:rotate(90deg);filter:drop-shadow(20px 0 0 blue)"></i>
      <i style="left:260px;top:70px;background:red;transform:scale(2,1);transform-origin:0 0;width:20px;filter:blur(5px)"></i>
    HTML
    expect_pixels(
      shot(session),
      [40, 20]   => [255, 43, 43],
      [60, 20]   => [255, 150, 150],
      [40, 50]   => [255, 136, 136],
      [135, 20]  => red,
      [155, 20]  => blue,
      [182, 20]  => [68, 175, 87],
      [220, 20]  => [200, 164, 116],
      [260, 20]  => [255, 117, 0],
      [300, 20]  => [194, 112, 31],
      [340, 20]  => [207, 193, 179],
      [380, 20]  => [146, 146, 146],
      [20, 75]   => [54, 54, 54],
      [58, 75]   => [182, 182, 182],
      [75, 95]   => [237, 237, 237],
      [100, 80]  => white,
      [140, 80]  => lime,
      [175, 80]  => red,
      [220, 110] => blue,
      [270, 80]  => [255, 37, 37],
      [290, 80]  => [255, 43, 43],
      [260, 80]  => [255, 123, 123]
    )
  end

  # Filter Effects 1 §5: "filter → clipping → masking → opacity".
  it 'filters a box before it clips it, masks it and fades it' do
    session = visit(<<~HTML)
      <i style="left:20px;top:10px;width:60px;height:60px;background:red;filter:blur(10px);mask:linear-gradient(90deg,#000 50%,transparent 50%)"></i>
      <i style="left:120px;top:10px;width:60px;height:60px;background:red;filter:blur(10px);opacity:.5"></i>
      <i style="left:210px;top:10px;background:red;filter:drop-shadow(0 20px 0 blue);clip-path:inset(0 0 -10px 0)"></i>
      <i style="left:310px;top:10px;background:red;filter:drop-shadow(0 20px 0 blue) drop-shadow(0 20px 0 lime)"></i>
    HTML
    expect_pixels(
      shot(session),
      [50, 30]  => white,
      [72, 30]  => white,
      [25, 30]  => [255, 76, 76],
      [150, 30] => [255, 128, 128],
      [175, 30] => [255, 169, 169],
      [195, 50] => [255, 248, 248],
      [230, 30] => red,
      [230, 55] => blue,
      [190, 70] => [255, 247, 247],
      [330, 30] => red,
      [330, 75] => lime
    )
  end

  # Filter Effects 2 §2: a box with an opacity, a filter, … is a Backdrop Root, and nothing behind it is seen through a
  # `backdrop-filter` in it; what is past the box's edge is not either, the picture mirrored there. Chrome's figures:
  # Firefox's headless screenshots draw no backdrop filter.
  it "filters what is behind a box, as far as its Backdrop Root, within the box's border and its rounded corners" do
    session = visit(<<~HTML)
      <i style="left:10px;top:10px;background:#ff0"></i><i style="left:30px;top:10px;backdrop-filter:invert(1)"></i>
      <i style="left:90px;top:10px;background:#ff0"></i><i style="left:90px;top:10px;border-radius:20px;backdrop-filter:invert(1);background:#f008"></i>
      <i style="left:150px;top:10px;background:#ff0"></i><i style="left:150px;top:10px;opacity:.5"><i style="backdrop-filter:invert(1)"></i></i>
      <i style="left:210px;top:10px;background:#ff0"></i><i style="left:210px;top:10px;filter:blur(0)"><i style="backdrop-filter:invert(1);background:#00f8"></i></i>
      <i style="left:290px;top:10px;width:80px;height:80px;background:linear-gradient(90deg,red,blue)"></i><i style="left:300px;top:20px;width:60px;height:60px;backdrop-filter:blur(10px)"></i>
      <i style="left:0;top:100px;width:120px;background:linear-gradient(90deg,red 50%,blue 50%)"></i><i style="left:0;top:100px;width:120px;backdrop-filter:grayscale(1)"></i>
      <i style="left:140px;top:100px;background:#ff0"></i><i style="left:140px;top:100px;backdrop-filter:invert(1);clip-path:inset(0 20px 0 0)"></i>
    HTML
    expect_pixels(
      shot(session),
      [20, 20]   => yellow,
      [45, 45]   => blue,
      [52, 20]   => [0, 0, 0],
      [92, 12]   => yellow,
      [110, 30]  => [136, 0, 119],
      [170, 30]  => yellow,
      [230, 30]  => [119, 119, 136],
      [245, 45]  => [119, 119, 136],
      [310, 30]  => [186, 0, 69],
      [325, 60]  => [142, 0, 113],
      [335, 30]  => [110, 0, 145],
      [10, 110]  => [54, 54, 54],
      [60, 110]  => [18, 18, 18],
      [100, 110] => [18, 18, 18],
      [160, 110] => yellow,
      [200, 110] => white
    )
  end

  # Compositing 1: nothing is behind the root's own group while the root has no background; `isolation: isolate` makes a
  # group; `background-blend-mode` goes by layer.
  it "blends a box with what is behind it in its stacking context, and a box's background layers with one another" do
    session = visit(<<~HTML)
      <i style="left:10px;top:20px;background:#f80;mix-blend-mode:difference"></i>
      <i style="left:80px;top:10px;background:lime;z-index:1"><i style="left:20px;top:10px;background:red;mix-blend-mode:difference"></i></i>
      <i style="left:140px;top:10px;width:20px;background:linear-gradient(red,red),linear-gradient(lime,lime);background-blend-mode:difference,normal"></i>
      <i style="left:180px;top:10px;width:20px;background:linear-gradient(#c84,#c84),#48c;background-blend-mode:luminosity"></i>
      <i style="left:220px;top:10px;width:20px;background:linear-gradient(#c84,#c84),#48c;background-blend-mode:hue"></i>
      <i style="left:260px;top:10px;width:20px;background:linear-gradient(#c84,#c84),#48c;background-blend-mode:color"></i>
      <i style="left:300px;top:10px;width:20px;background:linear-gradient(#c84,#c84),#48c;background-blend-mode:saturation"></i>
      <i style="left:340px;top:10px;width:20px;background:linear-gradient(#c84,#c84),#48c;background-blend-mode:multiply"></i>
      <i style="left:10px;top:70px;background:#48c"></i><i style="left:10px;top:70px;width:60px;background:#c84;mix-blend-mode:multiply"></i>
      <i style="left:110px;top:70px;background:#48c"></i><i style="left:110px;top:70px;width:60px;isolation:isolate"><i style="background:#c84;width:60px;mix-blend-mode:multiply"></i></i>
      <i style="left:170px;top:70px;background:#48c"><i style="background:#c84;opacity:.5;mix-blend-mode:screen"></i></i>
    HTML
    expect_pixels(
      shot(session),
      [30, 30]  => [255, 136, 0],
      [30, 10]  => white,
      [90, 20]  => lime,
      [110, 20] => yellow,
      [120, 40] => red,
      [150, 20] => yellow,
      [190, 20] => [94, 162, 230],
      [230, 20] => [178, 110, 42],
      [270, 20] => [178, 110, 42],
      [310, 20] => [68, 136, 204],
      [350, 20] => [54, 72, 54],
      [20, 75]  => [55, 73, 55],
      [45, 75]  => [55, 73, 55],
      [120, 75] => [204, 136, 68],
      [145, 75] => [204, 136, 68],
      [180, 75] => [143, 168, 211]
    )
  end

  # (…the filter's region 10% around the box, its colours linear as `color-interpolation-filters` has them. A reference to
  # no filter leaves the whole chain out, Filter Effects 1 §5: Chrome leaves out only that function, and Firefox draws
  # nothing of the box.)
  # (…each run of blocks a box of its own to the mask, whether or not its lines are)
  it 'masks the blocks an inline box is broken around' do
    session = visit(<<~HTML)
      <style>
        section { float: left; width: 100px; font: 20px/20px monospace }
        span { mask: linear-gradient(#000, #000) 100% 100% / 10px 10px no-repeat; -webkit-box-decoration-break: clone; box-decoration-break: clone }
        div { height: 40px; background: red }
      </style>
      <section><span>aa<div></div>bb</span></section>
      <section><span>aa<div></div><div style="background:blue"></div></span></section>
    HTML
    expect_pixels(shot(session), {
      [50, 40] => white, [85, 55] => white, [95, 45] => white, [95, 55] => red,
      [195, 55] => white, [185, 95] => white, [195, 95] => blue
    })
  end

  it 'masks a box by a mask element or by luminance, and filters it by a filter element' do
    session = visit(<<~HTML)
      <i style="left:10px;top:10px;background:red;mask:url(#half)"></i>
      <i style="left:60px;top:10px;background:red;mask-image:linear-gradient(#fff,#fff);mask-mode:luminance"></i>
      <i style="left:110px;top:10px;background:red;mask-image:linear-gradient(#000,#000);mask-mode:luminance"></i>
      <i style="left:150px;top:10px;background:red;mask:url(#lum)"></i>
      <i style="left:200px;top:10px;background:red;mask:url(#lum);mask-type:alpha"></i>
      <i style="left:250px;top:10px;background:red;mask:url(#lum);mask-mode:alpha"></i>
      <i style="left:300px;top:10px;background:red;mask:url(#circle)"></i>
      <i style="left:350px;top:10px;background:red;mask:url(#part)"></i>
      <i style="left:10px;top:70px;background:red;filter:url(#gray)"></i>
      <i style="left:60px;top:70px;background:red;filter:url(#moved)"></i>
      <i style="left:120px;top:70px;background:red;filter:url(#nope) grayscale(1)"></i>
      <i style="left:190px;top:70px;background:red;filter:url(#blur)"></i>
      <i style="left:260px;top:70px;background:red;filter:url(#flood);width:20px;height:20px"></i>
      <svg width=0 height=0 style="position:absolute"><mask id=half><rect width=20 height=40 fill=white /></mask>
      <mask id=lum maskContentUnits=objectBoundingBox><rect width=.5 height=1 fill=white /><rect x=.5 width=.25 height=1 fill=red /></mask>
      <mask id=circle><circle cx=20 cy=20 r=15 fill=white /></mask><mask id=part maskUnits=userSpaceOnUse x=0 y=10 width=40 height=20><rect width=40 height=40 fill=white /></mask>
      <filter id=gray><feColorMatrix type=saturate values=0 /></filter><filter id=moved><feOffset dx=4 dy=4 /></filter><filter id=blur><feGaussianBlur stdDeviation=5 /></filter><filter id=flood><feFlood flood-color=lime /></filter></svg>
    HTML
    expect_pixels(
      shot(session),
      [15, 20]  => red,
      [40, 20]  => white,
      [80, 20]  => red,
      [120, 20] => white,
      [155, 20] => red,
      [175, 20] => [255, 201, 201],
      [185, 20] => white,
      [205, 20] => red,
      [225, 20] => [255, 201, 201],
      [245, 20] => white,
      [260, 20] => red,
      [275, 20] => red,
      [320, 30] => red,
      [302, 12] => white,
      [355, 15] => white,
      [355, 30] => red,
      [20, 80]  => [127, 127, 127],
      [65, 80]  => red,
      [65, 72]  => white,
      [88, 80]  => red,
      [130, 80] => red,
      [205, 90] => red,
      [184, 90] => white,           # …past its region, though the blur is not at its end there
      [278, 80] => lime
    )
  end

  # (…which costs what is seen of it, not its size nor the radius. Chrome's figures: Firefox caps a deviation at 100px.)
  it 'blurs a box far larger than the page by a radius larger than it' do
    session = visit(<<~HTML)
      <div style="height:20000px;width:3000px;background:linear-gradient(red,red);filter:blur(500px)"></div>
    HTML
    expect_pixels(
      shot(session),
      [250, 150] => [255, 146, 146],
      [490, 290] => [255, 100, 100]
    )
  end

  # Filter Effects 1 §5: the filter of the root is applied to the whole canvas, and its fixed boxes stay the viewport's.
  it 'filters the canvas with the root element, whose filter makes no containing block' do
    session = visit(<<~HTML)
      <style>html{background:#ff0;filter:invert(1)}body{height:100px}</style><i style="left:20px;top:20px;background:red"></i><i style="position:fixed;left:20px;bottom:30px;background:lime"></i>
    HTML
    expect_pixels(
      shot(session),
      [30, 30]   => [0, 255, 255],
      [100, 100] => blue,
      [30, 250]  => [255, 0, 255],
      [5, 5]     => blue
    )
  end

  it "cuts a box along the curve of its clip path, a path zoomed with it and a clipPath's own clip path in the box's units" do
    session = visit(<<~HTML)
      <i style="left:10px;top:10px;background:red;clip-path:circle(20px)"></i>
      <i style="left:35px;top:5px;zoom:2;width:20px;height:20px;background:red;clip-path:path('M0 0H15V20H0z')"></i>
      <i style="left:120px;top:10px;width:60px;background:red;clip-path:url(#outer)"></i>
      <i style="left:10px;top:110px;background:red;clip-path:polygon(0 0,100% 0,0 100%)"></i>
      <i style="left:180px;top:110px;background:red;clip-path:inset(0.3px)"></i>
      <svg width=0 height=0 style="position:absolute"><clipPath id=outer clipPathUnits=objectBoundingBox clip-path="url(#inner)"><rect width=.8 height=1 /></clipPath><clipPath id=inner clipPathUnits=objectBoundingBox><rect width=1 height=.75 /></clipPath></svg>
    HTML
    expect_pixels(
      shot(session),
      [20, 20]   => red,
      [11, 11]   => white,
      [17, 14]   => [255, 104, 104],
      [80, 30]   => red,
      [95, 45]   => red,
      [105, 55]  => white,
      [130, 30]  => red,
      [165, 30]  => red,
      [165, 45]  => white,
      [20, 120]  => red,
      [190, 120] => red,
      [215, 130] => red
    )
  end

  # An edge of a clip path between two pixels, and of a canvas's; one of a box's overflow or its `clip`, on whole pixels; a
  # backdrop filter's own box in another's (Chrome's figures), which sees none of its backdrop; a mask of a box of no size, a
  # filter of no width; and the shadow's colour, the displacement and the small units of an SVG's filters.
  it 'draws an edge between two pixels, and effects of small and of no size, as browsers do' do
    session = visit(<<~HTML)
      <svg style="position:absolute;left:10px;top:10px" width=80 height=60><rect width=30 height=30 fill=red style="filter:drop-shadow(35px 0 0 #808020)" /></svg>
      <i style="left:110px;top:10px;background:red;filter:url(#ds)"></i>
      <i style="left:210px;top:10px;background:red;clip-path:polygon(10.5px 0,40px 0,40px 40px,10.5px 40px)"></i>
      <canvas id=c width=60 height=60 style="position:absolute;left:260px;top:10px"></canvas>
      <i style="left:340px;top:10.5px;overflow:hidden;background:#ddd"><i style="left:-5px;top:-5px;width:60px;height:60px;background:blue"></i></i>
      <i style="left:410px;top:10px;background:red;clip:rect(10.4px 30.5px 30px 5.6px)"></i>
      <i style="left:10px;top:80px;width:20px;background:black"></i><i style="left:10px;top:80px;width:60px;backdrop-filter:blur(4px)"><i style="left:5px;top:10px;height:20px;backdrop-filter:invert(1)"></i></i>
      <i style="left:110px;top:80px;background:red;mask:url(#m);width:0;height:0"><i style="background:blue;width:30px;height:30px"></i></i>
      <i style="left:160px;top:80px;background:red;filter:url(#w0)"></i>
      <svg style="position:absolute;left:210px;top:80px" width=80 height=80 viewBox="0 0 .004 .004"><rect x=.001 y=.001 width=.002 height=.002 fill=red style="filter:blur(.0001px)" /></svg>
      <svg style="position:absolute;left:300px;top:80px" width=80 height=80 viewBox="0 0 .25 .25"><rect x=.05 y=.05 width=.1 height=.1 fill=red style="filter:drop-shadow(.05px .05px 0 blue)" /></svg>
      <i style="left:400px;top:80px;background:black;opacity:.99;clip-path:polygon(0 0,100% 0,0 100%)"><i style="background:white"></i></i>
      <i style="left:10px;top:180px;background:linear-gradient(90deg,red 50%,blue 50%);filter:url(#disp)"></i>
      <i style="left:110px;top:180px;background:red;filter:url(#box)"></i>
      <i style="left:210px;top:180px;background:red;filter:drop-shadow(5.5px 0 0 blue)"></i>
      <svg width=0 height=0 style="position:absolute"><filter id=ds color-interpolation-filters=sRGB x=-1 width=3><feDropShadow dx=50 dy=0 stdDeviation=0 flood-color="#808020" /></filter><mask id=m><rect width=100 height=100 fill=white /></mask><filter id=w0 width=0><feFlood flood-color=lime /></filter>
      <filter id=disp color-interpolation-filters=sRGB><feFlood flood-color=red result=f /><feDisplacementMap in=SourceGraphic in2=f scale=16 xChannelSelector=R yChannelSelector=A /></filter>
      <filter id=box primitiveUnits=objectBoundingBox x=-1 y=-1 width=3 height=3><feFlood flood-color=lime x=0 y=0 width=.5 height=.5 result=q /><feDropShadow in=q dx=1 dy=0 stdDeviation=0 flood-color=blue /></filter></svg>
      <script>const x=c.getContext('2d');x.fillStyle='#fc0';x.fillRect(0,0,60,60);x.rect(10.5,10.5,30,30);x.clip();x.fillStyle='blue';x.fillRect(0,0,60,60)</script>
    HTML
    expect_pixels(
      shot(session),
      [50, 20]   => [128, 128, 32],
      [170, 20]  => [128, 128, 32],
      [220, 20]  => [255, 127, 127],
      [270, 20]  => [191, 153, 64],
      [270, 30]  => [127, 102, 128],
      [280, 40]  => blue,
      [360, 10]  => white,
      [360, 50]  => blue,
      [415, 30]  => white,
      [416, 30]  => red,
      [420, 39]  => red,
      [420, 40]  => white,
      [20, 95]   => [2, 2, 2],
      [45, 85]   => white,
      [45, 95]   => white,
      [120, 90]  => blue,
      [170, 90]  => red,
      [250, 120] => red,
      [325, 110] => red,
      [340, 120] => red,
      [420, 99]  => white,
      [16, 200]  => red,
      [24, 200]  => blue,
      [48, 200]  => white,
      [254, 200] => blue,
      [255, 200] => white
    )
  end

  # The box whose overflow is clipped is on whole pixels, its round corners with it. A clip path cuts the picture of a box with
  # an effect, whose out-of-flow content what is around it does not clip where its containing block is further out (CSS 2.1
  # §11.1.1: Firefox's figure there, Chrome drawing none of it).
  it 'clips a rounded box to whole pixels, and an effect of what escapes an overflow by its clip path alone' do
    session = visit(<<~HTML)
      <i style="left:10.3px;top:10.3px;width:60px;height:60px;border-radius:8px;overflow:hidden"><i style="width:60px;height:60px;background:#036"></i></i>
      <i style="left:100.5px;top:10.5px;width:80px;height:60px;border-radius:3px;overflow:hidden"><i style="width:80px;height:60px;background:#036"></i></i>
      <i style="left:210px;top:10px;width:100px;height:100px"><div style="width:45px;height:35px;overflow:hidden"><div style="opacity:.5;clip-path:inset(-50px)"><i style="left:50px;top:40px;background:#036"></i></div></div></i>
      <i style="left:330px;top:10px;opacity:.5;clip-path:inset(0 0 0 10px)"><i style="background:#036;opacity:.99;clip-path:inset(10px 0 0 0)"></i></i>
    HTML
    ink = [0, 51, 102]
    expect_pixels(
      shot(session),
      [9, 40]    => white,
      [10, 40]   => ink,
      [40, 10]   => ink,
      [69, 40]   => ink,
      [70, 40]   => white,
      [100, 40]  => white,
      [101, 40]  => ink,
      [180, 40]  => ink,
      [181, 40]  => white,
      [270, 55]  => [126, 152, 177],
      [270, 70]  => white,
      [335, 30]  => white,
      [345, 15]  => white,
      [345, 30]  => [128, 153, 179]
    )
  end
end
