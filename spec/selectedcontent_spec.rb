require 'capybara/simulated'
require_relative 'support/session_teardown'

# `<selectedcontent>` mirrors (deep-clones) the currently-selected `<option>`'s
# child nodes into itself, re-cloned whenever the selection settles. It is a
# SNAPSHOT — later mutations of the option's own subtree are not reflected. The
# WPT the-select-element/customizable-select/selectedcontent* files cover the spec
# contract; these pin the behaviour the driver's own paths (Capybara
# select_option, the IDL setters) must keep working.
RSpec.describe '<selectedcontent> mirroring' do
  let(:app) {
    lambda do |_env|
      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!doctype html><html><body>
          <select id="s">
            <button><selectedcontent></selectedcontent></button>
            <option value="a"><b>Apple</b></option>
            <option value="b"><i>Banana</i></option>
          </select>
        </body></html>
      HTML
    end
  }
  let(:session) { simulated_session(app) }
  before { session.visit '/' }

  def sc_html
    session.evaluate_script("document.querySelector('selectedcontent').innerHTML.trim()")
  end

  it 'initially mirrors the first (selected) option, cloning child elements' do
    expect(sc_html).to eq('<b>Apple</b>')
  end

  it 're-clones when select.value changes' do
    session.execute_script("document.getElementById('s').value = 'b'")
    expect(sc_html).to eq('<i>Banana</i>')
  end

  it 're-clones when an option is picked via Capybara select_option' do
    session.find(:option, 'Banana').select_option
    expect(sc_html).to eq('<i>Banana</i>')
  end

  it 'is a snapshot — later mutations of the option subtree are ignored' do
    session.execute_script("document.querySelector('option[value=a] b').textContent = 'Apricot'")
    expect(sc_html).to eq('<b>Apple</b>')
  end

  it 'updates a detached select on value change' do
    html = session.evaluate_script(<<~JS)
      (function () {
        const s = document.createElement('select');
        s.innerHTML = '<button><selectedcontent></selectedcontent></button>' +
                      '<option value=a>Apple</option><option value=b>Banana</option>';
        s.value = 'b';
        return s.querySelector('selectedcontent').textContent.trim();
      })()
    JS
    expect(html).to eq('Banana')
  end
  # (HTML "recalculate a selectedcontent element's disabledness": one in an option made the select clone it into itself)
  it 'leaves one in an option alone' do
    session.execute_script("document.getElementById('s').innerHTML = '<option id=o>x<selectedcontent></selectedcontent></option>'")
    expect(session.evaluate_script("document.getElementById('o').innerHTML")).to eq('x<selectedcontent></selectedcontent>')
  end

  # (Chrome 159 has `<selectedcontent>`, Firefox 162 has none: HTML's text, 2027-01-01)
  it 'copies no script, frame or plugin of an option, and counts no option of its own in the select' do
    got = session.evaluate_script(<<~JS)
      (() => {
        window.ran = 0;
        const s = document.getElementById('s');
        s.innerHTML = '<button><selectedcontent><option selected>own</option></selectedcontent></button>'
          + '<option><i>one</i><object></object><p><iframe></iframe>x</p></option>';
        s.options[0].append(Object.assign(document.createElement('script'), {textContent: 'ran++'}));
        s.value = s.value;
        return [s.options.length, s.querySelector('selectedcontent').innerHTML, ran];
      })()
    JS
    expect(got).to eq([1, '<i>one</i><p>x</p>', 1])
  end

  it 'shows every option of a `multiple` select, the selectedness of each copy following its option' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const s = document.getElementById('s'), content = s.querySelector('selectedcontent');
        const shown = () => [...content.children].map((o) => o.textContent + (o.selected ? '+' : '-')).join(' ');
        s.multiple = true;
        const copies = [...content.children], seen = [shown()];
        s.options[1].selected = true;
        seen.push(shown(), copies.every((c, i) => c === content.children[i]));
        s.multiple = false;
        return [...seen, content.innerHTML];
      })()
    JS
    expect(got).to eq(['Apple+ Banana-', 'Apple+ Banana+', true, '<b>Apple</b>'])
  end

  it 'follows a removal at a microtask, or as an option is inserted, once' do
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], s = document.getElementById('s'), content = s.querySelector('selectedcontent'), seen = [];
      const records = [];
      new MutationObserver((r) => records.push(...r)).observe(content, {childList: true});
      s.options[0].remove();
      seen.push(content.textContent);
      s.append(new Option('Cherry'));
      seen.push(content.textContent);
      setTimeout(() => done([...seen, records.length]));
    JS
    expect(got).to eq(['Apple', 'Banana', 1])
  end

  it 'constructs and connects its custom elements before those it had hear they went' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const log = [], s = document.getElementById('s');
        customElements.define('x-l', class extends HTMLElement {
          constructor() { super(); log.push('made ' + this.textContent); }
          connectedCallback() { log.push('in ' + this.textContent); }
          disconnectedCallback() { log.push('out ' + this.textContent); }
        });
        s.innerHTML = '<button><selectedcontent></selectedcontent></button><option><x-l>0</x-l></option><option><x-l>1</x-l></option>';
        log.length = 0;
        s.selectedIndex = 1;
        return log;
      })()
    JS
    expect(got).to eq(['made 1', 'in 1', 'out 0'])
  end
end
