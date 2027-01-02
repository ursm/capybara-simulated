# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The natural size of a replaced element under `zoom`, and of an image a background or `content` shows: CSS Viewport 1 has the
# property multiply "the natural size of all replaced elements, background images, and nested frames". The driver's was the size
# without it, and a zoomed frame's page as wide as its zoomed box. Chrome 159 and Firefox 162 alike but where a comment gives them
# apart (2027-01-02).
RSpec.describe 'a natural size under zoom' do
  svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='30' height='20'/%3E"

  before do
    page = '<!DOCTYPE html><meta charset="utf-8"><style>body { margin: 0; width: 1000px } iframe { border: 0 } #t * { display: block }</style><div id="t" style="float: left"></div>'
    @session = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [page]] })
    @session.visit '/'
  end

  # How large the first element of the markup is laid out.
  def size(markup)
    @session.evaluate_async_script(<<~JS, markup)
      const [markup, done] = arguments;
      t.innerHTML = markup;
      setTimeout(() => {
        const {width, height} = t.firstElementChild.getBoundingClientRect();
        done([width, height]);
      }, 50);
    JS
  end

  {
    '<canvas style="zoom: 2"></canvas>'                                      => [600, 300],
    '<canvas width="40" height="20" style="zoom: 2"></canvas>'               => [80, 40],
    '<canvas width="40" height="20" style="zoom: 2; width: 10px"></canvas>'  => [20, 10],
    '<iframe style="zoom: 2"></iframe>'                                      => [600, 300],
    '<iframe style="zoom: .5"></iframe>'                                     => [150, 75],
    '<video style="zoom: 2"></video>'                                        => [600, 300],
    %(<img src="#{svg}" style="zoom: 2">)                                    => [60, 40],
    %(<object data="#{svg}" style="zoom: 2"></object>)                       => [60, 40],
    %(<input type="image" src="#{svg}" style="zoom: 2">)                     => [60, 40],
    # (…its default object size too: Chrome's, where Firefox leaves that one out)
    '<svg style="zoom: 2"></svg>'                                            => [600, 300]
  }.each do |markup, laid|
    it "sizes #{markup.sub(/data:[^"]*/, 'a 30x20 image')} by it" do
      expect(size(markup)).to eq(laid)
    end
  end

  it 'leaves the page of a zoomed frame its own pixels' do
    got = @session.evaluate_script(<<~JS)
      (() => {
        t.innerHTML = '<iframe width="100" height="50" style="zoom: 2"></iframe>';
        const {contentWindow: w, contentDocument: d} = t.firstChild;
        d.body.style.margin = 0;
        d.body.innerHTML = '<p style="margin: 0; width: 50%; height: 10px"></p>';
        return [w.innerWidth, w.innerHeight, d.documentElement.clientWidth, w.matchMedia('(width: 100px)').matches,
                d.querySelector('p').getBoundingClientRect().width, d.elementFromPoint(49, 9).localName, d.elementFromPoint(60, 9).localName];
      })()
    JS
    expect(got).to eq([100, 50, 100, true, 50, 'p', 'body'])
  end

  it 'leaves that page a whole number of them, whatever the zoom' do
    widths = [0.8, 1.1, 1.3, 0.67].map {|zoom|
      @session.evaluate_script(<<~JS, zoom)
        (() => {
          t.innerHTML = '<iframe width="200" height="100"></iframe>';
          t.firstChild.style.zoom = arguments[0];
          return [t.firstChild.contentWindow.innerWidth, t.firstChild.contentWindow.innerHeight];
        })()
      JS
    }
    expect(widths).to eq([[200, 100]] * 4)
  end

  # (CSSOM View's `long`, rounded: Chrome 159, Firefox 162)
  it 'tells the page the size of a frame of a fraction in whole pixels' do
    sizes = @session.evaluate_script(<<~JS)
      (() => {
        t.innerHTML = '<iframe frameborder="0" style="width: 100.7px; height: 50.3px"></iframe>';
        return [t.firstChild.contentWindow.innerWidth, t.firstChild.contentWindow.innerHeight];
      })()
    JS
    expect(sizes).to eq([101, 50])
  end

  it 'scrolls to what is in a zoomed frame where it is' do
    top = @session.evaluate_script(<<~JS)
      (() => {
        t.innerHTML = '<div style="height: 100px; overflow: auto"><iframe frameborder="0" width="100" height="500" style="zoom: 2"></iframe></div>';
        const d = t.querySelector('iframe').contentDocument;
        d.body.innerHTML = '<p style="position: absolute; top: 300px; margin: 0; height: 10px">';
        d.querySelector('p').scrollIntoView();
        return t.firstChild.scrollTop;
      })()
    JS
    expect(top).to eq(600)
  end

  it 'has a zoomed frame’s document the more of the display’s pixels' do
    got = @session.evaluate_script(<<~JS)
      (async () => {
        const loaded = (frame, srcdoc) => new Promise((resolve) => { frame.onload = resolve; frame.srcdoc = srcdoc; });
        t.innerHTML = '<iframe style="zoom: 2"></iframe>';
        const frame = t.firstChild;
        await loaded(frame, '<img srcset="data:,1 1x, data:,2 2x"><iframe style="zoom: 1.5"></iframe>');
        const { contentWindow: w, contentDocument: d } = frame;
        return [w.devicePixelRatio, w[0].devicePixelRatio, w.matchMedia('(resolution: 2dppx)').matches, d.images[0].currentSrc, devicePixelRatio];
      })()
    JS
    expect(got).to eq([2, 3, true, 'data:,2', 1])
  end

  it 'resizes the window of a frame whose zoom changes' do
    got = @session.evaluate_script(<<~JS)
      (async () => {
        t.innerHTML = '<iframe width="100" height="50"></iframe>';
        const w = t.firstChild.contentWindow, heard = [];
        w.document.body.innerHTML = '<style>@media (min-resolution: 1.5dppx) { p { width: 30px } }</style><p></p>';
        const width = () => w.getComputedStyle(w.document.querySelector('p')).width;
        heard.push(width());
        const query = w.matchMedia('(min-resolution: 1.5dppx)');
        query.onchange = () => heard.push(query.matches);
        w.addEventListener('resize', () => heard.push(w.innerWidth));
        const shown = () => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
        await shown();
        t.style.zoom = 2;
        await shown();
        await shown();
        return [...heard, width()];
      })()
    JS
    expect(got).to eq(['84px', 100, true, '30px'])
  end

  # …what is pressed on the page being found in the frame by the frame's own.
  it 'finds what a click in a zoomed frame is on' do
    @session.execute_script(<<~JS)
      t.innerHTML = '<iframe id="f" width="100" height="50" style="zoom: 2"></iframe>';
      const d = t.firstChild.contentDocument;
      d.body.style.margin = 0;
      d.body.innerHTML = '<button style="position: absolute; left: 60px; top: 30px; width: 30px; height: 10px; border: 0; padding: 0"></button>';
      d.addEventListener('click', (e) => { d.title = [e.target.localName, e.clientX, e.clientY].join(); });
    JS
    @session.within_frame('f') { @session.find('button').click }
    expect(@session.evaluate_script('t.firstChild.contentDocument.title')).to eq('button,75,35')
  end
end
