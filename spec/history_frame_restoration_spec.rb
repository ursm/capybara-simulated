# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A page made again by a traversal: each frame its parser makes takes up the nested history of the frame that stood in its
# place as the page was left (session_history.rs `Traversable::adopt`) — its document its active entry's, with the state,
# the scroll position and the controls it was left with — and a traversal then moves it through its entries. HTML leaves
# what identifies a child navigable across documents open; Chrome and Firefox, measured 2026-12-24 (`no-store` pages,
# which no bfcache keeps; the figures a frame's URL, scroll position and `history.state`):
#   parsed `src=/a`, gone to /b, scrolled 300     → /b 300                (its `src` never fetched)
#   parsed `src=/a`, pushState, scrolled 700      → the state's URL, 700, the state
#   parsed `srcdoc`, scrolled 500                 → about:srcdoc 500
#   parsed with no `src`, gone to /b              → /b
#   a script's `src=/a`, gone to /b               → /a: one of its own again
#   any of them where the page is RELOADED        → its `src`, at 0
# A control's value comes back in Chrome and not in Firefox: it does here, as the page's own does.
RSpec.describe 'the frames of a page a traversal makes again' do
  let(:requests) { [] }
  let(:sent) { [] }
  let(:app) do
    lambda {|env|
      requests << env['PATH_INFO']
      sent << env.values_at('PATH_INFO', 'HTTP_REFERER')
      body = case env['PATH_INFO']
             when '/page'
               <<~HTML
                 <iframe id="gone" src="/a"></iframe>
                 <iframe id="pushed" name="named" src="/a"></iframe>
                 <iframe id="markup" srcdoc="<body style='height: 3000px'>markup"></iframe>
                 <iframe id="bare"></iframe>
                 <script>
                   const made = document.createElement('iframe');
                   made.id = 'made';
                   made.src = '/a';
                   document.body.prepend(made);
                 </script>
               HTML
             when '/nest' then '<iframe id="outer" src="/inner"></iframe>'
             when '/inner' then '<iframe id="in" src="/a"></iframe>'
             when '/written'
               '<script>onload = () => setTimeout(() => { document.open(); document.write("<iframe src=/a></iframe>"); document.close() })</script>'
             when '/linking' then '<iframe id="linker" src="/link" referrerpolicy="no-referrer"></iframe>'
             when '/link' then '<a href="/b">on</a>'
             when '/a', '/b', '/pushed' then "<input id='field'><p style='height: 3000px'>#{env['PATH_INFO']}"
             else 'elsewhere'
             end
      [200, {'content-type' => 'text/html', 'cache-control' => 'no-store'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    }
  end
  let(:session) { simulated_session(app) }

  def frame(id)
    session.evaluate_script(<<~JS, id)
      ((w) => [w.location.href.replace(w.origin, ''), w.scrollY, w.history.state])(document.getElementById(arguments[0]).contentWindow)
    JS
  end

  def frames = %w[gone pushed markup bare made].to_h {|id| [id.to_sym, frame(id)] }

  before do
    session.visit '/page'
    session.execute_script(<<~JS)
      const w = (id) => document.getElementById(id).contentWindow;
      for (const id of ['gone', 'bare', 'made']) w(id).location.href = '/b';
      w('pushed').history.pushState({at: 1}, '', '/pushed');
      w('pushed').document.getElementById('field').value = 'typed';
      w('pushed').scrollTo(0, 700);
      w('markup').scrollTo(0, 500);
    JS
    expect(frames).to include(gone: ['/b', 0, nil], bare: ['/b', 0, nil], made: ['/b', 0, nil])
    session.execute_script('document.getElementById("gone").contentWindow.scrollTo(0, 300)')
  end

  it 'has each the parser makes where the page was left' do
    session.visit '/elsewhere'
    requests.clear
    session.go_back
    expect(frames).to eq(
      gone:   ['/b', 300, nil],
      pushed: ['/pushed', 700, {'at' => 1}],
      markup: ['about:srcdoc', 500, nil],
      bare:   ['/b', 0, nil],
      made:   ['/a', 0, nil]
    )
    expect(session.evaluate_script('document.getElementById("pushed").contentDocument.getElementById("field").value')).to eq('typed')
    expect(requests.tally).to eq('/page' => 1, '/b' => 2, '/pushed' => 1, '/a' => 1)
  end

  it 'goes back through the entries of a frame that took its own up' do
    session.visit '/elsewhere'
    session.go_back
    length = session.evaluate_script('history.length')
    session.go_back until frame('pushed').first == '/a'
    expect(frame('gone').first).to eq('/a')
    expect(session.evaluate_script('[location.pathname, history.length]')).to eq(['/page', length])
  end

  it 'loads each anew where the page is reloaded' do
    session.refresh
    expect(frames).to eq(
      gone:   ['/a', 0, nil],
      pushed: ['/a', 0, nil],
      markup: ['about:srcdoc', 0, nil],
      bare:   ['about:blank', 0, nil],
      made:   ['/a', 0, nil]
    )
  end

  it 'has a frame of a frame where it was left' do
    session.visit '/nest'
    session.execute_script('frames[0].frames[0].location.href = "/b"')
    expect(session.evaluate_script('frames[0].frames[0].location.pathname')).to eq('/b')
    session.execute_script('frames[0].frames[0].scrollTo(0, 400)')
    session.visit '/elsewhere'
    session.go_back
    expect(session.evaluate_script('[frames[0].location.pathname, frames[0].frames[0].location.pathname, frames[0].frames[0].scrollY]')).to eq(['/inner', '/b', 400])
  end

  # (…the frames of a frame a traversal within the page makes again too: Chrome and Firefox, measured 2026-12-24)
  it 'has a frame of a frame where it was left, the frame alone gone back to' do
    session.visit '/nest'
    inner = 'frames[0].frames[0].location.pathname'
    session.execute_script('frames[0].frames[0].location.href = "/b"')
    expect(session.evaluate_script(inner)).to eq('/b')
    session.execute_script('frames[0].location.href = "/a"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/a')
    length = session.evaluate_script('history.length')
    session.go_back
    expect(session.evaluate_script("[frames[0].location.pathname, #{inner}]")).to eq(['/inner', '/b'])
    session.go_back
    expect(session.evaluate_script("[frames[0].location.pathname, #{inner}, history.length]")).to eq(['/inner', '/a', length])
  end

  # (…requested as its entry was, none of its container: HTML "create navigation params by fetching", Chrome and Firefox)
  it 'refers the request of each as the navigation that led there' do
    session.visit '/linking'
    sent.clear
    session.within_frame('linker') { session.click_link 'on' }
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/b')
    session.visit '/elsewhere'
    session.go_back
    expect(session.evaluate_script('[frames[0].location.pathname, frames[0].document.referrer]')).to eq(['/b', 'http://www.example.com/link'])
    expect(sent.select {|path,| path == '/b' }).to eq([['/b', 'http://www.example.com/link']] * 2)
  end

  # (…one a script opened a document to write no parser's of the page: Chrome and Firefox load its `src`)
  it 'loads anew a frame written into a document a script opened' do
    session.visit '/written'
    expect(session).to have_css('iframe')
    session.execute_script('frames[0].location.href = "/b"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/b')
    session.visit '/elsewhere'
    session.go_back
    expect(session).to have_css('iframe')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/a')
  end
end
