# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An XML document's load: its tree built script by script, each script at its end tag, past the style sheets that block
# it, as an HTML document's — what follows it not there yet, what comes before it connected. Every log is Chrome's 159 and
# Firefox's 162, but where it says otherwise.
RSpec.describe "an XML document's scripts" do
  let(:session) {
    simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/page'     then [200, {'content-type' => page_type}, [page]]
      when '/late.css' then sleep(0.1) && [200, {'content-type' => 'text/css'}, [':root { color: rgb(1, 2, 3) }']]
      when '/log.js'   then [200, {'content-type' => 'text/javascript'}, ["log('#{env['QUERY_STRING']}')"]]
      else [404, {'content-type' => 'text/plain'}, ['']]
      end
    })
  }
  let(:recorder) { <<~JS }
    window.L = [];
    window.log = (...what) => L.push(what.join(' ') + (document.getElementById('end') ? '+' : ''));
  JS
  let(:head) { %(<?xml version="1.0"?>\n<html xmlns="http://www.w3.org/1999/xhtml"><head><script><![CDATA[#{recorder.tr("\n", ' ')}]]></script>) }
  attr_reader :page

  def page_type = @page_type || 'application/xhtml+xml'

  def load_page(page)
    @page = page
    session.visit '/page'
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 100))')
    session.evaluate_script('L')
  end

  def log_of(body, in_head = '')
    load_page(%(#{head}#{in_head}</head><body>\n#{body}\n<div id="end"/></body></html>))
  end

  it 'run each at its end tag, what follows it yet to come' do
    expect(log_of(<<~XML)).to eq(['loading 2 false', 'micro', 'self-closed', 'module+', 'deferred+'])
      <script>log(document.readyState, document.scripts.length, !!document.getElementById('after')); Promise.resolve().then(() => log('micro'))</script>
      <p id="after"/>
      <script type="module">log('module')</script>
      <script defer="" src="/log.js?deferred"/>
      <script src="/log.js?self-closed"/>
    XML
  end

  it 'wait for the style sheets that block them' do
    color = '<script>log(getComputedStyle(document.documentElement).color)</script>'
    expect(log_of(color, '<link rel="stylesheet" href="/late.css"/>')).to eq(['rgb(1, 2, 3)'])
    expect(log_of(color, '<style>@import url(/late.css);</style>')).to eq(['rgb(1, 2, 3)'])
  end

  it 'run not at all where an earlier one took them out, and see what a removed element held' do
    expect(log_of(<<~XML)).to eq(['removed', 'false 1'])
      <div id="d"><script>document.getElementById('d').remove(); log('removed')</script><p id="q"/></div>
      <script>log(!!document.getElementById('q'), document.body.children.length)</script>
    XML
  end

  # (…Firefox connects the first one only once its child is in)
  it 'construct and connect custom elements as the parser comes to their start tags' do
    expect(log_of(<<~XML)).to eq(['made 0 false', 'b 1', 'in 0 false'])
      <script><![CDATA[customElements.define('x-a', class extends HTMLElement {
        static observedAttributes = ['b'];
        constructor() { super(); log('made', this.attributes.length, this.isConnected); }
        attributeChangedCallback(name, old, value) { log(name, value); }
        connectedCallback() { log('in', this.childNodes.length, !!document.getElementById('after')); }
      })]]></script>
      <x-a b="1"><i/></x-a><p id="after"/>
    XML
  end

  it "fire a frame's load before the parser goes on, and report errors at the document's lines" do
    log = log_of(<<~XML)
      <script>addEventListener('error', (e) => log(e.lineno))</script>
      <iframe onload="log('frame', !!document.getElementById('after'))"/><p id="after"/>
      <script>

      throw new Error('third line')</script>
    XML
    expect(log).to eq(['frame false', '7'])
  end

  it 'see each insertion recorded' do
    expect(log_of(<<~XML)).to eq(['body p', 'p #text', 'p b', 'body script', 'script #text', 'then', 'body #text+', 'body div+'])
      <script><![CDATA[new MutationObserver((records) => {
        for (const r of records) log(r.target.localName, [...r.addedNodes].map((n) => n.nodeName));
      }).observe(document, {childList: true, subtree: true});]]></script><p>a<b/></p><script>log('then')</script>
    XML
  end

  # (…the tree Firefox's, its `<parsererror>` in place of what was parsed: Chrome puts one into that)
  it 'run up to the first error of a document that is not well-formed' do
    log = load_page("#{head}</head><body><script>log('before')</script><p>a<b></p><script>log('after')</script></body></html>")
    expect(log).to eq(['before'])
    expect(session.evaluate_script('[document.childNodes.length, document.documentElement.localName]')).to eq([1, 'parsererror'])
  end

  it 'run in an SVG document, from their href too' do
    @page_type = 'image/svg+xml'
    log = load_page(<<~XML)
      <svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">
        <script><![CDATA[#{recorder}]]></script>
        <style>@import url(/late.css);</style>
        <script>log(getComputedStyle(document.documentElement).color, !!document.getElementById('g'))</script>
        <script href="/log.js?href"/><script xlink:href="/log.js?xlink"/><script>log('last')</script><g id="g"/>
      </svg>
    XML
    expect(log).to eq(['rgb(1, 2, 3) false', 'href', 'xlink', 'last'])
  end
end
