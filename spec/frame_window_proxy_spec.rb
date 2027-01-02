# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A frame's WindowProxy is one object however its navigable's active document changes (HTML "browsing context"): the
# `contentWindow` a script kept is the frame's next document's window too, from that document's first script on — in
# its parent, and in a sibling frame holding it through `parent.frames` — and, the frame removed, one whose browsing
# context is gone: closed, with no `parent`, `top`, `frameElement` or `opener`.
RSpec.describe "a frame's WindowProxy across its navigations" do
  include PollUntil

  let(:session) do
    simulated_session(lambda {|env|
      html = ->(body) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html>#{body}"]] }
      case env['PATH_INFO']
      when '/' then html.('<iframe src="/a"></iframe><iframe src="/s"></iframe>')
      when '/a' then html.('<title>A</title>')
      when '/b' then html.('<title>B</title><script>window.sawSelf = parent.fw.document === document</script>')
      when '/s' then html.('<script>window.held = () => parent.frames[0]</script>')
      when '/n' then html.('<iframe src="/m"></iframe>')
      when '/m' then html.('<iframe src="/a"></iframe>')
      else html.('')
      end
    })
  end

  it 'stays the one object, over the new document from its first script on' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script('window.fw = frames[0]; window.kept = frames[1].held(); fw.location.href = "/b"')
    expect(poll_until { session.evaluate_script('fw.document.title') == 'B' }).to be(true)
    expect(session.evaluate_script('[fw === frames[0], fw === document.querySelector("iframe").contentWindow, fw.sawSelf]')).to eq([true, true, true])
    expect(session.evaluate_script('[frames[1].held() === kept, kept.document.title]')).to eq([true, 'B'])
  end

  it 'makes the next document, where no build is coming for it, as it is used' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script('window.fw = frames[0]; window.kept = frames[1].held(); document.querySelector("iframe").src = "about:blank"')
    session.evaluate_script('1')
    expect(session.evaluate_script('[kept.document.URL, fw.document.URL, fw === frames[0], kept === frames[1].held()]')).to eq(
      ['about:blank', 'about:blank', true, true]
    )
  end

  it 'is gone with a navigable destroyed before its next document is made' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script('window.fw = frames[0]; const f = document.querySelector("iframe"); f.src = "about:blank"; f.remove()')
    expect(session.evaluate_script('[fw.closed, fw.parent, fw.top]')).to eq([true, nil, nil])
    # (…and with the document its container is in, navigated away)
    session.visit '/n'
    expect(poll_until { session.evaluate_script('frames[0].frames[0]?.document.title') == 'A' }).to be(true)
    session.execute_script('window.g = frames[0].frames[0]; frames[0].document.querySelector("iframe").src = "about:blank"; frames[0].location.href = "/a"')
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' && session.evaluate_script('g.closed') }).to be(true)
    expect(session.evaluate_script('[g.parent, g.top]')).to eq([nil, nil])
  end

  # (…a bounded gap: HTML's WindowProxy reports the next window without it, which no JS Proxy can — platform-globals.js)
  it 'answers a property defined non-configurable over its last window as it was defined' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script('window.fw = frames[0]; Object.defineProperty(fw, "x", {value: 1, configurable: false}); fw.location.href = "/b"')
    expect(poll_until { session.evaluate_script('fw.document.title') == 'B' }).to be(true)
    expect(session.evaluate_script('[fw.x, "x" in fw, Object.getOwnPropertyDescriptor(fw, "x").value, Reflect.ownKeys(fw).includes("x")]')).to eq(
      [1, true, 1, true]
    )
  end

  it 'leaves a removed frame inert' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script('window.fw = frames[0]; document.querySelector("iframe").remove()')
    expect(session.evaluate_script('[fw.closed, fw.parent, fw.top, fw.frameElement, fw.opener]')).to eq([true, nil, nil, nil, nil])
  end

  # …its timers, animation frame callbacks and microtasks set through its own functions — which stay its own, as in Chrome
  # and Firefox — never run, none of them throwing: its document is no longer fully active
  # (html/webappapis/timers/settimeout-detached-iframe.html).
  it "runs nothing a removed frame's window queues, its functions its own" do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script(<<~JS)
      window.fw = frames[0];
      window.own = [fw.setTimeout, fw.setInterval, fw.clearTimeout, fw.requestAnimationFrame, fw.queueMicrotask];
      window.ran = [];
      document.querySelector('iframe').remove();
      fw.setTimeout(() => ran.push('timeout'), 0);
      fw.setInterval(() => ran.push('interval'), 10);
      fw.requestAnimationFrame(() => ran.push('frame'));
      fw.queueMicrotask(() => ran.push('microtask'));
      fw.clearTimeout(1);
      fw.cancelAnimationFrame(1);
    JS
    session.execute_script('setTimeout(() => window.waited = true, 50)')
    expect(poll_until { session.evaluate_script('window.waited') == true }).to be(true)
    expect(session.evaluate_script(<<~JS)).to eq([true, []])
      [[fw.setTimeout, fw.setInterval, fw.clearTimeout, fw.requestAnimationFrame, fw.queueMicrotask].every((f, i) => f === own[i]), ran]
    JS
  end

  # …nor what its own last task sets as it removes its frame: that task runs to its end, setting them — none run
  # (Chrome).
  it 'runs nothing a frame sets in the task that removes it' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    session.execute_script(<<~JS)
      window.ran = [];
      frames[0].eval(`setTimeout(() => {
        const p = parent;
        p.document.querySelector('iframe').remove();
        setTimeout(() => p.ran.push('timeout'), 0);
        setInterval(() => p.ran.push('interval'), 1);
        requestAnimationFrame(() => p.ran.push('frame'));
        requestIdleCallback(() => p.ran.push('idle'));
        queueMicrotask(() => p.ran.push('microtask'));
      }, 0)`);
    JS
    session.execute_script('setTimeout(() => window.waited = true, 200)')
    expect(poll_until { session.evaluate_script('window.waited') == true }).to be(true)
    expect(session.evaluate_script('ran')).to eq([])
  end

  # (HTML §7.2.3.2: a WindowProxy's [[SetPrototypeOf]] is "SetImmutablePrototype")
  it 'keeps its prototype, by __proto__ too' do
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0].document.title') == 'A' }).to be(true)
    expect(session.evaluate_script(<<~JS)).to eq([true, 'TypeError', true, 'fine'])
      (() => {
        const view = frames[0], proto = Object.getPrototypeOf(view);
        const set = (to) => { try { view.__proto__ = to; return 'fine'; } catch (e) { return e.name; } };
        return [proto === view.Window.prototype, set({}), Object.getPrototypeOf(view) === proto && view.eval('Object.getPrototypeOf(window) === Window.prototype'), set(proto)];
      })()
    JS
  end
end
