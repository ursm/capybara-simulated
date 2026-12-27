# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# The images `content` and `list-style-image` show (ext/csim_native/src/content_images.rs; CSS Generated Content 3 §1.1, CSS
# Lists 3 §3): each an inline replaced element in its generated box, and one alone on an element in place of its contents.
# None was shown. Every figure is Chrome 159's (16px Arimo) and Firefox 162's, whose lines of such text are 24px tall where
# Chrome's are 25, but where a comment gives them apart.
RSpec.describe 'the images of content and list-style-image' do
  svg   = ->(attributes) { %(<svg xmlns="http://www.w3.org/2000/svg" #{attributes}><rect width="50%" height="100%" fill="red"/><rect x="50%" width="50%" height="100%" fill="blue"/></svg>) }
  files = {
    '/r.svg'     => svg['width="30" height="20"'],
    '/tall.svg'  => svg['width="80" height="60"'],
    '/ratio.svg' => svg['viewBox="0 0 40 20"'],
    '/none.svg'  => svg['']
  }

  define_method(:page) do |body, css = ''|
    session = simulated_session(->(env) {
      file = files[env['PATH_INFO']]
      next [200, {'content-type' => 'image/svg+xml'}, [file]] if file
      next [404, {}, []] unless env['PATH_INFO'] == '/'

      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0;width:256px;font:16px/20px sans-serif}#{css}</style>#{body}"]]
    })
    session.visit '/'
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    session
  end

  # …of each element with an id: where its first text is from its left edge, and how tall it is.
  def lines(session)
    session.evaluate_script(<<~JS)
      Object.fromEntries([...document.querySelectorAll('[id]')].map(el => {
        const range = document.createRange();
        range.selectNodeContents(el.firstChild);
        const box = el.getBoundingClientRect();
        return [el.id, [range.getBoundingClientRect().x - box.x, box.height]];
      }))
    JS
  end

  # …and the size of each.
  def sizes(session)
    session.evaluate_script(<<~JS)
      Object.fromEntries([...document.querySelectorAll('[id]')].map(el => [el.id, [el.offsetWidth, el.offsetHeight]]))
    JS
  end

  it 'stand in the line of a generated box, or in the box it makes' do
    session = page(<<~HTML, <<~CSS)
      <div id=one>text</div><div id=two>text</div><div id=block>text</div><div id=sized>text</div><div id=ignored>text</div>
      <div id=float>text</div><div id=flex>text</div><div id=wide>text</div><div id=narrow>text</div><div id=dense>text</div>
      <div id=failed>text</div><div id=gradient>text</div>
    HTML
      #one::before { content: url(r.svg) } #two::before { content: url(r.svg) url(r.svg) }
      #block::before { content: url(r.svg); display: block }
      #sized::before { content: url(r.svg); display: inline-block; width: 60px; height: 40px }
      #ignored::before { content: url(r.svg); width: 60px; height: 40px }
      #float::before { content: url(r.svg); float: left }
      #flex { display: flex; gap: 5px } #flex::before { content: url(r.svg) }
      #wide::before { content: url(ratio.svg) } #narrow::before { content: url(ratio.svg); display: inline-block; width: 40px }
      #dense::before { content: image-set(url(r.svg) 2x) }
      #failed::before { content: url(missing.svg) }
      #gradient::before { content: linear-gradient(red, blue) }
    CSS
    # (…a gradient, which has no size, one of none: Firefox's — Chrome's puts the text on a line after it)
    expect(lines(session)).to eq(
      'one' => [30, 25], 'two' => [60, 25], 'block' => [0, 45], 'sized' => [60, 40], 'ignored' => [30, 25], 'float' => [30, 20],
      'flex' => [35, 25], 'wide' => [0, 153], 'narrow' => [40, 25], 'dense' => [15, 20], 'failed' => [0, 20], 'gradient' => [0, 20]
    )
  end

  it 'mark a list item, whose first line is as tall as the marker beside it' do
    session = page(<<~HTML, <<~CSS)
      <li id=outside>text</li><li id=tall>text</li><li id=nested>text<ul><li>in</li></ul></li><li id=typeless>text</li><li id=large>text</li>
      <li id=content>text</li><li id=failed>text</li><li id=plain>text</li>
    HTML
      li { margin-left: 100px; list-style: decimal } ul { list-style: none; margin: 0; padding: 0 }
      #outside { list-style-image: url(r.svg) } #tall, #nested { list-style-image: url(tall.svg) }
      #nested li { list-style: none }
      #typeless { list-style: none url(r.svg) }
      #large::marker { font-size: 40px; line-height: 40px }
      #content { list-style-position: inside } #content::marker { content: url(r.svg) }
      #failed { list-style: inside square url(missing.svg) } #plain { list-style: inside square }
    CSS
    found = lines(session)
    # (…one that did not load as its `list-style-type`)
    expect(found.delete('failed')).to eq(found.delete('plain'))
    expect(found).to eq(
      'outside' => [0, 25], 'tall' => [0, 65], 'nested' => [0, 85], 'typeless' => [0, 25], 'large' => [0, 40], 'content' => [30, 25]
    )
  end

  # The marker of an image is it and a space (CSS Lists 3 §3.2), and one with no size of its own is of 0.4em: Firefox's 6.4px,
  # Chrome's 7, where §3.3 has "a default object size of 1em square". Chrome's is 7px from the text, Firefox's 6.4.
  it 'are a marker with a space after it, of 0.4em where they have no size' do
    session = page(<<~HTML, 'li { list-style-position: inside }')
      <li id=sized style="list-style-image:url(r.svg)">text</li><li id=unsized style="list-style-image:url(none.svg)">text</li>
      <li id=ratio style="list-style-image:url(ratio.svg)">text</li><li id=gradient style="list-style-image:linear-gradient(red,blue)">text</li>
      <span style="white-space:pre" id=space> </span>
    HTML
    space = session.evaluate_script('space.getBoundingClientRect().width')
    lines(session).slice('sized', 'unsized', 'ratio', 'gradient').zip([30, 6.4, 6.4, 6.4]) do |(id, (x, _)), size|
      expect(x).to be_within(0.05).of(size + space), id
    end
  end

  # (…none.svg is 300x150 there, but one of a ratio alone goes by the width of the marker: nothing, or its text's)
  it 'without a size make a line no taller, in an outside marker' do
    session = page(<<~HTML, 'li { margin-left: 100px } .c::marker { content: url(ratio.svg) } #text::marker { content: "a" url(ratio.svg) } #whole::marker { content: url(none.svg) }')
      <li id=ratio class=c>text</li><li id=text>text</li><li id=whole>text</li><li id=gradient style="list-style-image:linear-gradient(red,blue)">text</li>
      <li id=listed style="list-style-image:url(none.svg)">text</li>
    HTML
    expect(lines(session).transform_values(&:last)).to eq('ratio' => 20, 'text' => 20, 'whole' => 155, 'gradient' => 20, 'listed' => 20)
  end

  it 'replace the contents of an element, sized as a replaced element is' do
    session = page(<<~HTML, '.c { content: url(r.svg) }')
      <div id=div class=c>text <b id=inner>bold</b></div><span id=span class=c>text</span><h1 id=h1 class=c>text</h1><img id=img class=c alt=alt>
      <div id=wide class=c style="width:60px">text</div><div id=boxed class=c style="padding:5px;border:2px solid">text</div>
      <div style="width:15px"><div id=most class=c style="max-width:100%">text</div></div><table id=table class=c><tr><td>cell</table>
      <div id=unsized style="content:url(none.svg)">text</div><div id=ratio style="content:url(ratio.svg);width:80px">text</div>
      <div id=alternative style="content:url(r.svg) / 'alt'">text</div><div id=failed style="content:url(missing.svg)">text</div>
      <div id=gradient style="content:linear-gradient(red,blue)">text</div><video id=video class=c></video>
    HTML
    # (…a video's as any element's: Chrome — Firefox shows it as it is)
    expect(sizes(session)).to eq(
      'div' => [30, 20], 'inner' => [0, 0], 'span' => [30, 20], 'h1' => [30, 20], 'img' => [30, 20], 'wide' => [60, 40], 'boxed' => [44, 34],
      'most' => [15, 10], 'table' => [30, 20], 'unsized' => [300, 150], 'ratio' => [80, 40], 'alternative' => [30, 20], 'failed' => [0, 0],
      'gradient' => [0, 0], 'video' => [30, 20]
    )
    expect(session.find('#div').text).to eq('')
    expect(session.evaluate_script('[div.innerText, inner.checkVisibility(), document.elementFromPoint(3, 3).id]')).to eq(['', false, 'div'])
  end

  it 'leave an element of other content, of no box or that the browser draws as it is' do
    session = page(<<~HTML, '.c { content: url(r.svg) }')
      <div id=two style="content:url(r.svg) url(r.svg)">text</div><div id=string style="content:'other'">text</div><div id=none style="content:none">text</div>
      <div class=c style="display:contents"><i id=contents>text</i></div><fieldset id=fieldset class=c style="width:100px;margin:0;border:0;padding:0">text</fieldset>
      <canvas id=canvas class=c width=50 height=10></canvas><button id=button class=c style="width:70px;height:22px">text</button>
      <iframe id=iframe class=c width=50 height=10 style="border:0"></iframe>
    HTML
    found = sizes(session)
    expect(found.delete('contents').last).to be > 0
    expect(found).to eq(
      'two' => [256, 20], 'string' => [256, 20], 'none' => [256, 20], 'fieldset' => [100, 20], 'canvas' => [50, 10], 'button' => [70, 22], 'iframe' => [50, 10]
    )
    expect(session.find('#two').text).to eq('text')
  end

  it 'come and go with the style, and size what shows them as they load' do
    session = page('<div id=a>text</div><img id=b src=tall.svg>', '.c { content: url(r.svg) } .g::before { content: url(tall.svg) }')
    found   = session.evaluate_async_script(<<~JS)
      const done = arguments[0], read = () => [a.offsetWidth, a.offsetHeight, b.offsetWidth, b.offsetHeight].join();
      const steps = [
        () => { a.className = b.className = 'c'; }, () => { a.className = 'g'; b.className = ''; }, () => { a.className = ''; }
      ];
      const found = [read()];
      (function next() {
        const step = steps.shift();
        if (!step) return done(found);
        step();
        setTimeout(() => { found.push(read()); next(); }, 300);
      })();
    JS
    expect(found).to eq(%w[256,20,80,60 30,20,30,20 256,65,80,60 256,20,80,60])
  end

  it 'size a box already laid out as they load, and as one takes the place of another' do
    session = page(<<~HTML, <<~CSS)
      <b id=early></b><b id=swap class=one></b><script>early.offsetWidth</script>
    HTML
      b { display: inline-block }
      #early::before { content: url(tall.svg) }
      .one::before { content: url(r.svg) } .two::before { content: url(tall.svg) } .both::before { content: url(tall.svg) url(r.svg) }
    CSS
    expect(session.evaluate_script('early.offsetWidth')).to eq(80)
    expect(session.evaluate_script("['one', 'two', 'both', 'one'].map(name => { swap.className = name; return swap.offsetWidth })")).to eq([30, 80, 110, 30])
  end

  it 'are fetched for a marker that alone names one' do
    session = page('<ul><li id=item>x</li></ul>', '#item::marker { content: url(tall.svg) }')
    # (64 in Firefox)
    expect(session.evaluate_script('item.offsetHeight')).to eq(65)
  end

  it 'leave no cell between the lines of a table whose cells they replace' do
    session = page('<div id=text>text<table><tr><td>cell<td>two</table>end</div>', 'td { content: url(r.svg) }')
    expect(session.evaluate_script('text.innerText')).to eq("text\nend")
  end

  it 'are painted' do
    session = page(<<~HTML, <<~CSS)
      <div id=element>text</div><div id=before></div><li id=marker></li><div id=item></div>
    HTML
      body > * { position: absolute; left: 0; height: 40px; width: 200px; line-height: 0 }
      #element { content: url(r.svg); width: 60px; height: 40px; object-fit: contain; top: 0 }
      #before { top: 40px } #before::before { content: url(r.svg) }
      #marker { top: 80px; left: 100px; list-style: none url(r.svg) }
      #item { top: 120px; display: flex; justify-content: end } #item::after { content: url(tall.svg) }
    CSS
    image = Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
    # (…the marker's a space before the item, wherever the font puts that: 2 to 7px)
    points = {[10, 20] => :red, [50, 20] => :blue, [10, 50] => :red, [20, 50] => :blue, [40, 50] => :none, [73, 90] => :red, [88, 90] => :blue, [100, 90] => :none, [110, 130] => :none, [130, 130] => :red, [190, 130] => :blue}
    names  = {[255, 0, 0] => :red, [0, 0, 255] => :blue, [255, 255, 255] => :none}
    expect(points.keys.to_h {|(x, y)| [[x, y], names[image[x, y].first(3)]] }).to eq(points)
  end
end
