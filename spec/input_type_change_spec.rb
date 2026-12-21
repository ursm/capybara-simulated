require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML "input type change" value-mode migration. The live IDL value (`_value`)
# is separate from the `value` content attribute; a "default"/"default-on" type
# (radio/checkbox/hidden/submit/…) exposes `value` via the content attribute. So
# a value written under the old (text) value-mode must migrate to the content
# attribute when the type changes into a default-mode type — and this must happen
# whether the type is changed via the `type` IDL setter OR `setAttribute('type')`.
#
# Glimmer/Ember set the `value` PROPERTY first, then the `type` ATTRIBUTE, so the
# setAttribute path is the one real frameworks exercise (Discourse form-kit's
# `<input type=radio value={{@value}}>` rendered radios with no value attribute,
# breaking every `[value='…']` selector, until the migration ran from setAttribute).
RSpec.describe 'input type-change value migration' do
  let(:app) {
    ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><html><body></body></html>']] }
  }
  let(:session) { simulated_session(app) }
  before { session.visit '/' }

  def probe(steps)
    session.evaluate_script(<<~JS)
      (function () {
        const i = document.createElement('input');
        #{steps}
        document.body.appendChild(i);
        return { attr: i.getAttribute('value'), idl: i.value, sel: i.matches("[value='picked']") };
      })()
    JS
  end

  it 'migrates a value set before setAttribute(type=radio) to the content attribute' do
    # Glimmer's order: set the value property, THEN the type attribute.
    expect(probe("i.value = 'picked'; i.setAttribute('type', 'radio');"))
      .to eq('attr' => 'picked', 'idl' => 'picked', 'sel' => true)
  end

  it 'migrates a value set before the type IDL setter' do
    expect(probe("i.value = 'picked'; i.type = 'radio';"))
      .to eq('attr' => 'picked', 'idl' => 'picked', 'sel' => true)
  end

  it 'keeps a value set after the type is already radio' do
    expect(probe("i.setAttribute('type', 'radio'); i.value = 'picked';"))
      .to eq('attr' => 'picked', 'idl' => 'picked', 'sel' => true)
  end

  it 'drops a non-numeric value when changed to type=number' do
    # text "abc" → number re-sanitizes the live value to "".
    result = session.evaluate_script(<<~JS)
      (function () {
        const i = document.createElement('input');
        i.value = 'abc';
        i.setAttribute('type', 'number');
        return i.value;
      })()
    JS
    expect(result).to eq('')
  end

  # …and a CLEAN value is the element's too, not its attribute read again: the attribute's value sanitized for the type it
  # had, then for each type it takes (HTML "the value sanitization algorithm" of the type change steps), until the
  # attribute itself changes or the form is reset — or a script writes it, the value it holds too, which makes it dirty.
  # Chrome gives each figure here (measured 2026-12-21); Firefox reads the attribute again after every type change,
  # where HTML keeps the value.
  it 'keeps what a type change sanitized out of a clean value' do
    result = session.evaluate_script(<<~JS)
      (function () {
        const form = document.body.appendChild(document.createElement('form'));
        const make = (v) => { const i = form.appendChild(document.createElement('input')); i.setAttribute('value', v); return i; };
        const out = {};
        let i = make('hello'); i.type = 'number'; i.type = 'text'; out.text = i.value; out.default = i.defaultValue;
        i = make('hello'); i.setAttribute('type', 'number'); i.setAttribute('type', 'text'); out.attribute = i.value;
        i = make('5'); i.type = 'number'; i.type = 'text'; out.kept = i.value;
        i = make(' a '); i.type = 'email'; i.type = 'text'; out.email = i.value;
        i = make('hello'); i.type = 'color'; i.type = 'text'; out.color = i.value;
        i = make('hello'); i.type = 'range'; i.type = 'text'; out.range = i.value;
        i = make('hello'); i.type = 'number'; i.type = 'checkbox'; i.type = 'text'; out.via_checkbox = i.value;
        i = make('hello'); i.type = 'number'; i.type = 'text'; i.defaultValue = 'q'; out.set_again = i.value;
        i = make('hello'); i.type = 'number'; i.setAttribute('value', 'abc'); i.type = 'text'; out.set_while_number = i.value;
        i = make('hello'); i.type = 'number'; i.type = 'text'; form.reset(); out.reset = i.value;
        i = make('hello'); i.type = 'number'; const c = i.cloneNode(); c.type = 'text'; out.clone = c.value;
        c.setAttribute('value', 'z'); out.clone_set = c.value;
        i = make('hello'); i.type = 'number'; i.type = 'text'; i.value = ''; i.setAttribute('value', 'world'); out.written = i.value;
        return out;
      })()
    JS
    expect(result).to eq(
      'text'             => '',
      'default'          => 'hello',
      'attribute'        => '',
      'kept'             => '5',
      'email'            => 'a',
      'color'            => '#000000',
      'range'            => '50',
      'via_checkbox'     => 'hello',
      'set_again'        => 'q',
      'set_while_number' => '',
      'reset'            => 'hello',
      'clone'            => '',
      'clone_set'        => 'z',
      'written'          => ''
    )
  end
end
