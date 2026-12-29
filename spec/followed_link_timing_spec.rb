# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A link a user clicks is requested at the time of the click: a task the click queued that is due runs before, a later timer only
# as its server takes its time (Chrome 159 and Firefox 162, 2026-12-29).
RSpec.describe 'the request of a followed link' do
  def clicked(script)
    requests = []
    app = lambda {|env|
      path = env['PATH_INFO']
      requests << path unless path == '/'
      sleep 0.3 if path == '/slow'
      body = path == '/' ? "<!DOCTYPE html><a id=a href='/slow'>slow</a><a id=b href='/fast'>fast</a><script>#{script}</script>" : '<!DOCTYPE html><p>there'
      [200, {'content-type' => 'text/html'}, [body]]
    }
    session = simulated_session(app)
    session.visit '/'
    yield session
    session.find('p', text: 'there')
    [session, requests]
  end

  it 'is made though a timer navigates elsewhere as its server works' do
    session, requests = clicked("a.onclick = () => { setTimeout(() => location.href = b.href, 100) }") {|s| s.click_link 'slow' }
    expect(requests).to eq(['/slow', '/fast'])
    expect(session.current_path).to eq('/fast')
  end

  it 'is not made where a task due by then navigates elsewhere' do
    _, requests = clicked("a.onclick = () => { setTimeout(() => location.href = b.href, 0) }") {|s| s.click_link 'slow' }
    expect(requests).to eq(['/fast'])
  end

  it 'comes after what the click posted a worker, whose fetch is sent' do
    script = <<~JS
      const worker = new Worker(URL.createObjectURL(new Blob(['onmessage = (e) => fetch(e.data, {method: "POST"})'])));
      a.onclick = () => worker.postMessage(new URL('/log', location).href);
    JS
    _, requests = clicked(script) {|s| s.click_link 'slow' }
    expect(requests).to eq(['/log', '/slow'])
  end

  it 'lets the timers of the page run for as long as its server takes, no longer' do
    count = "onclick = () => { let n = 0; localStorage.n = 0; setInterval(() => localStorage.n = ++n, 10) }"
    session, = clicked(count) {|s| s.click_link 'slow' }
    expect(session.evaluate_script('+localStorage.n')).to be_between(28, 31)
    session, = clicked(count) {|s| s.click_link 'fast' }
    expect(session.evaluate_script('+localStorage.n')).to eq(0)
  end
end
