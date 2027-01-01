# frozen_string_literal: true

require 'capybara/simulated'
require 'base64'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# What a screenshot shows of a page's boxes and of the lines and shadows of its text (ext/csim_native/src/paint.rs and
# paint/): backgrounds, borders, shadows, outlines, collapsed tables, text decorations. Every colour is the one Chrome 159
# and Firefox 161 both have at that pixel, where the example does not say otherwise.
RSpec.describe 'painted boxes' do
  # 16 × 12: a red, a green, a blue and a yellow quarter.
  let(:quarters) {
    px     = {r: [255, 0, 0], g: [0, 128, 0], b: [0, 0, 255], y: [255, 255, 128]}
    rows   = Array.new(12) {|y| "\0".b + Array.new(16) {|x| px[y < 6 ? (x < 8 ? :r : :g) : (x < 8 ? :b : :y)] }.flatten.pack('C*') }
    chunk  = ->(type, data) { [data.bytesize].pack('N') + type + data + [Zlib.crc32(type + data)].pack('N') }
    header = [16, 12, 8, 2, 0, 0, 0].pack('NNCCCCC')
    "\x89PNG\r\n\x1A\n".b + chunk['IHDR'.b, header] + chunk['IDAT'.b, Zlib::Deflate.deflate(rows.join)] + chunk['IEND'.b, ''.b]
  }
  let(:requests) { [] }

  # The page of `body`, and what is asked of its host besides: the picture, and Ahem, whose every letter is a black square.
  def visit(body, css: '')
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>@font-face{font-family:Ahem;src:url(/Ahem.ttf)}body{margin:0;background:#ffd}#{css}</style>#{body}
    HTML
    served = {
      '/'         => ['text/html', html],
      '/t.png'    => ['image/png', quarters],
      '/untyped'  => ['application/octet-stream', quarters],
      '/Ahem.ttf' => ['font/ttf', File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))]
    }
    app = lambda {|env|
      requests << env['PATH_INFO']
      type, answer = served[env['PATH_INFO']]
      type ? [200, {'content-type' => type}, [answer]] : [404, {}, []]
    }
    Capybara.register_driver(:sim_boxes) {|a| Capybara::Simulated::Driver.new(a, viewport: [400, 300]) }
    session = simulated_session(app, mode: :sim_boxes)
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

  def page   = [255, 255, 221]
  def black  = [0, 0, 0]
  def white  = [255, 255, 255]
  def red    = [255, 0, 0]
  def green  = [0, 128, 0]
  def blue   = [0, 0, 255]
  def lime   = [0, 255, 0]

  it 'paints background images: pictures and gradients, sized, placed, repeated, clipped and stacked' do
    svg     = %(data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 viewBox=%220 0 16 16%22%3E%3Ccircle cx=%228%22 cy=%228%22 r=%227%22 fill=%22purple%22/%3E%3C/svg%3E)
    session = visit(<<~HTML, css: 'i{position:absolute;width:60px;height:40px;box-sizing:border-box}')
      <i style="left:10px;top:10px;background:url(/t.png)"></i>
      <i style="left:80px;top:10px;background:url(/t.png) no-repeat right bottom #ccc"></i>
      <i style="left:150px;top:10px;background:url(/t.png) 0 0/60px 40px;image-rendering:pixelated"></i>
      <i style="left:220px;top:10px;background:url('#{svg}') center/20px no-repeat, linear-gradient(lime,lime)"></i>
      <i style="left:290px;top:10px;padding:10px;background:linear-gradient(red,red) content-box, linear-gradient(blue,blue)"></i>
      <i style="left:10px;top:60px;background:linear-gradient(to right,red,blue)"></i>
      <i style="left:80px;top:60px;background:linear-gradient(45deg,red 50%,blue 50%)"></i>
      <i style="left:150px;top:60px;background:repeating-linear-gradient(90deg,#000 0 10px,#fff 10px 20px)"></i>
      <i style="left:220px;top:60px;background:radial-gradient(circle at 20px 20px,red 10px,blue 10px)"></i>
      <i style="left:290px;top:60px;background:conic-gradient(red 90deg,blue 0 180deg,lime 0)"></i>
      <i style="left:10px;top:110px;border:10px solid red;border-image:linear-gradient(to right,blue 50%,lime 50%) 1"></i>
      <i style="left:80px;top:110px;background:linear-gradient(blue,blue);border-radius:20px"></i>
      <i style="left:150px;top:110px;background:linear-gradient(red 100px,blue 100px) fixed"></i>
      <i style="left:220px;top:110px;background:linear-gradient(red,red);-webkit-background-clip:text;color:transparent;font:40px/40px Ahem">XX</i>
      <i style="left:220px;top:160px;background:red;-webkit-background-clip:text;color:transparent;font:40px/40px Ahem">X</i>
      <i style="left:290px;top:110px;background:image-set(url(/t.png) 2x)"></i>
      <i id=p style="left:10px;top:160px"></i><style>#p::before{content:"";position:absolute;inset:0;background:linear-gradient(teal,teal) 0 0/50% 100% no-repeat}</style>
    HTML
    expect_pixels(
      shot(session),
      [12, 12]   => red,            # tiled…
      [20, 12]   => green,
      [12, 18]   => blue,
      [36, 14]   => green,
      [82, 12]   => [204, 204, 204], # …once, in a corner
      [126, 40]  => red,
      [134, 40]  => green,
      [126, 46]  => blue,
      [160, 20]  => red,            # …as large as the box
      [200, 20]  => green,
      [160, 40]  => blue,
      [250, 30]  => [128, 0, 128],  # an SVG over a gradient
      [225, 15]  => lime,
      [295, 15]  => blue,           # …clipped to the content box
      [305, 25]  => red,
      [11, 80]   => [249, 0, 7],    # the gradients
      [40, 80]   => [125, 0, 129],
      [68, 80]   => [6, 0, 248],
      [85, 95]   => red,
      [135, 65]  => blue,
      [155, 80]  => black,
      [165, 80]  => white,
      [240, 80]  => red,
      [260, 80]  => blue,
      [340, 65]  => red,
      [340, 95]  => blue,
      [300, 80]  => lime,
      [15, 130]  => blue,           # a border's image
      [65, 130]  => lime,
      [40, 130]  => page,
      [81, 111]  => page,           # …round the corners
      [110, 130] => blue,
      [155, 130] => blue,           # …the viewport's
      [230, 130] => red,            # …in the shape of the text
      [230, 180] => red,
      [270, 180] => page,
      [292, 115] => blue,           # …at half its size
      [15, 165]  => [0, 128, 128],  # …a generated box's
      [55, 165]  => page
    )
  end

  # …a border's and a mask's too, as Chrome and Firefox ask for them — but for a mask that is a `<mask>` of the page.
  it 'asks for an image once, as the page is styled, whether or not a screenshot is taken' do
    session = visit(<<~HTML)
      <i style="background:url(/t.png)">x</i><b style="display:none;background:url(/none.png)">x</b>
      <i style="border-image:url(/b.png) 1">x</i><i style="mask:url(/m.png)">x</i><i style="mask:url(#m)">x</i>
    HTML
    before = requests.dup
    shot(session)
    expect([before, requests]).to eq([%w[/ /t.png /b.png /m.png]] * 2)
  end

  # (…of an image that is not there, a mask that hides all: CSS Masking 1 §4.1. Firefox shows nothing of the `none` layer's
  # box, whose other layer the specification has shown)
  it 'masks a box and all it holds by the images of its mask, composited as they say' do
    session = visit(<<~HTML, css: 'i{position:absolute;width:60px;height:40px;background:#00f}b{position:absolute;background:red}')
      <i style="left:10px;top:10px;mask:url(/t.png) 0 0/30px 40px no-repeat"></i>
      <i style="left:80px;top:10px;-webkit-mask-image:linear-gradient(to right,#000,transparent)"></i>
      <i style="left:150px;top:10px;mask-image:url(#nope)"></i>
      <i style="left:220px;top:10px;mask-image:url(/nope.svg)"></i>
      <i style="left:290px;top:10px;padding:5px;box-sizing:border-box;mask:linear-gradient(#000 0 0) content-box exclude,linear-gradient(#000 0 0)"></i>
      <i style="left:10px;top:60px;mask:linear-gradient(90deg,#000 50%,transparent 50%) intersect,linear-gradient(#000 50%,transparent 50%)"></i>
      <i style="left:80px;top:60px;mask:linear-gradient(90deg,#000 50%,transparent 50%) subtract,linear-gradient(#000 50%,transparent 50%)"></i>
      <i style="left:150px;top:60px;opacity:.5;mask:radial-gradient(circle at center,#000 15px,transparent 0)"></i>
      <i style="left:220px;top:60px;mask:linear-gradient(90deg,#000 50%,transparent 50%);transform:rotate(90deg)"><b style="left:10px;top:-20px;width:20px;height:80px"></b></i>
      <i style="left:290px;top:60px;mask:linear-gradient(#000 0 0) 0 0/20px no-repeat no-clip"><b style="left:-10px;top:-10px;width:80px;height:80px"></b></i>
      <i style="left:10px;top:120px;mask-image:none,linear-gradient(#000 50%,transparent 50%)"></i>
    HTML
    expect_pixels(
      shot(session),
      [15, 45]  => blue,
      [50, 30]  => page,
      [82, 30]  => [8, 8, 254],
      [110, 30] => [128, 128, 238],
      [138, 30] => [250, 250, 222],
      [180, 30] => page,
      [250, 30] => page,
      [292, 30] => blue,
      [320, 30] => page,
      [347, 30] => blue,
      [20, 70]  => blue,
      [20, 90]  => page,
      [60, 70]  => page,
      [90, 90]  => blue,
      [90, 70]  => page,
      [130, 90] => page,
      [180, 80] => [128, 128, 238],
      [155, 65] => page,
      [250, 55] => blue,
      [250, 70] => red,
      [250, 95] => page,
      [300, 80] => red,
      [285, 80] => page,
      [330, 80] => page,
      [30, 130] => blue,
      [30, 150] => page
    )
  end

  it 'paints box shadows, outer and inset, and outlines over what follows them' do
    session = visit(<<~HTML, css: 'i{position:absolute;width:60px;height:40px;background:#fff}')
      <i style="left:20px;top:20px;box-shadow:5px 5px red"></i>
      <i style="left:120px;top:20px;box-shadow:0 0 0 6px blue;border-radius:10px"></i>
      <i style="left:220px;top:20px;box-shadow:0 0 20px #000"></i>
      <i style="left:320px;top:20px;box-shadow:inset 10px 0 lime,inset 0 -5px red"></i>
      <i style="left:20px;top:100px;box-shadow:10px 10px blue;background:none"></i>
      <i style="left:120px;top:100px;outline:4px solid red;outline-offset:4px"></i>
      <i style="left:220px;top:100px;outline:10px solid blue"></i>
      <b style="position:absolute;left:285px;top:100px;width:10px;height:10px;background:lime"></b>
      <i style="left:320px;top:100px;outline:4px double #000"></i>
    HTML
    expect_pixels(
      shot(session),
      [83, 40]   => red,
      [50, 63]   => red,
      [18, 40]   => page,
      [116, 40]  => blue,            # …spread, round its corners
      [114, 15]  => page,
      [150, 62]  => blue,
      [216, 40]  => [165, 165, 143], # …blurred
      [210, 40]  => [214, 214, 185],
      [203, 40]  => [244, 244, 211],
      [250, 40]  => white,
      [325, 40]  => lime,            # …inside, the first on top
      [350, 58]  => red,
      [325, 58]  => lime,
      [350, 40]  => white,
      [50, 120]  => page,            # …none of it under the box itself
      [85, 120]  => blue,
      [50, 145]  => blue,
      [114, 120] => red,
      [118, 120] => page,
      [150, 94]  => red,
      [282, 120] => blue,
      [290, 105] => lime,            # …a later box over it, both being of the same layer
      [319, 120] => black,
      [318, 120] => page,
      [317, 120] => page
    )
  end

  it 'paints every border style' do
    session = visit(<<~HTML, css: 'i{position:absolute;width:40px;height:20px;background:#fff}')
      <i style="left:10px;top:10px;border:10px dashed blue"></i>
      <i style="left:90px;top:10px;border:10px dotted blue"></i>
      <i style="left:170px;top:10px;border:9px double blue"></i>
      <i style="left:250px;top:10px;border:10px groove blue"></i>
      <i style="left:330px;top:10px;border:10px inset blue"></i>
      <i style="left:170px;top:70px;border:solid;border-width:10px 0;border-color:red blue"></i>
      <i style="left:250px;top:70px;border:10px solid;border-color:red blue"></i>
    HTML
    dark = [0, 0, 171]
    expect_pixels(
      shot(session),
      [12, 12]  => blue,
      [35, 15]  => white,
      [25, 15]  => blue,
      [42, 15]  => white,
      [95, 15]  => blue,
      [105, 15] => white,
      [115, 15] => blue,
      [171, 30] => blue,
      [174, 30] => white,
      [177, 30] => blue,
      [252, 30] => dark,
      [257, 30] => blue,
      [302, 30] => dark,
      [307, 30] => blue,
      [335, 30] => dark,
      [385, 30] => blue,
      [172, 75] => red,
      [172, 90] => white,
      [255, 90] => blue,
      [280, 75] => red,
      [259, 72] => red # …mitred with the side beside it
    )
  end

  it "paints a table's collapsed borders, and its rows' and columns' backgrounds in their cells" do
    session = visit(<<~HTML, css: 'table{position:absolute;border-collapse:collapse}td{width:30px;height:20px;padding:0}.rows tr{border-bottom:4px solid red}')
      <table style="left:10px;top:10px"><tr><td style="border:2px solid red"><td style="border:4px solid blue"><tr><td><td></table>
      <table style="left:100px;top:10px"><tr style="border-bottom:4px solid lime"><td><td><tr><td><td></table>
      <table style="left:200px;top:10px;border:6px solid #000"><tr><td style="border-left:hidden"><td><tr><td><td></table>
      <table style="left:300px;top:10px;border-collapse:separate;border-spacing:10px;background:#ccc"><tr style="background:#f80"><td><td><tr style="background:linear-gradient(90deg,red 50%,blue 50%)"><td><td></table>
      <table style="left:10px;top:100px;border-collapse:separate;border-spacing:10px"><col style="background:#0ff"><col><tr><td><td><tr><td><td></table>
      <div class=rows><table style="left:100px;top:100px"><tr><td><td rowspan=2><tr><td></table>
      <table style="left:200px;top:100px"><tr><td><td><tr><td></table></div>
    HTML
    expect_pixels(
      shot(session),
      [11, 20]  => red,
      [43, 20]  => blue,            # (…the wider of the two cells')
      [76, 20]  => blue,
      [25, 11]  => red,
      [60, 34]  => blue,
      [115, 32] => lime,
      [145, 32] => lime,
      [115, 45] => page,
      [201, 20] => page,            # (…`hidden` over the table's)
      [204, 45] => black,
      [230, 12] => black,
      [315, 25] => [255, 136, 0],
      [345, 25] => [204, 204, 204],
      [355, 25] => [255, 136, 0],
      [315, 55] => red,             # (…one image across the row)
      [355, 55] => blue,
      [345, 55] => [204, 204, 204],
      [25, 115] => [0, 255, 255],
      [65, 115] => page,
      [25, 145] => [0, 255, 255],
      [115, 122] => red,            # (…a row's, but where a cell spans it)
      [145, 122] => page,
      [145, 146] => red,
      [215, 146] => red,            # (…and where it has no cell)
      [245, 146] => red
    )
  end

  it "slices an inline box's border and background over its lines" do
    session = visit(<<~HTML, css: 'span{background:#fc8;border:3px solid blue}div{font:20px/30px Ahem;color:transparent;position:absolute;width:100px}')
      <div style="left:10px;top:10px"><span>XXXX XX</span></div>
      <div style="left:270px;top:10px"><span style="border:0;background:linear-gradient(90deg,red 50%,blue 50%)">XXXX XXXX</span></div>
    HTML
    expect_pixels(
      shot(session),
      [11, 25]  => blue,
      [50, 25]  => [255, 204, 136],
      [90, 25]  => [255, 204, 136], # (…no border where the line broke)
      [11, 55]  => [255, 204, 136],
      [52, 55]  => blue,
      [70, 55]  => page,
      [300, 25] => red,             # (…one image across the lines, end to end)
      [300, 55] => blue
    )
  end

  # The first and the last of the pixels `rows` of a column of `image` that are `color`.
  def extent(image, column, rows, color)
    rows = rows.select {|y| image[column, y].first(3) == color }
    [rows.first, rows.last]
  end

  # An underline and an overline are where each engine puts them, a couple of pixels apart (Firefox goes by the font's own
  # metrics, Chrome by its size): the figures are Chrome's for those.
  it 'paints text decorations across the text they propagate to, and text shadows' do
    session = visit(<<~HTML, css: 'p{position:absolute;margin:0;font:20px/30px Ahem;color:transparent;white-space:nowrap}')
      <p style="left:10px;top:10px"><u style="text-decoration-color:red">X X</u></p>
      <p style="left:90px;top:10px;text-decoration:line-through 6px blue">XX</p>
      <p style="left:150px;top:10px;text-decoration:underline lime;text-decoration-skip-ink:none">X<b style="font-weight:400"> X</b><span style="display:inline-block">X</span></p>
      <p style="left:250px;top:10px;text-decoration:underline 4px #f0f;text-underline-offset:10px">XX</p>
      <p style="left:320px;top:10px;text-decoration:overline 4px #f80">XX</p>
      <p style="left:10px;top:70px;text-shadow:30px 0 red">X</p>
      <p style="left:90px;top:70px;color:#00f;text-shadow:4px 4px lime">X</p>
      <p style="left:150px;top:70px;text-decoration:underline 3px double red;text-decoration-skip-ink:none">XX</p>
      <p style="left:320px;top:70px;text-shadow:0 0 10px #000">X</p>
    HTML
    image = shot(session)
    expect(
      skipped:       extent(image, 15, 0..60, red),           # (…the ink of the letter broke the line)
      space:         extent(image, 40, 0..60, red),
      line_through:  extent(image, 100, 0..60, blue),
      propagated:    extent(image, 200, 0..60, lime),
      inline_block:  extent(image, 215, 0..60, lime),
      offset:        extent(image, 260, 0..60, [255, 0, 255]), # (both browsers')
      overline:      extent(image, 330, 0..60, [255, 136, 0]),
      double:        extent(image, 160, 60..120, red)
    ).to eq(
      skipped:       [nil, nil],
      space:         [32, 33],
      line_through:  [23, 28],
      propagated:    [32, 33],
      inline_block:  [nil, nil],
      offset:        [41, 44],
      overline:      [11, 14],
      double:        [93, 99]
    )
    expect_pixels(
      image,
      [15, 80]  => page,            # …the text itself transparent, its shadow not
      [50, 80]  => red,
      [100, 80] => blue,
      [112, 80] => lime,
      [330, 84] => [10, 10, 9]
    )
  end

  it "draws a summary's marker as the triangle it is, whatever its font has" do
    session = visit('<details style="font:16px sans-serif"><summary>s</summary>x</details><details open style="font:16px sans-serif"><summary>s</summary>x</details>')
    expect_pixels(
      shot(session),
      [1, 7]  => black,
      [4, 9]  => black,
      [7, 5]  => page,
      [1, 30] => page, # (…Chrome's: Firefox's is a pixel lower)
      [5, 25] => black,
      [5, 27] => black
    )
  end

  # Chrome's look, which the driver paints them in — a control of a page's own border or background without its frame, one
  # of `appearance: none` with nothing of it. Firefox draws each of the same parts in its own colours and rounder.
  it 'paints a form control and what is in it: ticks, dots, bars, arrows, swatches, dates and file names' do
    css     = 'body>*{position:absolute;margin:0;font:10px/1 Ahem}input[type=file]::file-selector-button{font:10px/1 Ahem}'
    session = visit(<<~HTML, css: css)
      <input type=checkbox style="left:10px;top:10px;width:26px;height:26px">
      <input type=checkbox checked style="left:50px;top:10px;width:26px;height:26px">
      <input type=checkbox id=some style="left:90px;top:10px;width:26px;height:26px">
      <input type=checkbox checked style="left:130px;top:10px;width:26px;height:26px;accent-color:green">
      <input type=radio style="left:170px;top:10px;width:26px;height:26px">
      <input type=radio checked style="left:210px;top:10px;width:26px;height:26px">
      <input type=checkbox checked disabled style="left:250px;top:10px;width:26px;height:26px">
      <input type=checkbox checked style="left:290px;top:10px;width:26px;height:26px;appearance:none;background:lime">
      <input type=range value=50 style="left:10px;top:50px;width:100px;height:16px">
      <progress value=.25 style="left:120px;top:50px;width:100px;height:16px"></progress>
      <meter value=.5 style="left:230px;top:50px;width:100px;height:16px"></meter>
      <select style="left:10px;top:80px;width:80px;height:30px"><option>xxx</select>
      <select style="left:100px;top:80px;width:80px;height:30px;border:1px solid red;background:lime"><option>xxx</select>
      <select style="left:190px;top:80px;width:60px;height:30px"><option>xxxxxxxxxx</select>
      <select size=2 style="left:260px;top:80px;width:60px;height:40px"><option>x<option selected>x</select>
      <input value="xxx" style="left:10px;top:130px;width:80px;height:30px">
      <button style="left:100px;top:130px;width:80px;height:30px">x</button>
      <input type=color value=#ff8800 style="left:190px;top:130px;width:60px;height:30px">
      <input disabled style="left:260px;top:130px;width:60px;height:30px">
      <input type=date value=2026-12-23 style="left:10px;top:170px;width:140px;height:24px">
      <textarea style="left:160px;top:170px;width:80px;height:40px"></textarea>
      <input type=file id=file style="left:10px;top:220px;width:300px;height:30px">
      <input type=file multiple style="left:10px;top:260px;width:300px;height:30px">
      <script>some.indeterminate=true</script>
    HTML
    accent, line, face = [0, 117, 255], [118, 118, 118], [239, 239, 239]
    image              = shot(session)
    expect_pixels(image, {
      # Checkboxes: empty, checked, indeterminate, in an accent of the page's, and of no native look; radio buttons.
      [10, 23] => line, [23, 23] => white, [53, 20] => accent, [58, 26] => white, [103, 23] => white, [103, 17] => accent,
      [133, 30] => green, [303, 23] => lime, [183, 23] => white, [223, 23] => accent, [213, 23] => white,
      # A range, a progress bar and a meter, as much of each filled as it holds.
      [30, 58] => accent, [60, 51] => accent, [90, 58] => face, [130, 58] => accent, [200, 58] => face,
      [250, 58] => [16, 124, 16], [310, 58] => face,
      # Selects: the arrow, a frame of the page's own, a text cut short of the arrow, and a list box's selected option.
      [40, 80] => line, [20, 95] => black, [81, 96] => black, [81, 88] => white, [150, 88] => lime, [100, 95] => red,
      [171, 96] => black, [225, 95] => black, [300, 100] => [206, 206, 206], [300, 85] => white,
      # A text field, a button and a colour's swatch.
      [50, 130] => line, [70, 150] => white, [110, 150] => face, [140, 130] => line, [220, 145] => [255, 136, 0],
      [195, 145] => [119, 119, 119], [192, 145] => face,
      # A date's fields, with a gap between two of them; a file input's button, and what it says of its files.
      [20, 186] => black, [90, 186] => black, [34, 186] => white,
      [14, 227] => face, [30, 227] => black, [137, 227] => page, [150, 227] => black
    })
  end

  it 'names the file chosen in a file input, and counts several' do
    session = visit(<<~HTML, css: 'input{position:absolute;left:0;margin:0;width:380px;font:10px/1 Ahem}::file-selector-button{display:none}')
      <input type=file id=one style="top:0"><input type=file id=many multiple style="top:40px">
    HTML
    Dir.mktmpdir {|dir|
      paths = %w[abcdefgh.txt b.txt].map {|name| File.join(dir, name).tap {|path| File.write(path, 'x') } }
      session.attach_file 'one', paths.first
      session.attach_file 'many', paths
    }
    image = shot(session)
    # (…`abcdefgh.txt`, twelve letters, and `2 files`, seven with a space among them)
    expect_pixels(image, {[5, 5] => black, [115, 5] => black, [125, 5] => page, [5, 45] => black, [15, 45] => page, [65, 45] => black, [75, 45] => page})
  end

  # …of what surrounds a box or fills it at a size not its own: a picture with nothing of its far edge at the near one, the
  # one broken side of a rounded box, dashes that meet at a corner, a row's shadow round all of it, and no background of a
  # column no cell starts in; a border image past the box in a group; a tile of a fraction of a pixel, which Firefox has
  # whole and Chrome fades; an image of no image's type. The shades of an engraved border are Chrome's, and so is a row's
  # background inside the round corners of its cell, which Firefox leaves square.
  it 'paints the edges of what is stretched, rounded, broken, shared by cells or outside its box' do
    session = visit(<<~HTML, css: 'i,table,hr{position:absolute;box-sizing:border-box}table{border-spacing:0}td{padding:0;width:30px;height:20px}hr{margin:0;width:40px}')
      <i style="left:0;top:0;width:80px;height:60px;background:url(/t.png) 0 0/100% 100%"></i>
      <i style="left:100px;top:0;width:60px;height:40px;border-bottom:4px dashed red;border-radius:10px"></i>
      <i style="left:180px;top:0;width:80px;height:40px;border:8px dashed rgba(255,0,0,.5)"></i>
      <table style="left:280px;top:0"><tr style="box-shadow:inset 4px 0 0 blue"><td><td><td></table>
      <table style="left:280px;top:130px"><tr style="background:red"><td style="border-radius:10px"></table>
      <table style="left:280px;top:30px"><col><col style="background:red"><tr><td colspan=2></table>
      <div style="position:absolute;left:0;top:80px;opacity:.99">
        <i style="left:30px;top:10px;width:40px;height:30px;border:5px solid red;border-image:linear-gradient(blue,blue) 1;border-image-outset:10px"></i>
      </div>
      <i style="left:100px;top:80px;width:60px;height:40px;background:linear-gradient(red,red) 10px 10px/20.5px 20.5px no-repeat"></i>
      <hr style="left:180px;top:80px;border-width:4px">
      <i style="left:240px;top:80px;width:40px;height:40px;border:8px inset #400"></i>
      <i style="left:0;top:150px;width:60px;height:40px;background:url(/untyped)"></i>
    HTML
    expect_pixels(shot(session), {
      [1, 15] => red, [78, 15] => green, [30, 1] => red, [30, 58] => blue,
      [130, 1] => page, [101, 20] => page, [130, 38] => red,
      [184, 4] => [255, 127, 110], [184, 20] => page,
      [281, 10] => blue, [312, 10] => page, [342, 10] => page, [300, 40] => page, [330, 40] => page,
      [281, 131] => page, [295, 140] => red,
      [22, 100] => blue, [50, 82] => blue, [50, 100] => page,
      [110, 95] => red, [130, 100] => red, [131, 100] => page,
      [200, 81] => [154, 154, 154], [200, 86] => [238, 238, 238], [260, 83] => [152, 0, 0], [260, 117] => [237, 0, 0],
      [2, 152] => red, [12, 152] => green
    })
  end

  # …in more groups than nest (paint.rs `SURFACES_NESTED`), each a picture in the one around it: the innermost box's own
  # opacity and mask, and those of the ones just around it; a mask of as many layers; and a `<foreignObject>`. (Chrome's and Firefox's shades.)
  it 'paints a box in a hundred groups, and one under a hundred layers of mask' do
    nested  = ->(box) { "#{'<div style="opacity:.9999">' * 100}#{box}#{'</div>' * 100}" }
    session = visit(<<~HTML, css: 'i{position:absolute;top:10px;width:60px;height:40px;background:#000}')
      #{nested.('<div style="opacity:.5"><i style="left:10px;opacity:.5"></i></div>')}
      #{nested.('<i style="left:80px;opacity:0"></i>')}
      #{nested.('<i style="left:150px;mask:linear-gradient(90deg,#000 50%,transparent 50%)"></i>')}
      <i style="left:220px;mask:#{(['linear-gradient(#000 0 0) intersect'] * 99).join(',')},linear-gradient(90deg,#000 50%,transparent 50%)"></i>
      #{nested.('<svg style="position:absolute;left:290px;top:10px" width="60" height="40"><foreignObject width="60" height="40"><i style="top:0"></i></foreignObject></svg>')}
    HTML
    expect_pixels(shot(session), {
      [40, 30] => [191, 191, 165], [110, 30] => page, [160, 30] => black, [200, 30] => page, [230, 30] => black, [270, 30] => page,
      [320, 30] => black
    })
  end

  # A glyph is at the nearest quarter of a pixel of where its text is, in Chrome 159 and Firefox 162: what is a hundredth of a
  # pixel from another looks the same.
  it 'draws a glyph at a quarter of a pixel' do
    at      = [10, 10.12, 10.15, 10.35, 10.4, 10.6, 10.65, 10.85, 10.9]
    session = visit(at.each_with_index.map {|x, i| %(<p style="left:#{x}px;top:#{i * 30}px">X) }.join, css: 'body{background:#fff}p{position:absolute;margin:0;font:20px/20px Ahem}')
    image   = shot(session)
    covered = at.each_index.map {|i| 1 - (image[10, (i * 30) + 10][0] / 255r) }
    expect(covered.map {|part| (part * 4).round(1).to_f }).to eq([4, 4, 3, 3, 2, 2, 1, 1, 0])
  end

  # A box broken over columns: its `clip-path` is sliced with it, over the pieces (CSS Masking 1 §5.1; Chrome lays the whole
  # of it at each piece's corner, which is red at [75, 65] and not at [75, 55], and Firefox paints the first piece
  # alone), and what overflows it is clipped at each piece's own edge, the gap between the columns empty.
  it 'clips a box broken over columns piece by piece' do
    session = visit(<<~HTML, css: <<~CSS)
      <div class=m><div style="clip-path:inset(0 20px 0 0);background:red"></div></div>
      <div class=m style="top:50px"><div style="clip-path:inset(10px 0);background:red"></div></div>
      <div class=m style="top:100px"><div style="overflow:clip;position:relative;border:solid lime;border-width:10px 0"><p></p></div></div>
    HTML
      .m { position: absolute; left: 0; top: 0; width: 110px; height: 40px; columns: 2; column-gap: 10px; column-fill: auto }
      .m > div { height: 60px; box-sizing: border-box }
      p { position: absolute; left: -10px; top: -10px; margin: 0; width: 80px; height: 45px; background: blue }
    CSS
    expect_pixels(shot(session), {
      [15, 5] => red, [15, 35] => red, [40, 20] => page, [75, 5] => red, [95, 5] => page, [15, 55] => page, [15, 85] => red, [75, 55] => red, [75, 65] => page,
      [15, 105] => lime, [15, 120] => blue, [45, 120] => blue, [55, 105] => page, [55, 120] => page, [75, 103] => blue, [75, 115] => lime
    })
  end

  it "leaves a fieldset's border behind its legend out of the first of its pieces alone" do
    session = visit(<<~HTML)
      <div style="columns:2;column-gap:20px;width:200px;height:60px;column-fill:auto"><fieldset style="margin:0;padding:0;border:10px solid red;height:80px;box-sizing:border-box">
      <legend style="padding:0;margin-left:20px;height:30px;width:20px"></legend></fieldset></div>
    HTML
    expect_pixels(shot(session), {
      [5, 5] => page, [5, 15] => red, [25, 15] => red, [40, 15] => page, [60, 15] => red, [5, 55] => red, [60, 55] => page, [115, 5] => red, [150, 5] => page, [150, 15] => red
    })
  end

  # The box of a `::first-line` is round all that is on the line, as tall as its font's glyphs, under the inline boxes on it.
  # (Chrome 159 and Firefox 162; but Firefox stretches a gradient over the width of all the block's lines.)
  it "paints a first line's background and its lines" do
    session = visit(<<~HTML, css: <<~CSS)
      <p>XX XX XXX<p style="left:150px;text-align:right">XX XX XXX<p style="left:280px"><b>X</b> XX XXX
      <p style="top:100px;left:10px;padding-left:10px;text-indent:20px">XX X XXX
      <p style="top:100px;left:150px" class=l>XX XX XXX<p style="top:100px;left:280px" class=t>XX XX XXX
      <p style="top:200px;writing-mode:vertical-rl;height:110px;width:80px">XX XX XXX
      <p style="top:200px;left:150px;columns:2;column-gap:10px;column-fill:auto;height:80px"><br>X X X
      <p style="top:200px;left:280px" class=g>XX XX XXX
    HTML
      p { position: absolute; left: 10px; top: 0; margin: 0; width: 110px; font: 20px/40px Ahem }
      p::first-line { background: lime }
      b { background: red; padding: 0 10px; color: transparent; font-weight: 400 }
      .l { text-decoration: underline 4px red; text-underline-offset: 4px }
      .l::first-line { background: none; text-decoration: overline 4px blue; color: transparent }
      .t::first-line { background-clip: text; color: transparent }
      .g::first-line { background: linear-gradient(90deg, red 50%, blue 50%) }
    CSS
    expect_pixels(shot(session), {
      [55, 20] => lime, [65, 20] => lime, [55, 5] => page, [55, 35] => page, [115, 20] => page, [15, 60] => black, [75, 60] => page,
      [205, 20] => lime, [155, 20] => page, [285, 20] => red, [325, 20] => lime,
      [30, 120] => page, [90, 120] => lime, [125, 120] => page,
      [200, 107] => blue, [200, 120] => page, [200, 132] => red,
      [285, 125] => lime, [375, 125] => lime, [330, 125] => page,
      [70, 250] => lime, [55, 250] => page, [155, 220] => page,
      [325, 220] => red, [335, 220] => blue
    })
  end

  # …of a block that is the first box in one with a `::first-line`, too (CSS Pseudo-Elements 4 §2.1.1 and Chrome; not Firefox).
  it 'paints the first line of a block in one' do
    session = visit(<<~HTML, css: <<~CSS)
      <ol><li><div>XX XX XXX</div><div>X</div></ol><section><p><i>XX</i> XX XXX</section>
    HTML
      ol, section { position: absolute; left: 50px; top: 0; margin: 0; padding: 0; width: 110px; font: 20px/40px Ahem; color: black }
      section { left: 200px }
      p { margin: 0 }
      li::first-line, section::first-line { background: lime; color: blue; text-decoration: underline 4px red; text-underline-offset: 4px }
    CSS
    expect_pixels(shot(session), {
      [55, 20] => blue, [95, 20] => lime, [55, 33] => red, [165, 20] => page, [55, 60] => black, [55, 73] => page,
      [205, 20] => blue, [245, 20] => lime, [205, 33] => red, [205, 60] => black
    })
  end

  # …and its opacity, which Chrome leaves it without: CSS Pseudo-Elements 4 §2.1.2 has the property apply, and Firefox 162
  # does. What is on the line fades as one picture.
  it 'fades a first line' do
    session = visit(<<~HTML, css: <<~CSS)
      <p>XX XX XXX<p style="left:150px"><b>XX</b> XX XXX<p style="left:280px" class=n>XX XX XXX
    HTML
      p { position: absolute; left: 10px; top: 0; margin: 0; width: 110px; font: 20px/40px Ahem }
      p::first-line { background: lime; opacity: .5 }
      .n::first-line { opacity: 0 }
    CSS
    faded = [128, 128, 111]
    expect_pixels(shot(session), {
      [15, 20] => faded, [55, 20] => [128, 255, 111], [15, 60] => black, [195, 20] => [128, 255, 111], [215, 20] => faded,
      [285, 20] => page, [285, 60] => black
    })
  end

  it 'draws a float over the block a link beside it is broken around, and the lines of the link over both' do
    session = visit(<<~HTML, css: 'a { background: lime; color: transparent; font: 20px/20px Ahem } i { float: left; width: 100px; height: 60px; background: red }')
      <i></i><a href="#">X<div style="height:30px;margin-top:-10px;background:blue"></div></a>
    HTML
    expect_pixels(shot(session), {[50, 30] => red, [110, 15] => lime, [150, 15] => blue, [110, 30] => blue})
  end

  # (…as a hit on them has it: paint_order_spec.rb)
  it 'draws the lines of a link after the block it is broken around over the text in that, and a text over the box before it' do
    session = visit(<<~HTML, css: '* { font: 20px/20px Ahem; margin: 0 } a { background: lime; color: transparent } div { color: blue } i { background: red; color: transparent }')
      <a href="#">X<div style="margin-bottom:-10px">XXX</div>X</a><p>X<i style="margin-right:-20px">XX</i>X</p>
    HTML
    expect_pixels(shot(session), {[10, 15] => lime, [10, 25] => blue, [10, 35] => lime, [30, 35] => blue, [30, 60] => red, [50, 60] => black})
  end

  it 'draws the lines of a link after the block it is broken around over those of the inline box it is in' do
    session = visit(<<~HTML, css: 'body { margin: 0 } * { font: 20px/20px Ahem; color: transparent } span { background: red } a { background: lime }')
      <span>X<a href="#">X<div>X</div>X</a>X</span>
    HTML
    expect_pixels(shot(session), {[10, 10] => red, [30, 10] => lime, [10, 50] => lime, [30, 50] => red})
  end

  it 'draws no background of an inline box behind a block it is broken around that is wider than where the two are' do
    session = visit(<<~HTML, css: 'body { margin: 0 20px } * { font: 20px/20px Ahem } span { background: lime; color: blue } div { margin: 0 -10px; background: red }')
      <span><div>XX</div>X</span>
    HTML
    expect_pixels(shot(session), {[15, 10] => blue, [30, 10] => blue, [100, 10] => red, [30, 30] => blue, [50, 30] => page})
  end

  # `background-clip: border-area` (CSS Backgrounds 4 §2.4): what the borders cover, whatever their colour — a dash's gap and
  # the middle of a double one none of it — and the text besides, where it says both.
  it 'clips a background to the borders, and to the borders and the text' do
    session = visit(<<~HTML, css: <<~CSS)
      <b></b><b class=t>X</b><b style="border-style:double"></b><b style="border:0"></b>
      <b style="background:border-area lime"></b><b style="border-color:rgba(0,0,255,.5)"></b><b style="border-style:hidden"></b>
    HTML
      b { float: left; width: 20px; height: 20px; margin: 5px; border: 15px solid transparent; font: 20px/20px Ahem; color: transparent }
      b { background: linear-gradient(red, red) border-box border-area }
      .t { background-clip: border-area text; padding-right: 20px }
    CSS
    expect_pixels(shot(session), {
      [10, 30] => red, [30, 10] => red, [30, 30] => page, [70, 30] => red, [90, 30] => red, [110, 30] => page, [125, 30] => red,
      [147, 30] => red, [152, 30] => page, [157, 30] => red, [170, 30] => page, [220, 15] => page, [240, 30] => lime, [260, 30] => page,
      [300, 30] => [128, 0, 128], [320, 30] => page
    })
  end

  # CSS Text Decoration 4 §2.1: the browser's own mark, which heeds no other property of the decoration. Chrome's and
  # Firefox's are a red wave one pixel thick under a spelling error, whatever the text's size, style and colour; a grammar
  # error's is grey in Chrome, as here, and green in Firefox.
  it 'marks a spelling error and a grammar error' do
    session = visit(<<~HTML, css: <<~CSS)
      <p>X<p class=s>X<p class=s style="text-decoration: spelling-error solid 9px blue">X<p class=g>X
    HTML
      p { float: left; margin: 0 5px 0 0; width: 40px; font: 40px/60px Ahem; color: transparent }
      .s { text-decoration: spelling-error }
      .g { text-decoration-line: grammar-error }
    CSS
    image = shot(session)
    under = ->(x) { (x...x + 40).flat_map {|at| (30...60).map {|y| image[at, y].first(3) } }.tally }
    plain, spelling, styled, grammar = [0, 45, 90, 135].map(&under)
    expect(plain.keys).to eq([page])
    expect(styled).to eq(spelling)
    expect(spelling.size).to be > 2
    expect(spelling.keys).to all(satisfy {|r, g, b| r == 255 && (g - b).between?(0, 34) })
    expect(grammar.keys - [page]).to all(satisfy {|r, g, b| (r - g).abs <= 8 && r < 255 })
  end
end
