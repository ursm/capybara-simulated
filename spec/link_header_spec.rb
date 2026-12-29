# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# What the `Link` headers of a document's response have it obtain (HTML "process link headers", link_header.rs): a
# `rel=preload`'s resource, begun before the document's parse and kept for the first fetch that matches it, as a `<link
# rel=preload>`'s is — Rails sends one for each `stylesheet_link_tag` and `javascript_include_tag` of a page. The figures are
# Chrome 159's and Firefox 162's, measured 2026-12-30, but where a comment tells them apart.
RSpec.describe 'the Link headers of a document' do
  def session_of(headers, body = '<body>', requested = [])
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      next [200, {'content-type' => 'text/html', **headers}, ["<!doctype html><meta charset=utf-8>#{body}"]] if path == '/'

      requested << [path, env['QUERY_STRING']].reject(&:empty?).join('?')
      type = {'.js' => 'text/javascript', '.css' => 'text/css', '.png' => 'image/png'}.fetch(File.extname(path), 'text/plain')
      [200, {'content-type' => type, 'cache-control' => 'no-store'}, [path == '/a.js' ? 'window.ran = (window.ran || 0) + 1' : 'p { color: red }']]
    }).tap {|session| session.visit '/' }
  end
  def entries(session)
    session.evaluate_script("performance.getEntriesByType('resource').map((e) => e.name.split('/').pop() + ':' + e.initiatorType)")
  end

  it 'preload what the page takes, one request each' do
    requested = []
    link      = '</a.css>; rel=preload; as=style; nopush,</a.js>; rel=preload; as=script; nopush'
    session   = session_of({'link' => link}, '<link rel=stylesheet href=/a.css><script src=/a.js></script><p>p', requested)
    expect(session.evaluate_script("[window.ran, getComputedStyle(document.querySelector('p')).color]")).to eq([1, 'rgb(255, 0, 0)'])
    expect(requested).to eq(%w[/a.css /a.js])
    expect(entries(session)).to eq(%w[a.css:link a.js:link])
  end

  it 'preload what the page does not name, in a frame and a pop-up too' do
    requested = []
    session   = session_of({'link' => ['</b.js>; rel=preload; as=script']}, <<~HTML, requested)
      <body><script>
        if (window === top && !window.opener) {
          document.body.append(Object.assign(document.createElement('iframe'), {src: '/?frame'}));
          window.popup = window.open('/?popup');
        }
      </script>
    HTML
    expect(poll_until { requested.size == 3 }).to be true
    expect(requested.uniq).to eq(%w[/b.js])
    expect(session.evaluate_script('popup.performance.getEntriesByType("resource").length')).to eq(1)
  end

  # (…HTML ends at the first preload with no destination, where both engines go on; and has a modulepreload and a prefetch do
  # nothing, which both obtain. A style sheet's nothing: HTML and Chrome, Firefox fetching it)
  it 'obtain nothing of a link with no destination, another anchor, type or media, or of a style sheet' do
    links = [
      '</none.js>; rel=preload',
      '</bogus.js>; rel=preload; as=bogus',
      '</anchor.js>; rel=preload; as=script; anchor="/other"',
      '</type.js>; rel=preload; as=script; type="text/foo"',
      '</media.js>; rel=preload; as=script; media="(max-width: 1px)"',
      '</sheet.css>; rel=stylesheet',
      '</icon.png>; rel=icon',
      '</last.js>; REL="foo preload"; as=SCRIPT; type="text/javascript"; media="(min-width: 1px)"',
      '</prefetch.js>; rel=prefetch',
      '</module.js>; rel=modulepreload'
    ]
    requested = []
    session   = session_of({'link' => links}, '<body>', requested)
    expect(poll_until { entries(session).size == 3 }).to be true
    expect(requested.sort).to eq(%w[/last.js /module.js /prefetch.js])
  end

  it 'preload the image its imagesrcset selects' do
    requested = []
    link      = '</i.png?none>; rel=preload; as=image; imagesrcset="/i.png?200 200w, /i.png?400 400w, /i.png?800 800w"; imagesizes=400px'
    session_of({'link' => link}, '<body>', requested)
    expect(poll_until { requested.any? }).to be true
    expect(requested).to eq(%w[/i.png?400])
  end

  it 'preload nothing the document’s Content Security Policy blocks, one with its nonce aside' do
    requested = []
    links     = ['</no.js>; rel=preload; as=script', '</nonce.js>; rel=preload; as=script; nonce=abc']
    session   = session_of({'link' => links, 'content-security-policy' => "script-src 'nonce-abc'"}, '<body>', requested)
    expect(poll_until { entries(session).any? }).to be true
    expect(requested).to eq(%w[/nonce.js])
  end
end
