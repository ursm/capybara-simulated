require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# Where an `offset-path` puts a box (motion.rs, css-motion-1). Each figure is what Chrome 159 and Firefox 162 both answer; where
# they part, the one named by the case, whose answer is the spec's.
RSpec.describe 'offset-path' do
  style = <<~CSS
    body { margin: 0; font: 16px 'Liberation Sans' }
    #around { position: relative; width: 120px; height: 90px; border: 3px solid; border-width: 3px 4px 5px 6px; padding: 7px 8px 9px 11px; border-radius: 12px }
    #before { height: 14px }
    div#box { width: 40px; height: 30px; background: rgb(255, 0, 0) }
  CSS
  shapes = <<~HTML
    <svg width="0" height="0" style="position: absolute">
      <path id="path" d="M10 20H60V100"/><path id="moved" d="M10 20H60" transform="translate(50 50)"/><rect id="rect" x="5" y="6" width="50%" height="30"/>
      <polyline id="lines" points="5,5 40,5 40,60"/><g id="group"><path d="M0 0H10"/></g><path id="undisplayed" style="display: none" d="M10 20H60"/>
    </svg>
  HTML

  define_method(:page) do |markup|
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [%(<!DOCTYPE html><meta charset="utf-8"><style>#{style}</style>#{shapes}#{markup})]] })
    session.visit '/'
    session
  end

  def framed(style)
    page(%(<div id="around"><div id="before"></div><div id="box" style='#{style}'></div></div>))
  end

  def rect(session, id = 'box')
    session.evaluate_script("(({x, y, width, height}) => [x, y, width, height])(document.getElementById('#{id}').getBoundingClientRect())")
  end

  def near(figures)
    figures.map {|figure| a_value_within(0.1).of(figure) }
  end

  # {what: [style, rect]}, of a 40x30 box at 17, 24
  {
    # `path()`, from the corner of the box itself
    'moves its centre along a path'                  => ['offset-path: path("M10 20H110"); offset-distance: 50px', [57, 29, 40, 30]],
    'turns as the path does'                         => ['offset-path: path("M0 0L60 80"); offset-distance: 50px', [23, 39, 48, 50]],
    'faces back along it'                            => ['offset-path: path("M10 10H60V90"); offset-distance: 70px; offset-rotate: reverse -45deg', [52.25, 29.25, 49.5, 49.5]],
    'is turned by an angle of its own'               => ['offset-path: path("M10 10H60V90"); offset-distance: 70px; offset-rotate: 0deg', [57, 39, 40, 30]],
    'ends where an open path does'                   => ['offset-path: path("M10 20H110"); offset-distance: 200%', [107, 29, 40, 30]],
    'starts where an open path does'                 => ['offset-path: path("M10 20H110"); offset-distance: -20px', [7, 29, 40, 30]],
    'goes round a closed one'                        => ['offset-path: path("M10 20H110V70Z"); offset-distance: 120%', [59.36, 29, 40, 30]],
    'goes on from subpath to subpath'                => ['offset-path: path("M10 20H30M10 60H40"); offset-distance: 30px', [17, 69, 40, 30]],
    'is at a path of a point'                        => ['offset-path: path("M10 20"); offset-distance: 10px', [7, 29, 40, 30]],
    'is where it was of a path of none'              => ['offset-path: path(""); offset-distance: 10px', [17, 24, 40, 30]],
    'has a `path()` from its own corner whatever box is beside it' => ['offset-path: path("M10 20H110") content-box; offset-distance: 50px', [57, 29, 40, 30]],
    # (…Firefox, SVG 2 §9.4; Chrome is not yet turned)
    'turns where two segments meet'                  => ['offset-path: path("M10 10H60V90"); offset-distance: 50px', [62, 14, 30, 40]],
    # …and `shape()`, a loop though nothing closes it, which the text ends where it is written to
    'goes back round a shape from its start'         => ['offset-path: shape(from 10px 20px, hline by 60px, vline by 40px); offset-distance: -20px', [55, 20, 30, 40]],
    'goes on round it past its end'                  => ['offset-path: shape(from 10px 20px, hline by 60px, vline by 40px); offset-distance: 130px', [20, 5, 40, 30]],
    'is at its start at the whole of it'             => ['offset-path: shape(from 0 0, line to 50px 20px, hline by 30px); offset-distance: 100%', [-24.14, -21.35, 48.28, 42.71]],
    # its anchor and its other transforms
    'is held by its `offset-anchor`'                 => ['offset-path: path("M10 20H110"); offset-distance: 50px; offset-anchor: right 5px bottom 25%', [42, 21.5, 40, 30]],
    'is held by its `transform-origin`'              => ['offset-path: path("M10 20V110"); offset-distance: 50px; transform-origin: 0 0', [-3, 94, 30, 40]],
    'turns about that whatever holds it'             => ['offset-path: path("M10 20V110"); offset-distance: 50px; transform-origin: 0 0; offset-anchor: center', [12, 74, 30, 40]],
    'is moved before its `transform`'                => ['offset-path: path("M10 20V110"); offset-distance: 50px; transform: translate(10px, 0) scale(.5)', [19.5, 94, 15, 20]],
    'is moved after its `translate`, `rotate` and `scale`' => ['offset-path: path("M10 20V110"); offset-distance: 50px; translate: 3px 7px; rotate: 20deg; scale: .5', [15.43, 58.17, 20.94, 23.92]],
    # (…Chrome; Firefox has the path from the content box's corner)
    'is held by its content box, the path from its corner' => ['padding: 5px 6px 7px 8px; border: 2px solid; transform-box: content-box; offset-path: path("M10 20H110"); offset-distance: 50px', [47, 22, 58, 46]],
    # (…Chrome; Firefox zooms neither path)
    'zooms the path as itself'                       => ['zoom: 2; offset-path: path("M10 20H110"); offset-distance: 20px', [37, 34, 80, 60]],
    # what is around it
    'goes round the content box around it'           => ['offset-path: content-box; offset-distance: 30px', [39, -5, 40, 30]],
    'goes round the padding box'                     => ['offset-path: padding-box; offset-distance: 60px', [58, -12, 40, 30]],
    'goes round the border box, from its rounded corner' => ['offset-path: border-box; offset-distance: 60px', [52, -15, 40, 30]],
    'goes round a rounded rectangle'                 => ['offset-path: inset(10px 20px round 15px); offset-distance: 75%', [-0.92, 71.46, 45.5, 49.48]],
    'goes round a circle, from its right'            => ['offset-path: circle(40px at 20px 30px); offset-distance: 30%', [-16, 47.6, 47.32, 40.9]],
    'goes round one about its `offset-position`'     => ['offset-path: circle(40px); offset-distance: 30%; offset-position: 10px 20px', [-26, 37.6, 47.32, 40.9]],
    'goes round one about its own corner'            => ['offset-path: circle(40px); offset-distance: 30%; offset-position: auto', [-19, 41.6, 47.32, 40.9]],
    'goes round an ellipse'                          => ['offset-path: ellipse(30% 40px at 40% 40%); offset-distance: 30%', [23.2, 64.08, 46.52, 39.52]],
    'goes round a polygon'                           => ['offset-path: polygon(0 0, 100% 0, 50% 100%); offset-distance: 60%', [68.7, 61.96, 47, 49.9]],
    'goes along a `shape()`'                         => ['offset-path: shape(from 10px 10px, line to 60px 10px, line to 60px 90px); offset-distance: 30px', [20, -5, 40, 30]],
    # rays
    'goes to the closest side'                       => ['offset-path: ray(45deg); offset-distance: 50%', [69.9, 12.1, 49.5, 49.5]],
    'goes to the closest corner'                     => ['offset-path: ray(45deg closest-corner); offset-distance: 50%', [82.92, -0.91, 49.5, 49.5]],
    'goes to the farthest side'                      => ['offset-path: ray(45deg farthest-side); offset-distance: 50%', [76.09, 5.91, 49.5, 49.5]],
    'goes to the side it meets'                      => ['offset-path: ray(45deg sides); offset-distance: 50%', [78.25, 3.75, 49.5, 49.5]],
    'goes past it'                                   => ['offset-path: ray(45deg sides); offset-distance: 200%', [163.75, -81.75, 49.5, 49.5]],
    'goes nowhere from outside'                      => ['offset-path: ray(45deg sides at -20px 30px); offset-distance: 100%', [-44.75, 5.25, 49.5, 49.5]],
    'goes along the side it starts on'               => ['offset-path: ray(90deg sides at 0 0); offset-distance: 100%', [129, -15, 40, 30]],
    'stays inside with `contain`'                    => ['offset-path: ray(45deg contain); offset-distance: 100%', [75.91, 6.09, 49.5, 49.5]],
    # (…css-motion-1 §2.2.1, an interval; Chrome has it at 60px, Firefox at 40)
    'goes no further with it than there'             => ['offset-path: ray(45deg contain); offset-distance: 60px', [75.91, 6.09, 49.5, 49.5]],
    'starts from its `offset-position`'              => ['offset-path: ray(0deg) content-box; offset-distance: 10px; offset-position: right 10px bottom 20%', [112, 52, 30, 40]],
    # shapes of the page; Firefox's figures, the text's (Chrome has them from the box's own corner)
    'goes along a shape of an `<svg>`'               => ['offset-path: url(#path); offset-distance: 20px', [10, 5, 40, 30]],
    'goes along one in the box named beside it'      => ['offset-path: url(#path) content-box; offset-distance: 20px', [27, 15, 40, 30]],
    'goes along one without its transform'           => ['offset-path: url(#moved); offset-distance: 50px', [40, 5, 40, 30]],
    'goes along lines'                               => ['offset-path: url(#lines); offset-distance: 50px', [25, 0, 30, 40]],
    'goes along one no larger for its own `zoom`'    => ['offset-path: url(#path); offset-distance: 70px; zoom: 2', [30, 60, 60, 80]],
    'goes round one whose percentages are of its own viewport' => ['offset-path: url(#rect); offset-distance: 20px', [-10, 6, 30, 40]],
    # …and what is none: a path of the point at its own corner
    'goes to its own corner for an element that is no shape' => ['offset-path: url(#group); offset-distance: 50px', [-3, 9, 40, 30]],
    'goes to it for a shape that has no box'         => ['offset-path: url(#undisplayed); offset-distance: 50px', [-3, 9, 40, 30]],
    'goes to it for nothing'                         => ['offset-path: url(#none); offset-distance: 50px', [-3, 9, 40, 30]],
    # out of the flow
    'goes round the padding of what positions it'    => ['position: absolute; left: 30px; top: 25px; offset-path: padding-box; offset-distance: 20px', [18, -12, 40, 30]],
    'starts where it is positioned'                  => ['position: absolute; left: 30px; top: 25px; offset-path: path("M10 20H110"); offset-distance: 20px', [46, 33, 40, 30]],
    # …and what has none
    'moves nothing without a path'                   => ['offset-distance: 50px; offset-rotate: 30deg; offset-position: 20px 30px', [17, 24, 40, 30]]
  }.each do |what, (style, expected)|
    it(what) { expect(rect(framed(style))).to match(near(expected)) }
  end

  it 'moves no inline box, and an inline-block as any' do
    session = page('<div id="around"><span id="a" style=\'offset-path: path("M10 20H110")\'>text</span><b id="b" style=\'display: inline-block; width: 20px; height: 10px; offset-path: path("M0 0")\'></b></div>')
    expect(rect(session, 'a')[0]).to eq(17)
    expect(session.evaluate_script("(b => b.getBoundingClientRect().x - b.offsetLeft)(document.getElementById('b'))")).to be_within(0.5).of(-4)
  end

  # (…a grid area is no element: Firefox; Chrome has the box turned where the sides meet)
  it 'goes round the grid container it is an item of' do
    session = page('<div id="around" style="display: grid; grid-template-columns: 50px 60px; border-radius: 0"><i></i><div id="box" style="offset-path: content-box; offset-distance: 50px"></div></div>')
    expect(rect(session)).to eq([47, -5, 40, 30])
  end

  it 'goes round the viewport where nothing positions it' do
    session = framed('position: fixed; left: 30px; top: 25px; offset-path: ray(90deg sides at 0 0); offset-distance: 100%')
    expect(rect(session)[0]).to eq(session.evaluate_script('innerWidth') - 20)
  end

  it 'contains the fixed boxes in it and stacks above what follows' do
    session = page(<<~HTML)
      <div id="around"><div id="box" style='offset-path: path("M10 20H110"); offset-distance: 20px'><i id="fixed" style="position: fixed; left: 3px; top: 4px; width: 5px; height: 5px"></i></div>
      <div id="after" style="height: 50px; background: blue"></div></div>
    HTML
    (x, y) = rect(session)
    expect(rect(session, 'fixed')).to eq([x + 3, y + 4, 5, 5])
    expect(session.evaluate_script("[document.elementFromPoint(#{x} + 30, #{y} + 28).id, document.getElementById('fixed').offsetParent.id]")).to eq(%w[box box])
  end

  it 'is scrolled to and hit where it is' do
    session = page('<div id="around" style="padding: 0; border: 0; overflow: auto"><div id="box" style=\'offset-path: path("M20 15H300V200"); offset-distance: 100%\'></div></div>')
    expect(session.evaluate_script('(e => [e.scrollWidth, e.scrollHeight])(document.getElementById("around"))')).to eq([315, 220])
    expect(session.evaluate_script("(document.getElementById('box').scrollIntoView(), (({x, y, width, height}) => document.elementFromPoint(x + width / 2, y + height / 2).id)(document.getElementById('box').getBoundingClientRect()))")).to eq('box')
  end

  it 'is painted there' do
    session = framed('offset-path: path("M10 20V110"); offset-distance: 50px')
    image   = Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'shot.png'))) }
    red     = ->(x, y) { image[x, y].first(3) == [255, 0, 0] }
    # (…the box at 12, 74, 30 by 40)
    expect([[13, 75], [40, 112], [27, 90]]).to all(satisfy {|point| red.(*point) })
    expect([[20, 30], [45, 90], [10, 90], [27, 116]]).to all(satisfy {|point| !red.(*point) })
  end

  it 'follows its styles, its animations and the shape it names' do
    session = framed('offset-path: path("M10 20H110")')
    rects   = session.evaluate_script(<<~JS)
      (() => {
        const box = document.getElementById('box'), at = () => Math.round(box.getBoundingClientRect().x * 100) / 100, rects = [at()];
        box.style.offsetDistance = '50px';
        rects.push(at());
        const animation = box.animate({offsetDistance: ['0%', '100%']}, 100);
        animation.pause();
        animation.currentTime = 25;
        rects.push(at());
        animation.cancel();
        box.style.offsetPath = 'url(#moved)';
        rects.push(at());
        document.getElementById('moved').setAttribute('d', 'M30 20H40');
        rects.push(at());
        document.getElementById('moved').id = 'gone';
        rects.push(at());
        return rects;
      })()
    JS
    expect(rects).to eq([7, 57, 32, 40, 20, -3])
  end

  it 'computes `url()`s and interpolates paths' do
    session = framed('offset-path: url(#path)')
    expect(session.evaluate_script("getComputedStyle(document.getElementById('box')).offsetPath")).to eq('url("#path")')
    expect(session.evaluate_script(<<~JS)).to eq(['path("M 5 10 H 150")', 'none'])
      (() => {
        const box = document.getElementById('box'), animation = box.animate({offsetPath: ['path("M0 0H100")', 'path("M10 20H200")']}, 100);
        animation.pause();
        animation.currentTime = 50;
        return [getComputedStyle(box).offsetPath, getComputedStyle(box).transform];
      })()
    JS
  end

  # {what: [element, rect]} in an `<svg>` of 300x200 whose user units are 2px
  {
    'moves an SVG element in its user space'   => [%(<rect id="box" width="20" height="10" style='offset-path: path("M10 20H110"); offset-distance: 20px'/>), [60, 40, 40, 20]],
    'moves it by the centre of its own box'    => [%(<rect id="box" x="5" y="6" width="20" height="10" style='offset-path: path("M10 20H110"); offset-distance: 20px; transform-box: fill-box; transform-origin: center'/>), [40, 30, 40, 20]],
    'is moved before its `transform` attribute' => [%(<rect id="box" x="5" y="6" width="20" height="10" transform="translate(3 4)" style='offset-path: path("M10 20H110"); offset-distance: 20px'/>), [76, 60, 40, 20]],
    'holds it by a point of its viewport'      => [%(<rect id="box" x="5" y="6" width="20" height="10" style='offset-path: path("M10 20V110"); offset-distance: 20px; offset-anchor: center'/>), [88, -60, 20, 40]],
    'moves a group'                            => [%(<g style='offset-path: path("M10 20H110"); offset-distance: 20px'><rect id="box" x="5" y="6" width="20" height="10"/></g>), [70, 52, 40, 20]],
    'moves a `<use>`'                          => [%(<use id="box" href="#lines" x="3" y="4" style='offset-path: path("M10 20H110"); offset-distance: 20px'/>), [76, 58, 70, 110]],
    # (…the text's, which neither browser has: Chrome's box is of no size, Firefox's off by the element's own place and the `<svg>`'s edges)
    'has the viewport as its every box'        => [%(<rect id="box" width="20" height="10" style="offset-path: content-box; offset-distance: 60px; offset-rotate: 0deg"/>), [120, 0, 40, 20]]
  }.each do |what, (element, expected)|
    it what do
      session = page(%(<svg width="300" height="200" viewBox="0 0 150 100" style="position: absolute; left: 0; top: 0">#{element}</svg>))
      expect(rect(session)).to match(near(expected))
    end
  end

  # (…Chrome's: Firefox moves nothing that a path it moves is named by)
  it 'goes along a shape it moves itself' do
    {
      'its own'   => '<path id="box" d="M5 5H50" style="offset-path: url(#box)"/>',
      'one in it' => '<g id="box" style="offset-path: url(#in)"><path id="in" d="M5 5H50"/></g>',
      'a cycle'   => '<path id="box" d="M5 5H50" style="offset-path: url(#other)"/><path id="other" d="M5 5H50" style="offset-path: url(#box)"/>'
    }.each do |what, markup|
      session = page(%(<svg width="200" height="100" style="position: absolute; left: 0; top: 0">#{markup}</svg>))
      expect(rect(session)).to match(near([10, 10, 45, 0])), what
    end
  end

  # (…each group's box of what is in it, and so on down: twice as long a level where each is measured anew)
  it 'moves groups in groups in no time' do
    {
      'offset-path: ray(90deg contain); offset-distance: 0'                        => [26 * 100, 26 * 50, 9, 9],
      'transform: rotate(90deg); transform-box: fill-box; transform-origin: center' => [0, 0, 9, 9]
    }.each do |style, expected|
      session = page(%(<svg width="200" height="100" style="position: absolute; left: 0; top: 0">#{%(<g style="#{style}">) * 26}<rect id="box" width="9" height="9"/>#{'</g>' * 26}</svg>))
      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      expect(rect(session)).to match(near(expected))
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 5
    end
  end
end
