# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML "ask for a reset" (validity.rs `ask_for_reset`): an insertion into a select runs the selectedness setting
# algorithm with a just-inserted selected option winning over the incumbent — the last of the select's LIST OF OPTIONS
# an inserted node holds. One in a datalist or a nested optgroup is in no list, and one under a wrapper element is.
# Each expectation is Chrome's and Firefox's.
RSpec.describe 'a select asked for a reset' do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] }) }

  it 'lets the last selected option of its list an insertion holds win' do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const mk = (html) => { const s = document.createElement('select'); s.innerHTML = html; document.body.appendChild(s); return s; };
        const el = (tag, html) => { const e = document.createElement(tag); e.innerHTML = html; return e; };
        const wrapped = mk('<option selected>A</option>');
        wrapped.prepend(el('div', '<option selected>B</option>'));
        const listed = mk('<option selected>Z</option>');
        listed.prepend(el('optgroup', '<option selected>A</option><datalist><option selected>X</option></datalist>'));
        const nested = mk('<option selected>Z</option>');
        const g = el('optgroup', '<option selected>A</option>');
        g.appendChild(el('optgroup', '')).appendChild(el('option', 'N')).setAttribute('selected', '');
        nested.prepend(g);
        return [wrapped, listed, nested].map((s) => s.value);
      })()
    JS
    expect(got).to eq(%w[B A A])
  end

  it 'is asked as an option is disabled or no more so, or the display size changes' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const made = (markup) => { document.body.innerHTML = markup; return document.body.firstChild; };
        const a = made('<select><option disabled>x</option><option disabled>y</option></select>');
        const before = a.selectedIndex;
        a.options[1].disabled = false;
        const b = made('<select><optgroup disabled><option>x</option></optgroup></select>');
        const held = b.selectedIndex;
        b.firstChild.disabled = false;
        const c = made('<select size=2><option>x</option></select>');
        const listed = c.selectedIndex;
        c.removeAttribute('size');
        // (…HTML's; Chrome 159's too, where Firefox 162 leaves none selected)
        const d = made('<select><option>x</option><option>y</option></select>');
        d.selectedIndex = -1;
        d.options[0].disabled = true;
        return [[before, a.selectedIndex], [held, b.selectedIndex], [listed, c.selectedIndex], d.selectedIndex];
      })()
    JS
    expect(got).to eq([[-1, 1], [-1, 0], [-1, 0], 1])
  end

  # Chrome 159 and Firefox 162; HTML's setter makes the option dirty and asks all the same.
  it 'is not asked as an option not selected is deselected, which leaves its `selected` attribute its say' do
    got = session.evaluate_script(<<~JS)
      ['', 'multiple', 'size=3'].map((attributes) => {
        document.body.innerHTML = `<select ${attributes}><option>a</option><option>b</option></select>`;
        const select = document.body.firstChild;
        select.selectedIndex = -1;
        select.options[1].selected = false;
        const none = select.selectedIndex;
        select.options[1].toggleAttribute('selected');
        const by = select.selectedIndex;
        select.options[1].selected = false;
        const deselected = select.selectedIndex;
        select.options[1].removeAttribute('selected');
        select.options[1].toggleAttribute('selected');
        return [none, by, deselected, select.selectedIndex];
      })
    JS
    expect(got).to eq([[-1, 1, 0, 0], [-1, 1, -1, -1], [-1, 1, -1, -1]])
  end

  it 'is not asked as an option selected is selected again, nor as the attribute goes that did not select it' do
    got = session.evaluate_script(<<~JS)
      ['', 'multiple', 'size=3'].map((attributes) => {
        const made = () => {
          document.body.innerHTML = `<select ${attributes}><option>a</option><option selected>b</option></select>`;
          return document.body.firstChild;
        };
        const again = made(), none = made();
        again.options[1].selected = true;
        again.options[1].removeAttribute('selected');
        none.selectedIndex = -1;
        none.options[1].removeAttribute('selected');
        return [again.selectedIndex, none.selectedIndex];
      })
    JS
    expect(got).to eq([[0, -1], [-1, -1], [-1, -1]])
  end

  it 'makes an option of no select dirty as it is deselected, selected or not' do
    got = session.evaluate_script(<<~JS)
      [false, true].map((selected) => {
        const option = new Option('a', 'a', false, selected);
        option.selected = false;
        option.toggleAttribute('selected');
        return option.selected;
      })
    JS
    expect(got).to eq([false, false])
  end

  it 'is not asked as the `size` is set to what comes to the same' do
    got = session.evaluate_script(<<~JS)
      [['', '0'], ['', 'x'], ['size=1', '1'], ['size=1', ' 1']].map(([markup, size]) => {
        document.body.innerHTML = `<select ${markup}><option>a</option><option>b</option></select>`;
        const select = document.body.firstChild;
        select.selectedIndex = -1;
        select.setAttribute('size', size);
        return select.selectedIndex;
      })
    JS
    expect(got).to eq([-1, -1, -1, -1])
  end

  it 'is asked as the option it shows is the one disabled, however it came to be selected, and as none is selected' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const made = () => {
          document.body.innerHTML = '<select><option>a</option><optgroup><option>b</option></optgroup><option>c</option></select>';
          return document.body.firstChild;
        };
        const after = (step) => { const select = made(); step(select); return select.selectedIndex; };
        const off = (option) => { option.disabled = true; option.disabled = false; option.disabled = true; };
        return [
          after((s) => { s.selectedIndex = 1; off(s.options[0]); off(s.options[2]); }),
          after((s) => { s.selectedIndex = 1; off(s.options[0]); s.selectedIndex = 2; off(s.options[1]); }),
          after((s) => { off(s.options[2]); s.options[0].remove(); off(s.options[1]); }),
          after((s) => { s.selectedIndex = 2; off(s.options[0]); s.options[2].remove(); off(s.options[0]); }),
          after((s) => { off(s.options[2]); s.selectedIndex = -1; off(s.options[0]); })
        ];
      })()
    JS
    expect(got).to eq([1, 2, 0, 1, 1])
  end

  # (Chrome's `<selectedcontent>` stays as it was, and Firefox has none: HTML's.)
  it 'has its `<selectedcontent>` follow an option whose `selected` is set to what it is' do
    got = session.evaluate_script(<<~JS)
      (() => {
        document.body.innerHTML = '<select><button><selectedcontent></selectedcontent></button><option>a</option><option>b</option></select>';
        const select = document.body.firstChild, shown = select.querySelector('selectedcontent');
        return [[0, true, 'c'], [1, false, 'd']].flatMap(([index, selected, text]) => {
          select.options[0].textContent = text;
          const before = shown.textContent;
          select.options[index].selected = selected;
          return [before, shown.textContent];
        });
      })()
    JS
    expect(got).to eq(%w[a c c d])
  end
end
