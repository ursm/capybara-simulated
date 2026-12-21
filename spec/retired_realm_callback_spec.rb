require 'capybara/simulated'
require_relative 'support/session_teardown'

# A function of a document that is no longer fully active — its frame navigated away from or removed, its pop-up
# navigated, its page navigated away from — handed as a CALLBACK to a document that is: Chrome and Firefox run none of
# them (a listener, a callback interface's `handleEvent`, an event handler, a timer's handler, a microtask, a mutation
# observer's and an animation frame's callback), as HTML says of an event handler ("If callback's associated realm's
# global object is a Window object whose associated Document is not fully active, then return"). Called DIRECTLY it
# runs, in all three, reading its own document — and, as its Location's relevant Document is its browsing context's
# active one, the URL of the document its frame or pop-up went on to (a page's realm reads an empty document there, a
# gap CLAUDE.md lists). A promise reaction of a removed frame's runs, of a navigated one's not, as in both browsers.
#
# Chrome 159 and Firefox 162, measured 2026-12-21 (`label:document title:location.pathname`):
#   frame   — C, F: direct:old:/f2, forEach:old:/f2
#   popup   — C, F: direct:old:/f2, forEach:old:/f2
#   removed — C: direct:old:/f1, forEach:old:/f1, then:old:/f1; F the same, its location '' and its title ''
#   page    — C, F: direct:old:/f2, forEach:old:/f2
RSpec.describe 'a callback of a document no longer fully active' do
  let(:old_document_helpers) {
    <<~JS
    var mk = (name, log) => function () { log.push(name + ':' + document.title + ':' + location.pathname); return true; };
    var obj = (name, log) => ({ handleEvent: mk(name, log) });
    JS
  }

  # `w` the old document's helpers, run as callbacks of the document this runs in: the log they keep.
  let(:exercise) {
    <<~JS
    function exercise(w) {
      const log = [], m = (n) => w.mk(n, log);
      const el = document.body.appendChild(document.createElement('div'));
      m('direct')();
      el.addEventListener('x', m('listener'));
      el.addEventListener('x', w.obj('handleEvent', log));
      el.addEventListener('x', m('once'), { once: true });
      el.onclick = m('onclick');
      el.dispatchEvent(new Event('x'));
      el.click();
      setTimeout(m('setTimeout'), 0);
      queueMicrotask(m('queueMicrotask'));
      requestAnimationFrame(m('requestAnimationFrame'));
      new MutationObserver(m('MutationObserver')).observe(el, { attributes: true });
      el.setAttribute('a', '1');
      Promise.resolve().then(m('then'));
      [1].forEach(m('forEach'));
      return log;
    }
    JS
  }

  let(:pages) {
    {
      '/f1'  => "<title>old</title><script>#{old_document_helpers}</script>",
      '/f2'  => '<title>new</title>',
      '/top' => "<title>old</title><script>#{old_document_helpers}</script>",
      '/'    => "<title>main</title><script>#{exercise}</script>"
    }
  }
  let(:session) {
    pages = self.pages
    simulated_session(lambda {|env|
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{pages.fetch(env['PATH_INFO'], '')}"]]
    })
  }

  def run(script) = session.execute_script(script)
  def read(expr) = session.evaluate_script(expr)
  # The log `exercise` kept, once its timers and its animation frame are past.
  def log_after(expr = 'window.log')
    read('new Promise((resolve) => setTimeout(() => requestAnimationFrame(() => setTimeout(resolve, 20)), 20))')
    read(expr)
  end

  def frame_at_f1
    session.visit '/'
    run("window.f = document.body.appendChild(Object.assign(document.createElement('iframe'), { src: '/f1' }))")
    expect(read('f.contentDocument.title')).to eq('old')
    run('window.w0 = { mk: f.contentWindow.mk, obj: f.contentWindow.obj }')
  end

  it "runs none of a navigated frame's as a callback, and reads the URL its frame went on to" do
    frame_at_f1
    run("f.src = '/f2'")
    expect(read('f.contentDocument.title')).to eq('new')
    run('window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:/f2', 'forEach:old:/f2'])
  end

  it "runs a removed frame's promise reaction alone" do
    frame_at_f1
    run('f.remove(); window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:/f1', 'forEach:old:/f1', 'then:old:/f1'])
  end

  it "runs none of a navigated pop-up's as a callback, and reads the URL it went on to" do
    session.visit '/'
    run("window.p = open('/f1', 'pw')")
    expect(read('p.document.title')).to eq('old')
    run("window.w0 = { mk: p.mk, obj: p.obj }; p.location = '/f2'")
    expect(read('p.document.title')).to eq('new')
    run('window.log = exercise(w0)')
    expect(log_after).to eq(['direct:old:/f2', 'forEach:old:/f2'])
  end

  # (…the page's realm number its next document's too: its old function reads an empty document, CLAUDE.md's gap)
  it "runs none of a page's it navigated away from as a callback of a pop-up's" do
    session.visit '/top'
    run("window.p = open('/', 'holder'); p.addEventListener('load', () => { p.w0 = { mk, obj }; })")
    holder = session.windows.last
    expect(session.within_window(holder) { read('typeof w0.mk') }).to eq('function')
    session.visit '/f2'
    session.within_window(holder) do
      run('window.log = exercise(w0)')
      expect(log_after).to eq(['direct::/f2', 'forEach::/f2'])
    end
  end

  it "runs a live frame's as a callback, reading its own URL" do
    frame_at_f1
    run('window.log = exercise(w0)')
    expect(log_after).to contain_exactly(
      'direct:old:/f1', 'listener:old:/f1', 'handleEvent:old:/f1', 'once:old:/f1', 'onclick:old:/f1', 'setTimeout:old:/f1',
      'queueMicrotask:old:/f1', 'requestAnimationFrame:old:/f1', 'MutationObserver:old:/f1', 'then:old:/f1', 'forEach:old:/f1'
    )
  end
end
