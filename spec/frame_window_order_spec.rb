# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'
require_relative 'support/garbage'
require_relative 'support/poll_until'

# `window[n]`, `window.length` and the window a name chooses among several of it, in the order the frames' navigables were
# made — over HTML on purpose, whose document-tree child navigables are "sorted in tree order" (navigables.rs
# `child_navigable_containers`). Every row what both Chrome 159 and Firefox 162 answer, measured 2026-12-24.
RSpec.describe "the order of a window's frames", engine_global: true do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] }).tap {|s| s.visit '/' } }

  abc = '<iframe name=a></iframe><iframe name=b></iframe><iframe name=c></iframe>'
  {
    'a frame inserted before the others'                => ["B.append(make('a'), make('b')); B.prepend(make('c'));", '', 'a,b,c'],
    'a frame inserted before the parsed ones'           => ["B.prepend(make('c'));", '<iframe name=a></iframe><iframe name=b></iframe>', 'a,b,c'],
    'a frame moved to the end'                          => ["B.append(at('a'));", abc, 'b,c,a'],
    'a frame moved to the front'                        => ["B.prepend(at('c'));", abc, 'a,b,c'],
    'a frame inserted where it is'                      => ["B.insertBefore(at('b'), at('b').nextSibling);", abc, 'a,c,b'],
    'a frame `moveBefore` moved, its navigable kept'    => ["B.moveBefore(at('a'), null);", abc, 'a,b,c'],
    # (…counted where it is now: Firefox keeps the list it had for as long as nothing else changes it, Chrome for good)
    'a frame `moveBefore` moved into a shadow tree'     => ["B.append(document.createElement('div')); B.lastChild.attachShadow({mode: 'open'}).moveBefore(at('b'), null);", abc, 'a,c'],
    'a frame removed, then inserted'                    => ["const b = at('b'); b.remove(); B.prepend(b);", abc, 'a,c,b'],
    'a fragment of two inserted before the other'       => ["const f = document.createDocumentFragment(); f.append(make('x'), make('y')); B.prepend(f);", '<iframe name=a></iframe>', 'a,x,y'],
    'an element of two moved'                           => ["B.append(document.querySelector('div'));", '<div><iframe name=a></iframe><iframe name=b></iframe></div><iframe name=c></iframe>', 'c,a,b'],
    'two set as markup before the other'                => ["B.prepend(document.createElement('div')); B.firstChild.innerHTML = '<iframe name=x></iframe><iframe name=y></iframe>';", '<iframe name=a></iframe>', 'a,x,y'],
    'one in a shadow tree, which is none of its frames' => ["B.prepend(document.createElement('div')); B.firstChild.attachShadow({mode: 'open'}).append(make('s')); B.append(make('z'));", '<iframe name=a></iframe>', 'a,z']
  }.each do |shape, (script, body, order)|
    it "is the one they were made in: #{shape}" do
      session.execute_script(<<~JS, body)
        const B = document.body, at = (name) => document.querySelector(`[name=${name}]`);
        const make = (name) => Object.assign(document.createElement('iframe'), {name});
        B.innerHTML = arguments[0];
        #{script}
      JS
      expect(session.evaluate_script('Array.from({length}, (_, i) => window[i].name).join()')).to eq(order)
    end
  end

  # (…made as its resource's document is, not as it was inserted)
  it "is an `<object>`'s place too" do
    session.execute_script(<<~JS)
      const make = (tag, props) => document.body.insertBefore(Object.assign(document.createElement(tag), props), document.body.firstChild);
      make('iframe', {name: 'a'});
      window.loaded = false;
      make('object', {id: 'o', type: 'text/html', data: '/object', onload: () => { loaded = true; }});
      make('iframe', {name: 'z'});
    JS
    poll_until { session.evaluate_script('loaded') }
    expect(session.evaluate_script('Array.from({length}, (_, i) => window[i].frameElement.id || window[i].name)')).to eq(%w[a z o])
  end

  # (…the named access and `open(url, name)` alike)
  it 'chooses the first made of a name' do
    session.execute_script(<<~JS)
      const make = (id) => Object.assign(document.createElement('iframe'), {id, name: 'dup'});
      document.body.append(make('first'));
      document.body.prepend(make('second'));
      window.chosen = () => [window.dup, window.frames['dup'], open('', 'dup')].map((w) => w.frameElement.id);
    JS
    expect(session.evaluate_script('chosen()')).to eq(%w[first first first])
    session.execute_script("document.body.append(document.getElementById('first'))")
    expect(session.evaluate_script('chosen()')).to eq(%w[second second second])
  end

  # (…the window's own: enumerable and read-only, first among its keys, as Chrome 159 and Firefox 162 have them)
  it "has them as the window's own properties" do
    session.execute_script(<<~JS)
      window.own = () => Object.keys(window).filter((k) => /^\\d+$/.test(k)).join();
      window.add = () => document.body.appendChild(document.createElement('iframe'));
    JS
    expect(session.evaluate_script(<<~JS)).to eq(['', false, '0,1', [true, false], [true, true, false, true], '0', true, 1, '0,1', 'TypeError', '', nil])
      (() => {
        const out = [own(), '0' in window], a = add(), b = add();
        const d = Object.getOwnPropertyDescriptor(window, '0');
        out.push(own(), ['1' in window, '2' in window], [d.value === a.contentWindow, d.enumerable, d.writable, d.configurable]);
        a.remove();
        out.push(own(), window[0] === b.contentWindow);
        window[0] = 5;
        out.push(window.length);
        document.body.prepend(a);
        out.push(own());
        out.push((() => { 'use strict'; try { window[0] = 1; return 'none'; } catch (e) { return e.name; } })());
        document.body.innerHTML = '';
        out.push(own(), window[0] ?? null);
        return out;
      })()
    JS
  end

  # (…a bounded gap, window_indices.rs: a WindowProxy refuses all three, as Chrome's and Firefox's does)
  it 'has its indices written again as a frame comes or goes, whatever a script did to them' do
    expect(session.evaluate_script(<<~JS)).to eq([[true, nil, 1], [[true, true], '0,1'], [5, 5], [[true, true, true], '0,1,2'], [[true], '0']])
      (() => {
        const add = () => document.body.appendChild(document.createElement('iframe')), a = add();
        const frames = () => [Array.from(document.querySelectorAll('iframe'), (f, i) => window[i] === f.contentWindow),
                              Object.keys(window).filter((k) => /^\\d+$/.test(k)).join()];
        const out = [[delete window[0], window[0] ?? null, window.length]], b = add();
        out.push(frames());
        Object.defineProperty(window, 0, {value: 5, configurable: true});
        window[2] = 5;
        out.push([window[0], window[2]]);
        const c = add();
        out.push(frames());
        delete window[0];
        b.remove();
        c.remove();
        return [...out, frames()];
      })()
    JS
  end

  # (…`preventExtensions` goes through here, which a WindowProxy refuses: a bounded gap, window_indices.rs)
  it 'takes a frame whatever a script did to the window' do
    expect(session.evaluate_script(<<~JS)).to eq(['none', 1])
      (() => {
        Object.preventExtensions(window);
        try { document.body.insertAdjacentHTML('beforeend', '<iframe></iframe>'); } catch (e) { return [e.name, window.length]; }
        return ['none', window.length];
      })()
    JS
  end

  it "has a frame's own frames as its, and none after its document is replaced" do
    session.execute_script("document.body.innerHTML = '<iframe srcdoc=\"<iframe></iframe><iframe></iframe><script>seen = Object.keys(self).slice(0, 2).join()</script>\"></iframe>'")
    poll_until { session.evaluate_script('window[0].seen') }
    expect(session.evaluate_script('[window[0].seen, Object.keys(window[0]).slice(0, 2).join()]')).to eq(%w[0,1 0,1])
    session.execute_script('document.open(); document.write("<p>none</p>"); document.close();')
    expect(session.evaluate_script("['0' in window, Object.keys(window)[0] === '0']")).to eq([false, false])
    session.execute_script("document.body.innerHTML = '<iframe></iframe>'")
    session.visit '/'
    expect(session.evaluate_script("'0' in window")).to be(false)
  end

  it "keeps no frame's window alive by its own properties" do
    session.execute_script(<<~JS)
      const f = document.body.appendChild(document.createElement('iframe'));
      window.held = new WeakRef(f.contentWindow.eval('window.big = {}'));
      f.remove();
    JS
    collect_garbage session
    expect(session.evaluate_script('held.deref() === undefined')).to be(true)
  end
end
