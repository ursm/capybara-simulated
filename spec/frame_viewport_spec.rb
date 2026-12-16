require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A nested browsing context's viewport is its container's content box — not the top window's. That
# is what makes a responsive component inside a narrow frame take its narrow branch, and it has to
# be true from the frame's very first script: everything here is what real Chrome reports for the
# same markup (read back with `--headless --dump-dom` over http, window 1024x768).
RSpec.describe 'frame viewport', engine_global: true do
  CHILD = <<~HTML
    <!DOCTYPE html>
    <html><head><style>
      body { margin: 0 }
      #r { width: 100%; height: 10px }
      #narrow { display: none }
      @media (max-width: 400px) { #narrow { display: block } }
    </style></head><body>
      <div id="r"></div><div id="narrow">N</div>
      <script>window.__atLoad = innerWidth + 'x' + innerHeight;</script>
    </body></html>
  HTML

  def session(parent_body)
    app = lambda {|env|
      body = env['PATH_INFO'] == '/child' ? CHILD : parent_body
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s = simulated_session(app)
    s.visit '/'
    s
  end

  def framed(frame_style = 'width:300px;height:150px;border:0')
    session(%(<!DOCTYPE html><html><body style="margin:0"><iframe src="/child" style="#{frame_style}"></iframe></body></html>))
  end

  it 'reports the container box as the frame window\'s size' do
    s = framed
    s.within_frame(0) do
      expect(s.evaluate_script('[innerWidth, innerHeight]')).to eq([300, 150])                    # Chrome: 300x150
      expect(s.evaluate_script('document.documentElement.clientWidth')).to eq(300)                # Chrome: 300
      expect(s.evaluate_script("document.getElementById('r').getBoundingClientRect().width")).to eq(300)
    end
  end

  it 'has the frame size already at load time' do
    # Seeded BEFORE the frame's document loads — a component that measures itself in a load-time
    # script (the common case) must not see the top window's size. Chrome: 300x150.
    s = framed
    s.within_frame(0) { expect(s.evaluate_script('window.__atLoad')).to eq('300x150') }
  end

  it 'evaluates the frame\'s own media queries against it' do
    s = framed
    s.within_frame(0) do
      expect(s.evaluate_script("matchMedia('(max-width: 400px)').matches")).to be(true)   # Chrome: true
      expect(s).to have_css('#narrow', text: 'N')                                        # revealed by the frame-width breakpoint
    end
    # The same page at the top level is 1024 wide, so the breakpoint does NOT fire there.
    top = session(CHILD)
    expect(top.evaluate_script("matchMedia('(max-width: 400px)').matches")).to be(false)
    expect(top).to have_no_css('#narrow', visible: true)
  end

  it 'reports an unrendered frame as a zero viewport' do
    # Chrome: a `display: none` iframe's window is 0x0 — and nothing inside it is clickable. Read
    # through `contentWindow` (as the Chrome probe did): Capybara can't switch into a hidden frame.
    s = framed('display:none')
    expect(s.evaluate_script("(w => [w.innerWidth, w.innerHeight])(document.querySelector('iframe').contentWindow)")).to eq([0, 0])
  end

  # …and its outer size the client window's, the one the top-level page is shown in (CSSOM View: `outerWidth` is "the
  # width of the client window"), shown or not, where its inner size is its container's: Chrome's and Firefox's `[1024,
  # 300]` and `[1024, 0]` (their outer height has the browser's chrome in it, which here there is none of).
  it "reports the client window as a frame window's outer size" do
    read = "(w => [w.outerWidth, w.innerWidth, w.outerHeight])(document.querySelector('iframe').contentWindow)"
    expect(framed.evaluate_script(read)).to eq([1024, 300, 768])
    expect(framed('display:none').evaluate_script(read)).to eq([1024, 0, 768])
  end

  # …and a removed frame's window, held on to, as none: its browsing context discarded, it has no viewport (Chrome:
  # `[0, 0]`).
  it 'reports a removed frame\'s window as a zero viewport' do
    s = framed
    got = s.evaluate_script(<<~JS)
      (() => {
        const f = document.querySelector('iframe'), w = f.contentWindow, before = [w.innerWidth, w.innerHeight];
        f.remove();
        return [before, [w.innerWidth, w.innerHeight]];
      })()
    JS
    expect(got).to eq([[300, 150], [0, 0]])
  end

  # …but one a navigation of the frame replaced keeps its size: a held `contentWindow` follows the navigable in Chrome
  # (its WindowProxy, `[300, 1024, true]`, as Firefox's), where here it is the old Window — which answers the container's
  # size still, and the client window's outer one.
  it "keeps a navigated frame's held window's size" do
    s = framed
    s.execute_script("window.w = document.querySelector('iframe').contentWindow; document.querySelector('iframe').src = '/child?2'")
    s.within_frame(0) { expect(s).to have_css('#r') }
    expect(s.evaluate_script("[w.innerWidth, w.outerWidth, w.matchMedia('(min-width: 100px)').matches]")).to eq([300, 1024, true])
  end

  it 'follows a window resize' do
    s = framed('width:50%;height:200px;border:0')
    s.within_frame(0) { expect(s.evaluate_script('innerWidth')).to eq(512) }

    s.current_window.resize_to(400, 300)

    s.within_frame(0) do
      expect(s.evaluate_script('innerWidth')).to eq(200)
      # The narrower container crosses the frame's own breakpoint.
      expect(s.evaluate_script("matchMedia('(max-width: 400px)').matches")).to be(true)
      expect(s).to have_css('#narrow', text: 'N')
    end
  end

  # A container a SCRIPT resizes gives its frame the new viewport at the next rendering update (HTML's resize steps), and
  # the frame's window fires `resize`: its media queries and its layout follow (Chrome: 300, and `(min-width: 250px)`
  # matching, after a 200px frame is made 300px).
  it 'follows its container when a script resizes it' do
    s = framed('width:200px;height:80px;border:10px solid')
    s.within_frame(0) do
      expect(s.evaluate_script('innerWidth')).to eq(200)
      s.execute_script("window.__resized = 0; addEventListener('resize', () => window.__resized++)")
    end
    s.execute_script("document.querySelector('iframe').style.width = '300px'")
    s.evaluate_script('RustyRacer.steps.runLoopStep(50, 50, false)')   # (…the rendering update)
    s.within_frame(0) do
      expect(s.evaluate_script('[innerWidth, document.documentElement.clientWidth]')).to eq([300, 300])
      expect(s.evaluate_script("matchMedia('(min-width: 250px)').matches")).to be(true)
      expect(s.evaluate_script("document.getElementById('r').getBoundingClientRect().width")).to eq(300)
      expect(s.evaluate_script('window.__resized')).to eq(1)
    end
  end

  # …and a container resized and resized back in one task, the frame read in between, has had its size changed all the
  # same: one `resize` at the update (HTML: "has had its width or height changed … since the last time these steps were
  # run"; Chrome and Firefox).
  it 'fires a resize for a container resized and back, read in between' do
    s = framed('width:200px;height:80px;border:0')
    s.within_frame(0) do
      s.execute_script("window.__resized = []; addEventListener('resize', () => window.__resized.push(innerWidth))")
    end
    widths = s.evaluate_script(<<~JS)
      (() => {
        const f = document.querySelector('iframe'), read = [];
        f.style.width = '300px';
        read.push(f.contentWindow.innerWidth);
        f.style.width = '200px';
        read.push(f.contentWindow.innerWidth);
        return read;
      })()
    JS
    expect(widths).to eq([300, 200])
    s.evaluate_script('RustyRacer.steps.runLoopStep(50, 50, false)')   # (…the rendering update)
    s.within_frame(0) do
      expect(s.evaluate_script('window.__resized')).to eq([200])
    end
  end

  # …and at once to whoever reads the frame in the same task, its `resize` and its lists' `change` waiting for the update:
  # `innerWidth`, `visualViewport`, `matchMedia`, `@media`, the viewport's and a container's units, and a box's place are
  # of the container's size now — each read first after a resize of its own, through one frame and through two. Chrome's
  # and Firefox's figures.
  it 'is the size its container has now to a read in the same task' do
    child = <<~HTML
      <!DOCTYPE html><style>
        body { margin: 0 }
        #v { width: 50vw; height: 1px }
        #m { width: 5px }
        @media (min-width: 250px) { #m { width: 9px } }
        #c { container-type: inline-size }
        #q { width: 10cqw; height: 1px }
        #p { position: fixed; right: 0; bottom: 0; width: 10px; height: 10px }
      </style><div id="v"></div><div id="m"></div><div id="c"><div id="q"></div></div><div id="p"></div>
      <script>
        window.seen = [];
        window.list = matchMedia('(min-width: 250px)');
        addEventListener('resize', () => seen.push('resize ' + innerWidth));
        list.onchange = e => seen.push('change ' + e.matches);
      </script>
    HTML
    pages = {
      '/child' => child,
      '/mid'   => '<!DOCTYPE html><body style="margin:0"><iframe src="/child" style="border:0;width:100vw;height:100vh"></iframe>'
    }
    page = '<!DOCTYPE html><iframe src="/child" style="border:0;width:200px"></iframe><iframe src="/mid" style="border:0;width:200px"></iframe>'
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'], page)]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const [near, outer] = document.querySelectorAll('iframe'), far = outer.contentDocument.querySelector('iframe');
        const style = (w, id) => w.getComputedStyle(w.document.getElementById(id)).width;
        const reads = [
          w => w.innerWidth,
          w => w.visualViewport.width,
          w => w.document.documentElement.clientWidth,
          w => w.list.matches,
          w => w.matchMedia('(min-width: 250px)').matches,
          w => style(w, 'm'),
          w => style(w, 'v'),
          w => style(w, 'q'),
          w => w.document.getElementById('v').offsetWidth,
          w => w.document.getElementById('p').getBoundingClientRect().x,
          w => (w.document.elementFromPoint(295, 145) || {}).id
        ];
        return [[near, near], [outer, far]].map(([resized, read]) => reads.map(f => {
          const w = read.contentWindow;
          resized.style.width = '200px';
          f(w);
          resized.style.width = '300px';
          return f(w);
        }).concat(read.contentWindow.seen.length));
      })()
    JS
    expect(got).to eq([[300, 300, 300, true, true, '9px', '150px', '30px', 150, 290, 'p', 0]] * 2)
    s.evaluate_script('RustyRacer.steps.runLoopStep(50, 50, false)')   # (…the rendering update)
    seen = "[document.querySelector('iframe').contentWindow.seen, document.querySelectorAll('iframe')[1].contentDocument.querySelector('iframe').contentWindow.seen]"
    expect(s.evaluate_script(seen)).to eq([['resize 300', 'change true']] * 2)
  end

  # …so a frame a script shows is one the next command finds its way in: what a `height: 100%` scroller under
  # `position: fixed` held was clipped to the 0x0 window the frame had hidden, and no element in it was visible.
  {
    'one shown'                     => ['display:none', "display = 'block'"],
    'one given a height'            => ['height:0', "height = '200px'"],
    'one in a container then shown' => ['', "parentNode.style.display = 'block'", 'display:none']
  }.each do |shape, (style, change, around)|
    it "lets a command into a frame a script has just resized: #{shape}" do
      child = '<!DOCTYPE html><body style="margin:0"><div style="position:fixed;inset:0;overflow:auto">' \
              '<button onclick="this.textContent = \'done\'">go</button></div>'
      page  = %(<!DOCTYPE html><div style="#{around}"><iframe src="/child" style="#{style}"></iframe></div>)
      s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/child' ? child : page]] })
      s.visit '/'
      s.execute_script("const f = document.querySelector('iframe'); f.#{change.start_with?('parent') ? '' : 'style.'}#{change}")
      s.within_frame(0) do
        s.find('button', wait: 0).click
        expect(s.find('button', wait: 0).text).to eq('done')
      end
    end
  end

  # A frame hidden has no viewport to be resized: no `resize` at it, and one as it is shown again only where it is
  # another size than it was (Chrome and Firefox). Its window keeps the size it had meanwhile, whatever its container is
  # given (Chrome: hidden at 200 it reads 200; Firefox's reads 0).
  it 'fires no resize at a frame its container hides' do
    s = framed('width:200px;height:80px;border:0')
    s.execute_script("const w = document.querySelector('iframe').contentWindow; window.seen = []; w.addEventListener('resize', () => seen.push(w.innerWidth))")
    seen = ["display = 'none'", "display = ''", "display = 'none'", "width = '300px'", "display = ''"].map {|change|
      s.execute_script("document.querySelector('iframe').style.#{change}")
      s.evaluate_script('RustyRacer.steps.runLoopStep(50, 50, false)')
      [s.evaluate_script('seen.slice()'), s.evaluate_script("document.querySelector('iframe').contentWindow.innerWidth")]
    }
    expect(seen).to eq([[[], 200], [[], 200], [[], 200], [[], 200], [[300], 300]])
  end

  # A window resize fires `resize` at the top window first, then — at its next rendering update — at a frame whose
  # container it moved (Chrome: top 800, then the frame 400), and none for a resize to the size it already has.
  it 'fires resize at the top window before its frames, and not for the same size' do
    s = framed('width:50%;height:200px;border:0')
    s.execute_script("window.top.__log = []; addEventListener('resize', () => top.__log.push('top ' + innerWidth))")
    s.within_frame(0) { s.execute_script("addEventListener('resize', () => top.__log.push('frame ' + innerWidth))") }
    # (…on a page with nothing scheduled, which runs no rendering update after it: `resize_to` runs the steps itself)
    s.current_window.resize_to(800, 600)
    s.current_window.resize_to(800, 600)
    expect(s.evaluate_script('top.__log')).to eq(['top 800', 'frame 400'])
  end

  # A page loaded into a window already resized gets no `resize` for it (Chrome): the size it loads at is no change.
  it 'fires no resize at a page loaded into a resized window' do
    app = lambda {|env|
      body = env['PATH_INFO'] == '/child' ? "<script>addEventListener('resize', () => top.__log.push('frame'))</script>" :
        %(<script>window.__log = []; addEventListener('resize', () => __log.push('top'))</script><iframe src="/child" style="width:50%"></iframe>)
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s = simulated_session(app)
    s.current_window.resize_to(900, 600)
    s.visit '/'
    3.times { s.evaluate_script('RustyRacer.steps.runLoopStep(50, 50, false)') }
    expect(s.evaluate_script('window.__log')).to eq([])
  end

  # A transform draws the frame elsewhere and sizes no viewport (Chrome: a 200x80 frame under `scale(0.5)` keeps an
  # `innerWidth` of 200).
  it 'is not resized by a transform on its container' do
    s = framed('width:200px;height:80px;border:0;transform:scale(0.5)')
    s.within_frame(0) { expect(s.evaluate_script('[innerWidth, innerHeight]')).to eq([200, 80]) }
  end

  # A frame that navigates gets a NEW realm, and the container's box has to be seeded into it as into the first: the
  # rebuild passed nothing, so after `click_link` inside a frame its window was 0x0 and a block in it 0 wide — and its
  # `frameElement` null. Which is the container from the document's first script on, in either build (Chrome).
  it 'keeps the container box across a navigation inside the frame' do
    pages = {
      '/' => '<!DOCTYPE html><body style="margin:0"><iframe src="/a" style="width:300px;height:150px;border:0"></iframe></body>',
      '/a' => '<!DOCTYPE html><body style="margin:0"><script>window.atLoad = frameElement && frameElement.localName</script><a href="/b">next</a></body>',
      '/b' => '<!DOCTYPE html><body style="margin:0"><script>window.atLoad = frameElement && frameElement.localName</script><div id="d">b</div></body>'
    }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]] })
    s.visit '/'
    s.within_frame(0) do
      expect(s.evaluate_script('window.atLoad')).to eq('iframe')
      s.click_link 'next'
      expect(s.evaluate_script('window.atLoad')).to eq('iframe')
      expect(s.evaluate_script("[innerWidth, innerHeight, document.getElementById('d').getBoundingClientRect().width]")).to eq([300, 150, 300])
      expect(s.evaluate_script('frameElement && frameElement.localName')).to eq('iframe')
    end
  end

  # The body of a framed document takes its margins from the frame's `marginwidth` / `marginheight` where it declares
  # none (HTML §15.3.2) — and as they change. Chrome: `<iframe marginheight=7 marginwidth=3>` puts the body's first
  # child at (3, 7).
  it "gives the framed body its container's marginwidth and marginheight" do
    pages = {
      '/' => '<!DOCTYPE html><body style="margin:0"><iframe id="f" src="/a" marginheight="7" marginwidth="3"></iframe></body>',
      '/a' => '<!DOCTYPE html><body><div id="d">a</div></body>'
    }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]] })
    s.visit '/'
    position = -> { s.within_frame(0) { s.evaluate_script("(r => [r.x, r.y])(document.getElementById('d').getBoundingClientRect())") } }
    expect(position.call).to eq([3, 7])
    s.execute_script("document.getElementById('f').setAttribute('marginwidth', '12')")
    expect(position.call).to eq([12, 7])
  end

  # …but only to a document of its container's origin: a sandboxed one (an opaque origin) sees null, as a cross-origin
  # one does (HTML §7.2.3.4) — while it loads too — and no page writes it (Chrome: a strict-mode write throws).
  it 'hides frameElement from a sandboxed document and lets no page write it' do
    kid = '<!DOCTYPE html><body><script>window.atLoad = String(frameElement)</script></body>'
    pages = {
      '/' => '<!DOCTYPE html><body><iframe id="s" sandbox="allow-scripts" src="/kid"></iframe><iframe id="o" src="/kid"></iframe></body>',
      '/kid' => kid
    }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]] })
    s.visit '/'
    s.within_frame('s') { expect(s.evaluate_script('[window.atLoad, String(frameElement)]')).to eq(%w[null null]) }
    s.within_frame('o') do
      expect(s.evaluate_script('window.atLoad')).to eq('[object HTMLIFrameElement]')
      expect(s.evaluate_script("(() => { 'use strict'; try { window.frameElement = 5; return 'wrote'; } catch (e) { return e.name; } })()")).to eq('TypeError')
      expect(s.evaluate_script('frameElement.id')).to eq('o')
    end
  end

  # The frame realms a page disposed — a frame removed, one navigated — go with the page, their marks as discarded too:
  # the next page counts none (the count a `defaultView` read gates its question on: navigables.rs `discardedRealms`).
  it 'forgets the realms a page disposed as the next one begins' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><iframe srcdoc="a"></iframe><iframe srcdoc="b"></iframe>']] })
    s.visit '/'
    s.execute_script("document.querySelectorAll('iframe')[0].remove(); document.querySelectorAll('iframe')[0].srcdoc = 'c'")
    expect(s.evaluate_script('__dom.discardedRealms[0]')).to be > 0
    s.visit '/'
    expect(s.evaluate_script('__dom.discardedRealms[0]')).to eq(0)
  end
end
