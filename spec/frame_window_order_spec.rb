# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# `window[n]`, `window.length` and the window a name chooses among several of it, in the order the frames' navigables were
# made — over HTML on purpose, whose document-tree child navigables are "sorted in tree order" (navigables.rs
# `child_navigable_containers`). Every row what both Chrome 159 and Firefox 162 answer, measured 2026-12-24.
RSpec.describe "the order of a window's frames" do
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
end
