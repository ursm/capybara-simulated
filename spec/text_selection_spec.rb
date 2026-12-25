require 'capybara/simulated'
require_relative 'support/session_teardown'

# A text control's selection is into its RELEVANT VALUE — a clean `<input>`'s attribute sanitized for its type — and
# `setRangeText()`'s "preserve" mode moves a start inside the range to its start, an end inside it to the replacement's
# end, the direction none. Every figure Chrome's and Firefox's (2026-10-10).
RSpec.describe 'Text control selection' do
  let(:html) {
    <<~HTML
      <!doctype html><meta charset=utf-8><body>
      <input id=nl value="ab&#10;cd"><input id=url type=url value="  http://a  "><input id=t value="hello world">
    HTML
  }
  let(:session) { simulated_session(->(_) { [200, {'content-type' => 'text/html'}, [html]] }) }

  it 'selects in the value the user edits, and preserves a selection as the spec moves it' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const sel = (el) => [el.selectionStart, el.selectionEnd, el.selectionDirection];
        nl.setRangeText('Z', 3, 4, 'select');
        url.setRangeText('Z', 0, 2, 'end');
        const u2 = document.createElement('input'); u2.type = 'url'; u2.setAttribute('value', '  http://a  '); u2.setSelectionRange(100, 100);
        t.setSelectionRange(2, 8, 'backward'); t.setRangeText('XYZ', 0, 4);
        return [nl.value, sel(nl), url.value, u2.selectionStart, t.value, sel(t)];
      })()
    JS
    expect(got).to eq(['abcZ', [3, 4, 'forward'], 'Ztp://a', 8, 'XYZo world', [0, 7, 'forward']])
  end

  it 'types into a clean field from its sanitized value' do
    session.visit '/'
    session.find('#url').send_keys(:end, 'Q')
    session.find('#nl').send_keys(:end, 'Q')
    expect(session.evaluate_script('[url.value, nl.value]')).to eq(['http://aQ', 'abcdQ'])
  end

  # Chrome 159 and Firefox 162, 2026-12-25: `forward` whatever a script or a key selected that is not backward, where HTML
  # has `none` too.
  it 'goes forward where it goes not backward' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const direction = (select) => { t.setSelectionRange(1, 3, 'backward'); select(); return t.selectionDirection; };
        return [
          document.createElement('input').selectionDirection,
          direction(() => {}),
          direction(() => t.setSelectionRange(1, 3)),
          direction(() => t.setSelectionRange(1, 3, 'none')),
          direction(() => { t.selectionDirection = 'none'; }),
          direction(() => t.setRangeText('YY', 1, 3, 'select')),
          direction(() => t.select()),
          direction(() => { t.value += 'more'; })
        ];
      })()
    JS
    expect(got).to eq(['forward', 'backward', *['forward'] * 6])
  end

  # …and `select` as a key selects text, before its selectionchange — none as one leaves a caret (both).
  it 'fires select as a key selects text' do
    session.visit '/'
    session.execute_script(<<~JS)
      window.fired = [];
      t.focus();
      t.setSelectionRange(1, 1);
    JS
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    session.execute_script("for (const type of ['select', 'selectionchange']) t.addEventListener(type, () => fired.push(type))")
    got = [:right, [:shift, :right], [:shift, :left], [:shift, :end], :left, [:control, 'a']].map {|key|
      session.driver.send_keys(*key)
      session.evaluate_async_script('setTimeout(() => arguments[0](fired.splice(0)), 50)')
    }
    caret, text = ['selectionchange'], ['select', 'selectionchange']
    expect(got).to eq([caret, text, caret, text, caret, text])
  end
end
