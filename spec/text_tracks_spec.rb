# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML's timed text tracks (text_tracks.rs) and their WebVTT files (webvtt.rs). Each expectation is what Chrome 159 and
# Firefox 162 both do (2026-12-27), but where it names one: there the two part and the text decides.
RSpec.describe 'Text tracks' do
  include PollUntil

  CUES_VTT = <<~VTT
    WEBVTT

    a
    00:00.000 --> 00:00.500 align:start
    <b>one</b>

    b
    00:00.500 --> 00:01.000
    two
  VTT

  # `body` in a page beside `script`, run once the page has loaded, `log` its log and `w(ms)` a wait: the log, once the
  # script is done. `/c.vtt` is a file of the cues `a` and `b`, `/shared.vtt` one any origin may read,
  # `/plain.vtt` one of a 404, and `/missing.vtt` an error page.
  def log_of(script, body: '')
    video = File.binread(File.expand_path('wpt/media/test.webm', __dir__))
    app   = lambda {|env|
      case env['PATH_INFO']
      when '/v.webm'      then [200, {'content-type' => 'video/webm'}, [video]]
      when '/c.vtt'       then [200, {'content-type' => 'text/vtt'}, [CUES_VTT]]
      when '/shared.vtt'  then [200, {'content-type' => 'text/vtt', 'access-control-allow-origin' => '*'}, [CUES_VTT]]
      when '/plain.vtt'   then [404, {'content-type' => 'text/plain'}, [CUES_VTT]]
      when '/missing.vtt' then [404, {'content-type' => 'text/html'}, ['<p>None']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset=utf-8><script>const L = [], log = (...a) => { L.push(a.map(String).join(' ')); };</script>
          <body>#{body}
          <script>
            const w = (ms) => new Promise((r) => setTimeout(r, ms));
            const make = (name, attributes = {}) => Object.assign(document.createElement(name), attributes);
            addEventListener('load', async () => {
              try { #{script} } catch (e) { log('threw', e); }
              window.finished = true;
            });
          </script>
        HTML
      end
    }
    s = simulated_session(app).tap {|session| session.visit '/' }
    poll_until { s.evaluate_script('window.finished === true') }
    s.evaluate_script('L')
  end

  it 'has the interfaces of HTML and WebVTT' do
    log = log_of(<<~'JS')
      const c = new VTTCue(0, 1, 'x'), v = make('video'), t = v.addTextTrack('subtitles', 'L', 'en');
      const thrown = (f) => { try { return f(); } catch (e) { return e.name; } };
      log(Object.getPrototypeOf(VTTCue).name, t.constructor.name, v.textTracks.constructor.name, t.cues.constructor.name, new TrackEvent('x', { track: t }).constructor.name);
      log(...[TextTrack, TextTrackList, TextTrackCueList, TextTrackCue].map((I) => thrown(() => new I())));
      log(t.kind, t.label, t.language, t.mode, t.cues.length);
      log(['captions', 'chapters', 'descriptions', 'metadata', 'subtitles'].map((k) => v.addTextTrack(k).kind).join());
      log(c.startTime, c.endTime, c.text, c.vertical, c.snapToLines, c.line, c.size, c.align, c.pauseOnExit);
      log(thrown(() => { c.position = 101; }));
      log(thrown(() => { c.size = -1; }));
      log(thrown(() => v.addTextTrack('foo')));
      log(thrown(() => t.removeCue(c)));
      const n = new VTTCue(-5, -1, '');
      log(n.startTime, n.endTime);
      log(v.textTracks[0] === t && v.textTracks.length === 6);
    JS
    expect(log).to eq([
      'TextTrackCue TextTrack TextTrackList TextTrackCueList TrackEvent', 'TypeError TypeError TypeError TypeError',
      'subtitles L en hidden 0', 'captions,chapters,descriptions,metadata,subtitles', '0 1 x  true auto 100 center false',
      'IndexSizeError', 'IndexSizeError', 'TypeError', 'NotFoundError', '-5 -1', 'true'
    ])
  end

  # (…Firefox's: Chrome has no VTTRegion, no `region`, `lineAlign` or `positionAlign`)
  it 'has the regions of WebVTT' do
    expect(log_of(<<~'JS')).to eq([' 100 3 0 100 0 100 ', 'auto start', 'true', 'r 40 up', 'null'])
      const r = new VTTRegion(), c = new VTTCue(0, 1, '');
      log(r.id, r.width, r.lines, r.regionAnchorX, r.regionAnchorY, r.viewportAnchorX, r.viewportAnchorY, r.scroll);
      log(c.positionAlign, c.lineAlign);
      c.region = r;
      log(c.region === r);
      const file = 'WEBVTT\n\nREGION\nid:r\nwidth:40%\nscroll:up\n\n00:00.000 --> 00:01.000 region:r\nx\n\n00:00.000 --> 00:01.000\ny\n';
      const t = make('track', { default: true, src: 'data:text/vtt,' + encodeURIComponent(file) });
      make('video').append(t);
      await new Promise((r) => { t.onload = r; });
      const [x, y] = t.track.cues;
      log(x.region.id, x.region.width, x.region.scroll);
      log(y.region);
    JS
  end

  it 'makes nodes of the text of a cue' do
    log = log_of(<<~'JS')
      const html = (text) => [...new VTTCue(0, 1, text).getCueAsHTML().childNodes]
        .map((n) => n.nodeType === 7 ? `<?${n.target} ${n.data}>` : n.outerHTML ?? new Option(n.data).innerHTML).join('');
      for (const text of ['<b.x.y>a</b> &amp; <i>b<u>c</u>', '<v Ann>x</v><lang.c en>y', '<ruby>a<rt>b</ruby>c', '<00:01.500>x', '<x>y</x></b>z&copy;&foo;']) log(html(text));
      const empty = new VTTCue(0, 1, '').getCueAsHTML();
      log(empty.childNodes.length, JSON.stringify(empty.firstChild.data));
    JS
    expect(log).to eq([
      '<b class="x y">a</b> &amp; <i>b<u>c</u></i>', '<span title="Ann">x</span><span lang="en" class="c">y</span>',
      '<ruby>a<rt>b</rt></ruby>c', '<?timestamp 00:00:01.500>x', 'yz©&amp;foo;', '1 ""'
    ])
  end

  # (…at once: Chrome and the text; Firefox from a task)
  it 'loads the default track of a parsed element, shown as its end tag comes' do
    body = <<~HTML
      <video id=v src=v.webm><track id=t kind=captions label=L srclang=en src=c.vtt default><script>log('open', t.track.mode, v.textTracks.length);</script></video>
      <script>
        const state = () => [t.readyState, t.track.mode, t.track.cues && t.track.cues.length].join();
        log('closed', state());
        for (const e of ['addtrack', 'change']) v.textTracks.addEventListener(e, (x) => log(e, x.constructor.name, x.track === t.track));
        t.addEventListener('load', () => log('load', state()));
        for (const e of ['loadeddata', 'canplay']) v.addEventListener(e, () => log(e, v.readyState >= 3 ? state() : ''));
      </script>
    HTML
    log = log_of("await w(300); log(t.track.id === 't', t.track.kind, t.track.label, t.track.language, [...t.track.cues].map((c) => [c.id, c.startTime, c.endTime, c.text, c.align]).join('; '));", body: body)
    expect(log.first(4)).to eq(['open disabled 1', 'closed 0,showing,0', 'addtrack TrackEvent true', 'change Event false'])
    # (…its data there without its text tracks, `canplay` waiting for them)
    expect(log).to include('load 2,showing,2')
    expect(log.index('load 2,showing,2')).to be < log.index('canplay 2,showing,2')
    expect(log.last).to eq('true captions L en a,0,0.5,<b>one</b>,start; b,0.5,1,two,center')
  end

  # (…chapters shown, where HTML has them hidden with the metadata; the captions left alone beside the subtitles: Chrome
  # and the text)
  it 'selects a default track of each group, once the script that inserts it is done' do
    expect(log_of(<<~'JS')).to eq(['disabled', 'showing disabled showing showing hidden hidden disabled', 'disabled'])
      const v = make('video'), all = ['subtitles', 'captions', 'descriptions', 'chapters', 'metadata', 'metadata'].map((kind) => make('track', { kind, default: true }));
      all.push(make('track'));
      v.append(...all);
      log(all[0].track.mode);
      await w(10);
      log(...all.map((t) => t.track.mode));
      // (…and once: Firefox)
      const late = make('video'), t = make('track', { default: true });
      late.append(make('track', { kind: 'metadata', default: true }));
      await w(10);
      late.append(t);
      await w(10);
      log(t.track.mode);
    JS
  end

  # (…a script beside the element adding its track there: the selection its end tag made is not its last)
  it 'selects a default track added to a parsed element' do
    expect(log_of('await w(10); log(t.track.mode);', body: <<~HTML)).to eq(%w[disabled showing])
      <video id=v></video>
      <script>var t = document.createElement('track'); t.default = true; v.append(t); log(t.track.mode);</script>
    HTML
  end

  it 'loads a track as it is enabled, whatever the status and the type of its file' do
    expect(log_of(<<~'JS')).to eq(['0 true', '0 0', 'load 2 2', 'load 2 2', 'error 3 0', 'error 3 0', 'error 3 0', 'load 2 0'])
      const t = make('track', { src: 'c.vtt' });
      make('video').append(t);
      await w(50);
      log(t.readyState, t.track.cues === null);
      t.track.mode = 'hidden';
      log(t.readyState, t.track.cues.length);
      const outcome = () => new Promise((r) => { t.onload = t.onerror = (e) => { log(e.type, t.readyState, t.track.cues.length); r(); }; });
      await outcome();
      for (const src of ['plain.vtt', 'missing.vtt', '', 'data:text/vtt,foo', 'data:,WEBVTT']) {
        t.src = src;
        await outcome();
      }
    JS
  end

  # (…the other origin served in-process)
  it 'loads a track of another origin by the crossorigin of its media element alone', :every_host_local do
    log = log_of(<<~'JS')
      const file = 'http://elsewhere.example.com/shared.vtt';
      for (const [crossOrigin, src] of [[null, file], ['anonymous', file], ['use-credentials', file], ['anonymous', 'http://elsewhere.example.com/c.vtt']]) {
        const v = make('video', { crossOrigin }), t = make('track', { default: true, src });
        const outcome = new Promise((r) => { t.onload = t.onerror = (e) => r(e.type); });
        v.append(t);
        log(crossOrigin, await outcome);
      }
    JS
    expect(log).to eq(['null error', 'anonymous load', 'use-credentials error', 'anonymous error'])
  end

  # (…the cues gone at once: Firefox and the text; Chrome's go as the next file's come. Those of the load an error ended
  # don't come: Chrome and the text)
  it 'loads the file of a new src, an earlier load ending with an error' do
    expect(log_of(<<~'JS')).to eq(['load 2', '0 0', 'load 2', '2 2', '0', 'error', 'after error', '3 0'])
      const v = make('video'), t = make('track', { default: true, src: 'c.vtt' });
      const next = () => new Promise((r) => { t.onload = t.onerror = (e) => r(e.type); });
      v.append(t);
      log(await next(), t.track.cues.length);
      t.src = 'plain.vtt';
      log(t.readyState, t.track.cues.length);
      log(await next(), t.track.cues.length);
      t.src = t.src;
      await w(50);
      log(t.readyState, t.track.cues.length);
      // (…removed as it loads: an error, as both have it, and as it lies idle none)
      t.src = 'c.vtt';
      await w(0);
      t.removeAttribute('src');
      log(t.track.cues.length);
      log(await next());
      t.onerror = () => log('again');
      await w(50);
      log('after error');
      log(t.readyState, t.track.cues.length);
    JS
  end

  it 'keeps the cues in their order, the earlier first and of two the longer' do
    expect(log_of(<<~'JS')).to eq(['d,b,c,a', 'd,c,a,b', 'c', 'null null', '3 false', 'null'])
      const v = make('video'), t = v.addTextTrack('metadata'), ids = () => [...t.cues].map((c) => c.id).join();
      const add = (id, from, to) => { const c = Object.assign(new VTTCue(from, to, id), { id }); t.addCue(c); return c; };
      const a = add('a', 2, 3), b = add('b', 1, 5), c = add('c', 1, 4), d = add('d', 0, 1);
      log(ids());
      // (…one moved goes after its equals)
      b.startTime = 2;
      b.endTime = 3;
      log(ids());
      log(t.cues.getCueById('c').id);
      log(t.cues.getCueById(''), t.cues.getCueById('z'));
      t.removeCue(b);
      log(t.cues.length, b.track === t);
      t.mode = 'disabled';
      log(t.cues);
    JS
  end

  PLAYED = <<~'HTML'
    <video id=v muted src=v.webm></video>
    <script>
      const k = v.addTextTrack('metadata');
      const active = () => [...k.activeCues].map((c) => c.id).join();
      const add = (id, from, to, pauseOnExit = false) => {
        const c = Object.assign(new VTTCue(from, to, id), { id, pauseOnExit });
        for (const e of ['enter', 'exit']) c.addEventListener(e, () => log(e, id, v.currentTime.toFixed(1)));
        k.addCue(c);
        return c;
      };
      k.addEventListener('cuechange', () => log('cuechange', active()));
    </script>
  HTML

  # (…its `pause` before the events of the cue that asks for it: Chrome and the text)
  it 'enters and exits its cues as the element plays' do
    log = log_of(<<~'JS', body: PLAYED)
      add('a', 0, 0.5);
      add('b', 0.5, 1, true);
      add('point', 0.7, 0.7);
      add('back', 0.8, 0.1);
      add('later', 3, 4);
      v.onplay = () => log('play');
      v.onpause = () => log('pause', v.currentTime.toFixed(1));
      if (v.readyState < 4) await new Promise((r) => { v.oncanplaythrough = r; });
      v.play();
      await w(1500);
    JS
    expect(log).to eq([
      'enter a 0.0', 'cuechange a', 'play', 'exit a 0.5', 'enter b 0.5', 'cuechange b', 'enter point 0.7', 'exit point 0.7',
      'cuechange b', 'enter back 0.8', 'exit back 0.8', 'cuechange b', 'pause 1.0', 'exit b 1.0', 'cuechange '
    ])
  end

  # (…the events of the cues before the seek's `timeupdate`: Chrome and the text)
  it 'enters and exits its cues as the element is sought' do
    log = log_of(<<~'JS', body: PLAYED)
      add('a', 0, 1);
      add('point', 1.5, 1.5);
      add('b', 2, 3);
      const c = add('c', 2, 2.8);
      if (v.readyState < 4) await new Promise((r) => { v.oncanplaythrough = r; });
      v.ontimeupdate = () => log('timeupdate', active());
      v.onseeked = () => log('seeked');
      v.currentTime = 0.5;
      await w(300);
      log('');
      v.currentTime = 2.5;
      await w(300);
      // (…one added there active at once, and one removed no more)
      add('n', 2.4, 2.6);
      log('n', active());
      await w(50);
      k.removeCue(c);
      log('without', active());
    JS
    expect(log).to eq([
      'enter a 0.5', 'cuechange a', 'timeupdate a', 'seeked', '', 'exit a 2.5', 'enter b 2.5', 'enter c 2.5', 'cuechange b,c',
      'timeupdate b,c', 'seeked', 'n b,c,n', 'enter n 2.5', 'cuechange b,c,n', 'without b,n'
    ])
  end

  # (…one `change` for two of a mode: Firefox and the text)
  it 'tells of the tracks added and removed, and of a mode changed once for all' do
    expect(log_of(<<~'JS')).to eq(['1 false', 'addtrack true', 'change', 'removetrack true', '0', 'added true'])
      const v = make('video'), t = make('track'), tracks = v.textTracks;
      for (const e of ['addtrack', 'removetrack']) tracks['on' + e] = (x) => log(e, x.track === t.track);
      tracks.onchange = () => log('change');
      v.append(t);
      log(tracks.length, tracks.getTrackById('x') !== null);
      await w(10);
      t.track.mode = 'hidden';
      t.track.mode = 'showing';
      await w(10);
      t.remove();
      await w(10);
      log(tracks.length);
      tracks.onaddtrack = (x) => log('added', x.track === own);
      const own = v.addTextTrack('captions');
      await w(10);
    JS
  end

  # (…active no more at once: Chrome and the text; Firefox has it active still. Back in, it enters: Chrome)
  it 'exits no cue whose own times take it from the position' do
    expect(log_of(<<~'JS', body: PLAYED)).to eq(['enter a 1.0', 'cuechange a', '0', 'later 0', 'enter a 1.0', 'cuechange a', '0', 'later 0'])
      const c = add('a', 0, 100);
      if (v.readyState < 4) await new Promise((r) => { v.oncanplaythrough = r; });
      v.currentTime = 1;
      for (const [out, back] of [[() => { c.endTime = 0.5; }, () => { c.endTime = 100; }], [() => { c.startTime = 50; }, () => {}]]) {
        await w(100);
        out();
        log(k.activeCues.length);
        await w(100);
        log('later', k.activeCues.length);
        back();
      }
    JS
  end
end
