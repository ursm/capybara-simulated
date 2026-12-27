# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `<iframe loading=lazy>` (HTML "will lazy load element steps"): its navigation put off until it nears the viewport, its
# document about:blank till then. Chrome 159 and Firefox 162 alike (2026-12-28), but where an example says otherwise.
RSpec.describe 'a lazily loaded iframe' do
  let(:requests) { [] }
  let(:pages) {
    {
      '/f'    => "<script>top.log.push('f')</script>",
      '/g'    => "<script>top.log.push('g')</script>",
      '/slow' => "<script>top.log.push('slow')</script>"
    }
  }
  let(:session) {
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      requests << path
      sleep 0.2 if path == '/slow'
      next [204, {}, []] if path == '/none'

      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\">#{pages.fetch(path)}"]]
    })
  }

  # The page with `frame`, `far` down the page, its `load` logged as `page` and the frame's as `c`; `run` once loaded.
  def visit_with(frame = 'src="/f"', far: 6000, run: nil)
    visit_page <<~HTML
      <div id="above" style="height: #{far}px"></div>
      <iframe id="i" name="n" loading="lazy" #{frame} onload="log.push('c')"></iframe>
    HTML
    after(run) if run
  end

  def visit_page(body)
    pages['/'] = "<script>window.log = []; onload = () => { log.push('page'); }</script><body>#{body}"
    session.visit '/'
  end

  # What is logged since the page began, 400 ms after its load.
  def after_a_while
    session.evaluate_async_script('setTimeout(() => arguments[0](log), 400)')
  end

  # What is logged past the page's load, 400 ms after `run`.
  def after(run)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], i = document.getElementById('i');
      log.length = 0;
      #{run};
      setTimeout(() => done(log), 400);
    JS
  end

  def frame_url = session.evaluate_script("document.getElementById('i').contentWindow.location.href")

  it 'is requested as it nears the viewport, not before' do
    visit_with
    expect(session.evaluate_script('log')).to eq(%w[page])
    expect(requests).to eq(%w[/])
    expect(frame_url).to eq('about:blank')
    expect(after('i.scrollIntoView()')).to eq(%w[f c])
    expect(frame_url).to end_with('/f')
  end

  it 'comes after the load of a page that waits for nothing else, near the viewport too' do
    visit_with 'src="/slow"', far: 0
    expect(after_a_while).to eq(%w[page slow c])
  end

  # (HTML has the page's load wait for no navigation that was lazy loaded)
  it 'delays the load of its page once its navigation has begun, not while it is put off' do
    pages['/late'] = 'late'
    visit_with 'src="/slow"></iframe><img src="/late"><iframe', far: 0
    expect(session.evaluate_script('log') - %w[c]).to eq(%w[slow page])

    ["i.loading = 'eager'", "i.contentWindow.location = '/slow'"].each do |run|
      visit_with "src=\"/slow\"></iframe><script>#{run}</script><iframe"
      expect(session.evaluate_script('log') - %w[c]).to eq(%w[slow page])
    end
  end

  it 'goes to the URL its attributes gave as it was put off, under the referrer policy they set then' do
    pages['/f'] = "<script>top.log.push('f ' + document.referrer.length)</script>"
    visit_with 'src="f" referrerpolicy="no-referrer"'
    expect(after(<<~JS)).to eq(['f 0', 'c'])
      i.referrerPolicy = 'unsafe-url';
      document.head.append(Object.assign(document.createElement('base'), {href: '/elsewhere/'}));
      i.loading = 'eager'
    JS
  end

  it 'keeps the window a script read before it loaded' do
    visit_with
    expect(after('i.contentWindow.mark = 1; i.scrollIntoView()')).to eq(%w[f c])
    expect(session.evaluate_script("document.getElementById('i').contentWindow.mark")).to eq(1)
  end

  it 'runs the `javascript:` URL put off, and has its load' do
    visit_with 'src="javascript:void top.log.push(\'js\')"'
    expect(after("i.loading = 'eager'")).to eq(%w[js c])
  end

  it 'is not loaded in a closed <details> till it is opened' do
    visit_with 'hidden></iframe><details id="d"><summary>s</summary><iframe loading="lazy" src="/f"></iframe></details><iframe', far: 0
    expect(after('')).to eq([])
    expect(requests).to eq(%w[/])
    expect(after('d.open = true')).to eq(%w[f])
  end

  {
    "i.loading = 'eager'"            => %w[f c],
    "i.removeAttribute('loading')"   => %w[f c],
    "i.setAttribute('loading', 'x')" => %w[f c],
    "i.setAttribute('loading', 'LAZY')" => [],

    "i.src = '/g'"                                                    => [],
    "i.loading = 'eager'; i.src = '/g'"                               => %w[g c],
    "i.src = '/g'; i.scrollIntoView()"                                => %w[g c],
    "i.contentWindow.location = '/g'"                                 => %w[g c],
    "open('/g', 'n')"                                                 => %w[g c],
    "const a = document.body.appendChild(document.createElement('a')); a.href = '/g'; a.target = 'n'; a.click()"       => %w[g c],
    "const f = document.body.appendChild(document.createElement('form')); f.action = '/g'; f.target = 'n'; f.submit()" => %w[g c]
  }.each do |run, expected|
    it "loads #{expected.empty? ? 'nothing' : expected.first} as the page does `#{run}`" do
      visit_with
      expect(after(run)).to eq(expected)
    end
  end

  it 'is loaded no more once a navigation took the place of the one put off, though that one makes no document' do
    visit_with
    expect(after("open('/none', 'n'); setTimeout(() => i.scrollIntoView(), 100)")).to eq([])
    expect(requests).to eq(%w[/ /none])
  end

  # (Chrome loads no more what `navigation.reload()` found put off, where `location.reload()` leaves it; HTML's reload of the
  # initial about:blank, in either, is no navigation of the container's attributes: Firefox)
  it 'is still to load once its initial document was reloaded' do
    %w[location.reload() navigation.reload()].each do |reload|
      visit_with
      expect(after("i.contentWindow.#{reload}")).to eq([]), reload
      expect(frame_url).to eq('about:blank')
      expect(after('i.scrollIntoView()')).to eq(%w[f c]), reload
    end
  end

  it 'is loaded where it takes no room or is not visible, not where it has no box' do
    ['width: 0; height: 0; border: 0', 'visibility: hidden'].each do |style|
      visit_with "src=\"/f\" style=\"#{style}\"", far: 0
      expect(after('')).to be_empty
      expect(frame_url).to end_with('/f')
    end
    visit_with 'src="/f" style="display: none"', far: 0
    expect(frame_url).to eq('about:blank')
    expect(after("i.style.display = 'block'")).to eq(%w[f c])
  end

  it 'puts off a later navigation of its attributes too, its document the one it has till then' do
    visit_with far: 0
    expect(after("document.getElementById('above').style.height = '6000px'; setTimeout(() => { i.src = '/g' }, 50)")).to eq([])
    expect(frame_url).to end_with('/f')
    expect(after('i.scrollIntoView()')).to eq(%w[g c])
  end

  # The navigation under way as a later one is put off goes on: to where it began, whatever its attributes say now.
  {
    "one in flight, pushed far down"  => ["i.src = '/slow'; i.loading = 'eager'; setTimeout(() => { i.loading = 'lazy'; i.src = '/g' }, 50)", %w[slow c]],
    'one begun in the same task'      => ["i.loading = 'eager'; i.loading = 'lazy'; i.src = '/g'", %w[f c]]
  }.each do |name, (run, expected)|
    it "leaves the navigation under way to end as its next is put off: #{name}" do
      visit_with
      expect(after(run)).to eq(expected)
      expect(requests).not_to include('/g')
      expect(after('i.scrollIntoView()')).to eq(%w[g c])
    end
  end

  # HTML "navigate" snapshots the container's sandboxing flags, not its processing the attributes.
  it 'is sandboxed as its container is once its navigation begins' do
    pages['/f'] = 'f'
    visit_with
    after("i.sandbox = 'allow-scripts'; i.loading = 'eager'")
    expect(session.evaluate_script("document.getElementById('i').contentDocument")).to be_nil
    visit_with 'src="/f" sandbox="allow-scripts"'
    after("i.removeAttribute('sandbox'); i.loading = 'eager'")
    expect(session.evaluate_script("document.getElementById('i').contentDocument.body.textContent").strip).to eq('f')
  end

  {
    'to a fragment'            => "i.contentWindow.location.hash = 'q'",
    'to a `javascript:` URL'   => "i.contentWindow.location = 'javascript:void 0'"
  }.each do |name, run|
    it "is loaded no more once the frame is navigated #{name}" do
      visit_with
      expect(after("#{run}; setTimeout(() => i.scrollIntoView(), 100)")).to be_empty
      expect(requests).to eq(%w[/])
      expect(frame_url).to start_with('about:blank')
    end
  end

  it 'delays the load of its page near the viewport, where another frame does' do
    visit_with 'src="/slow"></iframe><iframe src="/g"', far: 0
    expect(session.evaluate_script('log').grep_v('c')).to eq(%w[g slow page])
  end

  # What is in flight is still to land as the browser renders, and so looks at how far the lazy frames are.
  it 'is looked at while the frame the load waits for is in flight, whatever that one does as it loads' do
    visit_with 'src="/slow"></iframe><iframe src="/g" onload="above.style.height = \'9000px\'"', far: 0
    expect(session.evaluate_script('log').grep_v('c')).to eq(%w[g slow page])

    visit_with 'src="/slow"></iframe><iframe src="/g" onload="document.open()"', far: 0
    expect(requests.last(3)).to eq(%w[/ /g /slow])
  end

  it 'comes after the load of a page whose last frame inserts it as it loads, or is removed before that' do
    lazy = '<iframe loading="lazy" src="/slow"></iframe>'
    visit_page <<~HTML
      <template id="t">#{lazy}</template><iframe src="/g" onload="document.body.append(t.content)"></iframe>
    HTML
    expect(after_a_while).to eq(%w[g page slow])

    visit_page <<~HTML
      #{lazy}<iframe id="g" src="/g"></iframe>
      <script>document.addEventListener('DOMContentLoaded', () => { g.remove(); })</script>
    HTML
    expect(after_a_while).to eq(%w[page slow])
  end

  it 'delays the load of the frame it is near the top of, beside another one' do
    pages['/w'] = <<~HTML
      <script>onload = () => { top.log.push('w'); }</script>
      <iframe loading="lazy" src="/slow"></iframe><iframe src="/g"></iframe>
    HTML
    visit_with '></iframe><iframe src="/w"', far: 0
    expect(session.evaluate_script('log')).to eq(%w[g slow w c page])
  end

  it 'is not scrolled to, nor loaded, as it is focused, by a script or by Tab' do
    [-> { session.execute_script("document.getElementById('i').focus()") }, -> { session.send_keys(:tab) }].each do |focus|
      visit_with
      focus.()
      expect(after('')).to eq([])
      expect(session.evaluate_script("[scrollY, document.activeElement.id]")).to eq([0, 'i'])
    end
  end

  it 'is at its initial document to a test that enters it' do
    visit_with
    session.within_frame('i') { expect(session.evaluate_script('location.href')).to eq('about:blank') }
  end
end
