# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# Fetch `Response` value-type semantics: a disturbed/locked stream body is rejected at
# construction, `Response.json` throws on a non-encodable value, and a network-fetched
# response's headers are immutable.
RSpec.describe 'Fetch Response semantics' do
  let(:app) {
    Rack::Builder.new {
      run lambda {|env|
        case Rack::Request.new(env).path_info
        when '/'       then [200, {'content-type' => 'text/html'}, ['<html><body>hi</body></html>']]
        when '/data'   then [200, {'content-type' => 'application/json'}, ['{"ok":true}']]
        when '/cookie' then [200, {'content-type' => 'text/plain', 'set-cookie' => 'a=1', 'x-kept' => '1'}, ['c']]
        else                [404, {'content-type' => 'text/plain'}, ['nope']]
        end
      }
    }.to_app
  }

  before { Capybara.app = app }

  it 'rejects a disturbed or locked ReadableStream body, and Response.json rejects non-encodable data' do
    session = simulated_session(app)
    session.visit '/'
    out = session.evaluate_script(<<~JS)
      (() => {
        const err = (fn) => { try { fn(); return 'no-throw'; } catch (e) { return e.name; } };
        const locked = new ReadableStream({start(c) { c.enqueue(new Uint8Array([1])); c.close(); }});
        locked.getReader();                                   // lock it
        return JSON.stringify({
          lockedStream: err(() => new Response(locked)),      // TypeError
          okStream:     err(() => new Response(new ReadableStream({start(c) { c.close(); }}))), // no-throw
          jsonSymbol:   err(() => Response.json(Symbol('x'))), // TypeError (not encodable)
          jsonObject:   err(() => Response.json({a: 1})),      // no-throw
        });
      })()
    JS
    r = JSON.parse(out)
    expect(r['lockedStream']).to eq('TypeError')
    expect(r['okStream']).to eq('no-throw')
    expect(r['jsonSymbol']).to eq('TypeError')
    expect(r['jsonObject']).to eq('no-throw')
  end

  # (Streams "read-loop": "if chunk is not a Uint8Array object, call failureSteps with a TypeError" — an ArrayBuffer or
  # another view included, as Chrome 159 and Firefox 162 have it, a Uint8Array of any realm's read)
  it 'reads a stream body of Uint8Array chunks alone' do
    session = simulated_session(->(_e) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><iframe></iframe>']] })
    session.visit '/'
    out = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const buffer = () => new Uint8Array([1, 2, 3]).buffer;
      const chunks = {
        arrayBuffer: buffer(),
        dataView:    new DataView(buffer()),
        clamped:     new Uint8ClampedArray(3),
        int8:        new Int8Array(3),
        string:      'abc',
        own:         new Uint8Array(buffer()),
        frames:      new frames[0].Uint8Array(3)
      };
      const response = (chunk) => new Response(new ReadableStream({start(c) { c.enqueue(chunk); c.close(); }}));
      const read = (r) => r.arrayBuffer().then((b) => b.byteLength, (e) => e.name);
      Promise.all(Object.entries(chunks).map(async ([name, chunk]) => [name, await read(response(chunk)), await read(response(chunk).clone())]))
        .then((all) => done(Object.fromEntries(all.map(([name, ...got]) => [name, got]))));
    JS
    expect(out).to eq(
      'arrayBuffer' => %w[TypeError TypeError],
      'dataView'    => %w[TypeError TypeError],
      'clamped'     => %w[TypeError TypeError],
      'int8'        => %w[TypeError TypeError],
      'string'      => %w[TypeError TypeError],
      'own'         => [3, 3],
      'frames'      => [3, 3]
    )
  end

  # (…each chunk's bytes as they are read — Streams' read loop appends them then — by a source that writes its one buffer
  # over for the next, or transfers it: Chrome 159)
  it "takes a chunk's bytes as it reads it" do
    session = simulated_session(->(env) {
      env['PATH_INFO'] == '/echo' ? [200, {'content-type' => 'text/plain'}, [env['rack.input'].read]] : [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8>']]
    })
    session.visit '/'
    out = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const stream = (taken) => {
        const chunk = new Uint8Array(2);
        let n = 0;
        return new ReadableStream({pull(c) {
          if (n === 3) { if (taken) structuredClone(chunk.buffer, {transfer: [chunk.buffer]}); return c.close(); }
          if (taken && n > 0) { n = 3; return this.pull(c); }
          chunk.fill(97 + n++);
          c.enqueue(chunk);
        }}, {highWaterMark: 0});
      };
      (async () => {
        const read = async (taken) => {
          const response = new Response(stream(taken)), clone = response.clone();
          return [
            ...await Promise.all([response.text(), clone.text()]),
            await new Response(stream(taken)).text(), await (await new Response(stream(taken)).blob()).text(),
            await (await fetch('/echo', {method: 'POST', body: stream(taken), duplex: 'half'})).text()
          ];
        };
        done([await read(false), await read(true)]);
      })().catch((e) => done(String(e)));
    JS
    expect(out).to eq([['aabbcc'] * 5, ['aa'] * 5])
  end

  # Fetch "clone a body": a stream teed, the clone's chunks structured clones — one that cannot be errors both, and cancels
  # the source with why (Streams "ReadableStreamDefaultTee") — and a byte stream's branches byte streams.
  it 'tees its body for a clone' do
    session = simulated_session(app)
    session.visit '/'
    out = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const name = (e) => e.name, next = async (r) => (await r.body.getReader().read()).value;
      (async () => {
        const chunk = {a: 1}, log = [];
        const objects = new Response(new ReadableStream({start(c) { c.enqueue(chunk); c.close(); }})), copies = objects.clone();
        const copy = await next(copies);
        log.push(await next(objects) === chunk, copy !== chunk && copy.a);
        let canceled;
        const bad = new Response(new ReadableStream({start(c) { c.enqueue(() => 1); }, cancel(e) { canceled = e.name; }})), badClone = bad.clone();
        log.push(await next(bad).catch(name), await next(badClone).catch(name), canceled);
        let reasons;
        const both = new Response(new ReadableStream({cancel(r) { reasons = r; }})), other = both.clone();
        await Promise.all([both.body.cancel('x'), other.body.cancel('y')]);
        log.push(reasons);
        const bytes = new Response('abc');
        bytes.body;
        const {value} = await bytes.clone().body.getReader({mode: 'byob'}).read(new Uint8Array(2));
        log.push([...value]);
        done(log);
      })().catch((e) => done(String(e)));
    JS
    expect(out).to eq([true, 1, 'DataCloneError', 'DataCloneError', 'DataCloneError', %w[x y], [97, 98]])
  end

  it 'makes a fetched response header list immutable but a constructed one mutable' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script <<~JS
      const err = (fn) => { try { fn(); return 'no-throw'; } catch (e) { return e.name; } };
      // A constructed Response has the mutable 'response' guard.
      const built = new Response('body');
      const builtMutable = err(() => built.headers.append('x-added', 'v'));
      fetch('/data').then(res => {
        globalThis.__r = JSON.stringify({
          builtMutable,
          builtHas:     built.headers.get('x-added'),
          fetchedThrew: err(() => res.headers.append('x-added', 'v')),   // TypeError (immutable)
          fetchedHas:   res.headers.get('x-added'),                      // null
        });
      });
    JS
    # The fetch resolves on a later tick; wait for the OBSERVABLE, not the clock —
    # a fixed sleep turns a slow CI worker into a `JSON::ParserError` on nil.
    r = JSON.parse(poll_until { session.evaluate_script('globalThis.__r') })
    expect(r['builtMutable']).to eq('no-throw')
    expect(r['builtHas']).to eq('v')
    expect(r['fetchedThrew']).to eq('TypeError')
    expect(r['fetchedHas']).to be_nil
  end

  # A fetched response is a filtered one — its cookies (`Set-Cookie`, a forbidden response-header name) never script's to
  # read, as XHR's are not — set all the same.
  it "hides a fetched response's cookies, which it sets" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("fetch('/cookie').then((r) => { globalThis.__r = [r.headers.get('set-cookie'), r.headers.get('x-kept'), document.cookie]; })")
    expect(poll_until { session.evaluate_script('globalThis.__r') }).to eq([nil, '1', 'a=1'])
  end

  # A Response or Request another realm made is cloned in ITS realm, whichever realm's `clone` is called (Fetch "clone":
  # "in this's relevant realm"): Chrome's clone of a frame's Response by the top page's method is the frame's.
  it 'clones another realm’s Response and Request into that realm' do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const f = document.body.appendChild(document.createElement('iframe'));
        const W = f.contentWindow;
        const response = Response.prototype.clone.call(new W.Response('x'));
        const request = Request.prototype.clone.call(new W.Request('/x'));
        return [Object.getPrototypeOf(response) === W.Response.prototype, Object.getPrototypeOf(request) === W.Request.prototype];
      })()
    JS
    expect(got).to eq([true, true])
  end

  # …but what refuses the method is the calling realm's: Web IDL makes its exception, and the promise its refusal rejects,
  # in the current realm — the success promise the frame's (Chrome and Firefox).
  it 'refuses another realm’s used body in the calling realm' do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const f = document.body.appendChild(document.createElement('iframe'));
        const W = f.contentWindow;
        const used = new W.Response('x');
        used.body.getReader();
        let cloneError;
        try { Response.prototype.clone.call(used); } catch (e) { cloneError = e; }
        const rejected = Response.prototype.text.call(used);
        rejected.catch(() => {});
        const read = Response.prototype.text.call(new W.Response('y'));
        return [cloneError instanceof TypeError, rejected instanceof Promise, read instanceof W.Promise];
      })()
    JS
    expect(got).to eq([true, true, true])
  end

  # (Streams ReadableStreamDefaultTee: "Upon rejection of reader.[[closedPromise]]", both branches error — with the
  # chunks they have queued; Chrome and Firefox)
  it "errors a clone's body and its original's as their source errors" do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], wait = () => new Promise((r) => setTimeout(r, 10));
      (async () => {
        let source;
        const response = new Response(new ReadableStream({start(c) { source = c; c.enqueue(new Uint8Array([97])); }}));
        const clone = response.clone();
        await wait();
        source.error(new Error('boom'));
        await wait();
        const first = (r) => r.body.getReader().read().then(() => 'chunk', (e) => e.message);
        done([await first(response), await first(clone)]);
      })();
    JS
    expect(got).to eq(%w[boom boom])
  end

  # (…the source's own `cancel` throwing as a chunk that cannot be cloned errors the two: Firefox reports none)
  it "leaves no rejection of a clone's unhandled" do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], unhandled = [];
      addEventListener('unhandledrejection', (e) => { unhandled.push(String(e.reason)); e.preventDefault(); });
      (async () => {
        const response = new Response(new ReadableStream({start(c) { c.enqueue(() => 1); }, cancel() { throw new Error('cancelled'); }}));
        const clone = response.clone();
        const outcomes = await Promise.allSettled([response.text(), clone.text()]);
        await new Promise((r) => setTimeout(r, 50));
        done([outcomes.map((o) => o.status), unhandled]);
      })();
    JS
    expect(got).to eq([%w[rejected rejected], []])
  end

  # Fetch: "return a Blob whose contents are bytes and whose type attribute is the result of get the MIME type with this", a
  # parameter's value as it is written; Chrome 159 and Firefox 162 both have it in lower case (measured 2026-12-30).
  it "gives a response's blob its MIME type in lower case, its parameters' values too" do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const type = async (value) => (await new Response('x', {headers: {'content-type': value}}).blob()).type;
      Promise.all([type('TEXT/plain;Charset=UTF-8'), type('text/plain;x="A B"')]).then(arguments[0]);
    JS
    expect(got).to eq(['text/plain;charset=utf-8', 'text/plain;x="a b"'])
  end
end
