require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# WebDriver's element-click algorithm hit-tests the target's in-view centre
# before dispatching: an unrelated element painted over it RECEIVES the click in
# a browser, so a real driver refuses with the retryable "element click
# intercepted" error and Capybara retries until the obstruction is gone. The
# driver mirrors that for FULL-COVER obstructors only (a modal backdrop, a
# page overlay) — a partial overlap is deliberately ignored because the coarse
# layout produces sibling overlaps Chrome's geometry doesn't have.
#
# The retry is what lets an in-flight async modal close (parked on its
# exit-animation timer) complete before the next click lands — without it the
# stale close's continuation tears down whatever the click just opened
# (Discourse's edit-invite modal).
RSpec.describe 'click interception' do
  def session(body)
    html = %(<html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    app  = ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
    s = simulated_session(app)
    s.visit '/'
    s
  end

  it 'retries a click under a full-page overlay until the overlay goes away' do
    s = session(<<~HTML)
      <button id="btn" onclick="window.__clicked = true">go</button>
      <div id="overlay" style="position:fixed;inset:0;background:rgba(0,0,0,.5)"></div>
      <script>setTimeout(() => document.getElementById('overlay').remove(), 400);</script>
    HTML
    s.find('#btn').click
    expect(s.evaluate_script('window.__clicked')).to be true
  end

  it 'fails with the intercepted error when the overlay never leaves' do
    s = session(<<~HTML)
      <button id="btn" onclick="window.__clicked = true">go</button>
      <div id="overlay" style="position:fixed;inset:0;background:rgba(0,0,0,.5)"></div>
    HTML
    expect {
      s.using_wait_time(0.3) { s.find('#btn', visible: :all).click }
    }.to raise_error(Capybara::Simulated::ClickIntercepted, /other element would receive the click: <div id="overlay"/)
    expect(s.evaluate_script('window.__clicked')).to be_nil
  end

  it 'does not treat a partially overlapping sibling as an obstruction' do
    s = session(<<~HTML)
      <div style="position:relative">
        <button id="btn" onclick="window.__clicked = true" style="width:100px;height:30px">go</button>
        <span style="position:absolute;left:45px;top:10px;width:12px;height:12px">x</span>
      </div>
    HTML
    s.find('#btn').click
    expect(s.evaluate_script('window.__clicked')).to be true
  end

  it 'lets a descendant receive its own container click' do
    s = session(<<~HTML)
      <button id="btn" onclick="window.__clicked = true" style="width:100px;height:30px">
        <svg id="icon" width="100" height="30"></svg>
      </button>
    HTML
    s.find('#btn').click
    expect(s.evaluate_script('window.__clicked')).to be true
  end

  # An element an `overflow: hidden` ancestor shows only part of is scrolled into it first, as ChromeDriver's click and
  # CDP's `DOM.scrollIntoViewIfNeeded` do (Chrome 158: the box scrolled to 80, the click at the element's centre); and
  # one wider than the box that clips it, which no scroll shows whole, is clicked in the part that shows rather than at
  # its centre, which the box clips away.
  it 'scrolls a partly clipped element into its clipping box, and clicks what shows of one wider than it' do
    s = session(<<~HTML)
      <div id="c1" style="overflow:hidden;width:100px;height:30px"><div id="btn" style="margin-left:80px;width:100px;height:20px" onclick="window.__at = [event.clientX, event.clientY, c1.scrollLeft]">go</div></div>
      <div id="c2" style="overflow:hidden;width:100px;height:30px"><div id="wide" style="width:300px;height:20px" onclick="window.__wide = [event.clientX, event.clientY, c2.scrollLeft]">wide</div></div>
    HTML
    s.find('#btn').click
    expect(s.evaluate_script('window.__at')).to eq([50, 10, 80])
    s.find('#wide').click
    expect(s.evaluate_script('window.__wide')).to eq([50, 40, 0])
  end

  # A box of no size that clips what it holds hides all of it, which no scroll shows: it is not displayed, no pointer
  # reaches it, and the click is refused (Capybara + Selenium on Chrome 158 and Firefox 162 alike, "element not
  # interactable") — retryably, so one the box opens for is clicked.
  it 'refuses a click on an element its clipping box hides all of, until the box opens' do
    s = session(<<~HTML)
      <div id="shut" style="overflow:hidden;width:0;height:0"><button id="btn" onclick="window.__clicked = true">go</button></div>
    HTML
    expect {
      s.using_wait_time(0.3) { s.find('#btn', visible: :all).click }
    }.to raise_error(Capybara::Simulated::ElementNotInteractable, /<button id="btn"> is clipped from view/)
    expect(s.evaluate_script('window.__clicked')).to be_nil
    s.execute_script("setTimeout(() => { shut.style.width = shut.style.height = 'auto'; }, 200)")
    s.find('#btn').click
    expect(s.evaluate_script('window.__clicked')).to be true
  end

  # …and one of no size of its own, whatever shows of what it holds (Chrome 159's driver and Firefox 162's), where a right
  # click lands on what is there. An option has no box, and is picked.
  it 'refuses a click on an element of no size' do
    s = session(<<~HTML)
      <p style="padding:9px"><a id="empty" href="#"></a></p><div id="flat" style="height:0"><b style="position:absolute">text</b></div>
      <div id="contents" style="display:contents"><b>text</b></div><select><option>a</option><option id="option">b</option></select>
      <script>addEventListener('mousedown', (e) => { window.pressed = e.target.localName; }, true);</script>
    HTML
    %w[empty flat contents].each do |id|
      expect {
        s.using_wait_time(0.1) { s.find("##{id}", visible: :all).click }
      }.to raise_error(Capybara::Simulated::ElementNotInteractable, /id="#{id}".*> has no size in view/)
    end
    expect(s.evaluate_script('window.pressed')).to be_nil
    s.find('#empty', visible: :all).right_click
    expect(s.evaluate_script('window.pressed')).to eq('p')
    s.find('#option').click
    expect(s.evaluate_script("document.querySelector('select').value")).to eq('b')
  end

  # Redmine's Gantt chart: a bar positioned in a scroller, in the table column given no width and wanting none (no
  # padding, nothing in flow) — which the table's surplus width makes wide, so the bar shows and takes the click (Capybara + Selenium on Chrome 158: Redmine's own
  # test right-clicks it).
  it "clicks a bar in a scroller of a table's column given no width" do
    s = session(<<~HTML)
      <table style="width:700px" cellpadding="0"><tr>
        <td style="width:300px">subjects</td>
        <td><div style="position:relative;height:60px;overflow:auto"><div id="bar" style="position:absolute;top:20px;left:36px;width:48px;height:12px" oncontextmenu="window.__menu = true; return false"></div></div></td>
      </tr></table>
    HTML
    s.find('#bar').right_click
    expect(s.evaluate_script('window.__menu')).to be true
  end
end
