# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Capybara's `Element#set` decides what to do by what the element is (keys.rs `set_plan`) — asked again once it is
# focused, as its focus handlers left it: an input one made a checkbox is clicked,
# an element one made read-only, or focused instead of it, is not written. An element of another namespace named `input`
# in an editing host is the host's content, typed into a key at a time as the host's — not given a value.
# A checkbox is clicked, not focused first: one its focus handler checks, the click unchecks (Chrome 159 and Firefox
# 162).
RSpec.describe 'Element#set' do
  def session_for(body)
    html = "<!DOCTYPE html><meta charset=\"utf-8\"><body>#{body}<script>window.log = []; " \
           "for (const t of ['keydown', 'input', 'change', 'keyup']) document.addEventListener(t, (e) => log.push(t), true);</script>"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  it 'decides what to do with the element as its focus handlers left it' do
    s = session_for(<<~HTML)
      <input type=checkbox id=c onfocus="this.checked = true">
      <input id=t onfocus="this.type = 'checkbox'">
      <div contenteditable id=h onfocus="document.getElementById('ro').focus()"><input id=ro readonly value=orig></div>
    HTML
    s.find('#c').set(true)
    s.find('#t').set(true)
    s.find('#h').set('x')
    expect(s.evaluate_script(<<~JS)).to eq([false, ['checkbox', true], 'orig'])
      [document.getElementById('c').checked,
       [document.getElementById('t').type, document.getElementById('t').checked],
       document.getElementById('ro').value]
    JS
  end

  it "types into another namespace's input in an editing host as the host's content" do
    s = session_for('<div contenteditable id=h></div><script>h.append(Object.assign(document.createElementNS("urn:x", "input"), {id: "i", textContent: "t"}))</script>')
    s.find('#i').set('ab')
    expect(s.evaluate_script("log.filter((t) => t === 'keydown').length")).to eq(2)
  end
  # Selenium's `set('')` is WebDriver's Element Clear, which does nothing to a field with no value that satisfies its
  # constraints: no event, the focus where it was (ChromeDriver 159, geckodriver 0.37.1). A required one, which
  # doesn't, geckodriver clears, as WebDriver says; ChromeDriver does not.
  it 'leaves a field with nothing to clear alone' do
    s = session_for('<input id=other><input id=e><textarea id=t></textarea><input type=number id=n><input id=r required>')
    s.find('#other').click
    s.find('#e').set('')
    s.find('#t').set('')
    s.find('#n').set('')
    expect(s.evaluate_script('[log.join(), document.activeElement.id]')).to eq(['', 'other'])

    s.find('#r').set('')
    expect(s.evaluate_script('log.join()')).to include('change')
  end

  # …the text it cleared typed again is a change, as the field loses the focus (both).
  it 'commits what is typed again after it cleared the field' do
    s = session_for('<input id=e value=abc><input id=after>')
    s.find('#e').set('')
    s.evaluate_script('log.splice(0)')
    s.find('#e').send_keys('abc')
    s.find('#after').click
    expect(s.evaluate_script("log.filter((t) => t === 'change').length")).to eq(1)
  end
end
