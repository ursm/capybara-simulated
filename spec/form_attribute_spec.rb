# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What an element's `form` and an input's `list` answer (element_state.rs `form_attribute`, `list_attribute`), and what may
# submit a form.
RSpec.describe 'form owners, datalists and submitters' do
  def session_with(body)
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ["<!DOCTYPE html>#{body}"]] }).tap {|s| s.visit '/' }
  end

  # (…HTML: null where the labeled control "is not a form-associated element", as a meter is not — Chrome too)
  it "answers a label's and a legend's `form` as the form of what they are of" do
    session = session_with(<<~HTML)
      <form id=a><label id=l1 for=x></label><label id=l2><meter></meter></label><label id=l3></label></form>
      <form id=b><fieldset><legend id=g1></legend><div><legend id=g2></legend></div></fieldset></form><input id=x form=b>
    HTML
    expect(session.evaluate_script('[l1, l2, l3, g1, g2].map((el) => el.form && el.form.id)')).to eq(['b', nil, nil, 'b', nil])
    expect(session.evaluate_script('[l1.control.id, l2.control.localName, l3.control]')).to eq(['x', 'meter', nil])
  end

  it "answers an input's `list` as the datalist of its own tree, where its type takes one" do
    session = session_with('<datalist id=d></datalist><div id=e></div><input list=d><input list=d type=password><input list=e><input list=none><input list=""><div id=h></div>')
    expect(session.evaluate_script(<<~JS)).to eq(['d', nil, nil, nil, nil, nil, true])
      (() => {
        const root = h.attachShadow({mode: 'open'});
        root.innerHTML = '<input list=d>';
        const outside = root.firstChild.list;
        root.append(Object.assign(document.createElement('datalist'), {id: 'd'}));
        return [...[...document.querySelectorAll('input')].map((i) => i.list && i.list.id), outside, root.firstChild.list === root.lastChild];
      })()
    JS
  end

  it 'takes no submitter but a submit button of the form' do
    session = session_with('<form id=f><input id=t><button type=button id=p></button><button id=s></button></form><button id=o></button>')
    expect(session.evaluate_script(<<~JS)).to eq([%w[TypeError TypeError NotFoundError none], %w[TypeError TypeError NotFoundError none]])
      (() => {
        f.addEventListener('submit', (e) => e.preventDefault());
        const name = (step) => { try { step(); return 'none'; } catch (e) { return e.name; } };
        const each = (step) => [t, p, o, s].map((el) => name(() => step(el)));
        return [each((el) => f.requestSubmit(el)), each((el) => new FormData(f, el))];
      })()
    JS
  end
end
