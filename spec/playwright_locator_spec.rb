# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `with_playwright_page`'s Locator: `first` and `all` are the selector's matches in document order, as Playwright's
# `nth(i)` picks them — not each element that is first (or i-th) of its type among its siblings.
RSpec.describe 'the Playwright page shim' do
  let(:app) {
    ->(_env) {
      body = '<!doctype html><meta charset=utf-8><div><p class=x>a</p></div><div><p class=x>b</p><p class=x>c</p></div>'
      [200, {'content-type' => 'text/html'}, [body]]
    }
  }

  it 'picks the matches by their place among the matches' do
    session = simulated_session(app)
    session.visit '/'
    allow(Capybara).to receive(:current_session).and_return(session)
    got = nil
    session.driver.with_playwright_page do |pw|
      xs = pw.locator('.x')
      got = [xs.count, xs.first.text_content, xs.first.count, xs.all.map(&:text_content)]
    end
    expect(got).to eq([3, 'a', 1, %w[a b c]])
  end
end
