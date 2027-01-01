# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The HTML insertion methods (HTML "HTML insertion methods"): markup put into an element or a shadow root, or beside a node,
# with the HTML parser, sanitized by the safe ones and as their options say by those named Unsafe; `runScripts`; and Trusted
# Types' say of the options (`createParserOptions`). Chrome 159 has every figure here but where a comment says so; Firefox
# 162 has none of it but `setHTML()` and `setHTMLUnsafe()`.
RSpec.describe 'the HTML insertion methods' do
  def visit(body = '', policy: nil, type: 'text/html')
    page = type == 'text/html' ? "<!doctype html><meta charset=utf-8><body>#{body}" : body
    session = simulated_session(->(_env) {
      [200, {'content-type' => "#{type}; charset=utf-8", 'content-security-policy' => policy}.compact, [page]]
    })
    session.visit '/'
    session
  end

  # What `expression` answers, or the name of what it throws.
  def answer(session, expression)
    session.evaluate_script("(() => { try { return #{expression}; } catch (e) { return e.name; } })()")
  end

  {
    'setHTML' => ['p', '<p id="p"><i>1</i></p>'],
    'appendHTML' => ['p', '<p id="p">a<b id="c">c</b>z<i>1</i></p>'],
    'prependHTML' => ['p', '<p id="p"><i>1</i>a<b id="c">c</b>z</p>'],
    'beforeHTML' => ['c', '<p id="p">a<i>1</i><b id="c">c</b>z</p>'],
    'afterHTML' => ['c', '<p id="p">a<b id="c">c</b><i>1</i>z</p>'],
    'replaceWithHTML' => ['c', '<p id="p">a<i>1</i>z</p>']
  }.each do |method, (at, left)|
    it "puts markup where #{method} says" do
      session = visit('<p id=p>')
      session.execute_script("window.run = (name, at) => { p.innerHTML = 'a<b id=c>c</b>z'; window[at][name]('<i onclick=1>1</i>'); return p.outerHTML; }")

      expect(session.evaluate_script("run('#{method}', '#{at}')")).to       eq(left)
      expect(session.evaluate_script("run('#{method}Unsafe', '#{at}')")).to eq(left.sub('<i>', '<i onclick="1">'))
    end
  end

  it 'parses in the context of the parent, and beside a text or a comment too' do
    session = visit('<table><tbody id=t><tr id=r></table><p id=p>a<!--b-->')

    expect(answer(session, "(r.beforeHTML('<tr><td>x'), t.innerHTML)")).to eq('<tr><td>x</td></tr><tr id="r"></tr>')
    expect(answer(session, "(p.firstChild.afterHTML('<i></i>'), p.lastChild.replaceWithHTML('<b></b>'), p.innerHTML)")).to eq('a<i></i><b></b>')
    expect(answer(session, "'beforeHTML' in document.implementation.createDocumentType('a', '', '')")).to be(false)
  end

  it "takes a template for its contents, and a shadow root's host for the context" do
    session = visit('<template id=t><u></u></template><div id=h></div>')

    expect(answer(session, "(t.prependHTML('<i></i>'), t.content.lastChild.afterHTML('<b></b>'), t.innerHTML)")).to eq('<i></i><u></u><b></b>')
    expect(answer(session, <<~JS)).to eq('<b></b><s></s><i></i>')
      (() => {
        const root = h.attachShadow({mode: 'open'});
        root.setHTML('<s></s>');
        root.firstChild.beforeHTML('<b></b>');
        root.appendHTMLUnsafe('<i></i>');
        return root.innerHTML;
      })()
    JS
  end

  it 'does nothing beside a node of no parent, and refuses what gives the parser no context' do
    session = visit
    beside  = ->(parent) { answer(session, "(() => { const n = document.createElement('i'), p = #{parent}; p.append(n); n.afterHTML('x'); return p.childNodes.length; })()") }

    expect(answer(session, "document.createElement('i').beforeHTML('x') ?? 'nothing'")).to eq('nothing')
    expect(beside.call("document.createElement('p')")).to                                  eq(2)
    expect(beside.call('new DocumentFragment')).to                                         eq('HierarchyRequestError')
    expect(beside.call("document.createElement('template')")).to                           eq('HierarchyRequestError')
    expect(beside.call("document.createElement('html')")).to                               eq('HierarchyRequestError')
    expect(answer(session, "document.documentElement.beforeHTML('x')")).to                 eq('HierarchyRequestError')
    expect(answer(session, "document.documentElement.appendHTML('x')")).to                 eq('HierarchyRequestError')
    expect(answer(session, "(() => { const root = document.createElement('html'); root.setHTML('x'); return root.innerHTML; })()")).to eq('<head></head><body>x</body>')
  end

  it 'parses nothing safely in a script' do
    session = visit('<script id=s type=text/plain>1</script>')

    expect(answer(session, "(s.setHTML('2'), s.appendHTML('3'), s.firstChild.replaceWithHTML('4'), s.text)")).to eq('1')
    expect(answer(session, "(s.appendHTMLUnsafe('<5>'), s.text)")).to                                            eq('1<5>')
  end

  it 'parses as HTML in an XML document, and attaches declarative shadow roots' do
    session = visit('<html xmlns="http://www.w3.org/1999/xhtml"><body><p id="p"/></body></html>', type: 'application/xhtml+xml')

    expect(answer(session, "(p.appendHTMLUnsafe('<br><div><template shadowrootmode=open>x</template>'), [p.childNodes.length, p.lastChild.shadowRoot.textContent].join())")).to eq('2,x')
  end

  it 'runs the scripts of markup it is told to run, once they are inserted' do
    session = visit('<p id=p>')
    session.execute_script("window.ran = []; window.s = (n) => `<script>ran.push(${n}, document.currentScript !== null)</script>`")

    session.execute_script('p.setHTMLUnsafe(s(1)); p.appendHTMLUnsafe(s(2), {runScripts: false}); p.appendHTMLUnsafe(s(3), {runScripts: true}); p.firstChild.beforeHTMLUnsafe(s(4), {runScripts: true})')
    session.execute_script("p.appendHTML(s(5), {runScripts: true}); p.appendHTMLUnsafe(s(6).replace('</script>', ''), {runScripts: true})")
    expect(session.evaluate_script('ran')).to eq([3, true, 4, true])
  end

  describe 'under Trusted Types' do
    let(:session) { visit('<p id=p></p>', policy: "require-trusted-types-for 'script'") }

    it 'has a policy make the options, and asks no more of the markup given with them' do
      session.execute_script(<<~JS)
        window.asked = [];
        window.policy = trustedTypes.createPolicy('mine', {createParserOptions: (options, ...rest) => {
          asked.push([options.runScripts, options.sanitizer instanceof Sanitizer, rest]);
          return {sanitizer: {removeElements: ['b']}, runScripts: false};
        }});
      JS

      expect(answer(session, "p.setHTMLUnsafe('<i>')")).to eq('TypeError')
      expect(answer(session, <<~JS)).to eq('<i>x</i>')
        (() => {
          const made = policy.createParserOptions({runScripts: true, sanitizer: {}}, 1);
          if (!(made instanceof TrustedHTMLParserOptions)) return 'none';
          p.setHTMLUnsafe('<i>x</i><b>y</b>', made);
          return p.innerHTML;
        })()
      JS
      expect(session.evaluate_script('asked')).to eq([[true, true, [1]]])
    end

    it 'refuses options that need vetting, where no default policy vets them' do
      session.execute_script("window.html = trustedTypes.createPolicy('html', {createHTML: (s) => s}).createHTML('<i>x</i>')")

      expect(answer(session, '(p.setHTMLUnsafe(html, {sanitizer: {}}), p.innerHTML)')).to                            eq('<i>x</i>')
      expect(answer(session, 'p.setHTMLUnsafe(html, {runScripts: true})')).to                                        eq('TypeError')
      expect(answer(session, "p.setHTMLUnsafe(html, {sanitizer: {removeElements: ['i']}})")).to                      eq('TypeError')
      expect(answer(session, "(p.setHTML('<i>y</i>', {sanitizer: {removeElements: ['b']}}), p.innerHTML)")).to       eq('<i>y</i>')
    end

    it "has the default policy make the options of every sink of markup, innerHTML's too" do
      session.execute_script(<<~JS)
        window.asked = [];
        trustedTypes.createPolicy('default', {createParserOptions: (options, type, sink) => {
          asked.push([type, sink]);
          return sink.includes('insertAdjacent') ? null : {sanitizer: {removeElements: ['b']}};
        }});
      JS

      expect(answer(session, "(p.innerHTML = '<i>x</i><b>y</b>', p.innerHTML)")).to  eq('<i>x</i>')
      expect(answer(session, "p.firstChild.afterHTMLUnsafe('<b>y</b>') ?? p.innerHTML")).to eq('<i>x</i>')
      expect(answer(session, "p.insertAdjacentHTML('beforeend', 'z')")).to           eq('TypeError')
      expect(session.evaluate_script('asked')).to eq([
        ['TrustedHTMLParserOptions', 'Element innerHTML'],
        ['TrustedHTMLParserOptions', 'Node afterHTMLUnsafe'],
        ['TrustedHTMLParserOptions', 'Element insertAdjacentHTML']
      ])
    end
  end
end
