# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What shows of a 3D rendering context (css-transforms-2 §5): a `backface-visibility: hidden` box shows its front alone,
# with all in it, and the planes of a context are over each other as they are nearer the viewer, whatever their order in
# the document or their `z-index`. A flip card is both. Every figure is Chrome 159's and Firefox 162's alike, where the
# example does not say otherwise.
RSpec.describe '3D rendering contexts' do
  def visit(scene, css = '')
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>
        body { margin: 0 }
        section { position: absolute; width: 100px; height: 100px }
        section div { position: absolute; inset: 0 }
        .scene { transform-style: preserve-3d }
        .front { backface-visibility: hidden }
        .turned { transform: rotateY(180deg) }
        #lime { background: lime }
        #red { background: red }
        #blue { background: blue }
        #{css}
      </style><section>#{scene}</section>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    session
  end

  def hit(session, x) = session.evaluate_script("document.elementFromPoint(#{x}, 50).id")

  let(:colors) { {'lime' => [0, 255, 0], 'red' => [255, 0, 0], '' => [255, 255, 255]} }

  def painted(session)
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      colors.key(Raster.read(path)[50, 50].first(3))
    }
  end

  # The element that shows in the middle of the scene, to the pointer and in a screenshot alike.
  def shown(scene, css = '')
    session = visit(scene, css)
    target  = hit(session, 50)
    expect(painted(session)).to eq(target)
    target
  end

  describe 'backface-visibility' do
    let(:card) { '<div class="front" id="lime"></div><div class="front turned" id="red"></div>' }

    it 'shows the side of a flip card that faces the viewer' do
      expect(shown(%(<div class="scene">#{card}</div>))).to eq('lime')
      expect(shown(%(<div class="scene turned">#{card}</div>))).to eq('red')
      expect(shown(%(<div style="perspective: 400px"><div class="scene turned">#{card}</div></div>))).to eq('red')
    end

    it 'hides a box with all in it, a fixed box and one turned back too' do
      expect(shown('<div class="turned front" id="red"></div>')).to eq('')
      expect(shown('<div class="turned front"><div class="turned" id="red"></div><div id="red" style="position: fixed"></div></div>')).to eq('')
    end

    it 'goes by what turns the box in its own 3D rendering context' do
      expect(shown('<div class="turned"><div class="front" id="lime"></div></div>')).to eq('lime')
      expect(shown('<div class="turned"><div class="turned front" id="red"></div></div>')).to eq('')
      expect(shown('<div class="scene turned"><div class="front" id="red"></div></div>')).to eq('')
      expect(shown('<div class="scene turned"><div style="display: contents"><div class="front" id="red"></div></div></div>')).to eq('')
    end

    # (…where css-transforms-2 §9 goes by the sign of the matrix's third row and column, whatever the perspective)
    it 'goes by the side the perspective shows' do
      seen = ->(origin, angle) { hit(visit(%(<div style="perspective: 200px; perspective-origin: #{origin} 50%"><div class="front" id="lime" style="transform: rotateY(#{angle}deg)"></div></div>)), 50) }
      expect([seen.('50%', 60), seen.('50%', 120)]).to eq(['lime', ''])
      expect([seen.('-300px', 60), seen.('400px', 120)]).to eq(['', 'lime'])
    end

    it 'hides what a box that shares its context holds with it, but the planes of their own' do
      ['z-index: 0', 'isolation: isolate', 'position: relative; height: 100px', 'position: static; height: 100px'].each do |css|
        expect(shown(%(<div class="scene turned"><div class="scene front"><div id="red" style="#{css}"></div></div></div>))).to eq('')
      end
    end

    # (…Chrome's: what it holds is flattened into its plane. Firefox shows the content: WPT's preserve3d-backface-hit-test-2.
    # Where the content is positioned and the box has no transform, Chrome paints none of it either but hits it.)
    it 'hides the content of a box that is turned away' do
      s = visit('<div class="scene" style="transform: rotateY(-180deg)"><div class="front" id="lime"><div id="red" style="height: 100px"></div></div></div>')
      expect(hit(s, 50)).to eq('')
    end

    # (…Firefox's: each box in the context is a plane of its own. Chrome hides it with the box it is in.)
    it 'leaves a plane in a hidden one that faces the viewer itself' do
      expect(shown('<div class="scene turned front"><div class="turned" id="lime"></div></div>')).to eq('lime')
      ['transform: translateX(0)', 'will-change: transform', 'transform-style: preserve-3d', 'transform-style: preserve-3d; opacity: .99'].each do |css|
        expect(hit(visit(%(<div class="scene turned"><div class="scene front"><div id="lime" style="#{css}"></div></div></div>)), 50)).to eq('lime')
      end
    end
  end

  it 'shows nothing of a box a transform flattens to no depth' do
    expect(shown('<div id="red" style="transform: scaleZ(0)"></div>')).to eq('')
    expect(shown('<div class="scene" style="transform: scaleZ(0)"><div id="red"></div></div>')).to eq('')
  end

  describe 'depth' do
    it 'puts the nearer plane over the others' do
      far = '<div id="red" style="transform: translateZ(5px)"></div>'
      expect(shown(%(<div class="scene"><div id="lime" style="transform: translateZ(10px)"></div>#{far}</div>))).to eq('lime')
      expect(shown('<div class="scene"><div id="lime" style="transform: translateZ(10px)"></div><div id="red" style="z-index: 5"></div></div>')).to eq('lime')
      expect(shown(%(<div class="scene"><div class="scene" style="transform: translateZ(-20px)"><div id="lime" style="transform: translateZ(30px)"></div></div>#{far}</div>))).to eq('lime')
      expect(shown(%(<div class="scene"><div style="display: contents"><div id="lime" style="transform: translateZ(10px)"></div></div>#{far}</div>))).to eq('lime')
    end

    it 'puts a plane behind the box whose context it is in, and only there' do
      expect(shown('<div class="scene" id="lime"><div id="red" style="transform: translateZ(-10px)"></div></div>')).to eq('lime')
      expect(shown('<div id="red"><div id="lime" style="transform: translateZ(-10px)"></div></div>')).to eq('lime')
    end

    it 'keeps what a box holds at its place in the painting order among the planes it lies level with' do
      level = '<div id="red" style="transform: translateX(0)"></div>'
      expect(shown(%(<div class="scene">#{level}<div id="lime"></div></div>))).to eq('lime')
      expect(shown(%(<div class="scene"><div id="lime"></div>#{level}</div>))).to eq('red')
      expect(shown(%(<div class="scene">#{level}<div id="lime" style="position: relative; height: 100px"></div></div>))).to eq('lime')
      expect(shown(%(<div class="scene">#{level}<div style="position: static"><div id="lime" style="z-index: 0"></div></div></div>))).to eq('lime')
      expect(shown(%(<div class="scene" style="transform: rotateY(10deg)">#{level}<div id="lime"></div></div>))).to eq('lime')
      expect(shown(<<~HTML)).to eq('lime')
        <div class="scene"><div id="red" style="z-index: -1"></div><div id="lime" style="position: static; height: 100px"></div><div style="transform: translateZ(5px); right: 80px"></div></div>
      HTML
      nested = %(<div class="scene" style="transform: translateZ(5px)">#{level}<div id="lime"></div></div>)
      expect(shown(%(<div class="scene">#{nested}<div id="blue"></div></div>))).to eq('lime')
      # (…and under a plane nearer than the box)
      expect(shown('<div class="scene"><div id="lime" style="transform: translateZ(1px)"></div><div id="red"></div></div>')).to eq('lime')
    end

    it 'hits the nearer of two planes that cross, on either side, wherever the box around them is' do
      crossing = '<div class="scene"><div id="blue" style="transform: rotateY(45deg)"></div><div id="lime" style="transform: rotateY(-45deg)"></div></div>'
      moved    = '<div style="left: 50%; top: 50%; width: 100px; height: 100px; transform: translate(-50%, -50%)">'
      ['<div>', moved, '<div style="perspective: 500px; transform: translateX(3px)">', '<div class="scene" style="opacity: .5; transform: translateX(3px)">'].each do |around|
        session = visit("#{around}#{crossing}</div>")
        expect([30, 70].map {|x| hit(session, x) }).to eq(%w[blue lime])
      end
    end

    it 'sees the planes of an untransformed box through the perspective around it' do
      session = visit(<<~HTML)
        <div style="perspective: 400px; width: 200px; height: 200px"><div class="scene" style="width: 180px; height: 180px">
          <div id="red" style="inset: 30px auto auto 0; width: 60px; height: 100px; transform: rotateX(-40deg)"></div>
          <div id="lime" style="position: static; width: 100px; height: 140px; transform: translateZ(30px)"></div>
        </div></div>
      HTML
      expect([38, 43.37].map {|y| session.evaluate_script("document.elementFromPoint(24.37, #{y}).id") }).to eq(%w[red lime])
    end

    # (…whose children a transform turns each on its own)
    it 'shares no context from an inline box' do
      s = visit('<span class="scene"><div id="red" style="transform: translateZ(5px)"></div><div id="lime" style="transform: translateZ(1px)"></div></span>')
      expect(hit(s, 50)).to eq('lime')
    end
  end

  it 'makes a preserve-3d box, a grouped one too, the containing block of all in it' do
    ['', 'overflow: hidden'].each do |css|
      session = visit(<<~HTML, '#scene { inset: 20px }')
        <div id="scene" class="scene" style="#{css}"><div class="at" style="inset: auto; left: 3px; top: 4px; position: absolute"></div><div class="at" style="inset: auto; left: 3px; top: 4px; position: fixed"></div></div>
      HTML
      at = session.evaluate_script("[...document.querySelectorAll('.at')].map(e => [e.getBoundingClientRect().x, e.getBoundingClientRect().y, e.offsetParent.id])")
      expect(at).to eq([[23, 24, 'scene'], [23, 24, 'scene']])
    end
  end

  it 'flattens a context for a `clip` where it applies: to an absolutely positioned box' do
    scene = ->(css) { %(<div class="scene turned" style="height: 100px; clip: rect(0, 100px, 100px, 0); #{css}"><div class="turned front" id="red"></div></div>) }
    expect(shown(scene.call('position: static'))).to eq('red')
    expect(shown(scene.call('position: absolute'))).to eq('')
  end
end
