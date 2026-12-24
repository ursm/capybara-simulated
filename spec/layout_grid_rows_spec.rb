# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# The rows of a grid (CSS Grid 2 §7, §8, §12), sized by the algorithm that sizes its columns. Every figure is Chrome's and
# Firefox's of the same markup, to a pixel (`expect_boxes`).
RSpec.describe 'grid rows' do
  it 'keeps an app shell: a header row and a pane in the rest, which scrolls' do
    expect_boxes(
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">head</div><div class="m" style="height:100%;overflow:auto"><div class="m" style="height:500px">x</div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 178], [0, 22, 300, 500]],
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">head</div><div class="m" style="overflow:auto"><div class="m" style="height:500px">x</div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 178], [0, 22, 300, 500]],
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">head</div><div class="m"><div class="m" style="height:100%;overflow:auto"><div style="height:500px">x</div></div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 500], [0, 22, 300, 500]],
      '<div style="display:grid;grid-template-rows:auto minmax(0,1fr);height:200px"><div class="m">head</div><div class="m"><div class="m" style="height:100%;overflow:auto"><div style="height:500px">x</div></div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 178], [0, 22, 300, 178]],
      '<div style="display:grid;grid-template-rows:auto 1fr auto;min-height:200px"><div class="m">head</div><div class="m">main</div><div class="m">foot</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 156], [0, 178, 300, 22]],
      '<div style="display:grid;grid-template-rows:auto 1fr auto;height:200px"><div class="m">head</div><div class="m">main</div><div class="m">foot</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 156], [0, 178, 300, 22]],
      '<div style="display:grid;grid-template-rows:50px 1fr;grid-template-columns:80px 1fr;height:200px"><div class="m" style="grid-column:1/-1">head</div><div class="m" style="overflow:auto"><div style="height:400px"></div></div><div class="m" style="overflow:auto;height:100%"><div class="m" style="height:900px"></div></div></div>' =>
        [[0, 0, 300, 50], [0, 50, 80, 150], [80, 50, 220, 150], [80, 50, 220, 900]],
      %(<div style="display:grid;grid-template-areas:'h h' 's m';grid-template-rows:30px 1fr;grid-template-columns:80px 1fr;height:200px"><div class="m" style="grid-area:m">main</div><div class="m" style="grid-area:h">head</div><div class="m" style="grid-area:s">side</div></div>) =>
        [[80, 30, 220, 170], [0, 0, 300, 30], [0, 30, 80, 170]],
      %(<div style="display:grid;grid-template:'h h' auto 'm s' 1fr / 1fr 70px;height:150px;gap:5px"><div class="m" style="grid-area:s">side</div><div class="m" style="grid-area:m">main</div><div class="m" style="grid-area:h">head</div></div>) =>
        [[230, 27, 70, 123], [0, 27, 225, 123], [0, 0, 300, 22]],
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">head</div><div class="m" style="display:flex;flex-direction:column;height:100%"><div class="m" style="flex:1;overflow:auto;min-height:0"><div style="height:500px">x</div></div><div class="m">foot</div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 522], [0, 22, 300, 500], [0, 522, 300, 22]],
      '<div style="display:grid;height:200px"><div class="m" style="height:100%;overflow:auto"><div class="m" style="height:500px">x</div></div></div>' =>
        [[0, 0, 300, 200], [0, 0, 300, 500]],
      '<div style="display:grid;height:200px;grid-template-rows:1fr"><div class="m" style="min-height:100%">x</div></div>' =>
        [[0, 0, 300, 200]]
    )
  end

  it 'gives a picture of a percentage height in an item the row the item is in, not the grid' do
    expect_boxes(
      '<div style="display:grid;height:200px;grid-template-rows:50px;width:400px"><div class="m" style="display:flex;height:100%"><svg class="m" viewBox="0 0 100 50" width=100 height=50 style="height:100%;width:auto"></svg></div></div>' =>
        [[0, 0, 400, 50], [0, 0, 100, 50]],
      '<div style="display:grid;height:200px;grid-template-columns:auto 1fr;grid-template-rows:50px 1fr"><div class="m" style="display:flex;height:100%"><svg class="m" width=100 height=50 viewBox="0 0 100 50" style="height:100%;width:auto"></svg></div><div class="m">x</div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 50], [100, 0, 200, 50]],
      '<div style="display:grid;height:200px;align-content:start;grid-template-columns:auto 1fr"><div class="m" style="display:flex;height:100%"><svg class="m" width=100 height=50 viewBox="0 0 100 50" style="max-height:100%;width:auto"></svg></div><div class="m">x</div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 50], [100, 0, 200, 50]],
      '<div style="display:grid;height:200px;grid-template-rows:auto 1fr;grid-template-columns:auto 1fr"><div class="m" style="display:flex;height:100%"><svg class="m" width=100 height=50 viewBox="0 0 100 50" style="height:100%;width:auto"></svg></div><div class="m">x</div><div class="m">y</div></div>' =>
        [[0, 0, 100, 50], [0, 0, 100, 50], [100, 0, 200, 50], [0, 50, 100, 150]]
    )
  end

  it 'sizes an item of no content and an aspect ratio by its row' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="aspect-ratio:1"></div><div class="m">text</div></div>' =>
        [[0, 0, 22, 22], [22, 0, 278, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr;align-items:center"><div class="m" style="aspect-ratio:1"></div><div class="m">text</div></div>' =>
        [[0, 11, 0, 0], [0, 0, 300, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr;align-items:stretch"><div class="m" style="aspect-ratio:1"></div><div class="m">text<br>b</div></div>' =>
        [[0, 0, 44, 44], [44, 0, 256, 44]],
      '<div style="display:grid;grid-template-columns:auto 1fr;grid-template-rows:40px"><div class="m" style="aspect-ratio:1"></div><div class="m">text<br>b</div></div>' =>
        [[0, 0, 40, 40], [40, 0, 260, 40]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="aspect-ratio:1">i</div><div class="m">text<br>b<br>c</div></div>' =>
        [[0, 0, 66, 66], [66, 0, 234, 66]],
      '<div style="display:grid;grid-template-columns:auto auto"><div class="m" style="height:100%;aspect-ratio:1"></div><div class="m">text<br>b<br>c</div></div>' =>
        [[0, 0, 196, 196], [196, 0, 104, 196]]
    )
  end

  # …its percentage height no one's before that, the grid's neither.
  it 'asks a column for no more than the row of an item of a percentage height and an aspect ratio' do
    expect_boxes(
      '<div class="m" style="display:grid;height:150px;grid-template:1fr auto / max-content"><div class="m" style="height:100%;aspect-ratio:1">a</div><div class="m">b b cccc</div></div>' =>
        [[0, 0, 300, 150], [0, 0, 128, 128], [0, 128, 128, 22]]
    )
  end

  it 'lays an item of a percentage height out again in a row that has one once the grid is stretched' do
    expect_boxes(
      '<div style="display:flex"><div style="display:grid;width:20px;grid-template-rows:50% 50%"><canvas class="m" width="20" height="10" style="height:100%"></canvas><div class="m" style="height:120px">b</div></div></div>' =>
        [[0, 0, 130, 65], [0, 65, 130, 120]],
      '<div style="display:grid;grid-template-columns:20px 1fr"><div style="display:grid;grid-template-rows:50% 50%"><canvas class="m" width="20" height="10" style="height:100%"></canvas><div class="m">b</div></div></div>' =>
        [[0, 0, 32, 16], [0, 16, 32, 16]]
    )
  end

  it 'is as wide as an item of a percentage height is in the row a definite height gives it' do
    expect_boxes(
      '<div class="m" style="float:left;display:grid;height:60px"><canvas class="m" width="20" height="10" style="height:100%"></canvas></div>' =>
        [[0, 0, 120, 60], [0, 0, 120, 60]],
      '<div style="display:flex;justify-content:space-between"><a class="m" style="display:grid;height:40px;grid-template-columns:auto auto"><canvas class="m" width="20" height="10" style="height:100%"></canvas><b class="m">Brand</b></a><div>menu</div></div>' =>
        [[0, 0, 128, 40], [0, 0, 80, 40], [80, 0, 48, 40]],
      '<div class="m" style="float:left;display:grid;height:60px;grid-template-rows:20px 1fr"><canvas class="m" width="20" height="10" style="height:100%"></canvas><canvas class="m" width="20" height="10" style="height:100%"></canvas></div>' =>
        [[0, 0, 80, 60], [0, 0, 40, 20], [0, 20, 80, 40]]
    )
  end

  it 'sizes the rows of a template and the implicit ones' do
    expect_boxes(
      '<div style="display:grid;grid-template-rows:30px 50px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 50], [0, 80, 300, 22]],
      '<div style="display:grid;grid-template-rows:30px 50px;gap:7px"><div class="m">a</div></div>' =>
        [[0, 0, 300, 30]],
      '<div style="display:grid;grid-template-rows:30px 50px" class="m"></div>' =>
        [[0, 0, 300, 80]],
      '<div style="display:grid;grid-template-rows:25% 50%;height:200px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 100], [0, 150, 300, 50]],
      '<div style="display:grid;grid-template-rows:25% 50%"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 17], [0, 17, 300, 33], [0, 50, 300, 22]],
      '<div style="display:grid;grid-template-rows:25% 50%;min-height:200px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 100], [0, 150, 300, 50]],
      '<div style="display:grid;grid-template-rows:calc(25% + 10px) 50%;height:200px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 60], [0, 60, 300, 100], [0, 160, 300, 40]],
      '<div style="display:grid;grid-template-rows:min(50%,60px) 1fr;height:200px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 60], [0, 60, 300, 140]],
      '<div style="display:grid;grid-template-rows:auto auto;height:200px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 89], [0, 89, 300, 111]],
      '<div style="display:grid;grid-template-rows:auto auto;height:200px;align-content:start"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 44]],
      '<div style="display:grid;grid-template-rows:auto auto;height:200px;align-content:space-between"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 22], [0, 156, 300, 44]],
      '<div style="display:grid;grid-template-rows:30px 30px;height:200px;align-content:space-evenly"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 47, 300, 30], [0, 123, 300, 30]],
      '<div style="display:grid;grid-template-rows:30px 30px;height:200px;align-content:space-around;gap:5px"><div class="m" style="grid-row:1/3">a</div><div class="m">b</div></div>' =>
        [[0, 18, 300, 101], [0, 160, 300, 22]],
      '<div style="display:grid;grid-template-rows:30px 30px;height:200px;align-content:center"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 70, 300, 30], [0, 100, 300, 30]],
      '<div style="display:grid;grid-template-rows:30px 30px;height:200px;align-content:end"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 140, 300, 30], [0, 170, 300, 30]],
      '<div style="display:grid;grid-template-rows:min-content max-content;height:200px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 44]],
      '<div style="display:grid;grid-template-rows:minmax(40px,auto) minmax(10px,auto);height:200px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 98], [0, 98, 300, 102]],
      '<div style="display:grid;grid-template-rows:minmax(40px,80px) minmax(10px,60px);height:100px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 65], [0, 65, 300, 35]],
      '<div style="display:grid;grid-template-rows:minmax(40px,80px) minmax(10px,60px)"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 80], [0, 80, 300, 60]],
      '<div style="display:grid;grid-template-rows:minmax(auto,30px) 1fr;height:100px"><div class="m">a<br>b<br>c</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 70]],
      '<div style="display:grid;grid-template-rows:minmax(min-content,30px) 1fr;height:100px"><div class="m">a<br>b<br>c</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 66], [0, 66, 300, 44]],
      '<div style="display:grid;grid-template-rows:fit-content(30px) 1fr;height:100px"><div class="m">a<br>b<br>c</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 66], [0, 66, 300, 44]],
      '<div style="display:grid;grid-template-rows:fit-content(50px) 1fr;height:100px"><div class="m" style="overflow:auto">a<br>b<br>c</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 50]],
      '<div style="display:grid;grid-template-rows:1fr 2fr;height:150px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 100]],
      '<div style="display:grid;grid-template-rows:1fr 2fr"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 44]],
      '<div style="display:grid;grid-template-rows:1fr 2fr"><div class="m">a<br>a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 44], [0, 44, 300, 88]],
      '<div style="display:grid;grid-template-rows:1fr 2fr;min-height:200px"><div class="m">a<br>a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 67], [0, 67, 300, 133]],
      '<div style="display:grid;grid-template-rows:1fr 2fr;max-height:50px"><div class="m">a<br>a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 44], [0, 44, 300, 22]],
      '<div style="display:grid;grid-template-rows:minmax(0,1fr) minmax(0,2fr);max-height:50px"><div class="m">a<br>a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 17], [0, 17, 300, 33]],
      '<div style="display:grid;grid-template-rows:minmax(0,1fr) minmax(0,2fr)"><div class="m">a<br>a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 44], [0, 44, 300, 88]],
      '<div style="display:grid;grid-template-rows:0.5fr 0.25fr;height:100px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 25]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fill,30px);height:100px"><div class="m">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div><div class="m">e</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 30], [0, 60, 300, 30], [0, 90, 300, 22], [0, 112, 300, 22]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fill,30px);min-height:100px"><div class="m">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div><div class="m">e</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 30], [0, 60, 300, 30], [0, 90, 300, 30], [0, 120, 300, 22]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fill,30px);max-height:100px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 30]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fit,30px);height:200px;align-content:center;gap:4px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 68, 300, 30], [0, 102, 300, 30]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fill,30px) 40px;height:200px"><div class="m">a</div><div class="m" style="grid-row:-2">b</div></div>' =>
        [[0, 0, 300, 30], [0, 150, 300, 40]],
      '<div style="display:grid;grid-auto-rows:40px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 40], [0, 40, 300, 40]],
      '<div style="display:grid;grid-auto-rows:40px 20px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 300, 40], [0, 40, 300, 20], [0, 60, 300, 40]],
      '<div style="display:grid;grid-auto-rows:20%;height:200px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 40], [0, 40, 300, 40]],
      '<div style="display:grid;grid-auto-rows:1fr;height:200px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 100], [0, 100, 300, 100]],
      '<div style="display:grid;grid-auto-rows:1fr"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 44], [0, 44, 300, 44]],
      '<div style="display:grid;grid-auto-rows:minmax(30px,auto)"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 30], [0, 30, 300, 44]],
      '<div style="display:grid;grid-auto-rows:min-content;height:200px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 44]],
      '<div style="display:grid;grid-auto-rows:fit-content(30px);height:200px"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 44]],
      '<div style="display:grid;grid-auto-rows:0"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 0], [0, 0, 300, 0]],
      '<div style="display:grid;grid-template-rows:20px;grid-auto-rows:40px 60px"><div class="m">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 300, 20], [0, 20, 300, 40], [0, 60, 300, 60], [0, 120, 300, 40]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-auto-rows:40px 60px"><div class="m" style="grid-row:-4">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 150, 60], [150, 0, 150, 60], [0, 60, 150, 40], [150, 60, 150, 40]]
    )
  end

  it 'grows the rows, and the columns, an item spans by what it asks for over them' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="grid-row:span 2">a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 88], [150, 0, 150, 44], [150, 44, 150, 44]],
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="grid-row:span 2">a</div><div class="m">b</div><div class="m">c<br>c</div></div>' =>
        [[0, 0, 150, 66], [150, 0, 150, 22], [150, 22, 150, 44]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px"><div class="m" style="grid-row:1/4">a<br>a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 145, 132], [155, 0, 145, 37], [155, 47, 145, 37], [155, 95, 145, 37]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:auto 1fr"><div class="m" style="grid-row:1/3">a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 110], [150, 0, 150, 22], [150, 22, 150, 88]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:auto 1fr auto"><div class="m" style="grid-row:1/4">a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 150, 110], [150, 0, 150, 22], [150, 22, 150, 66], [150, 88, 150, 22]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:30px auto"><div class="m" style="grid-row:1/3">a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 110], [150, 0, 150, 30], [150, 30, 150, 80]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:min-content auto"><div class="m" style="grid-row:1/3">a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 110], [150, 0, 150, 55], [150, 55, 150, 55]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:minmax(10px,30px) auto"><div class="m" style="grid-row:1/3">a<br>a<br>a<br>a<br>a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 130], [150, 0, 150, 30], [150, 30, 150, 100]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;height:200px"><div class="m" style="grid-row:span 2;overflow:auto"><div style="height:400px"></div></div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 150, 200], [150, 0, 150, 100], [150, 100, 150, 100]],
      '<div style="display:grid;grid-template-columns:auto auto 1fr"><div class="m" style="grid-column:span 2">wide words here</div><div class="m">b</div><div class="m">c</div><div class="m">dd</div></div>' =>
        [[0, 0, 144, 22], [144, 0, 156, 22], [0, 22, 67, 22], [67, 22, 77, 22]],
      '<div style="display:grid;grid-template-columns:min-content auto 50px;width:250px"><div class="m" style="grid-column:1/4">wide words here and more of them</div><div class="m">b</div><div class="m">c</div><div class="m">dd</div></div>' =>
        [[0, 0, 250, 44], [0, 44, 10, 22], [10, 44, 190, 22], [200, 44, 50, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr;width:250px"><div class="m" style="grid-column:1/3">wide words here and more of them</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 250, 44], [0, 44, 10, 22], [10, 44, 240, 22]]
    )
  end

  it 'places items by line, name, span and flow' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:repeat(3,50px)"><div class="m" style="grid-row:2;grid-column:1">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div><div class="m">e</div></div>' =>
        [[0, 22, 50, 22], [0, 0, 50, 22], [50, 0, 50, 22], [100, 0, 50, 22], [50, 22, 50, 22]],
      '<div style="display:grid;grid-template-columns:repeat(3,50px);grid-auto-flow:dense"><div class="m" style="grid-column:span 2">a</div><div class="m" style="grid-column:span 2">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 100, 22], [0, 22, 100, 22], [100, 0, 50, 22], [100, 22, 50, 22]],
      '<div style="display:grid;grid-template-columns:repeat(3,50px)"><div class="m" style="grid-column:span 2">a</div><div class="m" style="grid-column:span 2">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 100, 22], [0, 22, 100, 22], [100, 22, 50, 22], [0, 44, 50, 22]],
      '<div style="display:grid;grid-template-rows:30px 30px;grid-auto-flow:column;grid-auto-columns:60px"><div class="m">a</div><div class="m">b</div><div class="m">c</div></div>' =>
        [[0, 0, 60, 30], [0, 30, 60, 30], [60, 0, 60, 30]],
      '<div style="display:grid;grid-auto-flow:column"><div class="m">a</div><div class="m">bb</div><div class="m">c</div></div>' =>
        [[0, 0, 97, 22], [97, 0, 106, 22], [203, 0, 97, 22]],
      '<div style="display:grid;grid-auto-flow:column;grid-auto-columns:1fr;gap:6px"><div class="m">a</div><div class="m">bb</div><div class="m">c</div></div>' =>
        [[0, 0, 96, 22], [102, 0, 96, 22], [204, 0, 96, 22]],
      '<div style="display:grid;grid-template-columns:50px 50px;grid-auto-columns:30px"><div class="m" style="grid-column:4">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[130, 0, 30, 22], [0, 22, 50, 22], [50, 22, 50, 22], [100, 22, 30, 22]],
      '<div style="display:grid;grid-template-columns:50px 50px;grid-auto-columns:30px"><div class="m" style="grid-column:-4">a</div><div class="m">b</div><div class="m">c</div><div class="m">d</div></div>' =>
        [[0, 0, 30, 22], [30, 0, 50, 22], [80, 0, 50, 22], [0, 22, 30, 22]],
      '<div style="display:grid;grid-template-columns:[a] 50px [b] 40px [c] 30px [d]"><div class="m" style="grid-column:b / d">a</div><div class="m" style="grid-column:c">b</div><div class="m" style="grid-column:a / span b">c</div></div>' =>
        [[50, 0, 70, 22], [90, 22, 30, 22], [0, 44, 50, 22]],
      '<div style="display:grid;grid-template-columns:repeat(3,[x] 30px [y] 20px)"><div class="m" style="grid-column:x 2 / y 3">a</div><div class="m" style="grid-column:x -1">b</div><div class="m" style="grid-column:x 5">c</div></div>' =>
        [[50, 0, 80, 22], [100, 22, 30, 22], [244, 22, 56, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fill,[x] 30px [y] 20px)"><div class="m" style="grid-column:x 2 / y 3">a</div><div class="m" style="grid-column:x -1">b</div></div>' =>
        [[50, 0, 80, 22], [250, 0, 30, 22]],
      '<div style="display:grid;grid-template-columns:[full-start] 20px [main-start] 1fr [main-end] 20px [full-end]"><div class="m" style="grid-column:main">a</div><div class="m" style="grid-column:full">b</div></div>' =>
        [[20, 0, 260, 22], [0, 22, 300, 22]],
      '<div style="display:grid;grid-template-columns:repeat(2,50px)"><div class="m" style="order:2">a</div><div class="m" style="order:1">b</div><div class="m">c</div></div>' =>
        [[0, 22, 50, 22], [50, 0, 50, 22], [0, 0, 50, 22]],
      '<div style="display:grid;grid-template-columns:repeat(2,50px);grid-template-rows:20px 20px"><div class="m" style="grid-area:1/1">a</div><div class="m" style="grid-area:1/1">b</div><div class="m">c</div></div>' =>
        [[0, 0, 50, 20], [0, 0, 50, 20], [50, 0, 50, 20]],
      '<div style="display:grid;grid-template-columns:repeat(4,30px)"><div class="m" style="grid-row:1;grid-column:span 2">a</div><div class="m" style="grid-row:1">b</div><div class="m" style="grid-row:1">c</div><div class="m" style="grid-row:1">d</div><div class="m">e</div></div>' =>
        [[0, 0, 60, 22], [60, 0, 30, 22], [90, 0, 30, 22], [120, 0, 180, 22], [0, 22, 30, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fit,40px);gap:5px;justify-content:center"><div class="m">a</div><div class="m" style="grid-column:4">b</div></div>' =>
        [[108, 0, 40, 22], [153, 0, 40, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(60px,1fr));gap:5px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 148, 22], [153, 0, 148, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(60px,1fr));gap:5px"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 71, 22], [76, 0, 71, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(60px,100px))"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 100, 22], [100, 0, 100, 22]],
      '<div style="display:grid;grid-template-columns:repeat(auto-fill,40px) 100px"><div class="m">a</div><div class="m">b</div><div class="m" style="grid-column:-2">c</div></div>' =>
        [[0, 0, 40, 22], [40, 0, 40, 22], [200, 0, 100, 22]]
    )
  end

  it 'aligns and stretches items in their rows, their percentages of them' do
    expect_boxes(
      '<div style="display:grid;grid-template-rows:60px;align-items:center"><div class="m">a</div></div>' =>
        [[0, 19, 300, 22]],
      '<div style="display:grid;grid-template-rows:60px;align-items:end"><div class="m">a</div></div>' =>
        [[0, 38, 300, 22]],
      '<div style="display:grid;grid-template-rows:60px"><div class="m" style="margin:auto 0">a</div></div>' =>
        [[0, 19, 300, 22]],
      '<div style="display:grid;grid-template-rows:60px"><div class="m" style="margin-top:auto">a</div></div>' =>
        [[0, 38, 300, 22]],
      '<div style="display:grid;grid-template-rows:10px"><div class="m">a<br>b</div></div>' =>
        [[0, 0, 300, 10]],
      '<div style="display:grid;grid-template-rows:10px"><div class="m" style="padding:10px">a<br>b</div></div>' =>
        [[0, 0, 300, 20]],
      '<div style="display:grid;grid-template-rows:60px"><div class="m" style="padding:5%;margin:3%">a</div></div>' =>
        [[9, 9, 282, 42]],
      '<div style="display:grid;grid-template-rows:60px 1fr;height:200px"><div class="m" style="height:50%">a</div><div class="m" style="height:50%">b</div></div>' =>
        [[0, 0, 300, 30], [0, 60, 300, 70]],
      '<div style="display:grid;height:200px"><div class="m" style="height:50%">a</div><div class="m" style="height:50%">b</div></div>' =>
        [[0, 0, 300, 50], [0, 100, 300, 50]],
      '<div style="display:grid"><div class="m" style="height:50%">a</div><div class="m" style="height:150%">b<br>b</div></div>' =>
        [[0, 0, 300, 11], [0, 22, 300, 66]],
      '<div style="display:grid"><div class="m"><div class="m" style="height:50%">a</div></div><div class="m"><div class="m" style="height:150%">b<br>b</div></div></div>' =>
        [[0, 0, 300, 22], [0, 0, 300, 11], [0, 22, 300, 44], [0, 22, 300, 66]],
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m"><div class="m" style="height:100%"></div></div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 150, 44], [0, 0, 150, 44], [150, 0, 150, 44]],
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="align-self:start"><div class="m" style="height:100%"></div></div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 150, 0], [0, 0, 150, 0], [150, 0, 150, 44]],
      '<div style="display:grid;grid-template-rows:60px"><div class="m" style="min-height:80px">a</div></div>' =>
        [[0, 0, 300, 80]],
      '<div style="display:grid;grid-template-rows:60px"><div class="m" style="max-height:30px">a</div></div>' =>
        [[0, 0, 300, 30]],
      '<div style="display:grid;grid-template-rows:1fr;height:50px"><div class="m" style="min-height:80px">a</div></div>' =>
        [[0, 0, 300, 80]],
      '<div style="display:grid;grid-template-rows:1fr;height:50px"><div class="m" style="min-height:0"><div style="height:90px"></div></div></div>' =>
        [[0, 0, 300, 50]],
      '<div style="display:grid;grid-template-rows:1fr;height:50px"><div class="m"><div style="height:90px"></div></div></div>' =>
        [[0, 0, 300, 90]],
      '<div style="display:grid;grid-template-rows:1fr;height:50px"><div class="m" style="overflow:hidden"><div style="height:90px"></div></div></div>' =>
        [[0, 0, 300, 50]],
      '<div style="display:grid;grid-template-rows:auto;height:50px"><div class="m" style="overflow:hidden"><div style="height:90px"></div></div></div>' =>
        [[0, 0, 300, 50]],
      '<div style="display:grid;grid-template-rows:auto"><div class="m" style="overflow:hidden"><div style="height:90px"></div></div></div>' =>
        [[0, 0, 300, 90]],
      '<div style="display:grid;grid-template-rows:60px"><svg class="m" width=20 height=10 viewBox="0 0 20 10" style="height:100%;width:auto"></svg></div>' =>
        [[0, 0, 120, 60]],
      '<div style="display:grid;grid-template-rows:60px"><svg class="m" width=20 height=10 viewBox="0 0 20 10" style="height:auto;width:auto;align-self:stretch"></svg></div>' =>
        [[0, 0, 120, 60]]
    )
  end

  it 'counts a scroll container as having no minimum of its own' do
    expect_boxes(
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="overflow:auto"><div style="width:400px">a</div></div><div class="m">b</div></div>' =>
        [[0, 0, 150, 22], [150, 0, 150, 22]],
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m"><div style="width:200px">a</div></div><div class="m">b</div></div>' =>
        [[0, 0, 200, 22], [200, 0, 100, 22]],
      '<div style="display:grid;grid-template-columns:1fr 1fr"><div class="m" style="min-width:0"><div style="width:200px">a</div></div><div class="m">b</div></div>' =>
        [[0, 0, 150, 22], [150, 0, 150, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr"><div class="m" style="overflow:auto"><div style="width:100px">a</div></div><div class="m">b</div></div>' =>
        [[0, 0, 100, 22], [100, 0, 200, 22]],
      '<div style="display:grid;grid-template-columns:auto 100px"><div class="m" style="width:50%">aaaa</div><div class="m">b</div></div>' =>
        [[0, 0, 100, 22], [200, 0, 100, 22]],
      '<div style="display:grid;grid-template-columns:auto auto;justify-content:start"><div class="m" style="width:50%">aaaa</div><div class="m">b</div></div>' =>
        [[0, 0, 19, 22], [38, 0, 10, 22]],
      '<div style="display:inline-grid;grid-template-columns:1fr 2fr" class="m"><div class="m">aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 115, 22], [0, 0, 38, 22], [38, 0, 77, 22]],
      '<div style="display:inline-grid;grid-template-columns:minmax(0,1fr) auto" class="m"><div class="m">aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 58, 22], [0, 0, 38, 22], [38, 0, 19, 22]],
      '<div style="display:inline-grid;grid-template-columns:50% 50%" class="m"><div class="m">aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 58, 22], [0, 0, 29, 22], [29, 0, 29, 22]],
      '<div style="display:inline-grid;grid-template-columns:auto auto;gap:10%" class="m"><div class="m">aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 58, 22], [0, 0, 38, 22], [44, 0, 19, 22]],
      '<div style="display:inline-grid;grid-template-rows:20px 20px;grid-auto-flow:column" class="m"><div class="m">aaaa</div><div class="m">bb</div><div class="m">cc</div></div>' =>
        [[0, 0, 58, 40], [0, 0, 38, 20], [0, 20, 38, 20], [38, 0, 19, 20]],
      '<div style="display:flex"><div class="m" style="display:grid;grid-template-columns:auto 1fr"><div class="m">aaaa aaaa</div><div class="m">bb</div></div></div>' =>
        [[0, 0, 106, 22], [0, 0, 86, 22], [86, 0, 19, 22]],
      '<div style="display:grid;grid-template-columns:fit-content(60px) 1fr"><div class="m">aaaa aaaa aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 60, 66], [60, 0, 240, 66]],
      '<div style="display:grid;grid-template-columns:minmax(auto,60px) 1fr"><div class="m">aaaaaaaaaaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 60, 22], [60, 0, 240, 22]],
      '<div style="display:grid;grid-template-columns:minmax(min-content,60px) 1fr"><div class="m">aaaaaaaaaaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 115, 22], [115, 0, 185, 22]],
      '<div style="display:grid;grid-template-columns:minmax(auto,60px) 1fr"><div class="m" style="width:90px">a</div><div class="m">bb</div></div>' =>
        [[0, 0, 90, 22], [90, 0, 210, 22]],
      '<div style="display:grid;grid-template-columns:max-content 1fr;width:100px"><div class="m">aaaa aaaa aaaa</div><div class="m">bb</div></div>' =>
        [[0, 0, 134, 22], [134, 0, 19, 22]],
      '<div style="display:grid;grid-template-columns:auto 1fr;grid-template-rows:auto 1fr;height:100px"><div class="m" style="grid-row:1/3">aaaa</div><div class="m">bb</div><div class="m" style="overflow:auto"><div style="height:300px">c</div></div></div>' =>
        [[0, 0, 38, 100], [38, 0, 262, 22], [38, 22, 262, 78]]
    )
  end

  it 'lays a grid out in a grid or a flex container as in its own room' do
    expect_boxes(
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">h</div><div class="m" style="display:grid;grid-template-rows:1fr auto"><div class="m" style="overflow:auto"><div style="height:400px"></div></div><div class="m">f</div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 422], [0, 22, 300, 400], [0, 422, 300, 22]],
      '<div style="display:grid;grid-template-rows:auto 1fr;height:200px"><div class="m">h</div><div class="m" style="display:grid;grid-template-rows:1fr auto;overflow:hidden"><div class="m" style="overflow:auto"><div style="height:400px"></div></div><div class="m">f</div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 178], [0, 22, 300, 156], [0, 178, 300, 22]],
      '<div style="display:flex;height:100px"><div class="m" style="display:grid;grid-template-rows:auto 1fr;flex:1"><div class="m">h</div><div class="m">b</div></div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 22], [0, 22, 300, 78]],
      '<div style="display:flex;flex-direction:column;height:200px"><div class="m">t</div><div class="m" style="display:grid;grid-template-rows:auto 1fr;flex:1;min-height:0"><div class="m">h</div><div class="m" style="overflow:auto"><div style="height:400px"></div></div></div></div>' =>
        [[0, 0, 300, 22], [0, 22, 300, 178], [0, 22, 300, 22], [0, 44, 300, 156]],
      '<div style="display:grid;grid-template-columns:1fr 1fr;grid-template-rows:subgrid"><div class="m">a</div><div class="m">b<br>b</div></div>' =>
        [[0, 0, 150, 44], [150, 0, 150, 44]]
    )
  end

  # …which is what `visible?` asks: such an item was 0 x 0.
  it 'shows an item of no content and an aspect ratio' do
    html    = '<!doctype html><div style="display:grid;grid-template-columns:auto 1fr"><i id="m" style="aspect-ratio:1"></i><b>text</b></div>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'

    expect(session).to have_css('#m', visible: :visible)
  end

  it 'aligns no box past the start of a room it does not fit in where that is to be safe' do
    expect_boxes(
      '<div style="display:grid;grid-template:20px / 40px;align-items:safe center;justify-items:safe end"><div class="m" style="width:60px;height:30px"></div></div>' =>
        [[0, 0, 60, 30]],
      '<div style="display:grid;grid-template:20px / 40px;align-items:center;justify-items:end;margin-left:50px"><div class="m" style="width:60px;height:30px"></div></div>' =>
        [[30, -5, 60, 30]],
      '<div style="display:grid;grid-template:20px / 40px"><div class="m" style="width:60px;height:30px;place-self:safe end"></div></div>' =>
        [[0, 0, 60, 30]],
      '<div style="display:grid;grid-template-rows:50px 50px;height:60px;align-content:safe center"><div class="m"></div><div class="m"></div></div>' =>
        [[0, 0, 300, 50], [0, 50, 300, 50]]
    )
  end

  it 'stretches a picture over its area where it says so' do
    expect_boxes(
      '<div style="display:grid;grid-template:50px / 80px"><svg class="m" width="20" height="10" viewBox="0 0 20 10" style="width:auto;height:auto;place-self:stretch"></svg></div>' =>
        [[0, 0, 80, 50]]
    )
  end

  it 'repeats the tracks that fill the least size of a grid of no definite one' do
    expect_boxes(
      '<div style="display:inline-grid;grid-template-columns:repeat(auto-fill,40px);min-width:130px"><div class="m"></div><div class="m"></div><div class="m"></div><div class="m"></div><div class="m"></div></div>' =>
        [[0, 17, 40, 0], [40, 17, 40, 0], [80, 17, 40, 0], [120, 17, 40, 0], [0, 17, 40, 0]],
      '<div style="display:grid;grid-template-rows:repeat(auto-fill,30px);min-height:130px;max-height:90px;grid-auto-flow:column"><div class="m"></div><div class="m"></div><div class="m"></div><div class="m"></div><div class="m"></div></div>' =>
        [[0, 0, 150, 30], [0, 30, 150, 30], [0, 60, 150, 30], [0, 90, 150, 30], [150, 0, 150, 30]]
    )
  end

  # Chrome and Firefox grow the rows of a grid of no definite height to their limits past its `max-height`, and let them
  # run over it (bugzilla 1990170, WPT css/css-grid/layout-algorithm/grid-track-ignores-max-size-001.html): the text has
  # them, "larger than the grid container's inner size as limited by its max-width/height", grown in that size instead
  # (CSS Grid 2 §12.6) — the scroll containers below 60 and 56 tall, the bounded row 48. Its percentages and its `fr`s are
  # still of the size it comes to.
  it 'grows its rows past its `max-height`' do
    expect_boxes(
      '<div class="m" style="display:grid;max-height:60px"><div class="m" style="overflow:auto"><div style="height:80px"></div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 80]],
      '<div class="m" style="display:grid;max-height:100px"><div class="m">head</div><div class="m" style="overflow:auto"><div style="height:200px"></div></div><div class="m">foot</div></div>' =>
        [[0, 0, 300, 100], [0, 0, 300, 22], [0, 22, 300, 200], [0, 222, 300, 22]],
      '<div class="m" style="display:grid;max-height:70px;grid-template-rows:minmax(30px,60px) auto"><div class="m">a</div><div class="m">b</div></div>' =>
        [[0, 0, 300, 70], [0, 0, 300, 60], [0, 60, 300, 22]],
      '<div class="m" style="display:grid;min-height:60px;max-height:80px;align-items:center"><div class="m" style="height:5px"></div><div class="m" style="overflow:auto"><div style="height:100px"></div></div></div>' =>
        [[0, 0, 300, 80], [0, 0, 300, 5], [0, 5, 300, 100]],
      '<div class="m" style="display:grid;max-height:60px;grid-template-rows:auto 1fr"><div class="m" style="height:30px"></div><div class="m" style="min-height:0"><div style="height:80px"></div></div></div>' =>
        [[0, 0, 300, 60], [0, 0, 300, 30], [0, 30, 300, 30]]
    )
  end

  # …but for a grid stretched in an area of another's, which is as tall as that says: its rows are sized in it again, a
  # scroll container's as tall as it leaves, in Chrome and in Firefox.
  it "sizes a stretched item's rows in its `max-height`" do
    expect_boxes(
      '<div class="m" style="display:grid"><div class="m" style="display:grid;max-height:40px"><div class="m" style="overflow:auto"><div style="height:80px"></div></div><div class="m" style="height:20px"></div></div></div>' =>
        [[0, 0, 300, 40], [0, 0, 300, 40], [0, 0, 300, 20], [0, 20, 300, 20]]
    )
  end

  # The text is four lines tall beside the column its neighbour's ratio made 22px wider than its first one, and its row as
  # tall (CSS Grid 2 §12.1, step 4). The container is the 88 of the first round, the text past it, in Chrome and Firefox;
  # §5.2's "sum of its grid container's track sizes" as the grid is sized would be the 132 of the second.
  it 'sizes its rows again where its columns changed, and not itself' do
    text = 'aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu vvvv wwww'
    expect_boxes(
      %(<div class="m" style="display:grid;grid-template-columns:auto 1fr"><div style="aspect-ratio:1"></div><p class="m" style="margin:0">#{text}</p></div>) =>
        [[0, 0, 300, 88], [88, 0, 212, 132]]
    )
  end

  # …and where the columns changed by the rows of the first round: an item of `height: 100%` is that tall in step 3, so the flex
  # row in it holds its items at 264 while its width is asked, and comes to 321.6 (Firefox has no step 3: 115.2) — at which
  # width the rows would be 189 again, its first neighbour's. The container is the 264 of the first round, as Firefox's
  # (Chrome's 279, by a first round of its own), and its `auto` row stretched to that.
  it 'sizes its rows again where the first round of them changed its columns' do
    item = '<div class="m" style="overflow:auto">dddddd a cccc cccc<br>dddddd cccc dddddd cccc dddddd bb bb dddddd</div>' \
           '<div class="m" style="flex:1;aspect-ratio:1">dddddd a cccc</div>'
    expect_boxes(
      %(<div class="m" style="display:inline-grid;grid-template-columns:60px auto;width:40px;font:16px/22px monospace"><div style="height:189px">t</div><div class="m" style="display:flex;height:100%"><div class="m" style="display:flex;width:50%">#{item}</div></div></div>) =>
        [[0, 0, 40, 264], [60, 0, 322, 264], [60, 0, 161, 264], [60, 0, 0, 264], [60, 0, 264, 264]]
    )
  end

  # A grid in a grid in a grid …, each level's rows asking its items' heights at more than one width: the innermost is
  # laid out as often as there are levels, not twice as often for each — by the answers of a pass, which a run under the
  # reuse check (`CSIM_NL_REUSE_VERIFY`) goes without: as in layout_nesting_cost_spec, not asked there.
  it 'lays out grids nested deep' do
    stub_const 'ENV', ENV.to_h.except('CSIM_NL_REUSE_VERIFY')
    levels = 30
    grid   = '<div style="display:grid;justify-items:start"><p style="margin:0;height:100%;min-height:0;aspect-ratio:1">a</p>'
    expect_boxes("#{grid * levels}<b class=m>x</b>#{'</div>' * levels}" => [[0, 288, 10, 22]])
  end

  # The rows are sized again as an item, or the template, changes after a layout.
  it 'sizes its rows again after a change' do
    html = <<~HTML
      <!doctype html><style>body { margin: 0; font: 16px/22px monospace }</style>
      <div id="g" style="display:grid;grid-template-rows:auto 1fr;height:200px"><div id="a">a</div><div><div id="b" style="height:100%"></div></div></div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    height = -> { session.evaluate_script('b.getBoundingClientRect().height') }

    expect(height.call).to eq(178)
    session.execute_script("a.innerHTML = 'a<br>a'")
    expect(height.call).to eq(156)
    session.execute_script("g.style.gridTemplateRows = '1fr 50px'")
    expect(height.call).to eq(50)
    session.execute_script("g.style.gridTemplateRows = 'auto 1fr'; g.style.height = '100px'")
    expect(height.call).to eq(56)
  end
end
