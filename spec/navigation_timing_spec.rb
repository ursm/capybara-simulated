# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# Navigation Timing: a document's own navigation, `performance.getEntriesByType('navigation')[0]`, and Level 1's
# `performance.timing` and `performance.navigation` — there from the first script on, each step of the load 0 until it is
# reached. What each example expects is what Chrome 159 and Firefox 162 both answer, unless it says otherwise.
#
# The driver's network takes no time, so the steps before the document are ticks of its clock's first millisecond: in order,
# past 0, and the same every run.
RSpec.describe 'navigation timing', :app_answers_every_host do
  NAVIGATION_FACTS = <<~JS
    window.facts = () => {
      const e = performance.getEntriesByType('navigation')[0];
      return {
        name: e.name, type: e.type, redirects: e.redirectCount, status: e.responseStatus, sizes: [e.transferSize, e.encodedBodySize, e.decodedBodySize],
        protocol: e.nextHopProtocol, fetched: e.fetchStart > 0 && e.responseEnd > 0, redirected: e.redirectStart > 0 && e.redirectEnd >= e.redirectStart,
        unloaded: e.unloadEventStart > 0 && e.unloadEventEnd >= e.unloadEventStart,
        legacy: [performance.navigation.type, performance.navigation.redirectCount, performance.timing.redirectStart > 0, performance.timing.unloadEventStart > 0]
      };
    };
  JS

  def page(body = '') = "<!DOCTYPE html><meta charset=\"utf-8\"><script>#{NAVIGATION_FACTS}</script>#{body}"

  def app
    lambda do |env|
      html = {'content-type' => 'text/html'}
      to   = Rack::Utils.parse_query(env['QUERY_STRING'])
      case env['PATH_INFO']
      when '/steps'
        [200, html, [page(<<~HTML)]]
          <script>
            const legacy = ['domLoading', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
            const reached = () => {
              const e = performance.getEntriesByType('navigation')[0];
              const names = legacy.filter((k) => k !== 'domLoading' && e[k] > 0);
              if (JSON.stringify(legacy.filter((k) => performance.timing[k] > 0)) !== JSON.stringify(['domLoading', ...names])) return 'Level 1 differs';
              return names.concat(e.duration > 0 ? ['duration'] : []);
            };
            window.steps = {parse: reached()};
            window.first = performance.getEntriesByType('navigation')[0];
            document.addEventListener('readystatechange', () => { steps[document.readyState] = reached(); });
            document.addEventListener('DOMContentLoaded', () => { steps.contentLoaded = reached(); });
            addEventListener('load', () => { steps.load = reached(); });
            addEventListener('pageshow', () => { steps.pageshow = reached(); });
          </script>
        HTML
      when '/observed'
        [200, html, [page(<<~HTML)]]
          <script>
            window.seen = [];
            const observe = (tag, options) => new PerformanceObserver((list) => {
              for (const e of list.getEntries()) seen.push([tag, e.entryType, document.readyState, e.loadEventEnd > 0]);
            }).observe(options);
            observe('later', {type: 'navigation'});
            observe('buffered', {type: 'navigation', buffered: true});
          </script>
        HTML
      when '/to' then [302, {'location' => to['url'], 'timing-allow-origin' => to['tao']}.compact, []]
      when '/unloads' then [200, html, [page('<script>addEventListener("unload", () => { const t = performance.now(); while (performance.now() - t < 100); });</script>' + (to['frame'] ? '<iframe src="/unloads"></iframe>' : ''))]]
      when '/replaced' then [200, html, [page('<iframe src="/makes-a-frame"></iframe>')]]
      when '/makes-a-frame'
        [200, html, [page(<<~HTML)]]
          <script>
            onunload = () => {
              parent.document.body.appendChild(parent.document.createElement('iframe')).contentWindow.performance.now();
            };
          </script>
        HTML
      when '/stopped' then [200, html, [page('<script>window.stop();</script><p>after</p>')]]
      when '/missing' then [404, html, [page]]
      when '/gzip' then [200, html.merge('content-encoding' => 'gzip', 'server-timing' => 'db;dur=5'), [Zlib.gzip(page('x' * 5000))]]
      else [200, html, [page(to['frame'] ? "<iframe src=\"#{to['frame']}\"></iframe>" : '')]]
      end
    end
  end

  let(:session) { simulated_session(app) }
  def facts = session.evaluate_script('facts()')
  def redirected_to(url, tao: nil) = "/to?#{Rack::Utils.build_query({url: url, tao: tao}.compact)}"

  it 'has each step of the load as the load reaches it' do
    session.visit '/steps'
    poll_until { session.evaluate_script('!!steps.pageshow') }
    interactive = %w[domInteractive]
    content     = [*interactive, 'domContentLoadedEventStart']
    complete    = [*content, 'domContentLoadedEventEnd', 'domComplete']
    expect(session.evaluate_script('steps')).to eq(
      'parse'         => [],
      'interactive'   => interactive,
      'contentLoaded' => content,
      'complete'      => complete,
      'load'          => [*complete, 'loadEventStart'],
      'pageshow'      => [*complete, 'loadEventStart', 'loadEventEnd', 'duration']
    )
    # (…one object for every read, its later members live; first of the entries; found by its name)
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, true, true, 0])
      (() => {
        const e = performance.getEntriesByType('navigation')[0];
        performance.mark('a');
        return [
          e === first, performance.getEntries()[0] === e, performance.getEntriesByName(location.href)[0] === e,
          e.duration === e.loadEventEnd, performance.timing === performance.timing && performance.navigation === performance.navigation, e.startTime
        ];
      })()
    JS
  end

  it 'has its steps in order, as the epoch has them in Level 1' do
    session.visit '/steps'
    poll_until { session.evaluate_script('!!steps.pageshow') }
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, true])
      (() => {
        const e = performance.getEntriesByType('navigation')[0], t = performance.timing;
        const steps = ['fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'requestStart', 'responseStart', 'responseEnd',
          'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
        const ordered = (o) => steps.every((k, i) => o[k] > 0 && (i === 0 || o[k] >= o[steps[i - 1]]));
        return [ordered(e), ordered(t), steps.every((k) => t[k] === Math.floor(performance.timeOrigin + e[k])), t.navigationStart === Math.floor(performance.timeOrigin)];
      })()
    JS
  end

  it 'queues its entry on the observers once the load is over, and hands a buffered one over at once' do
    session.visit '/observed'
    poll_until { session.evaluate_script('seen.length') >= 3 }
    expect(session.evaluate_script('seen').sort).to eq([
      ['buffered', 'navigation', 'complete', true],
      ['buffered', 'navigation', 'complete', true],
      ['later', 'navigation', 'complete', true]
    ])
    expect(session.evaluate_script('PerformanceObserver.supportedEntryTypes')).to include('navigation')
  end

  it 'says what kind of navigation it was' do
    kinds = lambda { facts.values_at('type').push(facts['legacy'][0]) }
    session.visit '/a'
    expect(kinds.call).to eq(['navigate', 0])
    session.execute_script('location.reload()')
    poll_until { kinds.call == ['reload', 1] }
    session.refresh
    expect(kinds.call).to eq(['reload', 1])
    session.execute_script('location.href = "/b"')
    poll_until { session.current_path == '/b' }
    expect(kinds.call).to eq(['navigate', 0])
    session.go_back
    poll_until { session.current_path == '/a' }
    expect(kinds.call).to eq(['back_forward', 2])
    session.execute_script('location.replace("/c")')
    poll_until { session.current_path == '/c' }
    expect(kinds.call).to eq(['navigate', 0])
  end

  it 'has what the response was' do
    session.visit '/a?b#c'
    size = page.bytesize
    expect(facts).to include('name' => session.current_url, 'status' => 200, 'sizes' => [size + 300, size, size], 'protocol' => 'http/1.1', 'fetched' => true)
    session.visit '/missing'
    expect(facts).to include('status' => 404)
    session.visit '/gzip'
    expect(facts['sizes'][1]).to be < facts['sizes'][2]
    expect(session.evaluate_script('(({contentEncoding, contentType, serverTiming}) => [contentEncoding, contentType, serverTiming[0].name])(performance.getEntriesByType("navigation")[0])')).to eq(%w[gzip text/html db])
  end

  # (…a redirect another origin made shown where it and every other lets the document's origin time it: Chrome, as the spec
  # has it; Firefox none. In Level 1 never. The A → A → B one the text would show, both engines don't)
  it 'counts the redirects its origin may see' do
    session.visit redirected_to(redirected_to('/a'))
    expect(facts).to include('redirects' => 2, 'redirected' => true, 'legacy' => [0, 2, true, false])
    there = 'http://other.test/a'
    session.visit redirected_to(there)
    expect(facts).to include('redirects' => 0, 'redirected' => false, 'legacy' => [0, 0, false, false])
    session.visit "http://www.example.com#{redirected_to(redirected_to(there))}"
    expect(facts).to include('redirects' => 0, 'redirected' => false)
    session.visit "http://www.example.com#{redirected_to(there, tao: '*')}"
    expect(facts).to include('redirects' => 1, 'redirected' => true, 'legacy' => [0, 0, false, false])
  end

  it 'has the unload of the document it replaced where that was of its origin' do
    session.visit '/unloads'
    expect(facts).to include('unloaded' => false)
    session.execute_script('location.href = "/a"')
    poll_until { session.current_path == '/a' }
    expect(facts).to include('unloaded' => true)
    expect(session.evaluate_script('(({unloadEventStart, unloadEventEnd}) => unloadEventEnd - unloadEventStart)(performance.getEntriesByType("navigation")[0])')).to be_between(99, 1000)
    session.visit '/unloads?frame=1'
    session.execute_script('location.href = "/a"')
    poll_until { session.current_path == '/a' }
    # (…its frame's none of it)
    expect(session.evaluate_script('(({unloadEventStart, unloadEventEnd}) => unloadEventEnd - unloadEventStart)(performance.getEntriesByType("navigation")[0])')).to be_between(99, 198)
    session.execute_script('location.href = "http://other.test/a"')
    poll_until { session.current_host == 'http://other.test' }
    expect(facts).to include('unloaded' => false)
    # (…nor through a redirect another origin made)
    session.execute_script("location.href = #{"http://www.example.com#{redirected_to('http://other.test/a')}".to_json}")
    poll_until { session.evaluate_script('document.readyState') == 'complete' && facts['legacy'] == [0, 0, false, false] }
    expect(facts).to include('unloaded' => false)
  end

  it 'has it where that one made a frame as it went' do
    session.visit '/replaced'
    session.execute_script('frames[0].location.href = "/a"')
    poll_until { session.evaluate_script('frames[0].location.pathname === "/a" && frames[0].document.readyState === "complete"') }
    expect(session.evaluate_script('frames[0].performance.getEntriesByType("navigation")[0].unloadEventStart > 0')).to be(true)
  end

  it 'has the same times before the document every run' do
    times = Array.new(3) {
      session.visit '/a'
      session.evaluate_script('(({fetchStart, requestStart, responseStart, responseEnd}) => [fetchStart, requestStart, responseStart, responseEnd])(performance.getEntriesByType("navigation")[0])')
    }
    expect(times.uniq).to eq([[0.2, 0.3, 0.5, 0.7]])
  end

  # (Chrome 159 leaves `domInteractive` 0 here, Firefox 162 does not, and HTML sets it with the readiness)
  it 'has a stopped load go no further than its readiness' do
    session.visit '/stopped'
    poll_until { session.evaluate_script('document.readyState') == 'complete' }
    expect(session.evaluate_script('(({domInteractive, domComplete, loadEventEnd}) => [domInteractive > 0, domComplete > 0, loadEventEnd])(performance.getEntriesByType("navigation")[0])')).to eq([true, true, 0])
  end

  it "is each frame's own, and each pop-up's" do
    session.visit '/a?frame=/framed'
    frame = 'frames[0].performance.getEntriesByType("navigation")[0]'
    expect(session.evaluate_script("[#{frame}.name, #{frame}.type, #{frame}.responseStatus, #{frame}.loadEventEnd > 0]")).to eq([session.current_url.sub(/a\?.*/, 'framed'), 'navigate', 200, true])
    session.execute_script('frames[0].location.reload()')
    poll_until { session.evaluate_script(frame + '.type') == 'reload' }
    expect(session.evaluate_script('frames[0].facts()')).to include('unloaded' => true)
    # (…a frame of a page reloaded is navigated anew, of one traversed to again restored)
    session.refresh
    expect(session.evaluate_script(frame + '.type')).to eq('navigate')
    session.visit '/b'
    session.go_back
    poll_until { session.current_path == '/a' }
    expect(session.evaluate_script(frame + '.type')).to eq('back_forward')
    popup = session.window_opened_by { session.execute_script('window.w = open("/popped")') }
    session.within_window(popup) { expect(facts).to include('type' => 'navigate', 'status' => 200, 'unloaded' => false) }
  end

  # (…the times and sizes of a fetch 0 for a document of none; Chrome gives such a one's `responseEnd` a time and a
  # `srcdoc` its size, Firefox neither. A blob's has a status and its size, Chrome's as the spec's: Firefox has no status)
  it 'has none of a fetch for a document no fetch made' do
    session.visit '/a?frame=about:blank'
    session.execute_script(<<~JS)
      document.body.insertAdjacentHTML('beforeend', '<iframe srcdoc="<p>x"></iframe>');
      document.body.append(Object.assign(document.createElement('iframe'), {src: URL.createObjectURL(new Blob(['<p>y'], {type: 'text/html'}))}));
    JS
    read = 'Array.from(frames, (f) => f.performance.getEntriesByType("navigation")[0]).map((e) => [e.name.slice(0, 12), e.fetchStart > 0, e.responseEnd > 0, e.responseStatus, e.transferSize, e.loadEventEnd > 0])'
    poll_until { session.evaluate_script(read).then {|all| all.size == 3 && all.all?(&:last) } }
    expect(session.evaluate_script(read)).to eq([
      ['about:blank', false, false, 0, 0, true],
      ['about:srcdoc', false, false, 0, 0, true],
      ['blob:http://', true, true, 200, 304, true]
    ])
  end

  it 'keeps its times through a document.open()' do
    session.visit '/steps'
    poll_until { session.evaluate_script('!!steps.pageshow') }
    times  = 'JSON.stringify([performance.getEntriesByType("navigation")[0], performance.timing])'
    before = session.evaluate_script(times)
    session.execute_script('document.open(); document.write("<p>z"); document.close()')
    poll_until { session.evaluate_script('document.readyState') == 'complete' }
    expect(session.evaluate_script(times)).to eq(before)
  end

  # A response still coming as a script of its page reads the entry: Chrome 159's, its `responseEnd` and body sizes 0
  # until its parser is done with it, a length sent with it or not. (Firefox 162 has `responseEnd` its first byte's and
  # `transferSize` 0 then.)
  [false, true].each do |framed|
    it "has no end of a response still coming#{', whose length it knows' if framed}" do
      read = "JSON.stringify((({responseStart, responseEnd, transferSize, encodedBodySize}) => [responseStart > 0, Math.round(responseEnd / 100), transferSize - encodedBodySize, encodedBodySize > 0])(performance.getEntriesByType('navigation')[0]))"
      head = "<!doctype html><meta charset=\"utf-8\"><script>window.first = #{read}; onload = () => { window.loaded = #{read}; };</script>"
      tail = '<p>done'
      s = simulated_session(lambda {|_env|
        [200, {'content-type' => 'text/html', 'content-length' => ((head + tail).bytesize.to_s if framed)}.compact, Enumerator.new {|y|
          y << head
          sleep 0.6
          y << tail
        }]
      })
      s.visit '/'
      expect(s.evaluate_script('[first, loaded].map(JSON.parse)')).to eq([[true, 0, 300, false], [true, 6, 300, true]])
    end
  end

  # HTML "the NotRestoredReasons interface": why the page a traversal came back to was made again — Chrome 159's
  # `masked`, a user agent's own reason, beside those its back/forward cache had; Firefox 162 has no such interface.
  it 'says why a page gone back to was not kept, and nothing of any other' do
    reasons = "JSON.stringify(performance.getEntriesByType('navigation')[0].notRestoredReasons)"
    session.visit '/a'
    expect(session.evaluate_script(reasons)).to eq('null')
    session.visit '/steps'
    session.go_back
    expect(JSON.parse(session.evaluate_script(reasons))).to eq(
      'src' => nil, 'id' => nil, 'name' => nil, 'url' => session.current_url, 'reasons' => [{'reason' => 'masked'}], 'children' => []
    )
    session.refresh
    expect(session.evaluate_script(reasons)).to eq('null')
  end

  it 'is measured from by the names of its times' do
    session.visit '/steps'
    poll_until { session.evaluate_script('!!steps.pageshow') }
    expect(session.evaluate_script(<<~JS)).to eq([true, 'InvalidAccessError', 'InvalidAccessError', 'SyntaxError'])
      (() => {
        const e = performance.getEntriesByType('navigation')[0], error = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
        const m = performance.measure('m', 'domInteractive', 'loadEventEnd');
        return [m.startTime === e.domInteractive && m.duration === e.loadEventEnd - e.domInteractive, error(() => performance.measure('m', 'redirectStart')),
          error(() => performance.measure('m', 'unloadEventEnd')), error(() => performance.mark('domComplete'))];
      })()
    JS
  end

  it 'is what its IDL says' do
    session.visit '/a'
    expect(session.evaluate_script(<<~JS)).to eq([%w[timeOrigin timing navigation], [0, 1, 2, 255], true, '[object PerformanceTiming]', true, 'TypeError', []])
      (() => {
        const e = performance.getEntriesByType('navigation')[0], json = e.toJSON();
        const error = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
        const N = PerformanceNavigation;
        return [
          Object.keys(performance.toJSON()), [N.TYPE_NAVIGATE, N.TYPE_RELOAD, N.TYPE_BACK_FORWARD, performance.navigation.TYPE_RESERVED],
          e instanceof PerformanceNavigationTiming && e instanceof PerformanceResourceTiming, String(performance.timing),
          ['name', 'duration', 'initiatorType', 'domComplete', 'type', 'redirectCount'].every((k) => json[k] === e[k]), error(() => new PerformanceTiming()), Object.keys(e)
        ];
      })()
    JS
  end

  it "is a window's alone" do
    session.visit '/a'
    session.execute_script(<<~JS)
      const source = 'postMessage([typeof PerformanceNavigationTiming, typeof PerformanceTiming, "timing" in performance, PerformanceObserver.supportedEntryTypes.includes("navigation"), performance.getEntries().length])';
      new Worker(URL.createObjectURL(new Blob([source]))).onmessage = (e) => { window.worker = e.data; };
    JS
    expect(poll_until { session.evaluate_script('window.worker') }).to eq(['undefined', 'undefined', false, false, 0])
  end
end
