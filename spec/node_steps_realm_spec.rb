# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A node's own steps are functions, run by the realm of whatever code calls them (dom-nodes.js) — where its members
# were its prototype's, run by its own. The steps that act in a document's realm — its window, its selection, its focus
# chain, its images and named properties — go to the realm whose arena the document is in (`REALM`), as they went
# with the prototype: a frame's autofocus candidate, flushed by the top-level document, is focused by the frame's realm,
# and an image adopted into the page by a parent a frame made is the page's to load. The objects a step makes for a
# node — its copies, its text, its parsed children, its shadow root, its Attrs — are its own object's realm's
# (`makingRealmOf`).
RSpec.describe "a node's steps, by the realm they are of" do
  png = ['89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082'].pack('H*')
  let(:pages) {
    {
      '/' => '<!DOCTYPE html><meta charset=utf-8><body><pre id=out></pre><iframe id=fr src="/f"></iframe>',
      '/f' => '<!DOCTYPE html><meta charset=utf-8><body>frame',
      '/af' => '<!DOCTYPE html><meta charset=utf-8><body><pre id=out></pre><iframe src="/af-frame"></iframe>',
      '/af-frame' => <<~'HTML'
        <!DOCTYPE html><meta charset=utf-8><body><input id=i autofocus onfocus="parent.document.getElementById('out').textContent = JSON.stringify([event.view === window, event instanceof FocusEvent, document.activeElement.id, document.hasFocus()])">
      HTML
    }
  }
  let(:session) {
    simulated_session(lambda {|env|
      next [200, {'content-type' => 'image/png'}, [png]] if env['PATH_INFO'] == '/x.png'
      [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]]
    })
  }

  # What a member of the parent's interfaces makes for a frame's node, called on it (`.call`), is the frame's — the node's
  # relevant realm's — and what it throws the caller's: Chrome's, 2026-11-08 (`F` the frame's, `P` the parent's).
  it "makes a frame's node's objects in the frame, from a parent's member" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    got = session.evaluate_script(<<~JS)
      (() => {
        const fw = document.getElementById('fr').contentWindow, fd = fw.document;
        const realm = (o) => (o == null ? String(o) : o instanceof fw.Object ? 'F' : o instanceof Object ? 'P' : '?');
        const proto = (o) => (o == null ? String(o) : realm(Object.getPrototypeOf(o)));
        fw.customElements.define('x-ce', class extends fw.HTMLElement { constructor() { super(); this.setAttribute('up', 'F'); } });
        customElements.define('x-ce', class extends HTMLElement { constructor() { super(); this.setAttribute('up', 'P'); } });
        const fe = fd.createElement('div');
        fd.body.append(fe);
        fe.setAttribute('k', 'v');
        const r = {};
        const t = (k, f) => { try { r[k] = f(); } catch (e) { r[k] = (e instanceof fw.Object ? 'F:' : 'P:') + e.name; } };
        t('cloneNode', () => proto(Node.prototype.cloneNode.call(fe, true)));
        t('attr cloneNode', () => proto(Node.prototype.cloneNode.call(fe.getAttributeNode('k'))));
        t('textContent', () => { Object.getOwnPropertyDescriptor(Node.prototype, 'textContent').set.call(fe, 'hi'); return proto(fe.firstChild); });
        t('innerHTML', () => {
          Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML').set.call(fe, '<x-ce></x-ce><p>q</p>');
          return fe.firstChild.getAttribute('up') + proto(fe.firstChild) + proto(fe.lastChild);
        });
        t('createElement', () => proto(Document.prototype.createElement.call(fd, 'div')));
        t('attachShadow', () => { const h = fd.createElement('div'); fd.body.append(h); return proto(Element.prototype.attachShadow.call(h, { mode: 'open' })); });
        t('getAttributeNode', () => proto(Element.prototype.getAttributeNode.call(fe, 'k')));
        t('click', () => { let ev; fe.addEventListener('click', (e) => { ev = e; }); HTMLElement.prototype.click.call(fe); return realm(ev); });
        t('appendChild', () => Node.prototype.appendChild.call(fd, fd.createElement('x')));
        return r;
      })()
    JS
    expect(got).to eq(
      'cloneNode' => 'F', 'attr cloneNode' => 'F', 'textContent' => 'F', 'innerHTML' => 'FFF', 'createElement' => 'F',
      'attachShadow' => 'F', 'getAttributeNode' => 'F', 'click' => 'F', 'appendChild' => 'P:HierarchyRequestError'
    )
  end

  # …and a frame's node adopted into the parent's document is still the frame's: the text a step of it makes too
  # (Chrome: the frame's).
  it "makes an adopted frame node's objects in the frame" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    got = session.evaluate_script(<<~JS)
      (() => {
        const fw = document.getElementById('fr').contentWindow, fd = fw.document;
        const proto = (o) => (Object.getPrototypeOf(o) instanceof fw.Object ? 'F' : 'P');
        const e = fd.createElement('section'), t = fd.createElement('template');
        document.body.append(e, t);
        Object.getOwnPropertyDescriptor(Node.prototype, 'textContent').set.call(e, 'z');
        const r = [proto(e.firstChild)];
        Element.prototype.insertAdjacentText.call(e, 'beforeend', 'y');
        r.push(proto(e.lastChild), proto(HTMLTemplateElement.prototype.__lookupGetter__('content').call(t)));
        HTMLElement.prototype.__lookupSetter__('innerText').call(e, 'a\\nb');
        r.push(proto(e.firstChild), proto(e.childNodes[1]));
        const table = fd.createElement('table');
        document.body.append(table);
        r.push(proto(table.insertRow()), proto(HTMLTableElement.prototype.createTBody.call(table)));
        // …and the events fired at it (DOM "fire an event": Chrome and Firefox make them the parent's)
        const form = fd.createElement('form');
        document.body.append(form);
        for (const type of ['reset', 'formdata']) form.addEventListener(type, (e) => r.push(proto(e)));
        HTMLFormElement.prototype.reset.call(form);
        new FormData(form);
        return r;
      })()
    JS
    expect(got).to eq(%w[F F F F F F F F F])
  end

  # …a removed frame's node too, kept by the parent: its realm's steps are the ones it was made with, gone frame or not.
  it "makes a removed frame's kept node's objects, from a parent's member" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    session.execute_script(<<~JS)
      const fd = document.getElementById('fr').contentDocument;
      window.kd = fd.createElement('div');
      fd.body.append(kd);
      window.kfd = fd;
      document.getElementById('fr').remove();
    JS
    expect(session.evaluate_script(<<~JS)).to eq(['<div><b>z</b></div>', 'z', 't', 'P'])
      (() => {
        Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML').set.call(kd, '<b>z</b>');
        const r = [Node.prototype.cloneNode.call(kd, true).outerHTML, kd.textContent];
        Object.getOwnPropertyDescriptor(Node.prototype, 'textContent').set.call(kd, 't');
        r.push(kd.textContent, Document.prototype.createElement.call(kfd, 'p').localName.toUpperCase());
        return r;
      })()
    JS
  end

  # …and what a document's factories make, its implementation's too: of the document's relevant realm, whichever realm's
  # member is called (Chrome 158, 2026-12-13).
  it "makes a frame's document's nodes in the frame, from a parent's factory" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    expect(session.evaluate_script(<<~JS)).to eq([])
      (() => {
        const fw = document.getElementById('fr').contentWindow, fd = fw.document, D = Document.prototype;
        const made = {
          Text: D.createTextNode.call(fd, 'x'),
          Comment: D.createComment.call(fd, 'x'),
          Attr: D.createAttribute.call(fd, 'x'),
          ProcessingInstruction: D.createProcessingInstruction.call(fd, 'x', 'y'),
          DocumentType: DOMImplementation.prototype.createDocumentType.call(fd.implementation, 'x', '', '')
        };
        return Object.keys(made).filter((name) => !(made[name] instanceof fw[name]));
      })()
    JS
  end

  # …the documents, ranges, events and traversers it makes too, whole: a document's own nodes of the realm it is of.
  it "makes a frame's document's other objects in the frame, from a parent's factory" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    expect(session.evaluate_script(<<~JS)).to eq([])
      (() => {
        const fw = document.getElementById('fr').contentWindow, fd = fw.document, D = Document.prototype, I = DOMImplementation.prototype;
        const implementation = Object.getOwnPropertyDescriptor(D, 'implementation').get.call(fd);
        const doctype = fd.implementation.createDocumentType('r', '', '');
        const xml = I.createDocument.call(fd.implementation, 'urn:x', 'a:r', doctype);
        const html = I.createHTMLDocument.call(fd.implementation, 't');
        const is = {
          implementation: implementation instanceof fw.DOMImplementation,
          xml: xml instanceof fw.XMLDocument && xml.firstChild === doctype && xml.documentElement instanceof fw.Element && xml.documentElement.prefix === 'a',
          html: html instanceof fw.Document && html.body instanceof fw.HTMLBodyElement && html.title === 't' && html.doctype instanceof fw.DocumentType,
          range: D.createRange.call(fd) instanceof fw.Range,
          event: D.createEvent.call(fd, 'MouseEvents') instanceof fw.MouseEvent,
          iterator: D.createNodeIterator.call(fd, fd) instanceof fw.NodeIterator,
          walker: D.createTreeWalker.call(fd, fd) instanceof fw.TreeWalker
        };
        return Object.keys(is).filter((name) => !is[name]);
      })()
    JS
  end

  # …and what its members answer with, the one object of a [SameObject] attribute or a new one each time (Chrome 159,
  # 2026-12-15: every one of them the frame's, its wrapper of the receiver's realm).
  it "answers with a frame's node's objects in the frame, from a parent's member" do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    expect(session.evaluate_script(<<~JS)).to eq([])
      (() => {
        const fw = document.getElementById('fr').contentWindow, fd = fw.document, wrong = [];
        const made = (tag, markup = '') => {
          const el = fd.body.appendChild(fd.createElement(tag));
          el.innerHTML = markup;
          return el;
        };
        const check = (name, object, again) => {
          if (!(object instanceof fw.Object)) wrong.push(name);
          if (again !== undefined && object !== again) wrong.push(name + ' twice');
        };
        const attribute = (Interface, name, node) => {
          const { get } = Object.getOwnPropertyDescriptor(Interface.prototype, name);
          check(Interface.name + '.' + name, get.call(node), node[name]);
        };
        for (const name of ['children', 'classList', 'part', 'attributes']) attribute(Element, name, made('p'));
        attribute(Node, 'childNodes', made('p'));
        for (const name of ['dataset', 'style']) attribute(HTMLElement, name, made('p'));
        for (const name of ['validity', 'labels']) attribute(HTMLInputElement, name, made('input'));
        attribute(HTMLInputElement, 'files', Object.assign(made('input'), {type: 'file'}));
        for (const name of ['elements', 'relList']) attribute(HTMLFormElement, name, made('form'));
        for (const name of ['options', 'selectedOptions']) attribute(HTMLSelectElement, name, made('select'));
        for (const name of ['rows', 'tBodies']) attribute(HTMLTableElement, name, made('table'));
        attribute(HTMLTableSectionElement, 'rows', made('tbody'));
        attribute(HTMLTableRowElement, 'cells', made('tr'));
        attribute(HTMLMapElement, 'areas', made('map'));
        attribute(HTMLDataListElement, 'options', made('datalist'));
        attribute(HTMLFieldSetElement, 'elements', made('fieldset'));
        attribute(HTMLOutputElement, 'htmlFor', made('output'));
        const svg = fd.body.appendChild(fd.createElementNS('http://www.w3.org/2000/svg', 'svg'));
        attribute(SVGElement, 'className', svg);
        attribute(SVGSVGElement, 'currentTranslate', svg);
        for (const name of ['all', 'embeds', 'forms', 'styleSheets', 'fonts', 'timeline']) attribute(Document, name, fd);
        const el = made('p');
        for (const [name, ...args] of [['getElementsByTagName', 'a'], ['getElementsByTagNameNS', null, 'a'], ['getElementsByClassName', 'a'], ['querySelectorAll', 'a'], ['getClientRects'], ['getBoundingClientRect']]) {
          check(name, Element.prototype[name].apply(el, args));
        }
        check('getElementsByName', Document.prototype.getElementsByName.call(fd, 'a'));
        const selecting = (markup) => {
          const range = fd.createRange();
          range.selectNodeContents(made('div', markup));
          return range;
        };
        for (const name of ['cloneRange', 'cloneContents', 'extractContents', 'getClientRects', 'getBoundingClientRect']) {
          check(name, Range.prototype[name].call(selecting('<p>a<b>b</b></p>')));
        }
        check('cloneContents child', Range.prototype.cloneContents.call(selecting('<p>a<b>b</b></p>')).firstChild.lastChild);
        check('createContextualFragment', Range.prototype.createContextualFragment.call(selecting('a'), '<b>').firstChild);
        // …those a table's, a media element's, a canvas's, an SVG element's and a document's members make,
        check('createCaption', HTMLTableElement.prototype.createCaption.call(made('table')));
        check('insertRow', HTMLTableElement.prototype.insertRow.call(made('table')));
        check('insertCell', HTMLTableRowElement.prototype.insertCell.call(made('tr')));
        for (const name of ['buffered', 'seekable', 'played']) check(name, Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, name).get.call(made('video')));
        check('getContext', HTMLCanvasElement.prototype.getContext.call(made('canvas'), '2d'));
        const rect = svg.appendChild(fd.createElementNS('http://www.w3.org/2000/svg', 'rect'));
        rect.setAttribute('width', 9);
        rect.setAttribute('height', 9);
        for (const name of ['createSVGPoint', 'createSVGMatrix', 'createSVGRect']) check(name, SVGSVGElement.prototype[name].call(svg));
        for (const name of ['getBBox', 'getCTM', 'getScreenCTM']) check(name, SVGGraphicsElement.prototype[name].call(rect));
        check('getPointAtLength', SVGGeometryElement.prototype.getPointAtLength.call(rect, 1));
        check('animate', Element.prototype.animate.call(made('p'), [{opacity: 0}], 100));
        fw.customElements.define('x-ce', class extends fw.HTMLElement {});
        check('attachInternals', HTMLElement.prototype.attachInternals.call(made('x-ce')));
        check('evaluate', Document.prototype.evaluate.call(fd, '//p', fd));
        check('createExpression', Document.prototype.createExpression.call(fd, '//p'));
        const decoded = HTMLImageElement.prototype.decode.call(made('img'));
        decoded.catch(() => {});
        check('decode', decoded);
        // …and the events its members fire at it.
        const fired = (node, type, at, Interface, member) => {
          let event = null;
          at.addEventListener(type, (e) => { event = e; e.preventDefault(); }, {once: true});
          Interface.prototype[member].call(node);
          check(member + ' ' + type, event);
        };
        const form = made('form', '<input required>'), input = form.firstChild;
        fired(form, 'reset', form, HTMLFormElement, 'reset');
        for (const name of ['checkValidity', 'reportValidity']) {
          fired(form, 'invalid', input, HTMLFormElement, name);
          fired(input, 'invalid', input, HTMLInputElement, name);
        }
        input.value = 'a';
        fired(form, 'submit', form, HTMLFormElement, 'requestSubmit');
        const popover = made('p');
        popover.popover = 'auto';
        fired(popover, 'beforetoggle', popover, HTMLElement, 'showPopover');
        const dialog = made('dialog');
        dialog.showModal();
        fired(dialog, 'cancel', dialog, HTMLDialogElement, 'requestClose');
        for (const refused of [document, document.createElement('p').attachShadow({mode: 'open'})]) {
          try {
            Document.prototype.adoptNode.call(fd, refused);
            wrong.push('adoptNode');
          } catch (e) {
            if (!(e instanceof DOMException)) wrong.push('adoptNode');
          }
        }
        try {
          Element.prototype.querySelectorAll.call(el, '!');
        } catch (e) {
          if (!(e instanceof DOMException)) wrong.push('exception');
        }
        return wrong;
      })()
    JS
  end

  it "focuses a frame's autofocus candidate in the frame" do
    session.visit '/af'
    expect(session).to have_css('#out', text: '[')
    expect(session.evaluate_script('out.textContent')).to eq('[true,true,"i",true]')
    expect(session.evaluate_script('[document.activeElement.localName, frames[0].document.hasFocus()]')).to eq(['iframe', true])
  end

  it 'loads an image adopted into the page through a parent a frame made' do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('frame')
    session.execute_script(<<~JS)
      const div = document.getElementById('fr').contentDocument.createElement('div');
      document.body.append(div);
      const img = document.implementation.createHTMLDocument('').createElement('img');
      img.name = 'nm';
      img.onload = () => { out.textContent += 'load'; };
      img.src = '/x.png';
      div.append(img);
      out.textContent = (document.nm === img) + ';';
    JS
    expect(session).to have_css('#out', text: 'true;load')
  end
end
