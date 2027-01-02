# frozen_string_literal: true

require 'spec_helper'

# What leaves the top layer and transitions `overlay` stays there until that ends (CSS Positioned Layout 4 §3), and an element
# whose `display` transitions to `none` is shown until that ends, but inert (css-display-4 §2.9): Chrome 159's alone, and its
# answers; Firefox 162 has no `overlay`, and hides both at once.
RSpec.describe 'an exit by overlay and display' do
  def session_with(css, html = '<div id=o><dialog id=d>dialog</dialog><div id=p popover>popover</div></div>')
    page = <<~HTML
      <!doctype html><meta charset=utf-8>
      <style>body { margin: 0 } #o { width: 300px; height: 300px; position: relative; transform: translate(3px) }
      #d, #p, #e { width: 100px; height: 50px; padding: 0; border: 0 } #{css}</style>
      <script>
        const frames = async (n) => { for (let i = 0; i < n; i++) await new Promise(requestAnimationFrame) };
        const wait = (ms) => new Promise((done) => setTimeout(done, ms));
        const events = [];
        for (const type of ['transitionrun', 'transitionend', 'transitioncancel']) document.addEventListener(type, (e) => events.push(type.slice(10) + ' ' + e.propertyName));
        const told = () => events.sort().splice(0);
        const middle = (el) => { const r = el.getBoundingClientRect(); return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.id ?? null };
        // (…its place by the corner of its containing block: 103 in #o, the middle of the window in the top layer)
        const look = (el) => { const style = getComputedStyle(el), at = Math.round(el.getBoundingClientRect().x); return [style.overlay, style.display, style.position, at === 0 ? 'none' : at === 3 ? 'in place' : 'over', middle(el) === el.id] };
      </script>
      #{html}
    HTML
    Capybara::Session.new(:simulated, ->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  def run(session, script) = session.evaluate_async_script("const done = arguments[0]; (async () => { #{script} })().then(done, (e) => done(String(e)))")

  exits = 'display .2s allow-discrete, overlay .2s allow-discrete'

  {dialog: ['d', 'showModal', 'close'], popover: ['p', 'showPopover', 'hidePopover']}.each do |kind, (id, show, hide)|
    it "keeps a #{kind} over the page while overlay transitions, inert" do
      s = session_with("#d, #p { margin: auto; inset: 0; transition: #{exits} }")
      expect(run(s, <<~JS)).to eq([['auto', 'block', 'fixed', 'over', true], ['auto', 'block', 'fixed', 'over', false], ['auto', 'block', 'fixed', 'over', false], ['none', 'none', kind == :dialog ? 'absolute' : 'fixed', 'none', false], ['end display', 'end overlay', 'run display', 'run overlay']])
        #{id}.#{show}(); await frames(2);
        const shown = look(#{id});
        await wait(300); events.length = 0;
        #{id}.#{hide}();
        const closed = look(#{id});
        await frames(3);
        const fading = look(#{id});
        await wait(400);
        return [shown, closed, fading, look(#{id}), told()];
      JS
    end
  end

  it 'puts one that transitions display alone back in its place, and overlay without allow-discrete transitions nothing' do
    ['display .2s allow-discrete', 'display .2s allow-discrete, overlay .2s'].each do |transition|
      s = session_with("#d { margin: 0; inset: 0 auto auto 0; transition: #{transition} }")
      expect(run(s, 'd.showModal(); await wait(300); events.length = 0; d.close(); await frames(3); const fading = look(d); await wait(300); return [fading, look(d).slice(0, 2), told()]')).to eq(
        [['none', 'block', 'absolute', 'in place', false], %w[none none], ['end display', 'run display']]
      )
    end
  end

  it 'hides at once what transitions neither' do
    s = session_with('')
    expect(run(s, "d.showModal(); await frames(2); d.close(); const style = getComputedStyle(d); return [style.overlay, style.display, style.position, d.matches(':modal')]")).to eq(['none', 'none', 'absolute', false])
  end

  it 'shows its children in their own styles until display ends' do
    s = session_with('#x { transition: display .2s allow-discrete } #x.off { display: none } b { color: rgb(1, 2, 3) }', '<div id=x><b id=b>text</b></div>')
    expect(run(s, "x.getBoundingClientRect(); x.className = 'off'; await frames(3); const fading = [b.getClientRects().length, getComputedStyle(b).color, x.innerText]; await wait(300); return [...fading, b.getClientRects().length]")).to eq([1, 'rgb(1, 2, 3)', 'text', 0])
    expect(s).to have_no_text('text')
  end

  it 'puts one opened again on top, and one opened meanwhile over it' do
    s = session_with("#d, #e { transition: #{exits} }", '<dialog id=d>d</dialog><dialog id=e>e</dialog>')
    expect(run(s, <<~JS)).to eq(['e', 'd', 'auto', 'cancel display', 'cancel overlay'])
      d.showModal(); await wait(300); d.close(); e.showModal(); await frames(3);
      const over = middle(d);
      events.length = 0;
      d.showModal(); await frames(3);
      return [over, middle(d), getComputedStyle(d).overlay, ...told()];
    JS
  end

  it 'is out of the top layer as it is taken out of the document' do
    s = session_with("#d { transition: #{exits} }")
    expect(run(s, 'const gone = d; d.showModal(); await wait(300); d.close(); await frames(2); const before = getComputedStyle(d).overlay; gone.remove(); o.append(gone); return [before, getComputedStyle(gone).overlay, getComputedStyle(gone).display]')).to eq(%w[auto none none])
  end

  it 'lets what is under it be clicked' do
    s = session_with("#d { transition: #{exits.gsub('.2s', '5s')} }", '<button id=b style="position: fixed; inset: 0; width: 100%; height: 100%" onclick="this.textContent = \'clicked\'">b</button><dialog id=d>d</dialog>')
    run(s, 'd.showModal(); await frames(2); d.close(); await frames(2)')
    s.find('#b').click
    expect(s).to have_button('clicked')
  end

  it 'focuses what is in a dialog shown again before it has faded out, and nothing in one fading out' do
    s = session_with("#d { transition: #{exits} }", '<dialog id=d><button id=b>b</button></dialog>')
    got = run(s, <<~JS)
      d.showModal();
      await wait(300);
      d.close();
      await frames(2);
      b.focus();
      const closed = document.activeElement.id;
      d.show();
      const shown = document.activeElement.id;
      d.close();
      document.activeElement.blur();
      b.focus();
      return [closed, shown, document.activeElement.id];
    JS
    expect(got).to eq(['', 'b', ''])
  end

  it 'finishes the transitions that end as they hide the element, ahead of letting them go' do
    s = session_with("#p { transition: opacity .2s, #{exits} }")
    got = run(s, <<~JS)
      p.showPopover();
      await wait(300);
      p.hidePopover();
      p.style.opacity = 0;
      const told = [], animations = p.getAnimations();
      for (const a of animations) for (const type of ['finish', 'cancel']) a.addEventListener(type, () => told.push(type));
      const finished = await Promise.all(animations.map((a) => a.finished)).then(() => 'finished', (e) => e.name);
      await frames(2);
      return [animations.length, finished, told.sort().join(' ')];
    JS
    expect(got).to eq([3, 'finished', 'cancel cancel cancel finish finish finish'])
  end

  it 'keeps a popover by the button that showed it until it has faded out' do
    s = session_with("#p { margin: 0; inset: auto; position-area: bottom; transition: #{exits} }", '<button id=b popovertarget=p style="margin: 50px 0 0 50px; width: 100px">b</button><div id=p popover>p</div>')
    s.find('#b').click
    at = '(({x, y}) => [x, y])(p.getBoundingClientRect())'
    shown, hidden, fading = run(s, "const shown = #{at}; p.hidePopover(); const hidden = #{at}; await frames(3); return [shown, hidden, #{at}]")
    expect(shown.first).to be >= 50
    expect([hidden, fading]).to eq([shown, shown])
  end

  it 'leaves a modal dialog in what fades out, or is inert, to be used' do
    s = session_with("#a { transition: display 5s allow-discrete }", '<div id=a><dialog id=d><button id=b>b</button></dialog></div><div inert><dialog id=e><button id=c>c</button></dialog></div>')
    look = ->(id) { run(s, "#{id}.focus(); return [document.activeElement.id, middle(#{id})]") }
    run(s, 'd.showModal(); await frames(2); a.style.display = "none"; await frames(2)')
    expect(look.('b')).to eq(%w[b b])
    run(s, 'd.close(); a.remove(); e.showModal()')
    expect(look.('c')).to eq(%w[c c])
  end

  it 'hovers what a popover is in again as soon as it is hidden' do
    s = session_with('', '<div id=o style="padding: 10px"><div id=d popover style="inset: 0; width: 300px; height: 300px"><p id=p>p</p></div></div>')
    run(s, 'd.showPopover(); await frames(2)')
    s.find('#p').hover
    hovered = '[o.matches(":hover"), d.matches(":hover"), p.matches(":hover")]'
    expect(run(s, "const shown = #{hovered}; d.hidePopover(); return [shown, #{hovered}]")).to eq([[false, true, true], [true, true, true]])
  end

  it 'takes overlay from no page' do
    s = session_with('@keyframes k { from, to { overlay: auto } } #x { animation: k 10s; overlay: auto }', '<div id=x style="overlay: auto !important">x</div>')
    expect(run(s, 'x.animate({overlay: ["auto", "auto"]}, 1000); return [x.style.overlay, getComputedStyle(x).overlay, CSS.supports("overlay", "auto")]')).to eq(['auto', 'none', true])
  end
end
