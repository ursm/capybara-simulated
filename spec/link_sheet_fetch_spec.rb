# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A `<link rel=stylesheet>`'s fetch is begun as the link is connected, in parallel (HTML "fetch and process the linked
# resource"), its server's time counted as the request is made — the cascade joining that fetch — and its load task
# queued that much later on the virtual clock (sheet_fetch.rs `fetch_begin`), which the document's load waits for;
# its document's abort cancels it, a network error.
RSpec.describe "a link's style sheet fetch" do
  def log_of(head, wait: 600)
    app = ->(env) {
      case env['PATH_INFO']
      when '/b.js'
        sleep 0.05
        [200, {'content-type' => 'text/javascript'}, ['R.push("b")']]
      when '/s.css', '/i.css'
        sleep 0.2
        [200, {'content-type' => 'text/css'}, ['p { color: red }']]
      when '/a.js' then [200, {'content-type' => 'text/javascript'}, ['R.push("a")']]
      when '/imp.css' then [200, {'content-type' => 'text/css'}, ['@import url(/i.css);']]
      when '/imp2.css' then [200, {'content-type' => 'text/css'}, ['@import url(/imp.css);']]
      else [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><title>t</title><script>window.R = []; addEventListener('DOMContentLoaded', () => R.push('dcl')); addEventListener('load', () => R.push('load'))</script>#{head}"]]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    s.evaluate_async_script("const done = arguments[0]; setTimeout(() => done(R.join(' ')), #{wait})")
  end

  # (…Chrome and Firefox `t0 b.js-ran inl dcl css load`, rv-end-probe `a08_sheet_during`: a sheet a timer inserts as the
  # parser waits on a script loads once its server's time is up, after the script, whose server took less)
  it 'loads a sheet inserted as the parser waits once its server has answered, after a script that answered first' do
    head = '<script>setTimeout(() => { const l = document.createElement("link"); l.rel = "stylesheet"; l.href = "/s.css"; ' \
           'l.onload = () => R.push("css"); document.head.append(l); R.push("t0") })</script><script src="/b.js"></script><script>R.push("inl")</script>'
    expect(log_of(head)).to eq('t0 b inl dcl css load')
  end

  # (…Chrome and Firefox `stopped csserr`, rv-r13-probe `s4_stopwait` — DOMContentLoaded before it as in Firefox, HTML's
  # "the end" waiting for no style sheet where no deferred script is left; Chrome holds it back for the sheet)
  it "fires `error` at a sheet whose fetch a `stop()` cancelled" do
    head = '<script>setTimeout(() => { stop(); R.push("stopped") }, 50)</script>' \
           '<link rel=stylesheet href="/s.css" onload="R.push(\'css\')" onerror="R.push(\'csserr\')">'
    expect(log_of(head)).to eq('dcl stopped csserr')
  end

  # (…and an `@import`'s, a `<style>`'s or a linked sheet's: its owner's `load` once its server has answered — Chrome and
  # Firefox `t0 b.js-ran inl dcl css load`, csim-bench theend5 `t6_timer_import`, `t6_timer_linkimport`)
  ['<style>@import url(/i.css);</style>', '<link rel=stylesheet href="/imp.css">'].each do |sheet|
    it "loads #{sheet} inserted as the parser waits once its import's server has answered" do
      insert = "const t = document.createElement('template'); t.innerHTML = #{sheet.inspect}; const s = t.content.firstChild; " \
               's.onload = () => R.push("css"); document.head.append(s); R.push("t0")'
      head = "<script>setTimeout(() => { #{insert} })</script><script src=\"/b.js\"></script><script>R.push(\"inl\")</script>"
      expect(log_of(head)).to eq('t0 b inl dcl css load')
    end
  end

  # (…the whole tree: an `@import` of an `@import` fetched in parallel too, the event loop running on as it comes in —
  # Chrome `t0 t100 t150 css` with the sheet ~205 ms after it was inserted, csim-bench theend5 `t7_nestedts`)
  it "loads a sheet once its `@import`s' own imports are in, its timers running meanwhile" do
    head = '<script>setTimeout(() => { const at = performance.now(); const l = document.createElement("link"); l.rel = "stylesheet"; ' \
           'l.href = "/imp2.css"; l.onload = () => R.push(`css:${performance.now() - at >= 200}`); document.head.append(l); ' \
           'setTimeout(() => R.push(`t100:${performance.now() - at < 150}`), 100) })</script>'
    expect(log_of(head)).to eq('dcl load t100:true css:true')
  end

  # (…and one the cascade reads first — a `<style>`'s that applies to no medium — whose server's time is its `load`'s to
  # wait out, none of the parser's: Chrome and Firefox `inl dcl a.js-ran t50 st load`, rv-r13-probe `s5_stylemedia`)
  it "keeps the parser going while an `@import` of a `<style>` for another medium is fetched" do
    head = '<style media=print onload="R.push(\'st\')">@import url(/i.css);</style><script async src="/a.js"></script>' \
           '<script>R.push("inl")</script><script>setTimeout(() => R.push("t50"), 50)</script>'
    expect(log_of(head)).to eq('inl dcl a t50 st load')
  end

  # (…a parsed `<style>` blocks the scripts after it where its sheet, made as the parser builds it, has an `@import` — what
  # the style engine's parse takes for one, an escaped one too, after `@charset` / `@layer` statements; and none in a
  # comment, after a style rule (CSS Cascade §2) or with no URL, its own load the next task's. Firefox 157 has each of
  # these orders; Chrome 154 runs the inline script before an importing `<style>`'s sheet — `inl st dcl load` — where HTML
  # makes the script wait for a script-blocking style sheet, a `<style>` with critical subresources among them.)
  {
    '@\\69mport url(/i.css);'             => 'st inl dcl load',
    '@layer a; @import url(/i.css);'      => 'st inl dcl load',
    '/* @import url(/i.css); */ p { }'    => 'inl dcl st load',
    'p { } @import url(/i.css);'          => 'inl dcl st load',
    '@import;'                            => 'inl dcl st load'
  }.each do |css, log|
    it "blocks the parser's scripts behind <style>#{css}</style> as its sheet imports" do
      head = "<style onload=\"R.push('st')\">#{css}</style><script>R.push('inl')</script>"
      expect(log_of(head)).to eq(log)
    end
  end
  # (…an SVG `<style>` as an HTML one: Chrome and Firefox both run the script with the sheet in, 2026-12-14 — its `load` a
  # listener hears in Firefox alone, and neither runs its `onload` attribute, an event handler of every SVG element's)
  it "blocks the parser's scripts behind an SVG <style> whose sheet imports" do
    head = "<svg><style onload=\"R.push('st')\">@import url(/i.css);</style></svg><script>R.push('inl')</script>"
    expect(log_of(head)).to eq('st inl dcl load')
  end
  # (…a link of both types processed as each: its modulepreload's — a style sheet's URL no module, its `error` — and its
  # style sheet's, applied, the document's load waiting for it; headless Chrome `err load`, the sheet red)
  it 'loads the style sheet of a link that is a modulepreload too' do
    head = '<link id=l rel="stylesheet modulepreload" href="/s.css" onload="R.push(\'css\')" onerror="R.push(\'err\')">' \
           '<p>x</p><script>addEventListener("load", () => R.push(getComputedStyle(document.querySelector("p")).color, !!l.sheet))</script>'
    expect(log_of(head)).to eq('err css dcl load rgb(255, 0, 0) true')
  end
end
