# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# HTML "Location-object navigate": the navigation a Location's `href` / part setters, `assign` and `replace` begin is
# made by the INCUMBENT's document — the realm of the script that called them, not the Location's own (HTML §7.2.4) — so
# its request's Referer is that document's URL, and an about:blank it navigates to has that document's base URL. A
# [PutForwards=href] write (`window.location = …`, `document.location = …`) is the `href` setter's, by the same script.
# Chrome and Firefox: `top.location = '/echo'` from a frame sends the frame's URL as the Referer.
RSpec.describe 'Location navigations made by another realm' do
  let(:referers) { {} }
  let(:session) do
    seen = referers
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      seen[path] = env['HTTP_REFERER']
      body = case path
             when '/top' then '<base href="/pagebase/"><iframe src="/f"></iframe>'
             when '/f' then '<base href="/framebase/"><script>function navTop(url) { top.location = url }</script>'
             else path
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
  end

  {
    'top.location = u'          => 'top.location = %s',
    'top.location.href = u'     => 'top.location.href = %s',
    'top.location.assign(u)'    => 'top.location.assign(%s)',
    'top.location.replace(u)'   => 'top.location.replace(%s)',
    'parent.document.location = u' => 'parent.document.location = %s'
  }.each do |label, script|
    it "is the frame's document's where the frame's script writes #{label}" do
      session.visit '/top'
      session.execute_script("frames[0].eval(#{format(script, "'/next'").dump})")
      expect(session).to have_current_path('/next')
      expect(referers['/next']).to eq('http://www.example.com/f')
    end
  end

  it "is a part setter's, the frame's document's too" do
    session.visit '/top'
    session.execute_script(%q{frames[0].eval("top.location.pathname = '/next'")})
    expect(session).to have_current_path('/next')
    expect(referers['/next']).to eq('http://www.example.com/f')
  end

  # …the realm of the function that called it, which the page's script called — the incumbent, not the entry realm.
  it "is the realm of the frame's function the page calls" do
    session.visit '/top'
    session.execute_script("frames[0].navTop('/next')")
    expect(session).to have_current_path('/next')
    expect(referers['/next']).to eq('http://www.example.com/f')
  end

  # (…whichever realm's WindowProxy it wrote through: one a frame made of the page, handed back to the page's script)
  it "is the writing script's through a WindowProxy another realm made" do
    session.visit '/top'
    session.execute_script("frames[0].eval('window.T = top'); frames[0].T.location = '/next'")
    expect(session).to have_current_path('/next')
    expect(referers['/next']).to eq('http://www.example.com/top')
  end

  # (…and a cross-origin window's too — the page's referrer policy, `unsafe-url`, sending its whole URL, where the frame's
  # default one sends its origin alone — written through its WindowProxy, its Location's `href` or its `replace()`)
  it "is the writing script's through a cross-origin WindowProxy or Location another realm made", :every_host_local do
    seen = {}
    s = simulated_session(lambda {|env|
      seen["#{env['HTTP_HOST']}#{env['PATH_INFO']}"] = env['HTTP_REFERER']
      body = env['PATH_INFO'] == '/top' ? '<meta name=referrer content=unsafe-url><iframe src="/a"></iframe><iframe src="http://other.test/x"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    s.visit '/top'
    s.within_frame(1) { expect(s).to have_text('/x') }
    s.execute_script("frames[0].eval('window.X = parent.frames[1]')")
    {
      '/n1' => "frames[0].X.location = 'http://other.test/n1'",
      '/n2' => "frames[0].X.location.href = 'http://other.test/n2'",
      '/n3' => "frames[0].X.location.replace('http://other.test/n3')"
    }.each do |path, script|
      s.execute_script(script)
      s.within_frame(1) { expect(s).to have_text(path) }
      expect(seen["other.test#{path}"]).to eq('http://www.example.com/top')
    end
  end

  it "is the page's own where the page's script writes it" do
    session.visit '/top'
    session.execute_script("location = '/next'")
    expect(session).to have_current_path('/next')
    expect(referers['/next']).to eq('http://www.example.com/top')
  end

  # …and where the sandboxing of the frame's document does not allow it to navigate the page, a SecurityError, however
  # the frame reached the page's Location — same origin with it, `allow-same-origin` (HTML "navigate", exceptions
  # enabled: "allowed by sandboxing to navigate").
  it "refuses a sandboxed frame's script the page's Location, however it reached it" do
    s = simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/top' ? '<iframe sandbox="allow-scripts allow-same-origin" srcdoc="x"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    s.visit '/top'
    got = %w[top.location.href top.location parent.document.location].map {|target|
      s.evaluate_script("frames[0].eval(#{"try { #{target} = '/next'; 'navigated' } catch (e) { e.name }".dump})")
    } + [s.evaluate_script(%q{frames[0].eval("try { top.location.assign('/next'); 'navigated' } catch (e) { e.name }")})]
    expect(got).to eq(%w[SecurityError SecurityError SecurityError SecurityError])
    s.evaluate_script('1')
    expect(s.current_path).to eq('/top')
  end

  # (…and none at all by a frame's function whose document is no longer fully active — its frame removed, or navigated
  # away: Chrome makes no request for either, Firefox none for the first)
  it "is none by a function of a frame since removed or navigated away" do
    session.visit '/top'
    session.execute_script("window.f = frames[0].eval('const T = top; (u) => { T.location = u }'); document.querySelector('iframe').remove(); f('/next')")
    expect(session.evaluate_script('location.pathname')).to eq('/top')
    session.execute_script(%q{document.body.append(Object.assign(document.createElement('iframe'), {src: '/f'}))})
    expect(session).to have_css('iframe')
    session.execute_script("window.f = frames[0].eval('const T = top; (u) => { T.location = u }'); frames[0].location = '/away'")
    session.within_frame(0) { expect(session).to have_text('/away') }
    session.execute_script("f('/next')")
    expect(session.evaluate_script('location.pathname')).to eq('/top')
    expect(referers).not_to have_key('/next')
  end

  # (…an about:blank one's base URL the frame's document's: HTML "navigate" step "initiatorBaseURLSnapshot")
  it "gives an about:blank the frame's document's base URL" do
    session.visit '/top'
    session.execute_script(%q{frames[0].eval("top.location = 'about:blank'")})
    expect(session.evaluate_script('location.href')).to eq('about:blank')
    expect(session.evaluate_script('document.baseURI')).to eq('http://www.example.com/framebase/')
  end
  # (…another origin's Location too: its URL the entry document's to resolve, HTML's "encoding-parse a URL … relative to
  # the entry settings object" — Chrome and Firefox alike)
  it "resolves a cross-origin Location's URL by the script's own document", :every_host_local do
    session.visit '/top'
    session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {src: 'http://other.example/o/p'}))")
    session.within_frame(1) { expect(session).to have_text('/o/p') }
    session.execute_script("frames[1].location.href = 'next'")
    session.within_frame(1) { expect(session).to have_text('/pagebase/next') }
    expect(referers['/pagebase/next']).to eq('http://www.example.com/top')
  end
end
