# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The author cascade, over shapes its matching has got wrong before.
RSpec.describe 'author cascade' do
  # A type selector matches an SVG element by its camelCase `localName` — asking for a lowercased `foreignobject` found
  # no rule, so none of them applied. Chrome-measured.
  it 'matches a camelCase SVG element by its type selector' do
    html = <<~HTML
      <!DOCTYPE html>
      <style>foreignObject { margin-left: 7px } svg > linearGradient { margin-top: 4px } clipPath:hover, clipPath { padding-left: 2px }</style>
      <svg id="s"></svg>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        for (const [n, id] of [['foreignObject', 'f'], ['linearGradient', 'g'], ['clipPath', 'c']]) {
          const e = document.createElementNS('http://www.w3.org/2000/svg', n);
          e.id = id;
          document.getElementById('s').appendChild(e);
        }
        const g = (id, p) => getComputedStyle(document.getElementById(id))[p];
        return [g('f', 'marginLeft'), g('g', 'marginTop'), g('c', 'paddingLeft')];
      })()
    JS
    expect(got).to eq(%w[7px 4px 2px])
  end

  # An element's inline declarations are part of its style however they are written: the style attribute and a CSSOM
  # `style` write alike, after the element was styled.
  it 'sees an inline style written after the element was styled' do
    html = '<!DOCTYPE html><style>.inl { width: 50px }</style><div class="inl" id="inl" style="width: 55px">i</div>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const el = document.getElementById('inl'), out = [];
        const w = () => out.push(getComputedStyle(el).width);
        w();
        el.style.width = '57px'; w();
        el.setAttribute('style', 'width: 58px !important'); w();
        el.removeAttribute('style'); w();
        return out;
      })()
    JS
    expect(got).to eq(%w[55px 57px 58px 50px])
  end

  # A sheet added after the ones the rules were built from is added to them, not built with them again: its rules come
  # after theirs, its layers after theirs except a layer they named, its keyframes replace theirs — and a sheet taken
  # out, or one put before them, builds them all again.
  it 'cascades a sheet added after the others as if built with them' do
    html = <<~HTML
      <!DOCTYPE html>
      <style>@layer base, top; @layer top { #t { width: 10px } } @layer base { #t { width: 20px; height: 1px } } @keyframes k { from { left: 1px } to { left: 1px } }</style>
      <div id="t" style="animation: k 100s paused"></div>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const t = document.getElementById('t'), out = [];
        const read = () => { const c = getComputedStyle(t); out.push([c.width, c.height, c.left].join(' ')); };
        const add = (css, before) => {
          const st = document.createElement('style');
          st.textContent = css;
          before ? document.head.insertBefore(st, document.head.firstChild) : document.head.appendChild(st);
          return st;
        };
        read();
        const a = add('@layer base { #t { width: 30px } } @layer extra { #t { height: 2px } }');
        read();
        const b = add('#t { height: 3px } @keyframes k { from { left: 4px } to { left: 4px } }');
        read();
        b.remove();
        read();
        add('#t { width: 50px }', true);
        read();
        a.remove();
        read();
        return out;
      })()
    JS
    expect(got).to eq(['10px 1px 1px', '10px 2px 1px', '10px 3px 4px', '10px 2px 1px', '50px 2px 1px', '50px 1px 1px'])
  end
end
