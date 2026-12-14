# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# Size containment (CSS Containment 2 §3.1, CSS Containment 3 §4.1): `contain: size` / `inline-size`, a
# `container-type` and a skipped `content-visibility: hidden` box take no size of their contents. Every figure is
# Chrome's and Firefox's of the same markup, to a pixel (`expect_boxes`).
RSpec.describe 'size containment' do
  it 'sizes a block as if it were empty, or by its `contain-intrinsic-size`' do
    expect_boxes(
      '<div class="m" style="contain:size"><div class="m">a</div></div><div class="m">after</div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22], [0, 0, 300, 22]],
      '<div class="m" style="contain:size;height:40px"><div class="m" style="height:50%">a</div></div>' =>
        [[0, 0, 300, 40], [0, 0, 300, 20]],
      '<div class="m" style="contain:size;contain-intrinsic-size:80px 50px"><div class="m" style="height:50%">a</div></div><div class="m">after</div>' =>
        [[0, 0, 300, 50], [0, 0, 300, 22], [0, 50, 300, 22]],
      '<div class="m" style="contain:size;contain-intrinsic-size:80px 50px;min-height:70px"><div class="m" style="height:50%">a</div></div>' =>
        [[0, 0, 300, 70], [0, 0, 300, 22]],
      '<div class="m" style="container-type:size"><div class="m">a</div></div><div class="m">after</div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22], [0, 0, 300, 22]],
      '<div class="m" style="container-type:inline-size"><p class="m" style="margin:10px 0">a</p></div><div class="m">after</div>' =>
        [[0, 0, 300, 42], [0, 10, 300, 22], [0, 42, 300, 22]],
      '<div class="m" style="contain:size;contain-intrinsic-height:auto 40px">a</div>' =>
        [[0, 0, 300, 40]],
      '<div class="m" style="contain:size;contain-intrinsic-block-size:40px;box-sizing:border-box;padding:5px;border:1px solid">a</div>' =>
        [[0, 0, 300, 52]],
      '<div class="m" style="content-visibility:hidden;contain-intrinsic-size:80px 50px"><div>a</div></div><div class="m">after</div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 22]],
      '<div class="m" style="contain:size;aspect-ratio:2;width:100px"><div class="m">a</div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 22]],
      '<div class="m" style="contain:size;overflow:auto;contain-intrinsic-height:10px"><div class="m">a</div></div>' =>
        [[0, 0, 300, 10], [0, 0, 300, 22]],
      '<div class="m" style="contain:inline-size"><p class="m" style="margin:10px 0">a</p></div><div class="m">after</div>' =>
        [[0, 10, 300, 22], [0, 10, 300, 22], [0, 42, 300, 22]],
      '<div class="m" style="container-type:size;aspect-ratio:2"><div class="m">a</div></div>' =>
        [[0, 0, 300, 150], [0, 0, 300, 22]]
    )
  end

  it 'contains a flex or grid container, and an item of one' do
    expect_boxes(
      '<div style="display:flex"><div class="m" style="container-type:inline-size"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 0, 22], [0, 0, 29, 22]],
      '<div style="display:flex"><div class="m" style="container-type:inline-size;flex:1"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 271, 22], [0, 0, 271, 22], [271, 0, 29, 22]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="container-type:inline-size"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 300, 22], [0, 0, 300, 22], [0, 22, 300, 22]],
      '<div style="display:flex;flex-direction:column"><div class="m" style="container-type:size"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22], [0, 0, 300, 22]],
      '<div style="display:grid;grid-template-columns:auto auto"><div class="m" style="container-type:inline-size"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 136, 22], [0, 0, 136, 22], [136, 0, 164, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="container-type:inline-size"><div class="m">a</div></div><div class="m">bbb</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 0, 22], [0, 0, 300, 22]],
      '<div class="m" style="display:flex;container-type:size;align-items:center"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, -11, 10, 22]],
      '<div class="m" style="display:flex;container-type:size;contain-intrinsic-height:60px;align-items:center"><div class="m">a</div></div>' =>
        [[0, 0, 300, 60], [0, 19, 10, 22]],
      '<div class="m" style="display:grid;container-type:size;contain-intrinsic-height:60px;align-items:center"><div class="m">a</div></div>' =>
        [[0, 0, 300, 60], [0, 19, 300, 22]],
      '<div class="m" style="display:grid;contain:size;contain-intrinsic-height:60px;grid-template-rows:1fr auto"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 38], [0, 38, 300, 22]],
      '<div class="m" style="display:flex;contain:size;contain-intrinsic-size:80px 60px"><div class="m" style="height:50%;width:20px"></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 20, 0]],
      '<div class="m" style="display:grid;contain:size;contain-intrinsic-size:80px 60px"><div class="m" style="height:50%;width:20px"></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 20, 30]],
      '<div style="display:grid"><div class="m" style="container-type:inline-size">abc</div></div>' =>
        [[0, 0, 300, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="container-type:inline-size">abc</div><div class="m">d</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 300, 22]]
    )
  end

  # The height containment gives a flex container is the room its lines share, and no definite one: a percentage, a flexed
  # item's contents and the width a ratio makes of a stretched item's height find none in it.
  it 'gives a flex container no definite height by it' do
    expect_boxes(
      '<div style="display:flex;flex-direction:column;contain:size"><div class="m" style="display:flex"><div style="width:70px;height:70px"></div><canvas class="m" width="20" height="60"></canvas></div></div>' =>
        [[0, 0, 300, 70], [70, 0, 20, 70]],
      '<div style="display:flex;flex-direction:column;contain:size;align-items:start"><div class="m" style="display:flex"><div class="m" style="height:60px;width:20px"></div><div class="m" style="aspect-ratio:1">x</div></div></div>' =>
        [[0, 0, 30, 60], [0, 0, 20, 60], [20, 0, 10, 60]],
      '<div style="display:flex;flex-direction:column;container-type:size"><div class="m" style="display:flex;flex-direction:column;row-gap:20%"><b class="m">a</b><b class="m">b</b></div></div>' =>
        [[0, 0, 300, 44], [0, 0, 300, 22], [0, 22, 300, 22]],
      '<div style="display:flex;flex-direction:column;container-type:size"><div class="m" style="display:flex;flex:1"><div class="m" style="height:50%">x</div></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 10, 22]],
      '<div style="display:flex;flex-direction:column;contain:size;contain-intrinsic-height:90px"><div class="m" style="flex:0 0 50%;width:9px">x</div></div>' =>
        [[0, 0, 9, 22]],
      '<div style="display:flex;contain:size;contain-intrinsic-height:90px"><canvas class="m" width="20" height="60"></canvas></div>' =>
        [[0, 0, 20, 90]],
      '<div style="display:flex;flex-wrap:wrap;row-gap:10%;contain:size;contain-intrinsic-height:90px;width:30px"><div class="m" style="width:30px">x</div><div class="m" style="width:30px">x</div></div>' =>
        [[0, 0, 30, 45], [0, 45, 30, 45]],
      # (…where the one it declares is, and one that is its inline size)
      '<div style="display:flex;flex-direction:column;contain:size;height:30px"><div class="m" style="display:flex"><div style="width:70px;height:70px"></div><canvas class="m" width="20" height="60"></canvas></div></div>' =>
        [[0, 0, 300, 70], [70, 0, 23, 70]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex;flex-direction:column;contain:size;contain-intrinsic-size:60px 70px"><canvas class="m" width="20" height="40"></canvas></div>' =>
        [[0, 0, 60, 70], [0, 0, 35, 70]],
      '<div class="m" style="writing-mode:vertical-lr;display:flex;contain:size;contain-intrinsic-size:60px 70px"><div class="m" style="flex:0 0 50%">z</div></div>' =>
        [[0, 0, 60, 70], [0, 0, 60, 35]]
    )
  end

  it 'shrinks a contained box to fit nothing' do
    expect_boxes(
      '<div class="m" style="contain:size;contain-intrinsic-size:80px 50px;float:left"><div class="m">a</div></div>' =>
        [[0, 0, 80, 50], [0, 0, 80, 22]],
      '<div class="m" style="contain:size;float:left"><div class="m">a</div></div>' =>
        [[0, 0, 0, 0], [0, 0, 0, 22]],
      '<div class="m" style="contain:inline-size;float:left"><div class="m">a</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 0, 22]],
      '<div class="m" style="contain:inline-size;float:left;contain-intrinsic-width:50px;padding:3px"><div class="m">a b c d e f g h</div></div>' =>
        [[0, 0, 56, 72], [3, 3, 50, 66]],
      '<div class="m" style="container-type:inline-size;float:left"><div class="m">a</div></div>' =>
        [[0, 0, 0, 22], [0, 0, 0, 22]],
      '<div class="m" style="container-type:size;float:left;contain-intrinsic-size:30px 20px"><div class="m">a</div></div>' =>
        [[0, 0, 30, 20], [0, 0, 30, 22]],
      '<div class="m" style="display:inline-block;contain:size;contain-intrinsic-size:30px 20px">a</div>x' =>
        [[0, 0, 30, 20]],
      '<div class="m" style="display:inline-block;container-type:inline-size">a</div>x' =>
        [[0, 0, 0, 22]],
      '<div class="m" style="display:inline-flex;container-type:inline-size"><div class="m">a</div></div>x' =>
        [[0, 0, 0, 22], [0, 0, 10, 22]],
      '<div style="position:relative;height:50px"><div class="m" style="position:absolute;container-type:inline-size">abc</div></div>' =>
        [[0, 0, 0, 22]],
      '<div style="position:relative;height:50px"><div class="m" style="position:absolute;container-type:size;contain-intrinsic-size:20px 10px">abc</div></div>' =>
        [[0, 0, 20, 10]],
      '<div class="m" style="display:inline-block;container-type:inline-size">abc</div>x' =>
        [[0, 0, 0, 22]],
      '<div class="m" style="display:inline-block;container-type:inline-size;width:100%">abc</div>x' =>
        [[0, 0, 300, 22]],
      '<div style="position:relative"><div class="m" style="position:absolute;container-type:inline-size">abc</div></div>' =>
        [[0, 0, 0, 22]]
    )
  end

  it 'leaves an inline box and a table the size of their contents, and contains a box in a cell' do
    expect_boxes(
      '<span class="m" style="contain:size">a</span>x' =>
        [[0, 0, 10, 22]],
      '<table class="m" style="contain:size"><tr><td class="m">a</table>' =>
        [[0, 0, 16, 28], [2, 2, 12, 24]],
      '<span class="m" style="container-type:inline-size">abc</span>' =>
        [[0, 0, 29, 22]],
      '<table class="m" style="container-type:inline-size"><tr><td class="m">abc</table>' =>
        [[0, 0, 35, 28], [2, 2, 31, 24]],
      '<table><tr><td class="m" style="container-type:inline-size">abc</table>' =>
        [[2, 2, 31, 24]],
      '<table><tr><td class="m"><div class="m" style="container-type:inline-size">abc</div></table>' =>
        [[2, 2, 2, 24], [3, 3, 0, 22]]
    )
  end

  it 'leaves a control its own size, and gives a replaced element and a label none of theirs' do
    picture = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='40' height='20'/>"
    expect_boxes(
      '<canvas class="m" width=40 height=20 style="contain:inline-size"></canvas>' =>
        [[0, 17, 0, 0]],
      '<canvas class="m" width=40 height=20 style="container-type:inline-size"></canvas>' =>
        [[0, 17, 0, 0]],
      '<canvas class="m" width=40 height=20 style="container-type:size"></canvas>' =>
        [[0, 17, 0, 0]],
      '<canvas class="m" width=40 height=20 style="contain:inline-size;width:80px"></canvas>' =>
        [[0, 0, 80, 40]],
      '<canvas class="m" width=40 height=20 style="contain:inline-size;contain-intrinsic-size:30px 7px"></canvas>' =>
        [[0, 2, 30, 15]],
      '<canvas class="m" style="contain:inline-size;width:50px"></canvas>' =>
        [[0, 0, 50, 150]],
      '<svg class="m" viewBox="0 0 40 20" style="contain:inline-size"></svg>' =>
        [[0, 0, 0, 150]],
      %(<img class="m" style="contain:inline-size;width:50px" src="#{picture}">) =>
        [[0, 0, 50, 20]],
      %(<img class="m" style="contain:inline-size;contain-intrinsic-width:30px" src="#{picture}">) =>
        [[0, 0, 30, 20]],
      %(<img class="m" style="contain:inline-size;width:50px;aspect-ratio:2" src="#{picture}">) =>
        [[0, 0, 50, 25]],
      %(<img class="m" style="contain:size" src="#{picture}">) =>
        [[0, 17, 0, 0]]
    )
    # (…its chrome Chrome's, where Firefox draws its own)
    expect_boxes(
      '<select class="m" style="contain:size"><option>some option</option></select>' =>
        [[0, 3, 22, 19]],
      '<select class="m" style="contain:size;contain-intrinsic-size:50px 30px"><option>some option</option></select>' =>
        [[0, 0, 52, 32]],
      '<select class="m" size="4" style="contain:inline-size"><option>some option</option></select>' =>
        [[0, 0, 2, 70]],
      '<input type="submit" class="m" style="contain:inline-size">' =>
        [[0, 2, 16, 21]],
      '<button class="m" style="display:inline;contain:inline-size">a button</button>' =>
        [[0, 0, 16, 36]]
    )
  end

  # An axis a picture's ratio would have sized has the default object size's.
  it 'gives a picture no ratio' do
    expect_boxes(
      '<svg class="m" width="40" viewBox="0 0 20 10" style="contain:inline-size"></svg>' =>
        [[0, 0, 40, 150]],
      '<svg class="m" height="40" viewBox="0 0 20 10" style="contain:inline-size"></svg>' =>
        [[0, 0, 0, 40]]
    )
  end

  # A `contain-intrinsic-size` is any contained control's size — Firefox leaves these their own — but one the UA style
  # gives a width and a height: a colour well, a progress bar.
  it 'sizes a control by its `contain-intrinsic-size`' do
    expect_boxes(
      '<input class="m" style="contain:size;contain-intrinsic-size:30px 12px">' =>
        [[0, 4, 38, 18]],
      '<input class="m" style="contain:inline-size;contain-intrinsic-width:30px">' =>
        [[0, 2, 38, 21]],
      '<textarea class="m" style="contain:size;contain-intrinsic-size:30px 12px"></textarea>' =>
        [[0, 0, 36, 18]],
      '<input type="checkbox" class="m" style="contain:size;contain-intrinsic-size:30px 12px">' =>
        [[4, 5, 30, 12]],
      '<input type="color" class="m" style="contain:size;contain-intrinsic-size:30px 12px">' =>
        [[0, 0, 50, 27]],
      '<progress class="m" style="vertical-align:top;contain:size;contain-intrinsic-size:30px 12px"></progress>' =>
        [[0, 0, 160, 16]]
    )
  end

  # (CSS Contain 2 §4: `content-visibility: hidden` gives size containment, and contents laid out as the container says. Chrome and
  # Firefox.)
  it 'lays out what a box skips in that box, whatever lays it out' do
    expect_boxes(
      '<div class="m" style="display:flex;content-visibility:hidden"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;content-visibility:hidden"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 10, 0]],
      '<div class="m" style="display:flex;content-visibility:hidden;height:30px"><div class="m">a</div></div>' =>
        [[0, 0, 300, 30], [0, 0, 10, 30]],
      '<div class="m" style="display:flex;content-visibility:hidden;height:30px"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 30], [0, 0, 10, 30]],
      '<div class="m" style="display:flex;content-visibility:hidden;contain-intrinsic-height:30px"><div class="m">a</div></div>' =>
        [[0, 0, 300, 30], [0, 0, 10, 30]],
      '<div class="m" style="display:flex;content-visibility:hidden;contain-intrinsic-height:30px"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 30], [0, 0, 20, 30]],
      '<div class="m" style="display:flex;contain:size;contain-intrinsic-height:30px"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 30], [0, 0, 20, 30]],
      '<div class="m" style="display:flex;contain:size"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;contain:size layout"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;contain:strict"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;contain:strict"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 10, 0]],
      '<div class="m" style="display:flex;overflow:clip;contain:size"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;overflow:hidden;max-height:0"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 0]],
      '<div class="m" style="display:flex;overflow:hidden;height:0"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 0, 0]],
      '<div class="m" style="content-visibility:hidden"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 60]],
      '<div class="m" style="content-visibility:hidden"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22]],
      '<div class="m" style="display:grid;content-visibility:hidden"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 20, 60]],
      '<div class="m" style="display:grid;content-visibility:hidden"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22]],
      '<div class="m" style="display:flex;flex-direction:column;content-visibility:hidden"><canvas class="m" width=20 height=60></canvas></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 900]],
      '<div class="m" style="display:flex;flex-direction:column;content-visibility:hidden"><div class="m">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22]],
      '<div class="m" style="content-visibility:hidden;margin:5px"><div class="m" style="margin:7px">a</div></div>' =>
        [[5, 5, 290, 0], [12, 12, 276, 22]],
      '<div class="m" style="content-visibility:hidden;float:left"><div class="m">a</div></div>' =>
        [[0, 0, 0, 0], [0, 0, 0, 22]],
      '<div class="m" style="content-visibility:hidden;display:inline-block">a</div><span class="m">b</span>' =>
        [[0, 17, 0, 0], [0, 0, 10, 22]],
      '<div class="m" style="content-visibility:hidden;display:inline-flex"><div class="m">a</div></div><span class="m">b</span>' =>
        [[0, 17, 0, 0], [0, 17, 10, 0], [0, 0, 10, 22]],
      '<div class="m" style="content-visibility:hidden;min-height:10px;padding:2px"><div class="m" style="height:50%">a</div></div>' =>
        [[0, 0, 300, 14], [2, 2, 296, 22]],
      '<div class="m" style="content-visibility:hidden;height:40px"><div class="m" style="height:50%">a</div></div>' =>
        [[0, 0, 300, 40], [0, 0, 300, 20]],
      '<div class="m" style="content-visibility:hidden"><div class="m" style="float:left">a</div><div class="m">b</div></div><div class="m">c</div>' =>
        [[0, 0, 300, 0], [0, 0, 10, 22], [0, 0, 300, 22], [0, 0, 300, 22]],
      '<details class="m" open style="content-visibility:hidden"><summary class="m">s</summary><div class="m">a</div></details>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22], [0, 22, 300, 22]],
      '<details class="m" style="content-visibility:hidden"><summary class="m">s</summary><div class="m">a</div></details>' =>
        [[0, 0, 300, 0], [0, 0, 300, 22], [0, 22, 300, 22]],
      '<div class="m" style="content-visibility:hidden">a<b class="m">b</b></div>' =>
        [[0, 0, 300, 0], [10, 0, 10, 22]],
      '<div class="m" style="content-visibility:hidden;display:flex"><div class="m" style="position:absolute">a</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 10, 22]],
      '<div class="m" style="content-visibility:hidden;aspect-ratio:2;width:40px"><div class="m">a</div></div>' =>
        [[0, 0, 40, 20], [0, 0, 40, 22]],
      '<div class="m" style="content-visibility:hidden;display:grid;grid-template-columns:30px 1fr;height:50px"><div class="m">a</div><div class="m">a</div></div>' =>
        [[0, 0, 300, 50], [0, 0, 30, 50], [30, 0, 270, 50]]
    )
  end
end
