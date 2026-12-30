# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'
require_relative 'support/layout_golden'

# The lines beside a float go up to its `shape-outside` (css-shapes-1), where the float is placed, cleared and kept clear of by
# boxes as its margin box: a basic shape, one of its boxes with its corners, or what of an image is more opaque than
# `shape-image-threshold`, each grown by its `shape-margin`. The goldens carry Chrome 159's and Firefox 162's figures where they
# differ (2026-12-29); the choices between them:
#
# - an image is as large as the content box, which the text has it be "as if it were a replaced element whose specified width and
#   height are the same as the element's used content box size" (Firefox; Chrome has it at its natural size);
# - a box that starts a formatting context keeps clear of the margin box (Chrome; Firefox lets it in to the shape), and so does
#   another float, which goes as high as it can (Firefox; Chrome takes one written in a line below it where the line is beside);
# - a margin of part of a pixel round an image is as large as it is (Chrome has the next whole one, Firefox the one before);
# - a shape of no width is where its edges are (Firefox: "the shape's edges are still used"), and one of no height nowhere
#   (Chrome: "a horizontal line");
# - `path()` and `shape()` are shapes of a float as they are of a `clip-path`: css-shapes-1 (ED of 26 December 2026) has
#   "<basic-shape> = <basic-shape-rect> | <circle()> | <ellipse()> | <polygon()> | <path()> | <shape()>", and csswg-drafts#9728
#   resolved so (Chrome; Firefox 162 refuses the declaration, and its lines are beside the margin box).
#
# Two departures from the text, both engines being against it (Chrome 159, Firefox 162; 2026-12-30): insets that add up to more than
# the box are as they are, the shape of no width at the left one or of no height at the top one, where §3.1 has them "proportionally
# reduce the inset effect to 100%"; and a shape all past an edge of the margin box leaves the lines at that edge, where it "is
# clipped to the float's margin box" (§6.1) and nothing is left of it.
RSpec.describe 'shape-outside' do
  def page(body)
    html = %(<!doctype html><meta charset="utf-8"><body style="margin:0">#{body})
    ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
  end

  triangle = 'polygon(0 0, 100px 100px, 0 100px)'
  picture  = ->(size, shape) { "url(&quot;data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' #{size}>#{shape}</svg>&quot;)" }
  half     = picture.call("width='100' height='100'", "<path d='M0 0L100 100H0z'/>")
  upper    = picture.call("width='100' height='100'", "<path d='M0 0H100L0 100z'/>")
  small    = picture.call("width='50' height='50'", "<path d='M0 0L50 50H0z'/>")
  words    = 'mmmmmmm ' * 20
  block    = 'width:290px;font:10px/20px Arial'
  float    = 'float:left;width:100px;height:100px'

  beside = ->(style, box: block, text: words) { %(<div style="#{box}"><div style="#{float};#{style}"></div>#{text}</div>) }

  # The rows the lines of a text start at: their lefts, from the block's own.
  starts = <<~JS
    (() => {
      const block = document.querySelector('.b'), range = document.createRange();
      range.selectNodeContents(block);
      const left = block.getBoundingClientRect().left, rows = new Map();
      for (const r of range.getClientRects()) if (r.height < 30 && !rows.has(r.top)) rows.set(r.top, Math.round(r.left - left));
      return [...rows.values()].slice(0, 5);
    })()
  JS

  {
    'a circle'                                 => 'shape-outside:circle()',
    'a circle of a length'                     => 'shape-outside:circle(30px at 50px 30px)',
    'an ellipse'                               => 'shape-outside:ellipse(50px 30px at 0 50%)',
    'a polygon'                                => "shape-outside:#{triangle}",
    'a polygon past the margin box'            => 'shape-outside:polygon(0 0, 200px 0, 200px 200px, 0 200px)',
    'a polygon of two parts'                   => 'shape-outside:polygon(0 0, 80px 0, 80px 20px, 0 20px, 0 60px, 40px 60px, 40px 100px, 0 100px)',
    'an inset with corners'                    => 'shape-outside:inset(10px 20px round 30px)',
    'the margin box, rounded'                  => 'margin:20px;border-radius:50%;shape-outside:margin-box',
    'the margin box, its corners a little so'  => 'margin:20px;border-radius:5px;shape-outside:margin-box',
    'the border box'                           => 'margin:20px;border-radius:50%;shape-outside:border-box',
    'the padding box'                          => 'margin:5px;border:10px solid;border-radius:50%;shape-outside:padding-box',
    'the content box'                          => 'padding:10px;border:5px solid;shape-outside:content-box',
    'a circle in the content box'              => 'padding:20px;shape-outside:circle() content-box',
    'a shape and a margin'                     => "margin-right:40px;shape-outside:#{triangle};shape-margin:10px",
    'a margin of a percentage'                 => "margin-right:40px;shape-outside:#{triangle};shape-margin:5%",
    'a margin and no shape'                    => 'shape-margin:10px',
    'a float to the right'                     => 'float:right;shape-outside:polygon(100px 0, 0 100px, 100px 100px)',
    'a shape of no width'                      => 'shape-outside:inset(0 50% 0 50%)',
    'a shape of no height'                     => 'shape-outside:inset(50% 0 50% 0)',
    'insets that overlap'                      => 'shape-outside:inset(0 80px 0 40px)',
    'insets that overlap, and a margin'        => 'shape-outside:inset(0 80px 0 40px);shape-margin:5px',
    'insets that overlap down, and a margin'   => 'shape-outside:inset(75px 0 75px 0);shape-margin:20px',
    'a shape past the margin box'              => 'shape-outside:inset(0 -100px 0 150px)',
    'a polygon that goes level and back'       => 'shape-outside:polygon(0 0, 40px 0, 40px 45px, 80px 45px, 40px 45px, 40px 100px, 0 100px)',
    'a path'                                   => %(margin-right:20px;shape-outside:path('M0 0H40V45H80V100H0Z')),
    'a zoomed path'                            => %(zoom:1.5;shape-outside:path('M0 0H20V25H40V60H0Z')),
    'a path of curves and a margin'            => %(margin-right:20px;shape-outside:path('M0 0C100 0 100 100 0 100Z');shape-margin:5px),
    'a shape()'                                => 'margin-right:20px;shape-outside:shape(from 0 0, hline to 40%, vline by 45px, arc to 0 100% of 80px, close)',
    'a shape() in the content box'             => 'padding:20px;shape-outside:shape(from 0 0, line to 100% 0, line to 0 100%, close) content-box',
    'a zoomed float'                           => "zoom:1.5;shape-outside:#{triangle}",
    'a float above its place'                  => "margin-top:-10px;shape-outside:#{triangle}",
    'a gradient'                               => 'shape-outside:linear-gradient(90deg, #000 40%, transparent 40%)',
    'a gradient at a threshold'                => 'shape-outside:linear-gradient(90deg, #000, transparent);shape-image-threshold:.5',
    'a gradient at a threshold of 1'           => 'shape-outside:linear-gradient(90deg, #000, transparent);shape-image-threshold:1',
    'a diagonal gradient'                      => 'shape-outside:linear-gradient(45deg, #000 50%, transparent 50%)',
    'a radial gradient'                        => 'shape-outside:radial-gradient(circle at 0 0, #000 60px, transparent 60px)',
    'an image'                                 => "shape-outside:#{half}",
    'an image and a margin of part of a px'    => "margin-right:40px;shape-outside:#{half};shape-margin:10.5px",
    'an image and a margin'                    => "margin-right:40px;shape-outside:#{half};shape-margin:10px",
    'an image in the content box'              => "padding:20px;shape-outside:#{half}",
    'an image smaller than the box'            => "shape-outside:#{small}",
    'an image of no size'                      => "shape-outside:#{picture.call("viewBox='0 0 10 10'", "<path d='M0 0L10 10H0z'/>")}",
    'an image that is none'                    => 'shape-outside:url(data:image/png,none)'
  }.each do |name, style|
    it "leads the lines round #{name}" do
      expect_layout_golden beside.call(style)
    end
  end

  {'vertical-rl' => 'polygon(0 0, 100px 0, 0 100px)', 'vertical-lr' => upper, 'sideways-lr' => half}.each do |mode, shape|
    it "leads the lines round one in #{mode}" do
      expect_layout_golden beside.call("shape-outside:#{shape}", box: "writing-mode:#{mode};height:290px;font:10px/20px Arial")
    end
  end

  it 'leads the lines round one in a right-to-left block' do
    expect_layout_golden beside.call('float:right;shape-outside:polygon(100px 0, 0 100px, 100px 100px)', box: "direction:rtl;#{block}")
  end

  it 'leads them round shapes of both sides, and down to where a word fits' do
    left  = %(<div style="#{float};shape-outside:polygon(0 0, 100px 0, 0 100px)"></div>)
    right = %(<div style="#{float};float:right;shape-outside:polygon(0 0, 100px 0, 100px 100px)"></div>)
    expect_layout_golden %(<div style="width:210px;font:10px/20px Arial">#{left}#{right}#{words}</div>)
  end

  it 'measures a line as tall as what is in it, and lays it out again where it is beside more' do
    shape = %(<div style="#{float};shape-outside:#{triangle}"></div>)
    image = ->(height) { %(<img style="width:10px;height:#{height}px">) }
    expect_layout_golden %(<div style="#{block}">#{shape}mm #{image.call(50)} mm #{words}</div>)
    expect_layout_golden %(<div style="width:200px;font:10px/20px Arial">#{shape}mmmmm mmmmm mm #{image.call(90)} mmm</div>)
    # (…beside a float with no shape too: it lies below the line as tall as its text is)
    expect_layout_golden %(<div style="width:200px;font:10px/20px Arial"><div style="float:left;width:20px;height:25px"></div><div style="float:left;clear:left;width:60px;height:100px"></div>mmm #{image.call(60)} mmm</div>)
    # (…it is broken beside its first pixel, and then beside as much as that comes to, though its tall content goes to the next)
    corner = %(<div style="float:left;width:118px;height:66px;shape-outside:polygon(0 0,100% 100%,0 100%)"></div><div style="float:right;width:63px;height:52px;shape-outside:circle()"></div>)
    [100, 142, 156].each do |width|
      tall = '<span style="display:inline-block;width:25px;height:28px"></span><b style="line-height:47px">mm mm</b>'
      expect_layout_golden %(<div style="width:289px;font:10px/20px Arial">#{corner}<span style="display:inline-block;width:#{width}px;height:5px"></span> #{tall}</div>)
    end
    # (…tried a px further down where it has no room as tall as that, and there broken beside its first pixel again; a float amid it
    # placed as in what is left of it; and as tall as it last came to where it comes to and fro)
    wedge = ->(width, height) { %(<div style="float:left;width:#{width}px;height:#{height}px;shape-outside:polygon(0 0,100% 100%,0 100%)"></div>) }
    solid = ->(side, width, height) { %(<div style="float:#{side};width:#{width}px;height:#{height}px"></div>) }
    light = '<b style="line-height:15px;border:1px solid">mm mm</b>'
    expect_layout_golden %(<div style="width:232px;font:10px/20px Arial">#{solid.('right', 73, 48)}#{wedge.(117, 51)}wwwwwww wwwwwww <span style="display:inline-block;width:48px;height:58px"></span></div>)
    ahead, amid, heavy = solid.('left', 112, 52), solid.('left', 27, 20), light.sub('15', '26')
    expect_layout_golden %(<div style="width:294px;font:10px/20px Arial;white-space:pre-wrap">#{ahead}#{wedge.(79, 66)}\t#{light}<span style="display:inline-block;width:51px;height:20px"></span>m \tii #{amid}\t#{heavy}</div>)
    fro = "#{solid.('right', 106, 29)}#{solid.('left', 81, 43)}#{solid.('left', 33, 20).sub('float', 'clear:left;float')}#{wedge.(150, 66)}"
    expect_layout_golden %(<div style="width:270px;font:10px/20px Arial">#{fro}wwwwwww wwwwwww m m m mmmm mmmm mmmm mmmm mmmm mm mm mm <span style="display:inline-block;width:16px;height:43px;vertical-align:top"></span> m m m m <span style="font-size:8px;padding:0 3px">mm </span> <b style="line-height:50px;border:1px solid">mm mm</b></div>)
    # (…and a word that has begun before the line is as tall as that goes to the next with the rest of it)
    expect_layout_golden %(<div style="width:100px;font:10px/20px Arial"><div style="float:right;width:10px;height:56px"></div><div style="float:right;clear:right;width:60px;height:40px"></div> <b style="font-weight:400;line-height:36px">mmmmmm mm</b>mmmm</div>)
  end

  it 'places a box, a float and a cleared one by its margin box' do
    shape = %(<div style="#{float};shape-outside:circle(20px)"></div>)
    {
      'a formatting context' => '<div style="overflow:hidden">x</div>',
      'a table'              => '<table><tr><td>x</table>',
      'a float'              => '<div style="float:left;width:20px;height:20px"></div>',
      'a clear'              => '<div style="clear:both">x</div>'
    }.each_value {|html| expect_layout_golden %(<div style="#{block}">#{shape}#{html}</div>) }
    wide = %(<div style="#{float};width:200px;shape-outside:inset(0 180px 0 0)"></div>)
    expect_layout_golden %(<div style="#{block}">#{wide}mmmmm mmm<div style="float:left;width:50px;height:10px"></div></div>)
  end

  it 'has a positioned box at its place in the line beside it' do
    shape = %(<div style="#{float};shape-outside:inset(0 50px 0 0)"></div>)
    expect_layout_golden %(<div style="#{block}">#{shape}mm <i style="position:absolute">x</i>mm</div>)
    expect_layout_golden %(<div style="#{block}">#{shape}<i style="position:absolute">x</i><p>mm</p></div>)
  end

  it 'reaches the lines of a block after the one the float is in' do
    shape = %(<div style="#{float};shape-outside:#{triangle}"></div>)
    expect_layout_golden %(<div style="#{block}"><div style="padding:10px">#{shape}</div><p style="margin:0">#{words}</p></div>)
  end

  context 'of an image', :https, :every_host_local do
    svg      = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><path d='M0 0L100 100H0z'/></svg>"
    requests = []
    before { requests.clear }

    # (…asked of `other.test` too, which allows it at `/cors.svg` and not at `/nocors.svg`)
    app = lambda do |style, html = '', &answer|
      lambda do |env|
        path = env['PATH_INFO']
        next answer.call(env) if answer && path == '/own.svg'
        if path.end_with?('.svg')
          requests << [path, *env.values_at('HTTP_SEC_FETCH_MODE', 'HTTP_SEC_FETCH_DEST', 'HTTP_ORIGIN')]
          sleep 0.05 if path == '/slow.svg'
          next [404, {'content-type' => 'text/plain'}, ['none']] if path == '/none.svg'
          fields = {'content-type' => 'image/svg+xml'}
          fields['access-control-allow-origin'] = '*' if path == '/cors.svg'
          next [200, fields, [svg]]
        end
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset="utf-8"><style>.b { #{block} } .f { #{float} } .x { #{style} }</style>
          #{html}<div class="b"><div class="f x"></div>#{words}</div>
        HTML
      end
    end
    entries = "performance.getEntriesByType('resource').map((e) => e.name.split('/').pop() + ':' + e.initiatorType)"
    later   = ->(session) { session.evaluate_async_script('setTimeout(arguments[0], 300)') }
    let(:around_it) { [20, 40, 60, 80, 100].map {|x| be_within(1).of(x) } }

    it 'is loaded with CORS before the page is, and the lines are laid round it' do
      session = simulated_session(app.call('shape-outside:url(/slow.svg)', "<script>onload = () => { window.loaded = #{starts} }</script>"))
      session.visit '/'
      later.call(session)
      expect(session.evaluate_script('window.loaded')).to match(around_it)
      expect(requests).to eq([['/slow.svg', 'cors', 'image', nil]])
      expect(session.evaluate_script(entries)).to eq(['slow.svg:css'])
    end

    it 'is none where another origin does not allow it, and is laid round where it does' do
      session = simulated_session(app.call(''))
      session.visit '/'
      expect(session.evaluate_script(starts)).to eq([100] * 5)
      set = ->(name) { session.execute_script("document.querySelector('.x').style.shapeOutside = 'url(https://other.test/#{name}.svg)'") }
      set.call('nocors')
      later.call(session)
      expect(session.evaluate_script(starts)).to eq([100] * 5)
      set.call('cors')
      later.call(session)
      expect(session.evaluate_script(starts)).to match(around_it)
      expect(requests.map(&:first)).to eq(%w[/nocors.svg /cors.svg])
      expect(requests.map(&:last).uniq).to eq(['https://www.example.com'])
    end

    it 'is the margin box where there is none' do
      session = simulated_session(app.call('shape-outside:url(/none.svg)'))
      session.visit '/'
      later.call(session)
      expect(session.evaluate_script(starts)).to eq([100] * 5)
    end

    it 'is a request of its own beside the background of its URL, which is no CORS one' do
      session = simulated_session(app.call('background:url(/a.svg);shape-outside:url(/a.svg)'))
      session.visit '/'
      later.call(session)
      expect(requests.map {|r| r[1] }.sort).to eq(%w[cors no-cors])
      expect(session.evaluate_script(entries)).to eq(%w[a.svg:css a.svg:css])
      expect(session.evaluate_script(starts)).to match(around_it)
    end

    it 'is fetched for an element that does not float, and not for one with no box' do
      {'float:none' => 1, 'position:absolute' => 1, 'visibility:hidden' => 1, 'display:none' => 0}.each do |style, count|
        requests.clear
        session = simulated_session(app.call("#{style};shape-outside:url(/a.svg)"))
        session.visit '/'
        later.call(session)
        expect(requests.size).to eq(count), style
      end
    end

    it 'takes the preload made for it' do
      session = simulated_session(app.call('shape-outside:url(/a.svg)', '<link rel="preload" as="image" href="/a.svg" crossorigin>'))
      session.visit '/'
      later.call(session)
      expect(session.evaluate_script(entries)).to eq(%w[a.svg:link])
      expect(session.evaluate_script(starts)).to match(around_it)
    end

    it 'follows its style and its size' do
      session = simulated_session(app.call('shape-outside:url(/a.svg)'))
      session.visit '/'
      later.call(session)
      after = ->(style) { session.evaluate_script("(Object.assign(document.querySelector('.x').style, #{style}), #{starts})") }
      expect(after.call("{shapeOutside: 'circle(20px at 0 0)'}")).to eq([20, 0, 0, 0, 0])
      expect(after.call("{shapeOutside: 'none'}")).to eq([100] * 5)
      # (…the colour of its gradient too: Chrome, where Firefox leaves the lines as they were)
      expect(after.call("{color: 'transparent', shapeOutside: 'linear-gradient(currentcolor, currentcolor)'}")).to eq([0] * 5)
      expect(after.call("{color: 'red'}")).to eq([100] * 5)
      expect(after.call("{shapeOutside: 'url(/a.svg)'}")).to match(around_it)
      expect(after.call('{shapeImageThreshold: 1}')).to eq([0] * 5)
      expect(after.call("{shapeImageThreshold: '', width: '50px'}")).to match([10, 20, 30, 40, 50].map {|x| be_within(1).of(x) })
    end
  end

  # (…a line that comes to be taller than it was taken to be laid out again with what comes after it, not the block from its start.
  # The process's CPU time, the best of three of each size taken by turns: 8 times as many take 6 to 11 times as long, and 50 to 60
  # times from the start.)
  it 'lays out lines beside shapes in time linear in their number' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><div id="d" style="font: 14px/20px Arial"></div>']] })
    session.visit '/'
    message = '<i style="float: left; width: 40px; height: 40px; margin: 4px; shape-outside: circle()"></i>Lorem ipsum dolor <img style="width: 24px; height: 24px"> ' \
              'sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua '
    time = ->(n) {
      session.execute_script("d.innerHTML = `#{message}`.repeat(#{n}); d.offsetHeight")
      began = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
      session.evaluate_script("(d.style.width = d.style.width == '600px' ? '601px' : '600px', d.offsetHeight)")
      Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - began
    }
    small, large = Array.new(3) { [time.(50), time.(400)] }.transpose.map(&:min)
    expect(large / small).to be < 24
  end
end
