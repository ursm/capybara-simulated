# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A selector that is none — CSS that does not parse, XPath that does not, or names a prefix nothing binds — fails the
# find at once, as Selenium's InvalidSelectorError does: an empty answer would wait out Capybara's whole wait time and
# then blame the page, and pass every negative assertion whatever the page holds. And the page's own SyntaxError is in a
# browser's words (Chrome's), with nothing of the driver's in them.
RSpec.describe 'an invalid selector' do
  let(:app) {
    ->(_env) {
      body = <<~HTML
        <!doctype html><meta charset=utf-8>
        <ul id=list><li class=item>a</li></ul>
        <div id=host></div>
      HTML
      [200, {'content-type' => 'text/html'}, [body]]
    }
  }

  def session_at_page
    simulated_session(app).tap {|s| s.visit '/' }
  end

  it 'raises from a CSS find at once, in the words the page would get, and Capybara does not retry it' do
    session = session_at_page
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    expect { session.find(:css, 'li[data-id=1 2]', wait: 3) }.to raise_error(
      Capybara::Simulated::InvalidSelector,
      "invalid selector: Failed to execute 'querySelectorAll' on 'Document': 'li[data-id=1 2]' is not a valid selector."
    )
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 1
  end

  it 'fails a negative assertion instead of passing it' do
    session = session_at_page
    expect { session.assert_no_selector(:css, '.item:has(') }.to raise_error(Capybara::Simulated::InvalidSelector)
  end

  it 'raises from a find scoped to an element, naming the Element' do
    session = session_at_page
    list = session.find(:css, '#list')
    expect { list.find(:css, 'li[', wait: 0) }.to raise_error(
      Capybara::Simulated::InvalidSelector, /Failed to execute 'querySelectorAll' on 'Element': 'li\[' is not a valid selector\./
    )
  end

  it 'raises from an XPath find that does not parse, or names a prefix nothing binds' do
    session = session_at_page
    expect { session.find(:xpath, '//li[', wait: 0) }.to raise_error(
      Capybara::Simulated::InvalidSelector, %r{The string '//li\[' is not a valid XPath expression}
    )
    expect { session.find(:xpath, '//svg:rect', wait: 0) }.to raise_error(
      Capybara::Simulated::InvalidSelector, /unresolvable namespace prefixes/
    )
  end

  it 'still answers a valid selector that matches nothing as nothing' do
    session = session_at_page
    expect(session).to have_no_css('li.missing')
    expect(session).to have_no_xpath('//li[@class="missing"]')
  end

  it "throws the page's SyntaxError in a browser's words" do
    session = session_at_page
    got = session.evaluate_script(<<~JS)
      (() => {
        const shadow = document.getElementById('host').attachShadow({mode: 'open'});
        const el = document.querySelector('li');
        const probes = [
          () => document.querySelector('div['),
          () => document.querySelectorAll('div['),
          () => el.querySelector('div['),
          () => document.createDocumentFragment().querySelectorAll('div['),
          () => shadow.querySelector('div['),
          () => el.matches('div['),
          () => el.webkitMatchesSelector('div['),
          () => el.closest('div[')
        ];
        return probes.map((probe) => {
          try { probe(); return 'no throw'; } catch (e) { return e.name + ' | ' + e.message; }
        });
      })()
    JS
    # Chrome 159's words, measured on this probe (2026-12-20).
    expect(got).to eq([
      "SyntaxError | Failed to execute 'querySelector' on 'Document': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'querySelectorAll' on 'Document': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'querySelector' on 'Element': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'querySelectorAll' on 'DocumentFragment': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'querySelector' on 'DocumentFragment': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'matches' on 'Element': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'webkitMatchesSelector' on 'Element': 'div[' is not a valid selector.",
      "SyntaxError | Failed to execute 'closest' on 'Element': 'div[' is not a valid selector."
    ])
  end
end
