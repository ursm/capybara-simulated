# frozen_string_literal: true
# Native layout — REPLACED LEAF sizing, held to recorded goldens. A replaced element (svg / img / canvas /
# input / …) lays out no CSS-box children of its own; its INTRINSIC size is data the walk hands native (a
# decoded image's natural size, a control's chrome, an svg's viewBox), and native sizes the box from it
# (`replaced_box`: declared sizes win, an intrinsic ratio derives the other axis, min/max clamp through the
# ratio, a border box floors at its edges). Handled as a BLOCK-LEVEL child, a FLEX ITEM (row and column) and a
# GRID ITEM. A control that lays out CSS boxes of its own is a leaf like any other — never sized by stacking
# them — EXCEPT a LIST BOX showing rows, which is a block container whose box is the control's and whose rows
# native stacks itself. An INLINE one is an ATOMIC on a line, laid out by the same two facts —
# `native_layout_inline_atomic_spec.rb` holds those.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'

RSpec.describe 'native layout replaced-leaf' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layout(body) = expect_layout_golden(body)

  # The page-visible width of the first element matching `selector` — a figure held to Chrome's.
  def rendered_width(body, selector)
    session = simulated_session(page(body))
    session.visit '/'
    session.evaluate_script(%(document.querySelector('#{selector}').getBoundingClientRect().width))
  end

  # …and a LIST BOX flex item stretches and grows like any other. Sized as a leaf, it stretched and grew nothing — 50.66
  # wide in both shapes. Chrome's widths.
  it 'stretches and grows a list-box flex item in the page pass' do
    column = '<div style="display:flex;flex-direction:column;width:200px"><select multiple size="3"><option>a</option></select></div>'
    row    = '<div style="display:flex;width:300px"><select multiple size="3" style="flex-grow:1"><option>a</option></select><i>x</i></div>'
    expect(rendered_width(column, 'select')).to be_within(0.01).of(200)
    expect(rendered_width(row, 'select')).to be_within(0.05).of(292.89)
  end

  # A drop-down select is a `normal` line of its own font and an arrow — the line whatever its `line-height` — and one of
  # `appearance: none` the line it asks for, with no arrow; every control's own size is zoomed with it. Chrome's sizes.
  it 'sizes a select by its font and its appearance, and a control by its zoom' do
    session = simulated_session(page(<<~HTML))
      <select style="font:20px monospace"><option>Zoom</select><select style="line-height:40px"><option>Zoom</select>
      <select style="appearance:none"><option>Zoom</select><select style="appearance:none;line-height:40px"><option>Zoom</select>
      <select style="zoom:2"></select><input type=checkbox style="zoom:2"><input type=color style="zoom:2">
      <meter style="zoom:2"></meter><progress style="zoom:2"></progress>
    HTML
    session.visit '/'
    sizes = session.evaluate_script('[...document.body.children].map((e) => { const r = e.getBoundingClientRect(); return [r.width, r.height]; })')
    expect(sizes).to eq([[70, 31], [57, 19], [37, 17], [37, 42], [44, 38], [26, 26], [100, 54], [160, 32], [320, 32]])
  end

  # The width a replaced box wants of itself is what its height gives it through its ratio, where it declares one or a
  # `min-height` / `max-height` leaves it one: the box shrunk to fit around it is that wide, and a flex item starts there.
  # Read off its natural width alone, an icon of `height: 16px` and a square view box was nothing wide in such a box (and
  # an image's box as wide as the image unscaled). Widths of [the container, the box], Chrome's and Firefox's.
  it 'takes the width a replaced box wants from its height' do
    svg    = '<svg viewBox="0 0 20 10" style="display:block;%s"></svg>'
    canvas = '<canvas width="100" height="50" style="display:block;%s"></canvas>'

    boxes = {
      [svg, 'height:20px']                                                  => 40,
      [svg, 'height:20px;max-width:100%']                                   => 40,
      [svg, 'height:20px;padding:0 5px']                                    => 50,
      [svg, 'height:20px;padding:5px;box-sizing:border-box']                => 30,
      [svg, 'height:20px;max-width:30px']                                   => 30,
      [svg, 'height:20px;aspect-ratio:1']                                   => 20,
      [svg, 'height:20px;aspect-ratio:1;box-sizing:border-box;padding:3px'] => 20,
      [svg, 'min-height:80px']                                              => 160,
      [canvas, 'height:20px']                                               => 40,
      [canvas, 'max-height:20px;max-width:100%']                            => 40,
      [canvas, 'min-height:80px']                                           => 160,
      [canvas, 'height:20px;min-width:70px']                                => 70
    }

    containers = [
      'display:inline-block',
      'display:inline-flex',
      'display:inline-flex;flex-direction:column',
      'display:inline-grid',
      'float:left',
      'position:absolute'
    ]

    shapes = containers.product(boxes.to_a).map {|css, ((box, size), width)|
      [%(<div style="#{css}">#{box.sub('%s') { size }}</div>), [width, width]]
    }

    # …a flex item of a row with room for it, and the height of one squeezed below its width
    squeezed = '<svg id="squeezed" viewBox="0 0 20 10" width="60" style="display:block"></svg>'
    shapes << [%(<div style="display:flex">#{svg.sub('%s', 'height:20px')}</div>), [300, 40]]
    shapes << [%(<div style="display:flex">#{svg.sub('%s', 'max-height:20px')}</div>), [300, 40]]
    shapes << [%(<div style="display:flex;width:30px">#{squeezed}</div>), [30, 30]]
    # …whose automatic minimum is no more than the width it declares (Flexbox §4.5)
    shapes << ['<div style="display:flex;width:60px"><input style="width:100px"></div>', [60, 108]]
    shapes << ['<div style="display:flex;width:60px"><iframe style="width:80px;height:20px"></iframe></div>', [60, 84]]

    session = simulated_session(page(shapes.map {|html, _| %(<div class="c" style="width:300px;height:100px">#{html}</div>) }.join))
    session.visit '/'

    got = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('.c > div')].map((c) => [c, c.firstChild].map((e) => e.getBoundingClientRect().width))
    JS

    expect(shapes.map(&:first).zip(got)).to eq(shapes)
    expect(session.evaluate_script("document.getElementById('squeezed').getBoundingClientRect().height")).to eq(15)
  end

  # The boxes of shapes in a container 300px wide, `[width, height]` of the container's child and of its own: Chrome's and
  # Firefox's alike.
  def expect_sizes(shapes)
    session = simulated_session(page(shapes.keys.map {|html| %(<div class="c" style="width:300px;height:200px;font:16px/22px monospace">#{html}</div>) }.join))
    session.visit '/'

    got = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('.c > div')].map((c) => [c, c.firstChild].map((e) => { const r = e.getBoundingClientRect(); return [r.width, r.height]; }))
    JS

    expect(shapes.keys.zip(got).to_h).to eq(shapes)
  end

  # A percentage width is of the box the replaced one sizes: one of a ratio alone gives that box the default object size's
  # 300 (CSS Sizing 3 §5.2.1's compressible box, whose max-content contribution is kept) — where none is declared, nothing.
  it 'gives a box shrunk to fit a ratio alone the default object width under a percentage' do
    svg = ->(css) { %(<svg viewBox="0 0 20 10" style="display:block;#{css}"></svg>) }

    expect_sizes(
      %(<div style="display:inline-block">#{svg['width:100%']}</div>)                                   => [[300, 150], [300, 150]],
      %(<div style="display:inline-block">#{svg['width:50%']}</div>)                                    => [[300, 75], [150, 75]],
      %(<div style="display:inline-flex">#{svg['width:100%']}</div>)                                    => [[300, 150], [300, 150]],
      %(<div style="display:inline-grid">#{svg['width:50%']}</div>)                                     => [[300, 75], [150, 75]],
      %(<div style="float:left">#{svg['width:calc(50% - 10px)']}</div>)                                 => [[300, 70], [140, 70]],
      %(<div style="display:inline-block">#{svg['width:50%;padding:4px']}</div>)                        => [[300, 83], [158, 83]],
      %(<div style="display:inline-block">#{svg['width:100%;padding:4px;box-sizing:border-box']}</div>) => [[300, 154], [300, 154]],
      %(<div style="display:inline-block">#{svg['']}</div>)                                             => [[0, 0], [0, 0]]
    )
  end

  # (…the specified size suggestion of its automatic minimum, Flexbox §4.5: a percentage of a definite container is definite)
  it 'lets a flex item be as narrow as the percentage it declares' do
    expect_sizes(
      '<div style="display:flex;width:60px"><canvas width="100" height="50" style="width:50%"></canvas></div>'                    => [[60, 15], [30, 15]],
      '<div style="display:flex;width:60px"><svg viewBox="0 0 20 10" width="100" style="width:calc(50% + 5px)"></svg></div>' => [[60, 17.5], [35, 17.5]],
      '<div style="display:flex;width:60px"><div style="width:50%">aaaaaaaaaa bb</div></div>'                                      => [[60, 44], [30, 44]]
    )
  end

  # `align-self: normal` stretches a flex item whatever its ratio, and a definite cross size gives the main one through it
  # (Flexbox §9.4 step 11, §9.8).
  it 'stretches a replaced flex item across its line' do
    item = ->(container, css = '') { %(<div style="display:flex;#{container}"><canvas width="100" height="50" style="#{css}"></canvas></div>) }

    expect_sizes(
      item['height:80px']                                              => [[300, 80], [160, 80]],
      item['min-height:80px']                                          => [[300, 80], [100, 80]],
      item['height:80px', 'width:60px']                                => [[300, 80], [60, 80]],
      item['height:80px', 'margin:5px']                                => [[300, 80], [140, 70]],
      item['height:80px', 'align-self:center']                         => [[300, 80], [100, 50]],
      item['flex-direction:column;width:180px']                        => [[180, 90], [180, 90]],
      item['flex-direction:column;width:180px', 'height:20px']         => [[180, 20], [180, 20]],
      item['flex-direction:column;width:180px', 'max-width:140px']     => [[180, 70], [140, 70]],
      item['flex-direction:column;width:180px;align-items:flex-start'] => [[180, 50], [100, 50]]
    )
  end

  # An `<svg>`'s intrinsic size is its `width` / `height` attributes where they are absolute lengths, and its `viewBox`
  # its ratio (SVG 2 §8.2): what a flex item's basis reads. Read off the viewBox alone, every icon set's
  # `<svg width="16" height="16">` was 300 wide in a flex row — a Tailwind icon button 36 tall. Chrome's [w, h] for the
  # svg and the container.
  it 'sizes an svg by its width and height attributes' do
    {
      '<button id="b" style="display:inline-flex;align-items:center;gap:8px"><svg id="s" width="16" height="16"></svg> Save changes</button>' => [[16, 16], 22],
      '<div id="b" style="display:flex"><svg id="s" width="16" height="16"></svg></div>' => [[16, 16], 16],
      '<div id="b" style="display:flex"><svg id="s" width="16" height="16" viewBox="0 0 32 32"></svg></div>' => [[16, 16], 16],
      '<div id="b" style="display:flex;font:16px Arial"><svg id="s" width="2em" height="1em"></svg></div>' => [[32, 16], 16],
      '<div id="b" style="display:flex"><svg id="s" width="50%"></svg></div>' => [[512, 150], 150],
      '<div id="b" style="display:flex"><svg id="s"></svg></div>' => [[300, 150], 150]
    }.each do |body, (svg, height)|
      expect_layout(body)
      session = simulated_session(page(body))
      session.visit '/'
      got = session.evaluate_script(<<~JS)
        [(r => [r.width, r.height])(document.getElementById('s').getBoundingClientRect()), document.getElementById('b').getBoundingClientRect().height]
      JS
      expect(got).to eq([svg, height]), body
    end
  end

  # BLOCK-LEVEL replaced children of a block.
  it 'matches a block-level svg among block siblings' do
    expect_layout('<div style="width:300px"><div style="height:20px"></div><svg width="40" height="30" style="display:block"></svg><div style="height:15px"></div></div>')
  end
  it 'matches a block-level img with margins (flow positioning)' do
    expect_layout('<div style="width:300px"><img width="50" height="20" style="display:block;margin:12px 0 8px"><div style="height:10px"></div></div>')
  end
  it 'matches a block-level canvas' do
    expect_layout('<div style="width:300px"><canvas width="60" height="40" style="display:block"></canvas></div>')
  end
  it 'matches a block-level text input sized by CSS' do
    expect_layout('<div style="width:300px"><input type="text" style="display:block;width:120px;height:24px"></div>')
  end

  # Replaced elements as FLEX ITEMS (blockified — computed display doesn't matter).
  it 'matches a block-display svg flex item beside a plain item' do
    expect_layout('<div style="display:flex;gap:10px;width:400px"><svg width="24" height="24" style="display:block"></svg><div style="width:80px;height:24px"></div></div>')
  end
  it 'matches an INLINE-display svg flex item (blockified in the flex line)' do
    expect_layout('<div style="display:flex;align-items:center;width:400px"><svg width="24" height="24"></svg><div style="width:80px;height:40px"></div></div>')
  end
  it 'matches an img and an input as flex items with justify-content' do
    expect_layout('<div style="display:flex;justify-content:space-between;width:400px"><img width="30" height="30"><input type="text" style="width:100px;height:24px"></div>')
  end

  # A replaced element carrying explicit border+padding (its box is the border box).
  it 'matches a bordered, padded block-level svg' do
    expect_layout('<div style="width:300px"><svg width="40" height="30" style="display:block;border:3px solid;padding:5px"></svg></div>')
  end

  # A block svg with INTERNAL content (<path>/<g>/…): SVG paints its subtree through the SVG model, not the CSS
  # box model — so those descendants must NOT make the svg a non-leaf (native would otherwise lay them out as CSS
  # boxes). A sized svg is always a leaf; native sizes its box from the viewBox and emits no subtree. (This icon-with-a-path shape is pervasive in real apps.)
  it 'matches a block svg with internal path/g content (leaf — svg descendants are painted, not laid out)' do
    expect_layout('<div style="width:200px"><svg viewBox="0 0 24 24" style="height:16px;display:block"><path d="M4 4h16v16H4z"/><g><circle cx="5" cy="5" r="2"/></g></svg></div>')
  end
  it 'matches a flex-item svg icon with internal content (leaf)' do
    expect_layout('<div style="display:flex;align-items:center;width:200px"><svg viewBox="0 0 20 20" style="height:16px"><path d="M0 0h20v20z"/></svg><div style="width:40px;height:16px"></div></div>')
  end

  # …and as an ATOMIC on a line, whichever inline display it carries. The inline cases live in
  # `native_layout_inline_atomic_spec.rb`; these two are here because the sizing is the same question as a
  # block-level leaf's.
  it 'lays out an INLINE svg in a block (atomic inline — see native_layout_inline_atomic_spec)' do
    expect_layout('<div style="width:300px">text <svg width="16" height="16"></svg> more</div>')
  end
  it 'lays out an inline-block img in a block (atomic inline — see native_layout_inline_atomic_spec)' do
    expect_layout('<div style="width:300px"><img width="20" height="20" style="display:inline-block"></div>')
  end
  # A control that lays out its OWN content (a display:block <select> whose options carry _lb) IS a leaf all the
  # same: its border box comes from its intrinsic (one-row) size, never by stacking those options, so native
  # emits no subtree — the options are inside a leaf, not children of the flow.
  it 'lays out a display:block <select> as a leaf (sized by intrinsic, not child flow)' do
    expect_layout('<div style="width:300px"><select style="display:block"><option>aaaa</option><option>bb</option></select></div>')
  end

  # ── Sized natively from the intrinsic data ─────────────────────────────────────────────────────────────
  describe 'native replaced sizing' do
    it 'sizes an undecoded img at its 16x16 placeholder, a declared axis deriving the other through the ratio' do
      expect_layout('<div style="width:400px"><img><div style="height:10px"></div></div>')
      expect_layout('<div style="width:400px"><img style="display:block;width:100px"><img style="display:block;height:40px"><img style="display:block;width:100px;height:40px"></div>')
      expect_layout('<div style="width:400px"><img style="display:block;width:50%"><img style="display:block;height:10%"></div>')
    end
    it 'adds edges to a content-box replaced size and floors a border box at its edges' do
      expect_layout('<div style="width:400px"><img style="display:block;width:100px;padding:5px;border:2px solid"><img style="display:block;width:100px;padding:5px;box-sizing:border-box"></div>')
    end
    it 'clamps through the ratio: the binding clamp scales the content box and the other axis follows' do
      expect_layout('<div style="width:400px"><img style="display:block;width:100px;max-height:20px"><img style="display:block;width:100px;min-height:80px"><img style="display:block;height:64px;max-width:20px"></div>')
      expect_layout('<div style="width:400px"><img style="display:block;max-width:8px;max-height:20px"><img style="display:block;min-width:30px;min-height:50px"></div>')
    end
    it 'sizes a ratio-only svg (viewBox) from the room on offer, or from a declared axis' do
      expect_layout('<div style="width:400px"><svg viewBox="0 0 4 3" style="display:block"></svg><div style="height:5px"></div></div>')
      expect_layout('<div style="width:400px"><svg viewBox="0 0 4 3" style="display:block;height:60px"></svg><svg viewBox="0 0 4 3" style="display:block;width:80px"></svg><svg style="display:block"></svg></div>')
    end
    it 'sizes controls and other replaced elements from their intrinsic size' do
      expect_layout('<div style="width:400px"><input type="checkbox" style="display:block"><input type="range" style="display:block"><input type="file" style="display:block"><iframe style="display:block"></iframe><canvas style="display:block"></canvas><video style="display:block"></video></div>')
      expect_layout('<div style="width:400px"><img style="display:block;margin:5px 10px"><div style="height:10px"></div><img style="display:block;margin-top:8px"></div>')
    end
    it 'sizes replaced flex items natively: intrinsic base, no ratio stretches, a ratio keeps its own' do
      expect_layout('<div style="display:flex;width:400px"><img><div style="flex:1">text</div></div>')
      expect_layout('<div style="display:flex;width:400px"><input><div style="flex:1;height:60px">text</div></div>')
      expect_layout('<div style="display:flex;width:400px"><img style="width:100px"><img style="flex:1;width:100px"><div style="width:50px;height:80px"></div></div>')
      expect_layout('<div style="display:flex;width:400px"><svg viewBox="0 0 4 3"></svg><div style="width:100px;height:20px"></div></div>')
      expect_layout('<div style="display:flex;width:100px"><img style="width:300px"><div style="width:300px">shrink</div></div>')
      expect_layout('<div style="display:flex;width:100px"><img><input><textarea></textarea></div>')
      expect_layout('<div style="display:flex;width:400px"><button>a button</button><div style="flex:1">x</div></div>')
    end
    it 'sizes replaced column items natively (stretch fills a no-ratio control, a ratio box keeps its width)' do
      expect_layout('<div style="display:flex;flex-direction:column;width:300px"><img><input><div>text</div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;align-items:flex-start"><img><input><svg viewBox="0 0 4 3"></svg></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:200px"><img style="flex:1"><input style="flex:1"><div style="height:30px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:100px;flex-wrap:wrap"><img style="height:60px"><input style="height:60px"><div style="height:60px;width:30px"></div></div>')
    end
    # A replaced column item's automatic minimum (review finding, Chrome-measured): a RATIO box
    # (img, viewBox svg) may shrink to nothing, a ratio-less control keeps its intrinsic height; a stretching
    # ratio box in a multi-line column takes the container's width for its measure.
    it 'lets a ratio item shrink below its intrinsic height in a column but floors a control at its own' do
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:20px"><img style="height:100px"><div style="height:50px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:20px"><input style="height:100px"><div style="height:50px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:20px"><img><input><div style="height:50px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:20px"><img style="flex:1"><input style="flex:1"><div style="height:50px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;width:300px;height:100px"><svg viewBox="0 0 4 3" style="flex:1"></svg><div style="height:30px"></div></div>')
      expect_layout('<div style="display:flex;flex-direction:column;flex-wrap:wrap;width:300px;height:100px"><svg viewBox="0 0 4 3"></svg><div style="height:60px;width:30px"></div></div>')
    end
    # A `<button>` is as wide as its CONTENT wants, whatever room it is given -- HTML's button layout IS the
    # shrink-to-fit algorithm. Native sizes it from its own content now, as it already did for an intrinsic-size
    # keyword and a vertical writing mode; a block-level one used to fill its container and be refused.
    it 'shrink-wraps a block-level button to its content' do
      expect_layout('<div style="width:400px"><button style="display:block">a long button label</button><div style="height:10px"></div></div>')
      expect_layout('<div style="width:50px"><button style="display:block">a long button label</button></div>')
      expect_layout('<div style="width:400px"><button style="display:block;box-sizing:border-box;padding:6px">ab</button></div>')
      expect_layout('<div style="width:400px"><button style="display:block;max-width:40px">a long button label</button></div>')
    end
    # …and it is walked as a MEASURED subtree, like every other box native sizes from its own content — an
    # indented one included, now that `text_intrinsic` takes the indent. Without the contract these were 30px
    # narrow, and one in a `<td>` took the whole table's columns with it (258 mismatches in a 12,393-case
    # sweep).
    it 'walks a shrink-wrapping button as a measured subtree' do
      ['<div style="width:400px"><button style="display:block;text-indent:30px">Hi</button></div>',
       '<div style="width:400px"><button style="display:block"><div style="text-indent:40px">Hi</div></button></div>',
       '<table style="border-spacing:0"><tr><td style="padding:0"><button style="display:block;text-indent:30px">Click me</button></td><td style="padding:0">b</td></tr></table>'].each do |body|
        expect_layout(body)
      end
    end
    # …while the shrink-wrap decides nothing for a button whose width another algorithm owns, and native was
    # always right about those: a flex or grid ITEM, an out-of-flow box, a float, a declared or keyword width.
    # Refusing them cost 447 shapes of a 4,860-case sweep nothing but coverage.
    it 'lays out a button whose width another algorithm owns' do
      ['<div style="width:900px"><button style="display:flex;width:200px">Click</button></div>',
       '<div style="width:900px;position:relative"><button style="position:absolute;left:0;display:grid">Click</button></div>',
       '<div style="width:900px"><button style="float:left">Click</button></div>',
       '<div style="display:flex;width:900px"><button style="display:grid">Click</button></div>',
       '<div style="width:900px"><button style="display:flex;width:min-content">Click</button></div>'].each do |body|
        expect_layout(body)
      end
    end
    # …and a button that is ITSELF a flex or grid container takes the SAME route: `block_child_width` routes
    # any auto-width button through the content-sized path, and `intrinsic_widths` dispatches to the flex /
    # grid algorithm from there, so the container's own sizing is what answers.
    # Chrome-measured: 124.94 in 400px of room, 60 in 60px (the room, its label wrapped to three lines — the
    # button's own min-content is 53.05), 112.17 with a `10%` padding, 26.38 for an `inline-flex` on a line.
    it 'sizes a button that is itself a flex or grid container from its own content' do
      ['<div style="width:400px"><button style="display:flex"><span>a long button label</span></button></div>',
       '<div style="width:400px"><button style="display:grid"><span>a long button label</span></button></div>',
       '<div style="width:60px"><button style="display:flex"><span>a long button label</span></button></div>',
       '<div style="width:60px"><button style="display:grid"><span>a long button label</span></button></div>',
       '<div style="width:400px"><button style="display:flex;padding:0 10%"><span>label</span></button></div>',
       '<div style="width:400px"><button style="display:flex;box-sizing:border-box;max-width:40px"><span>label</span></button></div>'].each do |body|
        expect_layout(body)
      end
      # …and BARE text in one, which is the commonest markup of all (`class="flex items-center"`): the run is a flex
      # container's ANONYMOUS item, which contributes its text — Chrome's 46.39, not the button's own edges (16).
      bare = '<div style="width:400px"><button style="display:flex">Save</button></div>'
      expect_layout(bare)
      expect(rendered_width(bare, 'button')).to be_within(0.01).of(46.39)
    end
    # …an `inline-flex` / `inline-grid` one included: as an ATOMIC INLINE it is laid out and placed on the line
    # natively.
    it 'lays out an inline-flex or inline-grid button on a line' do
      ['<div style="width:400px">before<button style="display:inline-flex"><span>hi</span></button>after</div>',
       '<div style="width:400px">before<button style="display:inline-grid"><span>hi</span></button>after</div>',
       '<div style="width:400px">before<button style="display:inline-flex;vertical-align:super"><span>hi</span></button>after</div>',
       '<div style="width:60px">before<button style="display:inline-flex"><span>a long button label</span></button>after</div>',
       '<div style="width:60px">before<button style="display:inline-grid"><span>a long button label</span></button>after</div>'].each do |body|
        expect_layout(body)
      end
    end
    it 'sizes replaced grid items natively, contributing their intrinsic width to intrinsic tracks' do
      expect_layout('<div style="display:grid;grid-template-columns:auto 1fr;width:400px"><img><div style="height:20px">b</div></div>')
      expect_layout('<div style="display:grid;grid-template-columns:100px 100px;width:400px"><img><input><svg viewBox="0 0 4 3"></svg><canvas></canvas></div>')
      expect_layout('<div style="display:grid;grid-template-columns:max-content 1fr;width:400px"><input><div>b</div></div>')
    end
    it 'gives a replaced item no baseline of its own (its bottom margin edge), and skips a block-level one as a candidate' do
      expect_layout('<div style="display:flex;align-items:baseline;width:400px"><img><div style="font-size:32px">BIG</div></div>')
      expect_layout('<div style="display:flex;align-items:baseline;width:400px"><div><img style="display:block"><p style="margin:0">after img</p></div><div style="font-size:32px">BIG</div></div>')
    end

    # A `<select>` stacking its `<option>`s is not sized from those boxes — a dropdown's options have no box in
    # Chrome at all, and the control's border box comes from its INTRINSIC size — so a DROPDOWN is a leaf like any
    # other replaced element, emitted without a subtree. A LIST BOX showing rows is a block container instead
    # (below). A `<select style="display:flex">` with options is still a control, not a flex container whose
    # options are flexed as items.
    describe 'a control that lays out boxes of its own' do
      it 'lays a dropdown out as a leaf box, and a list box as a container' do
        ['<select style="display:block"><option>a</option><option>bbbb</option></select>',
         '<select style="display:block"></select>',
         '<textarea style="display:block;height:30px">hello</textarea>',
         '<select size="3" style="display:block"><option>a</option><option>b</option></select>',
         '<select multiple style="display:block"><option>a</option></select>'].each do |control|
          expect_layout(%(<div style="width:300px">#{control}<div style="height:10px"></div></div>))
        end
      end

      # A LIST BOX showing rows is the one control whose inner boxes are read for something — a BASELINE, which
      # `boxBaselineOffset` takes off its rows as any block's. Native stacks those rows ITSELF now (the box is
      # the control's, the content is ordinary block children), so every context that reads such a baseline
      # gets a real one. The rows are laid-out boxes too.
      it "stacks a list box's rows itself, and reads its baselines off them" do
        listbox = '<select multiple><option>a</option><option>bbbb</option></select>'
        empty   = '<select multiple></select>'
        ['baseline', 'last baseline'].each do |align|
          expect_layout(%(<div style="display:flex;align-items:#{align};width:400px"><div style="font-size:32px">BIG</div>#{listbox}</div>))
          expect_layout(%(<div style="display:flex;align-items:#{align};width:400px"><div style="font-size:32px">BIG</div><div>#{listbox}</div></div>))
          # …an EMPTY one has no rows and stays a leaf, its baseline the chrome's (`controlBaseline`).
          expect_layout(%(<div style="display:flex;align-items:#{align};width:400px"><div style="font-size:32px">BIG</div>#{empty}</div>))
        end
        expect_layout(%(<table style="width:300px"><tr><td style="vertical-align:baseline;font-size:32px">BIG</td><td style="vertical-align:baseline">#{listbox}</td></tr></table>))
        expect_layout(%(<div style="width:400px">text <span style="display:inline-block">#{listbox}</span> after</div>))
        # …and the rows do not depend on the UA sheet's `overflow: scroll` surviving: declaring it away used to
        # take the baseline scan down a different branch and nothing refused the difference.
        ['overflow:visible', 'overflow:clip', 'overflow:hidden'].each do |ov|
          expect_layout(%(<div style="width:400px">text <span style="display:inline-block"><select size="3" style="display:block;#{ov}"><option>a</option><option>bbbb</option></select></span> after</div>))
        end
        # The rows themselves are laid out as boxes (a `size=3` select's four options at y = 1 / 16 / 31 / 46).
        expect_layout('<div style="width:400px"><select size="3" style="display:block"><option>a</option><option>bbbb</option><option>c</option><option>d</option></select></div>')
      end

      # …and its BOX is native's own now: the control's intrinsic data rides the record (`lays_out_children`) and
      # native applies this element's width / height / min / max and box-sizing to it (`replaced_box`). Every
      # declaration that reshapes a control's box.
      it 'derives a list box box from the intrinsic data' do
        rows = '<option>a</option><option>bbbb</option>'
        ['', 'width:120px', 'height:60px', 'width:120px;height:60px', 'min-width:200px', 'max-width:30px',
         'min-height:90px', 'max-height:20px', 'width:50%', 'padding:6px 4px;border:3px solid',
         'box-sizing:border-box;width:120px;height:60px;padding:6px;border:2px solid',
         'box-sizing:content-box;width:50%;padding:6px;border:3px solid', 'width:50%;min-width:180px',
         'width:50%;max-width:40px', 'margin:5px 7px'].each do |style|
          expect_layout(%(<div style="width:400px"><select multiple size="3" style="display:block;#{style}">#{rows}</select></div>))
          expect_layout(%(<div style="width:400px">t <span style="display:inline-block"><select multiple size="3" style="display:block;#{style}">#{rows}</select></span> u</div>))
          # …and in a wrapper measured TWICE (a stretched flex line re-lays its items out): the control's box is
          # derived from the record's declarations each time, never from the figures a previous measure produced.
          expect_layout(%(<div style="display:flex;width:400px;height:150px;align-items:stretch"><div style="width:200px">) +
                        %(<select multiple size="3" style="display:block;#{style}">#{rows}</select></div><div style="width:40px">y</div></div>))
        end
        # A control is no replaced box between block-axis insets: it is stretched to the inset height (the list box 150
        # tall, not 53), where §10.6.5 ignores `bottom` for an image.
        ['<select multiple size="3" style="position:absolute;top:10px;left:20px;right:30px;bottom:40px;display:block">' + rows + '</select>',
         '<input style="position:absolute;top:0;bottom:0">',
         '<textarea style="position:absolute;top:0;bottom:0"></textarea>',
         '<img style="position:absolute;top:0;bottom:0;width:10px;height:10px">'].each do |box|
          expect_layout(%(<div style="width:400px;height:200px;position:relative">#{box}</div>))
        end
        # …and the same control in the layouts that size their children themselves
        expect_layout(%(<div style="display:flex;width:400px"><select multiple size="3" style="flex:1">#{rows}</select><div style="width:40px">y</div></div>))
        expect_layout(%(<table style="width:300px"><tr><td><select multiple size="3">#{rows}</select></td><td>b</td></tr></table>))
      end
    end
  end

  # An `<svg width="100%" height="100%">` as the flex item of a 16px flex container is 16 wide, as in Chrome: SVG's UA
  # sheet gives an `<svg>` in HTML `overflow: hidden`, whose automatic minimum size is then zero, so the item shrinks
  # to its line from the default object size its percentage width has no basis against. (Without the UA rule it
  # stays 300 wide.)
  it 'shrinks a flex item svg of percentage attributes to its line, as its overflow lets it' do
    body = '<div style="width:300px"><span style="display:flex;height:16px;width:16px"><svg id="m" width="100%" height="100%"></svg></span></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[2]).to be_within(0.05).of(16)
  end

  # …`svg:not(:root)`: the ROOT of an SVG document keeps `overflow: visible`, which would otherwise go to the viewport
  # and stop the document scrolling (Chrome and Firefox).
  it 'leaves the root of an SVG document unclipped' do
    svg = '<svg xmlns="http://www.w3.org/2000/svg" width="2000" height="2000"><svg id="inner" width="10" height="10"/></svg>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'image/svg+xml'}, [svg]] })
    s.visit '/'
    expect(s.evaluate_script('[document.documentElement, document.getElementById("inner")].map((e) => getComputedStyle(e).overflow).join(" ")')).to eq('visible hidden')
  end

  # Boxes whose auto width is not the room they are given — a `<button>` at every display it carries, an atomic inline,
  # a flex item, a float, a table, a grid item — beside ones whose width the room does decide. Each was once refused as
  # a box to start a layout at.
  it 'sizes a box whose auto width is not its room' do
    [
      *%w[flex grid flow-root table block].map {|display|
        %(<div style="width:400px"><button id="t" style="display:#{display}"><span>a long button label</span></button></div>)
      },
      '<div style="width:400px"><button style="display:block"><div><div>a<table style="display:inline-table"><colgroup><col style="width:30px"></colgroup></table></div></div></button></div>',
      '<div style="width:400px"><button id="t" style="display:flex;width:200px"><span>lab</span></button></div>',
      '<div style="width:400px"><button id="t" style="display:flex;width:50%"><span>lab</span></button></div>',
      '<div style="width:400px"><span id="t" style="display:inline-flex"><span>lab</span></span></div>',
      '<div style="width:400px"><span id="t" style="display:inline-grid"><span>lab</span></span></div>',
      '<div style="width:400px"><span id="t" style="display:inline-flex;width:200px"><span>lab</span></span></div>',
      '<div style="display:flex;width:400px"><div id="t">a long label</div><div style="width:50px;height:5px"></div></div>',
      '<div style="display:flex;width:400px"><div id="t" style="flex:1">a long label</div><div style="width:50px;height:5px"></div></div>',
      '<div style="width:400px"><div id="t" style="float:left">hello there</div></div>',
      '<div style="width:400px"><div id="t" style="float:left;display:flex"><span>hello there</span></div></div>',
      '<div style="width:400px"><div id="t" style="float:left;display:grid"><span>hello there</span></div></div>',
      '<div style="width:400px"><div id="t" style="float:left;display:table"><div style="display:table-cell">hello there</div></div></div>',
      '<div style="width:60px"><div id="t" style="float:left;display:table"><div style="display:table-cell">hello there</div></div></div>',
      '<div style="width:400px"><table id="t"><tr><td>a long label</td></tr></table></div>',
      '<div style="width:120px"><table id="t" style="float:left"><tr><td>a long label</td></tr></table></div>',
      '<div style="display:grid;grid-template-columns:350px;width:400px"><table id="t"><tr><td>a long label</td></tr></table></div>',
      '<div style="display:grid;grid-template-columns:350px;width:400px"><table id="t" style="float:left"><tr><td>a long label</td></tr></table></div>',
      '<div style="display:grid;grid-template-columns:350px;width:400px"><div id="t" style="display:table"><div style="display:table-cell">a long label</div></div></div>',
      '<div style="display:grid;grid-template-columns:350px;width:400px"><div id="t" style="display:flex"><span>lab</span></div></div>',
      '<div style="display:grid;grid-template-columns:350px;width:400px"><div id="t" style="justify-self:start">a long label</div></div>',
      # …and the room deciding it
      '<div style="width:400px"><div id="t" style="display:flex"><span>lab</span></div></div>',
      '<div style="width:400px"><div id="t" style="width:calc(50% - 10px)">ab</div></div>',
      '<div style="width:400px"><div id="t" style="min-width:600px">ab</div></div>'
    ].each {|body| expect_layout(body) }
  end
  # …a list box as a max-content block and as a grid item
  it 'sizes a list box under a keyword width and in a grid track' do
    expect_layout('<div style="width:400px"><select multiple size="3" style="display:block;width:max-content"><option>a</option><option>bbbb</option></select></div>')
    expect_layout('<div style="width:400px"><div style="display:grid;grid-template-columns:150px 1fr;width:400px"><select multiple size="3"><option>a</option><option>bbbb</option></select><div>y</div></div></div>')
  end

  # A height that is definite gives a box with a ratio its width, where the box is measured for what is around it too:
  # through a percentage of it, a minimum, a flex line's stretch.
  it 'sizes what is around a box with a ratio by the height it is given' do
    expect_boxes(
      '<div style="width:40px"><u class=m style="float:left;height:50px"><img class=m src=data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg== style="height:100%"></u></div>' => [[0, 0, 50, 50], [0, 0, 50, 50]],
      '<div style="width:40px"><u class=m style="float:left;height:50px"><canvas class=m width=100 height=50 style="height:100%"></canvas></u></div>' => [[0, 0, 100, 50], [0, 0, 100, 50]],
      '<u class=m style="float:left;min-height:20px;aspect-ratio:1"></u>' => [[0, 0, 20, 20]],
      '<u class=m style="float:left;min-height:40px;aspect-ratio:2">a</u>' => [[0, 0, 80, 40]],
      '<u class=m style="float:left;min-height:40px;aspect-ratio:2;box-sizing:border-box;padding:5px">a</u>' => [[0, 0, 80, 40]],
      '<div style="display:flex;flex-direction:column;width:100px"><svg class=m viewBox="0 0 2 1"></svg></div>' => [[0, 0, 100, 50]],
      '<div style="display:flex;flex-direction:column;width:100px"><svg class=m viewBox="0 0 2 1" style="align-self:center;max-width:60px"></svg></div>' => [[20, 0, 60, 30]],
      '<u class=m style="float:left"><span style="display:flex;height:80px"><canvas class=m width=100 height=50></canvas></span></u>' => [[0, 0, 160, 80], [0, 0, 160, 80]],
      '<u class=m style="float:left"><span style="display:flex;height:80px"><span class=m style="aspect-ratio:2"></span></span></u>' => [[0, 0, 160, 80], [0, 0, 160, 80]],
      '<u class=m style="float:left"><span style="display:flex;height:80px;align-items:start"><canvas class=m width=100 height=50></canvas></span></u>' => [[0, 0, 100, 80], [0, 0, 100, 50]]
    )
  end

  # …but a grid item's percentage height is of its grid area: of the row's, which is sized after the columns.
  it "sizes a grid's columns by a percentage height of its row, not of its own" do
    expect_boxes(
      '<div style="display:grid;width:300px;height:20px;grid-template-columns:auto 1fr"><canvas width=100 height=50 style="height:100%"></canvas><b class=m style="align-self:start">t</b></div>'                                                  => [[100, 0, 200, 22]],
      '<div style="display:grid;width:200px;height:40px;grid-template-columns:auto auto"><canvas width=100 height=50 style="height:100%"></canvas><b class=m style="align-self:start">t</b></div>'                                                 => [[145, 0, 55, 22]],
      '<div style="display:grid;width:300px;height:200px;grid-template-columns:auto auto;grid-auto-rows:min-content;align-content:start"><canvas width=100 height=50 style="height:100%"></canvas><b class=m style="align-self:start">t</b></div>' => [[195, 0, 105, 22]],
      '<div style="display:grid;width:300px;height:90px;grid-auto-rows:30px;grid-template-columns:auto 1fr"><canvas width=100 height=50 style="height:100%"></canvas><b class=m>t</b></div>'                                                       => [[60, 0, 240, 30]],
      '<div style="display:grid;width:300px;height:100px;grid-template-columns:auto 1fr"><u style="height:100%"><canvas width=100 height=50 style="height:100%"></canvas></u><b class=m>t</b></div>'                                               => [[200, 0, 100, 100]]
    )
  end

  # A COMPRESSIBLE replaced box asks for no room by a percentage size (CSS Sizing 3 §5.2.1) — but for what its minimums do.
  it 'compresses a replaced box of a percentage size' do
    expect_boxes(
      '<div style="width:40px"><u class=m style="float:left"><img class=m src=data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg== style="width:calc(100% + 20px)"></u></div>' => [[0, 0, 1, 26], [0, 0, 21, 21]],
      '<div style="width:40px"><u class=m style="float:left"><canvas class=m width=100 height=50 style="width:100%;min-width:60px"></canvas></u></div>' => [[0, 0, 60, 35], [0, 0, 60, 30]],
      '<div style="width:40px"><u class=m style="float:left"><canvas class=m width=100 height=50 style="max-width:100%"></canvas></u></div>' => [[0, 0, 40, 25], [0, 0, 40, 20]]
    )
  end

  # "…a cyclic percentage in the value of any max size property or preferred size property […] is resolved against zero when
  # calculating the min-content contribution in the corresponding axis. […] If the box also has a preferred aspect ratio,
  # then this min-content contribution is floored by any <length-percentage> minimum size from the opposite axis […]
  # transferred through the preferred aspect ratio" (§5.2.1): the 60 of a 30px minimum, the 50 of a `calc(50% + 50px)`. Chrome
  # and Firefox give the float 40 in each — and the third canvas 70, half of that and 50.
  it 'floors a compressed box by its minimum height, and by the length of a calc()' do
    expect_boxes(
      '<div style="width:40px"><u class=m style="float:left"><canvas class=m width=100 height=50 style="width:100%;min-height:30px"></canvas></u></div>'      => [[0, 0, 60, 35], [0, 0, 60, 30]],
      '<div style="width:40px"><u class=m style="float:left"><canvas class=m width=100 height=50 style="max-width:100%;min-height:30px"></canvas></u></div>'  => [[0, 0, 60, 35], [0, 0, 60, 30]],
      '<div style="width:40px"><u class=m style="float:left"><canvas class=m width=100 height=50 style="max-width:calc(50% + 50px)"></canvas></u></div>'       => [[0, 0, 50, 43], [0, 0, 75, 38]]
    )
  end

  # A video that has not come has no natural size, but the ratio of its `width` and `height` attributes, or of its
  # `aspect-ratio`: with neither side declared it is as wide as the room there is (Chrome 159 and Firefox 162, 2027-01-01).
  # An `<svg>` of an `aspect-ratio` alone as one, and one whose lines are vertical as tall as its own room.
  it 'lays a video of a ratio alone out as wide as the room there is' do
    expect_boxes(
      '<div style="position:relative;width:500px;height:400px"><video class=m style="position:absolute;top:0;left:0;right:10px;aspect-ratio:4/1;writing-mode:vertical-rl"></video></div>' => [[0, 0, 1600, 400]],
      '<div style="width:500px"><svg class=m style="float:left;aspect-ratio:4/1"></svg></div>'                                      => [[0, 0, 500, 125]],
      '<div style="width:500px;height:400px"><video class=m style="float:left;aspect-ratio:4/1;writing-mode:vertical-rl"></video></div>' => [[0, 0, 1600, 400]],
      '<div style="position:relative;width:500px;height:400px"><svg class=m viewBox="0 0 40 10" style="position:absolute;top:0;left:0;padding:6px;writing-mode:vertical-lr"></svg></div>' => [[0, 0, 1564, 400]],
      '<div style="width:500px"><video class=m width=100 height=50 style="width:auto;height:auto"></video></div>'                    => [[0, 0, 500, 250]],
      '<div style="width:500px"><video class=m style="display:block;aspect-ratio:4/1;padding:6px"></video></div>'                   => [[0, 0, 500, 134]],
      '<div style="width:500px"><video class=m style="float:left;aspect-ratio:auto 4/1"></video></div>'                             => [[0, 0, 500, 125]],
      '<div style="width:500px"><svg class=m viewBox="0 0 40 10" style="float:left"></svg></div>'                                  => [[0, 0, 500, 125]],
      '<div style="display:grid;grid-template-columns:200px"><video class=m style="aspect-ratio:4/1"></video></div>'                => [[0, 0, 200, 50]],
      '<div style="width:80px"><video class=m width=100 height=50 style="display:block;max-width:100%;height:auto"></video></div>' => [[0, 0, 80, 40]],
      '<div style="width:500px"><video class=m style="display:block"></video></div>'                                               => [[0, 0, 300, 150]]
    )
  end
end
