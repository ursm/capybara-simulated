require 'capybara/simulated'
require_relative 'support/session_teardown'

# Trusted Types: a page whose Content Security Policy has `require-trusted-types-for 'script'` hands its injection sinks a
# value a policy made, or a string its default policy makes one of; `trusted-types` says which policies there may be
# (trusted_types.rs, trusted-types.js). Every figure is Chrome 159's and Firefox 162's, but where one is said to part.
RSpec.describe 'Trusted Types' do
  def visit(policy, body = '<div id="d"></div>', head: '', report_only: nil, others: {})
    session = simulated_session(->(env) {
      next others[env['PATH_INFO']] if others[env['PATH_INFO']]
      headers = {'content-type' => 'text/html', 'content-security-policy' => policy, 'content-security-policy-report-only' => report_only}.compact
      [200, headers, ["<!DOCTYPE html><meta charset=\"utf-8\"><script>window.violations = []; addEventListener('securitypolicyviolation', (e) => violations.push([e.effectiveDirective, e.disposition, e.blockedURI, e.sample])); window.tried = (f) => { try { return f() ?? 'done'; } catch (e) { return e.name; } };</script>#{head}<body>#{body}"]]
    })
    session.visit '/'
    session
  end

  # `js` as a script of the page's own answers it: the driver's is held to no policy where it compiles a string.
  def answer(policy, js, **)
    visit(policy, "<div id=\"d\"></div><script>window.answer = #{js.strip}</script>", **)
  end

  # Each sink handed the string a page would write.
  SINKS = <<~JS.freeze
    (value = (type, s) => s) => {
      const html = value('createHTML', '<i>x</i>'), script = value('createScript', 'window.ran = true'), url = value('createScriptURL', '/x.js');
      const el = (name) => document.createElement(name), inside = () => d.appendChild(el('p'));
      return Object.entries({
        innerHTML: () => { el('p').innerHTML = html; },
        outerHTML: () => { inside().outerHTML = html; },
        insertAdjacentHTML: () => { el('p').insertAdjacentHTML('beforeend', html); },
        setHTMLUnsafe: () => { el('p').setHTMLUnsafe(html); },
        shadow: () => { el('p').attachShadow({mode: 'open'}).innerHTML = html; },
        parseFromString: () => { new DOMParser().parseFromString(html, 'text/html'); },
        parseHTMLUnsafe: () => { Document.parseHTMLUnsafe(html); },
        fragment: () => { document.createRange().createContextualFragment(html); },
        srcdoc: () => { el('iframe').srcdoc = html; },
        text: () => { el('script').text = script; },
        textContent: () => { el('script').textContent = script; },
        innerText: () => { el('script').innerText = script; },
        src: () => { el('script').src = url; },
        attribute: () => { el('script').setAttribute('src', url); },
        handler: () => { el('p').setAttribute('onclick', script); },
        timeout: () => { clearTimeout(setTimeout(script)); },
        worker: () => { new Worker(url).terminate(); }
      }).map(([name, f]) => [name, tried(f)]);
    }
  JS

  it 'refuses a string at every injection sink, and takes what a policy made' do
    session = visit("require-trusted-types-for 'script'", others: {'/x.js' => [200, {'content-type' => 'text/javascript'}, ['']]})
    refused = session.evaluate_script("(#{SINKS})()").to_h
    expect(refused.reject {|_, result| result == 'TypeError' }).to eq({})
    expect(refused.size).to                                       eq(17)

    taken = session.evaluate_script(<<~JS).to_h
      (() => {
        const same = (s) => s;
        const policy = trustedTypes.createPolicy('mine', {createHTML: same, createScript: same, createScriptURL: same});
        return (#{SINKS})((type, s) => policy[type](s));
      })()
    JS
    expect(taken.reject {|_, result| result == 'done' }).to eq({})
  end

  # (…HTML's IDL has `optional DOMString value`, which would make a TrustedHTML the string it holds: both engines take it as one)
  it 'has execCommand insert a TrustedHTML, and no string as markup' do
    session = visit("require-trusted-types-for 'script'", '<div id="d" contenteditable>x</div>')
    expect(session.evaluate_script(<<~JS)).to eq(%w[TypeError TypeError <b>t</b> <i>typed</i>])
      (() => {
        const run = (command, value) => {
          d.innerHTML = trustedTypes.emptyHTML;
          getSelection().selectAllChildren(d);
          document.execCommand(command, false, value);
          return d.firstChild.outerHTML ?? d.textContent;
        };
        const p = trustedTypes.createPolicy('p', {createHTML: (s) => s});
        return [tried(() => run('insertHTML', '<b>s</b>')), tried(() => run('INSERTHTML', '<b>s</b>')), run('insertHTML', p.createHTML('<b>t</b>')), run('insertText', p.createHTML('<i>typed</i>'))];
      })()
    JS
  end

  it 'holds each way of writing an attribute to what the attribute is' do
    session = visit("require-trusted-types-for 'script'")
    refused, taken = session.evaluate_script(<<~JS)
      (() => {
        const p = trustedTypes.createPolicy('p', {createHTML: (s) => s, createScript: (s) => s}), el = document.createElement('p');
        const write = (f) => tried(() => { f(); return el.getAttributeNames().splice(0).map((name) => { const value = el.getAttribute(name); el.removeAttribute(name); return `${name}=${value}`; }).join(); });
        const attr = document.createAttribute('onclick');
        attr.value = '1';
        return [[
          () => el.setAttribute('ONCLICK', '1'), () => el.setAttributeNS(null, 'onclick', '1'), () => el.setAttributeNS('', 'onclick', '1'), () => el.setAttributeNode(attr),
          () => el.setAttributeNS(null, 'a:onclick', '1'), () => el.setAttribute('a b', '1')
        ], [
          () => el.setAttributeNS('x', 'a:onclick', '1'),
          () => el.setAttribute('onclick', p.createScript('1')), () => el.setAttribute('title', p.createHTML('t')), () => el.setAttribute('title', 5), () => el.setAttribute('title', {toString: () => 'k'})
        ]].map((ways) => ways.map(write));
      })()
    JS
    expect(refused).to eq(%w[TypeError TypeError TypeError TypeError NamespaceError InvalidCharacterError])
    expect(taken).to   eq(%w[a:onclick=1 onclick=1 title=t title=5 title=k])
  end

  it "asks its default policy of an attribute that is the element's already, whose value stays" do
    session = visit("require-trusted-types-for 'script'", '<p id="p" onclick="1"></p>')
    expect(session.evaluate_script(<<~JS)).to eq([['1'], '1', 'made 2'])
      (() => {
        const asked = [], attr = p.getAttributeNode('onclick'), other = document.createAttribute('onclick');
        other.value = '2';
        trustedTypes.createPolicy('default', {createScript: (s) => { asked.push(s); return `made ${s}`; }});
        p.setAttributeNode(attr);
        const own = [asked.splice(0), attr.value];
        p.setAttributeNode(other);
        return [...own, other.value];
      })()
    JS
  end

  # (…where CSP's grammar is of no case, and the text says none)
  it "knows its keyword 'script' in lowercase alone" do
    session = visit("require-trusted-types-for 'SCRIPT'")
    expect(session.evaluate_script("tried(() => { d.innerHTML = 'x'; })")).to eq('done')
  end

  it 'refuses eval and Function a string, and runs what a policy made' do
    session = answer("require-trusted-types-for 'script'", <<~JS)
      (() => {
        const p = trustedTypes.createPolicy('p', {createScript: (s) => s});
        const refused = [() => eval('1 + 1'), () => new Function('return 2')(), () => (0, eval)('3')].map(tried);
        return [refused, eval(p.createScript('1 + 1')), typeof eval({toString: () => '1'}), eval(5), eval(p.createScript('(function anonymous(\\n) {\\nreturn 6\\n})'))()];
      })()
    JS
    expect(session.evaluate_script('answer')).to eq([%w[EvalError EvalError EvalError], 2, 'object', 5, 6])
  end

  # (…`new Function()` of them: Firefox; Chrome refuses it, against the text and WPT)
  it 'makes a function of TrustedScripts, and of none that a string is among' do
    session = answer("require-trusted-types-for 'script'", <<~JS)
      (() => {
        const p = trustedTypes.createPolicy('p', {createScript: (s) => s}), t = (s) => p.createScript(s);
        return [tried(() => new Function(t('a'), t('b'), t('return a + b'))(1, 2)), tried(() => new Function('a', t('return a'))(1))];
      })()
    JS
    expect(session.evaluate_script('answer')).to eq([3, 'EvalError'])
  end

  it 'has the default policy make what a string is to be, told the type and the sink' do
    session = answer("require-trusted-types-for 'script'", <<~JS)
      (() => {
        const asked = [];
        trustedTypes.createPolicy('default', {
          createHTML: (s, type, sink) => { asked.push([s, type, sink]); return s === 'no' ? null : s.toUpperCase(); },
          createScript: (s, type, sink) => { asked.push([s, type, sink]); return s; }
        });
        d.innerHTML = 'a<b>b</b>';
        const results = [d.innerHTML, tried(() => { d.innerHTML = 'no'; }), d.innerHTML, eval('1 + 1'), new Function('a', 'return a')(7), tried(() => { document.createElement('script').src = '/x.js'; })];
        return [results, asked];
      })()
    JS
    expect(session.evaluate_script('answer')).to eq([
      ['A<b>B</b>', 'TypeError', 'A<b>B</b>', 2, 7, 'TypeError'],
      [
        ['a<b>b</b>', 'TrustedHTML', 'Element innerHTML'],
        ['no', 'TrustedHTML', 'Element innerHTML'],
        ['1 + 1', 'TrustedScript', 'eval'],
        ["function anonymous(a\n) {\nreturn a\n}", 'TrustedScript', 'Function']
      ]
    ])
  end

  it 'asks the default policy for a script whose text a node gave it, and for none a sink of its own did' do
    session = visit("require-trusted-types-for 'script'")
    expect(session.evaluate_script(<<~JS)).to eq([[], ['appended'], ['HTMLScriptElement text', 'made'], 'window.log.push("appended")'])
      (() => {
        window.log = [];
        const append = (text) => {
          const s = document.createElement('script');
          s.append(text);
          document.body.append(s);
          return s;
        };
        append('window.log.push("refused")');
        const refused = [...log], p = trustedTypes.createPolicy('p', {createScript: (s) => s}), own = document.createElement('script');
        own.text = p.createScript('window.log.push("appended")');
        document.body.append(own);
        const trusted = log.splice(0);
        trustedTypes.createPolicy('default', {createScript: (s, type, sink) => { log.push(sink); return 'window.log.push("made")'; }});
        const text = append('window.log.push("appended")').text;
        return [refused, trusted, log, text];
      })()
    JS
  end

  # …a clone's text none of its own, and whatever documents the session had before: an earlier page's policy is none of this one's.
  it 'asks it of a script made before a <meta> brings the policy, and of none a sink of its own or the parser gave its text' do
    session = visit(nil, "<script>ran.push('parsed'); document.body.append(...made);</script>", head: <<~HTML)
      <script>
        window.ran = [];
        const make = (name, give) => { const s = document.createElement('script'); give(s, `ran.push('${name}')`); return s; };
        window.made = [make('appended', (s, text) => s.append(text)), make('text', (s, text) => { s.text = text; }), make('textContent', (s, text) => { s.textContent = text; }), make('cloned', (s, text) => { s.text = text; }).cloneNode(true)];
      </script>
      <meta http-equiv="Content-Security-Policy" content="require-trusted-types-for 'script'">
    HTML
    2.times do
      expect(session.evaluate_script('ran')).to eq(%w[parsed text textContent])
      session.visit '/'
    end
  end

  it 'has the text a parser puts in a script its own, a CDATA section among it' do
    page = [200, {'content-type' => 'application/xhtml+xml', 'content-security-policy' => "require-trusted-types-for 'script'"}, [<<~XHTML]]
      <html xmlns="http://www.w3.org/1999/xhtml"><body><script>window.ran = [1]; //<![CDATA[
      if (1 < 2 && ran) ran.push(2);
      //]]></script><svg xmlns="http://www.w3.org/2000/svg"><script><![CDATA[ran.push(3)]]></script></svg></body></html>
    XHTML
    session = visit(nil, others: {'/x' => page})
    session.visit '/x'
    expect(session.evaluate_script('ran')).to eq([1, 2, 3])
  end

  # (…an HTML element's attribute name in lower case in an HTML document alone, DOM's `setAttribute()`: `onClick` is no handler here)
  it 'takes an attribute by its name as written in an XML document' do
    page = [200, {'content-type' => 'application/xhtml+xml', 'content-security-policy' => "require-trusted-types-for 'script'"}, ['<html xmlns="http://www.w3.org/1999/xhtml"><body><p id="p"/></body></html>']]
    session = visit("require-trusted-types-for 'script'", others: {'/x' => page})
    js = "['onclick', 'onClick'].map((name) => { try { document.createElement('p').setAttribute(name, 'x'); return 'set'; } catch (e) { return e.name; } })"
    expect(session.evaluate_script(js)).to eq(%w[TypeError TypeError])
    session.visit '/x'
    expect(session.evaluate_script(js)).to eq(%w[TypeError set])
  end

  it 'reports each violation, by the policy it is of, a report-only one stopping nothing' do
    session = visit("require-trusted-types-for 'script'; trusted-types a b 'allow-duplicates'")
    expect(session.evaluate_script("[tried(() => { d.innerHTML = '<b>#{'x' * 50}</b>'; }), tried(() => trustedTypes.createPolicy('c')), tried(() => trustedTypes.createPolicy('a') && trustedTypes.createPolicy('a').name)]")).to eq(%w[TypeError TypeError a])
    expect(session.evaluate_script('violations')).to eq([
      ['require-trusted-types-for', 'enforce', 'trusted-types-sink', "Element innerHTML|<b>#{'x' * 37}"],
      ['trusted-types', 'enforce', 'trusted-types-policy', 'c']
    ])

    session = answer(nil, "[tried(() => { d.innerHTML = '<b>x</b>'; }), d.innerHTML, eval('2'), trustedTypes.createPolicy('c').name]", report_only: "require-trusted-types-for 'script'; trusted-types 'none'")
    expect(session.evaluate_script('answer')).to eq(['done', '<b>x</b>', 2, 'c'])
    expect(session.evaluate_script('violations.map((v) => [v[1], v[3]])')).to eq([['report', 'Element innerHTML|<b>x</b>'], ['report', 'eval|2'], ['report', 'c']])
  end

  it 'holds a javascript: URL to its default policy as it is navigated to' do
    body = '<a id="a" href="javascript:void(window.ran = 1)">a</a>'
    session = visit("require-trusted-types-for 'script'", body)
    session.click_link('a')
    expect(session.evaluate_async_script('setTimeout(() => arguments[0]([window.ran ?? null, violations.map((v) => v[3])]), 50)')).to eq([nil, ['Location href|void(window.ran = 1)']])

    session.execute_script("trustedTypes.createPolicy('default', {createScript: (s) => s.replace('1', '2')})")
    session.click_link('a')
    expect(session.evaluate_async_script('setTimeout(() => arguments[0](window.ran ?? null), 50)')).to eq(2)
  end

  # HTML "navigate to a javascript: URL" step 5, in the task its navigation queued. (…so do both engines of a link and a form; of a
  # `location` Firefox 162 asks at once, and of a frame's navigation, Chrome 159 asking none of the page's policies)
  it 'asks of a javascript: URL as its script is to run' do
    session = visit("require-trusted-types-for 'script'", '<a id="a" href="javascript:void(ran.push(1))">a</a><iframe id="i"></iframe>')
    expect(session.evaluate_async_script(<<~JS)).to eq([['policy', 1, 'policy', 2], []])
      const done = arguments[0];
      window.ran = [];
      a.click();
      i.src = 'javascript:void(parent.ran.push(2))';
      trustedTypes.createPolicy('default', {createScript: (s) => { ran.push('policy'); return s; }});
      setTimeout(() => done([ran, violations]), 50);
    JS
  end

  # (…Firefox reports the violation, Chrome none)
  it "runs no javascript: URL a parsed frame's src has, whatever the default policy makes of it" do
    session = visit("require-trusted-types-for 'script'", '<iframe src="javascript:void(parent.ran = 1)"></iframe>', head: "<script>trustedTypes.createPolicy('default', {createScript: (s) => s})</script>")
    expect(session.evaluate_script('[window.ran ?? null, violations.map((v) => v[3])]')).to eq([nil, ['Location href|void(parent.ran = 1)']])
  end

  it 'has a policy made twice, or by a name the directive has not, refused' do
    session = visit("trusted-types a default")
    expect(session.evaluate_script(<<~JS)).to eq(%w[a TypeError default TypeError TypeError done])
      [() => trustedTypes.createPolicy('a').name, () => trustedTypes.createPolicy('a'), () => trustedTypes.createPolicy('default').name,
       () => trustedTypes.createPolicy('default'), () => trustedTypes.createPolicy('b'), () => { d.innerHTML = 'x'; }].map(tried)
    JS
  end

  it 'requires nothing of a page of no such policy, its policies working all the same' do
    session = visit("default-src * 'unsafe-inline' 'unsafe-eval'")
    expect(session.evaluate_script(<<~JS)).to eq(['<b>x</b>', 2, '<i>y</i>', true, false, '/x.js', 'TrustedScriptURL', nil])
      (() => {
        const p = trustedTypes.createPolicy('p', {createHTML: (s) => s, createScriptURL: (s) => s}), html = p.createHTML('<i>y</i>');
        d.innerHTML = '<b>x</b>';
        const before = d.innerHTML;
        d.setAttribute('title', '');
        d.innerHTML = html;
        return [before, eval('1 + 1'), d.innerHTML, trustedTypes.isHTML(html), trustedTypes.isHTML({__proto__: TrustedHTML.prototype}),
                String(p.createScriptURL('/x.js')), trustedTypes.getAttributeType('script', 'src'), trustedTypes.getPropertyType('div', 'title')];
      })()
    JS
  end

  it "takes a policy a <meta> brings from there on, the scripts its parser made as they are" do
    session = visit(nil, head: <<~HTML)
      <script>window.early = tried(() => { document.createElement('p').innerHTML = 'x'; });</script>
      <meta http-equiv="Content-Security-Policy" content="require-trusted-types-for 'script'">
      <script>window.late = tried(() => { document.createElement('p').innerHTML = 'x'; });</script>
    HTML
    expect(session.evaluate_script('[early, late]')).to eq(%w[done TypeError])
  end

  it "is each frame's own, a node's by the document it is in" do
    session = visit("require-trusted-types-for 'script'", '<iframe src="/child"></iframe>', others: {'/child' => [200, {'content-type' => 'text/html'}, ['<body><p id="p"></p>']]})
    expect(session.evaluate_script(<<~JS)).to eq(%w[done TypeError])
      (() => {
        const p = frames[0].document.getElementById('p');
        const there = tried(() => { p.innerHTML = 'x'; });
        document.body.append(p);
        return [there, tried(() => { p.innerHTML = 'x'; })];
      })()
    JS
  end

  # Chrome 159 alike; Firefox 162 asks the policy nothing of it, and runs nothing either.
  it "runs no javascript: URL of a frame its default policy removed" do
    session = visit("require-trusted-types-for 'script'")
    expect(session.evaluate_async_script(<<~JS)).to eq([0, 0, false])
      const [done] = arguments;
      const frame  = document.createElement('iframe');
      let loads = 0;
      window.ran   = 0;
      frame.onload = () => { loads++; };
      frame.src    = 'javascript:parent.ran++';
      document.body.append(frame);
      const policy = {createScript: (s) => { frame.remove(); return s; }};
      trustedTypes.createPolicy('default', policy);
      frame.contentWindow.trustedTypes.createPolicy('default', policy);
      setTimeout(() => done([ran, loads, frame.isConnected]), 100);
    JS
  end

  # What a user does, and what the driver runs, is no script of the page's.
  it "leaves the driver's own scripts and a user's input alone" do
    session = visit("require-trusted-types-for 'script'", '<div id="e" contenteditable>x</div><input id="i">')
    session.fill_in('i', with: 'typed')
    session.find('#e').set('written')
    expect(session.evaluate_script('[i.value, e.textContent, violations]')).to eq(['typed', 'written', []])
  end
end
