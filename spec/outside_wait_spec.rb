# frozen_string_literal: true

require 'capybara/simulated'
require 'websocket/driver'
require_relative 'support/session_teardown'

# A wait goes on for as long as it was given while a connection is open that something outside the page may send through — a
# WebSocket, an event stream, a long poll, a worker's too — silent as the page is meanwhile, and the page's clock keeps to the
# real one then, a second ahead of it at most: Action Cable's client takes a connection it heard no ping on for 6 s for dead.
# So it does while the page asks its server the same thing again and again. A page with nothing of the kind open still answers
# at once, a socket its app refused no more than one that was never made.
RSpec.describe 'a wait for something from outside the page' do
  # The hijacked end of a connection, as websocket-driver takes one.
  OutsideWaitSocket = Struct.new(:env, :io) {
    def write(bytes) = io.write(bytes)
  }

  OUTSIDE_WAIT_PAGE = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><title>waiting</title><body><button>b</button>
    <script>
      const got = () => { document.title = 'got'; };
      const url = 'ws://' + location.host + '/socket';
      %s
    </script>
  HTML

  # What each page does, by its path.
  OUTSIDE_WAIT_SCRIPTS = {
    '/idle'          => '',
    '/listening'     => 'const w = new Worker("/listener.js"); w.postMessage(1);',
    '/ws'            => 'new WebSocket(url).onmessage = got;',
    '/ws-timer'      => 'new WebSocket(url).onmessage = got; setInterval(() => {}, 250);',
    '/ws-worker'     => 'new Worker("/socket.js").onmessage = got;',
    '/sse'           => 'new EventSource("/stream").onmessage = got;',
    '/sse-timer'     => 'new EventSource("/stream"); setInterval(() => {}, 250);',
    '/xhr'           => 'const x = new XMLHttpRequest(); x.open("GET", "/held"); x.onload = got; x.send();',
    '/fetch'         => 'fetch("/held").then((r) => r.text()).then((t) => { if (t === "news") got(); });',
    '/refused'       => 'const s = new WebSocket("ws://" + location.host + "/nowhere"); s.onclose = (e) => { document.title = "closed " + e.code; };',
    '/twice'         => 'fetch("/status"); setTimeout(() => fetch("/status"), 300); setInterval(() => {}, 250);',
    '/framed'        => 'document.body.append(Object.assign(document.createElement("iframe"), {src: "/xhr"}));',
    '/polling'       => 'let tries = 0; setInterval(() => fetch("/status").then((r) => r.text()).then((t) => { if (t === "done") got(); else tries++; }), 1000);',
    # (…as Action Cable's client watches its connection: ConnectionMonitor)
    '/cable'         => <<~JS
      window.connections = 0;
      let heard, socket;
      const connect = () => {
        connections++;
        heard  = Date.now();
        socket = new WebSocket(url);
        socket.onmessage = (e) => { heard = Date.now(); if (e.data === "news") got(); };
      };
      connect();
      setInterval(() => { if (Date.now() - heard > 6000) { socket.close(); connect(); } }, 3000);
    JS
  }.freeze

  # The connections the pages opened, each how to say something through it.
  let(:connections) { Thread::Queue.new }
  let(:done) { [] }

  let(:app) {
    lambda {|env|
      path = env['PATH_INFO']
      case path
      when '/socket' then open_socket(env)
      when '/stream'
        said = Thread::Queue.new
        connections << ->(text) { said << text }
        [200, {'content-type' => 'text/event-stream'}, Enumerator.new {|y| loop { y << "data: #{said.pop}\n\n" } }]
      when '/held'
        io = env['rack.hijack'].call
        connections << lambda {|text|
          io.write "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: #{text.bytesize}\r\n\r\n#{text}"
          io.close
        }
        [-1, {}, []]
      when '/nowhere'     then [404, {'content-type' => 'text/plain'}, ['no']]
      when '/status'      then [200, {'content-type' => 'text/plain'}, [done.empty? ? 'working' : 'done']]
      when '/listener.js' then [200, {'content-type' => 'text/javascript'}, ['onmessage = () => {};']]
      when '/socket.js'
        [200, {'content-type' => 'text/javascript'}, ['new WebSocket("ws://" + location.host + "/socket").onmessage = () => postMessage(1);']]
      else [200, {'content-type' => 'text/html'}, [format(OUTSIDE_WAIT_PAGE, OUTSIDE_WAIT_SCRIPTS.fetch(path))]]
      end
    }
  }
  let(:session) { simulated_session(app) }
  let(:threads) { [] }

  after { threads.each(&:kill) }

  def open_socket(env)
    io     = env['rack.hijack'].call
    driver = WebSocket::Driver.rack(OutsideWaitSocket.new(env, io))
    driver.start
    connections << ->(text) { driver.text(text) }
    threads << Thread.new {
      Thread.current.report_on_exception = false
      loop { driver.parse(io.readpartial(4096)) }
    }
    [-1, {}, []]
  end

  # The block run on another thread `seconds` of real time from now, as an app's job or another process does.
  def in_real(seconds, &block)
    threads << Thread.new {
      Thread::Queue.new.pop(timeout: seconds)
      block.call
    }
  end

  def timed
    began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    yield
    Process.clock_gettime(Process::CLOCK_MONOTONIC) - began
  end

  %w[/ws /ws-timer /ws-worker /sse /xhr /fetch].each do |path|
    it "is as long as it was given while a connection is open (#{path})" do
      session.visit path
      in_real(4) { connections.pop.call 'news' }
      expect(session).to have_title('got', wait: 20)
    end
  end

  it 'ends when it was to, nothing said' do
    session.visit '/ws-timer'
    expect(timed { session.has_css?('#never', wait: 1.5) }).to be_between(1.5, 15)
  end

  it 'leaves the page time to hear its server: a client watching for pings keeps its connection' do
    session.visit '/cable'
    say = connections.pop
    in_real(3) { say.call 'ping' }
    in_real(5) { say.call 'news' }
    expect(session).to have_title('got', wait: 20)
    expect(session.evaluate_script('connections')).to eq 1
  end

  it 'lets a timer of the next second come at once, a connection open' do
    session.visit '/ws'
    session.has_css?('#never', wait: 1)
    session.execute_script 'setTimeout(() => { document.title = "timer"; }, 900)'
    # (…held back by no pause: how long it takes is the machine's)
    expect(session.driver.browser).not_to receive(:outside_heard?)
    expect(session).to have_title('timer', wait: 20)
  end

  it "keeps the page's clock to the real one however often its server speaks" do
    session.visit '/sse-timer'
    say = connections.pop
    threads << Thread.new {
      loop do
        say.call 'more'
        Thread::Queue.new.pop(timeout: 0.02)
      end
    }
    clock = session.driver.browser.virtual_clock
    took  = timed { session.has_css?('#never', wait: 3) }
    expect((session.driver.browser.virtual_clock - clock) / 1000).to be < took + 2
  end

  it 'fails a socket the app refused' do
    session.visit '/refused'
    expect(session).to have_title('closed 1006', wait: 20)
    expect(timed { session.has_css?('#never', wait: 60) }).to be < 30
  end

  it 'goes on while the page polls its server, at the pace of real time' do
    session.visit '/polling'
    in_real(4.5) { done << true }
    took = timed { expect(session).to have_title('got', wait: 20) }
    # (…a try a second, and those before it was told for one that polls, or that the page may be ahead by)
    expect(session.evaluate_script('tries')).to be <= took + 5
  end

  it 'is none where nothing may come: an idle page, a worker that only listens, a page that asked for one thing twice' do
    %w[/idle /listening /twice].each do |path|
      session.visit path
      session.has_css?('#warm', wait: 0.5)
      expect(timed { session.has_css?('#never', wait: 60) }).to be < 30
    end
  end

  it 'is none for the long poll of a page left, or of a frame removed' do
    session.visit '/xhr'
    connections.pop
    session.visit '/idle'
    expect(timed { session.has_css?('#never', wait: 60) }).to be < 30

    session.visit '/framed'
    connections.pop
    session.execute_script 'document.querySelector("iframe").remove()'
    expect(timed { session.has_css?('#never', wait: 60) }).to be < 30
  end
end
