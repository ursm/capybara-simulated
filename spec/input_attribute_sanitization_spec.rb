require 'capybara/simulated'
require_relative 'support/session_teardown'

# An attribute an input's value sanitization reads besides the value — a range's `min`, `max` and `step`, an e-mail
# input's `multiple` — changing SETS the element's value to what the sanitization makes of it, clean or dirty (HTML: a
# range "suffering from an overflow" must "set the element's value to" the maximum, …; "When the multiple attribute is
# set or removed, the user agent must run the value sanitization algorithm"): an attribute that changes back finds the
# value the first change made, not the `value` attribute read again.
#
# Chrome 159 gives every figure here (measured 2026-12-21). Firefox 162 the same, but where it reads the `value`
# attribute again, against HTML: `range_text` 150 (a value-to-value type change keeps the element's value) and
# `email_single` "a@b.c , d@e.f"; and `attribute_again` 30, the attribute set to the value it had ignored (HTML: "When
# the value content attribute is added, set, or removed"). Before, a value was read again from its `value` attribute
# against the attributes as they stood: `max_raised` 150, `range_text` 150, `max_back` 40, `dirty_max_back` 45,
# `min_back` 10, `step_back` 7, `clone_max_back` 40, `email_single` as Firefox's.
RSpec.describe 'an input value sanitized again as its attributes change' do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] })
  }

  it 'keeps the value a range clamped or snapped, and an e-mail address list joined' do
    session.visit '/'
    result = session.evaluate_script(<<~JS)
      (function () {
        const out = {};
        const range = (setup) => { const i = document.createElement('input'); i.type = 'range'; setup(i); return i; };
        let i = document.createElement('input');
        i.setAttribute('value', '150'); i.type = 'range'; out.made_range = i.value;
        i.max = '200'; out.max_raised = i.value;
        i.type = 'text'; out.range_text = i.value;
        i = range((i) => { i.max = '50'; i.setAttribute('value', '40'); });
        i.max = '30'; out.max_lowered = i.value;
        i.max = '60'; out.max_back = i.value;
        i.setAttribute('value', '40'); out.attribute_again = i.value;
        i = range((i) => { i.max = '50'; i.value = '45'; });
        i.max = '30'; i.max = '60'; out.dirty_max_back = i.value;
        i = range((i) => { i.setAttribute('value', '10'); });
        i.min = '20'; i.min = '0'; out.min_back = i.value;
        i = range((i) => { i.min = '0'; i.setAttribute('value', '7'); });
        i.step = '5'; i.step = '1'; out.step_back = i.value;
        i = range((i) => { i.max = '30'; i.setAttribute('value', '40'); });
        const clone = i.cloneNode(); clone.max = '60'; out.clone_max_back = clone.value;
        const form = document.body.appendChild(document.createElement('form'));
        i = form.appendChild(range((i) => { i.max = '50'; i.setAttribute('value', '40'); }));
        i.max = '30'; form.reset(); out.reset = i.value;
        i.max = '60'; out.reset_max_back = i.value;
        i = range((i) => { i.max = '50'; i.setAttribute('value', '80'); });
        i.removeAttribute('max'); out.max_removed = i.value;
        i = range((i) => { i.setAttribute('value', '500'); });
        i.setAttribute('max', '1000'); out.value_then_max = i.value;
        i = document.createElement('input'); i.type = 'number'; i.setAttribute('value', '150');
        i.max = '100'; i.max = '200'; out.number = i.value;
        i = document.createElement('input'); i.type = 'email'; i.setAttribute('value', ' a@b.c , d@e.f ');
        out.email = i.value;
        i.multiple = true; out.email_multiple = i.value;
        i.multiple = false; out.email_single = i.value;
        return out;
      })()
    JS
    expect(result).to eq(
      'made_range'      => '100',
      'max_raised'      => '100',
      'range_text'      => '100',
      'max_lowered'     => '30',
      'max_back'        => '30',
      'attribute_again' => '40',
      'dirty_max_back'  => '30',
      'min_back'        => '20',
      'step_back'       => '5',
      'clone_max_back'  => '30',
      'reset'           => '30',
      'reset_max_back'  => '30',
      'max_removed'     => '50',
      'value_then_max'  => '100',
      'number'          => '150',
      'email'           => 'a@b.c , d@e.f',
      'email_multiple'  => 'a@b.c,d@e.f',
      'email_single'    => 'a@b.c,d@e.f'
    )
  end
end
