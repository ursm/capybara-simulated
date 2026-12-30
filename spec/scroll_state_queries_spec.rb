# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# SCROLL STATE CONTAINER QUERIES (css-conditional-5 §6.3, ED of 25 December 2026): a `@container scroll-state(…)` rule holds by
# what the nearest `container-type: scroll-state` ancestor can scroll to, scrolled last, sticks to or is snapped to. Chrome 159 has
# them and Firefox 162 none, so every figure is Chrome's (2026-12-30), and the text decides where Chrome does otherwise:
#
# - a box with `overflow: hidden` is scrollable no way: the text's "does not match for a hidden container" (Chrome matches it);
# - a container is snapped "in the block direction of the scroll snap container", whatever its own `writing-mode` is (Chrome goes by
#   the container's own);
# - of several areas aligned in an axis, the one snapped to is one in sight in the other (css-scroll-snap-1 §6.2's "Snapping in Both
#   Axes": a snap position is "only valid if the snap area would be visible"; Chrome may take the first).
#
# It keeps the way a container was scrolled by through a `display: none`, as it keeps its offset (Chrome forgets the way alone).
#
# Every scroll container is asked, for `scrollable` too, of whichever axis: which are is csswg-drafts#14217, open.
RSpec.describe 'scroll-state() container queries' do
  scroller = 'width: 200px; height: 100px; overflow: auto; container-type: scroll-state'

  def visit(css, body)
    html    = "<!doctype html><meta charset=utf-8><style>body { margin: 0; font: 10px/20px Arial } #{css}</style>#{body}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session
  end

  # A rule for each condition, each setting a property of its own on `.t`; and which of them hold for the element `id`.
  def rules(conditions) = conditions.each_with_index.map {|c, i| "@container #{c} { .t { --c#{i}: 1 } }" }.join("\n")

  def holding(session, id, conditions)
    set = session.evaluate_script("(() => { const s = getComputedStyle(document.getElementById('#{id}')); return #{conditions.each_index.map {|i| "c#{i}" }}.map((c) => s.getPropertyValue('--' + c)) })()")
    conditions.zip(set).filter_map {|condition, value| condition if value == '1' }
  end

  # …once the frames after a scroll have been.
  def settle(session)
    session.evaluate_async_script('const done = arguments[0]; requestAnimationFrame(() => requestAnimationFrame(() => done()))')
  end

  it 'holds a rule by the sides a container can scroll to' do
    conditions = %w[top bottom left right x block-end inline-start none].map {|side| "scroll-state(scrollable: #{side})" } + ['scroll-state(scrollable)', 'not scroll-state(scrollable: top)']
    content    = '<div style="width: 600px; height: 600px"><p class="t" id="%s">t</p></div>'
    session    = visit(
      ".s { #{scroller} } #{rules(conditions)}",
      %(<div class="s" id="s">#{format(content, 'ltr')}</div>) +
      %(<div class="s" style="direction: rtl">#{format(content, 'rtl')}</div>) +
      %(<div class="s" style="overflow: hidden">#{format(content, 'hidden')}</div>) +
      '<div class="s"><p class="t" id="small">t</p></div>'
    )
    ways       = ->(id) { holding(session, id, conditions).map {|c| c.gsub(/scroll-state|scrollable|[():]/, '').strip } }

    expect(ways.call('ltr')).to eq(['bottom', 'right', 'x', 'block-end', '', 'not  top'])
    expect(ways.call('rtl')).to eq(['bottom', 'left', 'x', 'block-end', '', 'not  top'])
    expect(ways.call('hidden')).to eq(['none', 'not  top'])
    expect(ways.call('small')).to eq(['none', 'not  top'])

    session.execute_script('s.scrollTo(0, 50)')
    settle session
    expect(ways.call('ltr')).to eq(['top', 'bottom', 'right', 'x', 'block-end', ''])

    session.execute_script('s.scrollTo(9999, 9999)')
    settle session
    expect(ways.call('ltr')).to eq(['top', 'left', 'x', 'inline-start', ''])
  end

  it 'holds one by the way a container was scrolled last, by a script or by the user' do
    conditions = %w[top bottom left right none].map {|side| "scroll-state(scrolled: #{side})" }
    session    = visit("#s { #{scroller} } #{rules(conditions)}", '<div id="s"><div id="f" class="t" style="width: 600px; height: 600px"></div></div>')
    way        = lambda {|script = nil, &user|
      script ? session.execute_script(script) : user.call
      settle session
      holding(session, 'f', conditions).map {|c| c[/: (\w+)/, 1] }
    }

    expect(way.call('')).to eq(['none'])
    expect(way.call('s.scrollBy(0, 50)')).to eq(['bottom'])
    # (…by a distance, not to a place: "the most recent relative scroll")
    expect(way.call('s.scrollTop = 0')).to eq(['bottom'])
    expect(way.call('s.scrollBy(0, 50); s.scrollBy(0, -10)')).to eq(['top'])
    # (…each axis on its own)
    expect(way.call('s.scrollBy(10, 0)')).to eq(%w[top right])
    expect(way.call { session.find('#s').scroll_to 0, 0 }).to eq(%w[top right])
  end

  it 'holds one by the side a sticky container is stuck to, and the axis a container is snapped in' do
    stuck    = %w[top bottom none].map {|side| "scroll-state(stuck: #{side})" }
    snapped  = %w[x y both none block inline].map {|axis| "scroll-state(snapped: #{axis})" }
    snap     = 'display: inline-block; width: 100px; height: 40px; scroll-snap-align: start; container-type: scroll-state'
    session  = visit(<<~CSS, <<~HTML)
      #{rules(stuck + snapped)}
      #head { position: sticky; top: 0; height: 20px; container-type: scroll-state }
      #snap { width: 100px; height: 50px; overflow: auto; white-space: nowrap; font-size: 0; scroll-snap-type: x mandatory }
      #snap > div { #{snap} }
    CSS
      <div id="s" style="height: 100px; overflow: auto"><div style="height: 300px"><p style="margin: 0">p</p><div id="head"><i class="t" id="stuck">x</i></div></div></div>
      <div id="snap"><div><i class="t" id="first">a</i></div><div style="writing-mode: vertical-lr"><i class="t" id="second">b</i></div></div>
    HTML
    states   = ->(id, of) { holding(session, id, stuck + snapped).filter_map {|c| c[/#{of}: (\w+)/, 1] } }

    expect(states.call('stuck', 'stuck')).to eq(['none'])
    expect(states.call('first', 'snapped')).to eq(%w[x inline])
    expect(states.call('second', 'snapped')).to eq(['none'])

    session.execute_script('s.scrollTop = 50; snap.scrollTo(100, 0)')
    settle session
    expect(states.call('stuck', 'stuck')).to eq(['top'])
    expect(states.call('first', 'snapped')).to eq(['none'])
    expect(states.call('second', 'snapped')).to eq(%w[x inline])
  end

  it 'has a container snapped wherever it covers the snapport, and none once its scroller snaps no more' do
    conditions = %w[y none].map {|axis| "scroll-state(snapped: #{axis})" }
    session    = visit(<<~CSS, <<~HTML)
      #{rules(conditions)}
      .snap { width: 100px; height: 100px; overflow: auto; scroll-snap-type: y proximity }
      .snap > div { height: 300px; scroll-snap-align: start; container-type: scroll-state }
    CSS
      <div class="snap" id="snap"><div><i class="t" id="tall">a</i></div><div><i class="t">b</i></div></div>
      <div class="snap"><div></div></div>
    HTML
    snapped    = lambda {|script|
      session.execute_script(script)
      settle session
      holding(session, 'tall', conditions).map {|c| c[/: (\w+)/, 1] }
    }

    expect(snapped.call('snap.scrollTo(0, 100)')).to eq(['y'])
    # (…the inner of two that do)
    expect(snapped.call('tall.parentNode.innerHTML += "<div style=\\"height: 250px; scroll-snap-align: start\\"></div>"; snap.scrollTo(0, 120)')).to eq(['none'])
    expect(snapped.call('tall.parentNode.lastChild.remove(); snap.scrollTo(0, 0)')).to eq(['y'])
    # (…another scroller of the page snapping still)
    expect(snapped.call('snap.style.scrollSnapType = "none"')).to eq(['none'])
  end

  it 'forgets the way of a container taken out of the page, back at its start or not, or moved in it' do
    conditions = %w[top bottom none].map {|side| "scroll-state(scrolled: #{side})" }
    session    = visit("#s { #{scroller} } #{rules(conditions)}", '<div id="s"><div id="f" class="t" style="height: 600px"></div></div>')
    way        = lambda {|script|
      session.execute_script(script)
      settle session
      holding(session, 'f', conditions).map {|c| c[/: (\w+)/, 1] }
    }

    expect(way.call('s.scrollBy(0, 50)')).to eq(['bottom'])
    expect(way.call('const at = s; at.remove(); document.body.append(at)')).to eq(['none'])
    expect(way.call('s.scrollBy(0, 50); s.scrollBy(0, -50)')).to eq(['top'])
    expect(way.call('const at = s; at.remove(); document.body.append(at)')).to eq(['none'])
    expect(way.call('s.scrollBy(0, 50); document.body.moveBefore(s, document.body.firstChild)')).to eq(['none'])
    # (…whose offset an atomic move keeps: Chrome and Firefox)
    expect(session.evaluate_script('s.scrollTop')).to eq(50)
  end

  # HTML's "run snapshot post-layout state steps": the state is as the last rendering update had it, a rule that goes by it changing
  # after the animation frame callbacks and ahead of the resize observers.
  it 'goes by the state as of the last rendering update' do
    session = visit("#s { #{scroller} } #t { --v: no } @container scroll-state(scrollable: top) { #t { --v: yes } }", '<div id="s"><div style="height: 600px"><p id="t">t</p></div></div>')
    settle session
    seen = session.evaluate_async_script(<<~JS)
      const done = arguments[0], seen = [], see = () => seen.push(getComputedStyle(t).getPropertyValue('--v'));
      s.scrollTop = 50;
      see();
      requestAnimationFrame(() => {
        see();
        new ResizeObserver((_, observer) => { see(); observer.disconnect(); done(seen) }).observe(s);
      });
    JS
    expect(seen).to eq(%w[no no yes])
  end

  it 'styles what a pseudo-element, a shadow tree and a nested container ask of it' do
    session = visit(<<~CSS, <<~HTML)
      .s { #{scroller} }
      @container scroll-state(scrollable: bottom) { .t::before { content: 'more' } .in { --v: inner } }
      @container out scroll-state(scrollable: bottom) { .in { --w: outer } }
    CSS
      <div class="s" id="s" style="container-name: out"><div style="height: 600px"><p class="t" id="t">t</p>
        <div class="s"><p class="in" id="in">in</p></div>
        <div id="host"><template shadowrootmode="open"><style>@container scroll-state(scrollable: bottom) { p { --v: shadow } }</style><p>p</p></template></div>
      </div></div>
    HTML
    style = ->(node, what) { session.evaluate_script("getComputedStyle(#{node}).getPropertyValue('#{what}')") }

    expect(session.evaluate_script("getComputedStyle(t, '::before').content")).to eq('"more"')
    expect([style.call('document.getElementById("in")', '--v'), style.call('document.getElementById("in")', '--w')]).to eq(['', 'outer'])
    expect(style.call('host.shadowRoot.querySelector("p")', '--v')).to eq('shadow')
  end
end
