# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# The documents a page's frames hold, in a screenshot of it (ext/csim_native/src/paint.rs `paint_frames`). Every colour is the
# one Chrome 159 and Firefox 161 both have at that pixel, where the example does not say otherwise.
RSpec.describe 'painted frames' do
  # …each of `pages` served at its path.
  def visit(body, css: '', pages: {})
    html = %(<!doctype html><meta charset=utf-8><style>body{margin:0;background:#ffd}iframe{border:0;width:80px;height:60px}#{css}</style>#{body})
    Capybara.register_driver(:sim_frames) {|a| Capybara::Simulated::Driver.new(a, viewport: [400, 300]) }
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'], html)]] }, mode: :sim_frames)
    session.visit '/'
    session
  end

  def shot(session, **opts)
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path, **opts)
      Raster.read(path)
    }
  end

  # The colour at each point of `expected`, each channel within what engines round a blend by.
  def expect_pixels(image, expected)
    off = expected.reject {|(x, y), color| image[x, y].first(3).zip(color).all? {|a, b| (a - b).abs <= 3 } }
    expect(off.to_h {|(x, y), color| [[x, y], {is: image[x, y].first(3), browsers: color}] }).to eq({})
  end

  def page = [255, 255, 221]

  it 'paints a frame in its content box, under its clips, its transform and its opacity' do
    session = visit(<<~HTML, css: 'iframe{position:absolute}')
      <iframe style="left:10px;top:10px;border:5px solid #00f;padding:5px;background:#fc0" srcdoc="<body style='margin:0;background:#0a0'>"></iframe>
      <iframe style="left:130px;top:10px" srcdoc="<body style='margin:0'><div style='width:40px;height:30px;background:red'>"></iframe>
      <iframe style="left:230px;top:10px;border-radius:30px" srcdoc="<body style='background:#00f'>"></iframe>
      <iframe style="left:320px;top:10px;clip-path:circle(20px)" srcdoc="<body style='background:#80f'>"></iframe>
      <iframe style="left:20px;top:110px;transform:rotate(90deg)" srcdoc="<body style='margin:0;background:#0ff'><div style='width:20px;height:60px;background:#f0f'>"></iframe>
      <svg style="position:absolute;left:320px;top:110px" width=80 height=60><foreignObject width=50 height=60><iframe style="position:static" srcdoc="<body style='background:#a00'>"></iframe></foreignObject></svg>
      <div style="position:absolute;left:10px;top:210px;width:40px;height:60px;overflow:hidden"><iframe style="position:static" srcdoc="<body style='background:#0a0'>"></iframe></div>
      <iframe style="left:130px;top:210px;opacity:.5" srcdoc="<body style='background:#f00'>"></iframe>
      <iframe style="left:230px;top:210px;visibility:hidden" srcdoc="<body style='background:red'>"></iframe>
    HTML
    expect_pixels(
      shot(session),
      [12, 50]   => [0, 0, 255],     # the border, the padding, the document
      [17, 50]   => [255, 204, 0],
      [50, 50]   => [0, 170, 0],
      [140, 20]  => [255, 0, 0],     # …a transparent one: the page behind it
      [200, 60]  => page,
      [232, 12]  => page,            # …inside its rounded corners
      [270, 40]  => [0, 0, 255],
      [322, 12]  => page,            # …and its clip-path
      [360, 40]  => [136, 0, 255],
      [60, 105]  => [255, 0, 255],   # …turned with it
      [60, 160]  => [0, 255, 255],
      [25, 140]  => page,
      [330, 150] => [170, 0, 0],     # …in a foreignObject, clipped to it
      [385, 150] => page,
      [30, 240]  => [0, 170, 0],     # …in a box that clips it
      [70, 240]  => page,
      [170, 240] => [255, 127, 110], # …faded
      [260, 240] => page             # …hidden
    )
  end

  it 'paints the frames of a frame, and a frame as its own viewport is scrolled' do
    session = visit(<<~HTML, css: 'iframe{position:absolute}')
      <iframe style="left:130px;top:110px" srcdoc="<body style='margin:0;background:#eee'><iframe style='position:absolute;left:20px;top:20px;border:0;width:40px;height:30px' srcdoc='<body style=background:lime>'></iframe>"></iframe>
      <iframe id=s style="left:230px;top:110px" srcdoc="<body style='margin:0;background:#aaf'><div style='height:100px'></div><div style='height:20px;background:#f0f'></div><div style='height:500px'></div><div style='position:fixed;right:0;bottom:0;width:20px;height:20px;background:#000'>"></iframe>
      <div style="position:absolute;z-index:1;left:240px;top:120px;width:20px;height:20px;background:#fff"></div>
      <div style="height:900px"></div>
    HTML
    session.execute_script('s.contentWindow.scrollTo(0, 80)')
    frames = {
      [140, 115] => [238, 238, 238],
      [155, 135] => [0, 255, 0],
      [190, 160] => [238, 238, 238],
      [235, 140] => [255, 0, 255],
      [240, 160] => [170, 170, 255],
      [300, 160] => [0, 0, 0],       # …fixed in the frame's viewport
      [250, 130] => [255, 255, 255]  # a box over the frame
    }
    expect_pixels(shot(session), frames)
    # …where the page's own scroll puts them, and in a picture of all of it where they are
    session.execute_script('scrollTo(0, 100)')
    expect_pixels(shot(session), frames.transform_keys {|x, y| [x, y - 100] })
    expect_pixels(shot(session, full: true), frames)
  end

  # A frame between pixels is drawn on whole ones, no wider than it is and as sharp; one that skips its contents shows none
  # of them, nor does an image (CSS Contain 2 §4).
  it 'draws a frame between pixels on whole ones, and none of skipped contents' do
    session = visit(<<~HTML, css: 'iframe{position:absolute;width:50px;height:50px}')
      <iframe style="left:10.5px;top:10.5px" srcdoc="<body style='margin:0;background:#fff'><div style='width:20px;height:20px;background:#000'>"></iframe>
      <iframe style="left:100px;top:10px;content-visibility:hidden" srcdoc="<body style='background:red'>"></iframe>
      <canvas id=c width=50 height=50 style="position:absolute;left:200px;top:10px;content-visibility:hidden"></canvas>
    HTML
    session.execute_script("const g = c.getContext('2d'); g.fillStyle = 'red'; g.fillRect(0, 0, 50, 50)")
    expect_pixels(
      shot(session),
      [10, 20]  => page,
      [11, 20]  => [0, 0, 0],
      [30, 20]  => [0, 0, 0],
      [31, 20]  => [255, 255, 255],
      [60, 50]  => [255, 255, 255],
      [61, 50]  => page,
      [120, 30] => page,
      [220, 30] => page
    )
  end

  # A picture is no script: a frame of another origin is in it as one of the page's own is.
  it 'paints a cross-origin frame', :every_host_local do
    session = visit('<iframe src="http://other.test/in"></iframe>', pages: {'/in' => '<body style="background:#0a0">'})
    expect(session.evaluate_script('document.querySelector("iframe").contentDocument')).to be_nil
    expect_pixels(shot(session), [40, 30] => [0, 170, 0], [100, 30] => page)
  end

  it 'paints the document a frame has now, and none of one taken out' do
    session = visit('<iframe id=f srcdoc="<body style=background:#0a0>"></iframe>', pages: {'/next' => '<body id=next style="background:#00f">'})
    expect_pixels(shot(session), [40, 30] => [0, 170, 0])
    session.execute_script('f.removeAttribute("srcdoc"); f.src = "/next"')
    session.within_frame('f') { expect(session).to have_css('#next') }
    expect_pixels(shot(session), [40, 30] => [0, 0, 255])
    session.execute_script('f.contentDocument.body.style.background = "red"')
    expect_pixels(shot(session), [40, 30] => [255, 0, 0])
    session.execute_script('f.remove()')
    expect_pixels(shot(session), [40, 30] => page)
  end

  # CSS Color Adjustment 1 §2.4: a frame shows its page behind it — but one of another colour scheme than its container's an
  # opaque `Canvas` of its own. (The dark one is the engine's `Canvas`: Chrome's is rgb(18, 18, 18), Firefox's rgb(28, 27,
  # 34).)
  it 'puts an opaque canvas under a frame of another colour scheme' do
    session = visit(<<~HTML, css: 'body{background:#8cf}iframe{position:absolute;width:60px;height:40px}')
      <iframe style="left:10px;top:10px" srcdoc="<html style='color-scheme:light'>"></iframe>
      <iframe style="left:90px;top:10px;color-scheme:dark" srcdoc="<html style='color-scheme:light'>"></iframe>
      <iframe style="left:170px;top:10px" srcdoc="<html style='color-scheme:dark'>"></iframe>
      <iframe style="left:250px;top:10px;color-scheme:dark" srcdoc="<html style='color-scheme:dark'>"></iframe>
      <iframe id=blank style="left:330px;top:10px;color-scheme:dark"></iframe>
      <iframe style="left:10px;top:70px;color-scheme:light dark" srcdoc="<html style='color-scheme:normal'>"></iframe>
      <iframe style="left:90px;top:70px" srcdoc="<html style='background:rgba(255,0,0,.5)'><body style='margin:0;background:rgba(0,0,255,.5);height:20px'>"></iframe>
      <iframe style="left:170px;top:70px" srcdoc="<body style='margin:5px;height:20px;background:rgba(255,0,0,.5)'>"></iframe>
    HTML
    session.execute_script('blank.contentDocument.body.append("")')
    behind = [136, 204, 255]
    expect_pixels(
      shot(session),
      [40, 30]   => behind,
      [120, 30]  => [255, 255, 255],
      [200, 30]  => [30, 30, 30],
      [280, 30]  => behind,
      [360, 30]  => behind,
      [40, 90]   => behind,
      [120, 80]  => [98, 51, 191],    # the root's background over the frame's canvas, the body's on the body
      [120, 105] => [196, 102, 127],
      [200, 85]  => [196, 102, 127],  # …the body's over the canvas alone, where the root has none
      [200, 105] => [196, 102, 127]
    )
  end

  it 'paints a page of a dark colour scheme on a dark canvas, its text light' do
    session = visit('<p style="margin:0;font:60px/60px sans-serif">|</p>', css: ':root{color-scheme:dark}body{background:none}')
    image = shot(session)
    expect_pixels(image, [300, 200] => [30, 30, 30])
    expect((0...60).map {|x| image[x, 30].first }.max).to eq(232) # (…the engine's dark `CanvasText`)
  end

  it 'paints one its `<meta name=color-scheme>` says is dark so too' do
    session = visit('<meta name=color-scheme content=dark>', css: 'body{background:none}')
    expect_pixels(shot(session), [300, 200] => [30, 30, 30])
  end
end
