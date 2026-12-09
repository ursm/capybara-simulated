# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `validationMessage`: HTML asks for a suitable message wherever a candidate for constraint validation suffers from a
# constraint, so every constraint has one — the user agent's own words, here Chrome's (en-US), measured against
# headless Chrome 2026-12-09: the first constraint in Chrome's order (bad input, valueMissing, typeMismatch,
# patternMismatch, tooLong, tooShort, rangeUnderflow, rangeOverflow, stepMismatch), a value in it written as Chrome
# writes it. A range of one value has its own words, and so has a reversed one: a time's, which accepts what lies
# outside it (13:00 within 12:00 to 10:00 suffers nothing — Chrome words a message there all the same, which HTML's
# "empty when not suffering" overrules), and any other type's, which accepts nothing.
RSpec.describe 'validationMessage' do
  let(:page) {
    <<~HTML
      <!doctype html><meta charset="utf-8"><div id="f">
      <input type="number" min="5" value="3"><input type="number" max="-0.25" value="3"><input type="number" min="1e21" value="3">
      <input type="number" step="2" min="1" value="4"><input type="number" step="2" min="1" max="4" value="4">
      <input type="number" step="0.1" min="0" value="0.15"><input type="number" step="2" value="3">
      <input type="date" min="2020-01-05" value="2020-01-01"><input type="date" max="2020-01-05" value="2020-02-01">
      <input type="time" min="13:05:30.25" value="09:00"><input type="time" step="900" min="10:00" value="10:07">
      <input type="month" min="2020-05" value="2020-01"><input type="week" step="2" min="2020-W52" value="2020-W53">
      <input type="datetime-local" min="2020-01-05T00:00:30" value="2020-01-01T10:00">
      <input type="email" value="abc"><input type="email" value="a@"><input type="email" value="@b">
      <input type="email" value="a b@c"><input type="email" value="a@@c"><input type="email" value="a@c.">
      <input type="email" value="a@-c"><input type="email" multiple value="a@b,"><input type="url" value="abc">
      <input pattern="[0-9]+" value="abc"><input type="checkbox" required><input type="radio" name="r" required>
      <input type="file" multiple required><select required><option value="">x</select><textarea required></textarea>
      <input type="number" min="5" max="5" value="3"><input type="time" min="10:00" max="10:00" value="11:00">
      <input type="number" min="5" max="3" value="7"><input type="month" min="2020-05" max="2020-01" value="2020-07">
      <input type="time" min="12:00" max="10:00" value="11:00"><input type="time" min="12:00" max="10:00" value="13:00">
      </div>
      <input id="short" minlength="5"><input id="long" maxlength="3" value="abcdef"><input id="n" type="number">
    HTML
  }

  it "is the user agent's message for the first constraint suffered from" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    got = session.evaluate_script("[...document.querySelectorAll('#f > *')].map((e) => e.validationMessage)")
    expect(got).to eq([
      'Value must be greater than or equal to 5.',
      'Value must be less than or equal to -0.25.',
      'Value must be greater than or equal to 1e+21.',
      'Please enter a valid value. The two nearest valid values are 3 and 5.',
      'Please enter a valid value. The nearest valid value is 3.',
      'Please enter a valid value. The two nearest valid values are 0.1 and 0.2.',
      '',
      'Value must be 01/05/2020 or later.',
      'Value must be 01/05/2020 or earlier.',
      "Value must be 1:05:30.250\u202FPM or later.",
      "Please enter a valid value. The two nearest valid values are 10:00\u202FAM and 10:15\u202FAM.",
      'Value must be May 2020 or later.',
      'Please enter a valid value. The two nearest valid values are Week 52, 2020 and Week 01, 2021.',
      "Value must be 01/05/2020, 12:00:30\u202FAM or later.",
      "Please include an '@' in the email address. 'abc' is missing an '@'.",
      "Please enter a part following '@'. 'a@' is incomplete.",
      "Please enter a part followed by '@'. '@b' is incomplete.",
      "A part followed by '@' should not contain the symbol ' '.",
      "A part following '@' should not contain the symbol '@'.",
      "'.' is used at a wrong position in 'c.'.",
      'Please enter an email address.',
      'Please enter a non-empty email address.',
      'Please enter a URL.',
      'Please match the requested format.',
      'Please check this box if you want to proceed.',
      'Please select one of these options.',
      'Please select one or more files.',
      'Please select an item in the list.',
      'Please fill out this field.',
      'Value must be 5.',
      "Value must be 10:00\u202FAM.",
      'Minimum value (5) must be less than the maximum value (3).',
      'Minimum date (May 2020) must come before Maximum date (January 2020).',
      "Value must be between 12:00\u202FPM and 10:00\u202FAM.",
      ''
    ])
  end

  # …and the constraints only a user's edit makes a control suffer from: a length (Chrome: "1 character", but
  # "characters" for a too long one, whatever its length) and a number field's bad input.
  it "words the constraints a user's edit brings" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    session.find('#short').send_keys('a')
    one = session.evaluate_script("document.getElementById('short').validationMessage")
    session.find('#short').send_keys('b')
    two = session.evaluate_script("document.getElementById('short').validationMessage")
    session.find('#long').send_keys(:end, :backspace)
    session.find('#n').send_keys('1-')
    got = session.evaluate_script("['long', 'n'].map((id) => document.getElementById(id).validationMessage)")
    expect([one, two, *got]).to eq([
      'Please lengthen this text to 5 characters or more (you are currently using 1 character).',
      'Please lengthen this text to 5 characters or more (you are currently using 2 characters).',
      'Please shorten this text to 3 characters or less (you are currently using 5 characters).',
      'Please enter a number.'
    ])
  end

  # A number field holds the text its keystroke filter takes — Chrome's: a digit, one `.` and one exponent, a sign
  # anywhere before the exponent and right after its `e` — whether or not it is a number; its value is that number or
  # "", and text that is none suffers from bad input (HTML §4.10.5.1.12: the user agent may let the user enter it). Each
  # figure is Chrome's (Playwright, 2026-12-09); Firefox, which filters nothing, agrees wherever Chrome takes the keys.
  it "keeps what a user types into a number field, bad input and all" do
    keys = ['1-', '--1', '1e+1+', '1.2.3', 'abc', '1x', '+1', '-1e+5-2']
    html = "<!doctype html><meta charset=\"utf-8\">#{keys.each_index.map {|i| %(<input type="number" id="n#{i}">) }.join}"
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    session.visit '/'
    keys.each_with_index {|k, i| session.find("#n#{i}").send_keys(k) }
    got = session.evaluate_script("[...document.querySelectorAll('input')].map((e) => [e.value, e.validity.badInput])")
    expect(got).to eq([
      ['', true], ['', true], ['1e+1', false], ['1.23', false], ['', false], ['1', false], ['1', false], ['-1e+52', false]
    ])
  end
end
