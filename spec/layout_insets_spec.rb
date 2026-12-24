require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# `right` / `bottom` insets, and the `inset` shorthand. An out-of-flow box with
# both insets on an axis and an auto size stretches between them — which is what
# makes `position: fixed; inset: 0` (every modal backdrop) actually cover the
# viewport, and so occlude what is under it.
#
# The expected numbers are real Chrome's, read off the same markup with
# `--headless --dump-dom` at a 1024-wide window (only the viewport HEIGHT
# differs there: Chrome's window chrome leaves 681px, ours is a full 768).
RSpec.describe 'layout insets' do
  def body
    <<~HTML
      <!DOCTYPE html>
      <html><head><style>
        body { margin: 0 }
        #stretch { position: absolute; left: 10px; right: 20px; top: 0; height: 5px }
        #pin { position: fixed; right: 0; bottom: 0; width: 30px; height: 20px }
        #rel { position: relative; right: 10px; bottom: 4px; width: 50px; height: 5px }
        #overlay { position: fixed; inset: 0 }
        #toast { position: fixed; left: 0; bottom: 0; width: 200px }
        #tip { position: absolute; left: 0; bottom: 0; width: 60px }
      </style></head><body>
        <div id="stretch"></div><div id="pin"></div><div id="rel"></div>
        <div id="toast"><div style="height:40px"></div></div>
        <div id="tip">hello</div>
        <div id="inline-pin" style="position:fixed;right:0;bottom:0;width:30px;height:20px"></div>
        <div id="overlay"></div>
      </body></html>
    HTML
  end

  def session
    app = lambda {|_env| [200, {'content-type' => 'text/html'}, [body]] }
    s = simulated_session(app)
    s.visit '/'
    s
  end

  def rect_of(s, id)
    s.evaluate_script("(b => [b.x, b.y, b.width, b.height])(document.getElementById('#{id}').getBoundingClientRect())")
  end

  it 'stretches an out-of-flow box between opposite insets' do
    # Chrome: 10 0 994 5 — the auto width is containing block − left − right.
    expect(rect_of(session, 'stretch')).to eq([10, 0, 994, 5])
  end

  it 'positions a sized box against the far edge' do
    # Chrome: 994 661 30 20 (661 = its 681px viewport − 20); ours is 768 − 20.
    expect(rect_of(session, 'pin')).to eq([994, 748, 30, 20])
  end

  it 'shifts a relative box by the opposite-edge insets' do
    # Chrome: -10 -4 50 5 — `right`/`bottom` shift left/up without moving the flow.
    expect(rect_of(session, 'rel')).to eq([-10, -4, 50, 5])
  end

  it 'lifts a bottom-anchored box by the auto height it turns out to have' do
    s = session
    # Chrome: 0 641 200 40 (641 = its 681px viewport − the 40px the child contributes); ours 768−40.
    # The height isn't known until the box's own flow is laid out, so placing it needs a second pass.
    expect(rect_of(s, 'toast')).to eq([0, 728, 200, 40])
    # Text-only, so the height is the font's own line box (18, as Chrome measures) —
    # what matters is that an out-of-flow text box has a non-zero, hittable box at the bottom edge.
    expect(rect_of(s, 'tip')).to eq([0, 750, 60, 18])
  end

  it 'reads insets off the inline `style` attribute, not just stylesheets' do
    # How every popper / toast / dropdown positions itself at runtime (`el.style.bottom = …`).
    # Chrome: 994 661 30 20.
    expect(rect_of(session, 'inline-pin')).to eq([994, 748, 30, 20])
  end

  it 'lets an inline value beat a stylesheet rule for the same inset' do
    s = session
    s.execute_script("document.getElementById('pin').style.right = '100px'")
    expect(rect_of(s, 'pin')).to eq([894, 748, 30, 20])
  end

  it 'insets an anchored box by its own margin, whichever edge it is anchored to' do
    # A margin is part of where an out-of-flow box sits, `auto` or not — and the box has to REPORT
    # the same figure it was placed by. Chrome, in a 400x300 relative containing block:
    # `left: 20; margin-left: 30` sits at 50, and `right: 10; margin-right: 7` at 343 (400−10−40−7).
    markup = <<~HTML
      <div id="cb" style="position:relative;width:400px;height:300px">
        <div id="lead" style="position:absolute;top:10px;left:20px;margin:20px 0 0 30px;width:50px;height:50px"></div>
        <div id="trail" style="position:absolute;bottom:10px;right:10px;margin:0 7px 5px 0;width:40px;height:40px"></div>
        <div id="mid" style="position:absolute;top:0;bottom:0;left:0;height:50px;width:60px;margin:auto"></div>
      </div>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{markup}</body>)]] })
    s.visit '/'
    expect(rect_of(s, 'lead')).to  eq([50, 30, 50, 50])
    expect(rect_of(s, 'trail')).to eq([343, 245, 40, 40])
    # Between BOTH insets, an `auto` margin takes the slack (§10.6.4) — and reports it: Chrome says
    # `125px`, not `auto` and not `0px`.
    expect(rect_of(s, 'mid')).to eq([0, 125, 60, 50])
    # A box STRETCHED between two insets is that gap less its own margins, on both axes: Chrome
    # makes `inset: 0; margin: 10px` in a 400x300 block 380x280, not 400x300 hanging off both far
    # edges.
    stretch = <<~HTML
      <div id="cb2" style="position:relative;width:400px;height:300px">
        <div id="inset" style="position:absolute;inset:0;margin:10px"></div>
      </div>
    HTML
    s2 = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<body style="margin:0">#{stretch}</body>)]] })
    s2.visit '/'
    expect(rect_of(s2, 'inset')).to eq([10, 10, 380, 280])
    expect(s.evaluate_script("getComputedStyle(document.getElementById('mid')).marginTop")).to eq('125px')
    expect(s.evaluate_script("getComputedStyle(document.getElementById('lead')).marginLeft")).to eq('30px')
  end

  it 'stretches `inset: 0` across the whole viewport, occluding what is under it' do
    s = session
    # Chrome: 0 0 1024 681 (viewport-filling); ours 768 tall.
    expect(rect_of(s, 'overlay')).to eq([0, 0, 1024, 768])
    # The point of a backdrop: content beneath it is no longer reachable.
    expect(s.find('#rel', visible: :all)).to be_obscured
  end

  # An intrinsic-size KEYWORD height is no `auto`: between both vertical insets the box is its content's height and
  # its auto margins centre it in the rest (CSS Sizing 3 §3.1). Chrome: `e` 291 18 (centred in 200 from 200) and `f`
  # at the top, 18 tall — where stretching them both reported 200 tall.
  it 'gives an out-of-flow box with a keyword height its content height between both insets' do
    html = '<!DOCTYPE html><body style="margin:0"><div style="position:relative;height:200px;margin-top:200px">' \
           '<div id="e" style="position:absolute;top:0;bottom:0;height:fit-content;margin:auto">e</div>' \
           '<div id="f" style="position:absolute;top:0;bottom:0;height:min-content">f</div></div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    expect(%w[e f].map {|id| rect_of(s, id).values_at(1, 3) }).to eq([[291, 18], [200, 18]])
  end

  # …which is how a MODAL `<dialog>` sits in the middle of the viewport: HTML's UA sheet makes it `position: fixed;
  # inset-block: 0; height: fit-content; margin: auto`, and a non-modal open one `position: absolute` at its static
  # position. Chrome, at its 681px viewport: the modal at 473 312.5 78 56 — (681 - 56) / 2 down — and the open one at
  # 455 50 113.98 56 (its width `fit-content`, its box the UA's `padding: 1em` and 3px `border: solid`). The modal's
  # 77.99 is its text's width measured here, where Chrome's shaping rounds it to 78.
  it 'centres a modal dialog in the viewport and leaves an open one at its static position' do
    html = '<!DOCTYPE html><body style="margin:0"><p>before</p><dialog id="d" open>hello dialog</dialog><dialog id="m">modal</dialog>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s.execute_script("document.getElementById('m').showModal()")
    height = s.evaluate_script('innerHeight')
    expect(rect_of(s, 'm').map {|v| v.round(2) }).to eq([473, (height - 56) / 2.0, 77.99, 56])
    expect(rect_of(s, 'd').map {|v| v.round(2) }).to eq([455.01, 50, 113.98, 56])
    # (…and its UA `max-height` computes to its canonical sum: Chrome, `calc(100% - 38px)`)
    expect(s.evaluate_script("getComputedStyle(document.getElementById('m')).maxHeight")).to eq('calc(100% - 38px)')
  end

  # Which axis is the inline one is the containing block's to say: the principal writing mode's for the viewport — the body's
  # — and for an inline box that of the block it is in. (Chrome and Firefox.)
  {
    'the viewport of a vertical body' => [
      'body { writing-mode: vertical-rl }',
      '<div id=x style="position:fixed;inset:0;margin:0 auto;width:2000px;height:20px"></div><div id=y style="position:fixed;inset:0;margin:auto 0;width:20px;height:3000px"></div>',
      [-488, 0]
    ],

    'an inline box of a horizontal block in a vertical page' => [
      'html { writing-mode: vertical-rl }',
      '<div style="writing-mode:horizontal-tb;font:16px/22px monospace;position:absolute;left:50px;top:100px">x<span style="position:relative">abc<b id=x style="position:absolute;inset:0;margin:0 auto;width:250px;height:20px"></b><b id=y style="position:absolute;inset:0;margin:auto 0;width:20px;height:50px"></b></span></div>',
      [60, 86]
    ]
  }.each do |what, (css, markup, figures)|
    it "shares less than no room between `auto` margins in the axes of #{what}" do
      page = "<!doctype html><meta charset=utf-8><style>body { margin: 0 } #{css}</style><body>#{markup}</body>"
      s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] })
      s.visit '/'

      expect(s.evaluate_script('[Math.round(x.getBoundingClientRect().x), Math.round(y.getBoundingClientRect().y)]')).to eq(figures)
    end
  end

  # (CSS 2.2 §10.6.4; Chrome and Firefox.)
  it 'leaves a box no height where its insets leave it no room' do
    expect_boxes(
      '<div style="height:0;position:relative"><div class="m" style="position:absolute;inset:0"><div class="m" style="height:50%">z</div></div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 0]],
      '<div style="height:10px;position:relative"><div class="m" style="display:flex;position:absolute;inset:8px 0"><canvas class="m" width="20" height="60"></canvas></div></div>' =>
        [[0, 8, 300, 0], [0, 8, 0, 0]],
      '<div style="height:0;position:relative"><div class="m" style="position:absolute;inset:0;padding:3px;min-height:5px">z</div></div>' =>
        [[0, 0, 300, 11]],
      # (…a table as tall as its rows all the same)
      '<div style="height:0;position:relative"><table class="m" style="position:absolute;inset:0"><tr><td class="m">z</table></div>' =>
        [[0, 0, 16, 28], [2, 2, 12, 24]]
    )
  end

  # (CSS Box Alignment 3 §6.1.1, §6.2.1: `justify-self` along the containing block's inline axis, `align-self` along its block
  # axis, whichever way those run. Chrome and Firefox.)
  it 'aligns a box between its insets along the lines of its containing block and across them' do
    expect_boxes(
      '<div style="position:relative;writing-mode:vertical-lr;height:40px;width:50px"><hr class="m" style="margin:0;position:absolute;top:0;bottom:0;left:0;align-self:center"></div>' =>
        [[0, 0, 2, 40]],
      '<div style="position:relative;writing-mode:vertical-lr;height:40px;width:50px"><hr class="m" style="margin:0;position:absolute;top:0;bottom:0;left:0;justify-self:center"></div>' =>
        [[0, 19, 2, 2]],
      '<div style="position:relative;writing-mode:vertical-rl;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px"></div></div>' =>
        [[30, 0, 20, 10]],
      '<div style="position:relative;writing-mode:vertical-rl;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px;align-self:end;justify-self:end"></div></div>' =>
        [[0, 30, 20, 10]],
      '<div style="position:relative;writing-mode:vertical-rl;direction:rtl;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px"></div></div>' =>
        [[30, 30, 20, 10]],
      '<div style="position:relative;writing-mode:vertical-lr;height:40px;width:50px"><div class="m" style="writing-mode:vertical-rl;direction:rtl;position:absolute;inset:0;width:20px;height:10px;align-self:self-start;justify-self:self-start"></div></div>' =>
        [[30, 30, 20, 10]],
      '<div style="position:relative;writing-mode:vertical-lr;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px;justify-self:right"></div></div>' =>
        [[0, 30, 20, 10]],
      '<div style="position:relative;writing-mode:sideways-lr;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px;justify-self:right"></div></div>' =>
        [[0, 0, 20, 10]],
      '<div style="position:relative;writing-mode:sideways-lr;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px;justify-self:left"></div></div>' =>
        [[0, 30, 20, 10]],
      '<div style="position:relative;height:40px;width:50px"><div class="m" style="writing-mode:vertical-rl;position:absolute;inset:0;width:20px;height:10px;align-self:self-end;justify-self:self-start"></div></div>' =>
        [[30, 30, 20, 10]],
      '<div style="position:relative;writing-mode:vertical-lr;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:70px;height:50px;align-self:center;justify-self:center"></div></div>' =>
        [[0, 0, 70, 50]],
      '<div style="position:relative;writing-mode:vertical-rl;direction:rtl;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:70px;height:50px;margin:auto"></div></div>' =>
        [[-10, -10, 70, 50]],
      '<div style="position:relative;writing-mode:vertical-rl;height:40px;width:50px"><div class="m" style="position:absolute;inset:0;width:20px;height:10px;align-self:safe end"></div></div>' =>
        [[0, 0, 20, 10]]
    )
  end

  # (…and the viewport is the containing block of the principal writing mode. Chrome and Firefox, whose viewports are less tall.)
  {
    'direction: rtl'                            => [964, 10],
    'writing-mode: vertical-rl'                 => [964, 10],
    'writing-mode: vertical-rl; direction: rtl' => [964, 748],
    'writing-mode: vertical-lr; direction: rtl' => [10, 748],
    'writing-mode: sideways-lr'                 => [10, 748]
  }.each do |css, corner|
    it "starts a fixed box between its insets where a page of `#{css}` does" do
      page = "<!doctype html><meta charset=utf-8><style>body { margin: 0 }</style><body><div id=x style='position:fixed;inset:10px;width:50px;height:10px'></div>"
      s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] })
      s.visit '/'

      # (…as it does once the page is turned by a script)
      expect(rect_of(s, 'x')).to eq([10, 10, 50, 10])
      s.execute_script("document.documentElement.style.cssText = '#{css}'")
      expect(rect_of(s, 'x')).to eq([*corner, 50, 10])
    end
  end

  # (CSS Sizing 4 §4.3: the automatic minimum, where its `min-height` is `auto` and it is no scroll container. Chrome and Firefox.)
  it 'makes a box of a ratio no shorter than its content between its insets' do
    expect_boxes(
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1">a</div></div>' =>
        [[0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;overflow:hidden">a</div></div>' =>
        [[0, 0, 10, 10]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;min-height:0">a</div></div>' =>
        [[0, 0, 10, 10]],
      '<div style="position:relative;height:50px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1">a</div></div>' =>
        [[0, 0, 50, 50]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;max-height:15px">a</div></div>' =>
        [[0, 0, 10, 15]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:flex"><div class="m">a</div></div></div>' =>
        [[0, 0, 10, 10], [0, 0, 10, 10]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:flex;flex-direction:column"><div class="m" style="flex:1">a</div></div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;display:grid"><div class="m">a</div></div></div>' =>
        [[0, 0, 10, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1"><div class="m" style="height:50%"></div>a</div></div>' =>
        [[0, 0, 10, 27], [0, 0, 10, 5]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1;bottom:auto;height:10px">a</div></div>' =>
        [[0, 0, 10, 10]],
      '<div style="position:relative;height:10px;width:100px"><div class="m" style="position:absolute;top:0;bottom:0;aspect-ratio:1">a<br>b</div></div>' =>
        [[0, 0, 10, 44]]
    )
  end

  # CSS Position 3 §3.5.1: with neither inset of an axis given, the room is what its static position leaves. Chrome's figures;
  # Firefox has no `stretch`.
  it 'stretches a box to what its static position leaves of its containing block' do
    expect_boxes(
      '<div style="position:relative;height:100px"><p style="margin:0;height:20px"></p><div class="m" style="position:absolute;height:stretch;width:9px"></div></div>' => [[0, 20, 9, 80]],
      '<div style="position:relative;height:100px;width:200px;padding-left:30px"><div class="m" style="position:absolute;width:stretch;height:5px"></div></div>' => [[30, 0, 200, 5]],
      '<div style="position:relative;height:100px"><div class="m" style="position:absolute;height:stretch;width:stretch;top:10px;left:7px"></div></div>' => [[7, 10, 293, 90]],
      '<div style="position:relative;height:100px;width:200px;padding:8px"><p style="margin:0;height:20px"></p><div style="display:flex"><div class="m" style="position:absolute;height:stretch;width:9px"></div></div></div>' => [[8, 28, 9, 88]]
    )
  end
end
