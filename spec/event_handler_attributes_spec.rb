# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# HTML's event handler content attributes (§8.1.8.1-2), the engine's (event_handlers.rs, from the IDL's event handler
# attributes): an HTML, SVG or MathML element's GlobalEventHandlers ones; none of an element in no such namespace, nor a
# WindowEventHandlers one on anything but a body or frameset, which forward those — and blur, error, focus, load,
# resize and scroll — to their Window; the legacy WebKit-prefixed four listening for their camel-case types.
RSpec.describe 'Event handler content attributes' do
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] }) }

  before { session.visit '/' }

  it 'activates the handlers an element has, forwarding a body\'s to its Window' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const log = [];
        window.__hit = (what) => log.push(what);
        const fire = (target, type) => target.dispatchEvent(new Event(type));
        const div = document.body.appendChild(document.createElement('div'));
        div.setAttribute('onclick', '__hit("div click")');
        div.setAttribute('onstorage', '__hit("div storage")');
        fire(div, 'click');
        fire(div, 'storage');
        const svg = document.body.appendChild(document.createElementNS('http://www.w3.org/2000/svg', 'rect'));
        svg.setAttribute('onclick', '__hit("svg click")');
        fire(svg, 'click');
        const other = document.body.appendChild(document.createElementNS('urn:x', 'x'));
        other.setAttribute('onclick', '__hit("other click")');
        fire(other, 'click');
        document.body.setAttribute('onstorage', '__hit("window storage")');
        document.body.setAttribute('onfocus', '__hit("window focus")');
        document.body.setAttribute('onclick', '__hit("body click")');
        fire(window, 'storage');
        fire(window, 'focus');
        fire(document.body, 'click');
        div.setAttribute('onwebkitanimationend', '__hit("webkit")');
        fire(div, 'webkitAnimationEnd');
        fire(div, 'webkitanimationend');
        return [log, typeof window.onstorage, document.body.onstorage === window.onstorage, div.onstorage];
      })()
    JS
    expect(got).to eq([['div click', 'svg click', 'window storage', 'window focus', 'body click', 'webkit'], 'function', true, nil])
  end

  # …"with realm being document's relevant settings object's realm": an element's moved into another document is that one's
  # function, and its syntax error that window's — read from the third realm here (Chrome, Firefox).
  it 'compiles an inline handler in the realm of the document its element is in' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const log = [];
        document.body.append(document.createElement('iframe'), document.createElement('iframe'));
        [window, frames[0], frames[1]].forEach((w, i) => w.addEventListener('error', () => log.push(i)));
        const div = frames[1].document.createElement('div');
        div.setAttribute('onclick', 'void 0');
        div.setAttribute('onkeyup', '1 *-* 2');
        frames[0].document.body.append(div);
        const get = (name) => Object.getOwnPropertyDescriptor(HTMLElement.prototype, name).get.call(div);
        return [get('onclick').constructor === frames[0].Function, get('onkeyup'), log];
      })()
    JS
    expect(got).to eq([true, nil, [1]])
  end

  # HTML "getting the current value of the event handler": none in a document scripting is disabled for — a
  # DOMParser's, a template's contents' — until the element is in one with a browsing context.
  it 'compiles no inline handler in a document with no browsing context' do
    got = session.evaluate_script(<<~JS)
      (() => {
        window.hits = [];
        const d = new DOMParser().parseFromString('<body onclick="hits.push(1)"><div onclick="hits.push(2)"></div>', 'text/html');
        d.body.dispatchEvent(new Event('click'));
        const tp = document.createElement('template');
        tp.innerHTML = '<i onclick="hits.push(3)"></i>';
        tp.content.firstChild.dispatchEvent(new Event('click'));
        const adopted = document.adoptNode(d.querySelector('div'));
        adopted.dispatchEvent(new Event('click'));
        return [d.body.onclick, tp.content.firstChild.onclick, typeof adopted.onclick, hits];
      })()
    JS
    expect(got).to eq([nil, nil, 'function', [2]])
  end

  # …which asks of a handler not yet compiled alone: one compiled stays, wherever its element goes (Chrome 155 alike).
  it 'keeps a compiled inline handler in a document with no browsing context' do
    got = session.evaluate_script(<<~JS)
      (() => {
        window.hits = [];
        const d = document.body.appendChild(document.createElement('div'));
        d.setAttribute('onclick', 'hits.push("live")');
        d.click();
        new DOMParser().parseFromString('<p>', 'text/html').adoptNode(d);
        d.click();
        return [typeof d.onclick, hits];
      })()
    JS
    expect(got).to eq(['function', %w[live live]])
  end

  # The function is named after its handler, but its name is no binding of its scope (HTML makes it with
  # OrdinaryFunctionCreate): what the body calls by that name is the page's function, the element's or the window's handler
  # — `<body onload="onload()">` recursed for ever (Chrome 159 and Firefox 162, every figure).
  it 'binds no name of its own in the scope of its function' do
    html = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <script>var log = []; function onload() { log.push('page') } let onresize = () => log.push('let');</script>
      <body onload="log.push(onload === arguments.callee); onload()" onresize="onresize()">
      <a onclick="onclick = null; log.push(this.onclick)"></a>
      <b onclick="var onclick; log.push(typeof onclick)"></b>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const [a, b] = ['a', 'b'].map((name) => document.querySelector(name));
        const {name, length} = b.onclick, source = b.onclick.toString();
        dispatchEvent(new Event('resize'));
        a.click();
        b.click();
        return [log, name, length, source];
      })()
    JS
    expect(got).to eq([[false, 'page', 'let', nil, 'undefined'], 'onclick', 1, "function onclick(event) {\nvar onclick; log.push(typeof onclick)\n}"])
  end

  # A body that is no function body by itself is a syntax error, whatever it would be in the middle of a script (Chrome 159
  # and Firefox 162: null, and an `error` event).
  it 'makes no handler of a source that is no function body' do
    got = session.evaluate_script(<<~JS)
      ['foo(', '}, x: function () {', '} + function () {'].map((source) => {
        const div = document.createElement('div');
        let errors = 0;
        window.onerror = () => { errors++; return true; };
        div.setAttribute('onclick', source);
        return [div.onclick, errors];
      })
    JS
    expect(got).to eq([[nil, 1]] * 3)
  end

  # (Chrome 159 and Firefox 162; HTML names it `event` for every element.)
  it "calls the event of an SVG element's handler evt" do
    got = session.evaluate_script(<<~JS)
      (() => {
        const g = document.createElementNS('http://www.w3.org/2000/svg', 'g');
        g.setAttribute('onclick', 'seen = [evt === event, arguments.length]');
        g.dispatchEvent(new Event('click'));
        return [seen, g.onclick.toString()];
      })()
    JS
    expect(got).to eq([[true, 1], "function onclick(evt) {\nseen = [evt === event, arguments.length]\n}"])
  end

  it "lends a page whose policy refuses eval none of the driver's own compiling" do
    csp = "script-src 'unsafe-inline'"
    s   = simulated_session(->(_env) { [200, {'content-type' => 'text/html', 'content-security-policy' => csp}, [<<~HTML]] })
      <!DOCTYPE html><meta charset=utf-8><body><script>
        const got = [];
        const tried = () => { try { return eval('1 + 1'); } catch (e) { return e.name; } };
        window.onerror = () => { got.push(tried()); return true; };
        const div = document.createElement('div');
        for (const source of ['}', '}, onclick() {', '(']) {
          div.setAttribute('onclick', source);
          got.push(div.onclick);
        }
        document.title = JSON.stringify(got);
      </script>
    HTML
    s.visit '/'
    expect(s.title).to eq('["EvalError",null,"EvalError",null,"EvalError",null]')
  end

  # A body adopted from or into a frame's document forwards to its new document's Window, the handler that Window's own
  # (Chrome 155 alike).
  it "forwards an adopted body's handlers to its document's Window" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><iframe srcdoc="<p>"></iframe>']] })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const run = () => {
        const fd = frames[0].document, fw = frames[0];
        const b = fd.createElement('body');
        document.adoptNode(b);
        b.setAttribute('onpageshow', 'x');
        const b2 = document.createElement('body');
        fd.adoptNode(b2);
        b2.setAttribute('onhashchange', 'y');
        done([typeof window.onpageshow, typeof fw.onpageshow, typeof window.onhashchange, typeof fw.onhashchange]);
      };
      frames[0].document.readyState === 'complete' ? run() : document.querySelector('iframe').onload = run;
    JS
    expect(got).to eq(%w[function object object function])
  end
end
