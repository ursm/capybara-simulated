# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A download is saved under the filename its Content-Disposition gives (RFC 6266 §4.3, downloads.rs `filename`):
# `filename*`'s ext-value (RFC 8187, its charset's bytes percent-encoded) over `filename`, whose raw UTF-8 bytes are
# UTF-8 (Chrome) — they had been read each byte a code point (`café` saved as `cafÃ©`), `filename*` not decoded — and no
# directory of it — a `<a download>`'s too, whose header a Rack app tagged UTF-8 but whose bytes are none; one that names
# none — no header, or one of no filename — under its `download` value (HTML "download the hyperlink": the proposed
# filename where the response gives none), else its URL's last path segment.
RSpec.describe 'a download' do
  # (…a `data:` URL's its own bytes, decoded — no request made of it — under its `download` value)
  it 'saves a data: link under its download value' do
    requests = []
    s = simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><a href="data:text/csv,a%2Cb" download="x.csv">d</a>']]
    })
    s.visit '/'
    s.click_link 'd'
    expect([File.binread(File.join(@dir, 'x.csv')), requests]).to eq(['a,b', ['/']])
  end

  around do |example|
    Dir.mktmpdir do |dir|
      prev = ENV['CSIM_DOWNLOADS_DIR']
      ENV['CSIM_DOWNLOADS_DIR'] = dir
      @dir = dir
      example.run
    ensure
      ENV['CSIM_DOWNLOADS_DIR'] = prev
    end
  end

  it "is saved under the name its Content-Disposition gives" do
    dispositions = {
      '/ext'  => %q{attachment; filename*=UTF-8''%C3%A9t%C3%A9.csv; filename="fallback.csv"},
      '/raw'  => "attachment; filename=\"caf\xC3\xA9.txt\"".b,
      '/path' => 'attachment; filename="../../escape.txt"',
      '/nul'  => %q{attachment; filename*=UTF-8''a%00b.txt; filename="plain.txt"},
      '/bad'  => "attachment; filename=\"bad\xE9.txt\"".dup.force_encoding('UTF-8'),
      '/att'  => 'attachment'
    }
    app = lambda {|env|
      next [200, {'content-type' => 'text/plain', 'content-disposition' => dispositions[env['PATH_INFO']]}, ['x']] if dispositions.key?(env['PATH_INFO'])
      # (…and one whose body the wire cut short is no download at all: Chrome fails it)
      next [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="cut.txt"', 'content-length' => '50'}, ['x']] if env['PATH_INFO'] == '/cut'
      next [200, {'content-type' => 'text/plain'}, ['x']] if env['PATH_INFO'].start_with?('/plain/')
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><a href="/ext">e</a><a href="/raw">r</a><a href="/path">p</a><a href="/nul">n</a><a href="/cut">c</a><a href="/bad" download>b</a>' \
                                               '<a href="/plain/x" download="mine.txt">h</a><a href="/plain/rep.csv" download>u</a>' \
                                               '<a href="/att" download="named.txt">a</a>']]
    }
    s = simulated_session(app)
    %w[e r p n c b h u a].each do |link|
      s.visit '/'
      s.click_link link
    end
    expect(Dir.children(@dir).sort).to eq(%w[badé.txt café.txt escape.txt mine.txt named.txt plain.txt rep.csv été.csv].sort)
  end

  # (…its `download` value with no extension given its type's, its leading and trailing dots trimmed — `download` where
  # that leaves none — a Content-Disposition's name only trimmed: the naming is the UA's, Chrome 156's measured 2026-11-01)
  it "gives an extensionless download value its type's extension, and a Content-Disposition's name none" do
    app = lambda {|env|
      next [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="d."'}, ['x']] if env['PATH_INFO'] == '/cd'
      next [200, {'content-type' => 'application/octet-stream'}, ['x']] if env['PATH_INFO'] == '/bin'
      next [200, {'content-type' => 'text/plain'}, ['x']] if env['PATH_INFO'].start_with?('/plain/')
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><a href="/plain/1" download="mine">m</a>' \
                                               '<a href="/plain/2" download=".hidden">h</a><a href="/plain/3" download="...">t</a>' \
                                               '<a href="/plain/4" download="v1.2">v</a><a href="/bin" download="raw.">r</a>' \
                                               '<a href="/cd" download="named">c</a>']]
    }
    s = simulated_session(app)
    %w[m h t v r c].each do |link|
      s.visit '/'
      s.click_link link
    end
    expect(Dir.children(@dir).sort).to eq(%w[d download.txt hidden.txt mine.txt raw v1.2])
  end

  # A navigation whose response downloads makes no document, so the window stays at the one it has: its URL, and its
  # session history, whose reload reloads that document (Chrome, measured: /a, /dl, then /a again) — for a form's POST
  # as for a GET.
  it 'leaves the window at its document, its URL and history, when a navigation downloads' do
    hits = []
    s = simulated_session(lambda {|env|
      hits << "#{env['REQUEST_METHOD']} #{env['PATH_INFO']}"
      next [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="d.txt"'}, ['x']] if env['PATH_INFO'] == '/dl'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><form id=fm method=post action="/dl"></form>']]
    })
    s.visit '/a'
    hits.clear
    s.execute_script("location.href = '/dl'")
    s.evaluate_script('1')
    expect(s.current_path).to eq('/a')
    s.refresh
    s.execute_script("fm.submit()")
    s.evaluate_script('1')
    expect(s.current_path).to eq('/a')
    s.refresh
    expect(hits).to eq(['GET /dl', 'GET /a', 'POST /dl', 'GET /a'])
  end

  # A window opened for a navigation that downloads is closed, its document never made — a link's, a form's, a script's —
  # and one its script navigates later stays (Chrome 159 and Firefox 162).
  it 'closes the window it was opened in, where it was opened for it' do
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename="d.txt"'}, ['x']] if env['PATH_INFO'] == '/dl'
      next [204, {}, []] if env['PATH_INFO'] == '/none'
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><a href="/dl" target=_blank>link</a><a href="/dl" target=named rel=opener>opener</a>
        <form action="/dl" target=_blank><button>get</button></form><form action="/dl" target=_blank rel=opener method=post><button>post</button></form>
        <button onclick="w = window.open('/dl')">open</button><button onclick="w = window.open(); w.location = '/dl'">later</button>
        <button onclick="w = window.open('/page'); w.onload = () => { w.location = '/dl' }">second</button>
        <button onclick="w = window.open('/none'); setTimeout(() => { w.document.body.innerHTML = '<a href=/dl>a</a>'; w.document.links[0].click() }, 50)">none</button>
      HTML
    })
    s.visit '/'
    counts = %w[link opener get post open later second none].to_h do |name|
      s.click_on name
      sleep 0.05 until File.exist?(File.join(@dir, 'd.txt')) || s.evaluate_script('false')
      File.delete File.join(@dir, 'd.txt')
      s.evaluate_script('1')
      count = s.windows.size
      s.windows.drop(1).each(&:close)
      [name, count]
    end
    expect(counts).to eq('link' => 1, 'opener' => 1, 'get' => 1, 'post' => 1, 'open' => 1, 'later' => 2, 'second' => 2, 'none' => 2)
  end

  # The blob is the one its URL named as the link was followed: a page revokes it as soon as `click()` returns.
  it 'saves a blob whose URL is revoked after the click' do
    s = simulated_session(->(_) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob(['a,b'], {type: 'text/csv'}));
      a.download = 'z.csv';
      a.click();
      URL.revokeObjectURL(a.href);
    JS
    s.evaluate_script('1')
    expect(File.read(File.join(@dir, 'z.csv'))).to eq('a,b')
  end

  # …and one of no Content-Disposition nor `download` value under the last path segment of its response's URL — the one
  # its redirects led to (HTML "get the suggested filename": "Let filename be the … last path segment of response's
  # URL") — another origin's, which the link navigates to, as well.
  it "is saved under its response's URL's name, where a redirect led it" do
    app = lambda {|env|
      req = Rack::Request.new(env)
      case req.path
      when '/page' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><a href="https://b.test/dl" download>other</a><a href="/dl" download>own</a>']]
      when '/dl'   then [302, {'location' => "/files/report-#{req.host[0]}.csv"}, ['']]
      else [200, {'content-type' => 'text/csv'}, ['a,b']]
      end
    }
    s = every_host_local { simulated_session(app) }
    s.visit 'https://a.test/page'
    s.click_link 'own'
    s.click_link 'other'
    expect(Dir.children(@dir).sort).to eq(%w[report-a.csv report-b.csv])
  end

  # (…a frame's script's `<a download>` clicks — a timer's, the driver's `execute_script` in it — each a download, two in
  # one task both, as Chrome 156 saves them; and one named by an extensionless URL given its type's extension, Chrome's
  # `upper.txt`)
  it "saves a frame script's downloads, and gives an extensionless URL's its type's extension" do
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/inner'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><a id=a download="framed.txt">x</a><a id=h href="/upper" download>h</a>
          <script>
            const a = document.getElementById('a');
            a.href = URL.createObjectURL(new Blob(['abcd'], {type: 'text/plain'}));
            setTimeout(() => { a.click(); document.getElementById('h').click(); }, 50);
          </script>
        HTML
      when '/upper' then [200, {'content-type' => 'text/plain'}, ['up']]
      when '/more' then [200, {'content-type' => 'text/plain', 'content-disposition' => 'attachment; filename=more.txt'}, ['m']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><title>t</title><iframe src="/inner"></iframe>']]
      end
    })
    s.visit '/'
    s.has_css?('#nothing', wait: 0.5)
    expect(Dir.children(@dir).sort).to eq(%w[framed.txt upper.txt])
    s.within_frame(0) { s.execute_script("const m = document.createElement('a'); m.href = '/more'; m.download = ''; document.body.append(m); m.click()") }
    s.evaluate_script('1')
    expect(Dir.children(@dir).sort).to eq(%w[framed.txt more.txt upper.txt])
  end

  # (…a Content-Disposition of the `inline` type, or of none, no download for the filename it names: Chrome 156 and
  # Firefox 159 render `inline; filename=x.txt` and `filename=y.txt`, and download `foo; filename=z.txt` — RFC 6266
  # §4.2's unknown type, handled as `attachment`)
  it 'is no response whose disposition is inline, whatever filename it names' do
    s = simulated_session(lambda {|env|
      cd = {'/inline' => 'inline; filename=x.txt', '/bare' => 'filename=y.txt', '/foo' => 'foo; filename=z.txt'}[env['PATH_INFO']]
      next [200, {'content-type' => 'text/plain', 'content-disposition' => cd}, ["at #{env['PATH_INFO']}"]] if cd

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><title>start</title>']]
    })
    s.visit '/'
    s.visit '/inline'
    s.visit '/bare'
    s.visit '/foo'
    expect([s.current_path, s.text, Dir.children(@dir)]).to eq(['/bare', 'at /bare', ['z.txt']])
  end

  # (…a `blob:` link's as any other's: its `download` value a file's name alone — never a path out of the directory — and
  # none at all from a frame sandboxed without `allow-downloads`)
  it "names a blob: link's download as any other's, and refuses a sandboxed frame's" do
    s = simulated_session(lambda {|env|
      body = case env['PATH_INFO']
             when '/' then '<iframe sandbox="allow-scripts" src="/framed"></iframe>'
             else ''
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    link = <<~JS
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob(['x'], {type: 'text/plain'}));
      a.download = '../escaped.txt';
      document.body.append(a);
      a.click();
    JS
    s.visit '/'
    s.within_frame(0) { s.execute_script(link) }
    s.evaluate_script('1')
    expect(Dir.children(@dir)).to eq([])
    s.execute_script(link)
    s.evaluate_script('1')
    expect([Dir.children(@dir), File.exist?(File.join(@dir, '..', 'escaped.txt'))]).to eq([['escaped.txt'], false])
  end

  # (…a navigation's response of a MIME type no document is made of a download with no Content-Disposition too, the page
  # staying at its document: HTML "loading a document" — Chrome and Firefox save `application/octet-stream` and
  # `application/zip`; mime.rs `makes_document`)
  it 'is a response of a type that makes no document' do
    s = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/bin/blob.bin' then [200, {'content-type' => 'application/octet-stream'}, ['bytes']]
      when '/text.txt' then [200, {'content-type' => 'text/plain'}, ['text']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><title>page</title><a href="/bin/blob.bin">b</a><a href="/text.txt">t</a>']]
      end
    })
    s.visit '/'
    s.click_link 'b'
    expect([s.title, Dir.children(@dir), File.read(File.join(@dir, 'blob.bin'))]).to eq(['page', ['blob.bin'], 'bytes'])
    s.click_link 't'
    expect(s).to have_text('text')
  end
end
