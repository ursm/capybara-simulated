# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What of the plane an SVG shape's stroke covers (SVG 2 §13.5, svg_stroke.rs) — its caps, its joins, its dashes — as
# `isPointInStroke()` and the hit test have it; and the boxes and paths of shapes that draw nothing. Every figure
# Chrome 159's and Firefox 162's (2026-12-31), but where a comment says who parts.
RSpec.describe 'an SVG stroke' do
  let(:session) { simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><style>body { margin: 0 } svg { display: block }</style><svg id=s width=800 height=600>#{shapes}</svg>"]] }) }

  before { session.visit '/' }

  # Whether the point is in the stroke of the element `id`: as the element says of it, and as what is hit there tells.
  def covered?(id, x, y, at: [x, y])
    told, hit = session.evaluate_script("[document.getElementById('#{id}').isPointInStroke({x: #{x}, y: #{y}}), document.elementFromPoint(#{at.join(', ')}).id]")
    expect(hit).to eq(told ? id : 's')
    told
  end

  context 'with caps' do
    let(:shapes) { <<~SVG }
      <g fill=none stroke=black stroke-width=20>
        <path id=butt d="M20 20H60" /><path id=round d="M120 20H160" stroke-linecap=round /><path id=square d="M220 20H260" stroke-linecap=square />
        <path id=closed d="M20 100Z" stroke-linecap=round /><path id=still d="M20 140h0" stroke-linecap=square />
        <path id=nothing d="M20 180h0" /><path id=moved d="M20 220" stroke-linecap=round />
      </g>
    SVG

    it 'ends as they say' do
      expect([covered?('butt', 60, 20), covered?('butt', 40, 30), covered?('butt', 65, 20), covered?('butt', 40, 30.1)]).to eq([true, true, false, false])
      expect([covered?('round', 169, 20), covered?('round', 168, 28)]).to eq([true, false])
      expect([covered?('square', 269, 20), covered?('square', 268, 28), covered?('square', 271, 20)]).to eq([true, true, false])
    end

    it 'is its caps alone where its path has no length, and nothing where it only moves' do
      expect([covered?('closed', 25, 100), covered?('still', 28, 148), covered?('nothing', 20, 180), covered?('moved', 20, 220)]).to eq([true, true, false, false])
    end
  end

  context 'with joins' do
    let(:shapes) { <<~SVG }
      <g fill=none stroke=black stroke-width=10>
        <path id=miter d="M300 100L400 120L300 140" stroke-miterlimit=10 /><path id=short d="M300 200L400 220L300 240" />
        <path id=bevel d="M300 300L400 320L300 340" stroke-linejoin=bevel />
      </g>
    SVG

    it 'has their corners' do
      expect([covered?('miter', 420, 120), covered?('miter', 402, 120)]).to eq([true, true])
      expect([covered?('short', 420, 220), covered?('bevel', 404, 320)]).to eq([false, false])
    end
  end

  context 'with dashes' do
    let(:shapes) { <<~SVG }
      <rect id=box width=100 height=100 x=200 y=50 stroke-dasharray=100 stroke=blue stroke-width=10 fill=none />
      <g stroke=black stroke-width=20>
        <path id=dots d="M100 200H200" stroke-linecap=round stroke-dasharray="0 40" />
        <path id=units d="M20 240H220" pathLength=20 stroke-dasharray="5 5" /><path id=none d="M20 280H220" pathLength=0 stroke-dasharray="5 5" />
        <path id=negative d="M20 320H220" stroke-dasharray="20,-1" /><path id=zeros d="M20 360H220" stroke-dasharray="0 0" />
        <path id=odd d="M300 400H500" stroke-dasharray=30 stroke-dashoffset=-10 />
      </g>
      <path id=unpainted d="M300 440H400" stroke=none stroke-width=20 stroke-dasharray=20 />
    SVG

    it 'covers them and none of their gaps' do
      expect([covered?('box', 250, 48), covered?('box', 302, 100)]).to eq([true, false])
      expect([covered?('odd', 305, 400), covered?('odd', 315, 400), covered?('odd', 345, 400)]).to eq([false, true, false])
      expect([covered?('dots', 105, 200), covered?('dots', 145, 200), covered?('dots', 120, 200)]).to eq([true, true, false])
    end

    it 'has them in the units of its `pathLength`, and is solid where that is 0' do
      expect([covered?('units', 40, 240), covered?('units', 90, 240)]).to eq([true, false])
      expect([covered?('none', 22, 280), covered?('none', 27, 280), covered?('none', 212, 280)]).to eq([true, true, true])
    end

    it 'is solid for a list that is an error, or adds up to nothing' do
      expect([covered?('negative', 50, 320), covered?('zeros', 50, 360)]).to eq([true, true])
    end

    it 'is told where it is not painted, though no click takes it' do
      expect(session.evaluate_script('[310, 330].map((x) => unpainted.isPointInStroke({x, y: 440}))')).to eq([true, false])
      expect(session.evaluate_script('document.elementFromPoint(310, 440).id')).to eq('s')
    end

    it 'is painted as told' do
      image = Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'shot.png'))) }
      expect([[27, 280], [212, 280], [40, 240], [145, 200]].map {|x, y| image[x, y].first(3) }).to all(eq([0, 0, 0]))
      expect([[90, 240], [120, 200]].map {|x, y| image[x, y].first(3) }).to all(eq([255, 255, 255]))
    end
  end

  context 'that does not scale' do
    let(:shapes) { <<~SVG }
      <g transform="translate(500 50) scale(10 5)"><circle id=c cx=5 cy=5 r=3 fill=none stroke=red stroke-width=4 vector-effect=non-scaling-stroke /></g>
      <defs><circle id=dot cx=5 cy=5 r=3 fill=none stroke=red stroke-width=40 vector-effect=non-scaling-stroke /></defs>
      <use id=u href="#dot" transform="translate(100 300) scale(2)" />
    SVG

    it 'is as wide as the page has it' do
      expect([covered?('c', 8.1, 5, at: [581, 75]), covered?('c', 8.3, 5, at: [583, 75])]).to eq([true, false])
      expect([covered?('c', 5, 8.3, at: [550, 91.5]), covered?('c', 5, 8.5, at: [550, 92.5])]).to eq([true, false])
    end

    it 'takes a click through a `<use>` as far out' do
      expect(session.evaluate_script('[[135, 310], [138, 310]].map(([x, y]) => document.elementFromPoint(x, y).id)')).to eq(%w[u s])
    end
  end

  context 'beside a fill of no area' do
    let(:shapes) { <<~SVG }
      <path id=line d="M20 20H220" /><path id=back d="M300 100L400 200L300 100Z" /><path id=bent d="M600 220L700 270V220" />
      <polyline id=ends points="20,320 120,320" /><path id=flat d="M300 320C330 320 360 320 400 320" /><path id=still d="M500 320h0" />
    SVG

    it 'is all that takes a click on a line' do
      told = session.evaluate_script(<<~JS)
        [[line, 90, 20], [back, 350, 150], [bent, 650, 220], [bent, 630, 235]].map(([el, x, y]) => [el.isPointInFill({x, y}), document.elementFromPoint(x, y).id])
      JS
      expect(told).to eq([[false, 's'], [false, 's'], [true, 'bent'], [true, 'bent']])
    end

    # (…a line's fill its points alone; a curve's that is flat, all along it)
    it 'leaves the points of the line to the fill' do
      told = session.evaluate_script(<<~JS)
        [[ends, 20, 320], [ends, 120, 320], [ends, 70, 320], [ends, 20, 321], [flat, 300, 320], [flat, 350, 320], [still, 500, 320]]
          .map(([el, x, y]) => [el.isPointInFill({x, y}), document.elementFromPoint(x, y).id])
      JS
      expect(told).to eq([[true, 'ends'], [true, 'ends'], [false, 's'], [false, 's'], [true, 'flat'], [true, 'flat'], [false, 's']])
    end
  end

  context 'of a shape that draws nothing' do
    let(:shapes) { <<~SVG }
      <g stroke=black stroke-width=4 stroke-linecap=round>
        <rect id=flat x=10 y=20 width=10 height=0 /><circle id=dot cx=10 cy=20 r=0 /><ellipse id=thin cx=10 cy=20 rx=0 ry=5 />
        <path id=moves d="M10 20 M30 40" /><path id=trailing d="M1 1 M10 20 L20 30 M90 90" /><path id=one d="M10 20" />
        <path id=closes d="M5 5zM10 20M50 50" /><path id=unbegun d="L60 60H10" />
      </g>
      <use id=used href="#flat" x=5 y=5 />
    SVG

    # (…Firefox's, and SVG 2's (svgwg#1018), which has them not rendered: Chrome has the line a flat rect or ellipse is, and
    # a box at the place of each)
    it 'has no path, and no box' do
      told = session.evaluate_script(<<~JS)
        [flat, dot, thin].map((el) => {
          const {x, y, width, height} = el.getBBox();
          try { el.getPointAtLength(0); } catch (e) { return [el.getTotalLength(), e.name, el.isPointInStroke({x: 10, y: 20}), x, y, width, height]; }
        })
      JS
      expect(told).to all(eq([0, 'InvalidStateError', false, 0, 0, 0, 0]))
    end

    it 'leaves the moves of a path out of its box, but for the last of one of nothing else' do
      boxes = session.evaluate_script('[moves, trailing, one, closes].map((el) => { const b = el.getBBox(); return [b.x, b.y, b.width, b.height]; })')
      expect(boxes).to eq([[30, 40, 0, 0], [10, 20, 10, 10], [10, 20, 0, 0], [5, 5, 45, 45]])
      expect(session.evaluate_script('(b => [b.x, b.y, b.width, b.height])(one.getBBox({stroke: true}))')).to eq([10, 20, 0, 0])
    end

    it 'is told of no point in it' do
      expect(session.evaluate_script('[flat, dot, thin].map((el) => el.isPointInFill({x: 10, y: 20}))')).to all(be(false))
    end

    it 'has no path where its data does not begin with a move' do
      told = session.evaluate_script('(b => [b.width, b.height, unbegun.getTotalLength(), unbegun.isPointInStroke({x: 30, y: 60})])(unbegun.getBBox())')
      expect(told).to eq([0, 0, 0, false])
      expect(session.evaluate_script('document.elementFromPoint(30, 60).id')).to eq('s')
      image = Dir.mktmpdir {|dir| Raster.read(session.save_screenshot(File.join(dir, 'shot.png'))) }
      expect(image[30, 60].first(3)).to eq([255, 255, 255])
    end

    it 'gives a `<use>` of one none either' do
      expect(session.evaluate_script('(b => [b.x, b.y, b.width, b.height])(used.getBBox())')).to eq([0, 0, 0, 0])
    end
  end

  context 'of a shape that is not drawn' do
    let(:shapes) { '<path id=hidden d="M10 20H110" stroke=black stroke-width=20 style="display: none" />' }

    it 'is told where the shape is in the document, and nowhere once out of it' do
      expect(session.evaluate_script('[28, 32].map((y) => hidden.isPointInStroke({x: 50, y}))')).to eq([true, false])
      expect(session.evaluate_script('(() => { const el = hidden; el.remove(); return el.isPointInStroke({x: 50, y: 20}); })()')).to be(false)
    end
  end

  # An arc's dashes go by its length, 2πr all round: one of the last here ends 1215 along. (Chrome's ends 0.6 late and
  # Firefox's 0.3, by the lengths of the curves they draw.)
  context 'with dashes round a circle' do
    let(:shapes) { '<circle id=round cx=250 cy=250 r=200 fill=none stroke=black stroke-width=10 stroke-dasharray="5 5" />' }

    it 'has each in its place' do
      told = session.evaluate_script(<<~JS)
        [1209, 1211, 1214.9, 1215.1, 1219.9, 1220.1].map((along) => round.isPointInStroke({x: 250 + 200 * Math.cos(along / 200), y: 250 + 200 * Math.sin(along / 200)}))
      JS
      expect(told).to eq([false, true, true, false, false, true])
    end
  end

  # What a hit test costs is of the strokes near the point, one that does not scale as any other, a `<use>`'s too: a RATIO
  # of the process's CPU time, the best of three by turns. (Each such stroke was outlined whatever the point, some 250 times
  # the time of the same paths scaling.)
  describe 'far from the point' do
    let(:shapes) { '' }

    it 'costs a hit next to nothing, though it does not scale' do
      time = ->(attributes, wrap) {
        paths = Array.new(1000) {|i| "<path #{attributes} d='M#{i % 40 * 20} #{i / 40 * 20}c5 10 10 -10 15 0s5 9 9 3' />" }.join
        session.execute_script("s.innerHTML = #{format(wrap, paths).to_json}; document.elementFromPoint(1, 1)")
        began = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
        session.evaluate_script('(() => { for (let i = 0; i < 40; i++) document.elementFromPoint(13 + i * 17, 11 + i * 11); })()')
        Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - began
      }
      ['<g fill=none stroke=black>%s</g>', '<defs><g id=all fill=none stroke=black>%s</g></defs><use href="#all" />'].each do |wrap|
        plain, still = Array.new(3) { [time.('', wrap), time.('vector-effect=non-scaling-stroke', wrap)] }.transpose.map(&:min)
        expect(still / plain).to be < 15, "#{wrap}: #{still / plain}"
      end
    end
  end
end
