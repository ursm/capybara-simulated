# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Paint Timing: the `paint` entries of a document. Chrome 159 and Firefox 162 both have `first-contentful-paint` (2026-12-29);
# `first-paint`, which the text leaves to the user agent, is Chrome's alone.
RSpec.describe 'paint timing' do
  def visit_page(body)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]] })
    session.visit '/'
    session
  end

  # The names of the paints there are 200 ms after `run`.
  def paints(session, run = '')
    session.evaluate_async_script("const done = arguments[0]; #{run}; setTimeout(() => done(performance.getEntriesByType('paint').map((e) => e.name)), 200)")
  end

  let(:both) { %w[first-paint first-contentful-paint] }

  it 'is there for a page that first asks once it is loaded' do
    session = visit_page('<p>text')

    expect(session.evaluate_script("performance.getEntriesByType('paint').map((e) => e.name)")).to eq(both)
    # (…Firefox's; Chrome's `startTime` is its `presentationTime`)
    expect(session.evaluate_script("(() => { const e = performance.getEntriesByName('first-contentful-paint')[0]; return [e instanceof PerformancePaintTiming, e.entryType, e.duration, e.startTime === e.paintTime, e.presentationTime, Object.keys(e.toJSON()).includes('paintTime')]; })()")).to eq([true, 'paint', 0, true, nil, true])
    expect(session.evaluate_script("performance.getEntries().filter((e) => e.entryType === 'paint').length")).to eq(2)
  end

  it 'comes with the first text or image to be seen' do
    session = visit_page('<div id="d" style="width: 10px; height: 10px"> </div>')

    expect(paints(session)).to                                       eq([])
    expect(paints(session, "d.style.background = 'red'")).to         eq(%w[first-paint])
    expect(paints(session, "d.style.background = 'linear-gradient(red, blue)'")).to eq(%w[first-paint])
    expect(paints(session, "d.style.opacity = 0; d.textContent = 'text'")).to eq(%w[first-paint])
    expect(paints(session, "d.style.opacity = 1; d.style.visibility = 'hidden'")).to eq(%w[first-paint])
    expect(paints(session, "d.style.visibility = ''; d.style.position = 'absolute'; d.style.left = '-100px'")).to eq(%w[first-paint])
    # (…in its document's scrolling area, though out of the viewport)
    expect(paints(session, "d.style.left = 0; d.style.top = '9000px'")).to eq(both)
  end

  # (…Chrome's, as WPT's fcp-only/mask-image.html asks; Firefox and the text have none of a mask)
  it 'comes with an image that masks a box, once it has come' do
    session = visit_page('<div id="d" style="width: 10px; height: 10px"></div>')

    expect(paints(session, "d.style.maskImage = 'linear-gradient(red, blue)'")).to eq([])
    expect(paints(session, <<~JS)).to eq(both)
      d.style.maskImage = `url("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10'/></svg>")`
    JS
  end

  # What each page has by the time it asks, its first contentful paint within 100 ms of the time given (nil: none).
  {
    'text written later'              => ["<body><script>setTimeout(() => { document.body.append('text') }, 300)</script>", 300, 300],
    'text written on a painted page'  => ["<body style='background: red'><script>setTimeout(() => { document.body.append('text') }, 300)</script>", 0, 300],
    'hidden text taken away'          => ["<body><p id='p' style='display: none'>text<script>setTimeout(() => { p.remove() }, 300)</script>", nil, nil],
    'text beside a hidden image'      => ["<body><img hidden><script>setTimeout(() => { document.body.append('text') }, 300)</script>", 300, 300],
    'text that is no more to be seen' => ["<body style='opacity: 0'><p>text", nil, nil]
  }.each do |what, (markup, first, content)|
    it "has the times of #{what}, for a page that asks after" do
      session = visit_page(markup)
      expect(session.evaluate_async_script(<<~JS)).to eq([first, content])
        const done = arguments[0];
        setTimeout(() => {
          const at = (name) => { const e = performance.getEntriesByName(name)[0]; return e ? Math.floor(e.startTime / 100) * 100 : null; };
          done(['first-paint', 'first-contentful-paint'].map(at));
        }, 600);
      JS
    end
  end

  it 'comes no sooner than what it is of' do
    session = visit_page('')
    expect(session.evaluate_async_script(<<~JS)).to be(true)
      const done = arguments[0];
      let written;
      new PerformanceObserver((list) => done(list.getEntries()[0].startTime >= written)).observe({type: 'paint'});
      setTimeout(() => { for (let i = 0; i < 1e6; i++); written = performance.now(); document.body.append('text'); }, 30);
    JS
  end

  # (…a list's symbol is content for Firefox, a paint alone for Chrome; every paint of no content Chrome's)
  it "is of what is seen: a control's text, a list's numbers, an image's alternative, and nothing clipped away" do
    cases = {
      '<input placeholder="x">'                                      => both,
      '<input type="submit">'                                        => both,
      '<input type="submit" value="">'                               => %w[first-paint],
      '<input type="date">'                                          => both,
      '<select><option>x</select>'                                   => both,
      '<select></select>'                                            => %w[first-paint],
      '<ol><li></ol>'                                                => both,
      '<details></details>'                                          => both,
      '<ul><li></ul>'                                                => %w[first-paint],
      '<p>&nbsp;'                                                    => both,
      '<p>&#8203;&shy;&lrm;'                                         => [],
      '<p style="clip-path: inset(100%)">x'                          => [],
      '<div style="height: 0; overflow: hidden"><p>x</div>'          => [],
      '<p style="height: 9px; outline: 2px solid">'                  => %w[first-paint],
      '<p style="height: 9px; box-shadow: 0 0 5px red">'             => %w[first-paint]
    }
    seen = cases.keys.to_h {|markup| [markup, paints(visit_page(markup))] }
    expect(seen).to eq(cases)
    session = simulated_session(->(env) { env['PATH_INFO'] == '/' ? [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><img alt="x" src="/none">']] : [404, {}, []] })
    session.visit '/'
    expect(paints(session)).to eq(both)
  end

  it 'waits, in a frame, for the frame to be seen' do
    session = visit_page('<iframe id="f" srcdoc="text" style="position: absolute; opacity: 0"></iframe>')
    paints  = ->(run) { session.evaluate_async_script("const done = arguments[0], w = f.contentWindow; w.performance.getEntriesByType('paint'); #{run}; setTimeout(() => done(w.performance.getEntriesByType('paint').length), 200)") }
    expect(paints.call('')).to eq(0)
    expect(paints.call("f.style.opacity = ''; f.style.visibility = 'hidden'; w.requestAnimationFrame(() => {})")).to eq(0)
    expect(paints.call("f.style.visibility = ''; f.style.left = '-9999px'; w.requestAnimationFrame(() => {})")).to eq(0)
    expect(paints.call("f.style.left = 0; w.requestAnimationFrame(() => {})")).to eq(2)
  end

  it 'is told to an observer, once' do
    session = visit_page('<div id="d"></div>')
    session.execute_script("window.seen = []; new PerformanceObserver((list) => seen.push(...list.getEntries().map((e) => e.name))).observe({type: 'paint', buffered: true})")

    expect(paints(session, "d.textContent = 'text'")).to eq(both)
    expect(paints(session, "d.textContent = 'more'")).to eq(both)
    expect(session.evaluate_script('seen')).to           eq(both)
  end

  it 'is a type a window supports, and no worker' do
    session = visit_page('<p>text')

    expect(session.evaluate_script("PerformanceObserver.supportedEntryTypes.includes('paint')")).to be(true)
    expect(session.evaluate_async_script("new Worker(URL.createObjectURL(new Blob(['postMessage([PerformanceObserver.supportedEntryTypes.includes(\"paint\"), typeof PerformancePaintTiming])']))).onmessage = (e) => arguments[0](e.data)")).to eq([false, 'undefined'])
  end
end
