# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# What a fetch() sends and what of its answers reaches the page (Fetch "HTTP-network-or-cache fetch", "HTTP-redirect
# fetch"): the bytes of its headers, a request sent again, a body that can't be, and how a body is read. (Chrome 159 and
# Firefox 162 alike, but for a stream body, which Firefox has none of.)
RSpec.describe 'what a fetch sends and reads', :every_host_local do
  let(:requests) { [] }
  let(:session) {
    simulated_session(->(env) {
      path = env['PATH_INFO']
      cors = {'access-control-allow-origin' => '*', 'access-control-allow-headers' => '*'}
      next [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!DOCTYPE html><p>page</p>']] if path == '/'
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if path == '/worker.js'
        postMessage([Object.hasOwn(self, 'fetch'), Object.hasOwn(WorkerGlobalScope.prototype, 'fetch'), typeof fetch]);
      JS

      requests << env.slice('REQUEST_METHOD', 'PATH_INFO', 'HTTP_X_TEXT', 'HTTP_SEC_FETCH_MODE', 'HTTP_SEC_FETCH_SITE', 'HTTP_SEC_FETCH_DEST', 'HTTP_AUTHORIZATION').merge('body' => env['rack.input']&.read)
      case path
      when '/misdirected' then [requests.size > 1 && env['QUERY_STRING'] == 'once' ? 200 : 421, cors, ["answer #{requests.size}"]]
      when '/hop'         then requests.size == 2 ? [302, cors.merge('location' => '/hop2'), []] : [421, cors, []]
      when '/hop2'        then [requests.size == 4 ? 200 : 421, cors, ["answer #{requests.size}"]]
      when '/both'        then [[421, 401, 200][requests.size - 1], cors.merge('www-authenticate' => 'Basic realm="r"'), ["answer #{requests.size}"]]
      when '/challenge'   then [401, cors.merge('www-authenticate' => 'Basic realm="r"'), ['who?']]
      when %r{\A/to/}     then [path[/\d+/].to_i, cors.merge('location' => '/landing'), []]
      when '/nul'         then [200, cors.merge('x-nul' => "a\0b"), ['x']]
      when '/short'       then [200, cors.merge('content-length' => '10'), ['1234']]
      else [200, cors, ['landed']]
      end
    }).tap {|s| s.visit 'https://www.example.com/' }
  }

  def run(expression)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const stream = (...texts) => new ReadableStream({start(c) { for (const t of texts) c.enqueue(new TextEncoder().encode(t)); c.close(); }});
      const streamed = (url) => fetch(url, {method: 'POST', body: stream('a', 'b'), duplex: 'half'});
      const told = (p) => p.then((r) => r.text().then((t) => `${r.status} ${t}`), (e) => e.name);
      Promise.resolve(#{expression}).then(done, (e) => done(String(e)));
    JS
  end

  it 'is each code point of a header value as a byte' do
    run "told(fetch('/x', {headers: {'X-Text': 'caf\\u00e9'}}))"
    expect(requests[0]['HTTP_X_TEXT'].b).to eq("caf\xE9".b)
  end

  it 'goes once more where the server said it is none for it' do
    expect(run("told(fetch('/misdirected?once', {method: 'POST', body: 'b'}))")).to eq('200 answer 2')
    expect(requests.map {|r| r['body'] }).to eq(%w[b b])
    requests.clear
    expect(run("told(fetch('/misdirected'))")).to eq('421 answer 2')
    requests.clear
    # (…but for a body that is a stream's)
    expect(run("told(streamed('/misdirected'))")).to eq('421 answer 1')
  end

  it 'goes once more at each hop of its redirects' do
    expect(run("told(fetch('/hop'))")).to eq('200 answer 4')
  end

  it 'goes once more for each of a 421 and a challenge' do
    expect(run("new Promise((r) => { const x = new XMLHttpRequest(); x.open('GET', '/both', true, 'u', 'p'); x.onload = () => r(x.status + ' ' + x.responseText); x.send(); })")).to eq('200 answer 3')
    expect(requests.map {|r| r['HTTP_AUTHORIZATION'] }).to eq([nil, nil, 'Basic dTpw'])
  end

  it 'is a network error where a body that is a stream would have to be sent again' do
    expect([301, 302, 307, 308].map {|status| run("told(streamed('/to/#{status}'))") }).to eq(['TypeError'] * 4)
    expect(run("told(streamed('/to/303'))")).to eq('200 landed')
    expect(run("told(streamed('/challenge'))")).to eq('TypeError')
    expect(run("told(fetch('/challenge', {method: 'POST', body: 'b'}))")).to eq('401 who?')
    expect(run("told(fetch('/to/307', {method: 'POST', body: 'b'}))")).to eq('200 landed')
  end

  it 'has its Fetch Metadata in its CORS-preflight too' do
    run "told(fetch('https://api.example.com/x', {headers: {'X-Text': 'a'}}))"
    metadata = requests.map {|r| r.values_at('REQUEST_METHOD', 'HTTP_SEC_FETCH_SITE', 'HTTP_SEC_FETCH_MODE', 'HTTP_SEC_FETCH_DEST') }
    expect(metadata).to eq([%w[OPTIONS same-site cors empty], %w[GET same-site cors empty]])
  end

  it 'is a network error where a header of its response has a NUL, one the page may not read too' do
    expect(run("told(fetch('/nul'))")).to eq('TypeError')
    expect(run("told(fetch('https://api.example.com/nul', {mode: 'no-cors'}))")).to eq('TypeError')
    expect(run("told(fetch('https://api.example.com/x', {mode: 'no-cors'}))")).to eq('0 ')
  end

  it 'has a body cut short fail after what came of it, its `closed` too' do
    expect(run(<<~JS)).to eq(['1234', 'TypeError', 'TypeError'])
      fetch('/short').then(async (r) => {
        const reader = r.body.getReader();
        const first  = await reader.read();
        const closed = await reader.closed.then(() => 'closed', (e) => e.name);
        return [new TextDecoder().decode(first.value), closed, await reader.read().then(() => 'read', (e) => e.name)];
      })
    JS
  end

  it 'reads a stream with no `then` of the page' do
    expect(run(<<~JS)).to eq('hello')
      (() => {
        const response = new Response(stream('hel', 'lo'));
        Object.prototype.then = function (resolve) { delete Object.prototype.then; resolve({done: false, value: new Uint8Array([33])}); };
        const text = response.text();
        delete Object.prototype.then;
        return text;
      })()
    JS
  end

  it 'is a member of the interface of a worker global' do
    expect(run("new Promise((r) => { new Worker('/worker.js').onmessage = (e) => r(e.data); })")).to eq([false, true, 'function'])
  end
end
