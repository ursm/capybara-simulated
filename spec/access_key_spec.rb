# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An access key (HTML §6.6.3 "The accesskey attribute"): Alt+Shift and the character, as `accessKeyLabel` says, focuses the
# element and clicks it (Chrome 159 with Alt alone too; Chrome 159 and Firefox 162, 2026-12-31).
RSpec.describe 'access keys' do
  def session_with(html)
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><meta charset="utf-8"><body><input id=from>#{html}
      <script>
        window.heard = [];
        for (const type of ['keydown', 'focus', 'click', 'input', 'change', 'keyup']) addEventListener(type, (e) => {
          if (e.target.id) heard.push(`${type} ${e.target.id}`);
        }, true);
      </script>
    HTML
    s.visit '/'
    s.find('#from').click
    s.execute_script('heard.length = 0')
    s
  end

  def press(session, *keys)
    session.send_keys(keys)
    session.evaluate_script('heard.splice(0)')
  end

  it 'focuses the element and clicks it, between the keydown and the keyup' do
    s = session_with('<button id=b accesskey=k>x</button>')
    s.execute_script("b.addEventListener('click', (e) => { window.click = [e.isTrusted, e.detail, e.altKey, e.shiftKey, b.matches(':focus-visible')]; })")
    s.execute_script("document.addEventListener('keydown', (e) => { if (!['Alt', 'Shift'].includes(e.key)) window.key = e.key; })")
    heard = press(s, :alt, :shift, 'k')
    expect(heard.grep_v(/from|key/)).to eq(['focus b', 'click b'])
    expect(heard.index('keydown from')).to be < heard.index('focus b')
    expect(heard.last).to eq('keyup b')
    expect(s.evaluate_script('click')).to eq([true, 0, false, false, true])
  end

  it 'takes the character in either case, and a digit whatever Shift makes of it' do
    s = session_with('<div id=a accesskey=K>x</div><div id=d accesskey=5>x</div>')
    expect(press(s, :alt, 'k').grep(/click/)).to eq(['click a'])
    expect(press(s, :alt, :shift, '5').grep(/click/)).to eq(['click d'])
  end

  # …and a chord of another modifier's is none; nor is the keydown's default action what a listener canceled (Firefox's:
  # Chrome's access key comes before its keydown).
  it 'does nothing with Control held, without Alt, or where the keydown was canceled' do
    s = session_with('<button id=b accesskey=k>x</button>')
    expect(press(s, 'k').grep(/click/)).to eq([])
    expect(press(s, :control, :alt, 'k').grep(/click/)).to eq([])
    s.execute_script("addEventListener('keydown', (e) => e.preventDefault(), { once: true, capture: true })")
    s.execute_script("addEventListener('keydown', (e) => { if (e.altKey) e.preventDefault(); }, true)")
    expect(press(s, :alt, 'k').grep(/click/)).to eq([])
  end

  # HTML has an element that is `hidden` pass its key by, and splits the attribute at its spaces.
  it 'acts on an element nobody can see, but on no disabled one, and knows an accesskey of one character alone' do
    s = session_with(<<~HTML)
      <button id=a accesskey=a hidden>x</button>
      <div hidden><button id=b accesskey=b>x</button></div>
      <button id=c accesskey=c style="display:none">x</button>
      <button id=d accesskey=d disabled>x</button>
      <fieldset disabled><button id=e accesskey=e>x</button></fieldset>
      <button id=f accesskey="f g">x</button>
    HTML
    expect(%w[a b c d e f g].flat_map {|key| press(s, :alt, :shift, key).grep(/click/) }).to eq(['click a', 'click b', 'click c'])
  end

  it 'finds one in a shadow tree, and goes from a legend to the first command of its fieldset' do
    s = session_with('<div id=host></div><fieldset><legend id=l accesskey=l>x</legend><span></span><input id=i value=abc></fieldset>')
    s.execute_script(<<~JS)
      const root = host.attachShadow({mode: 'closed'});
      root.innerHTML = '<button accesskey=k>x</button>';
      root.firstChild.onclick = () => { window.inside = true; };
    JS
    press(s, :alt, 'k')
    expect(s.evaluate_script('inside')).to be(true)
    expect(press(s, :alt, 'l')).to include('focus i')
    # (…an `<input>`'s text selected, as Tab has it)
    expect(s.evaluate_script('[document.activeElement.id, i.selectionStart, i.selectionEnd]')).to eq(['i', 0, 3])
  end

  # (…Firefox's: Chrome clicks the legend)
  it 'passes a hidden and a disabled command of the fieldset by' do
    s = session_with('<fieldset><legend accesskey=l>x</legend><input type=hidden id=a><button id=b disabled>x</button><input id=c></fieldset>')
    expect(press(s, :alt, 'l').grep(/focus|click/)).to eq(['focus c', 'click c'])
  end

  # (…HTML's and Chrome's: Firefox clicks the option)
  it 'picks an option, and toggles one of a select with multiple' do
    s = session_with(<<~HTML)
      <select id=one><option>1<option accesskey=a>2</select>
      <select id=many multiple><option accesskey=b>1<option selected>2</select>
      <select id=off disabled><option>1<option accesskey=c>2</select>
    HTML
    expect(press(s, :alt, 'a').grep(/input|change/)).to eq(['input one', 'change one'])
    picked = -> { s.evaluate_script('[one.value, [...many.selectedOptions].map((o) => o.text), off.value]') }
    expect(picked.()).to eq(['2', ['2'], '1'])
    press(s, :alt, 'b')
    press(s, :alt, 'c')
    expect(picked.()).to eq(['2', %w[1 2], '1'])
    press(s, :alt, 'b')
    expect(picked.()).to eq(['2', ['2'], '1'])
  end

  it 'clicks nothing its focus took out of the page' do
    s = session_with('<button id=b accesskey=k>x</button>')
    s.execute_script('b.onfocus = () => b.remove()')
    expect(press(s, :alt, 'k').grep(/b$/)).to eq(['focus b'])
  end
end
