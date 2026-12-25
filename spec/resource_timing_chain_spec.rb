# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# What a Resource Timing entry shows of a chain of requests: its times by the Timing-Allow-Origin of each response
# (Fetch "TAO check", asked of every one, a redirect's too), its body's sizes by whether its CORS exposes the body, and
# how long its servers took — an app's `sleep` — before each step. What each example expects is what Chrome 159 and
# Firefox 162 both have, unless it says otherwise.
RSpec.describe 'the resource timing of a chain of requests', :app_answers_every_host do
  OWN   = 'http://www.example.com'
  OTHER = 'http://other.test'

  let(:session) {
    simulated_session(lambda {|env|
      query  = Rack::Utils.parse_query(env['QUERY_STRING'])
      fields = {'content-type' => query['type'] || 'text/plain'}
      fields['timing-allow-origin']         = query['tao'] if query['tao']
      fields['access-control-allow-origin'] = '*' if query['cors']
      sleep query['wait'].to_f if query['wait']
      case env['PATH_INFO']
      when '/to'   then [302, fields.merge('location' => query['to']), []]
      when '/file' then [(query['status'] || 200).to_i, fields, Enumerator.new {|y|
        y << 'x' * 50
        sleep query['body'].to_f if query['body']
        y << 'y' * 50
      }]
      when '/save' then [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename=a.txt'}, ['saved']]
      when '/sheet.css' then [200, fields.merge('content-type' => 'text/css'), ['@import "/imported.css"; body { background: url(/bg.png) }']]
      when '/imported.css' then [200, fields.merge('content-type' => 'text/css'), ['b { color: red }']]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>']]
      end
    }).tap {|s| s.visit "#{OWN}/" }
  }

  def file(origin, **query) = "#{origin}/file?#{Rack::Utils.build_query(query)}"
  def to(origin, url, **query) = "#{origin}/to?#{Rack::Utils.build_query(query.merge(to: url))}"

  # The entry of `url` fetched as `kind` — `cors`, `no-cors`, or an element's tag.
  def entry(url, kind = 'cors')
    session.evaluate_async_script(<<~JS, url, kind)
      const [url, kind, done] = arguments;
      const finish = () => setTimeout(() => done(performance.getEntriesByName(url).map((e) => e.toJSON())[0] ?? null), 50);
      if (kind.endsWith('cors')) fetch(url, {mode: kind}).then((r) => r.text()).then(finish, finish);
      else document.body.append(Object.assign(document.createElement(kind), {src: url, onload: finish, onerror: finish}));
    JS
  end

  def timed?(entry)      = entry['requestStart'].positive?
  def redirected?(entry) = entry['redirectStart'].positive?
  def sizes(entry)       = entry.values_at('transferSize', 'encodedBodySize', 'decodedBodySize')

  it 'shows its times where every response lets it' do
    open  = {cors: 1, tao: '*'}
    named = {cors: 1, tao: OWN}
    {
      file(OWN)                                                   => [true, false],
      file(OTHER, cors: 1)                                        => [false, false],
      file(OTHER, **open)                                         => [true, false],
      file(OTHER, **named)                                        => [true, false],
      to(OWN, file(OWN))                                          => [true, true],
      to(OWN, file(OTHER, cors: 1))                               => [false, false],
      to(OWN, file(OTHER, **open))                                => [true, true],
      to(OTHER, file(OWN, cors: 1), cors: 1)                      => [false, false],
      to(OTHER, file(OWN, **open), cors: 1)                       => [false, false],
      to(OTHER, file(OWN, cors: 1), **open)                       => [false, false],
      to(OTHER, file(OWN, **open), **open)                        => [true, true],
      to(OWN, to(OTHER, file(OWN, **open), **open), cors: 1)      => [true, true],
      to(OWN, to(OTHER, file(OWN, cors: 1), cors: 1), cors: 1)    => [false, false]
    }.each do |url, shown|
      got = entry(url)
      expect([timed?(got), redirected?(got)]).to eq(shown), "#{url}: #{got}"
    end
  end

  # (…an opaque response's neither, and a frame's: the body no reader has. Chrome 159 goes by Timing-Allow-Origin alone,
  # showing the first no size and the second all of them; Fetch, and Firefox 162, by CORS)
  it "shows its body's sizes where CORS exposes the body, and its transfer's by Timing-Allow-Origin" do
    expect(sizes(entry(file(OWN)))).to eq([400, 100, 100])
    expect(sizes(entry(file(OTHER, cors: 1)))).to eq([0, 100, 100])
    expect(sizes(entry(file(OTHER, tao: '*'), 'no-cors'))).to eq([300, 0, 0])
    expect(sizes(entry(file(OTHER, tao: '*'), 'iframe'))).to eq([300, 0, 0])
    expect(sizes(entry(file(OTHER), 'no-cors'))).to eq([0, 0, 0])
  end

  it 'has its steps as long after each other as its servers took' do
    tenths = ->(url, kind) {
      e = entry(url, kind)
      %w[redirectEnd requestStart responseStart responseEnd].map {|k| ((e[k] - e['startTime']) / 100).round }.then {|(first, *rest)| [e['redirectStart'].positive? ? first : 0, *rest] }
    }
    %w[cors iframe].each do |kind|
      expect(tenths.(file(OWN, wait: 0.3, body: 0.3), kind)).to eq([0, 0, 3, 6])
      expect(tenths.(to(OWN, file(OWN, wait: 0.2), wait: 0.4), kind)).to eq([4, 4, 6, 6])
    end
  end

  it "has a response's status where the frame made no document of it, and none of a download" do
    expect([204, 205].map {|status| entry_of_frame("#{OWN}/file?status=#{status}")&.fetch('responseStatus') }).to eq([204, 205])
    expect(entry_of_frame("#{OWN}/save")).to be_nil
  end

  # (…a frame that stays where it was fires no `load`)
  def entry_of_frame(url)
    session.evaluate_async_script(<<~JS, url)
      const [url, done] = arguments;
      document.body.append(Object.assign(document.createElement('iframe'), {src: url}));
      setTimeout(() => done(performance.getEntriesByName(url).map((e) => e.toJSON())[0] ?? null), 200);
    JS
  end

  # CSSOM's "origin-clean": what a sheet the page may not read asks for, it is not told of. (…its font Firefox 162
  # lists)
  it "has none of what another origin's sheet asks for, but where the page may read the sheet" do
    listed = ->(url, crossorigin) {
      session.evaluate_async_script(<<~JS, url, crossorigin)
        const [url, crossorigin, done] = arguments;
        performance.clearResourceTimings();
        const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: url});
        if (crossorigin) link.crossOrigin = 'anonymous';
        link.onload = () => { document.body.offsetWidth; requestAnimationFrame(() => setTimeout(() => done(performance.getEntriesByType('resource').map((e) => new URL(e.name).pathname).sort()), 100)); };
        document.head.append(link);
      JS
    }
    expect(listed.("#{OTHER}/sheet.css?cors=1&n=1", false)).to eq(['/sheet.css'])
    expect(listed.("#{OTHER}/sheet.css?cors=1&n=2", true)).to include('/sheet.css', '/imported.css')
    expect(listed.("#{OWN}/sheet.css", false)).to include('/sheet.css', '/imported.css')
  end

  # (…its status its response's, Firefox 162's: Chrome 159 has 0 for a stream cut short, by the page or its server)
  it 'has an entry for each connection of an EventSource, as it ends' do
    streams = 0
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] unless env['PATH_INFO'] == '/stream'

      streams += 1
      streams > 2 ? [204, {}, []] : [200, {'content-type' => 'text/event-stream'}, ["retry: 1\ndata: #{streams}\n\n"]]
    })
    s.visit '/'
    s.execute_script("window.stream = new EventSource('/stream')")
    entries = "performance.getEntriesByName(new URL('/stream', location).href).map((e) => [e.initiatorType, e.responseStatus, e.contentType])"
    expect(poll_until { (got = s.evaluate_script(entries)).size == 3 && got }).to eq([['other', 200, 'text/event-stream']] * 2 + [['other', 204, '']])
  end

  it 'has the size of a body an EventSource refuses' do
    s = simulated_session(->(env) { env['PATH_INFO'] == '/stream' ? [200, {'content-type' => 'text/plain'}, ['hello']] : [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] })
    s.visit '/'
    s.execute_script("new EventSource('/stream')")
    expect(poll_until { s.evaluate_script("performance.getEntriesByType('resource').map((e) => e.encodedBodySize)").first }).to eq(5)
  end

  # …one that fails to decode comes, and fails as it is read.
  it "has the response of a body that fails to decode, which rejects the reader and not fetch()" do
    broken = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!doctype html><body>']] if env['PATH_INFO'] == '/'

      [200, {'content-type' => 'text/javascript', 'content-encoding' => 'gzip'}, ['var plain = 1;']]
    })
    broken.visit '/'
    got = broken.evaluate_async_script(<<~JS)
      const done = arguments[0], log = [];
      fetch('/x.js').then((r) => { log.push(r.status); return r.text(); }).catch((e) => log.push(e.name)).then(() => {
        const script = Object.assign(document.createElement('script'), {src: '/y.js'});
        script.onload = script.onerror = (e) => { log.push(e.type); setTimeout(() => done([log, performance.getEntriesByType('resource').map((e) => e.responseStatus)]), 50); };
        document.head.append(script);
      });
    JS
    expect(got).to eq([[200, 'TypeError', 'error'], [200, 200]])
  end
end
