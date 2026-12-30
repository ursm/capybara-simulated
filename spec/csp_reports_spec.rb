require 'capybara/simulated'
require 'json'
require 'openssl'
require_relative 'support/session_teardown'

# Where a Content Security Policy's violations are reported beside their event (CSP Level 3 §5.5): each to the URLs of its
# policy's `report-uri`, or all to the endpoint its `report-to` names among the response's `Reporting-Endpoints`
# (Reporting API) — requests of the driver's own to the app, on a thread of their own that no page and no find waits for.
# (Chrome 159 and Firefox 162 measured 2026-12-22)
RSpec.describe "A Content Security Policy's reports" do
  # A report request as the app got it.
  Reported = Struct.new(:path, :env, :body) do
    def json = JSON.parse(body)
  end

  # `pages` by path, each `[headers, body]`; a POST is a report, answered by `answer` and put in `reports`.
  def session_of(pages, answer = ->(_env) { [204, {}, []] })
    app = lambda {|env|
      path = env['PATH_INFO']
      if env['REQUEST_METHOD'] == 'POST'
        reports << Reported.new([path, env['QUERY_STRING']].reject(&:empty?).join('?'), env, env['rack.input'].read)
        next answer.call(env)
      end
      headers, body = pages[path]
      next [404, {'content-type' => 'text/plain'}, ['']] unless headers

      [200, {'content-type' => 'text/html'}.merge(headers), [body]]
    }
    simulated_session(app)
  end
  def reports = @reports ||= Queue.new
  # The next report the app gets; none within a moment, nil.
  def report(timeout: 5) = reports.pop(timeout: timeout)
  def policy(text) = {'content-security-policy' => text}

  describe 'to a report-uri' do
    it 'posts each violation to the app, as a browser does' do
      session = session_of('/' => [policy("img-src 'none'; report-uri /csp-reports").merge('set-cookie' => 'c=1; path=/'), '<img src="/a.png?q#f">'])
      session.visit '/'
      got = report
      env = got.env
      expect(got.path).to eq('/csp-reports')
      expect(env.values_at('CONTENT_TYPE', 'HTTP_ORIGIN', 'HTTP_REFERER', 'HTTP_COOKIE', 'HTTP_ACCEPT')).to eq([
        'application/csp-report',
        'http://www.example.com',
        'http://www.example.com/',
        'c=1',
        '*/*'
      ])
      expect(got.json).to eq(
        'csp-report' => {
          'document-uri'        => 'http://www.example.com/',
          'referrer'            => '',
          'blocked-uri'         => 'http://www.example.com/a.png?q',
          'effective-directive' => 'img-src',
          'violated-directive'  => 'img-src',
          'original-policy'     => "img-src 'none'; report-uri /csp-reports",
          'disposition'         => 'enforce',
          'status-code'         => 200,
          'script-sample'       => ''
        }
      )
      session.reset!
      expect(reports).to be_empty
    end

    it 'sends one for every violation to every URL, of a report-only policy too, with its source and sample' do
      headers = {'content-security-policy-report-only' => "script-src 'nonce-n' 'report-sample'; report-uri /one?a http://www.example.com/two"}
      session = session_of('/' => [headers, <<~HTML])
        <script>window.ran = 1;</script>
        <script nonce="n">eval('window.ran += 1')</script>
      HTML
      session.visit '/'
      expect(session.evaluate_script('ran')).to eq(2)
      got = Array.new(4) { report }
      expect(got.map(&:path)).to eq(%w[/one?a /two /one?a /two])
      inline, _, evaluated = got.map {|r| r.json['csp-report'].values_at('blocked-uri', 'disposition', 'script-sample', 'source-file', 'line-number') }
      expect(inline).to eq(['inline', 'report', 'window.ran = 1;', 'http://www.example.com/', 1])
      expect(evaluated).to eq(['eval', 'report', 'window.ran += 1', 'http://www.example.com/', 2])
    end

    it "sends another host's nothing, and one of a meta policy none" do
      page = '<meta http-equiv="content-security-policy" content="img-src \'none\'; report-uri /meta"><img src="/a.png">'
      session = session_of('/' => [policy("img-src 'none'; report-uri http://reports.elsewhere.test/r /own"), page])
      session.visit '/'
      expect(report.path).to eq('/own')
      session.reset!
      expect(reports).to be_empty
    end

    it "names its document's status" do
      app = lambda {|env|
        if env['REQUEST_METHOD'] == 'POST'
          reports << Reported.new(env['PATH_INFO'], env, env['rack.input'].read)
          next [204, {}, []]
        end
        next [404, {'content-type' => 'text/html'}.merge(policy("img-src 'none'; report-uri /frame")), ['<img src="/b.png">']] if env['PATH_INFO'] == '/framed'

        [422, {'content-type' => 'text/html'}.merge(policy("img-src 'none'; report-uri /page")), ['<img src="/a.png"><iframe src="/framed"></iframe>']]
      }
      session = simulated_session(app)
      session.visit '/'
      expect(Array.new(2) { report }.to_h {|r| [r.path, r.json['csp-report']['status-code']] }).to eq('/page' => 422, '/frame' => 404)
      session.within_frame(session.find('iframe')) { session.execute_script('location.reload()') }
      session.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(report.json['csp-report']['status-code']).to eq(404)
    end

    it 'reports what a page did before it navigated away' do
      session = session_of('/' => [policy("img-src 'none'; report-uri /r"), '<script>new Image().src = "/a.png"; location = "/next"</script>'], '/next' => [{}, 'next'])
      session.visit '/'
      expect(session).to have_current_path('/next')
      expect(report.json['csp-report']['document-uri']).to eq('http://www.example.com/')
    end

    # (…where the draft parses them against the violation's URL, which a relative one of a `blob:` or a `data:` one fails
    # against: Chrome and Firefox both, as WPT's inside-worker/ has it)
    it "resolves an inherited policy's against the URL it came with" do
      page = <<~HTML
        <script>new Worker(URL.createObjectURL(new Blob(["fetch('http://www.example.com/x').catch(() => {})"])))</script>
        <iframe srcdoc="<img src='/s.png'>"></iframe>
      HTML
      session = session_of('/d/page' => [policy("img-src 'none'; connect-src 'none'; report-uri /abs rel"), page])
      session.visit '/d/page'
      got = Array.new(4) { report }
      expect(got.map {|r| [r.path, *r.json['csp-report'].values_at('document-uri', 'blocked-uri')] }).to contain_exactly(
        ['/abs', 'blob', 'http://www.example.com/x'],
        ['/d/rel', 'blob', 'http://www.example.com/x'],
        ['/abs', 'about', 'http://www.example.com/s.png'],
        ['/d/rel', 'about', 'http://www.example.com/s.png']
      )
    end

    it "reports a worker's by its own policy" do
      session = session_of(
        '/w/w.js' => [policy("connect-src 'none'; report-uri r").merge('content-type' => 'text/javascript'), "fetch('/x').catch(() => postMessage(1))"],
        '/'       => [policy("img-src 'none'; report-uri /page"), '<script>new Worker("/w/w.js").onmessage = () => document.title = "done"</script>']
      )
      session.visit '/'
      expect(session).to have_title('done')
      got = report
      expect(got.path).to eq('/w/r')
      expect(got.json['csp-report'].values_at('document-uri', 'blocked-uri', 'effective-directive')).to eq(['http://www.example.com/w/w.js', 'http://www.example.com/x', 'connect-src'])
    end
  end

  describe 'on its way' do
    # (…the app's controller blocked in the report until the test lets it go)
    it 'holds no visit, no find and no other request' do
      gate    = Queue.new
      page    = '<img src="/a.png"><button onclick="fetch(\'/other\').then(() => document.title = \'fetched\')">Go</button>'
      session = session_of({'/' => [policy("img-src 'none'; report-uri /r"), page]}, lambda {|_env|
        gate.pop
        [204, {}, []]
      })
      began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      session.visit '/'
      expect(report.path).to eq('/r')
      session.click_button 'Go'
      expect(session).to have_title('fetched')
      expect(session).to have_no_css('#absent')
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 2
    ensure
      gate << true
    end

    it 'is over by the end of the session, its app answering nothing past it' do
      session = session_of({'/' => [policy("img-src 'none'; report-uri /r"), '<script>for (let i = 0; i < 20; i++) new Image().src = "/" + i</script>']}, lambda {|_env|
        sleep 0.005
        [204, {}, []]
      })
      session.visit '/'
      session.reset!
      expect(reports.size).to eq(20)
      session.visit '/'
      session.reset!
      expect(reports.size).to eq(40)
    end

    it 'fails with its controller, and no other' do
      session = session_of({'/' => [policy("img-src 'none'; report-uri /r"), '<img src="/a.png"><img src="/b.png">']}, ->(_env) { raise 'no reports here' })
      session.visit '/'
      expect(Array.new(2) { report }.map {|r| r.json['csp-report']['blocked-uri'] }).to eq(%w[http://www.example.com/a.png http://www.example.com/b.png])
      expect(session).to have_css('img', count: 2)
    end
  end

  # (…what an app can do to the thread that calls it)
  describe 'cut short' do
    let(:page) { {'/' => [policy("img-src 'none'; report-uri /r"), '<img src="/a.png">']} }

    it 'leaves the next to be sent' do
      ends    = [-> { raise NotImplementedError, 'no reports here' }, -> { Thread.exit }]
      session = session_of(page, ->(_env) {
        cut = ends.shift
        body = Object.new
        body.define_singleton_method(:each) {|&_| cut&.call }
        [200, {}, body]
      })
      expect {
        3.times do
          session.visit '/'
          expect(report).not_to be_nil
          session.driver.await_reports
        end
      }.to output(/NotImplementedError/).to_stderr
    end

    it 'leaves the next session its own' do
      stub_const 'Capybara::Simulated::Browser::APP_REQUEST_DRAIN_BUDGET_S', 0.05
      held    = Queue.new
      waits   = [true]
      session = session_of(page, ->(_env) {
        held.pop if waits.shift
        [204, {}, []]
      })
      session.visit '/'
      expect(report).not_to be_nil
      expect { session.reset! }.to output.to_stderr
      session.visit '/'
      expect(report).not_to be_nil
      held << true
      session.visit '/'
      expect(report).not_to be_nil
      session.driver.await_reports
      expect(reports).to be_empty
    end
  end

  describe 'to a report-to' do
    it 'posts a report to its endpoint, and none to the report-uri' do
      endpoints = {'reporting-endpoints' => 'other="/other", main="/reports?k=1"'}
      session   = session_of('/' => [policy("img-src 'none'; report-uri /r; report-to main").merge(endpoints), '<img src="/a.png">'])
      session.visit '/'
      got = report
      expect(got.path).to eq('/reports?k=1')
      expect(got.env.values_at('CONTENT_TYPE', 'HTTP_ORIGIN', 'HTTP_REFERER')).to eq(['application/reports+json', 'http://www.example.com', nil])
      age = got.json.first.delete('age')
      expect(age).to be_between(0, 5000)
      expect(got.json.map {|r| r.except('age') }).to eq([
        {
          'type'       => 'csp-violation',
          'url'        => 'http://www.example.com/',
          'user_agent' => Capybara::Simulated::Browser::USER_AGENT,

          'body' => {
            'blockedURL'         => 'http://www.example.com/a.png',
            'columnNumber'       => nil,
            'disposition'        => 'enforce',
            'documentURL'        => 'http://www.example.com/',
            'effectiveDirective' => 'img-src',
            'lineNumber'         => nil,
            'originalPolicy'     => "img-src 'none'; report-uri /r; report-to main",
            'referrer'           => '',
            'sample'             => '',
            'sourceFile'         => nil,
            'statusCode'         => 200
          }
        }
      ])
      session.reset!
      expect(reports).to be_empty
    end

    it 'batches those that wait while one is sent' do
      gate    = Queue.new
      page    = '<img src="/a.png"><button onclick="for (const i of [1, 2, 3]) new Image().src = `/${i}`">Go</button>'
      session = session_of({'/' => [policy("img-src 'none'; report-to main").merge('reporting-endpoints' => 'main="/reports"'), page]}, lambda {|_env|
        gate.pop
        [204, {}, []]
      })
      session.visit '/'
      expect(report.json.size).to eq(1)
      session.click_button 'Go'
      expect(session.evaluate_async_script('setTimeout(arguments[0], 0, 1)')).to eq(1)
      2.times { gate << true }
      expect(report.json.map {|r| r['body']['blockedURL'] }).to eq(%w[http://www.example.com/1 http://www.example.com/2 http://www.example.com/3])
    end

    it 'sends none to a name its response gave no endpoint, nor to an endpoint gone' do
      page    = '<img src="/a.png"><button onclick="new Image().src = \'/b.png\'">Go</button>'
      session = session_of({
        '/none' => [policy("img-src 'none'; report-uri /r; report-to main"), page],
        '/gone' => [policy("img-src 'none'; report-to main").merge('reporting-endpoints' => 'main="/gone"'), page]
      }, ->(_env) { [410, {}, []] })
      session.visit '/none'
      session.click_button 'Go'
      session.visit '/gone'
      expect(report.path).to eq('/gone')
      session.visit '/none'
      session.visit '/gone'
      # (…another document's endpoint, asked anew)
      expect(report.path).to eq('/gone')
      session.driver.drain_background_requests
      session.click_button 'Go'
      session.reset!
      expect(reports).to be_empty
    end

    it "sends a meta policy's too" do
      page    = '<meta http-equiv="content-security-policy" content="img-src \'none\'; report-uri /r; report-to main"><img src="/a.png">'
      session = session_of('/' => [{'reporting-endpoints' => 'main="/reports"'}, page])
      session.visit '/'
      expect(report.path).to eq('/reports')
    end
  end

  # A script's hash (§4.1.4), which its directive's 'report-sha256' and the like ask for. Chrome 159 sends the same for
  # what the first two examples have, but reports no worker and no `data:` URL, and a preload once whatever script takes
  # it, where the text has each; Firefox 162 has none of it.
  describe "of a script's hash" do
    js = {'content-type' => 'text/javascript', 'access-control-allow-origin' => '*'}

    define_method(:hashed) do |directives, body, pages = {}|
      headers = policy("#{directives}; report-to e").merge('reporting-endpoints' => 'e="/r"')
      session = session_of({'/' => [headers, body]}.merge(pages))
      session.visit '/'
      session.evaluate_async_script('setTimeout(arguments[0], 50)')
      session.driver.await_reports
      Array.new(reports.size) { reports.pop }.flat_map(&:json)
    end
    def sha(name, text) = "#{name}-#{[OpenSSL::Digest.new(name).digest(text)].pack('m0')}"
    def urls(got) = got.map {|r| r['body'].values_at('subresourceURL', 'hash') }.sort

    it 'sends the hash of each script to the endpoint, and shows an observer none' do
      got = hashed("script-src * 'unsafe-inline' 'report-sha256'", <<~HTML, '/a.js' => [js, 'a'], '/m.js' => [js, 'import "/n.js"'], '/n.js' => [js, 'n'], '/plain.js' => [{'content-type' => 'image/png'}, 'p'])
        <script>window.seen = 0; new ReportingObserver(() => seen++).observe()</script>
        <script src="/a.js"></script><script src="/plain.js"></script><script type="module" src="/m.js"></script>
        <script src="/a.js" integrity="sha256-AAAA"></script><script onerror="document.title = seen" src="/none.js"></script>
      HTML
      expect(got.map {|r| r['type'] }.uniq).to eq(['csp-hash'])
      expect(got.first['body']).to eq(
        'destination'    => 'script',
        'documentURL'    => 'http://www.example.com/',
        'hash'           => sha('sha256', 'a'),
        'subresourceURL' => 'http://www.example.com/a.js',
        'type'           => 'subresource'
      )
      expect(urls(got)).to eq([
        ['http://www.example.com/a.js', sha('sha256', 'a')],
        ['http://www.example.com/m.js', sha('sha256', 'import "/n.js"')],
        ['http://www.example.com/n.js', sha('sha256', 'n')],
        ['http://www.example.com/plain.js', sha('sha256', 'p')]
      ])
    end

    it 'sends the strongest the directive names' do
      got = hashed("default-src * 'report-sha512' 'report-sha256'", '<script src="/a.js"></script>', '/a.js' => [js, 'é'])
      expect(urls(got)).to eq([['http://www.example.com/a.js', sha('sha512', 'é')]])
    end

    it "sends a worker's and a data: URL's" do
      got = hashed("script-src * data: 'unsafe-inline' 'report-sha384'", <<~HTML, '/w.js' => [js, 'postMessage(1)'])
        <script src="data:text/javascript,window.d=1"></script><script type="module" src="data:text/javascript,window.e=1"></script>
        <script>new Worker('/w.js')</script>
      HTML
      expect(got.to_h {|r| [r['body']['subresourceURL'], r['body'].values_at('destination', 'hash')] }).to eq(
        'data:text/javascript,window.d=1' => ['script', sha('sha384', 'window.d=1')],
        'data:text/javascript,window.e=1' => ['script', sha('sha384', 'window.e=1')],
        'http://www.example.com/w.js'     => ['worker', sha('sha384', 'postMessage(1)')]
      )
    end

    it 'sends none of a policy with no report-to, nor of a directive that names no hash' do
      session = session_of('/' => [policy("script-src * 'report-sha256'; report-uri /r"), '<script src="/a.js"></script>'], '/a.js' => [js, 'a'])
      session.visit '/'
      session.driver.await_reports
      expect(reports).to be_empty
      expect(hashed("default-src * 'report-sha256'; script-src *", '<script src="/a.js"></script>', '/a.js' => [js, 'a'])).to eq([])
    end
  end

  describe 'seen by a ReportingObserver' do
    def observed(script, headers = policy("img-src 'none'; report-to nowhere"))
      session = session_of('/' => [headers, "<script>window.log = [];\n#{script}</script>"])
      session.visit '/'
      session.evaluate_async_script('setTimeout(() => arguments[0](log), 50)')
    end

    # (…its body's members in the order Web IDL makes an object of a dictionary's: Chrome and Firefox make it of an
    # interface, whose `toJSON` lists them in that interface's order)
    it 'is a plain object, one callback for those queued together' do
      log = observed(<<~JS)
        new ReportingObserver(function (reports, observer) {
          log.push([reports.map((r) => [r.type, r.url, r.body.blockedURL]), this === observer, Object.getPrototypeOf(reports[0]) === Object.prototype, Object.keys(reports[0].body).length]);
        }).observe();
        for (const i of [1, 2]) new Image().src = '/' + i;
      JS
      expect(log).to eq([[%w[1 2].map {|i| ['csp-violation', 'http://www.example.com/', "http://www.example.com/#{i}"] }, true, true, 11]])
    end

    # (Firefox and the draft; Chrome shows every violation)
    it 'is none of a policy with no report-to' do
      expect(observed("new ReportingObserver(() => log.push('seen')).observe(); new Image().src = '/1'", policy("img-src 'none'; report-uri /r"))).to eq([])
    end

    it 'is seen by type, later where buffered, taken by takeRecords, and no more once disconnected' do
      log = observed(<<~JS)
        const observer = (name, options) => new ReportingObserver((r) => log.push(name + r.length), options);
        observer('other', {types: ['deprecation']}).observe();
        observer('typed', {types: ['csp-violation']}).observe();
        const gone = observer('gone');
        gone.observe();
        gone.disconnect();
        const taken = observer('taken');
        taken.observe();
        document.addEventListener('securitypolicyviolation', () => Promise.resolve().then(() => log.push('event', taken.takeRecords().length)), {once: true});
        setTimeout(() => { observer('late').observe(); observer('buffered', {buffered: true}).observe(); }, 20);
        new Image().src = '/1';
      JS
      # (…the event fired before its report is made: CSP §5.5)
      expect(log).to eq(['event', 0, 'typed1', 'taken1', 'buffered1'])
    end
  end

  describe "of a frame-ancestors" do
    # (…the `report-uri`'s as Chrome's but for its Referer, the framing page's: no Cookie, an opaque origin. Neither browser sent the endpoint's over http: as
    # Reporting §3.5.2 has it, of the origin of the framed URL, and its credentials with it)
    it 'goes to the framed response\'s own endpoints, with nothing of the page that frames it' do
      framed  = policy("frame-ancestors 'none'; report-uri /r").merge('content-security-policy-report-only' => "frame-ancestors 'none'; report-to main", 'reporting-endpoints' => 'main="/reports"')
      session = session_of('/' => [{'set-cookie' => 'c=1; path=/'}, '<iframe src="/framed?x"></iframe>'], '/framed' => [framed, 'framed'])
      session.visit '/'
      enforced, reported = Array.new(2) { report }
      expect([enforced, reported].map {|r| [r.path, *r.env.values_at('HTTP_ORIGIN', 'HTTP_COOKIE', 'HTTP_REFERER')] }).to eq([['/r', 'null', nil, nil], ['/reports', 'http://www.example.com', 'c=1', nil]])
      expect(enforced.json['csp-report'].values_at('document-uri', 'blocked-uri', 'referrer', 'effective-directive', 'disposition')).to eq([
        'http://www.example.com/framed?x',
        'http://www.example.com/framed?x',
        '',
        'frame-ancestors',
        'enforce'
      ])
      expect(reported.json.first['body'].values_at('documentURL', 'disposition')).to eq(['http://www.example.com/framed?x', 'report'])
    end

    it 'leaves a frame of a report-only one shown' do
      framed  = {'content-security-policy-report-only' => "frame-ancestors 'none'; report-uri /r"}
      session = session_of('/' => [{}, '<iframe src="/framed"></iframe>'], '/framed' => [framed, 'framed'])
      session.visit '/'
      expect(report.path).to eq('/r')
      session.within_frame(session.find('iframe')) { expect(session).to have_text('framed') }
    end
  end

  it "tells the line of a parsed style, and nothing of a template's handlers" do
    page = <<~HTML
      <!DOCTYPE html>
      <script>window.seen = []; addEventListener('securitypolicyviolation', (e) => seen.push([e.effectiveDirective, e.lineNumber, e.columnNumber]));</script>
      <template><i onclick="1"></i></template>
      <style>p { color: red }</style>
    HTML
    session = session_of('/' => [policy("style-src 'none'; script-src-attr 'none'"), page])
    session.visit '/'
    expect(session.evaluate_script('seen')).to eq([['style-src-elem', 4, 1]])
  end
end
