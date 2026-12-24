# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The Fullscreen API (fullscreen.rs): an element a user's gesture makes fullscreen covers the viewport in the top layer,
# and leaves it by `exitFullscreen()`, Escape or its removal, each told of at the next frame. Every figure Chrome's and
# Firefox's (2026-12-24).
RSpec.describe 'fullscreen' do
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <div id=w style="transform: scale(.5)"><div id=a style="width: 50px">x<p id=in>y</p></div></div>
    <div id=p popover>pop</div>
    <button id=b>go</button>
    <iframe id=allowed allowfullscreen srcdoc="<button id=ib>go</button><script>L=[];ib.onclick=()=>ib.requestFullscreen().then(()=>L.push('ok'),(e)=>L.push(e.name))</script>"></iframe>
    <iframe id=refused srcdoc="<p>x"></iframe>
    <script>
      window.L = [];
      for (const type of ['fullscreenchange', 'fullscreenerror'])
        document.addEventListener(type, (e) => L.push(`${type} ${e.target.id || e.target.nodeName} ${document.fullscreenElement?.id}`));
      window.ask = (el) => el.requestFullscreen().then(() => L.push('ok'), (e) => L.push(e.name));
      b.onclick = () => ask(a);
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' } }

  def js(script) = session.execute_script(script)
  def value(script) = session.evaluate_script(script)

  def log
    sleep 0.05
    value('L.splice(0)')
  end

  def enter
    session.find('#b').click
    log
  end

  it 'covers the viewport with the element a click asks for' do
    session.find('#b').click
    expect(log).to eq(['ok', 'fullscreenchange a a'])
    expect(value("[a.matches(':fullscreen'), a.matches(':modal'), getComputedStyle(a).position, a.getBoundingClientRect().width === innerWidth]")).to eq([true, true, 'fixed', true])
    expect(value('document.elementFromPoint(300, 300).id')).to eq('a')
  end

  it 'refuses a script no gesture let ask' do
    js 'ask(a)'
    expect(log).to eq(['TypeError', 'fullscreenerror a undefined'])
    expect(value("a.matches(':fullscreen')")).to be(false)
  end

  it 'leaves by exitFullscreen(), which rejects with nothing fullscreen' do
    enter
    js "document.exitFullscreen().then(() => L.push('exited'))"
    expect(log).to eq(['exited', 'fullscreenchange a undefined'])
    expect(value('[document.fullscreenElement, getComputedStyle(a).position]')).to eq([nil, 'static'])
    js "document.exitFullscreen().catch((e) => L.push(e.name))"
    expect(log).to eq(['TypeError'])
  end

  # (…the page's to cancel first: HTML "close requests", where Firefox keeps the key from the page)
  it 'leaves on Escape' do
    enter
    session.send_keys :escape
    expect(log).to eq(['fullscreenchange a undefined'])
    expect(value('document.fullscreenElement')).to be_nil
  end

  it 'leaves as the element is removed' do
    enter
    js 'w.remove()'
    expect(log).to eq(['fullscreenchange #document undefined'])
  end

  it 'leaves the root laid out as it was' do
    before = value('[document.documentElement.offsetWidth, document.body.offsetWidth]')
    js 'b.onclick = () => ask(document.documentElement)'
    expect(enter).to eq(['ok', 'fullscreenchange HTML '])
    expect(value('[document.documentElement.offsetWidth, document.body.offsetWidth]')).to eq(before)
    expect(value('getComputedStyle(document.documentElement).position')).to eq('static')
  end

  it 'leaves once for elements removed together' do
    js "for (const id of ['first', 'second']) { const d = document.createElement('div'); d.id = id; w.append(d) }"
    js 'first.append(b); b.onclick = () => ask(document.fullscreenElement ? second : first)'
    2.times { enter }
    expect(value('document.fullscreenElement.id')).to eq('second')
    js 'w.remove()'
    expect(log).to eq(['fullscreenchange #document undefined'])
  end

  it 'is no more for an element a popover hidden for it took out of the document' do
    js "p.addEventListener('beforetoggle', (e) => { if (e.newState === 'closed') a.remove() }); b.onclick = () => { p.showPopover(); ask(a) }"
    session.find('#b').click
    expect(log).to eq(['ok', 'fullscreenchange #document undefined'])
    js "document.exitFullscreen().catch((e) => L.push(e.name))"
    expect(log).to eq(['TypeError'])
  end

  it 'leaves as the document of a frame made fullscreen goes' do
    session.within_frame('allowed') { session.find('#ib').click }
    expect(log).to eq(['fullscreenchange allowed allowed'])
    js "allowed.srcdoc = 'gone'"
    sleep 0.2
    expect(log).to eq(['fullscreenchange allowed undefined'])
  end

  it 'takes the focus from what is outside of it, which none can focus' do
    enter
    expect(value('[document.activeElement.tagName, (b.focus(), document.activeElement.tagName)]')).to eq(%w[BODY BODY])
    js 'document.exitFullscreen()'
    sleep 0.05
    expect(value('(b.focus(), document.activeElement.id)')).to eq('b')
  end

  it 'is none of the next document of a window kept for it' do
    popup = session.window_opened_by { js "window.popup = open(''); popup.document.body.innerHTML = '<button id=pb>go</button>'; popup.pb.onclick = () => popup.document.documentElement.requestFullscreen()" }
    session.within_window(popup) do
      session.find('#pb').click
      sleep 0.05
      expect(value('document.fullscreenElement?.tagName')).to eq('HTML')
      js "location = '/next'"
      session.find('#b')
      expect(value("[document.fullscreenElement, document.documentElement.matches(':fullscreen'), L.length]")).to eq([nil, false, 0])
    end
  end

  # (…the element alone, not the host a document's `fullscreenElement` retargets it to, whose `:fullscreen` the text matches
  # too: Fullscreen's "shadow host in the top layer" — Chrome 159 and Firefox 162, nested hosts too)
  it 'is matched by no host of the shadow tree holding it' do
    js "w.attachShadow({mode: 'open'}).innerHTML = '<div id=in>x</div>'; b.onclick = () => ask(w.shadowRoot.getElementById('in'))"
    enter
    expect(value("[w.matches(':fullscreen'), w.matches(':modal'), w.shadowRoot.getElementById('in').matches(':fullscreen'), document.fullscreenElement.id]")).to eq([false, false, true, 'w'])
  end

  it 'refuses a popover showing, and to show a fullscreen element as one' do
    js 'b.onclick = () => { p.showPopover(); ask(p); }'
    session.find('#b').click
    expect(log).to eq(['TypeError', 'fullscreenerror p undefined'])
    js 'p.hidePopover(); b.onclick = () => ask(a)'
    enter
    expect(value("(() => { a.popover = 'manual'; try { a.showPopover(); } catch (e) { return e.name; } })()")).to eq('InvalidStateError')
  end

  it 'makes the iframe of a fullscreen element fullscreen, where its attribute allows it' do
    session.within_frame('allowed') { session.find('#ib').click }
    sleep 0.05
    expect(value("[allowed.contentWindow.L.join(), document.fullscreenElement?.id, allowed.contentDocument.fullscreenElement?.id, allowed.contentDocument.fullscreenEnabled, refused.contentDocument.fullscreenEnabled]")).to eq(['ok', 'allowed', 'ib', true, true])
  end
end
