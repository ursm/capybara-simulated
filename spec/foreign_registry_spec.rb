# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A custom element registry a page names for a node: a scoped one, or its document's own — another window's is refused
# (DOM §4.5 "flatten element creation options", importNode, attachShadow; Chrome the same).
RSpec.describe 'a custom element registry given to a node' do
  def read(expression)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><body><iframe></iframe></body>']] })
    session.visit '/'
    session.evaluate_script(<<~JS)
      (() => {
        const other = document.querySelector('iframe').contentWindow.customElements, inert = new Document(), scoped = new CustomElementRegistry();
        const attempt = (fn) => { try { fn(); return 'ok'; } catch (e) { return e.name; } };
        const everywhere = (doc, customElementRegistry) => [
          () => doc.createElement('a-b', {customElementRegistry}),
          () => doc.createElementNS('http://www.w3.org/1999/xhtml', 'a-b', {customElementRegistry}),
          () => doc.importNode(document.body, {customElementRegistry}),
          () => doc.importNode(document.createElement('div')).attachShadow({mode: 'open', customElementRegistry})
        ].map(attempt);
        #{expression}
      })()
    JS
  end

  it "refuses another window's" do
    expect(read('return everywhere(document, other)')).to eq(['NotSupportedError'] * 4)
  end

  it "refuses the window's for a document without one" do
    expect(read('return everywhere(inert, customElements)')).to eq(['NotSupportedError'] * 4)
  end

  it "takes the document's own, and a scoped one anywhere" do
    expect(read('return [...everywhere(document, customElements), ...everywhere(document, scoped), ...everywhere(inert, scoped)]')).to eq(['ok'] * 12)
  end

  it 'refuses one beside the name of a customized built-in' do
    expect(read("return [attempt(() => document.createElement('p', {is: 'a-b', customElementRegistry: scoped})), attempt(() => document.createElement('p', {is: 'a-b'}))]")).to eq(%w[NotSupportedError ok])
  end

  it "maps the registries of an import by its document's, the fallback for none" do
    expect(read(<<~JS)).to eq([true, true, true, true, true])
      const template = document.createElement('template');
      template.innerHTML = '<a-b></a-b>';
      const imported = (doc, node, options) => doc.importNode(node, options).firstChild.customElementRegistry;
      return [
        imported(document, template.content, true) === customElements,
        imported(document, template.content, {customElementRegistry: customElements}) === customElements,
        imported(document, template.content, {customElementRegistry: scoped}) === scoped,
        imported(document, document.body, {customElementRegistry: scoped}) === customElements,
        imported(inert, document.body, true) === null
      ];
    JS
  end

  it "attaches a shadow root of the scoped registry its host's document has" do
    expect(read(<<~JS)).to eq([true, true, true, true, true])
      const doc = document.implementation.createHTMLDocument('');
      scoped.initialize(doc);
      doc.body.setHTMLUnsafe('<div><template shadowrootmode=open><b></b></template></div>');
      const declared = doc.body.firstChild.shadowRoot;
      return [
        doc.createElement('div').attachShadow({mode: 'open'}).customElementRegistry === scoped,
        doc.createElement('div').attachShadow({mode: 'open', customElementRegistry: null}).customElementRegistry === null,
        document.createElement('div').attachShadow({mode: 'open'}).customElementRegistry === customElements,
        declared.customElementRegistry === scoped, declared.firstChild.customElementRegistry === scoped
      ];
    JS
  end

  # (…DOM "clone a node" passes no fallback registry into a shadow tree, and attaches the root with the registry its
  # source has)
  it 'imports a shadow tree without a registry as it is' do
    expect(read(<<~JS)).to eq([true, true, true, true, true, true])
      const host = inert.createElementNS('http://www.w3.org/1999/xhtml', 'div');
      host.attachShadow({mode: 'open', clonable: true}).innerHTML = '<a-b></a-b>';
      const registries = (el) => [el, el.shadowRoot, el.shadowRoot.firstChild].map((node) => node.customElementRegistry);
      const [own, root, inside] = registries(document.importNode(host, true));
      const copy = document.importNode(host, {customElementRegistry: scoped});
      const [given, kept] = registries(copy);
      return [own === customElements, root === null, inside === null, given === scoped, kept === null, registries(document.adoptNode(host)).every((r) => r === customElements)];
    JS
  end
end
