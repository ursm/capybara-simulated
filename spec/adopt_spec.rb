# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# DOM "adopt" (§4.5), the engine's (adopt.rs). Each result is headless Chrome's too.
RSpec.describe 'adopting a node into another document' do
  def log_of(script)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!doctype html><meta charset=utf-8><body><script>window.__log = []; #{script}</script>
    HTML
    session.visit '/'
    session.evaluate_script('__log')
  end

  # A template's contents are adopted by its adopting steps, which run as the walk comes to the template: the custom
  # elements in them are called back after the ones before it and ahead of the ones after it.
  it 'calls the adopted custom elements back in shadow-including tree order, template contents in their place' do
    expect(log_of(<<~JS)).to eq(['a true', 'b false', 'd false', 'c true'])
      const other = document.implementation.createHTMLDocument('');
      for (const name of ['a', 'b', 'c', 'd']) {
        customElements.define('x-' + name, class extends HTMLElement {
          adoptedCallback(from, to) { __log.push(`${name} ${to === other}`); }
        });
      }
      const [a, b, c, d] = ['a', 'b', 'c', 'd'].map((name) => document.createElement('x-' + name));
      const outer = document.createElement('template'), inner = document.createElement('template');
      outer.content.append(b, inner);
      inner.content.append(d);
      a.append(outer, c);
      __log.length = 0;
      other.adoptNode(a);
    JS
  end

  # (…the draft's, since it dropped the exception for a fragment with a host)
  it "adopts a template's contents handed to adoptNode" do
    expect(log_of(<<~JS)).to eq([false, true, true, 1])
      const contents = document.createElement('template').content;
      const text = contents.appendChild(new Text('hi'));
      __log.push(contents.ownerDocument === document);
      document.adoptNode(contents);
      __log.push(contents.ownerDocument === document, text.ownerDocument === document, contents.childNodes.length);
    JS
  end

  it 'adopts templates nested deeper than a stack goes' do
    expect(log_of(<<~JS)).to eq([true, true])
      const other = document.implementation.createHTMLDocument('');
      const outer = document.createElement('template');
      let inner = outer;
      for (let i = 0; i < 40_000; i++) inner = inner.content.appendChild(document.createElement('template'));
      other.adoptNode(outer);
      const inert = document.createElement('template');
      other.adoptNode(inert);
      __log.push(outer.ownerDocument === other, inner.ownerDocument === inert.content.ownerDocument);
    JS
  end
end
