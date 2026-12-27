# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What a screenshot shows of a scrolled box: what is right in it moves with it, as what is in the boxes in it does, and
# `background-attachment: local` with that. Every figure is Chrome 159's and Firefox 162's, where the example does not say
# otherwise.
RSpec.describe 'painted scrolling' do
  # The text is full blocks, a line of them 20px of ink from edge to edge; each `.s` is scrolled by its `data-x`, `data-y`.
  def visit(body)
    html = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>
        *{scrollbar-width:none} body{margin:0;font:20px/20px 'Liberation Mono'} .c{position:absolute;width:60px;height:60px}
        .s{overflow:auto;width:60px;height:40px;white-space:pre;margin:0;padding:0;border:0;font:inherit;resize:none}
      </style>#{body}
      <script>
        for (const e of document.querySelectorAll('.s')) { e.scrollLeft = +(e.dataset.x || 0); e.scrollTop = +(e.dataset.y || 0); }
      </script>
    HTML
    Capybara.register_driver(:sim_scrolled) {|app| Capybara::Simulated::Driver.new(app, viewport: [500, 300]) }
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }, mode: :sim_scrolled)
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

  # The colour in the middle of each cell of 10px across and 20px down of the 60px by 40px at (`x`, `y`), a letter each.
  def cells(image, x, y)
    names = {[255, 255, 255] => '.', [0, 0, 0] => '#', [255, 0, 0] => 'r', [0, 255, 0] => 'g', [0, 0, 255] => 'b'}
    [10, 30].map {|down|
      [5, 15, 25, 35, 45, 55].map {|across| names.fetch(image[x + across, y + down].first(3), '?') }.join
    }
  end

  # (Lines of 1, 2, 3 and 4 blocks, 12px each, scrolled 20px down: the second and the third.)
  it 'moves the text right in a scroller, whatever box it is' do
    lines  = "█\n██\n███\n████"
    boxes  = {
      'text'            => "<div class=s data-y=20>#{lines}</div>",
      'an inline box'   => "<div class=s data-y=20><span>#{lines}</span></div>",
      'a ::before'      => %(<style>.b::before{content:"█\\a██\\a███\\a████"}</style><div class="s b" data-y=20></div>),
      'a list item'     => "<ol style='margin:0;padding:0;list-style:none'><li class=s data-y=20>#{lines}</li></ol>",
      'a flex item'     => "<div class=s data-y=20 style='display:flex'>#{lines}</div>",
      'a stacking one'  => "<div class=s data-y=20 style='opacity:.999;position:relative;z-index:1'>#{lines}</div>",
      'a textarea'      => "<textarea class=s data-y=20 style='color:#000'>\n#{lines}</textarea>",
      'display:contents' => "<div class=s data-y=20><div style='display:contents'>#{lines}</div></div>",
      'nested scrollers' => "<div class=s data-y=20>█\n<div class=s data-y=20>#{lines}</div></div>",
      'a frame'         => "<iframe style='border:0;width:60px;height:40px' srcdoc=\"<style>body{margin:0;font:20px/20px Liberation Mono;white-space:pre;overflow:hidden}</style>#{lines}<script>onload = () => scrollTo(0, 20)</script>\"></iframe>"
    }
    body  = boxes.values.each_with_index.map {|html, i| "<div class=c style='left:#{(i % 6) * 80}px;top:#{(i / 6) * 80}px'>#{html}</div>" }.join
    image = shot(visit(body))
    shown = boxes.keys.each_with_index.to_h {|name, i| [name, cells(image, (i % 6) * 80, (i / 6) * 80)] }
    expect(shown).to eq(boxes.keys.to_h {|name| [name, %w[##.... ####..]] })
  end

  it 'moves it across, from either side' do
    image = shot(visit(<<~HTML))
      <div class=c><div class=s data-x=20>█ █ █ █ █</div></div>
      <div class=c style="left:80px"><div class=s dir=rtl data-x=-20>█ █ █ █ █</div></div>
      <div class=c style="left:160px"><input class=s data-x=24 value="█ █ █ █ █"></div>
      <div class=c style="left:240px"><div class=s data-x=-20 style="writing-mode:vertical-rl">█\n██\n███\n████\n█████</div></div>
    HTML
    expect(cells(image, 0, 0)).to eq(%w[##.#.# ......])
    expect(cells(image, 80, 0)).to eq(%w[#.#.## ......])
    expect(cells(image, 160, 0)).to eq(%w[#.##.# #.##.#])
    expect(cells(image, 240, 0)).to eq(%w[###### ####..])
  end

  # (A `::first-line`'s background, an underline and a shadow with the text they are of; what is stuck, and what is placed
  # against a box around the scroller, where they are.)
  it 'moves what is drawn round a text with it, and nothing that does not scroll' do
    image = shot(visit(<<~HTML))
      <style>.f::first-line{background:red}</style>
      <div class=c><div class="s f" data-y=10 style="color:transparent">█\n█\n█</div></div>
      <div class=c style="left:80px"><div class=s data-y=20 style="color:transparent;text-shadow:20px 0 red">█\n█\n\n█</div></div>
      <div class=c style="left:160px"><div class=s data-y=60 style="color:transparent">█\n█<div style="position:sticky;top:0;height:20px;background:blue"></div>\n\n█</div></div>
      <div class=c style="left:240px"><div class=s data-y=20>█\n██\n███<div style="position:absolute;top:0;left:40px;width:20px;height:20px;background:blue"></div></div></div>
    HTML
    expect(image[5, 5].first(3)).to eq([255, 0, 0])
    expect(image[5, 15].first(3)).to eq([255, 255, 255])
    expect(cells(image, 80, 0)).to eq(%w[..r... ......])
    expect(cells(image, 160, 0)).to eq(%w[bbbbbb ......])
    expect(cells(image, 240, 0)).to eq(%w[##..bb ####..])
  end

  # (CSS Backgrounds 3 §2.5: the scrollable overflow area is what such a background is placed in, and its box's borders are
  # not over it. An `overflow: clip` box scrolls nothing.)
  it 'scrolls a `local` background with what is in the box, inside its borders' do
    image = shot(visit(<<~HTML))
      <style>i{display:block;height:80px;width:100px} .b{border:10px solid transparent;width:40px;height:20px}</style>
      <div class=c><div class=s data-y=20 style="background:linear-gradient(red,red) local no-repeat 0 40px/20px 20px,linear-gradient(blue,blue) no-repeat 40px 20px/20px 20px"><i></i></div></div>
      <div class=c style="left:80px"><div class=s data-y=80 style="background:linear-gradient(red,red) local no-repeat right bottom/20px 20px"><i></i></div></div>
      <div class=c style="left:160px"><div class=s data-y=80 data-x=40 style="background:linear-gradient(red,red) local no-repeat right bottom/20px 20px"><i></i></div></div>
      <div class=c style="left:240px"><div class="s b" style="background:lime local"><i></i></div></div>
      <div class=c style="left:320px"><div class="b" style="background:lime local"></div></div>
      <div class=c style="left:400px"><div class="b" style="overflow:clip;background:lime local"><i></i></div></div>
      <div class=c style="top:80px"><div class=s data-y=20 style="padding:20px;width:20px;height:0;background:linear-gradient(red,red) local;background-clip:content-box"><i style="width:20px"></i></div></div>
      <div class=c style="top:80px;left:80px"><div class=s dir=rtl data-x=-20 style="background:linear-gradient(red,red) local no-repeat 20px 0/20px 20px"><i></i></div></div>
    HTML
    expect(cells(image, 0, 0)).to eq(%w[...... rr..bb])
    expect(cells(image, 80, 0)).to eq(%w[...... ......])
    expect(cells(image, 160, 0)).to eq(%w[...... ....rr])
    expect(cells(image, 240, 0)).to eq(%w[.gggg. ......])
    expect(cells(image, 320, 0)).to eq(%w[gggggg gggggg])
    expect(cells(image, 400, 0)).to eq(%w[gggggg gggggg])
    expect(cells(image, 0, 80)).to eq(%w[..rr.. ..rr..])
    expect(cells(image, 80, 80)).to eq(%w[rr.... ......])
  end

  # (Beside or under a scroller: what of its lines is scrolled out of it is on none of the lines around it.)
  it 'puts a caret from a point on the lines that show' do
    session = visit(<<~HTML)
      <div id=out style="width:200px">top<div class=s data-y=20 style="width:100px">aaaa\nbbbb\ncccc\ndddd</div>end</div>
    HTML
    at = session.evaluate_script(<<~JS)
      [[100, 10], [150, 10], [150, 30], [150, 50], [100, 70], [150, 90]].map(([x, y]) => {
        const {offsetNode, offset} = document.caretPositionFromPoint(x, y);
        return offsetNode.data ? offsetNode.data.slice(0, 3) + offset : offsetNode.nodeName;
      })
    JS
    expect(at).to eq(["top3", "top3", "aaa9", "aaa14", "end3", "end3"])
  end
end
