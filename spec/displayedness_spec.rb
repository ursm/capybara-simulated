require 'capybara/simulated'
require_relative 'support/session_teardown'

# `Node#visible?` is WebDriver's element displayedness (Selenium's `isDisplayed` atom), what Capybara filters every find
# by: every page here as Chrome 159 and Firefox 162 answer it through Capybara + Selenium alike.
RSpec.describe 'element displayedness' do
  # A page's body, and whether each `.m` of it is displayed, in tree order.
  DISPLAYEDNESS = [
    ['<div class=m style="height:5px;width:0;overflow:clip">x</div>', 'T'],
    ['<div class=m style="height:5px;width:0;overflow:auto">x</div>', 'T'],
    ['<div class=m style="height:0;width:0">x</div>', 'T'],
    ['<div class=m style="height:0"><p class=m style="position:absolute;width:9px;height:9px"></p></div>', 'TT'],
    ['<div style="height:0;overflow:hidden"><p class=m>x<b class=m>y</b></p></div>', 'ff'],
    ['<div style="height:0;overflow:auto"><p class=m>x</p></div>', 'f'],
    ['<div style="height:0;overflow:clip"><p class=m>x</p></div>', 'f'],
    ['<div style="height:0;overflow-y:hidden"><p class=m>x</p></div>', 'f'],
    ['<div style="height:0;overflow:hidden"><p class=m style="position:fixed;top:30px">x</p></div>', 'T'],
    ['<div style="height:0;overflow:hidden;position:relative"><p class=m style="position:absolute">x</p></div>', 'f'],
    ['<span style="overflow:hidden"><b class=m>x</b></span>', 'T'],
    ['<div style="overflow:hidden;height:0"><div style="display:contents"><b class=m>x</b></div></div>', 'f'],
    ['<div class=m style="display:contents">x</div>', 'T'],
    ['<div style="overflow:hidden;width:50px;height:20px;white-space:nowrap"><i style="display:inline-block;width:60px;height:5px"></i><b class=m>x</b></div>', 'f'],
    ['<div style="overflow:hidden;width:50px;height:20px"><p style="margin:0;height:30px">.</p><b class=m>x</b></div>', 'f'],
    ['<div style="overflow:auto;width:50px;height:20px"><p style="margin:0;height:30px">.</p><b class=m>x</b></div>', 'T'],
    ['<div style="overflow:clip;width:50px;height:20px"><p style="margin:0;height:30px">.</p><b class=m>x</b></div>', 'T'],
    ['<div style="overflow:hidden;width:50px;height:20px"><p class=m style="margin-left:-100px;width:50px">x</p></div>', 'f'],
    ['<div style="overflow:auto;width:50px;height:20px"><p class=m style="margin-left:-100px;width:50px">x</p></div>', 'f'],
    ['<p class=m style="position:absolute;left:-9999px">x</p>', 'f'],
    ['<p class=m style="position:absolute;top:-9999px">x</p>', 'f'],
    ['<p class=m style="position:fixed;left:-9999px">x</p>', 'f'],
    ['<p class=m style="position:absolute;left:9999px">x</p>', 'T'],
    ['<p class=m style="position:fixed;left:9999px">x</p>', 'f'],
    ['<p class=m style="position:fixed;top:9999px">x</p>', 'T'],
    ['<p class=m style="margin-top:9999px">x</p>', 'T'],
    ['<style>html{overflow:hidden}</style><p class=m style="position:absolute;left:9999px">x</p>', 'f'],
    ['<style>body{overflow:hidden}</style><p class=m style="position:absolute;left:9999px">x</p>', 'f'],
    ['<style>body{overflow:hidden}</style><p class=m style="margin-top:9999px">x</p>', 'f'],
    ['<style>html,body{overflow:hidden}body{height:0}</style><p class=m>x</p>', 'f'],
    ['<p class=m style="position:absolute;left:-500px;width:100px">x<b class=m style="position:absolute;left:600px">y</b></p>', 'TT'],
    ['<a class=m style="display:block;text-indent:-9999px">x<b class=m>y</b></a>', 'Tf'],
    ['<p class=m style="transform:translateX(-5000px)">x</p>', 'f'],
    ['<div class=m style="position:fixed;left:0;top:0;width:200px;transform:translateX(-100%)">x<b class=m>y</b></div>', 'Tf'],
    ['<p class=m style="transform:scale(0)">x</p>', 'T'],
    ['<p class=m style="opacity:0">x<b class=m style="opacity:1">y</b></p>', 'ff'],
    ['<p class=m style="filter:opacity(0)">x</p>', 'T'],
    ['<style>@keyframes a{from{opacity:0}to{opacity:0}}</style><p class=m style="animation:a 100s">x</p>', 'f'],
    ['<p class=m style="visibility:hidden">x<b class=m style="visibility:visible">y</b></p>', 'fT'],
    ['<p class=m style="display:none">x<b class=m>y</b></p>', 'ff'],
    ['<b class=m style="position:absolute;width:1px;height:1px;margin:-1px;padding:0;overflow:hidden;clip:rect(0,0,0,0);border:0">x</b>', 'T'],
    ['<b style="position:absolute;width:1px;height:1px;margin:-1px;padding:0;overflow:hidden;clip:rect(0,0,0,0);border:0"><i class=m>x</i></b>', 'T'],
    ['<b class=m style="display:block;clip-path:inset(50%)">x</b>', 'T'],
    ['<div class=m style="content-visibility:hidden">x<b class=m>y</b></div>', 'TT'],
    ['<div class=m hidden=until-found>x<b class=m>y</b></div>', 'TT'],
    ['<details class=m><summary class=m>s<b class=m>b</b></summary><p class=m>x<b class=m>y</b></p></details>', 'TTTff'],
    ['<details><summary class=m>s</summary><summary class=m>t</summary></details>', 'TT'],
    ['<details open><summary class=m>s</summary><p class=m>x</p></details>', 'TT'],
    ['<select class=m><option class=m>a<option class=m hidden>b<option class=m style="display:none">c<optgroup class=m label=g><option class=m>d</optgroup></select>', 'TTTTTT'],
    ['<select class=m style="display:none"><option class=m>a</select>', 'ff'],
    ['<select class=m style="opacity:0"><option class=m>a</select>', 'fT'],
    ['<select class=m style="visibility:hidden"><option class=m>a</select>', 'ff'],
    ['<select multiple size=2 class=m><option class=m>a<option class=m>b<option class=m>c<option class=m>d</select>', 'TTTTT'],
    ['<datalist class=m><option class=m>a</datalist>', 'ff'],
    ['<option class=m>a</option>', 'f'],
    ['<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" width=50 height=50 usemap="#a"><map name=a class=m><area class=m shape=rect coords="0,0,10,10" href=#><area class=m shape=rect coords="60,60,70,70"><area class=m shape=circle coords="5,5,5"><area class=m shape=poly coords="0,0,9,0,0,9"><area class=m shape=default><area class=m><area class=m coords="1,1,9,9"></map>', 'TTfTTTff'],
    ['<map name=zz class=m><area class=m shape=rect coords="0,0,10,10"></map>', 'ff'],
    ['<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" style="display:none" usemap="#a"><map name=a class=m><area class=m shape=default></map>', 'ff'],
    ['<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" style="opacity:0" width=5 height=5 usemap="#a"><map name=a class=m><area class=m shape=default></map>', 'ff'],
    ['<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" width=50 height=50 usemap="#a"><map name=a class=m>text<b class=m>b</b></map>', 'TT'],
    ['<input class=m type=hidden><input class=m type=HIDDEN>', 'ff'],
    ['<input type=file class=m style="opacity:0;position:absolute">', 'f'],
    ['<noscript class=m style="display:block">x</noscript>', 'f'],
    ['<style>body{display:none}</style><p class=m>x</p><script>document.body.className=\'m\';document.documentElement.className=\'m\'</script>', 'TTf'],
    ['<p>x</p><script>document.body.className=\'m\';document.documentElement.className=\'m\'</script>', 'TT'],
    ['<style>body{opacity:0}</style><p class=m>x</p><script>document.body.className=\'m\';document.documentElement.className=\'m\'</script>', 'TTf'],
    ['<a class=m href=#><b class=m style="float:left;width:5px;height:5px"></b></a>', 'TT'],
    ['<style>.q:before{content:"";display:inline-block;width:9px;height:9px}</style><i class="m q"></i>', 'T'],
    ['<i class=m style="padding:3px"></i><i class=m style="border:1px solid"></i><i class=m style="padding-left:3px"></i>', 'TTT'],
    ['<div style="max-height:1px;overflow:hidden"><p class=m style="margin:0">x<b class=m>z</b></p></div>', 'TT'],
    ['<div id=s style="height:30px;overflow:auto"><p class=m style="margin:0;height:20px">x</p><p class=m style="height:500px">y</p></div><script>s.scrollTop=400</script>', 'TT'],
    ['<div id=s style="height:30px;overflow:hidden"><p class=m style="margin:0;height:20px">x</p><p class=m style="height:500px">y</p></div><script>s.scrollTop=400</script>', 'fT'],
    ['<p class=m>x</p><p style="height:5000px"></p><script>scrollTo(0,3000)</script>', 'T'],
    ['<div style="overflow:hidden;width:50px;height:20px"><p style="margin:0;height:30px">.</p><div style="overflow:auto;height:20px"><b class=m>x</b><p style="height:99px"></p><b class=m>x</b></div></div>', 'ff'],
    ['<div id=h class=m><b class=m slot=a>a</b><b class=m>b</b></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<slot name=a></slot>\'</script>', 'TTf'],
    ['<div id=h class=m><b class=m>b</b></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<div style="overflow:hidden;height:0"><slot></slot></div>\'</script>', 'TT'],
    ['<div id=h class=m><b class=m>b</b></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<div style="opacity:0"><slot></slot></div>\'</script>', 'TT'],
    ['<div id=h class=m></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<i>zz</i>\'</script>', 'T'],
    # …what a fixed scroller reaches by scrolling, though the page never does
    ['<div style="position:fixed;inset:0;overflow:auto"><form style="width:700px;margin:0 auto"><div style="height:1500px"></div><button class=m style="width:100%">go</button></form></div>', 'T'],
    ['<aside style="position:fixed;top:0;right:0;bottom:0;width:250px;overflow:auto"><div style="height:1500px"></div><a class=m href="#">link</a></aside>', 'T'],
    ['<dialog id=d style="width:900px;height:200px;overflow:auto"><div style="height:600px"></div><button class=m style="float:left">go</button></dialog><script>d.showModal()</script>', 'T'],
    ['<div style="position:fixed;inset:0;overflow:auto"><div style="height:1500px"></div><div style="height:100px;overflow:auto"><div style="height:500px"></div><button class=m>go</button></div></div>', 'T'],
    ['<div style="position:fixed;inset:0;overflow:hidden"><div style="height:1500px"></div><button class=m>go</button></div>', 'f'],
    ['<div style="position:fixed;top:0;left:-300px;width:250px;height:100px;overflow:auto"><button class=m>go</button></div>', 'f'],
    # …and an icon as wide as the box that shrinks to fit it
    ['<a class=m href="#" style="display:inline-block"><svg class=m viewBox="0 0 20 20" style="width:100%"></svg></a>', 'TT'],
    # …and what is set back past the page's top left corner by what is beside or around it, whose own styles say nothing of it
    ['<div style="margin-left:-500px;width:100px"><p class=m>x</p></div>', 'f'],
    ['<p style="margin-bottom:-500px">a</p><p class=m>x</p>', 'f'],
    ['<p style="margin-bottom:-50%;width:1px">a</p><p class=m>x</p>', 'f'],
    ['<style>i::before{content:"a";display:block;margin-bottom:-500px}</style><i></i><p class=m>x</p>', 'f'],
    ['<i style="float:left;width:50px;margin-right:-500px">a</i><b class=m>x</b>', 'T'],
    ['<div id=h><b class=m>b</b></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<div style="position:absolute;left:-999px"><slot></slot></div>\'</script>', 'f'],
    ['<div id=h style="position:absolute;left:-999px"></div><b class=m>b</b><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<i>zz</i>\'</script>', 'T'],
    ['<svg style="overflow:visible" width=50 height=20><text x=-500 y=10 class=m>x</text></svg>', 'f'],
    ['<div style="display:flex;width:10px;justify-content:flex-end"><i style="flex:none;width:400px"></i><b class=m style="flex:none;width:10px;order:-1">x</b></div>', 'f'],
    ['<div style="display:flex;width:10px;justify-content:center"><b class=m style="flex:none;width:10px">x</b><i style="flex:none;width:900px"></i></div>', 'f'],
    ['<div style="display:flex;width:10px;justify-content:space-around"><b class=m style="flex:none;width:10px">x</b><i style="flex:none;width:900px"></i></div>', 'T'],
    ['<div style="display:flex;flex-wrap:wrap-reverse;height:10px;width:40px"><i style="width:40px;height:90px"></i><b class=m style="width:40px;height:9px">x</b></div>', 'f'],
    ['<button style="height:10px;display:block;margin-top:0"><div class=m>a</div><div style="height:500px"></div></button>', 'T'],
    ['<div style="height:10px;align-content:end"><b class=m>x</b><p style="height:200px"></p></div>', 'T'],
    ['<div style="width:300px;text-align:right;white-space:nowrap"><b class=m>x</b><i style="display:inline-block;width:900px"></i></div>', 'T'],
    ['<div style="width:40px;height:0;line-height:0"><b class=m>x</b></div>', 'T'],
    # …and what is of no size: its own box has no area, and nothing in it has one, or text, that its overflow does not hide
    ['<a class=m href=#></a>', 'f'],
    ['<a class=m href=#><!--c--></a>', 'f'],
    ['<div class=m></div>', 'f'],
    ['<div class=m style="height:5px;width:0;overflow:hidden">x</div>', 'f'],
    ['<div class=m style="height:0"><p class=m style="margin:0"><b class=m></b></p></div>', 'fff'],
    ['<div class=m style="height:0;overflow:hidden"><p class=m style="position:absolute;width:9px;height:9px"></p></div>', 'fT'],
    ['<div class=m style="height:0;overflow:hidden"><p class=m style="position:absolute;width:9px;height:9px">x</p></div>', 'fT'],
    ['<div class=m style="display:contents"></div>', 'f'],
    ['<p class=m style="transform:scale(0);height:10px"></p>', 'f'],
    ['<p class=m style="transform:scale(0);overflow:hidden">x</p>', 'f'],
    ['<input class=m style="display:block;width:0;height:0;padding:0;border:0"><input class=m type=checkbox style="width:0;height:0;margin:0"><input type=file class=m style="width:0">', 'fff'],
    ['<svg class=m width=20 height=20><symbol class=m id=s><rect class=m width=5 height=5 /></symbol><use class=m href="#s"/></svg><svg class=m><use class=m href="#nope"/></svg>', 'TffTTf'],
    ['<svg class=m width=0 height=0><rect class=m width=5 height=5 /></svg>', 'fT'],
    ['<img class=m src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" width=0>', 'f'],
    ['<div class=m style="overflow:hidden;height:0;width:100px"><b class=m style="position:absolute">x</b></div>', 'fT'],
    ['<style>.q:before{content:"x"}</style><i class="m q"></i><i class="m q" style="display:block;height:0"></i>', 'Tf'],
    ['<div id=h class=m style="height:0"></div><script>h.attachShadow({mode:\'open\'}).innerHTML=\'<i>zz</i>\'</script>', 'f']
  ].freeze

  def page_session(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 8px }</style>#{body}"
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  def displayed(session) = session.all('.m', visible: :all, wait: 0).map { _1.visible? ? 'T' : 'f' }.join

  it "is the WebDriver atom's" do
    app     = ->(env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!doctype html><meta charset=utf-8>#{DISPLAYEDNESS[env['QUERY_STRING'].to_i].first}"]] }
    session = simulated_session(app)
    got     = DISPLAYEDNESS.each_with_index.map {|(body, _), i|
      session.visit "/?#{i}"
      [body, displayed(session)]
    }
    expect(got).to eq(DISPLAYEDNESS)
  end

  it 'follows what changes the size and the place of an element' do
    session = page_session('<div id="box" style="height:0;overflow:hidden"><p class="m">x</p></div>')
    expect(displayed(session)).to eq('f')
    session.execute_script("box.style.height = 'auto'")
    expect(displayed(session)).to eq('T')
    session.execute_script("box.style.cssText = 'position:absolute;left:-999px'")
    expect(displayed(session)).to eq('f')
    session.execute_script("box.style.cssText = 'height:20px;overflow:hidden'; box.prepend(document.createElement('hr')); box.firstChild.style.height = '30px'")
    expect(displayed(session)).to eq('f')
    session.execute_script('box.scrollTop = 99')
    expect(displayed(session)).to eq('T')
  end

  # (…an answer is kept for as long as nothing has moved)
  it 'follows a scroll, an animation and the viewport' do
    session = page_session(<<~HTML)
      <div id="s" style="height:30px;overflow:hidden"><p class="m" style="margin:0;height:30px">x</p><p style="height:500px"></p></div>
      <p class="m" id="faded">x</p>
      <p class="m" id="carried">x</p>
      <p class="m" style="position:fixed;top:0;left:50vw;margin-left:-600px;width:100px">x</p>
    HTML
    expect(displayed(session)).to eq('TTTT')
    session.execute_script('s.scrollTop = 100')
    expect(displayed(session)).to eq('fTTT')
    session.execute_script(<<~JS)
      faded.animate([{opacity: 0}, {opacity: 0}], {duration: 1e6});
      carried.animate([{transform: 'translateX(-9999px)'}, {transform: 'translateX(-9999px)'}], {duration: 1e6});
    JS
    expect(displayed(session)).to eq('fffT')
    session.execute_script('document.getAnimations().forEach((a) => a.cancel()); s.scrollTop = 0')
    expect(displayed(session)).to eq('TTTT')
    session.current_window.resize_to 600, 600
    expect(displayed(session)).to eq('TTTf')
  end

  # (…asked on a Fiber's small stack, where Capybara filters what it finds as it is taken)
  it 'is asked of an element however deep' do
    deep = 3000
    ['display:block', 'display:flex', 'display:grid', 'display:inline-block', 'float:left', 'position:absolute;transform:translateX(0)'].each do |css|
      session = page_session("<style>div { #{css} }</style>#{'<div>' * deep}<a href='#' id='link'>link</a>#{'</div>' * deep}")
      session.find('#link').click
      expect(session.find('a')).to be_visible
    end

    session = page_session("#{'<ul><li>' * deep}<a href='#' id='link'>link</a>#{'</li></ul>' * deep}")
    Fiber.new { session.find('#link').click }.resume
    expect(session.evaluate_script('location.hash + document.activeElement.id')).to eq('link')
  end

  it "is asked of a frame's own viewport" do
    session = page_session('<iframe style="width:100px;height:50px" srcdoc="<p class=m>x</p><p class=m style=position:fixed;left:150px>y</p>"></iframe>')
    session.within_frame(0) { expect(displayed(session)).to eq('Tf') }
  end

  it 'filters what a find gives' do
    session = page_session('<div style="height:0;overflow:hidden"><a href="#">menu</a></div><a href="#">link</a><button style="opacity:0">go</button>')
    expect(session.all('a').map(&:text)).to eq(['link'])
    expect(session).to have_no_button('go')
    expect(session).to have_button('go', visible: :hidden)
  end
end
