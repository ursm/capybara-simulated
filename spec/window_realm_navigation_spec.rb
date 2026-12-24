# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A window `open()` made navigated to an http(s) URL loads the document its response is: a top-level navigation
# request of the document that navigated it, its document made of the response's bytes in the encoding they declare,
# referred by the Referer it sent and under the policy the response sets — the window the same WindowProxy throughout,
# its new document's from its first script on — and one whose response downloads or makes no document leaves the
# window at the document it is at (HTML "navigate").
RSpec.describe 'a window open() made, navigated' do
  include PollUntil

  let(:session) do
    simulated_session(lambda {|env|
      html = ->(body, headers = {}) { [200, {'content-type' => 'text/html'}.merge(headers), [body]] }
      case env['PATH_INFO']
      when '/' then html.('<!DOCTYPE html><script>window.w = open("", "pop")</script>')
      when '/p2' then html.('<!DOCTYPE html><title>P2</title><script>window.sawSelf = opener.w.document === document</script>')
      when '/p3' then html.('<!DOCTYPE html><title>P3</title><img src="/i.png">', {'referrer-policy' => 'no-referrer'})
      when '/sj' then [200, {'content-type' => 'text/html; charset=shift_jis'}, ["<!DOCTYPE html><title>\x93\xFA\x96\x7B</title>".b]]
      when '/dl' then [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename=x.txt'}, ['x']]
      when '/x' then [200, {'content-type' => 'application/xhtml+xml'}, ['<html xmlns="http://www.w3.org/1999/xhtml"><body/></html>']]
      when '/i.png' then (seen << env['HTTP_REFERER']) && [200, {'content-type' => 'image/png'}, ['']]
      when '/r' then (seen << env['PATH_INFO']) && html.('<!DOCTYPE html><title>R</title>')
      when '/u'
        log = %w[beforeunload pagehide unload].map {|type| "addEventListener('#{type}', () => opener.log.push('#{type}'))" }
        html.("<!DOCTYPE html><title>U</title><script>#{log.join(';')}</script>")
      else html.('')
      end
    })
  end
  let(:seen) { [] }

  it 'loads its response, its WindowProxy kept, referred and decoded as its response says' do
    session.visit '/'
    session.execute_script('w.location.href = "/p2"')
    expect(poll_until { session.evaluate_script('w.document.title') == 'P2' }).to be(true)
    expect(session.evaluate_script('[w === open("", "pop"), w.sawSelf]')).to eq([true, true])
    # (…its own navigation, referred by itself)
    session.execute_script('w.eval(\'location.href = "/p3"\')')
    expect(poll_until { session.evaluate_script('w.document.title') == 'P3' }).to be(true)
    expect(session.evaluate_script('w.document.referrer')).to eq('http://www.example.com/p2')
    expect(poll_until { seen.size == 1 && seen }).to eq([nil])
    session.execute_script('w.location.href = "/sj"')
    expect(poll_until { session.evaluate_script('w.document.characterSet') == 'Shift_JIS' }).to be(true)
    expect(session.evaluate_script('w.document.title')).to eq('日本')
  end

  # …each window planning its own: two navigated in one task both go, in the order they were planned, the page staying.
  it 'navigates each of two windows planned in one task' do
    session.visit '/'
    session.execute_script('window.v = open("", "pop2"); v.location.href = "/r"; w.location.href = "/p2"')
    expect(poll_until { session.evaluate_script('[w.document.title, v.document.title]') == %w[P2 R] }).to be(true)
    expect(session.current_path).to eq('/')
  end

  # (…its initial about:blank's Window kept, which was in quirks mode, for a document whose parse says no mode)
  it 'holds an XML document in no-quirks mode' do
    session.visit('/')
    session.execute_script("window.x = open('about:blank', '_blank'); x.location = '/x'")
    expect(poll_until { session.evaluate_script("x.document.contentType === 'application/xhtml+xml' && x.document.compatMode") }).to eq('CSS1Compat')
  end

  # …and its reload reloads its document — `location.reload()`'s and `history.go(0)`'s — not the page's.
  it 'reloads its own document' do
    session.visit '/'
    session.execute_script('w.location.href = "/r"')
    expect(poll_until { session.evaluate_script('w.document.title') == 'R' }).to be(true)
    session.execute_script('w.document.title = "changed"; w.location.reload()')
    expect(poll_until { session.evaluate_script('w.document.title') == 'R' }).to be(true)
    session.execute_script('w.document.title = "changed"; w.eval("history.go(0)")')
    expect(poll_until { session.evaluate_script('w.document.title') == 'R' }).to be(true)
    expect(seen).to eq(%w[/r /r /r])
    expect(session.current_path).to eq('/')
    # (…one at a `blob:` URL made again of its blob)
    session.execute_script("w.location.href = URL.createObjectURL(new Blob(['<title>B</title>'], {type: 'text/html'}))")
    expect(poll_until { session.evaluate_script('w.document.title') == 'B' }).to be(true)
    session.execute_script('w.document.title = "changed"; w.location.reload()')
    expect(poll_until { session.evaluate_script('w.document.title') == 'B' }).to be(true)
  end

  # …an about:blank one's a new about:blank document, its writes gone (Chrome, measured), of its origin still — the
  # opener reaches into it as before — its base URL the initiator's, its referrer the document's it replaces; and so where
  # the opener navigates it to about:blank, referred by the opener (Chrome: its origin).
  it 'reloads an about:blank one as a new empty document of its origin' do
    session.visit '/'
    probe = '[w.document.body.innerHTML, w.location.href, w.origin === origin, w.document.baseURI, w.document.referrer]'
    referrer = session.evaluate_script('w.document.referrer')
    session.execute_script('window.first = w.document; w.document.body.innerHTML = "written"; w.location.reload()')
    expect(poll_until { session.evaluate_script('w.document !== first') }).to be(true)
    expect(session.evaluate_script(probe)).to eq(['', 'about:blank', true, 'http://www.example.com/', referrer])
    # (…through its WindowProxy, whose setter knows this realm the incumbent: a Location member another realm's script
    # calls directly runs as the window's own — the open gap platform-globals.js `navigateLocationFrom` names)
    session.execute_script('window.second = w.document; w.document.body.innerHTML = "written"; w.location = "about:blank"')
    expect(poll_until { session.evaluate_script('w.document !== second') }).to be(true)
    expect(session.evaluate_script(probe)).to eq(['', 'about:blank', true, 'http://www.example.com/', 'http://www.example.com/'])
  end

  # …the document it leaves unloaded, as the page's is: asked first whether it may be, then its pagehide and unload
  # (HTML "navigate", "unload a document") — a traversal's and a reload's alike (WPT traverse_the_history_unload_1.html).
  it 'unloads the document it leaves' do
    session.visit '/'
    session.execute_script('window.log = []; w.location.href = "/u"')
    expect(poll_until { session.evaluate_script('w.document.title') == 'U' }).to be(true)
    session.execute_script('w.location.href = "/p2"')
    expect(poll_until { session.evaluate_script('w.document.title') == 'P2' }).to be(true)
    expect(session.evaluate_script('log')).to eq(%w[beforeunload pagehide unload])
    session.execute_script('log = []; w.history.back()')
    expect(poll_until { session.evaluate_script('w.document.title') == 'U' }).to be(true)
    session.execute_script('w.location.reload()')
    expect(poll_until { session.evaluate_script('log.length') == 3 }).to be(true)
    expect(session.evaluate_script('log')).to eq(%w[beforeunload pagehide unload])
  end

  it 'stays at its document for a download, and navigates no more once closed' do
    session.visit '/'
    session.execute_script('w.location.href = "/dl"')
    session.evaluate_script('1')
    expect(session.evaluate_script('w.location.href')).to eq('about:blank')
    session.execute_script('w.close(); w.location.href = "/p2"')
    session.evaluate_script('1')
    expect(session.evaluate_script('[w.closed, w.location.href]')).to eq([true, 'about:blank'])
  end
end
