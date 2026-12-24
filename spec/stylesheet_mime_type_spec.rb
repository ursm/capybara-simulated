# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'

# A fetched style sheet is one only where it is served as `text/css` — HTML "process the linked resource" for
# `rel=stylesheet`, and CSS Cascade's `@import` — unless the document is in quirks mode and the sheet is same-origin,
# where the type is ignored. Applied whatever its type, a page whose `@import` a catch-all app answered with the page
# itself cascaded the page's HTML as 16,900 rules. Measured (a `text/plain` sheet): Chrome and Firefox apply neither in
# a standards-mode document and both in a quirks-mode one, and expose each as a sheet with no rules, which this follows —
# where the spec makes none (HTML "process the linked resource": "If success is true: Create a CSS style sheet"; CSSOM
# "fetch a CSS style sheet" returns before one): failed_sheet_spec.rb. The link's
# event is the spec's `error` and Firefox's; Chrome fires `load` for a sheet it refuses to apply, a Blink quirk. A sheet
# served with NO type both apply (as `application/x-unknown-content-type`, what a missing header is sniffed as). The
# check is the response's, whoever made it: a service worker's `new Response(text)` — `text/plain` — is refused as the
# network's would be (Chrome 159 and Firefox, measured 2026-12-21).
RSpec.describe 'a stylesheet served as something other than CSS' do
  include PollUntil

  def outcome(doctype:, type:, back: false)
    headers = type ? {'content-type' => type} : {}
    via = back ? 'http://other.test' : ''
    app = lambda {|env|
      case [env['SERVER_NAME'], env['PATH_INFO']]
      in ['other.test', path] then [302, {'location' => "http://www.example.com#{path}"}, []]
      in [_, '/x.css'] then [200, headers, ['p { display: none }']]
      in [_, '/i.css'] then [200, headers, ['q { display: none }']]
      else outcome_page(doctype, via)
      end
    }
    s = simulated_session(app)
    s.visit '/'
    read_outcome(s)
  end

  def outcome_page(doctype, via = '')
    [200, {'content-type' => 'text/html'}, ["#{doctype}<html><head><link rel=\"stylesheet\" href=\"#{via}/x.css\" " \
                                           "onload=\"window.L = 'load'\" onerror=\"window.L = 'error'\">" \
                                           "<style>@import url(#{via}/i.css);</style></head><body><p id=\"p\">x</p><q id=\"q\">y</q></body></html>"]]
  end

  def read_outcome(s)
    s.evaluate_script('new Promise((resolve) => setTimeout(resolve, 50))')
    s.evaluate_script(<<~JS)
      (() => {
        const rules = (sheet) => { if (!sheet) return null; try { return sheet.cssRules.length; } catch (e) { return e.name; } };
        return [window.L, getComputedStyle(document.getElementById('p')).display, getComputedStyle(document.getElementById('q')).display,
                rules(document.querySelector('link').sheet), rules(document.querySelector('style').sheet.cssRules[0].styleSheet)];
      })()
    JS
  end

  it 'applies one served as text/css, or as no type at all' do
    ['text/css; charset=utf-8', nil, 'application/x-unknown-content-type'].each do |type|
      expect(outcome(doctype: '<!DOCTYPE html>', type:)).to eq(['load', 'none', 'none', 1, 1]), type.inspect
    end
  end

  it 'applies none served as anything else in a standards-mode document, and makes an empty sheet of it' do
    expect(outcome(doctype: '<!DOCTYPE html>', type: 'text/plain')).to eq(['error', 'block', 'inline', 0, 0])
    expect(outcome(doctype: '<!DOCTYPE html>', type: 'text/html')).to eq(['error', 'block', 'inline', 0, 0])
  end

  it 'applies a same-origin one whatever its type in a quirks-mode document' do
    expect(outcome(doctype: '', type: 'text/plain')).to eq(['load', 'none', 'none', 1, 1])
  end

  # (…a CORS-same-origin one: one another origin's URL redirected back to the document's is no such response — HTML's
  # "the resource is CORS-same-origin", a no-cors response tainted by the hop — whatever its final URL says)
  # (…the other origin served in-process)
  it 'applies none another origin redirected to it, in a quirks-mode document', :every_host_local do
    expect(outcome(doctype: '', type: 'text/plain', back: true)).to eq(['error', 'block', 'inline', 'SecurityError', 'SecurityError'])
  end

  # (…the sheets answered by a service worker the page registered, its answer typed by `headers` — a string body with no
  # Content-Type is `text/plain;charset=UTF-8`, a byte body none — or, `opaque`, the opaque response of a no-cors fetch of
  # another origin's, served with `headers`)
  def outcome_from_worker(doctype:, headers:, bytes: false, opaque: false)
    answer = if opaque
               "fetch('http://other.test' + path, { mode: 'no-cors' })"
             else
               "new Response(#{bytes ? 'new TextEncoder().encode(text)' : 'text'}, { headers: #{headers.to_json} })"
             end
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => {
        const path = new URL(e.request.url).pathname;
        if (!path.endsWith('.css') || e.request.url.startsWith('http://other.test')) return;
        const text = path === '/x.css' ? 'p { display: none }' : 'q { display: none }';
        e.respondWith(#{answer});
      });
    JS
    register = '<!DOCTYPE html><meta charset=utf-8><body><script>navigator.serviceWorker.register("/sw.js");</script>'
    app = lambda {|env|
      case [env['SERVER_NAME'], env['PATH_INFO']]
      in ['other.test', '/x.css'] then [200, headers, ['p { display: none }']]
      in ['other.test', '/i.css'] then [200, headers, ['q { display: none }']]
      in [_, '/sw.js'] then [200, {'content-type' => 'text/javascript'}, [worker]]
      in [_, '/'] then [200, {'content-type' => 'text/html'}, [register]]
      in [_, '/page'] then outcome_page(doctype)
      else [404, {}, []]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.visit '/page'
    read_outcome(s)
  end

  it "judges a service worker's answer by its type as the network's" do
    standards = '<!DOCTYPE html>'
    expect(outcome_from_worker(doctype: standards, headers: {})).to eq(['error', 'block', 'inline', 0, 0])
    expect(outcome_from_worker(doctype: standards, headers: {'Content-Type' => 'text/html'})).to eq(['error', 'block', 'inline', 0, 0])
    expect(outcome_from_worker(doctype: standards, headers: {'Content-Type' => 'text/css'})).to eq(['load', 'none', 'none', 1, 1])
    expect(outcome_from_worker(doctype: standards, headers: {}, bytes: true)).to eq(['load', 'none', 'none', 1, 1])
    expect(outcome_from_worker(doctype: '', headers: {})).to eq(['load', 'none', 'none', 1, 1])
  end

  # (…an opaque one by the type of the response it hides, and its `nosniff`, as the network's: neither is any header of
  # the filtered response the worker hands over; a `text/css` one is applied, cross-origin as it is, its rules hidden)
  # (…the other origin the app's to answer)
  it "judges a service worker's opaque answer by the response it hides", :app_answers_every_host do
    standards = '<!DOCTYPE html>'
    expect(outcome_from_worker(doctype: standards, headers: {'content-type' => 'text/html'}, opaque: true)).to eq(['error', 'block', 'inline', 'SecurityError', 'SecurityError'])
    expect(outcome_from_worker(doctype: '', headers: {'content-type' => 'text/html'}, opaque: true)).to eq(['error', 'block', 'inline', 'SecurityError', 'SecurityError'])
    expect(outcome_from_worker(doctype: standards, headers: {'x-content-type-options' => 'nosniff'}, opaque: true)).to eq(['error', 'block', 'inline', 'SecurityError', 'SecurityError'])
    expect(outcome_from_worker(doctype: standards, headers: {'content-type' => 'text/css'}, opaque: true)).to eq(['load', 'none', 'none', 'SecurityError', 'SecurityError'])
  end
end
