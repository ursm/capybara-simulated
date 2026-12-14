# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The url an `<a>`'s `href` is (hyperlinks.rs), read and written a component at a time, and a `<base>`'s own.
RSpec.describe "a hyperlink element's url" do
  let(:session) {
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!DOCTYPE html><base href="http://example.test/dir/">']] }).tap {|s| s.visit '/' }
  }

  # The attribute `component = value` leaves behind.
  def set(href, component, value)
    session.evaluate_script(<<~JS, href, component, value)
      ((href, component, value) => {
        const a = document.createElement('a');
        a.setAttribute('href', href);
        a[component] = value;
        return a.getAttribute('href');
      })(...arguments)
    JS
  end

  it 'writes the url back as the attribute, as it was where the setter refuses the value' do
    expect(set('a b', 'search', '?q é')).to eq('http://example.test/dir/a%20b?q%20%C3%A9')
    expect(set('MAILTO:a', 'hash', 'x')).to eq('mailto:a#x')
    expect(set('a b', 'port', 'x')).to eq('http://example.test/dir/a%20b')
    expect(set('a b', 'protocol', '1')).to eq('http://example.test/dir/a%20b')
  end

  # (…HTML: "If url is null or url has an opaque path, then return" — and for a username, password or port, "cannot have a
  # username/password/port". Chrome rewrites the attribute for a username and a password all the same.)
  it 'leaves the attribute alone where the component is none the url can have' do
    expect(%w[host hostname pathname port].map {|component| set('mailto: a b', component, 'x') }.uniq).to eq(['mailto: a b'])
    expect(set('MAILTO:x', 'username', 'u')).to eq('MAILTO:x')
    expect(set('file:///A B', 'password', 'p')).to eq('file:///A B')
    expect(set('http://[ x', 'hash', 'h')).to eq('http://[ x')
  end

  it 'reads the attribute where it is no URL, and a base against the document, not itself' do
    expect(session.evaluate_script(<<~JS)).to eq([['', ':', ''], ['http://[ x', ':', ''], 'http://www.example.com/x/y', 'http://['])
      (() => {
        const made = (tag, href) => {
          const el = document.createElement(tag);
          if (href !== undefined) el.setAttribute('href', href);
          return el;
        };
        const read = (a) => [a.href, a.protocol, a.host];
        return [read(made('a')), read(made('a', 'http://[ x')), made('base', 'x/y').href, made('base', 'http://[').href];
      })()
    JS
  end
end
