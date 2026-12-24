# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A click has ONE activation target (DOM dispatch: "If isActivationEvent is true, event's bubbles attribute is true,
# activationTarget is null, and parent has activation behavior, then set activationTarget to parent") — the engine's
# (event_path.rs `activation_target`) — and only its activation behaviour runs: the link is not followed for a click
# that does not bubble on what is inside it, nor past an element with activation behaviour of its own — a checkbox, a
# label with a control, a details' summary, a button that submits, resets or shows a popover. HTML gives every input and
# button one ("The activation behavior for input elements are these steps", "A button element element's activation
# behavior given event is"), but Chrome 159 and Firefox 162 both follow the link past one that does nothing
# (whatwg/html#1567), and so does this.
RSpec.describe 'the activation target of a click' do
  let(:page_html) {
    <<~HTML
      <!DOCTYPE html><meta charset=utf-8><body>
      <a href="#s1"><span id=s1>x</span></a>
      <a href="#i2"><input id=i2></a>
      <a href="#c4"><input type=checkbox id=c4></a>
      <a href="#lab"><label id=lab>lbl<input type=checkbox id=lc></label></a>
      <a href="#sm"><details><summary id=sm>s</summary>body</details></a>
      <a href="#b"><button type=button id=b>b</button></a>
      <a href="#in"><button><span id=in>b</span></button></a>
      <a href="#none"><button popovertarget=nope id=none>b</button></a>
      <a href="#pop"><button popovertarget=po id=pop>b</button></a><div popover id=po>p</div>
      <a href="#off"><button disabled id=off>b</button></a>
      <a href="#bsm"><details><summary><button id=bsm>b</button></summary>body</details></a>
      <a href="#bla"><label><button id=bla>b</button></label></a>
      <form onsubmit="this.n = 1; return false"><a href="#sub"><button id=sub>b</button></a><a href="#fb"><button type=button id=fb>b</button></a></form>
    HTML
  }
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page_html]] }) }

  it 'follows the link only where it is the click\'s activation target' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const click = (id, bubbles) => {
          location.hash = '';
          document.getElementById(id).dispatchEvent(new MouseEvent('click', {bubbles, cancelable: true}));
          return id + location.hash;
        };
        return [click('s1', false), click('i2', true), click('c4', true), click('lab', true), click('sm', true), click('b', true),
                document.getElementById('c4').checked, document.getElementById('lc').checked,
                document.getElementById('sm').parentNode.open];
      })()
    JS
    expect(got).to eq(['s1', 'i2#i2', 'c4', 'lab', 'sm', 'b#b', true, true, true])
  end

  # (…and past a control with something to do where both browsers do not: a submit button's form submitted, a popover's
  # invoker — which the two follow the link past in different ways, the text left standing)
  it 'follows the link past a button with nothing to do, however the click came' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['in', 'none', 'pop', 'off', 'bsm', 'bla', 'sub', 'fb'].map((id) => {
        location.hash = '';
        document.getElementById(id).dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true}));
        return id + location.hash;
      })
    JS
    expect(got).to eq(['in#in', 'none#none', 'pop', 'off#off', 'bsm#bsm', 'bla#bla', 'sub', 'fb#fb'])
    expect(session.evaluate_script("[po.matches(':popover-open'), document.forms[0].n, document.querySelectorAll('details[open]').length]")).to eq([true, 1, 0])
    %w[b i2 in].each do |id|
      session.execute_script("location.hash = ''")
      session.find("##{id}").click
      expect(session.evaluate_script('location.hash')).to eq("##{id}")
    end
    session.execute_script("location.hash = ''")
    session.find('#b').send_keys(:enter)
    expect(session.evaluate_script('location.hash')).to eq('#b')
  end

  # (…where they part, the text left standing: Firefox follows no link past a button a label's click was passed on to, and
  # Chrome none past a file or a colour input a user clicks, whose picker it shows)
  it "follows no link past a label's button, nor past a picker a user opens" do
    session.visit '/'
    session.execute_script(<<~JS)
      document.body.innerHTML = '<label id=l for=b>l</label><a href="#b"><button type=button id=b>b</button></a><a href="#f"><input type=file id=f></a><a href="#c"><input type=color id=c></a><a href="#d"><input type=date id=d></a>';
    JS
    got = %w[l f c d].map {|id|
      session.execute_script("location.hash = ''")
      session.find("##{id}").click
      session.evaluate_script('location.hash')
    }
    expect(got).to eq(['', '', '', '#d'])
    session.execute_script("location.hash = ''; document.getElementById('l').click()")
    expect(session.evaluate_script('location.hash')).to eq('')
  end

  # (…a button nested in one by a script: Chrome submits the outer one's form, Firefox and the text don't)
  it 'activates no button past a button with nothing to do, nor a link past that one' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const inner = document.createElement('button');
        inner.type = 'button';
        const click = (outer) => { location.hash = ''; outer.append(inner); inner.click(); return location.hash; };
        return [click(document.getElementById('sub')), document.forms[0].n, click(document.getElementById('b'))];
      })()
    JS
    expect(got).to eq(['', nil, '#b'])
  end

  it 'follows no link past a button whose click was canceled' do
    session.visit '/'
    session.execute_script("b.addEventListener('click', (e) => e.preventDefault()); b.click()")
    expect(session.evaluate_script('location.hash')).to eq('')
  end

  # The target's event path goes up through slots and, for a composed click, out of its shadow tree to the host — a
  # host's child no slot takes straight to the host — and the link the activation target is followed, an SVG one's by
  # its resolved `href` (Chrome and Firefox, all but the last).
  it 'finds the activation target along the event path, and follows an SVG link' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const click = (el, composed) => {
          location.hash = '';
          el.dispatchEvent(new MouseEvent('click', {bubbles: true, composed, cancelable: true}));
          return location.hash;
        };
        const outer = document.body.appendChild(document.createElement('a'));
        outer.href = '#out';
        const host = outer.appendChild(document.createElement('span'));
        const inner = host.attachShadow({mode: 'open'}).appendChild(document.createElement('b'));
        const shadowLink = document.body.appendChild(document.createElement('div'));
        shadowLink.attachShadow({mode: 'open'}).innerHTML = '<a href="#slot"><slot></slot></a>';
        const slotted = shadowLink.appendChild(document.createElement('i'));
        const unslottedLink = document.body.appendChild(document.createElement('a'));
        unslottedLink.href = '#unslotted';
        const unslottedHost = unslottedLink.appendChild(document.createElement('span'));
        unslottedHost.attachShadow({mode: 'open'}).innerHTML = '<b>no slot</b>';
        const unslotted = unslottedHost.appendChild(document.createElement('i'));
        const svg = document.body.appendChild(document.createElementNS('http://www.w3.org/2000/svg', 'svg'));
        svg.innerHTML = '<a href="#svg"><text id="t">t</text></a>';
        return [click(inner, true), click(inner, false), click(slotted, true), click(unslotted, false),
                click(svg.querySelector('text'), true)];
      })()
    JS
    expect(got).to eq(['#out', '', '#slot', '#unslotted', '#svg'])
  end
end

RSpec.describe 'a click inside a summary' do
  let(:page_html) {
    <<~HTML
      <!DOCTYPE html><meta charset=utf-8><body>
      <details><summary id=sm><span id=plain>s</span><select id=sel><option>o</select><label id=lab>l</label></summary>body</details>
    HTML
  }
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page_html]] }) }

  # A summary does not open its details for a click that came through interactive content inside it (Chrome and
  # Firefox: WPT the-summary-element/interactive-content).
  it 'opens its details only for a click on what is not interactive content' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['plain', 'sel', 'lab'].map((id) => {
        const details = document.querySelector('details');
        details.open = false;
        document.getElementById(id).dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true}));
        return details.open;
      })
    JS
    expect(got).to eq([true, false, false])
  end
end
