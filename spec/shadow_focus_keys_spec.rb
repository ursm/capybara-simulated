require 'capybara/simulated'
require_relative 'support/session_teardown'

# Key events go to the focused element (UI Events) — inside a shadow tree too, which `document.activeElement`
# retargets to its host: keys sent to a container whose shadow-tree input has focus type into that input, and its
# keydown, keypress and keyup are that input's.
RSpec.describe 'keys to a focused element in a shadow tree' do
  it 'types into the focused input and fires its key events there' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset="utf-8"><div id="wrap"><span id="host"></span></div>
        <script>
          const input = document.getElementById('host').attachShadow({mode: 'open'}).appendChild(document.createElement('input'));
          window.seen = [];
          for (const type of ['keydown', 'keypress', 'keyup']) input.addEventListener(type, (e) => seen.push(type + ':' + e.key));
          input.focus();
        </script>
      HTML
    })
    s.visit '/'
    s.find('#wrap').send_keys('a')
    expect(s.evaluate_script("[document.getElementById('host').shadowRoot.querySelector('input').value, seen]")).to eq(
      ['a', ['keydown:a', 'keypress:a', 'keyup:a']]
    )
  end
  it 'sends the session\'s keys to the document element of a document with no body' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg"/>']] })
    session.visit '/'
    session.execute_script("document.addEventListener('keydown', (e) => { document.documentElement.setAttribute('at', e.target.nodeName) })")
    session.send_keys 'a'
    expect(session.evaluate_script("document.documentElement.getAttribute('at')")).to eq('svg')
  end

  # (…the session's own keys too, a host that takes focus itself taking none from the tree it holds: Chrome, Firefox)
  it 'types the session\'s keys into the focused input of a closed tree, its host focusable' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset="utf-8"><div id="host" tabindex="0"></div>
        <script>
          const root = host.attachShadow({mode: 'closed'});
          root.innerHTML = '<input><input>';
          root.firstChild.focus();
          const state = () => [root.activeElement === root.lastChild ? 'second' : 'first', ...[...root.children].map((i) => i.value)];
        </script>
      HTML
    })
    s.visit '/'
    s.send_keys 'a'
    s.send_keys :tab
    s.send_keys 'b'
    expect(s.evaluate_script('state()')).to eq(['second', 'a', 'b'])
  end
end
