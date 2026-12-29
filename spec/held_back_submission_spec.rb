# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A form a browser does not submit, a control of it being invalid, said in the message of the wait that fails for its answer: the
# first control that held it back and its validation message, in a line under Capybara's own.
RSpec.describe 'a submission held back by an invalid control' do
  let(:session) {
    form = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <form id=f action='/done'><input name=title value=x><input name='user[email]' id=email required><button>Save</button></form>
      <button id=other type=button>Other</button><a href='/next'>Next</a>
    HTML
    simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/framed' ? "<!DOCTYPE html><iframe src='/'></iframe>" : form
      body = '<!DOCTYPE html><p>Done' if %w[/done /next].include?(env['PATH_INFO'])
      [200, {'content-type' => 'text/html'}, [body]]
    }).tap {|s| s.visit '/' }
  }
  let(:line) { 'The form was not submitted: "user[email]" is invalid (Please fill out this field.)' }

  def failure_of(session, wait: 0.2)
    yield session, wait
    raise 'found'
  rescue Capybara::ElementNotFound => e
    e
  end
  def find_failure(session) = failure_of(session) {|s, wait| s.find('.saved', wait: wait) }

  it 'is told by a find that fails for its answer, its error the same' do
    session.click_button 'Save'
    error = find_failure(session)
    expect(error).to be_an_instance_of(Capybara::ElementNotFound)
    expect(error.message).to eq("Unable to find css \".saved\"\n#{line}")
    expect(find_failure(session).message).to end_with(line)
  end

  it 'is told where the submission was asked with Enter, by a matcher, with no wait, and in a frame' do
    session.find('#email').send_keys :enter
    expect(failure_of(session) {|s, wait| s.assert_text 'Saved', wait: wait }.message).to end_with("\n#{line}")
    expect(failure_of(session) {|s, _| s.find('.saved', wait: 0) }.message).to end_with("\n#{line}")

    session.visit '/framed'
    session.within_frame do
      session.click_button 'Save'
      expect(find_failure(session).message).to end_with("\n#{line}")
    end
  end

  it 'is told in a pop-up it was asked in, and in no other window' do
    popup = session.window_opened_by { session.execute_script "open('/')" }
    session.within_window(popup) do
      session.click_button 'Save'
      expect(find_failure(session).message).to end_with("\n#{line}")
    end
    expect(find_failure(session).message).not_to include('submitted')
  end

  it "has the page's own message, on one line" do
    session.execute_script "document.getElementById('email').setCustomValidity('No\\n such   user')"
    session.click_button 'Save'
    expect(find_failure(session).message.lines.last).to eq('The form was not submitted: "user[email]" is invalid (No such user)')
  end

  it 'is told of no other failure' do
    expect(find_failure(session).message).not_to include('submitted')

    # …the test having gone on with the page
    session.click_button 'Save'
    session.click_button 'Other'
    expect(find_failure(session).message).not_to include('submitted')

    # …another page's
    session.click_button 'Save'
    session.visit '/next'
    expect(find_failure(session).message).not_to include('submitted')
    session.visit '/'
    session.click_button 'Save'
    session.execute_script "location.href = '/next'"
    expect(find_failure(session).message).not_to include('submitted')

    # …the form taken away, or submitted by the page's script
    session.visit '/'
    session.click_button 'Save'
    session.execute_script "document.getElementById('f').remove()"
    expect(find_failure(session).message).not_to include('submitted')
    session.visit '/'
    session.execute_script "f.onsubmit = (e) => e.preventDefault()"
    session.click_button 'Save'
    session.execute_script "email.value = 'a@b.test'; f.requestSubmit()"
    expect(find_failure(session).message).not_to include('submitted')

    # …the field valid by now, or the page visited again though the document stays
    session.visit '/'
    session.click_button 'Save'
    session.execute_script "email.value = 'a@b.test'"
    expect(find_failure(session).message).not_to include('submitted')
    session.execute_script "email.value = ''"
    session.click_button 'Save'
    session.visit '/#f'
    expect(find_failure(session).message).not_to include('submitted')

    # …one found too often, or the validation asked by a script alone
    session.visit '/'
    session.click_button 'Save'
    expect(failure_of(session) {|s, wait| s.find('input', wait: wait) }.message).not_to include('submitted')
    session.visit '/'
    session.execute_script 'f.requestSubmit()'
    expect(find_failure(session).message).not_to include('submitted')
  end

  it 'leaves an error rescued before it alone' do
    earlier = find_failure(session)
    begin
      raise earlier
    rescue Capybara::ElementNotFound
      session.click_button 'Save'
      session.has_xpath?(XPath.descendant(:p)[XPath.string.n.is('x')], wait: 0)
      session.driver.wait?
    end
    expect(earlier.message).to eq('Unable to find css ".saved"')
  end
end
