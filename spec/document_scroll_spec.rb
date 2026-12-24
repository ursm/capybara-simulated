# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# Where a navigation leaves a document scrolled: HTML "scroll to the fragment" — a fragment navigation's, a load's — and
# the scroll position a session history entry keeps, which a traversal and a reload restore. Every figure is Chrome 159's
# and Firefox 162's, measured 2026-12-24, but where they are said to part.
RSpec.describe 'where a navigation scrolls a document' do
  head = <<~HTML
    <!doctype html><meta charset="utf-8">
    <style>body { margin: 0 } #sp { height: 5000px } #t { position: absolute; top: 2000px; left: 0; width: 100px; height: 50px }</style>
    <script>
      window.log = [];
      for (const type of ['popstate', 'hashchange', 'DOMContentLoaded', 'load']) addEventListener(type, () => log.push(type + ':' + Math.round(scrollY)));
    </script>
  HTML
  plain = "#{head}<a id=l href=\"#t\">go</a><div id=sp><div id=t tabindex=-1>T</div></div>"

  let(:pages) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html;charset=utf-8'}, [pages[env['PATH_INFO']] || plain]]
    })
  }

  def scroll = session.evaluate_script('Math.round(scrollY)')
  def log    = session.evaluate_script('log')
  def target = session.evaluate_script("document.querySelector(':target')?.id")

  describe 'a fragment navigation' do
    it 'scrolls to its target, between the popstate and the hashchange it fires' do
      session.visit('/')
      session.execute_script('log.length = 0')
      session.find('#l').click
      poll_until { log.last.to_s.start_with?('hashchange') }
      # (…Firefox's popstate after the scroll; HTML's and Chrome's before)
      expect(log).to eq(['popstate:0', 'hashchange:2000'])
      expect([scroll, target, session.evaluate_script('document.activeElement.id')]).to eq([2000, 't', 't'])
    end

    it 'scrolls as the script that navigated runs: to an element, to no unknown one, to the top for an empty fragment or a "top"' do
      session.visit('/')
      scrolled = session.evaluate_script("['t', 'nope', 'TOP', 't', ''].map((hash) => (location.hash = hash, scrollY))")
      expect(scrolled).to eq([2000, 2000, 0, 2000, 0])
    end

    it 'scrolls to an element whose id is "top" where there is one' do
      pages['/'] = "#{plain}<p id=top style=\"position:absolute;top:1500px;margin:0\">x"
      session.visit('/')
      expect(session.evaluate_script("(location.hash = 'top', scrollY)")).to eq(1500)
    end

    it 'scrolls again for the fragment it is at' do
      session.visit('/')
      session.find('#l').click
      session.execute_script('scrollTo(0, 0)')
      session.find('#l').click
      expect(scroll).to eq(2000)
    end

    it 'leaves the room scroll-margin and scroll-padding ask' do
      pages['/'] = plain.sub('</style>', 'html { scroll-padding-top: 30px } #t { scroll-margin-top: 20px }</style>')
      session.visit('/')
      expect(session.evaluate_script("(location.hash = 't', scrollY)")).to eq(1950)
    end

    it 'scrolls every scroller around the target' do
      pages['/'] = <<~HTML
        #{head}<div style="height:2000px"></div>
        <div id=s style="height:100px;overflow:auto"><div style="height:900px"></div><p id=u style="margin:0">u</p><div style="height:900px"></div></div>
        <div style="height:3000px"></div>
      HTML
      session.visit('/')
      expect(session.evaluate_script("(location.hash = 'u', [scrollY, s.scrollTop])")).to eq([2000, 900])
    end

    # (…Chrome's, and the text's: CSSOM View scrolls the documents of ancestor navigables too; Firefox leaves the page at 0)
    it 'scrolls a frame, and the page to it' do
      pages['/'] = <<~HTML
        <!doctype html><body style="margin:0"><div style="height:2000px"></div>
        <iframe src="/f" style="width:300px;height:300px;border:10px solid"></iframe><div style="height:3000px"></div>
      HTML
      session.visit('/')
      expect(session.evaluate_script("(frames[0].location.hash = 't', [scrollY, frames[0].scrollY])")).to eq([2010, 2000])
    end

    it 'is no pushState' do
      session.visit('/')
      expect(session.evaluate_script("(history.pushState(null, '', '#t'), [scrollY, document.querySelector(':target')])")).to eq([0, nil])
    end
  end

  # HTML's ancestor revealing algorithm.
  describe 'a target something hides' do
    before do
      pages['/'] = <<~HTML
        #{head}<div style="height:2000px"></div>
        <details id=d><summary id=s>s</summary><p id=inside>content</p></details>
        <div id=h hidden=until-found><p id=found>content</p></div>
        <div id=x hidden><p id=lost>content</p></div>
        <div style="height:3000px"></div>
        <script>addEventListener('beforematch', (e) => log.push([e.type, e.target.id, e.target.hidden, e.bubbles, e.cancelable, scrollY]))</script>
      HTML
      session.visit('/')
      session.execute_script('log.length = 0')
    end

    it 'is revealed by opening a closed details, but for its summary' do
      expect(session.evaluate_script("(location.hash = 's', [scrollY === s.offsetTop, d.open])")).to eq([true, false])
      expect(session.evaluate_script("(location.hash = 'inside', [scrollY === inside.offsetTop, d.open])")).to eq([true, true])
    end

    it 'is revealed by showing a hidden=until-found, after its beforematch' do
      expect(session.evaluate_script("(location.hash = 'found', [scrollY === found.offsetTop, h.hasAttribute('hidden')])")).to eq([true, false])
      expect(log.grep(Array)).to eq([['beforematch', 'h', 'until-found', true, false, 0]])
      expect(session.evaluate_script("(scrollTo(0, 0), location.hash = 'lost', [scrollY, x.hidden])")).to eq([0, true])
    end

    it 'is revealed as the document loads' do
      session.visit('/?load#found')
      expect(session.evaluate_script("[scrollY === found.offsetTop, h.hasAttribute('hidden')]")).to eq([true, false])
    end

    # (…HTML: "If ancestorToReveal's hidden attribute is not in the Hidden Until Found state, then return"; Chrome, not Firefox)
    it 'is left as it is where a beforematch handler made it hidden for good' do
      session.execute_script("h.addEventListener('beforematch', () => { h.hidden = true }); location.hash = 'found'")
      expect(session.evaluate_script("[scrollY, h.getAttribute('hidden')]")).to eq([0, ''])
    end

    it 'is left as it is where a beforematch handler removed it' do
      session.execute_script("window.box = h; h.addEventListener('beforematch', () => box.remove()); location.hash = 'found'")
      expect(session.evaluate_script("[scrollY, box.getAttribute('hidden')]")).to eq([0, 'until-found'])
    end
  end

  describe 'a load' do
    # (…scrolled by the time DOMContentLoaded fires: Firefox; Chrome by the load alone)
    it 'scrolls to its fragment' do
      session.visit('/#t')
      expect([scroll, target, log]).to eq([2000, 't', ['DOMContentLoaded:2000', 'load:2000']])
    end

    # (…HTML tries it until the parser stops, and no more: Chrome and Firefox both go on to what a module script or a
    # DOMContentLoaded listener inserted — Firefox scrolling there as the load is done — and part on what comes later)
    {
      'a DOMContentLoaded listener' => "addEventListener('DOMContentLoaded', () => { add(); if (!sessionStorage.seen) scrollTo(0, 77); sessionStorage.seen = 1; })",
      'a module script'             => 'add()'
    }.each do |what, script|
      it "scrolls to its fragment's element #{what} inserted" do
        pages['/'] = <<~HTML
          #{head}<script>const add = () => { document.body.insertAdjacentHTML('beforeend', '<div id=t tabindex=-1></div>') }</script>
          <div id=sp></div><script#{' type="module"' if what.include?('module')}>#{script}</script>
        HTML
        session.visit('/#t')
        expect([scroll, target, session.evaluate_script('document.activeElement.id')]).to eq([2000, 't', 't'])
        # (…a reload's is where the entry was left, its target element the target all the same)
        session.execute_script('scrollTo(0, 500)')
        session.refresh
        expect([scroll, target]).to eq([500, 't'])
      end
    end

    it 'scrolls to no element a task after its DOMContentLoaded inserted' do
      pages['/'] = <<~HTML
        #{head}<div id=sp></div><script>
          addEventListener('DOMContentLoaded', () => setTimeout(() => document.body.insertAdjacentHTML('beforeend', '<div id=t></div>')))
        </script>
      HTML
      session.visit('/#t')
      poll_until { session.evaluate_script("document.getElementById('t') !== null") }
      expect([scroll, target]).to eq([0, nil])
    end

    it 'has nothing to scroll to for a "top", or an unknown one' do
      session.visit('/#top')
      expect(scroll).to eq(0)
      session.visit('/?b#nope')
      expect(scroll).to eq(0)
    end

    it 'ends at a target its scripts moved, or made room to scroll to' do
      pages['/'] = <<~HTML
        #{head}<div id=g></div><p id=u style="margin:0">u</p><div id=more></div>
        <script>addEventListener('DOMContentLoaded', () => { g.style.height = '500px'; more.style.height = '4000px' })</script>
      HTML
      session.visit('/#u')
      expect(scroll).to eq(500)
    end

    # (…Firefox's; Chrome's fragment goes over a script's scroll until the load)
    it 'stays where a script scrolled it since' do
      pages['/'] = plain.sub('</script>', "addEventListener('DOMContentLoaded', () => scrollTo(0, 77))</script>")
      session.visit('/#t')
      expect(scroll).to eq(77)
    end

    it "scrolls a frame's document" do
      pages['/'] = '<!doctype html><iframe src="/f#t"></iframe>'
      session.visit('/')
      expect(session.evaluate_script('frames[0].scrollY')).to eq(2000)
    end
  end

  describe 'a traversal within the document' do
    # (…2300: HTML's and Firefox's; Chrome's entry kept the 2000 its navigation scrolled to)
    it 'scrolls to where the entry was left, after its popstate' do
      session.visit('/')
      session.find('#l').click
      session.execute_script("scrollTo(0, 2300); history.pushState(1, '', '#z'); scrollTo(0, 700)")
      poll_until { log.last.to_s.start_with?('hashchange') }
      session.execute_script('log.length = 0')
      session.go_back
      poll_until { log.last.to_s.start_with?('hashchange') }
      expect(log).to eq(['popstate:700', 'hashchange:2300'])
      session.go_back
      expect(scroll).to eq(0)
      session.execute_script('history.go(2)')
      poll_until { scroll == 700 }
      expect(scroll).to eq(700)
    end

    it 'leaves the document where it is for a "manual" entry' do
      session.visit('/')
      session.execute_script("history.scrollRestoration = 'manual'; scrollTo(0, 300); history.pushState(1, '', '#z'); scrollTo(0, 700)")
      session.go_back
      expect(scroll).to eq(700)
    end

    it "scrolls a frame's" do
      pages['/'] = '<!doctype html><iframe src="/f"></iframe>'
      session.visit('/')
      session.execute_script("frames[0].scrollTo(0, 300); frames[0].location.hash = 't'")
      expect(session.evaluate_script('frames[0].scrollY')).to eq(2000)
      session.go_back
      expect(session.evaluate_script('frames[0].scrollY')).to eq(300)
    end
  end

  describe 'a document made again' do
    it 'is scrolled to where its entry was left, whatever its fragment' do
      session.visit('/#t')
      session.execute_script('scrollTo(0, 1234)')
      session.visit('/other')
      expect(scroll).to eq(0)
      session.go_back
      expect(scroll).to eq(1234)
      session.execute_script('scrollTo(0, 0)')
      session.go_forward
      session.go_back
      expect(scroll).to eq(0)
    end

    # (…Firefox's, and WPT's scroll-restoration-fragment-scrolling-cross-origin.html; Chrome shows the document it kept)
    it 'is scrolled nowhere, to its fragment neither, for a "manual" entry' do
      session.visit('/#t')
      session.execute_script("history.scrollRestoration = 'manual'; scrollTo(0, 1234)")
      session.visit('/other')
      session.go_back
      expect(scroll).to eq(0)
    end

    # (…a user's reload in Firefox goes to the fragment; a script's, and Chrome's either, to where it was)
    it 'is scrolled to where it was by a reload' do
      session.visit('/#t')
      session.execute_script('scrollTo(0, 300)')
      session.refresh
      expect(scroll).to eq(300)
      session.execute_script('scrollTo(0, 400); location.reload()')
      poll_until { log.include?('load:400') }
      expect(scroll).to eq(400)
    end

    it "is a frame's too, and no document after it" do
      pages['/'] = '<!doctype html><iframe src="/f"></iframe>'
      session.visit('/')
      frame = -> { session.evaluate_script('[frames[0].location.pathname, frames[0].scrollY]') }
      session.execute_script("frames[0].scrollTo(0, 300); frames[0].location = '/g'")
      poll_until { frame.call.first == '/g' }
      expect(frame.call).to eq(['/g', 0])
      session.go_back
      poll_until { frame.call.first == '/f' }
      expect(frame.call).to eq(['/f', 300])
    end

    it 'is scrolled there once: not again as a script opens it' do
      session.visit('/')
      session.execute_script('scrollTo(0, 900)')
      session.visit('/other')
      session.go_back
      written = '<div style="height:3000px"></div><p id=t>t</p><div style="height:3000px"></div>'
      rewrite = ->(url) {
        session.evaluate_script("(history.replaceState(null, '', #{url.inspect}), document.open(), document.write(#{written.inspect}), scrollTo(0, 150), document.close(), scrollY)")
      }
      expect([scroll, rewrite.call('/')]).to eq([900, 150])
      expect(rewrite.call('/#t')).to be > 2900
    end

    it 'is scrolled there whatever its popstate handler pushes' do
      session.visit('/')
      session.execute_script("scrollTo(0, 300); history.pushState(null, '', '/a'); scrollTo(0, 700)")
      session.execute_script("addEventListener('popstate', () => history.pushState(1, '', '/trap'))")
      session.go_back
      expect([scroll, session.evaluate_script('location.pathname')]).to eq([300, '/trap'])
    end

    # (…WPT scroll-to-fragid/scroll-restore-on-reload-non-ascii-fragment.html, a frame that has navigated nowhere)
    it "is a reloaded frame's, whatever its fragment" do
      pages['/'] = '<!doctype html><iframe src="/f#t"></iframe>'
      session.visit('/')
      expect(session.evaluate_script('frames[0].scrollY')).to eq(2000)
      session.execute_script('frames[0].scrollTo(0, 300); frames[0].old = true; frames[0].location.reload()')
      poll_until { session.evaluate_script('!frames[0].old && frames[0].document.readyState === "complete"') }
      expect(session.evaluate_script('frames[0].scrollY')).to eq(300)
    end

    it "is a window's too" do
      session.visit('/')
      window = session.window_opened_by { session.execute_script("window.open('/w', '_blank', 'noopener=no')") }
      session.within_window(window) do
        session.execute_script('scrollTo(0, 300)')
        session.visit('/other')
        expect(scroll).to eq(0)
        session.go_back
        expect(scroll).to eq(300)
      end
    end
  end
end
