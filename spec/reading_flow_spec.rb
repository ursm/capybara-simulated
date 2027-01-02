# frozen_string_literal: true

require 'spec_helper'

# The order Tab visits the children of a reading flow container in (CSS Display 4 §5 `reading-flow`, §5.1 `reading-order`):
# Chrome 159's alone, and its answers.
RSpec.describe 'reading-flow' do
  def session_with(html)
    Capybara::Session.new(:simulated, ->(_env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{html}"]] }).tap {|s| s.visit '/' }
  end

  def active_id(session)
    session.evaluate_script(<<~JS)
      (() => {
        let at = document.activeElement;
        while (at.shadowRoot && at.shadowRoot.activeElement) { at = at.shadowRoot.activeElement; }
        return at === document.body ? '-' : at.id;
      })()
    JS
  end

  def tab_order(html, *keys, count: 20, from: nil)
    s = session_with(html)
    s.execute_script("document.getElementById('#{from}').focus()") if from
    order = []
    count.times do
      s.driver.send_keys(keys.empty? ? :tab : keys)
      order << active_id(s)
      break if order.last == '-'
    end
    order.join(' ')
  end

  def links(ids, styles = {})
    ids.chars.map {|id| "<a href=# id=#{id} style='#{styles[id.to_sym]}'>#{id}</a>" }.join
  end

  it 'follows the order of a flex container, and how its lines run to the eye' do
    boxed = 'display:flex;width:90px;'
    sized = %w[a b c d e].to_h {|id| [id.to_sym, 'width:40px;flex:none'] }

    expect(tab_order("<div style='#{boxed}reading-flow:flex-flow'>#{links('abc', c: 'order:-1')}</div>")).to eq('c a b -')
    expect(tab_order("<div style='#{boxed}flex-direction:row-reverse;reading-flow:flex-visual'>#{links('abc')}</div>")).to eq('c b a -')
    expect(tab_order("<div style='#{boxed}flex-flow:row-reverse wrap;reading-flow:flex-visual'>#{links('abcde', sized)}</div>")).to eq('b a d c e -')
    expect(tab_order("<div style='#{boxed}flex-flow:wrap-reverse;reading-flow:flex-visual'>#{links('abcde', sized)}</div>")).to eq('e c d a b -')
  end

  it 'follows the rows or the columns of a grid, or its order-modified document order' do
    grid = ->(flow) { "<div style='display:grid;grid-template-columns:40px 40px;reading-flow:#{flow}'>#{links('abcd', a: 'grid-area:2/2', b: 'grid-area:1/2', c: 'grid-area:2/1;order:-1', d: 'grid-area:1/1')}</div>" }

    expect(tab_order(grid.call('grid-rows'))).to eq('d b c a -')
    expect(tab_order(grid.call('grid-columns'))).to eq('d c b a -')
    expect(tab_order(grid.call('grid-order'))).to eq('c a b d -')
    expect(tab_order(grid.call('flex-flow'))).to eq('a b c d -')
  end

  it 'goes by reading-order first, in a block too, and has what is out of a grid\'s flow last' do
    expect(tab_order("<div style='reading-flow:source-order'>#{links('abc', c: 'reading-order:-1')}</div>")).to eq('c a b -')
    expect(tab_order("<span style='reading-flow:source-order'>#{links('abc', c: 'reading-order:-1')}</span>")).to eq('a b c -')
    expect(tab_order("<div style='display:grid;reading-flow:grid-order'>#{links('abcd', a: 'position:absolute', b: 'position:fixed;reading-order:-1', d: 'order:-1')}</div>")).to eq('b d c a -')
  end

  it 'visits what an item holds with it, whatever its tabindex' do
    html = <<~HTML
      <button id=z tabindex=1>z</button>
      <div id=w tabindex=0 style="display:flex;flex-direction:row-reverse;reading-flow:flex-visual">
        <div tabindex=2 id=i><a href=# id=a>a</a><a href=# id=b tabindex=1>b</a></div>
        <div><p id=t tabindex=-1>t</p><a href=# id=c>c</a></div>
      </div>
    HTML
    expect(tab_order(html)).to eq('z w c i b a -')
    expect(tab_order(html, :shift, :tab)).to eq('a b i c w z -')
    expect(tab_order(html, from: 't')).to eq('c i b a -')
  end

  # (…which Chrome's Tab never comes to; HTML has it in the scope of its slot)
  it 'visits what is slotted into an item that is a host' do
    host = '<div><template shadowrootmode=open><slot></slot></template><a href=# id=a>a</a></div>'
    expect(tab_order("<div style='display:flex;flex-direction:row-reverse;reading-flow:flex-visual'>#{host}#{links('b')}</div>#{links('z')}")).to eq('b a z -')
  end

  # (…as the HTML to come has it: an item is a scope owner, whose negative tabindex leaves its scope out, whatwg/html#10613)
  it 'leaves out what is in an item of tabindex=-1, but from in it' do
    html = "<div style='display:flex;reading-flow:flex-visual'><div tabindex=-1><a href=# id=a>a</a><a href=# id=b>b</a></div>#{links('c')}</div>"
    expect(tab_order(html)).to eq('c -')
    expect(tab_order(html, from: 'a')).to eq('b c -')
  end

  it 'looks through display: contents and slots, and keeps a popover by its button' do
    contents = "<div style='display:contents'>#{links('ab', a: 'order:4', b: 'order:1')}</div>#{links('c', c: 'order:2')}"
    expect(tab_order("<div style='display:grid;reading-flow:grid-order'>#{contents}</div>")).to eq('b a c -')

    slotted = <<~HTML
      <div><template shadowrootmode=open>
        <div style="display:grid;reading-flow:grid-order"><button id=x style="order:2">x</button><slot></slot></div>
      </template>#{links('ab', a: 'order:3', b: 'order:1')}</div>
    HTML
    expect(tab_order(slotted)).to eq('b x a -')

    popover = <<~HTML
      <div style="display:grid;reading-flow:grid-order">
        <button id=a style="order:2">a</button><button id=b popovertarget=p>b</button>
      </div>
      <div popover id=p><button id=c>c</button></div>
    HTML
    s = session_with(popover)
    s.find(:css, '#b').click
    expect(Array.new(3) { s.driver.send_keys :tab; active_id(s) }).to eq(%w[c a -])
  end

  # Where nothing that takes focus by Tab has it, Tab goes on from there in the tree, though a tabindex has the order
  # elsewhere (Chrome, Firefox).
  it 'goes on from an element out of the order, where a tabindex orders the page' do
    html = '<button id=a tabindex=2>a</button><p id=t tabindex=-1>t</p><button id=b>b</button><button id=c tabindex=1>c</button>'
    expect(tab_order(html, from: 't')).to eq('b -')
    expect(tab_order(html, :shift, :tab, from: 't')).to eq('a c -')
  end

  # The ids Tab comes to from `x`, the popovers each shown with its `source`.
  def tab_through(html, sources, count)
    s = session_with(html)
    s.execute_script("for (const [popover, source] of Object.entries(#{sources.to_json})) document.getElementById(popover).showPopover({source: document.getElementById(source)}); document.getElementById('x').focus()")
    Array.new(count) do
      s.driver.send_keys :tab
      active_id(s)
    end
  end

  it 'visits a popover whose trigger is in it where it is in the tree' do
    html = '<button id=x>x</button><div popover=manual id=p><button id=c tabindex=-1>c</button><button id=q>q</button></div><button id=y>y</button>'
    expect(tab_through(html, {p: 'c'}, 3)).to eq(%w[q y -])
  end

  # (…Firefox too)
  it 'passes over popovers that have each other’s triggers' do
    html = '<button id=x>x</button><div popover=manual id=p><button id=pb>pb</button></div><div popover=manual id=q><button id=qb>qb</button></div><button id=y>y</button>'
    expect(tab_through(html, {p: 'qb', q: 'pb'}, 2)).to eq(%w[y -])
  end

  it 'goes into a dialog that is a container, and into an editing host in another' do
    s = session_with("<dialog id=d style='reading-flow:source-order'><button id=i style='reading-order:2'>i</button><button id=j>j</button></dialog>")
    s.execute_script('d.showModal()')
    expect(3.times.map { s.driver.send_keys(:tab); active_id(s) }).to eq(%w[- j i])
    nested = "<div contenteditable style='display:flex;flex-direction:row-reverse;reading-flow:flex-visual'><button id=i>i</button><button id=j>j</button></div>"
    expect(tab_order("<div id=e contenteditable>#{nested}</div><a href=# id=z>z</a>")).to eq('e j i z -')
  end

  it 'leaves the popover of a trigger that is no stop out, but from the trigger' do
    html = "<div style='display:flex;reading-flow:flex-visual'><button id=t tabindex=-1 popovertarget=p>t</button><button id=u>u</button></div>" \
           '<div popover id=p><button id=x>x</button></div><button id=z>z</button>'
    order = lambda {|from|
      s = session_with(html)
      s.execute_script("p.showPopover({source: t}); #{from}")
      3.times.map { s.driver.send_keys(:tab); active_id(s) }.join(' ')
    }
    expect([order.(''), order.('t.focus()')]).to eq(['u z -', 'x u z'])
  end

  it 'computes as declared, and only reading-order animates' do
    s = session_with("<div id=d style='reading-flow:grid-rows;reading-order:calc(1 + 1)'></div>")
    got = s.evaluate_script(<<~JS)
      (() => {
        const style = getComputedStyle(d), was = [style.readingFlow, style.readingOrder];
        const animation = d.animate({readingFlow: 'normal', readingOrder: [0, 10]}, 1000);
        animation.pause(); animation.currentTime = 600;
        return [...was, style.readingFlow, style.readingOrder, CSS.supports('reading-flow', 'row')];
      })()
    JS
    expect(got).to eq(['grid-rows', '2', 'grid-rows', '6', false])
  end
end
