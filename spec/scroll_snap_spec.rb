require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSS Scroll Snap 1: a scroll container of a `scroll-snap-type` ends every scroll where a box in it of a
# `scroll-snap-align` is aligned in its snapport — its scrollport less its `scroll-padding`, which a scroll into view
# aligns to as well. The figures are Chrome 158's and Firefox 146's, which agree unless said.
RSpec.describe 'scroll snapping' do
  def page_of(html)
    page = "<!DOCTYPE html><meta charset=utf-8><style>body { margin: 0 } .s { overflow: auto; width: 100px; height: 100px }</style>#{html}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  # The offset `.s` is at after each of `steps`, scripts run in turn with `s` it.
  def offsets(html, *steps, axis: 'scrollLeft')
    session = page_of(html)
    steps.map {|step| session.evaluate_script("(() => { const s = document.querySelector('.s'); #{step}; return s.#{axis} })()") }
  end

  def carousel(type, slides, style = '')
    "<div class=s style=\"display:flex;scroll-snap-type:#{type};#{style}\">#{slides.map {|slide| "<div style=\"flex:none;width:100px;#{slide}\"></div>" }.join}</div>"
  end

  let(:start) { 'scroll-snap-align:start' }

  it 'ends a scroll at the nearest slide of a mandatory carousel' do
    page = carousel('x mandatory', [start] * 4)
    expect(offsets(page, 's.scrollLeft = 130', 's.scrollTo(160, 0)', 's.scrollTo({left: 390})', 's.scrollLeft = 1000')).to eq([100, 200, 300, 300])
    expect(offsets(page, 's.children[2].scrollIntoView({inline: "center"})', 's.children[1].scrollIntoView({inline: "end"})')).to eq([200, 100])
  end

  it 'goes the way a scroll by an offset asks, and no further than a slide that stops it' do
    page = carousel('x mandatory', [start] * 4)
    expect(offsets(page, 's.scrollBy(30, 0)', 's.scrollBy(30, 0)', 's.scrollBy(60, 0)', 's.scrollBy(-30, 0)', 's.scrollBy(-70, 0)')).to eq([100, 200, 300, 200, 100])
    page = carousel('x mandatory', [start, "#{start};scroll-snap-stop:always", start, start])
    expect(offsets(page, 's.scrollBy(300, 0)', 's.scrollBy(-300, 0)', 's.scrollTo(300, 0)')).to eq([100, 0, 300])
  end

  it 'aligns by the snapport and the scroll margin' do
    slide = 'width:80px;margin-right:10px;scroll-snap-align:center'
    page  = carousel('x mandatory', [slide] * 4, 'scroll-padding:0 5px')
    expect(offsets(page, 's.scrollBy(150, 0)', 's.scrollBy({left: -90})', 's.scrollBy(1, 0)')).to eq([170, 80, 170])
    slides = [nil, 'scroll-margin-left:15px', nil, 'width:100px'].map {|style| "width:60px;#{start};#{style}" }
    page   = carousel('x mandatory', slides, 'scroll-padding-left:20px')
    expect(offsets(page, 's.scrollLeft = 110', 's.scrollLeft = 20')).to eq([100, 25])
  end

  it 'snaps in proximity alone where the container asks no more' do
    page = "<div class=s style=\"scroll-snap-type:y proximity\"><div style=\"height:200px\"></div><div style=\"height:50px;#{start}\"></div><div style=\"height:350px\"></div></div>"
    steps = [225, 230, 235, 260, 180, 160].map {|v| "s.scrollTop = #{v}" }
    expect(offsets(page, *steps, axis: 'scrollTop')).to eq([200, 200, 235, 260, 200, 160])
  end

  # …near being near where the scroll asks to go, past the end too, not near where that leaves it.
  it 'goes as far as asked past the last slide of a proximity container' do
    tail = '<div style="flex:none;width:20px"></div></div>'
    page = carousel('x proximity', [start] * 3).sub(%r{</div>\z}, tail)
    expect(offsets(page, 's.scrollLeft = s.scrollWidth', 's.scrollLeft = 220', 's.scrollBy(-500, 0)', 's.scrollBy(500, 0)')).to eq([220, 200, 0, 220])
    page = "<div class=s style=\"scroll-snap-type:y proximity\"><div style=\"margin:12px;height:90px;#{start}\"></div></div>"
    expect(offsets(page, *[14, 40, 46, 162].map {|v| "s.scrollTop = 0; s.scrollTop = #{v}" }, axis: 'scrollTop')).to eq([12, 12, 14, 14])
  end

  it 'leaves an area larger than the snapport anywhere within it' do
    page = "<div class=s style=\"height:50px;scroll-snap-type:y mandatory\"><div style=\"height:100px;#{start}\"></div>" \
           "<div style=\"overflow:hidden;height:300px\"><div style=\"height:100px;#{start}\"></div></div></div>"
    # (…the inner scroller's area is its own. Firefox goes back to 0, the area's start, though 50 shows nothing but it)
    expect(offsets(page, 's.scrollTop = 20', 's.scrollTop = 130', axis: 'scrollTop')).to eq([20, 50])
    # …one out of sight in the other axis as well
    aside = "<div style=\"flex:none;width:80px;height:76px;#{start}\"></div><div style=\"flex:none;width:70px\"></div><div style=\"flex:none;width:40px;height:160px;#{start}\"></div>"
    page  = "<div class=s style=\"display:flex;align-items:start;overflow:hidden;scroll-snap-type:y mandatory\">#{aside}</div>"
    expect(offsets(page, '', 's.scrollTop = 60', axis: 'scrollTop')).to eq([0, 60])
    # …which draws no scroll to it from there
    below = "<div style=\"flex:none;width:120px\"></div><div style=\"flex:none;width:50px;height:160px;margin:12px 0;#{start}\"></div>"
    page  = "<div class=s style=\"display:flex;align-items:start;overflow:hidden;scroll-snap-type:y mandatory\">#{below}</div>"
    expect(offsets(page, '', 's.scrollTop = 5', 's.scrollTop = 30', 's.scrollTop = 0', axis: 'scrollTop')).to eq([0, 5, 30, 0])
    # …and a scroll by an offset stays at the edge of one it is at
    tall = "<div style=\"height:100px;#{start}\"></div><div style=\"height:250px;#{start}\"></div>"
    page = "<div class=s style=\"overflow:hidden;scroll-snap-type:y mandatory\">#{tall}</div>"
    expect(offsets(page, *(['s.scrollBy(0, 90)'] * 5), 's.scrollBy(0, -90)', axis: 'scrollTop')).to eq([100, 190, 250, 250, 250, 160])
    page = page.sub('height:100px;', 'height:160px;')
    expect(offsets(page, 's.scrollTop = 60', 's.scrollBy(0, 5)', axis: 'scrollTop')).to eq([60, 160])
    # …anywhere in it, however near the next is
    page = page.sub('height:250px;', 'height:20px;')
    expect(offsets(page, 's.scrollBy(0, 20)', 's.scrollBy(0, 25)', axis: 'scrollTop')).to eq([20, 45])
    # …and past the start of one out of sight
    aside = "<div style=\"flex:none;height:40px;width:90px;margin-top:150px;#{start}\"></div><div style=\"flex:none;width:30px\"></div><div style=\"flex:none;height:190px;width:60px;#{start}\"></div>"
    page  = "<div class=s style=\"display:flex;align-items:start;overflow:hidden;scroll-snap-type:y mandatory\">#{aside}</div>"
    expect(offsets(page, 's.scrollBy(0, -20)', axis: 'scrollTop')).to eq([0])
    # …and through a layout that lets it scroll further
    page = '<div class=s style="display:flex;scroll-snap-type:x proximity"><div style="flex:none;width:160px;scroll-snap-align:end;scroll-margin:8px"></div><div style="flex:none"></div></div>'
    expect(offsets(page, '', 's.children[1].style.width = "90px"')).to eq([0, 0])
  end

  # …where a scroll past its end comes back to that, but one short of its start does not go on to it (Chrome's does, to one
  # alone in its container), and one that a slide stops on the way ends there.
  it 'takes a scroll back to an area larger than the snapport, and on to none' do
    slide = ->(height, style) { "<div style=\"height:#{height}px;#{style}\"></div>" }
    page  = "<div class=s style=\"overflow:hidden;scroll-snap-type:y mandatory\">#{slide.(100, start)}#{slide.(100, "#{start};scroll-snap-stop:always")}#{slide.(400, start)}</div>"
    expect(offsets(page, 's.scrollBy(0, 250)', 's.scrollBy(0, 250)', axis: 'scrollTop')).to eq([100, 350])
    page = "<div class=s style=\"overflow:hidden;scroll-snap-type:y proximity\">#{slide.(150, start) * 2}#{slide.(100, 'scroll-snap-align:end;scroll-margin:10px')}#{slide.(300, '')}</div>"
    expect(offsets(page, 's.scrollTop = 260', 's.scrollTop = 320', axis: 'scrollTop')).to eq([260, 310])
  end

  # (Chrome's: Firefox goes to [0, 150])
  it 'keeps the area one axis snaps to in sight as the other snaps' do
    boxes = [[0, 0], [120, 0], [0, 150], [140, 180]]
    boxes = boxes.map {|x, y| "<div style=\"position:absolute;left:#{x}px;top:#{y}px;width:100px;height:100px;#{start}\"></div>" }
    session = page_of("<div class=s style=\"position:relative;scroll-snap-type:both mandatory\">#{boxes.join}</div>")
    ends = ->(x, y) { session.evaluate_script("(() => { const s = document.querySelector('.s'); s.scrollTo(#{x}, #{y}); return [s.scrollLeft, s.scrollTop] })()") }
    expect(ends.call(130, 40)).to eq([120, 0])
    expect(ends.call(60, 170)).to eq([140, 180])
  end

  it 'reads the axes and the edges in the writing mode of the container' do
    page = carousel('inline mandatory', [start] * 4, 'direction:rtl')
    expect(offsets(page, 's.scrollLeft = -130', 's.scrollLeft = -160')).to eq([-100, -200])
    slides = "<div style=\"width:90px;#{start}\"></div>" * 3
    page   = "<div class=s style=\"writing-mode:vertical-rl;scroll-snap-type:block mandatory\">#{slides}</div>"
    expect(offsets(page, 's.scrollLeft = -30', 's.scrollLeft = -80', 's.scrollLeft = -140')).to eq([0, -90, -170])
  end

  it 'snaps what a layout makes, and again to the slide it rests at' do
    page = carousel('x mandatory', ['', start, start, start])
    expect(offsets(page, '', 's.scrollLeft = 200', 's.children[0].style.width = "160px"')).to eq([100, 200, 260])
    page = carousel('x mandatory', [start] * 4)
    expect(offsets(page, 's.scrollLeft = 200', 's.children[2].remove()')).to eq([200, 200])
    page = carousel('none', [start] * 4)
    expect(offsets(page, 's.scrollLeft = 130', 's.style.scrollSnapType = "x mandatory"')).to eq([130, 100])
  end

  # (…a script that goes on by steps to the end gets there)
  it 'takes a proximity container on by steps, with no slide ahead' do
    page = "<div class=s style=\"scroll-snap-type:y proximity\"><div style=\"height:100px;#{start}\"></div><div style=\"height:900px\"></div></div>"
    expect(offsets(page, *(['s.scrollBy(0, 20)'] * 4), 's.scrollBy(0, -10)', axis: 'scrollTop')).to eq([20, 40, 60, 80, 70])
    page = page.sub('proximity', 'mandatory')
    expect(offsets(page, *(['s.scrollBy(0, 20)'] * 2), axis: 'scrollTop')).to eq([0, 0])
  end

  it 'stays where it is through a layout that leaves it as it was' do
    page = "#{carousel('x proximity', [start] * 4)}<div id=e></div>"
    steps = ['s.scrollLeft = 100; s.scrollBy(20, 0)', 'e.append("more")', 's.children[2].style.color = "red"', 's.children[0].style.width = "110px"']
    expect(offsets(page, *steps)).to eq([120, 120, 120, 110])
  end

  it 'snaps by the type it was just given, whatever was read before' do
    page = carousel('none', ['', start, start, start])
    expect(offsets(page, 's.offsetWidth; s.style.scrollSnapType = "x mandatory"')).to eq([100])
    named = '<style>.on { scroll-snap-type: x mandatory }</style>'
    expect(offsets(named + page.sub('scroll-snap-type:none;', ''), 's.offsetWidth; s.classList.add("on")')).to eq([100])
  end

  it 'snaps by a type however it is written' do
    page = carousel('none', ['', start, start, start]).sub('scroll-snap-type:none;', '')
    expect(offsets("<style>.s { scroll-snap-t\\79 pe: x mandatory }</style>#{page}", '')).to eq([100])
    expect(offsets("<style>.s { color: red }</style>#{page}", 's.offsetWidth; document.styleSheets[1].cssRules[0].style.cssText = "scroll-snap-type: x mandatory"')).to eq([100])
    animate = 's.offsetWidth; s.animate([{scrollSnapType: "x mandatory"}, {scrollSnapType: "x mandatory"}], {duration: 1, fill: "forwards"})'
    expect(offsets(page, animate)).to eq([100])
  end

  it 'snaps in the axis a scroll is in alone' do
    page = "<div class=s style=\"scroll-snap-type:both proximity\"><div style=\"width:400px;height:400px\">" \
           "<div style=\"margin-left:20px;width:100px;height:100px;#{start}\"></div></div></div>"
    expect(offsets(page, 's.scrollLeft = 350; s.scrollTop = 200', 's.scrollLeft = 35; s.scrollTop = 5')).to eq([300, 35]) # Firefox: 20
  end

  # …in both, a tile of a grid as well shown where the other axis took another keeping neither from its place (Chrome's
  # figures; Firefox goes to where a tile wider than the container is aligned).
  it 'snaps to a tile in each axis' do
    grid = lambda {|tile|
      '<div class=s style="scroll-snap-type:both mandatory"><div style="display:grid;width:max-content;' \
        "grid:repeat(6, #{tile[1]}px) / repeat(4, #{tile[0]}px)\">#{'<div style="scroll-snap-align:end"></div>' * 24}</div></div>"
    }
    expect(offsets(grid.([170, 60]), 's.scrollTo(0, 120)', 's.scrollTo(200, 120)', axis: 'scrollTop')).to eq([140, 140])
    expect(offsets(grid.([150, 100]), 's.scrollTo(0, 9999)', 's.scrollTo(0, 200)', axis: 'scrollTop')).to eq([500, 200])
    # …and tiles larger than the container both ways (Firefox's figures too)
    expect(offsets(grid.([130, 140]).gsub('align:end', 'align:start'), 's.scrollTo(290, 460)', 's.scrollTo(9999, 9999)', axis: 'scrollTop')).to eq([460, 740])
  end

  # A scroll far past the end of a proximity container snaps to nothing, though the last slide is as near its place there as
  # it gets, and slides added are none it follows that one past.
  it 'rests at no slide past the end' do
    slides = '<div style="flex:none;width:60px;scroll-snap-align:start"></div>'
    page   = "<div class=s style=\"display:flex;scroll-snap-type:x proximity\">#{slides * 5}</div>"
    more   = "s.insertAdjacentHTML('beforeend', '#{slides * 6}')"
    expect(offsets(page, 's.scrollLeft = 9999', more)).to eq([200, 180])
    expect(offsets(page, 's.scrollLeft = 197', more)).to eq([200, 240])
  end

  # A tile taken out of a grid, or put in, moves the others across it: the scroll does not follow those (Chrome's and
  # Firefox's figures).
  it 'follows no neighbour of a tile that is gone' do
    grid   = lambda {|type, rows, columns, width|
      "<div class=s style=\"scroll-snap-type:#{type} mandatory\"><div style=\"display:grid;width:max-content;" \
        "grid:repeat(#{rows}, 60px) / repeat(#{columns}, #{width}px)\">#{'<div style="scroll-snap-align:start"></div>' * (rows * columns)}</div></div>"
    }
    remove = 's.firstElementChild.firstElementChild.remove()'
    expect(offsets(grid.('x', 2, 2, 110), '', remove)).to eq([0, 0])
    expect(offsets(grid.('both', 3, 3, 60), 's.scrollTo(60, 60)', remove, axis: 'scrollTop')).to eq([60, 60])
    # …nor one it was scrolled to in the other axis, which it does not snap in
    expect(offsets(grid.('x', 5, 3, 110), 's.scrollTop = 120', remove)).to eq([0, 0])
    insert = lambda {|at| "const tile = s.firstElementChild.children[#{at}]; tile.before(tile.cloneNode())" }
    expect(offsets(grid.('x', 6, 3, 60), 's.scrollTo(0, 120)', insert.(6))).to eq([0, 0])
    expect(offsets(grid.('y', 6, 3, 110), 's.scrollTo(220, 0)', insert.(0), axis: 'scrollTop')).to eq([0, 0])
  end

  # Tiles aligned where the container is already, each in an axis: it stays, though neither is in sight with the other.
  it 'stays where each axis is at a tile of its own' do
    page = '<div class=s style="scroll-snap-type:both mandatory"><div style="display:grid;width:max-content;grid:240px 130px / 240px 240px">' \
           '<div></div><div style="scroll-snap-align:end"></div><div style="scroll-snap-align:end"></div><div></div></div></div>'
    expect(offsets(page, '', "s.style.width = '120px'", axis: 'scrollTop')).to eq([0, 0])
  end

  it 'rests at the focused one of two slides in one place' do
    column = "height:100px;width:40px;#{start}"
    page = "<div class=s style=\"scroll-snap-type:y mandatory\"><div style=\"height:100px;#{start}\"></div>" \
           "<div style=\"display:flex;align-items:start\"><div id=a style=\"#{column}\"></div><div id=b tabindex=0 style=\"#{column}\"></div></div><div style=\"height:300px\"></div></div>"
    move = 's.scrollTop = 100; b.focus({preventScroll: true}); a.style.marginTop = "30px"'
    expect(offsets(page, move, axis: 'scrollTop')).to eq([100])
    expect(offsets(page, move.sub('b.focus({preventScroll: true})', ''), axis: 'scrollTop')).to eq([130])
  end

  it 'aligns what is scrolled into view within the scroll padding' do
    page = '<div class=s style="scroll-padding:20px 0 10px"><div style="height:200px"></div><div class=t style="height:50px"></div><div style="height:350px"></div></div>'
    steps = %w[start end center nearest].map {|block| "s.scrollTop = 0; document.querySelector('.t').scrollIntoView({block: '#{block}'})" }
    expect(offsets(page, *steps, axis: 'scrollTop')).to eq([180, 160, 170, 160])
  end

  # What the layout brings to where it snaps scrolls there, though no script asks where it is: a `scroll`, then a
  # `scrollend`, by the rendering update's own layout (Chrome 159, Firefox 162).
  describe 'by the layout of a rendering update' do
    listening = "<script>told = []; for (const type of ['scroll', 'scrollend']) addEventListener(type, (e) => told.push(type + ' ' + (e.target.id || 'page')), true)</script>"
    slides    = '<div id=first style="height:50px"></div><div style="height:100px;scroll-snap-align:start"></div><div style="height:300px"></div>'
    box       = "<div id=box class=s style=\"scroll-snap-type:y mandatory\">#{slides}</div>"
    {
      'a box as the page loads'  => box,
      'the page as it loads'     => "<style>html { scroll-snap-type: y mandatory }</style>#{slides}<div style=\"height:3000px\"></div>",
      'a box inserted'           => "<p id=p></p><script>onload = () => setTimeout(() => { p.innerHTML = '#{box.gsub("'", '')}'; }, 50)</script>",
      'a box shown'              => "<div id=o style=\"display:none\">#{box}</div><script>onload = () => setTimeout(() => { o.style.display = ''; }, 50)</script>",
      'a box that comes to snap' => "#{box.sub('scroll-snap-type:y mandatory', '')}<script>onload = () => setTimeout(() => { box.style.scrollSnapType = 'y mandatory'; }, 50)</script>",
      'a box whose content grew' => "#{box.sub('height:50px', 'height:0')}<script>onload = () => setTimeout(() => { first.style.height = '50px'; }, 50)</script>"
    }.each do |what, html|
      it "fires the scroll events of #{what}" do
        session = page_of(listening + html)
        name    = what.start_with?('the page') ? 'page' : 'box'
        20.times { session.evaluate_script('told.length') < 2 ? sleep(0.05) : break }
        expect(session.evaluate_script('told')).to eq(["scroll #{name}", "scrollend #{name}"])
      end
    end

    # …but not in contents that are skipped, which snap as they are shown, or as a script asks for the geometry of what is in
    # them: of anything else, nothing lays them out (a `content-visibility: auto` box's far away the same).
    {
      'a closed <details>'           => ["<details id=o>#{box}</details>", 'o.open = true'],
      '`content-visibility: hidden`' => ["<div id=o style=\"content-visibility:hidden\">#{box}</div>", "o.style.contentVisibility = 'visible'"],
      '`hidden=until-found`'         => ["<div id=o hidden=until-found>#{box}</div>", 'o.hidden = false'],
      '`content-visibility: auto`'   => ["<div style=\"height:5000px\"></div><div id=o style=\"content-visibility:auto\">#{box}</div>", 'scrollTo(0, 5000)']
    }.each do |what, (html, show)|
      it "fires those of a box in #{what} once it is shown" do
        session = page_of("#{listening}#{html}<script>onload = () => setTimeout(() => { told.push('shown'); #{show}; }, 100)</script>")
        20.times { session.evaluate_script('told').count {|t| !t.end_with?('page') } < 3 ? sleep(0.05) : break }
        expect(session.evaluate_script('told') - ['scroll page', 'scrollend page']).to eq(['shown', 'scroll box', 'scrollend box'])
      end

      {'box.scrollTop' => 50, "getComputedStyle(box).height && 'read'" => 'read', "first.offsetTop + 'read'" => /read/}.each do |read, answer|
        it "fires those of a box in #{what} once a script reads `#{read}`" do
          session = page_of("#{listening}<p id=p>beside</p>#{html}<script>onload = () => setTimeout(() => { p.offsetHeight; o.offsetHeight; setTimeout(() => { told.push('read'); answer = #{read}; }, 50); }, 50)</script>")
          20.times { session.evaluate_script('told.length') < 3 ? sleep(0.05) : break }
          expect(session.evaluate_script('told')).to eq(['read', 'scroll box', 'scrollend box'])
          expect(session.evaluate_script('answer')).to match(answer)
        end
      end

      # (…Chrome 159; Firefox 162 for the far one alone, the others as they are shown)
      it "fires those of a box in #{what} as something in it is scrolled into view" do
        session = page_of("#{listening}#{html}<script>onload = () => setTimeout(() => { told.push('asked'); first.nextSibling.scrollIntoView(); }, 100)</script>")
        20.times { session.evaluate_script('told').count {|t| !t.end_with?('page') } < 3 ? sleep(0.05) : break }
        expect(session.evaluate_script('told') - ['scroll page', 'scrollend page']).to eq(['asked', 'scroll box', 'scrollend box'])
        expect(session.evaluate_script('box.scrollTop')).to eq(50)
      end
    end

    # …and nothing is done to one there meanwhile: its content gone and back, it is where it was, with no scroll told
    # (Chrome 159, Firefox 162).
    it 'keeps the place of a box whose content is gone and back while nobody sees it' do
      session = page_of("#{listening}<p id=p>beside</p><details id=o open>#{box}</details>")
      step    = ->(script) { session.execute_script(script); session.driver.browser.advance_virtual_clock_ms(100) }
      step.('box.scrollTop = 170')
      step.('o.open = false')
      step.('told.length = 0; slides = [...box.children]; box.replaceChildren(); p.offsetHeight')
      step.('box.append(...slides); p.offsetHeight')
      step.('o.open = true')
      expect(session.evaluate_script('[told.length, box.scrollTop]')).to eq([0, 50])
    end

    # …but one that is seen goes to its start as it is emptied, and tells of it (Chrome 159, Firefox 162).
    it 'fires them as a box is emptied' do
      session = page_of("#{listening}#{box}")
      step    = ->(script) { session.execute_script(script); session.driver.browser.advance_virtual_clock_ms(100) }
      step.('box.scrollTop = 170')
      step.('told.length = 0; box.replaceChildren()')
      expect(session.evaluate_script('[told, box.scrollTop]')).to eq([['scroll box', 'scrollend box'], 0])
    end

    # A range's rects are read of all it selects (Chrome 159; Firefox 162 of what is where it starts).
    {'ends in' => 'first.nextSibling, 0', 'goes past' => 'after, 0'}.each do |what, last|
      it "fires those of a box in a closed <details> as the rects of a range that #{what} it are read" do
        session = page_of("#{listening}<p id=p>beside</p><details>#{box.sub('start"></div>', 'start">slide</div>')}</details><p id=after></p>")
        session.execute_script("const range = document.createRange(); range.setStart(p, 0); range.setEnd(#{last.sub('nextSibling, 0', 'nextSibling, 1')}); range.getBoundingClientRect()")
        session.driver.browser.advance_virtual_clock_ms(100)
        expect(session.evaluate_script('told')).to eq(['scroll box', 'scrollend box'])
      end
    end

    # What is scrolled into view in a frame scrolls nothing round a frame that is skipped (Chrome 159, Firefox 162).
    it 'leaves a box in a closed <details> where a frame in it scrolls something into view' do
      frame   = '<iframe id=f srcdoc="<div style=height:900px></div><p id=t>t</p>"></iframe>'
      session = page_of("#{listening}<details id=o>#{box.sub('start"></div>', "start\">#{frame}</div>")}</details>")
      session.execute_script("f.contentDocument.getElementById('t').scrollIntoView()")
      session.driver.browser.advance_virtual_clock_ms(100)
      expect(session.evaluate_script("told.filter((t) => t.endsWith('box'))")).to eq([])
      expect(session.evaluate_script('f.contentWindow.scrollY')).to be > 0
      expect(session.evaluate_script('box.scrollTop')).to eq(50)
    end
  end

  # (…each change of it, not the first alone: Chrome 159, Firefox 162)
  it 'follows the box it snapped to as its transform changes, and changes again' do
    slide   = '<div style="height:100px;scroll-snap-align:start"></div>'
    session = page_of(%(<div class=s style="scroll-snap-type:y mandatory">#{slide * 4}<div style="height:500px"></div></div>))
    tops    = ['', 'translateY(20px)', 'translateY(50px)', 'translateY(-10px)', 'none'].map {|transform|
      session.execute_script("const s = document.querySelector('.s'); #{transform.empty? ? 's.scrollTop = 100' : "s.children[1].style.transform = '#{transform}'"}")
      session.driver.browser.advance_virtual_clock_ms(100)
      session.evaluate_script("document.querySelector('.s').scrollTop")
    }
    expect(tops).to eq([100, 120, 150, 90, 100])
  end
end
