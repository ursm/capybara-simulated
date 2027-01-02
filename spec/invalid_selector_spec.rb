# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A selector that is none — CSS that does not parse, XPath that does not, or names a prefix nothing binds — fails the
# find with InvalidSelector, as Selenium's InvalidSelectorError does: an empty answer blamed the page, and passed every
# negative assertion whatever the page held. Capybara retries it as Selenium's (its own first try of a Symbol `text:`
# builds an XPath it cannot parse), so it raises at once on an idle page and after the wait on a busy one. And the
# page's own SyntaxError is in a browser's words (Chrome's), with nothing of the driver's in them.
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

  it 'raises from a CSS find at once on an idle page, in the words the page would get' do
    session = session_at_page
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    expect { session.find(:css, 'li[data-id=1 2]', wait: 3) }.to raise_error(
      Capybara::Simulated::InvalidSelector,
      "invalid selector: Failed to execute 'querySelectorAll' on 'Document': 'li[data-id=1 2]' is not a valid selector."
    )
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 1
  end

  it 'raises InvalidSelector, not ElementNotFound, once the wait on a busy page is over' do
    session = session_at_page
    session.execute_script('setInterval(() => {}, 50)')
    expect { session.find(:css, 'li[', wait: 0.3) }.to raise_error(Capybara::Simulated::InvalidSelector)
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

  it 'raises from an XPath find in a shadow root, which no XPath evaluates from' do
    session = session_at_page
    host = session.find(:css, '#host', visible: :all)
    session.execute_script("arguments[0].attachShadow({mode: 'open'}).innerHTML = '<p>x</p>'", host)
    expect { host.shadow_root.find(:xpath, './/p', wait: 0) }.to raise_error(
      Capybara::Simulated::InvalidSelector, /not a valid XPath context node/
    )
  end

  it 'raises from an XPath find whose value is no set of elements' do
    session = session_at_page
    expect { session.all(:xpath, 'count(//li)', wait: 0).to_a }.to raise_error(
      Capybara::Simulated::InvalidSelector, /'count\(\/\/li\)' is the number 1, not a set of elements/
    )
    expect { session.all(:xpath, '//li/text()', wait: 0).to_a }.to raise_error(
      Capybara::Simulated::InvalidSelector, /a node of type 3/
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

  # A pseudo-element matches no element, whatever follows an element-backed one (Chrome, Firefox) and whatever `::cue()` is of,
  # WebVTT §8.2.1 (Chrome; Firefox has `::cue` alone).
  it 'takes the selectors of pseudo-elements that may follow `::details-content`, and of a cue' do
    session = session_at_page
    selectors = {
      'p::details-content::before'        => 'p::details-content::before',
      'p::details-content:hover'          => 'p::details-content:hover',
      '::slotted(p)::details-content'     => '::slotted(p)::details-content',
      'video::cue'                        => 'video::cue',
      'video::cue(b,i.x)'                 => 'video::cue(b, i.x)',
      '::cue(:past)'                      => '::cue(:past)',
      'p::before::details-content'        => nil,
      '::cue(b i)'                        => nil,
      '::cue()'                           => nil,
      '::cue(::before)'                   => nil,
      '::cue(b)::before'                  => nil,
      '::cue(:not(a > b))'                => nil,
      '::cue(:has(b))'                    => nil,
      '::part(x)::cue'                    => '::part(x)::cue',
      '::part(x)::cue(b)'                 => nil,
      'p::details-content::cue(b)'        => nil,
      'li::before::marker'                => 'li::before::marker',
      'p::details-content::after::marker' => 'p::details-content::after::marker',
      'li::before::marker::marker'        => nil,
      'li::before::after'                 => nil,
      'li::marker::before'                => nil
    }
    got = session.evaluate_script(<<~JS)
      #{selectors.keys.to_json}.map((selector) => {
        const sheet = new CSSStyleSheet();
        let found = 'an error';
        try { found = document.querySelector(selector); } catch {}
        sheet.replaceSync(`${selector} { color: red }`);
        return [found, sheet.cssRules[0]?.selectorText ?? null, CSS.supports(`selector(${selector})`)];
      })
    JS
    expect(selectors.keys.zip(got).to_h).to eq(selectors.transform_values {|text| [text ? nil : 'an error', text, !text.nil?] })
  end

  # Chrome and Firefox alike.
  it "takes none of a cue's or of another pseudo-element for an element's" do
    expect(session_at_page.evaluate_script(<<~JS)).to eq([[true, false, false, false, false, false], Array.new(4, 'SyntaxError')])
      (() => {
        const e = document.body;
        const effect = (pseudoElement) => { try { return new KeyframeEffect(e, null, {pseudoElement}).pseudoElement; } catch (error) { return error.name; } };
        return [
          ['::before', '::cue(b)', '::cue(:past)', '::details-content::before', '::picker(select)::before', '::before::marker'].map((pseudo) => getComputedStyle(e, pseudo).length > 0),
          ['::cue', '::cue(b)', '::details-content::before', '::before::marker'].map(effect)
        ];
      })()
    JS
  end

  # (css-conditional-4: no support of a selector that holds an unknown `-webkit-` pseudo-element, which a sheet takes all the same:
  # Chrome 159 and Firefox 162. Of `::-webkit-scrollbar` and the like the two part, Chrome styling them and Firefox not: the driver,
  # which styles none of them, supports none)
  it 'supports no -webkit- pseudo-element it does not know, and takes one in a sheet' do
    expect(session_at_page.evaluate_script(<<~JS)).to eq([[false, '::-webkit-foo'], [false, '::-webkit-scrollbar'], [false, '::part(x)::-webkit-foo'], [true, '::placeholder'], [true, '::before']])
      ['::-webkit-foo', '::-webkit-scrollbar', '::part(x)::-webkit-foo', '::-webkit-input-placeholder', '::before'].map((selector) => {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(`${selector} { color: red }`);
        return [CSS.supports(`selector(${selector})`), sheet.cssRules[0].selectorText];
      })
    JS
  end

  # (CSS Nesting 1 §4: outside a style rule `&` is `:scope`; Chrome 159 and Firefox 162)
  it 'takes the nesting selector for the scope' do
    expect(session_at_page.evaluate_script(<<~JS)).to eq([1, 0, true, 'list', true, nil])
      [
        list.querySelectorAll('& > li').length, list.querySelectorAll('& > ul').length, list.matches('&'), list.closest('&').id,
        document.documentElement.matches(':not(& *)'), document.querySelector('::cue(&)')
      ]
    JS
  end
end
