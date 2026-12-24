# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A navigation to the URL a navigable is at replaces its entry — HTML "navigate": "If url equals navigable's active
# document's URL, and either userInvolvement is "browser UI" or initiatorOriginSnapshot is same origin with navigable's
# active document's origin, then set historyHandling to "replace"". Chrome 159 and Firefox 162, 2026-12-25, but where an example says otherwise.
RSpec.describe "a navigation to the page's own URL", :app_answers_every_host do
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      requests << [env['REQUEST_METHOD'], path]
      body = path == '/other' ? 'other' : <<~HTML
        <a id=self href="#{path}">self</a><a id=empty href="">empty</a>
        <form id=get><input name=a value=1><button>get</button></form>
        <form id=post method=post><button id=send>post</button></form>
        #{'<iframe name=f src="/framed"></iframe><a id=target target=f href="/framed">f</a>' if path == '/page'}
      HTML
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]]
    })
  }

  # How many entries `act` adds, and the requests it makes.
  def added(settle: 50)
    before = session.evaluate_script('history.length')
    requests.clear
    yield
    session.evaluate_async_script("setTimeout(arguments[0], #{settle})")
    [session.evaluate_script('history.length') - before, requests.size]
  end
  def run(script) = added { session.execute_script(script) }

  before { session.visit '/page?a=1' }

  {
    '`location.href`'           => 'location.href = location.href',
    '`location.assign()`'       => 'location.assign(location.href)',
    'a hyperlink'               => "document.getElementById('empty').click()",
    "`open()` of '_self'"       => "open(location.href, '_self')",
    # (…Chrome alone adds an entry)
    'a form submitted by GET'   => "document.getElementById('get').submit()"
  }.each do |name, script|
    it "replaces its entry: #{name}" do
      expect(run(script)).to eq([0, 2])
    end
  end

  it "replaces its entry where the user clicks a link" do
    expect(added { session.find('#empty').click }).to eq([0, 2])
  end

  it 'adds an entry for another URL, and none for a fragment it is at' do
    expect(run("location.href = '/page?a=2'")).to eq([1, 2])
    expect(run("location.href = '#x'")).to eq([1, 0])
    expect(run("location.href = '#x'")).to eq([0, 0])
  end

  # (…over the text, which has no exception for a request body: Chrome and Firefox keep the page a form is posted from)
  it 'adds an entry for a form submitted by POST' do
    session.visit '/other'
    session.visit '/form'
    expect(added { session.find('#send').click }).to eq([1, 1])
    session.go_back
    expect([session.current_path, requests.last]).to eq(['/form', ['GET', '/form']])
  end

  it "replaces a frame's entry, by its own script, its parent's or a link's target" do
    ["f.eval('location.href = location.href')", "f.location.href = '/framed'", "document.getElementById('target').click()"].each do |script|
      expect(run(script)).to eq([0, 1])
    end
    expect(run("f.location.href = '/other'")).to eq([1, 1])
  end

  it "replaces a pop-up's" do
    session.execute_script("window.w = open('/popup', 'w')")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    session.execute_script("w.location.href = '/popup'")
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect([session.evaluate_script('w.history.length'), requests.count(%w[GET /popup])]).to eq([1, 2])
  end

  # (…as a WebDriver navigation is)
  it 'leaves the page before to go back to after two visits' do
    session.visit '/other'
    session.visit '/form'
    session.visit '/form'
    session.go_back
    expect(session.current_path).to eq('/other')
  end

  it "ends the entry's state" do
    session.execute_script("history.replaceState({s: 1}, '')")
    run('location.href = location.href')
    expect(session.evaluate_script('history.state')).to be_nil
  end
end
