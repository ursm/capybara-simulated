require 'capybara/simulated'
require_relative 'support/session_teardown'

# A hit test keeps the tree order of the boxes for the next one (hit_test.rs `TreeOrder`): each of these asks one, changes what
# that order or what is skipped in it comes of, and asks again.
RSpec.describe 'hit-testing again after a change' do
  def page_session(body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0 } .over { width: 50px; height: 50px; margin-bottom: -50px }</style>#{body}"
    session = simulated_session(->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  # What is hit at (20, 20), by id, before each of the `changes` and after it.
  def hits_around(session, *changes)
    session.evaluate_script(<<~JS)
      (() => {
        const hit = () => document.elementFromPoint(20, 20).id;
        return [hit(), #{changes.map {|change| "(#{change}, hit())" }.join(', ')}];
      })()
    JS
  end

  it 'follows the order of flex items' do
    session = page_session(<<~HTML)
      <div style="display:flex;flex-direction:column"><div class="over" id="a"></div><div class="over" id="b"></div></div>
    HTML

    expect(hits_around(session, 'a.style.order = 1', "a.style.order = ''")).to eq(%w[b a b])
  end

  it 'follows a box moved in the tree, and one taken out of it' do
    session = page_session('<main id="m"><div class="over" id="a"></div><div class="over" id="b"></div></main>')

    expect(hits_around(session, 'm.append(a)', 'a.remove()')).to eq(%w[b a b])
  end

  it 'follows what is slotted where' do
    session = page_session('<div id="host"><div class="over" id="a" slot="one"></div><div class="over" id="b" slot="two"></div></div>')
    session.execute_script(<<~JS)
      host.attachShadow({mode: 'open'}).innerHTML = '<slot name="one"></slot><slot name="two"></slot>';
    JS

    expect(hits_around(session, "(a.slot = 'two', b.slot = 'one')")).to eq(%w[b a])
  end

  it 'leaves out contents that are skipped from then on' do
    session = page_session('<div id="host" style="width:50px;height:50px"><div class="over" id="a"></div></div>')

    expect(hits_around(session, "host.style.contentVisibility = 'hidden'", "host.style.contentVisibility = ''")).to eq(%w[a host a])
  end

  it 'follows the top layer' do
    session = page_session(<<~HTML)
      <div popover id="p" style="inset:0 auto auto 0;margin:0;border:0;padding:0;width:50px;height:50px"></div>
      <div class="over" id="a" style="position:absolute;top:0;z-index:9"></div>
    HTML

    expect(hits_around(session, 'p.showPopover()', 'p.hidePopover()')).to eq(%w[a p a])
  end

  # (…which hides the box with no layout: the order is kept for no page with an anchor)
  it 'leaves out a box hidden as its anchor is scrolled out of sight' do
    session = page_session(<<~HTML)
      <div id="page" style="height:50px"></div>
      <div id="scroller" style="position:absolute;top:100px;width:100px;height:50px;overflow:auto">
        <div style="anchor-name:--a;width:20px;height:20px"></div><div style="height:500px"></div>
      </div>
      <div id="tip" style="position:fixed;position-anchor:--a;position-visibility:anchors-visible;left:0;top:0;width:50px;height:50px"></div>
    HTML

    expect(session.evaluate_script('document.elementFromPoint(20, 20).id')).to eq('tip')

    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      scroller.scrollTop = 300;
      requestAnimationFrame(() => requestAnimationFrame(() => done()));
    JS

    expect(session.evaluate_script('document.elementFromPoint(20, 20).id')).to eq('page')
  end

  # (…whose snapshots take the hit as it runs, and the page's boxes again once it is over)
  it 'has the page back once a view transition is over' do
    session = page_session('<div class="over" id="a"></div>')

    expect(session.evaluate_async_script(<<~JS)).to eq(['a', 'HTML', 'a'])
      const done = arguments[0], hit = () => { const el = document.elementFromPoint(20, 20); return el.id || el.tagName; };
      const hits = [hit()], transition = document.startViewTransition(() => {});
      transition.ready.then(() => hits.push(hit()));
      transition.finished.then(() => done([...hits, hit()]));
    JS
  end
end
