# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'

# A document's navigation of a frame that is neither its own nor under it — `parent.frames[1].location = …`, `window.open`, a
# link or a form by the frame's name — which Chrome and Firefox do only where the document is of the origin of the frame's,
# or of one above it, whatever the user has clicked. Over HTML on purpose, whose "allowed by sandboxing to navigate" asks
# about the document's sandboxing alone ("If source's active document's active sandboxing flag set does not have its
# sandboxed navigation browsing context flag set, then return true"), and whose rules for choosing a navigable take the
# first of the name: its `location` throws, and by name it is not found (navigables.rs `origin_navigation_refused`,
# `find_navigable`). Where the two engines differ, HTML's answer stands. Each case measured 2026-12-24 in Chrome 159 and
# Firefox 162.
RSpec.describe 'a document navigating a frame of another origin', :every_host_local do
  let(:session) {
    simulated_session(lambda {|env|
      query = Rack::Utils.parse_query(env['QUERY_STRING'])
      body  = env['PATH_INFO'] == '/landed' ? 'landed' : "<button id=b>go</button>#{query['body']}"
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]]
    })
  }

  page  = ->(host, *frames) { "http://#{host}/page?#{Rack::Utils.build_query(body: frames.join)}" }
  frame = ->(id, src, name: id) { %(<iframe id=#{id} name=#{name} src="#{Rack::Utils.escape_html(src)}"></iframe>) }

  # Runs `script` in the frame `actor`, its result — "SecurityError" where it throws one.
  def act(script, clicked: false)
    in_frame('actor') do
      session.find('#b').click if clicked
      session.evaluate_script("(() => { try { #{script}; return 'done' } catch (e) { return e instanceof DOMException && e.name } })()")
    end
  end

  def in_frame(id, &) = session.within_frame(session.find("##{id}"), &)

  def landed?(id) = in_frame(id) { session.evaluate_script('location.pathname') } == '/landed'

  def settle = session.evaluate_async_script('setTimeout(arguments[0], 100)')

  to   = "'http://ads.test/landed'"
  link = "Object.assign(document.body.appendChild(document.createElement('a')), {href: #{to}, target: 's'}).click()"
  form = "Object.assign(document.body.appendChild(document.createElement('form')), {action: #{to}, target: 's'}).submit()"

  # (…its destination of no account: the document's own origin, the frame's, the page's)
  [to, "'http://pay.test/landed'", "'http://shop.example/landed'"].each do |url|
    it "refuses the location of a frame beside it, to #{url}" do
      session.visit page.('shop.example', frame.('actor', page.('ads.test')), frame.('s', page.('pay.test')))
      ["parent.frames[1].location = #{url}", "parent.frames[1].location.href = #{url}", "parent.frames.s.location.replace(#{url})"].each do |script|
        [false, true].each {|clicked| expect(act(script, clicked:)).to eq('SecurityError'), script }
      end
      settle
      expect(landed?('s')).to be(false)
    end
  end

  # (…the page's site no matter, nor `allow-top-navigation`)
  it 'refuses a frame of the site of the one beside it, and one sandboxed with `allow-top-navigation`' do
    actor = frame.('actor', page.('www.pay.test')).sub('<iframe', "<iframe sandbox='allow-scripts allow-same-origin allow-popups allow-top-navigation'")
    [frame.('actor', page.('www.pay.test')), actor].each do |markup|
      session.visit page.('shop.example', markup, frame.('s', page.('pay.test')))
      expect(act("parent.frames[1].location = #{to}")).to eq('SecurityError')
    end
  end

  it 'opens a new window where it names one' do
    ["open(#{to}, 's')", link, form].each do |script|
      session.visit page.('shop.example', frame.('actor', page.('ads.test')), frame.('s', page.('pay.test')))
      window = session.window_opened_by { act(script, clicked: true) }
      session.within_window(window) { expect(session).to have_text('landed') }
      expect(landed?('s')).to be(false)
      window.close
    end
  end

  it 'goes on to the next frame of the name, one it may navigate' do
    session.visit page.('shop.example', frame.('actor', page.('ads.test')), frame.('s', page.('pay.test')), frame.('own', page.('ads.test'), name: 's'))
    act(link)
    expect(poll_until { landed?('own') }).to be(true)
    expect(landed?('s')).to be(false)
    expect(session.windows.size).to eq(1)
  end

  # (…the frame `actor` is in, `s`, between it and the page)
  it 'finds no frame above it by name' do
    session.visit page.('shop.example', frame.('s', page.('pay.test', frame.('actor', page.('ads.test')))))
    window = in_frame('s') { session.window_opened_by { act(link, clicked: true) } }
    expect(landed?('s')).to be(false)
    window.close
  end

  it 'navigates one of its origin, or under a document of its origin' do
    nested = frame.('outer', page.('ads.test', frame.('s', page.('pay.test'))))
    ["parent.frames[1].location = #{to}", "open(#{to}, 's')", link, form].each do |script|
      session.visit page.('shop.example', frame.('actor', page.('ads.test')), frame.('s', page.('ads.test')))
      expect(act(script)).to eq('done')
      expect(poll_until { landed?('s') }).to be(true)
    end
    ["parent.frames[1].frames[0].location = #{to}", "open(#{to}, 's')"].each do |script|
      session.visit page.('shop.example', frame.('actor', page.('ads.test')), nested)
      expect(act(script)).to eq('done')
      expect(poll_until { in_frame('outer') { landed?('s') } }).to be(true)
    end
  end

  # (…the page itself any frame under it, whatever their origins)
  it 'lets the page navigate each' do
    session.visit page.('shop.example', frame.('outer', page.('ads.test', frame.('s', page.('pay.test')))))
    session.execute_script("frames[0].frames[0].location = #{to}")
    expect(poll_until { in_frame('outer') { landed?('s') } }).to be(true)
  end

  it "refuses a window the location of a frame of its opener's page, and finds none by name" do
    session.visit page.('shop.example', frame.('s', page.('pay.test')))
    window = session.window_opened_by { session.execute_script("open('#{page.('ads.test')}')") }
    session.within_window(window) do
      said = session.evaluate_script("(() => { try { opener.frames[0].location = #{to} } catch (e) { return e.name } })()")
      expect(said).to eq('SecurityError')
      another = session.window_opened_by { session.execute_script(link) }
      another.close
    end
    expect(landed?('s')).to be(false)
  end

  # (…Chrome by name too, Firefox by its location alone: HTML allows both)
  it 'navigates one of its origin-domain' do
    domain = '<script>document.domain = "shop.test"</script>'
    ["parent.frames[1].location = #{to}", link].each do |script|
      session.visit page.('shop.example', frame.('actor', page.('a.shop.test', domain)), frame.('s', page.('b.shop.test', domain)))
      act(script)
      expect(poll_until { landed?('s') }).to be(true)
    end
  end

  # (…Firefox's answer, and HTML's: "If initiatorOrigin is not same origin-domain with targetNavigable's active
  # document's origin, then return"; Chrome throws)
  it 'ignores a `javascript:` URL' do
    session.visit page.('shop.example', frame.('actor', page.('ads.test')), frame.('s', page.('pay.test')))
    expect(act("parent.frames[1].location = 'javascript:document.title = 1'")).to eq('done')
    settle
    expect(in_frame('s') { session.title }).to eq('')
  end
end
