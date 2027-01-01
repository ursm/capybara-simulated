# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A media element's playback on the event loop's clock (media.rs `Media::moving`): its position moves on as it plays, at
# its rate, to the end of its resource. Each expectation is what Chrome 159 and Firefox 162 both do (2026-12-27), but
# where it names one.
RSpec.describe 'Media playback' do
  include PollUntil

  # `script` run in a page with a muted video `v` whose data is there, `log` its log and `w(ms)` a wait: the log, once
  # the script is done.
  def log_of(script)
    video = File.binread(File.expand_path('wpt/media/test.webm', __dir__))
    app = lambda {|env|
      next [200, {'content-type' => 'video/webm'}, [video]] if env['PATH_INFO'] == '/v.webm'

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><body><div><video id=v muted src=v.webm></video></div>
        <script>
          const v = document.querySelector('video'), L = [], log = (...a) => { L.push(a.join(' ')); };
          const w = (ms) => new Promise((r) => setTimeout(r, ms));
          for (const e of ['play', 'playing', 'pause', 'ended', 'seeking', 'seeked']) v.addEventListener(e, () => log(e));
          v.addEventListener('canplaythrough', async () => {
            try { #{script} } catch (e) { log('threw', e); }
            window.finished = true;
          }, { once: true });
        </script>
      HTML
    }
    s = simulated_session(app).tap {|session| session.visit '/' }
    poll_until { s.evaluate_script('window.finished === true') }
    s.evaluate_script('L')
  end

  it 'moves the position on at the playback rate, the same all through a task' do
    expect(log_of(<<~'JS')).to eq(%w[play playing true 1000 true 3000 3000 3500 pause 3500])
      const at = () => log(Math.round(v.currentTime * 1000));
      await v.play();
      const from = v.currentTime;
      for (const until = Date.now() + 20; Date.now() < until;);
      log(v.currentTime === from);
      await w(1000);
      at();
      v.playbackRate = 2;
      await w(1000);
      log(!v.paused);
      at();
      v.playbackRate = 0;
      await w(500);
      at();
      v.playbackRate = 1;
      await w(500);
      at();
      v.pause();
      await w(500);
      at();
    JS
  end

  # (…`timeupdate` every 250 ms of it, no more often than HTML's 15 ms nor less than its 250)
  it 'fires timeupdate as it plays, and ends at the end of the resource' do
    expect(log_of(<<~'JS')).to eq(['play', 'playing', '4', 'seeking', 'seeked', 'pause', 'ended', 'true true true', '2 0,1.1 5.5,6.035'])
      let told = 0;
      v.addEventListener('timeupdate', () => told++);
      await v.play();
      await w(1100);
      log(told);
      v.currentTime = v.duration - 0.535;
      await w(600);
      log(v.ended, v.paused, v.currentTime === v.duration);
      const p = v.played, ranges = [];
      for (let i = 0; i < p.length; i++) ranges.push([p.start(i), p.end(i)].map((t) => Math.round(t * 1000) / 1000).join());
      log(p.length, ranges.join(' '));
    JS
  end

  it 'goes back to the start and on, looping' do
    expect(log_of(<<~'JS')).to eq(['seeking', 'seeked', 'play', 'playing', 'seeking', 'seeked', 'false 400'])
      v.loop = true;
      v.currentTime = v.duration - 0.2;
      await w(50);
      await v.play();
      await w(600);
      log(v.paused, Math.round(v.currentTime * 1000));
    JS
  end

  # (…from a task: neither pauses it by the next microtask) An element that was in no document plays on, and one put
  # back in one at once.
  it 'pauses an element removed from its document' do
    expect(log_of(<<~'JS')).to eq(%w[play playing false false pause true play playing true false false pause true])
      const d = v.parentNode;
      await v.play();
      v.remove();
      log(v.paused);
      await null;
      log(v.paused);
      await w(50);
      log(v.paused);
      await v.play();
      const from = v.currentTime;
      await w(300);
      log(v.currentTime > from);
      d.append(v);
      await w(50);
      log(v.paused);
      d.append(v);
      await w(50);
      log(v.paused);
      d.remove();
      await w(50);
      log(v.paused);
    JS
  end

  it 'plays nothing backwards' do
    expect(log_of(<<~'JS')).to eq(['NotSupportedError 1'])
      try { v.playbackRate = -1; } catch (e) { log(e.name, v.playbackRate); }
    JS
  end

  # (…a default rate below 0 is none a load takes: Chrome ignores it, Firefox throws an error of its own. A rate as high as
  # Firefox alone allows plays it all, and lets the page's timers run: Chrome refuses one above 16)
  it 'lets the clock go on whatever its rates' do
    expect(log_of(<<~'JS')).to eq(['1 1', 'play', 'playing', 'pause', 'ended', 'true true', 'play', 'false'])
      try { v.defaultPlaybackRate = -1; } catch {}
      v.load();
      log(v.defaultPlaybackRate, v.playbackRate);
      await new Promise((r) => { v.oncanplaythrough = r; });
      v.play();
      v.playbackRate = 1e10;
      await w(500);
      log(v.ended, v.currentTime === v.duration);
      for (const e of ['seeking', 'seeked', 'playing']) v.addEventListener(e, (x) => x.stopImmediatePropagation(), true);
      v.loop = true;
      v.play();
      await w(100);
      log(v.ended);
    JS
  end

  # (…nor paused: Firefox and the text; Chrome pauses it)
  it 'stops in the document of a removed or navigated frame, or one that is shown nowhere' do
    expect(log_of(<<~'JS')).to eq(['remove true true', 'navigate true true', 'play', 'playing', 'nowhere true false', 'back false'])
      for (const [name, leave] of [['remove', (f) => f.remove()], ['navigate', (f) => { f.srcdoc = 'gone'; }]]) {
        const f = document.createElement('iframe');
        f.srcdoc = '<video muted src="/v.webm"></video>';
        await new Promise((r) => { f.onload = r; document.body.append(f); });
        const own = f.contentDocument.querySelector('video');
        await own.play();
        await w(100);
        leave(f);
        await w(100);
        const at = own.currentTime;
        await w(400);
        log(name, at > 0, own.currentTime === at);
      }
      // (…and goes on once it is back)
      const stands = async () => { await w(100); const at = v.currentTime; await w(400); return v.currentTime === at; };
      await v.play();
      document.implementation.createHTMLDocument().body.append(v);
      log('nowhere', await stands(), v.paused);
      document.body.append(v);
      log('back', await stands());
    JS
  end

  # `:playing` and `:paused` (HTML §4.16.3: "must match all media elements whose paused attribute is false" / "true") follow
  # the play and the pause, in a style sheet as in `matches()`, and style what depends on them.
  it 'matches :playing and :paused as it plays and pauses' do
    expect(log_of(<<~'JS').grep(/state/)).to eq(['state paused 1 2', 'state playing 2 1', 'state playing 2 1', 'state paused 1 2', 'state paused 1 2', 'state false false'])
      document.head.insertAdjacentHTML('beforeend', '<style>:paused + p{z-index:1}:playing + p{z-index:2}video:paused{order:2}video:playing{order:1}</style>');
      v.insertAdjacentHTML('afterend', '<p>');
      const state = () => log('state', ['playing', 'paused'].filter((s) => v.matches(':' + s)), getComputedStyle(v.nextSibling).zIndex, getComputedStyle(v).order);
      state();
      const played = v.play();
      state();
      await played;
      state();
      v.pause();
      state();
      v.play().catch(() => {});
      v.load();
      state();
      log('state', v.nextSibling.matches(':playing'), v.nextSibling.matches(':paused'));
    JS
  end

  it "matches :playing in a frame's document as a script of the page plays what is in it" do
    expect(log_of(<<~'JS').grep(/state/)).to eq(['state 1', 'state 2', 'state 1'])
      const inner = document.body.appendChild(document.createElement('iframe')).contentDocument;
      inner.body.innerHTML = '<style>:paused + p{z-index:1}:playing + p{z-index:2}</style><video muted></video><p>';
      const video = inner.querySelector('video'), state = () => log('state', inner.defaultView.getComputedStyle(video.nextSibling).zIndex);
      state();
      video.play().catch(() => {});
      state();
      video.pause();
      state();
    JS
  end

  # `:seeking`, `:buffering`, `:muted`, `:stalled` and `:volume-locked` (HTML §4.16.3) as the element's state has them, in a
  # style sheet too, `:muted` by the state and not the attribute; and none of an element that is no media element.
  it 'matches :seeking, :buffering and :muted as it seeks, waits for its data and is muted' do
    log = log_of(<<~'JS')
      document.head.insertAdjacentHTML('beforeend', '<style>:muted + p{z-index:1}</style>');
      v.insertAdjacentHTML('afterend', '<p>');
      const names = ['seeking', 'buffering', 'stalled', 'muted', 'volume-locked'];
      const state = () => log('state', names.filter((s) => v.matches(':' + s)), getComputedStyle(v.nextSibling).zIndex);
      state();
      v.currentTime = 1;
      state();
      await new Promise((r) => v.addEventListener('seeked', r, { once: true }));
      state();
      v.muted = false;
      state();
      v.removeAttribute('muted');
      v.setAttribute('muted', '');
      state();
      v.muted = true;
      state();
      v.load();
      state();
      v.play().catch(() => {});
      await new Promise((r) => v.addEventListener('loadstart', r, { once: true }));
      state();
      log('none', document.querySelectorAll(names.map((s) => 'p:' + s)).length);
    JS
    expect(log.grep(/state|none/)).to eq([
      'state muted 1',
      'state seeking,muted 1',
      'state muted 1',
      'state  auto',
      'state  auto',
      'state muted 1',
      'state muted 1',
      'state buffering,muted 1',
      'none 0'
    ])
  end
end
