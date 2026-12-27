# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A document's `load` is a task HTML "the end" queues once its parse is done and nothing delays its load event — one of
# its event loop's, in order with the tasks its parse queued, which the driver runs as the visit's load ends: no read of
# the test's is what fires it.
RSpec.describe 'the load "the end" queues' do
  def session_for(pages)
    simulated_session(lambda {|env|
      body = pages.fetch(env['PATH_INFO']) { next [404, {'content-type' => 'text/plain'}, ['']] }
      body = body.call if body.is_a?(Proc)
      next body if body.is_a?(Array)

      type = env['PATH_INFO'].end_with?('.js') ? 'text/javascript' : 'text/html'
      [200, {'content-type' => type}, [body]]
    })
  end

  # The load nothing delays takes its turn ahead of the tasks the parse queued (timers.rs `AHEAD`, once), a load
  # handler's after it: Chrome 156 on a page whose parse ends at once (`dcl, load, msg, t0`; Firefox 159 runs the timer
  # before the load, and Chrome too where the parse waits on a slow script — HTML leaves the order to the event loop).
  # Measured 2026-11-01.
  it 'runs ahead of the tasks the parse queued where nothing delays it, and before those its handlers queue' do
    s = session_for('/' => <<~HTML)
      <!DOCTYPE html><meta charset="utf-8"><script>
        window.log = [];
        setTimeout(() => log.push('parse timeout'), 0);
        addEventListener('load', () => { log.push('load ' + document.readyState); setTimeout(() => log.push('load timeout'), 0); });
      </script>
    HTML
    s.visit '/'
    expect(s.evaluate_script('log')).to eq(['load complete', 'parse timeout', 'load timeout'])
  end

  # The images a page's style uses fetched before its load: HTML leaves open which CSS fetches delay the load event
  # (csswg-drafts#1088), and Chrome 156 and Firefox 159 both hold the load for a CSS background image (measured
  # 2026-11-01) — fetched at the end of the parse here, where a rendering update would fetch them.
  it 'fetches the images its style uses before its load' do
    s = session_for(
      '/'       => <<~HTML,
        <!DOCTYPE html><meta charset="utf-8"><style>#d { width: 10px; height: 10px; background-image: url(/bg.png) }</style>
        <div id="d"></div>
        <script>
          window.log = [];
          addEventListener('load', () => log.push(performance.getEntriesByType('resource').some((e) => e.name.endsWith('/bg.png'))));
        </script>
      HTML
      '/bg.png' => [200, {'content-type' => 'image/png'}, ['']]
    )
    s.visit '/'
    expect(s.evaluate_script('log')).to eq([true])
  end

  # HTML "the end" step 7: the load waits for the set of scripts that will execute as soon as possible — an external
  # script a script inserted, and one that one inserted in turn, run before it.
  it 'waits for the external scripts inserted as the page loads' do
    s = session_for(
      '/'     => <<~HTML,
        <!DOCTYPE html><meta charset="utf-8"><script>
          window.log = [];
          addEventListener('load', () => log.push('load'));
          const s = document.createElement('script');
          s.src = '/a.js';
          document.head.append(s);
        </script>
      HTML
      '/a.js' => "log.push('a'); const t = document.createElement('script'); t.src = '/b.js'; document.head.append(t);",
      '/b.js' => "log.push('b');"
    )
    s.visit '/'
    expect(s.evaluate_script('log')).to eq(%w[a b load])
  end

  # A frame whose load handler navigates it again has loaded all the same: its container's `load` fires for it (HTML
  # "completely finish loading" queues it as the frame's load task ends) — where one that navigated as it PARSED was
  # aborted ("navigate" → "abort a document and its descendants"), firing no load of its own nor its container's, and the
  # container's load is the next document's. The page's waits for both next documents: "navigate" sets the navigable's
  # "is delaying load events" until "finalize a cross-document navigation", and an iframe delays its document's load
  # while it is (Chrome 159; Firefox 162 too, the reload's document before the other's as often as not).
  it "fires a frame's container load for a document whose load handler navigates it, not for one that navigated as it parsed" do
    s = session_for(
      '/'       => <<~HTML,
        <!DOCTYPE html><meta charset="utf-8"><body><script>window.log = [];</script>
        <iframe id="a" src="/reload"></iframe><iframe id="b" src="/parse"></iframe>
        <script>
          a.addEventListener('load', () => log.push('a'));
          b.addEventListener('load', () => log.push('b:' + b.contentWindow.location.pathname));
          addEventListener('load', () => log.push('page'));
        </script>
      HTML
      '/reload' => "<script>onload = () => { if (!parent.reloaded) { parent.reloaded = true; location.reload(); } };</script>",
      '/parse'  => "<script>location.href = '/done';</script>",
      '/done'   => 'done'
    )
    s.visit '/'
    s.document.synchronize(3) { raise Capybara::ExpectationNotMet if s.evaluate_script('log.length') < 4 }
    log = s.evaluate_script('log')
    expect(log).to contain_exactly('a', 'a', 'b:/done', 'page')
    expect([log.first, log.last]).to eq(%w[a page])
  end

  # …and one that navigated as it parsed to a response that makes no document — a 204, a download — leaves the page
  # waiting on nothing once that navigation is finalized ("If historyEntry's document is null, then return", its
  # navigable delaying load events no more): its page's load fires, and no load of the aborted document's nor of its
  # container (Chrome).
  %w[/204 /dl.csv].each do |target|
    it "fires the page's load where a frame aborted as it parsed navigates to #{target}" do
      s = session_for(
        '/'       => <<~HTML,
          <!DOCTYPE html><meta charset="utf-8"><script>window.log = []; addEventListener('load', () => log.push('page'));</script>
          <iframe id="f" src="/nav" onload="log.push('container')"></iframe>
        HTML
        '/nav'    => "<script>location.href = '#{target}'; addEventListener('load', () => parent.log.push('frame'));</script>",
        '/204'    => [204, {}, []],
        '/dl.csv' => [200, {'content-type' => 'text/csv', 'content-disposition' => 'attachment; filename="a.csv"'}, ["a,b\n"]]
      )
      s.visit '/'
      s.has_css?('#never', wait: 0.5)
      expect(s.evaluate_script('log')).to eq(['page'])
    end
  end

  # …and a form submitted into a frame as the page parses, or from its DOMContentLoaded, whose response makes no document
  # — a 204 / 205, by GET or POST — likewise: the navigation finalized with none, the page's load fires (Chrome).
  {
    'as it parses'           => ['', '<script>fm.submit()</script>'],
    'from DOMContentLoaded'  => ["document.addEventListener('DOMContentLoaded', () => fm.submit());", ''],
    'by POST as it parses'   => ['', '<script>fm.method = "post"; fm.submit()</script>']
  }.each do |shape, (head, tail)|
    it "fires the page's load where a form submitted into a frame #{shape} is answered 204" do
      s = session_for(
        '/'    => <<~HTML,
          <!DOCTYPE html><meta charset="utf-8"><script>window.log = []; addEventListener('load', () => log.push('page')); #{head}</script>
          <iframe name="t" src="/c"></iframe><form id="fm" target="t" action="/204"><input name="a" value="1"></form>#{tail}
        HTML
        '/c'   => 'c',
        '/204' => [204, {}, []]
      )
      s.visit '/'
      s.has_css?('#never', wait: 0.5)
      expect(s.evaluate_script('log')).to eq(['page'])
    end
  end

  # HTML "the end" step 6: DOMContentLoaded is a task of its own, queued as the parse ends — after the microtasks the
  # `interactive` readystatechange queued, ahead of the timers the parse queued (HTML lets the event loop choose among task
  # sources; Chrome 156 and Firefox 159 both fire it before those, measured 2026-11-01) — and the load nothing delays
  # right after it, ahead of those timers and of its handlers' (Chrome 156's order, probe dcltask.html), its animation
  # frames after the load.
  it 'fires DOMContentLoaded as a task of its own, ahead of the tasks the parse queued' do
    s = session_for('/' => <<~HTML)
      <!DOCTYPE html><meta charset="utf-8"><script>
        window.log = [];
        document.addEventListener('readystatechange', () => {
          log.push('rsc ' + document.readyState);
          Promise.resolve().then(() => log.push('rsc microtask'));
        });
        setTimeout(() => log.push('parse timeout'), 0);
        requestAnimationFrame(() => log.push('frame'));
        document.addEventListener('DOMContentLoaded', () => {
          log.push('dcl ' + document.readyState);
          setTimeout(() => log.push('dcl timeout'), 0);
        });
        addEventListener('load', () => log.push('load'));
      </script>
    HTML
    s.visit '/'
    s.document.synchronize(3) { raise Capybara::ExpectationNotMet unless s.evaluate_script('log.includes("frame")') }
    expect(s.evaluate_script('log')).to eq(
      [
        'rsc interactive',
        'rsc microtask',
        'dcl interactive',
        'rsc complete',
        'rsc microtask',
        'load',
        'parse timeout',
        'dcl timeout',
        'frame'
      ]
    )
  end

  # A message the page posts itself as it parses is delivered after the load that nothing delays — which takes its turn
  # ahead of it (timers.rs `AHEAD`; the message keeps its own, in turn) — and before one its images delay. Chrome 156
  # and Firefox 159 alike, measured 2026-11-01 (probes pm.html / dcltask.html); HTML leaves the choice among task sources
  # to the UA.
  {'nothing delays it' => ['', %w[load message]], 'an image delays it' => ['<img src="/i.png">', %w[message load]]}.each do |shape, (img, order)|
    it "delivers a message the page posted itself as it parsed relative to its load where #{shape}" do
      png = File.binread(File.join(__dir__, 'wpt/images/anim-gr.png'))
      s = session_for(
        '/'      => <<~HTML,
          <!DOCTYPE html><meta charset="utf-8"><script>
            window.log = [];
            addEventListener('message', () => log.push('message'));
            postMessage('', '*');
            addEventListener('load', () => log.push('load'));
          </script>#{img}
        HTML
        '/i.png' => lambda {
          sleep 0.3
          [200, {'content-type' => 'image/png'}, [png]]
        }
      )
      s.visit '/'
      s.document.synchronize(3) { raise Capybara::ExpectationNotMet if s.evaluate_script('log.length') < 2 }
      expect(s.evaluate_script('log')).to eq(order)
    end
  end

  # A written document's "the end" (`document.close()`) makes it interactive and fires its DOMContentLoaded before `close()`
  # returns — Chrome 159 and Firefox 162 both, where HTML "the end" step 6 queues a task for it — and its load as a task, as
  # HTML and Firefox have it (Chrome fires that in `close()` too).
  it "fires a written document's DOMContentLoaded before close() returns, its load after" do
    s = session_for('/' => '<!DOCTYPE html><meta charset="utf-8"><body>p')
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = [];
      window.w = open('', '_blank');
      w.document.open();
      w.document.write('<script>document.addEventListener("readystatechange", () => opener.log.push("rsc " + document.readyState)); document.addEventListener("DOMContentLoaded", () => opener.log.push("dcl")); addEventListener("load", () => opener.log.push("load"));<\\/script>');
      w.document.close();
      log.push('closed ' + w.document.readyState);
    JS
    s.document.synchronize(3) { raise Capybara::ExpectationNotMet unless s.evaluate_script('log.includes("load")') }
    expect(s.evaluate_script('log')).to eq(['rsc interactive', 'dcl', 'closed interactive', 'rsc complete', 'load'])
  end

  # A reload planned as the page parses unloads it by a task queued after those queued by then (HTML "apply the history
  # step" step 12): both zero timers the parse queued run first — the DOMContentLoaded task "the end" queued after them,
  # which takes its turn ahead of them, among them and no stand-in for one (timers.rs `queued_by`).
  it 'runs every task a parse queued before a reload it planned unloads the page' do
    s = session_for('/' => <<~HTML)
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        if (sessionStorage.n) {
          document.write('<p id="out">' + [sessionStorage.t, sessionStorage.dcl].join() + '</p>');
        } else {
          sessionStorage.n = 1;
          setTimeout(() => { sessionStorage.t = (sessionStorage.t || '') + 'a'; }, 0);
          setTimeout(() => { sessionStorage.t = (sessionStorage.t || '') + 'b'; }, 0);
          document.addEventListener('DOMContentLoaded', () => { sessionStorage.dcl = 'dcl'; });
          location.reload();
        }
      </script>
    HTML
    s.visit '/'
    expect(s).to have_css('#out', text: 'ab,dcl')
  end

  # A Window's message takes its turn among a MessagePort's — both the posted message task source — however long a port
  # ping-pong runs: a page's message posted as one begins arrives at its first round (Chrome 156, Firefox 159: `msg at
  # pp 1`), and a reload planned then runs the tasks queued before it, capped, the pong it queues taking its turn after
  # them (it never ends).
  it "delivers a window's message among a port ping-pong's, and reloads under one" do
    s = session_for('/' => <<~HTML)
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        if (sessionStorage.n) {
          document.write('<p id="out">' + sessionStorage.msg + '</p>');
        } else addEventListener('load', () => {
          sessionStorage.n = 1;
          const ch = new MessageChannel();
          let n = 0;
          ch.port1.onmessage = () => { n++; ch.port2.postMessage(0); };
          ch.port2.postMessage(0);
          addEventListener('message', () => { sessionStorage.msg = 'msg at pp ' + n; });
          postMessage('x', '*');
          location.reload();
        });
      </script>
    HTML
    s.visit '/'
    expect(s).to have_css('#out', text: 'msg at pp 1')
  end

  # …once, before its load, for a frame's document too — whose build fires its load as it ends, before any task of its
  # own runs — and none for one a navigation aborted as it parsed.
  it "fires a frame's DOMContentLoaded before its load, and none for a document aborted as it parsed" do
    s = session_for(
      '/'       => <<~HTML,
        <!DOCTYPE html><meta charset="utf-8"><script>window.log = [];</script>
        <iframe src="/frame"></iframe><iframe src="/aborts"></iframe>
      HTML
      '/frame'  => <<~HTML,
        <script>
          document.addEventListener('DOMContentLoaded', () => parent.log.push('frame dcl'));
          addEventListener('load', () => parent.log.push('frame load'));
        </script>
      HTML
      '/aborts' => <<~HTML,
        <script>
          document.addEventListener('DOMContentLoaded', () => parent.log.push('aborted dcl'));
          location.href = '/done';
        </script>
      HTML
      '/done'   => 'done'
    )
    s.visit '/'
    s.has_css?('#never', wait: 0.3)
    expect(s.evaluate_script('log')).to eq(['frame dcl', 'frame load'])
  end
end
