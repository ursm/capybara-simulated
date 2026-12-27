# frozen_string_literal: true

require 'capybara/simulated'
require 'erb'
require 'json'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# The CSS boxes of an SVG image — what its `<foreignObject>`s hold, and its root's border, padding and the like — which are
# laid out and painted as a page's are (ext/csim_native/src/svg_image.rs `Styled::list`). Every figure is Chrome 159's and
# Firefox 162's.
RSpec.describe 'the boxes of an SVG image' do
  xhtml = 'xmlns="http://www.w3.org/1999/xhtml"'
  image = ->(content, attributes = '') { %(<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" #{attributes}>#{content}</svg>) }
  html  = ->(content, css = '') { image["<style>#{css}</style><foreignObject width='100%' height='100%'><div #{xhtml}>#{content}</div></foreignObject>"] }
  url   = ->(svg) { "data:image/svg+xml,#{ERB::Util.url_encode(svg)}" }
  ahem  = "data:font/ttf;base64,#{[File.binread(File.join(__dir__, 'wpt/fonts/Ahem.ttf'))].pack('m0')}"
  face  = ->(descriptors = '') { "@font-face { font-family: A; src: url(nothing.woff2), url(#{ahem}); #{descriptors} }" }
  halves = html['<div style="display: flex; height: 40px"><b style="flex: 1; background: red"></b><b style="flex: 1; background: blue"></b></div>']
  lime   = '<rect width="40" height="40" fill="lime"/>'

  cases = {
    'a box in a <foreignObject>' => [
      '----/-GG-/-GG-/----',
      image[%(<foreignObject x="10" y="10" width="20" height="20"><div #{xhtml} style="background: lime; height: 90px"></div></foreignObject>)]
    ],
    '…in a viewBox' => [
      'GG--/GG--/----/----',
      image[%(<foreignObject width="10" height="10"><div #{xhtml} style="background: lime; height: 10px"></div></foreignObject>), 'viewBox="0 0 20 20"']
    ],
    'a flex container' => [
      'RRBB/RRBB/RRBB/RRBB',
      halves
    ],
    'a table' => [
      'RRBB/RRBB/--GG/--GG',
      html[
        '<table><tr><td style="background: red"/><td style="background: blue"/></tr><tr><td/><td style="background: lime"/></tr></table>',
        'table { border-spacing: 0 } td { padding: 0; width: 20px; height: 20px }'
      ]
    ],
    'positioned boxes' => [
      'B---/----/--RR/--RR',
      html['<b style="position: absolute; inset: 20px 0 0 20px; background: red"/><b style="position: fixed; left: 0; top: 0; width: 10px; height: 10px; background: blue"/>']
    ],
    'a gradient, clipped' => [
      'RRB-/RRB-/----/----',
      html['<p style="margin: 0; height: 40px; background: linear-gradient(90deg, red 50%, blue 50%); clip-path: inset(0 10px 20px 0)"/>']
    ],
    'an image in it' => [
      'RRBB/RRBB/RRBB/RRBB',
      html[%(<img style="display: block" src="#{url[halves]}"/>)]
    ],
    'a background image in it' => [
      'RBRB/RBRB/RBRB/RBRB',
      html[%(<p style="margin: 0; height: 40px; background: url('#{url[halves]}') 0 0 / 20px"/>)]
    ],
    'an <image> of one' => [
      'RRBB/RRBB/RRBB/RRBB',
      image[%(<image width="40" height="40" href="#{url[halves]}"/>)]
    ],
    'one of a srcset in it' => [
      'RB--/RB--/----/----',
      html[%(<img style="display: block" srcset="#{url[halves]} 2x"/>)]
    ],
    'a counter in it' => [
      'RR--/RR--/----/----',
      html['<p style="margin: 0; font: 20px/20px A; color: red; counter-increment: c"/>', "#{face[]} p::before { content: counter(c) }"]
    ],
    'a style sheet in it, and generated content' => [
      'BBBB/BBBB/----/----',
      html['<style>p { margin: 0; font: 20px/20px A; color: blue } p::before { content: "xx" }</style><p/>', face[]]
    ],
    'text in a font the image holds' => [
      'R-R-/R-R-/----/----',
      html['<p style="margin: 0; font: 10px/10px A; color: red; transform: scaleY(2); transform-origin: 0 0">x x</p>', face[]]
    ],
    'a <text> in one, under its size-adjust' => [
      'RR--/RR--/----/----',
      image[%(<style>#{face['size-adjust: 50%']}</style><text y="16" font-family="A" font-size="40" fill="red">x</text>)]
    ],
    'a media query and a container query' => [
      'GGGG/GGGG/BBBB/BBBB',
      html[
        '<p class="a"/><div style="container-type: inline-size"><p class="b"/></div>',
        'p { margin: 0; height: 20px } @media (max-width: 50px) { .a { background: lime } } @container (max-width: 50px) { .b { background: blue } }'
      ]
    ],
    'the padding of its root' => [
      '----/-GGG/-GGG/-GGG',
      image[lime, 'style="padding: 10px"']
    ],
    '…its border' => [
      'RRRR/RGGG/RGGG/RGGG',
      image[lime, 'style="border: 10px solid red; box-sizing: border-box"']
    ],
    '…its margin, under the background of the canvas' => [
      'BBBB/BGGG/BGGG/BGGG',
      image[lime, 'style="background: blue; margin: 10px"']
    ],
    '…its outline' => [
      'RRRR/RGGR/RGGR/RRRR',
      image[lime, 'style="outline: 10px solid red; outline-offset: -10px"']
    ],
    '…its inset shadow, on nothing in a dark scheme too' => [
      'RRRR/R--R/R--R/RRRR',
      image['', 'style="color-scheme: dark; box-shadow: inset 0 0 0 10px red"']
    ],
    '…its background image' => [
      'RRBB/RRBB/RRBB/RRBB',
      image['', 'style="background: linear-gradient(90deg, red 50%, blue 50%)"']
    ],
    '…its rounded corner' => [
      '--GG/-GGG/GGGG/GGGG',
      image[lime, 'style="border-radius: 40px 0 0"']
    ],
    '…round a box in it' => [
      '--BB/-RBB/RRBB/RRBB',
      halves.sub('<svg', '<svg style="border-radius: 40px 0 0; overflow: visible"')
    ],
    '…its mask' => [
      '--GG/--GG/--GG/--GG',
      image[lime, 'style="mask-image: linear-gradient(90deg, transparent 50%, black 50%)"']
    ]
  }

  named = {
    [255, 0, 0]     => 'R',
    [0, 0, 255]     => 'B',
    [0, 255, 0]     => 'G',
    [255, 255, 255] => '-'
  }
  points = [5, 15, 25, 35]

  it 'are painted where the image is shown' do
    images  = cases.values.map {|(_, svg)| %(<img src="#{url[svg]}">) }.join
    page    = %(<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0; width: 200px; font-size: 0 } img { vertical-align: top }</style><body>#{images})
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    raster = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    shown = cases.keys.each_with_index.to_h {|name, i|
      left, top = i % 5 * 40, i / 5 * 40
      [name, points.map {|y| points.map {|x| named.fetch(raster[left + x, top + y].first(3), '?') }.join }.join('/')]
    }
    expect(shown).to eq(cases.transform_values(&:first))
  end

  it 'are drawn on a canvas, as sharp as it is scaled, and read back' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']] })
    session.visit '/'
    got = session.evaluate_async_script(<<~JS, url[halves])
      const [url, done] = arguments;
      const image = new Image();
      image.src = url;
      image.decode().then(async () => {
        const context = Object.assign(document.createElement('canvas'), {width: 160, height: 40}).getContext('2d');
        const drawn = () => [78, 81].map((x) => context.getImageData(x, 20, 1, 1).data.join(' '));
        context.scale(4, 4);
        context.drawImage(image, 0, 0);
        const scaled = drawn();
        context.setTransform(1, 0, 0, 1, 0, 0);
        context.drawImage(await createImageBitmap(image, {resizeWidth: 160}), 0, 0);
        done([scaled, drawn()]);
      }).catch((error) => done(String(error)));
    JS
    expect(got).to eq([['255 0 0 255', '0 0 255 255']] * 2)
  end
end
