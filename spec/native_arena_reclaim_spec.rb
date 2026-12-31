# frozen_string_literal: true

# Generational arena — per-node slot RECLAMATION. Every element eager-creates an arena node at
# construction (the store flip), so without reclamation a long no-navigation session's transient /
# detached nodes accumulate for the whole page. The generational arena frees a node's slot when its
# JS object is garbage-collected (the object wraps a handle on V8's C++ heap, whose collection queues
# the slot, freed at the next node made: node_handle.rs), and hands the recycled slot a fresh
# GENERATION so any surviving reference — a stale `children` edge left by an unsynced splice, a nid
# still held somewhere — reads absent instead of aliasing the reoccupant. That generation is what
# makes reuse safe (naive index reuse corrupted the tree — proven on Avo before this landed).
#
# The app suites (Avo especially) are the safety oracle for reuse under real churn; they can't show
# that reclamation actually FIRES, so this does: it forces a GC and checks that a fresh element REUSES a
# freed slot rather than growing the arena,
# and that the cascade still matches correctly over the churned + reclaimed arena.

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/garbage'
require_relative 'support/engine_global'

RSpec.describe 'native arena reclamation (generational)', engine_global: true do
  let(:app) {
    html = <<~HTML
      <!doctype html>
      <html><head><title>reclaim</title>
        <style>.hot { color: rgb(1, 2, 3); }</style>
      </head><body>
        <div id="root"><span class="tag">x</span></div>
      </body></html>
    HTML
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html'}, [html]] } }.to_app
  }

  let(:session) { simulated_session(app) }

  # Force a full GC (with weak processing), which queues the collected nodes' slots to be freed at the
  # next node made, then pump the foreground message loop as the browser does at settle.
  def gc_and_pump
    collect_garbage(session)
    session.driver.browser.instance_variable_get(:@runtime).pump_message_loop
  end

  # The slot index packed into a nid (idx = nid mod 2^INDEX_BITS). Test-only introspection — production
  # JS treats the nid as opaque; here it lets us see whether a fresh node grew the arena or reused a slot.
  IDX_OF = 'const IDX_BITS = 1 << 26;'

  before { session.visit '/' }

  it 'reuses freed slots after the wrappers are collected (growth stays bounded)' do
    # A batch of DETACHED elements: each eager-creates an arena node, none is ever inserted, so once
    # we drop the refs nothing keeps them alive. Record the arena's index high-water via their nids.
    high_water = session.evaluate_script(<<~JS)
      (() => {
  #{IDX_OF}
        globalThis.__probe = [];
        for (let i = 0; i < 300; i++) __probe.push(document.createElement('div'));
        return Math.max(...__probe.map(el => __dom.nidOf(el) % IDX_BITS));
      })()
    JS

    session.evaluate_script('globalThis.__probe = null;')
    gc_and_pump

    # A fresh element must now REUSE one of the freed slots — its index falls at or below the prior
    # high-water. Append-only (no reclamation) would push it strictly higher.
    reused_idx = session.evaluate_script(<<~JS)
      (() => {
  #{IDX_OF}
        return __dom.nidOf(document.createElement('div')) % IDX_BITS;
      })()
    JS

    expect(reused_idx).to be <= high_water
  end

  it 'keeps the cascade correct over a churned + reclaimed arena' do
    # Insert then remove many subtrees under a live element (real insertChild churn + detached nodes
    # to reclaim), pumping between rounds, then style a SURVIVING element via a class rule. If a reused
    # slot had aliased a stale edge, native cascade matching over the arena would resolve the wrong
    # element; getComputedStyle reads the cascade, so a correct colour proves the arena stayed sound.
    session.execute_script(<<~JS)
      const root = document.getElementById('root');
      for (let round = 0; round < 20; round++) {
        const holder = document.createElement('div');
        for (let i = 0; i < 40; i++) {
          const c = document.createElement('p');
          c.className = 'item';
          c.appendChild(document.createTextNode('n' + i));
          holder.appendChild(c);
        }
        root.appendChild(holder);   // linked + synced into the arena
        root.removeChild(holder);   // detached again — its subtree becomes reclaimable
      }
    JS
    gc_and_pump

    color = session.evaluate_script(<<~JS)
      (() => {
        const el = document.querySelector('#root .tag');
        el.classList.add('hot');
        return getComputedStyle(el).color;
      })()
    JS
    expect(color).to eq('rgb(1, 2, 3)')

    # And the surviving structure still matches selectors.
    expect(session.all('#root .tag', visible: :all).size).to eq(1)
  end

  # A page of 40,000 nodes leaves as many free slots, some 20 MB, which go back once the pages after it have used a
  # fraction of them for a while (dom.rs `shed_slots`): the last page's nodes are all below what the arena always keeps.
  it "gives a big page's slots back once the pages after it have no use for them" do
    session.execute_script("document.getElementById('root').innerHTML = '<i></i>'.repeat(40000)")
    40.times { session.visit '/' }
    highest = session.evaluate_script(<<~JS)
      (() => {
  #{IDX_OF}
        const elements = Array.from(document.querySelectorAll('*'));
        return Math.max(...elements.map(el => __dom.nidOf(el) % IDX_BITS));
      })()
    JS
    expect(highest).to be < 1 << 14
    expect(session.find('#root .tag').text).to eq('x')
  end
end
