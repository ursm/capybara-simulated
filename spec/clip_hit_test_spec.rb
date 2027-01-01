require 'capybara/simulated'
require_relative 'support/session_teardown'

# What `clip` and `clip-path` (CSS Masking 1) clip away is no target of a pointer: not `elementFromPoint`'s, and not the
# driver's. Every figure is Chrome 159's and Firefox 162's alike, their drivers' through Capybara + Selenium.
RSpec.describe 'clip and clip-path in hit-testing' do
  def page_session(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0 }</style>#{body}"
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  # Where the pointer hits `#m` or what it holds: a `#` for each 10px square of 110x70 near whose middle it does.
  def hit_map(session)
    session.evaluate_script(<<~JS)
      [5.3, 15.3, 25.3, 35.3, 45.3, 55.3, 65.3].map(y => [5.7, 15.7, 25.7, 35.7, 45.7, 55.7, 65.7, 75.7, 85.7, 95.7, 105.7].map(x => {
        const hit = document.elementFromPoint(x, y);
        return hit && m.contains(hit) ? '#' : '.';
      }).join('')).join(' ')
    JS
  end

  def map_of(body) = hit_map(page_session(body))

  # CSS Masking 1 §6.1: what a `<clipPath>` leaves is "the union" of what is in it — a text's cells, one placed apart from
  # another too.
  it 'takes no point between the characters of a clip-path text' do
    text = %(<svg width="110" height="70" font-family="Ahem" font-size="20" style="display:block"><clipPath id="c"><text x="0 50" y="26">MM</text></clipPath><rect id="m" width="110" height="70" clip-path="url(#c)"/></svg>)
    expect(map_of(text)).to eq('........... ##...##.... ##...##.... ........... ........... ........... ...........')
  end

  # A border box of 100x60.
  let(:box) { 'width:80px;height:40px;margin:5px;border:4px solid;padding:6px;' }
  let(:at)  { 'position:absolute;left:0;top:0;' }

  let(:whole) { '##########. ##########. ##########. ##########. ##########. ##########. ...........' }
  let(:none)  { (['...........'] * 7).join(' ') }
  let(:left)  { '#####...... #####...... #####...... #####...... #####...... #####...... ...........' }

  # (…a `path()`'s px are the element's own, zoomed with it; and a `<clipPath>`'s own clip path is in the units of what the
  # outer one clips: its boundingbox, not the clipPath's)
  it "zooms a path, and takes a nested clipPath's units from the box" do
    expect(map_of(%(<div id="m" style="zoom:2;width:50px;height:30px;clip-path:path('M0 0H25V30H0z')"></div>))).to eq(left)

    nested = %(<svg width="0" height="0" style="position:absolute"><clipPath id="o" clipPathUnits="objectBoundingBox" clip-path="url(#n)"><rect width="1" height="1"/></clipPath><clipPath id="n" clipPathUnits="objectBoundingBox"><rect width=".5" height="1"/></clipPath></svg>)
    expect(map_of(%(#{nested}<div id="m" style="width:100px;height:60px;clip-path:url(#o)"></div>))).to eq(left)
  end

  # (…a `<clipPath>`'s percentages are of the viewport of the `<svg>` it is in, whatever it clips and in whichever units:
  # `objectBoundingBox`'s 50% of a 40px one is 20 boxes wide; and a child that is no shape or text leaves nothing)
  it "sizes a clipPath by its own svg's viewport" do
    clipped = ->(svg, clip, units: '') {
      map_of(%(<svg #{svg} style="position:absolute;left:150px"><clipPath id="c" #{units}>#{clip}</clipPath></svg><div id="m" style="width:100px;height:60px;clip-path:url(#c)">a</div>))
    }
    corner = '##......... ##......... ........... ........... ........... ........... ...........'
    expect(clipped['width="40" height="40"', '<rect width="50%" height="50%"/>']).to eq(corner)
    expect(clipped['width="80" height="40" viewBox="0 0 20 20"', '<rect width="100%" height="100%"/>']).to eq(corner)
    expect(clipped['width="40" height="40"', '<rect width="50%" height="50%"/>', units: 'clipPathUnits="objectBoundingBox"']).to eq(whole)
    expect(clipped['width="0" height="0"', '<rect width="50%" height="50%"/>']).to eq(none)
    expect(clipped['width="40" height="40"', '<image width="30" height="30"/>']).to eq(none)
    expect(clipped['width="40" height="40"', '<foreignObject width="30" height="30"/>']).to eq(none)
  end

  CLIP_PATH_MAPS = {
    'inset(10px)' =>
      '........... .########.. .########.. .########.. .########.. ........... ...........',
    'inset(10px 20px 5px 30px)' =>
      '........... ...#####... ...#####... ...#####... ...#####... ...#####... ...........',
    'inset(10% 20%)' =>
      '........... ..######... ..######... ..######... ..######... ..######... ...........',
    'inset(50%)' =>
      '........... ........... ........... ........... ........... ........... ...........',
    'inset(60% 0 60% 0)' =>
      '........... ........... ........... ........... ........... ........... ...........',
    'inset(0 round 30px)' =>
      '...#####... .#########. .#########. ##########. .#########. .#########. ...........',
    'inset(5px round 10px 20px 30px 40px)' =>
      '........... .########.. .#########. .#########. ..########. ...######.. ...........',
    'inset(0 round 50%)' =>
      '.....#..... ..#######.. .#########. ##########. .#########. ..#######.. ...........',
    'rect(5px 60px 40px 10px)' =>
      '........... .#####..... .#####..... .#####..... ........... ........... ...........',
    'rect(auto 60px auto 10px)' =>
      '.#####..... .#####..... .#####..... .#####..... .#####..... .#####..... ...........',
    'xywh(10px 5px 50px 30px round 10px)' =>
      '........... ..####..... .#####..... ..####..... ........... ........... ...........',
    'circle()' =>
      '.....#..... ...#####... ...#####... ..######... ...#####... ...#####... ...........',
    'circle(20px)' =>
      '........... .....#..... ....###.... ...####.... ....###.... ........... ...........',
    'circle(closest-side at 20px 20px)' =>
      '..#........ .###....... ####....... .###....... ........... ........... ...........',
    'circle(farthest-side at 20px 20px)' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'circle(farthest-corner at 20px 20px)' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'circle(0)' =>
      '........... ........... ........... ........... ........... ........... ...........',
    'ellipse()' =>
      '.....#..... ..#######.. .#########. ##########. .#########. ..#######.. ...........',
    'ellipse(30px 10px)' =>
      '........... ........... .....#..... ..######... ........... ........... ...........',
    'ellipse(20% 40%)' =>
      '........... ....###.... ....###.... ...####.... ....###.... ....##..... ...........',
    'ellipse(farthest-side closest-side at 30px 20px)' =>
      '..###...... ##########. ##########. #########.. ........... ........... ...........',
    'polygon(0 0,100px 0,0 60px)' =>
      '##########. #########.. #######.... #####...... ####....... ##......... ...........',
    'polygon(evenodd,0 0,100% 0,100% 100%,0 100%,0 0,20% 20%,80% 20%,80% 80%,20% 80%,20% 20%)' =>
      '##########. ##########. ##......##. ##......##. ##......##. ##########. ...........',
    'polygon(0 0,0 0,0 0,0 0)' =>
      '........... ........... ........... ........... ........... ........... ...........',
    'polygon(50% 0,100% 100%,0 40%,100% 40%,0 100%)' =>
      '........... .....#..... ....###.... ..#######.. ..#######.. .##.....##. ...........',
    'polygon(evenodd,50% 0,100% 100%,0 40%,100% 40%,0 100%)' =>
      '........... .....#..... ....###.... ..#.....#.. ..###.###.. .##.....##. ...........',
    'path("M10 10h40v30h-40z")' =>
      '........... .####...... .####...... .####...... ........... ........... ...........',
    'path(evenodd,"M0 0h100v60h-100zM20 20h40v20h-40z")' =>
      '##########. ##########. ##....####. ##....####. ##########. ##########. ...........',
    'path("M0 30 Q50 -30 100 30 T100 60 L0 60Z")' =>
      '.....#..... ...#####... .#########. ##########. ##########. ##########. ...........',
    'path("M10 30 A20 20 0 1 1 50 30Z")' =>
      '........... ...#....... ..###...... ........... ........... ........... ...........',
    'path("")' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'shape(from 10px 10px, line to 80% 10px, line to 80% 50px, hline by -30px, vline to 20px, close)' =>
      '........... ..######... .....###... .....###... .....###... ........... ...........',
    'shape(from 0 30px, curve to 100% 30px with 50% -30px, line by 0 20px, line to 0 100%, close)' =>
      '.....#..... ...#####... .#########. ##########. ##########. ##########. ...........',
    'shape(from 10px 30px, arc to 50px 30px of 20px cw large, close)' =>
      '........... ...#....... ..###...... ........... ........... ........... ...........',
    'shape(from 0 0, curve by 60px 30px with 20px 0 from start / -20px 0 from end, line to 0 100%, close)' =>
      '#.......... ###........ ####....... ######..... ####....... ##......... ...........',
    'border-box' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'padding-box' =>
      '........... .#########. .#########. .#########. .#########. .#########. ...........',
    'content-box' =>
      '........... .########.. .########.. .########.. .########.. ........... ...........',
    'margin-box' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'fill-box' =>
      '........... .########.. .########.. .########.. .########.. ........... ...........',
    'stroke-box' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'view-box' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'inset(5px) content-box' =>
      '........... ........... ..#######.. ..#######.. ..#######.. ........... ...........',
    'inset(5px) padding-box' =>
      '........... .#########. .#########. .#########. .#########. .#########. ...........',
    'inset(0) margin-box' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'circle(10px at 0 0) content-box' =>
      '.#......... ##......... ........... ........... ........... ........... ...........',
    'url(#c1)' =>
      '........... .####...... .####...... ........... ........... ........... ...........',
    'url(#c2)' =>
      '........... ........... ...#####... ..######... ...#####... ........... ...........',
    'url(#c3)' =>
      '##########. ##########. ##....####. ##....####. ##########. ##########. ...........',
    'url(#c4)' =>
      '........... ........... ........... ........... ........... ........... ...........',
    'url(#c5)' =>
      '........... .##........ .##........ ........... ........... ........... ...........',
    'url(#c6)' =>
      '........... ...##...... ...##...... ........... ........... ........... ...........',
    'url(#c7)' =>
      '........... ..###...... ..###...#.. ..###..##.. ........... ........... ...........',
    'url(#c8)' =>
      '........... .####...... .####...... ........... ........... ........... ...........',
    'url(#g1)' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'url(#nope)' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'none' =>
      '##########. ##########. ##########. ##########. ##########. ##########. ...........',
    'circle(20px at right 10px bottom 10px)' =>
      '........... ........... ........... .........#. ........##. .......###. ...........',
    'shape(from 0 0, curve by 30px 30px with 10px 30px, smooth to 90px 30px with 10px 0, line to 0 100%, close)' =>
      '........... #.......... #..###..... #########.. ######..... ###........ ...........'
  }.freeze

  it 'leaves what each clip-path does of a box' do
    session = page_session(<<~HTML)
      <svg width="0" height="0" style="position:absolute">
        <clipPath id="c1"><rect x="10" y="10" width="40" height="20" /></clipPath>
        <clipPath id="c2" clipPathUnits="objectBoundingBox"><circle cx=".5" cy=".5" r=".3" /></clipPath>
        <clipPath id="c3"><path clip-rule="evenodd" d="M0 0H100V60H0ZM20 20H60V40H20Z" /></clipPath>
        <clipPath id="c4"></clipPath>
        <clipPath id="c5" clip-path="url(#c1)"><rect width="30" height="60" /></clipPath>
        <rect id="r1" width="20" height="20" />
        <clipPath id="c6"><use href="#r1" x="30" y="5" /></clipPath>
        <clipPath id="c7" transform="translate(20 10)"><rect width="30" height="30" /><circle cx="60" cy="20" r="10" /></clipPath>
        <clipPath id="c8"><rect width="50" height="50" clip-path="url(#c1)" /></clipPath>
        <linearGradient id="g1" />
      </svg>
      <div id="m" style="#{at}#{box}">x</div>
    HTML
    maps = CLIP_PATH_MAPS.keys.to_h {|clip|
      session.execute_script('m.style.clipPath = ""; m.style.clipPath = arguments[0]', clip)
      [clip, hit_map(session)]
    }
    expect(maps).to eq(CLIP_PATH_MAPS)
  end

  it 'has clip apply to an absolutely positioned box alone' do
    maps = ->(position) { map_of(%(<div id="m" style="#{at}#{box}position:#{position};left:0;top:0;margin:0;clip:rect(10px,50px,30px,20px)">x</div>)) }
    expect(%w[absolute fixed].map(&maps)).to all(eq('........... ..###...... ..###...... ........... ........... ........... ...........'))
    expect(%w[static relative sticky].map(&maps)).to all(eq(whole))
    sides = ->(rect) { map_of(%(<div id="m" style="#{at}#{box}margin:0;clip:#{rect}">x</div>)) }
    expect(sides.('rect(0,0,0,0)')).to eq(none)
    expect(sides.('rect(auto,50px,auto,auto)')).to eq(left)
    expect(sides.('rect(-10px,200px,30px,-10px)')).to eq('##########. ##########. ##########. ........... ........... ........... ...........')
  end

  it 'clips the subtree, whatever box it is placed against' do
    ['position:static;margin:0', 'position:absolute;margin:0;top:0;left:0', 'position:fixed;margin:0;top:0;left:0'].each do |position|
      ['clip-path:inset(0 50% 0 0)', 'position:absolute;clip:rect(0,50px,60px,0)'].each do |clip|
        expect(map_of(%(<div style="width:100px;height:60px;#{clip}"><div id="m" style="#{box}#{position}">x</div></div>))).to eq(left)
      end
    end
    expect(map_of(%(<div style="display:contents;clip-path:inset(50%)"><div id="m" style="#{box}margin:0">x</div></div>))).to eq(whole)
  end

  it 'clips nothing of a top layer element by its ancestors' do
    session = page_session(%(<div style="clip-path:inset(50%)"><div popover id="m" style="#{box}margin:0;inset:0">x</div></div>))
    session.execute_script('m.showPopover()')
    expect(hit_map(session)).to eq(whole)
  end

  it 'clips in the space of the box, under its transforms' do
    expect(map_of(%(<div id="m" style="#{at}#{box}transform:rotate(30deg);clip-path:inset(0 50% 0 0)">x</div>)))
      .to eq('.#####..... .######.... ######..... #####...... .####...... ...#....... ...........')
    expect(map_of(%(<div style="transform:scale(1.5);transform-origin:0 0;clip-path:circle(20px at 30px 30px)"><div id="m" style="#{box}">x</div></div>)))
      .to eq('........... ........... ...###..... ..#####.... .######.... .######.... ..#####....')
  end

  it 'clips an SVG element by its own geometry' do
    svg = ->(content) { map_of(%(<svg width="120" height="70" style="display:block"><clipPath id="c1"><rect x="10" y="10" width="40" height="20" /></clipPath><clipPath id="c2" clipPathUnits="objectBoundingBox"><circle cx=".5" cy=".5" r=".3" /></clipPath>#{content}</svg>)) }
    expect(svg.('<rect id="m" width="100" height="60" clip-path="url(#c1)" />')).to eq('........... .####...... .####...... ........... ........... ........... ...........')
    expect(svg.('<rect id="m" x="10" y="5" width="100" height="60" style="clip-path:inset(10px)" />')).to eq('........... ..########. ..########. ..########. ..########. ........... ...........')
    expect(svg.('<g clip-path="url(#c2)"><rect id="m" x="10" y="5" width="100" height="60" /></g>')).to eq('........... ........... ...#####... ...######.. ...#####... ........... ...........')
    expect(svg.('<clipPath id="a"><rect width="50" height="60" clip-path="url(#a)" /></clipPath><rect id="m" width="100" height="60" clip-path="url(#a)" />')).to eq(left)
  end

  # (…Chrome's and Firefox's within a pixel of the curve; the text hit where it is drawn, past it too)
  it 'rounds the corners a border-radius does (CSS Backgrounds 3 §4.3)' do
    expect(map_of(%(<div id="m" style="#{at}#{box}border-radius:50%">x</div>))).to eq('.....#..... .########.. .#########. ##########. .#########. ..#######.. ...........')
    expect(map_of(%(<div id="m" style="#{at}#{box}border-radius:0 30px 0 0 / 0 60px 0 0">x</div>))).to eq(map_of(%(<div id="m" style="#{at}#{box}clip-path:inset(0 round 0 30px 0 0 / 0 60px 0 0)">x</div>)))
  end

  # (…each piece of a broken inline box its own: the corners at its start and at its end, or, `clone`d, all four)
  it 'rounds the corners of the pieces of an inline box broken over lines' do
    corners = lambda {|css|
      session = page_session(%(<div style="padding:20px;font:20px/40px 'Liberation Sans'"><span id="m" style="padding:10px;border-radius:20px;#{css}">FOO<br>BAR</span></div>))
      session.evaluate_script(<<~JS)
        [...m.getClientRects()].map(r => [[r.left + 2, r.top + 2], [r.right - 2, r.top + 2], [r.left + 2, r.bottom - 2], [r.right - 2, r.bottom - 2]]
          .map(([x, y]) => document.elementFromPoint(x, y) === m ? '#' : '.').join(''))
      JS
    }
    expect(corners['']).to eq(['.#.#', '#.#.'])
    expect(corners['box-decoration-break:clone']).to eq(['....', '....'])
  end

  # An inline box in pieces, over lines or around a block, is clipped by its first piece (Chrome; Firefox takes the size of
  # it too, and puts it at the corner of all of them, the same place here) — and what is in it, a block too.
  it 'clips an inline box in pieces by the first of them' do
    around = ->(css) { %(<div style="font:20px/20px 'Liberation Mono';width:110px;height:70px"><span id="m" style="#{css}">FOO<div style="height:20px"></div>BAR</span></div>) }
    first = '####....... ####....... ........... ........... ........... ........... ...........'
    expect(map_of(around[''])).to eq('####....... ####....... ########### ########### ####....... ####....... ...........')
    expect(map_of(around['clip-path:inset(0)'])).to eq(first)
    expect(map_of(around['clip-path:circle(0)'])).to eq(none)
    expect(map_of(around['clip-path:inset(0 18px 0 0)'])).to eq('##......... ##......... ........... ........... ........... ........... ...........')
    expect(map_of(%(<div style="font:20px/20px 'Liberation Mono'"><span id="m" style="clip-path:inset(0)">FOO<br>FOOBAR</span></div>))).to eq(first)
  end

  # (…of a box broken over columns, whatever its writing mode, from the top left corner of its first piece, so it leaves
  # nothing of a later one. It is as tall as the box unbroken, `box-decoration-break: slice`: Chrome; Firefox takes the first
  # piece's height, and has the fourth row of the second map off)
  it 'clips a box broken over columns by the whole of it, from its first piece' do
    columns = ->(box, style = '') { map_of(%(<div style="width:110px;height:40px;columns:2;column-gap:10px;column-fill:auto;#{style}"><div id="m" style="#{box}"></div></div>)) }
    nothing = Array.new(3, '...........')
    expect(columns['height:60px']).to eq([*Array.new(2, '#####.#####'), *Array.new(2, '#####......'), *nothing].join(' '))
    expect(columns['height:60px;clip-path:inset(0 20px 0 0)']).to eq([*Array.new(4, '###........'), *nothing].join(' '))
    expect(columns['height:60px;clip-path:inset(10px 0)']).to eq(['...........', *Array.new(3, '#####......'), *nothing].join(' '))
    expect(columns['width:100px;height:20px;clip-path:inset(0 0 0 20px)', 'writing-mode:vertical-rl;width:50px;height:70px']).to eq([*Array.new(2, '..###......'), *Array.new(5, '...........')].join(' '))
  end

  # (…and what overflows such a box is clipped at the edge of each of its pieces, which has no border where the box was
  # broken: Firefox, and Chrome but past the end of the last, where it clips nothing down the column)
  it 'clips what overflows a box broken over columns by its pieces' do
    body = <<~HTML
      <div style="width:110px;height:40px;columns:2;column-gap:10px;column-fill:auto"><div style="overflow:clip;position:relative;height:60px;box-sizing:border-box;border:10px solid">
        <div id="m" style="position:absolute;left:-15px;top:-15px;width:75px;height:100px"></div>
      </div></div>
    HTML
    expect(map_of(body)).to eq('.......###. .###....... .###....... .###....... ........... ........... ...........')
  end

  # (…a `clip` is sliced over the pieces, and one that clips in one axis alone does by its pieces too: Chrome and Firefox)
  it 'clips each piece of a box broken over columns by its part of a `clip`, and across alone' do
    columns = ->(box) { map_of(%(<div style="width:110px;height:40px;columns:2;column-gap:10px;column-fill:auto">#{box}</div>)) }
    clipped = columns['<div style="position:relative;height:60px"><div id="m" style="position:absolute;height:60px;width:50px;clip:rect(0,20px,60px,0)"></div></div>']
    expect(clipped).to eq([*Array.new(2, '##....##...'), *Array.new(2, '##.........'), *Array.new(3, '...........')].join(' '))
    across = columns['<div style="overflow-x:clip;width:30px;height:80px"><div id="m" style="width:80px;height:80px"></div></div>']
    expect(across).to eq([*Array.new(4, '###...###..'), *Array.new(3, '...........')].join(' '))
    # (…and no piece keeps what overflows the one before it from going on past its own end)
    down = columns['<div style="overflow-y:clip;height:50px"><div style="height:20px"></div><div id="m" style="width:100px;height:10px"></div></div>']
    expect(down).to eq([*Array.new(2, '...........'), '##########.', *Array.new(4, '...........')].join(' '))
    # (…in the columns past its end too, where its content goes on)
    past = columns['<div style="overflow-x:clip;width:20px;height:30px"><div id="m" style="width:40px;height:80px"></div></div>']
    expect(past).to eq([*Array.new(4, '##....##...'), *Array.new(3, '...........')].join(' '))
    # (…its corners those of the box unbroken: Firefox; Chrome rounds none at the bottom of the last piece)
    round = columns['<div style="overflow:clip;border-radius:20px;height:60px"><div id="m" style="height:60px"></div></div>']
    expect(round).to eq(['.###..#####', '#####..###.', *Array.new(2, '#####......'), *Array.new(3, '...........')].join(' '))
    # (…a percentage one of each piece's: Chrome and Firefox)
    round = columns['<div style="overflow:clip;border-radius:50%;height:60px"><div id="m" style="height:60px"></div></div>']
    expect(round).to eq(['.###..#####', '#####.#####', *Array.new(2, '#####......'), *Array.new(3, '...........')].join(' '))
  end

  # (…a box that clips what overflows it clips it to the curve of its padding edge; a native checkbox is its own shape)
  it 'clips what overflows at the corners, and no native checkbox' do
    inside = ->(css) { map_of(%(<div style="width:60px;height:60px;border-radius:50%;#{css}"><div id="m" style="width:60px;height:60px">a</div></div>)) }
    corner = '.####...... ######..... ######..... ######..... ######..... .####...... ...........'
    expect(inside['overflow:hidden']).to eq(corner)
    expect(inside['overflow:clip']).to eq(corner)
    expect(inside['overflow:visible']).to eq(corner.gsub('.####.', '######'))
    expect(map_of('<input type="checkbox" id="m" style="width:60px;height:60px;margin:0;border-radius:50%">')).to eq(corner.gsub('.####.', '######'))
    expect(map_of('<input type="checkbox" id="m" style="width:60px;height:60px;margin:0;border-radius:50%;appearance:none">')).to eq(corner)
  end

  # (…and a slider its own, until it is given no appearance)
  it 'rounds no native slider' do
    slider = ->(css) { map_of(%(<input type="range" id="m" style="display:block;width:100px;height:60px;margin:0;border-radius:50%;#{css}">)) }
    expect(slider['']).to eq(whole)
    expect(slider['appearance:none']).to eq('..######... .########.. ##########. ##########. .########.. ..######... ...........')
  end

  # "clipPath elements are available for referencing even when the display property on the clipPath element or any of its
  # ancestors is set to none" (CSS Masking 1 §7) — which neither browser does of one that is `display: none` itself, or in a
  # `<defs>`, a `<symbol>`, an `<a>` or an `<svg>` that is, nor of one in what holds no graphics. By one in a `<g>` that is
  # `display: none`, or that fails its conditional processing, one of the two clips, and so says the text.
  it 'clips by no clipPath that has no box' do
    target = '<div id="m" style="width:100px;height:60px;clip-path:url(#c)"></div>'
    clip   = ->(css = '') { %(<clipPath id="c" #{css}><rect width="50" height="60" /></clipPath>) }
    empty  = ->(content) { %(<svg width="0" height="0" style="position:absolute">#{content}</svg>#{target}) }
    drawn  = {
      whole => [
        empty[clip['style="display:none"']],
        empty[clip['style="display:contents"']],
        empty[%(<defs style="display:none">#{clip[]}</defs>)],
        empty[%(<symbol style="display:none">#{clip[]}</symbol>)],
        empty[%(<a style="display:none">#{clip[]}</a>)],
        empty[%(<rect>#{clip[]}</rect>)],
        empty[%(<desc>#{clip[]}</desc>)],
        %(<svg style="display:none">#{clip[]}</svg>#{target}),
        %(<svg width="110" height="70" style="display:block">#{clip['style="display:none"']}<rect id="m" width="100" height="60" clip-path="url(#c)" /></svg>)
      ],
      left  => [
        empty[clip[]],
        empty[%(<g style="display:none">#{clip[]}</g>)],
        empty[%(<g systemLanguage="xx">#{clip[]}</g>)],
        empty[%(<g style="display:contents">#{clip[]}</g>)],
        empty[%(<symbol>#{clip[]}</symbol>)]
      ]
    }
    drawn.each {|map, bodies| bodies.each {|body| expect(map_of(body)).to eq(map), body } }
  end

  describe 'the driver' do
    let(:clips) {
      [
        'position:absolute;clip:rect(0,0,0,0)',
        'position:absolute;clip:rect(0,50px,30px,0)',
        'clip-path:inset(50%)',
        'clip-path:inset(0 60% 0 0)',
        'clip-path:circle(20px at 0 0)'
      ]
    }

    def log(body)
      page_session(<<~HTML)
        <div id="around">#{body}</div>
        <script>
          window.log = [];
          for (const type of ['click', 'contextmenu', 'dblclick', 'mousedown']) addEventListener(type, (e) => { log.push(type + ' ' + e.target.id); }, true);
          let over;
          addEventListener('mouseover', (e) => { over = e.target.id; }, true);
        </script>
      HTML
    end

    it 'refuses a click at a point clipped away, until it shows' do
      clips.each do |clip|
        session = log(%(<button id="b" style="width:200px;height:30px;#{clip}">go</button>))
        expect {
          session.using_wait_time(0.1) { session.find('#b').click }
        }.to raise_error(Capybara::Simulated::ElementNotInteractable, /<button id="b"> is clipped from view/), clip
        expect(session.evaluate_script('log')).to eq([])
        session.execute_script("setTimeout(() => { b.style.clipPath = 'none'; b.style.clip = 'auto'; }, 200)")
        session.find('#b').click
        expect(session.evaluate_script('log')).to eq(['mousedown b', 'click b'])
      end
    end

    it 'refuses a click in contents that are skipped' do
      session = log('<div id="skips" style="content-visibility:hidden;width:200px;height:30px"><button id="b" style="width:200px;height:30px">go</button></div>')
      expect {
        session.using_wait_time(0.1) { session.find('#b').click }
      }.to raise_error(Capybara::Simulated::ElementNotInteractable, /<button id="b"> is in contents that are skipped/)
    end

    it 'clicks one whose point shows' do
      ['position:absolute;clip:rect(0,150px,30px,50px)', 'clip-path:circle(10px)', 'position:static;clip:rect(0,0,0,0)'].each do |clip|
        session = log(%(<button id="b" style="width:200px;height:30px;#{clip}">go</button>))
        session.find('#b').click
        expect(session.evaluate_script('log')).to eq(['mousedown b', 'click b'])
      end
    end

    # (…the pointer's actions are at a point, whatever is there)
    it 'has any other action land on what is at the point' do
      session = log('<button id="b" style="width:200px;height:30px;clip-path:inset(50%)">go</button>')
      button  = session.find('#b')
      button.hover
      button.right_click
      button.double_click
      expect(session.evaluate_script('[over, [...new Set(log)]]')).to eq(['around', ['mousedown around', 'contextmenu around', 'click around', 'dblclick around']])
    end

    it 'uses a visually hidden control by its label, its keys and its files' do
      hidden  = 'position:absolute;width:1px;height:1px;margin:-1px;padding:0;overflow:hidden;clip:rect(0,0,0,0);border:0'
      session = page_session(<<~HTML)
        <input type="checkbox" id="check" style="#{hidden}"><label for="check">Check</label>
        <input type="radio" id="radio" style="#{hidden};clip-path:inset(50%)"><label for="radio">Radio</label>
        <input id="text" style="#{hidden}"><input type="file" id="file" style="#{hidden}">
      HTML
      session.using_wait_time(0.1) do
        expect { session.find('#check').click }.to raise_error(Capybara::Simulated::ElementNotInteractable)
      end
      session.check 'Check', allow_label_click: true
      session.choose 'Radio', allow_label_click: true
      session.find('#text').send_keys 'typed'
      session.find('#file').set __FILE__
      expect(session.evaluate_script('[check.checked, radio.checked, text.value, file.files.length]')).to eq([true, true, 'typed', 1])
    end
  end
end
