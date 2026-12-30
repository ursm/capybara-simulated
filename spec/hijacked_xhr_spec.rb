# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'

# An async XHR's Rack call is offered `rack.hijack`, as a server offers every request one (Browser#rack_fetch_async):
# middleware that takes it answers later from its own thread, and the response arrives as any other would — to the
# realm whose XHR made it, a frame's too; its Set-Cookie stored, its body bytes as they were (a chunked one's chunks
# joined). A worker's XHR is offered none and is answered at once.
RSpec.describe 'a hijacked XHR' do
  HIJACKED_XHR_PAGE = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><body>
    <script>
      window.__got = [];
      const send = (XHR, name) => {
        const x = new XHR();
        x.open('GET', '/poll');
        x.responseType = 'arraybuffer';
        x.onload = () => __got.push(name + ':' + x.status + ':' + Array.from(new Uint8Array(x.response)).join(','));
        x.onerror = () => __got.push(name + ':error');
        x.send();
      };
      send(XMLHttpRequest, 'main');
      const f = document.createElement('iframe');
      f.src = '/frame';
      f.onload = () => send(f.contentWindow.XMLHttpRequest, 'frame');
      document.body.append(f);
      const w = new Worker('/worker.js');
      w.onmessage = (e) => __got.push(e.data);
    </script>
  HTML

  HIJACKED_XHR_WORKER = <<~JS
    const x = new XMLHttpRequest();
    x.open('GET', '/poll');
    x.responseType = 'arraybuffer';
    x.onload = () => postMessage('worker:' + x.status + ':' + Array.from(new Uint8Array(x.response)).join(','));
    x.onerror = () => postMessage('worker:error');
    x.send();
  JS

  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/' then [200, {'content-type' => 'text/html'}, [HIJACKED_XHR_PAGE]]
      when '/frame' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><p>frame']]
      when '/worker.js' then [200, {'content-type' => 'text/javascript'}, [HIJACKED_XHR_WORKER]]
      when '/poll'
        bytes = [0, 255, 128].pack('C*')
        next [200, {'content-type' => 'application/octet-stream'}, [bytes]] unless env['rack.hijack?']
        io = env['rack.hijack'].call
        Thread.new do
          sleep 0.05
          io.write("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nSet-Cookie: held=1; Path=/\r\n" \
                   "Transfer-Encoding: chunked\r\n\r\n1\r\n#{bytes[0]}\r\n2\r\n#{bytes[1, 2]}\r\n0\r\n\r\n")
          io.close
        end
        [-1, {}, []]
      end
    }
  }

  it 'reaches the realm that sent it, its cookie stored and its bytes kept' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    session.assert_selector(:css, 'body', wait: 5)
    got = nil
    5.times do
      got = session.evaluate_script('__got.slice().sort()')
      break if got.size == 3
      sleep 0.2
    end
    expect(got).to eq(['frame:200:0,255,128', 'main:200:0,255,128', 'worker:200:0,255,128'])
    expect(session.evaluate_script('document.cookie')).to include('held=1')
  end
  # A hijacked response's repeated header keeps every line — two Set-Cookies store two cookies — and one a redirect led to
  # is the redirect's target's: its `responseURL`, its cookies' default path.
  it "keeps a hijacked response's repeated headers, and takes its URL from the hop that answered" do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>
        window.__got = null;
        const x = new XMLHttpRequest();
        x.open('GET', '/r');
        x.onload = () => { __got = [x.status, x.getResponseHeader('x-dup'), x.responseURL.replace(location.origin, '')]; };
        x.send();
      </script>
    HTML
    hold = lambda {|env|
      io = env['rack.hijack'].call
      Thread.new do
        sleep 0.05
        io.write("HTTP/1.1 200 OK\r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2; Path=/\r\nX-Dup: one\r\nX-Dup: two\r\nContent-Length: 2\r\n\r\nok")
        io.close
      end
      [-1, {}, []]
    }
    redirects = lambda {|env|
      case env['PATH_INFO']
      when '/' then [200, {'content-type' => 'text/html'}, [page]]
      when '/r' then [302, {'location' => '/sub/poll'}, []]
      when '/sub/poll' then hold.call(env)
      end
    }
    session = simulated_session(redirects).tap {|s| s.visit '/' }
    got = nil
    10.times do
      got = session.evaluate_script('__got')
      break if got
      sleep 0.1
    end
    expect(got).to eq([200, 'one, two', '/sub/poll'])
    expect(session.evaluate_script('document.cookie').split('; ').sort).to eq(%w[a=1 b=2])
  end

  # A hijacked connection that closes before its response is whole — fewer bytes than its Content-Length, a chunked body
  # with no last chunk — is a network error, not a shorter response, and so is one of an invalid Content-Length; a HEAD
  # request's response and a 204's end at their head, whatever their Content-Length; an interim 100 comes before the
  # response; and a whole one is answered as it is, though the connection stays open (RFC 9112 §6.3, §8, RFC 9110 §15.2;
  # Fetch's network error).
  it 'refuses a hijacked response cut short, and takes a whole one as it is whole' do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>
        window.__got = [];
        for (const [method, path] of [['GET', '/short'], ['GET', '/chunks'], ['GET', '/invalid'], ['GET', '/whole'], ['HEAD', '/head'], ['GET', '/none'], ['GET', '/open'], ['GET', '/interim']]) {
          const x = new XMLHttpRequest();
          x.open(method, path);
          x.onload = () => __got.push(path + ':' + x.status + ':' + x.responseText);
          x.onerror = () => __got.push(path + ':error');
          x.send();
        }
      </script>
    HTML
    wire = {
      '/short'   => "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc",
      '/chunks'  => "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
      '/invalid' => "HTTP/1.1 200 OK\r\nContent-Length: 3, 4\r\n\r\nabc",
      '/whole'   => "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc",
      '/head'    => "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n",
      '/none'    => "HTTP/1.1 204 No Content\r\nContent-Length: 10\r\n\r\n",
      '/open'    => "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nopen",
      '/interim' => "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
    }
    open = Queue.new
    cut = lambda {|env|
      next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'

      io = env['rack.hijack'].call
      Thread.new do
        sleep 0.05
        io.write(wire.fetch(env['PATH_INFO']))
        env['PATH_INFO'] == '/open' ? open << io : io.close
      end
      [-1, {}, []]
    }
    session = simulated_session(cut).tap {|s| s.visit '/' }
    got = nil
    30.times do
      got = session.evaluate_script('__got.slice().sort()')
      break if got.size == 8
      sleep 0.1
    end
    expect(got).to eq(['/chunks:error', '/head:200:', '/interim:200:ok', '/invalid:error', '/none:204:', '/open:200:open', '/short:error', '/whole:200:abc'])
  ensure
    open&.pop(timeout: 0)&.close
  end

  # A long poll held open — answered only when something is published, which may be never — is waited on as a page's own
  # timers are, under the idle gate (Browser#polling?): a matcher bound to fail does not wait out its whole wait for it.
  it 'does not hold a failing matcher for a long poll that stays open' do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><script>
        const x = new XMLHttpRequest();
        x.open('GET', '/poll');
        x.send();
      </script>
    HTML
    held = Queue.new
    hold = lambda {|env|
      next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'

      held << env['rack.hijack'].call
      [-1, {}, []]
    }
    session = simulated_session(hold).tap {|s| s.visit '/' }
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    expect(session).not_to have_css('#never', wait: 12)
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 8
  ensure
    held&.pop(timeout: 0)&.close
  end

  # Rack's partial hijack: a `rack.hijack` header that is called with the connection once the head is out.
  it 'has the body an app writes by a rack.hijack header' do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']] if env['PATH_INFO'] == '/'

      [201, {'content-type' => 'text/plain', 'x-a' => '1', 'rack.hijack' => ->(io) { io.write 'later'; io.close }}, []]
    })
    session.visit '/'
    %w[fetch xhr].each do |kind|
      got = session.evaluate_async_script(<<~JS, kind)
        const [kind, done] = arguments;
        if (kind === 'fetch') fetch('/a').then(async (r) => done([r.status, r.headers.get('x-a'), await r.text()]));
        else {
          const x = new XMLHttpRequest(); x.open('GET', '/a');
          x.onload = () => done([x.status, x.getResponseHeader('x-a'), x.responseText]); x.send();
        }
      JS
      expect(got).to eq([201, '1', 'later'])
    end
  end

  it 'fails, and its test is told, where what the rack.hijack header names raises' do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script>fetch("/a").then((r) => r.text()).catch((e) => { document.title = e.name; });</script>']] if env['PATH_INFO'] == '/'

      [200, {'content-length' => '9', 'rack.hijack' => ->(_) { raise 'boom' }}, []]
    })
    raising, Capybara.raise_server_errors = Capybara.raise_server_errors, false
    session.visit '/'
    expect(session.has_title?('TypeError', wait: 10)).to be true
    expect(session.driver.take_app_errors.values.map(&:message)).to eq ['boom']
  ensure
    Capybara.raise_server_errors = raising
  end

  it 'is answered a 500 where the app took the connection and raised' do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script>fetch("/a").then((r) => { document.title = r.status; });</script>']] if env['PATH_INFO'] == '/'

      env['rack.hijack'].call
      raise 'boom'
    })
    raising, Capybara.raise_server_errors = Capybara.raise_server_errors, false
    session.visit '/'
    expect(session.has_title?('500', wait: 10)).to be true
  ensure
    Capybara.raise_server_errors = raising
  end

  # A `fetch()` is offered the connection as an XHR is; one aborted, or whose document goes — the page left, its frame removed —
  # is let go of, its connection closed on the app.
  describe 'held open' do
    let(:held) { Queue.new }
    let(:session) {
      scripts = {
        '/fetch'   => 'fetch("/held").then((r) => r.text()).then((t) => { document.title = t; });',
        '/aborted' => 'const c = new AbortController(); fetch("/held", {signal: c.signal}).catch((e) => { document.title = e.name; }); setTimeout(() => c.abort(), 50);',
        '/xhr'     => 'const x = new XMLHttpRequest(); x.open("GET", "/held"); x.send();',
        '/framed'  => 'document.body.append(Object.assign(document.createElement("iframe"), {src: "/xhr"}));',
        '/other'   => ''
      }
      simulated_session(lambda {|env|
        if env['PATH_INFO'] == '/held'
          held << env['rack.hijack'].call
          next [-1, {}, []]
        end
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body><script>#{scripts.fetch(env['PATH_INFO'])}</script>"]]
      })
    }

    def expect_closed(io) = expect { io.write 'x' }.to raise_error(Errno::EPIPE)

    it 'answers a fetch() once the app does' do
      session.visit '/fetch'
      held.pop.tap do |io|
        io.write "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\nnews"
        io.close
      end
      expect(session.has_title?('news', wait: 10)).to be true
    end

    it 'is closed as the fetch() is aborted' do
      session.visit '/aborted'
      expect(session.has_title?('AbortError', wait: 10)).to be true
      expect_closed held.pop
    end

    it 'is closed as its page is left' do
      %w[/xhr /fetch].each {|path| session.visit path }
      session.visit '/other'
      2.times { expect_closed held.pop }
    end

    it 'is closed as its frame is removed' do
      session.visit '/framed'
      io = held.pop
      session.execute_script 'document.querySelector("iframe").remove()'
      expect_closed io
    end
  end
end
