# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# HTML's "create an element for the token": the parser constructs a custom
# element SYNCHRONOUSLY when a definition exists — before its attributes are
# set and its children appended. The WPT custom-elements/parser cluster covers
# the contract itself; these specs pin the two INERT cases the WPT corpus does
# NOT cover, both of which regressed silently while the whole gate stayed
# green: `<template>` contents (parsed into the inert template document) and a
# null-registry subtree (the `customelementregistry` attribute).
RSpec.describe 'HTML parser custom-element construction' do
  def page(body)
    <<~HTML
      <html><body>
      <script>
        window.__ctors = [];
        class MyEl extends HTMLElement {
          constructor() { super(); window.__ctors.push(this.localName); }
        }
        customElements.define('my-el', MyEl);
      </script>
      #{body}
      </body></html>
    HTML
  end

  def session_for(body)
    html = page(body)
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  it 'constructs a defined custom element while parsing, before attributes and children' do
    s = session_for('<my-el id="plain" data-x="1">text</my-el>')

    expect(s.evaluate_script('window.__ctors')).to eq(['my-el'])
    expect(s.evaluate_script("document.getElementById('plain') instanceof customElements.get('my-el')")).to be true
  end

  # Template contents belong to the associated inert template document, which
  # has no registry — a real browser runs no constructor for them.
  it 'does not construct custom elements inside template contents' do
    s = session_for('<template id="t"><my-el a="1"></my-el></template>')

    expect(s.evaluate_script('window.__ctors')).to eq([])
    expect(s.evaluate_script("document.getElementById('t').content.firstElementChild instanceof customElements.get('my-el')")).to be false
  end

  # The `customelementregistry` content attribute marks a subtree null-registry:
  # no definition resolves there, so the parser must not construct either.
  it 'does not construct custom elements under a null-registry subtree' do
    s = session_for('<div customelementregistry><my-el id="scoped"></my-el></div>')

    expect(s.evaluate_script('window.__ctors')).to eq([])
    expect(s.evaluate_script("document.getElementById('scoped') instanceof customElements.get('my-el')")).to be false
  end

  # A constructor that throws leaves the element in custom element state
  # "failed": it implements HTMLUnknownElement and never upgrades later.
  it 'falls back to HTMLUnknownElement when the constructor throws, and never upgrades it' do
    html = <<~HTML
      <html><body>
      <script>
        class BadEl extends HTMLElement { constructor() { super(); throw new Error('nope'); } }
        customElements.define('bad-el', BadEl);
      </script>
      <bad-el id="bad"></bad-el>
      </body></html>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'

    expect(s.evaluate_script("document.getElementById('bad') instanceof HTMLUnknownElement")).to be true
    expect(s.evaluate_script("document.getElementById('bad') instanceof customElements.get('bad-el')")).to be false
    # customElements.upgrade() must not resurrect a failed element.
    s.execute_script("customElements.upgrade(document.getElementById('bad'));")
    expect(s.evaluate_script("document.getElementById('bad') instanceof customElements.get('bad-el')")).to be false
  end

  # An UNDEFINED valid custom element name implements HTMLElement, not
  # HTMLUnknownElement (DOM "create an element"); a genuinely unknown tag does.
  it 'gives an undefined custom-element name the HTMLElement interface' do
    s = session_for('<never-defined id="u"></never-defined><foo id="f"></foo>')

    expect(s.evaluate_script("document.getElementById('u') instanceof HTMLUnknownElement")).to be false
    expect(s.evaluate_script("document.getElementById('u') instanceof HTMLElement")).to be true
    expect(s.evaluate_script("document.getElementById('f') instanceof HTMLUnknownElement")).to be true
  end

  # A custom element's constructor runs at its START TAG, which is where `attachShadow` usually
  # happens — so a shadow tree built during parsing is populated before its host is connected, and
  # nothing inside it has been connected yet. The parser's incremental connect cursor visited each
  # queued LIGHT node and stopped there, so that shadow tree was never connected at all: a nested
  # custom element inside it stayed un-upgraded for the life of the page. `fireCEConnect` has
  # always used the shadow-including walk; this pins the parser cursor agreeing with it.
  it 'connects a shadow tree the parser built, and upgrades the custom elements inside it' do
    html = <<~HTML
      <html><body>
      <script>
        function install(name, tid) {
          customElements.define(name, class extends HTMLElement {
            constructor() {
              super();
              this.attachShadow({mode: 'open'}).appendChild(document.getElementById(tid).content.cloneNode(true));
            }
            connectedCallback() { this.setAttribute('connected', '1'); }
          });
        }
        install('x-inner', 'ti');
      </script>
      <template id="ti"><i>inner</i></template>
      <script>install('x-outer', 'to');</script>
      <template id="to"><x-inner id="i"></x-inner></template>
      <x-outer id="o"></x-outer>
      </body></html>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const outer = document.getElementById('o');
        const inner = outer.shadowRoot && outer.shadowRoot.getElementById('i');
        return [outer.getAttribute('connected'),
                !!inner,
                !!(inner && inner.shadowRoot),          // its constructor ran → it upgraded
                inner && inner.getAttribute('connected')];
      })()
    JS
    expect(got).to eq(['1', true, true, '1'])
  end

  # An element its constructor makes BEFORE `super()` is an element of its own: an upgrade's pending element is the
  # `super()` call's, not the first construction the constructor happens to start.
  it 'gives an element made before super() in an upgrade an element of its own' do
    s = session_for('<late-el><b>child</b></late-el>')
    got = s.evaluate_script(<<~JS)
      (() => {
        let made = null;
        class LateEl extends HTMLElement {
          constructor() { made = document.createElement('span'); super(); }
        }
        customElements.define('late-el', LateEl);
        const el = document.querySelector('late-el');
        return [made !== el, made.localName, el.localName, el instanceof LateEl];
      })()
    JS
    expect(got).to eq([true, 'span', 'late-el', true])
  end

  # Each one the parser constructs is connected as it is inserted — its connectedCallback before the next start tag's
  # constructor, and before what follows it is parsed (Chrome), where the connects waited for the next script.
  it 'connects each custom element as the parser inserts it' do
    html = <<~HTML
      <!DOCTYPE html><body><script>window.log = []; customElements.define('x-b', class extends HTMLElement { constructor() { super(); log.push('ctor'); } connectedCallback() { log.push('conn:' + this.id + ':' + !!document.getElementById('after')); } });</script><x-b id=one></x-b><p id=after></p><x-b id=two><x-b id=in></x-b></x-b><script>log.push('script')</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script('window.log')).to eq(%w[ctor conn:one:false ctor conn:two:true ctor conn:in:true script])
  end

  # A select connected before all of its options were parsed — a custom element or a script among them made the parser
  # connect what came before — runs its selectedness again as each later one is connected: the authored `selected`
  # option wins, as in one connected whole (Chrome).
  it "keeps a select's selectedness across a connect inside it" do
    html = <<~HTML
      <!doctype html><meta charset=utf-8><script>window.R = []; customElements.define('x-i', class extends HTMLElement {});</script>
      <select id=s1><option>one</option><script>1</script><option selected>three</option></select>
      <select id=s2><option>one<x-i></x-i></option><option selected>three</option></select>
      <select id=s3><option>one<x-i></x-i></option><option>two</option></select>
      <select id=s4 multiple><option>one<x-i></x-i></option><option selected>two</option><option selected>3</option></select>
      <script>for (const id of ['s1', 's2', 's3', 's4']) R.push(id + ':' + [...document.getElementById(id).options].map((o) => +o.selected).join(''));</script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script('window.R')).to eq(%w[s1:01 s2:01 s3:10 s4:011])
  end

  # A form-associated custom element's `form` attribute names its owner by id whatever element has the id and whenever
  # it comes or goes — the owner reset as an element of that id is inserted or removed (Chrome).
  it 'resets a form owner as elements of the id it names come and go' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8><body><script>
        window.R = [];
        customElements.define('x-f', class extends HTMLElement {
          static formAssociated = true;
          constructor() { super(); this.i = this.attachInternals(); }
          formAssociatedCallback(f) { R.push(this.id + '>' + (f ? f.className : null)); }
        });
        const x = document.createElement('x-f'); x.id = 'x'; x.setAttribute('form', 'f'); document.body.append(x);
        const f1 = document.createElement('form'); f1.id = 'f'; f1.className = 'one'; document.body.append(f1);
        const d = document.createElement('div'); d.id = 'f'; document.body.prepend(d);
        d.remove();
        f1.remove();
        const outer = document.createElement('form'); const inner = document.createElement('form'); inner.id = 'f'; inner.className = 'inner';
        outer.append(inner); document.body.append(outer);
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script('window.R')).to eq(['x>one', 'x>null', 'x>one', 'x>null', 'x>inner'])
  end

  it 'makes a prefixed element of an XML document with its prefix' do
    xhtml = <<~XML
      <html xmlns="http://www.w3.org/1999/xhtml" xmlns:h="http://www.w3.org/1999/xhtml"><head><script>
        customElements.define('p-e', class extends HTMLElement { constructor() { super(); window.P = this; } });
      </script></head><body><h:p-e/></body></html>
    XML
    s = simulated_session(->(_env) { [200, {'content-type' => 'application/xhtml+xml'}, [xhtml]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script('[P.prefix, P.localName, P.tagName]')).to eq(%w[h p-e h:p-e])
  end

  # HTML "create an element for the token": the token's attributes are appended to what the constructor made as a script
  # writes them, over what a customized built-in's set of its own (Chrome, Firefox).
  it "writes a parsed element's attributes over those its constructor set" do
    s = session_for(<<~HTML)
      <script>
        window.R = [];
        customElements.define('o-e', class extends HTMLParagraphElement {
          static observedAttributes = ['a', 'b'];
          constructor() { super(); this.setAttribute('a', 'own'); }
          attributeChangedCallback(...args) { R.push(args.slice(0, 3).join()); }
        }, {extends: 'p'});
      </script><p is=o-e id=o a=1 b=2></p>
    HTML
    expect(s.evaluate_script('[o.getAttribute("a"), ...R]')).to eq(%w[1 a,own,1 b,,2])
  end

  # HTML's "disabled" of a listed element in a fieldset: none in the fieldset's first `<legend>`, which another may become.
  it 'tells a form-associated element of the state it has once it is moved' do
    s = session_for(<<~HTML)
      <script>
        window.R = [];
        customElements.define('f-e', class extends HTMLElement {
          static formAssociated = true;
          formDisabledCallback(disabled) { R.push(this.id + disabled); }
        });
      </script>
      <fieldset disabled id=set><legend id=first></legend><legend id=second><f-e id=e></f-e></legend></fieldset><div id=out></div>
    HTML
    s.execute_script('first.remove(); out.moveBefore(second, null); set.moveBefore(second, null)')
    expect(s.evaluate_script('R')).to eq(%w[etrue efalse])
  end

  # Its form owner and its disabled state are told once each, after the move's own reaction, and only where another: HTML
  # since whatwg/html#13242, which Chromium means to follow. Chrome 159 and Firefox 162 tell of what the move left, null and
  # false, ahead of that reaction.
  describe 'a form-associated element' do
    let(:form_session) {
      session_for(<<~HTML)
        <script>
          class Told extends HTMLElement {
            static formAssociated = true;
            told = [];
            connectedCallback() { this.told.push('in'); }
            formAssociatedCallback(form) { this.told.push(form && form.id); }
            formDisabledCallback(disabled) { this.told.push(disabled); }
          }
          customElements.define('m-e', class extends Told { connectedMoveCallback() { this.told.push('moved'); } });
          const told = (id) => document.getElementById(id).told.splice(0);
        </script>
        <form id=a><fieldset disabled id=da><p id=p><m-e id=e></m-e></p></fieldset></form>
        <form id=b><fieldset disabled id=db></fieldset></form>
        <form id=c></form><m-e id=n form=c></m-e><div id=out></div>
      HTML
    }

    {
      'into another form'                 => ['db.moveBefore(p, null)', 'e', %w[moved b]],
      'within its fieldset'               => ['da.moveBefore(e, null)', 'e', %w[moved]],
      'out of both'                       => ['out.moveBefore(e, null)', 'e', ['moved', nil, false]],
      'with its form'                     => ['out.moveBefore(a, null)', 'e', %w[moved]],
      'and not the form it names'         => ['out.moveBefore(n, null)', 'n', %w[moved]],
      'the form it names, and not itself' => ['out.moveBefore(c, null)', 'n', []]
    }.each do |move, (script, id, expected)|
      it "is told of a move #{move}" do
        form_session.execute_script("told('#{id}'); #{script}")
        expect(form_session.evaluate_script("told('#{id}')")).to eq(expected)
      end
    end

    it 'is connected before it is told of the fieldset it came into' do
      got = form_session.evaluate_script(<<~JS)
        (() => {
          const made = document.createElement('m-e');
          da.append(made);
          return made.told;
        })()
      JS
      expect(got).to eq(['in', 'a', true])
    end
  end

  # HTML "create an element for the token": "If the JavaScript execution context stack is empty, then perform a microtask
  # checkpoint" ahead of the constructor; and its construct callback is cleaned up after with another, before what it made
  # is checked. Chrome 159 and Firefox 162 alike.
  describe 'the microtask checkpoints round a constructor' do
    def constructed(markup)
      session_for(<<~HTML)
        <script>
          window.told = [];
          new MutationObserver((records) => told.push(...records.flatMap((r) => [...r.addedNodes].map((n) => n.nodeName))))
            .observe(document.body, {childList: true, subtree: true});
          customElements.define('m-c', class extends HTMLElement {
            constructor() { super(); told.push('constructor'); }
          });
          customElements.define('m-late', class extends HTMLElement {
            constructor() { super(); Promise.resolve().then(() => this.setAttribute('late', '')); }
          });
        </script>#{markup}
      HTML
    end

    it 'tells the observers of what came before it' do
      s = constructed('<b><i>x</b><m-c>')
      expect(s.evaluate_script('told.slice(0, told.indexOf("constructor"))')).to eq(['B', 'I', '#text', 'I'])
    end

    it 'tells them in a frame a script has just inserted too' do
      s = session_for('')
      s.execute_script(<<~'JS')
        const frame = document.createElement('iframe');
        frame.srcdoc = `<body><script>
          var told = [];
          new MutationObserver((records) => told.push(...records.map((r) => r.addedNodes[0].nodeName))).observe(document.body, {childList: true});
          customElements.define('m-c', class extends HTMLElement { constructor() { super(); told.push('constructor'); } });
        <\/script><b></b><m-c></m-c>`;
        document.body.append(frame);
      JS
      expect(s.evaluate_script('frames[0].told.slice(0, 2)')).to eq(%w[B constructor])
    end

    it 'tells them of nothing as a script writes it' do
      s = constructed('<script>document.write("<b></b><m-c></m-c>"); told.push("written")</script>')
      expect(s.evaluate_script('told.filter((n) => /^[a-z]|^B$/.test(n))')).to eq(%w[constructor written B])
    end

    it 'refuses an element its own microtask gave an attribute' do
      s = constructed('<m-late></m-late>')
      expect(s.evaluate_script('[document.querySelector("m-late") instanceof HTMLUnknownElement, document.querySelector("m-late").hasAttribute("late")]')).to eq([true, false])
    end
  end

  # (…the parser goes on in an element a script took out: nothing there is connected, in Chrome and Firefox)
  it 'connects none, and loads no frame, in an element a script has taken out of the document' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [<<~HTML]] })
      <!DOCTYPE html><script>
        var log = [];
        customElements.define('x-e', class extends HTMLElement {
          constructor() { super(); log.push('made'); }
          connectedCallback() { log.push('connected'); }
        });
      </script>
      <div id=a><script>var a = document.getElementById('a'); a.remove()</script><x-e></x-e><iframe></iframe></div>
    HTML
    s.visit '/'
    expect(s.evaluate_script('[log, a.querySelector("iframe").contentWindow, a.querySelectorAll("x-e, iframe").length]')).to eq([['made'], nil, 2])
  end
end
